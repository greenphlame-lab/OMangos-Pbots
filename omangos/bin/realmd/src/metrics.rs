//! Prometheus instrumentation helpers (feature `metrics`).
//!
//! The connection/outcome chokepoints in `server.rs` call in here to bump counters and the
//! session atomic. No gauge is set from those chokepoints: the exporter evicts idle gauge series,
//! so the binary's ~10 s sampler reads [`active_sessions`] and publishes the
//! `realmd_sessions_active` gauge via the `gauge!()` macro instead. See
//! `docs/design/metrics-prometheus.md`.

use std::sync::atomic::{AtomicU32, Ordering};

/// Auth connections currently alive (accepted, not yet dropped).
static ACTIVE_SESSIONS: AtomicU32 = AtomicU32::new(0);

/// RAII guard for one accepted auth connection: bumps `realmd_connections_total` and the
/// active-session atomic on accept, decrements on drop. Held for the connection task's whole
/// lifetime, so every exit path — clean, error, handshake timeout, panic unwind — is covered and
/// the count cannot drift.
pub(crate) struct SessionGuard(());

impl SessionGuard {
    /// Registers one accepted connection.
    pub(crate) fn accept() -> Self {
        metrics::counter!("realmd_connections_total").increment(1);
        ACTIVE_SESSIONS.fetch_add(1, Ordering::Relaxed);
        Self(())
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        ACTIVE_SESSIONS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The current live-connection count, read by the binary's sampler and published as the
/// `realmd_sessions_active` gauge.
#[must_use]
pub fn active_sessions() -> u32 {
    ACTIVE_SESSIONS.load(Ordering::Relaxed)
}

/// Bumps `realmd_login_attempts_total{result}`. The label is the **internal** outcome, not the
/// wire code — on the wire a wrong password deliberately reuses the unknown-account code (client
/// lockout avoidance, faithful to upstream), but the proof-verify site knows the difference.
pub(crate) fn record_login_attempt(result: &'static str) {
    metrics::counter!("realmd_login_attempts_total", "result" => result).increment(1);
}
