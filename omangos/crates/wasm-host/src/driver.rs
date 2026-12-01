//! The plugin **host driver**: loads a plugin component, wires the host imports + WASI onto a
//! `Linker`, and runs the control-plane lifecycle (`on-install` / `on-uninstall`).
//!
//! This is orchestration glue over wasmtime, so the driver returns wasmtime's own `Result` (its
//! `Error` carries a context chain like `anyhow`, and converts any `std::error::Error` such as
//! `sqlx::Error` / [`InstallerError`](crate::InstallerError)) rather than a `thiserror` enum — the
//! typed errors live one layer down in [`InstallerState`](crate::host_installer::InstallerState).
//!
//! Threading: wasmtime host calls are synchronous, but the installer does async sqlx. Install runs
//! on the control plane, not the map tick, so the driver bridges sync→async with
//! `block_in_place`+`block_on` (see [`block_on`]); it must therefore run on a multi-thread tokio
//! runtime.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use shared::ObjectGuid;
use sqlx::PgPool;
use wasmtime::Result;
use wasmtime::component::{Component, Linker, Resource};
use wasmtime::error::Context as _;
use wasmtime::{Engine, Store};
use world_core::world::MapState;

use crate::PluginCtx;
use crate::bindings::Plugin;
use crate::bindings::mangos::scripting::game_types::{
    AddonChannel, AuctionAction, DeathCause, GossipSource, HonorSource, MoneySource,
    ReputationSource, ResurrectMethod, SkillSource, TradeStage, XpSource,
};
use crate::ctx::PlayerHandle;
use crate::host_installer::InstallerState;
use crate::kv::{PluginKv, SharedKv};
use crate::settings::{PluginSettings, SharedSettings};

/// Fuel granted to a plugin per guest call. Exhaustion traps the call (a strike under the trap
/// policy) without taking down the host; generous enough for ordinary event handlers.
const DISPATCH_FUEL: u64 = 50_000_000;

/// A plugin component's static identity, read from its `metadata()` export without installing it.
/// Stamped into the component from the plugin crate's Cargo metadata by the SDK.
#[derive(Debug, Clone)]
pub struct PluginMetadata {
    /// The plugin crate name (`CARGO_PKG_NAME`).
    pub name: String,
    /// The plugin crate version (`CARGO_PKG_VERSION`).
    pub version: String,
    /// The plugin crate description (`CARGO_PKG_DESCRIPTION`), empty if unset.
    pub description: String,
}

/// A loaded plugin runtime: the wasmtime engine and a `Linker` with every host import (the generated
/// host bindings + WASI) registered once. Cheap to reuse across installs.
pub struct PluginHost {
    engine: Engine,
    linker: Linker<PluginCtx>,
    /// One durable KV store per plugin registry id, hydrated on first use and handed to every
    /// [`LoadedPlugin`] built for that plugin — so a plugin's state is shared across map tasks
    /// rather than diverging per `Store`. See [`crate::kv`].
    kv_stores: parking_lot::Mutex<HashMap<i32, SharedKv>>,
    /// The same, for the operator's settings ([`crate::settings`]). Shared for the same reason and
    /// refreshed on reload, so `plugins config set` + `plugins reload` takes effect on every map at
    /// once instead of whichever map task happens to reload first.
    setting_stores: parking_lot::Mutex<HashMap<i32, SharedSettings>>,
}

impl PluginHost {
    /// Builds the engine (component model on) and a linker carrying the plugin host imports and a
    /// minimal sandboxed WASI.
    ///
    /// # Errors
    /// Returns an error if the engine or linker setup fails.
    pub fn new() -> Result<Self> {
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        // Fuel bounds a misbehaving plugin's CPU per call (exhaustion traps); the budget is reset
        // before each guest invocation (see [`DISPATCH_FUEL`]).
        config.consume_fuel(true);
        let engine = Engine::new(&config).context("create wasmtime engine")?;

        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).context("link WASI")?;
        Plugin::add_to_linker::<_, wasmtime::component::HasSelf<_>>(&mut linker, |state| state)
            .context("link plugin host imports")?;

