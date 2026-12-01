//! The taxi flight-chain tracker: routes, junction trimming, spline building and serialisation.
//!
//! A ride is a *chain* of `TaxiPath.dbc` routes ("Stormwind → Ironforge → Refuge Pointe"), not a
//! series of independent hops. Upstream models it with `Taxi::Tracker`: the chain is added route by
//! route, each junction is **trimmed** so the descent into the shared node and the climb back out
//! of it are cut away, and the surviving waypoints are then laid out as **one continuous spline per
//! game level** — an atlas whose first map is the one the rider is standing on. That is why a
//! multi-hop retail flight never parks at the interchange.
//!
//! Everything in this module is pure: it reads [`dbc::Dbc`] and the `taxi_shortcuts` table and
//! returns plain data, so the junction geometry and the persistence format are unit-testable
//! without a map. The map-coupled half — mounting, the spline packet, the tick — lives in
//! [`crate::world::taxi_state`].
//!
//! upstream: classic/src/game/Entities/Taxi.h + classic/src/game/Entities/Taxi.cpp

use std::collections::HashMap;

use db::PgPool;
use dbc::{Dbc, TaxiWaypoint};

use crate::entities::LoadError;

/// Where one flight path's takeoff climb ends and its landing descent begins, in waypoints.
///
/// Retail defines these junction points serverside for every interconnected flight path; the
/// `taxi_shortcuts` table is where a realm records them. `takeoff` is how many leading waypoints of
/// this path are pure climb-out, `landing` how many trailing ones are pure descent — so joining
/// path A into path B drops A's last `landing` waypoints and B's first `takeoff` ones, and the
/// rider crosses the interchange at altitude.
///
/// upstream: classic/src/game/Globals/ObjectMgr.h `TaxiShortcutData`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaxiShortcut {
    /// Leading waypoints of the path that are takeoff climb.
    pub takeoff: u32,
    /// Trailing waypoints of the path that are landing descent.
    pub landing: u32,
}

/// The realm's `taxi_shortcuts` rows, keyed by flight path id. Read-only after load and shared
/// across every map. upstream: classic/src/game/Globals/ObjectMgr.h `ObjectMgr::m_TaxiShortcutMap`
#[derive(Debug, Default)]
pub struct TaxiShortcutStore {
    by_path: HashMap<u32, TaxiShortcut>,
}

