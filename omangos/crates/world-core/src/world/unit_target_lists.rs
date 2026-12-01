//! The cast's per-effect unit target lists: upstream's `TempTargetingData.data[i].tmpUnitList`.
//!
//! `Spell::FillTargetMap` runs `Spell::SetTargetMap` once per effect slot, each into the slot's
//! own unit list, so a spell whose slots name different unit target modes lands each effect on its
//! own units: Dominion of Soul (16053) possesses the creature its `TARGET_UNIT_SCRIPT_NEAR_CASTER`
//! slot finds, dummies its caster, and hastes the cast's explicit `TARGET_UNIT_ENEMY`. Every list
//! is then run through `Spell::CheckTarget` — side by side, since the side's target mode decides
//! what it tests, the caster's own entry included — a `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS` spell
//! fails on the first required list that came out empty, and `Spell::AddUnitTarget` merges the lists into
//! `m_UniqueTargetInfo` — one entry per unit, in the order the slots added them, carrying the OR of
//! the effects whose lists held it (`TargetInfo::effectMask`).
//!
//! An effect whose implicit type fills units (`UNIT`, `UNIT_DEST`, `CORPSE`, the area auras)
//! gathers one list per SIDE, A and B, as `SpellTargetMgr` left them
//! ([`spells::spell_targeting_data`]): a later side naming the same target as an earlier one is
//! ignored — dropped (it carries nothing) or folded (its effect's bit joins the earlier side's
//! `targetMask`, so a random target cap picks the same units for both). A `TARGET_UNIT_CASTER`
//! side puts the caster's own entry in, so an effect naming the caster in A and a unit in B lands
//! on both; `REQUIRE_ALL_TARGETS` is judged per side; and an area aura with no single target of its
//! own is owned by its caster.
//!
//! An effect of implicit type `NONE` or `LOCATION_DEST` gathers no unit at all: it runs once per
//! cast with no unit target (`m_targetlessMask`, `AddDestExecution`), see
//! [`MapState::execute_dest_effects`]. Nor does a gameobject, lock or item effect: it runs on its
//! gameobject targets ([`MapState::gameobject_effect_targets`], listed in `SMSG_SPELL_GO` after
//! the units) or on the cast's item target, never on a unit — not on the cast's explicit unit, and
//! not on the caster for a slot naming him. The persistent area aura keeps one list per slot: its
//! executionless sweep.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:533-700),
//! `Spell::FillUnitTargets` (:744-781), `Spell::AddUnitTarget` (:895-959) over
//! classic/src/game/Spells/SpellTargets.cpp `SpellTargetMgr::Initialize` (:315-427)

use std::collections::{HashMap, HashSet};

use shared::ObjectGuid;

use super::MapState;
use crate::spells;

/// `TARGET_UNIT_SCRIPT_NEAR_CASTER`. upstream: classic/src/game/Spells/SpellTargetDefines.h
const TARGET_UNIT_SCRIPT_NEAR_CASTER: u32 = 38;
/// `TARGET_UNIT_FRIEND` (21) and `TARGET_UNIT_RAID` (57): the two single unit modes whose
/// `SetTargetMap` arm pushes the explicit target only when the caster may assist it.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h
const FRIEND_ONLY_MODES: [u32; 2] = [21, 57];

/// Where one effect slot's unit list comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlotSource {
    /// `TARGET_UNIT_SCRIPT_NEAR_CASTER`: the `spell_script_target` creature near the caster.
    Script,
    /// A script-AoE, party/raid or grid-sweep enumerator.
    Area,
    /// A single or chain unit mode resolved from the cast's explicit unit target (`TARGET_UNIT_ENEMY`,
    /// `TARGET_UNIT_FRIEND`, `TARGET_UNIT`, …).
    Explicit,
    /// A location, gameobject, lock or item mode: `SetTargetMap` pushes no unit for it.
    NoUnits,
}

/// One distinct gather: two slots with the same key share one list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListKey {
    /// The explicit unit target, its spell magnet, or its chain.
    Explicit,
    /// The explicit unit target of a `TARGET_UNIT_FRIEND` / `TARGET_UNIT_RAID` side: listed only
    /// when the true caster may assist it.
    ExplicitAssist,
    /// The resolved `TARGET_UNIT_SCRIPT_NEAR_CASTER` creature.
    Script,
    /// An area gather, keyed by the slot's two modes and radius index — upstream folds a later
    /// slot onto an earlier one only when both match (`CheckBoundsEqualForEffects`' radius test).
    Area { a: u32, b: u32, radius: u32 },
    /// No units at all.
    Empty,
}

/// The cast's unit targets once every effect slot has filled its list: upstream's
/// `m_UniqueTargetInfo` before the hit rolls.
#[derive(Debug, Default)]
pub(super) struct UnitTargetLists {
    /// Every unique target in the order the slots added it, the caster's own entry (for a
    /// caster-targeted effect) included.
    order: Vec<ObjectGuid>,
    /// The units the target-side lists gathered, in `order`'s order — the caster only when one of
    /// those lists held it.
    pub(super) units: Vec<ObjectGuid>,
    /// Per gathered unit, the target-side effects whose lists held it.
    slot_masks: HashMap<ObjectGuid, u8>,
    /// The units a `TARGET_TYPE_SPECIAL_DEST` (persistent area aura) slot gathered.
    executionless: HashSet<ObjectGuid>,
    /// The explicit target's chain, when the explicit list is one: a unit's place in it is its
    /// link.
    chain: Option<Vec<ObjectGuid>>,
    /// Whether a `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS` side's list came out empty.
    pub(super) required_slot_empty: bool,
    /// The effects the caster's own entry carries: those of every `TARGET_UNIT_CASTER` side (an
    /// effect naming the caster in A and a unit mode in B lands on both), of an area aura owned by
    /// its caster, and of a caster-targeted effect that fills no units of its own.
    pub(super) caster_mask: u8,
    /// The effects some gathered unit list carries: the cast's target-side effects.
    pub(super) target_mask: u8,
}

