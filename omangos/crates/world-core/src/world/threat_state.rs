//! Per-map threat state, extracted from [`MapState`](super::MapState).
//!
//! The combat threat machinery — the per-creature threat lists, the victim-side attacker set, the
//! Fade temporary-reduction ledger, and the suppressed-reference set — grouped into one owned
//! sub-struct. Pure data grouping; the threat math and combat handlers stay on `MapState`.
//! Byte-identical — the fields and their docs move verbatim. Field-grouping is layout-only, so the
//! per-tick threat/target-selection reads keep the same access cost (a local world-tick p50/p99
//! profiling checkpoint is owed on the combat core; it cannot run headless).

use std::collections::{HashMap, HashSet};

use shared::ObjectGuid;
use tokio::time::Instant;

use super::aura_state::AuraState;
use super::{MapState, helpful_threat_coefficient, horizontal_distance, to_f32_count, to_f32_mod};
use crate::auras;
use crate::entities::Entity;
use crate::spells;

/// A map's combat threat state.
#[derive(Default)]
pub(crate) struct ThreatState {
    /// Per-creature threat lists: who hurt them and how much. upstream: `ThreatManager`.
    pub(crate) table: HashMap<ObjectGuid, HashMap<ObjectGuid, f32>>,
    /// Victim-side attacker set: for each unit, the units currently attacking it and when they last
    /// did (melee engage or any connecting hit — `AoE` / cleave / `DoT` included). This is what a player
    /// or bot uses to know who is hitting it; the creature-only `table` map never stores a player as
    /// a holder, so without this a hit bot has no way to see its attacker. Recency lets a mob that
    /// stopped hitting age out; death/evade purge the entry. upstream: `Unit::m_attackers`
    /// (`_addAttacker`/`getAttackers`) + `Unit::AttackedBy`.
    pub(crate) attacked_by: HashMap<ObjectGuid, HashMap<ObjectGuid, Instant>>,
    /// Active Fade (`SPELL_AURA_MOD_TOTAL_THREAT`) temporary threat reductions: holder → (creature →
    /// the exact amount its threat was reduced), so removal restores precisely. upstream:
    /// `HostileReference::iFadeoutThreadReduction`.
    pub(crate) fade: HashMap<ObjectGuid, HashMap<ObjectGuid, f32>>,
    /// Units whose hostile references are suppressed while school-immune (Divine-Shield-style):
    /// threat is retained but they are skipped for victim selection, then resume on immunity end.
    /// upstream: `HostileRefManager::HandleSuppressed` (reversible, unlike a threat-list clear).
    pub(crate) suppressed: HashSet<ObjectGuid>,
    /// Per-REFERENCE evade suppression: `(creature, target)` pairs whose hostile state is
    /// `STATE_SUPPRESSED` on that ONE creature's threat list.
    ///
    /// Deliberately separate from [`suppressed`](Self::suppressed) above, which is unit-keyed and
    /// map-global because it models `HostileRefManager::HandleSuppressed` — a school-immune unit is
    /// suppressed on EVERYONE's list at once. `ThreatManager::SetTargetSuppressed` is the opposite:
    /// one reference, one creature. Sharing the map-global set would make one mob's unreachable
    /// victim unselectable by every mob on the map.
    ///
    /// upstream: classic/src/game/Combat/ThreatManager.h `HostileReference::m_hostileState`
    /// (`STATE_SUPPRESSED` :46), as set by `ThreatManager::SetTargetSuppressed`
    pub(crate) suppressed_refs: HashSet<(ObjectGuid, ObjectGuid)>,
    /// Units whose Feign Death took — the unit state upstream sets ONLY on a successful feign, as
    /// distinct from merely carrying the aura (a resisted feign still applies the aura and still
    /// shows the dead dynamic flag, but nothing else). It is what on-sight aggro consults, so a
    /// resisted feign is still walked up to and hit.
    ///
    /// upstream: classic/src/game/Entities/Unit.h `UNIT_STAT_FEIGN_DEATH`
    /// (`Unit::IsFeigningDeathSuccessfully`)
    pub(crate) feigning: HashSet<ObjectGuid>,
    /// The target each creature is fixated on: `holder → target`. A fixated reference outranks
    /// every taunt (`STATE_FIXATED` is the top taunt state), so the holder sticks to the target
    /// while it stays on its threat list. Cleared with the threat (death, evade, despawn) of
    /// either side. upstream: classic/src/game/Combat/ThreatManager.cpp
    /// `ThreatManager::FixateTarget` (`HostileReference::SetTauntState(STATE_FIXATED)`).
    pub(crate) fixated: HashMap<ObjectGuid, ObjectGuid>,
    /// The combat data a charm that swapped in a charm AI set aside: `charmed → (its own threat
    /// list, the units that held it on theirs)`. The charm runs on a fresh combat data, and the
    /// uncharm brings this one back. upstream: classic/src/game/Entities/Unit.cpp
    /// `CharmInfo::SetCharmState` (:9476-9477, `m_combatData = new CombatData(m_unit)`) and
    /// `CharmInfo::~CharmInfo` (:9462, `delete m_combatData`) over
    /// classic/src/game/Entities/Creature.h `Creature::GetCombatData` (:685-690)
    pub(crate) charm_set_aside: HashMap<ObjectGuid, CharmSetAside>,
}

/// A charmed unit's own combat data, kept aside while a charm AI runs on a fresh one.
#[derive(Debug, Default)]
pub(crate) struct CharmSetAside {
    /// Its own threat list as the charm found it, less its charmer.
    pub(crate) list: HashMap<ObjectGuid, f32>,
    /// The units whose threat lists held it when the charm began: their references belong to the
    /// set-aside hostile reference manager, so they outlive the charm. A reference made during the
    /// charm belongs to the fresh one and dies with it.
    pub(crate) holders: HashSet<ObjectGuid>,
}

/// Whether `unit` can hold a threat list: a creature that is alive, not a totem, and not a
/// player-controlled pet or charm, or a living player a creature charmed, which is the one way a
/// player loses `UNIT_FLAG_PLAYER_CONTROLLED`.
///
/// A **guardian** — a warlock's Infernal or Doomguard, a shaman's elemental — does hold one: the
/// pet arm returns `true` for a `GUARDIAN_PET` (2) *before* the blanket refusal that covers a
/// `SUMMON_PET` (0), a `HUNTER_PET` (1) and a `MINI_PET` (3). **Critters** are never consulted:
/// `CanHaveThreatList` does not read the creature type at all, so a rabbit is a plain creature
/// there.
///
/// A **companion** is refused: `sim.summons.companions` is the model's `MINI_PET` identity, set at
/// the `EffectSummonCritter` site (the creature type cannot stand in — the classic companion entries
/// are `CREATURE_TYPE_BEAST`, not critters), so the blanket pet refusal reaches it exactly as it
/// does upstream while a guardian still passes.
///
/// A **slot-less** totem (`TOTEM_SLOT_NONE`, spell effect 74 — the Alterac Valley Battle Standards)
/// reaches the totem arm exactly as a slotted one does: `MapState::is_totem` reads the owner table,
/// which upstream's `new Totem` + `SetOwnerGuid` fill outside the `if (slot < MAX_TOTEM_SLOT)`
/// guard, and the flag copy that decides *this* arm is outside it too.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CanHaveThreatList`
pub(crate) fn can_have_threat_list(world: &MapState, unit: ObjectGuid) -> bool {
    let creature = match world.sim.map.get(unit) {
        Some(Entity::Creature(creature)) => creature,
        // upstream: `if (GetTypeId() == TYPEID_PLAYER) return !HasFlag(UNIT_FIELD_FLAGS,
        // UNIT_FLAG_PLAYER_CONTROLLED);` with `Unit::TakeCharmOf`'s flag copy (:11438-11441).
        Some(Entity::Player(player)) => {
            return !player.is_dead()
                && world
                    .sim
                    .controlled
                    .get(unit)
                    .is_some_and(|record| record.is_charmed() && !record.owner.is_player());
        }
        _ => return false,
    };
    // upstream: `if (!IsAlive() && !ignoreAliveState) return false`.
    if creature.health == 0 {
        return false;
    }
    // The totem arm refuses only a **player-controlled** totem — `EffectSummonTotem` copies
    // `UNIT_FLAG_PLAYER_CONTROLLED` from the caster, so a totem an NPC dropped never carries it and
    // does keep a threat list. Then the pet and charm arms: `player_controller_of` is exactly
    // upstream's `IsPet() && HasFlag(UNIT_FLAG_PLAYER_CONTROLLED)` plus `GetCharmerGuid().IsPlayer()`
    // for a creature — and it holds no guardian, which is why one now passes.
    // upstream: `if (creature->IsTotem() && HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_PLAYER_CONTROLLED))
    // return false;` (`Unit.cpp:8941`).
    let player_totem = world.is_totem(unit)
        && creature.unit_flags & crate::entities::UNIT_FLAG_PLAYER_CONTROLLED != 0;
    // A `MINI_PET` falls to the blanket refusal at the end of upstream's pet arm — only a
    // `GUARDIAN_PET` returns early with `true`. upstream: `if (pet->getPetType() == GUARDIAN_PET)
    // return true; return false;`.
    let companion = world
        .sim
        .guardian_owner
        .get(&unit)
        .and_then(|owner| world.sim.summons.companions.get(owner))
        == Some(&unit);
    !player_totem && !companion && world.player_controller_of(unit).is_none()
}

/// Adds threat from a damage event (1:1 from damage), scaled by the attacker's threat-generation
/// modifiers.
///
/// Upstream restricts the *holder* — only a unit that `CanHaveThreatList` owns one — and never the
/// hater: `addThreat` takes any living `Unit`, so a player, a player's pet, **and an arbitrary NPC**
/// all build real threat on what they hit. That is what lets a guard, an escort NPC or a
/// script-driven add keep the mob it is fighting instead of losing it the moment a player connects.
///
/// A **brand-new** hostile reference — and only a new one — raises the creature's aggro-linking
/// event ([`MapState::trigger_aggro_linking_event`]), which is why `now` is threaded in here. That
/// is the half of `Unit::TriggerAggroLinkingEvent` a second attacker joining an already-running
/// fight reaches: its victim is in combat, so nothing re-enters `begin_attack` and the engage-side
/// trigger never fires. Without it, joining a fight raised no creature-linking, creature-group or
/// assistance event at all.
///
/// This is the bare `AddThreat(victim, threat)` form: no school (`SPELL_SCHOOL_MASK_NONE`, the
/// upstream default) and no threat spell, so no modifier of any kind touches `amount`. Everything
/// that knows its school or its spell goes through [`add_threat_with`].
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::AddThreat` (the `CanHaveThreatList()` gate)
/// → classic/src/game/Combat/ThreatManager.cpp `ThreatManager::addThreat` (`victim == getOwner()`,
/// a Game Master hater, and `!victim->IsAlive() || !getOwner()->IsAlive()` are its only other
/// refusals) → `ThreatManager::addThreatDirectly` (`owner->TriggerAggroLinkingEvent(victim)`, :483)
pub(crate) fn add_threat(
    world: &mut MapState,
    creature: ObjectGuid,
    attacker: ObjectGuid,
    amount: f32,
    now: Instant,
) {
    add_threat_with(world, creature, attacker, amount, 0, None, now);
}

/// `Unit::ApplyTotalThreatModifier`: `threat × m_threatModifier[first school of school_mask]`.
///
/// Each `SPELL_AURA_MOD_THREAT` (10) aura multiplies the per-school modifier of every school its
/// misc mask names by `(100 + amount) / 100` — a PRODUCT, not a summed percent — and only the
/// FIRST school of the threat's own mask is read. So Righteous Fury (holy only) leaves a white
/// swing alone, and Salvation (−30%, all schools) with Silent Resolve (−20% holy) gives a holy
/// spell `0.7 × 0.8 = 0.56`, not `0.5`. A mask of `SPELL_SCHOOL_MASK_NONE` is never modified.
///
/// Arcane Shroud (26400) and The Eye of Diminution (28862) grow by `2` / `1` per level of the
/// holder above 60, exactly as `HandleModThreat` folds that into the aura's amount.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::ApplyTotalThreatModifier` (:8638) over
/// classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModThreat` (:2811-2843) and
/// classic/src/shared/Util/Util.h `ApplyPercentModFloatVar`
pub(crate) fn total_threat_multiplier(world: &MapState, unit: ObjectGuid, school_mask: u32) -> f32 {
    /// `SPELL_AURA_MOD_THREAT` (school-masked %).
    const MOD_THREAT: u32 = 10;
    /// `MAX_SPELL_SCHOOL`.
    const MAX_SPELL_SCHOOL: u32 = 7;
    if school_mask == 0 {
        return 1.0;
    }
    // `GetFirstSchoolInMask`: the lowest set bit, `SPELL_SCHOOL_NORMAL` when none is in range.
    let school = school_mask.trailing_zeros();
    let school_bit = if school < MAX_SPELL_SCHOOL {
        1_u32 << school
    } else {
        1
    };
    let level = i32::from(world.unit_level(unit));
    world
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .flat_map(|aura| {
            aura.modifiers
                .iter()
                .map(move |&(kind, misc, amount)| (aura.spell, kind, misc, amount))
        })
        .filter(|&(_, kind, misc, _)| kind == MOD_THREAT && misc.cast_unsigned() & school_bit != 0)
        .fold(1.0_f32, |product, (spell, _, _, amount)| {
            // upstream: `HandleModThreat`'s Arcane Shroud / Eye of Diminution level scaling.
            let per_level = match spell {
                26400 => 2,
                28862 => 1,
                _ => 0,
            };
            let amount = amount + per_level * (level - 60).max(0);
            // upstream: `ApplyPercentModFloatVar` — "prevent set var to zero".
            let amount = if amount == -100 {
                -99.99
            } else {
                to_f32_mod(amount)
            };
            product * (100.0 + amount) / 100.0
        })
}

