//! Silverpine Forest scripts: Deathstalker Erland (Shadowfang escort to the Sepulcher,
//! with Rane and Quinn cameo lines) and Deathstalker Faerleia (the Pyrewood Ambush
//! wave-defense: ambush four waves of the Pyrewood town council to clear quest 452).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/silverpine_forest.cpp`
//! [`npc_deathstalker_erlandAI`] / [`npc_deathstalker_faerleiaAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{ScriptCtx, TempSpawn};

/// Escorting Erland. upstream: `QUEST_ERLAND`.
const QUEST_ERLAND: u32 = 435;
/// The two deathstalkers who greet him near the Sepulcher. upstream: `NPC_RANE` / `NPC_QUINN`.
const NPC_RANE: u32 = 1950;
const NPC_QUINN: u32 = 1951;
/// upstream: the `SAY_*` `script_texts` (aggro lines `_AGGRO_1..3`).
const SAY_START_1: i32 = -1_000_306;
const SAY_START_2: i32 = -1_000_307;
const SAY_AGGRO_FIRST: i32 = -1_000_308;
const SAY_PROGRESS_END: i32 = -1_000_312;
const SAY_RANE: i32 = -1_000_313;
const SAY_RANE_REPLY: i32 = -1_000_314;
const SAY_CHECK_NEXT: i32 = -1_000_315;
const SAY_QUINN: i32 = -1_000_316;
const SAY_QUINN_REPLY: i32 = -1_000_317;
const SAY_BYE: i32 = -1_000_318;
/// How far the cameo greeters can stand. upstream: the `GetClosestCreatureWithEntry(45.0f)`.
const GREETER_REACH: f32 = 45.0;

/// upstream: `npc_deathstalker_erlandAI` — escort the rescued deathstalker to the Sepulcher;
/// Rane and Quinn trade lines with him at the gate.
pub struct DeathstalkerErlandAi;

impl CreatureScript for DeathstalkerErlandAi {
    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — one of three lines at the attacker.
        ctx.script_text(SAY_AGGRO_FIRST - rand::rng().random_range(0..3), Some(who));
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_deathstalker_erland.
        if quest != QUEST_ERLAND {
            return;
        }
        ctx.script_text(SAY_START_1, None);
        ctx.start_escort(Some(player), quest);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached — the start line, the reward, then the gate cameos.
        match point_id {
            1 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_START_2, Some(player));
                }
            }
            14 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_PROGRESS_END, Some(player));
                    ctx.complete_quest_event(player, QUEST_ERLAND);
                }
            }
            15 => {
                // Rane hails him. upstream: DoScriptText(SAY_RANE, pRane, m_creature).
                if let Some(rane) = ctx.nearest_creature(NPC_RANE, GREETER_REACH) {
                    ctx.creature_text(rane, SAY_RANE, Some(ctx.me()));
                }
            }
            16 => ctx.script_text(SAY_RANE_REPLY, None),
            17 => ctx.script_text(SAY_CHECK_NEXT, None),
            25 => ctx.script_text(SAY_QUINN, None),
            26 => {
                if let Some(quinn) = ctx.nearest_creature(NPC_QUINN, GREETER_REACH) {
                    ctx.creature_text(quinn, SAY_QUINN_REPLY, Some(ctx.me()));
                }
            }
            27 => ctx.script_text(SAY_BYE, None),
            _ => {}
        }
    }
}

/// Pyrewood Ambush. upstream: `QUEST_PYREWOOD_AMBUSH`.
const QUEST_PYREWOOD_AMBUSH: u32 = 452;
/// Faerleia downs this between waves to recover. upstream: `SPELL_DRINK_POTION`.
const SPELL_DRINK_POTION: u32 = 3359;
/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: SharedDefines.h.
const NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// upstream: the `SAY_*` `script_texts`.
const SAY_START: i32 = -1_000_553;
const SAY_COMPLETED: i32 = -1_000_554;

/// The Pyrewood town council, summoned in escalating waves. upstream: the `NPC_COUNCILMAN_*`
/// / `NPC_LORD_MAYOR_MORRISON` ids.
const NPC_COUNCILMAN_SMITHERS: u32 = 2060;
const NPC_COUNCILMAN_THATHER: u32 = 2061;
const NPC_COUNCILMAN_HENDRICKS: u32 = 2062;
const NPC_COUNCILMAN_WILHELM: u32 = 2063;
const NPC_COUNCILMAN_HARTIN: u32 = 2064;
const NPC_COUNCILMAN_COOPER: u32 = 2065;
const NPC_COUNCILMAN_HIGARTH: u32 = 2066;
const NPC_COUNCILMAN_BRUNSWICK: u32 = 2067;
const NPC_LORD_MAYOR_MORRISON: u32 = 2068;

