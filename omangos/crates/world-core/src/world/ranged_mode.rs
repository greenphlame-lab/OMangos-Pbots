//! The `UnitAI` caster ("ranged mode") layer: the per-creature main-spell / distance-spell sets and
//! the melee↔ranged stance machine they drive.
//!
//! A ranged-mode creature (`ACTION_T_SET_RANGED_MODE`, 686 creature entries in classic-db) holds at
//! its casting distance instead of closing to melee, drops INTO melee when its victim reaches it,
//! climbs back OUT once the victim strays, and — when it roots or stuns the victim with a spell
//! flagged `CAST_DISTANCE_YOURSELF` — runs a one-shot *distancing* leg away from the melee band.
//! The chase generator's `CHASE_MODE_DISTANCING` arm (`crate::motion::motion_master`) executes that
//! leg; this module owns the AI state that requests it and the stance it returns to.
//!
//! `m_attackDistance` — the chase offset the stance switches — is stored as
//! [`CombatState::hold_range`](super::melee_state::CombatState::hold_range) once the fight is on,
//! and on the caster state itself ([`RangedModeRegistry::attack_distance`]) before it, so a stance
//! set out of combat is still in force when the engage opens.
//! [`MapState::resolve_chase_input`](super::MapState::resolve_chase_input) turns it into the
//! relaunch band and the [`cut_path_at`] spec that stops the approach at casting range.
//!
//! The main-spell and distance-spell sets are seeded per life from two sources, in upstream's
//! order: the creature's spell list ([`spell_list_changed`], every `SPELL_LIST_FLAG_RANGED_ACTION`
//! row) and then its `creature_ai_scripts` cast flags ([`init_from_events`]). A native script's
//! constructor runs BEFORE both, so anything it adds to the main-spell set is wiped by the harvest
//! — which is what happens to Arugal's and Whitemane's, neither of whom has a spell list.
//!
//! upstream: classic/src/game/AI/BaseAI/UnitAI.{h,cpp} — the "Caster AI components" block
//! (`SetRangedMode`, `SetCurrentRangedMode`, `AddMainSpell`, `AddDistanceSpell`, `DistanceYourself`,
//! `DistancingStarted`/`DistancingEnded`, `OnSpellCooldownAdded`, `OnSpellInterrupt`,
//! `JustStoppedMovementOfTarget`, `IsMainSpellPrevented`, `IsEligibleForDistancing`,
//! `SpellListChanged`, and the ranged arm of `UnitAI::UpdateAI`) plus the `CAST_MAIN_SPELL` /
//! `CAST_DISTANCE_YOURSELF` harvest in classic/src/game/AI/EventAI/CreatureEventAI.cpp
//! `CreatureEventAI::InitAI`, and `ChaseMovementGenerator::CutPath` in
//! classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use foldhash::fast::RandomState;
use shared::ObjectGuid;
use tokio::time::Instant;

use super::combat_math::melee_reach_with_leeway;
use super::{Entity, MapState, MotionVec3, melee_reach_admits};
use crate::motion::motion_master::{ChaseGenerator, GeneratorKind, MotionMaster, PathCut};
use crate::{ai, auras, spells};
use wire::Vector3d;

/// `CAST_MAIN_SPELL` — the `ACTION_T_CAST` cast flag marking a creature's main attack spell.
/// upstream: classic/src/game/AI/BaseAI/UnitAI.h `CastFlags`.
const CAST_MAIN_SPELL: i32 = 0x100;
/// `CAST_DISTANCE_YOURSELF` — the `ACTION_T_CAST` cast flag marking a spell after whose landing
/// (root/stun) the caster backs out of melee. upstream: `CastFlags`.
const CAST_DISTANCE_YOURSELF: i32 = 0x400;
/// The flat yard pad added to the distancing destination. upstream: UnitAI.h `DISTANCING_CONSTANT`.
const DISTANCING_CONSTANT: f32 = 1.0;
/// The extra melee leeway the "climb back into ranged mode" test allows before it fires — upstream
/// passes it as `CanReachWithMeleeAttack`'s `flat_mod`. upstream: `UnitAI::UpdateAI`.
const RANGED_REENTRY_LEEWAY: f32 = 3.0;
/// The inert `TYPE_DISTANCER` re-arm window. upstream: `ResetTimer(GENERIC_ACTION_DISTANCE, 5000)`.
const DISTANCER_COOLDOWN: Duration = Duration::from_secs(5);

/// Which flavour of ranged behaviour a creature's `SetRangedMode` selected.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.h `RangeModeType`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum RangeModeType {
    /// `TYPE_NONE` — not a ranged-mode creature.
    #[default]
    None,
    /// `TYPE_FULL_CASTER` — never switches on proximity; it re-enters ranged mode whenever a main
    /// spell goes on cooldown (`OnSpellCooldownAdded`).
    FullCaster,
    /// `TYPE_PROXIMITY` — drops to melee when the victim reaches it, climbs back out when it strays.
    Proximity,
    /// `TYPE_NO_MELEE_MODE` — the melee arm is refused outright; it stays at range forever.
    NoMeleeMode,
    /// `TYPE_DISTANCER` — `TYPE_PROXIMITY` plus the (upstream-inert) distancing re-arm timer.
    Distancer,
}

impl RangeModeType {
    /// The `creature_ai_scripts` `ACTION_T_SET_RANGED_MODE` param1 value, clamped to the known
    /// vocabulary (`TYPE_MAX` and anything past it reads as `TYPE_NONE`, the way an out-of-range
    /// enum cast lands on no behavioural arm).
    #[must_use]
    pub fn from_param(value: i32) -> Self {
        match value {
            1 => Self::FullCaster,
            2 => Self::Proximity,
            3 => Self::NoMeleeMode,
            4 => Self::Distancer,
            _ => Self::None,
        }
    }
}

/// One creature's caster-AI state.
///
/// upstream: the `UnitAI` "Caster AI components" members (`m_rangedMode`, `m_rangedModeSetting`,
/// `m_chaseDistance`, `m_currentRangedMode`, `m_mainSpells`, `m_distanceSpells`, `m_mainSpellId`,
/// `m_mainSpellCost`, `m_mainSpellMinRange`, `m_mainAttackMask`, `m_distancingCooldown`).
#[derive(Debug, Default)]
pub(crate) struct RangedModeState {
    /// `m_rangedMode` — ranged behaviour has been switched on at all.
    ranged_mode: bool,
    /// `m_rangedModeSetting`.
    setting: RangeModeType,
    /// `m_chaseDistance` — the offset the chase holds at while in ranged mode.
    chase_distance: f32,
    /// `m_currentRangedMode` — the live stance (`true` ranged, `false` melee).
    current_ranged_mode: bool,
    /// `m_mainSpells` — every spell an `ACTION_T_CAST` flagged `CAST_MAIN_SPELL`.
    main_spells: HashSet<u32>,
    /// `m_distanceSpells` — every spell an `ACTION_T_CAST` flagged `CAST_DISTANCE_YOURSELF`.
    distance_spells: HashSet<u32>,
    /// `m_mainSpellId` — the FIRST main spell added; `0` when there is none. The cached
    /// cost/min-range/school below all belong to it.
    main_spell_id: u32,
    /// `m_mainSpellCost` — the main spell's power cost, cached at add time.
    main_spell_cost: u32,
    /// `m_mainSpellMinRange` — the main spell's minimum range, cached at add time.
    main_spell_min_range: f32,
    /// `m_distancingCooldown` as an expiry instant. Faithfully ported and faithfully INERT: the
    /// only reader upstream is the arm that sets it, so it gates nothing but its own re-arming.
    distancing_cooldown_until: Option<Instant>,
    /// A distancing leg is in flight — the port's `CHASE_MODE_DISTANCING` mirror of the
    /// `SetCombatScriptStatus(true)` `DistancingStarted` raises.
    distancing: bool,
    /// `m_attackDistance` as a script set it directly, outside the ranged-mode machine — a caster
    /// that simply chases at a fixed offset (Princess Moira's `m_attackDistance = 25.0f`). Read
    /// only while ranged mode is off; ranged mode owns the offset while it is on.
    fixed_attack_distance: f32,
}

impl RangedModeState {
    /// Whether `spell_id` is one of this creature's main spells. upstream: the
    /// `m_mainSpells.find(...) != end()` tests.
    fn is_main_spell(&self, spell_id: u32) -> bool {
        self.main_spells.contains(&spell_id)
    }
}

/// A map's per-creature caster-AI state. A creature has an entry only once something gave it a main
/// spell, a distance spell, or a ranged mode.
#[derive(Default)]
pub(crate) struct RangedModeRegistry {
    units: HashMap<ObjectGuid, RangedModeState, RandomState>,
}

impl RangedModeRegistry {
    /// `guid`'s caster state, if it has any.
    fn get(&self, guid: ObjectGuid) -> Option<&RangedModeState> {
        self.units.get(&guid)
    }

    /// `guid`'s caster state, created empty if absent.
    fn entry(&mut self, guid: ObjectGuid) -> &mut RangedModeState {
        self.units.entry(guid).or_default()
    }

