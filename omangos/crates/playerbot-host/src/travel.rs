//! World-wide travel-destination index for the bot travel strategy.
//!
//! The bot travel system (`ChooseTravelTarget` → [`World::find_travel_dests`]) asks "where are the
//! nearest destinations of purpose X" — quest givers, grind mobs, vendors, repair/trainer/auction
//! NPCs, and so on. Upstream answers this from `sTravelMgr`, a process-wide index of every
//! quest-relation / spawn / area, partitioned by distance.
//!
//! Here the equivalent index is built once at world boot from the world DB and held in a
//! [`OnceLock`] (the same pattern as [`crate::fishing`] and the item pool), so the in-map bot tick —
//! which has no DB pool — can answer the query cheaply in memory. Destinations are bucketed by map;
//! a query scans the bot's map (the consumer prefers same-map destinations), filtering by purpose
//! and distance.
//!
//! upstream: `TravelMgr` (the destination index behind `RequestTravelTargetAction`).

use std::collections::{HashMap, HashSet};

use playerbot_world::{BotTravelDest, ZoneTeam};
use sqlx::PgPool;

/// `TravelDestinationPurpose` bitmask values, mirroring
/// `crates/playerbot/src/travel/destination.rs::TravelPurpose` (the consumer's flags). Only the
/// purposes this index can source from creature spawns are listed; the AI passes the same bits.
mod purpose {
    pub const QUEST_GIVER: u32 = 1 << 0;
    /// Quest objective `n` (1..=4) is `QUEST_OBJECTIVE1 << (n - 1)`.
    pub const QUEST_OBJECTIVE1: u32 = 1 << 1;
    pub const QUEST_ALL_OBJ: u32 = 0b1_1110;
    pub const QUEST_TAKER: u32 = 1 << 5;
    pub const GENERIC_RPG: u32 = 1 << 6;
    pub const TRAINER: u32 = 1 << 7;
    pub const REPAIR: u32 = 1 << 8;
    pub const VENDOR: u32 = 1 << 9;
    pub const AH: u32 = 1 << 10;
    pub const GRIND: u32 = 1 << 12;
    pub const BOSS: u32 = 1 << 13;
    pub const GATHER_MINING: u32 = 1 << 15;
    pub const GATHER_HERBALISM: u32 = 1 << 16;
    pub const EXPLORE: u32 = 1 << 18;
    pub const TABARD: u32 = 1 << 19;
    pub const PETITIONER: u32 = 1 << 20;
    /// An innkeeper — a town anchor for the population model (not a travel purpose).
    pub const INN: u32 = 1 << 21;
    /// A flight master — a town anchor for the population model (not a travel purpose).
    pub const FLIGHT: u32 = 1 << 22;
}

/// The town anchors the population model stands its town bots by: innkeepers, flight masters,
/// auctioneers and bankers (design D22).
const TOWN_ANCHOR_MASK: u32 = purpose::INN | purpose::FLIGHT | purpose::AH | purpose::GENERIC_RPG;

/// `gameobject_template.type` for a `CHEST` (gather nodes are chests with a gathering lock).
const GO_TYPE_CHEST: i16 = 3;
/// `LockType` skill ids for the gathering professions. upstream: `SkillByLockType`.
const LOCK_TYPE_HERBALISM: u32 = 2;
const LOCK_TYPE_MINING: u32 = 3;

/// `creature_template.npcflags` bits (mangos vanilla), matching `world::npcflag`.
mod npcflag {
    pub const VENDOR: u32 = 0x0004;
    pub const FLIGHTMASTER: u32 = 0x0008;
    pub const INNKEEPER: u32 = 0x0080;
    pub const TRAINER: u32 = 0x0010;
    pub const BANKER: u32 = 0x0100;
    pub const PETITIONER: u32 = 0x0200;
    pub const TABARDDESIGNER: u32 = 0x0400;
    pub const AUCTIONEER: u32 = 0x1000;
    pub const REPAIR: u32 = 0x4000;
}

/// `creature_template.creaturetype` value for a critter (no loot, never a travel target).
const CREATURE_TYPE_CRITTER: i16 = 8;

/// Maximum levels ABOVE the bot for grind/boss travel destinations. Lower bound uses Vanilla's
/// exact `gray_level(bot_level)` so bots are never routed to grey 0-XP mobs unless their caller
/// explicitly passes a reduced recovery level (`StruggleLevelDrop`).
const GRIND_BAND_ABOVE: i16 = 2;

/// Service purposes (vendor / repair / trainer / AH / banker-RPG / tabard / petitioner / inn) —
/// the "walk into a town and use an NPC" destinations. These are the ones gated by the bot's
/// FACTION (never route into an enemy-faction town whose guards would kill the bot) and by the
/// surrounding ZONE LEVEL (never send a low bot into a lethal over-level zone for an errand).
/// Grind/boss carry their own level band; quests are already faction-filtered by the bot's quest
/// log; gather nodes are skill-banded — so none of those need this gate.
const SERVICE_MASK: u32 = purpose::VENDOR
    | purpose::REPAIR
    | purpose::TRAINER
    | purpose::AH
    | purpose::GENERIC_RPG
    | purpose::TABARD
    | purpose::PETITIONER
    | purpose::INN;

/// Representative player faction-template ids for the two teams — Human (Alliance) and Orc (Horde).
/// Every race of a team shares the same friend/enemy reaction with a service NPC's faction, so one
/// proxy per side is enough to precompute "is this town hostile to an Alliance / a Horde bot".
/// upstream: `FactionTemplate.dbc` player-race templates.
const PLAYER_FT_ALLIANCE: u32 = 1;
const PLAYER_FT_HORDE: u32 = 2;

/// How far ABOVE the bot's level the surrounding zone may be before a service destination there is
/// suppressed (the bot would die crossing the zone to reach it). A low bot with every local service
/// gated out falls through to the capital-loiter, which walks it home to a safe friendly city.
const SERVICE_ZONE_LEVEL_MARGIN: i16 = 8;

/// A quest destination with a mob more than this many levels above the bot within
/// [`SPOT_DANGER_RADIUS`] of it is not for a lone bot (design D23): the 1.12 client cons a mob three
/// or more levels up orange — it hits hard and it aggroes from further off.
const SPOT_DANGER_LEVELS: i16 = 2;

/// The yards round a quest destination whose mobs a bot working it meets ([`SPOT_DANGER_LEVELS`]):
/// the spot's own pull area.
const SPOT_DANGER_RADIUS: f32 = 45.0;

/// Patrol/aggro buffer (yards) around an enemy-faction town guard (e.g. Ghost Walker Brave lv50,
/// Tarren Mill Deathguard lv55, Southshore Guard lv55) inside which opposing-faction bots should
/// not be routed to grind, quest, gather, or death-loop-rescue.
const ENEMY_GUARD_RADIUS: f32 = 120.0;

/// Grid cell (world units) for the per-map surrounding-grind-level lookup that tags each service
/// destination with its `zone_level`. ~ one-third of a 533yd map tile; a service samples its own
/// cell + the 8 neighbours (≈600yd), enough to see the zone's mobs without reaching the next zone.
const ZONE_LEVEL_CELL: f32 = 200.0;

/// One indexed destination: a creature spawn position tagged with the purposes it serves, the quest
/// it belongs to (for a quest-relation destination), and the creature's mid-level (for a grind/boss
/// destination — `0` for services, quests and gather nodes, which carry no level gate).
#[derive(Debug, Clone, Copy, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "four independent per-faction hostility/friendliness flags precomputed from FactionTemplate.dbc"
)]
struct TravelEntry {
    purpose: u32,
    entry: i32,
    quest_id: u32,
    level: u8,
    /// For a gather node, the gathering skill value the lock requires; `0` for every other
    /// destination (services, quests, grind/boss). Lets the consumer band a gatherer by skill.
    required_skill: u16,
    /// Whether this destination's NPC faction is HOSTILE to an Alliance / a Horde bot (guards would
    /// attack). Precomputed from `creature_template.faction` via `FactionTemplate.dbc` at build.
    /// Consulted for [`SERVICE_MASK`] purposes.
    hostile_alliance: bool,
    hostile_horde: bool,
    /// Whether this destination's NPC faction is FRIENDLY to an Alliance / a Horde bot (cannot be
    /// attacked). Precomputed from `creature_template.faction` via `FactionTemplate.dbc` at build.
    /// Consulted for `GRIND | BOSS` queries so friendly city/town NPCs (e.g. Lord Gregor Lescovar,
    /// Rob Bridenbecker, Gnomeregan Evacuees) are never returned as grind targets for their own side.
    friendly_alliance: bool,
    friendly_horde: bool,
    /// The representative level of the grind mobs SURROUNDING a service destination (median of the
    /// mobs in its grid neighbourhood) — the "how dangerous is this zone" gate. `0` when no grind
    /// mobs are nearby (a safe hub / deep in a city) → ungated. Only set for [`SERVICE_MASK`] dests.
    zone_level: u8,
    /// For a quest giver / quest objective destination: who the quest is for and what it takes
    /// ([`QuestGate`]). `None` for every other destination.
    quest: Option<QuestGate>,
    /// For a quest giver / quest objective destination: the level of the highest-level mob spawned
    /// within [`SPOT_DANGER_RADIUS`] of it (`0` when none) — a Young Wolf objective spawned among
    /// Mangy Wolves five levels above it is no place for a level-1 bot. `0` for other destinations.
    danger_level: u8,
    /// Highest-level opposing-faction guard (`lootid == 0`, hostile to one side only) spawned
    /// within [`ENEMY_GUARD_RADIUS`] of this destination — keeps Alliance bots out of Ghost Walker
    /// Post / Tarren Mill guard range and Horde bots out of Southshore / Nijel's Point guard range.
    guard_danger_alliance: u8,
    guard_danger_horde: u8,
    /// Whose land the destination is on — the `AreaTable` team of its zone, tagged at build
    /// ([`crate::area_team`]). A bot is never routed onto the other side's land, for any purpose.
    zone_team: ZoneTeam,
    /// For a class trainer (`trainertype == 0`), the class id taught (`creature_template.trainerclass`);
    /// `0` for non-class trainers (professions, riding, pets) and all other destinations.
    trainer_class: u8,
    x: f32,
    y: f32,
    z: f32,
}

/// What a quest asks of the bot routed to one of its givers or objectives — the plausible-questing
/// gate (design D23): only quests available to the bot's level and side, that a lone bot can do,
/// whose objective mobs it can fight. upstream: `QuestObjectiveTravelDestination::IsPossible` /
/// `QuestRelationTravelDestination::IsPossible`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct QuestGate {
    /// `quest_template.minlevel`.
    min_level: u8,
    /// `quest_template.questlevel`; `0` scales with the player (no upper gate).
    quest_level: u8,
    /// Bit 0: Alliance may take it; bit 1: Horde may.
    teams: u8,
    /// An elite / dungeon / raid quest: not for a lone bot.
    group: bool,
    /// For a creature objective: the mob's level band and rank; `None` for a giver or an object.
    mob: Option<(u8, u8, u8)>,
}

/// `RequiredRaces` bits of the Alliance races (human, dwarf, night elf, gnome).
const RACEMASK_ALLIANCE: i64 = 0x01 | 0x04 | 0x08 | 0x40;
/// `RequiredRaces` bits of the Horde races (orc, undead, tauren, troll).
const RACEMASK_HORDE: i64 = 0x02 | 0x10 | 0x20 | 0x80;
/// `QuestTypes` a lone bot leaves alone: `QUEST_TYPE_ELITE`, `QUEST_TYPE_RAID`, `QUEST_TYPE_DUNGEON`.
const GROUP_QUEST_TYPES: [i64; 3] = [1, 62, 81];
/// `ITEM_CLASS_QUEST`.
const ITEM_CLASS_QUEST: i16 = 12;
/// A loot-objective source counts when the item drops more often than this (percent) — or is a
/// quest item. upstream: `EntryQuestRelationMapValue` (`loot chance > 5.0f`).
const MIN_LOOT_CHANCE: f32 = 5.0;

/// The 1.12 grey level (`MaNGOS::XP::GetGrayLevel`): a quest at or below it is trivial.
fn gray_level(level: u8) -> u8 {
    let lvl = u32::from(level);
    let gray = match lvl {
        0..=5 => 0,
        6..=39 => lvl - 5 - lvl / 10,
        40..=59 => lvl - 1 - lvl / 5,
        _ => lvl - 9,
    };
    u8::try_from(gray).unwrap_or(0)
}

