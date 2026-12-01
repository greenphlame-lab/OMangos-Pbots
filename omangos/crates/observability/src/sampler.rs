//! The periodic gauge sampler: the only place gauges are published from.
//!
//! Every gauge crosses the exporter through the `gauge!()` macro inside a caller-supplied refresh
//! closure run every [`PERIOD`]; event chokepoints only maintain counters and plain atomics the
//! closure reads. See the crate docs for the eviction/orphaned-handle rationale.

use std::time::Duration;

use tokio::time::MissedTickBehavior;

/// How often the sampler refreshes every gauge (and runs the runtime collectors).
pub const PERIOD: Duration = Duration::from_secs(10);

/// How long an un-refreshed gauge series survives before the exporter evicts it (so torn-down
/// instances disappear from the scrape). Held at ≥ 3× [`PERIOD`] so a single missed sampler tick
/// can never flap a live series out of the scrape.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(45);

// The eviction invariant, enforced at compile time: a 2× margin was one missed tick away from
// flapping (a 20 s timeout against a 10 s sampler), so the floor is 3×.
const _: () = assert!(
    IDLE_TIMEOUT.as_secs() >= 3 * PERIOD.as_secs(),
    "the gauge idle timeout must be at least 3x the sampler period"
);

/// Ticks every [`PERIOD`] and runs `refresh` (which publishes every gauge via `gauge!()`), until
/// `shutdown` signals — the same `watch` pattern the server tasks use. Spawn it into the binary's
/// shutdown-coordinated `JoinSet`.
///
/// Deliberately not a lending `AsyncFnMut`: a lending closure's future borrows the closure's
/// captures for an anonymous lifetime, which `tokio::spawn`'s `Send` bound cannot prove. Each tick
/// instead produces an owned future — callers clone their (cheap, handle-like) state per tick.
pub async fn run<F, Fut>(mut shutdown: tokio::sync::watch::Receiver<bool>, mut refresh: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = ()>,
{
    let mut tick = tokio::time::interval(PERIOD);
    // A delayed tick (a scrape-side stall, a busy runtime) must not burst-fire refreshes.
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => refresh().await,
            // `changed()` erring means the sender is gone — the server is tearing down either way.
            _ = shutdown.changed() => return,
        }
    }
}
