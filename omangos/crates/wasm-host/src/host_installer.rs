//! `HostInstaller` — the control-plane installer a plugin drives during `on-install` /
//! `on-uninstall`.
//!
//! Unlike the hot-path dispatch (which shuttles a [`MapState`](world_core::world::MapState) in and
//! holds no database handle), the installer talks to the **`plugins` Postgres schema** directly:
//! it allocates host-reserved ids, writes plugin-authored content (creature templates, spawns,
//! gossip), and runs capability-gated raw SQL — all recorded in the ownership ledger
//! (`plugins.owned_resource`) so installs are idempotent and uninstall can reverse them. See
//! [ADR 0007](../../../docs/adr/0007-wasm-plugin-system.md) and `docs/design/plugins.md`
//! ("Where plugin data lives").
//!
//! Install runs on the control plane, not the map tick, so the (synchronous) WIT methods bridge to
//! async sqlx via `block_in_place` + `block_on` at the trait boundary; the methods here stay async.

use std::collections::HashSet;

use shared::{HighGuid, ObjectGuid};
use sqlx::{PgPool, QueryBuilder};

use wasmtime::component::Resource;

use crate::PluginCtx;
use crate::bindings::mangos::scripting::game_types::Position;
use crate::bindings::mangos::scripting::lifecycle::{
    CreatureTemplate, HostInstaller, IdKind, InstallError, SettingValue as WitSettingValue,
    SqlValue,
};
use crate::host::id_kind_key;
use crate::settings::SettingValue;

/// The host-internal ledger kind for a plugin-spawned creature's guid counter (no guest `id-kind`
/// enum value). Drawn from a 24-bit-safe range above vanilla's max spawn guid (migration 0004).
const CREATURE_SPAWN_KIND: &str = "creature_spawn";

/// The fixed display-slot weight `define-creature-template` gives the primary model, so the
/// loader's weighted display roll picks it (the column defaults to 0 = never chosen = invisible).
const PRIMARY_DISPLAY_WEIGHT: i64 = 100;

/// A failure while servicing an installer call. Carries context for the host log; the trait
/// boundary maps it to the coarse WIT `install-error` the guest sees.
#[derive(Debug, thiserror::Error)]
pub enum InstallerError {
    /// A database error (connection, constraint, serialization). Maps to `install-error::database`.
    #[error("installer database error: {0}")]
    Database(#[from] sqlx::Error),
    /// The plugin lacks a capability required for the call (e.g. `raw-sql`). Maps to `denied`.
    #[error("capability denied: {0}")]
    Denied(String),
    /// Malformed input from the guest (unknown override column, empty DDL, …). Maps to `invalid`.
    #[error("invalid installer input: {0}")]
    Invalid(String),
    /// A logical conflict the host refuses to resolve silently. Maps to `conflict`.
    #[error("installer conflict: {0}")]
    Conflict(String),
}

impl InstallerError {
    /// The coarse WIT `install-error` the guest sees; the rich context stays in the host log.
    fn to_wit(&self) -> InstallError {
        match self {
            Self::Database(_) => InstallError::Database,
            Self::Denied(_) => InstallError::Denied,
            Self::Invalid(_) => InstallError::Invalid,
            Self::Conflict(_) => InstallError::Conflict,
        }
    }
}

/// The installer's per-plugin database session, alive for one `on-install` / `on-uninstall` call.
///
/// Owns the pool and the plugin's row id, and caches the next ownership-ledger sequence number so
/// repeated allocations within one install order deterministically without re-querying `MAX`.
pub struct InstallerState {
    pool: PgPool,
    /// The plugin's row id in `plugins.plugin`; every owned row is recorded under it.
    plugin_id: i32,
    /// The next `plugins.owned_resource.created_seq` for this plugin (monotonic creation order,
    /// so uninstall can reverse it). Cached and bumped in memory across one install.
    next_seq: i64,
    /// Whether the plugin was granted the `raw-sql` capability — the gate on `execute_sql` /
    /// `query_sql`. Read once from `plugins.plugin.capabilities` at session open.
    raw_sql: bool,
    /// Every `(id_kind, logical_name)` the plugin (re)declared this install. The declarative sweep
    /// after `on-install` removes any owned resource NOT in this set (terraform-style).
    declared: HashSet<(String, String)>,
    /// Every setting key the plugin (re)declared this install. Settings live in their own table, so the
    /// owned-resource sweep above does not reach them and they need their own set — a key the current
    /// version stopped declaring is stale configuration and should not keep appearing in
    /// `plugins config list`.
    declared_settings: HashSet<String>,
}

impl InstallerState {
    /// Opens an installer session for `plugin_id`, reading the current high-water creation sequence
    /// from the ledger (so new resources continue the monotonic order) and the plugin's `raw-sql`
    /// capability grant.
    ///
    /// # Errors
    /// Returns [`InstallerError::Database`] if the ledger or capability read fails.
    pub async fn new(pool: PgPool, plugin_id: i32) -> Result<Self, InstallerError> {
        let next_seq = sqlx::query_scalar!(
            r#"SELECT COALESCE(MAX(created_seq), 0) AS "seq!"
               FROM plugins.owned_resource WHERE plugin_id = $1"#,
            plugin_id,
        )
        .fetch_one(&pool)
        .await?;
        let raw_sql = sqlx::query_scalar!(
            r#"SELECT 'raw-sql' = ANY(capabilities) AS "granted!"
               FROM plugins.plugin WHERE id = $1"#,
            plugin_id,
        )
        .fetch_one(&pool)
        .await?;
        Ok(Self {
            pool,
            plugin_id,
            next_seq,
            raw_sql,
            declared: HashSet::new(),
            declared_settings: HashSet::new(),
        })
    }

    /// Allocates (or returns the existing) host-reserved id for `(kind, logical_name)` owned by this
    /// plugin. Idempotent by construction: a re-install yields the same id and revives a tombstoned
    /// row; a fresh name bumps the per-kind cursor (ids only ever increase — see
    /// `plugins.id_cursor`) and records ownership.
    ///
    /// # Errors
    /// [`InstallerError::Database`] on a query failure; [`InstallerError::Invalid`] if the id kind
    /// is unknown or the allocated value does not fit a `u32`.
    pub async fn allocate_id(
        &mut self,
        kind: IdKind,
        logical_name: &str,
    ) -> Result<u32, InstallerError> {
        self.allocate_named(id_kind_key(kind), logical_name).await
    }

