//! `dbtool migrate-players` — carry player data from a CMaNGOS realm into OMaNGOS.
//!
//! This is **not** content import. `dbtool import` loads classic-db world content and never touches
//! player state; this loads player state and never touches content (it reads the content tables
//! only to check that the items, quests and spells characters reference still exist).
//!
//! The target is a remodel of the CMaNGOS schema rather than a rename of it, and that is the bulk
//! of the work here. `item_text`, `mail_items`, `character_homebind`, `character_tutorial` and
//! `pet_aura` have no counterpart; `power1..power5` collapses to one column; the `enchantments` and
//! `charges` blobs decompose into typed columns; `stable_slots` and `giftCreatorGuid` moved to their
//! own tables; and `character_inventory.bag` changes meaning entirely — upstream stores the
//! container's item guid, this port stores the container's *slot*. A column-for-column copy would
//! lose data silently, so every stage transforms explicitly and reports what it could not carry.
//!
//! Stages:
//!
//! 0. **Scope** — the accounts with at least one `realmd.account_logons` row, and their characters.
//! 1. **Pre-flight** — content drift, name collisions, an online world server, GM grants. Every
//!    check accumulates so the operator sees all the problems at once, not the first one.
//! 2. **Confirm** — print the plan and require a typed confirmation (skipped by `--yes`/`--dry-run`).
//! 3. **Truncate** (optional) — wipe all player data, bots included.
//! 4. **Evict** — delete bot characters holding names an incoming human needs.
//! 5. **Accounts**, 6. **Characters**, 7. **Items**, 8. **Mail**, 9. **Guilds**, 10. **Auctions**.
//! 11. **Reconcile** — compare both sides row-for-row and roll back on an unexplained delta.
//!
//! Everything from stage 3 onwards runs in **one Postgres transaction**: 31 characters makes that
//! trivially affordable, and it means any abort leaves the target exactly as it was.

mod accounts;
mod auctions;
mod chars;
mod guilds;
mod idmap;
mod items;
mod mail;
mod preflight;
mod reconcile;
mod report;
mod row;
mod scope;

use std::io::{IsTerminal, Write as _};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Args;
use sqlx::{Postgres, Transaction};

use crate::clients::MariaDb;

use idmap::{Allocator, IdMap};
use report::{Report, Topic};

/// Arguments for `dbtool migrate-players`.
// Four independent CLI flags. They are not a state machine: any combination is meaningful
// (`--dry-run --truncate` previews a destructive run, `--yes --allow-content-drift` is the
// unattended form), so folding them into enums would obscure the command line rather than clarify it.
#[expect(clippy::struct_excessive_bools)]
#[derive(Args)]
pub struct MigrateArgs {
    // `MariaDB` (source) connection. Defaults match the dev `docker-compose` service, because the
    // documented cutover restores a `mysqldump` snapshot into it rather than reading production
    // live — the source has to be frozen for the migration to be complete.
    #[arg(long, default_value = "127.0.0.1")]
    source_host: String,
    #[arg(long, default_value_t = 3306)]
    source_port: u16,
    #[arg(long, default_value = "mangos")]
    source_user: String,
    #[arg(long, env = "MYSQL_PWD", default_value = "mangos")]
    source_password: String,
    /// The CMaNGOS auth database holding `account` and `account_logons`.
    #[arg(long, default_value = "realmd")]
    source_realmd_db: String,
    /// The CMaNGOS characters database for the realm being migrated.
    #[arg(long, default_value = "classic_characters")]
    source_characters_db: String,

    // Postgres (target) connection — defaults match the dev `docker-compose` service.
    #[arg(long, default_value = "localhost")]
    pg_host: String,
    #[arg(long, default_value_t = 5432)]
    pg_port: u16,
    #[arg(long, default_value = "mangos")]
    pg_user: String,
    #[arg(long, env = "PGPASSWORD", default_value = "mangos")]
    pg_password: String,
    #[arg(long, default_value = "mangos")]
    pg_database: String,

