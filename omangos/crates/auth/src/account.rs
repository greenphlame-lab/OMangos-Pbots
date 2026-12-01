//! Realm-account creation: pairs SRP6 credential generation with the `realm.account` row insert.
//!
//! Both the player web portal and the server-side playerbot factory create accounts the realm
//! server can authenticate, so the credential-derivation + insert pair lives here rather than being
//! duplicated. The portal creates `player` accounts; the random-bot factory creates `bot` accounts
//! (the `realm.account.kind` enum is how the two are told apart — see migration `realmd/0005`).

use sqlx::PgPool;

use crate::srp::{InvalidCredentialString, make_credentials};

/// Which kind of realm account to create — maps to the `realm.account_kind` enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountKind {
    /// A human player account.
    Player,
    /// A server-side playerbot account (the random-bot factory).
    Bot,
}

impl AccountKind {
    /// The `realm.account_kind` enum label.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Bot => "bot",
        }
    }
}

/// Why [`create_account`] failed.
#[derive(Debug, thiserror::Error)]
pub enum CreateAccountError {
    /// The username or password was not a valid SRP6 credential string.
    #[error("invalid account credentials: {0}")]
    Credentials(#[from] InvalidCredentialString),
    /// An account with this username already exists.
    #[error("an account named {0:?} already exists")]
    AlreadyExists(String),
    /// The row insert failed.
    #[error("database error creating account")]
    Db(#[source] sqlx::Error),
}

/// Create a realm account with SRP6 credentials derived from `password`, returning its new id.
///
/// The username and password are normalised exactly as the realm server expects, so the stored
/// verifier authenticates real client logins. upstream: the cmangos account-create path + the
/// playerbots `RandomPlayerbotFactory` account creation.
///
/// # Errors
/// [`CreateAccountError::Credentials`] when the name/password fail SRP6 normalisation,
/// [`CreateAccountError::AlreadyExists`] on a duplicate username, or [`CreateAccountError::Db`] for
/// any other insert failure.
pub async fn create_account(
    pool: &PgPool,
    username: &str,
    password: &str,
    kind: AccountKind,
) -> Result<u32, CreateAccountError> {
    let credentials = make_credentials(username, password)?;
    let id: i32 = sqlx::query_scalar(
        "INSERT INTO realm.account (username, salt, password_verifier, kind) \
         VALUES ($1, $2, $3, $4::realm.account_kind) RETURNING id",
    )
    .bind(username)
    .bind(&credentials.salt[..])
    .bind(&credentials.verifier[..])
    .bind(kind.as_str())
    .fetch_one(pool)
    .await
    .map_err(|err| match &err {
        sqlx::Error::Database(db) if db.kind() == sqlx::error::ErrorKind::UniqueViolation => {
            CreateAccountError::AlreadyExists(username.to_owned())
        }
        _ => CreateAccountError::Db(err),
    })?;
    Ok(u32::try_from(id).unwrap_or(0))
}
