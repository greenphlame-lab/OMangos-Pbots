//! The pure half of `route-gen` (design §16 D28): spawns + links + a path oracle in, a dungeon
//! route out. `main.rs` feeds it from the content DB and the instance navmesh; the tests here feed
//! it synthetic spawns and a straight-line oracle.
//!
//! The pipeline, each stage deterministic for the same input:
//!
//! 1. [`cluster`] — spawns into packs: the content's own bonds first (aggro links from
//!    `creature_linking` / `creature_linking_template`, creature spawn groups), then proximity: two
//!    spawns within either one's call-for-help radius come together when one is pulled, and two
//!    within the pack radius ([`DEFAULT_PACK_RADIUS`]) of each other and in sight of each other are
//!    too close to pull apart.
//! 2. [`order`] — the bosses in encounter order are the route's anchors (entrance → boss 1 → boss 2
//!    …); every other pack joins the leg it lengthens least (navmesh path distance) and is cleared in
//!    order of its path distance from that leg's start.
//! 3. [`pull_spot`] — walking back along the path the group arrives by, the first point out of the
//!    pack's own aggro radius and out of reach of every not-yet-cleared creature that could see it
//!    (its aggro radius plus a margin, in line of sight).
//! 4. [`render`] — the TOML the route contract (`playerbot::dungeon_route`) parses.

use std::collections::BTreeMap;
use std::fmt::Write as _;

pub use playerbot::dungeon_route::Point;

/// The radius a creature calls for help in when it is pulled, when its template sets none: the
/// reference's `CreatureFamilyAssistanceRadius` default.
// upstream: classic/src/game/World/World.cpp [World::LoadConfigSettings] (CONFIG_FLOAT_CREATURE_FAMILY_ASSISTANCE_RADIUS)
pub const DEFAULT_ASSIST_RADIUS: f32 = 5.0;

/// How far beyond a not-yet-cleared pack's aggro radius a pull spot must stand: a fight drifts, and
/// a healer stands behind the tank.
pub const THREAT_MARGIN: f32 = 5.0;

/// Two spawns this close (and in sight of each other) are one pack. Not a reference constant: with
/// an 18-yard aggro radius, a creature this near the one being pulled sees the fight start, so the
/// pair cannot be pulled apart from any spot along the way in. Tunable per run (`--pack-radius`).
pub const DEFAULT_PACK_RADIUS: f32 = 10.0;

/// How far back along the way the group came (past the previous pack, if need be) a pull spot may
/// fall: beyond a 30-yard ranged pull, so the tank pulls and backs off to it, but not so far that
/// the pull turns into a long run with the pack on the group's heels.
pub const MAX_PULL_BACK: f32 = 45.0;

/// The step, in yards, at which [`pull_spot`] samples the arrival path.
const SAMPLE_STEP: f32 = 1.0;

/// One creature spawn on the instance map.
#[derive(Debug, Clone, PartialEq)]
pub struct Spawn {
    /// `creature.guid`.
    pub guid: u32,
    /// The spawn's template entry (the lowest `creature_spawn_entry` for a random-entry spawn).
    pub entry: u32,
    /// The template's name.
    pub name: String,
    pub pos: Point,
    /// The aggro radius against an even-level player ([`aggro_radius`]).
    pub aggro: f32,
    /// The call-for-help radius ([`assist_radius`]).
    pub assist: f32,
    /// Walks a waypoint path (`MovementType` 2).
    pub patrol: bool,
    /// Set when the spawn is (or starts) a boss encounter.
    pub boss: Option<BossTag>,
}

/// A boss spawn's encounter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BossTag {
    /// The name written into the route.
    pub name: String,
    /// Clearing order among the bosses (the `instance_encounters` entry); bosses with equal order
    /// fall back to their path distance from the entrance.
    pub order: u32,
}

/// The aggro radius of a creature with template `Detection` `detection` against a player of its
/// own level: the reference's formula at a level difference of 0, without auras, at the default
/// `Rate.Creature.Aggro` of 1.
// upstream: classic/src/game/Entities/Unit.cpp [Unit::GetAttackDistance]
#[must_use]
pub fn aggro_radius(detection: u32) -> f32 {
    // A creature's `GetDetectionRange` is the template's `Detection` (`Creature::UpdateEntry`
    // `SetDetectionRange`). A detection of 0 never aggroes; the 5-yard floor applies only to a
    // non-zero radius.
    if detection == 0 {
        return 0.0;
    }
    f32::from(u16::try_from(detection).unwrap_or(u16::MAX)).max(5.0)
}

/// The radius a creature with template `CallForHelp` `call_for_help` calls for help in.
// upstream: classic/src/game/Entities/Creature.cpp [Creature::CallAssistance]
#[must_use]
pub fn assist_radius(call_for_help: u32) -> f32 {
    if call_for_help > 0 {
        f32::from(u16::try_from(call_for_help).unwrap_or(u16::MAX))
    } else {
        DEFAULT_ASSIST_RADIUS
    }
}

/// The navmesh, as the generator asks it.
pub trait PathOracle {
    /// A walkable path from `from` to `to` (both ends included), or `None` with no route.
    fn path(&mut self, from: Point, to: Point) -> Option<Vec<Point>>;

    /// Whether a creature at `from` sees `to` (a creature aggroes only on what it can see:
    /// `CreatureAI::MoveInLineOfSight` gates on `IsWithinLOSInMap`). Clear sight by default.
    fn line_of_sight(&mut self, from: Point, to: Point) -> bool {
        let _ = (from, to);
        true
    }

    /// The walkable surface height under `at` nearest its `z`, or `None` off the mesh. A pull spot
    /// sampled between two path corners can float above (or sink below) stairs and ramps; it is put
    /// back on the ground before it is written. `at.z` by default.
    fn ground(&mut self, at: Point) -> Option<f32> {
        Some(at.z)
    }

    /// Whether a walk from `from` ends at `to` (within [`ARRIVAL_SLACK`]). The default asks
    /// [`Self::path`].
    fn reaches(&mut self, from: Point, to: Point) -> bool {
        self.path(from, to)
            .and_then(|path| path.last().copied())
            .is_some_and(|end| dist(end, to) <= ARRIVAL_SLACK)
    }
}

/// How close a path's end must come to the point it was asked for to count as reaching it.
pub const ARRIVAL_SLACK: f32 = 3.0;

