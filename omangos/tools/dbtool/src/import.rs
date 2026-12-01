//! `dbtool import` — load classic-db world content into Postgres.
//!
//! Four stages, mirroring the plan:
//!
//! 0. **Migrate** (optional): apply every server's Postgres migrations so a fresh database has the
//!    schemas the load targets (most importantly the transpiled `vanilla` content tables, which no
//!    server creates) and is otherwise ready to run realmd and the world server. Skip it with
//!    `--skip-migrate` when the schemas are already at head.
//! 1. **Consolidate** (optional): apply classic-db's base dump and its numbered update files, in order,
//!    to a `MariaDB` database via the `mariadb` client — delegating the gnarly base+updates+`REPLACE`
//!    semantics to upstream's own SQL rather than reimplementing them. This needs a running `MariaDB`
//!    (the dev `docker-compose` service); skip it with `--skip-consolidate` if it is already at head.
//!    The playerbots checkout's text catalog (`--playerbots`, [`PLAYERBOT_WORLD_SQL`]) is applied
//!    last, so the bot lines load with the content.
//! 2. **Load**: for each table, stream rows from `MariaDB` (`mariadb --batch`, whose escaped TSV
//!    matches Postgres `COPY` text), pass them through the [`mapping`] layer (unsigned-bigint
//!    reinterpret, `bit`→`boolean`), and `COPY` them into the target Postgres schema via `psql`.
//!
//!    Note the client writes SQL NULL as the bare token `NULL`, **not** as `COPY`'s `\N` — so a
//!    nullable source column would arrive as the literal string `"NULL"`. That is inert today
//!    because every content column classic-db loads is `NOT NULL` (verified: no content row holds
//!    the string), but it is a trap for any future nullable content column. The player migration
//!    hits this directly and decodes the token itself — see `migrate::row`.
//!
//! 3. **Post-load**: apply Postgres-side SQL that has to survive stage 2's `TRUNCATE`. Content data
//!    that classic-db does not ship (today: the per-effect spell-power coefficients, which live in
//!    the mangos-server DBC dumps) cannot ride the `COPY`, and cannot be a migration either —
//!    migrations run in stage 0, so the truncate would discard them and sqlx would never re-run
//!    them. See `crates/db/postload/`.
//!
//! The tool shells out to the `mariadb` and `psql` clients (as the upstream installer does), keeping
//! it a thin, synchronous orchestrator around the tested [`mapping`] core.

pub mod mapping;

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use clap::Args;

use crate::clients::{MariaDb, Postgres, is_gzip, quote_ident};
use mapping::ColumnKind;

/// Arguments for `dbtool import`.
#[derive(Args)]
pub struct ImportArgs {
    /// Path to a checkout of the `cmangos/classic-db` repository.
    #[arg(long)]
    classic_db: PathBuf,
    /// Directory of OMaNGOS-local content-fix SQL, applied to `MariaDB` after the classic-db
    /// consolidation (see `content-fixes/README.md`). Missing directory = no fixes.
    #[arg(long, default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/../../content-fixes"))]
    content_fixes: PathBuf,
    /// Path to a checkout of the playerbots module (`cmangos/playerbots`, next to this repo). Its
    /// world SQL the bots read at runtime ([`PLAYERBOT_WORLD_SQL`]: the text catalog) is applied to
    /// `MariaDB` after the content fixes and loads with the rest. Missing checkout = the bots fall
    /// back to their small embedded catalog (a warning says so).
    #[arg(long, default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../playerbots"))]
    playerbots: PathBuf,
    /// Directory of Postgres SQL applied AFTER the content load (see `crates/db/postload/`).
    /// These carry content the `COPY` cannot, and that a migration would lose to stage 2's
    /// `TRUNCATE`. Missing directory = nothing to apply.
    #[arg(long, default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/db/postload"))]
    postload: PathBuf,
    /// Target Postgres schema to load the content into (the expansion, e.g. `vanilla`).
    #[arg(long, default_value = "vanilla")]
    schema: String,
    /// Skip stage 1; assume `MariaDB` already holds the consolidated head-state content.
    #[arg(long)]
    skip_consolidate: bool,
    /// Skip applying the Postgres migrations; assume the target schemas already exist at head.
    #[arg(long)]
    skip_migrate: bool,
    /// Skip stage 3. Only useful when loading into a scratch schema you do not intend to serve.
    #[arg(long)]
    skip_postload: bool,

