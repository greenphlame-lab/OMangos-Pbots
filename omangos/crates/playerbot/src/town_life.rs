//! Town life around humans (design D24): the per-bot state the town behaviours share, the
//! per-zone channel-chatter limiter, and the registry through which a bot that has left town hands
//! itself to the population model to be logged out unseen.
//!
//! The behaviours themselves are registry modules (`behaviours/free_time/rpg*.rs`):
//!
//! | Behaviour | What it does |
//! |---|---|
//! | `rpg` (`Bt::RpgTownChore`) | the errand loop: walk to the auction house, bank, mailbox, a vendor, a trainer, a repairer or the flight master, do the business there, dwell, move on |
//! | `rpg` (`rpg_town::loiter`) | between rounds: sit for a while, emote, or just stand about |
//! | `rpg_depart` | after a few errands: mount up and ride out of town, or take a flight; once out of every human's sight the bot is [`departures::mark`]ed and the population model logs it out (a fresh face arrives in its place) |
//! | `greet_nearby_player` | wave (`/hello`) at a human walking past, sometimes with a `hello` line |
//! | `general_chatter` | General / Trade / `LookingForGroup` suggestions, at most one line per channel per zone per interval ([`chatter`]), only in a zone a human is in |
//!
//! None of it runs for a bot in a group with a human (the design-strict human-group kit): the free
//! time tree is gated on `ServesHumanGroup.not()`, and so are the chatter and the greeting.
//! Tuned by `[playerbots.town_life]` (`crate::config::toml::TownLife`).

use std::collections::HashMap;
use std::sync::OnceLock;

use parking_lot::RwLock;

/// A small deterministic random stream for one decision: seeded from the tick time, the bot and a
/// per-call-site salt, so two bots deciding in the same tick (and two decisions of one bot) are
/// independent, and a test can reproduce a draw. `splitmix64`; not cryptographic.
#[derive(Clone, Copy, Debug)]
pub struct Draws(u64);

impl Draws {
    /// A stream for `bot` at `time_ms`, distinguished by `salt`.
    #[must_use]
    pub const fn new(time_ms: u64, bot: u64, salt: u64) -> Self {
        Self(
            time_ms.wrapping_mul(0x9E37_79B1_7F4A_7C15)
                ^ bot.wrapping_mul(0xBF58_476D_1CE4_E5B9)
                ^ salt.wrapping_mul(0x94D0_49BB_1331_11EB),
        )
    }

    /// The next draw.
    pub const fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `true` with `pct` percent probability (`0` never, `100` always).
    pub fn chance(&mut self, pct: u32) -> bool {
        self.next() % 100 < u64::from(pct.min(100))
    }

    /// A value in `lo..=hi` (`lo` when `hi < lo`).
    pub fn between(&mut self, lo: u64, hi: u64) -> u64 {
        if hi <= lo {
            return lo;
        }
        lo + self.next() % (hi - lo + 1)
    }
}

/// A bot's low guid (the player guid's counter), the key the population model knows it by.
#[must_use]
pub fn low_guid(handle: u64) -> u32 {
    u32::try_from(handle & 0xFFFF_FFFF).unwrap_or(u32::MAX)
}

/// A bot leaving town, from the moment it decides until the population model logs it out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Departure {
    /// Walking to the flight master at `fm`, to fly toward `dest` (`map, x, y, z`).
    ToFlightMaster {
        /// The flight master's position.
        fm: (f32, f32, f32),
        /// Where the flight goes (`map, x, y, z`).
        dest: (u32, f32, f32, f32),
    },
    /// Riding out: the current leg's end, if one is chosen, and how many legs so far.
    RideOut {
        /// The current leg's destination.
        leg: Option<(f32, f32, f32)>,
        /// Legs ridden.
        legs: u8,
    },
    /// Out of every human's sight (or in the air); waiting since `since_ms` to be logged out.
    Gone {
        /// When it got out of sight.
        since_ms: u64,
    },
}

/// The town behaviours' per-bot memory, one record on the blackboard
/// ([`crate::engine::blackboard::Blackboard::town`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TownLifeState {
    /// Errands finished since the bot came to this town.
    pub errands_done: u32,
    /// How many errands this visit lasts before the bot leaves (rolled on the first errand).
    pub leave_after: Option<u32>,
    /// Set while the bot is leaving.
    pub departure: Option<Departure>,
    /// When the departure started (the give-up clock).
    pub departure_started_ms: u64,
    /// The current loiter (sit / stand about) ends at this time.
    pub loiter_until_ms: u64,
    /// Whether the loiter sat the bot down (so it stands up when it ends or is interrupted).
    pub sitting: bool,
    /// The errand just finished is followed by a loiter before the next one: the chore rotation
    /// holds off until the loiter starts.
    pub loiter_due: bool,
    /// When, during the current errand dwell, the bot plays its talk animation (`0` = not this
    /// dwell).
    pub dwell_talk_at_ms: u64,
}

