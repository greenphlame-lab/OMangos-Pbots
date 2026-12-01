//! `Unit::SelectAttackingTarget` — picking a unit off a creature's threat list by position and
//! filter — and the `MeetsSelectAttackingRequirement` predicate every pick runs through.
//!
//! The selection walks the threat list in threat order (highest first), skipping `position`
//! entries from the head (or, for `BottomAggro`, from the tail), and keeps only the candidates the
//! predicate admits. A pick with neither `SELECT_FLAG_*` bits nor a spell admits every unit on the
//! list; a pick for a spell additionally refuses an untargetable unit, one outside the spell's
//! line of sight, and one outside the spell's range (or, with `SELECT_FLAG_USE_EFFECT_RADIUS`, its
//! effect-0 radius around the caster).
//!
//! **Upstream bug fixed, not mirrored.** `ATTACKING_TARGET_BOTTOMAGGRO` advances a reverse
//! iterator but dereferences the FORWARD one (`GetMap()->GetUnit((*itr)->getUnitGuid())` inside
//! the `ritr` loop), so it returns the top-threat unit — the very opposite of "dead last on
//! aggro" — whenever that unit passes the filter. Here the reverse walk reads what it walks. See
//! `docs/porting/UPSTREAM_BUGS.md`.
//!
//! upstream: classic/src/game/Entities/Unit.cpp `Unit::SelectAttackingTarget` (:12208-12316) and
//! `Unit::MeetsSelectAttackingRequirement` (:12086-12201)

use shared::ObjectGuid;

use super::{MapState, distance_3d, ranged_mode};
use crate::entities::Entity;
use crate::spells::SpellTemplate;

/// `SelectFlags`. upstream: classic/src/game/Entities/Unit.h `SelectFlags` (:1028-1048).
pub(crate) mod select_flag {
    /// The candidate must be in the selector's line of sight.
    pub(crate) const IN_LOS: u32 = 0x0001;
    /// Only a player (not a pet, not a creature).
    pub(crate) const PLAYER: u32 = 0x0002;
    /// Only a unit whose power type is mana.
    pub(crate) const POWER_MANA: u32 = 0x0004;
    /// Only a unit whose power type is rage.
    pub(crate) const POWER_RAGE: u32 = 0x0008;
    /// Only a unit whose power type is energy.
    pub(crate) const POWER_ENERGY: u32 = 0x0010;
    /// Only a unit inside melee reach.
    pub(crate) const IN_MELEE_RANGE: u32 = 0x0040;
    /// Only a unit outside melee reach.
    pub(crate) const NOT_IN_MELEE_RANGE: u32 = 0x0080;
    /// Only a unit that carries the spell's aura.
    pub(crate) const HAS_AURA: u32 = 0x0100;
    /// Only a unit that does not carry the spell's aura.
    pub(crate) const NOT_AURA: u32 = 0x0200;
    /// Only a unit inside the `[min, max]` window of the params (combat-reach distance).
    pub(crate) const RANGE_RANGE: u32 = 0x0400;
    /// As [`RANGE_RANGE`], measured from the target against its own reach only.
    pub(crate) const RANGE_AOE_RANGE: u32 = 0x0800;
    /// Only a unit whose power type is not mana.
    pub(crate) const POWER_NOT_MANA: u32 = 0x1000;
    /// The spell's effect-0 radius around the caster replaces its range.
    pub(crate) const USE_EFFECT_RADIUS: u32 = 0x2000;
    /// Never the current victim.
    pub(crate) const SKIP_TANK: u32 = 0x4000;
    /// Only a unit that is casting a non-melee spell.
    pub(crate) const CASTING: u32 = 0x8000;
    /// Never the unit named in the params.
    pub(crate) const SKIP_CUSTOM: u32 = 0x1_0000;
    /// As [`USE_EFFECT_RADIUS`], with the effect-0 radius of the spell's effect-0 TRIGGERED spell.
    pub(crate) const USE_EFFECT_RADIUS_OF_TRIGGERED_SPELL: u32 = 0x4_0000;
}