impl QuestGate {
    /// Whether a lone bot of `level` on `team` (`0` Alliance, `1` Horde) would plausibly be doing
    /// this quest: it may take it (level, side), it is not trivial or more than a level above it,
    /// it is not a group quest, and an objective's mobs are normal and not over its level.
    /// upstream: `QuestObjectiveTravelDestination::IsPossible` (`GetQuestLevel() > level + 1`,
    /// `MaxLevel - level > 4`, `Rank > CREATURE_ELITE_NORMAL`, `QUEST_TYPE_ELITE/DUNGEON/RAID`).
    fn fits(self, level: u8, team: u8) -> bool {
        let team_bit = match team {
            0 => 0b01,
            1 => 0b10,
            _ => 0b11,
        };
        if self.teams & team_bit == 0 || self.group || self.min_level > level {
            return false;
        }
        if self.quest_level > 0
            && (self.quest_level > level.saturating_add(1) || self.quest_level <= gray_level(level))
        {
            return false;
        }
        match self.mob {
            Some((min, max, rank)) => rank == 0 && min <= level && max <= level.saturating_add(2),
            None => true,
        }
    }
}

/// The world-wide destination index: per-map destination lists, plus a zone-name → centre lookup
/// for explore destinations.
#[derive(Debug, Default)]
pub struct TravelIndex {
    by_map: HashMap<u32, Vec<TravelEntry>>,
    /// Lowercased zone name → a ground position in that zone `(map, x, y, z)`.
    explore: HashMap<String, (u32, f32, f32, f32)>,
    /// Per-map spatial grids over `by_map`, built on the first query (the entries never change
    /// after the index is built).
    grids: std::sync::OnceLock<HashMap<u32, MapGrid>>,
}

/// Edge (yards) of a [`MapGrid`] cell.
const GRID_CELL: f32 = 256.0;

/// Positions are clamped to this many yards from the origin before they are bucketed, so a stray
/// coordinate cannot blow a grid up. Every continent lies inside ±17,067 yards. Clamping is
/// 1-Lipschitz, so a distance measured between clamped points never exceeds the real one and the
/// nearest-first search's lower bounds stay valid.
const GRID_LIMIT: f32 = 20_480.0;

/// The grid cell a position falls in (after [`GRID_LIMIT`] clamping).
#[expect(
    clippy::cast_possible_truncation,
    reason = "a clamped coordinate over the cell edge is within ±80, far inside an i32"
)]
fn grid_cell(x: f32, y: f32) -> (i32, i32) {
    let axis = |v: f32| (v.clamp(-GRID_LIMIT, GRID_LIMIT) / GRID_CELL).floor() as i32;
    (axis(x), axis(y))
}

/// One cell of a [`MapGrid`]: the map's entries that fall in it (ascending list indices) and the
/// union of their purposes, so a query skips a cell that holds nothing it asks for.
#[derive(Debug, Default, Clone)]
struct GridCell {
    purposes: u32,
    entries: Vec<u32>,
}

/// A uniform grid over one map's destinations. Queries used to scan all ~600,000 destinations
/// (every map, for the cross-map fallback) for each pick; the grid lets them visit only the cells
/// near the bot and only the cells holding the purposes asked for.
#[derive(Debug, Default)]
struct MapGrid {
    /// Cell coordinates of the bottom-left cell.
    min: (i32, i32),
    /// Cell coordinates of the top-right cell.
    max: (i32, i32),
    /// Row-major cells, `(max.0 - min.0 + 1)` wide.
    cells: Vec<GridCell>,
}

impl MapGrid {
    fn build(entries: &[TravelEntry]) -> Self {
        let mut min = (i32::MAX, i32::MAX);
        let mut max = (i32::MIN, i32::MIN);
        for entry in entries {
            let (cx, cy) = grid_cell(entry.x, entry.y);
            min = (min.0.min(cx), min.1.min(cy));
            max = (max.0.max(cx), max.1.max(cy));
        }
        if entries.is_empty() {
            return Self::default();
        }
        let width = usize::try_from(max.0 - min.0 + 1).unwrap_or(0);
        let height = usize::try_from(max.1 - min.1 + 1).unwrap_or(0);
        let mut grid = Self {
            min,
            max,
            cells: vec![GridCell::default(); width * height],
        };
        for (index, entry) in entries.iter().enumerate() {
            let (cx, cy) = grid_cell(entry.x, entry.y);
            if let (Some(slot), Ok(index)) = (grid.slot(cx, cy), u32::try_from(index))
                && let Some(cell) = grid.cells.get_mut(slot)
            {
                cell.purposes |= entry.purpose;
                cell.entries.push(index);
            }
        }
        grid
    }

    /// The `cells` slot of cell `(cx, cy)`, or `None` outside the grid.
    fn slot(&self, cx: i32, cy: i32) -> Option<usize> {
        if self.cells.is_empty()
            || cx < self.min.0
            || cx > self.max.0
            || cy < self.min.1
            || cy > self.max.1
        {
            return None;
        }
        let width = usize::try_from(self.max.0 - self.min.0 + 1).ok()?;
        let col = usize::try_from(cx - self.min.0).ok()?;
        let row = usize::try_from(cy - self.min.1).ok()?;
        Some(row * width + col)
    }

    /// Calls `visit` with the list index of every entry in cell `(cx, cy)`, if the cell holds any
    /// entry with a purpose in `purpose_flags`.
    fn visit_cell(&self, cx: i32, cy: i32, purpose_flags: u32, visit: &mut impl FnMut(u32)) {
        if let Some(cell) = self.slot(cx, cy).and_then(|slot| self.cells.get(slot))
            && cell.purposes & purpose_flags != 0
        {
            for &index in &cell.entries {
                visit(index);
            }
        }
    }

    /// Calls `visit` for every entry in the cells overlapping the square of half-side `range`
    /// around `(x, y)` (a superset of the entries within `range`), skipping cells with none of
    /// `purpose_flags`.
    fn visit_square(
        &self,
        x: f32,
        y: f32,
        range: f32,
        purpose_flags: u32,
        mut visit: impl FnMut(u32),
    ) {
        if self.cells.is_empty() {
            return;
        }
        let (lo_x, lo_y) = grid_cell(x - range, y - range);
        let (hi_x, hi_y) = grid_cell(x + range, y + range);
        for cy in lo_y.max(self.min.1)..=hi_y.min(self.max.1) {
            for cx in lo_x.max(self.min.0)..=hi_x.min(self.max.0) {
                self.visit_cell(cx, cy, purpose_flags, &mut visit);
            }
        }
    }

    /// Up to `count` entries `accept` takes, nearest `(x, y)` first, ties in list order: exactly
    /// the head of "every accepted entry sorted by distance". Walks rings of cells outward from
    /// the cell holding `(x, y)` and stops once no unvisited cell can hold anything nearer than
    /// the `count`-th best so far.
    fn nearest<'a>(
        &self,
        entries: &'a [TravelEntry],
        x: f32,
        y: f32,
        count: usize,
        purpose_flags: u32,
        accept: &impl Fn(&TravelEntry) -> bool,
    ) -> Vec<&'a TravelEntry> {
        if self.cells.is_empty() || count == 0 {
            return Vec::new();
        }
        let (ox, oy) = grid_cell(x, y);
        let reach = [
            ox - self.min.0,
            self.max.0 - ox,
            oy - self.min.1,
            self.max.1 - oy,
        ]
        .into_iter()
        .map(i32::abs)
        .max()
        .unwrap_or(0);
        let by_distance = |a: &(f32, u32), b: &(f32, u32)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
        let mut found: Vec<(f32, u32)> = Vec::new();
        let mut ring_entries: Vec<u32> = Vec::new();
        for ring in 0..=reach {
            if ring >= 2 && found.len() >= count {
                // Ring `r` lies more than `(r - 1)` cells from the origin cell, so nothing left to
                // visit can beat the `count`-th best once that gap is wider than it.
                found.sort_by(by_distance);
                found.truncate(count);
                let gap = f32::from(u16::try_from(ring - 1).unwrap_or(u16::MAX)) * GRID_CELL;
                if found
                    .last()
                    .is_some_and(|&(dist_sq, _)| gap * gap > dist_sq)
                {
                    break;
                }
            }
            ring_entries.clear();
            let mut gather = |index: u32| ring_entries.push(index);
            if ring == 0 {
                self.visit_cell(ox, oy, purpose_flags, &mut gather);
            } else {
                // The ring's top and bottom rows, then its side columns without their corners.
                for cx in (ox - ring).max(self.min.0)..=(ox + ring).min(self.max.0) {
                    self.visit_cell(cx, oy - ring, purpose_flags, &mut gather);
                    self.visit_cell(cx, oy + ring, purpose_flags, &mut gather);
                }
                for cy in (oy - ring + 1).max(self.min.1)..=(oy + ring - 1).min(self.max.1) {
                    self.visit_cell(ox - ring, cy, purpose_flags, &mut gather);
                    self.visit_cell(ox + ring, cy, purpose_flags, &mut gather);
                }
            }
            for &index in &ring_entries {
                if let Some(entry) = usize::try_from(index).ok().and_then(|i| entries.get(i))
                    && accept(entry)
                {
                    found.push(((entry.x - x).powi(2) + (entry.y - y).powi(2), index));
                }
            }
        }
        found.sort_by(by_distance);
        found.truncate(count);
        found
            .into_iter()
            .filter_map(|(_, index)| usize::try_from(index).ok().and_then(|i| entries.get(i)))
            .collect()
    }
}

impl TravelIndex {
    /// Total indexed destinations (for the boot log).
    fn len(&self) -> usize {
        self.by_map.values().map(Vec::len).sum()
    }

