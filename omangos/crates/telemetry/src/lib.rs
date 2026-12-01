//! Process-wide logging setup shared by the OMaNGOS server binaries (realmd, world, portal).
//!
//! [`init`] installs a `tracing` subscriber whose *format* is chosen at runtime: human-readable text
//! for local development, or single-line JSON when `LOG_FORMAT=json`. The JSON form is meant for
//! container deployments where a shipper (Loki/Promtail/Alloy) parses the fields for Grafana —
//! `flatten_event` lifts the event's own fields to the top level so they are queryable in `LogQL`
//! without reaching into a nested object. Verbosity always follows `RUST_LOG`.

#![warn(missing_docs)]

use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::*;

/// Installs the global `tracing` subscriber for a server binary. Call once, early in `main`.
///
/// Environment:
/// - `RUST_LOG` — [`EnvFilter`] directives (e.g. `info`, `warn,portal=debug`). Defaults to `info`
///   when unset or unparseable, matching the other daemons.
/// - `LOG_FORMAT` — `json` selects structured JSON output for Grafana/Loki; anything else, or unset,
///   selects the human-readable text format used in local development.
///
/// # Panics
/// Panics if a global subscriber is already installed.
pub fn init() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let registry = tracing_subscriber::registry().with(filter);

    if json_format() {
        registry
            .with(
                tracing_subscriber::fmt::layer()
                    .json()
                    .flatten_event(true) // top-level JSON fields — easier LogQL
                    .with_current_span(true) // carry the active span's fields onto each event
                    .with_span_list(false)
                    .with_target(true),
            )
            .init();
    } else {
        registry.with(tracing_subscriber::fmt::layer()).init();
    }
}

/// Whether `LOG_FORMAT` requests JSON output (case-insensitive).
fn json_format() -> bool {
    std::env::var("LOG_FORMAT").is_ok_and(|v| v.eq_ignore_ascii_case("json"))
}