impl TaxiShortcutStore {
    /// The junction points recorded for `path`, or `None` when the realm has no row for it (the
    /// trimmer then falls back to its geometric estimate).
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GetTaxiShortcut`
    #[must_use]
    pub fn get(&self, path: u32) -> Option<TaxiShortcut> {
        self.by_path.get(&path).copied()
    }

    /// How many flight paths carry junction data.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_path.len()
    }

    /// Whether no junction data was loaded at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }

    /// A store built from `(path, takeoff, landing)` triples, applying the same validation the
    /// loader does. The unit-test and in-memory constructor.
    #[must_use]
    pub fn from_rows(dbc: &Dbc, rows: impl IntoIterator<Item = (u32, u32, u32)>) -> Self {
        let mut by_path = HashMap::new();
        for (path, takeoff, landing) in rows {
            if dbc.taxi_path_entry(path).is_none() {
                tracing::error!(
                    path,
                    "taxi_shortcuts has a record for a non-existent taxi path id, skipped"
                );
                continue;
            }
            if takeoff == 0 && landing == 0 {
                tracing::error!(
                    path,
                    "taxi_shortcuts has a useless record: takeoff and landing lengths are missing, \
                     skipped"
                );
                continue;
            }
            let bounds = u32::try_from(dbc.taxi_waypoints(path).len()).unwrap_or(u32::MAX);
            if takeoff >= bounds || landing >= bounds {
                tracing::error!(
                    path,
                    takeoff,
                    landing,
                    bounds,
                    "taxi_shortcuts has a malformed record: lengths are out of bounds, skipped"
                );
                continue;
            }
            if by_path
                .insert(path, TaxiShortcut { takeoff, landing })
                .is_some()
            {
                tracing::error!(path, "taxi_shortcuts has a duplicate record, skipped");
            }
        }
        Self { by_path }
    }
}

/// Loads `taxi_shortcuts` once at startup, dropping the rows upstream's loader rejects.
///
/// Runtime-typed rather than a checked `query!` so the offline metadata needs no regeneration; the
/// table is `(pathid bigint, takeoff bigint, landing bigint, comments varchar)`, verified against
/// `information_schema.columns` and pinned by
/// `the_taxi_shortcut_query_decodes_against_the_live_schema`.
///
/// # Errors
/// Returns [`LoadError`] when the query fails.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadTaxiShortcuts`
pub async fn load_taxi_shortcuts(pool: &PgPool, dbc: &Dbc) -> Result<TaxiShortcutStore, LoadError> {
    let rows = sqlx::query_as::<_, (i64, i64, i64)>(
        "SELECT pathid, takeoff, landing FROM vanilla.taxi_shortcuts",
    )
    .fetch_all(pool)
    .await?;
    Ok(TaxiShortcutStore::from_rows(
        dbc,
        rows.into_iter().map(|(path, takeoff, landing)| {
            (
                u32::try_from(path).unwrap_or(0),
                u32::try_from(takeoff).unwrap_or(0),
                u32::try_from(landing).unwrap_or(0),
            )
        }),
    ))
}

/// One leg of a flight chain: a `TaxiPath.dbc` route plus the waypoint window actually flown.
///
/// `node_start`/`node_end` are the path's own first and last waypoint index until a junction moves
/// them inward — which is exactly what makes a chained flight continuous.
///
/// upstream: classic/src/game/Entities/Taxi.h `Taxi::Route`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaxiRoute {
    /// The `TaxiPath.dbc` id.
    pub path_id: u32,
    /// The node this route departs from (`TaxiPathEntry::from`).
    pub dest_start: u32,
    /// The node this route arrives at (`TaxiPathEntry::to`).
    pub dest_end: u32,
    /// First waypoint index flown, raised by a junction takeoff trim.
    pub node_start: u32,
    /// Last waypoint index flown, lowered by a junction landing trim.
    pub node_end: u32,
}

impl TaxiRoute {
    /// The full, untrimmed route for `path_id`, or `None` when the path or its waypoints are
    /// missing from the DBCs. upstream: the `Route(...)` construction in `Tracker::AddRoute`
    #[must_use]
    pub fn new(dbc: &Dbc, path_id: u32) -> Option<Self> {
        let (dest_start, dest_end, _) = dbc.taxi_path_entry(path_id)?;
        let waypoints = dbc.taxi_waypoints(path_id);
        Some(Self {
            path_id,
            dest_start,
            dest_end,
            node_start: waypoints.first()?.index,
            node_end: waypoints.last()?.index,
        })
    }
}

/// The distance from the shared node, squared, past which the geometric fallback considers a
/// waypoint to be "cruising" rather than part of the approach.
/// upstream: classic/src/game/Entities/Taxi.cpp `Tracker::Trim` (`refdistsq`)
const TRIM_REFERENCE_DISTANCE_SQ: f64 = 48.0 * 48.0;

