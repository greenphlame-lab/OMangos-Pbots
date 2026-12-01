//! The MaNGOS RS player web portal — a Leptos full-stack app (SSR + WASM islands).
//!
//! Two crate-level lint expectations cover framework codegen, not our own code: Leptos's
//! `#[component]`/`#[island]` macros expand to `mem::forget`; and outside `ssr` its `#[server]`
//! macro emits client stubs as `async` trait impls with nothing to await. Both are `expect`s, so
//! they report themselves once Leptos stops doing that.
#![expect(clippy::mem_forget)]
#![cfg_attr(not(feature = "ssr"), expect(clippy::unused_async_trait_impl))]

pub mod app;
pub mod auth;
pub mod bug_report;
pub mod config;
pub mod downloads;
pub mod hire;
pub mod tickets;

/// WASM entry point: hydrates the interactive islands in the browser.
#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    console_error_panic_hook::set_once();
    leptos::mount::hydrate_islands();
}
