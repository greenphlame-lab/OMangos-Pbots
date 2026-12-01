//! The per-plugin host context and the `MapState` shuttle.
//!
//! Every plugin runs in its own wasmtime `Store`, whose data is a [`PluginCtx`]. During a
//! dispatch the owning map task **shuttles** its [`MapState`] into the context — moved in before
//! the guest call, moved back out after (even if the guest traps, which surfaces as an `Err`, not
//! a panic). The host functions reach world state only through the shuttled `MapState`; outside a
//! dispatch the context holds `None` and host functions must not run.
//!
//! No `Arc<Mutex>`: a `Store` is owned by exactly one map task, single-threaded, and the
//! `MapState` is moved (not shared). `MapState` already owns its `Arc` stores, so it moves whole.

use std::collections::HashMap;
use std::sync::Arc;

use shared::ObjectGuid;
use wasmtime::component::ResourceTable;
use world_core::world::MapState;

use crate::bindings::mangos::scripting::game_types::{
    CreatureEventKind, GameObjectEventKind, ItemEventKind, PlayerEventKind, ServerEventKind,
    SpellEventKind,
};
use crate::kv::SharedKv;
use crate::settings::SharedSettings;

/// What a plugin registered for, recorded by its `init()` via `host::register`. Broadcast routes
/// (player events) run all registrants; keyed routes (command verb, gossip ids) are
/// exclusive-ownership and the host rejects duplicates across plugins.
#[derive(Default)]
pub struct Registrations {
    /// Broadcast player events this plugin handles.
    pub player_events: Vec<PlayerEventKind>,
    /// Slash-command verbs this plugin owns.
    pub commands: Vec<String>,
    /// Whether the plugin subscribed to every command (`any-command`).
    pub any_command: bool,
    /// Creature entries whose gossip routes to this plugin.
    pub creature_gossip: Vec<u32>,
    /// Player-gossip menu ids this plugin owns.
    pub player_gossip: Vec<u32>,
    /// Keyed creature events this plugin handles, as `(creature entry, event kind)`.
    pub creature_events: Vec<(u32, CreatureEventKind)>,
    /// Keyed gameobject events this plugin handles, as `(gameobject entry, event kind)`.
    pub gameobject_events: Vec<(u32, GameObjectEventKind)>,
    /// Keyed item events this plugin handles, as `(item entry, event kind)`.
    pub item_events: Vec<(u32, ItemEventKind)>,
    /// Keyed spell events this plugin handles, as `(spell id, event kind)`.
    pub spell_events: Vec<(u32, SpellEventKind)>,
    /// Broadcast server events this plugin handles (no subject entity).
    pub server_events: Vec<ServerEventKind>,
}

/// The resource representation for a `player` handle the guest borrows. Backed by the player's
/// guid; the host resolves it against the shuttled [`MapState`] on every method call.
pub struct PlayerHandle {
    /// The player this handle refers to.
    pub guid: ObjectGuid,
}

/// The resource representation for an owned `item` handle. Backed by guids so it degrades
/// gracefully (every item method is fallible) if the item is deleted mid-callback.
pub struct ItemHandle {
    /// The owning player.
    pub player_guid: ObjectGuid,
    /// The item itself.
    pub item_guid: ObjectGuid,
}

