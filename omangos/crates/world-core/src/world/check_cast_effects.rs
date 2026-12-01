//! `Spell::CheckCast`'s per-effect and per-aura switches, shared by every cast that reaches them.
//! Upstream runs both switches for every cast — no arm is held behind `!m_IsTriggeredSpell` except
//! the mount arm's map rung — so a player's own cast, a creature's untriggered cast, a proc, an
//! aura's trigger and a script's triggered cast are all refused by them alike: Execute and Hammer
//! of Wrath above a fifth of the target's health, a Distract whose every foe is already fighting, a
//! summon while a pet is out, a charge or leap while rooted, a charm by a charmed caster, a mount in
//! deep water, and the rest.
//!
//! [`MapState::effect_switch_refusal`] is asked by the triggered check
//! ([`MapState::triggered_check_cast_refusal`]) after the spell focus, and by a player's own cast
//! ([`cast_state::begin_cast_with_trade_slot`]) and a creature's untriggered cast
//! (`MapState::start_creature_cast`) after `CheckPower` and `CheckCasterAuras` — where the
//! reference runs the switches — and always before the spell's own script. A
//! `TRIGGERED_CHANNEL_ONLY` cast has left `CheckCast` before them (`m_channelOnly`).
//!
//! Every arm that reads `m_caster` dereferences it unguarded except the leap's; a gameobject's
//! triggered cast (`m_caster == nullptr`) reads here as a caster that is no player and holds no
//! pet, charm, charmer, root or taxi — `UPSTREAM_BUGS.md` (A gameobject's triggered cast reaches
//! the cast check's effect and aura arms through its absent unit caster).
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5163-5167, :5185-5760,
//! :5762-5960, :5984-5999)

use shared::ObjectGuid;

use super::cast_state::{self, SummonPetRefusal, TameRefusal};
use super::{Entity, MapKind, MapState};
use crate::auras;
use crate::environment;
use crate::spells::{self, CastFailure as Reason, SpellTemplate};

/// `SPELL_EFFECT_POWER_DRAIN`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:34)
const EFFECT_POWER_DRAIN: i32 = 8;
/// `SPELL_EFFECT_SCHOOL_DAMAGE`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:28)
const EFFECT_SCHOOL_DAMAGE: i32 = 2;
/// `SPELL_EFFECT_DUMMY`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:29)
const EFFECT_DUMMY: i32 = 3;
/// `SPELL_EFFECT_APPLY_AURA`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:32)
const EFFECT_APPLY_AURA: i32 = 6;
/// `SPELL_EFFECT_CREATE_ITEM`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:50)
const EFFECT_CREATE_ITEM: i32 = 24;
/// `SPELL_EFFECT_PERSISTENT_AREA_AURA`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:53)
const EFFECT_PERSISTENT_AREA_AURA: i32 = 27;
/// `SPELL_EFFECT_SUMMON`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:54)
const EFFECT_SUMMON: i32 = 28;
/// `SPELL_EFFECT_SUMMON_PLAYER`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:111)
const EFFECT_SUMMON_PLAYER: i32 = 85;
/// `SPELL_EFFECT_LEAP`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:55)
const EFFECT_LEAP: i32 = 29;
/// `SPELL_EFFECT_OPEN_LOCK`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:59)
const EFFECT_OPEN_LOCK: i32 = 33;
/// `SPELL_EFFECT_APPLY_AREA_AURA_PARTY`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:61)
const EFFECT_APPLY_AREA_AURA_PARTY: i32 = 35;
/// `SPELL_EFFECT_LEARN_SPELL`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:62)
const EFFECT_LEARN_SPELL: i32 = 36;
/// `SPELL_EFFECT_TELEPORT_UNITS_FACE_CASTER`. upstream: SpellEffectDefines.h (:69)
const EFFECT_TELEPORT_UNITS_FACE_CASTER: i32 = 43;
/// `SPELL_EFFECT_SUMMON_PET`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:82)
const EFFECT_SUMMON_PET: i32 = 56;
/// `SPELL_EFFECT_LEARN_PET_SPELL`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:83)
const EFFECT_LEARN_PET_SPELL: i32 = 57;
/// `SPELL_EFFECT_OPEN_LOCK_ITEM`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:85)
const EFFECT_OPEN_LOCK_ITEM: i32 = 59;
/// `SPELL_EFFECT_POWER_BURN`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:88)
const EFFECT_POWER_BURN: i32 = 62;
/// `SPELL_EFFECT_DISTRACT`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:95)
const EFFECT_DISTRACT: i32 = 69;
/// `SPELL_EFFECT_PICKPOCKET`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:97)
const EFFECT_PICKPOCKET: i32 = 71;
/// `SPELL_EFFECT_SUMMON_POSSESSED`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:99)
const EFFECT_SUMMON_POSSESSED: i32 = 73;
/// `SPELL_EFFECT_SUMMON_PHANTASM`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:119)
const EFFECT_SUMMON_PHANTASM: i32 = 93;
/// `SPELL_EFFECT_SKINNING`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:121)
const EFFECT_SKINNING: i32 = 95;
/// `SPELL_EFFECT_CHARGE`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:122)
const EFFECT_CHARGE: i32 = 96;
/// `SPELL_EFFECT_FEED_PET`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:127)
const EFFECT_FEED_PET: i32 = 101;
/// `SPELL_EFFECT_SUMMON_DEAD_PET`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:135)
const EFFECT_SUMMON_DEAD_PET: i32 = 109;
/// `SPELL_EFFECT_SUMMON_DEMON`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:138)
const EFFECT_SUMMON_DEMON: i32 = 112;
/// `SPELL_EFFECT_APPLY_AREA_AURA_PET`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:145)
const EFFECT_APPLY_AREA_AURA_PET: i32 = 119;