    /// Do every read, resolution and check, print the plan, and write nothing.
    #[arg(long)]
    dry_run: bool,
    /// Delete ALL existing player data — bots included — before migrating. Destructive.
    #[arg(long)]
    truncate: bool,
    /// Drop rows referencing content the target world DB lacks, instead of refusing to run.
    #[arg(long)]
    allow_content_drift: bool,
    /// Where to write the run report.
    #[arg(long, default_value = "migration-report.md")]
    report: PathBuf,
    /// Skip the interactive confirmation (for non-interactive runs).
    #[arg(long)]
    yes: bool,
    /// Silvermoon (our fork): also migrate the `RNDBOT<n>` playerbot pool, as `kind = 'bot'`
    /// accounts that keep their characters' names, gear and progress.
    #[arg(long)]
    include_bots: bool,
    /// Silvermoon (our fork): also write the old->new identifier map as TSV (`kind`, `old`, `new`)
    /// to this path after a committed run, for migrating tables keyed by the old ids.
    #[arg(long)]
    id_map: Option<PathBuf>,
}

/// Runs the `migrate-players` subcommand.
///
/// # Errors
/// Returns an error if any stage fails. Nothing is committed unless every stage succeeds.
pub fn run(args: &MigrateArgs) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("building the tokio runtime")?;
    runtime.block_on(run_async(args))
}

async fn run_async(args: &MigrateArgs) -> Result<()> {
    let source = MariaDb::new(
        &args.source_host,
        args.source_port,
        &args.source_user,
        &args.source_password,
        &args.source_characters_db,
    );
    let pool = db::DbConfig {
        url: format!(
            "postgres://{}:{}@{}:{}/{}",
            args.pg_user, args.pg_password, args.pg_host, args.pg_port, args.pg_database
        ),
        search_path: String::new(),
        ..db::DbConfig::default()
    }
    .connect()
    .await
    .context("connecting to the target Postgres")?;

    let mut report = Report::new(&args.source_characters_db, args.dry_run);
    let mut map = IdMap::default();

    // Stage 0.
    let scope = scope::resolve(&source, &args.source_realmd_db, args.include_bots)?;
    let bots_in_scope = scope.accounts.iter().filter(|a| a.is_bot).count();
    report.summary(format!(
        "{} of {} accounts in scope (accounts with at least one logon{}); \
         {} match the RNDBOT playerbot pattern, {bots_in_scope} migrated as bots",
        scope.accounts.len(),
        scope.total_accounts,
        if args.include_bots {
            ", plus the RNDBOT pool"
        } else {
            ""
        },
        scope.bot_pattern_accounts
    ));
    report.summary(format!(
        "{} of {} characters in scope",
        scope.characters.len(),
        scope.total_characters
    ));
    if scope.accounts.is_empty() {
        bail!(
            "no account in `{}` has a row in `{}`.account_logons — nothing to migrate. \
             Check --source-realmd-db and --source-characters-db name the right databases.",
            args.source_characters_db,
            args.source_realmd_db
        );
    }

    // Stage 1.
    let plan = preflight::run(
        &source,
        &pool,
        &scope,
        args.allow_content_drift,
        args.truncate,
        &mut report,
    )
    .await?;

    // Stage 2.
    if args.dry_run {
        report.summary("Dry run: stages 3-11 were not executed.");
        report.write(&args.report, &map)?;
        tracing::info!(report = %args.report.display(), "dry run complete; wrote the report");
        return Ok(());
    }
    confirm(args, &scope, &plan, &report)?;

    let written = apply(args, &source, &pool, &scope, &plan, &mut map, &mut report).await?;
    report.write(&args.report, &map)?;
    if let Some(path) = &args.id_map {
        std::fs::write(path, map.to_tsv())
            .with_context(|| format!("writing the identifier map to {}", path.display()))?;
        tracing::info!(id_map = %path.display(), "wrote the identifier map");
    }
    tracing::info!(
        accounts = scope.accounts.len(),
        characters = written,
        report = %args.report.display(),
        "migration complete"
    );
    Ok(())
}

