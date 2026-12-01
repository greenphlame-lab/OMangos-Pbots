//! Stonetalon Mountains scripts: Protect Kaya (a Grimtotem-ambush escort), Piznik's Gerenzo's
//! Orders (a three-wave goblin-defense event), and the Venture Co. Wagon Trap (`go_covert_ops`,
//! which wakes the nearby Venture Co. crew when detonated).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/stonetalon_mountains.cpp` /
//! `vmangos-core/src/scripts/kalimdor/stonetalon_mountains/stonetalon_mountains.cpp`
//! [`npc_kayaAI`] + [`npc_piznikAI`] (cmangos inert/missing for Piznik) + [`go_covertopsAI`].

use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, GameObjectScript, go_loot_state};
use world_core::world::{
    GoSpawnCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TempSpawn,
};

/// Protect Kaya. upstream: `QUEST_PROTECT_KAYA`.
const QUEST_PROTECT_KAYA: u32 = 6523;
/// upstream: the `SAY_*` `script_texts`.
const SAY_KAYA_START: i32 = -1_000_357;
const SAY_KAYA_AMBUSH: i32 = -1_000_358;
const SAY_KAYA_END: i32 = -1_000_359;
/// The Grimtotem ambushers. upstream: `NPC_GRIMTOTEM_*`.
const NPC_GRIMTOTEM_RUFFIAN: u32 = 11_910;
const NPC_GRIMTOTEM_BRUTE: u32 = 11_912;
const NPC_GRIMTOTEM_SORCERER: u32 = 11_913;
/// `FACTION_ESCORT_H_PASSIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_H_PASSIVE: u32 = 775;
/// upstream: `TEMPSPAWN_CORPSE_TIMED_DESPAWN, 30000`.
const AMBUSH_DESPAWN_MS: u32 = 30_000;
/// The ambush trio. upstream: the `WaypointReached(17)` summons.
const KAYA_AMBUSH: [(u32, f32, f32, f32, f32); 3] = [
    (NPC_GRIMTOTEM_RUFFIAN, -50.75, -500.77, -46.13, 0.4),
    (NPC_GRIMTOTEM_BRUTE, -40.05, -510.89, -46.05, 1.7),
    (NPC_GRIMTOTEM_SORCERER, -32.21, -499.20, -45.35, 2.8),
];

/// upstream: `npc_kayaAI` — escort Kaya Flathoof clear of the Grimtotem; one ambush trio
/// hits at waypoint 17, and she rewards at 19.
pub struct KayaAi;

impl CreatureScript for KayaAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_kaya.
        if quest != QUEST_PROTECT_KAYA {
            return;
        }
        ctx.script_text(SAY_KAYA_START, None);
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(
            FACTION_ESCORT_H_PASSIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            17 => {
                ctx.script_text(SAY_KAYA_AMBUSH, None);
                let me = ctx.me();
                for &(entry, x, y, z, o) in &KAYA_AMBUSH {
                    ctx.summon_at(
                        entry,
                        (x, y, z, o),
                        TempSpawn::corpse_timed(AMBUSH_DESPAWN_MS),
                        Some(me),
                        None,
                    );
                }
            }
            19 => {
                ctx.script_text(SAY_KAYA_END, None);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_PROTECT_KAYA);
                }
            }
            _ => {}
        }
    }
}

// ───────────────────────────── npc_piznik ─────────────────────────────

/// Gerenzo's Orders. upstream: `QUEST_GERENOS_ORDERS`.
const QUEST_GERENZOS_ORDERS: u32 = 1090;
/// The three Windshear attacker entries summoned across the waves. upstream: the `SummonCreature`
/// entries 3998 / 4001 / 4003.
const NPC_WINDSHEAR_VERMIN: u32 = 3998;
const NPC_WINDSHEAR_TUNNEL_RAT: u32 = 4001;
const NPC_WINDSHEAR_GEOMANCER: u32 = 4003;
/// `FACTION_ESCORT_N_FRIEND_ACTIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_N_FRIEND_ACTIVE: u32 = 495;
/// `UNIT_FLAG_IMMUNE_TO_NPC` / `UNIT_FLAG_PVP`. upstream: UnitDefines.h.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
const UNIT_FLAG_PVP: u32 = 0x0000_1000;
/// upstream: `TEMPSUMMON_TIMED_OR_CORPSE_DESPAWN, 120000`.
const WINDSHEAR_DESPAWN_MS: u32 = 120_000;
/// The point each attacker charges to, and its facing. upstream: the `JustSummoned`
/// `MovePoint(2, …)` / `SetHomePosition`.
const WINDSHEAR_CHARGE_POINT: (f32, f32, f32) = (959.93, -261.39, -5.75);
const WINDSHEAR_CHARGE_POINT_ID: u32 = 2;
/// The three wave durations (ms). upstream: the `EventTimer > {60000,120000,180000}` gates.
const WAVE_2_AT_MS: u32 = 60_000;
const WAVE_3_AT_MS: u32 = 120_000;
const EVENT_END_AT_MS: u32 = 180_000;