    // `MariaDB` (source) connection — defaults match the dev `docker-compose` service.
    #[arg(long, default_value = "127.0.0.1")]
    mysql_host: String,
    #[arg(long, default_value_t = 3306)]
    mysql_port: u16,
    #[arg(long, default_value = "mangos")]
    mysql_user: String,
    #[arg(long, env = "MYSQL_PWD", default_value = "mangos")]
    mysql_password: String,
    #[arg(long, default_value = "mangos")]
    mysql_database: String,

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
}

/// Runs the `import` subcommand.
///
/// # Errors
/// Returns an error if a client invocation fails, a source/target table is malformed, or any stage
/// reports a non-zero status (it fails loudly rather than loading partial data).
pub fn run(args: &ImportArgs) -> Result<()> {
    let source = source_client(args);
    let target = target_client(args);

    // Stage 0: make sure the Postgres schemas the load targets actually exist. The content tables
    // are created by `db::content_migrator()`; nothing else applies it (the world server only owns
    // the character tables), so without this the `COPY` below would have nowhere to land.
    if args.skip_migrate {
        tracing::info!("skipping migrations (--skip-migrate)");
    } else {
        migrate(args)?;
    }

    if args.skip_consolidate {
        tracing::info!("skipping consolidation (--skip-consolidate)");
    } else {
        consolidate(&source, &args.classic_db, &args.content_fixes)?;
        apply_playerbot_world_sql(&source, &args.playerbots)?;
    }

    let tables = source.base_tables()?;
    let content_tables: Vec<String> = tables
        .iter()
        .filter(|table| is_loaded(table))
        .cloned()
        .collect();

    // Stage 1.5: refuse the load if the target schema cannot hold the source's columns. The COPY
    // below is preceded by a `TRUNCATE` per table, so discovering the drift table-by-table would
    // leave the content schema half-emptied — and the message would name only the first bad
    // column, one classic-db bump at a time. Check the whole shape first, report all of it at once.
    preflight(&source, &target, &args.schema, &content_tables)?;

    tracing::info!(tables = content_tables.len(), schema = %args.schema, "loading content tables");
    for table in &tables {
        // Runtime tables aren't part of the content schema (the character migrations own them), so
        // there is no target to load into — skip them. classic-db ships them empty regardless.
        if crate::schema::RUNTIME_TABLES.contains(&table.as_str()) {
            tracing::info!(table = %table, "skipping runtime table (owned by character migrations)");
            continue;
        }
        if UNSERVED_TABLES.contains(&table.as_str()) {
            tracing::info!(table = %table, "skipping a table nothing reads (no Postgres target)");
            continue;
        }
        load_table(&source, &target, &args.schema, table)?;
    }

    // Stage 3: re-establish the Postgres-side content the load just truncated away. This runs
    // after the COPY on purpose — see `post_load`.
    if args.skip_postload {
        tracing::warn!(
            "skipping post-load (--skip-postload): spell-power coefficients will be zero"
        );
    } else {
        post_load(&target, &args.postload)?;
    }

    tracing::info!("import complete");
    Ok(())
}

/// Builds the `MariaDB` source client from the import's connection args.
fn source_client(args: &ImportArgs) -> MariaDb {
    MariaDb::new(
        &args.mysql_host,
        args.mysql_port,
        &args.mysql_user,
        &args.mysql_password,
        &args.mysql_database,
    )
}

/// Builds the Postgres target client from the import's connection args.
fn target_client(args: &ImportArgs) -> Postgres {
    Postgres::new(
        &args.pg_host,
        args.pg_port,
        &args.pg_user,
        &args.pg_password,
        &args.pg_database,
    )
}

// -- stage 1.5: schema preflight -----------------------------------------------------------------

