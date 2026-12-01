//! Per-zone weather: the `game_weather` season chances plus the rolling weather state machine.
//!
//! upstream: classic/src/game/Weather/Weather.{h,cpp} (`Weather`, `WeatherSystem`, `WeatherMgr`).
//! Each populated zone rolls its weather on a timer; the result is broadcast to the players standing
//! in that zone as `SMSG_WEATHER`. The map task owns the live state (one [`WeatherZone`] per active
//! zone); the season chances are loaded once into a shared [`WeatherChancesStore`].

use std::collections::HashMap;

use rand::Rng;
use sqlx::PgPool;

pub use wire::opcodes::SMSG_WEATHER;

/// The weather kind carried in the first `SMSG_WEATHER` word. upstream: `SharedDefines.h`
/// `WeatherType` (`WEATHER_TYPE_FINE`/`RAIN`/`SNOW`/`STORM`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum WeatherType {
    /// Clear.
    Fine = 0,
    /// Rain.
    Rain = 1,
    /// Snow.
    Snow = 2,
    /// Sandstorm.
    Storm = 3,
}

impl WeatherType {
    /// The weather kind for a wire/command value, or `None` when it is out of range. upstream:
    /// `Weather::IsValidWeatherType` (only `0..=3` are accepted).
    #[must_use]
    pub fn from_u32(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Fine),
            1 => Some(Self::Rain),
            2 => Some(Self::Snow),
            3 => Some(Self::Storm),
            _ => None,
        }
    }
}

/// One season's rain/snow/storm percentages for a zone. upstream: `WeatherSeasonChances`.
#[derive(Clone, Copy, Default)]
pub struct SeasonChances {
    /// Percent chance of rain.
    pub rain: u32,
    /// Percent chance of snow.
    pub snow: u32,
    /// Percent chance of a sandstorm.
    pub storm: u32,
}

/// A zone's four-season weather chances (spring, summer, fall, winter). upstream:
/// `WeatherZoneChances`.
#[derive(Clone, Copy)]
pub struct ZoneChances {
    /// Per-season chances, indexed by [`current_season`].
    pub seasons: [SeasonChances; 4],
}

/// The loaded `game_weather` table, keyed by zone. upstream: `WeatherMgr`.
pub struct WeatherChancesStore {
    zones: HashMap<u32, ZoneChances>,
}

impl WeatherChancesStore {
    /// An empty store (when the table fails to load); every zone then stays fine.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            zones: HashMap::new(),
        }
    }

    /// The season chances for a zone, or `None` when the zone has no `game_weather` row (it stays
    /// permanently fine). upstream: `WeatherMgr::GetWeatherChances`.
    #[must_use]
    pub fn get(&self, zone: u32) -> Option<&ZoneChances> {
        self.zones.get(&zone)
    }

    /// The number of zones with weather data.
    #[must_use]
    pub fn len(&self) -> usize {
        self.zones.len()
    }

    /// Whether any zone has weather data.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.zones.is_empty()
    }

    /// Loads every `game_weather` row into the store. upstream: `WeatherMgr::LoadWeatherZoneChances`.
    ///
    /// # Errors
    /// Returns the `sqlx` error if the query fails.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!(
            "SELECT zone, \
                    spring_rain_chance, spring_snow_chance, spring_storm_chance, \
                    summer_rain_chance, summer_snow_chance, summer_storm_chance, \
                    fall_rain_chance, fall_snow_chance, fall_storm_chance, \
                    winter_rain_chance, winter_snow_chance, winter_storm_chance \
             FROM vanilla.game_weather"
        )
        .fetch_all(pool)
        .await?;
        let nn = |v: i16| u32::try_from(v).unwrap_or(0);
        let zones = rows
            .into_iter()
            .map(|row| {
                let chances = ZoneChances {
                    seasons: [
                        SeasonChances {
                            rain: nn(row.spring_rain_chance),
                            snow: nn(row.spring_snow_chance),
                            storm: nn(row.spring_storm_chance),
                        },
                        SeasonChances {
                            rain: nn(row.summer_rain_chance),
                            snow: nn(row.summer_snow_chance),
                            storm: nn(row.summer_storm_chance),
                        },
                        SeasonChances {
                            rain: nn(row.fall_rain_chance),
                            snow: nn(row.fall_snow_chance),
                            storm: nn(row.fall_storm_chance),
                        },
                        SeasonChances {
                            rain: nn(row.winter_rain_chance),
                            snow: nn(row.winter_snow_chance),
                            storm: nn(row.winter_storm_chance),
                        },
                    ],
                };
                (u32::try_from(row.zone).unwrap_or(0), chances)
            })
            .collect();
        Ok(Self { zones })
    }
}

