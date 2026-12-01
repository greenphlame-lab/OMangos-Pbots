//! Arathi Highlands escorts: Professor Phizzlethorpe (the Sunken Treasure dig) and
//! Kinelory (Hints of a New Plague's Witherbark infiltration).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/arathi_highlands.cpp`
//! [`npc_professor_phizzlethorpeAI`], [`npc_kineloryAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, GoUseScript, SpellScript};
use world_core::world::{EscortStart, EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

// ───────────────────────────── npc_professor_phizzlethorpe ─────────────────────────────

/// Sunken Treasure. upstream: `QUEST_SUNKEN_TREASURE`.
const QUEST_SUNKEN_TREASURE: u32 = 665;
/// The naga that surge from the dig. upstream: `ENTRY_VENGEFUL_SURGE`.
const ENTRY_VENGEFUL_SURGE: u32 = 2776;
/// `FACTION_BOOTY_BAY`. upstream: the quest-accept temp faction.
const FACTION_BOOTY_BAY: u32 = 120;
/// upstream: the `SAY_*` / `EMOTE_*` `script_texts`.
const SAY_PHIZZLE_PROGRESS_1: i32 = -1_000_264;
const SAY_PHIZZLE_PROGRESS_2: i32 = -1_000_265;
const SAY_PHIZZLE_PROGRESS_3: i32 = -1_000_266;
const EMOTE_PHIZZLE_PROGRESS_4: i32 = -1_000_267;
const SAY_PHIZZLE_AGGRO: i32 = -1_000_268;
const SAY_PHIZZLE_PROGRESS_5: i32 = -1_000_269;
const SAY_PHIZZLE_PROGRESS_6: i32 = -1_000_270;
const SAY_PHIZZLE_PROGRESS_7: i32 = -1_000_271;
const EMOTE_PHIZZLE_PROGRESS_8: i32 = -1_000_272;
const SAY_PHIZZLE_PROGRESS_9: i32 = -1_000_273;
/// upstream: `TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN, 600000`.
const SURGE_DESPAWN_MS: u32 = 600_000;
/// The two Vengeful Surges at the dig. upstream: the `WaypointReached(10)` summons.
const SURGE_SPAWNS: [(f32, f32, f32, f32); 2] = [
    (-2056.41, -2144.01, 20.59, 5.70),
    (-2050.17, -2140.02, 19.54, 5.17),
];

/// upstream: `npc_professor_phizzlethorpeAI` — escort the professor to the dig and back;
/// two naga surge up mid-event.
pub struct PhizzlethorpeAi;

impl CreatureScript for PhizzlethorpeAi {
    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_PHIZZLE_AGGRO, None);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_professor_phizzlethorpe.
        if quest != QUEST_SUNKEN_TREASURE {
            return;
        }
        ctx.script_text(SAY_PHIZZLE_PROGRESS_1, Some(player));
        // upstream: `Start(false, pPlayer, pQuest, true)` — instant respawn.
        ctx.start_escort_with(Some(player), quest, 0, EscortStart::WALK_INSTANT_RESPAWN);
        ctx.set_faction_temporary(FACTION_BOOTY_BAY, TEMPFACTION_RESTORE_RESPAWN);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        let player = ctx.escort_player();
        match point_id {
            5 => {
                if let Some(p) = player {
                    ctx.script_text(SAY_PHIZZLE_PROGRESS_2, Some(p));
                }
            }
            6 => {
                if let Some(p) = player {
                    ctx.script_text(SAY_PHIZZLE_PROGRESS_3, Some(p));
                }
            }
            9 => ctx.script_text(EMOTE_PHIZZLE_PROGRESS_4, None),
            10 => {
                let me = ctx.me();
                for &(x, y, z, o) in &SURGE_SPAWNS {
                    ctx.summon_at(
                        ENTRY_VENGEFUL_SURGE,
                        (x, y, z, o),
                        TempSpawn::timed_ooc_or_corpse(SURGE_DESPAWN_MS),
                        Some(me),
                        None,
                    );
                }
            }
            11 => {
                if let Some(p) = player {
                    ctx.script_text(SAY_PHIZZLE_PROGRESS_5, Some(p));
                }
            }
            12 => {
                if let Some(p) = player {
                    ctx.script_text(SAY_PHIZZLE_PROGRESS_6, Some(p));
                }
                ctx.set_escort_run(true);
            }
            20 => {
                if let Some(p) = player {
                    ctx.script_text(SAY_PHIZZLE_PROGRESS_7, Some(p));
                }
            }
            21 => {
                ctx.script_text(EMOTE_PHIZZLE_PROGRESS_8, None);
                if let Some(p) = player {
                    ctx.script_text(SAY_PHIZZLE_PROGRESS_9, Some(p));
                    ctx.complete_quest_event(p, QUEST_SUNKEN_TREASURE);
                }
            }
            _ => {}
        }
    }
}