/// `AttackingTarget`: which end of the (filtered) threat list a pick reads.
/// upstream: classic/src/game/Entities/Unit.h `AttackingTarget` (:1018-1026).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttackingTarget {
    /// A uniformly random admitted unit at or after `position`.
    Random,
    /// The first admitted unit at or after `position`, highest threat first.
    TopAggro,
    /// The first admitted unit at or after `position`, lowest threat first.
    BottomAggro,
    /// The `position`-th nearest admitted unit.
    NearestBy,
    /// The `position`-th farthest admitted unit.
    FarthestAway,
}

/// `SelectAttackingTargetParams`: the range window of `RANGE_RANGE` / `RANGE_AOE_RANGE` and the
/// unit `SKIP_CUSTOM` excludes. upstream: classic/src/game/Entities/Unit.h (:1050).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SelectParams {
    /// `range.minRange`.
    pub(crate) min_range: f32,
    /// `range.maxRange`.
    pub(crate) max_range: f32,
    /// `skip.guid`.
    pub(crate) skip: Option<ObjectGuid>,
    /// `unitConditionId`: a `unit_condition` each candidate must meet (judged against the
    /// selector), `0` for none.
    pub(crate) unit_condition: i32,
}

/// `SPELL_RANGE_IDX_ANYWHERE` — `SpellRange.dbc` row 13. upstream: SharedDefines.h (:529).
const SPELL_RANGE_IDX_ANYWHERE: u32 = 13;
/// `SPELL_RANGE_IDX_COMBAT` — `SpellRange.dbc` row 2. upstream: SharedDefines.h (:528).
const SPELL_RANGE_IDX_COMBAT: u32 = 2;
/// `UNIT_FLAG_UNTARGETABLE`. upstream: classic/src/game/Entities/Unit.h (:482).
const UNIT_FLAG_UNTARGETABLE: u32 = 0x0001_0000;
/// `SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT`. upstream: SpellDefines.h (:104).
const SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT: u32 = 0x0000_0004;
/// `SPELL_ATTR_EX3_ONLY_ON_PLAYER`. upstream: SpellDefines.h (:146).
const SPELL_ATTR_EX3_ONLY_ON_PLAYER: u32 = 0x0000_0100;
/// `POWER_MANA`, `POWER_RAGE`, `POWER_ENERGY`. upstream: SharedDefines.h `Powers`.
const POWER_MANA: i32 = 0;
const POWER_RAGE: i32 = 1;
const POWER_ENERGY: i32 = 3;

/// Whether `spell` ignores line of sight altogether: three by-id exceptions and
/// `SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT`.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsIgnoreLosSpell` (:1400-1414)
pub(crate) fn is_ignore_los_spell(spell: &SpellTemplate) -> bool {
    matches!(spell.id, 8733 | 8735 | 24742)
        || spell.attributes_ex2 & SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT != 0
}

/// Whether a cast of `spell` ignores line of sight: its range is "anywhere" or the spell ignores
/// it outright. upstream: classic/src/game/Spells/SpellMgr.h `IsIgnoreLosSpellCast` (:1416-1419)
pub(crate) fn is_ignore_los_spell_cast(spell: &SpellTemplate) -> bool {
    spell.range_index == SPELL_RANGE_IDX_ANYWHERE || is_ignore_los_spell(spell)
}

