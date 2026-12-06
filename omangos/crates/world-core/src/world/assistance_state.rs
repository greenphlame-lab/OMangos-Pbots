//! The **engage-time** assistance call: the shout a creature makes the instant it is pulled, which
//! lands on its neighbours a couple of seconds later.
//!
//! This is a different mechanism from the other assistance path, and both coexist upstream:
//!
//! | path | who initiates | when | Rust |
//! |---|---|---|---|
//! | check-for-help | the **bystander** | it notices a fight nearby, every tick | [`MapState::check_for_help`](super::MapState::check_for_help) |
//! | **assistance-on-pull** | the **pulled** creature | the moment it enters combat | this module |
//!
//! The shape upstream gives it is deliberate and is what this module reproduces: the receiver list
//! is **snapshotted at the pull** (`Creature::MarkCallAssistanceOnPull`) and only *delivered* after
//! `CreatureCheckForHelpAggroDelay`, so a neighbour that walks into range during the delay is not
//! recruited and one that walks out still is. Delivering the search instead of the snapshot would
//! be the easy mistake and it is observably different: it turns a fixed 2-second-old picture of the
//! camp into a live one.
//!
//! # The two triggers and the `m_AlreadyCallAssistance` latch
//!
//! Upstream `MarkCallAssistanceOnPull` returns the latch's value *from before this call*
//! (`bool stored = m_AlreadyCallAssistance;`) and `TriggerAggroLinkingEvent` fires the assistance
//! call only `if (callAssistance)`. Read alone that looks inverted — a fresh pull has the latch
//! `false`, so nothing would ever be called. It works because upstream reaches
//! `TriggerAggroLinkingEvent` **twice per pull**, in a fixed order:
//!
//! 1. `Unit::EngageInCombatWith` → `AddThreat` → `ThreatManager::addThreatDirectly` fires it for
//!    the brand-new `HostileReference` (ThreatManager.cpp:483). Latch `false` → no call; the latch
//!    is set on the way out.
//! 2. `Unit::EngageInCombatWith` → `SetInCombatWith` → the `creatureNotInCombat` block fires it
//!    again (Unit.cpp:8013). Latch is now `true` → **this** is the call.
//!
//! So `stored` is not a "have I called before" guard: on a fresh pull it suppresses the *first* of
//! the pair, and the observable behaviour is "call assistance **once**, on entering combat".
//!
//! **The latch and the pair are one mechanism and neither survives alone.** Port only trigger 2 and
//! the latch has one reachable value at its only read (`false`) and silences every call; port only
//! trigger 2 without the latch — where this port stood — and a *second* attacker joining a fight
//! already in progress raises nothing at all, because its victim is already in combat and nothing
//! re-enters [`begin_attack`](super::MapState::begin_attack). Both are now here:
//! [`MapState::trigger_aggro_linking_event`] is raised from
//! [`threat_state::add_threat`](super::threat_state::add_threat) on a brand-new hostile reference
//! and from `begin_attack`, and the latch lives in [`AssistanceState::already_called`].
//!
//! The latch is what makes the joiner case fire on its *single* trigger: the creature has been in
//! combat since its own pull, so the latch is still set, and `stored` is `true` the first time it
//! is read. It is cleared when the creature leaves combat
//! ([`clear_threat_for`](super::threat_state::clear_threat_for), upstream's `Unit::CombatStop`).
//!
//! upstream: classic/src/game/Entities/Unit.cpp `Unit::TriggerAggroLinkingEvent`,
//! classic/src/game/Entities/Creature.cpp `Creature::MarkCallAssistanceOnPull` /
//! `Creature::CallAssistanceOnPull`, classic/src/game/AI/BaseAI/CreatureAI.cpp
//! `CreatureAI::HandleAssistanceCall` / `CreatureAI::OnCallForHelp`

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use super::geometry::distance_3d;
use super::{Entity, LinkEvent, MapKind, MapState, combat_math};
use crate::auras;

/// How long `CreatureAI::OnCallForHelp` panics a creature whose faction template flees from a call
/// for help, rather than answering it. upstream: `SetInPanic(10000)`.
const FLEE_FROM_CALL_FOR_HELP_MS: u64 = 10_000;

/// upstream: classic/src/game/AI/BaseAI/AIDefines.h `AI_EVENT_CALL_ASSISTANCE`
const AI_EVENT_CALL_ASSISTANCE: u32 = 13;

/// upstream: classic/src/game/Server/DBCEnums.h `FACTION_TEMPLATE_RESPOND_TO_CALL_FOR_HELP`
const FACTION_TEMPLATE_RESPOND_TO_CALL_FOR_HELP: u16 = 0x0001;

/// upstream: classic/src/game/Server/DBCEnums.h `FACTION_TEMPLATE_FLEE_FROM_CALL_FOR_HELP`
const FACTION_TEMPLATE_FLEE_FROM_CALL_FOR_HELP: u16 = 0x0400;

/// One pulled creature's assistance call, waiting out `CreatureCheckForHelpAggroDelay`.
///
/// upstream: the `UnitLambdaEvent` `Unit::TriggerAggroLinkingEvent` queues on `Unit::m_events`,
/// carrying `callAssistance` + `receiverList` captured at the pull.
#[derive(Debug, Clone)]
pub(crate) struct PendingAssistanceCall {
    /// The creature that was pulled and is doing the shouting.
    pub(crate) caller: ObjectGuid,
    /// Who pulled it — the target the recruits are sent at.
    pub(crate) enemy: ObjectGuid,
    /// The neighbours that passed `AnyAssistCreatureInRangeCheck` **at the pull**. Guids, not
    /// references, precisely because any of them may be dead or gone by delivery.
    pub(crate) receivers: Vec<ObjectGuid>,
    /// When the call lands.
    pub(crate) fire_at: Instant,
}

/// A map's engage-time assistance state.
#[derive(Default)]
pub(crate) struct AssistanceState {
    /// Assistance calls snapshotted at a pull and not yet delivered.
    pub(crate) pending: Vec<PendingAssistanceCall>,
    /// Creatures running a timed panic off this map's own clock: the flee-from-call-for-help arm of
    /// [`call_for_help_response`], a critter's panic (it holds a fight, but its window ends in an
    /// evade rather than back in that fight), and a `DoFlee` with no fight to keep
    /// `CombatState::fleeing_until` on.
    /// upstream: `Unit::SetInPanic`'s panic timer (`PanicMovementGenerator`).
    pub(crate) panic_until: HashMap<ObjectGuid, Instant>,
    /// The creatures running a critter's panic (`ORDER_CRITTER_FLEE`): the window in
    /// [`Self::panic_until`] ends in an evade. Dropped when their combat ends first.
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.h `ORDER_CRITTER_FLEE`
    pub(crate) critter_fleeing: HashSet<ObjectGuid>,
    /// The creatures scattering from a call for help (`ORDER_FLEE_FROM_CALL_FOR_HELP`): the window
    /// in [`Self::panic_until`] ends in an evade, while their faction still flees such calls.
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.h `ORDER_FLEE_FROM_CALL_FOR_HELP`
    pub(crate) fleeing_from_call: HashSet<ObjectGuid>,
    /// The creatures whose `m_AlreadyCallAssistance` latch is **set**. Membership is the `true`
    /// state; absence is `false`, which is also every creature's spawn state.
    ///
    /// Read (and set) by [`MapState::mark_call_assistance_on_pull`], cleared when the creature
    /// leaves combat. See the module docs for why a single set is the whole of the two-trigger
    /// disambiguation.
    ///
    /// upstream: classic/src/game/Entities/Creature.h `Creature::m_AlreadyCallAssistance` (:986),
    /// written through `Creature::SetNoCallAssistance`
    pub(crate) already_called: HashSet<ObjectGuid>,
    /// The creatures whose `m_checkForHelp` is **cleared**, each with the moment the re-enabling
    /// event fires. Armed when a creature enters combat; a creature in it neither draws idle
    /// neighbours into its fight nor answers one, which is what keeps a pull from chain-aggroing
    /// a camp at once. Entries are dropped by [`MapState::check_for_help`] once they lapse.
    ///
    /// upstream: classic/src/game/Entities/Creature.h `Creature::m_checkForHelp`, cleared in
    /// classic/src/game/Entities/Unit.cpp `Unit::SetInCombatState` (:8007-8011) for
    /// `CONFIG_UINT32_CREATURE_CHECK_FOR_HELP_AGGRO_DELAY`
    pub(crate) help_check_resumes_at: HashMap<ObjectGuid, Instant>,
}

/// What a creature does when an assistance call reaches it.
///
/// upstream: the three exits of `CreatureAI::OnCallForHelp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AssistanceResponse {
    /// Run away in panic instead of helping (`SetInPanic` + `ORDER_FLEE_FROM_CALL_FOR_HELP`).
    Flee,
    /// Answer the call: attack the caller's enemy (`AttackStart`).
    Engage,
    /// Do nothing — the faction template does not respond to calls for help.
    Ignore,
}

/// How a creature on faction template `flags` answers a call for help.
///
/// **The flee test comes first, and the order is load-bearing**: 4 of the 1.12 faction templates
/// (36, 81, 149, 188) carry *both* bits, and reversing the two tests makes exactly those templates
/// charge in where they should scatter. A template that is missing from `FactionTemplate.dbc`
/// (`None`) skips the whole block and engages, which is not the same as flags `0` — flags `0`
/// ignores the call.
///
/// Measured 2026-08-06 against the shipped 1.12 `FactionTemplate.dbc` + the live content DB:
/// 191 of 314 templates respond (41,911 of 62,234 live spawns) and 7 flee (5,406 spawns).
///
/// upstream: classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::OnCallForHelp`
pub(crate) fn call_for_help_response(flags: Option<u16>) -> AssistanceResponse {
    match flags {
        Some(flags) => {
            if flags & FACTION_TEMPLATE_FLEE_FROM_CALL_FOR_HELP != 0 {
                AssistanceResponse::Flee
            } else if flags & FACTION_TEMPLATE_RESPOND_TO_CALL_FOR_HELP == 0 {
                AssistanceResponse::Ignore
            } else {
                AssistanceResponse::Engage
            }
        }
        None => AssistanceResponse::Engage,
    }
}

impl MapState {
    /// Everything a creature does the instant it acquires a hostile: the creature-linking AGGRO
    /// event, the creature-group AGGRO fan-out, and — on the second of the pull's two raises — the
    /// assistance shout.
    ///
    /// **This is raised twice per pull and once per joiner**, which is the whole shape upstream
    /// gives it (see the module docs). `Unit::EngageInCombatWith` reaches it through `AddThreat`
    /// (the brand-new `HostileReference`) and then again through `SetInCombatWith`; a second
    /// attacker landing on a creature that is *already* fighting reaches only the first, because
    /// `SetInCombatWith`'s `creatureNotInCombat` block does not run twice.
    ///
    /// The linking and group events therefore fire twice on a pull, exactly as upstream's two
    /// queued `UnitLambdaEvent`s do; both fan-outs are idempotent (a creature already swinging at
    /// the enemy takes a zero-threat top-up instead of a fresh `begin_attack`), which is also what
    /// terminates the recursion back through
    /// [`add_threat`](super::threat_state::add_threat) — the second pass finds no new reference to
    /// create.
    ///
    /// One divergence, and it is the port's pre-existing one, not a new choice: upstream queues all
    /// three bodies behind `CreatureCheckForHelpAggroDelay`, while this port delivers only the
    /// assistance half late (through [`tick_assistance_calls`](Self::tick_assistance_calls)) and
    /// runs the linking/group fan-outs synchronously.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::TriggerAggroLinkingEvent` (:559), raised
    /// from `ThreatManager::addThreatDirectly` (ThreatManager.cpp:483) and `Unit::SetInCombatWith`
    /// (Unit.cpp:8013)
    pub(super) fn trigger_aggro_linking_event(
        &mut self,
        creature: ObjectGuid,
        enemy: ObjectGuid,
        now: Instant,
    ) {
        // `if (!IsCreature() || !enemy) return;`
        if !matches!(self.sim.map.get(creature), Some(Entity::Creature(_)))
            || self.sim.map.get(enemy).is_none()
        {
            return;
        }
        // The snapshot is taken HERE, at the raise, before either fan-out below can drag a
        // neighbour into combat and so out of `CanAssistInCombatAgainst`. Upstream's ordering is
        // the same and for the same reason: `MarkCallAssistanceOnPull` runs while the event is
        // being queued, the lambda body only later.
        self.mark_call_assistance_on_pull(creature, enemy, now);
        // upstream: `unit.GetMap()->GetCreatureLinkingHolder()->DoCreatureLinkingEvent(
        // LINKING_EVENT_AGGRO, …)`.
        self.fire_linking_event(LinkEvent::Aggro, creature, Some(enemy), now);
        // upstream: `creatureGroup->TriggerLinkingEvent(CREATURE_GROUP_EVENT_AGGRO, enemy)`.
        self.group_aggro(creature, enemy, now);
        self.script_group_aggro(creature, enemy, now);
    }

