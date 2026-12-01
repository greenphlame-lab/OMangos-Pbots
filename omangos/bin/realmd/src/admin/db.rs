//! The account-administration SQL operations behind the gRPC [`AdminService`](super::AdminServer).
//!
//! These mirror CMaNGOS `AccountMgr` against `realm.account` and the ban tables, plus a read-only
//! `realm.list` view and a cross-schema `vanilla.character` read. Like the rest of realmd
//! (`server.rs`), they use the runtime `sqlx::query`/`query_as` API with manual row mapping rather
//! than the checked macros, so no `.sqlx` offline-cache entry is needed.

use std::net::IpAddr;

use sqlx::PgPool;

use super::AdminError;

/// An account's admin-visible state (never its SRP secrets or session key).
pub struct AccountInfo {
    pub id: i32,
    pub username: String,
    pub email: String,
    pub security_level: i32,
    pub expansion: i32,
    pub locked: bool,
    pub locked_ip: String,
    pub banned: bool,
    pub last_login: i64,
    pub created_at: i64,
    pub is_bot: bool,
    pub last_ip: String,
    pub failed_logins: i32,
    /// Unix seconds; 0 when not muted (a mute that already ran out reads 0 too).
    pub mute_until: i64,
    pub locale: String,
    /// The active ban, `None` exactly when [`Self::banned`] is false.
    pub ban: Option<BanInfo>,
    /// Every character the account owns, soft-deleted ones included (and marked).
    pub characters: Vec<CharacterActivity>,
    pub character_counts: Vec<RealmCharacterCount>,
}

/// An account's active ban row (`realm.account_banned`).
pub struct BanInfo {
    pub reason: String,
    pub banned_by: String,
    pub banned_at: i64,
    /// Unix seconds; 0 = permanent.
    pub expires_at: i64,
}

/// An account's character count on one realm (`realm.character_count`).
pub struct RealmCharacterCount {
    pub realm_id: i32,
    pub realm_name: String,
    pub count: i32,
}

/// One character's last-played summary — the row shape shared by `account list`
/// ([`list_account_activity`]) and `account get` ([`get_account`]), so the two views agree.
pub struct CharacterActivity {
    pub name: String,
    pub level: i32,
    pub race: i32,
    pub class: i32,
    /// Unix seconds; 0 = never logged out.
    pub logout_time: i64,
    /// Soft-deleted (`vanilla.character.delete_date` set).
    pub deleted: bool,
}

/// The `vanilla.character` columns (aliased `c`) both character views select, in
/// [`CharacterActivityRow`] order. Every column is read nullable because `account list` reaches
/// them through a LEFT JOIN, where an account without characters yields an all-NULL character.
/// A macro rather than a `const` so `concat!` keeps each query a `&'static str` (sqlx's
/// `SqlSafeStr`), with nothing assembled at run time.
macro_rules! character_activity_columns {
    () => {
        "c.name, c.level, c.race, c.class, c.logout_time, \
         (c.delete_date IS NOT NULL) AS deleted"
    };
}

/// The raw `character_activity_columns!()`; `name` is NULL when there is no character.
#[derive(sqlx::FromRow)]
struct CharacterActivityRow {
    name: Option<String>,
    level: Option<i16>,
    race: Option<i16>,
    class: Option<i16>,
    logout_time: Option<i64>,
    deleted: Option<bool>,
}

impl CharacterActivityRow {
    /// The character this row holds, or `None` for a LEFT JOIN's character-less account row.
    fn into_character(self) -> Option<CharacterActivity> {
        Some(CharacterActivity {
            name: self.name?,
            level: self.level.map_or(0, i32::from),
            race: self.race.map_or(0, i32::from),
            class: self.class.map_or(0, i32::from),
            logout_time: self.logout_time.unwrap_or(0),
            deleted: self.deleted.unwrap_or(false),
        })
    }
}

/// Which accounts [`list_account_activity`] covers, by `realm.account.kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KindFilter {
    Player,
    Bot,
    All,
}

impl KindFilter {
    /// The `realm.account_kind` label to match, or `None` for every kind.
    fn kind_label(self) -> Option<&'static str> {
        match self {
            Self::Player => Some("player"),
            Self::Bot => Some("bot"),
            Self::All => None,
        }
    }
}

/// One `account list` row: an account and one of its live characters (or none).
pub struct AccountActivity {
    pub username: String,
    pub is_bot: bool,
    pub last_login: i64,
    pub character: Option<CharacterActivity>,
}

/// The raw [`AccountActivity`] columns.
#[derive(sqlx::FromRow)]
struct AccountActivityRow {
    username: String,
    is_bot: bool,
    last_login: Option<i64>,
    #[sqlx(flatten)]
    character: CharacterActivityRow,
}

/// One of an account's characters (read-only, from the world-owned `vanilla` schema).
pub struct CharacterInfo {
    pub guid: i32,
    pub name: String,
    pub race: i32,
    pub class: i32,
    pub gender: i32,
    pub level: i32,
}

/// One realm in the admin view of the realm list.
pub struct RealmInfo {
    pub id: i32,
    pub name: String,
    pub address: String,
    pub port: i32,
    pub realm_type: i32,
    pub flags: i32,
    pub client_builds: Vec<i32>,
    pub grpc_port: i32,
}

/// The editable realm fields, shared by [`create_realm`] and [`update_realm`] (the runtime-only
/// columns keep their DB defaults).
pub struct RealmInput {
    pub name: String,
    pub address: String,
    pub port: i32,
    pub realm_type: i32,
    pub flags: i32,
    pub client_builds: Vec<i32>,
    pub grpc_port: i32,
}

