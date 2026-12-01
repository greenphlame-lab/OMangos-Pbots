//! Administration of soft-deleted characters: the listing, the restore, the permanent removal and
//! the `CharDelete.KeepDays` sweep.
//!
//! `CharDelete.Method = 1` does not delete a character — it unlinks it. The row stays put with
//! everything it owned, parked at `account_id = 0` and `name = ''`, with the original account and
//! name copied onto `delete_infos_*` and `delete_date` stamped (see migration
//! `0087_character_soft_delete.sql`). That shape is upstream's, and it is what makes the rest of the
//! server correct without a single added filter: no real account has id 0 and no valid character
//! name is empty, so the character list, the per-account count, the same-race probe, the faction
//! probe and every name-to-guid lookup already skip a deleted character.
//!
//! Everything about the state lives here: the level probe and the unlink the character-select
//! session performs, and the listing / restore / permanent removal the world server's
//! `.character deleted list|restore|delete|old` and daily sweep drive.
//!
//! Every query in this module is a runtime `sqlx::query` (the `.sqlx` offline cache is frozen), so
//! none of them is type-checked at compile time — the two `*decodes_against_the_live_schema` tests
//! at the foot of this file are what pin the column types they bind and decode.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::DeleteFromDB` (:4027) /
//! `Player::DeleteOldCharacters` (:4227, :4243), classic/src/game/Chat/Chat.cpp
//! `ChatHandler::GetDeletedCharacterInfoList` (:3754) / `HandleCharacterDeletedRestoreHelper`
//! (:3885)

use db::PgPool;
use sqlx::Row as _;

use super::LoadError;

/// One soft-deleted character, as `.character deleted list` shows it.
///
/// upstream: `ChatHandler::DeletedInfo` (Chat.h:848) — minus `accountName`, which upstream fills in
/// from `sAccountMgr` at display time and this port resolves from `realm.account` in the world task
/// that formats the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletedCharacter {
    /// The character's guid (low part) — unchanged by the deletion.
    pub guid: u32,
    /// The name it had when it was deleted (`delete_infos_name`).
    pub name: String,
    /// The account that owned it (`delete_infos_account`).
    pub account_id: u32,
    /// When it was deleted, as a unix timestamp (`delete_date`).
    pub delete_date: i64,
}

/// The most soft-deleted characters [`list_deleted`] will return before it refuses to list at all.
///
/// upstream: `ChatHandler::GetDeletedCharacterInfoList`'s `if (resultChar->GetRowCount() > 100)` —
/// "Too many results %u. Narrow it down."
pub const DELETED_LIST_LIMIT: usize = 100;

/// The per-account character limit a [`restore`] is refused at.
///
/// upstream hardcodes `if (charcount >= 10)` in `HandleCharacterDeletedRestoreHelper` — it does NOT
/// read `CharactersPerRealm`, so neither does this.
const RESTORE_ACCOUNT_LIMIT: i64 = 10;

/// Seconds in a day — the unit `CharDelete.KeepDays` is counted in.
///
/// upstream: `DAY` (classic/src/shared/Common.h), used as `keepDays * DAY` in
/// `Player::DeleteOldCharacters`.
pub const DAY_SECONDS: i64 = 24 * 60 * 60;

/// The cutoff timestamp the `KeepDays` sweep deletes strictly below: everything soft-deleted more
/// than `keep_days` days before `now`. `keep_days = 0` yields `now`, i.e. every soft-deleted
/// character — which is what `.character deleted old 0` means (the *config* value 0 is handled a
/// level up, where it disables the automatic sweep entirely rather than running it with no grace).
///
/// upstream: `time(nullptr) - time_t(keepDays * DAY)`.
#[must_use]
pub fn keep_days_cutoff(now: i64, keep_days: u32) -> i64 {
    now.saturating_sub(i64::from(keep_days).saturating_mul(DAY_SECONDS))
}

/// The stored level of a character, or `None` if there is no such (live or deleted) row.
///
/// upstream: `Player::GetLevelFromDB` — the level lookup `Player::DeleteFromDB` uses to decide
/// whether `CharDelete.MinLevel` demotes the configured method back to the outright removal.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn level_of(pool: &PgPool, guid: u32) -> Result<Option<u32>, LoadError> {
    let level: Option<i16> =
        sqlx::query_scalar("SELECT level FROM vanilla.character WHERE guid = $1")
            .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
            .fetch_optional(pool)
            .await?;
    Ok(level.map(|level| u32::try_from(level).unwrap_or(0)))
}

/// Unlinks one of the account's characters instead of removing it: the account and name move onto
/// `delete_infos_*`, `delete_date` is stamped, and the row is left behind for
/// `.character deleted restore` (or the `CharDelete.KeepDays` sweep). Returns whether a row moved.
///
/// Scoping to `account_id` is this port's guard that a session can only delete its own characters;
/// upstream checks the same thing in `HandleCharDeleteOpcode` before it ever reaches
/// `Player::DeleteFromDB`.
///
/// upstream: `Player::DeleteFromDB`'s `case 1` —
/// `UPDATE characters SET deleteInfos_Name = name, deleteInfos_Account = account,
///  deleteDate = <now>, name = '', account = 0 WHERE guid = ?`
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn soft_delete(
    pool: &PgPool,
    account_id: u32,
    guid: u32,
    now: i64,
) -> Result<bool, LoadError> {
    let moved = sqlx::query(
        "UPDATE vanilla.character \
         SET delete_infos_name = name, delete_infos_account = account_id, delete_date = $3, \
             name = '', account_id = 0 \
         WHERE guid = $1 AND account_id = $2 AND delete_date IS NULL",
    )
    .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
    .bind(i32::from_ne_bytes(account_id.to_ne_bytes()))
    .bind(now)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(moved > 0)
}

// Three whole static statements rather than one assembled from a base: sqlx 0.9 only accepts
// `&'static str` (`SqlSafeStr`) precisely so a query can never be built out of runtime data.
const BY_GUID: &str = "SELECT guid, delete_infos_name, delete_infos_account, delete_date \
                       FROM vanilla.character \
                       WHERE delete_date IS NOT NULL AND guid = $1 ORDER BY guid LIMIT $2";
