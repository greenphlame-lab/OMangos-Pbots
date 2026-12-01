//! Per-map-task tick-latency metrics.
//!
//! A lightweight, always-on signal of how long a map task spends in its two synchronous hot loops —
//! the world tick (`MapState::tick`) and the bot tick (`BotHost::tick_bots`). It gives performance
//! work a durable before/after number that isn't a flamegraph, and doubles as operational
//! observability (a map whose tick p99 climbs is a map in trouble).
//!
//! The histograms are owned by the map task's loop — single owner, no shared state, no locks — and
//! recorded inline on each tick. Percentiles are logged at a fixed cadence and the window is then
//! reset, so each line describes the latency distribution since the previous line.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use hdrhistogram::Histogram;

/// How often to log the rolling tick-latency distribution per map task.
const REPORT_INTERVAL: Duration = Duration::from_secs(30);

/// Smoothing factor for the world-tick-diff EWMA. At the 500 ms world-tick cadence (`TICK_INTERVAL`)
/// a value of `0.2` gives a time constant of ~5 samples ≈ 2.5 s, so the published average tracks
/// recent server load the way MaNGOS's `sWorld.GetAverageDiff()` averages over its update window.
const DIFF_EWMA_ALPHA: f32 = 0.2;

/// A process-wide, lock-free meter of world-tick latency — the faithful analog of MaNGOS's
/// `sWorld.GetAverageDiff()` / `GetMaxDiff()`. Every map task records its synchronous world-tick
/// duration here; the playerbot population manager reads the smoothed average to drive its activity
/// PID, and the `_diff` console command reads it for an observability line.
///
/// Lock-free by construction: writers (the map tasks) only ever bump independent atomics — the EWMA
/// via a short compare-exchange loop, the high-water max via `fetch_max`, the last sample via a
/// store. Reads are non-destructive, so the PID loop and the console command never steal each
/// other's window. This is concurrency-ladder option 2/4 (shared, written by many + read by few),
/// but every update is an independent atomic op, so no `Mutex` is warranted — the canonical metrics
/// pattern, not a borrow-checker cop-out.
#[derive(Debug)]
pub struct WorldDiffMeter {
    /// Last recorded tick duration, in whole microseconds.
    current_us: AtomicU32,
    /// EWMA of tick duration, in microseconds, stored as `f32` bits (fractional smoothing).
    average_us_bits: AtomicU32,
    /// High-water mark of tick duration since start, in whole microseconds.
    max_us: AtomicU32,
}

impl Default for WorldDiffMeter {
    fn default() -> Self {
        Self::new()
    }
}

/// A non-destructive snapshot of [`WorldDiffMeter`], in milliseconds. Mirrors the three values the
/// legacy C++ `ScaleBotActivity`/`_diff` command pulled from `sWorld`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct WorldTickDiff {
    /// The most recent single world-tick duration.
    pub current_ms: f32,
    /// The smoothed (EWMA) world-tick duration — the value the activity PID consumes.
    pub average_ms: f32,
    /// The worst world-tick duration observed since start.
    pub max_ms: f32,
}

impl WorldDiffMeter {
    /// An empty meter (all readings zero until the first [`record`](Self::record)).
    #[must_use]
    pub fn new() -> Self {
        Self {
            current_us: AtomicU32::new(0),
            average_us_bits: AtomicU32::new(0),
            max_us: AtomicU32::new(0),
        }
    }

    /// Records one world-tick duration, folding it into the EWMA and the high-water max.
    pub fn record(&self, elapsed: Duration) {
        let micros = u32::try_from(elapsed.as_micros()).unwrap_or(u32::MAX);
        self.current_us.store(micros, Ordering::Relaxed);
        self.max_us.fetch_max(micros, Ordering::Relaxed);
        let sample = us_u32_to_f32(micros);
        // EWMA via CAS: avg += alpha * (sample - avg). Contention is light (a few map tasks at 2
        // ticks/sec each), so the loop almost never spins.
        let mut prev = self.average_us_bits.load(Ordering::Relaxed);
        loop {
            // A zero EWMA means "no samples yet" — seed it with the first sample so the average
            // doesn't crawl up from zero over the first few ticks.
            let next = if prev == 0 {
                sample
            } else {
                let prev_f = f32::from_bits(prev);
                prev_f + DIFF_EWMA_ALPHA * (sample - prev_f)
            };
            match self.average_us_bits.compare_exchange_weak(
                prev,
                next.to_bits(),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => prev = observed,
            }
        }
    }