/// The wave the event is between. upstream: the `Phase` enum.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PiznikPhase {
    /// The first wave fires immediately on event start. upstream: `EVENT_PHASE_INIT`.
    Init,
    /// Waiting on the 60 s mark for the second wave. upstream: `EVENT_PHASE_SECOND_WAVE`.
    SecondWave,
    /// Waiting on the 120 s mark for the third wave. upstream: `EVENT_PHASE_THIRD_WAVE`.
    ThirdWave,
    /// Waiting on the 180 s mark to reward and close. upstream: `EVENT_PHASE_END`.
    End,
}

/// The defense event's live state. upstream: the `npc_piznikAI` members.
struct PiznikEvent {
    /// The player who started it (rewarded at the end, failed if Piznik dies). upstream: `pGuid`.
    player: ObjectGuid,
    /// Time elapsed since the event began. upstream: `EventTimer`.
    elapsed_ms: u32,
    /// Which wave gate is next. upstream: `EventPhase`.
    phase: PiznikPhase,
    /// Piznik's faction before it was swapped friendly, restored at the end. upstream:
    /// `TEMPFACTION_RESTORE_RESPAWN` / `RestoreFaction`.
    original_faction: u32,
}

/// upstream: `npc_piznikAI` — Piznik (4276) defends his position through three timed waves of
/// Windshear attackers (quest 1090 "Gerenzo's Orders"). Accepting the quest turns him PvP-flagged,
/// drops his NPC-immunity, and friends him to the player; surviving 180 s rewards the quest, while
/// his death fails it. (Piznik's `JustRespawned` NPC-immunity flag is set on every `reset`, since
/// the port has no separate respawn hook.)
#[derive(Default)]
pub struct PiznikAi {
    /// `Some` while the defense is running. upstream: `InEvent` + the event members.
    event: Option<PiznikEvent>,
}

impl PiznikAi {
    /// Advances the live event to `phase` (no-op if the event ended). upstream: `EventPhase = …`.
    fn set_phase(&mut self, phase: PiznikPhase) {
        if let Some(event) = self.event.as_mut() {
            event.phase = phase;
        }
    }

    /// Summons one Windshear attacker that charges Piznik's line. upstream: the per-wave
    /// `SummonCreature` + the `JustSummoned` `MovePoint`/`SetHomePosition`.
    fn summon_attacker(ctx: &mut ScriptCtx<'_>, entry: u32, point: (f32, f32, f32, f32)) {
        let summon = ctx.summon_at(
            entry,
            point,
            TempSpawn::corpse_timed(WINDSHEAR_DESPAWN_MS),
            None,
            None,
        );
        if summon != ObjectGuid::default() {
            let (x, y, z) = WINDSHEAR_CHARGE_POINT;
            // The home-position move (SetHomePosition) is the upstream leash anchor; only the
            // charge move is modelled, the leash anchor is cosmetic.
            ctx.move_summon_to(summon, x, y, z, WINDSHEAR_CHARGE_POINT_ID);
        }
    }

    /// upstream: the `EVENT_PHASE_INIT` two-mob opener (also reused by the timed waves).
    fn spawn_wave(ctx: &mut ScriptCtx<'_>, geomancer: bool, extra_vermin: bool) {
        Self::summon_attacker(
            ctx,
            NPC_WINDSHEAR_VERMIN,
            (935.693, -262.0789, -2.1552, 0.5),
        );
        Self::summon_attacker(
            ctx,
            NPC_WINDSHEAR_TUNNEL_RAT,
            (931.6735, -261.3967, -2.0203, 6.5),
        );
        if extra_vermin {
            Self::summon_attacker(
                ctx,
                NPC_WINDSHEAR_VERMIN,
                (930.4216, -266.4603, -1.6689, 0.5),
            );
        }
        if geomancer {
            Self::summon_attacker(
                ctx,
                NPC_WINDSHEAR_GEOMANCER,
                (930.4216, -266.4603, -1.6689, 0.5),
            );
        }
    }
}