// ───────────────────────────── npc_kinelory ─────────────────────────────

/// Hints of a New Plague. upstream: `QUEST_HINTS_NEW_PLAGUE`.
const QUEST_HINTS_NEW_PLAGUE: u32 = 660;
/// Apothecary Jorell (an attacker) and Quae (the quest ender). upstream: `NPC_JORELL`/`NPC_QUAE`.
const NPC_JORELL: u32 = 2733;
const NPC_QUAE: u32 = 2712;
/// upstream: the `SAY_*` / `EMOTE_*` `script_texts`.
const SAY_KINELORY_START: i32 = -1_000_948;
const SAY_KINELORY_REACH_BOTTOM: i32 = -1_000_949;
const SAY_KINELORY_AGGRO: i32 = -1_000_950;
const SAY_KINELORY_AGGRO_JORELL: i32 = -1_000_951;
const SAY_KINELORY_WATCH_BACK: i32 = -1_000_952;
const EMOTE_KINELORY_BELONGINGS: i32 = -1_000_953;
const SAY_KINELORY_DATA_FOUND: i32 = -1_000_954;
const SAY_KINELORY_ESCAPE: i32 = -1_000_955;
const SAY_KINELORY_FINISH: i32 = -1_000_956;
const EMOTE_KINELORY_HAND_PACK: i32 = -1_000_957;
/// `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
/// How near Quae takes the pack. upstream: the `GetClosestCreatureWithEntry(10.0f)`.
const QUAE_REACH: f32 = 10.0;

/// upstream: `npc_kineloryAI` — the gnome infiltrator escorted out of the Witherbark
/// warren; Apothecary Jorell hunts her, and she hands her pack to Quae at the end.
pub struct KineloryAi;

impl CreatureScript for KineloryAi {
    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — a special line if Jorell himself attacks, else a 1-in-10 line.
        if ctx.unit_entry(who) == NPC_JORELL {
            ctx.creature_text(who, SAY_KINELORY_AGGRO_JORELL, Some(ctx.me()));
        } else if rand::rng().random_range(0..10) == 0 {
            ctx.script_text(SAY_KINELORY_AGGRO, None);
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: the AI_EVENT_START_ESCORT path (drops the NPC immunity, starts).
        if quest != QUEST_HINTS_NEW_PLAGUE {
            return;
        }
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
        ctx.script_text(SAY_KINELORY_START, None);
        // upstream: `Start(false, pInvoker, quest, true)` — instant respawn.
        ctx.start_escort_with(Some(player), quest, 0, EscortStart::WALK_INSTANT_RESPAWN);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            10 => ctx.script_text(SAY_KINELORY_REACH_BOTTOM, None),
            17 => {
                ctx.script_text(SAY_KINELORY_WATCH_BACK, None);
                ctx.script_text(EMOTE_KINELORY_BELONGINGS, None);
            }
            18 => ctx.script_text(SAY_KINELORY_DATA_FOUND, None),
            19 => {
                ctx.script_text(SAY_KINELORY_ESCAPE, None);
                // upstream: `if (Player* pPlayer = GetPlayerForEscort())
                // m_creature->SetFacingToObject(pPlayer)` — she turns to the escort before running.
                if let Some(player) = ctx.escort_player() {
                    ctx.face_object(player);
                }
                ctx.set_escort_run(true);
            }
            34 => {
                ctx.script_text(SAY_KINELORY_FINISH, None);
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
                // Kinelory emotes the hand-off toward Quae. upstream:
                // DoScriptText(EMOTE_HAND_PACK, m_creature, pQuae).
                // `m_creature->SetFacingToObject(pQuae)` turns her to Quae as she hands it over.
                if let Some(quae) = ctx.nearest_creature(NPC_QUAE, QUAE_REACH) {
                    ctx.script_text(EMOTE_KINELORY_HAND_PACK, Some(quae));
                    ctx.face_object(quae);
                }
            }
            35 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_HINTS_NEW_PLAGUE);
                }
            }
            _ => {}
        }
    }
}