/// One table's column drift between the classic-db (`MariaDB`) source and the Postgres target.
///
/// The load COPYs every source column into the target column of the same (lower-cased) name, so a
/// source column the target lacks is fatal — and a rename upstream shows up here as one `missing`
/// plus one `extra`, which is exactly how it should read.
#[derive(Debug, PartialEq, Eq)]
struct TableDrift {
    /// The source table name.
    table: String,
    /// Whether the target schema has the table at all. A table upstream added is `false` here, with
    /// every one of its columns in `missing`.
    target_exists: bool,
    /// Source columns with no target counterpart — the COPY has nowhere to put them.
    missing: Vec<String>,
    /// Target-only columns. Never fatal: the post-load stage legitimately adds some (the spell-power
    /// coefficients), and a target column absent from the source simply keeps its default.
    extra: Vec<String>,
}

impl TableDrift {
    /// Whether this table blocks the load.
    fn blocks_load(&self) -> bool {
        !self.missing.is_empty()
    }
}

/// Computes one table's [`TableDrift`]. Names are compared lower-cased, matching [`quote_ident`];
/// an empty `target` means the table is absent from the target schema.
fn column_drift(table: &str, source: &[String], target: &[String]) -> TableDrift {
    let lower =
        |columns: &[String]| -> Vec<String> { columns.iter().map(|c| c.to_lowercase()).collect() };
    let source = lower(source);
    let target = lower(target);
    let source_set: std::collections::BTreeSet<&String> = source.iter().collect();
    let target_set: std::collections::BTreeSet<&String> = target.iter().collect();
    TableDrift {
        table: table.to_owned(),
        target_exists: !target.is_empty(),
        missing: source
            .iter()
            .filter(|column| !target_set.contains(column))
            .cloned()
            .collect(),
        extra: target
            .iter()
            .filter(|column| !source_set.contains(column))
            .cloned()
            .collect(),
    }
}

/// Renders the load-blocking drift as an operator-facing report: every table, every column, at once.
fn describe_drift(drifts: &[TableDrift]) -> String {
    let mut out = String::from(
        "the target schema cannot hold the classic-db content — it has drifted from the \
         transpiled `vanilla` schema. Add a migration under `crates/db/migrations/vanilla/` \
         bringing these into line, then re-run:",
    );
    for drift in drifts.iter().filter(|drift| drift.blocks_load()) {
        if drift.target_exists {
            let _ = write!(
                out,
                "\n  {} — target is missing: {}",
                drift.table,
                drift.missing.join(", ")
            );
            if !drift.extra.is_empty() {
                let _ = write!(out, " (target-only here: {})", drift.extra.join(", "));
            }
        } else {
            let _ = write!(
                out,
                "\n  {} — table absent from the target schema ({} columns)",
                drift.table,
                drift.missing.len()
            );
        }
    }
    out
}

/// Compares the source's shape against the target's before a single row is truncated.
///
/// # Errors
/// Returns an error if either schema cannot be read, or if any source column has no target column
/// to land in — the message names every drifted table and column, not just the first.
fn preflight(source: &MariaDb, target: &Postgres, schema: &str, tables: &[String]) -> Result<()> {
    let source_columns = source.all_columns()?;
    let target_columns = target.all_columns(schema)?;
    let empty = Vec::new();
    let drifts: Vec<TableDrift> = tables
        .iter()
        .map(|table| {
            column_drift(
                table,
                source_columns.get(table).unwrap_or(&empty),
                target_columns.get(table).unwrap_or(&empty),
            )
        })
        .collect();

    for drift in drifts.iter().filter(|drift| !drift.extra.is_empty()) {
        tracing::debug!(
            table = %drift.table,
            columns = %drift.extra.join(", "),
            "target-only columns (kept at their defaults by the load)"
        );
    }

    let blocking: Vec<TableDrift> = drifts.into_iter().filter(TableDrift::blocks_load).collect();
    if blocking.is_empty() {
        tracing::info!(tables = tables.len(), schema = %schema, "schema preflight passed");
        return Ok(());
    }
    bail!("{}", describe_drift(&blocking));
}

// -- stage 3: post-load --------------------------------------------------------------------------

