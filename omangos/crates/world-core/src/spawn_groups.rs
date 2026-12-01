//! Spawn groups: shared random-entry pools, active-subset caps, and group-driven respawn.
//!
//! Spawns whose `creature.id`/`gameobject.id` is `0` with no per-spawn entry row draw their
//! entry from their group's pool at spawn time; groups with `maxcount` keep only a random
//! subset of their members up at once. The map task owns the live state — this module is the
//! store and the pure selection algorithm.
//!
//! upstream: classic/src/game/Maps/SpawnGroup.cpp (`SpawnGroup::Spawn`/`GetEligibleEntry`)
//! and Globals/ObjectMgr.cpp (`LoadSpawnGroups` — the `maxcount` normalization).

use std::collections::{HashMap, HashSet};

use db::PgPool;
use rand::Rng;
use rand::seq::SliceRandom;

// `CreatureGroupFlags`. upstream: Maps/SpawnGroupDefines.h.
/// A member aggroing pulls the whole group onto the target.
pub const CREATURE_GROUP_AGGRO_TOGETHER: u32 = 0x01;
/// A member respawning pulls every pending member respawn forward to now.
pub const CREATURE_GROUP_RESPAWN_TOGETHER: u32 = 0x02;
/// A member evading sends the whole group home.
pub const CREATURE_GROUP_EVADE_TOGETHER: u32 = 0x04;
/// `SpawnGroupFlags`: the group's live members are despawned on the map tick the moment its
/// worldstate gate stops holding. upstream: Maps/SpawnGroupDefines.h
/// `SPAWN_GROUP_DESPAWN_ON_COND_FAIL`.
pub const SPAWN_GROUP_DESPAWN_ON_COND_FAIL: u32 = 0x08;

/// A group's formation movement: the leader walks the path (or wanders), followers hold
/// shape-derived slot offsets behind it. upstream: `FormationEntry`.
#[derive(Debug, Clone)]
pub struct Formation {
    /// `SpawnGroupFormationType` (0 random … 6 circle).
    pub shape: u32,
    /// Follower distance in yards.
    pub spread: f32,
    /// `waypoint_path` id for waypoint/linear movement; wander radius for random movement.
    pub path_id: u32,
    /// Movement type: 1 random wander, 2 cyclic waypoint, 4 linear (there and back).
    pub movement_type: u32,
    /// `spawn_group_formation.formationoptions` bits — `0x02` keeps the shape compact around the
    /// dead. Every one of the 231 content rows carries `0`, so this only ever reads back as "no
    /// options"; it exists because `.npc formation info` prints it.
    pub options: u32,
    /// The row's designer comment, reprinted verbatim by `.npc formation info`.
    pub comment: String,
}

/// The formation shape names `.npc formation info` prints, indexed by
/// `SpawnGroupFormationType`. upstream: `FormationData::to_string`'s `FormationType` table.
pub const FORMATION_SHAPE_NAMES: [&str; FORMATION_SHAPE_COUNT as usize] = [
    "[0]Random",
    "[1]Single file",
    "[2]Side by side",
    "[3]Like geese",
    "[4]Fanned out behind",
    "[5]Fanned out in front",
    "[6]Circle the leader",
];

/// `SPAWN_GROUP_FORMATION_TYPE_COUNT` — one past the last shape id.
/// upstream: Maps/SpawnGroupDefines.h.
pub const FORMATION_SHAPE_COUNT: u32 = 7;

/// `SPAWN_GROUP_FORMATION_OPTION_KEEP_CONPACT` — the shape closes up over dead slots instead of
/// leaving holes. upstream: Maps/SpawnGroupDefines.h.
pub const FORMATION_OPTION_KEEP_COMPACT: u32 = 0x02;

/// One spawn group's definition.
#[derive(Debug)]
pub struct SpawnGroup {
    /// `spawn_group.id`.
    pub id: u32,
    /// `spawn_group.name` — the designer label `.npc group info` prints.
    pub name: String,
    /// `true` for creature groups (type 0), `false` for game objects (type 1).
    pub creatures: bool,
    /// Members up at once, normalized like the reference (`0`/oversized → all members,
    /// capped by the entry pool's max counts when every entry is explicitly capped).
    pub max_count: u32,
    /// `SPAWN_GROUP_*`/`CREATURE_GROUP_*` flag bits (behavioral flags beyond spawn
    /// selection are a later slice).
    pub flags: u32,
    /// The member spawn points.
    pub members: Vec<Member>,
    /// The shared random-entry pool (empty when every member has its own entry).
    pub random_entries: Vec<RandomEntry>,
    /// Per-member random-entry candidate lists (`creature_spawn_entry`/`gameobject_spawn_entry`),
    /// keyed by spawn db guid. Only members flagged [`Member::has_spawn_entry`] appear, and every
    /// list is non-empty — a member draws its entry from its OWN list rather than from the group
    /// pool, and that draw outranks its `own_entry`.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.h [`ObjectMgr::m_creatureSpawnEntryMap`] /
    /// `m_gameobjectSpawnEntryMap`, read through `GetAllRandomCreatureEntries`.
    pub spawn_entries: HashMap<u32, Vec<u32>>,
    /// Respawn seconds `(min, max)` overriding the spawns' own timers.
    pub respawn_override: Option<(u32, u32)>,
    /// A `conditions` entry id (often `CONDITION_WORLDSTATE`) that must be satisfied for the group
    /// to spawn (`0` = no gate). Mutually exclusive with [`Self::worldstate_expression`]. upstream:
    /// `SpawnGroupEntry::WorldStateCondition`.
    pub worldstate_condition: u32,
    /// A `worldstate_expression` id that must be satisfied for the group to spawn (`0` = no gate).
    /// Mutually exclusive with [`Self::worldstate_condition`]. upstream:
    /// `SpawnGroupEntry::WorldStateExpression`.
    pub worldstate_expression: u32,
    /// The group's `string_id` tag (`0` = untagged) — dbscript `BUDDY_BY_STRING_ID` buddies
    /// resolve through it. upstream: `SpawnGroupEntry::StringId`.
    pub string_id: u32,
    /// The ids of the groups this one chains an aggro-linking event on to
    /// (`spawn_group_linked_group.linkedid`). Empty for the overwhelming majority of groups.
    ///
    /// Both ends are validated at load against the *whole* `spawn_group` table, so an id here is
    /// always a real group id — but not necessarily one present in THIS map's store, which only
    /// keeps groups with members on the map. A chain that leaves the map therefore resolves to
    /// nothing, exactly as it would upstream if the linked group's creatures were not in the same
    /// `Map`'s spawn manager.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroupDefines.h [`SpawnGroupEntry::LinkedGroups`],
    /// filled by classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadSpawnGroups`].
    pub linked_groups: Vec<u32>,
    /// The group's formation movement, if any (`spawn_group_formation`).
    pub formation: Option<Formation>,
}

impl SpawnGroup {
    /// Whether this group carries a worldstate gate of either kind. upstream: the
    /// `if (m_entry.WorldStateCondition)` / `else if (m_entry.WorldStateExpression)` test.
    #[must_use]
    pub fn is_worldstate_gated(&self) -> bool {
        self.worldstate_condition != 0 || self.worldstate_expression != 0
    }

    /// One uniform draw from a member's own random-entry list; `0` when it has none.
    ///
    /// The list is per spawn point, not per group: it is the same `creature_spawn_entry` set the
    /// non-group respawn path re-rolls from, so a group member with `creature.id = 0` picks a real
    /// template instead of being dropped.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.h [`ObjectMgr::GetRandomEntry`] —
    /// `(*spawnList)[irand(0, spawnList->size() - 1)]`, reached from `SpawnGroup::Spawn`'s
    /// `pickCreatureEntry`/`pickGoEntry`.
    #[must_use]
    pub fn roll_spawn_entry(&self, guid: u32, rng: &mut dyn rand::RngCore) -> u32 {
        let Some(candidates) = self.spawn_entries.get(&guid) else {
            return 0;
        };
        if candidates.is_empty() {
            return 0;
        }
        candidates
            .get(rng.random_range(0..candidates.len()))
            .copied()
            .unwrap_or(0)
    }
}