/// Rejects an empty or over-16-code-point name (mirrors `AOR_NAME_TOO_LONG`).
fn validate_name(name: &str) -> Result<(), AdminError> {
    if name.is_empty() {
        return Err(AdminError::InvalidArgument(
            "account name is empty".to_owned(),
        ));
    }
    if name.chars().count() > 16 {
        return Err(AdminError::InvalidArgument(
            "account name exceeds 16 characters".to_owned(),
        ));
    }
    Ok(())
}

/// Rejects an empty or over-16-code-point password (mirrors `AOR_PASS_TOO_LONG`).
fn validate_password(password: &str) -> Result<(), AdminError> {
    if password.is_empty() {
        return Err(AdminError::InvalidArgument("password is empty".to_owned()));
    }
    if password.chars().count() > 16 {
        return Err(AdminError::InvalidArgument(
            "password exceeds 16 characters".to_owned(),
        ));
    }
    Ok(())
}

/// Resolves an account id by case-insensitive name, or [`AdminError::AccountNotFound`].
async fn account_id(pool: &PgPool, name: &str) -> Result<i32, AdminError> {
    let row: Option<(i32,)> =
        sqlx::query_as("SELECT id FROM realm.account WHERE lower(username) = lower($1)")
            .bind(name)
            .fetch_optional(pool)
            .await?;
    row.map(|(id,)| id).ok_or(AdminError::AccountNotFound)
}

/// Creates an account with a freshly generated SRP6 salt + verifier. upstream: `AccountMgr::CreateAccount`.
pub async fn create_account(
    pool: &PgPool,
    name: &str,
    password: &str,
    email: &str,
) -> Result<AccountInfo, AdminError> {
    validate_name(name)?;
    validate_password(password)?;
    let credentials = auth::make_credentials(name, password)?;
    let email = (!email.is_empty()).then_some(email);
    let result = sqlx::query(
        "INSERT INTO realm.account (username, salt, password_verifier, email) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(name)
    .bind(&credentials.salt[..])
    .bind(&credentials.verifier[..])
    .bind(email)
    .execute(pool)
    .await;
    match result {
        Ok(_) => get_account(pool, name).await,
        Err(sqlx::Error::Database(err)) if err.is_unique_violation() => {
            Err(AdminError::AccountExists)
        }
        Err(err) => Err(AdminError::Db(err)),
    }
}

/// Reads the web portal's runtime registration switch (`portal.settings.registration_open`).
///
/// realmd owns this row (migration `0003_portal_settings`); the portal only reads it.
pub async fn registration_open(pool: &PgPool) -> Result<bool, AdminError> {
    let (open,): (bool,) =
        sqlx::query_as("SELECT registration_open FROM portal.settings WHERE id = 1")
            .fetch_one(pool)
            .await?;
    Ok(open)
}

/// Opens or closes portal registration at runtime, returning the new value.
pub async fn set_registration_open(pool: &PgPool, open: bool) -> Result<bool, AdminError> {
    sqlx::query(
        "UPDATE portal.settings SET registration_open = $1, updated_at = now() WHERE id = 1",
    )
    .bind(open)
    .execute(pool)
    .await?;
    Ok(open)
}

/// The raw `realm.account` columns [`get_account`] reads (timestamps as unix seconds).
#[derive(sqlx::FromRow)]
struct AccountRow {
    id: i32,
    username: String,
    email: Option<String>,
    security_level: i16,
    expansion: i16,
    locked: bool,
    locked_ip: Option<String>,
    last_login: Option<i64>,
    created_at: Option<i64>,
    is_bot: bool,
    last_ip: Option<String>,
    failed_logins: i32,
    mute_until: i64,
    locale: String,
}

/// Loads an account's admin-visible state: the account row, its active ban, its characters (with
/// soft-deleted ones marked) and its per-realm character counts. upstream: the console
/// account-info reads. Returns [`AdminError::AccountNotFound`] when there is no such account.
pub async fn get_account(pool: &PgPool, name: &str) -> Result<AccountInfo, AdminError> {
    let row: Option<AccountRow> = sqlx::query_as(
        "SELECT a.id, a.username, a.email, a.security_level, a.expansion, a.locked, \
                host(a.locked_ip) AS locked_ip, \
                extract(epoch FROM a.last_login)::bigint AS last_login, \
                extract(epoch FROM a.created_at)::bigint AS created_at, \
                a.kind = 'bot' AS is_bot, host(a.last_ip) AS last_ip, a.failed_logins, \
                CASE WHEN a.mute_until > now() \
                     THEN extract(epoch FROM a.mute_until)::bigint ELSE 0 END AS mute_until, \
                a.locale::text AS locale \
         FROM realm.account a WHERE lower(a.username) = lower($1)",
    )
    .bind(name)
    .fetch_optional(pool)
    .await?;
    let row = row.ok_or(AdminError::AccountNotFound)?;

    // The ban that makes the account banned now: active, and either unexpired or permanent
    // (`expires_at = banned_at`, the C++ `bandate = unbandate` convention). The newest wins when
    // several overlap.
    let ban: Option<(String, String, i64, i64, bool)> = sqlx::query_as(
        "SELECT reason, banned_by, extract(epoch FROM banned_at)::bigint, \
                extract(epoch FROM expires_at)::bigint, expires_at = banned_at \
         FROM realm.account_banned \
         WHERE account_id = $1 AND active AND (expires_at > now() OR expires_at = banned_at) \
         ORDER BY banned_at DESC, id DESC LIMIT 1",
    )
    .bind(row.id)
    .fetch_optional(pool)
    .await?;
    let ban = ban.map(
        |(reason, banned_by, banned_at, expires_at, permanent)| BanInfo {
            reason,
            banned_by,
            banned_at,
            expires_at: if permanent { 0 } else { expires_at },
        },
    );

    let characters: Vec<CharacterActivityRow> = sqlx::query_as(concat!(
        "SELECT ",
        character_activity_columns!(),
        " FROM vanilla.character c \
         WHERE c.account_id = $1 \
         ORDER BY c.delete_date IS NOT NULL, c.logout_time DESC, c.name"
    ))
    .bind(row.id)
    .fetch_all(pool)
    .await?;

    let counts: Vec<(i32, String, i16)> = sqlx::query_as(
        "SELECT cc.realm_id, l.name, cc.character_count \
         FROM realm.character_count cc JOIN realm.list l ON l.id = cc.realm_id \
         WHERE cc.account_id = $1 ORDER BY cc.realm_id",
    )
    .bind(row.id)
    .fetch_all(pool)
    .await?;

    Ok(AccountInfo {
        id: row.id,
        username: row.username,
        email: row.email.unwrap_or_default(),
        security_level: i32::from(row.security_level),
        expansion: i32::from(row.expansion),
        locked: row.locked,
        locked_ip: row.locked_ip.unwrap_or_default(),
        banned: ban.is_some(),
        last_login: row.last_login.unwrap_or(0),
        created_at: row.created_at.unwrap_or(0),
        is_bot: row.is_bot,
        last_ip: row.last_ip.unwrap_or_default(),
        failed_logins: row.failed_logins,
        mute_until: row.mute_until,
        locale: row.locale,
        ban,
        characters: characters
            .into_iter()
            .filter_map(CharacterActivityRow::into_character)
            .collect(),
        character_counts: counts
            .into_iter()
            .map(|(realm_id, realm_name, count)| RealmCharacterCount {
                realm_id,
                realm_name,
                count: i32::from(count),
            })
            .collect(),
    })
}

/// Every account the `kind` filter allows (or just `account`, matched case-insensitively) with its
/// live characters: one row per character, plus one character-less row for an account that owns
/// none, so every account appears. Soft-deleted characters are skipped. Newest account login first,
/// then each account's rows together (accounts sharing a login time stay unmixed), its most recently
/// logged-out character first. `limit` caps the rows (0 = no cap).
/// No upstream analogue — an omangos operator view. Fails [`AdminError::AccountNotFound`] when
/// `account` names no account, and [`AdminError::InvalidArgument`] on a negative `limit`.
pub async fn list_account_activity(
    pool: &PgPool,
    account: &str,
    kind: KindFilter,
    limit: i32,
) -> Result<Vec<AccountActivity>, AdminError> {
    let limit = match limit {
        0 => None,
        1.. => Some(i64::from(limit)),
        _ => {
            return Err(AdminError::InvalidArgument(
                "limit must not be negative".to_owned(),
            ));
        }
    };
    if !account.is_empty() {
        account_id(pool, account).await?;
    }
    let rows: Vec<AccountActivityRow> = sqlx::query_as(concat!(
        "SELECT a.username, a.kind = 'bot' AS is_bot, \
                extract(epoch FROM a.last_login)::bigint AS last_login, ",
        character_activity_columns!(),
        " FROM realm.account a \
         LEFT JOIN vanilla.character c ON c.account_id = a.id AND c.delete_date IS NULL \
         WHERE ($1 = '' OR lower(a.username) = lower($1)) \
           AND ($2::text IS NULL OR a.kind::text = $2) \
         ORDER BY a.last_login DESC NULLS LAST, lower(a.username), \
                  c.logout_time DESC NULLS LAST, c.name \
         LIMIT $3"
    ))
    .bind(account)
    .bind(kind.kind_label())
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| AccountActivity {
            username: row.username,
            is_bot: row.is_bot,
            last_login: row.last_login.unwrap_or(0),
            character: row.character.into_character(),
        })
        .collect())
}