/// Applies the Postgres SQL that has to outlive stage 2's `TRUNCATE`.
///
/// Anything that writes into a table the importer also loads *cannot* be a migration: stage 0 runs
/// migrations, stage 2 truncates and reloads, and sqlx will not re-run a migration it has already
/// recorded — so the write is discarded and never reinstated. That is not hypothetical; it is how
/// every spell in the game came to have a zero spell-power coefficient.
///
/// Files apply in numeric order, like the content fixes, and are expected to be idempotent so a
/// re-import converges on the same state.
fn post_load(target: &Postgres, postload: &Path) -> Result<()> {
    let files = ordered_sql_files(postload)?;
    if files.is_empty() {
        tracing::warn!(dir = %postload.display(), "no post-load SQL found");
        return Ok(());
    }
    for file in files {
        tracing::info!(sql = %file.display(), "applying post-load SQL");
        target.apply_file(&file)?;
    }
    Ok(())
}

// -- stage 0: migrations -------------------------------------------------------------------------

/// Applies the *static* schema migrations the stack needs: realmd's auth schema, the transpiled
/// world-content schema, and the plugin (WASM mod) schema.
///
/// The **character** tables are deliberately left to the world server (which applies them on
/// startup): the character migration `0026_auction` replaces `vanilla.auction`, and it must run
/// *after* this import — auction is excluded from the content schema (see [`schema::RUNTIME_TABLES`])
/// precisely so the two never fight. The plugin schema, by contrast, is independent of the content
/// load, so the import owns it here (nothing else does in a non-test build).
///
/// Each migrator tracks its history in its own schema (realm in `public`, content under a dedicated
/// table in the target schema, plugins in `plugins`), so this is idempotent and safe to re-run — and
/// it never touches runtime data: re-importing refreshes content without disturbing auctions,
/// characters, or plugin data.
fn migrate(args: &ImportArgs) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("building the tokio runtime")?;
    runtime.block_on(migrate_async(args))
}

async fn migrate_async(args: &ImportArgs) -> Result<()> {
    // Realm (auth) schema — realmd's, tracked in `public`.
    let realm = pg_config(args, "")
        .connect()
        .await
        .context("connecting to Postgres (realm)")?;
    db::REALMD_MIGRATIONS
        .run(&realm)
        .await
        .context("applying realm migrations")?;
    tracing::info!("applied realm migrations");

    // World content schema — the transpiled tables the load streams rows into. Its tracking table
    // lands in the target schema (under a dedicated name), so the schema must exist beforehand.
    let world = pg_config(args, &args.schema)
        .connect()
        .await
        .context("connecting to Postgres (world content)")?;
    // `AssertSqlSafe`: sqlx 0.9 only accepts a `'static`/owned SQL string here; the only interpolated
    // value is the schema identifier, already escaped by `quote_ident`, so there is no injection path.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE SCHEMA IF NOT EXISTS {}",
        quote_ident(&args.schema)
    )))
    .execute(&world)
    .await
    .with_context(|| format!("ensuring the {} schema exists", args.schema))?;
    db::content_migrator()
        .run(&world)
        .await
        .context("applying world content migrations")?;
    tracing::info!(schema = %args.schema, "applied world content migrations");

    // Plugin (WASM mod) schema — its own schema, tracked in `plugins`; independent of the content
    // load, and nothing else creates it outside tests. The schema must exist before its tracking
    // table lands there.
    let plugins = pg_config(args, "plugins")
        .connect()
        .await
        .context("connecting to Postgres (plugins)")?;
    sqlx::query("CREATE SCHEMA IF NOT EXISTS plugins")
        .execute(&plugins)
        .await
        .context("ensuring the plugins schema exists")?;
    db::PLUGINS_MIGRATIONS
        .run(&plugins)
        .await
        .context("applying plugin migrations")?;
    tracing::info!("applied plugin migrations");
    Ok(())
}

/// Builds a [`db::DbConfig`] from the import's Postgres args, bound to `search_path`.
fn pg_config(args: &ImportArgs, search_path: &str) -> db::DbConfig {
    db::DbConfig {
        url: format!(
            "postgres://{}:{}@{}:{}/{}",
            args.pg_user, args.pg_password, args.pg_host, args.pg_port, args.pg_database
        ),
        search_path: search_path.to_owned(),
        ..db::DbConfig::default()
    }
}