/// `ThreatCalcHelper::CalcThreat`'s spell half: the `SPELLMOD_THREAT` talents of the threat's mod
/// owner (a totem's or pet's player — `GetSpellModOwner`) over the WHOLE threat, then the
/// `SPELL_AURA_MOD_CRITICAL_THREAT` multiplier on a critical hit. Shadow Affinity, Healing Grace,
/// Arcane Subtlety and Improved Fire Totems all ride this.
///
/// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatCalcHelper::CalcThreat` (:46-53)
fn spell_threat_value(
    world: &MapState,
    hated: ObjectGuid,
    spell_id: u32,
    threat: f32,
    crit: bool,
) -> f32 {
    let store = std::sync::Arc::clone(&world.sim.spell_store);
    let Some(spell) = store.get(spell_id) else {
        return threat;
    };
    let mut threat = threat;
    let owner = world.controlling_player(hated);
    if owner.is_player() {
        let (flat, pct) = world.spell_mod_terms(owner, spell, spells::SPELLMOD_THREAT, 0);
        if flat != 0 || pct != 100 {
            #[expect(
                clippy::cast_precision_loss,
                reason = "spellmod terms are small integers"
            )]
            {
                threat = (threat + flat as f32) * pct.max(0) as f32 / 100.0;
            }
        }
    }
    if crit {
        threat *= critical_threat_multiplier(world, hated, 1_u32 << spell.school);
    }
    threat
}

/// The full `Unit::AddThreat(victim, threat, crit, schoolMask, threatSpell)`: `CalcThreat` (the
/// threat spell's `SPELLMOD_THREAT` and crit multiplier, then the school's `MOD_THREAT`
/// multiplier) before the reference is touched.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::AddThreat` → classic/src/game/Combat/
/// ThreatManager.cpp `ThreatManager::addThreat` → `ThreatCalcHelper::CalcThreat`
pub(crate) fn add_threat_with(
    world: &mut MapState,
    creature: ObjectGuid,
    attacker: ObjectGuid,
    amount: f32,
    school_mask: u32,
    threat_spell: Option<(u32, bool)>,
    now: Instant,
) {
    // A `SPELL_ATTR_EX4_NO_HARMFUL_THREAT` threat spell adds nothing at all.
    // upstream: classic/src/game/Entities/Unit.cpp `Unit::AddThreat` (:8655)
    let threat_spell_attrs = threat_spell
        .and_then(|(spell, _)| world.sim.spell_store.get(spell))
        .map(|spell| (spell.attributes_ex, spell.attributes_ex4));
    if threat_spell_attrs
        .is_some_and(|(_, ex4)| ex4 & spells::SPELL_ATTR_EX4_NO_HARMFUL_THREAT != 0)
    {
        return;
    }
    // A `SPELL_ATTR_EX_NO_THREAT` threat spell only moves an EXISTING reference; it never opens a
    // new one. upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatManager::addThreat` →
    // `addThreatDirectly(…, noNew)` (:467-477)
    let no_new =
        threat_spell_attrs.is_some_and(|(ex, _)| ex & spells::SPELL_ATTR_EX_NO_THREAT != 0);
    // Not to self, and only onto a holder that can own a threat list — a totem or a
    // player-controlled pet never does, so nothing that hits one can make it retarget.
    if creature == attacker || !can_have_threat_list(world, creature) {
        return;
    }
    // Not from a Game Master: a player with GM mode on is refused before any hostile reference
    // exists, so nothing a GM does — a test cast, a `.damage` — can pull a mob. upstream:
    // `victim->GetTypeId() == TYPEID_PLAYER && static_cast<Player*>(victim)->IsGameMaster()`.
    if attacker.is_player() && world.sim.gm.mode.contains(&attacker) {
        return;
    }
    // Not from a dead hater. `can_have_threat_list` already covers the holder's own aliveness.
    // upstream: `!victim->IsAlive()`.
    let attacker_alive = match world.sim.map.get(attacker) {
        Some(Entity::Player(player)) => !player.is_dead(),
        Some(entity) => entity.health() > 0,
        None => false,
    };
    if !attacker_alive {
        return;
    }
    // `ThreatCalcHelper::CalcThreat`: "all flat mods applied early" — a zero threat stays zero —
    // then the threat spell's spellmod and crit factor, then the school's MOD_THREAT product.
    // SPELL_AURA_MOD_TOTAL_THREAT (Fade) is NOT a generation modifier — it is a one-shot fade of
    // EXISTING threat applied at aura apply/remove (see `threat_temporary_fade`).
    let scaled = if amount == 0.0 {
        0.0
    } else {
        let spelled = threat_spell.map_or(amount, |(spell, crit)| {
            spell_threat_value(world, attacker, spell, amount, crit)
        });
        spelled * total_threat_multiplier(world, attacker, school_mask)
    };
    if no_new
        && !world
            .sim
            .threat_state
            .table
            .get(&creature)
            .is_some_and(|list| list.contains_key(&attacker))
    {
        return;
    }
    let (was_new, applied) = {
        let list = world.sim.threat_state.table.entry(creature).or_default();
        let was_new = !list.contains_key(&attacker);
        let threat = list.entry(attacker).or_insert(0.0);
        // A reference never drops below zero: a threat-reduction effect (Feint, Cower) larger than
        // the threat held takes it to exactly 0. upstream: `HostileReference::addThreat` —
        // `if (mod + iThreat < 0) mod = -iThreat;`.
        let applied = if scaled + *threat < 0.0 {
            -*threat
        } else {
            scaled
        };
        *threat += applied;
        (was_new, applied)
    };
    let scaled = applied;
    // Any non-zero threat change lifts an evade suppression on that reference — this is how a
    // victim that becomes reachable again (and lands a hit) gets picked back up.
    // upstream: `HostileReference::addThreat` — `if (m_suppresabilityToggle && mod != 0.f)
    // SetHostileState(STATE_NORMAL);` (ThreatManager.cpp:114-115).
    if scaled != 0.0 {
        world
            .sim
            .threat_state
            .suppressed_refs
            .remove(&(creature, attacker));
    }
    if was_new && !world.sim.unit_in_combat(creature.raw()) {
        // A reference opened on a creature that is not fighting: the path that left a wandering
        // critter holding the tank and the healer in combat (R13). Named for the inspection.
        tracing::debug!(
            creature = creature.raw(),
            attacker = attacker.raw(),
            spell = threat_spell.map(|(spell, _)| spell),
            amount = scaled,
            "threat reference opened on a creature out of combat"
        );
    }
    if was_new {
        // The hostile reference did not exist a moment ago, so this is the `if (!ref && !noNew)`
        // arm that creates one — and its first act is to raise the aggro-linking event on the
        // list's OWNER against the unit that just landed on it. It runs before the pet-owner
        // propagation below, exactly as upstream orders the two.
        // upstream: `ThreatManager::addThreatDirectly` — `owner->TriggerAggroLinkingEvent(victim);`
        world.trigger_aggro_linking_event(creature, attacker, now);
    }
    // Master-aggro propagation: when a pet/guardian first lands on a mob's threat list, its
    // owner joins the list at zero threat (entering combat without yet being a victim).
    //
    // Upstream reaches this through a full recursive `addThreat(victim_owner, 0.0f)`, so the
    // owner's brand-new reference raises a SECOND aggro-linking event of its own — and because the
    // latch is already set by then, upstream fires the assistance call twice for a pet pull. This
    // port banks the owner's zero-threat entry directly, so it stays at one call. That divergence
    // is deliberate and is recorded rather than reproduced: it is an upstream artefact of the
    // recursion, not a designed behaviour.
    // The owner must be alive and able to join an attack on the holder, which a successfully
    // feigning hunter is not — his pet's first hit on a fresh mob must not pull him back in.
    // upstream: `addThreatDirectly`'s `addThreat(victim_owner, 0.0f)` on a new reference, under
    // `victim_owner->IsAlive() && victim_owner->CanJoinInAttacking(getOwner()) &&
    // !victim_owner->hasUnitState(UNIT_STAT_FEIGN_DEATH)` (:484-486)
    if was_new {
        let master = world.controlling_player(attacker);
        if master != attacker
            && matches!(world.sim.map.get(master), Some(Entity::Player(p)) if !p.is_dead())
            && world.can_join_in_attacking(master, creature)
        {
            world
                .sim
                .threat_state
                .table
                .entry(creature)
                .or_default()
                .entry(master)
                .or_insert(0.0);
        }
    }
}

/// Fade (`SPELL_AURA_MOD_TOTAL_THREAT`): on apply, temporarily reduce `holder`'s threat on every
/// creature that has them on its threat list by the aura's (negative) amount — clamped so it can
/// never drop below 0 — remembering the exact reduction per creature; on remove, add it back. A
/// one-shot fade of *existing* threat, not a generation modifier. upstream:
/// `HostileRefManager::threatTemporaryFade` (`setFadeoutThreatReduction(max(-cur, amount))` /
/// `resetFadeoutThreatReduction`).
pub(crate) fn threat_temporary_fade(
    aura: &AuraState,
    threats: &mut ThreatState,
    holder: ObjectGuid,
    apply: bool,
) {
    if apply {
        // The aura is already applied, so the summed MOD_TOTAL_THREAT value is the fade amount
        // (negative for Fade); a unit can hold only one fade at a time in practice.
        let amount = to_f32_mod(
            aura.book
                .modifier_total(holder, auras::AURA_MOD_TOTAL_THREAT, 0),
        );
        let mut applied: HashMap<ObjectGuid, f32> = HashMap::new();
        for (&creature, list) in &mut threats.table {
            if let Some(threat) = list.get_mut(&holder) {
                // max(-cur, amount): reduce by `amount`, but not past zero.
                let reduction = (-*threat).max(amount);
                if reduction != 0.0 {
                    *threat += reduction;
                    applied.insert(creature, reduction);
                }
            }
        }
        if !applied.is_empty() {
            threats.fade.insert(holder, applied);
        }
    } else if let Some(applied) = threats.fade.remove(&holder) {
        for (creature, reduction) in applied {
            if let Some(threat) = threats
                .table
                .get_mut(&creature)
                .and_then(|list| list.get_mut(&holder))
            {
                *threat -= reduction;
            }
        }
    }
}

/// `GetTotalAuraMultiplierByMiscMask(SPELL_AURA_MOD_CRITICAL_THREAT, school_mask)`: the PRODUCT of
/// `(100 + amount) / 100` over `unit`'s aura-183 modifiers whose misc value overlaps `school_mask`.
/// A zero mask short-circuits to `1.0` before any aura is read, exactly as upstream's
/// `if (!misc_mask) return 1.0f`, so a spell with no resolvable school never takes a multiplier.
///
/// Multiplicative, deliberately — this is not the additive-percent `modifier_total_masked` idiom
/// two auras of the same type would sum through: two +50% holders give ×2.25, not ×2.00.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetTotalAuraMultiplierByMiscMask` (:4572)
fn critical_threat_multiplier(world: &MapState, unit: ObjectGuid, school_mask: u32) -> f32 {
    /// `SPELL_AURA_MOD_CRITICAL_THREAT`. upstream: classic/src/game/Spells/SpellAuraDefines.h:318
    const AURA_MOD_CRITICAL_THREAT: u32 = 183;
    if school_mask == 0 {
        return 1.0;
    }
    world
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .flat_map(|aura| aura.modifiers.iter())
        .filter(|&&(kind, misc, _)| {
            kind == AURA_MOD_CRITICAL_THREAT && u32::try_from(misc).unwrap_or(0) & school_mask != 0
        })
        .fold(1.0_f32, |product, &(_, _, amount)| {
            product * (100.0 + to_f32_mod(amount)) / 100.0
        })
}

/// Whether the damage `spell_id` deals banks no threat at all: `SPELL_ATTR_EX_NO_THREAT` skips
/// `HandleDamageDealt`'s threat branch, and `SPELL_ATTR_EX4_NO_HARMFUL_THREAT` is `AddThreat`'s
/// early-out.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::HandleDamageDealt` (:1211) and
/// `Unit::AddThreat` (:8655)
pub(crate) fn spell_banks_no_damage_threat(world: &MapState, spell_id: u32) -> bool {
    world.sim.spell_store.get(spell_id).is_some_and(|spell| {
        spell.attributes_ex & spells::SPELL_ATTR_EX_NO_THREAT != 0
            || spell.attributes_ex4 & spells::SPELL_ATTR_EX4_NO_HARMFUL_THREAT != 0
    })
}

/// Applies a spell's damage-derived extra threat: the `spell_threat.multiplier` over the 1:1
/// base that `apply_damage` already added, plus — on a CRITICAL hit — the
/// `SPELL_AURA_MOD_CRITICAL_THREAT` multiplier the attacker carries for this spell's school. The
/// flat `threat`/`ap_bonus` terms are NOT applied here — they are a once-per-cast pass in
/// [`handle_threat_spells`], independent of damage.
///
/// `crit` rides no `spell_threat` row: `GetSpellThreatMultiplier` returns `1.0` for a spell that
/// has none, so upstream still reaches the crit arm there. The arm does sit INSIDE
/// `if (threatSpell)`, so a white swing — which never calls this at all — takes no multiplier.
///
/// Upstream's total is `CalcThreat(damage × multiplier)` — the `SPELLMOD_THREAT` talents over the
/// WHOLE amount, then the crit factor, then the school's `MOD_THREAT` product. `apply_damage` has
/// already banked `damage` through that same school product, so what is added here is the spell
/// half's difference, `spell_threat_value(damage × multiplier) − damage`, put through the same
/// school product: the two add up to upstream's single figure. That difference is negative for a
/// threat-trimming talent (Shadow Affinity's Mind Flay keeps 75% of its damage as threat).
///
/// `damage` is what actually landed — after absorb — exactly as `DealDamage` hands it on.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::HandleDamageDealt` (`damage ×
/// GetSpellThreatMultiplier` → `AddThreat(…, spellInfo)`) → classic/src/game/Combat/
/// ThreatManager.cpp `ThreatCalcHelper::CalcThreat` (:34-57)
pub(crate) fn apply_spell_threat(
    world: &mut MapState,
    target: ObjectGuid,
    attacker: ObjectGuid,
    spell_id: u32,
    damage: u32,
    crit: bool,
    now: Instant,
) {
    if damage == 0
        || !can_have_threat_list(world, target)
        || spell_banks_no_damage_threat(world, spell_id)
    {
        return;
    }
    // upstream: `GetSpellThreatMultiplier` is 1.0 for a spell with no `spell_threat` row.
    let multiplier = world
        .sim
        .spell_store
        .threat_mod(spell_id)
        .map_or(1.0, |modifier| modifier.multiplier);
    let base = to_f32_count(damage as usize);
    let total = spell_threat_value(world, attacker, spell_id, base * multiplier, crit);
    let extra = total - base;
    if extra != 0.0 {
        // The damage school, which for a spell landing is the spell's own school.
        let school_mask = world
            .sim
            .spell_store
            .get(spell_id)
            .map_or(0, |spell| 1_u32 << spell.school);
        add_threat_with(world, target, attacker, extra, school_mask, None, now);
    }
}