/// The live weather of one zone: a type plus a 0..1 intensity grade. upstream: the `Weather` object's
/// `m_type`/`m_grade`.
#[derive(Clone, Copy)]
pub struct WeatherZone {
    /// The current weather kind.
    pub weather_type: WeatherType,
    /// The intensity, 0 (none) .. ~1 (heaviest).
    pub grade: f32,
    /// When set (by a GM `.wchange` or a script), the timer roll is skipped so the forced weather
    /// holds. upstream: `Weather::m_isPermanentWeather`.
    pub permanent: bool,
}

impl WeatherZone {
    /// A freshly-created zone starts clear. upstream: the `Weather` constructor.
    #[must_use]
    pub fn fine() -> Self {
        Self {
            weather_type: WeatherType::Fine,
            grade: 0.0,
            permanent: false,
        }
    }

    /// Forces the zone to a specific weather, optionally pinning it against the timer roll. Returns
    /// whether the type/grade actually changed (only a change is broadcast); the permanent flag is
    /// always applied, even when the weather is unchanged. upstream: `Weather::SetWeather`.
    pub fn set(&mut self, weather_type: WeatherType, grade: f32, permanent: bool) -> bool {
        self.permanent = permanent;
        if self.weather_type == weather_type && (self.grade - grade).abs() <= f32::EPSILON {
            return false;
        }
        self.weather_type = weather_type;
        self.grade = grade;
        true
    }

    /// Rolls the next weather for the zone, returning whether it actually changed (only a change is
    /// broadcast). With no chances data the zone is forced fine. A zone pinned by [`set`] with
    /// `permanent` does not roll. upstream: `Weather::ReGenerate`.
    pub fn regenerate(
        &mut self,
        chances: Option<&ZoneChances>,
        season: usize,
        rng: &mut impl Rng,
    ) -> bool {
        /// A third of the grade range; the worsen/improve step.
        const THIRD: f32 = 0.333_333_34;
        // Forced/permanent weather freezes the roll. upstream: `ReGenerate`'s `m_isPermanentWeather`
        // early return.
        if self.permanent {
            return false;
        }
        let (old_type, old_grade) = (self.weather_type, self.grade);
        let Some(chances) = chances else {
            self.weather_type = WeatherType::Fine;
            self.grade = 0.0;
            return old_type != self.weather_type || (old_grade - self.grade).abs() > f32::EPSILON;
        };
        // 30% no change, 30% better/change, 30% worse, 10% radical. upstream: `urand(0, 99)`.
        let u = rng.random_range(0..100);
        if u < 30 {
            return false;
        }
        let s = chances.seasons.get(season).copied().unwrap_or_default();

        if u < 60 && self.grade < THIRD {
            self.weather_type = WeatherType::Fine;
            self.grade = 0.0;
        }
        if u < 60 && self.weather_type != WeatherType::Fine {
            self.grade -= THIRD;
            return true;
        }
        if u < 90 && self.weather_type != WeatherType::Fine {
            self.grade += THIRD;
            return true;
        }
        if self.weather_type != WeatherType::Fine {
            // Radical change: light → heavy, heavy → 50% lighter, else clear up.
            if self.grade < THIRD {
                self.grade = 0.9999;
                return true;
            }
            if self.grade > 0.666_666_7 && rng.random_range(0..100) < 50 {
                self.grade -= 0.666_666_7;
                return true;
            }
            self.weather_type = WeatherType::Fine;
            self.grade = 0.0;
        }
        // From fine, pick a new weather from the season's cumulative chance bands.
        let rain_to = s.rain;
        let snow_to = rain_to + s.snow;
        let storm_to = snow_to + s.storm;
        let rnd = rng.random_range(1..=100);
        self.weather_type = if rnd <= rain_to {
            WeatherType::Rain
        } else if rnd <= snow_to {
            WeatherType::Snow
        } else if rnd <= storm_to {
            WeatherType::Storm
        } else {
            WeatherType::Fine
        };
        // New intensity: 85% light, ~7% medium, ~7% heavy. upstream: the `rand_norm_f` bands.
        if self.weather_type == WeatherType::Fine {
            self.grade = 0.0;
        } else if u < 90 {
            self.grade = rng.random::<f32>() * 0.3333;
        } else if rng.random_range(0..100) < 50 {
            self.grade = rng.random::<f32>() * 0.3333 + 0.3334;
        } else {
            self.grade = rng.random::<f32>() * 0.3333 + 0.6667;
        }
        self.normalize_grade();
        old_type != self.weather_type || (old_grade - self.grade).abs() > f32::EPSILON
    }