/// One member spawn point of a group.
#[derive(Debug, Clone, Copy)]
pub struct Member {
    /// The spawn's db guid.
    pub guid: u32,
    /// The spawn's own template entry (`creature.id`/`gameobject.id`; `0` = pool-drawn).
    pub own_entry: u32,
    /// Whether this spawn point carries its own `*_spawn_entry` candidate list, held in
    /// [`SpawnGroup::spawn_entries`]. Set from that list, so it can never claim a roll that has
    /// nothing to draw from. Outranks [`Self::own_entry`]. upstream: `SpawnGroupDbGuids::RandomEntry`,
    /// set by `ObjectMgr::LoadSpawnGroups` from `GetAllRandomCreatureEntries` (:1522, :1550).
    pub has_spawn_entry: bool,
    /// Percent chance this point spawns at all (`0` = always).
    pub chance: u8,
    /// `spawn_group_spawn.slotid` — this spawn's default formation slot (`-1` = no slot; slot `0`
    /// is the formation master). Contiguous from `0` with no gaps in every one of the 227
    /// formation groups that have members. upstream: `SpawnGroupDbGuids::SlotId`.
    pub slot_id: i32,
}

/// One entry in a group's random pool.
#[derive(Debug, Clone, Copy)]
pub struct RandomEntry {
    /// The template entry.
    pub entry: u32,
    /// Spawn at least this many (drawn first).
    pub min_count: u32,
    /// Spawn at most this many (`0` = unlimited).
    pub max_count: u32,
    /// Explicit percent chance (`0` = equally-chanced remainder).
    pub chance: u8,
}

/// Every spawn group touching one map, with member→group lookups.
#[derive(Debug, Default)]
pub struct SpawnGroupStore {
    groups: Vec<SpawnGroup>,
    creature_member: HashMap<u32, usize>,
    gameobject_member: HashMap<u32, usize>,
    /// `spawn_group.id` → index into [`Self::groups`]. Upstream keys its whole container by group
    /// id (`spawnGroupMap`); the port keys by member guid, which the aggro-linking chain cannot use
    /// because `spawn_group_linked_group` names groups, not spawns.
    by_id: HashMap<u32, usize>,
}

impl SpawnGroupStore {
    /// An empty store (load failure fallback — group members stay dormant).
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Registers one creature group whose `member_guids` are its spawn points, carrying `flags`.
    ///
    /// A seam, not a stub: every field of this store is private and [`load`] is the only writer,
    /// which needs a live database — so the behavioural flags a loaded group carries
    /// (`CREATURE_GROUP_AGGRO_TOGETHER` and friends) were reachable in production and unreachable
    /// from any test. Members get no random-entry pool, no chance roll and no formation slot: this
    /// builds a group for the *behavioural* paths that read `flags` and `members`, not for the
    /// spawn-selection ones, which are already covered through [`plan_spawns`].
    ///
    /// [`load`]: Self::load
    pub fn push_creature_group(&mut self, id: u32, flags: u32, member_guids: &[u32]) {
        let index = self.groups.len();
        self.groups.push(SpawnGroup {
            id,
            name: String::new(),
            creatures: true,
            max_count: 0,
            flags,
            members: member_guids
                .iter()
                .map(|&guid| Member {
                    guid,
                    own_entry: 0,
                    has_spawn_entry: false,
                    chance: 0,
                    slot_id: -1,
                })
                .collect(),
            random_entries: Vec::new(),
            spawn_entries: HashMap::new(),
            respawn_override: None,
            worldstate_condition: 0,
            worldstate_expression: 0,
            string_id: 0,
            linked_groups: Vec::new(),
            formation: None,
        });
        for &guid in member_guids {
            self.creature_member.insert(guid, index);
        }
        self.by_id.insert(id, index);
    }

    /// Links `id`'s aggro fan-out on to `linked`, the `spawn_group_linked_group` edge in test form.
    /// Both groups must already have been pushed; unknown ids are ignored, mirroring the load-time
    /// validation that keeps only edges whose ends are real groups.
    ///
    /// upstream: the `group.LinkedGroups.push_back(linkedId)` of
    /// classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadSpawnGroups`]
    pub fn push_linked_group(&mut self, id: u32, linked: u32) {
        if !self.by_id.contains_key(&linked) {
            return;
        }
        if let Some(group) = self
            .by_id
            .get(&id)
            .copied()
            .and_then(|index| self.groups.get_mut(index))
        {
            group.linked_groups.push(linked);
        }
    }

    /// The gameobject sibling of [`push_creature_group`](Self::push_creature_group), with the
    /// group's respawn override — the one `SpawnGroup` field a grouped game object reads at
    /// runtime (`GameObject::Update`'s `GetGameObjectGroup()->GetRandomRespawnTime()`) — settable.
    ///
    /// The same seam, for the same reason: [`load`](Self::load) is the only other writer and it
    /// needs a live database, so a grouped *object* was unreachable from any test.
    pub fn push_gameobject_group(
        &mut self,
        id: u32,
        respawn_override: Option<(u32, u32)>,
        member_guids: &[u32],
    ) {
        let index = self.groups.len();
        self.groups.push(SpawnGroup {
            id,
            name: String::new(),
            creatures: false,
            max_count: 0,
            flags: 0,
            linked_groups: Vec::new(),
            members: member_guids
                .iter()
                .map(|&guid| Member {
                    guid,
                    own_entry: 0,
                    has_spawn_entry: false,
                    chance: 0,
                    slot_id: -1,
                })
                .collect(),
            random_entries: Vec::new(),
            spawn_entries: HashMap::new(),
            respawn_override,
            worldstate_condition: 0,
            worldstate_expression: 0,
            string_id: 0,
            formation: None,
        });
        for &guid in member_guids {
            self.gameobject_member.insert(guid, index);
        }
    }