    /// Snapshots the neighbours a freshly-pulled `caller` will call on, and queues the call for
    /// `CreatureCheckForHelpAggroDelay` from now. Called from
    /// [`trigger_aggro_linking_event`](Self::trigger_aggro_linking_event), the port's
    /// `Unit::TriggerAggroLinkingEvent`.
    ///
    /// **The latch is read before it is written and the read is what gates the call**
    /// (`bool stored = m_AlreadyCallAssistance; SetNoCallAssistance(true);`), so the first raise of
    /// a pull queues nothing and the second one queues the shout. `CanCallForAssistance()` is
    /// tested *after* the latch is set, so a `CREATURE_EXTRA_FLAG_NO_CALL_ASSIST` creature still
    /// arms it. Nothing in this port reads such a creature's latch afterwards — it queues nothing
    /// either way — so that ordering is faithful rather than observable; it is kept in upstream's
    /// order because the alternative is a silent divergence the day the latch gains a reader.
    ///
    /// Upstream returns `(stored, receiverList)` and builds the receiver list even when `stored` is
    /// false, for the queued event to discard; this port skips the search in that case. The list is
    /// unreachable either way, so the only difference is the wasted scan.
    ///
    /// A creature whose template carries `CREATURE_EXTRA_FLAG_NO_CALL_ASSIST` recruits nobody, and
    /// a **charmed** one does not shout at all. The charm test is `HasCharmer()`, not the broader
    /// "has a master" `Creature::CanAssistTo` applies to its *receivers*: upstream's exclusion here
    /// is charm-only, and a hunter's pet pulling a mob does
    /// still shout (the `// FIXME: should player pets call for assistance?` above
    /// `Creature::CallAssistance` is upstream's own note that it does).
    ///
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::MarkCallAssistanceOnPull` +
    /// the `m_events.AddEvent(...)` in `Unit::TriggerAggroLinkingEvent`
    fn mark_call_assistance_on_pull(
        &mut self,
        caller: ObjectGuid,
        enemy: ObjectGuid,
        now: Instant,
    ) {
        // `bool stored = m_AlreadyCallAssistance;` immediately followed by
        // `SetNoCallAssistance(true);` — one `HashSet::insert` is both, since it reports whether
        // the guid was absent (latch `false`) and leaves it present (latch `true`).
        let stored = !self.sim.assistance.already_called.insert(caller);
        // `if (!CanCallForAssistance()) return {false, GuidVector()};`
        if self.sim.no_call_assist_entries.contains(&caller.entry())
            || self.sim.no_call_assist_guids.contains(&caller)
        {
            return;
        }
        // The queued event's `if (callAssistance)`: the first raise of a pull is the silent one.
        if !stored {
            return;
        }
        // `if (enemy && !HasCharmer())` — the guard `CallAssistanceOnPull` applies at delivery,
        // hoisted to the snapshot because a snapshot nobody may act on is pure waste.
        if self
            .sim
            .controlled
            .get(caller)
            .is_some_and(crate::pets::Controlled::is_charmed)
        {
            return;
        }
        let receivers = self.assist_receivers_in_range(caller, enemy);
        if receivers.is_empty() {
            return;
        }
        let delay = Duration::from_millis(u64::from(
            self.sim.config.creature.check_for_help_aggro_delay,
        ));
        self.sim.assistance.pending.push(PendingAssistanceCall {
            caller,
            enemy,
            receivers,
            fire_at: now + delay,
        });
    }

    /// The creatures that pass `AnyAssistCreatureInRangeCheck` around `caller` right now.
    ///
    /// The radius is the `CreatureFamilyAssistanceRadius` config default unless the caller's
    /// template overrides it (`CreatureInfo::CallForHelp > 0`): 102 templates, 2,484 live spawns.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiers.cpp
    /// `MaNGOS::AnyAssistCreatureInRangeCheck::operator()` — `u != funit`,
    /// `u->CanAssistInCombatAgainst(funit, enemy)`, `funit->IsWithinDistInMap(u, range)`,
    /// `funit->IsWithinLOSInMap(u)`
    fn assist_receivers_in_range(
        &mut self,
        caller: ObjectGuid,
        enemy: ObjectGuid,
    ) -> Vec<ObjectGuid> {
        let radius = self
            .sim
            .call_for_help_radii
            .get(&caller.entry())
            .copied()
            .unwrap_or(self.sim.config.creature.family_assistance_radius);
        self.assist_creatures_within(caller, enemy, radius)
    }

    /// The creatures within `radius` of `caller` that pass `AnyAssistCreatureInRangeCheck`
    /// against `enemy`: alive, not the caller, able to join its fight against `enemy`, and in the
    /// caller's line of sight. The receivers of a non-custom `SendAIEventAround` and of an
    /// engage-time assistance call alike.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiers.cpp
    /// `MaNGOS::AnyAssistCreatureInRangeCheck::operator()`
    pub(super) fn assist_creatures_within(
        &mut self,
        caller: ObjectGuid,
        enemy: ObjectGuid,
        radius: f32,
    ) -> Vec<ObjectGuid> {
        let Some(Entity::Creature(unit)) = self.sim.map.get(caller) else {
            return Vec::new();
        };
        let (caller_pos, caller_faction) = (unit.position, unit.faction);
        let enemy_faction = self.unit_faction(enemy);
        // `Cell::VisitAllObjects(this, searcher, radius)` with a `CreatureListSearcher`: creatures
        // only, within the radius, measured in three dimensions like `IsWithinDistInMap`.
        let candidates: Vec<(ObjectGuid, u32, u32, crate::entities::Position)> = self
            .sim
            .map
            .entities_near(&caller_pos)
            .into_iter()
            .filter_map(|entity| match entity {
                Entity::Creature(other)
                    if other.guid != caller
                        && other.health > 0
                        && distance_3d(&caller_pos, &other.position) <= radius =>
                {
                    Some((other.guid, other.faction, other.unit_flags, other.position))
                }
                _ => None,
            })
            .collect();
        let instanceable = !matches!(self.sim.kind, MapKind::Continent(_));
        let mut receivers = Vec::new();
        for (other, faction, unit_flags, position) in candidates {
            if !self.can_assist_in_combat_against(
                other,
                unit_flags,
                faction,
                caller_faction,
                enemy_faction,
                instanceable,
            ) {
                continue;
            }
            // "only if see assisted creature" — the caller must have line of sight to the
            // neighbour it is shouting at. `IsWithinLOSInMap(u)` names no `ignoreM2Model`, so it
            // takes the `false` default and a doodad between them silences the shout.
            // upstream: classic/src/game/Grids/GridNotifiers.cpp
            // `AnyAssistCreatureInRangeCheck::operator()` / `CallOfHelpCreatureInRangeDo::operator()`
            if let Some(nav) = self.nav.as_mut()
                && !nav.line_of_sight(
                    (caller_pos.x, caller_pos.y, caller_pos.z + 2.0),
                    (position.x, position.y, position.z + 2.0),
                    nav::M2_BLOCKS,
                )
            {
                continue;
            }
            receivers.push(other);
        }
        receivers
    }

    /// Whether the creature `other` may join the caller's fight against `enemy`.
    ///
    /// **In an instance the in-combat test is dropped** — that is upstream's own early return
    /// (`if (GetMap()->Instanceable()) return CanJoinInAttacking(enemy);`), and it is why a
    /// dungeon pull can rope in a pack that is already swinging at someone else while the same
    /// pull outdoors cannot.
    ///
    /// The friendly/hostile pair stands in for `CanAssist(who) && CanAttackOnSight(enemy)` exactly
    /// as the sibling [`check_for_help`](Self::check_for_help) does, so the two assistance scans
    /// cannot drift apart; `can_initiate_attack` is the `UNIT_FLAG_UNINTERACTIBLE` / spawning-marker
    /// half of both.
    ///
    /// upstream: classic/src/game/Entities/Relations.cpp `Unit::CanAssistInCombatAgainst` +
    /// `Unit::CanJoinInAttacking`
    pub(super) fn can_assist_in_combat_against(
        &self,
        other: ObjectGuid,
        unit_flags: u32,
        faction: u32,
        caller_faction: u32,
        enemy_faction: u32,
        instanceable: bool,
    ) -> bool {
        // `CanJoinInAttacking`'s first test: a creature that cannot enter combat joins nobody's
        // fight. upstream: classic/src/game/Entities/Relations.cpp `Unit::CanJoinInAttacking`
        // (:1448).
        if !self.can_enter_combat(other) || !combat_math::can_initiate_attack(unit_flags) {
            return false;
        }
        let can_attack_enemy = self.sim.dbc.is_hostile(faction, enemy_faction)
            || self.sim.dbc.is_hostile(enemy_faction, faction);
        if instanceable {
            return can_attack_enemy;
        }
        if self.sim.melee.state.contains_key(&other) {
            return false;
        }
        self.sim.dbc.is_friendly(faction, caller_faction) && can_attack_enemy
    }

    /// Closes every panic window that has run out: the creature loses its fleeing flag, and a
    /// critter's panic ends in an evade, its combat script status cleared first. A creature that
    /// died in the meantime took its combat with it, so it has nothing left to end.
    ///
    /// upstream: classic/src/game/MotionGenerators/RandomMovementGenerator.cpp
    /// `PanicMovementGenerator::Finalize` (:276-284) → classic/src/game/AI/BaseAI/CreatureAI.cpp
    /// `CreatureAI::TimedFleeingEnded` (:245-260)
    fn retire_panic_windows(&mut self, now: Instant) {
        let mut expired: Vec<ObjectGuid> = self
            .sim
            .assistance
            .panic_until
            .iter()
            .filter(|&(_, until)| now >= *until)
            .map(|(&unit, _)| unit)
            .collect();
        expired.sort_unstable();
        for unit in expired {
            self.sim.assistance.panic_until.remove(&unit);
            self.refresh_cc_state(unit);
            let called = self.sim.assistance.fleeing_from_call.remove(&unit);
            let scattering = called
                && matches!(
                    self.sim.map.get(unit),
                    Some(Entity::Creature(creature))
                        if call_for_help_response(
                            self.sim.dbc.faction_template_flags(creature.faction),
                        ) == AssistanceResponse::Flee
                );
            let critter = self.sim.assistance.critter_fleeing.remove(&unit);
            // `OnCallForHelp` panics through `SetInPanic` alone; `DoFlee` set the status.
            if !called {
                self.sim.combat_ai.set_scripted(unit, false);
            }
            if (scattering || critter) && !self.unit_is_dead(unit) {
                super::motion_state::stop_flee_motion(self, unit);
                // `EnterEvadeMode` is the AI's own: `PetAI`'s stops the fight and runs nobody home.
                if self.runs_pet_ai(unit) {
                    self.controlled_unit_exit_combat(unit);
                } else {
                    self.leave_swingless_combat(unit);
                }
            }
        }
    }

    /// The apply arm of `SetFleeing` for a timed flee, up to the movement: whether `unit` may start
    /// a panic, and the `CastStop` that goes with it when it may. A fleeing prevention refuses it,
    /// so does a confusion, and so does a running fear, which outranks a panic. A panic already
    /// running is simply rebuilt.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetFleeing` (:9973-9987)
    pub(super) fn enter_panic(&mut self, unit: ObjectGuid) -> bool {
        let book = &self.sim.aura.book;
        if book.has_kind(unit, auras::AURA_PREVENTS_FLEEING)
            || book.has_kind(unit, auras::AURA_MOD_CONFUSE)
            || self.sim.aura.is_fleeing(unit)
        {
            return false;
        }
        self.interrupt_non_melee_spells(unit);
        true
    }

