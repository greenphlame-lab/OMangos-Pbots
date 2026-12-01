//! Data-driven creature spell lists (the rotation engine, parallel to `EventAI`).
//!
//! upstream: classic/src/game/Entities/CreatureSpellList.h (the data model),
//! `ObjectMgr::LoadCreatureSpellLists` (the loader), and `UnitAI::UpdateSpellLists` /
//! `UnitAI::ChooseTarget` (the firing turn, ported in `world.rs`).
//!
//! Newer CMaNGOS bosses (Zul'Gurub, Naxxramas, much of AQ40) moved their ability rotations out of
//! the hand-written `boss_*.cpp` and into three world tables: `creature_spell_list_entry` (the list
//! header), `creature_spell_list` (one row per spell), and `creature_spell_targeting` (how each
//! spell picks its target). A creature names its list through `creature_template.spelllist`. This
//! module loads those tables into [`SpellListStore`] and tracks per-creature firing state in
//! [`SpellListRunner`]; the map task fires the rotation from its AI tick. See ADR 0009.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use db::PgPool;
use rand::Rng;

/// `SpellListTargetingType` — how a targeting row resolves. upstream: CreatureSpellList.h.
pub mod targeting_type {
    /// One of the hardcoded [`super::hardcoded`] targets.
    pub const HARDCODED: u32 = 0;
    /// `Unit::SelectAttackingTarget` (random/top/bottom/nearest enemy).
    pub const ATTACK: u32 = 1;
    /// A friendly support target (lowest-hp / conditional friendly).
    pub const SUPPORT: u32 = 2;
}

/// `SpellListTargetingHardcoded` ids (a targeting row's `id` when its type is
/// [`targeting_type::HARDCODED`]). upstream: CreatureSpellList.h.
pub mod hardcoded {
    /// No target (self-area / no-target spells).
    pub const NONE: u32 = 0;
    /// The current victim (highest threat).
    pub const CURRENT: u32 = 1;
    /// The caster itself.
    pub const SELF: u32 = 2;
    /// A friendly with a dispellable debuff (self allowed).
    pub const DISPELLABLE_FRIENDLY: u32 = 3;
    /// A friendly with a dispellable debuff (self excluded).
    pub const DISPELLABLE_FRIENDLY_NO_SELF: u32 = 4;
    /// A friendly missing the spell's buff (self allowed).
    pub const FRIENDLY_MISSING_BUFF: u32 = 5;
    /// A friendly missing the spell's buff (self excluded).
    pub const FRIENDLY_MISSING_BUFF_NO_SELF: u32 = 6;
    /// The current victim, but only when more than one unit is on the threat list.
    pub const CURRENT_NOT_ALONE: u32 = 7;
}

/// `SpellListFlags` bits on a spell row. upstream: CreatureSpellList.h.
pub mod flags {
    /// A support action — rolled against the list's `ChanceSupportAction`.
    pub const SUPPORT_ACTION: u32 = 1;
    /// A ranged action — rolled against the list's `ChanceRangedAttack`.
    pub const RANGED_ACTION: u32 = 2;
    /// Imposes the spell's category cooldown rather than the per-spell cooldown.
    pub const CATEGORY_COOLDOWN: u32 = 4;
    /// Cast outside the one-action-per-turn roll (an extra, instant cast).
    pub const NON_BLOCKING: u32 = 8;
}

/// `SPELL_ATTR_EX_NO_AUTOCAST_AI` (bit 17) — a spell the AI must not auto-cast. upstream:
/// SpellDefines.h; drives `CreatureSpellListSpell::DisabledForAI`.
const SPELL_ATTR_EX_NO_AUTOCAST_AI: i64 = 0x0002_0000;

/// One `creature_spell_targeting` row. upstream: `CreatureSpellListTargeting`.
#[derive(Debug, Clone, Copy)]
pub struct SpellListTargeting {
    /// The row id; for [`targeting_type::HARDCODED`] this is the [`hardcoded`] selector.
    pub id: u32,
    /// [`targeting_type`].
    pub kind: u32,
    /// Type-specific parameter 1 (attack: the `AttackingTarget` enum).
    pub param1: u32,
    /// Type-specific parameter 2 (attack: the aggro position offset).
    pub param2: u32,
    /// Type-specific parameter 3 (attack: the `SELECT_FLAG` mask).
    pub param3: u32,
    /// A `unit_condition` id to narrow candidates, or `-1` for none.
    pub unit_condition: i32,
}