    /// Up to `max_results` destinations on the bot's `map` matching `accept`, within `max_range` of
    /// `(cx, cy)`, nearest first; then a small deterministic sample of matching destinations on
    /// OTHER maps appended (so the consumer's cross-continent fallback has reachable candidates —
    /// it prefers same-map and only reaches for a cross-map point when no same-map one works, then
    /// boards a boat/zeppelin via `CrossContinentTravel`). Mirrors `TravelMgr::GetDestinations`
    /// across the world.
    #[expect(
        clippy::too_many_arguments,
        reason = "the filter, the purpose flags it filters on, and the centre/range/limit of the search"
    )]
    fn query(
        &self,
        accept: impl Fn(&TravelEntry) -> bool,
        purpose_flags: u32,
        map: u32,
        cx: f32,
        cy: f32,
        max_range: f32,
        max_results: u32,
    ) -> Vec<BotTravelDest> {
        /// Cap on the cross-map candidates appended for the consumer's fallback.
        const CROSS_MAP_CAP: usize = 16;
        let to_dest = |dest_map: u32, entry: &TravelEntry| BotTravelDest {
            entry: entry.entry,
            quest_id: entry.quest_id,
            purpose: entry.purpose,
            map_id: dest_map,
            x: entry.x,
            y: entry.y,
            z: entry.z,
            required_skill: entry.required_skill,
        };
        let grids = self.grids();

        // Same-map: within range, nearest first (ties in list order), capped at `max_results`.
        let max_sq = max_range * max_range;
        let mut same: Vec<(f32, u32, &TravelEntry)> = Vec::new();
        if let (Some(entries), Some(grid)) = (self.by_map.get(&map), grids.get(&map)) {
            grid.visit_square(cx, cy, max_range, purpose_flags, |index| {
                if let Some(entry) = usize::try_from(index).ok().and_then(|i| entries.get(i)) {
                    let dist_sq = (entry.x - cx).powi(2) + (entry.y - cy).powi(2);
                    if dist_sq <= max_sq && accept(entry) {
                        same.push((dist_sq, index, entry));
                    }
                }
            });
        }
        same.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        same.truncate(max_results as usize);
        let mut out: Vec<BotTravelDest> = same
            .into_iter()
            .map(|(_, _, entry)| to_dest(map, entry))
            .collect();

        // Cross-map fallback: matching destinations on other maps, ordered by (map, in-map
        // distance, list order) for determinism — cross-map distance is undefined, so this is just
        // a stable "try first" order; `CrossContinentTravel` decides actual reachability.
        let mut others: Vec<u32> = self
            .by_map
            .keys()
            .copied()
            .filter(|other| *other != map)
            .collect();
        others.sort_unstable();
        let mut cross = 0;
        for other in others {
            let want = CROSS_MAP_CAP - cross;
            if want == 0 {
                break;
            }
            let (Some(entries), Some(grid)) = (self.by_map.get(&other), grids.get(&other)) else {
                continue;
            };
            let nearest = grid.nearest(entries, cx, cy, want, purpose_flags, &accept);
            cross += nearest.len();
            out.extend(nearest.into_iter().map(|entry| to_dest(other, entry)));
        }
        out
    }

    /// The per-map grids, built on first use.
    fn grids(&self) -> &HashMap<u32, MapGrid> {
        self.grids.get_or_init(|| {
            self.by_map
                .iter()
                .map(|(&map, entries)| (map, MapGrid::build(entries)))
                .collect()
        })
    }

    /// World-wide destinations matching any bit of `purpose_flags` (same-map nearest + cross-map
    /// fallback). The general travel query.
    ///
    /// When the query is for grind/boss destinations, each matching grind/boss entry is additionally
    /// gated to `bot_level`'s grind band (`bot_level - BELOW ..= bot_level + ABOVE`) so a low-level
    /// bot is never routed into a high-level zone it would just die in. `bot_level == 0` disables the
    /// gate (unknown level → don't over-filter). Non-grind purposes (vendor, quest, gather, …) are
    /// never level-gated.
    #[expect(clippy::too_many_arguments)] // center + range + limit + the level/faction gates.
    fn find(
        &self,
        purpose_flags: u32,
        map: u32,
        cx: f32,
        cy: f32,
        max_range: f32,
        max_results: u32,
        bot_level: u8,
        bot_team: u8,
    ) -> Vec<BotTravelDest> {
        self.find_for_class(
            purpose_flags,
            map,
            cx,
            cy,
            max_range,
            max_results,
            bot_level,
            bot_team,
            0,
        )
    }

    #[expect(clippy::too_many_arguments)]
    fn find_for_class(
        &self,
        purpose_flags: u32,
        map: u32,
        cx: f32,
        cy: f32,
        max_range: f32,
        max_results: u32,
        bot_level: u8,
        bot_team: u8,
        bot_class: u8,
    ) -> Vec<BotTravelDest> {
        let level_gated = bot_level > 0 && purpose_flags & (purpose::GRIND | purpose::BOSS) != 0;
        let lvl = i16::from(bot_level);
        self.query(
            |entry| {
                if entry.purpose & purpose_flags == 0 {
                    return false;
                }
                // Never onto the other side's land: a Horde bot does not quest, grind or gather in
                // Westfall, an Alliance one not in the Barrens. Contested land is open to both.
                // upstream: `RandomPlayerbotMgr::RandomTeleport`'s enemy-zone filter (strict here at
                // every level, see `playerbot_world::zone_team`).
                if bot_team <= 1 && entry.zone_team.forbids(u32::from(bot_team)) {
                    return false;
                }
                // Never route a bot into the patrol/aggro perimeter of high-level enemy-faction
                // town guards (e.g. Alliance bots near Ghost Walker Post's L50 Braves or Tarren
                // Mill's L55 Deathguards; Horde bots near Southshore or Nijel's Point).
                if bot_level > 0 {
                    let guard_danger = match bot_team {
                        0 => entry.guard_danger_alliance,
                        1 => entry.guard_danger_horde,
                        _ => 0,
                    };
                    if i16::from(guard_danger) > lvl + SPOT_DANGER_LEVELS {
                        return false;
                    }
                }
                // Quest givers / objectives: only quests the bot would plausibly be on (D23).
                if bot_level > 0
                    && entry.purpose & (purpose::QUEST_GIVER | purpose::QUEST_ALL_OBJ) != 0
                    && entry
                        .quest
                        .is_some_and(|gate| !gate.fits(bot_level, bot_team))
                {
                    return false;
                }
                // Nor to a quest spot among mobs well above it (an L1 objective in an L5 field).
                if bot_level > 0
                    && entry.purpose & (purpose::QUEST_GIVER | purpose::QUEST_ALL_OBJ) != 0
                    && i16::from(entry.danger_level) > lvl + SPOT_DANGER_LEVELS
                {
                    return false;
                }
                if level_gated && entry.purpose & (purpose::GRIND | purpose::BOSS) != 0 {
                    let el = i16::from(entry.level);
                    if entry.level <= gray_level(bot_level) || el > lvl + GRIND_BAND_ABOVE {
                        return false;
                    }
                }
                // Grind/boss gate: never route a bot to "grind" a creature that is FRIENDLY to its
                // own side (e.g. Stormwind nobles, Gnomeregan Evacuees, friendly holiday NPCs).
                // Neutral beasts/mobs are `!friendly_*` and remain valid grind targets.
                if purpose_flags & (purpose::GRIND | purpose::BOSS) != 0
                    && entry.purpose & (purpose::GRIND | purpose::BOSS) != 0
                {
                    let friendly = match bot_team {
                        0 => entry.friendly_alliance,
                        1 => entry.friendly_horde,
                        _ => false,
                    };
                    if friendly {
                        return false;
                    }
                }
                // Service (town) gate: never route a bot to an ENEMY-faction town — its guards would
                // kill the bot on arrival — nor into a lethally OVER-LEVEL zone for a mere errand.
                // A bot with every local service gated out falls through to the capital-loiter, which
                // walks it home to a safe friendly city. Grind/quest/gather carry their own bands.
                if entry.purpose & SERVICE_MASK != 0 {
                    let hostile = match bot_team {
                        0 => entry.hostile_alliance,
                        1 => entry.hostile_horde,
                        _ => false, // unknown team → don't over-filter
                    };
                    if hostile {
                        return false;
                    }
                    if bot_level > 0
                        && entry.zone_level > 0
                        && i16::from(entry.zone_level) > lvl + SERVICE_ZONE_LEVEL_MARGIN
                    {
                        return false;
                    }
                    // Class trainer gate: a bot seeking its class trainer must only be routed to a
                    // trainer that actually teaches its own class (never a profession/riding
                    // trainer or another class's trainer).
                    if purpose_flags & purpose::TRAINER != 0
                        && entry.purpose & purpose::TRAINER != 0
                        && bot_class > 0
                        && entry.trainer_class != bot_class
                    {
                        return false;
                    }
                }
                true
            },
            purpose_flags,
            map,
            cx,
            cy,
            max_range,
            max_results,
        )
    }

    /// A ground destination in the named zone (case-insensitive), or `None` for an unknown zone. The
    /// explore-order target. upstream: the `Explore` branch's name lookup.
    fn explore(&self, name: &str) -> Option<BotTravelDest> {
        let (map, x, y, z) = *self.explore.get(&name.to_ascii_lowercase())?;
        Some(BotTravelDest {
            entry: 0,
            quest_id: 0,
            purpose: purpose::EXPLORE,
            map_id: map,
            x,
            y,
            z,
            required_skill: 0,
        })
    }

    /// World-wide destinations matching `purpose_flags` AND a specific creature `entries` set (empty
    /// = any) AND a specific `quest_id` (0 = any). The guild-order query — it finds the exact farm
    /// mob / quest giver anywhere in the world, including on other continents. upstream: the entry/
    /// quest-filtered `GetDestinations` calls in the "guild order" travel branch.
    #[expect(clippy::too_many_arguments)] // center + filters + limits — 1:1 with the query shape.
    fn find_filtered(
        &self,
        purpose_flags: u32,
        entries: &[i32],
        quest_id: u32,
        map: u32,
        cx: f32,
        cy: f32,
        max_range: f32,
        max_results: u32,
    ) -> Vec<BotTravelDest> {
        self.query(
            |entry| {
                entry.purpose & purpose_flags != 0
                    && (entries.is_empty() || entries.contains(&entry.entry))
                    && (quest_id == 0 || entry.quest_id == quest_id)
            },
            purpose_flags,
            map,
            cx,
            cy,
            max_range,
            max_results,
        )
    }
}

impl TravelIndex {
    /// Town anchors on `map` within `max_range` of `(cx, cy)` whose NPC does not attack `team`
    /// (`0` Alliance, `1` Horde), nearest first, as `(x, y, z)`.
    fn town_anchors(
        &self,
        map: u32,
        cx: f32,
        cy: f32,
        max_range: f32,
        team: u32,
    ) -> Vec<(f32, f32, f32)> {
        let max_sq = max_range * max_range;
        let mut found: Vec<(f32, u32, (f32, f32, f32))> = Vec::new();
        if let (Some(entries), Some(grid)) = (self.by_map.get(&map), self.grids().get(&map)) {
            grid.visit_square(cx, cy, max_range, TOWN_ANCHOR_MASK, |index| {
                let Some(entry) = usize::try_from(index).ok().and_then(|i| entries.get(i)) else {
                    return;
                };
                let friendly = match team {
                    0 => !entry.hostile_alliance,
                    1 => !entry.hostile_horde,
                    _ => !entry.hostile_alliance && !entry.hostile_horde,
                };
                let dist_sq = (entry.x - cx).powi(2) + (entry.y - cy).powi(2);
                if entry.purpose & TOWN_ANCHOR_MASK != 0 && friendly && dist_sq <= max_sq {
                    found.push((dist_sq, index, (entry.x, entry.y, entry.z)));
                }
            });
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        found.into_iter().map(|(_, _, at)| at).collect()
    }
}

static INDEX: std::sync::OnceLock<TravelIndex> = std::sync::OnceLock::new();

/// Town anchors (innkeeper / flight master / auctioneer / banker) on `map` within `max_range` of
/// `(cx, cy)` that do not attack `team`, nearest first — where the population model stands its town
/// bots. Empty when the index isn't loaded.
#[must_use]
pub fn town_anchors(map: u32, cx: f32, cy: f32, max_range: f32, team: u32) -> Vec<(f32, f32, f32)> {
    INDEX.get().map_or_else(Vec::new, |index| {
        index.town_anchors(map, cx, cy, max_range, team)
    })
}

/// Install the travel index. A second call is ignored (the data is static for the world's lifetime).
fn install(index: TravelIndex) {
    let total = index.len();
    if INDEX.set(index).is_err() {
        tracing::warn!("travel index already installed; ignoring");
    } else {
        tracing::info!(destinations = total, "loaded bot travel index");
    }
}

/// Same as [`find`], additionally filtering `purpose::TRAINER` matches to class trainers teaching
/// `bot_class` (when `bot_class > 0`).
#[expect(clippy::too_many_arguments)]
#[must_use]
pub fn find_for_class(
    purpose_flags: u32,
    map: u32,
    cx: f32,
    cy: f32,
    max_range: f32,
    max_results: u32,
    bot_level: u8,
    bot_team: u8,
    bot_class: u8,
) -> Vec<BotTravelDest> {
    INDEX.get().map_or_else(Vec::new, |index| {
        index.find_for_class(
            purpose_flags,
            map,
            cx,
            cy,
            max_range,
            max_results,
            bot_level,
            bot_team,
            bot_class,
        )
    })
}

/// Query the installed index. Returns an empty list when the index isn't loaded (the bot just finds
/// no destinations, exactly as before this index existed).
#[must_use]
#[expect(clippy::too_many_arguments)] // 1:1 with the index query — center, range, limit, level gate.
pub fn find(
    purpose_flags: u32,
    map: u32,
    cx: f32,
    cy: f32,
    max_range: f32,
    max_results: u32,
    bot_level: u8,
    bot_team: u8,
) -> Vec<BotTravelDest> {
    INDEX.get().map_or_else(Vec::new, |index| {
        index.find(
            purpose_flags,
            map,
            cx,
            cy,
            max_range,
            max_results,
            bot_level,
            bot_team,
        )
    })
}

/// A ground destination in the named zone (case-insensitive) for an explore order, or `None` when
/// the index isn't loaded or the zone is unknown.
#[must_use]
pub fn explore(name: &str) -> Option<BotTravelDest> {
    INDEX.get().and_then(|index| index.explore(name))
}

/// Query the installed index for destinations matching `purpose_flags` AND a creature `entries` set
/// (empty = any) AND a `quest_id` (0 = any), across all maps. The guild-order travel query. Empty
/// when the index isn't loaded.
#[must_use]
#[expect(clippy::too_many_arguments)] // 1:1 with the index query — center, filters, and limits.
pub fn find_filtered(
    purpose_flags: u32,
    entries: &[i32],
    quest_id: u32,
    map: u32,
    cx: f32,
    cy: f32,
    max_range: f32,
    max_results: u32,
) -> Vec<BotTravelDest> {
    INDEX.get().map_or_else(Vec::new, |index| {
        index.find_filtered(
            purpose_flags,
            entries,
            quest_id,
            map,
            cx,
            cy,
            max_range,
            max_results,
        )
    })
}

/// A raw creature-spawn row from the world DB. Positions are `numeric` in the schema and cast to
/// `real` in the query so they decode straight into `f32`.
#[derive(sqlx::FromRow)]
struct SpawnRow {
    id: i32,
    map: i32,
    position_x: f32,
    position_y: f32,
    position_z: f32,
    npcflags: i64,
    unitflags: i64,
    rank: i16,
    creaturetype: i16,
    lootid: i32,
    minlevel: i16,
    maxlevel: i16,
    /// `creature_template.faction` — the faction-template id, resolved to Alliance/Horde hostility.
    faction: i32,
    /// `creature_template.trainertype` (`0` = class trainer, `1` = mount, `2` = tradeskill, `3` = pet).
    trainertype: i16,
    /// `creature_template.trainerclass` (class id taught when `trainertype == 0`).
    trainerclass: i16,
}

/// The [`ZONE_LEVEL_CELL`] grid cell a world position falls in, for the surrounding-grind-level
/// lookup. The `as i32` truncation is intentional (coarse bucketing) and consistent between the grind
/// mobs and the service dests, so both land in aligned cells.
#[expect(clippy::cast_possible_truncation)]
fn zone_cell(x: f32, y: f32) -> (i32, i32) {
    ((x / ZONE_LEVEL_CELL) as i32, (y / ZONE_LEVEL_CELL) as i32)
}

/// A mob spawn as the spot-danger pass reads it: `(x, y, level)`.
type MobAt = (f32, f32, u8);

/// Tag every quest giver / objective destination in `entries` (one map's) with its
/// `danger_level`: the highest level among the grind / boss spawns within [`SPOT_DANGER_RADIUS`].
#[expect(
    clippy::cast_possible_truncation,
    reason = "world coordinates over the cell size fit an i32 with room to spare"
)]
fn mark_spot_danger(entries: &mut [TravelEntry]) {
    let cell = |x: f32, y: f32| {
        (
            (x / SPOT_DANGER_RADIUS).floor() as i32,
            (y / SPOT_DANGER_RADIUS).floor() as i32,
        )
    };
    let mut grid: HashMap<(i32, i32), Vec<MobAt>> = HashMap::new();
    for entry in entries.iter() {
        if entry.purpose & (purpose::GRIND | purpose::BOSS) != 0 && entry.level > 0 {
            grid.entry(cell(entry.x, entry.y))
                .or_default()
                .push((entry.x, entry.y, entry.level));
        }
    }
    let r_sq = SPOT_DANGER_RADIUS * SPOT_DANGER_RADIUS;
    for entry in entries.iter_mut() {
        if entry.purpose & (purpose::QUEST_GIVER | purpose::QUEST_ALL_OBJ) == 0 {
            continue;
        }
        let (cx, cy) = cell(entry.x, entry.y);
        let mut danger = 0;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for &(x, y, level) in grid.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    if (x - entry.x).powi(2) + (y - entry.y).powi(2) <= r_sq {
                        danger = danger.max(level);
                    }
                }
            }
        }
        entry.danger_level = danger;
    }
}