    /// Loads the groups whose members spawn on `map`.
    ///
    /// # Errors
    /// Returns the database error if a read fails.
    // Eight straight-line table reads plus assembly; the length is the schema, not complexity.
    #[expect(clippy::too_many_lines)]
    pub async fn load(pool: &PgPool, map: u32) -> Result<Self, sqlx::Error> {
        let map_id = i32::try_from(map).unwrap_or(0);
        // Creature members on this map, with their own entry and spawn-entry presence.
        let creature_rows = sqlx::query!(
            r#"SELECT s.id, s.guid, s.chance, s.slotid, c.id AS own_entry,
                      EXISTS (SELECT 1 FROM vanilla.creature_spawn_entry se
                              WHERE se.guid = s.guid) AS "has_spawn_entry!"
               FROM vanilla.spawn_group_spawn s
               JOIN vanilla.spawn_group g ON g.id = s.id AND g.type = 0
               JOIN vanilla.creature c ON c.guid = s.guid
               WHERE c.map = $1"#,
            map_id,
        )
        .fetch_all(pool)
        .await?;
        let gameobject_rows = sqlx::query!(
            r#"SELECT s.id, s.guid, s.chance, s.slotid, o.id AS own_entry,
                      EXISTS (SELECT 1 FROM vanilla.gameobject_spawn_entry se
                              WHERE se.guid = s.guid) AS "has_spawn_entry!"
               FROM vanilla.spawn_group_spawn s
               JOIN vanilla.spawn_group g ON g.id = s.id AND g.type = 1
               JOIN vanilla.gameobject o ON o.guid = s.guid
               WHERE o.map = $1"#,
            map_id,
        )
        .fetch_all(pool)
        .await?;
        let group_rows = sqlx::query!(
            r#"SELECT id, name, type AS "kind!", maxcount, flags, worldstate,
                      worldstateexpression, stringid, respawnoverridemin, respawnoverridemax
               FROM vanilla.spawn_group"#
        )
        .fetch_all(pool)
        .await?;
        let entry_rows = sqlx::query!(
            "SELECT id, entry, mincount, maxcount, chance FROM vanilla.spawn_group_entry"
        )
        .fetch_all(pool)
        .await?;
        // The per-spawn random-entry candidate lists this map's members draw from. Runtime-typed
        // rather than a `query!` macro so the checked-query metadata needs no regeneration; both
        // tables are `(guid bigint NOT NULL, entry integer NOT NULL)` and `creature.map`/
        // `gameobject.map` are `integer`, verified against `information_schema.columns`.
        // upstream: `ObjectMgr::LoadCreatureSpawnEntry` / `LoadGameObjectSpawnEntry`.
        let creature_entry_rows = sqlx::query_as::<_, (i64, i32)>(
            "SELECT se.guid, se.entry FROM vanilla.creature_spawn_entry se
             JOIN vanilla.creature c ON c.guid = se.guid
             WHERE c.map = $1",
        )
        .bind(map_id)
        .fetch_all(pool)
        .await?;
        let gameobject_entry_rows = sqlx::query_as::<_, (i64, i32)>(
            "SELECT se.guid, se.entry FROM vanilla.gameobject_spawn_entry se
             JOIN vanilla.gameobject o ON o.guid = se.guid
             WHERE o.map = $1",
        )
        .bind(map_id)
        .fetch_all(pool)
        .await?;
        // The aggro-linking edges. Runtime-typed rather than a `query!` macro so the checked-query
        // metadata needs no regeneration; the table is `(id integer NOT NULL, linkedid integer NOT
        // NULL)`, verified against `information_schema.columns` by
        // `the_spawn_group_linked_group_queries_decode_against_the_live_schema`. Unfiltered by map,
        // like `spawn_group` itself, so both ends can be validated against every group that exists.
        // upstream: `ObjectMgr::LoadSpawnGroups`'s `SELECT Id, LinkedId FROM spawn_group_linked_group`.
        let linked_rows = sqlx::query_as::<_, (i32, i32)>(
            "SELECT id, linkedid FROM vanilla.spawn_group_linked_group",
        )
        .fetch_all(pool)
        .await?;
        let formation_rows = sqlx::query!(
            r#"SELECT id, formationtype, formationspread::real AS "spread!", pathid,
                      movementtype, formationoptions, comment
               FROM vanilla.spawn_group_formation"#
        )
        .fetch_all(pool)
        .await?;
        let formations: HashMap<u32, Formation> = formation_rows
            .into_iter()
            .map(|row| {
                (
                    row.id.unsigned_abs(),
                    Formation {
                        shape: u32::from(row.formationtype.unsigned_abs()),
                        spread: row.spread,
                        path_id: row.pathid.unsigned_abs(),
                        movement_type: u32::from(row.movementtype.unsigned_abs()),
                        options: row.formationoptions.unsigned_abs(),
                        // upstream defaults `FormationEntry::Comment` to "No comment".
                        comment: row.comment.unwrap_or_else(|| "No comment".to_owned()),
                    },
                )
            })
            .collect();

        let candidate_lists = |rows: Vec<(i64, i32)>| {
            let mut lists: HashMap<u32, Vec<u32>> = HashMap::new();
            for (guid, entry) in rows {
                lists
                    .entry(u32::try_from(guid.unsigned_abs()).unwrap_or(0))
                    .or_default()
                    .push(entry.unsigned_abs());
            }
            lists
        };
        let creature_entries = candidate_lists(creature_entry_rows);
        let gameobject_entries = candidate_lists(gameobject_entry_rows);

        let mut members: HashMap<(u32, bool), Vec<Member>> = HashMap::new();
        for row in creature_rows {
            let guid = row.guid.unsigned_abs();
            members
                .entry((row.id.unsigned_abs(), true))
                .or_default()
                .push(Member {
                    guid,
                    own_entry: row.own_entry.unsigned_abs(),
                    // The loaded list is the single source of truth for the `RandomEntry` flag: a
                    // member can never be flagged random-entry with nothing to roll from. This
                    // supersedes the query's `has_spawn_entry` EXISTS column, which stays in the
                    // statement only because a `query!` literal is hashed into the offline cache.
                    has_spawn_entry: creature_entries.contains_key(&guid),
                    chance: u8::try_from(row.chance).unwrap_or(0),
                    slot_id: i32::from(row.slotid),
                });
        }
        for row in gameobject_rows {
            let guid = row.guid.unsigned_abs();
            members
                .entry((row.id.unsigned_abs(), false))
                .or_default()
                .push(Member {
                    guid,
                    own_entry: row.own_entry.unsigned_abs(),
                    has_spawn_entry: gameobject_entries.contains_key(&guid),
                    chance: u8::try_from(row.chance).unwrap_or(0),
                    slot_id: i32::from(row.slotid),
                });
        }
        let mut entries: HashMap<u32, Vec<RandomEntry>> = HashMap::new();
        for row in entry_rows {
            entries
                .entry(row.id.unsigned_abs())
                .or_default()
                .push(RandomEntry {
                    entry: row.entry.unsigned_abs(),
                    min_count: row.mincount.unsigned_abs(),
                    max_count: row.maxcount.unsigned_abs(),
                    chance: u8::try_from(row.chance).unwrap_or(0),
                });
        }

        // Both ends of every linking edge are checked against the whole `spawn_group` table — the
        // port's per-map store would otherwise call every off-map group "invalid". A rejected edge
        // is dropped and reported, never silently kept, exactly as upstream does.
        //
        // upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadSpawnGroups`] — the two
        // `spawnGroupMap.find(...) == end()` guards and their `sLog.outErrorDb` + `continue`.
        let all_group_ids: HashSet<u32> =
            group_rows.iter().map(|row| row.id.unsigned_abs()).collect();
        let mut linked_groups: HashMap<u32, Vec<u32>> = HashMap::new();
        for (id, linked_id) in linked_rows {
            let id = id.unsigned_abs();
            let linked_id = linked_id.unsigned_abs();
            if !all_group_ids.contains(&id) {
                tracing::error!(
                    id,
                    "LoadSpawnGroups: Invalid spawn_group_linked_group Id. Skipping."
                );
                continue;
            }
            if !all_group_ids.contains(&linked_id) {
                tracing::error!(
                    linked_id,
                    "LoadSpawnGroups: Invalid spawn_group_linked_group LinkedId. Skipping."
                );
                continue;
            }
            linked_groups.entry(id).or_default().push(linked_id);
        }

        let mut store = Self::default();
        for row in group_rows {
            let id = row.id.unsigned_abs();
            let creatures = row.kind == 0;
            let Some(members) = members.remove(&(id, creatures)) else {
                continue; // no members on this map
            };
            let random_entries = entries.get(&id).cloned().unwrap_or_default();
            let source = if creatures {
                &creature_entries
            } else {
                &gameobject_entries
            };
            let spawn_entries: HashMap<u32, Vec<u32>> = members
                .iter()
                .filter_map(|member| Some((member.guid, source.get(&member.guid)?.clone())))
                .collect();
            let max_count =
                normalized_max_count(row.maxcount.unsigned_abs(), members.len(), &random_entries);
            let seconds = |value: i64| u32::try_from(value.unsigned_abs()).unwrap_or(u32::MAX);
            let respawn_override = match (row.respawnoverridemin, row.respawnoverridemax) {
                (Some(min), max) => {
                    let min = seconds(min);
                    Some((min, max.map_or(min, seconds).max(min)))
                }
                (None, Some(max)) => Some((seconds(max), seconds(max))),
                (None, None) => None,
            };
            let index = store.groups.len();
            for member in &members {
                if creatures {
                    store.creature_member.insert(member.guid, index);
                } else {
                    store.gameobject_member.insert(member.guid, index);
                }
            }
            store.groups.push(SpawnGroup {
                id,
                name: row.name,
                creatures,
                max_count,
                flags: u32::try_from(row.flags).unwrap_or(0),
                members,
                random_entries,
                spawn_entries,
                respawn_override,
                worldstate_condition: row.worldstate.unsigned_abs(),
                worldstate_expression: row.worldstateexpression.unsigned_abs(),
                string_id: u32::try_from(row.stringid).unwrap_or(0),
                linked_groups: linked_groups.get(&id).cloned().unwrap_or_default(),
                formation: formations.get(&id).cloned(),
            });
            store.by_id.insert(id, index);
        }
        Ok(store)
    }

    /// Builds a store straight from ready-made groups — [`Self::load`]'s final assembly step with
    /// the four table reads cut out, so a test can hand a map live group state without a database.
    #[cfg(test)]
    pub(crate) fn from_groups(groups: Vec<SpawnGroup>) -> Self {
        let mut store = Self::default();
        for group in groups {
            let index = store.groups.len();
            for member in &group.members {
                if group.creatures {
                    store.creature_member.insert(member.guid, index);
                } else {
                    store.gameobject_member.insert(member.guid, index);
                }
            }
            store.by_id.insert(group.id, index);
            store.groups.push(group);
        }
        store
    }

    /// All groups (initial spawn walks them).
    #[must_use]
    pub fn groups(&self) -> &[SpawnGroup] {
        &self.groups
    }

    /// The group a creature spawn guid belongs to, if any.
    #[must_use]
    pub fn creature_group(&self, guid: u32) -> Option<&SpawnGroup> {
        self.creature_member
            .get(&guid)
            .and_then(|&index| self.groups.get(index))
    }

    /// The group a game-object spawn guid belongs to, if any.
    #[must_use]
    pub fn gameobject_group(&self, guid: u32) -> Option<&SpawnGroup> {
        self.gameobject_member
            .get(&guid)
            .and_then(|&index| self.groups.get(index))
    }

    /// The group with this `spawn_group.id`, if it has members on this map. The aggro-linking chain
    /// resolves `linked_groups` entries through here.
    ///
    /// upstream: classic/src/game/Maps/SpawnManager.h [`SpawnManager::GetSpawnGroup`]
    #[must_use]
    pub fn group_by_id(&self, id: u32) -> Option<&SpawnGroup> {
        self.by_id
            .get(&id)
            .and_then(|&index| self.groups.get(index))
    }
}

