use leptos::prelude::*;

use serde::{Deserialize, Serialize};

#[cfg(feature = "ssr")]
use sqlx::error::ErrorKind;

#[cfg(feature = "ssr")]
use crate::app::DbPool;

#[cfg(feature = "ssr")]
use self::ssr::AuthSession;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: u32,
    pub username: String,
    pub gmlevel: i64,
}

impl Default for User {
    fn default() -> Self {
        Self {
            id: 0,
            username: "Guest".into(),
            gmlevel: 0,
        }
    }
}

#[cfg(feature = "ssr")]
pub mod ssr {
    use axum_session_auth::{Authentication, HasPermission};
    use axum_session_sqlx::SessionPgPool;
    use sqlx::PgPool;

    use super::User;

    pub type AuthSession = axum_session_auth::AuthSession<User, u32, SessionPgPool, PgPool>;

    /// The admin-visible account columns the portal reads. OMaNGOS stores the SRP6 salt and
    /// verifier as raw little-endian `bytea` (not cmangos's reversed-hex strings), and the GM tier as
    /// `security_level` — see the realm schema in `crates/db/migrations/realmd`.
    #[derive(Debug, sqlx::FromRow)]
    pub struct DbUser {
        id: i32,
        username: String,
        #[sqlx(rename = "password_verifier")]
        verifier: Vec<u8>,
        salt: Vec<u8>,
        security_level: i16,
    }

    impl DbUser {
        /// The stored SRP6 secrets in the shape the shared `auth` crate expects (little-endian
        /// `[u8; 32]`). Returns `None` if a column is not exactly 32 bytes (a corrupt row).
        fn credentials(&self) -> Option<::auth::Credentials> {
            Some(::auth::Credentials {
                salt: self.salt.clone().try_into().ok()?,
                verifier: self.verifier.clone().try_into().ok()?,
            })
        }
    }

    impl From<DbUser> for User {
        fn from(value: DbUser) -> Self {
            Self {
                id: u32::try_from(value.id).unwrap_or_default(),
                username: value.username,
                gmlevel: i64::from(value.security_level),
            }
        }
    }

    impl From<&DbUser> for User {
        fn from(value: &DbUser) -> Self {
            Self {
                id: u32::try_from(value.id).unwrap_or_default(),
                username: value.username.clone(),
                gmlevel: i64::from(value.security_level),
            }
        }
    }

    /// The account columns selected for [`DbUser`]; kept in one place so every query agrees.
    const ACCOUNT_COLUMNS: &str = "id, username, password_verifier, salt, security_level";

    impl User {
        pub async fn get(id: u32, pool: &PgPool) -> Option<Self> {
            let query = format!("SELECT {ACCOUNT_COLUMNS} FROM realm.account WHERE id = $1");
            sqlx::query_as::<_, DbUser>(&query)
                .bind(i32::try_from(id).unwrap_or(i32::MAX))
                .fetch_one(pool)
                .await
                .map_err(|err| {
                    tracing::error!(%err, "failed to load account by id");
                })
                .map(User::from)
                .ok()
        }

        pub async fn get_from_username(username: &str, pool: &PgPool) -> Option<Self> {
            let query = format!(
                "SELECT {ACCOUNT_COLUMNS} FROM realm.account WHERE lower(username) = lower($1)"
            );
            sqlx::query_as::<_, DbUser>(&query)
                .bind(username)
                .fetch_one(pool)
                .await
                .map_err(|err| {
                    tracing::error!(%err, "failed to load account by username");
                })
                .map(User::from)
                .ok()
        }

        /// Loads a user together with its SRP6 credentials, for password verification.
        pub async fn get_with_credentials(
            username: &str,
            pool: &PgPool,
        ) -> Option<(Self, ::auth::Credentials)> {
            let query = format!(
                "SELECT {ACCOUNT_COLUMNS} FROM realm.account WHERE lower(username) = lower($1)"
            );
            let db_user = sqlx::query_as::<_, DbUser>(&query)
                .bind(username)
                .fetch_one(pool)
                .await
                .map_err(|err| {
                    tracing::error!(%err, "failed to load account credentials");
                })
                .ok()?;
            let credentials = db_user.credentials()?;
            Some((User::from(&db_user), credentials))
        }
    }

