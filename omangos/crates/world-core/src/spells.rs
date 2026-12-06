//! Spell casting: the spell store, validation, and effect evaluation.
//!
//! upstream: classic/src/game/Spells/Spell.cpp (`Spell::prepare`/`cast`/`CheckCast`) and
//! SpellEffects.cpp (the per-effect handlers). Spell data comes from `vanilla.spell_template` —
//! the reference loads spells from this table, not `Spell.dbc` (and the `wow_dbc` crate's vanilla
//! `Spell` layout is missing `InterruptFlags`, shifting every later field, so the DBC path is
//! unusable). Cast times and ranges still come from their (correct) DBC tables by index.
//!
//! This module holds the pure pieces — what a cast costs, how long it takes, and what its effects
//! amount to — while the map task owns the live state (pending casts, global cooldown, combo
//! points) and packet emission.

use std::collections::HashMap;

use db::PgPool;
use dbc::Dbc;
use rand::Rng;

use crate::auras;
use crate::entities::Player;

mod cast_result;
#[cfg(test)]
mod cast_result_tests;
mod spell_miss;
#[cfg(test)]
mod spell_miss_tests;
pub use cast_result::CastFailure;
pub use spell_miss::SpellMiss;

// Spell effect ids. upstream: classic/src/game/Spells/SpellEffectDefines.h
const EFFECT_SCHOOL_DAMAGE: i32 = 2;
/// `SPELL_EFFECT_HEALTH_LEECH` (9) — the instant leech behind Death Coil and the creature
/// drain abilities: the rolled magnitude is dealt as direct spell damage (upstream runs it through
/// `SpellNonMeleeDamageLog`, the same pipeline a school-damage effect takes) and a share of the
/// damage actually dealt — `EffectMultipleValue` — heals the caster. Distinct from AURA 53
/// (`PERIODIC_LEECH`), which is a per-tick mechanic with its own multiplier defaulting.
/// upstream: `Spell::EffectHealthLeech`.
pub const EFFECT_HEALTH_LEECH: i32 = 9;
const EFFECT_HEAL: i32 = 10;
/// `SPELL_EFFECT_HEAL_MECHANICAL` (75) — a heal that only lands on a mechanical target. The
/// magnitude folds into the same heal pipeline as [`EFFECT_HEAL`]; the mechanical-target restriction
/// is the spell's `target_creature_type` mask, enforced at targeting. upstream:
/// `Spell::EffectHealMechanical`.
const EFFECT_HEAL_MECHANICAL: i32 = 75;
const EFFECT_WEAPON_DAMAGE_NOSCHOOL: i32 = 17;
const EFFECT_ENERGIZE: i32 = 30;
const EFFECT_WEAPON_PERCENT_DAMAGE: i32 = 31;
const EFFECT_WEAPON_DAMAGE: i32 = 58;
const EFFECT_ADD_COMBO_POINTS: i32 = 80;
const EFFECT_NORMALIZED_WEAPON_DMG: i32 = 121;
/// `SPELL_EFFECT_TELEPORT_UNITS`. upstream: SharedDefines.h.
pub const EFFECT_TELEPORT_UNITS: i32 = 5;

/// `TARGET_LOCATION_CASTER_HOME_BIND`. upstream: Spells/SpellTargetDefines.h.
const TARGET_HOME_BIND: u32 = 9;
/// `TARGET_LOCATION_DATABASE`: the dest comes from `spell_target_position`.
/// upstream: Spells/SpellTargetDefines.h.
pub const TARGET_LOCATION_DATABASE: u32 = 17;
/// `TARGET_LOCATION_CASTER_DEST`: the dest is the caster's own position.
/// upstream: Spells/SpellTargetDefines.h.
pub const TARGET_LOCATION_CASTER_DEST: u32 = 18;

/// `TARGET_UNIT_CASTER` (self-targeted effects). upstream: Spells/SpellTargetDefines.h.
pub const TARGET_UNIT_CASTER: u32 = 1;
/// `TARGET_NONE` — the row names no implicit target for this slot.
/// upstream: Spells/SpellTargetDefines.h.
pub const TARGET_NONE: u32 = 0;
/// `TARGET_UNIT_CASTER_PET`. upstream: Spells/SpellTargetDefines.h.
pub const TARGET_UNIT_CASTER_PET: u32 = 5;
/// `TARGET_UNIT_ENEMY`. upstream: Spells/SpellTargetDefines.h.
pub const TARGET_UNIT_ENEMY: u32 = 6;
/// `TARGET_UNIT` — any unit, i.e. whatever the cast named. upstream: Spells/SpellTargetDefines.h.
pub const TARGET_UNIT: u32 = 25;
/// `TARGET_UNIT_FRIEND_CHAIN_HEAL` — the friendly chain enumerator Chain Heal rides.
/// upstream: Spells/SpellTargetDefines.h.
pub const TARGET_UNIT_FRIEND_CHAIN_HEAL: u32 = 45;

/// `SPELL_EFFECT_APPLY_AURA`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:32)
const EFFECT_APPLY_AURA: i32 = 6;
/// `SPELL_EFFECT_SUMMON_CHANGE_ITEM` — the cast item turned into another item. upstream:
/// classic/src/game/Spells/SpellEffectDefines.h (:60)
pub const EFFECT_SUMMON_CHANGE_ITEM: i32 = 34;
/// `SPELL_EFFECT_APPLY_AREA_AURA_PARTY` — the party aura (Aspect of the Pack, the paladin auras,
/// Trueshot Aura). upstream: classic/src/game/Spells/SpellEffectDefines.h (:61)
pub const EFFECT_APPLY_AREA_AURA_PARTY: i32 = 35;

/// Whether `target_a` is a positive implicit target the *client* has to name a unit for, rather than
/// one the server auto-selects. These are the friendly single-target enumerators, and they are half
/// of what makes a spell a rank-selectable buff.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `IsExplicitPositiveTarget` (:358)
#[must_use]
pub fn is_explicit_positive_target(target_a: u32) -> bool {
    /// `TARGET_UNIT_FRIEND`.
    const TARGET_UNIT_FRIEND: u32 = 21;
    /// `TARGET_UNIT_PARTY`.
    const TARGET_UNIT_PARTY: u32 = 35;
    /// `TARGET_UNIT_RAID`.
    const TARGET_UNIT_RAID: u32 = 57;
    /// `TARGET_UNIT_RAID_AND_CLASS`.
    const TARGET_UNIT_RAID_AND_CLASS: u32 = 61;
    matches!(
        target_a,
        TARGET_UNIT_FRIEND
            | TARGET_UNIT_PARTY
            | TARGET_UNIT_FRIEND_CHAIN_HEAL
            | TARGET_UNIT_RAID
            | TARGET_UNIT_RAID_AND_CLASS
    )
}

/// Whether `target` is one of the friendly *area* enumerators — the other half of the buff shape
/// [`SpellStore::select_aura_rank_for_level`] looks for.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsAreaEffectPositiveTarget` (:839)
#[must_use]
pub fn is_area_effect_positive_target(target: u32) -> bool {
    /// `TARGET_ENUM_UNITS_PARTY_WITHIN_CASTER_RANGE`.
    const PARTY_WITHIN_CASTER_RANGE: u32 = 20;
    /// `TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC`.
    const FRIEND_AOE_AT_SRC_LOC: u32 = 30;
    /// `TARGET_ENUM_UNITS_FRIEND_AOE_AT_DEST_LOC`.
    const FRIEND_AOE_AT_DEST_LOC: u32 = 31;
    /// `TARGET_ENUM_UNITS_PARTY_AOE_AT_SRC_LOC`.
    const PARTY_AOE_AT_SRC_LOC: u32 = 33;
    /// `TARGET_ENUM_UNITS_PARTY_AOE_AT_DEST_LOC`.
    const PARTY_AOE_AT_DEST_LOC: u32 = 34;
    /// `TARGET_UNIT_FRIEND_AND_PARTY`.
    const FRIEND_AND_PARTY: u32 = 37;
    /// `TARGET_ENUM_UNITS_RAID_WITHIN_CASTER_RANGE`.
    const RAID_WITHIN_CASTER_RANGE: u32 = 56;
    /// `TARGET_UNIT_RAID_AND_CLASS`.
    const RAID_AND_CLASS: u32 = 61;
    matches!(
        target,
        PARTY_WITHIN_CASTER_RANGE
            | FRIEND_AOE_AT_SRC_LOC
            | FRIEND_AOE_AT_DEST_LOC
            | PARTY_AOE_AT_SRC_LOC
            | PARTY_AOE_AT_DEST_LOC
            | FRIEND_AND_PARTY
            | RAID_WITHIN_CASTER_RANGE
            | RAID_AND_CLASS
    )
}

/// `SPELL_ATTR_EX2_ALLOW_LOW_LEVEL_BUFF` (bit 3): the spell is exempt from the `SPELL_FAILED_LOWLEVEL`
/// gate, so it may be cast on a target more than ten levels below its own `spellLevel`.
/// upstream: classic/src/game/Spells/SpellDefines.h `SpellAttributesEx2` (:105)
pub const SPELL_ATTR_EX2_ALLOW_LOW_LEVEL_BUFF: u32 = 0x0000_0008;

/// `SPELL_ATTR_EX2_CANNOT_CAST_ON_TAPPED` (bit 6): a player may not target a creature tapped by
/// someone outside his group (Polymorph, Mind Control, Enslave Demon).
/// upstream: classic/src/game/Spells/SpellDefines.h `SpellAttributesEx2` (:108)
pub const SPELL_ATTR_EX2_CANNOT_CAST_ON_TAPPED: u32 = 0x0000_0040;

/// `TARGET_FLAG_DEST_LOCATION` (`0x00000040`) — the [`SpellTemplate::targets`] bit saying the cast
/// carries a ground destination (3 floats on the wire). A triggered spell without it gets no
/// destination at all, whatever the parent cast chose.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellCastTargetFlags`
pub const TARGET_FLAG_DEST_LOCATION: u32 = 0x0000_0040;

/// `TARGET_FLAG_SOURCE_LOCATION` (`0x00000020`) — the [`SpellTemplate::targets`] bit saying the
/// cast carries a source location apart from its casting object (3 floats on the wire).
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellCastTargetFlags` (:100)
pub const TARGET_FLAG_SOURCE_LOCATION: u32 = 0x0000_0020;

/// `SPELL_ATTR_COOLDOWN_ON_EVENT`: the cooldown starts when the aura fades (Stealth), not at
/// cast. upstream: SpellDefines.h.
pub const SPELL_ATTR_COOLDOWN_ON_EVENT: u32 = 0x0200_0000;

/// `SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED` (`AttributesEx` bit 5): the spell may be cast while stealthed
/// and casting it does not drop the caster's stealth. upstream: SpellDefines.h:71.
pub const SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED: u32 = 0x0000_0020;

/// `SPELL_ATTR_EX_ONLY_PEACEFUL_TARGETS` (`AttributesEx` bit 8): the target must not be in combat —
/// Sap, Distract, and the self-cast Invisibility spells. upstream: SpellDefines.h:74.
pub const SPELL_ATTR_EX_ONLY_PEACEFUL_TARGETS: u32 = 0x0000_0100;

/// `SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE` (`AttributesEx2` bit 14): casting the spell does not end
/// the caster's invisibility. upstream: SpellDefines.h:116.
pub const SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE: u32 = 0x0000_4000;

/// `SPELL_ATTR_IS_TRADESKILL` (bit 5): a trade-skill recipe — its cast time ignores the caster's
/// casting-speed modifier. upstream: SpellDefines.h:35.
pub const SPELL_ATTR_IS_TRADESKILL: u32 = 0x0000_0020;

/// `SPELL_ATTR_EX2_CANT_CRIT` (bit 29): the spell can never critically strike.
/// upstream: SpellDefines.h.
pub const SPELL_ATTR_EX2_CANT_CRIT: u32 = 0x2000_0000;

/// `SPELL_ATTR_HEARTBEAT_RESIST` (bit 30): a crowd-control aura of this spell rolls an early break
/// on a heartbeat — Polymorph, Frost Nova, Fear, Sap, Entangling Roots, Freezing Trap.
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_HEARTBEAT_RESIST`
pub const SPELL_ATTR_HEARTBEAT_RESIST: u32 = 0x4000_0000;

/// `SPELL_ATTR_EX_NO_THREAT` (bit 10): the spell generates no threat.
/// upstream: classic/src/game/Spells/SpellDefines.h (:76)
pub const SPELL_ATTR_EX_NO_THREAT: u32 = 0x0000_0400;

/// `SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE` (bit 21): a cast every listed unit answers immune to
/// fails `SPELL_FAILED_IMMUNE` instead of going off.
/// upstream: classic/src/game/Spells/SpellDefines.h (:123)
pub const SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE: u32 = 0x0020_0000;

/// `SPELL_ATTR_EX2_NO_INITIAL_THREAT` (bit 22).
/// upstream: classic/src/game/Spells/SpellDefines.h (:124)
pub const SPELL_ATTR_EX2_NO_INITIAL_THREAT: u32 = 0x0040_0000;

/// `SPELL_ATTR_EX4_CLASS_TRIGGER_ONLY_ON_TARGET` (bit 1): a `SPELL_AURA_ADD_TARGET_TRIGGER` aura
/// carrying it fires only on the cast's entry that is the aura's own holder.
/// upstream: classic/src/game/Spells/SpellDefines.h (:175)
pub const SPELL_ATTR_EX4_CLASS_TRIGGER_ONLY_ON_TARGET: u32 = 0x0000_0002;

/// `SPELL_ATTR_EX4_NO_HELPFUL_THREAT` (bit 3): a helpful spell that assists no threat.
/// upstream: classic/src/game/Spells/SpellDefines.h (:177)
pub const SPELL_ATTR_EX4_NO_HELPFUL_THREAT: u32 = 0x0000_0008;

/// `SPELL_ATTR_EX4_NO_HARMFUL_THREAT` (bit 4): `Unit::AddThreat` adds nothing for this spell.
/// upstream: classic/src/game/Spells/SpellDefines.h (:178)
pub const SPELL_ATTR_EX4_NO_HARMFUL_THREAT: u32 = 0x0000_0010;

/// `SPELL_ATTR_EX2_AUTO_REPEAT` (bit 5): the cast is fired once by the client and then
/// re-fired by the server on the ranged-weapon swing timer until cancelled — Auto Shot (75),
/// the hunter shots, and wand Shoot (5019). upstream: SpellDefines.h.
pub const SPELL_ATTR_EX2_AUTO_REPEAT: u32 = 0x0000_0020;

/// `SPELL_ATTR_EX3_CASTING_CANCELS_AUTOREPEAT` (bit 22): read off the auto-repeat spell RUNNING,
/// which any generic cast then tears down (wand Shoot carries it, Auto Shot does not, so Auto Shot
/// keeps ticking through everything). upstream: SpellDefines.h.
pub const SPELL_ATTR_EX3_CASTING_CANCELS_AUTOREPEAT: u32 = 0x0040_0000;

/// `SPELL_ATTR_EX3_NO_AVOIDANCE` (bit 6): the spell skips the whole hit roll — no miss, resist,
/// dodge, parry or block (Fire Nova, Magma Totem, Explosive Trap Effect).
/// upstream: classic/src/game/Spells/SpellDefines.h:144, read by `Unit::SpellHitResult`.
pub const SPELL_ATTR_EX3_NO_AVOIDANCE: u32 = 0x0000_0040;
/// `SPELL_ATTR_EX3_ALWAYS_HIT` (bit 18): the spell's miss chance is zero, below even the 1% floor
/// (the Judgement debuffs, Seal of Righteousness procs).
/// upstream: classic/src/game/Spells/SpellDefines.h:156, read by `Unit::CalculateSpellMissChance`.
pub const SPELL_ATTR_EX3_ALWAYS_HIT: u32 = 0x0004_0000;
/// `SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK` (bit 15): processed as a ranged attack (wand shoot) —
/// crit is rolled on the ranged-weapon crit band rather than the spell school. upstream: SpellDefines.h.
pub const SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK: u32 = 0x0000_8000;

/// `SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS` (bit 29): the caster's done-modifiers and crit
/// multiplier do not apply (resistances still do). upstream: SpellDefines.h.
pub const SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS: u32 = 0x2000_0000;

/// `SPELL_ATTR_EX3_NOT_A_PROC` (bit 9): a triggered spell carrying this is NOT treated as a proc,
/// so it can itself set off other auras' procs. upstream: SpellDefines.h.
pub const SPELL_ATTR_EX3_NOT_A_PROC: u32 = 0x0000_0200;

/// `SPELL_ATTR_EX3_CAN_PROC_FROM_PROCS` (bit 26): an aura with this may proc off a proc-triggered
/// spell (Vengeance, Illumination, Blackout, …). upstream: SpellDefines.h.
pub const SPELL_ATTR_EX3_CAN_PROC_FROM_PROCS: u32 = 0x0400_0000;

/// `SPELL_ATTR_EX3_SUPPRESS_CASTER_PROCS` (bit 16): the cast fires none of the CASTER's procs.
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX3_SUPPRESS_CASTER_PROCS` (:154)
pub const SPELL_ATTR_EX3_SUPPRESS_CASTER_PROCS: u32 = 0x0001_0000;

/// `SPELL_ATTR_EX3_SUPPRESS_TARGET_PROCS` (bit 17): the cast fires none of the TARGET's procs —
/// what keeps Sap from breaking the sapped unit's own stealth through the proc system.
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX3_SUPPRESS_TARGET_PROCS` (:155)
pub const SPELL_ATTR_EX3_SUPPRESS_TARGET_PROCS: u32 = 0x0002_0000;

/// `SPELL_ATTR_EX2_PROC_COOLDOWN_ON_FAILURE` (bit 23): the aura's `spell_proc_event` cooldown
/// starts even when its proc roll fails (Arcane Concentration), so one multi-target cast rolls once.
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX2_PROC_COOLDOWN_ON_FAILURE` (:125)
pub const SPELL_ATTR_EX2_PROC_COOLDOWN_ON_FAILURE: u32 = 0x0080_0000;

/// `SPELL_ATTR_EX3_NO_PROC_EQUIP_REQUIREMENT` (bit 1): the aura procs whatever its holder wields,
/// skipping the `EquippedItemClass` check of the proc walk (Redoubt).
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX3_NO_PROC_EQUIP_REQUIREMENT`
/// (:139)
pub const SPELL_ATTR_EX3_NO_PROC_EQUIP_REQUIREMENT: u32 = 0x0000_0002;

/// `SPELL_INTERRUPT_FLAG_MOVEMENT`: moving cancels the cast.
pub const SPELL_INTERRUPT_FLAG_MOVEMENT: u32 = 0x01;
/// `SPELL_INTERRUPT_FLAG_DAMAGE_PUSHBACK`: hits push the cast bar back.
pub const SPELL_INTERRUPT_FLAG_DAMAGE_PUSHBACK: u32 = 0x02;
/// `SPELL_INTERRUPT_FLAG_DAMAGE_CANCELS`: hits cancel the cast outright.
pub const SPELL_INTERRUPT_FLAG_DAMAGE_CANCELS: u32 = 0x10;

/// Whether the spell gathers enemies around the caster itself
/// (`TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` in any effect slot) — such casts arrive from
/// the client with no unit target. upstream: SpellTargetDefines.h target 15.
#[must_use]
pub fn is_src_area(spell: &SpellTemplate) -> bool {
    const ENEMY_AT_SRC: u32 = 15;
    spell
        .implicit_target_a
        .iter()
        .chain(&spell.implicit_target_b)
        .any(|&target| target == ENEMY_AT_SRC)
}

/// `SPELL_ATTR_EX_IS_CHANNELED`: the channel whose beam list `SMSG_SPELL_UPDATE_CHAIN_TARGETS`
/// announces. upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX_IS_CHANNELED`
pub const SPELL_ATTR_EX_IS_CHANNELED: u32 = 0x0000_0004;

/// Whether the spell channels (`SPELL_ATTR_EX_IS_CHANNELED`/`_CHANNELED_2`).
/// upstream: `IsChanneledSpell`.
#[must_use]
pub fn is_channeled(spell: &SpellTemplate) -> bool {
    spell.attributes_ex & 0x44 != 0
}

/// `SPELL_ATTR_EX4_ALLOW_CAST_WHILE_CASTING`: a channel runs beside a generic cast, and anything
/// else takes no cast slot. upstream: classic/src/game/Spells/Spell.cpp `Spell::Spell` (:469),
/// classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4237, :4257)
#[must_use]
pub fn allows_cast_while_casting(spell: &SpellTemplate) -> bool {
    spell.attributes_ex4 & 0x0000_0080 != 0
}

/// Whether a channel puts a channel AURA on the unit it is aimed at — the question that decides
/// whether that unit's death ends the channel.
///
/// Upstream asks it as `channelAuraMask`: the spell's `SPELL_EFFECT_APPLY_AURA` slots, intersected
/// with the effects that actually hit each target. `IsAliveUnitPresentInTargetList` clears a bit
/// for every such target still valid and returns "all present" when the mask empties — so a channel
/// with no aura on its target (the creature Lightning Breaths, Gnomish Death Ray, Filling Empty
/// Jar) never stops for a dead one, while Drain Life, Drain Soul, Mind Flay, Health Funnel and
/// Arcane Missiles (whose effect 1 is a `TARGET_UNIT_ENEMY` dummy) all do.
///
/// The port has no per-target effect mask to intersect with, so the aura slot is read as landing on
/// someone other than the caster whenever its implicit target is not `TARGET_UNIT_CASTER` — which
/// is exactly the split the 1.12 channel rows make.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::IsAliveUnitPresentInTargetList` (:1678-1709)
#[must_use]
pub fn channel_auras_its_target(spell: &SpellTemplate) -> bool {
    spell.effect.iter().enumerate().any(|(index, &effect)| {
        effect == EFFECT_APPLY_AURA
            && spell.implicit_target_a.get(index).copied() != Some(TARGET_UNIT_CASTER)
    })
}

// Spell damage classes (`Spell.dbc` `DmgClass`). upstream: SharedDefines.h.
/// No avoidance rolls — utility spells never miss.
pub const DAMAGE_CLASS_NONE: u8 = 0;
/// Magic: the spell-hit die (miss folded into resist pre-WotLK).
pub const DAMAGE_CLASS_MAGIC: u8 = 1;
/// Melee ability: the weapon-skill hit die with dodge/parry/block sides.
pub const DAMAGE_CLASS_MELEE: u8 = 2;
/// Ranged ability: same die as melee.
pub const DAMAGE_CLASS_RANGED: u8 = 3;

/// Whether this spell's damage meets the partial-resist wheel at all.
///
/// Upstream splits the question in two and this port must too. The `canResist` argument
/// `CalculateAbsorbResistBlock` passes is purely `DmgClass != SPELL_DAMAGE_CLASS_NONE` (so a
/// `dmgclass = 0` spell such as Sapphiron's Frost Breath 28524 never resists, whatever its
/// school), and the wheel is then gated on the *school* — `schoolMask & SPELL_SCHOOL_MASK_MAGIC`,
/// which is every school but physical (`SPELL_SCHOOL_NORMAL` = 0). A ranged- or melee-class spell
/// with a magic school — Arcane Shot (`dmgclass = 3`, `school = 6`) is the live headline — takes
/// partial resists upstream. Gating on `dmg_class == SPELL_DAMAGE_CLASS_MAGIC`, as this port did,
/// is neither half.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateAbsorbResistBlock` (the
/// `canResist` argument, `SpellMgr.h`'s one-line `DmgClass != SPELL_DAMAGE_CLASS_NONE` helper) →
/// `Unit::CalculateDamageAbsorbAndResist`'s `canResist && (schoolMask & SPELL_SCHOOL_MASK_MAGIC)`
#[must_use]
pub fn takes_partial_resist(spell: &SpellTemplate) -> bool {
    /// `SPELL_SCHOOL_NORMAL` — the one school outside `SPELL_SCHOOL_MASK_MAGIC`.
    const SPELL_SCHOOL_NORMAL: u8 = 0;
    spell.dmg_class != DAMAGE_CLASS_NONE && spell.school != SPELL_SCHOOL_NORMAL
}

/// `SPELL_ATTR_EX_PREVENTS_ANIM` (`AttributesEx` bit 18): while ANY aura of a spell carrying this
/// bit is on a unit, the unit wears `UNIT_FLAG_PREVENT_ANIM` and its client's own animation
/// opcodes — `CMSG_STANDSTATECHANGE`, `CMSG_EMOTE`, `CMSG_TEXT_EMOTE` — are refused. It is not
/// owned by Feign Death: the live `vanilla.spell_template` carries it on 99 rows, the whole
/// crowd-control set (Polymorph 118, Sap 2070/6770, Gouge 1776/1777, Kidney Shot 408, Cheap Shot
/// 1833, Hammer of Justice 853/5588/5589, Bash 5211, Freezing Trap Effect 3355, Hibernate 2637,
/// Dazed 1604, Feign Death 5384).
///
/// upstream: classic/src/game/Spells/SpellDefines.h:84 `SPELL_ATTR_EX_PREVENTS_ANIM`
pub const SPELL_ATTR_EX_PREVENTS_ANIM: u32 = 0x0004_0000;

/// The spell's area/friendly target gathering skips the caster itself. `EventAI` reads it at load to
/// decide whether a `FRIENDLY_HP` row's search may pick the wounded creature itself: 14 of the 185
/// live `vanilla.creature_ai_scripts` event-14 rows cast such a spell at `TARGET_T_EVENT_SPECIFIC`
/// (measured 2026-08-03), and the other 171 heal themselves.
///
/// upstream: classic/src/game/Spells/SpellDefines.h:85 `SPELL_ATTR_EX_EXCLUDE_CASTER`
pub const SPELL_ATTR_EX_EXCLUDE_CASTER: u32 = 0x0008_0000;

/// The spell's auras survive their holder leaving combat — and, with it, the evade sweep.
///
/// upstream: classic/src/game/Spells/SpellDefines.h:91 `SPELL_ATTR_EX_AURA_STAYS_AFTER_COMBAT`
pub const SPELL_ATTR_EX_AURA_STAYS_AFTER_COMBAT: u32 = 0x0200_0000;

/// All-or-nothing: when the explicit unit target avoids the spell, every unit the cast gathered is
/// listed `SPELL_MISS_IMMUNE2` and takes nothing; and a unit-targeted effect that gathers nobody
/// fails the cast (see [`requires_unit_targets_at`]).
///
/// upstream: classic/src/game/Spells/SpellDefines.h:92 `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS`
pub const SPELL_ATTR_EX_REQUIRE_ALL_TARGETS: u32 = 0x0400_0000;

/// Server-side-only: the spell's auras are spared by [`is_removed_on_evade`].
///
/// upstream: classic/src/game/Spells/SpellDefines.h:192 `SPELL_ATTR_SS_IGNORE_EVADE`
pub const SPELL_ATTR_SS_IGNORE_EVADE: u32 = 0x0000_0004;

/// The spell ids the reference's evade sweep spares by hand, sorted for [`slice::binary_search`].
/// Overwhelmingly creature-addon passives (Thrash, Double Attack, the various Fire Shields) plus a
/// handful of cosmetic script auras and the three "Hate to Zero" threat resets, which upstream
/// keeps because a creature re-acquires them only on respawn.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellRemovedOnEvade`'s `switch (spellInfo->Id)`
const EVADE_KEPT_SPELLS: [u32; 128] = [
    588, 3235, 3284, 3417, 3418, 3509, 3512, 3582, 3616, 3637, 4148, 5111, 5301, 5680, 6488, 6498,
    6718, 6752, 6820, 6821, 6822, 6823, 6923, 6947, 6961, 7056, 7090, 7095, 7165, 7276, 7999, 8247,
    8279, 8393, 8599, 8601, 8876, 8909, 8990, 9205, 9460, 9464, 9617, 9769, 9941, 10022, 10072,
    10074, 10095, 11838, 11919, 11959, 11964, 11966, 11984, 12099, 12187, 12246, 12529, 12539,
    12544, 12546, 12550, 12556, 12627, 12787, 12898, 13260, 13299, 13616, 13767, 13787, 14111,
    14133, 14178, 15088, 15097, 15506, 15876, 16140, 16345, 16563, 16577, 16592, 17327, 17467,
    18148, 18268, 18847, 18943, 18950, 18968, 19030, 19194, 19195, 19396, 19483, 19514, 19626,
    19640, 19817, 19818, 20514, 21061, 21857, 21862, 22128, 22578, 22650, 22735, 22781, 22788,
    22856, 23255, 24313, 25039, 25592, 26341, 27578, 27793, 27987, 28002, 28126, 28156, 28362,
    28370, 29526, 30074,
];

/// Whether a creature dropping out of combat sheds this spell's aura.
///
/// Charm and possess survive (breaking them on an evade would hand a mind-controlled unit back
/// mid-effect), as do the two "this aura outlives combat" attribute bits and the hand-kept id list.
/// Everything else goes.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellRemovedOnEvade`
#[must_use]
pub fn is_removed_on_evade(spell: &SpellTemplate) -> bool {
    // The reference's `SPELL_AURA_FLY` arm is commented out for classic ("TODO: search for
    // potential correct case for Classic"), so it is deliberately not ported.
    if spell
        .apply_aura
        .iter()
        .any(|&kind| kind == crate::auras::AURA_MOD_POSSESS || kind == crate::auras::AURA_MOD_CHARM)
    {
        return false;
    }
    if spell.attributes_serverside & SPELL_ATTR_SS_IGNORE_EVADE != 0 {
        return false;
    }
    if spell.attributes_ex & SPELL_ATTR_EX_AURA_STAYS_AFTER_COMBAT != 0 {
        return false;
    }
    EVADE_KEPT_SPELLS.binary_search(&spell.id).is_err()
}

/// Whether the spell's auras lock their holder out of its own animation opcodes.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::ApplyModifier` (:5289,
/// `HasAttribute(SPELL_ATTR_EX_PREVENTS_ANIM)` → `SetFlag(UNIT_FIELD_FLAGS,
/// UNIT_FLAG_PREVENT_ANIM)`)
#[must_use]
pub fn prevents_anim(spell: &SpellTemplate) -> bool {
    spell.attributes_ex & SPELL_ATTR_EX_PREVENTS_ANIM != 0
}

/// `SPELL_ATTR_EX_FINISHING_MOVE_DAMAGE` | `_DURATION`: the spell spends combo points and
/// cannot fire without them (Overpower's dodge mark rides this for warriors).
/// upstream: `NeedsComboPoints`.
#[must_use]
pub fn needs_combo_points(spell: &SpellTemplate) -> bool {
    spell.attributes_ex & (0x0010_0000 | 0x0040_0000) != 0
}

/// The four hand-written adjustments `Spell::EffectEnergize` makes before handing the amount to
/// `EnergizeBySpell`: three spells lose `multiplier × (caster level − cap)` for every level the
/// caster is over their design level, and Mace Stun Effect restores nothing at all for a rogue
/// (warrior and rogue share the spell id, and only the warrior is meant to gain rage). `None` is
/// "energize nothing" — either the rogue no-op or an adjustment that drove the amount negative.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectEnergize` (:2092-2121)
#[must_use]
pub fn energize_amount(
    spell_id: u32,
    caster_class: u8,
    caster_level: u32,
    base: u32,
) -> Option<u32> {
    /// `CLASS_ROGUE`. upstream: classic/src/game/Server/SharedDefines.h.
    const CLASS_ROGUE: u8 = 4;
    let (level_multiplier, level_cap) = match spell_id {
        // Mace Stun Effect — warrior only.
        5530 if caster_class == CLASS_ROGUE => return None,
        9512 => (2, 40),    // Restore Energy
        24_571 => (10, 60), // Blood Fury
        24_532 => (4, 60),  // Burst of Energy
        _ => (0, 0),
    };
    let level_diff = i64::from(caster_level) - i64::from(level_cap);
    if level_diff <= 0 {
        return Some(base);
    }
    let adjusted = i64::from(base) - i64::from(level_multiplier) * level_diff;
    // `if (damage < 0) return;` — a caster far enough over the cap energizes nothing.
    u32::try_from(adjusted).ok()
}

/// Whether every present effect deals damage (the binary-spell building block).
/// upstream: `IsSpellEffectDamage`.
fn effect_is_damage(spell: &SpellTemplate, slot: usize) -> bool {
    const DAMAGE_EFFECTS: [i32; 7] = [2, 7, 9, 17, 31, 58, 121];
    const DAMAGE_AURAS: [u32; 4] = [3, 53, 64, 89];
    match spell.apply_aura.get(slot) {
        Some(0) => spell
            .effect
            .get(slot)
            .is_some_and(|effect| DAMAGE_EFFECTS.contains(effect)),
        Some(aura) => DAMAGE_AURAS.contains(aura),
        None => false,
    }
}

/// Whether every present effect in `effect_mask` deals damage — a spell "composed entirely out of
/// damage effects", which a target immune to its school's damage is immune to as a whole. An empty
/// mask is vacuously all-damage, as upstream's loop.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellEffectsDamage`
#[must_use]
pub fn is_spell_effects_damage(spell: &SpellTemplate, effect_mask: u8) -> bool {
    spell.effect.iter().enumerate().all(|(slot, &effect)| {
        effect == 0 || effect_mask & (1 << slot) == 0 || effect_is_damage(spell, slot)
    })
}

/// Pre-WotLK binary-spell classification: a spell resolves hit-or-fully-resisted (no partial
/// resists) when it carries non-damage effects or is all auras — Frostbolt's slow makes it
/// binary, Fireball's pure damage does not.
///
/// upstream: `IsBinarySpell`.
#[must_use]
pub fn is_binary(spell: &SpellTemplate) -> bool {
    const EFFECT_DUMMY: i32 = 3;
    const EFFECT_TRIGGER_MISSILE: i32 = 32;
    const EFFECT_TRIGGER_SPELL: i32 = 64;
    const AURA_DUMMY: u32 = 4;
    let mut valid = 0_u8;
    let mut non_damage = 0_u8;
    let mut auras = 0_u8;
    for (slot, (&effect, &aura)) in spell.effect.iter().zip(&spell.apply_aura).enumerate() {
        let bit = 1_u8 << slot;
        // Dummy and trigger slots don't participate. upstream: `IsSpellEffectDummy` /
        // `IsSpellEffectTriggerSpell`.
        let dummy = if aura == 0 {
            effect == EFFECT_DUMMY
        } else {
            aura == AURA_DUMMY
        };
        if effect == 0
            || dummy
            || effect == EFFECT_TRIGGER_MISSILE
            || effect == EFFECT_TRIGGER_SPELL
        {
            continue;
        }
        valid |= bit;
        if aura != 0 {
            auras |= bit;
        }
        if !effect_is_damage(spell, slot) {
            non_damage |= bit;
        }
    }
    if valid == 0 {
        return false;
    }
    // All effects non-damage, or all auras (pure DoTs are binary on application).
    if non_damage == valid || auras == valid {
        return true;
    }
    let damage = valid & !non_damage;
    let dots = damage & auras;
    // All damage effects are DoTs: binary.
    if dots == damage {
        return true;
    }
    // A non-damage effect aimed at the same target as a direct damage effect makes the
    // whole spell binary (Frostbolt's slow rides its damage).
    let direct = damage & !dots;
    (0..3).any(|i| {
        direct & (1 << i) != 0
            && (0..3).any(|j| {
                non_damage & (1 << j) != 0
                    && spell.implicit_target_a.get(i) == spell.implicit_target_a.get(j)
                    && spell.implicit_target_b.get(i) == spell.implicit_target_b.get(j)
            })
    })
}

// `ProcFlagsEx` — the outcome qualifiers a `spell_proc_event` row can demand.
// upstream: Spells/SpellMgr.h `enum ProcFlagsEx`.
/// Plain hit landed.
pub const PROC_EX_NORMAL_HIT: u32 = 0x0000_0001;
/// Critical hit landed.
pub const PROC_EX_CRITICAL_HIT: u32 = 0x0000_0002;
/// The attack missed.
pub const PROC_EX_MISS: u32 = 0x0000_0004;
/// The spell was resisted.
pub const PROC_EX_RESIST: u32 = 0x0000_0008;
/// The victim dodged.
pub const PROC_EX_DODGE: u32 = 0x0000_0010;
/// The victim parried.
pub const PROC_EX_PARRY: u32 = 0x0000_0020;
/// The victim blocked.
pub const PROC_EX_BLOCK: u32 = 0x0000_0040;
/// The victim was inside its evade window, so the swing did nothing.
/// upstream: classic/src/game/Spells/SpellMgr.h `PROC_EX_EVADE` (:1721).
pub const PROC_EX_EVADE: u32 = 0x0000_0080;
/// The victim was immune to the spell (`SPELL_MISS_IMMUNE` / `SPELL_MISS_IMMUNE2`).
/// upstream: classic/src/game/Spells/SpellMgr.h `PROC_EX_IMMUNE` (:1722).
pub const PROC_EX_IMMUNE: u32 = 0x0000_0100;
/// The ability was deflected. upstream: classic/src/game/Spells/SpellMgr.h `PROC_EX_DEFLECT`.
pub const PROC_EX_DEFLECT: u32 = 0x0000_0200;
/// The hit was absorbed. upstream: classic/src/game/Spells/SpellMgr.h `PROC_EX_ABSORB`.
pub const PROC_EX_ABSORB: u32 = 0x0000_0400;
/// The spell was reflected. upstream: classic/src/game/Spells/SpellMgr.h `PROC_EX_REFLECT`.
pub const PROC_EX_REFLECT: u32 = 0x0000_0800;
/// Fires even when no damage was dealt.
pub const PROC_EX_TRIGGER_ON_NO_DAMAGE: u32 = 0x0001_0000;
/// The proc event is a cast finishing (Elemental Focus 16164's `procex`). An event row demanding
/// it passes only when the dispatched outcome carries this bit; the NO-requirement arm of the gate
/// admits it beside plain hits and crits, exactly as upstream's
/// `PROC_EX_CAST_END | PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT` test does.
/// upstream: classic/src/game/Spells/SpellMgr.h `PROC_EX_CAST_END` (:1731).
pub const PROC_EX_CAST_END: u32 = 0x0008_0000;
/// The spell struck this unit because a `SPELL_AURA_SPELL_MAGNET` pulled it there ("for grounding
/// totem hit"). upstream: classic/src/game/Spells/SpellMgr.h `PROC_EX_MAGNET` (:1732).
pub const PROC_EX_MAGNET: u32 = 0x0010_0000;
/// The event is a heal-over-time tick. `IsSpellProcEventCanTriggeredBy` reads it to keep
/// harmful-periodic auras from proccing off a heal. upstream: classic/src/game/Spells/SpellMgr.h
/// `PROC_EX_INTERNAL_HOT` (:1735).
pub const PROC_EX_INTERNAL_HOT: u32 = 0x0200_0000;

// `ProcFlags` bits a proc-bearing aura's spell carries in `procflags` — the events that may
// fire it. upstream: Spells/SpellMgr.h `enum ProcFlags`.
/// The holder's own heartbeat: raised every five seconds on a unit holding an aura keyed on it,
/// with no victim, no spell and no damage. Like [`PROC_FLAG_KILL`] it needs no hit outcome.
/// upstream: Spells/SpellMgr.h `PROC_FLAG_HEARTBEAT` (0x00000001), raised by `Unit::Heartbeat`.
pub const PROC_FLAG_HEARTBEAT: u32 = 0x0000_0001;
/// The holder landed a killing blow. Dispatched from the death path with no triggering spell and
/// no damage; unlike every other flag it needs no hit/crit outcome (upstream's
/// `IsSpellProcEventCanTriggeredBy` returns `true` for it before the outcome gates), but a PLAYER
/// holder additionally needs the victim to have been worth honor or experience.
/// upstream: Spells/SpellMgr.h `PROC_FLAG_KILL` (0x00000002).
pub const PROC_FLAG_KILL: u32 = 0x0000_0002;
/// Successful melee auto attack landed by the holder.
pub const PROC_FLAG_DEAL_MELEE_SWING: u32 = 0x0000_0004;
/// Damage taken from a melee auto attack.
pub const PROC_FLAG_TAKE_MELEE_SWING: u32 = 0x0000_0008;
/// Successful attack by a spell that uses a melee weapon.
pub const PROC_FLAG_DEAL_MELEE_ABILITY: u32 = 0x0000_0010;
/// Damage taken from a spell that uses a melee weapon.
pub const PROC_FLAG_TAKE_MELEE_ABILITY: u32 = 0x0000_0020;
/// Successful ranged auto attack landed by the holder (Auto Shot, wand Shoot).
/// upstream: Spells/SpellMgr.h `PROC_FLAG_DEAL_RANGED_ATTACK` (0x00000040).
pub const PROC_FLAG_DEAL_RANGED_ATTACK: u32 = 0x0000_0040;
/// Damage taken from a ranged auto attack — one of the bits Holy Shield's `procflags` (680) carries.
/// upstream: Spells/SpellMgr.h `PROC_FLAG_TAKE_RANGED_ATTACK` (0x00000080).
pub const PROC_FLAG_TAKE_RANGED_ATTACK: u32 = 0x0000_0080;
/// Successful attack by a spell that uses a ranged weapon (Aimed Shot, Multi-Shot).
/// upstream: Spells/SpellMgr.h `PROC_FLAG_DEAL_RANGED_ABILITY` (0x00000100).
pub const PROC_FLAG_DEAL_RANGED_ABILITY: u32 = 0x0000_0100;
/// Damage taken from a spell that uses a ranged weapon — the other ranged bit Judgement of Wisdom
/// (139944) and Holy Shield (680) need to fire off a hunter's shots.
/// upstream: Spells/SpellMgr.h `PROC_FLAG_TAKE_RANGED_ABILITY` (0x00000200).
pub const PROC_FLAG_TAKE_RANGED_ABILITY: u32 = 0x0000_0200;
/// Successful *positive* spell with `DmgClass NONE` cast by the holder — the `SPELL_ATTR_IS_ABILITY`
/// half of the helpful pair. upstream: Spells/SpellMgr.h `PROC_FLAG_DEAL_HELPFUL_ABILITY`.
pub const PROC_FLAG_DEAL_HELPFUL_ABILITY: u32 = 0x0000_0400;
/// A positive `DmgClass NONE` spell landing on the holder.
/// upstream: Spells/SpellMgr.h `PROC_FLAG_TAKE_HELPFUL_ABILITY` (0x00000800).
pub const PROC_FLAG_TAKE_HELPFUL_ABILITY: u32 = 0x0000_0800;
/// Successful positive spell cast by the holder — "by default only on healing". Illumination
/// (procflags 17408 = this | [`PROC_FLAG_DEAL_HELPFUL_ABILITY`]) rides it.
/// upstream: Spells/SpellMgr.h `PROC_FLAG_DEAL_HELPFUL_SPELL` (0x00004000).
pub const PROC_FLAG_DEAL_HELPFUL_SPELL: u32 = 0x0000_4000;
/// A positive spell landing on the holder — the receiving half of
/// [`PROC_FLAG_DEAL_HELPFUL_SPELL`].
/// upstream: Spells/SpellMgr.h `PROC_FLAG_TAKE_HELPFUL_SPELL` (0x00008000).
pub const PROC_FLAG_TAKE_HELPFUL_SPELL: u32 = 0x0000_8000;
/// Successful *negative* spell with `DmgClass NONE` cast by the holder — the
/// `SPELL_ATTR_IS_ABILITY` half of the harmful pair.
/// upstream: Spells/SpellMgr.h `PROC_FLAG_DEAL_HARMFUL_ABILITY` (0x00001000).
pub const PROC_FLAG_DEAL_HARMFUL_ABILITY: u32 = 0x0000_1000;
/// A negative `DmgClass NONE` spell landing on the holder — Judgement of Wisdom (139944) and
/// Vengeance (69972) both carry their side of it.
/// upstream: Spells/SpellMgr.h `PROC_FLAG_TAKE_HARMFUL_ABILITY` (0x00002000).
pub const PROC_FLAG_TAKE_HARMFUL_ABILITY: u32 = 0x0000_2000;
/// Successful negative spell cast (direct school damage).
pub const PROC_FLAG_DEAL_HARMFUL_SPELL: u32 = 0x0001_0000;
/// Hit by a negative spell (direct school damage).
pub const PROC_FLAG_TAKE_HARMFUL_SPELL: u32 = 0x0002_0000;
/// Successful periodic tick done by the holder — damage, leech *or* healing: upstream keeps one
/// flag for all three and discriminates with `PROC_EX_PERIODIC_POSITIVE`, which this port does not
/// model. Dispatched from the periodic-damage, periodic-leech and periodic-heal arms.
/// upstream: Spells/SpellMgr.h `PROC_FLAG_DEAL_HARMFUL_PERIODIC` (0x00040000).
pub const PROC_FLAG_DEAL_HARMFUL_PERIODIC: u32 = 0x0004_0000;
/// Periodic tick taken by the holder (the receiving half of
/// [`PROC_FLAG_DEAL_HARMFUL_PERIODIC`]).
/// upstream: Spells/SpellMgr.h `PROC_FLAG_TAKE_HARMFUL_PERIODIC` (0x00080000).
pub const PROC_FLAG_TAKE_HARMFUL_PERIODIC: u32 = 0x0008_0000;
/// Any damage taken.
pub const PROC_FLAG_TAKE_ANY_DAMAGE: u32 = 0x0010_0000;
/// A hunter trap's spell went off: raised on the trap's OWNER (the cast's unit caster) by every
/// `SPELLFAMILY_HUNTER` trap-effect spell, and read by Entrapment alone in 1.12.
/// upstream: classic/src/game/Spells/SpellMgr.h `PROC_FLAG_ON_TRAP_ACTIVATION`
pub const PROC_FLAG_ON_TRAP_ACTIVATION: u32 = 0x0020_0000;
/// Successful main-hand melee attack.
pub const PROC_FLAG_MAIN_HAND_WEAPON_SWING: u32 = 0x0040_0000;
/// Successful off-hand melee attack.
pub const PROC_FLAG_OFF_HAND_WEAPON_SWING: u32 = 0x0080_0000;

/// One spell's gameplay-relevant template fields, loaded from `vanilla.spell_template`.
#[derive(Debug, Clone)]
pub struct SpellTemplate {
    /// Spell id.
    pub id: u32,
    /// Damage school (0 physical … 6 arcane).
    pub school: u8,
    /// `SPELL_ATTR_*` bits.
    pub attributes: u32,
    /// Index into `SpellCastTimes.dbc`.
    pub casting_time_index: u32,
    /// Power type the cost is paid in (0 mana, 1 rage, 3 energy).
    pub power_type: u32,
    /// Flat cost in `power_type` units.
    pub mana_cost: u32,
    /// Percent-of-base cost (used instead of `mana_cost` when non-zero).
    pub mana_cost_percent: u32,
    /// The per-second upkeep an aura holder of this spell pays in `power_type` (health for
    /// `POWER_HEALTH`) — Health Funnel's 52 HP/s, for one. upstream: `SpellEntry::manaPerSecond`.
    pub mana_per_second: u32,
    /// The per-level part of that upkeep, multiplied by the HOLDER's level.
    /// upstream: `SpellEntry::manaPerSecondPerLevel`.
    pub mana_per_second_per_level: u32,
    /// Index into `SpellRange.dbc`.
    pub range_index: u32,
    /// Required equipped item class (`2` = weapon), `-1` = none.
    pub equipped_item_class: i32,
    /// The three effect slots (`SPELL_EFFECT_*`).
    pub effect: [i32; 3],
    /// Per-slot damage dice.
    pub die_sides: [i32; 3],
    /// Per-slot damage dice floor.
    pub base_dice: [i32; 3],
    /// Per-slot base points.
    pub base_points: [i32; 3],
    /// Per-slot bonus per combo point (finishers).
    pub points_per_combo: [f32; 3],
    /// Per-slot aura kind (`SPELL_AURA_*`; the aura engine consumes this).
    pub apply_aura: [u32; 3],
    /// Per-slot misc value (e.g. the power type an energize restores, or the stat a modifier moves).
    pub misc_value: [i32; 3],
    /// Per-slot mechanic (`MECHANIC_*`), alongside the spell-wide [`Self::mechanic`]. Many CC
    /// spells carry their mechanic ONLY here — 162 rows in 1.12 have `Mechanic == 0` but a
    /// non-zero `EffectMechanic`, among them Hand of Thaurissan and Sand Blast — so a
    /// mechanic-immunity or CC-break test that reads only the spell-wide field misses them.
    /// upstream: `SpellEntry::EffectMechanic`.
    pub effect_mechanic: [u32; 3],
    /// Per-slot periodic interval in milliseconds (dots/hots).
    pub amplitude: [u32; 3],
    /// Damage class: 0 none, 1 magic, 2 melee, 3 ranged.
    pub dmg_class: u8,
    /// Global cooldown this spell triggers, in milliseconds.
    pub start_recovery_time: u32,
    /// GCD category (`StartRecoveryCategory`): category 133 + 1500ms is the standard
    /// haste-scalable global cooldown. upstream: `SpellEntry::StartRecoveryCategory`.
    pub start_recovery_category: u32,
    /// Spell cooldown in milliseconds (`0` = none).
    pub recovery_time: u32,
    /// Index into `SpellDuration.dbc` (auras).
    pub duration_index: u32,
    /// Maximum aura stack count (`StackAmount`; `0`/`1` = does not stack). A re-application of a
    /// stacking aura adds a stack (up to this cap) and scales its effect. upstream:
    /// `SpellEntry::StackAmount`.
    pub stack_amount: u32,
    /// Where this spell's 107/108 spellmod sits in the caster's per-`SpellModOp` modifier list:
    /// the list is kept sorted by DESCENDING priority, so a talent (priority 50 on 2 563 live rows)
    /// is folded in ahead of a plain buff aura (priority 0). The order is not cosmetic — the
    /// running-value break in `ApplySpellMod` stops the fold once a cast time or cost has reached
    /// zero, and whichever CHARGED modifier the break lands on keeps its charge. Shaman Clearcasting
    /// (16246) is additionally forced to 100 at apply so it always outranks Elemental Mastery.
    /// upstream: `SpellEntry::spellPriority`, sorted by `SpellModifierComparator` in
    /// `Player::AddSpellMod`.
    pub spell_priority: i32,
    /// Shared cooldown category (`0` = none).
    pub category: u32,
    /// Category cooldown in milliseconds.
    pub category_recovery_ms: u32,
    /// `AURA_INTERRUPT_FLAG_*` bits — what removes this spell's aura early.
    pub aura_interrupt_flags: u32,
    /// Game-object spell focus required nearby to cast (`SpellFocusObject.dbc` id; 0 = none).
    pub requires_spell_focus: u32,
    /// `EffectImplicitTargetB` per effect (where effect destinations point).
    pub implicit_target_b: [u32; 3],
    /// The level the spell is designed for (trainer requirement fallback).
    pub spell_level: u32,
    /// `baseLevel`: the floor caster level used when scaling effect values per level.
    pub base_level: u32,
    /// `maxLevel`: the cap caster level used when scaling effect values per level (`0` = no cap).
    pub max_level: u32,
    /// `EffectTriggerSpell` per effect (learn-wrappers carry the taught spell here).
    pub effect_trigger_spell: [u32; 3],
    /// `EffectImplicitTargetA` per effect.
    pub implicit_target_a: [u32; 3],
    /// `EffectChainTarget` per effect — extra targets a chain effect (Chain Lightning, Cleave,
    /// Multi-Shot) jumps to beyond the primary; `0`/`1` = single-target. upstream: `EffectChainTarget`.
    pub effect_chain_target: [u32; 3],
    /// `SPELL_ATTR_EX_*` bits.
    pub attributes_ex: u32,
    /// `SPELL_ATTR_EX2_*` bits (`SPELL_ATTR_EX2_CANT_CRIT` gates the crit roll).
    pub attributes_ex2: u32,
    /// `SPELL_ATTR_EX3_*` bits (`SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS`,
    /// `SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK` shape crit handling).
    pub attributes_ex3: u32,
    /// `SPELL_ATTR_EX4_*` bits. `SPELL_ATTR_EX4_NO_PARTIAL_IMMUNITY` (bit 6) makes a spell
    /// all-or-nothing against effect immunity: one immune effect immunes the whole target instead of
    /// being stripped on its own. No 1.12 row sets that bit, but the rule is modelled so the
    /// immunity path states the real upstream condition rather than assuming the default.
    pub attributes_ex4: u32,
    /// `TargetCreatureType`: the creature-type mask (`1 << (CreatureType - 1)`) a cast's unit
    /// target must fall in, `0` for any. 127 of the 22 374 live rows set it — Hibernate (beasts
    /// and dragonkin), Banish (demons and elementals), Shackle Undead, Turn Undead.
    /// upstream: `SpellEntry::TargetCreatureType`, read by `Spell::CheckTargetCreatureType`.
    pub target_creature_type: u32,
    /// `MaxTargetLevel`: the highest level a unit target may be, `0` for no cap — Mind Soothe and
    /// Soothe Animal (40 / 55 / 70 by rank). A unit above it is refused `SPELL_FAILED_HIGHLEVEL`
    /// and dropped from the target list.
    /// upstream: `SpellEntry::MaxTargetLevel`, read by `Spell::CheckCast` / `Spell::CheckTarget`.
    pub max_target_level: u32,
    /// `SPELL_ATTR_SS_*` bits — the server-side-only attribute word the reference keeps in
    /// `SpellEntry::AttributesServerside` (`spell_template.attributesserverside`, DBC field 177);
    /// it has no client counterpart. Only [`SPELL_ATTR_SS_IGNORE_EVADE`] is consumed today: it
    /// spares an aura from the evade sweep. 47 of the 22 374 live rows set any bit (31 of them
    /// `IGNORE_EVADE`, 16 `FACING_BACK`).
    /// upstream: `SpellDefines.h SpellAttributesServerside`.
    pub attributes_serverside: u32,
    /// `Stances`: the shapeshift-form mask the spell may be cast in — bit `form - 1` per
    /// `ShapeshiftForm` value, so bear (5) is `0x10` and battle stance (17) is `0x1_0000`. `0` is
    /// "no form requirement", which is the common case; 522 of the 22 374 live rows set it, and
    /// every druid form ability and warrior stance ability is among them (Maul is `144` — bear and
    /// dire bear; Overpower is `0x1_0000` — battle stance).
    /// upstream: `SpellEntry::Stances` (`GetErrorAtShapeshiftedCast`).
    pub stances: u32,
    /// `StancesNot`: the shapeshift-form mask the spell may **not** be cast in, in the same bit
    /// space as [`Self::stances`]. Checked first, so a form named by both is refused. 219 live rows
    /// set it.
    /// upstream: `SpellEntry::StancesNot` (`GetErrorAtShapeshiftedCast`).
    pub stances_not: u32,
    /// `Targets`: the `TARGET_FLAG_*` mask the spell's cast targets must carry — which kinds of
    /// target the client may send and the server must fill. Only
    /// [`TARGET_FLAG_DEST_LOCATION`](TARGET_FLAG_DEST_LOCATION) is consumed today: it is what
    /// decides whether a triggered cast inherits a ground destination.
    /// upstream: `SpellEntry::Targets` (SpellTargetDefines.h `SpellCastTargetFlags`).
    pub targets: u32,
    /// `EquippedItemInventoryTypeMask`: the inventory-slot mask a required equipped item must match
    /// (`0` = no slot constraint). Used with `equipped_item_class == -1` to decide whether a
    /// `MOD_DAMAGE_DONE` aura is wand/weapon-independent. upstream: `SpellEntry`.
    pub equipped_item_inventory_type_mask: u32,
    /// `EquippedItemSubClassMask`: the item-subclass-bit mask `(1 << SubClass)` a required equipped
    /// item must match (`0` = no subclass constraint), checked when `equipped_item_class` names a
    /// class (e.g. a spell usable only with swords/maces). upstream: `SpellEntry::EquippedItemSubClassMask`
    /// (`Spell::CheckItems`).
    pub equipped_item_subclass_mask: u32,
    /// Per-slot aura-amount growth per caster level (stealth strength scales this way).
    pub real_points_per_level: [f32; 3],
    /// Per-slot created item entry (`SPELL_EFFECT_CREATE_ITEM`).
    pub item_type: [u32; 3],
    /// `PROC_FLAG_*` bits — events that may fire this spell's proc auras.
    pub proc_flags: u32,
    /// Percent chance a qualifying event fires the proc (`101` in the data means always).
    pub proc_chance: u32,
    /// Proc count before the aura is consumed (`0` = unlimited).
    pub proc_charges: u32,
    /// Consumed `(item entry, count)` reagents (crafting); empty slots are `(0, 0)`.
    pub reagents: [(u32, u32); 8],
    /// `Totem[0..1]`: the tool items the caster must CARRY (never consumed) for the cast to go off —
    /// the shaman's Earth/Fire/Water/Air Totems, the Blacksmith Hammer, the Mining Pick, the
    /// Skinning Knife. `0` is an empty slot. upstream: `SpellEntry::Totem`, read by
    /// `Spell::CheckItems` (`SPELL_FAILED_TOTEMS`).
    pub totems: [u32; 2],
    /// `SPELL_INTERRUPT_FLAG_*` bits — what damage does to the cast bar.
    pub interrupt_flags: u32,
    /// What breaks the channel early (the `AURA_INTERRUPT_FLAG_*` bit space).
    pub channel_interrupt_flags: u32,
    /// `AuraState` the caster must be in (Revenge needs `AURA_STATE_DEFENSE` = 1; 0 = none).
    pub caster_aura_state: u8,
    /// Dispel type (`DISPEL_*`; debuff-resistance auras key on it).
    pub dispel: u32,
    /// Spell mechanic (`MECHANIC_*`; mechanic-resistance auras key on it).
    pub mechanic: u32,
    /// Per-slot `SpellRadius.dbc` index (area effects).
    pub radius_index: [u32; 3],
    /// Area-effect target cap (`0` = uncapped). upstream: `MaxAffectedTargets`.
    pub max_affected_targets: u32,
    /// `SpellFamilyName` — the class family spellmods are scoped to (3 mage, 4 warrior, …).
    pub family_name: u32,
    /// `SpellFamilyFlags` — the per-spell bit identity spellmod masks match against.
    pub family_flags: u64,
    /// `SpellIconID` — the spell's icon, used by `EffectSchoolDMG` to disambiguate two abilities
    /// that share a family flag (Warrior Bloodthirst icon 38 vs Shield Slam icon 413). `0` for the
    /// many spells whose damage rider does not key off the icon. upstream: `SpellEntry::SpellIconID`.
    pub icon_id: u32,
    /// `SPELL_PREVENTION_TYPE_*` — which crowd-control state blocks this cast
    /// (`0` none, `1` silence, `2` pacify). upstream: SharedDefines.h.
    pub prevention_type: u8,
    /// Projectile travel speed in yards/second (`SpellEntry::speed`). `0` = instant; a positive
    /// value makes the spell's per-target effects land after a `distance / speed` flight (Fireball,
    /// Frostbolt, arrows). upstream: `Spell::GetSpellSpeed`.
    pub speed: f32,
    /// `SpellVisual.dbc` id (`SpellEntry::SpellVisual`). `0` for spells with no visual — a
    /// triggered/proc cast with no visual is suppressed from the client.
    /// upstream: `Spell::IsNeedSendToClient`.
    pub spell_visual: u32,
    /// Per-effect spell-power coefficient (`effectBonusCoefficient`): the fraction of the caster's
    /// `+spell damage`/`+healing` that this effect benefits from. Imported verbatim from the
    /// `spell_template.EffectBonusCoefficient1..3` columns (the classic source-of-truth — classic
    /// dropped the runtime cast-time derivation and the `spell_bonus_data` table). A `0` means the
    /// effect scales with **no** spell power, per `Unit::SpellBonusWithCoeffs`. upstream: `SpellEntry`
    /// (`effectBonusCoefficient`).
    pub bonus_coefficient: [f32; 3],
    /// Per-effect attack-power coefficient (`effectBonusCoefficientFromAP`): the fraction of the
    /// caster's attack power added to the bonus pool for this effect (rogue/feral bleeds — Garrote,
    /// Rake, Pounce). Imported from `spell_template.EffectBonusCoefficientFromAP1..3`. `0` means no
    /// AP contribution. upstream: `SpellEntry` (`effectBonusCoefficientFromAP`).
    pub bonus_coefficient_from_ap: [f32; 3],
    /// Per-effect heal-back / value multiplier (`EffectMultipleValue`): the leech ratio for
    /// `PERIODIC_LEECH` / `HEALTH_FUNNEL` (the beneficiary heals for `damage × this`; Soul Siphon is
    /// 2×). `0` means the default 1×. Imported from `spell_template.EffectMultipleValue1..3`.
    /// upstream: `SpellEntry` (`EffectMultipleValue`).
    pub effect_multiple_value: [f32; 3],
    /// Per-effect damage multiplier (`DmgMultiplier`): the per-resource damage ratio a scripted
    /// spell folds into its child cast — Warrior Execute deals `base + rage × DmgMultiplier[0]`.
    /// `0` is the absence of the effect (most spells). Imported from `spell_template.DmgMultiplier1..3`.
    /// upstream: `SpellEntry` (`DmgMultiplier`).
    pub dmg_multiplier: [f32; 3],
    /// Per effect slot, for a `SPELL_EFFECT_TRIGGER_SPELL` (64) / `TRIGGER_MISSILE` (32) slot only:
    /// whether the spell it triggers (one layer down, and not this spell itself) has an effect
    /// whose target mode is negative. Positivity judges a trigger effect by its CHILD's target
    /// modes, not its own (which are inconsistent in the data); the store resolves this once at
    /// load because the template alone cannot see the child. upstream:
    /// classic/src/game/Spells/SpellMgr.h `IsPositiveEffectTargetMode` (the triggered-spell peek).
    pub triggered_negative: [bool; 3],
}

impl SpellTemplate {
    /// The slot of the first direct school-damage effect (the one feeding `school_damage`), or
    /// `0` as a fallback — used to pick its spell-power coefficient.
    #[must_use]
    pub fn first_damage_effect(&self) -> usize {
        self.effect
            .iter()
            .position(|&effect| effect == EFFECT_SCHOOL_DAMAGE)
            .unwrap_or(0)
    }

    /// The slot of the first heal effect, or `0` as a fallback.
    #[must_use]
    pub fn first_heal_effect(&self) -> usize {
        self.effect
            .iter()
            .position(|&effect| effect == EFFECT_HEAL)
            .unwrap_or(0)
    }

    /// The slot of the first weapon-damage effect — flat, no-school, normalized or percent — or `0`
    /// as a fallback. upstream: the `SPELL_EFFECT_WEAPON_*` family routed to `EffectWeaponDmg`.
    #[must_use]
    pub fn first_weapon_effect(&self) -> usize {
        self.effect
            .iter()
            .position(|&effect| {
                matches!(
                    effect,
                    EFFECT_WEAPON_DAMAGE
                        | EFFECT_WEAPON_DAMAGE_NOSCHOOL
                        | EFFECT_NORMALIZED_WEAPON_DMG
                        | EFFECT_WEAPON_PERCENT_DAMAGE
                )
            })
            .unwrap_or(0)
    }

    /// An all-zero template with `casting_time_index`/`range_index` set to the `1` the offline
    /// tests expect; mutate the fields under test. Shared across the crate's unit tests.
    #[cfg(any(test, feature = "testkit"))]
    #[must_use]
    pub fn test_zeroed() -> Self {
        SpellTemplate {
            id: 0,
            school: 0,
            attributes: 0,
            casting_time_index: 1,
            power_type: 0,
            mana_cost: 0,
            mana_cost_percent: 0,
            mana_per_second: 0,
            mana_per_second_per_level: 0,
            range_index: 1,
            equipped_item_class: -1,
            effect: [0; 3],
            die_sides: [0; 3],
            base_dice: [0; 3],
            base_points: [0; 3],
            points_per_combo: [0.0; 3],
            apply_aura: [0; 3],
            misc_value: [0; 3],
            effect_mechanic: [0; 3],
            amplitude: [0; 3],
            dmg_class: 0,
            start_recovery_time: 0,
            start_recovery_category: 0,
            recovery_time: 0,
            duration_index: 0,
            stack_amount: 0,
            spell_priority: 0,
            category: 0,
            category_recovery_ms: 0,
            aura_interrupt_flags: 0,
            requires_spell_focus: 0,
            implicit_target_b: [0; 3],
            spell_level: 0,
            base_level: 0,
            max_level: 0,
            effect_trigger_spell: [0; 3],
            implicit_target_a: [0; 3],
            effect_chain_target: [0; 3],
            attributes_ex: 0,
            attributes_ex2: 0,
            attributes_ex3: 0,
            attributes_ex4: 0,
            target_creature_type: 0,
            max_target_level: 0,
            attributes_serverside: 0,
            stances: 0,
            stances_not: 0,
            equipped_item_inventory_type_mask: 0,
            equipped_item_subclass_mask: 0,
            real_points_per_level: [0.0; 3],
            item_type: [0; 3],
            proc_flags: 0,
            proc_chance: 0,
            proc_charges: 0,
            reagents: [(0, 0); 8],
            totems: [0; 2],
            interrupt_flags: 0,
            channel_interrupt_flags: 0,
            caster_aura_state: 0,
            dispel: 0,
            mechanic: 0,
            radius_index: [0; 3],
            max_affected_targets: 0,
            family_name: 0,
            family_flags: 0,
            icon_id: 0,
            prevention_type: 0,
            speed: 0.0,
            spell_visual: 0,
            bonus_coefficient: [0.0; 3],
            bonus_coefficient_from_ap: [0.0; 3],
            effect_multiple_value: [0.0; 3],
            dmg_multiplier: [0.0; 3],
            targets: 0,
            triggered_negative: [false; 3],
        }
    }
}

/// Whether the spell's per-target effects travel before landing (`speed > 0` and not channeled):
/// such spells run their targetless effects at cast end and apply per-target damage/auras after a
/// `distance / speed` flight. upstream: `Spell::IsDelayedSpell` (`GetSpellSpeed() > 0 &&
/// !IsChanneledSpell`).
#[must_use]
pub fn is_delayed(spell: &SpellTemplate) -> bool {
    spell.speed > 0.0 && !is_channeled(spell)
}

/// Whether a cast of this spell should be announced to the client. A normal (non-triggered) cast
/// always is; a triggered/proc cast is shown only when it carries a visual, channels, or travels.
/// upstream: `Spell::IsNeedSendToClient` (the non-`m_channelOnly` branch).
#[must_use]
pub fn is_need_send_to_client(spell: &SpellTemplate, triggered: bool) -> bool {
    spell.spell_visual != 0 || is_channeled(spell) || spell.speed > 0.0 || !triggered
}

/// Whether any effect is `SPELL_EFFECT_PERSISTENT_AREA_AURA` (Blizzard, Rain of Fire, Hurricane,
/// Volley, Flare, traps) — such casts carry `CAST_FLAG_PERSISTENT_AA` on `SMSG_SPELL_GO`, hinting
/// the client's persistent-dynobject visual handling. upstream: `IsSpellHaveEffect` / `SendSpellGo`.
#[must_use]
pub fn has_persistent_area_aura(spell: &SpellTemplate) -> bool {
    /// `SPELL_EFFECT_PERSISTENT_AREA_AURA`.
    const EFFECT_PERSISTENT_AREA_AURA: i32 = 27;
    spell.effect.contains(&EFFECT_PERSISTENT_AREA_AURA)
}

/// Whether a channel of this spell channels on its slot-0 persistent-area ground object rather
/// than on a unit: the first effect is `SPELL_EFFECT_PERSISTENT_AREA_AURA` (Blizzard, Rain of Fire,
/// Hurricane, Volley). upstream: classic/src/game/Spells/Spell.cpp `Spell::SendChannelStart`
/// (:4206-4208, `Effect[EFFECT_INDEX_0] == SPELL_EFFECT_PERSISTENT_AREA_AURA`)
#[must_use]
pub fn channels_on_ground_object(spell: &SpellTemplate) -> bool {
    /// `SPELL_EFFECT_PERSISTENT_AREA_AURA`.
    const EFFECT_PERSISTENT_AREA_AURA: i32 = 27;
    spell.effect[0] == EFFECT_PERSISTENT_AREA_AURA
}

/// Whether any effect copies this aura onto the caster's group members or controlled pet at cast
/// time (`SPELL_EFFECT_APPLY_AREA_AURA_PARTY` 35 / `_PET` 119) — Aspect of the Pack, Trueshot Aura,
/// Blood Pact, the paladin party auras. The aura beat re-collects and polices those copies
/// (`party_area_aura` / `pet_area_aura`); when the source holder leaves its caster they are torn
/// down at once. upstream: `AreaAura` with an `AREA_AURA_PARTY`/`AREA_AURA_PET` group
/// (`Spell::EffectApplyAreaAura`).
#[must_use]
pub fn has_area_group_aura(spell: &SpellTemplate) -> bool {
    /// `SPELL_EFFECT_APPLY_AREA_AURA_PARTY`.
    const APPLY_AREA_AURA_PARTY: i32 = 35;
    /// `SPELL_EFFECT_APPLY_AREA_AURA_PET`.
    const APPLY_AREA_AURA_PET: i32 = 119;
    spell.effect.contains(&APPLY_AREA_AURA_PARTY) || spell.effect.contains(&APPLY_AREA_AURA_PET)
}

/// `SPELL_ATTR_USES_RANGED_SLOT` (bit 1): the cast draws from the ranged weapon slot (Shoot, Auto
/// Shot, hunter shots) and so carries the ammo/projectile cast flag — "all ranged abilities have
/// this flag". upstream: SpellDefines.h / `Spell::IsRangedSpell`. (Previously mis-defined as
/// `0x0002_0000`, which is `SPELL_ATTR_ONLY_STEALTHED` — that masked the wrong bit, so `is_ranged`
/// never matched a real ranged spell.)
pub const SPELL_ATTR_USES_RANGED_SLOT: u32 = 0x0000_0002;

/// Whether the cast uses the ranged weapon slot. upstream: `Spell::IsRangedSpell`.
#[must_use]
pub fn is_ranged(spell: &SpellTemplate) -> bool {
    spell.attributes & SPELL_ATTR_USES_RANGED_SLOT != 0
}

/// The half-second every ranged-slot spell that is not auto-repeat adds to its `SpellCastTimes`
/// base — "Hunter Ranged spells need cast time + 0.5s to reflect tooltips, excluding Auto Shot":
/// Multi-Shot and Arcane Shot wind up for 0.5 s, Aimed Shot is 3.5 s, Throw and Shoot Bow are not
/// instant. Added BEFORE the `SPELLMOD_CASTING_TIME` and haste steps, and only to a spell that has
/// a `SpellCastTimes` row at all (the reference returns 0 before it for one that does not).
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:136-149)
#[must_use]
pub fn ranged_slot_cast_bonus_ms(dbc: &Dbc, spell: &SpellTemplate) -> u32 {
    /// The tooltip half-second. upstream: `castTime += 500`.
    const RANGED_SLOT_WIND_UP_MS: u32 = 500;
    if is_ranged(spell)
        && !is_auto_repeat(spell)
        && dbc.has_spell_cast_time(spell.casting_time_index)
    {
        RANGED_SLOT_WIND_UP_MS
    } else {
        0
    }
}

/// Whether an ability's hit table is measured on the caster's WEAPON skill rather than on their
/// level cap. A melee-damage-class ability always is; a ranged-damage-class one only when it draws
/// from a weapon — either by requiring one (`EquippedItemClass == ITEM_CLASS_WEAPON`) or by using
/// the ranged slot. Everything else — Blind, Net, Throw Rock, the creature Boulder/Machine Gun
/// abilities — is measured on `GetSkillMaxForLevel`, so an unmaxed weapon line costs it nothing.
///
/// Measured live: 54 of the 237 `dmgclass = 3` rows in 1.12 `spell_template` take the non-weapon
/// arm. For a creature caster the two answers coincide (`GetUnitMeleeSkill` is already `level × 5`);
/// the arm only moves the table for a player.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellUseWeaponSkill` (:1500) — "note: this is not
/// a mirror of client function - that function does not work for Bloodthirst edgecase".
#[must_use]
pub fn is_spell_use_weapon_skill(spell: &SpellTemplate) -> bool {
    /// `ITEM_CLASS_WEAPON`. upstream: ItemPrototype.h.
    const ITEM_CLASS_WEAPON: i32 = 2;
    spell.equipped_item_class == ITEM_CLASS_WEAPON
        || spell.dmg_class == DAMAGE_CLASS_MELEE
        || (spell.dmg_class == DAMAGE_CLASS_RANGED && is_ranged(spell))
}

/// Whether the cast is an auto-repeat ranged attack (Auto Shot, hunter shots, wand Shoot):
/// the server re-fires it on the ranged swing timer rather than running it once.
/// upstream: `SpellEntry::HasAttribute(SPELL_ATTR_EX2_AUTO_REPEAT)`.
#[must_use]
pub fn is_auto_repeat(spell: &SpellTemplate) -> bool {
    spell.attributes_ex2 & SPELL_ATTR_EX2_AUTO_REPEAT != 0
}

/// Whether this auto-repeat spell is broken by a cast that starts while it runs, and, starting
/// itself, breaks the generic cast. upstream:
/// `SpellEntry::HasAttribute(SPELL_ATTR_EX3_CASTING_CANCELS_AUTOREPEAT)`.
#[must_use]
pub fn cancels_auto_repeat(spell: &SpellTemplate) -> bool {
    spell.attributes_ex3 & SPELL_ATTR_EX3_CASTING_CANCELS_AUTOREPEAT != 0
}

/// `SPELL_ATTR_EX3_DEATH_PERSISTENT`: aura survives the holder's death (Warrior stances, Paladin
/// auras, flasks, Resurrection Sickness). upstream: `SpellAttributesEx3::SPELL_ATTR_EX3_DEATH_PERSISTENT`.
pub const SPELL_ATTR_EX3_DEATH_PERSISTENT: u32 = 0x0010_0000;

/// Whether `spell`'s aura survives the holder's death (`SPELL_ATTR_EX3_DEATH_PERSISTENT`).
#[must_use]
pub fn is_death_persistent(spell: &SpellTemplate) -> bool {
    spell.attributes_ex3 & SPELL_ATTR_EX3_DEATH_PERSISTENT != 0
}

/// Whether the cast's `SMSG_SPELL_START` / `SMSG_SPELL_GO` should carry `CAST_FLAG_HIDDEN_COMBATLOG`
/// (0x01), which tells the client not to write a combat-log line for it. Every triggered cast hides
/// itself — that is what makes procs quiet — **except** an auto-repeat ranged one, which is
/// re-fired internally on the swing timer and must still log each shot.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Spell` (:475,
/// `m_hideInCombatLog = (m_IsTriggeredSpell && !IsAutoRepeatRangedSpell(m_spellInfo)) || …`) read at
/// `Spell::SendSpellStart` (:3822)
#[must_use]
pub fn hides_cast_in_combat_log(spell: &SpellTemplate, triggered: bool) -> bool {
    triggered && !(is_ranged(spell) && is_auto_repeat(spell))
}

/// `SpellFamilyName` values (the class family a spell belongs to). upstream: `SpellFamily` enum
/// (DBCEnums.h).
pub const SPELLFAMILY_GENERIC: u32 = 0;
/// Mage class spell family (Cold Snap only readies frost cooldowns from this family).
pub const SPELLFAMILY_MAGE: u32 = 3;
/// Warrior class spell family (Bloodthirst / Shield Slam school-damage riders live here).
pub const SPELLFAMILY_WARRIOR: u32 = 4;
/// Warlock class spell family.
pub const SPELLFAMILY_WARLOCK: u32 = 5;
/// Priest class spell family.
pub const SPELLFAMILY_PRIEST: u32 = 6;
/// Druid class spell family (Ferocious Bite's energy-dump damage rider lives here).
pub const SPELLFAMILY_DRUID: u32 = 7;
/// Rogue class spell family (Ambush's 250% flat-bonus special case lives here).
pub const SPELLFAMILY_ROGUE: u32 = 8;
/// Hunter class spell family.
pub const SPELLFAMILY_HUNTER: u32 = 9;
/// Paladin class spell family.
pub const SPELLFAMILY_PALADIN: u32 = 10;
/// Shaman class spell family.
pub const SPELLFAMILY_SHAMAN: u32 = 11;

/// Rip's `SpellFamilyFlags` bit. upstream: `uint64(0x0000000000800000)`.
const RIP_FAMILY_FLAG: u64 = 0x0080_0000;
/// Rupture's `SpellFamilyFlags` bit. upstream: `uint64(0x0000000000100000)`.
const RUPTURE_FAMILY_FLAG: u64 = 0x0010_0000;

/// How many combo points count toward the flat attack-power rider a finisher bleed adds to each
/// of its periodic-damage ticks, or `None` when the spell carries no such rider.
///
/// The two bleeds that do are the only ones upstream hardcodes, because the term is combo-scaled
/// and no `EffectBonusCoefficientFromAP` column can express that — and indeed all six Rip ranks
/// and all six Rupture ranks carry `0` there, so nothing else in the port supplies it. Both cap
/// the points they count: Rip stops at 4 ("there is no difference, whether 4 or 5 CPs are being
/// used") and Rupture at 3.
///
/// The caller multiplies: `amount += AP * points / 100`.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicDamage` (:3187-3216)
#[must_use]
pub fn periodic_combo_ap_points(spell: &SpellTemplate, combo: u8) -> Option<u8> {
    match spell.family_name {
        SPELLFAMILY_DRUID if spell.family_flags & RIP_FAMILY_FLAG != 0 => Some(combo.min(4)),
        SPELLFAMILY_ROGUE if spell.family_flags & RUPTURE_FAMILY_FLAG != 0 => Some(combo.min(3)),
        _ => None,
    }
}

/// `SPELL_ATTR_EX_INITIATES_COMBAT_ENABLES_AUTO_ATTACK` (bit 9).
/// upstream: classic/src/game/Spells/SpellDefines.h (:75)
const SPELL_ATTR_EX_INITIATES_COMBAT_ENABLES_AUTO_ATTACK: u32 = 0x0000_0200;
/// `SPELL_ATTR_EX2_INITIATE_COMBAT_POST_CAST` (bit 20).
/// upstream: classic/src/game/Spells/SpellDefines.h (:122)
const SPELL_ATTR_EX2_INITIATE_COMBAT_POST_CAST: u32 = 0x0010_0000;
/// `SPELL_ATTR_SS_FACING_BACK` (bit 3) — the server-side-only "must be behind" bit. 16 of the
/// 22 374 live rows set it; in 1.12 that is Backstab and Exploit Weakness.
/// upstream: classic/src/game/Spells/SpellDefines.h (:193)
pub const SPELL_ATTR_SS_FACING_BACK: u32 = 0x0000_0008;
/// Pounce's `SpellFamilyFlags` bit. upstream: `IsFitToFamily(SPELLFAMILY_DRUID,
/// uint64(0x0000000000020000))`.
const POUNCE_FAMILY_FLAG: u64 = 0x0002_0000;

/// Whether the caster must be standing at the target's back for this spell to be cast at all —
/// `SPELL_FAILED_NOT_BEHIND`.
///
/// Two independent arms, exactly as upstream keeps them (the second is a "duplicate block to avoid
/// previous block complex logic"):
///
/// * the client-visible pair `SPELL_ATTR_EX2_INITIATE_COMBAT_POST_CAST` +
///   `SPELL_ATTR_EX_INITIATES_COMBAT_ENABLES_AUTO_ATTACK`, which in 1.12 is Shred's five ranks —
///   with Pounce held out by family flag, because "Facing Limitation was removed in 2.0.1, but it
///   still uses the same, old Ex-Flags";
/// * the server-side `SPELL_ATTR_SS_FACING_BACK` bit, which the reference added for Backstab.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4929-4939)
#[must_use]
pub fn requires_facing_targets_back(spell: &SpellTemplate) -> bool {
    let attr_pair = spell.attributes_ex2 & SPELL_ATTR_EX2_INITIATE_COMBAT_POST_CAST != 0
        && spell.attributes_ex & SPELL_ATTR_EX_INITIATES_COMBAT_ENABLES_AUTO_ATTACK != 0;
    let pounce =
        spell.family_name == SPELLFAMILY_DRUID && spell.family_flags & POUNCE_FAMILY_FLAG != 0;
    (attr_pair && !pounce) || spell.attributes_serverside & SPELL_ATTR_SS_FACING_BACK != 0
}

/// `SPELL_ATTR_ONLY_OUTDOORS` (bit 15): the cast is refused indoors, and the aura is stripped on
/// walking inside. upstream: classic/src/game/Spells/SpellDefines.h (:45)
pub const SPELL_ATTR_ONLY_OUTDOORS: u32 = 0x0000_8000;
/// `SPELL_ATTR_ONLY_INDOORS` (bit 14): the mirror image — the cast is refused outdoors.
/// upstream: classic/src/game/Spells/SpellDefines.h (:44)
pub const SPELL_ATTR_ONLY_INDOORS: u32 = 0x0000_4000;

/// The diminishing-returns bucket a spell belongs to. Two holders of the SAME group cannot coexist
/// on one unit (the no-stack pass treats the group as a uniqueness source), and — outside this
/// port's scope — repeat applications within the group shorten each other.
///
/// [`LimitOnly`](Self::LimitOnly) is the odd one out: it is a duration cap, not a real group, and
/// upstream explicitly excludes it from the uniqueness rule.
///
/// upstream: classic/src/game/Globals/SharedDefines.h `DiminishingGroup`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DiminishingGroup {
    /// `DIMINISHING_NONE` — not subject to diminishing returns.
    #[default]
    None,
    /// `DIMINISHING_CONTROL_STUN` — player-controlled stuns.
    ControlStun,
    /// `DIMINISHING_TRIGGER_STUN` — stuns procced by an aura (chance-on-hit talents).
    TriggerStun,
    /// `DIMINISHING_SLEEP`.
    Sleep,
    /// `DIMINISHING_CONTROL_ROOT` — immobilizing effects from cast spells.
    ControlRoot,
    /// `DIMINISHING_TRIGGER_ROOT` — immobilizing effects from triggered spells (Frostbite).
    TriggerRoot,
    /// `DIMINISHING_FEAR` — non-warlock fears.
    Fear,
    /// `DIMINISHING_CHARM`.
    Charm,
    /// `DIMINISHING_POLYMORPH`.
    Polymorph,
    /// `DIMINISHING_KIDNEYSHOT` — Kidney Shot does not diminish with Cheap Shot.
    KidneyShot,
    /// `DIMINISHING_BLIND`.
    Blind,
    /// `DIMINISHING_DEATHCOIL` — Death Coil diminishes only with another Death Coil.
    DeathCoil,
    /// `DIMINISHING_WARLOCK_FEAR` — warlock Fear, shared with Seduction.
    WarlockFear,
    /// `DIMINISHING_DISARM`.
    Disarm,
    /// `DIMINISHING_SILENCE`.
    Silence,
    /// `DIMINISHING_FREEZE` — Freezing Trap.
    Freeze,
    /// `DIMINISHING_KNOCKOUT` — also Sap; every knockout mechanic lands here.
    Knockout,
    /// `DIMINISHING_BANISH`.
    Banish,
    /// `DIMINISHING_LIMITONLY` — does not diminish, only caps the duration at 10 s.
    LimitOnly,
}

/// The two spells the reference lets a CREATURE caster diminish. Both are TBC ids, so this is empty
/// against 1.12 data; ported by number so the predicate is not silently "always false".
/// upstream: classic/src/game/Spells/SpellMgr.cpp `IsCreatureDRSpell`
const CREATURE_DR_SPELLS: [u32; 2] = [
    31480, // Kazrogal War Stomp
    36924, // Harbinger Skyriss - Mind Rend
];

/// Whether a creature-cast `spell_id` is nonetheless subject to diminishing returns.
/// upstream: classic/src/game/Spells/SpellMgr.cpp `IsCreatureDRSpell`
#[must_use]
pub fn is_creature_dr_spell(spell_id: u32) -> bool {
    CREATURE_DR_SPELLS.contains(&spell_id)
}

/// Whether this cast computes a diminishing-returns group at all: a player-controlled caster always
/// does, a creature only for the handful of [`is_creature_dr_spell`] entries.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CanSpellDiminish`
#[must_use]
pub fn can_spell_diminish(caster_player_controlled: bool, spell_id: u32) -> bool {
    caster_player_controlled || is_creature_dr_spell(spell_id)
}

/// The union of the spell's own `Mechanic` and every effect's `EffectMechanic`, as a bit per
/// mechanic id (`1 << (mechanic - 1)`).
/// upstream: classic/src/game/Spells/SpellMgr.h `GetAllSpellMechanicMask`
#[must_use]
pub fn all_spell_mechanic_mask(spell: &SpellTemplate) -> u32 {
    let bit = |mechanic: u32| {
        if mechanic == 0 {
            0
        } else {
            1_u32 << (mechanic - 1)
        }
    };
    spell
        .effect_mechanic
        .iter()
        .fold(bit(spell.mechanic), |mask, &each| mask | bit(each))
}

/// The diminishing-returns group `spell` lands in. `triggered` distinguishes a stun/root procced by
/// an aura (or fired by a triggered item cast) from a directly cast one, which upstream buckets
/// separately.
///
/// The explicit family arms come first — Kidney Shot, Blind, Freezing Trap, warlock Fear and its
/// curse siblings, Hamstring — then the mechanic mask decides.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetDiminishingReturnsGroupForSpell` (:2636)
#[must_use]
pub fn diminishing_group_for_spell(spell: &SpellTemplate, triggered: bool) -> DiminishingGroup {
    // upstream: classic/src/game/Globals/SharedDefines.h `Mechanics`
    const MECHANIC_CHARM: u32 = 1;
    const MECHANIC_DISARM: u32 = 3;
    const MECHANIC_FEAR: u32 = 5;
    const MECHANIC_ROOT: u32 = 7;
    const MECHANIC_SILENCE: u32 = 9;
    const MECHANIC_SLEEP: u32 = 10;
    const MECHANIC_STUN: u32 = 12;
    const MECHANIC_FREEZE: u32 = 13;
    const MECHANIC_KNOCKOUT: u32 = 14;
    const MECHANIC_POLYMORPH: u32 = 17;
    const MECHANIC_BANISH: u32 = 18;
    const MECHANIC_HORROR: u32 = 24;
    const MECHANIC_SAPPED: u32 = 30;

    // Explicit diminishing groups, by spell family.
    match spell.family_name {
        SPELLFAMILY_ROGUE => {
            // Kidney Shot (408 / 8643 both carry `spellfamilyflags = 2097152`).
            if spell.family_flags & 0x0020_0000 != 0 {
                return DiminishingGroup::KidneyShot;
            }
            // Blind (2094 carries `spellfamilyflags = 16777216`).
            if spell.family_flags & 0x0100_0000 != 0 {
                return DiminishingGroup::Blind;
            }
        }
        SPELLFAMILY_HUNTER => {
            // Freezing Trap
            if spell.family_flags & 0x0000_0000_0008 != 0 {
                return DiminishingGroup::Freeze;
            }
        }
        SPELLFAMILY_WARLOCK => {
            if spell.family_flags & 0x0000_0000_8000_0000 != 0 {
                // Fear — the same family bit, split by mechanic; everything else on the bit
                // (curses etc.) is duration-limited only.
                return if spell.mechanic == MECHANIC_FEAR {
                    DiminishingGroup::WarlockFear
                } else {
                    DiminishingGroup::LimitOnly
                };
            }
        }
        // Hamstring — limit duration to 10 s in PvP.
        SPELLFAMILY_WARRIOR if spell.family_flags & 0x0000_0000_0002 != 0 => {
            return DiminishingGroup::LimitOnly;
        }
        _ => {}
    }

    let mechanic = all_spell_mechanic_mask(spell);
    if mechanic == 0 {
        return DiminishingGroup::None;
    }
    let has = |id: u32| mechanic & (1 << (id - 1)) != 0;
    if has(MECHANIC_STUN) {
        return if triggered {
            DiminishingGroup::TriggerStun
        } else {
            DiminishingGroup::ControlStun
        };
    }
    if has(MECHANIC_SLEEP) {
        return DiminishingGroup::Sleep;
    }
    if has(MECHANIC_POLYMORPH) {
        return DiminishingGroup::Polymorph;
    }
    if has(MECHANIC_ROOT) {
        return if triggered {
            DiminishingGroup::TriggerRoot
        } else {
            DiminishingGroup::ControlRoot
        };
    }
    if has(MECHANIC_FEAR) {
        return DiminishingGroup::Fear;
    }
    if has(MECHANIC_CHARM) {
        return DiminishingGroup::Charm;
    }
    if has(MECHANIC_SILENCE) {
        return DiminishingGroup::Silence;
    }
    if has(MECHANIC_DISARM) {
        return DiminishingGroup::Disarm;
    }
    if has(MECHANIC_FREEZE) {
        return DiminishingGroup::Freeze;
    }
    if has(MECHANIC_KNOCKOUT) || has(MECHANIC_SAPPED) {
        return DiminishingGroup::Knockout;
    }
    if has(MECHANIC_BANISH) {
        return DiminishingGroup::Banish;
    }
    if has(MECHANIC_HORROR) {
        return DiminishingGroup::DeathCoil;
    }
    DiminishingGroup::None
}

/// The first diminishing level: a group's crowd control lands at its FULL duration.
/// upstream: classic/src/game/Entities/Unit.h `DIMINISHING_LEVEL_1`
pub const DIMINISHING_LEVEL_1: u32 = 0;
/// The second: half duration. upstream: classic/src/game/Entities/Unit.h `DIMINISHING_LEVEL_2`
pub const DIMINISHING_LEVEL_2: u32 = 1;
/// The third: a quarter of the duration.
/// upstream: classic/src/game/Entities/Unit.h `DIMINISHING_LEVEL_3`
pub const DIMINISHING_LEVEL_3: u32 = 2;
/// The fourth: the target is immune — the aura is refused outright.
/// upstream: classic/src/game/Entities/Unit.h `DIMINISHING_LEVEL_IMMUNE`
pub const DIMINISHING_LEVEL_IMMUNE: u32 = 3;

/// The window a group's diminishing level survives once nothing of that group holds the target any
/// more. The clock is restamped every time a holder of the group is applied AND every time one
/// leaves, so it counts from the crowd control FALLING OFF, not from the cast.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetDiminishing` (`> (15 * IN_MILLISECONDS)`)
pub const DIMINISHING_RESET: std::time::Duration = std::time::Duration::from_secs(15);

/// Who a [`DiminishingGroup`] diminishes against.
/// upstream: classic/src/game/Globals/SharedDefines.h `DiminishingReturnsType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiminishingReturnsType {
    /// `DRTYPE_NONE` — never diminished (it may still cap its duration).
    None,
    /// `DRTYPE_PLAYER` — diminished only when a player-controlled unit lands it on another.
    Player,
    /// `DRTYPE_ALL` — diminished in every case, creature victims included.
    All,
}

/// Which victims `group` diminishes against.
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetDiminishingReturnsGroupType` (:2749)
#[must_use]
pub fn diminishing_returns_group_type(group: DiminishingGroup) -> DiminishingReturnsType {
    match group {
        DiminishingGroup::Blind
        | DiminishingGroup::ControlStun
        | DiminishingGroup::TriggerStun
        | DiminishingGroup::KidneyShot
        | DiminishingGroup::Charm => DiminishingReturnsType::All,
        DiminishingGroup::Sleep
        | DiminishingGroup::ControlRoot
        | DiminishingGroup::TriggerRoot
        | DiminishingGroup::Fear
        | DiminishingGroup::Polymorph
        | DiminishingGroup::Silence
        | DiminishingGroup::Disarm
        | DiminishingGroup::DeathCoil
        | DiminishingGroup::Freeze
        | DiminishingGroup::Banish
        | DiminishingGroup::WarlockFear
        | DiminishingGroup::Knockout => DiminishingReturnsType::Player,
        DiminishingGroup::None | DiminishingGroup::LimitOnly => DiminishingReturnsType::None,
    }
}

/// Whether a repeat application of `group` actually SHORTENS. Every group but
/// [`Charm`](DiminishingGroup::Charm) does; charm shortens only between player-controlled units,
/// which is what keeps a mind-controlling creature's charm at full length forever.
///
/// The distinction also drives the hit counter: a group that does not diminish counts hits without
/// ever clamping at [`DIMINISHING_LEVEL_IMMUNE`], and never decays back to level 1.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `IsDiminishingReturnsGroupDurationDiminished`
/// (:2738)
#[must_use]
pub fn is_diminishing_returns_group_duration_diminished(
    group: DiminishingGroup,
    pvp: bool,
) -> bool {
    match group {
        DiminishingGroup::Charm => pvp,
        _ => true,
    }
}

/// Whether `group` tracks a diminishing level on its victim at all — the gate on both the duration
/// cut and the hit-counter increment. A [`DiminishingReturnsType::Player`] group needs `pvp`: a
/// player's Polymorph on a mob is full length every single time, while the same spell on another
/// player diminishes.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `IsSubjectToDiminishingLevels` (:2779)
#[must_use]
pub fn is_subject_to_diminishing_levels(group: DiminishingGroup, pvp: bool) -> bool {
    match diminishing_returns_group_type(group) {
        DiminishingReturnsType::All => true,
        DiminishingReturnsType::Player => pvp,
        DiminishingReturnsType::None => false,
    }
}

/// The share of a crowd control's duration that survives at diminishing `level`: all of it at
/// [`DIMINISHING_LEVEL_1`], half at 2, a quarter at 3, none at
/// [`DIMINISHING_LEVEL_IMMUNE`].
///
/// A counter above `IMMUNE` keeps the full duration, exactly as the reference's `switch` default
/// does. Only a non-diminishing group (charm outside PvP) can count that high, and such a group
/// never reaches this multiplier in the first place.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::ApplyDiminishingToDuration` (the `switch`)
#[must_use]
pub fn diminishing_duration_multiplier(level: u32) -> f32 {
    match level {
        DIMINISHING_LEVEL_2 => 0.5,
        DIMINISHING_LEVEL_3 => 0.25,
        DIMINISHING_LEVEL_IMMUNE => 0.0,
        _ => 1.0,
    }
}

/// The duration `duration_ms` is cut to by the victim's standing diminishing `level` for `group`.
///
/// `pvp` is "both sides are player-controlled" — the reference reads `UNIT_FLAG_PLAYER_CONTROLLED`
/// on the victim AND the caster, so a warlock's pet counts and a mind-controlled player does too.
/// `friendly_cast` is the reference's `!isReflected && caster->CanAssist(this)`: a spell you could
/// have helped the target with is never diminished. The `duration == -1` early-out has no equivalent
/// here — this port carries "permanent" as its own flag and never calls this for such an aura.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::ApplyDiminishingToDuration` (:8863)
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "upstream computes `int32(duration * mod)` in f32 and truncates once"
)]
pub fn apply_diminishing_to_duration(
    duration_ms: u32,
    group: DiminishingGroup,
    level: u32,
    pvp: bool,
    friendly_cast: bool,
) -> u32 {
    if group == DiminishingGroup::None || friendly_cast {
        return duration_ms;
    }
    // Some diminishings apply to mobs too (stuns, Kidney Shot, Blind, charm).
    let mut modifier = 1.0_f32;
    if is_subject_to_diminishing_levels(group, pvp)
        && is_diminishing_returns_group_duration_diminished(group, pvp)
    {
        modifier = diminishing_duration_multiplier(level);
    }
    (duration_ms as f32 * modifier) as u32
}

/// Whether any of the spell's three effect slots is something other than an aura application — an
/// EMPTY slot counts, so this is true of nearly every spell and false only for one that fills all
/// three with aura effects. The reference uses it to decide whether a wholly-diminished-away cast
/// announces itself as `SPELL_MISS_IMMUNE`.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellWithNonAuraEffect` (:121)
#[must_use]
pub fn is_spell_with_non_aura_effect(spell: &SpellTemplate) -> bool {
    /// `SPELL_EFFECT_APPLY_AURA`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:32)
    const APPLY_AURA: i32 = 6;
    /// `SPELL_EFFECT_PERSISTENT_AREA_AURA`. upstream: SpellEffectDefines.h (:53)
    const PERSISTENT_AREA_AURA: i32 = 27;
    /// `SPELL_EFFECT_APPLY_AREA_AURA_PARTY`. upstream: SpellEffectDefines.h (:61)
    const APPLY_AREA_AURA_PARTY: i32 = 35;
    /// `SPELL_EFFECT_APPLY_AREA_AURA_PET`. upstream: SpellEffectDefines.h (:145)
    const APPLY_AREA_AURA_PET: i32 = 119;
    spell.effect.iter().any(|&effect| {
        !matches!(
            effect,
            APPLY_AURA | PERSISTENT_AREA_AURA | APPLY_AREA_AURA_PARTY | APPLY_AREA_AURA_PET
        )
    })
}

/// Whether `spell` is a Paladin Seal — the aura whose presence lights `AURA_STATE_JUDGEMENT`, which
/// both un-greys the Judgement button on the client and lets the server `check_cast` gate pass.
/// upstream: `SpellMgr.h` `IsSealSpell` — `IsFitToFamily(SPELLFAMILY_PALADIN, 0x000000000A000200)`.
#[must_use]
pub fn is_seal(spell: &SpellTemplate) -> bool {
    spell.family_name == SPELLFAMILY_PALADIN && spell.family_flags & 0x0000_0000_0A00_0200 != 0
}

/// Whether `spell` has any effect that implicitly targets a unit — a triggered cast forwards the
/// parent's unit target only for such a spell; otherwise the trigger self-resolves (a self-buff,
/// area, or dest spell fills its own target map). upstream: `SpellMgr::IsSpellRequireTarget` +
/// `IsUnitTargetTarget` (the `TARGET_UNIT_*` / caster-target-position set).
#[must_use]
pub fn is_spell_require_target(spell: &SpellTemplate) -> bool {
    // TARGET_UNIT_ENEMY(6), _FRIEND(21), TARGET_UNIT(25), _PARTY(35), _FRIEND_AND_PARTY(37),
    // _FRIEND_CHAIN_HEAL(45), TARGET_LOCATION_CASTER_TARGET_POSITION(53), _UNIT_RAID(57).
    const UNIT_TARGETS: [u32; 8] = [6, 21, 25, 35, 37, 45, 53, 57];
    spell
        .implicit_target_a
        .iter()
        .chain(&spell.implicit_target_b)
        .any(|t| UNIT_TARGETS.contains(t))
}

/// Whether any effect selected by `effect_mask` applies an aura — a landing whose masked effects
/// carry no aura must not build a holder for aura effects that belong to a different unit.
#[must_use]
pub fn mask_has_aura(spell: &SpellTemplate, effect_mask: u8) -> bool {
    (0..spell.effect.len()).any(|i| {
        effect_mask & (1 << i) != 0
            && AURA_APPLY_EFFECTS.contains(&spell.effect.get(i).copied().unwrap_or(0))
    })
}

/// `spell` with the aura kind of every slot outside `effect_mask` cleared, or `None` when the mask
/// strips no aura slot (the template serves as it is). What the holder of a stripped landing is
/// built from: the slots its target is immune to, or that the cast's partial-application mask
/// dropped, carry no `Aura` — no periodic entry, no modifier, no apply or remove handler.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` →
/// `Spell::HandleEffects` per set bit of the target's effect mask, so `EffectApplyAura` never runs
/// for a stripped slot and `SpellAuraHolder::GetAuraByEffectIndex` answers null for it
#[must_use]
pub fn aura_slots_within(spell: &SpellTemplate, effect_mask: u8) -> Option<SpellTemplate> {
    let strips = spell
        .apply_aura
        .iter()
        .enumerate()
        .any(|(index, &kind)| kind != 0 && effect_mask & (1 << index) == 0);
    strips.then(|| {
        let mut masked = spell.clone();
        for (index, kind) in masked.apply_aura.iter_mut().enumerate() {
            if effect_mask & (1 << index) == 0 {
                *kind = 0;
            }
        }
        masked
    })
}

/// The effect indices of `spell` that carry an `Aura` on a holder built from `effect_mask`: the
/// slots in the mask that apply an aura. Each is one `Aura` object upstream, which runs its own
/// `OnApply` script hook.
/// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::GetAuraByEffectIndex` /
/// `Aura::GetEffIndex`
pub fn aura_effect_indices(spell: &SpellTemplate, effect_mask: u8) -> impl Iterator<Item = usize> {
    let kinds = spell.apply_aura;
    (0..kinds.len()).filter(move |&index| {
        kinds.get(index).is_some_and(|&kind| kind != 0) && effect_mask & (1 << index) != 0
    })
}

/// The effect kinds that build an aura holder: `APPLY_AURA`, `PERSISTENT_AREA_AURA`,
/// `APPLY_AREA_AURA_PARTY` and `APPLY_AREA_AURA_PET`. A paladin/hunter/druid aura is effect 35 with
/// no plain `APPLY_AURA` at all, so a test that looks only for 6 would decide those spells apply no
/// aura and skip the holder entirely. upstream: `SpellMgr.h` `IsAuraApplyEffect`.
const AURA_APPLY_EFFECTS: [i32; 4] = [6, 27, 35, 119];

/// The effect slots of `spell` that apply an aura (`IsAuraApplyEffect`), one bit per slot.
/// upstream: classic/src/game/Spells/SpellMgr.h `GetAuraEffectMask` (:130)
#[must_use]
pub fn aura_effect_mask(spell: &SpellTemplate) -> u8 {
    spell
        .effect
        .iter()
        .enumerate()
        .filter(|&(_, effect)| AURA_APPLY_EFFECTS.contains(effect))
        .fold(0_u8, |mask, (slot, _)| mask | (1_u8 << slot))
}

/// Every effect slot selected — the mask for a cast whose effects all land on one unit.
pub const ALL_EFFECTS: u8 = 0b0000_0111;

/// Splits a spell's live effects into the ones that land on the CASTER and the ones that land on
/// the unit the cast packet named, returning `(caster_mask, target_mask)`.
///
/// The 1.12 client sends a self-buff with the player's current selection in `TARGET_FLAG_UNIT`, so
/// without this split every caster-targeted effect — a self-heal, an Energize, a conjure — resolves
/// onto whatever the player had targeted. Slice and Dice shows why it must be per effect rather than
/// per spell: a dummy on the victim and the haste aura on the rogue, in one cast.
///
/// Only `TARGET_UNIT_CASTER` is resolved here. Every other implicit target keeps the packet's unit,
/// which is correct for the enemy/friend/any-unit modes and is the pre-existing behaviour for the
/// party/raid/pet/cone modes that still have no resolution of their own.
///
/// An effect whose `requiredTarget` is `TARGET_TYPE_UNKNOWN` (`SKILL_STEP`, `PORTAL`, the
/// unused `122`, …) never gathers units of its own: `FillTargetMap` builds its list and the type
/// switch has no arm for it. It reaches a unit only when an earlier effect folded it into its own
/// target mask at load (see [`unknown_effects_folded_onto_units`]); `script_targets` are the
/// spell's `spell_script_target` rows, which decide that fold for a script area target.
///
/// upstream: `Spell::FillTargetMap` → `Spell::SetTargetMap`, case `TARGET_UNIT_CASTER`
/// (`tempUnitList.push_back(m_caster)`), and the `effectTargetType` switch (Spell.cpp:600-681).
#[must_use]
pub fn split_effects_by_caster_target(
    spell: &SpellTemplate,
    script_targets: &[ScriptTarget],
) -> (u8, u8) {
    let (mut caster_mask, mut target_mask) =
        unknown_effects_folded_onto_units(spell, script_targets);
    for index in 0..spell.effect.len() {
        let effect = spell.effect.get(index).copied().unwrap_or(0);
        if effect == 0 || effect_required_target(effect) == EffectTargetType::Unknown {
            continue;
        }
        let bit = 1_u8 << index;
        let a = spell.implicit_target_a.get(index).copied().unwrap_or(0);
        let b = spell.implicit_target_b.get(index).copied().unwrap_or(0);
        // With no implicit target of its own, the effect KIND decides — an APPLY_AURA with both
        // targets empty is caster-targeted, which is why a passive would otherwise be handed to the
        // packet's unit. upstream: `Spell::FillTargetMap` falls back to
        // `SpellEffectInfoTable[Effect[i]].defaultTarget` when `targetA == targetB == TARGET_NONE`.
        let (a, b) = if a == TARGET_NONE && b == TARGET_NONE {
            (default_effect_target(effect), TARGET_NONE)
        } else {
            (a, b)
        };
        // Slot B is resolved independently upstream and contributes to the same effect, so an
        // effect that names the caster in A and something else in B lands on both. This port keeps
        // one unit per effect, so a populated B that is not itself the caster keeps the effect on
        // the packet target rather than silently dropping B's half.
        if a == TARGET_UNIT_CASTER && (b == TARGET_NONE || b == TARGET_UNIT_CASTER) {
            caster_mask |= bit;
        } else {
            target_mask |= bit;
        }
    }
    (caster_mask, target_mask)
}

/// The `TARGET_TYPE_UNKNOWN` effects of `spell` that an earlier effect folded into the target
/// mask of a unit-typed implicit target, as `(caster_mask, target_mask)`: the ones riding a
/// `TARGET_UNIT_CASTER` slot land on the caster, the rest on the packet's unit.
///
/// Upstream decides this once per spell at load. For every effect slot, in effect order, an
/// identical implicit target in a later slot is either kept (the later effect gathers its own
/// list), dropped (it gathers nothing), or folded (dropped, and the later effect runs on this
/// slot's list). A folded-away slot no longer folds anything itself. The fold rules, per the
/// target's `type`/`enumerator`:
/// - a single-unit target folds unless the source effect is `LOCATION_DEST`/`NONE`-typed;
/// - an area or chain target folds only over an identical gather: the source effect must want
///   units, the chain counts (for a chain) and radius indices must match, and for a script
///   target the `spell_script_target` rows must admit both effects alike;
/// - an area aura source drops (never folds) a later area unit target, and a `LOCATION_DEST`
///   later effect drops its unit target.
///
/// A folded `TARGET_TYPE_UNKNOWN` effect then runs wherever the source slot's units go — which is
/// only when the source effect itself consumes units.
///
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:315-427) +
/// `CheckBoundsEqualForEffects` (:241-250) + `CanEffectConsumeTarget` (:487-500)
fn unknown_effects_folded_onto_units(
    spell: &SpellTemplate,
    script_targets: &[ScriptTarget],
) -> (u8, u8) {
    let (mut caster_mask, mut target_mask) = (0_u8, 0_u8);
    for (later, fold) in unknown_effect_fold_sources(spell, script_targets)
        .into_iter()
        .enumerate()
    {
        match fold {
            Some((_, TARGET_UNIT_CASTER)) => caster_mask |= 1 << later,
            Some(_) => target_mask |= 1 << later,
            None => {}
        }
    }
    (caster_mask, target_mask)
}

/// For each `TARGET_TYPE_UNKNOWN` effect of `spell` that an earlier effect folded into the target
/// mask of a unit-typed implicit target, the `(source effect, target mode)` it rides: the effect
/// runs on the unit list the source effect gathers for that mode. `None` for every other effect.
/// The fold rules are [`unknown_effects_folded_onto_units`]'.
///
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:315-427,
/// `data.targetMask[effIdxSource][rightSource] |= (1 << effIdxTarget)`)
#[must_use]
pub fn unknown_effect_fold_sources(
    spell: &SpellTemplate,
    script_targets: &[ScriptTarget],
) -> [Option<(usize, u32)>; MAX_EFFECT_INDEX] {
    let kind = |index: usize| spell.effect.get(index).copied().unwrap_or(0);
    let slot = |index: usize, right: usize| {
        let targets = if right == 0 {
            &spell.implicit_target_a
        } else {
            &spell.implicit_target_b
        };
        targets.get(index).copied().unwrap_or(TARGET_NONE)
    };
    // One bit per (effect, slot): `1 << (effect * 2 + right)`.
    let slot_bit = |index: usize, right: usize| 1_u8 << (index * 2 + right);
    let mut ignored = 0_u8;
    let mut sources = [None; MAX_EFFECT_INDEX];
    for source in 0..MAX_EFFECT_INDEX {
        if kind(source) == 0 {
            continue;
        }
        for right_source in 0..2 {
            let target = slot(source, right_source);
            if target == TARGET_NONE || ignored & slot_bit(source, right_source) != 0 {
                continue;
            }
            for later in source..MAX_EFFECT_INDEX {
                if kind(later) == 0 {
                    continue;
                }
                let first_right = if later == source { right_source + 1 } else { 0 };
                for right_later in first_right..2 {
                    if ignored & slot_bit(later, right_later) != 0
                        || slot(later, right_later) != target
                    {
                        continue;
                    }
                    let verdict =
                        subsequent_target_verdict(spell, script_targets, source, later, target);
                    if verdict == SubsequentTarget::Kept {
                        continue;
                    }
                    ignored |= slot_bit(later, right_later);
                    if verdict == SubsequentTarget::Folded
                        && effect_required_target(kind(later)) == EffectTargetType::Unknown
                        && is_unit_target_type(target)
                        && effect_fills_unit_targets(spell, source)
                        && let Some(fold) = sources.get_mut(later)
                        && fold.is_none()
                    {
                        *fold = Some((source, target));
                    }
                }
            }
        }
    }
    sources
}

/// Whether effect `index`'s resolved implicit type reaches `Spell::FillUnitTargets` — a fixed
/// unit-ish `requiredTarget`, or a `DYNAMIC` one whose target modes resolve it to `UNIT` /
/// `UNIT_DEST` (a lock or gameobject mode in either slot outranks the unit one).
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:266-312) +
/// classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:613-630)
fn effect_fills_unit_targets(spell: &SpellTemplate, index: usize) -> bool {
    let effect = spell.effect.get(index).copied().unwrap_or(0);
    match effect_required_target(effect) {
        EffectTargetType::Dynamic | EffectTargetType::DynamicAny => {
            let a = spell.implicit_target_a.get(index).copied().unwrap_or(0);
            let b = spell.implicit_target_b.get(index).copied().unwrap_or(0);
            let types = [implicit_target_type(a), implicit_target_type(b)];
            !types.iter().any(|kind| {
                matches!(
                    kind,
                    ImplicitTargetType::Lock | ImplicitTargetType::GameObject
                )
            }) && types.contains(&ImplicitTargetType::Unit)
        }
        _ => !effect_discards_unit_targets(effect),
    }
}

/// Whether a `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS` spell must fail when the unit list effect
/// `index` gathered comes out empty: the effect reaches `Spell::FillUnitTargets` and names a
/// `TARGET_TYPE_UNIT`/`_PLAYER` implicit target in slot A or B, and an empty list for such a slot
/// is `SPELL_FAILED_BAD_TARGETS`. The check is per effect slot, because upstream keeps one list per
/// slot (`TempTargetingData.data[i].tmpUnitList[A/B]`): one empty slot fails the cast even when
/// another slot gathered units. A `TARGET_UNIT_CASTER` slot is not counted: its list is the
/// caster, which `Spell::CheckTarget` never strikes off. A slot left `TARGET_NONE` (the effect
/// falling back on its default target) has `SpellTargetInfoTable[0]`'s `TARGET_TYPE_UNKNOWN`, so it
/// never trips the check either. The `TARGET_TYPE_SPECIAL_DEST` effect calls `FillUnitTargets`
/// too, so it counts alongside the unit-filling ones.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:767-776) over
/// `Spell::FillTargetMap` (:604-630)
#[must_use]
pub fn requires_unit_targets_at(spell: &SpellTemplate, index: usize) -> bool {
    if spell.attributes_ex & SPELL_ATTR_EX_REQUIRE_ALL_TARGETS == 0 {
        return false;
    }
    let effect = spell.effect.get(index).copied().unwrap_or(0);
    if effect == 0
        || !(effect_fills_unit_targets(spell, index)
            || effect_required_target(effect) == EffectTargetType::SpecialDest)
    {
        return false;
    }
    [&spell.implicit_target_a, &spell.implicit_target_b]
        .iter()
        .filter_map(|slots| slots.get(index).copied())
        .any(|target| target != TARGET_UNIT_CASTER && is_unit_target_type(target))
}

/// Effect `index`'s two implicit target modes as `Spell::FillTargetMap` reads them: the row's
/// `(A, B)`, or — when both are `TARGET_NONE` — the effect kind's `defaultTarget` in A.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:576-584) over
/// classic/src/game/Spells/SpellTargets.cpp `SpellEffectInfoTable` (`defaultTarget`)
#[must_use]
pub fn effect_target_modes(spell: &SpellTemplate, index: usize) -> (u32, u32) {
    let a = spell.implicit_target_a.get(index).copied().unwrap_or(0);
    let b = spell.implicit_target_b.get(index).copied().unwrap_or(0);
    if a == TARGET_NONE && b == TARGET_NONE {
        (
            default_effect_target(spell.effect.get(index).copied().unwrap_or(0)),
            TARGET_NONE,
        )
    } else {
        (a, b)
    }
}

/// One spell's precalculated targeting: per effect its resolved implicit type, and per effect and
/// side (`0` = A, `1` = B) the effects whose units that side's list carries and whether the side
/// is ignored because an earlier side already names the same target.
///
/// upstream: classic/src/game/Spells/SpellTargets.h `SpellTargetingData` (:45-51)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpellTargetingData {
    /// `implicitType[i]`: the effect's `requiredTarget`, or for a `DYNAMIC`/`DYNAMIC_ANY` one the
    /// type its target modes resolve it to.
    pub implicit_type: [EffectTargetType; MAX_EFFECT_INDEX],
    /// `targetMask[i][side]`: the effect's own bit plus every later effect folded onto this side.
    pub target_mask: [[u8; 2]; MAX_EFFECT_INDEX],
    /// `ignoredTargets[i]`: the sides an earlier identical side dropped or folded away.
    pub ignored: [[bool; 2]; MAX_EFFECT_INDEX],
}

/// Effect `index`'s resolved implicit type: a fixed `requiredTarget` as it stands, a
/// `DYNAMIC`/`DYNAMIC_ANY` one resolved from its two target modes — a lock, then a gameobject,
/// then a location-plus-unit pair (`UNIT_DEST`), then a unit, then a destination (or any
/// `DYNAMIC_ANY` effect), then nothing for a source-only or empty pair. A pair none of those fit
/// is upstream's "failed to pick type" error row, left `TARGET_TYPE_UNKNOWN`.
///
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:262-312)
#[must_use]
pub fn effect_implicit_type(spell: &SpellTemplate, index: usize) -> EffectTargetType {
    let effect = spell.effect.get(index).copied().unwrap_or(0);
    let required = effect_required_target(effect);
    if !matches!(
        required,
        EffectTargetType::Dynamic | EffectTargetType::DynamicAny
    ) {
        return required;
    }
    let a = spell.implicit_target_a.get(index).copied().unwrap_or(0);
    let b = spell.implicit_target_b.get(index).copied().unwrap_or(0);
    let (type_a, type_b) = (implicit_target_type(a), implicit_target_type(b));
    let either = |kind: ImplicitTargetType| type_a == kind || type_b == kind;
    if either(ImplicitTargetType::Lock) {
        EffectTargetType::Lock
    } else if either(ImplicitTargetType::GameObject) {
        EffectTargetType::GameObject
    } else if (type_a == ImplicitTargetType::LocationDest && type_b == ImplicitTargetType::Unit)
        || (type_a == ImplicitTargetType::Unit && type_b == ImplicitTargetType::LocationDest)
    {
        EffectTargetType::UnitDest
    } else if either(ImplicitTargetType::Unit) {
        EffectTargetType::Unit
    } else if either(ImplicitTargetType::LocationDest) || required == EffectTargetType::DynamicAny {
        EffectTargetType::LocationDest
    } else if (type_a == ImplicitTargetType::LocationSrc || a == TARGET_NONE) && b == TARGET_NONE {
        EffectTargetType::None
    } else {
        EffectTargetType::Unknown
    }
}

/// Whether an effect of resolved implicit type `kind` hands its sides' units to
/// `Spell::FillUnitTargets` as effect-carrying targets: the unit, unit-and-destination, corpse
/// (which falls through to the unit arm) and area-aura types. (`SPECIAL_DEST`, the persistent
/// area aura, fills its units too, but executionless.)
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:612-630)
#[must_use]
pub fn implicit_type_fills_units(kind: EffectTargetType) -> bool {
    matches!(
        kind,
        EffectTargetType::Unit
            | EffectTargetType::UnitDest
            | EffectTargetType::Corpse
            | EffectTargetType::SpecialUnit
    )
}

/// `TARGET_FLAG_UNIT`, `TARGET_FLAG_UNIT_ENEMY` and `TARGET_FLAG_UNIT_ALLY`: the spell's
/// `Targets` flags that name a unit. upstream: classic/src/game/Spells/SpellTargetDefines.h
const TARGET_FLAGS_UNIT: u32 = 0x0000_0002 | 0x0000_0080 | 0x0000_0100;
/// `TARGET_FLAG_UNIT_DEAD`. upstream: classic/src/game/Spells/SpellTargetDefines.h
const TARGET_FLAG_UNIT_DEAD: u32 = 0x0000_0400;
/// `TARGET_FLAG_CORPSE_ENEMY` and `TARGET_FLAG_CORPSE_ALLY`.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h
const TARGET_FLAGS_CORPSE: u32 = 0x0000_0200 | 0x0000_8000;

/// Whether a spell's `Targets` flags `mask` can fill an effect of resolved implicit type `kind`
/// that names no target mode of its own.
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::CanEffectBeFilledWithMask`
/// (:470-485)
#[must_use]
pub fn can_effect_be_filled_with_mask(kind: EffectTargetType, mask: u32) -> bool {
    /// `TARGET_FLAG_ITEM`, `TARGET_FLAG_GAMEOBJECT`, `TARGET_FLAG_LOCKED`.
    const ITEM: u32 = 0x0000_0010;
    const GAMEOBJECT: u32 = 0x0000_0800;
    const LOCKED: u32 = 0x0000_4000;
    let wanted = match kind {
        EffectTargetType::SpecialDest | EffectTargetType::LocationDest => TARGET_FLAG_DEST_LOCATION,
        EffectTargetType::GameObject => GAMEOBJECT | LOCKED,
        EffectTargetType::UnitDest => {
            TARGET_FLAGS_UNIT | TARGET_FLAG_UNIT_DEAD | TARGET_FLAG_DEST_LOCATION
        }
        EffectTargetType::Unit => TARGET_FLAGS_UNIT | TARGET_FLAG_UNIT_DEAD,
        EffectTargetType::Corpse => TARGET_FLAGS_CORPSE,
        EffectTargetType::Lock => GAMEOBJECT | LOCKED | ITEM,
        EffectTargetType::Item => LOCKED | ITEM,
        _ => 0,
    };
    mask & wanted != 0
}

/// Whether `Spell::FillFromTargetFlags` fills an effect's unit list from the cast's explicit unit
/// target for `Targets` flags `mask`: a unit flag, or else a corpse flag (whose unit target, when
/// the cast names one, is taken first).
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillFromTargetFlags` (:7803-7814)
#[must_use]
pub fn target_flags_name_a_unit(mask: u32) -> bool {
    mask & (TARGET_FLAGS_UNIT | TARGET_FLAGS_CORPSE) != 0
}

/// Whether target mode `target` is tabled `TARGET_TYPE_UNIT` or `TARGET_TYPE_PLAYER` — the two
/// types whose empty list fails a `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS` spell.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:767-768)
#[must_use]
pub fn target_mode_requires_units(target: u32) -> bool {
    matches!(
        implicit_target_type(target),
        ImplicitTargetType::Unit | ImplicitTargetType::Player
    )
}

/// Whether target mode `target` is a single-unit `TARGET_TYPE_UNIT` mode — the kind an area
/// aura takes for its owner. upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap`
/// (:557, :563)
#[must_use]
pub fn is_single_unit_target(target: u32) -> bool {
    implicit_target_type(target) == ImplicitTargetType::Unit
        && target_enumerator(target) == TargetEnumerator::Single
}

/// Whether target mode `target` is tabled `TARGET_TYPE_UNIT` — not `TARGET_TYPE_PLAYER`, whose
/// four `_NYI` rows `FillTargetMap`'s `TARGET_TYPE_UNIT_DEST` special case does not count as a
/// unit mode. upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable` (`type`)
#[must_use]
pub fn is_unit_type_target(target: u32) -> bool {
    implicit_target_type(target) == ImplicitTargetType::Unit
}

/// Whether target mode `target` enumerates an area (`TARGET_ENUMERATOR_AOE`).
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable` (`enumerator`)
#[must_use]
pub fn is_aoe_target(target: u32) -> bool {
    target_enumerator(target) == TargetEnumerator::Aoe
}

/// Whether an effect filled from the spell's `Targets` flags is a NEUTRAL fill: the flags name a
/// unit, and neither an ally nor an enemy. `Spell::CheckTarget` then treats the unit as a script
/// target, sparing it the line-of-sight, ghost and dead-target tests.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillFromTargetFlags` (:7803-7809)
#[must_use]
pub fn target_flags_fill_neutrally(mask: u32) -> bool {
    /// `TARGET_FLAG_UNIT`. upstream: classic/src/game/Spells/SpellTargetDefines.h (:96)
    const TARGET_FLAG_UNIT: u32 = 0x0000_0002;
    mask & TARGET_FLAGS_UNIT == TARGET_FLAG_UNIT
}

/// The `los` column of upstream's `SpellTargetInfoTable`: what a unit gathered for a target mode
/// is line-of-sight tested against.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTargetLOS` (:167-172)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetLos {
    /// `TARGET_LOS_CASTER`, the table default: the casting object.
    Caster,
    /// `TARGET_LOS_SRC`: the cast's source point.
    Src,
    /// `TARGET_LOS_DEST`: the cast's destination.
    Dest,
}

/// Target mode `target`'s `los`.
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable` (:31-97)
#[must_use]
pub fn target_los(target: u32) -> TargetLos {
    match target {
        7 | 15 | 30 | 33 | 51 => TargetLos::Src,
        8 | 16 | 31 | 34 | 52 => TargetLos::Dest,
        _ => TargetLos::Caster,
    }
}

/// Whether target mode `target` is a `TARGET_TYPE_UNIT` row filtered `TARGET_SCRIPT` — the
/// `spell_script_target` modes `Spell::CheckTarget` spares its unselectable, line-of-sight, ghost
/// and dead-target tests.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget` (:6952)
#[must_use]
pub fn is_unit_script_target(target: u32) -> bool {
    implicit_target_type(target) == ImplicitTargetType::Unit && is_script_target(target)
}

/// Whether target mode `target` is filtered `TARGET_HELPFUL`.
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable` (`filter`)
#[must_use]
pub fn is_helpful_target(target: u32) -> bool {
    target_filter(target) == FILTER_HELPFUL
}

/// Whether target mode `target` is filtered `TARGET_HARMFUL`.
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable` (`filter`)
#[must_use]
pub fn is_harmful_target(target: u32) -> bool {
    target_filter(target) == FILTER_HARMFUL
}

/// Whether target mode `target` chains (`TARGET_ENUMERATOR_CHAIN`).
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable` (`enumerator`)
#[must_use]
pub fn is_chain_target(target: u32) -> bool {
    target_enumerator(target) == TargetEnumerator::Chain
}

/// `IsCheckCastTarget`: whether target mode `target` is one `Spell::CheckCast` vets for
/// attackability and assistability — a non-script single or chain unit mode, less the five it
/// never checks.
/// upstream: classic/src/game/Spells/SpellMgr.h `IsCheckCastTarget` (:964-982)
#[must_use]
pub fn is_check_cast_target(target: u32) -> bool {
    implicit_target_type(target) == ImplicitTargetType::Unit
        && !is_script_target(target)
        && matches!(
            target_enumerator(target),
            TargetEnumerator::Single | TargetEnumerator::Chain
        )
        // TARGET_UNIT_CASTER, _ENEMY_NEAR_CASTER, _FRIEND_NEAR_CASTER, _NEAR_CASTER,
        // _CASTER_MASTER: "never check anything".
        && !matches!(target, 1..=4 | 27)
}

/// `spell`'s [`SpellTargetingData`]: every effect's resolved implicit type, then — effect by
/// effect, side by side — each later side naming the same target either kept (it gathers its own
/// list), dropped (it gathers nothing), or folded (it gathers nothing and its effect's bit joins
/// the earlier side's `targetMask`), per [`subsequent_target_verdict`]. A side already ignored
/// folds nothing further. `script_targets` are the spell's `spell_script_target` rows.
///
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:262-427)
#[must_use]
pub fn spell_targeting_data(
    spell: &SpellTemplate,
    script_targets: &[ScriptTarget],
) -> SpellTargetingData {
    let kind = |index: usize| spell.effect.get(index).copied().unwrap_or(0);
    let slot = |index: usize, right: usize| {
        let targets = if right == 0 {
            &spell.implicit_target_a
        } else {
            &spell.implicit_target_b
        };
        targets.get(index).copied().unwrap_or(TARGET_NONE)
    };
    let mut data = SpellTargetingData {
        implicit_type: [EffectTargetType::Unknown; MAX_EFFECT_INDEX],
        target_mask: [[1, 1], [2, 2], [4, 4]],
        ignored: [[false; 2]; MAX_EFFECT_INDEX],
    };
    for (index, implicit) in data.implicit_type.iter_mut().enumerate() {
        if kind(index) != 0 {
            *implicit = effect_implicit_type(spell, index);
        }
    }
    for source in 0..MAX_EFFECT_INDEX {
        if kind(source) == 0 {
            continue;
        }
        for right_source in 0..2 {
            let target = slot(source, right_source);
            if target == TARGET_NONE || is_ignored(&data, source, right_source) {
                continue;
            }
            for later in source..MAX_EFFECT_INDEX {
                if kind(later) == 0 {
                    continue;
                }
                let first_right = if later == source { right_source + 1 } else { 0 };
                for right_later in first_right..2 {
                    if is_ignored(&data, later, right_later) || slot(later, right_later) != target {
                        continue;
                    }
                    let verdict =
                        subsequent_target_verdict(spell, script_targets, source, later, target);
                    if verdict == SubsequentTarget::Kept {
                        continue;
                    }
                    if verdict == SubsequentTarget::Folded
                        && let Some(mask) = data
                            .target_mask
                            .get_mut(source)
                            .and_then(|sides| sides.get_mut(right_source))
                    {
                        *mask |= 1 << later;
                    }
                    if let Some(ignored) = data
                        .ignored
                        .get_mut(later)
                        .and_then(|sides| sides.get_mut(right_later))
                    {
                        *ignored = true;
                    }
                }
            }
        }
    }
    data
}

/// Whether side `right` of effect `index` is ignored in `data`.
fn is_ignored(data: &SpellTargetingData, index: usize, right: usize) -> bool {
    data.ignored
        .get(index)
        .and_then(|sides| sides.get(right))
        .copied()
        .unwrap_or(false)
}

/// What a later effect slot naming the same implicit target as an earlier one does with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubsequentTarget {
    /// The later slot gathers its own list.
    Kept,
    /// The later slot gathers nothing (upstream's `ignore` without the `targetMask` fold).
    Dropped,
    /// The later slot gathers nothing and its effect runs on the earlier slot's list.
    Folded,
}

/// The fold verdict for effect `later` re-naming `target`, already named by effect `source`.
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:366-420)
fn subsequent_target_verdict(
    spell: &SpellTemplate,
    script_targets: &[ScriptTarget],
    source: usize,
    later: usize,
    target: u32,
) -> SubsequentTarget {
    let kind = |index: usize| spell.effect.get(index).copied().unwrap_or(0);
    let source_type = effect_required_target(kind(source));
    let target_type = implicit_target_type(target);
    let enumerator = target_enumerator(target);
    // The two exceptions drop the later slot without folding it.
    if (source_type == EffectTargetType::SpecialUnit
        && target_type == ImplicitTargetType::Unit
        && enumerator != TargetEnumerator::Single)
        || (effect_required_target(kind(later)) == EffectTargetType::LocationDest
            && target_type == ImplicitTargetType::Unit)
    {
        return SubsequentTarget::Dropped;
    }
    match target_type {
        ImplicitTargetType::LocationSrc
        | ImplicitTargetType::LocationDest
        | ImplicitTargetType::Lock => SubsequentTarget::Folded,
        ImplicitTargetType::GameObject | ImplicitTargetType::Unit | ImplicitTargetType::Player => {
            // `CanEffectConsumeTarget`: only a UNIT-typed target refuses a `LOCATION_DEST` or
            // `NONE` source effect.
            let consumable = target_type != ImplicitTargetType::Unit
                || !matches!(
                    source_type,
                    EffectTargetType::LocationDest | EffectTargetType::None
                );
            if enumerator == TargetEnumerator::Single && consumable {
                return SubsequentTarget::Folded;
            }
            if source_type == EffectTargetType::None {
                return SubsequentTarget::Kept;
            }
            let differs = |column: &[u32; 3]| column.get(source) != column.get(later);
            if enumerator == TargetEnumerator::Chain && differs(&spell.effect_chain_target) {
                return SubsequentTarget::Kept;
            }
            if differs(&spell.radius_index) {
                return SubsequentTarget::Kept;
            }
            // `CheckBoundsEqualForEffects`: every script row must bar both effects or neither.
            if is_script_target(target)
                && source != later
                && script_targets.iter().any(|row| {
                    row.can_not_hit_with_spell_effect(source)
                        != row.can_not_hit_with_spell_effect(later)
                })
            {
                return SubsequentTarget::Kept;
            }
            SubsequentTarget::Folded
        }
        ImplicitTargetType::Unknown => SubsequentTarget::Kept,
    }
}

/// The `type` column of upstream's `SpellTargetInfoTable` (classic has no `TARGET_TYPE_CORPSE`
/// row). upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTargetImplicitType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImplicitTargetType {
    Unknown,
    LocationSrc,
    LocationDest,
    GameObject,
    Unit,
    Player,
    Lock,
}

/// An implicit target's `type`.
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable` (:31-97)
fn implicit_target_type(target: u32) -> ImplicitTargetType {
    match target {
        22 => ImplicitTargetType::LocationSrc,
        9 | 10 | 17 | 18 | 32 | 39 | 41..=44 | 46..=50 | 53 | 55 | 63 => {
            ImplicitTargetType::LocationDest
        }
        23 | 40 | 51 | 52 => ImplicitTargetType::GameObject,
        11..=14 | 62 => ImplicitTargetType::Player,
        26 => ImplicitTargetType::Lock,
        _ if is_unit_target_type(target) => ImplicitTargetType::Unit,
        _ => ImplicitTargetType::Unknown,
    }
}

/// The `enumerator` column of upstream's `SpellTargetInfoTable`.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTargetEnumerator`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetEnumerator {
    Unknown,
    Single,
    Chain,
    Aoe,
    Cone,
}

/// An implicit target's `enumerator`.
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable` (:31-97)
fn target_enumerator(target: u32) -> TargetEnumerator {
    match target {
        1 | 5 | 11 | 13 | 14 | 21 | 23 | 25..=27 | 35 | 57 | 62 => TargetEnumerator::Single,
        2..=4 | 6 | 12 | 37 | 38 | 40 | 45 | 58 | 61 => TargetEnumerator::Chain,
        7 | 8 | 15 | 16 | 20 | 28..=31 | 33 | 34 | 36 | 51 | 52 | 56 => TargetEnumerator::Aoe,
        24 | 54 | 59 | 60 => TargetEnumerator::Cone,
        _ => TargetEnumerator::Unknown,
    }
}

/// The effects that reach the `chain_index`-th unit of a chain cast (`0` is the primary target,
/// `1` the first jump, and so on).
///
/// A chain count is stored PER EFFECT, so one spell can jump with some of its effects and not with
/// others. Thunderfury is the clearest case: its resistance debuff carries `EffectChainTarget = 5`
/// while its 300-damage bolt and its cyclone slow carry `0`, so the lightning arcs a debuff to five
/// enemies but only the primary is damaged and only the primary is slowed. An effect with no chain
/// count of its own reaches the primary alone.
///
/// upstream: `Spell::FillTargetMap` — `targetingData.chainTargetCount[i]` is per effect index, and
/// the per-target `effectHitMask` is fixed when the target list is built.
#[must_use]
pub fn effects_reaching_chain_index(spell: &SpellTemplate, chain_index: u8) -> u8 {
    effects_reaching_chain_index_with(spell, spell.effect_chain_target, chain_index)
}

/// [`effects_reaching_chain_index`] over the caster's per-effect chain counts `chain` — the
/// `EffectChainTarget` values after its `SPELLMOD_JUMP_TARGETS`.
#[must_use]
pub fn effects_reaching_chain_index_with(
    spell: &SpellTemplate,
    chain: [u32; 3],
    chain_index: u8,
) -> u8 {
    let mut mask = 0_u8;
    for index in 0..spell.effect.len() {
        if spell.effect.get(index).copied().unwrap_or(0) == 0 {
            continue;
        }
        // `EffectChainTarget` counts the primary itself, so 0 and 1 both mean "primary only".
        let reach = chain.get(index).copied().unwrap_or(0).max(1);
        if u32::from(chain_index) < reach {
            mask |= 1_u8 << index;
        }
    }
    mask
}

/// Which walk a chain spell takes from its primary target.
/// upstream: classic/src/game/Spells/SpellTargets.cpp (the enumerator → `SCHEME_*` table)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainScheme {
    /// `SCHEME_CLOSEST_CHAIN` — a `TARGET_UNIT_ENEMY` chain hops to the nearest hostile
    /// (Chain Lightning, Cleave, Multi-Shot).
    Closest,
    /// `SCHEME_LOWEST_HP_CHAIN` — a `TARGET_UNIT_FRIEND_CHAIN_HEAL` chain hops to the most
    /// wounded ally (Chain Heal).
    LowestHp,
}

/// The walk a chain spell takes and how many units it may reach in total (the primary included),
/// or `None` when the spell does not chain at all.
///
/// The chain count is the largest `EffectChainTarget` on the spell; the walk comes from the
/// chaining effect's own implicit target A, because that is the enumerator upstream maps to a
/// scheme. A chain count on any other enumerator (`TARGET_UNIT`, the random chain) is not one of
/// the two walks modelled here.
///
/// upstream: classic/src/game/Spells/SpellTargets.cpp `TARGET_UNIT_ENEMY` →
/// `SCHEME_CLOSEST_CHAIN` / `TARGET_UNIT_FRIEND_CHAIN_HEAL` → `SCHEME_LOWEST_HP_CHAIN`
#[must_use]
pub fn chain_scheme(spell: &SpellTemplate) -> Option<(ChainScheme, usize)> {
    chain_scheme_with(spell, spell.effect_chain_target)
}

/// [`chain_scheme`] over the caster's per-effect chain counts `chain` — the `EffectChainTarget`
/// values after its `SPELLMOD_JUMP_TARGETS`, so The Earthfury 8-piece turns Healing Wave (count 0
/// on its chain-heal target) into a three-link chain.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetSpellRangeAndRadius` (:7550-7554)
#[must_use]
pub fn chain_scheme_with(spell: &SpellTemplate, chain: [u32; 3]) -> Option<(ChainScheme, usize)> {
    let count = chain.iter().copied().max().unwrap_or(0) as usize;
    if count <= 1 {
        return None;
    }
    let scheme = chain
        .iter()
        .enumerate()
        .filter(|&(_, &chain)| chain > 1)
        .find_map(
            |(index, _)| match spell.implicit_target_a.get(index).copied().unwrap_or(0) {
                TARGET_UNIT_ENEMY => Some(ChainScheme::Closest),
                TARGET_UNIT_FRIEND_CHAIN_HEAL => Some(ChainScheme::LowestHp),
                _ => None,
            },
        )?;
    Some((scheme, count))
}

/// The per-jump damage falloff effect `effect_index` carries onto the `chain_index`-th unit of a
/// chain cast (`0` is the primary target, `1` the first jump, and so on): `DmgMultiplier` raised to
/// the jump number, so Chain Lightning's `0.7` deals 100% / 70% / 49% down its three links.
///
/// The falloff only exists for an effect upstream flags in `m_applyMultiplierMask` — an effect
/// whose implicit target A is [`TARGET_UNIT_ENEMY`] or [`TARGET_UNIT_FRIEND_CHAIN_HEAL`] *and*
/// whose `EffectChainTarget` exceeds 1. Every other effect (including the `DmgMultiplier` that
/// Execute and Ferocious Bite reuse the same column for as a per-resource rider) keeps `1.0`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::InitializeDamageMultipliers` +
/// `Spell::ExecuteEffects` (`m_damageMultipliers[i] *= DmgMultiplier[i]` after each struck target).
#[must_use]
pub fn chain_damage_falloff(spell: &SpellTemplate, effect_index: usize, chain_index: u8) -> f32 {
    chain_damage_falloff_with(spell, spell.effect_chain_target, effect_index, chain_index)
}

/// [`chain_damage_falloff`] over the caster's per-effect chain counts `chain`, the counts
/// `InitializeDamageMultipliers` tests after its `SPELLMOD_JUMP_TARGETS` — so a chain the spellmod
/// created (Healing Wave under The Earthfury 8-piece) falls off by its `DmgMultiplier` too.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::InitializeDamageMultipliers` (:1660-1677)
#[must_use]
pub fn chain_damage_falloff_with(
    spell: &SpellTemplate,
    chain: [u32; 3],
    effect_index: usize,
    chain_index: u8,
) -> f32 {
    chain_damage_falloff_modded(
        spell,
        chain,
        spell.dmg_multiplier,
        effect_index,
        chain_index,
    )
}

/// [`chain_damage_falloff_with`] over per-effect jump multipliers `multipliers` — the row's
/// `DmgMultiplier` after the caster's `SPELLMOD_EFFECT_PAST_FIRST` (The Ten Storms 3-piece raises
/// Chain Heal's `0.5` to `0.65`), compounded once per jump.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::ExecuteEffects` (:4566-4574)
#[must_use]
pub fn chain_damage_falloff_modded(
    spell: &SpellTemplate,
    chain: [u32; 3],
    multipliers: [f32; 3],
    effect_index: usize,
    chain_index: u8,
) -> f32 {
    if chain_index == 0 {
        return 1.0;
    }
    if spell.effect.get(effect_index).copied().unwrap_or(0) == 0 {
        return 1.0;
    }
    let target_a = spell
        .implicit_target_a
        .get(effect_index)
        .copied()
        .unwrap_or(0);
    if !matches!(target_a, TARGET_UNIT_ENEMY | TARGET_UNIT_FRIEND_CHAIN_HEAL) {
        return 1.0;
    }
    if chain.get(effect_index).copied().unwrap_or(0) <= 1 {
        return 1.0;
    }
    multipliers
        .get(effect_index)
        .copied()
        .unwrap_or(1.0)
        .powi(i32::from(chain_index))
}

/// The implicit target an effect kind falls back to when the row names none — the port of the
/// `defaultTarget` column of upstream's `SpellEffectInfoTable`. Only the entries that resolve to a
/// unit matter here; every other effect kind returns [`TARGET_NONE`] and keeps the packet's target.
/// upstream: `SpellTargets.cpp` `SpellEffectInfoTable`.
#[must_use]
fn default_effect_target(effect: i32) -> u32 {
    match effect {
        // APPLY_AURA, SUMMON_CHANGE_ITEM, SPAWN, TRADE_SKILL, SEND_EVENT, SANCTUARY.
        6 | 34 | 46 | 47 | 61 | 79 => TARGET_UNIT_CASTER,
        // SCHOOL_DAMAGE.
        2 => TARGET_UNIT_ENEMY,
        // LEARN_PET_SPELL.
        57 => TARGET_UNIT_CASTER_PET,
        // BIND, RESURRECT, CREATE_ITEM, LEARN_SPELL, SKILL_STEP, SUMMON_PLAYER,
        // SKIN_PLAYER_CORPSE, SKILL, SEND_TAXI — "any unit", i.e. the packet's target.
        11 | 18 | 24 | 36 | 44 | 85 | 116 | 118 | 123 => TARGET_UNIT,
        _ => TARGET_NONE,
    }
}

/// Whether `spell` grants combo points through `SPELL_EFFECT_ADD_COMBO_POINTS` — the marker for a
/// proc trigger that must be cast AFTER a finisher spends its points (Ruthlessness 14157, Seal Fate
/// 14189), rather than inline during effect handling where the consume would wipe it.
/// upstream: the `case 14189: case 14157:` arm of `Unit::HandleProcTriggerSpellAuraProc`, which
/// defers via `Spell::AddTriggeredSpell` for exactly these combo-granting triggers.
#[must_use]
pub fn grants_combo_points(spell: &SpellTemplate) -> bool {
    /// Ruthlessness' granted point.
    const RUTHLESSNESS: u32 = 14157;
    /// Seal Fate's granted point.
    const SEAL_FATE: u32 = 14189;
    // Exactly the two ids upstream defers, not "anything that adds a combo point". Setup (15250)
    // also adds a point but procs on dodge/parry rather than on a cast, so deferring it would park
    // its point in the queue waiting for a cast that may never come.
    matches!(spell.id, RUTHLESSNESS | SEAL_FATE)
}

/// Scales an aura duration between its `SpellDuration.dbc` base and maximum by the combo points
/// spent — the finisher rule that makes Slice and Dice 6s at zero points and 21s at five, and
/// Rupture 6s to 16s. A row with no headroom (`max <= base`) is returned unchanged, as are casts
/// with no points. Points above five do not over-scale.
///
/// upstream: `CalculateSpellDuration` —
/// `duration += int32((maxduration - duration) * caster->GetComboPoints() / 5)`.
#[must_use]
pub fn combo_scaled_duration(base_ms: u32, max_ms: u32, combo: u8) -> u32 {
    if max_ms <= base_ms {
        return base_ms;
    }
    base_ms + (max_ms - base_ms) * u32::from(combo.min(5)) / 5
}

/// Whether every aura-applying effect of `spell` implicitly targets the caster, so the aura holder
/// belongs on the caster no matter which unit the client packet named. This is the per-effect
/// `TARGET_UNIT_CASTER` resolution the cast pipeline otherwise lacks: the 1.12 client sends a
/// self-buff with the player's current selection in `TARGET_FLAG_UNIT`, and without this the buff
/// would land on the selected enemy.
///
/// Scoped to the aura effects alone, because a spell may split its effects across units — Slice and
/// Dice is `EffectImplicitTargetA = [TARGET_UNIT_ENEMY, TARGET_UNIT_CASTER]`, a dummy on the victim
/// plus the haste aura on the rogue — so a whole-spell "self only" test (`is_only_self_target`)
/// would miss it. Only the aura's holder moves; the non-aura effects still land on the struck unit.
///
/// A spell whose aura effects disagree with each other (Mind Control, Health Funnel, Drain Soul —
/// 79 rows in 1.12) needs a genuine per-effect target map to place one holder per unit, which this
/// predicate deliberately does not attempt: it reports `false` so those keep the struck target.
///
/// upstream: `Spell::FillTargetMap` → `Spell::SetTargetMap` case `TARGET_UNIT_CASTER`
/// (`tempUnitList.push_back(m_caster)`, Spell.cpp:2064).
#[must_use]
pub fn aura_effects_target_caster(spell: &SpellTemplate) -> bool {
    const EFFECT_APPLY_AURA: i32 = 6;
    let mut saw_aura = false;
    for index in 0..spell.effect.len() {
        if spell.effect.get(index).copied().unwrap_or(0) != EFFECT_APPLY_AURA {
            continue;
        }
        saw_aura = true;
        let a = spell.implicit_target_a.get(index).copied().unwrap_or(0);
        let b = spell.implicit_target_b.get(index).copied().unwrap_or(0);
        // TARGET_NONE in slot B is the common "unused" filler; anything else is a second
        // targeting scheme this narrow resolution must not silently collapse onto the caster.
        if a != TARGET_UNIT_CASTER || b != 0 {
            return false;
        }
    }
    saw_aura
}

/// Whether `spell` is a peaceful (out-of-combat-only) spell — `SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL`.
/// A pet autocasts these only while out of combat; combat-only spells are skipped out of combat.
/// upstream: `SpellMgr::IsNonCombatSpell`.
#[must_use]
pub fn is_non_combat(spell: &SpellTemplate) -> bool {
    const SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL: u32 = 0x1000_0000;
    spell.attributes & SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL != 0
}

/// Whether every one of `spell`'s effects targets only the caster (a self-buff/self-heal), so a pet
/// autocasting it in combat checks itself rather than its victim. An effect with no implicit target
/// (`0`) self-resolves; `TARGET_UNIT_CASTER` (1) is explicit self. Any other unit target disqualifies.
/// upstream: `SpellMgr::IsOnlySelfTargeting`.
#[must_use]
pub fn is_only_self_target(spell: &SpellTemplate) -> bool {
    let mut has_effect = false;
    for index in 0..spell.effect.len() {
        if spell.effect.get(index).copied().unwrap_or(0) == 0 {
            continue;
        }
        has_effect = true;
        let a = spell.implicit_target_a.get(index).copied().unwrap_or(0);
        let b = spell.implicit_target_b.get(index).copied().unwrap_or(0);
        if !(a == 0 || a == TARGET_UNIT_CASTER) || b != 0 {
            return false;
        }
    }
    has_effect
}

/// Whether this spell's attack-power coefficient draws from ranged attack power rather than melee:
/// a non-melee hunter spell (Hunter shots are `DAMAGE_CLASS_RANGED`). Everything else uses base
/// (melee) attack power. upstream: `IsSpellRequiresRangedAP`.
#[must_use]
pub fn requires_ranged_ap(spell: &SpellTemplate) -> bool {
    spell.family_name == SPELLFAMILY_HUNTER && spell.dmg_class != DAMAGE_CLASS_MELEE
}

/// `SPELL_PREVENTION_TYPE_SILENCE`: a silence aura blocks this cast.
/// upstream: SharedDefines.h.
pub const SPELL_PREVENTION_TYPE_SILENCE: u8 = 1;
/// `SPELL_PREVENTION_TYPE_PACIFY`: a pacify aura blocks this cast.
/// upstream: SharedDefines.h.
pub const SPELL_PREVENTION_TYPE_PACIFY: u8 = 2;

/// `IsReflectableSpell`: a harmful MAGIC-class spell that is not an ability, not flagged
/// `NO_REFLECTION`, not `NO_IMMUNITIES` and not passive. Triggered status plays no part — a
/// weapon-proc firebolt or an `EventAI` triggered cast reflects like any other — while Flamestrike,
/// Blizzard, Cone of Cold (`NO_REFLECTION`) and the succubus's Lash of Pain (`IS_ABILITY`) never do.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsReflectableSpell` (:1392-1397)
#[must_use]
pub fn is_reflectable(spell: &SpellTemplate) -> bool {
    /// `SPELL_ATTR_PASSIVE` (bit 6). upstream: SpellDefines.h:36.
    const PASSIVE: u32 = 0x0000_0040;
    /// `SPELL_ATTR_NO_IMMUNITIES` (bit 29). upstream: SpellDefines.h:59.
    const NO_IMMUNITIES: u32 = 0x2000_0000;
    /// `SPELL_ATTR_EX_NO_REFLECTION` (bit 7). upstream: SpellDefines.h:73.
    const NO_REFLECTION: u32 = 0x0000_0080;
    spell.dmg_class == DAMAGE_CLASS_MAGIC
        && spell.attributes & (SPELL_ATTR_IS_ABILITY | PASSIVE | NO_IMMUNITIES) == 0
        && spell.attributes_ex & NO_REFLECTION == 0
        && !is_positive_spell(spell)
}

/// `SPELL_INTERRUPT_FLAG_COMBAT`: the cast can be interrupted by combat (Kick, Counterspell).
/// upstream: classic/src/game/Spells/SpellDefines.h (:356)
pub const SPELL_INTERRUPT_FLAG_COMBAT: u32 = 0x08;

/// `Spell::IsInterruptible` over the template: `InterruptFlags & SPELL_INTERRUPT_FLAG_COMBAT` and
/// `PreventionType == SILENCE`. The `CanBeInterrupted` state half is the caller's — a cast bar or
/// a channel is exactly the state it admits. Hearthstone (prevention 0) and Aimed Shot (PACIFY)
/// fail it, so no interrupt effect can cancel them.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::IsInterruptible` (:7472-7475)
#[must_use]
pub fn is_interruptible(spell: &SpellTemplate) -> bool {
    spell.interrupt_flags & SPELL_INTERRUPT_FLAG_COMBAT != 0
        && spell.prevention_type == SPELL_PREVENTION_TYPE_SILENCE
}

/// `POWER_HEALTH` (`-2` as a signed value): the cost is paid from the caster's health,
/// not a power pool (Life Tap, Hemorrhage-style abilities). upstream: SharedDefines.h.
pub const POWER_HEALTH: u32 = 0xFFFF_FFFE;

/// The spell's `powerType` as the signed `Powers` id the pool accessors take
/// ([`Player::power_of`], [`Player::spend_power`]); `POWER_HEALTH` reads as `-2`, which names no
/// pool. upstream: classic/src/game/Spells/Spell.cpp `Powers(m_spellInfo->powerType)`.
#[must_use]
pub fn spell_power_id(spell: &SpellTemplate) -> i32 {
    spell.power_type.cast_signed()
}

/// `POWER_FOCUS` — the hunter-pet power pool (Bite/Claw/Growl cost focus). upstream: SharedDefines.h.
pub const POWER_FOCUS: u32 = 2;

/// `SPELL_ATTR_EX_USE_ALL_MANA`: the cast drains the entire active pool (or all health when
/// `power_type == POWER_HEALTH`). Only Lay on Hands in 1.12. upstream: SpellDefines.h.
pub const SPELL_ATTR_EX_USE_ALL_MANA: u32 = 0x0000_0002;

/// `SPELL_ATTR_PASSIVE`: applied permanently while known, never cast.
/// upstream: SharedDefines.h.
#[must_use]
pub fn is_passive(spell: &SpellTemplate) -> bool {
    spell.attributes & 0x40 != 0
}

/// `SPELL_ATTR_NOT_SHAPESHIFT` (bit 16): the spell is refused while shapeshifted.
/// upstream: SpellDefines.h:46.
const SPELL_ATTR_NOT_SHAPESHIFT: u32 = 0x0001_0000;
/// `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED` (bit 19): a form-restricted spell that is
/// nonetheless castable out of form. upstream: SpellDefines.h:121.
const SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED: u32 = 0x0008_0000;
/// `SPELL_EFFECT_LEARN_SPELL` (36) — the effect that makes a talent rank a spell-teacher, which is
/// what earns the stance-requirement bypass below. upstream: SharedDefines.h.
const EFFECT_LEARN_SPELL: i32 = 36;
/// `SpellShapeshiftForm.dbc` `flags1` bit 0. Set on the three warrior stances, shadowform, stealth
/// and moonkin — the forms that "act as normal form for spells". Its absence is what makes a form
/// a *shapeshift* for cast-gating purposes.
/// upstream: `GetErrorAtShapeshiftedCast` (`actAsShifted = !(shapeInfo->flags1 & 1)`).
const SHAPESHIFT_FLAG_ACT_AS_NORMAL_FORM: i32 = 0x0000_0001;

/// Why a cast is refused by the caster's shapeshift form. Maps 1:1 onto the two
/// `SpellCastResult`s [`error_at_shapeshifted_cast`] can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeshiftCastError {
    /// `SPELL_FAILED_NOT_SHAPESHIFT` — "You are in shapeshift form": the current form is named by
    /// `StancesNot`, or the form is a real shapeshift and the spell carries
    /// `SPELL_ATTR_NOT_SHAPESHIFT`.
    NotShapeshift,
    /// `SPELL_FAILED_ONLY_SHAPESHIFT` — "Must be in %s": the spell names forms in `Stances` and the
    /// caster is in none of them.
    OnlyShapeshift,
}

/// Whether the caster's shapeshift `form` forbids casting `spell`, and with which error.
///
/// This is the whole form/stance cast gate: it is what keeps Maul and Swipe to bear form, Shred and
/// Prowl to cat form, and Overpower, Revenge, Whirlwind and Shield Block each to their own warrior
/// stance. `form` is the `UNIT_FIELD_BYTES_1` byte-2 `ShapeshiftForm` value (`0` = no form); the
/// mask it is tested against sets bit `form - 1`.
///
/// Three subtleties are load-bearing and are ported verbatim:
///
/// * A talent rank that *teaches* a spell carries the taught spell's stance requirement purely so
///   the client can render it in the talent description. Casting the teacher must ignore it, so a
///   talent with any `SPELL_EFFECT_LEARN_SPELL` effect is admitted unconditionally.
/// * `StancesNot` is tested **before** `Stances`, so a form named by both is refused.
/// * A form whose `SpellShapeshiftForm.dbc` `flags1 & 1` is set (the warrior stances, shadowform,
///   stealth, moonkin) does *not* count as being shapeshifted — a warrior in battle stance is not
///   "in a form" for `SPELL_ATTR_NOT_SHAPESHIFT`, and a spell with no `Stances` at all stays
///   castable there. An **unknown** form (no DBC row) is upstream's error case: it logs and admits
///   the cast rather than guessing.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetErrorAtShapeshiftedCast` (:389-433)
#[must_use]
pub fn error_at_shapeshifted_cast(
    dbc: &Dbc,
    spell: &SpellTemplate,
    form: u8,
) -> Option<ShapeshiftCastError> {
    // talents that learn spells can have stance requirements that need ignore
    // (this requirement only for client-side stance show in talent description)
    if dbc.talent_rank_position(spell.id).is_some() && spell.effect.contains(&EFFECT_LEARN_SPELL) {
        return None;
    }
    // `convertEnumToFlag(form)`: bit `form - 1`. No 1.12 form exceeds 32, so the shift always fits;
    // a nonsense byte folds to an empty mask and falls through to the unknown-form arm below,
    // which is where upstream's error path lives.
    let stance_mask = if form == 0 {
        0
    } else {
        1_u32.checked_shl(u32::from(form) - 1).unwrap_or(0)
    };
    // can explicitly not be casted in this stance
    if stance_mask & spell.stances_not != 0 {
        return Some(ShapeshiftCastError::NotShapeshift);
    }
    // can explicitly be casted in this stance
    if stance_mask & spell.stances != 0 {
        return None;
    }
    let act_as_shifted = if form == 0 {
        false
    } else if let Some(flags) = dbc.shapeshift_form_flags(form) {
        flags & SHAPESHIFT_FLAG_ACT_AS_NORMAL_FORM == 0
    } else {
        tracing::error!(form, "GetErrorAtShapeshiftedCast: unknown shapeshift");
        return None;
    };
    if act_as_shifted {
        // not while shapeshifted
        if spell.attributes & SPELL_ATTR_NOT_SHAPESHIFT != 0 {
            return Some(ShapeshiftCastError::NotShapeshift);
        }
        // needs other shapeshift
        if spell.stances != 0 {
            return Some(ShapeshiftCastError::OnlyShapeshift);
        }
    } else if spell.attributes_ex2 & SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED == 0
        && spell.stances != 0
    {
        // needs shapeshift
        return Some(ShapeshiftCastError::OnlyShapeshift);
    }
    None
}

/// The shapeshift-form bit `form` occupies in a `Stances`/`StancesNot` mask: `1 << (form - 1)`.
/// `0` (no form) has no bit, and no 1.12 `ShapeshiftForm` value exceeds 32, so the shift always
/// fits. upstream: `SpellEntry::CanBeUsedInForm`'s `1 << (form - 1)`.
#[must_use]
fn stance_mask(form: u8) -> u32 {
    if form == 0 {
        0
    } else {
        1_u32.checked_shl(u32::from(form) - 1).unwrap_or(0)
    }
}

/// Whether the spell's `Stances`/`StancesNot` masks admit `form` — the positive test alone, so a
/// spell with **no** `Stances` at all answers `false` for every form. That asymmetry is upstream's
/// and is what keeps the form-apply sweep below from re-casting every unrelated passive.
///
/// upstream: classic/src/game/Server/DBCStructure.h `SpellEntry::CanBeUsedInForm` (:864-868)
#[must_use]
pub fn can_be_used_in_form(spell: &SpellTemplate, form: u8) -> bool {
    let mask = stance_mask(form);
    spell.stances & mask != 0 && spell.stances_not & mask == 0
}

/// Feline Swiftness Passive 2a, whose `Stances` field is missing the cat bit the rest of its rank
/// chain carries — upstream hardcodes the cat-form exemption rather than patching the DBC.
/// upstream: `IsNeedCastSpellAtFormApply`'s `spellInfo->Id == 24864 && form == FORM_CAT`.
const FELINE_SWIFTNESS_PASSIVE_2A: u32 = 24_864;
/// `FORM_CAT`. upstream: SpellDefines.h `ShapeshiftForm`.
pub const FORM_CAT: u8 = 0x01;
/// `FORM_BEAR`. upstream: SpellDefines.h `ShapeshiftForm`.
pub const FORM_BEAR: u8 = 0x05;
/// `FORM_DIREBEAR`. upstream: SpellDefines.h `ShapeshiftForm`.
pub const FORM_DIREBEAR: u8 = 0x08;

/// Whether entering `form` must (re-)cast this **known** spell — the filter the form-apply sweep
/// walks the whole spellbook with. Only a passive (or a `DO_NOT_DISPLAY` "passive-like" spell)
/// whose `Stances` names the form qualifies, and a spell flagged
/// `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED` is already active out of form so it is never
/// recast.
///
/// This is the other half of the stance-gated-passive rule: [`is_removed_on_shapeshift_lost`]
/// strips them on the way out, this puts them back on the way in. Without it Feline Swiftness,
/// Sharpened Claws and the feral attack-power item passives are permanently on in every form.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsNeedCastSpellAtFormApply` (:1376-1385)
#[must_use]
pub fn is_need_cast_spell_at_form_apply(spell: &SpellTemplate, form: u8) -> bool {
    if (!is_passive(spell) && spell.attributes & SPELL_ATTR_DO_NOT_DISPLAY == 0) || form == 0 {
        return false;
    }
    (can_be_used_in_form(spell, form)
        || (spell.id == FELINE_SWIFTNESS_PASSIVE_2A && form == FORM_CAT))
        && spell.attributes_ex2 & SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED == 0
}

/// `SPELL_AURA_MOD_DODGE_PERCENT` — the druid-family aura the shape-lost sweep strips even with an
/// empty `Stances`. upstream: SpellAuraDefines.h.
const AURA_MOD_DODGE_PERCENT: u32 = 49;
/// Vanish's two stealth-improvement auras. They carry `SPELL_ATTR_NOT_SHAPESHIFT`, which would
/// otherwise spare them, but upstream names them explicitly so they leave with the stealth.
/// upstream: `IsRemovedOnShapeshiftLost`'s `case 11327: case 11329:`.
const VANISH_STEALTH_AURAS: [u32; 2] = [11_327, 11_329];

/// Whether leaving a shapeshift form strips this spell's aura. `self_cast` is upstream's
/// `casterGuid == targetGuid`: only an aura a unit put on itself is subject to the sweep, so a
/// stance-gated buff handed out by someone else survives the caster's own unshift.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `IsRemovedOnShapeshiftLost` (:5125-5153)
#[must_use]
pub fn is_removed_on_shapeshift_lost(spell: &SpellTemplate, self_cast: bool) -> bool {
    if !self_cast {
        return false;
    }
    if spell.attributes & SPELL_ATTR_AURA_IS_DEBUFF != 0 {
        return false;
    }
    if spell.stances != 0 {
        if VANISH_STEALTH_AURAS.contains(&spell.id) {
            return true;
        }
        return spell.attributes_ex2 & SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED == 0
            && spell.attributes & SPELL_ATTR_NOT_SHAPESHIFT == 0;
    }
    spell.family_name == SPELLFAMILY_DRUID
        && spell.apply_aura.first().copied() == Some(AURA_MOD_DODGE_PERCENT)
}

/// `SPELL_ATTR_EX_CAST_WHEN_LEARNED` (bit 31): the spell is cast the moment it is learned no
/// matter what else it is. upstream: classic/src/game/Spells/SpellDefines.h (:97)
const SPELL_ATTR_EX_CAST_WHEN_LEARNED: u32 = 0x8000_0000;

/// Whether learning (or restoring at login) this spell should cast it right away. The
/// stance-gated half is the point: a passive that names `Stances` is **not** cast unless the
/// player is standing in one of them — otherwise Feline Swiftness's move-speed bonus and the
/// warrior's Defiance threat bonus run in every form all the time.
///
/// `has_aura_state` answers the spell's `CasterAuraState` requirement (`true` when the row asks
/// for none).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::IsNeedCastPassiveLikeSpellAtLearn`
/// (:3430-3449)
#[must_use]
pub fn is_need_cast_passive_like_spell_at_learn(
    spell: &SpellTemplate,
    form: u8,
    has_aura_state: bool,
) -> bool {
    if spell.attributes_ex & SPELL_ATTR_EX_CAST_WHEN_LEARNED != 0 {
        return true;
    }
    if is_need_cast_spell_at_form_apply(spell, form) {
        return true;
    }
    if !is_passive(spell) {
        return false;
    }
    // note: form passives activated with shapeshift spells be implemented by
    // `HandleShapeshiftBoosts` instead of spell_learn_spell
    let need_cast = spell.stances == 0
        || (form == 0 && spell.attributes_ex2 & SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED != 0);
    need_cast && has_aura_state
}

/// `SPELL_ATTR_ONLY_STEALTHED` (bit 17): the cast needs a stealth aura on the caster. Ambush,
/// Garrote, Cheap Shot, Sap, Pounce and Ravage carry it — 34 rows in 1.12.
/// upstream: SpellDefines.h:47 (`Spell::CheckCast` → `SPELL_FAILED_ONLY_STEALTHED`).
pub const SPELL_ATTR_ONLY_STEALTHED: u32 = 0x0002_0000;

// `SpellModOp` — which base value a 107/108 spellmod aura adjusts (`EffectMiscValue`).
// upstream: Spells/SpellDefines.h.
/// Direct damage and healing amounts.
pub const SPELLMOD_DAMAGE: u32 = 0;
/// Aura duration.
pub const SPELLMOD_DURATION: u32 = 1;
/// Generated threat.
pub const SPELLMOD_THREAT: u32 = 2;
/// The value of a `MOD_ATTACK_POWER(_PCT)` / `MOD_RANGED_ATTACK_POWER(_PCT)` aura (Elemental
/// Weapons on Rockbiter and Windfury, Improved Seal of the Crusader, Libram of Fervor).
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELLMOD_ATTACK_POWER`, applied in
/// classic/src/game/Spells/SpellAuras.cpp `Aura::CalculateAuraEffectValue` (:6087-6094)
pub const SPELLMOD_ATTACK_POWER: u32 = 3;
/// A cast's maximum range, in yards. Live in 1.12: 25 `spell_template` rows carry a 107/108 aura
/// with this `EffectMiscValue` — the four `*Reach` talent pairs (Arctic, Nature's, Shadow,
/// Destructive, Grim, Holy, Storm) as percentages and Hawk Eye / Flame Throwing / Improved
/// Lightning Bolt / Improved Smite as flat yards.
///
/// It lands on the DBC's max range BEFORE the combat reaches are folded in, so Arctic Reach's +20%
/// widens Frostbolt's 30 to 36 and then the reaches are added — not `(30 + reaches) * 1.2`.
/// The `TriggerCastFlags` a script may combine for a cast that is NOT `TRIGGERED_OLD_TRIGGERED`:
/// the cast stays untriggered — its cooldown, its checks, its cast bar — and each bit relaxes one
/// part of it. Taken by `ScriptCtx::cast_with_partial_trigger_flags`.
/// upstream: classic/src/game/Spells/SpellDefines.h `TriggerCastFlags` (:431-450)
pub mod partial_trigger_flag {
    /// `TRIGGERED_IGNORE_HIT_CALCULATION`: no miss, resist, evade or reflect roll.
    pub const IGNORE_HIT_CALCULATION: u32 = 0x0000_0002;
    /// `TRIGGERED_IGNORE_GCD`: a running global cooldown does not refuse it.
    pub const IGNORE_GCD: u32 = 0x0000_0200;
    /// `TRIGGERED_IGNORE_COSTS`: no power is checked or taken, and no reagent.
    pub const IGNORE_COSTS: u32 = 0x0000_0400;
    /// `TRIGGERED_IGNORE_COOLDOWNS`: a running spell or category cooldown does not refuse it.
    pub const IGNORE_COOLDOWNS: u32 = 0x0000_0800;
    /// `TRIGGERED_IGNORE_CURRENT_CASTED_SPELL`: it takes no cast slot, so it neither waits on nor
    /// displaces the cast the caster has running.
    pub const IGNORE_CURRENT_CASTED_SPELL: u32 = 0x0000_1000;
    /// `TRIGGERED_HIDE_CAST_IN_COMBAT_LOG`: its start and go ride `CAST_FLAG_HIDDEN_COMBATLOG`.
    pub const HIDE_CAST_IN_COMBAT_LOG: u32 = 0x0000_2000;
}

/// upstream: classic/src/game/Spells/SpellDefines.h:401 `SPELLMOD_RANGE`, applied in
/// `Spell::GetMinMaxRange` (:6208).
pub const SPELLMOD_RANGE: u32 = 5;
/// Area-effect radius — applied to EVERY radius, not only a radius-less fallback: upstream's
/// `ApplySpellMod` sits after the `EffectRadiusIndex ? GetSpellRadius : GetSpellMaxRange` choice.
/// upstream: classic/src/game/Spells/SpellDefines.h:402 `SPELLMOD_RADIUS`.
pub const SPELLMOD_RADIUS: u32 = 6;
/// The caster's crit chance with the spell, in percent (Cold Blood, Divine Favor, Elemental
/// Mastery, Holy Specialization, Improved Overpower) — applied to the caster's OWN chance, before
/// the victim's crit-taken terms are added.
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELLMOD_CRITICAL_CHANCE`, applied in
/// classic/src/game/Entities/Unit.cpp `Unit::GetCritChance(entry, schoolMask)` (:3525-3527)
pub const SPELLMOD_CRITICAL_CHANCE: u32 = 7;
/// Every rolled effect value.
pub const SPELLMOD_ALL_EFFECTS: u32 = 8;
/// Chance to resist cast-bar pushback.
pub const SPELLMOD_NOT_LOSE_CASTING_TIME: u32 = 9;
/// Cast time.
pub const SPELLMOD_CASTING_TIME: u32 = 10;
/// Spell cooldown / category cooldown.
pub const SPELLMOD_COOLDOWN: u32 = 11;
/// The value of a `MOD_INCREASE_SPEED` / `MOD_DECREASE_SPEED` aura (Permafrost, Improved Curse of
/// Exhaustion, Amplify Curse, the Ghost Wolf boots).
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELLMOD_SPEED` (:408), applied in
/// classic/src/game/Spells/SpellAuras.cpp `Aura::CalculateAuraEffectValue` (:6066-6073)
pub const SPELLMOD_SPEED: u32 = 12;
/// Power cost.
pub const SPELLMOD_COST: u32 = 14;
/// The crit-damage BONUS part of the crit multiplier — `multiplier - 1` — so Ice Shards' +100%
/// takes a frost crit from ×1.5 to ×2.0 and Impale's +20% a melee one from ×2.0 to ×2.2.
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELLMOD_CRIT_DAMAGE_BONUS`, applied in
/// classic/src/game/Entities/Unit.cpp `Unit::GetCritMultiplier` (:3579-3589)
pub const SPELLMOD_CRIT_DAMAGE_BONUS: u32 = 15;
/// Chance the spell is resisted/missed.
pub const SPELLMOD_RESIST_MISS_CHANCE: u32 = 16;
/// The number of chain targets an effect jumps to (The Earthfury 8-piece Healing Wave).
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELLMOD_JUMP_TARGETS`, applied in
/// classic/src/game/Spells/Spell.cpp `Spell::GetSpellRangeAndRadius` (:7550-7554) and
/// `Spell::InitializeDamageMultipliers` (:1660-1677)
pub const SPELLMOD_JUMP_TARGETS: u32 = 17;
/// A proc's firing chance, in percent — applied to the computed chance immediately before the roll,
/// after whichever rung of the chance ladder produced it. Live in 1.12: 40 `spell_template` rows
/// carry a 107/108 aura with this `EffectMiscValue` (Improved Poisons, Improved Nature's Grasp,
/// Improved Drain Soul, Improved Aspect of the Hawk, Bestial Fury, Frenzy, Improved Judgement of
/// Light), 10 of them percent rather than flat — so it is folded in float, not integer hundredths.
///
/// upstream has exactly two application sites, both carried: classic/src/game/Entities/Player.cpp
/// `Player::CastItemCombatSpell` (:7450) and classic/src/game/Spells/UnitAuraProcHandler.cpp
/// `Unit::IsTriggeredAtSpellProcEvent` (:604).
///
/// upstream: classic/src/game/Spells/SpellDefines.h:414 `SPELLMOD_CHANCE_OF_SUCCESS`
pub const SPELLMOD_CHANCE_OF_SUCCESS: u32 = 18;
/// A periodic aura's tick period (`periodictime`), in milliseconds — Improved Fire Totems' Fire
/// Nova delay. upstream: classic/src/game/Spells/SpellDefines.h `SPELLMOD_ACTIVATION_TIME`, applied
/// in classic/src/game/Spells/SpellAuras.cpp `Aura::Aura` (:280-286)
pub const SPELLMOD_ACTIVATION_TIME: u32 = 19;
/// The per-jump damage/heal multiplier of a chain effect (The Ten Storms 3-piece on Chain Heal).
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELLMOD_EFFECT_PAST_FIRST`, applied in
/// classic/src/game/Spells/Spell.cpp `Spell::InitializeDamageMultipliers` (:4566-4574)
pub const SPELLMOD_EFFECT_PAST_FIRST: u32 = 20;
/// Global cooldown duration.
pub const SPELLMOD_GLOBAL_COOLDOWN: u32 = 21;
/// Periodic (dot/hot) tick amounts.
pub const SPELLMOD_DOT: u32 = 22;
/// The value of an attack-speed / melee / ranged haste aura (Improved Enslave Demon's slow).
/// upstream: classic/src/game/Spells/SpellDefines.h `SPELLMOD_HASTE`, applied in
/// classic/src/game/Spells/SpellAuras.cpp `Aura::CalculateAuraEffectValue` (:6075-6085)
pub const SPELLMOD_HASTE: u32 = 23;
/// The spell-power coefficient applied before the +spell-power fold (talents like Empowered
/// Healing/Fireball scale how much spell power a spell benefits from). upstream: SpellDefines.h
/// `SPELLMOD_SPELL_BONUS_DAMAGE`, applied in `Unit::SpellBonusWithCoeffs`.
pub const SPELLMOD_SPELL_BONUS_DAMAGE: u32 = 24;
/// The gain / burn multiplier of a power drain or burn (`EffectMultipleValue`). upstream:
/// classic/src/game/Spells/SpellDefines.h `SPELLMOD_MULTIPLE_VALUE`, applied in
/// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPowerDrain` (:1785) and
/// `Spell::EffectPowerBurn` (:1822).
pub const SPELLMOD_MULTIPLE_VALUE: u32 = 27;
/// The chance, in percent over a base of 0, that a dispel of the aura this modifier's owner cast
/// FAILS — Vile Poisons' +8..40% on the rogue poisons. upstream: SpellDefines.h:424
/// `SPELLMOD_RESIST_DISPEL_CHANCE`, applied in `Spell::ProcessDispelList` (:2546-2556).
pub const SPELLMOD_RESIST_DISPEL_CHANCE: u32 = 28;

/// A proc-bearing aura's extra firing requirements. upstream: `spell_proc_event`
/// (`SpellProcEventEntry`).
#[derive(Debug, Clone, Copy, Default)]
pub struct SpellProcEvent {
    /// School mask the triggering hit must match (0 = any).
    pub school_mask: u32,
    /// Spell family the triggering spell must belong to (0 = any).
    pub spell_family_name: u32,
    /// Per-effect `SpellFamilyFlags` mask the triggering spell must fit (0 = that effect is not
    /// mask-restricted). `spell_proc_event.spellfamilymask0/1/2`.
    pub spell_family_mask: [u64; 3],
    /// `PROC_FLAG_*` override for the aura spell's own `procflags` (0 = keep).
    pub proc_flags: u32,
    /// `PROC_EX_*` outcome qualifiers (0 = plain hits and crits).
    pub proc_ex: u32,
    /// Procs per minute (0 = use the flat chance).
    pub ppm_rate: f32,
    /// Flat chance override in percent (0 = use the spell's `procchance`).
    pub custom_chance: f32,
    /// Hidden cooldown between procs, in milliseconds (`spell_proc_event.cooldown`).
    pub cooldown: u32,
}

/// The outcome half of `SpellMgr::IsSpellProcEventCanTriggeredBy`, exactly as upstream has it: a
/// row with no requirement (`procEx` NONE) admits a cast end, a plain hit and a crit; a row with
/// requirements admits `PROC_EX_TRIGGER_ON_NO_DAMAGE` regardless, otherwise any outcome it names.
///
/// It does NOT refuse the cast end for a requirement-less row: upstream leaves that to
/// `Aura::CanProcFrom` (see [`aura_can_proc_from`]), which runs only for an event that carries a
/// spell.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::IsSpellProcEventCanTriggeredBy`
/// (:917-934)
#[must_use]
pub const fn proc_event_can_trigger_outcome(event_ex: u32, proc_ex: u32) -> bool {
    if event_ex == 0 {
        return proc_ex & (PROC_EX_CAST_END | PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT) != 0;
    }
    event_ex & PROC_EX_TRIGGER_ON_NO_DAMAGE != 0 || event_ex & proc_ex != 0
}

/// Whether the effect an outcome lands is one the reference handles immediately at spell launch
/// (`SCHOOL_DAMAGE`, the four weapon damages, `HEAL`, `HEAL_MECHANICAL`, `CHARGE`).
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsEffectHandledImmediatelySpellLaunch` (:140)
#[must_use]
pub const fn is_effect_handled_immediately_spell_launch(effect: i32) -> bool {
    matches!(effect, 2 | 10 | 17 | 31 | 58 | 75 | 96 | 121)
}

/// Whether the aura effect at `effect_index` is a modifier that procs at a cast END (and spends its
/// charges there): a flat/percent spellmod on range, radius, pushback, cast time, cooldown, cost or
/// global cooldown, or a `MOD_DAMAGE_PERCENT_DONE` aura when the proccing spell carries an effect
/// handled at launch. Upstream's 107/108 arm has no `break`, so a spellmod on any OTHER op falls
/// into the damage-percent arm's test too, which this reproduces.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `IsCastEndProcModifierAura` (:808-842)
#[must_use]
pub fn is_cast_end_proc_modifier_aura(
    aura: &SpellTemplate,
    effect_index: usize,
    proc_spell: &SpellTemplate,
) -> bool {
    /// `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE`.
    const MOD_DAMAGE_PERCENT_DONE: u32 = 79;
    /// `SPELL_AURA_ADD_FLAT_MODIFIER` / `SPELL_AURA_ADD_PCT_MODIFIER`.
    const ADD_FLAT_MODIFIER: u32 = 107;
    const ADD_PCT_MODIFIER: u32 = 108;
    let kind = aura.apply_aura.get(effect_index).copied().unwrap_or(0);
    if kind == ADD_FLAT_MODIFIER || kind == ADD_PCT_MODIFIER {
        let op = aura
            .misc_value
            .get(effect_index)
            .copied()
            .and_then(|op| u32::try_from(op).ok());
        if op.is_some_and(|op| {
            matches!(
                op,
                SPELLMOD_RANGE
                    | SPELLMOD_RADIUS
                    | SPELLMOD_NOT_LOSE_CASTING_TIME
                    | SPELLMOD_CASTING_TIME
                    | SPELLMOD_COOLDOWN
                    | SPELLMOD_COST
                    | SPELLMOD_GLOBAL_COOLDOWN
            )
        }) {
            return true;
        }
    } else if kind != MOD_DAMAGE_PERCENT_DONE {
        return false;
    }
    proc_spell
        .effect
        .iter()
        .any(|&effect| is_effect_handled_immediately_spell_launch(effect))
}

/// `Aura::CanProcFrom`: whether one aura effect may proc off a SPELL event (upstream only asks it
/// when the event carries a spell).
///
/// * A charged cast-end modifier ([`is_cast_end_proc_modifier_aura`]) whose row names no outcome
///   procs at the cast end alone; any other aura whose row names no outcome never procs from one.
/// * With no class mask to test (`use_class_mask` false, or the aura effect's own affect mask is 0)
///   an outcome-less row procs only off a hit or crit that actually DEALT damage or healing — the
///   gate that keeps Arcane Concentration silent on Polymorph and Arcane Intellect — or off a cast
///   end; a row naming a hit outcome refuses a damage-free hit unless it also names an absorb that
///   the event carries. A `PROC_EX_TRIGGER_ON_NO_DAMAGE` row admits everything.
/// * With a class mask, the triggering spell must fit it.
///
/// The port's proc events carry no absorbed amount, so upstream's `absorbing` input is always
/// false here.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::CanProcFrom` (:717-760)
#[must_use]
#[expect(
    clippy::fn_params_excessive_bools,
    clippy::too_many_arguments,
    reason = "a one-for-one port of upstream's CanProcFrom inputs"
)]
pub const fn aura_can_proc_from(
    aura_class_mask: u64,
    cast_end_modifier: bool,
    charged: bool,
    trigger_family_flags: u64,
    event_proc_ex: u32,
    proc_ex: u32,
    damaging: bool,
    use_class_mask: bool,
) -> bool {
    if cast_end_modifier {
        if charged && proc_ex != PROC_EX_CAST_END && event_proc_ex == 0 {
            return false;
        }
    } else if event_proc_ex == 0 && proc_ex == PROC_EX_CAST_END {
        return false;
    }
    if !use_class_mask || aura_class_mask == 0 {
        if event_proc_ex & PROC_EX_TRIGGER_ON_NO_DAMAGE == 0 {
            if event_proc_ex == 0 {
                if proc_ex & PROC_EX_CAST_END != 0 {
                    return true;
                }
                return proc_ex & (PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT) != 0 && damaging;
            }
            if event_proc_ex & (PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT) & proc_ex != 0
                && !damaging
            {
                return event_proc_ex & PROC_EX_ABSORB & proc_ex != 0;
            }
        }
        return true;
    }
    aura_class_mask & trigger_family_flags != 0
}

/// The per-swing chance, in percent, that a `ppm`-procs-per-minute effect fires on a weapon of
/// `weapon_speed_ms`. A non-positive rate never procs. The 600 divisor is the reference's:
/// `speed_in_seconds * ppm / 60` expressed as a percentage.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetPPMProcChance`
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "weapon speeds are a few thousand milliseconds, exact in f32"
)]
pub fn ppm_proc_chance(weapon_speed_ms: u32, ppm: f32) -> f32 {
    if ppm <= 0.0 {
        return 0.0;
    }
    weapon_speed_ms as f32 * ppm / 600.0
}

/// The reference's "normalized proc chance for weapon attack speed (odd formula...)": the fallback
/// per-swing chance, in percent, for an on-hit effect that names neither a proc-per-minute rate nor
/// a flat chance. The main hand scales by 1.8 per second and the off hand by 1.6.
///
/// The off-hand arm is reachable because the attack loop forces the main-hand timer up to
/// `ATTACK_DISPLAY_DELAY` before resolving an off-hand swing, so `isAttackReady(BASE_ATTACK)` is
/// false by the time the off-hand swing asks — the port passes the swinging hand directly instead
/// of re-deriving it from attack timers.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetWeaponProcChance`
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "attack times are a few thousand milliseconds, exact in f32"
)]
pub fn weapon_proc_chance(attack_time_ms: u32, offhand: bool) -> f32 {
    let per_second = if offhand { 1.6 } else { 1.8 };
    attack_time_ms as f32 * per_second / 1000.0
}

/// The per-swing chance, in percent, that a weapon enchantment's combat spell procs, resolved in
/// the reference's order: the `spell_proc_item_enchant` PPM first, then the enchantment's own
/// `effect_points_min` as a flat percentage, then the speed-scaled [`weapon_proc_chance`] default.
///
/// The order is what makes the common imbues right. All seven 1.12 combat imbues carry
/// `effect_points_min = 0` in `SpellItemEnchantment.dbc`, so without the PPM they all land on the
/// default: Fiery Weapon on a 3.0s weapon procs at `3000 * 6 / 600 = 30%`, not `3000 * 1.8 / 1000 =
/// 5.4%`, and Frostbrand at 45%, not 5.4%.
///
/// **The two rungs read different speeds, and the reference is deliberate about it.** The PPM rung
/// takes `base_delay_ms` — `proto->Delay`, the item prototype's unmodified delay — so haste raises
/// an imbue's procs per minute rather than its chance per swing, which is the whole point of a
/// procs-per-*minute* rate. The default rung takes `attack_time_ms` — `GetAttackTime(hand)`, which
/// haste and slow auras have already scaled — so a hasted swing's fallback chance drops with the
/// swing timer and its rate per minute stays put. Feeding either speed to both rungs silently
/// changes every imbue's proc rate under haste.
///
/// A negative `ppm` still takes the PPM arm and yields zero, matching the reference's truthiness
/// test on `ppmRate` followed by `GetPPMProcChance`'s own non-positive guard.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CastItemCombatSpell` (:7444-7448 —
/// the `ITEM_ENCHANTMENT_TYPE_COMBAT_SPELL` chance ladder)
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "an enchantment's flat proc percentage is a small integer"
)]
pub fn enchant_proc_chance(
    base_delay_ms: u32,
    attack_time_ms: u32,
    ppm: f32,
    amount: i32,
    offhand: bool,
) -> f32 {
    if ppm != 0.0 {
        return ppm_proc_chance(base_delay_ms, ppm);
    }
    if amount != 0 {
        return amount as f32;
    }
    weapon_proc_chance(attack_time_ms, offhand)
}

/// A spell's threat adjustment. upstream: `spell_threat` (`SpellThreatEntry`).
#[derive(Debug, Clone, Copy)]
pub struct ThreatMod {
    /// Flat threat added per application.
    pub flat: i32,
    /// Multiplier on the damage-derived threat.
    pub multiplier: f32,
    /// Attack-power coefficient for the once-per-cast flat threat
    /// (`threat += ap_bonus * GetTotalAttackPowerValue`).
    pub ap_bonus: f32,
    /// The effect slots (bit `i` = effect `i`) whose landing on a target does NOT draw the
    /// once-per-cast threat (`spell_threat.InverseEffectMask`). upstream:
    /// `SpellThreatEntry::inverseEffectMask`.
    pub inverse_effect_mask: u32,
}

impl ThreatMod {
    /// Whether a target struck by the effects in `effect_mask` draws this row's once-per-cast
    /// threat: at least one of them is outside the inverse mask. upstream:
    /// `SpellThreatEntry::CanCauseThreatOnMask` (`((~inverseEffectMask) & mask) != 0`).
    #[must_use]
    pub fn can_cause_threat_on_mask(&self, effect_mask: u8) -> bool {
        (!self.inverse_effect_mask) & u32::from(effect_mask) != 0
    }

    /// The once-per-cast threat this row contributes for a caster with melee attack power `ap`:
    /// `flat + ap_bonus * ap`, before the harmful/helpful per-target split.
    /// upstream: `Spell::HandleThreatSpells` (`threat = entry.threat + ap_bonus * AttackPower`).
    #[must_use]
    pub fn cast_threat(&self, ap: f32) -> f32 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "spell_threat flat fits f32 exactly"
        )]
        let flat = self.flat as f32;
        flat + self.ap_bonus * ap
    }
}

/// Every castable spell, keyed by id. Loaded once at world start and shared read-only.
#[derive(Debug)]
pub struct SpellStore {
    spells: HashMap<u32, SpellTemplate>,
    threat_mods: HashMap<u32, ThreatMod>,
    chain: HashMap<u32, ChainNode>,
    /// The `spell_chain` table rows, staged by [`Self::load`] until [`Self::link_chains`] merges
    /// them behind the DBC passes.
    table_chain: Vec<(u32, ChainNode)>,
    proc_events: HashMap<u32, SpellProcEvent>,
    /// Procs-per-minute for the combat spell of a weapon enchant, keyed by that proc spell. A
    /// separate table from `proc_events`: `spell_proc_event` carries no row for any of the seven
    /// 1.12 weapon imbues, so a PPM read from there leaves Fiery Weapon and Frostbrand on the
    /// speed-scaled default chance instead of their real 6 and 9 procs per minute.
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::mSpellProcItemEnchantMap`
    item_enchant_ppm: HashMap<u32, f32>,
    affects: HashMap<(u32, u8), u64>,
    target_positions: HashMap<u32, SpellTargetPosition>,
    /// Dependent spells learned with a parent spell. upstream: `spell_learn_spell`.
    learn_spells: HashMap<u32, Vec<LearnSpell>>,
    /// Scripted target constraints, by spell. upstream: `spell_script_target` — resolves the
    /// `TARGET_*_SCRIPT_*` implicit targets (Heigan's eruption activating its quadrant's floor-trap
    /// GOs; Gothik's anchor relay routing through specific spawns).
    script_targets: HashMap<u32, Vec<ScriptTarget>>,
    /// Spells a player may only cast at a target in their front arc (`spell_facing.facingcasterflag`
    /// carries `SPELL_FACING_FLAG_INFRONT`). upstream: `SpellMgr::GetSpellFacingFlag`.
    infront_spells: std::collections::HashSet<u32>,
    /// Exclusive-group membership per spell (Seals, Blessings, Food, Flasks, …). upstream:
    /// `SpellStacker::m_spellGroupSpellData` (`spell_group` + `spell_group_spell`).
    spell_groups: HashMap<u32, SpellGroupData>,
    /// The bot factory's `SpellEntry` projection per spell, widened once at load. The in-memory
    /// replacement for the per-call `spell_template` read the bot decide loop otherwise fires for
    /// every spellbook entry. upstream: `SpellEntry` (the subset `PlayerbotFactory` reads).
    bot_spell_info: HashMap<u32, crate::bot_host::SpellInfo>,
    /// The hidden passive abilities every pet of a `CreatureFamily.dbc` family knows, keyed by
    /// family id. Derived at load from the DBC skill lines plus each spell's attributes; see
    /// [`SpellStore::index_pet_family_spells`]. upstream: `sPetFamilySpellsStore`.
    pet_family_spells: HashMap<u32, Vec<u32>>,
    /// The pet aura a talent/dummy carrier grants, keyed by the carrier spell. upstream:
    /// `SpellMgr::mSpellPetAuraMap` (`spell_pet_auras`).
    pet_auras: HashMap<u32, PetAura>,
    /// The `spell_area` rows a spell carries, keyed by that spell. A spell with rows here is
    /// allowed ONLY where one of them fits. upstream: `SpellMgr::mSpellAreaMap`.
    spell_areas: HashMap<u32, Vec<SpellArea>>,
    /// The same rows keyed by their `areaId`, for the zone/area-change walk. Rows with `areaId == 0`
    /// are deliberately absent — upstream indexes only `if (spellArea.areaId)`.
    /// upstream: `SpellMgr::mSpellAreaForAreaMap`.
    spell_areas_by_area: HashMap<u32, Vec<SpellArea>>,
    /// The half-angle, in DEGREES, of a cone spell's arc — keyed by the FIRST rank of the chain,
    /// which is the only key the reference ever looks up. Signed: a negative row means the cone
    /// opens behind the caster (a tail sweep) rather than in front of it.
    /// upstream: `sSpellCones` (`spell_cone`), read by `Spell::GetCone`.
    cone_degrees: HashMap<u32, i32>,
    /// `CreatureClassLvlStats::BaseDamage` per `(level, unit class)` — the scale a creature's
    /// `SPELL_ATTR_SCALES_WITH_CREATURE_LEVEL` spell takes from its caster's level over the spell's
    /// own (see [`Self::creature_level_spell_scale`]). upstream: `ObjectMgr::GetCreatureClassLvlStats`.
    creature_spell_power: HashMap<(u32, u8), f32>,
}

/// Applies `spell_threat`'s rank rules to the loaded rows: a row on a non-first rank (a custom
/// rank) without flat threat is dropped as unexpected data, and every higher rank with no row of
/// its own takes its first rank's row — Faerie Fire 778/9749/9907 and Faerie Fire (Feral)
/// 17390-17392 carry only rank 1's 108 threat in the table.
/// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellThreats` →
/// `SpellRankHelper::RecordRank` (`DoSpellThreat::IsValidCustomRank`) / `FillHigherRanks`
/// (`DoSpellThreat::operator()` adds only absent ranks).
fn fill_threat_ranks(threat_mods: &mut HashMap<u32, ThreatMod>, chain: &HashMap<u32, ChainNode>) {
    threat_mods.retain(|spell, row| {
        chain
            .get(spell)
            .is_none_or(|node| node.first == *spell || node.first == 0 || row.flat != 0)
    });
    let inherited: Vec<(u32, ThreatMod)> = chain
        .iter()
        .filter(|&(spell, node)| node.first != 0 && node.first != *spell)
        .filter(|&(spell, _)| !threat_mods.contains_key(spell))
        .filter_map(|(&spell, node)| threat_mods.get(&node.first).map(|row| (spell, *row)))
        .collect();
    threat_mods.extend(inherited);
}

/// Whether a `spell_affect` row for `spell`'s effect `slot` survives the loader's checks: the slot
/// is a valid index, it applies a dummy, flat/pct spellmod, target-trigger or class-script aura,
/// and the mask is not just a copy of the slot's own `EffectItemType` (that row is redundant, and
/// the lookup falls back to `EffectItemType` anyway).
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellAffects` (:2919-2956)
fn spell_affect_row_accepted(spell: &SpellTemplate, slot: u8, mask: u64) -> bool {
    /// `SPELL_AURA_OVERRIDE_CLASS_SCRIPTS`. upstream: SpellAuraDefines.h.
    const AURA_OVERRIDE_CLASS_SCRIPTS: u32 = 112;
    let slot = usize::from(slot);
    let (Some(&effect), Some(&aura), Some(&item_type)) = (
        spell.effect.get(slot),
        spell.apply_aura.get(slot),
        spell.item_type.get(slot),
    ) else {
        return false;
    };
    if effect != EFFECT_APPLY_AURA
        || !matches!(
            aura,
            crate::auras::AURA_DUMMY
                | crate::auras::AURA_ADD_FLAT_MODIFIER
                | crate::auras::AURA_ADD_PCT_MODIFIER
                | crate::auras::AURA_ADD_TARGET_TRIGGER
                | AURA_OVERRIDE_CLASS_SCRIPTS
        )
    {
        return false;
    }
    item_type == 0 || u64::from(item_type) != mask
}

/// The effect slot a `spell_pet_auras` carrier hangs its pet aura off: the first slot that is
/// either `SPELL_EFFECT_APPLY_AURA` with `SPELL_AURA_DUMMY`, or a bare `SPELL_EFFECT_DUMMY`.
/// `None` when the carrier has neither — upstream logs and drops such a row.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellPetAuras` (the
/// `for (i = 0; i < MAX_EFFECT_INDEX; ++i)` scan, :1971-1984)
fn pet_aura_carrier_slot(spell: &SpellTemplate) -> Option<usize> {
    /// `SPELL_EFFECT_DUMMY`. upstream: SharedDefines.h.
    const EFFECT_DUMMY: i32 = 3;
    /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
    const EFFECT_APPLY_AURA: i32 = 6;
    /// `SPELL_AURA_DUMMY`. upstream: SpellAuraDefines.h.
    const AURA_DUMMY: u32 = 4;
    (0..MAX_EFFECT_INDEX).find(|&i| {
        let effect = spell.effect.get(i).copied().unwrap_or(0);
        (effect == EFFECT_APPLY_AURA && spell.apply_aura.get(i).copied() == Some(AURA_DUMMY))
            || effect == EFFECT_DUMMY
    })
}

/// The aura a carrier spell makes its owner's pet cast on itself, per pet entry.
///
/// One row per `(spell, pet)`: `pet = 0` is the catch-all applied to any pet the owner has (Spirit
/// Bond, Soul Link), while a family-keyed carrier (Master Demonologist) names one aura per minion
/// entry. `GetAura` prefers the exact entry and falls back to the catch-all.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `class PetAura` (:1812-1866)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PetAura {
    /// `pet entry -> aura spell`; key `0` is the any-pet fallback.
    auras: HashMap<u32, u32>,
    /// Whether the carrier's aura is dropped when the owner swaps pets — set when the carrier's
    /// dummy effect targets `TARGET_UNIT_CASTER_PET`. upstream: `removeOnChangePet`.
    remove_on_change_pet: bool,
    /// The carrier's `CalculateSimpleValue` on its dummy effect. Held because the reference holds
    /// it; classic's `Pet::CastPetAura` casts the aura without reading it.
    /// upstream: `PetAura::GetDamage`.
    damage: i32,
}

impl PetAura {
    /// The aura `pet_entry` should cast: its own entry's row, else the `pet = 0` catch-all, else
    /// `0` (nothing to cast). upstream: `PetAura::GetAura`.
    #[must_use]
    pub fn aura_for(&self, pet_entry: u32) -> u32 {
        self.auras
            .get(&pet_entry)
            .or_else(|| self.auras.get(&0))
            .copied()
            .unwrap_or(0)
    }

    /// Whether this carrier's aura comes off when the owner changes pets.
    /// upstream: `PetAura::IsRemovedOnChangePet`.
    #[must_use]
    pub const fn is_removed_on_change_pet(&self) -> bool {
        self.remove_on_change_pet
    }

    /// The carrier's dummy-effect value. upstream: `PetAura::GetDamage`.
    #[must_use]
    pub const fn damage(&self) -> i32 {
        self.damage
    }
}

/// How an exclusive spell group limits coexistence on one target. upstream: `SpellGroupRule`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpellGroupRule {
    /// Only one group member may be active at a time, regardless of caster (Food, Seal, Flask).
    Unique,
    /// One group member per caster (Blessing, Aura, Judgement — two paladins may each have one).
    UniquePerCaster,
}

impl SpellGroupRule {
    /// Maps a `spell_group.rule` value; `None` for an unknown rule (skipped, as the reference does).
    fn from_raw(rule: u32) -> Option<Self> {
        match rule {
            1 => Some(Self::Unique),
            2 => Some(Self::UniquePerCaster),
            _ => None,
        }
    }
}

/// `GENDER_NONE` — the `spell_area.gender` value meaning "either". upstream:
/// classic/src/game/Server/SharedDefines.h `Gender`
pub const GENDER_NONE: u8 = 2;

/// One `spell_area` row: where a spell is allowed to exist, and — when `autocast` is set — where it
/// is applied automatically.
///
/// Five rows are live in the 1.12 content and ALL FIVE survive the load-time validation, which is
/// worth stating because it is the opposite of what the id 31906 suggests: `vanilla.spell_template`
/// really does carry 31906 (`Effect1 = 6`, aura 133) here, its required aura 30238 really does carry
/// a `SPELL_AURA_DUMMY` in slot 1, and `vanilla.conditions` really does hold entry 1399 (a
/// `CONDITION_AURA` on spell 30238, effect index 1). The four 31906 rows are the Scourge Invasion zones — Eastern
/// Plaguelands (139), Scholomance (2057), Stratholme (2017) and Naxxramas (3456) — with
/// `autocast = 1`, so they are live content, not leakage. The fifth is a bare area restriction:
/// spell 6298 confined to Darkshore (148).
///
/// upstream: classic/src/game/Spells/SpellMgr.h `SpellArea` (:1860-1876)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpellArea {
    /// The restricted spell.
    pub spell_id: u32,
    /// The zone or subzone it is allowed in (`0` = anywhere).
    pub area_id: u32,
    /// A quest that must be in the log or rewarded (`0` = no quest gate).
    pub quest_start: u32,
    /// Whether merely HAVING `quest_start` in the log satisfies it, as opposed to having turned it
    /// in.
    pub quest_start_can_active: bool,
    /// A quest that must NOT yet be rewarded (`0` = no gate).
    pub quest_end: u32,
    /// A `conditions` row that replaces the gender/race/quest block wholesale (`0` = use the block).
    pub condition_id: u32,
    /// An aura that must be present (positive) or absent (negative); `0` = no aura gate.
    pub aura_spell: i32,
    /// Races admitted (`0` = all).
    pub race_mask: u32,
    /// Gender admitted ([`GENDER_NONE`] = either).
    pub gender: u8,
    /// Whether entering the area casts the spell on its own.
    pub autocast: bool,
}

/// `RACEMASK_ALL_PLAYABLE` — the eight 1.12 playable races. upstream:
/// classic/src/game/Server/SharedDefines.h
const RACEMASK_ALL_PLAYABLE: u32 = 0x0000_04FF;

/// One `spell_area` row as the live schema hands it over: `integer` throughout except
/// `quest_start_active`, `gender` and `autocast`, which are `smallint`. Named because the decode
/// width is the whole point of the guard test that pins it.
type SpellAreaRow = (i32, i32, i32, i16, i32, i32, i32, i32, i16, i16);

/// Why a `spell_area` row is dropped at load, or `None` when it survives.
///
/// This is the half of upstream's `LoadSpellAreas` validation that needs nothing but the spell
/// table and the rows read so far. The three checks that need OTHER stores — the `AreaTable.dbc`
/// entry, the `conditions` row and the quest templates — run later, in
/// [`SpellStore::validate_spell_areas`], because the port loads the spell store before any of them.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellAreas` (:2118-2254)
fn spell_area_load_error(
    area: &SpellArea,
    spells: &HashMap<u32, SpellTemplate>,
    loaded: &HashMap<u32, Vec<SpellArea>>,
) -> Option<&'static str> {
    /// `SPELL_AURA_DUMMY`. upstream: SpellAuraDefines.h.
    const AURA_DUMMY: u32 = 4;
    /// `SPELL_AURA_GHOST`. upstream: SpellAuraDefines.h.
    const AURA_GHOST: u32 = 95;
    if !spells.contains_key(&area.spell_id) {
        return Some("spell does not exist");
    }
    // Duplicate by requirements: same area, same start quest, same aura, OVERLAPPING race mask,
    // same gender. Note the race test is an intersection, not equality — upstream's `continue`
    // skips only when the masks are disjoint.
    let duplicate = loaded
        .get(&area.spell_id)
        .into_iter()
        .flatten()
        .any(|other| {
            other.area_id == area.area_id
                && other.quest_start == area.quest_start
                && other.aura_spell == area.aura_spell
                && (other.race_mask & area.race_mask) != 0
                && other.gender == area.gender
        });
    if duplicate {
        return Some("already listed with similar requirements");
    }
    if area.condition_id == 0 {
        if area.quest_end != 0 && area.quest_end == area.quest_start && !area.quest_start_can_active
        {
            return Some("quest requirement for start and end at the same time");
        }
        if area.race_mask != 0 && (area.race_mask & RACEMASK_ALL_PLAYABLE) == 0 {
            return Some("wrong race mask requirement");
        }
        if area.gender > GENDER_NONE {
            return Some("wrong gender requirement");
        }
    }
    if area.aura_spell != 0 {
        let Some(aura) = spells.get(&area.aura_spell.unsigned_abs()) else {
            return Some("wrong aura spell requirement");
        };
        if !aura
            .apply_aura
            .iter()
            .any(|&kind| kind == AURA_DUMMY || kind == AURA_GHOST)
        {
            return Some("aura spell requirement without dummy/ghost aura in spell effects");
        }
        if area.aura_spell.unsigned_abs() == area.spell_id {
            return Some("aura spell requirement for itself");
        }
        // "not allow autocast chains by auraSpell field": neither this spell nor the aura it
        // requires may itself be an autocast-from-aura row.
        if area.autocast && area.aura_spell > 0 {
            let chains = loaded.values().flatten().any(|other| {
                other.autocast
                    && other.aura_spell > 0
                    && (other.aura_spell.unsigned_abs() == area.spell_id
                        || other.spell_id == area.aura_spell.unsigned_abs())
            });
            if chains {
                return Some("aura spell requirement that itself autocasts from an aura");
            }
        }
    }
    None
}

/// Rebuilds the by-area index from the by-spell one. Rows with `areaId == 0` are left out, exactly
/// as upstream's `if (spellArea.areaId)` guard does — which is why
/// `GetSpellAreaForAreaMapBounds(0)` answers empty there and here.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellAreas` (:2274-2276)
fn index_spell_areas_by_area(
    spell_areas: &HashMap<u32, Vec<SpellArea>>,
) -> HashMap<u32, Vec<SpellArea>> {
    let mut by_area: HashMap<u32, Vec<SpellArea>> = HashMap::new();
    for area in spell_areas.values().flatten() {
        if area.area_id != 0 {
            by_area.entry(area.area_id).or_default().push(*area);
        }
    }
    by_area
}

/// A spell's exclusive-group membership. upstream: `SpellGroupSpellData`.
#[derive(Debug, Clone, Copy)]
pub struct SpellGroupData {
    /// The groups the spell belongs to, as `1 << (group_id - 1)` bits; two spells conflict when
    /// their masks intersect. upstream: `SpellGroupSpellData::mask`.
    pub mask: u64,
    /// The governing rule — the lowest-id group's, as the reference's first-write-wins loop does.
    /// upstream: `SpellGroupSpellData::rule`.
    pub rule: SpellGroupRule,
}

/// One `spell_script_target` row: which creature/gameobject a `TARGET_*_SCRIPT_*` target resolves
/// to. upstream: `SpellTargetEntry`.
#[derive(Debug, Clone, Copy)]
pub struct ScriptTarget {
    /// The target type: `0` = gameobject by entry, `1` = living creature by entry, `2` = creature
    /// corpse by entry, `3` = creature by spawn guid, `4` = gameobject by spawn guid, `5` = string
    /// id. upstream: classic/src/game/Spells/SpellMgr.h `SpellTargetType` (:1770-1778).
    pub kind: u8,
    /// The creature/gameobject entry (for `kind` 0/1/2), spawn guid (for `kind` 3/4) or string id
    /// (for `kind` 5) to seek.
    pub target_entry: u32,
    /// The effect indices this row must NOT be used for, as a bitmask (`1 << effIdx`). A spell whose
    /// slots each need a *different* subset of its script targets says so here: Heigan's four Plague
    /// Wave spells carry masks 6 / 5 / 3, partitioning their floor fissures one row-set per effect
    /// index. `0` (the overwhelming majority — 756 of the 913 live rows) means every effect may use
    /// the row. upstream: `SpellTargetEntry::inverseEffectMask`.
    pub inverse_effect_mask: u32,
}

impl ScriptTarget {
    /// Whether effect index `effect` is forbidden from using this row.
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellTargetEntry::CanNotHitWithSpellEffect`
    #[must_use]
    pub fn can_not_hit_with_spell_effect(&self, effect: usize) -> bool {
        u32::try_from(effect)
            .ok()
            .and_then(|index| 1_u32.checked_shl(index))
            .is_some_and(|bit| self.inverse_effect_mask & bit != 0)
    }
}

/// A DB-table teleport destination for a spell. upstream: `spell_target_position`
/// (`SpellTargetPosition`), resolved for `TARGET_LOCATION_DATABASE`.
#[derive(Debug, Clone, Copy)]
pub struct SpellTargetPosition {
    /// Destination map (may differ from the caster's — a cross-map teleport).
    pub map: u32,
    /// World-space destination.
    pub x: f32,
    /// World-space destination.
    pub y: f32,
    /// World-space destination.
    pub z: f32,
    /// Facing on arrival.
    pub orientation: f32,
}

/// The recursion fuse on the DBC forward-link pass, mirroring the reference's `deep = 30`.
/// upstream: classic/src/game/Spells/SpellMgr.cpp `LoadSpellChains_AbilityHelper`
const ABILITY_CHAIN_MAX_DEPTH: u32 = 30;

/// A spell's place in its rank chain, 1:1 with the `spell_chain` row.
/// upstream: classic/src/game/Spells/SpellMgr.h `SpellChainNode`
#[derive(Debug, Clone, Copy)]
pub struct ChainNode {
    /// The previous rank (`0` = first rank).
    pub prev: u32,
    /// The chain's first (lowest) rank. Stored rather than derived: 18 live rows name a `first`
    /// their `prev` walk cannot reach, because the intermediate rank carries no chain row of its
    /// own (Weaponsmith 9787 → `first` 2018 through the row-less 9785).
    pub first: u32,
    /// An additional required spell outside the chain (`0` = none).
    pub req: u32,
    /// The 1-based rank within the chain (`0` only for a spell with no node at all).
    pub rank: u8,
}

/// What the `spell_chain` table's talent check needs of a talent-rank spell: its 1-based rank, its
/// talent's rank spells and the talent's `DependsOnSpell`.
/// upstream: classic/src/game/Spells/SpellMgr.h `TalentSpellPos` + `TalentEntry`
#[derive(Debug, Clone, Copy)]
pub struct TalentChainRank {
    /// The spell's 1-based rank within its talent (`TalentSpellPos::rank + 1`).
    pub rank: u8,
    /// The talent's `RankID` spells.
    pub ranks: [u32; 5],
    /// The talent's `DependsOnSpell` — the only `req` a talent's chain row may carry.
    pub depends_on_spell: u32,
}

/// A spell automatically learned alongside its parent. upstream: `spell_learn_spell`
/// (`SpellLearnSpellNode`). The DB rows are never `autoLearned` (that flag is only set for the
/// implicit `SPELL_EFFECT_LEARN_SPELL` entries the reference adds at load), so every row here is
/// applied; `active` decides whether the learned spell is shown in the book or kept disabled.
#[derive(Debug, Clone, Copy)]
pub struct LearnSpell {
    /// The dependent spell learned with the parent.
    pub spell: u32,
    /// Whether the dependent is active (shown) or learned disabled.
    pub active: bool,
}

/// The raw `spell_template` columns the bot factory reads, before widening into a
/// [`crate::bot_host::SpellInfo`]. Kept as a named staging row so the load path fills it straight
/// from the query row and the widening stays unit-testable without a database. upstream: `SpellEntry`
/// (the subset `PlayerbotFactory` consults).
struct BotSpellRow {
    attributes: i64,
    attributes_ex: i64,
    attributes_ex2: i64,
    /// The two shapeshift masks. Already widened: they ride the runtime side-column query rather
    /// than the macro-checked SELECT (see [`SpellStore::load`]), which clamps at the fetch.
    stances: u32,
    stances_not: u32,
    spell_level: i64,
    base_level: i64,
    max_level: i64,
    spell_family_name: i64,
    effect: [i64; 3],
    effect_item_type: [i64; 3],
    effect_misc_value: [i32; 3],
    effect_apply_aura_name: [i64; 3],
    totem: [i64; 2],
    reagent: [i32; 8],
    reagent_count: [i64; 8],
    equipped_item_class: i32,
    equipped_item_subclass_mask: i32,
    equipped_item_inventory_type_mask: i32,
}

impl BotSpellRow {
    /// Widens the raw columns into the bot factory's [`crate::bot_host::SpellInfo`]. The masks and
    /// reagent-item columns pass through as raw `i32` (they carry the `-1` "any" sentinel), the rest
    /// widen with saturating `try_from`; `is_passive` is `SPELL_ATTR_PASSIVE` (`0x40`) in
    /// `attributes`. upstream: `SpellEntry` — the fields the bot factory reads off a learned spell.
    fn into_spell_info(self, id: u32) -> crate::bot_host::SpellInfo {
        const SPELL_ATTR_PASSIVE: i64 = 0x40;
        crate::bot_host::SpellInfo {
            id,
            is_valid: true,
            is_passive: (self.attributes & SPELL_ATTR_PASSIVE) != 0,
            attributes: clamp_u32(self.attributes),
            attributes_ex: clamp_u32(self.attributes_ex),
            attributes_ex2: clamp_u32(self.attributes_ex2),
            stances: self.stances,
            stances_not: self.stances_not,
            spell_level: clamp_u32(self.spell_level),
            base_level: clamp_u32(self.base_level),
            max_level: clamp_u32(self.max_level),
            spell_family_name: clamp_u32(self.spell_family_name),
            effect: [
                clamp_u32(self.effect[0]),
                clamp_u32(self.effect[1]),
                clamp_u32(self.effect[2]),
            ],
            effect_item_type: [
                clamp_u32(self.effect_item_type[0]),
                clamp_u32(self.effect_item_type[1]),
                clamp_u32(self.effect_item_type[2]),
            ],
            effect_misc_value: self.effect_misc_value,
            effect_apply_aura_name: [
                clamp_u32(self.effect_apply_aura_name[0]),
                clamp_u32(self.effect_apply_aura_name[1]),
                clamp_u32(self.effect_apply_aura_name[2]),
            ],
            totem: [clamp_u32(self.totem[0]), clamp_u32(self.totem[1])],
            reagent: self.reagent,
            reagent_count: [
                clamp_u32(self.reagent_count[0]),
                clamp_u32(self.reagent_count[1]),
                clamp_u32(self.reagent_count[2]),
                clamp_u32(self.reagent_count[3]),
                clamp_u32(self.reagent_count[4]),
                clamp_u32(self.reagent_count[5]),
                clamp_u32(self.reagent_count[6]),
                clamp_u32(self.reagent_count[7]),
            ],
            equipped_item_class: self.equipped_item_class,
            equipped_item_subclass_mask: self.equipped_item_subclass_mask,
            equipped_item_inventory_type_mask: self.equipped_item_inventory_type_mask,
        }
    }
}

/// The `spell_template` columns read beside the macro-checked SELECT: the server-side attribute
/// word, the two shapeshift-form masks, the spellmod priority, the creature-type mask and
/// `MaxTargetLevel`. All are `bigint` in the live schema.
const SIDE_COLUMNS_SQL: &str = "SELECT id, attributesserverside, stances, stancesnot, spellpriority, \
     targetcreaturetype, maxtargetlevel \
     FROM vanilla.spell_template";

/// The `spell_template` rows that carry a per-second aura upkeep, read beside the macro-checked
/// SELECT. upstream: `SpellEntry::manaPerSecond` / `manaPerSecondPerLevel`.
const PER_SECOND_COSTS_SQL: &str = "SELECT id, manapersecond, manapersecondperlevel \
     FROM vanilla.spell_template \
     WHERE manapersecond <> 0 OR manapersecondperlevel <> 0";

impl SpellStore {
    /// Loads the full `spell_template` table.
    ///
    /// # Errors
    /// Returns the database error if the read fails.
    // One row-to-template mapping plus the threat table; length is column count, not complexity.
    #[expect(clippy::too_many_lines)]
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        // The server-side attribute word and the two shapeshift-form masks ride a separate runtime
        // query rather than joining the macro-checked SELECT below: adding a column there would
        // need a regenerated `.sqlx` cache, and the offline cache is checked in. All three columns
        // are `bigint` in the live schema, which is why they decode as `i64` and clamp; the guard
        // test `the_spell_template_side_columns_decodes_against_the_live_schema` pins that.
        let side_columns: HashMap<u32, (u32, u32, u32, i32, u32, u32)> =
            sqlx::query_as::<_, (i64, i64, i64, i64, i64, i64, i64)>(SIDE_COLUMNS_SQL)
                .fetch_all(pool)
                .await?
                .into_iter()
                .map(
                    |(id, attrs, stances, stances_not, priority, creature_type, max_level)| {
                        (
                            clamp_u32(id),
                            (
                                clamp_u32(attrs),
                                clamp_u32(stances),
                                clamp_u32(stances_not),
                                i32::try_from(priority).unwrap_or(0),
                                clamp_u32(creature_type),
                                clamp_u32(max_level),
                            ),
                        )
                    },
                )
                .collect();
        // The per-second aura upkeep rides a runtime query for the same reason: 14 live rows carry
        // it (every Health Funnel rank among them). Both columns are `bigint`; the guard test
        // `the_spell_template_per_second_costs_decode_against_the_live_schema` pins that.
        let per_second_costs: HashMap<u32, (u32, u32)> =
            sqlx::query_as::<_, (i64, i64, i64)>(PER_SECOND_COSTS_SQL)
                .fetch_all(pool)
                .await?
                .into_iter()
                .map(|(id, per_second, per_level)| {
                    (clamp_u32(id), (clamp_u32(per_second), clamp_u32(per_level)))
                })
                .collect();
        let rows = sqlx::query!(
            r#"SELECT id, school, attributes, castingtimeindex, powertype, manacost,
                      manacostpercentage, rangeindex, equippeditemclass,
                      equippediteminventorytypemask, equippeditemsubclassmask,
                      totem1, totem2,
                      effect1, effect2, effect3,
                      effectdiesides1, effectdiesides2, effectdiesides3,
                      effectbasedice1, effectbasedice2, effectbasedice3,
                      effectbasepoints1, effectbasepoints2, effectbasepoints3,
                      effectpointspercombopoint1, effectpointspercombopoint2,
                      effectpointspercombopoint3,
                      effectapplyauraname1, effectapplyauraname2, effectapplyauraname3,
                      effectmiscvalue1, effectmiscvalue2, effectmiscvalue3,
                      effectmechanic1, effectmechanic2, effectmechanic3,
                      effectamplitude1, effectamplitude2, effectamplitude3,
                      dmgclass, startrecoverytime, startrecoverycategory, recoverytime, durationindex,
                      stackamount,
                      category, categoryrecoverytime, aurainterruptflags, requiresspellfocus,
                      effectimplicittargetb1, effectimplicittargetb2, effectimplicittargetb3,
                      spelllevel, baselevel, maxlevel,
                      effecttriggerspell1, effecttriggerspell2, effecttriggerspell3,
                      effectimplicittargeta1, effectimplicittargeta2, effectimplicittargeta3,
                      effectchaintarget1, effectchaintarget2, effectchaintarget3,
                      attributesex, attributesex2, attributesex3, attributesex4,
                      effectrealpointsperlevel1, effectrealpointsperlevel2,
                      effectrealpointsperlevel3,
                      effectitemtype1, effectitemtype2, effectitemtype3,
                      procflags, procchance, proccharges,
                      reagent1, reagent2, reagent3, reagent4,
                      reagent5, reagent6, reagent7, reagent8,
                      reagentcount1, reagentcount2, reagentcount3, reagentcount4,
                      reagentcount5, reagentcount6, reagentcount7, reagentcount8,
                      interruptflags, channelinterruptflags,
                      casteraurastate, dispel, mechanic,
                      effectradiusindex1, effectradiusindex2, effectradiusindex3,
                      maxaffectedtargets,
                      spellfamilyname, spellfamilyflags, spelliconid, preventiontype,
                      speed, spellvisual,
                      effectbonuscoefficient1, effectbonuscoefficient2, effectbonuscoefficient3,
                      effectbonuscoefficientfromap1, effectbonuscoefficientfromap2,
                      effectbonuscoefficientfromap3,
                      effectmultiplevalue1, effectmultiplevalue2, effectmultiplevalue3,
                      dmgmultiplier1, dmgmultiplier2, dmgmultiplier3,
                      targets
               FROM vanilla.spell_template"#
        )
        .fetch_all(pool)
        .await?;

        let mut spells: HashMap<u32, SpellTemplate> = HashMap::with_capacity(rows.len());
        // The bot factory's per-spell `SpellEntry` view, widened once here so the decide loop reads
        // it from memory instead of firing a `spell_template` query per spellbook entry.
        let mut bot_spell_info: HashMap<u32, crate::bot_host::SpellInfo> =
            HashMap::with_capacity(rows.len());
        for row in rows {
            let id = clamp_u32(row.id);
            let (
                attributes_serverside,
                stances,
                stances_not,
                spell_priority,
                target_creature_type,
                max_target_level,
            ) = side_columns.get(&id).copied().unwrap_or_default();
            let (mana_per_second, mana_per_second_per_level) =
                per_second_costs.get(&id).copied().unwrap_or_default();
            let bot_row = BotSpellRow {
                attributes: row.attributes,
                attributes_ex: row.attributesex,
                attributes_ex2: row.attributesex2,
                stances,
                stances_not,
                spell_level: row.spelllevel,
                base_level: row.baselevel,
                max_level: row.maxlevel,
                spell_family_name: row.spellfamilyname,
                effect: [row.effect1, row.effect2, row.effect3],
                effect_item_type: [
                    row.effectitemtype1,
                    row.effectitemtype2,
                    row.effectitemtype3,
                ],
                effect_misc_value: [
                    row.effectmiscvalue1,
                    row.effectmiscvalue2,
                    row.effectmiscvalue3,
                ],
                effect_apply_aura_name: [
                    row.effectapplyauraname1,
                    row.effectapplyauraname2,
                    row.effectapplyauraname3,
                ],
                totem: [row.totem1, row.totem2],
                reagent: [
                    row.reagent1,
                    row.reagent2,
                    row.reagent3,
                    row.reagent4,
                    row.reagent5,
                    row.reagent6,
                    row.reagent7,
                    row.reagent8,
                ],
                reagent_count: [
                    row.reagentcount1,
                    row.reagentcount2,
                    row.reagentcount3,
                    row.reagentcount4,
                    row.reagentcount5,
                    row.reagentcount6,
                    row.reagentcount7,
                    row.reagentcount8,
                ],
                equipped_item_class: row.equippeditemclass,
                equipped_item_subclass_mask: row.equippeditemsubclassmask,
                equipped_item_inventory_type_mask: row.equippediteminventorytypemask,
            };
            bot_spell_info.insert(id, bot_row.into_spell_info(id));
            let template = SpellTemplate {
                id: clamp_u32(row.id),
                school: clamp_u8(row.school),
                attributes: clamp_u32(row.attributes),
                casting_time_index: clamp_u32(row.castingtimeindex),
                power_type: clamp_u32(row.powertype),
                mana_cost: clamp_u32(row.manacost),
                mana_cost_percent: clamp_u32(row.manacostpercentage),
                mana_per_second,
                mana_per_second_per_level,
                range_index: clamp_u32(row.rangeindex),
                equipped_item_class: row.equippeditemclass,
                equipped_item_inventory_type_mask: clamp_u32(i64::from(
                    row.equippediteminventorytypemask,
                )),
                equipped_item_subclass_mask: clamp_u32(i64::from(row.equippeditemsubclassmask)),
                effect: [
                    clamp_i32(row.effect1),
                    clamp_i32(row.effect2),
                    clamp_i32(row.effect3),
                ],
                die_sides: [
                    row.effectdiesides1,
                    row.effectdiesides2,
                    row.effectdiesides3,
                ],
                base_dice: [
                    clamp_i32(row.effectbasedice1),
                    clamp_i32(row.effectbasedice2),
                    clamp_i32(row.effectbasedice3),
                ],
                base_points: [
                    row.effectbasepoints1,
                    row.effectbasepoints2,
                    row.effectbasepoints3,
                ],
                points_per_combo: [
                    row.effectpointspercombopoint1,
                    row.effectpointspercombopoint2,
                    row.effectpointspercombopoint3,
                ],
                apply_aura: [
                    clamp_u32(row.effectapplyauraname1),
                    clamp_u32(row.effectapplyauraname2),
                    clamp_u32(row.effectapplyauraname3),
                ],
                misc_value: [
                    row.effectmiscvalue1,
                    row.effectmiscvalue2,
                    row.effectmiscvalue3,
                ],
                effect_mechanic: [
                    clamp_u32(row.effectmechanic1),
                    clamp_u32(row.effectmechanic2),
                    clamp_u32(row.effectmechanic3),
                ],
                amplitude: [
                    clamp_u32(row.effectamplitude1),
                    clamp_u32(row.effectamplitude2),
                    clamp_u32(row.effectamplitude3),
                ],
                dmg_class: clamp_u8(row.dmgclass),
                start_recovery_time: clamp_u32(row.startrecoverytime),
                start_recovery_category: clamp_u32(row.startrecoverycategory),
                recovery_time: clamp_u32(row.recoverytime),
                duration_index: clamp_u32(row.durationindex),
                stack_amount: clamp_u32(row.stackamount),
                spell_priority,
                category: clamp_u32(row.category),
                category_recovery_ms: clamp_u32(row.categoryrecoverytime),
                aura_interrupt_flags: clamp_u32(row.aurainterruptflags),
                requires_spell_focus: clamp_u32(row.requiresspellfocus),
                implicit_target_b: [
                    clamp_u32(row.effectimplicittargetb1),
                    clamp_u32(row.effectimplicittargetb2),
                    clamp_u32(row.effectimplicittargetb3),
                ],
                spell_level: clamp_u32(row.spelllevel),
                base_level: clamp_u32(row.baselevel),
                max_level: clamp_u32(row.maxlevel),
                effect_trigger_spell: [
                    clamp_u32(row.effecttriggerspell1),
                    clamp_u32(row.effecttriggerspell2),
                    clamp_u32(row.effecttriggerspell3),
                ],
                implicit_target_a: [
                    clamp_u32(row.effectimplicittargeta1),
                    clamp_u32(row.effectimplicittargeta2),
                    clamp_u32(row.effectimplicittargeta3),
                ],
                effect_chain_target: [
                    clamp_u32(row.effectchaintarget1),
                    clamp_u32(row.effectchaintarget2),
                    clamp_u32(row.effectchaintarget3),
                ],
                attributes_ex: clamp_u32(row.attributesex),
                attributes_ex2: clamp_u32(row.attributesex2),
                attributes_ex3: clamp_u32(row.attributesex3),
                attributes_ex4: clamp_u32(row.attributesex4),
                target_creature_type,
                max_target_level,
                attributes_serverside,
                stances,
                stances_not,
                real_points_per_level: [
                    row.effectrealpointsperlevel1,
                    row.effectrealpointsperlevel2,
                    row.effectrealpointsperlevel3,
                ],
                item_type: [
                    clamp_u32(row.effectitemtype1),
                    clamp_u32(row.effectitemtype2),
                    clamp_u32(row.effectitemtype3),
                ],
                proc_flags: clamp_u32(row.procflags),
                proc_chance: clamp_u32(row.procchance),
                proc_charges: clamp_u32(row.proccharges),
                reagents: [
                    (
                        clamp_u32(i64::from(row.reagent1)),
                        clamp_u32(row.reagentcount1),
                    ),
                    (
                        clamp_u32(i64::from(row.reagent2)),
                        clamp_u32(row.reagentcount2),
                    ),
                    (
                        clamp_u32(i64::from(row.reagent3)),
                        clamp_u32(row.reagentcount3),
                    ),
                    (
                        clamp_u32(i64::from(row.reagent4)),
                        clamp_u32(row.reagentcount4),
                    ),
                    (
                        clamp_u32(i64::from(row.reagent5)),
                        clamp_u32(row.reagentcount5),
                    ),
                    (
                        clamp_u32(i64::from(row.reagent6)),
                        clamp_u32(row.reagentcount6),
                    ),
                    (
                        clamp_u32(i64::from(row.reagent7)),
                        clamp_u32(row.reagentcount7),
                    ),
                    (
                        clamp_u32(i64::from(row.reagent8)),
                        clamp_u32(row.reagentcount8),
                    ),
                ],
                totems: [clamp_u32(row.totem1), clamp_u32(row.totem2)],
                interrupt_flags: clamp_u32(row.interruptflags),
                channel_interrupt_flags: clamp_u32(row.channelinterruptflags),
                caster_aura_state: clamp_u8(row.casteraurastate),
                dispel: clamp_u32(row.dispel),
                mechanic: clamp_u32(row.mechanic),
                radius_index: [
                    clamp_u32(row.effectradiusindex1),
                    clamp_u32(row.effectradiusindex2),
                    clamp_u32(row.effectradiusindex3),
                ],
                max_affected_targets: clamp_u32(row.maxaffectedtargets),
                family_name: clamp_u32(row.spellfamilyname),
                family_flags: u64::from_ne_bytes(row.spellfamilyflags.to_ne_bytes()),
                icon_id: clamp_u32(row.spelliconid),
                prevention_type: clamp_u8(row.preventiontype),
                speed: row.speed,
                spell_visual: clamp_u32(row.spellvisual),
                // The spell-power and attack-power coefficients are imported verbatim from the
                // `spell_template` columns (classic source-of-truth); no runtime derivation.
                // upstream: `SpellEntry::effectBonusCoefficient` / `effectBonusCoefficientFromAP`.
                bonus_coefficient: [
                    row.effectbonuscoefficient1,
                    row.effectbonuscoefficient2,
                    row.effectbonuscoefficient3,
                ],
                bonus_coefficient_from_ap: [
                    row.effectbonuscoefficientfromap1,
                    row.effectbonuscoefficientfromap2,
                    row.effectbonuscoefficientfromap3,
                ],
                effect_multiple_value: [
                    row.effectmultiplevalue1,
                    row.effectmultiplevalue2,
                    row.effectmultiplevalue3,
                ],
                dmg_multiplier: [row.dmgmultiplier1, row.dmgmultiplier2, row.dmgmultiplier3],
                targets: clamp_u32(row.targets),
                triggered_negative: [false; 3],
            };
            spells.insert(template.id, template);
        }
        resolve_triggered_positivity(&mut spells);
        let threat_rows =
            sqlx::query!("SELECT entry, threat, multiplier, ap_bonus FROM vanilla.spell_threat")
                .fetch_all(pool)
                .await?;
        // `InverseEffectMask` rides a runtime query, keyed by entry, so the checked macro above (and
        // its frozen offline cache) stays as it is; the `bigint` column decodes as `i64`.
        let inverse_masks: HashMap<u32, u32> = sqlx::query_as::<_, (i32, Option<i64>)>(
            "SELECT entry, inverseeffectmask FROM vanilla.spell_threat",
        )
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|(entry, mask)| (entry.unsigned_abs(), clamp_u32(mask.unwrap_or(0))))
        .collect();
        let threat_mods: HashMap<u32, ThreatMod> = threat_rows
            .into_iter()
            .map(|row| {
                let entry = row.entry.unsigned_abs();
                (
                    entry,
                    ThreatMod {
                        flat: i32::from(row.threat),
                        multiplier: row.multiplier,
                        ap_bonus: row.ap_bonus,
                        inverse_effect_mask: inverse_masks.get(&entry).copied().unwrap_or(0),
                    },
                )
            })
            .collect();
        // The whole row, `first_spell`/`rank` included — upstream's loader keeps all four columns
        // and validates them against each other. upstream: `SpellMgr::LoadSpellChains`.
        let chain_rows = sqlx::query!(
            r#"SELECT spell_id, prev_spell, first_spell, "rank", req_spell FROM vanilla.spell_chain"#
        )
        .fetch_all(pool)
        .await?;
        // Staged, not chained: upstream reads the table LAST, after the talent and ability passes,
        // and a row that disagrees with what the DBC already linked is rejected. The DBC passes
        // need the DBC, so [`Self::link_chains`] runs all three once it is loaded.
        let table_chain: Vec<(u32, ChainNode)> = chain_rows
            .into_iter()
            .map(|row| {
                (
                    row.spell_id.unsigned_abs(),
                    ChainNode {
                        prev: row.prev_spell.unsigned_abs(),
                        first: row.first_spell.unsigned_abs(),
                        req: row.req_spell.unsigned_abs(),
                        rank: u8::try_from(row.rank).unwrap_or(0),
                    },
                )
            })
            .collect();
        // Weapon-enchant proc rates. A row that does not name the first rank of its chain is
        // dropped once the chains are linked ([`Self::link_chains`]). Runtime `query_as` rather than the checked macro so
        // the frozen offline cache needs no regeneration; the `integer`/`real` decode is guarded by
        // `the_item_enchant_ppm_query_decodes_against_the_live_schema`.
        // upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellProcItemEnchant`
        let item_enchant_rows = sqlx::query_as::<_, (i32, f32)>(
            "SELECT entry, ppmrate FROM vanilla.spell_proc_item_enchant",
        )
        .fetch_all(pool)
        .await?;
        let item_enchant_ppm: HashMap<u32, f32> = item_enchant_rows
            .into_iter()
            .map(|(entry, ppm_rate)| (entry.unsigned_abs(), ppm_rate))
            .collect();
        // Exclusive spell groups. A spell's `rule` is its lowest-id group's (the reference's loop
        // writes the rule once, iterating groups in id order); its `mask` ORs every group's bit.
        // upstream: `SpellStacker::LoadSpellGroups`.
        let group_rules: HashMap<u32, u32> =
            sqlx::query!("SELECT id, rule FROM vanilla.spell_group")
                .fetch_all(pool)
                .await?
                .into_iter()
                .map(|row| (clamp_u32(i64::from(row.id)), clamp_u32(i64::from(row.rule))))
                .collect();
        let mut spell_to_groups: HashMap<u32, Vec<u32>> = HashMap::new();
        for row in sqlx::query!("SELECT id, spellid FROM vanilla.spell_group_spell")
            .fetch_all(pool)
            .await?
        {
            let group_id = clamp_u32(i64::from(row.id));
            if group_rules.contains_key(&group_id) {
                spell_to_groups
                    .entry(clamp_u32(row.spellid))
                    .or_default()
                    .push(group_id);
            }
        }
        let spell_groups: HashMap<u32, SpellGroupData> = spell_to_groups
            .into_iter()
            .filter_map(|(spell, mut groups)| {
                groups.sort_unstable();
                let mask = groups
                    .iter()
                    .fold(0u64, |mask, &id| mask | (1u64 << id.saturating_sub(1)));
                let rule = groups
                    .first()
                    .and_then(|id| group_rules.get(id))
                    .and_then(|&raw| SpellGroupRule::from_raw(raw))?;
                Some((spell, SpellGroupData { mask, rule }))
            })
            .collect();
        let proc_rows = sqlx::query!(
            "SELECT entry, schoolmask, spellfamilyname, spellfamilymask0, spellfamilymask1, \
                    spellfamilymask2, procflags, procex, ppmrate, customchance, cooldown \
             FROM vanilla.spell_proc_event"
        )
        .fetch_all(pool)
        .await?;
        let proc_events = proc_rows
            .into_iter()
            .map(|row| {
                (
                    clamp_u32(i64::from(row.entry)),
                    SpellProcEvent {
                        school_mask: clamp_u32(i64::from(row.schoolmask)),
                        spell_family_name: clamp_u32(i64::from(row.spellfamilyname)),
                        // `ClassFamilyMask` is a raw 64-bit bitfield; the column is a signed
                        // BIGINT, so reinterpret the bits rather than clamping (a mask with bit
                        // 63 set reads negative). Same treatment as `spell_affect` above.
                        spell_family_mask: [
                            row.spellfamilymask0,
                            row.spellfamilymask1,
                            row.spellfamilymask2,
                        ]
                        .map(|mask| u64::from_ne_bytes(mask.to_ne_bytes())),
                        proc_flags: clamp_u32(row.procflags),
                        proc_ex: clamp_u32(row.procex),
                        ppm_rate: row.ppmrate,
                        custom_chance: row.customchance,
                        cooldown: clamp_u32(row.cooldown),
                    },
                )
            })
            .collect();
        let affect_rows =
            sqlx::query!("SELECT entry, effectid, spellfamilymask FROM vanilla.spell_affect")
                .fetch_all(pool)
                .await?;
        // Rows are validated as upstream validates them; the first-rank rule and the propagation
        // to higher ranks are applied on lookup (`affect_mask`), because the talent rank chains are
        // folded in only after this load. upstream: `SpellMgr::LoadSpellAffects`.
        let affects = affect_rows
            .into_iter()
            .filter_map(|row| {
                let entry = clamp_u32(i64::from(row.entry));
                let slot = clamp_u8(i64::from(row.effectid));
                let mask = u64::from_ne_bytes(row.spellfamilymask.to_ne_bytes());
                let Some(spell) = spells.get(&entry) else {
                    tracing::error!(
                        spell = entry,
                        "spell listed in `spell_affect` does not exist"
                    );
                    return None;
                };
                if !spell_affect_row_accepted(spell, slot, mask) {
                    tracing::error!(
                        spell = entry,
                        slot,
                        "row listed in `spell_affect` is redundant or not on a spellmod aura"
                    );
                    return None;
                }
                Some(((entry, slot), mask))
            })
            .collect();
        let target_rows = sqlx::query!(
            "SELECT id, target_map, target_position_x, target_position_y, \
                    target_position_z, target_orientation \
             FROM vanilla.spell_target_position"
        )
        .fetch_all(pool)
        .await?;
        let target_positions = target_rows
            .into_iter()
            .map(|row| {
                (
                    clamp_u32(i64::from(row.id)),
                    SpellTargetPosition {
                        map: clamp_u32(i64::from(row.target_map)),
                        x: row.target_position_x,
                        y: row.target_position_y,
                        z: row.target_position_z,
                        orientation: row.target_orientation,
                    },
                )
            })
            .collect();
        let learn_rows =
            sqlx::query!("SELECT entry, spellid, active FROM vanilla.spell_learn_spell")
                .fetch_all(pool)
                .await?;
        let mut learn_spells: HashMap<u32, Vec<LearnSpell>> = HashMap::new();
        for row in learn_rows {
            learn_spells
                .entry(clamp_u32(i64::from(row.entry)))
                .or_default()
                .push(LearnSpell {
                    spell: clamp_u32(i64::from(row.spellid)),
                    active: row.active != 0,
                });
        }
        // Runtime query (not the cached `query!` set) so adding `inverseeffectmask` needs no
        // regenerated offline cache — the same escape hatch `instance_db` uses.
        let script_target_rows = sqlx::query_as::<_, (i32, i16, i32, i32)>(
            "SELECT entry, type, targetentry, inverseeffectmask FROM vanilla.spell_script_target",
        )
        .fetch_all(pool)
        .await?;
        let mut script_targets: HashMap<u32, Vec<ScriptTarget>> = HashMap::new();
        for (entry, kind, target_entry, inverse_effect_mask) in script_target_rows {
            script_targets
                .entry(clamp_u32(i64::from(entry)))
                .or_default()
                .push(ScriptTarget {
                    kind: u8::try_from(kind).unwrap_or(0),
                    target_entry: clamp_u32(i64::from(target_entry)),
                    inverse_effect_mask: clamp_u32(i64::from(inverse_effect_mask)),
                });
        }
        // Spells that may only be cast facing the target (`SPELL_FACING_FLAG_INFRONT` = 0x1).
        // upstream: `SpellMgr::LoadSpellFacing` / `GetSpellFacingFlag`.
        let infront_spells =
            sqlx::query!("SELECT entry FROM vanilla.spell_facing WHERE facingcasterflag & 1 <> 0")
                .fetch_all(pool)
                .await?
                .into_iter()
                .map(|row| clamp_u32(row.entry))
                .collect();
        // The pet auras a talent grants its owner's minion. Runtime `query_as` (not the checked
        // macro) so the offline cache needs no regeneration; `every_pet_aura_row_decodes_against_
        // _the_live_schema` runs the real statement against the live table.
        // upstream: `SpellMgr::LoadSpellPetAuras`.
        let pet_aura_rows = sqlx::query_as::<_, (i32, i32, i32)>(
            "SELECT spell, pet, aura FROM vanilla.spell_pet_auras",
        )
        .fetch_all(pool)
        .await?;
        let mut pet_auras: HashMap<u32, PetAura> = HashMap::new();
        for (spell, pet, aura) in pet_aura_rows {
            let (spell, pet, aura) = (
                clamp_u32(i64::from(spell)),
                clamp_u32(i64::from(pet)),
                clamp_u32(i64::from(aura)),
            );
            // A second row for a carrier only widens its per-entry table; the flags were settled
            // by the first. upstream: the `itr != mSpellPetAuraMap.end()` branch's bare `AddAura`.
            if let Some(existing) = pet_auras.get_mut(&spell) {
                existing.auras.insert(pet, aura);
                continue;
            }
            let Some(carrier) = spells.get(&spell) else {
                tracing::error!(spell, "spell listed in `spell_pet_auras` does not exist");
                continue;
            };
            let Some(slot) = pet_aura_carrier_slot(carrier) else {
                tracing::error!(
                    spell,
                    "spell listed in `spell_pet_auras` has no dummy aura or dummy effect"
                );
                continue;
            };
            if !spells.contains_key(&aura) {
                tracing::error!(aura, "aura listed in `spell_pet_auras` does not exist");
                continue;
            }
            pet_auras.insert(
                spell,
                PetAura {
                    auras: HashMap::from([(pet, aura)]),
                    remove_on_change_pet: carrier.implicit_target_a.get(slot).copied()
                        == Some(TARGET_UNIT_CASTER_PET),
                    damage: simple_effect_value(carrier, slot),
                },
            );
        }
        // The per-spell cone arc. Runtime `query_as` (not the checked macro) so the committed
        // `.sqlx` cache needs no regeneration; `the_spell_cone_query_decodes_against_the_live_schema`
        // runs this exact statement against the live table. `id` is `bigint` and `conedegrees`
        // `integer` in the live schema, hence the `(i64, i32)` decode.
        // upstream: classic/src/game/Server/SQLStorages.cpp `sSpellCones` (:56)
        let cone_degrees: HashMap<u32, i32> =
            sqlx::query_as::<_, (i64, i32)>("SELECT id, conedegrees FROM vanilla.spell_cone")
                .fetch_all(pool)
                .await?
                .into_iter()
                .map(|(id, degrees)| (clamp_u32(id), degrees))
                .collect();
        // The creature class/level base damage the creature-level spell scaling divides.
        // upstream: `ObjectMgr::GetCreatureClassLvlStats` (`creature_template_classlevelstats`).
        let creature_spell_power: HashMap<(u32, u8), f32> =
            crate::entities::load_class_level_stats(pool)
                .await?
                .into_iter()
                .filter_map(|((level, class), stats)| {
                    Some((
                        (u32::try_from(level).ok()?, u8::try_from(class).ok()?),
                        stats.base_damage(),
                    ))
                })
                .collect();
        // `spell_area`. Runtime `query_as` (not the checked macro) so the committed `.sqlx` cache
        // needs no regeneration; `the_spell_area_query_decodes_against_the_live_schema` runs this
        // exact statement against the live table. The live column types are `integer` throughout
        // except the two `smallint` flags, which is why the decode tuple is shaped the way it is.
        // upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellAreas` (:2078)
        let area_rows = sqlx::query_as::<_, SpellAreaRow>(
            "SELECT spell, area, quest_start, quest_start_active, quest_end, condition_id, \
                    aura_spell, racemask, gender, autocast \
             FROM vanilla.spell_area",
        )
        .fetch_all(pool)
        .await?;
        let mut spell_areas: HashMap<u32, Vec<SpellArea>> = HashMap::new();
        for row in area_rows {
            let (
                spell,
                area,
                quest_start,
                quest_start_active,
                quest_end,
                condition_id,
                aura_spell,
                race_mask,
                gender,
                autocast,
            ) = row;
            let area = SpellArea {
                spell_id: clamp_u32(i64::from(spell)),
                area_id: clamp_u32(i64::from(area)),
                quest_start: clamp_u32(i64::from(quest_start)),
                quest_start_can_active: quest_start_active != 0,
                quest_end: clamp_u32(i64::from(quest_end)),
                condition_id: clamp_u32(i64::from(condition_id)),
                aura_spell,
                race_mask: clamp_u32(i64::from(race_mask)),
                #[expect(
                    clippy::cast_sign_loss,
                    clippy::cast_possible_truncation,
                    reason = "a Gender enum value, 0..=2"
                )]
                gender: gender as u8,
                autocast: autocast != 0,
            };
            if let Some(reason) = spell_area_load_error(&area, &spells, &spell_areas) {
                tracing::error!(
                    spell = area.spell_id,
                    reason,
                    "row listed in `spell_area` rejected"
                );
                continue;
            }
            spell_areas.entry(area.spell_id).or_default().push(area);
        }
        let spell_areas_by_area = index_spell_areas_by_area(&spell_areas);
        Ok(Self {
            spells,
            threat_mods,
            chain: HashMap::new(),
            table_chain,
            proc_events,
            item_enchant_ppm,
            affects,
            target_positions,
            learn_spells,
            script_targets,
            infront_spells,
            spell_groups,
            bot_spell_info,
            pet_family_spells: HashMap::new(),
            pet_auras,
            spell_areas,
            spell_areas_by_area,
            cone_degrees,
            creature_spell_power,
        })
    }

    /// Builds the per-family passive index from the DBC candidates
    /// ([`dbc::Dbc::pet_family_ability_candidates`]), keeping only the spells upstream keeps: those
    /// carrying **all four** of `SPELL_ATTR_IS_ABILITY`, `SPELL_ATTR_PASSIVE`,
    /// `SPELL_ATTR_DO_NOT_DISPLAY` and `SPELL_ATTR_DO_NOT_LOG` — the hidden family passives
    /// (Cower's damage reduction, the pet armor/resistance lines) rather than every ability the
    /// family's skill line can train.
    ///
    /// Run after [`Self::load`] because the attribute test needs the `spell_template` rows the DBC
    /// does not carry. Re-running replaces the index.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `LoadDBCStores` (the `sPetFamilySpellsStore`
    /// fill, :365-379)
    pub fn index_pet_family_spells(&mut self, candidates: impl Iterator<Item = (u32, u32)>) {
        /// `SPELL_ATTR_IS_ABILITY | PASSIVE | DO_NOT_DISPLAY | DO_NOT_LOG`. upstream:
        /// classic/src/game/Spells/SpellDefines.h (:34-38).
        const FAMILY_PASSIVE_ATTRS: u32 = 0x0000_0010 | 0x0000_0040 | 0x0000_0080 | 0x0000_0100;
        self.pet_family_spells.clear();
        for (family, spell) in candidates {
            let Some(template) = self.spells.get(&spell) else {
                continue;
            };
            if template.attributes & FAMILY_PASSIVE_ATTRS != FAMILY_PASSIVE_ATTRS {
                continue;
            }
            // `std::set` semantics: one entry per (family, spell), in ascending spell order.
            let learned = self.pet_family_spells.entry(family).or_default();
            if let Err(at) = learned.binary_search(&spell) {
                learned.insert(at, spell);
            }
        }
    }

    /// The hidden passives every pet of `family` knows. upstream: `sPetFamilySpellsStore[family]`.
    #[must_use]
    pub fn pet_family_spells(&self, family: u32) -> &[u32] {
        self.pet_family_spells
            .get(&family)
            .map_or(&[], Vec::as_slice)
    }

    /// The pet aura `spell` carries, if any. upstream: `SpellMgr::GetPetAura`.
    #[must_use]
    pub fn pet_aura(&self, spell: u32) -> Option<&PetAura> {
        self.pet_auras.get(&spell)
    }

    /// The spell's exclusive-group membership, if it belongs to any `spell_group`.
    /// upstream: `SpellStacker::GetSpellGroupDataForSpell`.
    #[must_use]
    pub fn spell_group(&self, spell: u32) -> Option<SpellGroupData> {
        self.spell_groups.get(&spell).copied()
    }

    /// The "special rule for food buffs": `spell` is a Well Fed buff and `spell2` is not, so the
    /// stack rules do not apply to the pair at all. Both must be in some `spell_group` for the
    /// reference to reach the test.
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (the paired `m_spellGroupSpellData` lookup)
    #[must_use]
    fn well_fed_exempt(&self, spell: u32, spell2: u32) -> bool {
        let (Some(first), Some(second)) = (self.spell_group(spell), self.spell_group(spell2))
        else {
            return false;
        };
        let well_fed = 1_u64 << (WELL_FED_GROUP_ID - 1);
        first.mask & well_fed != 0 && second.mask & well_fed == 0
    }

    /// [`stackable_aura_effect`] with the Well Fed exemption resolved from this store's spell groups.
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    #[must_use]
    pub fn is_stackable_aura_effect(
        &self,
        entry: &SpellTemplate,
        entry2: &SpellTemplate,
        eff_idx: usize,
        target_player_controlled: bool,
    ) -> bool {
        stackable_aura_effect(
            entry,
            entry2,
            eff_idx,
            target_player_controlled,
            self.well_fed_exempt(entry.id, entry2.id),
        )
    }

    /// [`stackable_spell`] with the Well Fed exemption resolved from this store's spell groups.
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableSpell`
    #[must_use]
    pub fn is_stackable_spell(
        &self,
        entry: &SpellTemplate,
        entry2: &SpellTemplate,
        target_player_controlled: bool,
    ) -> bool {
        stackable_spell(
            entry,
            entry2,
            target_player_controlled,
            self.well_fed_exempt(entry.id, entry2.id),
        )
    }

    /// [`spell_stackable_with_spell`] with the Well Fed exemption resolved from this store's groups.
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsSpellStackableWithSpell`
    #[must_use]
    pub fn is_spell_stackable_with_spell(
        &self,
        entry1: &SpellTemplate,
        entry2: &SpellTemplate,
        target_player_controlled: bool,
    ) -> bool {
        spell_stackable_with_spell(
            entry1,
            entry2,
            target_player_controlled,
            self.well_fed_exempt(entry1.id, entry2.id),
        )
    }

    /// [`spell_stackable_with_spell_for_different_casters`] with the Well Fed exemption resolved
    /// from this store's spell groups. upstream: classic/src/game/Spells/SpellStacking.cpp
    /// `SpellStacker::IsSpellStackableWithSpellForDifferentCasters`
    #[must_use]
    pub fn is_spell_stackable_with_spell_for_different_casters(
        &self,
        entry1: &SpellTemplate,
        entry2: &SpellTemplate,
        is_same_chain: bool,
        target_player_controlled: bool,
    ) -> bool {
        spell_stackable_with_spell_for_different_casters(
            entry1,
            entry2,
            is_same_chain,
            target_player_controlled,
            self.well_fed_exempt(entry1.id, entry2.id),
        )
    }

    /// Whether `spell_id1` and `spell_id2` are two different ranks of one chain.
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::IsSpellAnotherRankOfSpell`
    #[must_use]
    pub fn is_spell_another_rank_of_spell(&self, spell_id1: u32, spell_id2: u32) -> bool {
        spell_id1 != spell_id2
            && self.first_spell_in_chain(spell_id1) == self.first_spell_in_chain(spell_id2)
    }

    /// Whether `spell_id1` is a higher rank of `spell_id2`'s chain: its rank exceeds `spell_id2`'s
    /// and walking its `prev` links reaches `spell_id2`.
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::IsSpellHigherRankOfSpell` (:2205-2224)
    #[must_use]
    pub fn is_spell_higher_rank_of_spell(&self, spell_id1: u32, spell_id2: u32) -> bool {
        if spell_id1 == spell_id2 {
            return false;
        }
        let rank2 = self.spell_rank(spell_id2);
        let Some(mut node) = self.chain.get(&spell_id1).copied() else {
            return false;
        };
        // "not ordered correctly by rank value"
        if rank2 == 0 || node.rank <= rank2 {
            return false;
        }
        // "check present in same rank chain" — bounded, as the chain is acyclic.
        for _ in 0..=u8::MAX {
            if node.prev == spell_id2 {
                return true;
            }
            match self.chain.get(&node.prev) {
                Some(&prev) => node = prev,
                None => return false,
            }
        }
        false
    }

    /// Whether a player must face the target to cast `spell_id` (`SPELL_FACING_FLAG_INFRONT`).
    /// upstream: `SpellMgr::GetSpellFacingFlag`.
    #[must_use]
    pub fn requires_facing(&self, spell_id: u32) -> bool {
        self.infront_spells.contains(&spell_id)
    }

    /// The family mask a spellmod aura's effect slot affects: the `spell_affect` override,
    /// else the `EffectItemType` column (which carries the family mask for auras 107/108).
    ///
    /// The override is the FIRST rank's row: the table holds one row per chain, upstream copies it
    /// onto every higher rank at load (`doForHighRanks`) and refuses a row on any other rank.
    /// Resolving through [`Self::first_spell_in_chain`] on lookup gives the same answer and keeps it
    /// right for the talent ranks `augment_chains` links in after the table loads.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::GetSpellAffectMask` (:1951), filled
    /// by classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellAffects` + `DoSpellAffectMasks`
    #[must_use]
    pub fn affect_mask(&self, spell_id: u32, slot: usize) -> u64 {
        let first = self.first_spell_in_chain(spell_id);
        if let Some(&mask) = self
            .affects
            .get(&(first, u8::try_from(slot).unwrap_or(u8::MAX)))
        {
            return mask;
        }
        self.spells
            .get(&spell_id)
            .and_then(|spell| spell.item_type.get(slot))
            .map_or(0, |&item_type| u64::from(item_type))
    }

    /// Records one `spell_affect` row, applying the loader's validation: the slot must be an
    /// `APPLY_AURA` of a dummy, flat/pct spellmod, target-trigger or class-script aura, and a mask
    /// equal to the slot's own `EffectItemType` is redundant and not stored. Returns whether the row
    /// was kept. The first-rank rule is applied on lookup (see [`Self::affect_mask`]), because talent
    /// chains are folded in after the table loads.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellAffects` (one row)
    pub fn insert_spell_affect(&mut self, spell_id: u32, slot: u8, mask: u64) -> bool {
        let accepted = self
            .spells
            .get(&spell_id)
            .is_some_and(|spell| spell_affect_row_accepted(spell, slot, mask));
        if accepted {
            self.affects.insert((spell_id, slot), mask);
        }
        accepted
    }

    /// Whether `spell_id`'s spellmod slots reach `other` — any of its three
    /// [`affect_mask`](Self::affect_mask) family masks overlapping `other`'s family flags. This is
    /// how a talent knows which spells it modifies, and the no-stack pass uses it to spare an
    /// existing aura that the incoming holder's TRIGGERING talent affects.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::IsSpellCanAffectSpell` (:1091),
    /// over `SpellEntry::IsFitToFamilyMask` (`!!(SpellFamilyFlags & mask)`)
    #[must_use]
    pub fn is_spell_can_affect_spell(&self, spell_id: u32, other: &SpellTemplate) -> bool {
        (0..MAX_EFFECT_INDEX).any(|slot| other.family_flags & self.affect_mask(spell_id, slot) != 0)
    }

    /// The threat adjustment for a spell, if any.
    #[must_use]
    pub fn threat_mod(&self, spell: u32) -> Option<ThreatMod> {
        self.threat_mods.get(&spell).copied()
    }

    /// Seeds one `spell_threat` row directly, without a database.
    #[cfg(test)]
    pub(crate) fn insert_threat_mod(&mut self, spell: u32, row: ThreatMod) {
        self.threat_mods.insert(spell, row);
    }

    /// The `spell_proc_event` extra requirements for a proc-bearing aura's spell, if any.
    ///
    /// A higher rank without a row of its own answers with its FIRST rank's row — the table stores
    /// one row per chain (Improved Mend Pet's row sits on 19572 alone, and rank 2, 19573, must
    /// still gate on it). Upstream copies the first-rank entry onto every rankless higher rank at
    /// load; resolving on lookup instead keeps the answer right for ranks that only reach the
    /// chain through the DBC-derived links `augment_chains` folds in after load, the same shape as
    /// [`Self::item_enchant_proc_chance`].
    ///
    /// A higher rank with its own row keeps it only when that row carries a ppm rate (upstream's
    /// "custom rank"): the loader's `IsValidCustomRank` rejects a non-first-rank row whose
    /// `ppmRate` is 0 before it is ever stored, so such a rank answers with rank 1's row like a
    /// rowless one. The live table carries those stub rows (a cooldown and nothing else) for Seal
    /// of Command, Setup, Arcane Concentration, Lightning Shield and Flurry ranks.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellRankHelper::RecordRank` (:533-536),
    /// `DoSpellProcEvent::IsValidCustomRank` (:611-621), `SpellRankHelper::FillHigherRanks` /
    /// `SpellMgr::doForHighRanks` (the `spell_proc_event` loader)
    #[must_use]
    pub fn proc_event(&self, spell: u32) -> Option<&SpellProcEvent> {
        let first = self
            .chain
            .get(&spell)
            .map(|node| node.first)
            .filter(|&first| first != spell);
        match (self.proc_events.get(&spell), first) {
            (Some(own), None) => Some(own),
            (Some(own), Some(_)) if own.ppm_rate != 0.0 => Some(own),
            (_, Some(first)) => self.proc_events.get(&first),
            (None, None) => None,
        }
    }

    /// Records one `spell_proc_event` row directly, without a database — the counterpart of
    /// [`Self::insert_item_enchant_ppm`] for [`Self::proc_event`]. A store assembled from
    /// [`Self::from_templates`] holds no rows, so every event-gated proc (flags override, family
    /// mask, custom chance) is unreachable without this seam.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellProcEvents` (one row)
    pub fn insert_proc_event(&mut self, spell: u32, event: SpellProcEvent) {
        self.proc_events.insert(spell, event);
    }

    /// Records one `spell_target_position` row directly, without a database — the seam
    /// [`Self::target_position`] needs in a store assembled from [`Self::from_templates`].
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellTargetPositions` (one
    /// row)
    pub fn insert_target_position(&mut self, spell: u32, position: SpellTargetPosition) {
        self.target_positions.insert(spell, position);
    }

    /// Procs per minute for a weapon enchant's combat spell, or `0.0` when it has no
    /// `spell_proc_item_enchant` row. Any rank of a chained imbue answers with its first rank's
    /// rate — Frostbrand's five ranks (8034, 8037, 10458, 16352, 16353) all proc at 9 PPM — which
    /// is what the reference's load-time `doForHighRanks` propagation makes its map do; resolving
    /// the rank on lookup instead keeps the answer right for ranks that only reach the chain
    /// through the DBC-derived links `augment_chains` folds in after load.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::GetItemEnchantProcChance`
    #[must_use]
    pub fn item_enchant_proc_chance(&self, spell: u32) -> f32 {
        self.item_enchant_ppm
            .get(&spell)
            .or_else(|| {
                self.chain
                    .get(&spell)
                    .and_then(|node| self.item_enchant_ppm.get(&node.first))
            })
            .copied()
            .unwrap_or(0.0)
    }

    /// Records one `spell_proc_item_enchant` rate directly, without a database — the counterpart of
    /// [`Self::insert_pet_aura`] for [`Self::item_enchant_proc_chance`].
    ///
    /// A store assembled from [`Self::empty`] (the world-core map harness) holds no rates at all,
    /// so every enchant chance falls to the ladder's lower rungs and a test written against it can
    /// never reach the PPM rung — which is the rung the two speeds differ on.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellProcItemEnchant` (one row)
    pub fn insert_item_enchant_ppm(&mut self, spell: u32, ppm: f32) {
        self.item_enchant_ppm.insert(spell, ppm);
    }

    /// Mark `spell` as one a player may only cast facing its target — one `spell_facing` row with
    /// `facingcasterflag & SPELL_FACING_FLAG_INFRONT`. upstream: `SpellMgr::LoadSpellFacing` (one row)
    pub fn insert_infront_spell(&mut self, spell: u32) {
        self.infront_spells.insert(spell);
    }

    /// An empty store (used when loading fails — casting is then unavailable rather than fatal).
    #[must_use]
    pub fn empty() -> Self {
        Self {
            spells: HashMap::new(),
            threat_mods: HashMap::new(),
            chain: HashMap::new(),
            table_chain: Vec::new(),
            proc_events: HashMap::new(),
            item_enchant_ppm: HashMap::new(),
            affects: HashMap::new(),
            target_positions: HashMap::new(),
            learn_spells: HashMap::new(),
            script_targets: HashMap::new(),
            infront_spells: std::collections::HashSet::new(),
            spell_groups: HashMap::new(),
            bot_spell_info: HashMap::new(),
            pet_family_spells: HashMap::new(),
            pet_auras: HashMap::new(),
            spell_areas: HashMap::new(),
            spell_areas_by_area: HashMap::new(),
            cone_degrees: HashMap::new(),
            creature_spell_power: HashMap::new(),
        }
    }

    /// Records one `spell_pet_auras` row directly, without a database. The load-time index is built
    /// from the table (see [`Self::load`]), so a store assembled from [`Self::empty`] — the
    /// world-core map harness and the spell unit tests — needs this to seed a carrier.
    ///
    /// `remove_on_change_pet` and `damage` are derived from the carrier template exactly as the
    /// loader derives them, so a seeded carrier behaves like a loaded one; an id with no template
    /// in the store, or a template with no dummy slot, is refused (returns `false`) rather than
    /// stored with invented flags.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellPetAuras` (one row)
    pub fn insert_pet_aura(&mut self, spell: u32, pet_entry: u32, aura: u32) -> bool {
        if let Some(existing) = self.pet_auras.get_mut(&spell) {
            existing.auras.insert(pet_entry, aura);
            return true;
        }
        let Some(carrier) = self.spells.get(&spell) else {
            return false;
        };
        let Some(slot) = pet_aura_carrier_slot(carrier) else {
            return false;
        };
        let entry = PetAura {
            auras: HashMap::from([(pet_entry, aura)]),
            remove_on_change_pet: carrier.implicit_target_a.get(slot).copied()
                == Some(TARGET_UNIT_CASTER_PET),
            damage: simple_effect_value(carrier, slot),
        };
        self.pet_auras.insert(spell, entry);
        true
    }

    /// An otherwise-empty store seeded with `templates` (keyed by `id`) — the unit-test fixture for
    /// the pure helpers that read templates back out of a store.
    #[cfg(any(test, feature = "testkit"))]
    #[must_use]
    pub(crate) fn from_templates(templates: impl IntoIterator<Item = SpellTemplate>) -> Self {
        let mut store = Self::empty();
        store.spells = templates.into_iter().map(|t| (t.id, t)).collect();
        resolve_triggered_positivity(&mut store.spells);
        store
    }

    /// Seeds the `spell_script_target` table.
    ///
    /// A seam, not a stub: the harness starts with an empty table, so every `TARGET_*_SCRIPT_*`
    /// gather answers "no rows" and returns nothing — indistinguishable from the gather not being
    /// implemented at all, which would let a test about a script-targeted effect pass green either
    /// way.
    #[cfg(any(test, feature = "testkit"))]
    #[must_use]
    pub(crate) fn with_script_targets(
        mut self,
        rows: impl IntoIterator<Item = (u32, ScriptTarget)>,
    ) -> Self {
        for (spell, target) in rows {
            self.script_targets.entry(spell).or_default().push(target);
        }
        self
    }

    /// Seeds the exclusive-group table — the unit-test fixture for the stacking rules, which read
    /// `spell_group` membership for the Well Fed exemption and the group-uniqueness arm.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_spell_groups(
        mut self,
        groups: impl IntoIterator<Item = (u32, SpellGroupData)>,
    ) -> Self {
        self.spell_groups = groups.into_iter().collect();
        self
    }

    /// An otherwise-empty store seeded with bot `SpellInfo` projections (keyed by `id`) — the
    /// unit-test fixture for [`spell_info`](Self::spell_info).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn from_bot_spell_infos(
        infos: impl IntoIterator<Item = crate::bot_host::SpellInfo>,
    ) -> Self {
        let mut store = Self::empty();
        store.bot_spell_info = infos.into_iter().map(|info| (info.id, info)).collect();
        store
    }

    /// The scripted target constraints for `spell` (empty if none). upstream:
    /// `SpellMgr::GetSpellScriptTargetBounds`.
    #[must_use]
    pub fn script_targets(&self, spell: u32) -> &[ScriptTarget] {
        self.script_targets.get(&spell).map_or(&[], Vec::as_slice)
    }

    /// Registers a `spell_learn_spell` link (`parent` teaches `child`) on a store built without a
    /// database, so a test can exercise the `IsSpellLearnToSpell` lookups. upstream: one
    /// `spell_learn_spell` row.
    #[cfg(test)]
    pub(crate) fn insert_learn_spell(&mut self, parent: u32, child: u32, active: bool) {
        self.learn_spells
            .entry(parent)
            .or_default()
            .push(LearnSpell {
                spell: child,
                active,
            });
    }

    /// The dependent spells learned with `spell` (empty if none). upstream:
    /// `SpellMgr::GetSpellLearnSpellMapBounds`.
    #[must_use]
    pub fn learned_spells(&self, spell: u32) -> &[LearnSpell] {
        self.learn_spells.get(&spell).map_or(&[], Vec::as_slice)
    }

    /// The DB-table teleport destination for a spell, if any.
    /// upstream: `SpellMgr::GetSpellTargetPosition`.
    #[must_use]
    pub fn target_position(&self, spell: u32) -> Option<SpellTargetPosition> {
        self.target_positions.get(&spell).copied()
    }

    /// Looks up a spell template by id.
    #[must_use]
    pub fn get(&self, id: u32) -> Option<&SpellTemplate> {
        self.spells.get(&id)
    }

    /// Every loaded spell template, in unspecified order. Backs the whole-table scans upstream
    /// writes as `for (i = 0; i < sSpellTemplate.GetMaxEntry(); ++i)` — `.learn all`'s hunt for
    /// `SPELL_EFFECT_LEARN_SPELL` effects. upstream: `sSpellTemplate` iteration.
    pub fn all(&self) -> impl Iterator<Item = &SpellTemplate> {
        self.spells.values()
    }

    /// The bot factory's `SpellEntry` view of `id`, widened once at load — the in-memory replacement
    /// for the per-call `spell_template` read the bot decide loop otherwise fires for every spellbook
    /// entry. `None` when the spell is unknown. upstream: `SpellEntry`
    /// (`PlayerbotFactory::InitAvailableSpells`).
    #[must_use]
    pub fn spell_info(&self, id: u32) -> Option<crate::bot_host::SpellInfo> {
        self.bot_spell_info.get(&id).cloned()
    }

    /// The spell's rank-chain node, if it is part of one.
    #[must_use]
    pub fn chain_node(&self, spell: u32) -> Option<ChainNode> {
        self.chain.get(&spell).copied()
    }

    /// Folds DBC-derived rank links (each `(prev_spell, spell)`) into the chain map, supplying the
    /// `prev`/`first`/`rank` of any spell the `spell_chain` table did not already carry. The table
    /// keeps precedence (a spell already in the map is left untouched, matching the reference,
    /// where the DB rows are loaded last and only fill `req` for an already-chained spell), while
    /// combat and profession ability ranks absent from the table — the common case for class
    /// abilities like Sinister Strike — get their chain from [`Dbc::ability_rank_links`]. Without
    /// this, those ranks have no `prev`, so the trainer never gates a higher rank on the lower one
    /// and learning out of order leaves duplicate active ranks.
    ///
    /// upstream: the ability pass of `SpellMgr::LoadSpellChains` that runs before the `spell_chain`
    /// query and is overlaid by it.
    pub fn augment_chains(&mut self, links: impl Iterator<Item = (u32, u32)>) {
        // Forward links the table did not already pin, keyed spell → previous rank. upstream:
        // `LoadSpellChains`'s `AbilitySpellPrevMap prevRanks` (rank numbers can only be assigned
        // once every link is known, so the links are staged before being resolved).
        let mut pending: HashMap<u32, u32> = HashMap::new();
        for (prev, spell) in links {
            if prev == 0 || spell == 0 || self.chain.contains_key(&spell) {
                continue;
            }
            pending.insert(spell, prev);
        }
        while let Some(&spell) = pending.keys().next() {
            self.resolve_ability_link(&mut pending, spell, ABILITY_CHAIN_MAX_DEPTH);
        }
        // `spell_threat` is loaded AFTER the chains upstream, so its rank rules see every link —
        // the ability pass's included. Re-run them over the completed chain map: Growl r2-7,
        // Battle Shout r2-7, Demoralizing Shout, Torment and Shield Bash ranks are chained only by
        // `SkillLineAbility`, and without this they inherited no first-rank threat row at all.
        // upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellThreats` (:1082-1086,
        // `RecordRank` + `FillHigherRanks`), which runs after `LoadSpellChains`
        fill_threat_ranks(&mut self.threat_mods, &self.chain);
    }

    /// Builds the rank chains in upstream's order: the `Talent.dbc` rank links, then the
    /// `SkillLineAbility` forward links, then the staged `spell_chain` table rows, which may only
    /// add a chain the DBC did not, or a `req` to one it did — a row that disagrees with a DBC link
    /// on `rank`, `prev` or `first` is rejected, so the DBC wins. The chain-keyed tables loaded with
    /// the store (the threat rank rules, the weapon-enchant PPM rows) are then settled against the
    /// finished chains, as upstream loads them after `LoadSpellChains`.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (:1283-1600),
    /// classic/src/game/World/World.cpp (`LoadSpellChains` before `LoadSpellProcItemEnchant` and
    /// `LoadSpellThreats`)
    pub fn link_chains(
        &mut self,
        talent_links: impl Iterator<Item = (u32, u32)>,
        ability_links: impl Iterator<Item = (u32, u32)>,
        talent_of: &dyn Fn(u32) -> Option<TalentChainRank>,
    ) {
        self.augment_chains(talent_links);
        self.augment_ability_chains(ability_links);
        let rows = std::mem::take(&mut self.table_chain);
        self.merge_table_chains(rows, talent_of);
        fill_threat_ranks(&mut self.threat_mods, &self.chain);
        // "prevent loading since it won't have an effect anyway" — a mid-chain entry is
        // unreachable, because the reference only ever propagates downward from a first rank.
        // upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellProcItemEnchant`
        let chain = &self.chain;
        self.item_enchant_ppm
            .retain(|entry, _| chain.get(entry).is_none_or(|node| node.first == *entry));
    }

    /// The `spell_chain` table pass of `LoadSpellChains`, over the DBC-built chains: each row is
    /// checked and either rejected (logged), merged as a `req` onto the DBC node it agrees with, or
    /// added as a chain of its own.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (:1400-1590)
    fn merge_table_chains(
        &mut self,
        rows: Vec<(u32, ChainNode)>,
        talent_of: &dyn Fn(u32) -> Option<TalentChainRank>,
    ) {
        for (spell, node) in rows {
            if let Some(reason) = self.table_chain_row_error(spell, &node, talent_of) {
                tracing::error!(
                    spell,
                    prev = node.prev,
                    first = node.first,
                    rank = node.rank,
                    req = node.req,
                    reason,
                    "row listed in `spell_chain` rejected"
                );
                continue;
            }
            match self.chain.get_mut(&spell) {
                // "update req field by table data" — the only thing a row may add to a DBC link.
                Some(existing) => existing.req = node.req,
                None => {
                    self.chain.insert(spell, node);
                }
            }
        }
        // "additional integrity checks": logged, never acted on.
        for (&spell, node) in &self.chain {
            let mut problems = Vec::new();
            if node.prev != 0 {
                match self.chain.get(&node.prev) {
                    None => problems.push("previous rank not found in the chains"),
                    Some(prev) if prev.first != node.first => {
                        problems.push("first rank differs from the previous rank's");
                    }
                    Some(prev) if u32::from(prev.rank) + 1 != u32::from(node.rank) => {
                        problems.push("rank does not follow the previous rank's");
                    }
                    Some(_) => {}
                }
            }
            if node.req != 0 {
                match self.chain.get(&node.req) {
                    None => problems.push("required spell not found in the chains"),
                    Some(req) if req.first == node.first => {
                        problems.push("required spell is from the same chain");
                    }
                    Some(req) if req.req != 0 => {
                        problems.push("required spell has a required spell of its own");
                    }
                    Some(_) => {}
                }
            }
            for problem in problems {
                tracing::error!(
                    spell,
                    prev = node.prev,
                    first = node.first,
                    rank = node.rank,
                    req = node.req,
                    problem,
                    "spell chain fails an integrity check"
                );
            }
        }
    }

    /// Why a `spell_chain` row is rejected, or `None` when it is merged: the spell must exist; a
    /// spell the DBC already chained must agree on `rank`, `prev` and `first` and bring a `req`
    /// (a row with none is redundant); otherwise its previous, first and required spells must
    /// exist, its `first`/`rank`/`prev` must agree on whether it is a first rank, and a talent rank
    /// must carry its talent's rank, first rank, previous rank and `DependsOnSpell`.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (:1428-1537)
    fn table_chain_row_error(
        &self,
        spell: u32,
        node: &ChainNode,
        talent_of: &dyn Fn(u32) -> Option<TalentChainRank>,
    ) -> Option<&'static str> {
        if self.get(spell).is_none() {
            return Some("the spell does not exist");
        }
        if let Some(existing) = self.chain.get(&spell) {
            return if existing.rank != node.rank {
                Some("rank disagrees with the DBC chain")
            } else if existing.prev != node.prev {
                Some("prev disagrees with the DBC chain")
            } else if existing.first != node.first {
                Some("first disagrees with the DBC chain")
            } else if node.req == 0 {
                Some("already chained by a talent or an ability forward, and carries no req")
            } else {
                None
            };
        }
        if node.prev != 0 && self.get(node.prev).is_none() {
            return Some("the previous rank does not exist");
        }
        if self.get(node.first).is_none() {
            return Some("the first rank does not exist");
        }
        let is_first = spell == node.first;
        let low_rank = node.rank <= 1;
        let no_prev = node.prev == 0;
        if is_first != low_rank || is_first != no_prev || low_rank != no_prev {
            return Some("first, rank and prev disagree on whether this is the first rank");
        }
        if node.req != 0 && self.get(node.req).is_none() {
            return Some("the required spell does not exist");
        }
        // "talents not required data in spell chain for work, but must be checked if present".
        if let Some(talent) = talent_of(spell) {
            if node.rank != talent.rank {
                return Some("wrong talent rank");
            }
            if node.first != talent.ranks[0] {
                return Some("wrong talent first rank");
            }
            if node.rank > 1
                && talent
                    .ranks
                    .get(usize::from(node.rank) - 2)
                    .is_none_or(|&prev| prev != node.prev)
            {
                return Some("wrong talent previous rank");
            }
            if node.req != talent.depends_on_spell {
                return Some("wrong talent required spell");
            }
        }
        None
    }

    /// [`Self::augment_chains`] over `SkillLineAbility`'s forward links (`Dbc::ability_rank_links`),
    /// keeping only the links whose spell AND forward spell both exist in `spell_template`.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (the ability
    /// pass's two `sSpellTemplate.LookupEntry` skips, :1331-1349)
    pub fn augment_ability_chains(&mut self, links: impl Iterator<Item = (u32, u32)>) {
        let known: Vec<(u32, u32)> = links
            .filter(|&(spell, forward)| self.get(spell).is_some() && self.get(forward).is_some())
            .collect();
        self.augment_chains(known.into_iter());
    }

    /// Resolves one staged forward link into a full [`ChainNode`], first resolving the previous
    /// rank when that is itself still staged (so `first`/`rank` are always inherited from a settled
    /// node). A previous rank unknown to the chain map becomes the chain's first rank.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `LoadSpellChains_AbilityHelper`
    fn resolve_ability_link(&mut self, pending: &mut HashMap<u32, u32>, spell: u32, depth: u32) {
        let Some(prev) = pending.remove(&spell) else {
            return;
        };
        if self.chain.contains_key(&spell) {
            return;
        }
        if depth > 0 && pending.contains_key(&prev) {
            self.resolve_ability_link(pending, prev, depth - 1);
        }
        let (first, rank) = if let Some(node) = self.chain.get(&prev) {
            (node.first, node.rank.saturating_add(1))
        } else {
            // "prev spell not listed in prev ranks store, so it first rank".
            self.chain.insert(
                prev,
                ChainNode {
                    prev: 0,
                    first: prev,
                    req: 0,
                    rank: 1,
                },
            );
            (prev, 2)
        };
        self.chain.insert(
            spell,
            ChainNode {
                prev,
                first,
                req: 0,
                rank,
            },
        );
    }

    /// The first (lowest) rank in `spell`'s rank chain, or `spell` itself when it is not chained.
    /// Reads the node's stored `first` rather than walking `prev`: 18 live `spell_chain` rows name
    /// a `first` the walk cannot reach, because an intermediate rank carries no row of its own.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::GetFirstSpellInChain`
    #[must_use]
    pub fn first_spell_in_chain(&self, spell: u32) -> u32 {
        self.chain.get(&spell).map_or(spell, |node| node.first)
    }

    /// `spell`'s 1-based rank within its chain, or `0` when it has no chain node.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::GetSpellRank`
    #[must_use]
    pub fn spell_rank(&self, spell: u32) -> u8 {
        self.chain.get(&spell).map_or(0, |node| node.rank)
    }

    /// The `spell_area` rows restricting `spell`. Empty means "allowed everywhere the hardcoded
    /// arm of `GetSpellAllowedInLocationError` permits"; NON-empty means the spell is allowed only
    /// where at least one row fits.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::GetSpellAreaMapBounds` (:2373)
    #[must_use]
    pub fn spell_areas(&self, spell: u32) -> &[SpellArea] {
        self.spell_areas.get(&spell).map_or(&[], Vec::as_slice)
    }

    /// The `spell_area` rows whose `areaId` is `area` — the zone/subzone-change walk's index.
    /// Always empty for `area == 0`, which is what upstream's index gives too.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::GetSpellAreaForAreaMapBounds` (:2378)
    #[must_use]
    pub fn spell_areas_for_area(&self, area: u32) -> &[SpellArea] {
        self.spell_areas_by_area
            .get(&area)
            .map_or(&[], Vec::as_slice)
    }

    /// Records one `spell_area` row directly, without a database — the counterpart of
    /// [`Self::insert_cone_degrees`] for [`Self::spell_areas`]. A store built by [`Self::empty`]
    /// or `from_templates` has no rows, so every spell is location-unrestricted and a test written
    /// against it cannot otherwise reach the DB-driven arm of the location gate.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellAreas` (one row)
    pub fn insert_spell_area(&mut self, area: SpellArea) {
        self.spell_areas
            .entry(area.spell_id)
            .or_default()
            .push(area);
        self.spell_areas_by_area = index_spell_areas_by_area(&self.spell_areas);
    }

    /// Runs the three `spell_area` load-time checks that need stores the spell store is built
    /// before: the `AreaTable.dbc` entry, the `conditions` row, and the two quest templates. Any
    /// row failing one is dropped and the by-area index rebuilt.
    ///
    /// Split out for the same reason [`Self::index_pet_family_spells`] is: the data these predicates
    /// read does not exist yet when `load` runs.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellAreas` (:2154-2197)
    pub fn validate_spell_areas(
        &mut self,
        area_exists: &dyn Fn(u32) -> bool,
        condition_exists: &dyn Fn(u32) -> bool,
        quest_exists: &dyn Fn(u32) -> bool,
    ) {
        for rows in self.spell_areas.values_mut() {
            rows.retain(|area| {
                let reason = if area.area_id != 0 && !area_exists(area.area_id) {
                    Some("wrong area requirement")
                } else if area.condition_id != 0 && !condition_exists(area.condition_id) {
                    Some("wrong conditionId requirement")
                } else if area.condition_id == 0
                    && area.quest_start != 0
                    && !quest_exists(area.quest_start)
                {
                    Some("wrong start quest requirement")
                } else if area.condition_id == 0
                    && area.quest_end != 0
                    && !quest_exists(area.quest_end)
                {
                    Some("wrong end quest requirement")
                } else {
                    None
                };
                if let Some(reason) = reason {
                    tracing::error!(
                        spell = area.spell_id,
                        reason,
                        "row listed in `spell_area` rejected"
                    );
                    return false;
                }
                true
            });
        }
        self.spell_areas.retain(|_, rows| !rows.is_empty());
        self.spell_areas_by_area = index_spell_areas_by_area(&self.spell_areas);
    }

    /// The half-angle of `spell`'s cone, in radians, or the 60° default when no `spell_cone` row
    /// covers it. Signed: a **negative** answer is a cone that opens BEHIND the caster — 16 of the
    /// live rows are (`-82`, `-90`, `-15`, `-60`, `-80`), and they are the tail sweeps.
    ///
    /// Keyed by [`Self::first_spell_in_chain`], not by the spell itself: the table carries one row
    /// per ability, and the higher ranks inherit it. That indirection is the whole reason Cleave
    /// rank 4 has a 120° arc despite no row of its own.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetCone` (:7586)
    #[must_use]
    pub fn cone_radians(&self, spell: u32) -> f32 {
        match self.cone_degrees.get(&self.first_spell_in_chain(spell)) {
            #[expect(
                clippy::cast_precision_loss,
                reason = "a cone angle in degrees is a small integer"
            )]
            Some(&degrees) => (degrees as f32).to_radians(),
            // 60 degrees is default
            None => std::f32::consts::FRAC_PI_3,
        }
    }

    /// Records one `spell_cone` row directly, without a database — the counterpart of
    /// [`Self::insert_item_enchant_ppm`] for [`Self::cone_radians`]. A store built by
    /// [`Self::empty`] has no cone rows, so every cone falls to the 60° default and a test written
    /// against it cannot otherwise reach a tabled arc.
    ///
    /// upstream: classic/src/game/Server/SQLStorages.cpp `sSpellCones` (one row)
    pub fn insert_cone_degrees(&mut self, spell: u32, degrees: i32) {
        self.cone_degrees.insert(spell, degrees);
    }

    /// Records one `creature_template_classlevelstats` row's `BaseDamage` directly, without a
    /// database — what [`Self::creature_level_spell_scale`] reads. A store built by
    /// [`Self::empty`] has none, so no creature spell scales.
    pub fn insert_creature_spell_power(&mut self, level: u32, unit_class: u8, base_damage: f32) {
        self.creature_spell_power
            .insert((level, unit_class), base_damage);
    }

    /// The factor a creature caster of `caster_level` / `unit_class` scales effect `slot` of a
    /// `SPELL_ATTR_SCALES_WITH_CREATURE_LEVEL` spell by: its own class/level `BaseDamage` over the
    /// one at the spell's level. `None` — no scaling — for a spell without the attribute or a spell
    /// level, an effect that is not an absolute damage/heal/summon amount (an aura that is not a
    /// periodic damage / leech / absorb / mana burn / mana leech; any other effect), or a missing
    /// class/level row. A player caster never scales (the caller asks only for creatures).
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::CalculateSpellEffectValue`
    /// (:2975-3021)
    #[must_use]
    pub fn creature_level_spell_scale(
        &self,
        spell: &SpellTemplate,
        slot: usize,
        caster_level: u32,
        unit_class: u8,
    ) -> Option<f32> {
        /// `SPELL_ATTR_SCALES_WITH_CREATURE_LEVEL`. upstream: SpellDefines.h.
        const SCALES_WITH_CREATURE_LEVEL: u32 = 0x0008_0000;
        // SPELL_AURA_PERIODIC_DAMAGE, PERIODIC_LEECH, SCHOOL_ABSORB, POWER_BURN_MANA,
        // PERIODIC_MANA_LEECH.
        const DAMAGE_AURAS: [u32; 5] = [3, 53, 69, 162, 64];
        // SPELL_EFFECT_SCHOOL_DAMAGE, POWER_DRAIN, ENVIRONMENTAL_DAMAGE, HEALTH_LEECH, HEAL,
        // SUMMON, WEAPON_DAMAGE_NOSCHOOL, WEAPON_DAMAGE, POWER_BURN, NORMALIZED_WEAPON_DMG.
        const DAMAGE_EFFECTS: [i32; 10] = [2, 8, 7, 9, 10, 28, 17, 58, 62, 121];
        if spell.attributes & SCALES_WITH_CREATURE_LEVEL == 0 || spell.spell_level == 0 {
            return None;
        }
        let aura = spell.apply_aura.get(slot).copied().unwrap_or(0);
        let damage = if aura != 0 {
            DAMAGE_AURAS.contains(&aura)
        } else {
            spell
                .effect
                .get(slot)
                .is_some_and(|effect| DAMAGE_EFFECTS.contains(effect))
        };
        if !damage {
            return None;
        }
        let caster = self.creature_spell_power.get(&(caster_level, unit_class))?;
        let at_spell = self
            .creature_spell_power
            .get(&(spell.spell_level, unit_class))?;
        (*at_spell != 0.0).then(|| caster / at_spell)
    }

    /// The rank below `spell` in its chain, or `0` when it is the first rank (or unchained).
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::GetPrevSpellInChain`
    #[must_use]
    pub fn prev_spell_in_chain(&self, spell: u32) -> u32 {
        self.chain.get(&spell).map_or(0, |node| node.prev)
    }

    /// Which rank of `spell` a target of `level` may actually receive — the gate behind
    /// `SPELL_FAILED_LOWLEVEL`.
    ///
    /// Returns the chosen spell **id**, where the reference returns a `SpellEntry const*`; `None` is
    /// its `nullptr`, i.e. "the recipient is too low level for even the first rank". Ids rather than
    /// references because the answer is frequently a *different* template than the one passed in,
    /// and the caller has to be able to look that one up on its own terms.
    ///
    /// The shape is the reference's, in its order:
    ///
    /// * `level + 10 >= spellLevel` — the fast case. Everything at or under ten levels above the
    ///   recipient is fine, which is why this gate never fires on a same-level buff.
    /// * a passive spell is never rank-selected.
    /// * rank selection is only *needed* when some effect applies a positive aura at an explicitly
    ///   named friendly target, an area-friendly enumerator, or is `SPELL_EFFECT_APPLY_AREA_AURA_PARTY`
    ///   — the buff shapes. A too-high-level *offensive* spell is not this function's business.
    /// * an unchained spell (`GetSpellRank == 0`) has no lower rank to fall back on and is admitted.
    /// * only then, and only when `auto_downrank` is on, does the chain walk look for a rank the
    ///   recipient can take. `AutoDownrank` is **`0` in `mangosd.conf.dist.in`**, so on a default
    ///   server this walk never runs and the function's whole observable effect is the `None` below.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::SelectAuraRankForLevel` (:1167)
    #[must_use]
    pub fn select_aura_rank_for_level(
        &self,
        spell: &SpellTemplate,
        level: u32,
        auto_downrank: bool,
    ) -> Option<u32> {
        // fast case
        if level + 10 >= spell.spell_level {
            return Some(spell.id);
        }
        // ignore selection for passive spells
        if is_passive(spell) {
            return Some(spell.id);
        }
        let needs_rank_selection = (0..MAX_EFFECT_INDEX).any(|i| {
            let effect = spell.effect.get(i).copied().unwrap_or(0);
            let target_a = spell.implicit_target_a.get(i).copied().unwrap_or(0);
            ((effect == EFFECT_APPLY_AURA
                && (is_explicit_positive_target(target_a)
                    || is_area_effect_positive_target(target_a)))
                || effect == EFFECT_APPLY_AREA_AURA_PARTY)
                && is_positive_effect_index(spell, i)
        });
        // not required (rank check more slow so check it here)
        if !needs_rank_selection || self.spell_rank(spell.id) == 0 {
            return Some(spell.id);
        }
        // Check for lower rank of same spell if config is set to auto downrank
        if auto_downrank {
            let mut next = spell.id;
            while next != 0 {
                let candidate = self.spells.get(&next)?;
                // if found appropriate level
                if level + 10 >= candidate.spell_level {
                    return Some(candidate.id);
                }
                // one rank less then
                next = self.prev_spell_in_chain(next);
            }
        }
        // Recipient is too low level
        None
    }

    /// Whether two single-target spells count as "the same" single-target effect, so casting one on
    /// a new target should break the other off the caster's previous target (e.g. two ranks/flavors
    /// of Polymorph). upstream: `SpellMgr::IsSingleTargetSpells`.
    #[must_use]
    pub fn is_single_target_spells(&self, a: &SpellTemplate, b: &SpellTemplate) -> bool {
        if !is_single_target_spell(a) || !is_single_target_spell(b) {
            return false;
        }
        // Same spell.
        if a.id == b.id {
            return true;
        }
        // One is a rank of the other (shared first-in-chain).
        if self.first_spell_in_chain(a.id) == self.first_spell_in_chain(b.id) {
            return true;
        }
        // Spinoffs of the same class-family spell (e.g. Polymorph flavors).
        if a.family_name != SPELLFAMILY_GENERIC
            && b.family_name != SPELLFAMILY_GENERIC
            && a.family_flags != 0
            && b.family_flags != 0
        {
            return a.family_name == b.family_name && (a.family_flags & b.family_flags) != 0;
        }
        false
    }

    /// What learning `wrapper` actually teaches: the spell itself by default, overridden to an
    /// `EffectTriggerSpell[i]` only when that effect is a self-targeted `SPELL_EFFECT_LEARN_SPELL`
    /// (a trainer wrapper cast on the player to teach the real spell). This is the single
    /// representative the reference keeps for the trainer's fit/state checks; the *learning* itself
    /// must teach every trigger (see [`Self::wrapper_learned_spells`]).
    ///
    /// The override fires only for `EffectImplicitTargetA[i]` in `{TARGET_NONE, TARGET_UNIT_CASTER}`
    /// — a self-cast teach. Wrappers targeting the pet (Hunter pet-ability trainers,
    /// `TARGET_PET`) keep the wrapper as the learned spell, matching how the client recolors those
    /// rows off the wrapper itself. Iterating every effect and letting the last qualifying one win
    /// mirrors the reference's overwrite loop.
    ///
    /// upstream: `ObjectMgr::LoadTrainers` (the `learnedSpell` resolution) /
    /// `Player::GetTrainerSpellState`.
    #[must_use]
    pub fn learned_spell(&self, wrapper: u32) -> u32 {
        /// `SPELL_EFFECT_LEARN_SPELL`.
        const LEARN_SPELL: i32 = 36;
        let Some(template) = self.get(wrapper) else {
            return wrapper;
        };
        // Default: the specified spell teaches itself; override only on a self-targeted LEARN_SPELL.
        let mut learned = wrapper;
        for ((&effect, &trigger), &target) in template
            .effect
            .iter()
            .zip(&template.effect_trigger_spell)
            .zip(&template.implicit_target_a)
        {
            // Targets: 0 = TARGET_NONE, 1 = TARGET_UNIT_CASTER (a trainer teach cast on the player).
            if effect == LEARN_SPELL && trigger != 0 && target <= 1 {
                learned = trigger;
            }
        }
        learned
    }

    /// Every spell a trainer's `wrapper` teaches when bought — one per self-targeted
    /// `SPELL_EFFECT_LEARN_SPELL` effect, since the reference *casts* the wrapper and its handler
    /// runs for each effect index (e.g. Paladin Judgement teaches both `20271` and `21084`). Falls
    /// back to `[wrapper]` when the row is the ability itself, not a learn-wrapper.
    ///
    /// upstream: `WorldSession::HandleTrainerBuySpellOpcode` casting `trainer_spell->spell` →
    /// `Spell::EffectLearnSpell` per effect.
    #[must_use]
    pub fn wrapper_learned_spells(&self, wrapper: u32) -> Vec<u32> {
        /// `SPELL_EFFECT_LEARN_SPELL`.
        const LEARN_SPELL: i32 = 36;
        let Some(template) = self.get(wrapper) else {
            return vec![wrapper];
        };
        let taught: Vec<u32> = template
            .effect
            .iter()
            .zip(&template.effect_trigger_spell)
            .zip(&template.implicit_target_a)
            .filter_map(|((&effect, &trigger), &target)| {
                (effect == LEARN_SPELL && trigger != 0 && target <= 1).then_some(trigger)
            })
            .collect();
        if taught.is_empty() {
            vec![wrapper]
        } else {
            taught
        }
    }

    /// Number of loaded spells.
    #[must_use]
    pub fn len(&self) -> usize {
        self.spells.len()
    }

    /// Whether the store is empty (a load/data problem).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.spells.is_empty()
    }
}

/// Why a cast cannot start, mapped onto the client's failure reasons by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastFail {
    /// Not enough of the spell's power resource.
    NoPower,
    /// The global cooldown has not elapsed.
    NotReady,
    /// The target is beyond the spell's maximum range.
    OutOfRange,
    /// The spell needs a target and none was given/found.
    BadTargets,
}

/// What executing a spell's effects amounts to, before packet emission.
#[derive(Debug, Default, Clone, Copy)]
pub struct CastOutcome {
    /// Weapon-style damage (logged through the non-melee damage log, like all spell damage).
    pub weapon_damage: u32,
    /// School (magic) damage.
    pub school_damage: u32,
    /// Healing applied to the target.
    pub heal: u32,
    /// Power restored to the target.
    pub energize: u32,
    /// The power type an energize restores (`EffectMiscValue`: 0 mana, 1 rage, 3 energy). The apply
    /// no-ops when it does not match the target's pool, mirroring `GetMaxPower(power) == 0`.
    pub energize_power: i32,
    /// Combo points granted on the target.
    pub combo_points: u8,
}

/// The validated shape of a cast: its timing and resource cost.
#[derive(Debug, Clone, Copy)]
pub struct CastPlan {
    /// Cast time in milliseconds (`0` = instant).
    pub cast_ms: u32,
    /// Cost in the caster's active power resource, or in health for `POWER_HEALTH` spells.
    pub cost: u32,
    /// Whether [`Self::cost`] is paid from the caster's health rather than a power pool.
    /// upstream: `powerType == POWER_HEALTH`.
    pub pays_health: bool,
    /// Global cooldown this cast triggers, in milliseconds.
    pub gcd_ms: u32,
    /// Whether the spell replaces the next auto-attack swing (Heroic Strike, Raptor Strike).
    pub on_next_swing: bool,
}

/// `SPELL_AURA_MOD_POWER_COST_SCHOOL_PCT` — a percent modifier on the caster's power cost, summed
/// per school into `UNIT_FIELD_POWER_COST_MULTIPLIER`. Lucifron's Curse (19703) is the live 1.12
/// carrier (+100% on every school).
/// upstream: classic/src/game/Spells/SpellAuraDefines.h `SPELL_AURA_MOD_POWER_COST_SCHOOL_PCT`
const AURA_MOD_POWER_COST_SCHOOL_PCT: u32 = 72;

/// `SPELL_AURA_MOD_POWER_COST_SCHOOL` — a flat modifier on the caster's power cost, summed per
/// school into `UNIT_FIELD_POWER_COST_MODIFIER`. Every 1.12 carrier is a reduction (the Focus
/// enchants 5816-5929, Spell Focus 12854, Burst of Knowledge 15646, Insight 18820).
/// upstream: classic/src/game/Spells/SpellAuraDefines.h `SPELL_AURA_MOD_POWER_COST_SCHOOL`
const AURA_MOD_POWER_COST_SCHOOL: u32 = 73;

/// The school-mask bit the power-cost auras are keyed on: upstream takes
/// `GetFirstSchoolInMask(GetSpellSchoolMask(spellInfo))`, and in 1.12 a spell's mask is the single
/// bit `1 << School`, so the first school in it is `School` itself.
/// upstream: classic/src/game/Globals/SharedDefines.h `GetSchoolMask` / `GetFirstSchoolInMask`
fn power_cost_school_bit(spell: &SpellTemplate) -> u32 {
    1_u32 << spell.school
}

/// The resource a cast spends, before the caster's `SPELLMOD_COST` talents/auras (which the
/// world applies on the returned value) and before the percent cost auras
/// ([`power_cost_multiplied`], which the world applies after the spellmod — upstream's order).
///
/// `SPELL_ATTR_EX_USE_ALL_MANA` (Lay on Hands) drains the entire pool — all current health for a
/// health-typed spell, otherwise all current power. Otherwise the flat `manaCost` and the
/// `ManaCostPercentage` component ADD: percent is taken from create-health for health costs,
/// create-mana for mana, and the max pool for rage/energy. The caster's
/// `SPELL_AURA_MOD_POWER_COST_SCHOOL` (73) auras whose misc school mask covers the spell's school
/// then add their (normally negative) flat amount, exactly where upstream folds in
/// `UNIT_FIELD_POWER_COST_MODIFIER + school`.
///
/// upstream: `Spell::CalculatePowerCost`.
#[must_use]
pub fn power_cost(player: &Player, spell: &SpellTemplate, auras: &auras::AuraBook) -> u32 {
    power_cost_for(
        &CostPools {
            guid: player.guid,
            health: player.health,
            // The spell's own pool (a cat's energy, a bear's rage), not the class's.
            // upstream: `GetPower(Powers(spellInfo->powerType))` / `GetMaxPower(...)`.
            power: player.power_of(spell_power_id(spell)),
            create_health: player.base_health,
            create_mana: player.base_mana,
            max_power: player.max_power_of(spell_power_id(spell)),
        },
        spell,
        auras,
    )
}

/// The pools [`power_cost_for`] prices a spell against — the caster-independent half of
/// `Spell::CalculatePowerCost`, so a creature cast is priced by the same rules as a player's.
#[derive(Debug, Clone, Copy)]
pub struct CostPools {
    /// The caster (its school cost auras are read off the aura book).
    pub guid: shared::ObjectGuid,
    /// Current health (a `USE_ALL_MANA` health spell drains it all).
    pub health: u32,
    /// Current amount of the spell's power pool (a `USE_ALL_MANA` spell drains it all).
    pub power: u32,
    /// Create (base) health — the percent base of a health cost. upstream: `GetCreateHealth`.
    pub create_health: u32,
    /// Create (base) mana — the percent base of a mana cost. upstream: `GetCreateMana`.
    pub create_mana: u32,
    /// The maximum of the spell's power pool — the percent base of a rage/energy cost.
    /// upstream: `GetMaxPower`.
    pub max_power: u32,
}

/// [`power_cost`] for any caster, described by its [`CostPools`]. upstream:
/// `Spell::CalculatePowerCost`.
#[must_use]
pub fn power_cost_for(pools: &CostPools, spell: &SpellTemplate, auras: &auras::AuraBook) -> u32 {
    let pays_health = spell.power_type == POWER_HEALTH;
    if spell.attributes_ex & SPELL_ATTR_EX_USE_ALL_MANA != 0 {
        // upstream: the USE_ALL_MANA early return — full health for POWER_HEALTH, else full power.
        // It runs before any aura term is read, so a drain-all spell ignores both cost auras.
        // upstream: `return caster->GetPower(Powers(spellInfo->powerType))` — the spell's own pool.
        return if pays_health {
            pools.health
        } else {
            pools.power
        };
    }
    let percent = if spell.mana_cost_percent > 0 {
        // upstream: `GetCreateMana()` for mana, `GetMaxPower(Powers(spellInfo->powerType))` for the
        // other pools — the spell's own pool, not the class's.
        let base = if pays_health {
            pools.create_health
        } else if spell.power_type == 0 {
            pools.create_mana
        } else {
            pools.max_power
        };
        spell.mana_cost_percent * base / 100
    } else {
        0
    };
    // Flat mod from caster auras by spell school. upstream keeps the running cost signed and only
    // clamps at the very end; a flat aura big enough to drive it below zero can only ever reach
    // zero here, because everything the world adds afterwards (`SPELLMOD_COST`) is itself a
    // reduction and the trailing multiplier preserves the sign.
    let flat = auras.modifier_total_masked(
        pools.guid,
        AURA_MOD_POWER_COST_SCHOOL,
        power_cost_school_bit(spell),
    );
    let cost = i64::from(spell.mana_cost) + i64::from(percent) + i64::from(flat);
    u32::try_from(cost).unwrap_or(0)
}

/// Scales an already-spellmodded power cost by the caster's `SPELL_AURA_MOD_POWER_COST_SCHOOL_PCT`
/// (72) auras whose misc school mask covers the spell's school: the amounts sum into a single
/// percent (upstream accumulates them into one float field) and the cost becomes
/// `cost * (1 + sum/100)`, truncated and floored at zero.
///
/// This is deliberately a step of its own rather than part of [`power_cost`]: upstream applies
/// `SPELLMOD_COST` *between* the flat aura-73 term and this multiplier, and the flat cost-reduction
/// talents (Improved Sinister Strike, Ferocity, Improved Thunder Clap, …) make that ordering
/// observable — a cursed rogue pays `(45 − 5) × 2`, not `45 × 2 − 5`.
///
/// upstream: `Spell::CalculatePowerCost` (the trailing
/// `powerCost * (1.0f + UNIT_FIELD_POWER_COST_MULTIPLIER + school)`).
#[must_use]
pub fn power_cost_multiplied(
    cost: u32,
    player: &Player,
    spell: &SpellTemplate,
    auras: &auras::AuraBook,
) -> u32 {
    power_cost_multiplied_for(cost, player.guid, spell, auras)
}

/// [`power_cost_multiplied`] for any caster `guid`. upstream: `Spell::CalculatePowerCost`.
#[must_use]
pub fn power_cost_multiplied_for(
    cost: u32,
    guid: shared::ObjectGuid,
    spell: &SpellTemplate,
    auras: &auras::AuraBook,
) -> u32 {
    let percent = auras.modifier_total_masked(
        guid,
        AURA_MOD_POWER_COST_SCHOOL_PCT,
        power_cost_school_bit(spell),
    );
    if percent == 0 {
        return cost;
    }
    let scaled = f64::from(cost) * (1.0 + f64::from(percent) / 100.0);
    if scaled <= 0.0 {
        return 0;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "upstream truncates the float product back into an int32 power cost"
    )]
    let truncated = scaled as u32;
    truncated
}

/// `GetSpellRank(spellInfo) / 5` for the cast-time formula, from the caster's uncapped spell rank
/// (a player's class skill, `5 × level`; a creature's level): the rank is capped at the spell's
/// `maxLevel × 5` when it has one, then divided down.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetSpellRank` (:11876-11882) /
/// classic/src/game/Entities/Player.cpp `Player::GetSpellRank` (:5885-5897), read by
/// classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:142)
#[must_use]
pub fn cast_time_rank_level(spell: &SpellTemplate, spell_rank: u32) -> i32 {
    let capped = if spell.max_level > 0 {
        spell_rank.min(spell.max_level.saturating_mul(5))
    } else {
        spell_rank
    };
    i32::try_from(capped / 5).unwrap_or(i32::MAX)
}

/// Validates that `player` can start casting `spell` and prices it. `cost` is the final resource
/// cost — already reduced by the caster's `SPELLMOD_COST` talents/auras — so the affordability check
/// matches the reference, which prices the spell (`CalculatePowerCost` applies `SPELLMOD_COST`)
/// *before* `CheckPower`. Compute it with [`power_cost`] and the caller's spellmod pass.
///
/// Range is the caller's concern (it owns positions); everything intrinsic is checked here.
///
/// # Errors
/// Returns the failure the client should display.
pub fn plan(
    dbc: &Dbc,
    player: &Player,
    spell: &SpellTemplate,
    cost: u32,
) -> Result<CastPlan, CastFail> {
    // The spellbook check is the cast handler's, not ours: item-triggered casts (food, potions,
    // hearthstone) are legal without knowing the spell. upstream: `HandleCastSpellOpcode` checks
    // `HasActiveSpell`; `CastItemUseSpell` does not.
    // Whether the cost is paid from health rather than a power pool (Life Tap-style abilities).
    // upstream: Spell::CalculatePowerCost / TakePower (`powerType == POWER_HEALTH`).
    let pays_health = spell.power_type == POWER_HEALTH;
    // Health costs always come out of the caster's health pool; a power cost is checked against
    // the pool the SPELL names, whatever the caster's class — a druid in Cat Form pays Claw from its
    // energy, in Bear Form Maul from its rage. A pool the caster does not have reads 0.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckPower` (:6396-6399) —
    // `if (m_caster->GetPower(Powers(m_spellInfo->powerType)) < m_powerCost)`.
    if pays_health {
        if cost > 0 && player.health < cost {
            return Err(CastFail::NoPower);
        }
    } else if cost > 0 && player.power_of(spell_power_id(spell)) < cost {
        return Err(CastFail::NoPower);
    }
    // upstream: SPELL_ATTR_ON_NEXT_SWING(_NO_DAMAGE) — executed by the next auto-attack, off-GCD.
    let on_next_swing = is_next_melee_swing(spell);
    Ok(CastPlan {
        cast_ms: dbc.spell_cast_ms_at(
            spell.casting_time_index,
            cast_time_rank_level(spell, u32::from(player.level) * 5),
            i32::try_from(spell.base_level).unwrap_or(i32::MAX),
        ),
        cost,
        pays_health,
        gcd_ms: spell.start_recovery_time,
        on_next_swing,
    })
}

/// Whether the spell is queued onto the caster's next auto-attack swing rather than cast outright
/// — either of the two independent "on next swing" attribute bits, which 280 of the 22,374 1.12
/// `spell_template` rows carry (Heroic Strike, Cleave, Maul, Raptor Strike, Slam …).
///
/// Two consumers, and they want it for different reasons. The cast plan uses it to take the swing
/// off the global cooldown; `MapState::spell_min_max_range` uses it to bypass the range band
/// entirely — a next-swing ability is *queued*, not delivered, so the reference refuses to reject
/// it for distance and hands back a flat 100-yard maximum. Both are the same predicate, and they
/// must stay the same predicate: 279 of the 280 sit on `SpellRange.dbc` index 2, so a divergence
/// would show up as melee abilities that queue but cannot be queued from out of range.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsNextMeleeSwingSpell` (:182-185) over
/// classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE` (:32, `0x4`) and
/// `SPELL_ATTR_ON_NEXT_SWING` (:40, `0x400`)
#[must_use]
pub fn is_next_melee_swing(spell: &SpellTemplate) -> bool {
    /// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE` (:32).
    const SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE: u32 = 0x0000_0004;
    /// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_ON_NEXT_SWING` (:40).
    const SPELL_ATTR_ON_NEXT_SWING: u32 = 0x0000_0400;
    spell.attributes & (SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE | SPELL_ATTR_ON_NEXT_SWING) != 0
}

/// Whether any of the spell's effects damage a target (it needs a hostile-capable unit target).
#[must_use]
pub fn is_offensive(spell: &SpellTemplate) -> bool {
    spell.effect.iter().any(|&effect| {
        matches!(
            effect,
            EFFECT_SCHOOL_DAMAGE
                | EFFECT_WEAPON_DAMAGE_NOSCHOOL
                | EFFECT_WEAPON_PERCENT_DAMAGE
                | EFFECT_WEAPON_DAMAGE
                | EFFECT_NORMALIZED_WEAPON_DMG
        )
    })
}

/// The `filter` column of `SpellTargetInfoTable`, classifying each implicit target as helpful,
/// harmful, neutral, or script (everything else — locations, gameobjects, party/group/unknown —
/// is `OTHER`). upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable`.
#[rustfmt::skip]
const TARGET_FILTER: [u8; 64] = [
    /* 0*/ 0, 1, 2, 1, 3, 1, 2, 4, 4, 0,
    /*10*/ 0, 3, 3, 2, 1, 2, 2, 4, 0, 0,
    /*20*/ 0, 1, 0, 3, 2, 3, 3, 1, 2, 1,
    /*30*/ 1, 1, 0, 0, 0, 0, 2, 0, 4, 0,
    /*40*/ 4, 0, 0, 0, 0, 1, 4, 0, 0, 0,
    /*50*/ 0, 4, 4, 0, 2, 0, 0, 0, 0, 1,
    /*60*/ 4, 0, 0, 0,
];
const FILTER_HELPFUL: u8 = 1;
const FILTER_HARMFUL: u8 = 2;
const FILTER_SCRIPT: u8 = 4;
/// `SPELL_ATTR_PASSIVE` (bit 6) and `SPELL_ATTR_AURA_IS_DEBUFF` (bit 26), both in the first
/// `Attributes` word. upstream: classic/src/game/Spells/SpellDefines.h.
const SPELL_ATTR_PASSIVE: u32 = 0x0000_0040;
const SPELL_ATTR_AURA_IS_DEBUFF: u32 = 0x0400_0000;

fn target_filter(target: u32) -> u8 {
    usize::try_from(target)
        .ok()
        .and_then(|t| TARGET_FILTER.get(t))
        .copied()
        .unwrap_or(0)
}

/// Whether an implicit target's `filter` is `TARGET_SCRIPT` (its targets come from
/// `spell_script_target`, not from relations). upstream: classic/src/game/Spells/SpellTargets.cpp
/// `SpellTargetInfoTable` (`filter` column).
#[must_use]
pub fn is_script_target(target: u32) -> bool {
    target_filter(target) == FILTER_SCRIPT
}

/// Whether an implicit target's `type` is `TARGET_TYPE_UNIT` or `TARGET_TYPE_PLAYER` — a target
/// that resolves to a unit rather than a location, gameobject, lock or nothing.
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable` (`type` column).
#[must_use]
pub fn is_unit_target_type(target: u32) -> bool {
    matches!(
        target,
        1..=8 | 11..=16 | 20 | 21 | 24 | 25 | 27..=31 | 33..=38 | 45 | 54 | 56..=62
    )
}

/// Whether an effect's `requiredTarget` is one whose implicit type never reaches
/// `Spell::FillUnitTargets`, so any units its target modes enumerate are thrown away: the
/// `TARGET_TYPE_UNKNOWN` / `_NONE` / `_LOCATION_DEST` / `_SPECIAL_DEST` / `_LOCK` / `_ITEM` /
/// `_GAMEOBJECT` rows of upstream's effect table. `SPECIAL_DEST` (the persistent area aura) does
/// pass its units on, but as `executionless` targets with their effect bit cleared, so the effect
/// never runs on them either.
///
/// The `TARGET_TYPE_DYNAMIC` effects (`DUMMY`, `TRIGGER_SPELL`, `SCRIPT_EFFECT`, …) are not here:
/// paired with a unit-typed target mode their implicit type resolves to `TARGET_TYPE_UNIT` (or
/// `_UNIT_DEST`), and they consume units like any unit effect.
///
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellEffectInfoTable` (`requiredTarget`
/// column) over `SpellTargetMgr::Initialize` and classic/src/game/Spells/Spell.cpp
/// `Spell::FillTargetMap` (:604-628) and `Spell::AddUnitTarget` (`executionlessMask`, :902-957)
#[must_use]
pub fn effect_discards_unit_targets(effect: i32) -> bool {
    matches!(
        effect_required_target(effect),
        EffectTargetType::Unknown
            | EffectTargetType::None
            | EffectTargetType::SpecialDest
            | EffectTargetType::LocationDest
            | EffectTargetType::Lock
            | EffectTargetType::Item
            | EffectTargetType::GameObject
    )
}

/// The `requiredTarget` column of upstream's `SpellEffectInfoTable`: the implicit target type an
/// effect kind demands, or `Dynamic`/`DynamicAny` when its target modes decide.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTargetImplicitType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectTargetType {
    /// `TARGET_TYPE_UNKNOWN`: no arm of `FillTargetMap`'s type switch, so no target of its own.
    Unknown,
    /// `TARGET_TYPE_NONE`: targetless.
    None,
    /// `TARGET_TYPE_LOCATION_DEST`.
    LocationDest,
    /// `TARGET_TYPE_GAMEOBJECT`.
    GameObject,
    /// `TARGET_TYPE_UNIT`.
    Unit,
    /// `TARGET_TYPE_CORPSE` (it falls through to the unit arm).
    Corpse,
    /// `TARGET_TYPE_LOCK`.
    Lock,
    /// `TARGET_TYPE_ITEM`.
    Item,
    /// `TARGET_TYPE_UNIT_DEST`.
    UnitDest,
    /// `TARGET_TYPE_DYNAMIC`: resolved from the target modes.
    Dynamic,
    /// `TARGET_TYPE_DYNAMIC_ANY`: resolved from the target modes, never targetless.
    DynamicAny,
    /// `TARGET_TYPE_SPECIAL_DEST`: the persistent area aura.
    SpecialDest,
    /// `TARGET_TYPE_SPECIAL_UNIT`: the area auras.
    SpecialUnit,
}

/// An effect kind's `requiredTarget`.
/// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellEffectInfoTable` (:99-228)
#[must_use]
pub fn effect_required_target(effect: i32) -> EffectTargetType {
    match effect {
        0 | 4 | 12..=15 | 44 | 48 | 49 | 51 | 52 | 65 | 66 | 91 | 122 => EffectTargetType::Unknown,
        7 | 20..=23 | 25 | 26 | 37 | 39 | 60 | 78 | 84 | 94 | 110 | 118 => EffectTargetType::None,
        27 => EffectTargetType::SpecialDest,
        28 | 41 | 42 | 50 | 56 | 72..=74 | 76 | 81 | 87..=90 | 93 | 97 | 104..=107 | 109 | 112 => {
            EffectTargetType::LocationDest
        }
        33 | 59 => EffectTargetType::Lock,
        53 | 54 | 99 | 101 | 127 => EffectTargetType::Item,
        86 => EffectTargetType::GameObject,
        18 | 113 | 116 => EffectTargetType::Corpse,
        5 | 29 | 69 | 70 | 83 => EffectTargetType::UnitDest,
        3 | 64 | 77 => EffectTargetType::Dynamic,
        32 => EffectTargetType::DynamicAny,
        35 | 119 | 128 | 129 => EffectTargetType::SpecialUnit,
        _ => EffectTargetType::Unit,
    }
}

/// Whether an effect kind is bound to `Spell::EffectUnused` in upstream's handler table: a kind
/// left over from before 1.2.1 (or never used) whose handler does nothing at all.
///
/// Every `TARGET_TYPE_UNKNOWN` kind except `SKILL_STEP` (44) and the empty slot is one of these, so
/// [`split_effects_by_caster_target`] dropping their own unit lists loses no behaviour: the only
/// ones the 1.12 data folds onto a unit (zzOLDCritical Shot 1492's `GUARANTEE_HIT`, Silithyst Cap
/// Reward 31247's `SPELL_EFFECT_122`) run this empty handler there too. `THREAT_ALL` (91) has no
/// other route either: its two spells (zzOLDBrainwash 8127/8194) are bound to no script.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `SpellEffects[]` (:56-188) +
/// `Spell::EffectUnused` (:200)
#[must_use]
pub fn effect_is_unused(effect: i32) -> bool {
    matches!(
        effect,
        // PORTAL_TELEPORT, PORTAL, RITUAL_BASE, RITUAL_SPECIALIZE, RITUAL_ACTIVATE_PORTAL.
        4 | 12..=15
            // STEALTH, DETECT, FORCE_CRITICAL_HIT, GUARANTEE_HIT.
            | 48 | 49 | 51 | 52
            // HEALTH_FUNNEL, POWER_FUNNEL, ATTACK, CREATE_HOUSE, THREAT_ALL, SUMMON_PHANTASM.
            | 65 | 66 | 78 | 81 | 91 | 93
            // SPELL_EFFECT_122, and 126..=129 (the later expansions' steal/prospect/area auras).
            | 122 | 126..=129
    )
}

/// The effect slots whose `requiredTarget` is `TARGET_TYPE_SPECIAL_DEST` — in 1.12 exactly the
/// `SPELL_EFFECT_PERSISTENT_AREA_AURA` slots. Such an effect runs ONCE per cast, at the cast's
/// destination; the units its target modes sweep up still join the cast's target list, but with
/// this bit cleared (`executionless`), so the effect never runs on them.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (`executionlessMask`,
/// :902-906) over classic/src/game/Spells/SpellTargets.cpp `SpellEffectInfoTable` (:128)
#[must_use]
pub fn executionless_effect_mask(spell: &SpellTemplate) -> u8 {
    /// `SPELL_EFFECT_PERSISTENT_AREA_AURA`, the one `TARGET_TYPE_SPECIAL_DEST` effect.
    const PERSISTENT_AREA_AURA: i32 = 27;
    spell
        .effect
        .iter()
        .enumerate()
        .filter(|&(_, &effect)| effect == PERSISTENT_AREA_AURA)
        .fold(0_u8, |mask, (slot, _)| mask | (1_u8 << slot))
}

/// The live effect slots of `spell` whose resolved implicit type is `TARGET_TYPE_NONE` or
/// `TARGET_TYPE_LOCATION_DEST`: they gather no unit at all, and run ONCE per cast with no unit
/// target — the `NONE` ones at once (`m_targetlessMask`), the `LOCATION_DEST` ones at the cast's
/// destination (`AddDestExecution`). In the 1.12 data these are the summons, the `TRIGGER_SPELL`,
/// `DUMMY` and `SCRIPT_EFFECT` slots that name no unit mode (Breath 17086's trigger), and the
/// effects whose handler works on the caster alone (`SELF_RESURRECT`, `STUCK`, …).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:600-609, the
/// `TARGET_TYPE_NONE` and `TARGET_TYPE_LOCATION_DEST` arms) over
/// classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:262-312)
#[must_use]
pub fn targetless_effect_mask(spell: &SpellTemplate) -> u8 {
    effect_type_mask(spell, |kind| {
        matches!(
            kind,
            EffectTargetType::None | EffectTargetType::LocationDest
        )
    })
}

/// The live effect slots of `spell` that `Spell::AddDestExecution` runs at the cast's destination:
/// the `TARGET_TYPE_LOCATION_DEST` ones and the persistent area aura's `TARGET_TYPE_SPECIAL_DEST`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:604-608)
#[must_use]
pub fn dest_effect_mask(spell: &SpellTemplate) -> u8 {
    effect_type_mask(spell, |kind| {
        matches!(
            kind,
            EffectTargetType::LocationDest | EffectTargetType::SpecialDest
        )
    })
}

/// The live effect slots of `spell` that run on a gameobject, lock or item target rather than on
/// any unit: the `TARGET_TYPE_GAMEOBJECT` / `_LOCK` / `_ITEM` ones, which `FillTargetMap` hands to
/// `AddGOTarget` / `AddItemTarget` and never to `FillUnitTargets`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:631-681)
#[must_use]
pub fn object_effect_mask(spell: &SpellTemplate) -> u8 {
    effect_type_mask(spell, |kind| {
        matches!(
            kind,
            EffectTargetType::GameObject | EffectTargetType::Lock | EffectTargetType::Item
        )
    })
}

/// The [`object_effect_mask`] slots of resolved implicit type `TARGET_TYPE_ITEM`.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:632-637)
#[must_use]
pub fn item_effect_mask(spell: &SpellTemplate) -> u8 {
    effect_type_mask(spell, |kind| kind == EffectTargetType::Item)
}

/// The [`object_effect_mask`] slots of resolved implicit type `TARGET_TYPE_LOCK`, which take the
/// cast's item target when it has one and fall through to its gameobject targets.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:631-638)
#[must_use]
pub fn lock_effect_mask(spell: &SpellTemplate) -> u8 {
    effect_type_mask(spell, |kind| kind == EffectTargetType::Lock)
}

/// The live effect slots of `spell` whose resolved implicit type `wanted` admits.
fn effect_type_mask(spell: &SpellTemplate, wanted: impl Fn(EffectTargetType) -> bool) -> u8 {
    (0..MAX_EFFECT_INDEX)
        .filter(|&index| {
            spell.effect.get(index).copied().unwrap_or(0) != 0
                && wanted(effect_implicit_type(spell, index))
        })
        .fold(0_u8, |mask, index| mask | (1_u8 << index))
}

/// [`split_effects_by_caster_target`] over the effects that can land on a UNIT: the
/// [`executionless_effect_mask`] slots are cleared from both halves, since every unit the cast
/// lists carries them cleared, and so are the [`targetless_effect_mask`] slots, which no unit
/// carries at all. (The hit roll still sees the executionless ones: upstream rolls
/// `SpellHitResult` on the full mask before it clears the executionless bits.)
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:921-927, :953-957) +
/// `Spell::FillTargetMap` (:600-609)
#[must_use]
pub fn split_landing_effects(spell: &SpellTemplate, script_targets: &[ScriptTarget]) -> (u8, u8) {
    let (caster_mask, target_mask) = split_effects_by_caster_target(spell, script_targets);
    let unit_less = executionless_effect_mask(spell) | targetless_effect_mask(spell);
    (caster_mask & !unit_less, target_mask & !unit_less)
}

/// Whether a spell is positive (a buff) — negative if ANY effect is negative, mirroring the
/// classic `SpellMgr::IsPositiveSpell`. Drives the aura buff/debuff slot range, the client
/// cancelable bit, and dispel/duel-strip polarity. Evaluated statically (no caster/target), so the
/// neutral target mode and trigger-spell effects take their default-positive branch.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsPositiveSpell` / `IsPositiveEffect` /
/// `IsPositiveEffectTargetMode`.
#[must_use]
pub fn is_positive_spell(spell: &SpellTemplate) -> bool {
    (0..spell.effect.len())
        .filter(|&i| spell.effect.get(i).copied().unwrap_or(0) != 0)
        .all(|i| is_positive_effect(spell, i))
}

/// Whether an applied aura holder is positive — the buff/debuff row the client shows it in.
///
/// This is deliberately NOT [`is_positive_spell`]: a holder's polarity is decided per aura effect,
/// over only the effects that actually became auras, so a non-aura effect aimed at someone else
/// cannot drag the buff into the debuff row. Slice and Dice is the case in point — a dummy on the
/// victim (`TARGET_UNIT_ENEMY`) plus the haste aura on the rogue (`TARGET_UNIT_CASTER`) — where the
/// spell-wide rule sees the enemy-targeted dummy and calls the whole thing negative.
///
/// Upstream builds one `Aura` per aura effect, each taking
/// `m_positive = IsPositiveAuraEffect(spellproto, m_effIndex, …)` (SpellAuras.cpp:268), and
/// `SpellAuraHolder::IsPositive()` ANDs them (SpellAuras.cpp:5846). This port keeps one holder per
/// spell, so the AND runs here over the same per-effect rule.
///
/// upstream: `SpellMgr::IsPositiveAuraEffect` (SpellMgr.h:1214) — an aura-apply effect whose OWN
/// implicit targets are not hostile, absent `SPELL_ATTR_AURA_IS_DEBUFF` and the enemy area-aura
/// effect.
#[must_use]
pub fn is_positive_aura_holder(spell: &SpellTemplate) -> bool {
    const EFFECT_APPLY_AREA_AURA_ENEMY: i32 = 129;
    if spell.attributes & SPELL_ATTR_AURA_IS_DEBUFF != 0 {
        return false;
    }
    let mut saw_aura = false;
    for index in 0..spell.effect.len() {
        let effect = spell.effect.get(index).copied().unwrap_or(0);
        if !AURA_APPLY_EFFECTS.contains(&effect) {
            continue;
        }
        saw_aura = true;
        if effect == EFFECT_APPLY_AREA_AURA_ENEMY {
            return false;
        }
        // Only THIS effect's own targets count — upstream `IsEffectTargetNegative(A[i], B[i])`.
        let a = spell.implicit_target_a.get(index).copied().unwrap_or(0);
        let b = spell.implicit_target_b.get(index).copied().unwrap_or(0);
        if target_filter(a) == FILTER_HARMFUL || target_filter(b) == FILTER_HARMFUL {
            return false;
        }
    }
    // A spell with no aura-apply effect never forms a holder; fall back to the spell-wide rule so
    // callers that ask anyway (a bare proc-trigger row) keep their previous answer.
    if saw_aura {
        true
    } else {
        is_positive_spell(spell)
    }
}

/// Whether one applied aura EFFECT is positive — `Aura::IsPositive()`, the polarity a single aura
/// carries (an effect-immunity buff's cancel arm, the transform walk of `RestoreDisplayId`): an
/// aura-apply effect whose own implicit targets are not hostile, absent
/// `SPELL_ATTR_AURA_IS_DEBUFF` and the enemy area-aura effect. Unlike [`is_positive_effect_index`]
/// it reads the debuff flag and ignores triggered spells.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsPositiveAuraEffect` (:1212-1216), stored as
/// `Aura::m_positive` (classic/src/game/Spells/SpellAuras.cpp:268)
#[must_use]
pub fn is_positive_aura_effect(spell: &SpellTemplate, i: usize) -> bool {
    const EFFECT_APPLY_AREA_AURA_ENEMY: i32 = 129;
    let effect = spell.effect.get(i).copied().unwrap_or(0);
    let a = spell.implicit_target_a.get(i).copied().unwrap_or(0);
    let b = spell.implicit_target_b.get(i).copied().unwrap_or(0);
    AURA_APPLY_EFFECTS.contains(&effect)
        && target_filter(a) != FILTER_HARMFUL
        && target_filter(b) != FILTER_HARMFUL
        && spell.attributes & SPELL_ATTR_AURA_IS_DEBUFF == 0
        && effect != EFFECT_APPLY_AREA_AURA_ENEMY
}

/// Whether a single effect slot is positive (a buff) on its own — the per-effect polarity a
/// persistent-area dynobject reads to pick its target filter (`m_positive`). A persistent-area
/// damage effect (Blizzard, Rain of Fire) is negative; a ground buff (a friendly Tranquility-style
/// field) is positive. upstream: `SpellMgr::IsPositiveEffect(spellProto, effIndex)`.
#[must_use]
pub fn is_positive_effect_index(spell: &SpellTemplate, i: usize) -> bool {
    is_positive_effect(spell, i)
}

/// Runtime `IsPositiveEffectMask(entry, effectMask, caster, target)`: whether every present effect
/// in `mask` is positive TOWARD this target. It differs from the static [`is_positive_spell`] in
/// two places, both upstream's: a NEUTRAL unit target mode (`TARGET_UNIT_NEAR_CASTER` 4,
/// `TARGET_UNIT` 25) is negative when `hostile` — the caster is not the target and
/// `CanAttackSpell`s it — and a trigger effect peeks at its child (looked up through `lookup`)
/// with that same caster/target pair rather than with the load-time static verdict.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsPositiveEffectMask` (:1270) →
/// `IsPositiveEffect` (:1156) → `IsPositiveEffectTargetMode` (:1109) →
/// `IsNeutralEffectTargetPositive` (:1092)
#[must_use]
pub fn is_positive_effect_mask_toward<'s>(
    spell: &SpellTemplate,
    mask: u8,
    lookup: &dyn Fn(u32) -> Option<&'s SpellTemplate>,
    hostile: bool,
) -> bool {
    (0..spell.effect.len()).all(|i| {
        spell.effect.get(i).copied().unwrap_or(0) == 0
            || mask & (1 << i) == 0
            || effect_kind_polarity(spell, i)
                .unwrap_or_else(|| target_mode_positive_toward(spell, i, lookup, hostile, false))
    })
}

/// `IsPositiveEffectTargetMode` with a caster/target pair: the trigger peek is one layer deep
/// (`recursive`), and a neutral unit target resolves by `hostile`.
fn target_mode_positive_toward<'s>(
    spell: &SpellTemplate,
    i: usize,
    lookup: &dyn Fn(u32) -> Option<&'s SpellTemplate>,
    hostile: bool,
    recursive: bool,
) -> bool {
    if is_effect_trigger_spell(spell, i) {
        let child_id = spell.effect_trigger_spell.get(i).copied().unwrap_or(0);
        if !recursive
            && child_id != 0
            && child_id != spell.id
            && let Some(child) = lookup(child_id)
            && (0..child.effect.len())
                .any(|j| !target_mode_positive_toward(child, j, lookup, hostile, true))
        {
            return false;
        }
        return true;
    }
    direct_target_mode_positive(spell, i, hostile)
}

/// The effect-kind exceptions `IsPositiveEffect` answers before it looks at target modes, or
/// `None` when the target modes decide.
fn effect_kind_polarity(spell: &SpellTemplate, i: usize) -> Option<bool> {
    const EFFECT_DUMMY: i32 = 3;
    const EFFECT_APPLY_AURA: i32 = 6;
    const EFFECT_QUEST_COMPLETE: i32 = 16;
    const EFFECT_CREATE_ITEM: i32 = 24;
    const EFFECT_SUMMON_CHANGE_ITEM: i32 = 34;
    const EFFECT_SEND_TAXI: i32 = 123;
    const EFFECT_APPLY_AREA_AURA_FRIEND: i32 = 128;
    const EFFECT_APPLY_AREA_AURA_ENEMY: i32 = 129;
    const AURA_DUMMY: u32 = 4;
    let effect = spell.effect.get(i).copied().unwrap_or(0);
    match effect {
        // NPC-friendly effects whose neutral target modes would otherwise misclassify them.
        EFFECT_SEND_TAXI
        | EFFECT_QUEST_COMPLETE
        | EFFECT_TELEPORT_UNITS
        | EFFECT_CREATE_ITEM
        | EFFECT_SUMMON_CHANGE_ITEM => Some(true),
        EFFECT_APPLY_AREA_AURA_ENEMY => Some(false),
        // Kodo Kombobulator's dummy is explicitly positive.
        EFFECT_DUMMY if spell.id == 18153 => Some(true),
        // No `SPELL_ATTR_AURA_IS_DEBUFF` arm here: upstream reads that flag only in
        // `IsPositiveAuraEffect` (the holder polarity, [`is_positive_aura_holder`]), so a
        // debuff-flagged aura on a neutral target (Weakened Soul, Forbearance) is a POSITIVE spell.
        // net-o-matic's dummy aura is explicitly negative.
        EFFECT_APPLY_AURA | EFFECT_APPLY_AREA_AURA_FRIEND
            if spell.apply_aura.get(i).copied().unwrap_or(0) == AURA_DUMMY && spell.id == 13139 =>
        {
            Some(false)
        }
        _ => None,
    }
}

fn is_positive_effect(spell: &SpellTemplate, i: usize) -> bool {
    effect_kind_polarity(spell, i).unwrap_or_else(|| is_positive_effect_target_mode(spell, i))
}

fn is_positive_effect_target_mode(spell: &SpellTemplate, i: usize) -> bool {
    // A trigger effect is judged by the spell it triggers (resolved by the store at load); its own
    // target modes are ignored. upstream: `IsPositiveEffectTargetMode` — "For trigger effects target
    // modes are inconsistent … ignore them completely".
    if is_effect_trigger_spell(spell, i) {
        return !spell.triggered_negative.get(i).copied().unwrap_or(false);
    }
    target_mode_positive(spell, i)
}

/// Whether effect slot `i` is `SPELL_EFFECT_TRIGGER_MISSILE` (32) or `SPELL_EFFECT_TRIGGER_SPELL`
/// (64). upstream: classic/src/game/Spells/SpellMgr.h `IsSpellEffectTriggerSpell`.
fn is_effect_trigger_spell(spell: &SpellTemplate, i: usize) -> bool {
    const EFFECT_TRIGGER_MISSILE: i32 = 32;
    const EFFECT_TRIGGER_SPELL: i32 = 64;
    matches!(
        spell.effect.get(i).copied().unwrap_or(0),
        EFFECT_TRIGGER_MISSILE | EFFECT_TRIGGER_SPELL
    )
}

/// Fills every template's [`SpellTemplate::triggered_negative`]: a trigger slot naming another
/// spell the store holds is negative when any effect of that child has a negative target mode —
/// the child's own trigger slots count positive (upstream peeks one layer only).
/// upstream: classic/src/game/Spells/SpellMgr.h `IsPositiveEffectTargetMode` (`recursive`).
fn resolve_triggered_positivity(spells: &mut HashMap<u32, SpellTemplate>) {
    let resolved: Vec<(u32, [bool; 3])> = spells
        .values()
        .map(|spell| {
            let mut negative = [false; 3];
            for (i, slot) in negative.iter_mut().enumerate() {
                if !is_effect_trigger_spell(spell, i) {
                    continue;
                }
                let child_id = spell.effect_trigger_spell.get(i).copied().unwrap_or(0);
                if child_id == 0 || child_id == spell.id {
                    continue;
                }
                if let Some(child) = spells.get(&child_id) {
                    *slot = (0..3).any(|j| {
                        !is_effect_trigger_spell(child, j) && !target_mode_positive(child, j)
                    });
                }
            }
            (spell.id, negative)
        })
        .collect();
    for (id, negative) in resolved {
        if let Some(spell) = spells.get_mut(&id) {
            spell.triggered_negative = negative;
        }
    }
}

/// The target-mode half of `IsPositiveEffectTargetMode`, below its trigger peek: positive on no
/// target, a helpful or a script target; negative on a harmful one (unless the spell is passive);
/// a neutral or unhandled target resolves positive without a runtime caster/target.
fn target_mode_positive(spell: &SpellTemplate, i: usize) -> bool {
    direct_target_mode_positive(spell, i, false)
}

/// The non-trigger half of `IsPositiveEffectTargetMode`. A neutral target is positive unless it
/// is a unit-typed one (`TARGET_UNIT_NEAR_CASTER` 4, `TARGET_UNIT` 25 — the only neutral
/// `TARGET_TYPE_UNIT` rows) aimed at a unit the caster may attack (`hostile`); the
/// `TARGET_TYPE_PLAYER` neutral rows are positive however they are aimed.
/// upstream: `IsPositiveEffectTargetMode` + `IsNeutralEffectTargetPositive`.
fn direct_target_mode_positive(spell: &SpellTemplate, i: usize, hostile: bool) -> bool {
    /// `FILTER_NEUTRAL` (`TARGET_NEUTRAL`). upstream: SpellTargets.h.
    const FILTER_NEUTRAL: u8 = 3;
    /// The neutral `TARGET_TYPE_UNIT` rows. upstream: SpellTargets.cpp `SpellTargetInfoTable`.
    const NEUTRAL_UNIT_TARGETS: [u32; 2] = [4, 25];
    let a = spell.implicit_target_a.get(i).copied().unwrap_or(0);
    let b = spell.implicit_target_b.get(i).copied().unwrap_or(0);
    let positive = target_filter(a) == FILTER_HELPFUL || target_filter(b) == FILTER_HELPFUL;
    let script = target_filter(a) == FILTER_SCRIPT || target_filter(b) == FILTER_SCRIPT;
    if (a == 0 && b == 0) || positive || script {
        return true;
    }
    if target_filter(a) == FILTER_HARMFUL || target_filter(b) == FILTER_HARMFUL {
        // A harmful-target effect is negative — except a passive aura, which the reference keeps
        // positive so cleanses/ice-block don't strip passive talents.
        return spell.attributes & SPELL_ATTR_PASSIVE != 0;
    }
    if target_filter(a) == FILTER_NEUTRAL || target_filter(b) == FILTER_NEUTRAL {
        let target = if b != 0 { b } else { a };
        return !(hostile && NEUTRAL_UNIT_TARGETS.contains(&target));
    }
    // An unhandled target is positive ("we have unhandled target. Gotta say something about it").
    true
}

/// Low-level spells benefit less from spell power: a spell below level 20 keeps only
/// `1 - (20 - spellLevel)·0.0375` of the coefficient bonus.
///
/// upstream: `Unit::CalculateLevelPenalty`.
#[must_use]
#[expect(clippy::cast_precision_loss, reason = "spell levels are 1..=60")]
pub fn level_penalty(spell: &SpellTemplate) -> f32 {
    if spell.spell_level > 0 && spell.spell_level < 20 {
        1.0 - (20.0 - spell.spell_level as f32) * 0.0375
    } else {
        1.0
    }
}

/// Whether every effect `spell` carries applies an aura (`SPELL_EFFECT_APPLY_AURA`,
/// `PERSISTENT_AREA_AURA`, `APPLY_AREA_AURA_PARTY`, `APPLY_AREA_AURA_PET`), and it carries at
/// least one — `IsAuraApplyEffects` over the whole effect mask.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsAuraApplyEffect` / `IsAuraApplyEffects`
/// (:77-109)
#[must_use]
pub fn is_aura_apply_effects(spell: &SpellTemplate) -> bool {
    /// `SPELL_EFFECT_APPLY_AURA` / `PERSISTENT_AREA_AURA` / `APPLY_AREA_AURA_PARTY` /
    /// `APPLY_AREA_AURA_PET`. upstream: SharedDefines.h.
    const AURA_APPLY_EFFECTS: [i32; 4] = [6, 27, 35, 119];
    let mut present = spell
        .effect
        .iter()
        .filter(|&&effect| effect != 0)
        .peekable();
    present.peek().is_some() && present.all(|effect| AURA_APPLY_EFFECTS.contains(effect))
}

/// Evaluates the spell's three effect slots into a [`CastOutcome`].
///
/// `weapon_roll` is the caster's current weapon damage roll (with attack power), used by the
/// weapon-damage effects; `combo` is the caster's combo points on the target (finisher scaling).
/// `weapon_effect_mod` is the caster's `SPELLMOD_ALL_EFFECTS` fold (and a creature's level
/// scaling), applied to each weapon-damage effect's OWN value (its flat bonus points, or its
/// weapon percent), given the effect's slot — never to the weapon roll — as upstream folds it into
/// the effect value inside `CalculateSpellEffectValue`. The school,
/// heal and energize values are folded by the caller.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectWeaponDmg` (:3493-3518,
/// `damagePerEffect[j]`) over classic/src/game/Entities/Object.cpp
/// `WorldObject::CalculateSpellEffectValue` (:2973)
// Weapon-effect folding mixes small integer rolls; the casts stay inside integer-exact range.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "weapon damage values are small, non-negative rolls"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "the landing's inputs: spell, weapon roll, combo, rank level, weapon pct, effect mask, the caster's effect-value fold and the rng"
)]
pub fn execute(
    spell: &SpellTemplate,
    weapon_roll: u32,
    combo: u8,
    caster_level: u32,
    weapon_total_pct: f32,
    effect_mask: u8,
    weapon_effect_mod: &dyn Fn(usize, i32) -> i32,
    rng: &mut impl Rng,
) -> CastOutcome {
    let mut outcome = CastOutcome::default();
    // Weapon-damage effects fold into a single result across all slots: flat slots accumulate into
    // `fixed_bonus`, and a percent slot both scales the weapon roll AND multiplies the accumulated
    // flat into itself. upstream: `Spell::EffectWeaponDamage`.
    //
    // Ambush (rogue family flag 0x200) sets a `customBonusDamagePercentMod` of 250%: its flat bonus
    // scales by 2.5 instead of by the weapon percent.
    let custom_bonus_pct =
        spell.family_name == SPELLFAMILY_ROGUE && spell.family_flags & 0x0000_0200 != 0;
    let mut fixed_bonus = 0_i32;
    let mut weapon_pct = 1.0_f32;
    let mut has_weapon_effect = false;
    let mut noschool_weapon = false;
    for (i, &effect) in spell.effect.iter().enumerate() {
        // Effects outside the mask belong to another unit (a caster-targeted heal on a cast aimed at
        // an enemy) or were immuned out per effect, and contribute nothing here.
        // upstream: `Spell::DoAllEffectOnTarget` runs `HandleEffects` only for the target's
        // `effectHitMask`.
        if effect_mask & (1 << i) == 0 {
            continue;
        }
        let value = effect_value(spell, i, combo, caster_level, rng);
        match effect {
            // Direct damage/heal/energize are positive magnitudes; a (theoretical) negative roll
            // floors to 0 as it did when `effect_value` itself returned `u32`.
            // A health leech deals its magnitude as ordinary direct spell damage; the caster's
            // heal-back rides the damage actually dealt and is applied by the world after the hit.
            // upstream: `Spell::EffectHealthLeech` → `Unit::SpellNonMeleeDamageLog`.
            EFFECT_SCHOOL_DAMAGE | EFFECT_HEALTH_LEECH => {
                outcome.school_damage += value.max(0).cast_unsigned();
            }
            EFFECT_HEAL | EFFECT_HEAL_MECHANICAL => outcome.heal += value.max(0).cast_unsigned(),
            EFFECT_WEAPON_DAMAGE | EFFECT_WEAPON_DAMAGE_NOSCHOOL | EFFECT_NORMALIZED_WEAPON_DMG => {
                fixed_bonus += weapon_effect_mod(i, value);
                has_weapon_effect = true;
                if effect == EFFECT_WEAPON_DAMAGE_NOSCHOOL {
                    noschool_weapon = true;
                }
            }
            EFFECT_WEAPON_PERCENT_DAMAGE => {
                weapon_pct *= weapon_effect_mod(i, value) as f32 / 100.0;
                // Folds only the flat bonus accumulated by prior slots, by Ambush's 250% if set
                // (`customBonusDamagePercentMod`), else by the weapon percent. upstream:
                // EffectWeaponDamage's `fixed_bonus = int32(fixed_bonus * (custom ? 2.5 : weaponPct))`.
                let flat_pct = if custom_bonus_pct { 2.5 } else { weapon_pct };
                fixed_bonus = (fixed_bonus as f32 * flat_pct) as i32;
                has_weapon_effect = true;
            }
            EFFECT_ENERGIZE => {
                outcome.energize += value.max(0).cast_unsigned();
                outcome.energize_power = spell.misc_value.get(i).copied().unwrap_or(0);
            }
            EFFECT_ADD_COMBO_POINTS => {
                outcome.combo_points = outcome
                    .combo_points
                    .saturating_add(u8::try_from(value).unwrap_or(1));
            }
            _ => {} // unhandled effects (auras arrive with the aura engine) are skipped
        }
    }
    if has_weapon_effect {
        // The weapon roll is added (and the flat bonus takes the physical TOTAL_PCT) only for a
        // MELEE/RANGED damage-class spell, or a NOSCHOOL weapon effect — a MAGIC/NONE weapon-percent
        // spell contributes only its flat bonus. upstream: EffectWeaponDamage's `addDamage` gate +
        // `bonus = int32(bonus * weapon_total_pct); bonus += CalculateDamage(...) * weaponPct`.
        let add_damage =
            matches!(spell.dmg_class, DAMAGE_CLASS_MELEE | DAMAGE_CLASS_RANGED) || noschool_weapon;
        let mut bonus = fixed_bonus as f32;
        if add_damage {
            // The flat bonus takes the physical-damage-done TOTAL_PCT here; the weapon roll already
            // carries it (applied by the caller's roll). upstream: the `bonus * weapon_total_pct`
            // then `+ CalculateDamage * weaponPct`.
            bonus = bonus * weapon_total_pct + weapon_roll as f32 * weapon_pct;
        }
        outcome.weapon_damage += bonus.max(0.0) as u32;
    }
    outcome
}

/// The caster's combat state read once per landing, feeding the per-family school-damage riders in
/// [`school_damage_family_rider`]. Mirrors the `m_caster->Get*` reads `Spell::EffectSchoolDMG`
/// performs inline. upstream: `Spell::EffectSchoolDMG`.
#[derive(Debug, Clone, Copy)]
pub struct CasterCombatState {
    /// `GetTotalAttackPowerValue(BASE_ATTACK)` — the caster's melee attack power.
    pub attack_power: f32,
    /// `GetComboPoints()` on the struck target (Eviscerate / Ferocious Bite finisher scaling).
    pub combo_points: u8,
    /// `GetPower(POWER_ENERGY)` — the caster's current energy (Ferocious Bite dumps it all).
    pub energy: u32,
    /// `GetShieldBlockValue()` — the caster's shield block value (Shield Slam rider).
    pub shield_block: u32,
    /// `GetTypeId() == TYPEID_PLAYER` — the AP rider on Eviscerate / Ferocious Bite is player-only.
    pub is_player: bool,
}

/// The outcome of applying a per-family `EffectSchoolDMG` rider: the adjusted school damage and
/// whether the caster's energy pool must be zeroed (Ferocious Bite). upstream: `Spell::EffectSchoolDMG`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchoolDamageRider {
    /// The school damage after the family rider folds in.
    pub damage: u32,
    /// Whether the caster's energy pool must be set to `0` after this landing (Ferocious Bite).
    pub consume_all_energy: bool,
}

/// Applies the per-`SpellFamilyName` school-damage rider `Spell::EffectSchoolDMG` adds before the
/// spell-power/coefficient chain (`CalculateSpellEffectDamage`): the AP/shield-block/energy riders
/// for Warrior Bloodthirst & Shield Slam, Rogue Eviscerate, and Druid Ferocious Bite. `base` is the
/// rolled school-damage magnitude; `damage_slot` is the school-damage effect's slot (selects
/// Ferocious Bite's `DmgMultiplier`). Spells without a rider return `base` unchanged.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp [`Spell::EffectSchoolDMG`]
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "damage magnitudes stay within the integer-exact f32 range"
)]
#[expect(
    clippy::collapsible_match,
    reason = "one match arm per SpellFamilyName mirrors the C++ EffectSchoolDMG switch; \
              folding the gate into a guard would split the per-family riders apart"
)]
pub fn school_damage_family_rider(
    spell: &SpellTemplate,
    base: u32,
    damage_slot: usize,
    caster: &CasterCombatState,
) -> SchoolDamageRider {
    let mut damage = base;
    let mut consume_all_energy = false;
    match spell.family_name {
        SPELLFAMILY_WARRIOR => {
            // Bloodthirst — damage is the base value reinterpreted as a percentage of attack power:
            // `damage = damage * AP / 100`. upstream: SpellEffects.cpp [EffectSchoolDMG Bloodthirst].
            if spell.icon_id == 38 && spell.family_flags & 0x0200_0000 != 0 {
                damage = (damage as f32 * caster.attack_power / 100.0).max(0.0) as u32;
            // Shield Slam — adds the caster's shield block value.
            // upstream: SpellEffects.cpp [EffectSchoolDMG Shield Slam].
            } else if spell.icon_id == 413 && spell.family_flags & 0x0200_0000 != 0 {
                damage = damage.saturating_add(caster.shield_block);
            }
        }
        SPELLFAMILY_DRUID => {
            // Ferocious Bite — converts each point of energy into bonus damage, zeroes energy, then
            // (player only) adds the scaled AP/combo bonus.
            // upstream: SpellEffects.cpp [EffectSchoolDMG Ferocious Bite].
            if spell.family_flags & 0x0080_0000 != 0 && spell.spell_visual == 6587 {
                let energy_mult = spell
                    .dmg_multiplier
                    .get(damage_slot)
                    .copied()
                    .unwrap_or(0.0);
                let energy_bonus = (caster.energy as f32 * energy_mult).max(0.0) as u32;
                damage = damage.saturating_add(energy_bonus);
                consume_all_energy = true;
                if caster.is_player {
                    let ap_bonus = (caster.attack_power * 0.03 * f32::from(caster.combo_points))
                        .max(0.0) as u32;
                    damage = damage.saturating_add(ap_bonus);
                }
            }
        }
        SPELLFAMILY_ROGUE => {
            // Eviscerate — adds the player's scaled AP/combo bonus.
            // upstream: SpellEffects.cpp [EffectSchoolDMG Eviscerate].
            if spell.family_flags & 0x0002_0000 != 0 && caster.is_player && caster.combo_points > 0
            {
                let ap_bonus =
                    (caster.attack_power * f32::from(caster.combo_points) * 0.03).max(0.0) as u32;
                damage = damage.saturating_add(ap_bonus);
            }
        }
        _ => {}
    }
    SchoolDamageRider {
        damage,
        consume_all_energy,
    }
}

/// The rolled value of one effect slot (counts, flat threat, dummy amounts). `caster_level` is the
/// caster's spell-rank level for per-level scaling (see [`effect_value`]).
#[must_use]
pub fn effect_count(
    spell: &SpellTemplate,
    slot: usize,
    combo: u8,
    caster_level: u32,
    rng: &mut impl Rng,
) -> u32 {
    // Counts/threat/dummy amounts are non-negative; floor as the old `u32` return did.
    effect_value(spell, slot, combo, caster_level, rng)
        .max(0)
        .cast_unsigned()
}

/// The rolled, level-scaled base-points magnitude of one effect slot, keeping the sign — the
/// reference's `m_currentBasePoints[eff_idx]`. Unlike [`effect_count`] this does not floor at zero,
/// so a negative grant (a reputation *loss*) is preserved. upstream: `Spell::CalculateDamage`.
#[must_use]
pub fn effect_value_at(
    spell: &SpellTemplate,
    slot: usize,
    combo: u8,
    caster_level: u32,
    rng: &mut impl Rng,
) -> i32 {
    effect_value(spell, slot, combo, caster_level, rng)
}

/// Rolls each effect slot's aura kind and value, for aura application. `caster_level` drives the
/// per-level scaling of the rolled amounts (see [`effect_value`]).
#[must_use]
pub fn rolled_aura_values(
    spell: &SpellTemplate,
    combo: u8,
    caster_level: u32,
    rng: &mut impl Rng,
) -> [(u32, u32); 3] {
    rolled_aura_values_custom(spell, combo, caster_level, rng, [None; 3])
}

/// [`rolled_aura_values`] with per-effect base points supplied by the caller — the
/// `CastCustomSpell(&bp0, &bp1, &bp2)` path. A `None` slot keeps the template's own
/// `EffectBasePoints`; a `Some(bp)` replaces `CalculateSimpleValue` for that effect, so the die
/// roll and the per-level scaling still run on top exactly as they do for the template value.
///
/// upstream: `Unit::CastCustomSpell` seeding `Spell::m_currentBasePoints`, read back by
/// `WorldObject::CalculateSpellEffectValue`'s `effBasePoints ? *effBasePoints - baseDice : …`
#[must_use]
pub fn rolled_aura_values_custom(
    spell: &SpellTemplate,
    combo: u8,
    caster_level: u32,
    rng: &mut impl Rng,
    custom: [Option<i32>; 3],
) -> [(u32, u32); 3] {
    let mut out = [(0u32, 0u32); 3];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = (
            spell.apply_aura.get(i).copied().unwrap_or(0),
            // The wire/aura value is a `u32`, but the rolled effect may be negative (a reduction
            // aura). Reinterpret the bits so the signed value survives; the modifier reader restores
            // it with `cast_signed`, while magnitude consumers (periodic ticks) only ever see the
            // positive values their effects produce.
            custom_effect_value(
                spell,
                i,
                combo,
                caster_level,
                rng,
                custom.get(i).copied().flatten(),
            )
            .cast_unsigned(),
        );
    }
    out
}

/// The aura kinds `SpellStacker::IsStackableAuraEffect`'s stack-rule switch names, read by number so
/// a mis-declared constant cannot silently route a different aura through the wrong arm.
///
/// upstream: classic/src/game/Spells/SpellAuraDefines.h `AuraType`
mod stack_aura {
    /// `SPELL_AURA_MOD_POSSESS` — mind-control derivatives.
    pub const MOD_POSSESS: u32 = 2;
    /// `SPELL_AURA_PERIODIC_DAMAGE`.
    pub const PERIODIC_DAMAGE: u32 = 3;
    /// `SPELL_AURA_DUMMY`.
    pub const DUMMY: u32 = 4;
    /// `SPELL_AURA_MOD_CHARM`.
    pub const MOD_CHARM: u32 = 6;
    /// `SPELL_AURA_MOD_DAMAGE_DONE`.
    pub const MOD_DAMAGE_DONE: u32 = 13;
    /// `SPELL_AURA_MOD_DAMAGE_TAKEN`.
    pub const MOD_DAMAGE_TAKEN: u32 = 14;
    /// `SPELL_AURA_DAMAGE_SHIELD` — Fire Shield, Thorns.
    pub const DAMAGE_SHIELD: u32 = 15;
    /// `SPELL_AURA_OBS_MOD_HEALTH`.
    pub const OBS_MOD_HEALTH: u32 = 20;
    /// `SPELL_AURA_OBS_MOD_MANA`.
    pub const OBS_MOD_MANA: u32 = 21;
    /// `SPELL_AURA_MOD_RESISTANCE`.
    pub const MOD_RESISTANCE: u32 = 22;
    /// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
    pub const PERIODIC_TRIGGER_SPELL: u32 = 23;
    /// `SPELL_AURA_PERIODIC_ENERGIZE`.
    pub const PERIODIC_ENERGIZE: u32 = 24;
    /// `SPELL_AURA_MOD_STAT`.
    pub const MOD_STAT: u32 = 29;
    /// `SPELL_AURA_MOD_INCREASE_SPEED`.
    pub const MOD_INCREASE_SPEED: u32 = 31;
    /// `SPELL_AURA_MOD_DECREASE_SPEED`.
    pub const MOD_DECREASE_SPEED: u32 = 33;
    /// `SPELL_AURA_MOD_INCREASE_HEALTH`.
    pub const MOD_INCREASE_HEALTH: u32 = 34;
    /// `SPELL_AURA_MOD_SHAPESHIFT` — forms and stances.
    pub const MOD_SHAPESHIFT: u32 = 36;
    /// `SPELL_AURA_PROC_TRIGGER_SPELL`.
    pub const PROC_TRIGGER_SPELL: u32 = 42;
    /// `SPELL_AURA_PERIODIC_LEECH`.
    pub const PERIODIC_LEECH: u32 = 53;
    /// `SPELL_AURA_MOD_SPELL_HIT_CHANCE`.
    pub const MOD_SPELL_HIT_CHANCE: u32 = 55;
    /// `SPELL_AURA_MOD_SPELL_CRIT_CHANCE`.
    pub const MOD_SPELL_CRIT_CHANCE: u32 = 57;
    /// `SPELL_AURA_PERIODIC_MANA_LEECH`.
    pub const PERIODIC_MANA_LEECH: u32 = 64;
    /// `SPELL_AURA_MOD_CASTING_SPEED_NOT_STACK` — the Bloodlust/Power Infusion family.
    pub const MOD_CASTING_SPEED_NOT_STACK: u32 = 65;
    /// `SPELL_AURA_MOUNTED`.
    pub const MOUNTED: u32 = 78;
    /// `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE`.
    pub const MOD_DAMAGE_PERCENT_DONE: u32 = 79;
    /// `SPELL_AURA_MOD_PERCENT_STAT`.
    pub const MOD_PERCENT_STAT: u32 = 80;
    /// `SPELL_AURA_MOD_DAMAGE_PERCENT_TAKEN`.
    pub const MOD_DAMAGE_PERCENT_TAKEN: u32 = 87;
    /// `SPELL_AURA_MOD_HEALTH_REGEN_PERCENT`.
    pub const MOD_HEALTH_REGEN_PERCENT: u32 = 88;
    /// `SPELL_AURA_PERIODIC_DAMAGE_PERCENT`.
    pub const PERIODIC_DAMAGE_PERCENT: u32 = 89;
    /// `SPELL_AURA_MOD_DETECT_RANGE`.
    pub const MOD_DETECT_RANGE: u32 = 91;
    /// `SPELL_AURA_PREVENTS_FLEEING`.
    pub const PREVENTS_FLEEING: u32 = 92;
    /// `SPELL_AURA_SPELL_MAGNET` — Grounding Totem.
    pub const SPELL_MAGNET: u32 = 96;
    /// `SPELL_AURA_MOD_ATTACK_POWER`.
    pub const MOD_ATTACK_POWER: u32 = 99;
    /// `SPELL_AURA_MOD_RESISTANCE_PCT`.
    pub const MOD_RESISTANCE_PCT: u32 = 101;
    /// `SPELL_AURA_MOD_HEALING_PCT`.
    pub const MOD_HEALING_PCT: u32 = 118;
    /// `SPELL_AURA_EMPATHY` — Beast Lore.
    pub const EMPATHY: u32 = 121;
    /// `SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS` — Hunter's Mark.
    pub const RANGED_ATTACK_POWER_ATTACKER_BONUS: u32 = 127;
    /// `SPELL_AURA_MOD_POSSESS_PET` — Eyes of the Beast.
    pub const MOD_POSSESS_PET: u32 = 128;
    /// `SPELL_AURA_MOD_INCREASE_HEALTH_PERCENT`.
    pub const MOD_INCREASE_HEALTH_PERCENT: u32 = 133;
    /// `SPELL_AURA_MOD_HEALING_DONE`.
    pub const MOD_HEALING_DONE: u32 = 135;
    /// `SPELL_AURA_MOD_TOTAL_STAT_PERCENTAGE`.
    pub const MOD_TOTAL_STAT_PERCENTAGE: u32 = 137;
    /// `SPELL_AURA_MOD_MELEE_HASTE`.
    pub const MOD_MELEE_HASTE: u32 = 138;
    /// `SPELL_AURA_MOD_RANGED_HASTE`.
    pub const MOD_RANGED_HASTE: u32 = 140;
    /// `SPELL_AURA_POWER_BURN_MANA`.
    pub const POWER_BURN_MANA: u32 = 162;
    /// `SPELL_AURA_MELEE_ATTACK_POWER_ATTACKER_BONUS` — Expose Weakness.
    pub const MELEE_ATTACK_POWER_ATTACKER_BONUS: u32 = 165;
    /// `SPELL_AURA_MOD_MOUNTED_SPEED_NOT_STACK`.
    pub const MOD_MOUNTED_SPEED_NOT_STACK: u32 = 172;
    /// `SPELL_AURA_AOE_CHARM` — mass charm by a boss/NPC.
    pub const AOE_CHARM: u32 = 177;
}

/// `MAX_EFFECT_INDEX` — the three effect slots every spell carries.
/// upstream: classic/src/game/Server/DBCEnums.h `SpellEffectIndex`
pub const MAX_EFFECT_INDEX: usize = 3;

/// `SPELLFAMILY_POTION` — the consumable family whose buffs stack with everything.
/// upstream: classic/src/game/Server/DBCEnums.h `SpellFamily`
pub const SPELLFAMILY_POTION: u32 = 13;

/// `SpellGroupId::WELL_FED` — the hardcoded group id whose members are exempt from the stack rules
/// when the OTHER spell is not also a Well Fed buff.
/// upstream: classic/src/game/Spells/SpellStacking.h `SpellGroupId`
const WELL_FED_GROUP_ID: u32 = 3;

/// `SPELL_ATTR_IS_ABILITY` (bit 4) — "displays ability instead of spell clientside"; the no-stack
/// pass reads it to let a passive ABILITY re-apply itself.
/// upstream: classic/src/game/Spells/SpellDefines.h
pub const SPELL_ATTR_IS_ABILITY: u32 = 0x0000_0010;
/// `SPELL_ATTR_NO_AURA_CANCEL` (bit 31): the aura is expected to be persistent at all times, so the
/// stacker never lets anything push it off. upstream: classic/src/game/Spells/SpellDefines.h
pub const SPELL_ATTR_NO_AURA_CANCEL: u32 = 0x8000_0000;
/// `SPELL_ATTR_DO_NOT_DISPLAY` (bit 7) — "hidden in spellbook, aura icon, combat log". With
/// [`SPELL_ATTR_DO_NOT_LOG`] this is the pair that suppresses the cast's `SMSG_SPELLLOGEXECUTE`.
/// upstream: classic/src/game/Spells/SpellDefines.h (:37)
pub const SPELL_ATTR_DO_NOT_DISPLAY: u32 = 0x0000_0080;
/// `SPELL_ATTR_DO_NOT_LOG` (bit 8) — the cast produces no combat-log line.
/// upstream: classic/src/game/Spells/SpellDefines.h (:38)
pub const SPELL_ATTR_DO_NOT_LOG: u32 = 0x0000_0100;
/// `SPELL_ATTR_EX_AURA_UNIQUE` (bit 11): a second application of the same spell replaces the first
/// even when the stack rules would let the two coexist.
/// upstream: classic/src/game/Spells/SpellDefines.h
pub const SPELL_ATTR_EX_AURA_UNIQUE: u32 = 0x0000_0800;
/// `SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE` (bit 7): a refusal of this spell is reported to
/// the caster as the five-byte OK form, so the client shows no red error text.
/// upstream: classic/src/game/Spells/SpellDefines.h (:109)
pub const SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE: u32 = 0x0000_0080;
/// `SPELL_ATTR_EX2_NOT_AN_ACTION` (bit 28). upstream: classic/src/game/Spells/SpellDefines.h
pub const SPELL_ATTR_EX2_NOT_AN_ACTION: u32 = 0x1000_0000;
/// `SPELL_ATTR_EX3_DOT_STACKING_RULE` (bit 7): "create a separate (de)buff stack for each caster".
/// upstream: classic/src/game/Spells/SpellDefines.h
pub const SPELL_ATTR_EX3_DOT_STACKING_RULE: u32 = 0x0000_0080;

/// Whether two effect slots carry the "same" aura: same effect, same aura kind, same sign. The
/// pairing step the stack rules run before comparing misc values and base points.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarAuraEffect`
#[must_use]
pub fn is_similar_aura_effect(
    entry: &SpellTemplate,
    effect: usize,
    entry2: &SpellTemplate,
    effect2: usize,
) -> bool {
    let kind = entry.apply_aura.get(effect).copied().unwrap_or(0);
    let kind2 = entry2.apply_aura.get(effect2).copied().unwrap_or(0);
    kind != 0
        && kind2 == kind
        && entry2.effect.get(effect2).copied().unwrap_or(0)
            == entry.effect.get(effect).copied().unwrap_or(0)
        && is_positive_effect_index(entry2, effect2) == is_positive_effect_index(entry, effect)
}

/// Whether a passive spell may coexist with other ranks of itself: only when it applies no aura at
/// all (a pure stat/skill grant), in which case the no-stack pass is skipped entirely for it.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsPassiveSpellStackableWithRanks`
#[must_use]
pub fn is_passive_spell_stackable_with_ranks(spell: &SpellTemplate) -> bool {
    /// `SPELL_EFFECT_APPLY_AURA`.
    const EFFECT_APPLY_AURA: i32 = 6;
    /// `SPELL_EFFECT_APPLY_AREA_AURA_PARTY`.
    const EFFECT_APPLY_AREA_AURA_PARTY: i32 = 35;
    is_passive(spell)
        && !spell.effect.contains(&EFFECT_APPLY_AURA)
        && !spell.effect.contains(&EFFECT_APPLY_AREA_AURA_PARTY)
}

/// Whether an implicit target mode aims at the caster or something anchored to it.
/// upstream: classic/src/game/Spells/SpellMgr.h `IsCasterSourceTarget` (:760-783)
#[must_use]
pub fn is_caster_source_target(target: u32) -> bool {
    matches!(
        target,
        1 | 5 | 20 | 24 | 27 | 32 | 33 | 34 | 39 | 41 | 42 | 43 | 44 | 52
    )
}

/// Whether every one of a spell's live effects aims at the caster or something anchored to it — the
/// exemption that lets a self-only spell skip the stronger-existing-aura checks when it displaces
/// something (its aura belongs to its own caster, so no other caster's stronger copy is in play).
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellWithCasterSourceTargetsOnly`
#[must_use]
pub fn is_spell_with_caster_source_targets_only(spell: &SpellTemplate) -> bool {
    (0..MAX_EFFECT_INDEX).all(|i| {
        // Skip junk in DBC.
        if spell.effect.get(i).copied().unwrap_or(0) == 0 {
            return true;
        }
        let target_a = spell.implicit_target_a.get(i).copied().unwrap_or(0);
        if target_a != 0 && !is_caster_source_target(target_a) {
            return false;
        }
        let target_b = spell.implicit_target_b.get(i).copied().unwrap_or(0);
        if target_b != 0 && !is_caster_source_target(target_b) {
            return false;
        }
        target_a != 0 || target_b != 0
    })
}

/// Whether ONE aura effect of `entry` tolerates `entry2` being active on the same target.
///
/// The rule table deciding which of two spells coexist. It first pairs the effect with `entry2`'s
/// matching effect (`IsSimilarAuraEffect` — same effect, same aura kind, same sign); with no pairing
/// there is nothing to conflict over and the two stack. Potions and the Well Fed group are exempt
/// outright. What follows is a per-aura-kind switch: dots and health/mana-over-time always stack,
/// mind control / shapeshift / mount / damage-shield style auras never do, and the stat, resistance,
/// attack-power and healing families compare the misc value, `Dispel` type, `DmgClass`,
/// `PreventionType` and family name to separate "two scrolls", "a scroll and a class buff" and "two
/// attack-power debuffs" from the things that genuinely add up.
///
/// Two blanket rules close it: an aura marked `nonmui` never multi-applies for the same spell or
/// another rank of it (channeled spells excepted, so two Mind Flays may run), and two positive ranks
/// of one class spell never coexist.
///
/// `target_player_controlled` is the target's `UNIT_FLAG_PLAYER_CONTROLLED` (0x08) — only the leech
/// arm reads it (Drain Life stacks on creatures, not on players and their pets). `well_fed_exempt`
/// is [`SpellStore::well_fed_exempt`], passed in so the table stays a pure function of the two
/// templates; a caller comparing a spell with ITSELF knows it is always false.
///
/// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "one rule table mirroring the reference switch arm for arm"
)]
#[expect(
    clippy::match_same_arms,
    reason = "the reference switch's arm grouping documents which rule each aura kind falls under; merging equal bodies would erase it"
)]
pub fn stackable_aura_effect(
    entry: &SpellTemplate,
    entry2: &SpellTemplate,
    eff_idx: usize,
    target_player_controlled: bool,
    well_fed_exempt: bool,
) -> bool {
    // Ignore non-aura effects.
    let aura = entry.apply_aura.get(eff_idx).copied().unwrap_or(0);
    if aura == 0 {
        return true;
    }
    // Get the first similar — the second spell's same aura with the same sign. No similarity at all
    // means the two effects cannot be in conflict.
    let Some(similar) =
        (0..MAX_EFFECT_INDEX).find(|&slot| is_similar_aura_effect(entry, eff_idx, entry2, slot))
    else {
        return true;
    };
    // Special case for potions.
    if entry.family_name == SPELLFAMILY_POTION || entry2.family_name == SPELLFAMILY_POTION {
        return true;
    }
    // Special rule for food buffs — a Well Fed buff never conflicts with a non-Well-Fed one.
    if well_fed_exempt {
        return true;
    }

    // Short aliases. (The reference also derives a `visual` alias here and never reads it.)
    let positive = is_positive_effect_index(entry, eff_idx);
    let related = entry.family_name == entry2.family_name;
    let siblings = entry.family_flags == entry2.family_flags;
    let player = entry.family_name != 0 && entry.family_flags != 0;
    let multirank = related && siblings && player;
    let instance = entry.id == entry2.id || multirank;
    // Old bad practice, but a few old spells' detection still depends on the icon.
    let icon = entry.icon_id == entry2.icon_id;
    let misc = entry.misc_value.get(eff_idx).copied().unwrap_or(0);
    let misc2 = entry2.misc_value.get(similar).copied().unwrap_or(0);
    // Set when the aura makes the spell not multi-instanceable (does not stack the same spell id,
    // nor ranks of it).
    let mut nonmui = false;

    match aura {
        // Dummy/Triggers.
        stack_aura::DUMMY | stack_aura::PERIODIC_TRIGGER_SPELL => {
            let whitelisted = match entry.family_name {
                // Shaman Reincarnation (Passive) and Twisting Nether.
                SPELLFAMILY_SHAMAN => entry.family_flags & 0x200 != 0,
                // Druid Tranquility.
                SPELLFAMILY_DRUID => entry.family_flags & 0x80 != 0,
                _ => false,
            };
            if related && whitelisted && multirank {
                return true;
            }
        }
        // DoT.
        stack_aura::PERIODIC_LEECH | stack_aura::PERIODIC_MANA_LEECH => {
            if target_player_controlled {
                return false;
            }
        }
        stack_aura::PERIODIC_DAMAGE
        | stack_aura::PERIODIC_DAMAGE_PERCENT
        | stack_aura::POWER_BURN_MANA => return true,
        // HoT.
        stack_aura::OBS_MOD_HEALTH | stack_aura::OBS_MOD_MANA => return true,
        // Raid debuffs: Hunter's Mark and Expose Weakness stack with each other, but not with
        // themselves.
        stack_aura::RANGED_ATTACK_POWER_ATTACKER_BONUS
        | stack_aura::MELEE_ATTACK_POWER_ATTACKER_BONUS => return !related || !siblings,
        stack_aura::MOD_ATTACK_POWER => {
            // Attack-power debuff logic: do not stack Curse of Weakness, Demoralizing Roars/Shouts.
            let base = entry.base_points.get(eff_idx).copied().unwrap_or(0);
            let base2 = entry2.base_points.get(similar).copied().unwrap_or(0);
            if !positive && base < 1 && base2 < 1 {
                return entry.family_name == 0 && entry2.family_name == 0;
            }
        }
        // Armor & Resistance buffs and debuffs.
        stack_aura::MOD_RESISTANCE => {
            if misc == misc2 {
                if positive {
                    // Used as a non-zero type in this context.
                    let dispel_type = entry.dispel != 0 && entry.dispel == entry2.dispel;
                    let attacktable = entry.dmg_class != 0 && entry.dmg_class == entry2.dmg_class;
                    if (attacktable || dispel_type)
                        && entry.family_name == 0
                        && entry2.family_name == 0
                    {
                        // Do not stack scrolls with other scrolls and some procs (Hyjal ring).
                        return false;
                    }
                    if player
                        && related
                        && siblings
                        && entry.attributes_ex3 & SPELL_ATTR_EX3_DOT_STACKING_RULE != 0
                    {
                        return true;
                    }
                } else {
                    let dispel_type = entry.dispel == entry2.dispel;
                    let prevention = entry.prevention_type != 0
                        && entry.prevention_type == entry2.prevention_type;
                    if dispel_type && prevention {
                        return false;
                    }
                }
            }
        }
        stack_aura::MOD_RESISTANCE_PCT => {
            if misc == misc2 {
                // Inspiration / Ancestral Fortitude.
                if positive && entry.dispel != 0 && entry.dispel == entry2.dispel {
                    return false;
                }
                nonmui = true;
            }
        }
        // By default base stats cannot stack if they are similar.
        stack_aura::MOD_STAT => {
            // Echeyakee's Grace and Songflower Serenade stack with everything.
            if entry.id == 5320 || entry2.id == 5320 || entry.id == 15366 || entry2.id == 15366 {
                return true;
            }
            if misc == misc2 {
                if positive {
                    // Used as a non-zero type in this context.
                    let dispel_type = entry.dispel != 0 && entry.dispel == entry2.dispel;
                    let family = entry.family_name != 0 || entry2.family_name != 0;
                    let uncategorized = entry.family_name == 0 || entry2.family_name == 0;
                    if dispel_type && family && uncategorized {
                        // Do not stack player buffs with scrolls.
                        return false;
                    }
                    if entry.family_name == 0 && entry2.family_name == 0 {
                        if dispel_type {
                            // Do not stack scrolls and other non-player buffs with each other.
                            return false;
                        }
                        if entry.attributes_ex2 & SPELL_ATTR_EX2_NOT_AN_ACTION != 0
                            && entry2.attributes_ex2 & SPELL_ATTR_EX2_NOT_AN_ACTION != 0
                        {
                            // Upstream comment: "FIXME: Cozy fire hack".
                            return false;
                        }
                    }
                } else {
                    // Debuffs follow the patch-notes description of Shrink effects stacking.
                    if entry.dispel != 0 && entry.dispel == entry2.dispel {
                        return false;
                    }
                    nonmui = true;
                }
            }
        }
        stack_aura::MOD_TOTAL_STAT_PERCENTAGE
        | stack_aura::MOD_PERCENT_STAT
        | stack_aura::MOD_INCREASE_HEALTH_PERCENT => nonmui = true,
        stack_aura::MOD_INCREASE_HEALTH => {}
        stack_aura::MOD_HEALING_DONE | stack_aura::MOD_HEALING_PCT => {
            // Do not stack similar debuffs: Mortal Strike, Aimed Shot, Hex of Weakness.
            if !positive {
                return misc == misc2;
            }
        }
        // Ferocious Inspiration, Shadow Embrace.
        stack_aura::MOD_MELEE_HASTE
        | stack_aura::MOD_RANGED_HASTE
        | stack_aura::MOD_DAMAGE_DONE
        | stack_aura::MOD_DAMAGE_PERCENT_DONE => {
            if positive {
                return true;
            }
            nonmui = true;
        }
        stack_aura::MOD_SPELL_CRIT_CHANCE | stack_aura::MOD_SPELL_HIT_CHANCE => {
            // TBC: party-aura whitelist for Totem of Wrath.
            if player && related && entry.id == entry2.id && is_passive(entry) {
                return true;
            }
            nonmui = true;
        }
        // Speed bonus stacking is handled by the core, not here.
        stack_aura::MOD_DAMAGE_TAKEN
        | stack_aura::MOD_DAMAGE_PERCENT_TAKEN
        | stack_aura::MOD_DECREASE_SPEED
        | stack_aura::MOD_INCREASE_SPEED
        | stack_aura::MOD_HEALTH_REGEN_PERCENT
        | stack_aura::PREVENTS_FLEEING => nonmui = true,
        stack_aura::PROC_TRIGGER_SPELL => {
            // Exception: Judgement of Light and Judgement of Wisdom carry the exact same spell
            // family flags; comparing icons is the fastest (if hacky) way to tell them apart
            // without poking the spell chain.
            if !instance || icon {
                nonmui = true;
            }
        }
        // Party-aura whitelist for Grounding Totem — always stacking.
        stack_aura::SPELL_MAGNET => return true,
        // Never-stacking auras. Upstream TODO: make these exclusive rather than physically
        // unstackable and move them to `nonmui`.
        stack_aura::MOD_POSSESS
        | stack_aura::MOD_POSSESS_PET
        | stack_aura::MOD_CHARM
        | stack_aura::AOE_CHARM
        | stack_aura::DAMAGE_SHIELD
        | stack_aura::MOD_SHAPESHIFT
        | stack_aura::MOUNTED
        | stack_aura::EMPATHY
        | stack_aura::MOD_CASTING_SPEED_NOT_STACK
        | stack_aura::MOD_MOUNTED_SPEED_NOT_STACK
        | stack_aura::MOD_DETECT_RANGE => return false,
        stack_aura::PERIODIC_ENERGIZE => {}
        _ => {}
    }

    // Forbids multi-ranking and multi-application on rule, excluding channeled spells (Mind Flay).
    if nonmui && instance && !is_channeled(entry) && !is_channeled(entry2) {
        return false;
    }
    // Forbids multi-ranking for positive spells.
    if multirank && is_positive_spell(entry) && is_positive_spell(entry2) {
        return false;
    }
    true
}

/// Whether EVERY aura effect of `entry` tolerates `entry2` — one intolerant effect makes the whole
/// pair non-stackable.
///
/// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableSpell`
#[must_use]
pub fn stackable_spell(
    entry: &SpellTemplate,
    entry2: &SpellTemplate,
    target_player_controlled: bool,
    well_fed_exempt: bool,
) -> bool {
    (0..MAX_EFFECT_INDEX).all(|i| {
        entry.effect.get(i).copied().unwrap_or(0) == 0
            || entry.apply_aura.get(i).copied().unwrap_or(0) == 0
            || stackable_aura_effect(entry, entry2, i, target_player_controlled, well_fed_exempt)
    })
}

/// Whether two spells cast by the SAME caster coexist on one target. Three short-circuits run ahead
/// of the rule table: a second application of an `SPELL_ATTR_EX_AURA_UNIQUE` spell never coexists
/// with itself, an uncancellable aura is expected to be persistent so nothing displaces it, and a
/// passive never fights an active.
///
/// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsSpellStackableWithSpell`
#[must_use]
pub fn spell_stackable_with_spell(
    entry1: &SpellTemplate,
    entry2: &SpellTemplate,
    target_player_controlled: bool,
    well_fed_exempt: bool,
) -> bool {
    if entry1.id == entry2.id && entry1.attributes_ex & SPELL_ATTR_EX_AURA_UNIQUE != 0 {
        return false;
    }
    // Uncancellable spells are expected to be persistent at all times.
    if entry1.attributes & SPELL_ATTR_NO_AURA_CANCEL != 0
        || entry2.attributes & SPELL_ATTR_NO_AURA_CANCEL != 0
    {
        return true;
    }
    // Allow stacking passive and active spells.
    if is_passive(entry1) != is_passive(entry2) {
        return true;
    }
    stackable_spell(entry1, entry2, target_player_controlled, well_fed_exempt)
}

/// Whether two spells from DIFFERENT casters coexist as separate holders. Two instances of the same
/// spell, or two ranks of one chain, stack when they carry `SPELL_ATTR_EX3_DOT_STACKING_RULE`
/// ("create a separate (de)buff stack for each caster"); otherwise the same-caster rules decide.
///
/// upstream: classic/src/game/Spells/SpellStacking.cpp
/// `SpellStacker::IsSpellStackableWithSpellForDifferentCasters`
#[must_use]
pub fn spell_stackable_with_spell_for_different_casters(
    entry1: &SpellTemplate,
    entry2: &SpellTemplate,
    is_same_chain: bool,
    target_player_controlled: bool,
    well_fed_exempt: bool,
) -> bool {
    // Two instances of the same spell: check the attribute first, the formal holder rules after.
    if entry1.id == entry2.id {
        return entry1.attributes_ex3 & SPELL_ATTR_EX3_DOT_STACKING_RULE != 0
            || spell_stackable_with_spell(
                entry1,
                entry2,
                target_player_controlled,
                well_fed_exempt,
            );
    }
    // Two ranks of one chain that both carry the attribute stack.
    if is_same_chain
        && entry1.attributes_ex3 & SPELL_ATTR_EX3_DOT_STACKING_RULE != 0
        && entry2.attributes_ex3 & SPELL_ATTR_EX3_DOT_STACKING_RULE != 0
    {
        return true;
    }
    spell_stackable_with_spell(entry1, entry2, target_player_controlled, well_fed_exempt)
}

/// Whether two casts of `spell` from DIFFERENT casters coexist as separate aura holders rather than
/// one replacing the other — the same-spell-id arm of `Unit::AddSpellAuraHolder`, which asks the
/// stacker with the found holder's spell (necessarily the same spell) and `isSameChain = true`.
/// The Well Fed exemption cannot fire for a spell against itself, so no `SpellStore` is needed.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::AddSpellAuraHolder` (the
/// `IsSpellStackableWithSpellForDifferentCasters` call in the different-caster branch)
#[must_use]
pub fn stacks_across_casters(spell: &SpellTemplate, target_player_controlled: bool) -> bool {
    spell_stackable_with_spell_for_different_casters(
        spell,
        spell,
        true,
        target_player_controlled,
        false,
    )
}

/// Whether the spell applies any aura.
#[must_use]
pub fn has_aura(spell: &SpellTemplate) -> bool {
    spell.apply_aura.iter().any(|&kind| kind != 0)
}

/// Whether the spell applies a specific aura type on any effect slot. upstream: `IsSpellHaveAura`.
#[must_use]
pub fn has_aura_kind(spell: &SpellTemplate, aura: u32) -> bool {
    const EFFECT_APPLY_AURA: i32 = 6;
    spell
        .effect
        .iter()
        .zip(&spell.apply_aura)
        .any(|(&effect, &kind)| effect == EFFECT_APPLY_AURA && kind == aura)
}

/// Whether an `EffectImplicitTarget*` value selects an area of units (`AoE`).
/// upstream: `IsAreaEffectTarget`.
fn is_area_effect_target(target: u32) -> bool {
    matches!(
        target,
        7 | 8 | 15 | 16 | 20 | 24 | 28 | 30 | 31 | 33 | 34 | 37 | 52 | 56 | 61
    )
}

/// Whether any effect slot targets an area of units. upstream: `IsAreaOfEffectSpell`.
#[must_use]
pub fn is_area_of_effect_spell(spell: &SpellTemplate) -> bool {
    (0..3).any(|i| {
        is_area_effect_target(spell.implicit_target_a.get(i).copied().unwrap_or(0))
            || is_area_effect_target(spell.implicit_target_b.get(i).copied().unwrap_or(0))
    })
}

/// Whether the spell is a non-AoE crowd-control that may only sit on one of a caster's targets at a
/// time (pre-TBC stand-in for `SPELL_ATTR_EX5_SINGLE_TARGET_SPELL`). Fear/Turn are always single
/// target; Root/Sleep/Knockout/Polymorph/Banish/Shackle are single-target only for player casts
/// (i.e. a class-family spell with family flags); Hunter's Mark (the hunter `MOD_STALKED` aura) is
/// always single target. upstream: `SpellMgr::IsSingleTargetSpell`.
#[must_use]
pub fn is_single_target_spell(spell: &SpellTemplate) -> bool {
    // upstream: SharedDefines.h `Mechanics`.
    const MECHANIC_FEAR: u32 = 5;
    const MECHANIC_ROOT: u32 = 7;
    const MECHANIC_SLEEP: u32 = 10;
    const MECHANIC_KNOCKOUT: u32 = 14;
    const MECHANIC_POLYMORPH: u32 = 17;
    const MECHANIC_BANISH: u32 = 18;
    const MECHANIC_SHACKLE: u32 = 20;
    const MECHANIC_TURN: u32 = 23;
    // upstream: SpellAuraDefines.h `SPELL_AURA_MOD_STALKED`.
    const SPELL_AURA_MOD_STALKED: u32 = 68;

    if is_area_of_effect_spell(spell) {
        return false;
    }
    match spell.mechanic {
        MECHANIC_FEAR | MECHANIC_TURN => return true,
        MECHANIC_ROOT | MECHANIC_SLEEP | MECHANIC_KNOCKOUT | MECHANIC_POLYMORPH
        | MECHANIC_BANISH | MECHANIC_SHACKLE => {
            return spell.family_name != 0 && spell.family_flags != 0;
        }
        _ => {}
    }
    spell.family_name == SPELLFAMILY_HUNTER && has_aura_kind(spell, SPELL_AURA_MOD_STALKED)
}

/// Whether the spell carries a `SPELL_EFFECT_NORMALIZED_WEAPON_DMG` effect, so its attack-power
/// rider uses a fixed normalized weapon speed rather than the real one.
/// upstream: `IsSpellHaveEffect(spell, SPELL_EFFECT_NORMALIZED_WEAPON_DMG)`.
#[must_use]
pub fn is_normalized_weapon_spell(spell: &SpellTemplate) -> bool {
    spell.effect.contains(&EFFECT_NORMALIZED_WEAPON_DMG)
}

/// Whether the spell teleports its caster to their home bind (hearthstone, Astral Recall).
///
/// upstream: `Spell::EffectTeleportUnits` (the `TARGET_LOCATION_CASTER_HOME_BIND` case).
#[must_use]
pub fn teleports_home(spell: &SpellTemplate) -> bool {
    spell
        .effect
        .iter()
        .zip(&spell.implicit_target_b)
        .any(|(&effect, &target)| effect == EFFECT_TELEPORT_UNITS && target == TARGET_HOME_BIND)
}

/// Where a teleport/leap effect slot sends its target. upstream: the
/// `TARGET_LOCATION_*` cases of `Spell::SetTargetMap` that fill `m_targets` for the
/// `TARGET_FLAG_DEST_LOCATION` mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeleportDest {
    /// The caster's home bind (hearthstone, Astral Recall).
    HomeBind,
    /// A row in `spell_target_position`, looked up by spell id.
    Database,
    /// The caster's own current position.
    CasterDest,
    /// The ground point the cast resolved before its effects ran (`m_targets.m_destPos`): a
    /// caster-relative bearing (`TARGET_LOCATION_CASTER_FRONT` .. `_RIGHT`, the four diagonals,
    /// `TARGET_LOCATION_UNIT_MINION_POSITION`) or the cast's unit target's position
    /// (`TARGET_LOCATION_UNIT_POSITION`) — Flesh Hunter's Consume drops its victim behind it,
    /// Blink (28401) puts its caster on its target.
    CastDest,
}

/// The implicit targets whose destination [`TeleportDest::CastDest`] carries: 32, 41-44, 47-50
/// and 63. upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget`
const CAST_DEST_TARGETS: [u32; 10] = [32, 41, 42, 43, 44, 47, 48, 49, 50, 63];

/// Classifies a teleport/leap effect slot's destination from its implicit targets, returning
/// `None` for slots whose targets are not a location type (the C++ "no dest" early-out).
/// upstream: the dest-location resolution in `Spell::SetTargetMap` keyed on the implicit targets.
#[must_use]
pub fn teleport_dest(spell: &SpellTemplate, slot: usize) -> Option<TeleportDest> {
    let a = spell.implicit_target_a.get(slot).copied().unwrap_or(0);
    let b = spell.implicit_target_b.get(slot).copied().unwrap_or(0);
    [a, b].into_iter().find_map(|target| match target {
        TARGET_HOME_BIND => Some(TeleportDest::HomeBind),
        TARGET_LOCATION_DATABASE => Some(TeleportDest::Database),
        TARGET_LOCATION_CASTER_DEST => Some(TeleportDest::CasterDest),
        target if CAST_DEST_TARGETS.contains(&target) => Some(TeleportDest::CastDest),
        _ => None,
    })
}

/// One effect slot's rolled value: `base_points + roll(base_dice ..= die_sides)`, plus the per-combo
/// bonus for finishers.
///
/// upstream: `Spell::CalculateDamage` / `Unit::CalculateSpellDamage`.
fn effect_value(
    spell: &SpellTemplate,
    i: usize,
    combo: u8,
    caster_level: u32,
    rng: &mut impl Rng,
) -> i32 {
    custom_effect_value(spell, i, combo, caster_level, rng, None)
}

/// [`effect_value`] with the effect's base points optionally supplied by the caller — the
/// `CastCustomSpell` seam (`None` rolls the template's own value). `EffectBaseDice` is subtracted
/// out of the supplied value because the die roll below adds it straight back, which is how the
/// reference makes a custom `bp` land as exactly `bp` on a `EffectDieSides <= 1` template.
///
/// upstream: `WorldObject::CalculateSpellEffectValue`
/// (`basePoints = effBasePoints ? *effBasePoints - baseDice : EffectBasePoints[effect_index]`)
#[must_use]
pub fn custom_effect_value(
    spell: &SpellTemplate,
    i: usize,
    combo: u8,
    caster_level: u32,
    rng: &mut impl Rng,
    custom_base_points: Option<i32>,
) -> i32 {
    effect_value_rolled(
        spell,
        i,
        combo,
        caster_level,
        custom_base_points,
        |base_dice, random_points| {
            rng.random_range(base_dice.min(random_points)..=base_dice.max(random_points))
        },
    )
}

/// [`custom_effect_value`] at its `maximum`: a die of more than one side adds its full
/// `EffectDieSides` instead of a roll. `Spell::CheckCast` reads it to weigh an incoming aura
/// against the target's existing ones.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::CalculateSpellEffectValue`
/// (`if (maximum) basePoints += randomPoints;`), as called with `maximum = true` by
/// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4970)
#[must_use]
pub fn maximum_effect_value(
    spell: &SpellTemplate,
    i: usize,
    combo: u8,
    caster_level: u32,
    custom_base_points: Option<i32>,
) -> i32 {
    effect_value_rolled(
        spell,
        i,
        combo,
        caster_level,
        custom_base_points,
        |_, random_points| random_points,
    )
}

/// The body [`custom_effect_value`] and [`maximum_effect_value`] share: `roll` answers the die
/// term for a die of more than one side, from `(EffectBaseDice, EffectDieSides)`.
// Effect values are small bounded rolls; the float math stays far inside integer-exact range.
#[expect(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn effect_value_rolled(
    spell: &SpellTemplate,
    i: usize,
    combo: u8,
    caster_level: u32,
    custom_base_points: Option<i32>,
    roll: impl FnOnce(i32, i32) -> i32,
) -> i32 {
    let mut base = match custom_base_points {
        Some(points) => points.saturating_sub(spell.base_dice.get(i).copied().unwrap_or(0)),
        None => spell.base_points.get(i).copied().unwrap_or(0),
    };
    // Per-level scaling: a ranked spell grows its base by the caster's effective level within
    // [baseLevel, maxLevel], offset by spellLevel. `caster_level` is the caller's `GetSpellRank/5`
    // (the spell-school skill /5 for players — i.e. their level for the always-maxed class schools).
    // `EffectDicePerLevel` is 0 across the 1.12 data, so the random term is not scaled.
    // upstream: WorldObject::CalculateSpellEffectValue.
    let points_per_level = spell.real_points_per_level.get(i).copied().unwrap_or(0.0);
    if points_per_level != 0.0 {
        let mut level = i64::from(caster_level);
        if spell.max_level > 0 {
            level = level.min(i64::from(spell.max_level));
        }
        level = level.max(i64::from(spell.base_level)) - i64::from(spell.spell_level);
        base += (level as f32 * points_per_level) as i32;
    }
    let base_dice = spell.base_dice.get(i).copied().unwrap_or(0);
    let random_points = spell.die_sides.get(i).copied().unwrap_or(0);
    // upstream: WorldObject::CalculateSpellEffectValue — a 0/1 die contributes just the base
    // dice; otherwise roll the range, ordered by sign so a reversed (negative) range is preserved
    // rather than clamped to zero.
    let roll = match random_points {
        0 | 1 => base_dice,
        _ => roll(base_dice, random_points),
    };
    let per_combo = spell.points_per_combo.get(i).copied().unwrap_or(0.0);
    let combo_bonus = (per_combo * f32::from(combo)) as i32;
    // Signed: a reduction aura (resurrection sickness's −76% stat/damage, a slow's negative speed)
    // carries a negative value all the way to its modifier. `rolled_aura_values` reinterprets it
    // into the wire `u32` representation, which the modifier reader (`cast_signed`) restores.
    base + roll + combo_bonus
}

/// One effect slot's SIMPLE value: `EffectBasePoints + EffectBaseDice`, with no die roll, no
/// per-level scaling and no combo bonus. This is what upstream reads where a magnitude must be
/// exact and caster-independent — `EffectEnvironmentalDMG` recomputes it precisely to strip the
/// self-cast spell bonuses off a gameobject's burn, so Big Bonfire Damage always ticks for its
/// fixed amount instead of rolling its 1–6 die.
/// upstream: classic/src/game/Server/DBCStructure.h `SpellEntry::CalculateSimpleValue`
#[must_use]
pub fn simple_effect_value(spell: &SpellTemplate, slot: usize) -> i32 {
    spell.base_points.get(slot).copied().unwrap_or(0)
        + spell.base_dice.get(slot).copied().unwrap_or(0)
}

/// The slot carrying this spell's `SPELL_EFFECT_HEALTH_LEECH`, if it has one. Death Coil puts it in
/// slot 0 alongside the horror aura in slot 1.
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectHealthLeech`
#[must_use]
pub fn health_leech_slot(spell: &SpellTemplate) -> Option<usize> {
    spell
        .effect
        .iter()
        .position(|&effect| effect == EFFECT_HEALTH_LEECH)
}

/// How much a health-leech effect heals its caster: the damage it actually dealt — already capped
/// at the victim's health before the hit — times the effect's `EffectMultipleValue`, truncated.
///
/// The multiplier is taken exactly as the DBC carries it. AURA 53 (`PERIODIC_LEECH`) substitutes
/// `1.0` for a non-positive multiplier in its tick; `EffectHealthLeech` has no such default, so a
/// leech effect whose `EffectMultipleValue` is `0` heals nothing at all.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectHealthLeech`
/// (`uint32 heal = uint32(damage * multiplier)`)
#[must_use]
// The product of a bounded damage roll and a small DBC multiplier; the `as` cast saturates.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "leech heal is a small non-negative value; the float cast saturates"
)]
pub fn health_leech_heal(dealt: u32, multiplier: f32) -> u32 {
    let scaled = f64::from(dealt) * f64::from(multiplier);
    if scaled <= 0.0 { 0 } else { scaled as u32 }
}

/// Clamps a `bigint` column into the `u32` the field semantically is.
fn clamp_u32(value: i64) -> u32 {
    u32::try_from(value).unwrap_or(0)
}

/// Clamps a `bigint` column into a `u8` id.
fn clamp_u8(value: i64) -> u8 {
    u8::try_from(value).unwrap_or(0)
}

/// Clamps a `bigint` column into the `i32` the field semantically is.
fn clamp_i32(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An all-zero spell template the offline tests fill in field by field.
    fn sample_spell() -> SpellTemplate {
        SpellTemplate::test_zeroed()
    }

    /// The diminishing-returns table, walked arm for arm against the reference — the explicit
    /// family branches first (they outrank the mechanic mask, and Kidney Shot is deliberately its
    /// OWN bucket rather than sharing the stun one), then the mechanic mask, including the two
    /// `triggered` splits and the knockout/sap merge.
    ///
    /// The mechanic ids are pinned BY NUMBER against `Mechanics` — a wrong-but-consistent id would
    /// silently bucket a spell somewhere plausible.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `GetDiminishingReturnsGroupForSpell` (:2636)
    /// + classic/src/game/Globals/SharedDefines.h `Mechanics`
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one assertion per row of the upstream table"
    )]
    fn the_diminishing_returns_table_matches_the_reference_arm_for_arm() {
        let by_mechanic = |mechanic: u32| {
            let mut spell = sample_spell();
            spell.mechanic = mechanic;
            spell
        };
        let by_family = |family: u32, flags: u64, mechanic: u32| {
            let mut spell = sample_spell();
            spell.family_name = family;
            spell.family_flags = flags;
            spell.mechanic = mechanic;
            spell
        };

        // Mechanics, by number (SharedDefines.h:353-383).
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(1), false),
            DiminishingGroup::Charm
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(3), false),
            DiminishingGroup::Disarm
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(5), false),
            DiminishingGroup::Fear
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(9), false),
            DiminishingGroup::Silence
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(10), false),
            DiminishingGroup::Sleep
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(13), false),
            DiminishingGroup::Freeze
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(14), false),
            DiminishingGroup::Knockout,
            "MECHANIC_KNOCKOUT"
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(30), false),
            DiminishingGroup::Knockout,
            "MECHANIC_SAPPED shares the knockout bucket"
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(17), false),
            DiminishingGroup::Polymorph
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(18), false),
            DiminishingGroup::Banish
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(24), false),
            DiminishingGroup::DeathCoil,
            "MECHANIC_HORROR"
        );
        // A mechanic with no bucket, and no mechanic at all.
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(15), false),
            DiminishingGroup::None,
            "MECHANIC_BLEED has no diminishing group"
        );
        assert_eq!(
            diminishing_group_for_spell(&sample_spell(), false),
            DiminishingGroup::None
        );

        // The two `triggered` splits: MECHANIC_STUN (12) and MECHANIC_ROOT (7).
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(12), false),
            DiminishingGroup::ControlStun
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(12), true),
            DiminishingGroup::TriggerStun
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(7), false),
            DiminishingGroup::ControlRoot
        );
        assert_eq!(
            diminishing_group_for_spell(&by_mechanic(7), true),
            DiminishingGroup::TriggerRoot
        );

        // An EFFECT mechanic counts as much as the spell-wide one.
        let mut effect_stun = sample_spell();
        effect_stun.effect_mechanic = [0, 12, 0];
        assert_eq!(
            diminishing_group_for_spell(&effect_stun, false),
            DiminishingGroup::ControlStun,
            "GetAllSpellMechanicMask unions EffectMechanic in"
        );

        // Explicit family arms, which outrank the mechanic mask.
        // The two rogue masks are pinned against the live 1.12 `spell_template` rows, because the
        // literals carried one hex digit too many and both spells silently fell through to the
        // mechanic branch — Kidney Shot into the shared stun bucket, Blind (MECHANIC_CONFUSED) into
        // no bucket at all.
        assert_eq!(
            diminishing_group_for_spell(&by_family(SPELLFAMILY_ROGUE, 2_097_152, 12), false),
            DiminishingGroup::KidneyShot,
            "Kidney Shot (408/8643, spellfamilyflags 2097152) is its own bucket, not a stun"
        );
        assert_eq!(
            diminishing_group_for_spell(&by_family(SPELLFAMILY_ROGUE, 16_777_216, 2), false),
            DiminishingGroup::Blind,
            "Blind (2094, spellfamilyflags 16777216)"
        );
        assert_eq!(
            diminishing_group_for_spell(&by_family(SPELLFAMILY_HUNTER, 0x0000_0000_0008, 0), false),
            DiminishingGroup::Freeze,
            "Freezing Trap"
        );
        assert_eq!(
            diminishing_group_for_spell(
                &by_family(SPELLFAMILY_WARLOCK, 0x0000_0000_8000_0000, 5),
                false
            ),
            DiminishingGroup::WarlockFear,
            "the warlock bit with MECHANIC_FEAR is the warlock fear bucket"
        );
        assert_eq!(
            diminishing_group_for_spell(
                &by_family(SPELLFAMILY_WARLOCK, 0x0000_0000_8000_0000, 0),
                false
            ),
            DiminishingGroup::LimitOnly,
            "the same bit without the fear mechanic is duration-limited only"
        );
        assert_eq!(
            diminishing_group_for_spell(
                &by_family(SPELLFAMILY_WARRIOR, 0x0000_0000_0002, 11),
                false
            ),
            DiminishingGroup::LimitOnly,
            "Hamstring"
        );
    }

    /// `CanSpellDiminish`: a player-controlled caster always diminishes; a creature only for the two
    /// listed spells, both of which are TBC ids and therefore inert against 1.12 data.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CanSpellDiminish` (:1659) +
    /// classic/src/game/Spells/SpellMgr.cpp `IsCreatureDRSpell` (:2785)
    #[test]
    fn only_player_controlled_casters_and_two_named_creature_spells_diminish() {
        assert!(can_spell_diminish(true, 12345));
        assert!(!can_spell_diminish(false, 12345));
        assert!(can_spell_diminish(false, 31480), "Kazrogal War Stomp");
        assert!(
            can_spell_diminish(false, 36924),
            "Harbinger Skyriss Mind Rend"
        );
    }

    /// Who each group diminishes against, arm for arm against the reference. The split matters:
    /// a `DRTYPE_ALL` group (every stun, Kidney Shot, Blind, charm) shortens on a mob too, while a
    /// `DRTYPE_PLAYER` group (Polymorph, fear, Sap, roots…) is PvP-only and does nothing at all when
    /// a player lands it on a creature.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `GetDiminishingReturnsGroupType` (:2749) +
    /// `IsSubjectToDiminishingLevels` (:2779)
    #[test]
    fn the_diminishing_group_types_match_the_reference() {
        for group in [
            DiminishingGroup::Blind,
            DiminishingGroup::ControlStun,
            DiminishingGroup::TriggerStun,
            DiminishingGroup::KidneyShot,
            DiminishingGroup::Charm,
        ] {
            assert_eq!(
                diminishing_returns_group_type(group),
                DiminishingReturnsType::All,
                "{group:?} is DRTYPE_ALL"
            );
            assert!(
                is_subject_to_diminishing_levels(group, false),
                "{group:?} diminishes outside PvP too"
            );
        }
        for group in [
            DiminishingGroup::Sleep,
            DiminishingGroup::ControlRoot,
            DiminishingGroup::TriggerRoot,
            DiminishingGroup::Fear,
            DiminishingGroup::Polymorph,
            DiminishingGroup::Silence,
            DiminishingGroup::Disarm,
            DiminishingGroup::DeathCoil,
            DiminishingGroup::Freeze,
            DiminishingGroup::Banish,
            DiminishingGroup::WarlockFear,
            DiminishingGroup::Knockout,
        ] {
            assert_eq!(
                diminishing_returns_group_type(group),
                DiminishingReturnsType::Player,
                "{group:?} is DRTYPE_PLAYER"
            );
            assert!(
                !is_subject_to_diminishing_levels(group, false),
                "{group:?} is full length on a creature victim"
            );
            assert!(
                is_subject_to_diminishing_levels(group, true),
                "{group:?} diminishes between player-controlled units"
            );
        }
        for group in [DiminishingGroup::None, DiminishingGroup::LimitOnly] {
            assert_eq!(
                diminishing_returns_group_type(group),
                DiminishingReturnsType::None,
                "{group:?} is DRTYPE_NONE"
            );
            assert!(!is_subject_to_diminishing_levels(group, true));
        }
        // Charm is the one group whose duration is not actually cut outside PvP, even though it is
        // DRTYPE_ALL and therefore still counts hits.
        assert!(!is_diminishing_returns_group_duration_diminished(
            DiminishingGroup::Charm,
            false
        ));
        assert!(is_diminishing_returns_group_duration_diminished(
            DiminishingGroup::Charm,
            true
        ));
        assert!(is_diminishing_returns_group_duration_diminished(
            DiminishingGroup::ControlStun,
            false
        ));
    }

    /// The duration ladder itself: full, half, quarter, nothing — and the three ways a cast escapes
    /// it (no group, a friendly cast, a PvP-only group on a creature victim).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::ApplyDiminishingToDuration` (:8863)
    #[test]
    fn the_duration_ladder_halves_then_quarters_then_zeroes() {
        let kidney = |level: u32| {
            apply_diminishing_to_duration(20_000, DiminishingGroup::KidneyShot, level, true, false)
        };
        assert_eq!(kidney(DIMINISHING_LEVEL_1), 20_000);
        assert_eq!(kidney(DIMINISHING_LEVEL_2), 10_000);
        assert_eq!(kidney(DIMINISHING_LEVEL_3), 5_000);
        assert_eq!(kidney(DIMINISHING_LEVEL_IMMUNE), 0);

        // A spell with no group, a cast you could have helped the target with, and a PvP-only group
        // landing on a creature all keep the full duration.
        assert_eq!(
            apply_diminishing_to_duration(
                20_000,
                DiminishingGroup::None,
                DIMINISHING_LEVEL_IMMUNE,
                true,
                false
            ),
            20_000
        );
        assert_eq!(
            apply_diminishing_to_duration(
                20_000,
                DiminishingGroup::KidneyShot,
                DIMINISHING_LEVEL_IMMUNE,
                true,
                true
            ),
            20_000,
            "CanAssist short-circuits the whole thing"
        );
        assert_eq!(
            apply_diminishing_to_duration(
                20_000,
                DiminishingGroup::Polymorph,
                DIMINISHING_LEVEL_IMMUNE,
                false,
                false
            ),
            20_000,
            "a DRTYPE_PLAYER group does nothing outside PvP"
        );
    }

    /// `IsSpellWithNonAuraEffect` counts an EMPTY effect slot as a non-aura effect, so it is true of
    /// nearly every spell — which is why the reference's diminished-to-nothing `SPELL_MISS_IMMUNE`
    /// line is so rare. Pinned because reading it the other way round would announce an immune miss
    /// for every diminished-out crowd control.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellWithNonAuraEffect` (:121) +
    /// `IsAuraApplyEffect` (:77)
    #[test]
    fn an_empty_effect_slot_counts_as_a_non_aura_effect() {
        let mut one_aura = sample_spell();
        one_aura.effect = [6, 0, 0];
        assert!(
            is_spell_with_non_aura_effect(&one_aura),
            "two empty slots are two non-aura effects"
        );

        let mut all_three = sample_spell();
        all_three.effect = [6, 27, 35];
        assert!(!is_spell_with_non_aura_effect(&all_three));

        let mut damage_and_aura = sample_spell();
        damage_and_aura.effect = [2, 6, 6];
        assert!(is_spell_with_non_aura_effect(&damage_and_aura));
    }

    /// An aura book holding one 60s aura on `holder` carrying `effects` as `(aura kind, misc school
    /// mask, amount)` per effect slot (a `0` kind leaves the slot empty) — the shape the power-cost
    /// modifier auras take.
    fn cost_aura_book(
        holder: shared::ObjectGuid,
        effects: [(u32, i32, i32); 3],
    ) -> crate::auras::AuraBook {
        let [
            (kind0, misc0, amount0),
            (kind1, misc1, amount1),
            (kind2, misc2, amount2),
        ] = effects;
        let mut spell = sample_spell();
        spell.id = 19_703;
        spell.apply_aura = [kind0, kind1, kind2];
        spell.misc_value = [misc0, misc1, misc2];
        let mut book = crate::auras::AuraBook::default();
        let applied = book.apply(
            &crate::auras::Application {
                effect_mask: ALL_EFFECTS,
                target: holder,
                caster: holder,
                spell: &spell,
                positive: false,
                duration_ms: 60_000,
                rolled: [
                    (kind0, amount0.cast_unsigned()),
                    (kind1, amount1.cast_unsigned()),
                    (kind2, amount2.cast_unsigned()),
                ],
                caster_level: 60,
                stacks_across_casters: false,
                cast_item: None,
                triggered_by: None,
                diminish_group: crate::spells::DiminishingGroup::None,
            },
            std::time::Instant::now(),
        );
        assert!(applied.is_some(), "the cost aura applied");
        book
    }

    /// A crafting spell's raw columns widen into the bot factory's `SpellInfo` exactly as the old
    /// per-call `spell_template` read did: `is_passive` reads `0x40`, the mask and reagent-item
    /// columns keep their raw `i32` (`-1` "any" sentinel intact), and the rest saturate into `u32`.
    #[test]
    fn bot_spell_row_widens_faithfully() {
        // Arrange: an Enchant-like crafting spell with a reagent, a created item, a passive bit set,
        // and the `-1` equipped-subclass sentinel the clamped `SpellTemplate` view cannot preserve.
        let row = BotSpellRow {
            attributes: 0x40 | 0x1_0000,
            attributes_ex: 0x20,
            attributes_ex2: 0x0008_0000,
            stances: 144,
            stances_not: 0x4000_0000,
            spell_level: 18,
            base_level: 20,
            max_level: 0,
            spell_family_name: 5,
            effect: [24, 0, 0],
            effect_item_type: [5232, 0, 0],
            effect_misc_value: [-7, 0, 0],
            effect_apply_aura_name: [3, 0, 0],
            totem: [0, 0],
            reagent: [6265, 0, 0, 0, 0, 0, 0, 0],
            reagent_count: [2, 0, 0, 0, 0, 0, 0, 0],
            equipped_item_class: -1,
            equipped_item_subclass_mask: -1,
            equipped_item_inventory_type_mask: 0,
        };

        // Act
        let info = row.into_spell_info(693);

        // Assert
        assert_eq!(info.id, 693);
        assert!(info.is_valid);
        assert!(info.is_passive, "0x40 in attributes => passive");
        assert_eq!(info.attributes, 0x40 | 0x1_0000);
        assert_eq!(info.attributes_ex, 0x20);
        assert_eq!(
            info.attributes_ex2, 0x0008_0000,
            "the ALLOW_WHILE_NOT_SHAPESHIFTED word rides along — a form filter that reads \
             `stances` without it refuses Renew, Thorns and every other out-of-form-legal buff"
        );
        assert_eq!(info.stances, 144, "the bear | dire bear mask survives");
        assert_eq!(
            info.stances_not, 0x4000_0000,
            "the forbidden-form mask survives"
        );
        assert_eq!(info.spell_level, 18);
        assert_eq!(info.base_level, 20);
        assert_eq!(info.spell_family_name, 5);
        assert_eq!(info.effect, [24, 0, 0]);
        assert_eq!(info.effect_item_type, [5232, 0, 0]);
        assert_eq!(
            info.effect_misc_value,
            [-7, 0, 0],
            "misc value stays signed"
        );
        assert_eq!(info.effect_apply_aura_name, [3, 0, 0]);
        assert_eq!(info.reagent, [6265, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(info.reagent_count, [2, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(info.equipped_item_class, -1);
        assert_eq!(
            info.equipped_item_subclass_mask, -1,
            "the -1 'any subclass' sentinel survives the widening"
        );
        assert_eq!(info.equipped_item_inventory_type_mask, 0);
    }

    /// The `spell_info` accessor returns the widened projection for a known id and `None` otherwise.
    #[test]
    fn spell_info_reads_back_the_cached_projection() {
        // Arrange
        let seed = BotSpellRow {
            attributes: 0,
            attributes_ex: 0,
            attributes_ex2: 0,
            stances: 0,
            stances_not: 0,
            spell_level: 5,
            base_level: 0,
            max_level: 0,
            spell_family_name: 0,
            effect: [0; 3],
            effect_item_type: [0; 3],
            effect_misc_value: [0; 3],
            effect_apply_aura_name: [0; 3],
            totem: [0; 2],
            reagent: [0; 8],
            reagent_count: [0; 8],
            equipped_item_class: -1,
            equipped_item_subclass_mask: 0,
            equipped_item_inventory_type_mask: 0,
        }
        .into_spell_info(42);
        let store = SpellStore::from_bot_spell_infos([seed]);

        // Act + Assert
        let got = store.spell_info(42).expect("spell 42 is cached");
        assert_eq!(got.id, 42);
        assert_eq!(got.spell_level, 5);
        assert!(store.spell_info(43).is_none(), "unknown spell => None");
    }

    /// Loaded against real content, `spell_info` reproduces the same `SpellEntry` fields the bot
    /// factory read straight from `spell_template` — spot-checked on a Blacksmithing craft.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn spell_info_matches_real_spell_template() -> Result<(), sqlx::Error> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let store = SpellStore::load(&pool).await?;

        // Act
        let info = store.spell_info(693).expect("spell 693 exists");

        // Assert: the fields the bot factory reads, against the imported row.
        assert_eq!(info.id, 693);
        assert!(info.is_valid);
        assert_eq!(info.effect[0], 24, "SPELL_EFFECT_CREATE_ITEM");
        assert_eq!(info.effect_item_type[0], 5232, "created item entry");
        assert_eq!(info.reagent[0], 6265, "reagent item entry");
        assert_eq!(
            info.equipped_item_subclass_mask, -1,
            "the raw -1 sentinel is preserved from spell_template"
        );

        // The shapeshift masks reach the bot projection too — they ride the side-column query, so
        // the widening order inside `load` is what carries them, and getting it wrong leaves every
        // bot-visible spell reading `stances = 0` while the cast gate refuses the ability.
        let maul = store.spell_info(6807).expect("Maul rank 1 exists");
        assert_eq!(maul.stances, 144, "Maul r1 is bear | dire bear");
        let cat_form = store.spell_info(768).expect("Cat Form exists");
        assert_eq!(
            cat_form.stances_not, 0x4000_0000,
            "Cat Form cannot be cast in cat form"
        );
        let renew = store.spell_info(139).expect("Renew rank 1 exists");
        assert_ne!(
            renew.attributes_ex2 & 0x0008_0000,
            0,
            "Renew names a form in `stances` yet is castable out of form — the \
             ALLOW_WHILE_NOT_SHAPESHIFTED bit is what says so"
        );
        Ok(())
    }

    /// The per-swing chance of the two most-worn 1.12 weapon imbues, pinned against the real
    /// `vanilla.spell_proc_item_enchant` rates measured 2026-08-06 (Fiery Weapon 13897 = 6 PPM,
    /// Frostbrand 8034 = 9 PPM) on a 3.0s weapon.
    ///
    /// Both spells have **zero** rows in `spell_proc_event` and `effect_points_min = 0` in
    /// `SpellItemEnchantment.dbc` (enchants 803 and 2, verified `type = [1, 0, 0]`,
    /// `min = [0, 0, 0]`), so reading the PPM from the wrong table left both on the bare
    /// `3000 * 1.8 / 1000 = 5.4%` default — a 5.6x miss on Fiery Weapon and 8.3x on Frostbrand.
    /// That default is asserted here too, so the regression cannot come back silently.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CastItemCombatSpell`
    #[test]
    fn a_weapon_imbue_procs_at_its_table_rate_not_the_speed_default() {
        // Arrange: a 3.0s weapon, and the enchantments' own flat amount of 0.
        const THREE_SECONDS: u32 = 3000;
        const NO_AMOUNT: i32 = 0;

        // Act + Assert: Fiery Weapon at 6 PPM -> 3000 * 6 / 600 = 30% a swing.
        assert!(
            (enchant_proc_chance(THREE_SECONDS, THREE_SECONDS, 6.0, NO_AMOUNT, false) - 30.0).abs()
                < f32::EPSILON,
            "Fiery Weapon procs 30% a swing on a 3.0s main hand"
        );
        // Frostbrand at 9 PPM -> 3000 * 9 / 600 = 45%.
        assert!(
            (enchant_proc_chance(THREE_SECONDS, THREE_SECONDS, 9.0, NO_AMOUNT, false) - 45.0).abs()
                < f32::EPSILON,
            "Frostbrand procs 45% a swing on a 3.0s main hand"
        );
        // The rate is the weapon's, not a constant: a 1.8s dagger procs proportionally less.
        assert!(
            (enchant_proc_chance(1800, 1800, 6.0, NO_AMOUNT, false) - 18.0).abs() < f32::EPSILON,
            "a 1.8s weapon with Fiery Weapon procs 18% a swing"
        );

        // The value the broken lookup produced, so the two are provably different numbers.
        assert!(
            (enchant_proc_chance(THREE_SECONDS, THREE_SECONDS, 0.0, NO_AMOUNT, false) - 5.4).abs()
                < 1e-5,
            "with no PPM row at all a 3.0s main hand falls back to 5.4%"
        );
    }

    /// The chance ladder's order and its two lower rungs: a PPM outranks the enchantment's own
    /// flat amount, the amount outranks the speed-scaled default, and the default is 1.8 per second
    /// main-hand against **1.6** off-hand. A non-positive PPM still takes the PPM rung and yields
    /// zero, because the reference tests `ppmRate` for truthiness and then `GetPPMProcChance`
    /// rejects it.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetWeaponProcChance` /
    /// `Unit::GetPPMProcChance`
    #[test]
    fn the_enchant_chance_ladder_prefers_ppm_then_amount_then_the_hand_default() {
        const THREE_SECONDS: u32 = 3000;

        // A PPM wins over a flat amount that would otherwise read as 25%.
        assert!(
            (enchant_proc_chance(THREE_SECONDS, THREE_SECONDS, 6.0, 25, false) - 30.0).abs()
                < f32::EPSILON,
            "the PPM rung is consulted before the enchantment's amount"
        );
        // With no PPM, a non-zero amount is the chance verbatim, in percent, whatever the speed.
        assert!(
            (enchant_proc_chance(THREE_SECONDS, THREE_SECONDS, 0.0, 25, false) - 25.0).abs()
                < f32::EPSILON,
            "the amount is a flat percentage, not speed-scaled"
        );
        assert!(
            (enchant_proc_chance(1800, 1800, 0.0, 25, true) - 25.0).abs() < f32::EPSILON,
            "and the amount ignores the hand as well as the speed"
        );

        // The off-hand default is 1.6 per second, not the main hand's 1.8.
        assert!(
            (enchant_proc_chance(THREE_SECONDS, THREE_SECONDS, 0.0, 0, true) - 4.8).abs() < 1e-5,
            "a 3.0s off hand falls back to 3000 * 1.6 / 1000 = 4.8%"
        );
        assert!(
            (weapon_proc_chance(2600, true) - 4.16).abs() < 1e-5,
            "the off-hand fallback scales by 1.6 per second"
        );
        assert!(
            (weapon_proc_chance(2600, false) - 4.68).abs() < 1e-5,
            "the main-hand fallback scales by 1.8 per second"
        );

        // A non-positive rate procs never, rather than falling through to the default.
        assert!(
            enchant_proc_chance(THREE_SECONDS, THREE_SECONDS, -1.0, 0, false).abs() < f32::EPSILON,
            "a negative PPM is taken as the PPM rung and never procs"
        );
        assert!(
            ppm_proc_chance(THREE_SECONDS, 0.0).abs() < f32::EPSILON,
            "a zero PPM never procs"
        );
    }

    /// The two rungs of the ladder read different weapon speeds. The reference passes
    /// `proto->Delay` — the item prototype's base delay, which no aura touches — to the PPM rung,
    /// and `GetAttackTime(hand)` — already scaled by every haste and slow aura — to the default
    /// rung. Feeding one speed to both is a silent rate change on every imbue the moment the
    /// wielder is hasted, and it is easy to get backwards, so both directions are pinned here.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CastItemCombatSpell` (:7447-7448)
    #[test]
    fn only_the_default_rung_of_the_enchant_ladder_tracks_haste() {
        // Arrange: a 3.0s weapon under 30% melee haste, so it swings every 2.308s.
        const BASE_DELAY: u32 = 3000;
        const HASTED: u32 = 2308;
        const NO_AMOUNT: i32 = 0;

        // Act + Assert: the PPM rung ignores the haste entirely — Fiery Weapon stays at
        // 3000 * 6 / 600 = 30% a swing, so its procs per MINUTE rise with the swing rate.
        assert!(
            (enchant_proc_chance(BASE_DELAY, HASTED, 6.0, NO_AMOUNT, false) - 30.0).abs()
                < f32::EPSILON,
            "the PPM rung reads the item's base delay, not the hasted attack time"
        );
        assert!(
            (enchant_proc_chance(BASE_DELAY, HASTED, 6.0, NO_AMOUNT, false)
                - enchant_proc_chance(BASE_DELAY, BASE_DELAY, 6.0, NO_AMOUNT, false))
            .abs()
                < f32::EPSILON,
            "hasting the wielder does not move the PPM rung at all"
        );

        // The default rung is the opposite: it tracks the hasted attack time, so the chance per
        // swing falls (2308 * 1.8 / 1000 = 4.1544%) and the rate per minute holds steady.
        assert!(
            (enchant_proc_chance(BASE_DELAY, HASTED, 0.0, NO_AMOUNT, false) - 4.1544).abs() < 1e-4,
            "the default rung reads the hasted attack time, not the item's base delay"
        );
        assert!(
            enchant_proc_chance(BASE_DELAY, HASTED, 0.0, NO_AMOUNT, false)
                < enchant_proc_chance(BASE_DELAY, BASE_DELAY, 0.0, NO_AMOUNT, false),
            "hasting the wielder lowers the default rung's per-swing chance"
        );
        // And off-hand, where the constant is 1.6: 2308 * 1.6 / 1000 = 3.6928%.
        assert!(
            (enchant_proc_chance(BASE_DELAY, HASTED, 0.0, NO_AMOUNT, true) - 3.6928).abs() < 1e-4,
            "the off-hand default tracks haste too, at 1.6 per second"
        );

        // The flat-amount rung sits between them and reads neither speed.
        assert!(
            (enchant_proc_chance(BASE_DELAY, HASTED, 0.0, 25, false) - 25.0).abs() < f32::EPSILON,
            "the amount rung is speed-blind in both arguments"
        );
    }

    /// `spell_proc_item_enchant` is loaded, keyed by the proc spell, and every higher rank of a
    /// chained imbue answers with its first rank's rate — the reference propagates the row down the
    /// chain with `doForHighRanks` at load, the port resolves the rank on lookup. Frostbrand is the
    /// only carrier that is chained: `vanilla.spell_chain` gives it ranks 8034, 8037, 10458, 16352
    /// and 16353, so four of its five ranks depend on the propagation.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellProcItemEnchant`
    #[test]
    fn a_chained_imbue_reports_its_first_ranks_rate_at_every_rank() {
        // Arrange: the real Frostbrand chain and its single 9-PPM row on the first rank.
        const FIRST: u32 = 8034;
        let ranks = [FIRST, 8037, 10458, 16352, 16353];
        let mut store = SpellStore::empty();
        let mut prev = 0_u32;
        for (index, &spell) in ranks.iter().enumerate() {
            store.chain.insert(
                spell,
                ChainNode {
                    prev,
                    first: FIRST,
                    req: 0,
                    rank: u8::try_from(index + 1).unwrap_or(1),
                },
            );
            prev = spell;
        }
        store.item_enchant_ppm.insert(FIRST, 9.0);

        // Act + Assert
        for &spell in &ranks {
            assert!(
                (store.item_enchant_proc_chance(spell) - 9.0).abs() < f32::EPSILON,
                "Frostbrand rank {spell} procs at the chain's 9 PPM"
            );
        }
        assert!(
            store.item_enchant_proc_chance(13897).abs() < f32::EPSILON,
            "a spell with neither a row nor a chained first rank has no PPM"
        );
    }

    /// A higher talent rank answers with its FIRST rank's `spell_affect` row. Fire Power's only row
    /// sits on rank 1 (11124, slot 0, mask 0x8C20017) and every rank's `EffectItemType` is 0, so
    /// without the propagation a 5/5 mage's 12400 modifies nothing. A row on a non-first rank is
    /// ignored, and a row equal to the slot's `EffectItemType` is redundant and not stored.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellAffects` (:2925, :2958)
    /// + `DoSpellAffectMasks` / `SpellMgr::doForHighRanks`
    #[test]
    fn a_higher_rank_inherits_its_first_ranks_spell_affect_mask() {
        const FIRE_POWER_R1: u32 = 11_124;
        const FIRE_POWER_R2: u32 = 12_378;
        const FIRE_POWER_R5: u32 = 12_400;
        const MASK: u64 = 0x08C2_0017;
        let rank = |id: u32| aura_spell(id, 108); // SPELL_AURA_ADD_PCT_MODIFIER
        let mut store = SpellStore::from_templates([
            rank(FIRE_POWER_R1),
            rank(FIRE_POWER_R2),
            rank(FIRE_POWER_R5),
        ]);
        store.augment_chains(
            [
                (FIRE_POWER_R1, FIRE_POWER_R2),
                (FIRE_POWER_R2, FIRE_POWER_R5),
            ]
            .into_iter(),
        );
        assert!(store.insert_spell_affect(FIRE_POWER_R1, 0, MASK));

        assert_eq!(store.affect_mask(FIRE_POWER_R1, 0), MASK);
        assert_eq!(
            store.affect_mask(FIRE_POWER_R2, 0),
            MASK,
            "rank 2 inherits rank 1's spell_affect mask"
        );
        assert_eq!(
            store.affect_mask(FIRE_POWER_R5, 0),
            MASK,
            "rank 5 inherits rank 1's spell_affect mask"
        );
        assert_eq!(
            store.affect_mask(FIRE_POWER_R5, 1),
            0,
            "other slots stay empty"
        );

        // A row on a higher rank never takes effect (upstream refuses it at load).
        let mut stray = SpellStore::from_templates([rank(FIRE_POWER_R1), rank(FIRE_POWER_R2)]);
        stray.augment_chains([(FIRE_POWER_R1, FIRE_POWER_R2)].into_iter());
        assert!(stray.insert_spell_affect(FIRE_POWER_R2, 0, MASK));
        assert_eq!(stray.affect_mask(FIRE_POWER_R2, 0), 0);

        // A row on a slot that is not a spellmod/dummy/trigger/class-script aura is refused.
        let mut wrong = SpellStore::from_templates([aura_spell(FIRE_POWER_R1, 3)]);
        assert!(!wrong.insert_spell_affect(FIRE_POWER_R1, 0, MASK));
        assert_eq!(wrong.affect_mask(FIRE_POWER_R1, 0), 0);

        // A row repeating the slot's own `EffectItemType` is redundant and skipped.
        let mut own = rank(FIRE_POWER_R1);
        own.item_type = [0x17, 0, 0];
        let mut redundant = SpellStore::from_templates([own]);
        assert!(!redundant.insert_spell_affect(FIRE_POWER_R1, 0, 0x17));
        assert_eq!(redundant.affect_mask(FIRE_POWER_R1, 0), 0x17);
    }

    /// A higher talent rank answers with its FIRST rank's `spell_proc_event` row — Improved Mend
    /// Pet's row sits on 19572 alone, and rank 2 (19573) must still gate on it, upstream's
    /// load-time `FillHigherRanks` propagation resolved on lookup. A rank with its OWN row keeps
    /// it (upstream's "custom rank"), and an unchained spell inherits nothing.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellRankHelper::FillHigherRanks` /
    /// `SpellMgr::doForHighRanks`
    #[test]
    fn a_higher_rank_inherits_its_first_ranks_proc_event_row() {
        const FIRST: u32 = 19_572;
        const SECOND: u32 = 19_573;
        let row = |chance: f32| SpellProcEvent {
            school_mask: 0,
            spell_family_name: 9,
            spell_family_mask: [0x0080_0000; 3],
            proc_flags: PROC_FLAG_DEAL_HARMFUL_PERIODIC,
            proc_ex: 0,
            ppm_rate: 0.0,
            custom_chance: chance,
            cooldown: 0,
        };
        let mut store = SpellStore::empty();
        store.augment_chains([(FIRST, SECOND)].into_iter());
        store.insert_proc_event(FIRST, row(0.0));

        assert!(
            store.proc_event(SECOND).is_some(),
            "rank 2 inherits rank 1's row through the chain"
        );
        assert!(
            store.proc_event(24_406).is_none(),
            "an unchained spell inherits nothing"
        );

        // A custom rank row carrying a ppm rate wins over the inherited one.
        store.insert_proc_event(
            SECOND,
            SpellProcEvent {
                ppm_rate: 3.0,
                ..row(42.0)
            },
        );
        assert!(
            store
                .proc_event(SECOND)
                .is_some_and(|event| (event.custom_chance - 42.0).abs() < f32::EPSILON),
            "a rank with its own ppm-carrying row keeps it"
        );
    }

    /// A higher rank's OWN `spell_proc_event` row is only honoured when it carries a ppm rate: the
    /// loader's `IsValidCustomRank` rejects a non-first-rank row whose `ppmRate` is 0, and
    /// `FillHigherRanks` then copies rank 1's row onto that rank. The live table holds such stub
    /// rows (cooldown only) for Seal of Command 20915/20918/20919/20920 against rank 1's ppm 7, so
    /// keeping the stub turned ranks 2-5 into a proc on every swing (template procchance 100).
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellRankHelper::RecordRank` (:533-536) +
    /// `DoSpellProcEvent::IsValidCustomRank` (:611-621)
    #[test]
    fn a_higher_ranks_ppm_less_row_is_discarded_for_its_first_ranks() {
        const SOC_R1: u32 = 20_375;
        const SOC_R2: u32 = 20_915;
        let rank1 = SpellProcEvent {
            school_mask: 0,
            spell_family_name: 0,
            spell_family_mask: [0; 3],
            proc_flags: 0,
            proc_ex: 0,
            ppm_rate: 7.0,
            custom_chance: 0.0,
            cooldown: 1000,
        };
        let stub = SpellProcEvent {
            ppm_rate: 0.0,
            ..rank1
        };
        let mut store = SpellStore::empty();
        store.augment_chains([(SOC_R1, SOC_R2)].into_iter());
        store.insert_proc_event(SOC_R1, rank1);
        store.insert_proc_event(SOC_R2, stub);

        assert!(
            store
                .proc_event(SOC_R2)
                .is_some_and(|event| (event.ppm_rate - 7.0).abs() < f32::EPSILON),
            "rank 2's ppm-less stub row is dropped for rank 1's 7 ppm row"
        );
        assert!(
            store
                .proc_event(SOC_R1)
                .is_some_and(|event| (event.ppm_rate - 7.0).abs() < f32::EPSILON),
            "the first rank keeps its own row"
        );
    }

    /// The four paladin talents whose `spell_proc_event` row exists for RANK 1 ONLY, and whose
    /// higher ranks would proc on the wrong events without the chain fallback. Each row is
    /// `(first rank, the higher ranks)`, taken from `vanilla.spell_proc_event` and `Talent.dbc`:
    ///
    /// - Reckoning 20177 (`procEx` 2, crit-only) — ranks 2-5 would grant a free extra swing off
    ///   EVERY hit taken, not just crits.
    /// - Vengeance 20049 (`procEx` 2) — ranks 2-5 would apply the damage buff on every landed hit.
    /// - Eye for an Eye 9799 (`procEx` 2) — rank 2 would reflect off non-crits.
    /// - Holy Shield 20925 (`procEx` 64, `PROC_EX_BLOCK`) — ranks 2-3 would burn a charge on every
    ///   swing rather than only on a block. This one is the mixed case: it is the only member of the
    ///   four whose ladder ALSO has `spell_chain` rows, so it exercises the table half of the chain
    ///   map where the other three exercise the `Talent.dbc` half.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellRankHelper::FillHigherRanks`
    #[test]
    fn every_paladin_talent_rank_inherits_its_first_ranks_proc_event_row() {
        /// `PROC_EX_CRITICAL_HIT`.
        const CRIT_ONLY: u32 = 2;
        /// `PROC_EX_BLOCK`.
        const BLOCK_ONLY: u32 = 64;
        let ladders: [(u32, u32, &[u32]); 4] = [
            (20_177, CRIT_ONLY, &[20_179, 20_181, 20_180, 20_182]),
            (20_049, CRIT_ONLY, &[20_056, 20_057, 20_058, 20_059]),
            (9799, CRIT_ONLY, &[25_988]),
            (20_925, BLOCK_ONLY, &[20_927, 20_928]),
        ];
        let mut store = SpellStore::empty();
        for &(first, _, higher) in &ladders {
            let mut prev = first;
            for &rank in higher {
                store.augment_chains([(prev, rank)].into_iter());
                prev = rank;
            }
        }
        for &(first, proc_ex, _) in &ladders {
            store.insert_proc_event(
                first,
                SpellProcEvent {
                    school_mask: 0,
                    spell_family_name: 0,
                    spell_family_mask: [0; 3],
                    proc_flags: 0,
                    proc_ex,
                    ppm_rate: 0.0,
                    custom_chance: 0.0,
                    cooldown: 0,
                },
            );
        }

        for &(first, proc_ex, higher) in &ladders {
            for &rank in higher {
                assert_eq!(
                    store.proc_event(rank).map(|event| event.proc_ex),
                    Some(proc_ex),
                    "rank {rank} must inherit {first}'s outcome gate, or it procs on every hit"
                );
            }
        }
    }

    /// `spell_proc_item_enchant` is read with a runtime `query_as`, so nothing offline checks that
    /// `entry` really is an `integer` and `ppmrate` a `real`. Decoding either wrongly errors at
    /// runtime or, worse, silently yields no rows — which is exactly the bug this table was added
    /// to fix, so it would look like nothing had changed. This runs the real statement through
    /// `SpellStore::load` and pins the seven live carriers.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_item_enchant_ppm_query_decodes_against_the_live_schema() -> Result<(), sqlx::Error>
    {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let mut store = SpellStore::load(&pool).await?;
        // `load` only stages the `spell_chain` rows; the world links them behind the DBC passes.
        // The table alone carries Frostbrand's ranks, so no DBC links are needed here.
        store.link_chains(std::iter::empty(), std::iter::empty(), &|_| None);

        // Assert: the live rates, measured 2026-08-06. A silently-empty decode fails on the first.
        for (spell, ppm) in [
            (8034_u32, 9.0_f32), // Frostbrand
            (13897, 6.0),        // Fiery Weapon
            (13907, 6.0),        // Demonslaying
            (20004, 6.0),        // Lifestealing
            (20005, 1.6),        // Icy Weapon
            (20006, 1.0),        // Unholy Weapon
            (20007, 1.0),        // Crusader
        ] {
            assert!(
                (store.item_enchant_proc_chance(spell) - ppm).abs() < f32::EPSILON,
                "spell {spell} loads its live spell_proc_item_enchant rate of {ppm}"
            );
        }

        // And the rate really does reach the higher Frostbrand ranks through the live chain.
        assert!(
            (store.item_enchant_proc_chance(16353) - 9.0).abs() < f32::EPSILON,
            "Frostbrand rank 5 inherits the first rank's 9 PPM"
        );

        // The count is the whole table, so an added or dropped row is noticed here.
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM vanilla.spell_proc_item_enchant")
            .fetch_one(&pool)
            .await?;
        assert_eq!(rows, 7, "the live table carries seven weapon-imbue rates");
        Ok(())
    }

    #[test]
    fn is_seal_matches_paladin_seal_auras_only() {
        // Seal of Righteousness (family flag 0x08000000) and Seal of the Crusader (0x200) are seals.
        // upstream family-flag values verified against `spell_template` (20154/20162).
        let mut righteousness = sample_spell();
        righteousness.family_name = SPELLFAMILY_PALADIN;
        righteousness.family_flags = 0x0800_0000;
        assert!(is_seal(&righteousness));

        let mut crusader = sample_spell();
        crusader.family_name = SPELLFAMILY_PALADIN;
        crusader.family_flags = 0x0000_0200;
        assert!(is_seal(&crusader));

        // The Seal of Light/Wisdom *proc* spells (family flag 0x40000, outside the seal mask) are not
        // the seal aura and must be excluded, else removing one would clear AURA_STATE_JUDGEMENT.
        let mut seal_of_light_proc = sample_spell();
        seal_of_light_proc.family_name = SPELLFAMILY_PALADIN;
        seal_of_light_proc.family_flags = 0x0004_0000;
        assert!(!is_seal(&seal_of_light_proc));

        // A non-paladin spell carrying an overlapping flag bit is never a seal.
        let mut mage = sample_spell();
        mage.family_name = SPELLFAMILY_MAGE;
        mage.family_flags = 0x0800_0000;
        assert!(!is_seal(&mage));
    }

    #[test]
    fn only_self_target_detects_self_buffs() {
        // A self-buff (one APPLY_AURA effect targeting the caster) is self-only; a debuff that targets
        // an enemy is not. upstream: IsOnlySelfTargeting.
        let mut self_buff = sample_spell();
        self_buff.effect = [6, 0, 0]; // APPLY_AURA
        self_buff.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        assert!(is_only_self_target(&self_buff));

        let mut enemy = sample_spell();
        enemy.effect = [6, 0, 0];
        enemy.implicit_target_a = [6, 0, 0]; // TARGET_UNIT_ENEMY
        assert!(!is_only_self_target(&enemy));

        // A spell with no effects is not "self-only".
        assert!(!is_only_self_target(&sample_spell()));
    }

    #[test]
    fn area_of_effect_spell_detects_an_aoe_implicit_target() {
        // An enemy-AoE-at-dest implicit target (16) on any effect makes the spell AoE; in slot B too.
        let mut aoe_a = sample_spell();
        aoe_a.implicit_target_a = [16, 0, 0]; // TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC
        assert!(is_area_of_effect_spell(&aoe_a));

        let mut aoe_b = sample_spell();
        aoe_b.implicit_target_b = [0, 15, 0]; // TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC, effect 1
        assert!(is_area_of_effect_spell(&aoe_b));
    }

    #[test]
    fn single_target_spell_is_not_area_of_effect() {
        // A single-enemy-target spell (6 = TARGET_UNIT_ENEMY) is not AoE, nor is an empty template.
        let mut single = sample_spell();
        single.implicit_target_a = [6, 0, 0];
        assert!(!is_area_of_effect_spell(&single));
        assert!(!is_area_of_effect_spell(&sample_spell()));
    }

    #[test]
    fn area_group_aura_detects_party_and_pet_propagation() {
        // Aspect of the Pack shape: an APPLY_AREA_AURA_PARTY (35) effect propagates to the group,
        // so the source-removal cleanup must fire for it. The pet sibling (119) too.
        let mut party = sample_spell();
        party.effect = [35, 0, 0]; // APPLY_AREA_AURA_PARTY
        assert!(has_area_group_aura(&party));

        let mut pet = sample_spell();
        pet.effect = [0, 119, 0]; // APPLY_AREA_AURA_PET in a later slot
        assert!(has_area_group_aura(&pet));

        // A plain self-buff aura (Aspect of the Cheetah: APPLY_AURA 6, self only) is NOT propagated,
        // so switching TO it must not trigger the group fan-out on its own removal.
        let mut cheetah = sample_spell();
        cheetah.effect = [6, 0, 0]; // APPLY_AURA
        assert!(!has_area_group_aura(&cheetah));
        assert!(!has_area_group_aura(&sample_spell()));
    }

    #[test]
    fn non_combat_reads_the_peaceful_attribute() {
        let mut peaceful = sample_spell();
        peaceful.attributes = 0x1000_0000; // SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL
        assert!(is_non_combat(&peaceful));
        assert!(!is_non_combat(&sample_spell()));
    }

    #[test]
    fn augment_chains_fills_gaps_and_keeps_table_prev() {
        // Arrange: the `spell_chain` table pinned only rank 2→1 (with a `req`); the higher
        // ability ranks (the rogue Sinister Strike case) live solely in the DBC forward links.
        let mut store = SpellStore::empty();
        store.chain.insert(
            1757,
            ChainNode {
                prev: 1752,
                first: 1752,
                req: 99,
                rank: 2,
            },
        );
        let dbc_links = [
            (1752, 1757), // already pinned by the table — must stay as-is
            (1757, 1758), // gap the table never carried
            (1758, 1759),
        ];

        // Act
        store.augment_chains(dbc_links.into_iter());

        // Assert: the table's prev + req survive, the missing ranks gain their prev, and the
        // whole chain now walks back to the first rank.
        let rank2 = store.chain_node(1757).expect("rank 2 chained");
        assert_eq!((rank2.prev, rank2.req), (1752, 99), "table entry untouched");
        assert_eq!(store.chain_node(1758).map(|n| n.prev), Some(1757));
        assert_eq!(store.chain_node(1759).map(|n| n.prev), Some(1758));
        assert_eq!(store.first_spell_in_chain(1759), 1752);
    }

    /// The `spell_chain` table is read AFTER the DBC passes: a row that agrees with a DBC link only
    /// adds its `req`, one that disagrees on `rank`/`prev`/`first` is rejected (the DBC link
    /// stands), a row the DBC never linked is added, and a row is checked for first-rank
    /// consistency and — for a talent rank — against its talent.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (:1283-1540)
    #[test]
    fn table_chain_rows_lose_to_the_dbc_links() {
        let template = |id: u32| SpellTemplate {
            id,
            ..SpellTemplate::test_zeroed()
        };
        let mut store = SpellStore::from_templates(
            [10, 11, 12, 13, 20, 30, 31, 40, 50]
                .into_iter()
                .map(template),
        );
        let row = |prev, first, rank, req| ChainNode {
            prev,
            first,
            req,
            rank,
        };
        store.table_chain = vec![
            (11, row(10, 10, 2, 50)), // agrees with the DBC: adds its req
            (12, row(10, 10, 2, 0)),  // disagrees with the DBC 11 -> 12 link
            (13, row(12, 10, 4, 0)),  // a rank the DBC never linked
            (20, row(0, 10, 1, 0)),   // rank 1 but not its own first rank
            (40, row(0, 40, 1, 50)),  // a single-rank talent with a req it does not depend on
        ];
        let talent_of = |spell: u32| match spell {
            30 | 31 => Some(TalentChainRank {
                rank: if spell == 30 { 1 } else { 2 },
                ranks: [30, 31, 0, 0, 0],
                depends_on_spell: 0,
            }),
            40 => Some(TalentChainRank {
                rank: 1,
                ranks: [40, 0, 0, 0, 0],
                depends_on_spell: 0,
            }),
            _ => None,
        };

        store.link_chains(
            [(30, 31)].into_iter(),
            [(10, 11), (11, 12)].into_iter(),
            &talent_of,
        );

        let node = |store: &SpellStore, spell| {
            store
                .chain_node(spell)
                .map(|node| (node.prev, node.first, node.rank, node.req))
        };
        assert_eq!(node(&store, 11), Some((10, 10, 2, 50)), "the req is merged");
        assert_eq!(node(&store, 12), Some((11, 10, 3, 0)), "the DBC link wins");
        assert_eq!(
            node(&store, 13),
            Some((12, 10, 4, 0)),
            "a new chain row is added"
        );
        assert_eq!(node(&store, 20), None, "an inconsistent row is rejected");
        assert_eq!(
            node(&store, 31),
            Some((30, 30, 2, 0)),
            "the talent pass ran"
        );
        assert_eq!(
            node(&store, 40),
            None,
            "a talent row must carry its DependsOnSpell"
        );
    }

    /// The ability pass skips a link whose spell is not in `spell_template` ("no cases") and one
    /// whose forward spell is not ("some forward spells not exist and can be ignored (some outdated
    /// data)"): neither end gains a chain node from it.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (:1331-1349)
    #[test]
    fn ability_chains_skip_links_to_or_from_a_missing_spell() {
        let template = |id: u32| SpellTemplate {
            id,
            ..SpellTemplate::test_zeroed()
        };
        let mut store = SpellStore::from_templates([template(10), template(11), template(12)]);

        store.augment_ability_chains([(98, 10), (10, 11), (11, 12), (12, 99)].into_iter());

        assert_eq!(
            store.chain_node(10).map(|node| (node.prev, node.rank)),
            Some((0, 1)),
            "the missing 98 is no previous rank"
        );
        assert_eq!(store.chain_node(12).map(|node| node.rank), Some(3));
        assert!(
            store.chain_node(99).is_none(),
            "the missing 99 is no next rank"
        );
        assert!(store.chain_node(98).is_none());
    }

    /// `GetFirstSpellInChain` reads the node's stored `first` — it does NOT walk `prev`. The two
    /// disagree on 18 live `spell_chain` rows whose `prev` leaves the table: Weaponsmith (9787)
    /// and Master Swordsmith (17039) both belong to the Blacksmithing chain rooted at 2018, but
    /// their `prev` (9785 / 9787) dead-ends at a spell with no chain row of its own.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::GetFirstSpellInChain`
    #[test]
    fn the_chain_tables_first_rank_beats_walking_prev() {
        // Arrange: the three live `vanilla.spell_chain` rows of the Weaponsmith branch. 9785
        // ("Blacksmithing", the artisan rank) carries no row, so a `prev` walk stops there.
        let mut store = SpellStore::empty();
        store.chain.insert(
            9787,
            ChainNode {
                prev: 9785,
                first: 2018,
                req: 0,
                rank: 5,
            },
        );
        store.chain.insert(
            17039,
            ChainNode {
                prev: 9787,
                first: 2018,
                req: 0,
                rank: 6,
            },
        );

        // Act / Assert
        assert_eq!(store.first_spell_in_chain(17039), 2018);
        assert_eq!(store.first_spell_in_chain(9787), 2018);
        // An unchained spell is its own first rank, at rank 0.
        assert_eq!(store.first_spell_in_chain(9785), 9785);
        assert_eq!(store.spell_rank(9785), 0);
    }

    /// `GetSpellRank` returns the node's stored `rank` (1-based; `0` for an unchained spell).
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellMgr::GetSpellRank`
    #[test]
    fn the_chain_table_rank_is_reported_verbatim() {
        // Arrange
        let mut store = SpellStore::empty();
        store.chain.insert(
            17039,
            ChainNode {
                prev: 9787,
                first: 2018,
                req: 0,
                rank: 6,
            },
        );

        // Act / Assert
        assert_eq!(store.spell_rank(17039), 6);
        assert_eq!(store.spell_rank(2018), 0, "unchained spells have no rank");
    }

    /// A rank the `spell_chain` table never carried gets its `first`/`rank` derived from the rank
    /// below it, exactly as the ability pass does upstream: the previous rank inherits its own
    /// `first`, and the new node is one rank higher. A forward link whose previous rank is itself
    /// unknown makes that previous rank the chain's first (rank 1) and the new node rank 2.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `LoadSpellChains_AbilityHelper`
    #[test]
    fn augment_chains_derives_first_and_rank_for_dbc_only_links() {
        // Arrange: nothing in the table; the whole Sinister Strike chain comes from DBC forwards,
        // fed in an order that puts a higher rank before the rank it depends on.
        let mut store = SpellStore::empty();
        let dbc_links = [(1757, 1758), (1752, 1757), (1758, 1759)];

        // Act
        store.augment_chains(dbc_links.into_iter());

        // Assert: 1752 became the chain root at rank 1, and every later rank counts up from it.
        let root = store.chain_node(1752).expect("root chained");
        assert_eq!((root.prev, root.first, root.rank), (0, 1752, 1));
        for (spell, rank) in [(1757, 2), (1758, 3), (1759, 4)] {
            let node = store.chain_node(spell).expect("rank chained");
            assert_eq!(
                (node.first, node.rank),
                (1752, rank),
                "spell {spell} first/rank"
            );
            assert_eq!(store.first_spell_in_chain(spell), 1752);
            assert_eq!(store.spell_rank(spell), rank);
        }
    }

    #[test]
    fn wrapper_learned_spells_collects_every_taught_trigger() {
        // A Judgement-style wrapper: two self-targeted LEARN_SPELL effects.
        let mut wrapper = sample_spell();
        wrapper.id = 10321;
        wrapper.effect = [36, 36, 0]; // SPELL_EFFECT_LEARN_SPELL
        wrapper.effect_trigger_spell = [20271, 21084, 0];
        wrapper.implicit_target_a = [1, 1, 0]; // TARGET_UNIT_CASTER
        // A plain ability (no learn effect) teaches itself.
        let mut ability = sample_spell();
        ability.id = 1752;
        ability.effect = [2, 0, 0];
        let store = SpellStore::from_templates([wrapper, ability]);

        assert_eq!(store.wrapper_learned_spells(10321), vec![20271, 21084]);
        assert_eq!(
            store.learned_spell(10321),
            21084,
            "the representative is the last qualifying trigger (cmangos overwrite loop)"
        );
        assert_eq!(
            store.wrapper_learned_spells(1752),
            vec![1752],
            "non-wrapper teaches itself"
        );
        assert_eq!(
            store.wrapper_learned_spells(999),
            vec![999],
            "unknown id falls back to itself"
        );
    }

    #[test]
    fn learned_spell_resolves_only_self_targeted_learn_effects() {
        // A standard learn-wrapper whose effect[0] is a self-targeted LEARN_SPELL: trigger[0] is
        // the taught spell. upstream: ObjectMgr::LoadTrainers overriding learnedSpell.
        let mut standard = sample_spell();
        standard.id = 5000;
        standard.effect = [36, 0, 0];
        standard.effect_trigger_spell = [1234, 0, 0];
        standard.implicit_target_a = [1, 0, 0]; // TARGET_UNIT_CASTER

        // A Hunter pet-ability trainer wrapper: effect[0] is LEARN_SPELL but targets the PET
        // (TARGET_PET = 5), not the caster. cmangos leaves learnedSpell = the wrapper here; the
        // client recolors the row off the wrapper. The old unconditional trigger[0] preference
        // wrongly flipped these to the trigger.
        let mut pet_wrapper = sample_spell();
        pet_wrapper.id = 5001;
        pet_wrapper.effect = [36, 0, 0];
        pet_wrapper.effect_trigger_spell = [9999, 0, 0];
        pet_wrapper.implicit_target_a = [5, 0, 0]; // TARGET_PET

        // A wrapper whose real LEARN_SPELL sits at index 1 while effect[0] is a non-learn effect
        // that happens to carry a trigger. Only the self-targeted LEARN_SPELL at index 1 counts.
        let mut effect0_trigger = sample_spell();
        effect0_trigger.id = 5002;
        effect0_trigger.effect = [3, 36, 0]; // effect[0] is not LEARN_SPELL
        effect0_trigger.effect_trigger_spell = [4321, 5679, 0];
        effect0_trigger.implicit_target_a = [1, 1, 0];

        // trigger[0] == 0 → resolves off the later self-targeted LEARN_SPELL trigger.
        let mut no_trigger0 = sample_spell();
        no_trigger0.id = 5003;
        no_trigger0.effect = [0, 36, 0];
        no_trigger0.effect_trigger_spell = [0, 8888, 0];
        no_trigger0.implicit_target_a = [0, 1, 0]; // TARGET_NONE, TARGET_UNIT_CASTER

        let store =
            SpellStore::from_templates([standard, pet_wrapper, effect0_trigger, no_trigger0]);

        assert_eq!(
            store.learned_spell(5000),
            1234,
            "standard self-cast wrapper resolves to its trigger"
        );
        assert_eq!(
            store.learned_spell(5001),
            5001,
            "pet-targeted learn wrapper stays the wrapper (not the trigger)"
        );
        assert_eq!(
            store.learned_spell(5002),
            5679,
            "only the self-targeted LEARN_SPELL effect counts, ignoring effect[0]'s stray trigger"
        );
        assert_eq!(
            store.learned_spell(5003),
            8888,
            "trigger[0] == 0 resolves off the later self-targeted LEARN_SPELL"
        );
    }

    /// A one-effect aura spell, as `SpellStacker::IsStackableSpell` needs to see it: a live
    /// `Effect` alongside the `EffectApplyAuraName` (an aura name with a zero effect is DBC junk the
    /// reference skips outright).
    fn aura_spell(id: u32, kind: u32) -> SpellTemplate {
        let mut spell = sample_spell();
        spell.id = id;
        spell.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        spell.apply_aura = [kind, 0, 0];
        spell
    }

    /// Two casts of one spell from different casters coexist per the same-spell arm of
    /// `IsSpellStackableWithSpellForDifferentCasters`: a periodic-damage aura always does, a leech
    /// only against a
    /// non-player-controlled target, and a positive CLASS buff never does (the `multirank` guard —
    /// `SpellFamilyName` and `SpellFamilyFlags` both non-zero is what makes a spell "player").
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp
    /// `SpellStacker::IsSpellStackableWithSpellForDifferentCasters`
    #[test]
    fn cross_caster_stacking_follows_the_aura_kind() {
        // Arrange / Act / Assert
        let dot = aura_spell(172, 3); // SPELL_AURA_PERIODIC_DAMAGE
        assert!(stacks_across_casters(&dot, true));
        assert!(stacks_across_casters(&dot, false));

        let mut buff = aura_spell(1243, 29); // SPELL_AURA_MOD_STAT
        buff.family_name = SPELLFAMILY_PRIEST;
        buff.family_flags = 0x08;
        assert!(
            !stacks_across_casters(&buff, false),
            "two priests' Fortitude share one holder"
        );

        let leech = aura_spell(689, 53); // SPELL_AURA_PERIODIC_LEECH
        assert!(stacks_across_casters(&leech, false), "stacks on a creature");
        assert!(
            !stacks_across_casters(&leech, true),
            "but not on a player-controlled target"
        );
    }

    /// The stack-rule aura kinds and spell attributes are read by NUMBER; a constant declared with
    /// the wrong value silently routes a different aura through the wrong arm while a name search
    /// reports the rule handled.
    ///
    /// upstream: classic/src/game/Spells/SpellAuraDefines.h `AuraType` +
    /// classic/src/game/Spells/SpellDefines.h + classic/src/game/Server/DBCEnums.h
    #[test]
    fn the_stacking_constants_match_the_upstream_enums() {
        // Arrange / Act / Assert — the arms whose misidentification would change which buffs coexist.
        assert_eq!(stack_aura::MOD_STAT, 29, "SPELL_AURA_MOD_STAT");
        assert_eq!(stack_aura::MOD_RESISTANCE, 22, "SPELL_AURA_MOD_RESISTANCE");
        assert_eq!(
            stack_aura::MOD_ATTACK_POWER,
            99,
            "SPELL_AURA_MOD_ATTACK_POWER"
        );
        assert_eq!(stack_aura::MOD_SHAPESHIFT, 36, "SPELL_AURA_MOD_SHAPESHIFT");
        assert_eq!(stack_aura::MOUNTED, 78, "SPELL_AURA_MOUNTED");
        assert_eq!(
            stack_aura::MOD_HEALING_PCT,
            118,
            "SPELL_AURA_MOD_HEALING_PCT"
        );
        assert_eq!(
            stack_aura::MOD_HEALING_DONE,
            135,
            "SPELL_AURA_MOD_HEALING_DONE"
        );
        assert_eq!(
            stack_aura::MELEE_ATTACK_POWER_ATTACKER_BONUS,
            165,
            "SPELL_AURA_MELEE_ATTACK_POWER_ATTACKER_BONUS"
        );
        assert_eq!(stack_aura::AOE_CHARM, 177, "SPELL_AURA_AOE_CHARM");
        assert_eq!(SPELL_ATTR_IS_ABILITY, 0x10, "SPELL_ATTR_IS_ABILITY");
        assert_eq!(
            SPELL_ATTR_NO_AURA_CANCEL, 0x8000_0000,
            "SPELL_ATTR_NO_AURA_CANCEL"
        );
        assert_eq!(
            SPELL_ATTR_EX_AURA_UNIQUE, 0x800,
            "SPELL_ATTR_EX_AURA_UNIQUE"
        );
        assert_eq!(
            SPELL_ATTR_EX2_NOT_AN_ACTION, 0x1000_0000,
            "SPELL_ATTR_EX2_NOT_AN_ACTION"
        );
        assert_eq!(
            SPELL_ATTR_EX3_DOT_STACKING_RULE, 0x80,
            "SPELL_ATTR_EX3_DOT_STACKING_RULE"
        );
        assert_eq!(SPELLFAMILY_POTION, 13, "SPELLFAMILY_POTION");
        // `spell_group` id 3 is "Well Fed" in the live 1.12 data, and the reference hardcodes it.
        assert_eq!(WELL_FED_GROUP_ID, 3, "SpellGroupId::WELL_FED");
    }

    /// `SPELL_ATTR_EX3_DOT_STACKING_RULE` ("create a separate (de)buff stack for each caster") is
    /// the one attribute that overrides the same-spell arm, and it is what makes two warlocks' Curse
    /// of Agony tick independently.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp
    /// `SpellStacker::IsSpellStackableWithSpellForDifferentCasters`
    #[test]
    fn the_dot_stacking_attribute_forces_per_caster_holders() {
        // Arrange: a positive class buff, which the `multirank` guard would otherwise merge.
        let mut buff = aura_spell(1243, 29);
        buff.family_name = SPELLFAMILY_PRIEST;
        buff.family_flags = 0x08;
        assert!(!stacks_across_casters(&buff, true));

        // Act
        buff.attributes_ex3 |= SPELL_ATTR_EX3_DOT_STACKING_RULE;

        // Assert
        assert!(stacks_across_casters(&buff, true));
    }

    /// A pair with no similar effect never conflicts, whatever else the two spells share.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarAuraEffect`
    #[test]
    fn spells_with_no_similar_aura_effect_always_stack() {
        // Arrange
        let store = SpellStore::empty();
        let stat = aura_spell(1243, 29);
        let resist = aura_spell(465, 22);

        // Act / Assert
        assert!(store.is_spell_stackable_with_spell(&stat, &resist, true));
        assert!(store.is_spell_stackable_with_spell(&resist, &stat, true));
    }

    /// A potion is exempt from the whole rule table, so an elixir never displaces a class buff that
    /// moves the same stat.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (the `SPELLFAMILY_POTION` short-circuit)
    #[test]
    fn a_potion_stacks_with_everything() {
        // Arrange: the same MOD_STAT shape that would otherwise be separated by the scroll rule.
        let store = SpellStore::empty();
        let mut class_buff = aura_spell(1243, 29);
        class_buff.family_name = SPELLFAMILY_PRIEST;
        class_buff.family_flags = 0x08;
        class_buff.dispel = 1;
        let mut elixir = aura_spell(11405, 29);
        elixir.dispel = 1;
        assert!(
            !store.is_spell_stackable_with_spell(&class_buff, &elixir, true),
            "an uncategorized buff of the same stat is separated"
        );

        // Act
        elixir.family_name = SPELLFAMILY_POTION;

        // Assert
        assert!(store.is_spell_stackable_with_spell(&class_buff, &elixir, true));
    }

    #[test]
    fn rolled_aura_value_preserves_a_negative_reduction() {
        // Resurrection sickness's MOD_PERCENT_STAT (80) effect: base_points −76, a 1-sided die.
        // The rolled value must stay negative (a −% reduction) rather than clamp to 0 — the modifier
        // reader restores it with `cast_signed`. Regression: `effect_value` returned `u32`, so
        // `u32::try_from(−75)` floored to 0 and res-sickness silently dropped its stat/damage cut.
        let mut spell = sample_spell();
        spell.apply_aura = [80, 0, 0];
        spell.base_points = [-76, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.die_sides = [1, 0, 0];

        // Act
        let rolled = rolled_aura_values(&spell, 0, 60, &mut rand::rng());

        // Assert: kind rides slot 0; value is −76 + (1d1 → 1) = −75, preserved through the u32 wire form.
        assert_eq!(rolled[0].0, 80, "the aura kind rides slot 0");
        assert_eq!(
            rolled[0].1.cast_signed(),
            -75,
            "the −76% reduction survives instead of flooring to 0"
        );
    }

    /// `IsPositiveSpell` → `IsPositiveEffect` has NO `SPELL_ATTR_AURA_IS_DEBUFF` arm: that flag is
    /// read only by `IsPositiveAuraEffect` (the holder polarity). Weakened Soul 6788 — attr
    /// `0x4000000`, `APPLY_AURA`(77) on the neutral `TARGET_UNIT` (25) — is therefore a POSITIVE
    /// spell upstream, which is what lets it land on a totem (`Totem::IsImmuneToSpellEffect`
    /// strips only non-positive aura effects).
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsPositiveEffect` (:1156-1209),
    /// `IsPositiveAuraEffect` (:1211-1215), `IsPositiveSpell` (:1257-1266)
    #[test]
    fn is_positive_spell_ignores_aura_is_debuff_like_upstream() {
        let mut weakened_soul = sample_spell();
        weakened_soul.id = 6788;
        weakened_soul.attributes = SPELL_ATTR_AURA_IS_DEBUFF;
        weakened_soul.effect = [6, 0, 0]; // APPLY_AURA
        weakened_soul.apply_aura = [77, 0, 0]; // MECHANIC_IMMUNITY
        weakened_soul.implicit_target_a = [25, 0, 0]; // TARGET_UNIT (neutral)
        weakened_soul.implicit_target_b = [0, 0, 0];

        assert!(
            is_positive_spell(&weakened_soul),
            "IsPositiveSpell does not read SPELL_ATTR_AURA_IS_DEBUFF"
        );
        assert!(
            !is_positive_aura_holder(&weakened_soul),
            "IsPositiveAuraEffect does — the debuff row is unchanged"
        );
    }

    /// The persistent-area target pair is enumerated by the dynamic object, not by the cast: every
    /// 1.12 slot naming `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DYNOBJ_LOC` (28, 88 slots) or
    /// `…_FRIEND_AOE_AT_DYNOBJ_LOC` (29, one slot) is a `PERSISTENT_AREA_AURA`, a `SPECIAL_DEST`
    /// effect whose cast-time units are `executionless`. What decides whom the ground effect then
    /// lands on is `DynamicObject::m_positive = IsPositiveEffect(spell, effIndex)`, which reads the
    /// mode's filter column: 28 is `TARGET_HARMFUL`, so Blizzard (10) sweeps attackable units; 29
    /// is `TARGET_HELPFUL`, so the Alterac Valley Tower Buff (23467, `TARGET_LOCATION_CASTER_DEST` /
    /// 29) sweeps assistable ones.
    ///
    /// upstream: classic/src/game/Entities/DynamicObject.cpp `DynamicObject::Create` (:106),
    /// classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper` (:238-250),
    /// classic/src/game/Spells/SpellTargets.cpp `SpellTargetInfoTable` (:61-62)
    #[test]
    fn the_dynobject_modes_take_their_polarity_from_the_target_filter() {
        /// `SPELL_EFFECT_PERSISTENT_AREA_AURA`.
        const PERSISTENT_AREA_AURA: i32 = 27;
        let mut blizzard = sample_spell();
        blizzard.id = 10;
        blizzard.effect = [PERSISTENT_AREA_AURA, 0, 0];
        blizzard.apply_aura = [3, 0, 0]; // PERIODIC_DAMAGE
        blizzard.implicit_target_a = [28, 0, 0];
        blizzard.implicit_target_b = [0, 0, 0];
        let mut tower_buff = sample_spell();
        tower_buff.id = 23_467;
        tower_buff.effect = [PERSISTENT_AREA_AURA, 0, 0];
        tower_buff.apply_aura = [4, 0, 0]; // DUMMY
        tower_buff.implicit_target_a = [18, 0, 0];
        tower_buff.implicit_target_b = [29, 0, 0];

        assert!(
            !is_positive_effect_index(&blizzard, 0),
            "mode 28 is TARGET_HARMFUL: Blizzard's dynamic object sweeps enemies"
        );
        assert!(
            is_positive_effect_index(&tower_buff, 0),
            "mode 29 is TARGET_HELPFUL: the Tower Buff's dynamic object sweeps allies"
        );
        assert!(
            effect_discards_unit_targets(PERSISTENT_AREA_AURA),
            "a persistent area aura never runs on the units its cast gathered"
        );
    }

    /// The effects whose `requiredTarget` never reaches `FillUnitTargets`, sampled across every
    /// type: the summons on mode 36 (`SUMMON_WILD`, `SUMMON_GUARDIAN`) discard their units, while
    /// `LEAP` (`TARGET_TYPE_UNIT_DEST`), `SCHOOL_DAMAGE` (`_UNIT`), `RESURRECT` (`_CORPSE`, which
    /// falls through to the unit arm) and the `TARGET_TYPE_DYNAMIC` `DUMMY` consume them.
    ///
    /// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellEffectInfoTable` (:99-228)
    #[test]
    fn effects_that_discard_unit_targets_follow_the_required_target_column() {
        for effect in [0, 7, 27, 28, 33, 41, 42, 53, 74, 86, 112, 127] {
            assert!(
                effect_discards_unit_targets(effect),
                "effect {effect} never fills unit targets"
            );
        }
        for effect in [1, 2, 3, 5, 6, 18, 29, 32, 35, 64, 77, 113] {
            assert!(
                !effect_discards_unit_targets(effect),
                "effect {effect} consumes unit targets"
            );
        }
    }

    /// A trigger effect (`TRIGGER_SPELL` 64 / `TRIGGER_MISSILE` 32) is judged by the spell it
    /// triggers, not by its own target modes: a parent aimed at an enemy that triggers a friendly
    /// buff is positive, and a parent aimed at the caster that triggers an enemy-targeted debuff is
    /// negative. Only one layer is peeked, and a self-trigger is ignored.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsPositiveEffectTargetMode` (:1109-1131)
    #[test]
    fn a_trigger_effect_takes_the_triggered_spells_positivity() {
        let mut buff = sample_spell();
        buff.id = 9_101;
        buff.effect = [6, 0, 0];
        buff.implicit_target_a = [21, 0, 0]; // TARGET_UNIT_FRIEND
        let mut debuff = sample_spell();
        debuff.id = 9_102;
        debuff.effect = [6, 0, 0];
        debuff.implicit_target_a = [6, 0, 0]; // TARGET_UNIT_ENEMY
        let mut to_buff = sample_spell();
        to_buff.id = 9_103;
        to_buff.effect = [64, 0, 0];
        to_buff.effect_trigger_spell = [9_101, 0, 0];
        to_buff.implicit_target_a = [6, 0, 0];
        let mut to_debuff = sample_spell();
        to_debuff.id = 9_104;
        to_debuff.effect = [32, 0, 0];
        to_debuff.effect_trigger_spell = [9_102, 0, 0];
        to_debuff.implicit_target_a = [1, 0, 0];
        let mut to_self = sample_spell();
        to_self.id = 9_105;
        to_self.effect = [64, 0, 0];
        to_self.effect_trigger_spell = [9_105, 0, 0];
        to_self.implicit_target_a = [6, 0, 0];
        let store = SpellStore::from_templates([buff, debuff, to_buff, to_debuff, to_self]);
        let positive = |id: u32| is_positive_spell(store.get(id).expect("seeded"));

        assert!(
            positive(9_103),
            "an enemy-aimed trigger of a friendly buff is positive"
        );
        assert!(
            !positive(9_104),
            "a self-aimed trigger of an enemy debuff is negative"
        );
        assert!(
            positive(9_105),
            "a self-trigger ignores its own target modes"
        );
    }

    #[test]
    fn auto_repeat_classifier_reads_the_ex2_bit() {
        // Arrange: a plain spell, and one carrying SPELL_ATTR_EX2_AUTO_REPEAT.
        let plain = sample_spell();
        let mut auto = sample_spell();
        auto.attributes_ex2 = SPELL_ATTR_EX2_AUTO_REPEAT;

        // Act / Assert
        assert!(
            !is_auto_repeat(&plain),
            "an ordinary spell is not auto-repeat"
        );
        assert!(
            is_auto_repeat(&auto),
            "the EX2 bit marks Auto Shot / wand Shoot"
        );
    }

    #[test]
    fn casting_cancels_auto_repeat_reads_the_ex3_bit() {
        // Arrange: most instants don't cancel auto-repeat; the flagged ones do.
        let keeps = sample_spell();
        let mut cancels = sample_spell();
        cancels.attributes_ex3 = SPELL_ATTR_EX3_CASTING_CANCELS_AUTOREPEAT;

        // Act / Assert
        assert!(
            !cancels_auto_repeat(&keeps),
            "Hunter's Mark keeps Auto Shot ticking"
        );
        assert!(
            cancels_auto_repeat(&cancels),
            "a flagged cast tears it down"
        );
    }

    #[test]
    fn aura_only_debuffs_are_classified_negative() {
        // A friendly-target aura (TARGET_UNIT_FRIEND = 21) is a buff.
        let mut buff = sample_spell();
        buff.effect = [6, 0, 0]; // APPLY_AURA
        buff.implicit_target_a = [21, 0, 0];
        assert!(is_positive_spell(&buff), "friendly-target aura is a buff");

        // A self-target aura (TARGET_UNIT_CASTER = 1) is a buff.
        let mut self_buff = sample_spell();
        self_buff.effect = [6, 0, 0];
        self_buff.implicit_target_a = [1, 0, 0];
        assert!(is_positive_spell(&self_buff), "self aura is a buff");

        // An aura-only slow/curse on an enemy target (TARGET_UNIT_ENEMY = 6) is a debuff even
        // though it deals no direct damage — the bug the SpellTargetInfoTable port fixes.
        let mut curse = sample_spell();
        curse.effect = [6, 0, 0];
        curse.apply_aura = [33, 0, 0]; // MOD_DECREASE_SPEED
        curse.implicit_target_a = [6, 0, 0];
        assert!(!is_positive_spell(&curse), "enemy-target aura is a debuff");

        // An explicitly debuff-flagged aura on a neutral target is a debuff HOLDER, but the
        // spell-wide rule (IsPositiveSpell) ignores the flag.
        let mut flagged = sample_spell();
        flagged.effect = [6, 0, 0];
        flagged.implicit_target_a = [25, 0, 0]; // TARGET_UNIT (neutral)
        flagged.attributes = SPELL_ATTR_AURA_IS_DEBUFF;
        assert!(
            !is_positive_aura_holder(&flagged),
            "AURA_IS_DEBUFF marks a debuff holder"
        );

        // A passive aura on a harmful target stays positive (the ice-block-strips-passives guard).
        let mut passive = sample_spell();
        passive.effect = [6, 0, 0];
        passive.implicit_target_a = [6, 0, 0];
        passive.attributes = SPELL_ATTR_PASSIVE;
        assert!(
            is_positive_spell(&passive),
            "passive negative-target aura stays positive"
        );
    }

    #[test]
    fn single_target_spell_flags_player_crowd_control() {
        // Fear is always single-target (no family flags needed).
        let mut fear = sample_spell();
        fear.mechanic = 5; // MECHANIC_FEAR
        assert!(is_single_target_spell(&fear));

        // Polymorph (mechanic 17) is single-target only for a player cast (family + flags set).
        let mut sheep = sample_spell();
        sheep.mechanic = 17; // MECHANIC_POLYMORPH
        sheep.family_name = 3; // SPELLFAMILY_MAGE
        sheep.family_flags = 0x0100_0000;
        assert!(is_single_target_spell(&sheep), "player Polymorph");

        let mut creature_poly = sample_spell();
        creature_poly.mechanic = 17;
        assert!(
            !is_single_target_spell(&creature_poly),
            "creature Polymorph (no family) is not single-target"
        );

        // An AoE crowd-control is never single-target.
        let mut aoe_fear = sample_spell();
        aoe_fear.mechanic = 5;
        aoe_fear.implicit_target_a = [16, 0, 0]; // an AoE target id
        assert!(!is_single_target_spell(&aoe_fear));
    }

    #[test]
    fn delayed_spell_needs_positive_speed_and_no_channel() {
        let mut spell = sample_spell();
        assert!(!is_delayed(&spell), "an instant spell does not travel");

        spell.speed = 24.0;
        assert!(is_delayed(&spell), "a speed>0 spell travels");

        // A channeled spell never travels even with a speed.
        spell.attributes_ex = 0x44;
        assert!(
            !is_delayed(&spell),
            "channels resolve at channel end, not in flight"
        );
    }

    #[test]
    fn triggered_cast_visibility_follows_visual_speed_and_channel() {
        let mut spell = sample_spell();
        // A normal (non-triggered) cast is always shown.
        assert!(is_need_send_to_client(&spell, false));
        // A no-visual triggered cast is suppressed.
        assert!(!is_need_send_to_client(&spell, true));

        // A visual makes a triggered cast visible.
        spell.spell_visual = 5;
        assert!(is_need_send_to_client(&spell, true));

        // A traveling triggered cast (Arcane Missiles trigger) is visible.
        let mut traveling = sample_spell();
        traveling.speed = 24.0;
        assert!(is_need_send_to_client(&traveling, true));
    }

    #[test]
    fn ranged_attribute_marks_ammo_carrying_casts() {
        let mut spell = sample_spell();
        assert!(!is_ranged(&spell), "a melee spell carries no ammo");

        spell.attributes = SPELL_ATTR_USES_RANGED_SLOT;
        assert!(is_ranged(&spell), "a ranged-slot spell carries ammo");
    }

    /// Which abilities measure their hit table on the caster's weapon skill. A ranged-damage-class
    /// ability that neither requires a weapon nor uses the ranged slot — Blind (2094), Net (6533),
    /// Throw Rock (4164), 54 rows in all — is measured on the caster's level cap instead, so an
    /// unmaxed dagger line costs a rogue's Blind nothing.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellUseWeaponSkill` (:1500)
    #[test]
    fn only_weapon_drawing_abilities_are_measured_on_the_weapon_skill() {
        // Arrange: a ranged-damage-class ability with neither weapon requirement nor ranged slot.
        let mut blind = sample_spell();
        blind.dmg_class = DAMAGE_CLASS_RANGED;
        blind.equipped_item_class = -1;
        blind.attributes = 0;

        // Act + Assert: the non-weapon arm.
        assert!(!is_spell_use_weapon_skill(&blind));

        // A melee-damage-class ability always draws on the weapon.
        let mut sinister_strike = blind.clone();
        sinister_strike.dmg_class = DAMAGE_CLASS_MELEE;
        assert!(is_spell_use_weapon_skill(&sinister_strike));

        // So does a ranged one that uses the ranged slot (Aimed Shot)…
        let mut aimed_shot = blind.clone();
        aimed_shot.attributes = SPELL_ATTR_USES_RANGED_SLOT;
        assert!(is_spell_use_weapon_skill(&aimed_shot));

        // …or one that simply requires a weapon to be equipped.
        let mut weapon_gated = blind.clone();
        weapon_gated.equipped_item_class = 2;
        assert!(is_spell_use_weapon_skill(&weapon_gated));
    }

    #[test]
    fn ranged_slot_attribute_is_bit_one_not_the_stealth_bit() {
        // Regression: the flag is bit 1 (0x2, "all ranged abilities"), not 0x0002_0000 — which is
        // SPELL_ATTR_ONLY_STEALTHED. Masking the wrong bit made `is_ranged` miss Auto Shot entirely
        // and match stealth spells instead. upstream: SpellDefines.h.
        assert_eq!(SPELL_ATTR_USES_RANGED_SLOT, 0x0000_0002);

        let mut auto_shot = sample_spell();
        auto_shot.attributes = 0x0000_0002;
        assert!(
            is_ranged(&auto_shot),
            "the literal ranged-slot bit reads as ranged"
        );

        let mut stealth_spell = sample_spell();
        stealth_spell.attributes = 0x0002_0000; // SPELL_ATTR_ONLY_STEALTHED
        assert!(
            !is_ranged(&stealth_spell),
            "a stealth-only spell is not ranged"
        );
    }

    #[test]
    fn level_penalty_scales_only_below_twenty() {
        let mut spell = sample_spell();

        spell.spell_level = 1;
        assert!(
            (level_penalty(&spell) - (1.0 - 19.0 * 0.0375)).abs() < 1e-6,
            "level 1"
        );
        spell.spell_level = 20;
        assert!(
            (level_penalty(&spell) - 1.0).abs() < 1e-6,
            "level 20 is full"
        );
        spell.spell_level = 0;
        assert!(
            (level_penalty(&spell) - 1.0).abs() < 1e-6,
            "level 0 is full"
        );
    }

    #[test]
    fn weapon_effects_fold_flat_into_percent() {
        // Arrange: a +10 flat weapon effect and a 150% weapon-percent effect, deterministic rolls.
        // A weapon ability is melee damage class, so the weapon roll is added.
        let mut spell = sample_spell();
        spell.dmg_class = DAMAGE_CLASS_MELEE;
        spell.effect = [EFFECT_WEAPON_DAMAGE, EFFECT_WEAPON_PERCENT_DAMAGE, 0];
        spell.base_points = [10, 150, 0];

        // Act: weapon roll of 100.
        let outcome = spells_execute_with(&spell, 100);

        // Assert: fold = (10 × 1.5) + 100 × 1.5 = 165, not the per-slot 110 + 150 = 260.
        assert_eq!(outcome.weapon_damage, 165);
    }

    #[test]
    fn require_target_follows_the_implicit_unit_targets() {
        // A spell with a unit target (TARGET_UNIT_ENEMY=6) requires the forwarded target.
        let mut enemy = sample_spell();
        enemy.implicit_target_a = [6, 0, 0];
        assert!(is_spell_require_target(&enemy));
        // A self/caster spell (TARGET_SELF=1, not in the unit-target set) self-resolves.
        let mut self_buff = sample_spell();
        self_buff.implicit_target_a = [1, 0, 0];
        self_buff.implicit_target_b = [0, 0, 0];
        assert!(!is_spell_require_target(&self_buff));
    }

    #[test]
    fn slice_and_dice_holds_its_aura_on_the_caster_despite_the_enemy_dummy() {
        // Real 1.12 Spell.dbc row for Slice and Dice (5171/6774): a dummy on the victim plus the
        // melee-haste aura on the rogue. The mixed target set is exactly why a whole-spell
        // "self only" test is not enough — that one reports false here.
        const EFFECT_DUMMY: i32 = 3;
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut snd = sample_spell();
        snd.effect = [EFFECT_DUMMY, EFFECT_APPLY_AURA, 0];
        snd.implicit_target_a = [6, TARGET_UNIT_CASTER, 0]; // TARGET_UNIT_ENEMY, TARGET_UNIT_CASTER
        snd.implicit_target_b = [0; 3];

        assert!(
            aura_effects_target_caster(&snd),
            "the only aura effect is caster-targeted, so the holder goes on the rogue"
        );
        assert!(
            !is_only_self_target(&snd),
            "the enemy-targeted dummy keeps this off the whole-spell self-only path"
        );
    }

    #[test]
    fn single_effect_self_buff_holds_its_aura_on_the_caster() {
        // Blade Flurry (13877) / Sprint / Evasion shape: one APPLY_AURA on TARGET_UNIT_CASTER.
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut blade_flurry = sample_spell();
        blade_flurry.effect = [EFFECT_APPLY_AURA, 0, 0];
        blade_flurry.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        blade_flurry.implicit_target_b = [0; 3];

        assert!(aura_effects_target_caster(&blade_flurry));
    }

    #[test]
    fn enemy_targeted_aura_stays_on_the_struck_unit() {
        // Fireball's shape: direct damage plus a TARGET_UNIT_ENEMY DoT aura. The aura must NOT be
        // redirected to the caster — this is the regression guard on the redirect.
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut fireball = sample_spell();
        fireball.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_APPLY_AURA, 0];
        fireball.implicit_target_a = [6, 6, 0];
        fireball.implicit_target_b = [0; 3];

        assert!(!aura_effects_target_caster(&fireball));
    }

    #[test]
    fn mixed_aura_targets_keep_the_struck_unit() {
        // Health Funnel / Mind Control shape: two aura effects disagreeing on their target. Placing
        // one holder per unit needs a real per-effect target map, so this narrow resolution declines
        // rather than collapsing both onto the caster.
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut funnel = sample_spell();
        funnel.effect = [EFFECT_APPLY_AURA, EFFECT_APPLY_AURA, 0];
        funnel.implicit_target_a = [5, TARGET_UNIT_CASTER, 0];
        funnel.implicit_target_b = [0; 3];

        assert!(!aura_effects_target_caster(&funnel));
    }

    #[test]
    fn a_spell_with_no_aura_effect_is_not_redirected() {
        // Eviscerate: damage plus a caster-side dummy, no APPLY_AURA at all. Nothing to redirect.
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        const EFFECT_DUMMY: i32 = 3;
        let mut eviscerate = sample_spell();
        eviscerate.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_DUMMY, 0];
        eviscerate.implicit_target_a = [6, TARGET_UNIT_CASTER, 0];
        eviscerate.implicit_target_b = [0; 3];

        assert!(!aura_effects_target_caster(&eviscerate));
    }

    #[test]
    fn a_finisher_scales_its_duration_across_the_combo_range() {
        // Slice and Dice's real `SpellDuration.dbc` row 185: 6000ms base, 21000ms max. The reported
        // symptom was a flat ~6s regardless of the points spent.
        const BASE: u32 = 6000;
        const MAX: u32 = 21000;
        assert_eq!(combo_scaled_duration(BASE, MAX, 0), 6000);
        assert_eq!(combo_scaled_duration(BASE, MAX, 1), 9000);
        assert_eq!(combo_scaled_duration(BASE, MAX, 2), 12000);
        assert_eq!(
            combo_scaled_duration(BASE, MAX, 5),
            21000,
            "5 points reaches the row maximum"
        );
        // Rupture's row 553 scales to a different ceiling.
        assert_eq!(combo_scaled_duration(6000, 16000, 5), 16000);
    }

    #[test]
    fn a_duration_row_without_headroom_is_left_alone() {
        // Most auras have max == base; combo points must not stretch them.
        assert_eq!(combo_scaled_duration(30000, 30000, 5), 30000);
        // A malformed row with max below base must not underflow.
        assert_eq!(combo_scaled_duration(30000, 10000, 5), 30000);
    }

    #[test]
    fn combo_points_above_five_do_not_over_scale_a_duration() {
        // The divisor is a fixed 5; a hypothetical 6-point state must still cap at the row maximum.
        assert_eq!(combo_scaled_duration(6000, 21000, 7), 21000);
    }

    #[test]
    fn slice_and_dice_splits_its_dummy_from_its_self_buff() {
        // The real 1.12 row: a dummy on the victim (TARGET_UNIT_ENEMY) and the haste aura on the
        // rogue (TARGET_UNIT_CASTER). Each effect must go to its own unit.
        const EFFECT_DUMMY: i32 = 3;
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut snd = sample_spell();
        snd.effect = [EFFECT_DUMMY, EFFECT_APPLY_AURA, 0];
        snd.implicit_target_a = [6, TARGET_UNIT_CASTER, 0];
        snd.implicit_target_b = [0; 3];

        let (caster_mask, target_mask) = split_effects_by_caster_target(&snd, &[]);
        assert_eq!(caster_mask, 0b010, "only the aura effect goes to the rogue");
        assert_eq!(target_mask, 0b001, "the dummy stays on the victim");
    }

    #[test]
    fn an_untargeted_aura_effect_falls_back_to_the_caster() {
        // `EffectImplicitTargetA == TARGET_NONE` does not mean "use the packet target": upstream
        // consults the effect kind's `defaultTarget`, and APPLY_AURA's is TARGET_UNIT_CASTER. The
        // 30 rows shaped like this (Gun Specialization, Savage Fury, Camouflage) are passives that
        // would otherwise be handed to whatever the caster had selected.
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut passive = sample_spell();
        passive.effect = [EFFECT_APPLY_AURA, 0, 0];
        passive.implicit_target_a = [TARGET_NONE; 3];
        passive.implicit_target_b = [TARGET_NONE; 3];

        let (caster_mask, target_mask) = split_effects_by_caster_target(&passive, &[]);
        assert_eq!(caster_mask, 0b001, "APPLY_AURA defaults to the caster");
        assert_eq!(target_mask, 0);
    }

    #[test]
    fn an_untargeted_damage_effect_stays_on_the_victim() {
        // The same fallback sends SCHOOL_DAMAGE to TARGET_UNIT_ENEMY, not to the caster — the
        // default table is per effect kind, not a blanket "self".
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        let mut spell = sample_spell();
        spell.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        spell.implicit_target_a = [TARGET_NONE; 3];
        spell.implicit_target_b = [TARGET_NONE; 3];

        let (caster_mask, target_mask) = split_effects_by_caster_target(&spell, &[]);
        assert_eq!(caster_mask, 0, "damage must never default onto the caster");
        assert_eq!(target_mask, 0b001);
    }

    #[test]
    fn a_caster_effect_with_a_second_target_stays_on_the_packet_target() {
        // Slot B is resolved independently upstream and would add a second unit. This port keeps one
        // unit per effect, so a populated B must not be silently dropped by claiming the whole
        // effect for the caster.
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut spell = sample_spell();
        spell.effect = [EFFECT_APPLY_AURA, 0, 0];
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        spell.implicit_target_b = [15, 0, 0]; // an area scheme in slot B

        let (caster_mask, target_mask) = split_effects_by_caster_target(&spell, &[]);
        assert_eq!(caster_mask, 0);
        assert_eq!(target_mask, 0b001);
    }

    /// `SPELL_EFFECT_LEARN_SPELL` (36) and `SPELL_EFFECT_SKILL_STEP` (44), the two effects of every
    /// profession/riding "teach" spell. upstream: classic/src/game/Spells/SpellEffectDefines.h.
    const EFFECT_LEARN_SPELL: i32 = 36;
    const EFFECT_SKILL_STEP: i32 = 44;

    /// Journeyman Blacksmith (2021), the trainer's teach spell: `LEARN_SPELL` 3100 + `SKILL_STEP`
    /// (Blacksmithing, step 2), neither naming a target. `SKILL_STEP`'s `requiredTarget` is
    /// `TARGET_TYPE_UNKNOWN`, so `FillTargetMap` resolves its `defaultTarget` (`TARGET_UNIT`) into a
    /// unit list it then never hands to `FillUnitTargets` — the effect reaches nobody, and the skill
    /// arrives with the learned spell's own `SPELL_EFFECT_SKILL` instead. The learn effect still
    /// lands on the packet target.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:576-584, the switch at
    /// :600 has no `TARGET_TYPE_UNKNOWN` arm) + SpellTargets.cpp `SpellEffectInfoTable[44]`
    #[test]
    fn an_untargeted_skill_step_reaches_no_unit() {
        let mut teach = sample_spell();
        teach.id = 2021;
        teach.effect = [EFFECT_LEARN_SPELL, EFFECT_SKILL_STEP, 0];
        teach.implicit_target_a = [TARGET_NONE; 3];
        teach.implicit_target_b = [TARGET_NONE; 3];

        let (caster_mask, target_mask) = split_effects_by_caster_target(&teach, &[]);
        assert_eq!(caster_mask, 0);
        assert_eq!(target_mask, 0b001, "only LEARN_SPELL reaches the trainee");
    }

    /// Expert Cook (19886), the cookbook's spell: `LEARN_SPELL` + `SKILL_STEP`, both on
    /// `TARGET_UNIT_CASTER`. The second effect's identical single-unit target is folded into the
    /// first effect's target mask at load, so `SKILL_STEP` runs on the reader through `LEARN_SPELL`'s
    /// unit list. Silithyst Cap Reward (31247) is the same fold for its `SPELL_EFFECT_122`.
    ///
    /// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:366-420,
    /// `data.targetMask[effIdxSource][rightSource] |= (1 << effIdxTarget)`)
    #[test]
    fn a_skill_step_sharing_the_learn_effects_caster_target_runs_on_the_caster() {
        let mut book = sample_spell();
        book.id = 19886;
        book.effect = [EFFECT_LEARN_SPELL, EFFECT_SKILL_STEP, 0];
        book.implicit_target_a = [TARGET_UNIT_CASTER, TARGET_UNIT_CASTER, 0];
        book.implicit_target_b = [TARGET_NONE; 3];
        assert_eq!(
            split_effects_by_caster_target(&book, &[]),
            (0b011, 0),
            "both effects land on the reader"
        );

        let mut cap = sample_spell();
        cap.id = 31247;
        cap.effect = [77, 122, 0]; // SCRIPT_EFFECT, SPELL_EFFECT_122
        cap.implicit_target_a = [TARGET_UNIT_CASTER, TARGET_UNIT_CASTER, 0];
        cap.implicit_target_b = [TARGET_NONE; 3];
        assert_eq!(split_effects_by_caster_target(&cap, &[]), (0b011, 0));
    }

    /// Every `TARGET_TYPE_UNKNOWN` kind but `SKILL_STEP` (and the empty slot 0) is bound to
    /// `Spell::EffectUnused` upstream, so the two folds the 1.12 data carries — zzOLDCritical Shot
    /// (1492)'s `GUARANTEE_HIT` and Silithyst Cap Reward (31247)'s `SPELL_EFFECT_122`, both riding a
    /// `TARGET_UNIT_CASTER` slot — run a handler that does nothing. The port's effect dispatch must
    /// treat them as handled no-ops, not report them as unported. `THREAT_ALL` (zzOLDBrainwash
    /// 8127/8194, a lone effect on `TARGET_UNIT_ENEMY`) is unused too: no other path (script, aura
    /// or proc) reaches it, so dropping its packet target lost nothing.
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `SpellEffects[]` (:62-187)
    #[test]
    fn the_unknown_typed_effects_other_than_skill_step_are_upstream_no_ops() {
        for kind in [4, 12, 13, 14, 15, 48, 49, 51, 52, 65, 66, 91, 122] {
            assert_eq!(
                effect_required_target(kind),
                EffectTargetType::Unknown,
                "kind {kind}"
            );
            assert!(effect_is_unused(kind), "kind {kind} is EffectUnused");
        }
        // The remaining EffectUnused kinds, whatever their target type.
        for kind in [78, 81, 93, 126, 127, 128, 129] {
            assert!(effect_is_unused(kind), "kind {kind} is EffectUnused");
        }
        // SKILL_STEP has a real handler (EffectLearnSkill); slot 0 is EffectNULL, not Unused.
        assert!(!effect_is_unused(EFFECT_SKILL_STEP));
        assert!(!effect_is_unused(0));
        // EffectEmpty kinds are a separate table entry.
        assert!(!effect_is_unused(20));
    }

    /// Princess Summons Portal (13912): a lone `SPELL_EFFECT_PORTAL` (12, `TARGET_TYPE_UNKNOWN`) on
    /// targets 17/30. With no earlier effect to fold into, its units are gathered and discarded.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:600-681)
    #[test]
    fn a_lone_unknown_typed_effect_reaches_no_unit_even_with_targets() {
        let mut portal = sample_spell();
        portal.id = 13912;
        portal.effect = [12, 0, 0];
        portal.implicit_target_a = [17, 0, 0];
        portal.implicit_target_b = [30, 0, 0];
        assert_eq!(split_effects_by_caster_target(&portal, &[]), (0, 0));
    }

    /// An area target folds a later effect only when both effects gather the same area: a
    /// different `EffectRadiusIndex` keeps the second effect's own (discarded) list, and a script
    /// target folds only when its `spell_script_target` rows admit both effect indices alike.
    /// upstream: classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:395-411) +
    /// `CheckBoundsEqualForEffects`
    #[test]
    fn an_area_target_folds_an_unknown_effect_only_over_an_identical_gather() {
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        const EFFECT_SCRIPT_EFFECT: i32 = 77;
        // TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC
        let mut nova = sample_spell();
        nova.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_SKILL_STEP, 0];
        nova.implicit_target_a = [15, 15, 0];
        nova.implicit_target_b = [TARGET_NONE; 3];
        nova.radius_index = [13, 13, 0];
        assert_eq!(split_effects_by_caster_target(&nova, &[]), (0, 0b011));
        nova.radius_index = [13, 8, 0];
        assert_eq!(split_effects_by_caster_target(&nova, &[]), (0, 0b001));

        // TARGET_UNIT_SCRIPT_NEAR_CASTER
        let mut scripted = sample_spell();
        scripted.effect = [EFFECT_SCRIPT_EFFECT, EFFECT_SKILL_STEP, 0];
        scripted.implicit_target_a = [38, 38, 0];
        scripted.implicit_target_b = [TARGET_NONE; 3];
        let row = |inverse_effect_mask| ScriptTarget {
            kind: 1,
            target_entry: 1,
            inverse_effect_mask,
        };
        assert_eq!(
            split_effects_by_caster_target(&scripted, &[row(0)]),
            (0, 0b011),
            "rows open to both effects fold the second into the first"
        );
        assert_eq!(
            split_effects_by_caster_target(&scripted, &[row(0b010)]),
            (0, 0b001),
            "a row barred from effect 1 keeps its list apart"
        );
    }

    #[test]
    fn only_the_two_upstream_triggers_are_deferred() {
        // Upstream defers exactly Ruthlessness and Seal Fate. Setup (15250) also grants a point but
        // procs on dodge/parry rather than on a cast, so deferring it would strand the point.
        let mut ruthlessness = sample_spell();
        ruthlessness.id = 14157;
        let mut seal_fate = sample_spell();
        seal_fate.id = 14189;
        let mut setup = sample_spell();
        setup.id = 15250;

        assert!(grants_combo_points(&ruthlessness));
        assert!(grants_combo_points(&seal_fate));
        assert!(!grants_combo_points(&setup), "Setup must fire inline");
    }

    #[test]
    fn a_self_heal_resolves_entirely_onto_the_caster() {
        // Desperate Prayer's shape: one HEAL on TARGET_UNIT_CASTER. Cast with an enemy selected, the
        // whole spell must still resolve onto the caster.
        const EFFECT_HEAL: i32 = 10;
        let mut prayer = sample_spell();
        prayer.effect = [EFFECT_HEAL, 0, 0];
        prayer.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        prayer.implicit_target_b = [0; 3];

        let (caster_mask, target_mask) = split_effects_by_caster_target(&prayer, &[]);
        assert_eq!(caster_mask, 0b001);
        assert_eq!(target_mask, 0, "nothing is left for the selected unit");
    }

    #[test]
    fn an_enemy_spell_keeps_every_effect_on_the_packet_target() {
        // Fireball: damage plus an enemy-targeted DoT. The split must not move either effect.
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut fireball = sample_spell();
        fireball.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_APPLY_AURA, 0];
        fireball.implicit_target_a = [6, 6, 0];
        fireball.implicit_target_b = [0; 3];

        let (caster_mask, target_mask) = split_effects_by_caster_target(&fireball, &[]);
        assert_eq!(caster_mask, 0, "nothing is redirected to the caster");
        assert_eq!(target_mask, 0b011);
    }

    /// Thunderfury's real effect layout: the resistance debuff jumps to five enemies, while the
    /// 300-damage bolt and the cyclone slow have no chain count and so stay on the primary. Taking
    /// the highest chain count across the spell instead sent damage and the slow to all five —
    /// every bot in a brawl ended up cycloned.
    /// upstream: `Spell::FillTargetMap` — `chainTargetCount[i]` is per effect index.
    #[test]
    fn a_chain_spell_only_jumps_the_effects_that_carry_a_chain_count() {
        const EFFECT_APPLY_AURA: i32 = 6;
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        const EFFECT_TRIGGER_SPELL: i32 = 64;
        let mut thunderfury = sample_spell();
        // effect 0: -25 nature resistance, chaining to 5; effect 1: 300 damage; effect 2: cyclone.
        thunderfury.effect = [
            EFFECT_APPLY_AURA,
            EFFECT_SCHOOL_DAMAGE,
            EFFECT_TRIGGER_SPELL,
        ];
        thunderfury.effect_chain_target = [5, 0, 0];

        // The primary takes all three effects.
        assert_eq!(
            effects_reaching_chain_index(&thunderfury, 0),
            0b111,
            "the primary target is damaged, debuffed and cycloned"
        );
        // Every jump takes the debuff alone.
        for jump in 1..5 {
            assert_eq!(
                effects_reaching_chain_index(&thunderfury, jump),
                0b001,
                "jump {jump} carries only the resistance debuff"
            );
        }
        // The chain is five long, so there is no sixth link.
        assert_eq!(
            effects_reaching_chain_index(&thunderfury, 5),
            0,
            "nothing reaches past the fifth target"
        );
    }

    /// A spell whose effects all chain together (Chain Lightning: one damage effect) is unchanged,
    /// and so is an ordinary single-target spell — every effect reaches link 0.
    #[test]
    fn a_uniform_chain_and_a_plain_spell_keep_every_effect() {
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut chain_lightning = sample_spell();
        chain_lightning.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        chain_lightning.effect_chain_target = [3, 0, 0];
        assert_eq!(effects_reaching_chain_index(&chain_lightning, 2), 0b001);

        let mut fireball = sample_spell();
        fireball.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_APPLY_AURA, 0];
        fireball.effect_chain_target = [0; 3];
        assert_eq!(
            effects_reaching_chain_index(&fireball, 0),
            0b011,
            "a non-chain cast lands every effect on its one target"
        );
    }

    /// Chain Heal (1064) chains off a `TARGET_UNIT_FRIEND_CHAIN_HEAL` (45) enumerator, which maps
    /// to the friendly `SCHEME_LOWEST_HP_CHAIN` walk. Treating "chains" as "is an offensive spell"
    /// meant the shaman's flagship raid heal landed on one target and never bounced. Chain
    /// Lightning's `TARGET_UNIT_ENEMY` (6) takes the hostile nearest-first walk, and a plain
    /// single-target spell takes neither.
    /// upstream: `SpellTargets.cpp`'s enumerator → `SCHEME_*` table.
    #[test]
    fn a_friendly_chain_takes_the_lowest_hp_walk() {
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        const EFFECT_HEAL: i32 = 10;

        let mut chain_heal = sample_spell();
        chain_heal.effect = [EFFECT_HEAL, 0, 0];
        chain_heal.implicit_target_a = [TARGET_UNIT_FRIEND_CHAIN_HEAL, 0, 0];
        chain_heal.effect_chain_target = [3, 0, 0];
        assert_eq!(
            chain_scheme(&chain_heal),
            Some((ChainScheme::LowestHp, 3)),
            "Chain Heal bounces to the most wounded ally, three targets in all"
        );

        let mut chain_lightning = sample_spell();
        chain_lightning.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        chain_lightning.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        chain_lightning.effect_chain_target = [3, 0, 0];
        assert_eq!(
            chain_scheme(&chain_lightning),
            Some((ChainScheme::Closest, 3))
        );

        let mut fireball = sample_spell();
        fireball.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        fireball.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        fireball.effect_chain_target = [0; 3];
        assert_eq!(chain_scheme(&fireball), None, "a plain nuke does not chain");

        // Thunderfury's shape: the chain lives on effect 1, not effect 0 — the scheme must be read
        // off the effect that actually carries the chain count.
        let mut thunderfury = sample_spell();
        thunderfury.effect = [EFFECT_SCHOOL_DAMAGE, 6, 0];
        thunderfury.implicit_target_a = [TARGET_UNIT_CASTER, TARGET_UNIT_ENEMY, 0];
        thunderfury.effect_chain_target = [0, 5, 0];
        assert_eq!(
            chain_scheme(&thunderfury),
            Some((ChainScheme::Closest, 5)),
            "the chaining effect's own enumerator picks the walk"
        );
    }

    /// Chain Lightning (spell 421: `EffectChainTarget = 3`, `DmgMultiplier = 0.7`, implicit target
    /// A `TARGET_UNIT_ENEMY`) loses 30% of its damage per jump — the primary takes 100%, the first
    /// jump 70%, the second 49%. Chain Heal (1064) halves per jump off its
    /// `TARGET_UNIT_FRIEND_CHAIN_HEAL` effect. Without the falloff every link of a chain cast hits
    /// for full value, which is a large damage inflation on the shaman's core nuke.
    /// upstream: `Spell::InitializeDamageMultipliers` + `Spell::ExecuteEffects`.
    #[test]
    fn a_chain_cast_loses_damage_on_every_jump() {
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        const EFFECT_HEAL: i32 = 10;
        const EFFECT_WEAPON_PERCENT_DAMAGE: i32 = 31;
        let mut chain_lightning = sample_spell();
        chain_lightning.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        chain_lightning.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        chain_lightning.effect_chain_target = [3, 0, 0];
        chain_lightning.dmg_multiplier = [0.7, 0.0, 0.0];

        assert!(
            (chain_damage_falloff(&chain_lightning, 0, 0) - 1.0).abs() < 1e-6,
            "the primary target takes full damage"
        );
        assert!(
            (chain_damage_falloff(&chain_lightning, 0, 1) - 0.7).abs() < 1e-6,
            "the first jump takes 70%"
        );
        assert!(
            (chain_damage_falloff(&chain_lightning, 0, 2) - 0.49).abs() < 1e-6,
            "the second jump takes 49%"
        );

        let mut chain_heal = sample_spell();
        chain_heal.effect = [EFFECT_HEAL, 0, 0];
        chain_heal.implicit_target_a = [TARGET_UNIT_FRIEND_CHAIN_HEAL, 0, 0];
        chain_heal.effect_chain_target = [3, 0, 0];
        chain_heal.dmg_multiplier = [0.5, 0.0, 0.0];
        assert!(
            (chain_damage_falloff(&chain_heal, 0, 2) - 0.25).abs() < 1e-6,
            "Chain Heal's second bounce heals for a quarter"
        );

        // Cleave (20691): a WEAPON_PERCENT_DAMAGE chain of 5 at 0.66 per link. The landing scales
        // its weapon term off the weapon effect's own slot.
        let mut cleave = sample_spell();
        cleave.effect = [EFFECT_WEAPON_PERCENT_DAMAGE, 0, 0];
        cleave.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        cleave.effect_chain_target = [5, 0, 0];
        cleave.dmg_multiplier = [0.66, 0.0, 0.0];
        assert_eq!(cleave.first_weapon_effect(), 0);
        assert!(
            (chain_damage_falloff(&cleave, cleave.first_weapon_effect(), 1) - 0.66).abs() < 1e-6,
            "a weapon-percent chain falls off too"
        );
    }

    /// The `DmgMultiplier` column serves two unrelated purposes. Only an effect upstream puts in
    /// `m_applyMultiplierMask` — implicit target A `TARGET_UNIT_ENEMY`/`TARGET_UNIT_FRIEND_CHAIN_HEAL`
    /// *and* `EffectChainTarget > 1` — carries a chain falloff; Ferocious Bite's 2.5 energy rider
    /// and a plain `TARGET_UNIT` chain must not scale anything.
    /// upstream: `Spell::InitializeDamageMultipliers`.
    #[test]
    fn only_a_chain_flagged_effect_carries_a_falloff() {
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        // Ferocious Bite: DmgMultiplier 2.5 as an energy rider, no chain at all.
        let mut bite = sample_spell();
        bite.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        bite.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        bite.effect_chain_target = [0; 3];
        bite.dmg_multiplier = [2.5, 0.0, 0.0];
        assert!(
            (chain_damage_falloff(&bite, 0, 1) - 1.0).abs() < 1e-6,
            "a non-chain DmgMultiplier is not a falloff"
        );

        // A chain count on a `TARGET_UNIT` (25) enumerator is not in the multiplier mask.
        let mut random_chain = sample_spell();
        random_chain.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        random_chain.implicit_target_a = [TARGET_UNIT, 0, 0];
        random_chain.effect_chain_target = [3, 0, 0];
        random_chain.dmg_multiplier = [0.7, 0.0, 0.0];
        assert!(
            (chain_damage_falloff(&random_chain, 0, 1) - 1.0).abs() < 1e-6,
            "only TARGET_UNIT_ENEMY / TARGET_UNIT_FRIEND_CHAIN_HEAL chains fall off"
        );

        // An empty effect slot never scales anything.
        let mut thunderfury = sample_spell();
        thunderfury.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        thunderfury.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_ENEMY, 0];
        thunderfury.effect_chain_target = [0, 5, 0];
        thunderfury.dmg_multiplier = [0.0, 0.5, 0.0];
        assert!(
            (chain_damage_falloff(&thunderfury, 1, 1) - 1.0).abs() < 1e-6,
            "an absent effect carries no falloff"
        );
    }

    #[test]
    fn a_masked_landing_only_sees_its_own_aura_effects() {
        const EFFECT_DUMMY: i32 = 3;
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut snd = sample_spell();
        snd.effect = [EFFECT_DUMMY, EFFECT_APPLY_AURA, 0];

        assert!(
            mask_has_aura(&snd, 0b010),
            "the aura slot is in the caster's mask"
        );
        assert!(
            !mask_has_aura(&snd, 0b001),
            "the victim's mask carries only the dummy, so it must build no holder"
        );
    }

    #[test]
    fn slice_and_dice_is_a_buff_despite_its_enemy_targeted_dummy() {
        // The reported symptom: Slice and Dice showed in the DEBUFF row. Its dummy on the victim
        // makes the spell-wide rule call the whole spell negative, but the holder's polarity is
        // decided over the aura effect alone, which is caster-targeted and therefore positive.
        const EFFECT_DUMMY: i32 = 3;
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut snd = sample_spell();
        snd.effect = [EFFECT_DUMMY, EFFECT_APPLY_AURA, 0];
        snd.implicit_target_a = [6, TARGET_UNIT_CASTER, 0];
        snd.implicit_target_b = [0; 3];

        assert!(
            is_positive_aura_holder(&snd),
            "the caster-targeted aura effect makes this a buff"
        );
        assert!(
            !is_positive_spell(&snd),
            "the spell-wide rule still sees the enemy dummy — that is why the holder needs its own"
        );
    }

    #[test]
    fn an_enemy_targeted_aura_holder_is_a_debuff() {
        // A curse/slow shape: the aura effect itself is aimed at an enemy, so it is negative.
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut curse = sample_spell();
        curse.effect = [EFFECT_APPLY_AURA, 0, 0];
        curse.implicit_target_a = [6, 0, 0];
        curse.implicit_target_b = [0; 3];

        assert!(!is_positive_aura_holder(&curse));
    }

    #[test]
    fn the_debuff_attribute_still_forces_a_negative_holder() {
        // SPELL_ATTR_AURA_IS_DEBUFF overrides the target modes, as upstream does.
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut flagged = sample_spell();
        flagged.effect = [EFFECT_APPLY_AURA, 0, 0];
        flagged.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        flagged.implicit_target_b = [0; 3];
        flagged.attributes |= SPELL_ATTR_AURA_IS_DEBUFF;

        assert!(!is_positive_aura_holder(&flagged));
    }

    #[test]
    fn a_damage_spell_with_an_enemy_dot_keeps_a_negative_holder() {
        // Fireball: the DoT aura is itself enemy-targeted, so the holder stays a debuff. Guards
        // against the per-effect rule flipping ordinary damage-over-time into the buff row.
        const EFFECT_SCHOOL_DAMAGE: i32 = 2;
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut fireball = sample_spell();
        fireball.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_APPLY_AURA, 0];
        fireball.implicit_target_a = [6, 6, 0];
        fireball.implicit_target_b = [0; 3];

        assert!(!is_positive_aura_holder(&fireball));
    }

    #[test]
    fn ambush_scales_the_flat_bonus_by_two_and_a_half() {
        // Rogue Ambush (family flag 0x200): the flat bonus scales by 250%, not the weapon percent.
        let mut spell = sample_spell();
        spell.dmg_class = DAMAGE_CLASS_MELEE;
        spell.family_name = SPELLFAMILY_ROGUE;
        spell.family_flags = 0x0000_0200;
        spell.effect = [
            EFFECT_NORMALIZED_WEAPON_DMG,
            EFFECT_WEAPON_PERCENT_DAMAGE,
            0,
        ];
        spell.base_points = [40, 390, 0];

        // flat = 40 × 2.5 = 100 (NOT 40 × 3.9); weapon roll 100 × 3.9 = 390 → 490.
        let outcome = spells_execute_with(&spell, 100);
        assert_eq!(outcome.weapon_damage, 490);
    }

    #[test]
    fn a_magic_class_weapon_percent_spell_adds_only_its_flat_bonus() {
        // DmgClass NONE/MAGIC: the weapon roll is NOT added (only the flat bonus contributes).
        let mut spell = sample_spell();
        spell.dmg_class = 0; // SPELL_DAMAGE_CLASS_NONE
        spell.effect = [EFFECT_WEAPON_DAMAGE, EFFECT_WEAPON_PERCENT_DAMAGE, 0];
        spell.base_points = [10, 150, 0];

        // Only the flat bonus (10 × 1.5 = 15) lands; the weapon roll of 100 is gated out.
        let outcome = spells_execute_with(&spell, 100);
        assert_eq!(outcome.weapon_damage, 15);
    }

    #[test]
    fn ranked_effect_scales_base_by_caster_level() {
        // A Frostbolt-rank-1-shaped nuke: base 13, +0.6/level, spellLevel 1, capped at level 5.
        let mut spell = sample_spell();
        spell.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        spell.base_points = [13, 0, 0];
        spell.real_points_per_level = [0.6, 0.0, 0.0];
        spell.spell_level = 1;
        spell.base_level = 1;
        spell.max_level = 5;

        // At the base level there is no growth; at level 5, +floor((5-1)×0.6)=+2; above the cap it
        // stays at the level-5 value.
        assert_eq!(
            execute(
                &spell,
                0,
                0,
                1,
                1.0,
                ALL_EFFECTS,
                &|_, value| value,
                &mut rand::rng()
            )
            .school_damage,
            13
        );
        assert_eq!(
            execute(
                &spell,
                0,
                0,
                5,
                1.0,
                ALL_EFFECTS,
                &|_, value| value,
                &mut rand::rng()
            )
            .school_damage,
            15
        );
        assert_eq!(
            execute(
                &spell,
                0,
                0,
                10,
                1.0,
                ALL_EFFECTS,
                &|_, value| value,
                &mut rand::rng()
            )
            .school_damage,
            15
        );
    }

    /// `SPELL_EFFECT_HEALTH_LEECH` (9) deals its rolled magnitude as direct spell damage — upstream
    /// pushes it through `SpellNonMeleeDamageLog`, the same damage pipeline a school-damage effect
    /// takes. Death Coil (6789/17925/17926) is `effect1 = 9` + `effect2 = 6` (horror), so without
    /// this fold the spell lands its horror and hits for nothing at all.
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectHealthLeech`
    #[test]
    fn health_leech_effect_deals_its_rolled_damage() {
        // Arrange: a Death-Coil-rank-1-shaped spell (base points 286, one-sided die, leech ×1).
        let mut spell = sample_spell();
        spell.effect = [EFFECT_HEALTH_LEECH, 6, 0];
        spell.base_points = [286, 0, 0];
        spell.die_sides = [1, 0, 0];
        spell.effect_multiple_value = [1.0, 0.0, 0.0];

        // Act
        let outcome = execute(
            &spell,
            0,
            0,
            1,
            1.0,
            ALL_EFFECTS,
            &|_, value| value,
            &mut rand::rng(),
        );

        // Assert
        assert_eq!(
            outcome.school_damage, 286,
            "a health-leech effect must deal its magnitude as spell damage"
        );
    }

    /// The caster's heal-back is `damage dealt × EffectMultipleValue`, with the multiplier taken
    /// RAW. AURA 53 `PERIODIC_LEECH` substitutes 1.0 for a non-positive multiplier in its tick;
    /// `EffectHealthLeech` has no such default, so a leech effect carrying 0 heals nothing (one
    /// 1.12 spell does). Death Coil carries 1.0 and heals for the full damage.
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectHealthLeech`
    #[test]
    fn health_leech_heal_uses_the_raw_multiple_value() {
        // Death Coil's ×1.
        assert_eq!(health_leech_heal(286, 1.0), 286);
        // A fractional leech truncates, as `uint32(damage * multiplier)` does.
        assert_eq!(health_leech_heal(287, 0.5), 143);
        // ×2 and ×3 rows exist in the 1.12 data.
        assert_eq!(health_leech_heal(50, 3.0), 150);
        // A zero multiplier heals NOTHING — it must not fall back to 1.0 the way the periodic
        // leech aura's tick does.
        assert_eq!(
            health_leech_heal(400, 0.0),
            0,
            "EffectHealthLeech has no 1.0 default for a non-positive EffectMultipleValue"
        );
        // No damage dealt, no heal.
        assert_eq!(health_leech_heal(0, 1.0), 0);
    }

    /// `SPELL_EFFECT_ENVIRONMENTAL_DAMAGE` recomputes its magnitude from `CalculateSimpleValue` —
    /// base points PLUS base dice, with the die never rolled. Big Bonfire Damage (23485) carries
    /// `basePoints 19`, `baseDice 1`, `dieSides 6`, so every tick is exactly 20; taking the normal
    /// rolled path would scatter it across 20–25.
    /// upstream: classic/src/game/Server/DBCStructure.h `SpellEntry::CalculateSimpleValue`
    #[test]
    fn simple_effect_value_never_rolls_the_die() {
        // Arrange: Big Bonfire Damage's shape.
        let mut spell = sample_spell();
        spell.effect = [7, 0, 0];
        spell.base_points = [19, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.die_sides = [6, 0, 0];

        // Act + assert: fixed, and stable across repeats (a rolled value would scatter).
        for _ in 0..64 {
            assert_eq!(
                simple_effect_value(&spell, 0),
                20,
                "environmental damage is base points + base dice, never a die roll"
            );
        }
        // Intense Heat (20533): 712 + 1.
        spell.base_points = [712, 0, 0];
        spell.die_sides = [75, 0, 0];
        assert_eq!(simple_effect_value(&spell, 0), 713);
        // An out-of-range slot reads zero rather than panicking.
        assert_eq!(simple_effect_value(&spell, 7), 0);
    }

    /// The leech slot is found wherever the effect sits, and a spell without one reports `None`.
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectHealthLeech`
    #[test]
    fn health_leech_slot_finds_the_effect() {
        let mut spell = sample_spell();
        spell.effect = [EFFECT_HEALTH_LEECH, 6, 0];
        assert_eq!(health_leech_slot(&spell), Some(0));
        spell.effect = [EFFECT_SCHOOL_DAMAGE, 0, EFFECT_HEALTH_LEECH];
        assert_eq!(health_leech_slot(&spell), Some(2));
        spell.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
        assert_eq!(health_leech_slot(&spell), None);
    }

    fn warrior_state(attack_power: f32, shield_block: u32) -> CasterCombatState {
        CasterCombatState {
            attack_power,
            combo_points: 0,
            energy: 0,
            shield_block,
            is_player: true,
        }
    }

    #[test]
    fn bloodthirst_replaces_damage_with_attack_power_percent() {
        // Arrange: Bloodthirst rank 1 — icon 38, warrior flag 0x2000000, base 44 = 44% of AP.
        let mut spell = sample_spell();
        spell.family_name = SPELLFAMILY_WARRIOR;
        spell.family_flags = 0x0200_0000;
        spell.icon_id = 38;
        let state = warrior_state(500.0, 0);

        // Act
        let rider = school_damage_family_rider(&spell, 44, 0, &state);

        // Assert: damage = 44 × 500 / 100 = 220, energy untouched.
        assert_eq!(rider.damage, 220);
        assert!(!rider.consume_all_energy);
    }

    #[test]
    fn shield_slam_adds_shield_block_value() {
        // Arrange: Shield Slam — icon 413, warrior flag 0x2000000.
        let mut spell = sample_spell();
        spell.family_name = SPELLFAMILY_WARRIOR;
        spell.family_flags = 0x0200_0000;
        spell.icon_id = 413;
        let state = warrior_state(0.0, 137);

        // Act
        let rider = school_damage_family_rider(&spell, 250, 0, &state);

        // Assert: damage += shield block value.
        assert_eq!(rider.damage, 250 + 137);
    }

    #[test]
    fn eviscerate_adds_attack_power_per_combo_point() {
        // Arrange: Eviscerate — rogue flag 0x20000, 4 combo points, AP 600.
        let mut spell = sample_spell();
        spell.family_name = SPELLFAMILY_ROGUE;
        spell.family_flags = 0x0002_0000;
        let state = CasterCombatState {
            attack_power: 600.0,
            combo_points: 4,
            energy: 0,
            shield_block: 0,
            is_player: true,
        };

        // Act
        let rider = school_damage_family_rider(&spell, 300, 0, &state);

        // Assert: damage += AP × combo × 0.03 = 600 × 4 × 0.03 = 72.
        assert_eq!(rider.damage, 300 + 72);
    }

    #[test]
    fn eviscerate_skips_the_bonus_for_a_non_player_caster() {
        // The AP/combo bonus is player-only (TYPEID_PLAYER gate).
        let mut spell = sample_spell();
        spell.family_name = SPELLFAMILY_ROGUE;
        spell.family_flags = 0x0002_0000;
        let state = CasterCombatState {
            attack_power: 600.0,
            combo_points: 4,
            energy: 0,
            shield_block: 0,
            is_player: false,
        };

        let rider = school_damage_family_rider(&spell, 300, 0, &state);

        assert_eq!(rider.damage, 300);
    }

    #[test]
    fn ferocious_bite_dumps_energy_and_adds_attack_power_per_combo() {
        // Arrange: Ferocious Bite — druid flag 0x800000, visual 6587, DmgMultiplier 2.5, 80 energy,
        // 5 combo points, AP 1000.
        let mut spell = sample_spell();
        spell.family_name = SPELLFAMILY_DRUID;
        spell.family_flags = 0x0080_0000;
        spell.spell_visual = 6587;
        spell.dmg_multiplier = [2.5, 0.0, 0.0];
        let state = CasterCombatState {
            attack_power: 1000.0,
            combo_points: 5,
            energy: 80,
            shield_block: 0,
            is_player: true,
        };

        // Act
        let rider = school_damage_family_rider(&spell, 200, 0, &state);

        // Assert: damage += energy × 2.5 (= 200) + AP × 0.03 × 5 (= 150); energy is dumped.
        assert_eq!(rider.damage, 200 + 200 + 150);
        assert!(rider.consume_all_energy);
    }

    #[test]
    fn a_plain_spell_passes_through_the_family_rider_unchanged() {
        // A generic nuke (no family rider) is returned verbatim.
        let mut spell = sample_spell();
        spell.family_name = SPELLFAMILY_GENERIC;
        let state = warrior_state(500.0, 100);

        let rider = school_damage_family_rider(&spell, 123, 0, &state);

        assert_eq!(rider.damage, 123);
        assert!(!rider.consume_all_energy);
    }

    #[test]
    fn flat_and_percent_mana_cost_add() {
        // Arrange: a mana spell with both a flat cost and a percent-of-create-mana cost.
        let mut player = Player::test_dummy();
        player.base_mana = 1000;
        player.max_power = 1000;
        let mut spell = sample_spell();
        spell.power_type = 0;
        spell.mana_cost = 50;
        spell.mana_cost_percent = 10; // 10% of 1000 = 100.

        // Act: no cost-modifier auras held, so the aura terms contribute nothing.
        let cost = power_cost(&player, &spell, &crate::auras::AuraBook::default());

        // Assert: the flat 50 and the percent 100 add, rather than the percent replacing the flat.
        assert_eq!(cost, 150);
    }

    #[test]
    fn use_all_mana_drains_the_whole_pool() {
        // Arrange: Lay on Hands-style USE_ALL_MANA over a partially-spent pool.
        let mut player = Player::test_dummy();
        // A paladin: `USE_ALL_MANA` reads the MANA pool, which a warrior does not have.
        player.class = 2;
        player.power = 137;
        let mut spell = sample_spell();
        spell.power_type = 0;
        spell.mana_cost = 5;
        spell.attributes_ex = SPELL_ATTR_EX_USE_ALL_MANA;

        // Act
        let cost = power_cost(&player, &spell, &crate::auras::AuraBook::default());

        // Assert: the entire current power is spent, ignoring the flat field.
        assert_eq!(cost, 137);
    }

    /// The cast gate reads the pool the spell's `powerType` names, whatever the caster's class:
    /// a druid in Cat Form casts Claw (energy 45) on its energy, and Maul (rage 150) on its rage.
    /// The druid's mana neither lets an unaffordable feral spell through nor blocks an affordable
    /// one, and `USE_ALL_MANA` / percent costs price against the same pool.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckPower` (:6396-6399) and
    /// `Spell::CalculatePowerCost` (:6318-6348)
    #[test]
    fn the_cast_gate_reads_the_spells_own_power_pool() {
        let dbc = Dbc::empty();
        let mut druid = Player::test_dummy();
        druid.class = 11;
        druid.shapeshift_form = 1;
        druid.power = 0; // no mana at all
        druid.max_power = 1000;
        druid.off_power = [200, 100];
        let mut claw = sample_spell();
        claw.power_type = 3;
        claw.mana_cost = 45;
        claw.equipped_item_class = -1;
        let mut maul = claw.clone();
        maul.power_type = 1;
        maul.mana_cost = 150;

        assert!(
            plan(&dbc, &druid, &claw, 45).is_ok(),
            "100 energy pays Claw"
        );
        assert!(plan(&dbc, &druid, &maul, 150).is_ok(), "20 rage pays Maul");
        druid.off_power = [100, 40];
        druid.power = 1000;
        assert_eq!(
            plan(&dbc, &druid, &claw, 45).err(),
            Some(CastFail::NoPower),
            "a full mana bar does not pay an energy cost"
        );
        assert_eq!(
            plan(&dbc, &druid, &maul, 150).err(),
            Some(CastFail::NoPower)
        );

        // `USE_ALL_MANA` drains the spell's own pool, a percent cost prices off its maximum.
        let mut all = claw.clone();
        all.attributes_ex = SPELL_ATTR_EX_USE_ALL_MANA;
        assert_eq!(
            power_cost(&druid, &all, &crate::auras::AuraBook::default()),
            40
        );
        let mut pct = claw.clone();
        pct.mana_cost = 0;
        pct.mana_cost_percent = 10;
        assert_eq!(
            power_cost(&druid, &pct, &crate::auras::AuraBook::default()),
            10,
            "10% of the 100-energy ceiling"
        );
    }

    #[test]
    fn health_cost_prices_against_health_pools() {
        // Arrange: a health-typed spell with a percent cost.
        let mut player = Player::test_dummy();
        player.health = 500;
        player.base_health = 400;
        let mut spell = sample_spell();
        spell.power_type = POWER_HEALTH;
        spell.mana_cost = 30;
        spell.mana_cost_percent = 25; // 25% of create-health 400 = 100.

        // Act
        let cost = power_cost(&player, &spell, &crate::auras::AuraBook::default());

        // Assert: flat 30 + 25% of base_health 400 = 130, drawn from the health pool.
        assert_eq!(cost, 130);
    }

    /// The two power-cost aura kinds are read by NUMBER out of the handler table, so a constant
    /// declared with the wrong value silently prices every spell as if the aura were absent.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp (the `Aura::AuraHandler` table rows 72/73)
    #[test]
    fn the_power_cost_aura_ids_match_the_upstream_handler_table() {
        // Arrange / Act / Assert — SpellAuras.cpp:133/134.
        assert_eq!(
            AURA_MOD_POWER_COST_SCHOOL_PCT, 72,
            "SPELL_AURA_MOD_POWER_COST_SCHOOL_PCT"
        );
        assert_eq!(
            AURA_MOD_POWER_COST_SCHOOL, 73,
            "SPELL_AURA_MOD_POWER_COST_SCHOOL"
        );
    }

    /// A caster carrying `SPELL_AURA_MOD_POWER_COST_SCHOOL` (73) whose misc school mask covers the
    /// spell's school pays the flat modifier on top of the base cost — Burst of Knowledge (15646)
    /// and the Focus enchants (5816-5929) are all negative amounts, so the spell gets cheaper.
    #[test]
    fn a_flat_school_cost_aura_moves_the_base_price() {
        // Arrange: a 150-mana arcane (school 6) spell under a −20 all-magic flat cost aura.
        let mut player = Player::test_dummy();
        player.base_mana = 1000;
        player.max_power = 1000;
        let mut spell = sample_spell();
        spell.power_type = 0;
        spell.school = 6;
        spell.mana_cost = 150;
        // misc 126 = SPELL_SCHOOL_MASK_SPELL (every school but physical), as spell 12854/15646/18820.
        let auras = cost_aura_book(
            player.guid,
            [(AURA_MOD_POWER_COST_SCHOOL, 126, -20), (0, 0, 0), (0, 0, 0)],
        );

        // Act
        let cost = power_cost(&player, &spell, &auras);

        // Assert
        assert_eq!(cost, 130);
    }

    /// The flat aura is per-school: a mask that does not cover the spell's school contributes
    /// nothing (upstream reads only `UNIT_FIELD_POWER_COST_MODIFIER + GetFirstSchoolInMask(...)`,
    /// and the handler only writes the fields whose bit the misc mask carries).
    #[test]
    fn a_flat_cost_aura_for_another_school_leaves_the_price_alone() {
        // Arrange: a frost (school 4) aura against an arcane (school 6) spell.
        let mut player = Player::test_dummy();
        player.base_mana = 1000;
        player.max_power = 1000;
        let mut spell = sample_spell();
        spell.power_type = 0;
        spell.school = 6;
        spell.mana_cost = 150;
        let auras = cost_aura_book(
            player.guid,
            [(AURA_MOD_POWER_COST_SCHOOL, 16, -20), (0, 0, 0), (0, 0, 0)],
        );

        // Act / Assert
        assert_eq!(power_cost(&player, &spell, &auras), 150);
    }

    /// Lucifron's Curse (19703, aura 72 misc 127 amount +100) doubles every power cost of the
    /// cursed raider — the live Molten Core carrier of `SPELL_AURA_MOD_POWER_COST_SCHOOL_PCT`.
    #[test]
    fn lucifrons_curse_doubles_the_power_cost() {
        // Arrange
        let mut player = Player::test_dummy();
        let mut spell = sample_spell();
        spell.power_type = 0;
        spell.school = 5; // shadow — the mask is 127 (all schools) so any school matches.
        spell.mana_cost = 200;
        player.base_mana = 1000;
        player.max_power = 1000;
        let auras = cost_aura_book(
            player.guid,
            [
                (AURA_MOD_POWER_COST_SCHOOL_PCT, 127, 100),
                (0, 0, 0),
                (0, 0, 0),
            ],
        );

        // Act
        let cost =
            power_cost_multiplied(power_cost(&player, &spell, &auras), &player, &spell, &auras);

        // Assert
        assert_eq!(cost, 400);
    }

    /// The ORDER is load-bearing: upstream adds the flat aura-73 modifier, then lets
    /// `SPELLMOD_COST` in, and only then scales by the aura-72 multiplier. Scaling before the flat
    /// terms would over-charge a cursed caster with a cost-reduction talent.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CalculatePowerCost`
    #[test]
    fn the_flat_cost_aura_and_the_spellmod_both_land_before_the_percent_one() {
        // Arrange: a 100-mana spell, a −20 flat cost aura, a −10 flat SPELLMOD_COST talent, and a
        // +100% cost curse.
        let mut player = Player::test_dummy();
        player.base_mana = 1000;
        player.max_power = 1000;
        let mut spell = sample_spell();
        spell.power_type = 0;
        spell.school = 6;
        spell.mana_cost = 100;
        let auras = cost_aura_book(
            player.guid,
            [
                (AURA_MOD_POWER_COST_SCHOOL, 126, -20),
                (AURA_MOD_POWER_COST_SCHOOL_PCT, 126, 100),
                (0, 0, 0),
            ],
        );

        // Act: the caller's SPELLMOD_COST pass sits between the two aura terms.
        let base = power_cost(&player, &spell, &auras);
        let modded = base - 10;
        let cost = power_cost_multiplied(modded, &player, &spell, &auras);

        // Assert: (100 − 20 − 10) × 2 = 140, not (100 − 20) × 2 − 10 = 150.
        assert_eq!(base, 80);
        assert_eq!(cost, 140);
    }

    /// `SPELL_ATTR_EX_USE_ALL_MANA` returns before the aura terms are ever read: Lay on Hands
    /// drains exactly the pool, curse or no curse.
    #[test]
    fn use_all_mana_ignores_the_cost_auras() {
        // Arrange
        let mut player = Player::test_dummy();
        // A paladin: `USE_ALL_MANA` reads the MANA pool, which a warrior does not have.
        player.class = 2;
        player.power = 137;
        let mut spell = sample_spell();
        spell.power_type = 0;
        spell.school = 1;
        spell.attributes_ex = SPELL_ATTR_EX_USE_ALL_MANA;
        let auras = cost_aura_book(
            player.guid,
            [
                (AURA_MOD_POWER_COST_SCHOOL, 127, -50),
                (AURA_MOD_POWER_COST_SCHOOL_PCT, 127, 100),
                (0, 0, 0),
            ],
        );

        // Act / Assert: the flat aura does not trim it, and the multiplier is the caller's separate
        // step (which `CheckPower` never reaches for a drain-all spell either).
        assert_eq!(power_cost(&player, &spell, &auras), 137);
    }

    /// `spell_threat`'s rank rules: higher ranks with no row take the first rank's (Faerie Fire's
    /// 108 threat reaches 778/9749/9907), a rank with its own row keeps it, and a custom-rank row
    /// without flat threat is dropped.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellThreats`
    /// (`SpellRankHelper::RecordRank` / `FillHigherRanks`)
    #[test]
    fn threat_rows_fill_higher_ranks_from_the_first() {
        let node = |first: u32, rank: u8| ChainNode {
            prev: 0,
            first,
            req: 0,
            rank,
        };
        let chain: HashMap<u32, ChainNode> = [
            (770, node(770, 1)),
            (778, node(770, 2)),
            (9749, node(770, 3)),
            (9907, node(770, 4)),
            (100, node(100, 1)),
            (101, node(100, 2)),
        ]
        .into_iter()
        .collect();
        let row = |flat: i32| ThreatMod {
            flat,
            multiplier: 1.0,
            ap_bonus: 0.0,
            inverse_effect_mask: 0,
        };
        let mut rows: HashMap<u32, ThreatMod> = [
            (770, row(108)),
            (9907, row(200)),
            (100, row(5)),
            (101, row(0)),
        ]
        .into_iter()
        .collect();

        fill_threat_ranks(&mut rows, &chain);

        let flat = |spell: u32| rows.get(&spell).map(|row| row.flat);
        assert_eq!(flat(778), Some(108));
        assert_eq!(flat(9749), Some(108));
        assert_eq!(flat(9907), Some(200), "a custom rank keeps its own row");
        assert_eq!(
            flat(101),
            Some(5),
            "a 0-threat custom rank is dropped and then filled from rank 1"
        );
    }

    /// A rank chained only by the DBC ability pass still inherits its first rank's `spell_threat`
    /// row: hunter-pet Growl's only row sits on rank 1 (2649, 415 threat), and ranks 2-7 reach the
    /// chain through `SkillLineAbility`, folded in after the table loads.
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellThreats` (:1082-1086),
    /// run after `LoadSpellChains` and its ability pass
    #[test]
    fn a_dbc_chained_rank_inherits_its_first_ranks_threat_row() {
        const GROWL_R1: u32 = 2649;
        const GROWL_R2: u32 = 14916;
        const GROWL_R7: u32 = 14921;
        let mut store = SpellStore::empty();
        store.insert_threat_mod(
            GROWL_R1,
            ThreatMod {
                flat: 415,
                multiplier: 1.0,
                ap_bonus: 0.0,
                inverse_effect_mask: 0,
            },
        );

        store.augment_chains([(GROWL_R1, GROWL_R2), (GROWL_R2, GROWL_R7)].into_iter());

        assert_eq!(store.threat_mod(GROWL_R2).map(|row| row.flat), Some(415));
        assert_eq!(
            store.threat_mod(GROWL_R7).map(|row| row.flat),
            Some(415),
            "Growl rank 7 adds rank 1's flat threat"
        );
    }

    #[test]
    fn cast_threat_adds_flat_and_attack_power_components() {
        // upstream: HandleThreatSpells — threat = entry.threat + ap_bonus * attack_power.
        let modifier = ThreatMod {
            flat: 100,
            multiplier: 1.0,
            ap_bonus: 0.5,
            inverse_effect_mask: 0,
        };

        // With 400 attack power: 100 + 0.5 * 400 = 300.
        assert!((modifier.cast_threat(400.0) - 300.0).abs() < 1e-3);
        // A pure flat row ignores attack power.
        let flat_only = ThreatMod {
            flat: 90,
            multiplier: 1.0,
            ap_bonus: 0.0,
            inverse_effect_mask: 0,
        };
        assert!((flat_only.cast_threat(400.0) - 90.0).abs() < 1e-3);
    }

    /// Runs `execute` with a fixed seed-free RNG (the sample uses 0-width dice, so no randomness).
    fn spells_execute_with(spell: &SpellTemplate, weapon_roll: u32) -> CastOutcome {
        // No physical-damage-done aura → a TOTAL_PCT of 1.0.
        execute(
            spell,
            weapon_roll,
            0,
            1,
            1.0,
            ALL_EFFECTS,
            &|_, value| value,
            &mut rand::rng(),
        )
    }

    /// The partial-resist wheel is gated on the SCHOOL plus the `canResist` argument, never on the
    /// damage class being `SPELL_DAMAGE_CLASS_MAGIC`. Both halves are load-bearing, and each is
    /// pinned by a live `vanilla.spell_template` row measured 2026-08-03:
    /// - Arcane Shot 3044 (`dmgclass = 3`, `school = 6`, effect 2) — takes partial resists
    ///   upstream. 30 rows carry a `SPELL_EFFECT_SCHOOL_DAMAGE` effect with
    ///   `dmgclass in (2, 3) and school > 1`, and 31 more carry a periodic-damage aura; Serpent
    ///   Sting, Volley and Black Arrow are in there.
    /// - Sapphiron's Frost Breath 28524 (`dmgclass = 0`, `school = 4`) — takes NONE upstream,
    ///   because `canResist` is `DmgClass != SPELL_DAMAGE_CLASS_NONE`. It is the one shape a naive
    ///   "gate on the school alone" rewrite would wrongly wake.
    /// - A magic-class spell with the physical school stays out of the wheel.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateAbsorbResistBlock` +
    /// `Unit::CalculateDamageAbsorbAndResist`
    #[test]
    fn the_partial_resist_gate_is_the_school_and_a_damage_class_that_is_not_none() {
        let shaped = |dmg_class: u8, school: u8| {
            let mut spell = sample_spell();
            spell.dmg_class = dmg_class;
            spell.school = school;
            spell
        };

        // Arcane Shot: ranged damage class, arcane school.
        assert!(takes_partial_resist(&shaped(DAMAGE_CLASS_RANGED, 6)));
        // Fatal Sting 17170: melee damage class, nature school.
        assert!(takes_partial_resist(&shaped(DAMAGE_CLASS_MELEE, 3)));
        // The plain magic case stays on the wheel.
        assert!(takes_partial_resist(&shaped(DAMAGE_CLASS_MAGIC, 4)));
        // Sapphiron's Frost Breath: no damage class, so no wheel despite the frost school.
        assert!(!takes_partial_resist(&shaped(DAMAGE_CLASS_NONE, 4)));
        // Physical school is outside SPELL_SCHOOL_MASK_MAGIC whatever the class says.
        assert!(!takes_partial_resist(&shaped(DAMAGE_CLASS_MAGIC, 0)));
        assert!(!takes_partial_resist(&shaped(DAMAGE_CLASS_MELEE, 0)));
    }

    /// The canonical binary-classification pair against real data: Frostbolt's slow rides its
    /// damage (binary), Fireball is pure damage plus a dot (not binary).
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn frostbolt_is_binary_and_fireball_is_not() -> Result<(), sqlx::Error> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let store = SpellStore::load(&pool).await?;

        // Act
        let frostbolt = is_binary(store.get(116).expect("Frostbolt exists"));
        let fireball = is_binary(store.get(133).expect("Fireball exists"));

        // Assert
        assert!(frostbolt, "Frostbolt resolves hit-or-resist");
        assert!(!fireball, "Fireball takes partial resists");
        Ok(())
    }

    /// The imported spell-power / attack-power coefficients match the reference DBC data verbatim:
    /// Frostbolt's school-damage slot (effect index 1) carries 0.163, the curated Life Tap override
    /// is 0.8, and Garrote's bleed scales with attack power at 0.03. A `coeff == 0` effect yields no
    /// spell-power benefit; Frostbolt's effect-1 coefficient yields `0.163 * benefit * penalty`.
    /// upstream: `spell_template.EffectBonusCoefficient*` (`Spell.sql` + `cmangos_fixes`).
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn imported_coefficients_match_reference_data() -> Result<(), sqlx::Error> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let store = SpellStore::load(&pool).await?;

        // Act + Assert: spell-power coefficients, read from the imported column.
        let frostbolt = store.get(116).expect("Frostbolt exists");
        // Frostbolt's school-damage effect is slot 1 (slot 0 is the slow aura).
        assert_eq!(frostbolt.first_damage_effect(), 1);
        assert!(
            (frostbolt.bonus_coefficient[1] - 0.163).abs() < 1e-4,
            "Frostbolt 0.163"
        );

        let life_tap = store.get(1454).expect("Life Tap exists");
        assert!(
            (life_tap.bonus_coefficient[0] - 0.8).abs() < 1e-4,
            "Life Tap 0.8 (curated)"
        );

        let pw_shield = store.get(17).expect("Power Word: Shield exists");
        assert!(
            (pw_shield.bonus_coefficient[0] - 0.1).abs() < 1e-4,
            "PW:Shield 0.1 (curated)"
        );

        // Attack-power coefficient (Garrote bleed).
        let garrote = store.get(703).expect("Garrote exists");
        assert!(
            (garrote.bonus_coefficient_from_ap[0] - 0.03).abs() < 1e-4,
            "Garrote FromAP 0.03"
        );

        // The spell-power benefit folds coeff * benefit * penalty; a 0-coeff effect adds nothing.
        let benefit = 100;
        assert_eq!(
            spells_bonus_delta(benefit, frostbolt.bonus_coefficient[1], 1.0),
            16,
            "Frostbolt 0.163 * 100"
        );
        assert_eq!(
            spells_bonus_delta(benefit, 0.0, 1.0),
            0,
            "a 0-coefficient effect gets no spell-power benefit"
        );
        Ok(())
    }

    /// Mirrors `world::spell_power_delta` for the import test (kept local to avoid a cross-module
    /// test dependency): `benefit * coeff * penalty`, truncated toward zero.
    #[expect(clippy::cast_possible_truncation, reason = "small test products")]
    fn spells_bonus_delta(benefit: i32, coeff: f32, penalty: f32) -> i64 {
        (f64::from(benefit) * f64::from(coeff) * f64::from(penalty)) as i64
    }

    /// `PreventionType` drives the silence/pacify cast gates: a magic spell (Frostbolt) is
    /// blocked by silence, a physical ability (Sinister Strike) by pacify.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn prevention_type_splits_silence_from_pacify() -> Result<(), sqlx::Error> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let store = SpellStore::load(&pool).await?;

        // Act
        let frostbolt = store.get(116).expect("Frostbolt exists").prevention_type;
        let sinister = store
            .get(1752)
            .expect("Sinister Strike exists")
            .prevention_type;

        // Assert
        assert_eq!(
            frostbolt, SPELL_PREVENTION_TYPE_SILENCE,
            "Frostbolt is silenced"
        );
        assert_eq!(
            sinister, SPELL_PREVENTION_TYPE_PACIFY,
            "Sinister Strike is pacified"
        );
        Ok(())
    }

    /// `spell_script_target.inverseeffectmask` really arrives from the database, and really
    /// partitions Heigan's fissures one row-set per effect index. Without the column the loader
    /// silently leaves every mask at `0` and the per-effect subsets collapse to one shared set —
    /// which is indistinguishable from the masking not existing, so this is checked against live
    /// data rather than a fixture.
    ///
    /// The live rows for 30116 "Plague Wave Effect 1" are 38, carrying masks 6 / 5 / 3 only; 756 of
    /// the 913 rows in the whole table carry `0`.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `SpellTargetEntry::CanNotHitWithSpellEffect`
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn script_target_masks_partition_heigans_fissures() -> Result<(), sqlx::Error> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let store = SpellStore::load(&pool).await?;

        // Act
        let rows = store.script_targets(30_116);
        let per_effect: Vec<usize> = (0..3)
            .map(|effect| {
                rows.iter()
                    .filter(|row| !row.can_not_hit_with_spell_effect(effect))
                    .count()
            })
            .collect();

        // Assert
        assert_eq!(rows.len(), 38, "30116 names 38 gameobject rows");
        assert_eq!(
            per_effect,
            vec![16, 13, 9],
            "masks 6 / 5 / 3 hand each effect index its own fissure set"
        );
        assert_eq!(
            per_effect.iter().sum::<usize>(),
            rows.len(),
            "the three subsets partition the rows — no fissure erupts twice"
        );
        Ok(())
    }

    /// Sinister Strike (1752) against the real `spell_template` data: weapon damage, one combo point,
    /// 45 energy, instant, melee damage class.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn sinister_strike_resolves_against_real_data() -> Result<(), sqlx::Error> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let store = SpellStore::load(&pool).await?;
        let spell = store.get(1752).expect("Sinister Strike exists");

        // Act
        let outcome = execute(
            spell,
            10,
            0,
            10,
            1.0,
            ALL_EFFECTS,
            &|_, value| value,
            &mut rand::rng(),
        );

        // Assert
        assert!(
            outcome.weapon_damage >= 10,
            "weapon roll plus the bonus, got {}",
            outcome.weapon_damage
        );
        assert_eq!(outcome.combo_points, 1, "grants one combo point");
        assert_eq!(spell.mana_cost, 45, "costs 45 energy");
        assert_eq!(spell.power_type, 3, "paid in energy");
        assert!(is_offensive(spell));
        Ok(())
    }

    #[test]
    fn teleport_dest_classifies_home_bind() {
        let mut spell = sample_spell();
        spell.effect[0] = EFFECT_TELEPORT_UNITS;
        spell.implicit_target_b[0] = TARGET_HOME_BIND;

        assert_eq!(teleport_dest(&spell, 0), Some(TeleportDest::HomeBind));
    }

    #[test]
    fn teleport_dest_classifies_database_table() {
        let mut spell = sample_spell();
        spell.effect[0] = EFFECT_TELEPORT_UNITS;
        spell.implicit_target_a[0] = TARGET_LOCATION_DATABASE;

        assert_eq!(teleport_dest(&spell, 0), Some(TeleportDest::Database));
    }

    #[test]
    fn teleport_dest_classifies_caster_dest() {
        let mut spell = sample_spell();
        spell.effect[0] = EFFECT_TELEPORT_UNITS;
        spell.implicit_target_b[0] = TARGET_LOCATION_CASTER_DEST;

        assert_eq!(teleport_dest(&spell, 0), Some(TeleportDest::CasterDest));
    }

    #[test]
    fn teleport_dest_none_without_location_target() {
        let spell = sample_spell();

        assert_eq!(teleport_dest(&spell, 0), None);
    }

    #[test]
    fn heal_mechanical_folds_into_the_heal_outcome() {
        // Arrange: a deterministic heal of 200 carried by SPELL_EFFECT_HEAL_MECHANICAL (75).
        let mut spell = sample_spell();
        spell.effect = [EFFECT_HEAL_MECHANICAL, 0, 0];
        spell.base_points = [200, 0, 0];

        // Act
        let outcome = execute(
            &spell,
            0,
            0,
            1,
            1.0,
            ALL_EFFECTS,
            &|_, value| value,
            &mut rand::rng(),
        );

        // Assert: it accumulates into `heal` exactly like a plain heal, and adds no damage.
        assert_eq!(outcome.heal, 200);
        assert_eq!(outcome.school_damage, 0);
    }

    #[test]
    fn effect_value_at_preserves_a_negative_grant() {
        // Arrange: a reputation-loss-shaped effect with a deterministic −250 base (die_sides 0).
        let mut spell = sample_spell();
        spell.base_points = [-250, 0, 0];

        // Act
        let value = effect_value_at(&spell, 0, 0, 1, &mut rand::rng());

        // Assert: the sign survives (unlike `effect_count`, which floors at zero).
        assert_eq!(value, -250);
        assert_eq!(effect_count(&spell, 0, 0, 1, &mut rand::rng()), 0);
    }

    /// `Spell::EffectEnergize` hand-adjusts four spells before energizing: three shed
    /// `multiplier × (level − cap)` for every level the caster is past their design level (and
    /// energize nothing once that drives the amount negative), and Mace Stun Effect (5530) is a
    /// warrior spell a rogue shares the id of — a rogue casting it must gain no resource at all.
    /// Every other spell passes its rolled amount straight through, at any level.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectEnergize` (:2092-2121)
    #[test]
    fn the_level_scaled_energize_spells_shed_power_past_their_design_level() {
        /// `CLASS_WARRIOR` / `CLASS_ROGUE`. upstream: SharedDefines.h.
        const WARRIOR: u8 = 1;
        const ROGUE: u8 = 4;

        // Restore Energy (9512): 2 per level over 40.
        assert_eq!(energize_amount(9512, ROGUE, 40, 60), Some(60), "at the cap");
        assert_eq!(
            energize_amount(9512, ROGUE, 30, 60),
            Some(60),
            "under the cap is never scaled *up*"
        );
        assert_eq!(
            energize_amount(9512, ROGUE, 60, 60),
            Some(20),
            "60 − 2 × (60 − 40)"
        );
        // Blood Fury (24571): 10 per level over 60. Burst of Energy (24532): 4 per level over 60.
        assert_eq!(energize_amount(24_571, WARRIOR, 63, 100), Some(70));
        assert_eq!(energize_amount(24_532, ROGUE, 63, 100), Some(88));
        // `if (damage < 0) return;` — far enough past the cap and the spell energizes nothing.
        assert_eq!(energize_amount(24_571, WARRIOR, 70, 50), None);

        // Mace Stun Effect: rage for a warrior, nothing at all for a rogue.
        assert_eq!(energize_amount(5530, WARRIOR, 60, 7), Some(7));
        assert_eq!(energize_amount(5530, ROGUE, 60, 7), None);

        // Any other spell is untouched, whatever the caster's level or class.
        assert_eq!(energize_amount(430, ROGUE, 60, 1_800), Some(1_800));
    }

    // ---------------------------------------------------------------------------------------
    // `IsSpellRemovedOnEvade`.
    // ---------------------------------------------------------------------------------------

    /// [`EVADE_KEPT_SPELLS`] is searched with [`slice::binary_search`], which silently answers
    /// "absent" on an unsorted slice — a mis-ordered id would quietly start sweeping an aura the
    /// reference keeps. The length pin catches a dropped or duplicated transcription of the
    /// reference's `switch`.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellRemovedOnEvade`
    #[test]
    fn the_hand_kept_evade_spell_list_is_sorted_and_complete() {
        // Arrange / Act / Assert
        assert!(
            EVADE_KEPT_SPELLS.is_sorted(),
            "binary_search needs the list sorted"
        );
        let mut unique = EVADE_KEPT_SPELLS.to_vec();
        unique.dedup();
        assert_eq!(
            unique.len(),
            128,
            "the reference's switch has 128 case labels"
        );
        // Spot-checks against the reference's first, last and a middle label.
        assert_eq!(EVADE_KEPT_SPELLS.first(), Some(&588), "Inner Fire (Rank 1)");
        assert_eq!(EVADE_KEPT_SPELLS.last(), Some(&30_074), "Toxic Gas");
        assert!(
            EVADE_KEPT_SPELLS.binary_search(&19_030).is_ok(),
            "19030 Bear Form sits out of numeric order in the reference switch"
        );
    }

    /// Each arm of the predicate, one spell at a time.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellRemovedOnEvade`
    #[test]
    fn only_the_four_spared_kinds_survive_an_evade() {
        // Arrange
        let plain = || {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = 90_001;
            spell.apply_aura = [3, 0, 0];
            spell
        };

        // Act / Assert — the default answer is "swept".
        assert!(is_removed_on_evade(&plain()));

        let mut charm = plain();
        charm.apply_aura = [0, crate::auras::AURA_MOD_CHARM, 0];
        assert!(!is_removed_on_evade(&charm), "SPELL_AURA_MOD_CHARM");

        let mut possess = plain();
        possess.apply_aura = [0, 0, crate::auras::AURA_MOD_POSSESS];
        assert!(!is_removed_on_evade(&possess), "SPELL_AURA_MOD_POSSESS");

        let mut ignores = plain();
        ignores.attributes_serverside = SPELL_ATTR_SS_IGNORE_EVADE;
        assert!(!is_removed_on_evade(&ignores), "SPELL_ATTR_SS_IGNORE_EVADE");

        let mut stays = plain();
        stays.attributes_ex = SPELL_ATTR_EX_AURA_STAYS_AFTER_COMBAT;
        assert!(
            !is_removed_on_evade(&stays),
            "SPELL_ATTR_EX_AURA_STAYS_AFTER_COMBAT"
        );

        let mut listed = plain();
        listed.id = 8876;
        assert!(!is_removed_on_evade(&listed), "8876 Thrash is hand-kept");

        // A neighbouring id that is NOT on the list still goes.
        let mut unlisted = plain();
        unlisted.id = 8877;
        assert!(is_removed_on_evade(&unlisted));
    }

    /// The two attribute words are read by bit, so a wrong constant silently tests a different
    /// flag while a name search reports the rule handled.
    ///
    /// upstream: classic/src/game/Spells/SpellDefines.h:91 and :192
    #[test]
    fn the_evade_attribute_bits_match_the_upstream_enums() {
        // Arrange / Act / Assert
        assert_eq!(
            SPELL_ATTR_EX_AURA_STAYS_AFTER_COMBAT, 0x0200_0000,
            "SPELL_ATTR_EX_AURA_STAYS_AFTER_COMBAT (bit 25)"
        );
        assert_eq!(
            SPELL_ATTR_SS_IGNORE_EVADE, 0x0000_0004,
            "SPELL_ATTR_SS_IGNORE_EVADE (bit 2)"
        );
    }

    /// The real `SpellShapeshiftForm.dbc` `flags1` words for the forms these tests drive, read out
    /// of `data/dbc/SpellShapeshiftForm.dbc`. Only bit 0 matters here; the rest are carried so the
    /// seeded rows are not quietly a different form than the one named.
    const FORM_CAT: (u8, i32) = (1, 0x70);
    const FORM_BEAR: (u8, i32) = (5, 0x50);
    const FORM_DIREBEAR: (u8, i32) = (8, 0x50);
    const FORM_BATTLESTANCE: (u8, i32) = (17, 0x7);
    const FORM_DEFENSIVESTANCE: (u8, i32) = (18, 0x7);
    const FORM_BERSERKERSTANCE: (u8, i32) = (19, 0x7);

    /// A `Dbc` carrying the six forms above, so the `flags1 & 1` arm is actually reachable.
    /// `Dbc::empty` has no form rows at all, which would send every shifted case down the
    /// unknown-form escape hatch and make these assertions vacuous.
    fn dbc_with_forms() -> Dbc {
        let mut dbc = Dbc::empty();
        for (form, flags) in [
            FORM_CAT,
            FORM_BEAR,
            FORM_DIREBEAR,
            FORM_BATTLESTANCE,
            FORM_DEFENSIVESTANCE,
            FORM_BERSERKERSTANCE,
        ] {
            dbc.push_spell_shapeshift_form(form, flags);
        }
        dbc
    }

    /// Every arm of the form/stance cast gate, walked against the reference.
    ///
    /// The `Stances` / `StancesNot` masks and attribute words are the LIVE 1.12 values, verified
    /// with `select id, stances, stancesnot, attributes, attributesex2 from vanilla.spell_template`:
    /// Maul r1 (6807) `stances = 144` (bear 5 | dire bear 8), Overpower r1 (7384)
    /// `stances = 0x1_0000` (battle stance 17), Cat Form (768) `stancesnot = 0x4000_0000`.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `GetErrorAtShapeshiftedCast` (:389-433)
    #[test]
    fn the_shapeshift_cast_gate_walks_every_upstream_arm() {
        use ShapeshiftCastError::{NotShapeshift, OnlyShapeshift};

        let dbc = dbc_with_forms();

        // Arrange: Maul — bear and dire bear only, no attribute overrides.
        let mut maul = sample_spell();
        maul.id = 6807;
        maul.stances = 144;

        // Act / Assert: admitted in either named form, refused everywhere else.
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &maul, FORM_BEAR.0),
            None,
            "Maul is castable in bear form"
        );
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &maul, FORM_DIREBEAR.0),
            None,
            "Maul is castable in dire bear form"
        );
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &maul, FORM_CAT.0),
            Some(OnlyShapeshift),
            "cat form is a real shapeshift that Maul does not name — ONLY_SHAPESHIFT"
        );
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &maul, 0),
            Some(OnlyShapeshift),
            "no form at all still needs the shapeshift — ONLY_SHAPESHIFT"
        );

        // A warrior stance is NOT a shapeshift (`flags1 & 1`), but the `Stances` requirement is
        // still unmet, so the un-shifted arm refuses it too.
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &maul, FORM_BATTLESTANCE.0),
            Some(OnlyShapeshift),
            "battle stance acts as no form, and Maul still needs bear"
        );

        // Arrange: Overpower — battle stance only. Stances are not shapeshifts, so this exercises
        // the `else` (un-shifted) arm on both sides.
        let mut overpower = sample_spell();
        overpower.id = 7384;
        overpower.stances = 0x0001_0000;
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &overpower, FORM_BATTLESTANCE.0),
            None,
            "Overpower is castable in battle stance"
        );
        for other in [FORM_DEFENSIVESTANCE.0, FORM_BERSERKERSTANCE.0, 0] {
            assert_eq!(
                error_at_shapeshifted_cast(&dbc, &overpower, other),
                Some(OnlyShapeshift),
                "Overpower outside battle stance is ONLY_SHAPESHIFT (form {other})"
            );
        }

        // `StancesNot` is tested FIRST, so a form named by both masks is refused.
        let mut both = sample_spell();
        both.stances = 1 << (FORM_CAT.0 - 1);
        both.stances_not = 1 << (FORM_CAT.0 - 1);
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &both, FORM_CAT.0),
            Some(NotShapeshift),
            "StancesNot outranks Stances — NOT_SHAPESHIFT"
        );

        // `SPELL_ATTR_NOT_SHAPESHIFT` refuses only in a form that really shifts. A warrior stance
        // does not, so the same spell stays castable there.
        let mut not_while_shifted = sample_spell();
        not_while_shifted.attributes = SPELL_ATTR_NOT_SHAPESHIFT;
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &not_while_shifted, FORM_BEAR.0),
            Some(NotShapeshift),
            "SPELL_ATTR_NOT_SHAPESHIFT in bear form is NOT_SHAPESHIFT"
        );
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &not_while_shifted, FORM_BATTLESTANCE.0),
            None,
            "a warrior stance acts as the normal form, so the attribute does not bite"
        );

        // `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED` exempts a form-restricted spell from the
        // un-shifted arm — and ONLY that arm: in a wrong *shapeshift* it is still refused.
        let mut allowed_unshifted = sample_spell();
        allowed_unshifted.stances = 1 << (FORM_BEAR.0 - 1);
        allowed_unshifted.attributes_ex2 = SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED;
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &allowed_unshifted, 0),
            None,
            "ALLOW_WHILE_NOT_SHAPESHIFTED admits the cast out of form"
        );
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &allowed_unshifted, FORM_CAT.0),
            Some(OnlyShapeshift),
            "ALLOW_WHILE_NOT_SHAPESHIFTED does not admit the cast in the WRONG shapeshift"
        );

        // An unknown form (no DBC row) is upstream's error case: log and admit. Form 27 has no
        // `SpellShapeshiftForm.dbc` row seeded here.
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &not_while_shifted, 27),
            None,
            "a form with no SpellShapeshiftForm.dbc row admits the cast"
        );
    }

    /// A talent rank that *teaches* a spell inherits the taught spell's stance mask purely so the
    /// client can render it in the talent description. Casting the teacher must ignore it — and the
    /// bypass needs BOTH halves (a talent rank AND a `SPELL_EFFECT_LEARN_SPELL` effect), so each is
    /// removed in turn to prove neither is decorative.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `GetErrorAtShapeshiftedCast` (:391-394)
    #[test]
    fn a_talent_that_learns_a_spell_ignores_its_stance_requirement() {
        // Arrange: a talent-rank spell whose third effect teaches, carrying a bear-form mask.
        const TEACHER: u32 = 4_242;
        let mut dbc = dbc_with_forms();
        dbc.push_talent(1, 1, [TEACHER, 0, 0, 0, 0]);

        let mut talent = sample_spell();
        talent.id = TEACHER;
        talent.stances = 1 << (FORM_BEAR.0 - 1);
        talent.effect = [0, 0, EFFECT_LEARN_SPELL];

        // Act / Assert: admitted out of form despite the mask.
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &talent, 0),
            None,
            "a learn-spell talent ignores its stance requirement"
        );

        // Without the LEARN_SPELL effect the same talent is gated normally.
        let mut no_learn = talent.clone();
        no_learn.effect = [0, 0, 0];
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &no_learn, 0),
            Some(ShapeshiftCastError::OnlyShapeshift),
            "a talent that teaches nothing still needs the form"
        );

        // And a non-talent spell with the same LEARN_SPELL effect is gated normally too.
        let mut not_a_talent = talent.clone();
        not_a_talent.id = TEACHER + 1;
        assert_eq!(
            error_at_shapeshifted_cast(&dbc, &not_a_talent, 0),
            Some(ShapeshiftCastError::OnlyShapeshift),
            "a learn-spell that is not a talent rank still needs the form"
        );
    }

    /// The form-apply sweep's filter, walked arm by arm. Its asymmetry is the whole point: a
    /// passive with NO `Stances` answers false (it is already on and must not be recast), and a
    /// non-passive answers false however its stances read — so the sweep only ever activates the
    /// stance-gated passives that belong to the form being entered.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsNeedCastSpellAtFormApply` (:1376-1385)
    #[test]
    fn the_form_apply_sweep_takes_only_stance_gated_passives() {
        const SPELL_ATTR_PASSIVE_BIT: u32 = 0x0000_0040;

        // Arrange: Sharpened Claws rank 1 — a passive whose `Stances` is bear | dire bear | cat.
        let mut sharpened_claws = sample_spell();
        sharpened_claws.id = 16_942;
        sharpened_claws.attributes = SPELL_ATTR_PASSIVE_BIT;
        sharpened_claws.stances = (1 << (super::FORM_BEAR - 1)) | (1 << (super::FORM_DIREBEAR - 1));

        // Act / Assert: taken in the forms it names, left alone everywhere else.
        assert!(
            is_need_cast_spell_at_form_apply(&sharpened_claws, super::FORM_BEAR),
            "a stance-gated passive is cast on entering a form it names"
        );
        assert!(
            !is_need_cast_spell_at_form_apply(&sharpened_claws, super::FORM_CAT),
            "…and not on entering a form it does not name"
        );
        assert!(
            !is_need_cast_spell_at_form_apply(&sharpened_claws, 0),
            "form 0 is never a form apply"
        );

        // A passive with no stances at all is already active — never recast by the sweep.
        let mut unstanced = sample_spell();
        unstanced.attributes = SPELL_ATTR_PASSIVE_BIT;
        assert!(
            !is_need_cast_spell_at_form_apply(&unstanced, super::FORM_BEAR),
            "a passive that names no stance is already on and must not be recast"
        );

        // Neither passive nor DO_NOT_DISPLAY: an ordinary form ability (Maul) is not swept in.
        let mut maul = sample_spell();
        maul.stances = 1 << (super::FORM_BEAR - 1);
        assert!(
            !is_need_cast_spell_at_form_apply(&maul, super::FORM_BEAR),
            "an ordinary ability is cast by the player, not by the form"
        );
        // …but a DO_NOT_DISPLAY spell qualifies on that attribute alone.
        maul.attributes = SPELL_ATTR_DO_NOT_DISPLAY;
        assert!(
            is_need_cast_spell_at_form_apply(&maul, super::FORM_BEAR),
            "SPELL_ATTR_DO_NOT_DISPLAY is upstream's second passive-like gate"
        );

        // ALLOW_WHILE_NOT_SHAPESHIFTED means "already active without the form" — never recast.
        let mut already_active = sharpened_claws.clone();
        already_active.attributes_ex2 = SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED;
        assert!(
            !is_need_cast_spell_at_form_apply(&already_active, super::FORM_BEAR),
            "ALLOW_WHILE_NOT_SHAPESHIFTED spells are already up — do not recast"
        );

        // Feline Swiftness Passive 2a's `Stances` is missing the cat bit its siblings carry, so
        // upstream hardcodes the exemption by spell id. Without it the +30% run speed would never
        // switch on in cat form at all.
        let mut feline_2a = sample_spell();
        feline_2a.id = 24_864;
        feline_2a.attributes = SPELL_ATTR_PASSIVE_BIT;
        assert!(
            !can_be_used_in_form(&feline_2a, super::FORM_CAT),
            "24864's own Stances field does not name cat form — that is the defect"
        );
        assert!(
            is_need_cast_spell_at_form_apply(&feline_2a, super::FORM_CAT),
            "…and the hardcoded 24864/cat exemption is what puts it back"
        );
        assert!(
            !is_need_cast_spell_at_form_apply(&feline_2a, super::FORM_BEAR),
            "the exemption is cat-form-only"
        );
    }

    /// The unshift sweep's filter. `casterGuid == targetGuid` is load-bearing: a stance-gated buff
    /// somebody ELSE put on the druid survives the druid leaving its form.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `IsRemovedOnShapeshiftLost` (:5125-5153)
    #[test]
    fn leaving_a_form_sheds_the_self_cast_stance_gated_auras() {
        // Arrange: a self-cast stance-gated passive.
        let mut stanced = sample_spell();
        stanced.stances = 1 << (super::FORM_BEAR - 1);

        // Act / Assert
        assert!(
            is_removed_on_shapeshift_lost(&stanced, true),
            "a self-cast stance-gated aura leaves with the form"
        );
        assert!(
            !is_removed_on_shapeshift_lost(&stanced, false),
            "someone else's buff is not swept by the wearer's unshift"
        );

        // A debuff is spared outright, before the stance test is even reached.
        let mut debuff = stanced.clone();
        debuff.attributes = SPELL_ATTR_AURA_IS_DEBUFF;
        assert!(
            !is_removed_on_shapeshift_lost(&debuff, true),
            "SPELL_ATTR_AURA_IS_DEBUFF spares the aura"
        );

        // Either "already active out of form" attribute spares it too…
        for spared in [
            (SPELL_ATTR_NOT_SHAPESHIFT, 0),
            (0, SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED),
        ] {
            let mut exempt = stanced.clone();
            exempt.attributes = spared.0;
            exempt.attributes_ex2 = spared.1;
            assert!(
                !is_removed_on_shapeshift_lost(&exempt, true),
                "an out-of-form-active aura is not shed on unshift"
            );
        }
        // …except for Vanish's two, which upstream names by id ahead of that check.
        for id in [11_327, 11_329] {
            let mut vanish = stanced.clone();
            vanish.id = id;
            vanish.attributes = SPELL_ATTR_NOT_SHAPESHIFT;
            assert!(
                is_removed_on_shapeshift_lost(&vanish, true),
                "Vanish's {id} leaves with the stealth despite NOT_SHAPESHIFT"
            );
        }

        // With no stances at all only the druid dodge-aura family goes.
        let mut dodge = sample_spell();
        dodge.family_name = SPELLFAMILY_DRUID;
        dodge.apply_aura = [AURA_MOD_DODGE_PERCENT, 0, 0];
        assert!(
            is_removed_on_shapeshift_lost(&dodge, true),
            "the stanceless druid dodge aura is shed"
        );
        dodge.apply_aura = [0, AURA_MOD_DODGE_PERCENT, 0];
        assert!(
            !is_removed_on_shapeshift_lost(&dodge, true),
            "upstream reads EffectApplyAuraName[0] alone"
        );
    }

    /// The learn/login gate. Its stance arm is why a druid's Feline Swiftness is NOT applied by
    /// the login passive sweep: it belongs to cat form and the form apply owns it.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::IsNeedCastPassiveLikeSpellAtLearn`
    /// (:3430-3449)
    #[test]
    fn a_stance_gated_passive_is_not_applied_at_learn_out_of_form() {
        const SPELL_ATTR_PASSIVE_BIT: u32 = 0x0000_0040;

        // Arrange: Feline Swiftness — a cat-form passive.
        let mut feline = sample_spell();
        feline.id = 17_002;
        feline.attributes = SPELL_ATTR_PASSIVE_BIT;
        feline.stances = 1 << (super::FORM_CAT - 1);

        // Act / Assert
        assert!(
            !is_need_cast_passive_like_spell_at_learn(&feline, 0, true),
            "a cat-form passive is not applied to an unshifted druid"
        );
        assert!(
            is_need_cast_passive_like_spell_at_learn(&feline, super::FORM_CAT, true),
            "…and IS applied while the druid stands in cat form"
        );
        assert!(
            !is_need_cast_passive_like_spell_at_learn(&feline, super::FORM_BEAR, true),
            "…but not in the wrong form"
        );

        // A plain stanceless passive is applied whatever the form.
        let mut plain = sample_spell();
        plain.attributes = SPELL_ATTR_PASSIVE_BIT;
        for form in [0, super::FORM_CAT, super::FORM_BEAR] {
            assert!(
                is_need_cast_passive_like_spell_at_learn(&plain, form, true),
                "a stanceless passive is always applied (form {form})"
            );
        }
        // …unless its CasterAuraState is unmet.
        assert!(
            !is_need_cast_passive_like_spell_at_learn(&plain, 0, false),
            "an unmet CasterAuraState holds the passive back"
        );

        // A stance-gated passive that is ALSO flagged active-out-of-form is applied unshifted —
        // and only unshifted, because in a form the form-apply sweep owns it.
        let mut both_ways = feline.clone();
        both_ways.attributes_ex2 = SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED;
        assert!(
            is_need_cast_passive_like_spell_at_learn(&both_ways, 0, true),
            "ALLOW_WHILE_NOT_SHAPESHIFTED + no form is upstream's second `need_cast` arm"
        );

        // CAST_WHEN_LEARNED short-circuits everything above it.
        let mut always = sample_spell();
        always.attributes_ex = SPELL_ATTR_EX_CAST_WHEN_LEARNED;
        assert!(
            is_need_cast_passive_like_spell_at_learn(&always, 0, false),
            "SPELL_ATTR_EX_CAST_WHEN_LEARNED wins outright"
        );
    }

    /// Rip and Rupture are the only two bleeds whose per-tick attack-power rider scales with combo
    /// points, and each stops counting at a different cap. Both caps are asserted at and above the
    /// cut so a dropped `min` is caught.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicDamage` (:3187-3216)
    #[test]
    fn only_rip_and_rupture_carry_the_combo_scaled_attack_power_rider() {
        // Arrange
        let mut rip = sample_spell();
        rip.family_name = SPELLFAMILY_DRUID;
        rip.family_flags = RIP_FAMILY_FLAG;
        let mut rupture = sample_spell();
        rupture.family_name = SPELLFAMILY_ROGUE;
        rupture.family_flags = RUPTURE_FAMILY_FLAG;

        // Act / Assert: Rip counts up to 4 points, Rupture up to 3.
        assert_eq!(periodic_combo_ap_points(&rip, 3), Some(3));
        assert_eq!(
            periodic_combo_ap_points(&rip, 4),
            Some(4),
            "Rip counts the fourth point"
        );
        assert_eq!(
            periodic_combo_ap_points(&rip, 5),
            Some(4),
            "…and no difference whether 4 or 5 CPs are used"
        );
        assert_eq!(periodic_combo_ap_points(&rupture, 2), Some(2));
        assert_eq!(
            periodic_combo_ap_points(&rupture, 3),
            Some(3),
            "Rupture counts the third point"
        );
        assert_eq!(
            periodic_combo_ap_points(&rupture, 5),
            Some(3),
            "…and stops there"
        );

        // The family and the flag must BOTH match — Rake (a druid bleed with another flag) and a
        // rogue spell carrying Rip's bit are each left alone.
        let mut rake = rip.clone();
        rake.family_flags = 0x0000_1000;
        assert_eq!(periodic_combo_ap_points(&rake, 5), None);
        let mut wrong_family = rip.clone();
        wrong_family.family_name = SPELLFAMILY_ROGUE;
        assert_eq!(periodic_combo_ap_points(&wrong_family, 5), None);
        assert_eq!(periodic_combo_ap_points(&sample_spell(), 5), None);
    }

    /// The behind-the-target gate's two independent arms plus the Pounce exemption. The exemption
    /// is not decorative: Pounce carries the very same attribute pair Shred does, and upstream
    /// keeps it castable from the front because "Facing Limitation was removed in 2.0.1".
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4929-4939)
    #[test]
    fn the_behind_gate_takes_shred_and_backstab_but_spares_pounce() {
        // Arrange: Shred — the client-visible attribute pair.
        let mut shred = sample_spell();
        shred.id = 5221;
        shred.family_name = SPELLFAMILY_DRUID;
        shred.attributes_ex = SPELL_ATTR_EX_INITIATES_COMBAT_ENABLES_AUTO_ATTACK;
        shred.attributes_ex2 = SPELL_ATTR_EX2_INITIATE_COMBAT_POST_CAST;

        // Act / Assert
        assert!(
            requires_facing_targets_back(&shred),
            "Shred must be cast from behind"
        );

        // Either half of the pair alone is not enough.
        let mut half = shred.clone();
        half.attributes_ex2 = 0;
        assert!(!requires_facing_targets_back(&half), "the pair is an AND");
        let mut other_half = shred.clone();
        other_half.attributes_ex = 0;
        assert!(
            !requires_facing_targets_back(&other_half),
            "the pair is an AND, both ways"
        );

        // Pounce carries the same pair and is exempted by family flag.
        let mut pounce = shred.clone();
        pounce.id = 9005;
        pounce.family_flags = POUNCE_FAMILY_FLAG;
        assert!(
            !requires_facing_targets_back(&pounce),
            "Pounce keeps the old Ex-flags but lost the facing limitation"
        );
        // The exemption is family-scoped: the same bit outside SPELLFAMILY_DRUID does not exempt.
        let mut rogue_lookalike = pounce.clone();
        rogue_lookalike.family_name = SPELLFAMILY_ROGUE;
        assert!(
            requires_facing_targets_back(&rogue_lookalike),
            "the Pounce exemption is keyed to the druid family"
        );

        // Backstab reaches the gate through the server-side attribute word instead, which the
        // Pounce exemption never touches (it guards only the attribute-pair arm).
        let mut backstab = sample_spell();
        backstab.id = 53;
        backstab.attributes_serverside = SPELL_ATTR_SS_FACING_BACK;
        assert!(
            requires_facing_targets_back(&backstab),
            "SPELL_ATTR_SS_FACING_BACK is its own arm"
        );
        assert!(
            !requires_facing_targets_back(&sample_spell()),
            "an ordinary spell may be cast from any angle"
        );
    }

    /// The bits these new gates read, pinned by value — a wrong constant would silently test a
    /// different flag while a name search reports the rule handled.
    ///
    /// upstream: classic/src/game/Spells/SpellDefines.h :44, :45, :75, :97, :122, :193
    #[test]
    fn the_facing_and_location_attribute_bits_match_the_upstream_enums() {
        // Arrange / Act / Assert
        assert_eq!(
            SPELL_ATTR_ONLY_INDOORS, 0x0000_4000,
            "SPELL_ATTR_ONLY_INDOORS (bit 14)"
        );
        assert_eq!(
            SPELL_ATTR_ONLY_OUTDOORS, 0x0000_8000,
            "SPELL_ATTR_ONLY_OUTDOORS (bit 15)"
        );
        assert_eq!(
            SPELL_ATTR_EX_INITIATES_COMBAT_ENABLES_AUTO_ATTACK, 0x0000_0200,
            "SPELL_ATTR_EX_INITIATES_COMBAT_ENABLES_AUTO_ATTACK (bit 9)"
        );
        assert_eq!(
            SPELL_ATTR_EX_CAST_WHEN_LEARNED, 0x8000_0000,
            "SPELL_ATTR_EX_CAST_WHEN_LEARNED (bit 31)"
        );
        assert_eq!(
            SPELL_ATTR_EX2_INITIATE_COMBAT_POST_CAST, 0x0010_0000,
            "SPELL_ATTR_EX2_INITIATE_COMBAT_POST_CAST (bit 20)"
        );
        assert_eq!(
            SPELL_ATTR_SS_FACING_BACK, 0x0000_0008,
            "SPELL_ATTR_SS_FACING_BACK (bit 3)"
        );
        assert_eq!(AURA_MOD_DODGE_PERCENT, 49, "SPELL_AURA_MOD_DODGE_PERCENT");
    }

    /// The three attribute/flag bits the gate reads are read BY BIT, so a wrong constant would
    /// silently test a different flag while a name search reports the rule handled.
    ///
    /// upstream: classic/src/game/Spells/SpellDefines.h:46, :47 and :121
    #[test]
    fn the_shapeshift_gate_attribute_bits_match_the_upstream_enums() {
        // Arrange / Act / Assert
        assert_eq!(
            SPELL_ATTR_NOT_SHAPESHIFT, 0x0001_0000,
            "SPELL_ATTR_NOT_SHAPESHIFT (bit 16)"
        );
        assert_eq!(
            SPELL_ATTR_ONLY_STEALTHED, 0x0002_0000,
            "SPELL_ATTR_ONLY_STEALTHED (bit 17)"
        );
        assert_eq!(
            SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED, 0x0008_0000,
            "SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED (bit 19)"
        );
        assert_eq!(
            SHAPESHIFT_FLAG_ACT_AS_NORMAL_FORM, 0x0000_0001,
            "SpellShapeshiftForm.dbc flags1 bit 0"
        );
        assert_eq!(EFFECT_LEARN_SPELL, 36, "SPELL_EFFECT_LEARN_SPELL");
    }

    /// The per-second aura upkeep loads through its own runtime query
    /// ([`PER_SECOND_COSTS_SQL`]), so nothing offline proves both columns decode as `i64`. This runs
    /// the production statement against the real schema and pins Health Funnel rank 7's 52 HP/s.
    /// Read-only. Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_spell_template_per_second_costs_decode_against_the_live_schema()
    -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let rows: Vec<(i64, i64, i64)> = sqlx::query_as(PER_SECOND_COSTS_SQL)
            .fetch_all(&pool)
            .await?;

        assert!(
            rows.len() >= 10,
            "the live table carries 14 per-second upkeep rows, decoded {}",
            rows.len()
        );
        assert_eq!(
            rows.iter().find(|row| row.0 == 11_695).map(|row| row.1),
            Some(52),
            "Health Funnel r7 manaPerSecond = 52"
        );
        Ok(())
    }

    /// `SpellStore::load` reads `attributesserverside`, `stances`, `stancesnot` and `spellpriority`
    /// through a runtime `sqlx::query_as`, not the compile-time-checked macro (widening the macro
    /// would mean regenerating the committed `.sqlx` cache, which this workspace forbids), so
    /// nothing offline proves the five columns really decode as `i64`. A `bigint` decoded as `i32`
    /// fails the whole query at runtime and every spell silently loads with `stances = 0` — which is
    /// exactly the "castable in any form" bug this column fixes.
    ///
    /// This runs the production statement against the real schema and asserts the shapeshift masks
    /// and the spellmod priorities arrive non-empty, so an all-zero decode cannot pass. Read-only.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_spell_template_side_columns_decodes_against_the_live_schema() -> anyhow::Result<()>
    {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act: the production statement, verbatim.
        let rows: Vec<(i64, i64, i64, i64, i64, i64, i64)> =
            sqlx::query_as(SIDE_COLUMNS_SQL).fetch_all(&pool).await?;

        // Assert: both masks are actually populated. The counts are the live ones —
        // `select count(*) filter (where stances <> 0), count(*) filter (where stancesnot <> 0)`
        // answers 522 / 219 — so a floor well under them still catches a wholesale decode failure
        // without pinning the test to one content import.
        let stances = rows.iter().filter(|row| row.2 != 0).count();
        let stances_not = rows.iter().filter(|row| row.3 != 0).count();
        assert!(
            stances >= 400,
            "vanilla.spell_template.stances decoded {stances} non-zero rows; the live table has 522"
        );
        assert!(
            stances_not >= 150,
            "vanilla.spell_template.stancesnot decoded {stances_not} non-zero rows; the live table \
             has 219"
        );

        // And the two abilities the gate exists for carry the masks the port hard-codes in its
        // offline tests: Maul r1 is bear | dire bear, Overpower r1 is battle stance.
        let mask_of = |id: i64| rows.iter().find(|row| row.0 == id).map(|row| row.2);
        assert_eq!(
            mask_of(6807),
            Some(144),
            "Maul r1 stances = bear | direbear"
        );
        assert_eq!(
            mask_of(7384),
            Some(0x0001_0000),
            "Overpower r1 stances = battle stance"
        );

        // And the spellmod ordering column, which decides which CHARGED spellmod the cost/cast-time
        // break spares: the live table carries 2 563 non-zero rows, every talent sitting at 50.
        let prioritised = rows.iter().filter(|row| row.4 != 0).count();
        assert!(
            prioritised >= 2000,
            "vanilla.spell_template.spellpriority decoded {prioritised} non-zero rows; the live \
             table has 2563"
        );
        let priority_of = |id: i64| rows.iter().find(|row| row.0 == id).map(|row| row.4);
        assert_eq!(
            priority_of(11069),
            Some(50),
            "Improved Fireball r1 spellPriority = 50 (a talent outranks a plain buff aura)"
        );
        assert_eq!(
            priority_of(12536),
            Some(0),
            "mage Clearcasting spellPriority = 0 (a charged buff is folded in last)"
        );

        // And the creature-type cast mask `CheckTargetCreatureType` reads: 127 live rows set it,
        // Hibernate r1 (2637) to beasts and dragonkin (`1 << 0 | 1 << 1`).
        let typed = rows.iter().filter(|row| row.5 != 0).count();
        assert!(
            typed >= 100,
            "vanilla.spell_template.targetcreaturetype decoded {typed} non-zero rows; the live \
             table has 127"
        );
        assert_eq!(
            rows.iter().find(|row| row.0 == 2637).map(|row| row.5),
            Some(3),
            "Hibernate r1 targets beasts and dragonkin"
        );

        // And `MaxTargetLevel`: Mind Soothe's three ranks cap their target at 40 / 55 / 70.
        let cap_of = |id: i64| rows.iter().find(|row| row.0 == id).map(|row| row.6);
        assert_eq!(cap_of(453), Some(40), "Mind Soothe r1 maxtargetlevel = 40");
        assert_eq!(
            cap_of(10_953),
            Some(70),
            "Mind Soothe r3 maxtargetlevel = 70"
        );
        Ok(())
    }

    /// A `spell_pet_auras` carrier picks its aura by PET ENTRY, falling back to the `pet = 0`
    /// catch-all. Master Demonologist keys four minion entries with no catch-all, so an unknown
    /// pet gets nothing; Spirit Bond has only the catch-all, so every pet gets the same aura.
    ///
    /// `removeOnChangePet` is read off the carrier's dummy slot implicit target — the two shapes
    /// are Spirit Bond's `TARGET_UNIT_CASTER` (kept across pets) and Soul Link's
    /// `TARGET_UNIT_CASTER_PET` (dropped).
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `PetAura::GetAura` (:1827-1836) +
    /// classic/src/game/Spells/SpellMgr.cpp `LoadSpellPetAuras`'s `PetAura pa(...)` (:1990)
    #[test]
    fn a_pet_aura_carrier_keys_its_aura_by_pet_entry() {
        /// `SPELL_EFFECT_APPLY_AURA`.
        const APPLY_AURA: i32 = 6;
        /// `SPELL_EFFECT_DUMMY`.
        const EFFECT_DUMMY: i32 = 3;
        /// `SPELL_AURA_DUMMY`.
        const AURA_DUMMY: u32 = 4;
        /// `TARGET_UNIT_CASTER`.
        const TARGET_UNIT_CASTER: u32 = 1;

        // Arrange: Master Demonologist rank 1 (an aura dummy on the caster) and Soul Link (a bare
        // dummy EFFECT aimed at the pet), shaped as the live `spell_template` carries them.
        let mut master_demonologist = SpellTemplate::test_zeroed();
        master_demonologist.id = 23785;
        master_demonologist.effect = [APPLY_AURA, 0, 0];
        master_demonologist.apply_aura = [AURA_DUMMY, 0, 0];
        master_demonologist.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        let mut soul_link = SpellTemplate::test_zeroed();
        soul_link.id = 19028;
        soul_link.effect = [EFFECT_DUMMY, 0, 0];
        soul_link.implicit_target_a = [TARGET_UNIT_CASTER_PET, 0, 0];
        soul_link.base_points = [-1, 0, 0];
        let aura = |id: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell
        };
        let mut store = SpellStore::from_templates([
            master_demonologist,
            soul_link,
            aura(23759),
            aura(23760),
            aura(25228),
        ]);

        // Act
        assert!(store.insert_pet_aura(23785, 416, 23759)); // Imp
        assert!(store.insert_pet_aura(23785, 1860, 23760)); // Voidwalker
        assert!(store.insert_pet_aura(19028, 0, 25228)); // Soul Link: any pet
        assert!(
            !store.insert_pet_aura(999_999, 0, 25228),
            "a carrier with no template is refused rather than stored with invented flags"
        );

        // Assert: per-entry keying, with no catch-all to fall back on.
        let md = store
            .pet_aura(23785)
            .expect("Master Demonologist is a carrier");
        assert_eq!(md.aura_for(416), 23759);
        assert_eq!(md.aura_for(1860), 23760);
        assert_eq!(md.aura_for(417), 0, "no row and no `pet = 0` fallback");
        assert!(
            !md.is_removed_on_change_pet(),
            "a TARGET_UNIT_CASTER carrier survives a pet swap"
        );
        // …and the catch-all form answers for every entry.
        let link = store.pet_aura(19028).expect("Soul Link is a carrier");
        assert_eq!(link.aura_for(416), 25228);
        assert_eq!(link.aura_for(0xDEAD), 25228);
        assert!(
            link.is_removed_on_change_pet(),
            "a TARGET_UNIT_CASTER_PET carrier is dropped on a pet swap"
        );
        assert_eq!(link.damage(), -1, "the dummy slot's CalculateSimpleValue");
        assert!(store.pet_aura(999_999).is_none());
    }

    /// `sPetFamilySpellsStore` keeps only the family line's HIDDEN PASSIVES — a spell needs all
    /// four of `IS_ABILITY | PASSIVE | DO_NOT_DISPLAY | DO_NOT_LOG`. Without the filter every
    /// trainable beast ability (Claw, Bite) would be force-fed to every pet on summon.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `LoadDBCStores` (:365-379)
    #[test]
    fn only_hidden_passive_abilities_become_family_spells() {
        /// `IS_ABILITY | PASSIVE | DO_NOT_DISPLAY | DO_NOT_LOG`.
        const HIDDEN_PASSIVE: u32 = 0x0000_0010 | 0x0000_0040 | 0x0000_0080 | 0x0000_0100;
        let attributed = |id: u32, attributes: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.attributes = attributes;
            spell
        };
        let mut store = SpellStore::from_templates([
            attributed(17, HIDDEN_PASSIVE),
            attributed(18, HIDDEN_PASSIVE),
            // An ordinary trainable ability on the same skill line.
            attributed(19, 0x0000_0010),
            // Passive, but visible in the spellbook: still not a family passive.
            attributed(20, HIDDEN_PASSIVE & !0x0000_0080),
        ]);

        // Act: family 1 (Wolf) reaches all four through its skill lines; 21 has no template.
        store.index_pet_family_spells([(1, 18), (1, 17), (1, 19), (1, 20), (1, 21)].into_iter());

        // Assert: only the hidden passives, deduplicated and in ascending order.
        assert_eq!(store.pet_family_spells(1), [17, 18]);
        assert!(
            store.pet_family_spells(2).is_empty(),
            "no rows for family 2"
        );
    }

    /// The end-to-end shape of `sPetFamilySpellsStore` against REAL content: the DBC relation
    /// (`CreatureFamily.skillLine` × `SkillLineAbility`) narrowed by the `spell_template`
    /// attribute filter. The synthetic test above pins the filter; only this one can tell you the
    /// two halves agree — a wrong DBC column or a wrong attribute mask both leave every pet with
    /// an empty passive list, which is exactly the state the port was in.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `LoadDBCStores` (:365-379) →
    /// classic/src/game/Entities/Pet.cpp `Pet::LearnPetPassives`
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content AND data/dbc"]
    async fn the_real_content_gives_a_pet_family_its_hidden_passives() -> Result<(), sqlx::Error> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let dbc_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/dbc");
        let dbc = dbc::Dbc::load(dbc_dir).expect("data/dbc loads");
        let mut store = SpellStore::load(&pool).await?;

        // Act
        store.index_pet_family_spells(dbc.pet_family_ability_candidates().into_iter());

        // Assert: family 1 is Wolf. It must end up with SOME passives (the filter did not eat the
        // whole line) and only a handful (the filter ran at all) — its skill line offers 99
        // abilities, so an unfiltered index would hand every summoned wolf all 99 triggered casts.
        let wolf = store.pet_family_spells(1);
        assert!(
            !wolf.is_empty(),
            "the Wolf family must keep its hidden passives"
        );
        assert!(
            wolf.len() < 20,
            "the hidden-passive filter must cut the 99-ability line down; got {wolf:?}"
        );
        // Every kept spell really is a hidden passive.
        for &spell in wolf {
            let template = store
                .get(spell)
                .expect("a kept family spell has a template");
            assert_eq!(
                template.attributes & 0x1D0,
                0x1D0,
                "spell {spell} must carry IS_ABILITY|PASSIVE|DO_NOT_DISPLAY|DO_NOT_LOG"
            );
        }
        Ok(())
    }

    /// The `spell_pet_auras` read is a runtime `sqlx::query_as`, so nothing offline checks that
    /// `spell`/`pet`/`aura` really are `integer`. Decoding them wrong returns no rows and no
    /// error, which is indistinguishable from the pre-fix state where the table was read by
    /// nothing at all — every warlock and hunter pet talent silently inert again.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn every_pet_aura_row_decodes_against_the_live_schema() -> Result<(), sqlx::Error> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let store = SpellStore::load(&pool).await?;

        // Act
        let census: i64 =
            sqlx::query_scalar("SELECT count(DISTINCT spell) FROM vanilla.spell_pet_auras")
                .fetch_one(&pool)
                .await?;
        let loaded = i64::try_from(store.pet_auras.len()).unwrap_or(i64::MAX);

        // Assert: every distinct carrier survived the decode + the template/aura validation.
        assert!(census > 0, "the imported content carries pet-aura rows");
        assert_eq!(
            loaded, census,
            "every `spell_pet_auras` carrier must load; a decode that silently returns nothing \
             looks exactly like the table not being read at all"
        );
        // Master Demonologist rank 1 keys one aura per minion entry — the shape that proves the
        // per-pet column decoded, not just the carrier id.
        let master_demonologist = store.pet_aura(23785).expect("23785 is a live carrier");
        assert_eq!(master_demonologist.aura_for(416), 23759, "Imp");
        assert_eq!(master_demonologist.aura_for(417), 23762, "Felhunter");
        assert_eq!(master_demonologist.aura_for(1860), 23760, "Voidwalker");
        assert_eq!(master_demonologist.aura_for(1863), 23761, "Succubus");
        Ok(())
    }

    /// `SelectAuraRankForLevel`'s three answers, on the live Mark of the Wild chain.
    ///
    /// Live 2026-08-07: `vanilla.spell_template` gives Mark of the Wild ranks 1-7 the spell levels
    /// 1/10/20/30/40/50/60, all `Effect1 = 6` (`SPELL_EFFECT_APPLY_AURA`) with
    /// `EffectImplicitTargetA1 = 21` (`TARGET_UNIT_FRIEND`) and `AttributesEx2 = 0`; `spell_chain`
    /// carries `9885 -> prev 9884, first 1126, rank 7`. So rank 7 is exactly the shape the gate is
    /// about: a positive, explicitly-friendly-targeted, chained aura.
    ///
    /// The default-off `AutoDownrank` is the whole point of the third assertion — with it off the
    /// answer for a too-low recipient is `None` (which becomes `SPELL_FAILED_LOWLEVEL`), and with it
    /// on it is the rank they can actually take.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::SelectAuraRankForLevel` (:1167)
    #[test]
    fn a_too_high_buff_rank_is_refused_for_a_low_target_and_downranked_only_on_request() {
        /// Mark of the Wild ranks 1-7, with the live `spellLevel` of each.
        const MARK_OF_THE_WILD: [(u32, u32); 7] = [
            (1126, 1),
            (5232, 10),
            (6756, 20),
            (5234, 30),
            (8907, 40),
            (9884, 50),
            (9885, 60),
        ];
        /// `TARGET_UNIT_FRIEND`.
        const TARGET_UNIT_FRIEND: u32 = 21;

        // Arrange
        let mut store = SpellStore::from_templates(MARK_OF_THE_WILD.map(|(id, level)| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.spell_level = level;
            spell.effect = [EFFECT_APPLY_AURA, 0, 0];
            spell.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
            spell
        }));
        store.augment_chains(
            MARK_OF_THE_WILD
                .iter()
                .zip(MARK_OF_THE_WILD.iter().skip(1))
                .map(|(prev, next)| (prev.0, next.0))
                .collect::<Vec<_>>()
                .into_iter(),
        );
        assert_eq!(store.spell_rank(9885), 7, "the chain really is seven deep");
        let rank7 = store.get(9885).expect("seeded");

        // Act / Assert — the fast case: ten levels of slack, so a level-50 target is fine.
        assert_eq!(
            store.select_aura_rank_for_level(rank7, 50, false),
            Some(9885),
            "level + 10 >= spellLevel is the fast case"
        );
        // A level-20 target is thirty levels short of the slack, and with `AutoDownrank` off there
        // is no answer at all — this `None` is what `SPELL_FAILED_LOWLEVEL` is made of.
        assert_eq!(
            store.select_aura_rank_for_level(rank7, 20, false),
            None,
            "recipient is too low level and downranking is off"
        );
        // With it on, the walk steps DOWN from rank 7 and stops at the first rank the target can
        // take — rank 4 (spellLevel 30), because `20 + 10 >= 30` holds and `>= 40` does not. Note
        // it is the ten-level slack that decides, not the target's bare level: rank 4 is a level-30
        // spell being handed to a level-20 player, and that is exactly what upstream intends.
        assert_eq!(
            store.select_aura_rank_for_level(rank7, 20, true),
            Some(5234),
            "AutoDownrank steps down to the highest rank that fits"
        );
        // An OFFENSIVE spell is never rank-selected however far above the target it sits: the
        // `needRankSelection` scan only fires on the positive-aura shapes.
        let mut bolt = SpellTemplate::test_zeroed();
        bolt.id = 25307;
        bolt.spell_level = 60;
        bolt.effect = [2, 0, 0]; // SPELL_EFFECT_SCHOOL_DAMAGE
        bolt.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        assert_eq!(
            store.select_aura_rank_for_level(&bolt, 20, false),
            Some(25307),
            "a damage spell is not a rank-selectable buff"
        );
    }

    /// `Spell::GetCone`: the arc comes from the FIRST rank of the chain, and a spell with no row
    /// anywhere in its chain takes the 60° default.
    ///
    /// Live 2026-08-07: `vanilla.spell_cone` has 709 rows, 122 of which key a spell that exists in
    /// `vanilla.spell_template`; Cleave rank 1 (845) is `conedegrees = 120`, and 16 rows are
    /// NEGATIVE (`-82`, `-90`, `-80`, `-60`, `-15`) — the rear wedges.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetCone` (:7586)
    /// Which effects of a `SPELL_ATTR_SCALES_WITH_CREATURE_LEVEL` spell scale: an aura slot only
    /// for periodic damage / leech / absorb / mana burn / mana leech, any other slot only for an
    /// absolute damage, heal, drain, burn or summon effect; and nothing without the attribute, a
    /// spell level, or both class/level rows.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::CalculateSpellEffectValue`
    /// (:2975-3021)
    #[test]
    fn only_damage_effects_of_a_level_scaled_spell_scale() {
        const PERIODIC_DAMAGE: u32 = 3;
        const MOD_STAT: u32 = 29;
        let mut spell = SpellTemplate::test_zeroed();
        spell.attributes = 0x0008_0000;
        spell.spell_level = 20;
        spell.effect = [6, 6, 2];
        spell.apply_aura = [PERIODIC_DAMAGE, MOD_STAT, 0];
        let mut store = SpellStore::empty();
        store.insert_creature_spell_power(8, 8, 5.0);
        store.insert_creature_spell_power(20, 8, 20.0);
        assert_eq!(
            store.creature_level_spell_scale(&spell, 0, 8, 8),
            Some(0.25)
        );
        assert_eq!(store.creature_level_spell_scale(&spell, 1, 8, 8), None);
        assert_eq!(
            store.creature_level_spell_scale(&spell, 2, 8, 8),
            Some(0.25)
        );
        assert_eq!(
            store.creature_level_spell_scale(&spell, 2, 9, 8),
            None,
            "no row"
        );
        spell.attributes = 0;
        assert_eq!(store.creature_level_spell_scale(&spell, 2, 8, 8), None);
    }

    #[test]
    fn a_cone_angle_is_read_off_the_first_rank_and_defaults_to_sixty_degrees() {
        // Arrange — Cleave rank 1 and a rank 4 chained onto it, only the FIRST carrying a row.
        let mut store = SpellStore::from_templates([845, 20569].map(|id| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell
        }));
        store.augment_chains(std::iter::once((845, 20_569)));
        store.insert_cone_degrees(845, 120);

        // Act / Assert
        assert!(
            (store.cone_radians(845) - 120.0_f32.to_radians()).abs() < f32::EPSILON,
            "the tabled row is read in degrees and answered in radians"
        );
        assert!(
            (store.cone_radians(20_569) - 120.0_f32.to_radians()).abs() < f32::EPSILON,
            "a higher rank inherits its first rank's arc"
        );
        assert!(
            (store.cone_radians(999_999) - std::f32::consts::FRAC_PI_3).abs() < f32::EPSILON,
            "60 degrees is default"
        );
        // A negative row survives its sign: the caller reads it as a REAR wedge.
        store.insert_cone_degrees(845, -82);
        assert!(store.cone_radians(845) < 0.0, "a rear cone stays negative");
    }

    /// `SpellStore::load` reads `spell_cone` through a runtime `sqlx::query_as` rather than the
    /// compile-time-checked macro (widening the macro would mean regenerating the committed `.sqlx`
    /// cache, which this workspace forbids), so nothing offline proves `id` really decodes as `i64`
    /// and `conedegrees` as `i32`. A wrong width fails the whole query at runtime and every cone
    /// silently falls back to 60°, which is exactly the bug this table fixes.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_spell_cone_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act: the production statement, verbatim.
        let rows: Vec<(i64, i32)> =
            sqlx::query_as("SELECT id, conedegrees FROM vanilla.spell_cone")
                .fetch_all(&pool)
                .await?;

        // Assert: the table arrived whole, the sign survived, and the one arc the port's offline
        // test hard-codes is the live one.
        assert!(
            rows.len() > 600,
            "vanilla.spell_cone decoded {} rows; the live table has 709",
            rows.len()
        );
        assert!(
            rows.iter().any(|&(_, degrees)| degrees < 0),
            "16 live rows are negative (rear cones); a decode that loses the sign would turn every \
             tail sweep into a frontal breath"
        );
        assert_eq!(
            rows.iter().find(|&&(id, _)| id == 845).map(|&(_, d)| d),
            Some(120),
            "Cleave rank 1 has a 120 degree arc"
        );
        Ok(())
    }

    /// `SpellStore::load` reads `spell_area` through a runtime `sqlx::query_as` for the same reason,
    /// and this one carries ten columns of two different widths — `quest_start_active`, `gender` and
    /// `autocast` are `smallint` while the rest are `integer`. A wrong width fails the whole query
    /// and every spell becomes location-unrestricted.
    ///
    /// It also pins that the loader KEEPS all five, which is the counter-intuitive half: the id
    /// 31906 reads like Burning Crusade leakage, but `vanilla.spell_template` carries it, its
    /// required aura 30238 carries the `SPELL_AURA_DUMMY` upstream's validation demands, and
    /// `vanilla.conditions` carries entry 1399 — so every load-time check passes and the four
    /// Scourge Invasion rows are live restrictions, not phantoms. A regression that silently drops
    /// them would un-gate spell 31906 everywhere, and only a live-schema test can see it.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_spell_area_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act: the production statement, verbatim.
        let rows: Vec<SpellAreaRow> = sqlx::query_as(
            "SELECT spell, area, quest_start, quest_start_active, quest_end, condition_id, \
                    aura_spell, racemask, gender, autocast \
             FROM vanilla.spell_area",
        )
        .fetch_all(&pool)
        .await?;

        // Assert
        assert_eq!(rows.len(), 5, "the live table has five rows");
        assert!(
            rows.iter().any(|row| row.0 == 6298 && row.1 == 148),
            "spell 6298 is restricted to area 148 (Darkshore)"
        );

        // The three facts that make the four 31906 rows survive upstream's validation, asserted
        // against the live tables rather than assumed — each one is a `continue` in `LoadSpellAreas`
        // that would drop the row.
        let has_spell: Option<i64> = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.spell_template WHERE id IN (31906, 30238)",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            has_spell,
            Some(2),
            "both the restricted spell 31906 and its required aura 30238 have templates here"
        );
        let dummy_aura: Option<i64> = sqlx::query_scalar(
            "SELECT effectapplyauraname2 FROM vanilla.spell_template WHERE id = 30238",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            dummy_aura,
            Some(4),
            "30238 slot 1 is SPELL_AURA_DUMMY, which is what the aura-spell check demands"
        );
        let condition: Option<i32> = sqlx::query_scalar(
            "SELECT condition_entry FROM vanilla.conditions WHERE \
                                condition_entry = 1399",
        )
        .fetch_optional(&pool)
        .await?
        .flatten();
        assert_eq!(
            condition,
            Some(1399),
            "the conditionId the four rows name exists"
        );

        // So the loader keeps all five, and both indexes agree.
        let store = SpellStore::load(&pool).await?;
        assert_eq!(
            store.spell_areas(31_906).len(),
            4,
            "the four Scourge Invasion rows survive every load-time check"
        );
        assert_eq!(
            store.spell_areas(6298).len(),
            1,
            "as does the Darkshore row"
        );
        assert_eq!(
            store.spell_areas_for_area(148).len(),
            1,
            "and it is indexed by its area for the zone-change walk"
        );
        for area in [139, 2057, 2017, 3456] {
            assert_eq!(
                store.spell_areas_for_area(area).len(),
                1,
                "Scourge Invasion area {area} indexes its own row"
            );
        }
        assert!(
            store.spell_areas_for_area(0).is_empty(),
            "area 0 is never indexed, exactly as upstream's `if (spellArea.areaId)` guard leaves it"
        );
        Ok(())
    }

    #[test]
    fn spell_area_accepts_a_ghost_aura_requirement() {
        let mut restricted = sample_spell();
        restricted.id = 6298;

        let mut ghost = sample_spell();
        ghost.id = 8326;
        ghost.apply_aura = [95, 0, 0];

        let spells = HashMap::from([(restricted.id, restricted), (ghost.id, ghost)]);
        let area = SpellArea {
            spell_id: 6298,
            area_id: 148,
            quest_start: 0,
            quest_start_can_active: false,
            quest_end: 0,
            condition_id: 0,
            aura_spell: 8326,
            race_mask: 0,
            gender: GENDER_NONE,
            autocast: false,
        };

        assert_eq!(spell_area_load_error(&area, &spells, &HashMap::new()), None);
    }
}