/// `SPELL_AURA_MOD_POSSESS`. upstream: classic/src/game/Spells/SpellAuraDefines.h (:44)
const AURA_MOD_POSSESS: u32 = 2;
/// `SPELL_AURA_MOD_CHARM`. upstream: classic/src/game/Spells/SpellAuraDefines.h (:61)
const AURA_MOD_CHARM: u32 = 6;
/// `SPELL_AURA_PERIODIC_MANA_LEECH`. upstream: classic/src/game/Spells/SpellAuraDefines.h (:199)
const AURA_PERIODIC_MANA_LEECH: u32 = 64;
/// `SPELL_AURA_WATER_WALK`. upstream: classic/src/game/Spells/SpellAuraDefines.h (:239)
const AURA_WATER_WALK: u32 = 104;
/// `SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS`. upstream: SpellAuraDefines.h (:262)
const AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS: u32 = 127;
/// `SPELL_AURA_MOD_POSSESS_PET`. upstream: classic/src/game/Spells/SpellAuraDefines.h (:263)
const AURA_MOD_POSSESS_PET: u32 = 128;
/// `SPELL_AURA_AOE_CHARM`. upstream: classic/src/game/Spells/SpellAuraDefines.h (:312)
const AURA_AOE_CHARM: u32 = 177;

/// `SPELL_ATTR_EX_DISMISS_PET_FIRST`. upstream: classic/src/game/Spells/SpellDefines.h (:66)
const SPELL_ATTR_EX_DISMISS_PET_FIRST: u32 = 0x0000_0001;

/// Awaken Lazy Peon. upstream: the `m_spellInfo->Id == 19938` arm
const AWAKEN_LAZY_PEON: u32 = 19938;
/// Lazy Peon Sleep, the aura a peon must be under. upstream: `HasAura(17743)`
const LAZY_PEON_SLEEP: u32 = 17743;
/// The Lazy Peon creature. upstream: `GetEntry() != 10556`
const LAZY_PEON: u32 = 10556;
/// Cannibalize, the Forsaken racial. upstream: the `m_spellInfo->Id == 20577` arm
const CANNIBALIZE: u32 = 20_577;
/// `CREATURE_TYPEMASK_HUMANOID_OR_UNDEAD`: `1 << (HUMANOID - 1) | 1 << (UNDEAD - 1)`.
/// upstream: classic/src/game/Globals/SharedDefines.h (:2056)
const CREATURE_TYPEMASK_HUMANOID_OR_UNDEAD: u32 = (1 << 6) | (1 << 5);
/// Execute's `SpellIconID`. upstream: `m_spellInfo->SpellIconID == 1648`
const EXECUTE_ICON: u32 = 1648;
/// Holy Shock's `SpellIconID`. upstream: `m_spellInfo->SpellIconID == 156`
const HOLY_SHOCK_ICON: u32 = 156;
/// Hammer of Wrath's `SpellVisual`. upstream: `m_spellInfo->SpellVisual == 7250`
const HAMMER_OF_WRATH_VISUAL: u32 = 7250;
/// `POWER_MANA`. upstream: classic/src/game/Globals/SharedDefines.h `Powers`
const POWER_MANA: i32 = 0;
/// `M_PI_F`, `WorldObject::HasInArc`'s default arc.
const DEFAULT_ARC: f32 = std::f32::consts::PI;
/// Temple of Ahn'Qiraj, the only map its own mounts work on.
const AQ40_MAP: u32 = 531;
/// The area that refuses every mount (GM Island). upstream: `GetAreaId() == 35`
const NO_MOUNT_AREA: u32 = 35;

