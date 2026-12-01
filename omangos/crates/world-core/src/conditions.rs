//! The shared `conditions` table: data-driven predicates gating gossip options and texts,
//! vendor items, and trainer spells against the asking player's state.
//!
//! The remaining unported kinds (last-waypoint progress, the world/combat-state conditions
//! evaluated outside the player gossip path) evaluate to **false** — the same outcome the reference
//! produces for an unsatisfied condition — and log once per kind. An instance-script condition on an
//! unported instance also fails closed, matching the upstream base `CheckConditionCriteriaMeet`.
//!
//! upstream: classic/src/game/Globals/Conditions.h [`ConditionType`] /
//! Conditions.cpp [`ConditionEntry::Meets`]

use std::collections::{HashMap, HashSet};

use sqlx::PgPool;

use crate::entities::Player;
use crate::quests::{self, QuestStore};

/// One `conditions` row. upstream: Conditions.h [`ConditionEntry`]
#[derive(Debug, Clone, Copy)]
struct Condition {
    kind: i16,
    value1: i32,
    value2: i32,
    /// Third operand — `CONDITION_WORLDSTATE` (kind 42) reads it as the comparison RHS, and
    /// `CONDITION_OR` / `CONDITION_AND` as their optional third condition id (0 = unused).
    value3: i32,
    /// Fourth operand — only `CONDITION_OR` / `CONDITION_AND` read it, as their optional fourth
    /// condition id (0 = unused).
    value4: i32,
    /// `CONDITION_FLAG_REVERSE_RESULT` — negate the outcome.
    reversed: bool,
    /// `CONDITION_FLAG_SWAP_TARGETS` — evaluate with the condition's source and target exchanged,
    /// so a target-side kind (`CONDITION_GENDER`, `CONDITION_AURA`, …) reads the NPC instead of
    /// the player. The exchange nests: a combinator's children see the swapped pair and may swap
    /// it back. upstream: `ConditionEntry::Meets` `std::swap(source, target)`.
    swap_targets: bool,
}

/// upstream: classic/src/game/Globals/Conditions.h `CONDITION_FLAG_REVERSE_RESULT`.
const CONDITION_FLAG_REVERSE_RESULT: i16 = 0x1;
/// upstream: classic/src/game/Globals/Conditions.h `CONDITION_FLAG_SWAP_TARGETS`.
const CONDITION_FLAG_SWAP_TARGETS: i16 = 0x2;

impl Condition {
    /// `CONDITION_OR`: the optional third and fourth conditions (non-zero `value3` / `value4`)
    /// short-circuit to true, then `value1 || value2`.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Meets` `CONDITION_OR`
    fn or(&self, mut satisfied: impl FnMut(u32) -> bool) -> bool {
        if self.value3 != 0 && satisfied(self.value3.unsigned_abs()) {
            return true;
        }
        if self.value4 != 0 && satisfied(self.value4.unsigned_abs()) {
            return true;
        }
        satisfied(self.value1.unsigned_abs()) || satisfied(self.value2.unsigned_abs())
    }

    /// `CONDITION_AND`: every non-zero optional third / fourth condition must hold as well as
    /// `value1 && value2`.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Meets` `CONDITION_AND`
    fn and(&self, mut satisfied: impl FnMut(u32) -> bool) -> bool {
        let extra = [self.value3, self.value4]
            .into_iter()
            .filter(|&id| id != 0)
            .all(|id| satisfied(id.unsigned_abs()));
        extra && satisfied(self.value1.unsigned_abs()) && satisfied(self.value2.unsigned_abs())
    }
}

/// The player-side state a condition is judged against.
pub struct ConditionContext<'ctx> {
    /// The asking player.
    pub player: &'ctx Player,
    /// The aura EFFECTS currently on the player as `(spell id, effect index)` — one entry per
    /// applied effect, which is upstream's `SpellAuraHolder`'s `m_auras[]` array. `CONDITION_AURA`
    /// matches on both halves (`HasAura(value1, SpellEffectIndex(value2))`), so the index cannot be
    /// dropped.
    pub auras: &'ctx [(u32, u8)],
    /// Game events currently running on this map (`CONDITION_ACTIVE_GAME_EVENT`).
    pub active_events: &'ctx HashSet<u16>,
    /// Quest templates (`CONDITION_QUESTAVAILABLE`).
    pub quest_store: &'ctx QuestStore,
    /// The player's reputation rank toward a faction (`CONDITION_REPUTATION_RANK_MIN`/`_MAX`).
    pub reputation_rank: &'ctx dyn Fn(u32) -> u8,
    /// A faction's race/class DBC *base* standing, so [`quests::can_take`](crate::quests::can_take)
    /// (via `CONDITION_QUESTAVAILABLE`) compares the total standing (base + earned).
    pub faction_base_standing: &'ctx dyn Fn(u32) -> i32,
    /// The player's current PvP honor rank (`CONDITION_PVP_RANK`).
    pub pvp_rank: u8,
    /// The `AreaTable.dbc` flag bits of an area id, `None` when the id names no `AreaTable` row
    /// (`CONDITION_AREA_FLAG`, which reads them off its searcher's subarea).
    /// upstream: `GetAreaEntryByAreaID(area)->flags`.
    pub area_flags: &'ctx dyn Fn(u32) -> Option<u16>,
    /// Whether the player carries an Argent Dawn commission aura — any active aura whose spell is an
    /// ability/mount-castable with `SpellVisual == 3580` (`CONDITION_AD_COMMISSION_AURA`).
    pub has_ad_commission_aura: bool,
    /// Whether the player could still learn an ability `(spell_id, item_id)` —
    /// `CONDITION_LEARNABLE_ABILITY` (false if already known, already holding the teaching item, or
    /// the skill/class/race/rank gates fail).
    pub learnable_ability: &'ctx dyn Fn(u32, i32) -> bool,
    /// Whether a given `Holidays.dbc` id is currently running (`CONDITION_ACTIVE_HOLIDAY`).
    pub active_holiday: &'ctx dyn Fn(u16) -> bool,
    /// Whether either dungeon-encounter id `(value1, value2)` is completed in this instance —
    /// `CONDITION_COMPLETED_ENCOUNTER` (a `0` id contributes nothing).
    pub completed_encounter: &'ctx dyn Fn(i32, i32) -> bool,
    /// Whether this map's instance script accepts a script-defined `condition_id` —
    /// `CONDITION_INSTANCE_SCRIPT` (false on an unscripted or unported instance).
    pub instance_condition: &'ctx dyn Fn(u32) -> bool,
    /// This map's generic worldstate variable store (`CONDITION_WORLDSTATE`). upstream:
    /// `Map::GetVariableManager().GetVariable`.
    pub worldstate_value: &'ctx dyn Fn(i32) -> i32,
    /// The last waypoint point-id the condition's *source* creature reached
    /// (`CONDITION_LAST_WAYPOINT`), or 0 when there is no creature source or it is not walking a
    /// waypoint path. upstream: `((Creature*)source)->GetMotionMaster()->getLastReachedWaypoint()`.
    pub source_last_waypoint: u32,
    /// `CONDITION_CREATURE_IN_RANGE`: whether an **alive** creature of `entry` stands within
    /// `range` yards of the condition's TARGET — which on every player path is the player
    /// themselves, since upstream anchors the grid search on `*target`.
    /// upstream: `NearestCreatureEntryWithLiveStateInObjectRangeCheck(*target, value1, true,
    /// false, value2, true)` driven by `Cell::VisitGridObjects(target, searcher, value2)`.
    pub creature_in_range: &'ctx dyn Fn(u32, u32) -> bool,
    /// The player's current **subarea** (`AreaTable.dbc` leaf id, `0` when none is known yet) —
    /// the area half of `GetZoneAndAreaId` when the player is `CONDITION_AREAID`'s searcher.
    /// upstream: `Player::m_areaUpdateId`.
    pub player_area: u32,
    /// The condition's SOURCE — the NPC a gossip/vendor/dbscript condition is asked about — or
    /// `None` when the caller passes none (quest, spell-area, area-trigger checks). It is the
    /// `CONDITION_AREAID` searcher when present, and the TARGET of every target-side kind once
    /// `CONDITION_FLAG_SWAP_TARGETS` exchanges the pair.
    pub source: Option<ConditionSource<'ctx>>,
    /// `CONDITION_WORLD_SCRIPT`: whether the world-script condition `(value1, value2)` holds —
    /// the War Effort counters and days left, and the Scourge Invasion zones under attack.
    /// upstream: `WorldState::IsConditionFulfilled`.
    pub world_script: &'ctx dyn Fn(u32, u32) -> bool,
}

/// The kind of object a condition's [`ConditionSource`] is — what upstream's
/// `CheckParamRequirements` asks of it when the source becomes the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// A creature (`IsUnit() && IsCreature()`).
    Creature,
    /// A player — another one than the condition is asked for, or the asking player himself. A
    /// swapped player-only kind is evaluated on him through [`ConditionSource::as_target`].
    Player,
    /// A game object — a `WorldObject` but not a unit.
    GameObject,
}

/// The source side of a condition: the object a gossip, vendor or dbscript condition is evaluated
/// *about*, alongside the player it is evaluated *for*.
///
/// upstream: the `source` `WorldObject` argument of `ConditionEntry::Meets`.
pub struct ConditionSource<'ctx> {
    /// What kind of object the source is.
    pub kind: SourceKind,
    /// `Unit::getGender` (`CONDITION_GENDER` once swapped). Ignored for a game object.
    pub gender: u8,
    /// `Unit::GetLevel` (`CONDITION_LEVEL` once swapped).
    pub level: u8,
    /// `Unit::getRace` — `0` for a creature, whose race mask is then empty.
    pub race: u8,
    /// `Unit::getClass`.
    pub class: u8,
    /// The source's zone id (`GetZoneAndAreaId`'s zone half).
    pub zone: u32,
    /// The source's subarea id (`GetZoneAndAreaId`'s area half).
    pub area: u32,
    /// The aura effects on the source, as `(spell id, effect index)` — `CONDITION_AURA` once
    /// swapped.
    pub auras: &'ctx [(u32, u8)],
    /// `CONDITION_CREATURE_IN_RANGE` anchored on the SOURCE — the search once the swap makes it
    /// the target.
    pub creature_in_range: &'ctx dyn Fn(u32, u32) -> bool,
    /// A [`SourceKind::Player`] source's own condition context — that player as the TARGET, the
    /// asking player as its source — which a swapped player-only kind is evaluated in. `None` for
    /// a creature or game object, whose swapped player-only kinds fail `CheckParamRequirements`.
    pub as_target: Option<&'ctx ConditionContext<'ctx>>,
}

/// The map-side state a condition whose target is **not a player** is judged against — the inputs
/// [`ConditionStore::satisfied_without_player`] evaluates from.
///
/// Upstream has no such split: `ConditionEntry::Meets` takes `(target, map, source)` and
/// `CheckParamRequirements` refuses the kinds whose `ConditionTargets[]` entry the caller cannot
/// supply. This struct is that refusal spelled as a type — it carries exactly the reads the kinds
/// with a `CONDITION_REQ_NONE` / `CONDITION_REQ_TARGET_WORLDOBJECT` requirement need, and every
/// other kind fails closed.
///
/// upstream: classic/src/game/Globals/Conditions.cpp [`ConditionEntry::CheckParamRequirements`]
pub struct PlayerlessContext<'ctx> {
    /// This map's generic worldstate variable store (`CONDITION_WORLDSTATE`). upstream:
    /// `Map::GetVariableManager().GetVariable`.
    pub worldstate_value: &'ctx dyn Fn(i32) -> i32,
    /// Game events currently running on this map (`CONDITION_ACTIVE_GAME_EVENT`).
    pub active_events: &'ctx HashSet<u16>,
    /// `CONDITION_CREATURE_IN_RANGE` (`CONDITION_REQ_TARGET_WORLDOBJECT`): whether an **alive**
    /// creature of `entry` stands within `range` yards of the condition's target world object,
    /// the target itself excluded. A caller with no target object at all — the spawn-group
    /// worldstate gate, a player-less `TERMINATE_COND`, the `.debug lootstats` dry run — passes a
    /// closure that always answers `false`, which is upstream's `CheckParamRequirements` refusal.
    pub creature_in_range: &'ctx dyn Fn(u32, u32) -> bool,
    /// `CONDITION_CREATURE_IN_RANGE` anchored on the condition's SOURCE — the search a
    /// `CONDITION_FLAG_SWAP_TARGETS` row runs once the source becomes its target. A caller with no
    /// source object passes a closure that always answers `false` (the null target's refusal).
    pub source_creature_in_range: &'ctx dyn Fn(u32, u32) -> bool,
    /// `CONDITION_WORLD_SCRIPT` (`CONDITION_REQ_NONE`, so it answers without any object). upstream:
    /// `WorldState::IsConditionFulfilled`.
    pub world_script: &'ctx dyn Fn(u32, u32) -> bool,
}

impl PlayerlessContext<'_> {
    /// The context for a caller that supplies **no** target world object: only the map-driven
    /// kinds can answer, `CONDITION_CREATURE_IN_RANGE` fails its target requirement.
    #[must_use]
    pub fn without_target<'ctx>(
        worldstate_value: &'ctx dyn Fn(i32) -> i32,
        active_events: &'ctx HashSet<u16>,
        world_script: &'ctx dyn Fn(u32, u32) -> bool,
    ) -> PlayerlessContext<'ctx> {
        PlayerlessContext {
            worldstate_value,
            active_events,
            creature_in_range: &|_, _| false,
            source_creature_in_range: &|_, _| false,
            world_script,
        }
    }
}

/// All `conditions` rows, keyed by entry. Loaded once at world start and shared read-only.
#[derive(Debug, Default)]
pub struct ConditionStore {
    conditions: HashMap<u32, Condition>,
}

/// `CONDITION_COMPLETED_ENCOUNTER`. Named because `CONDITION_UNUSED_6` is the neighbouring 32 and
/// the two have been confused before. upstream: classic/src/game/Globals/Conditions.h
/// `ConditionType` (`CONDITION_COMPLETED_ENCOUNTER = 31`).
const COMPLETED_ENCOUNTER_CONDITION: i16 = 31;

/// `CONDITION_CREATURE_IN_RANGE` (value1: creature entry, value2: range; alive creatures only).
/// upstream: classic/src/game/Globals/Conditions.h `ConditionType`
/// (`CONDITION_CREATURE_IN_RANGE = 37`).
const CREATURE_IN_RANGE_CONDITION: i16 = 37;

/// `instance_dungeon_encounters.id` → `mapid`, the port's stand-in for `sDungeonEncounterStore`
/// (vanilla ships no `DungeonEncounter.dbc`; CMaNGOS classic keeps the same columns server-side).
///
/// A plain runtime query rather than `sqlx::query!`: this table is read here only for load-time
/// validation, and the offline metadata is not worth an entry.
///
/// upstream: classic/src/game/Server/SQLStorages.cpp `sDungeonEncounterStore`
/// (`instance_dungeon_encounters`).
async fn dungeon_encounter_maps(pool: &PgPool) -> Result<HashMap<u32, u32>, sqlx::Error> {
    let rows: Vec<(i64, i64)> =
        sqlx::query_as("SELECT id, mapid FROM vanilla.instance_dungeon_encounters")
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, map_id)| Some((u32::try_from(id).ok()?, u32::try_from(map_id).ok()?)))
        .collect())
}

/// Every `creature_template.entry` — the port's stand-in for `sCreatureStorage` in the load-time
/// validation of `CONDITION_CREATURE_IN_RANGE`.
///
/// A plain runtime query rather than `sqlx::query!` for the same reason
/// [`dungeon_encounter_maps`] is one: one column read once at load, not worth an offline-metadata
/// entry. `entry` is an `integer`, and its decode is pinned by
/// `the_condition_validation_queries_decodes_against_the_live_schema`.
///
/// Reads the plugin-aware union view, so a condition keyed on a plugin-registered entry validates.
///
/// upstream: classic/src/game/Server/SQLStorages.cpp `sCreatureStorage` (`creature_template`)
pub(crate) async fn creature_template_entries(pool: &PgPool) -> Result<HashSet<u32>, sqlx::Error> {
    let rows: Vec<(i32,)> = sqlx::query_as("SELECT entry FROM plugins.creature_template_all")
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(entry,)| u32::try_from(entry).ok())
        .collect())
}

/// The load-time lookups [`condition_is_valid`] checks a row's operands against.
struct ValidationStores {
    /// `instance_dungeon_encounters.id` → `mapid` (`CONDITION_COMPLETED_ENCOUNTER`).
    encounter_maps: HashMap<u32, u32>,
    /// Every `creature_template.entry` (`CONDITION_CREATURE_IN_RANGE`).
    creature_entries: HashSet<u32>,
}

/// Whether a `conditions` row survives load. Only `CONDITION_COMPLETED_ENCOUNTER` and
/// `CONDITION_CREATURE_IN_RANGE` are checked — the rest of the reference's per-type validation is
/// not ported, and every other kind is accepted.
///
/// A rejected row is erased from the store, so `IsConditionSatisfied` finds nothing and answers
/// `false`: the gossip/vendor/trainer entry naming it behaves as if the condition were absent
/// rather than being half-evaluated on `value1` alone.
///
/// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::IsValid` (the
/// `CONDITION_COMPLETED_ENCOUNTER` arm at :912-931 and the `CONDITION_CREATURE_IN_RANGE` arm at
/// :898-910)
fn condition_is_valid(kind: i16, value1: i32, value2: i32, stores: &ValidationStores) -> bool {
    if kind == CREATURE_IN_RANGE_CONDITION {
        // "has an invalid value in value1. (Creature %u does not exist in the database), skipping."
        // `m_value1` is a `uint32`, so a negative column value can never name a real template —
        // the failed conversion lands on the same `!LookupEntry` rejection.
        if !u32::try_from(value1).is_ok_and(|entry| stores.creature_entries.contains(&entry)) {
            return false;
        }
        // "has an invalid value in value2. (Range %u must be greater than 0), skipping." The
        // reference's `m_value2 <= 0` is written on a `uint32`, so it only ever rejects zero.
        return value2 != 0;
    }
    if kind != COMPLETED_ENCOUNTER_CONDITION {
        return true;
    }
    // The ids are `uint32` upstream, so a negative value can never match a stored entry; the
    // failed conversion lands on the same `!dbcEntry` rejection.
    let map_of = |value: i32| {
        u32::try_from(value)
            .ok()
            .and_then(|id| stores.encounter_maps.get(&id))
    };
    let Some(&map1) = map_of(value1) else {
        // "has an unknown DungeonEncounter entry %u defined (in value1), skipping."
        return false;
    };
    let entry2 = map_of(value2);
    // `LookupEntry(0)` is null, so a zero value2 is the single-encounter form and stops here.
    // "has an unknown DungeonEncounter entry %u defined (in value2), skipping."
    if value2 != 0 && entry2.is_none() {
        return false;
    }
    // "has different mapIds for both encounters, skipping."
    entry2.is_none_or(|&map2| map1 == map2)
}

