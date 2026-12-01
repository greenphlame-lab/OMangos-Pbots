//! Dungeon routes: the order in which a bot-led group clears a 5-man (design §16 D27/D28).
//!
//! A route is generated, then authored. An offline tool clusters a dungeon's creature spawns into
//! packs and orders them along the navmesh from the entrance to each boss; the result is a reviewed
//! TOML file per dungeon, compiled into the binary (`include_str!`, [`route_for_map`]); the server
//! reads no route data at runtime. The dungeon's own overrides
//! ([`RouteOverride`], declared in Rust next to the route and served by [`overrides_for_map`])
//! then adjust it: skip a pack, pull a pack from a safe spot, wait for a patrol, use an object or
//! wait for a door before a pack. [`plan`] applies them and is what the dungeon coordinator walks,
//! pack by pack.
//!
//! The generator is `tools/route-gen`; `docs/bots/adding-a-dungeon.md` takes a dungeon through it
//! end to end.
//!
//! A route file looks like this (`map_id` is the instance map; `spawns` are `creature.guid`s):
//!
//! ```toml
//! map_id = 36
//! name = "The Deadmines"
//! entrance = { x = -16.4, y = -383.1, z = 61.8 }
//!
//! [[pack]]
//! id = 1
//! center = { x = -52.0, y = -380.0, z = 54.0 }
//! pull_spot = { x = -30.0, y = -382.0, z = 58.0 }
//! spawns = [ 79100, 79101 ]
//!
//! [[pack]]
//! id = 2
//! center = { x = -91.0, y = -370.0, z = 54.6 }
//! pull_spot = { x = -70.0, y = -376.0, z = 54.4 }
//! spawns = [ 79102 ]
//! boss = "Rhahk'Zor"
//! patrol = true
//! ```
//!
//! `boss` and `patrol` are optional (absent = no boss, not a patrol). `off_path = true` marks a pack
//! the generator found off the way the group walks (its aggro reach never touches the walked path):
//! it stays in the file, so its id and its review stay stable, but [`plan`] leaves it alone unless
//! a [`RouteOverride::KeepPack`] (or any override written for it) brings it back. The optional
//! `[[path]]` tables (`x`, `y`, `z`) are that walked path, entrance → each boss in order along the
//! navmesh, for review tools; the server never walks it.
//!
//! A dungeon may also carry an **edits file** (`routes/<dungeon>.edits.toml`, [`parse_edits`]):
//! the hand fixes a developer makes in the route editor (`tools/nav-viewer --route`), keyed by a
//! member spawn so they survive a regenerate that renumbers the packs:
//!
//! ```toml
//! [[pack]]
//! spawn = 3600074                            # any member's creature.guid
//! keep = true                                # optional: clear it although it is off the path
//! pull_spot = { x = -187.0, y = -431.7, z = 54.1 }   # optional: pull it from here
//! ```

use serde::Deserialize;
use std::sync::LazyLock;

/// A point in the instance map's coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// One pack: the creatures that come together when one of them is pulled.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Pack {
    /// Stable within its route, so an override can name it.
    pub id: u32,
    /// The middle of the pack's spawns.
    pub center: Point,
    /// Where the tank stands to pull it (out of the next pack's reach).
    pub pull_spot: Point,
    /// The `creature.guid`s of its members.
    pub spawns: Vec<u32>,
    /// The boss's name, when the pack holds one.
    #[serde(default)]
    pub boss: Option<String>,
    /// A member walks a waypoint path (`creature.MovementType` 2), so the pack may not be where its
    /// spawns say when the group gets there.
    #[serde(default)]
    pub patrol: bool,
    /// Off the walked path: no member's aggro reach touches the way the group goes from the
    /// entrance through each boss, so a real group walks past it. [`plan`] skips it unless kept.
    #[serde(default)]
    pub off_path: bool,
}