/// Stages 3-11: everything that writes, inside one transaction.
///
/// Any failure here — including a failed reconciliation — rolls the whole thing back, so the target
/// is either fully migrated or exactly as it was. Returns how many characters were written.
async fn apply(
    args: &MigrateArgs,
    source: &MariaDb,
    pool: &sqlx::PgPool,
    scope: &scope::Scope,
    plan: &preflight::Plan,
    map: &mut IdMap,
    report: &mut Report,
) -> Result<usize> {
    let mut tx = pool
        .begin()
        .await
        .context("beginning the migration transaction")?;

    // Stage 3.
    if args.truncate {
        truncate_player_data(&mut tx).await?;
        clear_dangling_player_references(&mut tx, report).await?;
    }
    // Stage 4.
    preflight::evict(&mut tx, plan).await?;

    // Every identifier allocator is seeded once, here, from the target's current maxima — after
    // any truncate and eviction, so the high-water marks reflect what is actually left.
    let mut ids = Allocators::seed(&mut tx).await?;

    // Stages 5-10.
    accounts::migrate(&mut tx, scope, map, report).await?;
    chars::migrate(source, &mut tx, scope, plan, map, &mut ids, report).await?;
    items::migrate(source, &mut tx, scope, plan, map, &mut ids.item, report).await?;
    mail::migrate(source, &mut tx, scope, map, &mut ids, report).await?;
    guilds::migrate(source, &mut tx, scope, map, &mut ids.guild, report).await?;
    auctions::migrate(source, &mut tx, scope, map, &mut ids, report).await?;

    // Stage 11.
    reconcile::run(source, &mut tx, scope, map, report).await?;

    tx.commit().await.context("committing the migration")?;
    Ok(scope.characters.len())
}

/// The identifier allocators, all seeded from the target's current maxima in one place so no stage
/// can invent its own and collide with another's.
pub struct Allocators {
    /// `vanilla.item_instance.item_guid`.
    pub item: Allocator,
    /// `vanilla.mail.id`.
    pub mail: Allocator,
    /// `vanilla.guild.id`.
    pub guild: Allocator,
    /// `vanilla.auction.id`.
    pub auction: Allocator,
    /// `vanilla.character_pet.pet_number`.
    pub pet: Allocator,
}

impl Allocators {
    /// Seeds every allocator one past the target's current maximum.
    ///
    /// # Errors
    /// Returns an error if a maximum cannot be read.
    async fn seed(tx: &mut Transaction<'_, Postgres>) -> Result<Self> {
        Ok(Self {
            item: seed_one(tx, "vanilla.item_instance", "item_guid", "item").await?,
            mail: seed_one(tx, "vanilla.mail", "id", "mail").await?,
            guild: seed_one(tx, "vanilla.guild", "id", "guild").await?,
            auction: seed_one(tx, "vanilla.auction", "id", "auction").await?,
            pet: seed_one(tx, "vanilla.character_pet", "pet_number", "pet").await?,
        })
    }
}

async fn seed_one(
    tx: &mut Transaction<'_, Postgres>,
    table: &str,
    column: &str,
    label: &'static str,
) -> Result<Allocator> {
    // `AssertSqlSafe`: the table and column are compile-time constants from the call sites above,
    // never user input.
    let max: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT MAX({column})::bigint FROM {table}"
    )))
    .fetch_one(&mut **tx)
    .await
    .with_context(|| format!("reading MAX({column}) from {table}"))?;
    Ok(Allocator::starting_after(max.unwrap_or(0), label))
}