/// Replaces an account's password (fresh salt+verifier) and clears its session key so a stale
/// reconnect token cannot outlive the change. upstream: `AccountMgr::ChangePassword`.
pub async fn set_password(pool: &PgPool, name: &str, new_password: &str) -> Result<(), AdminError> {
    validate_password(new_password)?;
    let credentials = auth::make_credentials(name, new_password)?;
    let result = sqlx::query(
        "UPDATE realm.account SET salt = $1, password_verifier = $2, session_key = NULL \
         WHERE lower(username) = lower($3)",
    )
    .bind(&credentials.salt[..])
    .bind(&credentials.verifier[..])
    .bind(name)
    .execute(pool)
    .await?;
    require_one(result.rows_affected())
}

/// Sets an account's GM/security tier. upstream: `.account set gmlevel`.
pub async fn set_gm_level(pool: &PgPool, name: &str, level: i32) -> Result<(), AdminError> {
    let level = i16::try_from(level)
        .map_err(|_err| AdminError::InvalidArgument("security level out of range".to_owned()))?;
    let result = sqlx::query(
        "UPDATE realm.account SET security_level = $1 WHERE lower(username) = lower($2)",
    )
    .bind(level)
    .bind(name)
    .execute(pool)
    .await?;
    require_one(result.rows_affected())
}

/// Sets an account's expansion (addon) level. upstream: `.account set addon`.
pub async fn set_expansion(pool: &PgPool, name: &str, expansion: i32) -> Result<(), AdminError> {
    let expansion = i16::try_from(expansion)
        .map_err(|_err| AdminError::InvalidArgument("expansion out of range".to_owned()))?;
    let result =
        sqlx::query("UPDATE realm.account SET expansion = $1 WHERE lower(username) = lower($2)")
            .bind(expansion)
            .bind(name)
            .execute(pool)
            .await?;
    require_one(result.rows_affected())
}

