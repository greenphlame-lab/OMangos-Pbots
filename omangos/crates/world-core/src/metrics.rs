//! Prometheus instrumentation helpers (feature `metrics`).
//!
//! Event chokepoints in `world.rs` call in here to bump counters and the session atomic. Gauges are
//! **never** published from those chokepoints: the exporter evicts idle gauge series, so a
//! chokepoint-set gauge on a quiet server would vanish while still valid (and a hoisted gauge
//! handle keeps writing into orphaned storage after eviction — metrics-rs #314/#372). The world
//! binary's ~10 s sampler reads [`sessions_connected`] and publishes the gauge through the
//! `gauge!()` macro instead. See `docs/design/metrics-prometheus.md`.

use std::sync::atomic::{AtomicU32, Ordering};

/// Real client sessions currently registered in the world's `online` directory. Bots are excluded —
/// they have no client socket, and the census gauges (`world_bots_online`) already track them.
static SESSIONS_CONNECTED: AtomicU32 = AtomicU32::new(0);

/// The login chokepoint (the `online` insert with no previous entry — a far-teleport re-insert is
/// not a login): bumps `world_logins_total` and the session atomic. Callers skip bots.
pub(crate) fn player_logged_in() {
    metrics::counter!("world_logins_total").increment(1);
    SESSIONS_CONNECTED.fetch_add(1, Ordering::Relaxed);
}

/// The logout chokepoint (the `online` remove — every kick/disconnect path funnels through it):
/// bumps `world_logouts_total` and drops the session atomic. Callers skip bots, pairing exactly
/// with [`player_logged_in`] so the count cannot drift.
pub(crate) fn player_logged_out() {
    metrics::counter!("world_logouts_total").increment(1);
    SESSIONS_CONNECTED.fetch_sub(1, Ordering::Relaxed);
}

/// The current real-client session count, read by the binary's sampler and published as the
/// `world_sessions_connected` gauge.
#[must_use]
pub fn sessions_connected() -> u32 {
    SESSIONS_CONNECTED.load(Ordering::Relaxed)
}

/// The bounded `class` label of the gameplay counters (the nine 1.12 classes).
#[must_use]
pub(crate) fn class_label(class: u8) -> &'static str {
    match class {
        1 => "warrior",
        2 => "paladin",
        3 => "hunter",
        4 => "rogue",
        5 => "priest",
        7 => "shaman",
        8 => "mage",
        9 => "warlock",
        11 => "druid",
        _ => "unknown",
    }
}

/// The bounded `race` label of the gameplay counters (the eight 1.12 races).
#[must_use]
pub(crate) fn race_label(race: u8) -> &'static str {
    match race {
        1 => "human",
        2 => "orc",
        3 => "dwarf",
        4 => "night_elf",
        5 => "undead",
        6 => "tauren",
        7 => "gnome",
        8 => "troll",
        _ => "unknown",
    }
}

/// The `faction` label, from the race. upstream: `Player::TeamForRace` — alliance races 1/3/4/7.
#[must_use]
pub(crate) fn faction_label(race: u8) -> &'static str {
    if matches!(race, 1 | 3 | 4 | 7) {
        "alliance"
    } else {
        "horde"
    }
}
