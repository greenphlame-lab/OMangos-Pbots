//! `Host` — the free `host` interface functions a plugin imports: registration, logging, the
//! core expansion sanity check, the durable KV store, and runtime id lookup.
//!
//! The KV calls are synchronous (the guest blocks on them), so they hit the in-memory cache of the
//! plugin's [`PluginKv`](crate::kv::PluginKv) rather than the database — the store is hydrated once
//! at load and each write is queued through the ordered persist path, off the hot path. `lookup-id`
//! likewise reads the plugin's owned ids loaded at registration.

use shared::ObjectGuid;
use world_core::world::ScriptCtx;

use wasmtime::component::Resource;

use crate::PluginCtx;
use crate::bindings::mangos::scripting::game_types::Registration;
use crate::bindings::mangos::scripting::host::{Host, LogLevel};
use crate::bindings::mangos::scripting::lifecycle::{IdKind, SettingValue as WitSettingValue};
use crate::ctx::PlayerHandle;
use crate::settings::SettingValue;

/// The expansion id the core reports to plugins (vanilla = 0). Used by the guest's `init` sanity
/// check that the component was built for a compatible core.
const CORE_EXPANSION_VANILLA: u32 = 0;

impl Host for PluginCtx {
    fn register(&mut self, reg: Registration) {
        match reg {
            Registration::PlayerEvent(kind) => self.registrations.player_events.push(kind),
            Registration::Command(verb) => self.registrations.commands.push(verb),
            Registration::AnyCommand => self.registrations.any_command = true,
            Registration::CreatureGossip(entry) => self.registrations.creature_gossip.push(entry),
            Registration::PlayerGossip(menu) => self.registrations.player_gossip.push(menu),
            Registration::CreatureEvent(key) => {
                self.registrations
                    .creature_events
                    .push((key.entry, key.kind));
            }
            Registration::GameObjectEvent(key) => {
                self.registrations
                    .gameobject_events
                    .push((key.entry, key.kind));
            }
            Registration::ItemEvent(key) => {
                self.registrations.item_events.push((key.entry, key.kind));
            }
            Registration::SpellEvent(key) => {
                self.registrations.spell_events.push((key.spell, key.kind));
            }
            Registration::ServerEvent(kind) => self.registrations.server_events.push(kind),
        }
    }

    fn get_core_expansion(&mut self) -> u32 {
        CORE_EXPANSION_VANILLA
    }

    fn log(&mut self, level: LogLevel, msg: String) {
        // Forward to `tracing` at the matching level, tagged with the plugin name so a server
        // operator sees which plugin spoke. Target is this module (`wasm_host::host`).
        let plugin = &*self.name;
        match level {
            LogLevel::Trace => tracing::trace!(plugin, message = %msg),
            LogLevel::Debug => tracing::debug!(plugin, message = %msg),
            LogLevel::Info => tracing::info!(plugin, message = %msg),
            LogLevel::Warn => tracing::warn!(plugin, message = %msg),
            LogLevel::Error => tracing::error!(plugin, message = %msg),
        }
    }

    fn server_announce(&mut self, text: String) {
        // Unlike every other free `host` function, this one reaches world state — so it is only legal
        // inside a dispatch. `on-install` runs with no map shuttled in, and a plugin announcing from
        // there would otherwise panic the host; warn and drop instead.
        let Some(state) = self.try_state() else {
            tracing::warn!(
                plugin = &*self.name,
                "server_announce outside a dispatch (on_install?); dropping the announcement"
            );
            return;
        };
        ScriptCtx::new(state, ObjectGuid::EMPTY).server_announce(&text);
    }

    fn kv_get(&mut self, key: String) -> Option<Vec<u8>> {
        self.kv.lock().get(&key)
    }

    fn kv_set(&mut self, key: String, value: Vec<u8>) {
        self.kv.lock().set(key, value);
    }

    fn kv_delete(&mut self, key: String) {
        self.kv.lock().delete(&key);
    }

    fn player_by_guid(&mut self, guid: u64) -> Option<Resource<PlayerHandle>> {
        let guid = ObjectGuid::from_raw(guid);
        // Only an online player on THIS map. A creature, an object, or a character on another map
        // yields `none` — which is what lets a plugin implement the core's GM-target convention
        // (the selection when it is a player, else the issuer) without guessing.
        let state = self.try_state()?;
        if !ScriptCtx::new(state, guid).is_resident_player(guid) {
            return None;
        }
        self.table.push(PlayerHandle { guid }).ok()
    }

    fn setting(&mut self, key: String) -> Option<WitSettingValue> {
        self.settings.lock().get(&key).map(|value| match value {
            SettingValue::Flag(on) => WitSettingValue::Flag(on),
            SettingValue::Number(number) => WitSettingValue::Number(number),
            SettingValue::Decimal(rate) => WitSettingValue::Decimal(rate),
            SettingValue::Text(text) => WitSettingValue::Text(text),
            SettingValue::List(names) => WitSettingValue::List(names),
        })
    }

    fn lookup_id(&mut self, kind: IdKind, logical_name: String) -> Option<u32> {
        self.owned_ids
            .get(&(id_kind_key(kind).to_owned(), logical_name))
            .copied()
    }
}

/// The stable string key for an id-kind, matching the `plugins.id_cursor.id_kind` column.
pub(crate) fn id_kind_key(kind: IdKind) -> &'static str {
    match kind {
        IdKind::CreatureEntry => "creature_entry",
        IdKind::GossipMenu => "gossip_menu",
        IdKind::GameObjectEntry => "game_object_entry",
    }
}

/// The `game-types` interface declares only types + the player/item resources (no free functions),
/// so its generated `Host` marker is empty — the resource methods live in `HostPlayer`/`HostItem`.
impl crate::bindings::mangos::scripting::game_types::Host for PluginCtx {}

/// The `lifecycle` interface declares only types + the installer resource (no free functions); its
/// `Host` marker is empty — the resource methods live in `HostInstaller`.
impl crate::bindings::mangos::scripting::lifecycle::Host for PluginCtx {}
