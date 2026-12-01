//! Ashenvale scripts: the Vorsha the Lasher brazier event (`npc_muglash` +
//! `go_naga_brazier`), the Freedom to Ruul ambush escort, Torek's Assault, and the
//! Supplies to Auberdine ambush escort.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/ashenvale.cpp`
//! [`npc_muglashAI`], [`npc_ruul_snowhoofAI`], [`npc_torekAI`], [`npc_feero_ironhandAI`],
//! `GOUse_go_naga_brazier`.

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, GoUseScript, SpellScript};
use world_core::world::{
    EscortStart, EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN,
    TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER, TempSpawn,
};

/// `GO_FLAG_NO_INTERACT`. upstream: SharedDefines.h.
const GO_FLAG_NO_INTERACT: u32 = 0x10;
/// `GO_STATE_READY` (closed). upstream: GameObject.h.
const GO_STATE_READY: u8 = 1;
/// `EMOTE_ONESHOT_TALK` / `_BOW` / `_POINT` / `_CHEER`. upstream: SharedDefines.h.
const EMOTE_ONESHOT_TALK: u32 = 1;
const EMOTE_ONESHOT_BOW: u32 = 2;
const EMOTE_ONESHOT_CHEER: u32 = 4;
const EMOTE_ONESHOT_POINT: u32 = 25;
/// `UNIT_STAND_STATE_STAND` / `_SIT`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_SIT: u8 = 1;
/// `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
/// `FACTION_ESCORT_H_NEUTRAL_PASSIVE` / `FACTION_ESCORT_A_NEUTRAL_PASSIVE`.
/// upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_H_NEUTRAL_PASSIVE: u32 = 33;
const FACTION_ESCORT_A_NEUTRAL_PASSIVE: u32 = 10;

// ───────────────────────────── npc_muglash + go_naga_brazier ─────────────────────────────

/// Vorsha the Lasher. upstream: `QUEST_VORSHA`.
const QUEST_VORSHA: u32 = 6641;
/// upstream: the `SAY_MUGLASH_*` `broadcast_text` ids.
const SAY_MUGLASH_AGGRO: u32 = 8412;
const SAY_MUGLASH_BRAZIER: u32 = 8556;
const SAY_MUGLASH_FAIL: u32 = 8409;
const SAY_MUGLASH_EVENT_01: u32 = 8410;
const SAY_MUGLASH_EVENT_02: u32 = 8413;
const SAY_MUGLASH_EVENT_03: u32 = 8567;
const SAY_MUGLASH_EVENT_04: u32 = 8568;
const SAY_MUGLASH_SUCCESS: u32 = 8569;
const SAY_MUGLASH_SUCCESS_02: u32 = 8558;
const SAY_MUGLASH_SUCCESS_03: u32 = 8564;
const SAY_MUGLASH_SUCCESS_04: u32 = 8565;
/// The flavor aura while he waits at the brazier. upstream: `SPELL_MUGLASH_WAITING`.
const SPELL_MUGLASH_WAITING: u32 = 20_861;
/// upstream: `GO_NAGA_BRAZIER` / `NPC_MUGLASH`.
const GO_NAGA_BRAZIER: u32 = 178_247;
const NPC_MUGLASH: u32 = 12_717;
/// upstream: the first/second wave entries and Vorsha.
const NPC_WRATH_RIDER: u32 = 3713;
const NPC_WRATH_SORCERESS: u32 = 3717;
const NPC_WRATH_RAZORTAIL: u32 = 3712;
const NPC_WRATH_PRIESTESS: u32 = 3944;
const NPC_WRATH_MYRMIDON: u32 = 3711;
const NPC_WRATH_SEAWITCH: u32 = 3715;
const NPC_VORSHA: u32 = 12_940;
/// upstream: the `nagaLocations` / `secondnagaLocations` / Vorsha spawn coordinates.
const WAVE_ONE: [(u32, f32, f32, f32); 3] = [
    (NPC_WRATH_RAZORTAIL, 3_629.919_4, 1_169.998_7, -3.447_255_8),
    (NPC_WRATH_RIDER, 3_617.851_6, 1_097.716_6, -4.087_748_5),
    (NPC_WRATH_SORCERESS, 3_583.149_7, 1_165.565_8, -5.366_016_4),
];
const WAVE_TWO: [(u32, f32, f32, f32); 3] = [
    (NPC_WRATH_MYRMIDON, 3575.009, 1_119.870_4, -4.254_745_5),
    (NPC_WRATH_SEAWITCH, 3_606.944_8, 1_176.382_2, -2.963_210_8),
    (NPC_WRATH_PRIESTESS, 3_651.538_3, 1_155.552_2, -3.962_864_6),
];
const VORSHA_SPAWN: (f32, f32, f32, f32) = (3_630.209_2, 1_190.353_6, -16.624_332, 0.0);
/// upstream: `TEMPSPAWN_TIMED_OOC_DESPAWN, 60000`.
const WAVE_DESPAWN_MS: u32 = 60_000;
/// The `creature_movement_template` path each naga (and Vorsha) swims in on. upstream: the
/// `MovePath(1)` in `JustSummoned`.
const SUMMON_PATH_ID: u32 = 1;
/// The brazier window before the escort fails. upstream: `ResetTimer(MUGLASH_FAIL, 300000)`.
const BRAZIER_FAIL_MS: u32 = 300_000;
/// `INTERACTION_DISTANCE * 2` — the brazier search reach. upstream: the `GetClosest…` calls.
const BRAZIER_REACH: f32 = 10.0;
/// The brazier's signal into Muglash's AI. upstream: `AI_EVENT_CUSTOM_A`.
const NOTIFY_BRAZIER_LIT: u32 = 1;