    /// The 1.12 weather sound id for the current type/grade (`0` = silent). upstream:
    /// `Weather::GetSound`.
    #[must_use]
    pub fn sound(&self) -> u32 {
        match self.weather_type {
            // Rain needs grade >= 0.27 to render, so below that it is silent.
            WeatherType::Rain => {
                if self.grade < 0.27 {
                    0
                } else if self.grade < 0.40 {
                    8533
                } else if self.grade < 0.70 {
                    8534
                } else {
                    8535
                }
            }
            WeatherType::Snow => {
                if self.grade < 0.40 {
                    8536
                } else if self.grade < 0.70 {
                    8537
                } else {
                    8538
                }
            }
            WeatherType::Storm => {
                if self.grade < 0.40 {
                    8556
                } else if self.grade < 0.70 {
                    8557
                } else {
                    8558
                }
            }
            WeatherType::Fine => 0,
        }
    }

    /// This zone's `SMSG_WEATHER` packet. The reference always sends a SMOOTH change (a literal
    /// `0` at both of its senders), so the instant flag is `false` here; the layout — including
    /// the 1.12 sound word the typed crate has no field for — lives in
    /// [`wire::server::world_events::weather`].
    ///
    /// upstream: `Weather::SendWeatherForPlayersInZone`.
    #[must_use]
    pub fn packet(&self) -> (wire::ServerOpcode, Vec<u8>) {
        wire::server::world_events::weather(
            self.weather_type as u32,
            self.grade,
            self.sound(),
            false,
        )
    }

    /// Clamps the grade into the open (0, 1) range the client expects. upstream:
    /// `Weather::NormalizeGrade`.
    fn normalize_grade(&mut self) {
        if self.grade >= 1.0 {
            self.grade = 0.9999;
        } else if self.grade < 0.0 {
            self.grade = 0.0001;
        }
    }
}