impl ConditionStore {
    /// Loads the `conditions` table, dropping the rows [`Condition::IsValid`] rejects.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadConditions` (the
    /// `!condition->IsValid()` → `EraseEntry` arm).
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!(
            "SELECT condition_entry, type, value1, value2, value3, value4, flags FROM vanilla.conditions"
        )
        .fetch_all(pool)
        .await?;
        // `sDungeonEncounterStore` is the whole `instance_dungeon_encounters` table, not the
        // credit join `EncounterStore` builds, so a definition with no `instance_encounters` row
        // still validates. Only `CONDITION_COMPLETED_ENCOUNTER` reads it.
        let stores = ValidationStores {
            encounter_maps: if rows
                .iter()
                .any(|row| row.r#type == COMPLETED_ENCOUNTER_CONDITION)
            {
                dungeon_encounter_maps(pool).await?
            } else {
                HashMap::new()
            },
            creature_entries: if rows
                .iter()
                .any(|row| row.r#type == CREATURE_IN_RANGE_CONDITION)
            {
                creature_template_entries(pool).await?
            } else {
                HashSet::new()
            },
        };
        let mut conditions = HashMap::new();
        for row in rows {
            let entry = row.condition_entry.unsigned_abs();
            if !condition_is_valid(row.r#type, row.value1, row.value2, &stores) {
                tracing::error!(entry, kind = row.r#type, "invalid condition_entry, skip");
                continue;
            }
            conditions.insert(
                entry,
                Condition {
                    kind: row.r#type,
                    value1: row.value1,
                    value2: row.value2,
                    value3: row.value3,
                    value4: row.value4,
                    reversed: row.flags & CONDITION_FLAG_REVERSE_RESULT != 0,
                    swap_targets: row.flags & CONDITION_FLAG_SWAP_TARGETS != 0,
                },
            );
        }
        Ok(Self { conditions })
    }

    /// Builds a store from raw `(entry, type, value1, value2, value3, flags)` rows — the seam the
    /// map-level tests use in place of the `conditions` table.
    #[cfg(test)]
    pub(crate) fn from_rows(rows: &[(u32, i16, i32, i32, i32, i16)]) -> Self {
        Self {
            conditions: rows
                .iter()
                .map(|&(entry, kind, value1, value2, value3, flags)| {
                    (
                        entry,
                        Condition {
                            kind,
                            value1,
                            value2,
                            value3,
                            value4: 0,
                            reversed: flags & CONDITION_FLAG_REVERSE_RESULT != 0,
                            swap_targets: flags & CONDITION_FLAG_SWAP_TARGETS != 0,
                        },
                    )
                })
                .collect(),
        }
    }

    /// Number of loaded conditions.
    #[must_use]
    pub fn len(&self) -> usize {
        self.conditions.len()
    }

    /// Whether the store is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.conditions.is_empty()
    }

    /// Whether condition `id` exists — the load-time validity test any table that names a
    /// `condition_id` runs against it. Reflects the SURVIVING rows: a row `Condition::IsValid`
    /// rejected is erased at load, so it is absent here exactly as it would be absent from
    /// upstream's storage after the same rejection.
    ///
    /// upstream: `sConditionStorage.LookupEntry<ConditionEntry>(conditionId) != nullptr`
    #[must_use]
    pub fn contains(&self, id: u32) -> bool {
        self.conditions.contains_key(&id)
    }

    /// Whether a *player-independent* condition `id` holds, given only the map's worldstate store
    /// and active game events. Used by the spawn-group worldstate gate, which the reference
    /// evaluates with a null source/target (`CONDITION_FROM_WORLDSTATE`), and by the dbscript
    /// `condition_id` / `TERMINATE_COND` gates whenever neither endpoint of the step is a player —
    /// which is where the reference's `CheckParamRequirements` refusal lands. Only the kinds
    /// reachable without a player are handled — `CONDITION_WORLDSTATE` (42),
    /// `CONDITION_ACTIVE_GAME_EVENT` (12), and the NOT/OR/AND combinators over them; any other
    /// kind, or a missing id, fails closed with a one-time log.
    /// upstream: `ConditionEntry::CanBeUsedWithoutPlayer` gating.
    /// Whether a condition `id` whose target is not a player holds, given only what `ctx` can read
    /// off the map. Used by the spawn-group worldstate gate, which the reference evaluates with a
    /// null source/target (`CONDITION_FROM_WORLDSTATE`), and by the dbscript `condition_id` /
    /// `TERMINATE_COND` gates whenever neither endpoint of the step is a player — which is where
    /// the reference's `CheckParamRequirements` refusal lands. Only the kinds reachable without a
    /// player are handled — `CONDITION_WORLDSTATE` (42), `CONDITION_ACTIVE_GAME_EVENT` (12),
    /// `CONDITION_CREATURE_IN_RANGE` (37, when the caller has a target world object to anchor on)
    /// and the NOT/OR/AND combinators over them; any other kind, or a missing id, fails closed with
    /// a one-time log.
    /// upstream: `ConditionEntry::CheckParamRequirements` over the `ConditionTargets[]` table.
    #[must_use]
    pub fn satisfied_without_player(&self, id: u32, ctx: &PlayerlessContext) -> bool {
        self.satisfied_without_player_in(id, ctx, false)
    }

    /// [`Self::satisfied_without_player`] with the source/target exchange accumulated so far: a
    /// `CONDITION_FLAG_SWAP_TARGETS` row flips it for itself and everything it combines.
    fn satisfied_without_player_in(&self, id: u32, ctx: &PlayerlessContext, swapped: bool) -> bool {
        let Some(condition) = self.conditions.get(&id) else {
            tracing::warn!(
                id,
                "worldstate-gate condition id not in `conditions`; failing closed"
            );
            return false;
        };
        let swapped = swapped != condition.swap_targets;
        let result = match condition.kind {
            // CONDITION_NOT / OR / AND combine other player-independent rows.
            -3 => !self.satisfied_without_player_in(condition.value1.unsigned_abs(), ctx, swapped),
            -2 => condition.or(|id| self.satisfied_without_player_in(id, ctx, swapped)),
            -1 => condition.and(|id| self.satisfied_without_player_in(id, ctx, swapped)),
            0 => true,
            // CONDITION_ACTIVE_GAME_EVENT.
            12 => u16::try_from(condition.value1)
                .is_ok_and(|event| ctx.active_events.contains(&event)),
            // CONDITION_CREATURE_IN_RANGE — `CONDITION_REQ_TARGET_WORLDOBJECT`, so a non-player
            // target still answers it; the anchor is that target, which a swap makes the source.
            37 => {
                let search = if swapped {
                    ctx.source_creature_in_range
                } else {
                    ctx.creature_in_range
                };
                search(
                    condition.value1.unsigned_abs(),
                    condition.value2.unsigned_abs(),
                )
            }
            // CONDITION_WORLD_SCRIPT — `CONDITION_REQ_NONE`.
            40 => (ctx.world_script)(
                condition.value1.unsigned_abs(),
                condition.value2.unsigned_abs(),
            ),
            // CONDITION_WORLDSTATE.
            42 => {
                let value = (ctx.worldstate_value)(condition.value1);
                ConditionOperation::from_raw(i64::from(condition.value2))
                    .check(value, condition.value3)
            }
            kind => {
                log_unported(kind);
                false
            }
        };
        result != condition.reversed
    }

    /// Whether condition `id` holds for the player in `ctx`. Unknown ids fail closed (the
    /// reference refuses to load rows referencing missing conditions; our loaders don't).
    ///
    /// upstream: `ObjectMgr::IsConditionSatisfied` → `ConditionEntry::Meets`.
    #[must_use]
    pub fn satisfied(&self, id: u32, ctx: &ConditionContext) -> bool {
        self.satisfied_in(id, ctx, false)
    }

    /// Whether condition `id` holds with the player in `ctx` as the condition's SOURCE and
    /// [`ConditionContext::source`] as its TARGET — a condition a player asks about another object
    /// (a dbscript a player started on a creature). Every row starts swapped, so a
    /// `CONDITION_FLAG_SWAP_TARGETS` row reads the player as its target.
    ///
    /// upstream: `ObjectMgr::IsConditionSatisfied(id, target, map, source, ...)` with a player
    /// `source` and a non-player `target`.
    #[must_use]
    pub fn satisfied_with_player_as_source(&self, id: u32, ctx: &ConditionContext) -> bool {
        self.satisfied_in(id, ctx, true)
    }

    /// [`Self::satisfied`] with the source/target exchange accumulated so far. `swapped` false
    /// means the player is the TARGET and [`ConditionContext::source`] the source; true means the
    /// reverse. Each `CONDITION_FLAG_SWAP_TARGETS` row flips it before evaluating itself, and its
    /// combinator children inherit the flipped pair — upstream swaps the two pointers and passes
    /// them on.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Meets`
    fn satisfied_in(&self, id: u32, ctx: &ConditionContext, swapped: bool) -> bool {
        let Some(condition) = self.conditions.get(&id) else {
            tracing::warn!(
                id,
                "condition id not in `conditions`; treating as unsatisfied"
            );
            return false;
        };
        let swapped = swapped != condition.swap_targets;
        self.meets(condition, ctx, swapped) != condition.reversed
    }

    /// The raw outcome before `CONDITION_FLAG_REVERSE_RESULT`. Combinator kinds recurse through
    /// [`Self::satisfied`] so nested flags apply; the data has no reference cycles (the
    /// reference validates that at load).
    ///
    /// When `swapped`, the TARGET is [`ConditionContext::source`] and the source is the player, so
    /// [`Self::meets_swapped_target`] answers the target-side kinds; the kinds that read only the
    /// map fall through to the shared arms below.
    #[expect(clippy::too_many_lines, reason = "one arm per upstream ConditionType")]
    fn meets(&self, condition: &Condition, ctx: &ConditionContext, swapped: bool) -> bool {
        let player = ctx.player;
        let value1 = condition.value1;
        let value2 = condition.value2;
        let value3 = condition.value3;
        if swapped && let Some(result) = self.meets_swapped_target(condition, ctx) {
            return result;
        }
        match condition.kind {
            // CONDITION_NOT / CONDITION_OR / CONDITION_AND combine other rows.
            -3 => !self.satisfied_in(value1.unsigned_abs(), ctx, swapped),
            -2 => condition.or(|id| self.satisfied_in(id, ctx, swapped)),
            -1 => condition.and(|id| self.satisfied_in(id, ctx, swapped)),
            // CONDITION_NONE.
            0 => true,
            // CONDITION_AURA — `HasAura(value1, SpellEffectIndex(value2))`: the spell AND the
            // effect index it must be applied at. A row naming an index the spell puts no aura on
            // fails, exactly as the upstream holder lookup does.
            1 => ctx.auras.iter().any(|&(spell, index)| {
                spell == value1.unsigned_abs() && i32::from(index) == value2
            }),
            // CONDITION_ITEM: `HasItemCount(v1, v2)` with its default `inBankAlso = false` — worn,
            // backpack, keyring and equipped bags, never the bank.
            2 => player.count_item_carried(value1.unsigned_abs()) >= value2.unsigned_abs(),
            // CONDITION_ITEM_WITH_BANK: `HasItemCount(v1, v2, true)` — the bank counts too.
            23 => player.count_item(value1.unsigned_abs()) >= value2.unsigned_abs(),
            // CONDITION_ITEM_EQUIPPED.
            3 => player.items.iter().any(|item| {
                item.bag == crate::inventory::BUILTIN_BAG
                    && item.slot <= crate::inventory::LAST_EQUIPMENT_SLOT
                    && item.entry == value1.unsigned_abs()
            }),
            // CONDITION_AREAID (value2: 0 = in, 1 = not in). The searcher is the SOURCE when there
            // is one, else the target (the player), and `value1` matches either its zone or its
            // subarea — quest 215's "NOT in area 99" names Rebel Camp, a subarea of Stranglethorn.
            // upstream: `searcher->GetZoneAndAreaId(zone, area); (zone == v1 || area == v1)`.
            4 => {
                let (zone, area) = ctx
                    .source
                    .as_ref()
                    .map_or((player.position.zone, ctx.player_area), |source| {
                        (source.zone, source.area)
                    });
                (zone == value1.unsigned_abs() || area == value1.unsigned_abs()) == (value2 == 0)
            }
            // CONDITION_REPUTATION_RANK_MIN / _MAX.
            5 => (ctx.reputation_rank)(value1.unsigned_abs()) >= u8::try_from(value2).unwrap_or(0),
            30 => (ctx.reputation_rank)(value1.unsigned_abs()) <= u8::try_from(value2).unwrap_or(0),
            // CONDITION_TEAM (469 alliance, 67 horde). upstream: Player::TeamForRace.
            6 => {
                let alliance = matches!(player.race, 1 | 3 | 4 | 7);
                (value1 == 469) == alliance
            }
            // CONDITION_SKILL: `HasSkill(v1) && GetSkillValueBase(v1) >= v2`.
            7 => player.skills.iter().any(|rank| {
                u32::from(rank.skill) == value1.unsigned_abs()
                    && u32::from(skill_value_base(rank)) >= value2.unsigned_abs()
            }),
            // CONDITION_QUESTREWARDED.
            8 => player.completed_quests.contains(&value1.unsigned_abs()),
            // CONDITION_QUESTTAKEN (value2: 0 any state, 1 incomplete, 2 completed). Upstream gates
            // value2 0/2 on `!rewarded`; we omit it because a rewarded quest is moved out of
            // `quest_log` into `completed_quests`, so only INCOMPLETE/COMPLETE ever live here. If
            // quest-log retention ever changes, restore the `!rewarded` check.
            9 => player
                .quest_log
                .iter()
                .find(|slot| slot.quest == value1.unsigned_abs())
                .is_some_and(|slot| match value2 {
                    1 => slot.status == quests::status::INCOMPLETE,
                    2 => slot.status == quests::status::COMPLETE,
                    _ => true,
                }),
            // CONDITION_ACTIVE_GAME_EVENT.
            12 => u16::try_from(value1).is_ok_and(|event| ctx.active_events.contains(&event)),
            // CONDITION_RACE_CLASS (either mask may be 0 = any).
            14 => {
                (value1 == 0 || value1.unsigned_abs() & (1 << (player.race - 1)) != 0)
                    && (value2 == 0 || value2.unsigned_abs() & (1 << (player.class - 1)) != 0)
            }
            // CONDITION_LEVEL (value2: 0 equal, 1 at least, 2 at most).
            15 => {
                let level = u32::from(player.level);
                match value2 {
                    1 => level >= value1.unsigned_abs(),
                    2 => level <= value1.unsigned_abs(),
                    _ => level == value1.unsigned_abs(),
                }
            }
            // CONDITION_SPELL (value2: 0 has, 1 hasn't).
            17 => player.spells.contains(&value1.unsigned_abs()) == (value2 == 0),
            // CONDITION_QUESTAVAILABLE.
            19 => ctx
                .quest_store
                .get(value1.unsigned_abs())
                .is_some_and(|quest| {
                    quests::can_take(player, quest, |faction| {
                        (ctx.faction_base_standing)(faction)
                    })
                }),
            // CONDITION_QUEST_NONE: never taken and never rewarded.
            22 => {
                player.quest_slot(value1.unsigned_abs()).is_none()
                    && !player.completed_quests.contains(&value1.unsigned_abs())
            }
            // CONDITION_SKILL_BELOW (value2 == 1: lacks the skill entirely).
            29 => {
                let rank = player
                    .skills
                    .iter()
                    .find(|rank| u32::from(rank.skill) == value1.unsigned_abs());
                if value2 == 1 {
                    rank.is_none()
                } else {
                    rank.is_some_and(|rank| {
                        u32::from(skill_value_base(rank)) < value2.unsigned_abs()
                    })
                }
            }
            // CONDITION_GENDER (0 male, 1 female, 2 none).
            35 => value2 == 2 || u32::from(player.gender) == value1.unsigned_abs(),
            // CONDITION_PVP_RANK (value1 = min rank, value2 = max rank). upstream: the literal
            // `rank >= m_value1 && rank <= m_value2` over `GetHonorRankInfo().rank`.
            11 => {
                let rank = i32::from(ctx.pvp_rank);
                rank >= value1 && rank <= value2
            }
            // CONDITION_AREA_FLAG (value1 = required flags, value2 = forbidden flags) over the
            // `AreaTable` flags of the searcher's SUBAREA — the source when there is one, else the
            // player. An area with no `AreaTable` row fails. upstream: `searcher->GetAreaId()`,
            // then `(!v1 || (flags & v1)) && (!v2 || !(flags & v2))`.
            13 => {
                let area = ctx
                    .source
                    .as_ref()
                    .map_or(ctx.player_area, |source| source.area);
                area_flag_matches(ctx, area, value1, value2)
            }
            // CONDITION_AD_COMMISSION_AURA: an Argent Dawn commission aura is active. upstream:
            // an aura whose spell is ABILITY/ALLOW_WHILE_MOUNTED with SpellVisual 3580.
            10 => ctx.has_ad_commission_aura,
            // CONDITION_LEARNABLE_ABILITY (value1 = spell, value2 = 0 or teaching item).
            28 => (ctx.learnable_ability)(value1.unsigned_abs(), value2),
            // CONDITION_ACTIVE_HOLIDAY (value1 = Holidays.dbc id). upstream: IsActiveHoliday.
            26 => u16::try_from(value1).is_ok_and(|holiday| (ctx.active_holiday)(holiday)),
            // CONDITION_COMPLETED_ENCOUNTER (value1, value2 = DungeonEncounter ids; either may be 0).
            // upstream: `completedEncounterMask & (1<<idx1 | 1<<idx2)`.
            31 => (ctx.completed_encounter)(value1, value2),
            // CONDITION_INSTANCE_SCRIPT (value1 = instance script's own condition id). upstream:
            // InstanceData::CheckConditionCriteriaMeet.
            18 => (ctx.instance_condition)(value1.unsigned_abs()),
            // CONDITION_WORLDSTATE (value1 = worldstate id, value2 = ConditionOperation,
            // value3 = the comparison RHS). upstream: `map->GetVariableManager().GetVariable(v1)`
            // then `CheckOp(v2, value, v3)`.
            42 => {
                let value = (ctx.worldstate_value)(value1);
                ConditionOperation::from_raw(i64::from(value2)).check(value, value3)
            }
            // CONDITION_LAST_WAYPOINT (value1 = waypoint point-id, value2 = comparison mode).
            // NOTE: the Conditions.h comment ("1: wp <= waypointId, 2: wp > waypointId") is inverted
            // relative to the actual switch; the code is the authority — `case 1: m_value1 <=
            // lastReachedWp` (wp reached at least v1), `case 2: m_value1 > lastReachedWp` (still
            // short of v1). value2 > 2 is rejected at load, so it fails closed here. upstream:
            // Conditions.cpp `case CONDITION_LAST_WAYPOINT`.
            33 => {
                let wp = i64::from(ctx.source_last_waypoint);
                let v1 = i64::from(value1);
                match value2 {
                    0 => v1 == wp,
                    1 => v1 <= wp,
                    2 => v1 > wp,
                    _ => false,
                }
            }
            // CONDITION_CREATURE_IN_RANGE (value1 = creature entry, value2 = range in yards).
            // Upstream builds the searcher around the condition's TARGET — `*target`, not the
            // source — and this is the player path, so the anchor is the player. Alive creatures
            // only (`onlyAlive`), the anchor itself excluded (`excludeSelf`), 3D centre-to-centre
            // distance strictly inside the radius.
            // upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Evaluate`
            // `case CONDITION_CREATURE_IN_RANGE` (:299-308)
            37 => (ctx.creature_in_range)(value1.unsigned_abs(), value2.unsigned_abs()),
            // CONDITION_WORLD_SCRIPT (value1 = world-script condition id, value2 = state).
            // upstream: `sWorldState.IsConditionFulfilled(m_value1, m_value2)`.
            40 => (ctx.world_script)(value1.unsigned_abs(), value2.unsigned_abs()),
            // Backing subsystems not ported yet: 36/38/39/41/43 world/combat state.
            kind => {
                log_unported(kind);
                false
            }
        }
    }

    /// The target-side kinds under `CONDITION_FLAG_SWAP_TARGETS`: the TARGET is now the source
    /// object and the source is the player. `None` for the kinds that read only the map (and the
    /// combinators), which [`Self::meets`] answers the same either way.
    ///
    /// Each answer follows the kind's `ConditionTargets[]` requirement: a player-only kind needs a
    /// player target, so it is evaluated on a player source (its
    /// [`ConditionSource::as_target`] context) and fails exactly as upstream's
    /// `CheckParamRequirements` refuses any other target; the unit kinds read the source unit;
    /// `CONDITION_LAST_WAYPOINT` needs a creature SOURCE and now has the player.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Meets` (the swap, then
    /// `CheckParamRequirements` over `ConditionTargetsInternal[]`, then `Evaluate`)
    fn meets_swapped_target(&self, condition: &Condition, ctx: &ConditionContext) -> Option<bool> {
        let value1 = condition.value1;
        let value2 = condition.value2;
        let unit = ctx
            .source
            .as_ref()
            .filter(|source| source.kind != SourceKind::GameObject);
        Some(match condition.kind {
            // CONDITION_REQ_TARGET_PLAYER / _PLAYER_OR_CORPSE kinds: evaluated on a player
            // source, unswapped in its own context; any other target fails the requirement.
            2 | 3 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 17 | 19 | 22 | 23 | 28 | 29 | 30 => ctx
                .source
                .as_ref()
                .and_then(|source| source.as_target)
                .is_some_and(|target| self.meets(condition, target, false)),
            // CONDITION_LAST_WAYPOINT (CONDITION_REQ_SOURCE_CREATURE), whose source is now the
            // player.
            33 => false,
            // CONDITION_AURA (CONDITION_REQ_TARGET_UNIT).
            1 => unit.is_some_and(|unit| {
                unit.auras.iter().any(|&(spell, index)| {
                    spell == value1.unsigned_abs() && i32::from(index) == value2
                })
            }),
            // CONDITION_AREAID: the searcher is the source, which is now the player.
            4 => {
                let (zone, area) = (ctx.player.position.zone, ctx.player_area);
                (zone == value1.unsigned_abs() || area == value1.unsigned_abs()) == (value2 == 0)
            }
            // CONDITION_AREA_FLAG: the searcher is the source, which is now the player.
            13 => area_flag_matches(ctx, ctx.player_area, value1, value2),
            // CONDITION_RACE_CLASS (CONDITION_REQ_TARGET_UNIT_OR_CORPSE).
            14 => unit.is_some_and(|unit| {
                let race_mask = 1_u32
                    .checked_shl(u32::from(unit.race).wrapping_sub(1))
                    .unwrap_or(0);
                let class_mask = 1_u32
                    .checked_shl(u32::from(unit.class).wrapping_sub(1))
                    .unwrap_or(0);
                (value1 == 0 || value1.unsigned_abs() & race_mask != 0)
                    && (value2 == 0 || value2.unsigned_abs() & class_mask != 0)
            }),
            // CONDITION_LEVEL (CONDITION_REQ_TARGET_UNIT).
            15 => unit.is_some_and(|unit| {
                let level = u32::from(unit.level);
                match value2 {
                    0 => level == value1.unsigned_abs(),
                    1 => level >= value1.unsigned_abs(),
                    2 => level <= value1.unsigned_abs(),
                    _ => false,
                }
            }),
            // CONDITION_GENDER (CONDITION_REQ_TARGET_UNIT): `getGender() == m_value1`.
            35 => unit.is_some_and(|unit| u32::from(unit.gender) == value1.unsigned_abs()),
            // CONDITION_CREATURE_IN_RANGE (CONDITION_REQ_TARGET_WORLDOBJECT), anchored on the
            // source object.
            37 => ctx.source.as_ref().is_some_and(|source| {
                (source.creature_in_range)(value1.unsigned_abs(), value2.unsigned_abs())
            }),
            _ => return None,
        })
    }
}

/// `CONDITION_AREA_FLAG` over the searcher's subarea `area`: the required flags `value1` (any of
/// them, `0` = none required) present and the forbidden `value2` absent; an area with no
/// `AreaTable` row fails.
///
/// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Evaluate`
/// `case CONDITION_AREA_FLAG`
fn area_flag_matches(ctx: &ConditionContext, area: u32, value1: i32, value2: i32) -> bool {
    (ctx.area_flags)(area).is_some_and(|flags| {
        let flags = i32::from(flags);
        (value1 == 0 || flags & value1 != 0) && (value2 == 0 || flags & value2 == 0)
    })
}

// ===========================================================================================
// unit_condition — the creature-AI candidate/self/target predicate engine (ADR 0009).
// upstream: classic/src/game/Globals/UnitCondition.{h,cpp} [`UnitCondition` / `UnitConditionMgr`].
// ===========================================================================================

/// The number of condition slots an entry carries (`Variable`/`Operation`/`Value`).
const UNIT_CONDITION_SLOTS: usize = 8;

/// `UNIT_CONDITION_FLAG_OR` — slots are OR-combined (otherwise AND). upstream: `UnitConditionFlags`.
const UNIT_CONDITION_FLAG_OR: u64 = 0x1;

/// One variable a `unit_condition` slot reads off the candidate unit. Each maps 1:1 to a
/// [`UnitView`] query; the discriminants are the wire/db values. Many vanilla-NYI variants exist in
/// the enum (the data references the full range) and resolve to `0`/false through the view's default
/// methods, faithfully mirroring the `break;` (return false) arms of the upstream switch.
/// upstream: UnitCondition.h [`UnitCondition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
#[expect(
    missing_docs,
    reason = "one-line variants map 1:1 to the upstream enum names"
)]
pub enum UnitCondition {
    None = 0,
    Race = 1,
    Class = 2,
    Level = 3,
    IsSelf = 4,
    IsMyPet = 5,
    IsMaster = 6,
    IsTarget = 7,
    CanAssist = 8,
    CanAttack = 9,
    HasPet = 10,
    HasWeapon = 11,
    HealthPercent = 12,
    ManaPercent = 13,
    RagePercent = 14,
    EnergyPercent = 15,
    ComboPoints = 16,
    HasHelpfulAuraSpell = 17,
    HasHelpfulAuraDispelType = 18,
    HasHelpfulAuraMechanic = 19,
    HasHarmfulAuraSpell = 20,
    HasHarmfulAuraDispelType = 21,
    HasHarmfulAuraMechanic = 22,
    HasHarmfulAuraSchool = 23,
    InCombat = 31,
    IsMoving = 32,
    IsCasting = 33,
    IsCastingSpell = 34,
    IsChanneling = 35,
    IsChannelingSpell = 36,
    NumberOfMeleeAttackers = 37,
    IsAttackingMe = 38,
    Range = 39,
    InMeleeRange = 40,
    HasHarmfulAuraCancelledByDamage = 42,
    HasHarmfulAuraWithPeriodicDamage = 43,
    NumberOfEnemies = 44,
    IsInterruptible = 53,
    NumberOfAttackers = 54,
    NumberOfRangedAttackers = 55,
    CreatureType = 56,
    IsMeleeAttacking = 57,
    IsRangedAttacking = 58,
    Health = 59,
    SpellKnown = 60,
    HasHarmfulAuraEffect = 61,
    IsImmuneToAreaOfEffect = 62,
    IsPlayer = 63,
    HasCritter = 68,
    HasTotemInSlot1 = 69,
    HasTotemInSlot2 = 70,
    HasTotemInSlot3 = 71,
    HasTotemInSlot4 = 72,
    CreatureId = 74,
    StringId = 75,
    HasAura = 76,
    IsEnemy = 77,
    IsPlayerControlledNpc = 82,
    IsDying = 83,
    /// Any variable the upstream switch leaves unimplemented in vanilla (DAMAGE_*, THREAT_*, spec
    /// checks, pursuit time, path-fail, label, …); evaluates to `0`. upstream: the `break;` arms.
    UnsupportedOrNyi = 0xFFFF_FFFF,
}