/// upstream: `npc_muglashAI` — an `npc_escortAI` rowed to the naga island: the player
/// lights the brazier, two naga waves and Vorsha attack, Muglash rewards and leaves.
/// Adaptations: the waves charge Muglash directly (upstream walks them along a spawn
/// path first), and his post-event milling-about is a plain stand (no random walk).
#[derive(Default)]
pub struct MuglashAi {
    /// The event ladder position. upstream: `m_uiEventId`.
    event_id: u32,
    /// Counts down to the next ladder step (0 = idle). upstream: `MUGLASH_EVENT` timer.
    event_ms: u32,
    /// Counts down to the brazier fail (0 = disarmed). upstream: `MUGLASH_FAIL` timer.
    fail_ms: u32,
    /// Live first/second wave members. upstream: `m_uiWaveOneAlive`/`m_uiWaveTwoAlive`.
    wave_one_alive: u8,
    wave_two_alive: u8,
}

impl MuglashAi {
    /// One ladder step. upstream: `DoEvent`.
    fn run_event(&mut self, ctx: &mut ScriptCtx<'_>) {
        match self.event_id {
            0 => {
                // At the brazier: ask for a light, arm the fail clock.
                if let Some(player) = ctx.escort_player() {
                    ctx.broadcast_text(SAY_MUGLASH_BRAZIER, Some(player));
                    ctx.emote(EMOTE_ONESHOT_TALK);
                }
                self.fail_ms = BRAZIER_FAIL_MS;
                self.event_id = 1;
                self.event_ms = 2000;
            }
            1 => {
                // The brazier becomes usable; the waiting aura marks him.
                if let Some(go) = ctx.nearest_gameobject_guid(GO_NAGA_BRAZIER, BRAZIER_REACH) {
                    ctx.set_go_flag(go, GO_FLAG_NO_INTERACT, false);
                }
                let me = ctx.me();
                ctx.cast(me, SPELL_MUGLASH_WAITING);
            }
            2 => {
                // Lit: the first wave storms the island.
                if let Some(player) = ctx.escort_player() {
                    ctx.broadcast_text(SAY_MUGLASH_EVENT_01, Some(player));
                }
                for (entry, x, y, z) in WAVE_ONE {
                    // upstream: `SummonCreature(…, TEMPSPAWN_TIMED_OOC_DESPAWN, 60000, true, true)` —
                    // an active object, running; it swims its own path (`JustSummoned`).
                    Self::summon_naga(ctx, entry, (x, y, z, 0.0), true);
                }
                ctx.set_escort_paused(false); // walk to the fighting spot
            }
            3 => {
                // First wave down: a breather.
                ctx.broadcast_text(SAY_MUGLASH_EVENT_02, None);
                ctx.set_stand_state(STAND_STATE_SIT);
                self.event_id = 4;
                self.event_ms = 9000;
            }
            4 => {
                ctx.set_stand_state(STAND_STATE_SIT);
                self.event_id = 5;
            }
            5 => {
                // Second wave down.
                ctx.broadcast_text(SAY_MUGLASH_EVENT_03, None);
                self.event_id = 6;
                self.event_ms = 3000;
            }
            6 => {
                ctx.emote(EMOTE_ONESHOT_POINT);
                ctx.broadcast_text(SAY_MUGLASH_EVENT_04, None);
            }
            7 => {
                // Vorsha dead: celebration.
                ctx.emote(EMOTE_ONESHOT_CHEER);
                if let Some(player) = ctx.escort_player() {
                    ctx.broadcast_text(SAY_MUGLASH_SUCCESS, Some(player));
                }
                self.event_id = 8;
                self.event_ms = 8000;
            }
            8 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_VORSHA);
                    ctx.broadcast_text(SAY_MUGLASH_SUCCESS_02, Some(player));
                }
                ctx.emote(EMOTE_ONESHOT_BOW);
                self.event_id = 9;
                self.event_ms = 3000;
            }
            9 => {
                ctx.emote(EMOTE_ONESHOT_TALK);
                ctx.broadcast_text(SAY_MUGLASH_SUCCESS_03, None);
                self.event_id = 10;
                self.event_ms = 5000;
            }
            10 => {
                ctx.broadcast_text(SAY_MUGLASH_SUCCESS_04, None);
                self.event_id = 11;
                self.event_ms = 5000;
            }
            _ => {
                // Done: the escort ends and he wanders off the record.
                ctx.end_escort();
                ctx.despawn_after(14_000);
            }
        }
    }

    /// Summons one naga (or Vorsha) as an active object under the 60 s out-of-combat despawn,
    /// running when `run`; it is not set on Muglash — [`on_summoned`](CreatureScript::on_summoned)
    /// starts it on its own path. upstream: `SummonCreature(entry, x, y, z, 0,
    /// TEMPSPAWN_TIMED_OOC_DESPAWN, 60000, true, run)`.
    fn summon_naga(ctx: &mut ScriptCtx<'_>, entry: u32, at: (f32, f32, f32, f32), run: bool) {
        let naga = ctx.summon_at(entry, at, TempSpawn::timed_ooc(WAVE_DESPAWN_MS), None, None);
        ctx.make_active_object(naga);
        if run {
            ctx.set_creature_walk(naga, false);
        }
    }

    /// The brazier window closed unlit. upstream: `DoFailEscort`.
    fn fail_brazier(ctx: &mut ScriptCtx<'_>) {
        if let Some(player) = ctx.escort_player() {
            ctx.broadcast_text(SAY_MUGLASH_FAIL, Some(player));
            ctx.emote(EMOTE_ONESHOT_TALK);
        }
        if let Some(go) = ctx.nearest_gameobject_guid(GO_NAGA_BRAZIER, BRAZIER_REACH) {
            ctx.set_go_flag(go, GO_FLAG_NO_INTERACT, true);
        }
    }
}

