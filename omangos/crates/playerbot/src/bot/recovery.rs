//! Silvermoon (our fork): getting struggling bots back on their feet.
//!
//! Ported from the Silvermoon Brain (`playerbot/silvermoon/Recovery.cpp`, 1.6.20). On old Silvermoon
//! Cavol (level 25, Ashenvale) died 152 times in a day; on the new server's first morning Ramonia
//! (level 14, in the level 35-45 Badlands) died 108 times in 30 minutes. A bot is **struggling**
//! when either
//! - it died 5 times within an hour (the death-loop rescue), or
//! - it died 3 or more times within an hour and lost money over that hour once the repair those
//!   deaths cost is counted (about a tenth of a full repair each).
//!
//! Struggling lasts at least 2 hours (every new qualifying hour extends it). While it lasts the bot
//! fits its destinations to a level 4 below its own ([`RecoveryState::level_drop`]), and on the step
//! into struggling it drops its current destination so the travel chooser picks an easier one.
//!
//! World `PvP` avoidance: a bot killed by players twice in the same zone within 30 minutes avoids that
//! zone for an hour ([`RecoveryState::note_pvp_death`], [`RecoveryState::avoided`]): it hearths out
//! if it is still there, and the travel chooser skips destinations near where it died. Silvermoon
//! knew each destination's zone; this server's travel index does not, so "near" stands in for it
//! (within [`AVOID_RADIUS`] yards of either death).
//!
//! Not yet ported from the source: the server-wide `PvP` deaths per zone (relocation weighting and the
//! hearth's "home is a hotspot" check), and the gathering catch-up sessions.

use std::collections::VecDeque;

/// One hour, in milliseconds.
const HOUR_MS: u64 = 60 * 60 * 1000;
/// One minute, in milliseconds.
const MINUTE_MS: u64 = 60 * 1000;
/// How long struggling lasts after the last qualifying hour. Source: `strugglingUntil = now + 2 * HOUR`.
const STRUGGLE_MS: u64 = 2 * HOUR_MS;
/// Deaths within an hour that make a bot struggling on their own. Source: the death-loop rescue.
pub const DEATH_LOOP_DEATHS: usize = 5;
/// Deaths within an hour that make a bot struggling when it is also losing money.
const LOSING_DEATHS: usize = 3;
/// Money samples kept (a little over an hour). Source: `70 * MINUTE`.
const MONEY_WINDOW_MS: u64 = 70 * MINUTE_MS;
/// The money trend needs at least this much history. Source: `50 * MINUTE`.
const MONEY_MIN_SPAN_MS: u64 = 50 * MINUTE_MS;
/// Levels taken off destination fitting while struggling. Source: `SilvermoonStruggleLevelDrop`.
pub const STRUGGLE_LEVEL_DROP: u8 = 4;
/// `PvP` deaths are remembered this long. Source: `30 * MINUTE`.
const PVP_WINDOW_MS: u64 = 30 * MINUTE_MS;
/// `PvP` deaths in one zone within the window that start an avoidance. Source: `here >= 2`.
const PVP_DEATHS_TO_AVOID: usize = 2;
/// How long a zone is avoided. Source: `st.until = now + HOUR`.
const AVOID_MS: u64 = HOUR_MS;
/// Destinations this close to an avoided death spot are skipped (the stand-in for "in that zone").
pub const AVOID_RADIUS: f32 = 600.0;

/// One death to players. Source: `SilvermoonPvpState::deaths`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PvpDeath {
    at_ms: u64,
    zone: u32,
    map: u32,
    x: f32,
    y: f32,
}

/// A zone the bot avoids after dying to players there, with the spots it died at.
#[derive(Debug, Clone, PartialEq)]
pub struct Avoidance {
    /// The zone id.
    pub zone: u32,
    /// The map the deaths were on.
    pub map: u32,
    /// Where the bot died there, `(x, y)`.
    pub spots: Vec<(f32, f32)>,
    /// Server time (ms) the avoidance ends.
    pub until_ms: u64,
}

impl Avoidance {
    /// Whether `(map, x, y)` is within [`AVOID_RADIUS`] of one of the death spots.
    #[must_use]
    pub fn covers(&self, map: u32, x: f32, y: f32) -> bool {
        map == self.map
            && self
                .spots
                .iter()
                .any(|&(sx, sy)| (x - sx).powi(2) + (y - sy).powi(2) <= AVOID_RADIUS * AVOID_RADIUS)
    }
}

/// Per-bot recovery bookkeeping.
#[derive(Debug, Default, Clone)]
pub struct RecoveryState {
    /// Server times (ms) of the deaths within the last hour.
    deaths: VecDeque<u64>,
    /// `(server time ms, money)` samples, one a minute, over the last 70 minutes.
    money: VecDeque<(u64, u32)>,
    /// Server time (ms) struggling lasts until; 0 = never struggled.
    struggling_until_ms: u64,
    /// Deaths to players within the last 30 minutes.
    pvp_deaths: Vec<PvpDeath>,
    /// The zone being avoided, if any (may have expired; see [`Self::avoided`]).
    avoid: Option<Avoidance>,
}