impl UnitCondition {
    /// Decodes a raw db variable. The upstream load clamps `>= MAX` to `0` (None); we additionally
    /// fold the vanilla-NYI ids into [`Self::UnsupportedOrNyi`] so the evaluator returns `0` for
    /// them exactly as the C++ switch does. upstream: the `UnitCondition(entry.Variable[i])` cast.
    #[must_use]
    pub fn from_raw(raw: i64) -> Self {
        match raw {
            0 => Self::None,
            1 => Self::Race,
            2 => Self::Class,
            3 => Self::Level,
            4 => Self::IsSelf,
            5 => Self::IsMyPet,
            6 => Self::IsMaster,
            7 => Self::IsTarget,
            8 => Self::CanAssist,
            9 => Self::CanAttack,
            10 => Self::HasPet,
            11 => Self::HasWeapon,
            12 => Self::HealthPercent,
            13 => Self::ManaPercent,
            14 => Self::RagePercent,
            15 => Self::EnergyPercent,
            16 => Self::ComboPoints,
            17 => Self::HasHelpfulAuraSpell,
            18 => Self::HasHelpfulAuraDispelType,
            19 => Self::HasHelpfulAuraMechanic,
            20 => Self::HasHarmfulAuraSpell,
            21 => Self::HasHarmfulAuraDispelType,
            22 => Self::HasHarmfulAuraMechanic,
            23 => Self::HasHarmfulAuraSchool,
            31 => Self::InCombat,
            32 => Self::IsMoving,
            33 => Self::IsCasting,
            34 => Self::IsCastingSpell,
            35 => Self::IsChanneling,
            36 => Self::IsChannelingSpell,
            37 => Self::NumberOfMeleeAttackers,
            38 => Self::IsAttackingMe,
            39 => Self::Range,
            40 => Self::InMeleeRange,
            42 => Self::HasHarmfulAuraCancelledByDamage,
            43 => Self::HasHarmfulAuraWithPeriodicDamage,
            44 => Self::NumberOfEnemies,
            53 => Self::IsInterruptible,
            54 => Self::NumberOfAttackers,
            55 => Self::NumberOfRangedAttackers,
            56 => Self::CreatureType,
            57 => Self::IsMeleeAttacking,
            58 => Self::IsRangedAttacking,
            59 => Self::Health,
            60 => Self::SpellKnown,
            61 => Self::HasHarmfulAuraEffect,
            62 => Self::IsImmuneToAreaOfEffect,
            63 => Self::IsPlayer,
            68 => Self::HasCritter,
            69 => Self::HasTotemInSlot1,
            70 => Self::HasTotemInSlot2,
            71 => Self::HasTotemInSlot3,
            72 => Self::HasTotemInSlot4,
            74 => Self::CreatureId,
            75 => Self::StringId,
            76 => Self::HasAura,
            77 => Self::IsEnemy,
            82 => Self::IsPlayerControlledNpc,
            83 => Self::IsDying,
            // 24..=30, 41, 45..=52, 64..=67, 73, 78..=81, 84..=86 and any >= MAX(87): vanilla-NYI.
            _ => Self::UnsupportedOrNyi,
        }
    }
}

/// The candidate unit a `unit_condition` slot reads, plus the identity of the AI source it is being
/// evaluated relative to. Implemented in `world.rs` over the live map; the evaluator
/// ([`UnitConditionStore::meets`]) is pure over this trait so it can be unit-tested with a mock.
///
/// Every method that the upstream `getConditionValue` switch leaves as a `break;` (returning false
/// in vanilla) has a default returning `0`/false here — a faithful port must not invent behaviour
/// the reference does not have. Implementors override only the cases vanilla actually computes.
/// upstream: UnitCondition.cpp [`UnitConditionMgr::getConditionValue`] (the candidate is `source`,
/// the comparison anchor is `target`).
#[expect(
    unused_variables,
    reason = "default no-op bodies name their params for the override"
)]
pub trait UnitView {
    /// Whether this candidate is the same unit as the evaluation anchor (`source == target`).
    fn is_anchor(&self) -> bool;
    /// Whether the candidate is the anchor's pet (`source.guid == target.masterGuid`).
    fn is_pet_of_anchor(&self) -> bool;
    /// Whether the candidate is the anchor's master (`source.masterGuid == target.guid`).
    fn is_master_of_anchor(&self) -> bool;
    /// Whether the anchor's current target is this candidate (`target.GetTarget() == source`).
    fn is_anchor_target(&self) -> bool;
    /// Whether the candidate is currently targeting the anchor (`source.GetTarget() == target`).
    fn is_attacking_anchor(&self) -> bool;
    /// The candidate→anchor distance in yards.
    fn distance_to_anchor(&self) -> i32;
    /// Whether the candidate can reach the anchor with a melee swing.
    fn in_melee_range_of_anchor(&self) -> bool;
    /// Whether the candidate can assist the anchor (friendly).
    fn can_assist_anchor(&self) -> bool;
    /// Whether the candidate can attack the anchor (hostile-eligible).
    fn can_attack_anchor(&self) -> bool;
    /// Whether the candidate is the anchor's enemy.
    fn is_enemy_of_anchor(&self) -> bool;

    /// Candidate race id.
    fn race(&self) -> i32;
    /// Candidate class id.
    fn class(&self) -> i32;
    /// Candidate level.
    fn level(&self) -> i32;
    /// Candidate current health.
    fn health(&self) -> i32;
    /// Candidate health as a 0–100 percentage.
    fn health_percent(&self) -> i32;
    /// Candidate mana as a 0–100 percentage (0 for non-mana units).
    fn mana_percent(&self) -> i32;
    /// Candidate creature type (`CreatureType.dbc`), 0 for players.
    fn creature_type(&self) -> i32;
    /// Candidate creature template entry (0 for players).
    fn creature_id(&self) -> i32;
    /// Whether the candidate is a player.
    fn is_player(&self) -> bool;
    /// Whether the candidate is a creature acting under player control (charm/pet).
    fn is_player_controlled_npc(&self) -> bool;
    /// Whether the candidate is in combat.
    fn in_combat(&self) -> bool;
    /// Whether the candidate is moving.
    fn is_moving(&self) -> bool;
    /// Whether the candidate is at zero health (dying).
    fn is_dying(&self) -> bool;
    /// Whether the candidate owns a pet.
    fn has_pet(&self) -> bool;
    /// Whether the candidate has a melee weapon equipped (main or off hand).
    fn has_weapon(&self) -> bool;
    /// Whether the candidate carries the aura of the given spell id.
    fn has_aura(&self, spell_id: i32) -> bool;
    /// Whether the candidate carries the named string id (`creature_template`/`StringId`).
    fn has_string_id(&self, string_id: i32) -> bool;
    /// Whether the candidate knows the given spell.
    fn knows_spell(&self, spell_id: i32) -> bool;
    /// Whether the candidate carries a positive aura of the given spell id.
    fn has_helpful_aura_spell(&self, spell_id: i32) -> bool;
    /// Whether the candidate carries a negative aura of the given spell id.
    fn has_harmful_aura_spell(&self, spell_id: i32) -> bool;
    /// Whether the candidate carries a positive aura of the given `Dispel` type.
    fn has_helpful_aura_dispel_type(&self, dispel: i32) -> bool;
    /// Whether the candidate carries a negative aura of the given `Dispel` type.
    fn has_harmful_aura_dispel_type(&self, dispel: i32) -> bool;
    /// Whether the candidate carries a positive aura with the given mechanic.
    fn has_helpful_aura_mechanic(&self, mechanic: i32) -> bool;
    /// Whether the candidate carries a negative aura with the given mechanic.
    fn has_harmful_aura_mechanic(&self, mechanic: i32) -> bool;
    /// Whether the candidate carries a negative aura of the given school mask bit.
    fn has_harmful_aura_school(&self, school: i32) -> bool;
    /// Whether the candidate carries a negative aura with the given aura-type effect.
    fn has_harmful_aura_effect(&self, aura_type: i32) -> bool;
    /// Whether the candidate carries a negative aura cancelled by taking damage.
    fn has_harmful_aura_cancelled_by_damage(&self) -> bool;
    /// Whether the candidate carries a negative aura applying periodic damage.
    fn has_harmful_aura_with_periodic_damage(&self) -> bool;
    /// How many units are attacking the candidate in melee range.
    fn melee_attacker_count(&self) -> i32;
    /// How many units are attacking the candidate in total.
    fn attacker_count(&self) -> i32;
    /// How many units are attacking the candidate from outside melee range.
    fn ranged_attacker_count(&self) -> i32;
    /// How many units are on the candidate's threat list (its enemies).
    fn enemy_count(&self) -> i32;
    /// Whether the candidate is attacking its current target in melee.
    fn is_melee_attacking(&self) -> bool;
    /// Whether the candidate is attacking its current target at range.
    fn is_ranged_attacking(&self) -> bool;
    /// Whether the candidate's current cast can be interrupted.
    fn is_interruptible(&self) -> bool;

    // --- Defaults. Some of these ARE computed by the upstream switch (GetPowerPercent / GetComboPoints
    //     / IsInterruptible / IsAOEImmune are real arms, not `break;`); the default returns the value
    //     they take for the *creature* candidates that drive `unit_condition` AI — a creature carries
    //     only a mana pool, so its rage/energy/combo are 0 in vanilla too, and a 0/false default is
    //     therefore faithful for the modelled case. `world.rs`'s live view overrides every one of
    //     them that has real state behind it (mana%, rage%, combo points, casting, range,
    //     interruptibility, AoE immunity); what is left defaulting here is the pure-evaluator seam
    //     used by the tests. The genuinely vanilla-NYI `break;` arms (DAMAGE_*, THREAT_*, spec,
    //     pursuit, label …) are folded into `UnsupportedOrNyi` above. ---

    /// Candidate combo points. upstream: `GetComboPoints()` — 0 for creatures (no combo pool);
    /// non-zero only for a charm-driven player candidate, which is not modelled here.
    fn combo_points(&self) -> i32 {
        0
    }
    /// Candidate rage as a 0–100 percentage. upstream: `GetPowerPercent(POWER_RAGE)` — 0 for the
    /// mana-only creature candidates the data targets.
    fn rage_percent(&self) -> i32 {
        0
    }
    /// Candidate energy as a 0–100 percentage. upstream: `GetPowerPercent(POWER_ENERGY)` — 0 for the
    /// mana-only creature candidates the data targets.
    fn energy_percent(&self) -> i32 {
        0
    }
    /// Whether the candidate is casting a generic-slot spell. upstream: `GetCurrentSpell(GENERIC)`.
    fn is_casting(&self) -> bool {
        false
    }
    /// Whether the candidate is channeling. upstream: `GetCurrentSpell(CURRENT_CHANNELED_SPELL)`
    /// (upstream itself reads the generic slot — see `UPSTREAM_BUGS.md` (`IS_CHANNELING` reads the
    /// casting slot)).
    fn is_channeling(&self) -> bool {
        false
    }
    /// Whether the candidate owns a critter companion (default false).
    fn has_critter(&self) -> bool {
        false
    }
    /// Whether the candidate has a totem in the given slot index 0–3 (default false).
    fn has_totem_in_slot(&self, slot: usize) -> bool {
        false
    }
    /// Whether the candidate is immune to area-of-effect. upstream: `IsAOEImmune()` reads the
    /// `m_aoeImmune` flag, whose only setter in the 1.12 tree is `Totem::Create` — so this is "is a
    /// totem", and false is right for any view with no totems in it.
    fn is_aoe_immune(&self) -> bool {
        false
    }
}