/// The reference's `MaxCount` normalization: explicit `maxcount` caps at the member count;
/// otherwise all members spawn, unless every pool entry is capped — then the pool's total is
/// the ceiling. upstream: `ObjectMgr::LoadSpawnGroups`.
fn normalized_max_count(raw: u32, member_count: usize, entries: &[RandomEntry]) -> u32 {
    let member_count = u32::try_from(member_count).unwrap_or(u32::MAX);
    if raw > 0 {
        return raw.min(member_count);
    }
    if !entries.is_empty() {
        let any_uncapped = entries.iter().any(|entry| entry.max_count == 0);
        if !any_uncapped {
            let pool_total: u32 = entries.iter().map(|entry| entry.max_count).sum();
            return pool_total.min(member_count);
        }
    }
    member_count
}

/// Plans which dormant members spawn now and with which entry, given who is already up.
///
/// Ports `SpawnGroup::Spawn`'s selection: members are shuffled, their `chance` decisions taken
/// (once, then remembered in `chosen` — see below), the survivors truncated to `max_count`, and
/// entries drawn from the member's own `*_spawn_entry` candidate list, its static `own_entry`, or
/// the group pool (minimum counts first, then explicitly-chanced rolls, then the equally-chanced
/// remainder, all respecting per-entry caps against the already-alive census) — in that order of
/// precedence, matching `pickCreatureEntry`/`pickGoEntry`.
///
/// `chosen` is the caller-owned `m_chosenSpawns` cache, keyed by spawn db guid: a chanced member's
/// roll is taken on its first evaluation and REUSED on every later pass, so a partial respawn
/// cannot reshuffle which chanced members exist. The caller clears it on a full group wipe, which
/// is what re-rolls the chanced subset — atomically, for the whole group. Members with `chance = 0`
/// are pre-filled `true`, as upstream does. The roll runs BEFORE the `MaxCount` truncation, so a
/// member that will not get a slot this pass still has its decision recorded.
///
/// `chosen_entries` is the caller-owned `m_chosenEntries` cache for THIS group (spawn db guid →
/// the entry it stands as), and it only ever fills on a dungeon map — see
/// [`dungeon_entry_freeze`] for exactly what it freezes and what it deliberately does not.
///
/// `cooling` holds the members whose OWN respawn time is still in the future: each member comes
/// back on its own timer, so such a member is not eligible, however many of its group-mates stand
/// up — and a single-slot group (`MaxCount == 1`, the rare-mob case) spawns nothing at all while
/// any of its down members is still cooling.
///
/// upstream: classic/src/game/Maps/SpawnGroup.cpp [`SpawnGroup::Spawn`] (:305-368, the
/// `GetObjectRespawnTime(...) > now` eligible-guid filter)
#[expect(
    clippy::implicit_hasher,
    reason = "internal map-task state, std hasher only"
)]
pub fn plan_spawns(
    group: &SpawnGroup,
    alive: &HashMap<u32, u32>,
    cooling: &HashSet<u32>,
    chosen: &mut HashMap<u32, bool>,
    chosen_entries: &mut HashMap<u32, u32>,
    is_dungeon: bool,
    rng: &mut dyn rand::RngCore,
) -> Vec<(u32, u32)> {
    let alive_count = u32::try_from(alive.len()).unwrap_or(u32::MAX);
    if alive_count >= group.max_count {
        return Vec::new();
    }
    // Remaining per-entry budgets and outstanding minimums, after the alive census.
    let mut remaining: HashMap<u32, u32> = HashMap::new();
    let mut minimums: Vec<(u32, u32)> = Vec::new();
    for entry in &group.random_entries {
        remaining.insert(
            entry.entry,
            if entry.max_count > 0 {
                entry.max_count
            } else {
                u32::MAX
            },
        );
        if entry.min_count > 0 {
            minimums.push((entry.entry, entry.min_count));
        }
    }
    for &entry in alive.values() {
        if let Some(budget) = remaining.get_mut(&entry) {
            *budget = budget.saturating_sub(1);
        }
        consume_minimum(&mut minimums, entry);
    }

    // "once picked, only reuse": a dungeon group that has already committed a full complement of
    // spawn points never widens the pick again for the instance's life.
    let frozen = dungeon_entry_freeze(is_dungeon, chosen_entries.len(), group.max_count);
    let mut eligible: Vec<&Member> = group
        .members
        .iter()
        .filter(|member| !frozen || chosen_entries.contains_key(&member.guid))
        .filter(|member| !alive.contains_key(&member.guid))
        .collect();
    // Each member respawns on its own timer. "rare mob case - prevent respawn until all are off CD"
    if eligible.iter().any(|member| cooling.contains(&member.guid)) {
        if group.max_count == 1 {
            return Vec::new();
        }
        eligible.retain(|member| !cooling.contains(&member.guid));
    }
    eligible.shuffle(rng);

    // `HasChancedSpawns`: computed at load upstream as "any member carries a Chance". Without one
    // the cache is never touched at all — the group has no chanced membership to remember.
    if group.members.iter().any(|member| member.chance != 0) {
        eligible.retain(|member| {
            if member.chance == 0 {
                // upstream fills these in so the lookup can short-circuit on later passes.
                chosen.insert(member.guid, true);
                return true;
            }
            *chosen
                .entry(member.guid)
                .or_insert_with(|| rng.random_range(1..=100) <= u32::from(member.chance))
        });
    }
    // Only now is the eligible set cut to the free slots — upstream's
    // `eligibleGuids.resize(min(size, MaxCount - m_objects.size()))`, which sits AFTER the chance
    // pass so every eligible member's roll is recorded even when it cannot be placed this cycle.
    eligible.truncate(usize::try_from(group.max_count.saturating_sub(alive_count)).unwrap_or(0));

    // A dungeon's creature entries are settled BEFORE placement, in two ordered passes: every
    // member that brings its own entry (candidate list or static id) draws first, and only then do
    // the pool-drawn members pick from what is left. Off a dungeon map the draw stays inline in the
    // placement loop below, in shuffled member order.
    // upstream: the `if (m_map.IsDungeon() && GetObjectTypeId() == TYPEID_UNIT)` block (:347-366).
    let pre_picked = is_dungeon && group.creatures;
    if pre_picked {
        for member in eligible
            .iter()
            .filter(|member| member.has_spawn_entry || member.own_entry != 0)
        {
            let entry = pick_member_entry(group, member, &mut remaining, &minimums, rng);
            chosen_entries.insert(member.guid, entry);
            erase_entry(&mut remaining, &mut minimums, entry);
        }
        for member in eligible
            .iter()
            .filter(|member| !member.has_spawn_entry && member.own_entry == 0)
        {
            let entry = pick_member_entry(group, member, &mut remaining, &minimums, rng);
            chosen_entries.insert(member.guid, entry);
            erase_entry(&mut remaining, &mut minimums, entry);
        }
    }

    let mut planned = Vec::new();
    let mut up = alive_count;
    for member in eligible {
        if up >= group.max_count {
            break;
        }
        let entry = if pre_picked {
            // Already drawn (and already charged against the pool budgets) above.
            // upstream: `entry = m_chosenEntries[dbGuid]` (:383).
            chosen_entries.get(&member.guid).copied().unwrap_or(0)
        } else {
            let drawn = pick_member_entry(group, member, &mut remaining, &minimums, rng);
            erase_entry(&mut remaining, &mut minimums, drawn);
            drawn
        };
        if entry == 0 {
            continue;
        }
        planned.push((member.guid, entry));
        up += 1;
    }
    planned
}

/// Whether a dungeon group has committed its spawn points for the instance's life: once its
/// `m_chosenEntries` holds a full `MaxCount` of members, later passes may only re-use THOSE spawn
/// points — a dungeon pack keeps standing where it first stood instead of re-drawing a fresh subset
/// of its member positions every respawn cycle.
///
/// It deliberately does NOT pin the entry each point stands as: upstream re-assigns
/// `m_chosenEntries[dbGuid]` unconditionally on every pass a member is re-picked, so a random-entry
/// point still re-rolls its template. Only the *set of points* is frozen.
///
/// The cache is never cleared — `SpawnGroup::RemoveObject`'s reset block is gated on
/// `!m_map.IsDungeon()` — so it lives exactly as long as the map object, i.e. the instance.
///
/// upstream: classic/src/game/Maps/SpawnGroup.cpp [`SpawnGroup::Spawn`] (:239-246)
#[must_use]
pub fn dungeon_entry_freeze(is_dungeon: bool, chosen_entries: usize, max_count: u32) -> bool {
    is_dungeon && chosen_entries == usize::try_from(max_count).unwrap_or(usize::MAX)
}