/// Straight lines, for a map with no navmesh and for tests.
#[derive(Debug, Default, Clone, Copy)]
pub struct StraightLine;

impl PathOracle for StraightLine {
    fn path(&mut self, from: Point, to: Point) -> Option<Vec<Point>> {
        Some(vec![from, to])
    }
}

/// Euclidean distance.
#[must_use]
pub fn dist(a: Point, b: Point) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt()
}

/// A polyline's length.
#[must_use]
pub fn path_len(path: &[Point]) -> f32 {
    path.windows(2)
        .map(|w| match w {
            [a, b] => dist(*a, *b),
            _ => 0.0,
        })
        .sum()
}

/// A pack: indices into the spawn slice, ascending by guid.
#[derive(Debug, Clone, PartialEq)]
pub struct Cluster {
    pub members: Vec<usize>,
}

impl Cluster {
    /// The mean of the members' positions.
    #[must_use]
    pub fn center(&self, spawns: &[Spawn]) -> Point {
        let mut sum = (0.0_f64, 0.0_f64, 0.0_f64);
        let mut n = 0.0_f64;
        for s in self.members.iter().filter_map(|&i| spawns.get(i)) {
            sum.0 += f64::from(s.pos.x);
            sum.1 += f64::from(s.pos.y);
            sum.2 += f64::from(s.pos.z);
            n += 1.0;
        }
        if n == 0.0 {
            return Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            };
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a mean of f32 map coordinates fits an f32"
        )]
        Point {
            x: (sum.0 / n) as f32,
            y: (sum.1 / n) as f32,
            z: (sum.2 / n) as f32,
        }
    }

    /// The member nearest the center (lowest guid on a tie): a real spawn position, so a path to it
    /// ends on the mesh even when the mean of a spread-out pack falls inside a wall.
    #[must_use]
    pub fn anchor(&self, spawns: &[Spawn]) -> Point {
        let center = self.center(spawns);
        self.members
            .iter()
            .filter_map(|&i| spawns.get(i))
            .min_by(|a, b| dist(a.pos, center).total_cmp(&dist(b.pos, center)))
            .map_or(center, |s| s.pos)
    }

    /// The pack's boss: its member with the lowest encounter order.
    #[must_use]
    pub fn boss<'a>(&self, spawns: &'a [Spawn]) -> Option<&'a BossTag> {
        self.members
            .iter()
            .filter_map(|&i| spawns.get(i)?.boss.as_ref())
            .min_by_key(|b| b.order)
    }

    /// Any member walks a waypoint path.
    #[must_use]
    pub fn patrol(&self, spawns: &[Spawn]) -> bool {
        self.members
            .iter()
            .any(|&i| spawns.get(i).is_some_and(|s| s.patrol))
    }

    fn min_guid(&self, spawns: &[Spawn]) -> u32 {
        self.members
            .iter()
            .filter_map(|&i| spawns.get(i).map(|s| s.guid))
            .min()
            .unwrap_or(u32::MAX)
    }
}

/// Union-find over spawn indices.
struct Sets(Vec<usize>);

impl Sets {
    fn find(&mut self, mut i: usize) -> usize {
        while let Some(&parent) = self.0.get(i) {
            if parent == i {
                break;
            }
            // Path halving.
            let grand = self.0.get(parent).copied().unwrap_or(parent);
            if let Some(slot) = self.0.get_mut(i) {
                *slot = grand;
            }
            i = grand;
        }
        i
    }

    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
        if lo != hi
            && let Some(slot) = self.0.get_mut(hi)
        {
            *slot = lo;
        }
    }
}

