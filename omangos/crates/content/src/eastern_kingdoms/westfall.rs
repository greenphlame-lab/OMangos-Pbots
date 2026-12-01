//! Westfall escorts. Daphne Stilwell — "The Tome of Valor": escorted home, she takes up her rifle
//! and holds off three waves of Defias raiders before leading on to the prologue. The Defias
//! Traitor — "The Defias Brotherhood": leads the player to the gang's hidden Moonbrook entrance.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/westfall.cpp`
//! [`npc_daphne_stilwellAI`], [`npc_defias_traitorAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{EscortStart, ScriptCtx, TempSpawn};

/// The Tome of Valor. upstream: `QUEST_TOME_VALOR`.
const QUEST_TOME_VALOR: u32 = 1651;
/// Her rifle shot. upstream: `SPELL_SHOOT`.
const SPELL_SHOOT: u32 = 6660;
/// The raiders she fends off. upstream: `NPC_DEFIAS_RAIDER`.
const NPC_DEFIAS_RAIDER: u32 = 6180;
/// upstream: the `YELL_*` / `SAY_*` `script_texts`.
const YELL_DEFIAS_START: i32 = -1_000_412;
const YELL_DAPHNE_START: i32 = -1_000_413;
const SAY_WAVE_DOWN: [i32; 3] = [-1_000_294, -1_000_295, -1_000_414];
/// upstream: `SAY_DS_START`, spoken as the quest is taken.
const SAY_DS_START: i32 = -1_000_293;
const SAY_DS_DOWN_3: i32 = -1_000_296;
const SAY_DS_PROLOGUE: i32 = -1_000_297;
/// The rifle she shoulders (Hunter's Boomstick, item 2511): display + info bytes
/// `[class, subclass, material, inventory_type]`. upstream: `EQUIP_ID_RIFLE` in the ranged slot.
const RIFLE_DISPLAY: u32 = 20_728;
const RIFLE_INFO: [u8; 4] = [2, 3, 1, 26];
const RANGED_SLOT: u8 = 2;
/// `EMOTE_STATE_USESTANDING` (her ready pose) / clear / `EMOTE_ONESHOT_CHEER`. upstream: emote ids.
const EMOTE_STATE_USESTANDING: u32 = 69;
const EMOTE_STATE_NONE: u32 = 0;
const EMOTE_ONESHOT_CHEER: u32 = 4;
/// She fires every two seconds while defending. upstream: `DAPHNE_SHOOT_CD`.
const SHOOT_CD_MS: u32 = 2000;
/// The wave cadence. upstream: the `ResetTimer(1, 50 s)` / first 1 s.
const FIRST_WAVE_MS: u32 = 1000;
const NEXT_WAVE_MS: u32 = 50_000;
const RAIDER_DESPAWN_MS: u32 = 30_000;
/// Raider spawn points / first-leg / second-leg waypoints. upstream: `RaiderCoords[15]`.
const RAIDER_SPAWN: [(f32, f32, f32); 5] = [
    (-11_428.52, 1_612.757, 72.241),
    (-11_422.998, 1_616.106, 74.153),
    (-11_430.354, 1_618.334, 72.632),
    (-11_423.307, 1_621.033, 74.224),
    (-11_427.141, 1_623.22, 73.168),
];
const RAIDER_WP_A: [(f32, f32, f32); 5] = [
    (-11_453.118, 1_554.38, 53.1),
    (-11_449.692, 1_554.672, 53.598),
    (-11_454.533, 1_558.679, 52.497),
    (-11_449.488, 1_557.817, 53.443),
    (-11_452.123, 1_559.8, 52.89),
];
const RAIDER_WP_B: [(f32, f32, f32); 5] = [
    (-11_475.067, 1_534.259, 50.199),
    (-11_470.306, 1_533.835, 50.267),
    (-11_471.954, 1_539.599, 50.273),
    (-11_465.56, 1_534.399, 50.649),
    (-11_467.391, 1_537.989, 50.726),
];
/// The arrival point id signalling a raider finished its second leg. upstream: `MovePoint(5, …)`.
const POINT_ARRIVED: u32 = 5;

/// upstream: `npc_daphne_stilwellAI` — the escort with a wave-defense set piece: at her homestead
/// she arms her rifle and, paused in place, guns down three escalating waves of Defias raiders
/// (3, then 4, then 5) before stowing the gun and leading on to the quest's prologue.
#[derive(Default)]
pub struct DaphneStilwellAi {
    /// The wave just sent (0 = none yet, capped at 3). upstream: `m_wave`.
    wave: u8,
    /// The wave-director countdown (0 = idle). upstream: the custom-action timer.
    wave_ms: u32,
    /// Her shot cadence while defending. upstream: `m_shootTimer`.
    shoot_ms: u32,
    /// Live raiders. upstream: `m_summonedRaidersGUIDs`.
    raiders: Vec<ObjectGuid>,
    /// The first raider's battle cry plays once. upstream: `m_introIsDone`.
    intro_done: bool,
    /// Paused at her post, firing. upstream: the `SetEscortPaused(true)` defend state.
    defending: bool,
}