/// How the switches refuse a cast: an ordinary `SpellCastResult`, or `SPELL_FAILED_DONT_REPORT`
/// with the `SMSG_PET_TAME_FAILURE` byte the arm sent the player caster in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EffectRefusal {
    /// A reported `SpellCastResult`.
    Reason(Reason),
    /// `SPELL_FAILED_DONT_REPORT` after `SendPetTameFailure(byte)`.
    PetTameFailure(u8),
    /// No verdict yet: the summon arm's judgement of this summonee is the registry's, so the
    /// caller holds the cast — nothing paid or started — until it answers
    /// ([`MapState::hold_cast_for_summon_verdict`]).
    AwaitSummonVerdict(ObjectGuid),
}

impl From<Reason> for EffectRefusal {
    fn from(reason: Reason) -> Self {
        Self::Reason(reason)
    }
}

impl From<SummonPetRefusal> for EffectRefusal {
    fn from(refusal: SummonPetRefusal) -> Self {
        match refusal {
            SummonPetRefusal::Reported(reason) => Self::Reason(reason),
            SummonPetRefusal::Failure(byte) => Self::PetTameFailure(byte),
        }
    }
}

/// `IsAuraApplyEffect`: the effects that apply an aura holder.
/// upstream: classic/src/game/Spells/SpellMgr.h `IsAuraApplyEffect` (:77-88)
const fn is_aura_apply_effect(effect: i32) -> bool {
    matches!(
        effect,
        EFFECT_APPLY_AURA
            | EFFECT_PERSISTENT_AREA_AURA
            | EFFECT_APPLY_AREA_AURA_PARTY
            | EFFECT_APPLY_AREA_AURA_PET
    )
}

/// The cast's target block, as the switches read it.
#[derive(Debug, Clone, Copy)]
pub(super) struct EffectTargets {
    /// `m_targets.getUnitTarget()`: `None` for a cast naming no unit.
    pub(super) unit: Option<ObjectGuid>,
    /// The raw target the cast names — a gameobject for an open-lock cast at one.
    pub(super) named: ObjectGuid,
    /// `m_targets.getItemTarget()`.
    pub(super) item: Option<ObjectGuid>,
    /// `m_CastItem`: the item the spell is cast from, whose key way opens a lock.
    pub(super) cast_item: Option<ObjectGuid>,
    /// `CheckCast`'s `strict`: `true` when the cast starts, `false` when it completes, which adds
    /// the open-lock arm's in-use refusals and the skinning and gathering failure rolls.
    pub(super) strict: bool,
}

impl MapState {
    /// `Spell::CheckCast`'s effect switch, its aura switch and its no-active-pets refusal for a
    /// cast that names no trade slot (a triggered or a creature's cast); `None` lets the cast go on
    /// to the spell's script. `triggered` is `m_IsTriggeredSpell`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5185-5960, :5984-5999)
    pub(super) fn effect_switch_and_pets_refusal(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        targets: EffectTargets,
        triggered: bool,
    ) -> Option<EffectRefusal> {
        if let Some(refusal) = self.effect_switch_refusal(caster, spell, targets, triggered) {
            return Some(refusal);
        }
        // The trade-slot arm between them: a triggered or a creature's cast names no trade slot
        // (`TARGET_FLAG_TRADE_ITEM` comes only from a client's target block). The no-active-pets
        // arm asks the true caster. upstream: :5962-5999
        cast_state::no_active_pets_refusal(self, caster, spell).map(EffectRefusal::PetTameFailure)
    }

    /// `Spell::CheckCast`'s effect switch and its aura switch for the cast of `spell` by `caster`.
    /// `triggered` is `m_IsTriggeredSpell`, which only the mount arm's map rung reads.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5185-5960)
    pub(super) fn effect_switch_refusal(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        targets: EffectTargets,
        triggered: bool,
    ) -> Option<EffectRefusal> {
        for index in 0..spells::MAX_EFFECT_INDEX {
            if let Some(refusal) = self.effect_arm_refusal(caster, spell, targets, index, triggered)
            {
                return Some(refusal);
            }
        }
        for index in 0..spells::MAX_EFFECT_INDEX {
            if !is_aura_apply_effect(spell.effect.get(index).copied().unwrap_or(0)) {
                continue;
            }
            if let Some(reason) =
                self.aura_arm_refusal(caster, spell, targets.unit, index, triggered)
            {
                return Some(reason.into());
            }
        }
        None
    }