/// Groups `spawns` into packs. `links` are guid pairs the content binds (an aggro link or a spawn
/// group); a link naming a guid not in `spawns` is ignored. Two spawns also share a pack when they
/// stand within the larger of their call-for-help radii of each other (the reference's
/// `CallAssistance` / `CheckForHelp` reach, sight unchecked: a pulled creature's call carries), or
/// within `pack_radius` of each other with a clear line of sight. Packs come back ordered by their
/// lowest guid, members ascending by guid.
pub fn cluster<O: PathOracle>(
    spawns: &[Spawn],
    links: &[(u32, u32)],
    pack_radius: f32,
    oracle: &mut O,
) -> Vec<Cluster> {
    let mut sets = Sets((0..spawns.len()).collect());
    let index: BTreeMap<u32, usize> = spawns
        .iter()
        .enumerate()
        .map(|(i, s)| (s.guid, i))
        .collect();
    for (a, b) in links {
        if let (Some(&ia), Some(&ib)) = (index.get(a), index.get(b)) {
            sets.union(ia, ib);
        }
    }
    for (i, a) in spawns.iter().enumerate() {
        for (j, b) in spawns.iter().enumerate().skip(i + 1) {
            let d = dist(a.pos, b.pos);
            if d <= a.assist.max(b.assist)
                || (d <= pack_radius && oracle.line_of_sight(a.pos, b.pos))
            {
                sets.union(i, j);
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..spawns.len() {
        let root = sets.find(i);
        groups.entry(root).or_default().push(i);
    }
    let mut packs: Vec<Cluster> = groups
        .into_values()
        .map(|mut members| {
            members.sort_by_key(|&i| spawns.get(i).map_or(u32::MAX, |s| s.guid));
            Cluster { members }
        })
        .collect();
    packs.sort_by_key(|c| c.min_guid(spawns));
    packs
}

/// Path lengths between the route's nodes (node 0 = the entrance, node `k + 1` = pack `k`'s
/// anchor), asked of the oracle once per pair. A pair the navmesh cannot connect falls back to the
/// straight line and is remembered, so the run can name it.
struct Distances<'o, O: PathOracle> {
    nodes: Vec<Point>,
    oracle: &'o mut O,
    known: BTreeMap<(usize, usize), f32>,
    unreachable: Vec<(usize, usize)>,
}

impl<O: PathOracle> Distances<'_, O> {
    fn get(&mut self, a: usize, b: usize) -> f32 {
        if a == b {
            return 0.0;
        }
        let key = (a.min(b), a.max(b));
        if let Some(&d) = self.known.get(&key) {
            return d;
        }
        let (Some(&pa), Some(&pb)) = (self.nodes.get(key.0), self.nodes.get(key.1)) else {
            return f32::INFINITY;
        };
        let d = if let Some(path) = self.oracle.path(pa, pb) {
            path_len(&path)
        } else {
            self.unreachable.push(key);
            dist(pa, pb)
        };
        self.known.insert(key, d);
        d
    }
}

/// The clearing order [`order`] chose.
#[derive(Debug, Clone, PartialEq)]
pub struct Ordering {
    /// Indices into the cluster slice, in clearing order.
    pub order: Vec<usize>,
    /// Packs the navmesh could not route to from somewhere the order needed (indices into the
    /// cluster slice); their distances fell back to straight lines.
    pub unreachable: Vec<usize>,
}

/// Orders `packs` for clearing from `entrance`.
///
/// The boss packs, in encounter order (path distance from the entrance breaking ties, then guid),
/// cut the route into legs: entrance → first boss, first boss → second, and so on. Every other pack
/// joins the leg whose path it lengthens least (`d(start, pack) + d(pack, boss) - d(start, boss)`,
/// the earlier leg on a tie) and, within its leg, is cleared in order of its path distance from the
/// leg's start. With no boss there is one leg, ordered by distance from the entrance.
pub fn order<O: PathOracle>(
    spawns: &[Spawn],
    packs: &[Cluster],
    entrance: Point,
    oracle: &mut O,
) -> Ordering {
    let mut nodes = vec![entrance];
    nodes.extend(packs.iter().map(|c| c.anchor(spawns)));
    let mut d = Distances {
        nodes,
        oracle,
        known: BTreeMap::new(),
        unreachable: Vec::new(),
    };
    let node = |pack: usize| pack + 1;

    let mut bosses: Vec<(u32, f32, u32, usize)> = packs
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.boss(spawns).map(|b| (b.order, i)))
        .map(|(order, i)| {
            let from_entrance = d.get(0, node(i));
            let guid = packs.get(i).map_or(u32::MAX, |c| c.min_guid(spawns));
            (order, from_entrance, guid, i)
        })
        .collect();
    bosses.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));

    // Leg `l` runs from `starts[l]` (a node) to `ends[l]` (a node, or none for the boss-less leg).
    let mut starts = vec![0usize];
    starts.extend(bosses.iter().map(|b| node(b.3)));
    let ends: Vec<Option<usize>> = if bosses.is_empty() {
        vec![None]
    } else {
        bosses.iter().map(|b| Some(node(b.3))).collect()
    };

    let mut legs: Vec<Vec<(f32, u32, usize)>> = vec![Vec::new(); ends.len()];
    for (i, c) in packs.iter().enumerate() {
        if c.boss(spawns).is_some() {
            continue;
        }
        let mut best: Option<(f32, usize)> = None;
        for (l, end) in ends.iter().enumerate() {
            let start = starts.get(l).copied().unwrap_or(0);
            let detour = match end {
                Some(end) => d.get(start, node(i)) + d.get(node(i), *end) - d.get(start, *end),
                None => 0.0,
            };
            if best.is_none_or(|(b, _)| detour < b) {
                best = Some((detour, l));
            }
        }
        let leg = best.map_or(0, |(_, l)| l);
        let start = starts.get(leg).copied().unwrap_or(0);
        let progress = d.get(start, node(i));
        if let Some(bucket) = legs.get_mut(leg) {
            bucket.push((progress, c.min_guid(spawns), i));
        }
    }

    let mut order = Vec::with_capacity(packs.len());
    for (l, mut bucket) in legs.into_iter().enumerate() {
        bucket.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        order.extend(bucket.into_iter().map(|(_, _, i)| i));
        if let Some(boss) = bosses.get(l) {
            order.push(boss.3);
        }
    }

    let mut unreachable: Vec<usize> = d
        .unreachable
        .iter()
        .flat_map(|&(a, b)| [a, b])
        .filter(|&n| n > 0)
        .map(|n| n - 1)
        .collect();
    unreachable.sort_unstable();
    unreachable.dedup();
    Ordering { order, unreachable }
}

/// A chosen pull spot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PullSpot {
    pub at: Point,
    /// No point on the arrival path cleared every threat; `at` is the one that came closest (its
    /// smallest slack over the required distances is the largest).
    pub crowded: bool,
    /// How many yards short of clear a crowded spot is (0 when clear): the reviewer's measure of
    /// how much the pull will drag in.
    pub shortfall: f32,
}

/// Where the tank stands to pull a pack, given `path`, the way the group arrives (from the previous
/// step to the pack's anchor). Walking back from the pack along `path` in one-yard steps, the first
/// point that stands outside every `own` member's aggro radius (by distance alone: the tank must not
/// walk into the pack it means to pull) and out of reach of every `threat` (members of the packs not
/// yet cleared) — further than its aggro radius plus [`THREAT_MARGIN`], or out of its sight. When
/// no point on the path qualifies, the one with the most slack, marked `crowded`.
///
/// Every sample is first put on the ground ([`PathOracle::ground`]), and a spot is only taken when
/// the navmesh reaches it from `reach_from` (the route's entrance; [`PathOracle::reaches`]): a
/// sample between two corners can sit over a hole in the mesh (a ship's deck), which a group cannot
/// stand on. With nothing usable, the start of `path`.
pub fn pull_spot<O: PathOracle>(
    path: &[Point],
    own: &[&Spawn],
    threats: &[&Spawn],
    reach_from: Point,
    oracle: &mut O,
) -> PullSpot {
    let start = path.first().copied().unwrap_or(reach_from);
    let mut crowded: Vec<(f32, Point)> = Vec::new();
    for mut p in samples_backwards(path) {
        if let Some(z) = oracle.ground(p) {
            p.z = z;
        }
        let p = quantize(p);
        let s = slack(p, own, threats, oracle);
        if s > 0.0 {
            if oracle.reaches(reach_from, p) {
                return PullSpot {
                    at: p,
                    crowded: false,
                    shortfall: 0.0,
                };
            }
            continue;
        }
        crowded.push((s, p));
    }
    // The most slack first; a stable sort keeps the nearest-the-pack sample first among equals.
    crowded.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (s, at) = crowded
        .into_iter()
        .find(|&(_, p)| oracle.reaches(reach_from, p))
        .unwrap_or((f32::NEG_INFINITY, start));
    PullSpot {
        at,
        crowded: true,
        shortfall: -s,
    }
}