impl DaphneStilwellAi {
    /// Sends the next escalating wave. upstream: `DoSendWave`.
    fn send_wave(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.wave >= 3 {
            self.wave_ms = 0;
            return;
        }
        self.wave += 1;
        let count = usize::from(self.wave + 2);
        for index in 0..count.min(RAIDER_SPAWN.len()) {
            let Some(&(sx, sy, sz)) = RAIDER_SPAWN.get(index) else {
                continue;
            };
            let raider = ctx.summon_at(
                NPC_DEFIAS_RAIDER,
                (sx, sy, sz, 0.0),
                TempSpawn::timed_ooc(RAIDER_DESPAWN_MS),
                None,
                None,
            );
            if let Some(&(x, y, z)) = RAIDER_WP_A.get(index) {
                #[expect(clippy::cast_possible_truncation, reason = "index < 5")]
                ctx.move_summon_to(raider, x, y, z, index as u32);
            }
            if !self.intro_done {
                ctx.creature_text(raider, YELL_DEFIAS_START, None);
                self.intro_done = true;
            }
        }
        self.wave_ms = if self.wave < 3 { NEXT_WAVE_MS } else { 0 };
    }
}

impl CreatureScript for DaphneStilwellAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        if !ctx.is_escorting() {
            *self = Self::default();
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: `DoScriptText(SAY_DS_START, creature)`, then
        // `daphne->Start(true, player, quest)` — she runs.
        if quest == QUEST_TOME_VALOR {
            ctx.script_text(SAY_DS_START, None);
            ctx.start_escort_with(Some(player), quest, 0, EscortStart::RUN);
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        match point_id {
            4 => {
                // Begin summoning the waves.
                self.wave = 0;
                self.wave_ms = FIRST_WAVE_MS;
                ctx.set_emote_state(EMOTE_STATE_USESTANDING);
            }
            5 => {
                ctx.set_virtual_item(RANGED_SLOT, RIFLE_DISPLAY, RIFLE_INFO);
                ctx.set_emote_state(EMOTE_STATE_NONE);
            }
            7 => {
                // Stay put and wait for the Defias to come down. upstream: `SetRun(false)`.
                ctx.set_escort_run(false);
                ctx.set_escort_paused(true);
                ctx.script_text(YELL_DAPHNE_START, None);
                self.defending = true;
            }
            8 => {
                ctx.script_text(SAY_DS_DOWN_3, None);
                ctx.emote(EMOTE_ONESHOT_CHEER);
            }
            9 => ctx.script_text(SAY_DS_PROLOGUE, None),
            12 => {
                ctx.clear_virtual_item(RANGED_SLOT);
                ctx.set_emote_state(EMOTE_STATE_USESTANDING);
            }
            13 => ctx.set_emote_state(EMOTE_STATE_NONE),
            16 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_TOME_VALOR);
                }
            }
            // She is back at the farm at once for the next player. upstream: `DoEndEscort` —
            // `ForcedDespawn()` + `Respawn()`.
            17 => ctx.despawn_and_respawn(),
            _ => {}
        }
    }

    fn on_summoned(&mut self, _ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        if entry == NPC_DEFIAS_RAIDER {
            self.raiders.push(summon);
        }
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point: u32,
    ) {
        // First leg done → send the raider down the second leg toward Daphne.
        if let Ok(index) = usize::try_from(point)
            && let Some(&(x, y, z)) = RAIDER_WP_B.get(index)
        {
            ctx.move_summon_to(summon, x, y, z, POINT_ARRIVED);
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        if entry != NPC_DEFIAS_RAIDER {
            return;
        }
        self.raiders.retain(|&r| r != summon);
        if !self.raiders.is_empty() {
            return;
        }
        if self.wave == 3 {
            // The last wave is down: lead on. upstream: SetEscortPaused(false).
            ctx.set_escort_paused(false);
            self.defending = false;
            self.wave = 0;
        } else {
            let pick = rand::rng().random_range(0..SAY_WAVE_DOWN.len());
            if let Some(&line) = SAY_WAVE_DOWN.get(pick) {
                ctx.script_text(line, None);
            }
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The wave director.
        if self.wave_ms != 0 {
            if self.wave_ms <= diff {
                self.send_wave(ctx);
            } else {
                self.wave_ms -= diff;
            }
        }
        // Fire on the raiders while holding her post.
        if self.defending {
            if self.shoot_ms <= diff {
                if let Some(target) = ctx.random_attacker() {
                    ctx.cast(target, SPELL_SHOOT);
                }
                self.shoot_ms = SHOOT_CD_MS;
            } else {
                self.shoot_ms -= diff;
            }
        }
    }
}

/// "The Defias Brotherhood". upstream: `QUEST_DEFIAS_BROTHERHOOD`.
const QUEST_DEFIAS_BROTHERHOOD: u32 = 155;
/// The shared `waypoint_path` the traitor walks to Moonbrook. upstream: `DEFIAS_TRAITOR_PATH`.
const DEFIAS_TRAITOR_PATH: u32 = 467;
/// `broadcast_text` lines: quest start, mid-path progress, and the parting line at the hideout.
/// upstream: `SAY_START` / `SAY_PROGRESS` / `SAY_END`.
const SAY_START: u32 = 9;
const SAY_PROGRESS: u32 = 10;
const SAY_END: u32 = 11;
/// The three random aggro barks; a fourth `urand` roll stays silent. upstream: `SAY_AGGRO_1..3`.
const SAY_AGGRO: [u32; 3] = [487, 485, 489];
/// The progress line plays at this node, the parting line and reward at the last.
/// upstream: the `WaypointReached` cases.
const POINT_PROGRESS: u32 = 65;
const POINT_END: u32 = 94;
/// He lingers three seconds at the hideout before despawning. upstream: `ForcedDespawn(3000, true)`.
const END_DESPAWN_MS: u32 = 3000;

/// upstream: `npc_defias_traitorAI` — the defensive escort to the Defias hideout in Moonbrook. He
/// leads the player along path 467, drops a progress line partway, and at the entrance pays out the
/// quest reward and despawns. Defensive: he only barks (and fights) once attacked. Stateless —
/// the escort progress lives in the engine's escort runtime.
pub struct DefiasTraitorAi;

impl CreatureScript for DefiasTraitorAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        if quest == QUEST_DEFIAS_BROTHERHOOD {
            ctx.broadcast_text(SAY_START, Some(player));
            // upstream: `Start(true, player, quest, true, false, DEFIAS_TRAITOR_PATH)` — he
            // runs, and respawns at once.
            ctx.start_escort_with(
                Some(player),
                quest,
                DEFIAS_TRAITOR_PATH,
                EscortStart::RUN_INSTANT_RESPAWN,
            );
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        match point_id {
            POINT_PROGRESS => {
                // He slows to a walk for the rest of the way. upstream: `SetRun(false)`.
                ctx.set_escort_run(false);
                if let Some(player) = ctx.escort_player() {
                    ctx.broadcast_text(SAY_PROGRESS, Some(player));
                }
            }
            POINT_END => {
                if let Some(player) = ctx.escort_player() {
                    ctx.broadcast_text(SAY_END, Some(player));
                    ctx.complete_quest_event(player, QUEST_DEFIAS_BROTHERHOOD);
                }
                ctx.despawn_after(END_DESPAWN_MS);
            }
            _ => {}
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: urand(0, 3) — one in four rolls (case 3) deliberately stays silent.
        if let Some(&line) = SAY_AGGRO.get(rand::rng().random_range(0..=3)) {
            ctx.broadcast_text(line, Some(who));
        }
    }
}

// ───────────────────────────── npc_foreman_klaven_mortwake ─────────────────────────────

/// upstream: `SAY_STEALTH_ALERT_MORTWAKE` broadcast text.
const SAY_STEALTH_ALERT_MORTWAKE: u32 = 3092;

/// upstream: `npc_foreman_klaven_mortwakeAI` — the Defias foreman barks when he senses a
/// stealthed intruder near the Gold Coast pumping station.
pub struct ForemanKlavenMortwakeAi;

impl CreatureScript for ForemanKlavenMortwakeAi {
    fn wants_stealth_alert(&self) -> bool {
        true
    }

    fn on_stealth_alert(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        ctx.broadcast_text(SAY_STEALTH_ALERT_MORTWAKE, Some(who));
    }
}

#[cfg(test)]
mod daphne_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{DaphneStilwellAi, QUEST_TOME_VALOR, SAY_DS_START};

    /// Daphne Stilwell. upstream: creature 6182 (`npc_daphne_stilwell`).
    const NPC_DAPHNE: u32 = 6182;
    /// `SMSG_MESSAGECHAT`.
    const SMSG_MESSAGECHAT: u16 = 0x0096;

    /// Taking The Tome of Valor makes Daphne say her start line before she sets off.
    /// upstream: `westfall.cpp` `QuestAccept_npc_daphne_stilwell` —
    /// `DoScriptText(SAY_DS_START, creature);` ahead of `daphne->Start(true, player, quest)`.
    #[tokio::test]
    async fn daphne_speaks_as_the_escort_starts() {
        // Arrange
        let mut map = ScriptHarness::new().with_script_texts([(SAY_DS_START, "Start line")]);
        let player = map.spawn_player();
        let daphne = map.spawn_scripted(NPC_DAPHNE, Box::<DaphneStilwellAi>::default(), |_| {});
        let _ = map.sent_opcodes(player);

        // Act
        map.dispatch(daphne, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_TOME_VALOR);
        });

        // Assert
        assert!(map.sent_opcodes(player).contains(&SMSG_MESSAGECHAT));
    }
}