/// A dungeon's generated route.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DungeonRoute {
    /// The instance map id.
    pub map_id: u32,
    pub name: String,
    /// Where the group gathers on zoning in.
    pub entrance: Point,
    /// In clearing order.
    #[serde(rename = "pack")]
    pub packs: Vec<Pack>,
    /// The walked path, entrance → each boss in order, as navmesh waypoints (empty in a route
    /// generated before the path was recorded). Review data only.
    #[serde(default)]
    pub path: Vec<Point>,
}

impl DungeonRoute {
    /// The pack `creature.guid` `spawn` belongs to.
    #[must_use]
    pub fn pack_of_spawn(&self, spawn: u32) -> Option<&Pack> {
        self.packs.iter().find(|pack| pack.spawns.contains(&spawn))
    }
}

/// An authored change to a generated route, written in the dungeon's script file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RouteOverride {
    /// Leave the pack alone (it is skippable, or a patrol that walks into the next pull).
    SkipPack(u32),
    /// Clear the pack although the generator marked it `off_path` (an event or a door needs it, or
    /// it would be pulled anyway by walking past it).
    KeepPack(u32),
    /// Pull the pack from this spot instead of the generated one.
    PullSpot { pack: u32, at: Point },
    /// Hold this long before pulling the pack (let a patrol pass first).
    WaitBefore { pack: u32, ms: u32 },
    /// Before the pack, use game object `object` (a `gameobject.guid`; walk up to it first): an
    /// event step, such as a door anyone can click open, or the Deadmines' Defias Cannon whose shot
    /// blows the Iron Clad Door open.
    UseObject { pack: u32, object: u32 },
    /// Door `door` (a `gameobject.guid`) stands between the cleared route and the pack: do not
    /// advance to the pack's pull spot until it is open. A boss's death, a lever or a
    /// [`Self::UseObject`] on the same step opens it; one that stays shut means the route is stuck,
    /// which is the human's to sort out.
    AwaitDoor { pack: u32, door: u32 },
}

impl RouteOverride {
    /// Whether this override keeps an off-path pack `pack` in the plan: a [`Self::KeepPack`], or
    /// any step the author wrote for it (a door to wait for, an object to use, a pull spot, a wait)
    /// — a pack an event or a door needs is cleared wherever it stands.
    #[must_use]
    pub fn keeps(&self, pack: u32) -> bool {
        match *self {
            Self::KeepPack(id)
            | Self::PullSpot { pack: id, .. }
            | Self::WaitBefore { pack: id, .. }
            | Self::UseObject { pack: id, .. }
            | Self::AwaitDoor { pack: id, .. } => id == pack,
            Self::SkipPack(_) => false,
        }
    }
}

/// One step of a planned route: a pack to clear, from where, after how long a wait.
///
/// The coordinator walks a step in this order: use every object in `use_objects` (walking up to
/// each), wait until every door in `await_doors` is open, go to `pull_spot`, hold `wait_ms`, then
/// pull.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedPull<'a> {
    pub pack: &'a Pack,
    pub pull_spot: Point,
    pub wait_ms: u32,
    /// The `gameobject.guid`s to use before the pack, in the order declared.
    pub use_objects: Vec<u32>,
    /// The door `gameobject.guid`s that must be open before advancing, in the order declared.
    pub await_doors: Vec<u32>,
}

/// Why a route file was rejected.
#[derive(Debug)]
pub enum RouteError {
    /// Not valid TOML for a [`DungeonRoute`].
    Parse(toml::de::Error),
    /// Two packs share an id, so an override could not tell them apart.
    DuplicatePackId(u32),
    /// A pack with no members.
    EmptyPack(u32),
    /// An edit names a spawn in none of the route's packs.
    UnknownSpawn(u32),
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(err) => write!(f, "route file: {err}"),
            Self::DuplicatePackId(id) => write!(f, "route file: pack id {id} appears twice"),
            Self::EmptyPack(id) => write!(f, "route file: pack {id} has no spawns"),
            Self::UnknownSpawn(spawn) => {
                write!(f, "route edits: spawn {spawn} is in no pack of the route")
            }
        }
    }
}