    /// `SetInCombatState`'s critter flee, run just after `EnterCombat`, which may have started a
    /// spell of its own: a `NO_MELEE_FLEE` creature no spell created, entering combat with a
    /// player-controlled enemy free of roots, panic and casts, runs for 30 seconds under
    /// `ORDER_CRITTER_FLEE`, and evades when the panic ends. Its `DoFlee` is `SetInPanic`, which
    /// `SPELL_AURA_PREVENTS_FLEEING`, a confusion or a running fear refuse, and which leaves the
    /// creature's combat script status set for as long as it runs.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetInCombatState` (:7993-7998),
    /// `Unit::SetFleeing` (:9973-10012), classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::DoFlee`
    pub(super) fn critter_flee_on_combat_entry(
        &mut self,
        creature: ObjectGuid,
        enemy: ObjectGuid,
        now: Instant,
    ) {
        /// upstream: `creature->AI()->DoFlee(30000)` (Unit.cpp:7996).
        const CRITTER_FLEE: Duration = Duration::from_secs(30);
        let Some(Entity::Creature(entity)) = self.sim.map.get(creature) else {
            return;
        };
        if !entity.static_flag_effects().no_melee
            || entity.health == 0
            || self.created_by_spell(creature)
            || !self.player_controlled(enemy)
            || self.sim.assistance.panic_until.contains_key(&creature)
            || self.is_non_melee_spell_casted(creature)
        {
            return;
        }
        // `IsRooted()` reads `MOVEFLAG_ROOT`, which a root and a stun set alike.
        // upstream: classic/src/game/Entities/Unit.cpp `Unit::SetImmobilizedState` (:10074-10081)
        let book = &self.sim.aura.book;
        if book.has_kind(creature, auras::AURA_MOD_ROOT)
            || book.has_kind(creature, auras::AURA_MOD_STUN)
            || !self.enter_panic(creature)
        {
            return;
        }
        self.sim
            .assistance
            .panic_until
            .insert(creature, now + CRITTER_FLEE);
        self.sim.assistance.critter_fleeing.insert(creature);
        self.sim.combat_ai.set_scripted(creature, true);
        self.flee_in_place(creature);
        self.refresh_cc_state(creature);
    }

    /// Delivers every assistance call whose delay has elapsed, and retires expired panic windows.
    ///
    /// The call is dropped outright if the caller left combat or the enemy left the map while it
    /// was in flight — a pull that was over before the shout landed recruits nobody.
    ///
    /// upstream: the body of the `UnitLambdaEvent` in `Unit::TriggerAggroLinkingEvent`
    /// (`if (!enemy || !unit.IsInCombat()) return;`) → `Creature::CallAssistanceOnPull`
    pub(super) fn tick_assistance_calls(&mut self, now: Instant) {
        self.retire_panic_windows(now);
        if self.sim.assistance.pending.is_empty() {
            return;
        }
        let mut due = Vec::new();
        self.sim.assistance.pending.retain(|call| {
            if now >= call.fire_at {
                due.push(call.clone());
                false
            } else {
                true
            }
        });
        for call in due {
            if !self.sim.melee.state.contains_key(&call.caller)
                || self.sim.map.get(call.enemy).is_none()
            {
                continue;
            }
            for receiver in call.receivers {
                // `receiver->AI()->ReceiveAIEvent(AI_EVENT_CALL_ASSISTANCE, this, enemy, 0)` — the
                // data-driven `EVENT_T_RECEIVE_AI_EVENT` half, which runs whether or not the
                // hard-coded handler below accepts the call.
                self.send_ai_event_to(call.caller, receiver, AI_EVENT_CALL_ASSISTANCE, now);
                self.handle_assistance_call(receiver, call.caller, call.enemy, now);
            }
        }
    }

    /// One creature's reaction to an assistance call from `sender` against `invoker`.
    ///
    /// upstream: classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::HandleAssistanceCall`
    pub(super) fn handle_assistance_call(
        &mut self,
        receiver: ObjectGuid,
        sender: ObjectGuid,
        invoker: ObjectGuid,
        now: Instant,
    ) {
        let Some(Entity::Creature(unit)) = self.sim.map.get(receiver) else {
            return;
        };
        // `if (!invoker || m_creature->IsCritter()) return;` — a squirrel does not answer.
        if unit.is_critter() || unit.health == 0 {
            return;
        }
        let (faction, unit_flags) = (unit.faction, unit.unit_flags);
        if self
            .sim
            .map
            .get(invoker)
            .is_none_or(|target| target.health() == 0)
        {
            return;
        }
        let sender_faction = self.unit_faction(sender);
        let invoker_faction = self.unit_faction(invoker);
        // `m_creature->CanAssist(sender) && m_creature->CanAttackOnSight(invoker)`.
        if !combat_math::can_initiate_attack(unit_flags)
            || !self.sim.dbc.is_friendly(faction, sender_faction)
            || !(self.sim.dbc.is_hostile(faction, invoker_faction)
                || self.sim.dbc.is_hostile(invoker_faction, faction))
            || !self.visible_to_creature_without_detect(invoker, receiver)
        {
            return;
        }
        // `m_creature->SetNoCallAssistance(true);` — a creature that was *recruited* is marked as
        // having already shouted, which is what stops `Creature::CallAssistance` shouting again if
        // it later flees to an ally. It also means its own engage a moment later reads the latch as
        // already set, so BOTH of that engage's raises queue a call where a cold pull queues one.
        // That is upstream's behaviour, artefact and all: the duplicate delivers the same snapshot
        // to the same receivers, each of whom is already fighting by then, so it changes nothing
        // beyond a second `EVENT_T_RECEIVE_AI_EVENT` firing.
        self.sim.assistance.already_called.insert(receiver);
        let _ = self.on_call_for_help(receiver, invoker, now);
    }