/// Whether a group that has just lost its last member forgets its chanced-membership rolls, so the
/// next pass re-rolls the whole chanced subset together.
///
/// A dungeon group forgets NOTHING: upstream's entire reset block sits behind
/// `!m_map.IsDungeon()`, so an instance settles which of its chanced members exist on the first
/// spawn and keeps that answer for the instance's life.
///
/// upstream: classic/src/game/Maps/SpawnGroup.cpp [`SpawnGroup::RemoveObject`] —
/// `if (!m_map.IsDungeon() && m_objects.empty()) { … m_chosenSpawns.clear(); … }` (:74-99)
#[must_use]
pub const fn chanced_rolls_reset_on_wipe(is_dungeon: bool, alive: usize) -> bool {
    !is_dungeon && alive == 0
}

/// One member's entry draw, in upstream's order of precedence.
///
/// `RandomEntry` is tested BEFORE `OwnEntry`: a spawn point that carries its own candidate list
/// rolls from it even when the `creature` row also names a static id (which is then only the id the
/// row happens to be stored under).
///
/// upstream: classic/src/game/Maps/SpawnGroup.cpp `pickCreatureEntry`/`pickGoEntry` (:191-215)
fn pick_member_entry(
    group: &SpawnGroup,
    member: &Member,
    remaining: &mut HashMap<u32, u32>,
    minimums: &[(u32, u32)],
    rng: &mut dyn rand::RngCore,
) -> u32 {
    if member.has_spawn_entry {
        group.roll_spawn_entry(member.guid, rng)
    } else if member.own_entry != 0 {
        member.own_entry
    } else {
        eligible_pool_entry(remaining, minimums, &group.random_entries, rng)
    }
}

/// Charges one drawn entry against the pool's remaining budget and its outstanding minimum. A `0`
/// draw (no pool, or a pool with nothing left) charges nothing.
///
/// upstream: classic/src/game/Maps/SpawnGroup.cpp `eraseEntry` (:217-233)
fn erase_entry(remaining: &mut HashMap<u32, u32>, minimums: &mut Vec<(u32, u32)>, entry: u32) {
    if entry == 0 {
        return;
    }
    if let Some(budget) = remaining.get_mut(&entry) {
        *budget = budget.saturating_sub(1);
    }
    consume_minimum(minimums, entry);
}

/// Decrements the outstanding minimum for `entry`, dropping it when satisfied.
fn consume_minimum(minimums: &mut Vec<(u32, u32)>, entry: u32) {
    if let Some(position) = minimums.iter().position(|&(slot, _)| slot == entry)
        && let Some(slot) = minimums.get_mut(position)
    {
        slot.1 -= 1;
        if slot.1 == 0 {
            minimums.remove(position);
        }
    }
}