/// Locks an account, optionally pinning it to `locked_ip` (empty = lock without an IP).
/// upstream: `.account lock`.
pub async fn lock_account(pool: &PgPool, name: &str, locked_ip: &str) -> Result<(), AdminError> {
    let ip = if locked_ip.is_empty() {
        None
    } else {
        Some(parse_ip(locked_ip)?.to_string())
    };
    let result = sqlx::query(
        "UPDATE realm.account SET locked = true, locked_ip = $1::inet WHERE lower(username) = lower($2)",
    )
    .bind(ip)
    .bind(name)
    .execute(pool)
    .await?;
    require_one(result.rows_affected())
}

/// Clears an account's IP lock. upstream: `.account unlock`.
pub async fn unlock_account(pool: &PgPool, name: &str) -> Result<(), AdminError> {
    let result = sqlx::query(
        "UPDATE realm.account SET locked = false, locked_ip = NULL WHERE lower(username) = lower($1)",
    )
    .bind(name)
    .execute(pool)
    .await?;
    require_one(result.rows_affected())
}

/// Bans an account: `duration_secs == 0` is permanent (`expires_at = banned_at`). upstream: the
/// `account_banned` insert in `record_failed_login`.
pub async fn ban_account(
    pool: &PgPool,
    name: &str,
    reason: &str,
    duration_secs: i64,
    banned_by: &str,
) -> Result<(), AdminError> {
    let id = account_id(pool, name).await?;
    sqlx::query(
        "INSERT INTO realm.account_banned \
         (account_id, banned_at, expires_at, banned_by, reason, active) \
         VALUES ($1, now(), now() + make_interval(secs => $2), $3, $4, true)",
    )
    .bind(id)
    .bind(clamp_secs(duration_secs))
    .bind(default_actor(banned_by))
    .bind(reason)
    .execute(pool)
    .await?;
    Ok(())
}

/// Lifts every active ban on an account (idempotent). upstream: `.unban account`.
pub async fn unban_account(pool: &PgPool, name: &str, unbanned_by: &str) -> Result<(), AdminError> {
    let id = account_id(pool, name).await?;
    sqlx::query(
        "UPDATE realm.account_banned SET active = false, unbanned_at = now(), unbanned_by = $2 \
         WHERE account_id = $1 AND active = true",
    )
    .bind(id)
    .bind(default_actor(unbanned_by))
    .execute(pool)
    .await?;
    Ok(())
}

/// Bans a source IP. upstream: the `ip_banned` insert in `record_failed_login`.
pub async fn ban_ip(
    pool: &PgPool,
    ip: &str,
    reason: &str,
    duration_secs: i64,
    banned_by: &str,
) -> Result<(), AdminError> {
    let ip = parse_ip(ip)?;
    sqlx::query(
        "INSERT INTO realm.ip_banned (ip, banned_at, expires_at, banned_by, reason) \
         VALUES ($1::inet, now(), now() + make_interval(secs => $2), $3, $4)",
    )
    .bind(ip.to_string())
    .bind(clamp_secs(duration_secs))
    .bind(default_actor(banned_by))
    .bind(reason)
    .execute(pool)
    .await?;
    Ok(())
}