/// Tag every destination on one map with the highest-level opposing-faction guard spawned within
/// [`ENEMY_GUARD_RADIUS`] of it, for Alliance and Horde separately.
#[expect(clippy::cast_possible_truncation)] // map coordinates are ±17,066 yd; /120 fits i32
fn mark_enemy_guard_danger(
    entries: &mut [TravelEntry],
    alliance_hazards: &[MobAt],
    horde_hazards: &[MobAt],
) {
    let cell = |x: f32, y: f32| {
        (
            (x / ENEMY_GUARD_RADIUS).floor() as i32,
            (y / ENEMY_GUARD_RADIUS).floor() as i32,
        )
    };
    let build_grid = |hazards: &[MobAt]| {
        let mut grid: HashMap<(i32, i32), Vec<MobAt>> = HashMap::new();
        for &mob in hazards {
            grid.entry(cell(mob.0, mob.1)).or_default().push(mob);
        }
        grid
    };
    let a_grid = build_grid(alliance_hazards);
    let h_grid = build_grid(horde_hazards);
    let r_sq = ENEMY_GUARD_RADIUS * ENEMY_GUARD_RADIUS;
    let max_within = |grid: &HashMap<(i32, i32), Vec<MobAt>>, ex: f32, ey: f32| -> u8 {
        if grid.is_empty() {
            return 0;
        }
        let (cx, cy) = cell(ex, ey);
        let mut danger = 0u8;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for &(x, y, level) in grid.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    if (x - ex).powi(2) + (y - ey).powi(2) <= r_sq {
                        danger = danger.max(level);
                    }
                }
            }
        }
        danger
    };
    for entry in entries.iter_mut() {
        entry.guard_danger_alliance = max_within(&a_grid, entry.x, entry.y);
        entry.guard_danger_horde = max_within(&h_grid, entry.x, entry.y);
    }
}

/// A creature's representative level — the midpoint of its `[minlevel, maxlevel]` template band,
/// clamped to a `u8`. Used to level-gate grind/boss travel destinations.
fn mid_level(minlevel: i16, maxlevel: i16) -> u8 {
    u8::try_from(i16::midpoint(minlevel, maxlevel).max(0)).unwrap_or(u8::MAX)
}

/// Unit flags that rule a creature out as a grind/boss destination:
/// `UNIT_FLAG_NON_ATTACKABLE` (`0x2`), `UNIT_FLAG_IMMUNE_TO_PLAYER` (`0x100`),
/// and `UNIT_FLAG_NOT_SELECTABLE` (`0x200_0000`).
const NON_GRIND_UNIT_FLAGS: u32 = 0x0000_0002 | 0x0000_0100 | 0x0200_0000;

/// The non-quest purpose mask of a creature template from its npc flags / unit flags / rank / loot.
fn base_purpose(npcflags: u32, unitflags: u32, rank: i16, creaturetype: i16, lootid: i32) -> u32 {
    let mut mask = 0;
    if npcflags & npcflag::VENDOR != 0 {
        mask |= purpose::VENDOR;
    }
    if npcflags & npcflag::REPAIR != 0 {
        mask |= purpose::REPAIR;
    }
    if npcflags & npcflag::TRAINER != 0 {
        mask |= purpose::TRAINER;
    }
    if npcflags & npcflag::AUCTIONEER != 0 {
        mask |= purpose::AH;
    }
    if npcflags & npcflag::TABARDDESIGNER != 0 {
        mask |= purpose::TABARD;
    }
    if npcflags & npcflag::PETITIONER != 0 {
        mask |= purpose::PETITIONER;
    }
    if npcflags & npcflag::BANKER != 0 {
        mask |= purpose::GENERIC_RPG;
    }
    if npcflags & npcflag::INNKEEPER != 0 {
        mask |= purpose::INN;
    }
    if npcflags & npcflag::FLIGHTMASTER != 0 {
        mask |= purpose::FLIGHT;
    }
    // A lootable, non-critter, attackable creature with NO service/gossip/questgiver npcflags is a
    // grind/kill target — boss when it's elite or higher rank, an ordinary grind mob otherwise.
    // Skipping `npcflags != 0` and non-attackable unitflags prevents friendly quest givers and
    // town NPCs with loot tables (e.g. Regthar Deathgate) from polluting grind destinations.
    if npcflags == 0
        && unitflags & NON_GRIND_UNIT_FLAGS == 0
        && creaturetype != CREATURE_TYPE_CRITTER
        && lootid != 0
    {
        mask |= if rank > 0 {
            purpose::BOSS
        } else {
            purpose::GRIND
        };
    }
    mask
}

/// Load the world's creature + gameobject destinations and install the travel index. Call once at
/// world boot, before bots tick. Runs queries synchronously via `rt`, so it must be called off a
/// Tokio worker (the world boot path qualifies — same contract as [`crate::fishing::load_and_install`]).
/// `dbc` resolves gameobject gather-node lock types (herbalism vs mining).
pub fn load_and_install(pool: &PgPool, dbc: &dbc::Dbc, rt: &tokio::runtime::Handle) {
    let index = rt.block_on(async { build(pool, dbc).await });
    match index {
        Ok(index) => install(index),
        Err(err) => tracing::error!(?err, "loading the bot travel index"),
    }
}

/// A raw gameobject-spawn row from the world DB (positions cast `::real`).
#[derive(sqlx::FromRow)]
struct GoSpawnRow {
    id: i32,
    map: i32,
    position_x: f32,
    position_y: f32,
    position_z: f32,
    go_type: i16,
    data0: i64,
    /// For a `CHEST`: its loot id (`gameobject_loot_template.entry`).
    data1: i32,
}

/// The gather purpose of a gameobject template plus the skill value its lock requires: a `CHEST`
/// whose lock is opened by a herbalism / mining skill check. `(0, 0)` for a non-gather object. A
/// gather node carries exactly one gathering lock-way, so the returned skill is that way's required
/// value (the max guards the theoretical multi-way case). upstream: `SkillByLockType`.
fn gather_purpose(go_type: i16, lock_id: i64, dbc: &dbc::Dbc) -> (u32, u16) {
    if go_type != GO_TYPE_CHEST || lock_id == 0 {
        return (0, 0);
    }
    let Ok(lock_id) = u32::try_from(lock_id) else {
        return (0, 0);
    };
    let mut mask = 0;
    let mut required_skill = 0u16;
    for way in dbc.lock_ways(lock_id) {
        if let dbc::LockWay::Skill { lock_type, value } = way {
            match lock_type {
                LOCK_TYPE_HERBALISM => mask |= purpose::GATHER_HERBALISM,
                LOCK_TYPE_MINING => mask |= purpose::GATHER_MINING,
                _ => continue,
            }
            required_skill = required_skill.max(u16::try_from(value).unwrap_or(u16::MAX));
        }
    }
    (mask, required_skill)
}