// ───────────────────────────── npc_shakes_o_breen ─────────────────────────────

/// Death From Below. upstream: `QUEST_DEATH_FROM_BELOW`.
const QUEST_DEATH_FROM_BELOW: u32 = 667;
/// The naga ambushers Breen lures up. upstream: `NPC_DAGGERSPINE_RAIDER` / `_SORCERESS`.
const NPC_DAGGERSPINE_RAIDER: u32 = 2595;
const NPC_DAGGERSPINE_SORCERESS: u32 = 2596;
/// The naga despawn after a minute if uncleared. upstream:
/// `TEMPSUMMON_TIMED_OR_DEAD_DESPAWN, MINUTE*IN_MILLISECONDS`.
const NAGA_DESPAWN_MS: u32 = 60_000;
/// Breen's spawn yells (vmangos `BREEN_YELL_1` 6372 / `NAGA_YELL_1` 854 / `BREEN_SAY_2` 863). These
/// `broadcast_text` ids are absent from the 1.12 DB this port loads, so the lines are silent — a
/// data-block on the *text*, not the event.
const BREEN_YELL_1: u32 = 6372;
const NAGA_YELL_1: u32 = 854;
const BREEN_SAY_2: u32 = 863;
/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: SharedDefines.h.
const UNIT_NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;

/// A world spawn point: `(x, y, z, orientation)`.
type Spawn = (f32, f32, f32, f32);

/// The three naga spawn points and the shared chokepoint they rush. upstream: `m_afNagaCoord` — rows
/// 0–2 are the spawn slots, row 3 is the chokepoint by Breen.
const NAGA_SPAWNS: [Spawn; 3] = [
    (-2154.049, -1969.738, 15.371, 5.54),
    (-2157.606, -1972.53, 15.552, 5.54),
    (-2157.533, -1968.904, 15.41, 5.54),
];
const NAGA_CHOKEPOINT: (f32, f32, f32) = (-2109.839, -2017.029, 6.008);
/// The chokepoint move's point id; arrival there seats the mutual aggro. upstream: `MovePoint(0, …)`.
const POINT_CHOKEPOINT: u32 = 0;
/// Each summon adds (and draws) this much threat with Breen on arrival. upstream: the `AddThreat`
/// pair of `10.0f`.
const NAGA_THREAT: f32 = 10.0;
/// Cadence of the wave clock. upstream: `m_uiEventTimer = 20000` / the `1000` final-wave re-poll.
const WAVE_INTERVAL_MS: u32 = 20_000;
const WAVE_RECHECK_MS: u32 = 1_000;
/// Cadence of the player-leash check. upstream: `m_uiPlayerCheckTimer = 3000`.
const PLAYER_CHECK_MS: u32 = 3_000;
/// The escort fails if the player strays past this. upstream: `IsInRange(…, 0.0f, 150.0f)`.
const PLAYER_FAIL_RANGE: f32 = 150.0;
/// The final wave id. upstream: `m_uiWaveId == 3` is the last summon wave.
const FINAL_WAVE: u8 = 3;

/// upstream: vmangos `npc_shakes_o_breenAI`
/// (`src/scripts/eastern_kingdoms/arathi_highlands/arathi_highlands.cpp`; cmangos inert/missing) —
/// "Death From Below". Accepting the quest starts a *paused* escort (Breen never walks — the pause
/// keeps the escort runtime's quest-fail/credit plumbing without movement) and a wave clock: three
/// 20 s waves of Daggerspine naga rush a chokepoint and turn on Breen. The event succeeds once the
/// final wave is cleared, and fails if the player wanders more than 150 yd away.
#[derive(Default)]
pub struct ShakesOBreenAi {
    /// Which wave has been summoned (0 before the first). upstream: `m_uiWaveId`.
    wave: u8,
    /// How many summoned naga are still alive. upstream: `m_uiNagaAlive`.
    naga_alive: u32,
    /// Time left before the next wave / re-poll. upstream: `m_uiEventTimer`.
    event_timer: u32,
    /// Time left before the next player-range check. upstream: `m_uiPlayerCheckTimer`.
    player_check_timer: u32,
}