        Ok(Self {
            engine,
            linker,
            kv_stores: parking_lot::Mutex::new(HashMap::new()),
            setting_stores: parking_lot::Mutex::new(HashMap::new()),
        })
    }

    /// The durable KV store for plugin `plugin_id`, hydrating it from `plugins.kv` on first use.
    ///
    /// Every later caller for the same id gets the same handle, so all of a plugin's copies (one per
    /// map task, plus the world plugin host) read and write one cache: a value written on one map is
    /// visible on every other immediately, with no restart and no reload.
    fn kv_store(&self, pool: &PgPool, plugin_id: i32) -> SharedKv {
        // Fast path: already hydrated. Held only for the lookup.
        if let Some(existing) = self.kv_stores.lock().get(&plugin_id) {
            return Arc::clone(existing);
        }
        // Hydrate outside the lock — this is a query, and the registry lock must never be held
        // across it. A concurrent loader may hydrate the same plugin meanwhile; the `entry` below
        // resolves that race in favour of whichever landed first, so there is still exactly one
        // store per plugin (and the loser's freshly-read rows are simply discarded, since both read
        // the same table).
        let values = block_on(crate::kv::load(pool, plugin_id));
        let keys = values.len();
        let mut stores = self.kv_stores.lock();
        match stores.entry(plugin_id) {
            std::collections::hash_map::Entry::Occupied(entry) => Arc::clone(entry.get()),
            std::collections::hash_map::Entry::Vacant(entry) => {
                tracing::debug!(plugin_id, keys, "hydrated a plugin's durable KV");
                Arc::clone(entry.insert(Arc::new(parking_lot::Mutex::new(PluginKv::new(
                    plugin_id,
                    values,
                    pool.clone(),
                )))))
            }
        }
    }

    /// Loads + instantiates a component and runs its `init` (which fills the registration map),
    /// leaving a [`Store`] ready for either install or dispatch. Fuel is primed for the call.
    fn instantiate(
        &self,
        plugin_id: i32,
        name: &str,
        owned_ids: OwnedIds,
        kv: SharedKv,
        settings: SharedSettings,
        component_path: &Path,
    ) -> Result<(Plugin, Store<PluginCtx>)> {
        let component = Component::from_file(&self.engine, component_path)
            .with_context(|| format!("load component {}", component_path.display()))?;
        let mut store = Store::new(&self.engine, PluginCtx::new(plugin_id, name, kv, settings));
        // The plugin's installer-allocated ids must be in place before `init`, since an
        // `owned("name")` gossip registration resolves them via `lookup-id` from inside `init`.
        store.data_mut().owned_ids = owned_ids;
        store.set_fuel(DISPATCH_FUEL)?;
        let plugin = Plugin::instantiate(&mut store, &component, &self.linker)
            .context("instantiate plugin component")?;
        plugin
            .mangos_scripting_events()
            .call_init(&mut store)
            .context("guest init()")?;
        Ok((plugin, store))
    }

    /// Installs the plugin component at `component_path` under manifest `name`: registers (or
    /// updates) the plugin row, instantiates the component, runs the guest `init` then `on-install`,
    /// and finishes with the declarative sweep of un-redeclared owned resources.
    ///
    /// Idempotent: a re-install reuses the plugin row and (per the installer) the same allocated ids.
    ///
    /// The registered version is read from the component's own `metadata()` export rather than taken
    /// as a parameter. A caller-supplied version is a caller-supplied *claim*, and every caller in the
    /// tree got it wrong — the admin CLI defaulted to `0.0.0` and `plugins reload` sent an empty
    /// string, so the registry disagreed with the code it was describing.
    ///
    /// # Errors
    /// Returns an error if the database, component load, instantiation, guest call, or sweep fails,
    /// or if the guest's `on-install` returns an error.
    pub fn install(&self, pool: &PgPool, name: &str, component_path: &Path) -> Result<()> {
        // A second instantiation, but install is rare and this keeps the version un-fakeable: there is
        // no argument through which a wrong one can arrive.
        let version = self.read_metadata(component_path)?.version;
        let plugin_id =
            block_on(register_plugin(pool, name, &version)).context("register plugin row")?;
        // Install's own `init` doesn't dispatch, so it needs no owned-id cache; `on-install` defines
        // the ids that later loads will resolve. The KV store is the real one, so an `on-install`
        // that seeds durable state (a schema marker, a migration stamp) persists it.
        let kv = self.kv_store(pool, plugin_id);
        let settings = self.setting_store(pool, plugin_id);
        let (plugin, mut store) = self.instantiate(
            plugin_id,
            name,
            OwnedIds::new(),
            kv,
            settings,
            component_path,
        )?;
        let events = plugin.mangos_scripting_events();

        // Hand the guest a borrow of its installer session; reclaim the owned resource afterwards to
        // run the sweep.
        let installer = block_on(InstallerState::new(pool.clone(), plugin_id))
            .context("open installer session")?;
        let resource = store.data_mut().table.push(installer)?;
        let borrow = Resource::new_borrow(resource.rep());
        events
            .call_on_install(&mut store, borrow, None)
            .context("guest on_install()")?
            .map_err(|err| wasmtime::format_err!("plugin `{name}` on_install reported: {err}"))?;

        let installer = store.data_mut().table.delete(resource)?;
        block_on(installer.sweep()).context("declarative sweep")?;
        Ok(())
    }

    /// Uninstalls a plugin: runs its `on-uninstall` (best-effort — only when the component is still
    /// on disk), sweeps every resource it still owns (deleting the content and tombstoning the
    /// ledger), then drops its registry row, whose `owned_resource`/KV rows cascade away. The id
    /// cursor is left advanced, so a later re-install never recycles an id.
    ///
    /// Returns `false` if no plugin named `name` is installed (nothing to do). The DB-side sweep
    /// runs whether or not `component_path` is supplied, so a plugin whose `.wasm` was deleted can
    /// still be removed cleanly (just without its guest teardown).
    ///
    /// # Errors
    /// Returns an error if the guest `on-uninstall` traps, the sweep fails, or a query fails.
    pub fn uninstall(
        &self,
        pool: &PgPool,
        name: &str,
        component_path: Option<&Path>,
    ) -> Result<bool> {
        let Some(plugin_id) =
            block_on(plugin_id_by_name(pool, name)).context("look up plugin row")?
        else {
            return Ok(false);
        };
        let mut installer = block_on(InstallerState::new(pool.clone(), plugin_id))
            .context("open installer session")?;
        if let Some(path) = component_path {
            let kv = self.kv_store(pool, plugin_id);
            let settings = self.setting_store(pool, plugin_id);
            let (plugin, mut store) =
                self.instantiate(plugin_id, name, OwnedIds::new(), kv, settings, path)?;
            let resource = store.data_mut().table.push(installer)?;
            let borrow = Resource::new_borrow(resource.rep());
            plugin
                .mangos_scripting_events()
                .call_on_uninstall(&mut store, borrow)
                .context("guest on_uninstall()")?
                .map_err(|err| {
                    wasmtime::format_err!("plugin `{name}` on_uninstall reported: {err}")
                })?;
            installer = store.data_mut().table.delete(resource)?;
        }
        // An empty `declared` set makes the sweep remove every resource the plugin still owns.
        block_on(installer.sweep()).context("uninstall sweep")?;
        block_on(delete_plugin_row(pool, plugin_id)).context("delete plugin row")?;
        // Dropping the row cascades the plugin's `plugins.kv` rows away, so the cached store is now
        // a set of values with no backing rows. Evict it, or a re-install under the same id would
        // resurrect state the operator just deleted.
        self.kv_stores.lock().remove(&plugin_id);
        Ok(true)
    }

    /// The settings store for plugin `plugin_id`, hydrating it from `plugins.plugin_setting` on first
    /// use and **refreshing it on every later call**.
    ///
    /// Refreshed rather than cached-once because a load is exactly when an operator's edit should be
    /// picked up: `plugins config set` writes the row, `plugins reload` rebuilds each map's plugin set,
    /// and that reload has to see the new value. The handle itself is stable, so every map task that
    /// already holds it sees the refreshed values too — one edit reaches the whole realm.
    fn setting_store(&self, pool: &PgPool, plugin_id: i32) -> SharedSettings {
        let values = block_on(crate::settings::load(pool, plugin_id));
        let count = values.len();
        let mut stores = self.setting_stores.lock();
        match stores.entry(plugin_id) {
            std::collections::hash_map::Entry::Occupied(entry) => {
                // Refresh in place: existing copies hold this same handle.
                entry.get().lock().replace(values);
                Arc::clone(entry.get())
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                tracing::debug!(plugin_id, settings = count, "hydrated a plugin's settings");
                Arc::clone(
                    entry.insert(Arc::new(parking_lot::Mutex::new(PluginSettings::new(
                        values,
                    )))),
                )
            }
        }
    }

    /// Loads a component as a long-lived [`LoadedPlugin`] for runtime dispatch: instantiated, with
    /// `init` run so its registration map is populated. The caller (a map task) owns the result and
    /// fires events into it.
    ///
    /// `kv` is the plugin's durable store, shared with its other copies — use
    /// [`PluginHost::load_enabled`] (which resolves it from the registry) rather than calling this
    /// directly, unless you deliberately want a detached store.
    ///
    /// # Errors
    /// Returns an error if the component cannot be loaded, instantiated, or its `init` traps.
    pub fn load(
        &self,
        plugin_id: i32,
        name: &str,
        owned_ids: OwnedIds,
        kv: SharedKv,
        settings: SharedSettings,
        component_path: &Path,
    ) -> Result<LoadedPlugin> {
        let (instance, store) =
            self.instantiate(plugin_id, name, owned_ids, kv, settings, component_path)?;
        Ok(LoadedPlugin {
            plugin_id,
            name: name.to_owned(),
            instance,
            store,
        })
    }

    /// Reads a component's static [`PluginMetadata`] (its `metadata()` export) without installing
    /// it: instantiates it and calls the pure export, so the control plane can list the plugins
    /// available on disk with their version and description before anything touches the database.
    ///
    /// # Errors
    /// Returns an error if the component cannot be loaded, instantiated, or its `metadata()` traps.
    pub fn read_metadata(&self, component_path: &Path) -> Result<PluginMetadata> {
        let component = Component::from_file(&self.engine, component_path)
            .with_context(|| format!("load component {}", component_path.display()))?;
        // No registry id and no DB: `metadata()` is pure (it touches neither the installer nor map
        // state), so a throwaway context with plugin id 0 and a detached KV is enough.
        let mut store = Store::new(
            &self.engine,
            PluginCtx::new(0, "", detached_kv(0), detached_settings()),
        );
        store.set_fuel(DISPATCH_FUEL)?;
        let plugin = Plugin::instantiate(&mut store, &component, &self.linker)
            .context("instantiate plugin component")?;
        let meta = plugin
            .mangos_scripting_events()
            .call_metadata(&mut store)
            .context("guest metadata()")?;
        Ok(PluginMetadata {
            name: meta.name,
            version: meta.version,
            description: meta.description,
        })
    }

    /// Discovers every enabled plugin in the registry and loads each into a [`LoadedPlugin`], ready
    /// for dispatch. The component for plugin `<name>` is `config.dir/<name>.wasm`.
    ///
    /// Returns an empty list if the layer is [disabled](world_core::config::Plugins::enabled). A
    /// single bad plugin (unsafe name, missing file, or a load/`init` trap) is logged and skipped,
    /// never failing the others — one broken mod must not stop the server from starting.
    ///
    /// # Errors
    /// Returns an error only if the registry query itself fails.
    pub fn load_enabled(
        &self,
        pool: &PgPool,
        config: &world_core::config::Plugins,
    ) -> Result<Vec<LoadedPlugin>> {
        if !config.enabled {
            return Ok(Vec::new());
        }
        let manifests = block_on(discover_enabled(pool)).context("discover enabled plugins")?;
        let mut loaded = Vec::with_capacity(manifests.len());
        for manifest in manifests {
            match self.load_manifest(pool, config, &manifest) {
                Ok(Some(plugin)) => loaded.push(plugin),
                Ok(None) => {}
                Err(error) => tracing::warn!(
                    plugin = manifest.name,
                    %error,
                    "failed to load plugin component; skipping"
                ),
            }
        }
        Ok(loaded)
    }

    /// Resolves and loads one discovered plugin, or `Ok(None)` (with a warning) if its name does not
    /// resolve to a safe path or the component file is absent.
    fn load_manifest(
        &self,
        pool: &PgPool,
        config: &world_core::config::Plugins,
        manifest: &PluginManifest,
    ) -> Result<Option<LoadedPlugin>> {
        let Some(path) = config.component_path(&manifest.name) else {
            tracing::warn!(
                plugin = manifest.name,
                "plugin name is not a safe component filename; skipping"
            );
            return Ok(None);
        };
        if !path.exists() {
            tracing::warn!(
                plugin = manifest.name,
                path = %path.display(),
                "plugin component file not found; skipping"
            );
            return Ok(None);
        }
        let owned_ids =
            block_on(load_owned_ids(pool, manifest.plugin_id)).context("load owned ids")?;
        let kv = self.kv_store(pool, manifest.plugin_id);
        let settings = self.setting_store(pool, manifest.plugin_id);
        Ok(Some(self.load(
            manifest.plugin_id,
            &manifest.name,
            owned_ids,
            kv,
            settings,
            &path,
        )?))
    }
}

/// A throwaway durable store for a component instantiated outside the registry (a `metadata()` read,
/// or a test): reads and writes work, nothing persists.
#[must_use]
pub fn detached_kv(plugin_id: i32) -> SharedKv {
    Arc::new(parking_lot::Mutex::new(PluginKv::detached(plugin_id)))
}

/// An empty settings store for a component instantiated outside the registry (a `metadata()` read, or a
/// test): every `host::setting` reads `none`, so the plugin falls back to its own compiled-in defaults.
#[must_use]
pub fn detached_settings() -> SharedSettings {
    Arc::new(parking_lot::Mutex::new(PluginSettings::default()))
}

/// A discovered installed plugin: its registry id and manifest name, enough to locate and load its
/// component from the configured plugins directory.
struct PluginManifest {
    plugin_id: i32,
    name: String,
}

/// A plugin's installer-allocated ids, keyed `(id_kind, logical_name)` → allocated id — the cache
/// `lookup-id` reads at runtime. Mirrors [`PluginCtx::owned_ids`](crate::PluginCtx).
type OwnedIds = HashMap<(String, String), u32>;

/// Loads a plugin's live (non-tombstoned) owned ids from the ledger, so an `owned("name")`
/// registration and runtime `lookup-id` resolve to the installer-allocated id.
async fn load_owned_ids(pool: &PgPool, plugin_id: i32) -> Result<OwnedIds, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT id_kind, logical_name, allocated_id
         FROM plugins.owned_resource WHERE plugin_id = $1 AND released_at IS NULL",
        plugin_id,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            (
                (row.id_kind, row.logical_name),
                u32::try_from(row.allocated_id).unwrap_or(0),
            )
        })
        .collect())
}

/// Resolves an installed plugin's registry id by name, or `None` when it is not installed.
async fn plugin_id_by_name(pool: &PgPool, name: &str) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!("SELECT id FROM plugins.plugin WHERE name = $1", name)
        .fetch_optional(pool)
        .await
}

/// Deletes a plugin's registry row; its `owned_resource` and KV rows cascade away.
async fn delete_plugin_row(pool: &PgPool, plugin_id: i32) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM plugins.plugin WHERE id = $1", plugin_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Reads the enabled plugins from the registry, in id order.
async fn discover_enabled(pool: &PgPool) -> Result<Vec<PluginManifest>, sqlx::Error> {
    let rows = sqlx::query!("SELECT id, name FROM plugins.plugin WHERE enabled ORDER BY id")
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| PluginManifest {
            plugin_id: row.id,
            name: row.name,
        })
        .collect())
}

/// A live plugin instance owned by a single map task: its component instance plus the wasmtime
/// `Store` holding the per-plugin [`PluginCtx`]. Not `Sync` — a `Store` belongs to exactly one
/// thread/task, which is why each map task loads its own copy and never shares one.
pub struct LoadedPlugin {
    plugin_id: i32,
    name: String,
    instance: Plugin,
    store: Store<PluginCtx>,
}

impl LoadedPlugin {
    /// The plugin's registry id.
    #[must_use]
    pub fn plugin_id(&self) -> i32 {
        self.plugin_id
    }