/// The season index (0 spring, 1 summer, 2 fall, 3 winter) for a calendar day-of-year.
///
/// `day_of_year` is a C `tm_yday` — **zero-based**, January 1st is `0`. The arithmetic is upstream's
/// verbatim, so a one-based day number would shift every boundary a day early; the map task's
/// `weather_state::weather_day_of_year` does the conversion.
///
/// upstream: `Weather::ReGenerate`'s `((tm_yday - 78 + 365) / 91) % 4` (78 days from Jan 1 to the
/// spring equinox; 91 days per season).
#[must_use]
pub fn current_season(day_of_year: i64) -> usize {
    usize::try_from(((day_of_year - 78 + 365) / 91) % 4).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_season_tracks_the_equinoxes() {
        // Spring starts ~day 79 (the equinox), then 91-day seasons.
        assert_eq!(current_season(1), 3, "Jan 1 is winter");
        assert_eq!(current_season(80), 0, "late March is spring");
        assert_eq!(current_season(180), 1, "late June is summer");
        assert_eq!(current_season(270), 2, "late September is fall");
        assert_eq!(current_season(360), 3, "late December is winter");
    }

    #[test]
    fn a_zone_with_no_chances_stays_fine() {
        // Arrange
        let mut zone = WeatherZone {
            weather_type: WeatherType::Rain,
            grade: 0.5,
            permanent: false,
        };
        let mut rng = rand::rng();

        // Act
        let changed = zone.regenerate(None, 0, &mut rng);

        // Assert
        assert_eq!(zone.weather_type, WeatherType::Fine);
        assert!((zone.grade - 0.0).abs() < f32::EPSILON);
        assert!(changed, "rain → fine is a change");
    }

    #[test]
    fn rain_below_the_render_threshold_is_silent() {
        let zone = WeatherZone {
            weather_type: WeatherType::Rain,
            grade: 0.2,
            permanent: false,
        };
        assert_eq!(zone.sound(), 0);
        let heavier = WeatherZone {
            weather_type: WeatherType::Rain,
            grade: 0.5,
            permanent: false,
        };
        assert_eq!(heavier.sound(), 8534, "medium rain");
    }

    #[test]
    fn permanent_weather_does_not_roll() {
        // Arrange: a storm pinned permanently.
        let mut zone = WeatherZone::fine();
        zone.set(WeatherType::Storm, 1.0, true);
        let mut rng = rand::rng();

        // Act: many rolls.
        let any_change = (0..1000).any(|_| zone.regenerate(None, 0, &mut rng));

        // Assert: it never changed and held the storm.
        assert!(!any_change, "permanent weather is frozen");
        assert_eq!(zone.weather_type, WeatherType::Storm);
    }

    #[test]
    fn set_reports_change_only_on_a_real_difference() {
        // Arrange
        let mut zone = WeatherZone::fine();

        // Act + Assert: fine→rain is a change; setting the same again is not.
        assert!(
            zone.set(WeatherType::Rain, 0.5, false),
            "fine → rain changed"
        );
        assert!(
            !zone.set(WeatherType::Rain, 0.5, true),
            "same type+grade is not a change (but permanent still applies)"
        );
        assert!(zone.permanent, "the permanent flag is applied regardless");
    }

    #[test]
    fn only_zero_through_three_are_valid_weather_types() {
        assert_eq!(WeatherType::from_u32(0), Some(WeatherType::Fine));
        assert_eq!(WeatherType::from_u32(3), Some(WeatherType::Storm));
        assert_eq!(WeatherType::from_u32(4), None);
    }

    #[test]
    fn the_weather_packet_is_type_grade_sound_change() {
        // Arrange: medium rain.
        let zone = WeatherZone {
            weather_type: WeatherType::Rain,
            grade: 0.5,
            permanent: false,
        };

        // Act
        let (_, body) = zone.packet();

        // Assert: u32 type, f32 grade, u32 sound, u8 change.
        assert_eq!(body.len(), 13);
        assert_eq!(body.get(0..4), Some(&1u32.to_le_bytes()[..]), "type = Rain");
        assert_eq!(body.get(4..8), Some(&0.5f32.to_le_bytes()[..]), "grade");
        assert_eq!(
            body.get(8..12),
            Some(&8534u32.to_le_bytes()[..]),
            "medium-rain sound"
        );
        assert_eq!(body.get(12), Some(&0), "smooth change");
    }
}