impl SpellListTargeting {
    /// The default `NONE` hardcoded target (used when a spell row names a missing targeting id —
    /// upstream skips such a row at load; we resolve it to a no-target cast instead so the data
    /// still loads). upstream: `SPELL_LIST_TARGET_NONE`.
    const NONE: Self = Self {
        id: hardcoded::NONE,
        kind: targeting_type::HARDCODED,
        param1: 0,
        param2: 0,
        param3: 0,
        unit_condition: -1,
    };
}

/// One `creature_spell_list` row: a spell in a list with its timing and target. upstream:
/// `CreatureSpellListSpell`.
#[derive(Debug, Clone, Copy)]
pub struct SpellListSpell {
    /// Position within the list (also the priority order when all probabilities are zero).
    pub position: u32,
    /// The spell to cast.
    pub spell_id: u32,
    /// [`flags`] bits.
    pub flags: u32,
    /// A `combat_condition` id gating the cast, or `-1`/`0` for none.
    pub combat_condition: i32,
    /// How the spell picks its target.
    pub target: SpellListTargeting,
    /// A relay `dbscripts_on_relay` id to run on a successful cast (`0` = none).
    pub script_id: u32,
    /// `Availability`: the percent chance the spell is in a creature's copy of the list at all,
    /// rolled once when the list is set (`100` = always).
    pub availability: u32,
    /// Weighted-selection probability (all-zero in a list ⇒ strict position priority).
    pub probability: u32,
    /// First-cast delay floor, milliseconds (the initial cooldown rolled at combat start).
    pub initial_min: u32,
    /// First-cast delay ceiling, milliseconds.
    pub initial_max: u32,
    /// Recast delay floor, milliseconds.
    pub repeat_min: u32,
    /// Recast delay ceiling, milliseconds.
    pub repeat_max: u32,
    /// The spell is missing or carries `SPELL_ATTR_EX_NO_AUTOCAST_AI`: the runner never casts it.
    pub disabled_for_ai: bool,
}

/// One creature spell list: a header plus its spells, sorted by position. upstream:
/// `CreatureSpellList`.
#[derive(Debug, Clone, Default)]
pub struct SpellList {
    /// `Name` — the `creature_spell_list_entry` row's label, shown by `.npc spelllist`.
    pub name: String,
    /// `ChanceSupportAction` — the per-turn roll gate for [`flags::SUPPORT_ACTION`] spells.
    pub support_chance: u32,
    /// `ChanceRangedAttack` — the per-turn roll gate for [`flags::RANGED_ACTION`] spells.
    pub ranged_chance: u32,
    /// The spells, sorted ascending by [`SpellListSpell::position`].
    pub spells: Vec<SpellListSpell>,
}

/// One `pet_autocast_spell_list` row: how a pet of one creature entry autocasts one spell — the
/// `combat_condition` gating it and the spell-list targeting row choosing its target. A hunter's
/// tamed beast is keyed under entry `1`, whatever beast it is. upstream:
/// classic/src/game/Globals/ObjectMgr.h `PetAutocastSpellList` (:311-317)
#[derive(Debug, Clone, Copy)]
pub struct PetAutocastSpell {
    /// A `combat_condition` id gating the cast, or `-1`/`0` for none.
    pub combat_condition: i32,
    /// How the spell picks its target (the `TargetId` row of `creature_spell_targeting`).
    pub target: SpellListTargeting,
}