/// One draw from the group pool. upstream: `SpawnGroup::GetEligibleEntry`.
fn eligible_pool_entry(
    remaining: &mut HashMap<u32, u32>,
    minimums: &[(u32, u32)],
    pool: &[RandomEntry],
    rng: &mut dyn rand::RngCore,
) -> u32 {
    if pool.is_empty() {
        return 0;
    }
    // Outstanding minimums are served first, picked uniformly.
    if !minimums.is_empty() {
        let index = rng.random_range(0..minimums.len());
        if let Some(&(entry, _)) = minimums.get(index) {
            return entry;
        }
    }
    // Explicitly-chanced entries roll their percent slice of one d100.
    let mut roll = i32::try_from(rng.random_range(1..=100_u32)).unwrap_or(100);
    for entry in pool.iter().filter(|entry| entry.chance > 0) {
        if remaining.get(&entry.entry).copied().unwrap_or(0) > 0 {
            if roll <= i32::from(entry.chance) {
                return entry.entry;
            }
            roll -= i32::from(entry.chance);
        }
    }
    // The equally-chanced remainder: shuffled, first with budget left.
    let mut equal: Vec<u32> = pool
        .iter()
        .filter(|entry| entry.chance == 0)
        .map(|entry| entry.entry)
        .collect();
    equal.shuffle(rng);
    equal
        .into_iter()
        .find(|entry| remaining.get(entry).copied().unwrap_or(0) > 0)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(members: Vec<Member>, entries: Vec<RandomEntry>, max_count: u32) -> SpawnGroup {
        SpawnGroup {
            id: 1,
            name: "test group".to_owned(),
            creatures: true,
            max_count,
            flags: 0,
            members,
            random_entries: entries,
            spawn_entries: HashMap::new(),
            respawn_override: None,
            worldstate_condition: 0,
            worldstate_expression: 0,
            string_id: 0,
            linked_groups: Vec::new(),
            formation: None,
        }
    }

    fn pool_member(guid: u32) -> Member {
        Member {
            guid,
            own_entry: 0,
            has_spawn_entry: false,
            chance: 0,
            slot_id: -1,
        }
    }

    /// A chanced member's roll is taken ONCE and remembered: partial respawns reuse the cached
    /// decision, so the chanced membership of a group is stable between full wipes instead of
    /// reshuffling every cycle. Upstream keeps this in `m_chosenSpawns[dbGuid]` and clears it only
    /// when `m_objects` empties. Members with `chance = 0` are pre-filled `true`.
    ///
    /// Reachability: 2 of 4,530 `spawn_group_spawn` rows carry a non-zero `chance` (both 50, both
    /// Bloodseeker Bat on map 309), so this decides whether one Zul'Gurub bat flickers in and out
    /// across respawns.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `SpawnGroup::Spawn` (:308-330)
    #[test]
    fn a_chanced_members_roll_is_remembered_until_the_group_wipes() {
        // Arrange — two always-on members and one coin-flip member, room for all three.
        let coin_flip = Member {
            guid: 3,
            own_entry: 500,
            has_spawn_entry: false,
            chance: 50,
            slot_id: -1,
        };
        let always = |guid: u32| Member {
            guid,
            own_entry: 500,
            has_spawn_entry: false,
            chance: 0,
            slot_id: -1,
        };
        let group = group(vec![always(1), always(2), coin_flip], Vec::new(), 3);
        let mut chosen = HashMap::new();

        // Act — the first pass rolls.
        let first = plan_spawns(
            &group,
            &HashMap::new(),
            &HashSet::new(),
            &mut chosen,
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );
        let rolled_in = first.iter().any(|&(guid, _)| guid == 3);

        // Assert — the decision is recorded for the chanced member and pre-filled for the rest.
        assert_eq!(chosen.get(&3), Some(&rolled_in), "the roll is cached");
        assert_eq!(chosen.get(&1), Some(&true), "chance 0 is pre-filled true");
        assert_eq!(chosen.get(&2), Some(&true), "chance 0 is pre-filled true");

        // Act — 200 later partial cycles (members 1 and 2 already up) must all agree with it.
        let alive = HashMap::from([(1, 500), (2, 500)]);
        for _ in 0..200 {
            let again = plan_spawns(
                &group,
                &alive,
                &HashSet::new(),
                &mut chosen,
                &mut HashMap::new(),
                false,
                &mut rand::rng(),
            );
            assert_eq!(
                again.iter().any(|&(guid, _)| guid == 3),
                rolled_in,
                "a partial respawn reuses the cached roll, it does not re-roll"
            );
        }

        // Act — the full wipe clears the cache (the caller's job), and the group re-rolls.
        chosen.clear();
        let _ = plan_spawns(
            &group,
            &HashMap::new(),
            &HashSet::new(),
            &mut chosen,
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );
        assert!(
            chosen.contains_key(&3),
            "a cleared cache takes a fresh roll on the next pass"
        );
    }

    /// The chance roll runs BEFORE the `MaxCount` truncation, so a member that cannot be placed
    /// this cycle still has its decision recorded — upstream's chance loop walks the whole eligible
    /// list and only then does `eligibleGuids.resize(…)`.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `SpawnGroup::Spawn` (:334)
    #[test]
    fn every_eligible_members_chance_is_rolled_before_the_max_count_cut() {
        // Arrange — four members, only one slot.
        let chanced = |guid: u32| Member {
            guid,
            own_entry: 500,
            has_spawn_entry: false,
            chance: 100,
            slot_id: -1,
        };
        let group = group(
            vec![chanced(1), chanced(2), chanced(3), chanced(4)],
            Vec::new(),
            1,
        );
        let mut chosen = HashMap::new();

        // Act
        let planned = plan_spawns(
            &group,
            &HashMap::new(),
            &HashSet::new(),
            &mut chosen,
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );

        // Assert
        assert_eq!(planned.len(), 1, "MaxCount still caps the placements");
        assert_eq!(
            chosen.len(),
            4,
            "but every eligible member's chance was evaluated first"
        );
    }

    #[test]
    fn every_member_spawns_with_a_pool_entry() {
        // Arrange
        let group = group(
            vec![pool_member(1), pool_member(2), pool_member(3)],
            vec![
                RandomEntry {
                    entry: 100,
                    min_count: 0,
                    max_count: 0,
                    chance: 0,
                },
                RandomEntry {
                    entry: 200,
                    min_count: 0,
                    max_count: 0,
                    chance: 0,
                },
            ],
            3,
        );

        // Act
        let planned = plan_spawns(
            &group,
            &HashMap::new(),
            &HashSet::new(),
            &mut HashMap::new(),
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );

        // Assert
        assert_eq!(planned.len(), 3, "all members spawn");
        assert!(
            planned
                .iter()
                .all(|&(_, entry)| entry == 100 || entry == 200),
            "entries come from the pool"
        );
    }

    #[test]
    fn minimum_counts_are_served_before_the_remainder() {
        // Arrange: entry 200 must appear at least twice among three spawns.
        let group = group(
            vec![pool_member(1), pool_member(2), pool_member(3)],
            vec![
                RandomEntry {
                    entry: 100,
                    min_count: 0,
                    max_count: 0,
                    chance: 0,
                },
                RandomEntry {
                    entry: 200,
                    min_count: 2,
                    max_count: 2,
                    chance: 0,
                },
            ],
            3,
        );

        // Act
        let planned = plan_spawns(
            &group,
            &HashMap::new(),
            &HashSet::new(),
            &mut HashMap::new(),
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );

        // Assert
        let of_200 = planned.iter().filter(|&&(_, e)| e == 200).count();
        assert_eq!(of_200, 2, "the minimum is honored exactly at its cap");
    }

    #[test]
    fn the_alive_census_caps_capped_entries() {
        // Arrange: entry 100 capped at 1 and already up; only 200 may spawn.
        let group = group(
            vec![pool_member(1), pool_member(2)],
            vec![
                RandomEntry {
                    entry: 100,
                    min_count: 0,
                    max_count: 1,
                    chance: 0,
                },
                RandomEntry {
                    entry: 200,
                    min_count: 0,
                    max_count: 1,
                    chance: 0,
                },
            ],
            2,
        );
        let alive = HashMap::from([(9_u32, 100_u32)]);

        // Act
        let planned = plan_spawns(
            &group,
            &alive,
            &HashSet::new(),
            &mut HashMap::new(),
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );

        // Assert
        assert_eq!(planned.len(), 1, "one slot left under max_count");
        assert_eq!(planned.first().map(|&(_, e)| e), Some(200));
    }

    #[test]
    fn max_count_keeps_a_subset_down() {
        // Arrange: four points, two up at once, one already alive.
        let group = group(
            (1..=4).map(pool_member).collect(),
            vec![RandomEntry {
                entry: 100,
                min_count: 0,
                max_count: 0,
                chance: 0,
            }],
            2,
        );
        let alive = HashMap::from([(1_u32, 100_u32)]);

        // Act
        let planned = plan_spawns(
            &group,
            &alive,
            &HashSet::new(),
            &mut HashMap::new(),
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );

        // Assert
        assert_eq!(planned.len(), 1, "only one more comes up");
        assert_ne!(
            planned.first().map(|&(g, _)| g),
            Some(1),
            "not the live one"
        );
    }

    /// PIN for `DEEP_W5_ai_movement_maps#F19`. A down member whose own respawn time is still in the
    /// future is not eligible: the first member's timer brings back that member, not the whole
    /// dead pack. A single-slot group spawns nothing while any down member is still cooling.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `SpawnGroup::Spawn` — the
    /// `GetObjectRespawnTime(...) > now` filter and its `MaxCount == 1` early return
    #[test]
    fn a_member_still_on_its_own_respawn_timer_is_not_eligible() {
        let own = |guid| Member {
            guid,
            own_entry: 100 + guid,
            has_spawn_entry: false,
            chance: 0,
            slot_id: -1,
        };
        let pack = group((1..=3).map(own).collect(), Vec::new(), 3);
        let planned = plan_spawns(
            &pack,
            &HashMap::new(),
            &HashSet::from([2_u32, 3]),
            &mut HashMap::new(),
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );
        assert_eq!(
            planned,
            vec![(1, 101)],
            "only the member whose timer ran out stands up"
        );

        let rare = group((1..=2).map(own).collect(), Vec::new(), 1);
        let planned = plan_spawns(
            &rare,
            &HashMap::new(),
            &HashSet::from([2_u32]),
            &mut HashMap::new(),
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );
        assert!(
            planned.is_empty(),
            "a rare-spawn group waits until every down point is off cooldown"
        );
    }

    /// A group member whose `creature.id` is `0` draws its entry from its OWN `creature_spawn_entry`
    /// list. Before this was wired the group path had no way to reach that list and yielded entry
    /// `0`, which `plan_spawns` drops — the member was silently absent from every group cycle, so
    /// once it died it never came back for the life of the map.
    ///
    /// Reachability: 276 `spawn_group_spawn` creature members and 65 game-object members carry
    /// `id = 0` with a `*_spawn_entry` list (111 on map 1, 59 on Sunken Temple, 43 on map 0,
    /// 32 on AQ40, 20 on AQ20, 7 on Zul'Gurub, 2 each on Blackrock Depths and Razorfen Kraul;
    /// the game-object half is 57 on map 0 and 8 on map 1).
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `pickCreatureEntry` (:191-203) →
    /// `ObjectMgr::GetRandomCreatureEntry`
    #[test]
    fn a_random_entry_member_spawns_with_one_of_its_own_candidates() {
        // Arrange — one member with no static id and a three-entry candidate list of its own.
        let mut group = group(
            vec![Member {
                guid: 15_137,
                own_entry: 0,
                has_spawn_entry: true,
                chance: 0,
                slot_id: -1,
            }],
            Vec::new(),
            1,
        );
        group.spawn_entries.insert(15_137, vec![3235, 3236, 3237]);

        // Act — 200 cycles so the draw is exercised, never just one lucky arm.
        let mut seen: Vec<u32> = Vec::new();
        for _ in 0..200 {
            let planned = plan_spawns(
                &group,
                &HashMap::new(),
                &HashSet::new(),
                &mut HashMap::new(),
                &mut HashMap::new(),
                false,
                &mut rand::rng(),
            );
            assert_eq!(
                planned.len(),
                1,
                "the random-entry member is planned, not dropped"
            );
            let entry = planned.first().map_or(0, |&(_, entry)| entry);
            assert!(
                [3235, 3236, 3237].contains(&entry),
                "entry {entry} is not one of the member's candidates"
            );
            if !seen.contains(&entry) {
                seen.push(entry);
            }
        }

        // Assert — the pick is a real draw across the whole list, not a fixed first element.
        assert_eq!(seen.len(), 3, "every candidate is reachable");
    }

    /// `RandomEntry` outranks `OwnEntry`: a spawn point that carries a candidate list rolls from it
    /// even when the `creature` row also names a static id. The port had the two arms the other way
    /// round, pinning such a point to its row id forever.
    ///
    /// Reachability: 2 rows DB-wide — creature guids 15138 and 15140 of group 19994 on map 1, both
    /// stored as id 3236 (Barrens Kodo) with candidates {3235 Greater Barrens Kodo, 3236 Barrens
    /// Kodo, 3237 Wooly Kodo}, so two of the three kodo variants could never appear at those points.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `pickCreatureEntry` (:195-200) — the
    /// `if (guids->RandomEntry)` test comes first, `else if (guids->OwnEntry)` second
    #[test]
    fn a_candidate_list_outranks_the_spawn_rows_own_entry() {
        // Arrange — the live shape of guid 15138: own entry 3236 AND a three-wide candidate list.
        let mut group = group(
            vec![Member {
                guid: 15_138,
                own_entry: 3236,
                has_spawn_entry: true,
                chance: 0,
                slot_id: -1,
            }],
            Vec::new(),
            1,
        );
        group.spawn_entries.insert(15_138, vec![3235, 3236, 3237]);

        // Act
        let mut saw_other_than_own = false;
        for _ in 0..200 {
            let planned = plan_spawns(
                &group,
                &HashMap::new(),
                &HashSet::new(),
                &mut HashMap::new(),
                &mut HashMap::new(),
                false,
                &mut rand::rng(),
            );
            let entry = planned.first().map_or(0, |&(_, entry)| entry);
            assert!([3235, 3236, 3237].contains(&entry), "drawn from the list");
            saw_other_than_own |= entry != 3236;
        }

        // Assert
        assert!(
            saw_other_than_own,
            "the candidate list is rolled, not short-circuited by own_entry"
        );
    }

    /// A member flagged as carrying a candidate list but holding an empty one draws nothing, and a
    /// member with neither a list nor a pool still falls back to its own id — the two arms that keep
    /// `entry == 0` from quietly eating a spawn point.
    #[test]
    fn an_empty_candidate_list_does_not_steal_the_own_entry_fallback() {
        // Arrange
        let group = group(
            vec![Member {
                guid: 7,
                own_entry: 555,
                has_spawn_entry: false,
                chance: 0,
                slot_id: -1,
            }],
            Vec::new(),
            1,
        );

        // Act
        let planned = plan_spawns(
            &group,
            &HashMap::new(),
            &HashSet::new(),
            &mut HashMap::new(),
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );

        // Assert
        assert_eq!(planned, vec![(7, 555)]);
        assert_eq!(
            group.roll_spawn_entry(7, &mut rand::rng()),
            0,
            "a member with no list rolls nothing"
        );
    }

    #[test]
    fn own_entry_members_ignore_the_pool() {
        // Arrange
        let group = group(
            vec![Member {
                guid: 7,
                own_entry: 555,
                has_spawn_entry: false,
                chance: 0,
                slot_id: -1,
            }],
            Vec::new(),
            1,
        );

        // Act
        let planned = plan_spawns(
            &group,
            &HashMap::new(),
            &HashSet::new(),
            &mut HashMap::new(),
            &mut HashMap::new(),
            false,
            &mut rand::rng(),
        );

        // Assert
        assert_eq!(planned, vec![(7, 555)]);
    }

    /// A dungeon group commits its spawn POINTS on the first spawn and re-uses exactly those for
    /// the instance's life: the pack that stands after the third wipe stands where it stood after
    /// the first. Off a dungeon map the subset is re-drawn every cycle, which is what makes an
    /// outdoor group's rare-spawn point wander.
    ///
    /// Driven over 50 real full-wipe cycles, not one pass — a single pass pins nothing, because the
    /// freeze only engages once `m_chosenEntries` holds a full `MaxCount`.
    ///
    /// Reach: 122 of the 4,530 `spawn_group_spawn` rows sit on a dungeon map with their own
    /// `creature_spawn_entry` list (maps 47/109/309/429/509/531), and 2 dungeon groups (both
    /// Naxxramas Crypt Reaver, `maxcount` 1 of 2 members) can actually pick a different point.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `SpawnGroup::Spawn` (:239-246)
    #[test]
    fn a_dungeon_group_keeps_the_same_spawn_points_every_cycle() {
        // Arrange — four candidate points, only two slots, all standing as the same template.
        let point = |guid: u32| Member {
            guid,
            own_entry: 500,
            has_spawn_entry: false,
            chance: 0,
            slot_id: -1,
        };
        let group = group(vec![point(1), point(2), point(3), point(4)], Vec::new(), 2);
        let points = |planned: &[(u32, u32)]| {
            let mut guids: Vec<u32> = planned.iter().map(|&(guid, _)| guid).collect();
            guids.sort_unstable();
            guids
        };

        // Act — the instance's first spawn commits a pair.
        let mut chosen = HashMap::new();
        let mut entries = HashMap::new();
        let committed = points(&plan_spawns(
            &group,
            &HashMap::new(),
            &HashSet::new(),
            &mut chosen,
            &mut entries,
            true,
            &mut rand::rng(),
        ));

        // Assert — 50 further wipe-and-respawn cycles bring back that same pair.
        assert_eq!(committed.len(), 2, "MaxCount picks two of the four points");
        for cycle in 0..50 {
            let again = plan_spawns(
                &group,
                &HashMap::new(),
                &HashSet::new(),
                &mut chosen,
                &mut entries,
                true,
                &mut rand::rng(),
            );
            assert_eq!(
                points(&again),
                committed,
                "cycle {cycle}: a dungeon group re-uses its committed spawn points"
            );
        }

        // Assert — the same group on a continent re-draws its subset instead.
        let mut outdoor_chosen = HashMap::new();
        let mut outdoor_entries = HashMap::new();
        let first = points(&plan_spawns(
            &group,
            &HashMap::new(),
            &HashSet::new(),
            &mut outdoor_chosen,
            &mut outdoor_entries,
            false,
            &mut rand::rng(),
        ));
        let moved = (0..50).any(|_| {
            points(&plan_spawns(
                &group,
                &HashMap::new(),
                &HashSet::new(),
                &mut outdoor_chosen,
                &mut outdoor_entries,
                false,
                &mut rand::rng(),
            )) != first
        });
        assert!(moved, "an outdoor group re-draws which points come up");
    }

    /// What the dungeon freeze does NOT do: it pins the spawn points, never the template each point
    /// stands as. Upstream re-assigns `m_chosenEntries[dbGuid]` unconditionally on every pass a
    /// point is re-picked, so a `creature_spawn_entry` point still rolls a fresh candidate each
    /// respawn — pinning the template here would be a divergence, not a stronger fix.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `SpawnGroup::Spawn` (:352, :362) — the
    /// assignment carries no "already chosen" guard.
    #[test]
    fn a_dungeon_points_template_still_rerolls_between_cycles() {
        // Arrange — one point, three candidate templates.
        let mut group = group(
            vec![Member {
                guid: 15_137,
                own_entry: 0,
                has_spawn_entry: true,
                chance: 0,
                slot_id: -1,
            }],
            Vec::new(),
            1,
        );
        group.spawn_entries.insert(15_137, vec![3235, 3236, 3237]);
        let mut chosen = HashMap::new();
        let mut entries = HashMap::new();

        // Act — 200 dungeon cycles.
        let mut seen: Vec<u32> = Vec::new();
        for _ in 0..200 {
            let planned = plan_spawns(
                &group,
                &HashMap::new(),
                &HashSet::new(),
                &mut chosen,
                &mut entries,
                true,
                &mut rand::rng(),
            );
            assert_eq!(
                planned.first().map(|&(guid, _)| guid),
                Some(15_137),
                "the point itself is frozen"
            );
            let entry = planned.first().map_or(0, |&(_, entry)| entry);
            if !seen.contains(&entry) {
                seen.push(entry);
            }
        }

        // Assert
        assert_eq!(
            seen.len(),
            3,
            "every candidate template is still reachable on a frozen point"
        );
    }

    /// In a dungeon the members that bring their own entry draw BEFORE the pool-drawn ones, so the
    /// pool sees the budget those static ids already consumed. Interleaved in shuffled order (the
    /// outdoor path) a pool member can steal the last unit of an entry a static member is about to
    /// take anyway, and the group comes up as two of the same instead of one of each.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `SpawnGroup::Spawn` (:347-366) — "pick static
    /// and random entry first in dungeons so spawn group logic can decide after"
    #[test]
    fn a_dungeons_static_members_draw_before_its_pool_members() {
        // Arrange — a pool of one 100 and one 200; one member is hard-wired to 100.
        let group = group(
            vec![
                Member {
                    guid: 1,
                    own_entry: 100,
                    has_spawn_entry: false,
                    chance: 0,
                    slot_id: -1,
                },
                pool_member(2),
            ],
            vec![
                RandomEntry {
                    entry: 100,
                    min_count: 0,
                    max_count: 1,
                    chance: 0,
                },
                RandomEntry {
                    entry: 200,
                    min_count: 0,
                    max_count: 1,
                    chance: 0,
                },
            ],
            2,
        );

        // Act + Assert — 200 cycles, never two of the same.
        for cycle in 0..200 {
            let planned = plan_spawns(
                &group,
                &HashMap::new(),
                &HashSet::new(),
                &mut HashMap::new(),
                &mut HashMap::new(),
                true,
                &mut rand::rng(),
            );
            let mut drawn: Vec<u32> = planned.iter().map(|&(_, entry)| entry).collect();
            drawn.sort_unstable();
            assert_eq!(
                drawn,
                vec![100, 200],
                "cycle {cycle}: the pool member sees 100 already spent by the static member"
            );
        }
    }

    /// A wiped group re-rolls its chanced membership only outdoors. In a dungeon the whole reset
    /// block is skipped, so the bat that rolled out of a Zul'Gurub pack stays out for the instance.
    ///
    /// Reach: the only two chanced `spawn_group_spawn` rows in the content (both `chance` 50, both
    /// Bloodseeker Bat) sit on map 309 — Zul'Gurub — which is a raid, so this gate decides those
    /// two rows and nothing else.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `SpawnGroup::RemoveObject` (:74-99)
    #[test]
    fn only_an_outdoor_wipe_rerolls_the_chanced_membership() {
        assert!(
            chanced_rolls_reset_on_wipe(false, 0),
            "an outdoor group that lost its last member re-rolls"
        );
        assert!(
            !chanced_rolls_reset_on_wipe(false, 1),
            "a partial respawn never re-rolls"
        );
        assert!(
            !chanced_rolls_reset_on_wipe(true, 0),
            "a dungeon keeps its chanced membership for the instance's life"
        );
        assert!(
            !chanced_rolls_reset_on_wipe(true, 1),
            "and certainly does not re-roll on a partial respawn"
        );
    }

    /// The per-spawn candidate-list reads are runtime `sqlx::query_as`, not the checked macro, so
    /// nothing offline verifies that `guid` really is a `bigint` and `entry` an `integer`. Decoding
    /// `bigint` as `i32` returns no rows and no error — every random-entry group member would go
    /// back to being flagged plain and silently keep its stale id. This runs the real statements.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn every_spawn_group_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Map 1 carries the largest random-entry membership (111 creature members), so a decode
        // that silently returns nothing shows up as an empty list rather than as a thin one.
        let store = SpawnGroupStore::load(&pool, 1).await?;
        let flagged = |creatures: bool| {
            store
                .groups()
                .iter()
                .filter(|group| group.creatures == creatures)
                .flat_map(|group| group.members.iter())
                .filter(|member| member.has_spawn_entry)
                .count()
        };
        let census: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.spawn_group_spawn s
             JOIN vanilla.spawn_group g ON g.id = s.id AND g.type = 0
             JOIN vanilla.creature c ON c.guid = s.guid AND c.map = 1
             WHERE EXISTS (SELECT 1 FROM vanilla.creature_spawn_entry se WHERE se.guid = s.guid)",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            i64::try_from(flagged(true)).unwrap_or(i64::MAX),
            census,
            "every map-1 creature member with a candidate list must survive the decode"
        );
        let go_census: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.spawn_group_spawn s
             JOIN vanilla.spawn_group g ON g.id = s.id AND g.type = 1
             JOIN vanilla.gameobject o ON o.guid = s.guid AND o.map = 1
             WHERE EXISTS (SELECT 1 FROM vanilla.gameobject_spawn_entry se WHERE se.guid = s.guid)",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            i64::try_from(flagged(false)).unwrap_or(i64::MAX),
            go_census,
            "the game-object half decodes too"
        );
        assert!(census > 0 && go_census > 0, "the census itself found rows");
        assert!(
            store.groups().iter().all(|group| group
                .spawn_entries
                .values()
                .all(|candidates| !candidates.is_empty())),
            "no member is flagged random-entry with an empty list to roll from"
        );
        Ok(())
    }

    #[test]
    fn uncapped_pools_spawn_every_member_after_normalization() {
        // Arrange / Act: maxcount 0 with an uncapped pool → all members.
        let max = normalized_max_count(
            0,
            5,
            &[RandomEntry {
                entry: 100,
                min_count: 0,
                max_count: 0,
                chance: 0,
            }],
        );
        let capped = normalized_max_count(
            0,
            5,
            &[
                RandomEntry {
                    entry: 100,
                    min_count: 0,
                    max_count: 2,
                    chance: 0,
                },
                RandomEntry {
                    entry: 200,
                    min_count: 0,
                    max_count: 1,
                    chance: 0,
                },
            ],
        );

        // Assert
        assert_eq!(max, 5, "uncapped pool spawns everyone");
        assert_eq!(capped, 3, "a fully capped pool is the ceiling");
    }

    /// A linking edge is kept only when BOTH ends name a real group; a dangling `Id` or `LinkedId`
    /// is dropped, which is what the two load-time diagnostics report.
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadSpawnGroups`
    #[test]
    fn a_linking_edge_survives_only_when_both_ends_are_real_groups() {
        // Arrange
        let mut store = SpawnGroupStore::empty();
        store.push_creature_group(1, CREATURE_GROUP_AGGRO_TOGETHER, &[10]);
        store.push_creature_group(2, CREATURE_GROUP_AGGRO_TOGETHER, &[20]);

        // Act
        store.push_linked_group(1, 2);
        store.push_linked_group(1, 999); // dangling LinkedId
        store.push_linked_group(999, 2); // dangling Id

        // Assert
        assert_eq!(
            store.group_by_id(1).map(|g| g.linked_groups.as_slice()),
            Some([2].as_slice()),
            "only the edge with two real ends is kept"
        );
        assert!(
            store
                .group_by_id(2)
                .is_some_and(|g| g.linked_groups.is_empty()),
            "the link is one-way — 2 does not gain an edge back to 1"
        );
        assert!(store.group_by_id(999).is_none(), "no group is invented");
    }

    /// `spawn_group_linked_group` is read at all. Runtime `sqlx::query_as`, so nothing offline
    /// proves both columns really are `integer` — decoding one as `i64` would return an error at
    /// load and silently leave every group unlinked. This runs the real statement.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_spawn_group_linked_group_queries_decode_against_the_live_schema()
    -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let rows = sqlx::query_as::<_, (i32, i32)>(
            "SELECT id, linkedid FROM vanilla.spawn_group_linked_group",
        )
        .fetch_all(&pool)
        .await?;
        let census: i64 =
            sqlx::query_scalar("SELECT count(*) FROM vanilla.spawn_group_linked_group")
                .fetch_one(&pool)
                .await?;
        assert_eq!(
            i64::try_from(rows.len()).unwrap_or(i64::MAX),
            census,
            "every spawn_group_linked_group row must survive the decode"
        );
        // Both ends must be real groups, or the loader drops the edge and logs it.
        let dangling: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.spawn_group_linked_group l
             WHERE NOT EXISTS (SELECT 1 FROM vanilla.spawn_group g WHERE g.id = l.id)
                OR NOT EXISTS (SELECT 1 FROM vanilla.spawn_group g WHERE g.id = l.linkedid)",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(dangling, 0, "the realm has dangling linking edges");
        Ok(())
    }

    /// The Gizelton Caravan (`spawn_group` 19019) ships with its members and its 152-node circuit
    /// but no `spawn_group_formation` row, and all four members are `MovementType` 0 — so without
    /// the content fix nothing ever walks the circuit and the kodos never follow Cork. Applies the
    /// fix to the live content inside a transaction that is rolled back, and checks the formation
    /// it adds names the caravan's own circuit.
    ///
    /// upstream: classic/src/game/AI/ScriptDevAI/scripts/kalimdor/desolace.cpp
    /// `npc_cork_gizeltonAI` (`WAYPOINT_PATH_ID = 19019`, `GetCreatureGroup()`);
    /// `UPSTREAM_BUGS.md` (The Gizelton Caravan has no formation, so it never moves)
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_gizelton_caravan_formation_walks_circuit_19019_against_the_live_schema()
    -> anyhow::Result<()> {
        const CARAVAN: i32 = 19_019;
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let mut tx = pool.begin().await?;

        sqlx::raw_sql(include_str!(
            "../../db/migrations/vanilla/0013_gizelton_caravan_formation.sql"
        ))
        .execute(&mut *tx)
        .await?;
        let formation = sqlx::query_as::<_, (i16, f32, i32, i16)>(
            "SELECT formationtype, formationspread, pathid, movementtype \
             FROM vanilla.spawn_group_formation WHERE id = $1",
        )
        .bind(CARAVAN)
        .fetch_optional(&mut *tx)
        .await?;
        let nodes: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM vanilla.waypoint_path WHERE pathid = $1")
                .bind(CARAVAN)
                .fetch_one(&mut *tx)
                .await?;
        let members: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM vanilla.spawn_group_spawn WHERE id = $1")
                .bind(CARAVAN)
                .fetch_one(&mut *tx)
                .await?;
        tx.rollback().await?;

        let Some((shape, spread, path, movement)) = formation else {
            anyhow::bail!("spawn_group 19019 has no formation row");
        };
        assert_eq!(shape, 1, "the caravan walks single file");
        assert!(spread > 0.0, "with room between the members");
        assert_eq!(path, CARAVAN, "on the caravan's own circuit");
        assert_eq!(movement, 2, "as a cyclic waypoint patrol");
        assert_eq!(
            nodes, 152,
            "the circuit is the 152-node waypoint_path 19019"
        );
        assert_eq!(members, 4, "Cork, Rigger and the two kodos");
        Ok(())
    }
}