    /// One effect slot of the effect switch. upstream: classic/src/game/Spells/Spell.cpp
    /// `Spell::CheckCast` (:5185-5760)
    #[expect(
        clippy::too_many_lines,
        reason = "CheckCast's effect switch, one arm per effect in the reference's order"
    )]
    fn effect_arm_refusal(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        targets: EffectTargets,
        index: usize,
        triggered: bool,
    ) -> Option<EffectRefusal> {
        let effect = spell.effect.get(index).copied().unwrap_or(0);
        let unit_target = targets.unit;
        match effect {
            EFFECT_DUMMY => {
                if spell.id == AWAKEN_LAZY_PEON {
                    let sleeping_peon = unit_target.is_some_and(|peon| {
                        matches!(self.sim.map.get(peon), Some(Entity::Creature(c)) if c.entry == LAZY_PEON)
                            && self
                                .sim
                                .aura
                                .book
                                .of(peon)
                                .iter()
                                .any(|aura| aura.spell == LAZY_PEON_SLEEP)
                    });
                    if !sleeping_peon {
                        return Some(Reason::BAD_TARGETS.into());
                    }
                } else if spell.id == CANNIBALIZE {
                    // The corpse the searcher finds must pass `CheckTarget` — a player's corpse
                    // through its owner — or there is nothing edible.
                    let edible = self
                        .find_cannibalize_corpse(caster, spell)
                        .is_some_and(|eaten| {
                            super::unit_target_lists::check_target_alone(
                                self,
                                caster,
                                spell,
                                index,
                                targets.unit.unwrap_or(ObjectGuid::EMPTY),
                                triggered,
                                eaten,
                            )
                        });
                    if !edible {
                        return Some(Reason::NO_EDIBLE_CORPSES.into());
                    }
                } else if spell.icon_id == EXECUTE_ICON {
                    if unit_target.is_none_or(|target| self.above_fifth_of_health(target)) {
                        return Some(Reason::BAD_TARGETS.into());
                    }
                } else if spell.icon_id == HOLY_SHOCK_ICON {
                    let Some(target) = unit_target else {
                        return Some(Reason::BAD_TARGETS.into());
                    };
                    // "Prevents usage when cant neither attack or assist and not in front for
                    // shock attack".
                    if self.can_attack(caster, target) {
                        if !self.has_in_arc(caster, target, DEFAULT_ARC) {
                            return Some(Reason::UNIT_NOT_INFRONT.into());
                        }
                    } else if !self.can_assist_spell(caster, target) {
                        return Some(Reason::BAD_TARGETS.into());
                    }
                }
                None
            }
            EFFECT_DISTRACT => self
                .distract_refusal(caster, spell, index)
                .map(EffectRefusal::from),
            EFFECT_SCHOOL_DAMAGE => {
                if spell.spell_visual == HAMMER_OF_WRATH_VISUAL {
                    let Some(target) = unit_target else {
                        return Some(Reason::BAD_IMPLICIT_TARGETS.into());
                    };
                    if self.above_fifth_of_health(target) {
                        return Some(Reason::BAD_TARGETS.into());
                    }
                }
                // Conflagrate's arm (`SpellFamilyFlags & 0x200`, the caster's own Immolate on the
                // target) is the native `Conflagrate` spell script's `check_cast`, which this cast
                // reaches once the switches pass.
                None
            }
            EFFECT_CREATE_ITEM => self
                .create_item_refusal(caster, spell, unit_target, index)
                .map(EffectRefusal::from),
            cast_state::TAME_CREATURE_EFFECT => {
                // "Spell can be triggered, we need to check original caster prior to caster".
                let affective = self
                    .sim
                    .cast
                    .original_caster
                    .get(&(caster, spell.id))
                    .copied()
                    .unwrap_or(caster);
                match cast_state::tame_creature_refusal(
                    self,
                    affective,
                    unit_target.unwrap_or(ObjectGuid::EMPTY),
                )? {
                    TameRefusal::BadTargets => Some(Reason::BAD_TARGETS.into()),
                    TameRefusal::Failure(byte) => Some(EffectRefusal::PetTameFailure(byte)),
                }
            }
            EFFECT_LEARN_SPELL | EFFECT_LEARN_PET_SPELL => {
                cast_state::learn_pet_spell_refusal(self, caster, spell).map(EffectRefusal::from)
            }
            EFFECT_FEED_PET => cast_state::feed_pet_refusal(self, caster, spell, targets.item)
                .map(EffectRefusal::from),
            EFFECT_POWER_BURN | EFFECT_POWER_DRAIN => {
                // "Can be area effect, Check only for players and not check if target - caster".
                let target =
                    unit_target.filter(|&target| caster.is_player() && target != caster)?;
                let misc = spell.misc_value.get(index).copied().unwrap_or(0);
                (self.unit_power_type(target).unwrap_or(POWER_MANA) != misc)
                    .then_some(Reason::BAD_TARGETS.into())
            }
            EFFECT_CHARGE => {
                cast_state::charge_refusal(self, caster, spell, unit_target.unwrap_or(caster))
                    .map(EffectRefusal::from)
            }
            EFFECT_SKINNING => cast_state::skinning_refusal(
                self,
                caster,
                spell,
                unit_target.unwrap_or(ObjectGuid::EMPTY),
                targets.strict,
            )
            .map(EffectRefusal::from),
            EFFECT_OPEN_LOCK | EFFECT_OPEN_LOCK_ITEM => cast_state::open_lock_refusal(
                self,
                caster,
                spell,
                targets.named,
                targets.item,
                targets.cast_item,
                targets.strict,
            )
            .map(EffectRefusal::from),
            EFFECT_PICKPOCKET => cast_state::pickpocket_refusal(
                self,
                spell,
                unit_target.unwrap_or(ObjectGuid::EMPTY),
            )
            .map(EffectRefusal::from),
            EFFECT_SUMMON_DEAD_PET => {
                cast_state::revive_pet_refusal(self, caster, spell).map(EffectRefusal::from)
            }
            // "Don't make this check for SPELL_EFFECT_SUMMON_CRITTER, SPELL_EFFECT_SUMMON_WILD or
            // SPELL_EFFECT_SUMMON_GUARDIAN. These won't show up in m_caster->GetPetGUID()".
            EFFECT_SUMMON
            | EFFECT_SUMMON_POSSESSED
            | EFFECT_SUMMON_PHANTASM
            | EFFECT_SUMMON_DEMON => {
                if self.sim.controlled.has_active_pet(caster) {
                    return Some(Reason::ALREADY_HAVE_SUMMON.into());
                }
                if self.sim.controlled.has_charm(caster) {
                    return Some(Reason::ALREADY_HAVE_CHARM.into());
                }
                let entry = spell.misc_value.get(index).copied().unwrap_or(0);
                (spell.attributes_ex & SPELL_ATTR_EX_DISMISS_PET_FIRST != 0
                    && self.has_guardian_with_entry(caster, entry))
                .then_some(Reason::ALREADY_HAVE_SUMMON.into())
            }
            EFFECT_SUMMON_PET => {
                cast_state::summon_pet_refusal(self, caster, spell).map(EffectRefusal::from)
            }
            EFFECT_SUMMON_PLAYER => self.summon_player_refusal(caster, spell.id),
            EFFECT_LEAP | EFFECT_TELEPORT_UNITS_FACE_CASTER => {
                self.leap_refusal(caster, spell).map(EffectRefusal::from)
            }
            _ => None,
        }
    }

    /// `FindCorpseUsing<CannibalizeObjectCheck>`: the first thing within the spell's maximum range
    /// (its raw `SpellRange.dbc` maximum, padded by the caster's combat reach and the unit's) that
    /// `caster` could eat, answered as the unit `Spell::CheckTarget` then judges — a dead creature
    /// of humanoid or undead type, then a dead player or a player's corpse (its owner), none of
    /// them assistable by the caster nor flying a taxi. The grid pass (creatures) runs before the
    /// world pass (players and their corpses), as upstream's does; within a pass the nearest
    /// comes first, where upstream takes whichever its cell walk reaches first. Bones are never
    /// food, and a corpse whose owner is not on this map is passed by: its owner could only fail
    /// the target check's line of sight from another map, and with it on another map the
    /// searcher's order would put it last.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::FindCorpseUsing` (:513-531),
    /// classic/src/game/Grids/GridNotifiers.h `CannibalizeObjectCheck` (:548-573),
    /// classic/src/game/Grids/GridNotifiers.cpp `CannibalizeObjectCheck::operator()(Corpse*)`
    /// (:192-204)
    fn find_cannibalize_corpse(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
    ) -> Option<ObjectGuid> {
        let range = self.sim.dbc.spell_range_max(spell.range_index);
        let at = self.sim.map.get(caster)?.position();
        let edible_unit = |unit: ObjectGuid| {
            !self.can_assist_spell(caster, unit)
                && self.unit_is_dead(unit)
                && !self.on_taxi_flight(unit)
                && self.within_dist_in_map(caster, unit, range)
        };
        let distance = |to: &crate::entities::Position| {
            (to.x - at.x).powi(2) + (to.y - at.y).powi(2) + (to.z - at.z).powi(2)
        };
        let nearest = |found: &mut Vec<(f32, ObjectGuid)>| {
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            found.first().map(|&(_, guid)| guid)
        };
        let near = self.sim.map.entities_near(&at);
        let mut creatures: Vec<(f32, ObjectGuid)> = near
            .iter()
            .filter_map(|entity| match entity {
                Entity::Creature(creature)
                    if self.creature_type_mask(creature.guid)
                        & CREATURE_TYPEMASK_HUMANOID_OR_UNDEAD
                        != 0
                        && edible_unit(creature.guid) =>
                {
                    Some((distance(&creature.position), creature.guid))
                }
                _ => None,
            })
            .collect();
        if let Some(found) = nearest(&mut creatures) {
            return Some(found);
        }
        let mut world_objects: Vec<(f32, ObjectGuid)> = near
            .iter()
            .filter_map(|entity| match entity {
                Entity::Player(player) if edible_unit(player.guid) => {
                    Some((distance(&player.position), player.guid))
                }
                _ => None,
            })
            .collect();
        // A player's corpse: `Corpse::GetCombatReach()` is a world object's zero, so only the
        // caster's reach pads the range.
        let reach = range + self.combat_reach(caster);
        world_objects.extend(self.sim.corpse.corpses.values().filter_map(|corpse| {
            let owner = corpse.owner;
            let dist = distance(&corpse.position);
            (self.sim.map.get(owner).is_some()
                && !self.can_assist_spell(caster, owner)
                && corpse.position.map == at.map
                && dist < reach * reach)
                .then_some((dist, owner))
        }));
        nearest(&mut world_objects)
    }

    /// `GetHealth() > GetMaxHealth() * 0.2`: Execute's and Hammer of Wrath's health gate.
    fn above_fifth_of_health(&self, target: ObjectGuid) -> bool {
        self.sim
            .map
            .get(target)
            .is_none_or(|unit| f64::from(unit.health()) > f64::from(unit.max_health()) * 0.2)
    }

    /// `SPELL_EFFECT_DISTRACT`: "All nearby enemies must not be in combat". A cast carrying a
    /// destination gathers the units the caster may attack within the effect's radius of it; when
    /// there are some and every one is fighting, the cast is `SPELL_FAILED_TARGET_IN_COMBAT`.
    ///
    /// The gather is `FillAreaTargets(.., PUSH_DEST_CENTER, SPELL_TARGETS_AOE_ATTACKABLE)`: the
    /// notifier skips a taxi rider, measures a player-controlled caster's reach to a unit's hitbox
    /// edge, and admits what `CanAttackSpell` (as an area spell) admits.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5236-5260), classic/src/
    /// game/Spells/Spell.h `SpellNotifierCreatureAndPlayer::Visit`
    fn distract_refusal(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        index: usize,
    ) -> Option<Reason> {
        // `m_targetMask & (TARGET_FLAG_DEST_LOCATION | TARGET_FLAG_SOURCE_LOCATION)`; the sweep is
        // centred on the destination, which only a cast carrying one has.
        let has_source = self.sim.cast.sources.contains_key(&caster);
        let dest = self.sim.cast.dests.get(&caster).copied();
        if dest.is_none() && !has_source {
            return None;
        }
        let (x, y, z) = dest.unwrap_or_default();
        let radius = self
            .sim
            .dbc
            .spell_radius(spell.radius_index.get(index).copied().unwrap_or(0));
        let player_controlled = self.controlling_player(caster).is_player();
        let mut center = self.sim.map.get(caster)?.position();
        center.x = x;
        center.y = y;
        center.z = z;
        let mut found = false;
        for entity in self.sim.map.entities_near(&center) {
            let guid = entity.guid();
            if !guid.is_unit()
                || self.sim.respawn.respawns.contains_key(&guid)
                || self.on_taxi_flight(guid)
            {
                continue;
            }
            let at = entity.position();
            let reach = if player_controlled {
                self.combat_reach(guid)
            } else {
                0.0
            };
            let distance = ((at.x - x).powi(2) + (at.y - y).powi(2) + (at.z - z).powi(2)).sqrt();
            if distance > radius + reach || !self.can_attack_spell(caster, guid, true) {
                continue;
            }
            found = true;
            if !self.sim.unit_in_combat(guid.raw()) {
                return None;
            }
        }
        found.then_some(Reason::TARGET_IN_COMBAT)
    }

    /// `SPELL_EFFECT_CREATE_ITEM`: a unit target that is no player is refused unless the effect
    /// targets the caster (whose bags then take the item), and the item must fit — effect 0 only.
    ///
    /// The reference stores into `m_caster` cast to a `Player` without asking whether it is one; a
    /// creature caster that reaches that rung has no bags to ask, and the rung is passed — see
    /// `UPSTREAM_BUGS.md` (A gameobject's triggered cast reaches the cast check's effect and aura
    /// arms through its absent unit caster).
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5314-5336)
    fn create_item_refusal(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        unit_target: Option<ObjectGuid>,
        index: usize,
    ) -> Option<Reason> {
        let target = unit_target?;
        let caster_mode = |modes: &[u32; 3]| modes.get(index) == Some(&spells::TARGET_UNIT_CASTER);
        if !target.is_player()
            && !caster_mode(&spell.implicit_target_a)
            && !caster_mode(&spell.implicit_target_b)
        {
            return Some(Reason::BAD_TARGETS);
        }
        let receiver = if target.is_player() { target } else { caster };
        // "TODO: Partial application" — only effect 0 is sized.
        if index != 0 || !receiver.is_player() {
            return None;
        }
        let entry = spell.item_type.first().copied().unwrap_or(0);
        let count =
            spells::effect_count(spell, 0, 0, self.spell_rank_level(caster), &mut rand::rng());
        self.store_new_item_plan(receiver, entry, count, None, &[])
            .is_err()
            .then_some(Reason::TOO_MANY_OF_ITEM)
    }

    /// `Unit::FindGuardianWithEntry`: one of `owner`'s guardians is of creature `entry`.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::FindGuardianWithEntry`
    fn has_guardian_with_entry(&self, owner: ObjectGuid, entry: i32) -> bool {
        self.sim
            .summons
            .guardians
            .get(&owner)
            .is_some_and(|guardians| {
                guardians.iter().any(|&guardian| {
                    matches!(self.sim.map.get(guardian), Some(Entity::Creature(c))
                        if i64::from(c.entry) == i64::from(entry))
                })
            })
    }

    /// `SPELL_EFFECT_LEAP` / `SPELL_EFFECT_TELEPORT_UNITS_FACE_CASTER`: no caster or a caster on a
    /// taxi is `SPELL_FAILED_NOT_ON_TAXI`, a rooted one `SPELL_FAILED_ROOTED` (unless the spell
    /// purges its own root), a player on a transport `SPELL_FAILED_NOT_ON_TRANSPORT`, and a player
    /// in a battleground not yet under way `SPELL_FAILED_TRY_AGAIN`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5738-5757)
    fn leap_refusal(&self, caster: ObjectGuid, spell: &SpellTemplate) -> Option<Reason> {
        if !caster.is_unit() || self.on_taxi_flight(caster) {
            return Some(Reason::NOT_ON_TAXI);
        }
        if !cast_state::ignores_root(spell) && self.is_movement_rooted(caster) {
            return Some(Reason::ROOTED);
        }
        if let Some(Entity::Player(player)) = self.sim.map.get(caster) {
            if player.aboard.is_some() || player.elevator.is_some() {
                return Some(Reason::NOT_ON_TRANSPORT);
            }
            // "not allow use this effect at battleground until battleground start".
            if let MapKind::Battleground(bg) = &self.sim.kind
                && !bg.shared.in_progress()
            {
                return Some(Reason::TRY_AGAIN);
            }
        }
        None
    }

    /// One aura slot of the aura switch; `expected` is the slot's expected unit target
    /// (`GetPrefilledUnitTargetOrUnitTarget`, nothing being prefilled at `CheckCast`).
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5762-5960)
    fn aura_arm_refusal(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        expected: Option<ObjectGuid>,
        index: usize,
        triggered: bool,
    ) -> Option<Reason> {
        let dismiss_first = spell.attributes_ex & SPELL_ATTR_EX_DISMISS_PET_FIRST != 0;
        let has_charmer = |world: &Self, unit: ObjectGuid| world.charmer_of(unit).is_some();
        // The target rungs MOD_POSSESS and MOD_CHARM share.
        let charm_target_refusal = |world: &Self, target: ObjectGuid| -> Option<Reason> {
            if target == caster {
                return Some(Reason::BAD_TARGETS);
            }
            if has_charmer(world, target) {
                return Some(Reason::CHARMED);
            }
            let value = spells::effect_value_at(
                spell,
                index,
                0,
                world.spell_rank_level(caster),
                &mut rand::rng(),
            );
            if i32::from(world.sim.unit_level(target)) > value {
                return Some(Reason::HIGHLEVEL);
            }
            world
                .creator_owner(target)
                .is_some()
                .then_some(Reason::CANT_BE_CHARMED)
        };
        match spell.apply_aura.get(index).copied().unwrap_or(0) {
            AURA_MOD_POSSESS => {
                if !caster.is_player() {
                    return Some(Reason::UNKNOWN);
                }
                if !dismiss_first && self.sim.controlled.has_charm(caster) {
                    return Some(Reason::ALREADY_HAVE_CHARM);
                }
                if has_charmer(self, caster) {
                    return Some(Reason::CHARMED);
                }
                expected.and_then(|target| charm_target_refusal(self, target))
            }
            AURA_MOD_CHARM => {
                if !dismiss_first && caster.is_player() && self.sim.controlled.has_charm(caster) {
                    return Some(Reason::ALREADY_HAVE_CHARM);
                }
                if has_charmer(self, caster) {
                    return Some(Reason::CHARMED);
                }
                expected.and_then(|target| charm_target_refusal(self, target))
            }
            AURA_MOD_POSSESS_PET => {
                if !caster.is_player() {
                    return Some(Reason::UNKNOWN);
                }
                if self.sim.controlled.has_charm(caster) {
                    return Some(Reason::ALREADY_HAVE_CHARM);
                }
                if has_charmer(self, caster) {
                    return Some(Reason::CHARMED);
                }
                let Some(pet) = self.sim.controlled.active_pet_of(caster) else {
                    return Some(Reason::NO_PET);
                };
                has_charmer(self, pet).then_some(Reason::CHARMED)
            }
            AURA_AOE_CHARM => has_charmer(self, caster).then_some(Reason::CHARMED),
            auras::AURA_MOUNTED => self.mount_refusal(caster, spell, triggered),
            AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS => {
                let Some(target) = expected else {
                    return Some(Reason::BAD_IMPLICIT_TARGETS);
                };
                // "can be casted at non-friendly unit or own pet/charm".
                (!self.can_attack(caster, target)).then_some(Reason::TARGET_FRIENDLY)
            }
            AURA_WATER_WALK => {
                // "Player is not allowed to cast water walk on shapeshifted/mounted player".
                let target = expected?;
                let Some(Entity::Player(player)) = self.sim.map.get(target) else {
                    return None;
                };
                (player.shapeshift_form != 0
                    || self.sim.aura.book.has_kind(target, auras::AURA_MOUNTED))
                .then_some(Reason::BAD_TARGETS)
            }
            // The partial-application arms, refusing only once no effect is left.
            AURA_PERIODIC_MANA_LEECH | auras::AURA_MOD_DISARM => expected.and_then(|target| {
                cast_state::partial_application_refusal(self, caster, spell, target)
            }),
            _ => None,
        }
    }

    /// The `SPELL_AURA_MOUNTED` arm: deep water (any liquid for a caster that is no player), a
    /// transport deck, the Ahn'Qiraj-only mounts, the map's `mountallowed` (a player's untriggered
    /// cast only, and never for an Ahn'Qiraj mount inside the temple), area 35 and a disallowed
    /// form.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5853-5910) over
    /// classic/src/game/Maps/Map.cpp `Map::IsMountAllowed`
    fn mount_refusal(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        triggered: bool,
    ) -> Option<Reason> {
        let at = self.sim.map.get(caster)?.position();
        let in_water = self.unit_is_in_water_at(
            caster,
            super::Vector3d {
                x: at.x,
                y: at.y,
                z: at.z,
            },
        );
        let (high_liquid, on_transport, form, tracked_area) = match self.sim.map.get(caster) {
            Some(Entity::Player(player)) => (
                player.environment.flags() & environment::flag::HIGH_LIQUID != 0,
                player.aboard.is_some() || player.elevator.is_some(),
                player.shapeshift_form,
                Some(player.area_update_id),
            ),
            _ => (true, false, 0, None),
        };
        if in_water && high_liquid {
            return Some(Reason::ONLY_ABOVEWATER);
        }
        if on_transport {
            return Some(Reason::NO_MOUNTS_ALLOWED);
        }
        // `isAQ40Mounted`: the legendary Black Qiraji set inside the temple, and the four regular
        // temple mounts, which work nowhere else.
        let aq40_mounted = match spell.id {
            25_863 | 26_655 | 26_656 | 31_700 => self.sim.map_id == AQ40_MAP,
            25_953 | 26_054 | 26_055 | 26_056 => {
                if self.sim.map_id != AQ40_MAP {
                    return Some(Reason::NOT_HERE);
                }
                true
            }
            _ => false,
        };
        if caster.is_player()
            && !triggered
            && cast_state::map_refuses_mount(
                self.map_is_dungeon(),
                self.sim.mount_allowed,
                aq40_mounted,
            )
        {
            return Some(Reason::NO_MOUNTS_ALLOWED);
        }
        let area = match tracked_area {
            Some(area) => area,
            None => super::area_at_parts(
                self.nav.as_mut(),
                &mut self.sim.height,
                &self.sim.dbc,
                self.sim.map_id,
                at.x,
                at.y,
                at.z,
            )
            .unwrap_or(0),
        };
        if area == NO_MOUNT_AREA {
            return Some(Reason::NO_MOUNTS_ALLOWED);
        }
        cast_state::is_in_disallowed_mount_form(form).then_some(Reason::NOT_SHAPESHIFT)
    }
}

/// The `SMSG_PET_TAME_FAILURE` an arm sends a player caster in place of a cast result.
pub(super) fn send_pet_tame_failure(world: &MapState, caster: ObjectGuid, byte: u8) {
    if caster.is_player() {
        let (opcode, body) = wire::server::pet::pet_tame_failure(byte);
        world.send_raw(caster, opcode, body);
    }
}