impl UnitTargetLists {
    /// `unit`'s place in `m_UniqueTargetInfo` (`usize::MAX` for a unit it does not hold).
    pub(super) fn position(&self, unit: ObjectGuid) -> usize {
        self.order
            .iter()
            .position(|&listed| listed == unit)
            .unwrap_or(usize::MAX)
    }

    /// `m_UniqueTargetInfo`: every unique target in the order the slots added it.
    pub(super) fn unique_targets(&self) -> &[ObjectGuid] {
        &self.order
    }

    /// The target-side effects whose own lists held `unit`.
    pub(super) fn slot_mask(&self, unit: ObjectGuid) -> u8 {
        self.slot_masks.get(&unit).copied().unwrap_or(0)
    }

    /// `unit`'s link in the explicit target's chain (`0` off the chain, and for every unit of a
    /// cast that does not chain).
    pub(super) fn chain_index(&self, unit: ObjectGuid) -> u8 {
        self.chain
            .as_ref()
            .and_then(|chain| chain.iter().position(|&link| link == unit))
            .map_or(0, |link| u8::try_from(link).unwrap_or(u8::MAX))
    }

    /// Whether `unit` reached the list only through a persistent-area slot: it carries no effect
    /// (`TargetInfo::executionless`). upstream: classic/src/game/Spells/Spell.cpp
    /// `Spell::AddUnitTarget` (:953-957)
    pub(super) fn executionless_only(&self, unit: ObjectGuid) -> bool {
        self.executionless.contains(&unit) && self.slot_mask(unit) == 0
    }
}

/// Which source effect `slot` of `spell` gathers its list from. `primary` is the cast's unit
/// target, which only centres an area and so cannot change the answer.
fn slot_source(
    spell: &spells::SpellTemplate,
    slot: usize,
    caster: ObjectGuid,
    primary: ObjectGuid,
) -> SlotSource {
    let (a, b) = spells::effect_target_modes(spell, slot);
    if a == TARGET_UNIT_SCRIPT_NEAR_CASTER || b == TARGET_UNIT_SCRIPT_NEAR_CASTER {
        SlotSource::Script
    } else if MapState::names_area_list(spell, slot, caster, primary) {
        SlotSource::Area
    } else if [a, b]
        .into_iter()
        .any(|mode| mode != spells::TARGET_UNIT_CASTER && spells::is_unit_target_type(mode))
    {
        SlotSource::Explicit
    } else {
        SlotSource::NoUnits
    }
}

/// The effect whose list effect `index` lands on: itself, or the slot a `TARGET_TYPE_UNKNOWN`
/// effect was folded onto.
fn list_owner(folds: &[Option<(usize, u32)>; spells::MAX_EFFECT_INDEX], index: usize) -> usize {
    folds
        .get(index)
        .copied()
        .flatten()
        .map_or(index, |(source, _)| source)
}

/// The cast's unit target as `m_targets` holds it: the target the cast was aimed at, which only a
/// `TARGET_UNIT_SCRIPT_NEAR_CASTER` slot replaces with the creature it found. When some
/// target-side slot resolves its list from the explicit target (Dominion of Soul's
/// `TARGET_UNIT_ENEMY`), that target stays the cast's; otherwise the script creature stands for it,
/// as a spell whose only unit is the scripted one is aimed at that creature.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` (:2889-2894, the
/// creature pushed into the slot's `tempUnitList` only)
pub(super) fn cast_unit_target(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    explicit: ObjectGuid,
    script_unit: ObjectGuid,
) -> ObjectGuid {
    if explicit == script_unit {
        return explicit;
    }
    let (_, target_mask) = world.split_landing_effects(spell);
    let script_targets = world.sim.spell_store.script_targets(spell.id);
    let folds = spells::unknown_effect_fold_sources(spell, script_targets);
    let data = spells::spell_targeting_data(spell, script_targets);
    let explicit_slot = (0..spells::MAX_EFFECT_INDEX).any(|index| {
        if data
            .implicit_type
            .get(index)
            .is_some_and(|&kind| spells::implicit_type_fills_units(kind))
        {
            // A unit-filling effect resolves the explicit target on any side naming it.
            return effect_sides(spell, &data, index).iter().any(|side| {
                let view = side_view(spell, index, side.mode);
                side_source(
                    view.as_ref().unwrap_or(spell),
                    index,
                    side.mode,
                    caster,
                    explicit,
                ) == SideSource::Explicit
            });
        }
        target_mask & (1 << index) != 0
            && slot_source(spell, list_owner(&folds, index), caster, explicit)
                == SlotSource::Explicit
    });
    if explicit_slot { explicit } else { script_unit }
}

/// Inputs to [`fill_unit_target_lists`] beyond the caster and the spell.
pub(super) struct ListInputs {
    /// The cast's unit target (after a spell magnet replaced it).
    pub(super) target: ObjectGuid,
    /// The creature a `TARGET_UNIT_SCRIPT_NEAR_CASTER` slot resolved to.
    pub(super) script_unit: ObjectGuid,
    /// The spell magnet that pulled the cast, which every explicit-target slot lands on.
    pub(super) magnet: Option<ObjectGuid>,
    /// Whether the cast is a triggered one (`m_IsTriggeredSpell`), which may name an unselectable
    /// unit (`m_ignoreUnselectableTarget`).
    pub(super) triggered: bool,
}

/// One `AddUnitTarget` call of the fill, in `m_UniqueTargetInfo` order: the caster's own entry,
/// or one side's (or legacy slot's) gathered list.
#[derive(Clone, Debug)]
enum Entry {
    /// A `TARGET_UNIT_CASTER` side (or an area aura with no single target of its own): the caster,
    /// carrying the side's effects.
    Caster(u8),
    /// The side's units once `Spell::CheckTarget` ran over them, carrying `mask`; `executionless`
    /// for a persistent-area slot's sweep.
    Units {
        units: Vec<ObjectGuid>,
        mask: u8,
        executionless: bool,
    },
}