/// The once-per-cast flat/attack-power threat for spells carrying a `spell_threat` row, applied at
/// cast time and independent of any damage dealt. `struck` is every unit the cast landed on with
/// the effects that reached it; `unique_targets` counts every unit in the cast's target list,
/// struck and avoided alike.
///
/// The threat is `flat + ap_bonus × attack power` — the RANGED attack power for a ranged-class
/// spell or a wand shot, the melee one otherwise. A spell whose effects are some negative and some
/// positive gets none ("not clearly positive or negative"). A negative spell divides it across
/// every unique target — missed ones included — and adds each struck target's share to its threat
/// list; a positive one assists the full amount (times the helpful-threat coefficient) onto each
/// struck target's attackers. A target reached only by effects in the row's inverse mask draws
/// nothing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::HandleThreatSpells` (:4487-4555), run from
/// `Spell::_handle_immediate_phase` at cast time, for a delayed spell too
pub(crate) fn handle_threat_spells(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    struck: &[(ObjectGuid, u8)],
    unique_targets: usize,
    now: Instant,
) {
    if unique_targets == 0 {
        return;
    }
    let Some(modifier) = world.sim.spell_store.threat_mod(spell.id) else {
        return;
    };
    if modifier.flat == 0 && modifier.ap_bonus == 0.0 {
        return;
    }
    // `GetAffectiveCasterOrOwner`: a unit caster is its own threat source — a totem included, since
    // a totem is a unit — while a gameobject's spell threatens as its owner, and an ownerless
    // object's spell threatens nobody ("GO cast spells do not need threat processing").
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::HandleThreatSpells` (:4497-4499) over
    // `Spell::GetAffectiveCasterOrOwner` (:7382-7385)
    let caster = if matches!(world.sim.map.get(caster), Some(Entity::GameObject(_))) {
        match world.sim.go_summoner.get(&caster) {
            Some(&owner) => owner,
            None => return,
        }
    } else {
        caster
    };
    // upstream: `threat += ap_bonus * GetTotalAttackPowerValue(GetWeaponAttackType(m_spellInfo))`.
    let ranged = spell.dmg_class == spells::DAMAGE_CLASS_RANGED
        || (spell.dmg_class != spells::DAMAGE_CLASS_MELEE
            && spell.attributes_ex3 & spells::SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK != 0);
    let attack_power = if modifier.ap_bonus == 0.0 {
        0.0
    } else if ranged {
        world.total_ranged_attack_power(caster)
    } else {
        world.total_melee_attack_power(caster)
    };
    let mut threat = modifier.cast_threat(attack_power);
    // `m_negativeEffectMask` over the spell's present effects (`IsPositiveEffect` per slot).
    let mut effect_mask = 0_u8;
    let mut negative_mask = 0_u8;
    for (index, &effect) in spell.effect.iter().enumerate() {
        if effect == 0 {
            continue;
        }
        let bit = 1_u8 << index;
        effect_mask |= bit;
        if !spells::is_positive_effect_index(spell, index) {
            negative_mask |= bit;
        }
    }
    if negative_mask != 0 && negative_mask != effect_mask {
        // "can only handle spells with clearly defined positive/negative effect".
        return;
    }
    let positive = negative_mask == 0;
    // "before 2.0.1 threat from positive effects not dependent from targets amount".
    if positive {
        threat *= helpful_threat_coefficient(spell.id);
    } else {
        threat /= to_f32_count(unique_targets);
    }
    let school_mask = 1_u32 << spell.school;
    for &(target, hit_mask) in struck {
        if !modifier.can_cause_threat_on_mask(hit_mask) {
            continue;
        }
        if !positive {
            // upstream: `if (!target->CanHaveThreatList()) continue;
            // target->AddThreat(affectiveCaster, threat, false, GetSpellSchoolMask, m_spellInfo)`.
            add_threat_with(
                world,
                target,
                caster,
                threat,
                school_mask,
                Some((spell.id, false)),
                now,
            );
            continue;
        }
        // upstream: threatAssist(affectiveCaster, threat * m_helpfulThreatCoeff, …) — the raw
        // HostileRefManager assist. Distinct from the heal-on-landing assist in `threat_assist`,
        // which additionally applies the heal's 0.5 × spell-threat-multiplier.
        hostile_ref_threat_assist(world, target, caster, threat, spell.id, now);
    }
}

/// Healing (or energizing) someone draws threat from everything that hates them, at half rate
/// scaled by the spell's threat multiplier: `threatAssist(gain × 0.5 × GetSpellThreatMultiplier)`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1249, the heal
/// arm), classic/src/game/Entities/Unit.cpp `Unit::EnergizeBySpell` (:6975) and the
/// classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` heal/energize/funnel arms
pub(crate) fn threat_assist(
    world: &mut MapState,
    healed: ObjectGuid,
    source: ObjectGuid,
    heal: f32,
    spell_id: u32,
    now: Instant,
) {
    // upstream: `GetSpellThreatMultiplier` — the `spell_threat` row's multiplier, else 1.0.
    let multiplier = world
        .sim
        .spell_store
        .threat_mod(spell_id)
        .map_or(1.0, |modifier| modifier.multiplier);
    hostile_ref_threat_assist(
        world,
        healed,
        source,
        heal * 0.5 * multiplier,
        spell_id,
        now,
    );
}

/// `HostileRefManager::threatAssist`: `threat` split evenly across every creature whose threat
/// list holds `victim` — the victim's hostile references, NOT just whoever happens to be swinging
/// at it — skipping the crowd-controlled ones, the `source` itself, and any that cannot attack
/// `source`. Each share is added as `source`'s threat through the full `AddThreat`, so the spell's
/// `SPELLMOD_THREAT` (Healing Grace) and the school's `MOD_THREAT` product apply.
///
/// A spell flagged `NO_INITIAL_THREAT`, `NO_THREAT` or `NO_HELPFUL_THREAT` assists nothing (Aegis
/// Heal 23781 is `NO_THREAT`). Any unit can be the source — an NPC healer draws threat too.
///
/// upstream: classic/src/game/Combat/HostileRefManager.cpp `HostileRefManager::threatAssist`
/// (:39-67)
fn hostile_ref_threat_assist(
    world: &mut MapState,
    victim: ObjectGuid,
    source: ObjectGuid,
    threat: f32,
    spell_id: u32,
    now: Instant,
) {
    if let Some(spell) = world.sim.spell_store.get(spell_id)
        && (spell.attributes_ex2 & spells::SPELL_ATTR_EX2_NO_INITIAL_THREAT != 0
            || spell.attributes_ex & spells::SPELL_ATTR_EX_NO_THREAT != 0
            || spell.attributes_ex4 & spells::SPELL_ATTR_EX4_NO_HELPFUL_THREAT != 0)
    {
        return;
    }
    // `!getOwner()->CanEnterCombat() || !victim->CanEnterCombat()`: the healed unit and the healer
    // must both be able to enter combat.
    if !world.can_enter_combat(victim) || !world.can_enter_combat(source) {
        return;
    }
    // `getHostileRefManager()` of the victim: every list the victim sits on.
    let mut refs: Vec<ObjectGuid> = world
        .sim
        .threat_state
        .table
        .iter()
        .filter(|(_, list)| list.contains_key(&victim))
        .map(|(&owner, _)| owner)
        .filter(|&owner| {
            owner != source
                && !world.sim.aura.crowd_controlled(owner)
                && world.can_attack(owner, source)
        })
        .collect();
    if refs.is_empty() {
        return;
    }
    // Deterministic order for the per-reference adds (upstream walks its linked list).
    refs.sort_unstable_by_key(|owner| owner.raw());
    let share = threat / to_f32_count(refs.len());
    let school_mask = world
        .sim
        .spell_store
        .get(spell_id)
        .map_or(1, |spell| 1_u32 << spell.school);
    for owner in refs {
        add_threat_with(
            world,
            owner,
            source,
            share,
            school_mask,
            Some((spell_id, false)),
            now,
        );
    }
}

/// The taunt state each taunter holds over a unit, derived from the `SPELL_AURA_MOD_TAUNT` (11)
/// auras currently on it: walking the aura list in application order, caster *n* gets state
/// `STATE_TAUNTED + n`, so the most recently applied taunt outranks every earlier one. A caster
/// that taunted twice keeps only its latest (highest) state — the upstream map assignment
/// overwrites. Everyone absent from the map is `STATE_NONE` (0).
///
/// Upstream stores these on the threat references and refreshes them from
/// `Aura::HandleModTaunt` on both apply and expiry; we re-derive them at victim-selection time
/// instead, which reads the same aura list and so yields the same states without a second copy to
/// keep in sync (upstream's handler only marks the container dirty — the victim actually changes
/// on the AI's next selection pass, exactly where this runs).
///
/// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatManager::TauntUpdate`
fn taunt_states(auras: &[crate::auras::ActiveAura]) -> HashMap<ObjectGuid, u32> {
    /// `SPELL_AURA_MOD_TAUNT`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MOD_TAUNT: u32 = 11;
    /// `STATE_TAUNTED`, the first state above `STATE_NONE`. upstream: ThreatManager.h `TauntState`.
    const STATE_TAUNTED: u32 = 1;
    let mut states = HashMap::new();
    let mut state = STATE_TAUNTED;
    for aura in auras {
        if aura.modifiers.iter().any(|&(kind, _, _)| kind == MOD_TAUNT) {
            states.insert(aura.caster, state);
            state += 1;
        }
    }
    states
}

/// One selectable entry of a creature's threat list, reduced to the facts victim selection reads.
///
/// upstream: `HostileReference` as consumed by `ThreatContainer::selectNextVictim`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ThreatCandidate {
    /// The unit on the list.
    pub(crate) guid: ObjectGuid,
    /// Its threat (already zeroed by the caller when its reference is suppressed).
    pub(crate) threat: f32,
    /// Whether it is a player (players out-prioritize a non-player current victim).
    pub(crate) is_player: bool,
    /// Whether it stands inside the creature's combined combat reach (1.1× vs 1.3× ratio).
    pub(crate) in_melee: bool,
    /// Its taunt state: `0` = `STATE_NONE`, higher = a more recently applied taunt.
    /// upstream: `HostileReference::GetTauntState`.
    pub(crate) taunt: u32,
    /// Whether THIS creature's reference to the unit is evade-suppressed: `STATE_SUPPRESSED` (0)
    /// against `STATE_NORMAL` (1).
    ///
    /// **Not a filter — a demotion.** Upstream sorts on `hostileState` and `selectNextVictim` takes
    /// the first reference sorting HIGHER than the current victim, so a normal reference displaces
    /// a suppressed victim outright while a suppressed one can never displace a normal victim,
    /// whatever its threat. Filtering it out instead would leave a creature whose only listed enemy
    /// is unreachable standing victimless rather than keeping it as the last resort.
    ///
    /// upstream: `HostileReference::GetHostileState` (ThreatManager.cpp:319-320 sort, :391-395
    /// selection)
    pub(crate) suppressed: bool,
}

/// Picks the creature's next victim from its threat list, or `None` to keep the current one.
/// `candidates` must already exclude the current victim, suppressed references and dead units.
///
/// upstream: `ThreatContainer::selectNextVictim` plus the `GetTauntState()` sort key
/// `ThreatContainer::update` orders the list by — a taunted reference sorts above every
/// untaunted one, so it wins outright, ahead of both the player-priority branch and the
/// 110%/130% threat ratio.
fn select_victim(
    candidates: impl Iterator<Item = ThreatCandidate>,
    current: ThreatCandidate,
) -> Option<ObjectGuid> {
    // Ties resolve by guid so the pick is deterministic run-to-run (the C++ walks a
    // threat-sorted list with insertion-order tie-break; we lack insertion order, so a
    // stable guid tie-break stands in). `better` ranks by (threat, guid) descending.
    let better = |a: Option<(ObjectGuid, f32)>, cand: ObjectGuid, threat: f32| {
        a.is_none_or(|(g, t)| {
            threat
                .total_cmp(&t)
                .then_with(|| cand.raw().cmp(&g.raw()))
                .is_gt()
        })
    };
    let mut best: Option<(ObjectGuid, f32)> = None;
    // A player candidate out-prioritizes a non-player current victim, bypassing the
    // 110%/130% ratio entirely. upstream: ThreatContainer::selectNextVictim's player branch.
    let mut player_override: Option<(ObjectGuid, f32)> = None;
    // A taunt outranks every other key: the sorted list puts the taunted references first, so
    // `selectNextVictim` reaches them before the player-priority and threat comparisons and
    // breaks out. The highest state — the most recently applied taunt — wins.
    let mut taunt_override: Option<(ObjectGuid, u32, f32)> = None;
    // The key directly below taunt is `hostileState`. A suppressed reference sorts under every
    // normal one, so it can never displace a normal victim; conversely, when the CURRENT victim is
    // suppressed the sorted walk reaches every normal reference before it and takes the best.
    // upstream: ThreatManager.cpp:319-320 / :391-395.
    let mut unsuppressed_override: Option<(ObjectGuid, f32)> = None;
    for candidate in candidates {
        if candidate.guid == current.guid {
            continue;
        }
        if candidate.taunt != current.taunt {
            if candidate.taunt > current.taunt
                && taunt_override.is_none_or(|(guid, state, threat)| {
                    candidate
                        .taunt
                        .cmp(&state)
                        .then_with(|| candidate.threat.total_cmp(&threat))
                        .then_with(|| candidate.guid.raw().cmp(&guid.raw()))
                        .is_gt()
                })
            {
                taunt_override = Some((candidate.guid, candidate.taunt, candidate.threat));
            }
            // A reference with a LOWER taunt state sorts below the current victim and can never
            // displace it, whatever its threat.
            continue;
        }
        if candidate.suppressed != current.suppressed {
            if !candidate.suppressed
                && better(unsuppressed_override, candidate.guid, candidate.threat)
            {
                unsuppressed_override = Some((candidate.guid, candidate.threat));
            }
            // A SUPPRESSED candidate sorts below the current victim and can never displace it.
            continue;
        }
        // A player candidate out-prioritizes a non-player current victim — but only from ABOVE it in
        // the sorted list, which is the same constraint the taunt arm above applies to its own key.
        // `selectNextVictim` breaks the walk on reaching `currentVictim` (`ThreatManager.cpp:353`),
        // so `:371-375` only ever sees references that sort higher; and `ThreatContainer::update`
        // enables the player-first sort key ONLY when the list owner is a player (`:294`), which
        // never holds here because this port's threat table stores no player as a holder. So the
        // key below taunt is `(hostileState, threat)` and the candidate must out-threat the victim
        // to reach the branch at all. Without this a 10-threat player pulled a mob off a
        // 1000-threat pet.
        if candidate.is_player && !current.is_player {
            if candidate.threat > current.threat
                && better(player_override, candidate.guid, candidate.threat)
            {
                player_override = Some((candidate.guid, candidate.threat));
            }
            continue;
        }
        let required = if candidate.in_melee { 1.1 } else { 1.3 };
        if candidate.threat > current.threat * required
            && better(best, candidate.guid, candidate.threat)
        {
            best = Some((candidate.guid, candidate.threat));
        }
    }
    // A taunter beats everything; below it, escaping a suppressed victim beats a waiting player,
    // which in turn wins even below the ratio threshold.
    taunt_override.map(|(guid, _, _)| guid).or_else(|| {
        unsuppressed_override
            .or(player_override)
            .or(best)
            .map(|(guid, _)| guid)
    })
}

