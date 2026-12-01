//! Rust SDK for writing OMaNGOS WASM plugins.
//!
//! This crate owns the low-level binding generation (`wit-bindgen`) so plugin authors never
//! touch it directly. The contract is `wit/plugin.wit`, generated from `crates/plugin-idl`.
//!
//! This is the foundation layer: the generated bindings for the `plugin` world. The ergonomic
//! layer the design calls for — the `Script` trait, the `EventCtx`/`GossipCtx` contexts, the
//! `#[plugin]` attribute macro, `Persisted<T>`, and the typed enums — is built on top of these
//! bindings in subsequent iterations (see `docs/design/plugins.md` → "The Rust SDK").

// The generated bindings for the `plugin` world: the `player`/`item` resource proxies, the host
// imports (`register`, `log`, `get-core-expansion`), and the `Guest`/export machinery a plugin
// uses to export its event handlers. wit-bindgen scopes its own `allow`s inside the expansion.
//
// `pub_export_macro` + `default_bindings_module` publish a `mangos_plugin_sdk::export_plugin!`
// macro so a downstream plugin crate can export its `Guest` impl against these bindings without
// depending on wit-bindgen itself ("generate! lives HERE, not in plugins"). The `#[plugin]`
// attribute macro calls it.
wit_bindgen::generate!({
    path: "../../wit",
    world: "plugin",
    pub_export_macro: true,
    default_bindings_module: "mangos_plugin_sdk",
    export_macro_name: "export_plugin",
});

/// The exported-world bindings (the `Guest` trait a plugin implements). Re-exported so plugins
/// and the `#[plugin]` macro can name it without reaching into the generated module path.
pub use exports::mangos::scripting::events as guest;

/// The attribute macro that turns an `impl Script for T` into an exportable plugin.
pub use mangos_plugin_macro::plugin;

pub mod ctx;
pub mod enums;
pub mod gossip;
pub mod host_ext;
pub mod install;
pub mod item;
pub mod log;
pub mod player;
pub mod prelude;
pub mod script;
pub mod setting;
pub mod state;
