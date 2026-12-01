//! Per-map melee / attack-resolution state, extracted from [`MapState`](super::MapState).
//!
//! The attack-engine state a map tracks — in-progress melee, auto-repeat ranged attacks, the queued
//! on-next-swing spell, the extra-attack (Windfury etc.) machinery with its recursion guard, the
//! weapon-enchant proc context with its no-procs-from-procs guard, the reactive-aura timers, and the
//! last swing-error message — grouped into one owned sub-struct. Pure data grouping; the melee/swing
//! resolution and proc handlers stay on `MapState`. Byte-identical — the fields and their docs move
//! verbatim. Field-grouping is layout-only, so the per-swing combat-resolution reads keep the same
//! access cost (a local world-tick p50/p99 profiling checkpoint is owed on the combat core; it cannot
//! run headless).

use std::collections::{HashMap, HashSet};

use shared::ObjectGuid;
use tokio::time::Instant;

use crate::entities::Position;

/// A map's melee / attack-resolution state.
#[derive(Default)]
pub(crate) struct MeleeState {
    /// In-progress melee, keyed by attacker (both players and creatures appear here). Fast hasher:
    /// probed every AI/melee tick, and std `SipHash` on the guid key showed up hot in an fp
    /// flamegraph (see the entity grid's same `foldhash` switch).
    pub(crate) state: HashMap<ObjectGuid, CombatState, foldhash::fast::RandomState>,
    /// In-progress auto-repeat ranged attacks (Auto Shot / wand Shoot), keyed by the shooter.
    /// upstream: `Unit::m_currentSpells[CURRENT_AUTOREPEAT_SPELL]` + `m_AutoRepeatFirstCast`.
    pub(crate) auto_repeat: HashMap<ObjectGuid, AutoRepeatState, foldhash::fast::RandomState>,
    /// A queued on-next-swing spell (Heroic Strike): replaces the player's next auto-attack.
    pub(crate) next_swing_spell: HashMap<ObjectGuid, QueuedSwing, foldhash::fast::RandomState>,
    /// Outstanding bonus white swings owed to a unit (Windfury, Hand of Justice, Sword
    /// Specialization). `SPELL_EFFECT_ADD_EXTRA_ATTACKS` raises this (capped at 5); the unit's next
    /// melee update replays them. upstream: `Unit::m_extraAttacks` + `Unit::m_extraAttackGuid`.
    pub(crate) extra_attacks: HashMap<ObjectGuid, ExtraAttacks, foldhash::fast::RandomState>,
    /// The unit whose extra-attack swings are replaying right now: its swings cannot proc a
    /// further extra attack through an aura. upstream: `Unit::m_extraAttacksExecuting`.
    pub(crate) extra_attacks_executing: Option<ObjectGuid>,
    /// The worn weapon that launched an in-flight weapon-enchant combat-spell proc: `(caster,
    /// proc spell)` → the weapon's guid. The Flametongue dummy reads it to scale its fire damage by
    /// the weapon's speed. Inserted around the proc cast and removed once it resolves. upstream: the
    /// `Item* m_CastItem` a `CastItemCombatSpell` passes to its proc spell.
    pub(crate) pending_proc_weapon:
        HashMap<(ObjectGuid, u32), ObjectGuid, foldhash::fast::RandomState>,
    /// Set while proc-triggered casts run, so their damage cannot fire procs recursively.
    /// upstream: the proc system's `m_triggeredByAuraSpell` "no procs from procs" gate.
    pub(crate) in_proc: bool,
    /// Current `kill_creature` nesting depth. A killing blow can synchronously re-enter
    /// `kill_creature` — a `SELFKILL_ON_DEATH` link chain (`fire_linking_event(Die)` →
    /// `process_linked_slave` → `kill_creature`), an `ai::action::DIE`, or a script's `deal_damage`
    /// on death dropping a neighbour — with no other shared depth guard. The `kill_creature` wrapper
    /// increments this on entry and decrements on exit; a chain past [`MAX_KILL_DEPTH`] is bailed and
    /// logged rather than allowed to overflow the stack.
    pub(crate) kill_depth: u32,
    /// Creatures currently unwinding an `evade` (running home). A `CREATURE_GROUP_EVADE_TOGETHER`
    /// pack — or a mutual `EVADE_ON_EVADE` creature link — fans each member's evade back through
    /// `group_evade` / `script_group_evade` / `fire_linking_event` into `evade`; because a member
    /// keeps its combat/leash state until `end_attack` runs at the *tail* of `evade`, two
    /// mutually-grouped creatures otherwise ping-pong `evade` ↔ `evade` until the stack overflows.
    /// The `evade` wrapper inserts on entry and removes on exit; a creature already mid-evade is
    /// skipped. upstream: a unit already in `EnterEvadeMode` is not re-entered — its combat state is
    /// already clearing.
    pub(crate) evading: HashSet<ObjectGuid, foldhash::fast::RandomState>,
    /// Creatures whose current victim is unreachable, and when their evade timer fires. Present ⇒
    /// `CombatManager::IsInEvadeMode()`; absent ⇒ not in evade mode, so re-arming is idempotent
    /// exactly as upstream's `if (!IsInEvadeMode()) StartEvadeTimer()` is. Armed at
    /// `now + EVADE_TIMER` (10 s) and dropped the moment the victim becomes reachable again.
    ///
    /// NOT a port of `m_evadeState` (`EVADE_HOME`): the port models the running-home half with
    /// [`evading`](Self::evading) above plus the leash walk, and no reader of this map grants the
    /// damage immunity upstream's `IsInEvadeMode()` carries — recorded as a residual on the finding.
    ///
    /// upstream: classic/src/game/Combat/CombatManager.h `CombatManager::m_evadeTimer`
    /// (`StartEvadeTimer` :46 = 10000 ms, `StopEvade` :47, `IsInEvadeMode` :43)
    pub(crate) evade_timer: HashMap<ObjectGuid, Instant, foldhash::fast::RandomState>,
    /// A creature's combat start position when something other than the engage itself set it —
    /// today `Uncharm`, which makes the charm start a freed creature's combat start. The next
    /// [`LeashState`] is homed here instead of where the creature stands; reaching home (the
    /// evade), death, respawn and despawn forget it.
    ///
    /// upstream: classic/src/game/Entities/Creature.h `Creature::m_combatStartPos`, set by
    /// `Unit::Uncharm` (:11692-11694) and cleared by `HomeMovementGenerator<Creature>::Finalize`
    /// (:109)
    pub(crate) combat_start:
        HashMap<ObjectGuid, crate::entities::Position, foldhash::fast::RandomState>,
    /// Reactive aura-state timers: `(unit, state)` → when the state falls off (4 s).
    /// upstream: `Unit::m_reactiveTimer` (`REACTIVE_DEFENSE`/`REACTIVE_HUNTER_PARRY`). Fast hasher —
    /// `contains_key` here is probed per AI tick and was a hot `SipHash` site.
    pub(crate) reactive_states: HashMap<(ObjectGuid, u32), Instant, foldhash::fast::RandomState>,
    /// Warriors' Overpower windows: dodge-marked combo points fall off after 4 s.
    /// upstream: `REACTIVE_OVERPOWER`.
    pub(crate) reactive_overpower: HashMap<ObjectGuid, Instant, foldhash::fast::RandomState>,
    /// The last swing-error opcode shown to a player attacker, so the same "out of range / not in
    /// front" message is not resent every tick. upstream: `Unit::m_lastSwingErrorMsg`.
    pub(crate) swing_error: HashMap<ObjectGuid, wire::ServerOpcode, foldhash::fast::RandomState>,
    /// Test seam: while set, a white swing resolves as this outcome instead of throwing the hit
    /// table's die, so a test can pin what follows a hit, a parry or a block deterministically.
    /// Immunity and the evade window still win over it, exactly as they win over the die.
    #[cfg(test)]
    pub(crate) forced_outcome: Option<crate::combat::MeleeOutcome>,
}

