//! Per-map in-flight cast state, extracted from [`MapState`](super::MapState).
//!
//! The spell-cast machinery a map tracks while casts are in progress — timed casts, channeled casts,
//! projectile landings, the re-entrancy guard, the on-cast target list, the ground-target
//! destination, and the several `(caster, spell)` scratch tables a `SpellScript` reads across its
//! hooks — grouped into one owned sub-struct. Pure data grouping; the cast pipeline and script
//! dispatch stay on `MapState`. Byte-identical — the fields and their docs move verbatim.
//! Field-grouping is layout-only, so the per-tick cast-completion / landing reads keep the same access
//! cost (a local world-tick p50/p99 profiling checkpoint is owed on the spell core; it cannot run
//! headless).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

#[cfg(feature = "plugins")]
use super::PendingPluginEvent;
use super::{
    AutoRepeatState, MapState, PathRoute, ScriptCtx, SpellMiss, Vector3d, aura_immune_to_spell,
    aura_state, cast_reason, spell_cancels_aura_effect, trade_ops,
};
use crate::auras;
use crate::entities::Entity;
use crate::pets;
use crate::spells;
use crate::update;

/// The exact `Attributes` word that makes `Spell::CheckCast` demand the caster face the target's
/// FRONT: `SPELL_ATTR_IS_ABILITY | SPELL_ATTR_NOT_SHAPESHIFT | SPELL_ATTR_DO_NOT_SHEATH |
/// SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT` (`0x0015_0010`, Gouge). An equality test, not a mask test.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4942)
pub(super) const FACING_FRONT_ATTRIBUTES: u32 =
    0x0000_0010 | 0x0001_0000 | 0x0004_0000 | 0x0010_0000;

/// A unit's cast that is cast FROM a game object — see [`CastState::casting_object`]: either the
/// object's own cast with a unit standing in as its caster, or a unit's cast that names the object
/// as its original caster.
/// upstream: `Spell::SetFakeCaster(temporaryCaster)` on a `Spell` whose `m_trueCaster` is a
/// `GameObject` (classic/src/game/Entities/GameObject.cpp `GameObject::CastSpell`, :2651-2652), or
/// a unit's `Spell` whose `m_originalCasterGUID` is a `GameObject`'s, both read through
/// `Spell::GetCastingObject` (classic/src/game/Spells/Spell.cpp :7387-7397)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CastingObject {
    /// The unit caster: the trap's owner, the unit that sprang an ownerless trap, or the unit
    /// casting on the object's behalf. upstream: `Spell::m_caster`
    pub(crate) caster: ObjectGuid,
    /// The spell the object casts. upstream: `Spell::m_spellInfo`
    pub(crate) spell: u32,
    /// The game object itself. upstream: `Spell::GetCastingObject()`
    pub(crate) object: ObjectGuid,
    /// Whether the object is the cast's TRUE caster (`m_trueCaster`, a `GameObject::CastSpell`
    /// cast through a stand-in): its `SMSG_SPELL_GO` leads with the object and its hit is rolled as
    /// the object's. A unit's cast that only names the object as its original caster
    /// (`m_originalCasterGUID`) stays the unit's on the wire and in the hit roll.
    pub(crate) true_caster: bool,
}

/// A projectile cast's `Spell::finish(true)`, held until the last landing of its flight is in:
/// what the finish needs of the cast that went off.
/// upstream: the `SPELL_STATE_TRAVELING` `Spell` that `Spell::handle_delayed` finishes
pub(crate) struct DelayedFinish {
    /// The flight whose landings it waits for ([`CastState::flight`]).
    pub(crate) flight: u64,
    /// The caster.
    pub(crate) caster: ObjectGuid,
    /// The spell cast.
    pub(crate) spell: u32,
    /// The cast's explicit target, which the finish script is handed.
    pub(crate) target: ObjectGuid,
    /// The power paid (`m_powerCost`), which the discount-on-miss refund reads.
    pub(crate) cost: u32,
    /// The avoided targets' outcomes (`TargetInfo::missCondition`), which the refund reads.
    pub(crate) misses: Vec<SpellMiss>,
    /// The avoiders of a cast every unit avoided, whose finish is the all-missed one
    /// ([`finish_all_missed_tail`]); `None` for a cast that struck something.
    pub(crate) all_missed: Option<Vec<(ObjectGuid, SpellMiss)>>,
    /// Whether the finish leaves a combo spell's points banked ([`LandingPlan::keep_combo`]).
    pub(crate) keep_combo: bool,
}

/// What a cast's `Spell::finish` needs for its combo points: its landings left them for the finish
/// to spend, as an instant resolves or once a projectile's last landing is in.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3768-3789)
#[derive(Clone, Copy, Debug)]
pub(crate) struct FinishCombo {
    /// The cast's flight, whose held combo-granting triggers the finish casts after the drop.
    pub(crate) flight: u64,
    /// "Not drop combopoints if negative spell and if any miss on enemy exist".
    pub(crate) keep: bool,
}

/// A map's in-flight cast state.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-cast `Spell` flags (m_IsTriggeredSpell, m_ignoreHitResult, \
              m_resetLeash), each scoped on its own"
)]
pub(crate) struct CastState {
    /// Guards re-entrant spell scripts: a `SpellScript::on_effect` that re-casts its own spell
    /// (Renataki's Thousand Blades fanning out to nine players) must not recurse into its own
    /// dummy effect. Keyed by `(caster, spell_id)`. upstream: the `m_IsTriggeredSpell` guard.
    pub(crate) effects_in_flight: HashSet<(ObjectGuid, u32)>,
    /// The targets the in-flight cast resolved to, visible to a `SpellScript::on_cast`/`on_hit` hook
    /// (`spell_random_aggro_1000000` picking one at random). Set around the on-cast dispatch and
    /// cleared after; empty outside a dispatch. upstream: `Spell::m_UniqueTargetInfo`, read via
    /// `Spell::GetTargetList`.
    pub(crate) current_targets: Vec<ObjectGuid>,
    /// In-progress timed casts, keyed by caster: the one that holds the generic slot
    /// (`CURRENT_GENERIC_SPELL`), or the channel slot while a channel waits out its cast time,
    /// which `MapState::pending_channel` tells apart.
    pub(crate) pending: HashMap<ObjectGuid, PendingCast>,
    /// The timed casts running beside [`Self::pending`], in the order they started: an untriggered
    /// cast that takes no cast slot ([`CastSlot::None`]), of which a caster runs any number, and a
    /// timed channel that may run beside a generic cast. Nothing that interrupts a cast slot
    /// reaches the first kind: it ends by its own `Spell::update`. upstream:
    /// classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3071-3072), `Spell::update`
    /// (:3519-3566)
    pub(crate) beside_casts: Vec<(ObjectGuid, PendingCast)>,
    /// A creature's on-next-swing spell in `CURRENT_MELEE_SPELL`: no bar holds it and no timer ends
    /// it, its next main-hand swing runs it. A player's rides
    /// [`MeleeState::next_swing_spell`](super::melee_state::MeleeState::next_swing_spell) into the
    /// swing itself. upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3083),
    /// classic/src/game/Entities/Unit.cpp `Unit::AttackerStateUpdate` (:2632-2642)
    pub(crate) melee_slot: HashMap<ObjectGuid, PendingCast>,
    /// Projectile casts in flight: per-target landings pending their `distance / speed` travel.
    /// upstream: `Spell`s in `SPELL_STATE_TRAVELING` resolved by `handle_delayed`.
    pub(crate) landings: Vec<TravelingLanding>,
    /// Projectile casts whose destination effects (the persistent area auras) are still flying to
    /// the cast's ground point. upstream: `Spell::m_destTargetInfo`, resolved by
    /// `Spell::handle_delayed` once its `timeDelay` elapses.
    pub(crate) dest_landings: Vec<DestLanding>,
    /// Projectile casts still flying to a gameobject target. upstream: `Spell::m_UniqueGOTargetInfo`
    /// entries resolved by `Spell::handle_delayed` once their `timeDelay` elapses.
    pub(crate) gameobject_landings: Vec<GameObjectLanding>,
    /// Projectiles a target reflected, waiting to reach it: the reflector's reflect procs fire on
    /// impact, not at launch. upstream: `TargetInfo::procReflect`, run by `Spell::handle_delayed`
    /// (:3400-3404) once the target's time delay elapses.
    pub(crate) reflect_procs: Vec<PendingReflectProc>,
    /// Live channeled casts by caster.
    pub(crate) channels: HashMap<ObjectGuid, SpellChannel>,
    /// The aura spell that triggered an in-flight proc/periodic-triggered cast: `(caster, triggered
    /// spell)` → the triggering aura's spell id. A script-effect cast reads it to map the firing
    /// seal/aura rank to its proc spell (Judgement of Light/Wisdom Intermediate, Shadowguard).
    /// Inserted when a proc launches the triggered cast and removed once that cast resolves.
    /// upstream: `Spell::m_triggeredByAuraSpell` (read via `Spell::GetTriggeredByAuraSpellInfo`).
    pub(crate) triggered_by_aura: HashMap<(ObjectGuid, u32), u32>,
    /// The original caster a script-relayed cast carries: `(caster, spell)` → the unit on whose
    /// behalf `caster` casts it, whose AI hears the creatures a `SUMMON_WILD` effect of it conjures
    /// (Kel'Thuzad hearing the adds his alcove triggers raise). Set around the triggered cast and
    /// removed once it resolves. upstream: `Spell::m_originalCasterGUID` (the `originalCaster`
    /// argument of `Unit::CastSpell`).
    pub(crate) original_caster: HashMap<(ObjectGuid, u32), ObjectGuid>,
    /// The game object the cast now running is cast FROM while a unit stands in as its caster: a
    /// trap that springs casts its `trap.spellId` through its owner — or, ownerless, through the
    /// unit that sprang it — as the unit caster (level, bonuses, hit roll, threat, combat, procs),
    /// while the trap object stays the cast's true caster: the spot its source-location sweep is
    /// centred on and its line of sight is drawn from. Set around that one cast by
    /// `MapState::cast_trap_spell` — and, with the unit as the true caster, around a unit's cast
    /// that names an object as its original caster (a gameobject-sourced dbscript cast,
    /// `MapState::cast_triggered_from_object`); [`execute_cast`] hides it from every other cast that runs
    /// inside it (a proc, a triggered spell), which is upstream's: those are `Spell`s of their own,
    /// cast by a unit.
    /// upstream: `Spell::m_trueCaster` beside `Spell::SetFakeCaster` (Spell.h:780), read through
    /// `Spell::GetCastingObject` (Spell.cpp:7387-7397)
    pub(crate) casting_object: Option<CastingObject>,
    /// Proc-triggered casts that GRANT combo points (Ruthlessness 14157, Seal Fate 14189), held
    /// back until the finisher that provoked them has spent its points. Cast inline they would be
    /// wiped by the very `ClearComboPoints` they are meant to outlive: the proc fires during effect
    /// handling, which runs before the consume. Drained by `flush_deferred_combo_triggers`.
    /// upstream: `Spell::AddTriggeredSpell` + `Spell::CastTriggerSpells()`, which `Spell::finish`
    /// runs AFTER `ClearComboPoints()` — "Need add combopoint AFTER finishing move (or they get
    /// dropped in finish phase)" (`UnitAuraProcHandler.cpp`).
    pub(crate) deferred_combo_triggers: Vec<DeferredComboTrigger>,
    /// A projectile finisher's [`deferred_combo_triggers`](Self::deferred_combo_triggers), keyed by
    /// its flight, held from the landing that raised them until the cast's `Spell::finish` has
    /// spent its points, after its last landing. upstream: `Spell::m_TriggerSpells` on the
    /// `SPELL_STATE_TRAVELING` `Spell`, cast by `Spell::finish` once `handle_delayed` is done
    pub(crate) held_combo_triggers: HashMap<u64, Vec<DeferredComboTrigger>>,
    /// The `(caster, spell)` of the script-effect cast a `SpellScript::on_effect` is running for, so
    /// the verb `ScriptCtx::triggered_by_aura_spell` can resolve the triggering aura without the
    /// script threading its own id back in. Set around each `on_effect` dispatch. upstream: the
    /// `Spell*` the `OnEffectExecute` is a method on.
    pub(crate) current_script: Option<(ObjectGuid, u32)>,
    /// The item the cast currently landing was cast FROM, if any — the binding an aura it applies
    /// records, so the aura can later be removed for that one item (an enchant leaving a ring must
    /// not strip the identical enchant on the other ring). Set around each landing dispatch and
    /// restored after, so it spans exactly the reference's `m_CastItem` lifetime; a projectile
    /// carries it to impact on its [`TravelingLanding`]. upstream: `Spell::m_CastItem`, which
    /// `SpellAuraHolder` copies into `m_castItemGuid`.
    pub(crate) cast_item: Option<ObjectGuid>,
    /// The spell that triggered the cast currently landing, if any — recorded on every aura that
    /// cast applies, for the no-stack pass's two triggered-by guards. [`execute_cast`] scopes it
    /// over exactly one cast and restores the outer one after, so it spans the reference `Spell`'s
    /// lifetime and nothing else: a cast started inside that one — a proc, a script's own cast —
    /// does not inherit it.
    ///
    /// Two sources set it. The tails of `EffectTriggerSpell` and `EffectTriggerMissileSpell` (and
    /// one scripted random-spell dummy) pass their own spell as `triggeredByParent`, through
    /// [`next_triggered_by`](Self::next_triggered_by); and every cast an aura triggers — a periodic
    /// trigger, a proc, an aura script's cast — takes its triggering aura's spell, which
    /// [`execute_cast`] scopes from [`triggered_by_aura`](Self::triggered_by_aura)
    /// (`Unit::CastSpell`'s `triggeredBy = triggeredByAura->GetSpellProto()`). It is `None` for an
    /// ordinary cast and an item use. A projectile's landings carry it to impact.
    /// upstream: `Spell::m_triggeredBySpellInfo` (`Spell.cpp:400`, from `CastSpell`'s
    /// `triggeredByParent`)
    pub(crate) triggered_by: Option<u32>,
    /// The `triggeredByParent` the NEXT [`execute_cast`] is started with: taken on entry and scoped
    /// as [`triggered_by`](Self::triggered_by) over that one cast. `None` — the default, and what
    /// every caller that passes no parent leaves — gives the cast none.
    /// upstream: the `triggeredBy` argument of classic/src/game/Entities/Unit.cpp
    /// `Unit::CastSpell` (:1469), `nullptr` unless passed
    pub(crate) next_triggered_by: Option<u32>,
    /// Whether the cast currently landing is a TRIGGERED cast (`TRIGGERED_OLD_TRIGGERED`). Read with
    /// [`cast_item`](Self::cast_item) to decide the diminishing-returns bucket of a stun/root — the
    /// reference's `m_IsTriggeredSpell && m_CastItem` half of that test. Scoped like `cast_item`.
    /// upstream: `Spell::m_IsTriggeredSpell`
    pub(crate) triggered: bool,
    /// The heartbeat-resist chance (`0..=10000`) each struck unit's hit roll memorised, for the
    /// landing in progress — read when the landing builds a negative aura holder. Scoped like
    /// [`cast_item`](Self::cast_item): set around a landing, restored after.
    /// upstream: `Spell::TargetInfo::heartbeatResistChance`
    pub(crate) heartbeat_chances: HashMap<ObjectGuid, u32>,
    /// The unit a `SPELL_AURA_SPELL_MAGNET` pulled the cast in progress onto (the Grounding Totem),
    /// so every proc event of that target's landing or avoidance carries `PROC_EX_MAGNET`. Scoped
    /// like [`cast_item`](Self::cast_item); a projectile carries it to impact on its
    /// [`TravelingLanding`]. upstream: `Spell::TargetInfo::magnet`, read by
    /// `Spell::DoAllEffectOnTarget` (`if (target->magnet) procEx |= PROC_EX_MAGNET`)
    pub(crate) magnet_struck: Option<ObjectGuid>,
    /// The `m_partialApplicationMask` a projectile fixed when it was cast, handed to the landing in
    /// progress so impact does not re-judge it against the target as it now stands. `None` outside a
    /// projectile's landing: an instant's landing runs on the cast's own tick and derives the mask
    /// there. `apply_landings` takes it on entry, so a cast the landing triggers derives its own.
    /// upstream: `Spell::m_partialApplicationMask`, filled by `Spell::CheckCast`
    pub(crate) landing_partial_mask: Option<u8>,
    /// What the cast's own `m_UniqueTargetInfo` walk decided for the landing it hands over: the
    /// caster entry's hit result and whether `Spell::finish` keeps the combo points. Taken on
    /// entry to `apply_unit_landings`, so a cast the landing triggers decides its own; `None` for
    /// a landing nobody walked the target list for (a direct `apply_landings`).
    pub(crate) landing_plan: Option<LandingPlan>,
    /// The avoiders an instant's walk slots between its struck landings, in gathering order.
    /// Taken on entry to `apply_unit_landings` like [`Self::landing_plan`]; `None` for every
    /// other landing. upstream: `Spell::handle_immediate`'s `m_UniqueTargetInfo` loop
    pub(crate) landing_walk: Option<LandingWalk>,
    /// Whether the effect handlers now running run with no unit target: a `TARGET_TYPE_NONE` or
    /// destination effect executed once for the cast (`HandleEffect(nullptr, nullptr, nullptr,
    /// j)`). The handlers then see the cast's explicit target only where upstream reads
    /// `m_targets`, never as the struck unit — a trigger forwards no unit, for one. Set around
    /// [`MapState::execute_dest_effects`]'s runs, restored after.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllTargetlessEffects` (:1504-1555)
    pub(crate) targetless: bool,
    /// The projectile whose landing is in progress and the moment it started travelling, so
    /// `deal_damage` spares the auras applied on its victim after it left. `None` outside a
    /// projectile's landing (an instant never travels: upstream's `m_travellingStart` stays
    /// `UINT32_MAX`). Keyed by spell id, so a nested cast the landing triggers is not mistaken
    /// for it. upstream: `Spell::m_travellingStart`, read by `Unit::DealDamage` (:941-943)
    pub(crate) travelling: Option<(u32, Instant)>,
    /// The NEXT `execute_cast` skips its per-target hit roll — no miss, resist, evade or reflect —
    /// because its caster cast it with `TRIGGERED_IGNORE_HIT_CALCULATION` (Judgement unleashing the
    /// seal's judgement spell). `execute_cast_inner` takes it on entry, so it never reaches a cast
    /// the flagged one triggers in turn.
    /// upstream: `Spell::m_ignoreHitResult` (`Spell.cpp:458`), read at `Spell::AddUnitTarget`
    /// (`:951`)
    pub(crate) ignore_hit_calculation: bool,
    /// The NEXT `execute_cast` is a proc's triggered spell, cast with
    /// `TRIGGERED_DO_NOT_RESET_LEASH`. `execute_cast_inner` takes it on entry (so it never reaches a
    /// cast the flagged one triggers in turn) and scopes it as
    /// [`no_leash_reset`](Self::no_leash_reset) over that cast's landings. Set only by
    /// `MapState::procced_cast`, which clears it again
    /// should the cast never reach the inner body.
    /// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp `Unit::TriggerProccedSpell`
    /// (:711-717, `TRIGGERED_DO_NOT_RESET_LEASH`)
    pub(crate) next_no_leash_reset: bool,
    /// The NEXT `execute_cast` is triggered but pays its item costs: a completed trade's held
    /// spell, cast `TRIGGERED_OLD_TRIGGERED | TRIGGERED_FORCE_COSTS`, so its reagents still leave
    /// the bags. `execute_cast_inner` takes it on entry, so it never reaches a cast the flagged one
    /// triggers in turn. Set only by the trade's held-spell cast, which clears it again should the
    /// cast never reach the inner body.
    /// upstream: `Spell::m_ignoreCosts` (Spell.cpp:467), read by `Spell::IgnoreItemRequirements`
    /// (:6404-6431)
    pub(crate) next_force_costs: bool,
    /// The NEXT cast is `TRIGGERED_CHANNEL_ONLY`: an untriggered cast that only starts its channel.
    /// Set by [`MapState::cast_channel_only`] for its own `begin_cast`, which takes it on entry and
    /// carries it on the cast (`PendingCast::channel_only`); it is set again for the one
    /// `execute_cast` that completes that cast, whose inner body takes it on entry, so it never
    /// reaches a cast the flagged one triggers in turn.
    /// upstream: `Spell::m_channelOnly` (Spell.cpp:473)
    pub(crate) next_channel_only: bool,
    /// The NEXT `execute_cast` completes a pet's commanded cast (`TRIGGERED_PET_CAST`): a refusal
    /// it meets is reported to the pet's controlling player through `SMSG_PET_CAST_FAILED` rather
    /// than to the pet. Set by the creature cast entry for the instant cast it executes and by
    /// [`finish_casts`] for a [`PendingCast::pet_cast`] bar; the inner body takes it on entry, so
    /// it never reaches a cast the flagged one triggers in turn.
    /// upstream: `Spell::m_petCast` (Spell.cpp:474), read by `Spell::SendCastResult` (:3821)
    pub(crate) next_pet_cast: bool,
    /// The NEXT cast is the server's own untriggered `Unit::CastSpell(…, TRIGGERED_NONE)`, not a
    /// client's `CMSG_CAST_SPELL`: it goes through `Spell::SpellStart` → `CheckCast` like any
    /// untriggered cast, but never through `WorldSession::HandleCastSpellOpcode`, so none of that
    /// handler's gates (the spellbook and passive drops, the auto-repeat re-press, the auto-downrank,
    /// the missing-target fill) apply to it. Set by [`MapState::cast_untriggered`] for its own
    /// `begin_cast`, which takes it on entry. A channel-only cast is one such server cast too.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (no opcode handler) vs
    /// classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode` (:341-420)
    pub(crate) next_server_cast: bool,
    /// The NEXT untriggered `begin_cast` carries `TRIGGERED_IGNORE_GCD`: `CheckCast` does not refuse
    /// it on a running global cooldown (the cast still starts its own). Taken on entry.
    /// upstream: `Spell::m_ignoreGCD` (Spell.cpp:466), read by `Spell::CheckCast` (:4689)
    pub(crate) next_ignore_gcd: bool,
    /// The NEXT untriggered cast carries `TRIGGERED_IGNORE_COOLDOWNS`: `CheckCast`'s first gate,
    /// `IsSpellReady`, does not refuse it on a running spell or category cooldown or a school
    /// lockout. Taken on entry.
    /// upstream: `Spell::m_ignoreCooldowns` (Spell.cpp:468), read by `Spell::CheckCast` (:4679)
    pub(crate) next_ignore_cooldowns: bool,
    /// The NEXT untriggered `begin_cast` carries `TRIGGERED_IGNORE_CURRENT_CASTED_SPELL`: it takes
    /// no cast slot, so it neither waits on nor displaces the cast or channel the caster already
    /// has running. Taken on entry.
    /// upstream: `Spell::m_ignoreConcurrentCasts` (Spell.cpp:469), read by `Spell::Prepare` (:3072)
    pub(crate) next_ignore_current_cast: bool,
    /// The NEXT untriggered cast is a script's raw `Unit::CastSpell(…, TRIGGERED_NONE)`, not a
    /// `DoCastSpellIfCan`: no "is casting" gate refuses it, and once it passes its checks it takes
    /// its slot ([`CastSlot`]), interrupting what that breaks. Taken on entry, by the creature path
    /// and by `begin_cast` alike; `begin_cast` holds a client's cast to the same.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3072) →
    /// classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4217-4240)
    pub(crate) next_raw_cast: bool,
    /// The NEXT untriggered cast is one shot of a running auto-repeat spell, `TRIGGERED_AUTOREPEAT`:
    /// a full `Spell::SpellStart` of its own that takes no cast slot and goes off at once. A shot
    /// with a cast time of its own starts and never goes off. Taken on entry, by the creature path
    /// and by `begin_cast` alike.
    /// upstream: `Spell::m_triggerAutorepeat` (Spell.cpp:462), read by `Spell::PreCastCheck`
    /// (:2982), `Spell::Prepare` (:3072, :3083) and never reached by `Spell::update` (:3568)
    pub(crate) next_auto_repeat_shot: bool,
    /// The NEXT cast carries `TRIGGERED_HIDE_CAST_IN_COMBAT_LOG`: its `SMSG_SPELL_START` and
    /// `SMSG_SPELL_GO` ride `CAST_FLAG_HIDDEN_COMBATLOG` though it is not triggered. `begin_cast`
    /// takes it for the start and hands it on to the `execute_cast` that lands an instant cast,
    /// whose fuse takes it on entry and scopes it as [`hide_in_combat_log`](Self::hide_in_combat_log).
    /// upstream: `Spell::m_hideInCombatLog` (Spell.cpp:471)
    pub(crate) next_hide_in_combat_log: bool,
    /// The NEXT cast carries `TRIGGERED_IGNORE_COSTS`: no power is checked or taken and its
    /// reagents are ignored. The untriggered cast entries take it on entry and hand it on to the
    /// `execute_cast` that completes the cast (a timed one through
    /// [`PendingCast::ignore_costs`]); `execute_cast_inner` takes it on entry, so it never reaches a
    /// cast the flagged one triggers in turn.
    /// upstream: `Spell::m_ignoreCosts` (Spell.cpp:467), read by `Spell::CheckCast` (:5151) and
    /// `Spell::IgnoreItemRequirements` (:6406)
    pub(crate) next_ignore_costs: bool,
    /// Whether the cast currently landing hides itself from the combat log though it is not
    /// triggered (see [`next_hide_in_combat_log`](Self::next_hide_in_combat_log)). Set around one
    /// `execute_cast_inner`, restored after, so a cast it triggers decides its own.
    /// upstream: `Spell::m_hideInCombatLog`, read by `Spell::SendSpellGo` (:3948)
    pub(crate) hide_in_combat_log: bool,
    /// The NEXT cast carries `TRIGGERED_DO_NOT_PROC`, as every dbscript `SCRIPT_COMMAND_CAST_SPELL`
    /// cast does. Taken by the creature cast entry (which carries it on a timed cast's
    /// [`PendingCast::do_not_proc`]) and by `execute_cast`'s fuse, which scopes it as
    /// [`do_not_proc`](Self::do_not_proc) over that one cast, so it never reaches a cast the
    /// flagged one triggers in turn.
    /// upstream: `Spell::m_doNotProc` (Spell.cpp:463)
    pub(crate) next_do_not_proc: bool,
    /// Whether the cast currently landing carries `TRIGGERED_DO_NOT_PROC`: its landings and its
    /// avoiders raise no proc (`m_canTrigger` is false). Set around one `execute_cast_inner`,
    /// restored after; a projectile carries it to impact on its [`TravelingLanding`].
    /// upstream: `Spell::m_doNotProc`, read by `Spell::prepareDataForTriggerSystem` (:797-798)
    pub(crate) do_not_proc: bool,
    /// The casts held on the `SPELL_EFFECT_SUMMON_PLAYER` arm's verdict, or just granted it, by
    /// caster. See [`super::summon_check`].
    /// upstream: `Spell::CheckCast` (:5698-5736), answered off the caster's map task
    pub(crate) summon_checks: HashMap<ObjectGuid, super::summon_check::SummonCheck>,
    /// The summonee whose verdict the triggered check that just ran wants before the triggered
    /// cast in progress may go on: set by `MapState::triggered_check_cast_refusal`, taken by
    /// `execute_cast`, which holds the cast on it instead of reporting a refusal.
    pub(crate) awaiting_summon_verdict: Option<ObjectGuid>,
    /// The `SpellCastTargets::m_targetMask` the NEXT `execute_cast` was started with, when its
    /// caller knows it: a player's or a creature's cast through `Spell::Prepare`, whose block
    /// either names a unit (`TARGET_FLAG_UNIT`) or does not. `None` leaves the cast's mask to be
    /// derived from its target. Taken by the fuse on entry and scoped as
    /// [`target_mask`](Self::target_mask).
    /// upstream: classic/src/game/Spells/Spell.h `SpellCastTargets::m_targetMask`
    pub(crate) next_target_mask: Option<u32>,
    /// The NEXT [`execute_cast`] is `TRIGGERED_INSTANT_CAST`: a triggered cast that lands at once
    /// whatever its spell's cast time. `execute_cast_inner` takes it on entry, so it never reaches
    /// a cast the flagged one triggers in turn. Set by the casts upstream passes the flag on (a
    /// proc's triggered spell, the Unstuck hearth, a summoning ritual's spell, a dbscript cast
    /// asking for it) and by [`land_delayed_triggered_casts`] for the landing it runs.
    /// upstream: `Spell::m_ignoreCastTime` (Spell.cpp:460), read by `Spell::Prepare` (:3031)
    pub(crate) next_instant_cast: bool,
    /// The triggered casts with a cast time still on their way: no cast bar and no cast slot, each
    /// landing once its time has run. Drained by [`land_delayed_triggered_casts`].
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3093-3097, "triggered with
    /// cast time will execute at next tick or later without adding to cast type slot")
    pub(crate) delayed_triggered: Vec<DelayedTriggeredCast>,
    /// The NEXT [`execute_cast`] is a delayed triggered cast LANDING: upstream's `Spell::update`
    /// → `cast()`, whose check is `CheckCast(false)` — the non-strict pass, which skips the
    /// strict-only arms and adds the completion arms (an object's lock in use, the orange-skill
    /// failure rolls). Taken by `execute_cast_inner` on entry, like
    /// [`next_instant_cast`](Self::next_instant_cast); set only by [`land_delayed_triggered_casts`].
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3201, `CheckCast(false)`)
    pub(crate) next_cast_landing: bool,
    /// Set by `execute_cast_inner` when it parks the triggered cast it runs on
    /// [`delayed_triggered`](Self::delayed_triggered): the spellmod bracket then closes as
    /// `Spell::Prepare`'s does (`onlySave`), keeping the cast-time charges it recorded for the
    /// landing to cash in.
    pub(crate) parked_for_landing: bool,
    /// The mask [`next_target_mask`](Self::next_target_mask) handed the cast currently landing.
    /// Set around one `execute_cast_inner`, restored after, so a cast it triggers starts from its
    /// own. Read by its `SMSG_SPELL_GO`.
    pub(crate) target_mask: Option<u32>,
    /// Whether the cast currently landing must not reset the victim's leash: its damage reaches
    /// `DealDamage` as `SPELL_DAMAGE_SHIELD` instead of `SPELL_DIRECT_DAMAGE`, so it enters no combat
    /// and pushes back no cast. Scoped like [`triggered`](Self::triggered); a projectile carries it
    /// to impact on its [`TravelingLanding`].
    /// upstream: `Spell::m_resetLeash` (Spell.cpp:472), read by `Unit::DealSpellDamage` (Unit.cpp:1866)
    pub(crate) no_leash_reset: bool,
    /// Per-in-flight-cast scratch value a `SpellScript` writes in one hook and reads in another,
    /// keyed by the cast's `(caster, spell)`. Goblin Jumper Cables seed it in `on_cast`, branch it to
    /// `0` in `on_effect` (which runs only when the resurrect effect's chance roll passes), and read
    /// it in `on_successful_finish` to fire the fail spell on a miss. Cleared when the finish hook
    /// resolves so the channel never leaks across casts. upstream: `Spell::m_scriptValue` (`SetScriptValue`
    /// / `GetScriptValue`).
    pub(crate) script_values: HashMap<(ObjectGuid, u32), u64>,
    /// The flight of the cast now going off, while its landings are being queued: the id of the
    /// one script-value cell every landing it sends into the air shares. Scoped over that cast's
    /// landing phase by [`execute_cast`]; `None` outside it. upstream: the one `Spell` whose
    /// `m_scriptValue` `Spell::handle_delayed` reads and writes for each due target
    pub(crate) flight: Option<u64>,
    /// The id the next cast's [`flight`](Self::flight) takes.
    pub(crate) next_flight: u64,
    /// Each projectile cast's script value while any of its landings is in the air, keyed by its
    /// [`flight`](Self::flight): a landing scopes it in and writes it back, so an `OnHit` or
    /// `OnEffectExecute` write on one landing is what the cast's later landings read. Dropped once
    /// no landing of the flight is left. upstream: `Spell::m_scriptValue` on the `Spell` that
    /// outlives its flight
    pub(crate) flight_script_values: HashMap<u64, Option<u64>>,
    /// The projectile casts that went off with landings still in the air, waiting for their last
    /// one: each runs `Spell::finish(true)` once no landing of its flight is left.
    /// upstream: `Spell::handle_delayed` (:3427-3434, "All targets passed - need finish phase")
    pub(crate) delayed_finishes: Vec<DelayedFinish>,
    /// Ground-target cast destination, set transiently around the `execute_cast` of a
    /// dest-area cast so `spell_area_targets` centers the `AoE` on the point; empty otherwise.
    pub(crate) dests: HashMap<ObjectGuid, (f32, f32, f32)>,
    /// A cast's source location apart from its casting object — `SpellCastTargets::m_srcPos` under
    /// `TARGET_FLAG_SOURCE_LOCATION` — keyed by the casting unit, set transiently around the
    /// `execute_cast` of a cast that carries one (an aura's periodic trigger, a positional cast);
    /// empty otherwise. The `PUSH_SRC_CENTER` spheres and the `TARGET_LOS_SRC` sight test read it,
    /// falling back on the casting object's own spot.
    /// upstream: classic/src/game/Spells/Spell.h `SpellCastTargets::m_srcPos`
    pub(crate) sources: HashMap<ObjectGuid, (f32, f32, f32)>,
    /// The timed casts gameobjects are waiting out, in the order they started. Apart from
    /// [`Self::pending`] because an object has no current-spell slot: each of its untriggered casts
    /// is a `Spell` event of its own on the object, so several run side by side and none displaces
    /// another. upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3074-3087, no
    /// `SetCurrentCastedSpell` for `m_trueCaster->IsGameObject()`), `Spell::SpellStart` (:3007-3008)
    pub(crate) object_pending: Vec<(ObjectGuid, PendingCast)>,
    /// Current `execute_cast` nesting depth — a triggered/proc/reflect cast, and above all the
    /// apply-aura ↔ remove-aura bridge (a conflict eviction on apply that casts on removal), can
    /// recurse `execute_cast` with no other shared guard. Incremented on entry and decremented on
    /// exit by the `execute_cast` wrapper; the `MaxSpellCastsInChain` fuse refuses a cast past the
    /// configured depth so a data-driven spell cycle logs and stops instead of overflowing the
    /// stack. upstream: `WorldObject::m_castCounter` (Object.h:1208).
    pub(crate) cast_depth: u32,
    /// The in-flight cast's `SMSG_SPELLLOGEXECUTE` effect blocks, appended by every effect that has
    /// something worth showing the combat log and flushed once when the cast finishes. Scoped like
    /// [`cast_item`](Self::cast_item): `apply_landings` `mem::take`s the parent's blocks on entry
    /// and restores them on exit, so a triggered cast — which upstream gives a `Spell` and hence a
    /// `SpellLog` of its own — cannot bleed entries into the packet of the cast that launched it.
    /// upstream: `Spell::m_spellLog` (`SpellLog::m_spellLogData`).
    pub(crate) spell_log: Vec<super::spell_log::SpellLogBlock>,
    /// Set while a cast holds its `SpellLog` open across its targetless pass AND its unit landings
    /// (see [`MapState::open_cast_spell_log`]): the next pass or landing batch to begin logs into
    /// the open accumulator and leaves the flush to the cast, instead of opening and flushing a
    /// packet of its own. Each pass or batch clears it for its own duration, so a cast nested
    /// inside it still gets its own `SpellLog`. upstream: one `Spell::m_spellLog` across
    /// `DoAllTargetlessEffects` and every `DoAllEffectOnTarget`, flushed by
    /// `Spell::_handle_finish_phase`.
    pub(crate) spell_log_held: bool,
    /// Per-spellmod-owner stack of live spellmod scopes — the charge ledgers of the in-flight casts
    /// of that player and of the pets and totems whose casts fold its modifiers, innermost last. A charged spellmod (Presence of Mind, Clearcasting, Nature's
    /// Swiftness) is spent by exactly one cast, and the ledger is what remembers which, so the
    /// charge can be taken when that cast succeeds and handed back when it does not.
    ///
    /// It is a stack rather than a single entry because a cast's ledger outlives the frame that
    /// filled it: the cast time is folded (and the charge recorded) at `prepare`, and the charge is
    /// only cashed in when the bar completes — meanwhile a proc can open a scope of its own, and
    /// must NOT see the parked cast's spent modifiers as its own.
    ///
    /// upstream: `Spell::m_usedAuraCharges` reached through `Player::m_consumedMods`, whose lifetime
    /// is the `SpellModRAII` bracket.
    pub(crate) spell_mod_scopes: HashMap<ObjectGuid, Vec<SpellModScope>>,
    /// The gameobject the landing currently running resolved through its script targets — the port's
    /// `Spell::GetGOTarget()`. A `SpellScript` reads it to act on the OBJECT its spell struck rather
    /// than on the unit the packet named: Razorgore's Destroy Egg (19873) counts the Black Dragon Egg
    /// its `SPELL_EFFECT_ACTIVATE_OBJECT` slot picked, and counts nothing when the cast reached no egg.
    ///
    /// Scoped exactly like [`cast_item`](Self::cast_item): [`apply_world_effects`] saves the previous
    /// value, clears it for this landing, and restores it after — so it spans one reference
    /// `DoAllEffectOnTarget` and never leaks into a nested cast. `None` outside that window and for
    /// every cast that resolves no object.
    ///
    /// upstream: classic/src/game/Spells/Spell.h `Spell::gameObjTarget` / `Spell::GetGOTarget`
    /// (:753), assigned per effect in `Spell::HandleEffects` (Spell.cpp:4589) immediately before
    /// `OnEffectExecute(i)` (:4610)
    pub(crate) gameobject_target: Option<ObjectGuid>,
    /// The corpse a player's client cast named (`TARGET_FLAG_CORPSE_ENEMY` /
    /// `TARGET_FLAG_CORPSE_ALLY`), keyed by caster and held until that caster's next client cast.
    /// The only 1.12 spell that names one is the battleground "Remove Insignia" (22027), which the
    /// client casts on a released enemy's body: its `SPELL_EFFECT_SKIN_PLAYER_CORPSE` reads the
    /// stripped player off the corpse's owner here. upstream: `SpellCastTargets::m_CorpseTargetGUID`,
    /// read by `Spell::EffectSkinPlayerCorpse` through `corpseTarget->GetOwnerGuid()`.
    pub(crate) corpse_targets: HashMap<ObjectGuid, ObjectGuid>,
}

/// One cast's spellmod charge ledger.
///
/// upstream: the `Spell::m_usedAuraCharges` of the `Spell` a `SpellModRAII` was constructed for.
#[derive(Debug, Clone)]
pub(crate) struct SpellModScope {
    /// The unit casting the spell that owns this ledger — the player itself, or the pet, guardian
    /// or totem whose owner's modifiers it folds. The stack is keyed by that owner, so a pet's cast
    /// and its master's own share one stack exactly as they share one `Player::m_modsSpell`.
    /// upstream: `Spell::m_trueCaster` of the `Spell*` held in `Player::m_modsSpell`.
    pub(crate) caster: ObjectGuid,
    /// The cast that owns this ledger. Identifies it for the resume at cast completion and for the
    /// cancel path. upstream: the `Spell*` held in `Player::m_modsSpell`.
    pub(crate) spell: u32,
    /// How many `SpellModRAII` frames are currently open over this ledger. `0` means the ledger is
    /// PARKED — the cast is still on the bar but no frame owns the scope, which is the state in
    /// which an already-spent charged modifier applies to nothing at all. upstream: the reference
    /// tracks this by nulling `m_modsSpell` when the outermost frame closes.
    pub(crate) depth: u32,
    /// The aura spells whose charge this cast has spent, deduplicated by spell — which is what
    /// `SpellModifierPair`'s spell-id-only ordering makes the reference set do.
    /// upstream: `Spell::m_usedAuraCharges`.
    pub(crate) spent: Vec<u32>,
}

/// How a spellmod scope ends, which is what decides the fate of the charges it recorded.
///
/// upstream: the `m_success` / `m_onlySave` pair `SpellModRAII::~SpellModRAII` branches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpellModOutcome {
    /// The cast went through: the recorded charges come off their auras, and an aura that runs out
    /// is removed. upstream: `Player::RemoveSpellMods`.
    Success,
    /// The cast was refused, interrupted or cancelled: the charges are handed straight back, so a
    /// cast that never happened costs nothing. upstream: `Player::ResetSpellModsDueToCanceledSpell`.
    Cancelled,
    /// `prepare`'s cast-time fold: record what was spent and park the ledger for the rest of the
    /// cast, cashing in nothing yet. upstream: `SpellModRAII`'s `onlySave`.
    OnlySave,
}

/// What one cast's `m_UniqueTargetInfo` walk decided for its unit landing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent verdicts of the target walk, each read on its own by the landing"
)]
pub(crate) struct LandingPlan {
    /// The effects the caster's own entry carries (before the partially failed ones are
    /// dropped): every `TARGET_UNIT_CASTER` side's. upstream: the caster's `TargetInfo::effectMask`
    pub(crate) caster_mask: u8,
    /// The effects the cast's gathered unit lists carry. upstream: the union of the other
    /// `TargetInfo::effectMask`s
    pub(crate) target_mask: u8,
    /// Whether the caster's own entry (its caster-targeted effects) was struck: its
    /// `SpellHitResult` answered `SPELL_MISS_NONE` and some effect survived its immunities.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:909-946) for the
    /// caster's `TargetInfo`
    pub(crate) caster_struck: bool,
    /// "Not drop combopoints if negative spell and if any miss on enemy exist": a hostile spell
    /// one of whose non-caster entries was avoided leaves the combo points banked.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3768-3786)
    pub(crate) keep_combo: bool,
    /// The cast's flight, whose `Spell::finish` spends the combo points and casts the
    /// combo-granting triggers its landings raised (held under it meanwhile): as an instant
    /// resolves, or after a projectile's last landing.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3768-3789), reached from
    /// `Spell::cast` for an immediate spell and from `Spell::handle_delayed` (:3427-3434) for a
    /// `SPELL_STATE_TRAVELING` one
    pub(crate) flight: u64,
    /// Whether a target-side list gathered the caster as a unit: its caster-targeted effects then
    /// join that same entry (`AddUnitTarget` finds the guid already listed and ORs the masks in),
    /// and land with it in one `DoAllEffectOnTarget`.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:917-925)
    pub(crate) caster_gathered: bool,
    /// Whether this landing processes the caster's own entry. A projectile's caster entry has no
    /// flight (`timeDelay` 0) and is processed at launch, so the landings its bolts make on impact
    /// carry none of it. upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget`
    /// (:966-981) + `Spell::_handle_immediate_phase` (:3476-3484, "process self immediately")
    pub(crate) lands_caster_entry: bool,
}

/// `Spell::finish`'s combo-point verdict over a cast's avoided entries `missed`: whether a
/// player's combo spell keeps its points — only a non-positive spell does, and only when some
/// entry other than the caster's own missed.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3768-3786)
pub(crate) fn keeps_combo_points(
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    missed: &[(ObjectGuid, SpellMiss)],
) -> bool {
    !spells::is_positive_spell(spell) && missed.iter().any(|&(unit, _)| unit != caster)
}

/// A combo-granting proc cast held until after the finisher spends its points.
/// upstream: an entry of `Spell::m_TriggerSpells`.
pub(crate) struct DeferredComboTrigger {
    /// The unit that procced, and that will cast the trigger.
    pub(crate) holder: ObjectGuid,
    /// The trigger spell id (14157 Ruthlessness, 14189 Seal Fate).
    pub(crate) trigger: u32,
    /// The unit the combo point lands on.
    pub(crate) target: ObjectGuid,
    /// The aura that fired the proc, so the charge bookkeeping matches an inline cast.
    pub(crate) aura_spell: u32,
}

/// Which of its caster's `m_currentSpells` an untriggered cast takes at `Spell::Prepare`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3071-3072),
/// `Spell::GetCurrentContainer` (:6925-6934), `Spell::Spell` (:469, `m_ignoreConcurrentCasts`)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CastSlot {
    /// None: `m_ignoreConcurrentCasts` on anything but a channel. The cast is an event of its own.
    None,
    /// `CURRENT_MELEE_SPELL`.
    Melee,
    /// `CURRENT_AUTOREPEAT_SPELL`.
    AutoRepeat,
    /// `CURRENT_CHANNELED_SPELL`.
    Channel,
    /// `CURRENT_GENERIC_SPELL`.
    Generic,
}

impl CastSlot {
    /// The slot `spell` takes, `ignore_current_cast` being its `TRIGGERED_IGNORE_CURRENT_CASTED_SPELL`.
    pub(crate) fn of(spell: &spells::SpellTemplate, ignore_current_cast: bool) -> Self {
        let ignores = ignore_current_cast || spells::allows_cast_while_casting(spell);
        if ignores && !spells::is_channeled(spell) {
            Self::None
        } else if spells::is_next_melee_swing(spell) {
            Self::Melee
        } else if spells::is_auto_repeat(spell) {
            Self::AutoRepeat
        } else if spells::is_channeled(spell) {
            Self::Channel
        } else {
            Self::Generic
        }
    }

    /// Whether taking this slot breaks the cast in the generic slot: a generic cast does, a channel
    /// unless it may run beside one, and an auto-repeat spell only when flagged to. The running
    /// cast's own `SPELL_ATTR_EX4_ALLOW_CAST_WHILE_CASTING`, which the channel arm also asks, is
    /// answered by where that cast stands: one carrying it never holds the generic slot, it runs
    /// in [`CastState::beside_casts`]. The arm's slot is `UPSTREAM_BUGS.md` (A new channel breaks
    /// the generic cast only when an auto-repeat runs).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4225-4226,
    /// :4250-4261, :4270-4277)
    pub(crate) fn breaks_generic_cast(self, spell: &spells::SpellTemplate) -> bool {
        match self {
            Self::Generic => true,
            Self::Channel => !spells::allows_cast_while_casting(spell),
            Self::AutoRepeat => spells::cancels_auto_repeat(spell),
            Self::None | Self::Melee => false,
        }
    }

    /// Whether a timed cast in this slot runs beside the generic slot rather than in it.
    pub(crate) fn runs_beside_the_bar(self, spell: &spells::SpellTemplate) -> bool {
        match self {
            Self::None => true,
            Self::Channel => spells::allows_cast_while_casting(spell),
            Self::Melee | Self::AutoRepeat | Self::Generic => false,
        }
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent `Spell` trigger flags a timed cast carries to its completion \
              (channel-only, pet cast, no proc, hidden, no hit roll, no costs)"
)]
pub(crate) struct PendingCast {
    pub(crate) spell: u32,
    pub(crate) target: ObjectGuid,
    pub(crate) cost: u32,
    pub(crate) complete_at: Instant,
    pub(crate) item: Option<ItemCast>,
    pub(crate) item_target: Option<ObjectGuid>,
    /// Hits taken during the cast (each pushes the bar back less).
    pub(crate) pushbacks: u32,
    /// The full cast time — pushback never stretches the bar past a fresh one.
    pub(crate) cast_ms: u32,
    /// Ground-target destination `(x, y, z)` for a dest-area cast (carried across the cast
    /// bar so the area gathers around the point); `None` for ordinary casts.
    pub(crate) dest: Option<(f32, f32, f32)>,
    /// The cast's source location apart from its caster (`m_srcPos`), carried across the cast
    /// bar next to [`Self::dest`] and re-exposed in [`CastState::sources`] when the bar completes;
    /// `None` when the cast carries none.
    pub(crate) source: Option<(f32, f32, f32)>,
    /// The cast's `SpellCastTargets::m_targetMask`, which `CheckRange(false)` reads at completion
    /// to tell a location-only cast; `0` for a cast that names nothing.
    pub(crate) target_mask: u32,
    /// The cast is `TRIGGERED_CHANNEL_ONLY` ([`CastState::next_channel_only`]): its completion
    /// skips the reagent checks and only opens the channel.
    pub(crate) channel_only: bool,
    /// The cast is a pet's commanded cast (`TRIGGERED_PET_CAST`, [`CastState::next_pet_cast`]):
    /// a refusal when its bar runs out is reported to the controlling player through
    /// `SMSG_PET_CAST_FAILED`. upstream: `Spell::m_petCast` (Spell.cpp:474)
    pub(crate) pet_cast: bool,
    /// The cast carries `TRIGGERED_DO_NOT_PROC` ([`CastState::next_do_not_proc`]) to its
    /// completion. upstream: `Spell::m_doNotProc` (Spell.cpp:463), which outlives the bar
    pub(crate) do_not_proc: bool,
    /// The cast carries `TRIGGERED_HIDE_CAST_IN_COMBAT_LOG` ([`CastState::next_hide_in_combat_log`])
    /// to its completion's `SMSG_SPELL_GO`. upstream: `Spell::m_hideInCombatLog` (Spell.cpp:471)
    pub(crate) hide_in_combat_log: bool,
    /// The cast carries `TRIGGERED_IGNORE_HIT_CALCULATION`
    /// ([`CastState::ignore_hit_calculation`]) to its completion. upstream: `Spell::m_ignoreHitResult`
    /// (Spell.cpp:458)
    pub(crate) ignore_hit: bool,
    /// The cast carries `TRIGGERED_IGNORE_COSTS` ([`CastState::next_ignore_costs`]) to its
    /// completion: its reagents are not asked for. upstream: `Spell::m_ignoreCosts` (Spell.cpp:467)
    pub(crate) ignore_costs: bool,
    /// The cast carries `TRIGGERED_IGNORE_COOLDOWNS` ([`CastState::next_ignore_cooldowns`]) to its
    /// completion, whose `IsSpellReady` re-check it skips as its start's did. upstream:
    /// `Spell::m_ignoreCooldowns` (Spell.cpp:468), read by `Spell::CheckCast` (:4679)
    pub(crate) ignore_cooldowns: bool,
    /// The spell this cast is cast from (`CastSpell`'s `triggeredBy`,
    /// [`CastState::next_triggered_by`]), carried to its completion, where the auras it applies
    /// record it. upstream: `Spell::m_triggeredBySpellInfo` (Spell.cpp:396)
    pub(crate) triggered_by: Option<u32>,
}

/// The location half of a cast's `SpellCastTargets`: the source and destination points, and the
/// raw mask the client sent with them. A cast the server builds itself carries no client mask; its
/// mask is the bits its fields set, as upstream's `setUnitTarget` / `setDestination` /
/// `setSource` build one up.
///
/// upstream: classic/src/game/Spells/Spell.h `SpellCastTargets` (`m_srcPos`, `m_destPos`,
/// `m_targetMask`)
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct CastPoints {
    /// `m_srcPos`, for `TARGET_FLAG_SOURCE_LOCATION`.
    pub(crate) source: Option<(f32, f32, f32)>,
    /// `m_destPos`, for `TARGET_FLAG_DEST_LOCATION`.
    pub(crate) dest: Option<(f32, f32, f32)>,
    /// The mask the client sent (`CMSG_CAST_SPELL`); `None` for a server-built block.
    pub(crate) client_mask: Option<u16>,
}

impl CastPoints {
    /// The cast's `m_targetMask`: what the client sent, with the bit of every field the cast
    /// carries — a unit filled in from the selection adds `TARGET_FLAG_UNIT` exactly as
    /// `SpellCastTargets::setUnitTarget` does.
    /// upstream: classic/src/game/Spells/Spell.h `SpellCastTargets::setUnitTarget`,
    /// `setDestination`, `setSource`, `setItemTarget`
    pub(crate) fn target_mask(&self, unit: bool, item: bool) -> u32 {
        /// upstream: SpellTargetDefines.h `TARGET_FLAG_UNIT`.
        const TARGET_FLAG_UNIT: u32 = 0x0002;
        /// upstream: SpellTargetDefines.h `TARGET_FLAG_ITEM`.
        const TARGET_FLAG_ITEM: u32 = 0x0010;
        let mut mask = u32::from(self.client_mask.unwrap_or(0));
        if unit {
            mask |= TARGET_FLAG_UNIT;
        }
        if item {
            mask |= TARGET_FLAG_ITEM;
        }
        if self.source.is_some() {
            mask |= spells::TARGET_FLAG_SOURCE_LOCATION;
        }
        if self.dest.is_some() {
            mask |= spells::TARGET_FLAG_DEST_LOCATION;
        }
        mask
    }
}

/// `Spell::CheckRange`'s location arms: a cast whose mask is EXACTLY `TARGET_FLAG_DEST_LOCATION`
/// is held to range, minimum range and line of sight to its destination, and one whose mask is
/// exactly `TARGET_FLAG_SOURCE_LOCATION` to its source. `strict` is `false` when a timed cast
/// completes, where a non-melee spell gains 10% of its maximum, at most three yards. The line of
/// sight rises from the caster's eye (`GetCollisionHeight`) to a yard above the point, and is
/// skipped for an `IsIgnoreLosSpell`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckRange` (:6224-6227 the tolerance,
/// :6252-6272 the location arms)
fn location_range_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target_mask: u32,
    points: &CastPoints,
    strict: bool,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// "no more than `MAX_SPELL_RANGE_TOLERANCE`". upstream: the `std::min(3.f, …)` literal.
    const MAX_SPELL_RANGE_TOLERANCE: f32 = 3.0;
    let point = if target_mask == spells::TARGET_FLAG_DEST_LOCATION {
        points.dest
    } else if target_mask == spells::TARGET_FLAG_SOURCE_LOCATION {
        points.source
    } else {
        None
    }?;
    let from = world.sim.map.get(caster).map(Entity::position)?;
    let (min_range, mut max_range) = world.spell_min_max_range(caster, spell, None);
    if !strict && !world.sim.dbc.spell_range_is_melee(spell.range_index) {
        max_range += MAX_SPELL_RANGE_TOLERANCE.min(max_range * 0.1);
    }
    let at = crate::entities::Position {
        x: point.0,
        y: point.1,
        z: point.2,
        ..from
    };
    let distance = super::distance_3d(&from, &at);
    if distance > max_range {
        return Some(Reason::OUT_OF_RANGE);
    }
    if min_range > 0.0 && distance < min_range {
        return Some(Reason::TOO_CLOSE);
    }
    if !super::select_attacking::is_ignore_los_spell(spell)
        && !world.point_within_los(&from, world.sim.object_collision_height(caster), &at, 1.0)
    {
        return Some(Reason::LINE_OF_SIGHT);
    }
    None
}

/// The item behind an item-triggered cast: what to consume, and whose prototype its readiness and
/// cooldown read their item overrides from ([`crate::items::ItemUseStore::slot_cooldowns`]).
///
/// upstream: `Spell::m_CastItem` + `WorldObject::IsSpellReady`'s / `Player::AddCooldown`'s
/// item-override rules.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ItemCast {
    /// The cast item's guid.
    pub(crate) item: ObjectGuid,
    /// The used slot's `item_template.spellcharges_N`. Non-zero means the use spends a charge;
    /// the SIGN decides only what happens at zero — negative is expendable (the item is destroyed),
    /// positive just stops working. `0` is a charge-less item, which spends nothing.
    pub(crate) base_charges: i32,
}

/// One triggered cast waiting out its cast time ([`CastState::delayed_triggered`]): everything the
/// `Spell` carried when it was started, which its landing is run with — what upstream's `Spell`
/// object keeps between `Spell::Prepare` and the `Spell::update` that casts it.
///
/// upstream: classic/src/game/Spells/Spell.h `Spell` (`m_targets`, `m_CastItem`,
/// `m_triggeredBySpellInfo`, `m_triggeredByAuraSpell`, `m_originalCasterGUID`, `m_doNotProc`,
/// `m_hideInCombatLog`, `m_ignoreHitResult`, `m_ignoreCosts`, `m_resetLeash`,
/// `m_currentBasePoints`)
#[expect(
    clippy::struct_excessive_bools,
    reason = "the independent per-cast `Spell` flags the landing is run with"
)]
pub(crate) struct DelayedTriggeredCast {
    /// The caster, on whose events the cast lives. upstream: `m_trueCaster->m_events`
    pub(crate) caster: ObjectGuid,
    /// The spell.
    pub(crate) spell: u32,
    /// The cast's target (the caster for a cast that names none).
    pub(crate) target: ObjectGuid,
    /// When the cast time has run out.
    pub(crate) lands_at: Instant,
    /// The cast item.
    pub(crate) item: Option<ItemCast>,
    /// The item target.
    pub(crate) item_target: Option<ObjectGuid>,
    /// The block's mask.
    pub(crate) target_mask: Option<u32>,
    /// The block's source and destination.
    pub(crate) points: super::cast_source::CastPoints,
    /// `triggeredByParent`.
    pub(crate) triggered_by: Option<u32>,
    /// The triggering aura's spell.
    pub(crate) triggered_by_aura: Option<u32>,
    /// The original caster.
    pub(crate) original_caster: Option<ObjectGuid>,
    /// The game object the cast is cast from, when it is.
    pub(crate) casting_object: Option<CastingObject>,
    /// The custom base points of a `CastCustomSpell`.
    pub(crate) base_points: Option<[Option<i32>; 3]>,
    /// `TRIGGERED_DO_NOT_PROC`.
    pub(crate) do_not_proc: bool,
    /// `TRIGGERED_HIDE_CAST_IN_COMBAT_LOG`.
    pub(crate) hide_in_combat_log: bool,
    /// `TRIGGERED_IGNORE_HIT_CALCULATION`.
    pub(crate) ignore_hit: bool,
    /// `TRIGGERED_IGNORE_COSTS`.
    pub(crate) ignore_costs: bool,
    /// `TRIGGERED_FORCE_COSTS`.
    pub(crate) force_costs: bool,
    /// `TRIGGERED_DO_NOT_RESET_LEASH`.
    pub(crate) no_leash_reset: bool,
}

/// One live channeled cast: what is being channeled at whom, and when it finishes.
pub(crate) struct SpellChannel {
    /// The channeled spell.
    pub(crate) spell: u32,
    /// The channel's target (also carries the applied aura).
    pub(crate) target: ObjectGuid,
    /// When the channel completes on its own.
    pub(crate) ends_at: Instant,
    /// What breaks it early (the `AURA_INTERRUPT_FLAG_*` bit space).
    pub(crate) interrupt_flags: u32,
    /// Whether damage pushes the remaining time back.
    pub(crate) pushback: bool,
    /// Hits taken so far (each pushes back less).
    pub(crate) pushbacks: u32,
    /// The channel was a triggered cast: it does not count as the caster "casting", so it holds no
    /// melee swing back. upstream: `Spell::m_IsTriggeredSpell` as read by
    /// `Unit::IsNonMeleeSpellCasted`.
    pub(crate) triggered: bool,
    /// The units the cast struck (`SPELL_MISS_NONE`), whose holders of the spell lose the time a
    /// pushback takes from the channel. upstream: `Spell::m_UniqueTargetInfo` as walked by
    /// `Spell::DelayedChannel`.
    pub(crate) struck: Vec<ObjectGuid>,
    /// Every unit and gameobject the cast listed, struck or avoided, whose creatures and objects
    /// the channel rewards for "cast spell X on Y" objectives when it runs its course.
    /// upstream: `Spell::m_UniqueTargetInfo` + `Spell::m_UniqueGOTargetInfo` as walked by
    /// `Spell::update` (:3680-3704).
    pub(crate) quest_targets: Vec<ObjectGuid>,
    /// The cast's `Spell::finish(true)`, held while the channel is open: run when the channel runs
    /// its course or is finished (`Unit::FinishSpell`), dropped when it is cancelled. `None` until
    /// the cast that opened the channel hands its finish over.
    /// upstream: the `SPELL_STATE_CHANNELING` `Spell`, which `Spell::handle_immediate` leaves
    /// unfinished (:3375-3376)
    pub(crate) finish: Option<ChannelFinish>,
}

/// What a channeled cast's `Spell::finish(true)` needs once its channel ends: the cast's explicit
/// target and the power it paid, and either the struck cast's avoider outcomes and combo verdict
/// or, for a cast every unit avoided, its avoiders.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3725-3811), run on channel end
pub(crate) struct ChannelFinish {
    /// The cast's explicit target, which the finish script is handed.
    pub(crate) target: ObjectGuid,
    /// The power paid (`m_powerCost`), which the discount-on-miss refund reads.
    pub(crate) cost: u32,
    /// Which finish the cast runs.
    pub(crate) tail: ChannelFinishTail,
}

/// The two `Spell::finish(true)` shapes a channel can hold: a cast that struck something
/// ([`finish_successful_cast`]) or one every unit avoided ([`finish_all_missed_tail`]).
pub(crate) enum ChannelFinishTail {
    /// A cast that struck something: its avoided targets' outcomes and its combo verdict.
    Struck {
        /// The avoided targets' outcomes (`TargetInfo::missCondition`), which the refund reads.
        misses: Vec<SpellMiss>,
        /// The cast's combo verdict and the flight its held combo triggers wait under.
        combo: FinishCombo,
    },
    /// A cast every unit avoided: its avoiders.
    AllMissed(Vec<(ObjectGuid, SpellMiss)>),
}

/// A live `SPELL_EFFECT_ADD_FARSIGHT` viewpoint — the far-sight dynamic object a player's camera is
/// bound to (Eye of Kilrogg, scrying spells). It has no per-tick work; it only times out, at which
/// point the bound camera resets and the visual is destroyed.
///
/// upstream: the far-sight `DynamicObject` (`Spell::EffectAddFarsight`), whose `m_aliveTime` drives
/// `DynamicObject::Update`'s self-deletion and the `Camera`'s `Event_RemovedFromWorld` reset.
pub(crate) struct FarsightFocus {
    /// The player whose camera is bound to this focus. upstream: the `DynamicObject`'s caster, the
    /// single viewer of a far-sight focus.
    pub(crate) caster: ObjectGuid,
    /// When the focus expires and is torn down. upstream: `DynamicObject::m_aliveTime`.
    pub(crate) ends_at: Instant,
}

/// One struck target of a projectile cast still in flight: the effects land on `lands_at`, after
/// the spell's `distance / speed` travel. The template is carried by value so the landing is
/// self-contained even if the spell store changes underneath it.
///
/// upstream: a `Spell::TargetInfo` with its `timeDelay`, processed by `Spell::handle_delayed`.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent `Spell`/`TargetInfo` flags carried to impact (triggered, reflected, \
              magnet, no leash reset)"
)]
pub(crate) struct TravelingLanding {
    pub(crate) caster: ObjectGuid,
    pub(crate) spell: spells::SpellTemplate,
    /// The original unit target (drives combo bookkeeping).
    pub(crate) primary: ObjectGuid,
    /// The target this landing applies to.
    pub(crate) struck: ObjectGuid,
    pub(crate) combo: u8,
    pub(crate) item_target: Option<ObjectGuid>,
    /// The item this cast came from, carried to impact so an aura applied on landing still records
    /// its source item. upstream: `Spell::m_CastItem`, which outlives the flight on the `Spell`.
    pub(crate) cast_item: Option<ObjectGuid>,
    /// The spell whose trigger effect launched this cast, carried to impact for the same reason as
    /// `cast_item`. upstream: `Spell::m_triggeredBySpellInfo`, which outlives the flight.
    pub(crate) triggered_by: Option<u32>,
    /// The aura that triggered this cast (a proc's, a periodic trigger's), carried to impact so the
    /// landing still files a stun or root in its triggered diminishing bucket and a script reading
    /// the triggering aura still finds it. upstream: `Spell::m_triggeredByAuraSpell`, which
    /// outlives the flight.
    pub(crate) triggered_by_aura: Option<u32>,
    /// The game object this cast is cast from, carried to impact so the landing still sees it.
    /// upstream: `Spell::m_trueCaster` / `Spell::GetCastingObject`, which outlive the flight.
    pub(crate) casting_object: Option<CastingObject>,
    /// The unit a relayed cast was cast on behalf of (`cast_triggered_for`), carried to impact so
    /// an aura the projectile lands is still calculated by it. upstream: `Spell::m_originalCasterGUID`,
    /// which outlives the flight on the `Spell` that `Spell::handle_delayed` finishes.
    pub(crate) original_caster: Option<ObjectGuid>,
    /// Whether this was a triggered cast, carried to impact. upstream: `Spell::m_IsTriggeredSpell`.
    pub(crate) triggered: bool,
    /// Whether this cast must not reset the victim's leash, carried to impact.
    /// upstream: `Spell::m_resetLeash`, which outlives the flight.
    pub(crate) no_leash_reset: bool,
    /// Whether this cast raises no procs (`TRIGGERED_DO_NOT_PROC`), carried to impact.
    /// upstream: `Spell::m_doNotProc`, which outlives the flight.
    pub(crate) do_not_proc: bool,
    /// This landing's position in a chain cast (`0` for the primary and for non-chain casts), which
    /// selects the effects that reach it. Fixed when the target list was built, so a projectile's
    /// flight cannot change which effects it carries. upstream: the target's `effectHitMask`.
    pub(crate) chain_index: u8,
    /// The effects whose own per-slot unit list held `struck` (for a reflected landing, the
    /// reflector's), fixed when the lists were built. upstream: the target's `effectMask`, the OR
    /// of the per-effect `targetMask`s that added it.
    pub(crate) slot_mask: u8,
    pub(crate) lands_at: Instant,
    /// This landing is a REFLECTED spell coming back at its own caster (`struck == caster`): it
    /// carries the spell's target effects, not its caster effects.
    /// upstream: `TargetInfo::missCondition == SPELL_MISS_REFLECT` with `reflectResult == NONE`.
    pub(crate) reflected: bool,
    /// The heartbeat-resist chance the launch-time hit roll memorised for this unit (`0..=10000`).
    /// upstream: `TargetInfo::heartbeatResistChance`
    pub(crate) heartbeat_chance: u32,
    /// Whether a spell magnet pulled the spell onto `struck`. upstream: `TargetInfo::magnet`
    pub(crate) magnet: bool,
    /// The cast's partially failed effect slots, fixed when it was cast; they reach no target.
    /// upstream: `Spell::m_partialApplicationMask`
    pub(crate) partial_mask: u8,
    /// The cast's target-walk verdicts, fixed when it was cast. upstream: the `TargetInfo`s of
    /// the one `Spell` that `Spell::handle_delayed` finishes
    pub(crate) plan: Option<LandingPlan>,
    /// When the projectile left its caster. upstream: `Spell::m_travellingStart`
    /// (`SetSpellStartTravelling`, Spell.cpp:3306)
    pub(crate) launched_at: Instant,
    /// What the target's entry rolled at launch, which decides what its arrival runs.
    /// upstream: `TargetInfo::missCondition` / `TargetInfo::effectMask`
    pub(crate) entry: LandingEntry,
    /// The cast's flight ([`CastState::flight`]): the script-value cell shared by all its landings,
    /// put in scope for the landing's `OnEffectExecute` / `OnHit` and written back after.
    /// upstream: `Spell::m_scriptValue`, which outlives the flight on the `Spell` that
    /// `Spell::handle_delayed` finishes.
    pub(crate) flight: Option<u64>,
}

/// What a projectile's [`TravelingLanding`] carries to its unit. Every `TargetInfo` of a delayed
/// spell other than the caster's own gets its `timeDelay`, whatever it rolled, and
/// `handle_delayed` processes it, and holds the cast's finish, until that delay is in.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:964-978) →
/// `Spell::handle_delayed` (:3393-3434) → `Spell::DoAllEffectOnTarget` (:1162-1166,
/// :1219-1230)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LandingEntry {
    /// A struck unit (or a reflected spell coming back): its effects land.
    Struck,
    /// An avoider: the miss arm runs on it — the hostile-cast engagement, its reactives, the
    /// avoidance procs, `OnHit(missInfo)` and the AI's `SpellHit` ([`finish_avoiders`]).
    Avoided(SpellMiss),
    /// An executionless entry (`effectMask` 0): `DoAllEffectOnTarget` returns at once, so its
    /// arrival runs nothing; it only holds the finish until it is due.
    Executionless,
}

/// A projectile's flying entry that is not struck, as [`MapState::queue_avoided_landings`] queues it.
///
/// upstream: classic/src/game/Spells/Spell.h `Spell::TargetInfo`
#[derive(Debug, Clone, Copy)]
pub(crate) struct FlyingEntry {
    pub(crate) unit: ObjectGuid,
    pub(crate) entry: LandingEntry,
    /// `TargetInfo::procReflect`: the unit rolled a reflect, so the entry is due half its flight
    /// later, whatever `SMSG_SPELL_GO` lists it under and whether or not it carries an effect.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1007-1009)
    pub(crate) turned_back: bool,
}

/// A projectile cast's gameobject target still in flight: its gameobject and lock effects run on
/// `object` at `lands_at`, after the flight from the caster to the object.
///
/// upstream: classic/src/game/Spells/Spell.h `Spell::GOTargetInfo` (`effectMask`, `timeDelay`),
/// filled by `Spell::AddGOTarget` (:1045-1089) and resolved by `Spell::handle_delayed`
/// (:3418-3427)
#[derive(Debug, Clone)]
pub(crate) struct GameObjectLanding {
    pub(crate) caster: ObjectGuid,
    pub(crate) spell: spells::SpellTemplate,
    /// The cast's explicit target: a traveling cast aimed at it is cancelled with it.
    pub(crate) primary: ObjectGuid,
    /// The gameobject the effects run on. upstream: `GOTargetInfo::targetGUID`.
    pub(crate) object: ObjectGuid,
    /// The cast's item target, which a lock effect's handler reads beside the object.
    pub(crate) item_target: Option<ObjectGuid>,
    /// The combo points the cast held on its target.
    pub(crate) combo: u8,
    /// The effect slots still to run on the object. upstream: `GOTargetInfo::effectMask`.
    pub(crate) mask: u8,
    /// Whether this was a triggered cast. upstream: `Spell::m_IsTriggeredSpell`.
    pub(crate) triggered: bool,
    /// What launched the cast, carried to impact.
    pub(crate) trigger: LandingTrigger,
    pub(crate) lands_at: Instant,
}

/// What launched a cast, carried to a delayed destination or gameobject execution so it lands
/// with the trigger the cast had: the `Spell` `handle_delayed` finishes is the one that launched
/// it.
///
/// upstream: `Spell::m_triggeredBySpellInfo`, `Spell::m_triggeredByAuraSpell`,
/// `Spell::m_trueCaster` / `Spell::GetCastingObject` and `Spell::m_scriptValue`, which outlive the
/// flight
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct LandingTrigger {
    /// The spell whose trigger effect (or triggering aura) launched the cast.
    /// upstream: `Spell::m_triggeredBySpellInfo`
    pub(crate) triggered_by: Option<u32>,
    /// The aura that triggered the cast (a proc's, a periodic trigger's).
    /// upstream: `Spell::m_triggeredByAuraSpell`
    pub(crate) triggered_by_aura: Option<u32>,
    /// The game object the cast is cast from. upstream: `Spell::GetCastingObject`
    pub(crate) casting_object: Option<CastingObject>,
    /// The cast's flight ([`CastState::flight`]): the script-value cell shared by all its
    /// landings. upstream: `Spell::m_scriptValue`
    pub(crate) flight: Option<u64>,
}

/// A projectile cast's destination execution still in flight: its `TARGET_TYPE_SPECIAL_DEST` and
/// `TARGET_TYPE_LOCATION_DEST` effects run at `center` on `lands_at`, after the flight from the
/// caster to the point.
///
/// upstream: classic/src/game/Spells/Spell.h `Spell::DestTargetInfo` (`effectMask`, `timeDelay`),
/// filled by `Spell::AddDestExecution`
#[derive(Debug, Clone)]
pub(crate) struct DestLanding {
    pub(crate) caster: ObjectGuid,
    pub(crate) spell: spells::SpellTemplate,
    /// The cast's explicit unit target: a traveling cast aimed at it is cancelled with it.
    pub(crate) primary: ObjectGuid,
    /// The cast's destination, fixed at launch. upstream: `m_targets.m_destPos`.
    pub(crate) center: crate::entities::Position,
    /// The destination the cast carried (`TARGET_FLAG_DEST_LOCATION`), put back in scope for the
    /// effect handlers that read it. upstream: `m_targets.m_destPos` with its target-mask bit.
    pub(crate) dest: Option<(f32, f32, f32)>,
    /// The combo points the cast held on its target. upstream: the caster's combo points the
    /// effect's `damage` was calculated with
    pub(crate) combo: u8,
    /// The destination effect slots still to run. upstream: `DestTargetInfo::effectMask`.
    pub(crate) mask: u8,
    /// Whether this was a triggered cast. upstream: `Spell::m_IsTriggeredSpell`.
    pub(crate) triggered: bool,
    /// What launched the cast, carried to impact.
    pub(crate) trigger: LandingTrigger,
    pub(crate) lands_at: Instant,
}

/// A reflected projectile still flying out to its reflector. upstream: a `TargetInfo` with
/// `procReflect` set.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PendingReflectProc {
    /// The spell's caster.
    pub(crate) caster: ObjectGuid,
    /// The unit that reflected it.
    pub(crate) reflector: ObjectGuid,
    /// The reflected spell.
    pub(crate) spell: u32,
    /// The caster reflected it back in turn ("full circle").
    pub(crate) full_circle: bool,
    /// When the projectile reaches the reflector.
    pub(crate) at: Instant,
}

/// The ten possess action-bar buttons for a possessed creature, built from its charm spells by list
/// position (`spells`, padded with 0 to `CREATURE_MAX_SPELLS`). The bar starts as
/// `InitEmptyActionBar` leaves it — slot 0 the constructor's `(0, ACT_DISABLED)`, the rest empty
/// `ACT_PASSIVE` buttons. Then per position: the hardcoded entry 2, or an empty position on a
/// melee-attacking creature, becomes the attack command; a passive spell stays off the bar (it is
/// cast on the creature instead); anything else — an empty position too — goes into its own slot as
/// a manual `ACT_PASSIVE` button, but only while that slot is still an empty spell button.
/// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::InitPossessCreateSpells`
/// (:9584-9601) over `InitEmptyActionBar` (:9535-9539) and the forced-slot `AddSpellToActionBar`
/// (:9653-9662)
pub(crate) fn possess_action_bar(
    spells: &[u32],
    is_passive: impl Fn(u32) -> bool,
    melee_attacking: bool,
) -> [u32; 10] {
    /// `COMMAND_ATTACK`, and the hardcoded spell id 2 a list uses to place it.
    /// upstream: `InitPossessCreateSpells` — `if (spells[x] == 2 || ...) SetActionBar(x,
    /// COMMAND_ATTACK, ACT_COMMAND)`.
    const COMMAND_ATTACK: u32 = 2;
    let mut bar = pets::PetActionBar::new_empty();
    for slot in 0..pets::ACTION_BAR_SLOTS {
        let spell = spells.get(slot).copied().unwrap_or(0);
        if spell == COMMAND_ATTACK || (spell == 0 && melee_attacking) {
            bar.set(slot, COMMAND_ATTACK, pets::act::COMMAND);
        }
        if !is_passive(spell) {
            bar.add_spell_at(slot, spell, pets::act::PASSIVE);
        }
    }
    bar.slots
}

/// Casts a spell the player commands through a possessed creature — the BWL Orb's Razorgore
/// casting Destroy Egg. The possess action bar offers the *creature's* spells, so the player's
/// spellbook is not consulted; the cast resolves AS the creature, through the creature's full
/// `SpellStart` path: a spell still on cooldown or locked out is refused, and the rest is held to
/// the creature cast checks, its power cost and its cast time. It takes the bar from what runs
/// there. `points` is the block's source and
/// destination: the player's target block is the creature's, so a ground-targeted spell keeps the
/// clicked point.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode`
/// (:389-391, `new Spell(caster, spellInfo, TRIGGERED_NONE)->SpellStart(&targets)`)
pub(crate) fn possessed_cast(
    world: &mut MapState,
    creature: ObjectGuid,
    spell_id: u32,
    target: Option<ObjectGuid>,
    points: &CastPoints,
) {
    let Some(spell) = world.sim.spell_store.get(spell_id).cloned() else {
        return;
    };
    // A gameobject-targeted script spell (Destroy Egg on a dragon egg) fires its effects against
    // the object directly — the unit cast pipeline is for unit targets.
    if let Some(go) = target
        && matches!(world.sim.map.get(go), Some(Entity::GameObject(_)))
    {
        cast_on_gameobject(world, creature, &spell, go);
        return;
    }
    let now = Instant::now();
    if !world.spell_ready(creature, &spell, None, now) {
        return;
    }
    // A `new Spell` waits on nothing: it takes the slot from the cast in the creature's hands.
    // upstream: `Spell::Prepare` (:3072)
    world.sim.cast.next_raw_cast = true;
    world.begin_creature_cast_timed_at(
        creature,
        spell_id,
        target.unwrap_or(creature),
        now,
        false,
        super::cast_source::CastPoints {
            dest: points.dest,
            source: points.source,
        },
    );
}

/// Fires a spell's script/dummy effects against a gameobject target — a possessed caster's
/// Destroy Egg counting a dragon egg. upstream: `Spell::EffectScriptEffect`/`EffectDummy` reached
/// with `spell->GetGOTarget()`.
pub(crate) fn cast_on_gameobject(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    go: ObjectGuid,
) {
    /// `SPELL_EFFECT_SCRIPT_EFFECT` / `SPELL_EFFECT_DUMMY`. upstream: SharedDefines.h.
    const EFFECT_SCRIPT_EFFECT: i32 = 77;
    const EFFECT_DUMMY: i32 = 3;
    if spell
        .effect
        .iter()
        .any(|&effect| effect == EFFECT_SCRIPT_EFFECT || effect == EFFECT_DUMMY)
    {
        // The struck object IS the cast's `Spell::GetGOTarget()` here, so a script that keys off it
        // sees the same thing the implicit-target path shows it. Restored after, like every other
        // per-cast scope. upstream: `Spell::gameObjTarget`.
        let previous = world.sim.cast.gameobject_target.replace(go);
        dispatch_spell_effect(world, spell.id, caster, go);
        world.sim.cast.gameobject_target = previous;
    }
}

/// Whether a charm aura on `caster` survives `cast` — `Some(param1)` when one does, carrying that
/// aura's mechanic (its effect's, else its spell's; `0` when it has neither), `None` when the cast
/// purges every charm, possess and area-charm aura (or the caster holds none). The three aura
/// types are walked in upstream's order, and the first aura that survives answers.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckSpellCancelsCharm` (:6123-6128) →
/// `Spell::CheckSpellCancelsAuraEffect` (:6100-6121)
fn charm_refusal_mechanic(
    world: &MapState,
    caster: ObjectGuid,
    cast: &spells::SpellTemplate,
) -> Option<u32> {
    surviving_aura_mechanic(
        world,
        caster,
        cast,
        &[
            auras::AURA_MOD_CHARM,
            auras::AURA_AOE_CHARM,
            auras::AURA_MOD_POSSESS,
        ],
    )
}

/// The first aura of the types `kinds` (walked in that order) on `caster` that `cast` does NOT
/// purge by the immunity it grants — `Some(param1)` carrying that aura's mechanic (its effect's,
/// else its spell's; `0` when it has neither) — or `None` when the cast purges every such aura (or
/// the caster holds none). An aura whose spell is unknown cannot be shown to be purged, so it
/// survives with no mechanic.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckSpellCancelsAuraEffect`
/// (:6100-6121), chained by `CheckSpellCancelsCharm/Stun/Silence/Pacify/Fear/Confuse`
/// (:6123-6156)
fn surviving_aura_mechanic(
    world: &MapState,
    caster: ObjectGuid,
    cast: &spells::SpellTemplate,
    kinds: &[u32],
) -> Option<u32> {
    kinds.iter().find_map(|&kind| {
        world
            .sim
            .aura
            .book
            .of(caster)
            .iter()
            .filter(|aura| aura.modifiers.iter().any(|&(held, ..)| held == kind))
            .find_map(|aura| {
                let Some(source) = world.sim.spell_store.get(aura.spell) else {
                    return Some(0);
                };
                if spell_cancels_aura_effect(cast, source, kind) {
                    return None;
                }
                let effect_mechanic = source
                    .apply_aura
                    .iter()
                    .position(|&applied| applied == kind)
                    .and_then(|slot| source.effect_mechanic.get(slot).copied())
                    .unwrap_or(0);
                Some(if effect_mechanic == 0 {
                    source.mechanic
                } else {
                    effect_mechanic
                })
            })
    })
}

/// `Spell::CheckCasterAuras`' crowd-control chain for a player's cast: the first state that holds
/// the caster and that `cast` does not purge refuses it, in upstream's precedence — stunned,
/// silenced (a `SPELL_PREVENTION_TYPE_SILENCE` spell), pacified (a `SPELL_PREVENTION_TYPE_PACIFY`
/// spell), fleeing, confused — as `(reason, param1)`, `param1` the refusing aura's mechanic.
/// A caller sends `SPELL_FAILED_PREVENTED_BY_MECHANIC` with `param1` whenever it is non-zero, the
/// state's own reason otherwise.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCasterAuras` (:6083-6099)
pub(crate) fn caster_cc_refusal(
    world: &MapState,
    caster: ObjectGuid,
    cast: &spells::SpellTemplate,
) -> Option<(crate::spells::CastFailure, u32)> {
    use crate::spells::CastFailure as Reason;
    let book = &world.sim.aura.book;
    let held = |kinds: &[u32]| kinds.iter().any(|&kind| book.has_kind(caster, kind));
    let chain: [(bool, &[u32], Reason); 5] = [
        (true, &[auras::AURA_MOD_STUN], Reason::STUNNED),
        (
            cast.prevention_type == spells::SPELL_PREVENTION_TYPE_SILENCE,
            &[auras::AURA_MOD_SILENCE, auras::AURA_MOD_PACIFY_SILENCE],
            Reason::SILENCED,
        ),
        (
            cast.prevention_type == spells::SPELL_PREVENTION_TYPE_PACIFY,
            &[auras::AURA_MOD_PACIFY, auras::AURA_MOD_PACIFY_SILENCE],
            Reason::PACIFIED,
        ),
        (true, &[auras::AURA_MOD_FEAR], Reason::FLEEING),
        (true, &[auras::AURA_MOD_CONFUSE], Reason::CONFUSED),
    ];
    chain
        .into_iter()
        .filter(|&(applies, kinds, _)| applies && held(kinds))
        .find_map(|(_, kinds, reason)| {
            surviving_aura_mechanic(world, caster, cast, kinds).map(|mechanic| (reason, mechanic))
        })
}

/// `TARGET_UNIT_FRIEND`. upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget`
const TARGET_UNIT_FRIEND: u32 = 21;
/// `TARGET_UNIT_PARTY`. upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget`
const TARGET_UNIT_PARTY: u32 = 35;
/// `TARGET_UNIT_FRIEND_AND_PARTY`. upstream: classic/src/game/Spells/SpellTargetDefines.h
/// `SpellTarget`
const TARGET_UNIT_FRIEND_AND_PARTY: u32 = 37;
/// `TARGET_LOCATION_CASTER_TARGET_POSITION` — a location enumerator, but one measured from the
/// cast's unit target, so it needs that unit just as much as the unit modes do.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget`
const TARGET_LOCATION_CASTER_TARGET_POSITION: u32 = 53;
/// `TARGET_UNIT_RAID`. upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget`
const TARGET_UNIT_RAID: u32 = 57;

/// Whether an implicit-target enumerator resolves against the cast's named unit (as opposed to the
/// caster, a location, an area sweep, or a script-picked unit).
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsUnitTargetTarget`
const fn is_unit_target_target(target: u32) -> bool {
    matches!(
        target,
        spells::TARGET_UNIT_ENEMY
            | spells::TARGET_UNIT
            | TARGET_UNIT_FRIEND
            | spells::TARGET_UNIT_FRIEND_CHAIN_HEAL
            | TARGET_UNIT_PARTY
            | TARGET_UNIT_RAID
            | TARGET_UNIT_FRIEND_AND_PARTY
            | TARGET_LOCATION_CASTER_TARGET_POSITION
    )
}

/// Whether the client leaves this spell's unit slot empty even though the spell still needs a unit:
/// the client picks the cast's target flags from effect 0's target A alone, so a spell that names a
/// non-unit there (Arcane Missiles' channel aura on the caster) but a unit in any later slot —
/// effect 1/2's target A, or any of the three target Bs — arrives with nothing in the unit slot and
/// the server has to supply one. 36 of the 1.12 spells qualify, among them Arcane Missiles ranks
/// 1-8 (5143-5145, 8416-8417, 10211-10212, 25345).
///
/// upstream: classic/src/game/Spells/SpellMgr.h `HasMissingTargetFromClient`
pub(crate) fn has_missing_target_from_client(spell: &spells::SpellTemplate) -> bool {
    // The client only checks effect 0 target A.
    if spell
        .implicit_target_a
        .first()
        .copied()
        .is_some_and(is_unit_target_target)
    {
        return false;
    }
    spell
        .implicit_target_a
        .iter()
        .skip(1)
        .chain(spell.implicit_target_b.iter())
        .copied()
        .any(is_unit_target_target)
}

/// Whether this cast reaches the spell-magnet check at all: upstream runs it only from
/// `SetTargetMap`'s `TARGET_UNIT_ENEMY` case (unconditionally) and its `TARGET_UNIT` case (only
/// when the cast is NOT an assist — `!CanAssistSpell(target)`). Every other enumerator — the area
/// sweeps, the caster-targeted rows, the script picks — never magnetises, which is why an area
/// cannot be swallowed by a Grounding Totem.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap`
/// (`case TARGET_UNIT` :2114-2123 / `case TARGET_UNIT_ENEMY` :2145-2153)
fn magnet_admits_target_mode(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
) -> bool {
    let mut modes = spell
        .implicit_target_a
        .iter()
        .chain(spell.implicit_target_b.iter());
    if modes.clone().any(|&mode| mode == spells::TARGET_UNIT_ENEMY) {
        return true;
    }
    modes.any(|&mode| mode == spells::TARGET_UNIT) && !world.spell_assist_admits(caster, target)
}

/// The unit a cast of `spell` lands on once the server has filled in the target the client could
/// not name: the caster's own current target for a [`has_missing_target_from_client`] spell,
/// otherwise whatever the cast already named.
///
/// A caster with nothing targeted leaves the cast untouched, mirroring
/// `SpellCastTargets::setUnitTarget(nullptr)`, which returns without clearing anything.
///
/// The reference overwrites the packet's unit slot outright; here the substitution is confined to a
/// cast that named no unit, because [`begin_cast`] is the single entry point for casts the
/// reference reaches through several: the client cast and the item-use cast, which both fill in,
/// and the bot / charmed-player / script casts, which name their unit directly and never do. The
/// two are the same behaviour at both fill-in sites — for every spell in the set effect 0's target A
/// is by definition not a unit target, so the client packs no unit guid and the slot is always
/// empty when the substitution is reached.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode`
/// (`if (HasMissingTargetFromClient(spellInfo)) targets.setUnitTarget(mover->GetTarget());`), and
/// the same pair in classic/src/game/Entities/Player.cpp `Player::CastItemUseSpell`
fn client_cast_target(
    spell: &spells::SpellTemplate,
    client_target: Option<ObjectGuid>,
    caster_target: Option<ObjectGuid>,
) -> Option<ObjectGuid> {
    match (client_target, caster_target) {
        (None, Some(current)) if has_missing_target_from_client(spell) => Some(current),
        _ => client_target,
    }
}

/// The unit `caster` currently has targeted: the guid in `UNIT_FIELD_TARGET` — for a player, the
/// selection their `CMSG_SET_SELECTION` set — resolved to a unit still on this map, and `None` when
/// it names nothing, a departed guid, or a gameobject.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetTarget`
fn caster_target(world: &MapState, caster: ObjectGuid) -> Option<ObjectGuid> {
    world
        .sim
        .selections
        .get(&caster)
        .copied()
        .filter(|&target| {
            matches!(
                world.sim.map.get(target),
                Some(Entity::Player(_) | Entity::Creature(_))
            )
        })
}

/// Whether the MAP refuses a mount cast: a dungeon whose `instance_template.mountallowed` is 0.
/// A continent always allows one, and an Ahn'Qiraj mount inside AQ40 is exempted from the check
/// entirely (`isAQ40Mounted` short-circuits it upstream, which is what lets the AQ40 mounts work in
/// a raid instance where every other mount is refused).
///
/// upstream: classic/src/game/Spells/Spell.cpp [`Spell::CheckCast`] (:5793-5799) over
/// classic/src/game/Maps/Map.cpp [`Map::IsMountAllowed`]
pub(super) const fn map_refuses_mount(is_dungeon: bool, mount_allowed: bool, aq40: bool) -> bool {
    !aq40 && is_dungeon && !mount_allowed
}

/// `IsInDisallowedMountForm`: any shapeshift form except none, the three warrior stances,
/// shadowform and stealth — the forms a mount (or a flight master) refuses.
///
/// upstream: classic/src/game/Entities/Unit.h `Unit::IsInDisallowedMountForm` (:2025-2030) over
/// classic/src/game/Spells/SpellDefines.h `ShapeshiftForm` (:456-472)
pub(crate) const fn is_in_disallowed_mount_form(form: u8) -> bool {
    const FORM_NONE: u8 = 0x00;
    const FORM_BATTLESTANCE: u8 = 0x11;
    const FORM_DEFENSIVESTANCE: u8 = 0x12;
    const FORM_BERSERKERSTANCE: u8 = 0x13;
    const FORM_SHADOW: u8 = 0x1C;
    const FORM_STEALTH: u8 = 0x1E;
    !matches!(
        form,
        FORM_NONE
            | FORM_BATTLESTANCE
            | FORM_DEFENSIVESTANCE
            | FORM_BERSERKERSTANCE
            | FORM_SHADOW
            | FORM_STEALTH
    )
}

/// `Spell::CheckCast`'s `SPELL_EFFECT_FEED_PET` arm, whole: a non-player caster or a missing item
/// target is `SPELL_FAILED_BAD_TARGETS`, no pet is `SPELL_FAILED_NO_PET`, food outside the family's
/// `CreatureFamily.petFoodMask` is `SPELL_FAILED_WRONG_PET_FOOD`, food more than 14 levels under the
/// pet is `SPELL_FAILED_FOOD_LOWLEVEL`, and a pet in combat is `SPELL_FAILED_AFFECTING_COMBAT` — in
/// that order, so the reason byte matches when several hold.
///
/// Note what is NOT here: the pet's aliveness. Upstream keeps that gate in the effect
/// (`Spell::EffectFeedPet`'s `if (!pet->IsAlive()) return;`), so feeding a corpse still *casts* —
/// it just does nothing. Replicated as-is.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5344-5368)
pub(super) fn feed_pet_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    item_target: Option<ObjectGuid>,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// `SPELL_EFFECT_FEED_PET`. upstream: SharedDefines.h.
    const FEED_PET: i32 = 101;
    if !spell.effect.contains(&FEED_PET) {
        return None;
    }
    // `m_caster->GetTypeId() != TYPEID_PLAYER` and `!m_targets.getItemTarget()` are both
    // BAD_TARGETS. An item guid that names nothing in the caster's bags is the latter.
    let Some(Entity::Player(player)) = world.sim.map.get(caster) else {
        return Some(Reason::BAD_TARGETS);
    };
    let Some(food) =
        item_target.and_then(|guid| player.items.iter().find(|item| item.guid == guid))
    else {
        return Some(Reason::BAD_TARGETS);
    };
    let Some(pet) = world.sim.controlled.active_pet_of(caster) else {
        return Some(Reason::NO_PET);
    };
    // A food entry with no `item_template` row has no `FoodType`, which `Pet::HaveInDiet` reads as
    // "not food" — the same WRONG_PET_FOOD it gives a beast the food is off-diet for.
    let info = world.sim.loot_state.store.item_info(food.entry);
    let family = match world.sim.map.get(pet) {
        Some(Entity::Creature(creature)) => creature.family,
        _ => 0,
    };
    if !pets::have_in_diet(
        world.sim.dbc.pet_food_mask(family),
        info.map_or(0, |info| u32::from(info.food_type)),
    ) {
        return Some(Reason::WRONG_PET_FOOD);
    }
    if pets::food_benefit_level(
        u32::from(world.sim.unit_level(pet)),
        info.map_or(0, |info| info.item_level),
    ) == 0
    {
        return Some(Reason::FOOD_LOWLEVEL);
    }
    if world.sim.melee.state.contains_key(&pet) {
        return Some(Reason::AFFECTING_COMBAT);
    }
    None
}

/// Whether `pet` can take `spell` as an active (bar-occupying) ability: at most
/// `ACTIVE_SPELLS_MAX` distinct spell CHAINS, counting the incoming one. Passive spells are free —
/// they never reach the bar — and two ranks of the same ability collapse to one chain, so
/// upgrading Claw rank 3 to rank 4 costs no slot.
///
/// Upstream's counter starts at 1 (the incoming chain, pre-seeded into `chainstartstore[0]`) and
/// refuses once the distinct count would exceed four. Note that the incoming chain is compared
/// against the stored ones, so re-learning a chain the pet already has never adds to the count.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::CanTakeMoreActiveSpells` (:877-914) over
/// `ACTIVE_SPELLS_MAX` (Pet.h:150)
fn can_take_more_active_spells(world: &MapState, pet: ObjectGuid, spell: u32) -> bool {
    /// upstream: classic/src/game/Entities/Pet.h `ACTIVE_SPELLS_MAX` (:150).
    const ACTIVE_SPELLS_MAX: usize = 4;
    if world
        .sim
        .spell_store
        .get(spell)
        .is_some_and(spells::is_passive)
    {
        return true;
    }
    let Some(state) = world.sim.controlled.get(pet) else {
        return true;
    };
    let mut chains = vec![world.sim.spell_store.first_spell_in_chain(spell)];
    for &known in &state.spells {
        if world
            .sim
            .spell_store
            .get(known)
            .is_some_and(spells::is_passive)
        {
            continue;
        }
        let chain_start = world.sim.spell_store.first_spell_in_chain(known);
        if chains.contains(&chain_start) {
            continue;
        }
        chains.push(chain_start);
        if chains.len() > ACTIVE_SPELLS_MAX {
            return false;
        }
    }
    true
}

/// `Spell::CheckCast`'s two pet-teaching arms, `SPELL_EFFECT_LEARN_SPELL` aimed at
/// `TARGET_UNIT_CASTER_PET` (the warlock demon-training wrappers) and `SPELL_EFFECT_LEARN_PET_SPELL`
/// (the beast-training ranks), which are byte-identical bodies upstream.
///
/// The ladder, in upstream's order so the reason byte matches when several hold: no pet is
/// `SPELL_FAILED_NO_PET`, an unknown trigger spell `SPELL_FAILED_NOT_KNOWN`, a fifth distinct
/// ability chain `SPELL_FAILED_TOO_MANY_SKILLS`, a spell above the pet's level
/// `SPELL_FAILED_LOWLEVEL`, and an unaffordable one `SPELL_FAILED_TRAINING_POINTS`.
///
/// Without this the trainer path charged the pet's training points at effect time no matter what
/// the balance was, and a fifth ability silently pushed one off the four-slot bar.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5391-5439)
pub(super) fn learn_pet_spell_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// `SPELL_EFFECT_LEARN_SPELL`. upstream: SharedDefines.h.
    const LEARN_SPELL: i32 = 36;
    /// `SPELL_EFFECT_LEARN_PET_SPELL`. upstream: SharedDefines.h.
    const LEARN_PET_SPELL: i32 = 57;
    // The first effect slot that teaches the caster's pet. `LEARN_SPELL` only counts when it is
    // aimed at the pet — aimed at a player it teaches the player and never reaches this arm.
    let slot = (0..spells::MAX_EFFECT_INDEX).find(|&i| {
        match spell.effect.get(i).copied().unwrap_or(0) {
            LEARN_SPELL => {
                spell.implicit_target_a.get(i).copied() == Some(spells::TARGET_UNIT_CASTER_PET)
            }
            LEARN_PET_SPELL => true,
            _ => false,
        }
    })?;
    let Some(pet) = world.sim.controlled.active_pet_of(caster) else {
        return Some(Reason::NO_PET);
    };
    let learn = spell.effect_trigger_spell.get(slot).copied().unwrap_or(0);
    let Some(learn_template) = world.sim.spell_store.get(learn) else {
        return Some(Reason::NOT_KNOWN);
    };
    if !can_take_more_active_spells(world, pet, learn) {
        return Some(Reason::TOO_MANY_SKILLS);
    }
    if learn_template.spell_level > u32::from(world.sim.unit_level(pet)) {
        return Some(Reason::LOWLEVEL);
    }
    if !world.has_tp_for_spell(pet, learn) {
        return Some(Reason::TRAINING_POINTS);
    }
    None
}

/// How a Tame Beast cast is refused. Upstream's arm answers `SPELL_FAILED_BAD_TARGETS` for the
/// first gate and `SPELL_FAILED_DONT_REPORT` for every other — the latter suppresses the cast-result
/// error entirely and sends `SMSG_PET_TAME_FAILURE` in its place, which is what puts the specific
/// red text ("That creature is not tameable", "That creature is too high level for you to tame") on
/// the client. Sending a cast-failure byte as well would double up the error.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast`'s `SPELL_EFFECT_TAMECREATURE` arm
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TameRefusal {
    /// `SPELL_FAILED_BAD_TARGETS`: reported the ordinary way, with no tame-failure packet.
    BadTargets,
    /// `SPELL_FAILED_DONT_REPORT` plus this `PetTameFailureReason` byte.
    Failure(u8),
}

/// `SPELL_EFFECT_TAMECREATURE`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:81).
pub(super) const TAME_CREATURE_EFFECT: i32 = 55;

/// `Spell::CheckCast`'s `SPELL_EFFECT_TAMECREATURE` arm, whole and in upstream's order, so the
/// reason the client shows matches when several gates hold at once.
///
/// Two callers, matching the two moments the arm runs upstream: [`begin_cast`] for a directly-cast
/// carrier of effect 55 (13481, the effect gate at the call site), and `tame_creature` — the
/// player chain's 1515 channel → 13535 dummy → the tame, where upstream reaches this arm through
/// the TRIGGERED 13481's own `CheckCast`. Gating only at `begin_cast` left the real chain wide
/// open: 1515 carries no effect 55, and 13481 is never `begin_cast` by a player.
///
/// A GM is exempted from the class and level gates (upstream's `gmmode`), which is what lets
/// `.npc tame` work on anything. Upstream additionally refuses a GM who lacks the `npc tame`
/// command with `PETTAME_UNKNOWNERROR`; that is a `ChatHandler::FindCommand` lookup against the
/// GM's own command table, and this port resolves GM command availability from `gm_level` at
/// dispatch rather than keeping a per-command table to interrogate here — so that gate has no
/// counterpart and is noted rather than faked.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5338-5389) over
/// classic/src/game/Entities/Creature.h `CreatureInfo::isTameable`
pub(super) fn tame_creature_refusal(
    world: &MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
) -> Option<TameRefusal> {
    /// `CLASS_HUNTER`. upstream: SharedDefines.h `Classes`.
    const CLASS_HUNTER: u8 = 3;
    // upstream: classic/src/game/Globals/SharedDefines.h `PetTameFailureReason`.
    const PETTAME_CREATUREALREADYOWNED: u8 = 3;
    const PETTAME_NOTTAMEABLE: u8 = 4;
    const PETTAME_ANOTHERSUMMONACTIVE: u8 = 5;
    const PETTAME_UNITSCANTTAME: u8 = 6;
    const PETTAME_TOOHIGHLEVEL: u8 = 9;

    // `!caster || caster is not a player || !tameTarget || tameTarget is a player` — all one
    // BAD_TARGETS, and the only gate here that is reported as a cast failure.
    let Some(Entity::Player(hunter)) = world.sim.map.get(caster) else {
        return Some(TameRefusal::BadTargets);
    };
    // A cast that named nobody has already been resolved to the caster itself by this point, so a
    // targetless Tame Beast lands here as "the target is a player" — upstream's own BAD_TARGETS.
    let Some(Entity::Creature(beast)) = world.sim.map.get(target) else {
        return Some(TameRefusal::BadTargets);
    };
    let (beast_level, beast_family, beast_type, beast_flags) = (
        beast.level,
        beast.family,
        beast.creature_type,
        beast.type_flags,
    );
    let (hunter_class, hunter_level) = (hunter.class, hunter.level);
    // `Player::IsGameMaster` — the `.gm on` toggle, which is where this port keeps GM mode.
    let gm = world.sim.gm.mode.contains(&caster);

    if hunter_class != CLASS_HUNTER && !gm {
        return Some(TameRefusal::Failure(PETTAME_UNITSCANTTAME));
    }
    // `target->IsPet() || target->HasCharmer()` — anything already under a commander, which is one
    // question for this port because a pet and a charmed unit share the controlled ledger.
    if world.sim.controlled.owner_of(target).is_some() {
        return Some(TameRefusal::Failure(PETTAME_CREATUREALREADYOWNED));
    }
    if beast_level > hunter_level && !gm {
        return Some(TameRefusal::Failure(PETTAME_TOOHIGHLEVEL));
    }
    // `isTameable()` — see [`pets::is_tameable`].
    if !pets::is_tameable(beast_type, beast_family, beast_flags) {
        return Some(TameRefusal::Failure(PETTAME_NOTTAMEABLE));
    }
    // `plrCaster->GetPetGuid() || plrCaster->HasCharm()`. Note this gate is NOT GM-exempt upstream.
    if world.sim.controlled.has_active_pet(caster) || world.sim.controlled.has_charm(caster) {
        return Some(TameRefusal::Failure(PETTAME_ANOTHERSUMMONACTIVE));
    }
    None
}

/// How a `SPELL_EFFECT_SUMMON_PET` cast is refused — Summon Imp/Voidwalker/…, and a hunter's
/// Call Pet. Two shapes, like the tame arm: an ordinary cast failure, or the silent
/// `SPELL_FAILED_DONT_REPORT` that puts an `SMSG_PET_TAME_FAILURE` byte on the client instead.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast`'s `SPELL_EFFECT_SUMMON_PET` arm
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SummonPetRefusal {
    /// A reported cast failure (`SPELL_FAILED_ALREADY_HAVE_CHARM` / `_ALREADY_HAVE_SUMMON`).
    Reported(crate::spells::CastFailure),
    /// `SPELL_FAILED_DONT_REPORT` plus this `PetTameFailureReason` byte.
    Failure(u8),
}

/// `Spell::CheckCast`'s `SPELL_EFFECT_SUMMON_PET` arm, in upstream's order.
///
/// Three gates, all answerable from live map state:
///
/// 1. anything charmed or possessed blocks the summon outright — `SPELL_FAILED_ALREADY_HAVE_CHARM`,
///    and note this is asked of EVERY class, before the hunter split;
/// 2. a hunter whose beast is out but DEAD gets the `PETTAME_DEAD` red text and no cast result;
/// 3. a pet already out (hunter or warlock) refuses with `SPELL_FAILED_ALREADY_HAVE_SUMMON`, unless
///    the spell carries `SPELL_ATTR_EX_DISMISS_PET_FIRST`, which is exactly what makes re-casting
///    Summon Imp while the Voidwalker is out replace it instead of erroring.
///
/// Without any of this a warlock re-casting a summon while a demon was out silently dismissed and
/// re-summoned it (paying the shard), and a hunter's Call Pet on a corpse-pet reported nothing.
///
/// The hunter arm then runs `Pet::TryLoadFromDB(m_caster)` — the `character_pet` read for the
/// owner's current-or-unstabled row — and refuses Call Pet with `SPELL_FAILED_NO_PET` (no row / no
/// such creature template / an untameable saved beast) or `PETTAME_DEAD` (the saved row's
/// `curhealth` is 0). `begin_cast` runs on the map task with no `.await`, so that read is answered
/// from the map's [`pets::SavedPets`] mirror rather than a live `SELECT`; see
/// [`MapState::try_load_pet_from_db`]. Note the arm passes **no** `mandatoryPetType` — that
/// parameter belongs to the stable-master call sites — so a warlock minion sitting at
/// `PET_SAVE_NOT_IN_SLOT` would satisfy a hunter's Call Pet here exactly as it does upstream.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5663-5697) +
/// classic/src/game/Entities/Pet.cpp `Pet::TryLoadFromDB` (:89)
pub(super) fn summon_pet_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> Option<SummonPetRefusal> {
    use crate::spells::CastFailure as Reason;
    /// `SPELL_EFFECT_SUMMON_PET`. upstream: SharedDefines.h.
    const SUMMON_PET: i32 = 56;
    /// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX_DISMISS_PET_FIRST` (:66).
    const SPELL_ATTR_EX_DISMISS_PET_FIRST: u32 = 0x0000_0001;
    /// `CLASS_HUNTER`. upstream: SharedDefines.h `Classes`.
    const CLASS_HUNTER: u8 = 3;
    /// upstream: classic/src/game/Globals/SharedDefines.h `PETTAME_DEAD` (:1901).
    const PETTAME_DEAD: u8 = 10;

    if !spell.effect.contains(&SUMMON_PET) {
        return None;
    }
    // `if (m_caster->HasCharm()) return SPELL_FAILED_ALREADY_HAVE_CHARM;`
    if world.sim.controlled.has_charm(caster) {
        return Some(SummonPetRefusal::Reported(Reason::ALREADY_HAVE_CHARM));
    }
    let dismiss_first = spell.attributes_ex & SPELL_ATTR_EX_DISMISS_PET_FIRST != 0;
    let hunter =
        matches!(world.sim.map.get(caster), Some(Entity::Player(p)) if p.class == CLASS_HUNTER);
    // The hunter arm asks `GetPet()` (a live creature) and splits on its health; every other class
    // asks only `GetPetGuid()`. Both land on the same registry lookup here.
    let pet = world.sim.controlled.active_pet_of(caster);
    if !hunter {
        // `else if (m_caster->GetPetGuid()) { if (!DISMISS_PET_FIRST) return ALREADY_HAVE_SUMMON; }`
        return (pet.is_some() && !dismiss_first)
            .then_some(SummonPetRefusal::Reported(Reason::ALREADY_HAVE_SUMMON));
    }
    if let Some(pet) = pet {
        if world.sim.map.get(pet).is_none_or(|p| p.health() == 0) {
            // `SendPetTameFailure(PETTAME_DEAD); return SPELL_FAILED_DONT_REPORT;`
            return Some(SummonPetRefusal::Failure(PETTAME_DEAD));
        }
        if !dismiss_first {
            return Some(SummonPetRefusal::Reported(Reason::ALREADY_HAVE_SUMMON));
        }
    }
    // `SpellCastResult result = Pet::TryLoadFromDB(m_caster);` — reached whether or not a pet is
    // already out, which is why the live-pet block above falls through instead of returning.
    match world.try_load_pet_from_db(caster, 0, 0, false, None) {
        // `if (result == SPELL_FAILED_TARGETS_DEAD) { SendPetTameFailure(PETTAME_DEAD); … }`
        pets::SavedPetLookup::TargetsDead => Some(SummonPetRefusal::Failure(PETTAME_DEAD)),
        // `if (result != SPELL_CAST_OK) return result;` — reported normally, not DONT_REPORT.
        pets::SavedPetLookup::NoPet | pets::SavedPetLookup::BadTargets => {
            Some(SummonPetRefusal::Reported(Reason::NO_PET))
        }
        // The mirror has not been seeded for this caster yet (see `pets::SavedPets`): refuse
        // nothing, exactly as the port behaved before the mirror existed.
        pets::SavedPetLookup::Ok(_) | pets::SavedPetLookup::Unknown => None,
    }
}

/// `Spell::CheckCast`'s `SPELL_EFFECT_SUMMON_DEAD_PET` (Revive Pet) arm. With a pet out, a living
/// one is `SPELL_FAILED_ALREADY_HAVE_SUMMON` and a corpse is admitted. With none, the stored beast
/// decides through `Pet::TryLoadFromDB`: nothing stored is `SPELL_FAILED_NO_PET`, a living one sends
/// `PETTAME_NOTDEAD` in place of a cast result, a dead one is admitted, and any other answer is
/// `SPELL_FAILED_UNKNOWN`. An owner whose rows are not mirrored yet is refused nothing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5621-5640)
pub(super) fn revive_pet_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> Option<SummonPetRefusal> {
    use crate::spells::CastFailure as Reason;
    /// `SPELL_EFFECT_SUMMON_DEAD_PET`. upstream: SharedDefines.h.
    const SUMMON_DEAD_PET: i32 = 109;
    /// upstream: classic/src/game/Globals/SharedDefines.h `PETTAME_NOTDEAD` (:1902).
    const PETTAME_NOTDEAD: u8 = 11;
    if !spell.effect.contains(&SUMMON_DEAD_PET) {
        return None;
    }
    if let Some(pet) = world.sim.controlled.active_pet_of(caster) {
        // `else if (pet->IsAlive()) return SPELL_FAILED_ALREADY_HAVE_SUMMON;`
        return world
            .sim
            .map
            .get(pet)
            .is_some_and(|body| body.health() > 0)
            .then_some(SummonPetRefusal::Reported(Reason::ALREADY_HAVE_SUMMON));
    }
    match world.try_load_pet_from_db(caster, 0, 0, false, None) {
        pets::SavedPetLookup::NoPet => Some(SummonPetRefusal::Reported(Reason::NO_PET)),
        // `SendPetTameFailure(PETTAME_NOTDEAD); return SPELL_FAILED_DONT_REPORT;`
        pets::SavedPetLookup::Ok(_) => Some(SummonPetRefusal::Failure(PETTAME_NOTDEAD)),
        pets::SavedPetLookup::BadTargets => Some(SummonPetRefusal::Reported(Reason::UNKNOWN)),
        pets::SavedPetLookup::TargetsDead | pets::SavedPetLookup::Unknown => None,
    }
}

/// `SPELL_ATTR_EX2_NO_ACTIVE_PETS`: a spell carrying it is refused while the caster has *any* pet —
/// out in the world, charmed, or merely stored in `character_pet`. This is the LAST thing
/// `Spell::CheckCast` does, after every per-effect arm, and it is where the "you already have a
/// pet, dismiss or abandon it first" red text on a second Tame Beast comes from.
///
/// The attribute is carried by fourteen spells in 1.12 — Tame Beast (1515), the twelve
/// `Tame <Beast>` quest spells, and Taming Lesson (23356) — and by **not one** of them is
/// `SPELL_EFFECT_TAMECREATURE` carried, so this cannot be folded into
/// [`tame_creature_refusal`]: that arm belongs to spell 13481, the triggered tame this channel
/// eventually casts.
///
/// Note the stored-pet arm treats `SPELL_FAILED_TARGETS_DEAD` — a saved beast whose `curhealth` is
/// `0` — the same as a healthy one. A dead stored pet still blocks a new tame.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5984-5999)
pub(super) fn no_active_pets_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> Option<u8> {
    /// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX2_NO_ACTIVE_PETS` (:118).
    const SPELL_ATTR_EX2_NO_ACTIVE_PETS: u32 = 0x0001_0000;
    /// upstream: classic/src/game/Globals/SharedDefines.h `PETTAME_ANOTHERSUMMONACTIVE`.
    const PETTAME_ANOTHERSUMMONACTIVE: u8 = 5;

    // `if (m_trueCaster->IsPlayer() && HasAttribute(SPELL_ATTR_EX2_NO_ACTIVE_PETS))`
    if !caster.is_player() || spell.attributes_ex2 & SPELL_ATTR_EX2_NO_ACTIVE_PETS == 0 {
        return None;
    }
    // `if (player->GetPetGuid() || player->HasCharm())`
    if world.sim.controlled.has_active_pet(caster) || world.sim.controlled.has_charm(caster) {
        return Some(PETTAME_ANOTHERSUMMONACTIVE);
    }
    // `result = Pet::TryLoadFromDB(player); if (result == TARGETS_DEAD || result == CAST_OK)`
    match world.try_load_pet_from_db(caster, 0, 0, false, None) {
        pets::SavedPetLookup::Ok(_) | pets::SavedPetLookup::TargetsDead => {
            Some(PETTAME_ANOTHERSUMMONACTIVE)
        }
        // `Unknown` is the un-seeded mirror (see `pets::SavedPets`): refuse nothing.
        pets::SavedPetLookup::NoPet
        | pets::SavedPetLookup::BadTargets
        | pets::SavedPetLookup::Unknown => None,
    }
}

/// `CMSG_CAST_SPELL`: a client's cast, with the target block it bound.
///
/// `targets.trade_item` is the block's `TARGET_FLAG_TRADE_ITEM` bit (with `TARGET_FLAG_ITEM`
/// clear): the item "guid" is then a trade-SLOT number, resolved against the partner's offer, and
/// the cast is held on the trade instead of running (see the trade arm in [`begin_cast`]). The
/// block's source and destination points ride the cast, with the raw mask `CheckRange` reads.
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode` →
/// classic/src/game/Spells/Spell.cpp `SpellCastTargets::read` (:237-280) and
/// `SpellCastTargets::Update` (:221-230 — `TARGET_FLAG_ITEM` first, `else if TARGET_FLAG_TRADE_ITEM`).
pub(crate) fn client_cast(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: u32,
    targets: &super::ClientCastTargets,
) {
    let target = targets.target;
    let item_target = targets.item_target;
    // A cast aimed at a corpse (the battleground insignia strip) remembers the body for its effect,
    // and is held to the spell's range from it here — the cast itself has no unit to measure to.
    // upstream: `SpellCastTargets::read`'s corpse guid; `Spell::CheckRange` against the corpse.
    match targets.corpse {
        Some(corpse) if target.is_none() => {
            if let Some(reason) = corpse_target_refusal(world, caster, spell, corpse) {
                send_cast_failure(world, caster, spell, reason, 0);
                return;
            }
            world.sim.cast.corpse_targets.insert(caster, corpse);
        }
        _ => {
            world.sim.cast.corpse_targets.remove(&caster);
        }
    }
    let points = CastPoints {
        source: targets.source,
        dest: targets.destination,
        client_mask: Some(targets.mask),
    };
    // A possessing player's cast belongs to its mover: a possessed PLAYER ignores the packet
    // outright; a possessed creature casts the spell itself when it knows it (and it is not
    // passive); otherwise the player casts it from its own spellbook, which `begin_cast` refuses
    // when the player does not know it either.
    // upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode`
    // (:317-356)
    if let Some(mover) = world.possessed_creature_of(caster) {
        if mover.is_player() {
            return;
        }
        let Some(passive) = world.sim.spell_store.get(spell).map(spells::is_passive) else {
            return;
        };
        let mover_knows = world
            .sim
            .controlled
            .get(mover)
            .is_some_and(|state| state.knows(spell));
        if mover_knows && !passive {
            possessed_cast(world, mover, spell, target, &points);
            return;
        }
    }
    if targets.trade_item {
        // The raw value is the slot; the item is whatever the partner placed there.
        let slot = item_target.map_or(0, ObjectGuid::raw);
        let resolved = trade_ops::trade_slot_item(world, caster, slot);
        begin_cast_with_trade_slot(
            world,
            caster,
            spell,
            target,
            None,
            resolved,
            points,
            Some(slot),
        );
    } else {
        begin_cast_with_trade_slot(
            world,
            caster,
            spell,
            target,
            None,
            item_target,
            points,
            None,
        );
    }
}

/// Whether a client cast aimed at `corpse` must be refused before it starts: the body must still
/// lie on this map (`SPELL_FAILED_BAD_TARGETS`) and within the spell's range of the caster, with
/// the usual 10% (at most three yards) of slack (`SPELL_FAILED_OUT_OF_RANGE`).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckRange` — the corpse arm, measured to
/// the body rather than to its owner, who is a ghost back at the graveyard by then.
fn corpse_target_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell_id: u32,
    corpse: ObjectGuid,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// "no more than `MAX_SPELL_RANGE_TOLERANCE`". upstream: the `std::min(3.f, …)` literal.
    const MAX_SPELL_RANGE_TOLERANCE: f32 = 3.0;
    let Some(body) = world.sim.corpse.corpse_or_bones(corpse) else {
        return Some(Reason::BAD_TARGETS);
    };
    let spell = world.sim.spell_store.get(spell_id)?;
    let from = world.sim.map.get(caster).map(Entity::position)?;
    let (_, max_range) = world.spell_min_max_range(caster, spell, None);
    let max_range = max_range + MAX_SPELL_RANGE_TOLERANCE.min(max_range * 0.1);
    if super::distance_3d(&from, &body.position) > max_range {
        return Some(Reason::OUT_OF_RANGE);
    }
    None
}

/// `Spell::CheckItems`' consumable arm: a spell cast from an `ITEM_CLASS_CONSUMABLE` item is
/// refused when no effect of it has anything to do — every `SPELL_EFFECT_HEAL` aims at a unit
/// already at full health (`SPELL_FAILED_ALREADY_AT_FULL_HEALTH`) and every
/// `SPELL_EFFECT_ENERGIZE` at a full pool of its power (`SPELL_FAILED_ALREADY_AT_FULL_POWER`), so
/// the potion and its cooldown are kept. One effect with work left lets the cast through (a
/// Rejuvenation Potion at full health still restores mana). An effect aimed at the caster's pet is
/// skipped, and every other effect reads the caster for `TARGET_UNIT_CASTER`, else the cast's unit
/// target. `None` when the cast may go on.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (the consumable arm,
/// :6467-6512)
fn consumable_full_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    item: ObjectGuid,
) -> Option<spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// `ITEM_CLASS_CONSUMABLE`. upstream: classic/src/game/Server/ItemPrototype.h.
    const ITEM_CLASS_CONSUMABLE: u8 = 0;
    /// `SPELL_EFFECT_HEAL` / `SPELL_EFFECT_ENERGIZE`. upstream: SpellEffectDefines.h.
    const EFFECT_HEAL: i32 = 10;
    const EFFECT_ENERGIZE: i32 = 30;
    /// `MAX_POWERS`. upstream: classic/src/game/Globals/SharedDefines.h `Powers`.
    const MAX_POWERS: i32 = 5;
    let consumable = match world.sim.map.get(caster) {
        Some(Entity::Player(player)) => player
            .items
            .iter()
            .any(|owned| owned.guid == item && owned.item_class == ITEM_CLASS_CONSUMABLE),
        _ => false,
    };
    if !consumable {
        return None;
    }
    let mut fail_reason = None;
    for (slot, &effect) in spell.effect.iter().enumerate() {
        let implicit = spell.implicit_target_a.get(slot).copied().unwrap_or(0);
        // "skip check, pet not required like checks".
        if implicit == spells::TARGET_UNIT_CASTER_PET {
            continue;
        }
        let unit = if implicit == spells::TARGET_UNIT_CASTER {
            caster
        } else {
            target
        };
        let Some(entity) = world.sim.map.get(unit) else {
            continue;
        };
        if effect == EFFECT_HEAL {
            if entity.health() == entity.max_health() {
                fail_reason = Some(Reason::ALREADY_AT_FULL_HEALTH);
                continue;
            }
            return None;
        }
        // Mana Potion, Rage Potion, Thistle Tea.
        if effect == EFFECT_ENERGIZE {
            let power = spell.misc_value.get(slot).copied().unwrap_or(-1);
            if !(0..MAX_POWERS).contains(&power)
                || world.unit_power_of(unit, power) == world.unit_max_power_of(unit, power)
            {
                fail_reason = Some(Reason::ALREADY_AT_FULL_POWER);
            } else {
                return None;
            }
        }
    }
    fail_reason
}

/// `Spell::CheckItems`' enchant arms for a cast aimed at the caster's own bags (not the trade
/// window): a `SPELL_EFFECT_ENCHANT_ITEM` or `SPELL_EFFECT_ENCHANT_ITEM_TEMPORARY` needs an item
/// target among the caster's items (`SPELL_FAILED_ITEM_GONE`), and the permanent enchant an item
/// whose `ItemLevel` reaches the spell's `baseLevel` (`SPELL_FAILED_LOWLEVEL`). `None` when the
/// cast may go on.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6665-6672, :6688-6691)
fn own_item_target_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    item_target: Option<ObjectGuid>,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// upstream: SharedDefines.h `SPELL_EFFECT_ENCHANT_ITEM`.
    const ENCHANT_ITEM: i32 = 53;
    /// upstream: SharedDefines.h `SPELL_EFFECT_ENCHANT_ITEM_TEMPORARY`.
    const ENCHANT_ITEM_TEMPORARY: i32 = 54;
    if !spell
        .effect
        .iter()
        .any(|&effect| matches!(effect, ENCHANT_ITEM | ENCHANT_ITEM_TEMPORARY))
    {
        return None;
    }
    let Some(Entity::Player(player)) = world.sim.map.get(caster) else {
        return None;
    };
    let item = item_target.and_then(|guid| player.items.iter().find(|item| item.guid == guid));
    for &effect in &spell.effect {
        match effect {
            ENCHANT_ITEM | ENCHANT_ITEM_TEMPORARY => {
                let Some(item) = item else {
                    return Some(Reason::ITEM_GONE);
                };
                if effect == ENCHANT_ITEM {
                    let item_level = world
                        .sim
                        .loot_state
                        .store
                        .item_info(item.entry)
                        .map_or(0, |info| info.item_level);
                    if item_level < spell.base_level {
                        return Some(Reason::LOWLEVEL);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Why `Spell::CheckItems` refused a cast: an ordinary failure reason (with the extra words its
/// `SMSG_CAST_RESULT` carries), or a `SPELL_EFFECT_CREATE_ITEM` product that has nowhere to go —
/// upstream's `SendEquipError` + `SPELL_FAILED_DONT_REPORT`, where the inventory error IS the
/// message and no cast result follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ItemsRefusal {
    /// A cast-result failure and its `param1` (the missing reagent's item id for
    /// `SPELL_FAILED_REAGENTS`, `0` otherwise); the rest of the tail is the template's, see
    /// [`cast_failure_packet`].
    Reason(crate::spells::CastFailure, u32),
    /// The `InventoryResult` the crafted item could not be stored with.
    Store(u8),
}

/// How many of `entry` a player carries where `Player::HasItemCount(entry, n)` looks with its
/// default `inBankAlso = false`: worn, backpack, keyring and equipped bags — never the bank.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::HasItemCount` (:8459)
fn carried_count(player: &crate::entities::Player, entry: u32) -> u32 {
    player.count_item_carried(entry)
}

/// `Spell::CheckItems`' equipped-item arm: with no item target, a player caster must wear an item
/// that fits the spell's `EquippedItemClass` (and the hand attributes), else the cast is refused
/// with the reason [`MapState::item_fit_to_spell_refusal`] names. A passive spell never reaches
/// `CheckItems`. The untriggered path reports the reason; `execute_cast` runs the same gate for a
/// triggered cast and answers `SPELL_FAILED_DONT_REPORT`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6536-6542), gated by
/// `Spell::CheckCast`'s `if (!IsPassiveSpell(m_spellInfo))` (:5119)
fn equipped_item_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    item_target: Option<ObjectGuid>,
) -> Option<crate::spells::CastFailure> {
    if !caster.is_player() || item_target.is_some() || spells::is_passive(spell) {
        return None;
    }
    world.item_fit_to_spell_refusal(caster, spell)
}

/// `Spell::CheckItems`' reagent and totem arms, the half of it `IgnoreItemRequirements` skips: every
/// reagent must be carried in its count (outside the bank) and every named tool must be carried.
/// A reagent refusal names the missing reagent (`m_param1`); a tool refusal names nothing here, as
/// `SendCastResult` lists the tools off the template.
///
/// A cast item that is itself one of the reagents and is used up by this cast (an expendable on its
/// last charge, see [`cast_item_reagent`]) cannot also be one of the reagents it pays: it counts as
/// one more of that reagent, so a lone such item with a reagent count of one is refused.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6560-6614)
pub(crate) fn reagent_or_totem_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    item: Option<&ItemCast>,
) -> Option<(crate::spells::CastFailure, u32)> {
    use crate::spells::CastFailure as Reason;
    let Some(Entity::Player(player)) = world.sim.map.get(caster) else {
        return None;
    };
    for &(entry, count) in &spell.reagents {
        if entry == 0 {
            continue;
        }
        // "if CastItem is also spell reagent": "CastItem will be used up and does not count as
        // reagent". upstream: Spell.cpp `Spell::CheckItems` (:6571-6586)
        let count = count + u32::from(cast_item_reagent(world, caster, item, entry) == Some(true));
        if carried_count(player, entry) < count {
            // `m_param1 = itemid; return SPELL_FAILED_REAGENTS;` — the failure names the reagent.
            // upstream: Spell.cpp `Spell::CheckItems` (:6588-6592)
            return Some((Reason::REAGENTS, entry));
        }
    }
    // "check totem-item requirements (items presence in inventory)": every named tool must be
    // carried; the failure names them all.
    if spell
        .totems
        .iter()
        .any(|&tool| tool != 0 && carried_count(player, tool) == 0)
    {
        return Some((Reason::TOTEMS, 0));
    }
    None
}

/// Whether the cast item is the reagent `entry`: `None` when it is not (or there is no cast item),
/// else whether this cast uses it up, its template's charges for the spell being expendable
/// (`SpellCharges < 0`) with fewer than two left. `CheckItems` and `TakeReagents` ask the same
/// question, and a used-up cast item counts as one more of its reagent in both.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6571-6586),
/// `Spell::TakeReagents` (:4458-4470)
fn cast_item_reagent(
    world: &MapState,
    caster: ObjectGuid,
    item: Option<&ItemCast>,
    entry: u32,
) -> Option<bool> {
    let cast = item?;
    let Some(Entity::Player(player)) = world.sim.map.get(caster) else {
        return None;
    };
    let owned = player.items.iter().find(|owned| owned.guid == cast.item)?;
    (owned.entry == entry).then(|| cast.base_charges < 0 && owned.spell_charges.unsigned_abs() < 2)
}

/// `Spell::CheckItems`' reagent, totem, ranged-ammo and (at completion only) created-item arms, in
/// the reference's order. `None` when the cast may go on.
///
/// * reagents and totems are counted outside the bank (`HasItemCount`'s `inBankAlso = false`);
/// * a `SPELL_EFFECT_WEAPON_DAMAGE`/`_NOSCHOOL` ranged strike (Throw, Shoot Bow/Gun/Crossbow) needs
///   a ranged weapon (`SPELL_FAILED_EQUIPPED_ITEM`) and, for a bow/gun/crossbow, compatible ammo
///   (`SPELL_FAILED_NO_AMMO`); a thrown weapon is its own ammo and a wand needs none;
/// * `SPELL_EFFECT_CREATE_ITEM` is tested only once the cast is completing (`m_spellState !=
///   SPELL_STATE_TARGETING`) — the bags are checked for room for the product BEFORE any reagent or
///   power is taken, so a crafter with full bags keeps the materials.
///
/// The reagent and totem arms are skipped for a cast that ignores its item requirements
/// (`Spell::IgnoreItemRequirements`, see [`ignores_item_requirements`]); `item` is the cast item,
/// which [`reagent_or_totem_refusal`] counts as one more of its own reagent when it is used up.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6558-6662, :6729-6790)
pub(crate) fn check_items_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    item: Option<&ItemCast>,
    ignore_item_requirements: bool,
    completing: bool,
) -> Option<ItemsRefusal> {
    use crate::spells::CastFailure as Reason;
    /// `SPELL_EFFECT_WEAPON_DAMAGE_NOSCHOOL`. upstream: SharedDefines.h.
    const WEAPON_DAMAGE_NOSCHOOL: i32 = 17;
    /// `SPELL_EFFECT_CREATE_ITEM`. upstream: SharedDefines.h.
    const CREATE_ITEM: i32 = 24;
    /// `SPELL_EFFECT_WEAPON_DAMAGE`. upstream: SharedDefines.h.
    const WEAPON_DAMAGE: i32 = 58;
    if !matches!(world.sim.map.get(caster), Some(Entity::Player(_))) {
        return None;
    }
    // "check reagents (ignore triggered spells with reagents processed by original spell)".
    // upstream: Spell.cpp `Spell::CheckItems` (:6558-6560)
    if !ignore_item_requirements
        && let Some((reason, param1)) = reagent_or_totem_refusal(world, caster, spell, item)
    {
        return Some(ItemsRefusal::Reason(reason, param1));
    }
    for (slot, &effect) in spell.effect.iter().enumerate() {
        match effect {
            CREATE_ITEM if completing => {
                let entry = spell.item_type.get(slot).copied().unwrap_or(0);
                if entry == 0 {
                    continue;
                }
                let Some(info) = world.sim.loot_state.store.item_info(entry) else {
                    return Some(ItemsRefusal::Reason(Reason::ITEM_NOT_FOUND, 0));
                };
                // "playerTarget": the unit target when it is a player, else the caster.
                let receiver = if target.is_player() { target } else { caster };
                let rolled = spells::effect_count(
                    spell,
                    slot,
                    0,
                    world.spell_rank_level(caster),
                    &mut rand::rng(),
                );
                let count = super::create_item_count(rolled, Some(info.stack_size));
                if let Err(code) = world.store_new_item_plan(receiver, entry, count, None, &[]) {
                    return Some(ItemsRefusal::Store(code));
                }
            }
            WEAPON_DAMAGE | WEAPON_DAMAGE_NOSCHOOL
                if super::weapon_attack_type(spell) == super::WeaponAttackType::Ranged =>
            {
                match world.ranged_shot_cost(caster) {
                    None => return Some(ItemsRefusal::Reason(Reason::EQUIPPED_ITEM, 0)),
                    Some(super::RangedShotDraw::Ammo)
                        if world.ranged_ammo_to_spend(caster).is_none() =>
                    {
                        return Some(ItemsRefusal::Reason(Reason::NO_AMMO, 0));
                    }
                    Some(_) => {}
                }
            }
            _ => {}
        }
    }
    None
}

/// The `SMSG_CAST_RESULT` refusing `spell_id` for `caster`, shaped the way the reference's
/// `Spell::SendCastResult` shapes it from the spell's own template:
///
/// * a spell carrying `SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE` is answered with the five-byte
///   OK form — the failure is not reported at all;
/// * a passive spell's reason byte is replaced by `SPELL_FAILED_DONT_REPORT`, while the extras the
///   ORIGINAL reason calls for still follow it;
/// * the per-reason tail: the permanent-cooldown flag for `NOT_READY` on a cooldown-on-event spell,
///   the spell focus, the named totems, the equipped item class and subclass mask, the exotic-ammo
///   mask, `param1` for `REAGENTS` (the missing reagent's item id) and `PREVENTED_BY_MECHANIC`, and
///   the literal `0` of `MIN_SKILL`.
///
/// `param1` is the reference's `m_param1`, meaningful only for the two reasons that write it. An
/// unknown spell id carries no template, so it takes only the `param1` words.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3844-3899)
pub(crate) fn cast_failure_packet(
    world: &MapState,
    caster: ObjectGuid,
    spell_id: u32,
    reason: spells::CastFailure,
    param1: u32,
) -> (wire::ServerOpcode, Vec<u8>) {
    use crate::spells::CastFailure as Reason;
    let template = world.sim.spell_store.get(spell_id);
    if template.is_some_and(|spell| {
        spell.attributes_ex2 & spells::SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE != 0
    }) {
        return update::cast_result_ok(spell_id);
    }
    let mut extras = Vec::new();
    match reason {
        Reason::NOT_READY => {
            if let Some(spell) = template
                && spell.attributes & spells::SPELL_ATTR_COOLDOWN_ON_EVENT != 0
            {
                extras.push(u32::from(world.sim.cooldown_state.on_permanent_cooldown(
                    caster,
                    spell_id,
                    Instant::now(),
                )));
            }
        }
        Reason::REQUIRES_SPELL_FOCUS => {
            extras.extend(template.map(|spell| spell.requires_spell_focus));
        }
        Reason::TOTEMS => {
            if let Some(spell) = template {
                extras.extend(spell.totems.iter().copied().filter(|&tool| tool != 0));
            }
        }
        Reason::EQUIPPED_ITEM_CLASS
        | Reason::EQUIPPED_ITEM_CLASS_MAINHAND
        | Reason::EQUIPPED_ITEM_CLASS_OFFHAND => {
            if let Some(spell) = template {
                extras.push(spell.equipped_item_class.cast_unsigned());
                extras.push(spell.equipped_item_subclass_mask);
            }
        }
        Reason::NEED_EXOTIC_AMMO => {
            extras.extend(template.map(|spell| spell.equipped_item_subclass_mask));
        }
        Reason::REAGENTS | Reason::PREVENTED_BY_MECHANIC => extras.push(param1),
        Reason::MIN_SKILL => extras.push(0),
        _ => {}
    }
    let reported = if template.is_some_and(spells::is_passive) {
        Reason::DONT_REPORT
    } else {
        reason
    };
    update::cast_result_fail(spell_id, reported, &extras)
}

/// Sends [`cast_failure_packet`] to `caster`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3844-3899)
pub(crate) fn send_cast_failure(
    world: &MapState,
    caster: ObjectGuid,
    spell_id: u32,
    reason: spells::CastFailure,
    param1: u32,
) {
    let (opcode, body) = cast_failure_packet(world, caster, spell_id, reason, param1);
    world.send_raw(caster, opcode, body);
}

/// Reports an [`ItemsRefusal`] the way the reference does: a cast result for an ordinary failure,
/// or — for a product with nowhere to go — the inventory error alone (`SPELL_FAILED_DONT_REPORT`).
/// Always `false`, the refused cast's answer.
fn refuse_items(
    world: &MapState,
    caster: ObjectGuid,
    spell_id: u32,
    refusal: ItemsRefusal,
) -> bool {
    match refusal {
        ItemsRefusal::Reason(reason, param1) => {
            send_cast_failure(world, caster, spell_id, reason, param1);
        }
        ItemsRefusal::Store(code) => world.inventory_fail(caster, code),
    }
    false
}

/// The cast-start half of `RemoveAurasOnCast`: a non-triggered cast that is not
/// `SPELL_ATTR_EX2_NOT_AN_ACTION` ends every `AURA_INTERRUPT_FLAG_ACTION` aura its caster holds.
/// Both cast entry points (`begin_cast` and the creature cast) are untriggered `Spell::Prepare`
/// calls, which is the whole of the reference's `!m_IsTriggeredSpell` guard.
///
/// A client cast from an item (`item_use`: `CMSG_USE_ITEM`'s `begin_cast`) first ends every
/// `AURA_INTERRUPT_FLAG_ITEM_USE` aura — Feign Death, Invisibility, the quest disguises — sparing
/// stealth and invisibility for an item spell that is `ALLOW_WHILE_STEALTHED`/`_INVISIBLE`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3040-3046)
pub(crate) fn remove_auras_on_prepare(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    item_use: bool,
) {
    let Some(spell) = world.sim.spell_store.get(spell_id).cloned() else {
        return;
    };
    if item_use {
        aura_state::remove_auras_on_cast(
            world,
            caster,
            aura_state::AURA_INTERRUPT_FLAG_ITEM_USE,
            &spell,
        );
    }
    if spell.attributes_ex2 & spells::SPELL_ATTR_EX2_NOT_AN_ACTION == 0 {
        aura_state::remove_auras_on_cast(
            world,
            caster,
            aura_state::AURA_INTERRUPT_FLAG_ACTION,
            &spell,
        );
    }
}

/// `Spell::SpellStart`'s "vanilla only location" pet dismissal: a spell carrying
/// `SPELL_ATTR_EX_DISMISS_PET_FIRST` unsummons the caster's pet with `PET_SAVE_NOT_IN_SLOT` the
/// moment its cast starts — every warlock summon, and Enslave Demon (1098/11725/11726), whose
/// charm therefore never finds a pet to park as temporarily unsummoned. `GetPet()` never answers a
/// charmed unit, so an enslaved demon in the pet slot is left alone. A player's pet is saved on
/// the way out; a creature's has no `character_pet` row to save.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:3060-3064)
pub(crate) fn dismiss_pet_on_spell_start(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) {
    /// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX_DISMISS_PET_FIRST` (:66).
    const SPELL_ATTR_EX_DISMISS_PET_FIRST: u32 = 0x0000_0001;
    if spell.attributes_ex & SPELL_ATTR_EX_DISMISS_PET_FIRST == 0 {
        return;
    }
    let Some(pet) = world.sim.controlled.active_pet_of(caster) else {
        return;
    };
    if world
        .sim
        .controlled
        .get(pet)
        .is_some_and(pets::Controlled::is_charmed)
    {
        return;
    }
    if caster.is_player() {
        world.save_pet_into_slot_and_dismiss(caster, pets::slot::NOT_IN_SLOT);
    } else {
        world.dismiss_pet(caster);
    }
}

/// Indoors/outdoors: a `SPELL_ATTR_ONLY_OUTDOORS` cast (Travel Form, Aquatic Form, the mounts,
/// Hurricane) is refused under a roof, and its `ONLY_INDOORS` mirror out in the open. The reference
/// gates the pair on the `VMap` indoor check being configured AND line-of-sight calculation being
/// enabled; here the equivalent is having nav loaded at all, so a `None` answer (no data, or a
/// failed query) admits the cast rather than guessing — the same fail-open
/// [`MapState::strip_outdoor_auras_if_indoors`] takes. A GM is exempt from both. The arm has no
/// triggered exemption, so a triggered player cast asks it too.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4709-4720)
pub(super) fn indoors_refusal(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> Option<spells::CastFailure> {
    if spell.attributes & (spells::SPELL_ATTR_ONLY_OUTDOORS | spells::SPELL_ATTR_ONLY_INDOORS) == 0
        || world.sim.gm.mode.contains(&caster)
    {
        return None;
    }
    let position = world.sim.map.get(caster).map(Entity::position)?;
    let indoors = world
        .nav
        .as_mut()
        .and_then(|nav| nav.is_indoors((position.x, position.y, position.z)))?;
    if spell.attributes & spells::SPELL_ATTR_ONLY_OUTDOORS != 0 && indoors {
        return Some(spells::CastFailure::ONLY_OUTDOORS);
    }
    if spell.attributes & spells::SPELL_ATTR_ONLY_INDOORS != 0 && !indoors {
        return Some(spells::CastFailure::ONLY_INDOORS);
    }
    None
}

/// A moving player may not start an auto-repeat spell, nor food or drink (whose aura the next
/// step would break). A falling-far Unstuck is spared, "to allow use it in falling case". The arm
/// has no triggered exemption.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4740-4747)
pub(super) fn moving_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> bool {
    /// `AURA_INTERRUPT_FLAG_STANDING_CANCELS`. upstream: SpellAuraDefines.h.
    const STANDING_CANCELS: u32 = 0x0004_0000;
    /// `MOVEFLAG_FALLINGFAR`. upstream: classic/src/game/Entities/Object.h (:717).
    const MOVEFLAG_FALLINGFAR: u32 = 0x0000_4000;
    /// `SPELL_EFFECT_STUCK`. upstream: SpellEffectDefines.h.
    const EFFECT_STUCK: i32 = 84;
    let flags = world
        .sim
        .movement_info
        .get(&caster)
        .map_or(0, |movement| movement.flags);
    let falling_unstuck = flags & MOVEFLAG_FALLINGFAR != 0 && spell.effect[0] == EFFECT_STUCK;
    flags & wire::MOVEFLAG_MASK_IS_MOVING != 0
        && !falling_unstuck
        && (spells::is_auto_repeat(spell) || spell.aura_interrupt_flags & STANDING_CANCELS != 0)
}

/// The override-class-script cast locks — "Loatheb Corrupted Mind and Nefarian class calls spell
/// failed". A player carrying an `SPELL_AURA_OVERRIDE_CLASS_SCRIPTS` (112) aura with the named
/// script id is refused by spell family: Corrupted Mind (script 4327, all four healer classes)
/// fizzles any heal / periodic-heal / dispel cast, Nefarian's druid call (3655) blocks
/// shapeshifting — the druid arm falls through into the healer check — and his warrior call (3654)
/// locks the stance. The reference's guard is `TYPEID_PLAYER` alone, so a triggered player cast
/// asks it too.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4764-4798) over
/// classic/src/game/Entities/Unit.h `Unit::HasOverrideScript`
pub(super) fn override_script_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> Option<spells::CastFailure> {
    /// `SPELL_AURA_OVERRIDE_CLASS_SCRIPTS`. upstream: SpellAuraDefines.h.
    const AURA_OVERRIDE_CLASS_SCRIPTS: u32 = 112;
    /// `SPELL_EFFECT_HEAL`. upstream: SharedDefines.h.
    const SPELL_EFFECT_HEAL: i32 = 10;
    /// `SPELL_EFFECT_DISPEL`. upstream: SharedDefines.h.
    const SPELL_EFFECT_DISPEL: i32 = 38;
    /// Nefarian's warrior class call — stance lock. upstream: `HasOverrideScript(3654)`.
    const SCRIPT_WARRIOR_STANCE_LOCK: i32 = 3654;
    /// Nefarian's druid class call — shapeshift lock. upstream: `HasOverrideScript(3655)`.
    const SCRIPT_DRUID_SHAPESHIFT_LOCK: i32 = 3655;
    /// Loatheb's Corrupted Mind — the healer-class heal/dispel lock.
    /// upstream: `HasOverrideScript(4327)`.
    const SCRIPT_CORRUPTED_MIND: i32 = 4327;
    let has_override = |script: i32| {
        world
            .sim
            .aura
            .book
            .of(caster)
            .iter()
            .flat_map(|aura| &aura.modifiers)
            .any(|&(kind, misc, _)| kind == AURA_OVERRIDE_CLASS_SCRIPTS && misc == script)
    };
    let is_shapeshift = spells::has_aura_kind(spell, auras::AURA_MOD_SHAPESHIFT);
    let is_heal_or_dispel = spell.effect.contains(&SPELL_EFFECT_HEAL)
        || spells::has_aura_kind(spell, auras::AURA_PERIODIC_HEAL)
        || spell.effect.contains(&SPELL_EFFECT_DISPEL);
    match spell.family_name {
        spells::SPELLFAMILY_DRUID => {
            if is_shapeshift && has_override(SCRIPT_DRUID_SHAPESHIFT_LOCK) {
                return Some(spells::CastFailure::TARGET_AURASTATE);
            }
            // [[fallthrough]] into the healer-family arm.
            if is_heal_or_dispel && has_override(SCRIPT_CORRUPTED_MIND) {
                return Some(spells::CastFailure::FIZZLE);
            }
        }
        spells::SPELLFAMILY_PRIEST | spells::SPELLFAMILY_SHAMAN | spells::SPELLFAMILY_PALADIN => {
            if is_heal_or_dispel && has_override(SCRIPT_CORRUPTED_MIND) {
                return Some(spells::CastFailure::FIZZLE);
            }
        }
        spells::SPELLFAMILY_WARRIOR
            if is_shapeshift && has_override(SCRIPT_WARRIOR_STANCE_LOCK) =>
        {
            return Some(spells::CastFailure::TARGET_AURASTATE);
        }
        _ => {}
    }
    None
}

/// Whether a spell ignores its caster's roots: it purges its own immunity effect AND self-applies a
/// root-mechanic immunity, so the root it would be refused by is gone the moment it goes off. No
/// 1.12 warrior charge qualifies; the predicate is the reference's, kept whole.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsIgnoreRootSpell` (:1487-1498), stored as
/// `Spell::m_ignoreRoot` (Spell.cpp:502)
pub(super) fn ignores_root(spell: &spells::SpellTemplate) -> bool {
    /// `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT`. upstream: SpellDefines.h.
    const SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT: u32 = 0x0000_0002;
    /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
    const APPLY_AURA: i32 = 6;
    /// `SPELL_AURA_MECHANIC_IMMUNITY`. upstream: SpellAuraDefines.h.
    const AURA_MECHANIC_IMMUNITY: u32 = 77;
    /// `MECHANIC_ROOT`. upstream: SharedDefines.h.
    const MECHANIC_ROOT: i32 = 7;
    spell.attributes_ex & SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT != 0
        && spell
            .effect
            .iter()
            .zip(&spell.implicit_target_a)
            .zip(&spell.apply_aura)
            .zip(&spell.misc_value)
            .any(|(((&effect, &target), &aura), &misc)| {
                effect == APPLY_AURA
                    && target == spells::TARGET_UNIT_CASTER
                    && aura == AURA_MECHANIC_IMMUNITY
                    && misc == MECHANIC_ROOT
            })
}

/// `Spell::CheckCast`'s `SPELL_EFFECT_CHARGE` arm: a rooted caster cannot charge
/// (`SPELL_FAILED_ROOTED` — Frost Nova holds a warrior out of Intercept), and the rush needs a
/// route to the spot it would end on, beside the target — the caster's `PathFinder` route, a
/// partial one (toward a mob on a ledge with no way up) included. A route longer than one and a
/// half times the spell's range is `SPELL_FAILED_OUT_OF_RANGE` (`PATHFIND_SHORT`); no route at all
/// (`PATHFIND_NOPATH`: no polygon in reach of an end) is `SPELL_FAILED_NOPATH`. A map with no
/// navmesh walks the straight line, the permissive reading ADR 0005 gives every nav query.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5475-5501)
pub(super) fn charge_refusal(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// `setPathLengthLimit(range * 1.5f)`.
    const PATH_LENGTH_FACTOR: f32 = 1.5;
    if !ignores_root(spell) && world.is_movement_rooted(caster) {
        return Some(Reason::ROOTED);
    }
    if target == caster {
        return None;
    }
    let from = world.sim.map.get(caster).map(Entity::position)?;
    let victim = world.sim.map.get(target).map(Entity::position)?;
    // `target->GetFirstCollisionPosition(pos, target->GetCombatReach(), target->GetAngle(m_caster))`
    // — the same spot `EffectCharge` sends the charger to.
    let angle = (from.y - victim.y).atan2(from.x - victim.x);
    let reach = world.combat_reach(target);
    let dest = world.first_collision_position(target, reach, angle)?;
    let range = world.sim.dbc.spell_range_max(spell.range_index);
    // `PathFinder pathFinder(m_caster); pathFinder.calculate(pos)`: only `PATHFIND_NOPATH` refuses
    // the charge — a partial route toward a target on a ledge is a charge to its foot.
    let dest = Vector3d {
        x: dest.x,
        y: dest.y,
        z: dest.z,
    };
    let from = Vector3d {
        x: from.x,
        y: from.y,
        z: from.z,
    };
    let path = match world.pathfinder_route(caster, from, dest) {
        PathRoute::Normal(path) | PathRoute::Incomplete(path) => path,
        PathRoute::NoPath => return Some(Reason::NOPATH),
    };
    if path.is_empty() {
        return Some(Reason::NOPATH);
    }
    // The path is measured as the `PathFinder` leaves it: re-grounded when `PathFinder.NormalizeZ`
    // is on. upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::NormalizePath`
    let mut path: Vec<Vector3d> = path
        .into_iter()
        .map(|(x, y, z)| Vector3d { x, y, z })
        .collect();
    world.normalize_path_z(caster, &mut path);
    let mut length = 0.0_f32;
    let mut last = from;
    for &point in &path {
        length +=
            ((point.x - last.x).powi(2) + (point.y - last.y).powi(2) + (point.z - last.z).powi(2))
                .sqrt();
        last = point;
    }
    (length > range * PATH_LENGTH_FACTOR).then_some(Reason::OUT_OF_RANGE)
}

/// `Spell::CheckCast`'s "check targets" loop for an untriggered cast, a player's or a creature's
/// (`MapState::creature_cast_check`): each effect's A mode
/// that names a single or chain unit (`IsCheckCastTarget`) needs the cast's unit — the one it
/// named, or the caster for a self-targeting cast — and a harmful mode a unit the caster may
/// attack, a helpful one a unit it may assist, a party or raid mode an assistable member of the
/// caster's party or raid. `TARGET_UNIT_CASTER_PET` needs a living pet (or charm) in sight. Any
/// failure is `SPELL_FAILED_BAD_TARGETS` but the pet arm's own reasons.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5046-5094)
pub(super) fn check_targets_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    unit: Option<ObjectGuid>,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    for (index, &mode) in spell.implicit_target_a.iter().enumerate() {
        if mode == spells::TARGET_UNIT_CASTER_PET {
            // `Unit* pet = m_caster->GetPet(); if (!pet) pet = m_caster->GetCharm();`
            let Some(pet) = world
                .sim
                .controlled
                .active_pet_of(caster)
                .or_else(|| world.sim.controlled.advertised_charm_of(caster))
            else {
                return Some(Reason::NO_PET);
            };
            if world.unit_is_dead(pet) {
                return Some(Reason::TARGETS_DEAD);
            }
            // `IsIgnoreLosSpellEffect(m_spellInfo, i, false)`: a radius-28 effect, or an
            // `IsIgnoreLosSpell`.
            if spell.radius_index.get(index) != Some(&28)
                && !super::select_attacking::is_ignore_los_spell(spell)
                && !world.within_los_loaded(caster, pet, true)
            {
                return Some(Reason::LINE_OF_SIGHT);
            }
            continue;
        }
        if !spells::is_check_cast_target(mode) {
            continue;
        }
        let Some(target) = unit else {
            return Some(Reason::BAD_TARGETS);
        };
        if spells::is_harmful_target(mode) && !world.can_attack_spell(caster, target, false) {
            return Some(Reason::BAD_TARGETS);
        }
        if spells::is_helpful_target(mode) && !world.can_assist_spell(caster, target) {
            return Some(Reason::BAD_TARGETS);
        }
        if super::check_cast_triggered::GROUP_CHECK_TARGETS.contains(&mode)
            && (!world.can_assist_spell(caster, target)
                || !world.unit_in_group(
                    caster,
                    target,
                    mode == super::check_cast_triggered::TARGET_UNIT_PARTY,
                ))
        {
            return Some(Reason::BAD_TARGETS);
        }
    }
    None
}

/// `Spell::CheckCast`'s target-block arms for a cast at its own caster, which a player's cast can
/// meet because it knows whether it NAMED a unit: Fire Shield (the warlock spell with icon 16) is
/// refused at its caster, and so is a `SPELL_ATTR_EX_EXCLUDE_CASTER` spell the caster named
/// himself for. A self-targeting cast — one naming no unit, checked at the caster because an
/// effect is `TARGET_UNIT_CASTER` — is not an explicit self-cast and passes the exclusion. The
/// block is skipped for a spell whose unit is a `TARGET_UNIT_SCRIPT_NEAR_CASTER` fill-in, and runs
/// only when the cast checks a unit at all.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4818-4824, :4876-4907)
fn self_target_refusal(
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    named_unit: bool,
) -> Option<crate::spells::CastFailure> {
    /// `SPELLFAMILY_WARLOCK`. upstream: classic/src/game/Spells/SpellDefines.h
    const SPELLFAMILY_WARLOCK: u32 = 5;
    /// Fire Shield's `SpellIconID`.
    const FIRE_SHIELD_ICON: u32 = 16;
    let self_targeting =
        !named_unit && super::check_cast_target::check_cast_self_effect_mask(spell) != 0;
    if !(named_unit || self_targeting) || spell_with_script_unit_target(spell) || target != caster {
        return None;
    }
    // `else if (m_caster == target)` — "Some special spells with non-caster only mode".
    if spell.family_name == SPELLFAMILY_WARLOCK && spell.icon_id == FIRE_SHIELD_ICON {
        return Some(crate::spells::CastFailure::BAD_TARGETS);
    }
    // `!selfTargeting && (m_targetMask == TARGET_FLAG_SELF || m_trueCaster == target) &&
    // HasAttribute(SPELL_ATTR_EX_EXCLUDE_CASTER)`
    (!self_targeting && spell.attributes_ex & spells::SPELL_ATTR_EX_EXCLUDE_CASTER != 0)
        .then_some(crate::spells::CastFailure::BAD_TARGETS)
}

/// `IsSpellWithScriptUnitTarget`: whether an effect of `spell` names `TARGET_UNIT_SCRIPT_NEAR_CASTER`
/// in its A slot, a unit target "filled per client requirement" that `CheckCast`'s target block
/// does not check.
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSpellWithScriptUnitTarget`
pub(super) fn spell_with_script_unit_target(spell: &spells::SpellTemplate) -> bool {
    /// `TARGET_UNIT_SCRIPT_NEAR_CASTER`. upstream: classic/src/game/Spells/SpellTargetDefines.h
    const TARGET_UNIT_SCRIPT_NEAR_CASTER: u32 = 38;
    spell
        .effect
        .iter()
        .zip(&spell.implicit_target_a)
        .any(|(&effect, &mode)| effect != 0 && mode == TARGET_UNIT_SCRIPT_NEAR_CASTER)
}

/// [`begin_cast_with_trade_slot`] for every cast that is not aimed at a trade slot.
pub(crate) fn begin_cast(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    target: Option<ObjectGuid>,
    item: Option<ItemCast>,
    item_target: Option<ObjectGuid>,
    ground_dest: Option<(f32, f32, f32)>,
) -> bool {
    begin_cast_with_trade_slot(
        world,
        caster,
        spell_id,
        target,
        item,
        item_target,
        CastPoints {
            dest: ground_dest,
            ..CastPoints::default()
        },
        None,
    )
}

/// `Spell::CheckCast`'s `SPELL_EFFECT_OPEN_LOCK` / `OPEN_LOCK_ITEM` arm, for each such effect of
/// `spell`: only a player opens locks; a `TARGET_GAMEOBJECT` effect needs its object; an object's
/// lock (`ALREADY_OPEN` when it has none) or an item's — the caster's own or the one in their
/// trade partner's will-not-be-traded slot (`ITEM_GONE` otherwise), still locked (`ALREADY_OPEN`) —
/// must then yield to `CanOpenLock`. That walks the lock's ways: a key way opens for the item the
/// spell was cast from, a skill way for this effect's lock type opens once the spell's effect
/// value reaches it (`LOW_CASTLEVEL`), and a lock with ways but none that opened is `BAD_TARGETS`.
/// An object is first refused inside a battleground to a player who may not use battleground
/// objects (`TRY_AGAIN`), and to an `UNIT_FLAG_IMMUNE` player when it cannot be used under
/// immunity (`DAMAGE_IMMUNE`).
///
/// The skill measured is the effect's VALUE, not the skill itself: a profession spell ranks by
/// the player's skill in its `SkillLineAbility` line, so Mining and Pick Lock read the skill in
/// whole steps of five, and a fixed-value spell (Opening, a Seaforium charge) reads its own
/// number whatever the player knows.
///
/// `strict` is upstream's flag: `true` at cast start; `false` when the cast completes, which adds
/// `CHEST_IN_USE` for an object another player is looting or that is flagged in use, and the
/// orange-band failure roll (`TRY_AGAIN`).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5533-5592) and
/// `Spell::CanOpenLock` (:7247-7307)
#[expect(
    clippy::too_many_lines,
    reason = "CheckCast's open-lock arm and CanOpenLock's way walk, in upstream's order"
)]
pub(super) fn open_lock_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    item_target: Option<ObjectGuid>,
    cast_item: Option<ObjectGuid>,
    strict: bool,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// `SPELL_EFFECT_OPEN_LOCK` / `SPELL_EFFECT_OPEN_LOCK_ITEM`. upstream: SharedDefines.h.
    const OPEN_LOCK: i32 = 33;
    const OPEN_LOCK_ITEM: i32 = 59;
    /// `TARGET_GAMEOBJECT`. upstream: SharedDefines.h `Targets`.
    const TARGET_GAMEOBJECT: u32 = 23;
    /// `GO_FLAG_IN_USE`. upstream: SharedDefines.h.
    const GO_FLAG_IN_USE: u32 = 0x01;
    /// `ITEM_DYNFLAG_UNLOCKED`. upstream: classic/src/game/Entities/Item.h.
    const ITEM_DYNFLAG_UNLOCKED: u32 = 0x0000_0004;
    /// `UNIT_FLAG_IMMUNE`. upstream: classic/src/game/Entities/Unit.h `UnitFlags`.
    const UNIT_FLAG_IMMUNE: u32 = 0x8000_0000;
    /// `SPELL_SCHOOL_MASK_ALL`. upstream: SharedDefines.h.
    const SPELL_SCHOOL_MASK_ALL: u32 = 0x7F;
    for index in 0..3 {
        let effect = spell.effect.get(index).copied().unwrap_or(0);
        if effect != OPEN_LOCK && effect != OPEN_LOCK_ITEM {
            continue;
        }
        let Some(Entity::Player(player)) = world.sim.map.get(caster) else {
            return Some(Reason::BAD_TARGETS);
        };
        let object = match world.sim.map.get(target) {
            Some(Entity::GameObject(object)) if target != caster => Some(object),
            _ => None,
        };
        if spell.implicit_target_a.get(index) == Some(&TARGET_GAMEOBJECT) && object.is_none() {
            return Some(Reason::BAD_TARGETS);
        }
        let lock_id = if let Some(object) = object {
            // "In BattleGround players can use only flags and banners" — and only a living,
            // vulnerable player. upstream: `InBattleGround() && !CanUseBattleGroundObject()`, where
            // `CanUseBattleGroundObject` is `IsAlive() && !isTotalImmune()` and `isTotalImmune`
            // is any `SPELL_AURA_SCHOOL_IMMUNITY` mask meeting `SPELL_SCHOOL_MASK_ALL`.
            if matches!(world.sim.kind, super::MapKind::Battleground(_))
                && world.sim.instance_id != 0
                && (player.is_dead()
                    || world
                        .sim
                        .aura
                        .school_immune_mask(caster, SPELL_SCHOOL_MASK_ALL))
            {
                return Some(Reason::TRY_AGAIN);
            }
            let lock_id = super::go_use_state::go_lock_id(object.go_type, &object.data);
            if lock_id == 0 {
                return Some(Reason::ALREADY_OPEN);
            }
            // "check if its in use only when cast is finished".
            if !strict
                && (object.flags & GO_FLAG_IN_USE != 0
                    || world
                        .sim
                        .loot_state
                        .looting
                        .values()
                        .any(|&looted| looted == target))
            {
                return Some(Reason::CHEST_IN_USE);
            }
            // "done in client but we need to recheck anyway".
            if super::go_use_state::go_blocked_by_immunity(object.go_type, &object.data)
                && player.unit_flags & UNIT_FLAG_IMMUNE != 0
            {
                return Some(Reason::DAMAGE_IMMUNE);
            }
            lock_id
        } else if let Some(item_guid) = item_target {
            let Some(owner) = trade_ops::item_target_owner(world, caster, item_guid) else {
                return Some(Reason::ITEM_GONE);
            };
            let item = match world.sim.map.get(owner) {
                Some(Entity::Player(holder)) => {
                    holder.items.iter().find(|owned| owned.guid == item_guid)
                }
                _ => None,
            };
            let Some(item) = item else {
                return Some(Reason::ITEM_GONE);
            };
            if item.lock_id == 0 || item.dyn_flags & ITEM_DYNFLAG_UNLOCKED != 0 {
                return Some(Reason::ALREADY_OPEN);
            }
            item.lock_id
        } else {
            return Some(Reason::BAD_TARGETS);
        };
        // `Spell::CanOpenLock`.
        if !world.sim.dbc.lock_exists(lock_id) {
            return Some(Reason::BAD_TARGETS);
        }
        let cast_entry = cast_item.and_then(|guid| {
            player
                .items
                .iter()
                .find(|owned| owned.guid == guid)
                .map(|owned| owned.entry)
        });
        let lock_type = spell
            .misc_value
            .get(index)
            .copied()
            .unwrap_or(0)
            .cast_unsigned();
        let mut req_key = false;
        let mut opened = false;
        for way in world.sim.dbc.lock_ways(lock_id) {
            match way {
                dbc::LockWay::Key(key) => {
                    if key != 0 && cast_entry == Some(key) {
                        opened = true;
                        break;
                    }
                    req_key = true;
                }
                dbc::LockWay::Skill {
                    lock_type: way_type,
                    value,
                } => {
                    req_key = true;
                    if way_type != lock_type {
                        continue;
                    }
                    if let Some(skill) = dbc::skill_for_lock_type(way_type) {
                        let skill_value = open_lock_skill_value(world, player, spell, index);
                        let required = i32::try_from(value).unwrap_or(i32::MAX);
                        if skill_value < required {
                            return Some(Reason::LOW_CASTLEVEL);
                        }
                        // "chance for fail at orange mining/herb/LockPicking gathering attempt",
                        // only when the cast completes; a maxed herbalist or miner never fails.
                        let max_skill_value = super::config_max_skill_value(
                            world.sim.config.server.max_player_level.into(),
                        );
                        if !strict
                            && super::gather_roll_applies(
                                skill,
                                skill_value.max(0).unsigned_abs(),
                                max_skill_value,
                            )
                            && required
                                > rand::Rng::random_range(
                                    &mut rand::rng(),
                                    skill_value - 25..=skill_value + 37,
                                )
                        {
                            return Some(Reason::TRY_AGAIN);
                        }
                    }
                    opened = true;
                    break;
                }
            }
        }
        if !opened && req_key {
            return Some(Reason::BAD_TARGETS);
        }
    }
    None
}

/// The skill value `CanOpenLock` measures a lock against: the open-lock effect's value, scaled
/// by the caster's rank in the spell — their skill in the spell's first `SkillLineAbility` line,
/// capped at the spell's `maxLevel × 5` (`0` for a spell no line teaches).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CanOpenLock` (`skillValue =
/// CalculateSpellEffectValue(effIndex, nullptr)`) → classic/src/game/Entities/Object.cpp
/// `WorldObject::CalculateSpellEffectValue` (`GetSpellRank(spellProto) / 5`) →
/// classic/src/game/Entities/Player.cpp `Player::GetSpellRank` (:5885-5897)
fn open_lock_skill_value(
    world: &MapState,
    player: &crate::entities::Player,
    spell: &spells::SpellTemplate,
    index: usize,
) -> i32 {
    let rank = world
        .sim
        .dbc
        .spell_skill_requirements(spell.id)
        .first()
        .map_or(0, |&(skill, ..)| {
            player
                .skills
                .iter()
                .find(|rank| rank.skill == skill)
                .map_or(0, |rank| u32::from(rank.effective_value()))
        });
    let rank = if spell.max_level > 0 {
        rank.min(spell.max_level.saturating_mul(5))
    } else {
        rank
    };
    spells::effect_value_at(spell, index, 0, rank / 5, &mut rand::rng())
}

/// `Spell::CheckCast`'s `SPELL_EFFECT_SKINNING` arm: only a player skins, and only a creature; it
/// must carry `UNIT_FLAG_SKINNABLE` (`TARGET_UNSKINNABLE`), be dead (`TARGET_NOT_DEAD`) and be
/// looted out (`TARGET_NOT_LOOTED`). The caster's skill in the corpse's loot profession must then
/// reach `ReqValue` — `(level - 10) * 10` below skill 100, `level * 5` from 100 on —
/// (`LOW_CASTLEVEL`), and when the cast completes (`strict == false`) a requirement above a roll in
/// `[skill - 25, skill + 37]` fails it (`TRY_AGAIN`) unless the skill is at the cap.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5503-5531)
pub(super) fn skinning_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    strict: bool,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// `SPELL_EFFECT_SKINNING`. upstream: SharedDefines.h.
    const SKINNING: i32 = 95;
    /// `UNIT_FLAG_SKINNABLE`. upstream: Unit.h.
    const UNIT_FLAG_SKINNABLE: u32 = 0x0400_0000;
    if !spell.effect.contains(&SKINNING) {
        return None;
    }
    let (Some(Entity::Player(player)), Some(Entity::Creature(creature))) =
        (world.sim.map.get(caster), world.sim.map.get(target))
    else {
        return Some(Reason::BAD_TARGETS);
    };
    if creature.unit_flags & UNIT_FLAG_SKINNABLE == 0 {
        return Some(Reason::TARGET_UNSKINNABLE);
    }
    if creature.health > 0 {
        return Some(Reason::TARGET_NOT_DEAD);
    }
    if world.sim.loot_state.loot_status(target) != super::loot_state::CreatureLootStatus::Looted {
        return Some(Reason::TARGET_NOT_LOOTED);
    }
    let skill = super::required_loot_skill(creature.type_flags);
    let skill_value = player
        .skills
        .iter()
        .find(|rank| rank.skill == skill)
        .map_or(0, |rank| i32::from(rank.effective_value()));
    let target_level = i32::from(creature.level);
    let required = if skill_value < 100 {
        (target_level - 10) * 10
    } else {
        target_level * 5
    };
    if required > skill_value {
        return Some(Reason::LOW_CASTLEVEL);
    }
    // "chance for fail at orange skinning attempt"
    let max_skill_value =
        super::config_max_skill_value(world.sim.config.server.max_player_level.into());
    if !strict
        && u32::try_from(skill_value).is_ok_and(|value| value < max_skill_value)
        && required.max(0)
            > rand::Rng::random_range(&mut rand::rng(), skill_value - 25..=skill_value + 37)
    {
        return Some(Reason::TRY_AGAIN);
    }
    None
}

/// `Spell::CheckCast`'s `SPELL_EFFECT_PICKPOCKET` arm: only a creature has pockets
/// (`SPELL_FAILED_BAD_TARGETS` otherwise), and one whose template names no pickpocket loot table
/// answers `SPELL_FAILED_TARGET_NO_POCKETS` — "No pockets to pick" — so the cast never starts and
/// no spell-go, hit roll or aggro reaches a target that has nothing to steal.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5609-5619)
pub(super) fn pickpocket_refusal(
    world: &MapState,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// `SPELL_EFFECT_PICKPOCKET`. upstream: SharedDefines.h.
    const PICKPOCKET: i32 = 71;
    if !spell.effect.contains(&PICKPOCKET) {
        return None;
    }
    let Some(Entity::Creature(creature)) = world.sim.map.get(target) else {
        return Some(Reason::BAD_TARGETS);
    };
    (creature.pickpocket_loot_id == 0).then_some(Reason::TARGET_NO_POCKETS)
}

/// `Spell::CheckCast`'s partial-application arms refusing the cast: a mana leech aimed at a unit
/// whose current power is not mana, or a disarm aimed at a unit with no main-hand weapon, is a
/// partially failed effect. Once no other effect of the spell is left to apply — Viper Sting,
/// whose only effect is the leech; Disarm, whose only effect is the disarm — the cast is refused
/// (`SPELL_FAILED_BAD_TARGETS` for the leech, `SPELL_FAILED_TARGET_NO_WEAPONS` for the disarm), so
/// no power is spent and nothing lands.
///
/// A spell that still has another effect (11442, the Tranquilizing Poison pair 24002/24003)
/// goes through with the failed slot dropped: see [`partial_application_mask`].
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5916-5928, :5943-5955) and
/// its `partialApplication` lambda (:5174-5183)
pub(super) fn partial_application_refusal(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
) -> Option<crate::spells::CastFailure> {
    partial_application_mask(world, caster, spell, target).err()
}

/// Whether `unit` holds a weapon in its main hand: a player's main-hand item of the weapon class
/// (broken or not, usable or not), a creature's main-hand virtual item of the weapon class.
///
/// upstream: classic/src/game/Entities/Unit.h `Unit::hasMainhandWeapon` → `Player::hasWeapon`
/// (`GetWeaponForAttack(BASE_ATTACK, false, false)`) / `Creature::hasWeapon` (the
/// `UNIT_VIRTUAL_ITEM_INFO` class byte)
fn has_mainhand_weapon(world: &MapState, unit: ObjectGuid) -> bool {
    /// `ITEM_CLASS_WEAPON`. upstream: classic/src/game/Server/ItemPrototype.h.
    const ITEM_CLASS_WEAPON: u8 = 2;
    /// `EQUIPMENT_SLOT_MAINHAND`. upstream: classic/src/game/Entities/Player.h.
    const EQUIPMENT_SLOT_MAINHAND: u8 = 15;
    match world.sim.map.get(unit) {
        Some(Entity::Player(player)) => player.items.iter().any(|item| {
            item.bag == crate::inventory::BUILTIN_BAG
                && item.slot == EQUIPMENT_SLOT_MAINHAND
                && item.item_class == ITEM_CLASS_WEAPON
        }),
        Some(Entity::Creature(creature)) => creature
            .equipment
            .first()
            .and_then(Option::as_ref)
            .is_some_and(|item| item.info[0] == ITEM_CLASS_WEAPON),
        _ => false,
    }
}

/// The cast's `m_partialApplicationMask`: the effect slots `Spell::CheckCast` dropped as
/// partially failed — a `SPELL_AURA_PERIODIC_MANA_LEECH` slot whose expected target's current
/// power is not mana, a `SPELL_AURA_MOD_DISARM` slot whose expected target holds no main-hand
/// weapon — which are then stripped from every target the cast lands on, so the holder it builds
/// has no such `Aura` at all. An `Err` when dropping one would leave the spell with no effect,
/// upstream's refusal: `BAD_TARGETS` from the leech arm, `TARGET_NO_WEAPONS` from the disarm arm.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5916-5928, :5943-5955), its
/// `partialApplication` lambda (:5174-5183), and `Spell::AddUnitTarget`'s
/// `effectMask &= (~m_partialApplicationMask)` (:900)
pub(crate) fn partial_application_mask(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
) -> Result<u8, crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
    const APPLY_AURA: i32 = 6;
    /// `SPELL_AURA_PERIODIC_MANA_LEECH`. upstream: SpellAuraDefines.h.
    const PERIODIC_MANA_LEECH: u32 = 64;
    /// `POWER_MANA`. upstream: SharedDefines.h.
    const POWER_MANA: i32 = 0;
    // `availableEffectMask`: every effect slot the template fills.
    let mut available = spell.effect.iter().filter(|&&effect| effect != 0).count();
    let mut partial = 0_u8;
    for (index, ((&effect, &kind), &target_a)) in spell
        .effect
        .iter()
        .zip(&spell.apply_aura)
        .zip(&spell.implicit_target_a)
        .enumerate()
    {
        if effect != APPLY_AURA || !matches!(kind, PERIODIC_MANA_LEECH | auras::AURA_MOD_DISARM) {
            continue;
        }
        // `GetPrefilledUnitTargetOrUnitTarget`: a caster-targeted slot reads the caster, every
        // other slot the cast's unit target. A cast with no unit target yet is not checked.
        let expected = if target_a == spells::TARGET_UNIT_CASTER {
            caster
        } else {
            target
        };
        let (failed, refusal) = if kind == PERIODIC_MANA_LEECH {
            // upstream: `if (expectedTarget->GetPowerType() != POWER_MANA)`.
            let Some(power) = world.unit_power_type(expected) else {
                continue;
            };
            (power != POWER_MANA, Reason::BAD_TARGETS)
        } else {
            // upstream: "Target must be a weapon wielder" —
            // `if (!expectedTarget->hasMainhandWeapon())`, refused `SPELL_FAILED_TARGET_NO_WEAPONS`.
            if world.sim.map.get(expected).is_none() {
                continue;
            }
            (
                !has_mainhand_weapon(world, expected),
                Reason::TARGET_NO_WEAPONS,
            )
        };
        if failed {
            available = available.saturating_sub(1);
            if available == 0 {
                return Err(refusal);
            }
            partial |= 1_u8 << index;
        }
    }
    Ok(partial)
}

/// A player's cast through `Spell::CheckCast` and `Spell::Prepare`. `trade_slot` is the raw
/// trade-slot number of a `TARGET_FLAG_TRADE_ITEM` cast (`item_target` is then the partner's item
/// in that slot, already resolved); such a cast is held on the trade rather than run. `points` is
/// the block's source and destination, which the cast carries to its execute.
#[expect(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    reason = "one cast-failure check per line, ordered to match Spell::CheckCast; the arguments are \
              the reference's SpellCastTargets fields"
)]
pub(crate) fn begin_cast_with_trade_slot(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    target: Option<ObjectGuid>,
    item: Option<ItemCast>,
    item_target: Option<ObjectGuid>,
    points: CastPoints,
    trade_slot: Option<u64>,
) -> bool {
    use crate::spells::CastFailure as Reason;
    /// upstream: SpellDefines.h `SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL`.
    const SPELL_ATTR_NOT_IN_COMBAT: u32 = 0x1000_0000;
    /// upstream: SpellDefines.h `SPELL_ATTR_ALLOW_WHILE_SITTING`.
    const SPELL_ATTR_ALLOW_WHILE_SITTING: u32 = 0x0800_0000;
    /// upstream: SpellDefines.h `SPELL_ATTR_ALLOW_WHILE_MOUNTED`.
    const SPELL_ATTR_ALLOW_WHILE_MOUNTED: u32 = 0x0100_0000;
    /// upstream: SpellDefines.h `SPELL_ATTR_ALLOW_CAST_WHILE_DEAD` (bit 23).
    const SPELL_ATTR_ALLOW_CAST_WHILE_DEAD: u32 = 0x0080_0000;
    // `TRIGGERED_CHANNEL_ONLY` belongs to this cast alone. upstream: `Spell::m_channelOnly`
    // (Spell.cpp:473)
    let channel_only = std::mem::take(&mut world.sim.cast.next_channel_only);
    // The server's own `Unit::CastSpell` never passes the opcode handler, whose gates are skipped
    // below; a channel-only cast is always one. upstream: classic/src/game/Spells/SpellHandler.cpp
    // `WorldSession::HandleCastSpellOpcode` (:337-392)
    let server_cast = std::mem::take(&mut world.sim.cast.next_server_cast) || channel_only;
    // The client's own cast (`m_clientCast`), which a bot's is not. upstream:
    // `WorldSession::HandleCastSpellOpcode` (SpellHandler.cpp:390), `Player::CastItemUseSpell`
    // (Player.cpp:7498) — never the PlayerBots module's `PlayerbotAI::CastSpell`
    let client_cast = !server_cast
        && !matches!(world.sim.map.get(caster), Some(Entity::Player(player)) if player.is_bot);
    // A raw `Unit::CastSpell` belongs to this cast alone too. A channel-only cast is always one,
    // and so is a client's `new Spell`: nothing stands between either and `Spell::Prepare`. The
    // charmed player's volley is a `DoCastSpellIfCan`, and a bot's brain waits out its own cast
    // (`PlayerbotAI::UpdateAI`): both are the AI's casts, not raw ones.
    let raw_cast = std::mem::take(&mut world.sim.cast.next_raw_cast) || channel_only || client_cast;
    // The partial trigger flags a script's untriggered cast may carry belong to this cast alone.
    // upstream: `Spell::m_ignoreGCD`, `m_ignoreConcurrentCasts`, `m_hideInCombatLog`
    // (Spell.cpp:466-471)
    let ignore_gcd = std::mem::take(&mut world.sim.cast.next_ignore_gcd);
    let ignore_cooldowns = std::mem::take(&mut world.sim.cast.next_ignore_cooldowns);
    let ignore_current_cast = std::mem::take(&mut world.sim.cast.next_ignore_current_cast);
    let hide_in_combat_log = std::mem::take(&mut world.sim.cast.next_hide_in_combat_log);
    // A shot of a running auto-repeat spell takes no cast slot.
    // upstream: `(… ) && !m_triggerAutorepeat` (Spell.cpp:3072)
    let auto_repeat_shot = std::mem::take(&mut world.sim.cast.next_auto_repeat_shot);
    let ignore_current_cast = ignore_current_cast || auto_repeat_shot;
    // So do `TRIGGERED_IGNORE_COSTS` and `TRIGGERED_IGNORE_HIT_CALCULATION`. upstream:
    // `Spell::m_ignoreCosts`, `m_ignoreHitResult` (Spell.cpp:458, :467)
    let ignore_costs = std::mem::take(&mut world.sim.cast.next_ignore_costs);
    let ignore_hit = std::mem::take(&mut world.sim.cast.ignore_hit_calculation);
    // So does the spell it is cast from (`triggeredBy`), which its landing is handed back.
    // upstream: `Spell::m_triggeredBySpellInfo` (Spell.cpp:396)
    let triggered_by = world.sim.cast.next_triggered_by.take();
    // The cast as it was asked for, which a cast held on the summon arm's verdict re-runs.
    let (requested_spell, requested_target) = (spell_id, target);
    let now = Instant::now();
    let fail = |task: &MapState, reason| -> bool {
        send_cast_failure(task, caster, spell_id, reason, 0);
        false
    };
    // A bot whose AI commands a cast while seated (it drank or ate, then got pulled into combat)
    // stands itself first, rather than being rejected for the seated state on every cast and
    // locked out forever — there is no client to send the stand-up. PlayerBots' CastSpell stands the
    // bot (`UNIT_STAND_STATE_STAND`) before each cast, as a real client does; a seated human still
    // gets `NotStanding` at the gate below. upstream: classic/src/modules/PlayerBots/playerbot/
    // PlayerbotAI.cpp [PlayerbotAI::CastSpell].
    let bot_seated_cast = matches!(
        (world.sim.map.get(caster), world.sim.spell_store.get(spell_id)),
        (Some(Entity::Player(player)), Some(spell))
            if player.is_bot
                && player.stand_state != 0
                && spell.attributes & SPELL_ATTR_ALLOW_WHILE_SITTING == 0
    );
    if bot_seated_cast {
        const UNIT_STAND_STATE_STAND: u8 = 0;
        world.set_stand_state(caster, UNIT_STAND_STATE_STAND, false);
    }
    let Some(Entity::Player(player)) = world.sim.map.get(caster) else {
        return false;
    };
    // An unknown spell id is a malformed / cheat packet the client never sends for a real cast:
    // drop it silently (no cast-result), like the opcode handler. upstream:
    // `HandleCastSpellOpcode` (`!spellInfo` → rpos to end, return — no SMSG_CAST_RESULT).
    // The store is shared (`Arc`): holding a handle keeps `spell` borrowable across the gates that
    // need `&mut` access to the map (the charge route probe).
    let store = std::sync::Arc::clone(&world.sim.spell_store);
    let Some(spell) = store.get(spell_id) else {
        return false;
    };
    // Direct casts must come from the spellbook; a cast for an un-learned spell is a cheat
    // signal the client never sends, so it drops silently (no cast-result) — same branch as the
    // passive check below. Item casts carry their own spell. upstream: `HandleCastSpellOpcode`
    // (`!HasActiveSpell(spellId) || IsPassiveSpell` → return, no SMSG_CAST_RESULT). A server cast
    // (a ritual helper channelling the summoner's spell or its anim spell, a script making a player
    // cast) is the server's own `Unit::CastSpell`, which never passes the opcode handler.
    if item.is_none() && !server_cast && !player.spells.contains(&spell_id) {
        return false;
    }
    // A passive spell, though it sits in the spellbook, is never client-cast — the C++ treats a
    // CMSG_CAST_SPELL naming one as a cheat signal and drops the packet (no cast-result).
    // upstream: `HandleCastSpellOpcode` (`IsPassiveSpell`).
    if item.is_none() && !server_cast && spells::is_passive(spell) {
        return false;
    }
    // Re-pressing the auto-repeat ranged spell that is already running (Auto Shot, wand Shoot) is
    // dropped: nothing is sent and the armed shot keeps its ranged-swing schedule, where a re-arm
    // would reset the timer and clip the shot. upstream: classic/src/game/Spells/SpellHandler.cpp
    // `HandleCastSpellOpcode` (:384-387) — `if (IsAutoRepeatRangedSpell(spellInfo)) if (repeatSpell
    // = GetCurrentSpell(CURRENT_AUTOREPEAT_SPELL)) if (spellId == repeatSpell->Id) return;`.
    if item.is_none()
        && !server_cast
        && spells::is_ranged(spell)
        && spells::is_auto_repeat(spell)
        && world
            .sim
            .melee
            .auto_repeat
            .get(&caster)
            .is_some_and(|state| state.spell == spell_id)
    {
        return false;
    }
    // "auto-selection buff level base at target level": with `AutoDownrank` on, a buff whose rank
    // outclasses the named target is stepped down to the highest rank they can take, and the whole
    // cast — cooldown, cast time, cast result — proceeds as that rank. `None` means no rank fits at
    // all, and the reference deliberately keeps the original spell so the later `CheckCast` slot is
    // the one that reports `SPELL_FAILED_LOWLEVEL`. Read against the RAW client target, before the
    // missing-target fill below, exactly as the reference orders the two.
    // upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode`
    // (:374-379)
    let (spell_id, spell) = match target
        .filter(|_| !server_cast)
        .map(|unit| u32::from(world.sim.unit_level(unit)))
        .and_then(|level| {
            world.sim.spell_store.select_aura_rank_for_level(
                spell,
                level,
                world.sim.config.server.auto_downrank,
            )
        })
        .filter(|&actual| actual != spell_id)
        .and_then(|actual| Some((actual, store.get(actual)?)))
    {
        Some(downranked) => downranked,
        None => (spell_id, spell),
    };
    // A spell the client cannot name a unit for (its effect 0 is caster-targeted while a later
    // effect needs a unit — Arcane Missiles) has its unit slot filled from the caster's current
    // target before any cast check reads it, exactly where the reference does it: after the
    // spellbook/passive gates and before the `Spell` is built. upstream: `HandleCastSpellOpcode`
    // (`HasMissingTargetFromClient` → `setUnitTarget(mover->GetTarget())`). A server cast names
    // its own targets and passes no opcode handler, so neither this fill nor the auto-downrank
    // above applies to it.
    let target = if server_cast {
        target
    } else {
        client_cast_target(spell, target, caster_target(world, caster))
    };
    // Cast-failure checks follow Spell::CheckCast's order: the per-spell and shared-category
    // cooldowns and the GCD are tested FIRST — ahead of dead / mounted / reagents — so when
    // several conditions hold at once the client gets NOT_READY, matching the reference.
    // upstream: `Spell::CheckCast` runs `IsSpellReady` then `HasGCD` before CASTER_DEAD /
    // NOT_MOUNTED / `CheckItems`.
    // `TRIGGERED_IGNORE_COOLDOWNS` skips the whole `IsSpellReady` gate. upstream:
    // `if (!m_ignoreCooldowns && …)` (Spell.cpp:4679)
    if !ignore_cooldowns && !world.spell_ready(caster, spell, item.as_ref(), now) {
        return fail(world, Reason::NOT_READY);
    }
    // `HasGCD(m_spellInfo)`: only a global cooldown running for this spell's own
    // `StartRecoveryCategory` refuses it. upstream: classic/src/game/Entities/Object.cpp
    // `WorldObject::HasGCD` (:2608-2616). `TRIGGERED_IGNORE_GCD` skips it. upstream:
    // `if (strict && !m_ignoreGCD && m_trueCaster->HasGCD(m_spellInfo))` (Spell.cpp:4689)
    if !ignore_gcd
        && world
            .sim
            .cooldown_state
            .has_gcd(caster, spell.start_recovery_category, now)
    {
        return fail(world, Reason::NOT_READY);
    }
    // The dead cast nothing — ghosts included — unless the spell is flagged castable while dead
    // (release-spirit, corpse-recovery and the like). Passive casts are already dropped above.
    // upstream: `Spell::CheckCast` (`!IsAlive && PLAYER && !ALLOW_CAST_WHILE_DEAD && !PASSIVE` →
    // `SPELL_FAILED_CASTER_DEAD`, Spell.cpp:4599).
    if player.is_dead() && spell.attributes & SPELL_ATTR_ALLOW_CAST_WHILE_DEAD == 0 {
        return fail(world, Reason::CASTER_DEAD);
    }
    // A seated player cannot cast unless the spell is castable while sitting (this is a
    // player-initiated, non-triggered cast). The oracle tests NOT_STANDING and AFFECTING_COMBAT
    // right after CASTER_DEAD — ahead of mounted / reagents / focus / power / crowd-control — so
    // the fail-reason byte matches when several gates fail at once. upstream: Spell::CheckCast
    // NOT_STANDING (Spell.cpp:4603).
    if player.stand_state != 0 && spell.attributes & SPELL_ATTR_ALLOW_WHILE_SITTING == 0 {
        return fail(world, Reason::NOT_STANDING);
    }
    // Non-combat spells (food, drink, hearthstone, the mounts) cannot start while the caster is in
    // combat — the `UNIT_FLAG_IN_COMBAT` state, which a player chased and hit by a mob carries
    // whether or not they have swung back. Auto-attacking is not the test: pressing attack raises
    // no combat flag, and being hit raises it without any swing.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4706-4707 —
    // `IsNonCombatSpell(m_spellInfo) && m_caster->IsInCombat()` → `SPELL_FAILED_AFFECTING_COMBAT`)
    if spell.attributes & SPELL_ATTR_NOT_IN_COMBAT != 0 && world.sim.unit_in_combat(caster.raw()) {
        return fail(world, Reason::AFFECTING_COMBAT);
    }
    // The form/stance gate, and the stealth gate that shares its `strict && !m_IsTriggeredSpell`
    // block — this whole `begin_cast` IS that path (a triggered cast never reaches here), so both
    // run unconditionally. The decision itself is
    // [`spells::error_at_shapeshifted_cast`](crate::spells::error_at_shapeshifted_cast), the
    // transcription of `GetErrorAtShapeshiftedCast`: it is what keeps Maul and Swipe to bear form,
    // Shred and Prowl to cat form, and Overpower, Revenge, Whirlwind and Shield Block each to
    // their own warrior stance. It sits between AFFECTING_COMBAT and the combo-point check, which
    // is exactly where the oracle runs it.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4724-4733) over
    // classic/src/game/Spells/SpellMgr.cpp `GetErrorAtShapeshiftedCast` (:389-433)
    if let Some(shape_error) =
        spells::error_at_shapeshifted_cast(&world.sim.dbc, spell, player.shapeshift_form)
    {
        return fail(
            world,
            match shape_error {
                spells::ShapeshiftCastError::NotShapeshift => Reason::NOT_SHAPESHIFT,
                spells::ShapeshiftCastError::OnlyShapeshift => Reason::ONLY_SHAPESHIFT,
            },
        );
    }
    // `HasStealthAura()` is a `SPELL_AURA_MOD_STEALTH` aura, which is what Stealth and Prowl apply.
    // upstream: `Spell::CheckCast` (`SPELL_ATTR_ONLY_STEALTHED && !HasStealthAura`, Spell.cpp:4731).
    if spell.attributes & spells::SPELL_ATTR_ONLY_STEALTHED != 0
        && !world
            .sim
            .aura
            .book
            .has_kind(caster, auras::AURA_MOD_STEALTH)
    {
        return fail(world, Reason::ONLY_STEALTHED);
    }
    // Indoors/outdoors: a `SPELL_ATTR_ONLY_OUTDOORS` cast (Travel Form, Aquatic Form, the mounts,
    // Hurricane) is refused under a roof, and its `ONLY_INDOORS` mirror out in the open. The
    // reference gates the pair on the VMap indoor check being configured AND line-of-sight
    // calculation being enabled; here the equivalent is having nav loaded at all, so a `None`
    // answer (no data, or a failed query) admits the cast rather than guessing — the same
    // fail-open [`MapState::strip_outdoor_auras_if_indoors`] takes. A GM is exempt from both.
    // Sits between the AFFECTING_COMBAT gate above and the shapeshift gate below, which is
    // `CheckCast`'s own order.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4709-4720)
    if let Some(reason) = indoors_refusal(world, caster, spell) {
        return fail(world, reason);
    }
    // The override-class-script cast locks — "Loatheb Corrupted Mind and Nefarian class calls
    // spell failed". upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4764-4798)
    if let Some(reason) = override_script_refusal(world, caster, spell) {
        return fail(world, reason);
    }
    // The oracle resolves and validates the cast target before the mounted / reagents / focus /
    // power gates (Spell::CheckCast 4640-4993), then checks range at the CheckRange slot (5050)
    // just before CheckPower. We mirror that: combo + target validity + line of sight first, then
    // mounted/reagents/focus, then range/facing, then power and crowd-control.

    // Finishing moves need combo points on the cast target. Checked against the raw client target
    // so a combo spell with no target reports NO_COMBO_POINTS (for warriors the aura-state error
    // standing in for the Overpower dodge mark) rather than BAD_TARGETS — the oracle runs this
    // ahead of target validity. upstream: Spell::CheckCast (`NeedsComboPoints`, Spell.cpp:4640).
    if spells::needs_combo_points(spell)
        && !matches!(
            target,
            Some(t) if world.sim.combo.get(&caster).is_some_and(|&(on, points)| on == t && points > 0)
        )
    {
        const CLASS_WARRIOR: u8 = 1;
        let warrior = matches!(
            world.sim.map.get(caster),
            Some(Entity::Player(player)) if player.class == CLASS_WARRIOR
        );
        return fail(
            world,
            if warrior {
                Reason::CASTER_AURASTATE
            } else {
                Reason::NO_COMBO_POINTS
            },
        );
    }
    // A moving player may not start an auto-repeat spell, nor food or drink (whose aura the next
    // step would break). A falling-far Unstuck is spared, "to allow use it in falling case".
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4740-4747)
    if moving_refusal(world, caster, spell) {
        return fail(world, Reason::MOVING);
    }
    let offensive = spells::is_offensive(spell);
    // Whether the cast names a unit at all: with none, `CheckCast` checks the caster in its place
    // only when an effect targets him (`GetCheckCastSelfEffectMask`, "selfTargeting"), and skips
    // the unit-target block otherwise. There is no gate refusing an offensive cast that names no
    // unit: the "check targets" loop below refuses one whose modes need a unit, at its own place
    // in the order. upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4802-4816)
    let named_unit = target.is_some();
    let checked_unit =
        named_unit || super::check_cast_target::check_cast_self_effect_mask(spell) != 0;
    let mut target = target.unwrap_or(caster);
    // An offensive cast on another unit validates the target and the line of sight HERE — early,
    // before mounted/reagents/power, as the oracle does; the range and facing follow at the
    // CheckRange slot below, sharing the positions resolved now. upstream: Spell::CheckCast
    // (target alive + `IsWithinLOSInMap`, Spell.cpp:4751/4756).
    let engaged = if offensive && target != caster {
        if world.sim.map.get(target).is_none() || world.sim.respawn.respawns.contains_key(&target) {
            return fail(world, Reason::TARGETS_DEAD);
        }
        let (Some(caster_pos), Some(target_pos)) = (
            world.sim.map.get(caster).map(Entity::position),
            world.sim.map.get(target).map(Entity::position),
        ) else {
            return fail(world, Reason::BAD_TARGETS);
        };
        // No casting through walls — but a tree does not stop a spell: `CheckCast` passes
        // `ignoreM2Model = true`. upstream: Spell::CheckCast `IsWithinLOSInMap(target, true)`
        // (SPELL_FAILED_LINE_OF_SIGHT, Spell.cpp:4850).
        if let Some(nav) = world.nav.as_mut()
            && !nav.line_of_sight(
                (caster_pos.x, caster_pos.y, caster_pos.z + 2.0),
                (target_pos.x, target_pos.y, target_pos.z + 2.0),
                nav::IGNORE_M2,
            )
        {
            return fail(world, Reason::LINE_OF_SIGHT);
        }
        Some((caster_pos, target_pos))
    } else {
        None
    };
    // "The target is too low level for this rank." A rank-7 buff on a level-20 recipient is
    // refused outright, because the auto-downranking that would otherwise pick a rank they can
    // take is off by default (`AutoDownrank = 0`) and
    // [`SpellStore::select_aura_rank_for_level`](crate::spells::SpellStore::select_aura_rank_for_level)
    // then answers "no rank at all". The exemptions are the reference's: an item cast, a triggered
    // cast (this whole function is the untriggered path, so that one is structural), and
    // `SPELL_ATTR_EX2_ALLOW_LOW_LEVEL_BUFF`. The gate is a player's, and sits inside the target
    // block's `if (non_caster_target)`: a cast at the caster himself, or by a spell whose targets
    // are all the caster's own, never reaches it, and neither does a spell whose unit is a
    // `TARGET_UNIT_SCRIPT_NEAR_CASTER` fill-in, for which the whole block is skipped. Placed right
    // after the line-of-sight test, which is where `CheckCast` runs it.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4819-4821 the script-unit
    // skip, :4834 `non_caster_target`, :4851-4860) over classic/src/game/Spells/SpellMgr.cpp
    // `SpellMgr::SelectAuraRankForLevel` (:1167)
    if checked_unit
        && caster.is_player()
        && target != caster
        && !spells::is_spell_with_caster_source_targets_only(spell)
        && !spell_with_script_unit_target(spell)
        && item.is_none()
        && spell.attributes_ex2 & spells::SPELL_ATTR_EX2_ALLOW_LOW_LEVEL_BUFF == 0
    {
        let level = u32::from(world.sim.unit_level(target));
        let auto_downrank = world.sim.config.server.auto_downrank;
        if world
            .sim
            .spell_store
            .select_aura_rank_for_level(spell, level, auto_downrank)
            != Some(spell.id)
        {
            return fail(world, Reason::LOWLEVEL);
        }
    }
    // "Do not allow these spells to target creatures not tapped by us (Banish, Polymorph, many
    // quest spells)". upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4862-4866)
    if target != caster && world.tapped_by_someone_else(spell, caster, target) {
        return fail(world, Reason::CANT_CAST_ON_TAPPED);
    }
    // "If 0 spell effect empty - client not send target data (need use selection)": a
    // selfTargeting cast (no unit named) of a spell whose effect 1 is `TARGET_UNIT_ENEMY` is
    // re-aimed at the player's selection, and names it from here on — though the rest of the
    // target block still reads it as upstream's `m_caster == target` branch (no creature-type or
    // peaceful-target arm, no aura bounce). A client cast of such a spell had its slot filled from
    // the selection already (`HasMissingTargetFromClient`); a server cast had not. Fire Shield's
    // arm, which follows it upstream, answers the same `BAD_TARGETS` and is run first here.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4876-4891)
    if let Some(reason) = self_target_refusal(caster, spell, target, named_unit) {
        return fail(world, reason);
    }
    let mut retargeted = false;
    if !named_unit
        && checked_unit
        && !spell_with_script_unit_target(spell)
        && let Some(retarget) = world.selection_retarget(caster, spell)
    {
        match retarget {
            Ok(selection) => {
                target = selection;
                retargeted = true;
            }
            Err(reason) => return fail(world, reason),
        }
    }
    let target = target;
    // The creature-type gate: a spell with a `TargetCreatureType` mask names the kinds of unit it
    // may be cast on — Polymorph humanoids, beasts and critters, Banish demons and elementals,
    // Shackle Undead the undead. A unit of another type is refused, a player (always humanoid) with
    // the player-specific reason. A self-cast is never tested. upstream:
    // classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4914-4922) over
    // `Spell::CheckTargetCreatureType` (:6908-6923)
    if target != caster && !retargeted && !world.check_target_creature_type(target, spell) {
        return fail(
            world,
            if target.is_player() {
                Reason::TARGET_IS_PLAYER
            } else {
                Reason::BAD_TARGETS
            },
        );
    }
    // `MaxTargetLevel`: Mind Soothe and Soothe Animal cap the level of what they may be cast on.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5030-5031)
    if checked_unit
        && spell.max_target_level != 0
        && u32::from(world.sim.unit_level(target)) > spell.max_target_level
    {
        return fail(world, Reason::HIGHLEVEL);
    }
    // A POSITIVE spell whose target is immune to it is refused HERE, before the cast commits — no
    // mana, no global cooldown, no pre-cast. The case that matters is re-shielding: Power Word:
    // Shield on a target still carrying Weakened Soul (the mechanic-19 immunity) reports "target
    // aura state" and changes nothing. Letting it commit and then bounce off the per-target hit
    // roll instead spent the mana and the GCD *and* re-applied 6788 for a fresh 15 s, so a priest
    // who kept trying could lock his own target out of shields indefinitely.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4925-4927 —
    // `IsPositiveSpell(...) && target->IsImmuneToSpell(...)` → `SPELL_FAILED_TARGET_AURASTATE`)
    if checked_unit
        && spells::is_positive_spell(spell)
        && aura_immune_to_spell(spell, world.sim.aura.book.of(target), true, &|id| {
            world.sim.spell_store.get(id)
        })
    {
        return fail(world, Reason::TARGET_AURASTATE);
    }
    // "Caster must be facing the targets back": Shred's five ranks (via the client-visible
    // attribute pair, with Pounce held out by family flag) and Backstab (via the server-side
    // `SPELL_ATTR_SS_FACING_BACK` word). `IsFacingTargetsBack` is two-sided — the caster must be
    // outside the target's front half-circle AND have the target in its own — so spinning the
    // victim away with a knockback does not by itself unlock a Shred. Placed where `CheckCast`
    // runs it: inside the target block, after the low-level gate.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4929-4939) over
    // classic/src/game/Entities/Object.cpp `WorldObject::IsFacingTargetsBack` (:1530)
    if target != caster
        && spells::requires_facing_targets_back(spell)
        && !world.is_facing_targets_back(caster, target)
    {
        return fail(world, Reason::NOT_BEHIND);
    }
    // "Caster must be facing the targets front": the spell whose Attributes word is EXACTLY
    // `IS_ABILITY | NOT_SHAPESHIFT | DO_NOT_SHEATH | CANCELS_AUTO_ATTACK_COMBAT` — which in the 1.12
    // data is Gouge's five ranks (and three NPC copies) and nothing else. Two-sided, like its
    // back-facing twin: the victim must have the rogue in its front half-circle, and the rogue the
    // victim in its own.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4941-4943) over
    // classic/src/game/Entities/Object.cpp `WorldObject::IsFacingTargetsFront` (:1546)
    if target != caster
        && spell.attributes == FACING_FRONT_ATTRIBUTES
        && !world.is_facing_targets_front(caster, target)
    {
        return fail(world, Reason::NOT_INFRONT);
    }
    // A spell flagged `ONLY_PEACEFUL_TARGETS` (Sap, Distract) cannot be cast on a unit that is
    // already fighting. The caster itself is exempt — the Invisibility spells carry the flag too and
    // are self-cast. upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4946-4948)
    if target != caster
        && !retargeted
        && spell.attributes_ex & spells::SPELL_ATTR_EX_ONLY_PEACEFUL_TARGETS != 0
        && world.sim.unit_in_combat(target.raw())
    {
        return fail(world, Reason::TARGET_AFFECTING_COMBAT);
    }
    // "Check if more powerful spell applied on target": a targeted aura that cannot stack with a
    // similar, stronger one the target holds — or with a higher rank of itself — is refused before
    // anything is paid (Power Word: Fortitude rank 1 on a target wearing rank 6). Then the classic
    // effect-0 dispel needs an aura of its dispel type on the target. Neither runs for a cast that
    // names no unit and checks nobody, and the strength test never for the self-targeting case.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4952-5027)
    {
        let self_mask = super::check_cast_target::check_cast_self_effect_mask(spell);
        if named_unit || self_mask != 0 {
            let affected_mask = if named_unit {
                super::check_cast_target::check_cast_effect_mask(spell)
            } else {
                self_mask
            };
            if named_unit
                && world.aura_bounced(
                    caster,
                    Some(caster),
                    spell,
                    target,
                    affected_mask,
                    item.map(|cast| cast.item),
                )
            {
                return fail(world, Reason::AURA_BOUNCED);
            }
            if world.nothing_to_dispel(spell, target) {
                return fail(world, Reason::NOTHING_TO_DISPEL);
            }
        }
    }
    // "check targets": every single or chain unit mode needs a unit of the right kind — so a
    // `TARGET_UNIT_FRIEND` heal at a hostile is refused here, at cast start. The unit is the one the
    // cast named, else the caster for a self-targeting cast, else none.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5046-5094)
    {
        let self_targeting =
            !named_unit && super::check_cast_target::check_cast_self_effect_mask(spell) != 0;
        let unit = (named_unit || self_targeting).then_some(target);
        if let Some(reason) = check_targets_refusal(world, caster, spell, unit) {
            return fail(world, reason);
        }
    }
    // From here on the block names the selection a selfTargeting cast was re-aimed at.
    let named_unit = named_unit || retargeted;
    // The strength test above weighs the caster's spellmods mutably; take the caster back.
    let Some(Entity::Player(player)) = world.sim.map.get(caster) else {
        return false;
    };
    // The location gate: a spell with `spell_area` rows exists only where one of them fits, and the
    // hardcoded battleground arm covers the six `SPELL_ATTR_EX3_ONLY_BATTLEGROUNDS` spells plus the
    // named Alterac Valley recalls, Waiting to Resurrect and the three spirit-heal ids. Sits between
    // the low-level gate above and NOT_MOUNTED below, which is `CheckCast`'s own order.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5098-5106) over
    // classic/src/game/Spells/SpellMgr.cpp `SpellMgr::GetSpellAllowedInLocationError` (:2290)
    {
        let zone = player.position.zone;
        // The SUBZONE is only ever read by the DB-driven arm, and five rows in the whole 1.12
        // content reach it — so the terrain probe that resolves it is skipped for every other
        // spell rather than paid once per cast. The hardcoded arm below reads only the map.
        let area = if world.sim.spell_store.spell_areas(spell_id).is_empty() {
            0
        } else {
            crate::world::area_at_parts(
                world.nav.as_mut(),
                &mut world.sim.height,
                &world.sim.dbc,
                world.sim.map_id,
                player.position.x,
                player.position.y,
                player.position.z,
            )
            .unwrap_or(0)
        };
        if let Some(reason) =
            world.spell_allowed_in_location_error(spell_id, zone, area, Some(caster))
        {
            return fail(world, reason);
        }
    }
    // A mounted player cannot cast a normal spell — the cast is refused, NOT auto-dismounted.
    // The client cancels the mount aura (a `CMSG_CANCEL_AURA` handled by `cancel_aura`) before
    // it ever sends the cast, so a real cast arrives unmounted; this gate is the failsafe for a
    // still-mounted cast. upstream: `Spell::CheckCast` SPELL_FAILED_NOT_MOUNTED
    // (`!IsPassiveSpell && !SPELL_ATTR_ALLOW_WHILE_MOUNTED`, Spell.cpp:5020).
    if world.sim.aura.book.has_kind(caster, auras::AURA_MOUNTED)
        && spell.attributes & SPELL_ATTR_ALLOW_WHILE_MOUNTED == 0
    {
        return fail(world, Reason::NOT_MOUNTED);
    }
    // "if not item target then required item must be equipped": a spell that names an
    // `EquippedItemClass` needs a fitting item worn (Shield Wall a shield, Backstab a dagger in
    // any weapon slot). A spell aimed at an item checks that item instead, in its own arms below.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6536-6542)
    if let Some(reason) = equipped_item_refusal(world, caster, spell, item_target) {
        return fail(world, reason);
    }
    // Crafting reagents and the carried tools must be in the bags before the cast bar starts, and a
    // ranged weapon strike needs something to fire. upstream: `Spell::CheckItems`
    // (`SPELL_FAILED_REAGENTS` / `SPELL_FAILED_TOTEMS` / `SPELL_FAILED_NO_AMMO`, Spell.cpp:5115).
    // An untriggered cast ignores its item requirements only when it is channel-only or
    // cost-exempt. upstream: `Spell::IgnoreItemRequirements` (:6404-6407, `m_channelOnly ||
    // m_ignoreCosts`)
    if let Some(refusal) = check_items_refusal(
        world,
        caster,
        spell,
        target,
        item.as_ref(),
        channel_only || ignore_costs,
        false,
    ) {
        return refuse_items(world, caster, spell_id, refusal);
    }
    // A potion with nothing to restore is kept, cooldown and all.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (the consumable arm)
    if let Some(cast) = item
        && let Some(reason) = consumable_full_refusal(world, caster, spell, target, cast.item)
    {
        return fail(world, reason);
    }
    // `CheckItems`' item-target arms for a spell aimed at the partner's trade slot: an item that is
    // not the caster's refuses an own-item-only spell, a soulbound enchant and any disenchant.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6665-6720)
    if trade_slot.is_some()
        && let Some(reason) =
            trade_ops::trade_item_target_refusal(world, caster, spell, item_target)
    {
        return fail(world, reason);
    }
    // The same arms for an enchant on the caster's own item: the target must be one of the
    // caster's items (`SpellCastTargets::Update` resolves `TARGET_FLAG_ITEM` through
    // `GetItemByGuid`), and a permanent enchant needs the item's level to reach the spell's.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6665-6672, :6688-6691)
    if trade_slot.is_none()
        && let Some(reason) = own_item_target_refusal(world, caster, spell, item_target)
    {
        return fail(world, reason);
    }
    // Focus-bound spells (cooking at a fire) need their focus object nearby — checked after
    // reagents but before power, matching the oracle. upstream: `Spell::CheckCast`
    // (`SPELL_FAILED_REQUIRES_SPELL_FOCUS`, Spell.cpp:5040).
    if spell.requires_spell_focus != 0
        && !world.spell_focus_near(caster, spell.requires_spell_focus)
    {
        // This failure carries the required focus id after the reason byte, as the reference's
        // per-reason switch does. upstream: Spell::SendCastResult
        // (`SPELL_FAILED_REQUIRES_SPELL_FOCUS` -> `data << uint32(spellInfo->RequiresSpellFocus)`).
        send_cast_failure(world, caster, spell_id, Reason::REQUIRES_SPELL_FOCUS, 0);
        return false;
    }
    // WHICH casts get range-checked is not the same question as which get target-validated and
    // line-of-sight-checked. The oracle's `CheckRange` guard is `if (target && target !=
    // m_trueCaster)` and says nothing about offensiveness: a heal, a buff, a resurrect and a
    // Shadow Bolt are all range-checked, and only a self-cast is exempt. `engaged` above is the
    // narrower, offensive-only set, because the LoS and target-alive gates it also carries live at
    // a different oracle site (`Spell::CheckCast`, Spell.cpp:4850) with their own
    // `IsIgnoreLosSpell`/triggered exemptions. So the range gate widens the set here rather than
    // borrowing `engaged`'s. upstream: Spell::CheckRange (Spell.cpp:6240).
    let range_checked = match engaged {
        Some(pair) => Some(pair),
        None if target != caster => world
            .sim
            .map
            .get(caster)
            .map(Entity::position)
            .zip(world.sim.map.get(target).map(Entity::position)),
        None => None,
    };
    // Range and facing — the oracle's CheckRange, run after focus and before power, on the target
    // and positions resolved above. The band itself comes from
    // [`MapState::spell_min_max_range`](super::MapState), the `Spell::GetMinMaxRange`
    // transcription — which is where the melee/ranged split, the two combat reaches, the
    // `MELEE_LEEWAY` tail and the `SPELLMOD_RANGE` talents all live. Note in particular that a
    // `SPELL_RANGE_FLAG_MELEE` spell's band is its combined melee reach and NOT its DBC 5.0, and
    // that the minimum is padded by the reaches exactly as the maximum is. The too-far test
    // precedes the too-close one, as upstream orders them. A facing-required spell (the small
    // spell_facing set) cast by a player additionally needs the target in the front 180° arc.
    // upstream: Spell::CheckRange (`GetMinMaxRange` + `GetSpellFacingFlag & INFRONT`,
    // Spell.cpp:5050 / :6216-6250).
    if let Some((caster_pos, target_pos)) = range_checked {
        let dist = super::distance_3d(&caster_pos, &target_pos);
        let (min_range, max_range) = world.spell_min_max_range(caster, spell, Some(target));
        if dist > max_range {
            return fail(world, Reason::OUT_OF_RANGE);
        }
        if min_range > 0.0 && dist < min_range {
            return fail(world, Reason::TOO_CLOSE);
        }
        if caster.is_player()
            && world.sim.spell_store.requires_facing(spell_id)
            && !world.has_in_arc(caster, target, std::f32::consts::PI)
        {
            return fail(world, Reason::UNIT_NOT_INFRONT);
        }
    }
    // ...and its location arms: a cast that names only a ground point (Blizzard, Flamestrike,
    // Rain of Fire) is held to its range and line of sight to that point, and one that names only
    // a source point to that. upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckRange`
    // (:6252-6272)
    let target_mask = points.target_mask(named_unit, item_target.is_some());
    if let Some(reason) = location_range_refusal(world, caster, spell, target_mask, &points, true) {
        return fail(world, reason);
    }
    // Price the spell first: SPELLMOD_COST talents (Improved Fireball, etc.) trim the cost
    // BEFORE the affordability check, so a cost-reduction talent that brings a spell within mana
    // is not falsely rejected NO_POWER. upstream: `Spell::CalculatePowerCost` applies
    // SPELLMOD_COST ahead of `Spell::CheckPower` (Spell.cpp:5058).
    //
    // The three terms run in upstream's order: `power_cost` folds in the flat per-school
    // `SPELL_AURA_MOD_POWER_COST_SCHOOL` (73) auras, then SPELLMOD_COST, then the per-school
    // `SPELL_AURA_MOD_POWER_COST_SCHOOL_PCT` (72) multiplier (Lucifron's Curse) scales the lot.
    // upstream: `Spell::CalculatePowerCost` (the `UNIT_FIELD_POWER_COST_MODIFIER` /
    // `ApplySpellMod(SPELLMOD_COST)` / `UNIT_FIELD_POWER_COST_MULTIPLIER` sequence).
    //
    // A cast FROM an item costs no power at all ("item cast not used power"): the potion, the
    // trinket, the Magic Dust a warrior throws are priced 0 before any term is read, so a rage or
    // energy user is not refused NO_POWER for an item spell carrying a mana cost, and a mana user is
    // not charged it. upstream: classic/src/game/Spells/Spell.cpp `Spell::CalculatePowerCost`
    // (:6313-6315 — `if (castItem) return 0;`), `Spell::CheckPower` (:6375-6377)
    // `TRIGGERED_IGNORE_COSTS` skips `CheckPower` and so leaves `m_powerCost` at 0. upstream:
    // classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5151, `if (!m_ignoreCosts &&
    // !m_IsTriggeredSpell)`)
    let cost = if item.is_some() || ignore_costs {
        0
    } else {
        let base_cost = spells::power_cost(player, spell, &world.sim.aura.book);
        let modded_cost = world.modded_value(caster, spell, spells::SPELLMOD_COST, base_cost);
        spells::power_cost_multiplied(modded_cost, player, spell, &world.sim.aura.book)
    };
    let mut plan = match spells::plan(&world.sim.dbc, player, spell, cost) {
        Ok(plan) => plan,
        Err(reason) => return fail(world, cast_reason(reason)),
    };
    // upstream: `Spell::GetSpellCastTime` → `ApplySpellMod` (SPELLMOD_CASTING_TIME). Only the VALUE
    // here: this is still inside `CheckCast`, where the reference's `CalculatePowerCost` runs with
    // `finalUse = false` and nothing is charged for a cast that may yet be refused. The charge is
    // taken at the `prepare` point below, once every gate has passed.
    //
    // `GetSpellCastTime` in its order: the ranged-slot half-second joins the DBC base first, the
    // spellmod lands on that sum, and the caster's speed (casting speed for a spell, ranged attack
    // speed for a ranged-slot ability) scales the result last.
    // upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:143-162)
    plan.cast_ms += spells::ranged_slot_cast_bonus_ms(&world.sim.dbc, spell);
    let base_cast_ms = plan.cast_ms;
    plan.cast_ms = world.modded_value(caster, spell, spells::SPELLMOD_CASTING_TIME, plan.cast_ms);
    plan.cast_ms = world.hasted_cast_ms(caster, spell, plan.cast_ms);
    // Resolve the GCD now, while `spell` is still borrowed: SPELLMOD_GLOBAL_COOLDOWN talents
    // plus the category-133/1500 haste clamp. upstream: Player::AddGCD.
    plan.gcd_ms = world.global_cooldown_ms(caster, spell);
    // Crowd control refuses casts with the matching reason. The oracle's CheckCasterAuras runs
    // LAST — after CheckPower (Spell.cpp:5063) — UNLESS the cast itself purges the CC (an
    // immunity that punches through, e.g. PvP trinket / Will of the Forsaken / Berserker Rage).
    // upstream: Spell::CheckCasterAuras (`!CheckSpellCancelsStun/Fear/Confuse`).
    // The chain runs in upstream's precedence (stunned, silenced, pacified, fleeing, confused);
    // silence blocks magic casts (PreventionType SILENCE) and pacify physical abilities
    // (PreventionType PACIFY) — the prevention type is the discriminator, not whether the spell
    // deals damage. A refusing aura carrying a mechanic turns the failure into
    // `SPELL_FAILED_PREVENTED_BY_MECHANIC` naming it.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCasterAuras` (:6083-6099)
    if let Some((reason, mechanic)) = caster_cc_refusal(world, caster, spell) {
        if mechanic == 0 {
            return fail(world, reason);
        }
        send_cast_failure(
            world,
            caster,
            spell_id,
            Reason::PREVENTED_BY_MECHANIC,
            mechanic,
        );
        return false;
    }
    // A charmed caster's own client cast is refused while a charm aura it cannot purge holds it —
    // the aura's mechanic named when it carries one. Only the client's cast: a server cast (a
    // script's, the charmed player's own AI's) and a bot's are no `m_clientCast`. Any of the
    // refusals above overrides it, as upstream's later assignments to `result` do.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCasterAuras` (:6031-6036,
    // :6098-6099), `Spell::CheckSpellCancelsCharm` (:6123-6128); `m_clientCast` is set only by
    // `WorldSession::HandleCastSpellOpcode` (SpellHandler.cpp:390) and `Player::CastItemUseSpell`
    // (Player.cpp:7498) — never by the PlayerBots module's `PlayerbotAI::CastSpell`
    if client_cast
        && world.charmer_of(caster).is_some()
        && let Some(mechanic) = charm_refusal_mechanic(world, caster, spell)
    {
        if mechanic == 0 {
            return fail(world, Reason::CHARMED);
        }
        send_cast_failure(
            world,
            caster,
            spell_id,
            Reason::PREVENTED_BY_MECHANIC,
            mechanic,
        );
        return false;
    }
    // Nothing upstream refuses a cast for the one running, and no packet says so: only the AI asks
    // first (`CAST_FAIL_IS_CASTING`) and stays silent. A raw cast, the client's among them, waits on
    // nothing: it takes its slot at `Spell::Prepare` below, and a cast that takes none runs beside
    // what is there. upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::DoCastSpellIfCan`
    // (:178-179), classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3071-3072)
    let waits_for_running_cast = !raw_cast && !ignore_current_cast;
    if waits_for_running_cast && world.sim.cast.pending.contains_key(&caster) {
        return false;
    }
    let slot = CastSlot::of(spell, ignore_current_cast);
    // Reactive gate: the caster must hold the spell's aura state — Revenge's button lights on the
    // defense window, and the server check matches. Upstream reads `CasterAuraState` at no cast and
    // trusts the client to grey the button out, which is `UPSTREAM_BUGS.md` (`CasterAuraState` is
    // never checked at a cast); the gate is held to what the client or a bot's brain asks for, not
    // to the server's own casts, which never had a button.
    // upstream: the spell's `CasterAuraState` requirement, read only by
    // classic/src/game/Entities/Player.cpp `Player::IsNeedCastPassiveLikeSpellAtLearn` (:3448).
    if !server_cast
        && spell.caster_aura_state != 0
        && !aura_state::has_aura_state(world, caster, u32::from(spell.caster_aura_state))
    {
        return fail(world, Reason::CASTER_AURASTATE);
    }
    // `Spell::CheckCast`'s effect and aura switches, which upstream runs LAST — after `CheckItems`,
    // `CheckRange`, `CheckPower` and `CheckCasterAuras` — so they land here, shared with the
    // triggered and the creature's cast. The switches read the cast's unit target
    // (`m_targets.getUnitTarget()`): the unit the client named and nothing else — a
    // `TARGET_FLAG_SELF` cast (a craft, a self buff) carries none, since `CheckCast`'s
    // "selfTargeting" stand-in is a local of its target block and never reaches `m_targets` — and
    // its destination and source (Distract). A channel-only cast has passed `CheckCast` by now: it
    // executes no effect, so none of them is checked. upstream: classic/src/game/Spells/Spell.cpp
    // `SpellCastTargets::read` (:241-247), `Spell::CheckCast` (:4801-4815, :5163-5167,
    // :5185-5960)
    if !channel_only {
        let targets = super::check_cast_effects::EffectTargets {
            unit: (named_unit && target.is_unit() && world.sim.map.get(target).is_some())
                .then_some(target),
            named: target,
            item: item_target,
            cast_item: item.map(|cast| cast.item),
            strict: true,
        };
        let switch_points = super::cast_source::CastPoints {
            dest: points.dest,
            source: points.source,
        };
        let refusal = world.with_cast_points(caster, switch_points, |world| {
            world.effect_switch_refusal(caster, spell, targets, false)
        });
        match refusal {
            Some(super::check_cast_effects::EffectRefusal::Reason(reason)) => {
                return fail(world, reason);
            }
            // `SPELL_FAILED_DONT_REPORT`: the tame-failure packet IS the error, so no cast result
            // goes out at all. A tame's 5-second channel never starts either — this is
            // `CheckCast`, and gating at effect time would let the hunter channel to completion.
            Some(super::check_cast_effects::EffectRefusal::PetTameFailure(byte)) => {
                super::check_cast_effects::send_pet_tame_failure(world, caster, byte);
                return false;
            }
            // The summon arm's verdict is the registry's: the cast is held — no cast result, no
            // cost, no bar — and re-run, with the flags it was cast with, once it answers.
            Some(super::check_cast_effects::EffectRefusal::AwaitSummonVerdict(summonee)) => {
                world.hold_cast_for_summon_verdict(
                    caster,
                    spell_id,
                    summonee,
                    Box::new(move |world: &mut MapState| {
                        world.sim.cast.next_server_cast = server_cast;
                        world.sim.cast.next_raw_cast = raw_cast;
                        world.sim.cast.next_ignore_gcd = ignore_gcd;
                        world.sim.cast.next_ignore_cooldowns = ignore_cooldowns;
                        world.sim.cast.next_ignore_current_cast = ignore_current_cast;
                        world.sim.cast.next_hide_in_combat_log = hide_in_combat_log;
                        world.sim.cast.next_ignore_costs = ignore_costs;
                        world.sim.cast.ignore_hit_calculation = ignore_hit;
                        // `m_triggeredBySpellInfo` lives on the held `Spell` too.
                        world.sim.cast.next_triggered_by = triggered_by;
                        begin_cast_with_trade_slot(
                            world,
                            caster,
                            requested_spell,
                            requested_target,
                            item,
                            item_target,
                            points,
                            trade_slot,
                        );
                    }),
                );
                return false;
            }
            None => {}
        }
    }
    // "check trade slot case (last, for allow catch any another cast problems)": a cast aimed at
    // the partner's will-not-be-traded slot is not cast now. It is held on the caster's offer —
    // no cast bar, no cost, no cast result — and runs, paying its costs, when the trade completes
    // (`trade_ops::complete_trade`). Any other slot is not a valid target. A channel-only cast has
    // already left `CheckCast` (:5163-5167).
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5962-5980)
    if !channel_only && let Some(slot) = trade_slot {
        if slot != u64::from(crate::trade::TRADE_SLOT_NONTRADED) {
            return fail(world, Reason::ITEM_NOT_READY);
        }
        if !world.sim.interactions.trades.contains_key(&caster) {
            return fail(world, Reason::NOT_TRADING);
        }
        // `SPELL_FAILED_DONT_REPORT`: silently ignored here.
        trade_ops::set_trade_spell(world, caster, spell_id, item.map(|cast| cast.item));
        return false;
    }
    // A channel-only cast returned from `CheckCast` before any of the checks below: the
    // no-active-pets refusal and the spell's own `OnCheckCast` (Life Tap's health gate, a native
    // script's `check_cast`). upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast`
    // (:5163-5167, ahead of :5985-6002)
    if !channel_only && let Some(byte) = no_active_pets_refusal(world, caster, spell) {
        world.send_raw(caster, wire::SMSG_PET_TAME_FAILURE, vec![byte]);
        return false;
    }
    // Life Tap's health-as-power gate: FIZZLE when the computed cost exceeds the warlock's
    // current health (and the power check's refusal at exact equality), so a doomed tap is
    // refused here rather than completing as a silent no-op that eats the GCD.
    // upstream: `LifeTap::OnCheckCast` + `Spell::CheckPower` (the `POWER_HEALTH` arm).
    if !channel_only && let Some(reason) = world.life_tap_refusal(caster, spell) {
        return fail(world, reason);
    }
    // An auto-repeat ranged attack (Auto Shot, wand Shoot) does not resolve now: it arms the
    // auto-repeat slot and the periodic tick re-fires it on the ranged swing timer. The client
    // clears its cast lock on the OK result, exactly like a normal cast.
    // upstream: `Spell::SetCurrentCastedSpell(CURRENT_AUTOREPEAT_SPELL)`.
    if spells::is_auto_repeat(spell) && !auto_repeat_shot {
        // A raw cast of a generic auto-repeat spell breaks the generic cast and the channel.
        // upstream: classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4270-4282)
        if !waits_for_running_cast && slot.breaks_generic_cast(spell) {
            world.interrupt_pending_cast(caster);
            if world.cast_slot_breaks_channel(caster, slot, spell) {
                world.cancel_spell_channel(caster);
            }
        }
        // The slot takes one spell. upstream: classic/src/game/Entities/Unit.cpp
        // `Unit::SetCurrentCastedSpell` (:4226)
        if world.cast_slot_breaks_auto_repeat(caster, slot, spell) {
            world.cancel_auto_repeat(caster);
        }
        // The auto-repeat slot is armed from `Spell::Prepare` like any other client cast, so the
        // cast-start aura purge runs for it too (Auto Shot ends Feign Death).
        remove_auras_on_prepare(world, caster, spell_id, item.is_some());
        let (opcode, body) = update::cast_result_ok(spell_id);
        world.send_raw(caster, opcode, body);
        world.sim.melee.auto_repeat.insert(
            caster,
            AutoRepeatState {
                spell: spell_id,
                target,
                next_shot_at: now,
                first_cast: true,
            },
        );
        return true;
    }
    // `Spell::OnCheckCast(true)`: the core's per-spell arms, then the native spell script (the
    // target/aura-state checks the data can't express).
    // upstream: `Spell::CheckCast` (:6002) → `Spell::OnCheckCast` (:7914-7944)
    if !channel_only && let Some(reason) = world.on_check_cast_refusal(caster, spell, target, true)
    {
        return fail(world, reason);
    }
    // A fresh cast displaces a running channel — a CANCEL, not a completion: the displaced channel
    // reaches `Spell::cancel`, which pairs `SendChannelUpdate(0)` with
    // `SendInterrupted(SPELL_FAILED_INTERRUPTED)` so observers drop the channel bar too.
    // upstream: `Unit::SetCurrentCastedSpell` — `CURRENT_GENERIC_SPELL` interrupts
    // `CURRENT_CHANNELED_SPELL` → `Unit::InterruptSpell` → `Spell::cancel`.
    if world.cast_slot_breaks_channel(caster, slot, spell) {
        world.cancel_spell_channel(caster);
    }
    // A raw cast takes the slot from the cast in its caster's hands, a channel-only one too: the
    // ritual helper who clicks the portal mid-cast channels. upstream:
    // classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3071-3072) →
    // classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell`
    if !waits_for_running_cast && slot.breaks_generic_cast(spell) {
        world.interrupt_pending_cast(caster);
    }
    // A cast takes down a running auto-repeat only when THAT spell is flagged to go: wand Shoot is,
    // so the first spell cast stops the wand; Auto Shot is not and ticks through everything.
    // upstream: classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4241-4247,
    // :4263-4266)
    if world.cast_slot_breaks_auto_repeat(caster, slot, spell) {
        world.cancel_auto_repeat(caster);
    }
    // The melee slot takes one spell: a second breaks the first.
    // upstream: classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4226)
    if slot == CastSlot::Melee {
        world.cancel_melee_slot(caster);
    }
    // `Spell::Prepare`. Every gate is behind us, so this cast is definitely happening and the
    // cast-time fold is re-run as a `finalUse`: a charged SPELLMOD_CASTING_TIME (Presence of Mind,
    // Nature's Swiftness, Nature's Grace, Shadow Trance, Netherwind Focus) is recorded against this
    // cast now and cashed in when it completes. The comment on the reference's own line says why it
    // sits here and not in `CheckCast` — "calculated after first CheckCast check to prevent charge
    // counting for first CheckCast fail".
    //
    // The scope closes as `only_save`, which parks the ledger: a timed cast's charge must survive
    // the whole cast bar and only be taken at completion, and be handed back if the bar is broken.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3031-3035)
    world.begin_spell_mod_prepare(caster, spell_id, i64::from(base_cast_ms));
    // `Spell::Prepare`'s aura purge, at the START of the cast — so a 3 s cast bar begun in
    // Shadowmeld drops it the moment the bar appears, and laying a trap out of Feign Death ends the
    // feign before the trap exists.
    remove_auras_on_prepare(world, caster, spell_id, item.is_some());
    if let Some(spell) = world.sim.spell_store.get(spell_id).cloned() {
        dismiss_pet_on_spell_start(world, caster, &spell);
    }
    // Every non-triggered cast announces SMSG_SPELL_START — instants and queued swings
    // included, with their zero timer. The client hangs visuals AND the trade-skill/craft
    // window (TRADESPELL-attribute spells like First Aid 3273) off this packet; skipping
    // it for instants leaves those clicks dead. upstream: `Spell::prepare` — "will show
    // cast bar" `SendSpellStart()` runs unconditionally before the instant `cast()`.
    // `begin_cast` is the client-initiated entry point (`CMSG_CAST_SPELL` / an item use), never a
    // proc, so `m_hideInCombatLog` is false here — a triggered cast that still wants a cast bar
    // reaches the client through `execute_cast`'s `SMSG_SPELL_GO` instead.
    let (start_ammo, hidden) = world
        .sim
        .spell_store
        .get(spell_id)
        .map_or((None, false), |spell| {
            (
                world.cast_ammo(caster, spell),
                // upstream: `m_hideInCombatLog = … || (triggeredFlags &
                // TRIGGERED_HIDE_CAST_IN_COMBAT_LOG)` (Spell.cpp:471)
                spells::hides_cast_in_combat_log(spell, false) || hide_in_combat_log,
            )
        });
    let (start_opcode, start_body) = update::spell_start_with_targets(
        caster,
        spell_start_targets(
            target_mask,
            named_unit.then_some(target),
            item_target,
            &points,
        ),
        spell_id,
        plan.cast_ms,
        item.map(|cast| cast.item),
        start_ammo,
        hidden,
    );
    // A channel-only cast is never sent to a client: no SMSG_SPELL_START, no SMSG_SPELL_GO.
    // upstream: `Spell::SendSpellStart` (:3904) over `Spell::IsNeedSendToClient` (:7098-7099)
    if !channel_only && let Some(pos) = world.sim.map.get(caster).map(Entity::position) {
        for observer in world.players_near_pos(&pos) {
            world.send_raw(observer, start_opcode, start_body.clone());
        }
    }
    // upstream Eluna: PLAYER_EVENT_ON_SPELL_CAST — the cast passed validation and started (the
    // common point for instant, timed, and next-swing casts; `caster` is gated to a player
    // above). upstream: `Spell::prepare`.
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(PendingPluginEvent::SpellCast {
            player: caster,
            spell: spell_id,
        });
    // upstream Eluna: SPELL_EVENT_ON_CAST — the keyed (by spell id) cast event, at the same
    // begin-cast chokepoint; fires for whatever caster reaches `prepare` (player or creature).
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(PendingPluginEvent::CastSpell {
            spell: spell_id,
            caster,
        });
    if plan.on_next_swing {
        // Queued onto the next auto-attack swing (off-GCD); cost is paid when it lands.
        world.sim.melee.next_swing_spell.insert(
            caster,
            super::melee_state::QueuedSwing {
                spell: spell_id,
                cost: plan.cost,
                target,
            },
        );
        return true;
    }
    // A shot with a cast time of its own has started and will never go off: nothing casts it, the
    // shots go on coming. upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3568)
    if auto_repeat_shot && plan.cast_ms > 0 {
        return true;
    }
    if plan.gcd_ms > 0 {
        let ready = now + Duration::from_millis(u64::from(plan.gcd_ms));
        world.sim.cooldown_state.add_gcd_any(caster, ready, now);
        world.sim.cooldown_state.add_gcd_category(
            caster,
            spell.start_recovery_category,
            ready,
            now,
        );
    }
    if plan.cast_ms == 0 {
        // An instant cast runs `cast()` straight out of `Prepare`, and so its `CheckCast(false)`
        // too — whose only arm that differs from the check above is the one deferred to the cast's
        // end: room in the bags for a crafted product. upstream: `Spell::Prepare` (:3083-3084) →
        // `Spell::cast` (:3197-3206) → `Spell::CheckItems` (:6642-6662)
        if let Some(refusal) = world
            .sim
            .spell_store
            .get(spell_id)
            .cloned()
            .and_then(|spell| {
                check_items_refusal(
                    world,
                    caster,
                    &spell,
                    target,
                    item.as_ref(),
                    channel_only || ignore_costs,
                    true,
                )
            })
        {
            stop_cast(world, caster, spell_id, refusal);
            return false;
        }
        // ...and the open-lock arm's completion half: the in-use refusals and the orange roll.
        // upstream: `Spell::CheckCast(false)`'s `SPELL_EFFECT_OPEN_LOCK` arm.
        if let Some(reason) = world
            .sim
            .spell_store
            .get(spell_id)
            .cloned()
            .and_then(|spell| {
                open_lock_refusal(
                    world,
                    caster,
                    &spell,
                    target,
                    item_target,
                    item.map(|cast| cast.item),
                    false,
                )
            })
        {
            stop_cast(world, caster, spell_id, ItemsRefusal::Reason(reason, 0));
            return false;
        }
        // ...and `CheckCast(false)`'s last arm, `OnCheckCast(false)`: the pass a script prices or
        // marks the cast in (Summon Screecher Spirit's `RegisterHitBySpell`). A channel-only cast
        // has left `CheckCast` before it. upstream: `Spell::CheckCast` (:5163-5167, :6002)
        if !channel_only
            && let Some(reason) = world.on_check_cast_refusal(caster, spell, target, false)
        {
            stop_cast(world, caster, spell_id, ItemsRefusal::Reason(reason, 0));
            return false;
        }
        // Instant cast: expose the dest and the source only for the scope of this execute (the
        // area gathers read them), then clear them — no entry survives the call.
        if let Some(point) = points.dest {
            world.sim.cast.dests.insert(caster, point);
        }
        if let Some(point) = points.source {
            world.sim.cast.sources.insert(caster, point);
        }
        world.sim.cast.next_channel_only = channel_only;
        world.sim.cast.next_hide_in_combat_log = hide_in_combat_log;
        world.sim.cast.next_ignore_costs = ignore_costs;
        world.sim.cast.ignore_hit_calculation = ignore_hit;
        world.sim.cast.next_target_mask = Some(target_mask);
        world.sim.cast.next_triggered_by = triggered_by;
        execute_cast(
            world,
            caster,
            spell_id,
            target,
            plan.cost,
            item,
            item_target,
            false,
        );
        world.sim.cast.next_triggered_by = None;
        world.sim.cast.next_channel_only = false;
        world.sim.cast.next_ignore_costs = false;
        world.sim.cast.ignore_hit_calculation = false;
        world.sim.cast.next_target_mask = None;
        world.sim.cast.dests.remove(&caster);
        world.sim.cast.sources.remove(&caster);
    } else {
        let beside = slot.runs_beside_the_bar(spell);
        start_timed_cast(
            world,
            caster,
            beside,
            PendingCast {
                spell: spell_id,
                target,
                cost: plan.cost,
                complete_at: now + Duration::from_millis(u64::from(plan.cast_ms)),
                item,
                item_target,
                pushbacks: 0,
                cast_ms: plan.cast_ms,
                dest: points.dest,
                source: points.source,
                target_mask,
                channel_only,
                pet_cast: false,
                do_not_proc: false,
                hide_in_combat_log,
                ignore_hit,
                ignore_costs,
                ignore_cooldowns,
                triggered_by,
            },
        );
    }
    true
}

/// Puts a timed cast on its caster's bar, or beside it for a cast that holds no generic slot.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3071-3072)
pub(super) fn start_timed_cast(
    world: &mut MapState,
    caster: ObjectGuid,
    beside: bool,
    cast: PendingCast,
) {
    if beside {
        world.sim.cast.beside_casts.push((caster, cast));
    } else {
        let holds_move = world.sim.spell_store.get(cast.spell).is_some_and(|spell| {
            spell.interrupt_flags & spells::SPELL_INTERRUPT_FLAG_MOVEMENT != 0
        });
        world.sim.cast.pending.insert(caster, cast);
        // Immediately snap & halt any server-driven spline (creatures and clientless bots) the
        // moment a cast-time spell starts, instead of waiting for the next motion tick — keeps the
        // client's visual position locked to the server's position so melee players don't see
        // "Target too far away" on caster mobs.
        if holds_move && (!caster.is_player() || !world.sim.sessions.contains_key(&caster)) {
            world.sync_and_halt_mover(caster, Instant::now());
            if let Some(mm) = world.sim.motion_state.masters.get_mut(&caster) {
                mm.interrupt();
            }
        }
    }
}

/// `GetSpellCastTime` for a triggered `Spell`: 0 for a spell whose cast time is
/// `IsTriggeredSpellWithRedundantCastTime`'s (it costs mana: some triggered spells carry a redundant
/// copy of their parent spell's data for the client), otherwise the DBC time at the caster's
/// spell rank with the ranged-slot half second, through its `SPELLMOD_CASTING_TIME` and its
/// casting speed. Holy Light's 19968 script carrier is instant.
///
/// It is `Spell::Prepare`'s call, a `finalUse` (`consume = true`): a charged
/// `SPELLMOD_CASTING_TIME` it folds in is recorded against the cast now running, to be cashed in
/// when the cast completes — at once for an instant one, at its landing for a delayed one.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:104-172) with a `Spell`,
/// classic/src/game/Spells/Spell.cpp `Spell::IsTriggeredSpellWithRedundantCastTime` (:7105-7108),
/// `Spell::Prepare` (:3031-3035)
fn triggered_cast_ms(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> u32 {
    if spell.mana_cost != 0 || spell.mana_cost_percent != 0 {
        return 0;
    }
    let base = world.spell_cast_time_ms(caster, spell);
    if base == 0 {
        return 0;
    }
    let modded = world.modded_value(caster, spell, spells::SPELLMOD_CASTING_TIME, base);
    world.consume_spell_mods(
        caster,
        spell,
        spells::SPELLMOD_CASTING_TIME,
        i64::from(base),
    );
    world.hasted_cast_ms(caster, spell, modded)
}

/// Puts a triggered cast with a cast time on its caster's ledger, carrying the trigger state its
/// starter scoped around it — the triggering aura, the original caster and the casting object
/// keyed to this `(caster, spell)`, and a custom cast's base points — which the starter clears
/// once `execute_cast` returns.
fn delay_triggered_cast(world: &mut MapState, mut cast: DelayedTriggeredCast) {
    let key = (cast.caster, cast.spell);
    cast.triggered_by_aura = world.sim.cast.triggered_by_aura.get(&key).copied();
    cast.original_caster = world.sim.cast.original_caster.get(&key).copied();
    cast.casting_object = world
        .sim
        .cast
        .casting_object
        .filter(|scope| scope.caster == cast.caster && scope.spell == cast.spell);
    cast.base_points = world.sim.pending_custom_base_points.get(&key).copied();
    world.sim.cast.delayed_triggered.push(cast);
}

/// Runs the triggered casts whose cast time has run out, as `Spell::update` does for a `Spell`
/// left in `SPELL_STATE_CASTING` with no cast slot. A caster that has left the map took its casts
/// with it (they are events on it); a cast whose unit target has gone is cancelled — a dead one is
/// not, for a triggered cast, and neither does moving cancel one. A cast whose time is up is
/// `Spell::cast` with its check (`CheckCast(false)`), run as the cast it was started as.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3519-3566), `Spell::cast`
/// (:3160-3206), `SpellEvent::Execute` (:7149-7153)
pub(crate) fn land_delayed_triggered_casts(world: &mut MapState, now: Instant) {
    if world.sim.cast.delayed_triggered.is_empty() {
        return;
    }
    let mut due = Vec::new();
    for cast in std::mem::take(&mut world.sim.cast.delayed_triggered) {
        if world.sim.map.get(cast.caster).is_none() {
            continue;
        }
        if cast.target != cast.caster
            && cast.target.is_unit()
            && world.sim.map.get(cast.target).is_none()
        {
            cancel_delayed_triggered_cast(world, &cast);
            continue;
        }
        if now >= cast.lands_at {
            due.push(cast);
        } else {
            world.sim.cast.delayed_triggered.push(cast);
        }
    }
    for cast in due {
        land_delayed_triggered_cast(world, &cast);
    }
}

/// `Spell::cancel` on a triggered cast still waiting out its cast time: the charged spellmods it
/// recorded are handed back, the global cooldown of its recovery category is freed (`ResetGCD`), observers are told it failed, its caster is told it
/// was interrupted unless an aura triggered it, and the ground object, the held gameobject and the
/// tracked creature an earlier cast of the spell left go.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cancel` (:3100-3157, the
/// `SPELL_STATE_CASTING` arm), `Spell::SendCastResult` (:3815, silent for `m_triggeredByAuraSpell`)
fn cancel_delayed_triggered_cast(world: &mut MapState, cast: &DelayedTriggeredCast) {
    // The charged spellmods its `Prepare` recorded go back. upstream: `Spell::cancel` (:3110,
    // `ResetSpellModsDueToCanceledSpell`)
    world.reset_spell_mods_due_to_canceled_spell(cast.caster, cast.spell);
    world.reset_gcd_category(cast.caster, cast.spell);
    world.broadcast_spell_failure(cast.caster, cast.spell);
    if cast.triggered_by_aura.is_none() {
        send_cast_failure(
            world,
            cast.caster,
            cast.spell,
            crate::spells::CastFailure::INTERRUPTED,
            0,
        );
    }
    world.remove_cancelled_spell_objects(cast.caster, cast.spell);
}

/// Lands one delayed triggered cast: `execute_cast` with the state it was started with scoped
/// back around it, its cast time already spent.
fn land_delayed_triggered_cast(world: &mut MapState, cast: &DelayedTriggeredCast) {
    let key = (cast.caster, cast.spell);
    let outer_object = std::mem::replace(&mut world.sim.cast.casting_object, cast.casting_object);
    let outer_original = match cast.original_caster {
        Some(unit) => world.sim.cast.original_caster.insert(key, unit),
        None => world.sim.cast.original_caster.remove(&key),
    };
    let outer_by_aura = match cast.triggered_by_aura {
        Some(aura) => world.sim.cast.triggered_by_aura.insert(key, aura),
        None => world.sim.cast.triggered_by_aura.remove(&key),
    };
    let outer_base_points = match cast.base_points {
        Some(points) => world.sim.pending_custom_base_points.insert(key, points),
        None => world.sim.pending_custom_base_points.remove(&key),
    };
    world.sim.cast.next_instant_cast = true;
    world.sim.cast.next_cast_landing = true;
    world.sim.cast.next_do_not_proc = cast.do_not_proc;
    world.sim.cast.next_hide_in_combat_log = cast.hide_in_combat_log;
    world.sim.cast.ignore_hit_calculation = cast.ignore_hit;
    world.sim.cast.next_ignore_costs = cast.ignore_costs;
    world.sim.cast.next_force_costs = cast.force_costs;
    world.sim.cast.next_no_leash_reset = cast.no_leash_reset;
    world.sim.cast.next_triggered_by = cast.triggered_by;
    world.sim.cast.next_target_mask = cast.target_mask;
    world.with_cast_points(cast.caster, cast.points, |world| {
        execute_cast(
            world,
            cast.caster,
            cast.spell,
            cast.target,
            0,
            cast.item,
            cast.item_target,
            true,
        );
    });
    world.sim.cast.next_instant_cast = false;
    world.sim.cast.next_cast_landing = false;
    world.sim.cast.next_do_not_proc = false;
    world.sim.cast.next_hide_in_combat_log = false;
    world.sim.cast.ignore_hit_calculation = false;
    world.sim.cast.next_ignore_costs = false;
    world.sim.cast.next_force_costs = false;
    world.sim.cast.next_no_leash_reset = false;
    world.sim.cast.next_triggered_by = None;
    world.sim.cast.next_target_mask = None;
    match outer_base_points {
        Some(points) => world.sim.pending_custom_base_points.insert(key, points),
        None => world.sim.pending_custom_base_points.remove(&key),
    };
    match outer_by_aura {
        Some(aura) => world.sim.cast.triggered_by_aura.insert(key, aura),
        None => world.sim.cast.triggered_by_aura.remove(&key),
    };
    match outer_original {
        Some(unit) => world.sim.cast.original_caster.insert(key, unit),
        None => world.sim.cast.original_caster.remove(&key),
    };
    world.sim.cast.casting_object = outer_object;
}

/// Completes timed casts whose cast bar has finished.
///
/// Two reference steps ride this tick before the bar completes anything:
///
/// * a cast whose unit target has died (or left the map) while the bar was up is CANCELLED —
///   unless the spell is allowed to name a corpse — so no power, reagent or charge is spent on it;
/// * a bar that has run out re-runs the cast check before it executes (`CheckCast(false)`): range
///   (with the non-strict tolerance), line of sight, the carried items — including room for a
///   crafted product — and power. A failure stops the cast with its reason and takes nothing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3555-3561, the
/// `SPELL_STATE_CASTING` dead-target `cancel()`) and `Spell::cast` (:3166-3206 — the lost-target
/// `cancel()` and `CheckCast(false)` → `StopCast`)
pub(crate) fn finish_casts(world: &mut MapState, now: Instant) {
    // The gameobjects' bars ride a ledger of their own: an object runs several at once.
    world.finish_gameobject_casts(now);
    // So do the triggered casts waiting out a cast time, which hold no cast slot.
    land_delayed_triggered_casts(world, now);
    // And the untriggered casts that hold none either.
    finish_beside_casts(world, now);
    drop_lost_melee_slot_casts(world, now);
    let lost: Vec<ObjectGuid> = world
        .sim
        .cast
        .pending
        .iter()
        .filter(|&(&caster, cast)| timed_cast_lost_its_target(world, caster, cast))
        .map(|(&caster, _)| caster)
        .collect();
    for caster in lost {
        world.interrupt_cast(caster);
    }
    let done: Vec<ObjectGuid> = world
        .sim
        .cast
        .pending
        .iter()
        .filter(|(_, cast)| now >= cast.complete_at)
        .map(|(guid, _)| *guid)
        .collect();
    for caster in done {
        if let Some(cast) = world.sim.cast.pending.remove(&caster) {
            complete_timed_cast(world, caster, &cast, now);
        }
    }
}

/// Whether a timed cast's unit target has died or left the map, for a spell not allowed to name a
/// corpse. upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3528-3532, :3555-3559)
fn timed_cast_lost_its_target(world: &MapState, caster: ObjectGuid, cast: &PendingCast) -> bool {
    cast.target != caster
        && cast.target.is_unit()
        && world
            .sim
            .map
            .get(cast.target)
            .is_none_or(|unit| unit.health() == 0)
        && !world
            .sim
            .spell_store
            .get(cast.spell)
            .is_some_and(super::party_area_targets::allows_dead_target)
}

/// Runs [`CastState::beside_casts`] as `Spell::update` runs a `Spell` no slot holds: a caster that
/// has left the map took its casts with it, a cast whose target is lost is cancelled, and one
/// whose time is up goes off with its `CheckCast(false)`, nothing having interrupted it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3519-3566), `Spell::cast`
/// (:3160-3206), `Spell::SpellStart` (:3007-3008)
fn finish_beside_casts(world: &mut MapState, now: Instant) {
    if world.sim.cast.beside_casts.is_empty() {
        return;
    }
    let (mut lost, mut due) = (Vec::new(), Vec::new());
    for (caster, cast) in std::mem::take(&mut world.sim.cast.beside_casts) {
        if world.sim.map.get(caster).is_none() {
            continue;
        }
        if timed_cast_lost_its_target(world, caster, &cast) {
            lost.push((caster, cast));
        } else if now >= cast.complete_at {
            due.push((caster, cast));
        } else {
            world.sim.cast.beside_casts.push((caster, cast));
        }
    }
    for (caster, cast) in lost {
        world.cancel_timed_cast(caster, &cast);
    }
    for (caster, cast) in due {
        complete_timed_cast(world, caster, &cast, now);
    }
}

/// `Spell::update` on the spells waiting for their caster's swing: a caster that has left the map
/// took its spell with it, a target gone from the map cancels it, and a dead one cancels it for as
/// long as its cast time runs. Its timer ends nothing. A player's queued spell has no timer to run.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3527-3531, :3555-3559, :3568),
/// `Spell::SpellStart` (:3007-3008)
fn drop_lost_melee_slot_casts(world: &mut MapState, now: Instant) {
    let lost_queues: Vec<ObjectGuid> = world
        .sim
        .melee
        .next_swing_spell
        .iter()
        .filter(|&(&caster, queued)| named_unit_left_the_map(world, caster, queued.target))
        .map(|(&caster, _)| caster)
        .collect();
    for caster in lost_queues {
        world.cancel_melee_slot(caster);
    }
    if world.sim.cast.melee_slot.is_empty() {
        return;
    }
    let lost: Vec<ObjectGuid> = world
        .sim
        .cast
        .melee_slot
        .iter()
        .filter(|&(&caster, cast)| {
            named_unit_left_the_map(world, caster, cast.target)
                || (now < cast.complete_at && timed_cast_lost_its_target(world, caster, cast))
        })
        .map(|(&caster, _)| caster)
        .collect();
    for caster in lost {
        world.cancel_melee_slot(caster);
    }
    let map = &world.sim.map;
    world
        .sim
        .cast
        .melee_slot
        .retain(|&caster, _| map.get(caster).is_some());
}

/// Whether a cast's named unit is gone from the map. upstream: classic/src/game/Spells/Spell.cpp
/// `Spell::update` (:3527-3531)
fn named_unit_left_the_map(world: &MapState, caster: ObjectGuid, target: ObjectGuid) -> bool {
    target != caster && target.is_unit() && world.sim.map.get(target).is_none()
}

/// `Spell::cast` for the spell in `attacker`'s melee slot, run by its main-hand swing at `victim`,
/// the unit it strikes whoever it was cast at: `UPSTREAM_BUGS.md` (A queued melee spell strikes
/// the unit it was queued at, not the swing's victim). Whether it went off: `false` lets the swing
/// run, on an empty slot or a refused cast alike.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::AttackerStateUpdate` (:2632-2642),
/// classic/src/game/Spells/Spell.cpp `Spell::cast` (:3181-3206); vmangos: Objects/Unit.cpp
/// `Unit::AttackerStateUpdate` (:2177-2181)
pub(super) fn cast_melee_slot(
    world: &mut MapState,
    attacker: ObjectGuid,
    victim: ObjectGuid,
    now: Instant,
) -> bool {
    let Some(mut cast) = world.sim.cast.melee_slot.remove(&attacker) else {
        return false;
    };
    cast.target = victim;
    cast.target_mask |= wire::server::spell_cast::TARGET_FLAG_UNIT;
    complete_timed_cast(world, attacker, &cast, now)
}

/// `Spell::cast` for a timed cast whose time is up: its `CheckCast(false)`, then the landing with
/// the flags it was started with scoped back around it. Whether it went off.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3166-3206)
fn complete_timed_cast(
    world: &mut MapState,
    caster: ObjectGuid,
    cast: &PendingCast,
    now: Instant,
) -> bool {
    // A caster that has left the map took its cast with it: the spell event lives on the true
    // caster (`m_trueCaster->m_events`), and an object removed from the world kills its events. A
    // despawned gameobject's bar is the case this port can reach.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:3007-3008)
    if world.sim.map.get(caster).is_none() {
        return false;
    }
    if let Some(refusal) = completion_refusal(world, caster, cast, now) {
        if cast.pet_cast {
            stop_pet_cast(world, caster, cast.spell, refusal);
        } else {
            stop_cast(world, caster, cast.spell, refusal);
        }
        return false;
    }
    // Timed casts only ever come from a deliberate player/creature cast bar, never a
    // trigger. Re-expose the ground destination for the scope of this execute.
    if let Some(point) = cast.dest {
        world.sim.cast.dests.insert(caster, point);
    }
    if let Some(point) = cast.source {
        world.sim.cast.sources.insert(caster, point);
    }
    world.sim.cast.next_channel_only = cast.channel_only;
    world.sim.cast.next_pet_cast = cast.pet_cast;
    world.sim.cast.next_do_not_proc = cast.do_not_proc;
    world.sim.cast.next_hide_in_combat_log = cast.hide_in_combat_log;
    world.sim.cast.ignore_hit_calculation = cast.ignore_hit;
    world.sim.cast.next_ignore_costs = cast.ignore_costs;
    world.sim.cast.next_target_mask = Some(cast.target_mask);
    world.sim.cast.next_triggered_by = cast.triggered_by;
    execute_cast(
        world,
        caster,
        cast.spell,
        cast.target,
        cast.cost,
        cast.item,
        cast.item_target,
        false,
    );
    world.sim.cast.next_triggered_by = None;
    world.sim.cast.next_channel_only = false;
    world.sim.cast.next_pet_cast = false;
    world.sim.cast.next_do_not_proc = false;
    world.sim.cast.next_hide_in_combat_log = false;
    world.sim.cast.ignore_hit_calculation = false;
    world.sim.cast.next_ignore_costs = false;
    world.sim.cast.next_target_mask = None;
    world.sim.cast.dests.remove(&caster);
    world.sim.cast.sources.remove(&caster);
    true
}

/// `CheckCast(false)` for a timed cast whose bar has just run out: the gates that can have changed
/// while it was up. `None` lets the cast go off.
///
/// * the cooldowns (`IsSpellReady`, for every caster), unless the cast ignores them;
/// * line of sight to an offensive cast's target (the same set `begin_cast` tests);
/// * the items — reagents, tools and ammo still carried, and room for any crafted product;
/// * range, now non-strict: a non-melee spell gains 10% of its maximum, at most three yards, so a
///   target that drifts a step past the edge during the bar is still hit; and the facing a
///   `spell_facing` row demands;
/// * power, against the price fixed when the bar started.
///
/// A creature's cast is held to the line of sight and the non-strict range only, measured the way
/// its cast start measured them ([`MapState::creature_cast_check`]): the item and power arms are
/// player-only, and so is the `spell_facing` test (`m_trueCaster->IsPlayer()`).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast(false)` — `IsSpellReady`
/// (:4679-4686), the LOS arm (:4865),
/// `CheckItems` (:5115), `CheckRange(false)` (:5141 → :6216-6249) and `CheckPower` (:5150)
#[expect(
    clippy::too_many_lines,
    reason = "one `CheckCast(false)` pass, its arms in the reference's order: line of sight, the equipped item, the carried items, the open-lock and skinning completions, range, facing and power"
)]
pub(super) fn completion_refusal(
    world: &mut MapState,
    caster: ObjectGuid,
    cast: &PendingCast,
    now: Instant,
) -> Option<ItemsRefusal> {
    use crate::spells::CastFailure as Reason;
    /// upstream: SpellDefines.h `SPELL_ATTR_ALLOW_CAST_WHILE_DEAD` (bit 23).
    const SPELL_ATTR_ALLOW_CAST_WHILE_DEAD: u32 = 0x0080_0000;
    /// upstream: SpellDefines.h `SPELL_ATTR_PASSIVE` (bit 6).
    const SPELL_ATTR_PASSIVE: u32 = 0x0000_0040;
    /// "no more than `MAX_SPELL_RANGE_TOLERANCE`". upstream: the `std::min(3.f, …)` literal.
    const MAX_SPELL_RANGE_TOLERANCE: f32 = 3.0;
    let spell = world.sim.spell_store.get(cast.spell).cloned()?;
    // A cast nothing interrupted when its caster died stops here. upstream: `Spell::CheckCast`
    // (:4692-4693)
    if caster.is_player()
        && world
            .sim
            .map
            .get(caster)
            .is_some_and(|unit| !unit.is_alive())
        && spell.attributes & (SPELL_ATTR_ALLOW_CAST_WHILE_DEAD | SPELL_ATTR_PASSIVE) == 0
    {
        return Some(ItemsRefusal::Reason(Reason::CASTER_DEAD, 0));
    }
    // "check cooldowns to prevent cheating": `IsSpellReady` runs again, so a spell, category or
    // category-global recovery, or a school lockout, that started while the bar was up stops the
    // cast. The global cooldown is not re-read (`strict` only).
    if !cast.ignore_cooldowns
        && !spells::is_passive(&spell)
        && !world.spell_ready(caster, &spell, cast.item.as_ref(), now)
    {
        return Some(ItemsRefusal::Reason(Reason::NOT_READY, 0));
    }
    let target = cast.target;
    if !caster.is_player() {
        if let Some(reason) =
            non_player_completion_refusal(world, caster, &spell, target, MAX_SPELL_RANGE_TOLERANCE)
        {
            return Some(ItemsRefusal::Reason(reason, 0));
        }
        if !cast.ignore_costs
            && let Err(reason) = world.creature_caster_aura_check(caster, &spell)
        {
            return Some(ItemsRefusal::Reason(reason, 0));
        }
        // `OnCheckCast(false)` closes a creature's or an object's check as it closes a player's.
        // upstream: `Spell::CheckCast` (:6002), asked for every caster
        return world
            .on_check_cast_refusal(caster, &spell, target, false)
            .map(|reason| ItemsRefusal::Reason(reason, 0));
    }
    let positions = (target != caster)
        .then(|| {
            world
                .sim
                .map
                .get(caster)
                .map(Entity::position)
                .zip(world.sim.map.get(target).map(Entity::position))
        })
        .flatten();
    if let Some((caster_pos, target_pos)) = positions
        && spells::is_offensive(&spell)
        && let Some(nav) = world.nav.as_mut()
        && !nav.line_of_sight(
            (caster_pos.x, caster_pos.y, caster_pos.z + 2.0),
            (target_pos.x, target_pos.y, target_pos.z + 2.0),
            nav::IGNORE_M2,
        )
    {
        return Some(ItemsRefusal::Reason(Reason::LINE_OF_SIGHT, 0));
    }
    if let Some(reason) = equipped_item_refusal(world, caster, &spell, cast.item_target) {
        return Some(ItemsRefusal::Reason(reason, 0));
    }
    if let Some(refusal) = check_items_refusal(
        world,
        caster,
        &spell,
        target,
        cast.item.as_ref(),
        cast.channel_only || cast.ignore_costs,
        true,
    ) {
        return Some(refusal);
    }
    // `Spell::cast`'s `CheckCast(false)`: the open-lock arm again, now with its in-use refusals.
    if let Some(reason) = open_lock_refusal(
        world,
        caster,
        &spell,
        target,
        cast.item_target,
        cast.item.map(|item| item.item),
        false,
    ) {
        return Some(ItemsRefusal::Reason(reason, 0));
    }
    // ...and the skinning arm, now with its orange-difficulty failure roll.
    if let Some(reason) = skinning_refusal(world, caster, &spell, target, false) {
        return Some(ItemsRefusal::Reason(reason, 0));
    }
    if let Some((caster_pos, target_pos)) = positions {
        let dist = super::distance_3d(&caster_pos, &target_pos);
        let (min_range, mut max_range) = world.spell_min_max_range(caster, &spell, Some(target));
        if !world.sim.dbc.spell_range_is_melee(spell.range_index) {
            max_range += MAX_SPELL_RANGE_TOLERANCE.min(max_range * 0.1);
        }
        if dist > max_range {
            return Some(ItemsRefusal::Reason(Reason::OUT_OF_RANGE, 0));
        }
        if min_range > 0.0 && dist < min_range {
            return Some(ItemsRefusal::Reason(Reason::TOO_CLOSE, 0));
        }
        if world.sim.spell_store.requires_facing(cast.spell)
            && !world.has_in_arc(caster, target, std::f32::consts::PI)
        {
            return Some(ItemsRefusal::Reason(Reason::UNIT_NOT_INFRONT, 0));
        }
    }
    // The location arms, with the same non-strict tolerance. upstream: `Spell::CheckRange`
    // (:6252-6272)
    if let Some(reason) = location_range_refusal(
        world,
        caster,
        &spell,
        cast.target_mask,
        &CastPoints {
            source: cast.source,
            dest: cast.dest,
            client_mask: None,
        },
        false,
    ) {
        return Some(ItemsRefusal::Reason(reason, 0));
    }
    if let Some(Entity::Player(player)) = world.sim.map.get(caster)
        && let Err(reason) = spells::plan(&world.sim.dbc, player, &spell, cast.cost)
    {
        return Some(ItemsRefusal::Reason(cast_reason(reason), 0));
    }
    // `CheckCasterAuras` closes the block a cost-free cast skips: a stun, silence or the like that
    // came after the cast started, and interrupted nothing, stops it here.
    // upstream: `Spell::CheckCast` (:5151-5160)
    if !cast.ignore_costs
        && let Some((reason, mechanic)) = caster_cc_refusal(world, caster, &spell)
    {
        return Some(if mechanic == 0 {
            ItemsRefusal::Reason(reason, 0)
        } else {
            ItemsRefusal::Reason(Reason::PREVENTED_BY_MECHANIC, mechanic)
        });
    }
    // `OnCheckCast(false)`, the check's last arm — the pass a script prices or marks the cast in
    // (Summon Screecher Spirit's `RegisterHitBySpell`). A channel-only cast has left `CheckCast`
    // before it. upstream: `Spell::CheckCast` (:5163-5167, :6002)
    if cast.channel_only {
        return None;
    }
    world
        .on_check_cast_refusal(caster, &spell, target, false)
        .map(|reason| ItemsRefusal::Reason(reason, 0))
}

/// The line-of-sight and non-strict range arms of [`completion_refusal`] for a creature's or an
/// object's cast, measured the way its cast start measured them
/// ([`MapState::creature_cast_check`]). A cast at its own caster has neither.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast(false)` — the LOS arm (:4865) and
/// `CheckRange(false)` (:5141 → :6216-6249)
fn non_player_completion_refusal(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    tolerance: f32,
) -> Option<crate::spells::CastFailure> {
    use crate::spells::CastFailure as Reason;
    if target == caster {
        return None;
    }
    let (Some(from), Some(to)) = (
        world.sim.map.get(caster).map(Entity::position),
        world.sim.map.get(target).map(Entity::position),
    ) else {
        return None;
    };
    if !super::select_attacking::is_ignore_los_spell(spell)
        && !world.within_los_with_m2(caster, target, nav::IGNORE_M2)
    {
        return Some(Reason::LINE_OF_SIGHT);
    }
    let dist = super::distance_3d(&from, &to);
    let (min_range, mut max_range) = world.spell_min_max_range(caster, spell, Some(target));
    if !world.sim.dbc.spell_range_is_melee(spell.range_index) {
        max_range += tolerance.min(max_range * 0.1);
    }
    if dist > max_range {
        return Some(Reason::OUT_OF_RANGE);
    }
    if min_range > 0.0 && dist < min_range {
        return Some(Reason::TOO_CLOSE);
    }
    None
}

/// `Spell::StopCast`: a cast refused at completion reports its reason to the caster (or, for a
/// crafted item with nowhere to go, only the inventory error), tells everyone nearby to drop the
/// cast bar, and hands back the charged spellmods it had reserved — no power, reagent, ammo or
/// item charge is taken.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::StopCast` (:7857-7864)
pub(super) fn stop_cast(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    refusal: ItemsRefusal,
) {
    refuse_items(world, caster, spell_id, refusal);
    world.broadcast_spell_failure(caster, spell_id);
    world.reset_spell_mods_due_to_canceled_spell(caster, spell_id);
}

/// [`stop_cast`] for a pet's commanded cast (`m_petCast`): the refusal goes to the pet's
/// controlling player through the pet opcode, not to the pet. A pet carries no bags, so its
/// refusal is always a plain reason.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3197-3206, `SendCastResult` then
/// `SendInterrupted`) over `Spell::SendCastResult` (:3813-3841, the `m_petCast` recipient)
pub(super) fn stop_pet_cast(
    world: &mut MapState,
    pet: ObjectGuid,
    spell_id: u32,
    refusal: ItemsRefusal,
) {
    if let ItemsRefusal::Reason(reason, _) = refusal {
        super::pet_ops::send_pet_cast_failed(world, pet, spell_id, reason);
    }
    world.broadcast_spell_failure(pet, spell_id);
    world.reset_spell_mods_due_to_canceled_spell(pet, spell_id);
}

/// Runs the native spell script bound to `spell_id`'s `OnEffectExecute`, if any, with the
/// script context centred on the spell's `target`. Returns whether a script handled it.
/// upstream: the `SpellScript::OnEffectExecute` dispatch in `Spell::Effect*`.
pub(crate) fn dispatch_spell_effect(
    world: &mut MapState,
    spell_id: u32,
    caster: ObjectGuid,
    target: ObjectGuid,
) -> bool {
    let registry = world.sim.script_services.registry.clone();
    if registry.spell_script(spell_id).is_none() {
        return false;
    }
    // A spell script re-casting its own spell (Thousand Blades → nine triggered copies) must not
    // recurse into this dummy effect again; the triggered copies' damage still lands through the
    // normal effect path. upstream: the `if (spell->m_IsTriggeredSpell) return;` guard.
    if !world.sim.cast.effects_in_flight.insert((caster, spell_id)) {
        return true;
    }
    let previous = world.sim.cast.current_script.replace((caster, spell_id));
    let mut ctx = ScriptCtx {
        task: world,
        me: target,
    };
    if let Some(script) = registry.spell_script(spell_id) {
        script.on_effect(&mut ctx, caster);
    }
    world.sim.cast.current_script = previous;
    world.sim.cast.effects_in_flight.remove(&(caster, spell_id));
    true
}

/// Fires the bound [`SpellScript::on_effect_execute`] for effect `eff_index` executing on `target`,
/// if any. A no-op when no script is bound. upstream: classic/src/game/Spells/Spell.cpp
/// `Spell::HandleEffect` → `Spell::OnEffectExecute(effIndex)`.
pub(crate) fn dispatch_spell_effect_execute(
    world: &mut MapState,
    spell_id: u32,
    caster: ObjectGuid,
    target: ObjectGuid,
    eff_index: usize,
) {
    let registry = world.sim.script_services.registry.clone();
    let Some(script) = registry.spell_script(spell_id) else {
        return;
    };
    // Identify the executing cast so the hook's `cast_value` reads ITS script value (Gothik's
    // Shadow Bolt re-casts only from a cast whose value is not `1`). upstream: `OnEffectExecute`
    // is handed the `Spell*` whose `GetScriptValue` it reads.
    let previous = world.sim.cast.current_script.replace((caster, spell_id));
    let mut ctx = ScriptCtx {
        task: world,
        me: target,
    };
    script.on_effect_execute(&mut ctx, caster, eff_index);
    world.sim.cast.current_script = previous;
}

/// Fires the bound [`SpellScript::on_hit`] for one struck (hit) target, if any. A no-op when no
/// script is bound. The hook runs on its cast (`current_script`), so it reads and writes that
/// cast's script value as the other hooks do. upstream: `SpellScript::OnHit(Spell*, …)`, whose
/// `spell->GetScriptValue()` is the cast's `m_scriptValue`.
pub(crate) fn dispatch_spell_on_hit(
    world: &mut MapState,
    spell_id: u32,
    caster: ObjectGuid,
    target: ObjectGuid,
) {
    let registry = world.sim.script_services.registry.clone();
    let Some(script) = registry.spell_script(spell_id) else {
        return;
    };
    let previous = world.sim.cast.current_script.replace((caster, spell_id));
    let mut ctx = ScriptCtx {
        task: world,
        me: target,
    };
    script.on_hit(&mut ctx, caster);
    world.sim.cast.current_script = previous;
}

/// Fires the bound [`SpellScript::on_miss`] for one target the cast avoided, if any. A no-op when no
/// script is bound. Like [`dispatch_spell_on_hit`] it runs on its cast (`current_script`).
/// upstream: `SpellScript::OnHit(spell, missInfo)` on the miss arm.
fn dispatch_spell_on_miss(
    world: &mut MapState,
    spell_id: u32,
    caster: ObjectGuid,
    target: ObjectGuid,
    miss: SpellMiss,
) {
    let registry = world.sim.script_services.registry.clone();
    let Some(script) = registry.spell_script(spell_id) else {
        return;
    };
    let previous = world.sim.cast.current_script.replace((caster, spell_id));
    let mut ctx = ScriptCtx {
        task: world,
        me: target,
    };
    script.on_miss(&mut ctx, caster, miss);
    world.sim.cast.current_script = previous;
}

/// Raises the `PROC_EX_CAST_END` event a cast owes its caster.
///
/// **Independent of whether the spell hit.** Upstream raises it in `Spell::cast`, in both the
/// delayed and the immediate branch, and only then calls `handle_immediate()` → `DoAllEffectOnTarget`
/// — which is where the per-target miss roll happens. So a spell every target resisted still raises
/// it. This port resolves misses earlier than upstream does, so the fully-missed path has to raise
/// the event itself or the caster silently loses the proc; a shaman whose Lightning Bolt resisted
/// got no Elemental Focus Clearcasting, roughly one cast in twenty.
///
/// The caster side only: upstream passes `procVictim = 0` ("no victim proc dependent on successful
/// cast for caster") and damage 0, because "critical hit related part is currently done on hit so
/// proc there".
///
/// This is the event a `spell_proc_event` row has to NAME to fire from — `Aura::CanProcFrom` refuses
/// a cast end to every aura whose row leaves `procEx` at NONE, which is why raising it does not
/// double-fire the ordinary on-hit procs. In the 1.12 data exactly one row names it: Shaman
/// Elemental Focus 16164 (`procEx 0x80000`, schoolmask fire/nature/frost).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3336-3352)
fn raise_cast_end_proc(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: &spells::SpellTemplate,
    spell_id: u32,
    now: Instant,
) {
    let (cast_end_attacker, _) =
        super::prepare_masks_for_proc_system(spell, spells::is_positive_spell(spell));
    if cast_end_attacker != 0 {
        world.trigger_procs(
            caster,
            target,
            cast_end_attacker,
            spells::PROC_EX_CAST_END,
            spell_id,
            0,
            now,
        );
    }
}

/// Raises the cast-end proc ([`raise_cast_end_proc`]) from inside a cast's landing scope, with the
/// walk's landing plan and magnet scope held out of its reach: the event is the caster's alone
/// (no target info, so no magnet flag), and whatever it casts is a cast of its own.
///
/// Every cast that goes off raises it here — after the immediate phase (the targetless and item
/// effects, the caster's own entry) and BEFORE `handle_immediate` walks the targets, for delayed
/// and instant casts alike. upstream: classic/src/game/Spells/Spell.cpp `Spell::cast`
/// (:3292-3352)
fn raise_cast_end_outside_the_walk(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: &spells::SpellTemplate,
    now: Instant,
) {
    outside_the_walk(world, |world| {
        raise_cast_end_proc(world, caster, target, spell, spell.id, now);
    });
}

/// Runs `step` — a step of the cast's own, not of any one target's — from inside its landing scope
/// with the walk's landing plan and magnet scope held out of its reach, so whatever it casts is a
/// cast of its own. upstream: the `Spell` members a nested `Spell` does not share
fn outside_the_walk(world: &mut MapState, step: impl FnOnce(&mut MapState)) {
    let plan = world.sim.cast.landing_plan.take();
    let magnet = world.sim.cast.magnet_struck.take();
    step(world);
    world.sim.cast.magnet_struck = magnet;
    world.sim.cast.landing_plan = plan;
}

/// An instant's `m_UniqueTargetInfo` walk as its unit landing runs it: the landings arrive in
/// gathering order, and the avoided entries are slotted between them.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_immediate` (:3364-3365)
#[derive(Debug, Default)]
pub(crate) struct LandingWalk {
    /// `slots[i]`: the avoiders walked just before landing `i`; the last slot, after the final
    /// landing.
    pub(crate) slots: Vec<Vec<(ObjectGuid, SpellMiss)>>,
    /// Each landing's own entry: the struck unit, or the reflector whose reflected landing strikes
    /// the caster.
    pub(crate) origins: Vec<ObjectGuid>,
    /// `m_canTrigger` for the avoiders' procs. upstream: `Spell::m_canTrigger`
    pub(crate) can_trigger: bool,
}

/// The `TARGET_LOCATION_DATABASE` destination of `spell`: its `spell_target_position` row, when a
/// live effect slot names that target mode and the row lies on this map.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap`
/// (`case TARGET_LOCATION_DATABASE`, :1824-1838)
pub(super) fn database_destination(
    world: &MapState,
    spell: &spells::SpellTemplate,
) -> Option<(f32, f32, f32)> {
    /// `TARGET_LOCATION_DATABASE`. upstream: classic/src/game/Spells/SpellTargetDefines.h.
    const TARGET_LOCATION_DATABASE: u32 = 17;
    let names_database = (0..spells::MAX_EFFECT_INDEX).any(|slot| {
        spell.effect.get(slot).copied().unwrap_or(0) != 0
            && (spell.implicit_target_a.get(slot) == Some(&TARGET_LOCATION_DATABASE)
                || spell.implicit_target_b.get(slot) == Some(&TARGET_LOCATION_DATABASE))
    });
    if !names_database {
        return None;
    }
    let row = world.sim.spell_store.target_position(spell.id)?;
    (row.map == world.sim.map_id).then_some((row.x, row.y, row.z))
}

/// `TARGET_LOCATION_UNIT_POSITION`'s destination: the position of the cast's unit target, when any
/// effect slot names that mode and the target is a unit on this map.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2006-2011)
fn unit_position_destination(
    world: &MapState,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
) -> Option<(f32, f32, f32)> {
    /// `TARGET_LOCATION_UNIT_POSITION`. upstream: SpellTargetDefines.h `SpellTarget` (:87)
    const TARGET_LOCATION_UNIT_POSITION: u32 = 63;
    let names_mode = spell
        .implicit_target_a
        .iter()
        .chain(&spell.implicit_target_b)
        .any(|&mode| mode == TARGET_LOCATION_UNIT_POSITION);
    if !names_mode {
        return None;
    }
    match world.sim.map.get(target)? {
        Entity::Player(_) | Entity::Creature(_) => {
            let at = world.sim.map.get(target)?.position();
            Some((at.x, at.y, at.z))
        }
        Entity::GameObject(_) => None,
    }
}

/// Casts `spell_id` from `caster` at `target`, guarded by the `MaxSpellCastsInChain` recursion
/// fuse. The real work is in [`execute_cast_inner`]; this wrapper only maintains the depth counter
/// (so it balances across every early return the inner has) and refuses the cast if a chain runs
/// away, rather than overflowing the stack.
///
/// A legitimate trigger chain (a cast that triggers a spell that procs another) is only a handful
/// deep; anything past the bound is a runaway cycle — an apply-aura ↔ remove-aura bridge with a
/// data-driven spell pair, or a dense `AoE` → proc → `AoE` / damage → death → on-death-cast
/// cascade. Each `execute_cast` level drags ~8 large frames behind it (`land_spell` →
/// `apply_damage` → `kill_creature` → `trigger_procs`, all `#[expect(too_many_lines)]`) plus a
/// cloned `SpellTemplate`, so an unbounded cycle overflows a map thread's stack; the fuse converts
/// that into a logged refusal that names the offending spell.
///
/// The counter this port keeps is per-MAP rather than upstream's per-`WorldObject` `m_castCounter`,
/// which makes it strictly the tighter of the two: a chain that hops between casters is counted
/// once for the whole chain here and once per caster upstream, and the port's counter is what
/// actually bounds the Rust stack the recursion is running on.
/// `server.max_spell_casts_in_chain = 0` disables the fuse entirely, exactly as upstream's
/// `if (maxCasts && ...)` does.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::CheckAndIncreaseCastCounter`
/// (:3091) / `WorldObject::DecreaseCastCounter` (Object.h:1153), as called around
/// classic/src/game/Spells/Spell.cpp `Spell::cast` (:3165, :3185, :3264, :3356, :7862)
#[expect(clippy::too_many_arguments)]
pub(crate) fn execute_cast(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    target: ObjectGuid,
    cost: u32,
    item: Option<ItemCast>,
    item_target: Option<ObjectGuid>,
    triggered: bool,
) {
    execute_cast_reporting(
        world,
        caster,
        spell_id,
        target,
        cost,
        item,
        item_target,
        triggered,
    );
}

/// Marks the NEXT [`execute_cast`] as upstream's `Unit::CastSpell(unit, …)` with a non-null unit:
/// `SpellCastTargets::setUnitTarget` flags `TARGET_FLAG_UNIT`, even when that unit is the caster
/// itself (`CastSpell(this, …)`). Such a cast is never `CheckCast`'s selfTargeting cast: its target
/// block runs at the named unit, the exclude-caster arm included, and its effect arms read it as
/// `m_targets.getUnitTarget()`. Call it right before the cast it marks.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1494-1495),
/// classic/src/game/Spells/Spell.cpp `SpellCastTargets::setUnitTarget` (:138-147)
pub(crate) fn mark_next_cast_at_unit(world: &mut MapState) {
    world.sim.cast.next_target_mask = Some(wire::server::spell_cast::TARGET_FLAG_UNIT);
}

/// Marks the NEXT [`execute_cast`] as upstream's `Unit::CastSpell(nullptr, …)`: the block names no
/// unit (`TARGET_FLAG_SELF`, a zero mask; `setUnitTarget(nullptr)` returns at once). The port
/// still hands such a cast its caster as the target it fills its own targets around. Call it right
/// before the cast it marks.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1494-1495),
/// classic/src/game/Spells/Spell.cpp `SpellCastTargets::setUnitTarget` (:140-141)
pub(crate) fn mark_next_cast_untargeted(world: &mut MapState) {
    world.sim.cast.next_target_mask = Some(0);
}

/// [`mark_next_cast_at_unit`], unless the caller already marked the next cast: the default of a
/// wrapper whose callers mostly name a unit (`CastCustomSpell(target, …)`,
/// `CastSpell(target, …, originalCaster)`), so the one that mirrors `CastSpell(nullptr, …)` marks
/// [`mark_next_cast_untargeted`] before calling it.
pub(crate) fn mark_next_cast_at_unit_by_default(world: &mut MapState) {
    if world.sim.cast.next_target_mask.is_none() {
        mark_next_cast_at_unit(world);
    }
}

/// `caster->CastSpell(target, spell, TRIGGERED_OLD_TRIGGERED)` with a non-null `target`, which may
/// be the caster itself (`CastSpell(this, …)`): a triggered [`execute_cast`] marked
/// [`mark_next_cast_at_unit`]. Answers whether the cast went off.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1453-1513)
pub(crate) fn cast_triggered_at_unit(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    target: ObjectGuid,
) -> bool {
    mark_next_cast_at_unit(world);
    execute_cast_reporting(world, caster, spell_id, target, 0, None, None, true)
}

/// `caster->CastSpell(nullptr, spell, TRIGGERED_OLD_TRIGGERED)`: a triggered [`execute_cast`] at
/// the caster marked [`mark_next_cast_untargeted`]. Answers whether the cast went off.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1453-1513)
pub(crate) fn cast_triggered_untargeted(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
) -> bool {
    mark_next_cast_untargeted(world);
    execute_cast_reporting(world, caster, spell_id, caster, 0, None, None, true)
}

/// [`execute_cast`], answering whether the cast went off — `false` for a cast refused before it
/// landed (an unknown spell, the chain fuse, a target list that came out empty), upstream's
/// `SpellStart` answering anything but `SPELL_CAST_OK`. A trap that fails its cast neither starts
/// its cooldown nor spends a charge.
///
/// A cast cast from a game object ([`CastState::casting_object`]) sees that object only while it is
/// the cast now running: any other cast made inside it — a proc, a triggered spell — is a `Spell`
/// of its own with a unit caster, and the object is hidden from it until it returns.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (the `SpellCastResult` it
/// answers), as read by classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`TRAP`,
/// :1590-1592)
#[expect(clippy::too_many_arguments)]
pub(crate) fn execute_cast_reporting(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    target: ObjectGuid,
    cost: u32,
    item: Option<ItemCast>,
    item_target: Option<ObjectGuid>,
    triggered: bool,
) -> bool {
    let hidden = match world.sim.cast.casting_object {
        Some(scope) if scope.caster == caster && scope.spell == spell_id => None,
        _ => world.sim.cast.casting_object.take(),
    };
    let succeeded = execute_cast_fused(
        world,
        caster,
        spell_id,
        target,
        cost,
        item,
        item_target,
        triggered,
    );
    if hidden.is_some() {
        world.sim.cast.casting_object = hidden;
    }
    succeeded
}

/// Holds a triggered cast the summon arm has no verdict for yet (see
/// [`MapState::hold_cast_for_summon_verdict`]). It re-runs exactly as it was cast: the same target,
/// cast item and item target, its casting object, original caster, trigger parent and triggering
/// aura, its
/// `TRIGGERED_DO_NOT_PROC` and its source and destination — nothing it would pay or start has
/// happened yet, since the check runs before any of it.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:3011-3016) →
/// `Spell::CheckCast` (:5698-5736)
fn hold_triggered_cast_for_summon_verdict(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    target: ObjectGuid,
    item: Option<ItemCast>,
    item_target: Option<ObjectGuid>,
    summonee: ObjectGuid,
) {
    let key = (caster, spell_id);
    let casting_object = world
        .sim
        .cast
        .casting_object
        .filter(|scope| scope.caster == caster && scope.spell == spell_id);
    let original_caster = world.sim.cast.original_caster.get(&key).copied();
    let by_aura = world.sim.cast.triggered_by_aura.get(&key).copied();
    let parent = world.sim.cast.triggered_by;
    let do_not_proc = world.sim.cast.do_not_proc;
    let points = super::cast_source::CastPoints {
        dest: world.sim.cast.dests.get(&caster).copied(),
        source: world.sim.cast.sources.get(&caster).copied(),
    };
    world.hold_cast_for_summon_verdict(
        caster,
        spell_id,
        summonee,
        Box::new(move |world: &mut MapState| {
            let outer_object =
                std::mem::replace(&mut world.sim.cast.casting_object, casting_object);
            let outer_original = match original_caster {
                Some(unit) => world.sim.cast.original_caster.insert(key, unit),
                None => world.sim.cast.original_caster.remove(&key),
            };
            let outer_by_aura = match by_aura {
                Some(aura) => world.sim.cast.triggered_by_aura.insert(key, aura),
                None => world.sim.cast.triggered_by_aura.remove(&key),
            };
            world.sim.cast.next_do_not_proc = do_not_proc;
            world.sim.cast.next_triggered_by = parent;
            world.with_cast_points(caster, points, |world| {
                execute_cast(world, caster, spell_id, target, 0, item, item_target, true);
            });
            world.sim.cast.next_do_not_proc = false;
            world.sim.cast.next_triggered_by = None;
            match outer_by_aura {
                Some(aura) => world.sim.cast.triggered_by_aura.insert(key, aura),
                None => world.sim.cast.triggered_by_aura.remove(&key),
            };
            match outer_original {
                Some(unit) => world.sim.cast.original_caster.insert(key, unit),
                None => world.sim.cast.original_caster.remove(&key),
            };
            world.sim.cast.casting_object = outer_object;
        }),
    );
}

/// [`execute_cast`]'s chain fuse and spellmod bracket around [`execute_cast_inner`].
#[expect(clippy::too_many_arguments)]
fn execute_cast_fused(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    target: ObjectGuid,
    cost: u32,
    item: Option<ItemCast>,
    item_target: Option<ObjectGuid>,
    triggered: bool,
) -> bool {
    // `TRIGGERED_HIDE_CAST_IN_COMBAT_LOG` belongs to this cast alone, refused or not. upstream:
    // `Spell::m_hideInCombatLog` (Spell.cpp:471)
    let hide = std::mem::take(&mut world.sim.cast.next_hide_in_combat_log);
    // So does `TRIGGERED_DO_NOT_PROC`. upstream: `Spell::m_doNotProc` (Spell.cpp:463)
    let do_not_proc = std::mem::take(&mut world.sim.cast.next_do_not_proc);
    // So does the mask its `SpellCastTargets` was started with.
    let target_mask = world.sim.cast.next_target_mask.take();
    // So does the trigger parent its caller passed (`triggeredBy`, `nullptr` unless passed).
    let parent = world.sim.cast.next_triggered_by.take();
    let max_casts = world.sim.config.server.max_spell_casts_in_chain;
    if max_casts != 0 && world.sim.cast.cast_depth >= max_casts {
        // upstream logs "Spell %u too deep in cast chain for cast. Cast not allowed for prevent
        // overflow stack crash." and answers the client `SPELL_FAILED_ERROR`.
        tracing::warn!(
            spell_id,
            ?caster,
            ?target,
            depth = world.sim.cast.cast_depth,
            max_casts,
            "spell too deep in cast chain — cast refused to prevent a stack overflow"
        );
        if world.sim.spell_store.get(spell_id).is_some() {
            // `SPELL_FAILED_ERROR` (0x1c).
            send_cast_failure(
                world,
                caster,
                spell_id,
                crate::spells::CastFailure::ERROR,
                0,
            );
        }
        return false;
    }
    // `Spell::cast`'s own spellmod bracket. It opens BEFORE the cast runs and closes after, and the
    // outcome decides the fate of every charged spellmod this cast (and anything it triggers, which
    // shares the ledger) has spent: taken on success, handed straight back otherwise. A timed cast
    // resumes the ledger `Spell::Prepare` parked for it, so a charge recorded when the bar started
    // is cashed in here — or reset by the cancel path if the bar never finished.
    // The bracket is the caster's SPELLMOD OWNER's — a pet's or totem's cast books its master's
    // charges — and that owner is resolved up front: the cast may unsummon its own caster (a
    // voidwalker's Sacrifice), and the close must still find the scope it opened.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3163) + `SpellModRAII` (:8092)
    let mod_owner = world.spell_mod_owner(caster);
    world.open_spell_mod_scope_for(caster, spell_id);
    world.sim.cast.cast_depth += 1;
    let outer_hide = std::mem::replace(&mut world.sim.cast.hide_in_combat_log, hide);
    let outer_do_not_proc = std::mem::replace(&mut world.sim.cast.do_not_proc, do_not_proc);
    let outer_mask = std::mem::replace(&mut world.sim.cast.target_mask, target_mask);
    // The cast's trigger parent is its own: the one its caller passed, or none — never the parent
    // of a cast it was started inside (a proc or a script's cast within a trigger-spell child). A
    // cast an aura triggers — a periodic trigger, a proc, an aura script's — records that aura's
    // spell instead, whatever parent its caller passed: `Unit::CastSpell` overwrites `triggeredBy`
    // with `triggeredByAura->GetSpellProto()`, and `Aura::CastTriggeredSpell` builds its `Spell`
    // with `GetSpellProto()`. upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell`
    // (:1484-1492), classic/src/game/Spells/SpellAuras.cpp `Aura::CastTriggeredSpell` (:863)
    let own_parent = world
        .sim
        .cast
        .triggered_by_aura
        .get(&(caster, spell_id))
        .copied()
        .or(parent);
    let outer_parent = std::mem::replace(&mut world.sim.cast.triggered_by, own_parent);
    let succeeded = execute_cast_inner(
        world,
        caster,
        spell_id,
        target,
        cost,
        item,
        item_target,
        triggered,
    );
    world.sim.cast.triggered_by = outer_parent;
    world.sim.cast.target_mask = outer_mask;
    world.sim.cast.hide_in_combat_log = outer_hide;
    world.sim.cast.do_not_proc = outer_do_not_proc;
    world.sim.cast.cast_depth -= 1;
    // A triggered cast parked to wait out its cast time closes the way `Spell::Prepare`'s bracket
    // does (`onlySave`): the cast-time charges it recorded stay booked for its landing to cash in
    // (`Spell::cast`) or its cancel to hand back (`Spell::cancel`).
    let parked = std::mem::take(&mut world.sim.cast.parked_for_landing);
    if let Some(mod_owner) = mod_owner {
        world.close_spell_mod_scope(
            mod_owner,
            if parked {
                super::cast_state::SpellModOutcome::OnlySave
            } else if succeeded {
                super::cast_state::SpellModOutcome::Success
            } else {
                super::cast_state::SpellModOutcome::Cancelled
            },
        );
    }
    succeeded
}

// One landing sequence in the reference's order (damage, heal, energize, auras, world
// effects); the length is the effect surface, not nesting. The argument list mirrors the
// reference's `Spell` cast inputs (caster, spell, target, cost, cast item, item target, the
// triggered flag).
#[expect(clippy::too_many_lines, clippy::too_many_arguments)]
fn execute_cast_inner(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    target: ObjectGuid,
    cost: u32,
    item: Option<ItemCast>,
    item_target: Option<ObjectGuid>,
    triggered: bool,
) -> bool {
    // `TRIGGERED_IGNORE_HIT_CALCULATION` belongs to this cast alone: taken here, before anything
    // this cast triggers can run.
    let ignore_hit = std::mem::take(&mut world.sim.cast.ignore_hit_calculation);
    // So does `TRIGGERED_DO_NOT_RESET_LEASH`. upstream: `Spell::m_resetLeash` (Spell.cpp:472)
    let no_leash_reset = std::mem::take(&mut world.sim.cast.next_no_leash_reset);
    // So does `TRIGGERED_FORCE_COSTS`. upstream: `Spell::m_ignoreCosts` (Spell.cpp:467)
    let force_costs = std::mem::take(&mut world.sim.cast.next_force_costs);
    // So does `TRIGGERED_CHANNEL_ONLY`. upstream: `Spell::m_channelOnly` (Spell.cpp:473)
    let channel_only = std::mem::take(&mut world.sim.cast.next_channel_only);
    // So does `TRIGGERED_PET_CAST`. upstream: `Spell::m_petCast` (Spell.cpp:474)
    let pet_cast = std::mem::take(&mut world.sim.cast.next_pet_cast);
    // So does `TRIGGERED_INSTANT_CAST`. upstream: `Spell::m_ignoreCastTime` (Spell.cpp:460)
    let instant_cast = std::mem::take(&mut world.sim.cast.next_instant_cast);
    // So does the landing of a delayed triggered cast, whose check is the non-strict one.
    let landing = std::mem::take(&mut world.sim.cast.next_cast_landing);
    // So does `TRIGGERED_IGNORE_COSTS`: an untriggered cast carrying it asks for no reagent and
    // takes no power. upstream: `Spell::m_ignoreCosts` (Spell.cpp:467) →
    // `Spell::IgnoreItemRequirements` (:6406), `Spell::CheckCast` (:5151)
    let ignore_costs = std::mem::take(&mut world.sim.cast.next_ignore_costs);
    let ignore_item_requirements = ignore_costs
        || ignores_item_requirements(world, caster, triggered, force_costs, item_target);
    // A triggered cast and an item cast are never priced: `CheckCast` runs `CheckPower` (which is
    // what sets `m_powerCost`, initialised to 0) only for a cast that is neither triggered nor
    // cost-exempt — `TRIGGERED_FORCE_COSTS` does not change that — and `CheckPower` and
    // `CalculatePowerCost` answer 0 for a cast item. Whatever a caller priced, such a cast takes
    // no power and refunds none.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::Spell` (:448), `Spell::CheckCast`
    // (:5151-5153), `Spell::CheckPower` (:6373-6379), `Spell::CalculatePowerCost` (:6311-6315)
    let cost = if triggered || ignore_costs || item.is_some() {
        0
    } else {
        cost
    };
    // Clone the template so effect handling can mutate map/aura state freely.
    let Some(spell) = world.sim.spell_store.get(spell_id).cloned() else {
        return false;
    };
    let spell = &spell;
    // A triggered cast never passes `begin_cast`'s gates, but upstream's `Spell::SpellStart` still
    // runs `PreCastCheck` → `CheckCast(true)` for it: the arms no triggered flag skips (the target
    // block, the effect modes, the location rows, the focus, the script) refuse it before anything
    // lands, answered as `SendCastResult` answers — silent for a cast an aura triggered. A delayed
    // triggered cast's landing runs them again as `Spell::cast`'s `CheckCast(false)`: not strict.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:3011-3016), `Spell::cast`
    // (:3197-3206)
    // The check may re-aim a player's untargeted cast at his selection (`setUnitTarget`).
    let mut target = target;
    if triggered {
        let by_aura = world
            .sim
            .cast
            .triggered_by_aura
            .contains_key(&(caster, spell_id));
        if let Some(reason) = world.triggered_check_cast_refusal(
            caster,
            spell,
            &mut target,
            by_aura,
            item_target,
            item.as_ref().map(|cast| cast.item),
            channel_only,
            !landing,
        ) {
            if let Some(summonee) = world.sim.cast.awaiting_summon_verdict.take() {
                hold_triggered_cast_for_summon_verdict(
                    world,
                    caster,
                    spell_id,
                    target,
                    item,
                    item_target,
                    summonee,
                );
                return false;
            }
            if !by_aura {
                send_cast_failure(world, caster, spell_id, reason, 0);
            }
            return false;
        }
    }
    // A triggered cast never passes `begin_cast`'s gates, but upstream's `Spell::SpellStart` runs
    // `PreCastCheck` → `CheckCast(true)` for it too, and `CheckItems`' equipped-item arm has no
    // triggered exemption: it answers `SPELL_FAILED_DONT_REPORT` instead of the ordinary reason.
    // `SendCastResult` stays silent for a cast an aura triggered (`m_triggeredByAuraSpell`).
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckItems` (:6536-6542),
    // `Spell::SpellStart` (:3011-3016), `Spell::SendCastResult` (:3815)
    if triggered && equipped_item_refusal(world, caster, spell, item_target).is_some() {
        if !world
            .sim
            .cast
            .triggered_by_aura
            .contains_key(&(caster, spell_id))
        {
            send_cast_failure(
                world,
                caster,
                spell_id,
                crate::spells::CastFailure::DONT_REPORT,
                0,
            );
        }
        return false;
    }
    // A triggered cast keeps its spell's cast time unless it is `TRIGGERED_INSTANT_CAST` or its
    // cast time is only the client's copy of its parent's: it then lands that much later, with no
    // cast bar and no cast slot, and `SpellStart` has answered `SPELL_CAST_OK`.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3030-3035, :3088-3097)
    if triggered && !instant_cast {
        let cast_ms = triggered_cast_ms(world, caster, spell);
        // `Spell::update` casts nothing auto-repeat when its timer runs out, so such a spell with
        // a cast time has started and will never go off.
        // upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (:3568)
        if cast_ms > 0 && spells::is_auto_repeat(spell) {
            return true;
        }
        if cast_ms > 0 {
            delay_triggered_cast(
                world,
                DelayedTriggeredCast {
                    caster,
                    spell: spell_id,
                    target,
                    lands_at: Instant::now() + Duration::from_millis(u64::from(cast_ms)),
                    item,
                    item_target,
                    target_mask: world.sim.cast.target_mask,
                    points: super::cast_source::CastPoints {
                        dest: world.sim.cast.dests.get(&caster).copied(),
                        source: world.sim.cast.sources.get(&caster).copied(),
                    },
                    triggered_by: world.sim.cast.triggered_by,
                    triggered_by_aura: None,
                    original_caster: None,
                    casting_object: None,
                    base_points: None,
                    do_not_proc: world.sim.cast.do_not_proc,
                    hide_in_combat_log: world.sim.cast.hide_in_combat_log,
                    ignore_hit,
                    ignore_costs,
                    force_costs,
                    no_leash_reset,
                },
            );
            world.sim.cast.parked_for_landing = true;
            return true;
        }
    }
    // The reference re-runs `CheckCast(false)` here for a non-triggered cast, and that pass prices
    // the spell with `finalUse = true` — which is where a charged SPELLMOD_COST (Clearcasting,
    // Inner Focus, Elemental Mastery, the Swiftshifting line) is actually spent. A TRIGGERED cast
    // reaches `cast(true)` and skips the whole re-check, so a proc never eats a free-cast buff.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3197-3206) → `Spell::CheckPower`
    // (:6379) → `Spell::CalculatePowerCost` (:6361). An item cast never prices the spell at all
    // (`if (castItem) return 0;` precedes the spellmod), so it spends no free-cast charge either.
    if !triggered && item.is_none() {
        let base_cost = match world.sim.map.get(caster) {
            Some(Entity::Player(player)) => {
                i64::from(spells::power_cost(player, spell, &world.sim.aura.book))
            }
            _ => 0,
        };
        world.consume_spell_mods(caster, spell, spells::SPELLMOD_COST, base_cost);
    }
    // A hunter pet pays focus for a focus ability (Bite/Claw/Growl); a cast it cannot afford is
    // refused here, but the focus itself is taken only once the target map is built — beside the
    // caster's other power (`spend_pet_focus`), so a cast that fails its targets pays nothing.
    // upstream: `Spell::CheckPower` (:6373) here; `Spell::TakePower` (:4379) after `FillTargetMap`
    // in `Spell::cast` (:3260-3276).
    let focus_cost = pet_focus_cost(spell, triggered, item.as_ref());
    if focus_cost != 0 && !world.pet_focus_affordable(caster, focus_cost) {
        // `Spell::cast`'s `CheckCast(false)` over `CheckPower`: SPELL_FAILED_NO_POWER, told to the
        // owner for a commanded cast. upstream: `Spell::cast` (:3197-3206)
        if pet_cast {
            super::pet_ops::send_pet_cast_failed(
                world,
                caster,
                spell_id,
                crate::spells::CastFailure::NO_POWER,
            );
        }
        return false;
    }
    // TARGET_UNIT_SCRIPT_NEAR_CASTER (38): the slot's unit is the `spell_script_target` creature
    // near the caster — Gothik's relay hopping a slain add to its anchor spawns, a quest item
    // finding the living mob it is used on. With none in reach the cast fails before anything is
    // paid, and a player hears why. upstream: `Spell::SetTargetMap`'s SCRIPT_NEAR_CASTER arm
    // (:2675-2686) — `SendCastResult(result); finish(false); return;` — over
    // `Spell::CheckScriptTargeting`.
    let script_unit = match world.resolve_script_near_caster(caster, spell, target) {
        Ok(unit) => unit,
        Err(reason) => {
            if caster.is_player() {
                send_cast_failure(world, caster, spell_id, reason, 0);
            }
            return false;
        }
    };
    // The creature fills only the mode-38 slot's list; a slot resolved from the cast's own unit
    // target keeps that target as the cast's. upstream: `Spell::CheckScriptTargeting` (:2889-2894)
    let target =
        super::unit_target_lists::cast_unit_target(world, caster, spell, target, script_unit);
    // `TARGET_LOCATION_DATABASE` (17): the cast's destination is the spell's
    // `spell_target_position` row — the point a DB-located wild summon lands on. Unguarded by
    // `TARGET_FLAG_DEST_LOCATION` upstream, so it overrides a supplied point. Only a same-map row is
    // a local destination: a cross-map one belongs to the teleport effect, which reads the row
    // itself (upstream logs anything else as "wrong map").
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap`
    // (`case TARGET_LOCATION_DATABASE`, :1824-1838)
    if let Some(point) = database_destination(world, spell) {
        world.sim.cast.dests.insert(caster, point);
    }
    // The caster-relative destination modes (`TARGET_LOCATION_CASTER_FRONT` and its eight
    // siblings, plus `TARGET_LOCATION_UNIT_MINION_POSITION`): the ground point comes off the
    // caster's own facing rather than from anything the client clicked, so it is resolved here —
    // before any effect runs — and written over whatever dest the cast arrived with. Upstream's
    // arm is unguarded by `TARGET_FLAG_DEST_LOCATION`, so it always wins over a supplied point;
    // a spell naming none of the nine resolves `None` and leaves the existing dest alone.
    // The callers of `execute_cast` clear `sim.cast.dests` for this caster afterwards (the
    // trigger path save/restores it), so nothing written here outlives the cast.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:1787-1816)
    if let Some(point) = world.caster_relative_destination(caster, spell) {
        world.sim.cast.dests.insert(caster, point);
    }
    // `TARGET_LOCATION_UNIT_POSITION` (63): the destination is the cast's unit target's own
    // position (Blink 28401 puts its caster where its target stands).
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2006-2011)
    if let Some(point) = unit_position_destination(world, spell, target) {
        world.sim.cast.dests.insert(caster, point);
    }
    // Grounding Totem: a hostile single-target magic spell aimed at a unit carrying a
    // `SPELL_AURA_SPELL_MAGNET` aura lands on the aura's caster instead. Upstream places this
    // inside `SetTargetMap`'s `TARGET_UNIT_ENEMY` / `TARGET_UNIT` cases and `break`s the moment a
    // magnet is found, so the cast's unit target IS the magnet and the chain fill never runs — a
    // grounded Chain Lightning hits the totem and nothing else.
    // upstream: `Spell::CheckAndAddMagnetTarget` → `Unit::SelectMagnetTarget`
    let magnet = magnet_admits_target_mode(world, caster, spell, target)
        .then(|| world.select_magnet_target(caster, target, spell))
        .flatten();
    // The aura that pulled the spell is marked used (`magnetAura->UseMagnet()`), and the magnet's
    // target info carries the flag that puts `PROC_EX_MAGNET` on its procs — scoped to this cast's
    // hit handling, restored below. upstream: `Unit::SelectMagnetTarget` +
    // `Spell::CheckAndAddMagnetTarget` (`AddUnitTarget(magnet, …, true)`)
    if let Some(magnet) = magnet {
        world.sim.aura.book.use_magnet(target, magnet);
    }
    let previous_magnet = std::mem::replace(&mut world.sim.cast.magnet_struck, magnet);
    let target = magnet.unwrap_or(target);
    // A `TARGET_TYPE_SPECIAL_DEST` effect (the persistent area aura) runs once, at the cast's
    // destination; the units its target modes sweep up join the target list `executionless`, with
    // its bit cleared. When no other effect of the spell consumes units, every unit the cast lists
    // is such a one — and a spell whose dest modes sweep nothing (Consecration's
    // `TARGET_LOCATION_CASTER_DEST` alone) lists no unit at all, rather than falling back on the
    // packet's unit as a single-target spell would.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:606-610) →
    // `Spell::FillUnitTargets` → `Spell::AddUnitTarget` (:902-957)
    let units_executionless =
        spells::executionless_effect_mask(spell) != 0 && world.split_landing_effects(spell).1 == 0;
    // Every effect slot fills its own unit list — an area slot its sweep, a chain spell (Chain
    // Lightning, Cleave, Multi-Shot) its jumps from the primary, a script slot its creature, every
    // other unit slot the one resolved target — and each list runs through `Spell::CheckTarget`'s
    // filters. The lists merge into the cast's unique targets, each carrying the effects whose
    // lists held it. upstream: `Spell::FillTargetMap` → `Spell::SetTargetMap` per effect →
    // `Spell::FillUnitTargets` → `Spell::AddUnitTarget`; see `unit_target_lists`.
    let lists = super::unit_target_lists::fill_unit_target_lists(
        world,
        caster,
        spell,
        &super::unit_target_lists::ListInputs {
            target,
            script_unit,
            magnet,
            triggered,
        },
    );
    let targets = lists.units.clone();
    // An all-or-nothing spell one of whose unit-targeted effect slots gathered nobody (its explicit
    // target struck off by the filters, an area sweep that found no one) fails the cast with
    // `SPELL_FAILED_BAD_TARGETS` before anything is paid or sent — whatever the other slots found:
    // `FillTargetMap` marks the spell finished and `Spell::cast` returns before the cooldown, the
    // power, the reagents and the GO. `SendCastResult` stays silent for a cast an aura triggered.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:767-776),
    // `Spell::cast` (:3260-3266), `Spell::SendCastResult` (:3815)
    if lists.required_slot_empty {
        world.sim.cast.magnet_struck = previous_magnet;
        report_target_map_failure(
            world,
            caster,
            spell_id,
            pet_cast,
            crate::spells::CastFailure::BAD_TARGETS,
        );
        return false;
    }
    // `FillTargetMap` runs for a channel-only cast like any other, so everything above holds it
    // too. Its `AddUnitTarget`s strip every effect (`m_partialApplicationMask`), and from here on
    // the cast takes its own, effectless road.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3258-3266),
    // `Spell::AddUnitTarget` (:900)
    if channel_only {
        let went_off = finish_channel_only_cast(
            world,
            caster,
            spell,
            ChannelOnlyCast {
                target,
                cost,
                item_target,
                ignore_hit,
            },
            &lists,
        );
        world.sim.cast.magnet_struck = previous_magnet;
        if !went_off {
            report_target_map_failure(
                world,
                caster,
                spell_id,
                pet_cast,
                crate::spells::CastFailure::IMMUNE,
            );
        }
        return went_off;
    }
    // Per-target hit rolls: avoided targets still see the cast (miss list + miss log),
    // but no effect lands on them. upstream: Spell::DoAllEffectOnTarget's missCondition.
    // Each survivor keeps the position it held in the ORIGINAL list, so a jump that misses still
    // consumes its link — upstream fixes each target's `effectHitMask` when the list is built,
    // before any hit roll, so a miss cannot promote the next unit into the primary's effects.
    // Each struck unit as `(unit, chain_index, slot_mask)`: its link in a chain and the effects
    // whose own lists held it.
    let mut hit: Vec<(ObjectGuid, u8, u8)> = Vec::new();
    let mut missed = Vec::new();
    // Targets that turned the spell back AND whose reflection connected with the caster, by
    // `(reflector, chain_index)`: the spell's target effects land on the CASTER, inside this same
    // cast and with the caster's own stats — never as a fresh cast by the reflector.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:984-1015,
    // `reflectResult`) + `Spell::DoAllEffectOnTarget` (:1210-1218, `DoSpellHitOnUnit(m_caster, …)`)
    let mut reflected: Vec<(ObjectGuid, u8, u8)> = Vec::new();
    // Every reflector's `reflectResult` — what the reflected spell did to the caster — which the
    // `SMSG_SPELL_GO` miss entry carries after its REFLECT condition.
    let mut reflect_results: Vec<(ObjectGuid, SpellMiss)> = Vec::new();
    // Every entry that rolled a reflect (`TargetInfo::procReflect`), the executionless ones
    // included, and whatever the GO's rewrites make of its condition.
    let mut reflectors: Vec<ObjectGuid> = Vec::new();
    // Each struck unit's memorised heartbeat-resist chance (a reflected spell's lands on the
    // caster). upstream: `TargetInfo::heartbeatResistChance`, filled by `SpellHitResult`.
    let mut heartbeat_chances: HashMap<ObjectGuid, u32> = HashMap::new();
    // The effects each gathered unit carries (`targetInfo.effectMask`): the target-side effects
    // whose own lists held it and whose chain count reaches its link, less the partially failed
    // ones. An executionless unit carries none, and a magnet's `effectHitMask` is its whole
    // `effectMask` (no immunity check).
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:900, :909-915, :936)
    let carried_partial =
        partial_application_mask(world, caster, spell, target).unwrap_or(spells::ALL_EFFECTS);
    // The caster entry's effects are its own sides' — a slot naming the caster in A and a unit in
    // B carries its effect to both — not the per-slot caster/target split.
    let (carried_caster_mask, carried_target_mask) = (
        lists.caster_mask & !carried_partial,
        lists.target_mask & !carried_partial,
    );
    let carried_chain = world.modded_chain_targets(caster, spell, true);
    // Whether `SpellHitResult` answered anything but `SPELL_MISS_NONE` for the explicit unit
    // target, the trigger of `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS` below.
    let mut primary_avoided = false;
    // Whether every entry's `missCondition`, as `AddUnitTarget` rolled it, is an immunity: the
    // `SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE` test below. The IMMUNE2 rewrites of the GO do not
    // count, they come later. With no entry at all it holds, as upstream's loop leaves it.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:685-695)
    let mut all_immune = true;
    for &candidate in &targets {
        let chain_index = lists.chain_index(candidate);
        let slot_mask = lists.slot_mask(candidate);
        // A unit only a persistent-area slot gathered rides the GO and takes nothing.
        let executionless = units_executionless || lists.executionless_only(candidate);
        // A unit whose per-effect immunities leave none of the effects it carries
        // (`effectHitMask == 0 && effectMask != 0`) is listed as `SPELL_MISS_IMMUNE2` whatever its
        // hit roll said, and takes nothing.
        // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (`notImmunedMask`,
        // :909-915) + `Spell::WriteSpellGoTargets` (:4070-4079)
        // The caster gathered as a unit is one `TargetInfo` with its caster-targeted effects:
        // `AddUnitTarget` merges both masks under the one guid.
        let carried = if executionless {
            0
        } else {
            carried_target_mask
                & slot_mask
                & spells::effects_reaching_chain_index_with(spell, carried_chain, chain_index)
        } | if candidate == caster {
            carried_caster_mask
        } else {
            0
        };
        // The effects left after the per-effect immunities (`effectHitMask`); a magnet's is its
        // whole `effectMask`.
        let not_immune = if magnet.is_some() {
            carried
        } else {
            carried & world.spell_effect_immunity_mask(caster, candidate, spell)
        };
        let immune2 = carried != 0 && not_immune == 0;
        // A struck (or reflected-and-struck) unit the spell has already diminished to immunity
        // loses every aura effect from its `effectHitMask`; with nothing else left, that too is
        // the IMMUNE2 rewrite.
        // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1022-1038) +
        // `Spell::WriteSpellGoTargets` (:4070-4079)
        let diminished_away =
            |world: &mut MapState, diminish_target: ObjectGuid, reflected: bool| {
                not_immune != 0
                    && not_immune & !spells::aura_effect_mask(spell) == 0
                    && aura_state::diminished_to_immunity(
                        world,
                        caster,
                        diminish_target,
                        spell,
                        reflected,
                    )
            };
        // A cast with `TRIGGERED_IGNORE_HIT_CALCULATION` lands on every target: upstream's
        // `missCondition = m_ignoreHitResult ? SPELL_MISS_NONE : SpellHitResult(…)` skips the
        // reflect, the miss and the resist alike.
        if ignore_hit {
            all_immune = false;
            if immune2 || diminished_away(world, candidate, false) {
                missed.push((candidate, SpellMiss::IMMUNE2));
            } else {
                hit.push((candidate, chain_index, slot_mask));
            }
            continue;
        }
        // A target holding a reflect aura bounces the spell back at the caster; it lands in the
        // miss list as REFLECT, and the caster then rolls the reflected spell against itself.
        // upstream: the reflect arm of `Unit::SpellHitResult` + `Spell::AddUnitTarget`.
        if world.try_reflect(caster, candidate, spell, carried) {
            all_immune = false;
            primary_avoided |= candidate == target;
            // A spell cast from a game object is negated instead: it stays with its reflector.
            if let Some(object) = reflect_negating_object(world, caster, spell_id, candidate) {
                world.proc_negated_reflect(object, candidate, spell_id, Instant::now());
                if immune2 {
                    missed.push((candidate, SpellMiss::IMMUNE2));
                } else {
                    missed.push((candidate, SpellMiss::REFLECT));
                    reflect_results.push((candidate, SpellMiss::REFLECT));
                }
                continue;
            }
            reflectors.push(candidate);
            let (reflect_result, chance) = world.reflected_hit_result(caster, spell);
            // "Full circle: it's impossible to reflect further, "Immune" shows up".
            let full_circle = reflect_result == SpellMiss::REFLECT;
            let reflect_result = if full_circle {
                SpellMiss::IMMUNE
            } else {
                reflect_result
            };
            // The reflector's reflect procs: at once for an instant spell, on impact for a
            // projectile. upstream: `Spell::AddUnitTarget` (:1010-1014) → `ProcReflectProcs`
            world.proc_reflect_procs_on_reach(
                caster,
                candidate,
                spell,
                full_circle,
                Instant::now(),
            );
            // The IMMUNE2 rewrite replaces the REFLECT condition too (the reflect arm recomputes
            // `effectHitMask` against the same target), so nothing bounces back.
            if immune2
                || (reflect_result == SpellMiss::NONE && diminished_away(world, caster, true))
            {
                missed.push((candidate, SpellMiss::IMMUNE2));
                continue;
            }
            missed.push((candidate, SpellMiss::REFLECT));
            reflect_results.push((candidate, reflect_result));
            if reflect_result == SpellMiss::NONE && !executionless {
                reflected.push((candidate, chain_index, slot_mask));
                if chance > 0 {
                    heartbeat_chances.insert(caster, chance);
                }
            }
            continue;
        }
        let rolled = world.spell_hit_roll(caster, candidate, spell, false);
        all_immune &= miss_is_immunity(rolled.0);
        match rolled {
            (SpellMiss::NONE, _) if immune2 || diminished_away(world, candidate, false) => {
                missed.push((candidate, SpellMiss::IMMUNE2));
            }
            (SpellMiss::NONE, chance) => {
                hit.push((candidate, chain_index, slot_mask));
                if chance > 0 && !executionless {
                    heartbeat_chances.insert(candidate, chance);
                }
            }
            (miss, _) => {
                primary_avoided |= candidate == target;
                missed.push((candidate, if immune2 { SpellMiss::IMMUNE2 } else { miss }));
            }
        }
    }
    // An all-or-nothing spell whose explicit unit target avoided it lands on nobody: every unit
    // it gathered is rewritten to `SPELL_MISS_IMMUNE2` with no effect left to take.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:705-718)
    if spell.attributes_ex & spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS != 0 && primary_avoided {
        let listed: Vec<ObjectGuid> = targets
            .iter()
            .copied()
            .filter(|unit| {
                hit.iter().any(|&(guid, ..)| guid == *unit)
                    || missed.iter().any(|&(guid, _)| guid == *unit)
            })
            .collect();
        hit.clear();
        reflected.clear();
        reflect_results.clear();
        heartbeat_chances.clear();
        missed = listed
            .into_iter()
            .map(|unit| (unit, SpellMiss::IMMUNE2))
            .collect();
    }
    // The caster's own `TargetInfo` for its caster-targeted effects, when the cast did not gather
    // it as a unit. Immune to every one of them (`castOnSelf` immunities) — or wiped by an
    // all-or-nothing spell whose explicit target avoided it — it is listed `SPELL_MISS_IMMUNE2`
    // and takes nothing: the miss-arm procs and the AI's `SpellHit` still run for it, but no
    // engagement (`affectiveCaster != unit`). Otherwise it keeps its own hit result: struck, its
    // effects land in the caster-side landing; avoided, it is listed under its miss like any
    // avoider.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:909-915, castOnSelf),
    // `Spell::FillTargetMap` (:705-718), `Spell::WriteSpellGoTargets` (:4070-4079),
    // `Spell::DoAllEffectOnTarget` (:1227-1229, :1327-1345)
    // Its place in the GO is its place in `m_UniqueTargetInfo`, which `FillTargetMap` fills in
    // effect order: a caster-side effect in an earlier slot than every target-side one puts the
    // caster's entry ahead of the units the target side gathered (and ahead of them in the
    // per-target walk the avoiders get, too).
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (the per-effect walk) →
    // `Spell::AddUnitTarget` (:959, `m_UniqueTargetInfo.push_back`)
    // The entry is rolled like any other new `TargetInfo`: `SpellHitResult(caster, caster,
    // effectMask)` over its caster-targeted effects, so a positive one answers only its
    // immunities, while a hostile one (a self-inflicted burn) can be evaded or resisted. The
    // rolled miss stands unless the IMMUNE2 rewrite replaces it.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:946)
    // Its reflect is part of that roll: a caster holding a reflect aura can turn its own hostile,
    // reflectable self-targeted effect back, and the bounced spell then resolves on the caster
    // again — with the caster's own reflect rolled once more ("full circle": Immune).
    // upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHitResult` (:2942-2948) →
    // classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:984-1015)
    let mut caster_entry_struck = false;
    // The caster's entry reflected its own spell and the reflected spell struck it: its effects
    // land on the caster as a reflected hit. upstream: `Spell::DoAllEffectOnTarget` (:1210-1218)
    let mut caster_reflected_back = false;
    // An entry the partial-application mask left no effect is one all the same: it is rolled and
    // listed by the roll, and it has nothing to take, which `DoAllEffectOnTarget` returns on.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:900, :946),
    // `Spell::DoAllEffectOnTarget` (:1167)
    let caster_entry_stripped =
        lists.caster_mask != 0 && carried_caster_mask == 0 && !targets.contains(&caster);
    if lists.caster_mask != 0 && !targets.contains(&caster) {
        let self_reflect =
            !ignore_hit && world.try_reflect(caster, caster, spell, carried_caster_mask);
        let (rolled, chance) = if ignore_hit {
            (SpellMiss::NONE, 0)
        } else if self_reflect {
            (SpellMiss::REFLECT, 0)
        } else {
            world.spell_hit_roll_masked(caster, caster, spell, carried_caster_mask, false)
        };
        all_immune &= miss_is_immunity(rolled);
        let immune2 = !caster_entry_stripped
            && (carried_caster_mask & world.spell_effect_immunity_mask(caster, caster, spell) == 0
                || (spell.attributes_ex & spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS != 0
                    && primary_avoided));
        if let Some(object) =
            reflect_negating_object(world, caster, spell_id, caster).filter(|_| self_reflect)
        {
            world.proc_negated_reflect(object, caster, spell_id, Instant::now());
            if immune2 {
                missed.push((caster, SpellMiss::IMMUNE2));
            } else {
                missed.push((caster, SpellMiss::REFLECT));
                reflect_results.push((caster, SpellMiss::REFLECT));
            }
        } else if rolled == SpellMiss::REFLECT {
            let (reflect_result, chance) = world.reflected_hit_result(caster, spell);
            let full_circle = reflect_result == SpellMiss::REFLECT;
            let reflect_result = if full_circle {
                SpellMiss::IMMUNE
            } else {
                reflect_result
            };
            // The reflect procs fire as the entry is added, before the GO's IMMUNE2 rewrite.
            // upstream: `Spell::AddUnitTarget` (:1010-1014) → `ProcReflectProcs`
            world.proc_reflect_procs_on_reach(caster, caster, spell, full_circle, Instant::now());
            if immune2 {
                missed.push((caster, SpellMiss::IMMUNE2));
            } else {
                missed.push((caster, SpellMiss::REFLECT));
                reflect_results.push((caster, reflect_result));
                if reflect_result == SpellMiss::NONE && !caster_entry_stripped {
                    caster_reflected_back = true;
                    if chance > 0 {
                        heartbeat_chances.insert(caster, chance);
                    }
                }
            }
        } else if immune2 {
            missed.push((caster, SpellMiss::IMMUNE2));
        } else if rolled == SpellMiss::NONE && caster_entry_stripped {
            hit.push((caster, 0, 0));
        } else if rolled == SpellMiss::NONE {
            caster_entry_struck = true;
            if chance > 0 {
                heartbeat_chances.insert(caster, chance);
            }
        } else {
            missed.push((caster, rolled));
        }
    }
    // A spell that fails when every target is immune to it fails here, as `FillTargetMap` ends:
    // whatever the reflect rolls above spent is gone, but nothing is paid or sent, and the cast
    // finishes unsuccessfully. upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap`
    // (:685-702), `Spell::cast` (:3260-3266)
    if all_immune && spell.attributes_ex2 & spells::SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE != 0 {
        world.sim.cast.magnet_struck = previous_magnet;
        report_target_map_failure(
            world,
            caster,
            spell_id,
            pet_cast,
            crate::spells::CastFailure::IMMUNE,
        );
        return false;
    }
    // A non-triggered spell that combat interrupts resets the caster's swing timers as it lands, so
    // a Slam or a creature's cast bar is not followed straight away by the swing that came due
    // during it. Only a cast whose target map stood gets there: `Spell::cast` returns before
    // `_handle_immediate_phase` for one `FillTargetMap` finished (the empty required slot and the
    // all-immune refusal above, the SCRIPT_NEAR_CASTER refusal), and nothing past this point
    // refuses the cast.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3260-3266),
    // `Spell::_handle_immediate_phase` (:3442-3453) over `Spell::IsMeleeAttackResetSpell`
    // (Spell.h:589)
    if !triggered {
        world.reset_attack_timers_for_spell(caster, spell);
    }
    missed.sort_by_key(|&(unit, _)| lists.position(unit));
    // The executionless units keep the hit result they rolled — it is what `SMSG_SPELL_GO` lists
    // them under — and nothing else: with no effect bit left, `DoAllEffectOnTarget` returns at
    // once, so they take no effect, no engagement, no procs and no reflected spell. A reflect still
    // raised its reflector's procs in the roll above, as `AddUnitTarget` raises them.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:953-957, :984-1015) +
    // `Spell::DoAllEffectOnTarget` (:1167, `target->effectMask == 0`)
    let is_executionless = |unit: ObjectGuid| {
        units_executionless
            || lists.executionless_only(unit)
            || (unit == caster && caster_entry_stripped)
    };
    let (executionless_hit, executionless_missed): (Vec<ObjectGuid>, Vec<(ObjectGuid, SpellMiss)>) = (
        hit.iter()
            .map(|&(guid, ..)| guid)
            .filter(|&guid| is_executionless(guid))
            .collect(),
        missed
            .iter()
            .copied()
            .filter(|&(guid, _)| is_executionless(guid))
            .collect(),
    );
    hit.retain(|&(guid, ..)| !is_executionless(guid));
    missed.retain(|&(guid, _)| !is_executionless(guid));
    let hit_targets: Vec<ObjectGuid> = hit.iter().map(|&(guid, ..)| guid).collect();
    if hit_targets.is_empty()
        && !caster_entry_struck
        && !caster_reflected_back
        && !missed.is_empty()
        && reflected.is_empty()
    {
        // The GO lists every `m_UniqueTargetInfo` entry, the executionless ones included, in
        // gathering order. upstream: `Spell::WriteSpellGoTargets` (:4068-4099)
        let mut go_units_hit = executionless_hit.clone();
        go_units_hit.sort_by_key(|&unit| lists.position(unit));
        let mut go_units_missed: Vec<(ObjectGuid, SpellMiss)> = missed
            .iter()
            .chain(&executionless_missed)
            .copied()
            .collect();
        go_units_missed.sort_by_key(|&(unit, _)| lists.position(unit));
        finish_all_missed_cast(
            world,
            caster,
            spell,
            target,
            cost,
            (item, item_target),
            triggered,
            ignore_item_requirements,
            AllMissedTargets {
                gathered: &targets,
                missed: &missed,
                go_units_hit: &go_units_hit,
                go_units_missed: &go_units_missed,
                reflect_results: &reflect_results,
                reflectors: &reflectors,
            },
        );
        train_combat_skills(world, caster, spell, &[], &missed);
        world.sim.cast.magnet_struck = previous_magnet;
        // The cast itself went off — `FillTargetMap` produced a list and every unit in it avoided
        // the spell. The reference marks the spellmod scope successful the moment the target map is
        // built, well before any hit roll, so the charge is spent here too.
        // upstream: `Spell::cast`'s `spellModController.SetSuccess()` (:3269)
        return true;
    }
    let combo = match world.sim.combo.get(&caster) {
        Some(&(on, points)) if on == target => points,
        _ => 0,
    };
    let now = Instant::now();
    // The cooldown starts as the cast goes off, ahead of the cost, `OnCast` and every effect and
    // proc below — and with the cast item's overrides, before `TakeReagents` may spend it.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3271-3273, `SendSpellCooldown()`
    // ahead of `TakePower`)
    send_spell_cooldown(world, caster, spell, item.as_ref(), now);
    // Pay the cost and start the five-second mana rule…
    world.pay_cast_cost(caster, cost, spell.power_type);
    world.spend_pet_focus(caster, focus_cost);
    // …then the reagents, still ahead of the effect handlers so the freed bag slot may hold a
    // crafted item. A cast item spent as one of them is no longer the cast item from here on; the
    // cooldown started above (as `SendSpellCooldown`, ahead of `TakeReagents`) honoured its
    // overrides…
    let cooldown_item = item;
    let item = take_reagents(world, caster, spell, ignore_item_requirements, item);
    // …then the ammunition. upstream: `Spell::cast` — `TakePower(); TakeReagents(); TakeAmmo();`
    // (:3276-3278).
    take_ammo(world, caster, spell);

    // The caster's client clears its pending-cast lock only on this OK confirmation.
    // A triggered/proc cast never reported a cast result to the client, so it must not
    // forge one here. upstream: `Spell::SendCastResult` early-returns when
    // `m_triggeredByAuraSpell`; `Spell::cast` — `SendCastResult(SPELL_CAST_OK)` precedes
    // `SendSpellGo`.
    if !triggered {
        let (opcode, body) = update::cast_result_ok(spell_id);
        world.send_raw(caster, opcode, body);
    }
    // Announce the cast landing to everyone nearby: who was struck, who avoided. A triggered
    // cast with no visual is invisible to clients; a visible one rides the combat-log-hidden
    // flag. Ranged casts carry the ammo/projectile flag.
    // upstream: `Spell::SendSpellGo` (gated on `IsNeedSendToClient`, `CAST_FLAG_HIDDEN_COMBATLOG`
    // when triggered, `CAST_FLAG_AMMO` when ranged).
    let wire_caster = spell_go_caster(world, caster, spell_id);
    if spells::is_need_send_to_client(spell, triggered)
        && let Some(pos) = world.sim.map.get(wire_caster).map(Entity::position)
    {
        // The executionless units are listed by their hit result like any other. upstream:
        // `Spell::WriteSpellGoTargets` (:4068-4099) walks every `m_UniqueTargetInfo` entry.
        // The caster's own entry is listed with them, in `m_UniqueTargetInfo` order.
        let mut go_hits: Vec<ObjectGuid> = hit_targets
            .iter()
            .chain(&executionless_hit)
            .copied()
            .chain(caster_entry_struck.then_some(caster))
            .collect();
        go_hits.sort_by_key(|&unit| lists.position(unit));
        // The gameobject targets follow the units, always as hits. upstream:
        // `Spell::WriteSpellGoTargets` (:4064, :4096-4097, `m_UniqueGOTargetInfo` "Always hits")
        go_hits.extend(
            world
                .gameobject_effect_targets(caster, spell, target, item_target)
                .into_iter()
                .map(|(object, _)| object),
        );
        let mut go_misses: Vec<(ObjectGuid, SpellMiss)> = missed
            .iter()
            .chain(&executionless_missed)
            .copied()
            .collect();
        go_misses.sort_by_key(|&(unit, _)| lists.position(unit));
        let listed: Vec<ObjectGuid> = go_hits
            .iter()
            .copied()
            .chain(go_misses.iter().map(|&(unit, _)| unit))
            .collect();
        let go_targets = spell_go_targets(world, caster, spell, target, item_target, &listed);
        let mut go_msg = update::spell_go_multi(
            wire_caster,
            target,
            spell_id,
            item.map(|cast| cast.item),
            &go_hits,
            &go_misses,
            // upstream: `if (m_triggeredByAuraSpell || m_hideInCombatLog)` (Spell.cpp:3948)
            triggered || world.sim.cast.hide_in_combat_log,
            world.cast_ammo(caster, spell),
        )
        .with_reflect_results(&reflect_results)
        .with_targets(go_targets);
        // A persistent area-aura cast (Blizzard, Rain of Fire, traps) flags its dynobject
        // visual with CAST_FLAG_PERSISTENT_AA (0x10). upstream: Spell::SendSpellGo.
        if spells::has_persistent_area_aura(spell) {
            go_msg.flags |= wire::server::spell_cast::CAST_FLAG_PERSISTENT_AA;
        }
        for observer in world.players_near_pos(&pos) {
            world.send(observer, go_msg.clone());
        }
    }

    // A channel whose own unit target is listed IMMUNE2, RESIST or REFLECT has its duration cut to
    // zero as the GO is written ("cancel aura to avoid visual effect continue"), and a zero-length
    // channel never starts — whatever else the cast struck.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::WriteSpellGoTargets` (:4073-4077,
    // :4091-4095) + `Spell::_handle_immediate_phase` (:3489-3493)
    let channel_target_cut = missed.iter().any(|&(unit, miss)| {
        unit == target
            && matches!(
                miss,
                SpellMiss::IMMUNE2 | SpellMiss::RESIST | SpellMiss::REFLECT
            )
    });
    let opens_channel = spells::is_channeled(spell)
        && !channel_target_cut
        && world.sim.dbc.spell_duration_ms(spell.duration_index) != 0;
    // Avoiders get their reactives and their avoidance procs. Their avoidance is reported by the
    // `SMSG_SPELL_GO` miss array above alone: `SMSG_SPELLLOGMISS` (`Unit::SendSpellMiss`) belongs
    // to the immunity rechecks of `DoSpellHitOnUnit` and the damage-shield/split-damage paths,
    // never to the cast's ordinary miss list.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::WriteSpellGoTargets` (:4068-4099);
    // `Unit::SendSpellMiss` callers Spell.cpp :1382/:1405/:1433, Unit.cpp :2270/:2539/:2573
    // A projectile's avoiders fly like its struck targets and are processed when their bolt
    // arrives (queued with the landings below); only the caster's own entry, which has no flight,
    // is processed at the launch. upstream: `Spell::AddUnitTarget` (:964-978) →
    // `Spell::handle_delayed`
    // The rest are processed with the landings below — after `OnCast` and the late purge.
    let (avoided_now, avoided_flying) = split_flying_avoiders(caster, spell, &missed);
    run_on_cast(world, caster, spell, target, &targets, triggered);
    // The cast's flat/attack-power `spell_threat`, once, at cast time — before any effect lands,
    // and for a projectile before it flies. The target list is upstream's `m_UniqueTargetInfo`:
    // every struck unit with the effects that reach it (the caster too when an effect aims at
    // it), and the avoiders, which only count toward a harmful row's divisor.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` → `_handle_immediate_phase` →
    // `HandleThreatSpells`.
    {
        let (caster_mask, target_mask) = (lists.caster_mask, lists.target_mask);
        let mut struck: Vec<(ObjectGuid, u8)> = Vec::new();
        let chain = world.modded_chain_targets(caster, spell, true);
        if target_mask != 0 {
            for &(guid, chain_index, slot_mask) in &hit {
                let reached = target_mask
                    & slot_mask
                    & spells::effects_reaching_chain_index_with(spell, chain, chain_index);
                if reached != 0 {
                    struck.push((guid, reached));
                }
            }
        }
        // A caster listed as a miss (its IMMUNE2 entry) is skipped like any avoider.
        if caster_mask != 0 && !missed.iter().any(|&(guid, _)| guid == caster) {
            match struck.iter_mut().find(|(guid, _)| *guid == caster) {
                Some((_, mask)) => *mask |= caster_mask,
                None => struck.push((caster, caster_mask)),
            }
        }
        // The executionless units are `m_UniqueTargetInfo` entries too, so they count toward a
        // harmful row's divisor while drawing no threat themselves.
        let unique_targets =
            struck.len() + missed.len() + executionless_hit.len() + executionless_missed.len();
        super::threat_state::handle_threat_spells(
            world,
            caster,
            spell,
            &struck,
            unique_targets,
            Instant::now(),
        );
    }
    // Projectile spells (`speed > 0`, not channeled) fly before they bite: the per-target
    // damage/auras/threat/credit land after a `distance / speed` flight, re-checking each
    // target on impact, while instants resolve here on the same tick as the GO.
    // upstream: `Spell::cast` sets `SPELL_STATE_TRAVELING` and defers `DoAllEffectOnTarget`
    // to `Spell::handle_delayed`.
    // The landing runs with this cast's item in scope, so any aura it applies records the item it
    // came from; restored after, since a triggered cast nested inside the landing carries its own
    // (usually absent) item. upstream: the `Spell` object's `m_CastItem` for the duration of its
    // effect handling.
    let previous_cast_item = world.sim.cast.cast_item;
    let previous_triggered = world.sim.cast.triggered;
    let previous_no_leash_reset = world.sim.cast.no_leash_reset;
    let previous_heartbeat =
        std::mem::replace(&mut world.sim.cast.heartbeat_chances, heartbeat_chances);
    world.sim.cast.cast_item = item.map(|cast| cast.item);
    world.sim.cast.triggered = triggered;
    world.sim.cast.no_leash_reset = no_leash_reset;
    // The cast's flight: every landing it sends into the air shares one script-value cell.
    // upstream: the one `Spell` `handle_delayed` finishes, `m_scriptValue` on it
    let flight = world.sim.cast.next_flight;
    world.sim.cast.next_flight = flight.wrapping_add(1);
    let previous_flight = world.sim.cast.flight.replace(flight);
    // One `Spell`, one `SpellLog`: the targetless pass and the landings run now all log into the
    // log this cast holds open, flushed once below. (A projectile's later landings, and its
    // destination pass at impact, log on their own.)
    // upstream: `Spell::_handle_immediate_phase` → `Spell::_handle_finish_phase` (:3496-3501)
    let parent_spell_log = world.open_cast_spell_log();
    // The destination effects run ahead of the unit landings, once for the whole cast, and the
    // item effects after them. upstream: `Spell::_handle_immediate_phase` (:3459-3467)
    world.execute_dest_effects(caster, spell, target, triggered, now);
    world.execute_item_effects(caster, spell, target, item_target);
    // The cast item is taken once the item targets are processed, ahead of every unit.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3465-3470)
    take_cast_item_after_items(world, caster, spell, item, triggered);
    // The walk's verdicts the landing needs: whether the caster's own entry was struck (it was
    // gathered as a unit, or rolled on its own above), and whether an avoided entry keeps the
    // combo points. upstream: `TargetInfo::missCondition` read by `Spell::DoAllEffectOnTarget`
    // and `Spell::finish`
    let entries_missed: Vec<(ObjectGuid, SpellMiss)> = missed
        .iter()
        .chain(&executionless_missed)
        .copied()
        .collect();
    let caster_gathered = targets.contains(&caster);
    // The caster's own avoided entry is processed with the immediate phase ("process self
    // immediately"), ahead of the cast-end proc; every other avoider is walked with the struck
    // units below. upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase`
    // (:3476-3484)
    let can_trigger = can_trigger(cooldown_item.is_some(), world.sim.cast.do_not_proc, spell);
    let (own_entry, avoided_now): (Avoiders, Avoiders) = avoided_now
        .into_iter()
        .partition(|&(unit, _)| unit == caster);
    if !own_entry.is_empty() {
        let outer_plan = world.sim.cast.landing_plan.take();
        finish_avoiders(world, caster, spell, &own_entry, can_trigger, now);
        world.sim.cast.landing_plan = outer_plan;
    }
    let plan = LandingPlan {
        caster_mask: lists.caster_mask,
        target_mask: lists.target_mask,
        caster_struck: if caster_gathered {
            hit_targets.contains(&caster)
                || reflected.iter().any(|&(reflector, ..)| reflector == caster)
        } else {
            caster_entry_struck || caster_reflected_back
        },
        keep_combo: keeps_combo_points(caster, spell, &entries_missed),
        flight,
        caster_gathered,
        lands_caster_entry: true,
    };
    let previous_plan = world.sim.cast.landing_plan.replace(plan);
    // The caster's own entry is not walked with the others: it is processed now, in the immediate
    // phase ("process self immediately") — its caster-targeted effects with whatever a
    // target-side list carried to it — and, for a projectile, it has no flight, so the bolts
    // carry none of it. upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget`
    // (:966-981, `timeDelay` 0 for the caster) + `Spell::_handle_immediate_phase` (:3476-3484,
    // "process self immediately")
    let (own, others): (Vec<_>, Vec<_>) =
        hit.iter().copied().partition(|&(unit, ..)| unit == caster);
    let own_reflected: Vec<_> = reflected
        .iter()
        .filter(|&&(reflector, ..)| reflector == caster)
        .map(|&(_, chain_index, slot_mask)| (caster, chain_index, slot_mask))
        .collect();
    let others_reflected: Vec<_> = reflected
        .iter()
        .copied()
        .filter(|&(reflector, ..)| reflector != caster)
        .collect();
    if !own.is_empty() || !own_reflected.is_empty() || plan.caster_struck {
        let own: Vec<_> = own.into_iter().chain(own_reflected).collect();
        world.apply_unit_landings(caster, spell, target, combo, item_target, &own, now);
    }
    world.sim.cast.landing_plan = Some(LandingPlan {
        lands_caster_entry: false,
        ..plan
    });
    // The caster's `SPELL_AURA_ADD_TARGET_TRIGGER` auras fire once for the cast, at the end of the
    // immediate phase: against every entry the spell struck — a projectile's still in the air
    // too — before the cast-end proc and before any of them is processed.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3486,
    // `ProcSpellAuraTriggers()`)
    {
        let units_only = !spells::object_effect_mask(spell);
        let struck_units: Vec<ObjectGuid> = hit
            .iter()
            .filter(|&&(_, _, slot_mask)| slot_mask == 0 || slot_mask & units_only != 0)
            .map(|&(unit, ..)| unit)
            .collect();
        let caster_alone =
            !caster_gathered && plan.caster_struck && lists.caster_mask & units_only != 0;
        outside_the_walk(world, |world| {
            world.proc_spell_aura_triggers(caster, spell, &struck_units, combo, caster_alone);
        });
    }
    // A channeled spell opens its channel last in the immediate phase, so it is open for the
    // cast-end proc and while its targets are processed (their quest reward then waits for the
    // channel's completion). Its other targets are the unique targets after the channel target,
    // in the order they were gathered — the caster itself only when the spell struck it
    // unreflected; a spell channelling on its ground object skips no unit as "already the channel
    // target". A channel whose target cut it (`channel_target_cut`, above) never starts.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3488-3493),
    // the `m_UniqueTargetInfo` walk of `Spell::SendChannelStart` (`(effectHitMask &
    // EFFECT_INDEX_0 && reflectResult == SPELL_MISS_NONE) || targetGUID !=
    // m_caster->GetObjectGuid()`)
    if spells::is_channeled(spell) && !channel_target_cut {
        let caster_struck = hit.iter().any(|&(guid, ..)| guid == caster);
        let on_ground_object = spells::channels_on_ground_object(spell);
        let chain: Vec<ObjectGuid> = targets
            .iter()
            .copied()
            .filter(|&unit| {
                (on_ground_object || unit != target) && (unit != caster || caster_struck)
            })
            .collect();
        world.start_spell_channel(caster, spell_id, target, triggered, &chain, &hit_targets);
    }
    if spells::is_delayed(spell) {
        raise_cast_end_outside_the_walk(world, caster, target, spell, now);
        let bolts = others;
        let bolts_reflected = others_reflected;
        world.queue_traveling_landings(caster, spell, target, combo, item_target, &bolts, now);
        world.queue_reflected_landings(
            caster,
            spell,
            target,
            combo,
            item_target,
            &bolts_reflected,
            now,
        );
        let mut flying = flying_entries(
            caster,
            &avoided_flying,
            &executionless_hit,
            &executionless_missed,
            &reflectors,
        );
        flying.sort_by_key(|flying| lists.position(flying.unit));
        world.queue_avoided_landings(caster, spell, target, item_target, &flying, now);
    } else {
        raise_cast_end_outside_the_walk(world, caster, target, spell, now);
        // Upstream walks `m_UniqueTargetInfo` once, in `handle_immediate` — after `OnCast`, the
        // late purge and the cast-end proc — each entry in gathering order taking its own arm of
        // `DoAllEffectOnTarget`: a struck unit its landing, a reflector the reflected landing on
        // the caster then its miss arm, an avoider (exactly what an avoider of a fully avoided
        // cast gets) the hostile-cast engagement, its reactives and its avoidance-gated DEAL/TAKE
        // procs. The landings go in that order, and the walk slots each avoider between them.
        // The caster's own entry was processed in the immediate phase above.
        // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3283-3352) →
        // `Spell::handle_immediate` (:3364-3365) → `Spell::DoAllEffectOnTarget` (:1211-1230 +
        // :1327-1335)
        let mut entries: Vec<((ObjectGuid, u8, u8), ObjectGuid)> = others
            .iter()
            .map(|&entry| (entry, entry.0))
            .chain(
                others_reflected
                    .iter()
                    .map(|&(reflector, chain_index, slot_mask)| {
                        ((caster, chain_index, slot_mask), reflector)
                    }),
            )
            .collect();
        entries.sort_by_key(|&(_, origin)| lists.position(origin));
        let (landings, origins): (Vec<(ObjectGuid, u8, u8)>, Vec<ObjectGuid>) =
            entries.into_iter().unzip();
        let mut slots: Vec<Avoiders> = vec![Vec::new(); landings.len() + 1];
        for &(unit, miss) in &avoided_now {
            let at = lists.position(unit);
            let before = origins.partition_point(|&origin| lists.position(origin) <= at);
            if let Some(slot) = slots.get_mut(before) {
                slot.push((unit, miss));
            }
        }
        world.sim.cast.landing_walk = Some(LandingWalk {
            slots,
            origins,
            can_trigger,
        });
        world.apply_unit_landings(caster, spell, target, combo, item_target, &landings, now);
    }
    // The gameobject targets follow the units: now, or after their own flights.
    // upstream: `Spell::handle_immediate` (:3369-3370) / `Spell::AddGOTarget` (:1071-1085)
    let objects =
        world.execute_gameobject_effects(caster, spell, target, item_target, triggered, now);
    if opens_channel {
        fill_channel_quest_targets(world, caster, spell_id, &targets, objects);
    }
    world.close_cast_spell_log(caster, spell, parent_spell_log);
    world.sim.cast.landing_plan = previous_plan;
    // The landings in the air carry the value as the launch left it.
    world.store_flight_value(Some(flight), (caster, spell_id));
    world.sim.cast.flight = previous_flight;
    world.sim.cast.cast_item = previous_cast_item;
    world.sim.cast.triggered = previous_triggered;
    world.sim.cast.no_leash_reset = previous_no_leash_reset;
    world.sim.cast.heartbeat_chances = previous_heartbeat;
    world.sim.cast.magnet_struck = previous_magnet;

    // A melee- or ranged-class ability trains the same lines an auto-attack does: the caster's
    // weapon skill for the slot it swings with, the victim's Defense. This is what raises a rogue's
    // Swords off Sinister Strike and — the reason it is here at all — a hunter's Bows off Auto Shot,
    // which resolves as a ranged cast and so never reaches the melee swing path.
    //
    // It runs after the effects, alongside the procs upstream fires it with, and never between the
    // per-target hit rolls: the roll draws from the same thread RNG, so training a skill mid-loop
    // would shift the die for every target after it. A delayed (projectile) cast trains at launch
    // rather than at impact, which upstream reaches a flight-time later with the same outcome.
    //
    // Only the outcomes in upstream's mask count: a resist, immunity, evade, deflect or reflect
    // trains nothing.
    // upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp `Unit::ProcSkillsAndReactives` —
    // the `MELEE_BASED_TRIGGER_MASK` arm's `PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT |
    // PROC_EX_MISS | PROC_EX_DODGE | PROC_EX_PARRY | PROC_EX_BLOCK` gate.
    train_combat_skills(world, caster, spell, &hit, &missed);

    // EffectTeleportUnits: hearthstone/home bind, DB-table teleports, and explicit
    // caster-dest teleports. Resolved here (after the cast confirmation) so a far teleport
    // does not tear the player down mid-cast. Only the units the cast struck move, each by the
    // effects that reached it — a teleport slot whose list `CheckTarget` emptied moves nobody,
    // whatever the cast's explicit target was. A reflected entry's effects land on the caster.
    // upstream: `Spell::DoAllEffectOnTarget` → `Spell::EffectTeleportUnits` (`if (!unitTarget)`)
    let teleported = {
        let chain = world.modded_chain_targets(caster, spell, true);
        let mut struck: Vec<(ObjectGuid, u8)> = Vec::new();
        let mut reach = |unit: ObjectGuid, mask: u8| {
            if mask == 0 {
                return;
            }
            match struck.iter_mut().find(|(known, _)| *known == unit) {
                Some((_, carried)) => *carried |= mask,
                None => struck.push((unit, mask)),
            }
        };
        for &(guid, chain_index, slot_mask) in &hit {
            reach(
                guid,
                lists.target_mask
                    & slot_mask
                    & spells::effects_reaching_chain_index_with(spell, chain, chain_index),
            );
        }
        for &(_, chain_index, slot_mask) in &reflected {
            reach(
                caster,
                lists.target_mask
                    & slot_mask
                    & spells::effects_reaching_chain_index_with(spell, chain, chain_index),
            );
        }
        if plan.caster_struck {
            reach(caster, lists.caster_mask);
        }
        struck
    };
    world.teleport_units(caster, spell, &teleported);

    // SPELL_EFFECT_SUMMON_CHANGE_ITEM (34): transform the cast item into the spell's target
    // item in place — Summon Thunderstrike, Call Anathema/Benediction, the holiday food/drink
    // toggles. The cast item is consumed *by* the conversion, which is why `TakeCastItem` (run in
    // the immediate phase above) spent nothing on it. upstream: `Spell::EffectSummonChangeItem` →
    // `Player::ConvertItem`.
    if let Some(item_cast) = item {
        world.try_summon_change_item(caster, spell, item_cast.item);
    }

    let outcomes: Vec<SpellMiss> = missed.iter().map(|&(_, miss)| miss).collect();
    // A projectile still in the air has not finished: `Spell::cast` left it
    // `SPELL_STATE_TRAVELING`, and `Spell::handle_delayed` runs `Spell::finish(true)` once its last
    // target is processed. Its script value lives on in the flight's cell meanwhile.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (the `m_spellState =
    // SPELL_STATE_TRAVELING` arm), `Spell::handle_delayed` (:3427-3434)
    if world.flight_airborne(flight) {
        world.sim.cast.script_values.remove(&(caster, spell_id));
        world.sim.cast.delayed_finishes.push(DelayedFinish {
            flight,
            caster,
            spell: spell_id,
            target,
            cost,
            misses: outcomes,
            all_missed: None,
            keep_combo: plan.keep_combo,
        });
        return true;
    }
    let combo = FinishCombo {
        flight,
        keep: plan.keep_combo,
    };
    // An open channel has not finished: `_handle_immediate_phase` left it
    // `SPELL_STATE_CHANNELING`, so `handle_immediate` skips `finish(true)`, which waits for the
    // channel to end. Its script value lives on meanwhile.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_immediate` (:3375-3376)
    let finish = ChannelFinish {
        target,
        cost,
        tail: ChannelFinishTail::Struck {
            misses: outcomes,
            combo,
        },
    };
    if let Some(finish) = hold_channel_finish(world, caster, spell_id, opens_channel, finish) {
        run_finish(world, caster, spell, finish);
    }
    true
}

/// The game object whose cast `reflector` negates by reflecting it, or `None` for a reflect that
/// turns the spell back. A cast whose original caster is no unit, a trap's, is negated unless its
/// unit caster is in combat and `reflector` is attacking it. An object casting with no stand-in
/// unit has nobody it could come back to, and is negated too; upstream reads the absent caster
/// there, see `UPSTREAM_BUGS.md` (A game object's reflected spell reads a null unit caster).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:986-987),
/// `Spell::Spell` (:420, `m_originalCasterGUID`), classic/src/game/Entities/Unit.h
/// `Unit::IsAttackedBy` (:1217-1223)
fn reflect_negating_object(
    world: &MapState,
    caster: ObjectGuid,
    spell_id: u32,
    reflector: ObjectGuid,
) -> Option<ObjectGuid> {
    let object = if caster.is_unit() {
        world
            .sim
            .cast
            .casting_object
            .filter(|scope| scope.caster == caster && scope.spell == spell_id)?
            .object
    } else {
        caster
    };
    let fought = world.has_combat_flag(caster)
        && world
            .sim
            .melee
            .state
            .get(&reflector)
            .is_some_and(|state| state.target == caster);
    (!fought).then_some(object)
}

/// Whether a `SpellHitResult` answer is an immunity. upstream: classic/src/game/Spells/Spell.cpp
/// `Spell::FillTargetMap` (:690)
const fn miss_is_immunity(miss: SpellMiss) -> bool {
    matches!(miss, SpellMiss::IMMUNE | SpellMiss::IMMUNE2)
}

/// `SendCastResult(reason)` for a cast `Spell::FillTargetMap` finished: silent for a cast an aura
/// triggered, and to the controlling player, through the pet opcode, for a pet's commanded cast.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3815, :3821-3827)
fn report_target_map_failure(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    pet_cast: bool,
    reason: crate::spells::CastFailure,
) {
    if world
        .sim
        .cast
        .triggered_by_aura
        .contains_key(&(caster, spell_id))
    {
        return;
    }
    if pet_cast {
        super::pet_ops::send_pet_cast_failed(world, caster, spell_id, reason);
    } else {
        send_cast_failure(world, caster, spell_id, reason, 0);
    }
}

/// `Spell::finish(true)` of a cast whose landings are all in: the struck cast's
/// ([`finish_successful_cast`]) or the all-avoided one's ([`finish_all_missed_tail`]).
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3725-3811)
fn run_finish(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    finish: ChannelFinish,
) {
    let ChannelFinish { target, cost, tail } = finish;
    match tail {
        ChannelFinishTail::Struck { misses, combo } => {
            finish_successful_cast(world, caster, spell, target, cost, &misses, combo);
        }
        ChannelFinishTail::AllMissed(missed) => {
            finish_all_missed_tail(world, caster, spell, target, cost, &missed);
        }
    }
}

/// Hands `finish` to the channel this cast just opened (`opened`), to run when the channel ends,
/// answering `None`; a cast that opened no channel gets it back, to finish now. The channel opens
/// before the cast's targets are processed, so one of them may already have closed it — an
/// interrupt is `Spell::cancel`, whose `finish(false)` leaves the cast finished: its held finish
/// is dropped unrun ([`forget_channel_finish`]).
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_immediate` (:3375-3376,
/// `if (m_spellState != SPELL_STATE_CHANNELING) finish(true);`), `Spell::finish` (:3730-3731,
/// `if (m_spellState == SPELL_STATE_FINISHED) return;`)
fn hold_channel_finish(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: u32,
    opened: bool,
    finish: ChannelFinish,
) -> Option<ChannelFinish> {
    if !opened {
        return Some(finish);
    }
    match world
        .sim
        .cast
        .channels
        .get_mut(&caster)
        .filter(|channel| channel.spell == spell)
    {
        Some(channel) => channel.finish = Some(finish),
        None => forget_channel_finish(world, caster, spell, &finish),
    }
    None
}

/// A channel's held `Spell::finish(true)`, run as the channel ends — it ran its course, or
/// `Unit::FinishSpell` ended it. A caster that left the world took its spell with it, unfinished.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::update` (the `SPELL_STATE_CHANNELING` arm's
/// `finish()`), classic/src/game/Entities/Unit.cpp `Unit::FinishSpell`
pub(super) fn finish_channel(
    world: &mut MapState,
    caster: ObjectGuid,
    spell_id: u32,
    finish: ChannelFinish,
) {
    let Some(spell) = world
        .sim
        .map
        .get(caster)
        .and_then(|_| world.sim.spell_store.get(spell_id).cloned())
    else {
        forget_channel_finish(world, caster, spell_id, &finish);
        return;
    };
    run_finish(world, caster, &spell, finish);
}

/// A channel's held finish dropped unrun — `Spell::cancel`'s `finish(false)`, which returns before
/// any of it: the triggered spells its landings held are never cast, and its script value goes.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cancel` (:3151), `Spell::finish`
/// (`if (!ok) return;`)
pub(super) fn forget_channel_finish(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: u32,
    finish: &ChannelFinish,
) {
    if let ChannelFinishTail::Struck { combo, .. } = &finish.tail {
        world.sim.cast.held_combo_triggers.remove(&combo.flight);
    }
    world.sim.cast.script_values.remove(&(caster, spell));
}

/// `Spell::finish(true)`, in its order: the discount-on-miss power refund first (a dodged Heroic
/// Strike hands 80% of its rage back, once per avoided target), then `OnSuccessfulFinish`, then
/// the combo-point drop and the combo-granting triggers the cast's landings raised (`combo`),
/// then the auto-attack stop for a spell
/// flagged to cancel it (Polymorph must not leave the caster swinging at the sheep), then the
/// encounter's cast-spell credit. Run as the cast resolves, or, for a projectile, once its last
/// landing is in.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3725-3811)
pub(super) fn finish_successful_cast(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    cost: u32,
    misses: &[SpellMiss],
    combo: FinishCombo,
) {
    world.refund_discount_power_on_miss(caster, spell, cost, misses.iter().copied());
    // A native `SpellScript::OnSuccessfulFinish` runs once the cast has fully resolved — Improved
    // Sap re-casting the rogue's highest Stealth rank after the Sap finishes. upstream:
    // `SpellScript::OnSuccessfulFinish`.
    world.dispatch_spell_on_successful_finish(spell.id, caster, target);
    let FinishCombo { flight, keep } = combo;
    // "Clear combo at finish state": a player's combo spell drops its points unless it is
    // hostile and some entry other than the caster's own was avoided.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3768-3786)
    if caster.is_player() && spells::needs_combo_points(spell) && !keep {
        world.clear_combo_points_of(caster);
    }
    // "call triggered spell only at successful cast (after clear combo points -> for add some
    // if need)": Ruthlessness's and Seal Fate's point outlives the drop.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3788-3790) ->
    // `Spell::CastTriggerSpells`
    if let Some(held) = world.sim.cast.held_combo_triggers.remove(&flight) {
        world.sim.cast.deferred_combo_triggers.extend(held);
    }
    world.flush_deferred_combo_triggers();
    world.stop_auto_attack_on_finish(caster, spell);
    // upstream: `Spell::finish`'s `UpdateEncounterState(ENCOUNTER_CREDIT_CAST_SPELL, …)`.
    world.credit_cast_spell_encounter(spell.id);
}

/// `Spell::TakeCastItem` as the immediate phase runs it, once the item targets are processed: a
/// charged cast item spends one charge per use, and an expendable one on its last charge is
/// destroyed — the targets processed after it then see no cast item. A spell that converts its
/// cast item (`SPELL_EFFECT_SUMMON_CHANGE_ITEM`: Summon Thunderstrike, Call Anathema/Benediction,
/// the holiday food/drink toggles) spends nothing here; its effect consumes the item. Nor does a
/// triggered cast carrying an item (an equip proc, a weapon's on-hit spell, a nested
/// `CastSpell(…, m_CastItem)`): "not remove cast item at triggered spell" — unless its target block
/// names a trade slot, as a completed trade's held spell does.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3469-3470),
/// `Spell::TakeCastItem` (:4319-4321, :4333-4335, :4367-4376 `ClearCastItem()`)
fn take_cast_item_after_items(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    item: Option<ItemCast>,
    triggered: bool,
) {
    if triggered
        && world.sim.cast.target_mask.unwrap_or(0)
            & wire::server::spell_cast::TARGET_FLAG_TRADE_ITEM
            == 0
    {
        return;
    }
    let Some(item_cast) = item.filter(|cast| {
        cast.base_charges != 0 && !spell.effect.contains(&spells::EFFECT_SUMMON_CHANGE_ITEM)
    }) else {
        return;
    };
    world.take_cast_item(caster, item_cast.item, item_cast.base_charges);
    if world.item_entry_of(caster, item_cast.item) == 0
        && world.sim.cast.cast_item == Some(item_cast.item)
    {
        world.sim.cast.cast_item = None;
    }
}

/// `Spell::SendSpellCooldown` for a cast going off: the spell's cooldown, with `item`'s overrides.
/// A cooldown-on-event spell (Stealth, Prowl) starts its real cooldown when its aura FADES: the
/// client disables the button on its own (the attribute rides Spell.dbc) and waits for
/// `SMSG_COOLDOWN_EVENT`, while server-side a far-future entry blocks recasting meanwhile, which
/// `on_aura_removed` swaps for the real one.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellCooldown` (:3509-3515,
/// `AddCooldown(…, HasAttribute(SPELL_ATTR_COOLDOWN_ON_EVENT))`)
fn send_spell_cooldown(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    item: Option<&ItemCast>,
    now: Instant,
) {
    if spell.attributes & spells::SPELL_ATTR_COOLDOWN_ON_EVENT != 0 {
        world.sim.cooldown_state.spell.insert(
            (caster, spell.id),
            now + super::cooldown_state::PERMANENT_COOLDOWN,
        );
    } else {
        world.start_cast_cooldowns(caster, spell.id, spell, item, now);
    }
}

/// What a `TRIGGERED_CHANNEL_ONLY` cast carries into [`finish_channel_only_cast`] once its target
/// map stands: its unit target, the power it pays, its item target and whether it ignores the hit
/// roll.
#[derive(Clone, Copy)]
struct ChannelOnlyCast {
    target: ObjectGuid,
    cost: u32,
    item_target: Option<ObjectGuid>,
    ignore_hit: bool,
}

/// The hit result `AddUnitTarget` rolls `unit` for a channel-only cast. `m_partialApplicationMask`
/// left the entry no effect, and `IsPositiveEffectMask` over no effect is positive: only an evade
/// or an immunity answers, ahead of any die. A spell that ignores the restrictions skips that
/// early answer and rolls the rest, a reflect included: the reflector's procs fire, as
/// `AddUnitTarget` raises them, and nothing comes back.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:900, :946, :984-1015),
/// classic/src/game/Entities/Unit.cpp `Unit::SpellHitResult` (:2913-2922),
/// classic/src/game/Spells/SpellMgr.h `IsPositiveEffectMask` (:1270-1280)
fn channel_only_hit_result(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    unit: ObjectGuid,
    ignore_hit: bool,
) -> SpellMiss {
    /// `SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS`. upstream: SpellDefines.h.
    const IGNORE_RESTRICTIONS: u32 = 0x1000_0000;
    if ignore_hit {
        return SpellMiss::NONE;
    }
    if spell.attributes_ex3 & IGNORE_RESTRICTIONS != 0 && world.try_reflect(caster, unit, spell, 0)
    {
        let full_circle = world.reflected_hit_result(caster, spell).0 == SpellMiss::REFLECT;
        world.proc_reflect_procs_on_reach(caster, unit, spell, full_circle, Instant::now());
        return SpellMiss::REFLECT;
    }
    world.spell_hit_roll_masked(caster, unit, spell, 0, false).0
}

/// `Spell::cast` for a `TRIGGERED_CHANNEL_ONLY` cast — a ritual helper channelling the summoner's
/// spell — from its target map on. Its `CheckCast` masked every effect out
/// (`m_partialApplicationMask = EFFECT_MASK_ALL`), so it goes through with nothing to land: every
/// unit its target modes gathered is an entry with no effect, rolled like any other and processed
/// by nobody. It pays its power (it is not cost-exempt, so `CheckPower` priced it) and its
/// ammunition, but no reagent (`IgnoreItemRequirements`) and no cooldown (`SendSpellCooldown`
/// returns on it); its caster hears the OK result but nobody sees a `SMSG_SPELL_GO`
/// (`IsNeedSendToClient` is false); `OnCast` and the late aura purge run as for any untriggered
/// cast; and a channelled spell opens its channel.
///
/// With no effect landing on any unit, the channel names the first entry that is not its caster
/// (with no entry at all, the first gameobject its effect 0 gathered), and nothing for a ritual
/// helper, whose cast is aimed at himself. An all-or-nothing spell whose explicit unit target
/// avoided it has its duration cut to zero and opens none. `WriteSpellGoTargets`, which would cut
/// the channel of an avoided target otherwise and arms the channel's need for living targets, is
/// never reached: no `SMSG_SPELL_GO` is written.
///
/// It is still a successful cast: it raises the cast-end proc, and `handle_immediate` runs its
/// `Spell::finish(true)` (`OnSuccessfulFinish`, the auto-attack stop, the encounter's cast-spell
/// credit) at once when it opened no channel, and hands it to the channel when it did, to run when
/// the channel ends (a ritual helper's, finished by `Unit::FinishSpell`). The exception is a spell
/// that fails when every target is immune to it: with every entry rolled immune it pays nothing and
/// answers `false`, for the caller to report. A projectile-speed spell that opens no channel travels instead, and `handle_delayed` finishes it once the last of its
/// entries is reached. With nothing landed, no target avoided it and none of its landings held a
/// combo trigger.
///
/// The targetless, gameobject and item effects are not run either: `UPSTREAM_BUGS.md` (A
/// channel-only cast still runs its targetless, gameobject and item effects).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5163-5167), `Spell::cast`
/// (:3258-3290, :3330-3333, :3344-3352), `Spell::FillTargetMap` (:685-718),
/// `Spell::SendSpellCooldown` (:3513), `Spell::IsNeedSendToClient` (:7098-7099),
/// `Spell::_handle_immediate_phase` (:3442-3453), `Spell::handle_immediate` (:3375-3376),
/// `Spell::handle_delayed` (:3393-3434), `Spell::SendChannelStart` (:4198-4240, :4274-4300)
fn finish_channel_only_cast(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    cast: ChannelOnlyCast,
    lists: &super::unit_target_lists::UnitTargetLists,
) -> bool {
    let ChannelOnlyCast {
        target,
        cost,
        item_target,
        ignore_hit,
    } = cast;
    let entries = lists.unique_targets().to_vec();
    let rolled: Vec<SpellMiss> = entries
        .iter()
        .map(|&unit| channel_only_hit_result(world, caster, spell, unit, ignore_hit))
        .collect();
    if spell.attributes_ex2 & spells::SPELL_ATTR_EX2_FAIL_ON_ALL_TARGETS_IMMUNE != 0
        && rolled.iter().all(|&miss| miss_is_immunity(miss))
    {
        return false;
    }
    let of = |unit: ObjectGuid| {
        entries
            .iter()
            .zip(&rolled)
            .find_map(|(&entry, &miss)| (entry == unit).then_some(miss))
    };
    let duration_cut = spell.attributes_ex & spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS != 0
        && of(target).is_some_and(|miss| miss != SpellMiss::NONE);
    let objects = world.gameobject_effect_targets(caster, spell, target, item_target);
    // `TakePower(); TakeReagents(); TakeAmmo();` — the reagents are ignored.
    world.pay_cast_cost(caster, cost, spell.power_type);
    take_ammo(world, caster, spell);
    let (opcode, body) = update::cast_result_ok(spell.id);
    world.send_raw(caster, opcode, body);
    dispatch_spell_on_cast(world, spell.id, caster, caster, &[]);
    if spell.attributes_ex2 & spells::SPELL_ATTR_EX2_NOT_AN_ACTION == 0 {
        aura_state::remove_auras_on_cast(
            world,
            caster,
            aura_state::AURA_INTERRUPT_FLAG_ACTION_LATE,
            spell,
        );
    }
    world.reset_attack_timers_for_spell(caster, spell);
    let opens_channel = spells::is_channeled(spell)
        && !duration_cut
        && world.sim.dbc.spell_duration_ms(spell.duration_index) != 0;
    if spells::is_channeled(spell) && !duration_cut {
        open_channel_only_channel(world, caster, spell, &entries, &objects);
    }
    // The cast-end proc is owed like any cast's, after the immediate phase.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3336-3349)
    let now = Instant::now();
    raise_cast_end_outside_the_walk(world, caster, target, spell, now);
    // The cast's own flight, whose held combo triggers (none: nothing landed) its finish releases.
    let flight = world.sim.cast.next_flight;
    world.sim.cast.next_flight = flight.wrapping_add(1);
    // A projectile-speed spell that opens no channel goes `SPELL_STATE_TRAVELING`: its finish runs
    // from `handle_delayed`, once its last entry — unit or gameobject, executionless, every effect
    // masked out — is reached (at once for the caster itself, on the next spell update). A
    // masked-out entry is positive (`IsPositiveEffectMask` over no effect), so its launch puts
    // nobody in combat: the flight is queued with no primary target.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3296-3306),
    // `Spell::AddUnitTarget` (:964-978), `Spell::AddGOTarget` (:1064-1078),
    // `Spell::handle_delayed` (:3393-3434), `Spell::IsDelayedSpell` (:7412-7415)
    if spells::is_delayed(spell) {
        let flying: Vec<FlyingEntry> = entries
            .iter()
            .copied()
            .chain(objects.iter().map(|&(object, _)| object))
            .filter(|&unit| unit != caster)
            .map(|unit| FlyingEntry {
                unit,
                entry: LandingEntry::Executionless,
                turned_back: of(unit) == Some(SpellMiss::REFLECT),
            })
            .collect();
        if !flying.is_empty() {
            let previous_flight = world.sim.cast.flight.replace(flight);
            world.queue_avoided_landings(caster, spell, ObjectGuid::EMPTY, None, &flying, now);
            world.sim.cast.flight = previous_flight;
        }
        world.sim.cast.delayed_finishes.push(DelayedFinish {
            flight,
            caster,
            spell: spell.id,
            target,
            cost,
            misses: Vec::new(),
            all_missed: None,
            keep_combo: false,
        });
        return true;
    }
    let finish = ChannelFinish {
        target,
        cost,
        tail: ChannelFinishTail::Struck {
            misses: Vec::new(),
            combo: FinishCombo {
                flight,
                keep: false,
            },
        },
    };
    if let Some(finish) = hold_channel_finish(world, caster, spell.id, opens_channel, finish) {
        run_finish(world, caster, spell, finish);
    }
    true
}

/// Opens a channel-only cast's channel: on the first entry that is not its caster, with no entry at
/// all on the first gameobject its effect 0 gathered, and otherwise on nothing.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendChannelStart` (:4198-4240)
fn open_channel_only_channel(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    entries: &[ObjectGuid],
    objects: &[(ObjectGuid, u8)],
) {
    let others: Vec<ObjectGuid> = entries
        .iter()
        .copied()
        .filter(|&unit| unit != caster)
        .collect();
    let channel_object = match others.first() {
        Some(&first) => first,
        None if entries.is_empty() => objects
            .iter()
            .find(|&&(_, mask)| mask & 1 != 0)
            .map_or(ObjectGuid::EMPTY, |&(object, _)| object),
        None => ObjectGuid::EMPTY,
    };
    let rest = others.get(1..).unwrap_or_default();
    world.start_spell_channel(caster, spell.id, channel_object, false, rest, &[]);
}

/// The focus a hunter pet's cast of `spell` costs: the spell's `manaCost` for a focus ability,
/// and nothing for any other power. A triggered cast and an item cast are never priced at all:
/// `CheckCast` runs `CheckPower` (which is what sets `m_powerCost`) only for a cast that is neither
/// triggered nor cost-exempt, `CheckPower` and `CalculatePowerCost` answer `0` for a cast item, and
/// `TakePower` returns before touching the pool for an aura-triggered or item cast.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5151-5153),
/// `Spell::CheckPower` (:6373-6379), `Spell::CalculatePowerCost` (:6311-6315),
/// `Spell::TakePower` (:4379-4381)
fn pet_focus_cost(spell: &spells::SpellTemplate, triggered: bool, item: Option<&ItemCast>) -> u32 {
    if spell.power_type != spells::POWER_FOCUS || triggered || item.is_some() {
        return 0;
    }
    spell.mana_cost
}

/// Whether a cast skips its reagents (and every other `CheckItems` reagent test):
/// `Spell::IgnoreItemRequirements`. A triggered cast does, unless it was cast
/// `TRIGGERED_FORCE_COSTS` (`m_ignoreCosts` is `m_IsTriggeredSpell && !FORCE_COSTS`) — and even
/// then the "double shard" workaround skips them again when the cast's target item is the caster's
/// own (`m_triggeredBySpellInfo` is null for such a cast, so its last line answers `true`). The only
/// `TRIGGERED_FORCE_COSTS` cast is a completed trade's held spell, aimed at the PARTNER's
/// will-not-be-traded item, so it pays.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Spell` (:467, `m_ignoreCosts`),
/// `Spell::IgnoreItemRequirements` (:6404-6431)
fn ignores_item_requirements(
    world: &MapState,
    caster: ObjectGuid,
    triggered: bool,
    force_costs: bool,
    item_target: Option<ObjectGuid>,
) -> bool {
    if !triggered {
        return false;
    }
    if !force_costs {
        return true;
    }
    // "Not own traded item (in trader trade slot) req. reagents including triggered spell case".
    let partners_item = item_target.is_some_and(|item| match world.sim.map.get(caster) {
        Some(Entity::Player(player)) => !player.items.iter().any(|owned| owned.guid == item),
        _ => false,
    });
    !partners_item
}

/// Takes a cast's reagents from the caster's bags, after its power and before its ammunition. It
/// runs ahead of the effect handlers "to allow place crafted item in same slot".
///
/// Only a player pays, and only for a cast that does not ignore its item requirements (see
/// [`ignores_item_requirements`]): a proc's or a script's triggered spell whose template lists
/// reagents leaves them in the bags — "reagents used in triggered spell removed by original spell
/// or don't must be removed".
///
/// A cast item that is itself one of the reagents stops being the cast item here (upstream sets
/// `m_CastItem = nullptr`): when its last expendable charge is going (`SpellCharges < 0` on the
/// template and fewer than two left), it is counted as one more of that reagent, so it leaves the
/// bags with the rest instead of through `TakeCastItem`. Returns the cast item still in play
/// afterwards — `None` once it was taken as a reagent, so the GO names no item and no charge is
/// spent on it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::TakeReagents` (:4437-4485), called from
/// `Spell::cast` (:3277)
fn take_reagents(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    ignore_item_requirements: bool,
    item: Option<ItemCast>,
) -> Option<ItemCast> {
    // `if (!m_trueCaster->IsPlayer()) return;` then `if (IgnoreItemRequirements()) return;`.
    if !caster.is_player() || ignore_item_requirements {
        return item;
    }
    let mut item = item;
    for &(entry, count) in &spell.reagents {
        if entry == 0 {
            continue;
        }
        let mut count = count;
        // "if CastItem is also spell reagent": it stops being the cast item, and "CastItem will be
        // used up and does not count as reagent".
        if let Some(used_up) = cast_item_reagent(world, caster, item.as_ref(), entry) {
            count += u32::from(used_up);
            item = None;
        }
        world.take_item(caster, entry, count);
    }
    item
}

/// Spends the ammunition a ranged-attack cast fires: every cast whose attack type is
/// `RANGED_ATTACK` (`DmgClass RANGED`, or a wand's `NORMAL_RANGED_ATTACK`) — Arcane Shot, Multi-Shot,
/// Aimed Shot, the stings, Throw, Shoot Bow/Gun and Auto Shot alike. One arrow or bullet for a
/// bow/gun/crossbow, one of a stackable thrown weapon, a durability point off a non-stackable one,
/// nothing for a wand. A creature spends nothing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::TakeAmmo` (:4406-4434)
fn take_ammo(world: &mut MapState, caster: ObjectGuid, spell: &spells::SpellTemplate) {
    if super::weapon_attack_type(spell) == super::WeaponAttackType::Ranged && caster.is_player() {
        // The return reports an unpaid shot; this cast was already admitted by `CheckItems`, and
        // `TakeAmmo` itself has no failure path.
        let _ = world.consume_ranged_ammo(caster);
    }
}

/// The `SpellCastTargets` block `SMSG_SPELL_GO` writes for the cast landing now: `m_targets` after
/// `FillTargetMap`. The mask is the one the cast was started with
/// ([`CastState::target_mask`]), or — for a cast whose caller handed none — its target's own
/// `setUnitTarget`; `AddUnitTarget` then flags `TARGET_FLAG_UNIT` for any listed unit other than
/// the caster and `AddGOTarget` `TARGET_FLAG_GAMEOBJECT` for any listed object, the item target
/// rides `TARGET_FLAG_ITEM`, and the cast's source and destination — including a point a target
/// mode set (`setDestination`) — ride their flags. `listed` is every unit and object the GO lists.
///
/// A near-caster unit mode (`TARGET_UNIT_ENEMY_NEAR_CASTER`, `_FRIEND_NEAR_CASTER`,
/// `TARGET_UNIT_NEAR_CASTER`) zeroes the mask when it fills (`m_targets.m_targetMask = 0`): what
/// the block was started with is gone, and so are the points — unless a target slot filled after
/// it sets one again — while the units and objects listed still flag themselves back. The unit
/// guid written under a re-flagged `TARGET_FLAG_UNIT` stays the one the block named, if any.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellGo` (`data << m_targets`, :3978),
/// `Spell::AddUnitTarget` (:897-898), `Spell::AddGOTarget` (:1047),
/// `SpellCastTargets::setItemTarget` (:186), `setDestination` (:154), `setSource` (:168),
/// `Spell::SetTargetMap` (:2162-2166), `SpellCastTargets::write` (:283-295)
fn spell_go_targets(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    item_target: Option<ObjectGuid>,
    listed: &[ObjectGuid],
) -> update::CastTargets {
    use wire::server::spell_cast::{
        TARGET_FLAG_DEST_LOCATION, TARGET_FLAG_GAMEOBJECT, TARGET_FLAG_ITEM,
        TARGET_FLAG_SOURCE_LOCATION, TARGET_FLAG_TRADE_ITEM, TARGET_FLAG_UNIT,
    };
    // `FillTargetMap` walks each non-empty effect's A then B slot; the last near-caster slot is
    // where the mask was last zeroed, and any slot after it may have set a point again.
    let slots: Vec<u32> = spell
        .effect
        .iter()
        .enumerate()
        .filter(|&(_, &effect)| effect != 0)
        .flat_map(|(index, _)| {
            [
                spell.implicit_target_a.get(index).copied().unwrap_or(0),
                spell.implicit_target_b.get(index).copied().unwrap_or(0),
            ]
        })
        .filter(|&mode| mode != 0)
        .collect();
    // `TARGET_UNIT_ENEMY_NEAR_CASTER` (2), `TARGET_UNIT_FRIEND_NEAR_CASTER` (3),
    // `TARGET_UNIT_NEAR_CASTER` (4). upstream: classic/src/game/Spells/SpellTargetDefines.h
    let cleared_at = slots.iter().rposition(|mode| matches!(*mode, 2..=4));
    let points_survive = cleared_at.is_none_or(|at| at + 1 < slots.len());
    let block_mask = world
        .sim
        .cast
        .target_mask
        .unwrap_or(if target.is_game_object() {
            TARGET_FLAG_GAMEOBJECT
        } else if target.is_unit() {
            TARGET_FLAG_UNIT
        } else {
            0
        });
    let unit = if block_mask & TARGET_FLAG_UNIT != 0 && target.is_unit() {
        target
    } else {
        ObjectGuid::EMPTY
    };
    let mut mask = if cleared_at.is_some() { 0 } else { block_mask };
    let object = if block_mask & TARGET_FLAG_GAMEOBJECT != 0 && target.is_game_object() {
        target
    } else {
        ObjectGuid::EMPTY
    };
    if listed
        .iter()
        .any(|&listed| listed.is_unit() && listed != caster)
    {
        mask |= TARGET_FLAG_UNIT;
    }
    if listed.iter().any(|listed| listed.is_game_object()) {
        mask |= TARGET_FLAG_GAMEOBJECT;
    }
    if cleared_at.is_none() && item_target.is_some() && mask & TARGET_FLAG_TRADE_ITEM == 0 {
        mask |= TARGET_FLAG_ITEM;
    }
    let source = world
        .sim
        .cast
        .sources
        .get(&caster)
        .copied()
        .filter(|_| points_survive);
    let dest = world
        .sim
        .cast
        .dests
        .get(&caster)
        .copied()
        .filter(|_| points_survive);
    if source.is_some() {
        mask |= TARGET_FLAG_SOURCE_LOCATION;
    }
    if dest.is_some() {
        mask |= TARGET_FLAG_DEST_LOCATION;
    }
    update::CastTargets {
        mask,
        unit,
        object,
        item: item_target.unwrap_or(ObjectGuid::EMPTY),
        source: source.unwrap_or_default(),
        dest: dest.unwrap_or_default(),
    }
}

/// The `SpellCastTargets` block `SMSG_SPELL_START` writes for a cast `begin_cast` starts: the mask
/// its block carries (`target_mask`), the unit it names — a gathering cast's gameobject under
/// `TARGET_FLAG_GAMEOBJECT` — its item target, and its points. upstream:
/// classic/src/game/Spells/Spell.cpp `Spell::SendSpellStart` (`data << m_targets`, :3931)
pub(crate) fn spell_start_targets(
    target_mask: u32,
    named: Option<ObjectGuid>,
    item_target: Option<ObjectGuid>,
    points: &CastPoints,
) -> update::CastTargets {
    use wire::server::spell_cast::{
        TARGET_FLAG_GAMEOBJECT, TARGET_FLAG_ITEM, TARGET_FLAG_TRADE_ITEM, TARGET_FLAG_UNIT,
    };
    let mut mask = target_mask;
    // `target_mask` flags any named guid as a unit (`CheckRange` reads it so); the wire names an
    // object in its own slot, and a trade-slot item under the client's `TARGET_FLAG_TRADE_ITEM`.
    let object = named.filter(|named| named.is_game_object());
    if object.is_some() {
        mask = (mask & !TARGET_FLAG_UNIT) | TARGET_FLAG_GAMEOBJECT;
    }
    if mask & TARGET_FLAG_TRADE_ITEM != 0 {
        mask &= !TARGET_FLAG_ITEM;
    }
    update::CastTargets {
        mask,
        unit: named
            .filter(|named| !named.is_game_object())
            .unwrap_or(ObjectGuid::EMPTY),
        object: object.unwrap_or(ObjectGuid::EMPTY),
        item: item_target.unwrap_or(ObjectGuid::EMPTY),
        source: points.source.unwrap_or_default(),
        dest: points.dest.unwrap_or_default(),
    }
}

/// The caster `SMSG_SPELL_GO` names for `caster`'s cast of `spell_id`: a cast an object makes
/// through a stand-in unit ([`CastState::casting_object`] — a trap through its owner, a Dire Maul
/// ritual object through the player who lit it) is still the OBJECT's on the wire. The object
/// leads the packet, its empty guid fills the caster slot (`update::spell_go_multi`), and it is
/// the object's neighbours who see it. A stand-in whose object has left the map keeps the cast.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellGo` (:3961-3970 —
/// `m_trueCaster->GetPackGUID()`, then an empty guid `if (m_trueCaster->IsGameObject())`, sent by
/// `m_trueCaster->SendMessageToSet`)
fn spell_go_caster(world: &MapState, caster: ObjectGuid, spell_id: u32) -> ObjectGuid {
    match world.sim.cast.casting_object {
        Some(scope)
            if scope.true_caster
                && scope.caster == caster
                && scope.spell == spell_id
                && world.sim.map.get(scope.object).is_some() =>
        {
            scope.object
        }
        _ => caster,
    }
}

/// Wraps up a cast that every gathered target avoided. The cast itself succeeded — reagents, cost,
/// cooldowns and the cast item are all spent — but no effect lands. `SMSG_SPELL_GO` carries an empty
/// hit array and one `guid + missCondition` entry per avoided target (no `SMSG_SPELLLOGMISS`
/// follows: upstream sends that only from its immunity and damage-shield paths), and *every* avoider (not just the primary) gets the hostile-cast engagement, its reactives
/// and its avoidance procs — exactly as upstream walks `m_UniqueTargetInfo`. A projectile's
/// avoiders get them when their bolt arrives, and its `Spell::finish` waits for the last of them.
///
/// Every zero-hit cast lands here, one avoider or many. There is no separate one-guid arm: the
/// `MapState::finish_missed_cast` that used to own that case forged an `SMSG_CAST_RESULT` for
/// triggered casts (`Spell::SendCastResult` early-returns on `m_triggeredByAuraSpell`) and engaged
/// its target with no polarity gate (`Unit::CasterHitTargetWithSpell` engages only under
/// `CanAttack && !IsPositiveSpell`).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::WriteSpellGoTargets` +
/// `Spell::DoAllEffectOnTarget`
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the avoided-cast finish's inputs: caster, spell, primary target, cost, cast item and item target, the triggered and ignore-item-requirements flags, and the cast's target lists"
)]
fn finish_all_missed_cast(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    cost: u32,
    (item, item_target): (Option<ItemCast>, Option<ObjectGuid>),
    triggered: bool,
    ignore_item_requirements: bool,
    lists: AllMissedTargets<'_>,
) {
    let AllMissedTargets {
        gathered, missed, ..
    } = lists;
    let now = Instant::now();
    // The cooldown starts as the cast goes off, ahead of the cost, `OnCast` and every effect and
    // proc the walk below raises — and with the cast item's overrides, before `TakeReagents` may
    // spend it. upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3271-3273,
    // `SendSpellCooldown()` ahead of `TakePower`)
    send_spell_cooldown(world, caster, spell, item.as_ref(), now);
    // upstream: `Spell::cast` — `TakePower(); TakeReagents(); TakeAmmo();` (:3276-3278)
    world.pay_cast_cost(caster, cost, spell.power_type);
    world.spend_pet_focus(caster, pet_focus_cost(spell, triggered, item.as_ref()));
    // Everything after the cooldown sees the cast item only if it was not spent as a reagent.
    let cooldown_item = item;
    let item = take_reagents(world, caster, spell, ignore_item_requirements, item);
    take_ammo(world, caster, spell);
    // A triggered/proc cast never reported a cast result to the client, so it must not forge one.
    // upstream: `Spell::SendCastResult` early-returns when `m_triggeredByAuraSpell`.
    if !triggered {
        let (opcode, body) = update::cast_result_ok(spell.id);
        world.send_raw(caster, opcode, body);
    }
    send_all_missed_go(
        world,
        caster,
        spell,
        (target, item_target),
        item,
        triggered,
        lists,
    );
    // The cast has gone off whatever its targets rolled, so `OnCast` and the late aura purge run
    // ahead of the immediate phase. upstream: classic/src/game/Spells/Spell.cpp `Spell::cast`
    // (:3283-3291)
    run_on_cast(world, caster, spell, target, gathered, triggered);
    // Every unit avoided the spell, but its destination, item and gameobject effects still run:
    // they never depended on a unit — and they share the cast's one `SpellLog`.
    // upstream: `Spell::_handle_immediate_phase` (:3459-3467) → `Spell::handle_immediate`
    // (:3369-3373)
    // A channeled spell opens its channel whatever its targets rolled — only its own unit target
    // listed IMMUNE2, RESIST or REFLECT cuts the duration to zero — and it is open while the
    // targets are processed, so their quest reward waits for its completion.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::WriteSpellGoTargets` (:4073-4077,
    // :4091-4095) + `Spell::_handle_immediate_phase` (:3489-3493)
    let channel_target_cut = missed.iter().any(|&(unit, miss)| {
        unit == target
            && matches!(
                miss,
                SpellMiss::IMMUNE2 | SpellMiss::RESIST | SpellMiss::REFLECT
            )
    });
    let opens_channel = spells::is_channeled(spell)
        && !channel_target_cut
        && world.sim.dbc.spell_duration_ms(spell.duration_index) != 0;
    // A projectile with nothing struck still flies: `Spell::cast` leaves it
    // `SPELL_STATE_TRAVELING`, and its destination, gameobject and avoided entries share one
    // flight, whose last landing runs the finish. upstream: `Spell::cast` (:3302-3306),
    // `Spell::handle_delayed` (:3379-3434)
    let flight = spells::is_delayed(spell).then(|| {
        let flight = world.sim.cast.next_flight;
        world.sim.cast.next_flight = flight.wrapping_add(1);
        flight
    });
    let previous_flight = std::mem::replace(&mut world.sim.cast.flight, flight);
    let parent_spell_log = world.open_cast_spell_log();
    world.execute_dest_effects(caster, spell, target, triggered, now);
    world.execute_item_effects(caster, spell, target, item_target);
    // The cast item is taken once the item targets are processed, ahead of every unit.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3465-3470)
    take_cast_item_after_items(world, caster, spell, item, triggered);
    let can_trigger = can_trigger(cooldown_item.is_some(), world.sim.cast.do_not_proc, spell);
    walk_all_missed_units(
        world,
        caster,
        spell,
        target,
        lists,
        (opens_channel, triggered, can_trigger),
        now,
    );
    // `handle_immediate`: the gameobject entries follow the unit entries.
    // upstream: `Spell::handle_immediate` (:3364-3370)
    let objects =
        world.execute_gameobject_effects(caster, spell, target, item_target, triggered, now);
    if opens_channel {
        fill_channel_quest_targets(world, caster, spell.id, gathered, objects);
    }
    world.close_cast_spell_log(caster, spell, parent_spell_log);
    if flight.is_some() {
        queue_all_missed_bolts(
            world,
            caster,
            spell,
            (target, item_target),
            (item, triggered),
            lists,
            now,
        );
        world.store_flight_value(flight, (caster, spell.id));
    }
    world.sim.cast.flight = previous_flight;
    if let Some(flight) = flight
        && world.flight_airborne(flight)
    {
        // Its script value lives on in the flight's cell meanwhile.
        world.sim.cast.script_values.remove(&(caster, spell.id));
        world.sim.cast.delayed_finishes.push(DelayedFinish {
            flight,
            caster,
            spell: spell.id,
            target,
            cost,
            misses: missed.iter().map(|&(_, miss)| miss).collect(),
            all_missed: Some(missed.to_vec()),
            keep_combo: keeps_combo_points(caster, spell, missed),
        });
        return;
    }
    // An open channel holds its finish until it ends, as a struck one does.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_immediate` (:3375-3376)
    let finish = ChannelFinish {
        target,
        cost,
        tail: ChannelFinishTail::AllMissed(missed.to_vec()),
    };
    if let Some(finish) = hold_channel_finish(world, caster, spell.id, opens_channel, finish) {
        run_finish(world, caster, spell, finish);
    }
}

/// Trains the caster's weapon skill and each victim's Defense for a melee- or ranged-attack cast.
///
/// Runs after the effects and hit rolls so the skill-up RNG never perturbs per-target hit rolls,
/// and covers both the normal path and the all-missed early return (a single-target missed,
/// dodged, parried, or blocked melee/ranged cast still trains weapon skill and Defense). Also
/// includes `SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK` so wand `Shoot` (5019, `DAMAGE_CLASS_MAGIC`)
/// trains Wands.
///
/// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp `Unit::ProcSkillsAndReactives` —
/// the `MELEE_BASED_TRIGGER_MASK` arm's `PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT |
/// PROC_EX_MISS | PROC_EX_DODGE | PROC_EX_PARRY | PROC_EX_BLOCK` gate.
fn train_combat_skills(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    hit: &[(ObjectGuid, u8, u8)],
    missed: &[(ObjectGuid, SpellMiss)],
) {
    if !matches!(
        spell.dmg_class,
        spells::DAMAGE_CLASS_MELEE | spells::DAMAGE_CLASS_RANGED
    ) && spell.attributes_ex3 & spells::SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK == 0
    {
        return;
    }
    let slot = super::weapon_attack_type(spell);
    let trained = hit
        .iter()
        .map(|&(guid, ..)| guid)
        .chain(missed.iter().filter_map(|&(guid, miss)| {
            matches!(
                miss,
                SpellMiss::MISS | SpellMiss::DODGE | SpellMiss::PARRY | SpellMiss::BLOCK
            )
            .then_some(guid)
        }))
        .collect::<Vec<_>>();
    for victim in trained {
        world.try_skill_up(caster, victim, false, slot);
        world.try_skill_up(victim, caster, true, slot);
    }
}

/// `Spell::SendSpellGo` for a cast every unit avoided (gated on `IsNeedSendToClient`): its hit
/// array holds only the executionless units that rolled a hit and the gameobject targets, and its
/// miss array is the whole avoider list.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellGo`, `Spell::WriteSpellGoTargets`
fn send_all_missed_go(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    (target, item_target): (ObjectGuid, Option<ObjectGuid>),
    item: Option<ItemCast>,
    triggered: bool,
    lists: AllMissedTargets<'_>,
) {
    let AllMissedTargets {
        go_units_hit,
        go_units_missed,
        reflect_results,
        ..
    } = lists;
    // upstream: `Spell::SendSpellGo` (gated on `IsNeedSendToClient`), whose hit array is empty and
    // whose miss array is the whole avoider list.
    let wire_caster = spell_go_caster(world, caster, spell.id);
    if spells::is_need_send_to_client(spell, triggered)
        && let Some(pos) = world.sim.map.get(wire_caster).map(Entity::position)
    {
        // The executionless units that rolled a hit, then the gameobject targets — always hits,
        // whatever the units rolled. upstream: `Spell::WriteSpellGoTargets` (:4064, :4096-4097,
        // `m_UniqueGOTargetInfo` "Always hits")
        let mut go_hits = go_units_hit.to_vec();
        go_hits.extend(
            world
                .gameobject_effect_targets(caster, spell, target, item_target)
                .into_iter()
                .map(|(object, _)| object),
        );
        let listed: Vec<ObjectGuid> = go_hits
            .iter()
            .copied()
            .chain(go_units_missed.iter().map(|&(unit, _)| unit))
            .collect();
        let go_targets = spell_go_targets(world, caster, spell, target, item_target, &listed);
        let mut go_msg = update::spell_go_multi(
            wire_caster,
            target,
            spell.id,
            item.map(|cast| cast.item),
            &go_hits,
            go_units_missed,
            // upstream: `if (m_triggeredByAuraSpell || m_hideInCombatLog)` (Spell.cpp:3948)
            triggered || world.sim.cast.hide_in_combat_log,
            world.cast_ammo(caster, spell),
        )
        .with_reflect_results(reflect_results)
        .with_targets(go_targets);
        if spells::has_persistent_area_aura(spell) {
            go_msg.flags |= wire::server::spell_cast::CAST_FLAG_PERSISTENT_AA;
        }
        for observer in world.players_near_pos(&pos) {
            world.send(observer, go_msg.clone());
        }
    }
}

/// Sends a projectile every unit avoided on its way: each avoider other than the caster, and each
/// executionless entry, is queued to arrive after its flight, carrying the cast's item and
/// triggered flag as a struck target's bolt does.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:964-978) →
/// `Spell::handle_delayed` (:3393-3416); `Spell::m_CastItem`, `Spell::m_IsTriggeredSpell`
fn queue_all_missed_bolts(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    (target, item_target): (ObjectGuid, Option<ObjectGuid>),
    (item, triggered): (Option<ItemCast>, bool),
    lists: AllMissedTargets<'_>,
    now: Instant,
) {
    let (_, avoided_flying) = split_flying_avoiders(caster, spell, lists.missed);
    // The executionless avoiders are the GO's misses the miss arm skips.
    let executionless_missed: Vec<(ObjectGuid, SpellMiss)> = lists
        .go_units_missed
        .iter()
        .copied()
        .filter(|&(unit, _)| !lists.missed.iter().any(|&(avoider, _)| avoider == unit))
        .collect();
    let flying = flying_entries(
        caster,
        &avoided_flying,
        lists.go_units_hit,
        &executionless_missed,
        lists.reflectors,
    );
    let previous_cast_item =
        std::mem::replace(&mut world.sim.cast.cast_item, item.map(|cast| cast.item));
    let previous_triggered = std::mem::replace(&mut world.sim.cast.triggered, triggered);
    world.queue_avoided_landings(caster, spell, target, item_target, &flying, now);
    world.sim.cast.cast_item = previous_cast_item;
    world.sim.cast.triggered = previous_triggered;
}

/// `Spell::finish(true)` of a cast every unit avoided: the discount-on-miss power refund, once per
/// avoided target, `OnSuccessfulFinish`, the combo-point drop, the auto-attack stop and the
/// encounter credit. Run as the cast resolves, or, for a projectile, once its last bolt is in.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3725-3811)
pub(super) fn finish_all_missed_tail(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    cost: u32,
    missed: &[(ObjectGuid, SpellMiss)],
) {
    // `Spell::finish(true)`: the discount-on-miss power refund, once per avoided target, then the
    // auto-attack stop. upstream: classic/src/game/Spells/Spell.cpp `Spell::finish`.
    world.refund_discount_power_on_miss(caster, spell, cost, missed.iter().map(|&(_, miss)| miss));
    // The finish succeeded whatever its targets rolled, so its `OnSuccessfulFinish` runs (Goblin
    // Jumper Cables firing its fail spell), and the cast's script value goes with it.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3766, `OnSuccessfulFinish()`
    // with no hit test)
    world.dispatch_spell_on_successful_finish(spell.id, caster, target);
    // A player's combo spell drops its points unless it is hostile and some entry other than the
    // caster's own was avoided — a positive finisher every entry avoided still spends them.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::finish` (:3768-3786)
    if caster.is_player()
        && spells::needs_combo_points(spell)
        && !keeps_combo_points(caster, spell, missed)
    {
        world.clear_combo_points_of(caster);
    }
    world.stop_auto_attack_on_finish(caster, spell);
    // upstream: `Spell::finish`'s `UpdateEncounterState(ENCOUNTER_CREDIT_CAST_SPELL, …)`.
    world.credit_cast_spell_encounter(spell.id);
}

/// The unit half of a fully avoided cast's walk, as its avoiders are processed now (a
/// projectile's other avoiders fly): the caster's own entry with the immediate phase ("process
/// self immediately"), the channel opening last in that phase (`opens_channel`), then the cast-end
/// proc — owed whether or not anything was hit — and only then every other avoider, in
/// `handle_immediate`.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3476-3493) →
/// `Spell::cast` (:3336-3352) → `Spell::handle_immediate` (:3364-3365)
fn walk_all_missed_units(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    lists: AllMissedTargets<'_>,
    (opens_channel, triggered, can_trigger): (bool, bool, bool),
    now: Instant,
) {
    let (avoided_now, _) = split_flying_avoiders(caster, spell, lists.missed);
    let (own_entry, avoided_now): (Avoiders, Avoiders) = avoided_now
        .into_iter()
        .partition(|&(unit, _)| unit == caster);
    finish_avoiders(world, caster, spell, &own_entry, can_trigger, now);
    if opens_channel {
        open_all_missed_channel(world, caster, spell, target, triggered, lists.gathered);
    }
    raise_cast_end_outside_the_walk(world, caster, target, spell, now);
    finish_avoiders(world, caster, spell, &avoided_now, can_trigger, now);
}

/// Fills the completion reward of the channel `caster`'s cast of `spell` opened: every unit
/// (`gathered`) and object the cast listed, an object the unit walk also named (the cast's
/// explicit target) once. A channel the walk already closed rewards nothing.
/// upstream: `Spell::m_UniqueTargetInfo` + `Spell::m_UniqueGOTargetInfo` (the `Spell::update`
/// reward walk)
fn fill_channel_quest_targets(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: u32,
    gathered: &[ObjectGuid],
    objects: Vec<ObjectGuid>,
) {
    let Some(channel) = world
        .sim
        .cast
        .channels
        .get_mut(&caster)
        .filter(|channel| channel.spell == spell)
    else {
        return;
    };
    let mut quest_targets = gathered.to_vec();
    for object in objects {
        if !quest_targets.contains(&object) {
            quest_targets.push(object);
        }
    }
    channel.quest_targets = quest_targets;
}

/// Opens the channel of a channeled cast every unit avoided, on its own target: no unit was struck,
/// so the caster is never one of the channel's other targets. It opens at the end of the immediate
/// phase, before the cast-end proc and the walk; the completion reward is filled in after the
/// walk, once the gameobject targets are known.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3488-3493) →
/// `Spell::SendChannelStart` (:4209-4229)
fn open_all_missed_channel(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    triggered: bool,
    gathered: &[ObjectGuid],
) {
    let on_ground_object = spells::channels_on_ground_object(spell);
    let chain: Vec<ObjectGuid> = gathered
        .iter()
        .copied()
        .filter(|&unit| (on_ground_object || unit != target) && unit != caster)
        .collect();
    world.start_spell_channel(caster, spell.id, target, triggered, &chain, &[]);
}

/// A cast's avoiders with the outcome each rolled. upstream: the avoided `Spell::TargetInfo`s
type Avoiders = Vec<(ObjectGuid, SpellMiss)>;

/// Splits a cast's avoiders into those processed at the launch and those whose bolt has yet to
/// arrive: a projectile's avoiders other than its caster fly ([`LandingEntry::Avoided`]), while
/// an instant's, and a projectile caster's own entry (`timeDelay` 0), are processed now.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:964-978),
/// `Spell::_handle_immediate_phase` (:3476-3484, "process self immediately")
fn split_flying_avoiders(
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    missed: &[(ObjectGuid, SpellMiss)],
) -> (Avoiders, Avoiders) {
    let delayed = spells::is_delayed(spell);
    missed
        .iter()
        .copied()
        .partition(|&(unit, _)| !delayed || unit == caster)
}

/// A projectile's flying entries that are not struck: its avoiders, then its executionless
/// entries (struck or avoided alike, they run nothing), the caster's own left out — it has no
/// flight — each `reflectors` names turned back at its target.
/// upstream: `Spell::m_UniqueTargetInfo`, each with its `timeDelay` and `procReflect`
fn flying_entries(
    caster: ObjectGuid,
    avoided: &[(ObjectGuid, SpellMiss)],
    executionless_hit: &[ObjectGuid],
    executionless_missed: &[(ObjectGuid, SpellMiss)],
    reflectors: &[ObjectGuid],
) -> Vec<FlyingEntry> {
    avoided
        .iter()
        .map(|&(unit, miss)| (unit, LandingEntry::Avoided(miss)))
        .chain(
            executionless_hit
                .iter()
                .copied()
                .chain(executionless_missed.iter().map(|&(unit, _)| unit))
                .map(|unit| (unit, LandingEntry::Executionless)),
        )
        .filter(|&(unit, _)| unit != caster)
        .map(|(unit, entry)| FlyingEntry {
            unit,
            entry,
            turned_back: reflectors.contains(&unit),
        })
        .collect()
}

/// The target lists [`finish_all_missed_cast`] works from: every unit the cast gathered, the
/// avoiders that take the miss arm, the executionless entries (which rolled their result but run no
/// effect) merged into the `SMSG_SPELL_GO` lists in gathering order, and the reflect results.
/// upstream: `Spell::m_UniqueTargetInfo`
#[derive(Clone, Copy)]
struct AllMissedTargets<'a> {
    gathered: &'a [ObjectGuid],
    missed: &'a [(ObjectGuid, SpellMiss)],
    go_units_hit: &'a [ObjectGuid],
    go_units_missed: &'a [(ObjectGuid, SpellMiss)],
    reflect_results: &'a [(ObjectGuid, SpellMiss)],
    reflectors: &'a [ObjectGuid],
}

/// `m_canTrigger`: whether a cast raises procs off the units it lands on or that avoid it. A cast
/// fired by an ITEM whose spell carries no family flags does not, and neither does one carrying
/// `TRIGGERED_DO_NOT_PROC` (every dbscript `SCRIPT_COMMAND_CAST_SPELL` cast).
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::prepareDataForTriggerSystem` (:795-798)
pub(crate) const fn can_trigger(
    from_item: bool,
    do_not_proc: bool,
    spell: &spells::SpellTemplate,
) -> bool {
    !((from_item && spell.family_flags == 0) || do_not_proc)
}

/// Everything one avoided target of a cast gets, whether the cast struck other targets or none at
/// all: the hostile-cast engagement, the victim's reactives, and the avoidance-gated DEAL/TAKE
/// procs, then the AI spell-hit notification.
///
/// Upstream runs this per `m_UniqueTargetInfo` entry inside the single `DoAllEffectOnTarget` loop,
/// so there is no partial-versus-total distinction to make: a resisted mob standing in a Blizzard
/// that connected on someone else is engaged exactly like one that was the cast's only target.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` — the
/// `missInfo != SPELL_MISS_EVADE` arm's `Unit::CasterHitTargetWithSpell` (Spell.cpp:1229) and the
/// `m_canTrigger && missInfo != SPELL_MISS_REFLECT` proc arm (Spell.cpp:1333)
pub(crate) fn finish_avoiders(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    missed: &[(ObjectGuid, SpellMiss)],
    can_trigger: bool,
    now: Instant,
) {
    // The same pair a landing would have raised — an avoided cast is still that cast, so its proc
    // event must describe the spell, not a two-way magic/melee guess. The old shortcut called every
    // non-magic spell a melee ability, which mislabelled a missed Aimed Shot as melee and dropped
    // the hand bit a melee ability carries.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::PrepareMasksForProcSystem`, whose result
    // `Spell::DoAllEffectOnTarget` reuses on its miss path.
    let (done, taken) =
        super::prepare_masks_for_proc_system(spell, spells::is_positive_spell(spell));
    // Only a hostile cast engages: upstream's `attack` term is `!IsPositiveSpell(...)`, so a buff
    // its target was immune to (Power Word: Shield refused by Weakened Soul) must not put the
    // caster in combat with the friend it tried to help.
    // upstream: `Unit::CasterHitTargetWithSpell`.
    let hostile = !spells::is_positive_spell(spell);
    for &(avoider, miss) in missed {
        let proc_ex = MapState::miss_proc_ex(miss);
        // A failed hostile cast still counts as an attack made against the target — except an
        // evaded one, which upstream skips entirely.
        // upstream: `Unit::CasterHitTargetWithSpell`, called under `missInfo != SPELL_MISS_EVADE`.
        // Never against the caster itself: `affectiveCaster != unit`.
        if hostile
            && miss != SpellMiss::EVADE
            && avoider != caster
            && world.both_can_enter_combat(caster, avoider)
        {
            world.engage_on_hostile_spell(caster, avoider, now);
        }
        // The spell script hears the miss on the arm that raises its procs.
        // upstream: `Spell::DoAllEffectOnTarget` (:1322-1324, `else if (procAttacker ||
        // procVictim) { OnHit(missInfo); … }`)
        if done != 0 || taken != 0 {
            dispatch_spell_on_miss(world, spell.id, caster, avoider, miss);
        }
        world.proc_reactives(caster, avoider, proc_ex, now);
        // A REFLECT carries no procs of its own: upstream gates the proc system on
        // `m_canTrigger && missInfo != SPELL_MISS_REFLECT`, because the reflected cast that lands
        // on the caster is what drops the charge. upstream: `Spell::DoAllEffectOnTarget`.
        if can_trigger && miss != SpellMiss::REFLECT {
            world.trigger_procs(caster, avoider, done, proc_ex, spell.id, 0, now);
            world.trigger_procs(avoider, caster, taken, proc_ex, spell.id, 0, now);
        }
        // The "cast spell X on creature Y" reward follows every processed entry, avoided ones too.
        // upstream: `Spell::DoAllEffectOnTarget` (:1336-1341), after the miss arm and before the
        // AI hears the spell.
        world.reward_cast_on_creatures(caster, spell, &[avoider]);
        world.ai_spell_hit(caster, avoider, spell.id, spell.school, now);
    }
}

/// What `Spell::cast` runs once the cast has gone off (cost and reagents paid, GO sent), before
/// the immediate phase and whatever its targets rolled. A native `SpellScript::OnCast` runs first
/// — Execute fires its rage-fuelled child cast here, Jumper Cables seeds its script value; the
/// main spell may still miss, the child cast is independent (the C++ confirms "main spell can not
/// hit and child still hits"). Then the late half of `RemoveAurasOnCast`: an untriggered cast
/// ends the caster's `AURA_INTERRUPT_FLAG_ACTION_LATE` auras — Lesser Invisibility and the
/// invisibility potions. Stealth, Feign Death and the other `ACTION` auras already went at the
/// cast's start (`remove_auras_on_prepare`); a triggered cast ends neither.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3283-3288), `SpellScript::OnCast`
fn run_on_cast(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
    targets: &[ObjectGuid],
    triggered: bool,
) {
    dispatch_spell_on_cast(world, spell.id, caster, target, targets);
    if !triggered && spell.attributes_ex2 & spells::SPELL_ATTR_EX2_NOT_AN_ACTION == 0 {
        aura_state::remove_auras_on_cast(
            world,
            caster,
            aura_state::AURA_INTERRUPT_FLAG_ACTION_LATE,
            spell,
        );
    }
}

/// Fires the bound [`SpellScript::on_cast`] for a committed cast, if any. upstream:
/// `SpellScript::OnCast`.
pub(crate) fn dispatch_spell_on_cast(
    world: &mut MapState,
    spell_id: u32,
    caster: ObjectGuid,
    target: ObjectGuid,
    resolved_targets: &[ObjectGuid],
) {
    let registry = world.sim.script_services.registry.clone();
    if registry.spell_script(spell_id).is_none() {
        return;
    }
    // Expose the cast's resolved target list to the hook (`ScriptCtx::cast_targets`) for the
    // duration of the dispatch — `spell_random_aggro_1000000` picks one at random. upstream:
    // `Spell::GetTargetList` over `m_UniqueTargetInfo`.
    let previous = std::mem::replace(
        &mut world.sim.cast.current_targets,
        resolved_targets.to_vec(),
    );
    // Identify the in-flight cast so the hook's `set_cast_value`/`cast_value` resolve its key
    // (Jumper Cables seeds its success flag here). upstream: the `Spell*` `OnCast` is a method on.
    let previous_cast = world.sim.cast.current_script.replace((caster, spell_id));
    let mut ctx = ScriptCtx {
        task: world,
        me: target,
    };
    if let Some(script) = registry.spell_script(spell_id) {
        script.on_cast(&mut ctx, caster);
    }
    world.sim.cast.current_script = previous_cast;
    world.sim.cast.current_targets = previous;
}

/// The per-effect trigger-chance overrides a bound [`SpellScript`] forces on this cast (slot →
/// `Some(percent)` to gate that effect, `None` to leave it always-on). Queried once before the
/// effect loop; an unbound spell returns all-`None`. upstream: the `Spell::SetEffectChance`
/// calls a `SpellScript` makes, read back from `m_effectTriggerChance[i]`.
pub(crate) fn spell_effect_chances(
    world: &mut MapState,
    spell_id: u32,
    caster: ObjectGuid,
) -> [Option<u8>; 3] {
    let registry = world.sim.script_services.registry.clone();
    let Some(script) = registry.spell_script(spell_id) else {
        return [None; 3];
    };
    let ctx = ScriptCtx {
        task: world,
        me: caster,
    };
    [
        script.effect_chance(&ctx, caster, 0),
        script.effect_chance(&ctx, caster, 1),
        script.effect_chance(&ctx, caster, 2),
    ]
}

/// The per-effect target verdict a bound [`SpellScript`] gives for one struck `target` (slot →
/// `true` to apply that effect, `false` to skip it). Queried once per struck target before the
/// effect loop; an unbound spell applies every effect. The `ScriptCtx`'s `me` is the struck
/// target, matching the C++ `OnCheckTarget(target, eff)` view. upstream: the per-effect
/// `Spell::OnCheckTarget` calls in `Spell::HandleEffects`.
pub(crate) fn spell_effect_target_checks(
    world: &mut MapState,
    spell_id: u32,
    caster: ObjectGuid,
    target: ObjectGuid,
) -> [bool; 3] {
    let registry = world.sim.script_services.registry.clone();
    let Some(script) = registry.spell_script(spell_id) else {
        return [true; 3];
    };
    let ctx = ScriptCtx {
        task: world,
        me: target,
    };
    [
        script.check_effect_target(&ctx, caster, 0),
        script.check_effect_target(&ctx, caster, 1),
        script.check_effect_target(&ctx, caster, 2),
    ]
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};

    use super::{
        TARGET_LOCATION_CASTER_TARGET_POSITION, TARGET_UNIT_FRIEND, TARGET_UNIT_FRIEND_AND_PARTY,
        TARGET_UNIT_PARTY, TARGET_UNIT_RAID, begin_cast, client_cast_target,
        has_missing_target_from_client,
    };
    use crate::pets;
    use crate::spells::{
        self, SpellTemplate, TARGET_UNIT, TARGET_UNIT_CASTER, TARGET_UNIT_ENEMY,
        TARGET_UNIT_FRIEND_CHAIN_HEAL,
    };
    use crate::world::harness::TestMap;

    /// Re-pressing Auto Shot while it is already the running auto-repeat spell is dropped at the
    /// opcode: no `SMSG_CAST_RESULT`, and the armed shot keeps its ranged-swing schedule (a re-arm
    /// would reset the timer and clip the shot).
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode`
    /// (:384-387, the `IsAutoRepeatRangedSpell` same-spell early return; a7ba01274)
    #[tokio::test]
    async fn re_pressing_a_running_auto_shot_is_dropped_and_keeps_the_swing_timer() {
        /// Auto Shot.
        const AUTO_SHOT: u32 = 75;
        let mut shot = SpellTemplate::test_zeroed();
        shot.id = AUTO_SHOT;
        shot.attributes = spells::SPELL_ATTR_USES_RANGED_SLOT;
        shot.attributes_ex2 = spells::SPELL_ATTR_EX2_AUTO_REPEAT;
        let mut fixture = TestMap::new().with_spells([shot]);
        let hunter = fixture.spawn_player(|player| {
            player.class = 3;
            player.spells.push(AUTO_SHOT);
        });
        let mob = fixture.spawn_creature(|_| {});

        assert!(
            begin_cast(
                fixture.map(),
                hunter,
                AUTO_SHOT,
                Some(mob),
                None,
                None,
                None
            ),
            "the first press arms the auto-repeat slot"
        );
        // The first shot has fired: the next is a whole ranged swing away.
        let next_shot_at = tokio::time::Instant::now() + std::time::Duration::from_millis(2800);
        if let Some(state) = fixture.map().sim.melee.auto_repeat.get_mut(&hunter) {
            state.next_shot_at = next_shot_at;
            state.first_cast = false;
        }
        let _ = fixture.drain_packets(hunter);

        let _ = begin_cast(
            fixture.map(),
            hunter,
            AUTO_SHOT,
            Some(mob),
            None,
            None,
            None,
        );

        let state = fixture
            .map()
            .sim
            .melee
            .auto_repeat
            .get(&hunter)
            .map(|state| (state.spell, state.next_shot_at, state.first_cast));
        assert_eq!(
            state,
            Some((AUTO_SHOT, next_shot_at, false)),
            "the re-press must leave the armed shot's schedule untouched"
        );
        assert!(
            !fixture
                .sent_opcodes(hunter)
                .contains(&wire::opcodes::SMSG_CAST_RESULT),
            "the re-press is dropped before any cast result is sent"
        );
    }

    /// `Spell::CheckCast`'s `SPELL_EFFECT_FEED_PET` arm, all five refusals in upstream's order. The
    /// port had none of them: a Feed Pet with no food, no pet, the wrong food, food far under the
    /// pet's level or a pet mid-fight all *succeeded* at the cast gate and then silently did nothing
    /// in the effect, so the client showed no reason and the GCD burned anyway.
    ///
    /// Live 2026-08-03: `vanilla.item_template` has 198 rows with `foodtype > 0`; Stringy Wolf Meat
    /// (2672) is `foodtype = 1` (Meat), `itemlevel = 5`, and Roasted Quail (8952) is `foodtype = 1`,
    /// `itemlevel = 55`. Wolf is `CreatureFamily` 1, `petFoodMask = 1`. `vanilla.character_pet` holds
    /// 312 saved pets.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5344-5368)
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "one hunter/pet/food fixture, then one act per CheckCast arm"
    )]
    async fn feed_pet_refuses_the_five_ways_check_cast_does() {
        use crate::entities::{self, Entity};
        use crate::pets;
        /// Feed Pet. upstream: the hunter's `SPELL_EFFECT_FEED_PET` spell.
        const FEED_PET_SPELL: u32 = 6991;
        /// `SPELL_EFFECT_FEED_PET`.
        const FEED_PET_EFFECT: i32 = 101;
        /// Stringy Wolf Meat — `foodtype = 1` (Meat), `itemlevel = 5`.
        const WOLF_MEAT: u32 = 2672;
        /// Roasted Quail — `foodtype = 1`, `itemlevel = 55`.
        const QUAIL: u32 = 8952;
        /// Silk Cloth — not food at all (`foodtype = 0`).
        const CLOTH: u32 = 4306;
        /// `CreatureFamily` 1 (Wolf), whose real `petFoodMask` is 1 (Meat).
        const WOLF_FAMILY: u32 = 1;
        /// The reason byte's offset in `SMSG_CAST_RESULT`.
        const REASON_OFFSET: usize = 5;

        let mut spell = SpellTemplate::test_zeroed();
        spell.id = FEED_PET_SPELL;
        spell.effect = [FEED_PET_EFFECT, 0, 0];

        let store = || {
            let mut store = crate::loot::LootStore::default();
            let food = |food_type: u8, item_level: u32| crate::loot::ItemInfo {
                display_id: 0,
                stack_size: 20,
                buy_price: 0,
                sell_price: 0,
                buy_count: 1,
                max_durability: 0,
                allowable_class: u32::MAX,
                allowable_race: u32::MAX,
                bonding: 0,
                food_type,
                item_level,
                quality: 1,
                required_reputation_faction: 0,
                required_reputation_rank: 0,
                required_honor_rank: 0,
                required_level: 0,
                spell_id_1: 0,
                spell_charges_base: 0,
                min_money_loot: 0,
                max_money_loot: 0,
            };
            store.push_item(WOLF_MEAT, food(1, 5), entities::ItemTemplate::test_zeroed());
            store.push_item(QUAIL, food(1, 55), entities::ItemTemplate::test_zeroed());
            store.push_item(CLOTH, food(0, 1), entities::ItemTemplate::test_zeroed());
            store
        };
        // One hunter, one wolf, and three bag items keyed by counter → entry.
        let arrange = |tamed: bool| {
            let mut fixture = TestMap::new().with_spells([spell.clone()]).with_dbc(|dbc| {
                use wow_dbc::vanilla_tables::creature_family::{
                    CreatureFamily, CreatureFamilyKey, CreatureFamilyRow,
                };
                dbc.creature_families = CreatureFamily {
                    rows: vec![CreatureFamilyRow {
                        id: CreatureFamilyKey::new(WOLF_FAMILY),
                        min_scale: 0.0,
                        min_scale_level: 0,
                        max_scale: 0.0,
                        max_scale_level: 0,
                        pet_food_mask: 208,
                        pet_talent_type: 0,
                        category: 1,
                        name: wow_dbc::LocalizedString::default(),
                        icon_path: String::new(),
                    }],
                };
            });
            fixture.map().sim.loot_state =
                crate::world::loot_state::LootState::new(std::sync::Arc::new(store()));
            let hunter = fixture.spawn_player(|player| {
                player.level = 40;
                player.spells.push(FEED_PET_SPELL);
                for (counter, entry) in [(800_u32, WOLF_MEAT), (801, QUAIL), (802, CLOTH)] {
                    let mut item = entities::OwnedItem::test_dummy(counter);
                    item.entry = entry;
                    item.bag = crate::inventory::BUILTIN_BAG;
                    item.slot =
                        crate::inventory::BACKPACK_START + u8::try_from(counter % 8).unwrap_or(0);
                    player.items.push(item);
                }
            });
            let wolf = fixture.spawn_creature(|creature| {
                creature.level = 40;
                creature.family = WOLF_FAMILY;
            });
            if tamed {
                let now = tokio::time::Instant::now();
                fixture.map().sim.controlled.insert(
                    wolf,
                    pets::Controlled {
                        owner: hunter,
                        command: pets::COMMAND_FOLLOW,
                        react: pets::REACT_DEFENSIVE,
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
                        mode_flags: pets::mode::DEFAULT,
                        name_timestamp: 0,
                        aspect: pets::Aspect::HunterPet(pets::HunterPet {
                            pet_number: 1,
                            name: "Wolf".to_owned(),
                            level: 40,
                            experience: 0,
                            loyalty_level: 1,
                            loyalty_points: 0,
                            xp_for_next_loyalty: 0,
                            training_points: 0,
                            happiness: 0,
                            created_by_spell: 0,
                            renamed: false,
                            focus: 0,
                        }),
                    },
                );
            }
            let _ = fixture.drain_packets(hunter);
            (fixture, hunter, wolf)
        };
        let refusal = |fixture: &mut TestMap, hunter, food: Option<u32>| -> Option<u8> {
            let item = food.map(|counter| ObjectGuid::from_high_counter(HighGuid::Item, counter));
            let _ = begin_cast(
                fixture.map(),
                hunter,
                FEED_PET_SPELL,
                None,
                None,
                item,
                None,
            );
            fixture
                .drain_packets(hunter)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT
                            && body.get(4) == Some(&2) =>
                    {
                        body.get(REASON_OFFSET).copied()
                    }
                    _ => None,
                })
        };

        // No item target at all — `!m_targets.getItemTarget()` → BAD_TARGETS (0x0a).
        let (mut fixture, hunter, _) = arrange(true);
        assert_eq!(refusal(&mut fixture, hunter, None), Some(0x0a));
        // An item guid that names nothing in the bags is the same refusal.
        assert_eq!(refusal(&mut fixture, hunter, Some(999)), Some(0x0a));

        // No pet — SPELL_FAILED_NO_PET (0x4c). (`wolf` is spawned but never registered.)
        let (mut fixture, hunter, _) = arrange(false);
        assert_eq!(refusal(&mut fixture, hunter, Some(800)), Some(0x4c));

        // The wrong food — `Pet::HaveInDiet` → SPELL_FAILED_WRONG_PET_FOOD (0x7d).
        let (mut fixture, hunter, _) = arrange(true);
        assert_eq!(refusal(&mut fixture, hunter, Some(802)), Some(0x7d));

        // Food 35 levels under the pet — `GetCurrentFoodBenefitLevel == 0` → FOOD_LOWLEVEL (0x1f).
        assert_eq!(refusal(&mut fixture, hunter, Some(800)), Some(0x1f));

        // In-diet, in-level food passes every arm of the switch.
        assert_ne!(
            refusal(&mut fixture, hunter, Some(801)),
            Some(0x1f),
            "a level-55 quail feeds a level-40 wolf"
        );

        // A pet in combat — SPELL_FAILED_AFFECTING_COMBAT (0x00).
        let (mut fixture, hunter, wolf) = arrange(true);
        let now = tokio::time::Instant::now();
        fixture.map().sim.melee.state.insert(
            wolf,
            crate::world::melee_state::CombatState {
                target: hunter,
                next_swing_at: now,
                leash: None,
                fleeing_until: None,
                flee_help: None,
                hold_range: None,
                next_offhand_at: None,
                entered_at: now,
            },
        );
        assert_eq!(refusal(&mut fixture, hunter, Some(801)), Some(0x00));
        assert!(matches!(
            fixture.map().sim.map.get(wolf),
            Some(Entity::Creature(_))
        ));
    }

    /// The mount cast's own `CheckCast` gates. All six were absent: the port had only the inverse
    /// "no normal cast while mounted" rule, so a player could mount while swimming, on a boat, in
    /// a dungeon, on GM Island, in bear form, and could ride the four regular AQ40 mounts anywhere
    /// in the world.
    ///
    /// Reason bytes checked BY NUMBER against `wow_world_base`'s `CastFailureReason`:
    /// `ONLY_ABOVEWATER` 0x50, `NO_MOUNTS_ALLOWED` 0x4b, `NOT_HERE` 0x35, `NOT_SHAPESHIFT` 0x3d.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` `SPELL_AURA_MOUNTED`
    /// (:5757-5807)
    #[tokio::test]
    async fn the_mount_cast_is_refused_in_water_on_a_transport_and_in_a_disallowed_form() {
        /// A plain ground mount: `SPELL_AURA_MOUNTED` on slot 0.
        const MOUNT: u32 = 458;
        /// One of the four regular AQ40 mounts — usable ONLY on map 531.
        const AQ40_REGULAR_MOUNT: u32 = 25_953;
        /// `SMSG_CAST_RESULT` fail-reason byte offsets: spell (4) + status (1), then the reason.
        const REASON_OFFSET: usize = 5;

        let mount_spell = |id: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            // `IsAuraApplyEffect`: the aura name only counts on an APPLY_AURA effect slot.
            spell.effect = [6, 0, 0];
            spell.apply_aura = [crate::auras::AURA_MOUNTED, 0, 0];
            spell
        };
        let spells = [mount_spell(MOUNT), mount_spell(AQ40_REGULAR_MOUNT)];
        // The reason byte of the last cast-result the caster was sent, or `None` if the cast was
        // admitted past the gate chain (a success answers status 0, not 2).
        let refusal = |fixture: &mut TestMap, caster, spell_id| -> Option<u8> {
            let _ = begin_cast(fixture.map(), caster, spell_id, None, None, None, None);
            fixture
                .drain_packets(caster)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT
                            && body.get(4) == Some(&2) =>
                    {
                        body.get(REASON_OFFSET).copied()
                    }
                    _ => None,
                })
        };
        let arrange = |shape: fn(&mut TestMap, ObjectGuid)| {
            let mut fixture = TestMap::new().with_spells(spells.clone());
            let rider = fixture.spawn_player(|player| {
                player.spells.push(MOUNT);
                player.spells.push(AQ40_REGULAR_MOUNT);
            });
            shape(&mut fixture, rider);
            let _ = fixture.drain_packets(rider);
            (fixture, rider)
        };

        // Swimming: IN_WATER *and* HIGH_LIQUID, per the player arm of the gate.
        let (mut fixture, rider) = arrange(|fixture, rider| {
            if let Some(crate::entities::Entity::Player(player)) =
                fixture.map().sim.map.get_mut(rider)
            {
                player.environment.apply_liquid_status(
                    Some(terrain::LiquidStatus {
                        kind: terrain::LIQUID_WATER,
                        surface: 10.0,
                        ground: 0.0,
                        state: terrain::LiquidState::Under,
                        entry: 0,
                    }),
                    crate::environment::DEFAULT_COLLISION_HEIGHT,
                );
            }
        });
        assert_eq!(
            refusal(&mut fixture, rider, MOUNT),
            Some(0x50),
            "swimming refuses the mount with ONLY_ABOVEWATER"
        );

        // On a transport deck.
        let (mut fixture, rider) = arrange(|fixture, rider| {
            if let Some(crate::entities::Entity::Player(player)) =
                fixture.map().sim.map.get_mut(rider)
            {
                player.aboard = Some((176_231, 0.0, 0.0, 0.0, 0.0));
            }
        });
        assert_eq!(
            refusal(&mut fixture, rider, MOUNT),
            Some(0x4b),
            "a transport deck refuses the mount with NO_MOUNTS_ALLOWED"
        );

        // A regular AQ40 mount anywhere but map 531.
        let (mut fixture, rider) = arrange(|_, _| {});
        assert_eq!(
            refusal(&mut fixture, rider, AQ40_REGULAR_MOUNT),
            Some(0x35),
            "a regular AQ40 mount off map 531 is NOT_HERE"
        );

        // A disallowed shapeshift form (cat, 1). The warrior stances and stealth are tolerated.
        let (mut fixture, rider) = arrange(|fixture, rider| {
            if let Some(crate::entities::Entity::Player(player)) =
                fixture.map().sim.map.get_mut(rider)
            {
                player.shapeshift_form = 1;
            }
        });
        assert_eq!(
            refusal(&mut fixture, rider, MOUNT),
            Some(0x3d),
            "a disallowed form refuses the mount with NOT_SHAPESHIFT"
        );
        let (mut fixture, rider) = arrange(|fixture, rider| {
            if let Some(crate::entities::Entity::Player(player)) =
                fixture.map().sim.map.get_mut(rider)
            {
                player.shapeshift_form = 0x11; // FORM_BATTLESTANCE
            }
        });
        assert_ne!(
            refusal(&mut fixture, rider, MOUNT),
            Some(0x3d),
            "a warrior stance is explicitly tolerated"
        );
    }

    /// The map arm of the mount gate, isolated: only a dungeon consults
    /// `instance_template.mountallowed`, and an AQ40 mount inside AQ40 skips the check entirely —
    /// which is exactly what lets those four mounts work in a raid where nothing else may be
    /// ridden. (Driving this through `begin_cast` would need a `Map.dbc` row the harness cannot
    /// build, so the decision is pinned directly and its two inputs — `MapState::map_is_dungeon`
    /// and `MapData::mount_allowed` — are read at the one call site above.)
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5793-5799) over
    /// classic/src/game/Maps/Map.cpp `Map::IsMountAllowed` (:3102-3111)
    #[test]
    fn only_a_dungeon_consults_mountallowed_and_aq40_mounts_bypass_it() {
        // A continent never refuses, whatever the (absent) template row says.
        assert!(!super::map_refuses_mount(false, false, false));
        assert!(!super::map_refuses_mount(false, true, false));
        // A dungeon defers to the template.
        assert!(super::map_refuses_mount(true, false, false));
        assert!(!super::map_refuses_mount(true, true, false));
        // An AQ40 mount inside AQ40 is exempt even though AQ40 is a raid with mountallowed 0.
        assert!(!super::map_refuses_mount(true, false, true));
    }

    /// The form/stance gate on the real cast path. It was absent entirely — the `Stances` and
    /// `StancesNot` columns were never even selected — so every druid form ability and every
    /// warrior stance ability was server-side castable out of form, from the spellbook, by any
    /// client that asked.
    ///
    /// Driven through `begin_cast` with the LIVE 1.12 spell rows (`select id, stances, attributes
    /// from vanilla.spell_template`): Maul r1 (6807) `stances = 144` = bear (5) | dire bear (8),
    /// Overpower r1 (7384) `stances = 0x1_0000` = battle stance (17). The forms are seeded with
    /// their real `SpellShapeshiftForm.dbc` `flags1` — `0x50` for bear (a true shapeshift) and
    /// `0x7` for the stances (bit 0 set: they act as the normal form) — because `Dbc::empty` has no
    /// form rows and every shifted case would otherwise take the unknown-form escape hatch and
    /// admit the cast, making the assertions vacuous.
    ///
    /// The reason byte is checked BY NUMBER against `wow_world_base`'s `CastFailureReason`:
    /// `ONLY_SHAPESHIFT` is 0x56, matching upstream's `SPELL_FAILED_ONLY_SHAPESHIFT`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4724-4730) over
    /// classic/src/game/Spells/SpellMgr.cpp `GetErrorAtShapeshiftedCast` (:389-433)
    #[tokio::test]
    async fn a_form_ability_is_castable_only_in_the_form_its_stances_mask_names() {
        /// Maul rank 1 — bear and dire bear only.
        const MAUL: u32 = 6807;
        /// Overpower rank 1 — battle stance only.
        const OVERPOWER: u32 = 7384;
        /// `SMSG_CAST_RESULT` fail-reason byte offsets: spell (4) + status (1), then the reason.
        const REASON_OFFSET: usize = 5;
        /// `SPELL_FAILED_ONLY_SHAPESHIFT`.
        const ONLY_SHAPESHIFT: u8 = 0x56;
        /// `ShapeshiftForm` values, with the real `SpellShapeshiftForm.dbc` `flags1` beside them.
        const FORM_CAT: (u8, i32) = (1, 0x70);
        const FORM_BEAR: (u8, i32) = (5, 0x50);
        const FORM_BATTLESTANCE: (u8, i32) = (17, 0x7);
        const FORM_DEFENSIVESTANCE: (u8, i32) = (18, 0x7);

        let form_ability = |id: u32, stances: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.stances = stances;
            spell
        };
        let spells = [
            form_ability(MAUL, 144),
            form_ability(OVERPOWER, 0x0001_0000),
        ];
        // The reason byte of the last cast-result the caster was sent, or `None` when the cast got
        // past the gate chain (a success answers status 0, not 2).
        let refusal = |fixture: &mut TestMap, caster, spell_id| -> Option<u8> {
            let _ = begin_cast(fixture.map(), caster, spell_id, None, None, None, None);
            fixture
                .drain_packets(caster)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT
                            && body.get(4) == Some(&2) =>
                    {
                        body.get(REASON_OFFSET).copied()
                    }
                    _ => None,
                })
        };
        let arrange = |form: u8| {
            let mut fixture = TestMap::new().with_spells(spells.clone()).with_dbc(|dbc| {
                for (id, flags) in [FORM_CAT, FORM_BEAR, FORM_BATTLESTANCE, FORM_DEFENSIVESTANCE] {
                    dbc.push_spell_shapeshift_form(id, flags);
                }
            });
            let caster = fixture.spawn_player(move |player| {
                player.spells.push(MAUL);
                player.spells.push(OVERPOWER);
                player.shapeshift_form = form;
            });
            let _ = fixture.drain_packets(caster);
            (fixture, caster)
        };

        // A druid out of form, and in the WRONG form, cannot Maul.
        for form in [0, FORM_CAT.0, FORM_BATTLESTANCE.0] {
            let (mut fixture, druid) = arrange(form);
            assert_eq!(
                refusal(&mut fixture, druid, MAUL),
                Some(ONLY_SHAPESHIFT),
                "Maul in form {form} must be refused with ONLY_SHAPESHIFT"
            );
        }
        // In bear form it goes through.
        let (mut fixture, druid) = arrange(FORM_BEAR.0);
        assert_ne!(
            refusal(&mut fixture, druid, MAUL),
            Some(ONLY_SHAPESHIFT),
            "Maul in bear form must not be refused for the form"
        );

        // A warrior in the wrong stance cannot Overpower; in battle stance he can.
        let (mut fixture, warrior) = arrange(FORM_DEFENSIVESTANCE.0);
        assert_eq!(
            refusal(&mut fixture, warrior, OVERPOWER),
            Some(ONLY_SHAPESHIFT),
            "Overpower in defensive stance must be refused with ONLY_SHAPESHIFT"
        );
        let (mut fixture, warrior) = arrange(FORM_BATTLESTANCE.0);
        assert_ne!(
            refusal(&mut fixture, warrior, OVERPOWER),
            Some(ONLY_SHAPESHIFT),
            "Overpower in battle stance must not be refused for the form"
        );
    }

    /// The stealth gate that shares the form gate's `strict && !m_IsTriggeredSpell` block, and was
    /// absent with it: Ambush, Garrote, Cheap Shot, Sap, Pounce and Ravage — 34 rows carrying
    /// `SPELL_ATTR_ONLY_STEALTHED` — were castable in the open. Ambush rank 1 (8676) is the live
    /// row driven here; its `attributes & 0x2_0000` is set.
    ///
    /// `ONLY_STEALTHED` is 0x57 by number, and is NOT produced by `GetErrorAtShapeshiftedCast` —
    /// it is the sibling check three lines below it.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4731-4732)
    #[tokio::test]
    async fn a_stealth_only_ability_is_refused_without_a_stealth_aura() {
        /// Ambush rank 1.
        const AMBUSH: u32 = 8676;
        /// The Stealth aura the rogue is holding when the ability is admitted.
        const STEALTH: u32 = 1784;
        const REASON_OFFSET: usize = 5;
        /// `SPELL_FAILED_ONLY_STEALTHED`.
        const ONLY_STEALTHED: u8 = 0x57;

        let mut ambush = SpellTemplate::test_zeroed();
        ambush.id = AMBUSH;
        ambush.attributes = spells::SPELL_ATTR_ONLY_STEALTHED;
        let mut stealth = SpellTemplate::test_zeroed();
        stealth.id = STEALTH;
        // `IsAuraApplyEffect`: the aura name only counts on an APPLY_AURA effect slot.
        stealth.effect = [6, 0, 0];
        stealth.apply_aura = [crate::auras::AURA_MOD_STEALTH, 0, 0];

        let arrange = |stealthed: bool| {
            let mut fixture = TestMap::new().with_spells([ambush.clone(), stealth.clone()]);
            let rogue = fixture.spawn_player(|player| {
                player.spells.push(AMBUSH);
                player.spells.push(STEALTH);
            });
            if stealthed {
                let _ = begin_cast(fixture.map(), rogue, STEALTH, None, None, None, None);
            }
            let _ = fixture.drain_packets(rogue);
            (fixture, rogue)
        };
        let refusal = |fixture: &mut TestMap, caster| -> Option<u8> {
            let _ = begin_cast(fixture.map(), caster, AMBUSH, None, None, None, None);
            fixture
                .drain_packets(caster)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT
                            && body.get(4) == Some(&2) =>
                    {
                        body.get(REASON_OFFSET).copied()
                    }
                    _ => None,
                })
        };

        let (mut fixture, rogue) = arrange(false);
        assert_eq!(
            refusal(&mut fixture, rogue),
            Some(ONLY_STEALTHED),
            "Ambush out of stealth must be refused with ONLY_STEALTHED"
        );
        let (mut fixture, rogue) = arrange(true);
        assert_ne!(
            refusal(&mut fixture, rogue),
            Some(ONLY_STEALTHED),
            "Ambush with a SPELL_AURA_MOD_STEALTH aura must not be refused for stealth"
        );
    }

    /// The override-class-script cast locks — the "Loatheb Corrupted Mind and Nefarian class
    /// calls" family switch. A healer-class caster carrying override script 4327 (Corrupted Mind)
    /// gets `SPELL_FAILED_FIZZLE` (0x1d) on any heal / periodic-heal / dispel cast; a druid
    /// carrying 3655 and a warrior carrying 3654 get `SPELL_FAILED_TARGET_AURASTATE` (0x67) on a
    /// shapeshift cast; and a spell of an unaffected family sails through the whole switch.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4764-4798)
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "one fixture book, then one act/assert pair per family arm of the switch"
    )]
    async fn override_class_scripts_lock_heals_dispels_and_shapeshifts() {
        const REASON_OFFSET: usize = 5;
        /// `SPELL_FAILED_FIZZLE`.
        const FIZZLE: u8 = 0x1d;
        /// `SPELL_FAILED_TARGET_AURASTATE`.
        const TARGET_AURASTATE: u8 = 0x67;
        /// `SPELL_AURA_OVERRIDE_CLASS_SCRIPTS`.
        const OVERRIDE_CLASS_SCRIPTS: u32 = 112;
        /// `SPELL_AURA_MOD_SHAPESHIFT` / `SPELL_AURA_PERIODIC_HEAL`.
        const MOD_SHAPESHIFT: u32 = 36;
        const PERIODIC_HEAL: u32 = 8;
        // Stand-ins keyed to the live shapes: Healing Wave 331 (shaman direct heal), Renew 139
        // (priest periodic heal), Purge 370 (shaman dispel), Bear Form 5487 (druid shapeshift),
        // Battle Stance 2457 (warrior shapeshift), and a generic-family heal as the control.
        const HEALING_WAVE: u32 = 331;
        const RENEW: u32 = 139;
        /// Flash Heal 2061 — a priest DIRECT heal, so the priest arm is pinned on both a
        /// `SPELL_EFFECT_HEAL` and a periodic one.
        const FLASH_HEAL: u32 = 2061;
        const PURGE: u32 = 370;
        const BEAR_FORM: u32 = 5487;
        const BATTLE_STANCE: u32 = 2457;
        const GENERIC_HEAL: u32 = 11_642;
        // One aura carrier per script id, mirroring Loatheb's 29201-cast lockouts and Nefarian's
        // class calls. The misc value IS the script id.
        const CORRUPTED_MIND: u32 = 29_181;
        const DRUID_CALL: u32 = 23_398;
        const WARRIOR_CALL: u32 = 23_397;

        let class_spell = |id: u32, family: u32, effect: i32, aura: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.family_name = family;
            spell.effect = [effect, 0, 0];
            spell.apply_aura = [aura, 0, 0];
            spell
        };
        let lock_aura = |id: u32, script: i32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [6, 0, 0];
            spell.apply_aura = [OVERRIDE_CLASS_SCRIPTS, 0, 0];
            spell.misc_value = [script, 0, 0];
            spell
        };
        let book = [
            class_spell(HEALING_WAVE, spells::SPELLFAMILY_SHAMAN, 10, 0),
            class_spell(RENEW, spells::SPELLFAMILY_PRIEST, 6, PERIODIC_HEAL),
            class_spell(FLASH_HEAL, spells::SPELLFAMILY_PRIEST, 10, 0),
            class_spell(PURGE, spells::SPELLFAMILY_SHAMAN, 38, 0),
            class_spell(BEAR_FORM, spells::SPELLFAMILY_DRUID, 6, MOD_SHAPESHIFT),
            class_spell(
                BATTLE_STANCE,
                spells::SPELLFAMILY_WARRIOR,
                6,
                MOD_SHAPESHIFT,
            ),
            class_spell(GENERIC_HEAL, 0, 10, 0),
            lock_aura(CORRUPTED_MIND, 4327),
            lock_aura(DRUID_CALL, 3655),
            lock_aura(WARRIOR_CALL, 3654),
        ];
        let arrange = |lock: Option<u32>| {
            let mut fixture = TestMap::new().with_spells(book.clone());
            let caster = fixture.spawn_player(|player| {
                for spell in [
                    HEALING_WAVE,
                    RENEW,
                    FLASH_HEAL,
                    PURGE,
                    BEAR_FORM,
                    BATTLE_STANCE,
                    GENERIC_HEAL,
                ] {
                    player.spells.push(spell);
                }
            });
            if let Some(lock) = lock {
                let template = book
                    .iter()
                    .find(|spell| spell.id == lock)
                    .expect("the lock aura is in the fixture book")
                    .clone();
                fixture.map().sim.aura.book.apply_passive(
                    caster,
                    &template,
                    [(OVERRIDE_CLASS_SCRIPTS, 0), (0, 0), (0, 0)],
                    std::time::Instant::now(),
                    None,
                    None,
                );
            }
            let _ = fixture.drain_packets(caster);
            (fixture, caster)
        };
        let refusal = |fixture: &mut TestMap, caster, spell_id| -> Option<u8> {
            let _ = begin_cast(fixture.map(), caster, spell_id, None, None, None, None);
            fixture
                .drain_packets(caster)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT
                            && body.get(4) == Some(&2) =>
                    {
                        body.get(REASON_OFFSET).copied()
                    }
                    _ => None,
                })
        };

        // Corrupted Mind fizzles the shaman heal, the priest HoT and the shaman dispel…
        let (mut fixture, caster) = arrange(Some(CORRUPTED_MIND));
        for locked in [HEALING_WAVE, RENEW, FLASH_HEAL, PURGE] {
            assert_eq!(
                refusal(&mut fixture, caster, locked),
                Some(FIZZLE),
                "spell {locked} under Corrupted Mind must FIZZLE"
            );
        }
        // …but not a heal outside the four class families, and not the shapeshifts.
        assert_ne!(refusal(&mut fixture, caster, GENERIC_HEAL), Some(FIZZLE));
        assert_ne!(
            refusal(&mut fixture, caster, BEAR_FORM),
            Some(TARGET_AURASTATE),
            "Corrupted Mind is not the shapeshift lock"
        );

        // Nefarian's druid call blocks the shapeshift; his warrior call the stance.
        let (mut fixture, caster) = arrange(Some(DRUID_CALL));
        assert_eq!(
            refusal(&mut fixture, caster, BEAR_FORM),
            Some(TARGET_AURASTATE)
        );
        let (mut fixture, caster) = arrange(Some(WARRIOR_CALL));
        assert_eq!(
            refusal(&mut fixture, caster, BATTLE_STANCE),
            Some(TARGET_AURASTATE)
        );
        // The warrior call does NOT touch the druid form (family switch, not a blanket).
        assert_ne!(
            refusal(&mut fixture, caster, BEAR_FORM),
            Some(TARGET_AURASTATE)
        );

        // With no lock aura at all, every one of them clears the gate.
        let (mut fixture, caster) = arrange(None);
        for spell in [
            HEALING_WAVE,
            RENEW,
            FLASH_HEAL,
            PURGE,
            BEAR_FORM,
            BATTLE_STANCE,
        ] {
            let reason = refusal(&mut fixture, caster, spell);
            assert_ne!(reason, Some(FIZZLE), "spell {spell} unlocked");
            assert_ne!(reason, Some(TARGET_AURASTATE), "spell {spell} unlocked");
        }
    }

    /// Re-shielding a target that still carries Weakened Soul is refused BEFORE the cast commits:
    /// Power Word: Shield is a positive spell and 6788's mechanic-19 immunity makes its target
    /// immune to it, which upstream answers with `SPELL_FAILED_TARGET_AURASTATE`. The mana and the
    /// global cooldown stay unspent and — the part that mattered in play — the existing Weakened
    /// Soul is NOT refreshed, so a priest who keeps trying cannot lock his own target out of
    /// shields indefinitely.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4925-4927)
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "two live-shaped templates, the aura application, then one assertion per unspent resource"
    )]
    async fn re_shielding_a_weakened_soul_target_is_refused_before_the_cast_commits() {
        const REASON_OFFSET: usize = 5;
        /// `SPELL_FAILED_TARGET_AURASTATE`.
        const TARGET_AURASTATE: u8 = 0x67;
        /// Power Word: Shield rank 1.
        const POWER_WORD_SHIELD: u32 = 17;
        /// Weakened Soul.
        const WEAKENED_SOUL: u32 = 6788;
        /// `MECHANIC_SHIELD` — the mechanic PWS carries and 6788 grants immunity to.
        const MECHANIC_SHIELD: u32 = 19;
        /// `SPELL_AURA_SCHOOL_ABSORB` / `SPELL_AURA_MECHANIC_IMMUNITY`.
        const SCHOOL_ABSORB: u32 = 69;
        const MECHANIC_IMMUNITY: u32 = 77;
        /// The live `manacost` of rank 1.
        const MANA_COST: u32 = 45;

        // Both shaped like the live rows.
        let mut shield = SpellTemplate::test_zeroed();
        shield.id = POWER_WORD_SHIELD;
        shield.family_name = spells::SPELLFAMILY_PRIEST;
        shield.family_flags = 0x1;
        shield.mechanic = MECHANIC_SHIELD;
        shield.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        shield.apply_aura = [SCHOOL_ABSORB, 0, 0];
        shield.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
        shield.mana_cost = MANA_COST;
        let mut weakened = SpellTemplate::test_zeroed();
        weakened.id = WEAKENED_SOUL;
        weakened.family_name = spells::SPELLFAMILY_PRIEST;
        weakened.mechanic = MECHANIC_SHIELD;
        weakened.effect = [6, 0, 0];
        weakened.apply_aura = [MECHANIC_IMMUNITY, 0, 0];
        weakened.misc_value = [
            i32::try_from(MECHANIC_SHIELD).expect("MECHANIC_SHIELD fits an i32"),
            0,
            0,
        ];

        let mut fixture = TestMap::new().with_spells([shield.clone(), weakened.clone()]);
        let priest = fixture.spawn_player(|player| {
            player.spells.push(POWER_WORD_SHIELD);
            player.power = 1_000;
        });
        let friend = fixture.spawn_player(|_| {});
        fixture.map().sim.aura.book.apply(
            &crate::auras::Application {
                effect_mask: crate::spells::ALL_EFFECTS,
                target: friend,
                caster: priest,
                spell: &weakened,
                positive: false,
                duration_ms: 15_000,
                rolled: [(MECHANIC_IMMUNITY, MECHANIC_SHIELD), (0, 0), (0, 0)],
                caster_level: 60,
                stacks_across_casters: false,
                cast_item: None,
                triggered_by: None,
                diminish_group: spells::DiminishingGroup::None,
            },
            std::time::Instant::now(),
        );
        let applied_at = fixture
            .map()
            .sim
            .aura
            .book
            .of(friend)
            .iter()
            .find(|aura| aura.spell == WEAKENED_SOUL)
            .map(|aura| aura.expires_at);
        let _ = fixture.drain_packets(priest);

        // Act — the priest tries to re-shield.
        let _ = begin_cast(
            fixture.map(),
            priest,
            POWER_WORD_SHIELD,
            Some(friend),
            None,
            None,
            None,
        );

        // Assert — refused by number, with nothing spent and 6788 untouched.
        let reason = fixture
            .drain_packets(priest)
            .iter()
            .rev()
            .find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2) =>
                {
                    body.get(REASON_OFFSET).copied()
                }
                _ => None,
            });
        assert_eq!(
            reason,
            Some(TARGET_AURASTATE),
            "a positive spell whose target is immune fails TARGET_AURASTATE"
        );
        assert_eq!(
            match fixture.map().sim.map.get(priest) {
                Some(crate::entities::Entity::Player(player)) => player.power,
                _ => 0,
            },
            1_000,
            "a denied cast spends no mana"
        );
        assert!(
            !fixture
                .map()
                .sim
                .cooldown_state
                .gcd_ready
                .contains_key(&priest),
            "a denied cast starts no global cooldown"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .aura
                .book
                .of(friend)
                .iter()
                .find(|aura| aura.spell == WEAKENED_SOUL)
                .map(|aura| aura.expires_at),
            applied_at,
            "Weakened Soul must NOT be refreshed by the refused attempt"
        );
    }

    /// Shred may only be cast at a target's back, and Backstab reaches the same refusal through
    /// the server-side attribute word — while Pounce, which carries Shred's very attribute pair,
    /// stays castable from the front.
    ///
    /// The rear arrangement puts the rogue/druid BEHIND the victim and turned toward it, because
    /// `IsFacingTargetsBack` is two-sided; the "behind but looking away" case is asserted too, so
    /// the second conjunct is not decorative.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4929-4939) over
    /// classic/src/game/Entities/Object.cpp `WorldObject::IsFacingTargetsBack` (:1530)
    #[tokio::test]
    async fn shred_and_backstab_are_refused_unless_the_caster_is_behind_the_target() {
        use crate::spells::CastFailure as Reason;
        /// The reason byte's offset in `SMSG_CAST_RESULT`.
        const REASON_OFFSET: usize = 5;
        const SHRED: u32 = 5221;
        const POUNCE: u32 = 9005;
        const BACKSTAB: u32 = 53;
        /// Pounce's `SpellFamilyFlags` bit. upstream: `uint64(0x0000000000020000)`.
        const POUNCE_FLAG: u64 = 0x0002_0000;

        // Arrange: three melee strikes shaped like the live rows. Shred and Pounce carry the same
        // attribute pair; Backstab carries only the serverside bit.
        let strike = |id: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [2, 0, 0]; // SPELL_EFFECT_SCHOOL_DAMAGE
            spell.base_points = [9, 0, 0];
            spell.base_dice = [1, 0, 0];
            spell.die_sides = [1, 0, 0];
            spell
        };
        let mut shred = strike(SHRED);
        shred.family_name = spells::SPELLFAMILY_DRUID;
        shred.attributes_ex = 0x0000_0200; // INITIATES_COMBAT_ENABLES_AUTO_ATTACK
        shred.attributes_ex2 = 0x0010_0000; // INITIATE_COMBAT_POST_CAST
        let mut pounce = shred.clone();
        pounce.id = POUNCE;
        pounce.family_flags = POUNCE_FLAG;
        let mut backstab = strike(BACKSTAB);
        backstab.family_name = spells::SPELLFAMILY_ROGUE;
        backstab.attributes_serverside = spells::SPELL_ATTR_SS_FACING_BACK;

        let mut fixture = TestMap::new().with_spells([shred, pounce, backstab]);
        // The victim faces +x; the caster is placed relative to it per arrangement.
        let victim = fixture.spawn_creature(|creature| {
            creature.max_health = 1000;
            creature.health = 1000;
            creature.position.orientation = 0.0;
        });
        let caster = fixture.spawn_player(|player| {
            for spell in [SHRED, POUNCE, BACKSTAB] {
                player.spells.push(spell);
            }
        });
        let place = |fixture: &mut TestMap, x: f32, orientation: f32| {
            if let Some(crate::entities::Entity::Player(player)) =
                fixture.map().sim.map.get_mut(caster)
            {
                player.position.x = x;
                player.position.orientation = orientation;
            }
            let _ = fixture.drain_packets(caster);
        };
        let refusal = |fixture: &mut TestMap, spell_id| -> Option<u8> {
            let _ = begin_cast(
                fixture.map(),
                caster,
                spell_id,
                Some(victim),
                None,
                None,
                None,
            );
            fixture
                .drain_packets(caster)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT
                            && body.get(4) == Some(&2) =>
                    {
                        body.get(REASON_OFFSET).copied()
                    }
                    _ => None,
                })
        };

        // In front of the victim (at +x, looking back at it): Shred and Backstab are refused…
        place(&mut fixture, 2.0, std::f32::consts::PI);
        for gated in [SHRED, BACKSTAB] {
            assert_eq!(
                refusal(&mut fixture, gated),
                Some(Reason::NOT_BEHIND.get()),
                "spell {gated} cast from the front must be SPELL_FAILED_NOT_BEHIND"
            );
        }
        // …while Pounce, carrying the same Ex-flags, is admitted.
        assert_ne!(
            refusal(&mut fixture, POUNCE),
            Some(Reason::NOT_BEHIND.get()),
            "Pounce lost its facing limitation in 2.0.1 but kept the flags"
        );

        // Behind the victim and turned toward it: both gated strikes are admitted.
        place(&mut fixture, -2.0, 0.0);
        for gated in [SHRED, BACKSTAB] {
            assert_ne!(
                refusal(&mut fixture, gated),
                Some(Reason::NOT_BEHIND.get()),
                "spell {gated} cast from behind is admitted"
            );
        }

        // Behind the victim but turned AWAY: `IsFacingTargetsBack` is two-sided, so still refused.
        place(&mut fixture, -2.0, std::f32::consts::PI);
        assert_eq!(
            refusal(&mut fixture, SHRED),
            Some(Reason::NOT_BEHIND.get()),
            "standing behind is not enough — the caster must face the target too"
        );
    }

    /// An `ONLY_OUTDOORS` cast (Travel Form, Aquatic Form, the mounts) is refused under a roof
    /// rather than landing and being stripped a moment later, and its `ONLY_INDOORS` mirror is
    /// refused out in the open. A map with no nav data answers neither question and admits both,
    /// which is the reference's behaviour with the `VMap` indoor check off.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4709-4720)
    #[tokio::test]
    async fn travel_form_is_refused_under_a_roof() {
        use crate::spells::CastFailure as Reason;
        /// The reason byte's offset in `SMSG_CAST_RESULT`.
        const REASON_OFFSET: usize = 5;
        const TRAVEL_FORM: u32 = 783;
        const INDOOR_ONLY: u32 = 4_242;

        // Arrange: Travel Form (ONLY_OUTDOORS) and an indoor-only counterpart.
        let form = |id: u32, attributes: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.attributes = attributes;
            spell.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
            spell.apply_aura = [36, 0, 0]; // SPELL_AURA_MOD_INCREASE_SPEED
            spell
        };
        let book = [
            form(TRAVEL_FORM, spells::SPELL_ATTR_ONLY_OUTDOORS),
            form(INDOOR_ONLY, spells::SPELL_ATTR_ONLY_INDOORS),
        ];
        // A floor slab under the origin, wide enough for the downward probe to hit.
        let floor: [[(f32, f32, f32); 3]; 2] = [
            [
                (-20.0, -20.0, -5.0),
                (20.0, -20.0, -5.0),
                (20.0, 20.0, -5.0),
            ],
            [
                (-20.0, -20.0, -5.0),
                (20.0, 20.0, -5.0),
                (-20.0, 20.0, -5.0),
            ],
        ];
        let refusal = |fixture: &mut TestMap, caster, spell_id| -> Option<u8> {
            let _ = begin_cast(fixture.map(), caster, spell_id, None, None, None, None);
            fixture
                .drain_packets(caster)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT
                            && body.get(4) == Some(&2) =>
                    {
                        body.get(REASON_OFFSET).copied()
                    }
                    _ => None,
                })
        };
        let arrange = |fixture: TestMap| {
            let mut fixture = fixture;
            let caster = fixture.spawn_player(|player| {
                player.spells.push(TRAVEL_FORM);
                player.spells.push(INDOOR_ONLY);
            });
            let _ = fixture.drain_packets(caster);
            (fixture, caster)
        };

        // Under an indoor roof: the outdoor-only form is refused, the indoor-only one admitted.
        let (mut fixture, caster) = arrange(
            TestMap::new()
                .with_spells(book.clone())
                .with_indoor_occluders(&floor),
        );
        assert_eq!(
            refusal(&mut fixture, caster, TRAVEL_FORM),
            Some(Reason::ONLY_OUTDOORS.get()),
            "Travel Form indoors is SPELL_FAILED_ONLY_OUTDOORS, not cast-then-stripped"
        );
        assert_ne!(
            refusal(&mut fixture, caster, INDOOR_ONLY),
            Some(Reason::ONLY_INDOORS.get()),
            "an indoor-only spell is fine indoors"
        );

        // On ordinary outdoor geometry the verdicts swap.
        let (mut fixture, caster) = arrange(
            TestMap::new()
                .with_spells(book.clone())
                .with_los_occluders(&floor),
        );
        assert_ne!(
            refusal(&mut fixture, caster, TRAVEL_FORM),
            Some(Reason::ONLY_OUTDOORS.get()),
            "Travel Form outdoors is admitted"
        );
        assert_eq!(
            refusal(&mut fixture, caster, INDOOR_ONLY),
            Some(Reason::ONLY_INDOORS.get()),
            "an indoor-only spell outdoors is SPELL_FAILED_ONLY_INDOORS"
        );

        // With no nav at all neither question can be answered, so both are admitted — the
        // fail-open the reference reaches by having the VMap indoor check disabled.
        let (mut fixture, caster) = arrange(TestMap::new().with_spells(book));
        assert_ne!(
            refusal(&mut fixture, caster, TRAVEL_FORM),
            Some(Reason::ONLY_OUTDOORS.get()),
            "no nav data must not refuse the cast"
        );
        assert_ne!(
            refusal(&mut fixture, caster, INDOOR_ONLY),
            Some(Reason::ONLY_INDOORS.get()),
            "no nav data must not refuse the cast"
        );
    }

    /// A template carrying only the implicit-target columns the fill-in reads.
    fn spell(a: [u32; 3], b: [u32; 3]) -> SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.implicit_target_a = a;
        spell.implicit_target_b = b;
        spell
    }

    fn player(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Player, counter)
    }

    fn creature(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Unit, counter)
    }

    /// Implicit targets are read by number, so a constant declared with the wrong value silently
    /// admits (or refuses) the wrong spells while a name search reports the feature handled.
    ///
    /// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget`
    #[test]
    fn the_unit_target_enumerators_match_the_upstream_enum() {
        // Arrange / Act / Assert — SpellTargetDefines.h:30/45/49/59/61/69/77/81.
        assert_eq!(TARGET_UNIT_ENEMY, 6, "TARGET_UNIT_ENEMY");
        assert_eq!(TARGET_UNIT_FRIEND, 21, "TARGET_UNIT_FRIEND");
        assert_eq!(TARGET_UNIT, 25, "TARGET_UNIT");
        assert_eq!(TARGET_UNIT_PARTY, 35, "TARGET_UNIT_PARTY");
        assert_eq!(
            TARGET_UNIT_FRIEND_AND_PARTY, 37,
            "TARGET_UNIT_FRIEND_AND_PARTY"
        );
        assert_eq!(
            TARGET_UNIT_FRIEND_CHAIN_HEAL, 45,
            "TARGET_UNIT_FRIEND_CHAIN_HEAL"
        );
        assert_eq!(
            TARGET_LOCATION_CASTER_TARGET_POSITION, 53,
            "TARGET_LOCATION_CASTER_TARGET_POSITION"
        );
        assert_eq!(TARGET_UNIT_RAID, 57, "TARGET_UNIT_RAID");
    }

    /// The client fills the unit slot itself when effect 0's target A is a unit target, so there is
    /// nothing for the server to substitute (Fireball, and every ordinary single-target nuke).
    #[test]
    fn a_spell_whose_first_effect_names_a_unit_needs_no_fill_in() {
        // Arrange / Act / Assert
        assert!(!has_missing_target_from_client(&spell(
            [TARGET_UNIT_ENEMY, 0, 0],
            [0; 3]
        )));
    }

    /// Arcane Missiles (5143-5145, 8416-8417, 10211-10212, 25345): effect 0 puts the channel aura
    /// on the caster, effect 1 needs the enemy. The client only reads effect 0's target A, so it
    /// sends a self-cast with no unit — the server has to fill one in.
    #[test]
    fn arcane_missiles_asks_the_server_to_fill_the_unit_target() {
        // Arrange / Act / Assert
        assert!(has_missing_target_from_client(&spell(
            [TARGET_UNIT_CASTER, TARGET_UNIT_ENEMY, 0],
            [0; 3]
        )));
    }

    /// A unit target in a target-B slot counts too (Worg Sentry 16527 / Smolderweb Protection
    /// 16530: target A caster, target B friend).
    #[test]
    fn a_unit_target_in_a_b_slot_also_asks_for_the_fill_in() {
        // Arrange / Act / Assert
        assert!(has_missing_target_from_client(&spell(
            [TARGET_UNIT_CASTER, 0, 0],
            [TARGET_UNIT_FRIEND, 0, 0]
        )));
    }

    /// A purely self-targeted spell (a self-buff) never wants the caster's selection.
    #[test]
    fn a_self_only_spell_needs_no_fill_in() {
        // Arrange / Act / Assert
        assert!(!has_missing_target_from_client(&spell(
            [TARGET_UNIT_CASTER, 0, 0],
            [0; 3]
        )));
    }

    /// The substituted unit is the caster's current target — `mover->GetTarget()`, which for a
    /// player is their `CMSG_SET_SELECTION` selection.
    #[test]
    fn the_missing_unit_target_comes_from_the_casters_selection() {
        // Arrange
        let missing = spell([TARGET_UNIT_CASTER, TARGET_UNIT_ENEMY, 0], [0; 3]);
        let selected = creature(7);

        // Act
        let target = client_cast_target(&missing, None, Some(selected));

        // Assert
        assert_eq!(target, Some(selected));
    }

    /// `SpellCastTargets::setUnitTarget(nullptr)` is a no-op: a caster with nothing selected leaves
    /// the cast exactly as the client sent it (and it fails its own target checks later).
    #[test]
    fn a_caster_with_nothing_selected_leaves_the_cast_untouched() {
        // Arrange
        let missing = spell([TARGET_UNIT_CASTER, TARGET_UNIT_ENEMY, 0], [0; 3]);

        // Act / Assert
        assert_eq!(client_cast_target(&missing, None, None), None);
    }

    /// A spell outside the set keeps the unit the client packed, even with something else selected.
    #[test]
    fn a_spell_outside_the_set_keeps_the_client_target() {
        // Arrange
        let ordinary = spell([TARGET_UNIT_ENEMY, 0, 0], [0; 3]);
        let named = creature(7);

        // Act / Assert
        assert_eq!(
            client_cast_target(&ordinary, Some(named), Some(creature(9))),
            Some(named)
        );
    }

    /// A cast that already names a unit keeps it: the client never packs one for this set, so the
    /// substitution only ever fills an empty slot (and an AI-driven cast through the same entry
    /// point keeps the unit its caller chose).
    #[test]
    fn an_explicitly_targeted_cast_keeps_the_named_unit() {
        // Arrange
        let missing = spell([TARGET_UNIT_CASTER, TARGET_UNIT_ENEMY, 0], [0; 3]);
        let named = creature(7);

        // Act / Assert
        assert_eq!(
            client_cast_target(&missing, Some(named), Some(player(9))),
            Some(named)
        );
    }

    // ---- Tame Beast (`Spell::CheckCast`'s `SPELL_EFFECT_TAMECREATURE` arm) ----
    //
    // Before this arm the port had NO tame gate at all: `tame_creature` ran the effect for any
    // caster on any creature. A mage could tame; a level 10 hunter could take a level 60 beast; a
    // murloc could become a pet; a hunter who already had one got a second. 597 of 9,787 creature
    // templates are tameable, so the other 9,190 — 47,808 live spawns — were all fair game.
    //
    // Each refusal is asserted by its `PetTameFailureReason` BYTE rather than merely "was
    // refused": the bytes are what put distinct red text on the client, and an arm returning the
    // wrong one would otherwise pass.

    /// `SPELL_EFFECT_TAMECREATURE`. upstream: classic/src/game/Spells/SpellEffectDefines.h (:81).
    const TAME_CREATURE: i32 = 55;
    /// The spell that CARRIES `SPELL_EFFECT_TAMECREATURE` in 1.12 — the only two rows in
    /// `spell_template` with that effect are 13481 and the unused 2650 "Tame Pet (TEST)". The
    /// hunter's button, spell 1515, is the five-second channel; it has no tame effect at all (its
    /// `Effect[0]` is `SPELL_EFFECT_THREAT`) and reaches the beast through this one.
    const TAME_BEAST: u32 = 13_481;
    /// Spell 1515, the channel the hunter actually presses — the spell that carries
    /// `SPELL_ATTR_EX2_NO_ACTIVE_PETS`.
    const TAME_BEAST_CHANNEL: u32 = 1515;
    const CLASS_HUNTER: u8 = 3;
    /// `CREATURE_TYPE_BEAST`.
    const BEAST: u8 = 1;
    /// `CreatureTypeFlags::TAMEABLE` — `0x1`, not the `CreatureStaticFlags` `0x10`.
    const TAMEABLE: u32 = 0x1;

    /// A map that knows Tame Beast, plus a level-40 hunter who has learned it. An un-learned cast
    /// is dropped silently before any gate, so a fixture that skipped the `spells.push` would
    /// assert against a cast that never reached `CheckCast` at all.
    fn tame_fixture() -> (TestMap, ObjectGuid) {
        let mut tame = SpellTemplate::test_zeroed();
        tame.id = TAME_BEAST;
        tame.effect = [TAME_CREATURE, 0, 0];
        let mut fixture = TestMap::new().with_spells([tame]);
        let hunter = fixture.spawn_player(|player| {
            player.class = CLASS_HUNTER;
            player.level = 40;
            player.spells.push(TAME_BEAST);
        });
        (fixture, hunter)
    }

    /// A tameable beast of the given level: real family, tameable flag.
    fn tameable_beast(fixture: &mut TestMap, level: u8) -> ObjectGuid {
        fixture.spawn_creature(|creature| {
            creature.entry = 1120;
            creature.level = level;
            creature.creature_type = BEAST;
            creature.family = 1; // Wolf
            creature.type_flags = TAMEABLE;
        })
    }

    /// The `SMSG_PET_TAME_FAILURE` reason byte the caster was sent, or `None` if the cast was
    /// admitted. A refusal must NOT also send a cast result — every tame gate but the first is
    /// `SPELL_FAILED_DONT_REPORT` — so this asserts the cast-result channel stayed silent too.
    fn tame_refusal(fixture: &mut TestMap, caster: ObjectGuid, target: ObjectGuid) -> Option<u8> {
        let _ = begin_cast(
            fixture.map(),
            caster,
            TAME_BEAST,
            Some(target),
            None,
            None,
            None,
        );
        let packets = fixture.drain_packets(caster);
        let failure = packets.iter().rev().find_map(|packet| match packet {
            crate::world::Outgoing::Packet { opcode, body }
                if *opcode == wire::SMSG_PET_TAME_FAILURE =>
            {
                body.first().copied()
            }
            _ => None,
        });
        if failure.is_some() {
            assert!(
                !packets.iter().any(|packet| matches!(
                    packet,
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2)
                )),
                "a tame refusal is SPELL_FAILED_DONT_REPORT — the tame-failure packet is the only \
                 error, and a cast-result error alongside it doubles the message"
            );
        }
        failure
    }

    /// The gates that read the TARGET: who may tame, how high, and what counts as tameable.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5338-5379) over
    /// classic/src/game/Entities/Creature.h `CreatureInfo::isTameable`
    #[tokio::test]
    async fn tame_beast_refuses_a_non_hunter_an_over_level_beast_and_an_untameable_one() {
        const CLASS_MAGE: u8 = 8;
        const PETTAME_NOTTAMEABLE: u8 = 4;
        const PETTAME_UNITSCANTTAME: u8 = 6;
        const PETTAME_TOOHIGHLEVEL: u8 = 9;

        let (mut fixture, hunter) = tame_fixture();
        let mage = fixture.spawn_player(|player| {
            player.class = CLASS_MAGE;
            player.level = 40;
            player.spells.push(TAME_BEAST);
        });

        // A non-hunter cannot tame at all, whatever the target.
        let target = tameable_beast(&mut fixture, 40);
        assert_eq!(
            tame_refusal(&mut fixture, mage, target),
            Some(PETTAME_UNITSCANTTAME),
            "only a hunter tames"
        );

        // A beast one level above the hunter.
        let too_high = tameable_beast(&mut fixture, 41);
        assert_eq!(
            tame_refusal(&mut fixture, hunter, too_high),
            Some(PETTAME_TOOHIGHLEVEL),
            "a beast one level over the hunter is refused"
        );

        // A flagged NON-beast, and a flagged beast with family 0 ("Mega Rabbit" 1757 is the live
        // example) — both NOTTAMEABLE, so the family clause is not redundant with the flag.
        let murloc = fixture.spawn_creature(|creature| {
            creature.entry = 456;
            creature.level = 10;
            creature.creature_type = 7; // humanoid
            creature.family = 0;
            creature.type_flags = TAMEABLE;
        });
        assert_eq!(
            tame_refusal(&mut fixture, hunter, murloc),
            Some(PETTAME_NOTTAMEABLE),
            "a flagged non-beast is still not tameable"
        );
        let familyless = fixture.spawn_creature(|creature| {
            creature.entry = 1757; // Mega Rabbit
            creature.level = 10;
            creature.creature_type = BEAST;
            creature.family = 0;
            creature.type_flags = TAMEABLE;
        });
        assert_eq!(
            tame_refusal(&mut fixture, hunter, familyless),
            Some(PETTAME_NOTTAMEABLE),
            "a flagged beast with family 0 has no diet and no CreatureFamily row"
        );

        // A legal target passes the whole chain.
        let legal = tameable_beast(&mut fixture, 39);
        assert_eq!(
            tame_refusal(&mut fixture, hunter, legal),
            None,
            "a level-39 tameable beast is admitted by a level-40 hunter"
        );
    }

    /// The gates that read who already commands whom: one pet at a time, and nobody else's minion.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5365-5387)
    #[tokio::test]
    async fn tame_beast_refuses_a_second_pet_and_a_creature_that_already_answers_to_someone() {
        const PETTAME_CREATUREALREADYOWNED: u8 = 3;
        const PETTAME_ANOTHERSUMMONACTIVE: u8 = 5;

        let (mut fixture, hunter) = tame_fixture();
        let pet = tameable_beast(&mut fixture, 39);
        let now = tokio::time::Instant::now();
        fixture.map().sim.controlled.insert(
            pet,
            pets::Controlled {
                owner: hunter,
                command: pets::COMMAND_FOLLOW,
                react: pets::REACT_DEFENSIVE,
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
                mode_flags: pets::mode::DEFAULT,
                name_timestamp: 0,
                aspect: pets::Aspect::HunterPet(pets::HunterPet {
                    pet_number: 1,
                    name: String::new(),
                    level: 39,
                    experience: 0,
                    loyalty_level: 1,
                    loyalty_points: 0,
                    xp_for_next_loyalty: 0,
                    training_points: 0,
                    happiness: pets::MAX_HAPPINESS,
                    created_by_spell: TAME_BEAST,
                    renamed: false,
                    focus: pets::POWER_FOCUS_DEFAULT,
                }),
            },
        );

        // An otherwise perfectly legal beast, refused only because the slot is taken.
        let second = tameable_beast(&mut fixture, 39);
        assert_eq!(
            tame_refusal(&mut fixture, hunter, second),
            Some(PETTAME_ANOTHERSUMMONACTIVE),
            "one pet at a time"
        );

        // A creature that already answers to someone, checked BEFORE the level gate — the pet is
        // level 39 against a level-40 hunter, so an ordering slip would show a different byte.
        assert_eq!(
            tame_refusal(&mut fixture, hunter, pet),
            Some(PETTAME_CREATUREALREADYOWNED),
            "another commander's minion cannot be tamed away"
        );
    }

    /// The reason byte of the last `SMSG_CAST_RESULT` failure the player was sent.
    fn last_cast_failure(fixture: &mut TestMap, player: ObjectGuid) -> Option<u8> {
        /// The reason byte's offset in `SMSG_CAST_RESULT`.
        const REASON_OFFSET: usize = 5;
        fixture
            .drain_packets(player)
            .iter()
            .rev()
            .find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2) =>
                {
                    body.get(REASON_OFFSET).copied()
                }
                _ => None,
            })
    }

    /// Pick Pocket on a creature with no pickpocket loot table is refused in `CheckCast` with
    /// `SPELL_FAILED_TARGET_NO_POCKETS` (0x72); a creature with pockets is admitted.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5609-5619)
    #[tokio::test]
    async fn pick_pocket_on_a_creature_with_no_pockets_is_refused_no_pockets() {
        /// Pick Pocket.
        const PICK_POCKET: u32 = 921;
        /// `SPELL_EFFECT_PICKPOCKET`.
        const PICKPOCKET: i32 = 71;
        const TARGET_NO_POCKETS: u8 = 0x72;

        let mut pick = SpellTemplate::test_zeroed();
        pick.id = PICK_POCKET;
        pick.effect = [PICKPOCKET, 0, 0];
        pick.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        let mut fixture = TestMap::new().with_spells([pick]);
        let rogue = fixture.spawn_player(|player| player.spells.push(PICK_POCKET));
        let beast = fixture.spawn_creature(|creature| creature.pickpocket_loot_id = 0);
        let humanoid = fixture.spawn_creature(|creature| creature.pickpocket_loot_id = 1);
        let _ = fixture.drain_packets(rogue);

        let _ = begin_cast(
            fixture.map(),
            rogue,
            PICK_POCKET,
            Some(beast),
            None,
            None,
            None,
        );
        assert_eq!(
            last_cast_failure(&mut fixture, rogue),
            Some(TARGET_NO_POCKETS),
            "a creature with no pickpocket loot answers 'No pockets to pick'"
        );
        let _ = begin_cast(
            fixture.map(),
            rogue,
            PICK_POCKET,
            Some(humanoid),
            None,
            None,
            None,
        );
        let failure = last_cast_failure(&mut fixture, rogue);
        assert_ne!(
            failure,
            Some(TARGET_NO_POCKETS),
            "a creature with pockets passes the pickpocket arm"
        );
    }

    /// Viper Sting (a single `SPELL_AURA_PERIODIC_MANA_LEECH` effect) on a target whose power is
    /// not mana has no effect left to apply, so `CheckCast` refuses it with
    /// `SPELL_FAILED_BAD_TARGETS`; on a mana user it is admitted. A spell with a second effect
    /// beside the leech is a partial application and still goes through.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5916-5928, :5174-5183)
    #[tokio::test]
    async fn viper_sting_on_a_target_without_mana_is_refused_bad_targets() {
        const VIPER_STING: u32 = 3034;
        /// A leech with a second (damage) effect beside it, like 11442.
        const LEECH_AND_DOT: u32 = 11442;
        const PERIODIC_DAMAGE: u32 = 3;
        const PERIODIC_MANA_LEECH: u32 = 64;
        const BAD_TARGETS: u8 = 0x0a;
        const POWER_MANA: u8 = 0;
        const POWER_RAGE: u8 = 1;

        let mut sting = SpellTemplate::test_zeroed();
        sting.id = VIPER_STING;
        sting.effect = [6, 0, 0];
        sting.apply_aura = [PERIODIC_MANA_LEECH, 0, 0];
        sting.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        let mut pair = SpellTemplate::test_zeroed();
        pair.id = LEECH_AND_DOT;
        pair.effect = [6, 6, 0];
        pair.apply_aura = [PERIODIC_DAMAGE, PERIODIC_MANA_LEECH, 0];
        pair.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_ENEMY, 0];
        let mut fixture = TestMap::new().with_spells([sting, pair]);
        let hunter = fixture.spawn_player(|player| {
            player.spells.push(VIPER_STING);
            player.spells.push(LEECH_AND_DOT);
        });
        let warrior = fixture.spawn_creature(|creature| creature.power_type = POWER_RAGE);
        let mage = fixture.spawn_creature(|creature| creature.power_type = POWER_MANA);
        let _ = fixture.drain_packets(hunter);

        let _ = begin_cast(
            fixture.map(),
            hunter,
            VIPER_STING,
            Some(warrior),
            None,
            None,
            None,
        );
        assert_eq!(
            last_cast_failure(&mut fixture, hunter),
            Some(BAD_TARGETS),
            "Viper Sting on a rage user has nothing left to apply"
        );
        let _ = begin_cast(
            fixture.map(),
            hunter,
            LEECH_AND_DOT,
            Some(warrior),
            None,
            None,
            None,
        );
        assert_ne!(
            last_cast_failure(&mut fixture, hunter),
            Some(BAD_TARGETS),
            "a leech with a sibling effect is a partial application, not a refusal"
        );
        let _ = begin_cast(
            fixture.map(),
            hunter,
            VIPER_STING,
            Some(mage),
            None,
            None,
            None,
        );
        assert_ne!(
            last_cast_failure(&mut fixture, hunter),
            Some(BAD_TARGETS),
            "Viper Sting on a mana user is admitted"
        );
    }

    /// `SPELL_FAILED_LOWLEVEL`: a buff rank whose `spellLevel` is more than ten levels above the
    /// target is refused outright. The port had no rank-for-level gate at all, so a level-60 druid
    /// could land Mark of the Wild rank 7 on a level-20 recipient — a buff the retail client's own
    /// UI refuses to send and the server must refuse to accept.
    ///
    /// Live 2026-08-07: Mark of the Wild rank 7 (9885) is `spellLevel = 60`, `Effect1 = 6` with
    /// `EffectImplicitTargetA1 = 21` (`TARGET_UNIT_FRIEND`), `AttributesEx2 = 0` (no
    /// `SPELL_ATTR_EX2_ALLOW_LOW_LEVEL_BUFF`), and `spell_chain` gives it rank 7 of the 1126 chain.
    ///
    /// The exemption half is asserted too: the same cast on a level-50 target is fine (50 + 10 >= 60),
    /// and the same too-low cast with the `ALLOW_LOW_LEVEL_BUFF` attribute set never reaches the gate.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4855-4861) over
    /// classic/src/game/Spells/SpellMgr.cpp `SpellMgr::SelectAuraRankForLevel` (:1167)
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "one seven-rank chain fixture, then one act per exemption arm"
    )]
    async fn a_rank_seven_buff_is_refused_on_a_level_twenty_target() {
        /// Mark of the Wild ranks 1-7 with their live `spellLevel`s.
        const MARK_OF_THE_WILD: [(u32, u32); 7] = [
            (1126, 1),
            (5232, 10),
            (6756, 20),
            (5234, 30),
            (8907, 40),
            (9884, 50),
            (9885, 60),
        ];
        /// Mark of the Wild rank 7.
        const RANK_SEVEN: u32 = 9885;
        /// `SPELL_EFFECT_APPLY_AURA`.
        const EFFECT_APPLY_AURA: i32 = 6;
        /// `SPELL_AURA_MOD_STAT` — an inert carrier; which stat is not the point.
        const AURA_MOD_STAT: u32 = 29;
        /// `SPELL_FAILED_LOWLEVEL`.
        const LOWLEVEL: u8 = 0x2b;

        let templates = || {
            MARK_OF_THE_WILD.map(|(id, level)| {
                let mut spell = SpellTemplate::test_zeroed();
                spell.id = id;
                spell.spell_level = level;
                spell.effect = [EFFECT_APPLY_AURA, 0, 0];
                spell.apply_aura = [AURA_MOD_STAT, 0, 0];
                spell.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
                spell
            })
        };
        // The chain is what gives rank 7 a non-zero `GetSpellRank`, and an unranked spell is
        // admitted by the gate's own `GetSpellRank(spellInfo->Id) == 0` arm — so without it this
        // test would pass for the wrong reason.
        let seeded = |extra: fn(&mut SpellTemplate)| {
            let mut store = spells::SpellStore::from_templates(templates().map(|mut spell| {
                if spell.id == RANK_SEVEN {
                    extra(&mut spell);
                }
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
            store
        };

        let arrange = |store: spells::SpellStore, target_level: u8| {
            // Race 1's faction template is friendly to itself, so the druid may assist the
            // friend — which the `TARGET_UNIT_FRIEND` check-targets arm asks first.
            let mut fixture = TestMap::new().with_dbc(|dbc| {
                dbc.push_race(1, 49, 50, 1);
                dbc.push_faction_template(1, 10, 0b01, 0b01, 0b10);
            });
            fixture.map().sim.spell_store = std::sync::Arc::new(store);
            let druid = fixture.spawn_player(|player| {
                player.race = 1;
                player.level = 60;
                player.spells.push(RANK_SEVEN);
            });
            let friend = fixture.spawn_player(|player| {
                player.race = 1;
                player.level = target_level;
            });
            (fixture, druid, friend)
        };

        // Act / Assert — the level-20 recipient is thirty levels short of the ten-level slack.
        let (mut fixture, druid, friend) = arrange(seeded(|_| {}), 20);
        let _ = fixture.drain_packets(druid);
        assert!(
            !begin_cast(
                fixture.map(),
                druid,
                RANK_SEVEN,
                Some(friend),
                None,
                None,
                None
            ),
            "the cast is refused"
        );
        assert_eq!(
            last_cast_failure(&mut fixture, druid),
            Some(LOWLEVEL),
            "SPELL_FAILED_LOWLEVEL"
        );

        // A level-50 recipient is inside the slack (50 + 10 >= 60) and the cast starts.
        let (mut fixture, druid, friend) = arrange(seeded(|_| {}), 50);
        let _ = fixture.drain_packets(druid);
        assert!(
            begin_cast(
                fixture.map(),
                druid,
                RANK_SEVEN,
                Some(friend),
                None,
                None,
                None
            ),
            "ten levels of slack is exactly what the fast case grants"
        );

        // `SPELL_ATTR_EX2_ALLOW_LOW_LEVEL_BUFF` exempts the spell entirely.
        let (mut fixture, druid, friend) = arrange(
            seeded(|spell| {
                spell.attributes_ex2 |= spells::SPELL_ATTR_EX2_ALLOW_LOW_LEVEL_BUFF;
            }),
            20,
        );
        let _ = fixture.drain_packets(druid);
        assert!(
            begin_cast(
                fixture.map(),
                druid,
                RANK_SEVEN,
                Some(friend),
                None,
                None,
                None
            ),
            "an ALLOW_LOW_LEVEL_BUFF spell never reaches the gate"
        );
    }

    /// The `SPELL_FAILED_LOWLEVEL` gate sits inside `CheckCast`'s `if (non_caster_target)`: a
    /// caster is never too low for his own buff. A level-40 druid holding Mark of the Wild rank 7
    /// (`spellLevel` 60, ranked in its chain) casts it on himself unrefused, while the same rank on
    /// a level-40 friend is refused.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4834, `non_caster_target =
    /// target != m_trueCaster && !IsSpellWithCasterSourceTargetsOnly`; :4855-4860 under it)
    #[tokio::test]
    async fn a_caster_is_never_too_low_level_for_his_own_buff() {
        /// Mark of the Wild ranks 6 and 7 with their live `spellLevel`s.
        const RANKS: [(u32, u32); 2] = [(9884, 50), (9885, 60)];
        /// Mark of the Wild rank 7.
        const RANK_SEVEN: u32 = 9885;
        /// `SPELL_EFFECT_APPLY_AURA`.
        const EFFECT_APPLY_AURA: i32 = 6;
        /// `SPELL_AURA_MOD_STAT`.
        const AURA_MOD_STAT: u32 = 29;
        /// `SPELL_FAILED_LOWLEVEL`.
        const LOWLEVEL: u8 = 0x2b;

        let arrange = || {
            let mut store = spells::SpellStore::from_templates(RANKS.map(|(id, level)| {
                let mut spell = SpellTemplate::test_zeroed();
                spell.id = id;
                spell.spell_level = level;
                spell.effect = [EFFECT_APPLY_AURA, 0, 0];
                spell.apply_aura = [AURA_MOD_STAT, 0, 0];
                spell.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
                spell
            }));
            store.augment_chains([(RANKS[0].0, RANKS[1].0)].into_iter());
            let mut fixture = TestMap::new().with_dbc(|dbc| {
                dbc.push_race(1, 49, 50, 1);
                dbc.push_faction_template(1, 10, 0b01, 0b01, 0b10);
            });
            fixture.map().sim.spell_store = std::sync::Arc::new(store);
            let druid = fixture.spawn_player(|player| {
                player.race = 1;
                player.level = 40;
                player.spells.push(RANK_SEVEN);
            });
            let friend = fixture.spawn_player(|player| {
                player.race = 1;
                player.level = 40;
            });
            let _ = fixture.drain_packets(druid);
            (fixture, druid, friend)
        };

        let (mut fixture, druid, _) = arrange();
        assert!(
            begin_cast(
                fixture.map(),
                druid,
                RANK_SEVEN,
                Some(druid),
                None,
                None,
                None
            ),
            "the druid's rank 7 on himself starts"
        );
        assert_ne!(last_cast_failure(&mut fixture, druid), Some(LOWLEVEL));

        let (mut fixture, druid, friend) = arrange();
        assert!(
            !begin_cast(
                fixture.map(),
                druid,
                RANK_SEVEN,
                Some(friend),
                None,
                None,
                None
            ),
            "the same rank on a level-40 friend is refused"
        );
        assert_eq!(last_cast_failure(&mut fixture, druid), Some(LOWLEVEL));
    }

    /// `SPELL_FAILED_REQUIRES_AREA` / `SPELL_FAILED_ONLY_BATTLEGROUNDS`: the location gate the port
    /// never had. A spell with `spell_area` rows exists ONLY where one of them fits, and a spell
    /// flagged `SPELL_ATTR_EX3_ONLY_BATTLEGROUNDS` exists only on a battleground map.
    ///
    /// Live 2026-08-07: `vanilla.spell_area` has five rows. Four gate spell 31906 on the Scourge
    /// Invasion zones behind condition 1399 and aura 30238; the fifth, `spell = 6298, area = 148`
    /// (Darkshore), has no quest, race, gender, condition or aura gate at all. The bare row is the
    /// shape pinned here because it isolates the AREA arm — a fixture carrying the condition arm
    /// would pass or fail on the condition engine instead. `vanilla.spell_template` has six rows
    /// with `AttributesEx3 & 0x800`.
    ///
    /// Crossing between two subzones of the SAME zone is an area change with no zone change, and
    /// upstream answers it with `Player::UpdateArea` — the event this port had no counterpart for.
    /// Without it the `spell_area` walks only ever ran on a zone change, so an autocast row keyed
    /// on a subzone never fired for a player who walked into that subzone from a neighbouring one.
    ///
    /// Both directions are checked from one fixture: walking in applies the row's spell, walking
    /// back out strips it again (`UpdateAreaDependentAuras` removes what the new location forbids
    /// before it applies what the new location grants).
    ///
    /// Mutation-checked: dropping the `update_area_dependent_auras` call from `MapState::update_area`
    /// fails this test and only this test.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateArea` (:6796) →
    /// `Player::UpdateAreaDependentAuras` (:18969)
    #[tokio::test]
    async fn a_subzone_crossing_runs_the_areas_spell_area_walks() {
        /// Two subzones of one zone, and the zone that holds them both.
        const ZONE: u32 = 12;
        const SUBZONE_WITH_ROW: u32 = 87;
        const SUBZONE_WITHOUT_ROW: u32 = 88;
        /// An inert carrier the row autocasts on entry.
        const SUBZONE_BUFF: u32 = 6298;
        const EFFECT_APPLY_AURA: i32 = 6;
        const AURA_MOD_STAT: u32 = 29;

        // Arrange: one autocast `spell_area` row keyed on the SUBZONE, not on the zone.
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SUBZONE_BUFF;
        spell.effect = [EFFECT_APPLY_AURA, 0, 0];
        spell.apply_aura = [AURA_MOD_STAT, 0, 0];
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        let mut fixture = TestMap::new().with_spells_cones_and_areas(
            [spell],
            [],
            [spells::SpellArea {
                spell_id: SUBZONE_BUFF,
                area_id: SUBZONE_WITH_ROW,
                quest_start: 0,
                quest_start_can_active: false,
                quest_end: 0,
                condition_id: 0,
                aura_spell: 0,
                race_mask: 0,
                gender: spells::GENDER_NONE,
                autocast: true,
            }],
        );
        // The player stands in the zone, in the subzone that has no row.
        let walker = fixture.spawn_player(|player| {
            player.position.zone = ZONE;
            player.area_update_id = SUBZONE_WITHOUT_ROW;
        });
        let holds_buff = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(walker)
                .iter()
                .any(|aura| aura.spell == SUBZONE_BUFF)
        };
        assert!(
            !holds_buff(&mut fixture),
            "the subzone buff is not held before the crossing"
        );

        // Act: walk into the subzone the row names. The ZONE never changes.
        fixture.map().update_area(walker, SUBZONE_WITH_ROW);

        // Assert: the row autocast, and the new area is what the player is now tracked in.
        assert!(
            holds_buff(&mut fixture),
            "entering the subzone must autocast its `spell_area` row"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .map
                .get(walker)
                .map(|entity| match entity {
                    crate::Entity::Player(player) => player.area_update_id,
                    _ => 0,
                }),
            Some(SUBZONE_WITH_ROW),
            "the crossing records the new area (upstream's `m_areaUpdateId = newArea`)"
        );

        // Act: walk back out, still without changing zone.
        fixture.map().update_area(walker, SUBZONE_WITHOUT_ROW);

        // Assert: the aura the new subzone forbids is stripped.
        assert!(
            !holds_buff(&mut fixture),
            "leaving the subzone must strip the aura the new area forbids"
        );
    }

    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::GetSpellAllowedInLocationError`
    /// (:2290) over `SpellArea::IsFitToRequirements` (:2796)
    #[tokio::test]
    async fn a_spell_area_row_confines_its_spell_and_the_bg_flag_confines_its_own() {
        /// The one live `spell_area` spell, and its area.
        const DARKSHORE_SPELL: u32 = 6298;
        const DARKSHORE_AREA: u32 = 148;
        /// A spell carrying `SPELL_ATTR_EX3_ONLY_BATTLEGROUNDS`.
        const BG_ONLY_SPELL: u32 = 23333;
        /// `SPELL_ATTR_EX3_ONLY_BATTLEGROUNDS` (bit 11).
        const SPELL_ATTR_EX3_ONLY_BATTLEGROUNDS: u32 = 0x0000_0800;
        /// `SPELL_EFFECT_APPLY_AURA` and an inert carrier aura.
        const EFFECT_APPLY_AURA: i32 = 6;
        const AURA_MOD_STAT: u32 = 29;
        /// `SPELL_FAILED_REQUIRES_AREA` / `SPELL_FAILED_ONLY_BATTLEGROUNDS`.
        const REQUIRES_AREA: u8 = 0x5d;
        const ONLY_BATTLEGROUNDS: u8 = 0x87;

        let buff = |id: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [EFFECT_APPLY_AURA, 0, 0];
            spell.apply_aura = [AURA_MOD_STAT, 0, 0];
            spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
            spell
        };
        let mut bg_only = buff(BG_ONLY_SPELL);
        bg_only.attributes_ex3 |= SPELL_ATTR_EX3_ONLY_BATTLEGROUNDS;

        let arrange = |zone: u32| {
            let mut fixture = TestMap::new().with_spells_cones_and_areas(
                [buff(DARKSHORE_SPELL), bg_only.clone()],
                [],
                [spells::SpellArea {
                    spell_id: DARKSHORE_SPELL,
                    area_id: DARKSHORE_AREA,
                    quest_start: 0,
                    quest_start_can_active: false,
                    quest_end: 0,
                    condition_id: 0,
                    aura_spell: 0,
                    race_mask: 0,
                    gender: spells::GENDER_NONE,
                    autocast: false,
                }],
            );
            let caster = fixture.spawn_player(|player| {
                player.position.zone = zone;
                player.spells.push(DARKSHORE_SPELL);
                player.spells.push(BG_ONLY_SPELL);
            });
            let _ = fixture.drain_packets(caster);
            (fixture, caster)
        };

        // Act / Assert — outside the named area the row does not fit, and nothing else can save it.
        let (mut fixture, caster) = arrange(1);
        assert!(
            !begin_cast(
                fixture.map(),
                caster,
                DARKSHORE_SPELL,
                None,
                None,
                None,
                None
            ),
            "the cast is refused outside area 148"
        );
        assert_eq!(
            last_cast_failure(&mut fixture, caster),
            Some(REQUIRES_AREA),
            "SPELL_FAILED_REQUIRES_AREA"
        );

        // Standing in the zone the row names, it fits — the row is matched against the ZONE as well
        // as the subzone (`newZone != areaId && newArea != areaId`).
        let (mut fixture, caster) = arrange(DARKSHORE_AREA);
        assert!(
            begin_cast(
                fixture.map(),
                caster,
                DARKSHORE_SPELL,
                None,
                None,
                None,
                None
            ),
            "inside area 148 the row fits"
        );

        // The battleground flag is the hardcoded arm, reached only because 23333 has no rows.
        let (mut fixture, caster) = arrange(DARKSHORE_AREA);
        assert!(
            !begin_cast(fixture.map(), caster, BG_ONLY_SPELL, None, None, None, None),
            "an ONLY_BATTLEGROUNDS spell is refused on a continent"
        );
        assert_eq!(
            last_cast_failure(&mut fixture, caster),
            Some(ONLY_BATTLEGROUNDS),
            "SPELL_FAILED_ONLY_BATTLEGROUNDS"
        );
    }

    /// `Spell::CheckCast`'s `SPELL_EFFECT_SUMMON_PET` arm, which the port had no counterpart for at
    /// all: `AlreadyHaveCharm`, `AlreadyHaveSummon` and the hunter's `PETTAME_DEAD` were all
    /// zero-hit crate-wide, so a hunter's Call Pet on a corpse-pet reported nothing and a second
    /// Call Pet with the beast already out silently dismissed and re-summoned it.
    ///
    /// The `SPELL_ATTR_EX_DISMISS_PET_FIRST` split is the load-bearing part: live
    /// `vanilla.spell_template` has the bit set on every warlock summon (688 Imp, 691 Felhunter,
    /// 697 Voidwalker, 712 Succubus) and CLEAR on 883 Call Pet — so gating unconditionally would
    /// break demon-swapping, and not gating at all leaves Call Pet re-rolling a live pet.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5663-5697)
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "one fixture builder per pet shape, then one act per CheckCast arm"
    )]
    async fn summon_pet_refuses_a_charm_a_live_pet_and_a_dead_hunter_beast() {
        use crate::entities::Entity;
        use crate::spells::CastFailure as Reason;

        /// `SPELL_EFFECT_SUMMON_PET`. upstream: SharedDefines.h.
        const SUMMON_PET: i32 = 56;
        /// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX_DISMISS_PET_FIRST`.
        const DISMISS_PET_FIRST: u32 = 0x0000_0001;
        /// Summon Imp — `attributesEx & 1` is set on the live row.
        const SUMMON_IMP: u32 = 688;
        /// Call Pet — `attributesEx & 1` is CLEAR on the live row.
        const CALL_PET: u32 = 883;
        /// `CLASS_HUNTER` / `CLASS_WARLOCK`. upstream: SharedDefines.h `Classes`.
        const CLASS_HUNTER: u8 = 3;
        const CLASS_WARLOCK: u8 = 9;
        /// upstream: classic/src/game/Globals/SharedDefines.h `PETTAME_DEAD`.
        const PETTAME_DEAD: u8 = 10;
        /// The reason byte's offset in `SMSG_CAST_RESULT`.
        const REASON_OFFSET: usize = 5;

        let summon = |id: u32, dismiss_first: bool| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [SUMMON_PET, 0, 0];
            if dismiss_first {
                spell.attributes_ex = DISMISS_PET_FIRST;
            }
            spell
        };
        let minion = |name: &str| {
            pets::Aspect::SummonPet(pets::SummonPet {
                pet_number: 1,
                name: name.to_owned(),
                level: 10,
                created_by_spell: 0,
            })
        };
        let beast = || {
            pets::Aspect::HunterPet(pets::HunterPet {
                pet_number: 2,
                name: "Wolf".to_owned(),
                level: 10,
                experience: 0,
                loyalty_level: 1,
                loyalty_points: 0,
                xp_for_next_loyalty: 0,
                training_points: 0,
                happiness: 0,
                created_by_spell: 0,
                renamed: false,
                focus: 0,
            })
        };
        let register = |fixture: &mut TestMap, owner, unit, aspect: pets::Aspect| {
            let now = tokio::time::Instant::now();
            let record = pets::Controlled {
                owner,
                command: pets::COMMAND_FOLLOW,
                react: pets::REACT_DEFENSIVE,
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
                mode_flags: pets::mode::DEFAULT,
                name_timestamp: 0,
                aspect,
            };
            // `Registry::insert` links a PET to its owner's pet slot and leaves a charm out of it,
            // which is the split `HasCharm()` vs `GetPetGuid()` reads.
            fixture.map().sim.controlled.insert(unit, record);
        };
        let cast_reason = |fixture: &mut TestMap, caster, spell: u32| -> Option<u8> {
            let _ = begin_cast(fixture.map(), caster, spell, None, None, None, None);
            fixture
                .drain_packets(caster)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT
                            && body.get(4) == Some(&2) =>
                    {
                        body.get(REASON_OFFSET).copied()
                    }
                    _ => None,
                })
        };

        // A warlock re-casting Summon Imp with a demon already out: the bit is set, so the summon
        // goes ahead (the effect replaces the old minion).
        let mut fixture = TestMap::new().with_spells([summon(SUMMON_IMP, true)]);
        let warlock = fixture.spawn_player(|player| {
            player.class = CLASS_WARLOCK;
            player.spells.push(SUMMON_IMP);
        });
        let imp = fixture.spawn_creature(|creature| creature.health = 100);
        register(&mut fixture, warlock, imp, minion("Kiguron"));
        let _ = fixture.drain_packets(warlock);
        assert_eq!(
            cast_reason(&mut fixture, warlock, SUMMON_IMP),
            None,
            "SPELL_ATTR_EX_DISMISS_PET_FIRST lets a warlock swap demons"
        );

        // The same live pet, but a spell WITHOUT the bit: SPELL_FAILED_ALREADY_HAVE_SUMMON.
        let mut fixture = TestMap::new().with_spells([summon(CALL_PET, false)]);
        let hunter = fixture.spawn_player(|player| {
            player.class = CLASS_HUNTER;
            player.spells.push(CALL_PET);
        });
        let wolf = fixture.spawn_creature(|creature| creature.health = 100);
        register(&mut fixture, hunter, wolf, beast());
        let _ = fixture.drain_packets(hunter);
        assert_eq!(
            cast_reason(&mut fixture, hunter, CALL_PET),
            Some(Reason::ALREADY_HAVE_SUMMON.get()),
            "Call Pet with the beast already out is refused, not silently re-rolled"
        );

        // The hunter's beast is out but DEAD: the tame-failure byte IS the error, no cast result.
        let mut fixture = TestMap::new().with_spells([summon(CALL_PET, false)]);
        let hunter = fixture.spawn_player(|player| {
            player.class = CLASS_HUNTER;
            player.spells.push(CALL_PET);
        });
        let corpse = fixture.spawn_creature(|creature| creature.health = 0);
        register(&mut fixture, hunter, corpse, beast());
        let _ = fixture.drain_packets(hunter);
        let _ = begin_cast(fixture.map(), hunter, CALL_PET, None, None, None, None);
        let packets = fixture.drain_packets(hunter);
        assert_eq!(
            packets.iter().rev().find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::SMSG_PET_TAME_FAILURE =>
                    body.first().copied(),
                _ => None,
            }),
            Some(PETTAME_DEAD),
            "a dead beast answers with the PETTAME_DEAD red text"
        );
        assert!(
            !packets.iter().any(|packet| matches!(
                packet,
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2)
            )),
            "SPELL_FAILED_DONT_REPORT — no cast-result error alongside the tame-failure packet"
        );

        // A charm blocks the summon for EVERY class, before the hunter split, and it is asked even
        // when the charm is not occupying the pet slot.
        let mut fixture = TestMap::new().with_spells([summon(SUMMON_IMP, true)]);
        let warlock = fixture.spawn_player(|player| {
            player.class = CLASS_WARLOCK;
            player.spells.push(SUMMON_IMP);
        });
        let thrall = fixture.spawn_creature(|creature| creature.health = 100);
        register(
            &mut fixture,
            warlock,
            thrall,
            pets::Aspect::Charmed(pets::Charmed {
                original_faction: 7,
                possess: false,
                advertised: true,
                start_position: None,
            }),
        );
        assert!(
            matches!(fixture.map().sim.map.get(thrall), Some(Entity::Creature(_))),
            "the charmed unit stays in the world"
        );
        let _ = fixture.drain_packets(warlock);
        assert_eq!(
            cast_reason(&mut fixture, warlock, SUMMON_IMP),
            Some(Reason::ALREADY_HAVE_CHARM.get()),
            "HasCharm() refuses the summon whatever the spell's attributes say"
        );
    }

    /// `Spell::SpellStart` unsummons the caster's pet with `PET_SAVE_NOT_IN_SLOT` for ANY spell
    /// carrying `SPELL_ATTR_EX_DISMISS_PET_FIRST`, not only for a summon. Enslave Demon (1098,
    /// 11725, 11726: `attributesEx & 1` set on the live rows) is the case that matters: the demon
    /// out is dismissed for good when the cast starts, so the charm never meets a pet to park as
    /// temporarily unsummoned.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:3060-3064)
    #[tokio::test]
    async fn a_dismiss_pet_first_spell_dismisses_the_pet_when_its_cast_starts() {
        /// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX_DISMISS_PET_FIRST`.
        const DISMISS_PET_FIRST: u32 = 0x0000_0001;
        /// `SPELL_EFFECT_DUMMY`. upstream: SharedDefines.h.
        const DUMMY: i32 = 3;
        const ENSLAVE: u32 = 1_098;
        const PLAIN: u32 = 90_700;
        const CLASS_WARLOCK: u8 = 9;
        let spell = |id: u32, attributes_ex: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [DUMMY, 0, 0];
            spell.attributes_ex = attributes_ex;
            spell
        };
        let mut fixture =
            TestMap::new().with_spells([spell(ENSLAVE, DISMISS_PET_FIRST), spell(PLAIN, 0)]);
        let warlock = fixture.spawn_player(|player| {
            player.class = CLASS_WARLOCK;
            player.spells.extend([ENSLAVE, PLAIN]);
        });
        let imp = fixture.spawn_creature(|creature| creature.health = 100);
        let now = tokio::time::Instant::now();
        fixture.map().sim.controlled.insert(
            imp,
            pets::Controlled {
                owner: warlock,
                command: pets::COMMAND_FOLLOW,
                react: pets::REACT_DEFENSIVE,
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
                mode_flags: pets::mode::DEFAULT,
                name_timestamp: 0,
                aspect: pets::Aspect::SummonPet(pets::SummonPet {
                    pet_number: 1,
                    name: "Kiguron".to_owned(),
                    level: 10,
                    created_by_spell: 0,
                }),
            },
        );

        // Control: a spell without the bit leaves the pet alone.
        let _ = begin_cast(fixture.map(), warlock, PLAIN, None, None, None, None);
        assert_eq!(
            fixture.map().sim.controlled.active_pet_of(warlock),
            Some(imp)
        );

        // The bit dismisses it at cast start, and not into the temporary-unsummon slot.
        let _ = begin_cast(fixture.map(), warlock, ENSLAVE, None, None, None, None);
        assert_eq!(fixture.map().sim.controlled.active_pet_of(warlock), None);
        assert!(
            fixture.map().sim.map.get(imp).is_none(),
            "the demon is unsummoned"
        );
        assert!(
            !fixture
                .map()
                .sim
                .temporary_unsummoned_pet
                .contains_key(&warlock),
            "PET_SAVE_NOT_IN_SLOT is a dismissal, not a temporary unsummon"
        );
    }

    /// A `SavedPet` summary for the mirror: healthy and tameable unless the caller says otherwise.
    fn stored_beast(pet_number: u32, entry: u32, cur_health: u32) -> pets::SavedPet {
        pets::SavedPet {
            pet_number,
            entry,
            cur_health,
            created_by_spell: 0,
            pet_type: pets::PetType::Hunter,
            slot: pets::slot::CURRENT,
            template_exists: true,
            tameable: true,
        }
    }

    /// Revive Pet's `CheckCast` arm: with no pet out it consults the stored beast — none is
    /// `NO_PET`, a living one answers `PETTAME_NOTDEAD` and no cast result, a dead one is admitted;
    /// with a pet out, a living one is `ALREADY_HAVE_SUMMON`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast`
    /// (`SPELL_EFFECT_SUMMON_DEAD_PET`, :5621-5640)
    #[tokio::test]
    async fn revive_pet_consults_the_stored_beast_and_refuses_a_living_one() {
        use crate::spells::CastFailure as Reason;

        /// `SPELL_EFFECT_SUMMON_DEAD_PET`. upstream: SharedDefines.h.
        const SUMMON_DEAD_PET: i32 = 109;
        const REVIVE_PET: u32 = 982;
        /// upstream: classic/src/game/Globals/SharedDefines.h `PETTAME_NOTDEAD`.
        const PETTAME_NOTDEAD: u8 = 11;
        const REASON_OFFSET: usize = 5;

        let mut revive = SpellTemplate::test_zeroed();
        revive.id = REVIVE_PET;
        revive.effect = [SUMMON_DEAD_PET, 0, 0];
        let arrange = |stored: Vec<pets::SavedPet>| {
            let mut fixture = TestMap::new().with_spells([revive.clone()]);
            let hunter = fixture.spawn_player(|player| {
                player.class = 3;
                player.spells.push(REVIVE_PET);
            });
            fixture.map().sim.saved_pets.seed(hunter.counter(), stored);
            let _ = fixture.drain_packets(hunter);
            (fixture, hunter)
        };
        let cast = |fixture: &mut TestMap, caster| {
            let _ = begin_cast(fixture.map(), caster, REVIVE_PET, None, None, None, None);
            let packets = fixture.drain_packets(caster);
            let reason = packets.iter().rev().find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2) =>
                {
                    body.get(REASON_OFFSET).copied()
                }
                _ => None,
            });
            let tame_failure = packets.iter().rev().find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::SMSG_PET_TAME_FAILURE =>
                {
                    body.first().copied()
                }
                _ => None,
            });
            (reason, tame_failure)
        };

        let (mut fixture, hunter) = arrange(Vec::new());
        assert_eq!(
            cast(&mut fixture, hunter),
            (Some(Reason::NO_PET.get()), None),
            "nothing stored to revive"
        );
        let (mut fixture, hunter) = arrange(vec![stored_beast(1, 1126, 500)]);
        assert_eq!(
            cast(&mut fixture, hunter),
            (None, Some(PETTAME_NOTDEAD)),
            "a living stored beast needs no reviving"
        );
        let (mut fixture, hunter) = arrange(vec![stored_beast(1, 1126, 0)]);
        assert_eq!(
            cast(&mut fixture, hunter),
            (None, None),
            "a dead stored beast is revived"
        );
    }

    /// The hunter arm of `SPELL_EFFECT_SUMMON_PET` runs `Pet::TryLoadFromDB` whether or not a pet is
    /// already out, and the port could not: `begin_cast` is synchronous and there was no mirror of
    /// the owner's saved rows. So a hunter with nothing stored started the Call Pet cast and it
    /// simply did nothing at effect time, and a hunter whose stored beast had died got no red text.
    ///
    /// The un-seeded case is asserted too, because it is the one state upstream cannot be in: until
    /// the mirror lands the gate must refuse nothing at all.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5680-5688) →
    /// classic/src/game/Entities/Pet.cpp `Pet::TryLoadFromDB` (:89)
    #[tokio::test]
    async fn call_pet_consults_the_stored_beast_before_it_ever_starts() {
        use crate::spells::CastFailure as Reason;

        /// `SPELL_EFFECT_SUMMON_PET`. upstream: SharedDefines.h.
        const SUMMON_PET: i32 = 56;
        /// Call Pet — no `SPELL_ATTR_EX_DISMISS_PET_FIRST` on the live row.
        const CALL_PET: u32 = 883;
        /// `CLASS_HUNTER`. upstream: SharedDefines.h `Classes`.
        const CLASS_HUNTER: u8 = 3;
        /// upstream: classic/src/game/Globals/SharedDefines.h `PETTAME_DEAD`.
        const PETTAME_DEAD: u8 = 10;
        /// The reason byte's offset in `SMSG_CAST_RESULT`.
        const REASON_OFFSET: usize = 5;

        let mut call_pet = SpellTemplate::test_zeroed();
        call_pet.id = CALL_PET;
        call_pet.effect = [SUMMON_PET, 0, 0];
        let arrange = || {
            let mut fixture = TestMap::new().with_spells([call_pet.clone()]);
            let hunter = fixture.spawn_player(|player| {
                player.class = CLASS_HUNTER;
                player.spells.push(CALL_PET);
            });
            (fixture, hunter)
        };
        let cast = |fixture: &mut TestMap, caster| {
            let _ = begin_cast(fixture.map(), caster, CALL_PET, None, None, None, None);
            let packets = fixture.drain_packets(caster);
            let reason = packets.iter().rev().find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2) =>
                {
                    body.get(REASON_OFFSET).copied()
                }
                _ => None,
            });
            let tame_failure = packets.iter().rev().find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::SMSG_PET_TAME_FAILURE =>
                {
                    body.first().copied()
                }
                _ => None,
            });
            (reason, tame_failure)
        };

        // Nothing stored: `SPELL_FAILED_NO_PET`, reported (not `DONT_REPORT`).
        let (mut fixture, hunter) = arrange();
        fixture
            .map()
            .sim
            .saved_pets
            .seed(hunter.counter(), Vec::new());
        let _ = fixture.drain_packets(hunter);
        assert_eq!(
            cast(&mut fixture, hunter),
            (Some(Reason::NO_PET.get()), None),
            "a hunter with no stored beast is refused up front"
        );

        // Stored but dead: the `PETTAME_DEAD` byte instead of a cast result.
        let (mut fixture, hunter) = arrange();
        fixture
            .map()
            .sim
            .saved_pets
            .seed(hunter.counter(), vec![stored_beast(1, 1126, 0)]);
        let _ = fixture.drain_packets(hunter);
        assert_eq!(
            cast(&mut fixture, hunter),
            (None, Some(PETTAME_DEAD)),
            "a stored beast at zero health answers PETTAME_DEAD and no cast result"
        );

        // Stored, alive, tameable: admitted.
        let (mut fixture, hunter) = arrange();
        fixture
            .map()
            .sim
            .saved_pets
            .seed(hunter.counter(), vec![stored_beast(1, 1126, 500)]);
        let _ = fixture.drain_packets(hunter);
        assert_eq!(
            cast(&mut fixture, hunter),
            (None, None),
            "a healthy stored beast is called"
        );

        // A saved beast whose template is no longer tameable is `SPELL_FAILED_NO_PET`.
        let (mut fixture, hunter) = arrange();
        let mut untameable = stored_beast(1, 1126, 500);
        untameable.tameable = false;
        fixture
            .map()
            .sim
            .saved_pets
            .seed(hunter.counter(), vec![untameable]);
        let _ = fixture.drain_packets(hunter);
        assert_eq!(
            cast(&mut fixture, hunter),
            (Some(Reason::NO_PET.get()), None),
            "an untameable saved beast cannot be called"
        );

        // The mirror never seeded: refuse nothing. Upstream has no such state; the port must not
        // invent a refusal out of one.
        let (mut fixture, hunter) = arrange();
        let _ = fixture.drain_packets(hunter);
        assert_eq!(
            cast(&mut fixture, hunter),
            (None, None),
            "an un-mirrored owner is not treated as an owner with no pet"
        );
    }

    /// `SPELL_ATTR_EX2_NO_ACTIVE_PETS` is the last thing `Spell::CheckCast` does, and it is what
    /// stops a hunter taming a second beast while one is stored. The port had no counterpart at all:
    /// the attribute is 0-hit in the crate, and the tame arm it might have been folded into belongs
    /// to a DIFFERENT SPELL — the attribute rides spell 1515 (the channel), while
    /// `SPELL_EFFECT_TAMECREATURE` rides 13481.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5984-5999)
    #[tokio::test]
    async fn a_stored_beast_blocks_a_new_tame_even_when_it_is_dead() {
        const PETTAME_ANOTHERSUMMONACTIVE: u8 = 5;
        /// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_ATTR_EX2_NO_ACTIVE_PETS` (:118).
        const NO_ACTIVE_PETS: u32 = 0x0001_0000;
        /// `SPELL_EFFECT_THREAT` — spell 1515's real `Effect[0]`, so the fixture cannot accidentally
        /// be admitted (or refused) by the `SPELL_EFFECT_TAMECREATURE` arm.
        const THREAT: i32 = 63;

        let mut channel = SpellTemplate::test_zeroed();
        channel.id = TAME_BEAST_CHANNEL;
        channel.effect = [THREAT, 0, 0];
        channel.attributes_ex2 = NO_ACTIVE_PETS;
        let arrange = || {
            let mut fixture = TestMap::new().with_spells([channel.clone()]);
            let hunter = fixture.spawn_player(|player| {
                player.class = CLASS_HUNTER;
                player.level = 40;
                player.spells.push(TAME_BEAST_CHANNEL);
            });
            let beast = tameable_beast(&mut fixture, 39);
            let _ = fixture.drain_packets(hunter);
            (fixture, hunter, beast)
        };
        let refusal = |fixture: &mut TestMap, caster, target| {
            let _ = begin_cast(
                fixture.map(),
                caster,
                TAME_BEAST_CHANNEL,
                Some(target),
                None,
                None,
                None,
            );
            fixture
                .drain_packets(caster)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == wire::SMSG_PET_TAME_FAILURE =>
                    {
                        body.first().copied()
                    }
                    _ => None,
                })
        };

        // A hunter with a live stored beast may not tame another…
        let (mut fixture, hunter, beast) = arrange();
        fixture
            .map()
            .sim
            .saved_pets
            .seed(hunter.counter(), vec![stored_beast(1, 1126, 500)]);
        assert_eq!(
            refusal(&mut fixture, hunter, beast),
            Some(PETTAME_ANOTHERSUMMONACTIVE)
        );

        // …nor while it is dead: `TARGETS_DEAD` counts here exactly as `CAST_OK` does.
        let (mut fixture, hunter, beast) = arrange();
        fixture
            .map()
            .sim
            .saved_pets
            .seed(hunter.counter(), vec![stored_beast(1, 1126, 0)]);
        assert_eq!(
            refusal(&mut fixture, hunter, beast),
            Some(PETTAME_ANOTHERSUMMONACTIVE),
            "a stored beast at zero health still occupies the hunter's one slot"
        );

        // With nothing stored the channel is admitted.
        let (mut fixture, hunter, beast) = arrange();
        fixture
            .map()
            .sim
            .saved_pets
            .seed(hunter.counter(), Vec::new());
        assert_eq!(refusal(&mut fixture, hunter, beast), None);

        // A spell without the attribute is never asked the question.
        let mut plain = channel.clone();
        plain.attributes_ex2 = 0;
        let mut fixture = TestMap::new().with_spells([plain]);
        let hunter = fixture.spawn_player(|player| {
            player.class = CLASS_HUNTER;
            player.level = 40;
            player.spells.push(TAME_BEAST_CHANNEL);
        });
        let beast = tameable_beast(&mut fixture, 39);
        fixture
            .map()
            .sim
            .saved_pets
            .seed(hunter.counter(), vec![stored_beast(1, 1126, 500)]);
        let _ = fixture.drain_packets(hunter);
        assert_eq!(refusal(&mut fixture, hunter, beast), None);
    }

    /// Life Tap refuses at the cast gate when the health cannot pay: `SPELL_FAILED_FIZZLE` when
    /// the computed cost exceeds current health, `SPELL_FAILED_CASTER_AURASTATE` at exact
    /// equality (the health-as-power check), and a clean start above it — so a doomed tap burns
    /// no GCD and completes no silent no-op cast. Upstream's check reads a cost of 0 and lets the
    /// equal tap through: `UPSTREAM_BUGS.md` (Life Tap's health check prices the tap at nothing
    /// and lets it spend the last hit point).
    ///
    /// upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Warlock.cpp
    /// `LifeTap::OnCheckCast` (`SPELL_FAILED_FIZZLE`) + classic/src/game/Spells/Spell.cpp
    /// `Spell::CheckPower` (the `POWER_HEALTH` arm, `GetHealth() <= m_powerCost`)
    #[tokio::test]
    async fn life_tap_fizzles_at_the_cast_gate_when_health_cannot_pay() {
        use crate::spells::CastFailure as Reason;
        /// `CLASS_WARLOCK`.
        const CLASS_WARLOCK: u8 = 9;
        /// The reason byte's offset in `SMSG_CAST_RESULT`.
        const REASON_OFFSET: usize = 5;
        let tap = {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = 1454;
            spell.school = 5;
            spell.effect = [3, 0, 0]; // SPELL_EFFECT_DUMMY
            spell.base_points = [99, 0, 0];
            spell.base_dice = [1, 0, 0];
            spell.family_name = 5;
            spell.family_flags = 0x0004_0000;
            spell
        };
        let spawn = |fixture: &mut TestMap, health: u32| {
            fixture.spawn_player(|player| {
                player.class = CLASS_WARLOCK;
                player.max_health = 1000;
                player.health = health;
                player.spells.push(1454);
            })
        };
        let cast_reason = |fixture: &mut TestMap, caster| -> Option<u8> {
            let _ = begin_cast(fixture.map(), caster, 1454, None, None, None, None);
            fixture
                .drain_packets(caster)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT
                            && body.get(4) == Some(&2) =>
                    {
                        body.get(REASON_OFFSET).copied()
                    }
                    _ => None,
                })
        };

        // Cost 100 over health 50: FIZZLE, and nothing is spent.
        let mut fixture = TestMap::new().with_spells([tap.clone()]);
        let broke = spawn(&mut fixture, 50);
        let _ = fixture.drain_packets(broke);
        assert_eq!(
            cast_reason(&mut fixture, broke),
            Some(Reason::FIZZLE.get()),
            "a tap over the warlock's health fizzles at the gate"
        );
        assert!(
            matches!(
                fixture.map().sim.map.get(broke),
                Some(crate::entities::Entity::Player(player)) if player.health == 50
            ),
            "the refused tap spends nothing"
        );

        // Cost 100 at exactly 100 health: the POWER_HEALTH check refuses (never a lethal tap).
        let mut fixture = TestMap::new().with_spells([tap.clone()]);
        let edge = spawn(&mut fixture, 100);
        let _ = fixture.drain_packets(edge);
        assert_eq!(
            cast_reason(&mut fixture, edge),
            Some(Reason::CASTER_AURASTATE.get()),
            "a tap for the last hit point is refused by the health-as-power check"
        );

        // One point above the cost: the cast starts (no failure result).
        let mut fixture = TestMap::new().with_spells([tap.clone()]);
        let alive = spawn(&mut fixture, 101);
        let _ = fixture.drain_packets(alive);
        assert_eq!(
            cast_reason(&mut fixture, alive),
            None,
            "a payable tap passes the gate"
        );
    }

    /// Using an item breaks the user's `AURA_INTERRUPT_FLAG_ITEM_USE` (0x2000) auras. The aura
    /// here carries ONLY that bit, so neither the cast-start `ACTION` purge nor the gone-off
    /// `ACTION_LATE` purge can be what strips it: only the item-use purge does.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3042-3043,
    /// `if (m_clientCast && m_itemCastSpell) RemoveAurasOnCast(AURA_INTERRUPT_FLAG_ITEM_USE, ..)`)
    /// → classic/src/game/Entities/Unit.cpp `Unit::RemoveAurasOnCast` (:5253)
    #[tokio::test]
    async fn using_an_item_breaks_an_item_use_interruptible_aura() {
        use crate::auras;
        use crate::entities::{self, Entity};
        /// Lesser Invisibility.
        const LESSER_INVISIBILITY: u32 = 3680;
        /// A potion's instant self-heal.
        const POTION_HEAL: u32 = 439;
        let mut invis = SpellTemplate::test_zeroed();
        invis.id = LESSER_INVISIBILITY;
        invis.effect = [6, 0, 0];
        invis.apply_aura = [18, 0, 0];
        invis.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        invis.aura_interrupt_flags = 0x2000;
        let mut heal = SpellTemplate::test_zeroed();
        heal.id = POTION_HEAL;
        heal.effect = [10, 0, 0];
        heal.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        heal.base_points = [69, 0, 0];
        heal.base_dice = [1, 0, 0];
        let mut fixture = TestMap::new().with_spells([invis.clone(), heal]);
        let player = fixture.spawn_player(|character| {
            character.items.push(entities::OwnedItem::test_dummy(1));
        });
        let potion = match fixture.map().sim.map.get(player) {
            Some(Entity::Player(character)) => character
                .items
                .first()
                .map_or(ObjectGuid::EMPTY, |item| item.guid),
            _ => ObjectGuid::EMPTY,
        };
        // Wounded, so the potion passes CheckCast's full-health refusal: the strip runs only once
        // the first CheckCast has passed.
        if let Some(Entity::Player(character)) = fixture.map().sim.map.get_mut(player) {
            character.health = 1;
        }
        fixture.map().sim.aura.book.apply(
            &auras::Application {
                effect_mask: crate::spells::ALL_EFFECTS,
                target: player,
                caster: player,
                spell: &invis,
                positive: true,
                duration_ms: 600_000,
                rolled: [(18, 0), (0, 0), (0, 0)],
                caster_level: 60,
                stacks_across_casters: false,
                cast_item: None,
                triggered_by: None,
                diminish_group: spells::DiminishingGroup::None,
            },
            std::time::Instant::now(),
        );

        // Act: CMSG_USE_ITEM of the potion.
        let _ = begin_cast(
            fixture.map(),
            player,
            POTION_HEAL,
            Some(player),
            Some(super::ItemCast {
                item: potion,
                base_charges: -1,
            }),
            None,
            None,
        );

        // Assert
        assert!(
            !fixture
                .map()
                .sim
                .aura
                .book
                .of(player)
                .iter()
                .any(|aura| aura.spell == LESSER_INVISIBILITY),
            "an item use strips the ITEM_USE-interruptible Lesser Invisibility"
        );
    }
}

/// The charged-spellmod charge lifecycle: `Spell::m_usedAuraCharges` from the `prepare` that fills
/// it to the `RemoveSpellMods` / `ResetSpellModsDueToCanceledSpell` that empties it.
///
/// These are the "your next cast is free / instant / stronger" effects — Presence of Mind, mage and
/// shaman and druid Clearcasting, Inner Focus, Nature's Swiftness, Elemental Mastery, Divine Favor,
/// Cold Blood, Amplify Curse, Fel Domination, Nature's Grace, Shadow Trance, Netherwind Focus. All
/// 25 live 1.12 rows sit on `SpellDuration.dbc` index 21 (`-1`, infinite) or index 8 (15 s), and the
/// infinite ones have NOTHING but the charge to end them: without consumption they are not a buff
/// that fails to fall off, they are a permanent one.
///
/// upstream: classic/src/game/Entities/Player.h `Player::ApplySpellMod` (:2577) +
/// classic/src/game/Entities/Player.cpp `Player::RemoveSpellMods` (:16913) /
/// `Player::ResetSpellModsDueToCanceledSpell` (:16933) +
/// classic/src/game/Spells/Spell.cpp `SpellModRAII` (:8092)
#[cfg(test)]
mod charged_spellmod_tests {
    use std::time::Instant;

    use shared::ObjectGuid;

    use super::{SpellModOutcome, begin_cast, execute_cast};
    use crate::auras;
    use crate::spells::{self, SpellTemplate};
    use crate::world::harness::TestMap;

    /// `SPELLFAMILY_MAGE`, so the modifier and the modified spell share a family.
    const MAGE: u32 = 3;
    /// The one family-flag bit both the affect mask and the cast spell use.
    const FAMILY_BIT: u64 = 0x1;
    /// The `SpellCastTimes.dbc` index the cast spell points at.
    const CAST_TIME_INDEX: u32 = 1;
    /// Fireball's stand-in: a three-second mage cast the modifier's mask covers.
    const FIREBALL: u32 = 133;
    /// Presence of Mind's stand-in.
    const PRESENCE_OF_MIND: u32 = 12_043;
    /// Mage Clearcasting's stand-in, for the second-charged-mod cases.
    const CLEARCASTING: u32 = 12_536;

    /// A 107/108 spellmod aura: `op` at `value`, charge-limited to `charges`, its affect mask
    /// covering [`FAMILY_BIT`] (the `EffectItemType` fallback `SpellStore::affect_mask` reads when
    /// there is no `spell_affect` row, which is what the live table does for these).
    fn spellmod_aura(id: u32, op: u32, kind: u32, value: i32, charges: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.family_name = MAGE;
        spell.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        spell.apply_aura = [kind, 0, 0];
        spell.misc_value = [i32::try_from(op).expect("SpellModOp fits an i32"), 0, 0];
        spell.base_points = [value, 0, 0];
        spell.item_type = [
            u32::try_from(FAMILY_BIT).expect("the one-bit affect mask fits a u32"),
            0,
            0,
        ];
        spell.proc_charges = charges;
        spell
    }

    /// The spell the modifier is spent on: a mage cast inside the affect mask, with a real mana
    /// cost so the `SPELLMOD_COST` fold has something to work on (a zero cost trips the
    /// running-value break before any modifier is looked at).
    fn modified_spell(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.family_name = MAGE;
        spell.family_flags = FAMILY_BIT;
        spell.casting_time_index = CAST_TIME_INDEX;
        spell.mana_cost = 300;
        spell
    }

    /// A fixture holding `templates`, with a three-second cast-time row, and one mage who knows
    /// [`FIREBALL`].
    fn arrange(templates: Vec<SpellTemplate>) -> (TestMap, ObjectGuid) {
        let mut fixture = TestMap::new()
            .with_spells(templates)
            .with_dbc(|dbc| dbc.push_spell_cast_time(CAST_TIME_INDEX, 3000));
        let caster = fixture.spawn_player(|player| {
            player.class = 8; // mage — the mana classes are what spellmods ride
            player.power = 5_000;
            player.spells.push(FIREBALL);
        });
        let _ = fixture.drain_packets(caster);
        (fixture, caster)
    }

    /// Lays the spellmod aura on the caster the way a cast of it would.
    fn grant(fixture: &mut TestMap, caster: ObjectGuid, aura_spell: u32) {
        let spell = fixture
            .map()
            .sim
            .spell_store
            .get(aura_spell)
            .cloned()
            .expect("the fixture holds the modifier template");
        let rolled = spells::rolled_aura_values(&spell, 0, 60, &mut rand::rng());
        let applied = fixture.map().sim.aura.book.apply(
            &crate::auras::Application {
                effect_mask: crate::spells::ALL_EFFECTS,
                target: caster,
                caster,
                spell: &spell,
                positive: true,
                duration_ms: 0,
                rolled,
                caster_level: 60,
                stacks_across_casters: false,
                cast_item: None,
                triggered_by: None,
                diminish_group: crate::spells::DiminishingGroup::None,
            },
            Instant::now(),
        );
        assert!(applied.is_some(), "the modifier aura applied");
    }

    /// The charges left on `aura_spell`, or `None` once the aura is gone.
    fn charges(fixture: &mut TestMap, caster: ObjectGuid, aura_spell: u32) -> Option<u32> {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(caster)
            .iter()
            .find(|aura| aura.spell == aura_spell)
            .map(|aura| aura.charges)
    }

    /// The cast time [`FIREBALL`] would have right now, in milliseconds.
    fn cast_ms(fixture: &mut TestMap, caster: ObjectGuid) -> u32 {
        let spell = fixture
            .map()
            .sim
            .spell_store
            .get(FIREBALL)
            .cloned()
            .expect("the fixture holds Fireball");
        fixture
            .map()
            .modded_value(caster, &spell, spells::SPELLMOD_CASTING_TIME, 3000)
    }

    /// A triggered cast with a cast time spends a charged `SPELLMOD_CASTING_TIME` the way an
    /// untriggered one does: its `Spell::Prepare` folds the cast time as a `finalUse`, which records
    /// the charge against the cast, and the charge is cashed in when the cast lands — or handed back
    /// when it is cancelled on the way. A mod that makes it instant is cashed at once. The port
    /// folded the cast time without consuming, so the charge was never spent.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3031-3035,
    /// `GetSpellCastTime(…, true)` inside `SpellModRAII(…, false, true)`), `Spell::cast` (:3163),
    /// `Spell::cancel` (:3110)
    #[tokio::test]
    async fn a_triggered_timed_cast_spends_its_cast_time_charge_when_it_lands() {
        const SPEED: u32 = 12_044;
        let mut bolt = modified_spell(FIREBALL);
        // No mana cost: a costed triggered spell's cast time is the client's copy, and instant.
        bolt.mana_cost = 0;
        let (mut fixture, caster) = arrange(vec![
            bolt,
            spellmod_aura(
                SPEED,
                spells::SPELLMOD_CASTING_TIME,
                auras::AURA_ADD_FLAT_MODIFIER,
                -1000,
                1,
            ),
            spellmod_aura(
                PRESENCE_OF_MIND,
                spells::SPELLMOD_CASTING_TIME,
                auras::AURA_ADD_PCT_MODIFIER,
                -100,
                1,
            ),
        ]);
        let mob = fixture.spawn_creature(|creature| creature.position.x = 5.0);

        // A two-second triggered cast: the charge is recorded, then cashed when it lands.
        grant(&mut fixture, caster, SPEED);
        let start = tokio::time::Instant::now();
        assert!(super::cast_triggered_at_unit(
            fixture.map(),
            caster,
            FIREBALL,
            mob
        ));
        assert_eq!(fixture.map().sim.cast.delayed_triggered.len(), 1);
        assert_eq!(
            charges(&mut fixture, caster, SPEED),
            Some(1),
            "the charge waits for the landing"
        );
        super::land_delayed_triggered_casts(
            fixture.map(),
            start + std::time::Duration::from_secs(3),
        );
        assert_eq!(
            charges(&mut fixture, caster, SPEED),
            None,
            "the landing cashes the charge in"
        );

        // Cancelled on the way (its target gone), the charge is handed back.
        grant(&mut fixture, caster, SPEED);
        let mob = fixture.spawn_creature(|creature| creature.position.x = 5.0);
        let start = tokio::time::Instant::now();
        assert!(super::cast_triggered_at_unit(
            fixture.map(),
            caster,
            FIREBALL,
            mob
        ));
        let _ = fixture.map().sim.map.remove(mob);
        super::land_delayed_triggered_casts(
            fixture.map(),
            start + std::time::Duration::from_secs(3),
        );
        assert!(fixture.map().sim.cast.delayed_triggered.is_empty());
        assert_eq!(
            charges(&mut fixture, caster, SPEED),
            Some(1),
            "a cancelled cast hands its charge back"
        );
        assert_eq!(
            cast_ms(&mut fixture, caster),
            2000,
            "and the next cast reads it again"
        );
        aura_state_remove(&mut fixture, caster, SPEED);

        // A mod that makes the triggered cast instant is cashed as it lands at once.
        grant(&mut fixture, caster, PRESENCE_OF_MIND);
        let mob = fixture.spawn_creature(|creature| creature.position.x = 5.0);
        assert!(super::cast_triggered_at_unit(
            fixture.map(),
            caster,
            FIREBALL,
            mob
        ));
        assert!(fixture.map().sim.cast.delayed_triggered.is_empty());
        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            None,
            "the instant triggered cast spends the charge"
        );
    }

    /// Removes `aura_spell` from `caster`.
    fn aura_state_remove(fixture: &mut TestMap, caster: ObjectGuid, aura_spell: u32) {
        super::super::aura_state::remove_aura(fixture.map(), caster, aura_spell);
    }

    /// The whole point, in one test: an instant-cast proc makes exactly ONE cast instant and is then
    /// gone. Before the charge lifecycle existed the port applied the modifier and never consumed
    /// it, so a `-1`-duration aura like Presence of Mind made every affected cast instant for the
    /// rest of the session.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3031) then
    /// `SpellModRAII::~SpellModRAII` → `Player::RemoveSpellMods` (Player.cpp:16913)
    #[tokio::test]
    async fn a_charged_spellmod_makes_one_cast_instant_and_is_then_gone() {
        let (mut fixture, caster) = arrange(vec![
            modified_spell(FIREBALL),
            spellmod_aura(
                PRESENCE_OF_MIND,
                spells::SPELLMOD_CASTING_TIME,
                auras::AURA_ADD_PCT_MODIFIER,
                -100,
                1,
            ),
        ]);
        grant(&mut fixture, caster, PRESENCE_OF_MIND);
        assert_eq!(cast_ms(&mut fixture, caster), 0, "the proc is applied");

        // Act: one full cast — `prepare` records the charge, `cast` cashes it in.
        assert!(
            begin_cast(fixture.map(), caster, FIREBALL, None, None, None, None),
            "the cast is admitted"
        );

        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            None,
            "the aura is removed the moment its last charge is spent"
        );
        assert_eq!(
            cast_ms(&mut fixture, caster),
            3000,
            "the next cast is a full-length one again"
        );
    }

    /// A cast the gate chain refuses never happened, so it costs nothing. The reference is explicit
    /// about the ordering this rests on — cast time is folded in `Prepare`, "calculated after first
    /// `CheckCast` check to prevent charge counting for first `CheckCast` fail".
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3030) — the comment on the
    /// line, and its position after `PreCastCheck`
    #[tokio::test]
    async fn a_refused_cast_does_not_consume_the_charge() {
        // Silence blocks a spell whose `PreventionType` names it — the discriminator upstream uses.
        let mut fireball = modified_spell(FIREBALL);
        fireball.prevention_type = spells::SPELL_PREVENTION_TYPE_SILENCE;
        let (mut fixture, caster) = arrange(vec![
            fireball,
            spellmod_aura(
                PRESENCE_OF_MIND,
                spells::SPELLMOD_CASTING_TIME,
                auras::AURA_ADD_PCT_MODIFIER,
                -100,
                1,
            ),
        ]);
        grant(&mut fixture, caster, PRESENCE_OF_MIND);
        // A silenced mage is refused at `CheckCasterAuras`, which sits BELOW the cost and cast-time
        // folds in `begin_cast` — exactly the ordering that would eat the charge if the fold and the
        // consumption were the same step.
        let silence = {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = 8_192;
            spell.effect = [6, 0, 0];
            spell.apply_aura = [auras::AURA_MOD_SILENCE, 0, 0];
            spell
        };
        let rolled = spells::rolled_aura_values(&silence, 0, 60, &mut rand::rng());
        fixture.map().sim.aura.book.apply(
            &crate::auras::Application {
                effect_mask: crate::spells::ALL_EFFECTS,
                target: caster,
                caster,
                spell: &silence,
                positive: false,
                duration_ms: 5_000,
                rolled,
                caster_level: 60,
                stacks_across_casters: false,
                cast_item: None,
                triggered_by: None,
                diminish_group: crate::spells::DiminishingGroup::None,
            },
            Instant::now(),
        );

        assert!(
            !begin_cast(fixture.map(), caster, FIREBALL, None, None, None, None),
            "a silenced caster is refused"
        );

        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            Some(1),
            "a cast that never happened leaves the charge alone"
        );
    }

    /// A cast that started and was then broken hands the charge back: the ledger `prepare` filled is
    /// dropped whole, which is the port's form of restoring `mod->charges` from the holder.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::cancel` (:3110) →
    /// classic/src/game/Entities/Player.cpp `Player::ResetSpellModsDueToCanceledSpell` (:16933)
    #[tokio::test]
    async fn an_interrupted_cast_hands_the_charge_back() {
        let (mut fixture, caster) = arrange(vec![
            modified_spell(FIREBALL),
            // A flat +2 s modifier, so the cast still has a bar to interrupt.
            spellmod_aura(
                PRESENCE_OF_MIND,
                spells::SPELLMOD_CASTING_TIME,
                auras::AURA_ADD_FLAT_MODIFIER,
                2_000,
                1,
            ),
        ]);
        grant(&mut fixture, caster, PRESENCE_OF_MIND);
        assert!(
            begin_cast(fixture.map(), caster, FIREBALL, None, None, None, None),
            "the cast is admitted and its bar starts"
        );
        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            Some(1),
            "the charge is recorded, not yet taken, while the bar runs"
        );

        // Act: the client cancels the cast mid-bar.
        fixture.map().cancel_cast(caster, FIREBALL);

        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            Some(1),
            "the interrupted cast gives the charge back"
        );
        assert_eq!(
            cast_ms(&mut fixture, caster),
            5_000,
            "and the modifier applies again, so it was reset rather than left locked"
        );

        // The other half of the same rule: a cast that opened its own scope and then failed inside
        // `Spell::cast` closes it unsuccessfully, and that close hands the charges back rather than
        // cashing them in. upstream: `SpellModRAII::~SpellModRAII`'s `else` arm (:8107).
        fixture.map().open_spell_mod_scope_for(caster, FIREBALL);
        fixture.map().consume_spell_mods_by_id(
            caster,
            FIREBALL,
            spells::SPELLMOD_CASTING_TIME,
            3000,
        );
        fixture
            .map()
            .close_spell_mod_scope(caster, SpellModOutcome::Cancelled);
        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            Some(1),
            "a scope closed as cancelled spends nothing"
        );
    }

    /// A two-charge modifier loses one charge per cast and survives the first: `DropAuraCharge`
    /// decrements and only reports removal on the transition to zero.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::DropAuraCharge` (:5755)
    #[tokio::test]
    async fn a_two_charge_spellmod_decrements_rather_than_clearing() {
        let (mut fixture, caster) = arrange(vec![
            modified_spell(FIREBALL),
            spellmod_aura(
                PRESENCE_OF_MIND,
                spells::SPELLMOD_CASTING_TIME,
                auras::AURA_ADD_PCT_MODIFIER,
                -100,
                2,
            ),
        ]);
        grant(&mut fixture, caster, PRESENCE_OF_MIND);

        assert!(begin_cast(
            fixture.map(),
            caster,
            FIREBALL,
            None,
            None,
            None,
            None
        ));
        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            Some(1),
            "the first cast spends one of the two charges"
        );
        assert_eq!(
            cast_ms(&mut fixture, caster),
            0,
            "and the modifier still applies on the remaining charge"
        );

        assert!(begin_cast(
            fixture.map(),
            caster,
            FIREBALL,
            None,
            None,
            None,
            None
        ));
        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            None,
            "the second cast takes the last charge and the aura goes"
        );
    }

    /// Casting an ALREADY-instant spell does not eat an instant-cast proc. The reference's
    /// running-value break stops the fold before the modifier is even looked at, and skipping it
    /// skips the consumption with it — which is why Presence of Mind survives an Arcane Explosion.
    ///
    /// upstream: classic/src/game/Entities/Player.h `Player::ApplySpellMod`'s
    /// `if (mod->op == SPELLMOD_CASTING_TIME || mod->op == SPELLMOD_COST) if (value <= 0) break;`
    /// (:2585-2587)
    #[tokio::test]
    async fn an_already_instant_cast_does_not_eat_a_cast_time_proc() {
        let mut instant = modified_spell(FIREBALL);
        instant.casting_time_index = 0; // no `SpellCastTimes.dbc` row → 0 ms
        let (mut fixture, caster) = arrange(vec![
            instant,
            spellmod_aura(
                PRESENCE_OF_MIND,
                spells::SPELLMOD_CASTING_TIME,
                auras::AURA_ADD_PCT_MODIFIER,
                -100,
                1,
            ),
        ]);
        grant(&mut fixture, caster, PRESENCE_OF_MIND);

        assert!(begin_cast(
            fixture.map(),
            caster,
            FIREBALL,
            None,
            None,
            None,
            None
        ));

        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            Some(1),
            "a cast with no cast time to shorten leaves the proc untouched"
        );
    }

    /// A percent cast-time modifier of `-100` or worse is skipped outright on a cast of ten seconds
    /// or more — and, being skipped, is not consumed either. Every live instant-cast proc sits at
    /// `-101`, so this is the rule that keeps them off the long channels.
    ///
    /// upstream: classic/src/game/Entities/Player.h `Player::ApplySpellMod` — "special case (skip
    /// >10sec spell casts for instant cast setting)" (:2596-2598)
    #[tokio::test]
    async fn a_ten_second_cast_is_out_of_reach_of_an_instant_cast_proc() {
        let (mut fixture, caster) = arrange(vec![
            modified_spell(FIREBALL),
            spellmod_aura(
                PRESENCE_OF_MIND,
                spells::SPELLMOD_CASTING_TIME,
                auras::AURA_ADD_PCT_MODIFIER,
                -101,
                1,
            ),
        ]);
        grant(&mut fixture, caster, PRESENCE_OF_MIND);
        let spell = fixture
            .map()
            .sim
            .spell_store
            .get(FIREBALL)
            .cloned()
            .expect("the fixture holds Fireball");

        assert_eq!(
            fixture
                .map()
                .modded_value(caster, &spell, spells::SPELLMOD_CASTING_TIME, 9_999),
            0,
            "just under ten seconds the proc still makes it instant"
        );
        assert_eq!(
            fixture
                .map()
                .modded_value(caster, &spell, spells::SPELLMOD_CASTING_TIME, 10_000),
            10_000,
            "at ten seconds the proc is skipped"
        );

        fixture.map().consume_spell_mods_by_id(
            caster,
            FIREBALL,
            spells::SPELLMOD_CASTING_TIME,
            10_000,
        );
        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            Some(1),
            "a skipped modifier is not consumed"
        );
    }

    /// Between the `prepare` that spends the charge and the `cast` that cashes it in, the modifier
    /// is expired-but-locked: it still applies to the cast that spent it, and to nothing else. This
    /// is the `mod->charges = -1` state, and without it a proc firing mid-bar would ride a buff the
    /// bar has already claimed.
    ///
    /// upstream: classic/src/game/Entities/Player.h `Player::IsAffectedBySpellmod`'s
    /// `if (mod->charges == -1)` arm (:2578-2587)
    #[tokio::test]
    async fn a_spent_charge_is_locked_to_the_cast_that_spent_it() {
        let (mut fixture, caster) = arrange(vec![
            modified_spell(FIREBALL),
            spellmod_aura(
                PRESENCE_OF_MIND,
                spells::SPELLMOD_CASTING_TIME,
                auras::AURA_ADD_FLAT_MODIFIER,
                2_000,
                1,
            ),
        ]);
        grant(&mut fixture, caster, PRESENCE_OF_MIND);
        assert!(
            begin_cast(fixture.map(), caster, FIREBALL, None, None, None, None),
            "the cast is admitted and parks its ledger for the bar"
        );

        // A second cast opening its own scope mid-bar: the parked ledger is not its own, so the
        // spent modifier is invisible to it.
        fixture.map().open_spell_mod_scope_for(caster, 9_999);
        assert_eq!(
            cast_ms(&mut fixture, caster),
            3000,
            "the spent modifier does not reach another cast"
        );
        fixture
            .map()
            .close_spell_mod_scope(caster, SpellModOutcome::Cancelled);

        // The owning cast still sees it — that is what the `consumedMods` half of the lock is for.
        fixture.map().open_spell_mod_scope_for(caster, FIREBALL);
        assert_eq!(
            cast_ms(&mut fixture, caster),
            5_000,
            "the cast that spent it still gets its benefit"
        );
        fixture
            .map()
            .close_spell_mod_scope(caster, SpellModOutcome::Success);
        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            None,
            "and closing that scope successfully is what actually takes the charge"
        );
    }

    /// A triggered cast shares the scope of the cast that launched it instead of opening one of its
    /// own, so a charge recorded by the parent is not taken twice and the trigger is not charged for
    /// a modifier it did not spend.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `SpellModRAII::SpellModRAII`'s "only if first
    /// spell in depth" (:8094) and its destructor's "only if this spell is toplevel" (:8100)
    #[tokio::test]
    async fn a_triggered_cast_shares_its_parents_ledger() {
        let (mut fixture, caster) = arrange(vec![
            modified_spell(FIREBALL),
            spellmod_aura(
                CLEARCASTING,
                spells::SPELLMOD_COST,
                auras::AURA_ADD_PCT_MODIFIER,
                -100,
                1,
            ),
        ]);
        grant(&mut fixture, caster, CLEARCASTING);

        assert!(fixture.map().open_spell_mod_scope_for(caster, FIREBALL));
        fixture
            .map()
            .consume_spell_mods_by_id(caster, FIREBALL, spells::SPELLMOD_COST, 100);
        // A trigger nested inside: it must NOT be handed ownership.
        assert!(
            !fixture.map().open_spell_mod_scope_for(caster, 9_999),
            "a nested cast only deepens the parent's scope"
        );
        fixture
            .map()
            .close_spell_mod_scope(caster, SpellModOutcome::Success);
        assert_eq!(
            charges(&mut fixture, caster, CLEARCASTING),
            Some(1),
            "closing the nested frame cashes in nothing"
        );

        fixture
            .map()
            .close_spell_mod_scope(caster, SpellModOutcome::Success);
        assert_eq!(
            charges(&mut fixture, caster, CLEARCASTING),
            None,
            "the owning frame is the one that takes the charge"
        );
    }

    /// A pet's cast opens the spellmod scope of its OWNER, the player whose modifiers it folds. A
    /// charged owner modifier the pet's cast spends is booked against that cast — taken when it
    /// succeeds, handed back when it fails — not taken on the spot as if no cast were running.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast`'s
    /// `SpellModRAII spellModController(this, m_trueCaster->GetSpellModOwner())` (:3163) over
    /// classic/src/game/Entities/Pet.cpp `Pet::GetSpellModOwner` (:596-602)
    #[tokio::test]
    async fn a_pets_cast_books_its_owners_charge_against_its_own_scope() {
        let (mut fixture, owner) = arrange(vec![
            modified_spell(FIREBALL),
            spellmod_aura(
                CLEARCASTING,
                spells::SPELLMOD_COST,
                auras::AURA_ADD_PCT_MODIFIER,
                -100,
                1,
            ),
        ]);
        grant(&mut fixture, owner, CLEARCASTING);
        let pet = fixture.spawn_creature(|creature| creature.level = 60);
        crate::world::lifecycle_tests::tame(&mut fixture, owner, pet, 60);

        assert!(
            fixture.map().open_spell_mod_scope_for(pet, FIREBALL),
            "the pet's cast owns its owner's spellmod scope"
        );
        fixture
            .map()
            .consume_spell_mods_by_id(pet, FIREBALL, spells::SPELLMOD_COST, 100);
        assert_eq!(
            charges(&mut fixture, owner, CLEARCASTING),
            Some(1),
            "the charge is recorded against the pet's cast, not taken on the spot"
        );
        fixture
            .map()
            .close_spell_mod_scope(pet, SpellModOutcome::Cancelled);
        assert_eq!(
            charges(&mut fixture, owner, CLEARCASTING),
            Some(1),
            "a pet cast that fails hands the owner's charge back"
        );

        fixture.map().open_spell_mod_scope_for(pet, FIREBALL);
        fixture
            .map()
            .consume_spell_mods_by_id(pet, FIREBALL, spells::SPELLMOD_COST, 100);
        fixture
            .map()
            .close_spell_mod_scope(pet, SpellModOutcome::Success);
        assert_eq!(
            charges(&mut fixture, owner, CLEARCASTING),
            None,
            "a pet cast that succeeds takes the owner's charge"
        );
    }

    /// `spellPriority` decides which of two charged cost procs is spent: the list is folded highest
    /// priority first, and the running-value break spares whatever comes after the cost has already
    /// reached zero. This is why the reference forces shaman Clearcasting to priority 100 — "need to
    /// be applied before elemental mastery".
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::AddSpellMod`'s
    /// `sort(SpellModifierComparator())` (:16868) + classic/src/game/Spells/SpellAuras.cpp
    /// `Aura::HandleAddModifier`'s `case 16246: priority = 100` (:915)
    #[tokio::test]
    async fn spell_priority_decides_which_charged_cost_proc_is_spent() {
        let mut first = spellmod_aura(
            CLEARCASTING,
            spells::SPELLMOD_COST,
            auras::AURA_ADD_PCT_MODIFIER,
            -100,
            1,
        );
        first.spell_priority = 100;
        let mut second = spellmod_aura(
            16_166, // Elemental Mastery's stand-in
            spells::SPELLMOD_COST,
            auras::AURA_ADD_PCT_MODIFIER,
            -100,
            1,
        );
        second.spell_priority = 0;
        let (mut fixture, caster) = arrange(vec![modified_spell(FIREBALL), first, second]);
        // Granted in the order that would spend the WRONG one if priority were ignored.
        grant(&mut fixture, caster, 16_166);
        grant(&mut fixture, caster, CLEARCASTING);

        fixture.map().open_spell_mod_scope_for(caster, FIREBALL);
        fixture
            .map()
            .consume_spell_mods_by_id(caster, FIREBALL, spells::SPELLMOD_COST, 300);
        fixture
            .map()
            .close_spell_mod_scope(caster, SpellModOutcome::Success);

        assert_eq!(
            charges(&mut fixture, caster, CLEARCASTING),
            None,
            "the higher-priority proc is folded in first and pays for the cast"
        );
        assert_eq!(
            charges(&mut fixture, caster, 16_166),
            Some(1),
            "the break spares the one behind it — the cost was already zero"
        );
    }

    /// With no cast owning the scope the reference does not defer the charge, it takes it there and
    /// then. That arm is reachable from every `ApplySpellMod` outside a `Spell` (the cooldown and
    /// global-cooldown folds), and dropping it would leave a charge recorded against a ledger
    /// nothing ever closes.
    ///
    /// upstream: classic/src/game/Entities/Player.h `Player::ApplySpellMod`'s
    /// `if (!m_consumedMods)` → `consumedFiniteMods` → `RemoveAuraCharge` (:2606, :2624)
    #[tokio::test]
    async fn a_fold_outside_any_cast_takes_the_charge_on_the_spot() {
        let (mut fixture, caster) = arrange(vec![
            modified_spell(FIREBALL),
            spellmod_aura(
                PRESENCE_OF_MIND,
                spells::SPELLMOD_CASTING_TIME,
                auras::AURA_ADD_PCT_MODIFIER,
                -100,
                1,
            ),
        ]);
        grant(&mut fixture, caster, PRESENCE_OF_MIND);

        fixture.map().consume_spell_mods_by_id(
            caster,
            FIREBALL,
            spells::SPELLMOD_CASTING_TIME,
            3000,
        );

        assert_eq!(
            charges(&mut fixture, caster, PRESENCE_OF_MIND),
            None,
            "no scope to defer to means the charge goes immediately"
        );
    }

    /// A triggered cast never re-runs `CheckCast`, so it never prices the spell with `finalUse` and
    /// never eats a free-cast proc. A proc landing while Clearcasting is up must leave it standing.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare`'s triggered arm calling
    /// `cast(true)` (:3094), which skips the `CheckCast(false)` at `Spell::cast` (:3199)
    #[tokio::test]
    async fn a_triggered_cast_does_not_eat_a_free_cast_proc() {
        let (mut fixture, caster) = arrange(vec![
            modified_spell(FIREBALL),
            spellmod_aura(
                CLEARCASTING,
                spells::SPELLMOD_COST,
                auras::AURA_ADD_PCT_MODIFIER,
                -100,
                1,
            ),
        ]);
        grant(&mut fixture, caster, CLEARCASTING);

        execute_cast(fixture.map(), caster, FIREBALL, caster, 0, None, None, true);

        assert_eq!(
            charges(&mut fixture, caster, CLEARCASTING),
            Some(1),
            "a proc-triggered cast is free anyway and leaves the buff for a real one"
        );
    }

    /// A cast that `FillTargetMap` fails (`SPELL_FAILED_BAD_TARGETS`) never reaches
    /// `spellModController.SetSuccess()`, so the free-cast charge its `CheckCast(false)` priced in is
    /// handed back by `~SpellModRAII` — the Clearcasting proc survives for the next real cast.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::cast` (:3260-3269) + `SpellModRAII`
    /// (:8098-8111) over classic/src/game/Entities/Player.cpp
    /// `Player::ResetSpellModsDueToCanceledSpell` (:16933)
    #[tokio::test]
    async fn a_cast_failing_its_target_map_keeps_the_free_cast_charge() {
        const CREATURE_TYPE_HUMANOID: u8 = 7;
        /// `CreatureType` 6 (undead) as a `TargetCreatureType` mask bit.
        const UNDEAD_MASK: u32 = 1 << 5;
        let mut fireball = modified_spell(FIREBALL);
        fireball.effect = [6, 0, 0];
        fireball.apply_aura = [auras::AURA_DUMMY, 0, 0];
        fireball.implicit_target_a = [6, 0, 0]; // TARGET_UNIT_ENEMY
        fireball.target_creature_type = UNDEAD_MASK;
        fireball.attributes_ex = spells::SPELL_ATTR_EX_REQUIRE_ALL_TARGETS;
        let (mut fixture, caster) = arrange(vec![
            fireball,
            spellmod_aura(
                CLEARCASTING,
                spells::SPELLMOD_COST,
                auras::AURA_ADD_PCT_MODIFIER,
                -100,
                1,
            ),
        ]);
        grant(&mut fixture, caster, CLEARCASTING);
        let humanoid = fixture.spawn_creature(|creature| {
            creature.creature_type = CREATURE_TYPE_HUMANOID;
            creature.faction = 21;
            creature.position.x = 3.0;
        });

        execute_cast(
            fixture.map(),
            caster,
            FIREBALL,
            humanoid,
            0,
            None,
            None,
            false,
        );

        assert_eq!(
            charges(&mut fixture, caster, CLEARCASTING),
            Some(1),
            "the cast never went off, so its free-cast charge is handed back"
        );

        // Control: the same cast at a target its creature-type mask admits does spend the charge.
        let undead = fixture.spawn_creature(|creature| {
            creature.creature_type = 6;
            creature.faction = 21;
            creature.position.x = 3.0;
        });
        execute_cast(
            fixture.map(),
            caster,
            FIREBALL,
            undead,
            0,
            None,
            None,
            false,
        );
        assert_eq!(
            charges(&mut fixture, caster, CLEARCASTING),
            None,
            "a cast that goes off pays with the proc"
        );
    }

    /// Skinning has a server-side skill gate: a corpse whose `ReqValue` is above the skinner's skill
    /// is `LOW_CASTLEVEL`, and an orange corpse fails `TRY_AGAIN` some of the time when the cast
    /// completes — never at cast start, and never for a skinner at the cap.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5503-5531)
    #[tokio::test]
    async fn skinning_needs_the_skill_and_an_orange_corpse_can_fail() {
        use crate::entities::{Creature, Entity, SkillRank};
        use crate::spells::CastFailure;
        use crate::world::loot_state::{CreatureLootStatus, set_loot_status};
        /// `SPELL_EFFECT_SKINNING`.
        const SKINNING_EFFECT: i32 = 95;
        const SKINNING: u16 = 393;
        const UNIT_FLAG_SKINNABLE: u32 = 0x0400_0000;

        // Arrange
        let mut skin = SpellTemplate::test_zeroed();
        skin.id = 8_613;
        skin.effect = [SKINNING_EFFECT, 0, 0];
        let mut fixture = TestMap::new().with_spells([skin.clone()]);
        let skinner = |fixture: &mut TestMap, value: u16| {
            fixture.spawn_player(move |player| {
                player.skills.push(SkillRank {
                    skill: SKINNING,
                    value,
                    max: 300,
                    temp_bonus: 0,
                    perm_bonus: 0,
                });
            })
        };
        let corpse = |fixture: &mut TestMap, level: u8| {
            let body = fixture.spawn_creature(|creature: &mut Creature| {
                creature.health = 0;
                creature.level = level;
            });
            if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(body) {
                creature.unit_flags |= UNIT_FLAG_SKINNABLE;
            }
            set_loot_status(fixture.map(), body, CreatureLootStatus::Looted, false);
            body
        };
        let novice = skinner(&mut fixture, 1);
        let journeyman = skinner(&mut fixture, 60);
        let master = skinner(&mut fixture, 300);
        let level_30 = corpse(&mut fixture, 30);
        let level_14 = corpse(&mut fixture, 14);

        // Act + Assert — a skill-1 skinner cannot touch a level-30 beast (ReqValue 200).
        assert_eq!(
            super::skinning_refusal(fixture.map(), novice, &skin, level_30, true),
            Some(CastFailure::LOW_CASTLEVEL)
        );
        // A level-14 beast (ReqValue 40) never fails at cast start…
        assert_eq!(
            super::skinning_refusal(fixture.map(), journeyman, &skin, level_14, true),
            None
        );
        // …but fails `40 > irand(35, 97)` about 8% of the time when the cast completes.
        let failed = (0..1_000)
            .filter(|_| {
                super::skinning_refusal(fixture.map(), journeyman, &skin, level_14, false)
                    == Some(CastFailure::TRY_AGAIN)
            })
            .count();
        assert!(
            (20..200).contains(&failed),
            "an orange corpse fails some attempts: {failed}/1000"
        );
        // A skinner at the cap never fails the roll.
        assert!((0..200).all(|_| {
            super::skinning_refusal(fixture.map(), master, &skin, level_30, false).is_none()
        }));
    }

    /// An open-lock cast is refused at cast start with upstream's own reason, not let through to
    /// fail silently at the effect: Pick Lock on a box above the rogue's Lockpicking is
    /// `LOW_CASTLEVEL`, on a box already picked `ALREADY_OPEN`, and Opening at a chest only a key
    /// opens is `BAD_TARGETS` unless the spell is cast from that key. When the cast completes, a
    /// chest another player is looting is `CHEST_IN_USE`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5533-5592) and
    /// `Spell::CanOpenLock` (:7247-7307)
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "four refusals and the passes beside them"
    )]
    async fn an_open_lock_cast_names_why_it_cannot_open() {
        use crate::entities::{Entity, OwnedItem, SkillRank};
        /// `SPELL_EFFECT_OPEN_LOCK`.
        const OPEN_LOCK: i32 = 33;
        const PICK_LOCK: u32 = 1804;
        const OPENING: u32 = 6477;
        /// `LOCKTYPE_PICKLOCK` / `LOCKTYPE_OPEN`.
        const LOCKTYPE_PICKLOCK: i32 = 1;
        const LOCKTYPE_OPEN: i32 = 5;
        const HARD_LOCK: u32 = 5;
        const EASY_LOCK: u32 = 6;
        const KEY_LOCK: u32 = 7;
        const KEY: u32 = 5_000;
        const ITEM_DYNFLAG_UNLOCKED: u32 = 0x0000_0004;
        const REASON_OFFSET: usize = 5;
        let open_lock = |id: u32, lock_type: i32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [OPEN_LOCK, 0, 0];
            spell.misc_value = [lock_type, 0, 0];
            spell
        };
        let mut fixture = TestMap::new()
            .with_spells([
                open_lock(PICK_LOCK, LOCKTYPE_PICKLOCK),
                open_lock(OPENING, LOCKTYPE_OPEN),
            ])
            .with_dbc(|dbc| {
                dbc.push_lock(HARD_LOCK, 1, 175);
                dbc.push_lock(EASY_LOCK, 1, 1);
                dbc.push_key_lock(KEY_LOCK, KEY);
            });
        let mut hard_box = OwnedItem::test_dummy(900_100);
        hard_box.lock_id = HARD_LOCK;
        hard_box.slot = crate::inventory::BACKPACK_START;
        let mut picked_box = OwnedItem::test_dummy(900_101);
        picked_box.lock_id = EASY_LOCK;
        picked_box.dyn_flags = ITEM_DYNFLAG_UNLOCKED;
        picked_box.slot = crate::inventory::BACKPACK_START + 1;
        let (hard, picked) = (hard_box.guid, picked_box.guid);
        let rogue = fixture.spawn_player(move |player| {
            player.items.extend([hard_box, picked_box]);
            player.spells.extend([PICK_LOCK, OPENING]);
            player.skills.push(SkillRank {
                skill: 633,
                value: 50,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });
        let chest = fixture.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::CHEST;
            object.data[0] = KEY_LOCK;
        });
        let refusal = |fixture: &mut TestMap,
                       spell: u32,
                       target: Option<ObjectGuid>,
                       item_target: Option<ObjectGuid>|
         -> Option<u8> {
            let _ = fixture.drain_packets(rogue);
            let _ = begin_cast(fixture.map(), rogue, spell, target, None, item_target, None);
            fixture
                .drain_packets(rogue)
                .iter()
                .rev()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == crate::update::SMSG_CAST_RESULT
                            && body.get(4) == Some(&2) =>
                    {
                        body.get(REASON_OFFSET).copied()
                    }
                    _ => None,
                })
        };

        assert_eq!(
            refusal(&mut fixture, PICK_LOCK, None, Some(hard)),
            Some(crate::spells::CastFailure::LOW_CASTLEVEL.get()),
            "Lockpicking 50 cannot pick a 175 lock"
        );
        assert_eq!(
            refusal(&mut fixture, PICK_LOCK, None, Some(picked)),
            Some(crate::spells::CastFailure::ALREADY_OPEN.get())
        );
        assert_eq!(
            refusal(&mut fixture, OPENING, Some(chest), None),
            Some(crate::spells::CastFailure::BAD_TARGETS.get()),
            "only the key opens the chest"
        );

        // Cast from the key, the same chest passes CanOpenLock — until another player is
        // looting it, which the completion check refuses.
        let mut key_item = OwnedItem::test_dummy(900_102);
        key_item.entry = KEY;
        key_item.slot = crate::inventory::BACKPACK_START + 2;
        let key_guid = key_item.guid;
        if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(rogue) {
            player.items.push(key_item);
        }
        let spell = open_lock(OPENING, LOCKTYPE_OPEN);
        assert_eq!(
            super::open_lock_refusal(
                fixture.map(),
                rogue,
                &spell,
                chest,
                None,
                Some(key_guid),
                true
            ),
            None,
            "the key way opens for the spell cast from that key"
        );
        let looter = fixture.spawn_player(|_| {});
        fixture.map().sim.loot_state.looting.insert(looter, chest);
        assert_eq!(
            super::open_lock_refusal(
                fixture.map(),
                rogue,
                &spell,
                chest,
                None,
                Some(key_guid),
                false
            ),
            Some(crate::spells::CastFailure::CHEST_IN_USE)
        );
    }

    /// A TRIGGERED open-lock cast made from an item opens a lock that item is the key of: its
    /// `CheckCast` reads `m_CastItem`, which `CastSpell(…, item)` sets for a triggered cast as for
    /// any other. Cast with no item, the same chest is `BAD_TARGETS`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5533-5592) →
    /// `Spell::CanOpenLock` (`m_CastItem->GetEntry() == lockInfo->Index[j]`)
    #[tokio::test]
    async fn a_triggered_open_lock_cast_from_a_key_opens_its_lock() {
        use crate::entities::OwnedItem;
        const OPEN_LOCK: i32 = 33;
        const OPENING: u32 = 6477;
        const LOCKTYPE_OPEN: i32 = 5;
        const KEY_LOCK: u32 = 7;
        const KEY: u32 = 5_000;
        let mut opening = SpellTemplate::test_zeroed();
        opening.id = OPENING;
        opening.effect = [OPEN_LOCK, 0, 0];
        opening.misc_value = [LOCKTYPE_OPEN, 0, 0];
        let mut fixture = TestMap::new()
            .with_spells([opening])
            .with_dbc(|dbc| dbc.push_key_lock(KEY_LOCK, KEY));
        let mut key_item = OwnedItem::test_dummy(900_110);
        key_item.entry = KEY;
        key_item.slot = crate::inventory::BACKPACK_START;
        let key_guid = key_item.guid;
        let rogue = fixture.spawn_player(move |player| player.items.push(key_item));
        let chest = fixture.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::CHEST;
            object.data[0] = KEY_LOCK;
        });
        let key_cast = super::ItemCast {
            item: key_guid,
            base_charges: 0,
        };

        let keyless = super::execute_cast_reporting(
            fixture.map(),
            rogue,
            OPENING,
            chest,
            0,
            None,
            None,
            true,
        );
        let keyed = super::execute_cast_reporting(
            fixture.map(),
            rogue,
            OPENING,
            chest,
            0,
            Some(key_cast),
            None,
            true,
        );

        assert!(!keyless, "with no cast item the key lock refuses the cast");
        assert!(
            keyed,
            "cast from the key, the triggered open-lock goes through"
        );
    }

    /// Pick Lock as `Spell.dbc` ships it: `EffectBasePoints` 4 + `EffectBaseDice` 1, 5 points per
    /// level from base level 1, and a `SkillLineAbility` row tying it to Lockpicking.
    fn pick_lock_fixture(lockpicking: u16, lock_value: i32) -> (TestMap, ObjectGuid, ObjectGuid) {
        use crate::entities::{OwnedItem, SkillRank};
        const PICK_LOCK: u32 = 1804;
        const LOCKPICKING: u16 = 633;
        const LOCK: u32 = 9;
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = PICK_LOCK;
        spell.effect = [33, 0, 0];
        spell.misc_value = [1, 0, 0];
        spell.base_points = [4, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.die_sides = [1, 0, 0];
        spell.real_points_per_level = [5.0, 0.0, 0.0];
        spell.base_level = 1;
        spell.spell_level = 1;
        let mut fixture = TestMap::new().with_spells([spell]).with_dbc(|dbc| {
            dbc.push_lock(LOCK, 1, lock_value);
            dbc.push_skill_line_ability(PICK_LOCK, LOCKPICKING);
        });
        let mut lockbox = OwnedItem::test_dummy(900_200);
        lockbox.lock_id = LOCK;
        lockbox.slot = crate::inventory::BACKPACK_START;
        let lockbox_guid = lockbox.guid;
        let rogue = fixture.spawn_player(move |player| {
            player.items.push(lockbox);
            player.skills.push(SkillRank {
                skill: LOCKPICKING,
                value: lockpicking,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });
        (fixture, rogue, lockbox_guid)
    }

    /// `CanOpenLock` measures the lock against the spell's EFFECT VALUE, which ranks by the
    /// player's skill in whole steps of five: Lockpicking 74 picks as 70 and cannot open a 72
    /// lock; at 75 it can.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CanOpenLock` — `skillValue =
    /// CalculateSpellEffectValue(effIndex, nullptr)`, scaled by `GetSpellRank / 5`
    /// (Player.cpp `Player::GetSpellRank` → `GetSkillValue(skillLine)`).
    #[tokio::test]
    async fn a_lock_is_measured_against_the_spells_effect_value() {
        for (skill, expected) in [
            (74, Some(crate::spells::CastFailure::LOW_CASTLEVEL)),
            (75, None),
        ] {
            let (mut fixture, rogue, lockbox) = pick_lock_fixture(skill, 72);
            let spell = fixture
                .map()
                .sim
                .spell_store
                .get(1804)
                .cloned()
                .expect("Pick Lock");
            assert_eq!(
                super::open_lock_refusal(
                    fixture.map(),
                    rogue,
                    &spell,
                    rogue,
                    Some(lockbox),
                    None,
                    true
                ),
                expected,
                "Lockpicking {skill}"
            );
        }
    }

    /// The orange-band failure roll is part of the cast's completion check (`TRY_AGAIN`, a cast
    /// result the player sees), never of the cast start.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` — `if (!strict && skillId !=
    /// SKILL_NONE) … reqSkillValue > irand(skillValue - 25, skillValue + 37) → TRY_AGAIN`.
    #[tokio::test]
    async fn the_orange_lock_roll_belongs_to_the_completion_check() {
        // A 75 lock at an effective 75: every roll below 75 fails, 25 of 63 outcomes.
        let (mut fixture, rogue, lockbox) = pick_lock_fixture(75, 75);
        let spell = fixture
            .map()
            .sim
            .spell_store
            .get(1804)
            .cloned()
            .expect("Pick Lock");
        let mut tries = (0..200).map(|_| {
            super::open_lock_refusal(
                fixture.map(),
                rogue,
                &spell,
                rogue,
                Some(lockbox),
                None,
                false,
            )
        });
        assert!(
            tries.any(|refusal| refusal == Some(crate::spells::CastFailure::TRY_AGAIN)),
            "two hundred orange picks never failed"
        );
        for _ in 0..200 {
            assert_eq!(
                super::open_lock_refusal(
                    fixture.map(),
                    rogue,
                    &spell,
                    rogue,
                    Some(lockbox),
                    None,
                    true
                ),
                None,
                "the cast start never rolls"
            );
        }
    }

    /// A game object's lock is refused in a battleground to a player who may not use battleground
    /// objects (`TRY_AGAIN`), and to a player under `UNIT_FLAG_IMMUNE` when the object cannot be
    /// used under immunity (`DAMAGE_IMMUNE`).
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast`'s `SPELL_EFFECT_OPEN_LOCK` arm
    /// — `InBattleGround() && !CanUseBattleGroundObject()` and `CannotBeUsedUnderImmunity() &&
    /// HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_IMMUNE)`; Player.cpp `Player::CanUseBattleGroundObject`
    /// (`IsAlive() && !isTotalImmune()`).
    #[tokio::test]
    async fn a_lock_refuses_a_battleground_outsider_and_an_immune_opener() {
        const OPENING: u32 = 3365;
        const LOCK: u32 = 10;
        const UNIT_FLAG_IMMUNE: u32 = 0x8000_0000;
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = OPENING;
        spell.effect = [33, 0, 0];
        spell.misc_value = [5, 0, 0];
        let chest = |fixture: &mut TestMap| {
            fixture.spawn_gameobject(|object| {
                object.go_type = crate::entities::go_type::CHEST;
                object.data[0] = LOCK;
            })
        };

        let mut field = TestMap::new()
            .with_map_id(489, 1)
            .with_dbc(|dbc| dbc.push_lock(LOCK, 5, 1));
        let dead = field.spawn_player(|player| player.health = 0);
        let alive = field.spawn_player(|_| {});
        let box_in_bg = chest(&mut field);
        assert_eq!(
            super::open_lock_refusal(field.map(), dead, &spell, box_in_bg, None, None, true),
            Some(crate::spells::CastFailure::TRY_AGAIN)
        );
        assert_eq!(
            super::open_lock_refusal(field.map(), alive, &spell, box_in_bg, None, None, true),
            None,
            "a living, vulnerable player uses it"
        );

        let mut world = TestMap::new().with_dbc(|dbc| dbc.push_lock(LOCK, 5, 1));
        let bubbled = world.spawn_player(|player| player.unit_flags |= UNIT_FLAG_IMMUNE);
        let box_outside = chest(&mut world);
        assert_eq!(
            super::open_lock_refusal(world.map(), bubbled, &spell, box_outside, None, None, true),
            Some(crate::spells::CastFailure::DAMAGE_IMMUNE)
        );
    }
}

/// The caster's `SMSG_CAST_RESULT` tail and status as `Spell::SendCastResult` shapes them from the
/// spell template.
#[cfg(test)]
mod cast_result_tests {
    use shared::ObjectGuid;

    use super::begin_cast;
    use crate::spells::SpellTemplate;
    use crate::world::harness::TestMap;

    /// The `SMSG_CAST_RESULT` bodies `player` was sent.
    fn cast_results(fixture: &mut TestMap, player: ObjectGuid) -> Vec<Vec<u8>> {
        fixture
            .drain_packets(player)
            .into_iter()
            .filter_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == crate::update::SMSG_CAST_RESULT =>
                {
                    Some(body)
                }
                _ => None,
            })
            .collect()
    }

    /// A missing reagent is named on the wire: `SPELL_FAILED_REAGENTS` carries the item id.
    ///
    /// Derivation: `Spell::CheckItems` (Spell.cpp:6589-6593) `!p_caster->HasItemCount(itemid,
    /// itemcount)` → `m_param1 = itemid; return SPELL_FAILED_REAGENTS;`, then
    /// `Spell::SendCastResult` writes `uint32(spellInfo->Id)`, `uint8(2)`, `uint8(0x5C)` and
    /// `case SPELL_FAILED_REAGENTS: data << param1;` (:3883-3885). Spell 2149 with reagent 2318
    /// x1, none in the bags: `65 08 00 00 | 02 | 5C | 0E 09 00 00` — ten bytes.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3883-3885)
    #[tokio::test]
    async fn a_missing_reagent_names_its_item_on_the_wire() {
        const SPELL: u32 = 2149;
        const REAGENT: u32 = 2318;
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL;
        spell.effect = [24, 0, 0];
        spell.reagents[0] = (REAGENT, 1);
        let mut fixture = TestMap::new().with_spells([spell]);
        let crafter = fixture.spawn_player(|player| player.spells.push(SPELL));
        let _ = fixture.drain_packets(crafter);

        let _ = begin_cast(fixture.map(), crafter, SPELL, None, None, None, None);

        assert_eq!(
            cast_results(&mut fixture, crafter),
            vec![vec![
                0x65, 0x08, 0x00, 0x00, 0x02, 0x5C, 0x0E, 0x09, 0x00, 0x00
            ]],
            "SPELL_FAILED_REAGENTS carries param1, the missing reagent's item id"
        );
    }

    /// `SPELL_FAILED_NOT_READY` on a `SPELL_ATTR_COOLDOWN_ON_EVENT` spell carries one more word:
    /// whether the cooldown is the permanent "wait for the event" lock.
    ///
    /// Derivation: `Spell::SendCastResult` (Spell.cpp:3855-3858) `case SPELL_FAILED_NOT_READY: if
    /// (HasAttribute(SPELL_ATTR_COOLDOWN_ON_EVENT)) data << uint32(caster->
    /// IsSpellOnPermanentCooldown(*spellInfo));`, and `IsSpellOnPermanentCooldown`
    /// (Object.cpp:2757-2770) is the live record's `IsPermanent()`. Stealth (1784 = `F8 06 00 00`,
    /// `NOT_READY` = 0x3C) recast while the at-cast lock holds: `F8 06 00 00 | 02 | 3C | 01 00 00 00`;
    /// during the post-fade cooldown: `... | 00 00 00 00`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3855-3858)
    #[tokio::test]
    async fn not_ready_on_a_cooldown_on_event_spell_carries_the_permanent_flag() {
        const STEALTH: u32 = 1784;
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = STEALTH;
        spell.attributes = crate::spells::SPELL_ATTR_COOLDOWN_ON_EVENT;
        let refusal = |ready_in: std::time::Duration| {
            let mut fixture = TestMap::new().with_spells([spell.clone()]);
            let rogue = fixture.spawn_player(|player| player.spells.push(STEALTH));
            fixture
                .map()
                .sim
                .cooldown_state
                .spell
                .insert((rogue, STEALTH), tokio::time::Instant::now() + ready_in);
            let _ = fixture.drain_packets(rogue);
            let _ = begin_cast(fixture.map(), rogue, STEALTH, None, None, None, None);
            cast_results(&mut fixture, rogue)
        };

        assert_eq!(
            refusal(super::super::cooldown_state::PERMANENT_COOLDOWN),
            vec![vec![
                0xF8, 0x06, 0x00, 0x00, 0x02, 0x3C, 0x01, 0x00, 0x00, 0x00
            ]],
            "the permanent on-event lock is reported as 1"
        );
        assert_eq!(
            refusal(std::time::Duration::from_secs(10)),
            vec![vec![
                0xF8, 0x06, 0x00, 0x00, 0x02, 0x3C, 0x00, 0x00, 0x00, 0x00
            ]],
            "a running post-fade cooldown is reported as 0"
        );
    }

    /// A spell flagged `SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE` fails SILENTLY: the caster is
    /// sent the five-byte OK form, not status 2 plus a reason.
    ///
    /// Derivation: `Spell::SendCastResult` (Spell.cpp:3846-3897) writes `uint32(spellInfo->Id)`,
    /// then `if (result != SPELL_CAST_OK && !HasAttribute(SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE))
    /// { uint8(2); uint8(reason); … } else data << uint8(0);` (0x80, SpellDefines.h:109). Bear Trap
    /// (9437 = `DD 24 00 00`) refused on its cooldown: `DD 24 00 00 | 00` — five bytes, where an
    /// ordinary spell sends `DD 24 00 00 | 02 | 3C`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3849, :3896-3897)
    #[tokio::test]
    async fn a_do_not_report_spell_fails_with_the_ok_form() {
        const BEAR_TRAP: u32 = 9437;
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = BEAR_TRAP;
        spell.attributes_ex2 = 0x0000_0080;
        let mut fixture = TestMap::new().with_spells([spell]);
        let caster = fixture.spawn_player(|player| player.spells.push(BEAR_TRAP));
        fixture.map().sim.cooldown_state.spell.insert(
            (caster, BEAR_TRAP),
            tokio::time::Instant::now() + std::time::Duration::from_secs(10),
        );
        let _ = fixture.drain_packets(caster);

        let _ = begin_cast(fixture.map(), caster, BEAR_TRAP, None, None, None, None);

        assert_eq!(
            cast_results(&mut fixture, caster),
            vec![vec![0xDD, 0x24, 0x00, 0x00, 0x00]],
            "a DO_NOT_REPORT_SPELL_FAILURE spell's failure goes out as status 0"
        );
    }

    /// A passive spell's refusal hides its reason behind `SPELL_FAILED_DONT_REPORT` (0x17), while
    /// the tail the ORIGINAL reason calls for still follows: the reference switches on `result`,
    /// not on the byte it wrote.
    ///
    /// Derivation: Spell.cpp:3852 `uint8(!IsPassiveSpell(spellInfo) ? result :
    /// SPELL_FAILED_DONT_REPORT)`, then `case SPELL_FAILED_REAGENTS: data << param1;`. A passive
    /// spell 2149 with a missing reagent 2318: `65 08 00 00 | 02 | 17 | 0E 09 00 00`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3852, :3883-3885)
    #[tokio::test]
    async fn a_passive_spells_refusal_is_reported_as_dont_report() {
        const SPELL: u32 = 2149;
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL;
        spell.attributes = 0x40; // SPELL_ATTR_PASSIVE
        spell.reagents[0] = (2318, 1);
        let mut fixture = TestMap::new().with_spells([spell]);
        let caster = fixture.spawn_player(|_| {});

        let (_, body) = super::cast_failure_packet(
            fixture.map(),
            caster,
            SPELL,
            crate::spells::CastFailure::REAGENTS,
            2318,
        );

        assert_eq!(
            body,
            vec![0x65, 0x08, 0x00, 0x00, 0x02, 0x17, 0x0E, 0x09, 0x00, 0x00]
        );
    }

    /// A single-target melee/ranged cast that misses takes the `finish_all_missed_cast` early
    /// return — it must still train the caster's weapon skill on `MISS`/`DODGE`/`PARRY`/`BLOCK`,
    /// otherwise a warrior/hunter with low bow skill missing most shots can never skill up.
    #[tokio::test]
    async fn missed_single_target_ranged_shot_still_trains_bow_skill() {
        const SHOOT_BOW: u32 = 2480;
        const SKILL_BOWS: u16 = 45;
        const WEAPON_BOW: u8 = 2;

        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SHOOT_BOW;
        spell.dmg_class = crate::spells::DAMAGE_CLASS_RANGED;
        spell.attributes = crate::spells::SPELL_ATTR_USES_RANGED_SLOT;
        spell.attributes_ex3 = crate::spells::SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK;
        spell.effect[0] = 58; // SPELL_EFFECT_WEAPON_DAMAGE
        spell.implicit_target_a[0] = 6; // TARGET_UNIT_ENEMY

        let mut fixture = TestMap::new().with_spells([spell.clone()]);
        let warrior = fixture.spawn_player(|player| {
            player.level = 38;
            player.class = 1;
            player.skills.push(crate::entities::SkillRank {
                skill: SKILL_BOWS,
                value: 1,
                max: 190,
                perm_bonus: 0,
                temp_bonus: 0,
            });
            let mut bow = crate::entities::OwnedItem::test_dummy(1);
            bow.bag = 255;
            bow.slot = 17;
            bow.item_class = 2;
            bow.item_subclass = WEAPON_BOW;
            player.items.push(bow);
        });
        let mob = fixture.spawn_creature(|creature| {
            creature.level = 60;
        });

        for _ in 0..40 {
            super::train_combat_skills(
                fixture.map(),
                warrior,
                &spell,
                &[],
                &[(mob, crate::world::SpellMiss::MISS)],
            );
        }

        let bows = match fixture.map().sim.map.get(warrior) {
            Some(crate::Entity::Player(player)) => player
                .skills
                .iter()
                .find(|rank| rank.skill == SKILL_BOWS)
                .map_or(0, |rank| rank.value),
            _ => 0,
        };
        assert!(
            bows > 1,
            "missed single-target Shoot Bow must still train Bows: stayed at {bows}"
        );
    }

    /// Wand `Shoot` (5019) has `dmg_class = MAGIC` and `SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK`:
    /// it must train Wands (skill 228) on hit and miss alike.
    #[tokio::test]
    async fn wand_shoot_trains_wand_skill() {
        const WAND_SHOOT: u32 = 5019;
        const SKILL_WANDS: u16 = 228;
        const WEAPON_WAND: u8 = 19;

        let mut spell = SpellTemplate::test_zeroed();
        spell.id = WAND_SHOOT;
        spell.dmg_class = 1; // SPELL_DAMAGE_CLASS_MAGIC
        spell.attributes = crate::spells::SPELL_ATTR_USES_RANGED_SLOT;
        spell.attributes_ex2 = crate::spells::SPELL_ATTR_EX2_AUTO_REPEAT;
        spell.attributes_ex3 = crate::spells::SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK;

        let mut fixture = TestMap::new().with_spells([spell.clone()]);
        let mage = fixture.spawn_player(|player| {
            player.level = 38;
            player.class = 8;
            player.skills.push(crate::entities::SkillRank {
                skill: SKILL_WANDS,
                value: 1,
                max: 190,
                perm_bonus: 0,
                temp_bonus: 0,
            });
            let mut wand = crate::entities::OwnedItem::test_dummy(2);
            wand.bag = 255;
            wand.slot = 17;
            wand.item_class = 2;
            wand.item_subclass = WEAPON_WAND;
            player.items.push(wand);
        });
        let mob = fixture.spawn_creature(|creature| {
            creature.level = 38;
        });

        for _ in 0..40 {
            super::train_combat_skills(fixture.map(), mage, &spell, &[(mob, 0, 1)], &[]);
        }

        let wands = match fixture.map().sim.map.get(mage) {
            Some(crate::Entity::Player(player)) => player
                .skills
                .iter()
                .find(|rank| rank.skill == SKILL_WANDS)
                .map_or(0, |rank| rank.value),
            _ => 0,
        };
        assert!(
            wands > 1,
            "wand Shoot (NORMAL_RANGED_ATTACK) must train Wands: stayed at {wands}"
        );
    }
}