    /// Reads the portal's registration switch (`portal.settings.registration_open`).
    ///
    /// Fails **closed**: any read error is logged and treated as "registration closed", since the row
    /// is created by realmd's `0003_portal_settings` migration in a normal deployment.
    pub async fn registration_open(pool: &PgPool) -> bool {
        match sqlx::query_scalar::<_, bool>(
            "SELECT registration_open FROM portal.settings WHERE id = 1",
        )
        .fetch_one(pool)
        .await
        {
            Ok(open) => open,
            Err(err) => {
                tracing::error!(%err, "failed to read registration switch; treating as closed");
                false
            }
        }
    }

    #[async_trait::async_trait]
    impl Authentication<User, u32, PgPool> for User {
        async fn load_user(userid: u32, pool: Option<&PgPool>) -> Result<User, anyhow::Error> {
            let pool = pool.ok_or_else(|| anyhow::anyhow!("no database pool for auth session"))?;

            Self::get(userid, pool)
                .await
                .ok_or_else(|| anyhow::anyhow!("Cannot get user"))
        }

        fn is_authenticated(&self) -> bool {
            true
        }

        fn is_active(&self) -> bool {
            true
        }

        fn is_anonymous(&self) -> bool {
            false
        }
    }

    #[async_trait::async_trait]
    impl HasPermission<PgPool> for User {
        // The `&Option<&PgPool>` signature is dictated by the `HasPermission` trait, not ours.
        #[expect(clippy::ref_option_ref)]
        async fn has(&self, perm: &str, _pool: &Option<&PgPool>) -> bool {
            self.gmlevel >= perm.parse::<i64>().unwrap_or_default()
        }
    }
}

/// The accepted length range (in characters) for usernames and passwords. Mirrors the
/// `minlength`/`maxlength` HTML attributes on the register/settings forms (`app.rs`); enforced
/// server-side as well, since the HTML bounds are trivially bypassable.
#[cfg(feature = "ssr")]
const CREDENTIAL_LEN: std::ops::RangeInclusive<usize> = 3..=20;

/// Validates that `value` falls within [`CREDENTIAL_LEN`], returning the field-specific error the
/// existing flows surface to the user. `field` names the credential for the message (e.g.
/// "Username", "Password").
#[cfg(feature = "ssr")]
fn check_credential_len(field: &str, value: &str) -> Result<(), ServerFnError> {
    let len = value.chars().count();
    if CREDENTIAL_LEN.contains(&len) {
        Ok(())
    } else {
        Err(ServerFnError::new(format!(
            "{field} must be between {} and {} characters.",
            CREDENTIAL_LEN.start(),
            CREDENTIAL_LEN.end()
        )))
    }
}

#[cfg(feature = "ssr")]
async fn verify_user(username: &str, password: &str) -> Result<User, ServerFnError> {
    let pool = expect_context::<DbPool>();

    let Some((user, credentials)) = User::get_with_credentials(username, &pool).await else {
        // Neutral message: `verify_user` backs both login and the settings old-password re-check.
        tracing::warn!(%username, "credential check failed: no such account");
        return Err(ServerFnError::new("Invalid username or password"));
    };

    if ::auth::verify_password(username, password, &credentials) {
        Ok(user)
    } else {
        tracing::warn!(%username, "credential check failed: bad password");
        Err(ServerFnError::new("Invalid username or password"))
    }
}

#[server(Login, "/api")]
pub async fn login(username: String, password: String) -> Result<(), ServerFnError> {
    let user = verify_user(&username, &password).await?;

    let auth_session = expect_context::<AuthSession>();

    auth_session.login_user(user.id);
    auth_session.remember_user(true);

    tracing::info!(%username, "login succeeded");

    leptos_axum::redirect("/home");

    Ok(())
}

/// Whether the portal is currently accepting new registrations (for gating the signup UI).
#[server(RegistrationOpen, "/api")]
pub async fn registration_open_status() -> Result<bool, ServerFnError> {
    let pool = expect_context::<DbPool>();
    Ok(self::ssr::registration_open(&pool).await)
}