/// A creature's leash bookkeeping. upstream: `CombatManager` — the pursuit timer plus the
/// position it was last refreshed at; a creature trading blows never leashes.
#[derive(Clone, Copy)]
pub(crate) struct LeashState {
    /// Where the creature engaged — evade walks back here (and `creature_template.leash`,
    /// where set, is measured from here).
    pub(crate) home: Position,
    /// When the pursuit window closes (`creature_template.pursuit` ms); taking direct damage
    /// restarts it. upstream: `CombatManager::TriggerCombatTimer` via `Unit::DealDamage`.
    pub(crate) pursuit_until: Instant,
    /// The creature's position when the window was last restarted; after the window closes,
    /// a victim more than the configured `LeashRadius` from here triggers the evade.
    pub(crate) refresh_pos: Position,
    /// When the leash was last ticked. The pursuit window only counts down while the creature is
    /// free: a crowd-controlled creature's window is pushed out by the time spent under the CC.
    /// upstream: `CombatManager::Update` decrements `m_combatTimer` only
    /// `if (m_owner->IsPlayerControlled() || !m_owner->IsCrowdControlled())`.
    pub(crate) ticked_at: Instant,
}

/// The extra attacks a unit is owed and the victim it was fighting when they were granted.
/// upstream: `Unit::m_extraAttacks` + `Unit::m_extraAttackGuid` (set by
/// `Spell::EffectAddExtraAttacks` to the unit's victim at the time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExtraAttacks {
    /// How many bonus swings are owed (at most 5).
    pub(crate) count: u32,
    /// The victim at grant time; `None` when the unit had none.
    pub(crate) target: Option<ObjectGuid>,
}

