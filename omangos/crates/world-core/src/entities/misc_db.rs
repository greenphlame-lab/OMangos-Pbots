//! Miscellaneous account/character DB queries, extracted from [`super`](super) (the `entities.rs`
//! monolith split).
//!
//! The odds-and-ends persistence: account-by-character + account mute, unplaced-instance id
//! allocation, action-bar save, per-account tutorials load/save, item-template display-id lookup, and
//! the character-by-name / name-by-guid / is-bot / guild-membership lookups. Pure persistence.
//! Byte-identical: the items move verbatim from `entities.rs`.

use db::PgPool;

use super::LoadError;

/// The account id owning the character named `name` (case-insensitive), for `.mute`/`.unmute`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn account_for_character(pool: &PgPool, name: &str) -> Result<Option<u32>, LoadError> {
    let row = sqlx::query!(
        "SELECT account_id FROM vanilla.character WHERE lower(name) = lower($1)",
        name,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| u32::try_from(row.account_id).unwrap_or(0)))
}

/// Sets (or clears with `until = None`) an account's chat-mute expiry (`.mute`/`.unmute`). `until`
/// is a unix epoch.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn set_account_mute(
    pool: &PgPool,
    account_id: u32,
    until: Option<i64>,
) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE realm.account \
         SET mute_until = CASE WHEN $2::bigint IS NULL THEN NULL ELSE to_timestamp($2::bigint) END \
         WHERE id = $1",
        i32::try_from(account_id).unwrap_or(0),
        until,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Inserts an item instance with no bag placement (a buyback clone), returning its counter.
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn new_unplaced_instance(
    pool: &PgPool,
    owner: u32,
    entry: u32,
    stack: u32,
) -> Result<u32, LoadError> {
    let owner = i32::try_from(owner).map_err(|source| LoadError::OutOfRange {
        field: "owner",
        value: i64::from(owner),
        source,
    })?;
    let entry = i32::try_from(entry).map_err(|source| LoadError::OutOfRange {
        field: "entry",
        value: i64::from(entry),
        source,
    })?;
    // Server-minted GUID (CMaNGOS `m_hiItemGuid`), written explicitly — the column is no longer a
    // DB identity.
    let new_guid = db::item_ids::allocate();
    let item_guid = i32::try_from(new_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(new_guid),
        source,
    })?;
    sqlx::query!(
        "INSERT INTO vanilla.item_instance (item_guid, owner_guid, entry, stack_count) \
         VALUES ($1, $2, $3, $4)",
        item_guid,
        owner,
        entry,
        i32::try_from(stack).unwrap_or(1),
    )
    .execute(pool)
    .await?;
    Ok(new_guid)
}

/// Persists one action-bar button: a zero action clears the slot, anything else upserts it.
///
/// upstream: `Player::addActionButton` / `removeActionButton` (saved per change, not at logout).
///
/// # Errors
/// Returns [`LoadError`] if the statement fails.
pub async fn save_action(
    pool: &PgPool,
    guid: u32,
    button: u8,
    action: u32,
    kind: u8,
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    if action == 0 && kind == 0 {
        sqlx::query!(
            "DELETE FROM vanilla.character_action WHERE character_guid = $1 AND button = $2",
            guid,
            i16::from(button),
        )
        .execute(pool)
        .await?;
        return Ok(());
    }
    sqlx::query!(
        "INSERT INTO vanilla.character_action (character_guid, button, action, type)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (character_guid, button) DO UPDATE
             SET action = EXCLUDED.action, type = EXCLUDED.type",
        guid,
        i16::from(button),
        i32::try_from(action).unwrap_or(0),
        i16::from(kind),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Loads an account's "seen tutorial" bit words (all zero when never stored).
///
/// upstream: `WorldSession::LoadTutorialsData`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_tutorials(pool: &PgPool, account_id: u32) -> Result<[u32; 8], LoadError> {
    let account = i32::try_from(account_id).map_err(|source| LoadError::OutOfRange {
        field: "account_id",
        value: i64::from(account_id),
        source,
    })?;
    let row = sqlx::query_scalar!(
        "SELECT flags FROM vanilla.account_tutorial WHERE account_id = $1",
        account,
    )
    .fetch_optional(pool)
    .await?;
    let mut words = [0_u32; 8];
    if let Some(bytes) = row {
        for (word, chunk) in words.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *word = u32::from_le_bytes(*chunk);
        }
    }
    Ok(words)
}