/// The three doorway spawn slots the council pours out of (x, y, z, facing). upstream:
/// `SpawnPoints[]`.
const SPAWN_POINTS: [(f32, f32, f32, f32); 3] = [
    (-397.45, 1509.56, 18.87, 4.73),
    (-398.35, 1510.75, 18.87, 4.76),
    (-396.41, 1511.06, 18.87, 4.74),
];

/// How long summons linger before the corpse despawns. upstream: the `20000` despawn arg on
/// `TEMPSPAWN_CORPSE_TIMED_DESPAWN`.
const SUMMON_DESPAWN_MS: u32 = 20_000;

/// The four ambush waves: each entry is the councilmen to summon and which `SPAWN_POINTS` slot
/// each uses. upstream: the `switch (m_uiWaveCount)` summon block.
const WAVES: [&[(u32, usize)]; 4] = [
    &[(NPC_COUNCILMAN_SMITHERS, 1)],
    &[(NPC_COUNCILMAN_THATHER, 2), (NPC_COUNCILMAN_HENDRICKS, 1)],
    &[
        (NPC_COUNCILMAN_WILHELM, 1),
        (NPC_COUNCILMAN_HARTIN, 0),
        (NPC_COUNCILMAN_HIGARTH, 2),
    ],
    &[
        (NPC_COUNCILMAN_COOPER, 1),
        (NPC_COUNCILMAN_BRUNSWICK, 2),
        (NPC_LORD_MAYOR_MORRISON, 0),
    ],
];

/// upstream: `npc_deathstalker_faerleiaAI` — accepting the Pyrewood Ambush starts a stationary
/// wave-defense: between waves Faerleia drinks a potion, then once a wave is fully cleared the
/// next pours from the doorway. Surviving the fourth wave completes the quest; Faerleia dying
/// fails it.
#[derive(Default)]
pub struct FaerleiaAi {
    /// The questing player. upstream: `m_playerGuid`.
    player: Option<ObjectGuid>,
    /// Time until the next wave summons (0 = idle / not between waves). upstream: `m_uiWaveTimer`.
    wave_timer_ms: u32,
    /// How many summons from the current wave are still alive. upstream: `m_uiSummonCount`.
    summon_count: u32,
    /// Which wave (0..=3) is next to summon. upstream: `m_uiWaveCount`.
    wave_count: u8,
    /// Whether the ambush is running. upstream: `m_bEventStarted`.
    event_started: bool,
}

impl FaerleiaAi {
    /// Clears event state and re-offers the quest. upstream: `FinishEvent`.
    fn finish_event(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.player = None;
        self.event_started = false;
        self.wave_timer_ms = 0;
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, true);
    }
}

impl CreatureScript for FaerleiaAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_deathstalker_faerleia -> StartEvent.
        if quest != QUEST_PYREWOOD_AMBUSH {
            return;
        }
        ctx.script_text(SAY_START, Some(player));
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, false);
        self.player = Some(player);
        self.event_started = true;
        self.wave_timer_ms = 10_000;
        self.summon_count = 0;
        self.wave_count = 0;
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: JustDied — failing the quest for the player, then resetting the event.
        if let Some(player) = self.player {
            ctx.fail_quest(player, QUEST_PYREWOOD_AMBUSH);
        }
        self.finish_event(ctx);
    }

    fn on_summoned(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // upstream: JustSummoned bumped the live count (the move-to-coords nudge is folded into
        // the summon's `attack` order below).
        self.summon_count += 1;
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // upstream: SummonedCreatureJustDied.
        self.summon_count = self.summon_count.saturating_sub(1);
        if self.summon_count != 0 {
            return;
        }

        let me = ctx.me();
        ctx.cast(me, SPELL_DRINK_POTION);

        // The fourth wave fully cleared wins the event.
        if self.wave_count == 4 {
            ctx.script_text(SAY_COMPLETED, None);
            if let Some(player) = self.player {
                ctx.complete_quest_event(player, QUEST_PYREWOOD_AMBUSH);
            }
            self.finish_event(ctx);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — between waves (no summons alive) tick the wave clock and pour the
        // next wave. The melee/SelectHostileTarget tail is the engine's default combat behaviour.
        if !self.event_started || self.summon_count != 0 {
            return;
        }
        if self.wave_timer_ms > diff {
            self.wave_timer_ms -= diff;
            return;
        }

        let me = ctx.me();
        if let Some(wave) = WAVES.get(self.wave_count as usize) {
            for &(entry, slot) in *wave {
                if let Some(&point) = SPAWN_POINTS.get(slot) {
                    ctx.summon_at(
                        entry,
                        point,
                        TempSpawn::corpse_timed(SUMMON_DESPAWN_MS),
                        Some(me),
                        None,
                    );
                }
            }
            // upstream: the third wave shortens the gap; the final wave leaves the timer be.
            self.wave_timer_ms = if self.wave_count == 2 { 8_000 } else { 10_000 };
            self.wave_count += 1;
        }
    }
}