/// One side of an in-progress melee: who it is hitting and when its next swing lands.
#[derive(Clone, Copy)]
pub(crate) struct CombatState {
    /// The unit being attacked.
    pub(crate) target: ObjectGuid,
    /// When the next swing connects.
    pub(crate) next_swing_at: Instant,
    /// For a creature attacker, the pursuit/leash rules sending it home when the chase is lost.
    pub(crate) leash: Option<LeashState>,
    /// Set while the unit flees (`UnitAI::DoFlee`): no chasing or swinging.
    pub(crate) fleeing_until: Option<Instant>,
    /// Unread: a flee seeks no friend. It goes with the last two fixtures that name it, in
    /// `cast_state.rs` and `map_data_reads.rs`.
    #[expect(
        dead_code,
        reason = "two test fixtures in files another session owns still name the field"
    )]
    pub(crate) flee_help: Option<ObjectGuid>,
    /// `ACTION_T_SET_RANGED_MODE`: hold at this distance instead of closing to melee.
    pub(crate) hold_range: Option<f32>,
    /// When the off-hand weapon swings next (dual wielders only).
    pub(crate) next_offhand_at: Option<Instant>,
    /// When this engagement started. Nothing reads it any longer: the help-check window it used
    /// to time runs from the creature's combat entry instead
    /// (`AssistanceState::help_check_resumes_at`).
    #[expect(
        dead_code,
        reason = "retired field still named by test fixtures in files owned by parallel sessions \
                  (cast_state.rs, map_data_reads.rs); removed once those literals can drop it"
    )]
    pub(crate) entered_at: Instant,
}

/// A player's on-next-swing spell: what its swing pays for, and the unit it was cast at, whose
/// leaving the map cancels it. upstream: `Unit::m_currentSpells[CURRENT_MELEE_SPELL]`, its
/// `m_powerCost` and `m_targets`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QueuedSwing {
    /// The queued spell.
    pub(crate) spell: u32,
    /// Its price, paid when the swing lands.
    pub(crate) cost: u32,
    /// The unit it was cast at (the caster for a cast that names none).
    pub(crate) target: ObjectGuid,
}

/// An auto-repeat ranged attack in progress (Auto Shot, hunter shots, wand Shoot): the spell the
/// client armed, the target it locked, when the next shot fires, and the upstream first-cast
/// wind-up. The client fires the spell once; the server re-fires it on the ranged swing timer
/// until the target dies, leaves range, is switched, or the player cancels.
/// upstream: `Unit::m_currentSpells[CURRENT_AUTOREPEAT_SPELL]` + `m_AutoRepeatFirstCast`.
#[derive(Clone, Copy)]
pub(crate) struct AutoRepeatState {
    /// The auto-repeat spell id (Auto Shot 75, wand Shoot 5019, …).
    pub(crate) spell: u32,
    /// The unit being shot.
    pub(crate) target: ObjectGuid,
    /// When the next shot connects.
    pub(crate) next_shot_at: Instant,
    /// The 0.5 s wind-up the reference applies on (re)arming before the first shot can fire.
    /// upstream: `m_AutoRepeatFirstCast`.
    pub(crate) first_cast: bool,
}
