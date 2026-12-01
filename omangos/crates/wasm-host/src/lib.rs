//! The wasmtime host for the WASM plugin layer.
//!
//! This crate loads plugin **components** (built by the `plugins/` SDK against the same
//! `wit/plugin.wit` contract) and dispatches world events into them. It owns the wasmtime
//! `Engine`/`Store`s and implements the host side of the contract — the `player`/`item` resource
//! methods, the `host` imports (registration, logging, KV, id lookup), and the installer — over
//! the map actor's `MapState`, which is shuttled into the `Store` for the duration of a dispatch
//! (see [ADR 0007](../../../docs/adr/0007-wasm-plugin-system.md)).
//!
//! This is the foundation: the generated host bindings for the `plugin` world. The `PluginCtx`,
//! the `MapState` shuttle, the `Host` trait impls, and `fire_command` build on top of these.

/// The wasmtime-generated host bindings for the `plugin` world: the `Plugin` instance type (to
/// call the guest exports) and the `Host`/`HostPlayer`/`HostItem`/`HostInstaller` traits the host
/// implements for the imports. Generated from `wit/plugin.wit` at compile time, so the host and
/// every guest agree on one ABI. wasmtime scopes its own lints inside the expansion.
pub mod bindings {
    wasmtime::component::bindgen!({
        path: "../../wit",
        world: "plugin",
        // Map the WIT resources to the host's own representation types, so the generated
        // `HostPlayer`/`HostItem` methods take `Resource<PlayerHandle>` / `Resource<ItemHandle>`
        // and the resource table stores those directly.
        with: {
            "mangos:scripting/game-types.player": crate::ctx::PlayerHandle,
            "mangos:scripting/game-types.item": crate::ctx::ItemHandle,
            // The installer resource's representation IS the per-plugin DB session; the resource
            // table owns it for the duration of `on-install` / `on-uninstall`.
            "mangos:scripting/lifecycle.installer": crate::host_installer::InstallerState,
        },
    });
}

pub mod ctx;
pub mod dispatch;
pub mod driver;
mod host;
pub mod host_installer;
mod host_item;
mod host_player;
pub mod kv;
pub mod settings;
pub mod world;

pub use ctx::{ItemHandle, PlayerHandle, PluginCtx};
pub use dispatch::{MapPlugins, register_dispatch};
pub use driver::{PluginHost, PluginMetadata, detached_kv, detached_settings};
pub use host_installer::{InstallerError, InstallerState};
pub use kv::{PluginKv, SharedKv};
pub use settings::{PluginSettings, SettingValue, SharedSettings};
pub use world::{
    WorldPluginEvent, WorldPluginHandle, WorldPlugins, register_world_plugins, spawn_world_plugins,
    world_plugin_handle,
};