/// Joins two consecutive routes of a chain by moving their shared junction inward, so the rider
/// crosses the interchange node in level flight instead of landing and taking off again.
///
/// Prefers the realm's `taxi_shortcuts` data for both halves. Where that is missing or only
/// half-present it falls back to upstream's runtime estimate: walk the first route backwards and
/// the second forwards in lockstep, and cut at the first pair that is both further than 48 yd from
/// the shared node on the 2D plane. The fallback deliberately does not match retail — populating
/// `taxi_shortcuts` is what makes a junction look right.
///
/// Returns whether a trim was applied; a non-adjacent or self-referential pair is left alone.
///
/// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Trim`
#[must_use]
pub fn trim(
    dbc: &Dbc,
    shortcuts: &TaxiShortcutStore,
    first: &mut TaxiRoute,
    second: &mut TaxiRoute,
) -> bool {
    if first.dest_end != second.dest_start || first.path_id == second.path_id {
        return false;
    }
    // Known junction data first: the landing half comes from the route arriving, the takeoff half
    // from the route departing.
    let mut landing = shortcuts.get(first.path_id).map_or(0, |data| data.landing);
    let mut takeoff = shortcuts.get(second.path_id).map_or(0, |data| data.takeoff);
    landing = landing.min(first.node_end.saturating_sub(1));
    takeoff = takeoff.min(second.node_end.saturating_sub(1));
    if landing != 0 && takeoff != 0 {
        first.node_end -= landing;
        second.node_start += takeoff;
        return true;
    }
    // Incomplete data: estimate the junction from the geometry instead.
    let waypoints_first = dbc.taxi_waypoints(first.path_id);
    let waypoints_second = dbc.taxi_waypoints(second.path_id);
    let Some((_, dest_x, dest_y, _)) = dbc.taxi_node_position(first.dest_end) else {
        return false;
    };
    if waypoints_first == waypoints_second {
        return false;
    }
    let dist_sq = |node: &TaxiWaypoint| {
        let (dx, dy) = (f64::from(dest_x - node.x), f64::from(dest_y - node.y));
        dx.mul_add(dx, dy * dy)
    };
    let (mut last_first, mut last_second): (Option<&TaxiWaypoint>, Option<&TaxiWaypoint>) =
        (None, None);
    let backwards = waypoints_first
        .iter()
        .rev()
        .skip(usize::try_from(landing).unwrap_or(usize::MAX));
    let forwards = waypoints_second
        .iter()
        .skip(usize::try_from(takeoff).unwrap_or(usize::MAX));
    for (node_first, node_second) in backwards.zip(forwards) {
        // Both ends must still be on the same map, with no map transition on either side.
        if node_first.map != node_second.map {
            break;
        }
        if last_first.is_some_and(|last| last.map != node_first.map)
            || last_second.is_some_and(|last| last.map != node_second.map)
        {
            break;
        }
        if dist_sq(node_first) > TRIM_REFERENCE_DISTANCE_SQ
            && dist_sq(node_second) > TRIM_REFERENCE_DISTANCE_SQ
        {
            first.node_end = node_first.index;
            second.node_start = node_second.index;
            return true;
        }
        last_first = Some(node_first);
        last_second = Some(node_second);
    }
    false
}

/// Builds the chain's routes from a node list, trimming every junction as it goes.
///
/// Stops at the first pair the flight network has no path for, exactly as upstream's `AddRoutes`
/// does, so a partially valid chain still flies as far as it can.
///
/// upstream: classic/src/game/Entities/Taxi.cpp `Tracker::AddRoutes(std::vector<DestID> const&)`
#[must_use]
pub fn routes_from_nodes(
    dbc: &Dbc,
    shortcuts: &TaxiShortcutStore,
    nodes: &[u32],
) -> Vec<TaxiRoute> {
    let path_ids = nodes
        .windows(2)
        .map_while(|pair| match pair {
            &[from, to] => dbc.taxi_path(from, to).map(|(path_id, _)| path_id),
            _ => None,
        })
        .collect::<Vec<_>>();
    routes_from_paths(dbc, shortcuts, &path_ids)
}

/// Builds the chain's routes from flight path ids, trimming every junction as it goes.
/// upstream: classic/src/game/Entities/Taxi.cpp `Tracker::AddRoutes(std::deque<PathID> const&)`
#[must_use]
pub fn routes_from_paths(
    dbc: &Dbc,
    shortcuts: &TaxiShortcutStore,
    path_ids: &[u32],
) -> Vec<TaxiRoute> {
    let mut routes: Vec<TaxiRoute> = Vec::with_capacity(path_ids.len());
    for &path_id in path_ids {
        let Some(route) = TaxiRoute::new(dbc, path_id) else {
            break;
        };
        routes.push(route);
        // A multi-route chain sets the shortcut between the two routes just joined.
        if let [.., previous, current] = routes.as_mut_slice() {
            let (mut before, mut after) = (*previous, *current);
            let _ = trim(dbc, shortcuts, &mut before, &mut after);
            *previous = before;
            *current = after;
        }
    }
    routes
}

/// One game level's continuous flight spline: every trimmed waypoint of the chain that sits on this
/// map, in flight order. upstream: classic/src/game/Entities/Taxi.h `Taxi::Map`
pub type TaxiSpline = Vec<TaxiWaypoint>;