impl std::error::Error for RouteError {}

/// Parse and check one route file.
///
/// # Errors
/// [`RouteError`] when the file is not a route, two packs share an id, or a pack is empty.
pub fn parse(src: &str) -> Result<DungeonRoute, RouteError> {
    let route: DungeonRoute = toml::from_str(src).map_err(RouteError::Parse)?;
    let mut seen = std::collections::HashSet::new();
    for pack in &route.packs {
        if !seen.insert(pack.id) {
            return Err(RouteError::DuplicatePackId(pack.id));
        }
        if pack.spawns.is_empty() {
            return Err(RouteError::EmptyPack(pack.id));
        }
    }
    Ok(route)
}

/// The route with the dungeon's overrides applied, in clearing order.
#[must_use]
pub fn plan<'a>(route: &'a DungeonRoute, overrides: &[RouteOverride]) -> Vec<PlannedPull<'a>> {
    route
        .packs
        .iter()
        .filter(|pack| {
            !overrides.contains(&RouteOverride::SkipPack(pack.id))
                && (!pack.off_path || overrides.iter().any(|o| o.keeps(pack.id)))
        })
        .map(|pack| {
            let mut step = PlannedPull {
                pack,
                pull_spot: pack.pull_spot,
                wait_ms: 0,
                use_objects: Vec::new(),
                await_doors: Vec::new(),
            };
            for o in overrides {
                match *o {
                    RouteOverride::PullSpot { pack: id, at } if id == pack.id => {
                        step.pull_spot = at;
                    }
                    RouteOverride::WaitBefore { pack: id, ms } if id == pack.id => {
                        step.wait_ms = ms;
                    }
                    RouteOverride::UseObject { pack: id, object } if id == pack.id => {
                        step.use_objects.push(object);
                    }
                    RouteOverride::AwaitDoor { pack: id, door } if id == pack.id => {
                        step.await_doors.push(door);
                    }
                    _ => {}
                }
            }
            step
        })
        .collect()
}

/// The route files, one per dungeon (`(map_id, file contents)`), compiled into the binary with
/// `include_str!` — the server ships as a binary alone and never reads route data from disk. Add a
/// dungeon as `(36, include_str!("dungeon_route/routes/deadmines.toml"))`.
/// Each dungeon's route file and its edits file (`(map_id, route, edits)`).
const ROUTE_FILES: &[(u32, &str, &str)] = &[(
    deadmines::MAP_ID,
    include_str!("dungeon_route/routes/deadmines.toml"),
    include_str!("dungeon_route/routes/deadmines.edits.toml"),
)];

mod deadmines;

/// Each dungeon's authored overrides (`(map_id, overrides)`), declared in Rust next to its route
/// (`dungeon_route/<dungeon>.rs`), where tests pin every pack id an override names to a spawn it
/// must contain — so a regenerate that renumbers the packs fails those tests instead of silently
/// moving an override onto the wrong pack.
const ROUTE_OVERRIDES: &[(u32, &[RouteOverride])] = &[(deadmines::MAP_ID, deadmines::OVERRIDES)];

/// Each map's overrides: the Rust ones, then its edits file's, resolved against its route.
static OVERRIDES: LazyLock<Vec<(u32, Vec<RouteOverride>)>> = LazyLock::new(|| {
    ROUTE_FILES
        .iter()
        .map(|&(map_id, _, edits)| {
            let mut all = authored_overrides_for_map(map_id).to_vec();
            match (route_for_map(map_id), parse_edits(edits)) {
                (Some(route), Ok(edits)) => match edit_overrides(route, &edits) {
                    Ok(more) => all.extend(more),
                    Err(err) => tracing::error!(map_id, %err, "dungeon route edits rejected"),
                },
                (_, Err(err)) => tracing::error!(map_id, %err, "dungeon route edits rejected"),
                (None, Ok(_)) => {}
            }
            (map_id, all)
        })
        .collect()
});