/// How far `p` clears the pull: the smallest margin over `own`'s aggro radii and over every
/// `threat`'s aggro radius plus [`THREAT_MARGIN`] (a threat out of sight of `p` does not count);
/// positive is clear.
fn slack<O: PathOracle>(p: Point, own: &[&Spawn], threats: &[&Spawn], oracle: &mut O) -> f32 {
    let own_slack = own
        .iter()
        .map(|s| dist(p, s.pos) - s.aggro)
        .fold(f32::INFINITY, f32::min);
    let mut threat_slack = f32::INFINITY;
    for s in threats {
        let reach = dist(p, s.pos) - s.aggro - THREAT_MARGIN;
        // Sight is only worth asking about a creature close enough to matter.
        if reach < threat_slack && (reach > 0.0 || oracle.line_of_sight(s.pos, p)) {
            threat_slack = reach;
        }
    }
    own_slack.min(threat_slack)
}

/// The last `max_len` yards of `trail` (the whole of it when shorter), as a polyline ending where the
/// trail ends.
#[must_use]
pub fn trail_tail(trail: &[Point], max_len: f32) -> Vec<Point> {
    let mut out = Vec::new();
    let Some(&last) = trail.last() else {
        return out;
    };
    out.push(last);
    let mut walked = 0.0_f32;
    for w in trail.windows(2).rev() {
        let [a, b] = w else { continue };
        let len = dist(*a, *b);
        if walked + len >= max_len {
            let f = if len > f32::EPSILON {
                (max_len - walked) / len
            } else {
                0.0
            };
            out.push(Point {
                x: b.x + (a.x - b.x) * f,
                y: b.y + (a.y - b.y) * f,
                z: b.z + (a.z - b.z) * f,
            });
            break;
        }
        walked += len;
        out.push(*a);
    }
    out.reverse();
    out
}

/// Points along `path` from its end back to its start, [`SAMPLE_STEP`] apart, ending with the start.
fn samples_backwards(path: &[Point]) -> Vec<Point> {
    let mut out = Vec::new();
    let mut carry = 0.0_f32; // distance already walked past the last sample
    let Some(&last) = path.last() else {
        return out;
    };
    out.push(last);
    for w in path.windows(2).rev() {
        let [a, b] = w else { continue };
        let len = dist(*a, *b);
        if len <= f32::EPSILON {
            continue;
        }
        let mut t = SAMPLE_STEP - carry;
        while t <= len {
            let f = t / len;
            out.push(Point {
                x: b.x + (a.x - b.x) * f,
                y: b.y + (a.y - b.y) * f,
                z: b.z + (a.z - b.z) * f,
            });
            t += SAMPLE_STEP;
        }
        carry = len - (t - SAMPLE_STEP);
    }
    if let Some(&first) = path.first()
        && out.last().is_none_or(|p| dist(*p, first) > f32::EPSILON)
    {
        out.push(first);
    }
    out
}

/// One pack of a generated route, ready to render.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent review flags of one rendered pack, each its own line in the file"
)]
pub struct RoutePack {
    pub id: u32,
    pub center: Point,
    pub pull_spot: Point,
    pub spawns: Vec<u32>,
    pub boss: Option<String>,
    pub patrol: bool,
    /// The members, `"name xN"`, for the reviewer's comment line.
    pub summary: String,
    /// The pull spot is [`PullSpot::crowded`].
    pub crowded: bool,
    /// [`PullSpot::shortfall`].
    pub shortfall: f32,
    /// The navmesh could not route here.
    pub unreachable: bool,
    /// No member's aggro reach touches the walked path ([`touches_path`]): a group walking from the
    /// entrance through each boss passes it by.
    pub off_path: bool,
}

/// A generated route, ready to render.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub map_id: u32,
    pub name: String,
    pub entrance: Point,
    pub packs: Vec<RoutePack>,
    /// The walked path ([`walked_path`]), at the file's precision.
    pub path: Vec<Point>,
}

/// What [`generate`] works from: the map, its entrance, its spawns and their content links.
#[derive(Debug, Clone, PartialEq)]
pub struct Input<'a> {
    pub map_id: u32,
    pub name: &'a str,
    pub entrance: Point,
    pub spawns: &'a [Spawn],
    pub links: &'a [(u32, u32)],
    /// [`cluster`]'s pack radius.
    pub pack_radius: f32,
}

/// The way a group walks the dungeon: the navmesh path from `entrance` to the first boss, from it
/// to the second, and so on (a straight line for a leg the navmesh cannot route), as one polyline.
pub fn walked_path<O: PathOracle>(entrance: Point, bosses: &[Point], oracle: &mut O) -> Vec<Point> {
    let mut path = vec![entrance];
    let mut from = entrance;
    for &boss in bosses {
        let leg = oracle.path(from, boss).unwrap_or_else(|| vec![from, boss]);
        path.extend(leg.into_iter().skip(1));
        from = boss;
    }
    path
}

/// How far a creature on the walked path drags the pull with it: its aggro reach plus
/// [`THREAT_MARGIN`], the same margin a pull spot keeps from a pack not yet cleared.
fn drag_reach(s: &Spawn) -> f32 {
    s.aggro + THREAT_MARGIN
}

/// Whether a group walking `path` would pull a pack of `members`: some member stands within its
/// aggro reach plus [`THREAT_MARGIN`] (the pull's own drag) of a point of the path, in its sight
/// (a creature aggroes only on what it sees). The path is sampled every [`SAMPLE_STEP`] yards.
pub fn touches_path<O: PathOracle>(members: &[&Spawn], path: &[Point], oracle: &mut O) -> bool {
    let samples = samples_backwards(path);
    members.iter().any(|s| {
        let reach = drag_reach(s);
        samples
            .iter()
            .filter(|p| dist(**p, s.pos) <= reach)
            .any(|p| oracle.line_of_sight(s.pos, *p))
    })
}