/// The whole ride's splines in order, one per game level.
/// upstream: classic/src/game/Entities/Taxi.h `Taxi::Atlas`
pub type TaxiAtlas = Vec<TaxiSpline>;

/// What [`prepare`] produced: the ride's per-map splines and where on the first one the rider
/// starts. upstream: the state `Taxi::Tracker::Prepare` leaves the container in
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedFlight {
    /// One spline per game level, first one first.
    pub atlas: TaxiAtlas,
    /// Position within `atlas[0]` the rider resumes from — `0` for a fresh flight.
    pub resume_index: usize,
}

/// Lays the trimmed chain out as one continuous spline per game level.
///
/// This is the whole point of the tracker: every route's surviving waypoints are appended to the
/// *same* spline, so a chained flight is a single uninterrupted arc, and a new spline is only
/// opened where the waypoints actually change map. `node_resume` (a waypoint index of the first
/// route, `0` for a fresh flight) makes the first spline start mid-route instead of at its source
/// node, which is how a relog picks a flight up where it was interrupted rather than rewinding.
///
/// `map_exists` answers whether a map id is a real `Map.dbc` row; a waypoint naming a map that is
/// not is dropped with a log line rather than splitting the atlas, as upstream does.
///
/// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Prepare`
#[must_use]
pub fn prepare(
    dbc: &Dbc,
    routes: &[TaxiRoute],
    node_resume: u32,
    map_exists: impl Fn(u32) -> bool,
) -> PreparedFlight {
    let Some(current) = routes.first().copied() else {
        return PreparedFlight {
            atlas: TaxiAtlas::new(),
            resume_index: 0,
        };
    };
    // Sanity check: the resume node must not have been trimmed off the end of the current route.
    let node_resume = node_resume.min(current.node_end);
    let mut atlas: TaxiAtlas = vec![TaxiSpline::new()];
    let mut resume_index = 0_usize;
    let mut previous: Option<TaxiWaypoint> = None;
    for route in routes {
        let waypoints = dbc.taxi_waypoints(route.path_id);
        // The resume waypoint of the route being resumed, if the chain names one.
        let resume_waypoint = (node_resume != 0 && route.path_id == current.path_id)
            .then(|| {
                waypoints
                    .get(usize::try_from(node_resume).unwrap_or(usize::MAX))
                    .copied()
            })
            .flatten();
        for waypoint in &waypoints {
            // Honour the junction trims when building the spline.
            if waypoint.index > route.node_end || waypoint.index < route.node_start {
                continue;
            }
            if let Some(resume) = resume_waypoint {
                // Never build spline for waypoints preceding the resume point that are on another
                // game level — the rider is not there any more.
                if waypoint.index < resume.index && waypoint.map != resume.map {
                    continue;
                }
                if waypoint.index == node_resume {
                    resume_index = atlas.last().map_or(0, Vec::len);
                }
            }
            // A change of game level opens a new spline in the atlas.
            if let Some(last) = previous
                && waypoint.map != last.map
            {
                if map_exists(waypoint.map) {
                    atlas.push(TaxiSpline::new());
                } else {
                    tracing::error!(
                        index = waypoint.index,
                        path = waypoint.path,
                        map = waypoint.map,
                        "malformed flight path node detected and ignored: non-existent map id"
                    );
                    continue;
                }
            }
            if let Some(spline) = atlas.last_mut() {
                spline.push(*waypoint);
            }
            if waypoint.index > route.node_start {
                previous = Some(*waypoint);
            }
        }
    }
    PreparedFlight {
        atlas,
        resume_index,
    }
}

/// Serialises an in-progress flight for `character.taxi_path`.
///
/// The format is upstream's current one, `resumenode#pathid#pathid…`: the waypoint index to pick
/// the ride back up at, then the remaining flight paths. `long_persistence` mirrors
/// `LongFlightPathsPersistence` — with it off (the default, as upstream) only the route being flown
/// survives a relog, and the rest of the chain is forgotten.
///
/// The resume node is clamped strictly inside the current route: saving its very first or very last
/// waypoint would resume a flight that is either not under way or already over.
///
/// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Save`
#[must_use]
pub fn save_flight(
    routes: &[TaxiRoute],
    resume_node: u32,
    long_persistence: bool,
) -> Option<String> {
    let current = routes.first()?;
    let node = resume_node
        .min(current.node_end.saturating_sub(1))
        .max(current.node_start + 1);
    let count = if long_persistence { routes.len() } else { 1 };
    let mut out = node.to_string();
    for route in routes.iter().take(count) {
        out.push('#');
        out.push_str(&route.path_id.to_string());
    }
    Some(out)
}