/// The overrides for instance map `map_id`'s route — the authored Rust ones, then the edits
/// file's — empty when it has none.
#[must_use]
pub fn overrides_for_map(map_id: u32) -> &'static [RouteOverride] {
    OVERRIDES
        .iter()
        .find(|(id, _)| *id == map_id)
        .map_or(&[], |(_, overrides)| overrides.as_slice())
}

/// The embedded edits file of instance map `map_id`'s route (empty text when it has none): what
/// the route editor starts from.
#[must_use]
pub fn edits_source_for_map(map_id: u32) -> &'static str {
    ROUTE_FILES
        .iter()
        .find(|(id, _, _)| *id == map_id)
        .map_or("", |(_, _, edits)| edits)
}

/// The Rust-declared overrides alone (doors, objects, waits) of map `map_id`, without the edits
/// file's: what the route editor shows as fixed, beside the edits it can change.
#[must_use]
pub fn authored_overrides_for_map(map_id: u32) -> &'static [RouteOverride] {
    ROUTE_OVERRIDES
        .iter()
        .find(|(id, _)| *id == map_id)
        .map_or(&[], |(_, overrides)| overrides)
}

/// One hand edit to a pack, keyed by a member spawn (a `creature.guid`), so it survives a
/// regenerate that renumbers the packs.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackEdit {
    /// Any member's `creature.guid`.
    pub spawn: u32,
    /// `true`: clear the pack although it is off the path; `false`: leave it alone.
    #[serde(default)]
    pub keep: Option<bool>,
    /// Pull it from here instead of the generated spot.
    #[serde(default)]
    pub pull_spot: Option<Point>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditsFile {
    #[serde(default, rename = "pack")]
    packs: Vec<PackEdit>,
}

/// Parse an edits file (see the module doc). Empty text is no edits.
///
/// # Errors
/// [`RouteError::Parse`] when the text is not a valid edits file.
pub fn parse_edits(src: &str) -> Result<Vec<PackEdit>, RouteError> {
    toml::from_str::<EditsFile>(src)
        .map(|f| f.packs)
        .map_err(RouteError::Parse)
}

/// The overrides `edits` make on `route`, in the edits' order.
///
/// # Errors
/// [`RouteError::UnknownSpawn`] for an edit whose spawn is in none of the route's packs (it was
/// written against another route).
pub fn edit_overrides(
    route: &DungeonRoute,
    edits: &[PackEdit],
) -> Result<Vec<RouteOverride>, RouteError> {
    let mut out = Vec::new();
    for edit in edits {
        let pack = route
            .pack_of_spawn(edit.spawn)
            .ok_or(RouteError::UnknownSpawn(edit.spawn))?
            .id;
        match edit.keep {
            Some(true) => out.push(RouteOverride::KeepPack(pack)),
            Some(false) => out.push(RouteOverride::SkipPack(pack)),
            None => {}
        }
        if let Some(at) = edit.pull_spot {
            out.push(RouteOverride::PullSpot { pack, at });
        }
    }
    Ok(out)
}

/// An edits file's text for `edits`, in the repository's `taplo fmt` style (what the route editor
/// saves). [`parse_edits`] reads it back unchanged (pull spots to a tenth of a yard).
#[must_use]
pub fn write_edits(edits: &[PackEdit]) -> String {
    use std::fmt::Write as _;
    let mut out = String::from(EDITS_HEADER);
    for edit in edits {
        out.push_str("\n[[pack]]\n");
        let _ = writeln!(out, "spawn = {}", edit.spawn);
        if let Some(keep) = edit.keep {
            let _ = writeln!(out, "keep = {keep}");
        }
        if let Some(at) = edit.pull_spot {
            let _ = writeln!(
                out,
                "pull_spot = {{ x = {:.1}, y = {:.1}, z = {:.1} }}",
                at.x, at.y, at.z
            );
        }
    }
    out
}