    /// The plugin's manifest name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether this plugin registered for the player-login event.
    #[must_use]
    pub fn handles_login(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnLogin))
    }

    /// Whether this plugin registered for the player-logout event.
    #[must_use]
    pub fn handles_logout(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnLogout))
    }

    /// Whether this plugin owns the slash-command `verb` (or subscribed to every command).
    #[must_use]
    pub fn handles_command(&self, verb: &str) -> bool {
        let reg = &self.store.data().registrations;
        reg.any_command || reg.commands.iter().any(|v| v == verb)
    }

    /// Fires `on-player-login` for `player`, shuttling `map` through the call. Returns `map` (always
    /// restored, even if the guest traps) and the guest's verdict (`true` = handled). See
    /// [`Self::dispatch`] for the shuttle contract.
    pub fn fire_player_login(
        &mut self,
        map: MapState,
        player: ObjectGuid,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_player_login(store, p)
        })
    }

    /// Fires `on-logout` for `player`, shuttling `map` through the call. Fire-and-forget.
    pub fn fire_logout(&mut self, map: MapState, player: ObjectGuid) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance.mangos_scripting_events().call_on_logout(store, p)
        })
    }

    /// Whether this plugin registered for the level-change event.
    #[must_use]
    pub fn handles_level_change(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnLevelChange))
    }

    /// Fires `on-level-change` for `player` (with the prior `old_level`), shuttling `map` through.
    pub fn fire_level_change(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        old_level: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_level_change(store, p, old_level)
        })
    }

    /// Whether this plugin registered for the text-emote event.
    #[must_use]
    pub fn handles_text_emote(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnTextEmote))
    }

    /// Fires `on-text-emote` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_text_emote(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        text_emote: u32,
        emote: u32,
        target: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_text_emote(store, p, text_emote, emote, target)
        })
    }

    /// Whether this plugin registered for the update-zone event.
    #[must_use]
    pub fn handles_update_zone(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnUpdateZone))
    }

    /// Fires `on-update-zone` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_update_zone(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        new_zone: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_update_zone(store, p, new_zone)
        })
    }

    /// Whether this plugin registered for the kill-creature event.
    #[must_use]
    pub fn handles_kill_creature(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnKillCreature))
    }

    /// Fires `on-kill-creature` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_kill_creature(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        creature_entry: u32,
        creature_guid: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance.mangos_scripting_events().call_on_kill_creature(
                store,
                p,
                creature_entry,
                creature_guid,
            )
        })
    }

    /// Whether this plugin registered for the kill-player event.
    #[must_use]
    pub fn handles_kill_player(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnKillPlayer))
    }

    /// Fires `on-kill-player` for `player` (the killer), shuttling `map` through. Fire-and-forget.
    pub fn fire_kill_player(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        killed_guid: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_kill_player(store, p, killed_guid)
        })
    }

    /// Whether this plugin registered for the enter-combat event.
    #[must_use]
    pub fn handles_enter_combat(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnEnterCombat))
    }

    /// Fires `on-enter-combat` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_enter_combat(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        enemy_guid: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_enter_combat(store, p, enemy_guid)
        })
    }

    /// Whether this plugin registered for the leave-combat event.
    #[must_use]
    pub fn handles_leave_combat(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnLeaveCombat))
    }

    /// Fires `on-leave-combat` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_leave_combat(
        &mut self,
        map: MapState,
        player: ObjectGuid,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_leave_combat(store, p)
        })
    }

    /// Whether this plugin registered for the resurrect event.
    #[must_use]
    pub fn handles_resurrect(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnResurrect))
    }

    /// Fires `on-resurrect` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_resurrect(&mut self, map: MapState, player: ObjectGuid) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_resurrect(store, p)
        })
    }

    /// Whether this plugin registered for the map-player-enter event.
    #[must_use]
    pub fn handles_map_player_enter(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnMapPlayerEnter))
    }

    /// Fires `on-map-player-enter` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_map_player_enter(
        &mut self,
        map: MapState,
        player: ObjectGuid,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_map_player_enter(store, p)
        })
    }

    /// Whether this plugin registered for the map-player-leave event.
    #[must_use]
    pub fn handles_map_player_leave(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnMapPlayerLeave))
    }

    /// Fires `on-map-player-leave` for `player`, shuttling `map` through. The player has already
    /// left the map, so the handle is guid-only (live accessors return `stale`). Fire-and-forget.
    pub fn fire_map_player_leave(
        &mut self,
        map: MapState,
        player: ObjectGuid,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_map_player_leave(store, p)
        })
    }

    /// Whether this plugin registered for the repop event.
    #[must_use]
    pub fn handles_repop(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnRepop))
    }

    /// Fires `on-repop` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_repop(&mut self, map: MapState, player: ObjectGuid) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance.mangos_scripting_events().call_on_repop(store, p)
        })
    }

    /// Whether this plugin registered for the save event.
    #[must_use]
    pub fn handles_save(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnSave))
    }

    /// Fires `on-save` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_save(&mut self, map: MapState, player: ObjectGuid) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance.mangos_scripting_events().call_on_save(store, p)
        })
    }

    /// Whether this plugin registered for the loot-item event.
    #[must_use]
    pub fn handles_loot_item(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnLootItem))
    }

    /// Fires `on-loot-item` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_loot_item(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        item: u32,
        count: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_loot_item(store, p, item, count)
        })
    }

    /// Whether this plugin registered for the loot-money event.
    #[must_use]
    pub fn handles_loot_money(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnLootMoney))
    }

    /// Fires `on-loot-money` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_loot_money(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        amount: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_loot_money(store, p, amount)
        })
    }

    /// Whether this plugin registered for the equip event.
    #[must_use]
    pub fn handles_equip(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnEquip))
    }

    /// Fires `on-equip` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_equip(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        item: u32,
        bag: u32,
        slot: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_equip(store, p, item, bag, slot)
        })
    }

    /// Whether this plugin registered for the quest-abandon event.
    #[must_use]
    pub fn handles_quest_abandon(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnQuestAbandon))
    }

    /// Fires `on-quest-abandon` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_quest_abandon(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        quest: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_quest_abandon(store, p, quest)
        })
    }

    /// Whether this plugin registered for the quest-status-changed event.
    #[must_use]
    pub fn handles_quest_status_changed(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnQuestStatusChanged))
    }

    /// Fires `on-quest-status-changed` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_quest_status_changed(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        quest: u32,
        change: crate::bindings::mangos::scripting::game_types::QuestStatusChange,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_quest_status_changed(store, p, quest, change)
        })
    }

    /// Whether this plugin registered for the duel-request event.
    #[must_use]
    pub fn handles_duel_request(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnDuelRequest))
    }

    /// Fires `on-duel-request` for `player` (the target), shuttling `map` through. Fire-and-forget.
    pub fn fire_duel_request(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        challenger: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_duel_request(store, p, challenger)
        })
    }

    /// Whether this plugin registered for the duel-start event.
    #[must_use]
    pub fn handles_duel_start(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnDuelStart))
    }

    /// Fires `on-duel-start` for `player` (the initiator), shuttling `map` through.
    pub fn fire_duel_start(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        opponent: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_duel_start(store, p, opponent)
        })
    }

    /// Whether this plugin registered for the duel-end event.
    #[must_use]
    pub fn handles_duel_end(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnDuelEnd))
    }

    /// Fires `on-duel-end` for `player` (the winner), shuttling `map` through. Fire-and-forget.
    pub fn fire_duel_end(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        opponent: u64,
        kind: crate::bindings::mangos::scripting::game_types::DuelEndType,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_duel_end(store, p, opponent, kind)
        })
    }

    /// Whether this plugin registered for the discover-area event.
    #[must_use]
    pub fn handles_discover_area(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnDiscoverArea))
    }

    /// Fires `on-discover-area` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_discover_area(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        area: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_discover_area(store, p, area)
        })
    }

    /// Whether this plugin registered for the whisper event.
    #[must_use]
    pub fn handles_whisper(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnWhisper))
    }

    /// Fires `on-whisper` for `player` (the sender), shuttling `map` through. Returns the guest's
    /// verdict (`false` = suppress delivery).
    pub fn fire_whisper(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        receiver: &str,
        message: &str,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_whisper(store, p, receiver, message)
        })
    }

    /// Whether this plugin registered for the group-chat event.
    #[must_use]
    pub fn handles_group_chat(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnGroupChat))
    }

    /// Fires `on-group-chat` for `player` (the sender). Returns the guest's verdict (`false` =
    /// suppress delivery).
    pub fn fire_group_chat(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        raid: bool,
        message: &str,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_group_chat(store, p, raid, message)
        })
    }

    /// Whether this plugin registered for the guild-chat event.
    #[must_use]
    pub fn handles_guild_chat(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnGuildChat))
    }

    /// Fires `on-guild-chat` for `player` (the sender). Returns the guest's verdict (`false` =
    /// suppress delivery).
    pub fn fire_guild_chat(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        officer: bool,
        message: &str,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_guild_chat(store, p, officer, message)
        })
    }

    /// Whether this plugin registered for the channel-chat event.
    #[must_use]
    pub fn handles_channel_chat(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnChannelChat))
    }

    /// Fires `on-channel-chat` for `player` (the sender). Returns the guest's verdict (`false` =
    /// suppress delivery).
    pub fn fire_channel_chat(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        channel: &str,
        message: &str,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_channel_chat(store, p, channel, message)
        })
    }

    /// Whether this plugin registered for the first-login event.
    #[must_use]
    pub fn handles_first_login(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnFirstLogin))
    }

    /// Fires `on-first-login` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_first_login(
        &mut self,
        map: MapState,
        player: ObjectGuid,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_first_login(store, p)
        })
    }

    /// Whether this plugin registered for the can-use-item event.
    #[must_use]
    pub fn handles_can_use_item(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnCanUseItem))
    }

    /// Fires `on-can-use-item` for `player`. Returns the guest's verdict (`false` = block the use).
    pub fn fire_can_use_item(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        item: u32,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_can_use_item(store, p, item)
        })
    }

    /// Whether this plugin registered for the reputation-change event.
    #[must_use]
    pub fn handles_reputation_change(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnReputationChange))
    }

    /// Fires `on-reputation-change` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_reputation_change(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        faction: u32,
        standing: i32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_reputation_change(store, p, faction, standing)
        })
    }

    /// Whether this plugin registered for the skill-change event.
    #[must_use]
    pub fn handles_skill_change(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnSkillChange))
    }

    /// Fires `on-skill-change` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_skill_change(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        skill: u32,
        value: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_skill_change(store, p, skill, value)
        })
    }

    /// Whether this plugin registered for the talents-change event.
    #[must_use]
    pub fn handles_talents_change(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnTalentsChange))
    }

    /// Fires `on-talents-change` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_talents_change(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        spell: u32,
        rank: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_talents_change(store, p, spell, rank)
        })
    }

    /// Whether this plugin registered for the talents-reset event.
    #[must_use]
    pub fn handles_talents_reset(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnTalentsReset))
    }

    /// Fires `on-talents-reset` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_talents_reset(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        cost: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_talents_reset(store, p, cost)
        })
    }

    /// Whether this plugin registered for the money-change event.
    #[must_use]
    pub fn handles_money_change(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnMoneyChange))
    }

    /// Fires `on-money-change` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_money_change(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        amount: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_money_change(store, p, amount)
        })
    }

    /// Whether this plugin registered for the chat event.
    #[must_use]
    pub fn handles_chat(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnChat))
    }

    /// Fires `on-chat` for `player`. Returns the guest's verdict (`false` = suppress the fan-out).
    pub fn fire_chat(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        kind: crate::bindings::mangos::scripting::game_types::ChatKind,
        message: &str,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_chat(store, p, kind, message)
        })
    }

    /// Whether this plugin registered for the send-mail event.
    #[must_use]
    pub fn handles_send_mail(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnSendMail))
    }

    /// Fires `on-send-mail` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_send_mail(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        receiver: &str,
        money: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_send_mail(store, p, receiver, money)
        })
    }

    /// Whether this plugin registered for the trade-init event.
    #[must_use]
    pub fn handles_trade_init(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnTradeInit))
    }

    /// Fires `on-trade-init` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_trade_init(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        partner: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_trade_init(store, p, partner)
        })
    }

    /// Whether this plugin registered for the trade-accept event.
    #[must_use]
    pub fn handles_trade_accept(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnTradeAccept))
    }

    /// Fires `on-trade-accept` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_trade_accept(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        partner: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_trade_accept(store, p, partner)
        })
    }

    /// Whether this plugin registered for the death of creature `entry`.
    #[must_use]
    pub fn handles_creature_death(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnDeath)
            })
    }

    /// Fires `on-creature-death` (the creature `guid` died, `killer` landed the blow), shuttling
    /// `map` through. Fire-and-forget.
    pub fn fire_creature_death(
        &mut self,
        map: MapState,
        guid: u64,
        killer: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_death(store, guid, killer)
        })
    }

    /// Whether this plugin registered for creature `entry` entering combat.
    #[must_use]
    pub fn handles_creature_enter_combat(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnEnterCombat)
            })
    }

    /// Fires `on-creature-enter-combat` (the creature `guid` engaged `target`), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_creature_enter_combat(
        &mut self,
        map: MapState,
        guid: u64,
        target: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_enter_combat(store, guid, target)
        })
    }

    /// Whether this plugin registered for creature `entry` leaving combat.
    #[must_use]
    pub fn handles_creature_leave_combat(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnLeaveCombat)
            })
    }

    /// Fires `on-creature-leave-combat` (the creature `guid` left combat), shuttling `map` through.
    /// Fire-and-forget.
    pub fn fire_creature_leave_combat(
        &mut self,
        map: MapState,
        guid: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_leave_combat(store, guid)
        })
    }

    /// Whether this plugin registered for creature `entry` spawning.
    #[must_use]
    pub fn handles_creature_spawn(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnSpawn)
            })
    }

    /// Fires `on-creature-spawn` (the creature `guid` was placed on the map), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_creature_spawn(&mut self, map: MapState, guid: u64) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_spawn(store, guid)
        })
    }

    /// Whether this plugin registered for creature `entry`'s AI reset.
    #[must_use]
    pub fn handles_creature_reset(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnReset)
            })
    }

    /// Fires `on-creature-reset` (the creature `guid` reset its AI on spawn or evade), shuttling
    /// `map` through. Fire-and-forget.
    pub fn fire_creature_reset(&mut self, map: MapState, guid: u64) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_reset(store, guid)
        })
    }

    /// Whether this plugin registered for creature `entry` reaching home after an evade.
    #[must_use]
    pub fn handles_creature_reach_home(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnReachHome)
            })
    }

    /// Fires `on-creature-reach-home` (the creature `guid` reached its home position after
    /// evading), shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_reach_home(&mut self, map: MapState, guid: u64) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_reach_home(store, guid)
        })
    }

    /// Whether this plugin registered for creature `entry` (the summoner) just-summoning.
    #[must_use]
    pub fn handles_creature_just_summoned(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnJustSummoned)
            })
    }

    /// Fires `on-creature-just-summoned` (the summoner summoned `summon` of `summon_entry`),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_just_summoned(
        &mut self,
        map: MapState,
        summon: u64,
        summon_entry: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_just_summoned(store, summon, summon_entry)
        })
    }

    /// Whether this plugin registered for creature `entry` (the summoner) having a summon despawn.
    #[must_use]
    pub fn handles_creature_summoned_despawn(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnSummonedDespawn)
            })
    }

    /// Fires `on-creature-summoned-despawn` (the summoner's summon `summon` of `summon_entry`
    /// despawned), shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_summoned_despawn(
        &mut self,
        map: MapState,
        summon: u64,
        summon_entry: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_summoned_despawn(store, summon, summon_entry)
        })
    }

    /// Whether this plugin registered for creature `entry` (the summoner) having a summon die.
    #[must_use]
    pub fn handles_creature_summoned_died(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnSummonedDied)
            })
    }

    /// Fires `on-creature-summoned-died` (the summoner's summon `summon` of `summon_entry` died),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_summoned_died(
        &mut self,
        map: MapState,
        summon: u64,
        summon_entry: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_summoned_died(store, summon, summon_entry)
        })
    }

    /// Whether this plugin registered for creature `entry` reaching a waypoint.
    #[must_use]
    pub fn handles_creature_reach_wp(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnReachWp)
            })
    }

    /// Fires `on-creature-reach-wp` (the creature `guid` reached waypoint `point`), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_creature_reach_wp(
        &mut self,
        map: MapState,
        guid: u64,
        point: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_reach_wp(store, guid, point)
        })
    }

    /// Whether this plugin registered for creature `entry` receiving a text-emote.
    #[must_use]
    pub fn handles_creature_receive_emote(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnReceiveEmote)
            })
    }

    /// Fires `on-creature-receive-emote` (the creature `guid` received text-emote `text_emote` from
    /// `player`), shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_receive_emote(
        &mut self,
        map: MapState,
        guid: u64,
        player: u64,
        text_emote: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_receive_emote(store, guid, player, text_emote)
        })
    }

    /// Whether this plugin registered for creature `entry` (a questgiver) having a quest accepted.
    #[must_use]
    pub fn handles_creature_quest_accept(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnQuestAccept)
            })
    }

    /// Fires `on-creature-quest-accept` (the questgiver `guid` had `quest` accepted by `player`),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_quest_accept(
        &mut self,
        map: MapState,
        guid: u64,
        player: u64,
        quest: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_quest_accept(store, guid, player, quest)
        })
    }

    /// Whether this plugin registered for creature `entry` (a questgiver) having a quest rewarded.
    #[must_use]
    pub fn handles_creature_quest_reward(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnQuestReward)
            })
    }

    /// Fires `on-creature-quest-reward` (the questgiver `guid` had `quest` turned in by `player`),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_quest_reward(
        &mut self,
        map: MapState,
        guid: u64,
        player: u64,
        quest: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_quest_reward(store, guid, player, quest)
        })
    }

    /// Whether this plugin registered for creature `entry` taking damage.
    #[must_use]
    pub fn handles_creature_damage_taken(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnDamageTaken)
            })
    }

    /// Fires `on-creature-damage-taken` (the creature `guid` took `damage` from `attacker`),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_damage_taken(
        &mut self,
        map: MapState,
        guid: u64,
        attacker: u64,
        damage: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_damage_taken(store, guid, attacker, damage)
        })
    }

    /// Whether this plugin registered for creature `entry`'s corpse being removed.
    #[must_use]
    pub fn handles_creature_corpse_removed(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnCorpseRemoved)
            })
    }

    /// Fires `on-creature-corpse-removed` (the creature `guid`'s corpse left the map), shuttling
    /// `map` through. Fire-and-forget.
    pub fn fire_creature_corpse_removed(
        &mut self,
        map: MapState,
        guid: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_corpse_removed(store, guid)
        })
    }

    /// Whether this plugin registered for creature `entry` (the caster) landing a spell on a target.
    #[must_use]
    pub fn handles_creature_spell_hit_target(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnSpellHitTarget)
            })
    }

    /// Fires `on-creature-spell-hit-target` (the caster `guid` landed `spell` on `target`),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_spell_hit_target(
        &mut self,
        map: MapState,
        guid: u64,
        target: u64,
        spell: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_spell_hit_target(store, guid, target, spell)
        })
    }

    /// Whether this plugin registered for creature `entry` (the victim) being hit by a spell.
    #[must_use]
    pub fn handles_creature_hit_by_spell(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnHitBySpell)
            })
    }

    /// Fires `on-creature-hit-by-spell` (the creature `guid` was hit by `caster`'s `spell`),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_hit_by_spell(
        &mut self,
        map: MapState,
        guid: u64,
        caster: u64,
        spell: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_hit_by_spell(store, guid, caster, spell)
        })
    }

    /// Whether this plugin registered for creature `entry` receiving a dummy/script effect.
    #[must_use]
    pub fn handles_creature_dummy_effect(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnDummyEffect)
            })
    }

    /// Fires `on-creature-dummy-effect` (a dummy/script effect of `spell` slot `effect_index` from
    /// `caster` landed on creature `guid`), shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_dummy_effect(
        &mut self,
        map: MapState,
        guid: u64,
        caster: u64,
        spell: u32,
        effect_index: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_dummy_effect(store, guid, caster, spell, effect_index)
        })
    }

    /// Whether this plugin registered for creature `entry`'s per-tick AI update.
    #[must_use]
    pub fn handles_creature_ai_update(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnAiUpdate)
            })
    }

    /// Fires `on-creature-ai-update` (a per-tick update for creature `guid`, `diff` ms elapsed),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_ai_update(
        &mut self,
        map: MapState,
        guid: u64,
        diff: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_ai_update(store, guid, diff)
        })
    }

    /// The creature entries this plugin registered any keyed creature event for (used to build the
    /// gate that spares the hot per-tick pushes for creatures no plugin cares about).
    pub fn creature_event_entries(&self) -> impl Iterator<Item = u32> + '_ {
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .map(|&(entry, _)| entry)
    }

    /// Whether this plugin registered for creature `entry` being summoned.
    #[must_use]
    pub fn handles_creature_summoned(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnSummoned)
            })
    }

    /// Fires `on-creature-summoned` (the creature `guid` was summoned by `summoner`), shuttling
    /// `map` through. Fire-and-forget.
    pub fn fire_creature_summoned(
        &mut self,
        map: MapState,
        guid: u64,
        summoner: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_summoned(store, guid, summoner)
        })
    }

    /// Whether this plugin registered for creature `entry`'s dialog-status query.
    #[must_use]
    pub fn handles_creature_dialog_status(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnDialogStatus)
            })
    }

    /// Fires `on-creature-dialog-status` (the player `player` queried creature `guid`'s questgiver
    /// status `status`), shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_dialog_status(
        &mut self,
        map: MapState,
        guid: u64,
        player: u64,
        status: u8,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_dialog_status(store, guid, player, status)
        })
    }

    /// Whether this plugin registered for creature `entry`'s removal from the world.
    #[must_use]
    pub fn handles_creature_remove(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnRemove)
            })
    }

    /// Fires `on-creature-remove` (the creature `guid` left the world while alive), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_creature_remove(&mut self, map: MapState, guid: u64) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_remove(store, guid)
        })
    }

    /// Whether this plugin registered for creature `entry`'s target dying.
    #[must_use]
    pub fn handles_creature_target_died(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::CreatureEventKind;
        self.store
            .data()
            .registrations
            .creature_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, CreatureEventKind::OnTargetDied)
            })
    }

    /// Fires `on-creature-target-died` (the creature `guid`'s combat target `victim` died),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_creature_target_died(
        &mut self,
        map: MapState,
        guid: u64,
        victim: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_creature_target_died(store, guid, victim)
        })
    }

    /// Whether this plugin registered for the use of gameobject `entry`.
    #[must_use]
    pub fn handles_gameobject_use(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::GameObjectEventKind;
        self.store
            .data()
            .registrations
            .gameobject_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, GameObjectEventKind::OnUse)
            })
    }

    /// Fires `on-gameobject-use` (player `user` used gameobject `guid`), shuttling `map` through.
    /// Fire-and-forget.
    pub fn fire_gameobject_use(
        &mut self,
        map: MapState,
        guid: u64,
        user: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_gameobject_use(store, guid, user)
        })
    }

    /// Whether this plugin registered for gameobject `entry` spawning.
    #[must_use]
    pub fn handles_gameobject_spawn(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::GameObjectEventKind;
        self.store
            .data()
            .registrations
            .gameobject_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, GameObjectEventKind::OnSpawn)
            })
    }

    /// Fires `on-gameobject-spawn` (gameobject `guid` was placed on the map), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_gameobject_spawn(&mut self, map: MapState, guid: u64) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_gameobject_spawn(store, guid)
        })
    }

    /// Whether this plugin registered for gameobject `entry` (a questgiver) having a quest accepted.
    #[must_use]
    pub fn handles_gameobject_quest_accept(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::GameObjectEventKind;
        self.store
            .data()
            .registrations
            .gameobject_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, GameObjectEventKind::OnQuestAccept)
            })
    }

    /// Fires `on-gameobject-quest-accept` (the questgiver `guid` had `quest` accepted by `player`),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_gameobject_quest_accept(
        &mut self,
        map: MapState,
        guid: u64,
        player: u64,
        quest: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_gameobject_quest_accept(store, guid, player, quest)
        })
    }

    /// Whether this plugin registered for gameobject `entry`'s dialog-status query.
    #[must_use]
    pub fn handles_gameobject_dialog_status(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::GameObjectEventKind;
        self.store
            .data()
            .registrations
            .gameobject_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, GameObjectEventKind::OnDialogStatus)
            })
    }

    /// Fires `on-gameobject-dialog-status` (the player `player` queried gameobject `guid`'s
    /// questgiver status `status`), shuttling `map` through. Fire-and-forget.
    pub fn fire_gameobject_dialog_status(
        &mut self,
        map: MapState,
        guid: u64,
        player: u64,
        status: u8,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_gameobject_dialog_status(store, guid, player, status)
        })
    }

    /// Whether this plugin registered for the use of item `entry`.
    #[must_use]
    pub fn handles_item_use(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::ItemEventKind;
        self.store
            .data()
            .registrations
            .item_events
            .iter()
            .any(|&(reg_entry, kind)| reg_entry == entry && matches!(kind, ItemEventKind::OnUse))
    }

    /// Fires `on-item-use` (player `user` used item `item`), shuttling `map` through.
    /// Fire-and-forget.
    pub fn fire_item_use(&mut self, map: MapState, item: u64, user: u64) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_item_use(store, item, user)
        })
    }

    /// Whether this plugin registered for spell `spell`'s cast event.
    #[must_use]
    pub fn handles_cast_spell(&self, spell: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::SpellEventKind;
        self.store
            .data()
            .registrations
            .spell_events
            .iter()
            .any(|&(reg_spell, kind)| reg_spell == spell && matches!(kind, SpellEventKind::OnCast))
    }

    /// Fires `on-cast-spell` (the registered spell `spell` was cast by `caster`), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_cast_spell(
        &mut self,
        map: MapState,
        caster: u64,
        spell: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_cast_spell(store, caster, spell)
        })
    }

    /// Whether this plugin registered for spell `spell`'s hit event.
    #[must_use]
    pub fn handles_hit_spell(&self, spell: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::SpellEventKind;
        self.store
            .data()
            .registrations
            .spell_events
            .iter()
            .any(|&(reg_spell, kind)| reg_spell == spell && matches!(kind, SpellEventKind::OnHit))
    }

    /// Fires `on-hit-spell` (the registered spell `spell` landed on `target`), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_hit_spell(
        &mut self,
        map: MapState,
        caster: u64,
        target: u64,
        spell: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_hit_spell(store, caster, target, spell)
        })
    }

    /// Whether this plugin registered for spell `spell`'s aura-application event.
    #[must_use]
    pub fn handles_aura_application_spell(&self, spell: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::SpellEventKind;
        self.store
            .data()
            .registrations
            .spell_events
            .iter()
            .any(|&(reg_spell, kind)| {
                reg_spell == spell && matches!(kind, SpellEventKind::OnAuraApplication)
            })
    }

    /// Fires `on-aura-application-spell` (a registered spell's aura applied to `target`), shuttling
    /// `map` through. Fire-and-forget.
    pub fn fire_aura_application_spell(
        &mut self,
        map: MapState,
        caster: u64,
        target: u64,
        spell: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_aura_application_spell(store, caster, target, spell)
        })
    }

    /// Whether this plugin registered for spell `spell`'s periodic-tick event.
    #[must_use]
    pub fn handles_periodic_tick_spell(&self, spell: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::SpellEventKind;
        self.store
            .data()
            .registrations
            .spell_events
            .iter()
            .any(|&(reg_spell, kind)| {
                reg_spell == spell && matches!(kind, SpellEventKind::OnPeriodicTick)
            })
    }

    /// Fires `on-periodic-tick-spell` (a registered spell's periodic aura ticked on `holder`),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_periodic_tick_spell(
        &mut self,
        map: MapState,
        holder: u64,
        caster: u64,
        spell: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_periodic_tick_spell(store, holder, caster, spell)
        })
    }

    /// Whether this plugin registered for spell `spell`'s proc event.
    #[must_use]
    pub fn handles_proc_spell(&self, spell: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::SpellEventKind;
        self.store
            .data()
            .registrations
            .spell_events
            .iter()
            .any(|&(reg_spell, kind)| reg_spell == spell && matches!(kind, SpellEventKind::OnProc))
    }

    /// Fires `on-proc-spell` (a registered spell's proc aura fired on `proccer`), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_proc_spell(
        &mut self,
        map: MapState,
        proccer: u64,
        target: u64,
        spell: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_proc_spell(store, proccer, target, spell)
        })
    }

    /// Whether this plugin registered for spell `spell`'s per-effect application event.
    #[must_use]
    pub fn handles_effect_hit_target_spell(&self, spell: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::SpellEventKind;
        self.store
            .data()
            .registrations
            .spell_events
            .iter()
            .any(|&(reg_spell, kind)| {
                reg_spell == spell && matches!(kind, SpellEventKind::OnEffectHitTarget)
            })
    }

    /// Fires `on-effect-hit-target-spell` (a registered spell applied one effect to `target`),
    /// shuttling `map` through. Fire-and-forget.
    pub fn fire_effect_hit_target_spell(
        &mut self,
        map: MapState,
        caster: u64,
        target: u64,
        spell: u32,
        effect_index: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_effect_hit_target_spell(store, caster, target, spell, effect_index)
        })
    }

    /// Whether this plugin registered for item `entry`'s duration expiry.
    #[must_use]
    pub fn handles_item_expire(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::ItemEventKind;
        self.store
            .data()
            .registrations
            .item_events
            .iter()
            .any(|&(reg_entry, kind)| reg_entry == entry && matches!(kind, ItemEventKind::OnExpire))
    }

    /// Fires `on-item-expire` (item `item` of a registered entry expired), shuttling `map` through.
    /// Fire-and-forget.
    pub fn fire_item_expire(
        &mut self,
        map: MapState,
        item: u64,
        owner: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_item_expire(store, item, owner)
        })
    }

    /// Whether this plugin registered for item `entry`'s removal.
    #[must_use]
    pub fn handles_item_remove(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::ItemEventKind;
        self.store
            .data()
            .registrations
            .item_events
            .iter()
            .any(|&(reg_entry, kind)| reg_entry == entry && matches!(kind, ItemEventKind::OnRemove))
    }

    /// Fires `on-item-remove` (item `item` of a registered entry was destroyed), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_item_remove(
        &mut self,
        map: MapState,
        item: u64,
        owner: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_item_remove(store, item, owner)
        })
    }

    /// Whether this plugin registered for item `entry`'s equip event.
    #[must_use]
    pub fn handles_item_equip(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::ItemEventKind;
        self.store
            .data()
            .registrations
            .item_events
            .iter()
            .any(|&(reg_entry, kind)| reg_entry == entry && matches!(kind, ItemEventKind::OnEquip))
    }

    /// Fires `on-item-equip` (item `item` of a registered entry was equipped), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_item_equip(
        &mut self,
        map: MapState,
        item: u64,
        player: u64,
        slot: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_item_equip(store, item, player, slot)
        })
    }

    /// Whether this plugin registered for item `entry`'s unequip event.
    #[must_use]
    pub fn handles_item_unequip(&self, entry: u32) -> bool {
        use crate::bindings::mangos::scripting::game_types::ItemEventKind;
        self.store
            .data()
            .registrations
            .item_events
            .iter()
            .any(|&(reg_entry, kind)| {
                reg_entry == entry && matches!(kind, ItemEventKind::OnUnequip)
            })
    }

    /// Fires `on-item-unequip` (item `item` of a registered entry was unequipped), shuttling `map`
    /// through. Fire-and-forget.
    pub fn fire_item_unequip(
        &mut self,
        map: MapState,
        item: u64,
        player: u64,
        slot: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_item_unequip(store, item, player, slot)
        })
    }

    /// Whether this plugin registered for the spell-cast event.
    #[must_use]
    pub fn handles_spell_cast(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnSpellCast))
    }

    /// Fires `on-spell-cast` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_spell_cast(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        spell: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_spell_cast(store, p, spell)
        })
    }

    /// Whether this plugin registered for the give-xp event.
    #[must_use]
    pub fn handles_give_xp(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnGiveXp))
    }

    /// Fires `on-give-xp` for `player`, shuttling `map` through. Returns the guest's amount.
    pub fn fire_give_xp(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        amount: u32,
        source: XpSource,
    ) -> (MapState, Result<u32>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_give_xp(store, p, amount, source)
        })
    }

    /// Whether this plugin registered for the modify-money event.
    #[must_use]
    pub fn handles_modify_money(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnModifyMoney))
    }

    /// Fires `on-modify-money` for `player`, shuttling `map` through. Returns the guest's amount.
    pub fn fire_modify_money(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        amount: u32,
        source: MoneySource,
    ) -> (MapState, Result<u32>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_modify_money(store, p, amount, source)
        })
    }

    /// Whether this plugin registered for the modify-skill-gain event.
    #[must_use]
    pub fn handles_modify_skill_gain(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnModifySkillGain))
    }

    /// Fires `on-modify-skill-gain` for `player`, shuttling `map` through. Returns the guest's gain.
    pub fn fire_modify_skill_gain(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        skill: u32,
        gain: u32,
        source: SkillSource,
    ) -> (MapState, Result<u32>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_modify_skill_gain(store, p, skill, gain, source)
        })
    }

    /// Whether this plugin registered for the modify-reputation event.
    #[must_use]
    pub fn handles_modify_reputation(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnModifyReputation))
    }

    /// Fires `on-modify-reputation` for `player`, shuttling `map` through. Returns the guest's delta.
    pub fn fire_modify_reputation(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        faction: u32,
        delta: i32,
        source: ReputationSource,
    ) -> (MapState, Result<i32>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_modify_reputation(store, p, faction, delta, source)
        })
    }

    /// Whether this plugin registered for the modify-honor event.
    #[must_use]
    pub fn handles_modify_honor(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnModifyHonor))
    }

    /// Fires `on-modify-honor` for `player`, shuttling `map` through. Returns the guest's amount.
    pub fn fire_modify_honor(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        honor: f32,
        source: HonorSource,
    ) -> (MapState, Result<f32>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_modify_honor(store, p, honor, source)
        })
    }

    /// Whether this plugin registered for the death event.
    #[must_use]
    pub fn handles_death(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnDeath))
    }

    /// Fires `on-death` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_death(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        killer: u64,
        killer_name: &str,
        cause: DeathCause,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_death(store, p, killer, killer_name, cause)
        })
    }

    /// Whether this plugin registered for the can-trade gate.
    #[must_use]
    pub fn handles_can_trade(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnCanTrade))
    }

    /// Fires `on-can-trade` for `player`, shuttling `map` through. Returns the guest verdict.
    pub fn fire_can_trade(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        partner: u64,
        stage: TradeStage,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_can_trade(store, p, partner, stage)
        })
    }

    /// Whether this plugin registered for the can-send-mail gate.
    #[must_use]
    pub fn handles_can_send_mail(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnCanSendMail))
    }

    /// Fires `on-can-send-mail` for `player`, shuttling `map` through. Returns the guest verdict.
    pub fn fire_can_send_mail(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        receiver: &str,
        receiver_guid: u64,
        money: u32,
        item: u32,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance.mangos_scripting_events().call_on_can_send_mail(
                store,
                p,
                receiver,
                receiver_guid,
                money,
                item,
            )
        })
    }

    /// Whether this plugin registered for the can-take-mail-item gate.
    #[must_use]
    pub fn handles_can_take_mail_item(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnCanTakeMailItem))
    }

    /// Fires `on-can-take-mail-item` for `player`, shuttling `map` through. Returns the verdict.
    pub fn fire_can_take_mail_item(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        sender_guid: u64,
        item: u32,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_can_take_mail_item(store, p, sender_guid, item)
        })
    }

    /// Whether this plugin registered for the can-auction gate.
    #[must_use]
    pub fn handles_can_auction(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnCanAuction))
    }

    /// Fires `on-can-auction` for `player`, shuttling `map` through. Returns the guest verdict.
    pub fn fire_can_auction(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        action: AuctionAction,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_can_auction(store, p, action)
        })
    }

    /// Whether this plugin registered for the can-resurrect gate.
    #[must_use]
    pub fn handles_can_resurrect(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnCanResurrect))
    }

    /// Fires `on-can-resurrect` for `player`, shuttling `map` through. Returns the guest verdict.
    pub fn fire_can_resurrect(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        method: ResurrectMethod,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_can_resurrect(store, p, method)
        })
    }

    /// Whether this plugin registered for inbound addon frames.
    #[must_use]
    pub fn handles_addon_message(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnAddonMessage))
    }

    /// Fires `on-addon-message` for `player`, shuttling `map` through. Returns the guest verdict:
    /// `false` means the plugin consumed the frame.
    pub fn fire_addon_message(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        prefix: &str,
        body: &str,
        channel: AddonChannel,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_addon_message(store, p, prefix, body, channel)
        })
    }

    /// Whether this plugin registered for the environmental-death event.
    #[must_use]
    pub fn handles_environmental_death(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnEnvironmentalDeath))
    }

    /// Fires `on-environmental-death` for `player`, shuttling `map` through. Fire-and-forget.
    pub fn fire_environmental_death(
        &mut self,
        map: MapState,
        player: ObjectGuid,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_environmental_death(store, p)
        })
    }

    /// Whether this plugin registered for the per-tick world-update server event.
    #[must_use]
    pub fn handles_world_update(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnWorldUpdate))
    }

    /// Fires `on-world-update` (the map ticked, `diff` ms elapsed), shuttling `map` through. No
    /// subject entity. Fire-and-forget.
    pub fn fire_world_update(&mut self, map: MapState, diff: u32) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_world_update(store, diff)
        })
    }

    /// Whether this plugin registered for the battleground-start event.
    #[must_use]
    pub fn handles_bg_start(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnBgStart))
    }

    /// Fires `on-bg-start` (a battleground match went live), shuttling `map` through.
    /// Fire-and-forget.
    pub fn fire_bg_start(
        &mut self,
        map: MapState,
        bg_map: u32,
        instance: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance_handle, store| {
            instance_handle
                .mangos_scripting_events()
                .call_on_bg_start(store, bg_map, instance)
        })
    }

    /// Whether this plugin registered for the battleground-end event.
    #[must_use]
    pub fn handles_bg_end(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnBgEnd))
    }

    /// Fires `on-bg-end` (a battleground match ended), shuttling `map` through. Fire-and-forget.
    pub fn fire_bg_end(
        &mut self,
        map: MapState,
        bg_map: u32,
        instance: u32,
        winner: u8,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance_handle, store| {
            instance_handle
                .mangos_scripting_events()
                .call_on_bg_end(store, bg_map, instance, winner)
        })
    }

    /// Whether this plugin registered for the weather-change event.
    #[must_use]
    pub fn handles_weather_change(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnWeatherChange))
    }

    /// Fires `on-weather-change` (zone weather changed), shuttling `map` through. Fire-and-forget.
    pub fn fire_weather_change(
        &mut self,
        map: MapState,
        zone: u32,
        weather_type: u32,
        grade: f32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance.mangos_scripting_events().call_on_weather_change(
                store,
                zone,
                weather_type,
                grade,
            )
        })
    }

    /// Whether this plugin registered for the game-event-start event.
    #[must_use]
    pub fn handles_game_event_start(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnGameEventStart))
    }

    /// Fires `on-game-event-start`, shuttling `map` through. Fire-and-forget.
    pub fn fire_game_event_start(&mut self, map: MapState, event: u32) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_game_event_start(store, event)
        })
    }

    /// Whether this plugin registered for the game-event-stop event.
    #[must_use]
    pub fn handles_game_event_stop(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnGameEventStop))
    }

    /// Fires `on-game-event-stop`, shuttling `map` through. Fire-and-forget.
    pub fn fire_game_event_stop(&mut self, map: MapState, event: u32) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_game_event_stop(store, event)
        })
    }

    /// Whether this plugin registered for the area-trigger event.
    #[must_use]
    pub fn handles_area_trigger(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnAreaTrigger))
    }

    /// Fires `on-area-trigger` (`player` entered area-trigger `trigger`), shuttling `map` through.
    /// Fire-and-forget.
    pub fn fire_area_trigger(
        &mut self,
        map: MapState,
        player: u64,
        trigger: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_area_trigger(store, player, trigger)
        })
    }

    /// Whether this plugin registered for the guild-create world event.
    #[must_use]
    pub fn handles_guild_create(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnGuildCreate))
    }

    /// Fires `on-guild-create` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_guild_create(&mut self, guild: u32, leader: u64, name: &str) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_guild_create(store, guild, leader, name)
        })
    }

    /// Whether this plugin registered for the guild-add-member world event.
    #[must_use]
    pub fn handles_guild_add_member(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnGuildAddMember))
    }

    /// Fires `on-guild-add-member` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_guild_add_member(&mut self, guild: u32, player: u64) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_guild_add_member(store, guild, player)
        })
    }

    /// Whether this plugin registered for the guild-remove-member world event.
    #[must_use]
    pub fn handles_guild_remove_member(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnGuildRemoveMember))
    }

    /// Fires `on-guild-remove-member` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_guild_remove_member(&mut self, guild: u32, player: u64) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_guild_remove_member(store, guild, player)
        })
    }

    /// Whether this plugin registered for the guild-disband world event.
    #[must_use]
    pub fn handles_guild_disband(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnGuildDisband))
    }

    /// Fires `on-guild-disband` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_guild_disband(&mut self, guild: u32) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_guild_disband(store, guild)
        })
    }

    /// Whether this plugin registered for the group-create world event.
    #[must_use]
    pub fn handles_group_create(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnGroupCreate))
    }

    /// Fires `on-group-create` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_group_create(&mut self, group: u32, leader: u64) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_group_create(store, group, leader)
        })
    }

    /// Whether this plugin registered for the group-member-add world event.
    #[must_use]
    pub fn handles_group_member_add(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnGroupMemberAdd))
    }

    /// Fires `on-group-member-add` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_group_member_add(&mut self, group: u32, player: u64) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_group_member_add(store, group, player)
        })
    }

    /// Whether this plugin registered for the group-member-remove world event.
    #[must_use]
    pub fn handles_group_member_remove(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnGroupMemberRemove))
    }

    /// Fires `on-group-member-remove` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_group_member_remove(&mut self, group: u32, player: u64) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_group_member_remove(store, group, player)
        })
    }

    /// Whether this plugin registered for the group-disband world event.
    #[must_use]
    pub fn handles_group_disband(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnGroupDisband))
    }

    /// Fires `on-group-disband` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_group_disband(&mut self, group: u32) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_group_disband(store, group)
        })
    }

    /// Whether this plugin registered for the character-create world event.
    #[must_use]
    pub fn handles_character_create(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnCharacterCreate))
    }

    /// Fires `on-character-create` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps (out of fuel, a panic in the plugin); the caller
    /// logs and continues so one bad plugin cannot break the rest.
    pub fn fire_character_create(
        &mut self,
        guid: u64,
        account: u32,
        name: &str,
        race: u8,
        class: u8,
        gender: u8,
    ) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_character_create(store, guid, account, name, race, class, gender)
        })
    }

    /// Whether this plugin registered for the character-delete world event.
    #[must_use]
    pub fn handles_character_delete(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnCharacterDelete))
    }

    /// Fires `on-character-delete` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_character_delete(&mut self, guid: u64, account: u32) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_character_delete(store, guid, account)
        })
    }

    /// Whether this plugin registered for the config-load world event.
    #[must_use]
    pub fn handles_config_load(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnConfigLoad))
    }

    /// Fires `on-config-load` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_config_load(&mut self, reload: bool) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_config_load(store, reload)
        })
    }

    /// Whether this plugin registered for the world-startup world event.
    #[must_use]
    pub fn handles_world_startup(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnWorldStartup))
    }

    /// Fires `on-world-startup` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_world_startup(&mut self) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_world_startup(store)
        })
    }

    /// Whether this plugin registered for the world-shutdown world event.
    #[must_use]
    pub fn handles_world_shutdown(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnWorldShutdown))
    }

    /// Fires `on-world-shutdown` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_world_shutdown(&mut self) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_world_shutdown(store)
        })
    }

    /// Whether this plugin registered for the auction-add world event.
    #[must_use]
    pub fn handles_auction_add(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnAuctionAdd))
    }

    /// Fires `on-auction-add` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_auction_add(
        &mut self,
        auction: u32,
        owner: u64,
        item: u32,
        start_bid: u32,
        buyout: u32,
    ) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_auction_add(store, auction, owner, item, start_bid, buyout)
        })
    }

    /// Whether this plugin registered for the auction-remove world event.
    #[must_use]
    pub fn handles_auction_remove(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnAuctionRemove))
    }

    /// Fires `on-auction-remove` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_auction_remove(&mut self, auction: u32, owner: u64, item: u32) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_auction_remove(store, auction, owner, item)
        })
    }

    /// Whether this plugin registered for the auction-successful world event.
    #[must_use]
    pub fn handles_auction_successful(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnAuctionSuccessful))
    }

    /// Fires `on-auction-successful` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_auction_successful(
        &mut self,
        auction: u32,
        owner: u64,
        bidder: u64,
        item: u32,
        price: u32,
    ) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_auction_successful(store, auction, owner, bidder, item, price)
        })
    }

    /// Whether this plugin registered for the auction-expire world event.
    #[must_use]
    pub fn handles_auction_expire(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnAuctionExpire))
    }

    /// Fires `on-auction-expire` (a world-scoped event with no map).
    ///
    /// # Errors
    /// Returns an error if the guest export traps; the caller logs and continues.
    pub fn fire_auction_expire(&mut self, auction: u32, owner: u64, item: u32) -> Result<()> {
        self.dispatch_world(|instance, store| {
            instance
                .mangos_scripting_events()
                .call_on_auction_expire(store, auction, owner, item)
        })
    }

    /// Whether this plugin registered for the map-create server event.
    #[must_use]
    pub fn handles_map_create(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnMapCreate))
    }

    /// Fires `on-map-create` (a map task started), shuttling `map` through. No subject entity.
    pub fn fire_map_create(
        &mut self,
        map: MapState,
        map_id: u32,
        instance: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance_handle, store| {
            instance_handle
                .mangos_scripting_events()
                .call_on_map_create(store, map_id, instance)
        })
    }

    /// Whether this plugin registered for the map-destroy server event.
    #[must_use]
    pub fn handles_map_destroy(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::ServerEventKind;
        self.store
            .data()
            .registrations
            .server_events
            .iter()
            .any(|kind| matches!(kind, ServerEventKind::OnMapDestroy))
    }

    /// Fires `on-map-destroy` (a map task is shutting down), shuttling `map` through. No subject.
    pub fn fire_map_destroy(
        &mut self,
        map: MapState,
        map_id: u32,
        instance: u32,
    ) -> (MapState, Result<()>) {
        self.dispatch_keyless(map, |instance_handle, store| {
            instance_handle
                .mangos_scripting_events()
                .call_on_map_destroy(store, map_id, instance)
        })
    }

    /// Whether this plugin registered for the killed-by-creature event.
    #[must_use]
    pub fn handles_killed_by_creature(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnKilledByCreature))
    }

    /// Fires `on-killed-by-creature` for `player` (the victim), shuttling `map` through.
    pub fn fire_killed_by_creature(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        creature_entry: u32,
        creature_guid: u64,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_killed_by_creature(store, p, creature_entry, creature_guid)
        })
    }

    /// Fires `on-command` for `player`, shuttling `map` through the call. Returns `map` and the
    /// guest's verdict (`false` = suppress the core default).
    pub fn fire_command(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        verb: &str,
        args: &str,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_command(store, p, verb, args)
        })
    }

    /// Whether this plugin owns the gossip for creature `entry` (`creature_gossip`).
    #[must_use]
    pub fn handles_creature_gossip(&self, entry: u32) -> bool {
        self.store
            .data()
            .registrations
            .creature_gossip
            .contains(&entry)
    }

    /// Whether this plugin registered for the learn-spell event.
    #[must_use]
    pub fn handles_learn_spell(&self) -> bool {
        use crate::bindings::mangos::scripting::game_types::PlayerEventKind;
        self.store
            .data()
            .registrations
            .player_events
            .iter()
            .any(|kind| matches!(kind, PlayerEventKind::OnLearnSpell))
    }

    /// Fires `on-gossip-hello` for `player` from `source` (the menu owner), shuttling `map` through.
    /// The guest typically replies by sending a gossip menu; there is no verdict.
    pub fn fire_gossip_hello(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        source: GossipSource,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_gossip_hello(store, p, source)
        })
    }

    /// Fires `on-gossip-select` for the option `(sender, action)` (with optional `code`), shuttling
    /// `map` through. `source` is the menu owner (npc or self-menu).
    pub fn fire_gossip_select(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        source: GossipSource,
        sender: u32,
        action: u32,
        code: Option<&str>,
    ) -> (MapState, Result<()>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_gossip_select(store, p, source, sender, action, code)
        })
    }

    /// Fires `on-learn-spell` for `spell`, shuttling `map` through. Returns the guest verdict.
    pub fn fire_learn_spell(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        spell: u32,
    ) -> (MapState, Result<bool>) {
        self.dispatch(map, player, |instance, store, p| {
            instance
                .mangos_scripting_events()
                .call_on_learn_spell(store, p, spell)
        })
    }

    /// The shuttle core: moves the map task's [`MapState`] into this plugin's store for the call,
    /// hands the guest a borrowed `player` resource, invokes `call`, then moves the `MapState` back
    /// out — unconditionally, so a guest trap leaves the map task's state intact. Fuel is reset so
    /// each dispatch gets the full budget. `map` is returned to the caller either way.
    fn dispatch<T>(
        &mut self,
        map: MapState,
        player: ObjectGuid,
        call: impl FnOnce(&Plugin, &mut Store<PluginCtx>, Resource<PlayerHandle>) -> Result<T>,
    ) -> (MapState, Result<T>) {
        self.store.data_mut().shuttle_in(map);
        let result = self.invoke(player, call);
        let map = self.store.data_mut().shuttle_out();
        (map, result)
    }

    /// Like [`Self::dispatch`] but for events with no player subject (e.g. creature events): shuttles
    /// `map` in, resets fuel, runs `call`, and shuttles `map` back out — no `player` resource.
    fn dispatch_keyless<T>(
        &mut self,
        map: MapState,
        call: impl FnOnce(&Plugin, &mut Store<PluginCtx>) -> Result<T>,
    ) -> (MapState, Result<T>) {
        self.store.data_mut().shuttle_in(map);
        let result = self
            .store
            .set_fuel(DISPATCH_FUEL)
            .and_then(|()| call(&self.instance, &mut self.store));
        let map = self.store.data_mut().shuttle_out();
        (map, result)
    }

    /// Dispatches a world-scoped event: resets fuel and runs `call` with **no `MapState` shuttle**
    /// (the world host has no map) and no player resource. Used by the dedicated world plugin host
    /// for character create/delete and the other world-lifecycle server events.
    fn dispatch_world<T>(
        &mut self,
        call: impl FnOnce(&Plugin, &mut Store<PluginCtx>) -> Result<T>,
    ) -> Result<T> {
        self.store.set_fuel(DISPATCH_FUEL)?;
        call(&self.instance, &mut self.store)
    }

    /// Pushes a borrowed `player` resource, resets fuel, runs `call`, and drops the resource. Split
    /// from [`Self::dispatch`] so the `?`-fallible setup still lets `dispatch` restore the shuttle.
    fn invoke<T>(
        &mut self,
        player: ObjectGuid,
        call: impl FnOnce(&Plugin, &mut Store<PluginCtx>, Resource<PlayerHandle>) -> Result<T>,
    ) -> Result<T> {
        self.store.set_fuel(DISPATCH_FUEL)?;
        let resource = self
            .store
            .data_mut()
            .table
            .push(PlayerHandle { guid: player })?;
        let borrow = Resource::new_borrow(resource.rep());
        let verdict = call(&self.instance, &mut self.store, borrow);
        // Drop the per-call handle whether or not the guest trapped.
        let _ = self.store.data_mut().table.delete(resource);
        verdict
    }
}

