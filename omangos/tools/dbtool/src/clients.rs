//! Thin wrappers around the `mariadb` and `psql` command-line clients.
//!
//! Both the content importer and the player migration talk to a `MariaDB` source and a Postgres
//! target the same way the upstream installer does — by shelling out to the vendor clients rather
//! than linking a driver. Passwords travel in the environment (`MYSQL_PWD` / `PGPASSWORD`) so they
//! never appear in the process arguments, and every invocation is built from one place so that
//! property cannot be lost by a copied-and-edited command.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;

/// A source column's name and `MySQL` type.
pub struct Column {
    /// The column name as `information_schema` reports it.
    pub name: String,
    /// The full `MySQL` column type (e.g. `int(10) unsigned`).
    pub mysql_type: String,
}

/// `MariaDB` connection settings and `mariadb`-client invocations.
pub struct MariaDb {
    host: String,
    port: u16,
    user: String,
    password: String,
    database: String,
}

impl MariaDb {
    /// Builds a client for one database on a `MariaDB` server.
    pub fn new(
        host: impl Into<String>,
        port: u16,
        user: impl Into<String>,
        password: impl Into<String>,
        database: impl Into<String>,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            user: user.into(),
            password: password.into(),
            database: database.into(),
        }
    }

    /// A `mariadb` command with connection flags set and the password passed via `MYSQL_PWD`
    /// (so it never appears in the process arguments).
    pub fn command(&self) -> Command {
        let mut cmd = Command::new("mariadb");
        cmd.env("MYSQL_PWD", &self.password)
            .args(["--host", &self.host])
            .args(["--port", &self.port.to_string()])
            .args(["--user", &self.user])
            .arg(&self.database);
        cmd
    }

    /// Pipes a `.sql` (or gzipped `.sql.gz`) file into the client (the `MariaDB` equivalent of
    /// `mysql < file`); classic-db ships the `Full_DB` base dump gzipped.
    ///
    /// # Errors
    /// Returns an error if the file cannot be read or the client exits non-zero.
    pub fn apply_file(&self, path: &Path) -> Result<()> {
        let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let status = if is_gzip(path) {
            // Decompress on the fly so we never materialise the (large) plain SQL on disk.
            self.pipe_stdin(GzDecoder::new(file), path)?
        } else {
            self.command()
                .stdin(Stdio::from(file))
                .status()
                .with_context(|| format!("running mariadb for {}", path.display()))?
        };
        if !status.success() {
            bail!(
                "applying {} to `MariaDB` failed with {status}",
                path.display()
            );
        }
        Ok(())
    }

    /// Spawns the client with a piped stdin and streams `reader` into it, returning its exit status.
    /// `mariadb`'s own output stays on the inherited stdout/stderr, so this single-threaded copy
    /// cannot deadlock on a full pipe buffer.
    fn pipe_stdin(&self, mut reader: impl Read, path: &Path) -> Result<ExitStatus> {
        let mut child = self
            .command()
            .stdin(Stdio::piped())
            .spawn()
            .with_context(|| format!("running mariadb for {}", path.display()))?;
        let mut stdin = child.stdin.take().context("mariadb stdin unavailable")?;
        io::copy(&mut reader, &mut stdin)
            .with_context(|| format!("streaming {} into mariadb", path.display()))?;
        drop(stdin); // signal EOF so the client finishes applying
        child
            .wait()
            .with_context(|| format!("waiting for mariadb for {}", path.display()))
    }

    /// The base (non-view) table names in the source database.
    ///
    /// # Errors
    /// Returns an error if the query fails.
    pub fn base_tables(&self) -> Result<Vec<String>> {
        let query = format!(
            "SELECT table_name FROM information_schema.tables \
             WHERE table_schema = {} AND table_type = 'BASE TABLE' ORDER BY table_name",
            quote_literal(&self.database)
        );
        self.query_lines(&query)
    }

    /// Every base-table column in the source database, keyed by table name, in ordinal order.
    /// One query for the whole schema — the preflight needs the full shape, not one table's.
    ///
    /// # Errors
    /// Returns an error if the query fails or its output is malformed.
    pub fn all_columns(&self) -> Result<BTreeMap<String, Vec<String>>> {
        let query = format!(
            "SELECT table_name, column_name FROM information_schema.columns \
             WHERE table_schema = {} ORDER BY table_name, ordinal_position",
            quote_literal(&self.database)
        );
        let mut tables: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for line in self.query_lines(&query)? {
            let (table, column) = line
                .split_once('\t')
                .context("malformed information_schema row")?;
            tables
                .entry(table.to_owned())
                .or_default()
                .push(column.to_owned());
        }
        Ok(tables)
    }

    /// The columns of `table`, in ordinal order.
    ///
    /// # Errors
    /// Returns an error if the query fails or the table has no columns.
    pub fn columns(&self, table: &str) -> Result<Vec<Column>> {
        let query = format!(
            "SELECT column_name, column_type FROM information_schema.columns \
             WHERE table_schema = {} AND table_name = {} ORDER BY ordinal_position",
            quote_literal(&self.database),
            quote_literal(table)
        );
        let mut columns = Vec::new();
        for line in self.query_lines(&query)? {
            let (name, mysql_type) = line
                .split_once('\t')
                .context("malformed information_schema row")?;
            columns.push(Column {
                name: name.to_owned(),
                mysql_type: mysql_type.to_owned(),
            });
        }
        if columns.is_empty() {
            bail!("table `{table}` has no columns (does it exist in `MariaDB`?)");
        }
        Ok(columns)
    }

    /// Runs a query in batch mode and returns its output rows (tab-separated, no header).
    ///
    /// # Errors
    /// Returns an error if the client cannot be spawned, exits non-zero, or emits non-UTF-8.
    pub fn query_lines(&self, query: &str) -> Result<Vec<String>> {
        let output = self
            .command()
            .args(["--batch", "--skip-column-names", "--execute", query])
            .output()
            .context("running a mariadb query")?;
        if !output.status.success() {
            bail!(
                "mariadb query failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Ok(String::from_utf8(output.stdout)
            .context("mariadb output was not UTF-8")?
            .lines()
            .map(str::to_owned)
            .collect())
    }
}