impl RecoveryState {
    /// Records a death at `now_ms`.
    pub fn note_death(&mut self, now_ms: u64) {
        self.deaths.push_back(now_ms);
    }

    /// Records a death to players at `now_ms` in `zone`, at `(map, x, y)`. Returns `true` when this
    /// starts avoiding the zone (two such deaths there within 30 minutes, and not already avoiding
    /// it). Source: `SilvermoonNotePvpDeath`.
    pub fn note_pvp_death(&mut self, now_ms: u64, zone: u32, map: u32, x: f32, y: f32) -> bool {
        self.pvp_deaths
            .retain(|d| now_ms.saturating_sub(d.at_ms) <= PVP_WINDOW_MS);
        self.pvp_deaths.push(PvpDeath {
            at_ms: now_ms,
            zone,
            map,
            x,
            y,
        });
        let here: Vec<(f32, f32)> = self
            .pvp_deaths
            .iter()
            .filter(|d| d.zone == zone && d.map == map)
            .map(|d| (d.x, d.y))
            .collect();
        if here.len() < PVP_DEATHS_TO_AVOID {
            return false;
        }
        if let Some(avoid) = self
            .avoid
            .as_mut()
            .filter(|a| a.zone == zone && now_ms < a.until_ms)
        {
            avoid.spots = here;
            return false;
        }
        self.avoid = Some(Avoidance {
            zone,
            map,
            spots: here,
            until_ms: now_ms.saturating_add(AVOID_MS),
        });
        true
    }

    /// Avoid `zone` around `(map, x, y)` for [`AVOID_MS`] (1 hour) after a death-loop rescue so
    /// the quest/travel picker does not send the bot straight back into the zone it was rescued
    /// from.
    pub fn avoid_zone_for_rescue(&mut self, now_ms: u64, zone: u32, map: u32, x: f32, y: f32) {
        self.avoid = Some(Avoidance {
            zone,
            map,
            spots: vec![(x, y)],
            until_ms: now_ms.saturating_add(AVOID_MS),
        });
    }

    /// The zone avoided at `now_ms`, if any. Source: `SilvermoonAvoidedZone`.
    #[must_use]
    pub fn avoided(&self, now_ms: u64) -> Option<&Avoidance> {
        self.avoid.as_ref().filter(|a| now_ms < a.until_ms)
    }

    /// Whether the bot is struggling at `now_ms`.
    #[must_use]
    pub fn struggling(&self, now_ms: u64) -> bool {
        now_ms < self.struggling_until_ms
    }

    /// Levels to take off when fitting destinations to this bot (0 unless struggling).
    #[must_use]
    pub fn level_drop(&self, now_ms: u64) -> u8 {
        if self.struggling(now_ms) {
            STRUGGLE_LEVEL_DROP
        } else {
            0
        }
    }

    /// Forgets the deaths counted so far (struggling stays as it is): the death-loop rescue has
    /// moved the bot, and the next rescue needs five fresh deaths. Source: `SilvermoonClearDeaths`.
    pub fn clear_deaths(&mut self) {
        self.deaths.clear();
    }

    /// Deaths within the last hour, as of the last [`Self::tick`].
    #[must_use]
    pub fn deaths_last_hour(&self) -> usize {
        self.deaths.len()
    }