/// The whole pipeline: cluster, order, find the walked path (entrance → each boss), mark every pack
/// whose reach does not touch it `off_path`, pick pull spots, number the packs 1.. in clearing
/// order.
///
/// An off-path pack stays in the route, in its place and with its number (so a regenerate keeps
/// the ids the overrides name), but the group never walks to it: the way the group has come (the
/// trail a pull spot may fall back along) runs through the packs it clears only, and an off-path
/// pack — never cleared — is a threat to every pull spot, before it or after.
pub fn generate<O: PathOracle>(input: &Input<'_>, oracle: &mut O) -> Route {
    let Input {
        map_id,
        name,
        entrance,
        spawns,
        links,
        pack_radius,
    } = *input;
    // Everything is computed from the point as written, so a check made here holds for the file.
    let entrance = quantize(entrance);
    let clusters = cluster(spawns, links, pack_radius, oracle);
    let ordering = order(spawns, &clusters, entrance, oracle);
    let boss_stops: Vec<Point> = ordering
        .order
        .iter()
        .filter_map(|&ci| clusters.get(ci))
        .filter(|c| c.boss(spawns).is_some())
        .map(|c| c.anchor(spawns))
        .collect();
    // A dungeon without a boss has no way through to walk: every pack is on it, as before.
    let path: Vec<Point> = if boss_stops.is_empty() {
        Vec::new()
    } else {
        walked_path(entrance, &boss_stops, oracle)
            .into_iter()
            .map(quantize)
            .collect()
    };
    let on_path: Vec<bool> = clusters
        .iter()
        .map(|c| {
            let own: Vec<&Spawn> = c.members.iter().filter_map(|&i| spawns.get(i)).collect();
            path.is_empty() || c.boss(spawns).is_some() || touches_path(&own, &path, oracle)
        })
        .collect();
    let never_cleared: Vec<&Spawn> = clusters
        .iter()
        .zip(&on_path)
        .filter(|(_, on)| !**on)
        .flat_map(|(c, _)| c.members.iter().filter_map(|&i| spawns.get(i)))
        .collect();
    let mut packs = Vec::with_capacity(ordering.order.len());
    let mut prev = entrance;
    // The way the group has come: entrance → every cleared pack. All of it is safe ground (only
    // later packs and the off-path ones are threats), so a pull spot may fall back along it past
    // the last pack.
    let mut trail = vec![entrance];
    for (step, &ci) in ordering.order.iter().enumerate() {
        let Some(c) = clusters.get(ci) else { continue };
        let walked = on_path.get(ci).copied().unwrap_or(true);
        let anchor = c.anchor(spawns);
        let own: Vec<&Spawn> = c.members.iter().filter_map(|&i| spawns.get(i)).collect();
        let mut threats: Vec<&Spawn> = ordering
            .order
            .iter()
            .skip(step + 1)
            .filter(|&&later| on_path.get(later).copied().unwrap_or(true))
            .filter_map(|&later| clusters.get(later))
            .flat_map(|later| later.members.iter().filter_map(|&i| spawns.get(i)))
            .collect();
        threats.extend(
            never_cleared
                .iter()
                .copied()
                .filter(|s| !own.iter().any(|o| o.guid == s.guid)),
        );
        let leg = oracle
            .path(prev, anchor)
            .unwrap_or_else(|| vec![prev, anchor]);
        let mut approach_trail = trail.clone();
        approach_trail.extend(leg.iter().skip(1).copied());
        let approach = trail_tail(&approach_trail, MAX_PULL_BACK);
        let spot = pull_spot(&approach, &own, &threats, entrance, oracle);
        packs.push(RoutePack {
            id: u32::try_from(step + 1).unwrap_or(u32::MAX),
            center: c.center(spawns),
            pull_spot: spot.at,
            spawns: own.iter().map(|s| s.guid).collect(),
            boss: c.boss(spawns).map(|b| b.name.clone()),
            patrol: c.patrol(spawns),
            summary: summary(&own),
            crowded: spot.crowded,
            shortfall: spot.shortfall,
            unreachable: ordering.unreachable.contains(&ci),
            off_path: !walked,
        });
        if walked {
            trail = approach_trail;
            prev = anchor;
        }
    }
    Route {
        map_id,
        name: name.to_owned(),
        entrance,
        packs,
        path,
    }
}

