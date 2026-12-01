//! Declarative IDL for the OMaNGOS WASM plugin contract.
//!
//! The plugin ABI (the WIT contract, the Rust SDK traits, and the reference docs) is **not
//! hand-authored**. It is generated from a single Rust value — the [`Contract`](model::Contract)
//! returned by [`contract::v1`] — so the host, every guest language, and the docs cannot drift
//! out of agreement. This crate owns that value model and the emitters that walk it.
//!
//! - [`model`] — the data model ([`IdlType`](model::IdlType), `Record`/`Enum`/`Variant`,
//!   `Resource`, `Func`, `Interface`, `World`, `Contract`).
//! - [`contract`] — the contract itself; [`contract::v1`] is the tier-1 surface.
//! - [`wit`] — emits the WIT package from a contract.
//! - [`docs`] — emits the Markdown API reference from a contract.
//!
//! [`artifacts`] bundles the generated files; the `plugingen` binary writes them. A later
//! iteration adds the SDK-trait emitter beside these. The model is the only place the surface is
//! designed; see `docs/design/plugins.md`.

#![warn(missing_docs)]

pub mod contract;
pub mod docs;
pub mod model;
pub mod wit;

pub use contract::v1;
pub use model::Contract;

/// The generated artifacts, as `(repo-relative path, contents)` pairs, derived from the
/// [`contract::v1`] contract.
///
/// The `plugingen` binary writes these to disk (or, with `--check`, verifies the committed
/// copies are up to date). `wit/plugin.wit` is the single source of truth both the wasmtime
/// host (`bindgen!`) and the guest SDK (`wit-bindgen`) consume. Later iterations append the
/// SDK-trait and reference-docs artifacts here.
#[must_use]
pub fn artifacts() -> Vec<(&'static str, String)> {
    let contract = v1();
    vec![
        ("wit/plugin.wit", wit::render(&contract)),
        ("docs/plugin-api.md", docs::render(&contract)),
    ]
}
