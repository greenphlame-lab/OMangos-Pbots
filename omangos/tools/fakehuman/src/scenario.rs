//! The scenario registry: named, live, opt-in runs (`fakehuman run <name>`), never part of a gate.

mod dungeon_lead;
mod get_a_group;
mod group_follow;
mod population;
mod town_life;
pub mod wild_questing;

pub use town_life::TownLifeOptions;

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::time::Duration;

use crate::character::CharSpec;
use crate::path::Pos;
use crate::session::ServerConfig;

/// Everything a scenario run is given: where the servers are and who to play.
#[derive(Debug, Clone)]
pub struct ScenarioCtx {
    pub server: ServerConfig,
    /// The world's inspect gRPC endpoint (`http://127.0.0.1:50052`).
    pub inspect_endpoint: String,
    /// A GM account (security >= 2): scenarios set up with dot-commands.
    pub account: String,
    pub password: String,
    /// The human's character, created on first use.
    pub character: CharSpec,
    /// Bots to use by name (`.bot add`-ed when offline); empty picks online bots.
    pub bots: Vec<String>,
    /// Where to stage; `None` uses the scenario's default for the character's faction.
    pub spot: Option<Spot>,
    /// How far the human walks.
    pub walk_yards: f32,
    /// How long bots get to catch up.
    pub follow_timeout: Duration,
    /// How close (ground distance) a bot must come to count as following.
    pub follow_radius: f32,
    /// Population scenarios: how many bots must gather around the human.
    pub expect_bots: usize,
    /// Population scenarios: how long the bots get to gather.
    pub population_timeout: Duration,
    /// `empty-realm-drains`: how long after the human leaves every bot must be gone.
    pub drain_timeout: Duration,
    /// `human-moves-zones`: where the human jumps to; `None` uses the faction default.
    pub far_spot: Option<Spot>,
    /// `wild-questing`: how long the human stands in the quest area while the bots are watched.
    pub watch: Duration,
    /// `wild-questing`: how many objective kills at quest spots the run must see.
    pub expect_objective_kills: usize,
    /// `wild-questing`: the fewest objective kills per bot seen around the human.
    pub min_kills_per_bot: f64,
    /// `town-life`'s options.
    pub town: TownLifeOptions,
}

/// A place in the world: `x,y,z,map`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub position: Pos,
    pub map: u32,
}

impl FromStr for Spot {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let parts: Vec<&str> = s.split(',').map(str::trim).collect();
        let [x, y, z, map] = parts.as_slice() else {
            return Err(format!("expected `x,y,z,map`, got `{s}`"));
        };
        let coord = |text: &str| {
            text.parse::<f32>()
                .map_err(|err| format!("bad coordinate `{text}`: {err}"))
        };
        Ok(Self {
            position: [coord(x)?, coord(y)?, coord(z)?],
            map: map
                .parse::<u32>()
                .map_err(|err| format!("bad map id `{map}`: {err}"))?,
        })
    }
}

/// A scenario's run: an owned future, so the registry can hold plain function pointers.
pub type ScenarioRun = Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>>;

/// One registered scenario.
pub struct Scenario {
    pub name: &'static str,
    pub summary: &'static str,
    pub run: fn(ScenarioCtx) -> ScenarioRun,
}

impl fmt::Debug for Scenario {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scenario")
            .field("name", &self.name)
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

/// Every scenario, in listing order.
pub const SCENARIOS: &[Scenario] = &[
    group_follow::SCENARIO,
    population::EMPTY_REALM_DRAINS,
    population::POPULATION_NEAR_HUMAN,
    population::HUMAN_MOVES_ZONES,
    wild_questing::SCENARIO,
    town_life::TOWN_LIFE,
    get_a_group::LFG_KEYWORD,
    get_a_group::MEETING_STONE_FILL,
    dungeon_lead::DUNGEON_LEAD,
];

/// An unregistered scenario name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no scenario named `{given}` (registered: {registered})")]
pub struct UnknownScenario {
    given: String,
    registered: String,
}

/// Look a scenario up by name (case-insensitive) in `registry`.
pub fn find_in<'a>(registry: &'a [Scenario], name: &str) -> Result<&'a Scenario, UnknownScenario> {
    registry
        .iter()
        .find(|scenario| scenario.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| UnknownScenario {
            given: name.to_owned(),
            registered: registry
                .iter()
                .map(|s| s.name)
                .collect::<Vec<_>>()
                .join(", "),
        })
}

/// Look a scenario up by name in [`SCENARIOS`].
pub fn find(name: &str) -> Result<&'static Scenario, UnknownScenario> {
    find_in(SCENARIOS, name)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn names_are_unique_lowercase_and_described() {
        let mut seen = HashSet::new();
        for scenario in SCENARIOS {
            assert!(seen.insert(scenario.name), "duplicate {}", scenario.name);
            assert_eq!(scenario.name, scenario.name.to_ascii_lowercase());
            assert!(!scenario.name.contains(' '), "{}", scenario.name);
            assert!(
                !scenario.summary.is_empty(),
                "{} has no summary",
                scenario.name
            );
        }
    }

    #[test]
    fn lookup_is_case_insensitive_and_misses_list_the_registry() {
        assert_eq!(find("GROUP-FOLLOW").map(|s| s.name), Ok("group-follow"));
        let miss = find("no-such").expect_err("unregistered");
        assert!(miss.to_string().contains("group-follow"), "{miss}");
    }

    #[test]
    fn a_spot_parses_and_rejects_garbage() {
        assert_eq!(
            "-8949.95, -132.493, 83.5312, 0".parse::<Spot>(),
            Ok(Spot {
                position: [-8949.95, -132.493, 83.5312],
                map: 0
            })
        );
        assert!("1,2,3".parse::<Spot>().is_err());
        assert!("1,2,x,0".parse::<Spot>().is_err());
        assert!("1,2,3,-1".parse::<Spot>().is_err());
    }
}
