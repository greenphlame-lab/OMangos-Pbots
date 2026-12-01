//! Whose land a world position is, for the bot population planner, the random teleport and the
//! travel index — none of which runs on a map task, so none has the map's terrain.
//!
//! One process-wide [`AreaTeams`] is installed at world boot ([`install`]), before the travel index
//! is built: an [`terrain::AreaGrid`] per map with extracted terrain (a lock-free, lazily-read
//! copy of each tile's area grid) plus the `AreaTable` the area resolves through. A position
//! resolves to its terrain area, the area to its zone, and the zone to its side ([`ZoneTeam::of`]).
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp
//! `RandomPlayerbotMgr::RandomTeleport` (the starter-zone filter: `sTerrainMgr.GetZoneAndAreaId`,
//! then `zone->team` / `area->team`)

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use playerbot_world::ZoneTeam;

/// The terrain area grids and the `AreaTable` a position's side is read from.
pub struct AreaTeams {
    dbc: Arc<dbc::Dbc>,
    grids: HashMap<u32, terrain::AreaGrid>,
}

impl AreaTeams {
    /// An area grid for every map with a terrain directory (`<maps_root>/<map id>`).
    #[must_use]
    pub fn new(maps_root: &Path, dbc: Arc<dbc::Dbc>) -> Self {
        let grids = std::fs::read_dir(maps_root)
            .map_err(|error| {
                tracing::warn!(root = %maps_root.display(), %error, "reading the terrain directory");
            })
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
            .map(|map| (map, terrain::AreaGrid::new(maps_root, map)))
            .collect();
        Self { dbc, grids }
    }

    /// Whose land `(x, y)` on `map` is; contested where the terrain names no area.
    #[must_use]
    pub fn zone_team_at(&self, map: u32, x: f32, y: f32) -> ZoneTeam {
        let Some(area) = self.grids.get(&map).and_then(|grid| grid.area_at(x, y)) else {
            return ZoneTeam::Contested;
        };
        let zone = self.dbc.area_zone(area);
        ZoneTeam::of(self.dbc.area_team(zone), self.dbc.area_team(area))
    }
}

static AREA_TEAMS: OnceLock<AreaTeams> = OnceLock::new();

/// Install the process-wide resolver. Call once at world boot, before the travel index is built
/// (it tags every destination with its side). A second call is ignored.
pub fn install(maps_root: &Path, dbc: Arc<dbc::Dbc>) {
    let teams = AreaTeams::new(maps_root, dbc);
    let maps = teams.grids.len();
    if AREA_TEAMS.set(teams).is_err() {
        tracing::warn!("area teams already installed; ignoring");
    } else {
        tracing::info!(maps, "installed the area-team resolver for bot placement");
    }
}

/// Whose land `(x, y)` on `map` is. [`ZoneTeam::Contested`] before [`install`] (a world without
/// terrain knows no sides) or where the terrain names no area.
#[must_use]
pub fn zone_team_at(map: u32, x: f32, y: f32) -> ZoneTeam {
    AREA_TEAMS
        .get()
        .map_or(ZoneTeam::Contested, |teams| teams.zone_team_at(map, x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against the real data: Westfall and Elwynn are the Alliance's, the Barrens and Durotar the
    /// Horde's, Stranglethorn and Duskwood contested — the `AreaTable` answer the planner keys on.
    #[test]
    #[ignore = "requires extracted dbc + maps (set MANGOS_DATA_DIR)"]
    fn real_zones_resolve_to_their_side() {
        let dir = std::path::PathBuf::from(
            std::env::var("MANGOS_DATA_DIR").expect("set MANGOS_DATA_DIR to the data root"),
        );
        let dbc = Arc::new(dbc::Dbc::load(dir.join("dbc")).expect("the DBC loads"));
        let teams = AreaTeams::new(&dir.join("maps"), dbc);
        assert_eq!(
            teams.zone_team_at(0, -10500.0, 1100.0),
            ZoneTeam::Alliance,
            "Westfall"
        );
        assert_eq!(
            teams.zone_team_at(0, -9247.0, 60.0),
            ZoneTeam::Alliance,
            "Elwynn"
        );
        assert_eq!(
            teams.zone_team_at(1, -450.0, -2600.0),
            ZoneTeam::Horde,
            "Barrens"
        );
        assert_eq!(
            teams.zone_team_at(1, -619.0, -4252.0),
            ZoneTeam::Horde,
            "Durotar"
        );
        assert_eq!(
            teams.zone_team_at(0, -11900.0, -500.0),
            ZoneTeam::Contested,
            "STV"
        );
        assert_eq!(
            teams.zone_team_at(0, -10900.0, -1200.0),
            ZoneTeam::Contested,
            "Duskwood"
        );
    }
}