/// Lifts an IP ban (idempotent). upstream: `.unban ip`.
pub async fn unban_ip(pool: &PgPool, ip: &str) -> Result<(), AdminError> {
    let ip = parse_ip(ip)?;
    sqlx::query("DELETE FROM realm.ip_banned WHERE ip = $1::inet")
        .bind(ip.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

/// Lists an account's characters (read-only, cross-schema). upstream: `.account characters`.
pub async fn list_characters(pool: &PgPool, name: &str) -> Result<Vec<CharacterInfo>, AdminError> {
    let id = account_id(pool, name).await?;
    let rows: Vec<(i32, String, i16, i16, i16, i16)> = sqlx::query_as(
        "SELECT guid, name, race, class, gender, level FROM vanilla.character \
         WHERE account_id = $1 ORDER BY guid",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(guid, name, race, class, gender, level)| CharacterInfo {
            guid,
            name,
            race: i32::from(race),
            class: i32::from(class),
            gender: i32::from(gender),
            level: i32::from(level),
        })
        .collect())
}

/// Deletes an account. Refuses if it still owns characters unless `force`, which first deletes the
/// account's `vanilla.character` rows in the same transaction. upstream: `AccountMgr::DeleteAccount`
/// (adapted: full character teardown is the world server's job — `force` is an admin escape hatch).
pub async fn delete_account(pool: &PgPool, name: &str, force: bool) -> Result<(), AdminError> {
    let id = account_id(pool, name).await?;
    let (characters,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM vanilla.character WHERE account_id = $1")
            .bind(id)
            .fetch_one(pool)
            .await?;
    if characters > 0 && !force {
        return Err(AdminError::HasCharacters);
    }
    let mut tx = pool.begin().await?;
    if force {
        sqlx::query("DELETE FROM vanilla.character WHERE account_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    // `realm.account_banned` / `realm.character_count` cascade on delete within the realm schema.
    sqlx::query("DELETE FROM realm.account WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Deletes EVERY server-side playerbot in one transaction and returns the
/// `(accounts, characters, registry_rows)` counts removed: the `vanilla.character` rows of every
/// `kind='bot'` account (cascading their owned inventory/spell/skill/... rows), the
/// `vanilla.ai_playerbot_random_bots` registry, and the bot accounts themselves. The `kind='bot'`
/// filter is exactly the one the world's random-bot factory uses, so a real player account is never
/// touched. Intended to run with the world server STOPPED — the random-bot manager rebuilds a fresh
/// pool on the next start (so the bots pick up any creation-time changes, e.g. the granted taxi
/// network). No upstream analogue — an omangos living-world admin op.
pub async fn wipe_bots(pool: &PgPool) -> Result<(i64, i64, i64), AdminError> {
    let mut tx = pool.begin().await?;
    let characters = sqlx::query(
        "DELETE FROM vanilla.character \
         WHERE account_id IN (SELECT id FROM realm.account WHERE kind = 'bot')",
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let registry = sqlx::query("DELETE FROM vanilla.ai_playerbot_random_bots")
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let accounts = sqlx::query("DELETE FROM realm.account WHERE kind = 'bot'")
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    Ok((
        i64::try_from(accounts).unwrap_or(i64::MAX),
        i64::try_from(characters).unwrap_or(i64::MAX),
        i64::try_from(registry).unwrap_or(i64::MAX),
    ))
}

/// The raw realm columns:
/// `(id, name, address, port, realm_type, flags, client_builds, grpc_port)`.
type RealmListRow = (i32, String, String, i32, i16, i16, Vec<i32>, i32);

impl From<RealmListRow> for RealmInfo {
    fn from(row: RealmListRow) -> Self {
        let (id, name, address, port, realm_type, flags, client_builds, grpc_port) = row;
        Self {
            id,
            name,
            address,
            port,
            realm_type: i32::from(realm_type),
            flags: i32::from(flags),
            client_builds,
            grpc_port,
        }
    }
}

/// Rejects an empty or over-255-char realm name (`realm.list.name` is `text UNIQUE`, but a sane cap
/// keeps a fat-fingered paste out of the list).
fn validate_realm_name(name: &str) -> Result<(), AdminError> {
    if name.trim().is_empty() {
        return Err(AdminError::InvalidArgument(
            "realm name is empty".to_owned(),
        ));
    }
    if name.chars().count() > 255 {
        return Err(AdminError::InvalidArgument(
            "realm name exceeds 255 characters".to_owned(),
        ));
    }
    Ok(())
}

/// Maps a unique-violation on `realm.list.name` to [`AdminError::RealmExists`]; passes other errors
/// through.
fn realm_name_conflict(err: sqlx::Error) -> AdminError {
    match err.as_database_error() {
        Some(db_err) if db_err.is_unique_violation() => AdminError::RealmExists,
        _ => AdminError::Db(err),
    }
}

/// Registers a new realm. upstream: a row inserted into `realm.list` (`dbtool bootstrap`'s job).
pub async fn create_realm(pool: &PgPool, input: &RealmInput) -> Result<RealmInfo, AdminError> {
    validate_realm_name(&input.name)?;
    let row: RealmListRow = sqlx::query_as(
        "INSERT INTO realm.list \
            (name, address, port, realm_type, flags, client_builds, grpc_port) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         RETURNING id, name, address, port, realm_type, flags, client_builds, grpc_port",
    )
    .bind(&input.name)
    .bind(&input.address)
    .bind(input.port)
    .bind(i16::try_from(input.realm_type).unwrap_or(0))
    .bind(i16::try_from(input.flags).unwrap_or(0))
    .bind(&input.client_builds)
    .bind(input.grpc_port)
    .fetch_one(pool)
    .await
    .map_err(realm_name_conflict)?;
    Ok(row.into())
}

/// Updates an existing realm by id, or [`AdminError::RealmNotFound`] when no such realm exists.
pub async fn update_realm(
    pool: &PgPool,
    id: i32,
    input: &RealmInput,
) -> Result<RealmInfo, AdminError> {
    validate_realm_name(&input.name)?;
    let row: Option<RealmListRow> = sqlx::query_as(
        "UPDATE realm.list SET \
            name = $2, address = $3, port = $4, realm_type = $5, flags = $6, \
            client_builds = $7, grpc_port = $8 \
         WHERE id = $1 \
         RETURNING id, name, address, port, realm_type, flags, client_builds, grpc_port",
    )
    .bind(id)
    .bind(&input.name)
    .bind(&input.address)
    .bind(input.port)
    .bind(i16::try_from(input.realm_type).unwrap_or(0))
    .bind(i16::try_from(input.flags).unwrap_or(0))
    .bind(&input.client_builds)
    .bind(input.grpc_port)
    .fetch_optional(pool)
    .await
    .map_err(realm_name_conflict)?;
    row.map(RealmInfo::from).ok_or(AdminError::RealmNotFound)
}

/// Deletes a realm by id (cascading its `character_count`/`uptime` rows), or
/// [`AdminError::RealmNotFound`] when no such realm exists.
pub async fn delete_realm(pool: &PgPool, id: i32) -> Result<(), AdminError> {
    let result = sqlx::query("DELETE FROM realm.list WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        Err(AdminError::RealmNotFound)
    } else {
        Ok(())
    }
}

/// Usernames matching an optional case-insensitive `prefix`, capped at `limit` (a sane default when
/// `limit` is 0 or out of range). For admin-client autocomplete.
pub async fn list_accounts(
    pool: &PgPool,
    prefix: &str,
    limit: i32,
) -> Result<Vec<String>, AdminError> {
    let cap = if (1..=500).contains(&limit) {
        limit
    } else {
        200
    };
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT username FROM realm.account \
         WHERE $1 = '' OR lower(username) LIKE lower($1) || '%' \
         ORDER BY username LIMIT $2",
    )
    .bind(prefix)
    .bind(i64::from(cap))
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(username,)| username).collect())
}

/// The admin view of the realm list: every realm, unfiltered (unlike the login `load_realms`).
pub async fn list_realms(pool: &PgPool) -> Result<Vec<RealmInfo>, AdminError> {
    let rows: Vec<RealmListRow> = sqlx::query_as(
        "SELECT id, name, address, port, realm_type, flags, client_builds, grpc_port \
         FROM realm.list ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(RealmInfo::from).collect())
}

/// Maps a 0-rows-affected update to [`AdminError::AccountNotFound`].
fn require_one(rows_affected: u64) -> Result<(), AdminError> {
    if rows_affected == 0 {
        Err(AdminError::AccountNotFound)
    } else {
        Ok(())
    }
}

/// A ban duration in seconds clamped to the non-negative `int4` `make_interval` argument.
fn clamp_secs(duration_secs: i64) -> i32 {
    i32::try_from(duration_secs.max(0)).unwrap_or(i32::MAX)
}

/// The actor recorded on a ban/unban; defaults to `admin` when the caller left it blank.
fn default_actor(actor: &str) -> &str {
    if actor.is_empty() { "admin" } else { actor }
}

/// Parses an IP, mapping a malformed one to [`AdminError::InvalidArgument`].
fn parse_ip(ip: &str) -> Result<IpAddr, AdminError> {
    ip.parse()
        .map_err(|_err| AdminError::InvalidArgument(format!("invalid IP address: {ip}")))
}

// ---------------------------------------------------------------------------------------------
// Downloads (`portal.download`) — the files a realm advertises to its players.
//
// Not an upstream port: cmangos has no web portal. realmd owns this table the same way it owns
// `portal.settings` (see migration 0003); the portal only reads it.
// ---------------------------------------------------------------------------------------------

/// What a download is, which decides the section the portal files it under.
///
/// Stored as the lowercase text in `portal.download.kind` rather than an integer, so the column
/// reads the same in `psql` as it does in `mangos-admin download list`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DownloadKind {
    /// A game client.
    #[default]
    Client,
    /// An addon or interface pack.
    Addons,
    /// A launcher, patcher, or other utility.
    Tools,
    /// A data patch applied to an existing install.
    Patch,
}

impl DownloadKind {
    /// The `portal.download.kind` text for this variant.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Addons => "addons",
            Self::Tools => "tools",
            Self::Patch => "patch",
        }
    }
}

impl std::str::FromStr for DownloadKind {
    type Err = AdminError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "client" => Ok(Self::Client),
            "addons" => Ok(Self::Addons),
            "tools" => Ok(Self::Tools),
            "patch" => Ok(Self::Patch),
            other => Err(AdminError::InvalidArgument(format!(
                "unknown download kind {other:?}"
            ))),
        }
    }
}