    /// Whether `guid` is running a distancing leg right now — the port's `GetCombatScriptStatus`
    /// discriminator for the one combat-script the creature raises against ITSELF, which must not
    /// freeze the very chase generator that is executing it.
    pub(crate) fn is_distancing(&self, guid: ObjectGuid) -> bool {
        self.get(guid).is_some_and(|s| s.distancing)
    }

    /// Whether `guid` attacks at range right now. upstream: `UnitAI::IsRangedUnit`
    /// (`return m_currentRangedMode`).
    pub(crate) fn is_ranged_unit(&self, guid: ObjectGuid) -> bool {
        self.get(guid).is_some_and(|s| s.current_ranged_mode)
    }

    /// Drops every caster-AI trace of `guid` (despawn / respawn re-init).
    pub(crate) fn forget(&mut self, guid: ObjectGuid) {
        self.units.remove(&guid);
    }

    /// The chase offset `guid`'s stance asks for right now, `0.0` when it holds none.
    ///
    /// `m_attackDistance` lives on the AI upstream, so a stance set OUT of combat (a script ctor,
    /// `guardAI::JustRespawned`) is still in force when the fight opens. This port keeps the live
    /// offset on the combat state, which does not exist yet at that point — so the engage seeds it
    /// from here rather than starting every fight at melee. upstream: `UnitAI::m_attackDistance`
    /// outliving `Unit::Attack`.
    pub(crate) fn attack_distance(&self, guid: ObjectGuid) -> f32 {
        self.get(guid).map_or(0.0, |state| {
            if !state.ranged_mode {
                state.fixed_attack_distance
            } else if state.current_ranged_mode {
                state.chase_distance
            } else {
                0.0
            }
        })
    }
}