/// One side's `Spell::CheckTarget` arguments beyond the unit itself.
#[derive(Clone, Copy, Debug)]
struct SideCheck {
    /// The effect the side belongs to (`eff`).
    index: usize,
    /// Whether it is the effect's B side (`targetB`).
    target_b: bool,
    /// Whether the side was filled from the spell's `Targets` flags, naming a unit but neither an
    /// ally nor an enemy (`neutralFlagFill`).
    neutral_fill: bool,
    /// Whether an area enumerator gathered the side, which already ran the line-of-sight test of
    /// its target row against the point it swept from.
    swept: bool,
}

/// Where one side of an effect slot gathers its units from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SideSource {
    /// `TARGET_UNIT_CASTER`: the caster itself, held to `Spell::CheckTarget` as a caster-mode unit.
    Caster,
    /// `TARGET_UNIT_SCRIPT_NEAR_CASTER`: the `spell_script_target` creature near the caster.
    Script,
    /// A script-AoE, party/raid or grid-sweep enumerator.
    Area,
    /// A single or chain unit mode resolved from the cast's explicit unit target.
    Explicit,
    /// A location, gameobject or lock mode: `SetTargetMap` pushes no unit for it.
    NoUnits,
}

/// Which source one side naming `mode` gathers from. `view` is the slot as that side alone sees
/// it ([`side_view`]); the area enumerators are keyed on the slot's two modes.
fn side_source(
    view: &spells::SpellTemplate,
    index: usize,
    mode: u32,
    caster: ObjectGuid,
    primary: ObjectGuid,
) -> SideSource {
    if mode == spells::TARGET_UNIT_CASTER {
        SideSource::Caster
    } else if mode == TARGET_UNIT_SCRIPT_NEAR_CASTER {
        SideSource::Script
    } else if !spells::is_unit_target_type(mode) {
        SideSource::NoUnits
    } else if MapState::names_area_list(view, index, caster, primary) {
        SideSource::Area
    } else {
        SideSource::Explicit
    }
}

/// Effect `index` as its side naming `mode` alone sees it: `None` (the row itself) unless both of
/// the slot's modes are unit modes, when the area enumerators — which match a mode in either
/// side — would otherwise answer for the other side too; then a copy with `mode` alone in A.
/// upstream: `Spell::SetTargetMap(effIndex, targetMode, …)`, called once per side
fn side_view(
    spell: &spells::SpellTemplate,
    index: usize,
    mode: u32,
) -> Option<spells::SpellTemplate> {
    let a = spell.implicit_target_a.get(index).copied().unwrap_or(0);
    let b = spell.implicit_target_b.get(index).copied().unwrap_or(0);
    if !(spells::is_unit_target_type(a) && spells::is_unit_target_type(b)) {
        return None;
    }
    let mut view = spell.clone();
    if let Some(slot) = view.implicit_target_a.get_mut(index) {
        *slot = mode;
    }
    if let Some(slot) = view.implicit_target_b.get_mut(index) {
        *slot = spells::TARGET_NONE;
    }
    Some(view)
}

/// One side effect `index` gathers: which side, the target mode it gathers with, and whether
/// that mode is the row's own (a side filled from the spell's `Targets` flags has none, so its
/// list is never held to `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS`).
#[derive(Clone, Copy, Debug)]
struct EffectSide {
    side: usize,
    mode: u32,
    own_mode: bool,
}

/// The sides effect `index` gathers, per `data`: its A and B modes less an ignored side and an
/// empty mode. A row naming neither mode fills from the spell's `Targets` flags when they suit
/// the effect's implicit type — the explicit unit target, for a unit or corpse flag, into A, and
/// nothing for an item or destination flag — and otherwise from the effect kind's default
/// target. An area aura reads its raw modes, and skips a B side that enumerates an area. A
/// `UNIT_DEST` effect neither of whose modes is a unit one also fills its A side from the unit
/// flags, beside the sides its modes name.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:551-595) +
/// `Spell::FillFromTargetFlags` (:7801-7835) over classic/src/game/Spells/SpellTargets.cpp
/// `SpellTargetMgr::CanEffectBeFilledWithMask` (:470-485)
fn effect_sides(
    spell: &spells::SpellTemplate,
    data: &spells::SpellTargetingData,
    index: usize,
) -> Vec<EffectSide> {
    let kind = data
        .implicit_type
        .get(index)
        .copied()
        .unwrap_or(spells::EffectTargetType::Unknown);
    let area_aura = kind == spells::EffectTargetType::SpecialUnit;
    let raw = (
        spell.implicit_target_a.get(index).copied().unwrap_or(0),
        spell.implicit_target_b.get(index).copied().unwrap_or(0),
    );
    if !area_aura
        && raw == (spells::TARGET_NONE, spells::TARGET_NONE)
        && spell.targets != 0
        && spells::can_effect_be_filled_with_mask(kind, spell.targets)
    {
        return if spells::target_flags_name_a_unit(spell.targets) {
            vec![EffectSide {
                side: 0,
                mode: spells::TARGET_UNIT,
                own_mode: false,
            }]
        } else {
            Vec::new()
        };
    }
    let (a, b) = if area_aura {
        raw
    } else {
        spells::effect_target_modes(spell, index)
    };
    let ignored = data.ignored.get(index).copied().unwrap_or([true; 2]);
    let mut sides: Vec<EffectSide> = [(0, a), (1, b)]
        .into_iter()
        .filter(|&(side, mode)| {
            mode != spells::TARGET_NONE
                && !ignored.get(side).copied().unwrap_or(true)
                && !(area_aura && side == 1 && spells::is_aoe_target(mode))
        })
        .map(|(side, mode)| EffectSide {
            side,
            mode,
            own_mode: true,
        })
        .collect();
    // "special case - no unit target, but need to check for valid units": a `UNIT_DEST` effect
    // whose two modes name no unit (Teleport to Molten Core's lone `TARGET_LOCATION_DATABASE`)
    // fills its A list from the `Targets` flags as well — with no `CanEffectBeFilledWithMask`
    // gate — and that list is held to `CheckTarget` with the A mode's row.
    if kind == spells::EffectTargetType::UnitDest
        && !spells::is_unit_type_target(raw.0)
        && !spells::is_unit_type_target(raw.1)
        && spells::target_flags_name_a_unit(spell.targets)
        && !ignored.first().copied().unwrap_or(true)
    {
        sides.push(EffectSide {
            side: 0,
            mode: spells::TARGET_UNIT,
            own_mode: false,
        });
    }
    sides
}