/// Which platform a download is built for, which picks the portal's row icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DownloadPlatform {
    /// Platform-neutral (an addon pack, a document) — not "unknown".
    #[default]
    Any,
    Windows,
    Macos,
    Linux,
}

impl DownloadPlatform {
    /// The `portal.download.platform` text for this variant.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
        }
    }
}

impl std::str::FromStr for DownloadPlatform {
    type Err = AdminError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "any" => Ok(Self::Any),
            "windows" => Ok(Self::Windows),
            "macos" => Ok(Self::Macos),
            "linux" => Ok(Self::Linux),
            other => Err(AdminError::InvalidArgument(format!(
                "unknown download platform {other:?}"
            ))),
        }
    }
}

/// Which downloads a listing covers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DownloadScope {
    /// Every download: every realm's, plus the site-wide set.
    All,
    /// One realm's downloads.
    Realm(i32),
    /// The site-wide downloads — the rows with a NULL `realm_id`.
    SiteWide,
}

impl DownloadScope {
    /// The `realm_id` this scope filters on, or `None` for the site-wide set. Meaningless for
    /// [`Self::All`], whose query short-circuits before consulting it.
    fn realm_id(self) -> Option<i32> {
        match self {
            Self::Realm(id) => Some(id),
            Self::All | Self::SiteWide => None,
        }
    }
}

/// One row of `portal.download`.
pub struct DownloadInfo {
    pub id: i32,
    /// The realm it belongs to, or `None` for a site-wide download.
    pub realm_id: Option<i32>,
    pub label: String,
    pub url: String,
    pub kind: DownloadKind,
    pub platform: DownloadPlatform,
    pub note: String,
    pub sort_order: i32,
}

/// The editable download fields, shared by [`create_download`] and [`update_download`].
pub struct DownloadInput {
    pub realm_id: Option<i32>,
    pub label: String,
    pub url: String,
    pub kind: DownloadKind,
    pub platform: DownloadPlatform,
    pub note: String,
    pub sort_order: i32,
}

/// The raw download columns: `(id, realm_id, label, url, kind, platform, note, sort_order)`.
type DownloadListRow = (
    i32,
    Option<i32>,
    String,
    String,
    String,
    String,
    String,
    i32,
);

impl TryFrom<DownloadListRow> for DownloadInfo {
    type Error = AdminError;

    /// Parsing `kind`/`platform` here is strict on purpose: realmd is the only writer and it
    /// validates, so an unparseable value means the table was edited by hand — better to surface
    /// that to the operator than to silently rewrite their intent to a default.
    fn try_from(row: DownloadListRow) -> Result<Self, Self::Error> {
        let (id, realm_id, label, url, kind, platform, note, sort_order) = row;
        Ok(Self {
            id,
            realm_id,
            label,
            url,
            kind: kind.parse()?,
            platform: platform.parse()?,
            note,
            sort_order,
        })
    }
}