#[server(Register, "/api")]
pub async fn register(
    username: String,
    password: String,
    confirm: String,
) -> Result<(), ServerFnError> {
    let pool = expect_context::<DbPool>();
    let auth_session = expect_context::<AuthSession>();

    if !self::ssr::registration_open(&pool).await {
        tracing::warn!(%username, "registration rejected: registration closed");
        return Err(ServerFnError::new("Registration is currently closed."));
    }

    check_credential_len("Username", &username)?;
    check_credential_len("Password", &password)?;

    if password != confirm {
        tracing::warn!(%username, "registration rejected: password mismatch");
        return Err(ServerFnError::new("Passwords did not match."));
    }

    // Derive SRP6 credentials (normalised exactly as the realm server expects — the shared, pure
    // `auth::make_credentials`) and insert the `realm.account` row directly through the portal's
    // pool. The insert is inlined rather than calling `auth::create_account` because the vendored
    // portal pins sqlx 0.8 while the workspace `auth` crate is on sqlx 0.9, so its `&PgPool`
    // arguments are a different type; the pure credential derivation crosses the version boundary
    // fine, the `Pool` does not. The portal creates `player` accounts. upstream:
    // `auth::create_account`.
    let credentials = ::auth::make_credentials(&username, &password)
        .map_err(|err| ServerFnError::new(err.to_string()))?;
    sqlx::query(
        "INSERT INTO realm.account (username, salt, password_verifier, kind) \
         VALUES ($1, $2, $3, 'player'::realm.account_kind)",
    )
    .bind(&username)
    .bind(&credentials.salt[..])
    .bind(&credentials.verifier[..])
    .execute(&pool)
    .await
    .map_err(|err| match &err {
        sqlx::Error::Database(db) if db.kind() == ErrorKind::UniqueViolation => {
            tracing::warn!(%username, "registration rejected: username taken");
            ServerFnError::new("User already exists".to_string())
        }
        _ => {
            tracing::error!(%err, %username, "registration failed: account insert error");
            ServerFnError::new(format!("Register failed: {err}"))
        }
    })?;

    let user = User::get_from_username(&username, &pool)
        .await
        .ok_or_else(|| ServerFnError::new("Register failed: User does not exist."))?;

    auth_session.login_user(user.id);
    auth_session.remember_user(true);

    tracing::info!(%username, "account registered");

    leptos_axum::redirect("/home");

    Ok(())
}

#[server(Settings, "/api")]
pub async fn settings(
    old_password: String,
    password: String,
    confirm: String,
) -> Result<String, ServerFnError> {
    let pool = expect_context::<DbPool>();
    let auth_session = expect_context::<AuthSession>();
    let username = auth_session
        .current_user
        .as_ref()
        .ok_or_else(|| ServerFnError::new("Not logged in"))?
        .username
        .clone();
    let user = verify_user(&username, &old_password).await?;

    if password.is_empty() || confirm.is_empty() {
        return Err(ServerFnError::new("Passwords can't be empty."));
    }

    check_credential_len("Password", &password)?;

    if password != confirm {
        return Err(ServerFnError::new("Passwords did not match."));
    }

    let credentials = ::auth::make_credentials(&username, &password)
        .map_err(|err| ServerFnError::new(err.to_string()))?;

    sqlx::query("UPDATE realm.account SET salt = $1, password_verifier = $2 WHERE id = $3")
        .bind(&credentials.salt[..])
        .bind(&credentials.verifier[..])
        .bind(i32::try_from(user.id).unwrap_or(i32::MAX))
        .execute(&pool)
        .await?;

    tracing::info!(%username, "password changed");

    leptos_axum::redirect("/home");

    Ok("Password changed".to_string())
}

// Server functions must be `async` even when the body never awaits (the `#[server]` macro requires
// it; the `ssr` expansion keeps the body). This stays an `allow`: the lint fires on the
// macro-generated function, where an `expect` placed on the source item is never fulfilled.
#[allow(
    clippy::unused_async,
    reason = "the #[server] expansion requires async; expect is unfulfillable through the macro"
)]
#[server(Logout, "/api")]
pub async fn logout() -> Result<(), ServerFnError> {
    let auth = expect_context::<AuthSession>();

    if let Some(user) = auth.current_user.as_ref() {
        tracing::info!(username = %user.username, "logout");
    }

    auth.logout_user();
    leptos_axum::redirect("/");

    Ok(())
}

#[allow(
    clippy::unused_async,
    reason = "the #[server] expansion requires async; expect is unfulfillable through the macro"
)]
#[server]
pub async fn get_user() -> Result<Option<User>, ServerFnError> {
    let Some(auth) = use_context::<AuthSession>() else {
        return Err(ServerFnError::new("not logged in"));
    };

    Ok(auth.current_user)
}