/// `"Defias Miner x2, Defias Overseer"`, names in first-member order.
fn summary(members: &[&Spawn]) -> String {
    let mut counts: Vec<(&str, u32)> = Vec::new();
    for s in members {
        if let Some(entry) = counts.iter_mut().find(|(n, _)| *n == s.name) {
            entry.1 += 1;
        } else {
            counts.push((&s.name, 1));
        }
    }
    counts
        .iter()
        .map(|(n, c)| {
            if *c > 1 {
                format!("{n} x{c}")
            } else {
                (*n).to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `p` at the route file's precision (a tenth of a yard), as [`render`] writes it.
#[must_use]
pub fn quantize(p: Point) -> Point {
    let q = |v: f32| (v * 10.0).round() / 10.0;
    Point {
        x: q(p.x),
        y: q(p.y),
        z: q(p.z),
    }
}

fn point(p: Point) -> String {
    format!("{{ x = {:.1}, y = {:.1}, z = {:.1} }}", p.x, p.y, p.z)
}

fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The route as the contract's TOML, `header` lines first as `#` comments. Each pack carries a
/// comment naming its members (and flagging a crowded pull spot or an unreachable pack) for review.
///
/// The layout is the repository's `taplo fmt` style (`.taplo.toml`: `=` aligned within a table,
/// arrays without inner padding), so a generated file passes `taplo fmt --check` as written.
#[must_use]
pub fn render(route: &Route, header: &[String]) -> String {
    let mut out = String::new();
    for line in header {
        let _ = writeln!(out, "# {line}");
    }
    if !header.is_empty() {
        out.push('\n');
    }
    aligned(
        &mut out,
        &[
            ("map_id", route.map_id.to_string()),
            ("name", quoted(&route.name)),
            ("entrance", point(route.entrance)),
        ],
    );
    // The walked path as an array of tables: a polyline's points are in walking order, and taplo's
    // `reorder_arrays` would sort an inline array of them.
    for (i, p) in route.path.iter().enumerate() {
        out.push('\n');
        if i == 0 {
            out.push_str("# The walked path: entrance → each boss in order, along the navmesh.\n");
        }
        out.push_str("[[path]]\n");
        aligned(
            &mut out,
            &[
                ("x", format!("{:.1}", p.x)),
                ("y", format!("{:.1}", p.y)),
                ("z", format!("{:.1}", p.z)),
            ],
        );
    }
    for pack in &route.packs {
        out.push('\n');
        let mut note = pack.summary.clone();
        if pack.crowded {
            let _ = write!(
                note,
                " (CROWDED pull spot, {:.1} yd short of clear: review)",
                pack.shortfall
            );
        }
        if pack.unreachable {
            note.push_str(" (UNREACHABLE on the navmesh: review)");
        }
        if pack.off_path {
            note.push_str(" (off the path: skipped)");
        }
        let _ = writeln!(out, "# {note}");
        let _ = writeln!(out, "[[pack]]");
        let mut spawns = pack.spawns.clone();
        // taplo's `reorder_arrays`; members already come ascending by guid.
        spawns.sort_unstable();
        let spawns = spawns
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let mut entries = vec![
            ("id", pack.id.to_string()),
            ("center", point(pack.center)),
            ("pull_spot", point(pack.pull_spot)),
            ("spawns", format!("[{spawns}]")),
        ];
        if let Some(boss) = &pack.boss {
            entries.push(("boss", quoted(boss)));
        }
        if pack.patrol {
            entries.push(("patrol", "true".to_owned()));
        }
        if pack.off_path {
            entries.push(("off_path", "true".to_owned()));
        }
        aligned(&mut out, &entries);
    }
    out
}

/// `key = value` lines with the `=` aligned on the longest key, as taplo's `align_entries` writes.
fn aligned(out: &mut String, entries: &[(&str, String)]) {
    let width = entries.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
    for (key, value) in entries {
        let _ = writeln!(out, "{key:<width$} = {value}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f32, y: f32) -> Point {
        Point { x, y, z: 0.0 }
    }

    fn spawn(guid: u32, x: f32, y: f32) -> Spawn {
        Spawn {
            guid,
            entry: 1,
            name: format!("mob{guid}"),
            pos: p(x, y),
            aggro: 18.0,
            assist: DEFAULT_ASSIST_RADIUS,
            patrol: false,
            boss: None,
        }
    }

    fn boss(guid: u32, x: f32, y: f32, name: &str, order: u32) -> Spawn {
        Spawn {
            boss: Some(BossTag {
                name: name.to_owned(),
                order,
            }),
            ..spawn(guid, x, y)
        }
    }

    fn guids(spawns: &[Spawn], c: &Cluster) -> Vec<u32> {
        c.members
            .iter()
            .map(|&i| spawns.get(i).expect("member").guid)
            .collect()
    }

    #[test]
    fn spawns_within_call_for_help_range_share_a_pack_and_farther_ones_do_not() {
        let spawns = [
            spawn(10, 0.0, 0.0),
            spawn(11, 4.9, 0.0),
            spawn(12, 10.0, 0.0),
        ];
        let packs = cluster(&spawns, &[], 0.0, &mut StraightLine);
        assert_eq!(
            packs.iter().map(|c| guids(&spawns, c)).collect::<Vec<_>>(),
            vec![vec![10, 11], vec![12]]
        );
    }

    #[test]
    fn a_wider_call_for_help_radius_reaches_further() {
        let mut far = spawn(12, 10.0, 0.0);
        far.assist = 12.0;
        let spawns = [spawn(10, 0.0, 0.0), far];
        assert_eq!(cluster(&spawns, &[], 0.0, &mut StraightLine).len(), 1);
    }

    #[test]
    fn a_content_link_binds_spawns_however_far_apart_and_chains_transitively() {
        let spawns = [
            spawn(10, 0.0, 0.0),
            spawn(11, 100.0, 0.0),
            spawn(12, 200.0, 0.0),
            spawn(13, 300.0, 0.0),
        ];
        let packs = cluster(
            &spawns,
            &[(11, 10), (12, 11), (99, 13)],
            0.0,
            &mut StraightLine,
        );
        assert_eq!(
            packs.iter().map(|c| guids(&spawns, c)).collect::<Vec<_>>(),
            vec![vec![10, 11, 12], vec![13]]
        );
    }

    /// A straight corridor along +x: entrance at 0, boss A at 100, boss B at 200, a side room off
    /// the first leg, packs given out of order.
    fn corridor() -> Vec<Spawn> {
        vec![
            boss(1, 200.0, 0.0, "B", 2),
            spawn(2, 150.0, 0.0),
            boss(3, 100.0, 0.0, "A", 1),
            spawn(4, 50.0, 0.0),
            spawn(5, 25.0, 0.0),
            spawn(6, 60.0, 30.0),
        ]
    }

    /// A pack whose reach never touches the walked path (entrance → boss) is marked off the path
    /// and skipped by the contract's plan; one beside the path, and the boss, are kept. The path is
    /// written into the file.
    #[test]
    fn a_pack_off_the_walked_path_is_marked_and_skipped() {
        let spawns = vec![
            boss(1, 100.0, 0.0, "A", 1),
            spawn(2, 50.0, 10.0),
            // 60 yards off the corridor: 18 yd of aggro plus the drag margin never reach it.
            spawn(3, 50.0, 60.0),
            // Exactly at the edge of reach plus margin (18 + 5): kept.
            spawn(4, 70.0, -23.0),
        ];
        let route = generate(&input(&spawns, "t"), &mut StraightLine);
        let off = |guid: u32| {
            route
                .packs
                .iter()
                .find(|pack| pack.spawns == [guid])
                .map(|pack| pack.off_path)
        };
        assert_eq!(off(1), Some(false), "the boss");
        assert_eq!(off(2), Some(false), "beside the path");
        assert_eq!(off(3), Some(true), "far off the path");
        assert_eq!(off(4), Some(false), "within reach plus the drag margin");
        assert_eq!(route.path.first(), Some(&p(0.0, 0.0)));
        assert_eq!(route.path.last(), Some(&p(100.0, 0.0)));
        let parsed = playerbot::dungeon_route::parse(&render(&route, &[])).expect("parses");
        assert_eq!(parsed.path.len(), route.path.len());
        let planned: Vec<Vec<u32>> = playerbot::dungeon_route::plan(&parsed, &[])
            .iter()
            .map(|step| step.pack.spawns.clone())
            .collect();
        assert!(!planned.contains(&vec![3]), "{planned:?}");
        assert!(planned.contains(&vec![2]) && planned.contains(&vec![1]));
    }

    /// A pack the group never clears stays a threat to every pull spot, before it or after: the
    /// pull of a kept pack is moved out of an off-path pack's reach.
    #[test]
    fn an_off_path_pack_is_a_threat_to_every_pull_spot() {
        let spawns = vec![
            boss(1, 100.0, 0.0, "A", 1),
            // On the path (20 yd off it), so the group walks out to it and back.
            spawn(2, 60.0, 20.0),
            // A wide-eyed watcher 40 yd off the path (beyond its 30 + 5): never cleared. The
            // generated pull for pack 2, 18 yd back toward the entrance, would stand ~26 yd from it.
            Spawn {
                aggro: 30.0,
                ..spawn(3, 40.0, 40.0)
            },
        ];
        let route = generate(&input(&spawns, "t"), &mut StraightLine);
        let pack = |guid: u32| {
            route
                .packs
                .iter()
                .find(|pack| pack.spawns == [guid])
                .expect("pack")
        };
        assert!(pack(3).off_path);
        let spot = pack(2).pull_spot;
        assert!(
            dist(spot, p(40.0, 40.0)) > 30.0 + THREAT_MARGIN || pack(2).crowded,
            "{spot:?}"
        );
    }

    #[test]
    fn packs_are_cleared_entrance_to_boss_one_leg_at_a_time() {
        let spawns = corridor();
        let packs = cluster(&spawns, &[], 0.0, &mut StraightLine);
        let ordering = order(&spawns, &packs, p(0.0, 0.0), &mut StraightLine);
        let cleared: Vec<u32> = ordering
            .order
            .iter()
            .map(|&i| {
                guids(&spawns, packs.get(i).expect("pack"))
                    .first()
                    .copied()
                    .expect("a pack has members")
            })
            .collect();
        assert_eq!(cleared, vec![5, 4, 6, 3, 2, 1]);
        assert!(ordering.unreachable.is_empty());
    }

    #[test]
    fn bosses_follow_encounter_order_not_distance() {
        // Boss "A" (order 1) stands further from the entrance than "B" (order 2).
        let spawns = vec![boss(1, 50.0, 0.0, "B", 2), boss(2, 100.0, 0.0, "A", 1)];
        let packs = cluster(&spawns, &[], 0.0, &mut StraightLine);
        let ordering = order(&spawns, &packs, p(0.0, 0.0), &mut StraightLine);
        let names: Vec<&str> = ordering
            .order
            .iter()
            .filter_map(|&i| packs.get(i)?.boss(&spawns).map(|b| b.name.as_str()))
            .collect();
        assert_eq!(names, vec!["A", "B"]);
    }

    /// An oracle with a wall: no route to anything with `y > 50`.
    struct Walled;
    impl PathOracle for Walled {
        fn path(&mut self, from: Point, to: Point) -> Option<Vec<Point>> {
            (from.y <= 50.0 && to.y <= 50.0).then(|| vec![from, to])
        }
    }

    #[test]
    fn a_pack_the_navmesh_cannot_reach_is_named() {
        let spawns = vec![spawn(1, 10.0, 0.0), spawn(2, 10.0, 80.0)];
        let packs = cluster(&spawns, &[], 0.0, &mut StraightLine);
        let ordering = order(&spawns, &packs, p(0.0, 0.0), &mut Walled);
        assert_eq!(ordering.unreachable, vec![1]);
        assert_eq!(ordering.order.len(), 2);
    }

    #[test]
    fn the_pull_spot_is_the_nearest_point_back_out_of_the_packs_aggro() {
        let own = spawn(1, 100.0, 0.0);
        let path = [p(0.0, 0.0), p(100.0, 0.0)];
        let spot = pull_spot(&path, &[&own], &[], p(0.0, 0.0), &mut StraightLine);
        assert!(!spot.crowded);
        // 18 yd aggro, one-yard steps: the first sample beyond 18 yd is at 19 yd.
        assert!((spot.at.x - 81.0).abs() < 0.01, "{:?}", spot.at);
    }

    #[test]
    fn the_pull_spot_backs_off_further_to_clear_the_next_packs_aggro_plus_margin() {
        let own = spawn(1, 100.0, 0.0);
        // A later pack beside the path at x = 80: the spot must be > 18 + 5 from it.
        let next = spawn(2, 80.0, 10.0);
        let path = [p(0.0, 0.0), p(100.0, 0.0)];
        let spot = pull_spot(&path, &[&own], &[&next], p(0.0, 0.0), &mut StraightLine);
        assert!(!spot.crowded);
        let clearance = dist(spot.at, next.pos);
        assert!(clearance > 23.0, "{clearance}");
        assert!(
            clearance < 24.5,
            "the first clear sample, not a later one: {clearance}"
        );
        assert!(spot.at.x < 80.0);
    }

    #[test]
    fn with_no_clear_point_the_pull_spot_is_the_least_crowded_one() {
        let own = spawn(1, 30.0, 0.0);
        let next = spawn(2, 0.0, 5.0);
        let path = [p(0.0, 0.0), p(30.0, 0.0)];
        let spot = pull_spot(&path, &[&own], &[&next], p(0.0, 0.0), &mut StraightLine);
        assert!(spot.crowded);
        // The slack against its own pack (12 - x) and against the next one (|(x, -5)| - 23) are
        // equal near x = 17: the best compromise, at neither end of the path.
        assert!(spot.at.x > 15.5 && spot.at.x < 18.5, "{:?}", spot.at);
    }

    #[test]
    fn samples_walk_back_one_yard_at_a_time_across_segments() {
        let samples = samples_backwards(&[p(0.0, 0.0), p(1.5, 0.0), p(3.0, 0.0)]);
        let xs: Vec<f32> = samples.iter().map(|s| s.x).collect();
        assert_eq!(xs.len(), 4, "{xs:?}");
        for (got, want) in xs.iter().zip([3.0, 2.0, 1.0, 0.0]) {
            assert!((got - want).abs() < 0.01, "{xs:?}");
        }
    }

    /// Sight is blocked across the line `x = 50` (a wall); paths go straight.
    struct WallAtFifty;
    impl PathOracle for WallAtFifty {
        fn path(&mut self, from: Point, to: Point) -> Option<Vec<Point>> {
            Some(vec![from, to])
        }
        fn line_of_sight(&mut self, from: Point, to: Point) -> bool {
            (from.x < 50.0) == (to.x < 50.0)
        }
    }

    #[test]
    fn spawns_within_the_pack_radius_share_a_pack_only_in_sight_of_each_other() {
        let spawns = [
            spawn(10, 45.0, 0.0),
            spawn(11, 53.0, 0.0),
            spawn(12, 61.0, 0.0),
        ];
        // 8 yd apart: within a 10-yard pack radius, beyond the 5-yard call for help.
        assert_eq!(cluster(&spawns, &[], 10.0, &mut StraightLine).len(), 1);
        assert_eq!(cluster(&spawns, &[], 7.0, &mut StraightLine).len(), 3);
        // The wall between 10 and 11 splits them; 11 and 12 still see each other.
        let walled = cluster(&spawns, &[], 10.0, &mut WallAtFifty);
        assert_eq!(
            walled.iter().map(|c| guids(&spawns, c)).collect::<Vec<_>>(),
            vec![vec![10], vec![11, 12]]
        );
    }

    /// Sight is blocked across the line `y = 5` (a corridor wall).
    struct WallAlongY;
    impl PathOracle for WallAlongY {
        fn path(&mut self, from: Point, to: Point) -> Option<Vec<Point>> {
            Some(vec![from, to])
        }
        fn line_of_sight(&mut self, from: Point, to: Point) -> bool {
            (from.y < 5.0) == (to.y < 5.0)
        }
    }

    #[test]
    fn a_threat_behind_a_wall_does_not_push_the_pull_spot_back() {
        let own = spawn(1, 40.0, 0.0);
        // 12 yd off the corridor, behind its wall.
        let hidden = spawn(2, 25.0, 12.0);
        let path = [p(0.0, 0.0), p(40.0, 0.0)];
        let unseen = pull_spot(&path, &[&own], &[&hidden], p(0.0, 0.0), &mut WallAlongY);
        assert!(!unseen.crowded);
        assert!((unseen.at.x - 21.0).abs() < 0.01, "{:?}", unseen.at);
        // In sight, the same creature pushes the spot back past 23 yd from it: to x = 5.
        let seen = pull_spot(&path, &[&own], &[&hidden], p(0.0, 0.0), &mut StraightLine);
        assert!(!seen.crowded);
        assert!((seen.at.x - 5.0).abs() < 0.01, "{seen:?}");
    }

    /// A hole in the mesh over `x` in 15..=25: a walk there ends on the floor below; elsewhere the
    /// ground is at z = 0 whatever height is asked.
    struct HoleInTheDeck;
    impl PathOracle for HoleInTheDeck {
        fn path(&mut self, from: Point, to: Point) -> Option<Vec<Point>> {
            let end = if (15.0..=25.0).contains(&to.x) {
                Point { z: -30.0, ..to }
            } else {
                to
            };
            Some(vec![from, end])
        }
        fn ground(&mut self, _at: Point) -> Option<f32> {
            Some(0.0)
        }
    }

    #[test]
    fn a_pull_spot_over_a_hole_in_the_mesh_is_passed_over_and_samples_are_grounded() {
        let own = spawn(1, 40.0, 0.0);
        // Arriving along a path that floats 2 yd up: samples go back to the ground.
        let path = [
            Point {
                x: 0.0,
                y: 0.0,
                z: 2.0,
            },
            Point {
                x: 40.0,
                y: 0.0,
                z: 2.0,
            },
        ];
        let spot = pull_spot(&path, &[&own], &[], p(0.0, 0.0), &mut HoleInTheDeck);
        assert!(!spot.crowded);
        // 21 would be the first clear sample; 21..=15 are over the hole, so 14.
        assert!((spot.at.x - 14.0).abs() < 0.01, "{:?}", spot.at);
        assert!(spot.at.z.abs() < f32::EPSILON, "grounded: {:?}", spot.at);
    }

    #[test]
    fn the_trail_tail_is_the_last_stretch_walked() {
        let trail = [p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0)];
        let stretch = trail_tail(&trail, 15.0);
        assert_eq!(stretch.len(), 3, "{stretch:?}");
        let first = stretch.first().copied().expect("a stretch");
        assert!(
            (first.x - 5.0).abs() < 0.01 && first.y.abs() < 0.01,
            "{stretch:?}"
        );
        assert_eq!(stretch.last().copied(), Some(p(10.0, 10.0)));
        assert_eq!(trail_tail(&trail, 100.0), trail.to_vec());
    }

    #[test]
    fn a_pull_spot_falls_back_past_the_previous_pack_when_the_last_leg_is_too_short() {
        // Pack 2 stands 15 yd past pack 1: its 18-yard aggro reaches back over the whole leg from
        // pack 1, so the spot is on the way in to pack 1, which is cleared by then.
        let spawns = [spawn(1, 30.0, 0.0), spawn(2, 45.0, 0.0)];
        let route = generate(&input(&spawns, "t"), &mut StraightLine);
        let second = route.packs.get(1).expect("two packs");
        assert_eq!(second.spawns, [2]);
        assert!(!second.crowded);
        assert!(
            (second.pull_spot.x - 26.0).abs() < 0.01,
            "{:?}",
            second.pull_spot
        );
    }

    fn input<'a>(spawns: &'a [Spawn], name: &'a str) -> Input<'a> {
        Input {
            map_id: 36,
            name,
            entrance: p(0.0, 0.0),
            spawns,
            links: &[],
            pack_radius: 0.0,
        }
    }

    #[test]
    fn a_generated_route_renders_to_a_file_the_contract_parses_and_is_stable() {
        let spawns = corridor();
        let route = generate(&input(&spawns, "Test \"Mines\""), &mut StraightLine);
        let text = render(&route, &["generated".to_owned()]);
        let parsed = playerbot::dungeon_route::parse(&text).expect("contract parses the output");
        assert_eq!(parsed.name, "Test \"Mines\"");
        assert_eq!(
            parsed.packs.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5, 6]
        );
        assert_eq!(
            parsed
                .packs
                .iter()
                .filter_map(|p| p.boss.as_deref())
                .collect::<Vec<_>>(),
            vec!["A", "B"]
        );
        let again = render(
            &generate(&input(&spawns, "Test \"Mines\""), &mut StraightLine),
            &["generated".to_owned()],
        );
        assert_eq!(text, again, "the same input renders byte-identically");
    }

    #[test]
    fn aggro_and_assist_radii_follow_the_reference() {
        assert!((aggro_radius(18) - 18.0).abs() < f32::EPSILON);
        assert!((aggro_radius(2) - 5.0).abs() < f32::EPSILON);
        assert!(aggro_radius(0).abs() < f32::EPSILON);
        assert!((assist_radius(0) - DEFAULT_ASSIST_RADIUS).abs() < f32::EPSILON);
        assert!((assist_radius(8) - 8.0).abs() < f32::EPSILON);
    }
}