/// The comment an edits file opens with.
const EDITS_HEADER: &str = "# Hand edits to the generated route, keyed by a member spawn (creature.guid) so they\n\
                            # survive a regenerate. Written by the route editor (tools/nav-viewer --route); see\n\
                            # docs/bots/adding-a-dungeon.md.\n";

/// Every embedded route, parsed once. A file that fails to parse is a build-time data bug, caught
/// by `every_embedded_route_parses`.
static ROUTES: LazyLock<Vec<DungeonRoute>> = LazyLock::new(|| {
    ROUTE_FILES
        .iter()
        .filter_map(|(map_id, src, _)| match parse(src) {
            Ok(route) => Some(route),
            Err(err) => {
                tracing::error!(map_id, ?err, "dungeon route file rejected");
                None
            }
        })
        .collect()
});

/// The route for instance map `map_id`, if one has been generated.
#[must_use]
pub fn route_for_map(map_id: u32) -> Option<&'static DungeonRoute> {
    ROUTES.iter().find(|route| route.map_id == map_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
        map_id = 36
        name = "The Deadmines"
        entrance = { x = 0.0, y = 0.0, z = 0.0 }

        [[pack]]
        id = 1
        center = { x = 10.0, y = 0.0, z = 0.0 }
        pull_spot = { x = 5.0, y = 0.0, z = 0.0 }
        spawns = [ 100, 101 ]

        [[pack]]
        id = 2
        center = { x = 30.0, y = 0.0, z = 0.0 }
        pull_spot = { x = 20.0, y = 0.0, z = 0.0 }
        spawns = [ 102 ]

        [[pack]]
        id = 3
        center = { x = 50.0, y = 0.0, z = 0.0 }
        pull_spot = { x = 40.0, y = 0.0, z = 0.0 }
        spawns = [ 103 ]
        boss = "Rhahk'Zor"
    "#;

    #[test]
    fn a_route_file_parses_in_clearing_order() {
        let route = parse(SAMPLE).expect("the sample is a valid route");
        assert_eq!(route.map_id, 36);
        assert_eq!(
            route.packs.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(
            route.packs.get(2).and_then(|p| p.boss.as_deref()),
            Some("Rhahk'Zor")
        );
    }

    #[test]
    fn a_route_with_a_repeated_or_empty_pack_is_rejected() {
        let repeated = SAMPLE.replace("id = 2", "id = 1");
        assert!(matches!(
            parse(&repeated),
            Err(RouteError::DuplicatePackId(1))
        ));
        let empty = SAMPLE.replace("spawns = [ 102 ]", "spawns = []");
        assert!(matches!(parse(&empty), Err(RouteError::EmptyPack(2))));
    }

    #[test]
    fn overrides_skip_a_pack_move_a_pull_and_add_a_wait() {
        let route = parse(SAMPLE).expect("the sample is a valid route");
        let safe = Point {
            x: 1.0,
            y: 2.0,
            z: 3.0,
        };
        let steps = plan(
            &route,
            &[
                RouteOverride::SkipPack(2),
                RouteOverride::PullSpot { pack: 3, at: safe },
                RouteOverride::WaitBefore { pack: 1, ms: 8_000 },
            ],
        );
        assert_eq!(
            steps.iter().map(|s| s.pack.id).collect::<Vec<_>>(),
            vec![1, 3]
        );
        let (first, last) = (
            steps.first().expect("pack 1"),
            steps.last().expect("pack 3"),
        );
        assert_eq!(first.wait_ms, 8_000);
        assert_eq!(
            Some(first.pull_spot),
            route.packs.first().map(|p| p.pull_spot)
        );
        assert_eq!(last.pull_spot, safe);
    }

    #[test]
    fn event_steps_collect_on_their_pack_in_declared_order() {
        let route = parse(SAMPLE).expect("the sample is a valid route");
        let steps = plan(
            &route,
            &[
                RouteOverride::UseObject {
                    pack: 2,
                    object: 900,
                },
                RouteOverride::AwaitDoor { pack: 2, door: 901 },
                RouteOverride::UseObject {
                    pack: 2,
                    object: 902,
                },
                RouteOverride::AwaitDoor { pack: 3, door: 903 },
            ],
        );
        let (first, second, third) = match steps.as_slice() {
            [a, b, c] => (a, b, c),
            other => panic!("three steps, got {}", other.len()),
        };
        assert!(first.use_objects.is_empty() && first.await_doors.is_empty());
        assert_eq!(second.use_objects, [900, 902]);
        assert_eq!(second.await_doors, [901]);
        assert!(third.use_objects.is_empty());
        assert_eq!(third.await_doors, [903]);
    }

    #[test]
    fn patrol_is_optional_and_a_spawn_finds_its_pack() {
        let route = parse(&SAMPLE.replace("spawns = [ 102 ]", "spawns = [ 102 ]\npatrol = true"))
            .expect("the sample is a valid route");
        assert_eq!(
            route.packs.iter().map(|p| p.patrol).collect::<Vec<_>>(),
            [false, true, false]
        );
        assert_eq!(route.pack_of_spawn(101).map(|p| p.id), Some(1));
        assert_eq!(route.pack_of_spawn(999), None);
    }

    #[test]
    fn a_map_without_overrides_gets_none() {
        assert!(overrides_for_map(u32::MAX).is_empty());
        assert!(!overrides_for_map(36).is_empty());
    }

    #[test]
    fn every_embedded_route_parses() {
        for (map_id, src, edits) in ROUTE_FILES {
            let route = parse(src).unwrap_or_else(|err| panic!("route for map {map_id}: {err}"));
            assert_eq!(
                route.map_id, *map_id,
                "a route file is filed under its own map"
            );
            let edits =
                parse_edits(edits).unwrap_or_else(|err| panic!("edits for map {map_id}: {err}"));
            edit_overrides(&route, &edits)
                .unwrap_or_else(|err| panic!("edits for map {map_id}: {err}"));
        }
    }

    #[test]
    fn an_off_path_pack_is_left_alone_unless_kept() {
        let route = parse(&SAMPLE.replace(
            "spawns = [ 102 ]",
            "spawns = [ 102 ]\n        off_path = true",
        ))
        .expect("valid");
        let ids = |o: &[RouteOverride]| {
            plan(&route, o)
                .iter()
                .map(|s| s.pack.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&[]), vec![1, 3]);
        assert_eq!(ids(&[RouteOverride::KeepPack(2)]), vec![1, 2, 3]);
        let door = RouteOverride::AwaitDoor { pack: 2, door: 9 };
        assert_eq!(ids(&[door]), vec![1, 2, 3], "a door step keeps its pack");
        assert_eq!(ids(&[door, RouteOverride::SkipPack(2)]), vec![1, 3]);
    }

    #[test]
    fn edits_name_a_pack_by_a_member_spawn_and_round_trip() {
        let route = parse(SAMPLE).expect("valid");
        let at = Point {
            x: 1.5,
            y: -2.0,
            z: 3.25,
        };
        let edits = [
            PackEdit {
                spawn: 101,
                keep: Some(false),
                pull_spot: None,
            },
            PackEdit {
                spawn: 103,
                keep: Some(true),
                pull_spot: Some(at),
            },
        ];
        let text = write_edits(&edits);
        let back = parse_edits(&text).expect("the written file parses");
        assert_eq!(back.len(), 2);
        assert_eq!(back.first(), edits.first());
        assert_eq!(
            edit_overrides(&route, &back).expect("every spawn is in a pack"),
            vec![
                RouteOverride::SkipPack(1),
                RouteOverride::KeepPack(3),
                RouteOverride::PullSpot {
                    pack: 3,
                    at: Point {
                        x: 1.5,
                        y: -2.0,
                        z: 3.2,
                    },
                },
            ]
        );
        let stray = [PackEdit {
            spawn: 999,
            keep: Some(true),
            pull_spot: None,
        }];
        assert!(matches!(
            edit_overrides(&route, &stray),
            Err(RouteError::UnknownSpawn(999))
        ));
    }
}