/// One `unit_condition` row: up to eight `(variable, operation, value)` slots combined under the
/// entry's AND/OR flag. upstream: UnitCondition.h [`UnitConditionEntry`].
#[derive(Debug, Clone, Copy)]
pub struct UnitConditionEntry {
    /// `UNIT_CONDITION_FLAG_OR` set ⇒ slots OR together; clear ⇒ slots AND together.
    or_logic: bool,
    /// The eight slots; an unused slot has [`UnitCondition::None`] which always passes under AND
    /// (returns true) and is skipped under OR (returns true, short-circuiting). Faithful to the
    /// upstream loop which iterates all eight regardless.
    slots: [UnitConditionSlot; UNIT_CONDITION_SLOTS],
}

/// One slot of a [`UnitConditionEntry`].
#[derive(Debug, Clone, Copy)]
struct UnitConditionSlot {
    variable: UnitCondition,
    operation: ConditionOperation,
    value: i32,
}

impl UnitConditionEntry {
    /// Evaluates a single slot: reads the variable off `unit`, then `CheckOp(op, condValue, value)`.
    /// upstream: `UnitConditionMgr::meets` + `getConditionValue`.
    fn slot_meets(slot: &UnitConditionSlot, unit: &dyn UnitView) -> bool {
        let cond_value = Self::condition_value(slot.variable, slot.value, unit);
        slot.operation.check(cond_value, slot.value)
    }

    /// The integer value of one variable on `unit`. Boolean/has-aura variables follow the upstream
    /// convention of returning `value` (so `== value` passes) on a hit and `0` on a miss; pure
    /// booleans return `1`/`0`. upstream: `UnitConditionMgr::getConditionValue`.
    fn condition_value(variable: UnitCondition, value: i32, unit: &dyn UnitView) -> i32 {
        let flag = |hit: bool| i32::from(hit);
        // upstream: the has-aura family returns `value` on a hit so `EQUAL_TO value` succeeds.
        let tag = |hit: bool| if hit { value } else { 0 };
        match variable {
            // upstream: `case NONE: return true;`
            UnitCondition::None => 1,
            UnitCondition::Race => unit.race(),
            UnitCondition::Class => unit.class(),
            UnitCondition::Level => unit.level(),
            UnitCondition::IsSelf => flag(unit.is_anchor()),
            UnitCondition::IsMyPet => flag(unit.is_pet_of_anchor()),
            UnitCondition::IsMaster => flag(unit.is_master_of_anchor()),
            UnitCondition::IsTarget => flag(unit.is_anchor_target()),
            UnitCondition::CanAssist => flag(unit.can_assist_anchor()),
            UnitCondition::CanAttack => flag(unit.can_attack_anchor()),
            UnitCondition::HasPet => flag(unit.has_pet()),
            UnitCondition::HasWeapon => flag(unit.has_weapon()),
            UnitCondition::HealthPercent => unit.health_percent(),
            UnitCondition::ManaPercent => unit.mana_percent(),
            UnitCondition::RagePercent => unit.rage_percent(),
            UnitCondition::EnergyPercent => unit.energy_percent(),
            UnitCondition::ComboPoints => unit.combo_points(),
            UnitCondition::HasHelpfulAuraSpell => tag(unit.has_helpful_aura_spell(value)),
            UnitCondition::HasHelpfulAuraDispelType => {
                tag(unit.has_helpful_aura_dispel_type(value))
            }
            UnitCondition::HasHelpfulAuraMechanic => tag(unit.has_helpful_aura_mechanic(value)),
            UnitCondition::HasHarmfulAuraSpell => tag(unit.has_harmful_aura_spell(value)),
            UnitCondition::HasHarmfulAuraDispelType => {
                tag(unit.has_harmful_aura_dispel_type(value))
            }
            UnitCondition::HasHarmfulAuraMechanic => tag(unit.has_harmful_aura_mechanic(value)),
            UnitCondition::HasHarmfulAuraSchool => tag(unit.has_harmful_aura_school(value)),
            UnitCondition::InCombat => flag(unit.in_combat()),
            UnitCondition::IsMoving => flag(unit.is_moving()),
            // upstream: IS_CASTING / IS_CASTING_SPELL read "has a current generic spell", and
            // IS_CHANNELING / IS_CHANNELING_SPELL "has a current channel" (upstream reads the
            // generic slot for those too; fixed, see UPSTREAM_BUGS.md (`IS_CHANNELING` reads the
            // casting slot)).
            UnitCondition::IsCasting | UnitCondition::IsCastingSpell => flag(unit.is_casting()),
            UnitCondition::IsChanneling | UnitCondition::IsChannelingSpell => {
                flag(unit.is_channeling())
            }
            UnitCondition::NumberOfMeleeAttackers => unit.melee_attacker_count(),
            UnitCondition::IsAttackingMe => flag(unit.is_attacking_anchor()),
            UnitCondition::Range => unit.distance_to_anchor(),
            UnitCondition::InMeleeRange => flag(unit.in_melee_range_of_anchor()),
            UnitCondition::HasHarmfulAuraCancelledByDamage => {
                flag(unit.has_harmful_aura_cancelled_by_damage())
            }
            UnitCondition::HasHarmfulAuraWithPeriodicDamage => {
                flag(unit.has_harmful_aura_with_periodic_damage())
            }
            UnitCondition::NumberOfEnemies => unit.enemy_count(),
            UnitCondition::IsInterruptible => flag(unit.is_interruptible()),
            UnitCondition::NumberOfAttackers => unit.attacker_count(),
            UnitCondition::NumberOfRangedAttackers => unit.ranged_attacker_count(),
            UnitCondition::CreatureType => unit.creature_type(),
            UnitCondition::IsMeleeAttacking => flag(unit.is_melee_attacking()),
            UnitCondition::IsRangedAttacking => flag(unit.is_ranged_attacking()),
            UnitCondition::Health => unit.health(),
            UnitCondition::SpellKnown => tag(unit.knows_spell(value)),
            UnitCondition::HasHarmfulAuraEffect => tag(unit.has_harmful_aura_effect(value)),
            UnitCondition::IsImmuneToAreaOfEffect => flag(unit.is_aoe_immune()),
            UnitCondition::IsPlayer => flag(unit.is_player()),
            UnitCondition::HasCritter => flag(unit.has_critter()),
            UnitCondition::HasTotemInSlot1 => flag(unit.has_totem_in_slot(0)),
            UnitCondition::HasTotemInSlot2 => flag(unit.has_totem_in_slot(1)),
            UnitCondition::HasTotemInSlot3 => flag(unit.has_totem_in_slot(2)),
            UnitCondition::HasTotemInSlot4 => flag(unit.has_totem_in_slot(3)),
            UnitCondition::CreatureId => unit.creature_id(),
            UnitCondition::StringId => tag(unit.has_string_id(value)),
            UnitCondition::HasAura => tag(unit.has_aura(value)),
            UnitCondition::IsEnemy => flag(unit.is_enemy_of_anchor()),
            UnitCondition::IsPlayerControlledNpc => flag(unit.is_player_controlled_npc()),
            UnitCondition::IsDying => flag(unit.is_dying()),
            // upstream: every remaining `break;` arm returns false (0).
            UnitCondition::UnsupportedOrNyi => 0,
        }
    }

    /// Whether `unit` satisfies this entry. Iterates all eight slots, short-circuiting on the first
    /// passing slot under OR or the first failing slot under AND. upstream: `UnitConditionMgr::Meets`.
    #[must_use]
    pub fn meets(&self, unit: &dyn UnitView) -> bool {
        for slot in &self.slots {
            let result = Self::slot_meets(slot, unit);
            if result && self.or_logic {
                return true; // first true under OR
            }
            if !result && !self.or_logic {
                return false; // first false under AND
            }
        }
        // No short-circuit fired: OR saw no true (fail), AND saw no false (pass).
        !self.or_logic
    }
}

/// Every `unit_condition` entry, keyed by id. Shared read-only across map tasks (held inside the
/// condition engine). upstream: `UnitConditionMgr::m_unitConditions`.
#[derive(Debug, Default)]
pub struct UnitConditionStore {
    entries: HashMap<i32, UnitConditionEntry>,
}

impl UnitConditionStore {
    /// The entry for `id`, if loaded.
    #[must_use]
    pub fn get(&self, id: i32) -> Option<&UnitConditionEntry> {
        self.entries.get(&id)
    }

    /// Whether an entry with `id` exists. upstream: `UnitConditionMgr::Exists`.
    #[must_use]
    pub fn exists(&self, id: i32) -> bool {
        self.entries.contains_key(&id)
    }

    /// How many entries were loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the store holds no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Installs entry `id` from `(variable, operation, value)` slots (unused slots stay
    /// [`UnitCondition::None`]) — the test stand-in for a `unit_condition` row.
    #[cfg(test)]
    pub(crate) fn insert_for_test(&mut self, id: i32, or_logic: bool, slots: &[(i64, i64, i32)]) {
        let mut all = [UnitConditionSlot {
            variable: UnitCondition::None,
            operation: ConditionOperation::None,
            value: 0,
        }; UNIT_CONDITION_SLOTS];
        for (dest, &(variable, operation, value)) in all.iter_mut().zip(slots) {
            dest.variable = UnitCondition::from_raw(variable);
            dest.operation = ConditionOperation::from_raw(operation);
            dest.value = value;
        }
        self.entries.insert(
            id,
            UnitConditionEntry {
                or_logic,
                slots: all,
            },
        );
    }

    /// Whether `unit` satisfies entry `id`. A missing id returns `false` — the same outcome the
    /// reference produces (`Meets` returns false when the id is absent), preserving the spell-list
    /// gate's fail-closed behaviour for unloaded data. upstream: `UnitConditionMgr::Meets`.
    #[must_use]
    pub fn meets(&self, id: i32, unit: &dyn UnitView) -> bool {
        self.entries.get(&id).is_some_and(|entry| entry.meets(unit))
    }

    /// Loads the `unit_condition` table.
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!(
            "SELECT id, flags, \
                    variable_0, variable_1, variable_2, variable_3, \
                    variable_4, variable_5, variable_6, variable_7, \
                    op_0, op_1, op_2, op_3, op_4, op_5, op_6, op_7, \
                    value_0, value_1, value_2, value_3, \
                    value_4, value_5, value_6, value_7 \
             FROM vanilla.unit_condition"
        )
        .fetch_all(pool)
        .await?;
        let mut entries = HashMap::with_capacity(rows.len());
        for row in rows {
            let variables = [
                row.variable_0,
                row.variable_1,
                row.variable_2,
                row.variable_3,
                row.variable_4,
                row.variable_5,
                row.variable_6,
                row.variable_7,
            ];
            let ops = [
                row.op_0, row.op_1, row.op_2, row.op_3, row.op_4, row.op_5, row.op_6, row.op_7,
            ];
            let values = [
                row.value_0,
                row.value_1,
                row.value_2,
                row.value_3,
                row.value_4,
                row.value_5,
                row.value_6,
                row.value_7,
            ];
            let mut slots = [UnitConditionSlot {
                variable: UnitCondition::None,
                operation: ConditionOperation::None,
                value: 0,
            }; UNIT_CONDITION_SLOTS];
            for (slot, ((&variable, &op), &value)) in slots
                .iter_mut()
                .zip(variables.iter().zip(ops.iter()).zip(values.iter()))
            {
                slot.variable = UnitCondition::from_raw(variable);
                slot.operation = ConditionOperation::from_raw(op);
                slot.value = value;
            }
            entries.insert(
                row.id,
                UnitConditionEntry {
                    or_logic: u64::try_from(row.flags).unwrap_or(0) & UNIT_CONDITION_FLAG_OR != 0,
                    slots,
                },
            );
        }
        Ok(Self { entries })
    }
}

// ===========================================================================================
// worldstate_expression — the hex-encoded RPN predicate tree over map worldstate variables.
// upstream: classic/src/game/World/WorldStateExpression.{h,cpp}.
// ===========================================================================================

/// `WorldStateExpressionValueType` — a leaf value kind in the byte stream. upstream:
/// WorldStateExpression.h.
mod wse_value_type {
    pub const CONSTANT: u8 = 1;
    pub const WORLDSTATE: u8 = 2;
    pub const FUNCTION: u8 = 3;
}

/// `WorldStateExpressionOperatorType` — the arithmetic operator joining two leaf values. upstream:
/// WorldStateExpression.h.
mod wse_operator {
    pub const NONE: u8 = 0;
    pub const SUM: u8 = 1;
    pub const SUBTRACTION: u8 = 2;
    pub const MULTIPLICATION: u8 = 3;
    pub const DIVISION: u8 = 4;
    pub const REMAINDER: u8 = 5;
}

/// `WorldStateExpressionFunctions` ids — the function table index. Only the entries whose vanilla
/// lambda returns something other than a bare 0 are named; everything else returns 0. upstream:
/// WorldStateExpression.h / the `WorldStateExpressionFunctions` table.
mod wse_function {
    pub const RANDOM: u32 = 1;
    pub const MONTH: u32 = 2;
    pub const DAY: u32 = 3;
    pub const TIME_OF_DAY: u32 = 4;
    pub const REGION: u32 = 5;
    pub const CLOCK_HOUR: u32 = 6;
    pub const OLD_DIFFICULTY_ID: u32 = 7;
    pub const HOLIDAY_ACTIVE: u32 = 10;
    pub const TIMER_CURRENT_TIME: u32 = 11;
    pub const WEEK_NUMBER: u32 = 12;
    pub const WORLD_STATE_EXPRESSION: u32 = 22;
    pub const MERSENNE_RANDOM: u32 = 33;
    /// One past the highest function id; an id `>= MAX` evaluates to 0. upstream: `WSE_FUNCTION_MAX`.
    pub const MAX: u32 = 38;
}

/// The map-side facts a worldstate expression reads: the generic variable store, the wall-clock
/// fields, holiday state, and a recursion hook for the nested `WORLD_STATE_EXPRESSION` function.
/// Implemented in `world.rs`; the evaluator is pure over this trait so the operator tree can be
/// exercised in tests with a fixed source. upstream: the `Map const*` argument threaded through
/// `EvalSingleValue`/`EvalValue`/`EvalRelOp`.
pub trait WorldStateSource {
    /// The value of generic worldstate variable `id` (0 when unset). upstream:
    /// `Map::GetVariableManager().GetVariable`.
    fn worldstate(&self, id: i32) -> i32;
    /// An inclusive random integer in `[min(a,b), max(a,b)]`. upstream: `WSE_FUNCTION_RANDOM`.
    fn random(&self, a: i32, b: i32) -> i32;
    /// Current month, 1–12. upstream: `WSE_FUNCTION_MONTH` (`tm_mon + 1`).
    fn month(&self) -> i32;
    /// Current day of month (the upstream `tm_mday + 1`). upstream: `WSE_FUNCTION_DAY`.
    fn day(&self) -> i32;
    /// Minutes since local midnight. upstream: `WSE_FUNCTION_TIME_OF_DAY` (`hour*60 + min`).
    fn time_of_day(&self) -> i32;
    /// Clock hour 1–12. upstream: `WSE_FUNCTION_CLOCK_HOUR`.
    fn clock_hour(&self) -> i32;
    /// Seconds since the unix epoch. upstream: `WSE_FUNCTION_TIMER_CURRENT_TIME`.
    fn timer_current_time(&self) -> i32;
    /// The raid week number since the fixed origin. upstream: `WSE_FUNCTION_WEEK_NUMBER`.
    fn week_number(&self) -> i32;
    /// Whether the given `Holidays.dbc` id is currently active. upstream: `WSE_FUNCTION_HOLIDAY_ACTIVE`.
    fn holiday_active(&self, holiday_id: u32) -> bool;
    /// Whether nested worldstate expression `id` is satisfied (for `WORLD_STATE_EXPRESSION`).
    /// upstream: `sObjectMgr.IsWorldStateExpressionSatisfied(arg1, map)`.
    fn expression_satisfied(&self, id: u32) -> bool;
}

/// A forward cursor over the decoded expression bytes. Reads are little-endian, matching upstream's
/// `ByteBuffer`. Past-end reads yield 0 rather than panicking (the upstream buffer would assert; our
/// inputs are validated hex from the db, so over-reads only arise on malformed data — failing soft
/// keeps a bad row inert instead of taking the map task down).
struct ByteCursor<'data> {
    bytes: &'data [u8],
    pos: usize,
}

impl<'data> ByteCursor<'data> {
    fn new(bytes: &'data [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> bool {
        self.pos < self.bytes.len()
    }

    fn read_u8(&mut self) -> u8 {
        let byte = self.bytes.get(self.pos).copied().unwrap_or(0);
        self.pos += 1;
        byte
    }

    fn read_i32(&mut self) -> i32 {
        let mut buf = [0_u8; 4];
        for slot in &mut buf {
            *slot = self.read_u8();
        }
        i32::from_le_bytes(buf)
    }

    fn read_u32(&mut self) -> u32 {
        u32::from_ne_bytes(self.read_i32().to_ne_bytes())
    }
}

/// Evaluates one leaf value (constant, worldstate read, or function). upstream: `EvalSingleValue`.
fn eval_single_value(cursor: &mut ByteCursor, source: &dyn WorldStateSource) -> i32 {
    match cursor.read_u8() {
        wse_value_type::CONSTANT => cursor.read_i32(),
        wse_value_type::WORLDSTATE => {
            let id = cursor.read_i32();
            source.worldstate(id)
        }
        wse_value_type::FUNCTION => {
            let function = cursor.read_u32();
            // Both args are always consumed, even for an out-of-range function. upstream: the
            // recursive EvalSingleValue calls precede the `>= WSE_FUNCTION_MAX` guard.
            let arg1 = eval_single_value(cursor, source);
            let arg2 = eval_single_value(cursor, source);
            eval_function(function, arg1, arg2, source)
        }
        _ => 0,
    }
}