/// Postgres connection settings and `psql`-client invocations.
pub struct Postgres {
    host: String,
    port: u16,
    user: String,
    password: String,
    database: String,
}

impl Postgres {
    /// Builds a client for one Postgres database.
    pub fn new(
        host: impl Into<String>,
        port: u16,
        user: impl Into<String>,
        password: impl Into<String>,
        database: impl Into<String>,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            user: user.into(),
            password: password.into(),
            database: database.into(),
        }
    }

    /// A `psql` command with connection flags set (password via `PGPASSWORD`), rc file skipped, and
    /// errors made fatal.
    pub fn command(&self) -> Command {
        let mut cmd = Command::new("psql");
        cmd.env("PGPASSWORD", &self.password)
            .args(["--host", &self.host])
            .args(["--port", &self.port.to_string()])
            .args(["--username", &self.user])
            .args(["--dbname", &self.database])
            .args(["--no-psqlrc", "--set", "ON_ERROR_STOP=1"]);
        cmd
    }

    /// Applies a whole SQL file. `ON_ERROR_STOP=1` is already set by [`Self::command`], so a bad
    /// statement fails the caller rather than leaving the target half-written.
    ///
    /// # Errors
    /// Returns an error if the client cannot be spawned or exits non-zero.
    pub fn apply_file(&self, path: &Path) -> Result<()> {
        let status = self
            .command()
            .args(["--quiet", "--file"])
            .arg(path)
            .status()
            .with_context(|| format!("running psql for {}", path.display()))?;
        if !status.success() {
            bail!(
                "applying {} to Postgres failed with {status}",
                path.display()
            );
        }
        Ok(())
    }

    /// Every column of `schema`, keyed by table name, in ordinal order.
    ///
    /// # Errors
    /// Returns an error if the query fails or its output is malformed.
    pub fn all_columns(&self, schema: &str) -> Result<BTreeMap<String, Vec<String>>> {
        let query = format!(
            "SELECT table_name, column_name FROM information_schema.columns \
             WHERE table_schema = {} ORDER BY table_name, ordinal_position",
            quote_literal(schema)
        );
        let mut tables: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for line in self.query_lines(&query)? {
            let (table, column) = line
                .split_once('\t')
                .context("malformed information_schema row")?;
            tables
                .entry(table.to_owned())
                .or_default()
                .push(column.to_owned());
        }
        Ok(tables)
    }

    /// Runs a query in unaligned tuples-only mode and returns its rows (tab-separated, no header).
    ///
    /// # Errors
    /// Returns an error if the client cannot be spawned, exits non-zero, or emits non-UTF-8.
    pub fn query_lines(&self, query: &str) -> Result<Vec<String>> {
        let output = self
            .command()
            .args([
                "--no-align",
                "--tuples-only",
                "--field-separator",
                "\t",
                "--command",
                query,
            ])
            .output()
            .context("running a psql query")?;
        if !output.status.success() {
            bail!(
                "psql query failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Ok(String::from_utf8(output.stdout)
            .context("psql output was not UTF-8")?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    /// Executes a single SQL statement.
    ///
    /// # Errors
    /// Returns an error if the client cannot be spawned or exits non-zero.
    pub fn execute(&self, sql: &str) -> Result<()> {
        let status = self
            .command()
            .args(["--quiet", "--command", sql])
            .status()
            .context("running a psql command")?;
        if !status.success() {
            bail!("psql command failed with {status}: {sql}");
        }
        Ok(())
    }
}

/// True if `path` names a gzip-compressed file (`.gz` extension).
pub fn is_gzip(path: &Path) -> bool {
    path.extension() == Some(OsStr::new("gz"))
}

/// Lower-cases and double-quotes an identifier, matching the schema produced by `dbtool schema`.
pub fn quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.to_lowercase().replace('"', "\"\""))
}

