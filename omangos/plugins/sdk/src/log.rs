//! Leveled logging to the **server** log.
//!
//! Each call forwards to the host, which writes one `tracing` line at the matching level, tagged
//! with this plugin's name (`plugin="<name>"`) on the `wasm_host::host` target — so it appears in
//! the server's stdout exactly like the engine's own logs and obeys the server's `RUST_LOG`.
//!
//! ```ignore
//! use mangos_plugin_sdk::prelude::*;
//! log::info("a player logged in");
//! log::warn(&format!("unexpected level {level}"));
//! ```

use crate::mangos::scripting::host::{self, LogLevel};

/// Logs `msg` at the given [`LogLevel`]. The leveled shorthands ([`info`], [`warn`], …) are the
/// usual way in; reach for this only when the level is itself a value.
pub fn at(level: LogLevel, msg: &str) {
    host::log(level, msg);
}

/// Logs at `trace` — the firehose: per-tick or per-call detail.
pub fn trace(msg: &str) {
    host::log(LogLevel::Trace, msg);
}

/// Logs at `debug` — useful while developing the plugin.
pub fn debug(msg: &str) {
    host::log(LogLevel::Debug, msg);
}

/// Logs at `info` — a significant, expected event.
pub fn info(msg: &str) {
    host::log(LogLevel::Info, msg);
}

/// Logs at `warn` — degraded but handled.
pub fn warn(msg: &str) {
    host::log(LogLevel::Warn, msg);
}

/// Logs at `error` — something the operator should look at.
pub fn error(msg: &str) {
    host::log(LogLevel::Error, msg);
}