impl CreatureScript for MuglashAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — only between escorts.
        if !ctx.is_escorting() {
            self.event_id = 0;
            self.event_ms = 0;
            self.fail_ms = 0;
            self.wave_one_alive = 0;
            self.wave_two_alive = 0;
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: Aggro — a coin-flip line, only during the island hold.
        if rand::rng().random_range(0..2) == 0
            && let Some(player) = ctx.escort_player()
        {
            ctx.broadcast_text(SAY_MUGLASH_AGGRO, Some(player));
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_muglash.
        if quest != QUEST_VORSHA {
            return;
        }
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(
            FACTION_ESCORT_H_NEUTRAL_PASSIVE,
            TEMPFACTION_RESTORE_RESPAWN,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            // Into the water: swim the lake leg off the navmesh. upstream: `SetIgnoreMMAP(true)`.
            10 => {
                let me = ctx.me();
                ctx.set_creature_ignore_mmap(me, true);
            }
            // The first point after the water. upstream: `SetIgnoreMMAP(false)`.
            12 => {
                let me = ctx.me();
                ctx.set_creature_ignore_mmap(me, false);
            }
            15 => {
                ctx.set_escort_paused(true);
                self.event_id = 0;
                self.event_ms = 2000;
            }
            16 => ctx.set_escort_paused(true),
            17 => {
                ctx.set_escort_paused(true);
                self.event_id = 5;
                self.event_ms = 2000;
            }
            _ => {}
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The player lit the brazier. upstream: ReceiveAIEvent CUSTOM_A.
        if event == NOTIFY_BRAZIER_LIT {
            self.fail_ms = 0;
            ctx.remove_aura(SPELL_MUGLASH_WAITING);
            self.event_id = 2;
            self.event_ms = 2000;
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Every summon swims out of the lake along its own path 1, off the navmesh so it can
        // climb out of the water. upstream: JustSummoned — `SetIgnoreMMAP(true)` + `MovePath(1)`.
        ctx.set_creature_ignore_mmap(summon, true);
        ctx.creature_move_path(summon, SUMMON_PATH_ID);
        // upstream: JustSummoned — count the wave in.
        match entry {
            NPC_WRATH_RAZORTAIL | NPC_WRATH_RIDER | NPC_WRATH_SORCERESS => {
                self.wave_one_alive += 1;
            }
            NPC_WRATH_MYRMIDON | NPC_WRATH_SEAWITCH | NPC_WRATH_PRIESTESS => {
                self.wave_two_alive += 1;
            }
            _ => {}
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // upstream: SummonedCreatureJustDied — wave bookkeeping drives the ladder.
        match entry {
            NPC_WRATH_RAZORTAIL | NPC_WRATH_RIDER | NPC_WRATH_SORCERESS => {
                self.wave_one_alive = self.wave_one_alive.saturating_sub(1);
                if self.wave_one_alive == 0 {
                    for (entry, x, y, z) in WAVE_TWO {
                        // upstream: `SummonCreature(…, 60000, true, true)` — an active object,
                        // running.
                        Self::summon_naga(ctx, entry, (x, y, z, 0.0), true);
                    }
                    self.event_id = 3;
                    self.event_ms = 5000;
                }
            }
            NPC_WRATH_MYRMIDON | NPC_WRATH_SEAWITCH | NPC_WRATH_PRIESTESS => {
                self.wave_two_alive = self.wave_two_alive.saturating_sub(1);
                if self.wave_two_alive == 0 {
                    // upstream: `SummonCreature(NPC_VORSHA, …, 60000, true, false)` — an active
                    // object, walking.
                    Self::summon_naga(ctx, NPC_VORSHA, VORSHA_SPAWN, false);
                    ctx.set_escort_paused(false); // on to the next hold point
                }
            }
            NPC_VORSHA => {
                self.event_id = 7;
                self.event_ms = 2000;
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The two script clocks; combat is engine melee. upstream: the custom actions.
        if self.fail_ms != 0 {
            if self.fail_ms <= diff {
                self.fail_ms = 0;
                Self::fail_brazier(ctx);
            } else {
                self.fail_ms -= diff;
            }
        }
        if self.event_ms != 0 {
            if self.event_ms <= diff {
                self.event_ms = 0;
                self.run_event(ctx);
            } else {
                self.event_ms -= diff;
            }
        }
    }
}

/// `go_naga_brazier`: lighting it tells Muglash to start the waves and re-seals the
/// brazier. upstream: `GOUse_go_naga_brazier`.
pub struct GoNagaBrazier;

impl GoUseScript for GoNagaBrazier {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if let Some(muglash) = ctx.nearest_creature(NPC_MUGLASH, BRAZIER_REACH) {
            ctx.notify(muglash, NOTIFY_BRAZIER_LIT);
        }
        let brazier = ctx.target();
        ctx.set_go_state(brazier, GO_STATE_READY);
        ctx.set_go_flag(brazier, GO_FLAG_NO_INTERACT, true);
        true
    }
}

// ───────────────────────────── npc_ruul_snowhoof ─────────────────────────────

/// Freedom to Ruul. upstream: `QUEST_FREEDOM_TO_RUUL`.
const QUEST_FREEDOM_TO_RUUL: u32 = 6482;
/// upstream: the Thistlefur ambusher entries.
const RUUL_AMBUSHERS: [u32; 3] = [3925, 3924, 3926];
/// upstream: `m_ruulAmbushCoords`.
const RUUL_AMBUSH_COORDS: [(f32, f32, f32); 2] =
    [(3425.33, -595.93, 178.31), (3245.34, -506.66, 150.05)];
/// upstream: `SPELL_RUUL_SHAPECHANGE` / `SAY_RUUL_COMPLETE`.
const SPELL_RUUL_SHAPECHANGE: u32 = 20_514;
const SAY_RUUL_COMPLETE: i32 = -1_010_022;

/// upstream: `npc_ruul_snowhoofAI` — a shapechanged tauren escorted out of Thistlefur
/// hold through two ambushes; he sheds the bear shape at the end.
#[derive(Default)]
pub struct RuulSnowhoofAi {
    /// Where Ruul stood when the current ambush sprang — where its ambushers run to as they land.
    /// upstream: the `m_creature->GetPosition…()` read inside `DoSpawnAmbush`.
    ambush_target: Option<(f32, f32, f32)>,
}

impl RuulSnowhoofAi {
    /// upstream: `DoSpawnAmbush` — three Thistlefur within 7 yd of the ambush point, standing
    /// until killed (`TEMPSPAWN_DEAD_DESPAWN`), each sent running to where Ruul stands
    /// ([`on_summoned`](CreatureScript::on_summoned)).
    fn spawn_ambush(&mut self, ctx: &mut ScriptCtx<'_>, ambush: (f32, f32, f32)) {
        let (x, y, z) = ambush;
        let (rx, ry, rz, _) = ctx.position();
        self.ambush_target = Some((rx, ry, rz));
        let mut rng = rand::rng();
        for entry in RUUL_AMBUSHERS {
            let angle = rng.random_range(0.0..std::f32::consts::TAU);
            let radius: f32 = rng.random_range(0.0..7.0_f32);
            let at = (x + radius * angle.cos(), y + radius * angle.sin(), z, 0.0);
            ctx.summon_at(entry, at, TempSpawn::dead(), None, None);
        }
    }
}

impl CreatureScript for RuulSnowhoofAi {
    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: `DoSpawnAmbush` — `ambusher->SetWalk(false)` +
        // `MovePoint(0, m_creature->GetPositionX/Y/Z())`.
        if RUUL_AMBUSHERS.contains(&entry)
            && let Some((x, y, z)) = self.ambush_target
        {
            ctx.set_creature_walk(summon, false);
            ctx.move_creature_to(summon, x, y, z);
        }
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — the bear shape sits back on every reset.
        // upstream: `DoCastSpellIfCan(m_creature, SPELL_RUUL_SHAPECHANGE, TRIGGERED_OLD_TRIGGERED)` —
        // triggered, as upstream means it: UPSTREAM_BUGS.md (Script casts hand a `TriggerCastFlags`
        // value to `DoCastSpellIfCan`'s `CastFlags`).
        ctx.cast_triggered_at_self(SPELL_RUUL_SHAPECHANGE);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_ruul_snowhoof (the IMMUNE_TO_PLAYER temp toggle is
        // not modelled; he is attackable while escorting either way).
        if quest != QUEST_FREEDOM_TO_RUUL {
            return;
        }
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(
            FACTION_ESCORT_H_NEUTRAL_PASSIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            14 => self.spawn_ambush(ctx, RUUL_AMBUSH_COORDS[0]),
            31 => self.spawn_ambush(ctx, RUUL_AMBUSH_COORDS[1]),
            32 => {
                // upstream: `SetImmuneToNPC(true)`, the bear shape off, `SetFacingToObject(player)`
                // + the quest credit.
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
                ctx.remove_aura(SPELL_RUUL_SHAPECHANGE);
                if let Some(player) = ctx.escort_player() {
                    let me = ctx.me();
                    ctx.set_creature_facing_to(me, player);
                    ctx.complete_quest_event(player, QUEST_FREEDOM_TO_RUUL);
                }
            }
            33 => {
                // upstream: `SAY_RUUL_COMPLETE` + `SetFacingToObject(player)`, a bow, and
                // `SetWalk(false)` for the run off.
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_RUUL_COMPLETE, Some(player));
                    let me = ctx.me();
                    ctx.set_creature_facing_to(me, player);
                }
                ctx.emote(EMOTE_ONESHOT_BOW);
                ctx.set_walk(false);
            }
            34 => {
                let me = ctx.me();
                ctx.cast(me, SPELL_RUUL_SHAPECHANGE);
            }
            36 => {
                // upstream: `SetImmuneToNPC(false)` + `SetWalk(true)` + `ForcedDespawn()`.
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
                ctx.set_walk(true);
                ctx.despawn();
            }
            _ => {}
        }
    }
}

// ───────────────────────────── npc_torek ─────────────────────────────

/// Torek's Assault. upstream: the quest constant (misspelled there).
const QUEST_TOREK_ASSAULT: u32 = 6544;
/// upstream: the `SAY_*` `script_texts`.
const SAY_TOREK_READY: i32 = -1_000_106;
const SAY_TOREK_MOVE: i32 = -1_000_107;
const SAY_TOREK_PREPARE: i32 = -1_000_108;
const SAY_TOREK_WIN: i32 = -1_000_109;
const SAY_TOREK_END: i32 = -1_000_110;
/// upstream: `SPELL_REND` / `SPELL_THUNDERCLAP`.
const SPELL_REND: u32 = 11_977;
const SPELL_THUNDERCLAP: u32 = 8078;
/// upstream: the Silverwing defenders at the outpost.
const TOREK_DEFENDERS: [(u32, f32, f32, f32, f32); 3] = [
    (12_860, 1776.73, -2049.06, 109.83, 1.54), // Duriel
    (12_896, 1774.64, -2049.41, 109.83, 1.40), // Silverwing Sentinel
    (12_897, 1778.73, -2049.50, 109.83, 1.67), // Silverwing Warrior
];
/// upstream: `TEMPSPAWN_TIMED_OOC_DESPAWN, 25000`.
const TOREK_DEFENDER_DESPAWN_MS: u32 = 25_000;

/// upstream: `npc_torekAI` — a fighting escort to Silverwing Outpost; the defenders
/// engage him on arrival.
pub struct TorekAi {
    /// upstream: `m_uiRend_Timer` / `m_uiThunderclap_Timer`.
    rend_ms: u32,
    thunderclap_ms: u32,
}

impl Default for TorekAi {
    fn default() -> Self {
        // upstream: Reset.
        Self {
            rend_ms: 5000,
            thunderclap_ms: 8000,
        }
    }
}

impl CreatureScript for TorekAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = Self::default();
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_torek (his raider companions are a known upstream TODO).
        if quest != QUEST_TOREK_ASSAULT {
            return;
        }
        ctx.script_text(SAY_TOREK_READY, Some(player));
        // upstream: `Start(true, pPlayer, pQuest)` — Torek runs.
        ctx.start_escort_with(Some(player), quest, 0, EscortStart::RUN);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        let Some(player) = ctx.escort_player() else {
            return;
        };
        match point_id {
            2 => ctx.script_text(SAY_TOREK_MOVE, Some(player)),
            9 => ctx.script_text(SAY_TOREK_PREPARE, Some(player)),
            20 => {
                let me = ctx.me();
                for (entry, x, y, z, o) in TOREK_DEFENDERS {
                    ctx.summon_at(
                        entry,
                        (x, y, z, o),
                        TempSpawn::timed_ooc(TOREK_DEFENDER_DESPAWN_MS),
                        Some(me),
                        None,
                    );
                }
            }
            21 => {
                ctx.script_text(SAY_TOREK_WIN, Some(player));
                ctx.complete_quest_event(player, QUEST_TOREK_ASSAULT);
            }
            22 => ctx.script_text(SAY_TOREK_END, Some(player)),
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateEscortAI — Rend on the victim, Thunderclap on himself.
        let Some(victim) = ctx.victim() else {
            return;
        };
        if self.rend_ms < diff {
            ctx.cast(victim, SPELL_REND);
            self.rend_ms = 20_000;
        } else {
            self.rend_ms -= diff;
        }
        if self.thunderclap_ms < diff {
            let me = ctx.me();
            ctx.cast(me, SPELL_THUNDERCLAP);
            self.thunderclap_ms = 30_000;
        } else {
            self.thunderclap_ms -= diff;
        }
    }
}

// ───────────────────────────── npc_feero_ironhand ─────────────────────────────

/// Supplies to Auberdine. upstream: `QUEST_SUPPLIES_TO_AUBERDINE`.
const QUEST_SUPPLIES_TO_AUBERDINE: u32 = 976;
/// upstream: the `SAY_*` `script_texts`.
const SAY_FEERO_QUEST_START: i32 = -1_000_771;
const SAY_FIRST_AMBUSH_START: i32 = -1_000_772;
const SAY_FIRST_AMBUSH_END: i32 = -1_000_773;
const SAY_SECOND_AMBUSH_START: i32 = -1_000_774;
const SAY_SCOUT_SECOND_AMBUSH: i32 = -1_000_775;
const SAY_SECOND_AMBUSH_END: i32 = -1_000_776;
const SAY_FINAL_AMBUSH_START: i32 = -1_000_777;
const SAY_BALIZAR_FINAL_AMBUSH: i32 = -1_000_778;
const SAY_FINAL_AMBUSH_ATTACK: i32 = -1_000_779;
const SAY_FEERO_QUEST_END: i32 = -1_000_780;
/// upstream: the ambusher entries.
const NPC_DARK_STRAND_ASSASSIN: u32 = 3879;
const NPC_FORSAKEN_SCOUT: u32 = 3893;
const NPC_ALIGAR_THE_TORMENTOR: u32 = 3898;
const NPC_BALIZAR_THE_UMBRAGE: u32 = 3899;
const NPC_CAEDAKAR_THE_VICIOUS: u32 = 3900;
/// upstream: `aSummonPositions` (distance, base absolute angle).
const FEERO_WAVE_DIST: f32 = 30.0;
const FEERO_WAVE_ONE_ANGLE: f32 = 1.25;
const FEERO_WAVE_TWO_ANGLE: f32 = 0.95;
/// upstream: `aEliteSummonPositions`.
const FEERO_ELITES: [(u32, f32, f32, f32, f32); 3] = [
    (NPC_BALIZAR_THE_UMBRAGE, 4243.12, 108.22, 38.12, 3.62),
    (NPC_ALIGAR_THE_TORMENTOR, 4240.95, 114.04, 38.35, 3.56),
    (NPC_CAEDAKAR_THE_VICIOUS, 4235.78, 118.09, 38.08, 4.12),
];
/// upstream: `TEMPSPAWN_TIMED_OOC_DESPAWN, 20000`.
const FEERO_AMBUSH_DESPAWN_MS: u32 = 20_000;

/// upstream: `npc_feero_ironhandAI` — a fighting escort through three scripted ambushes.
/// The `AttackedBy` first-strike yell rides the aggro hook (Balizar opening on him).
#[derive(Default)]
pub struct FeeroIronhandAi {
    /// Live ambushers. upstream: `m_uiCreaturesCount`.
    creatures_alive: u8,
    /// Balizar's opener already answered. upstream: `m_bIsAttacked`.
    attacked: bool,
}

impl FeeroIronhandAi {
    /// upstream: `DoSpawnMob` — a summon `dist` yards out at an absolute angle.
    fn spawn_at_angle(ctx: &mut ScriptCtx<'_>, entry: u32, angle: f32) {
        let (x, y, z, _) = ctx.position();
        let me = ctx.me();
        let at = (
            x + FEERO_WAVE_DIST * angle.cos(),
            y + FEERO_WAVE_DIST * angle.sin(),
            z,
            0.0,
        );
        ctx.summon_at(
            entry,
            at,
            TempSpawn::timed_ooc(FEERO_AMBUSH_DESPAWN_MS),
            Some(me),
            None,
        );
    }
}

impl CreatureScript for FeeroIronhandAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — only between escorts.
        if !ctx.is_escorting() {
            self.creatures_alive = 0;
            self.attacked = false;
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: AttackedBy — the yell when Balizar opens on him, once.
        if !self.attacked && ctx.unit_entry(who) == NPC_BALIZAR_THE_UMBRAGE {
            ctx.script_text(SAY_FINAL_AMBUSH_ATTACK, None);
            self.attacked = true;
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_feero_ironhand.
        if quest != QUEST_SUPPLIES_TO_AUBERDINE {
            return;
        }
        ctx.script_text(SAY_FEERO_QUEST_START, Some(player));
        // upstream: `Start(true, pPlayer, pQuest, true)` — runs, instant respawn.
        ctx.start_escort_with(Some(player), quest, 0, EscortStart::RUN_INSTANT_RESPAWN);
        ctx.set_faction_temporary(
            FACTION_ESCORT_A_NEUTRAL_PASSIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached — the three ambushes and the hand-off.
        match point_id {
            15 => {
                ctx.script_text(SAY_FIRST_AMBUSH_START, None);
                for i in 0..4_u8 {
                    let angle = FEERO_WAVE_ONE_ANGLE - std::f32::consts::FRAC_PI_4 * f32::from(i);
                    Self::spawn_at_angle(ctx, NPC_DARK_STRAND_ASSASSIN, angle);
                }
            }
            21 => {
                ctx.script_text(SAY_SECOND_AMBUSH_START, None);
                for i in 0..3_u8 {
                    let angle = FEERO_WAVE_TWO_ANGLE - std::f32::consts::FRAC_PI_3 * f32::from(i);
                    Self::spawn_at_angle(ctx, NPC_FORSAKEN_SCOUT, angle);
                }
            }
            30 => {
                ctx.script_text(SAY_FINAL_AMBUSH_START, None);
                let me = ctx.me();
                for (entry, x, y, z, o) in FEERO_ELITES {
                    ctx.summon_at(
                        entry,
                        (x, y, z, o),
                        TempSpawn::timed_ooc(FEERO_AMBUSH_DESPAWN_MS),
                        Some(me),
                        None,
                    );
                }
            }
            31 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_SUPPLIES_TO_AUBERDINE);
                }
            }
            _ => {}
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: JustSummoned — one scout calls the ambush, Balizar gloats.
        if entry == NPC_FORSAKEN_SCOUT {
            if self.creatures_alive == 1 {
                let me = ctx.me();
                ctx.creature_text(summon, SAY_SCOUT_SECOND_AMBUSH, Some(me));
            }
        } else if entry == NPC_BALIZAR_THE_UMBRAGE {
            ctx.creature_text(summon, SAY_BALIZAR_FINAL_AMBUSH, None);
        }
        self.creatures_alive += 1;
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // upstream: SummonedCreatureJustDied — the last one down ends the wave.
        self.creatures_alive = self.creatures_alive.saturating_sub(1);
        if self.creatures_alive != 0 {
            return;
        }
        match entry {
            NPC_DARK_STRAND_ASSASSIN => ctx.script_text(SAY_FIRST_AMBUSH_END, None),
            NPC_FORSAKEN_SCOUT => ctx.script_text(SAY_SECOND_AMBUSH_END, None),
            NPC_ALIGAR_THE_TORMENTOR | NPC_BALIZAR_THE_UMBRAGE | NPC_CAEDAKAR_THE_VICIOUS => {
                ctx.script_text(SAY_FEERO_QUEST_END, None);
            }
            _ => {}
        }
    }
}