// -- stage 1: consolidation ----------------------------------------------------------------------

/// The playerbots module's world SQL the bots read at runtime, relative to its checkout:
/// `ai_playerbot_texts` + `ai_playerbot_texts_chance` (every category, the toxic and meme lines
/// included), loaded by the bots' text manager. The same file also (re)creates
/// `ai_playerbot_help_texts`, which nothing here reads — see [`UNSERVED_TABLES`].
pub const PLAYERBOT_WORLD_SQL: &[&str] = &["sql/world/ai_playerbot_texts.sql"];

/// Tables a `MariaDB` source file creates that have no Postgres target, so the load skips them. The
/// help-page catalog rides in the same upstream file as the bot texts; the bot `help` command it
/// would back is not ported.
pub const UNSERVED_TABLES: &[&str] = &["ai_playerbot_help_texts"];

/// Whether `table` from the consolidated `MariaDB` is copied into Postgres.
fn is_loaded(table: &str) -> bool {
    !crate::schema::RUNTIME_TABLES.contains(&table) && !UNSERVED_TABLES.contains(&table)
}

/// Applies [`PLAYERBOT_WORLD_SQL`] from the playerbots checkout to `MariaDB`, after classic-db and the
/// content fixes, so the generic load carries the bot texts into Postgres (the file drops and
/// recreates its tables, so a re-import converges). An absent checkout is a warning, not an error:
/// the world still runs, with the bots' embedded fallback lines.
fn apply_playerbot_world_sql(source: &MariaDb, playerbots: &Path) -> Result<()> {
    let files = playerbot_world_sql_files(playerbots);
    if files.is_empty() {
        tracing::warn!(
            dir = %playerbots.display(),
            "no playerbots checkout: the bot text catalog is not imported (bots use their embedded lines)"
        );
        return Ok(());
    }
    for file in files {
        tracing::info!(sql = %file.display(), "applying playerbot world SQL");
        source.apply_file(&file)?;
    }
    Ok(())
}

/// The [`PLAYERBOT_WORLD_SQL`] files present under `playerbots`, in order.
fn playerbot_world_sql_files(playerbots: &Path) -> Vec<PathBuf> {
    PLAYERBOT_WORLD_SQL
        .iter()
        .map(|rel| playerbots.join(rel))
        .filter(|path| path.is_file())
        .collect()
}

/// Applies the classic-db base dump and its ordered update files to `MariaDB`, then the
/// OMaNGOS-local content fixes on top (so they override head state and flow into Postgres through
/// the normal load). See `content-fixes/README.md`.
fn consolidate(source: &MariaDb, classic_db: &Path, content_fixes: &Path) -> Result<()> {
    let base = newest_sql_in(&classic_db.join("Full_DB"))
        .context("locating the classic-db Full_DB base dump")?;
    tracing::info!(dump = %base.display(), "applying base dump");
    source.apply_file(&base)?;

    for updates_dir in [
        classic_db.join("Updates"),
        classic_db.join("Updates/Instances"),
    ] {
        for file in ordered_sql_files(&updates_dir)? {
            tracing::info!(update = %file.display(), "applying update");
            source.apply_file(&file)?;
        }
    }

    // OMaNGOS content fixes last — data corrections absent from both oracles, kept as
    // upstreamable MariaDB SQL. An absent directory yields no files.
    for file in ordered_sql_files(content_fixes)? {
        tracing::info!(fix = %file.display(), "applying content fix");
        source.apply_file(&file)?;
    }
    Ok(())
}

/// Returns the single `.sql` file in `dir` (the base dump), erroring if absent or ambiguous.
fn newest_sql_in(dir: &Path) -> Result<PathBuf> {
    let mut sql: Vec<PathBuf> = sql_files(dir)?;
    match sql.len() {
        1 => Ok(sql.remove(0)),
        0 => bail!("no .sql base dump found in {}", dir.display()),
        n => bail!(
            "expected exactly one base dump in {}, found {n}",
            dir.display()
        ),
    }
}

