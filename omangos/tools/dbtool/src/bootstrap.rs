//! `dbtool bootstrap` — seed the realm database so a client can actually log in.
//!
//! Ensures the realm schema exists (applies [`db::REALMD_MIGRATIONS`]), then upserts a single GM
//! account and registers a realm in the realm list. It is idempotent: re-running with the same
//! username resets that account's credentials and security level, and re-running with the same realm
//! name updates its address/port — so it doubles as "reset my dev login".
//!
//! Credentials are derived with the same SRP6 path realmd verifies against ([`auth::Srp6Host`]); the
//! salt and verifier are stored little-endian as `bytea`, never as hex.

use anyhow::{Context, Result};
use clap::Args;

/// Arguments for `dbtool bootstrap`.
#[derive(Args)]
pub struct BootstrapArgs {
    /// Account name to create or reset (the client upper-cases it; lookup is case-insensitive).
    #[arg(long)]
    username: String,
    /// Account password.
    #[arg(long)]
    password: String,
    /// Security level: 0 = player, 1 = moderator, 2 = game master, 3 = administrator.
    #[arg(long, default_value_t = 3)]
    gm_level: i16,

    /// Display name of the realm to register.
    #[arg(long, default_value = "MaNGOS")]
    realm_name: String,
    /// Host or IP the client connects to for the world server.
    #[arg(long, default_value = "127.0.0.1")]
    realm_address: String,
    /// World-server port the realm listens on.
    #[arg(long, default_value_t = 8085)]
    realm_port: u16,

    // Postgres connection — defaults match the dev `docker-compose` service.
    #[arg(long, default_value = "127.0.0.1")]
    pg_host: String,
    #[arg(long, default_value_t = 5432)]
    pg_port: u16,
    #[arg(long, default_value = "mangos")]
    pg_user: String,
    #[arg(long, env = "PGPASSWORD", default_value = "mangos")]
    pg_password: String,
    #[arg(long, default_value = "mangos")]
    pg_database: String,
}

/// Runs the `bootstrap` subcommand.
///
/// # Errors
/// Returns an error if Postgres is unreachable, the migrations fail, or a statement errors.
pub fn run(args: &BootstrapArgs) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("building the tokio runtime")?;
    runtime.block_on(run_async(args))
}

async fn run_async(args: &BootstrapArgs) -> Result<()> {
    let config = db::DbConfig {
        url: format!(
            "postgres://{}:{}@{}:{}/{}",
            args.pg_user, args.pg_password, args.pg_host, args.pg_port, args.pg_database
        ),
        ..db::DbConfig::default()
    };
    let pool = config.connect().await.context("connecting to Postgres")?;
    db::REALMD_MIGRATIONS
        .run(&pool)
        .await
        .context("applying realm migrations")?;

    upsert_account(&pool, &args.username, &args.password, args.gm_level).await?;
    upsert_realm(
        &pool,
        &args.realm_name,
        &args.realm_address,
        args.realm_port,
    )
    .await?;

    tracing::info!(
        username = %args.username,
        gm_level = args.gm_level,
        realm = %args.realm_name,
        realm_address = %args.realm_address,
        realm_port = args.realm_port,
        "bootstrap complete"
    );
    Ok(())
}

/// Creates the account, or resets its credentials and security level if it already exists.
async fn upsert_account(
    pool: &db::PgPool,
    username: &str,
    password: &str,
    gm_level: i16,
) -> Result<()> {
    let credentials = auth::make_credentials(username, password)
        .context("account name or password is not valid for SRP6")?;
    sqlx::query!(
        "INSERT INTO realm.account (username, salt, password_verifier, security_level) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (lower(username)) DO UPDATE \
         SET salt = EXCLUDED.salt, \
             password_verifier = EXCLUDED.password_verifier, \
             security_level = EXCLUDED.security_level",
        username,
        &credentials.salt[..],
        &credentials.verifier[..],
        gm_level,
    )
    .execute(pool)
    .await
    .context("upserting the GM account")?;
    Ok(())
}

/// Registers the realm, or updates its address/port if a realm with that name already exists.
async fn upsert_realm(pool: &db::PgPool, name: &str, address: &str, port: u16) -> Result<()> {
    sqlx::query!(
        "INSERT INTO realm.list (name, address, port) VALUES ($1, $2, $3) \
         ON CONFLICT (name) DO UPDATE \
         SET address = EXCLUDED.address, port = EXCLUDED.port",
        name,
        address,
        i32::from(port),
    )
    .execute(pool)
    .await
    .context("upserting the realm")?;
    Ok(())
}