/// The longest a departure may take before the bot gives up on it (stuck on a leg, no flight).
pub const DEPARTURE_TIMEOUT_MS: u64 = 4 * 60_000;

/// The per-channel, per-zone chatter limiter: at most one bot line per `(channel, zone)` per
/// interval, shared by every bot in the zone (process-wide, like the human-presence registry).
pub mod chatter {
    use super::{HashMap, OnceLock, RwLock};

    /// A channel the chatter posts in.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum ChatChannel {
        /// The zone's `General - <zone>`.
        General,
        /// A capital's `Trade - City`.
        Trade,
        /// `LookingForGroup`.
        Lfg,
    }

    impl ChatChannel {
        /// The configured minimum gap between two lines in one zone, milliseconds.
        #[must_use]
        pub fn interval_ms(self, cfg: &crate::config::toml::TownLife) -> u64 {
            let secs = match self {
                ChatChannel::General => cfg.general_interval_secs,
                ChatChannel::Trade => cfg.trade_interval_secs,
                ChatChannel::Lfg => cfg.lfg_interval_secs,
            };
            u64::from(secs) * 1_000
        }
    }

    type Limiter = RwLock<HashMap<(ChatChannel, u32), u64>>;

    static LAST: OnceLock<Limiter> = OnceLock::new();

    fn last() -> &'static Limiter {
        LAST.get_or_init(|| RwLock::new(HashMap::new()))
    }

    /// Whether a bot in `zone` may post in `channel` at `now_ms`: the zone's previous line there is
    /// at least `interval_ms` old (or there was none).
    #[must_use]
    pub fn may_post(channel: ChatChannel, zone: u32, now_ms: u64, interval_ms: u64) -> bool {
        last()
            .read()
            .get(&(channel, zone))
            .is_none_or(|&at| now_ms.saturating_sub(at) >= interval_ms || now_ms < at)
    }

    /// Record a line posted in `channel` in `zone` at `now_ms`.
    pub fn posted(channel: ChatChannel, zone: u32, now_ms: u64) {
        last().write().insert((channel, zone), now_ms);
    }
}

/// Bots that left town and wait, out of sight, for the population model to log them out. Written
/// by the bot's `rpg_depart` behaviour (on its map thread), read by the population snapshot (on the
/// login thread) — process-wide, keyed by low guid.
pub mod departures {
    use super::{HashMap, OnceLock, RwLock};

    static GONE: OnceLock<RwLock<HashMap<u32, u64>>> = OnceLock::new();

    fn gone() -> &'static RwLock<HashMap<u32, u64>> {
        GONE.get_or_init(|| RwLock::new(HashMap::new()))
    }

    /// Mark `bot` as gone at `now_ms` (its own clock; kept only for diagnostics).
    pub fn mark(bot: u32, now_ms: u64) {
        gone().write().insert(bot, now_ms);
    }

    /// Forget `bot`: it gave up leaving, or it was logged out.
    pub fn forget(bot: u32) {
        gone().write().remove(&bot);
    }

    /// Whether `bot` has left town and is waiting to be logged out.
    #[must_use]
    pub fn is_departed(bot: u32) -> bool {
        gone().read().contains_key(&bot)
    }
}

#[cfg(test)]
mod tests {
    use super::chatter::{ChatChannel, may_post, posted};
    use super::*;

    #[test]
    fn draws_are_reproducible_and_independent_per_bot() {
        let mut a = Draws::new(1_000, 7, 1);
        let mut b = Draws::new(1_000, 7, 1);
        let mut c = Draws::new(1_000, 8, 1);
        assert_eq!(a.next(), b.next());
        assert_ne!(Draws::new(1_000, 7, 1).next(), c.next());
        assert!((3..=7).contains(&a.between(3, 7)));
        assert_eq!(a.between(5, 5), 5);
        assert!(!a.chance(0));
        assert!(a.chance(100));
    }

    #[test]
    fn a_zone_channel_takes_one_line_per_interval() {
        // Zone ids unique to this test: the limiter is process-wide.
        let zone = 90_001;
        assert!(may_post(ChatChannel::General, zone, 10_000, 60_000));
        posted(ChatChannel::General, zone, 10_000);
        assert!(!may_post(ChatChannel::General, zone, 69_999, 60_000));
        assert!(may_post(ChatChannel::General, zone, 70_000, 60_000));
        // Per channel and per zone.
        assert!(may_post(ChatChannel::Trade, zone, 10_001, 60_000));
        assert!(may_post(ChatChannel::General, zone + 1, 10_001, 60_000));
    }

    #[test]
    fn a_departed_bot_is_known_until_forgotten() {
        departures::mark(70_001, 5);
        assert!(departures::is_departed(70_001));
        departures::forget(70_001);
        assert!(!departures::is_departed(70_001));
    }

    #[test]
    fn the_low_guid_is_the_player_counter() {
        assert_eq!(low_guid(0x0000_0000_0000_1234), 0x1234);
    }
}
