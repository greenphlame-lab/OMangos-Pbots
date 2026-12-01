//! Per-map weather state, extracted from [`MapState`](super::MapState).
//!
//! Groups the two weather fields that lived flat on `MapState` — the read-only shared per-zone
//! chance table and the live per-zone weather objects — into one owned sub-struct, and moves the
//! weather *state* logic (lazy zone creation, the forced set, and the timer roll) onto it. The map
//! task still owns this state directly (no locking, no sharing beyond the pre-existing `Arc` around
//! the read-only chance table). The packet I/O and empty-zone pruning stay on `MapState` (they need
//! the session list) as thin orchestrators that call these methods and broadcast the returned
//! packet — the facade pattern, so the sub-struct never reaches into the map. Byte-identical to the
//! former `impl MapState` weather methods.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::time::Instant;

use crate::weather;

/// How often each populated zone re-rolls its weather. upstream:
/// `CONFIG_UINT32_INTERVAL_CHANGEWEATHER` (10 minutes default).
/// The shipped `ChangeWeatherInterval` (10 minutes). Only a `WeatherState` built without a config
/// uses it; the running server passes its configured value in.
const DEFAULT_WEATHER_CHANGE_INTERVAL: std::time::Duration = std::time::Duration::from_mins(10);

/// A map's live weather: the shared season-chance table plus each populated zone's current weather
/// and next-roll time.
pub(crate) struct WeatherState {
    /// Static per-zone weather season chances, shared read-only across maps. upstream: `WeatherMgr`.
    store: Arc<weather::WeatherChancesStore>,
    /// The live weather of each populated zone on this map, with its next-roll time. upstream:
    /// `WeatherSystem`'s per-zone `Weather` objects.
    zones: HashMap<u32, (weather::WeatherZone, Instant)>,
    /// How long a zone holds its weather before rolling again (`ChangeWeatherInterval`).
    /// upstream: `Weather::Weather`'s `m_timer.SetInterval(CONFIG_UINT32_INTERVAL_CHANGEWEATHER)`.
    change_interval: std::time::Duration,
}

impl WeatherState {
    /// Builds the weather state around the shared chance table. Zones are created lazily on first
    /// player entry / set.
    pub(crate) fn new(store: Arc<weather::WeatherChancesStore>) -> Self {
        Self {
            store,
            zones: HashMap::new(),
            change_interval: DEFAULT_WEATHER_CHANGE_INTERVAL,
        }
    }

    /// Sets how long a zone holds its weather before rolling again, from `ChangeWeatherInterval`
    /// (milliseconds in the config, as upstream stores it). A `0` is refused rather than made into a
    /// zero-length timer that re-rolls every tick.
    /// upstream: `Weather::Weather` — `m_timer.SetInterval(CONFIG_UINT32_INTERVAL_CHANGEWEATHER)`
    pub(crate) fn set_change_interval(&mut self, millis: u32) {
        if millis > 0 {
            self.change_interval = std::time::Duration::from_millis(u64::from(millis));
        }
    }

    /// Whether the chance table has a row for `zone` (a zone with no row never rolls off "fine", and
    /// a GM `.weather` there gets the "no weather data" notice). upstream: the `game_weather` lookup.
    pub(crate) fn has_chances(&self, zone: u32) -> bool {
        self.store.get(zone).is_some()
    }

    /// The current weather packet for `zone`, lazily creating the zone's weather object (fine,
    /// rolling on the change timer). upstream: `WeatherSystem::FindOrCreateWeather` +
    /// `Weather::SendWeatherUpdateToPlayer`.
    pub(crate) fn zone_packet(&mut self, zone: u32) -> (wire::ServerOpcode, Vec<u8>) {
        let next = Instant::now() + self.change_interval;
        let entry = self
            .zones
            .entry(zone)
            .or_insert_with(|| (weather::WeatherZone::fine(), next));
        entry.0.packet()
    }

