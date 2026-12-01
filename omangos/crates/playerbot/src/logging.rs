//! Playerbot log bridge.
//!
//! The bot code logs through the `log_error!` / `log_warn!` / `log_info!` / `log_debug!` macros;
//! this module is where they land. They emit `tracing` events on the `playerbot` target, so bot
//! diagnostics show up beside every other server log and are filtered with the usual `RUST_LOG`.
//!
//! ## History, because the failure mode was expensive
//!
//! This used to fan every call out through a C function pointer that the C++ side installed via
//! `playerbot_set_log_sink`. The port is all-Rust and FFI-free, so nothing ever installed one: the
//! pointer stayed null and **every macro call in the crate was silently discarded**. Nothing warned
//! about it — the module's own test asserted the no-op as if it were the intended behaviour.
//!
//! That cost real debugging time. A bot movement investigation added tracing through these macros,
//! saw no output, and read the silence as "this code path never runs" — the opposite of the truth.
//! The `[QTrace]` bot diagnostics and a `FactoryTransaction dropped without commit` warning had
//! been mute for as long as the sink was gone.
//!
//! Keep this routed at `tracing`. A logging seam that can be silently disconnected is worse than no
//! logging at all, because it lies about what the code did.

/// Severity of a bot log line, mapped onto the matching `tracing` level by [`log`].
///
/// Pick by who the line is for, not by how much you want to see it while debugging:
/// - `Error` / `Warn` — an operator should act, or something is genuinely wrong.
/// - `Info` — normal operation worth reporting once, not per bot.
/// - `Debug` — periodic aggregates and per-bot factory chatter.
/// - `Trace` — per-bot, per-tick developer diagnostics (the `[QTrace]` family). Hundreds of bots
///   ticking several times a second live here; nothing at this level belongs in a default log.
#[repr(u8)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum LogLevel {
    Error = 0,
    Warn = 1,
    Info = 2,
    Debug = 3,
    Trace = 4,
}

/// Emit `msg` at `level` on the `playerbot` tracing target.
pub fn log(level: LogLevel, message: &str) {
    match level {
        LogLevel::Error => tracing::error!(target: "playerbot", message),
        LogLevel::Warn => tracing::warn!(target: "playerbot", message),
        LogLevel::Info => tracing::info!(target: "playerbot", message),
        LogLevel::Debug => tracing::debug!(target: "playerbot", message),
        LogLevel::Trace => tracing::trace!(target: "playerbot", message),
    }
}

#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::LogLevel::Error, &format!($($arg)*)) };
}
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::LogLevel::Warn,  &format!($($arg)*)) };
}
#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::LogLevel::Info,  &format!($($arg)*)) };
}
#[macro_export]
macro_rules! log_debug {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::LogLevel::Debug, &format!($($arg)*)) };
}
#[macro_export]
macro_rules! log_trace {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::LogLevel::Trace, &format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::{LogLevel, log};
    use parking_lot::Mutex;
    use std::sync::Arc;
    use tracing::field::{Field, Visit};
    use tracing::{Event, Level, Metadata, Subscriber, span};

    /// Minimal capturing subscriber: records `(level, message)` for every event.
    ///
    /// Hand-rolled rather than pulling in `tracing-subscriber` — the crate deliberately keeps a
    /// thin dependency set, and only the event path is needed here.
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<(Level, String)>>>);

    struct MsgVisitor(String);
    impl Visit for MsgVisitor {
        /// A string-valued field arrives here, not at [`Self::record_debug`]. [`log`] passes the
        /// already-formatted line as the `message` field itself (`tracing::error!(target: …,
        /// message)`) rather than re-running it through `format_args!`, so `&str` is the shape
        /// this visitor actually sees — and it must be taken verbatim. `Visit::record_str`'s
        /// default forwards to `record_debug`, which would capture `"boom"` **with** the quotes
        /// `Debug` adds and fail every assertion below on punctuation alone.
        fn record_str(&mut self, field: &Field, value: &str) {
            if field.name() == "message" {
                self.0 = value.to_owned();
            }
        }

        /// The `format_args!` shape — what a `tracing` macro builds when the message is a format
        /// string. Kept so the visitor reads either spelling.
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.0 = format!("{value:?}");
            }
        }
    }

    impl Subscriber for Capture {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut v = MsgVisitor(String::new());
            event.record(&mut v);
            self.0.lock().push((*event.metadata().level(), v.0));
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    /// Every level must actually reach a subscriber.
    ///
    /// The regression this guards: the old FFI sink was never installed, so all four macros were
    /// silent no-ops and the module's own test asserted that silence was correct. A mute logging
    /// seam misleads whoever leans on it next.
    #[test]
    fn every_level_reaches_a_subscriber() {
        let cap = Capture::default();
        let sink = Arc::clone(&cap.0);
        tracing::subscriber::with_default(cap, || {
            log(LogLevel::Error, "boom");
            log(LogLevel::Warn, "careful");
            log(LogLevel::Info, "fyi");
            log(LogLevel::Debug, "detail");
            log(LogLevel::Trace, "noisy");
        });
        let got = sink.lock().clone();
        assert_eq!(
            got,
            vec![
                (Level::ERROR, "boom".to_owned()),
                (Level::WARN, "careful".to_owned()),
                (Level::INFO, "fyi".to_owned()),
                (Level::DEBUG, "detail".to_owned()),
                (Level::TRACE, "noisy".to_owned()),
            ],
            "a bot log line must not be silently dropped"
        );
    }

    /// The macros format their arguments and carry the right level through.
    #[test]
    fn macros_format_and_carry_their_level() {
        let cap = Capture::default();
        let sink = Arc::clone(&cap.0);
        tracing::subscriber::with_default(cap, || {
            crate::log_error!("code={}", 42);
            crate::log_debug!("x={} y={}", 1, 2);
        });
        let got = sink.lock().clone();
        assert_eq!(
            got,
            vec![
                (Level::ERROR, "code=42".to_owned()),
                (Level::DEBUG, "x=1 y=2".to_owned()),
            ]
        );
    }
}
