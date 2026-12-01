//! Process + jemalloc runtime gauges, collected by the sampler.
//!
//! Neither source is push-based: `metrics_process::Collector` only emits when `collect()` is
//! called, and jemalloc's `stats.*` counters only refresh when the stats epoch is advanced. The
//! sampler drives both each tick through [`RuntimeCollector::collect`].

use metrics::gauge;
use tikv_jemalloc_ctl::{epoch, epoch_mib, stats};

/// The hoisted jemalloc MIBs (pre-resolved mallctl keys), looked up once at construction so the
/// per-tick reads skip the name-to-MIB translation.
struct JemallocMibs {
    epoch: epoch_mib,
    allocated: stats::allocated_mib,
    resident: stats::resident_mib,
    mapped: stats::mapped_mib,
    retained: stats::retained_mib,
}

impl JemallocMibs {
    /// Resolves the MIBs, or `None` when jemalloc is not this process's allocator (e.g. a
    /// `dhat-heap` profiling build) — the jemalloc gauges are then simply absent from the scrape.
    fn resolve() -> Option<Self> {
        let mibs = (|| {
            Ok::<_, tikv_jemalloc_ctl::Error>(Self {
                epoch: epoch::mib()?,
                allocated: stats::allocated::mib()?,
                resident: stats::resident::mib()?,
                mapped: stats::mapped::mib()?,
                retained: stats::retained::mib()?,
            })
        })();
        match mibs {
            Ok(mibs) => Some(mibs),
            Err(err) => {
                tracing::warn!(
                    ?err,
                    "jemalloc stats unavailable; jemalloc_* gauges disabled"
                );
                None
            }
        }
    }

    /// Advances the stats epoch (jemalloc caches `stats.*`; they only move on advance) and
    /// publishes the four byte gauges.
    fn collect(&self) {
        if let Err(err) = self.epoch.advance() {
            tracing::warn!(
                ?err,
                "jemalloc epoch advance failed; skipping jemalloc gauges"
            );
            return;
        }
        record_bytes("jemalloc_allocated_bytes", self.allocated.read());
        record_bytes("jemalloc_resident_bytes", self.resident.read());
        record_bytes("jemalloc_mapped_bytes", self.mapped.read());
        record_bytes("jemalloc_retained_bytes", self.retained.read());
    }
}

/// Publishes one jemalloc byte counter as a gauge; a failed read just skips the gauge this tick.
#[expect(
    clippy::cast_precision_loss,
    reason = "byte counts stay far below f64's 2^53 exact-integer limit"
)]
fn record_bytes(name: &'static str, read: Result<usize, tikv_jemalloc_ctl::Error>) {
    if let Ok(bytes) = read {
        gauge!(name).set(bytes as f64);
    }
}

/// The per-process runtime collectors: `process_*` (CPU, RSS, fds, start time — via
/// `metrics-process`) and `jemalloc_*` (allocator byte counts).
///
/// Construct **after** [`install`](crate::install) — the constructor registers the `process_*`
/// metric descriptions, which a missing recorder would silently drop — then hand it to the sampler
/// and call [`collect`](Self::collect) each tick.
///
/// Ops note: `process_resident_memory_bytes` (procfs) and `jemalloc_resident_bytes` (allocator
/// internals) legitimately disagree — the former counts every mapping (code, stacks, file-backed
/// pages), the latter only jemalloc's own arenas.
pub struct RuntimeCollector {
    process: metrics_process::Collector,
    jemalloc: Option<JemallocMibs>,
}

impl RuntimeCollector {
    /// Builds the collector and registers the `process_*` descriptions (recorder required — see the
    /// type docs).
    #[must_use]
    pub fn new() -> Self {
        let process = metrics_process::Collector::default();
        process.describe();
        Self {
            process,
            jemalloc: JemallocMibs::resolve(),
        }
    }

    /// Publishes every runtime gauge: one `metrics-process` snapshot plus the jemalloc epoch
    /// advance + reads.
    pub fn collect(&self) {
        self.process.collect();
        if let Some(jemalloc) = &self.jemalloc {
            jemalloc.collect();
        }
    }
}

impl Default for RuntimeCollector {
    fn default() -> Self {
        Self::new()
    }
}