/// Build the index from the world DB: every creature spawn tagged with its base (service/grind)
/// purpose, every gameobject gather node / quest object, plus a quest-giver / quest-taker entry per
/// quest relation of each spawn's template. Gameobject entries are stored NEGATED (matching the
/// `item drop list` sign convention: positive = creature, negative = gameobject).
#[expect(clippy::too_many_lines)] // flat 1:1 loader: creature spawns + GO spawns + explore zones.
async fn build(pool: &PgPool, dbc: &dbc::Dbc) -> Result<TravelIndex, sqlx::Error> {
    let spawns: Vec<SpawnRow> = sqlx::query_as::<_, SpawnRow>(
        "SELECT c.id, c.map, \
                c.position_x::real AS position_x, c.position_y::real AS position_y, \
                c.position_z::real AS position_z, \
                t.npcflags, t.unitflags, t.rank, t.creaturetype, t.lootid, t.minlevel, t.maxlevel, \
                t.faction::int AS faction, t.trainertype, t.trainerclass \
         FROM vanilla.creature c JOIN vanilla.creature_template t ON c.id = t.entry",
    )
    .fetch_all(pool)
    .await?;

    // Creature quest relations: which template entries give / take which quests.
    let giver_quests = group_quests(
        sqlx::query_as("SELECT id, quest FROM vanilla.creature_questrelation")
            .fetch_all(pool)
            .await?,
    );
    let taker_quests = group_quests(
        sqlx::query_as("SELECT id, quest FROM vanilla.creature_involvedrelation")
            .fetch_all(pool)
            .await?,
    );

    // Quests: who each is for, and where its kill / use / loot objectives are (design D23).
    let mut quests = load_quests(pool).await?;
    // A quest only the other side's NPCs hand out is not this side's, whatever its race mask says:
    // most of Mulgore's quests carry `RequiredRaces = 0`, and an Alliance bot in Elwynn was walked
    // off towards Bloodhoof Village. Narrow each quest's sides to its givers' friendly sides.
    let template_faction: HashMap<i32, u32> = spawns
        .iter()
        .map(|spawn| (spawn.id, u32::try_from(spawn.faction).unwrap_or(0)))
        .collect();
    quests.narrow_to_giver_sides(&giver_sides(&giver_quests, |entry| {
        template_faction.get(&entry).map(|&ft| {
            let mut sides = 0;
            if !dbc.is_hostile(ft, PLAYER_FT_ALLIANCE) {
                sides |= 0b01;
            }
            if !dbc.is_hostile(ft, PLAYER_FT_HORDE) {
                sides |= 0b10;
            }
            sides
        })
    }));
    let objectives = QuestObjectives::load(pool, &quests).await?;

    let mut by_map: HashMap<u32, Vec<TravelEntry>> = HashMap::new();
    // Opposing-faction guard spawns (`lootid == 0`, hostile to one side only) per map:
    // `(alliance_hazards, horde_hazards)`.
    let mut guard_hazards_by_map: HashMap<u32, (Vec<MobAt>, Vec<MobAt>)> = HashMap::new();
    for spawn in spawns {
        let map = u32::try_from(spawn.map).unwrap_or(0);
        let npcflags = u32::try_from(spawn.npcflags).unwrap_or(0);
        let unitflags = u32::try_from(spawn.unitflags).unwrap_or(0);
        let bucket = by_map.entry(map).or_default();
        let (x, y, z) = (spawn.position_x, spawn.position_y, spawn.position_z);

        let ft = u32::try_from(spawn.faction).unwrap_or(0);
        let hostile_alliance = dbc.is_hostile(ft, PLAYER_FT_ALLIANCE);
        let hostile_horde = dbc.is_hostile(ft, PLAYER_FT_HORDE);
        let friendly_alliance = dbc.is_friendly(ft, PLAYER_FT_ALLIANCE);
        let friendly_horde = dbc.is_friendly(ft, PLAYER_FT_HORDE);
        // Faction guards (Ghost Walker Brave, Tarren Mill Deathguard, Southshore Guard, Nijel's
        // Point Sentinel, …) have no loot table so they aren't indexed as GRIND mobs, yet they
        // insta-kill opposing-faction bots who grind or quest beside their patrol perimeter.
        if unitflags & NON_GRIND_UNIT_FLAGS == 0
            && spawn.lootid == 0
            && hostile_alliance != hostile_horde
        {
            let guard_level = u8::try_from(spawn.maxlevel.max(0)).unwrap_or(u8::MAX);
            if guard_level > 0 {
                let (a_haz, h_haz) = guard_hazards_by_map.entry(map).or_default();
                if hostile_alliance {
                    a_haz.push((x, y, guard_level));
                } else {
                    h_haz.push((x, y, guard_level));
                }
            }
        }
        let mut base = base_purpose(
            npcflags,
            unitflags,
            spawn.rank,
            spawn.creaturetype,
            spawn.lootid,
        );
        // Creatures friendly to BOTH factions (e.g. faction 35 holiday/neutral-friendly NPCs) can
        // never be attacked by anyone — strip `GRIND | BOSS` before indexing or danger-scoring.
        if friendly_alliance && friendly_horde {
            base &= !(purpose::GRIND | purpose::BOSS);
        }
        let trainer_class = if npcflags & npcflag::TRAINER != 0 && spawn.trainertype == 0 {
            u8::try_from(spawn.trainerclass.max(0)).unwrap_or(0)
        } else {
            0
        };
        // Only class trainers (`trainertype == 0 && trainerclass > 0`) serve `purpose::TRAINER` —
        // profession, riding, and pet trainers cannot teach class spells.
        if trainer_class == 0 {
            base &= !purpose::TRAINER;
        }
        if base != 0 {
            // Only grind/boss destinations carry a level (the gate target); services are ungated.
            let level = if base & (purpose::GRIND | purpose::BOSS) != 0 {
                mid_level(spawn.minlevel, spawn.maxlevel)
            } else {
                0
            };
            // Faction hostility for a service NPC and friendliness for a grind/boss mob.
            bucket.push(TravelEntry {
                purpose: base,
                entry: spawn.id,
                quest_id: 0,
                level,
                required_skill: 0,
                hostile_alliance,
                hostile_horde,
                friendly_alliance,
                friendly_horde,
                zone_level: 0, // filled by the surrounding-grind pass below
                quest: None,
                danger_level: 0,
                guard_danger_alliance: 0,
                guard_danger_horde: 0,
                zone_team: ZoneTeam::Contested, // filled by the zone-team pass below
                trainer_class,
                x,
                y,
                z,
            });
        }
        push_quest_entries(
            bucket,
            &giver_quests,
            &taker_quests,
            spawn.id,
            spawn.id,
            x,
            y,
            z,
        );
        // Kill objectives of this creature, and loot objectives that drop from it.
        let mob = Some((
            u8::try_from(spawn.minlevel.max(0)).unwrap_or(u8::MAX),
            u8::try_from(spawn.maxlevel.max(0)).unwrap_or(u8::MAX),
            u8::try_from(spawn.rank.max(0)).unwrap_or(u8::MAX),
        ));
        let kills = objectives.kills.get(&spawn.id).into_iter().flatten();
        let drops = objectives
            .creature_drops
            .get(&spawn.lootid)
            .filter(|_| spawn.lootid != 0)
            .into_iter()
            .flatten();
        for &(quest, bit) in kills.chain(drops) {
            bucket.push(TravelEntry {
                purpose: bit,
                entry: spawn.id,
                quest_id: quest,
                quest: quests.get(quest).map(|q| QuestGate { mob, ..q }),
                x,
                y,
                z,
                ..Default::default()
            });
        }
    }

    // Gameobjects: gather nodes (herbalism/mining) + quest objects, entries negated.
    let gos: Vec<GoSpawnRow> = sqlx::query_as::<_, GoSpawnRow>(
        "SELECT g.id, g.map, \
                g.position_x::real AS position_x, g.position_y::real AS position_y, \
                g.position_z::real AS position_z, \
                t.type AS go_type, t.data0, t.data1 \
         FROM vanilla.gameobject g JOIN vanilla.gameobject_template t ON g.id = t.entry",
    )
    .fetch_all(pool)
    .await?;
    let go_giver_quests = group_quests(
        sqlx::query_as("SELECT id, quest FROM vanilla.gameobject_questrelation")
            .fetch_all(pool)
            .await?,
    );
    let go_taker_quests = group_quests(
        sqlx::query_as("SELECT id, quest FROM vanilla.gameobject_involvedrelation")
            .fetch_all(pool)
            .await?,
    );
    for go in gos {
        let map = u32::try_from(go.map).unwrap_or(0);
        let bucket = by_map.entry(map).or_default();
        let (x, y, z) = (go.position_x, go.position_y, go.position_z);
        let neg_entry = -go.id; // gameobject entries are negative, per the drop-list convention.

        let (gather, required_skill) = gather_purpose(go.go_type, go.data0, dbc);
        if gather != 0 {
            bucket.push(TravelEntry {
                purpose: gather,
                entry: neg_entry,
                quest_id: 0,
                level: 0,
                required_skill,
                x,
                y,
                z,
                ..Default::default()
            });
        }
        push_quest_entries(
            bucket,
            &go_giver_quests,
            &go_taker_quests,
            go.id,
            neg_entry,
            x,
            y,
            z,
        );
        // Use objectives of this object, and loot objectives inside it (a chest).
        let uses = objectives.uses.get(&go.id).into_iter().flatten();
        let holds = objectives
            .chest_drops
            .get(&go.data1)
            .filter(|_| go.go_type == GO_TYPE_CHEST && go.data1 != 0)
            .into_iter()
            .flatten();
        for &(quest, bit) in uses.chain(holds) {
            bucket.push(TravelEntry {
                purpose: bit,
                entry: neg_entry,
                quest_id: quest,
                quest: quests.get(quest),
                x,
                y,
                z,
                ..Default::default()
            });
        }
    }

    // Quest givers carry their quest's gate too, so a bot is only walked to givers of quests it
    // would plausibly be on.
    for entries in by_map.values_mut() {
        for entry in entries.iter_mut() {
            if entry.purpose & purpose::QUEST_GIVER != 0 && entry.quest.is_none() {
                entry.quest = quests.get(entry.quest_id);
            }
        }
    }

    // Surrounding-zone level for each SERVICE destination: the median level of the grind mobs in its
    // grid neighbourhood, so a low bot's service query can suppress a dest sitting in a lethal
    // over-level zone (a L15 bot must never trek to a vendor in Felwood, L48-55). Guards carry no
    // loot so they are NOT grind entries — a capital, whose only high-level NPCs are guards, gets no
    // zone level and stays ungated (a bot always reaches its own city's services). `0` (no grind mobs
    // nearby → a safe hub or deep in a city) stays ungated.
    for entries in by_map.values_mut() {
        let mut grid: HashMap<(i32, i32), Vec<u8>> = HashMap::new();
        for entry in entries.iter() {
            if entry.purpose & (purpose::GRIND | purpose::BOSS) != 0 && entry.level > 0 {
                grid.entry(zone_cell(entry.x, entry.y))
                    .or_default()
                    .push(entry.level);
            }
        }
        if grid.is_empty() {
            continue;
        }
        for entry in entries.iter_mut() {
            if entry.purpose & SERVICE_MASK == 0 {
                continue;
            }
            let (gx, gy) = zone_cell(entry.x, entry.y);
            let mut levels: Vec<u8> = Vec::new();
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if let Some(v) = grid.get(&(gx + dx, gy + dy)) {
                        levels.extend_from_slice(v);
                    }
                }
            }
            levels.sort_unstable();
            if let Some(&median) = levels.get(levels.len() / 2) {
                entry.zone_level = median;
            }
        }
    }

    // Danger round each quest destination: the highest-level mob spawned within
    // `SPOT_DANGER_RADIUS` of it, so a bot is not sent to quest among mobs far above it.
    for (&map, entries) in &mut by_map {
        mark_spot_danger(entries);
        if let Some((a_haz, h_haz)) = guard_hazards_by_map.get(&map) {
            mark_enemy_guard_danger(entries, a_haz, h_haz);
        }
    }

    // Whose land each destination is on, so `find` never routes a bot onto the other side's.
    mark_zone_teams(&mut by_map, crate::area_team::zone_team_at);

    // Explore zones: resolve each named zone's world-coordinate centre (WorldMapArea.dbc) to a real
    // ground position — the nearest indexed spawn on that map — so an "explore <zone>" order has a
    // navigable target with a valid Z (the box centre alone has no terrain height).
    let mut explore: HashMap<String, (u32, f32, f32, f32)> = HashMap::new();
    for (name, map, cx, cy) in dbc.explore_zones() {
        if let Some((x, y, z)) = nearest_position(&by_map, map, cx, cy) {
            explore.insert(name.to_ascii_lowercase(), (map, x, y, z));
        }
    }
    Ok(TravelIndex {
        by_map,
        explore,
        grids: std::sync::OnceLock::new(),
    })
}

/// Tag every destination with whose land it is on, as `zone_team_at(map, x, y)` answers.
fn mark_zone_teams(
    by_map: &mut HashMap<u32, Vec<TravelEntry>>,
    zone_team_at: impl Fn(u32, f32, f32) -> ZoneTeam,
) {
    for (&map, entries) in by_map.iter_mut() {
        for entry in entries.iter_mut() {
            entry.zone_team = zone_team_at(map, entry.x, entry.y);
        }
    }
}

/// One `quest_template` row, as the travel index reads it.
#[derive(sqlx::FromRow)]
struct QuestRow {
    entry: i32,
    minlevel: i16,
    questlevel: i16,
    quest_type: i32,
    requiredraces: i32,
    reqcreatureorgoid1: i32,
    reqcreatureorgoid2: i32,
    reqcreatureorgoid3: i32,
    reqcreatureorgoid4: i32,
    reqitemid1: i32,
    reqitemid2: i32,
    reqitemid3: i32,
    reqitemid4: i32,
}

impl QuestRow {
    /// The quest's kill / use objectives as `(objective index 0..4, creature (+) or object (-))`.
    fn creature_or_go(&self) -> impl Iterator<Item = (u32, i32)> {
        [
            self.reqcreatureorgoid1,
            self.reqcreatureorgoid2,
            self.reqcreatureorgoid3,
            self.reqcreatureorgoid4,
        ]
        .into_iter()
        .zip(0u32..)
        .filter(|&(id, _)| id != 0)
        .map(|(id, index)| (index, id))
    }

    /// The quest's loot objectives as `(objective index 0..4, item id)`.
    fn items(&self) -> impl Iterator<Item = (u32, i32)> {
        [
            self.reqitemid1,
            self.reqitemid2,
            self.reqitemid3,
            self.reqitemid4,
        ]
        .into_iter()
        .zip(0u32..)
        .filter(|&(id, _)| id > 0)
        .map(|(id, index)| (index, id))
    }

    /// The gate of a giver or object destination of this quest (no mob band).
    fn gate(&self) -> QuestGate {
        let races = i64::from(self.requiredraces);
        let mut teams = 0;
        if races == 0 || races & RACEMASK_ALLIANCE != 0 {
            teams |= 0b01;
        }
        if races == 0 || races & RACEMASK_HORDE != 0 {
            teams |= 0b10;
        }
        QuestGate {
            min_level: u8::try_from(self.minlevel.max(0)).unwrap_or(u8::MAX),
            quest_level: u8::try_from(self.questlevel.max(0)).unwrap_or(u8::MAX),
            teams,
            group: GROUP_QUEST_TYPES.contains(&i64::from(self.quest_type)),
            mob: None,
        }
    }
}

/// The travel-purpose bit of objective `index` (0..4). upstream: `EntryQuestRelationMapValue`
/// (`relationFlag = 1 << (objective + 1)`).
fn objective_bit(index: u32) -> u32 {
    purpose::QUEST_OBJECTIVE1 << index.min(3)
}

/// Every quest's gate, by quest id, plus the rows for the objective pass.
async fn load_quests(pool: &PgPool) -> Result<QuestTable, sqlx::Error> {
    let rows: Vec<QuestRow> = sqlx::query_as::<_, QuestRow>(
        "SELECT entry, minlevel, questlevel, type AS quest_type, requiredraces, \
                reqcreatureorgoid1, reqcreatureorgoid2, reqcreatureorgoid3, reqcreatureorgoid4, \
                reqitemid1, reqitemid2, reqitemid3, reqitemid4 \
         FROM vanilla.quest_template",
    )
    .fetch_all(pool)
    .await?;
    Ok(QuestTable::from_rows(rows))
}

/// The quests the travel index knows: gates by quest id, and the rows themselves.
#[derive(Default)]
struct QuestTable {
    gates: HashMap<u32, QuestGate>,
    rows: Vec<QuestRow>,
}

impl QuestTable {
    fn from_rows(rows: Vec<QuestRow>) -> Self {
        let gates = rows
            .iter()
            .filter_map(|row| Some((u32::try_from(row.entry).ok()?, row.gate())))
            .collect();
        Self { gates, rows }
    }