/// `GO_KARANGS_BANNER` — the player-placed banner (a type-6 trap gameobject) that draws the
/// Enraged Foulwealds during *King of the Foulweald* (quest 6621). upstream: ashenvale.cpp
/// `DestroyKarangsBanner::GO_KARANGS_BANNER`.
const GO_KARANGS_BANNER: u32 = 178_205;
/// The grid radius cmangos searches for banners around the casting Foulweald.
/// upstream: `GetGameObjectListWithEntryInGrid(bannerList, caster, GO_KARANGS_BANNER, 50.f)`.
const BANNER_DESPAWN_RADIUS: f32 = 50.0;

/// Destroy Karang's Banner (spell 20786) — when an Enraged Foulweald finishes the self-cast that
/// CMaNGOS attaches to its banner-aggro, every Karang's Banner around it is force-despawned so the
/// banners stop drawing the pack.
///
/// CMaNGOS additionally clears a custom worldstate (`WORLD_STATE_CUSTOM_FOULWEALD`) and fires an
/// AI-event so its server-driven *respawn loop* stops conjuring fresh Foulwealds. That loop is a
/// CMaNGOS invention: in our 1.12.1 DB the Foulwealds (12921) and Chief Murgut (12918) are plain
/// static `creature` spawns and the banner is a player-placed trap gameobject — there is no
/// worldstate-keyed respawn machinery to clear. Despawning the banner(s), which is the only
/// player-visible effect, is therefore the whole of the faithful behaviour here.
///
/// upstream: classic/src/game/AI/ScriptDevAI/scripts/kalimdor/ashenvale.cpp [`DestroyKarangsBanner`]
/// (`OnSuccessfulFinish`).
pub struct DestroyKarangsBanner;