    /// Allocates a host-reserved id for an arbitrary ledger kind string (the [`IdKind`] WIT enum's
    /// stable keys, plus host-internal kinds like `"table"`/`"creature_spawn"` that have no guest
    /// enum). Shares the idempotency + cursor logic with [`allocate_id`](Self::allocate_id).
    async fn allocate_named(
        &mut self,
        id_kind: &str,
        logical_name: &str,
    ) -> Result<u32, InstallerError> {
        // Record the declaration for the post-install sweep (whether the row is new or revived).
        self.declared
            .insert((id_kind.to_owned(), logical_name.to_owned()));
        let mut tx = self.pool.begin().await?;

        // Re-declaration: an existing ledger row keeps its id; clearing `released_at` un-tombstones
        // it (a declarative re-install brings a swept resource back). 0 rows updated => first time.
        if let Some(allocated) = sqlx::query_scalar!(
            "UPDATE plugins.owned_resource SET released_at = NULL
             WHERE plugin_id = $1 AND id_kind = $2 AND logical_name = $3
             RETURNING allocated_id",
            self.plugin_id,
            id_kind,
            logical_name,
        )
        .fetch_optional(&mut *tx)
        .await?
        {
            tx.commit().await?;
            return to_u32(allocated, id_kind);
        }

        // Fresh allocation: bump the per-kind cursor, returning the pre-increment value.
        let allocated = sqlx::query_scalar!(
            r#"UPDATE plugins.id_cursor SET next_id = next_id + 1
               WHERE id_kind = $1 RETURNING (next_id - 1) AS "allocated!""#,
            id_kind,
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| InstallerError::Invalid(format!("unknown id kind `{id_kind}`")))?;

        self.next_seq += 1;
        sqlx::query!(
            "INSERT INTO plugins.owned_resource
                 (plugin_id, id_kind, logical_name, allocated_id, created_seq)
             VALUES ($1, $2, $3, $4, $5)",
            self.plugin_id,
            id_kind,
            logical_name,
            allocated,
            self.next_seq,
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        to_u32(allocated, id_kind)
    }

    /// Upserts a plugin-authored creature template into `plugins.creature_template`, allocating (or
    /// reusing) the creature entry for `logical_name`. Declarative: a re-install overwrites the
    /// owned row (`ON CONFLICT (entry) DO UPDATE`). The typed record carries the core columns; the
    /// `overrides` escape hatch sets any other real column (validated against the table's schema —
    /// the host never interpolates an unchecked identifier). Returns the allocated entry.
    ///
    /// # Errors
    /// [`InstallerError::Invalid`] if an override names a column that does not exist (or a `uint`
    /// override exceeds `i64`); [`InstallerError::Database`] on a query failure.
    pub async fn define_creature_template(
        &mut self,
        logical_name: &str,
        tpl: CreatureTemplate,
    ) -> Result<u32, InstallerError> {
        let entry = self
            .allocate_id(IdKind::CreatureEntry, logical_name)
            .await?;

        // The typed core columns, in a stable order. Overrides merge in afterwards (last wins), so a
        // plugin can also override a core column. `displayidprobability1` is forced non-zero so the
        // single typed display id is actually rolled by the loader.
        let mut columns: Vec<(String, Bind)> = vec![
            ("entry".to_owned(), Bind::Int(i64::from(entry))),
            ("name".to_owned(), Bind::Text(tpl.name)),
            ("subname".to_owned(), Bind::OptText(tpl.subname)),
            ("minlevel".to_owned(), Bind::Int(i64::from(tpl.min_level))),
            ("maxlevel".to_owned(), Bind::Int(i64::from(tpl.max_level))),
            (
                "displayid1".to_owned(),
                Bind::Int(i64::from(tpl.display_id)),
            ),
            (
                "displayidprobability1".to_owned(),
                Bind::Int(PRIMARY_DISPLAY_WEIGHT),
            ),
            ("faction".to_owned(), Bind::Int(i64::from(tpl.faction))),
            ("npcflags".to_owned(), Bind::Int(i64::from(tpl.npc_flags))),
            ("unitflags".to_owned(), Bind::Int(i64::from(tpl.unit_flags))),
            ("scale".to_owned(), Bind::Float(f64::from(tpl.scale))),
            (
                "equipmenttemplateid".to_owned(),
                Bind::Int(i64::from(tpl.equipment_template_id.unwrap_or(0))),
            ),
        ];

        let allowed = self.creature_template_columns().await?;
        for (col, val) in tpl.overrides {
            if !allowed.contains(&col) {
                return Err(InstallerError::Invalid(format!(
                    "override names unknown creature_template column `{col}`"
                )));
            }
            let bind = Bind::from_sql_value(val)?;
            match columns.iter_mut().find(|(c, _)| *c == col) {
                Some(slot) => slot.1 = bind,
                None => columns.push((col, bind)),
            }
        }

        upsert_owned_row(&self.pool, "plugins.creature_template", "entry", columns).await?;
        Ok(entry)
    }

    /// Spawns a plugin-authored creature: allocates (or reuses) a 24-bit-safe guid counter for
    /// `logical_name`, inserts the spawn into `plugins.creature` (the loader UNIONs it with vanilla
    /// spawns), and returns the full 64-bit `ObjectGuid`. Declarative: re-spawning the same logical
    /// name overwrites its row (`ON CONFLICT (guid)`). `entry` is the creature template entry (e.g.
    /// from [`define_creature_template`](Self::define_creature_template) or `allocate_id`).
    ///
    /// # Errors
    /// [`InstallerError::Database`] on a query failure; [`InstallerError::Invalid`] if the allocated
    /// counter is out of range.
    pub async fn spawn_creature(
        &mut self,
        logical_name: &str,
        entry: u32,
        pos: Position,
    ) -> Result<u64, InstallerError> {
        let counter = self
            .allocate_named(CREATURE_SPAWN_KIND, logical_name)
            .await?;

        // Only `guid` is NOT NULL without a default; every other spawn column (spawndist,
        // movementtype, spawntimesecsmin, …) takes its mirrored schema default. Coordinates are
        // NUMERIC in the spawn table — Postgres assignment-casts the bound f64s.
        let columns = vec![
            ("guid".to_owned(), Bind::Int(i64::from(counter))),
            ("id".to_owned(), Bind::Int(i64::from(entry))),
            ("map".to_owned(), Bind::Int(i64::from(pos.map))),
            ("position_x".to_owned(), Bind::Float(f64::from(pos.x))),
            ("position_y".to_owned(), Bind::Float(f64::from(pos.y))),
            ("position_z".to_owned(), Bind::Float(f64::from(pos.z))),
            ("orientation".to_owned(), Bind::Float(f64::from(pos.o))),
        ];
        upsert_owned_row(&self.pool, "plugins.creature", "guid", columns).await?;

        Ok(ObjectGuid::from_high_entry_counter(HighGuid::Unit, entry, counter).raw())
    }

    /// Declares an operator-editable setting: its default, its type, and one line of documentation.
    ///
    /// Declarative like the rest of install, with one asymmetry that matters: a re-install refreshes the
    /// **default**, the **type** and the **doc**, but never touches `value` — the operator's override.
    /// Upgrading a plugin must not silently reset a realm's configuration, and that is only possible
    /// because the default and the override are separate columns.
    ///
    /// Changing a setting's declared *type* between versions leaves an override that may no longer
    /// parse. That is reported at load (the plugin sees the key as unset) rather than guessed at here,
    /// because coercing `"darkmoon,world_buffs"` into a `bool` has no right answer.
    ///
    /// # Errors
    /// Returns [`InstallerError::Invalid`] for an empty key, and [`InstallerError::Database`] if the
    /// write fails.
    pub async fn declare_setting(
        &mut self,
        key: &str,
        default_value: &SettingValue,
        doc: &str,
    ) -> Result<(), InstallerError> {
        let key = key.trim();
        if key.is_empty() {
            return Err(InstallerError::Invalid(
                "a setting key cannot be empty".to_owned(),
            ));
        }
        // Record it for the post-install sweep, whether the row is new or a re-declaration.
        self.declared_settings.insert(key.to_owned());
        sqlx::query(
            "INSERT INTO plugins.plugin_setting
                 (plugin_id, key, value_kind, declared_value, declared_doc, declared_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, now(), now())
             ON CONFLICT (plugin_id, key) DO UPDATE SET
                 value_kind     = EXCLUDED.value_kind,
                 declared_value = EXCLUDED.declared_value,
                 declared_doc   = EXCLUDED.declared_doc,
                 declared_at    = now(),
                 updated_at     = now()",
        )
        .bind(self.plugin_id)
        .bind(key)
        .bind(default_value.kind())
        .bind(default_value.to_storage())
        .bind(doc)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Creates a plugin-owned auxiliary table for structured storage beyond the KV store, returning
    /// its real name. The host owns the name — `plugin_<id>_<logical>` in the `plugins` schema — and
    /// the plugin supplies only the column-definition body. The assembled statement is parsed and
    /// rejected unless it is exactly one plain `CREATE TABLE` of that table (no extra statements, no
    /// `INHERITS` / `LIKE` / `CLONE` / `AS SELECT`), so a crafted `ddl` cannot escape its namespace
    /// or pull in foreign data. Idempotent: `IF NOT EXISTS` plus a stable ledger row, so a
    /// re-install is a no-op.
    ///
    /// # Errors
    /// [`InstallerError::Invalid`] if `logical_name` is not a safe identifier or the DDL is not a
    /// single plain `CREATE TABLE`; [`InstallerError::Database`] on execution failure.
    pub async fn create_table(
        &mut self,
        logical_name: &str,
        ddl: &str,
    ) -> Result<String, InstallerError> {
        let suffix = sanitize_identifier(logical_name)?;
        let real_name = format!("plugin_{}_{suffix}", self.plugin_id);
        if real_name.len() > 63 {
            return Err(InstallerError::Invalid(format!(
                "table name `{real_name}` exceeds Postgres' 63-byte identifier limit"
            )));
        }
        let statement = format!(r#"CREATE TABLE IF NOT EXISTS plugins."{real_name}" ({ddl})"#);
        validate_create_table(&statement)?;

        // Record ownership before creating the table, so uninstall drops it even if the DDL re-runs.
        self.allocate_named("table", logical_name).await?;
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&self.pool)
            .await?;
        Ok(real_name)
    }

    /// The column names of `plugins.creature_template`, the allowlist an override is validated
    /// against before its name is placed into SQL.
    async fn creature_template_columns(&self) -> Result<HashSet<String>, InstallerError> {
        let names = sqlx::query_scalar!(
            r#"SELECT column_name AS "name!" FROM information_schema.columns
               WHERE table_schema = 'plugins' AND table_name = 'creature_template'"#,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(names.into_iter().collect())
    }

    /// Runs a capability-gated raw SQL statement with bound parameters, returning the rows affected.
    /// Mainly for plugin migrations. The host binds every parameter — the guest never string-formats
    /// into the query — but it cannot sandbox or auto-revert the statement, so this requires the
    /// `raw-sql` capability (granted by an admin at install).
    ///
    /// # Errors
    /// [`InstallerError::Denied`] if the plugin lacks `raw-sql`; [`InstallerError::Invalid`] if a
    /// `uint` parameter overflows `i64`; [`InstallerError::Database`] on execution failure.
    pub async fn execute_sql(
        &self,
        query: &str,
        params: Vec<SqlValue>,
    ) -> Result<u64, InstallerError> {
        self.require_raw_sql()?;
        // `AssertSqlSafe`: sqlx 0.9 only accepts a `'static`/owned SQL string here, as an
        // injection guard. Asserting safe is correct for this path — it is gated behind the
        // admin-granted `raw-sql` capability (the audit boundary), and every value is still a bound
        // parameter, never interpolated. The wrapper also copies the string to owned, so the query
        // no longer borrows the caller's `&str`.
        let result = sqlx::query_with(sqlx::AssertSqlSafe(query), build_args(params)?)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected())
    }

    /// Runs a capability-gated raw SQL query with bound parameters, decoding each result cell back
    /// into a typed [`SqlValue`]. Mainly for plugin migrations. Requires `raw-sql` (see
    /// [`execute_sql`](Self::execute_sql)).
    ///
    /// # Errors
    /// [`InstallerError::Denied`] without `raw-sql`; [`InstallerError::Invalid`] on a `uint`
    /// overflow or an unsupported result column type; [`InstallerError::Database`] on failure.
    pub async fn query_sql(
        &self,
        query: &str,
        params: Vec<SqlValue>,
    ) -> Result<Vec<Vec<SqlValue>>, InstallerError> {
        self.require_raw_sql()?;
        // See `execute_sql` for why `AssertSqlSafe` is correct on this capability-gated path.
        let rows = sqlx::query_with(sqlx::AssertSqlSafe(query), build_args(params)?)
            .fetch_all(&self.pool)
            .await?;
        rows.iter().map(row_to_sql_values).collect()
    }

    /// Gate for the raw-SQL methods.
    fn require_raw_sql(&self) -> Result<(), InstallerError> {
        if self.raw_sql {
            Ok(())
        } else {
            Err(InstallerError::Denied(format!(
                "plugin {} lacks the `raw-sql` capability",
                self.plugin_id
            )))
        }
    }

    /// The declarative install sweep, run after `on-install` returns. Any live owned resource the
    /// plugin did **not** re-declare this install is removed (terraform-style): its content row is
    /// deleted and the ledger row is tombstoned (`released_at` set — the id stays reserved, never
    /// recycled). Processed in reverse creation order so dependents go before their dependencies.
    /// Consumes the session (the install is over).
    ///
    /// # Errors
    /// [`InstallerError::Database`] on a query failure.
    pub async fn sweep(self) -> Result<(), InstallerError> {
        let mut tx = self.pool.begin().await?;
        let owned = sqlx::query!(
            r#"SELECT id_kind, logical_name, allocated_id
               FROM plugins.owned_resource
               WHERE plugin_id = $1 AND released_at IS NULL
               ORDER BY created_seq DESC"#,
            self.plugin_id,
        )
        .fetch_all(&mut *tx)
        .await?;

        for row in owned {
            if self
                .declared
                .contains(&(row.id_kind.clone(), row.logical_name.clone()))
            {
                continue;
            }
            // Drop the content the resource owns (kinds with no content writer just tombstone).
            match row.id_kind.as_str() {
                "creature_entry" => {
                    sqlx::query!(
                        "DELETE FROM plugins.creature_template WHERE entry = $1",
                        row.allocated_id,
                    )
                    .execute(&mut *tx)
                    .await?;
                }
                "creature_spawn" => {
                    sqlx::query!(
                        "DELETE FROM plugins.creature WHERE guid = $1",
                        i64::from(row.allocated_id),
                    )
                    .execute(&mut *tx)
                    .await?;
                }
                "table" => {
                    let real_name = format!("plugin_{}_{}", self.plugin_id, row.logical_name);
                    sqlx::query(sqlx::AssertSqlSafe(format!(
                        r#"DROP TABLE IF EXISTS plugins."{real_name}""#
                    )))
                    .execute(&mut *tx)
                    .await?;
                }
                _ => {}
            }
            sqlx::query!(
                "UPDATE plugins.owned_resource SET released_at = now()
                 WHERE plugin_id = $1 AND id_kind = $2 AND logical_name = $3",
                self.plugin_id,
                row.id_kind,
                row.logical_name,
            )
            .execute(&mut *tx)
            .await?;
        }

        // Settings live in their own table, so the loop above does not reach them. A key the current
        // version stopped declaring is stale configuration: it would keep showing up in
        // `plugins config list` as something an operator could set, with nothing reading it.
        //
        // Deleted outright rather than tombstoned, unlike an owned resource. An owned id must never be
        // recycled (a tombstone is what guarantees that), but a setting key carries no such identity —
        // and if a later version re-declares the same key, taking its fresh default is the honest
        // outcome rather than reviving an override written against a meaning that no longer exists.
        //
        // An uninstall passes an empty declared set, which correctly removes the lot.
        let declared: Vec<String> = self.declared_settings.iter().cloned().collect();
        let removed = sqlx::query(
            "DELETE FROM plugins.plugin_setting
             WHERE plugin_id = $1 AND key <> ALL($2)",
        )
        .bind(self.plugin_id)
        .bind(&declared)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if removed > 0 {
            tracing::info!(
                plugin_id = self.plugin_id,
                removed,
                "swept plugin settings the installed version no longer declares"
            );
        }

        tx.commit().await?;
        Ok(())
    }
}

/// Builds the owned argument buffer for a raw query from the guest's typed parameters, in order.
/// Owned values (`text`/`blob`) move into the buffer; integers normalise to `i64` (Postgres casts
/// to the column). Returning `PgArguments` (rather than a borrowed `Query`) keeps the arguments
/// independent of the query string's lifetime.
fn build_args(params: Vec<SqlValue>) -> Result<sqlx::postgres::PgArguments, InstallerError> {
    use sqlx::Arguments;

    let mut args = sqlx::postgres::PgArguments::default();
    for param in params {
        let added = match Bind::from_sql_value(param)? {
            // A typeless null; Postgres infers the parameter type from its use site.
            Bind::Null => args.add(Option::<i64>::None),
            Bind::Int(v) => args.add(v),
            Bind::Float(v) => args.add(v),
            Bind::Text(v) => args.add(v),
            Bind::OptText(v) => args.add(v),
            Bind::Blob(v) => args.add(v),
        };
        added.map_err(|err| InstallerError::Invalid(format!("cannot bind parameter: {err}")))?;
    }
    Ok(args)
}

/// Decodes one result row into typed [`SqlValue`]s, mapping each column by its Postgres type. A
/// `NULL` cell becomes [`SqlValue::Null`]; an unsupported column type is an error (raw SQL should
/// project to the scalar types the contract carries).
fn row_to_sql_values(row: &sqlx::postgres::PgRow) -> Result<Vec<SqlValue>, InstallerError> {
    use sqlx::{Column, Row, TypeInfo};

    row.columns()
        .iter()
        .enumerate()
        .map(|(idx, col)| {
            let value = match col.type_info().name() {
                "INT2" => int_cell(row.try_get::<Option<i16>, _>(idx)?.map(i64::from)),
                "INT4" => int_cell(row.try_get::<Option<i32>, _>(idx)?.map(i64::from)),
                "INT8" => int_cell(row.try_get::<Option<i64>, _>(idx)?),
                "BOOL" => int_cell(
                    row.try_get::<Option<bool>, _>(idx)?
                        .map(|b| i64::from(u8::from(b))),
                ),
                "FLOAT4" => float_cell(row.try_get::<Option<f32>, _>(idx)?.map(f64::from)),
                "FLOAT8" => float_cell(row.try_get::<Option<f64>, _>(idx)?),
                "TEXT" | "VARCHAR" | "BPCHAR" | "NAME" => row
                    .try_get::<Option<String>, _>(idx)?
                    .map_or(SqlValue::Null, SqlValue::Text),
                "BYTEA" => row
                    .try_get::<Option<Vec<u8>>, _>(idx)?
                    .map_or(SqlValue::Null, SqlValue::Blob),
                other => {
                    return Err(InstallerError::Invalid(format!(
                        "query-sql result column `{}` has unsupported type `{other}`",
                        col.name()
                    )));
                }
            };
            Ok(value)
        })
        .collect()
}

/// Wraps a nullable integer cell into a [`SqlValue`].
fn int_cell(value: Option<i64>) -> SqlValue {
    value.map_or(SqlValue::Null, SqlValue::Int)
}

/// Wraps a nullable float cell into a [`SqlValue`].
fn float_cell(value: Option<f64>) -> SqlValue {
    value.map_or(SqlValue::Null, SqlValue::Float)
}

/// One bound value for the dynamic content upsert. Every integer-ish column is normalised to `i64`
/// and relies on Postgres' assignment cast into the narrower column type (`int2`/`int4`/`int8`).
enum Bind {
    Int(i64),
    Float(f64),
    Text(String),
    OptText(Option<String>),
    Blob(Vec<u8>),
    Null,
}

impl Bind {
    /// Maps a guest-supplied typed SQL parameter to a host bind.
    ///
    /// # Errors
    /// [`InstallerError::Invalid`] if a `uint` value does not fit the signed `i64` the columns use.
    fn from_sql_value(value: SqlValue) -> Result<Self, InstallerError> {
        Ok(match value {
            SqlValue::Null => Self::Null,
            SqlValue::Int(v) => Self::Int(v),
            SqlValue::Uint(v) => Self::Int(
                i64::try_from(v)
                    .map_err(|_err| InstallerError::Invalid(format!("uint {v} exceeds i64")))?,
            ),
            SqlValue::Float(v) => Self::Float(v),
            SqlValue::Text(v) => Self::Text(v),
            SqlValue::Blob(v) => Self::Blob(v),
        })
    }
}

/// Emits `INSERT INTO <table> (cols…) VALUES (…) ON CONFLICT (<conflict>) DO UPDATE SET …` for a
/// plugin-owned content row. Column names are caller-validated identifiers (typed core columns or
/// schema-checked overrides); values are bound parameters. Declarative re-install semantics: every
/// non-conflict column is overwritten from the new row.
async fn upsert_owned_row(
    pool: &PgPool,
    table: &str,
    conflict: &str,
    columns: Vec<(String, Bind)>,
) -> Result<(), InstallerError> {
    // Split into parallel name/bind vecs: the names appear in both the column list and the update
    // clause, while each bind is moved once into `push_bind`.
    let (names, binds): (Vec<String>, Vec<Bind>) = columns.into_iter().unzip();

    let mut qb: QueryBuilder<sqlx::Postgres> = QueryBuilder::new("INSERT INTO ");
    qb.push(table).push(" (");
    {
        let mut cols = qb.separated(", ");
        for name in &names {
            cols.push(name);
        }
    }
    qb.push(") VALUES (");
    {
        let mut values = qb.separated(", ");
        for bind in binds {
            match bind {
                Bind::Int(v) => values.push_bind(v),
                Bind::Float(v) => values.push_bind(v),
                Bind::Text(v) => values.push_bind(v),
                Bind::OptText(v) => values.push_bind(v),
                Bind::Blob(v) => values.push_bind(v),
                Bind::Null => values.push("NULL"),
            };
        }
    }
    qb.push(") ON CONFLICT (")
        .push(conflict)
        .push(") DO UPDATE SET ");
    {
        let mut sets = qb.separated(", ");
        for name in &names {
            if name != conflict {
                sets.push(format!("{name} = EXCLUDED.{name}"));
            }
        }
    }
    qb.build().execute(pool).await?;
    Ok(())
}

/// Narrows a host-reserved id (a positive `integer` from the `plugins` schema) to the `u32` the WIT
/// contract hands the guest. The reserved ranges are far above zero, so this only fails on a
/// corrupt cursor.
#[expect(
    clippy::map_err_ignore,
    reason = "the TryFromIntError says only `out of range`, which the message already states"
)]
fn to_u32(allocated: i32, id_kind: &str) -> Result<u32, InstallerError> {
    u32::try_from(allocated)
        .map_err(|_| InstallerError::Invalid(format!("{id_kind} id {allocated} out of range")))
}

/// Validates a plugin logical name as a safe SQL identifier suffix: a non-empty, ≤40-char string of
/// `[a-z][a-z0-9_]*`. Used to build a namespaced table name the host fully controls.
fn sanitize_identifier(name: &str) -> Result<String, InstallerError> {
    let valid = (1..=40).contains(&name.len())
        && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if valid {
        Ok(name.to_owned())
    } else {
        Err(InstallerError::Invalid(format!(
            "logical name `{name}` must match [a-z][a-z0-9_]* (1..=40 chars)"
        )))
    }
}

/// Parses an assembled `CREATE TABLE` and refuses anything a crafted column body could smuggle in:
/// more than one statement (terminator injection), or a `CREATE TABLE` carrying `INHERITS` / `LIKE`
/// / `CLONE` / `AS SELECT` (which can pull in or alias foreign tables). The table name itself is
/// fixed by the host before the column parenthesis, so a body cannot change it.
fn validate_create_table(statement: &str) -> Result<(), InstallerError> {
    use sqlparser::ast::Statement;
    use sqlparser::dialect::PostgreSqlDialect;
    use sqlparser::parser::Parser;

    let parsed = Parser::parse_sql(&PostgreSqlDialect {}, statement)
        .map_err(|err| InstallerError::Invalid(format!("table DDL does not parse: {err}")))?;
    let [Statement::CreateTable(table)] = parsed.as_slice() else {
        return Err(InstallerError::Invalid(
            "table DDL must be exactly one CREATE TABLE statement".to_owned(),
        ));
    };
    if table.inherits.is_some()
        || table.like.is_some()
        || table.clone.is_some()
        || table.query.is_some()
    {
        return Err(InstallerError::Invalid(
            "table DDL may not use INHERITS / LIKE / CLONE / AS SELECT".to_owned(),
        ));
    }
    if table.columns.is_empty() {
        return Err(InstallerError::Invalid(
            "table DDL must define at least one column".to_owned(),
        ));
    }
    Ok(())
}

/// Drives one installer future to completion from inside a synchronous WIT host call, mapping the
/// result to the coarse WIT error (logging the rich context first).
///
/// Install runs on the control plane (not the map tick), so blocking the current worker is fine:
/// `block_in_place` hands the thread back to the runtime while [`Handle::block_on`] drives the
/// future. The caller holds the `&mut InstallerState` borrow across this — sound, because nothing
/// else touches the store during the synchronous call.
fn block<T, F>(future: F) -> Result<T, InstallError>
where
    F: std::future::Future<Output = Result<T, InstallerError>>,
{
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(future)).map_err(
        |err| {
            tracing::error!(%err, "installer call failed");
            err.to_wit()
        },
    )
}