/// Every table holding player state, in the order a truncate should name them.
///
/// `TRUNCATE ... CASCADE` would reach the dependants anyway; listing them is what makes the blast
/// radius auditable rather than implied.
const PLAYER_TABLES: &[&str] = &[
    "vanilla.character_inventory",
    "vanilla.character_gifts",
    "vanilla.item_loot",
    "vanilla.item_instance",
    "vanilla.character_spell",
    "vanilla.character_skill",
    "vanilla.character_action",
    "vanilla.character_quest",
    "vanilla.character_reputation",
    "vanilla.character_aura",
    "vanilla.character_spell_cooldown",
    "vanilla.character_honor_cp",
    "vanilla.character_social",
    "vanilla.character_stable",
    "vanilla.character_stats",
    "vanilla.character_battleground_data",
    "vanilla.character_instance",
    "vanilla.character_account_data",
    "vanilla.pet_spell",
    "vanilla.character_pet",
    "vanilla.account_data",
    "vanilla.account_tutorial",
    "vanilla.mail",
    "vanilla.auction",
    "vanilla.guild_member",
    "vanilla.guild_rank",
    "vanilla.guild",
    "vanilla.petition_sign",
    "vanilla.petition",
    "vanilla.player_group_member",
    "vanilla.player_group",
    "vanilla.group_instance",
    "vanilla.instance",
    "vanilla.corpse",
    // Listed ahead of its parent so the wipe is declared rather than implied: `gm_ticket_comment`
    // would be emptied by CASCADE anyway, but then the confirmation gate could not name it.
    "vanilla.gm_ticket_comment",
    "vanilla.gm_ticket",
    "vanilla.character",
    // Silvermoon (our fork): the random-bot event store is keyed by character guid, and the
    // migration renumbers every guid, so rows left from an earlier run would land on unrelated
    // characters. Emptied with the rest; the migration writes fresh `randomize` rows for its bots.
    "vanilla.ai_playerbot_random_bots",
    "realm.character_count",
    "realm.account_banned",
    "realm.account",
];

/// Wipes all player data. Bots included — see decision 2 of the plan.
async fn truncate_player_data(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
    let present: Vec<String> = sqlx::query_scalar(
        "SELECT table_schema || '.' || table_name FROM information_schema.tables \
         WHERE table_schema IN ('realm', 'vanilla') AND table_type = 'BASE TABLE'",
    )
    .fetch_all(&mut **tx)
    .await
    .context("listing the target's player tables")?;

    // Only truncate what exists: the table list spans several migrations, and a target one revision
    // behind should get a clear stage-1 failure, not a truncate that aborts halfway.
    let targets: Vec<&str> = PLAYER_TABLES
        .iter()
        .copied()
        .filter(|table| present.iter().any(|existing| existing == table))
        .collect();
    if targets.is_empty() {
        bail!("--truncate found no player tables in the target; is the schema migrated?");
    }

    // `AssertSqlSafe`: every name comes from `PLAYER_TABLES`, a compile-time constant, and has been
    // intersected with `information_schema` — no caller input reaches this string.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "TRUNCATE TABLE {} RESTART IDENTITY CASCADE",
        targets.join(", ")
    )))
    .execute(&mut **tx)
    .await
    .context("truncating the target's player data")?;
    tracing::warn!(
        tables = targets.len(),
        "truncated all player data (bots included)"
    );
    Ok(())
}

/// Reports whether a table exists, so a target one migration behind fails clearly rather than on a
/// bare `relation does not exist`.
async fn table_exists(
    tx: &mut Transaction<'_, Postgres>,
    schema: &str,
    table: &str,
) -> Result<bool> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM information_schema.tables \
         WHERE table_schema = $1 AND table_name = $2 AND table_type = 'BASE TABLE')",
    )
    .bind(schema)
    .bind(table)
    .fetch_one(&mut **tx)
    .await
    .with_context(|| format!("checking whether {schema}.{table} exists"))
}