impl SpellScript for DestroyKarangsBanner {
    fn on_successful_finish(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: the spell is a self-cast (implicit target TARGET_SELF), so the script context's
        // `me` — the spell's unit target — IS the casting Foulweald, the origin cmangos centres its
        // banner search on. "Tested on Classic, spell should despawn ALL Gameobjects": drain every
        // banner in range, not just the nearest. `despawn_nearest_gameobject` removes the object
        // from the live map synchronously, so the next pass finds the next-nearest until none remain.
        while ctx.despawn_nearest_gameobject(GO_KARANGS_BANNER, BANNER_DESPAWN_RADIUS) {}
    }
}

#[cfg(test)]
mod tests {
    use super::{BANNER_DESPAWN_RADIUS, GO_KARANGS_BANNER};

    #[test]
    fn destroy_karangs_banner_targets_the_player_placed_banner() {
        // The despawn must key off Karang's Banner (the quest GO), within cmangos' 50yd grid search.
        // upstream: ashenvale.cpp `GO_KARANGS_BANNER` / the 50f `GetGameObjectListWithEntryInGrid`.
        assert_eq!(GO_KARANGS_BANNER, 178_205);
        assert!((BANNER_DESPAWN_RADIUS - 50.0).abs() < f32::EPSILON);
    }
}