/// Persists an account's tutorial bit words.
///
/// upstream: `WorldSession::SendTutorialsData` (the save half).
///
/// # Errors
/// Returns [`LoadError`] if the upsert fails.
pub async fn save_tutorials(
    pool: &PgPool,
    account_id: u32,
    words: [u32; 8],
) -> Result<(), LoadError> {
    let account = i32::try_from(account_id).map_err(|source| LoadError::OutOfRange {
        field: "account_id",
        value: i64::from(account_id),
        source,
    })?;
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    sqlx::query!(
        "INSERT INTO vanilla.account_tutorial (account_id, flags) VALUES ($1, $2)
         ON CONFLICT (account_id) DO UPDATE SET flags = EXCLUDED.flags",
        account,
        bytes,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A creature template's primary display id (transform/polymorph models).
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn template_display_id(pool: &PgPool, entry: u32) -> Result<Option<u32>, LoadError> {
    // The plugin-aware union view, so a transform onto a plugin-registered entry finds its model.
    let row = sqlx::query_scalar!(
        r#"SELECT displayid1 AS "displayid1!" FROM plugins.creature_template_all WHERE entry = $1"#,
        i32::try_from(entry).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(i32::unsigned_abs))
}

/// Resolves a character by name (case-insensitive) to its `(guid, race, account_id)`, for mail
/// addressed to an offline player. Returns `None` if no such character exists.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn find_character_by_name(
    pool: &PgPool,
    name: &str,
) -> Result<Option<(u32, u8, u32)>, LoadError> {
    let row = sqlx::query!(
        "SELECT guid, race, account_id FROM vanilla.character WHERE lower(name) = lower($1)",
        name,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| {
        (
            u32::try_from(row.guid).unwrap_or(0),
            u8::try_from(row.race).unwrap_or(0),
            u32::try_from(row.account_id).unwrap_or(0),
        )
    }))
}

/// Resolves a character's name from its low guid (e.g. to address mail to an offline player by
/// guid). Returns `None` if no such character exists.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn find_character_name_by_guid(
    pool: &PgPool,
    guid: u32,
) -> Result<Option<String>, LoadError> {
    let row = sqlx::query!(
        "SELECT name FROM vanilla.character WHERE guid = $1",
        i32::try_from(guid).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| row.name))
}

/// Whether the character `guid` belongs to a random-playerbot account (`realm.account.kind =
/// 'bot'`). A missing character reads as not-a-bot. The query crosses the `vanilla` and `realm`
/// schemas — both live in the one world database — so it is a runtime query rather than a
/// compile-time-checked `query!`, keeping the cross-schema join out of the offline cache (as the
/// loot-roll metadata query does). upstream: `PlayerbotAIConfig::IsInRandomAccountList`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn character_is_bot(pool: &PgPool, guid: u32) -> Result<bool, LoadError> {
    let is_bot = sqlx::query_scalar::<_, bool>(
        "SELECT a.kind = 'bot' FROM vanilla.character c \
         JOIN realm.account a ON a.id = c.account_id WHERE c.guid = $1",
    )
    .bind(i32::try_from(guid).unwrap_or(0))
    .fetch_optional(pool)
    .await?;
    Ok(is_bot.unwrap_or(false))
}

/// Loads the guild-roster fields for a character `(name, level, class, zone, account_id)`, for
/// adding an offline petition signer to a freshly founded guild. Returns `None` if the character is
/// gone. upstream: the `Guild::AddMember` DB read for an offline member.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn guild_member_data(
    pool: &PgPool,
    guid: u32,
) -> Result<Option<(String, u8, u8, u32, u32)>, LoadError> {
    let row = sqlx::query!(
        "SELECT name, level, class, zone, account_id FROM vanilla.character WHERE guid = $1",
        i32::try_from(guid).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| {
        (
            row.name,
            u8::try_from(row.level).unwrap_or(1),
            u8::try_from(row.class).unwrap_or(0),
            u32::try_from(row.zone).unwrap_or(0),
            u32::try_from(row.account_id).unwrap_or(0),
        )
    }))
}