/// Effect `index`'s `targetMask` for `side`, narrowed to the effects `carried` may land.
fn side_mask(data: &spells::SpellTargetingData, index: usize, side: usize, carried: u8) -> u8 {
    data.target_mask
        .get(index)
        .and_then(|sides| sides.get(side))
        .copied()
        .unwrap_or(0)
        & carried
}

/// Fills one unit list per effect side, runs each through `Spell::CheckTarget` with that side's
/// target mode ([`check_target`]), judges `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS` per side, and merges the lists into
/// `m_UniqueTargetInfo`'s order and per-unit effect masks.
///
/// An effect whose implicit type fills units gathers per side, as `SpellTargetMgr` left its sides:
/// an ignored side gathers nothing (a dropped one carries nothing either, a folded one's effect
/// rides the earlier side's `targetMask`), a `TARGET_UNIT_CASTER` side puts the caster's own entry
/// in, and an area aura with no single target of its own falls back on the caster. A `NONE` or
/// `LOCATION_DEST` effect gathers nothing: it is no unit's, and runs once per cast; nor does a
/// gameobject, lock or item effect. The persistent area aura keeps one list per slot, its
/// executionless sweep (see the module doc).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:533-700) →
/// `Spell::SetTargetMap` → `Spell::FillUnitTargets` (:744-781) → `Spell::AddUnitTarget` (:895-959)
#[expect(
    clippy::too_many_lines,
    reason = "one FillTargetMap walk: the per-side unit fill, the area-aura owner fallback, the per-slot fill of the other effects and the AddUnitTarget merge"
)]
pub(super) fn fill_unit_target_lists(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    inputs: &ListInputs,
) -> UnitTargetLists {
    let (split_caster_mask, target_mask) = world.split_landing_effects(spell);
    let executionless_mask = spells::executionless_effect_mask(spell);
    let script_targets = world.sim.spell_store.script_targets(spell.id);
    let folds = spells::unknown_effect_fold_sources(spell, script_targets);
    let data = spells::spell_targeting_data(spell, script_targets);
    // The effects a unit-filling side may carry: the landing ones that fill units themselves, or
    // ride a fold onto a side that does.
    let carried_by_sides = (0..spells::MAX_EFFECT_INDEX)
        .filter(|&index| {
            data.implicit_type.get(index).is_some_and(|&kind| {
                spells::implicit_type_fills_units(kind) || kind == spells::EffectTargetType::Unknown
            })
        })
        .fold(0_u8, |mask, index| mask | (1 << index))
        & (split_caster_mask | target_mask);
    let all_or_nothing = spell.attributes_ex & spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS != 0;
    let mut lists: Vec<(ListKey, Vec<ObjectGuid>)> = Vec::new();
    let mut chain = None;
    let mut entries: Vec<Entry> = Vec::new();
    let mut required_slot_empty = false;
    for index in 0..spells::MAX_EFFECT_INDEX {
        let bit = 1_u8 << index;
        if spell.effect.get(index).copied().unwrap_or(0) == 0 {
            continue;
        }
        let kind = data
            .implicit_type
            .get(index)
            .copied()
            .unwrap_or(spells::EffectTargetType::Unknown);
        if spells::implicit_type_fills_units(kind) {
            let mut had_single_target = false;
            for EffectSide {
                side,
                mode,
                own_mode,
            } in effect_sides(spell, &data, index)
            {
                had_single_target |= spells::is_single_unit_target(mode);
                let mask = side_mask(&data, index, side, carried_by_sides);
                let view = side_view(spell, index, mode);
                let view = view.as_ref().unwrap_or(spell);
                let source = side_source(view, index, mode, caster, inputs.target);
                let check = SideCheck {
                    index,
                    target_b: side == 1,
                    neutral_fill: !own_mode && spells::target_flags_fill_neutrally(spell.targets),
                    swept: source == SideSource::Area,
                };
                let (key, gathered) = match source {
                    SideSource::Caster => {
                        // The caster's own entry is held to `CheckTarget` like any other unit.
                        let kept =
                            !check_targets(world, caster, spell, inputs, vec![caster], check)
                                .is_empty();
                        if !kept && all_or_nothing && own_mode {
                            required_slot_empty = true;
                        }
                        entries.push(Entry::Caster(if kept { mask } else { 0 }));
                        continue;
                    }
                    SideSource::NoUnits => (ListKey::Empty, None),
                    SideSource::Script => (ListKey::Script, None),
                    SideSource::Explicit if FRIEND_ONLY_MODES.contains(&mode) => {
                        (ListKey::ExplicitAssist, None)
                    }
                    SideSource::Explicit => (ListKey::Explicit, None),
                    SideSource::Area => {
                        area_list(world, caster, view, inputs.target, index, &lists)
                            .unwrap_or((ListKey::Empty, None))
                    }
                };
                let list = gather(
                    world, caster, spell, inputs, key, gathered, &mut lists, &mut chain,
                );
                let mut units = lists
                    .get(list)
                    .map(|(_, units)| units.clone())
                    .unwrap_or_default();
                // `SetTargetMap`'s tail: an exclude-caster spell takes the caster out of every list
                // but a `TARGET_UNIT_CASTER` one.
                // upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2693-2696)
                if spell.attributes_ex & spells::SPELL_ATTR_EX_EXCLUDE_CASTER != 0 {
                    units.retain(|&unit| unit != caster);
                }
                let units = check_targets(world, caster, spell, inputs, units, check);
                let units = cap_swept(world, caster, spell, check, units);
                flag_caster_for_listed_players(world, caster, &units);
                // `FillUnitTargets`' all-or-nothing gate, per side.
                if all_or_nothing
                    && own_mode
                    && spells::target_mode_requires_units(mode)
                    && units.is_empty()
                {
                    required_slot_empty = true;
                }
                entries.push(Entry::Units {
                    units,
                    mask,
                    executionless: false,
                });
            }
            // An area aura with no single unit target of its own is owned by its caster, pushed
            // into its A list and so checked as an A-side unit.
            // upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:567-568)
            let a_ignored = data
                .ignored
                .get(index)
                .and_then(|sides| sides.first())
                .copied()
                .unwrap_or(true);
            if kind == spells::EffectTargetType::SpecialUnit && !had_single_target && !a_ignored {
                let check = SideCheck {
                    index,
                    target_b: false,
                    neutral_fill: false,
                    swept: false,
                };
                let kept =
                    !check_targets(world, caster, spell, inputs, vec![caster], check).is_empty();
                let mask = side_mask(&data, index, 0, carried_by_sides);
                entries.push(Entry::Caster(if kept { mask } else { 0 }));
            }
            continue;
        }
        if carried_by_sides & bit != 0 {
            // A `TARGET_TYPE_UNKNOWN` effect folded onto a unit-filling side rides that side.
            continue;
        }
        // A gameobject, lock or item effect gathers no unit — not the cast's explicit unit, nor
        // the caster for a slot naming him: `FillTargetMap` hands its objects to `AddGOTarget` and
        // its item to `AddItemTarget`, and never calls `FillUnitTargets` for it. Its objects ride
        // the cast's `SMSG_SPELL_GO` as gameobject targets
        // ([`MapState::gameobject_effect_targets`]).
        // upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:631-681)
        if spells::object_effect_mask(spell) & bit != 0 {
            continue;
        }
        // What is left is the persistent area aura (`TARGET_TYPE_SPECIAL_DEST`): it sweeps its
        // area but never the explicit target, and its units only ride the cast's GO.
        if executionless_mask & bit == 0 {
            continue;
        }
        let owner = list_owner(&folds, index);
        let source = slot_source(spell, owner, caster, inputs.target);
        let (key, gathered) = match source {
            SlotSource::Script => (ListKey::Script, None),
            SlotSource::Area => area_list(world, caster, spell, inputs.target, owner, &lists)
                .unwrap_or((ListKey::Empty, None)),
            SlotSource::Explicit | SlotSource::NoUnits => (ListKey::Empty, None),
        };
        let swept = matches!(key, ListKey::Area { .. });
        let list = gather(
            world, caster, spell, inputs, key, gathered, &mut lists, &mut chain,
        );
        let mut units = lists
            .get(list)
            .map(|(_, units)| units.clone())
            .unwrap_or_default();
        if spell.attributes_ex & spells::SPELL_ATTR_EX_EXCLUDE_CASTER != 0 {
            units.retain(|&unit| unit != caster);
        }
        let check = SideCheck {
            index: owner,
            target_b: false,
            neutral_fill: false,
            swept,
        };
        let units = check_targets(world, caster, spell, inputs, units, check);
        let units = cap_swept(world, caster, spell, check, units);
        flag_caster_for_listed_players(world, caster, &units);
        // `FillUnitTargets`' all-or-nothing gate for the persistent area aura's sweep.
        if owner == index && spells::requires_unit_targets_at(spell, index) && units.is_empty() {
            required_slot_empty = true;
        }
        entries.push(Entry::Units {
            units,
            mask: 0,
            executionless: true,
        });
    }
    // `AddUnitTarget`, side by side: a unit joins `m_UniqueTargetInfo` the first time a list
    // holds it and gathers the effects of every list that does; the caster's own entry joins in
    // its caster side's turn.
    let mut merged = UnitTargetLists {
        chain,
        required_slot_empty,
        ..UnitTargetLists::default()
    };
    for entry in entries {
        match entry {
            Entry::Caster(mask) => {
                merged.caster_mask |= mask;
                if mask != 0 && !merged.order.contains(&caster) {
                    merged.order.push(caster);
                }
            }
            Entry::Units {
                units,
                mask,
                executionless,
            } => {
                if !executionless {
                    merged.target_mask |= mask;
                }
                for unit in units {
                    if !merged.order.contains(&unit) {
                        merged.order.push(unit);
                    }
                    if !merged.units.contains(&unit) {
                        merged.units.push(unit);
                    }
                    *merged.slot_masks.entry(unit).or_default() |= mask;
                    if executionless {
                        merged.executionless.insert(unit);
                    }
                }
            }
        }
    }
    // `units` follows `order`: the caster's entry may have been placed ahead of a unit a later
    // list gathered after an earlier one did.
    let mut units = std::mem::take(&mut merged.units);
    units.sort_by_key(|&unit| merged.position(unit));
    merged.units = units;
    merged
}