#[cfg(test)]
mod ruul_tests {
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::world::TempSpawn;
    use world_core::world::testkit::ScriptHarness;

    use super::{RUUL_AMBUSHERS, RuulSnowhoofAi};

    /// Ruul Snowhoof.
    const NPC_RUUL: u32 = 12_818;

    /// The Thistlefur ambushers stand until killed and run in to where Ruul stood when they
    /// sprang, rather than appearing already locked onto him. upstream: `ashenvale.cpp`
    /// `npc_ruul_snowhoofAI::DoSpawnAmbush` — `SummonCreature(…, TEMPSPAWN_DEAD_DESPAWN, 60000)`,
    /// `SetWalk(false)`, `MovePoint(0, Ruul's position)`.
    #[tokio::test]
    async fn the_ambushers_run_in_to_ruul() {
        // Arrange
        let mut map = ScriptHarness::new();
        let ruul = map.spawn_scripted(NPC_RUUL, Box::<RuulSnowhoofAi>::default(), |_| {});

        // Act — the first ambush springs; one of the ambushers lands.
        map.dispatch(ruul, |script, ctx| script.waypoint_reached(ctx, 14));
        let requests = map.summon_requests();
        let ambusher = map.spawn_creature(RUUL_AMBUSHERS[0], |_| {});
        map.dispatch(ruul, |script, ctx| {
            script.on_summoned(ctx, ambusher, RUUL_AMBUSHERS[0]);
        });

        // Assert
        assert_eq!(requests.len(), 3);
        assert!(
            requests
                .iter()
                .all(|r| r.attack.is_none() && r.spawn == TempSpawn::dead()),
            "{requests:?}"
        );
        assert_eq!(map.motion_kind(ambusher), Some(GeneratorKind::Point));
    }
}