/// The host side of the `installer` resource. Each method resolves the resource to its backing
/// [`InstallerState`] (the resource table owns it for the install) and drives the matching async
/// installer method to completion. The resource is valid for the whole `on-install` /
/// `on-uninstall` call (the host creates it and lends a borrow to the guest), so the table lookup
/// cannot miss.
impl HostInstaller for PluginCtx {
    fn allocate_id(
        &mut self,
        this: Resource<InstallerState>,
        kind: IdKind,
        logical_name: String,
    ) -> Result<u32, InstallError> {
        let installer = self.installer(&this);
        block(installer.allocate_id(kind, &logical_name))
    }

    fn define_creature_template(
        &mut self,
        this: Resource<InstallerState>,
        logical_name: String,
        tpl: CreatureTemplate,
    ) -> Result<u32, InstallError> {
        let installer = self.installer(&this);
        block(installer.define_creature_template(&logical_name, tpl))
    }

    fn spawn_creature(
        &mut self,
        this: Resource<InstallerState>,
        logical_name: String,
        entry: u32,
        pos: Position,
    ) -> Result<u64, InstallError> {
        let installer = self.installer(&this);
        block(installer.spawn_creature(&logical_name, entry, pos))
    }

    fn create_table(
        &mut self,
        this: Resource<InstallerState>,
        logical_name: String,
        ddl: String,
    ) -> Result<String, InstallError> {
        let installer = self.installer(&this);
        block(installer.create_table(&logical_name, &ddl))
    }