impl CreatureScript for PiznikAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: JustRespawned — out of an event Piznik is immune to NPC attackers.
        self.event = None;
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_piznik → StartEvent.
        if quest != QUEST_GERENZOS_ORDERS || self.event.is_some() {
            return;
        }
        self.event = Some(PiznikEvent {
            player,
            elapsed_ms: 0,
            phase: PiznikPhase::Init,
            original_faction: ctx.faction(),
        });
        ctx.set_unit_flag(UNIT_FLAG_PVP, true);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
        ctx.set_faction(FACTION_ESCORT_N_FRIEND_ACTIVE);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: JustDied — if the defense was live, the player fails the quest.
        if let Some(event) = self.event.take() {
            ctx.fail_quest(event.player, QUEST_GERENZOS_ORDERS);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — the wave clock only advances out of combat (melee is the engine's job).
        if ctx.victim().is_some() {
            return;
        }
        let Some(&PiznikEvent {
            phase,
            elapsed_ms,
            player,
            original_faction,
        }) = self.event.as_ref()
        else {
            return;
        };

        // upstream chains the four phase checks as independent `if`s each tick; only the elapsed-time
        // gate stops more than one firing per tick (Init then SecondWave-at-0 never both fire).
        match phase {
            PiznikPhase::Init => {
                Self::spawn_wave(ctx, false, false);
                self.set_phase(PiznikPhase::SecondWave);
            }
            PiznikPhase::SecondWave if elapsed_ms > WAVE_2_AT_MS => {
                Self::spawn_wave(ctx, false, true);
                self.set_phase(PiznikPhase::ThirdWave);
            }
            PiznikPhase::ThirdWave if elapsed_ms > WAVE_3_AT_MS => {
                Self::spawn_wave(ctx, true, false);
                self.set_phase(PiznikPhase::End);
            }
            PiznikPhase::End if elapsed_ms > EVENT_END_AT_MS => {
                self.event = None;
                ctx.complete_quest_event(player, QUEST_GERENZOS_ORDERS);
                ctx.set_unit_flag(UNIT_FLAG_PVP, false);
                ctx.set_faction(original_faction); // upstream: RestoreFaction.
                return;
            }
            _ => {}
        }

        if let Some(event) = self.event.as_mut() {
            event.elapsed_ms = event.elapsed_ms.saturating_add(diff);
        }
    }
}

// ─────────────────────────── go_covert_ops ───────────────────────────

/// The Venture Co. NPC entries the wagon trap calls in. upstream: `ventureCoList` /
/// `NPC_VENTURE_*` (3991/3989/3999/4004/3988).
const VENTURE_CO_LIST: [u32; 5] = [3991, 3989, 3999, 4004, 3988];
/// How far the trap reaches for its crew. upstream: the `100.0f` search range.
const COVERT_OPS_SEARCH_RANGE: f32 = 100.0;
/// How close the called NPCs gather to the wagon. upstream: the `GetContactPoint(…, 10.0f)`.
const COVERT_OPS_CONTACT_DISTANCE: f32 = 10.0;
/// The delay before the crew walks over to inspect. upstream: `m_callTimer = 2 * IN_MILLISECONDS`.
const COVERT_OPS_CALL_DELAY_MS: u32 = 2_000;
/// How long the crew lingers before heading home. upstream: `m_returnTimer = 45 * IN_MILLISECONDS`.
const COVERT_OPS_RETURN_DELAY_MS: u32 = 45_000;

/// The scratchpad timer the call delay counts down in. upstream: `m_callTimer`.
const TIMER_CALL: usize = 0;
/// The scratchpad timer the return delay counts down in. upstream: `m_returnTimer`.
const TIMER_RETURN: usize = 1;
/// The scratchpad latch for `PHASE_CALLING`. upstream: `m_phase == PHASE_CALLING`.
const FLAG_CALLING: usize = 0;
/// The scratchpad latch for `PHASE_HOMING`. upstream: `m_phase == PHASE_HOMING`.
const FLAG_HOMING: usize = 1;

// The shared, stateless GO script keeps both phases' state in one guid-keyed scratchpad (4 timers +
// 4 flags); a slot collision or out-of-range index would silently corrupt the state machine, so the
// invariants are enforced at compile time.
const _: () = assert!(
    TIMER_CALL != TIMER_RETURN,
    "phase timers must not share a slot"
);
const _: () = assert!(
    FLAG_CALLING != FLAG_HOMING,
    "phase latches must not share a slot"
);
const _: () = assert!(
    TIMER_CALL < 4 && TIMER_RETURN < 4,
    "timer slots must fit the scratchpad"
);
const _: () = assert!(
    FLAG_CALLING < 4 && FLAG_HOMING < 4,
    "flag slots must fit the scratchpad"
);
const _: () = assert!(
    COVERT_OPS_RETURN_DELAY_MS > COVERT_OPS_CALL_DELAY_MS,
    "the crew must gather before they are sent home"
);

