//! `playerbot` — the behaviour-tree AI for the server-side playerbots.
//!
//! The AI is generic over the [`playerbot_world::World`] seam: the production
//! `World` impl lives in `playerbot-host` (over the owning map's state), and
//! `MockWorld` backs the tests. Pure safe Rust — no FFI; the host drives the
//! behaviour tree in-process. See `docs/porting/PLAYERBOTS.md`.
//!
//! # Where do I look?
//!
//! A bot decision is four layers deep; the symptom tells you which one:
//!
//! | Symptom | Look in |
//! |---|---|
//! | bot picks the wrong action, or none at all | [`behaviours`] for which behaviour runs when, [`engine`] — `bt.rs` the node vocabulary and interpreter, `behaviour.rs` the declaration |
//! | bot does the right thing at the wrong time | [`behaviours`] — one module per behaviour, a directory per tree; priorities decide the order |
//! | wrong spell for the class, bad rotation | [`classes`] — one directory per class |
//! | bot will not move, or walks somewhere silly | [`travel`], and `world/bot_travel*.rs` in `world-core` (travel is executed by the core, not here) |
//! | bot equips or uses the wrong item | [`item_usage`], [`itempool`] |
//! | bot ignores a command or a group assignment | [`commands`], [`engine`]`::group_state` |
//! | wrong bots spawn, or none do | [`factory`], [`manager`], [`random_mgr`], [`login`] |
//!
//! The AI decides; it does not act. Everything it can observe or do goes through the
//! [`playerbot_world::World`] seam — the live implementation is `playerbot-host`, and `MockWorld`
//! backs the tests. If a capability seems missing, check the seam before the tree.
//!
//! # Two traps worth knowing
//!
//! - **Provenance tags differ here.** The AI carries `PlayerBots …` doc comments naming the upstream
//!   behaviour it mirrors, *not* the `upstream:` tags the rest of the tree uses — the `&mut self` +
//!   generic-`W` refactor structurally forks it from the C++. Only `playerbot-host`, which ports
//!   core server behaviour, uses `upstream:`. `docs/porting/MAPPING.md` explains why.
//! - **Green tests are not proof.** Bot behaviour is signed off by watching it live, never by the
//!   suite alone. `docs/inspection.md` covers the read-only inspection service; `tools/bot-inspector`
//!   renders a running bot's brain, and `tools/omangos-mcp` exposes the same data to an LLM.

#![deny(unsafe_code)]

// The `vanilla` / `tbc` / `wotlk` expansion features are mutually exclusive — each `#[cfg]`-gates the
// same expansion-specific data (item pools, npc flags, …), so enabling more than one produces
// duplicate definitions. Fail fast with a clear message instead of a cascade of confusing errors
// (notably under `cargo …--all-features`, which is not a supported build of this crate).
#[cfg(any(
    all(feature = "vanilla", feature = "tbc"),
    all(feature = "vanilla", feature = "wotlk"),
    all(feature = "tbc", feature = "wotlk"),
))]
compile_error!(
    "playerbot expansion features `vanilla`, `tbc`, and `wotlk` are mutually exclusive — enable exactly one"
);

pub mod bdi;
pub mod behaviours;
pub mod bot;
pub mod budget;
pub mod chat_reply;
pub mod classes;
pub mod combat;
pub mod commands;
pub mod config;
pub mod data;
pub mod dungeon_route;
pub mod encounters;
pub mod engine;
pub mod factory;
pub(crate) mod host_lock;
pub mod human_presence;
pub mod item_usage;
pub mod itempool;
pub mod lfg;
pub mod logging;
pub mod login;
pub mod manager;
pub mod noncombat;
pub mod npc_flags;
pub mod num;
pub mod random;
pub mod random_mgr;
pub mod rtsc;
pub mod say;
pub mod suggest;
pub mod text_mgr;
pub mod town_life;
pub mod travel;
pub mod world;

#[cfg(test)]
/// Assert two floats are equal within a small epsilon. Test-only helper for the
/// weight/threshold/PID tables whose exact-constant asserts would otherwise trip
/// `clippy::float_cmp`. Accepts `f32` or `f64` (both widen to `f64`).
pub(crate) fn assert_close(actual: impl Into<f64>, expected: impl Into<f64>) {
    let (actual, expected) = (actual.into(), expected.into());
    assert!(
        (actual - expected).abs() < 1e-6,
        "expected {expected}, got {actual}"
    );
}