    fn get(&self, quest: u32) -> Option<QuestGate> {
        self.gates.get(&quest).copied()
    }

    /// Keep each quest's sides (`QuestGate::teams`) to those its givers would hand it to: `sides`
    /// maps a quest to the OR of its creature givers' friendly sides. A quest without a known giver
    /// (an item or an object starts it) keeps its race-mask sides.
    fn narrow_to_giver_sides(&mut self, sides: &HashMap<u32, u8>) {
        for (quest, gate) in &mut self.gates {
            if let Some(&friendly) = sides.get(quest) {
                gate.teams &= friendly;
            }
        }
    }
}

/// Per quest, the sides (`0b01` Alliance, `0b10` Horde) at least one of its spawned creature givers
/// is not hostile to. `side_of` answers a giver template's friendly sides, `None` for a template
/// with no spawn (a giver nobody can walk up to adds nothing). upstream: the quest giver's
/// faction reaction a player meets at `PlayerMenu::SendQuestGiverQuestList` — the travel index
/// keeps no quest log to ask `Player::CanTakeQuest`, so it reads the giver's faction instead.
fn giver_sides(
    giver_quests: &HashMap<i32, HashSet<u32>>,
    side_of: impl Fn(i32) -> Option<u8>,
) -> HashMap<u32, u8> {
    let mut sides: HashMap<u32, u8> = HashMap::new();
    for (&entry, quests) in giver_quests {
        let Some(side) = side_of(entry) else {
            continue;
        };
        for &quest in quests {
            *sides.entry(quest).or_default() |= side;
        }
    }
    sides
}

/// Where each quest's objectives are: by creature entry (kill), by gameobject entry (use), and by
/// loot id (a creature or chest the objective's item drops from), each as `(quest, purpose bit)`.
/// upstream: `EntryQuestRelationMapValue::Calculate` (kill, loot and use objectives; the vendor
/// and source-item objectives are left out — a bot keeps no quest log to buy or use them for).
#[derive(Default)]
struct QuestObjectives {
    kills: HashMap<i32, Vec<(u32, u32)>>,
    uses: HashMap<i32, Vec<(u32, u32)>>,
    creature_drops: HashMap<i32, Vec<(u32, u32)>>,
    chest_drops: HashMap<i32, Vec<(u32, u32)>>,
}

/// A loot row: `(loot id, item, chance)` — a negative chance is a quest drop.
type LootRow = (i32, i32, f32);

impl QuestObjectives {
    async fn load(pool: &PgPool, quests: &QuestTable) -> Result<Self, sqlx::Error> {
        let items: Vec<i32> = {
            let mut items: Vec<i32> = quests
                .rows
                .iter()
                .flat_map(|q| q.items().map(|(_, item)| item))
                .collect();
            items.sort_unstable();
            items.dedup();
            items
        };
        let classes: Vec<(i32, i16)> =
            sqlx::query_as("SELECT entry, class FROM vanilla.item_template WHERE entry = ANY($1)")
                .bind(&items)
                .fetch_all(pool)
                .await?;
        let creature_loot: Vec<LootRow> = sqlx::query_as(
            "SELECT entry, item, chanceorquestchance FROM vanilla.creature_loot_template \
             WHERE item = ANY($1) AND mincountorref > 0",
        )
        .bind(&items)
        .fetch_all(pool)
        .await?;
        let go_loot: Vec<LootRow> = sqlx::query_as(
            "SELECT entry, item, chanceorquestchance FROM vanilla.gameobject_loot_template \
             WHERE item = ANY($1) AND mincountorref > 0",
        )
        .bind(&items)
        .fetch_all(pool)
        .await?;
        let quest_items: HashSet<i32> = classes
            .into_iter()
            .filter(|&(_, class)| class == ITEM_CLASS_QUEST)
            .map(|(entry, _)| entry)
            .collect();
        Ok(Self::from_tables(
            quests,
            &quest_items,
            &creature_loot,
            &go_loot,
        ))
    }

    /// Build from the loaded tables (pure, so it is unit-tested without a database).
    fn from_tables(
        quests: &QuestTable,
        quest_items: &HashSet<i32>,
        creature_loot: &[LootRow],
        go_loot: &[LootRow],
    ) -> Self {
        let mut out = Self::default();
        // item -> the loot ids it drops from (often enough, or as a quest item).
        let sources = |rows: &[LootRow]| -> HashMap<i32, Vec<i32>> {
            let mut map: HashMap<i32, Vec<i32>> = HashMap::new();
            for &(loot, item, chance) in rows {
                if quest_items.contains(&item) || chance.abs() > MIN_LOOT_CHANCE {
                    map.entry(item).or_default().push(loot);
                }
            }
            map
        };
        let creature_sources = sources(creature_loot);
        let go_sources = sources(go_loot);
        for quest in &quests.rows {
            let Ok(id) = u32::try_from(quest.entry) else {
                continue;
            };
            for (index, target) in quest.creature_or_go() {
                let slot = if target > 0 {
                    out.kills.entry(target)
                } else {
                    out.uses.entry(-target)
                };
                slot.or_default().push((id, objective_bit(index)));
            }
            for (index, item) in quest.items() {
                for &loot in creature_sources.get(&item).into_iter().flatten() {
                    out.creature_drops
                        .entry(loot)
                        .or_default()
                        .push((id, objective_bit(index)));
                }
                for &loot in go_sources.get(&item).into_iter().flatten() {
                    out.chest_drops
                        .entry(loot)
                        .or_default()
                        .push((id, objective_bit(index)));
                }
            }
        }
        for list in out
            .kills
            .values_mut()
            .chain(out.uses.values_mut())
            .chain(out.creature_drops.values_mut())
            .chain(out.chest_drops.values_mut())
        {
            list.sort_unstable();
            list.dedup();
        }
        out
    }
}