    /// Forces `zone` to a specific type/grade (optionally pinned against the timer roll), lazily
    /// creating the zone's object. Returns the broadcast packet when the weather actually
    /// changed (the caller then sends it to the zone), `None` when unchanged. upstream:
    /// `Weather::SetWeather`.
    pub(crate) fn set(
        &mut self,
        zone: u32,
        weather_type: weather::WeatherType,
        grade: f32,
        permanent: bool,
    ) -> Option<(wire::ServerOpcode, Vec<u8>)> {
        let next = Instant::now() + self.change_interval;
        let entry = self
            .zones
            .entry(zone)
            .or_insert_with(|| (weather::WeatherZone::fine(), next));
        let changed = entry.0.set(weather_type, grade, permanent);
        changed.then(|| entry.0.packet())
    }

    /// The zones whose roll timer has expired at `now`. upstream: the `WeatherSystem::UpdateWeathers`
    /// scan for due `Weather` objects.
    pub(crate) fn due_zones(&self, now: Instant) -> Vec<u32> {
        self.zones
            .iter()
            .filter(|(_, (_, at))| now >= *at)
            .map(|(&zone, _)| zone)
            .collect()
    }

    /// Rolls `zone`'s weather (resetting its next-roll time), returning the broadcast packet
    /// when it changed and `None` otherwise. A zone missing from the map (already pruned) does not
    /// roll. upstream: `Weather::Update` → `ReGenerate`.
    pub(crate) fn roll(
        &mut self,
        zone: u32,
        now: Instant,
        season: usize,
    ) -> Option<(wire::ServerOpcode, Vec<u8>)> {
        // Copy the chances out first so the `zones` mutable borrow below does not overlap the shared
        // store read.
        let chances = self.store.get(zone).copied();
        let mut rng = rand::rng();
        let changed = match self.zones.get_mut(&zone) {
            Some((zone_weather, at)) => {
                *at = now + self.change_interval;
                zone_weather.regenerate(chances.as_ref(), season, &mut rng)
            }
            None => false,
        };
        if !changed {
            return None;
        }
        self.zones
            .get(&zone)
            .map(|(zone_weather, _)| zone_weather.packet())
    }

    /// Stops tracking `zone` — nobody is left there to see its weather; it re-creates on next entry.
    /// upstream: the empty-zone drop in `WeatherSystem::UpdateWeathers`.
    pub(crate) fn forget_zone(&mut self, zone: u32) {
        self.zones.remove(&zone);
    }
}

/// `tm_yday` for a calendar date: days elapsed since January 1st, so **January 1st is `0`**. `jiff`
/// counts the day-of-year from 1, C's `struct tm` counts it from 0, and [`current_season`] is a
/// verbatim port of the C arithmetic — feeding it the 1-based number moved every season boundary a
/// day earlier than the reference.
///
/// upstream: classic/src/game/Weather/Weather.cpp `Weather::ReGenerate` (`ltime->tm_yday`)
///
/// [`current_season`]: crate::weather::current_season
pub(crate) fn tm_yday(date: jiff::civil::Date) -> i64 {
    i64::from(date.day_of_year()) - 1
}

/// The current calendar day-of-year in server-local time, for the weather season. upstream:
/// `localtime(GetGameTime())->tm_yday`.
pub(crate) fn weather_day_of_year() -> i64 {
    tm_yday(jiff::Zoned::now().date())
}

#[cfg(test)]
mod tests {
    use super::tm_yday;
    use crate::weather::current_season;
    use jiff::civil::date;

    /// `Weather::ReGenerate` reads `tm_yday`, which is zero-based: the season arithmetic
    /// `((tm_yday - 78 + 365) / 91) % 4` first yields spring at `tm_yday == 77`, i.e. March 19th of
    /// a common year. Handing it `jiff`'s one-based `day_of_year` shifted every boundary to
    /// March 18th — one day early, all four times a year.
    #[test]
    fn the_season_boundary_falls_on_the_reference_day() {
        // Arrange/Act/Assert: the zero-based origin.
        assert_eq!(tm_yday(date(2026, 1, 1)), 0, "January 1st is tm_yday 0");

        // The winter → spring boundary, either side of it (2026 is a common year).
        assert_eq!(tm_yday(date(2026, 3, 18)), 76);
        assert_eq!(tm_yday(date(2026, 3, 19)), 77);
        assert_eq!(
            current_season(tm_yday(date(2026, 3, 18))),
            3,
            "March 18th is still winter"
        );
        assert_eq!(
            current_season(tm_yday(date(2026, 3, 19))),
            0,
            "March 19th is the first day of spring"
        );
    }
}