    fn declare_setting(
        &mut self,
        this: Resource<InstallerState>,
        key: String,
        default_value: WitSettingValue,
        doc: String,
    ) -> Result<(), InstallError> {
        let value = match default_value {
            WitSettingValue::Flag(on) => SettingValue::Flag(on),
            WitSettingValue::Number(number) => SettingValue::Number(number),
            WitSettingValue::Decimal(rate) => SettingValue::Decimal(rate),
            WitSettingValue::Text(text) => SettingValue::Text(text),
            WitSettingValue::List(names) => SettingValue::List(names),
        };
        let installer = self.installer(&this);
        block(installer.declare_setting(&key, &value, &doc))
    }

    fn execute_sql(
        &mut self,
        this: Resource<InstallerState>,
        query: String,
        params: Vec<SqlValue>,
    ) -> Result<u64, InstallError> {
        let installer = self.installer(&this);
        block(installer.execute_sql(&query, params))
    }

    fn query_sql(
        &mut self,
        this: Resource<InstallerState>,
        query: String,
        params: Vec<SqlValue>,
    ) -> Result<Vec<Vec<SqlValue>>, InstallError> {
        let installer = self.installer(&this);
        block(installer.query_sql(&query, params))
    }

    fn drop(&mut self, rep: Resource<InstallerState>) -> wasmtime::Result<()> {
        // The host normally reclaims the session explicitly after the install (to run the sweep);
        // this fires only if the guest drops its borrow first. Idempotent either way.
        let _ = self.table.delete(rep);
        Ok(())
    }
}

