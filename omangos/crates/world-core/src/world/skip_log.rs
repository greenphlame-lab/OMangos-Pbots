//! Per-map "logged once" dedup sets, extracted from [`MapState`](super::MapState).
//!
//! The warn-once diagnostic sets that keep an unported/unimplemented item from spamming the log every
//! time it is hit on this map — one per subsystem (script commands, dummy-effect spells, `EventAI`
//! action kinds) — grouped into one owned sub-struct. Pure data grouping; the logging call-sites stay
//! on `MapState`. Byte-identical — the fields and their docs move verbatim.

use std::collections::HashSet;

/// A map's warn-once dedup sets (diagnostic; never affects behaviour beyond suppressing repeat logs).
#[derive(Default)]
pub(crate) struct SkipLog {
    /// Script commands already logged as unported (once per map).
    pub(crate) script: HashSet<u32>,
    /// Dummy-effect spells already logged as unscripted (once per map).
    pub(crate) dummy: HashSet<u32>,
    /// `EventAI` action kinds already reported as unimplemented (log once per map).
    pub(crate) ai: HashSet<u8>,
}