    /// Updates the windows and the struggling flag. `repair_reserve` is the bot's full-repair bill.
    /// Returns `true` on the step into struggling (it was not struggling before this call).
    pub fn tick(&mut self, now_ms: u64, money: u32, repair_reserve: u32) -> bool {
        while self
            .deaths
            .front()
            .is_some_and(|&at| now_ms.saturating_sub(at) > HOUR_MS)
        {
            self.deaths.pop_front();
        }
        if self
            .money
            .back()
            .is_none_or(|&(at, _)| now_ms.saturating_sub(at) >= MINUTE_MS)
        {
            self.money.push_back((now_ms, money));
            while self.money.len() > 1
                && self
                    .money
                    .front()
                    .is_some_and(|&(at, _)| now_ms.saturating_sub(at) > MONEY_WINDOW_MS)
            {
                self.money.pop_front();
            }
        }
        let deaths = self.deaths.len();
        let death_loop = deaths >= DEATH_LOOP_DEATHS;
        let losing = deaths >= LOSING_DEATHS
            && self.money.front().is_some_and(|&(at, first)| {
                if now_ms.saturating_sub(at) < MONEY_MIN_SPAN_MS {
                    return false;
                }
                // Each death costs about 10% durability on everything: that much repair is owed.
                let owed =
                    i64::try_from(deaths).unwrap_or(i64::MAX) * i64::from(repair_reserve) / 10;
                i64::from(money) - i64::from(first) - owed < 0
            });
        if !(death_loop || losing) {
            return false;
        }
        let started = !self.struggling(now_ms);
        self.struggling_until_ms = now_ms.saturating_add(STRUGGLE_MS);
        started
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_pvp_deaths_in_a_zone_avoid_it_for_an_hour() {
        let mut state = RecoveryState::default();
        assert!(!state.note_pvp_death(0, 331, 1, 100.0, 100.0));
        assert!(state.avoided(0).is_none());
        assert!(state.note_pvp_death(10 * MINUTE_MS, 331, 1, 150.0, 100.0));
        let avoid = state.avoided(11 * MINUTE_MS).expect("avoiding");
        assert_eq!(avoid.zone, 331);
        assert!(avoid.covers(1, 600.0, 100.0));
        assert!(!avoid.covers(1, 2000.0, 100.0));
        assert!(!avoid.covers(0, 100.0, 100.0));
        assert!(state.avoided(10 * MINUTE_MS + HOUR_MS).is_none());
    }

    #[test]
    fn death_loop_rescue_avoids_the_rescued_zone_for_an_hour() {
        let mut state = RecoveryState::default();
        state.avoid_zone_for_rescue(1_000, 33, 0, -13_500.0, -200.0);
        let avoid = state.avoided(1_000 + MINUTE_MS).expect("avoiding");
        assert_eq!(avoid.zone, 33);
        assert!(avoid.covers(0, -13_400.0, -200.0));
        assert!(!avoid.covers(0, -8_000.0, -200.0));
        assert!(state.avoided(1_000 + HOUR_MS).is_none());
    }

    #[test]
    fn pvp_deaths_in_different_zones_or_far_apart_in_time_do_not() {
        let mut state = RecoveryState::default();
        assert!(!state.note_pvp_death(0, 331, 1, 0.0, 0.0));
        assert!(!state.note_pvp_death(MINUTE_MS, 17, 1, 0.0, 0.0));
        assert!(!state.note_pvp_death(40 * MINUTE_MS, 331, 1, 0.0, 0.0));
        assert!(state.avoided(40 * MINUTE_MS).is_none());
    }

    #[test]
    fn five_deaths_in_an_hour_is_a_death_loop() {
        let mut state = RecoveryState::default();
        for i in 0..4 {
            state.note_death(i * MINUTE_MS);
            assert!(!state.tick(i * MINUTE_MS, 100, 0));
        }
        state.note_death(4 * MINUTE_MS);
        assert!(
            state.tick(4 * MINUTE_MS, 100, 0),
            "the fifth death starts struggling"
        );
        assert!(state.struggling(4 * MINUTE_MS + HOUR_MS));
        assert_eq!(state.level_drop(5 * MINUTE_MS), STRUGGLE_LEVEL_DROP);
        // a sixth death extends it but is not a new start
        state.note_death(6 * MINUTE_MS);
        assert!(!state.tick(6 * MINUTE_MS, 100, 0));
        assert!(!state.struggling(6 * MINUTE_MS + STRUGGLE_MS));
        assert_eq!(state.level_drop(6 * MINUTE_MS + STRUGGLE_MS), 0);
    }

    #[test]
    fn deaths_spread_over_more_than_an_hour_do_not_count() {
        let mut state = RecoveryState::default();
        for i in 0..5 {
            let at = i * 20 * MINUTE_MS;
            state.note_death(at);
            assert!(!state.tick(at, 100, 0), "death {i}");
        }
        assert!(state.deaths_last_hour() <= 4);
    }

    #[test]
    fn three_deaths_while_losing_money_is_struggling() {
        let mut state = RecoveryState::default();
        let mut now = 0;
        // an hour of samples, money falling from 1000 to 400
        while now <= 55 * MINUTE_MS {
            let money = 1000 - u32::try_from(now / MINUTE_MS).unwrap_or(0) * 10;
            assert!(!state.tick(now, money, 200));
            now += MINUTE_MS;
        }
        for _ in 0..3 {
            state.note_death(now);
        }
        assert!(state.tick(now, 400, 200));
    }

    #[test]
    fn three_deaths_while_earning_is_not_struggling() {
        let mut state = RecoveryState::default();
        let mut now = 0;
        while now <= 55 * MINUTE_MS {
            let money = 1000 + u32::try_from(now / MINUTE_MS).unwrap_or(0) * 10;
            state.tick(now, money, 200);
            now += MINUTE_MS;
        }
        for _ in 0..3 {
            state.note_death(now);
        }
        // earned 560 against 3 deaths owing 60 of repair
        assert!(!state.tick(now, 1560, 200));
    }
}