impl PluginCtx {
    /// Resolves an `installer` resource handle to its backing session. The host owns the resource
    /// for the entire install call, so the lookup is infallible by construction.
    fn installer(&mut self, this: &Resource<InstallerState>) -> &mut InstallerState {
        self.table
            .get_mut(this)
            .expect("installer resource is live for the whole on-install call")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Connects to the dev database in the `plugins` search path and ensures the schema is present.
    async fn connect() -> Result<PgPool, anyhow::Error> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "plugins".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        // The migrator's tracking table lands in the `plugins` search path, so the schema must
        // exist before it runs (mirrors how the server bootstraps each schema).
        sqlx::query("CREATE SCHEMA IF NOT EXISTS plugins")
            .execute(&pool)
            .await?;
        db::PLUGINS_MIGRATIONS.run(&pool).await?;
        Ok(pool)
    }

    /// Inserts a throwaway plugin row (no capabilities) and returns its id; the caller deletes it
    /// (cascading the ledger) on cleanup.
    async fn insert_plugin(pool: &PgPool) -> Result<i32, anyhow::Error> {
        insert_plugin_with_caps(pool, &[]).await
    }

    /// Inserts a throwaway plugin row granted `caps` (e.g. `["raw-sql"]`).
    async fn insert_plugin_with_caps(pool: &PgPool, caps: &[&str]) -> Result<i32, anyhow::Error> {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let name = format!("itest-{suffix}");
        let caps: Vec<String> = caps.iter().map(|c| (*c).to_owned()).collect();
        let id = sqlx::query_scalar!(
            "INSERT INTO plugins.plugin (name, version, capabilities)
             VALUES ($1, '0.0.0', $2) RETURNING id",
            &name,
            &caps,
        )
        .fetch_one(pool)
        .await?;
        Ok(id)
    }