    /// A non-destructive snapshot in milliseconds.
    #[must_use]
    pub fn sample(&self) -> WorldTickDiff {
        WorldTickDiff {
            current_ms: us_u32_to_f32(self.current_us.load(Ordering::Relaxed)) / 1000.0,
            average_ms: f32::from_bits(self.average_us_bits.load(Ordering::Relaxed)) / 1000.0,
            max_ms: us_u32_to_f32(self.max_us.load(Ordering::Relaxed)) / 1000.0,
        }
    }
}

/// Converts whole microseconds to `f32`. Tick durations are clamped to the 10 s histogram ceiling
/// elsewhere and never exceed a few million µs, well under `f32`'s 2^24 exact-integer limit.
#[expect(
    clippy::cast_precision_loss,
    reason = "microsecond tick durations are far below f32's 2^24 exact-integer limit"
)]
fn us_u32_to_f32(micros: u32) -> f32 {
    micros as f32
}

/// Rolling microsecond-latency histograms for one map task's world tick and bot tick.
pub struct TickMetrics {
    map_id: u32,
    instance_id: u32,
    world: Histogram<u64>,
    bot: Histogram<u64>,
    /// The 20 Hz locomotion loop (`update_motion`): `MoveSpline` advance + follow/chase re-aim,
    /// decoupled from the 500 ms world tick so movement tracks at a fine cadence.
    movement: Histogram<u64>,
    last_report: Instant,
}

impl TickMetrics {
    /// Builds empty histograms covering 1 µs‥10 s at three significant figures. The bounds are fixed
    /// constants, so construction is infallible — an outlier tick is clamped to the ceiling by
    /// [`Self::record`] rather than lost.
    #[must_use]
    #[expect(
        clippy::missing_panics_doc,
        reason = "the bounds are valid constant literals, so the expect is unreachable"
    )]
    pub fn new(map_id: u32, instance_id: u32, now: Instant) -> Self {
        // `new_with_bounds(low, high, sigfig)` only errors on invalid bounds/sigfig; these literals
        // are valid (1 ≤ 10_000_000, sigfig 3 ∈ 0..=5).
        let make = || {
            Histogram::<u64>::new_with_bounds(1, 10_000_000, 3)
                .expect("1µs‥10s @ 3 sig figs are valid hdrhistogram bounds")
        };
        Self {
            map_id,
            instance_id,
            world: make(),
            bot: make(),
            movement: make(),
            last_report: now,
        }
    }

    /// Records one world-tick duration.
    pub fn record_world(&mut self, elapsed: Duration) {
        Self::record(&mut self.world, elapsed);
    }

    /// Records one bot-tick duration.
    pub fn record_bot(&mut self, elapsed: Duration) {
        Self::record(&mut self.bot, elapsed);
    }

    /// Records one locomotion-loop (`update_motion`) duration.
    pub fn record_movement(&mut self, elapsed: Duration) {
        Self::record(&mut self.movement, elapsed);
    }

    /// A non-destructive read of the world-tick latency `(p50, p99, max)` in milliseconds for the
    /// current window. Unlike [`maybe_report`](Self::maybe_report) it leaves the histogram intact, so
    /// the inspection `MapDetail` can sample it between the 30 s report lines. An empty window reads
    /// as zeros.
    #[cfg(feature = "inspect")]
    #[must_use]
    pub fn world_percentiles_ms(&self) -> (f64, f64, f64) {
        (
            us_to_ms(self.world.value_at_quantile(0.50)),
            us_to_ms(self.world.value_at_quantile(0.99)),
            us_to_ms(self.world.max()),
        )
    }

    /// Records `elapsed` (in microseconds) into `hist`, clamping outliers to the histogram ceiling
    /// instead of erroring — a 12 s GC pause should still count as "very slow", not vanish.
    fn record(hist: &mut Histogram<u64>, elapsed: Duration) {
        let micros = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
        hist.saturating_record(micros);
    }

    /// If at least [`REPORT_INTERVAL`] has passed, logs p50/p99/max (ms) and the sample count for
    /// both ticks, then clears the histograms to start a fresh window. Cheap to call every loop
    /// iteration — it only reads a clock until the interval elapses.
    pub fn maybe_report(&mut self, now: Instant) {
        if now.duration_since(self.last_report) < REPORT_INTERVAL {
            return;
        }
        // Skip an empty window (e.g. a map with no bots) on whichever histogram has no samples.
        if !self.world.is_empty() {
            tracing::info!(
                map_id = self.map_id,
                instance_id = self.instance_id,
                count = self.world.len(),
                p50_ms = us_to_ms(self.world.value_at_quantile(0.50)),
                p99_ms = us_to_ms(self.world.value_at_quantile(0.99)),
                max_ms = us_to_ms(self.world.max()),
                "world tick latency",
            );
        }
        if !self.bot.is_empty() {
            tracing::info!(
                map_id = self.map_id,
                instance_id = self.instance_id,
                count = self.bot.len(),
                p50_ms = us_to_ms(self.bot.value_at_quantile(0.50)),
                p99_ms = us_to_ms(self.bot.value_at_quantile(0.99)),
                max_ms = us_to_ms(self.bot.max()),
                "bot tick latency",
            );
        }
        if !self.movement.is_empty() {
            tracing::info!(
                map_id = self.map_id,
                instance_id = self.instance_id,
                count = self.movement.len(),
                p50_ms = us_to_ms(self.movement.value_at_quantile(0.50)),
                p99_ms = us_to_ms(self.movement.value_at_quantile(0.99)),
                max_ms = us_to_ms(self.movement.max()),
                "movement loop latency",
            );
        }
        self.world.clear();
        self.bot.clear();
        self.movement.clear();
        self.last_report = now;
    }
}