/// Lists the `.sql` files directly in `dir` (non-recursive), sorted by their leading number then name.
fn ordered_sql_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = sql_files(dir)?;
    files.sort_by(|a, b| {
        leading_number(a)
            .cmp(&leading_number(b))
            .then_with(|| a.cmp(b))
    });
    Ok(files)
}

/// Collects `.sql`/`.sql.gz` files directly in `dir`; an absent directory yields an empty list.
fn sql_files(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_file() && is_sql_file(&path) {
            files.push(path);
        }
    }
    Ok(files)
}

/// True if `path` is a classic-db SQL dump — plain `.sql` or gzipped `.sql.gz`.
fn is_sql_file(path: &Path) -> bool {
    // For `.sql.gz`, peel off the `.gz` and inspect the inner extension.
    if is_gzip(path) {
        path.file_stem().map(Path::new).and_then(Path::extension)
    } else {
        path.extension()
    }
    .is_some_and(|ext| ext.eq_ignore_ascii_case("sql"))
}

/// Parses the leading integer of a file name (e.g. `4621_foo.sql` -> 4621); unnumbered files sort last.
fn leading_number(path: &Path) -> u64 {
    path.file_name()
        .and_then(OsStr::to_str)
        .and_then(|name| name.split(|c: char| !c.is_ascii_digit()).next())
        .filter(|digits| !digits.is_empty())
        .and_then(|digits| digits.parse().ok())
        .unwrap_or(u64::MAX)
}

// -- stage 2: load -------------------------------------------------------------------------------