#[cfg(test)]
mod muglash_tests {
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::world::TempSpawn;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        MuglashAi, NOTIFY_BRAZIER_LIT, NPC_MUGLASH, NPC_VORSHA, NPC_WRATH_RAZORTAIL,
        WAVE_DESPAWN_MS, WAVE_ONE,
    };

    /// The lit brazier's first wave rises out of the lake running, as active objects that do not
    /// lock onto Muglash: each summon swims its own path 1 ignoring the navmesh. upstream:
    /// `ashenvale.cpp` `npc_muglashAI::DoEvent` case 2 — `SummonCreature(…,
    /// TEMPSPAWN_TIMED_OOC_DESPAWN, 60000, true, true)` — and `JustSummoned` —
    /// `SetIgnoreMMAP(true)` + `MovePath(1)`.
    #[tokio::test]
    async fn the_nagas_swim_their_own_path_out_of_the_water() {
        // Arrange — Muglash at the brazier, a naga path 1 in the store.
        let mut map = ScriptHarness::new();
        map.add_movement_path(
            NPC_WRATH_RAZORTAIL,
            1,
            &[(1, 3_620.0, 1_165.0, -3.0), (2, 3_610.0, 1_160.0, 0.5)],
        );
        let muglash = map.spawn_scripted(NPC_MUGLASH, Box::<MuglashAi>::default(), |_| {});

        // Act — the brazier is lit; the wave comes two seconds later.
        map.dispatch(muglash, |script, ctx| {
            script.on_notify(ctx, muglash, NOTIFY_BRAZIER_LIT);
        });
        map.update(muglash, 2_000);

        // Assert — summoned running, not charging Muglash.
        let requests = map.summon_requests();
        assert_eq!(requests.len(), WAVE_ONE.len());
        for request in &requests {
            assert_eq!(request.attack, None, "{request:?}");
            assert_eq!(request.spawn, TempSpawn::timed_ooc(WAVE_DESPAWN_MS));
            assert!(map.summon_runs(request.guid));
        }

        // Act — a naga lands.
        let naga = map.spawn_creature(NPC_WRATH_RAZORTAIL, |_| {});
        map.dispatch(muglash, |script, ctx| {
            script.on_summoned(ctx, naga, NPC_WRATH_RAZORTAIL);
        });

        // Assert — it swims its path, off the navmesh.
        assert!(map.ignores_mmap(naga));
        assert_eq!(map.motion_kind(naga), Some(GeneratorKind::Waypoint));
    }

    /// Vorsha arrives walking. upstream: `SummonCreature(NPC_VORSHA, …, 60000, true, false)`.
    #[tokio::test]
    async fn vorsha_arrives_walking() {
        // Arrange — the second wave is down to its last naga.
        let mut map = ScriptHarness::new();
        let muglash = map.spawn_scripted(NPC_MUGLASH, Box::<MuglashAi>::default(), |_| {});
        let last = map.spawn_creature(super::NPC_WRATH_MYRMIDON, |_| {});
        map.dispatch(muglash, |script, ctx| {
            script.on_summoned(ctx, last, super::NPC_WRATH_MYRMIDON);
        });

        // Act
        map.dispatch(muglash, |script, ctx| {
            script.on_summon_died(ctx, last, super::NPC_WRATH_MYRMIDON);
        });

        // Assert
        let vorsha = map
            .summon_requests()
            .into_iter()
            .find(|r| r.entry == NPC_VORSHA)
            .expect("Vorsha is summoned");
        assert_eq!(vorsha.attack, None);
        assert!(!map.summon_runs(vorsha.guid));
    }

    /// Muglash swims the lake leg of his escort off the navmesh. upstream: `WaypointReached` —
    /// point 10 `SetIgnoreMMAP(true)`, point 12 `SetIgnoreMMAP(false)`.
    #[tokio::test]
    async fn muglash_swims_the_lake_off_the_navmesh() {
        // Arrange
        let mut map = ScriptHarness::new();
        let muglash = map.spawn_scripted(NPC_MUGLASH, Box::<MuglashAi>::default(), |_| {});

        // Act / Assert
        map.dispatch(muglash, |script, ctx| script.waypoint_reached(ctx, 10));
        assert!(map.ignores_mmap(muglash));
        map.dispatch(muglash, |script, ctx| script.waypoint_reached(ctx, 12));
        assert!(!map.ignores_mmap(muglash));
    }
}