/// The `(main, distance)` spell ids an entry's `creature_ai_scripts` rows mark with
/// `CAST_MAIN_SPELL` / `CAST_DISTANCE_YOURSELF` on an `ACTION_T_CAST`, in row-then-slot order (the
/// order decides which main spell becomes `m_mainSpellId`).
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::CreatureEventAI`'s
/// `processMap` lambda (`AddMainSpell` / `AddDistanceSpell`).
fn flagged_cast_spells(events: &[ai::AiEvent]) -> (Vec<u32>, Vec<u32>) {
    let mut main = Vec::new();
    let mut distance = Vec::new();
    for event in events {
        for action in &event.actions {
            if action.kind != ai::action::CAST {
                continue;
            }
            let spell = action.params[0].unsigned_abs();
            let flags = action.params[2];
            if flags & CAST_MAIN_SPELL != 0 {
                main.push(spell);
            }
            if flags & CAST_DISTANCE_YOURSELF != 0 {
                distance.push(spell);
            }
        }
    }
    (main, distance)
}

/// Seeds `creature`'s caster state from its `creature_ai_scripts` rows: every `CAST_MAIN_SPELL` /
/// `CAST_DISTANCE_YOURSELF` cast action becomes a main / distance spell. Additive — it never
/// clears, because upstream reaches it (`InitAI`) *after* [`spell_list_changed`] has already put
/// the spell list's ranged actions in the same set.
///
/// upstream: `CreatureEventAI::InitAI` (the action scan), reached from
/// `CreatureEventAI::JustRespawned`.
pub(crate) fn init_from_events(world: &mut MapState, creature: ObjectGuid, events: &[ai::AiEvent]) {
    let (main, distance) = flagged_cast_spells(events);
    if main.is_empty() && distance.is_empty() {
        return;
    }
    for spell_id in main {
        add_main_spell(world, creature, spell_id);
    }
    let state = world.sim.ranged.entry(creature);
    for spell_id in distance {
        state.distance_spells.insert(spell_id);
    }
}

/// The spell ids a creature spell list marks `SPELL_LIST_FLAG_RANGED_ACTION`, in position order —
/// the "previously known as main ranged spell in EAI" set.
///
/// upstream: the `SpellListChanged` loop over `spells.Spells`. The list's `Disabled` flag (its
/// compatibility switch for a cleared `SetSpellList(0)`) is expressed here as `None`/absent list at
/// the call site, since this port stores the active list as an id that is simply zero when cleared.
fn spell_list_main_spells(list: &crate::spell_list::SpellList) -> Vec<u32> {
    let mut spells: Vec<&crate::spell_list::SpellListSpell> = list.spells.iter().collect();
    // `std::map<uint32 /*position*/, …>` — upstream iterates in position order, and the FIRST
    // ranged action is the one whose cost/min-range `AddMainSpell` caches.
    spells.sort_by_key(|spell| spell.position);
    spells
        .into_iter()
        .filter(|spell| spell.flags & crate::spell_list::flags::RANGED_ACTION != 0)
        .map(|spell| spell.spell_id)
        .collect()
}

/// The ranged actions a `guardAI` derives its casting distance from: the same rows
/// [`spell_list_main_spells`] harvests, but gated on the list actually having a
/// `ChanceRangedAttack` — upstream wraps the whole scan in `if (spellList.ChanceRangedAttack)`.
/// (`ObjectMgr` rejects a `RANGED_ACTION` row on a zero-chance list at load, so the gate only ever
/// fires on data that would not roll the action anyway.)
///
/// upstream: `guardAI::JustRespawned`.
pub(crate) fn ranged_actions_when_chanced(list: &crate::spell_list::SpellList) -> Vec<u32> {
    if list.ranged_chance == 0 {
        return Vec::new();
    }
    spell_list_main_spells(list)
}

/// The creature's active spell list changed (initial AI init, or a phased boss swapping lists):
/// the main-spell set and its cached first-spell cost/min-range are rebuilt from the list's
/// `RANGED_ACTION` rows. The distance-spell set and the live ranged stance are deliberately NOT
/// touched — upstream clears only the six main-spell members.
///
/// upstream: `UnitAI::SpellListChanged`, called from `Creature::AIM_Initialize` (before
/// `JustRespawned`) and from `Creature::SetSpellList`.
pub(crate) fn spell_list_changed(
    world: &mut MapState,
    creature: ObjectGuid,
    list: Option<&crate::spell_list::SpellList>,
) {
    let main = list.map(spell_list_main_spells).unwrap_or_default();
    // A creature with neither caster state nor a ranged action has nothing to clear and nothing to
    // add; leaving it absent keeps the registry to the creatures that actually have caster AI.
    if main.is_empty() && world.sim.ranged.get(creature).is_none() {
        return;
    }
    {
        let state = world.sim.ranged.entry(creature);
        state.main_spells.clear();
        state.main_spell_id = 0;
        state.main_spell_cost = 0;
        state.main_spell_min_range = 0.0;
    }
    for spell_id in main {
        add_main_spell(world, creature, spell_id);
    }
}

/// A creature's caster-AI spell sets are seeded for a fresh life: the spell list's ranged actions
/// first, then the `creature_ai_scripts` cast flags on top — in that order, so the FIRST main spell
/// (the one whose cost and minimum range are cached) is the spell list's, exactly as upstream's
/// `SpellListChanged`-then-`JustRespawned` ordering decides.
///
/// The previous life's whole state is dropped by the caller BEFORE it runs the script's
/// constructor, because a stance the constructor sets must survive this seeding — upstream's
/// `SpellListChanged` clears the six main-spell members and nothing else.
///
/// upstream: `Creature::AIM_Initialize` — `m_ai->SpellListChanged()` then `m_ai->JustRespawned()`
/// (→ `CreatureEventAI::InitAI`).
pub(crate) fn init_caster_ai(
    world: &mut MapState,
    creature: ObjectGuid,
    list: Option<&crate::spell_list::SpellList>,
    events: &[ai::AiEvent],
) {
    spell_list_changed(world, creature, list);
    init_from_events(world, creature, events);
}

/// Records `spell_id` as a main spell, caching the first one's cost and minimum range.
///
/// upstream: `UnitAI::AddMainSpell` — the cache is filled only `if (!m_mainSpellId)`, so a creature
/// with several main spells measures mana and range against the FIRST one. `m_mainAttackMask` (the
/// third cached field) is deliberately NOT carried: its only consumer is
/// `HostileRefManager::HandleSuppressed`'s `IsImmuneToDamage(source->GetMainAttackSchoolMask())`
/// arm, and this port's threat suppression keys on the *holder*'s immunities rather than the
/// source's attack school, so there is nothing here for the mask to feed.
pub(crate) fn add_main_spell(world: &mut MapState, creature: ObjectGuid, spell_id: u32) {
    let first = world
        .sim
        .ranged
        .get(creature)
        .is_none_or(|s| s.main_spell_id == 0);
    let cached = first.then(|| {
        let spell = world.sim.spell_store.get(spell_id);
        let cost = spell.map_or(0, |spell| main_spell_cost(world, creature, spell));
        let min_range = spell.map_or(0.0, |spell| {
            world.sim.dbc.spell_range_min(spell.range_index)
        });
        (cost, min_range)
    });
    let state = world.sim.ranged.entry(creature);
    if let Some((cost, min_range)) = cached {
        state.main_spell_id = spell_id;
        state.main_spell_cost = cost;
        state.main_spell_min_range = min_range;
    }
    state.main_spells.insert(spell_id);
}

/// A creature's power cost for `spell`: the flat `manaCost` plus the `ManaCostPercentage` share of
/// its create-mana pool. A creature carries none of the player-side cost auras or spell mods, so
/// those terms of `CalculatePowerCost` are structurally absent here.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CalculatePowerCost` (the `POWER_MANA`
/// `GetCreateMana()` arm).
fn main_spell_cost(world: &MapState, creature: ObjectGuid, spell: &spells::SpellTemplate) -> u32 {
    let base = match world.sim.map.get(creature) {
        Some(Entity::Creature(entity)) => entity.max_mana,
        _ => 0,
    };
    spell
        .mana_cost
        .saturating_add(spell.mana_cost_percent.saturating_mul(base) / 100)
}

/// Switches ranged behaviour on/off for `creature` at `distance` yards with flavour `kind`.
///
/// upstream: `UnitAI::SetRangedMode` — a no-op when the on/off state is unchanged; out of combat it
/// only primes the stance (`m_currentRangedMode = true`, `m_attackDistance = m_chaseDistance`),
/// in combat it runs the full stance switch.
pub(crate) fn set_ranged_mode(
    world: &mut MapState,
    creature: ObjectGuid,
    on: bool,
    distance: f32,
    kind: RangeModeType,
    now: Instant,
) {
    {
        let state = world.sim.ranged.entry(creature);
        // upstream: `if (m_rangedMode == state) return;`
        if state.ranged_mode == on {
            return;
        }
        state.ranged_mode = on;
        state.chase_distance = distance;
        state.setting = kind;
    }
    // `m_unit->IsInCombat()`: the port's in-combat creature is one holding a melee/attack state.
    if world.sim.melee.state.contains_key(&creature) {
        set_current_ranged_mode(world, creature, on, now);
    } else {
        world.sim.ranged.entry(creature).current_ranged_mode = true;
        set_attack_distance(world, creature, distance);
    }
}

/// Sets `creature`'s chase offset directly — the yards its combat chase holds from its victim —
/// with no ranged-mode stance machine behind it. In combat the chase picks the new offset up at
/// once; out of combat it is carried into the next engage.
///
/// upstream: a script's `m_attackDistance = …` (or `SetMoveChaseParams`), read by `MoveChase(victim,
/// m_attackDistance, …)` when the AI starts its attack movement.
pub(crate) fn set_fixed_attack_distance(
    world: &mut MapState,
    creature: ObjectGuid,
    distance: f32,
    now: Instant,
) {
    let ranged = {
        let state = world.sim.ranged.entry(creature);
        state.fixed_attack_distance = distance;
        state.ranged_mode
    };
    if ranged {
        return;
    }
    set_attack_distance(world, creature, distance);
    do_start_movement(world, creature, now);
}

/// Writes `m_attackDistance` — the chase offset — for `creature`. Zero clears the hold entirely
/// (a melee chase to contact). upstream: the `m_attackDistance` assignments in
/// `SetCurrentRangedMode`, read by `MoveChase(victim, m_attackDistance, …)`'s `i_offset`.
fn set_attack_distance(world: &mut MapState, creature: ObjectGuid, distance: f32) {
    if let Some(state) = world.sim.melee.state.get_mut(&creature) {
        state.hold_range = (distance > 0.0).then_some(distance);
    }
}

/// Flips the live stance. Ranged mode restores the chase offset; melee mode drops it (and starts the
/// auto-swing). `TYPE_NO_MELEE_MODE` refuses the melee arm outright.
///
/// upstream: `UnitAI::SetCurrentRangedMode`. `SetIgnoreRangedTargets` has no port analogue —
/// `m_ignoreRangedTargets` only feeds `SelectHostileTarget`'s root-time victim filter, which this
/// port does not model; nothing else reads it.
pub(crate) fn set_current_ranged_mode(
    world: &mut MapState,
    creature: ObjectGuid,
    on: bool,
    now: Instant,
) {
    let distance = {
        let state = world.sim.ranged.entry(creature);
        if !on && state.setting == RangeModeType::NoMeleeMode {
            return;
        }
        state.current_ranged_mode = on;
        if on { state.chase_distance } else { 0.0 }
    };
    set_attack_distance(world, creature, distance);
    do_start_movement(world, creature, now);
}

/// Re-issues the combat chase at the current offset — the port's `DoStartMovement`. The chase
/// generator is pushed if the creature has none (a stance set before the fight pushed one); an
/// existing one keeps its recheck cadence, so the new offset lands on its next poll, which is the
/// same 250 ms beat upstream's re-`MoveChase` resolves on. A rooted or no-combat-movement creature
/// gets the chase too — the generator holds it — and only a unit that cannot react (stunned,
/// confused, fleeing) issues none.
///
/// upstream: `UnitAI::DoStartMovement` → `HandleMovementOnAttackStart` (`!UNIT_STAT_CAN_NOT_REACT`,
/// then `MoveChase` unless PROPELLED, e12c8be61) →
/// `MoveChase(victim, m_attackDistance, m_attackAngle, m_moveFurther, …)`.
fn do_start_movement(world: &mut MapState, creature: ObjectGuid, now: Instant) {
    let Some(victim) = world.sim.melee.state.get(&creature).map(|s| s.target) else {
        return;
    };
    if !world.is_ai_melee(creature) || world.sim.aura.crowd_controlled(creature) {
        return;
    }
    if world
        .sim
        .motion_state
        .masters
        .get(&creature)
        .is_some_and(|mm| mm.top_kind() == GeneratorKind::Chase)
    {
        if let Some(master) = world.sim.motion_state.masters.get_mut(&creature) {
            master.retarget_chase(victim);
        }
    } else {
        world.sync_and_halt_mover(creature, now);
        world
            .sim
            .motion_state
            .masters
            .entry(creature)
            .or_insert_with(|| MotionMaster::new(now))
            .push(Box::new(ChaseGenerator::new(victim)));
    }
}

/// Whether `creature` can afford to break off and re-cast — the mana gate on distancing.
///
/// upstream: `UnitAI::IsEligibleForDistancing` (`GetPowerType() != POWER_MANA` → always eligible,
/// else `m_mainSpellInfo && m_mainSpellCost * 2 < GetPower(POWER_MANA)`).
fn is_eligible_for_distancing(world: &MapState, creature: ObjectGuid) -> bool {
    /// `POWER_MANA`. upstream: classic/src/game/Globals/SharedDefines.h `Powers`.
    const POWER_MANA: u8 = 0;
    let Some(Entity::Creature(entity)) = world.sim.map.get(creature) else {
        return false;
    };
    if entity.power_type != POWER_MANA {
        return true;
    }
    world.sim.ranged.get(creature).is_some_and(|state| {
        state.main_spell_id != 0 && state.main_spell_cost.saturating_mul(2) < entity.mana
    })
}

/// Whether the creature's main spell cannot be cast right now (on cooldown, silenced, or pacified).
///
/// A creature with NO main spell reads as *not* prevented: nothing is being held back. Upstream has
/// no defined answer there — `IsMainSpellPrevented(m_mainSpellInfo)` dereferences a null
/// `SpellEntry`, and 13 classic-db entries reach it (a `TYPE_PROXIMITY`/`TYPE_DISTANCER` ranged
/// mode, no `CAST_MAIN_SPELL` row, and a rage/energy `unitclass` that short-circuits
/// `IsEligibleForDistancing` to `true`).
///
/// upstream: `UnitAI::IsMainSpellPrevented`.
fn is_main_spell_prevented(world: &MapState, creature: ObjectGuid, now: Instant) -> bool {
    world
        .sim
        .ranged
        .get(creature)
        .map(|state| state.main_spell_id)
        .filter(|&id| id != 0)
        .is_some_and(|spell_id| spell_prevented(world, creature, spell_id, now))
}

/// Whether `creature` can currently reach `victim` with a melee swing, with `flat_mod` extra yards
/// of slack. upstream: `Unit::CanReachWithMeleeAttack(victim, flat_mod)`.
pub(crate) fn can_reach_with_melee_attack(
    world: &MapState,
    creature: ObjectGuid,
    victim: ObjectGuid,
    flat_mod: f32,
) -> bool {
    let (Some(from), Some(to)) = (
        world.sim.map.get(creature).map(Entity::position),
        world.sim.map.get(victim).map(Entity::position),
    ) else {
        return false;
    };
    let reach = melee_reach_with_leeway(
        world.combined_melee_reach(creature, victim),
        world.unit_moving_not_walking(creature),
        world.unit_moving_not_walking(victim),
    ) + flat_mod;
    melee_reach_admits(&from, &to, reach, world.player_controlled(creature))
}

/// Runs one distancing leg: a spline to `DISTANCING_CONSTANT + max(reach * 1.5, reach + minRange)`
/// yards out along the victim→owner bearing. Refused when the victim is already out of melee reach
/// or the creature cannot afford the break.
///
/// upstream: `UnitAI::DistanceYourself` → `MotionMaster::DistanceYourself(distance)` →
/// `ChaseMovementGenerator::DistanceYourself`.
pub(crate) fn distance_yourself(world: &mut MapState, creature: ObjectGuid) {
    let Some(victim) = world.sim.melee.state.get(&creature).map(|s| s.target) else {
        return;
    };
    // `!victim->CanReachWithMeleeAttack(m_unit)` — measured from the VICTIM, as upstream does.
    if !can_reach_with_melee_attack(world, victim, creature, 0.0) {
        return;
    }
    if !is_eligible_for_distancing(world, creature) {
        return;
    }
    let combat_reach = world.combined_melee_reach(creature, victim);
    let min_range = world
        .sim
        .ranged
        .get(creature)
        .map_or(0.0, |state| state.main_spell_min_range);
    let distance = distancing_distance(combat_reach, min_range);
    let (Some(from), Some(at)) = (
        world.sim.map.get(creature).map(Entity::position),
        world.sim.map.get(victim).map(Entity::position),
    ) else {
        return;
    };
    // `i_target->GetNearPoint(&owner, x, y, z, owner.GetObjectBoundingRadius(), distance,
    // i_target->GetAngle(&owner))` — the victim is the anchor, the creature the searcher, and the
    // angle is the victim→owner bearing.
    let angle = (from.y - at.y).atan2(from.x - at.x);
    let radius = world.sim.unit_bounding_radius(creature);
    let (x, y, z) = world.near_point(victim, Some(creature), radius, distance, angle, &at);
    let dispatched = world
        .sim
        .motion_state
        .masters
        .get_mut(&creature)
        .is_some_and(|master| master.distance_yourself(MotionVec3::new(x, y, z)));
    if dispatched {
        distancing_started(world, creature);
    }
}

/// How far out of the victim's melee band a distancing leg runs: one flat yard plus whichever is
/// further — one and a half combined combat reaches, or one reach plus the main spell's minimum
/// range (so the creature lands somewhere it can actually cast from).
///
/// upstream: `UnitAI::DistanceYourself` — `DISTANCING_CONSTANT + std::max(combatReach * 1.5f,
/// combatReach + m_mainSpellMinRange)`.
fn distancing_distance(combat_reach: f32, main_spell_min_range: f32) -> f32 {
    DISTANCING_CONSTANT + (combat_reach * 1.5).max(combat_reach + main_spell_min_range)
}

/// The chase generator committed a distancing leg. upstream: `UnitAI::DistancingStarted`
/// (`SetCombatScriptStatus(true)`).
fn distancing_started(world: &mut MapState, creature: ObjectGuid) {
    world.sim.ranged.entry(creature).distancing = true;
    world.sim.combat_ai.set_scripted(creature, true);
}

/// The distancing leg finished (arrival, a movement failure, or the chase generator being popped).
///
/// upstream: `UnitAI::DistancingEnded` — clears the combat-script status and, unless the creature is
/// already back at range, re-enters ranged mode.
pub(crate) fn distancing_ended(world: &mut MapState, creature: ObjectGuid, now: Instant) {
    if !world.sim.ranged.is_distancing(creature) {
        return;
    }
    world.sim.ranged.entry(creature).distancing = false;
    world.sim.combat_ai.set_scripted(creature, false);
    if !world.sim.ranged.is_ranged_unit(creature) {
        set_current_ranged_mode(world, creature, true, now);
    }
}

/// A `TYPE_FULL_CASTER`'s main spell just went on cooldown → it returns to range.
///
/// upstream: `UnitAI::OnSpellCooldownAdded`.
pub(crate) fn on_spell_cooldown_added(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    now: Instant,
) {
    let full_caster = world.sim.ranged.get(caster).is_some_and(|state| {
        state.setting == RangeModeType::FullCaster && state.is_main_spell(spell_id)
    });
    if full_caster {
        set_current_ranged_mode(world, caster, true, now);
    }
}

/// A main spell was interrupted → the creature drops into melee, unless another main spell is still
/// castable (a multi-main-spell creature only melees once every one of them is unavailable) or the
/// interrupt did not actually leave the spell prevented.
///
/// upstream: `UnitAI::OnSpellInterrupt`.
pub(crate) fn on_spell_interrupt(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    now: Instant,
) {
    let Some(state) = world.sim.ranged.get(caster) else {
        return;
    };
    if !state.is_main_spell(spell_id)
        || !state.ranged_mode
        || state.setting == RangeModeType::NoMeleeMode
    {
        return;
    }
    let others: Vec<u32> = state
        .main_spells
        .iter()
        .copied()
        .filter(|&id| id != spell_id)
        .collect();
    if !spell_prevented(world, caster, spell_id, now) {
        return;
    }
    // "infrequently mobs have multiple main spells and only go into melee on interrupt when all are
    // on cooldown" — any other main spell still available keeps the creature at range.
    if others
        .iter()
        .any(|&id| !spell_prevented(world, caster, id, now))
    {
        return;
    }
    set_current_ranged_mode(world, caster, false, now);
}

/// Whether `spell_id` cannot be cast right now: on cooldown (or school-locked), or its prevention
/// type is silenced/pacified on the caster. This is the body of `IsMainSpellPrevented`, taken by
/// spell id so the multi-main-spell scan can ask it about each candidate rather than only the
/// cached one.
///
/// upstream: `UnitAI::IsMainSpellPrevented`.
fn spell_prevented(world: &MapState, caster: ObjectGuid, spell_id: u32, now: Instant) -> bool {
    let Some(spell) = world.sim.spell_store.get(spell_id) else {
        return false;
    };
    if !world.spell_ready(caster, spell, None, now) {
        return true;
    }
    if spell.prevention_type == spells::SPELL_PREVENTION_TYPE_SILENCE
        && world.sim.aura.book.is_silenced(caster)
    {
        return true;
    }
    spell.prevention_type == spells::SPELL_PREVENTION_TYPE_PACIFY
        && world.sim.aura.book.is_pacified(caster)
}

/// A root or stun the creature itself landed on its current victim: if the spell carried
/// `CAST_DISTANCE_YOURSELF`, back out of melee.
///
/// upstream: `UnitAI::JustStoppedMovementOfTarget`, reached through `JustRootedTarget` /
/// `JustStunnedTarget` from `Aura::HandleAuraModRoot` / `HandleAuraModStun`.
pub(crate) fn just_stopped_movement_of_target(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    victim: ObjectGuid,
) {
    if world.sim.melee.state.get(&caster).map(|s| s.target) != Some(victim) {
        return;
    }
    if !world
        .sim
        .ranged
        .get(caster)
        .is_some_and(|state| state.distance_spells.contains(&spell_id))
    {
        return;
    }
    distance_yourself(world, caster);
}

/// The ranged arm of the creature AI beat: distance, drop to melee, or climb back to range.
///
/// upstream: `UnitAI::UpdateAI`'s `if (m_rangedMode && victim && CanExecuteCombatAction())` block.
/// The trailing "casters only display melee animation when in ranged mode when someone is actually
/// close enough" arm is structurally absent: this port has no separate melee-attacking unit state to
/// start/stop — [`MapState::try_melee_swing`](super::MapState::try_melee_swing) re-tests
/// `CanReachWithMeleeAttack` on every swing, which is exactly what that arm keeps in sync.
pub(crate) fn update_ranged_mode(world: &mut MapState, creature: ObjectGuid, now: Instant) {
    let Some(state) = world.sim.ranged.get(creature) else {
        return;
    };
    let (ranged_mode, setting, current) =
        (state.ranged_mode, state.setting, state.current_ranged_mode);
    if !ranged_mode {
        return;
    }
    // `CanExecuteCombatAction()` — the two arms this port can express: no combat script running
    // and no non-melee cast in progress. Its other two terms (`CanReactInCombat`, and the
    // `UNIT_STAT_PROPELLED | UNIT_STAT_RETREATING` states) have no port analogue.
    if world.sim.combat_ai.is_scripted(creature) || world.sim.cast.pending.contains_key(&creature) {
        return;
    }
    let Some(victim) = world.sim.melee.state.get(&creature).map(|s| s.target) else {
        return;
    };
    if !matches!(setting, RangeModeType::Proximity | RangeModeType::Distancer) {
        return;
    }
    let immobilized = world.sim.aura.book.has_kind(victim, auras::AURA_MOD_ROOT)
        || world.sim.aura.book.has_kind(victim, auras::AURA_MOD_STUN);
    if !current
        && immobilized
        && !world.sim.combat_ai.is_movement_disabled(creature)
        && is_eligible_for_distancing(world, creature)
        && !is_main_spell_prevented(world, creature, now)
    {
        distance_yourself(world, creature);
    } else if current && can_reach_with_melee_attack(world, creature, victim, 0.0) {
        set_current_ranged_mode(world, creature, false, now);
    } else if !current
        && !can_reach_with_melee_attack(world, creature, victim, RANGED_REENTRY_LEEWAY)
        && is_eligible_for_distancing(world, creature)
        && !is_main_spell_prevented(world, creature, now)
    {
        set_current_ranged_mode(world, creature, true, now);
    } else if setting == RangeModeType::Distancer
        && world
            .sim
            .ranged
            .get(creature)
            .and_then(|state| state.distancing_cooldown_until)
            .is_none_or(|until| now >= until)
    {
        // Faithfully ported and faithfully INERT: upstream arms `m_distancingCooldown` here and
        // clears it 5 s later from `GENERIC_ACTION_DISTANCE`, and the ONLY reader of the flag is
        // this very arm's own `!m_distancingCooldown` guard. Nothing else observes it.
        world.sim.ranged.entry(creature).distancing_cooldown_until = Some(now + DISTANCER_COOLDOWN);
    }
}

/// The `ChanceRangedAttack` a creature's spell-list turn is rolled against: the full configured
/// chance while it is in ranged mode, and 50 points less (floored at zero) while it is in melee.
///
/// upstream: `UnitAI::UpdateSpellLists` — `rangedActionRoll > (GetCurrentRangedMode() ?
/// spells.ChanceRangedAttack : std::max((int32(spells.ChanceRangedAttack) - 50), 0))`.
pub(crate) fn spell_list_ranged_gate(ranged_chance: u32, in_ranged_mode: bool) -> u32 {
    if in_ranged_mode {
        ranged_chance
    } else {
        ranged_chance.saturating_sub(50)
    }
}

/// Truncates `path` at the first node that is no further than `cut.dist` from `cut.at` AND has
/// line of sight to it, keeping that node as the new endpoint. Index 0 is the leg's start position
/// (upstream fills it from `init.Launch()`), so the scan starts at 1 and the result always keeps at
/// least two points. When NO node qualifies the path is left whole: a caster with nowhere in range
/// it can see from closes all the way to melee rather than parking out of sight — that fallback is
/// the behaviour, not an omission.
///
/// The sight test is anchored the port's usual two yards above each end, which is where this
/// codebase puts an eye in place of the C++ `GetCollisionHeight()`; `sees` is handed those two
/// eye-height points so the geometry source stays the caller's (the resident-tile
/// [`nav::LosView`] in the leg planner, a stub in tests).
///
/// upstream: `ChaseMovementGenerator::CutPath`.
pub(crate) fn cut_path_at(
    path: &mut Vec<Vector3d>,
    cut: PathCut,
    sees: impl Fn((f32, f32, f32), (f32, f32, f32)) -> bool,
) {
    /// The eye height every line-of-sight test in this port measures from. upstream:
    /// `WorldObject::GetCollisionHeight`.
    const EYE: f32 = 2.0;
    let dist_sq = cut.dist * cut.dist;
    let eye = (cut.at.x, cut.at.y, cut.at.z + EYE);
    for index in 1..path.len() {
        let Some(node) = path.get(index) else {
            continue;
        };
        // `GetDistance(..., DIST_CALC_NONE) > distSquared` — the 3D squared distance.
        let (dx, dy, dz) = (node.x - cut.at.x, node.y - cut.at.y, node.z - cut.at.z);
        if dz.mul_add(dz, dx.mul_add(dx, dy * dy)) > dist_sq {
            continue;
        }
        if !sees(eye, (node.x, node.y, node.z + EYE)) {
            continue;
        }
        // `return path.resize(++i)` — the qualifying node is KEPT as the last point.
        path.truncate(index + 1);
        return;
    }
}

/// The offset a creature's chase must hold this tick — `m_attackDistance`, `0` for a melee chase.
/// Kept here so the chase-geometry resolver reads the stance through one named accessor.
/// upstream: `ChaseMovementGenerator::i_offset`.
pub(crate) fn chase_offset(world: &MapState, creature: ObjectGuid) -> f32 {
    world
        .sim
        .melee
        .state
        .get(&creature)
        .and_then(|state| state.hold_range)
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::super::harness::TestMap;
    use super::*;
    use crate::entities::Position;

    fn cast(spell: u32, flags: i32) -> ai::AiAction {
        ai::AiAction {
            kind: ai::action::CAST,
            params: [i32::try_from(spell).unwrap_or(0), 0, flags],
        }
    }

    fn event(actions: [ai::AiAction; 3]) -> ai::AiEvent {
        ai::AiEvent {
            event_type: ai::event::TIMER_IN_COMBAT,
            inverse_phase_mask: 0,
            chance: 100,
            flags: 0,
            params: [0; 6],
            actions,
        }
    }

    #[test]
    fn cast_flags_split_main_and_distance_spells_and_ignore_other_flags() {
        let none = ai::AiAction::default();
        let events = [
            event([cast(11, CAST_MAIN_SPELL), none, none]),
            // CAST_TRIGGERED (0x02) alone marks nothing; the same spell can be both.
            event([
                cast(22, 0x02),
                cast(33, CAST_MAIN_SPELL | CAST_DISTANCE_YOURSELF),
                none,
            ]),
            event([cast(44, CAST_DISTANCE_YOURSELF), none, none]),
        ];
        let (main, distance) = flagged_cast_spells(&events);
        assert_eq!(main, vec![11, 33], "only CAST_MAIN_SPELL rows, in order");
        assert_eq!(distance, vec![33, 44], "only CAST_DISTANCE_YOURSELF rows");
    }

    #[test]
    fn a_non_cast_action_carrying_the_bit_is_not_harvested() {
        let none = ai::AiAction::default();
        // ACTION_T_SET_RANGED_MODE param3 is unused, but 0x100 in it must never register a spell:
        // upstream only scans `action.type == ACTION_T_CAST`.
        let events = [event([
            ai::AiAction {
                kind: ai::action::SET_RANGED_MODE,
                params: [2, 35, CAST_MAIN_SPELL],
            },
            none,
            none,
        ])];
        let (main, distance) = flagged_cast_spells(&events);
        assert!(
            main.is_empty() && distance.is_empty(),
            "the flag scan is gated on ACTION_T_CAST"
        );
    }

    /// A creature whose power is rage: `IsEligibleForDistancing`'s `GetPowerType() != POWER_MANA`
    /// arm is always `true` for it, and with no main spell `IsMainSpellPrevented` is `false`, so the
    /// stance machine's mana/cooldown pre-conditions are out of the way and the *proximity* rule
    /// itself is what the assertions measure.
    fn rage_caster(fixture: &mut TestMap, x: f32) -> ObjectGuid {
        fixture.spawn_creature(|creature| {
            creature.entry = 4242;
            creature.power_type = 1;
            creature.position.x = x;
        })
    }

    fn place(fixture: &mut TestMap, who: ObjectGuid, x: f32) {
        let Some(mut at) = fixture.map().sim.map.get(who).map(Entity::position) else {
            panic!("the unit left the map");
        };
        at.x = x;
        fixture.map().sim.map.update_position(who, at);
    }

    fn hold(fixture: &mut TestMap, who: ObjectGuid) -> Option<f32> {
        fixture
            .map()
            .sim
            .melee
            .state
            .get(&who)
            .and_then(|state| state.hold_range)
    }

    #[tokio::test]
    async fn a_proximity_caster_drops_to_melee_on_contact_and_climbs_back_out_when_the_victim_strays()
     {
        let mut fixture = TestMap::new();
        let caster = rage_caster(&mut fixture, 0.0);
        let victim = fixture.spawn_player(|player| player.position.x = 0.0);
        let now = tokio::time::Instant::now();
        fixture.map().begin_attack(caster, victim, now);

        // `ACTION_T_SET_RANGED_MODE 2 35` while already in combat runs the full stance switch, so
        // the chase offset (`m_attackDistance`) becomes the 35 yd casting distance.
        set_ranged_mode(
            fixture.map(),
            caster,
            true,
            35.0,
            RangeModeType::Proximity,
            now,
        );
        assert_eq!(hold(&mut fixture, caster), Some(35.0));

        // The victim is standing on top of it → `CanReachWithMeleeAttack` → drop to melee, which
        // clears the offset so the chase closes to contact.
        update_ranged_mode(fixture.map(), caster, now);
        assert_eq!(
            hold(&mut fixture, caster),
            None,
            "melee stance holds no chase offset"
        );

        // Still in reach (inside the 3 yd re-entry leeway): the stance must NOT flip back.
        place(&mut fixture, victim, 6.0);
        update_ranged_mode(fixture.map(), caster, now);
        assert_eq!(
            hold(&mut fixture, caster),
            None,
            "within reach + 3 yd of leeway it stays in melee"
        );

        // The victim ran off → back to the casting distance.
        place(&mut fixture, victim, 30.0);
        update_ranged_mode(fixture.map(), caster, now);
        assert_eq!(
            hold(&mut fixture, caster),
            Some(35.0),
            "out of the leeway it returns to ranged mode"
        );
    }

    #[tokio::test]
    async fn no_melee_mode_refuses_the_melee_arm_however_close_the_victim_gets() {
        let mut fixture = TestMap::new();
        let caster = rage_caster(&mut fixture, 0.0);
        let victim = fixture.spawn_player(|player| player.position.x = 0.0);
        let now = tokio::time::Instant::now();
        fixture.map().begin_attack(caster, victim, now);
        set_ranged_mode(
            fixture.map(),
            caster,
            true,
            35.0,
            RangeModeType::NoMeleeMode,
            now,
        );
        // TYPE_NO_MELEE_MODE is not one of the two settings the proximity block runs for, and
        // `SetCurrentRangedMode(false)` returns before writing anything even if it were.
        update_ranged_mode(fixture.map(), caster, now);
        set_current_ranged_mode(fixture.map(), caster, false, now);
        assert_eq!(
            hold(&mut fixture, caster),
            Some(35.0),
            "it never leaves its casting distance"
        );
    }

    #[tokio::test]
    async fn only_a_distance_flagged_spell_backs_the_caster_out_of_the_melee_band() {
        /// The spell whose `ACTION_T_CAST` carried `CAST_DISTANCE_YOURSELF`.
        const FROST_NOVA: u32 = 122;
        /// A second spell the same creature casts, carrying no cast flags.
        const FROSTBOLT: u32 = 116;
        let none = ai::AiAction::default();
        let events = [event([
            cast(FROST_NOVA, CAST_DISTANCE_YOURSELF),
            cast(FROSTBOLT, 0),
            none,
        ])];

        let mut fixture = TestMap::new();
        let caster = rage_caster(&mut fixture, 0.0);
        let victim = fixture.spawn_player(|player| player.position.x = 0.0);
        let now = tokio::time::Instant::now();
        init_from_events(fixture.map(), caster, &events);
        fixture.map().begin_attack(caster, victim, now);

        // The unflagged spell rooting the victim changes nothing.
        just_stopped_movement_of_target(fixture.map(), caster, FROSTBOLT, victim);
        assert!(
            !fixture.map().sim.ranged.is_distancing(caster),
            "an unflagged spell never distances"
        );

        // The flagged one dispatches a distancing leg and raises the combat-script suspension.
        just_stopped_movement_of_target(fixture.map(), caster, FROST_NOVA, victim);
        assert!(fixture.map().sim.ranged.is_distancing(caster));
        assert!(
            fixture.map().sim.combat_ai.is_scripted(caster),
            "DistancingStarted sets the combat-script status"
        );
        assert!(
            fixture
                .map()
                .sim
                .motion_state
                .masters
                .get(&caster)
                .is_some_and(MotionMaster::is_distancing),
            "the chase generator carries the leg"
        );

        // ...and that self-raised suspension must NOT freeze the chase generator running it, or the
        // creature would never actually move away.
        assert!(
            !fixture.map().chase_movement_suppressed(caster),
            "a creature's own distancing script does not suppress its chase"
        );

        // `DistancingEnded` clears the suspension and puts it back at range.
        set_ranged_mode(
            fixture.map(),
            caster,
            true,
            35.0,
            RangeModeType::Proximity,
            now,
        );
        set_current_ranged_mode(fixture.map(), caster, false, now);
        distancing_ended(fixture.map(), caster, now);
        assert!(!fixture.map().sim.ranged.is_distancing(caster));
        assert!(!fixture.map().sim.combat_ai.is_scripted(caster));
        assert_eq!(
            hold(&mut fixture, caster),
            Some(35.0),
            "it re-enters ranged mode on the way out"
        );
    }

    #[tokio::test]
    async fn the_offset_chase_keeps_the_melee_destination_and_asks_for_the_casting_cut() {
        let mut fixture = TestMap::new();
        let caster = rage_caster(&mut fixture, 0.0);
        let victim = fixture.spawn_player(|player| {
            player.position = Position {
                x: 40.0,
                ..player.position
            };
        });
        let now = tokio::time::Instant::now();
        fixture.map().begin_attack(caster, victim, now);

        // A melee chase (no offset) aims at the contact point, half a combined melee reach out,
        // and asks for no truncation.
        let melee = fixture
            .map()
            .resolve_chase_input(caster, victim)
            .expect("both units are on the map");
        let melee_stop = 40.0 - melee.contact.x;
        assert!(
            melee_stop < 4.0,
            "a melee chase runs all the way in (stops {melee_stop} short)"
        );
        assert_eq!(melee.cut, None, "a melee chase walks its whole route");

        set_ranged_mode(
            fixture.map(),
            caster,
            true,
            30.0,
            RangeModeType::Proximity,
            now,
        );
        let ranged = fixture
            .map()
            .resolve_chase_input(caster, victim)
            .expect("both units are on the map");
        // Upstream builds the SAME melee-bound path for a caster and cuts it, so the destination
        // must NOT shrink to the casting distance — the stop travels as the cut instead.
        assert!(
            (ranged.contact.x - melee.contact.x).abs() < 1e-3,
            "an offset chase still aims at the melee contact point"
        );
        let cut = ranged.cut.expect("an offset chase carries a cut");
        assert!(
            (cut.at.x - 40.0).abs() < 1e-3,
            "the cut is anchored on the victim"
        );
        // `CutPath`'s stop distance: 0.875 * 30 + 0.5 * (1.5 + creature reach) from the victim,
        // i.e. just over 26 yd — the creature closes to casting range and stops.
        assert!(
            (26.0..29.0).contains(&cut.dist),
            "it stops at the casting distance, got {}",
            cut.dist
        );
        assert!(
            ranged.recheck_dist > melee.recheck_dist + 25.0,
            "and its relaunch band widens by the offset"
        );
    }

    #[tokio::test]
    async fn an_interrupted_main_spell_only_melees_once_every_main_spell_is_prevented() {
        const SHADOW_BOLT: u32 = 1106;
        const CURSE: u32 = 1107;
        let template = |id: u32| {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell
        };
        let none = ai::AiAction::default();
        let events = [event([
            cast(SHADOW_BOLT, CAST_MAIN_SPELL),
            cast(CURSE, CAST_MAIN_SPELL),
            none,
        ])];

        let mut fixture = TestMap::new().with_spells([template(SHADOW_BOLT), template(CURSE)]);
        let caster = rage_caster(&mut fixture, 0.0);
        let victim = fixture.spawn_player(|player| player.position.x = 0.0);
        let now = tokio::time::Instant::now();
        init_from_events(fixture.map(), caster, &events);
        fixture.map().begin_attack(caster, victim, now);
        set_ranged_mode(
            fixture.map(),
            caster,
            true,
            35.0,
            RangeModeType::Proximity,
            now,
        );

        // Shadow Bolt is interrupted and now on cooldown, but Curse is still castable → upstream
        // explicitly keeps a multi-main-spell creature at range in that case.
        let until = now + Duration::from_secs(10);
        fixture
            .map()
            .sim
            .cooldown_state
            .spell
            .insert((caster, SHADOW_BOLT), until);
        on_spell_interrupt(fixture.map(), caster, SHADOW_BOLT, now);
        assert_eq!(
            hold(&mut fixture, caster),
            Some(35.0),
            "one main spell left off cooldown keeps it at range"
        );

        // With every main spell on cooldown it drops into melee.
        fixture
            .map()
            .sim
            .cooldown_state
            .spell
            .insert((caster, CURSE), until);
        on_spell_interrupt(fixture.map(), caster, SHADOW_BOLT, now);
        assert_eq!(
            hold(&mut fixture, caster),
            None,
            "all main spells prevented → melee"
        );

        // A FULL_CASTER returns to range the moment a main spell goes on cooldown — and only for a
        // MAIN spell.
        set_ranged_mode(fixture.map(), caster, false, 0.0, RangeModeType::None, now);
        set_ranged_mode(
            fixture.map(),
            caster,
            true,
            35.0,
            RangeModeType::FullCaster,
            now,
        );
        set_current_ranged_mode(fixture.map(), caster, false, now);
        on_spell_cooldown_added(fixture.map(), caster, 999, now);
        assert_eq!(
            hold(&mut fixture, caster),
            None,
            "an unrelated spell's cooldown changes nothing"
        );
        on_spell_cooldown_added(fixture.map(), caster, CURSE, now);
        assert_eq!(
            hold(&mut fixture, caster),
            Some(35.0),
            "a main spell's cooldown returns a full caster to range"
        );
    }

    #[test]
    fn the_distancing_distance_takes_the_further_of_the_reach_and_min_range_arms() {
        // Reach 5, no minimum range: 1.5 * 5 = 7.5 wins over 5 + 0, plus the flat constant.
        assert!((distancing_distance(5.0, 0.0) - 8.5).abs() < 1e-4);
        // A main spell with an 8 yd minimum range: 5 + 8 = 13 wins over 7.5.
        assert!((distancing_distance(5.0, 8.0) - 14.0).abs() < 1e-4);
        // Exactly at the crossover (minRange == reach/2) the two arms agree.
        assert!((distancing_distance(5.0, 2.5) - 8.5).abs() < 1e-4);
    }

    #[tokio::test]
    async fn the_first_main_spells_cost_is_what_gates_distancing() {
        /// The cheap main spell the creature can always afford to re-cast.
        const CHEAP: u32 = 5001;
        /// A second main spell whose cost alone would make it ineligible.
        const DEAR: u32 = 5002;
        let template = |id: u32, cost: u32| {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell.mana_cost = cost;
            spell
        };
        let events = [event([
            cast(CHEAP, CAST_MAIN_SPELL),
            cast(DEAR, CAST_MAIN_SPELL),
            cast(CHEAP, CAST_DISTANCE_YOURSELF),
        ])];

        let mut fixture = TestMap::new().with_spells([template(CHEAP, 10), template(DEAR, 200)]);
        // A MANA creature, so `IsEligibleForDistancing` takes its `m_mainSpellCost * 2 < mana` arm.
        let caster = fixture.spawn_creature(|creature| {
            creature.entry = 4243;
            creature.power_type = 0;
            creature.mana = 100;
            creature.max_mana = 100;
        });
        let victim = fixture.spawn_player(|player| player.position.x = 0.0);
        let now = tokio::time::Instant::now();
        init_from_events(fixture.map(), caster, &events);
        fixture.map().begin_attack(caster, victim, now);

        // `AddMainSpell` caches only the FIRST main spell, so the gate is 2 * 10 < 100 → eligible.
        // Cache the dearer one instead and it becomes 2 * 200 < 100 → the creature would refuse.
        assert!(is_eligible_for_distancing(fixture.map(), caster));
        just_stopped_movement_of_target(fixture.map(), caster, CHEAP, victim);
        assert!(
            fixture.map().sim.ranged.is_distancing(caster),
            "the cheap first main spell leaves it able to break off"
        );

        // Drain its mana below twice the cheap cost and the same trigger is refused.
        distancing_ended(fixture.map(), caster, now);
        if let Some(Entity::Creature(entity)) = fixture.map().sim.map.get_mut(caster) {
            entity.mana = 15;
        }
        assert!(!is_eligible_for_distancing(fixture.map(), caster));
        just_stopped_movement_of_target(fixture.map(), caster, CHEAP, victim);
        assert!(
            !fixture.map().sim.ranged.is_distancing(caster),
            "too little mana to re-cast → no distancing"
        );
    }

    #[test]
    fn the_spell_list_ranged_chance_is_halved_out_of_ranged_mode_and_never_wraps() {
        // In ranged mode the configured chance applies untouched.
        assert_eq!(spell_list_ranged_gate(70, true), 70);
        // In melee mode it drops by a flat 50 points...
        assert_eq!(spell_list_ranged_gate(70, false), 20);
        // ...and upstream's `std::max(chance - 50, 0)` floors it rather than wrapping the unsigned.
        assert_eq!(spell_list_ranged_gate(30, false), 0);
        assert_eq!(spell_list_ranged_gate(0, false), 0);
    }

    #[tokio::test]
    async fn the_live_stance_is_what_the_spell_list_ranged_roll_is_measured_against() {
        use crate::spell_list::{
            SpellList, SpellListSpell, SpellListTargeting, flags, hardcoded, targeting_type,
        };
        /// The list's single ranged action.
        const SHOOT: u32 = 5019;
        /// How many independent turns the melee arm is sampled over. Its gate is 50, so all 40
        /// passing has probability (51/101)^40 ~ 1e-12 - deterministic in practice.
        const TURNS: usize = 40;

        let list = SpellList {
            name: String::new(),
            support_chance: 0,
            ranged_chance: 100,
            spells: vec![SpellListSpell {
                position: 0,
                spell_id: SHOOT,
                flags: flags::RANGED_ACTION,
                combat_condition: -1,
                target: SpellListTargeting {
                    id: hardcoded::NONE,
                    kind: targeting_type::HARDCODED,
                    param1: 0,
                    param2: 0,
                    param3: 0,
                    unit_condition: -1,
                },
                script_id: 0,
                availability: 100,
                probability: 0,
                initial_min: 0,
                initial_max: 0,
                repeat_min: 0,
                repeat_max: 0,
                disabled_for_ai: false,
            }],
        };

        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = SHOOT;
        let mut fixture = TestMap::new().with_spells([spell]);
        let caster = rage_caster(&mut fixture, 0.0);
        let victim = fixture.spawn_player(|player| player.position.x = 0.0);
        let now = tokio::time::Instant::now();
        fixture.map().begin_attack(caster, victim, now);
        set_ranged_mode(
            fixture.map(),
            caster,
            true,
            35.0,
            RangeModeType::Proximity,
            now,
        );

        // The turn filter also consults the caster's live runner; the fixture list's initial
        // delays are all zero, so every position reads ready and the ranged roll is the only gate
        // left standing.
        let runner = crate::spell_list::SpellListRunner::new(1, &list, std::time::Instant::now());
        fixture.map().sim.spell_list_runners.insert(caster, runner);

        let turn = |fixture: &mut TestMap| {
            let (non_blocking, blocking) = fixture.map().collect_spell_list_turn(
                caster,
                &list,
                Some(victim),
                std::time::Instant::now(),
            );
            non_blocking.len() + blocking.len()
        };

        // In ranged mode the gate is the full 100 and the roll is drawn from 0..=100, so a
        // `ChanceRangedAttack` of 100 can never be rolled past: every turn offers the spell.
        for _ in 0..TURNS {
            assert_eq!(
                turn(&mut fixture),
                1,
                "a ranged stance rolls against the full chance"
            );
        }

        // Dropping into melee halves the gate to 50, so the same list starts losing turns.
        set_current_ranged_mode(fixture.map(), caster, false, now);
        let dropped = (0..TURNS).filter(|_| turn(&mut fixture) == 0).count();
        assert!(
            dropped > 0,
            "a melee stance rolls against ChanceRangedAttack - 50, so some turns drop the spell"
        );
    }

    /// A spell-list row carrying `flags`, at `position`, casting `spell_id`.
    fn list_row(position: u32, spell_id: u32, flags: u32) -> crate::spell_list::SpellListSpell {
        crate::spell_list::SpellListSpell {
            position,
            spell_id,
            flags,
            combat_condition: -1,
            target: crate::spell_list::SpellListTargeting {
                id: crate::spell_list::hardcoded::CURRENT,
                kind: crate::spell_list::targeting_type::HARDCODED,
                param1: 0,
                param2: 0,
                param3: 0,
                unit_condition: -1,
            },
            script_id: 0,
            availability: 100,
            probability: 0,
            initial_min: 0,
            initial_max: 0,
            repeat_min: 0,
            repeat_max: 0,
            disabled_for_ai: false,
        }
    }

    #[tokio::test]
    async fn the_spell_lists_ranged_actions_are_main_spells_and_the_events_add_to_them() {
        use crate::spell_list::{SpellList, flags};
        /// The list's ranged action — the FIRST one, so its cost is the cached one.
        const SHOOT: u32 = 5019;
        /// A second ranged action further down the list.
        const FIREBALL: u32 = 133;
        /// A support action on the same list: NOT a main spell.
        const RENEW: u32 = 139;
        /// A `CAST_MAIN_SPELL` the entry's `creature_ai_scripts` rows carry.
        const SHADOW_BOLT: u32 = 1106;
        let template = |id: u32, cost: u32| {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell.mana_cost = cost;
            spell
        };
        let list = SpellList {
            name: String::new(),
            support_chance: 50,
            ranged_chance: 75,
            spells: vec![
                // Deliberately out of position order: the harvest sorts, so FIREBALL (position 1)
                // is what upstream's `std::map` iteration reaches first.
                list_row(2, SHOOT, flags::RANGED_ACTION),
                list_row(0, RENEW, flags::SUPPORT_ACTION),
                list_row(1, FIREBALL, flags::RANGED_ACTION),
            ],
        };
        let none = ai::AiAction::default();
        let events = [event([cast(SHADOW_BOLT, CAST_MAIN_SPELL), none, none])];

        let mut fixture = TestMap::new().with_spells([
            template(SHOOT, 7),
            template(FIREBALL, 11),
            template(RENEW, 13),
            template(SHADOW_BOLT, 17),
        ]);
        let caster = rage_caster(&mut fixture, 0.0);
        init_caster_ai(fixture.map(), caster, Some(&list), &events);

        let state = fixture
            .map()
            .sim
            .ranged
            .get(caster)
            .expect("the harvest gave it caster state");
        assert!(
            state.is_main_spell(SHOOT),
            "a ranged action is a main spell"
        );
        assert!(state.is_main_spell(FIREBALL));
        assert!(
            !state.is_main_spell(RENEW),
            "a support action is not a main spell"
        );
        assert!(
            state.is_main_spell(SHADOW_BOLT),
            "the EventAI cast flags add on TOP of the list, they do not replace it"
        );
        // `SpellListChanged` runs before `CreatureEventAI::InitAI`, so the list's lowest-position
        // ranged action is the one `AddMainSpell` caches cost and minimum range for.
        assert_eq!(state.main_spell_id, FIREBALL);
        assert_eq!(state.main_spell_cost, 11);
    }

    #[tokio::test]
    async fn a_swapped_spell_list_replaces_the_main_spells_and_leaves_the_stance_alone() {
        use crate::spell_list::{SpellList, flags};
        const OLD_SHOT: u32 = 5019;
        const NEW_SHOT: u32 = 133;
        let template = |id: u32| {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell
        };
        let list = |spell_id: u32| SpellList {
            name: String::new(),
            support_chance: 0,
            ranged_chance: 75,
            spells: vec![list_row(0, spell_id, flags::RANGED_ACTION)],
        };

        let mut fixture = TestMap::new().with_spells([template(OLD_SHOT), template(NEW_SHOT)]);
        let caster = rage_caster(&mut fixture, 0.0);
        let victim = fixture.spawn_player(|player| player.position.x = 0.0);
        let now = tokio::time::Instant::now();
        init_caster_ai(fixture.map(), caster, Some(&list(OLD_SHOT)), &[]);
        fixture.map().begin_attack(caster, victim, now);
        set_ranged_mode(
            fixture.map(),
            caster,
            true,
            35.0,
            RangeModeType::Proximity,
            now,
        );

        spell_list_changed(fixture.map(), caster, Some(&list(NEW_SHOT)));
        let state = fixture.map().sim.ranged.get(caster).expect("caster state");
        assert!(
            !state.is_main_spell(OLD_SHOT),
            "the previous list's ranged action is gone"
        );
        assert!(state.is_main_spell(NEW_SHOT));
        assert_eq!(state.main_spell_id, NEW_SHOT, "the cache is re-seeded too");
        // `SpellListChanged` clears the six main-spell members and nothing else.
        assert_eq!(
            hold(&mut fixture, caster),
            Some(35.0),
            "a list swap never disturbs the ranged stance"
        );
    }

    #[tokio::test]
    async fn a_stance_set_out_of_combat_is_still_in_force_when_the_fight_opens() {
        let mut fixture = TestMap::new();
        let caster = rage_caster(&mut fixture, 0.0);
        let victim = fixture.spawn_player(|player| player.position.x = 0.0);
        let now = tokio::time::Instant::now();

        // A script constructor / `guardAI::JustRespawned` sets the stance with no fight in sight:
        // out of combat this only primes it (`m_currentRangedMode = true`, `m_attackDistance =
        // m_chaseDistance`), and there is no combat state yet to carry the offset.
        set_ranged_mode(
            fixture.map(),
            caster,
            true,
            35.0,
            RangeModeType::Proximity,
            now,
        );
        assert_eq!(hold(&mut fixture, caster), None, "nothing is fighting yet");

        // The engage must pick the primed offset up, or every such caster would open its fight
        // walking into melee. upstream: `m_attackDistance` lives on the AI, not on the fight.
        fixture.map().begin_attack(caster, victim, now);
        assert_eq!(
            hold(&mut fixture, caster),
            Some(35.0),
            "the engage carries the primed casting distance in"
        );
    }

    /// A native script standing in for `boss_arugalAI`/`boss_high_inquisitor_whitemaneAI` (whose
    /// constructors turn ranged mode on and register a main spell) plus `guardAI` (whose
    /// `JustRespawned` registers one). Each life's `just_respawned` registers a DIFFERENT spell, so
    /// a hook that fires when it should not is visible.
    #[derive(Default)]
    struct CtorCaster {
        lives: u32,
    }

    impl crate::scripts::CreatureScript for CtorCaster {
        fn on_ai_init(&mut self, ctx: &mut super::super::ScriptCtx<'_>) {
            ctx.set_ranged_mode(true, 50.0, RangeModeType::FullCaster);
            ctx.add_main_spell(CTOR_MAIN_SPELL);
        }

        fn just_respawned(&mut self, ctx: &mut super::super::ScriptCtx<'_>) {
            ctx.add_main_spell(RESPAWN_MAIN_SPELL + self.lives);
            self.lives += 1;
        }
    }

    /// The main spell [`CtorCaster`]'s constructor registers.
    const CTOR_MAIN_SPELL: u32 = 7588;
    /// The main spell [`CtorCaster`]'s first `just_respawned` registers; the second life's is one
    /// higher.
    const RESPAWN_MAIN_SPELL: u32 = 7800;

    #[tokio::test]
    async fn a_script_constructors_stance_survives_the_spell_list_harvest_but_its_main_spell_does_not()
     {
        /// The creature entry the stand-in script is bound to.
        const ENTRY: u32 = 4275;
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = CTOR_MAIN_SPELL;
        let mut fixture = TestMap::new().with_spells([spell]);
        let mut registry = crate::scripts::ScriptRegistry::default();
        registry.bind_entry(ENTRY, || Box::new(CtorCaster::default()));
        fixture.map().sim.script_services.registry = std::sync::Arc::new(registry);
        let caster = fixture.spawn_creature(|creature| {
            creature.entry = ENTRY;
            creature.power_type = 1;
        });

        // The whole AI-init sequence, in engine order: drop the old life, run the constructor,
        // then seed the caster sets from the (absent) spell list and the (absent) EventAI rows.
        fixture
            .map()
            .init_creature_ai(caster, ENTRY, tokio::time::Instant::now());

        let state = fixture
            .map()
            .sim
            .ranged
            .get(caster)
            .expect("the constructor gave it caster state");
        assert!(
            state.ranged_mode && state.current_ranged_mode,
            "`SpellListChanged` clears the main-spell members only — the stance stays"
        );
        assert!(
            (state.chase_distance - 50.0).abs() < 1e-4,
            "and so does the casting distance it was given"
        );
        assert!(
            !state.is_main_spell(CTOR_MAIN_SPELL),
            "the harvest runs AFTER the constructor and CLEARS the main-spell set, so a \
             constructor-registered main spell is wiped unless the spell list puts it back"
        );
        assert!(
            state.is_main_spell(RESPAWN_MAIN_SPELL),
            "`just_respawned` runs after the harvest, so what IT registers survives"
        );
        assert_eq!(
            state.main_spell_id, RESPAWN_MAIN_SPELL,
            "and with the constructor's gone it is the cached first main spell"
        );

        // A combat reset is not a fresh life: it runs `Reset` and NOT `JustRespawned`, so the
        // once-per-life registration must not happen again.
        fixture.map().ai_trigger(
            caster,
            ai::AiTrigger::Reset,
            None,
            tokio::time::Instant::now(),
        );
        assert!(
            !fixture
                .map()
                .sim
                .ranged
                .get(caster)
                .is_some_and(|state| state.is_main_spell(RESPAWN_MAIN_SPELL + 1)),
            "a combat reset must not re-run the respawn hook"
        );
    }

    #[test]
    fn a_guards_ranged_actions_are_read_in_position_order_and_only_off_a_chanced_list() {
        use crate::spell_list::{SpellList, flags};
        let list = |ranged_chance: u32| SpellList {
            name: String::new(),
            support_chance: 0,
            ranged_chance,
            spells: vec![
                list_row(2, 22, flags::RANGED_ACTION),
                list_row(0, 11, flags::SUPPORT_ACTION),
                list_row(1, 33, flags::RANGED_ACTION),
            ],
        };
        assert_eq!(
            ranged_actions_when_chanced(&list(75)),
            vec![33, 22],
            "ranged actions only, lowest position first"
        );
        // upstream wraps the whole scan in `if (spellList.ChanceRangedAttack)`.
        assert!(ranged_actions_when_chanced(&list(0)).is_empty());
    }

    /// `[here, …nodes]` as a leg's control path, at z = 0.
    fn path(xs: &[f32]) -> Vec<Vector3d> {
        xs.iter().map(|&x| Vector3d { x, y: 0.0, z: 0.0 }).collect()
    }

    #[test]
    fn the_cut_stops_the_approach_at_the_first_node_that_is_both_in_range_and_in_sight() {
        // The victim stands at x = 0; the caster walks in from x = 40 and holds 10 yd out.
        let cut = PathCut {
            at: MotionVec3::new(0.0, 0.0, 0.0),
            dist: 10.0,
        };

        // Everything visible: the first node inside 10 yd ends the path, and it is KEPT.
        let mut open = path(&[40.0, 30.0, 20.0, 8.0, 4.0, 0.5]);
        cut_path_at(&mut open, cut, |_, _| true);
        assert_eq!(
            open.last().map(|node| node.x),
            Some(8.0),
            "it stops on the first node within the casting distance"
        );

        // The node at 8 yd is behind cover: the approach continues to the next one it can cast
        // from rather than parking out of sight.
        let mut blocked = path(&[40.0, 30.0, 20.0, 8.0, 4.0, 0.5]);
        cut_path_at(&mut blocked, cut, |_, to| (to.0 - 8.0).abs() > 1e-3);
        assert_eq!(
            blocked.last().map(|node| node.x),
            Some(4.0),
            "an in-range node it cannot see is skipped"
        );

        // Nothing on the route is both in range and visible → the path is left WHOLE, so the
        // caster closes all the way to melee. That fallback is upstream's behaviour, not a gap.
        let mut hopeless = path(&[40.0, 30.0, 20.0, 8.0, 4.0, 0.5]);
        cut_path_at(&mut hopeless, cut, |_, _| false);
        assert_eq!(hopeless.len(), 6, "no viable node leaves the route intact");

        // Index 0 is the leg's start position, never a cut point: a caster already standing inside
        // its casting distance still keeps a two-point leg rather than an empty one.
        let mut standing = path(&[1.0, 2.0, 3.0]);
        cut_path_at(&mut standing, cut, |_, _| true);
        assert_eq!(
            standing.len(),
            2,
            "the scan starts at node 1, so a leg is never emptied"
        );
    }

    #[test]
    fn range_mode_type_maps_the_db_vocabulary_and_clamps_the_rest() {
        assert_eq!(RangeModeType::from_param(0), RangeModeType::None);
        assert_eq!(RangeModeType::from_param(1), RangeModeType::FullCaster);
        assert_eq!(RangeModeType::from_param(2), RangeModeType::Proximity);
        assert_eq!(RangeModeType::from_param(3), RangeModeType::NoMeleeMode);
        assert_eq!(RangeModeType::from_param(4), RangeModeType::Distancer);
        // TYPE_MAX and anything beyond it (or negative) is not a behavioural arm.
        assert_eq!(RangeModeType::from_param(5), RangeModeType::None);
        assert_eq!(RangeModeType::from_param(-1), RangeModeType::None);
    }
}