/// A plugin `Store`'s data: the wasmtime resource table plus the map state shuttled in for the
/// current dispatch (`None` outside a dispatch).
pub struct PluginCtx {
    /// Owns the live `player`/`item` resource handles handed to the guest for this call.
    pub table: ResourceTable,
    state: Option<MapState>,
    /// What this plugin registered for (filled by the guest's `init()`).
    pub registrations: Registrations,
    /// The plugin's row id in `plugins.plugin`.
    pub plugin_id: i32,
    /// The plugin's manifest name, for tagging its log lines (`host::log`).
    pub name: Arc<str>,
    /// The plugin's durable KV, hydrated from `plugins.kv` at load and written through on every
    /// change (the synchronous `kv-*` host calls never touch the DB on the hot path).
    ///
    /// Shared with every other `LoadedPlugin` copy of this plugin — one per map task, plus the world
    /// plugin host — because a plugin's state is per *character*, not per map. See
    /// [`crate::kv`] for why this one is `Arc<Mutex<_>>` rather than map-owned.
    pub kv: SharedKv,
    /// The plugin's operator-editable settings, hydrated at load and shared with its other copies
    /// (see [`crate::settings`]). Read-only from the guest's side: an operator owns these, so there is
    /// no write path for the plugin at all.
    pub settings: SharedSettings,
    /// Plugin-owned ids `(id_kind, logical_name) -> allocated_id`, for runtime `lookup-id`.
    pub owned_ids: HashMap<(String, String), u32>,
    /// WASI state for the guest. A plugin component built for `wasm32-wasip2` imports the WASI
    /// interfaces Rust's std pulls in (`wasi:cli/*`, `wasi:io/*`); the host satisfies them from a
    /// minimal, sandboxed context (no preopened dirs, no inherited stdio).
    wasi: wasmtime_wasi::WasiCtx,
}

impl PluginCtx {
    /// A fresh context for the plugin with row id `plugin_id` and manifest `name`, sharing the
    /// durable `kv` store and the operator's `settings`: empty table, no shuttled state, and an empty registration/id cache
    /// (populated as the plugin registers and as the loader resolves its owned ids).
    #[must_use]
    pub fn new(
        plugin_id: i32,
        name: impl Into<Arc<str>>,
        kv: SharedKv,
        settings: SharedSettings,
    ) -> Self {
        Self {
            table: ResourceTable::new(),
            state: None,
            registrations: Registrations::default(),
            plugin_id,
            name: name.into(),
            kv,
            settings,
            owned_ids: HashMap::new(),
            wasi: wasmtime_wasi::WasiCtxBuilder::new().build(),
        }
    }

    /// Moves a map's state in for the dispatch window. Call exactly once before invoking the guest.
    pub fn shuttle_in(&mut self, state: MapState) {
        debug_assert!(
            self.state.is_none(),
            "shuttle_in called while state already present"
        );
        self.state = Some(state);
    }

    /// Moves the map's state back out after the dispatch. Call exactly once after the guest call
    /// returns (whether it succeeded or trapped).
    ///
    /// # Panics
    /// Panics if no state was shuttled in — that is a host bug (an unbalanced shuttle).
    #[must_use]
    pub fn shuttle_out(&mut self) -> MapState {
        self.state
            .take()
            .expect("shuttle_out without a matching shuttle_in")
    }

    /// The shuttled map state, for host functions. Only valid during a dispatch.
    ///
    /// # Panics
    /// Panics if called outside a dispatch (no state shuttled in) — a host bug.
    pub(crate) fn state(&mut self) -> &mut MapState {
        self.state
            .as_mut()
            .expect("host function ran outside a dispatch window")
    }

    /// The shuttled map state if there is one, for the few host functions a plugin can legitimately
    /// call outside a dispatch window.
    ///
    /// Every `player`/`item` resource method holds a handle that only exists during a dispatch, so
    /// [`Self::state`]'s `expect` is a genuine invariant there. The free `host` functions have no such
    /// guarantee — `on-install` runs with no map — so one that reaches world state must degrade rather
    /// than panic the host on a plugin's mistake.
    pub(crate) fn try_state(&mut self) -> Option<&mut MapState> {
        self.state.as_mut()
    }
}

impl wasmtime_wasi::WasiView for PluginCtx {
    fn ctx(&mut self) -> wasmtime_wasi::WasiCtxView<'_> {
        // The same `ResourceTable` backs both WASI's resources and the plugin's player/item/installer
        // handles — one table per store, shared.
        wasmtime_wasi::WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}