// upstream: `deleteInfos_Name LIKE CONCAT('%', '<term>', '%')`. MySQL's default collation makes
// that case-insensitive; Postgres needs `ILIKE` to match it. The term is BOUND, never
// interpolated, so `%` and `_` inside it stay the caller's own wildcards exactly as they are
// upstream — and no search string can end the statement.
const BY_NAME: &str = "SELECT guid, delete_infos_name, delete_infos_account, delete_date \
                       FROM vanilla.character \
                       WHERE delete_date IS NOT NULL AND delete_infos_name ILIKE $1 \
                       ORDER BY guid LIMIT $2";
const ALL: &str = "SELECT guid, delete_infos_name, delete_infos_account, delete_date \
                   FROM vanilla.character WHERE delete_date IS NOT NULL ORDER BY guid LIMIT $1";

/// Collects the soft-deleted characters matching `search`: a decimal guid matches exactly, anything
/// else is a case-insensitive substring of the deleted name, and `None` lists them all.
///
/// `Ok(None)` means "too many matches to list", so the caller can print upstream's narrow-it-down
/// line rather than flooding a chat window.
///
/// upstream: `ChatHandler::GetDeletedCharacterInfoList` (Chat.cpp:3754) — the three
/// `SELECT guid, deleteInfos_Name, deleteInfos_Account, deleteDate FROM characters
/// WHERE deleteDate IS NOT NULL [...]` forms.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn list_deleted(
    pool: &PgPool,
    search: Option<&str>,
) -> Result<Option<Vec<DeletedCharacter>>, LoadError> {
    // `LIMIT limit + 1`: upstream counts the whole result set and refuses over 100, so one extra row
    // is all it takes to tell "exactly at the limit" from "over it".
    let over = i64::try_from(DELETED_LIST_LIMIT + 1).unwrap_or(i64::MAX);
    let rows = match search.map(str::trim).filter(|term| !term.is_empty()) {
        // Upstream branches on `isNumeric(searchString)` and matches the guid exactly.
        Some(term) => match term.parse::<u32>() {
            Ok(guid) => {
                sqlx::query(BY_GUID)
                    .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
                    .bind(over)
                    .fetch_all(pool)
                    .await?
            }
            Err(_not_a_guid) => {
                sqlx::query(BY_NAME)
                    .bind(format!("%{term}%"))
                    .bind(over)
                    .fetch_all(pool)
                    .await?
            }
        },
        None => sqlx::query(ALL).bind(over).fetch_all(pool).await?,
    };

    if rows.len() > DELETED_LIST_LIMIT {
        return Ok(None);
    }
    rows.iter()
        .map(deleted_from_row)
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Decodes one `.character deleted` row. Columns are read BY NAME, never positionally — `guid` and
/// `delete_infos_account` are both `integer`, and a positional tuple would swap them silently.
fn deleted_from_row(row: &sqlx::postgres::PgRow) -> Result<DeletedCharacter, LoadError> {
    let guid: i32 = row.try_get("guid")?;
    // Both `delete_infos_*` are nullable in the schema (they are NULL for a live row). A row that
    // matched `delete_date IS NOT NULL` was written by `character::soft_delete`, which sets all
    // three together, so a NULL here means the table was edited by hand — degrade the display
    // rather than fail the whole listing.
    let name: Option<String> = row.try_get("delete_infos_name")?;
    let account_id: Option<i32> = row.try_get("delete_infos_account")?;
    let delete_date: Option<i64> = row.try_get("delete_date")?;
    Ok(DeletedCharacter {
        guid: u32::from_ne_bytes(guid.to_ne_bytes()),
        name: name.unwrap_or_default(),
        account_id: account_id.map_or(0, |id| u32::from_ne_bytes(id.to_ne_bytes())),
        delete_date: delete_date.unwrap_or(0),
    })
}

/// The soft-deleted characters deleted strictly before `cutoff` (a unix timestamp), as
/// `(guid, owning account)` pairs — the working set of the `CharDelete.KeepDays` sweep.
///
/// upstream: `Player::DeleteOldCharacters(keepDays)`'s
/// `SELECT guid, deleteInfos_Account FROM characters
///  WHERE deleteDate IS NOT NULL AND deleteDate < <now - keepDays * DAY>`
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn deleted_before(pool: &PgPool, cutoff: i64) -> Result<Vec<(u32, u32)>, LoadError> {
    let rows = sqlx::query(
        "SELECT guid, delete_infos_account FROM vanilla.character \
         WHERE delete_date IS NOT NULL AND delete_date < $1 ORDER BY guid",
    )
    .bind(cutoff)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            let guid: i32 = row.try_get("guid")?;
            let account: Option<i32> = row.try_get("delete_infos_account")?;
            Ok((
                u32::from_ne_bytes(guid.to_ne_bytes()),
                account.map_or(0, |id| u32::from_ne_bytes(id.to_ne_bytes())),
            ))
        })
        .collect()
}

/// Removes a character outright by guid, with no account scoping — the `deleteFinally` path used by
/// `.character deleted delete` and by the `CharDelete.KeepDays` sweep, both of which act on rows
/// whose `account_id` is already 0. Returns whether a row went.
///
/// upstream: `Player::DeleteFromDB(guid, 0, false, true)` as called from
/// `HandleCharacterDeletedDeleteCommand` (Chat.cpp:3990) and `Player::DeleteOldCharacters`
/// (Player.cpp:4255).
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_finally(pool: &PgPool, guid: u32) -> Result<bool, LoadError> {
    let deleted = sqlx::query("DELETE FROM vanilla.character WHERE guid = $1")
        .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
        .execute(pool)
        .await?
        .rows_affected();
    Ok(deleted > 0)
}

/// The account a character belongs to, or `None` if there is no such row. `0` is what a
/// soft-deleted row carries, so a caller that wants "this session's own character" must compare
/// against a real account id.
///
/// upstream: the `SELECT account, name FROM characters WHERE guid = ?` +
/// `if (accountId != GetAccountId()) return;` guard of `WorldSession::HandleCharDeleteOpcode`
/// (CharacterHandler.cpp:551) — "prevent deleting other players' characters using cheating tools".
/// It has to be a separate probe here, because the unwinding below runs BEFORE the row is removed
/// and so cannot lean on the removal's own `WHERE account_id = ?` to reject a forged guid.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn owning_account(pool: &PgPool, guid: u32) -> Result<Option<u32>, LoadError> {
    let account: Option<i32> =
        sqlx::query_scalar("SELECT account_id FROM vanilla.character WHERE guid = $1")
            .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
            .fetch_optional(pool)
            .await?;
    Ok(account.map(|id| u32::from_ne_bytes(id.to_ne_bytes())))
}