/// The position of the indexed spawn on `map` nearest to `(cx, cy)`, or `None` when the map has no
/// indexed spawns. Used to ground a zone-centre on real terrain.
fn nearest_position(
    by_map: &HashMap<u32, Vec<TravelEntry>>,
    map: u32,
    cx: f32,
    cy: f32,
) -> Option<(f32, f32, f32)> {
    by_map
        .get(&map)?
        .iter()
        .min_by(|a, b| {
            let da = (a.x - cx).powi(2) + (a.y - cy).powi(2);
            let db = (b.x - cx).powi(2) + (b.y - cy).powi(2);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|entry| (entry.x, entry.y, entry.z))
}

/// Append a quest-giver / quest-taker destination per quest relation of `entry`'s template (one per
/// quest — the filtered query keys on `quest_id`). The destination's stored entry is `entry` for a
/// creature and `-entry` for a gameobject; pass the positive template id and the sign is applied by
/// the caller via the quest-relation maps being keyed on the positive id.
#[expect(clippy::too_many_arguments)] // lookup id + signed entry + position — flat builder helper.
fn push_quest_entries(
    bucket: &mut Vec<TravelEntry>,
    giver_quests: &HashMap<i32, HashSet<u32>>,
    taker_quests: &HashMap<i32, HashSet<u32>>,
    lookup_id: i32,
    stored_entry: i32,
    x: f32,
    y: f32,
    z: f32,
) {
    // `lookup_id` is the positive template id the quest-relation maps are keyed on; `stored_entry`
    // is the signed entry recorded on the destination (positive creature / negative gameobject).
    if let Some(quests) = giver_quests.get(&lookup_id) {
        for &quest in quests {
            bucket.push(TravelEntry {
                purpose: purpose::QUEST_GIVER,
                entry: stored_entry,
                quest_id: quest,
                level: 0,
                required_skill: 0,
                x,
                y,
                z,
                ..Default::default()
            });
        }
    }
    if let Some(quests) = taker_quests.get(&lookup_id) {
        for &quest in quests {
            bucket.push(TravelEntry {
                purpose: purpose::QUEST_TAKER,
                entry: stored_entry,
                quest_id: quest,
                level: 0,
                required_skill: 0,
                x,
                y,
                z,
                ..Default::default()
            });
        }
    }
}

/// Collapse `(entry, quest)` relation rows into `entry -> {quest ids}` (dropping non-positive ids).
fn group_quests(rows: Vec<(i32, i32)>) -> HashMap<i32, HashSet<u32>> {
    let mut map: HashMap<i32, HashSet<u32>> = HashMap::new();
    for (entry, quest) in rows {
        if let Ok(quest) = u32::try_from(quest)
            && quest != 0
        {
            map.entry(entry).or_default().insert(quest);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_index() -> TravelIndex {
        let mut by_map: HashMap<u32, Vec<TravelEntry>> = HashMap::new();
        by_map.insert(
            0,
            vec![
                TravelEntry {
                    purpose: purpose::VENDOR,
                    entry: 1,
                    quest_id: 0,
                    level: 0,
                    required_skill: 0,
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    ..Default::default()
                },
                TravelEntry {
                    purpose: purpose::GRIND,
                    entry: 2,
                    quest_id: 0,
                    level: 0,
                    required_skill: 0,
                    x: 50.0,
                    y: 0.0,
                    z: 0.0,
                    ..Default::default()
                },
                TravelEntry {
                    purpose: purpose::GRIND,
                    entry: 3,
                    quest_id: 0,
                    level: 0,
                    required_skill: 0,
                    x: 10.0,
                    y: 0.0,
                    z: 0.0,
                    ..Default::default()
                },
                TravelEntry {
                    purpose: purpose::QUEST_GIVER,
                    entry: 4,
                    quest_id: 99,
                    level: 0,
                    required_skill: 0,
                    x: 5.0,
                    y: 0.0,
                    z: 0.0,
                    ..Default::default()
                },
            ],
        );
        TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        }
    }

    #[test]
    fn find_returns_nearest_first_within_range_and_purpose() {
        // Arrange
        let index = sample_index();
        // Act — two grind spots at 10y and 50y from the origin.
        let hits = index.find(purpose::GRIND, 0, 0.0, 0.0, 1000.0, 5, 0, 0);
        // Assert — nearest (entry 3 @ 10y) before the farther (entry 2 @ 50y).
        let entries: Vec<i32> = hits.iter().map(|d| d.entry).collect();
        assert_eq!(entries, vec![3, 2]);
    }

    #[test]
    fn find_filters_by_purpose() {
        // Arrange
        let index = sample_index();
        // Act
        let hits = index.find(purpose::VENDOR, 0, 0.0, 0.0, 1000.0, 5, 0, 0);
        // Assert — only the vendor, not the grind/quest entries.
        assert_eq!(hits.len(), 1);
        assert_eq!(hits.first().map(|d| d.entry), Some(1));
    }

    /// Whose land a destination is on gates every purpose: a quest spot or grind field in an
    /// Alliance zone (Westfall) is never offered to a Horde bot, nor a Horde one (the Barrens) to an
    /// Alliance bot, while contested land is offered to both — the travel half of keeping each side
    /// on its own land.
    #[test]
    fn a_bot_is_never_routed_onto_the_other_sides_land() {
        // Arrange: one grind field on each kind of land, the side tagged as the build tags it.
        let mut by_map: HashMap<u32, Vec<TravelEntry>> = HashMap::new();
        by_map.insert(
            0,
            [(1, -100.0), (2, 0.0), (3, 100.0)]
                .into_iter()
                .map(|(entry, x)| TravelEntry {
                    purpose: purpose::GRIND | purpose::QUEST_GIVER,
                    entry,
                    x,
                    ..Default::default()
                })
                .collect(),
        );
        mark_zone_teams(&mut by_map, |_, x, _| {
            if x < -50.0 {
                ZoneTeam::Alliance
            } else if x > 50.0 {
                ZoneTeam::Horde
            } else {
                ZoneTeam::Contested
            }
        });
        let index = TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        };
        let offered = |team: u8| -> Vec<i32> {
            let mut entries: Vec<i32> = index
                .find(purpose::GRIND, 0, 0.0, 0.0, 1000.0, 10, 0, team)
                .iter()
                .map(|d| d.entry)
                .collect();
            entries.sort_unstable();
            entries
        };

        // Act / Assert
        assert_eq!(
            offered(0),
            vec![1, 2],
            "Alliance: its own land and contested"
        );
        assert_eq!(offered(1), vec![2, 3], "Horde: its own land and contested");
        let quests: Vec<i32> = index
            .find(purpose::QUEST_GIVER, 0, 0.0, 0.0, 1000.0, 10, 0, 1)
            .iter()
            .map(|d| d.entry)
            .collect();
        assert!(
            !quests.contains(&1),
            "no Westfall quest hub for a Horde bot"
        );
    }

    #[test]
    fn find_drops_enemy_faction_and_over_level_services() {
        let mut by_map: HashMap<u32, Vec<TravelEntry>> = HashMap::new();
        by_map.insert(
            0,
            vec![
                // A friendly, level-safe vendor — always returned.
                TravelEntry {
                    purpose: purpose::VENDOR,
                    entry: 1,
                    x: 0.0,
                    ..Default::default()
                },
                // A vendor in a HORDE town (its guards are hostile to an Alliance bot).
                TravelEntry {
                    purpose: purpose::VENDOR,
                    entry: 2,
                    hostile_horde: true,
                    x: 1.0,
                    ..Default::default()
                },
                // A vendor deep in a level-50 zone (Felwood) — lethal for a level-15 bot to reach.
                TravelEntry {
                    purpose: purpose::VENDOR,
                    entry: 3,
                    zone_level: 50,
                    x: 2.0,
                    ..Default::default()
                },
            ],
        );
        let index = TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        };

        // A level-15 HORDE bot (team 1): the hostile-to-Horde vendor is dropped and the level-50
        // vendor is over-level → only the safe vendor (entry 1) survives.
        let horde = index.find(purpose::VENDOR, 0, 0.0, 0.0, 1000.0, 5, 15, 1);
        assert_eq!(horde.iter().map(|d| d.entry).collect::<Vec<_>>(), vec![1]);

        // A level-15 ALLIANCE bot (team 0): NOT blocked by the hostile-to-Horde flag, but the level-50
        // zone still gates it → vendors 1 and 2 come back.
        let ally = index.find(purpose::VENDOR, 0, 0.0, 0.0, 1000.0, 5, 15, 0);
        assert_eq!(ally.iter().map(|d| d.entry).collect::<Vec<_>>(), vec![1, 2]);

        // A level-60 Alliance bot clears the zone gate → the level-50 vendor is reachable again.
        let high = index.find(purpose::VENDOR, 0, 0.0, 0.0, 1000.0, 5, 60, 0);
        assert_eq!(
            high.iter().map(|d| d.entry).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn find_respects_max_range() {
        // Arrange
        let index = sample_index();
        // Act — a 20y radius excludes the 50y grind spot.
        let hits = index.find(purpose::GRIND, 0, 0.0, 0.0, 20.0, 5, 0, 0);
        // Assert
        let entries: Vec<i32> = hits.iter().map(|d| d.entry).collect();
        assert_eq!(entries, vec![3]);
    }

    /// A grind/boss index with one in-band spot and two too-high ones for a level-1 bot.
    fn leveled_grind_index() -> TravelIndex {
        let mut by_map: HashMap<u32, Vec<TravelEntry>> = HashMap::new();
        by_map.insert(
            0,
            vec![
                TravelEntry {
                    purpose: purpose::GRIND,
                    entry: 1,
                    quest_id: 0,
                    level: 3, // within a lvl-1 bot's band (−8..=+2)
                    required_skill: 0,
                    x: 10.0,
                    y: 0.0,
                    z: 0.0,
                    ..Default::default()
                },
                TravelEntry {
                    purpose: purpose::GRIND,
                    entry: 2,
                    quest_id: 0,
                    level: 15, // far above band
                    required_skill: 0,
                    x: 20.0,
                    y: 0.0,
                    z: 0.0,
                    ..Default::default()
                },
                TravelEntry {
                    purpose: purpose::BOSS,
                    entry: 3,
                    quest_id: 0,
                    level: 30, // far above band
                    required_skill: 0,
                    x: 30.0,
                    y: 0.0,
                    z: 0.0,
                    ..Default::default()
                },
            ],
        );
        TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        }
    }

    #[test]
    fn find_level_gates_grind_to_the_bot_band() {
        // Arrange
        let index = leveled_grind_index();
        // Act — a level-1 bot asking for grind/boss spots.
        let hits = index.find(purpose::GRIND | purpose::BOSS, 0, 0.0, 0.0, 1000.0, 5, 1, 0);
        // Assert — only the level-3 spot is reachable; the level-15/30 ones are filtered out.
        let entries: Vec<i32> = hits.iter().map(|d| d.entry).collect();
        assert_eq!(entries, vec![1]);
    }

    #[test]
    fn find_with_unknown_bot_level_does_not_gate() {
        // Arrange
        let index = leveled_grind_index();
        // Act — bot_level 0 (unknown) disables the band, so all three come back, nearest first.
        let hits = index.find(purpose::GRIND | purpose::BOSS, 0, 0.0, 0.0, 1000.0, 5, 0, 0);
        // Assert
        assert_eq!(hits.len(), 3);
    }

    #[test]
    fn find_carries_quest_id_for_quest_relations() {
        // Arrange
        let index = sample_index();
        // Act
        let hits = index.find(purpose::QUEST_GIVER, 0, 0.0, 0.0, 1000.0, 5, 0, 0);
        // Assert
        assert_eq!(hits.len(), 1);
        assert_eq!(hits.first().map(|d| d.quest_id), Some(99));
    }

    #[test]
    fn find_from_another_map_returns_cross_map_fallback() {
        // Arrange — the bot is on a map with no destinations of its own.
        let index = sample_index();
        // Act — query grind from map 571 (unknown); the index has grind spots on map 0.
        let hits = index.find(purpose::GRIND, 571, 0.0, 0.0, 1000.0, 5, 0, 0);
        // Assert — the map-0 grind spots come back as cross-map fallback, tagged with their map.
        let maps: Vec<u32> = hits.iter().map(|d| d.map_id).collect();
        let entries: Vec<i32> = hits.iter().map(|d| d.entry).collect();
        assert_eq!(maps, vec![0, 0]);
        // Cross-map order is (map, in-map distance): entry 3 @10y before entry 2 @50y.
        assert_eq!(entries, vec![3, 2]);
    }

    /// A two-map index: a near grind spot on the bot's map and a farm-target spot on another.
    fn two_map_index() -> TravelIndex {
        let mut by_map: HashMap<u32, Vec<TravelEntry>> = HashMap::new();
        by_map.insert(
            0,
            vec![TravelEntry {
                purpose: purpose::GRIND,
                entry: 10,
                quest_id: 0,
                level: 0,
                required_skill: 0,
                x: 5.0,
                y: 0.0,
                z: 0.0,
                ..Default::default()
            }],
        );
        by_map.insert(
            1,
            vec![TravelEntry {
                purpose: purpose::GRIND,
                entry: 20,
                quest_id: 0,
                level: 0,
                required_skill: 0,
                x: 5.0,
                y: 0.0,
                z: 0.0,
                ..Default::default()
            }],
        );
        TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        }
    }

    #[test]
    fn find_prefers_same_map_then_appends_cross_map() {
        // Arrange
        let index = two_map_index();
        // Act — from map 0.
        let hits = index.find(purpose::GRIND, 0, 0.0, 0.0, 1000.0, 5, 0, 0);
        // Assert — same-map (entry 10, map 0) first, the other map's spot (entry 20, map 1) appended.
        assert_eq!(hits.first().map(|d| (d.map_id, d.entry)), Some((0, 10)));
        assert!(hits.iter().any(|d| d.map_id == 1 && d.entry == 20));
    }

    #[test]
    fn find_filtered_matches_a_negative_gameobject_entry() {
        // Arrange — a herbalism gather node (gameobject, entry stored negated).
        let mut by_map: HashMap<u32, Vec<TravelEntry>> = HashMap::new();
        by_map.insert(
            0,
            vec![TravelEntry {
                purpose: purpose::GATHER_HERBALISM,
                entry: -1721,
                quest_id: 0,
                level: 0,
                required_skill: 0,
                x: 5.0,
                y: 0.0,
                z: 0.0,
                ..Default::default()
            }],
        );
        let index = TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        };
        // Act — the guild farm query passes the signed drop entry (-1721) + the herbalism purpose.
        let hits = index.find_filtered(
            purpose::GATHER_HERBALISM,
            &[-1721],
            0,
            0,
            0.0,
            0.0,
            1000.0,
            5,
        );
        // Assert
        assert_eq!(hits.len(), 1);
        assert_eq!(hits.first().map(|d| d.entry), Some(-1721));
    }

    #[test]
    fn explore_resolves_a_zone_by_name_case_insensitively() {
        // Arrange
        let mut explore: HashMap<String, (u32, f32, f32, f32)> = HashMap::new();
        explore.insert("westfall".to_string(), (0, 100.0, 200.0, 30.0));
        let index = TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map: HashMap::new(),
            explore,
        };
        // Act — mixed case resolves the same zone.
        let dest = index.explore("WestFall");
        // Assert — the stored ground position, tagged EXPLORE.
        let dest = dest.expect("zone resolves");
        assert_eq!(
            (dest.map_id, dest.x, dest.y, dest.z),
            (0, 100.0, 200.0, 30.0)
        );
        assert_eq!(dest.purpose, purpose::EXPLORE);
        assert!(index.explore("Nowhere").is_none());
    }

    #[test]
    fn find_filtered_locates_an_entry_on_another_map() {
        // Arrange — the wanted farm mob (entry 20) only spawns on map 1.
        let index = two_map_index();
        // Act — from map 0, filter to entry 20.
        let hits = index.find_filtered(purpose::GRIND, &[20], 0, 0, 0.0, 0.0, 1000.0, 5);
        // Assert — found cross-map, tagged with map 1; the same-map entry 10 is filtered out.
        assert_eq!(hits.len(), 1);
        assert_eq!(hits.first().map(|d| (d.map_id, d.entry)), Some((1, 20)));
    }

    fn quest_row(entry: i32, minlevel: i16, questlevel: i16) -> QuestRow {
        QuestRow {
            entry,
            minlevel,
            questlevel,
            quest_type: 0,
            requiredraces: 0,
            reqcreatureorgoid1: 0,
            reqcreatureorgoid2: 0,
            reqcreatureorgoid3: 0,
            reqcreatureorgoid4: 0,
            reqitemid1: 0,
            reqitemid2: 0,
            reqitemid3: 0,
            reqitemid4: 0,
        }
    }

    #[test]
    fn a_quest_fits_a_bot_of_its_level_and_side_only() {
        let gate = quest_row(1, 4, 6).gate();
        assert!(gate.fits(6, 0) && gate.fits(5, 1), "at level, either side");
        assert!(!gate.fits(3, 0), "below the quest's minimum level");
        assert!(!gate.fits(4, 0), "more than a level under the quest");
        assert!(!gate.fits(20, 0), "trivial (grey) to a level-20 bot");
        let alliance_only = QuestRow {
            requiredraces: 0x01,
            ..quest_row(2, 1, 5)
        }
        .gate();
        assert!(alliance_only.fits(5, 0));
        assert!(
            !alliance_only.fits(5, 1),
            "a human-only quest is not for a Horde bot"
        );
    }

    /// The live death: a level-1 bot sent to a Young Wolf spawn among level-5 Mangy Wolves. A quest
    /// spot with a mob more than two levels above the bot within its pull area is not offered.
    #[test]
    fn a_quest_spot_among_mobs_well_above_the_bot_is_not_offered() {
        let gate = quest_row(7, 1, 2).gate();
        let objective = |x: f32| TravelEntry {
            purpose: purpose::QUEST_OBJECTIVE1,
            entry: 299,
            quest_id: 7,
            quest: Some(gate),
            x,
            ..Default::default()
        };
        let mangy_wolf = TravelEntry {
            purpose: purpose::GRIND,
            entry: 525,
            level: 5,
            x: 1012.0,
            ..Default::default()
        };
        let mut entries = vec![objective(1000.0), objective(2000.0), mangy_wolf];
        mark_spot_danger(&mut entries);
        let index = TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map: [(0, entries)].into_iter().collect(),
            explore: HashMap::new(),
        };
        let at_level = |level: u8| {
            index
                .find(
                    purpose::QUEST_OBJECTIVE1,
                    0,
                    1000.0,
                    0.0,
                    3000.0,
                    10,
                    level,
                    0,
                )
                .iter()
                .map(|d| d.x)
                .collect::<Vec<_>>()
        };
        assert_eq!(at_level(1), vec![2000.0], "not among the level-5 wolves");
        assert_eq!(at_level(3), vec![1000.0, 2000.0], "a level-3 bot may go");
    }

    /// Most of Mulgore's quests carry `RequiredRaces = 0`; only their givers' faction makes them
    /// Horde. An Alliance bot is not sent to them.
    #[test]
    fn a_quest_only_the_other_sides_npcs_give_is_not_for_this_side() {
        const HORDE_GIVER: i32 = 2981;
        const NEUTRAL_GIVER: i32 = 2496;
        const ITEM_STARTED: u32 = 30;
        let mut table = QuestTable::from_rows(vec![
            quest_row(10, 1, 5),
            quest_row(20, 1, 5),
            quest_row(ITEM_STARTED.cast_signed(), 1, 5),
        ]);
        let givers: HashMap<i32, HashSet<u32>> = [
            (HORDE_GIVER, HashSet::from([10, 20])),
            (NEUTRAL_GIVER, HashSet::from([20])),
        ]
        .into_iter()
        .collect();
        table.narrow_to_giver_sides(&giver_sides(&givers, |entry| match entry {
            HORDE_GIVER => Some(0b10),
            NEUTRAL_GIVER => Some(0b11),
            _ => None,
        }));
        let gate = |quest| table.get(quest).expect("quest");
        assert!(
            !gate(10).fits(5, 0),
            "a Horde giver's quest is not an Alliance quest"
        );
        assert!(gate(10).fits(5, 1), "it is a Horde one");
        assert!(gate(20).fits(5, 0), "a neutral giver hands it to both");
        assert!(
            gate(ITEM_STARTED).fits(5, 0),
            "no giver: the race mask decides"
        );
    }

    #[test]
    fn group_quests_and_elite_or_over_level_objective_mobs_are_not_for_a_lone_bot() {
        let elite_quest = QuestRow {
            quest_type: 1,
            ..quest_row(1, 1, 10)
        }
        .gate();
        assert!(!elite_quest.fits(10, 0), "QUEST_TYPE_ELITE");
        let gate = quest_row(2, 1, 10).gate();
        let normal = QuestGate {
            mob: Some((9, 10, 0)),
            ..gate
        };
        assert!(normal.fits(10, 0));
        let elite_mob = QuestGate {
            mob: Some((9, 10, 1)),
            ..gate
        };
        assert!(!elite_mob.fits(10, 0), "an elite objective mob");
        let over = QuestGate {
            mob: Some((12, 14, 0)),
            ..gate
        };
        assert!(!over.fits(10, 0), "objective mobs all above the bot");
    }

    #[test]
    fn objectives_map_kills_uses_and_drops_to_their_sources() {
        // Quest 7: kill creature 100 (objective 1), use object 300 (objective 2), loot item 900
        // (objective 1) — 900 drops from creature loot 40 at 30% and from chest loot 50 (a quest
        // item); item 901 (objective 2) drops at 2% from loot 41 and is not a quest item.
        let quests = QuestTable::from_rows(vec![QuestRow {
            reqcreatureorgoid1: 100,
            reqcreatureorgoid2: -300,
            reqitemid1: 900,
            reqitemid2: 901,
            ..quest_row(7, 1, 5)
        }]);
        let quest_items: HashSet<i32> = [900].into_iter().collect();
        let objectives = QuestObjectives::from_tables(
            &quests,
            &quest_items,
            &[(40, 900, 30.0), (41, 901, 2.0)],
            &[(50, 900, -100.0)],
        );
        assert_eq!(
            objectives.kills.get(&100),
            Some(&vec![(7, purpose::QUEST_OBJECTIVE1)])
        );
        assert_eq!(
            objectives.uses.get(&300),
            Some(&vec![(7, purpose::QUEST_OBJECTIVE1 << 1)])
        );
        assert_eq!(
            objectives.creature_drops.get(&40),
            Some(&vec![(7, purpose::QUEST_OBJECTIVE1)])
        );
        assert_eq!(
            objectives.chest_drops.get(&50),
            Some(&vec![(7, purpose::QUEST_OBJECTIVE1)])
        );
        assert!(
            !objectives.creature_drops.contains_key(&41),
            "a rare drop of a non-quest item is no objective source"
        );
    }

    #[test]
    fn a_quest_objective_query_returns_only_spots_of_quests_the_bot_would_be_on() {
        let fits = quest_row(1, 1, 5).gate();
        let too_high = quest_row(2, 12, 14).gate();
        let mut by_map: HashMap<u32, Vec<TravelEntry>> = HashMap::new();
        by_map.insert(
            0,
            vec![
                TravelEntry {
                    purpose: purpose::QUEST_OBJECTIVE1,
                    entry: 100,
                    quest_id: 1,
                    quest: Some(QuestGate {
                        mob: Some((4, 5, 0)),
                        ..fits
                    }),
                    x: 10.0,
                    ..Default::default()
                },
                TravelEntry {
                    purpose: purpose::QUEST_OBJECTIVE1,
                    entry: 101,
                    quest_id: 2,
                    quest: Some(too_high),
                    x: 5.0,
                    ..Default::default()
                },
                TravelEntry {
                    purpose: purpose::QUEST_GIVER,
                    entry: 102,
                    quest_id: 2,
                    quest: Some(too_high),
                    x: 1.0,
                    ..Default::default()
                },
            ],
        );
        let index = TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        };
        let hits = index.find(
            purpose::QUEST_ALL_OBJ | purpose::QUEST_GIVER,
            0,
            0.0,
            0.0,
            1000.0,
            5,
            5,
            0,
        );
        assert_eq!(hits.iter().map(|d| d.entry).collect::<Vec<_>>(), vec![100]);
    }

    #[test]
    fn grind_queries_skip_friendly_npcs_and_npcflag_creatures() {
        // A quest giver or non-attackable NPC with a loot table is never tagged GRIND.
        assert_eq!(base_purpose(3, 0, 0, 7, 3389) & purpose::GRIND, 0);
        assert_eq!(
            base_purpose(0, NON_GRIND_UNIT_FLAGS, 0, 7, 1754) & purpose::GRIND,
            0
        );
        assert_ne!(base_purpose(0, 0, 0, 1, 2408) & purpose::GRIND, 0);

        let mut by_map = HashMap::new();
        by_map.insert(
            0,
            vec![
                // Friendly Alliance noble (e.g. Lord Gregor Lescovar) right next door.
                TravelEntry {
                    purpose: purpose::GRIND,
                    entry: 1754,
                    level: 31,
                    friendly_alliance: true,
                    x: 10.0,
                    ..Default::default()
                },
                // Real neutral/hostile outdoor mob further away.
                TravelEntry {
                    purpose: purpose::GRIND,
                    entry: 2408,
                    level: 30,
                    x: 500.0,
                    ..Default::default()
                },
            ],
        );
        let index = TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        };
        let alliance_hits = index.find(purpose::GRIND, 0, 0.0, 0.0, 2000.0, 5, 30, 0);
        assert_eq!(
            alliance_hits.iter().map(|d| d.entry).collect::<Vec<_>>(),
            vec![2408],
            "Alliance bot must skip friendly Alliance NPCs when searching for GRIND spots"
        );
    }

    #[test]
    fn enemy_guard_perimeter_blocks_opposing_faction_grind_but_not_friendly_faction() {
        let mut entries = vec![
            // Scorpashi Snapper right outside Ghost Walker Post (lv50 Horde guard at (-1314, 1694)).
            TravelEntry {
                purpose: purpose::GRIND,
                entry: 4696,
                level: 31,
                x: -1421.0,
                y: 1674.0,
                ..Default::default()
            },
            // Safe Scorpashi Snapper far from Ghost Walker Post.
            TravelEntry {
                purpose: purpose::GRIND,
                entry: 4697,
                level: 31,
                x: -1800.0,
                y: 1674.0,
                ..Default::default()
            },
        ];
        // Horde lv50 Ghost Walker Brave (hostile to Alliance only).
        mark_enemy_guard_danger(&mut entries, &[(-1314.0, 1694.0, 50)], &[]);
        let mut by_map = HashMap::new();
        by_map.insert(1, entries);
        let index = TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        };

        let alliance = index.find(purpose::GRIND, 1, -1421.0, 1674.0, 2000.0, 5, 33, 0);
        assert_eq!(
            alliance.iter().map(|d| d.entry).collect::<Vec<_>>(),
            vec![4697],
            "lv33 Alliance bot must skip grind spot inside lv50 Horde guard perimeter"
        );

        let horde = index.find(purpose::GRIND, 1, -1421.0, 1674.0, 2000.0, 5, 33, 1);
        assert_eq!(
            horde.iter().map(|d| d.entry).collect::<Vec<_>>(),
            vec![4696, 4697],
            "lv33 Horde bot is friendly to Ghost Walker Braves and keeps both spots"
        );
    }

    /// The old full-scan query: every entry `accept` takes, same map within range nearest first,
    /// then the cross-map head ordered by (map, distance) — the reference the grid must match.
    fn brute_force_query(
        index: &TravelIndex,
        accept: impl Fn(&TravelEntry) -> bool,
        map: u32,
        cx: f32,
        cy: f32,
        max_range: f32,
        max_results: usize,
    ) -> Vec<(u32, i32)> {
        let max_sq = max_range * max_range;
        let mut same: Vec<(f32, &TravelEntry)> = index
            .by_map
            .get(&map)
            .into_iter()
            .flatten()
            .filter(|entry| accept(entry))
            .filter_map(|entry| {
                let dist_sq = (entry.x - cx).powi(2) + (entry.y - cy).powi(2);
                (dist_sq <= max_sq).then_some((dist_sq, entry))
            })
            .collect();
        same.sort_by(|a, b| a.0.total_cmp(&b.0));
        same.truncate(max_results);
        let mut cross: Vec<(u32, f32, &TravelEntry)> = index
            .by_map
            .iter()
            .filter(|(other, _)| **other != map)
            .flat_map(|(other, entries)| {
                entries
                    .iter()
                    .filter(|entry| accept(entry))
                    .map(move |entry| {
                        let dist_sq = (entry.x - cx).powi(2) + (entry.y - cy).powi(2);
                        (*other, dist_sq, entry)
                    })
            })
            .collect();
        cross.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        same.into_iter()
            .map(|(_, entry)| (map, entry.entry))
            .chain(
                cross
                    .into_iter()
                    .take(16)
                    .map(|(other, _, entry)| (other, entry.entry)),
            )
            .collect()
    }

    #[test]
    fn the_grid_query_returns_exactly_what_a_full_scan_does() {
        // Arrange: three maps of scattered destinations with mixed purposes, some sharing a spot
        // (ties) and some far outside any continent (clamped cells).
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            u32::try_from(seed >> 40).expect("24 bits fit a u32")
        };
        let coord = |raw: u32| f32::from(u16::try_from(raw % 40_000).expect("fits")) - 20_000.0;
        let mut by_map: HashMap<u32, Vec<TravelEntry>> = HashMap::new();
        let mut entry_id = 0;
        for map in [0_u32, 1, 30] {
            let entries = by_map.entry(map).or_default();
            for i in 0..3_000 {
                entry_id += 1;
                let (x, y) = if i % 97 == 0 {
                    (90_000.0, -75_000.0)
                } else if i % 13 == 0 {
                    (512.0, 512.0)
                } else {
                    (coord(next()), coord(next()))
                };
                entries.push(TravelEntry {
                    purpose: 1 << (next() % 6),
                    entry: entry_id,
                    x,
                    y,
                    ..TravelEntry::default()
                });
            }
        }
        let index = TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        };

        for case in 0..200_u32 {
            let map = match case % 4 {
                0 => 0,
                1 => 1,
                2 => 30,
                _ => 7,
            };
            let (cx, cy) = if case % 17 == 0 {
                (512.0, 512.0)
            } else {
                (coord(next()), coord(next()))
            };
            let max_range = match case % 5 {
                0 => 50.0,
                1 => 700.0,
                2 => 3_000.0,
                _ => 1.0e9,
            };
            let purpose_flags = (next() % 63) + 1;
            let max_results = 1 + next() % 40;
            // Act
            let got: Vec<(u32, i32)> = index
                .find_filtered(purpose_flags, &[], 0, map, cx, cy, max_range, max_results)
                .into_iter()
                .map(|dest| (dest.map_id, dest.entry))
                .collect();
            // Assert
            let want = brute_force_query(
                &index,
                |entry| entry.purpose & purpose_flags != 0,
                map,
                cx,
                cy,
                max_range,
                max_results as usize,
            );
            assert_eq!(
                got, want,
                "case {case}: map {map} at ({cx}, {cy}) range {max_range}"
            );
        }
    }

    #[test]
    fn class_trainer_query_returns_only_matching_class_trainers() {
        let mut by_map = HashMap::new();
        by_map.insert(
            0,
            vec![
                // Closer Warrior trainer (class 1) — must be skipped for a Mage.
                TravelEntry {
                    purpose: purpose::TRAINER,
                    entry: 914,
                    trainer_class: 1,
                    x: 10.0,
                    ..Default::default()
                },
                // Closer profession trainer with trainer_class 0 — must be skipped.
                TravelEntry {
                    purpose: purpose::TRAINER,
                    entry: 3001,
                    trainer_class: 0,
                    x: 15.0,
                    ..Default::default()
                },
                // Further Mage trainer (class 8) — the only valid match for a Mage.
                TravelEntry {
                    purpose: purpose::TRAINER,
                    entry: 328,
                    trainer_class: 8,
                    x: 200.0,
                    ..Default::default()
                },
            ],
        );
        let index = TravelIndex {
            grids: std::sync::OnceLock::new(),
            by_map,
            explore: HashMap::new(),
        };
        let got: Vec<i32> = index
            .find_for_class(purpose::TRAINER, 0, 0.0, 0.0, 500.0, 5, 20, 0, 8)
            .into_iter()
            .map(|d| d.entry)
            .collect();
        assert_eq!(got, vec![328]);
    }
}