/// What a `character.taxi_path` cell deserialised to.
/// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Load`
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredFlight {
    /// No flight was in progress.
    None,
    /// The stored format: the resume waypoint index plus the flight paths still to fly.
    Paths {
        /// Waypoint index of the first path to resume from.
        resume_node: u32,
        /// The remaining flight paths, current first.
        paths: Vec<u32>,
    },
    /// A single dangling destination node, which upstream's converter leaves behind for rows saved
    /// in the pre-rewrite format. Not enough to fly; the caller teleports the character to it.
    Orphan(u32),
}

/// `std::stoi`'s parse: the leading decimal run of `token`, ignoring whatever follows it.
///
/// Upstream feeds every `#`-separated token straight to `std::stoi`, which stops at the first
/// non-digit rather than rejecting the token — that is how a row in either of the two pre-rewrite
/// formats collapses to a single leading number and is recognised as an orphan. Upstream throws on
/// a token with no leading digit at all; that defect is not replicated, the token simply ends the
/// parse.
fn stoi(token: &str) -> Option<u32> {
    let token = token.trim_start();
    let end = token
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(token.len());
    token.get(..end)?.parse().ok()
}

/// Parses a `character.taxi_path` cell.
///
/// One format, upstream's: `resumenode#pathid#pathid…`. The two formats that preceded it upstream
/// (`"src dest dest "` and `"resumenode:src:dest"`) were converted to orphaned destination-node
/// records by a database update, and this is what parsing one as `#`-separated leaves: a single
/// leading number, i.e. [`StoredFlight::Orphan`].
///
/// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Load`
#[must_use]
pub fn load_flight(stored: &str) -> StoredFlight {
    let numbers: Vec<u32> = stored.trim().split('#').map_while(stoi).collect();
    match numbers.as_slice() {
        // No routes.
        [] => StoredFlight::None,
        // Probably loading from an outdated format: just a dangling destination node.
        &[orphan] => StoredFlight::Orphan(orphan),
        [resume_node, paths @ ..] => StoredFlight::Paths {
            resume_node: *resume_node,
            paths: paths.to_vec(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{StoredFlight, TaxiRoute, TaxiShortcut, load_flight, save_flight};

    fn route(path_id: u32, dest_start: u32, dest_end: u32, node_end: u32) -> TaxiRoute {
        TaxiRoute {
            path_id,
            dest_start,
            dest_end,
            node_start: 0,
            node_end,
        }
    }

    /// The persisted cell is upstream's `resumenode#pathid#pathid` format, and with
    /// `LongFlightPathsPersistence` off only the route being flown is kept — upstream's default.
    /// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Save`
    #[test]
    fn a_flight_saves_in_the_upstream_path_format() {
        let routes = [route(13, 2, 6, 40), route(31, 6, 3, 30)];
        assert_eq!(
            save_flight(&routes, 12, true).as_deref(),
            Some("12#13#31"),
            "long persistence keeps the whole chain"
        );
        assert_eq!(
            save_flight(&routes, 12, false).as_deref(),
            Some("12#13"),
            "the default keeps only the route being flown"
        );
    }

    /// The resume node is clamped strictly inside the current route: its first waypoint means the
    /// flight never started and its last means it already ended, and neither is worth resuming.
    /// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Save`
    #[test]
    fn the_saved_resume_node_stays_inside_the_current_route() {
        let routes = [route(13, 2, 6, 40)];
        assert_eq!(save_flight(&routes, 0, false).as_deref(), Some("1#13"));
        assert_eq!(save_flight(&routes, 99, false).as_deref(), Some("39#13"));
    }

    /// The **only** accepted persistence format is upstream's `resumenode#pathid…`. Anything else
    /// is what upstream's `std::stoi` over the `#`-split makes of it: a single leading number, an
    /// orphaned destination node. In particular a space-separated node chain — the shape upstream's
    /// two pre-rewrite formats and this port's own older rows had — is NOT read back as a flight;
    /// upstream converts those rows to orphan records by database update instead.
    /// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Load`
    #[test]
    fn only_the_upstream_persistence_format_loads_as_a_flight() {
        assert_eq!(
            load_flight("12#13#31"),
            StoredFlight::Paths {
                resume_node: 12,
                paths: vec![13, 31],
            }
        );
        // A legacy space-separated node chain is `std::stoi`'d down to its leading number, exactly
        // as upstream does — an orphan, never a route chain.
        assert_eq!(load_flight("2 6 3"), StoredFlight::Orphan(2));
        // The other pre-rewrite format upstream names, `resumenode:src:dest`, collapses the same way.
        assert_eq!(load_flight("12:2:6"), StoredFlight::Orphan(12));
        assert_eq!(load_flight("6"), StoredFlight::Orphan(6));
        assert_eq!(load_flight(""), StoredFlight::None);
        assert_eq!(load_flight("   "), StoredFlight::None);
        // A row with no paths behind the resume marker is not a flight.
        assert_eq!(load_flight("12"), StoredFlight::Orphan(12));
    }

    /// A round trip through the current format is lossless for the fields it carries.
    /// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Save` / `Load`
    #[test]
    fn the_current_format_round_trips() {
        let routes = [route(13, 2, 6, 40), route(31, 6, 3, 30)];
        let saved = save_flight(&routes, 12, true).unwrap_or_default();
        assert_eq!(
            load_flight(&saved),
            StoredFlight::Paths {
                resume_node: 12,
                paths: vec![13, 31],
            }
        );
    }

    /// Two ten-waypoint routes meeting at node 6, laid out along +x so the geometric fallback has
    /// something sane to measure: path 13 flies 2 -> 6, path 31 flies 6 -> 3.
    fn two_hop_dbc() -> dbc::Dbc {
        let mut dbc = dbc::Dbc::empty();
        dbc.push_map(0, 0, false);
        dbc.push_taxi_node(2, 0, (0.0, 0.0, 100.0), [1, 1]);
        dbc.push_taxi_node(6, 0, (1000.0, 0.0, 100.0), [1, 1]);
        dbc.push_taxi_node(3, 0, (2000.0, 0.0, 100.0), [1, 1]);
        dbc.push_taxi_path(13, 2, 6, 100);
        dbc.push_taxi_path(31, 6, 3, 100);
        for i in 0..10_u32 {
            let step = f32::from(u16::try_from(i).unwrap_or(0)) * 100.0;
            dbc.push_taxi_path_node(13, i, 0, (step, 0.0, 100.0));
            dbc.push_taxi_path_node(31, i, 0, (1000.0 + step, 0.0, 100.0));
        }
        dbc
    }

    /// A junction with `taxi_shortcuts` data is cut on both sides: the arriving route loses its
    /// landing descent and the departing one its takeoff climb, so the rider crosses the
    /// interchange at altitude instead of setting down and lifting off again.
    /// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Trim`
    #[test]
    fn a_shortcut_row_trims_both_sides_of_a_junction() {
        // Arrange
        let dbc = two_hop_dbc();
        let shortcuts = super::TaxiShortcutStore::from_rows(&dbc, [(13, 5, 3), (31, 4, 2)]);

        // Act
        let routes = super::routes_from_nodes(&dbc, &shortcuts, &[2, 6, 3]);

        // Assert — path 13 loses its 3 landing waypoints, path 31 its 4 takeoff waypoints.
        assert_eq!(
            routes,
            vec![
                TaxiRoute {
                    path_id: 13,
                    dest_start: 2,
                    dest_end: 6,
                    node_start: 0,
                    node_end: 6,
                },
                TaxiRoute {
                    path_id: 31,
                    dest_start: 6,
                    dest_end: 3,
                    node_start: 4,
                    node_end: 9,
                },
            ]
        );
    }

    /// The whole trimmed chain becomes ONE spline for the game level, not one per leg — the rider
    /// is never parked at an intermediate node. Without the trim the spline would carry all twenty
    /// waypoints, descent and re-ascent included.
    /// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Prepare`
    #[test]
    fn a_two_hop_chain_becomes_one_continuous_spline() {
        // Arrange
        let dbc = two_hop_dbc();
        let shortcuts = super::TaxiShortcutStore::from_rows(&dbc, [(13, 5, 3), (31, 4, 2)]);
        let routes = super::routes_from_nodes(&dbc, &shortcuts, &[2, 6, 3]);

        // Act
        let prepared = super::prepare(&dbc, &routes, 0, |map| map == 0);

        // Assert
        assert_eq!(prepared.atlas.len(), 1, "one game level, one spline");
        let spline = prepared.atlas.first().cloned().unwrap_or_default();
        assert_eq!(
            spline.len(),
            13,
            "7 waypoints of path 13 + 6 of path 31, the junction cut away"
        );
        assert_eq!(prepared.resume_index, 0, "a fresh flight starts at the top");
        // The spline runs monotonically forward with no doubling back at the junction.
        let xs: Vec<f32> = spline.iter().map(|waypoint| waypoint.x).collect();
        assert!(
            xs.windows(2)
                .all(|pair| matches!(pair, [before, after] if after > before)),
            "the joined spline never turns around: {xs:?}"
        );
        assert_eq!(
            (
                spline.first().map(|w| w.path),
                spline.last().map(|w| w.path)
            ),
            (Some(13), Some(31)),
            "one arc spanning both flight paths"
        );
    }

    /// A resumed flight's spline starts at the waypoint the ride was interrupted on, not back at
    /// the leg's source node — the offset the movement generator launches the spline from.
    /// upstream: classic/src/game/Entities/Taxi.cpp `Taxi::Tracker::Prepare` (`nodeResume`)
    #[test]
    fn a_resumed_flight_picks_up_mid_leg() {
        // Arrange
        let dbc = two_hop_dbc();
        let shortcuts = super::TaxiShortcutStore::default();
        let routes = super::routes_from_paths(&dbc, &shortcuts, &[13]);

        // Act
        let prepared = super::prepare(&dbc, &routes, 4, |map| map == 0);

        // Assert
        assert_eq!(prepared.resume_index, 4);
        let spline = prepared.atlas.first().cloned().unwrap_or_default();
        assert_eq!(
            spline.get(4).map(|waypoint| waypoint.index),
            Some(4),
            "the resume offset addresses the interrupted waypoint"
        );
    }

    /// The shortcut read is a runtime `sqlx::query_as`, not the checked macro, so nothing offline
    /// verifies that all three columns really are `bigint`. Decoding one as `i32` returns no rows
    /// and no error — every junction would silently fall back to the geometric estimate and every
    /// chained flight would go back to landing at its interchanges, with nothing in the log. This
    /// runs the real statement.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_taxi_shortcut_queries_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let rows = sqlx::query_as::<_, (i64, i64, i64)>(
            "SELECT pathid, takeoff, landing FROM vanilla.taxi_shortcuts",
        )
        .fetch_all(&pool)
        .await?;
        let census: i64 = sqlx::query_scalar("SELECT count(*) FROM vanilla.taxi_shortcuts")
            .fetch_one(&pool)
            .await?;
        assert_eq!(
            i64::try_from(rows.len()).unwrap_or(i64::MAX),
            census,
            "every taxi_shortcuts row must survive the decode"
        );
        assert!(
            census > 0,
            "the realm has no junction data at all — every chained flight will be estimated"
        );
        Ok(())
    }

    /// A row naming a path the DBCs do not have, a row with neither length, and a row whose
    /// lengths run past the path's waypoint count are all dropped rather than trusted.
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadTaxiShortcuts`
    #[test]
    fn the_shortcut_loader_drops_the_rows_upstream_rejects() {
        let dbc = two_hop_dbc();
        let store = super::TaxiShortcutStore::from_rows(
            &dbc,
            [(999, 1, 1), (13, 0, 0), (13, 99, 99), (31, 4, 2)],
        );
        assert_eq!(store.get(999), None, "unknown flight path");
        assert_eq!(store.get(13), None, "useless and out-of-bounds rows");
        assert_eq!(
            store.get(31),
            Some(TaxiShortcut {
                takeoff: 4,
                landing: 2,
            })
        );
        assert_eq!(store.len(), 1);
    }
}