impl ShakesOBreenAi {
    /// Summon one wave of naga. upstream: `DoWaveSummon`.
    fn summon_wave(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.wave += 1;

        if self.wave == FINAL_WAVE {
            ctx.broadcast_text(BREEN_SAY_2, None);
        }

        // Waves 1 and 3 add a sorceress; wave 2 is two raiders. upstream: the `switch (m_uiWaveId)`.
        let entries: &[(u32, Spawn)] = match self.wave {
            2 => &[
                (NPC_DAGGERSPINE_RAIDER, NAGA_SPAWNS[0]),
                (NPC_DAGGERSPINE_RAIDER, NAGA_SPAWNS[1]),
            ],
            _ => &[
                (NPC_DAGGERSPINE_RAIDER, NAGA_SPAWNS[0]),
                (NPC_DAGGERSPINE_RAIDER, NAGA_SPAWNS[1]),
                (NPC_DAGGERSPINE_SORCERESS, NAGA_SPAWNS[2]),
            ],
        };
        for &(entry, spawn) in entries {
            ctx.summon_at(
                entry,
                spawn,
                TempSpawn::timed_ooc_or_corpse(NAGA_DESPAWN_MS),
                None,
                None,
            );
        }
    }

    /// Finish the event, paying the quest credit on success or destroying Breen on failure. upstream:
    /// `FinishEvent`.
    fn finish(&mut self, ctx: &mut ScriptCtx<'_>, success: bool) {
        if success {
            if let Some(player) = ctx.escort_player() {
                ctx.complete_quest_event(player, QUEST_DEATH_FROM_BELOW);
            }
            ctx.end_escort();
            ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
            *self = Self::default();
        } else {
            // upstream: `DisappearAndDie()` — Breen vanishes; he returns on his respawn timer.
            ctx.despawn();
        }
    }
}

impl CreatureScript for ShakesOBreenAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.event_timer = WAVE_INTERVAL_MS;
        if !ctx.is_escorting() {
            self.wave = 0;
            self.naga_alive = 0;
            ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
        }
        self.player_check_timer = PLAYER_CHECK_MS;
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        if quest != QUEST_DEATH_FROM_BELOW {
            return;
        }
        // upstream: yell, start a paused escort bound to the player, and drop the questgiver flag.
        ctx.broadcast_text(BREEN_YELL_1, None);
        ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, false);
        self.wave = 0;
        self.naga_alive = 0;
        self.event_timer = WAVE_INTERVAL_MS;
        ctx.start_escort(Some(player), QUEST_DEATH_FROM_BELOW);
        ctx.set_escort_paused(true);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // upstream: the first naga of wave 1 barks; then each summon rushes the chokepoint.
        if self.wave == 1 && self.naga_alive == 0 {
            ctx.broadcast_text_by(summon, NAGA_YELL_1, None);
        }
        self.naga_alive += 1;
        let (x, y, z) = NAGA_CHOKEPOINT;
        ctx.move_summon_to(summon, x, y, z, POINT_CHOKEPOINT);
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point: u32,
    ) {
        // upstream: on reaching the chokepoint, Breen and the naga seat mutual threat so they engage.
        if point == POINT_CHOKEPOINT {
            let breen = ctx.me();
            ctx.add_threat(summon, NAGA_THREAT);
            ctx.add_threat_from(summon, breen, NAGA_THREAT);
        }
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        self.naga_alive = self.naga_alive.saturating_sub(1);
    }

    fn on_summon_despawn(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // A timed naga that despawns alive still leaves the field, freeing the success check.
        self.naga_alive = self.naga_alive.saturating_sub(1);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if !ctx.is_escorting() {
            return;
        }

        // upstream: fail the event if the bound player strays too far.
        if self.player_check_timer < diff {
            match ctx.escort_player() {
                Some(player) if ctx.within_dist(player, PLAYER_FAIL_RANGE) => {
                    self.player_check_timer = PLAYER_CHECK_MS;
                }
                _ => {
                    self.finish(ctx, false);
                    return;
                }
            }
        } else {
            self.player_check_timer -= diff;
        }

        if self.event_timer < diff {
            if self.wave < FINAL_WAVE {
                self.summon_wave(ctx);
                self.event_timer = WAVE_INTERVAL_MS;
            } else if self.naga_alive > 0 {
                // upstream: keep polling until the final wave is cleared.
                self.event_timer = WAVE_RECHECK_MS;
            } else {
                self.finish(ctx, true);
            }
        } else {
            self.event_timer -= diff;
        }
    }
}

// ───────────────────── go_arathi_cannon_fire / spell_death_from_below_cannon_fire ─────────────────