/// Clears per-character state that lives outside `realm`/`vanilla` and carries no foreign key.
///
/// `TRUNCATE ... CASCADE` cannot reach these, because neither is a referencing table as far as
/// Postgres is concerned: `plugins.kv` addresses rows by a `char:<guid>` *text* key, and
/// `support.bug_report` stores `character_guid` as a plain integer. Left behind, they are silently
/// re-adopted — `RESTART IDENTITY` hands guid 1 to a migrated player, and a surviving `char:1` row
/// would apply the previous occupant's permanent ruleset to someone who never chose it. Hardcore is
/// one of those rulesets, so the failure mode is a real player holding unasked-for permadeath.
async fn clear_dangling_player_references(
    tx: &mut Transaction<'_, Postgres>,
    report: &mut Report,
) -> Result<()> {
    if table_exists(tx, "plugins", "kv").await? {
        // Only the per-character keys: `plugins.kv` is a general plugin store, and a global or
        // per-plugin key is not player data.
        let cleared = sqlx::query("DELETE FROM plugins.kv WHERE key LIKE 'char:%'")
            .execute(&mut **tx)
            .await
            .context("clearing per-character plugin state")?
            .rows_affected();
        report.note(
            Topic::Notes,
            format!(
                "Cleared {cleared} per-character `plugins.kv` row(s). Plugin state keyed by \
                 character guid — the permanent ruleset among it — has no foreign key and would \
                 otherwise be inherited by whoever is issued that guid next."
            ),
        );
    }

    if table_exists(tx, "support", "bug_report").await? {
        // `character_guid` and `account_id` are NOT NULL, so 0 is the sentinel — guids start at 1,
        // so it cannot collide with a migrated character. The report text and `character_name`
        // stay, which is what triage actually reads.
        let detached = sqlx::query(
            "UPDATE support.bug_report SET character_guid = 0, account_id = 0 \
             WHERE character_guid <> 0 OR account_id <> 0",
        )
        .execute(&mut **tx)
        .await
        .context("detaching bug reports from wiped characters")?
        .rows_affected();
        report.note(
            Topic::Notes,
            format!(
                "Detached {detached} `support.bug_report` row(s) from their wiped character and \
                 account by zeroing the ids; the report text and `character_name` are kept."
            ),
        );
    }
    Ok(())
}

/// Prints the plan and requires a typed confirmation.
///
/// `--truncate` demands the word `TRUNCATE` rather than a bare `yes`: it destroys data that is not
/// coming back, and a reflexive `y` should not be able to do that.
fn confirm(
    args: &MigrateArgs,
    scope: &scope::Scope,
    plan: &preflight::Plan,
    report: &Report,
) -> Result<()> {
    let expected = if args.truncate { "TRUNCATE" } else { "yes" };
    let mut out = std::io::stdout();
    let mut summary = String::new();
    {
        use std::fmt::Write as _;
        let _ = writeln!(summary, "\nMigrating from `{}`:", args.source_characters_db);
        let _ = writeln!(summary, "  accounts          {}", scope.accounts.len());
        let _ = writeln!(summary, "  characters        {}", scope.characters.len());
        let _ = writeln!(
            summary,
            "  GM grants         {}",
            report.count(Topic::Privilege)
        );
        let _ = writeln!(summary, "  bots to evict     {}", plan.evictions.len());
        // Name them: "3 bots will be deleted" is not something an operator can sanity-check, but
        // "bot character \"Knugen\" (guid 40021)" is.
        for eviction in &plan.evictions {
            let _ = writeln!(summary, "                    - {}", eviction.label());
        }
        let _ = writeln!(
            summary,
            "  rows to drop      {} (content drift)",
            report.count(Topic::ContentDrift)
        );
        for line in &plan.warnings {
            let _ = writeln!(summary, "\n  WARNING: {line}");
        }
        if args.truncate {
            let _ = writeln!(
                summary,
                "\n  *** --truncate will DELETE ALL EXISTING PLAYER DATA in this database,\n  \
                 *** including every bot account, character, item, mail, guild and auction.\n  \
                 *** It also clears per-character `plugins.kv` state (the permanent ruleset\n  \
                 *** among it) and zeroes `support.bug_report`'s character and account ids —\n  \
                 *** neither has a foreign key, so a survivor would be inherited by whichever\n  \
                 *** migrated player is issued that guid next.\n  \
                 *** This cannot be undone."
            );
        }
        let _ = write!(summary, "\nType `{expected}` to proceed: ");
    }
    out.write_all(summary.as_bytes())
        .context("writing the confirmation prompt")?;
    out.flush().context("flushing the confirmation prompt")?;

    if args.yes {
        out.write_all(b"(--yes)\n")
            .context("writing the confirmation prompt")?;
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        bail!("not a terminal and --yes was not passed; refusing to migrate unconfirmed");
    }
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .context("reading the confirmation")?;
    if answer.trim() != expected {
        bail!("confirmation did not match `{expected}`; nothing was written");
    }
    Ok(())
}
