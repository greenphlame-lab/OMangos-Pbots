//! `dbtool` — offline database tooling for OMaNGOS.
//!
//! Provides the `schema` subcommand (transpile a cmangos `MySQL` schema to a Postgres migration), the
//! `import` subcommand (load classic-db world content into Postgres), the `bootstrap` subcommand
//! (seed a GM account and a realm so a client can log in), and the `migrate-players` subcommand
//! (carry accounts and characters over from a CMaNGOS realm).

use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

mod bootstrap;
mod clients;
mod import;
mod migrate;
mod schema;

#[derive(Parser)]
#[command(name = "dbtool", about = "Offline database tooling for OMaNGOS")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Transpile a cmangos `MySQL` schema (`sql/base/*.sql`) into a Postgres migration.
    Schema(schema::SchemaArgs),
    /// Consolidate classic-db in `MariaDB` and load its content into Postgres.
    Import(import::ImportArgs),
    /// Seed the realm DB with a GM account and a realm so a client can log in.
    Bootstrap(bootstrap::BootstrapArgs),
    /// Migrate player accounts and characters from a CMaNGOS realm (not content — see `import`).
    MigratePlayers(migrate::MigrateArgs),
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    match Cli::parse().command {
        Command::Schema(args) => schema::run(&args),
        Command::Import(args) => import::run(&args),
        Command::Bootstrap(args) => bootstrap::run(&args),
        Command::MigratePlayers(args) => migrate::run(&args),
    }
}