impl MapState {
    /// `caster`'s threat list in threat order, highest first — the order `getThreatList()` keeps.
    /// Equal threat breaks on the guid, so the order is stable from one call to the next.
    ///
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatContainer::update` (the sort)
    pub(crate) fn threat_list_by_threat(&self, caster: ObjectGuid) -> Vec<ObjectGuid> {
        let Some(list) = self.sim.threat_state.table.get(&caster) else {
            return Vec::new();
        };
        let mut entries: Vec<(ObjectGuid, f32)> =
            list.iter().map(|(&guid, &threat)| (guid, threat)).collect();
        entries.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.raw().cmp(&b.0.raw())));
        entries.into_iter().map(|(guid, _)| guid).collect()
    }

    /// The power pool `unit` is using right now: a player's form/class pool, a creature's
    /// `power_type`. upstream: classic/src/game/Entities/Unit.h `Unit::GetPowerType`.
    pub(crate) fn unit_power_type(&self, unit: ObjectGuid) -> Option<i32> {
        match self.sim.map.get(unit)? {
            Entity::Player(player) => Some(player.power_type()),
            Entity::Creature(creature) => Some(i32::from(creature.power_type)),
            Entity::GameObject(_) => None,
        }
    }

    /// Picks a unit off `caster`'s threat list. See the [module documentation](self).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SelectAttackingTarget` (:12208-12316)
    pub(crate) fn select_attacking_target(
        &self,
        caster: ObjectGuid,
        kind: AttackingTarget,
        position: usize,
        spell: Option<&SpellTemplate>,
        flags: u32,
        params: SelectParams,
    ) -> Option<ObjectGuid> {
        let list = self.threat_list_by_threat(caster);
        if list.is_empty() || position >= list.len() {
            return None;
        }
        // `GetMap()->GetUnit(guid)` — a reference whose unit has left the map is skipped.
        let admits = |guid: ObjectGuid| {
            self.sim.map.get(guid).is_some()
                && ((flags == 0 && spell.is_none())
                    || self.meets_select_attacking_requirement(caster, guid, spell, flags, params))
        };
        match kind {
            AttackingTarget::Random => {
                use rand::seq::IndexedRandom;
                let suitable: Vec<ObjectGuid> = list
                    .iter()
                    .skip(position)
                    .copied()
                    .filter(|&guid| admits(guid))
                    .collect();
                suitable.choose(&mut rand::rng()).copied()
            }
            AttackingTarget::TopAggro => list
                .iter()
                .skip(position)
                .copied()
                .find(|&guid| admits(guid)),
            AttackingTarget::BottomAggro => list
                .iter()
                .rev()
                .skip(position)
                .copied()
                .find(|&guid| admits(guid)),
            AttackingTarget::NearestBy | AttackingTarget::FarthestAway => {
                let origin = self.sim.map.get(caster).map(Entity::position)?;
                let mut suitable: Vec<(ObjectGuid, f32)> = list
                    .iter()
                    .copied()
                    .filter(|&guid| admits(guid))
                    .filter_map(|guid| {
                        let at = self.sim.map.get(guid).map(Entity::position)?;
                        Some((guid, distance_3d(&origin, &at)))
                    })
                    .collect();
                if position >= suitable.len() {
                    return None;
                }
                if kind == AttackingTarget::NearestBy {
                    suitable.sort_by(|a, b| a.1.total_cmp(&b.1));
                } else {
                    suitable.sort_by(|a, b| b.1.total_cmp(&a.1));
                }
                suitable.get(position).map(|&(guid, _)| guid)
            }
        }
    }