/// Dispatches a worldstate-expression function. Vanilla-inert functions return 0. upstream: the
/// `WorldStateExpressionFunctions` lambda table.
fn eval_function(function: u32, arg1: i32, arg2: i32, source: &dyn WorldStateSource) -> i32 {
    if function >= wse_function::MAX {
        return 0;
    }
    match function {
        wse_function::RANDOM => source.random(arg1, arg2),
        wse_function::MONTH => source.month(),
        wse_function::DAY => source.day(),
        wse_function::TIME_OF_DAY => source.time_of_day(),
        wse_function::REGION => 0x1,
        wse_function::CLOCK_HOUR => source.clock_hour(),
        // `-1`, not `0`: vanilla has no `Difficulty.dbc`, so upstream's body is a commented-out
        // lookup over a fallthrough `return -1`. The distinction is load-bearing — every shipped
        // expression built on this function compares it against a *difficulty enum value*, and `0`
        // is a real one (normal), so returning `0` silently flips those comparisons. Expression 3409
        // (`OLD_DIFFICULTY_ID() == 0`) is exactly that shape.
        wse_function::OLD_DIFFICULTY_ID => -1,
        wse_function::HOLIDAY_ACTIVE => i32::from(source.holiday_active(arg1.unsigned_abs())),
        wse_function::TIMER_CURRENT_TIME => source.timer_current_time(),
        wse_function::WEEK_NUMBER => source.week_number(),
        wse_function::WORLD_STATE_EXPRESSION => {
            i32::from(source.expression_satisfied(arg1.unsigned_abs()))
        }
        // upstream: `mt() % arg1 + 1`, with `arg1 == 1` short-circuiting to 1. Seeded by arg2; a
        // deterministic per-seed draw, so we fold it onto the same `random` source over [1, arg1].
        wse_function::MERSENNE_RANDOM => {
            if arg1 <= 1 {
                1
            } else {
                source.random(1, arg1)
            }
        }
        // Every other id is vanilla-inert (returns 0).
        _ => 0,
    }
}

/// Evaluates a `leftValue (operator rightValue)?` arithmetic value. upstream: `EvalValue`.
fn eval_value(cursor: &mut ByteCursor, source: &dyn WorldStateSource) -> i32 {
    let left = eval_single_value(cursor, source);
    let operator = cursor.read_u8();
    if operator == wse_operator::NONE {
        return left;
    }
    let right = eval_single_value(cursor, source);
    match operator {
        wse_operator::SUM => left.wrapping_add(right),
        wse_operator::SUBTRACTION => left.wrapping_sub(right),
        wse_operator::MULTIPLICATION => left.wrapping_mul(right),
        wse_operator::DIVISION => {
            if right == 0 {
                0
            } else {
                left.wrapping_div(right)
            }
        }
        wse_operator::REMAINDER => {
            if right == 0 {
                0
            } else {
                left.wrapping_rem(right)
            }
        }
        _ => left,
    }
}

/// Evaluates one relational operation: `leftValue (compareOp rightValue)?`. With no compare op the
/// truth is `leftValue != 0`. upstream: `EvalRelOp`.
fn eval_rel_op(cursor: &mut ByteCursor, source: &dyn WorldStateSource) -> bool {
    let left = eval_value(cursor, source);
    let compare = ConditionOperation::from_raw(i64::from(cursor.read_u8()));
    if compare == ConditionOperation::None {
        return left != 0;
    }
    let right = eval_value(cursor, source);
    compare.check(left, right)
}

/// One `worldstate_expression` row: the id and its decoded byte program. upstream:
/// WorldStateExpression.h [`WorldStateExpressionEntry`].
#[derive(Debug, Clone)]
pub struct WorldStateExpressionEntry {
    bytes: Vec<u8>,
}

impl WorldStateExpressionEntry {
    /// Decodes the hex string into bytes. An odd-length or non-hex string yields an empty program
    /// (which evaluates to `false`), keeping a malformed row inert. upstream: `HexToBytes`.
    fn from_hex(hex: &str) -> Self {
        let hex = hex.trim();
        if !hex.len().is_multiple_of(2) {
            return Self { bytes: Vec::new() };
        }
        let raw = hex.as_bytes();
        let mut bytes = Vec::with_capacity(raw.len() / 2);
        for &[hi, lo] in raw.as_chunks::<2>().0 {
            match ((hi as char).to_digit(16), (lo as char).to_digit(16)) {
                (Some(hi), Some(lo)) => bytes.push(u8::try_from(hi * 16 + lo).unwrap_or(0)),
                _ => return Self { bytes: Vec::new() },
            }
        }
        Self { bytes }
    }

    /// Whether this expression is satisfied for `source`. An empty program, or a leading
    /// `enabled == 0` byte, is unsatisfied. upstream: `WorldStateExpressionMgr::Meets`.
    #[must_use]
    pub fn meets(&self, source: &dyn WorldStateSource) -> bool {
        if self.bytes.is_empty() {
            return false;
        }
        let mut cursor = ByteCursor::new(&self.bytes);
        if cursor.read_u8() == 0 {
            return false; // disabled
        }
        let mut result = eval_rel_op(&mut cursor, source);
        let mut logic = ConditionLogic::from_raw(i64::from(cursor.read_u8()));
        while logic != ConditionLogic::None {
            let second = eval_rel_op(&mut cursor, source);
            result = logic.combine(result, second);
            // upstream: stops once there are more bytes after combining, else reads the next logic
            // byte. Ported verbatim (the data is at most two rel-ops in practice).
            if cursor.remaining() {
                break;
            }
            logic = ConditionLogic::from_raw(i64::from(cursor.read_u8()));
        }
        result
    }
}

/// Every `worldstate_expression` entry, keyed by id. Shared read-only across map tasks (held inside
/// the condition engine). upstream: `WorldStateExpressionMgr::m_expressions`.
#[derive(Debug, Default)]
pub struct WorldStateExpressionStore {
    entries: HashMap<i32, WorldStateExpressionEntry>,
}

impl WorldStateExpressionStore {
    /// Whether expression `id` exists. upstream: `WorldStateExpressionMgr::Exists`.
    #[must_use]
    pub fn exists(&self, id: i32) -> bool {
        self.entries.contains_key(&id)
    }

    /// How many expressions were loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the store holds no expressions.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether expression `id` is satisfied for `source`. A missing id returns `false`, matching
    /// the reference. upstream: `WorldStateExpressionMgr::Meets`.
    #[must_use]
    pub fn meets(&self, id: i32, source: &dyn WorldStateSource) -> bool {
        self.entries.get(&id).is_some_and(|expr| expr.meets(source))
    }

    /// Loads the `worldstate_expression` table.
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!("SELECT id, expression FROM vanilla.worldstate_expression")
            .fetch_all(pool)
            .await?;
        let entries = rows
            .into_iter()
            .map(|row| (row.id, WorldStateExpressionEntry::from_hex(&row.expression)))
            .collect();
        Ok(Self { entries })
    }
}

/// A map's generic worldstate variable store: an arbitrary `id -> value` map that map scripts,
/// db-scripts (`SCRIPT_COMMAND_SET_WORLDSTATE`) and content write, that worldstate expressions /
/// `CONDITION_WORLDSTATE` read, and that `.worldstate variables` / `.worldstate set` inspect and
/// edit. Distinct from the AQ/Scourge content state in [`crate::world_state`] — this is the generic
/// store the upstream `WorldStateVariableManager` provides per map (custom ids like
/// `330001`/`330002`). Map-owned, mutated single-threaded; no locking.
///
/// A `BTreeMap`, not a hash map, because upstream's `m_variables` is a `std::map<int32, …>` and
/// `GetVariableList` walks it in id order — the readout's line order is observable.
///
/// upstream: `classic/src/game/World/WorldStateVariableManager`
#[derive(Debug, Default)]
pub struct VariableManager {
    variables: std::collections::BTreeMap<i32, i32>,
}

impl VariableManager {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The value of variable `id`, or `0` if unset. upstream: `WorldStateVariableManager::GetVariable`.
    #[must_use]
    pub fn get(&self, id: i32) -> i32 {
        self.variables.get(&id).copied().unwrap_or(0)
    }

    /// Sets variable `id` to `value`.
    ///
    /// Upstream's early `if (variable.value == value) return;` is not modelled because the only
    /// thing it guards is the client broadcast, and no variable in this store ever broadcasts:
    /// `SetVariable` sends only when the variable's `send` flag is set, the flag is set
    /// exclusively by `SetVariableData`, and in the whole classic tree `SetVariableData` is called
    /// only from `BattleGroundWS`/`AV`/`AB` — while this port's battlegrounds keep their world
    /// states in their own per-battleground structs rather than here. So the gate is false for
    /// every variable this store holds, and a redundant write is observably a no-op either way.
    /// upstream: `WorldStateVariableManager::SetVariable`.
    pub fn set(&mut self, id: i32, value: i32) {
        self.variables.insert(id, value);
    }

    /// Every variable held, in ascending id order (upstream's `std::map` iteration order).
    /// upstream: the `for (auto& data : m_variables)` of `GetVariableList`.
    pub fn iter(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.variables.iter().map(|(&id, &value)| (id, value))
    }

    /// How many variables hold a value.
    #[must_use]
    pub fn len(&self) -> usize {
        self.variables.len()
    }

    /// Whether no variable holds a value.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.variables.is_empty()
    }
}

/// The creature-AI condition subsystem: the three data-driven tables loaded once at world start and
/// shared read-only across every map task. Bundled so the map task threads one handle instead of
/// three. upstream: the `UnitConditionMgr` / `WorldStateExpressionMgr` / `CombatConditionMgr` trio
/// held by `MapDataContainer`.
#[derive(Debug, Default)]
pub struct ConditionEngine {
    /// `unit_condition` entries (candidate/self/target predicates).
    pub unit: UnitConditionStore,
    /// `worldstate_expression` entries (the RPN predicate trees).
    pub worldstate: WorldStateExpressionStore,
    /// `combat_condition` entries (the in-combat spell-list cast gate).
    pub combat: CombatConditionStore,
}

impl ConditionEngine {
    /// Loads all three condition tables.
    ///
    /// # Errors
    /// Returns the database error if any query fails.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        Ok(Self {
            unit: UnitConditionStore::load(pool).await?,
            worldstate: WorldStateExpressionStore::load(pool).await?,
            combat: CombatConditionStore::load(pool).await?,
        })
    }
}

// ===========================================================================================
// combat_condition — the in-combat spell-list cast gate combining a worldstate expression, the
// self/target unit conditions, and friend/enemy population counts.
// upstream: classic/src/game/Globals/CombatCondition.{h,cpp}.
// ===========================================================================================

/// The number of friend/enemy condition pairs a combat condition carries. upstream: the fixed
/// `[2]` arrays in `CombatConditionEntry`.
const COMBAT_CONDITION_PAIR: usize = 2;

/// One friend-or-enemy population clause: up to two `(unit_condition id, op, count)` tests over the
/// number of nearby friends/enemies that satisfy each `unit_condition`, joined by a logic combinator.
/// upstream: the `FriendCondition*` / `EnemyCondition*` fields of `CombatConditionEntry`.
#[derive(Debug, Clone, Copy)]
pub struct PopulationClause {
    /// The two `unit_condition` ids (`0` = unused). Each counts how many nearby units satisfy it.
    pub condition_ids: [i32; COMBAT_CONDITION_PAIR],
    /// The comparison applied to each eligible count against its `count`.
    ops: [ConditionOperation; COMBAT_CONDITION_PAIR],
    /// The RHS count each eligible-count is compared against.
    counts: [u32; COMBAT_CONDITION_PAIR],
    /// How the two comparisons combine (NONE = only the first counts).
    logic: ConditionLogic,
}

impl PopulationClause {
    /// Whether this clause is unused (the first condition id is `0`). upstream: the
    /// `if (entry.FriendConditionId[0])` / `if (entry.EnemyConditionId[0])` guards.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.condition_ids[0] != 0
    }

    /// Whether `eligible` (the count of nearby units satisfying each `condition_ids` entry) passes
    /// this clause. upstream: the `ConditionLogic` switch over `CheckOp(op, eligible, count)`.
    #[must_use]
    pub fn check(&self, eligible: [u32; COMBAT_CONDITION_PAIR]) -> bool {
        let mut results =
            self.ops
                .iter()
                .zip(eligible)
                .zip(self.counts)
                .map(|((op, eligible), count)| {
                    op.check(
                        i32::try_from(eligible).unwrap_or(i32::MAX),
                        i32::try_from(count).unwrap_or(i32::MAX),
                    )
                });
        let first = results.next().unwrap_or(false);
        let second = results.next().unwrap_or(false);
        self.logic.combine(first, second)
    }
}

/// One `combat_condition` row: the worldstate / self / target gates plus the friend & enemy
/// population clauses. upstream: CombatCondition.h [`CombatConditionEntry`].
#[derive(Debug, Clone, Copy)]
pub struct CombatConditionEntry {
    /// A `worldstate_expression` id that must be satisfied (`0` = no gate).
    pub worldstate_expression_id: i32,
    /// A `unit_condition` id the caster itself must satisfy (`0` = no gate).
    pub self_condition_id: i32,
    /// A `unit_condition` id the caster's current target must satisfy (`0` = no gate; also fails if
    /// the caster has no target).
    pub target_condition_id: i32,
    /// The friendly-population clause.
    pub friend: PopulationClause,
    /// The enemy-population clause.
    pub enemy: PopulationClause,
}

/// The outcome of the per-gate checks a caller resolves against the live map, fed to
/// [`CombatConditionEntry::meets`]. Each field mirrors one `if (...) return false;` arm of the
/// upstream `Meets`, so the combination logic stays in this module and testable.
#[derive(Debug, Clone, Copy)]
pub struct CombatGateInputs {
    /// Whether the worldstate-expression gate passed (true when there is no gate).
    pub worldstate_ok: bool,
    /// Whether the self unit-condition gate passed (true when there is no gate).
    pub self_ok: bool,
    /// Whether the target unit-condition gate passed (true when there is no gate).
    pub target_ok: bool,
    /// Eligible friendly counts for the friend clause's two condition ids.
    pub friend_eligible: [u32; COMBAT_CONDITION_PAIR],
    /// Eligible enemy counts for the enemy clause's two condition ids.
    pub enemy_eligible: [u32; COMBAT_CONDITION_PAIR],
}

impl CombatConditionEntry {
    /// Whether this combat condition is met, given the caller-resolved gate outcomes. upstream:
    /// `CombatConditionMgr::Meets` (the `return false` chain, returning true if none fired).
    #[must_use]
    pub fn meets(&self, inputs: &CombatGateInputs) -> bool {
        if !inputs.worldstate_ok || !inputs.self_ok || !inputs.target_ok {
            return false;
        }
        if self.friend.is_active() && !self.friend.check(inputs.friend_eligible) {
            return false;
        }
        if self.enemy.is_active() && !self.enemy.check(inputs.enemy_eligible) {
            return false;
        }
        true
    }
}

/// Every `combat_condition` entry, keyed by id. Shared read-only across map tasks (held inside the
/// condition engine). upstream: `CombatConditionMgr::m_combatConditions`.
#[derive(Debug, Default)]
pub struct CombatConditionStore {
    entries: HashMap<i32, CombatConditionEntry>,
}

impl CombatConditionStore {
    /// The entry for `id`, if loaded.
    #[must_use]
    pub fn get(&self, id: i32) -> Option<&CombatConditionEntry> {
        self.entries.get(&id)
    }

    /// Installs entry `id` with only a friendly-population clause: at least `count` friendly units
    /// meeting `unit_condition` (`ConditionOperation::GreaterThanOrEqualTo`) — the test stand-in
    /// for a `combat_condition` row.
    #[cfg(test)]
    pub(crate) fn insert_friend_count_for_test(
        &mut self,
        id: i32,
        unit_condition: i32,
        count: u32,
    ) {
        /// `ConditionOperation::GreaterThanOrEqualTo`.
        const AT_LEAST: i64 = 6;
        let unused = PopulationClause {
            condition_ids: [0, 0],
            ops: [ConditionOperation::None; COMBAT_CONDITION_PAIR],
            counts: [0, 0],
            logic: ConditionLogic::from_raw(0),
        };
        self.entries.insert(
            id,
            CombatConditionEntry {
                worldstate_expression_id: 0,
                self_condition_id: 0,
                target_condition_id: 0,
                friend: PopulationClause {
                    condition_ids: [unit_condition, 0],
                    ops: [
                        ConditionOperation::from_raw(AT_LEAST),
                        ConditionOperation::None,
                    ],
                    counts: [count, 0],
                    logic: ConditionLogic::from_raw(0),
                },
                enemy: unused,
            },
        );
    }

    /// Installs entry `id` with only a target gate: the caster's current target must satisfy
    /// `unit_condition` — the test stand-in for a `combat_condition` row with a
    /// `TargetConditionId`.
    #[cfg(test)]
    pub(crate) fn insert_target_gate_for_test(&mut self, id: i32, unit_condition: i32) {
        let unused = PopulationClause {
            condition_ids: [0, 0],
            ops: [ConditionOperation::None; COMBAT_CONDITION_PAIR],
            counts: [0, 0],
            logic: ConditionLogic::from_raw(0),
        };
        self.entries.insert(
            id,
            CombatConditionEntry {
                worldstate_expression_id: 0,
                self_condition_id: 0,
                target_condition_id: unit_condition,
                friend: unused,
                enemy: unused,
            },
        );
    }

    /// How many entries were loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the store holds no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Loads the `combat_condition` table.
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!(
            "SELECT id, worldstateexpressionid, selfconditionid, targetconditionid, \
                    friendconditionlogic, enemyconditionlogic, \
                    friendconditionid_0, friendconditionid_1, \
                    friendconditionop_0, friendconditionop_1, \
                    friendconditioncount_0, friendconditioncount_1, \
                    enemyconditionid_0, enemyconditionid_1, \
                    enemyconditionop_0, enemyconditionop_1, \
                    enemyconditioncount_0, enemyconditioncount_1 \
             FROM vanilla.combat_condition"
        )
        .fetch_all(pool)
        .await?;
        let entries = rows
            .into_iter()
            .map(|row| {
                let entry = CombatConditionEntry {
                    worldstate_expression_id: row.worldstateexpressionid,
                    self_condition_id: row.selfconditionid,
                    target_condition_id: row.targetconditionid,
                    friend: PopulationClause {
                        condition_ids: [row.friendconditionid_0, row.friendconditionid_1],
                        ops: [
                            ConditionOperation::from_raw(i64::from(row.friendconditionop_0)),
                            ConditionOperation::from_raw(i64::from(row.friendconditionop_1)),
                        ],
                        counts: [
                            row.friendconditioncount_0.unsigned_abs(),
                            row.friendconditioncount_1.unsigned_abs(),
                        ],
                        logic: ConditionLogic::from_raw(i64::from(row.friendconditionlogic)),
                    },
                    enemy: PopulationClause {
                        condition_ids: [row.enemyconditionid_0, row.enemyconditionid_1],
                        ops: [
                            ConditionOperation::from_raw(i64::from(row.enemyconditionop_0)),
                            ConditionOperation::from_raw(i64::from(row.enemyconditionop_1)),
                        ],
                        counts: [
                            row.enemyconditioncount_0.unsigned_abs(),
                            row.enemyconditioncount_1.unsigned_abs(),
                        ],
                        logic: ConditionLogic::from_raw(i64::from(row.enemyconditionlogic)),
                    },
                };
                (row.id, entry)
            })
            .collect();
        Ok(Self { entries })
    }
}

/// The reputation rank for a total standing (base + earned).
/// upstream: `ReputationMgr::ReputationToRank` (0 hated … 7 exalted).
#[must_use]
pub fn reputation_rank(standing: i32) -> u8 {
    const THRESHOLDS: [i32; 7] = [-6000, -3000, 0, 3000, 9000, 21000, 42000];
    let mut rank = 0_u8;
    for &threshold in &THRESHOLDS {
        if standing >= threshold {
            rank += 1;
        }
    }
    rank
}

