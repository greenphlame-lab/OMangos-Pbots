//! Bot configuration singleton.
//!
//! The bot configuration is authored as grouped TOML tables
//! ([`toml::BotConfigToml`], `[playerbots.*]`) and lowered to the flat
//! runtime [`typed::BotConfig`] the AI hot path reads. There is no
//! `.conf` compatibility layer.
//!
//! ## Singleton
//!
//! The active config lives in an `OnceLock<ArcSwap<BotConfig>>`. The
//! `OnceLock` lets the first [`install`] call seed the state; the
//! `ArcSwap` allows a future `/bot reload` to atomically swap the config
//! without blocking hot-path readers. Reading via [`get`] is lock-free —
//! the hot path reads `cfg.nearby_scan_range` in one atomic load.

use std::sync::OnceLock;

use arc_swap::ArcSwap;

pub mod toml;
pub mod typed;

pub use toml::BotConfigToml;
pub use typed::{BotConfig, MAX_CLASSES, MAX_GEAR_PROGRESSION_LEVEL, MAX_RACES, WorldBuff};

static STATE: OnceLock<ArcSwap<BotConfig>> = OnceLock::new();

fn state() -> &'static ArcSwap<BotConfig> {
    STATE.get_or_init(|| ArcSwap::from_pointee(BotConfig::default()))
}

/// Install a fresh [`BotConfig`], atomically replacing the current one.
///
/// Called by the server during startup (after lowering the TOML section
/// via [`BotConfigToml::into_flat`]) and by tests that inject a known
/// configuration.
pub fn install(config: BotConfig) {
    state().store(std::sync::Arc::new(config));
}

/// Snapshot of the active config.
///
/// Returns a [`BotConfigGuard`] that derefs to [`BotConfig`]. The guard
/// holds an `Arc<BotConfig>` — cheap to clone, lock-free, and independent
/// of subsequent [`install`] calls.
#[must_use]
pub fn get() -> BotConfigGuard {
    BotConfigGuard {
        inner: state().load_full(),
    }
}

/// RAII guard that exposes a snapshot of the active [`BotConfig`].
///
/// Implements `Deref<Target = BotConfig>` so call sites that read
/// `cfg.field` work unchanged. Holding the guard keeps the underlying
/// config alive while in use, but does not block other readers or
/// [`install`] calls.
#[derive(Debug, Clone)]
pub struct BotConfigGuard {
    inner: std::sync::Arc<BotConfig>,
}

impl std::ops::Deref for BotConfigGuard {
    type Target = BotConfig;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

/// Shared test mutex used by all tests that mutate the global singleton.
/// Without serialisation, parallel test execution races [`install`] calls
/// against each other and produces spurious failures.
#[cfg(test)]
pub(crate) static TEST_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_guard_is_sane() {
        let _g = TEST_LOCK.lock();
        install(BotConfig::default());
        let cfg = get();
        // Default `BotConfig` satisfies the hot-path invariants.
        assert!(cfg.react_delay_ms > 0);
        assert!(cfg.eat_hp_threshold > 0.0 && cfg.eat_hp_threshold <= 1.0);
    }

    #[test]
    fn install_replaces_state() {
        let _g = TEST_LOCK.lock();
        let mut toml = BotConfigToml::default();
        toml.timing.react_delay = 250;
        install(toml.into_flat());
        let cfg = get();
        assert_eq!(cfg.react_delay, 250);
        assert_eq!(cfg.react_delay_ms, 250);

        // Restore defaults so the test doesn't bleed into sibling tests.
        install(BotConfig::default());
    }
}