/// Inserts (or updates) the plugin's registry row, returning its id. Keyed by the manifest name, so
/// a re-install updates the same row.
async fn register_plugin(pool: &PgPool, name: &str, version: &str) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO plugins.plugin (name, version) VALUES ($1, $2)
         ON CONFLICT (name) DO UPDATE SET version = EXCLUDED.version, updated_at = now()
         RETURNING id",
        name,
        version,
    )
    .fetch_one(pool)
    .await
}

/// Drives an async future to completion from the synchronous driver. Sound on the control plane:
/// `block_in_place` yields the worker to the runtime while the future runs. Requires a multi-thread
/// tokio runtime (the world server's).
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(future))
}

#[cfg(test)]
mod tests {
    use sqlx::Row;

    use super::*;

    /// Path to the example `hello` component (built by `cargo build` in the `plugins/` workspace).
    const HELLO_COMPONENT: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/target/wasm32-wasip2/debug/hello_plugin.wasm"
    );

    const RULESET_COMPONENT: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/target/wasm32-wasip2/debug/ruleset_plugin.wasm"
    );

    /// The ruleset plugin loads against the current WIT and registers the hooks a permanent-ruleset
    /// feature stands on: every amount modifier the XP Boost Aura scales. If one of these silently
    /// stopped registering, that category would simply pay out at the realm's own rate and nothing
    /// would look broken — a boosted character would just quietly still be grinding it.
    ///
    /// It must NOT own `aura`: that verb is an existing `ADMINISTRATOR` GM command, and a plugin verb
    /// is routed first with no tier check, so claiming it would shadow the real command for admins.
    #[test]
    #[ignore = "requires the built ruleset component (cargo build --target wasm32-wasip2 -p ruleset-plugin in plugins/)"]
    fn loads_ruleset_and_registers_every_hook_its_rules_need() -> Result<()> {
        let host = PluginHost::new()?;
        let loaded = host.load(
            91,
            "ruleset_plugin",
            OwnedIds::new(),
            detached_kv(91),
            detached_settings(),
            Path::new(RULESET_COMPONENT),
        )?;

        assert_eq!(loaded.name(), "ruleset_plugin");
        assert!(loaded.handles_command("ruleset"), "it owns `.ruleset`");
        assert!(
            !loaded.handles_command("aura"),
            "`.aura` is a core GM command; a plugin verb would shadow it",
        );
        // The rates — every category the XP Boost Aura scales, and it scales all of them at one rate.
        assert!(loaded.handles_give_xp(), "on_give_xp");
        assert!(loaded.handles_modify_money(), "on_modify_money");
        assert!(loaded.handles_modify_skill_gain(), "on_modify_skill_gain");
        assert!(
            loaded.handles_modify_reputation(),
            "on_modify_reputation — standing is a grind like any other, so the Aura scales it too",
        );
        // The cosmetic addon channel.
        assert!(loaded.handles_addon_message(), "on_addon_message");
        // The absorbed boost service: its profession auto-max rides `on_learn_spell`, and it owns BOTH
        // verbs, because `.ruleset` and `.boost` are one menu. `boost` being claimed *here* is also what
        // proves the standalone plugin is really gone: a verb is an exclusive keyed route, so two
        // components claiming it is a conflict the host refuses at load.
        assert!(loaded.handles_login(), "on_login");
        assert!(
            loaded.handles_learn_spell(),
            "on_learn_spell (the profession auto-max)"
        );
        assert!(
            loaded.handles_command("boost"),
            "`.boost` still opens the menu, under the name the old plugin used",
        );
        Ok(())
    }

    /// Loading a component runs its `init`, which fills the registration map; routing then reflects
    /// what the plugin subscribed to. No database or map state needed — pure host + guest.
    #[test]
    #[ignore = "requires the built hello component (cargo build in plugins/)"]
    fn loads_hello_and_routes_its_registrations() -> Result<()> {
        let host = PluginHost::new()?;
        let loaded = host.load(
            7,
            "hello",
            OwnedIds::new(),
            detached_kv(7),
            detached_settings(),
            Path::new(HELLO_COMPONENT),
        )?;

        assert_eq!(loaded.name(), "hello");
        assert_eq!(loaded.plugin_id(), 7);
        assert!(
            loaded.handles_login(),
            "hello registered an on_login handler"
        );
        assert!(loaded.handles_command("ping"), "hello owns the /ping verb");
        assert!(
            !loaded.handles_command("teleport"),
            "an unowned verb does not route to hello"
        );
        Ok(())
    }

    /// `read_metadata` instantiates a component and reads its `metadata()` export — the plugin's
    /// Cargo identity — without installing it.
    #[test]
    #[ignore = "requires the built hello component (cargo build --target wasm32-wasip2 in plugins/)"]
    fn read_metadata_returns_the_components_identity() -> Result<()> {
        let host = PluginHost::new()?;
        let meta = host.read_metadata(Path::new(HELLO_COMPONENT))?;
        assert_eq!(meta.name, "hello-plugin");
        assert!(!meta.version.is_empty(), "version is stamped from Cargo");
        assert!(
            meta.description.contains("plugin"),
            "description is stamped from Cargo, got {:?}",
            meta.description
        );
        Ok(())
    }

    /// `load_enabled` reads the registry, resolves each enabled plugin's component under the
    /// configured directory, and loads it; a disabled layer loads nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires Postgres + the built hello component (cargo build in plugins/)"]
    async fn load_enabled_discovers_and_loads_registered_plugins() -> Result<()> {
        use world_core::config::Plugins;

        // Arrange: stage the component as `<name>.wasm` in a temp plugins dir, register it enabled.
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "plugins".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let name = format!("itest{suffix}");
        let dir = std::env::temp_dir().join(format!("mangos-plugins-{suffix}"));
        std::fs::create_dir_all(&dir)?;
        std::fs::copy(HELLO_COMPONENT, dir.join(format!("{name}.wasm")))?;
        let plugin_id = sqlx::query_scalar!(
            "INSERT INTO plugins.plugin (name, version, enabled) VALUES ($1, '0.1.0', true)
             RETURNING id",
            &name,
        )
        .fetch_one(&pool)
        .await?;

        let host = PluginHost::new()?;

        // Act
        let loaded = host.load_enabled(
            &pool,
            &Plugins {
                enabled: true,
                dir: dir.clone(),
            },
        )?;

        // Assert: our enabled plugin was discovered, located, and loaded with its registrations.
        let ours = loaded
            .iter()
            .find(|plugin| plugin.plugin_id() == plugin_id)
            .expect("the enabled plugin was discovered and loaded");
        assert_eq!(ours.name(), name);
        assert!(ours.handles_login(), "the loaded plugin's init ran");

        // A disabled layer loads nothing, regardless of the registry.
        let off = host.load_enabled(
            &pool,
            &Plugins {
                enabled: false,
                dir: dir.clone(),
            },
        )?;
        assert!(off.is_empty(), "a disabled layer loads no plugins");

        // Cleanup
        sqlx::query!("DELETE FROM plugins.plugin WHERE id = $1", plugin_id)
            .execute(&pool)
            .await?;
        std::fs::remove_dir_all(&dir).ok();
        Ok(())
    }

    /// End-to-end install of the example `hello` component: builds the host, loads the wasm
    /// component, instantiates it, runs `init` + `on-install` (a no-op for hello) and the sweep,
    /// and confirms the plugin row was registered. Proves the Linker/WASI/host wiring round-trips a
    /// real component. Multi-thread runtime so the installer's `block_in_place` bridge is legal.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires Postgres + the built hello component (cargo build in plugins/)"]
    async fn installs_the_hello_component() -> Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "plugins".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let name = format!("itest-hello-{suffix}");
        let component = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/target/wasm32-wasip2/debug/hello_plugin.wasm"
        );

        let host = PluginHost::new()?;
        host.install(&pool, &name, Path::new(component))?;

        // Runtime query rather than `sqlx::query!`: `cargo sqlx prepare` has silently pruned tracked
        // `.sqlx` entries in this workspace (see the Justfile), so new queries stay uncached by design.
        let registered = sqlx::query("SELECT version FROM plugins.plugin WHERE name = $1")
            .bind(&name)
            .fetch_optional(&pool)
            .await?;
        let row = registered.expect("the plugin component installed and registered its row");
        let recorded: String = row.try_get("version")?;
        // The registered version is the component's own, not a caller's claim — the whole reason
        // `install` no longer takes one. A regression here shows up in `plugins list` as `0.0.0`.
        let expected = host.read_metadata(Path::new(component))?.version;
        assert!(!expected.is_empty(), "hello stamps a version from Cargo");
        assert_eq!(recorded, expected, "install records the component version");

        sqlx::query!("DELETE FROM plugins.plugin WHERE name = $1", &name)
            .execute(&pool)
            .await?;
        Ok(())
    }
}