/// The comparison operator shared by `unit_condition`, `combat_condition`, the worldstate
/// expression rel-op, and `CONDITION_WORLDSTATE`. upstream: Conditions.h [`ConditionOperation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConditionOperation {
    /// No comparison — `CheckOp` returns true for this and any out-of-range raw value.
    None,
    /// `==`
    EqualTo,
    /// `!=`
    NotEqualTo,
    /// `<`
    LessThan,
    /// `<=`
    LessThanOrEqualTo,
    /// `>`
    GreaterThan,
    /// `>=`
    GreaterThanOrEqualTo,
}

impl ConditionOperation {
    /// Decodes a raw db/byte operation, mapping `NONE`/unknown to [`Self::None`] (the upstream
    /// load clamps invalid ops to 0, and `CheckOp`'s default arm returns true). upstream: the
    /// `ConditionOperation(op)` cast.
    #[must_use]
    pub fn from_raw(raw: i64) -> Self {
        match raw {
            1 => Self::EqualTo,
            2 => Self::NotEqualTo,
            3 => Self::LessThan,
            4 => Self::LessThanOrEqualTo,
            5 => Self::GreaterThan,
            6 => Self::GreaterThanOrEqualTo,
            _ => Self::None,
        }
    }

    /// Applies the operator. [`Self::None`] returns `true`, matching the upstream default arm.
    /// upstream: `ConditionEntry::CheckOp`.
    #[must_use]
    pub fn check(self, value: i32, operand: i32) -> bool {
        match self {
            Self::EqualTo => value == operand,
            Self::NotEqualTo => value != operand,
            Self::LessThan => value < operand,
            Self::LessThanOrEqualTo => value <= operand,
            Self::GreaterThan => value > operand,
            Self::GreaterThanOrEqualTo => value >= operand,
            Self::None => true,
        }
    }
}

/// Boolean combinator over two condition results, shared by `combat_condition`'s friend/enemy
/// pairs and the worldstate expression's rel-op chain. upstream: Conditions.h [`ConditionLogic`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConditionLogic {
    /// Only the first result counts.
    None,
    /// Both must hold.
    And,
    /// Either may hold.
    Or,
    /// The results must differ.
    Xor,
}

impl ConditionLogic {
    /// Decodes a raw logic value; unknown values map to [`Self::None`] (the only legal default).
    #[must_use]
    pub fn from_raw(raw: i64) -> Self {
        match raw {
            1 => Self::And,
            2 => Self::Or,
            3 => Self::Xor,
            _ => Self::None,
        }
    }

    /// Combines two results under this logic. [`Self::None`] yields `first` unchanged.
    #[must_use]
    pub fn combine(self, first: bool, second: bool) -> bool {
        match self {
            Self::And => first && second,
            Self::Or => first || second,
            Self::Xor => first != second,
            Self::None => first,
        }
    }
}

/// The skill value the `conditions` skill gates compare against: the trained rank plus the
/// **permanent** bonus (`SPELL_AURA_MOD_SKILL_TALENT`, e.g. the gnome Engineering Specialization
/// +15), clamped at zero. The **temporary** bonus (`SPELL_AURA_MOD_SKILL`) is deliberately
/// excluded — that is exactly what separates `GetSkillValueBase` from `GetSkillValue`, and both
/// `CONDITION_SKILL` and `CONDITION_SKILL_BELOW` read the former.
///
/// upstream: classic/src/game/Entities/Player.h [`Player::GetSkillValueBase`]
/// (`GetSkill(id, /*bonusPerm*/ true, /*bonusTemp*/ false)`)
fn skill_value_base(rank: &crate::entities::SkillRank) -> u16 {
    rank.base_value()
}