/// `FillUnitTargets`' PvP block over one side's filtered list: a player caster listing a unit whose
/// beneficiary player is someone else, PvP-flagged and no duel opponent of his, flags himself and
/// loses his `AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS` auras. The list decides alone: a helpful
/// spell does it as a hostile one does, and a cast the target map then fails has done it already.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:755-765) over
/// classic/src/game/Entities/Unit.cpp `Unit::GetBeneficiaryPlayer` (:6488-6494), `Unit::GetMaster`
/// (:6714-6718)
pub(super) fn flag_caster_for_listed_players(
    world: &mut MapState,
    caster: ObjectGuid,
    units: &[ObjectGuid],
) {
    if !caster.is_player() {
        return;
    }
    let flags = units.iter().any(|&unit| {
        let owner = world
            .charmer_of(unit)
            .unwrap_or_else(|| world.controlling_player(unit));
        owner.is_player()
            && owner != caster
            && world.is_pvp_flagged(owner)
            && !world.in_duel_with(caster, owner)
    });
    if flags {
        world.update_pvp(caster, true, false);
        super::aura_state::interrupt_auras(
            world,
            caster,
            super::aura_state::AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS,
        );
    }
}

/// The index in `lists` of the list `key` names, gathering it unless an identical gather is
/// already listed. `gathered` is an area key's units. The list is the side's raw `tempUnitList`:
/// each side runs its own copy through `Spell::CheckTarget` ([`check_targets`]).
#[expect(
    clippy::too_many_arguments,
    reason = "the fill's shared state: the lists so far and the explicit target's chain"
)]
fn gather(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    inputs: &ListInputs,
    key: ListKey,
    gathered: Option<Vec<ObjectGuid>>,
    lists: &mut Vec<(ListKey, Vec<ObjectGuid>)>,
    chain: &mut Option<Vec<ObjectGuid>>,
) -> usize {
    if let Some(list) = lists.iter().position(|(listed, _)| *listed == key) {
        return list;
    }
    let raw = match key {
        ListKey::Area { .. } => gathered.unwrap_or_default(),
        ListKey::Script => vec![inputs.script_unit],
        ListKey::Empty => Vec::new(),
        // `TARGET_UNIT_FRIEND` / `TARGET_UNIT_RAID` push the cast's unit only when the true
        // caster may assist it with the spell — a heal aimed at a hostile creature lands nowhere.
        // upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2397-2405)
        ListKey::ExplicitAssist => {
            if world.can_assist_spell(caster, inputs.target) {
                vec![inputs.target]
            } else {
                Vec::new()
            }
        }
        ListKey::Explicit => match inputs.magnet {
            Some(magnet) => vec![magnet],
            None => match world.spell_chain_targets(caster, spell, inputs.target) {
                Some(links) => {
                    *chain = Some(links.clone());
                    links
                }
                None => vec![inputs.target],
            },
        },
    };
    lists.push((key, raw));
    lists.len() - 1
}