/// Back-quotes a `MySQL` identifier, doubling any embedded backtick.
///
/// The player migration reads from two databases on one connection (`realmd` for accounts, the
/// characters DB for everything else), so it has to qualify table names — and the database name
/// arrives from a CLI flag.
pub fn quote_ident_mysql(ident: &str) -> String {
    format!("`{}`", ident.replace('`', "``"))
}

/// Single-quotes a SQL string literal, doubling any embedded quote. Both clients accept this form.
pub fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_gzip_detects_the_gz_extension() {
        assert!(is_gzip(Path::new("ClassicDB_1_12_1_z2815.sql.gz")));
        assert!(!is_gzip(Path::new("4482_foo.sql")));
    }

    #[test]
    fn quote_literal_doubles_embedded_quotes() {
        assert_eq!(quote_literal("vanilla"), "'vanilla'");
        assert_eq!(quote_literal("it's"), "'it''s'");
    }

    #[test]
    fn quote_ident_lower_cases_to_match_the_transpiled_schema() {
        assert_eq!(quote_ident("ScriptName"), "\"scriptname\"");
        assert_eq!(quote_ident("entry"), "\"entry\"");
    }

    /// Unlike the Postgres form, the `MySQL` one must preserve case: `classic_characters` and
    /// `realmd` are real database names on a case-sensitive filesystem.
    #[test]
    fn quote_ident_mysql_backticks_and_preserves_case() {
        assert_eq!(
            quote_ident_mysql("classic_characters"),
            "`classic_characters`"
        );
        assert_eq!(quote_ident_mysql("we`ird"), "`we``ird`");
    }
}
