//! Prometheus metrics for the OMaNGOS server binaries (design: `docs/design/metrics-prometheus.md`).
//!
//! Light by default: only [`MetricsConfig`] (the `[metrics]` TOML section) is compiled, so realmd,
//! the world server, and docgen depend on this crate unconditionally and the section always parses
//! and documents. The `exporter` feature adds the actual machinery — [`install`] (the
//! `metrics-exporter-prometheus` scrape listener), [`sampler`] (the ~10 s gauge-refresh loop),
//! [`process`] (process + jemalloc runtime collectors) and [`db`] (sqlx pool gauges).
//!
//! Two invariants the pieces here enforce together:
//! - **Gauges are sampler-published only.** The exporter evicts idle *gauge* series
//!   ([`sampler::IDLE_TIMEOUT`]); a gauge written from an event chokepoint (or through a hoisted
//!   handle) on a quiet server would be evicted while still valid — and a hoisted handle keeps
//!   writing into orphaned storage forever after (metrics-rs #314/#372). Chokepoints maintain
//!   counters and plain atomics; the sampler re-publishes every gauge each tick, keeping live
//!   series alive and letting dead ones (torn-down instances) age out.
//! - **[`install`] runs before any `describe_*!` / `Collector::describe()`** — emissions before a
//!   recorder is installed are silently dropped, descriptions included.

#![warn(missing_docs)]

pub mod config;
#[cfg(feature = "exporter")]
pub mod db;
#[cfg(feature = "exporter")]
mod exporter;
#[cfg(feature = "exporter")]
pub mod process;
#[cfg(feature = "exporter")]
pub mod sampler;

pub use config::MetricsConfig;
#[cfg(feature = "exporter")]
pub use exporter::install;