    /// Whether `target` passes a selection's flags and, when the pick is for a spell, the spell's
    /// targetability, line of sight and range.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeetsSelectAttackingRequirement`
    /// (:12086-12201)
    #[expect(
        clippy::too_many_lines,
        reason = "one early-out per SELECT_FLAG and spell gate, in upstream's order"
    )]
    pub(crate) fn meets_select_attacking_requirement(
        &self,
        caster: ObjectGuid,
        target: ObjectGuid,
        spell: Option<&SpellTemplate>,
        flags: u32,
        params: SelectParams,
    ) -> bool {
        use select_flag as f;
        let Some(entity) = self.sim.map.get(target) else {
            return false;
        };
        let combat_reach_distance = |from: ObjectGuid, to: ObjectGuid, both: bool| {
            let (Some(a), Some(b)) = (
                self.sim.map.get(from).map(Entity::position),
                self.sim.map.get(to).map(Entity::position),
            ) else {
                return f32::MAX;
            };
            let reach = if both {
                self.combat_reach(from) + self.combat_reach(to)
            } else {
                self.combat_reach(from)
            };
            (distance_3d(&a, &b) - reach).max(0.0)
        };
        if flags != 0 {
            let power = self.unit_power_type(target);
            if flags & f::PLAYER != 0 && !target.is_player() {
                return false;
            }
            if flags & f::POWER_MANA != 0 && power != Some(POWER_MANA) {
                return false;
            }
            if flags & f::POWER_RAGE != 0 && power != Some(POWER_RAGE) {
                return false;
            }
            if flags & f::POWER_ENERGY != 0 && power != Some(POWER_ENERGY) {
                return false;
            }
            if flags & f::IN_MELEE_RANGE != 0
                && !ranged_mode::can_reach_with_melee_attack(self, caster, target, 0.0)
            {
                return false;
            }
            if flags & f::NOT_IN_MELEE_RANGE != 0
                && ranged_mode::can_reach_with_melee_attack(self, caster, target, 0.0)
            {
                return false;
            }
            if flags & f::IN_LOS != 0 && !self.within_los_loaded(caster, target, true) {
                return false;
            }
            if entity.health() == 0 {
                return false;
            }
            if flags & f::RANGE_RANGE != 0 {
                let dist = combat_reach_distance(caster, target, true);
                if dist > params.max_range || dist < params.min_range {
                    return false;
                }
            }
            if flags & f::RANGE_AOE_RANGE != 0 {
                let dist = combat_reach_distance(target, caster, false);
                if dist > params.max_range || dist < params.min_range {
                    return false;
                }
            }
            if flags & f::POWER_NOT_MANA != 0 && power == Some(POWER_MANA) {
                return false;
            }
            if flags & f::SKIP_TANK != 0
                && self.sim.melee.state.get(&caster).map(|s| s.target) == Some(target)
            {
                return false;
            }
            if flags & f::SKIP_CUSTOM != 0 && params.skip == Some(target) {
                return false;
            }
            // upstream: classic/src/game/Entities/Unit.cpp `Unit::MeetsSelectAttackingRequirement`
            // (:12137, `!target->IsNonMeleeSpellCasted(false)`)
            if flags & f::CASTING != 0 && !self.is_non_melee_spell_casted(target) {
                return false;
            }
        }
        // `unitConditionId`. Upstream tests it only AFTER the spell block, every arm of which
        // returns, so for a pick made for a spell — every spell-list row — the condition is never
        // read and a "random player with a dispellable magic debuff" row picks any player at all
        // (`UPSTREAM_BUGS.md` U56). Here it gates the candidate either way.
        // upstream: `if (unitConditionId && !sObjectMgr.IsUnitConditionSatisfied(unitConditionId,
        // target, this)) return false;`
        if params.unit_condition != 0
            && !self.unit_condition_met(params.unit_condition, target, caster)
        {
            return false;
        }
        let Some(spell) = spell else {
            return true;
        };
        if entity.unit_flags() & UNIT_FLAG_UNTARGETABLE != 0 {
            return false;
        }
        let has_aura = self
            .sim
            .aura
            .book
            .of(target)
            .iter()
            .any(|aura| aura.spell == spell.id);
        if flags & f::HAS_AURA != 0 && !has_aura {
            return false;
        }
        if flags & f::NOT_AURA != 0 && has_aura {
            return false;
        }
        if spell.attributes_ex3 & SPELL_ATTR_EX3_ONLY_ON_PLAYER != 0 && !target.is_player() {
            return false;
        }
        if !is_ignore_los_spell_cast(spell) && !self.within_los_loaded(caster, target, true) {
            return false;
        }
        match spell.range_index {
            SPELL_RANGE_IDX_ANYWHERE => return true,
            SPELL_RANGE_IDX_COMBAT => {
                return ranged_mode::can_reach_with_melee_attack(self, caster, target, 0.0);
            }
            _ => {}
        }
        if flags & (f::USE_EFFECT_RADIUS | f::USE_EFFECT_RADIUS_OF_TRIGGERED_SPELL) != 0 {
            let radius_index = if flags & f::USE_EFFECT_RADIUS_OF_TRIGGERED_SPELL != 0 {
                // `sSpellTemplate.LookupEntry(spellInfo->EffectTriggerSpell[0])`.
                self.sim
                    .spell_store
                    .get(spell.effect_trigger_spell[0])
                    .map_or(0, |triggered| triggered.radius_index[0])
            } else {
                spell.radius_index[0]
            };
            let radius = self.sim.dbc.spell_radius(radius_index);
            return combat_reach_distance(target, caster, false) < radius;
        }
        let max_range = self.sim.dbc.spell_range_max(spell.range_index);
        let min_range = self.sim.dbc.spell_range_min(spell.range_index);
        let dist = combat_reach_distance(caster, target, true);
        dist < max_range && dist >= min_range
    }
}