    /// One creature's answer to a call for help: scatter, join, or ignore it, as its faction
    /// template's two call-for-help bits dictate. Returns whether it joined.
    ///
    /// This is the single decision point for **all three** assistance paths — the engage-time
    /// shout, `Creature::CallForHelp` and `Creature::CallAssistance` — because upstream funnels all
    /// three into `CreatureAI::OnCallForHelp`. The other two used to call `AttackStart` directly,
    /// which made every recruit charge in. Measured 2026-08-06 over the 62,234 live spawns: 5,406
    /// scatter (the 7 `FLEE_FROM_CALL_FOR_HELP` templates), 40,905 engage, and **15,923 ignore the
    /// call entirely** (the 120 templates carrying neither bit) — every one of which used to charge
    /// in on the two older paths.
    ///
    /// upstream: classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::OnCallForHelp` (:208)
    pub(super) fn on_call_for_help(
        &mut self,
        receiver: ObjectGuid,
        enemy: ObjectGuid,
        now: Instant,
    ) -> bool {
        let Some(Entity::Creature(unit)) = self.sim.map.get(receiver) else {
            return false;
        };
        match call_for_help_response(self.sim.dbc.faction_template_flags(unit.faction)) {
            AssistanceResponse::Flee => {
                // `if (m_creature->SetInPanic(10000)) SetAIOrder(ORDER_FLEE_FROM_CALL_FOR_HELP);`
                if self.enter_panic(receiver) {
                    self.sim.assistance.panic_until.insert(
                        receiver,
                        now + Duration::from_millis(FLEE_FROM_CALL_FOR_HELP_MS),
                    );
                    self.sim.assistance.fleeing_from_call.insert(receiver);
                    self.flee_in_place(receiver);
                    self.refresh_cc_state(receiver);
                }
                false
            }
            AssistanceResponse::Engage => {
                self.begin_attack(receiver, enemy, now);
                true
            }
            AssistanceResponse::Ignore => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use shared::ObjectGuid;
    use tokio::time::Instant;

    use super::{AssistanceResponse, call_for_help_response};
    use crate::auras;
    use crate::world::harness::TestMap;
    use crate::world::threat_state;

    /// The camp's faction template: friendly to itself, hostile to [`FOE`], and carrying
    /// `FACTION_TEMPLATE_RESPOND_TO_CALL_FOR_HELP` so its creatures answer a call.
    const CAMP: u32 = 14;
    /// The attacker's faction template — hostile to [`CAMP`], and hostile back.
    const FOE: u32 = 83;
    /// `CreatureCheckForHelpAggroDelay`'s default, the window the call waits out.
    const AGGRO_DELAY: Duration = Duration::from_secs(2);

    /// A continent with the two faction templates wired as mutual enemies and [`CAMP`] set to
    /// answer calls for help.
    fn camp_map() -> TestMap {
        camp_map_with(0x0001)
    }

    /// [`camp_map`] with the camp's call-for-help bits set to exactly `camp_flags`.
    fn camp_map_with(camp_flags: u16) -> TestMap {
        TestMap::new().with_dbc(|dbc| {
            dbc.push_faction_template(CAMP, 0, 1, 1, 2);
            dbc.push_faction_template(FOE, 0, 2, 2, 1);
            dbc.set_faction_template_flags(CAMP, camp_flags);
            dbc.set_faction_template_flags(FOE, 0x0001);
        })
    }

    /// Spawns a `CAMP` creature `x` yards east of the origin.
    fn camp_mob(fixture: &mut TestMap, x: f32) -> ObjectGuid {
        fixture.spawn_creature(|creature| {
            creature.faction = CAMP;
            creature.health = 100;
            creature.position.x = x;
        })
    }

    /// Spawns a `FOE` creature well clear of the camp, at `x`.
    fn foe(fixture: &mut TestMap, x: f32) -> ObjectGuid {
        fixture.spawn_creature(|creature| {
            creature.faction = FOE;
            creature.health = 100;
            creature.position.x = x;
        })
    }

    /// **The pull's two aggro-linking raises must net exactly ONE assistance call.** This is the
    /// whole risk of porting the `ThreatManager::addThreatDirectly` half: the latch and the second
    /// raise are one mechanism, and getting either wrong is silent in a test that only asks whether
    /// assistance "happened".
    ///
    /// * Drop the `AddThreat(enemy)` from `begin_attack` and the surviving raise reads the latch as
    ///   clear, so the count is **0** — no shout at all.
    /// * Drop the latch's `if (!stored)` gate and both raises queue, so the count is **2** — the
    ///   camp is recruited twice and every `EVENT_T_RECEIVE_AI_EVENT` fires twice.
    ///
    /// Only a count can tell those three apart, so the count is asserted before the behaviour.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::EngageInCombatWith` (:8017) over
    /// `Unit::TriggerAggroLinkingEvent` (:559) and
    /// classic/src/game/Entities/Creature.cpp `Creature::MarkCallAssistanceOnPull` (:2178)
    #[tokio::test]
    async fn a_pull_queues_exactly_one_assistance_call() {
        // Arrange
        let mut fixture = camp_map();
        let attacker = foe(&mut fixture, 20.0);
        let camper = camp_mob(&mut fixture, 0.0);
        let neighbour = camp_mob(&mut fixture, 2.0);
        let now = Instant::now();

        // Act: one pull, which raises the linking event twice.
        fixture.map().begin_attack(camper, attacker, now);

        // Assert
        assert_eq!(
            fixture.map().sim.assistance.pending.len(),
            1,
            "the pull's two raises must queue exactly one assistance call"
        );
        assert!(
            fixture
                .map()
                .sim
                .assistance
                .already_called
                .contains(&camper),
            "and leave the latch armed for the rest of the fight"
        );

        // Act: it still lands.
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert
        assert!(
            fixture.map().sim.melee.state.contains_key(&neighbour),
            "the one call still recruits the neighbour"
        );
    }

    /// A **second attacker joining a fight already in progress** shouts for help. Its victim is
    /// already in combat, so `SetInCombatWith`'s `creatureNotInCombat` block does not run again and
    /// the engage-side raise never fires: the only raise is the brand-new `HostileReference` in
    /// `ThreatManager::addThreatDirectly`. That single raise reads the latch as already set — armed
    /// by the creature's own pull — and so it is the one that calls.
    ///
    /// The neighbour is spawned *after* the first pull on purpose: it must be absent from that
    /// pull's snapshot and out of combat, or it could not be a receiver at all
    /// (`CanAssistInCombatAgainst` refuses a creature already fighting, outdoors).
    ///
    /// upstream: classic/src/game/Combat/ThreatManager.cpp `ThreatManager::addThreatDirectly`
    /// (`owner->TriggerAggroLinkingEvent(victim);`, :483)
    #[tokio::test]
    async fn a_second_attacker_joining_a_fight_raises_the_assistance_call() {
        // Arrange: a lone camper already fighting, with nobody around to recruit at the pull.
        let mut fixture = camp_map();
        let puller = foe(&mut fixture, 20.0);
        let camper = camp_mob(&mut fixture, 0.0);
        let now = Instant::now();
        fixture.map().begin_attack(camper, puller, now);
        assert!(
            fixture.map().sim.assistance.pending.is_empty(),
            "the pull recruited nobody — there was nobody in range"
        );
        // A neighbour wanders up, and a second attacker piles on.
        let neighbour = camp_mob(&mut fixture, 2.0);
        let joiner = foe(&mut fixture, 21.0);

        // Act: the joiner's damage creates a brand-new hostile reference on the camper.
        threat_state::add_threat(fixture.map(), camper, joiner, 50.0, now);
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert
        assert_eq!(
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&neighbour)
                .map(|state| state.target),
            Some(joiner),
            "the neighbour is called in against the creature that just joined the fight"
        );
    }

    /// The same joiner also drags the creature's group in — the aggro-linking event carries the
    /// creature-group AGGRO fan-out, not just the shout, and that half is not gated by the latch at
    /// all.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::TriggerAggroLinkingEvent` —
    /// `creatureGroup->TriggerLinkingEvent(CREATURE_GROUP_EVENT_AGGRO, enemy)` (:577)
    #[tokio::test]
    async fn a_second_attacker_joining_a_fight_pulls_the_whole_group() {
        // Arrange: two camp mobs in one runtime script formation, the leader already fighting.
        let mut fixture = camp_map();
        let puller = foe(&mut fixture, 20.0);
        let leader = camp_mob(&mut fixture, 0.0);
        let member = camp_mob(&mut fixture, 2.0);
        let now = Instant::now();
        {
            let map = fixture.map();
            map.sim.scripts.creature_groups.insert(leader, vec![member]);
            map.sim.scripts.group_leader.insert(member, leader);
        }
        fixture.map().begin_attack(leader, puller, now);
        let joiner = foe(&mut fixture, 21.0);
        assert!(
            !fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&member)
                .is_some_and(|list| list.contains_key(&joiner)),
            "the group-mate has no quarrel with the newcomer yet"
        );

        // Act
        threat_state::add_threat(fixture.map(), leader, joiner, 50.0, now);

        // Assert: the fan-out reaches a member that is ALREADY fighting as a zero-threat entry, not
        // a re-target — `CreatureGroup::MemberEngagingTarget` tops such a member up rather than
        // yanking it off its current victim, and that top-up is exactly what terminates the
        // recursion back into `add_threat`.
        assert_eq!(
            fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&member)
                .and_then(|list| list.get(&joiner))
                .copied(),
            Some(0.0),
            "the group answers a joiner, not only the original pull"
        );
    }

    /// The joiner drags in the creature's DB **spawn group** too, when it carries
    /// `CREATURE_GROUP_AGGRO_TOGETHER` — the third body the raise carries, and the one a camp
    /// authored as a group depends on.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::TriggerAggroLinkingEvent` —
    /// `creatureGroup->TriggerLinkingEvent(CREATURE_GROUP_EVENT_AGGRO, enemy)` (:577)
    #[tokio::test]
    async fn a_second_attacker_joining_a_fight_pulls_the_db_spawn_group() {
        // Arrange: two camp mobs in one AGGRO_TOGETHER spawn group, one already fighting.
        let mut fixture = camp_map();
        let puller = foe(&mut fixture, 20.0);
        let engaged = camp_mob(&mut fixture, 0.0);
        let idle = camp_mob(&mut fixture, 40.0);
        let now = Instant::now();
        fixture.map().begin_attack(engaged, puller, now);
        // Registered after the pull, so the idle member is demonstrably pulled by the JOINER.
        {
            let map = fixture.map();
            map.sim
                .spawns
                .creature_guids
                .insert(engaged.counter(), engaged);
            map.sim.spawns.creature_guids.insert(idle.counter(), idle);
            map.sim.spawn_groups.push_creature_group(
                1,
                crate::spawn_groups::CREATURE_GROUP_AGGRO_TOGETHER,
                &[engaged.counter(), idle.counter()],
            );
        }
        let joiner = foe(&mut fixture, 21.0);

        // Act
        threat_state::add_threat(fixture.map(), engaged, joiner, 50.0, now);

        // Assert
        assert_eq!(
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&idle)
                .map(|state| state.target),
            Some(joiner),
            "an AGGRO_TOGETHER group answers a joiner, not only the original pull"
        );
    }

    /// A spawn-group member dragged in by the `AGGRO_TOGETHER` fan-out has its
    /// `m_AlreadyCallAssistance` latch PRESET before it engages, so both of its own engage raises
    /// read `stored == true` and each queues a shout — two, where a cold pull queues one.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `CreatureGroup::TriggerLinkingEvent`
    /// (62a4459ac: `creature->SetNoCallAssistance(true);` before `EngageInCombatWith`)
    #[tokio::test]
    async fn a_spawn_group_member_engages_with_its_latch_preset() {
        // Arrange: two camp mobs in one AGGRO_TOGETHER spawn group, 40 yards apart, and a
        // bystander next to the far member only.
        let mut fixture = camp_map();
        let attacker = foe(&mut fixture, 20.0);
        let puller = camp_mob(&mut fixture, 0.0);
        let member = camp_mob(&mut fixture, 40.0);
        let _bystander = camp_mob(&mut fixture, 42.0);
        {
            let map = fixture.map();
            map.sim
                .spawns
                .creature_guids
                .insert(puller.counter(), puller);
            map.sim
                .spawns
                .creature_guids
                .insert(member.counter(), member);
            map.sim.spawn_groups.push_creature_group(
                1,
                crate::spawn_groups::CREATURE_GROUP_AGGRO_TOGETHER,
                &[puller.counter(), member.counter()],
            );
        }
        let now = Instant::now();

        // Act: the pull fans out to the member.
        fixture.map().begin_attack(puller, attacker, now);

        // Assert
        assert!(
            fixture.map().sim.melee.state.contains_key(&member),
            "the group fan-out engaged the member"
        );
        let member_calls = fixture
            .map()
            .sim
            .assistance
            .pending
            .iter()
            .filter(|call| call.caller == member)
            .count();
        assert_eq!(
            member_calls, 2,
            "with the latch preset, both of the member's engage raises queue a shout"
        );
    }

    /// The joiner also drags in the creature's **linked** spawn-mates — the `LINKING_EVENT_AGGRO`
    /// half of the same raise, which is what makes a boss's linked adds join against a newcomer and
    /// not only against whoever opened.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::TriggerAggroLinkingEvent` —
    /// `GetCreatureLinkingHolder()->DoCreatureLinkingEvent(LINKING_EVENT_AGGRO, …)` (:574)
    #[tokio::test]
    async fn a_second_attacker_joining_a_fight_pulls_the_linked_spawn_mates() {
        // Arrange: a master already fighting, with a `FLAG_AGGRO_ON_AGGRO` slave standing off.
        let mut fixture = camp_map();
        let puller = foe(&mut fixture, 20.0);
        let master = camp_mob(&mut fixture, 0.0);
        let slave = camp_mob(&mut fixture, 40.0);
        let now = Instant::now();
        fixture.map().begin_attack(master, puller, now);
        // The link is registered AFTER the pull so the slave is demonstrably pulled by the JOINER,
        // not carried over from the master's own engage.
        {
            let map = fixture.map();
            map.sim
                .spawns
                .creature_guids
                .insert(master.counter(), master);
            map.sim.spawns.creature_guids.insert(slave.counter(), slave);
            map.sim.links.store.push_link(
                master.counter(),
                slave.counter(),
                crate::linking::flag::AGGRO_ON_AGGRO,
            );
        }
        let joiner = foe(&mut fixture, 21.0);
        assert!(
            !fixture.map().sim.melee.state.contains_key(&slave),
            "the slave is out of the fight until the link fires"
        );

        // Act
        threat_state::add_threat(fixture.map(), master, joiner, 50.0, now);

        // Assert
        assert_eq!(
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&slave)
                .map(|state| state.target),
            Some(joiner),
            "a linked slave answers a joiner, not only the original pull"
        );
    }

    /// A creature that was **recruited** has its latch armed by the call it answered, so its own
    /// engage a heartbeat later reads the latch as already set and BOTH of that engage's raises
    /// queue a shout — two where a cold pull queues one.
    ///
    /// This is an upstream artefact, not a design, and it is pinned rather than quietly smoothed
    /// over because the line that causes it (`m_creature->SetNoCallAssistance(true);` inside
    /// `HandleAssistanceCall`) has no other reachable effect in this port: its second upstream
    /// consequence — muting the receiver's own `Creature::CallAssistance` — rides a latch read that
    /// is inert at its only call site and is deliberately unported. Dropping the line would make the
    /// recruit's own pull ordinary; keeping it is what the reference does.
    ///
    /// upstream: classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::HandleAssistanceCall`
    /// (`m_creature->SetNoCallAssistance(true);`, :230)
    #[tokio::test]
    async fn a_recruited_creature_answers_with_its_latch_already_armed() {
        // Arrange: a chain — the camper shouts to its neighbour, whose own radius reaches a third
        // mob the camper's does not (12 yards out from the camper, 6 from the neighbour).
        let mut fixture = camp_map();
        let attacker = foe(&mut fixture, 20.0);
        let camper = camp_mob(&mut fixture, 0.0);
        let neighbour = camp_mob(&mut fixture, 6.0);
        let _outer = camp_mob(&mut fixture, 12.0);
        let now = Instant::now();
        fixture.map().begin_attack(camper, attacker, now);

        assert_eq!(
            fixture.map().sim.assistance.pending.len(),
            1,
            "the cold pull queued one call, and delivering it is what recruits the neighbour"
        );

        // Act: the shout lands — the delivery drains the camper's call and the neighbour engages,
        // raising its own pair. Everything left queued afterwards was raised by that engage.
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert: the recruit is latched, so its engage queued on BOTH raises.
        assert_eq!(
            fixture
                .map()
                .sim
                .assistance
                .pending
                .iter()
                .filter(|call| call.caller == neighbour)
                .count(),
            2,
            "a recruit engages with the latch already armed, so both raises call"
        );
    }

    /// Leaving combat disarms the latch, so the NEXT pull is a cold one and again nets exactly one
    /// call. Without the reset the second pull's *first* raise already reads the latch as set and
    /// both raises queue.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CombatStop` —
    /// `((Creature*)this)->SetNoCallAssistance(false);` (:6374)
    #[tokio::test]
    async fn leaving_combat_disarms_the_latch_so_the_next_pull_calls_once_too() {
        // Arrange: one full pull, then the fight ends.
        let mut fixture = camp_map();
        let attacker = foe(&mut fixture, 20.0);
        let camper = camp_mob(&mut fixture, 0.0);
        let _neighbour = camp_mob(&mut fixture, 2.0);
        let now = Instant::now();
        fixture.map().begin_attack(camper, attacker, now);
        fixture.map().combat_stop(camper);
        assert!(
            !fixture
                .map()
                .sim
                .assistance
                .already_called
                .contains(&camper),
            "the latch is disarmed on leaving combat"
        );
        fixture.map().sim.assistance.pending.clear();

        // Act: it is pulled again.
        fixture.map().begin_attack(camper, attacker, now);

        // Assert
        assert_eq!(
            fixture.map().sim.assistance.pending.len(),
            1,
            "a re-pull is a cold pull: one call, not two"
        );
    }

    #[tokio::test]
    async fn a_pull_recruits_a_neighbour_only_after_the_aggro_delay() {
        // Arrange: a camp mob with one neighbour two yards away, inside the 5 yd default radius.
        let mut fixture = camp_map();
        let attacker = fixture.spawn_creature(|creature| {
            creature.faction = FOE;
            creature.health = 100;
            creature.position.x = 20.0;
        });
        let camper = camp_mob(&mut fixture, 0.0);
        let neighbour = camp_mob(&mut fixture, 2.0);
        let now = Instant::now();

        // Act: the pull snapshots the call, and a tick before the delay must not deliver it.
        fixture.map().begin_attack(camper, attacker, now);
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY / 2);

        // Assert: still silent — this is the half that a "search at delivery" rewrite would pass
        // for the wrong reason, so it is asserted before the success.
        assert!(
            !fixture.map().sim.melee.state.contains_key(&neighbour),
            "the neighbour must not join before CreatureCheckForHelpAggroDelay elapses"
        );

        // Act: the delay elapses.
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert
        assert!(
            fixture.map().sim.melee.state.contains_key(&neighbour),
            "the neighbour answers the call and engages the attacker"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&neighbour)
                .map(|state| state.target),
            Some(attacker),
            "and it goes for the caller's enemy, not the caller"
        );
    }

    #[tokio::test]
    async fn the_receiver_list_is_frozen_at_the_pull_not_searched_at_delivery() {
        // Arrange: one camp mob is in range at the pull; a second sits far outside the radius, so
        // a call IS queued (an empty snapshot queues nothing) but the far one is not on it.
        let mut fixture = camp_map();
        let attacker = fixture.spawn_creature(|creature| {
            creature.faction = FOE;
            creature.health = 100;
            creature.position.x = 20.0;
        });
        let camper = camp_mob(&mut fixture, 0.0);
        let neighbour = camp_mob(&mut fixture, 2.0);
        let latecomer = camp_mob(&mut fixture, 40.0);
        let now = Instant::now();
        fixture.map().begin_attack(camper, attacker, now);

        // Act: the latecomer walks right next to the caller during the delay.
        let arrived = crate::entities::Position {
            x: 1.0,
            ..fixture
                .map()
                .sim
                .map
                .get(latecomer)
                .map(crate::entities::Entity::position)
                .expect("the latecomer was just spawned")
        };
        fixture.map().sim.map.update_position(latecomer, arrived);
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert: it was not on the snapshot, so it is not recruited. Searching at delivery — the
        // obvious simplification — would recruit it.
        assert!(
            !fixture.map().sim.melee.state.contains_key(&latecomer),
            "a creature that walked into range during the delay was never on the snapshot"
        );
        assert!(
            fixture.map().sim.melee.state.contains_key(&neighbour),
            "while the creature that WAS on the snapshot still answers"
        );
    }

    #[tokio::test]
    async fn a_neighbour_beyond_the_assistance_radius_is_never_snapshotted() {
        // Arrange: the neighbour sits 11 yards out, past the 10 yd `CreatureFamilyAssistanceRadius`.
        let mut fixture = camp_map();
        let attacker = fixture.spawn_creature(|creature| {
            creature.faction = FOE;
            creature.health = 100;
            creature.position.x = 20.0;
        });
        let camper = camp_mob(&mut fixture, 0.0);
        let distant = camp_mob(&mut fixture, 11.0);
        let now = Instant::now();

        // Act
        fixture.map().begin_attack(camper, attacker, now);
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert
        assert!(
            !fixture.map().sim.melee.state.contains_key(&distant),
            "11 yards is outside the 10 yd assistance radius"
        );
    }

    /// A neighbour that cannot enter combat (`SetCanEnterCombat(false)`) is not a receiver: it
    /// fails `CanJoinInAttacking`, so the pull never snapshots it and it never joins.
    /// upstream: classic/src/game/Entities/Relations.cpp `Unit::CanJoinInAttacking` (:1448), via
    /// `Unit::CanAssistInCombatAgainst`
    #[tokio::test]
    async fn a_neighbour_that_cannot_enter_combat_never_joins() {
        // Arrange
        let mut fixture = camp_map();
        let attacker = foe(&mut fixture, 20.0);
        let camper = camp_mob(&mut fixture, 0.0);
        let bystander = camp_mob(&mut fixture, 2.0);
        fixture.map().sim.cannot_enter_combat.insert(bystander);
        let now = Instant::now();

        // Act
        fixture.map().begin_attack(camper, attacker, now);
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert
        assert!(
            !fixture.map().sim.melee.state.contains_key(&bystander),
            "a creature that cannot enter combat answers no call"
        );
    }

    #[tokio::test]
    async fn a_template_call_for_help_override_widens_the_snapshot() {
        // Arrange: the same 6-yard neighbour, but the caller's template overrides the radius to 10.
        let mut fixture = camp_map();
        let attacker = fixture.spawn_creature(|creature| {
            creature.faction = FOE;
            creature.health = 100;
            creature.position.x = 20.0;
        });
        let camper = camp_mob(&mut fixture, 0.0);
        let distant = camp_mob(&mut fixture, 6.0);
        fixture.map().sim.call_for_help_radii =
            std::sync::Arc::new([(camper.entry(), 10.0)].into_iter().collect());
        let now = Instant::now();

        // Act
        fixture.map().begin_attack(camper, attacker, now);
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert: `CreatureInfo::CallForHelp` replaces the config radius, it does not cap it.
        assert!(
            fixture.map().sim.melee.state.contains_key(&distant),
            "the template's CallForHelp override reaches 6 yards"
        );
    }

    #[tokio::test]
    async fn a_no_call_assist_template_shouts_for_nobody() {
        // Arrange: the caller's template carries CREATURE_EXTRA_FLAG_NO_CALL_ASSIST.
        let mut fixture = camp_map();
        let attacker = fixture.spawn_creature(|creature| {
            creature.faction = FOE;
            creature.health = 100;
            creature.position.x = 20.0;
        });
        let camper = camp_mob(&mut fixture, 0.0);
        let neighbour = camp_mob(&mut fixture, 2.0);
        fixture.map().sim.no_call_assist_entries =
            std::sync::Arc::new([camper.entry()].into_iter().collect());
        let now = Instant::now();

        // Act
        fixture.map().begin_attack(camper, attacker, now);
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert
        assert!(
            !fixture.map().sim.melee.state.contains_key(&neighbour),
            "CanCallForAssistance() == false means the pull recruits nobody"
        );
    }

    #[tokio::test]
    async fn a_call_whose_caller_left_combat_is_dropped() {
        // Arrange
        let mut fixture = camp_map();
        let attacker = fixture.spawn_creature(|creature| {
            creature.faction = FOE;
            creature.health = 100;
            creature.position.x = 20.0;
        });
        let camper = camp_mob(&mut fixture, 0.0);
        let neighbour = camp_mob(&mut fixture, 2.0);
        let now = Instant::now();
        fixture.map().begin_attack(camper, attacker, now);

        // Act: the caller stops fighting before the shout lands.
        fixture.map().end_attack(camper);
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert: upstream's `if (!enemy || !unit.IsInCombat()) return;`.
        assert!(
            !fixture.map().sim.melee.state.contains_key(&neighbour),
            "a fight that ended during the delay recruits nobody"
        );
    }

    #[tokio::test]
    async fn a_critter_never_answers_a_call_for_help() {
        // Arrange: the neighbour is a critter (creature type 8).
        let mut fixture = camp_map();
        let attacker = fixture.spawn_creature(|creature| {
            creature.faction = FOE;
            creature.health = 100;
            creature.position.x = 20.0;
        });
        let camper = camp_mob(&mut fixture, 0.0);
        let squirrel = fixture.spawn_creature(|creature| {
            creature.faction = CAMP;
            creature.health = 100;
            creature.position.x = 2.0;
            creature.creature_type = 8;
        });
        let now = Instant::now();

        // Act
        fixture.map().begin_attack(camper, attacker, now);
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert: `if (!invoker || m_creature->IsCritter()) return;`.
        assert!(
            !fixture.map().sim.melee.state.contains_key(&squirrel),
            "a critter is on the snapshot but refuses the call"
        );
    }

    /// `CreatureStaticFlags::NO_MELEE_FLEE`, the critter's flag.
    const NO_MELEE_FLEE: u32 = 0x0010_0000;
    /// `UNIT_FLAG_FLEEING`.
    const UNIT_FLAG_FLEEING: u32 = 0x0080_0000;
    /// `DoFlee(30000)`.
    const CRITTER_FLEE: Duration = Duration::from_secs(30);

    /// Spawns a camp critter at the origin.
    fn critter(fixture: &mut TestMap) -> ObjectGuid {
        fixture.spawn_creature(|creature| {
            creature.faction = CAMP;
            creature.health = 100;
            creature.max_health = 100;
            creature.static_flags[0] = NO_MELEE_FLEE;
        })
    }

    /// Whether `creature` runs a critter's panic.
    fn panicking(fixture: &mut TestMap, creature: ObjectGuid) -> bool {
        fixture
            .map()
            .sim
            .assistance
            .critter_fleeing
            .contains(&creature)
    }

    /// PIN for the critter half of `SetInCombatState`'s `creatureNotInCombat` block: a
    /// `NO_MELEE_FLEE` creature pulled by a player runs for 30 seconds, under its combat script
    /// status and the fleeing flag, and evades when the panic ends.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetInCombatState` (:7993-7998),
    /// classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::TimedFleeingEnded` (:254-258)
    #[tokio::test]
    async fn a_critter_pulled_by_a_player_panics_and_evades_when_the_panic_ends() {
        // Arrange
        let mut fixture = camp_map();
        let player = fixture.spawn_player(|player| player.position.x = 5.0);
        let critter = critter(&mut fixture);
        let now = Instant::now();

        // Act
        fixture.map().begin_attack(critter, player, now);

        // Assert
        assert_eq!(
            fixture.map().sim.assistance.panic_until.get(&critter),
            Some(&(now + CRITTER_FLEE)),
            "DoFlee(30000) opened a 30-second panic"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .motion_state
                .masters
                .get(&critter)
                .map(crate::world::MotionMaster::top_kind),
            Some(crate::world::GeneratorKind::Fleeing),
            "the critter runs instead of chasing"
        );
        assert!(
            fixture.map().sim.combat_ai.is_scripted(critter),
            "DoFlee sets the combat script status"
        );
        let flags = |fixture: &mut TestMap| match fixture.map().sim.map.get(critter) {
            Some(crate::entities::Entity::Creature(creature)) => {
                creature.unit_flags & UNIT_FLAG_FLEEING
            }
            _ => 0,
        };
        assert_eq!(
            flags(&mut fixture),
            UNIT_FLAG_FLEEING,
            "SetFleeing raises the flag"
        );

        // Act: not yet.
        let almost = now + CRITTER_FLEE - Duration::from_millis(1);
        fixture.map().tick_assistance_calls(almost);

        // Assert
        assert!(panicking(&mut fixture, critter));
        assert!(fixture.map().sim.melee.state.contains_key(&critter));

        // Act: the panic runs out.
        fixture.map().tick_assistance_calls(now + CRITTER_FLEE);

        // Assert: `TimedFleeingEnded` evades it.
        assert!(!panicking(&mut fixture, critter));
        assert!(
            !fixture.map().sim.melee.state.contains_key(&critter),
            "the critter left the fight"
        );
        assert!(!fixture.map().sim.combat_ai.is_scripted(critter));
        assert_eq!(flags(&mut fixture), 0, "and the flag went with the panic");
    }

    /// The same block on the swingless road: a critter that never takes the aggressor as its
    /// victim panics on its first entry all the same, and a second entry does not re-arm it.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetInCombatWithAggressor` (:7794-7824)
    /// → `Unit::SetInCombatState` (:7993-7998)
    #[tokio::test]
    async fn a_critter_drawn_in_without_a_swing_panics_too() {
        // Arrange
        let mut fixture = camp_map();
        let player = fixture.spawn_player(|player| player.position.x = 5.0);
        let critter = critter(&mut fixture);
        let now = Instant::now();

        // Act
        fixture
            .map()
            .set_in_combat_with_aggressor(critter, player, true, now);
        fixture.map().set_in_combat_with_aggressor(
            critter,
            player,
            true,
            now + Duration::from_secs(5),
        );

        // Assert
        assert_eq!(
            fixture.map().sim.assistance.panic_until.get(&critter),
            Some(&(now + CRITTER_FLEE))
        );

        // Act: the panic runs out, and the swingless combat with it.
        fixture.map().tick_assistance_calls(now + CRITTER_FLEE);

        // Assert
        assert!(!panicking(&mut fixture, critter));
        assert!(!fixture.map().sim.pet_combat.contains(&critter));
    }

    /// The critter's flee sits in `SetInCombatState`'s `creatureNotInCombat` block, which has no
    /// exemption for a controlled creature: a charmed one panics too, its `PetAI` stands aside for
    /// the combat script status, and its evade at the end stops the fight and sends nobody home.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetInCombatState` (:7993-7998),
    /// classic/src/game/AI/BaseAI/PetAI.cpp `PetAI::UpdateAI` (:159-163) and
    /// `PetAI::EnterEvadeMode` (:122-141)
    #[tokio::test]
    async fn a_charmed_critter_panics_and_its_pet_ai_stands_aside() {
        // Arrange
        let mut fixture = camp_map();
        let priest = fixture.spawn_player(|player| player.position.x = -5.0);
        let enemy = fixture.spawn_player(|player| player.position.x = 5.0);
        let critter = critter(&mut fixture);
        let now = Instant::now();
        fixture.map().take_charm_of(priest, critter, false, &[]);
        let top = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .motion_state
                .masters
                .get(&critter)
                .map(crate::world::MotionMaster::top_kind)
        };

        // Act
        fixture
            .map()
            .controlled_enters_combat_with(critter, enemy, now);
        fixture.map().tick_pets(now);

        // Assert
        assert!(
            panicking(&mut fixture, critter),
            "SetInCombatState panics it"
        );
        assert_eq!(
            top(&mut fixture),
            Some(crate::world::GeneratorKind::Fleeing),
            "and tick_pets leaves the flee on top"
        );
        assert!(fixture.map().sim.combat_ai.is_scripted(critter));

        // Act: the panic runs out.
        fixture.map().tick_assistance_calls(now + CRITTER_FLEE);

        // Assert
        assert!(!panicking(&mut fixture, critter));
        assert!(!fixture.map().sim.combat_ai.is_scripted(critter));
        assert!(
            !fixture.map().sim.pet_combat.contains(&critter),
            "it left combat"
        );
        assert_ne!(
            top(&mut fixture),
            Some(crate::world::GeneratorKind::Home),
            "PetAI's evade runs nobody home"
        );
    }

    /// Every other arm of the condition keeps a critter out of the panic: an enemy no player
    /// controls, a spell's own creation, a root, a running cast, and `SetInPanic`'s refusals.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetInCombatState` (:7994),
    /// `Unit::SetFleeing` (:9981-9986)
    #[tokio::test]
    async fn a_critter_flees_only_a_player_controlled_enemy_while_free_to_run() {
        // Arrange
        let aura = |id: u32, kind: u32| {
            let mut spell = crate::spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [6, 0, 0];
            spell.apply_aura = [kind, 0, 0];
            spell
        };
        let root = aura(1, auras::AURA_MOD_ROOT);
        let brave = aura(2, auras::AURA_PREVENTS_FLEEING);
        let mut fixture = camp_map();
        let player = fixture.spawn_player(|player| player.position.x = 5.0);
        let now = Instant::now();
        let held = |fixture: &mut TestMap, critter: ObjectGuid, spell, kind| {
            fixture.map().sim.aura.book.apply(
                &auras::Application {
                    effect_mask: crate::spells::ALL_EFFECTS,
                    target: critter,
                    caster: critter,
                    spell,
                    positive: false,
                    duration_ms: 60_000,
                    rolled: [(kind, 0), (0, 0), (0, 0)],
                    caster_level: 60,
                    stacks_across_casters: false,
                    cast_item: None,
                    triggered_by: None,
                    diminish_group: crate::spells::DiminishingGroup::None,
                },
                now.into_std(),
            );
        };

        // Act / Assert: a creature enemy.
        let enemy = foe(&mut fixture, 5.0);
        let unbothered = critter(&mut fixture);
        fixture.map().begin_attack(unbothered, enemy, now);
        assert!(!panicking(&mut fixture, unbothered), "no player, no panic");

        // Act / Assert: a spell's own creation.
        let summoned = critter(&mut fixture);
        fixture.map().sim.summons.spell_created.insert(summoned);
        fixture.map().begin_attack(summoned, player, now);
        assert!(!panicking(&mut fixture, summoned), "a summon stands");

        // Act / Assert: a rooted one, and one held by a fleeing prevention.
        let rooted = critter(&mut fixture);
        held(&mut fixture, rooted, &root, auras::AURA_MOD_ROOT);
        fixture.map().begin_attack(rooted, player, now);
        assert!(!panicking(&mut fixture, rooted), "a root holds it");
        let steadfast = critter(&mut fixture);
        held(
            &mut fixture,
            steadfast,
            &brave,
            auras::AURA_PREVENTS_FLEEING,
        );
        fixture.map().begin_attack(steadfast, player, now);
        assert!(!panicking(&mut fixture, steadfast), "SetInPanic refuses");

        // Act / Assert: one in the middle of a spell.
        let casting = critter(&mut fixture);
        fixture.map().sim.melee.auto_repeat.insert(
            casting,
            crate::world::AutoRepeatState {
                spell: 5019,
                target: player,
                next_shot_at: now,
                first_cast: true,
            },
        );
        fixture.map().begin_attack(casting, player, now);
        assert!(!panicking(&mut fixture, casting), "its spell goes on");
    }

    /// A critter whose combat ends mid-panic stops running: the panic has no fight left to end.
    ///
    /// upstream: `PanicMovementGenerator::Finalize` → `CreatureAI::TimedFleeingEnded`
    /// (classic/src/game/AI/BaseAI/CreatureAI.cpp :254-258)
    #[tokio::test]
    async fn a_critter_that_evades_mid_panic_drops_the_panic() {
        // Arrange
        let mut fixture = camp_map();
        let player = fixture.spawn_player(|player| player.position.x = 5.0);
        let critter = critter(&mut fixture);
        let now = Instant::now();
        fixture.map().begin_attack(critter, player, now);

        // Act
        fixture.map().evade_creature_home(critter);

        // Assert
        assert!(!panicking(&mut fixture, critter));
        assert!(
            !fixture
                .map()
                .sim
                .assistance
                .panic_until
                .contains_key(&critter)
        );
    }

    /// A creature answering a call for help by scattering shows it at once, and when its ten
    /// seconds run out `TimedFleeingEnded` evades it: `SetInPanic` raises the flag, not the next
    /// unrelated refresh, and `ORDER_FLEE_FROM_CALL_FOR_HELP` sends it home.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetFleeing` (:10008),
    /// classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::OnCallForHelp` (:212-216) and
    /// `CreatureAI::TimedFleeingEnded` (:248-253)
    #[tokio::test]
    async fn a_scattering_creature_shows_the_panic_and_evades_when_it_ends() {
        // Arrange
        let mut fixture = camp_map_with(0x0001 | 0x0400);
        let attacker = foe(&mut fixture, 20.0);
        let scatterer = camp_mob(&mut fixture, 2.0);
        let now = Instant::now();
        let flags = |fixture: &mut TestMap| match fixture.map().sim.map.get(scatterer) {
            Some(crate::entities::Entity::Creature(creature)) => {
                creature.unit_flags & UNIT_FLAG_FLEEING
            }
            _ => 0,
        };
        let top_motion = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .motion_state
                .masters
                .get(&scatterer)
                .map(crate::world::MotionMaster::top_kind)
        };

        // Act
        fixture.map().on_call_for_help(scatterer, attacker, now);

        // Assert
        assert_eq!(
            flags(&mut fixture),
            UNIT_FLAG_FLEEING,
            "SetInPanic raises it"
        );
        assert_eq!(
            top_motion(&mut fixture),
            Some(crate::world::GeneratorKind::Fleeing)
        );

        // Act: the window runs out.
        let end = now + Duration::from_millis(super::FLEE_FROM_CALL_FOR_HELP_MS);
        fixture.map().tick_assistance_calls(end);

        // Assert
        assert_eq!(flags(&mut fixture), 0, "and the end of the panic drops it");
        assert_ne!(
            top_motion(&mut fixture),
            Some(crate::world::GeneratorKind::Fleeing),
            "TimedFleeingEnded took it out of the panic"
        );
        assert!(
            fixture.map().sim.assistance.fleeing_from_call.is_empty(),
            "SetAIOrder(ORDER_NONE)"
        );
    }

    /// `SetInPanic` can fail, and `OnCallForHelp` then has no order to set: a creature held by a
    /// fleeing prevention stands its ground, with no panic window and no evade waiting for it.
    ///
    /// upstream: classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::OnCallForHelp` (:214)
    #[tokio::test]
    async fn a_creature_that_cannot_panic_does_not_scatter() {
        // Arrange
        let mut fixture = camp_map_with(0x0001 | 0x0400);
        let attacker = foe(&mut fixture, 20.0);
        let held = camp_mob(&mut fixture, 2.0);
        let now = Instant::now();
        let mut brave = crate::spells::SpellTemplate::test_zeroed();
        brave.id = 2;
        brave.effect = [6, 0, 0];
        brave.apply_aura = [auras::AURA_PREVENTS_FLEEING, 0, 0];
        fixture.map().sim.aura.book.apply(
            &auras::Application {
                effect_mask: crate::spells::ALL_EFFECTS,
                target: held,
                caster: held,
                spell: &brave,
                positive: false,
                duration_ms: 60_000,
                rolled: [(auras::AURA_PREVENTS_FLEEING, 0), (0, 0), (0, 0)],
                caster_level: 60,
                stacks_across_casters: false,
                cast_item: None,
                triggered_by: None,
                diminish_group: crate::spells::DiminishingGroup::None,
            },
            now.into_std(),
        );

        // Act
        fixture.map().on_call_for_help(held, attacker, now);

        // Assert
        assert!(!fixture.map().sim.assistance.panic_until.contains_key(&held));
        assert!(fixture.map().sim.assistance.fleeing_from_call.is_empty());
    }

    /// `ACTION_T_FLEE_FOR_ASSIST` is `DoFlee`, so `SetInPanic`: the flag is up for as long as the
    /// flee runs and goes with its end.
    ///
    /// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp (:950-953),
    /// classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::DoFlee` (:823-835) and
    /// classic/src/game/MotionGenerators/RandomMovementGenerator.cpp
    /// `PanicMovementGenerator::Finalize` (:266-277)
    #[tokio::test]
    async fn a_timed_flee_raises_the_fleeing_flag_for_as_long_as_it_runs() {
        // Arrange
        let mut fixture = camp_map();
        let player = fixture.spawn_player(|player| player.position.x = 5.0);
        let runner = camp_mob(&mut fixture, 0.0);
        let now = Instant::now();
        fixture.map().begin_attack(runner, player, now);
        let flags = |fixture: &mut TestMap| match fixture.map().sim.map.get(runner) {
            Some(crate::entities::Entity::Creature(creature)) => {
                creature.unit_flags & UNIT_FLAG_FLEEING
            }
            _ => 0,
        };

        // Act
        fixture.map().flee(runner, now);

        // Assert
        assert_eq!(flags(&mut fixture), UNIT_FLAG_FLEEING);

        // Act: the fight ends under it.
        fixture.map().end_attack(runner);

        // Assert
        assert_eq!(flags(&mut fixture), 0, "the flee went with the fight");
    }

    /// `DoFlee` sets the combat script status and `TimedFleeingEnded` clears it, so a low-health
    /// flee is a combat script for as long as it runs, not only the critter's.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::DoFlee` (:823-837),
    /// `UnitAI::TimedFleeingEnded` (:812-821)
    #[tokio::test]
    async fn a_timed_flee_holds_the_combat_script_status_until_it_ends() {
        // Arrange
        let mut fixture = camp_map();
        let player = fixture.spawn_player(|player| player.position.x = 5.0);
        let runner = camp_mob(&mut fixture, 0.0);
        let now = Instant::now();
        fixture.map().begin_attack(runner, player, now);
        let window = Duration::from_millis(u64::from(
            fixture.map().sim.config.creature.family_flee_delay,
        ));

        // Act
        fixture.map().flee(runner, now);

        // Assert
        assert!(
            fixture.map().sim.combat_ai.is_scripted(runner),
            "DoFlee sets the combat script status"
        );

        // Act: not yet.
        fixture
            .map()
            .resolve_combat(now + window - Duration::from_millis(1));

        // Assert
        assert!(fixture.map().sim.combat_ai.is_scripted(runner));

        // Act: the panic runs out.
        fixture.map().resolve_combat(now + window);

        // Assert
        assert!(
            !fixture.map().sim.combat_ai.is_scripted(runner),
            "TimedFleeingEnded clears it"
        );
    }

    /// `DoFlee` needs no fight: a script's flee out of combat (the cured Sickly Critter) panics all
    /// the same, off the map's own window, and `TimedFleeingEnded` still lifts the status.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::DoFlee` (:823-837)
    #[tokio::test]
    async fn a_flee_with_no_fight_panics_and_ends_like_any_other() {
        // Arrange
        let mut fixture = camp_map();
        let runner = camp_mob(&mut fixture, 0.0);
        let now = Instant::now();
        let window = Duration::from_millis(u64::from(
            fixture.map().sim.config.creature.family_flee_delay,
        ));

        // Act
        let fled = fixture.map().flee(runner, now);

        // Assert
        assert!(fled);
        assert!(
            fixture
                .map()
                .sim
                .assistance
                .panic_until
                .contains_key(&runner)
        );
        assert!(fixture.map().sim.combat_ai.is_scripted(runner));

        // Act
        fixture.map().tick_assistance_calls(now + window);

        // Assert
        assert!(
            !fixture
                .map()
                .sim
                .assistance
                .panic_until
                .contains_key(&runner)
        );
        assert!(!fixture.map().sim.combat_ai.is_scripted(runner));
    }

    /// The creature runs around where its victim stood, not around its own feet.
    ///
    /// `UPSTREAM_BUGS.md` (A low-health flee panics from the creature itself).
    /// upstream: vmangos src/game/Objects/Creature.cpp `Creature::DoFlee`
    #[tokio::test]
    async fn a_timed_flee_runs_around_where_its_victim_stood() {
        // Arrange
        let mut fixture = camp_map();
        let player = fixture.spawn_player(|player| player.position.x = 5.0);
        let runner = camp_mob(&mut fixture, 0.0);
        let now = Instant::now();
        fixture.map().begin_attack(runner, player, now);

        // Act
        fixture.map().flee(runner, now);

        // Assert
        let anchor = fixture
            .map()
            .sim
            .motion_state
            .masters
            .get(&runner)
            .and_then(crate::world::MotionMaster::flee_anchor);
        assert_eq!(anchor.map(|anchor| anchor.x), Some(5.0));
    }

    /// The plain `DoFlee` of both oracles: it says nothing itself, because the row carries its own
    /// text (1,247 live rows pair action 25 with `TEXT` 1150, "%s attempts to run away in fear!",
    /// and 18 more with `TEXT_NEW`, so the core's own line doubled every one of them), and it runs
    /// to no friend and rallies nobody when it ends.
    ///
    /// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `ACTION_T_FLEE_FOR_ASSIST`
    /// (:950-953), classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::TimedFleeingEnded` (:812-821)
    #[tokio::test]
    async fn a_timed_flee_says_nothing_and_seeks_no_friend() {
        // Arrange
        let mut fixture = camp_map();
        let player = fixture.spawn_player(|player| player.position.x = 5.0);
        let runner = camp_mob(&mut fixture, 0.0);
        let friend = camp_mob(&mut fixture, 8.0);
        let now = Instant::now();
        fixture.map().begin_attack(runner, player, now);
        fixture.drain_packets(player);
        let window = Duration::from_millis(u64::from(
            fixture.map().sim.config.creature.family_flee_delay,
        ));

        // Act
        fixture.map().flee(runner, now);

        // Assert
        assert!(
            !fixture
                .sent_opcodes(player)
                .contains(&wire::opcodes::SMSG_MESSAGECHAT),
            "the row's own text is the only line"
        );
        let first = fixture.map().creature_flee_point(runner, None);
        assert!(
            (0..16).any(|_| {
                let leg = fixture.map().creature_flee_point(runner, None);
                leg.x.to_bits() != first.x.to_bits()
            }),
            "each leg is a fresh random point, not 20 yards toward the friend"
        );

        // Act: the flee ends with the friend still idle beside it.
        fixture.map().resolve_combat(now + window);

        // Assert
        assert!(
            !fixture.map().sim.melee.state.contains_key(&friend),
            "the end of a flee is no assistance call"
        );
        assert!(
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&runner)
                .is_some_and(|state| state.fleeing_until.is_none()),
            "and no distract-hold: the runner is back in the fight at once"
        );
    }

    /// A flee is no bar to help aggro: the guard names `UNIT_STAT_RETREATING`, which a
    /// `PanicMovementGenerator` does not set. A neighbour that sees the runner joins against its
    /// victim, and that ends the panic: this is what brings a flee back to the fight beside a
    /// friend.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::CheckForHelp` (:507-519),
    /// classic/src/game/MotionGenerators/MotionMaster.cpp `MotionMaster::InterruptPanic` (:622-627)
    #[tokio::test]
    async fn a_neighbour_joining_a_fleeing_creature_ends_its_panic() {
        // Arrange
        let mut fixture = camp_map();
        let attacker = foe(&mut fixture, 20.0);
        let runner = camp_mob(&mut fixture, 0.0);
        let neighbour = camp_mob(&mut fixture, 3.0);
        let now = Instant::now();
        fixture.map().begin_attack(runner, attacker, now);
        fixture.map().flee(runner, now);

        // Act
        fixture
            .map()
            .check_for_help(now + AGGRO_DELAY + AGGRO_DELAY);

        // Assert
        assert!(
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&neighbour)
                .is_some_and(|state| state.target == attacker),
            "the neighbour joined against the runner's victim"
        );
        assert!(
            fixture
                .map()
                .sim
                .melee
                .state
                .get(&runner)
                .is_some_and(|state| state.fleeing_until.is_none()),
            "InterruptPanic: the runner stopped running"
        );
        assert!(!fixture.map().sim.combat_ai.is_scripted(runner));
    }

    #[tokio::test]
    async fn a_flee_from_call_for_help_faction_panics_instead_of_engaging() {
        // Arrange: the camp's template also carries FACTION_TEMPLATE_FLEE_FROM_CALL_FOR_HELP.
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_faction_template(CAMP, 0, 1, 1, 2);
            dbc.push_faction_template(FOE, 0, 2, 2, 1);
            dbc.set_faction_template_flags(CAMP, 0x0001 | 0x0400);
            dbc.set_faction_template_flags(FOE, 0x0001);
        });
        let attacker = fixture.spawn_creature(|creature| {
            creature.faction = FOE;
            creature.health = 100;
            creature.position.x = 20.0;
        });
        let camper = camp_mob(&mut fixture, 0.0);
        let neighbour = camp_mob(&mut fixture, 2.0);
        let now = Instant::now();

        // Act
        fixture.map().begin_attack(camper, attacker, now);
        fixture.map().tick_assistance_calls(now + AGGRO_DELAY);

        // Assert: it scatters rather than helping, and the panic window is open so the flee
        // generator it just pushed is not finished on its first tick.
        assert!(
            !fixture.map().sim.melee.state.contains_key(&neighbour),
            "a flee-from-call-for-help creature does not join the fight"
        );
        assert!(
            fixture
                .map()
                .sim
                .assistance
                .panic_until
                .get(&neighbour)
                .is_some_and(|until| *until > now + AGGRO_DELAY),
            "SetInPanic(10000) opened a panic window"
        );

        // Act: one motion tick. The panic window is what keeps the flee generator alive — the
        // creature is NOT in combat, so `CombatState::fleeing_until` cannot hold it open, and
        // without the window the generator reports `done` and pops on its very first update.
        crate::world::motion_state::update_motion(fixture.map(), now + AGGRO_DELAY, false);

        // Assert
        assert_eq!(
            fixture
                .map()
                .sim
                .motion_state
                .masters
                .get(&neighbour)
                .map(crate::world::MotionMaster::top_kind),
            Some(crate::world::GeneratorKind::Fleeing),
            "the creature is still running away a tick later"
        );
    }

    /// `Creature::CallForHelp` ends on `OnCallForHelp`, not on `AttackStart`: its recruits obey the
    /// same two faction-template bits the engage-time shout does. A guard whose template flees from
    /// calls for help scatters when a fellow guard yells for it.
    ///
    /// The engage control runs first and is not decoration — with the responder bit the identical
    /// setup DOES rally, so the flee assertion cannot pass merely because the rally is broken.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiers.cpp
    /// `MaNGOS::CallOfHelpCreatureInRangeDo::operator()` — `u->AI()->OnCallForHelp(i_enemy)` (:262)
    #[tokio::test]
    async fn call_for_help_obeys_the_faction_call_for_help_bits() {
        // Arrange: a responding camp — the control.
        let mut responding = camp_map();
        let attacker = foe(&mut responding, 20.0);
        let caller = camp_mob(&mut responding, 0.0);
        let helper = camp_mob(&mut responding, 2.0);
        let now = Instant::now();
        responding.map().begin_attack(caller, attacker, now);

        // Act
        responding.map().call_for_help(caller, 30.0, now);

        // Assert
        assert!(
            responding.map().sim.melee.state.contains_key(&helper),
            "a responding template answers Creature::CallForHelp"
        );

        // Arrange: the same camp, but its template flees from calls for help.
        let mut fleeing = camp_map_with(0x0400);
        let attacker = foe(&mut fleeing, 20.0);
        let caller = camp_mob(&mut fleeing, 0.0);
        let coward = camp_mob(&mut fleeing, 2.0);
        fleeing.map().begin_attack(caller, attacker, now);

        // Act
        fleeing.map().call_for_help(caller, 30.0, now);

        // Assert
        assert!(
            !fleeing.map().sim.melee.state.contains_key(&coward),
            "a FLEE_FROM_CALL_FOR_HELP template must not charge in"
        );
        assert!(
            fleeing
                .map()
                .sim
                .assistance
                .panic_until
                .contains_key(&coward),
            "it panics instead — SetInPanic(10000)"
        );
    }

    /// PIN for `DEEP_W5_ai_movement_maps#F9`. `Creature::CallForHelp` recruits by relation, range
    /// and sight, not by faction id: a friendly creature of a DIFFERENT faction template answers,
    /// a same-faction creature behind a wall does not, nor does one above the caller that is
    /// inside the radius horizontally but not in 3D.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiers.cpp
    /// `MaNGOS::CallOfHelpCreatureInRangeDo::operator()` (:245-263)
    #[tokio::test]
    async fn call_for_help_recruits_by_relation_range_and_sight() {
        /// A second template in the camp's faction group: friendly to it, hostile to the foe.
        const ALLY: u32 = 15;
        // A wall in the x = -3 plane, between the caller at the origin and the walled mob at x = -6.
        const WALL: [[(f32, f32, f32); 3]; 2] = [
            [(-3.0, -5.0, -5.0), (-3.0, 5.0, -5.0), (-3.0, 5.0, 10.0)],
            [(-3.0, -5.0, -5.0), (-3.0, 5.0, 10.0), (-3.0, -5.0, 10.0)],
        ];
        let mut fixture = TestMap::new().with_los_occluders(&WALL).with_dbc(|dbc| {
            dbc.push_faction_template(CAMP, 0, 1, 1, 2);
            dbc.push_faction_template(ALLY, 0, 1, 1, 2);
            dbc.push_faction_template(FOE, 0, 2, 2, 1);
            dbc.set_faction_template_flags(CAMP, 0x0001);
            dbc.set_faction_template_flags(ALLY, 0x0001);
            dbc.set_faction_template_flags(FOE, 0x0001);
        });
        let attacker = foe(&mut fixture, 20.0);
        let caller = camp_mob(&mut fixture, 0.0);
        let ally = fixture.spawn_creature(|creature| {
            creature.faction = ALLY;
            creature.health = 100;
            creature.position.x = 4.0;
        });
        let walled = camp_mob(&mut fixture, -6.0);
        let above = fixture.spawn_creature(|creature| {
            creature.faction = CAMP;
            creature.health = 100;
            creature.position.y = 5.0;
            creature.position.z = 40.0;
        });
        let now = Instant::now();
        fixture.map().begin_attack(caller, attacker, now);

        fixture.map().call_for_help(caller, 10.0, now);

        let fighting =
            |fixture: &mut TestMap, who| fixture.map().sim.melee.state.contains_key(&who);
        assert!(
            fighting(&mut fixture, ally),
            "a friendly creature of another faction template answers"
        );
        assert!(
            !fighting(&mut fixture, walled),
            "a same-faction creature the caller cannot see does not"
        );
        assert!(
            !fighting(&mut fixture, above),
            "a creature 40 yd above is out of the 3D range"
        );
    }

    #[test]
    fn a_template_that_flees_from_a_call_for_help_scatters_even_when_it_also_responds() {
        // Arrange: both bits set — the shape of 1.12 templates 36, 81, 149 and 188.
        let both = 0x0001 | 0x0400;

        // Act
        let response = call_for_help_response(Some(both));

        // Assert: the flee test runs first, so the responder bit never gets a say.
        assert_eq!(response, AssistanceResponse::Flee);
    }

    #[test]
    fn a_responding_template_engages_the_caller_s_enemy() {
        // Arrange / Act / Assert
        assert_eq!(
            call_for_help_response(Some(0x0001)),
            AssistanceResponse::Engage
        );
    }

    #[test]
    fn a_template_with_neither_bit_ignores_the_call() {
        // Arrange / Act / Assert: flags 0 is silence, not a default engage.
        assert_eq!(call_for_help_response(Some(0)), AssistanceResponse::Ignore);
    }

    #[test]
    fn a_creature_with_no_faction_template_row_engages() {
        // Arrange / Act: upstream reads the two bits only inside `if (factionTemplate)`, so a
        // missing row falls through to `AttackStart` — the opposite of flags 0.
        let response = call_for_help_response(None);

        // Assert
        assert_eq!(response, AssistanceResponse::Engage);
    }

    /// `UnitAI::CheckForHelp` judges a neighbour by RELATION, not by faction id:
    /// `CanAssistInCombatAgainst(who, victim)` is `CanAssist(who) && CanAttackOnSight(victim)` in
    /// the open world, and only `CanJoinInAttacking(victim)` on an instanceable map. So a friendly
    /// creature of another faction template (an Anubisath Defender's Qiraji Scorpion) joins the
    /// fight, and inside an instance so does a creature that is merely hostile to the victim.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::CheckForHelp` (:495-522),
    /// classic/src/game/Entities/Relations.cpp `Unit::CanAssistInCombatAgainst` (:1420-1435)
    #[tokio::test]
    async fn check_for_help_recruits_by_relation_not_by_faction_id() {
        /// Friendly to the camp, hostile to the foe.
        const ALLY: u32 = 15;
        /// A group of its own: not friendly to the camp, but hostile to the foe.
        const LONER: u32 = 16;
        let run = |instanceable: bool| {
            let mut fixture = TestMap::new().with_dbc(|dbc| {
                dbc.push_faction_template(CAMP, 0, 1, 1, 2);
                dbc.push_faction_template(ALLY, 0, 1, 1, 2);
                dbc.push_faction_template(FOE, 0, 2, 2, 1);
                dbc.push_faction_template(LONER, 0, 4, 4, 2);
            });
            if instanceable {
                fixture = fixture.with_map_id(43, 1);
            }
            let attacker = foe(&mut fixture, 20.0);
            let caller = camp_mob(&mut fixture, 0.0);
            let ally = fixture.spawn_creature(|creature| {
                creature.faction = ALLY;
                creature.health = 100;
                creature.position.x = 3.0;
            });
            let loner = fixture.spawn_creature(|creature| {
                creature.faction = LONER;
                creature.health = 100;
                creature.position.y = 3.0;
            });
            let now = Instant::now();
            fixture.map().begin_attack(caller, attacker, now);

            fixture
                .map()
                .check_for_help(now + AGGRO_DELAY + AGGRO_DELAY);

            let fighting = |fixture: &mut TestMap, who: ObjectGuid| {
                fixture
                    .map()
                    .sim
                    .melee
                    .state
                    .get(&who)
                    .is_some_and(|state| state.target == attacker)
            };
            (fighting(&mut fixture, ally), fighting(&mut fixture, loner))
        };

        let (ally, loner) = run(false);
        assert!(
            ally,
            "a friendly creature of another faction template helps"
        );
        assert!(
            !loner,
            "outdoors a creature that cannot assist the fighter does not"
        );

        let (ally, loner) = run(true);
        assert!(ally);
        assert!(
            loner,
            "in an instance anyone who can join the attack on the victim does"
        );
    }

    /// Whether `who` is swinging at `victim`.
    fn fighting(fixture: &mut TestMap, who: ObjectGuid, victim: ObjectGuid) -> bool {
        fixture
            .map()
            .sim
            .melee
            .state
            .get(&who)
            .is_some_and(|state| state.target == victim)
    }

    /// The help-check window is armed when the creature ENTERS combat, not when it takes a victim:
    /// a creature drawn into combat by a hit before it swings back can draw help
    /// `CreatureCheckForHelpAggroDelay` after that hit, however late its own swing starts.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetInCombatState` (:8007-8011,
    /// `SetCanCheckForHelp(false)` + the re-enabling event) over
    /// classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::CheckForHelp` (:502)
    #[tokio::test]
    async fn the_help_check_window_runs_from_combat_entry_not_from_the_swing() {
        // Arrange
        let mut fixture = camp_map();
        let attacker = foe(&mut fixture, 20.0);
        let caller = camp_mob(&mut fixture, 0.0);
        let neighbour = camp_mob(&mut fixture, 2.0);
        let entry = Instant::now();
        fixture
            .map()
            .set_in_combat_with_aggressor(caller, attacker, true, entry);
        let swing = entry + AGGRO_DELAY + AGGRO_DELAY;
        fixture.map().begin_attack(caller, attacker, swing);

        // Act
        fixture.map().check_for_help(swing);

        // Assert
        assert!(
            fighting(&mut fixture, neighbour, attacker),
            "the window closed AGGRO_DELAY after the combat entry, not after the swing"
        );
    }

    /// The window belongs to the creature, not to its fight: one that entered combat and left it
    /// again inside `CreatureCheckForHelpAggroDelay` still cannot answer a neighbour's fight until
    /// the window closes.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::CheckForHelp` (:502,
    /// `!me->CanCheckForHelp()`)
    #[tokio::test]
    async fn a_creature_inside_its_own_help_check_window_does_not_help() {
        // Arrange: the caller has been fighting for a while; the neighbour's own combat (an
        // assist with no enemy) has just started and already ended.
        let mut fixture = camp_map();
        let attacker = foe(&mut fixture, 20.0);
        let caller = camp_mob(&mut fixture, 0.0);
        let neighbour = camp_mob(&mut fixture, 2.0);
        let now = Instant::now();
        fixture
            .map()
            .begin_attack(caller, attacker, now - AGGRO_DELAY - AGGRO_DELAY);
        fixture
            .map()
            .set_in_combat_state_without_enemy(neighbour, false, now);
        fixture.map().sim.pet_combat.remove(&neighbour);

        // Act
        fixture.map().check_for_help(now + AGGRO_DELAY / 2);

        // Assert
        assert!(
            !fighting(&mut fixture, neighbour, attacker),
            "inside its own window the neighbour cannot check for help"
        );

        // Act
        fixture.map().check_for_help(now + AGGRO_DELAY);

        // Assert
        assert!(
            fighting(&mut fixture, neighbour, attacker),
            "once the window closes it helps"
        );
    }

    /// The bot seam that keeps a solo bot off a pack (design D23) names exactly what the aggro
    /// fan-out above would pull: a `FLAG_AGGRO_ON_AGGRO` slave and the rest of an `AGGRO_TOGETHER`
    /// spawn group — never a mob that merely stands near, and never the pulled mob itself.
    ///
    /// upstream: `CreatureLinkingHolder::DoCreatureLinkingEvent` (`LINKING_EVENT_AGGRO`) +
    /// `CreatureGroup::TriggerLinkingEvent` (`CREATURE_GROUP_EVENT_AGGRO`)
    #[tokio::test]
    async fn the_pack_mates_read_names_the_linked_slave_and_the_spawn_group() {
        let mut fixture = camp_map();
        let master = camp_mob(&mut fixture, 0.0);
        let slave = camp_mob(&mut fixture, 40.0);
        let grouped = camp_mob(&mut fixture, 60.0);
        let loner = camp_mob(&mut fixture, 3.0);
        {
            let map = fixture.map();
            for mob in [master, slave, grouped] {
                map.sim.spawns.creature_guids.insert(mob.counter(), mob);
            }
            map.sim.links.store.push_link(
                master.counter(),
                slave.counter(),
                crate::linking::flag::AGGRO_ON_AGGRO,
            );
            map.sim.spawn_groups.push_creature_group(
                7,
                crate::spawn_groups::CREATURE_GROUP_AGGRO_TOGETHER,
                &[master.counter(), grouped.counter()],
            );
        }

        let mates = fixture.map().sim.bot_unit_pack_mates(master.raw());
        let mut expected = vec![slave.raw(), grouped.raw()];
        expected.sort_unstable();
        assert_eq!(
            mates, expected,
            "the linked slave and the group member come along"
        );
        assert_eq!(
            fixture.map().sim.bot_unit_pack_mates(slave.raw()),
            Vec::<u64>::new(),
            "a slave's master joins only with TO_AGGRO_ON_AGGRO"
        );
        assert!(
            fixture
                .map()
                .sim
                .bot_unit_pack_mates(loner.raw())
                .is_empty(),
            "a mob that merely stands close is no pack mate"
        );
    }
}
