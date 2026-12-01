//! Per-bot rolling threat-rate sampler for the `threat` strategy.
//!
//! upstream: `LogCalculatedValue<float>` `"my threat::current target"` in
//! `PlayerBots/playerbot/strategy/values/ThreatValues.cpp` +
//! `strategy/Value.h`. `HighThreatTrigger::IsActive` reads
//! `GetDelta(5.0f)` off that log to project the bot's threat 5 seconds ahead
//! and decide whether holding its rotation is actually necessary.
//!
//! The behavior tree is stateless and shared between bots, so — like
//! [`crate::engine::throttles::Throttles`] — the threat history lives on the
//! bot ([`crate::bot::state::BotState`]) and is reached through
//! [`crate::engine::context::TickContext::threat_log`].
//!
//! Upstream samples at most once per second (`minChangeInterval = 1`) and only
//! when the value actually changed (`CanCheckChange`), keeps a bounded log, and
//! resets the whole history when the bot switches target (`MyThreatValue` resets
//! on a new `lastTarget`). This mirrors all three.

use playerbot_world::UnitHandle;
use std::collections::VecDeque;

/// Bounded number of `(threat, time_ms)` samples retained. upstream
/// `LogCalculatedValue::logLength`.
const LOG_LENGTH: usize = 8;

/// Minimum gap between logged samples. upstream `minChangeInterval = 1`
/// second.
const MIN_SAMPLE_GAP_MS: u64 = 1000;

/// A rolling log of the bot's threat on its current target, used to project
/// threat growth. See the module docs.
#[derive(Debug, Default)]
pub struct ThreatLog {
    /// The target the samples belong to. A switch clears the history.
    target: UnitHandle,
    /// `(threat, time_ms)` samples, oldest first.
    samples: VecDeque<(f32, u64)>,
}

impl ThreatLog {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `threat` on `target` at `now_ms`, honoring the once-per-second /
    /// value-changed gate, and return whether a new sample was actually logged.
    ///
    /// A `false` return mirrors upstream's "the value's `lastChangeTime` is
    /// older than now" — the condition under which `HighThreatTrigger` runs its
    /// delta projection (it skips the projection on the tick a fresh sample was
    /// recorded). Switching target clears the history first
    /// (`MyThreatValue::Calculate` resets on a new `lastTarget`).
    pub fn sample(&mut self, target: UnitHandle, threat: f32, now_ms: u64) -> bool {
        if target != self.target {
            self.target = target;
            self.samples.clear();
        }
        if let Some(&(last_threat, last_ms)) = self.samples.back() {
            // upstream CanCheckChange: skip until the interval passed AND the
            // value changed.
            if now_ms.saturating_sub(last_ms) <= MIN_SAMPLE_GAP_MS
                || (last_threat - threat).abs() < f32::EPSILON
            {
                return false;
            }
        }
        self.samples.push_back((threat, now_ms));
        while self.samples.len() > LOG_LENGTH {
            self.samples.pop_front();
        }
        true
    }

    /// The target the current samples belong to (`0` when the log is empty / freshly reset). Used by
    /// the inspection snapshot to label the bot's own threat-on-target entry.
    #[cfg(feature = "bot-debug")]
    #[must_use]
    pub fn target(&self) -> UnitHandle {
        self.target
    }

    /// The most recently logged threat value on [`Self::target`], if any. Used by the inspection
    /// snapshot to surface the bot's latest threat reading.
    #[cfg(feature = "bot-debug")]
    #[must_use]
    pub fn latest_threat(&self) -> Option<f32> {
        self.samples.back().map(|&(threat, _)| threat)
    }

    /// Per-millisecond rate of change of threat over the last `window_ms`,
    /// measured from the newest sample older than `now_ms - window_ms` (or the
    /// oldest sample when the window predates the whole log). `0.0` when there
    /// is no usable baseline. upstream `GetDelta(window)`:
    /// `(current - logged) / (now - loggedTime)`.
    #[must_use]
    pub fn delta_per_ms(&self, current: f32, now_ms: u64, window_ms: u64) -> f32 {
        let cutoff = now_ms.saturating_sub(window_ms);
        let baseline = self
            .samples
            .iter()
            .rev()
            .find(|&&(_, t)| t < cutoff)
            .or_else(|| self.samples.front());
        match baseline {
            Some(&(value, t)) if now_ms > t => {
                (current - value) / crate::num::f32_from_u64(now_ms - t)
            }
            // upstream: `logTime == now` → `Get() - Get()` == 0.
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sample_is_logged_and_resets_have_no_baseline() {
        let mut log = ThreatLog::new();
        assert!(log.sample(0xAB, 100.0, 10_000));
        // No prior sample to project from → zero rate.
        assert!(log.delta_per_ms(150.0, 10_000, 5_000).abs() < f32::EPSILON);
    }

    #[test]
    fn samples_within_a_second_are_dropped() {
        let mut log = ThreatLog::new();
        assert!(log.sample(0xAB, 100.0, 10_000));
        // 800ms later — inside the 1s gate.
        assert!(!log.sample(0xAB, 140.0, 10_800));
    }

    #[test]
    fn switching_target_clears_history() {
        let mut log = ThreatLog::new();
        assert!(log.sample(0xAB, 100.0, 10_000));
        // New target — the next sample is the first of a fresh log.
        assert!(log.sample(0xCD, 50.0, 12_000));
        // The old target's 100.0 baseline is gone, so there's nothing to
        // project the new target's threat against yet.
        assert!(log.delta_per_ms(60.0, 12_000, 5_000).abs() < f32::EPSILON);
    }

    #[test]
    fn delta_is_the_per_ms_rate_over_the_window() {
        let mut log = ThreatLog::new();
        assert!(log.sample(0xAB, 100.0, 10_000));
        assert!(log.sample(0xAB, 200.0, 12_000));
        // Baseline = the sample older than (now - window) = older than 8_000 →
        // the 10_000 sample (value 100). Rate = (300 - 100) / (15_000 - 10_000).
        let rate = log.delta_per_ms(300.0, 15_000, 5_000);
        assert!((rate - 200.0 / 5_000.0).abs() < f32::EPSILON);
    }
}