/// Re-picks each fighting creature's victim from its threat list.
///
/// upstream: `ThreatManager::selectNextVictim` — a new target must exceed 110% of the current
/// victim's threat in melee range, 130% beyond it.
pub(crate) fn select_threat_targets(world: &mut MapState, now: Instant) {
    let creatures: Vec<ObjectGuid> = world
        .sim
        .threat_state
        .table
        .keys()
        .copied()
        .filter(|guid| world.sim.melee.state.contains_key(guid))
        .collect();
    for creature in creatures {
        let Some(state) = world.sim.melee.state.get(&creature).copied() else {
            continue;
        };
        let Some(list) = world.sim.threat_state.table.get(&creature) else {
            continue;
        };
        // A suppressed current victim (school-immune) anchors no threat: any live candidate
        // can take over, and once everyone able is suppressed the creature holds in place.
        // upstream: a suppressed reference yields 0 effective threat for victim selection.
        let current_threat = if world.sim.threat_state.suppressed.contains(&state.target) {
            0.0
        } else {
            list.get(&state.target).copied().unwrap_or(0.0)
        };
        let Some(creature_pos) = world.sim.map.get(creature).map(Entity::position) else {
            continue;
        };
        // Whether the current victim is a player governs the player-priority override below.
        let victim_is_player = matches!(world.sim.map.get(state.target), Some(Entity::Player(_)));
        // Who is taunting this creature right now. A taunter that is not on its threat list holds
        // no reference and so no state — upstream only ever stamps states onto existing refs.
        let taunts = taunt_states(world.sim.aura.book.of(creature));
        // A fixated target holds `STATE_FIXATED`, above every taunt. upstream: ThreatManager.h
        // `TauntState::STATE_FIXATED = UINT32_MAX`, untouched by `TauntUpdate`.
        let fixated = world.sim.threat_state.fixated.get(&creature).copied();
        let taunt_of = |guid: ObjectGuid| {
            if fixated == Some(guid) {
                u32::MAX
            } else {
                taunts.get(&guid).copied().unwrap_or(0)
            }
        };
        let current = ThreatCandidate {
            guid: state.target,
            threat: current_threat,
            is_player: victim_is_player,
            // Only a *candidate's* melee window picks its 1.1×/1.3× ratio; the current victim's is
            // never read.
            in_melee: true,
            taunt: if list.contains_key(&state.target) {
                taunt_of(state.target)
            } else {
                0
            },
            suppressed: world
                .sim
                .threat_state
                .suppressed_refs
                .contains(&(creature, state.target)),
        };
        let candidates = list.iter().filter_map(|(&candidate, &threat)| {
            if candidate == state.target {
                return None;
            }
            // A suppressed unit keeps its threat but is not selectable while suppressed.
            // upstream: `HostileReference::isOnline()` is false for a suppressed reference.
            if world.sim.threat_state.suppressed.contains(&candidate) {
                return None;
            }
            // Any living unit on the list can be the victim — a player, a player's pet, or another
            // NPC. Dead, ghosted, or absent candidates cannot. upstream: `selectNextVictim` walks
            // every reference; `HostileReference` is created for whatever `Unit` generated threat.
            let candidate_is_player =
                matches!(world.sim.map.get(candidate), Some(Entity::Player(_)));
            let alive = match world.sim.map.get(candidate) {
                Some(Entity::Player(player)) => !player.is_dead(),
                Some(Entity::Creature(creature)) => creature.health > 0,
                _ => false,
            };
            if !alive {
                return None;
            }
            // The melee window scales with combined combat reach, not a flat 5 yd.
            // upstream: ThreatManager's `in_melee` via GetCombinedCombatReach.
            let candidate_pos = world
                .sim
                .map
                .get(candidate)
                .map_or(creature_pos, Entity::position);
            let in_melee = horizontal_distance(&creature_pos, &candidate_pos)
                <= world.combined_melee_reach(creature, candidate);
            Some(ThreatCandidate {
                guid: candidate,
                threat,
                is_player: candidate_is_player,
                in_melee,
                taunt: taunt_of(candidate),
                suppressed: world
                    .sim
                    .threat_state
                    .suppressed_refs
                    .contains(&(creature, candidate)),
            })
        });
        // The switch is `AI()->AttackStart(target)` → `Unit::Attack`: the creature leaves its old
        // victim's attacker set, joins the new one's, and onlookers see `SMSG_ATTACKSTART`.
        // upstream: classic/src/game/Entities/Unit.cpp `Unit::SelectHostileTarget` (:8752-8753)
        if let Some(new_target) = select_victim(candidates, current) {
            world.switch_melee_victim(creature, state.target, new_target, now);
        }
    }
}

/// `ThreatContainer::modifyThreatPercent` on one threat list: below `-100` the reference to
/// `target` is removed outright (the unit leaves the list, and an emptied list lets its holder
/// evade); otherwise its threat is scaled by `(100 + pct) / 100`, `-100` landing exactly on zero.
/// A unit not on the list is left alone.
///
/// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatContainer::modifyThreatPercent`
/// (:250-262) over `HostileReference::addThreatPercent`
pub(crate) fn modify_threat_percent(
    list: &mut HashMap<ObjectGuid, f32>,
    target: ObjectGuid,
    pct: i32,
) {
    if pct < -100 {
        list.remove(&target);
    } else if let Some(threat) = list.get_mut(&target) {
        *threat = (*threat * super::combat_math::threat_percent_factor(pct)).max(0.0);
    }
}

/// `ThreatContainer::modifyAllThreatPercent`: below `-100` every reference is removed, otherwise
/// each is scaled as [`modify_threat_percent`] scales one.
///
/// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatContainer::modifyAllThreatPercent`
/// (:267-283)
pub(crate) fn modify_all_threat_percent(list: &mut HashMap<ObjectGuid, f32>, pct: i32) {
    if pct < -100 {
        list.clear();
    } else {
        let factor = super::combat_math::threat_percent_factor(pct);
        for threat in list.values_mut() {
            *threat = (*threat * factor).max(0.0);
        }
    }
}

/// Sets `charmed`'s own combat data aside for a charm that swaps in a charm AI, returning the
/// threat list it had: the unit fights the charm out on an empty threat list, while the lists of
/// the units that already held it keep it. Its own list's fixation and per-reference suppressions
/// go aside with the list.
///
/// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::SetCharmState` (:9476-9477)
pub(crate) fn set_aside_threat_for_charm(
    world: &mut MapState,
    charmed: ObjectGuid,
) -> HashMap<ObjectGuid, f32> {
    let threat = &mut world.sim.threat_state;
    let list = threat.table.remove(&charmed).unwrap_or_default();
    threat.fixated.remove(&charmed);
    threat
        .suppressed_refs
        .retain(|&(holder, _)| holder != charmed);
    let holders = threat
        .table
        .iter()
        .filter(|(_, held)| held.contains_key(&charmed))
        .map(|(&holder, _)| holder)
        .collect();
    threat.charm_set_aside.insert(
        charmed,
        CharmSetAside {
            list: list.clone(),
            holders,
        },
    );
    list
}

/// `holder` drops `charmed` off its threat list (`modifyThreatPercent(charmed, -101)`): the
/// reference is gone for good, so it no longer outlives a charm `charmed` is under.
///
/// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::ProcessUnattackableTargets` (:9560)
pub(crate) fn drop_charmed_from_threat_list(
    world: &mut MapState,
    holder: ObjectGuid,
    charmed: ObjectGuid,
) {
    let threat = &mut world.sim.threat_state;
    if let Some(list) = threat.table.get_mut(&holder) {
        list.remove(&charmed);
    }
    if threat.fixated.get(&holder) == Some(&charmed) {
        threat.fixated.remove(&holder);
    }
    if let Some(aside) = threat.charm_set_aside.get_mut(&charmed) {
        aside.holders.remove(&holder);
    }
}

/// Ends a charm's fresh combat data and brings back the one [`set_aside_threat_for_charm`] kept:
/// every reference made to `charmed` during the charm is deleted with the fresh hostile reference
/// manager, so it comes off the threat list of each unit that did not already hold it when the
/// charm began; and its own threat list is the one it had then, less the units no longer in the
/// world or alive. A charm that kept the unit's own combat data has nothing set aside and changes
/// nothing.
///
/// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::~CharmInfo` (:9460-9465, `delete
/// m_combatData` → `HostileRefManager::deleteReferences`) reached from `Unit::DeleteCharmInfo` in
/// `Unit::Uncharm` (:11621, :11637, :11657)
pub(crate) fn restore_threat_after_charm(world: &mut MapState, charmed: ObjectGuid) {
    let Some(aside) = world.sim.threat_state.charm_set_aside.remove(&charmed) else {
        return;
    };
    let alive = |world: &MapState, unit: ObjectGuid| {
        world
            .sim
            .map
            .get(unit)
            .is_some_and(|entity| entity.health() > 0)
    };
    let list: HashMap<ObjectGuid, f32> = aside
        .list
        .into_iter()
        .filter(|&(unit, _)| alive(world, unit))
        .collect();
    let threat = &mut world.sim.threat_state;
    for (holder, held) in &mut threat.table {
        if *holder != charmed && !aside.holders.contains(holder) {
            held.remove(&charmed);
        }
    }
    threat
        .fixated
        .retain(|holder, target| *target != charmed || aside.holders.contains(holder));
    threat.fixated.remove(&charmed);
    threat.suppressed_refs.retain(|&(holder, target)| {
        holder != charmed && (target != charmed || aside.holders.contains(&holder))
    });
    if list.is_empty() {
        threat.table.remove(&charmed);
    } else {
        threat.table.insert(charmed, list);
    }
}