/// Effect `slot`'s area list key, gathering it unless an identical gather is already listed:
/// `None` when the slot names no area enumerator.
fn area_list(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    primary: ObjectGuid,
    slot: usize,
    lists: &[(ListKey, Vec<ObjectGuid>)],
) -> Option<(ListKey, Option<Vec<ObjectGuid>>)> {
    let key = ListKey::Area {
        a: spell.implicit_target_a.get(slot).copied().unwrap_or(0),
        b: spell.implicit_target_b.get(slot).copied().unwrap_or(0),
        radius: spell.radius_index.get(slot).copied().unwrap_or(0),
    };
    if lists.iter().any(|(listed, _)| *listed == key) {
        return Some((key, None));
    }
    world
        .spell_area_targets_at(caster, spell, primary, slot)
        .map(|units| (key, Some(units)))
}

/// `Spell::CheckTarget` over one side's list: [`check_target`] per unit, then a native
/// `SpellScript::OnCheckTarget` veto (Thaddius's charge sparing raiders who share it) over the
/// survivors.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget` (:6936-7093), run per side by
/// `Spell::FillUnitTargets` (:739-746)
fn check_targets(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    inputs: &ListInputs,
    units: Vec<ObjectGuid>,
    side: SideCheck,
) -> Vec<ObjectGuid> {
    let kept = units
        .into_iter()
        .filter(|&unit| check_target(world, caster, spell, inputs, side, unit))
        .collect();
    world.filter_script_targets(caster, spell.id, kept)
}

/// `Spell::CheckTarget(unit, eff, false, false, EXCEPTION_NONE)` asked on its own, outside a
/// target fill: effect `index`'s A side, no magnet, no neutral `Targets` fill and no enumerator's
/// sight test standing in for its own, then the spell script's `OnCheckTarget` veto. `named` is
/// the cast's unit target (`m_targets.getUnitTarget()`), `triggered` its `m_IsTriggeredSpell`.
/// Cannibalize's cast check runs it over the corpse its searcher finds.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget` (:6936-7093)
pub(super) fn check_target_alone(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    index: usize,
    named: ObjectGuid,
    triggered: bool,
    unit: ObjectGuid,
) -> bool {
    let inputs = ListInputs {
        target: named,
        script_unit: ObjectGuid::EMPTY,
        magnet: None,
        triggered,
    };
    let side = SideCheck {
        index,
        target_b: false,
        neutral_fill: false,
        swept: false,
    };
    !check_targets(world, caster, spell, &inputs, vec![unit], side).is_empty()
}

/// `Spell::FilterTargetMap`'s target cap over one side's list once `Spell::CheckTarget` has run on
/// it: an area enumerator's list is trimmed to the cast's `MaxAffectedTargets`
/// ([`MapState::cap_area_targets`]) only now, so a unit the checks strike off (a corpse, a unit of
/// the wrong creature type) never takes a place a living one would have had. A single or chain
/// side holds no more units than the cap would leave. A near-caster sweep is a chain row
/// (`SCHEME_CLOSEST_CHAIN`), which no `MaxAffectedTargets` cap trims: see `area_gather_at`'s
/// near-caster arms.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:749-757, `CheckTarget`
/// then `FilterTargetMap`) over classic/src/game/Spells/SpellTargets.cpp
/// `SpellTargetMgr::Initialize` (:451-454)
fn cap_swept(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    side: SideCheck,
    mut units: Vec<ObjectGuid>,
) -> Vec<ObjectGuid> {
    let mode = if side.target_b {
        spell.implicit_target_b.get(side.index)
    } else {
        spell.implicit_target_a.get(side.index)
    }
    .copied()
    .unwrap_or(0);
    if side.swept && !spells::is_chain_target(mode) {
        world.cap_area_targets(caster, spell, &mut units);
    }
    units
}