// -- Player::DeleteFromDB's unwinding of related state --------------------------------------------
//
// A character owns rows in tables that do NOT cascade from `vanilla.character`, and in-memory state
// no SQL reaches at all. `Player::DeleteFromDB` unwinds both. The database half lives here; the
// half that needs the world registry — the guild, the group, the online friend lists, the map that
// holds the corpse, the charter owner's open window — is driven from the world task, which is the
// only place any of that is in scope.
//
// Exactly ten tables carry `ON DELETE CASCADE` from `vanilla.character`:
// `character_account_data`, `character_action`, `character_aura`, `character_inventory`,
// `character_quest`, `character_reputation`, `character_skill`, `character_spell`, `gm_ticket` and
// `item_instance`. Between them they already cover upstream's `character_action`, `character_aura`,
// `character_inventory`, `character_queststatus`, `character_reputation`, `character_skills`,
// `character_spell` and `item_instance` deletes. Everything else upstream removes is explicit here.
//
// Three of upstream's deletes have no counterpart in this port's schema and are deliberately
// absent: `character_homebind` (a `character_homebind` table upstream, five inline `home_*` columns
// on `vanilla.character` here, so it goes with the row), `mail_items` (this port's `mail` carries
// its one attachment inline as `item_guid`/`item_entry`) and `guild_eventlog` (no such table).
// `group_instance` is keyed by `leaderGuid` upstream and by `group_id` here, so it is unwound by the
// group's own removal, not by a per-character delete.

/// One guild charter the deleted character had signed, with the charter's owner.
///
/// upstream: the `SELECT ownerguid, petitionguid FROM petition_sign WHERE playerguid = ?` of
/// `Player::RemovePetitionsAndSigns` (Player.cpp:16984). Upstream denormalises the owner onto every
/// signature row; this port's `petition_sign` is `(petition_guid, player_guid, account_id)`, so the
/// owner comes from the join back to `petition`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignedPetition {
    /// The charter item's guid — the petition's key.
    pub petition_guid: u32,
    /// The charter owner's character guid (low part).
    pub owner: u32,
}

/// Where the character's persisted corpse lies, as `(map, instance)`, or `None` if they have none.
///
/// upstream: the `sObjectAccessor.ConvertCorpseForPlayer(playerguid)` that opens
/// `Player::DeleteFromDB` (Player.cpp:4044) — "convert corpse to bones if exist (to prevent exiting
/// Corpse in World without DB entry)". Upstream reaches the live `Corpse` through a global
/// accessor; this port has to name the map that owns the body before it can ask it to decay.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn corpse_site(pool: &PgPool, guid: u32) -> Result<Option<(u32, u32)>, LoadError> {
    let row: Option<(i32, i32)> =
        sqlx::query_as("SELECT map, instance FROM vanilla.corpse WHERE owner_guid = $1")
            .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(map, instance)| {
        (
            u32::from_ne_bytes(map.to_ne_bytes()),
            u32::from_ne_bytes(instance.to_ne_bytes()),
        )
    }))
}

/// The charters this character has signed. The world task re-sends each still-online charter owner
/// their petition query BEFORE [`remove_petitions_and_signs`] runs, which is upstream's order.
///
/// upstream: the first half of `Player::RemovePetitionsAndSigns` — its own comment says the send
/// "effectively does nothing, since the deletion / modification only takes place _after_ the
/// `PetitionQuery`", and that is exactly the behaviour reproduced: the owner's charter window is
/// refreshed with the pre-deletion state.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn petitions_signed_by(
    pool: &PgPool,
    guid: u32,
) -> Result<Vec<SignedPetition>, LoadError> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT s.petition_guid, p.owner_guid FROM vanilla.petition_sign s \
         JOIN vanilla.petition p ON p.petition_guid = s.petition_guid \
         WHERE s.player_guid = $1 ORDER BY s.petition_guid",
    )
    .bind(i64::from(guid))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(petition_guid, owner)| SignedPetition {
            petition_guid: u32::try_from(petition_guid).unwrap_or(0),
            owner: u32::try_from(owner).unwrap_or(0),
        })
        .collect())
}