/// Converts a stored microsecond bucket value to milliseconds for reporting, keeping sub-millisecond
/// resolution that an integer-ms log line would round away (a 100 µs tick reads as `0.1`, not `0`).
#[expect(
    clippy::cast_precision_loss,
    reason = "values are clamped to the 10 s (10_000_000 µs) histogram ceiling, far below f64's 2^53 \
              exact-integer limit, so the conversion is lossless"
)]
fn us_to_ms(micros: u64) -> f64 {
    micros as f64 / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_track_recorded_durations() {
        // Arrange
        let mut metrics = TickMetrics::new(0, 0, Instant::now());

        // Act: 90 fast ticks and 10 slow ones, so the slow value lands inside the p99 tail.
        for _ in 0..90 {
            metrics.record_world(Duration::from_micros(100));
        }
        for _ in 0..10 {
            metrics.record_world(Duration::from_millis(5));
        }

        // Assert: the median sits at the fast value, the tail reflects the slow value (within the
        // histogram's 3-sig-fig equivalence band around 5_000 µs).
        assert_eq!(metrics.world.value_at_quantile(0.50), 100);
        assert!(
            (4_950..=5_050).contains(&metrics.world.value_at_quantile(0.99)),
            "p99 was {}",
            metrics.world.value_at_quantile(0.99),
        );
        assert_eq!(metrics.world.len(), 100);
    }

    #[test]
    fn outliers_clamp_to_the_ceiling_instead_of_being_dropped() {
        // Arrange
        let mut metrics = TickMetrics::new(0, 0, Instant::now());

        // Act: a tick far beyond the 10 s ceiling.
        metrics.record_world(Duration::from_mins(1));

        // Assert: it is recorded (clamped near the ceiling), not lost.
        assert_eq!(metrics.world.len(), 1);
        assert!(
            metrics.world.max() >= 9_000_000,
            "max was {}",
            metrics.world.max()
        );
    }

    #[test]
    fn diff_meter_seeds_average_from_the_first_sample() {
        // Arrange
        let meter = WorldDiffMeter::new();

        // Act
        meter.record(Duration::from_millis(5));

        // Assert: the average is the first sample, not a fraction of it crawling up from zero.
        let sample = meter.sample();
        assert!(
            (sample.average_ms - 5.0).abs() < 1e-3,
            "average was {}",
            sample.average_ms
        );
        assert!((sample.current_ms - 5.0).abs() < 1e-3);
    }

    #[test]
    fn diff_meter_average_converges_toward_a_steady_load() {
        // Arrange
        let meter = WorldDiffMeter::new();

        // Act: a steady stream of 10 ms ticks.
        for _ in 0..50 {
            meter.record(Duration::from_millis(10));
        }

        // Assert: the EWMA has converged on the steady value.
        let sample = meter.sample();
        assert!(
            (sample.average_ms - 10.0).abs() < 0.1,
            "average was {}",
            sample.average_ms
        );
    }

    #[test]
    fn diff_meter_max_is_the_high_water_mark() {
        // Arrange
        let meter = WorldDiffMeter::new();

        // Act
        meter.record(Duration::from_millis(1));
        meter.record(Duration::from_millis(9));
        meter.record(Duration::from_millis(2));

        // Assert: max keeps the worst tick even after a faster one follows.
        let sample = meter.sample();
        assert!(
            (sample.max_ms - 9.0).abs() < 1e-3,
            "max was {}",
            sample.max_ms
        );
    }

    #[test]
    fn diff_meter_sample_is_non_destructive() {
        // Arrange
        let meter = WorldDiffMeter::new();
        meter.record(Duration::from_millis(7));

        // Act: two reads with no intervening record.
        let first = meter.sample();
        let second = meter.sample();

        // Assert: reading does not reset the window, so the PID loop and console never steal it.
        assert_eq!(first, second);
    }
}