/// `UNIT_FLAG_UNTARGETABLE`. upstream: classic/src/game/Entities/Unit.h (:482)
const UNIT_FLAG_UNTARGETABLE: u32 = 0x0001_0000;
/// `UNIT_FLAG_UNINTERACTIBLE`. upstream: classic/src/game/Entities/Unit.h (:491)
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
/// `UNIT_VIS_FLAG_GHOST`. upstream: classic/src/game/Entities/Unit.h (:123)
const UNIT_VIS_FLAG_GHOST: u8 = 0x01;
/// `SPELL_ATTR_ALLOW_CAST_WHILE_DEAD`. upstream: classic/src/game/Spells/SpellDefines.h (:53)
const SPELL_ATTR_ALLOW_CAST_WHILE_DEAD: u32 = 0x0080_0000;
/// `SPELL_ATTR_EX3_ONLY_ON_PLAYER`. upstream: classic/src/game/Spells/SpellDefines.h (:146)
const SPELL_ATTR_EX3_ONLY_ON_PLAYER: u32 = 0x0000_0100;
/// `SPELL_ATTR_EX3_ONLY_ON_GHOSTS`. upstream: classic/src/game/Spells/SpellDefines.h (:150)
const SPELL_ATTR_EX3_ONLY_ON_GHOSTS: u32 = 0x0000_1000;
/// `SPELL_ATTR_EX3_NOT_ON_AOE_IMMUNE`. upstream: classic/src/game/Spells/SpellDefines.h (:169)
const SPELL_ATTR_EX3_NOT_ON_AOE_IMMUNE: u32 = 0x8000_0000;
/// `TARGET_UNIT_CASTER_PET`. upstream: classic/src/game/Spells/SpellTargetDefines.h
const TARGET_UNIT_CASTER_PET: u32 = 5;
/// `SPELL_EFFECT_SUMMON_PLAYER`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:111)
const EFFECT_SUMMON_PLAYER: i32 = 85;
/// `SPELL_EFFECT_RESURRECT_NEW`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:139)
const EFFECT_RESURRECT_NEW: i32 = 113;

/// Whether `unit`, gathered on `side`, survives `Spell::CheckTarget`'s filters:
///
/// * the creature-type mask (unless the effect's A mode is the caster, or a magnet pulled the
///   cast — `EXCEPTION_MAGNET`, which upstream raises for every list once a magnet is found);
/// * for a unit other than the caster: an unselectable unit is passed by unless it is the cast's
///   own target, the caster's pet, or the cast is triggered; a GM-invisible player always, and a
///   GM-mode player by an effect harmful to him; and `CANNOT_CAST_ON_TAPPED` drops a player's
///   creature target tapped outside his group;
/// * unless the side is a script mode or a neutral `Targets` fill: line of sight (from the casting
///   object, or the swept point, per the mode's `los` row — an area side was already tested by its
///   enumerator), `ONLY_ON_GHOSTS`, and the dead-target rule: a player's spell that may not name a
///   corpse passes a dead unit by, and so does any spell of a helpful mode;
/// * outside a caster mode: an untargetable unit, and an in-combat one for `ONLY_PEACEFUL_TARGETS`;
/// * a totem for `NOT_ON_AOE_IMMUNE`, a non-player for `ONLY_ON_PLAYER`, and a unit above
///   `MaxTargetLevel`.
///
/// A guid that is no unit on the map (a gameobject or item an object effect runs on) passes.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget` (:6936-7076)
fn check_target(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    inputs: &ListInputs,
    side: SideCheck,
    unit: ObjectGuid,
) -> bool {
    let Some(entity) = world.sim.map.get(unit) else {
        return true;
    };
    let vis_flags = match entity {
        super::Entity::Player(player) => player.vis_flags,
        super::Entity::Creature(creature) => creature.vis_flags,
        super::Entity::GameObject(_) => return true,
    };
    let unit_flags = entity.unit_flags();
    let index = side.index;
    let mode_a = spell.implicit_target_a.get(index).copied().unwrap_or(0);
    let mode = if side.target_b {
        spell.implicit_target_b.get(index).copied().unwrap_or(0)
    } else {
        mode_a
    };
    let magnet = inputs.magnet.is_some();
    if !magnet
        && mode_a != spells::TARGET_UNIT_CASTER
        && !world.check_target_creature_type(unit, spell)
    {
        return false;
    }
    let script_target = spells::is_unit_script_target(mode) || side.neutral_fill;
    if unit != caster {
        if world.unit_master(unit) != Some(caster)
            && !script_target
            && !inputs.triggered
            && unit != inputs.target
            && unit_flags & UNIT_FLAG_UNINTERACTIBLE != 0
        {
            return false;
        }
        if unit.is_player() {
            if world.sim.gm.invisible.contains(&unit) {
                return false;
            }
            if world.sim.gm.mode.contains(&unit)
                && !effect_positive_toward(world, caster, spell, index, unit)
            {
                return false;
            }
        }
        if world.tapped_by_someone_else(spell, caster, unit) {
            return false;
        }
    }
    if !script_target {
        if !target_sighted(world, caster, spell, inputs, side, mode, unit) {
            return false;
        }
        if spell.attributes_ex3 & SPELL_ATTR_EX3_ONLY_ON_GHOSTS != 0
            && vis_flags & UNIT_VIS_FLAG_GHOST == 0
        {
            return false;
        }
        if !super::party_area_targets::allows_dead_target(spell) && world.unit_is_dead(unit) {
            if caster.is_player()
                && (unit != caster || spell.attributes & SPELL_ATTR_ALLOW_CAST_WHILE_DEAD == 0)
            {
                return false;
            }
            if unit != caster && spells::is_helpful_target(mode) {
                return false;
            }
        }
    }
    if mode != spells::TARGET_UNIT_CASTER && mode != TARGET_UNIT_CASTER_PET {
        if unit_flags & UNIT_FLAG_UNTARGETABLE != 0 {
            return false;
        }
        if spell.attributes_ex & spells::SPELL_ATTR_EX_ONLY_PEACEFUL_TARGETS != 0
            && world.sim.unit_in_combat(unit.raw())
        {
            return false;
        }
    }
    if spell.attributes_ex3 & SPELL_ATTR_EX3_NOT_ON_AOE_IMMUNE != 0 && world.is_totem(unit) {
        return false;
    }
    if spell.attributes_ex3 & SPELL_ATTR_EX3_ONLY_ON_PLAYER != 0
        && !unit.is_player()
        && mode != spells::TARGET_UNIT_CASTER
    {
        return false;
    }
    spell.max_target_level == 0 || u32::from(world.sim.unit_level(unit)) <= spell.max_target_level
}