/// Removes a departed or dead unit from every threat list (and its own list).
pub(crate) fn clear_threat_for(world: &mut MapState, unit: ObjectGuid) {
    world.sim.threat_state.table.remove(&unit);
    // A departed or dead unit is off every charmed unit's set-aside list too. Its own set-aside
    // combat data outlives a combat stop during the charm (that stops the fresh one), and goes only
    // with the unit itself.
    for aside in world.sim.threat_state.charm_set_aside.values_mut() {
        aside.list.remove(&unit);
        aside.holders.remove(&unit);
    }
    if world
        .sim
        .map
        .get(unit)
        .is_none_or(|entity| entity.health() == 0)
    {
        world.sim.threat_state.charm_set_aside.remove(&unit);
    }
    for list in world.sim.threat_state.table.values_mut() {
        list.remove(&unit);
    }
    // Drop the unit's victim-side attacker set and remove it as an attacker of everyone else, so
    // a dead/departed unit is neither shown as being-attacked nor as attacking. upstream: the
    // `HostileRefManager` teardown + `Unit::RemoveAllAttackers` / `_removeAttacker` on death.
    world.sim.threat_state.attacked_by.remove(&unit);
    for list in world.sim.threat_state.attacked_by.values_mut() {
        list.remove(&unit);
    }
    world.sim.threat_state.suppressed.remove(&unit);
    // Both directions: the departing unit's own suppressions, and everyone's suppression OF it.
    world
        .sim
        .threat_state
        .suppressed_refs
        .retain(|&(holder, target)| holder != unit && target != unit);
    // A dead or departed unit is not feigning: upstream sheds the aura on death
    // (`RemoveAllAurasOnDeath`), which clears `UNIT_STAT_FEIGN_DEATH` with it.
    world.sim.threat_state.feigning.remove(&unit);
    // A fixation lives on a threat reference: it goes with the holder's list and with the
    // target's reference. upstream: `SelectHostileTarget`'s evade arm `FixateTarget(nullptr)`
    // and the reference's own removal.
    world.sim.threat_state.fixated.remove(&unit);
    world
        .sim
        .threat_state
        .fixated
        .retain(|_, target| *target != unit);
    // Drop any pending Fade restore keyed by this unit (its threat is gone anyway).
    world.sim.threat_state.fade.remove(&unit);
    // Scripted combat toggles never outlive the fight (death / evade / despawn all route here).
    world.sim.combat_ai.set_scripted(unit, false);
    world.sim.combat_ai.set_melee_disabled(unit, false);
    world.sim.combat_ai.set_movement_disabled(unit, false);
    // So is a critter's panic: the generator a leaving combat replaces ends it.
    // upstream: `PanicMovementGenerator::Finalize` → `CreatureAI::TimedFleeingEnded`
    if world.sim.assistance.critter_fleeing.remove(&unit) {
        world.sim.assistance.panic_until.remove(&unit);
        super::motion_state::stop_flee_motion(world, unit);
        world.refresh_cc_state(unit);
    }
    // And so is the "already shouted for help this fight" latch: upstream clears it in
    // `Unit::CombatStop`, which is the teardown this function is the port's funnel for (the port's
    // own `combat_stop_with` routes through here, as do death, evade and despawn). Leaving it set
    // would arm the NEXT pull's first trigger, making the creature call assistance one step early
    // and then never again.
    // upstream: classic/src/game/Entities/Unit.cpp `Unit::CombatStop` —
    // `((Creature*)this)->SetNoCallAssistance(false);` (:6374)
    world.sim.assistance.already_called.remove(&unit);
    // A `combatOnly` AI immobilize auto-clears when the creature leaves combat; a permanent one
    // persists (it is reset on (re)spawn in `init_creature_ai`).
    // upstream: `UnitAI::m_combatOnlyRoot`.
    if world.sim.combat_ai.set_only_rooted(unit, false) {
        world.sim.ai_rooted.remove(&unit);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use shared::{HighGuid, ObjectGuid};
    use tokio::time::Instant;

    use super::{
        ThreatCandidate, add_threat, apply_spell_threat, modify_all_threat_percent,
        select_threat_targets, select_victim, taunt_states,
    };
    use crate::auras::ActiveAura;
    use crate::spells;
    use crate::world::CombatState;
    use crate::world::harness::TestMap;

    /// A creature swinging at `target`, as `begin_attack` leaves it.
    fn fighting(target: ObjectGuid) -> CombatState {
        let now = Instant::now();
        CombatState {
            target,
            next_swing_at: now,
            leash: None,
            fleeing_until: None,
            flee_help: None,
            hold_range: None,
            next_offhand_at: None,
            entered_at: now,
        }
    }

    fn player(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Player, counter)
    }

    /// An aura carrying `kind` as its only modifier, cast by `caster`.
    fn aura(spell: u32, caster: ObjectGuid, kind: u32) -> ActiveAura {
        ActiveAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            spell,
            caster,
            cast_item: None,
            caster_level: 60,
            slot: 0,
            expires_at: None,
            periodic: Vec::new(),
            tick_clocks: Vec::new(),
            applied_at: std::time::Instant::now(),
            next_heartbeat_at: std::time::Instant::now(),
            modifiers: vec![(kind, 0, 0)],
            damage_done_unrestricted: false,
            interrupt_flags: 0,
            charges: 0,
            stacks: 1,
            triggered_by: None,
            diminish_group: crate::spells::DiminishingGroup::None,
            max_duration: None,
            magnet_used: false,
        }
    }

    /// Aura 11 alone taunts — Challenging Shout (1161), Challenging Roar (5209) and every Mocking
    /// Blow rank carry no `SPELL_EFFECT_ATTACK_ME`, so the aura is their whole taunt. States run
    /// upward in aura order and a non-taunt aura contributes nothing.
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatManager::TauntUpdate`
    #[test]
    fn taunt_states_number_the_taunters_in_aura_order() {
        /// `SPELL_AURA_MOD_STUN` — a non-taunt aura on the same creature.
        const MOD_STUN: u32 = 12;
        let warrior = player(1);
        let druid = player(2);
        let mage = player(3);
        let states = taunt_states(&[
            // Challenging Shout, then a stun that must not consume a state, then Challenging Roar.
            aura(1161, warrior, 11),
            aura(853, mage, MOD_STUN),
            aura(5209, druid, 11),
        ]);
        assert_eq!(states.get(&warrior).copied(), Some(1));
        assert_eq!(states.get(&druid).copied(), Some(2));
        assert_eq!(states.get(&mage).copied(), None, "a stun is not a taunt");
        // A caster that taunts twice keeps only its latest, highest state (the map overwrites).
        let repeat = taunt_states(&[
            aura(694, warrior, 11),
            aura(1161, druid, 11),
            aura(5209, warrior, 11),
        ]);
        assert_eq!(repeat.get(&warrior).copied(), Some(3));
        assert_eq!(repeat.get(&druid).copied(), Some(2));
    }

    /// A taunt outranks raw threat: Mocking Blow's aura-11 holder attacks its taunter even while a
    /// mage sits far above it on the threat list, and stops the moment the taunt lapses.
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatContainer::selectNextVictim`
    /// (`currentRef->GetTauntState() > currentVictim->GetTauntState()`)
    #[test]
    fn a_taunt_outranks_threat() {
        let warrior = player(1);
        let mage = player(2);
        // The mage holds the list by a mile and is the current victim.
        let victim = ThreatCandidate {
            guid: mage,
            threat: 1000.0,
            is_player: true,
            in_melee: true,
            taunt: 0,
            suppressed: false,
        };
        let taunter = ThreatCandidate {
            guid: warrior,
            threat: 100.0,
            is_player: true,
            in_melee: true,
            taunt: 1,
            suppressed: false,
        };
        assert_eq!(
            select_victim([taunter].into_iter(), victim),
            Some(warrior),
            "a taunted creature must switch to its taunter regardless of threat"
        );
        // Without the taunt the mage keeps aggro on threat alone.
        assert_eq!(
            select_victim(
                [ThreatCandidate {
                    taunt: 0,
                    suppressed: false,
                    ..taunter
                }]
                .into_iter(),
                victim
            ),
            None,
            "with no taunt in force the 110% ratio keeps the highest-threat victim"
        );
    }

    /// While a taunt holds, nothing untaunted can take the victim slot — not even a player
    /// candidate against a non-player victim, which normally bypasses the ratio outright.
    /// upstream: `ThreatContainer::update` sorts on `GetTauntState()` **before** the player and
    /// threat keys, so `selectNextVictim` reaches the taunted reference first.
    #[test]
    fn a_taunted_victim_cannot_be_displaced() {
        let pet = player(1);
        let mage = player(2);
        let victim = ThreatCandidate {
            guid: pet,
            threat: 10.0,
            is_player: false,
            in_melee: true,
            taunt: 1,
            suppressed: false,
        };
        let contender = ThreatCandidate {
            guid: mage,
            threat: 9999.0,
            is_player: true,
            in_melee: true,
            taunt: 0,
            suppressed: false,
        };
        assert_eq!(
            select_victim([contender].into_iter(), victim),
            None,
            "an untaunted candidate must not displace a taunted victim"
        );
    }

    /// The player-priority branch is reachable only from ABOVE the current victim in the sorted
    /// list, which for a creature-owned list means strictly higher threat.
    ///
    /// `selectNextVictim` walks `iThreatList` in sort order and `break`s the moment it reaches
    /// `currentVictim` (`ThreatManager.cpp:353-362`), so the player test at `:371-375` only ever
    /// sees references that sort above it. `ThreatContainer::update` (`:288-322`) enables the
    /// player-first sort key **only when the list OWNER is a player** (`isPlayer`), and this port's
    /// threat table never stores a player as a holder — so for every list this function serves the
    /// key below taunt is `(hostileState, threat)`. A 10-threat player therefore sorts BELOW a
    /// 1000-threat pet and never reaches the branch.
    ///
    /// This is the same reasoning the taunt arm already applies ("a reference with a LOWER taunt
    /// state sorts below the current victim and can never displace it"), just for the next key down.
    ///
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatContainer::selectNextVictim`
    /// (:371-375) over `ThreatContainer::update` (:288-322)
    #[test]
    fn a_low_threat_player_does_not_steal_a_mob_from_a_high_threat_pet() {
        let pet = player(1);
        let mage = player(2);
        let victim = ThreatCandidate {
            guid: pet,
            threat: 1000.0,
            is_player: false,
            in_melee: true,
            taunt: 0,
            suppressed: false,
        };
        let contender = ThreatCandidate {
            guid: mage,
            threat: 10.0,
            is_player: true,
            in_melee: true,
            taunt: 0,
            suppressed: false,
        };
        assert_eq!(
            select_victim([contender].into_iter(), victim),
            None,
            "a player below the current victim's threat never reaches the player branch"
        );

        // The control arm: raise the same player above the pet and the branch DOES fire, bypassing
        // the 110%/130% ratio a non-player would have to clear. 1001 beats 1000 but is far short of
        // the 1100 the melee ratio would demand, so this proves the branch is still live.
        let ahead = ThreatCandidate {
            threat: 1001.0,
            ..contender
        };
        assert_eq!(
            select_victim([ahead].into_iter(), victim),
            Some(mage),
            "once above, a player bypasses the ratio entirely"
        );
    }

    /// Two taunts in flight: the most recently applied one wins, because upstream numbers the
    /// states `STATE_TAUNTED + i` walking the holder's aura list in application order and sorts
    /// them descending. upstream: `ThreatManager::TauntUpdate`
    #[test]
    fn the_latest_taunt_wins() {
        let first = player(9);
        let second = player(3);
        let victim = ThreatCandidate {
            guid: player(2),
            threat: 500.0,
            is_player: true,
            in_melee: true,
            taunt: 0,
            suppressed: false,
        };
        let candidates = [
            ThreatCandidate {
                guid: first,
                threat: 400.0,
                is_player: true,
                in_melee: true,
                taunt: 1,
                suppressed: false,
            },
            ThreatCandidate {
                guid: second,
                threat: 1.0,
                is_player: true,
                in_melee: true,
                taunt: 2,
                suppressed: false,
            },
        ];
        assert_eq!(
            select_victim(candidates.into_iter(), victim),
            Some(second),
            "the highest taunt state — the most recent taunter — wins"
        );
    }

    /// A fixated target holds `STATE_FIXATED`, the top taunt state: the creature turns to it over
    /// a far higher threat, and death of the target releases it. upstream: ThreatManager.cpp
    /// `ThreatManager::FixateTarget` + ThreatManager.h `STATE_FIXATED = UINT32_MAX`.
    #[tokio::test]
    async fn a_fixated_target_outranks_any_threat() {
        let mut fixture = TestMap::new();
        let holder = fixture.spawn_creature(|_| {});
        let tank = fixture.spawn_player(|_| {});
        let feeder = fixture.spawn_player(|_| {});
        let now = Instant::now();
        fixture.map().begin_attack(holder, tank, now);
        add_threat(fixture.map(), holder, tank, 500.0, now);
        add_threat(fixture.map(), holder, feeder, 1.0, now);
        fixture
            .map()
            .sim
            .threat_state
            .fixated
            .insert(holder, feeder);

        select_threat_targets(fixture.map(), now);

        assert_eq!(
            fixture.map().sim.melee.state.get(&holder).map(|s| s.target),
            Some(feeder),
            "the fixated target wins over 500 threat"
        );
        super::clear_threat_for(fixture.map(), feeder);
        assert!(!fixture.map().sim.threat_state.fixated.contains_key(&holder));
    }

    /// A threat-driven victim switch is `AI()->AttackStart(target)` → `Unit::Attack`: the creature
    /// leaves its old victim's attacker set and joins the new one's, rather than only re-pointing
    /// its swing and leaving the old victim believing it is still being attacked.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SelectHostileTarget` (:8752-8753) →
    /// `Unit::Attack` (`m_attacking->_removeAttacker(this)`, `victim->_addAttacker(this)`)
    #[tokio::test]
    async fn a_threat_victim_switch_moves_the_attacker_between_attacker_sets() {
        let mut fixture = TestMap::new();
        let mob = fixture.spawn_creature(|_| {});
        let tank = fixture.spawn_player(|_| {});
        let healer = fixture.spawn_player(|_| {});
        let now = Instant::now();
        fixture.map().begin_attack(mob, tank, now);
        add_threat(fixture.map(), mob, tank, 100.0, now);
        add_threat(fixture.map(), mob, healer, 1_000.0, now);

        select_threat_targets(fixture.map(), now);

        let map = fixture.map();
        assert_eq!(
            map.sim.melee.state.get(&mob).map(|state| state.target),
            Some(healer),
            "arrange: the healer out-threats the tank"
        );
        assert!(
            map.sim
                .threat_state
                .attacked_by
                .get(&healer)
                .is_some_and(|set| set.contains_key(&mob)),
            "the new victim lists the mob among its attackers"
        );
        assert!(
            !map.sim
                .threat_state
                .attacked_by
                .get(&tank)
                .is_some_and(|set| set.contains_key(&mob)),
            "and the old victim no longer does"
        );
    }

    /// An NPC hitting another NPC lands on its threat list: upstream's `addThreat` takes any living
    /// `Unit` as the hater — nothing there restricts it to a player or a player-owned unit, so a
    /// guard, an escort NPC or a script-driven add builds real threat on what it fights.
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatManager::addThreat`
    #[tokio::test]
    async fn an_npc_attacker_lands_on_another_npcs_threat_list() {
        let mut fixture = TestMap::new();
        let holder = fixture.spawn_creature(|_| {});
        let attacker = fixture.spawn_creature(|_| {});

        add_threat(fixture.map(), holder, attacker, 50.0, Instant::now());

        assert_eq!(
            fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&holder)
                .and_then(|list| list.get(&attacker))
                .copied(),
            Some(50.0),
            "an NPC attacker must accrue threat on the NPC it hits"
        );
    }

    /// A **player's** totem never owns a threat list, so nothing that hits it can make it retarget
    /// — the gate upstream applies to the *holder* before `ThreatManager::addThreat` ever runs. The
    /// refusal is keyed on `UNIT_FLAG_PLAYER_CONTROLLED`, which `EffectSummonTotem` copies from the
    /// caster, and NOT on totem-ness: a totem an NPC dropped never carries the bit and does keep a
    /// list. 32 creature templates summon a totem, across 227 world spawns.
    ///
    /// The **slot-less** totem is the third case and the one the slot-occupancy reading of
    /// `IsTotem()` lost: a player plants an Alterac Valley Battle Standard through spell effect 74
    /// (`TOTEM_SLOT_NONE`), so it never enters the four-slot array, yet upstream's `new Totem` and
    /// its flag copy are both outside `if (slot < MAX_TOTEM_SLOT)`. It is a totem and it is refused
    /// a list, exactly as the fire-slot one is.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::AddThreat` → `Unit::CanHaveThreatList`
    /// (`:8941`, `creature->IsTotem() && HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_PLAYER_CONTROLLED)`)
    /// over classic/src/game/Entities/Creature.h `Creature::IsTotem` (:622)
    #[tokio::test]
    async fn only_a_player_controlled_totem_is_refused_a_threat_list() {
        let mut fixture = TestMap::new();
        let shaman = fixture.spawn_player(|_| {});
        let caster = fixture.spawn_creature(|_| {});
        let attacker = fixture.spawn_creature(|_| {});
        // A shaman's totem: summoned by a player, so it inherits UNIT_FLAG_PLAYER_CONTROLLED.
        let player_totem = fixture.spawn_creature(|creature| {
            creature.unit_flags |= crate::entities::UNIT_FLAG_PLAYER_CONTROLLED;
        });
        // The same player's Battle Standard: same flag, but no totem slot at all.
        let slotless_totem = fixture.spawn_creature(|creature| {
            creature.unit_flags |= crate::entities::UNIT_FLAG_PLAYER_CONTROLLED;
        });
        // An NPC's totem: the caster has no such flag, so neither does the totem.
        let npc_totem = fixture.spawn_creature(|_| {});
        {
            let map = fixture.map();
            // The owner table is the totem identity; the slot table only records occupancy, and the
            // Battle Standard occupies none.
            map.sim.totem_owner.insert(player_totem, shaman);
            map.sim.totem_owner.insert(slotless_totem, shaman);
            map.sim.totem_owner.insert(npc_totem, caster);
            map.sim.totem_slots.insert((shaman, 0), player_totem);
            map.sim.totem_slots.insert((caster, 0), npc_totem);
        }

        add_threat(fixture.map(), player_totem, attacker, 50.0, Instant::now());
        add_threat(
            fixture.map(),
            slotless_totem,
            attacker,
            50.0,
            Instant::now(),
        );
        add_threat(fixture.map(), npc_totem, attacker, 50.0, Instant::now());

        assert!(
            !fixture
                .map()
                .sim
                .threat_state
                .table
                .contains_key(&player_totem),
            "a player's totem cannot own a threat list"
        );
        assert!(
            !fixture
                .map()
                .sim
                .threat_state
                .table
                .contains_key(&slotless_totem),
            "a TOTEM_SLOT_NONE totem is a totem too, and is refused a list just the same"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&npc_totem)
                .and_then(|list| list.get(&attacker))
                .copied(),
            Some(50.0),
            "an NPC-summoned totem is a plain creature and does keep one"
        );
    }

    /// A **companion** — a Cat, a Prairie Dog Whistle rodent — is a `MINI_PET`, so it falls to the
    /// blanket refusal at the end of upstream's pet arm and never owns a threat list. It is
    /// identified by what the summon site recorded, not by creature type: not one of classic's 92
    /// companion entries is `CREATURE_TYPE_CRITTER`, so a type probe would have refused nothing (and
    /// `GetMiniPet` would answer nothing, so the client's unsummon toggle could never find it).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CanHaveThreatList` (the pet arm) +
    /// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonCritter` (`new Pet(MINI_PET)`)
    #[tokio::test]
    async fn a_companion_is_a_mini_pet_and_holds_no_threat_list() {
        let mut fixture = TestMap::new();
        let owner = fixture.spawn_player(|_| {});
        let attacker = fixture.spawn_creature(|_| {});
        // A companion and a guardian, both owner-linked summons of the same player, and — as in the
        // live data — neither is creature type CRITTER.
        let companion = fixture.spawn_creature(|_| {});
        let guardian = fixture.spawn_creature(|_| {});
        {
            let map = fixture.map();
            map.sim.guardian_owner.insert(companion, owner);
            map.sim.guardian_owner.insert(guardian, owner);
            map.sim
                .summons
                .guardians
                .insert(owner, vec![companion, guardian]);
            map.sim.summons.companions.insert(owner, companion);
        }

        add_threat(fixture.map(), companion, attacker, 50.0, Instant::now());
        add_threat(fixture.map(), guardian, attacker, 50.0, Instant::now());

        assert!(
            !fixture
                .map()
                .sim
                .threat_state
                .table
                .contains_key(&companion),
            "a MINI_PET companion cannot own a threat list"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&guardian)
                .and_then(|list| list.get(&attacker))
                .copied(),
            Some(50.0),
            "…but its guardian stablemate still does"
        );
    }

    /// A guardian — a warlock's Infernal, a shaman's elemental — DOES own a threat list. Upstream's
    /// pet arm returns `true` for a `GUARDIAN_PET` (2) *before* the blanket refusal that covers a
    /// `SUMMON_PET` (0), a `HUNTER_PET` (1) and a `MINI_PET` (3), so a guardian picks its own victim
    /// off its own list exactly as an ownerless mob does.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CanHaveThreatList`
    /// (`pet->getPetType() == GUARDIAN_PET` → `return true`)
    #[tokio::test]
    async fn a_guardian_holds_a_threat_list() {
        let mut fixture = TestMap::new();
        let warlock = fixture.spawn_player(|_| {});
        let infernal = fixture.spawn_creature(|_| {});
        let attacker = fixture.spawn_creature(|_| {});
        fixture.map().sim.guardian_owner.insert(infernal, warlock);

        add_threat(fixture.map(), infernal, attacker, 50.0, Instant::now());

        assert_eq!(
            fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&infernal)
                .and_then(|list| list.get(&attacker))
                .copied(),
            Some(50.0),
            "a GUARDIAN_PET owns a threat list"
        );
    }

    /// A wild critter owns a threat list too: `CanHaveThreatList` never looks at the creature type,
    /// so a rabbit is a plain creature there — alive, no totem, no pet, no player charmer → `true`.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CanHaveThreatList` (no critter arm)
    #[tokio::test]
    async fn a_wild_critter_holds_a_threat_list() {
        /// `CREATURE_TYPE_CRITTER`. upstream: classic/src/game/Entities/Creature.h.
        const CREATURE_TYPE_CRITTER: u8 = 8;
        let mut fixture = TestMap::new();
        let rabbit = fixture.spawn_creature(|creature| {
            creature.creature_type = CREATURE_TYPE_CRITTER;
        });
        let attacker = fixture.spawn_creature(|_| {});

        add_threat(fixture.map(), rabbit, attacker, 50.0, Instant::now());

        assert_eq!(
            fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&rabbit)
                .and_then(|list| list.get(&attacker))
                .copied(),
            Some(50.0),
            "upstream's predicate has no critter arm"
        );
    }

    /// A Game Master generates no threat at all: `addThreat` refuses a player hater in GM mode
    /// before any hostile reference is created, so nothing a GM does can pull a mob. A player with
    /// GM mode off is the control.
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatManager::addThreat`
    /// (`victim->GetTypeId() == TYPEID_PLAYER && ((Player*)victim)->IsGameMaster()`)
    #[tokio::test]
    async fn a_gamemaster_generates_no_threat() {
        let mut fixture = TestMap::new();
        let mob = fixture.spawn_creature(|_| {});
        let gamemaster = fixture.spawn_player(|_| {});
        let mortal = fixture.spawn_player(|_| {});
        fixture.map().sim.gm.mode.insert(gamemaster);

        add_threat(fixture.map(), mob, gamemaster, 50.0, Instant::now());
        add_threat(fixture.map(), mob, mortal, 10.0, Instant::now());

        let list = fixture.map().sim.threat_state.table.get(&mob).cloned();
        assert_eq!(
            list.as_ref()
                .and_then(|list| list.get(&gamemaster))
                .copied(),
            None,
            "a GM holds no hostile reference"
        );
        assert_eq!(
            list.as_ref().and_then(|list| list.get(&mortal)).copied(),
            Some(10.0),
            "a player who is not in GM mode still builds threat"
        );
    }

    /// A player-controlled pet — a hunter beast, a warlock minion, a charmed creature — never owns
    /// a threat list, so a mob hitting one can never re-pick its victim out from under the owner.
    /// This is upstream's blanket pet refusal, the arm the `GUARDIAN_PET` exception sits in front
    /// of; widening the guardian case must not widen this one.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CanHaveThreatList`
    /// (`creature->IsPet() && HasFlag(UNIT_FLAG_PLAYER_CONTROLLED)` → `return false`)
    #[tokio::test]
    async fn a_player_controlled_pet_never_holds_a_threat_list() {
        let mut fixture = TestMap::new();
        let warlock = fixture.spawn_player(|_| {});
        let imp = fixture.spawn_creature(|_| {});
        let attacker = fixture.spawn_creature(|_| {});
        let now = Instant::now();
        fixture.map().sim.controlled.insert(
            imp,
            crate::pets::Controlled {
                owner: warlock,
                command: crate::pets::COMMAND_FOLLOW,
                react: crate::pets::REACT_DEFENSIVE,
                spells: Vec::new(),
                autocast: Vec::new(),
                teach: Vec::new(),
                spells_disabled_until: now,
                next_follow_at: now,
                next_happiness_at: now,
                next_loyalty_at: now,
                next_focus_at: now,
                last_attack_command_at: None,
                stay_pos: None,
                mode_flags: crate::pets::mode::DEFAULT,
                name_timestamp: 0,
                aspect: crate::pets::Aspect::SummonPet(crate::pets::SummonPet {
                    pet_number: 1,
                    name: "Imp".to_owned(),
                    level: 10,
                    created_by_spell: 688,
                }),
            },
        );

        add_threat(fixture.map(), imp, attacker, 50.0, Instant::now());

        assert!(
            !fixture.map().sim.threat_state.table.contains_key(&imp),
            "a player-controlled pet cannot own a threat list"
        );
    }

    /// A creature holding a player victim switches to the NPC that out-threats it: upstream's
    /// victim selection walks every reference, not just the player-controlled ones.
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatContainer::selectNextVictim`
    #[tokio::test]
    async fn a_creature_switches_to_a_higher_threat_npc_victim() {
        let mut fixture = TestMap::new();
        let mob = fixture.spawn_creature(|_| {});
        let guard = fixture.spawn_creature(|_| {});
        let player = fixture.spawn_player(|_| {});
        let map = fixture.map();
        map.sim.melee.state.insert(mob, fighting(player));
        let list = map.sim.threat_state.table.entry(mob).or_default();
        list.insert(player, 100.0);
        list.insert(guard, 1_000.0);

        select_threat_targets(map, Instant::now());

        assert_eq!(
            map.sim.melee.state.get(&mob).map(|state| state.target),
            Some(guard),
            "the NPC holding ten times the threat must take the victim slot"
        );
    }

    /// A dead attacker adds nothing: upstream returns before any reference is created when either
    /// side of the pair is dead.
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatManager::addThreat`
    /// (`!victim->IsAlive() || !getOwner()->IsAlive()`)
    #[tokio::test]
    async fn a_dead_attacker_adds_no_threat() {
        let mut fixture = TestMap::new();
        let holder = fixture.spawn_creature(|_| {});
        let corpse = fixture.spawn_creature(|creature| creature.health = 0);

        add_threat(fixture.map(), holder, corpse, 50.0, Instant::now());

        assert!(
            !fixture.map().sim.threat_state.table.contains_key(&holder),
            "a dead attacker holds no hostile reference"
        );
    }

    /// `SPELL_AURA_MOD_CRITICAL_THREAT` (183) multiplies a CRITICAL spell hit's threat by
    /// `(100 + amount) / 100`, read off the unit generating the threat and masked by the damage
    /// school. It is a MULTIPLIER, not one more additive percent, and it rides no `spell_threat`
    /// row — `GetSpellThreatMultiplier` returns 1.0 for a spell with no row, so the crit arm still
    /// fires there. The arm sits inside `if (threatSpell)`, so a white-swing crit is unaffected.
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatCalcHelper::CalcThreat` (:46-53)
    /// → classic/src/game/Entities/Unit.cpp `Unit::GetTotalAuraMultiplierByMiscMask` (:4572-4587)
    #[tokio::test]
    async fn a_critical_hit_multiplies_its_spell_threat_by_aura_183() {
        /// `SPELL_AURA_MOD_CRITICAL_THREAT`. upstream: SpellAuraDefines.h:318
        const AURA_MOD_CRITICAL_THREAT: u32 = 183;
        /// `SPELL_EFFECT_APPLY_AURA`. upstream: classic/src/game/Spells/SpellDefines.h
        const EFFECT_APPLY_AURA: i32 = 6;
        /// `SPELL_SCHOOL_MASK_NORMAL` — the physical school bit the damaging spell below carries.
        const PHYSICAL_MASK: i32 = 1;
        /// The threat-boosting talent, and the spell whose crit it boosts.
        const DEFIANCE: u32 = 12303;
        const SHIELD_SLAM: u32 = 23922;

        // Arrange — a +100% critical-threat aura on the attacker (factor 2.0), and a damaging
        // physical spell that carries no `spell_threat` row at all.
        let mut talent = spells::SpellTemplate::test_zeroed();
        talent.id = DEFIANCE;
        talent.effect[0] = EFFECT_APPLY_AURA;
        talent.apply_aura[0] = AURA_MOD_CRITICAL_THREAT;
        talent.misc_value[0] = PHYSICAL_MASK;
        talent.base_points[0] = 100;
        let mut ability = spells::SpellTemplate::test_zeroed();
        ability.id = SHIELD_SLAM;
        let mut fixture = TestMap::new().with_spells([talent, ability]);
        let warrior = fixture.spawn_player(|_| {});
        let mob = fixture.spawn_creature(|_| {});
        crate::world::aura_state::add_aura(fixture.map(), warrior, DEFIANCE);

        // Act — a 500-damage crit. `apply_damage` already banked the 1:1 base, so what this adds
        // is the delta that brings the total to `damage × multiplier × crit_factor`.
        apply_spell_threat(
            fixture.map(),
            mob,
            warrior,
            SHIELD_SLAM,
            500,
            true,
            Instant::now(),
        );

        let threat = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&mob)
                .and_then(|list| list.get(&warrior))
                .copied()
                .unwrap_or(0.0)
        };
        // 500 × 1.0 × 2.0 = 1000 total, of which 500 was the base: the delta is 500.
        assert!(
            (threat(&mut fixture) - 500.0).abs() < f32::EPSILON,
            "a doubled-crit-threat warrior adds the crit delta, got {}",
            threat(&mut fixture)
        );

        // …and a non-crit of the same size adds nothing on top of the 1:1 base.
        let mut plain = TestMap::new().with_spells([
            {
                let mut talent = spells::SpellTemplate::test_zeroed();
                talent.id = DEFIANCE;
                talent.effect[0] = EFFECT_APPLY_AURA;
                talent.apply_aura[0] = AURA_MOD_CRITICAL_THREAT;
                talent.misc_value[0] = PHYSICAL_MASK;
                talent.base_points[0] = 100;
                talent
            },
            {
                let mut ability = spells::SpellTemplate::test_zeroed();
                ability.id = SHIELD_SLAM;
                ability
            },
        ]);
        let warrior = plain.spawn_player(|_| {});
        let mob = plain.spawn_creature(|_| {});
        crate::world::aura_state::add_aura(plain.map(), warrior, DEFIANCE);
        apply_spell_threat(
            plain.map(),
            mob,
            warrior,
            SHIELD_SLAM,
            500,
            false,
            Instant::now(),
        );
        assert!(
            !plain.map().sim.threat_state.table.contains_key(&mob),
            "without a crit and without a spell_threat row there is no extra threat"
        );
    }

    /// `mage`'s threat on `mob`'s list.
    fn threat_on(fixture: &mut TestMap, mob: ObjectGuid, caster: ObjectGuid) -> f32 {
        fixture
            .map()
            .sim
            .threat_state
            .table
            .get(&mob)
            .and_then(|list| list.get(&caster))
            .copied()
            .unwrap_or(0.0)
    }

    fn threat_row(flat: i32, ap_bonus: f32, inverse_effect_mask: u32) -> spells::ThreatMod {
        spells::ThreatMod {
            flat,
            multiplier: 1.0,
            ap_bonus,
            inverse_effect_mask,
        }
    }

    /// A harmful cast's `spell_threat` flat threat is divided by EVERY unique target of the cast —
    /// missed, resisted and immune ones included — and only then are the misses skipped. With four
    /// targets in an `AoE` and one of them immune, each of the three struck targets gets `40 / 4`,
    /// not `40 / 3`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::HandleThreatSpells` (:4524-4530 —
    /// `if (!positive) threat /= m_UniqueTargetInfo.size();` then
    /// `if (ihit->missCondition != SPELL_MISS_NONE) continue;`)
    #[tokio::test]
    async fn harmful_flat_spell_threat_is_divided_by_every_target_not_only_the_struck() {
        /// `SPELL_AURA_SCHOOL_IMMUNITY`.
        const SCHOOL_IMMUNITY: u32 = 39;
        /// `SpellRadius.dbc` row 22 — 200 yards.
        const RADIUS_INDEX: u32 = 22;
        const AOE: u32 = 90_100;
        const IMMUNE: u32 = 90_101;

        // An instant arcane AoE around the caster: no hit roll (DmgClass NONE), no crit.
        let mut aoe = spells::SpellTemplate::test_zeroed();
        aoe.id = AOE;
        aoe.effect = [2, 0, 0];
        aoe.school = 6;
        aoe.base_points = [9, 0, 0];
        aoe.implicit_target_a = [22, 0, 0];
        aoe.implicit_target_b = [15, 0, 0];
        aoe.radius_index = [RADIUS_INDEX, 0, 0];
        aoe.attributes_ex2 = spells::SPELL_ATTR_EX2_CANT_CRIT;
        let mut immunity = spells::SpellTemplate::test_zeroed();
        immunity.id = IMMUNE;
        immunity.apply_aura = [SCHOOL_IMMUNITY, 0, 0];
        immunity.misc_value = [127, 0, 0];

        let mut store = spells::SpellStore::from_templates([aoe.clone(), immunity.clone()]);
        store.insert_threat_mod(AOE, threat_row(40, 0.0, 0));
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.spell_radii
                .rows
                .push(wow_dbc::vanilla_tables::spell_radius::SpellRadiusRow {
                    id: wow_dbc::vanilla_tables::spell_radius::SpellRadiusKey::new(RADIUS_INDEX),
                    radius: 200.0,
                    radius_per_level: 0.0,
                    radius_max: 200.0,
                });
        });
        fixture.map().sim.spell_store = std::sync::Arc::new(store);
        let mage = fixture.spawn_player(|player| player.class = 8);
        let mobs: Vec<ObjectGuid> = (0..4_u8)
            .map(|i| {
                fixture.spawn_creature(|creature| {
                    creature.faction = 21;
                    creature.max_health = 10_000;
                    creature.health = 10_000;
                    creature.position.x = 5.0 + f32::from(i);
                })
            })
            .collect();
        let immune = *mobs.last().expect("four mobs");
        fixture.map().sim.aura.book.apply_passive(
            immune,
            &immunity,
            [(SCHOOL_IMMUNITY, 1), (0, 0), (0, 0)],
            Instant::now().into(),
            None,
            None,
        );

        crate::world::cast_state::execute_cast(fixture.map(), mage, AOE, mage, 0, None, None, true);

        // Threat minus the 1:1 damage threat is the flat share.
        for &mob in mobs.iter().take(3) {
            let health = fixture
                .map()
                .sim
                .map
                .get(mob)
                .map_or(0, crate::Entity::health);
            let threat = threat_on(&mut fixture, mob, mage);
            assert!(health < 10_000, "the AoE struck mob {mob:?}");
            #[expect(clippy::cast_precision_loss, reason = "small test values")]
            let flat_share = threat - (10_000 - health) as f32;
            assert!(
                (flat_share - 10.0).abs() < 0.01,
                "each struck target takes 40 / 4 = 10 flat threat, got {flat_share}"
            );
        }
    }

    /// A row whose spell is part negative, part positive draws no cast threat ("not clearly
    /// positive or negative"); a row whose effect sits in its inverse mask draws none on that
    /// target; a ranged-class spell scales its `ap_bonus` by RANGED attack power, not melee.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::HandleThreatSpells` (:4501-4521, :4536)
    /// over classic/src/game/Spells/SpellMgr.cpp `GetWeaponAttackType`
    #[tokio::test]
    async fn cast_threat_aborts_on_mixed_signs_honours_the_inverse_mask_and_reads_ranged_ap() {
        const MIXED: u32 = 90_200;
        const MASKED: u32 = 90_201;
        const RANGED: u32 = 90_202;
        // Effect 0 a damage nuke at an enemy, effect 1 a heal on a friend.
        let mut mixed = spells::SpellTemplate::test_zeroed();
        mixed.id = MIXED;
        mixed.effect = [2, 10, 0];
        mixed.implicit_target_a = [6, 21, 0];
        let mut masked = spells::SpellTemplate::test_zeroed();
        masked.id = MASKED;
        masked.effect = [2, 0, 0];
        masked.implicit_target_a = [6, 0, 0];
        let mut ranged = spells::SpellTemplate::test_zeroed();
        ranged.id = RANGED;
        ranged.effect = [2, 0, 0];
        ranged.implicit_target_a = [6, 0, 0];
        ranged.dmg_class = spells::DAMAGE_CLASS_RANGED;
        let mut store =
            spells::SpellStore::from_templates([mixed.clone(), masked.clone(), ranged.clone()]);
        store.insert_threat_mod(MIXED, threat_row(50, 0.0, 0));
        store.insert_threat_mod(MASKED, threat_row(50, 0.0, 0b001));
        store.insert_threat_mod(RANGED, threat_row(0, 1.0, 0));
        let mut fixture = TestMap::new();
        fixture.map().sim.spell_store = std::sync::Arc::new(store);
        let hunter = fixture.spawn_player(|player| {
            player.class = 3;
            player.level = 60;
        });
        let mob = fixture.spawn_creature(|creature| creature.faction = 21);
        let now = Instant::now();

        super::handle_threat_spells(fixture.map(), hunter, &mixed, &[(mob, 0b011)], 1, now);
        assert!(
            threat_on(&mut fixture, mob, hunter).abs() < f32::EPSILON,
            "a mixed-sign spell adds no cast threat"
        );
        super::handle_threat_spells(fixture.map(), hunter, &masked, &[(mob, 0b001)], 1, now);
        assert!(
            threat_on(&mut fixture, mob, hunter).abs() < f32::EPSILON,
            "an effect inside the inverse mask draws no cast threat"
        );
        let ranged_ap = fixture.map().total_ranged_attack_power(hunter);
        let melee_ap = fixture.map().total_melee_attack_power(hunter);
        assert!(
            (ranged_ap - melee_ap).abs() > 1.0,
            "the fixture's two attack powers differ ({ranged_ap} vs {melee_ap})"
        );
        super::handle_threat_spells(fixture.map(), hunter, &ranged, &[(mob, 0b001)], 1, now);
        assert!(
            (threat_on(&mut fixture, mob, hunter) - ranged_ap).abs() < 0.01,
            "a ranged spell's ap_bonus reads ranged attack power"
        );
    }

    /// A gameobject's spell (a hunter's trap) puts its cast threat on the object's OWNER; an
    /// ownerless object's spell puts it on nobody.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::HandleThreatSpells` (:4497-4499) over
    /// `Spell::GetAffectiveCasterOrOwner` (:7382-7385)
    #[tokio::test]
    async fn a_gameobjects_cast_threat_lands_on_its_owner() {
        const TRAP_SPELL: u32 = 90_210;
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = TRAP_SPELL;
        spell.effect = [2, 0, 0];
        spell.implicit_target_a = [6, 0, 0];
        let mut store = spells::SpellStore::from_templates([spell.clone()]);
        store.insert_threat_mod(TRAP_SPELL, threat_row(40, 0.0, 0));
        let mut fixture = TestMap::new();
        fixture.map().sim.spell_store = std::sync::Arc::new(store);
        let hunter = fixture.spawn_player(|_| {});
        let mob = fixture.spawn_creature(|creature| creature.faction = 21);
        let trap = fixture.spawn_gameobject(|_| {});
        let stray = fixture.spawn_gameobject(|_| {});
        fixture.map().sim.go_summoner.insert(trap, hunter);
        let now = Instant::now();

        super::handle_threat_spells(fixture.map(), stray, &spell, &[(mob, 0b001)], 1, now);
        assert!(
            fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&mob)
                .is_none_or(std::collections::HashMap::is_empty),
            "an ownerless object's spell threatens nobody"
        );
        super::handle_threat_spells(fixture.map(), trap, &spell, &[(mob, 0b001)], 1, now);
        let banked = threat_on(&mut fixture, mob, hunter);
        assert!(
            (banked - 40.0).abs() < 0.01,
            "the trap's 40 cast threat lands on its owner, got {banked}"
        );
    }

    /// A spell applying one aura with a single modifier of `kind`, misc `misc`, amount `amount`.
    fn modifier_spell(id: u32, kind: u32, misc: i32, amount: i32) -> spells::SpellTemplate {
        /// `SPELL_EFFECT_APPLY_AURA`.
        const EFFECT_APPLY_AURA: i32 = 6;
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect[0] = EFFECT_APPLY_AURA;
        spell.apply_aura[0] = kind;
        spell.misc_value[0] = misc;
        spell.base_points[0] = amount;
        spell
    }

    /// `SPELL_AURA_MOD_THREAT` is per SCHOOL and MULTIPLICATIVE: Righteous Fury (holy only, +60%)
    /// leaves a paladin's physical swing at 1:1 and raises only his holy damage, and two
    /// reductions stack as a product — Salvation (−30%, all schools) with Silent Resolve (−20%,
    /// holy/shadow/arcane) leave a holy hit at `0.7 × 0.8 = 0.56`, not the summed `0.5`.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::ApplyTotalThreatModifier` (:8638-8649)
    /// over classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModThreat` (:2840-2843)
    #[tokio::test]
    async fn mod_threat_reads_the_damage_school_and_multiplies() {
        const MOD_THREAT: u32 = 10;
        const RIGHTEOUS_FURY: u32 = 25780;
        const SALVATION: u32 = 1038;
        const SILENT_RESOLVE: u32 = 14787;
        const PHYSICAL_MASK: u32 = 1;
        const HOLY_MASK: u32 = 1 << 1;
        let mut fixture = TestMap::new().with_spells([
            modifier_spell(RIGHTEOUS_FURY, MOD_THREAT, 2, 60),
            modifier_spell(SALVATION, MOD_THREAT, 127, -30),
            modifier_spell(SILENT_RESOLVE, MOD_THREAT, 2 | 32 | 64, -20),
        ]);
        let paladin = fixture.spawn_player(|_| {});
        let priest = fixture.spawn_player(|_| {});
        let mob = fixture.spawn_creature(|creature| {
            creature.max_health = 100_000;
            creature.health = 100_000;
        });
        crate::world::aura_state::add_aura(fixture.map(), paladin, RIGHTEOUS_FURY);
        crate::world::aura_state::add_aura(fixture.map(), priest, SALVATION);
        crate::world::aura_state::add_aura(fixture.map(), priest, SILENT_RESOLVE);
        let now = Instant::now();

        fixture.map().apply_damage(
            mob,
            200,
            paladin,
            crate::world::DamageKind::Direct,
            PHYSICAL_MASK,
            now,
        );
        let physical = threat_on(&mut fixture, mob, paladin);
        assert!(
            (physical - 200.0).abs() < 0.01,
            "a holy-only modifier leaves a physical swing at 1:1, got {physical}"
        );
        fixture.map().apply_damage(
            mob,
            100,
            paladin,
            crate::world::DamageKind::Direct,
            HOLY_MASK,
            now,
        );
        let holy = threat_on(&mut fixture, mob, paladin) - physical;
        assert!(
            (holy - 160.0).abs() < 0.01,
            "Righteous Fury raises holy threat by 60%, got {holy}"
        );

        fixture.map().apply_damage(
            mob,
            100,
            priest,
            crate::world::DamageKind::Direct,
            HOLY_MASK,
            now,
        );
        let stacked = threat_on(&mut fixture, mob, priest);
        assert!(
            (stacked - 56.0).abs() < 0.01,
            "two threat reductions multiply: 100 × 0.7 × 0.8 = 56, got {stacked}"
        );
    }

    /// `SPELLMOD_THREAT` scales the WHOLE threat of the spell it touches, whether or not the spell
    /// has a `spell_threat` row: Shadow Affinity (−25%) leaves a 1000-damage Mind Flay at 750.
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatCalcHelper::CalcThreat` (:46-49,
    /// `modOwner->ApplySpellMod(threatSpell->Id, SPELLMOD_THREAT, threat)`)
    #[tokio::test]
    async fn spellmod_threat_scales_a_spells_whole_damage_threat() {
        /// `SPELL_AURA_ADD_PCT_MODIFIER`.
        const ADD_PCT_MODIFIER: u32 = 108;
        const SHADOW_AFFINITY: u32 = 15320;
        const MIND_FLAY: u32 = 18807;
        const PRIEST_FAMILY: u32 = 6;
        const SHADOW_MASK: u32 = 1 << 5;
        let mut talent = modifier_spell(
            SHADOW_AFFINITY,
            ADD_PCT_MODIFIER,
            i32::try_from(spells::SPELLMOD_THREAT).expect("small op"),
            -25,
        );
        talent.family_name = PRIEST_FAMILY;
        talent.item_type[0] = 0x80;
        let mut flay = spells::SpellTemplate::test_zeroed();
        flay.id = MIND_FLAY;
        flay.school = 5;
        flay.family_name = PRIEST_FAMILY;
        flay.family_flags = 0x80;
        let mut fixture = TestMap::new().with_spells([talent, flay]);
        let priest = fixture.spawn_player(|player| player.class = 5);
        let mob = fixture.spawn_creature(|creature| {
            creature.max_health = 100_000;
            creature.health = 100_000;
        });
        crate::world::aura_state::add_aura(fixture.map(), priest, SHADOW_AFFINITY);
        let now = Instant::now();

        // `apply_damage` banks the 1:1 school half, `apply_spell_threat` the spell half.
        fixture.map().apply_damage(
            mob,
            1000,
            priest,
            crate::world::DamageKind::Dot,
            SHADOW_MASK,
            now,
        );
        apply_spell_threat(fixture.map(), mob, priest, MIND_FLAY, 1000, false, now);

        let threat = threat_on(&mut fixture, mob, priest);
        assert!(
            (threat - 750.0).abs() < 0.01,
            "Shadow Affinity keeps 75% of Mind Flay's threat, got {threat}"
        );
    }

    /// Damage dealt by a `SPELL_ATTR_EX_NO_THREAT` or `SPELL_ATTR_EX4_NO_HARMFUL_THREAT` spell banks
    /// no threat at all, while the same tick from an ordinary spell banks 1:1. And a `NO_THREAT`
    /// threat spell only moves an existing reference: it never opens one.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::HandleDamageDealt` (:1211),
    /// `Unit::AddThreat` (:8655); classic/src/game/Combat/ThreatManager.cpp
    /// `ThreatManager::addThreatDirectly` (`noNew`, :470-477)
    #[tokio::test]
    async fn no_threat_spells_bank_no_damage_threat_and_open_no_reference() {
        const PLAIN: u32 = 9101;
        const NO_THREAT: u32 = 9102;
        const NO_HARMFUL: u32 = 9103;
        let spell = |id: u32, ex: u32, ex4: u32| {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell.attributes_ex = ex;
            spell.attributes_ex4 = ex4;
            spell
        };
        let mut fixture = TestMap::new().with_spells([
            spell(PLAIN, 0, 0),
            spell(NO_THREAT, spells::SPELL_ATTR_EX_NO_THREAT, 0),
            spell(NO_HARMFUL, 0, spells::SPELL_ATTR_EX4_NO_HARMFUL_THREAT),
        ]);
        let warlock = fixture.spawn_player(|_| {});
        let mob = fixture.spawn_creature(|creature| {
            creature.max_health = 100_000;
            creature.health = 100_000;
        });
        let now = Instant::now();

        for silent in [NO_THREAT, NO_HARMFUL] {
            fixture
                .map()
                .tick_periodic_damage(mob, warlock, silent, 100, now);
            let banked = threat_on(&mut fixture, mob, warlock);
            assert!(
                banked.abs() < 0.01,
                "spell {silent}'s damage must bank no threat, got {banked}"
            );
        }
        assert!(
            !fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&mob)
                .is_some_and(|list| list.contains_key(&warlock)),
            "a no-threat spell's damage opens no reference"
        );
        // `noNew`: a NO_THREAT threat spell cannot open the reference either.
        super::add_threat_with(
            fixture.map(),
            mob,
            warlock,
            50.0,
            1,
            Some((NO_THREAT, false)),
            now,
        );
        assert!(
            !fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&mob)
                .is_some_and(|list| list.contains_key(&warlock)),
            "a NO_THREAT threat spell opens no reference"
        );

        fixture
            .map()
            .tick_periodic_damage(mob, warlock, PLAIN, 100, now);
        let plain = threat_on(&mut fixture, mob, warlock);
        assert!(
            (plain - 100.0).abs() < 0.01,
            "an ordinary tick banks 1:1, got {plain}"
        );
        // …and on an existing reference the NO_THREAT threat spell does move it.
        super::add_threat_with(
            fixture.map(),
            mob,
            warlock,
            50.0,
            1,
            Some((NO_THREAT, false)),
            now,
        );
        let moved = threat_on(&mut fixture, mob, warlock);
        assert!(
            (moved - 150.0).abs() < 0.01,
            "an existing reference still takes NO_THREAT threat, got {moved}"
        );
    }

    /// A creature that cannot enter combat — an `IGNORE_COMBAT` spawn — banks no damage threat, and
    /// a healer that cannot enter combat assists no heal threat. A `SPAWN_DEFENSIVE` creature with
    /// the same flag keeps `m_canEnterCombat`.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::HandleDamageDealt` (:1211),
    /// classic/src/game/Combat/HostileRefManager.cpp `HostileRefManager::threatAssist` (:41),
    /// classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::CreatureAI` (:41-44)
    #[tokio::test]
    async fn a_creature_that_cannot_enter_combat_banks_no_threat() {
        const IGNORE_COMBAT: u32 = 0x0200_0000;
        const SPAWN_DEFENSIVE: u32 = 0x0400_0000;
        const HEAL: u32 = 9201;
        let mut heal = spells::SpellTemplate::test_zeroed();
        heal.id = HEAL;
        let mut fixture = TestMap::new().with_spells([heal]);
        let warrior = fixture.spawn_player(|_| {});
        let priest = fixture.spawn_player(|_| {});
        let now = Instant::now();
        let place = |fixture: &mut TestMap, entry: u32, flags: [u32; 4]| {
            let mut creature = crate::entities::Creature::test_dummy();
            creature.entry = entry;
            creature.guid =
                ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, entry, entry);
            creature.max_health = 100_000;
            creature.health = 100_000;
            creature.static_flags = flags;
            creature.capture_entry_defaults();
            let guid = creature.guid;
            fixture.map().place_creature(creature, now);
            guid
        };
        let dummy = place(&mut fixture, 9301, [IGNORE_COMBAT, 0, 0, 0]);
        let defensive = place(&mut fixture, 9302, [IGNORE_COMBAT, SPAWN_DEFENSIVE, 0, 0]);

        fixture.map().apply_damage(
            dummy,
            100,
            warrior,
            crate::world::DamageKind::Direct,
            1,
            now,
        );
        let banked = threat_on(&mut fixture, dummy, warrior);
        assert!(
            banked.abs() < 0.01,
            "an IGNORE_COMBAT creature banks no damage threat, got {banked}"
        );

        fixture.map().apply_damage(
            defensive,
            100,
            warrior,
            crate::world::DamageKind::Direct,
            1,
            now,
        );
        let banked = threat_on(&mut fixture, defensive, warrior);
        assert!(
            (banked - 100.0).abs() < 0.01,
            "SPAWN_DEFENSIVE keeps m_canEnterCombat, got {banked}"
        );

        // A healer that cannot enter combat (a script's `SetCanEnterCombat(false)`) assists no
        // threat onto the lists the healed warrior sits on; once it can, it does.
        fixture.map().sim.cannot_enter_combat.insert(priest);
        super::threat_assist(fixture.map(), warrior, priest, 200.0, HEAL, now);
        let assisted = threat_on(&mut fixture, defensive, priest);
        assert!(
            assisted.abs() < 0.01,
            "a healer that cannot enter combat assists nothing, got {assisted}"
        );
        fixture.map().sim.cannot_enter_combat.remove(&priest);
        super::threat_assist(fixture.map(), warrior, priest, 200.0, HEAL, now);
        let assisted = threat_on(&mut fixture, defensive, priest);
        assert!(
            assisted > 0.0,
            "the same heal assists once the healer can enter combat"
        );
    }

    /// Heal threat goes to every creature whose threat list holds the healed unit — not just the
    /// ones swinging at it — split evenly across them. A `NO_THREAT` heal assists nothing, and a
    /// reference that cannot attack the healer is not a valid one.
    /// upstream: classic/src/game/Combat/HostileRefManager.cpp `HostileRefManager::threatAssist`
    /// (:39-67) via classic/src/game/Spells/Spell.cpp:1249
    #[tokio::test]
    async fn heal_threat_reaches_every_creature_that_hates_the_healed_unit() {
        const HEAL: u32 = 2054;
        const AEGIS_HEAL: u32 = 23781;
        let mut heal = spells::SpellTemplate::test_zeroed();
        heal.id = HEAL;
        heal.school = 1;
        let mut aegis = spells::SpellTemplate::test_zeroed();
        aegis.id = AEGIS_HEAL;
        aegis.school = 1;
        aegis.attributes_ex = spells::SPELL_ATTR_EX_NO_THREAT;
        let mut fixture = TestMap::new().with_spells([heal, aegis]);
        let warrior = fixture.spawn_player(|_| {});
        let mage = fixture.spawn_player(|_| {});
        let priest = fixture.spawn_player(|_| {});
        let mob = fixture.spawn_creature(|creature| creature.faction = 21);
        let healer_npc = fixture.spawn_creature(|creature| creature.faction = 21);
        {
            let map = fixture.map();
            // The mob swings at the warrior, but the mage is on its threat list too.
            map.sim.melee.state.insert(mob, fighting(warrior));
            let list = map.sim.threat_state.table.entry(mob).or_default();
            list.insert(warrior, 1000.0);
            list.insert(mage, 100.0);
        }
        let now = Instant::now();

        super::threat_assist(fixture.map(), mage, priest, 1000.0, HEAL, now);
        let drawn = threat_on(&mut fixture, mob, priest);
        assert!(
            (drawn - 500.0).abs() < 0.01,
            "healing a unit the mob hates but is not hitting draws gain × 0.5, got {drawn}"
        );

        super::threat_assist(fixture.map(), mage, priest, 1000.0, AEGIS_HEAL, now);
        let after_aegis = threat_on(&mut fixture, mob, priest);
        assert!(
            (after_aegis - drawn).abs() < 0.01,
            "a NO_THREAT heal assists nothing, got {after_aegis}"
        );

        // A same-faction NPC healing the warrior: the mob cannot attack it, so it is no valid
        // reference — the gate is `CanAttack`, not whether the healer is a player.
        super::threat_assist(fixture.map(), warrior, healer_npc, 1000.0, HEAL, now);
        assert!(
            threat_on(&mut fixture, mob, healer_npc).abs() < f32::EPSILON,
            "a creature that cannot attack the healer is not a valid reference"
        );
    }

    /// A threat-percent change below `-100` removes the reference — the unit leaves the list — where
    /// exactly `-100` only zeroes it, for the creature-keyed and the script-facing routes and the
    /// whole-list form alike. The Theramore Jaina script's `-101` drops a teleported victim this way.
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatContainer::modifyThreatPercent`
    /// (:250-262) and `ThreatContainer::modifyAllThreatPercent` (:267-283)
    #[tokio::test]
    async fn a_threat_percent_below_minus_hundred_removes_the_reference() {
        let mut fixture = TestMap::new();
        let mob = fixture.spawn_creature(|_| {});
        let rogue = fixture.spawn_player(|_| {});
        let mage = fixture.spawn_player(|_| {});
        let priest = fixture.spawn_player(|_| {});
        fixture.map().sim.threat_state.table.insert(
            mob,
            HashMap::from([(rogue, 1000.0), (mage, 500.0), (priest, 300.0)]),
        );
        let on_list = |fixture: &mut TestMap, who: ObjectGuid| {
            fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&mob)
                .and_then(|list| list.get(&who))
                .copied()
        };

        fixture.map().modify_threat_percent_for(mob, rogue, -101);
        assert_eq!(on_list(&mut fixture, rogue), None, "-101 removes the rogue");
        {
            let mut ctx = crate::world::ScriptCtx {
                task: fixture.map(),
                me: mob,
            };
            ctx.modify_threat_pct(mage, -100);
            ctx.modify_threat_pct_from(mob, priest, -150);
        }
        assert_eq!(on_list(&mut fixture, mage), Some(0.0), "-100 only zeroes");
        assert_eq!(on_list(&mut fixture, priest), None, "-150 removes");

        let mut list = HashMap::from([(rogue, 10.0), (mage, 20.0)]);
        modify_all_threat_percent(&mut list, -100);
        assert_eq!(list.len(), 2, "-100 keeps every reference at zero");
        modify_all_threat_percent(&mut list, -101);
        assert!(list.is_empty(), "-101 empties the list");
    }

    /// A negative `SPELL_EFFECT_THREAT` takes threat away — Feint drops the rogue's standing on the
    /// mob — and the reference is floored at zero rather than going negative.
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectThreat` (:3564-3574) over
    /// classic/src/game/Combat/ThreatManager.cpp `HostileReference::addThreat` (`mod = -iThreat`)
    #[tokio::test]
    async fn a_negative_threat_effect_reduces_threat_and_floors_at_zero() {
        /// `SPELL_EFFECT_THREAT`.
        const EFFECT_THREAT: i32 = 63;
        /// `TARGET_UNIT_ENEMY`.
        const TARGET_UNIT_ENEMY: u32 = 6;
        const FEINT: u32 = 25302;
        let mut feint = spells::SpellTemplate::test_zeroed();
        feint.id = FEINT;
        feint.effect[0] = EFFECT_THREAT;
        feint.implicit_target_a[0] = TARGET_UNIT_ENEMY;
        feint.base_points[0] = -800;
        let mut fixture = TestMap::new().with_spells([feint]);
        let rogue = fixture.spawn_player(|_| {});
        let mob = fixture.spawn_creature(|creature| {
            creature.faction = 21;
            creature.position.x = 2.0;
        });
        let seed = |fixture: &mut TestMap, threat: f32| {
            fixture
                .map()
                .sim
                .threat_state
                .table
                .entry(mob)
                .or_default()
                .insert(rogue, threat);
        };
        seed(&mut fixture, 5000.0);

        crate::world::cast_state::execute_cast(
            fixture.map(),
            rogue,
            FEINT,
            mob,
            0,
            None,
            None,
            true,
        );
        let after = threat_on(&mut fixture, mob, rogue);
        assert!(
            (after - 4200.0).abs() < 0.01,
            "Feint takes 800 threat off 5000, got {after}"
        );

        seed(&mut fixture, 300.0);
        crate::world::cast_state::execute_cast(
            fixture.map(),
            rogue,
            FEINT,
            mob,
            0,
            None,
            None,
            true,
        );
        let floored = threat_on(&mut fixture, mob, rogue);
        assert!(
            floored.abs() < f32::EPSILON,
            "a reduction larger than the threat held stops at zero, got {floored}"
        );
    }
}
