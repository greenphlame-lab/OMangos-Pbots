//! Building and installing the Prometheus exporter (its own HTTP scrape listener).

use anyhow::Context as _;
use metrics_exporter_prometheus::{Matcher, PrometheusBuilder};
use metrics_util::MetricKindMask;

use crate::MetricsConfig;
use crate::sampler::IDLE_TIMEOUT;

/// Builds and globally installs the Prometheus recorder + scrape listener on `cfg.bind`.
///
/// A no-op when `!cfg.enabled`. Must be called from within the tokio runtime (the listener and the
/// exporter's histogram-upkeep task are spawned onto it), and **before** any
/// `describe_*!`/`Collector::describe()` call — descriptions emitted before the recorder exists are
/// silently dropped.
///
/// Every duration histogram key ends in `_seconds` by convention, so the single suffix rule here
/// turns them all into real Prometheus histograms (aggregatable buckets, not rolling-window
/// summaries) with `duration_buckets` as the upper bounds. Callers with no duration histograms pass
/// `&[]` and the rule is skipped (the exporter rejects empty bucket lists).
///
/// Gauge series idle longer than [`IDLE_TIMEOUT`] are evicted — see the crate docs for why gauges
/// are then sampler-published only. Counters and histograms are exempt from the mask, so hoisted
/// handles for them stay safe.
///
/// # Errors
/// Returns an error if the bucket rule is empty-invalid, the listener cannot bind, or a recorder is
/// already installed (a second `install()` in one process).
pub fn install(cfg: &MetricsConfig, duration_buckets: &[f64]) -> anyhow::Result<()> {
    if !cfg.enabled {
        return Ok(());
    }
    let mut builder = PrometheusBuilder::new()
        .with_http_listener(cfg.bind)
        .idle_timeout(MetricKindMask::GAUGE, Some(IDLE_TIMEOUT));
    if !duration_buckets.is_empty() {
        builder = builder
            .set_buckets_for_metric(Matcher::Suffix("_seconds".to_owned()), duration_buckets)
            .context("setting the `_seconds` histogram buckets")?;
    }
    builder
        .install()
        .context("installing the Prometheus exporter")?;
    tracing::info!(bind = %cfg.bind, "Prometheus /metrics endpoint listening");
    Ok(())
}