/// Turns a fetched batch of rows into [`DownloadInfo`]s, failing on the first unparseable one.
fn parse_downloads(rows: Vec<DownloadListRow>) -> Result<Vec<DownloadInfo>, AdminError> {
    rows.into_iter().map(DownloadInfo::try_from).collect()
}

/// The longest a label or note may be. Both are rendered inline on the portal's Downloads card, so
/// the cap is about layout, not storage.
const DOWNLOAD_TEXT_LIMIT: usize = 120;
/// The longest a URL may be — generous, but bounded so a paste accident cannot fill the column.
const DOWNLOAD_URL_LIMIT: usize = 2000;

/// Rejects a download the portal could not render safely.
///
/// The scheme check is the load-bearing one: `url` is written verbatim into an `href` on a
/// player-facing page, and while leptos escapes the attribute *value*, a `javascript:` URL in an
/// `href` still executes. The portal filters again on read (defence in depth — the column outlives
/// any one writer), but rejecting it here is what keeps it out of the table in the first place.
fn validate_download(input: &DownloadInput) -> Result<(), AdminError> {
    let invalid = |message: &str| AdminError::InvalidArgument(message.to_owned());
    if input.label.trim().is_empty() {
        return Err(invalid("download label is empty"));
    }
    if input.label.chars().count() > DOWNLOAD_TEXT_LIMIT {
        return Err(invalid("download label exceeds 120 characters"));
    }
    if input.note.chars().count() > DOWNLOAD_TEXT_LIMIT {
        return Err(invalid("download note exceeds 120 characters"));
    }
    let url = input.url.trim();
    if url.is_empty() {
        return Err(invalid("download url is empty"));
    }
    if url.len() > DOWNLOAD_URL_LIMIT {
        return Err(invalid("download url exceeds 2000 characters"));
    }
    if !is_web_url(url) {
        return Err(invalid("download url must start with http:// or https://"));
    }
    Ok(())
}

/// Whether `url` is an absolute `http`/`https` URL. The scheme is ASCII case-insensitive per RFC
/// 3986, so `HTTPS://` is accepted and `javascript:`/`data:`/a bare path are not.
#[must_use]
pub fn is_web_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    !rest.is_empty()
        && (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
}

/// Maps a foreign-key violation on `portal.download.realm_id` to [`AdminError::RealmNotFound`].
fn download_realm_missing(err: sqlx::Error) -> AdminError {
    match err.as_database_error() {
        Some(db_err) if db_err.is_foreign_key_violation() => AdminError::RealmNotFound,
        _ => AdminError::Db(err),
    }
}

/// The downloads in `scope`, in the order the portal renders them.
pub async fn list_downloads(
    pool: &PgPool,
    scope: DownloadScope,
) -> Result<Vec<DownloadInfo>, AdminError> {
    // `IS NOT DISTINCT FROM` so a NULL `realm_id` filter matches the site-wide rows; NULLS FIRST
    // puts that set ahead of the per-realm ones, which is the order the portal's card wants.
    let rows: Vec<DownloadListRow> = sqlx::query_as(
        "SELECT id, realm_id, label, url, kind, platform, note, sort_order \
         FROM portal.download \
         WHERE $1 OR realm_id IS NOT DISTINCT FROM $2 \
         ORDER BY realm_id NULLS FIRST, sort_order, id",
    )
    .bind(scope == DownloadScope::All)
    .bind(scope.realm_id())
    .fetch_all(pool)
    .await?;
    parse_downloads(rows)
}

/// Adds a download, or [`AdminError::RealmNotFound`] when `realm_id` names no realm.
pub async fn create_download(
    pool: &PgPool,
    input: &DownloadInput,
) -> Result<DownloadInfo, AdminError> {
    validate_download(input)?;
    let row: DownloadListRow = sqlx::query_as(
        "INSERT INTO portal.download (realm_id, label, url, kind, platform, note, sort_order) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         RETURNING id, realm_id, label, url, kind, platform, note, sort_order",
    )
    .bind(input.realm_id)
    .bind(input.label.trim())
    .bind(input.url.trim())
    .bind(input.kind.as_str())
    .bind(input.platform.as_str())
    .bind(input.note.trim())
    .bind(input.sort_order)
    .fetch_one(pool)
    .await
    .map_err(download_realm_missing)?;
    DownloadInfo::try_from(row)
}

/// Updates a download by id, or [`AdminError::DownloadNotFound`] when no such download exists.
pub async fn update_download(
    pool: &PgPool,
    id: i32,
    input: &DownloadInput,
) -> Result<DownloadInfo, AdminError> {
    validate_download(input)?;
    let row: Option<DownloadListRow> = sqlx::query_as(
        "UPDATE portal.download SET \
            realm_id = $2, label = $3, url = $4, kind = $5, platform = $6, note = $7, \
            sort_order = $8 \
         WHERE id = $1 \
         RETURNING id, realm_id, label, url, kind, platform, note, sort_order",
    )
    .bind(id)
    .bind(input.realm_id)
    .bind(input.label.trim())
    .bind(input.url.trim())
    .bind(input.kind.as_str())
    .bind(input.platform.as_str())
    .bind(input.note.trim())
    .bind(input.sort_order)
    .fetch_optional(pool)
    .await
    .map_err(download_realm_missing)?;
    row.ok_or(AdminError::DownloadNotFound)
        .and_then(DownloadInfo::try_from)
}

/// Deletes a download by id, or [`AdminError::DownloadNotFound`] when no such download exists.
pub async fn delete_download(pool: &PgPool, id: i32) -> Result<(), AdminError> {
    let result = sqlx::query("DELETE FROM portal.download WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        Err(AdminError::DownloadNotFound)
    } else {
        Ok(())
    }
}