    /// A minimal valid creature template carrying just a name.
    fn minimal_template(name: &str) -> CreatureTemplate {
        CreatureTemplate {
            name: name.to_owned(),
            subname: None,
            min_level: 1,
            max_level: 1,
            display_id: 1,
            faction: 1,
            npc_flags: 0,
            unit_flags: 0,
            scale: 1.0,
            equipment_template_id: None,
            overrides: vec![],
        }
    }

    #[tokio::test]
    #[ignore = "requires a running Postgres with the plugins schema (docker-compose)"]
    async fn allocate_id_is_idempotent_per_logical_name() -> Result<(), anyhow::Error> {
        // Arrange
        let pool = connect().await?;
        let plugin_id = insert_plugin(&pool).await?;
        let mut installer = InstallerState::new(pool.clone(), plugin_id).await?;

        // Act: allocate the same logical name twice, and a different one once.
        let first = installer
            .allocate_id(IdKind::CreatureEntry, "boss-npc")
            .await?;
        let again = installer
            .allocate_id(IdKind::CreatureEntry, "boss-npc")
            .await?;
        let other = installer
            .allocate_id(IdKind::CreatureEntry, "vendor-npc")
            .await?;

        // Assert: same name => same id (from the reserved range); a new name => a fresh, higher id.
        assert_eq!(
            first, again,
            "re-declaring a logical name returns the same id"
        );
        assert!(
            (8_000_000..16_777_216).contains(&first),
            "creature ids draw from the reserved 24-bit-safe range"
        );
        assert!(other > first, "a new logical name advances the cursor");

        // Cleanup (cascades owned_resource); the cursor stays advanced — ids are never recycled.
        sqlx::query!("DELETE FROM plugins.plugin WHERE id = $1", plugin_id)
            .execute(&pool)
            .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a running Postgres with the plugins schema (docker-compose)"]
    async fn define_creature_template_writes_typed_core_and_overrides() -> Result<(), anyhow::Error>
    {
        // Arrange
        let pool = connect().await?;
        let plugin_id = insert_plugin(&pool).await?;
        let mut installer = InstallerState::new(pool.clone(), plugin_id).await?;
        let tpl = CreatureTemplate {
            name: "Test Boss".to_owned(),
            subname: Some("the Tester".to_owned()),
            min_level: 60,
            max_level: 62,
            display_id: 12345,
            faction: 14,
            npc_flags: 0,
            unit_flags: 0,
            scale: 1.5,
            equipment_template_id: None,
            // An override on a non-core column the loader needs for a usable creature.
            overrides: vec![
                ("unitclass".to_owned(), SqlValue::Int(1)),
                ("minlevelhealth".to_owned(), SqlValue::Int(5000)),
            ],
        };

        // Act
        let entry = installer.define_creature_template("test-boss", tpl).await?;

        // Assert: typed core + the forced display weight + the overrides all landed.
        let row = sqlx::query!(
            r#"SELECT name, minlevel, displayid1, displayidprobability1,
                      scale::real AS "scale!", unitclass, minlevelhealth
               FROM plugins.creature_template WHERE entry = $1"#,
            i32::try_from(entry)?,
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(row.name.trim_end(), "Test Boss");
        assert_eq!(i64::from(row.minlevel), 60);
        assert_eq!(i64::from(row.displayid1), 12345);
        assert_eq!(
            i64::from(row.displayidprobability1),
            PRIMARY_DISPLAY_WEIGHT,
            "the typed display id is weighted so the loader rolls it"
        );
        assert!((row.scale - 1.5).abs() < f32::EPSILON);
        assert_eq!(i64::from(row.unitclass), 1, "override column applied");
        assert_eq!(row.minlevelhealth, 5000);

        // A re-definition keeps the entry and overwrites the row (declarative install).
        let renamed = CreatureTemplate {
            name: "Renamed".to_owned(),
            subname: None,
            min_level: 61,
            max_level: 61,
            display_id: 999,
            faction: 14,
            npc_flags: 0,
            unit_flags: 0,
            scale: 1.0,
            equipment_template_id: None,
            overrides: vec![],
        };
        let entry_again = installer
            .define_creature_template("test-boss", renamed)
            .await?;
        assert_eq!(entry, entry_again, "same logical name keeps the entry");
        let name = sqlx::query_scalar!(
            "SELECT name FROM plugins.creature_template WHERE entry = $1",
            i32::try_from(entry)?,
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(name.trim_end(), "Renamed", "re-define overwrote the row");

        // An override on a non-existent column is rejected, never interpolated.
        let bogus = CreatureTemplate {
            name: "Bad".to_owned(),
            subname: None,
            min_level: 1,
            max_level: 1,
            display_id: 1,
            faction: 1,
            npc_flags: 0,
            unit_flags: 0,
            scale: 1.0,
            equipment_template_id: None,
            overrides: vec![("not_a_column".to_owned(), SqlValue::Int(1))],
        };
        let rejected = installer.define_creature_template("bad-npc", bogus).await;
        assert!(
            matches!(rejected, Err(InstallerError::Invalid(_))),
            "unknown override column is rejected"
        );

        // Cleanup
        sqlx::query!(
            "DELETE FROM plugins.creature_template WHERE entry = $1",
            i32::try_from(entry)?,
        )
        .execute(&pool)
        .await?;
        sqlx::query!("DELETE FROM plugins.plugin WHERE id = $1", plugin_id)
            .execute(&pool)
            .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a running Postgres with the plugins schema (docker-compose)"]
    async fn raw_sql_round_trips_and_is_capability_gated() -> Result<(), anyhow::Error> {
        // Arrange: one plugin granted raw-sql, one without.
        let pool = connect().await?;
        let granted_id = insert_plugin_with_caps(&pool, &["raw-sql"]).await?;
        let denied_id = insert_plugin(&pool).await?;
        let granted = InstallerState::new(pool.clone(), granted_id).await?;
        let denied = InstallerState::new(pool.clone(), denied_id).await?;

        // Act: write a KV row via execute_sql, read it back via query_sql (bound params, decoded).
        let affected = granted
            .execute_sql(
                "INSERT INTO plugins.kv (plugin_id, key, value) VALUES ($1, $2, $3)",
                vec![
                    SqlValue::Int(i64::from(granted_id)),
                    SqlValue::Text("greeting".to_owned()),
                    SqlValue::Blob(b"hello".to_vec()),
                ],
            )
            .await?;
        let rows = granted
            .query_sql(
                "SELECT key, value FROM plugins.kv WHERE plugin_id = $1",
                vec![SqlValue::Int(i64::from(granted_id))],
            )
            .await?;

        // Assert: one row affected; the decoded cells round-trip text + bytea.
        assert_eq!(affected, 1);
        assert_eq!(rows.len(), 1, "one kv row for the plugin");
        let row = rows.first().expect("one decoded row");
        assert!(
            matches!(row.first(), Some(SqlValue::Text(k)) if k == "greeting"),
            "text column decodes"
        );
        assert!(
            matches!(row.get(1), Some(SqlValue::Blob(v)) if v == b"hello"),
            "bytea column decodes"
        );

        // A plugin without the capability is denied before any SQL runs.
        let refused = denied.execute_sql("SELECT 1", vec![]).await;
        assert!(
            matches!(refused, Err(InstallerError::Denied(_))),
            "raw-sql is capability-gated"
        );

        // Cleanup (KV cascades with the plugin rows).
        sqlx::query!(
            "DELETE FROM plugins.plugin WHERE id = ANY($1)",
            &[granted_id, denied_id][..],
        )
        .execute(&pool)
        .await?;
        Ok(())
    }

    #[test]
    fn sanitize_identifier_rejects_unsafe_names() {
        assert!(sanitize_identifier("scores").is_ok());
        assert!(sanitize_identifier("kill_count_v2").is_ok());
        assert!(sanitize_identifier("Scores").is_err(), "uppercase");
        assert!(sanitize_identifier("1scores").is_err(), "leading digit");
        assert!(sanitize_identifier("a b").is_err(), "whitespace");
        assert!(sanitize_identifier("drop;table").is_err(), "punctuation");
        assert!(sanitize_identifier("").is_err(), "empty");
    }

    #[test]
    fn validate_create_table_rejects_injection_and_foreign_pulls() {
        let ok = r#"CREATE TABLE IF NOT EXISTS plugins."plugin_1_scores" (id bigint primary key, score integer)"#;
        assert!(validate_create_table(ok).is_ok());

        let two = r#"CREATE TABLE IF NOT EXISTS plugins."plugin_1_x" (id int); DROP TABLE vanilla.character"#;
        assert!(
            matches!(validate_create_table(two), Err(InstallerError::Invalid(_))),
            "a statement terminator is rejected"
        );

        let inherits = r#"CREATE TABLE IF NOT EXISTS plugins."plugin_1_x" (id int) INHERITS (vanilla.character)"#;
        assert!(
            matches!(
                validate_create_table(inherits),
                Err(InstallerError::Invalid(_))
            ),
            "INHERITS is rejected"
        );

        let ctas = r#"CREATE TABLE IF NOT EXISTS plugins."plugin_1_x" (id int) AS SELECT guid FROM vanilla.character"#;
        assert!(
            matches!(validate_create_table(ctas), Err(InstallerError::Invalid(_))),
            "AS SELECT is rejected"
        );
    }

    #[tokio::test]
    #[ignore = "requires a running Postgres with the plugins schema (docker-compose)"]
    async fn create_table_namespaces_and_is_idempotent() -> Result<(), anyhow::Error> {
        // Arrange
        let pool = connect().await?;
        let plugin_id = insert_plugin(&pool).await?;
        let mut installer = InstallerState::new(pool.clone(), plugin_id).await?;
        let ddl = "id bigint primary key, score integer not null default 0";

        // Act
        let name = installer.create_table("scores", ddl).await?;

        // Assert: namespaced under the plugin id, the table exists, and a re-create is a no-op.
        assert_eq!(name, format!("plugin_{plugin_id}_scores"));
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM information_schema.tables
             WHERE table_schema = 'plugins' AND table_name = $1)",
        )
        .bind(&name)
        .fetch_one(&pool)
        .await?;
        assert!(exists, "the namespaced table was created");
        let again = installer.create_table("scores", ddl).await?;
        assert_eq!(again, name, "re-create returns the same name (idempotent)");

        // An unsafe logical name is rejected before any SQL runs.
        assert!(installer.create_table("Bad Name", ddl).await.is_err());

        // Cleanup
        sqlx::query(sqlx::AssertSqlSafe(format!(
            r#"DROP TABLE IF EXISTS plugins."{name}""#
        )))
        .execute(&pool)
        .await?;
        sqlx::query!("DELETE FROM plugins.plugin WHERE id = $1", plugin_id)
            .execute(&pool)
            .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a running Postgres with the plugins schema (docker-compose)"]
    async fn spawn_creature_writes_spawn_and_returns_guid() -> Result<(), anyhow::Error> {
        // Arrange
        let pool = connect().await?;
        let plugin_id = insert_plugin(&pool).await?;
        let mut installer = InstallerState::new(pool.clone(), plugin_id).await?;
        let template = CreatureTemplate {
            name: "Spawned Boss".to_owned(),
            subname: None,
            min_level: 60,
            max_level: 60,
            display_id: 12345,
            faction: 14,
            npc_flags: 0,
            unit_flags: 0,
            scale: 1.0,
            equipment_template_id: None,
            overrides: vec![],
        };
        let entry = installer.define_creature_template("boss", template).await?;
        let pos = Position {
            map: 0,
            x: -8949.95,
            y: -132.49,
            z: 83.53,
            o: 1.5,
        };

        // Act
        let guid = installer.spawn_creature("boss-spawn", entry, pos).await?;

        // Assert: the spawn row carries the entry + map, and the returned guid is the canonical
        // (high | entry | counter) encoding of that row's counter.
        let row = sqlx::query!(
            r#"SELECT guid, id AS "id!", map FROM plugins.creature WHERE id = $1"#,
            i32::try_from(entry)?,
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            u32::try_from(row.id)?,
            entry,
            "spawn references the template"
        );
        assert_eq!(row.map, 0);
        let counter = u32::try_from(row.guid)?;
        assert!(
            (10_000_000..16_777_216).contains(&counter),
            "spawn counter is in the 24-bit-safe reserved range"
        );
        let expected = ObjectGuid::from_high_entry_counter(HighGuid::Unit, entry, counter).raw();
        assert_eq!(guid, expected, "returned guid matches the stored spawn");

        // Re-spawning the same logical name is idempotent.
        let again = installer.spawn_creature("boss-spawn", entry, pos).await?;
        assert_eq!(again, guid, "re-spawn keeps the same guid");

        // Cleanup (plugins.creature has no FK to the plugin row).
        sqlx::query!(
            "DELETE FROM plugins.creature WHERE guid = $1",
            i64::from(counter),
        )
        .execute(&pool)
        .await?;
        sqlx::query!(
            "DELETE FROM plugins.creature_template WHERE entry = $1",
            i32::try_from(entry)?,
        )
        .execute(&pool)
        .await?;
        sqlx::query!("DELETE FROM plugins.plugin WHERE id = $1", plugin_id)
            .execute(&pool)
            .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a running Postgres with the plugins schema (docker-compose)"]
    async fn sweep_removes_undeclared_owned_resources() -> Result<(), anyhow::Error> {
        // Arrange: install 1 declares two creature templates.
        let pool = connect().await?;
        let plugin_id = insert_plugin(&pool).await?;
        let mut install1 = InstallerState::new(pool.clone(), plugin_id).await?;
        let entry_a = install1
            .define_creature_template("npc-a", minimal_template("A"))
            .await?;
        let entry_b = install1
            .define_creature_template("npc-b", minimal_template("B"))
            .await?;

        // Act: install 2 re-declares only A, then sweeps.
        let mut install2 = InstallerState::new(pool.clone(), plugin_id).await?;
        install2
            .define_creature_template("npc-a", minimal_template("A-updated"))
            .await?;
        install2.sweep().await?;

        // Assert: A's content survives; B's content is gone and its ledger row is tombstoned, but
        // the id stays reserved (the row is not deleted).
        let a_present: bool = sqlx::query_scalar!(
            r#"SELECT EXISTS(SELECT 1 FROM plugins.creature_template WHERE entry = $1) AS "e!""#,
            i32::try_from(entry_a)?,
        )
        .fetch_one(&pool)
        .await?;
        let b_present: bool = sqlx::query_scalar!(
            r#"SELECT EXISTS(SELECT 1 FROM plugins.creature_template WHERE entry = $1) AS "e!""#,
            i32::try_from(entry_b)?,
        )
        .fetch_one(&pool)
        .await?;
        let b_tombstoned: bool = sqlx::query_scalar!(
            r#"SELECT released_at IS NOT NULL AS "t!"
               FROM plugins.owned_resource
               WHERE plugin_id = $1 AND id_kind = 'creature_entry' AND logical_name = 'npc-b'"#,
            plugin_id,
        )
        .fetch_one(&pool)
        .await?;
        assert!(a_present, "re-declared resource survives");
        assert!(!b_present, "un-redeclared resource's content is swept");
        assert!(b_tombstoned, "swept resource is tombstoned, not deleted");

        // Cleanup
        sqlx::query!(
            "DELETE FROM plugins.creature_template WHERE entry = ANY($1)",
            &[i32::try_from(entry_a)?, i32::try_from(entry_b)?][..],
        )
        .execute(&pool)
        .await?;
        sqlx::query!("DELETE FROM plugins.plugin WHERE id = $1", plugin_id)
            .execute(&pool)
            .await?;
        Ok(())
    }
}
