//! The install/uninstall context — the db/world handle a plugin gets during `on_install` /
//! `on_uninstall`.
//!
//! Everything created through it is recorded in the host's ownership ledger under this plugin, so
//! uninstall (and re-install sweeps) are driven by the host, not by plugin code. This is the thin
//! forwarding layer over the generated `installer` resource; the richer typed builders (a
//! `CreatureTemplate` with `Slot`/flag enums) are a later refinement — for now the generated
//! contract types are used directly.

use crate::mangos::scripting::game_types::Position;
use crate::mangos::scripting::lifecycle::{
    CreatureTemplate, IdKind, InstallError, Installer, SettingValue, SqlValue,
};

/// Install-scoped access to the host's content/db layer. Valid only during `on_install` /
/// `on_uninstall`; the handle cannot escape the call.
pub struct InstallCtx<'i> {
    installer: &'i Installer,
}

impl<'i> InstallCtx<'i> {
    /// Wraps the installer handle. Called by the generated lifecycle shim.
    #[doc(hidden)]
    #[must_use]
    pub fn new(installer: &'i Installer) -> Self {
        Self { installer }
    }

    /// Allocates (idempotently, by `logical_name`) a host-reserved id of `kind` for this plugin.
    ///
    /// # Errors
    /// [`InstallError`] if the id space is exhausted or the host rejects the request.
    pub fn allocate_id(&self, kind: IdKind, logical_name: &str) -> Result<u32, InstallError> {
        self.installer.allocate_id(kind, logical_name)
    }

    /// Declares an operator-editable setting: its `default`, its type (fixed by which
    /// [`Setting`](crate::setting::Setting) builder you use), and one line of documentation the operator
    /// sees in `plugins config list`.
    ///
    /// Declarative like the rest of install: a re-install refreshes the default and the documentation,
    /// but **never** discards an operator's override — upgrading a plugin must not silently reset a
    /// realm's configuration. A key this version stops declaring is swept.
    ///
    /// Read it back at runtime with [`setting::flag`](crate::setting::flag) and friends.
    ///
    /// ```ignore
    /// ctx.declare_setting("offer.hardcore", Setting::flag(true), "Offer the Hardcore ruleset")?;
    /// ```
    ///
    /// # Errors
    /// [`InstallError`] if the key is empty or the host cannot record it.
    pub fn declare_setting(
        &self,
        key: &str,
        default: SettingValue,
        doc: &str,
    ) -> Result<(), InstallError> {
        self.installer.declare_setting(key, &default, doc)
    }

    /// Creates or overwrites a creature template under `logical_name`, returning its entry id.
    ///
    /// # Errors
    /// [`InstallError`] on a schema/validation failure (e.g. an unknown override column).
    pub fn define_creature_template(
        &self,
        logical_name: &str,
        tpl: &CreatureTemplate,
    ) -> Result<u32, InstallError> {
        self.installer.define_creature_template(logical_name, tpl)
    }

    /// Spawns a creature of `entry` at `pos`, returning its guid.
    ///
    /// # Errors
    /// [`InstallError`] if the spawn cannot be created.
    pub fn spawn_creature(
        &self,
        logical_name: &str,
        entry: u32,
        pos: Position,
    ) -> Result<u64, InstallError> {
        self.installer.spawn_creature(logical_name, entry, pos)
    }

    /// Creates a plugin-owned table (the host namespaces the name and drops it on uninstall),
    /// returning the real table name.
    ///
    /// # Errors
    /// [`InstallError`] if the DDL is rejected.
    pub fn create_table(&self, logical_name: &str, ddl: &str) -> Result<String, InstallError> {
        self.installer.create_table(logical_name, ddl)
    }

    /// Runs a parameterized write. Capability-gated (`raw-sql` + admin); the host cannot
    /// auto-revert it, so pair every use with cleanup in `on_uninstall`. Returns rows affected.
    ///
    /// # Errors
    /// [`InstallError::Denied`] without the capability, or a database error.
    pub fn execute_sql(&self, query: &str, params: &[SqlValue]) -> Result<u64, InstallError> {
        self.installer.execute_sql(query, params)
    }

    /// Runs a parameterized read (mainly for migrations). Capability-gated like
    /// [`InstallCtx::execute_sql`].
    ///
    /// # Errors
    /// [`InstallError::Denied`] without the capability, or a database error.
    pub fn query_sql(
        &self,
        query: &str,
        params: &[SqlValue],
    ) -> Result<Vec<Vec<SqlValue>>, InstallError> {
        self.installer.query_sql(query, params)
    }
}