/// Drops every signature this character gave, then every charter they own together with the
/// signatures on it. Runs for BOTH deletion methods — a soft-deleted character is unlinked from its
/// account and can never sign or turn in a charter again.
///
/// upstream: `Player::RemovePetitionsAndSigns` (Player.cpp:16980) — `DELETE FROM petition_sign
/// WHERE playerguid = ?`, then the transaction `DELETE FROM petition WHERE ownerguid = ?` +
/// `DELETE FROM petition_sign WHERE ownerguid = ?`.
///
/// # Errors
/// Returns [`LoadError`] if any of the three deletes fails.
pub async fn remove_petitions_and_signs(pool: &PgPool, guid: u32) -> Result<(), LoadError> {
    let player = i64::from(guid);
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM vanilla.petition_sign WHERE player_guid = $1")
        .bind(player)
        .execute(&mut *tx)
        .await?;
    // upstream: `DELETE FROM petition_sign WHERE ownerguid = ?` — the signatures ON the charters
    // this character owns. There is no owner column here, so the owned charters are named through
    // `petition`, which means this MUST run before the `petition` delete that would hide them.
    sqlx::query(
        "DELETE FROM vanilla.petition_sign WHERE petition_guid IN \
         (SELECT petition_guid FROM vanilla.petition WHERE owner_guid = $1)",
    )
    .bind(player)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM vanilla.petition WHERE owner_guid = $1")
        .bind(player)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Bounces every cash-on-delivery mail carrying an item back to whoever sent it, and returns those
/// senders so an online one can be shown their mail icon. Hard delete only — a soft-deleted row
/// keeps its mailbox, because a restore must find it intact.
///
/// **This must run before the `vanilla.character` row is removed.** `item_instance.owner_guid`
/// references the character `ON DELETE CASCADE` and a mail attachment is owned by its RECEIVER
/// while in transit (`entities::detach_item_to_mail`, upstream's `UPDATE item_instance SET
/// owner_guid = receiver` in `MailDraft::SendMailTo`), so the character's removal destroys the COD
/// goods along with them. Upstream is ordered the same way, and for the same reason.
///
/// The bounce reuses the existing row rather than deleting it and composing a `MailDraft`: the
/// observable result is identical (sender and receiver swap, the COD is cleared, the delivery and
/// expiry clocks restart, the check mask becomes `RETURNED`) and it is the same primitive the daily
/// reaper's return branch uses.
///
/// upstream: the `case 0` block that opens with `SELECT id,messageType,mailTemplateId,sender,
/// subject,itemTextId,money,has_items FROM mail WHERE receiver=? AND has_items<>0 AND cod<>0`
/// (Player.cpp:4070) and ends in `draft.SetMoney(money).SendReturnToSender(...)`.
///
/// # Errors
/// Returns [`LoadError`] if any query fails.
pub async fn return_cod_mail(pool: &PgPool, guid: u32, now: i64) -> Result<Vec<u32>, LoadError> {
    /// `id` is `int4`, `message_type` `int2`, `sender_guid` `int8`, `item_guid` a nullable `int4`.
    type CodRow = (i32, i16, i64, Option<i32>);
    let rows: Vec<CodRow> = sqlx::query_as(
        "SELECT id, message_type, sender_guid, item_guid FROM vanilla.mail \
         WHERE receiver_guid = $1 AND has_items AND cod <> 0 ORDER BY id",
    )
    .bind(i64::from(guid))
    .fetch_all(pool)
    .await?;

    let mut bounced = Vec::with_capacity(rows.len());
    for (id, message_type, sender, item_guid) in rows {
        let id = u32::try_from(id).unwrap_or(0);
        let sender = u32::try_from(sender).unwrap_or(0);
        let item_guid = item_guid.map(|item| u32::try_from(item).unwrap_or(0));
        // upstream: `if (mailType != MAIL_NORMAL) { if (has_items) DELETE FROM mail_items; continue; }`
        // — a COD demand from an auction house, a creature or a game object has no player to go
        // back to, so the letter and its goods are destroyed instead of returned.
        if u8::try_from(message_type).unwrap_or(0) != crate::mail::message_type::NORMAL {
            if let Some(item) = item_guid {
                super::delete_item_instance(pool, item).await?;
            }
            crate::mail::delete(pool, id).await?;
            continue;
        }
        if let Some(item) = item_guid {
            super::reassign_mail_item_owner(pool, item, sender).await?;
        }
        crate::mail::return_to_sender(pool, id, guid, sender, now).await?;
        bounced.push(sender);
    }
    Ok(bounced)
}

/// Deletes every row this character owns in a table that does not cascade from
/// `vanilla.character`. Hard delete only, and it leaves the `vanilla.character` row itself to the
/// caller ([`delete_finally`]) so the cascade fires last.
///
/// `character_social` goes in BOTH directions, as upstream's
/// `DELETE FROM character_social WHERE guid = ? OR friend = ?` does: the character's own list, and
/// their entry on everyone else's.
///
/// `character_pet` alone removes the pets' spells too (`pet_spell` cascades from
/// `character_pet(pet_number)`), which is what upstream's per-pet `Pet::DeleteFromDB` loop achieves.
/// `character_stable` is this port's normalisation of upstream's `characters.stable_slots` column,
/// so it goes with the row the same way that column does.
///
/// upstream: the tail of `Player::DeleteFromDB`'s `case 0` (Player.cpp:4184-4206).
///
/// # Errors
/// Returns [`LoadError`] if any delete fails.
pub async fn delete_owned_state(pool: &PgPool, guid: u32) -> Result<(), LoadError> {
    // The guid columns split by width: the tables carved out of the character row keep it as
    // `integer`, the ones that store a full `ObjectGuid` as `bigint`. A player's `ObjectGuid` is
    // its bare counter (`HighGuid::Player` is `0x0000` in 1.12), so both hold the same number.
    let narrow = i32::from_ne_bytes(guid.to_ne_bytes());
    let wide = i64::from(guid);

    let mut tx = pool.begin().await?;
    // upstream: the `Pet::DeleteFromDB` loop plus `DELETE FROM character_pet WHERE owner = ?`.
    sqlx::query("DELETE FROM vanilla.character_pet WHERE owner_guid = $1")
        .bind(wide)
        .execute(&mut *tx)
        .await?;
    // upstream: `characters.stable_slots`, which leaves with the character row there.
    sqlx::query("DELETE FROM vanilla.character_stable WHERE owner_guid = $1")
        .bind(wide)
        .execute(&mut *tx)
        .await?;
    // upstream: `DELETE FROM character_battleground_data WHERE guid = ?`.
    sqlx::query("DELETE FROM vanilla.character_battleground_data WHERE character_guid = $1")
        .bind(narrow)
        .execute(&mut *tx)
        .await?;
    // upstream: `DELETE FROM character_gifts WHERE guid = ?`.
    sqlx::query("DELETE FROM vanilla.character_gifts WHERE owner_guid = $1")
        .bind(narrow)
        .execute(&mut *tx)
        .await?;
    // upstream: `DELETE FROM character_instance WHERE guid = ?`.
    sqlx::query("DELETE FROM vanilla.character_instance WHERE character_guid = $1")
        .bind(narrow)
        .execute(&mut *tx)
        .await?;
    // upstream: `DELETE FROM character_spell_cooldown WHERE guid = ?`.
    sqlx::query("DELETE FROM vanilla.character_spell_cooldown WHERE character_guid = $1")
        .bind(narrow)
        .execute(&mut *tx)
        .await?;
    // upstream: `DELETE FROM character_social WHERE guid = ? OR friend = ?`.
    sqlx::query("DELETE FROM vanilla.character_social WHERE char_guid = $1 OR contact_guid = $1")
        .bind(wide)
        .execute(&mut *tx)
        .await?;
    // upstream: `DELETE FROM mail WHERE receiver = ?`. Any attachment still hanging off one of
    // these letters is owned by this character, so the `item_instance` cascade takes it when the
    // caller removes the row — upstream's `DELETE FROM item_instance WHERE owner_guid = ?`.
    sqlx::query("DELETE FROM vanilla.mail WHERE receiver_guid = $1")
        .bind(wide)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// The outcome of a [`restore`] attempt.
///
/// upstream: the two skip lines of `ChatHandler::HandleCharacterDeletedRestoreHelper` plus its
/// UPDATE. Its third skip (`LANG_CHARACTER_DELETED_SKIP_ACCOUNT`, "the account no longer exists")
/// is decided by the caller, which is the side that can read `realm.account`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// The character is live again under the requested name and account.
    Restored,
    /// A live character already holds that name (`LANG_CHARACTER_DELETED_SKIP_NAME`).
    NameTaken,
    /// The destination account is already at the ten-character realm limit
    /// (`LANG_CHARACTER_DELETED_SKIP_FULL`).
    AccountFull,
    /// No soft-deleted row with that guid — it was swept, or already restored.
    NotDeleted,
}

/// Puts a soft-deleted character back: `name` and `account_id` are written onto the row and all
/// three `delete_*` columns are cleared. The caller passes what the deletion stored, or the
/// overrides from `.character deleted restore <search> [newname [newaccount]]`.
///
/// The name check is folded into the UPDATE's own `WHERE`, so two concurrent restores of the same
/// name cannot both win; the partial unique index on `lower(name)` is the backstop.
///
/// upstream: `ChatHandler::HandleCharacterDeletedRestoreHelper` (Chat.cpp:3885) —
/// `UPDATE characters SET name = ?, account = ?, deleteDate = NULL, deleteInfos_Name = NULL,
///  deleteInfos_Account = NULL WHERE deleteDate IS NOT NULL AND guid = ?`
///
/// # Errors
/// Returns [`LoadError`] if a query fails for any reason other than the unique-name violation.
pub async fn restore(
    pool: &PgPool,
    guid: u32,
    name: &str,
    account_id: u32,
) -> Result<RestoreOutcome, LoadError> {
    let guid = i32::from_ne_bytes(guid.to_ne_bytes());
    let account = i32::from_ne_bytes(account_id.to_ne_bytes());

    // upstream: `sAccountMgr.GetCharactersCount(delInfo.accountId) >= 10`, checked before the UPDATE
    // so a full account reports LANG_CHARACTER_DELETED_SKIP_FULL rather than a bare "no row".
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM vanilla.character WHERE account_id = $1 AND delete_date IS NULL",
    )
    .bind(account)
    .fetch_one(pool)
    .await?;
    if count >= RESTORE_ACCOUNT_LIMIT {
        return Ok(RestoreOutcome::AccountFull);
    }

    let result = sqlx::query(
        "UPDATE vanilla.character \
         SET name = $2, account_id = $3, delete_date = NULL, delete_infos_name = NULL, \
             delete_infos_account = NULL \
         WHERE guid = $1 AND delete_date IS NOT NULL \
           AND NOT EXISTS (SELECT 1 FROM vanilla.character \
                           WHERE lower(name) = lower($2) AND delete_date IS NULL)",
    )
    .bind(guid)
    .bind(name)
    .bind(account)
    .execute(pool)
    .await;

    match result {
        Ok(done) if done.rows_affected() > 0 => Ok(RestoreOutcome::Restored),
        // No row moved: either the guid is not (any longer) deleted, or the name is taken. Tell them
        // apart, because upstream prints two different skip lines for them.
        Ok(_) => {
            let still_deleted: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM vanilla.character \
                 WHERE guid = $1 AND delete_date IS NOT NULL)",
            )
            .bind(guid)
            .fetch_one(pool)
            .await?;
            Ok(if still_deleted {
                RestoreOutcome::NameTaken
            } else {
                RestoreOutcome::NotDeleted
            })
        }
        // The partial unique index fired between the `NOT EXISTS` and the write.
        Err(sqlx::Error::Database(err)) if err.is_unique_violation() => {
            Ok(RestoreOutcome::NameTaken)
        }
        Err(err) => Err(LoadError::Query(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `keepDays * DAY` is the whole boundary: a character deleted exactly `keep_days` ago is NOT
    /// swept (upstream's predicate is a strict `<`), one deleted a second earlier is.
    #[test]
    fn the_keep_days_cutoff_is_exactly_that_many_days_back() {
        let now = 1_700_000_000_i64;
        assert_eq!(keep_days_cutoff(now, 0), now);
        assert_eq!(keep_days_cutoff(now, 1), now - 86_400);
        assert_eq!(keep_days_cutoff(now, 30), now - 30 * 86_400);
    }

    /// A day count large enough to overflow the multiply must not wrap into the future and sweep
    /// every deleted character. `i64::from(u32::MAX) * 86400` overflows `i64`? It does not — but the
    /// saturating arithmetic is what guarantees the answer stays in the past whatever is configured.
    #[test]
    fn an_absurd_keep_days_saturates_into_the_past() {
        assert!(keep_days_cutoff(0, u32::MAX) < 0);
        assert_eq!(keep_days_cutoff(i64::MIN, u32::MAX), i64::MIN);
    }

    /// Connects to the dev realm. Every soft-delete test below is destructive on rows IT created
    /// and on nothing else.
    async fn dev_pool() -> anyhow::Result<db::PgPool> {
        Ok(db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?)
    }

    /// Inserts a throwaway live character on a nonexistent account and returns its guid. The
    /// account id is deliberately absurd so the row cannot collide with a real one and shows up in
    /// nobody's character list.
    async fn scratch_character(pool: &db::PgPool, name: &str, account: i32) -> anyhow::Result<u32> {
        let guid: i32 = sqlx::query_scalar(
            "INSERT INTO vanilla.character \
             (account_id, name, race, class, gender, skin, face, hair_style, hair_color, \
              facial_hair, level, map, zone, position_x, position_y, position_z, orientation) \
             VALUES ($1, $2, 1, 1, 0, 0, 0, 0, 0, 0, 42, 0, 12, 0, 0, 0, 0) RETURNING guid",
        )
        .bind(account)
        .bind(name)
        .fetch_one(pool)
        .await?;
        Ok(u32::from_ne_bytes(guid.to_ne_bytes()))
    }

    /// The whole soft-delete contract, against the real schema: delete unlinks rather than removes,
    /// the row then LISTS as deleted (by guid and by name substring) while being invisible to the
    /// account, the freed name is immediately reusable, and a restore puts it back under its
    /// original name and account.
    ///
    /// This is also the type guard for the module: every statement here is a runtime
    /// `sqlx::query`, so nothing offline checks that `delete_date` is `bigint`,
    /// `delete_infos_account` is `integer` and `delete_infos_name` is text-shaped. A widening of
    /// any of them is invisible to `cargo check`, clippy and the whole unit suite.
    ///
    /// Destructive only on the two rows it inserts, both of which it removes on the way out.
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_soft_delete_round_trip_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = dev_pool().await?;

        // The column types every bind and decode below assumes.
        let types: Vec<(String, String)> = sqlx::query_as(
            "SELECT column_name::text, data_type::text FROM information_schema.columns
             WHERE table_schema = 'vanilla' AND table_name = 'character'
               AND column_name IN ('delete_date', 'delete_infos_account', 'delete_infos_name')
             ORDER BY column_name",
        )
        .fetch_all(&pool)
        .await?;
        assert_eq!(
            types,
            vec![
                ("delete_date".to_owned(), "bigint".to_owned()),
                ("delete_infos_account".to_owned(), "integer".to_owned()),
                ("delete_infos_name".to_owned(), "text".to_owned()),
            ],
            "the soft-delete writers bind i64 for the date and i32 for the account"
        );

        let account = 2_000_000_001_i32;
        let name = "Omgsoftdeltest";
        let guid = scratch_character(&pool, name, account).await?;
        let now = 1_700_000_000_i64;

        // Deleting UNLINKS: the row survives, blanked and stamped.
        assert!(soft_delete(&pool, u32::from_ne_bytes(account.to_ne_bytes()), guid, now).await?);
        let (live_name, live_account): (String, i32) =
            sqlx::query_as("SELECT name, account_id FROM vanilla.character WHERE guid = $1")
                .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
                .fetch_one(&pool)
                .await?;
        assert_eq!(
            (live_name.as_str(), live_account),
            ("", 0),
            "an unlinked character parks at account 0 with a blank name"
        );

        // A second soft delete is a no-op: the row is already deleted.
        assert!(
            !soft_delete(&pool, u32::from_ne_bytes(account.to_ne_bytes()), guid, now).await?,
            "soft-deleting an already-deleted character must not restamp it"
        );

        // It LISTS as deleted, found by guid and by a case-insensitive name fragment.
        let by_guid = list_deleted(&pool, Some(&guid.to_string()))
            .await?
            .expect("under the listing limit");
        assert_eq!(
            by_guid,
            vec![DeletedCharacter {
                guid,
                name: name.to_owned(),
                account_id: u32::from_ne_bytes(account.to_ne_bytes()),
                delete_date: now,
            }],
            "the listing must report the name and account the deletion stored"
        );
        let by_name = list_deleted(&pool, Some("SOFTDELTEST"))
            .await?
            .expect("under the listing limit");
        assert!(
            by_name.iter().any(|found| found.guid == guid),
            "an ILIKE substring of the deleted name must find it"
        );

        // The name is FREED: a new character may take it while the old row still holds it in
        // `delete_infos_name`. This is what the partial unique index buys.
        let squatter = scratch_character(&pool, name, account).await?;

        // Restoring under the original name is refused while the squatter holds it...
        assert_eq!(
            restore(&pool, guid, name, u32::from_ne_bytes(account.to_ne_bytes())).await?,
            RestoreOutcome::NameTaken,
            "a live character holding the name must block the restore"
        );
        // ...and succeeds once it is gone.
        assert!(delete_finally(&pool, squatter).await?);
        assert_eq!(
            restore(&pool, guid, name, u32::from_ne_bytes(account.to_ne_bytes())).await?,
            RestoreOutcome::Restored
        );
        let restored: (String, i32, Option<i64>) = sqlx::query_as(
            "SELECT name, account_id, delete_date FROM vanilla.character WHERE guid = $1",
        )
        .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            restored,
            (name.to_owned(), account, None),
            "a restore returns the name and account and clears the delete stamp"
        );
        // And it no longer lists.
        assert!(
            list_deleted(&pool, Some(&guid.to_string()))
                .await?
                .expect("under the listing limit")
                .is_empty()
        );
        // Restoring a live character is a no-op, distinguishable from a name clash.
        assert_eq!(
            restore(&pool, guid, name, u32::from_ne_bytes(account.to_ne_bytes())).await?,
            RestoreOutcome::NotDeleted
        );

        assert!(delete_finally(&pool, guid).await?);
        Ok(())
    }

    /// The whole database half of `Player::DeleteFromDB`, against the real schema.
    ///
    /// Every statement it exercises is a runtime `sqlx::query`, so nothing offline checks a single
    /// column width. The guid columns are the danger: the tables carved out of the character row
    /// keep the guid as `integer` while the ones holding a full `ObjectGuid` use `bigint`, and both
    /// are bound here. The first block pins all twenty-three of them against
    /// `information_schema.columns`; the rest proves the unwinding actually removes what it claims
    /// to, including the one ordering that a reviewer cannot see from the SQL — a returned COD
    /// attachment must survive the character row's `ON DELETE CASCADE`.
    ///
    /// Destructive only on the rows it inserts, all of which it removes on the way out.
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    #[expect(
        clippy::too_many_lines,
        reason = "one deletion end to end; splitting it would hide the ordering it exists to pin"
    )]
    async fn the_deletion_unwinding_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = dev_pool().await?;

        let types: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT table_name::text, column_name::text, data_type::text
             FROM information_schema.columns
             WHERE table_schema = 'vanilla' AND (
                  (table_name = 'character' AND column_name = 'account_id')
               OR (table_name = 'corpse' AND column_name IN ('owner_guid', 'map', 'instance'))
               OR (table_name = 'petition' AND column_name IN ('petition_guid', 'owner_guid'))
               OR (table_name = 'petition_sign'
                   AND column_name IN ('petition_guid', 'player_guid'))
               OR (table_name = 'mail' AND column_name IN ('id', 'message_type', 'sender_guid',
                   'receiver_guid', 'item_guid', 'has_items', 'cod'))
               OR (table_name = 'character_pet' AND column_name = 'owner_guid')
               OR (table_name = 'character_stable' AND column_name = 'owner_guid')
               OR (table_name = 'character_battleground_data' AND column_name = 'character_guid')
               OR (table_name = 'character_gifts' AND column_name = 'owner_guid')
               OR (table_name = 'character_instance' AND column_name = 'character_guid')
               OR (table_name = 'character_spell_cooldown' AND column_name = 'character_guid')
               OR (table_name = 'character_social'
                   AND column_name IN ('char_guid', 'contact_guid'))
             )
             ORDER BY table_name, column_name",
        )
        .fetch_all(&pool)
        .await?;
        let expected: Vec<(String, String, String)> = [
            ("character", "account_id", "integer"),
            ("character_battleground_data", "character_guid", "integer"),
            ("character_gifts", "owner_guid", "integer"),
            ("character_instance", "character_guid", "integer"),
            ("character_pet", "owner_guid", "bigint"),
            ("character_social", "char_guid", "bigint"),
            ("character_social", "contact_guid", "bigint"),
            ("character_spell_cooldown", "character_guid", "integer"),
            ("character_stable", "owner_guid", "bigint"),
            ("corpse", "instance", "integer"),
            ("corpse", "map", "integer"),
            ("corpse", "owner_guid", "integer"),
            ("mail", "cod", "integer"),
            ("mail", "has_items", "boolean"),
            ("mail", "id", "integer"),
            ("mail", "item_guid", "integer"),
            ("mail", "message_type", "smallint"),
            ("mail", "receiver_guid", "bigint"),
            ("mail", "sender_guid", "bigint"),
            ("petition", "owner_guid", "bigint"),
            ("petition", "petition_guid", "bigint"),
            ("petition_sign", "petition_guid", "bigint"),
            ("petition_sign", "player_guid", "bigint"),
        ]
        .into_iter()
        .map(|(table, column, kind)| (table.to_owned(), column.to_owned(), kind.to_owned()))
        .collect();
        assert_eq!(
            types, expected,
            "the deletion unwinding binds i32 for every `integer` guid and i64 for every `bigint` \
             one; a widening or a narrowing here silently strands rows"
        );

        // ---- the fixture: one character owning one of everything ------------------------------
        let account = 2_000_000_004_i32;
        let victim = scratch_character(&pool, "Omgunwindvictim", account).await?;
        let friend = scratch_character(&pool, "Omgunwindfriend", account).await?;
        let charter_owner = scratch_character(&pool, "Omgunwindowner", account).await?;
        let now = 1_700_000_000_i64;
        let narrow = i32::from_ne_bytes(victim.to_ne_bytes());
        let wide = i64::from(victim);

        // The two items: one attached to a COD mail (owned by the receiver while in transit), one
        // wrapped as a gift.
        let cod_item = 2_000_000_401_i32;
        let gift_item = 2_000_000_402_i32;
        for item in [cod_item, gift_item] {
            sqlx::query(
                "INSERT INTO vanilla.item_instance (item_guid, owner_guid, entry) \
                 VALUES ($1, $2, 2589)",
            )
            .bind(item)
            .bind(narrow)
            .execute(&pool)
            .await?;
        }
        sqlx::query(
            "INSERT INTO vanilla.character_gifts (item_guid, owner_guid, entry, flags) \
             VALUES ($1, $2, 2589, 0)",
        )
        .bind(gift_item)
        .bind(narrow)
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO vanilla.corpse \
             (owner_guid, map, position_x, position_y, position_z, orientation, death_time, \
              display_id, race, gender, skin, face, hair_style, hair_color, facial_hair, flags) \
             VALUES ($1, 0, 1, 2, 3, 0, $2, 57, 1, 0, 0, 0, 0, 0, 0, 0)",
        )
        .bind(narrow)
        .bind(now)
        .execute(&pool)
        .await?;
        // A charter somebody else owns and this character signed, and one this character owns with
        // somebody else's signature on it.
        let signed_charter = 2_000_000_411_i64;
        let owned_charter = 2_000_000_412_i64;
        sqlx::query(
            "INSERT INTO vanilla.petition (petition_guid, owner_guid, name) VALUES ($1,$2,$3)",
        )
        .bind(signed_charter)
        .bind(i64::from(charter_owner))
        .bind("Omgsigned")
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO vanilla.petition (petition_guid, owner_guid, name) VALUES ($1,$2,$3)",
        )
        .bind(owned_charter)
        .bind(wide)
        .bind("Omgowned")
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO vanilla.petition_sign (petition_guid, player_guid, account_id) \
             VALUES ($1, $2, 0)",
        )
        .bind(signed_charter)
        .bind(wide)
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO vanilla.petition_sign (petition_guid, player_guid, account_id) \
             VALUES ($1, $2, 0)",
        )
        .bind(owned_charter)
        .bind(i64::from(friend))
        .execute(&pool)
        .await?;
        // A COD parcel that must go home, and a plain letter that must not.
        let cod_mail = 2_000_000_421_i32;
        let plain_mail = 2_000_000_422_i32;
        sqlx::query(
            "INSERT INTO vanilla.mail \
             (id, message_type, sender_guid, receiver_guid, cod, item_guid, has_items, \
              deliver_time, expire_time) \
             VALUES ($1, 0, $2, $3, 500, $4, true, $5, $6)",
        )
        .bind(cod_mail)
        .bind(i64::from(friend))
        .bind(wide)
        .bind(cod_item)
        .bind(now)
        .bind(now + 100)
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO vanilla.mail \
             (id, message_type, sender_guid, receiver_guid, deliver_time, expire_time) \
             VALUES ($1, 0, $2, $3, $4, $5)",
        )
        .bind(plain_mail)
        .bind(i64::from(friend))
        .bind(wide)
        .bind(now)
        .bind(now + 100)
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO vanilla.character_pet \
             (pet_number, owner_guid, entry, pet_type, slot) VALUES (2000000431, $1, 416, 0, 0)",
        )
        .bind(wide)
        .execute(&pool)
        .await?;
        sqlx::query("INSERT INTO vanilla.character_stable (owner_guid, slots) VALUES ($1, 2)")
            .bind(wide)
            .execute(&pool)
            .await?;
        sqlx::query(
            "INSERT INTO vanilla.character_battleground_data \
             (character_guid, join_map, join_x, join_y, join_z) VALUES ($1, 0, 1, 2, 3)",
        )
        .bind(narrow)
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO vanilla.character_spell_cooldown \
             (character_guid, spell, expire_unix) VALUES ($1, 133, $2)",
        )
        .bind(narrow)
        .bind(now)
        .execute(&pool)
        .await?;
        // Both directions: this character's own list, and their entry on somebody else's.
        sqlx::query(
            "INSERT INTO vanilla.character_social (char_guid, contact_guid, is_ignore) \
             VALUES ($1, $2, false), ($2, $1, false)",
        )
        .bind(wide)
        .bind(i64::from(friend))
        .execute(&pool)
        .await?;

        // ---- the unwinding, in the order `delete_character_completely` runs it -----------------
        assert_eq!(
            owning_account(&pool, victim).await?,
            Some(u32::from_ne_bytes(account.to_ne_bytes())),
            "the anti-forgery probe must read the account off the live row"
        );
        assert_eq!(
            corpse_site(&pool, victim).await?,
            Some((0, 0)),
            "the corpse must be found so its map can be told to decay the body"
        );
        crate::entities::delete_corpse(&pool, victim).await?;

        assert_eq!(
            petitions_signed_by(&pool, victim).await?,
            vec![SignedPetition {
                petition_guid: u32::try_from(signed_charter)?,
                owner: charter_owner,
            }],
            "only the charter this character SIGNED is re-queried; the one they own is not"
        );
        remove_petitions_and_signs(&pool, victim).await?;
        let charters: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.petition WHERE petition_guid IN ($1, $2)",
        )
        .bind(signed_charter)
        .bind(owned_charter)
        .fetch_one(&pool)
        .await?;
        assert_eq!(charters, 1, "the owned charter goes, the signed one stays");
        let signatures: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.petition_sign WHERE petition_guid IN ($1, $2)",
        )
        .bind(signed_charter)
        .bind(owned_charter)
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            signatures, 0,
            "this character's signature goes, and so does every signature on the charter they owned"
        );

        assert_eq!(
            return_cod_mail(&pool, victim, now).await?,
            vec![friend],
            "the COD parcel bounces to its sender, who is reported so their mail icon lights"
        );
        let (receiver, cod): (i64, i32) =
            sqlx::query_as("SELECT receiver_guid, cod FROM vanilla.mail WHERE id = $1")
                .bind(cod_mail)
                .fetch_one(&pool)
                .await?;
        assert_eq!(
            (receiver, cod),
            (i64::from(friend), 0),
            "the bounced letter is addressed back to its sender with the COD cleared"
        );

        delete_owned_state(&pool, victim).await?;
        // Spelled out one statement at a time rather than assembled in a loop: `sqlx::query` takes
        // `&'static str`, which is precisely what stops a statement being built from runtime data.
        let pets: i64 =
            sqlx::query_scalar("SELECT count(*) FROM vanilla.character_pet WHERE owner_guid = $1")
                .bind(wide)
                .fetch_one(&pool)
                .await?;
        assert_eq!(pets, 0, "the pets go with their owner");
        let stable: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.character_stable WHERE owner_guid = $1",
        )
        .bind(wide)
        .fetch_one(&pool)
        .await?;
        assert_eq!(stable, 0, "the purchased stable slots go with their owner");
        let battleground: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.character_battleground_data WHERE character_guid = $1",
        )
        .bind(narrow)
        .fetch_one(&pool)
        .await?;
        assert_eq!(battleground, 0, "the battleground return point goes");
        let gifts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.character_gifts WHERE owner_guid = $1",
        )
        .bind(narrow)
        .fetch_one(&pool)
        .await?;
        assert_eq!(gifts, 0, "the wrapped gifts go");
        let cooldowns: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.character_spell_cooldown WHERE character_guid = $1",
        )
        .bind(narrow)
        .fetch_one(&pool)
        .await?;
        assert_eq!(cooldowns, 0, "the spell cooldowns go");
        let social: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.character_social WHERE char_guid = $1 OR contact_guid = $1",
        )
        .bind(wide)
        .fetch_one(&pool)
        .await?;
        assert_eq!(social, 0, "character_social goes in BOTH directions");
        let plain: i64 = sqlx::query_scalar("SELECT count(*) FROM vanilla.mail WHERE id = $1")
            .bind(plain_mail)
            .fetch_one(&pool)
            .await?;
        assert_eq!(plain, 0, "the mailbox goes with the character");

        assert!(delete_finally(&pool, victim).await?);

        // The ordering this whole test exists for: `item_instance.owner_guid` cascades from the
        // character row, so the returned parcel only survives because its ownership moved BEFORE
        // the row went. The gift, whose owner never moved, is destroyed with it.
        let survivors: Vec<i32> = sqlx::query_scalar(
            "SELECT item_guid FROM vanilla.item_instance WHERE item_guid IN ($1, $2)",
        )
        .bind(cod_item)
        .bind(gift_item)
        .fetch_all(&pool)
        .await?;
        assert_eq!(
            survivors,
            vec![cod_item],
            "a returned COD attachment must outlive the character row; an unmoved item must not"
        );

        // ---- cleanup: only rows this test created ---------------------------------------------
        sqlx::query("DELETE FROM vanilla.mail WHERE id = $1")
            .bind(cod_mail)
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM vanilla.item_instance WHERE item_guid = $1")
            .bind(cod_item)
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM vanilla.petition WHERE petition_guid = $1")
            .bind(signed_charter)
            .execute(&pool)
            .await?;
        assert!(delete_finally(&pool, friend).await?);
        assert!(delete_finally(&pool, charter_owner).await?);
        Ok(())
    }

    /// The `CharDelete.KeepDays` boundary, against the real schema: the sweep's predicate is a
    /// STRICT `<`, so a character deleted exactly `keep_days` ago survives and one deleted a
    /// second earlier does not.
    ///
    /// Destructive only on the three rows it inserts.
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_keep_days_sweep_boundary_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = dev_pool().await?;
        let account = 2_000_000_002_i32;
        let owner = u32::from_ne_bytes(account.to_ne_bytes());
        let now = 1_700_000_000_i64;
        let keep_days = 30_u32;
        let cutoff = keep_days_cutoff(now, keep_days);

        // Three characters, deleted a second before the cutoff, exactly on it, and a second after.
        let stale = scratch_character(&pool, "Omgsweepstale", account).await?;
        let exact = scratch_character(&pool, "Omgsweepexact", account).await?;
        let fresh = scratch_character(&pool, "Omgsweepfresh", account).await?;
        assert!(soft_delete(&pool, owner, stale, cutoff - 1).await?);
        assert!(soft_delete(&pool, owner, exact, cutoff).await?);
        assert!(soft_delete(&pool, owner, fresh, cutoff + 1).await?);

        let expired: Vec<u32> = deleted_before(&pool, cutoff)
            .await?
            .into_iter()
            .map(|(guid, _account)| guid)
            .collect();
        assert!(
            expired.contains(&stale),
            "a character deleted before the cutoff is swept"
        );
        assert!(
            !expired.contains(&exact),
            "the predicate is a strict `<`: a character deleted exactly keep_days ago survives"
        );
        assert!(
            !expired.contains(&fresh),
            "a character deleted after the cutoff survives"
        );

        // The account each expired row is reported under is the one the deletion stored, not the
        // blanked 0 the row now carries — that is what the sweep hands to `DeleteFromDB`.
        let owners: Vec<u32> = deleted_before(&pool, cutoff)
            .await?
            .into_iter()
            .filter(|&(guid, _)| guid == stale)
            .map(|(_, account)| account)
            .collect();
        assert_eq!(owners, vec![owner]);

        for guid in [stale, exact, fresh] {
            assert!(delete_finally(&pool, guid).await?);
        }
        Ok(())
    }
}