/// Rewrites the display order of one scope — a realm, or the site-wide set — from `ids`.
///
/// `ids` must be exactly the scope's downloads, in the wanted order: a partial list would leave the
/// omitted rows on stale `sort_order`s that collide with the new ones. The check and the rewrite
/// share a transaction so a concurrent add cannot slip between them and be silently dropped from the
/// ordering.
pub async fn reorder_downloads(
    pool: &PgPool,
    realm_id: Option<i32>,
    ids: &[i32],
) -> Result<Vec<DownloadInfo>, AdminError> {
    let mut tx = pool.begin().await?;

    let scope: Vec<(i32,)> = sqlx::query_as(
        "SELECT id FROM portal.download WHERE realm_id IS NOT DISTINCT FROM $1 FOR UPDATE",
    )
    .bind(realm_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut wanted: Vec<i32> = ids.to_vec();
    wanted.sort_unstable();
    let mut have: Vec<i32> = scope.into_iter().map(|(id,)| id).collect();
    have.sort_unstable();
    if wanted != have {
        return Err(AdminError::InvalidArgument(
            "the id list must be exactly the downloads in that scope".to_owned(),
        ));
    }

    // `WITH ORDINALITY` turns the array's position into the new sort_order, so the whole reorder is
    // one statement instead of a write per row.
    sqlx::query(
        "UPDATE portal.download AS d SET sort_order = v.ord::int \
         FROM unnest($1::int[]) WITH ORDINALITY AS v(id, ord) \
         WHERE d.id = v.id",
    )
    .bind(ids)
    .execute(&mut *tx)
    .await?;

    let rows: Vec<DownloadListRow> = sqlx::query_as(
        "SELECT id, realm_id, label, url, kind, platform, note, sort_order \
         FROM portal.download \
         WHERE realm_id IS NOT DISTINCT FROM $1 \
         ORDER BY sort_order, id",
    )
    .bind(realm_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;
    parse_downloads(rows)
}

#[cfg(test)]
mod tests {
    use super::{
        DownloadInput, DownloadKind, DownloadPlatform, DownloadScope, is_web_url, validate_download,
    };
    use crate::admin::AdminError;

    /// A valid download, so each test can vary the one field it is about.
    fn input() -> DownloadInput {
        DownloadInput {
            realm_id: Some(1),
            label: "Windows Client".to_owned(),
            url: "https://example.com/client.zip".to_owned(),
            kind: DownloadKind::Client,
            platform: DownloadPlatform::Windows,
            note: String::new(),
            sort_order: 0,
        }
    }

    #[test]
    fn kind_round_trips_through_its_column_text() {
        for kind in [
            DownloadKind::Client,
            DownloadKind::Addons,
            DownloadKind::Tools,
            DownloadKind::Patch,
        ] {
            assert_eq!(
                kind.as_str().parse::<DownloadKind>().ok(),
                Some(kind),
                "{kind:?} should round-trip"
            );
        }
    }

    #[test]
    fn platform_round_trips_through_its_column_text() {
        for platform in [
            DownloadPlatform::Any,
            DownloadPlatform::Windows,
            DownloadPlatform::Macos,
            DownloadPlatform::Linux,
        ] {
            assert_eq!(
                platform.as_str().parse::<DownloadPlatform>().ok(),
                Some(platform),
                "{platform:?} should round-trip"
            );
        }
    }

    #[test]
    fn an_unknown_kind_is_rejected_rather_than_defaulted() {
        // Arrange / Act
        let parsed = "screensaver".parse::<DownloadKind>();

        // Assert
        assert!(matches!(parsed, Err(AdminError::InvalidArgument(_))));
    }

    #[test]
    fn web_urls_are_accepted_in_either_case() {
        assert!(is_web_url("http://example.com/a.zip"));
        assert!(is_web_url("https://example.com/a.zip"));
        assert!(is_web_url("HTTPS://example.com/a.zip"));
    }

    #[test]
    fn non_web_urls_are_rejected() {
        // The first is the one that matters: it would execute if it reached an `href`.
        assert!(!is_web_url("javascript:alert(1)"));
        assert!(!is_web_url("data:text/html,<script>alert(1)</script>"));
        assert!(!is_web_url("ftp://example.com/a.zip"));
        assert!(!is_web_url("/downloads/a.zip"));
        assert!(!is_web_url("example.com/a.zip"));
        assert!(!is_web_url("https://"));
    }

    #[test]
    fn a_scriptable_url_fails_validation() {
        // Arrange
        let scriptable = DownloadInput {
            url: "javascript:alert(1)".to_owned(),
            ..input()
        };

        // Act
        let result = validate_download(&scriptable);

        // Assert
        assert!(matches!(result, Err(AdminError::InvalidArgument(_))));
    }

    #[test]
    fn an_empty_label_fails_validation() {
        let blank = DownloadInput {
            label: "   ".to_owned(),
            ..input()
        };

        assert!(matches!(
            validate_download(&blank),
            Err(AdminError::InvalidArgument(_))
        ));
    }

    #[test]
    fn an_over_long_label_fails_validation() {
        let long = DownloadInput {
            label: "x".repeat(121),
            ..input()
        };

        assert!(matches!(
            validate_download(&long),
            Err(AdminError::InvalidArgument(_))
        ));
    }

    #[test]
    fn a_valid_download_passes_validation() {
        assert!(validate_download(&input()).is_ok());
    }

    #[test]
    fn only_a_realm_scope_filters_on_a_realm_id() {
        assert_eq!(DownloadScope::Realm(7).realm_id(), Some(7));
        assert_eq!(DownloadScope::SiteWide.realm_id(), None);
        assert_eq!(DownloadScope::All.realm_id(), None);
    }
}