/// Streams one table from `MariaDB` through the mapping layer into Postgres.
fn load_table(source: &MariaDb, target: &Postgres, schema: &str, table: &str) -> Result<()> {
    let columns = source.columns(table)?;
    let kinds: Vec<ColumnKind> = columns
        .iter()
        .map(|c| ColumnKind::from_mysql_type(&c.mysql_type))
        .collect();
    let pg_columns: Vec<String> = columns
        .iter()
        .map(|c| quote_ident(&c.name))
        .collect::<Vec<_>>();
    let qualified = format!("{}.{}", quote_ident(schema), quote_ident(table));

    // Idempotent reload: clear the target table first (the world schema has no foreign keys).
    target.execute(&format!("TRUNCATE TABLE {qualified}"))?;

    // psql side: COPY data arrives on the client's stdin.
    let copy = format!("\\copy {qualified} ({}) FROM STDIN", pg_columns.join(", "));
    let mut psql = target
        .command()
        .args(["--quiet", "--command", &copy])
        .stdin(Stdio::piped())
        .spawn()
        .context("spawning psql for COPY")?;
    let mut psql_stdin = psql.stdin.take().context("psql stdin unavailable")?;

    // mariadb side: SELECT * as batch TSV.
    let mut mysql = source
        .command()
        .args([
            "--batch",
            "--skip-column-names",
            "--execute",
            &format!("SELECT * FROM `{table}`"),
        ])
        .stdout(Stdio::piped())
        .spawn()
        .context("spawning mariadb for SELECT")?;
    let mysql_stdout = mysql.stdout.take().context("mariadb stdout unavailable")?;

    let mut row_count: u64 = 0;
    for line in BufReader::new(mysql_stdout).lines() {
        let line = line.context("reading a row from mariadb")?;
        let mapped = mapping::transform_row(&kinds, &line)
            .with_context(|| format!("mapping a row of `{table}`"))?;
        psql_stdin.write_all(mapped.as_bytes())?;
        psql_stdin.write_all(b"\n")?;
        row_count += 1;
    }
    drop(psql_stdin); // signal end-of-COPY-data

    let mysql_status = mysql.wait().context("waiting for mariadb")?;
    if !mysql_status.success() {
        bail!("mariadb SELECT for `{table}` failed with {mysql_status}");
    }
    let psql_status = psql.wait().context("waiting for psql")?;
    if !psql_status.success() {
        bail!("psql COPY into `{qualified}` failed with {psql_status}");
    }
    tracing::info!(table = %qualified, rows = row_count, "loaded table");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_page_catalog_and_runtime_tables_are_not_loaded_but_the_bot_texts_are() {
        assert!(is_loaded("ai_playerbot_texts"));
        assert!(is_loaded("ai_playerbot_texts_chance"));
        assert!(is_loaded("creature_template"));
        assert!(!is_loaded("ai_playerbot_help_texts"));
        assert!(!is_loaded("auction"));
    }

    #[test]
    fn an_absent_playerbots_checkout_yields_no_files() {
        assert!(playerbot_world_sql_files(Path::new("/nonexistent/playerbots")).is_empty());
    }

    /// The bot texts' Postgres tables must carry every column the upstream file creates, or the
    /// preflight refuses the whole import.
    #[test]
    fn the_texts_migration_carries_every_upstream_column() {
        let migration =
            include_str!("../../../crates/db/migrations/vanilla/0017_ai_playerbot_texts.sql");
        for column in [
            "id",
            "name",
            "text",
            "say_type",
            "reply_type",
            "text_loc1",
            "text_loc2",
            "text_loc3",
            "text_loc4",
            "text_loc5",
            "text_loc6",
            "text_loc7",
            "text_loc8",
            "probability",
        ] {
            let prefix = format!("{column} ");
            assert!(
                migration
                    .lines()
                    .any(|line| line.trim_start().starts_with(&prefix)),
                "column {column} missing"
            );
        }
    }

    #[test]
    fn leading_number_orders_update_files_numerically() {
        assert_eq!(leading_number(Path::new("4482_foo.sql")), 4482);
        assert_eq!(leading_number(Path::new("4621_z2824_01_bar.sql")), 4621);
        assert_eq!(leading_number(Path::new("unnumbered.sql")), u64::MAX);
    }

    #[test]
    fn is_sql_file_accepts_plain_and_gzipped_dumps() {
        assert!(is_sql_file(Path::new("ClassicDB_1_12_1_z2815.sql.gz")));
        assert!(is_sql_file(Path::new("4482_foo.sql")));
        assert!(!is_sql_file(Path::new("README.md")));
        assert!(!is_sql_file(Path::new("archive.tar.gz")));
    }

    /// The shipped post-load SQL is the only thing standing between a fresh import and every
    /// spell in the game having a zero spell-power coefficient. If it is renamed, moved, or
    /// emptied, the import still succeeds and the server still boots — it just silently stops
    /// scaling spell damage. Pin it.
    #[test]
    fn the_shipped_post_load_sql_still_carries_the_spell_coefficients() {
        // Arrange
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../crates/db/postload");

        // Act
        let files = ordered_sql_files(&dir).expect("the post-load directory is readable");
        let sql: String = files
            .iter()
            .map(|file| std::fs::read_to_string(file).expect("post-load SQL is readable"))
            .collect();

        // Assert
        assert!(
            !files.is_empty(),
            "the post-load directory must ship SQL; an empty one silently zeroes every coefficient"
        );
        assert!(
            sql.contains("effectbonuscoefficient1"),
            "the spell-power coefficients must survive in the post-load SQL"
        );
        assert!(
            sql.matches("UPDATE").count() > 100,
            "the coefficient UPDATEs are ~174 statements; a truncated file is a silent regression"
        );
        assert!(
            !sql.contains("ADD COLUMN \"") || sql.contains("ADD COLUMN IF NOT EXISTS"),
            "post-load SQL re-runs on every import, so its DDL must be idempotent"
        );
    }

    /// The `cmangos_fixes/Spell.sql` rows the port carries live in the post-load SQL, the only
    /// place a write to `spell_template` survives the import's TRUNCATE: 14108 Venomhide Poison
    /// loses its poison dispel type (447297886) and 15971 Demoralizing Roar becomes
    /// `SPELL_ATTR_EX_AURA_UNIQUE` (95f416324).
    ///
    /// upstream: `classic/sql/base/dbc/cmangos_fixes/Spell.sql`
    #[test]
    fn the_shipped_post_load_sql_carries_the_cmangos_spell_fixes() {
        // Arrange
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../crates/db/postload");

        // Act
        let sql: String = ordered_sql_files(&dir)
            .expect("the post-load directory is readable")
            .iter()
            .map(|file| std::fs::read_to_string(file).expect("post-load SQL is readable"))
            .collect();

        // Assert
        assert!(
            sql.contains(r#"SET "dispel" = 0 WHERE "id" = 14108;"#),
            "14108 Venomhide Poison must lose Dispel = 4, or its immune source refuses it"
        );
        assert!(
            sql.contains(r#"SET "attributesex" = "attributesex" | 2048 WHERE "id" = 15971;"#),
            "15971 Demoralizing Roar must carry SPELL_ATTR_EX_AURA_UNIQUE"
        );
    }

    /// The classic-db bump that broke the import added *two* columns to `creature_template`, and
    /// the load reported only the one it happened to hit first — so the fix looked one column wide
    /// when it was eight. The preflight has to name all of them in one pass, or it is no better
    /// than the COPY error it replaces.
    #[test]
    fn column_drift_reports_every_missing_column_not_just_the_first() {
        // Arrange — classic-db 88add820's `creature_template` against the pre-bump target.
        let source = [
            "entry".to_owned(),
            "damagemultiplierold".to_owned(),
            "damagevarianceold".to_owned(),
        ];
        let target = ["entry".to_owned()];

        // Act
        let drift = column_drift("creature_template", &source, &target);

        // Assert
        assert_eq!(
            drift.missing,
            vec!["damagemultiplierold", "damagevarianceold"],
            "stopping at the first missing column turns one bump into N failed imports"
        );
        assert!(drift.blocks_load());
        assert!(drift.target_exists);
        assert!(drift.extra.is_empty());
    }

    /// An upstream rename must read as a rename. `quest_template.ReputationSpilloverMask` became
    /// `RewFactionFlags`; if the extra column were dropped from the report, the operator would be
    /// told to *add* a column and would end up with a stale one holding pre-import values.
    #[test]
    fn column_drift_pairs_a_renamed_column_with_the_name_it_replaced() {
        // Arrange
        let source = ["entry".to_owned(), "rewfactionflags".to_owned()];
        let target = ["entry".to_owned(), "reputationspillovermask".to_owned()];

        // Act
        let drift = column_drift("quest_template", &source, &target);

        // Assert
        assert_eq!(drift.missing, vec!["rewfactionflags"]);
        assert_eq!(drift.extra, vec!["reputationspillovermask"]);
    }

    /// A table upstream added (`pet_autocast_spell_list`) has no target at all; the load would
    /// fail on the `TRUNCATE`, after truncating everything alphabetically before it.
    #[test]
    fn column_drift_flags_a_table_the_target_schema_does_not_have() {
        // Arrange
        let source = ["creatureentry".to_owned(), "spellid".to_owned()];

        // Act
        let drift = column_drift("pet_autocast_spell_list", &source, &[]);

        // Assert
        assert!(!drift.target_exists);
        assert!(drift.blocks_load());
        assert_eq!(drift.missing.len(), 2);
    }

    /// Target-only columns are normal — the post-load stage adds the spell-power coefficients the
    /// content dump has no column for. They must never block the load.
    #[test]
    fn column_drift_does_not_block_on_target_only_columns() {
        // Arrange
        let source = ["id".to_owned()];
        let target = ["id".to_owned(), "effectbonuscoefficient1".to_owned()];

        // Act
        let drift = column_drift("spell_template", &source, &target);

        // Assert
        assert!(!drift.blocks_load());
        assert_eq!(drift.extra, vec!["effectbonuscoefficient1"]);
    }

    #[test]
    fn describe_drift_names_the_table_and_the_column_and_points_at_the_migration_dir() {
        // Arrange
        let drifts = [
            column_drift(
                "spell_threat",
                &["inverseeffectmask".to_owned()],
                &["entry".to_owned()],
            ),
            column_drift("pet_autocast_spell_list", &["spellid".to_owned()], &[]),
        ];

        // Act
        let report = describe_drift(&drifts);

        // Assert
        assert!(report.contains("crates/db/migrations/vanilla/"));
        assert!(report.contains("spell_threat — target is missing: inverseeffectmask"));
        assert!(report.contains("pet_autocast_spell_list — table absent from the target schema"));
    }
}