/// Logs each unported condition kind once per process, not per evaluation. Kinds span
/// `-3..=43`, so `kind + 3` indexes a single atomic bitmask.
fn log_unported(kind: i16) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEEN: AtomicU64 = AtomicU64::new(0);
    let bit = 1_u64 << (kind + 3).clamp(0, 63);
    if SEEN.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        tracing::warn!(kind, "condition kind not ported; treating as unsatisfied");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(rows: &[(u32, i16, i32, i32, i16)]) -> ConditionStore {
        ConditionStore {
            conditions: rows
                .iter()
                .map(|&(entry, kind, value1, value2, flags)| {
                    (
                        entry,
                        Condition {
                            kind,
                            value1,
                            value2,
                            value3: 0,
                            value4: 0,
                            reversed: flags & CONDITION_FLAG_REVERSE_RESULT != 0,
                            swap_targets: flags & CONDITION_FLAG_SWAP_TARGETS != 0,
                        },
                    )
                })
                .collect(),
        }
    }

    fn context<'ctx>(
        player: &'ctx Player,
        events: &'ctx HashSet<u16>,
        quest_store: &'ctx QuestStore,
    ) -> ConditionContext<'ctx> {
        ConditionContext {
            player,
            auras: &[],
            active_events: events,
            quest_store,
            reputation_rank: &|_| 3,
            faction_base_standing: &|_| 0,
            pvp_rank: 0,
            area_flags: &|_| None,
            has_ad_commission_aura: false,
            learnable_ability: &|_, _| false,
            active_holiday: &|_| false,
            completed_encounter: &|_, _| false,
            instance_condition: &|_| false,
            worldstate_value: &|_| 0,
            source_last_waypoint: 0,
            creature_in_range: &|_, _| false,
            player_area: 0,
            source: None,
            world_script: &|_, _| false,
        }
    }

    fn make_player() -> Player {
        let mut player = Player::test_dummy();
        player.race = 5; // undead
        player.class = 4; // rogue
        player.level = 6;
        player
    }

    /// `CONDITION_AURA`'s `value2` is the EFFECT INDEX the aura must sit on, not a spare operand:
    /// upstream is `target->HasAura(m_value1, SpellEffectIndex(m_value2))`. The one 1.12 row that
    /// uses a non-zero index is 1399 (spell 30238 Lordaeron's Blessing, index 1).
    ///
    /// PIN — green on arrival is impossible to show here: honouring the index changed the shape of
    /// `ConditionContext::auras` from a spell-id list to `(spell, effect index)` pairs, so a test
    /// of the old behaviour cannot be written against the new type. Mutation-checked instead: drop
    /// the `index == value2` half of the arm and only this test fails.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Meets` `CONDITION_AURA` (:182)
    #[test]
    fn aura_conditions_match_the_effect_index_as_well_as_the_spell() {
        // Arrange — "has spell 30238's aura at effect index 1".
        let store = store(&[(1, 1, 30238, 1, 0)]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());

        // Act + Assert — the same spell applied at another index does not satisfy it.
        let mut ctx = context(&player, &events, &quests);
        let index_zero = [(30238_u32, 0_u8)];
        ctx.auras = &index_zero;
        assert!(
            !store.satisfied(1, &ctx),
            "an aura at effect index 0 is not one at index 1"
        );
        let index_one = [(30238_u32, 1_u8)];
        ctx.auras = &index_one;
        assert!(store.satisfied(1, &ctx));
    }

    /// `CONDITION_OR` / `CONDITION_AND` carry optional THIRD and FOURTH condition ids in
    /// `value3` / `value4`: OR also succeeds on either, AND also requires both when non-zero.
    /// Quest 2764 Galvan's Finest Pupil gates on cond 3823 = AND(3822, 3821, value3 = 3820), and
    /// the Scourgestone repeatables on cond 143 = OR(5401, 5405, value3 = 5503).
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Meets` `CONDITION_OR` /
    /// `CONDITION_AND`
    #[test]
    fn and_or_conditions_honour_their_optional_third_and_fourth_parts() {
        // Arrange — 1 always holds (CONDITION_NONE), 2 never does (NOT 1).
        let mut store = store(&[(1, 0, 0, 0, 0), (2, -3, 1, 0, 0)]);
        let mut combinator = |entry: u32, kind: i16, operands: [i32; 4]| {
            store.conditions.insert(
                entry,
                Condition {
                    kind,
                    value1: operands[0],
                    value2: operands[1],
                    value3: operands[2],
                    value4: operands[3],
                    reversed: false,
                    swap_targets: false,
                },
            );
        };
        combinator(10, -2, [2, 2, 1, 0]); // OR(false, false, true)
        combinator(11, -2, [2, 2, 0, 1]); // OR(false, false, -, true)
        combinator(12, -2, [2, 2, 2, 2]); // OR(false x4)
        combinator(20, -1, [1, 1, 2, 0]); // AND(true, true, false)
        combinator(21, -1, [1, 1, 0, 2]); // AND(true, true, -, false)
        combinator(22, -1, [1, 1, 1, 1]); // AND(true x4)
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let ctx = context(&player, &events, &quests);
        let worldstate = |_: i32| 0;
        let playerless = PlayerlessContext::without_target(&worldstate, &events, &|_, _| false);

        // Act + Assert — the player path and the player-less path agree.
        for (id, expected) in [
            (10, true),
            (11, true),
            (12, false),
            (20, false),
            (21, false),
            (22, true),
        ] {
            assert_eq!(store.satisfied(id, &ctx), expected, "condition {id}");
            assert_eq!(
                store.satisfied_without_player(id, &playerless),
                expected,
                "condition {id} without a player"
            );
        }
    }

    /// A creature-shaped condition source for the source-side tests.
    fn creature_source(
        gender: u8,
        (zone, area): (u32, u32),
        auras: &[(u32, u8)],
    ) -> ConditionSource<'_> {
        ConditionSource {
            kind: SourceKind::Creature,
            gender,
            level: 30,
            race: 0,
            class: 1,
            zone,
            area,
            auras,
            creature_in_range: &|_, _| false,
            as_target: None,
        }
    }

    /// `CONDITION_AREAID` matches `value1` against the searcher's zone OR its subarea. Quest 215
    /// Jungle Secrets' requiredcondition 1900 is "NOT in area 99" — Rebel Camp, a subarea of
    /// Stranglethorn (33) — and gossip option 1297/3 is shown "in area 2102" (Thunderbrew
    /// Distillery, inside Dun Morogh). The searcher is the SOURCE when there is one (the NPC
    /// whose gossip it is), else the player.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Evaluate`
    /// `case CONDITION_AREAID` (:194-200)
    #[test]
    fn area_id_conditions_match_the_subarea_as_well_as_the_zone() {
        // Arrange — 1 = NOT in area 99, 2 = in area 33, 3 = in area 2102.
        let store = store(&[(1, 4, 99, 1, 0), (2, 4, 33, 0, 0), (3, 4, 2102, 0, 0)]);
        let mut player = make_player();
        player.position.zone = 33;
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let mut ctx = context(&player, &events, &quests);
        ctx.player_area = 99;

        // Act + Assert — standing in Rebel Camp.
        assert!(!store.satisfied(1, &ctx), "Rebel Camp is area 99");
        assert!(store.satisfied(2, &ctx), "the zone still matches");

        // The innkeeper in the Distillery is the searcher, not the player.
        ctx.source = Some(creature_source(0, (1, 2102), &[]));
        assert!(store.satisfied(3, &ctx), "the source stands in area 2102");
        assert!(store.satisfied(1, &ctx), "and not in area 99");
    }

    /// `CONDITION_ITEM` is `HasItemCount(v1, v2)` with the default `inBankAlso = false`: an item
    /// parked in the bank does not count, one in an equipped bag does. `CONDITION_ITEM_WITH_BANK`
    /// (23) counts the bank too. The Gnomeregan punchograph options (cond 1, item 9279) hinge on
    /// it.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `case CONDITION_ITEM` (:186-189) /
    /// `case CONDITION_ITEM_WITH_BANK`; Player.cpp `Player::HasItemCount` (:8459-8499)
    #[test]
    fn item_conditions_count_the_bank_only_with_bank() {
        // Arrange — one White Punch Card in a core bank slot and one in a bank bag.
        let store = store(&[(1, 2, 9279, 1, 0), (2, 23, 9279, 1, 0), (3, 2, 9279, 2, 0)]);
        let mut player = make_player();
        let mut banked = crate::entities::OwnedItem::test_dummy(9279);
        banked.slot = 40;
        let mut in_bank_bag = crate::entities::OwnedItem::test_dummy(9280);
        in_bank_bag.entry = 9279;
        in_bank_bag.bag = 63;
        in_bank_bag.slot = 0;
        player.items.extend([banked, in_bank_bag]);
        let (events, quests) = (HashSet::new(), QuestStore::default());

        // Act + Assert — only banked.
        assert!(
            !store.satisfied(1, &context(&player, &events, &quests)),
            "a banked item does not satisfy CONDITION_ITEM"
        );
        assert!(store.satisfied(2, &context(&player, &events, &quests)));

        // One carried in an equipped bag counts.
        let mut carried = crate::entities::OwnedItem::test_dummy(9281);
        carried.entry = 9279;
        carried.bag = 19;
        carried.slot = 3;
        player.items.push(carried);
        assert!(store.satisfied(1, &context(&player, &events, &quests)));
        assert!(
            !store.satisfied(3, &context(&player, &events, &quests)),
            "two are wanted, one is carried"
        );
    }

    /// `CONDITION_FLAG_SWAP_TARGETS` (0x2) evaluates the row with source and target exchanged, so
    /// the Love is in the Air guards' 532 "NPC Gender: Female" reads the GUARD, and 509 "Source of
    /// Condition Has Aura 27741" reads the guard's auras. Nested in an AND (541 = event AND NOT
    /// player aura AND 532), the sibling rows stay on the player. A player-only kind under the
    /// swap fails: its target is now the NPC.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Meets` (:114-115)
    #[test]
    fn swap_targets_evaluates_target_side_kinds_on_the_source() {
        // Arrange — the player is a male level-6 undead rogue; the guard is female with 27741.
        let store = store(&[
            (532, 35, 1, 0, 2),
            (533, 35, 0, 0, 2),
            (509, 1, 27741, 0, 2),
            (10, 1, 27741, 0, 0),
            (11, 15, 6, 0, 2),
            (12, 15, 30, 0, 2),
            (13, 6, 67, 0, 2),
            (541, -1, 10, 532, 0),
        ]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let guard_auras = [(27741_u32, 0_u8)];
        let mut ctx = context(&player, &events, &quests);
        ctx.source = Some(creature_source(1, (1519, 1519), &guard_auras));

        // Act + Assert.
        assert!(store.satisfied(532, &ctx), "the guard is female");
        assert!(
            !store.satisfied(533, &ctx),
            "the player's gender is not read"
        );
        assert!(store.satisfied(509, &ctx), "the guard carries 27741");
        assert!(!store.satisfied(10, &ctx), "the player does not");
        assert!(!store.satisfied(11, &ctx), "the guard is not level 6");
        assert!(store.satisfied(12, &ctx), "the guard is level 30");
        assert!(
            !store.satisfied(13, &ctx),
            "a player-only kind has no player target once swapped"
        );
        assert!(
            !store.satisfied(541, &ctx),
            "the AND's unswapped aura child stays on the player"
        );

        // With no source at all the swapped target is null and the unit kinds fail.
        ctx.source = None;
        assert!(!store.satisfied(532, &ctx));
    }

    /// A swapped player-only kind whose new target is a PLAYER — the source of a player-to-player
    /// condition, or the asking player himself — is evaluated on that player, not refused:
    /// `CheckParamRequirements` only refuses a target that is no player. A creature source still
    /// fails it.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Meets` (the swap, then
    /// `CheckParamRequirements`'s `CONDITION_REQ_TARGET_PLAYER`)
    #[test]
    fn a_swapped_player_only_kind_reads_a_player_source() {
        // Arrange — 1 = (swapped) quest 100 rewarded; 2 = the same, unswapped.
        let store = store(&[(1, 8, 100, 0, 2), (2, 8, 100, 0, 0)]);
        let asker = make_player();
        let mut other = make_player();
        other.completed_quests.insert(100);
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let mut other_ctx = context(&other, &events, &quests);
        other_ctx.source = Some(player_source(&asker, None));
        let mut ctx = context(&asker, &events, &quests);
        ctx.source = Some(player_source(&other, Some(&other_ctx)));

        // Act + Assert.
        assert!(store.satisfied(1, &ctx), "the swapped target rewarded 100");
        assert!(!store.satisfied(2, &ctx), "the asking player did not");

        // A creature source is no player target.
        ctx.source = Some(creature_source(0, (1, 1), &[]));
        assert!(!store.satisfied(1, &ctx));
    }

    /// A condition whose SOURCE is a player and whose TARGET is not (a dbscript started by a player
    /// on a creature) is evaluated with the pair as given: an unswapped player-only kind fails on
    /// the creature target, a swapped one reads the player, and a unit kind reads the creature.
    ///
    /// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `ScriptAction::ExecuteDbscriptCommand`
    /// (`IsConditionSatisfied(condition_id, pTarget, m_map, pSource, ...)`)
    #[test]
    fn a_player_source_with_a_creature_target_reads_each_side() {
        // Arrange — 1 = (swapped) quest 100 rewarded; 2 = unswapped; 3 = target level 30.
        let store = store(&[(1, 8, 100, 0, 2), (2, 8, 100, 0, 0), (3, 15, 30, 0, 0)]);
        let mut source = make_player();
        source.completed_quests.insert(100);
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let mut ctx = context(&source, &events, &quests);
        ctx.source = Some(creature_source(0, (1, 1), &[]));

        // Act + Assert.
        assert!(store.satisfied_with_player_as_source(1, &ctx));
        assert!(!store.satisfied_with_player_as_source(2, &ctx));
        assert!(store.satisfied_with_player_as_source(3, &ctx));
    }

    /// A player-shaped condition source, `as_target` its own context.
    fn player_source<'ctx>(
        player: &'ctx Player,
        as_target: Option<&'ctx ConditionContext<'ctx>>,
    ) -> ConditionSource<'ctx> {
        ConditionSource {
            kind: SourceKind::Player,
            gender: player.gender,
            level: player.level,
            race: player.race,
            class: player.class,
            zone: player.position.zone,
            area: player.area_update_id,
            auras: &[],
            creature_in_range: &|_, _| false,
            as_target,
        }
    }

    /// `CONDITION_WORLD_SCRIPT` (40) asks the world state about `(value1, value2)` — the War
    /// Effort "All Copper Bars Collected" texts and the Scourge Invasion "Under Attack" ones —
    /// on the player path and, being `CONDITION_REQ_NONE`, on the player-less one too.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `case CONDITION_WORLD_SCRIPT` (:490-493)
    #[test]
    fn world_script_conditions_ask_the_world_state() {
        // Arrange — 2045 "All Copper Bars Collected", 2037 "Days Left = 0" (reversed here).
        let store = store(&[(2045, 40, 1997, 0, 0), (2037, 40, 2113, 0, 1)]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let world_script = |id: u32, state: u32| id == 1997 && state == 0;
        let mut ctx = context(&player, &events, &quests);
        ctx.world_script = &world_script;
        let worldstate = |_: i32| 0;
        let playerless = PlayerlessContext::without_target(&worldstate, &events, &world_script);

        // Act + Assert.
        assert!(store.satisfied(2045, &ctx));
        assert!(
            store.satisfied(2037, &ctx),
            "2113 is not in state 0, reversed"
        );
        assert!(store.satisfied_without_player(2045, &playerless));
        assert!(store.satisfied_without_player(2037, &playerless));
    }

    #[test]
    fn race_class_mask_gates_by_class() {
        // Arrange: rogue classmask is 1 << 3.
        let store = store(&[(1, 14, 0, 8, 0), (2, 14, 0, 128, 0)]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());

        // Act + Assert: rogue mask passes, mage mask does not.
        assert!(store.satisfied(1, &context(&player, &events, &quests)));
        assert!(!store.satisfied(2, &context(&player, &events, &quests)));
    }

    #[test]
    fn and_combinator_recurses_and_reverse_flag_negates() {
        // Arrange: 3 = (level >= 5) AND (team horde); 4 = the same but reversed.
        let store = store(&[
            (1, 15, 5, 1, 0),
            (2, 6, 67, 0, 0),
            (3, -1, 1, 2, 0),
            (4, -1, 1, 2, 1),
        ]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());

        // Act + Assert.
        assert!(store.satisfied(3, &context(&player, &events, &quests)));
        assert!(!store.satisfied(4, &context(&player, &events, &quests)));
    }

    #[test]
    fn quest_taken_distinguishes_progress_states() {
        // Arrange: quest 7 sits incomplete in the log.
        let store = store(&[(1, 9, 7, 0, 0), (2, 9, 7, 1, 0), (3, 9, 7, 2, 0)]);
        let mut player = make_player();
        player.quest_log.push(crate::entities::QuestSlot {
            quest: 7,
            status: quests::status::INCOMPLETE,
            counts: [0; 4],
            explored: false,
            fail_at: 0,
        });
        let (events, quests) = (HashSet::new(), QuestStore::default());

        // Act + Assert: any-state and incomplete hold, completed does not.
        assert!(store.satisfied(1, &context(&player, &events, &quests)));
        assert!(store.satisfied(2, &context(&player, &events, &quests)));
        assert!(!store.satisfied(3, &context(&player, &events, &quests)));
    }

    #[test]
    fn unported_kind_fails_closed() {
        // Arrange: reputation rank min is not ported.
        let store = store(&[(1, 5, 87, 4, 0)]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());

        // Act + Assert.
        assert!(!store.satisfied(1, &context(&player, &events, &quests)));
    }

    /// `CONDITION_CREATURE_IN_RANGE` hands `value1` (creature entry) and `value2` (radius, yards)
    /// straight to the map search, on BOTH evaluation paths — the player one and the
    /// player-less one a `dbscripts_on_creature_movement` row lands in. The playerless path is the
    /// one that matters for the shipped data: all six classic rows are reached from creature
    /// movement scripts, where the condition target is the walking creature, not a player.
    ///
    /// Row 4000 ("Winterfall Ambusher in Range") also carries `CONDITION_FLAG_REVERSE_RESULT`, so
    /// the reverse flag over kind 37 is pinned here too.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Evaluate`
    /// `case CONDITION_CREATURE_IN_RANGE` (:299-308) + `ConditionEntry::Meets`' flag handling
    #[test]
    fn creature_in_range_passes_the_entry_and_radius_to_the_map_search() {
        // Arrange: 1 = "creature 14372 within 20y", 2 = the same reversed (the real row 4000).
        let store = store(&[(1, 37, 14372, 20, 0), (2, 37, 14372, 20, 1)]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let asked = std::cell::RefCell::new(Vec::new());
        let search = |entry: u32, range: u32| {
            asked.borrow_mut().push((entry, range));
            entry == 14372 && range == 20
        };

        // Act + Assert: the player path.
        let mut ctx = context(&player, &events, &quests);
        ctx.creature_in_range = &search;
        assert!(store.satisfied(1, &ctx));
        assert!(!store.satisfied(2, &ctx), "the reverse flag negates it");

        // Act + Assert: the player-less path, which is where the shipped rows are evaluated.
        let playerless = PlayerlessContext {
            worldstate_value: &|_| 0,
            active_events: &events,
            creature_in_range: &search,
            source_creature_in_range: &|_, _| false,
            world_script: &|_, _| false,
        };
        assert!(store.satisfied_without_player(1, &playerless));
        assert!(!store.satisfied_without_player(2, &playerless));

        // And a caller with no target world object cannot answer it at all — upstream's
        // `CONDITION_REQ_TARGET_WORLDOBJECT` refusal in `CheckParamRequirements`.
        let worldstate = |_: i32| 0;
        assert!(!store.satisfied_without_player(
            1,
            &PlayerlessContext::without_target(&worldstate, &events, &|_, _| false)
        ));

        assert_eq!(
            asked.into_inner(),
            vec![(14372, 20); 4],
            "every call forwards value1 as the entry and value2 as the radius"
        );
    }

    /// `ConditionEntry::IsValid`'s `CONDITION_CREATURE_IN_RANGE` arm: the row is dropped when
    /// `value1` names no `creature_template`, or when `value2` is zero. A dropped row is absent
    /// from the store, so anything naming it reads as unsatisfied.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::IsValid`
    /// `case CONDITION_CREATURE_IN_RANGE` (:898-910)
    #[test]
    fn creature_in_range_rows_need_a_real_creature_and_a_non_zero_range() {
        // Arrange: only entry 14372 exists.
        let stores = ValidationStores {
            encounter_maps: HashMap::new(),
            creature_entries: HashSet::from([14372]),
        };

        // Act + Assert.
        assert!(condition_is_valid(
            CREATURE_IN_RANGE_CONDITION,
            14372,
            20,
            &stores
        ));
        assert!(
            !condition_is_valid(CREATURE_IN_RANGE_CONDITION, 14373, 20, &stores),
            "an unknown creature entry drops the row"
        );
        assert!(
            !condition_is_valid(CREATURE_IN_RANGE_CONDITION, 14372, 0, &stores),
            "a zero range drops the row"
        );
    }

    #[test]
    fn pvp_rank_gates_between_min_and_max() {
        // Arrange: 1 = honor rank within [4, 8]. upstream: rank >= value1 && rank <= value2.
        let store = store(&[(1, 11, 4, 8, 0)]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let rep = |_: u32| 3u8;
        let ctx_rank = |rank: u8| ConditionContext {
            player: &player,
            auras: &[],
            active_events: &events,
            quest_store: &quests,
            reputation_rank: &rep,
            faction_base_standing: &|_| 0,
            pvp_rank: rank,
            area_flags: &|_| None,
            has_ad_commission_aura: false,
            learnable_ability: &|_, _| false,
            active_holiday: &|_| false,
            completed_encounter: &|_, _| false,
            instance_condition: &|_| false,
            worldstate_value: &|_| 0,
            source_last_waypoint: 0,
            creature_in_range: &|_, _| false,
            player_area: 0,
            source: None,
            world_script: &|_, _| false,
        };

        // Act + Assert.
        assert!(!store.satisfied(1, &ctx_rank(3)), "below the min rank");
        assert!(store.satisfied(1, &ctx_rank(4)), "at the min rank");
        assert!(store.satisfied(1, &ctx_rank(8)), "at the max rank");
        assert!(!store.satisfied(1, &ctx_rank(9)), "above the max rank");
    }

    #[test]
    fn area_flag_requires_present_and_forbidden_absent() {
        // Arrange: 1 = the area must carry 0x4 and must not carry 0x10.
        let store = store(&[(1, 13, 0x4, 0x10, 0)]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let satisfied_with = |flags: u16| {
            let lookup = move |_: u32| Some(flags);
            let mut ctx = context(&player, &events, &quests);
            ctx.area_flags = &lookup;
            store.satisfied(1, &ctx)
        };

        // Act + Assert.
        assert!(satisfied_with(0x4), "required present, forbidden absent");
        assert!(!satisfied_with(0x1), "required flag absent");
        assert!(!satisfied_with(0x4 | 0x10), "forbidden flag present");
    }

    /// `CONDITION_AREA_FLAG` reads the flags of its searcher's SUBAREA — `searcher->GetAreaId()`,
    /// the source when there is one, else the target — not the zone: standing in a sanctuary
    /// subarea of a contested zone carries the subarea's own flags. An area id with no
    /// `AreaTable` row fails even a row that asks for no flags at all.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp `ConditionEntry::Evaluate`
    /// `case CONDITION_AREA_FLAG` (:249-258)
    #[test]
    fn area_flag_reads_the_searchers_subarea() {
        // Arrange — 1 = the area must carry 0x4; 2 = any known area. Zone 33 carries no flags,
        // its subarea 99 carries 0x4, and area 5000 is no AreaTable row.
        let store = store(&[(1, 13, 0x4, 0, 0), (2, 13, 0, 0, 0)]);
        let mut player = make_player();
        player.position.zone = 33;
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let lookup = |area: u32| match area {
            33 => Some(0),
            99 => Some(0x4),
            _ => None,
        };
        let mut ctx = context(&player, &events, &quests);
        ctx.area_flags = &lookup;
        ctx.player_area = 99;

        // Act + Assert — the player searches from his subarea.
        assert!(store.satisfied(1, &ctx), "subarea 99 carries the flag");

        // A source standing in the zone's flagless part is the searcher instead.
        ctx.source = Some(creature_source(0, (99, 33), &[]));
        assert!(!store.satisfied(1, &ctx), "the source's area 33 lacks it");

        // An unknown area id finds no AreaTable entry and fails outright.
        ctx.source = Some(creature_source(0, (33, 5000), &[]));
        assert!(!store.satisfied(2, &ctx), "no AreaTable row");
    }

    #[test]
    fn learnable_ability_delegates_to_the_context_closure() {
        // Arrange: 1 = can the player still learn spell 1234? The learnability math lives in the
        // caller; this checks the condition arm dispatches to the closure and passes its result.
        let store = store(&[(1, 28, 1234, 0, 0)]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let rep = |_: u32| 3u8;
        let ctx = |learn: &dyn Fn(u32, i32) -> bool| {
            store.satisfied(
                1,
                &ConditionContext {
                    player: &player,
                    auras: &[],
                    active_events: &events,
                    quest_store: &quests,
                    reputation_rank: &rep,
                    faction_base_standing: &|_| 0,
                    pvp_rank: 0,
                    area_flags: &|_| None,
                    has_ad_commission_aura: false,
                    learnable_ability: learn,
                    active_holiday: &|_| false,
                    completed_encounter: &|_, _| false,
                    instance_condition: &|_| false,
                    worldstate_value: &|_| 0,
                    source_last_waypoint: 0,
                    creature_in_range: &|_, _| false,
                    player_area: 0,
                    source: None,
                    world_script: &|_, _| false,
                },
            )
        };

        // Act + Assert.
        assert!(
            ctx(&|spell, _| spell == 1234),
            "the closure approving satisfies the condition"
        );
        assert!(
            !ctx(&|_, _| false),
            "the closure declining fails the condition"
        );
    }

    /// `CONDITION_SKILL` / `CONDITION_SKILL_BELOW` compare `GetSkillValueBase` —
    /// `GetSkill(id, /*bonusPerm*/ true, /*bonusTemp*/ false)`, i.e. the trained value plus the
    /// **permanent** bonus only. A temporary bonus (`SPELL_AURA_MOD_SKILL`) must NOT count; a
    /// permanent one (`SPELL_AURA_MOD_SKILL_TALENT`, e.g. the gnome "Engineering Specialization"
    /// +15) must. Live data: `conditions` entry 10997 is `(type 7, skill 202 Engineering, 225)`.
    ///
    /// upstream: classic/src/game/Globals/Conditions.cpp [`ConditionEntry::Meets`] cases
    /// `CONDITION_SKILL` / `CONDITION_SKILL_BELOW`; Player.h [`Player::GetSkillValueBase`]
    #[test]
    fn skill_conditions_count_the_permanent_bonus_but_not_the_temporary_one() {
        // Arrange: 1 = SKILL(Engineering >= 225); 2 = SKILL_BELOW(Engineering < 300).
        let store = store(&[(1, 7, 202, 225, 0), (2, 29, 202, 300, 0)]);
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let with_skill = |value: u16, temp_bonus: i16, perm_bonus: i16| {
            let mut player = make_player();
            player.skills.push(crate::entities::SkillRank {
                skill: 202,
                value,
                max: 300,
                temp_bonus,
                perm_bonus,
            });
            player
        };

        // Act + Assert: 210 trained + 15 permanent == 225 base, so the >= 225 gate opens.
        let gnome_engineer = with_skill(210, 0, 15);
        assert!(
            store.satisfied(1, &context(&gnome_engineer, &events, &quests)),
            "trained 210 + permanent 15 reaches the 225 threshold"
        );

        // A temporary bonus of the same size does not — GetSkillValueBase excludes it.
        let buffed_engineer = with_skill(210, 15, 0);
        assert!(
            !store.satisfied(1, &context(&buffed_engineer, &events, &quests)),
            "a temporary bonus is excluded from GetSkillValueBase"
        );

        // SKILL_BELOW reads the same base: 290 + 15 == 305 is no longer below 300.
        let capped_engineer = with_skill(290, 0, 15);
        assert!(
            !store.satisfied(2, &context(&capped_engineer, &events, &quests)),
            "trained 290 + permanent 15 is not below 300"
        );
        let unbuffed_engineer = with_skill(290, 0, 0);
        assert!(
            store.satisfied(2, &context(&unbuffed_engineer, &events, &quests)),
            "trained 290 alone is below 300"
        );
    }

    #[test]
    fn condition_worldstate_reads_the_variable_and_applies_the_op() {
        // Arrange: entry 1 = CONDITION_WORLDSTATE(var 330_001, op EQUAL_TO, rhs 1).
        let mut store = store(&[(1, 42, 330_001, 1, 0)]);
        if let Some(condition) = store.conditions.get_mut(&1) {
            condition.value3 = 1; // the comparison RHS lives in value3
        }
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());

        let satisfied = |var: i32| {
            let read = move |id: i32| if id == 330_001 { var } else { 0 };
            store.satisfied(
                1,
                &ConditionContext {
                    player: &player,
                    auras: &[],
                    active_events: &events,
                    quest_store: &quests,
                    reputation_rank: &|_| 3,
                    faction_base_standing: &|_| 0,
                    pvp_rank: 0,
                    area_flags: &|_| None,
                    has_ad_commission_aura: false,
                    learnable_ability: &|_, _| false,
                    active_holiday: &|_| false,
                    completed_encounter: &|_, _| false,
                    instance_condition: &|_| false,
                    worldstate_value: &read,
                    source_last_waypoint: 0,
                    creature_in_range: &|_, _| false,
                    player_area: 0,
                    source: None,
                    world_script: &|_, _| false,
                },
            )
        };

        // Act + Assert: var==1 satisfies EQUAL_TO 1; var==0 does not.
        assert!(satisfied(1), "worldstate 330_001 == 1 holds");
        assert!(
            !satisfied(0),
            "worldstate 330_001 == 1 fails when the var is 0"
        );
    }

    #[test]
    fn last_waypoint_compares_the_source_progress_per_mode() {
        // Arrange: three rows on waypoint point-id 9 — exact (mode 0), reached-at-least (mode 1),
        // still-short-of (mode 2). Mode 3 is invalid → fails closed.
        let store = store(&[
            (1, 33, 9, 0, 0),
            (2, 33, 9, 1, 0),
            (3, 33, 9, 2, 0),
            (4, 33, 9, 3, 0),
        ]);
        let player = make_player();
        let (events, quests) = (HashSet::new(), QuestStore::default());
        let at = |wp: u32| {
            let mut ctx = context(&player, &events, &quests);
            ctx.source_last_waypoint = wp;
            ctx
        };

        // Act + Assert.
        // At exactly wp 9: exact holds, at-least holds, still-short fails.
        assert!(store.satisfied(1, &at(9)), "mode 0 exact at 9");
        assert!(store.satisfied(2, &at(9)), "mode 1 reached at least 9");
        assert!(!store.satisfied(3, &at(9)), "mode 2 no longer short of 9");
        // Short of 9 (at wp 5): exact fails, at-least fails, still-short holds.
        assert!(!store.satisfied(1, &at(5)), "mode 0 not exact");
        assert!(!store.satisfied(2, &at(5)), "mode 1 not yet at 9");
        assert!(store.satisfied(3, &at(5)), "mode 2 still short of 9");
        // Past 9 (at wp 32): at-least still holds, still-short fails.
        assert!(store.satisfied(2, &at(32)), "mode 1 reached past 9");
        assert!(!store.satisfied(3, &at(32)), "mode 2 well past 9");
        // Invalid mode 3 fails closed regardless of progress.
        assert!(!store.satisfied(4, &at(9)), "mode 3 is invalid");
    }

    // --- unit_condition ---------------------------------------------------------------------

    /// A test [`UnitView`] with overridable facts; everything else uses the trait defaults.
    #[derive(Default)]
    struct MockUnit {
        race: i32,
        class: i32,
        level: i32,
        health_percent: i32,
        is_player: bool,
        is_anchor: bool,
        auras: Vec<i32>,
    }

    #[expect(
        clippy::missing_trait_methods,
        reason = "test mock overrides only what it asserts"
    )]
    impl UnitView for MockUnit {
        fn is_anchor(&self) -> bool {
            self.is_anchor
        }
        fn is_pet_of_anchor(&self) -> bool {
            false
        }
        fn is_master_of_anchor(&self) -> bool {
            false
        }
        fn is_anchor_target(&self) -> bool {
            false
        }
        fn is_attacking_anchor(&self) -> bool {
            false
        }
        fn distance_to_anchor(&self) -> i32 {
            0
        }
        fn in_melee_range_of_anchor(&self) -> bool {
            false
        }
        fn can_assist_anchor(&self) -> bool {
            false
        }
        fn can_attack_anchor(&self) -> bool {
            false
        }
        fn is_enemy_of_anchor(&self) -> bool {
            false
        }
        fn race(&self) -> i32 {
            self.race
        }
        fn class(&self) -> i32 {
            self.class
        }
        fn level(&self) -> i32 {
            self.level
        }
        fn health(&self) -> i32 {
            0
        }
        fn health_percent(&self) -> i32 {
            self.health_percent
        }
        fn mana_percent(&self) -> i32 {
            0
        }
        fn creature_type(&self) -> i32 {
            0
        }
        fn creature_id(&self) -> i32 {
            0
        }
        fn is_player(&self) -> bool {
            self.is_player
        }
        fn is_player_controlled_npc(&self) -> bool {
            false
        }
        fn in_combat(&self) -> bool {
            false
        }
        fn is_moving(&self) -> bool {
            false
        }
        fn is_dying(&self) -> bool {
            false
        }
        fn has_pet(&self) -> bool {
            false
        }
        fn has_weapon(&self) -> bool {
            false
        }
        fn has_aura(&self, spell_id: i32) -> bool {
            self.auras.contains(&spell_id)
        }
        fn has_string_id(&self, _string_id: i32) -> bool {
            false
        }
        fn knows_spell(&self, _spell_id: i32) -> bool {
            false
        }
        fn has_helpful_aura_spell(&self, _spell_id: i32) -> bool {
            false
        }
        fn has_harmful_aura_spell(&self, _spell_id: i32) -> bool {
            false
        }
        fn has_helpful_aura_dispel_type(&self, _dispel: i32) -> bool {
            false
        }
        fn has_harmful_aura_dispel_type(&self, _dispel: i32) -> bool {
            false
        }
        fn has_helpful_aura_mechanic(&self, _mechanic: i32) -> bool {
            false
        }
        fn has_harmful_aura_mechanic(&self, _mechanic: i32) -> bool {
            false
        }
        fn has_harmful_aura_school(&self, _school: i32) -> bool {
            false
        }
        fn has_harmful_aura_effect(&self, _aura_type: i32) -> bool {
            false
        }
        fn has_harmful_aura_cancelled_by_damage(&self) -> bool {
            false
        }
        fn has_harmful_aura_with_periodic_damage(&self) -> bool {
            false
        }
        fn melee_attacker_count(&self) -> i32 {
            0
        }
        fn attacker_count(&self) -> i32 {
            0
        }
        fn ranged_attacker_count(&self) -> i32 {
            0
        }
        fn enemy_count(&self) -> i32 {
            0
        }
        fn is_melee_attacking(&self) -> bool {
            false
        }
        fn is_ranged_attacking(&self) -> bool {
            false
        }
        fn is_interruptible(&self) -> bool {
            false
        }
    }

    fn unit_entry(or_logic: bool, slots: &[(u32, i64, i32)]) -> UnitConditionEntry {
        let mut all = [UnitConditionSlot {
            variable: UnitCondition::None,
            operation: ConditionOperation::None,
            value: 0,
        }; UNIT_CONDITION_SLOTS];
        for (dest, &(var, op, value)) in all.iter_mut().zip(slots.iter()) {
            dest.variable = UnitCondition::from_raw(i64::from(var));
            dest.operation = ConditionOperation::from_raw(op);
            dest.value = value;
        }
        UnitConditionEntry {
            or_logic,
            slots: all,
        }
    }

    #[test]
    fn unit_condition_and_requires_every_slot() {
        // Arrange: AND of (IS_PLAYER == 1) and (LEVEL >= 10).
        let entry = unit_entry(false, &[(63, 1, 1), (3, 6, 10)]);
        let high = MockUnit {
            is_player: true,
            level: 12,
            ..MockUnit::default()
        };
        let low = MockUnit {
            is_player: true,
            level: 5,
            ..MockUnit::default()
        };

        // Act + Assert.
        assert!(
            entry.meets(&high),
            "player at level 12 meets both AND slots"
        );
        assert!(!entry.meets(&low), "player at level 5 fails the level slot");
    }

    #[test]
    fn unit_condition_or_passes_on_first_true() {
        // Arrange: OR of (RACE == 1 human) or (HAS_AURA 1234). All eight slots are filled (the
        // first two meaningful, the rest repeating the race test) because an empty trailing slot is
        // UnitCondition::None, which the upstream `getConditionValue`/`CheckOp` pair treats as
        // always-true — so under OR an empty slot would short-circuit to satisfied (a faithful
        // CMaNGOS quirk exercised separately below).
        let slots: Vec<(u32, i64, i32)> = vec![
            (1, 1, 1),
            (76, 1, 1234),
            (1, 1, 1),
            (1, 1, 1),
            (1, 1, 1),
            (1, 1, 1),
            (1, 1, 1),
            (1, 1, 1),
        ];
        let entry = unit_entry(true, &slots);
        let by_race = MockUnit {
            race: 1,
            ..MockUnit::default()
        };
        let by_aura = MockUnit {
            race: 4,
            auras: vec![1234],
            ..MockUnit::default()
        };
        let neither = MockUnit {
            race: 4,
            ..MockUnit::default()
        };

        // Act + Assert.
        assert!(entry.meets(&by_race), "race slot satisfies the OR");
        assert!(entry.meets(&by_aura), "aura slot satisfies the OR");
        assert!(!entry.meets(&neither), "no slot holds -> OR fails");
    }

    #[test]
    fn unit_condition_or_with_empty_slot_is_always_satisfied() {
        // Arrange: a single real slot under OR; the seven trailing None slots each evaluate true.
        // This is the faithful CMaNGOS behaviour: `getConditionValue(None)` returns true and
        // `CheckOp(NONE, ...)` returns true, so the first empty slot short-circuits the OR.
        let entry = unit_entry(true, &[(1, 1, 1)]);
        let non_human = MockUnit {
            race: 4,
            ..MockUnit::default()
        };

        // Act + Assert: even a non-human passes, via the empty None slot.
        assert!(
            entry.meets(&non_human),
            "an OR entry with an empty slot always passes (upstream quirk)"
        );
    }

    #[test]
    fn unit_condition_health_percent_below_threshold() {
        // Arrange: HEALTH_PERCENT < 35 (a typical "wounded" gate).
        let entry = unit_entry(false, &[(12, 3, 35)]);
        let wounded = MockUnit {
            health_percent: 20,
            ..MockUnit::default()
        };
        let healthy = MockUnit {
            health_percent: 80,
            ..MockUnit::default()
        };

        // Act + Assert.
        assert!(entry.meets(&wounded), "20% < 35% holds");
        assert!(!entry.meets(&healthy), "80% < 35% fails");
    }

    // --- worldstate_expression --------------------------------------------------------------

    /// A test [`WorldStateSource`] backed by a fixed variable map and a fixed random output.
    struct MockSource {
        vars: HashMap<i32, i32>,
        random_value: i32,
    }

    impl WorldStateSource for MockSource {
        fn worldstate(&self, id: i32) -> i32 {
            self.vars.get(&id).copied().unwrap_or(0)
        }
        fn random(&self, _a: i32, _b: i32) -> i32 {
            self.random_value
        }
        fn month(&self) -> i32 {
            6
        }
        fn day(&self) -> i32 {
            15
        }
        fn time_of_day(&self) -> i32 {
            720
        }
        fn clock_hour(&self) -> i32 {
            12
        }
        fn timer_current_time(&self) -> i32 {
            0
        }
        fn week_number(&self) -> i32 {
            0
        }
        fn holiday_active(&self, _holiday_id: u32) -> bool {
            false
        }
        fn expression_satisfied(&self, _id: u32) -> bool {
            false
        }
    }

    fn source(vars: &[(i32, i32)]) -> MockSource {
        MockSource {
            vars: vars.iter().copied().collect(),
            random_value: 0,
        }
    }

    /// Builds the expression byte program, then hex-encodes it the way the db stores it, so the
    /// test exercises the real decode + eval path.
    fn expr(bytes: &[u8]) -> WorldStateExpressionEntry {
        use std::fmt::Write as _;
        let mut hex = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            let _ = write!(hex, "{byte:02X}");
        }
        WorldStateExpressionEntry::from_hex(&hex)
    }

    #[test]
    fn worldstate_expression_compares_a_variable_to_a_constant() {
        // Arrange: enabled; WORLDSTATE(2174) EQUAL_TO CONSTANT(0); no chain. This is the shape of
        // the real classic-db expression 3365.
        let mut program = vec![0x01]; // enabled
        program.push(wse_value_type::WORLDSTATE);
        program.extend_from_slice(&2174_i32.to_le_bytes());
        program.push(wse_operator::NONE);
        program.push(1); // ConditionOperation::EQUAL_TO
        program.push(wse_value_type::CONSTANT);
        program.extend_from_slice(&0_i32.to_le_bytes());
        program.push(wse_operator::NONE);
        program.push(0); // ConditionLogic::NONE
        let expression = expr(&program);

        // Act + Assert: holds when the var is 0, fails when it is non-zero.
        assert!(
            expression.meets(&source(&[])),
            "unset var reads 0, equals 0"
        );
        assert!(
            !expression.meets(&source(&[(2174, 5)])),
            "var 5 does not equal 0"
        );
    }

    #[test]
    fn worldstate_expression_evaluates_an_arithmetic_operator_tree() {
        // Arrange: enabled; (WORLDSTATE(10) + CONSTANT(3)) GREATER_THAN CONSTANT(5); no chain.
        let mut program = vec![0x01];
        program.push(wse_value_type::WORLDSTATE);
        program.extend_from_slice(&10_i32.to_le_bytes());
        program.push(wse_operator::SUM);
        program.push(wse_value_type::CONSTANT);
        program.extend_from_slice(&3_i32.to_le_bytes());
        program.push(5); // ConditionOperation::GREATER_THAN
        program.push(wse_value_type::CONSTANT);
        program.extend_from_slice(&5_i32.to_le_bytes());
        program.push(wse_operator::NONE);
        program.push(0); // ConditionLogic::NONE
        let expression = expr(&program);

        // Act + Assert: var 10 + 3 = 13 > 5 (true); var 1 + 3 = 4 > 5 (false).
        assert!(expression.meets(&source(&[(10, 10)])), "13 > 5 holds");
        assert!(!expression.meets(&source(&[(10, 1)])), "4 > 5 fails");
    }

    #[test]
    fn worldstate_expression_disabled_flag_is_unsatisfied() {
        // Arrange: a leading 0 byte disables the whole expression.
        let expression = expr(&[
            0x00,
            wse_value_type::CONSTANT,
            1,
            0,
            0,
            0,
            wse_operator::NONE,
        ]);

        // Act + Assert.
        assert!(
            !expression.meets(&source(&[])),
            "a disabled expression fails"
        );
    }

    #[test]
    fn worldstate_expression_chains_two_rel_ops_with_and() {
        // Arrange: enabled; (WS(10) != 0) AND (WS(11) != 0). Each rel-op has no compare op so the
        // truth is `value != 0`; the logic byte AND joins them.
        let mut program = vec![0x01];
        // first rel-op: WS(10), no operator, no compare op
        program.push(wse_value_type::WORLDSTATE);
        program.extend_from_slice(&10_i32.to_le_bytes());
        program.push(wse_operator::NONE);
        program.push(0); // compare NONE -> left != 0
        program.push(1); // ConditionLogic::AND
        // second rel-op: WS(11)
        program.push(wse_value_type::WORLDSTATE);
        program.extend_from_slice(&11_i32.to_le_bytes());
        program.push(wse_operator::NONE);
        program.push(0); // compare NONE -> left != 0
        let expression = expr(&program);

        // Act + Assert.
        assert!(
            expression.meets(&source(&[(10, 1), (11, 1)])),
            "both vars set -> AND holds"
        );
        assert!(
            !expression.meets(&source(&[(10, 1)])),
            "second var unset -> AND fails"
        );
    }

    #[test]
    fn old_difficulty_id_reads_minus_one_not_zero() {
        // Arrange: the verbatim bytes of classic-db `worldstate_expression` row 3409 —
        // `OLD_DIFFICULTY_ID(0, 0) EQUAL_TO CONSTANT(0)`. Vanilla has no Difficulty.dbc, so the
        // upstream lambda falls through to `return -1`; a 0 would make this row read true.
        let expression = WorldStateExpressionEntry::from_hex("0103070000000000000101000000000000");

        // Act + Assert.
        assert!(
            !expression.meets(&source(&[])),
            "-1 does not equal 0, so row 3409 is unsatisfied"
        );
    }

    // --- combat_condition -------------------------------------------------------------------

    fn population(ids: [i32; 2], ops: [i64; 2], counts: [u32; 2], logic: i64) -> PopulationClause {
        PopulationClause {
            condition_ids: ids,
            ops: [
                ConditionOperation::from_raw(ops[0]),
                ConditionOperation::from_raw(ops[1]),
            ],
            counts,
            logic: ConditionLogic::from_raw(logic),
        }
    }

    #[test]
    fn combat_condition_fails_when_a_gate_is_unmet() {
        // Arrange: only the self gate matters; friend/enemy clauses inactive.
        let entry = CombatConditionEntry {
            worldstate_expression_id: 0,
            self_condition_id: 5,
            target_condition_id: 0,
            friend: population([0, 0], [0, 0], [0, 0], 0),
            enemy: population([0, 0], [0, 0], [0, 0], 0),
        };
        let base = CombatGateInputs {
            worldstate_ok: true,
            self_ok: true,
            target_ok: true,
            friend_eligible: [0, 0],
            enemy_eligible: [0, 0],
        };

        // Act + Assert.
        assert!(entry.meets(&base), "all gates ok -> met");
        assert!(
            !entry.meets(&CombatGateInputs {
                self_ok: false,
                ..base
            }),
            "self gate failing -> not met"
        );
    }

    #[test]
    fn combat_condition_enemy_population_count_gate() {
        // Arrange: requires GREATER_THAN_OR_EQUAL_TO 2 enemies satisfying condition 180.
        let entry = CombatConditionEntry {
            worldstate_expression_id: 0,
            self_condition_id: 0,
            target_condition_id: 0,
            friend: population([0, 0], [0, 0], [0, 0], 0),
            enemy: population([180, 0], [6, 0], [2, 0], 0),
        };
        let inputs = |eligible: u32| CombatGateInputs {
            worldstate_ok: true,
            self_ok: true,
            target_ok: true,
            friend_eligible: [0, 0],
            enemy_eligible: [eligible, 0],
        };

        // Act + Assert.
        assert!(entry.meets(&inputs(3)), "3 >= 2 -> met");
        assert!(entry.meets(&inputs(2)), "2 >= 2 -> met");
        assert!(!entry.meets(&inputs(1)), "1 >= 2 -> not met");
    }

    // --- VariableManager --------------------------------------------------------------------

    #[test]
    fn variable_manager_reads_unset_as_zero_and_round_trips_a_set() {
        // Arrange
        let mut vars = VariableManager::new();

        // Act + Assert: unset reads 0; a set value round-trips.
        assert_eq!(vars.get(330_001), 0, "unset variable reads 0");
        vars.set(330_001, 7);
        assert_eq!(vars.get(330_001), 7, "set value round-trips");
    }

    // --- Condition::IsValid (CONDITION_COMPLETED_ENCOUNTER) ---------------------------------

    /// `instance_dungeon_encounters` as the live table has it for the two AQ40 encounters the only
    /// vanilla `type = 31` rows name (717 → 715, 718 → 716), plus one Naxxramas (533) row so a
    /// cross-map pair can be built.
    fn encounter_maps() -> HashMap<u32, u32> {
        HashMap::from([(715, 531), (716, 531), (1121, 533)])
    }

    /// [`ValidationStores`] holding `encounter_maps` and no creature templates — enough for every
    /// `CONDITION_COMPLETED_ENCOUNTER` case, which is the only kind these cases exercise.
    fn encounter_stores(encounter_maps: HashMap<u32, u32>) -> ValidationStores {
        ValidationStores {
            encounter_maps,
            creature_entries: HashSet::new(),
        }
    }

    /// The two live rows (`conditions` 717/718, both `value2 = 0`) load; upstream keeps them.
    #[test]
    fn the_live_completed_encounter_rows_survive_validation() {
        // Arrange — measured on the live DB 2026-08-03: `select * from vanilla.conditions where
        // type = 31` is exactly `(717, 31, 715, 0, 0, 0)` and `(718, 31, 716, 0, 0, 0)`.
        let maps = encounter_stores(encounter_maps());

        // Act + Assert.
        assert!(
            condition_is_valid(31, 715, 0, &maps),
            "condition 717 (AQ40 Twin Emperors, value2 = 0) must load"
        );
        assert!(
            condition_is_valid(31, 716, 0, &maps),
            "condition 718 (AQ40 C'Thun, value2 = 0) must load"
        );
    }

    /// The three rejections `Condition::IsValid` makes, and the one it does not.
    #[test]
    fn completed_encounter_rows_upstream_rejects_are_dropped() {
        // Arrange
        let maps = encounter_stores(encounter_maps());

        // Act + Assert — "unknown DungeonEncounter entry (in value1)".
        assert!(
            !condition_is_valid(31, 9999, 0, &maps),
            "an unknown value1 encounter is skipped at load"
        );
        // A negative value1 is `uint32` upstream, so it can never match a stored entry either.
        assert!(
            !condition_is_valid(31, -715, 0, &maps),
            "a negative value1 cannot name an encounter"
        );
        // "unknown DungeonEncounter entry (in value2)" — only checked when value2 is non-zero.
        assert!(
            !condition_is_valid(31, 715, 9999, &maps),
            "a non-zero unknown value2 encounter is skipped at load"
        );
        // "different mapIds for both encounters" — this is the pair the ledger's REFUTED evidence
        // worried about at RUNTIME; upstream never gets there, because the row never loads.
        assert!(
            !condition_is_valid(31, 715, 1121, &maps),
            "AQ40 (531) paired with Naxxramas (533) is skipped at load"
        );
        // Same map on both halves is the accepted two-encounter form.
        assert!(
            condition_is_valid(31, 715, 716, &maps),
            "two encounters sharing a map load"
        );
    }

    /// Every other kind is accepted: the port lifts only the type-31 and type-37 arms of
    /// `IsValid`, so a row of a kind whose validation is unported must not be dropped by the gate.
    #[test]
    fn only_the_ported_isvalid_arms_judge_a_row() {
        // Arrange — an empty encounter table, so a type-31 row would certainly fail.
        let maps = encounter_stores(HashMap::new());

        // Act + Assert — CONDITION_UNUSED_6 (32) is the constant the ledger's evidence measured by
        // mistake; it is not the encounter condition and is not validated here.
        assert!(
            condition_is_valid(32, 9999, 9999, &maps),
            "CONDITION_UNUSED_6 (32) is not CONDITION_COMPLETED_ENCOUNTER (31)"
        );
        assert!(
            condition_is_valid(33, 9999, 9999, &maps),
            "CONDITION_LAST_WAYPOINT keeps loading — its validation is not ported"
        );
        assert!(
            !condition_is_valid(31, 9999, 9999, &maps),
            "the encounter condition is the one kind this gate judges"
        );
    }

    /// [`creature_template_entries`] and [`dungeon_encounter_maps`] are runtime `sqlx::query_as`,
    /// not the checked macro, so nothing offline proves `creature_template.entry` really is an
    /// `integer` and `instance_dungeon_encounters.id`/`.mapid` `bigint`. A width mismatch returns
    /// no rows and no error, and the failure is silent in exactly the worst way: an empty entry set
    /// makes `ConditionEntry::IsValid` drop EVERY `CONDITION_CREATURE_IN_RANGE` row as "creature
    /// does not exist", so the six classic rows would vanish and the scripts gated on them would
    /// go back to failing closed — which is the bug this arm was added to fix.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_condition_validation_queries_decodes_against_the_live_schema() -> anyhow::Result<()>
    {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // The creature templates the two referenced type-37 rows name: 10685 (Swine, condition
        // 3800) and 14372 (Winterfall Ambusher, condition 4000).
        let entries = creature_template_entries(&pool).await?;
        assert!(
            entries.contains(&10685) && entries.contains(&14372),
            "creature_template.entry must decode as i32 ({} entries read)",
            entries.len()
        );

        // And the whole load survives: measured on the live DB, `select condition_entry from
        // vanilla.conditions where type = 37` is exactly these six.
        let store = ConditionStore::load(&pool).await?;
        for id in [89_u32, 1381, 1382, 1383, 3800, 4000] {
            let condition = store
                .conditions
                .get(&id)
                .ok_or_else(|| anyhow::anyhow!("condition {id} was dropped at load"))?;
            assert_eq!(
                condition.kind, CREATURE_IN_RANGE_CONDITION,
                "condition {id} is the creature-in-range row"
            );
            assert_ne!(condition.value2, 0, "condition {id} carries a radius");
        }
        Ok(())
    }
}