/// upstream: vmangos `go_arathi_cannon_fireAI::OnUse`
/// (`src/scripts/eastern_kingdoms/arathi_highlands/arathi_highlands.cpp`; cmangos inert/missing) —
/// the Death From Below cannon trap. Its only job is to *consume* the use so the generic trap does
/// nothing on its own; the cannon's `AoE` is delivered by the spell below.
pub struct GoArathiCannonFire;

impl GoUseScript for GoArathiCannonFire {
    fn on_use(&self, _ctx: &mut EventCtx<'_>) -> bool {
        // upstream: `return true` — disable the trap (no default action).
        true
    }
}

/// upstream: vmangos `DeathFromBelowCannonFireScript::OnCheckTarget`
/// (`src/scripts/eastern_kingdoms/arathi_highlands/arathi_highlands.cpp`; cmangos inert/missing) —
/// the cannon's `AoE` excludes players (and their pets/charms): only the naga ambushers are struck.
pub struct DeathFromBelowCannonFire;

impl SpellScript for DeathFromBelowCannonFire {
    fn check_target(&self, ctx: &ScriptCtx<'_>, _caster: ObjectGuid) -> bool {
        // `ctx.me()` is the candidate target. upstream:
        // `!target->IsCharmerOrOwnerPlayerOrPlayerItself()`.
        let candidate = ctx.me();
        !ctx.is_player_controlled(candidate)
    }
}

#[cfg(test)]
mod kinelory_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{KineloryAi, NPC_QUAE, QUEST_HINTS_NEW_PLAGUE};

    /// Kinelory. upstream: creature 2713 (`npc_kinelory`).
    const NPC_KINELORY: u32 = 2713;

    /// The heading from `(x0, y0)` toward `(x1, y1)`, normalised to `[0, 2π)` like a stored facing.
    fn heading(x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
        (y1 - y0).atan2(x1 - x0).rem_euclid(std::f32::consts::TAU)
    }

    fn facing(map: &mut ScriptHarness, who: shared::ObjectGuid) -> f32 {
        map.creature(who)
            .map_or(-1.0, |creature| creature.position.orientation)
            .rem_euclid(std::f32::consts::TAU)
    }

    /// At waypoint 19 Kinelory turns to the player she is escorting before breaking into a run.
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/arathi_highlands.cpp` `npc_kineloryAI::WaypointReached` case 19 —
    /// `if (Player* pPlayer = GetPlayerForEscort()) m_creature->SetFacingToObject(pPlayer);`
    #[tokio::test]
    async fn at_the_escape_point_kinelory_turns_to_her_escort() {
        // Arrange
        let mut map = ScriptHarness::new();
        let player = map.spawn_player_at(0.0, 10.0, 0.0);
        map.add_escort_path(
            NPC_KINELORY,
            0,
            &[(19, 0.0, 0.0, 0.0, 0), (20, 50.0, 0.0, 0.0, 0)],
        );
        let kinelory = map.spawn_scripted(NPC_KINELORY, Box::new(KineloryAi), |creature| {
            creature.position.orientation = 0.0;
        });
        map.dispatch(kinelory, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_HINTS_NEW_PLAGUE);
        });

        // Act
        map.dispatch(kinelory, |script, ctx| script.waypoint_reached(ctx, 19));

        // Assert
        let expected = heading(0.0, 0.0, 0.0, 10.0);
        assert!(
            (facing(&mut map, kinelory) - expected).abs() < 1e-3,
            "Kinelory faces her escort"
        );
    }

    /// At waypoint 34 she turns to Quae as she hands over the pack.
    /// upstream: `WaypointReached` case 34 — `m_creature->SetFacingToObject(pQuae)`.
    #[tokio::test]
    async fn at_the_hand_off_kinelory_turns_to_quae() {
        // Arrange
        let mut map = ScriptHarness::new();
        map.spawn_creature(NPC_QUAE, |creature| {
            creature.position.x = -5.0;
            creature.position.y = 0.0;
        });
        let kinelory = map.spawn_scripted(NPC_KINELORY, Box::new(KineloryAi), |creature| {
            creature.position.orientation = 0.0;
        });

        // Act
        map.dispatch(kinelory, |script, ctx| script.waypoint_reached(ctx, 34));

        // Assert
        let expected = heading(0.0, 0.0, -5.0, 0.0);
        assert!(
            (facing(&mut map, kinelory) - expected).abs() < 1e-3,
            "Kinelory faces Quae"
        );
    }
}