/// upstream: `go_covertopsAI` — the Venture Co. Wagon Trap (GO 19590). When sprung (its loot state
/// drops to `GO_JUST_DEACTIVATED`, the upstream charge-spend after the NG-5 explosives detonate it)
/// it wakes every nearby Venture Co. NPC: after 2 s the living, out-of-combat ones run over to
/// inspect the wagon, and after 45 s they head back home.
///
/// The upstream AI holds the gathered NPC list as a member; the port's shared, stateless GO script
/// keeps only the two phase timers + latches in the guid-keyed scratchpad and re-gathers the crew at
/// each phase transition (the same `within 100y` set, minus any that died or entered combat) rather
/// than caching a list — behaviourally equivalent for a stationary wagon and its tight cluster.
pub struct CovertOpsTrap;

impl CovertOpsTrap {
    /// The living, out-of-combat Venture Co. NPCs within reach of the wagon — the set both phases act
    /// on. Gathered up front (an immutable read) so the phase can then mutate each in turn. upstream:
    /// the `m_ventureNpcList` walk, re-collected per phase rather than cached.
    fn callable_crew(ctx: &GoSpawnCtx<'_>) -> Vec<ObjectGuid> {
        let mut crew = Vec::new();
        for &entry in &VENTURE_CO_LIST {
            for npc in ctx.creatures_of_entry_in_range(entry, COVERT_OPS_SEARCH_RANGE) {
                // `creatures_of_entry_in_range` already filters the dead; skip the ones fighting.
                if !ctx.creature_in_combat(npc) {
                    crew.push(npc);
                }
            }
        }
        crew
    }
}

impl GameObjectScript for CovertOpsTrap {
    fn on_loot_state_change(&self, ctx: &mut GoSpawnCtx<'_>, state: u8, _user: ObjectGuid) {
        // upstream: OnLootStateChange — only the spring (GO_JUST_DEACTIVATED) starts the calling phase.
        if state != go_loot_state::JUST_DEACTIVATED {
            return;
        }
        ctx.set_flag(FLAG_CALLING, true);
        ctx.set_flag(FLAG_HOMING, false);
        ctx.set_timer(TIMER_CALL, COVERT_OPS_CALL_DELAY_MS);
    }

    fn update(&self, ctx: &mut GoSpawnCtx<'_>, diff: u32) {
        // upstream: UpdateAI — the call phase, then the home phase. The `<` matches the upstream
        // `m_callTimer < diff` gate (a tick that exactly lands on the timer falls through to the
        // decrement and fires next tick).
        if ctx.flag(FLAG_CALLING) {
            let remaining = ctx.timer(TIMER_CALL);
            if remaining < diff {
                // upstream: `ventureNpc->SetWalk(false)` + `MovePoint(1, contact point)`.
                for npc in Self::callable_crew(ctx) {
                    ctx.set_creature_walk(npc, false);
                    ctx.move_creature_to_contact_point(npc, COVERT_OPS_CONTACT_DISTANCE);
                }
                ctx.set_flag(FLAG_CALLING, false);
                ctx.set_flag(FLAG_HOMING, true);
                ctx.set_timer(TIMER_RETURN, COVERT_OPS_RETURN_DELAY_MS);
            } else {
                ctx.set_timer(TIMER_CALL, remaining - diff);
            }
        } else if ctx.flag(FLAG_HOMING) {
            let remaining = ctx.timer(TIMER_RETURN);
            if remaining < diff {
                // upstream: `ventureNpc->SetWalk(true)` + `AI()->EnterEvadeMode()`.
                for npc in Self::callable_crew(ctx) {
                    ctx.set_creature_walk(npc, true);
                    ctx.evade_creature_home(npc);
                }
                ctx.set_flag(FLAG_HOMING, false);
            } else {
                ctx.set_timer(TIMER_RETURN, remaining - diff);
            }
        }
    }
}

#[cfg(test)]
mod covert_ops_tests {
    use super::VENTURE_CO_LIST;

    #[test]
    fn wakes_the_five_upstream_venture_co_entries() {
        // upstream: ventureCoList = { DEFORESTER 3991, LOGGER 3989, DIGGER 3999, OVERLORD 4004,
        // OPERATOR 3988 } — the exact five entries, with no duplicate slots. (The phase scratchpad-slot
        // and timing invariants are enforced at compile time above.)
        let mut entries = VENTURE_CO_LIST;
        entries.sort_unstable();
        assert_eq!(entries, [3988, 3989, 3991, 3999, 4004]);
    }
}
