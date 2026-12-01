//! The `[metrics]` config section, shared by both server binaries.
//!
//! Always compiled (no feature gate) so the section parses, serializes, and appears in the
//! docgen-generated example TOMLs whether or not the binary was built with its `metrics` feature.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// The Prometheus `/metrics` endpoint (`[metrics]`) settings.
///
/// The exporter is only ever compiled in when the server is built with the opt-in `metrics` cargo
/// feature; this section is inert (parsed but unused) without it. When compiled in and enabled, the
/// endpoint serves the standard Prometheus text format on `bind` for a Prometheus server to scrape.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct MetricsConfig {
    /// Serve the Prometheus `/metrics` endpoint. Default `false`. Requires a binary built with
    /// `--features metrics`; without that feature this setting is inert.
    pub enabled: bool,
    /// `host:port` the metrics endpoint listens on (realmd `0.0.0.0:9101`, world `0.0.0.0:9102`).
    ///
    /// The endpoint is **unauthenticated** and binds all interfaces by default — restrict it with a
    /// firewall (or bind loopback and scrape through a tunnel/reverse proxy). See `docs/metrics.md`.
    pub bind: SocketAddr,
}

impl MetricsConfig {
    /// A disabled section with the given per-binary default `bind` — what each server's config
    /// `Default` seeds (realmd `:9101`, world `:9102`; the 9100-block Prometheus port convention).
    #[must_use]
    pub const fn disabled(bind: SocketAddr) -> Self {
        Self {
            enabled: false,
            bind,
        }
    }
}

/// The serde fallback when a config omits `[metrics]` entirely: disabled, on the 9100-block base
/// port. Each binary's own config `Default` overrides the bind with its assigned port.
impl Default for MetricsConfig {
    fn default() -> Self {
        Self::disabled(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 9100))
    }
}