/// Every creature spell list, keyed by list id. Shared read-only across map tasks (held inside the
/// AI store). upstream: `CreatureSpellListContainer`.
#[derive(Debug, Default)]
pub struct SpellListStore {
    lists: HashMap<u32, SpellList>,
    /// `creature_spell_targeting.Comments` by targeting id — upstream's
    /// `CreatureSpellListTargeting::Comment`, read only by the `.npc spelllist` readout.
    targeting_comments: HashMap<u32, String>,
    /// Per-`(creature entry, spell id)` recast cooldown overrides from `creature_cooldowns`. When a
    /// creature's spell-list recast arms, an override here (rolled `urand(min, max)`) replaces the
    /// spell row's `repeat_min/repeat_max`. upstream: `ObjectMgr::m_creatureCooldownMap` consulted by
    /// `Creature::AddCooldown` via `GetCreatureCooldown`.
    cooldowns: HashMap<(u32, u32), (u32, u32)>,
    /// `pet_autocast_spell_list` rows by `(creature entry, spell id)`. upstream:
    /// `ObjectMgr::m_petAutocastContainer`, read through `MapDataContainer::GetPetAutocastSpellList`.
    pet_autocast: HashMap<(u32, u32), PetAutocastSpell>,
}

impl SpellListStore {
    /// An empty store (loading failed; list-driven creatures fall back to plain melee).
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// A store holding exactly `lists`, for tests that drive a creature's spell list without a
    /// database.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn from_lists(lists: impl IntoIterator<Item = (u32, SpellList)>) -> Self {
        Self {
            lists: lists.into_iter().collect(),
            targeting_comments: HashMap::new(),
            cooldowns: HashMap::new(),
            pet_autocast: HashMap::new(),
        }
    }

    /// A store holding only `rows` of `pet_autocast_spell_list`, keyed `(entry, spell)`, for tests
    /// that drive a pet's data-driven autocast without a database.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn from_pet_autocast(
        rows: impl IntoIterator<Item = ((u32, u32), PetAutocastSpell)>,
    ) -> Self {
        Self {
            pet_autocast: rows.into_iter().collect(),
            ..Self::default()
        }
    }

    /// The `pet_autocast_spell_list` row for a pet of creature `entry` (`1` for any hunter pet)
    /// autocasting `spell_id`, if there is one. upstream:
    /// classic/src/game/Maps/MapDataContainer.cpp `MapDataContainer::GetPetAutocastSpellList`
    /// (:64-71)
    #[must_use]
    pub fn pet_autocast(&self, entry: u32, spell_id: u32) -> Option<&PetAutocastSpell> {
        self.pet_autocast.get(&(entry, spell_id))
    }

    /// The list for `id`, if any.
    #[must_use]
    pub fn get(&self, id: u32) -> Option<&SpellList> {
        self.lists.get(&id)
    }

    /// The `creature_spell_targeting` row's comment for targeting `id` (empty when it has none).
    /// upstream: `CreatureSpellListTargeting::Comment`.
    #[must_use]
    pub fn targeting_comment(&self, id: u32) -> &str {
        self.targeting_comments.get(&id).map_or("", String::as_str)
    }

    /// How many lists were loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lists.len()
    }

    /// Whether the store holds no lists.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lists.is_empty()
    }

    /// The recast cooldown override range for `(entry, spell_id)`, if `creature_cooldowns` carries
    /// one. The caller rolls `urand` over it to override the spell row's repeat delay. upstream:
    /// `ObjectMgr::GetCreatureCooldownRange`.
    #[must_use]
    pub fn cooldown_override(&self, entry: u32, spell_id: u32) -> Option<(u32, u32)> {
        self.cooldowns.get(&(entry, spell_id)).copied()
    }

    /// How many `creature_cooldowns` overrides were loaded.
    #[must_use]
    pub fn cooldown_count(&self) -> usize {
        self.cooldowns.len()
    }

    /// Loads the three `creature_spell_*` tables.
    ///
    /// `DisabledForAI` is computed from `spell_template.attributesex` joined per spell (the spell
    /// is missing, or carries `SPELL_ATTR_EX_NO_AUTOCAST_AI`). The list `Disabled` compat flag is
    /// always false here — our transpiled schema only holds new-system lists.
    ///
    /// # Errors
    /// Returns the database error if a query fails.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        // Targeting rows first, so each spell can copy its resolved target.
        let targeting_rows = sqlx::query!(
            "SELECT id, type, param1, param2, param3, unitcondition, comments \
             FROM vanilla.creature_spell_targeting",
        )
        .fetch_all(pool)
        .await?;
        let targeting_comments: HashMap<u32, String> = targeting_rows
            .iter()
            .map(|row| (row.id.unsigned_abs(), row.comments.clone()))
            .collect();
        let targeting: HashMap<u32, SpellListTargeting> = targeting_rows
            .into_iter()
            .map(|row| {
                let id = row.id.unsigned_abs();
                (
                    id,
                    SpellListTargeting {
                        id,
                        kind: row.r#type.unsigned_abs(),
                        param1: row.param1.unsigned_abs(),
                        param2: row.param2.unsigned_abs(),
                        param3: u32::from_ne_bytes(row.param3.to_ne_bytes()),
                        unit_condition: row.unitcondition,
                    },
                )
            })
            .collect();

        // List headers.
        let header_rows = sqlx::query!(
            "SELECT id, name, chancesupportaction, chancerangedattack \
             FROM vanilla.creature_spell_list_entry",
        )
        .fetch_all(pool)
        .await?;
        let mut lists: HashMap<u32, SpellList> = header_rows
            .into_iter()
            .map(|row| {
                (
                    row.id.unsigned_abs(),
                    SpellList {
                        name: row.name,
                        support_chance: row.chancesupportaction.unsigned_abs(),
                        ranged_chance: row.chancerangedattack.unsigned_abs(),
                        spells: Vec::new(),
                    },
                )
            })
            .collect();

        // Spell rows; `DisabledForAI` from the joined spell attribute.
        let spell_rows = sqlx::query!(
            "SELECT l.id, l.position, l.spellid, l.flags, l.combatcondition, l.targetid, \
                    l.scriptid, l.availability, l.probability, l.initialmin, l.initialmax, \
                    l.repeatmin, l.repeatmax, s.attributesex AS \"attributesex?\" \
             FROM vanilla.creature_spell_list l \
             LEFT JOIN vanilla.spell_template s ON s.id = l.spellid",
        )
        .fetch_all(pool)
        .await?;
        for row in spell_rows {
            let Some(list) = lists.get_mut(&row.id.unsigned_abs()) else {
                continue; // orphan row referencing a missing list; upstream skips it too
            };
            let target = targeting
                .get(&row.targetid.unsigned_abs())
                .copied()
                .unwrap_or(SpellListTargeting::NONE);
            let disabled_for_ai = match row.attributesex {
                None => true, // missing spell
                Some(attrs) => attrs & SPELL_ATTR_EX_NO_AUTOCAST_AI != 0,
            };
            list.spells.push(SpellListSpell {
                position: row.position.unsigned_abs(),
                spell_id: row.spellid.unsigned_abs(),
                flags: row.flags.unsigned_abs(),
                combat_condition: row.combatcondition,
                target,
                script_id: row.scriptid.unsigned_abs(),
                availability: row.availability.unsigned_abs(),
                probability: row.probability.unsigned_abs(),
                initial_min: row.initialmin.unsigned_abs(),
                initial_max: row.initialmax.unsigned_abs(),
                repeat_min: row.repeatmin.unsigned_abs(),
                repeat_max: row.repeatmax.unsigned_abs(),
                disabled_for_ai,
            });
        }
        for list in lists.values_mut() {
            list.spells.sort_by_key(|spell| spell.position);
        }

        // Per-(entry, spell) recast cooldown overrides.
        let cooldowns = Self::load_cooldowns(pool).await?;
        let pet_autocast = Self::load_pet_autocast(pool, &targeting).await?;

        Ok(Self {
            lists,
            targeting_comments,
            cooldowns,
            pet_autocast,
        })
    }

    /// Loads `pet_autocast_spell_list` into a `(entry, spell) -> row` map. A row naming a spell
    /// that does not exist, or a targeting id `creature_spell_targeting` lacks, is skipped with a
    /// DB error, as upstream does. A runtime query read by column name.
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadPetAutocastInfo`
    /// (:7294-7348)
    async fn load_pet_autocast(
        pool: &PgPool,
        targeting: &HashMap<u32, SpellListTargeting>,
    ) -> Result<HashMap<(u32, u32), PetAutocastSpell>, sqlx::Error> {
        use sqlx::Row as _;
        let rows = sqlx::query(
            "SELECT p.creatureentry, p.spellid, p.combatcondition, p.targetid, \
                    (s.id IS NOT NULL) AS spell_exists \
             FROM vanilla.pet_autocast_spell_list p \
             LEFT JOIN vanilla.spell_template s ON s.id = p.spellid",
        )
        .fetch_all(pool)
        .await?;
        let mut autocast = HashMap::with_capacity(rows.len());
        for row in rows {
            let entry: i64 = row.try_get("creatureentry")?;
            let spell: i64 = row.try_get("spellid")?;
            let combat_condition: i32 = row.try_get("combatcondition")?;
            let target_id: i32 = row.try_get("targetid")?;
            let spell_exists: bool = row.try_get("spell_exists")?;
            let (Ok(entry), Ok(spell)) = (u32::try_from(entry), u32::try_from(spell)) else {
                continue;
            };
            if !spell_exists {
                tracing::error!(
                    entry,
                    spell,
                    "pet_autocast_spell_list: spell does not exist"
                );
                continue;
            }
            let Some(target) = u32::try_from(target_id)
                .ok()
                .and_then(|id| targeting.get(&id).copied())
            else {
                tracing::error!(entry, target_id, "pet_autocast_spell_list: invalid target");
                continue;
            };
            autocast.insert(
                (entry, spell),
                PetAutocastSpell {
                    combat_condition,
                    target,
                },
            );
        }
        Ok(autocast)
    }

    /// Loads `creature_cooldowns` into a `(entry, spell) -> (min, max)` map.
    /// upstream: `ObjectMgr::LoadCreatureCooldowns` — both-zero rows are redundant and skipped; the
    /// last row for a key wins (the C++ map assignment overwrites). Entry/spell existence is not
    /// re-validated here.
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    async fn load_cooldowns(pool: &PgPool) -> Result<HashMap<(u32, u32), (u32, u32)>, sqlx::Error> {
        let cooldown_rows = sqlx::query!(
            "SELECT entry, spellid, cooldownmin, cooldownmax FROM vanilla.creature_cooldowns",
        )
        .fetch_all(pool)
        .await?;
        let mut cooldowns: HashMap<(u32, u32), (u32, u32)> =
            HashMap::with_capacity(cooldown_rows.len());
        for row in cooldown_rows {
            let cooldown_min = u32::try_from(row.cooldownmin.unsigned_abs()).unwrap_or(u32::MAX);
            let cooldown_max = u32::try_from(row.cooldownmax.unsigned_abs()).unwrap_or(u32::MAX);
            if cooldown_min == 0 && cooldown_max == 0 {
                continue; // redundant entry — upstream skips both-zero cooldowns
            }
            let spell_id = u32::try_from(row.spellid.unsigned_abs()).unwrap_or(u32::MAX);
            cooldowns.insert(
                (row.entry.unsigned_abs(), spell_id),
                (cooldown_min, cooldown_max),
            );
        }
        Ok(cooldowns)
    }
}

/// The interval between spell-list "turns" while in combat. upstream: `UnitAI::UpdateSpellLists`
/// resets `GENERIC_ACTION_SPELL_LIST` to 1200 ms.
pub const TURN_INTERVAL: Duration = Duration::from_millis(1200);

/// One in-combat creature's live spell-list firing state: the active list, the next turn time, and
/// the per-position earliest next-cast time (our cooldown proxy). Created when a creature with a
/// list is first seen in combat, dropped on evade/death. upstream: the `m_spellListCooldown` turn
/// gate plus the unit cooldown map that `UnitAI::UpdateSpellLists` checks via `IsSpellReady`.
#[derive(Debug)]
pub struct SpellListRunner {
    /// The list currently in effect (a phased boss may swap it via `set_spell_list`).
    pub list_id: u32,
    /// When the next turn may run.
    next_turn: Instant,
    /// Per-position earliest next-cast time. A position absent from the map is ready now.
    ready: HashMap<u32, Instant>,
}

impl SpellListRunner {
    /// Moves the turn clock and every position's cooldown `by` further out, for the time the
    /// creature's AI did not run: upstream counts these down in `UpdateAI`.
    pub fn postpone(&mut self, by: Duration) {
        self.next_turn += by;
        for at in self.ready.values_mut() {
            *at += by;
        }
    }

    /// Creates a runner for `list` entering combat at `now`, seeding each position's first-cast
    /// delay with `urand(initial_min, initial_max)`. upstream: `UnitAI::AddInitialCooldowns`.
    #[must_use]
    pub fn new(list_id: u32, list: &SpellList, now: Instant) -> Self {
        let mut ready = HashMap::with_capacity(list.spells.len());
        let mut rng = rand::rng();
        for spell in &list.spells {
            let delay = urand(&mut rng, spell.initial_min, spell.initial_max);
            if delay != 0 {
                ready.insert(
                    spell.position,
                    now + Duration::from_millis(u64::from(delay)),
                );
            }
        }
        Self {
            list_id,
            next_turn: now,
            ready,
        }
    }

    /// Whether a turn may run now, consuming the gate (advances `next_turn` by [`TURN_INTERVAL`]).
    /// upstream: the `m_spellListCooldown` flag reset on the 1200 ms timer.
    pub fn take_turn(&mut self, now: Instant) -> bool {
        if now < self.next_turn {
            return false;
        }
        self.next_turn = now + TURN_INTERVAL;
        true
    }

    /// Whether `position` is off cooldown at `now`. upstream: `Unit::IsSpellReady`.
    #[must_use]
    pub fn ready_at(&self, position: u32, now: Instant) -> bool {
        self.ready.get(&position).is_none_or(|&at| now >= at)
    }

    /// Arms `position`'s recast cooldown after a cast. The delay is `urand(repeat_min, repeat_max)`
    /// from the spell row, unless `override_range` carries a `creature_cooldowns` override for this
    /// `(entry, spell)`, in which case `urand` rolls over that instead. upstream:
    /// `Creature::GetSpellCooldown` returning `urand(RepeatMin, RepeatMax)`, with
    /// `Creature::AddCooldown` substituting `ObjectMgr::GetCreatureCooldown` when one is defined.
    pub fn arm_repeat(
        &mut self,
        spell: &SpellListSpell,
        override_range: Option<(u32, u32)>,
        now: Instant,
    ) {
        let (lo, hi) = override_range.unwrap_or((spell.repeat_min, spell.repeat_max));
        let delay = urand(&mut rand::rng(), lo, hi);
        self.ready.insert(
            spell.position,
            now + Duration::from_millis(u64::from(delay)),
        );
    }
}

/// `urand(lo, hi)` inclusive, tolerating `lo > hi` (returns `lo`). upstream: `urand`.
fn urand(rng: &mut impl Rng, lo: u32, hi: u32) -> u32 {
    if hi <= lo {
        lo
    } else {
        rng.random_range(lo..=hi)
    }
}

/// The order in which a turn's blocking spells are tried, given their `probabilities` and a
/// pre-rolled `roll`: the entry whose cumulative-probability window contains `roll` first, then the
/// entries after it, then the ones before it. The caller casts down this order and stops at the
/// first cast that goes off. With a `roll` of `-1` (used when every probability is zero) the order
/// is plain position priority. The caller shuffles the slice first when the sum is non-zero, so a
/// fixed `roll` still spreads across equal weights.
///
/// This is the subtract-walk of `UnitAI::UpdateSpellLists`' do-while: once `spellRoll` falls below
/// one entry's probability it stays below every later one, so a refused cast hands the turn to
/// the next entry, and a second pass picks up the entries the first one skipped. Upstream keeps
/// walking after a cast succeeds; the caller stops instead — `UPSTREAM_BUGS.md` (A spell list's
/// blocking roll casts every eligible spell after the rolled one).
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::UpdateSpellLists` (:1266-1286)
#[must_use]
pub fn blocking_attempt_order(probabilities: &[u32], roll: i32) -> Vec<usize> {
    let mut remaining = roll;
    // A roll past the cumulative sum (impossible for `irand(0, sum - 1)`) picks nothing on the first
    // pass, so the second pass tries every entry in position order.
    let mut first = 0;
    for (index, &probability) in probabilities.iter().enumerate() {
        let probability = i32::try_from(probability).unwrap_or(i32::MAX);
        if remaining < probability {
            first = index;
            break;
        }
        remaining = remaining.saturating_sub(probability);
    }
    (first..probabilities.len()).chain(0..first).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_selection_picks_first_when_all_zero() {
        // Arrange: every probability zero ⇒ roll is -1 (position priority).
        let probabilities = [0, 0, 0];

        // Act
        let order = blocking_attempt_order(&probabilities, -1);

        // Assert
        assert_eq!(order, vec![0, 1, 2]);
    }

    #[test]
    fn weighted_selection_lands_in_the_cumulative_window() {
        // Arrange: weights 10/20/30, windows [0,10) [10,30) [30,60).
        let probabilities = [10, 20, 30];

        // Act + Assert: a roll in each window tries that entry first, then the ones after it, then
        // the ones before it.
        assert_eq!(blocking_attempt_order(&probabilities, 0), vec![0, 1, 2]);
        assert_eq!(blocking_attempt_order(&probabilities, 9), vec![0, 1, 2]);
        assert_eq!(blocking_attempt_order(&probabilities, 10), vec![1, 2, 0]);
        assert_eq!(blocking_attempt_order(&probabilities, 29), vec![1, 2, 0]);
        assert_eq!(blocking_attempt_order(&probabilities, 30), vec![2, 0, 1]);
        assert_eq!(blocking_attempt_order(&probabilities, 59), vec![2, 0, 1]);
    }

    #[test]
    fn empty_candidate_set_selects_nothing() {
        // Arrange / Act / Assert
        assert!(blocking_attempt_order(&[], -1).is_empty());
    }

    #[test]
    fn runner_seeds_and_arms_cooldowns() {
        // Arrange: a one-spell list with a fixed initial + repeat delay.
        let spell = SpellListSpell {
            position: 0,
            spell_id: 100,
            flags: 0,
            combat_condition: -1,
            target: SpellListTargeting::NONE,
            script_id: 0,
            availability: 100,
            probability: 0,
            initial_min: 1000,
            initial_max: 1000,
            repeat_min: 5000,
            repeat_max: 5000,
            disabled_for_ai: false,
        };
        let list = SpellList {
            name: String::new(),
            support_chance: 0,
            ranged_chance: 0,
            spells: vec![spell],
        };
        let now = Instant::now();

        // Act: the initial cooldown holds the spell for ~1s.
        let mut runner = SpellListRunner::new(7, &list, now);

        // Assert
        assert_eq!(runner.list_id, 7);
        assert!(!runner.ready_at(0, now));
        assert!(runner.ready_at(0, now + Duration::from_secs(1)));

        // Act: arming the repeat pushes it out ~5s.
        runner.arm_repeat(&spell, None, now);

        // Assert
        assert!(!runner.ready_at(0, now + Duration::from_millis(4999)));
        assert!(runner.ready_at(0, now + Duration::from_secs(5)));
    }

    #[test]
    fn cooldown_override_replaces_the_repeat_delay() {
        // Arrange: a spell whose row repeat is 5s, with a creature_cooldowns override of 8s.
        let spell = SpellListSpell {
            position: 0,
            spell_id: 100,
            flags: 0,
            combat_condition: -1,
            target: SpellListTargeting::NONE,
            script_id: 0,
            availability: 100,
            probability: 0,
            initial_min: 0,
            initial_max: 0,
            repeat_min: 5000,
            repeat_max: 5000,
            disabled_for_ai: false,
        };
        let list = SpellList {
            name: String::new(),
            support_chance: 0,
            ranged_chance: 0,
            spells: vec![spell],
        };
        let now = Instant::now();
        let mut runner = SpellListRunner::new(7, &list, now);

        // Act: the override range wins over the row's repeat values.
        runner.arm_repeat(&spell, Some((8000, 8000)), now);

        // Assert: held until 8s, not the row's 5s.
        assert!(!runner.ready_at(0, now + Duration::from_millis(7999)));
        assert!(runner.ready_at(0, now + Duration::from_secs(8)));
    }
}