/// `IsPositiveEffect(m_spellInfo, eff, affectiveCaster, target)`: whether effect `index` is
/// helpful toward `unit` — a neutral target mode reads harmful toward a unit the caster may attack.
/// upstream: classic/src/game/Spells/SpellMgr.h `IsPositiveEffect` (:1156)
fn effect_positive_toward(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    index: usize,
    unit: ObjectGuid,
) -> bool {
    let hostile = caster != unit && world.spell_attack_admits(caster, unit, false);
    let store = &world.sim.spell_store;
    let bit = u8::try_from(index).map_or(0, |index| 1_u8 << index);
    spells::is_positive_effect_mask_toward(spell, bit, &|id| store.get(id), hostile)
}

/// `Spell::CheckTarget`'s line-of-sight switch for `unit` on `side` (target mode `mode`): a
/// summon-player effect reaches anywhere; a resurrect-new effect needs its target in sight, as
/// this port carries no corpse target beside a unit target to fall back on; any other effect not
/// exempt by `IsIgnoreLosSpellEffect` (nor by a magnet, nor already tested by its area
/// enumerator) tests the mode's `los` row — the casting object for `TARGET_LOS_CASTER` (but never
/// the caster himself, nor a chain, whose jumps are tested as the chain walks), the cast's source
/// or destination point otherwise.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckTarget` (:6986-7029)
fn target_sighted(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    inputs: &ListInputs,
    side: SideCheck,
    mode: u32,
    unit: ObjectGuid,
) -> bool {
    let Some(at) = world.sim.map.get(unit).map(super::Entity::position) else {
        return true;
    };
    let Some(from) = world.sim.map.get(caster).map(super::Entity::position) else {
        return true;
    };
    match spell.effect.get(side.index).copied().unwrap_or(0) {
        EFFECT_SUMMON_PLAYER => true,
        EFFECT_RESURRECT_NEW => {
            unit == caster
                || world.area_gather_sighted(caster, super::GatherLos::Caster, &from, unit, &at)
        }
        _ if inputs.magnet.is_some()
            || side.swept
            || ignores_los_effect(spell, side.index, side.target_b) =>
        {
            true
        }
        _ => match spells::target_los(mode) {
            spells::TargetLos::Caster => {
                unit == caster
                    || spells::is_chain_target(mode)
                    || world.area_gather_sighted(caster, super::GatherLos::Caster, &from, unit, &at)
            }
            // `m_targets.getSource`: the source location the cast carries, else the caster.
            spells::TargetLos::Src => {
                let mut point = from;
                if let Some((x, y, z)) =
                    world.cast_source_point(caster, spell, side.index, side.target_b)
                {
                    point.x = x;
                    point.y = y;
                    point.z = z;
                }
                world.area_gather_sighted(caster, super::GatherLos::Point, &point, unit, &at)
            }
            spells::TargetLos::Dest => {
                let mut point = world
                    .sim
                    .map
                    .get(inputs.target)
                    .map_or(from, super::Entity::position);
                if let Some(&(x, y, z)) = world.sim.cast.dests.get(&caster) {
                    point.x = x;
                    point.y = y;
                    point.z = z;
                }
                world.area_gather_sighted(caster, super::GatherLos::Point, &point, unit, &at)
            }
        },
    }
}

/// `IsIgnoreLosSpellEffect`: whether effect `index`'s side (`target_b`) skips the line-of-sight
/// test — the four party and chain-heal A modes, a cast-checked mode on an "anywhere" or
/// line-of-sight-ignoring spell, a map-wide radius, or a line-of-sight-ignoring spell.
/// upstream: classic/src/game/Spells/SpellMgr.h `IsIgnoreLosSpellEffect` (:1421-1437)
fn ignores_los_effect(spell: &spells::SpellTemplate, index: usize, target_b: bool) -> bool {
    /// `TARGET_ENUM_UNITS_PARTY_WITHIN_CASTER_RANGE`, `TARGET_UNIT_FRIEND_AND_PARTY`,
    /// `TARGET_UNIT_FRIEND_CHAIN_HEAL`, `TARGET_UNIT_RAID_AND_CLASS`.
    const EXEMPT_A_MODES: [u32; 4] = [20, 37, 45, 61];
    /// `SpellRadius.dbc` row 28, the 50,000-yard map-wide radius.
    const WHOLE_MAP_RADIUS_INDEX: u32 = 28;
    let mode_a = spell.implicit_target_a.get(index).copied().unwrap_or(0);
    if EXEMPT_A_MODES.contains(&mode_a) {
        return true;
    }
    let mode = if target_b {
        spell.implicit_target_b.get(index).copied().unwrap_or(0)
    } else {
        mode_a
    };
    if spells::is_check_cast_target(mode) {
        return super::select_attacking::is_ignore_los_spell_cast(spell);
    }
    spell.radius_index.get(index).copied() == Some(WHOLE_MAP_RADIUS_INDEX)
        || super::select_attacking::is_ignore_los_spell(spell)
}
