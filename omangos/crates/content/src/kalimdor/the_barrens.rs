//! Barrens scripts: the Free From the Hold escort, Wizzlecrank's runaway shredder, Regthar
//! Deathgate's Counterattack! horde-vs-Kolkar wave event, Polly's squawk, the Venture Co.
//! reactive counters, Sarilus Foulborne's elemental-summoning frostbolter, and the Burning
//! Blade Toxicologist ambush of The Principle Source.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/the_barrens.cpp` /
//! `vmangos-core/src/scripts/kalimdor/the_barrens/the_barrens.cpp`
//! [`npc_giltharesAI`], [`npc_wizzlecranks_shredderAI`], [`npc_regthar_deathgateAI`],
//! [`npc_pollyAI`], [`npc_mission_possible_but_not_probableAI`], [`npc_sarilus_foulborneAI`],
//! [`ProcessEventId_event_the_principle_source`] (cmangos inert/missing for the last four).

use std::collections::{HashMap, VecDeque};

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{
    AreaTriggerScript, CreatureScript, EventScript, GossipRow, gossip_action, gossip_icon,
    gossip_sender,
};
use world_core::world::{
    EscortStart, EventCtx, ScriptCtx, TEMPFACTION_RESTORE_REACH_HOME, TEMPFACTION_RESTORE_RESPAWN,
    TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TempSpawn,
};

/// `UNIT_STAND_STATE_STAND` / `_DEAD`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_DEAD: u8 = 7;

// ───────────────────────────── npc_gilthares ─────────────────────────────

/// Free From the Hold. upstream: `QUEST_FREE_FROM_HOLD`.
const QUEST_FREE_FROM_HOLD: u32 = 898;
/// upstream: the `SAY_GIL_*` `script_texts` (aggro lines are `_AGGRO_1` + roll).
const SAY_GIL_START: i32 = -1_000_370;
const SAY_GIL_AT_LAST: i32 = -1_000_371;
const SAY_GIL_PROCEED: i32 = -1_000_372;
const SAY_GIL_FREEBOOTERS: i32 = -1_000_373;
const SAY_GIL_AGGRO_FIRST: i32 = -1_000_374;
const SAY_GIL_ALMOST: i32 = -1_000_378;
const SAY_GIL_SWEET: i32 = -1_000_379;
const SAY_GIL_FREED: i32 = -1_000_380;
/// `FACTION_ESCORT_H_NEUTRAL_ACTIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_H_NEUTRAL_ACTIVE: u32 = 232;

/// upstream: `npc_giltharesAI` — the Theramore captive walked up the Merchant Coast.
/// Adaptation: the aggro line's Merchant Coast area gate is dropped (no per-area lookup
/// in the ctx); the line still only answers creature attackers, 1 roll in 4.
pub struct GiltharesAi;

impl CreatureScript for GiltharesAi {
    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — usually silent, never at players.
        if rand::rng().random_range(0..4_u32) != 0 || who.is_player() {
            return;
        }
        let line = SAY_GIL_AGGRO_FIRST - rand::rng().random_range(0..4);
        ctx.script_text(line, Some(who));
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_gilthares.
        if quest != QUEST_FREE_FROM_HOLD {
            return;
        }
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.script_text(SAY_GIL_START, Some(player));
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(
            FACTION_ESCORT_H_NEUTRAL_ACTIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        let Some(player) = ctx.escort_player() else {
            return;
        };
        match point_id {
            17 => ctx.script_text(SAY_GIL_AT_LAST, Some(player)),
            18 => ctx.script_text(SAY_GIL_PROCEED, Some(player)),
            19 => ctx.script_text(SAY_GIL_FREEBOOTERS, Some(player)),
            38 => ctx.script_text(SAY_GIL_ALMOST, Some(player)),
            48 => ctx.script_text(SAY_GIL_SWEET, Some(player)),
            54 => {
                ctx.script_text(SAY_GIL_FREED, Some(player));
                ctx.complete_quest_event(player, QUEST_FREE_FROM_HOLD);
            }
            _ => {}
        }
    }
}

// ───────────────────────────── npc_wizzlecranks_shredder ─────────────────────────────

/// The Escape. upstream: `QUEST_ESCAPE`.
const QUEST_ESCAPE: u32 = 863;
/// upstream: the `SAY_*` `script_texts`.
const SAY_WIZZLE_START: i32 = -1_000_298;
const SAY_STARTUP1: i32 = -1_000_299;
const SAY_STARTUP2: i32 = -1_000_300;
const SAY_MERCENARY: i32 = -1_000_301;
const SAY_PROGRESS_1: i32 = -1_000_302;
const SAY_PROGRESS_2: i32 = -1_000_303;
const SAY_PROGRESS_3: i32 = -1_000_304;
const SAY_WIZZLE_END: i32 = -1_000_305;
/// upstream: `NPC_PILOT_WIZZ` / `NPC_MERCENARY` / `FACTION_RATCHET`.
const NPC_PILOT_WIZZ: u32 = 3451;
const NPC_MERCENARY: u32 = 3282;
const FACTION_RATCHET: u32 = 637;
/// upstream: the two mercenary spawns at point 18.
const MERCENARY_SPAWNS: [(f32, f32, f32, f32); 2] = [
    (1_128.489, -3_037.611, 92.701, 1.472),
    (1_160.172, -2_980.168, 97.313, 3.690),
];
/// upstream: `TEMPSPAWN_TIMED_OOC_DESPAWN, 120000` / Wizz `TEMPSPAWN_TIMED_DESPAWN, 180000`.
const MERCENARY_DESPAWN_MS: u32 = 120_000;
const PILOT_DESPAWN_MS: u32 = 180_000;

/// upstream: `npc_wizzlecranks_shredderAI` — the stolen shredder driven to Sludge Fen
/// and back; mercenaries ambush it, and the pilot's ghost takes over at the end while
/// the machine plays dead.
#[derive(Default)]
pub struct WizzlecranksShredderAi {
    /// The end-of-road monologue is running. upstream: `m_bIsPostEvent`.
    monologue: bool,
    /// upstream: `m_uiPostEventTimer` / `m_uiPostEventCount`.
    step_ms: u32,
    step: u32,
}

impl CreatureScript for WizzlecranksShredderAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — only between escorts; the dead pose stands back up.
        if !ctx.is_escorting() {
            ctx.set_stand_state(STAND_STATE_STAND);
            self.monologue = false;
            self.step_ms = 1000;
            self.step = 0;
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_wizzlecranks_shredder.
        if quest != QUEST_ESCAPE {
            return;
        }
        ctx.script_text(SAY_WIZZLE_START, None);
        // upstream: `Start(true, pPlayer, pQuest)` — the Shredder runs.
        ctx.start_escort_with(Some(player), quest, 0, EscortStart::RUN);
        ctx.set_faction_temporary(FACTION_RATCHET, TEMPFACTION_RESTORE_RESPAWN);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            1 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_STARTUP1, Some(player));
                }
            }
            // upstream: `case 10: SetRun(false)`.
            10 => ctx.set_escort_run(false),
            18 => {
                let me = ctx.me();
                let first = ctx.summon_at(
                    NPC_MERCENARY,
                    MERCENARY_SPAWNS[0],
                    TempSpawn::timed_ooc(MERCENARY_DESPAWN_MS),
                    Some(me),
                    None,
                );
                ctx.creature_text(first, SAY_MERCENARY, None);
                ctx.summon_at(
                    NPC_MERCENARY,
                    MERCENARY_SPAWNS[1],
                    TempSpawn::timed_ooc(MERCENARY_DESPAWN_MS),
                    Some(me),
                    None,
                );
            }
            25 => self.monologue = true,
            _ => {}
        }
    }

    fn waypoint_start(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointStart — the lines need the escorting player, the run does not.
        let player = ctx.escort_player();
        match point_id {
            10 => {
                if let Some(player) = player {
                    ctx.script_text(SAY_STARTUP2, Some(player));
                }
            }
            19 => {
                if let Some(player) = player {
                    ctx.script_text(SAY_PROGRESS_1, Some(player));
                }
                ctx.set_escort_run(true);
            }
            _ => {}
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // upstream: JustSummoned — the pilot's arrival is the shredder's curtain call.
        if entry == NPC_PILOT_WIZZ {
            ctx.set_stand_state(STAND_STATE_DEAD);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateEscortAI's post-event monologue (out of combat only).
        if !self.monologue || ctx.victim().is_some() {
            return;
        }
        if self.step_ms > diff {
            self.step_ms -= diff;
            return;
        }
        self.step_ms = 5000;
        match self.step {
            0 => ctx.script_text(SAY_PROGRESS_2, None),
            1 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_PROGRESS_3, Some(player));
                }
            }
            2 => ctx.script_text(SAY_WIZZLE_END, None),
            3 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_ESCAPE);
                    let (x, y, z, o) = ctx.position();
                    ctx.summon_at(
                        NPC_PILOT_WIZZ,
                        (x, y, z, o),
                        TempSpawn::timed(PILOT_DESPAWN_MS),
                        None,
                        None,
                    );
                }
                self.monologue = false;
            }
            _ => self.monologue = false,
        }
        self.step += 1;
    }
}

// ───────────────────────────── npc_taskmaster_fizzule ─────────────────────────────

/// upstream: the fizzule `enum` — the signal flare, the folly whistle, and the friendly faction.
const SPELL_FLARE: u32 = 10113;
const SPELL_FOLLY: u32 = 10137;
/// `FACTION_FRIENDLY_F`. upstream: the fizzule enum.
const FACTION_FRIENDLY_F: u32 = 35;
/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: Unit.h.
const UNIT_NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// `EMOTE_ONESHOT_SALUTE` / `TEXTEMOTE_SALUTE`. upstream: SharedDefines.h.
const EMOTE_ONESHOT_SALUTE: u32 = 66;
const TEXTEMOTE_SALUTE: u32 = 78;
/// The flare-progress steps. upstream: `FIZZULE_FLARE_1..FIZZULE_WHISTLE`.
const FIZZULE_FLARE_1: u8 = 1;
const FIZZULE_FLARE_2: u8 = 2;
const FIZZULE_SALUTE: u8 = 3;
const FIZZULE_WHISTLE: u8 = 4;
/// upstream: `HandleFlareOrKneel`'s `120000` pacify window.
const FIZZULE_RESET_MS: u32 = 120_000;

/// upstream: `npc_taskmaster_fizzuleAI` — fire two signal flares (or one folly whistle) at the
/// Venture Co. taskmaster and he pacifies, turns friendly, and offers his quest; he reverts after
/// two minutes. Quest: "What? Another Signal?" (1259).
#[derive(Default)]
pub struct TaskmasterFizzuleAi {
    /// Milliseconds left before the pacified state reverts (0 = not pacified). upstream: `resetTimer`.
    reset_timer: u32,
    /// How far through the flare sequence he is. upstream: `flareCount`.
    flare_count: u8,
}

impl TaskmasterFizzuleAi {
    /// upstream: `HandleFlareOrKneel` — applies the effect for the current `flareCount`.
    fn handle_flare_or_kneel(&mut self, ctx: &mut ScriptCtx<'_>) {
        match self.flare_count {
            FIZZULE_FLARE_1 => {
                self.reset_timer = FIZZULE_RESET_MS;
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
            }
            FIZZULE_FLARE_2 => {
                ctx.set_faction_temporary(FACTION_FRIENDLY_F, TEMPFACTION_RESTORE_REACH_HOME);
            }
            FIZZULE_SALUTE => {
                ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
                ctx.emote(EMOTE_ONESHOT_SALUTE);
            }
            FIZZULE_WHISTLE => {
                self.reset_timer = FIZZULE_RESET_MS;
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
                ctx.set_faction_temporary(FACTION_FRIENDLY_F, TEMPFACTION_RESTORE_REACH_HOME);
                ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
                ctx.emote(EMOTE_ONESHOT_SALUTE);
            }
            _ => {}
        }
    }
}

impl CreatureScript for TaskmasterFizzuleAi {
    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — only a player's flare counts.
        if !caster.is_player() {
            return;
        }
        match spell {
            SPELL_FLARE => {
                if self.flare_count < 2 {
                    self.flare_count += 1;
                    self.handle_flare_or_kneel(ctx);
                }
            }
            SPELL_FOLLY => {
                self.flare_count = FIZZULE_WHISTLE;
                self.handle_flare_or_kneel(ctx);
            }
            _ => {}
        }
    }

    fn receive_emote(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, emote: u32) {
        // upstream: ReceiveEmote — a salute after the two flares makes him kneel and offer the quest.
        if emote == TEXTEMOTE_SALUTE && self.flare_count == 2 {
            self.flare_count += 1;
            self.handle_flare_or_kneel(ctx);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — the pacify window counts down, then reverts and evades.
        if self.reset_timer == 0 {
            return;
        }
        if self.reset_timer <= diff {
            self.reset_timer = 0;
            self.flare_count = 0;
            ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, false);
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
            // The evade's run home ends the friendly faction (`TEMPFACTION_RESTORE_REACH_HOME`).
            ctx.enter_evade();
        } else {
            self.reset_timer -= diff;
        }
    }
}

// ───────────────────────────── Venture Co. stealth lookouts ─────────────────────────────

/// upstream: the `SAY_STEALTH_ALERT_*` `script_texts`.
const SAY_STEALTH_ALERT_GALLYWIX: i32 = -1_010_005;
const SAY_STEALTH_ALERT_SILIXIZ: i32 = -1_010_006;
const SAY_STEALTH_ALERT_LOOKOUT_1: i32 = -1_010_007;
const SAY_STEALTH_ALERT_LOOKOUT_2: i32 = -1_010_008;
/// The counter-spells. upstream: `SPELL_DECIMATE` / `SPELL_SLUSH`.
const SPELL_DECIMATE: u32 = 10268;
const SPELL_SLUSH: u32 = 10267;
/// `SPELLFAMILY_ROGUE`. upstream: SharedDefines.h.
const SPELLFAMILY_ROGUE: u32 = 8;
/// Rogue family masks for Ambush / Eviscerate (all ranks), tested with `IsFitToFamilyMask`'s
/// any-bit match. Each is the one bit only that spell carries. Upstream writes the spells' whole
/// flag values (`0x80_0200`, `0x82_0000`), whose shared `0x80_0000` bit is set on every 1.12 rogue
/// melee ability, so its counters fire on Backstab, Sinister Strike, Hemorrhage and each other's
/// spell — fixed here, see `UPSTREAM_BUGS.md` (The Venture Co. counters answer every rogue strike).
/// upstream: `npc_gallywixAI::DamageTaken` / `npc_venture_co_lookoutAI::DamageTaken`.
const ROGUE_MASK_AMBUSH: u64 = 0x0000_0000_0000_0200;
const ROGUE_MASK_EVISCERATE: u64 = 0x0000_0000_0002_0000;

/// upstream: `npc_gallywixAI` — barks when he senses a stealther and Decimates a rogue who Ambushes.
pub struct GallywixAi;

impl CreatureScript for GallywixAi {
    fn wants_stealth_alert(&self) -> bool {
        true
    }

    fn on_stealth_alert(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        ctx.script_text(SAY_STEALTH_ALERT_GALLYWIX, Some(who));
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: DamageTaken — counter any rank of Ambush with Decimate.
        if ctx.spell_in_family(spell, SPELLFAMILY_ROGUE, ROGUE_MASK_AMBUSH) {
            // upstream: `m_creature->CastSpell(nullptr, SPELL_DECIMATE, …)` (the_barrens.cpp:695).
            ctx.cast_triggered_untargeted(SPELL_DECIMATE);
        }
    }
}

/// upstream: `npc_venture_co_lookoutAI` — barks (one of two lines) on a stealth alert and Slushes a
/// rogue who Eviscerates.
pub struct VentureCoLookoutAi;

impl CreatureScript for VentureCoLookoutAi {
    fn wants_stealth_alert(&self) -> bool {
        true
    }

    fn on_stealth_alert(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        let line = if rand::rng().random_bool(0.5) {
            SAY_STEALTH_ALERT_LOOKOUT_1
        } else {
            SAY_STEALTH_ALERT_LOOKOUT_2
        };
        ctx.script_text(line, Some(who));
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: DamageTaken — counter any rank of Eviscerate with Slush.
        if ctx.spell_in_family(spell, SPELLFAMILY_ROGUE, ROGUE_MASK_EVISCERATE) {
            // upstream: `m_creature->CastSpell(nullptr, SPELL_SLUSH, …)` (the_barrens.cpp:716).
            ctx.cast_triggered_untargeted(SPELL_SLUSH);
        }
    }
}

/// upstream: `npc_foreman_silixizAI` — barks when he senses a stealther.
pub struct ForemanSilixizAi;

impl CreatureScript for ForemanSilixizAi {
    fn wants_stealth_alert(&self) -> bool {
        true
    }

    fn on_stealth_alert(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        ctx.script_text(SAY_STEALTH_ALERT_SILIXIZ, Some(who));
    }
}

// ───────────────────────── npc_regthar_deathgate ─────────────────────────

/// Counterattack! upstream: `QUEST_COUNTERATTACK`.
const QUEST_COUNTERATTACK: u32 = 4021;

/// upstream: `SAY_START_REGTHAR` / `SAY_DEFENDER` / `YELL_RETREAT`.
const SAY_START_REGTHAR: i32 = -1_010_001;
const SAY_DEFENDER: i32 = -1_010_002;
const YELL_RETREAT: i32 = -1_010_003;

/// Event creature entries. upstream: `NPC_WARLORD_KROMZAR` / `_HORDE_DEFENDER` /
/// `_HORDE_AXE_THROWER` / `_KOLKAR_INVADER` / `_KOLKAR_STORMSEER`.
const NPC_WARLORD_KROMZAR: u32 = 9456;
const NPC_HORDE_DEFENDER: u32 = 9457;
const NPC_HORDE_AXE_THROWER: u32 = 9458;
const NPC_KOLKAR_INVADER: u32 = 9524;
const NPC_KOLKAR_STORMSEER: u32 = 9523;

/// Kolkar kills needed before Warlord Krom'zar appears. upstream: `KILL_LIMIT`.
const KILL_LIMIT: u32 = 20;
/// The whole event's lifetime. upstream: `m_eventTimer` (20 min).
const EVENT_DURATION_MS: u32 = 20 * 60 * 1000;
/// Respawn delays. upstream: `COUNTERATTACK_RESPAWN_TIME_HORDE` (12 s, or 1 s when more than 3
/// defenders are down) / `_KOLKAR` (10 s).
const RESPAWN_HORDE_MS: u32 = 12_000;
const RESPAWN_HORDE_FAST_MS: u32 = 1_000;
const RESPAWN_KOLKAR_MS: u32 = 10_000;

/// upstream: text 2533 + the `ADD_GOSSIP_ITEM` chat line.
const GOSSIP_TEXT_REGTHAR: u32 = 2533;
const GOSSIP_ITEM_KROMZAR: &str = "Where is Warlord Krom'zar?";

/// upstream: `spawnPointsHorde` — the Horde defender muster points. The first
/// [`HORDE_ADVANCE_COUNT`] charge the Kolkar line.
const HORDE_SPAWNS: [(f32, f32, f32, f32); 7] = [
    (-307.23, -1919.84, 91.66, 0.64),
    (-281.15, -1906.39, 91.66, 1.88),
    (-270.09, -1901.58, 91.66, 1.88),
    (-275.24, -1901.96, 91.66, 1.90),
    (-295.84, -1913.58, 91.66, 1.86),
    (-221.61, -1936.54, 94.00, 0.41),
    (-226.65, -1927.87, 93.24, 0.41),
];
/// upstream: the `moveToWP = 5` cutoff — the first five defenders get waypoint movement.
const HORDE_ADVANCE_COUNT: usize = 5;
/// How long a fallen muster combatant's corpse lingers before the summon is removed. upstream:
/// `SummonCreature(..., TEMPSPAWN_CORPSE_TIMED_DESPAWN, 40 * IN_MILLISECONDS)`
/// (`the_barrens.cpp:871`).
const MUSTER_CORPSE_MS: u32 = 40_000;
/// upstream: the final point of `creature_movement_template` [9457/9458] — the Kolkar front line
/// the advancing defenders push to. (The template's first two points are a duplicate staging
/// step; the port drives the advance straight to the front.) Embedded here, like the spawn
/// points, because the engine indexes `creature_movement` by spawn guid, not entry.
const HORDE_ADVANCE_POINT: (f32, f32, f32) = (-296.74, -1852.16, 92.99);

/// upstream: `spawnPointsKromzar` — Krom'zar and his two bodyguards.
const KROMZAR_SPAWNS: [(f32, f32, f32, f32); 3] = [
    (-281.19, -1855.54, 92.58, 4.85),
    (-283.66, -1858.45, 92.47, 4.85),
    (-286.50, -1856.18, 92.44, 4.85),
];

/// upstream: `spawnPointsKolkar` — the Kolkar invader muster points.
const KOLKAR_SPAWNS: [(f32, f32, f32, f32); 15] = [
    (-290.26, -1860.85, 92.48, 3.68),
    (-311.46, -1871.16, 92.64, 6.06),
    (-321.75, -1868.48, 93.73, 0.30),
    (-338.12, -1852.10, 94.09, 0.01),
    (-311.46, -1847.78, 94.93, 6.15),
    (-292.02, -1840.00, 93.06, 3.51),
    (-267.14, -1853.97, 93.24, 3.52),
    (-267.68, -1832.77, 92.69, 3.52),
    (-279.70, -1845.67, 92.81, 3.83),
    (-338.99, -1868.68, 93.50, 0.17),
    (-210.28, -1916.22, 92.87, 4.89),
    (-209.09, -1922.44, 93.26, 3.87),
    (-206.64, -1924.83, 93.78, 2.41),
    (-283.57, -1883.91, 92.60, 3.53),
    (-197.50, -1929.31, 94.03, 3.51),
];

/// One killed slot awaiting respawn: the spawn-point index it should re-fill and the time left.
/// upstream: `KilledSlot` (guid + `respawnTime`); the port keys by index since the killed guid is
/// gone, and counts down rather than comparing wall-clock.
type KilledSlot = (usize, u32);

/// upstream: `npc_regthar_deathgateAI` — the Counterattack! (quest 4021) event. Accepting the
/// quest (or asking "Where is Warlord Krom'zar?") musters Horde defenders against waves of Kolkar
/// invaders; each fallen fighter respawns at its post, and once 20 Kolkar are slain Warlord
/// Krom'zar arrives with two bodyguards. Killing him — or the event timing out — sounds the
/// retreat and clears the field.
#[derive(Default)]
pub struct RegtharDeathgateAi {
    /// upstream: `m_eventStarted` / `m_isKromzarSpawned`.
    started: bool,
    kromzar_spawned: bool,
    /// upstream: `m_eventTimer`.
    event_ms: u32,
    /// upstream: `m_kolkarKillCount`.
    kolkar_kills: u32,
    /// Live fighters → their spawn-point index. upstream: `m_hordeCreatureMap` / `m_kolkarCreatureMap`.
    horde_slots: HashMap<ObjectGuid, usize>,
    kolkar_slots: HashMap<ObjectGuid, usize>,
    /// Fallen fighters awaiting respawn (FIFO). upstream: `m_killedHordeGuid` / `m_killedKolkarGuid`.
    killed_horde: VecDeque<KilledSlot>,
    killed_kolkar: VecDeque<KilledSlot>,
}

impl RegtharDeathgateAi {
    /// upstream: `urand(0, 1) ? entry1 : entry2` over the two Horde variants.
    fn random_horde_entry() -> u32 {
        if rand::rng().random::<bool>() {
            NPC_HORDE_DEFENDER
        } else {
            NPC_HORDE_AXE_THROWER
        }
    }

    /// upstream: the same coin-flip over the two Kolkar variants.
    fn random_kolkar_entry() -> u32 {
        if rand::rng().random::<bool>() {
            NPC_KOLKAR_INVADER
        } else {
            NPC_KOLKAR_STORMSEER
        }
    }

    /// Spawns one Horde defender at muster point `index`; the first few advance on the Kolkar line.
    /// upstream: the `SummonCreature` + conditional `MoveWaypoint` in `SpawnAllSlot`/`SpawnCreature`.
    fn spawn_horde(&mut self, ctx: &mut ScriptCtx<'_>, index: usize) {
        let Some(&point) = HORDE_SPAWNS.get(index) else {
            return;
        };
        let guid = ctx.summon_at(
            Self::random_horde_entry(),
            point,
            TempSpawn::corpse_timed(MUSTER_CORPSE_MS),
            None,
            None,
        );
        if guid == ObjectGuid::default() {
            return;
        }
        self.horde_slots.insert(guid, index);
        if index < HORDE_ADVANCE_COUNT {
            let (x, y, z) = HORDE_ADVANCE_POINT;
            ctx.move_summon_to(guid, x, y, z, 1);
        }
    }

    /// Spawns one Kolkar invader at muster point `index`. upstream: the Kolkar `SummonCreature`.
    fn spawn_kolkar(&mut self, ctx: &mut ScriptCtx<'_>, index: usize) {
        let Some(&point) = KOLKAR_SPAWNS.get(index) else {
            return;
        };
        let guid = ctx.summon_at(
            Self::random_kolkar_entry(),
            point,
            TempSpawn::corpse_timed(MUSTER_CORPSE_MS),
            None,
            None,
        );
        if guid != ObjectGuid::default() {
            self.kolkar_slots.insert(guid, index);
        }
    }

    /// upstream: `StartEvent` — the initial muster of both sides.
    fn start_event(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.started {
            return;
        }
        self.started = true;
        self.event_ms = EVENT_DURATION_MS;
        for index in 0..HORDE_SPAWNS.len() {
            self.spawn_horde(ctx, index);
        }
        for index in 0..KOLKAR_SPAWNS.len() {
            self.spawn_kolkar(ctx, index);
        }
    }

    /// upstream: `FinishEvent` — sound the retreat and clear both sides (a one-minute grace for
    /// any still locked in combat).
    fn finish_event(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.script_text(YELL_RETREAT, None);
        for &guid in self.horde_slots.keys().chain(self.kolkar_slots.keys()) {
            let grace = if ctx.creature_victim(guid).is_some() {
                60_000
            } else {
                0
            };
            ctx.despawn_creature_after(guid, grace);
        }
        self.horde_slots.clear();
        self.kolkar_slots.clear();
        self.killed_horde.clear();
        self.killed_kolkar.clear();
        self.started = false;
        self.kromzar_spawned = false;
        self.kolkar_kills = 0;
    }

    /// Ages a killed-slot queue and respawns its front if due. upstream: the per-frame `SpawnCreature`
    /// front check (at most one respawn per tick, only off the front of the FIFO queue).
    fn respawn_front(queue: &mut VecDeque<KilledSlot>, diff: u32) -> Option<usize> {
        for slot in queue.iter_mut() {
            slot.1 = slot.1.saturating_sub(diff);
        }
        match queue.front() {
            Some(&(_, 0)) => queue.pop_front().map(|(index, _)| index),
            _ => None,
        }
    }
}

impl CreatureScript for RegtharDeathgateAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: `JustRespawned` finishes a leftover event before resetting. Regthar is a town
        // NPC that doesn't normally evade, so clean up silently (no retreat yell on a fresh spawn).
        for &guid in self.horde_slots.keys().chain(self.kolkar_slots.keys()) {
            ctx.despawn_creature_after(guid, 0);
        }
        *self = Self::default();
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: the `if (creature->isQuestGiver()) PrepareQuestMenu(...)` this hello opens with.
        if ctx.is_questgiver() {
            ctx.prepare_quest_menu(player);
        }
        // While on the quest, offer the chat line that (re)starts the event; otherwise fall through
        // to the default questgiver menu. upstream: `GossipHello_npc_regthar_deathgate`.
        if ctx.quest_status(player, QUEST_COUNTERATTACK) == world_core::quests::status::INCOMPLETE {
            ctx.send_gossip_menu(
                player,
                GOSSIP_TEXT_REGTHAR,
                &[GossipRow::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_KROMZAR,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 1,
                )],
            );
            true
        } else {
            false
        }
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: the "Where is Warlord Krom'zar?" option starts the event.
        if action != gossip_action::INFO_DEF + 1 {
            return;
        }
        ctx.close_gossip(player);
        ctx.script_text(SAY_START_REGTHAR, Some(player));
        self.start_event(ctx);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: `QuestAccept_npc_regthar_deathgate`.
        if quest == QUEST_COUNTERATTACK {
            ctx.script_text(SAY_START_REGTHAR, Some(player));
            self.start_event(ctx);
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: `SummonedCreatureJustDied` — record the fallen for respawn (or end on Krom'zar).
        match entry {
            NPC_HORDE_DEFENDER | NPC_HORDE_AXE_THROWER => {
                if let Some(index) = self.horde_slots.remove(&summon) {
                    // Speed the muster when the line is thinning. upstream: the `>3` check.
                    let delay = if self.killed_horde.len() > 3 {
                        RESPAWN_HORDE_FAST_MS
                    } else {
                        RESPAWN_HORDE_MS
                    };
                    self.killed_horde.push_back((index, delay));
                    if rand::rng().random::<bool>() {
                        ctx.script_text(SAY_DEFENDER, None);
                    }
                }
            }
            NPC_KOLKAR_INVADER | NPC_KOLKAR_STORMSEER => {
                if let Some(index) = self.kolkar_slots.remove(&summon) {
                    self.killed_kolkar.push_back((index, RESPAWN_KOLKAR_MS));
                    self.kolkar_kills += 1;
                }
            }
            NPC_WARLORD_KROMZAR => self.finish_event(ctx),
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if !self.started {
            return;
        }

        // upstream: the timeout check reads a timer that only winds down once Krom'zar is up, so it
        // is inert before then — replicated faithfully.
        if !self.kromzar_spawned && self.event_ms < diff {
            self.finish_event(ctx);
            return;
        }

        if self.kromzar_spawned {
            self.event_ms = self.event_ms.saturating_sub(diff);
            return;
        }

        // Kill quota reached — Warlord Krom'zar storms in with two bodyguards. upstream: the
        // `KILL_LIMIT` branch.
        if self.kolkar_kills >= KILL_LIMIT {
            ctx.summon_at(
                NPC_KOLKAR_INVADER,
                KROMZAR_SPAWNS[0],
                TempSpawn::corpse_timed(MUSTER_CORPSE_MS),
                None,
                None,
            );
            ctx.summon_at(
                NPC_WARLORD_KROMZAR,
                KROMZAR_SPAWNS[1],
                TempSpawn::corpse_timed(MUSTER_CORPSE_MS),
                None,
                None,
            );
            ctx.summon_at(
                NPC_KOLKAR_STORMSEER,
                KROMZAR_SPAWNS[2],
                TempSpawn::corpse_timed(MUSTER_CORPSE_MS),
                None,
                None,
            );
            self.kromzar_spawned = true;
            return;
        }

        // Refill one fallen post on each side as their timers come due.
        if let Some(index) = Self::respawn_front(&mut self.killed_horde, diff) {
            self.spawn_horde(ctx, index);
        }
        if let Some(index) = Self::respawn_front(&mut self.killed_kolkar, diff) {
            self.spawn_kolkar(ctx, index);
        }
    }
}

// ───────────────────────── npc_twiggy_flathead ─────────────────────────

/// The Affray. upstream: `QUEST_AFFRAY`.
const QUEST_AFFRAY: u32 = 1719;
/// The arena master, his challengers, and the finale. upstream: `NPC_TWIGGY` / `_AFFRAY_CHALLENGER`
/// / `_BIG_WILL`.
const NPC_TWIGGY: u32 = 6248;
const NPC_AFFRAY_CHALLENGER: u32 = 6240;
const NPC_BIG_WILL: u32 = 6238;

/// upstream: `SAY_BIG_WILL_READY` / `SAY_TWIGGY_BEGIN` / `_FRAY` / `_DOWN` / `_OVER`.
const SAY_BIG_WILL_READY: i32 = -1_000_123;
const SAY_TWIGGY_BEGIN: i32 = -1_000_124;
const SAY_TWIGGY_FRAY: i32 = -1_000_125;
const SAY_TWIGGY_DOWN: i32 = -1_000_126;
const SAY_TWIGGY_OVER: i32 = -1_000_127;

/// upstream: `FACTION_FRIENDLY` (waiting) / `_HOSTILE_WILL` / `_HOSTILE_CHALLENGER`.
const FACTION_FRIENDLY: u32 = 35;
const FACTION_HOSTILE_WILL: u32 = 32;
const FACTION_HOSTILE_CHALLENGER: u32 = 14;

/// upstream: `EMOTE_ONESHOT_ROAR`.
const TWIGGY_EMOTE_ROAR: u32 = 15;
/// upstream: `MAX_CHALLENGERS`.
const MAX_CHALLENGERS: usize = 6;
/// Twiggy's `on_query` start code (the area trigger asks `CanStartEvent`). Local to this port.
const QUERY_START_AFFRAY: u32 = 1;

/// Challenger muster points [0..5], Big Will's spawn [6] and ring-entry [7]. upstream:
/// `aAffrayChallengerLoc`.
const AFFRAY_LOC: [(f32, f32, f32, f32); 8] = [
    (-1683.0, -4326.0, 2.79, 0.00),
    (-1682.0, -4329.0, 2.79, 0.00),
    (-1683.0, -4330.0, 2.79, 0.00),
    (-1680.0, -4334.0, 2.79, 1.49),
    (-1674.0, -4326.0, 2.79, 3.49),
    (-1677.0, -4334.0, 2.79, 1.66),
    (-1713.79, -4342.09, 6.05, 6.15), // Big Will spawn
    (-1682.31, -4329.68, 2.78, 0.00), // Big Will ring-entry
];
/// Big Will's ring-entry move point id. upstream: `MovePoint(1, …)`.
const BIG_WILL_POINT: u32 = 1;

/// upstream: `npc_twiggy_flatheadAI` — the Affray (quest 1719). When an eligible player steps into
/// the arena, Twiggy summons six challengers who enter the fray one at a time (the next on a 25 s
/// timer or as soon as the last falls); once all six are down, Big Will strides in for the finale.
/// If the player dies or leaves, the leftover combatants are despawned and the arena resets.
#[derive(Default)]
pub struct TwiggyFlatheadAi {
    /// upstream: `m_bIsEventInProgress`.
    in_progress: bool,
    /// upstream: `m_uiEventTimer` / `m_uiChallengerCount` / `m_uiStep`.
    event_ms: u32,
    challenger_count: usize,
    step: u8,
    /// upstream: `m_playerGuid` / `m_bigWillGuid` / `m_vAffrayChallengerGuidsVector`.
    player: Option<ObjectGuid>,
    big_will: Option<ObjectGuid>,
    challengers: Vec<ObjectGuid>,
}

impl TwiggyFlatheadAi {
    /// upstream: `Reset` — back to the idle, ready-to-start state.
    fn reset_event(&mut self) {
        self.in_progress = false;
        self.event_ms = 1000;
        self.challenger_count = 0;
        self.step = 0;
        self.player = None;
        self.big_will = None;
        self.challengers.clear();
    }

    /// upstream: `FailEvent` — the player bailed or died; clear the field and reset.
    fn fail_event(&mut self, ctx: &mut ScriptCtx<'_>) {
        if let Some(will) = self.big_will {
            ctx.despawn_creature_after(will, 0);
        }
        for &challenger in &self.challengers {
            ctx.despawn_creature_after(challenger, 0);
        }
        self.reset_event();
    }

    /// upstream: `SetChallengers` — summon the six challengers at their muster points.
    fn summon_challengers(ctx: &mut ScriptCtx<'_>) {
        for &point in AFFRAY_LOC.iter().take(MAX_CHALLENGERS) {
            ctx.summon_at(
                NPC_AFFRAY_CHALLENGER,
                point,
                TempSpawn::timed_ooc_or_dead(600_000),
                None,
                None,
            );
        }
    }

    /// upstream: `SetChallengerReady` — turn one challenger hostile and send it at the player.
    fn ready_challenger(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        challenger: ObjectGuid,
        player: ObjectGuid,
    ) {
        ctx.set_creature_faction(challenger, FACTION_HOSTILE_CHALLENGER);
        ctx.creature_emote(challenger, TWIGGY_EMOTE_ROAR);
        self.challenger_count += 1;
        ctx.start_attack(challenger, player);
    }
}

impl CreatureScript for TwiggyFlatheadAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.reset_event();
    }

    fn on_query(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) -> bool {
        // upstream: `CanStartEvent` — the area trigger hands off the entering player, and learns
        // whether the event was free to start for them.
        if event != QUERY_START_AFFRAY || self.in_progress {
            return false;
        }
        ctx.script_text(SAY_TWIGGY_BEGIN, Some(sender));
        self.player = Some(sender);
        self.in_progress = true;
        true
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: `JustSummoned` — challengers wait friendly; Big Will marches into the ring.
        if entry == NPC_BIG_WILL {
            self.big_will = Some(summon);
            ctx.set_creature_faction(summon, FACTION_FRIENDLY);
            let (x, y, z, _) = AFFRAY_LOC[7];
            ctx.move_summon_to(summon, x, y, z, BIG_WILL_POINT);
        } else {
            ctx.set_creature_faction(summon, FACTION_FRIENDLY);
            ctx.creature_emote(summon, TWIGGY_EMOTE_ROAR);
            self.challengers.push(summon);
        }
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point_id: u32,
    ) {
        // upstream: `SummonedMovementInform` — Big Will reaches the ring and turns hostile.
        if point_id == BIG_WILL_POINT && self.big_will == Some(summon) {
            ctx.set_creature_faction(summon, FACTION_HOSTILE_WILL);
            // The facing-to-player is cosmetic; no foreign set-facing verb exists.
            ctx.creature_text(summon, SAY_BIG_WILL_READY, self.player);
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: `SummonedCreatureJustDied`.
        if entry == NPC_BIG_WILL {
            ctx.script_text(SAY_TWIGGY_OVER, None);
            self.reset_event();
        } else {
            let _ = summon;
            ctx.script_text(SAY_TWIGGY_DOWN, None);
            // Bring the next challenger in 15 s after this one falls.
            self.event_ms = 15_000;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if !self.in_progress {
            return;
        }
        if self.event_ms > diff {
            self.event_ms -= diff;
            return;
        }

        // The player must still be present and alive, or the arena resets.
        let Some(player) = self.player else {
            self.fail_event(ctx);
            return;
        };
        if ctx.unit_health(player) == 0 {
            self.fail_event(ctx);
            return;
        }

        match self.step {
            // Summon the challengers, then wait for them to take their corners.
            0 => {
                Self::summon_challengers(ctx);
                self.event_ms = 5000;
                self.step = 1;
            }
            // Send the next challenger into the fray.
            1 => {
                ctx.script_text(SAY_TWIGGY_FRAY, None);
                let Some(&challenger) = self.challengers.get(self.challenger_count) else {
                    self.fail_event(ctx); // the summon went missing — should not happen
                    return;
                };
                self.ready_challenger(ctx, challenger, player);
                if self.challenger_count == MAX_CHALLENGERS {
                    self.step = 2;
                    self.event_ms = 5000;
                } else {
                    self.event_ms = 25_000;
                }
            }
            // All challengers beaten — Big Will enters.
            2 => {
                ctx.summon_at(
                    NPC_BIG_WILL,
                    AFFRAY_LOC[6],
                    TempSpawn::timed_ooc_or_dead(300_000),
                    None,
                    None,
                );
                self.event_ms = 15_000;
                self.step = 3;
            }
            _ => self.event_ms = 5000,
        }
    }
}

/// `at_twiggy_flathead` (areatrigger 522): stepping into the arena while on the Affray starts
/// Twiggy's event. upstream: `AreaTrigger_at_twiggy_flathead`.
pub struct AtTwiggyFlathead;

impl AreaTriggerScript for AtTwiggyFlathead {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // Only a living, non-GM player on the Affray may go on to the trigger's explore credit, and
        // only when Twiggy is at hand and free to start the event for them; every refusal reports
        // the crossing handled, which withholds that credit. upstream:
        // `AreaTrigger_at_twiggy_flathead` — `return false; // ok to let mangos process further`.
        if !ctx.is_alive(player)
            || ctx.is_gamemaster(player)
            || ctx.quest_status(player, QUEST_AFFRAY) != world_core::quests::status::INCOMPLETE
        {
            return true;
        }
        let Some(twiggy) = ctx.nearest_creature(NPC_TWIGGY, 30.0) else {
            return true;
        };
        !ctx.query(twiggy, QUERY_START_AFFRAY)
    }
}

// ───────────────────────────── npc_polly ─────────────────────────────

/// Polly's two squawk lines, both `broadcast_text` ids (positive `DoScriptText` args). upstream:
/// `SAY_CRACKER` / `SAY_SQUAWK`.
const POLLY_SAY_CRACKER: u32 = 3167;
const POLLY_SAY_SQUAWK: u32 = 3165;

/// upstream: `npc_pollyAI` — the cracker-addled parrot squawks both lines once, the first time she
/// is pulled into combat, then stays quiet.
#[derive(Default)]
pub struct PollyAi {
    /// upstream: `b_text` — the one-shot guard.
    spoke: bool,
}

impl CreatureScript for PollyAi {
    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: Aggro — fire both lines exactly once.
        if self.spoke {
            return;
        }
        self.spoke = true;
        ctx.broadcast_text(POLLY_SAY_CRACKER, None);
        ctx.broadcast_text(POLLY_SAY_SQUAWK, None);
    }
}

// ──────────────────── npc_mission_possible_but_not_probable ────────────────────

/// The Mutated Venture Co. Drone's counter to Garrote/Ambush and the Patroller's counter to
/// Rupture. upstream: `SPELL_JUGGLER_VEIN_RUPTURE` / `SPELL_LUNG_PUNCTURE`. (Gallywix's Decimate
/// and the Lookout's Slush counters live above as their own per-entry scripts.)
const SPELL_JUGGLER_VEIN_RUPTURE: u32 = 10265;
const SPELL_LUNG_PUNCTURE: u32 = 10266;
/// Rogue family masks (`SpellClassMask.h` CM0): Garrote (`CF_ROGUE_GARROTE`, bit 8) and Ambush
/// (`CF_ROGUE_AMBUSH`, bit 9) for the drone; Rupture (`CF_ROGUE_RUPTURE`, bit 20) for the patroller.
const ROGUE_MASK_GARROTE_OR_AMBUSH: u64 = 0x0000_0000_0000_0300;
const ROGUE_MASK_RUPTURE: u64 = 0x0000_0000_0010_0000;

/// upstream: `npc_mission_possible_but_not_probableAI` (the drone branch) — the Mutated Venture Co.
/// Drone (7310) ruptures the vein of any rogue who opens on it with Garrote or Ambush.
pub struct MutatedVentureCoDroneAi;

impl CreatureScript for MutatedVentureCoDroneAi {
    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — counter any rank of Garrote/Ambush with Juggler Vein Rupture.
        if ctx.spell_in_family(spell, SPELLFAMILY_ROGUE, ROGUE_MASK_GARROTE_OR_AMBUSH) {
            // upstream: `DoCastSpellIfCan(m_creature, spellId)`.
            let me = ctx.me();
            ctx.cast_with_flags(Some(me), SPELL_JUGGLER_VEIN_RUPTURE, 0);
        }
    }
}

/// upstream: `npc_mission_possible_but_not_probableAI` (the patroller branch) — the Venture Co.
/// Patroller (7308) punctures the lung of any rogue who Ruptures it.
pub struct VentureCoPatrollerAi;

impl CreatureScript for VentureCoPatrollerAi {
    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — counter any rank of Rupture with Lung Puncture.
        if ctx.spell_in_family(spell, SPELLFAMILY_ROGUE, ROGUE_MASK_RUPTURE) {
            // upstream: `DoCastSpellIfCan(m_creature, spellId)`.
            let me = ctx.me();
            ctx.cast_with_flags(Some(me), SPELL_LUNG_PUNCTURE, 0);
        }
    }
}

// ───────────────────────────── npc_sarilus_foulborne ─────────────────────────────

/// upstream: the Sarilus `enum` — the elemental-summon spell, the two passives the summons self-cast,
/// and his combat Frostbolt.
const SPELL_SARILUS_ELEMENTALS: u32 = 6490;
const SPELL_SARILUS_ELEMENTALS_PASSIVE: u32 = 6488;
const SPELL_FEED_SARILUS_PASSIVE: u32 = 6498;
const SPELL_SARILUS_FROSTBOLT: u32 = 20806;

/// The initial elementals-summon cooldown. upstream: `urand(1500, 9000)`.
fn sarilus_initial_elementals_ms() -> u32 {
    rand::rng().random_range(1500..=9000)
}

/// The (re)roll of the Frostbolt cooldown. upstream: `urand(3500, 4500)`.
fn sarilus_frostbolt_ms() -> u32 {
    rand::rng().random_range(3500..=4500)
}

/// upstream: `npc_sarilus_foulborneAI` — Sarilus Foulborne (3986) summons his elementals on a
/// recurring timer and frostbolts his victim, each summon self-applying the two passive auras.
#[derive(Default)]
pub struct SarilusFoulborneAi {
    /// upstream: `m_uiElementalsTimer` / `m_uiFrostboltTimer`.
    elementals_ms: u32,
    frostbolt_ms: u32,
}

impl CreatureScript for SarilusFoulborneAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — randomised initial cooldowns.
        self.elementals_ms = sarilus_initial_elementals_ms();
        self.frostbolt_ms = sarilus_frostbolt_ms();
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // upstream: JustSummoned — each elemental self-casts the two passives.
        // upstream: `pSummoned->CastSpell(pSummoned, …, true)` ×2.
        ctx.creature_cast_triggered_at_self(summon, SPELL_SARILUS_ELEMENTALS_PASSIVE);
        ctx.creature_cast_triggered_at_self(summon, SPELL_FEED_SARILUS_PASSIVE);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — only acts in combat.
        let Some(victim) = ctx.victim() else {
            return;
        };

        if self.elementals_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_SARILUS_ELEMENTALS) {
                self.elementals_ms = 9000;
            }
        } else {
            self.elementals_ms -= diff;
        }

        if self.frostbolt_ms <= diff {
            if ctx.cast(victim, SPELL_SARILUS_FROSTBOLT) {
                self.frostbolt_ms = sarilus_frostbolt_ms();
            }
        } else {
            self.frostbolt_ms -= diff;
        }
    }
}

// ───────────────────────── event_the_principle_source ─────────────────────────

/// The Burning Blade Toxicologists summoned by The Principle Source. upstream:
/// `NPC_BURNING_BLADE_TOXICOLOGIST`.
const NPC_BURNING_BLADE_TOXICOLOGIST: u32 = 12319;
/// upstream: `TEMPSUMMON_TIMED_OR_DEAD_DESPAWN, 2*MINUTE*IN_MILLISECONDS`.
const TOXICOLOGIST_DESPAWN_MS: u32 = 2 * 60 * 1000;
/// upstream: the `Toxicologist[]` spawn table.
const TOXICOLOGIST_SPAWNS: [(f32, f32, f32, f32); 3] = [
    (331.52, -2270.94, 242.21, 5.15),
    (332.09, -2291.26, 241.86, 1.05),
    (345.97, -2282.66, 241.77, 3.16),
];

/// `event_the_principle_source` (event 5246, sent by the player's "Draw Water Sample" spell 19565):
/// summons three Burning Blade Toxicologists that immediately turn on the player. upstream:
/// `ProcessEventId_event_the_principle_source` — the source is the casting player.
///
/// The C++ handler returns `true`, so the engine does *not* also run the event's default
/// `dbscripts_on_event` row (which summons one extra, passive toxicologist). This handler mirrors
/// that by reporting [`suppresses_default`](EventScript::suppresses_default) — otherwise a fourth
/// toxicologist would spawn alongside the three native ones.
pub struct EventThePrincipleSource;

impl EventScript for EventThePrincipleSource {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        let player = ctx.source();
        if !player.is_player() {
            return;
        }
        for &point in &TOXICOLOGIST_SPAWNS {
            ctx.summon_at(
                NPC_BURNING_BLADE_TOXICOLOGIST,
                point,
                TempSpawn::timed(TOXICOLOGIST_DESPAWN_MS),
                Some(player),
                None,
            );
        }
    }

    fn suppresses_default(&self) -> bool {
        // upstream: `ProcessEventId_event_the_principle_source` returns `true`, stopping the DB
        // event-script's redundant passive toxicologist.
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ROGUE_MASK_AMBUSH, ROGUE_MASK_EVISCERATE, sarilus_frostbolt_ms,
        sarilus_initial_elementals_ms,
    };

    /// Gallywix answers only Ambush and the Lookout only Eviscerate. Every rogue melee ability
    /// in 1.12 carries family bit `0x80_0000`, so upstream's whole-value masks (`0x80_0200`,
    /// `0x82_0000`) matched Backstab, Sinister Strike, Hemorrhage and each other's spell too. Fixed
    /// here, see `UPSTREAM_BUGS.md` (The Venture Co. counters answer every rogue strike). The
    /// `spellfamilyflags` below are the live `vanilla.spell_template` values, the same on every rank.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/the_barrens.cpp`
    /// `npc_gallywixAI::DamageTaken` / `npc_venture_co_lookoutAI::DamageTaken`
    #[test]
    fn the_venture_co_counters_answer_only_their_own_rogue_ability() {
        // Arrange: family flags by spell (Ambush 8676, Eviscerate 2098, Backstab 53, Sinister
        // Strike 1752, Hemorrhage 16511).
        const AMBUSH: u64 = 0x80_0200;
        const EVISCERATE: u64 = 0x82_0000;
        const BACKSTAB: u64 = 0x80_0004;
        const SINISTER_STRIKE: u64 = 0x80_0002;
        const HEMORRHAGE: u64 = 0x280_0000;
        let fits = |mask: u64, flags: u64| mask & flags != 0;

        // Act / Assert
        assert!(fits(ROGUE_MASK_AMBUSH, AMBUSH));
        assert!(fits(ROGUE_MASK_EVISCERATE, EVISCERATE));
        for (name, flags) in [
            ("Eviscerate", EVISCERATE),
            ("Backstab", BACKSTAB),
            ("Sinister Strike", SINISTER_STRIKE),
            ("Hemorrhage", HEMORRHAGE),
        ] {
            assert!(
                !fits(ROGUE_MASK_AMBUSH, flags),
                "Gallywix Decimates a {name}"
            );
        }
        for (name, flags) in [
            ("Ambush", AMBUSH),
            ("Backstab", BACKSTAB),
            ("Sinister Strike", SINISTER_STRIKE),
            ("Hemorrhage", HEMORRHAGE),
        ] {
            assert!(
                !fits(ROGUE_MASK_EVISCERATE, flags),
                "the Lookout Slushes a {name}"
            );
        }
    }

    #[test]
    fn sarilus_initial_elementals_timer_stays_within_the_reference_window() {
        // Arrange / Act / Assert: upstream urand(1500, 9000), inclusive.
        for _ in 0..10_000 {
            let t = sarilus_initial_elementals_ms();
            assert!(
                (1_500..=9_000).contains(&t),
                "elementals timer {t} outside [1500, 9000]"
            );
        }
    }

    #[test]
    fn sarilus_frostbolt_timer_stays_within_the_reference_window() {
        // Arrange / Act / Assert: upstream urand(3500, 4500), inclusive.
        for _ in 0..10_000 {
            let t = sarilus_frostbolt_ms();
            assert!(
                (3_500..=4_500).contains(&t),
                "frostbolt timer {t} outside [3500, 4500]"
            );
        }
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{GallywixAi, SPELL_DECIMATE};
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT_CASTER};
    use world_core::world::testkit::ScriptHarness;

    /// A dummy aura on its own caster with a visual, so its `SMSG_SPELL_GO` reaches clients;
    /// `exclude` adds `SPELL_ATTR_EX_EXCLUDE_CASTER` so a cast that NAMES the caster is refused.
    fn self_aura(id: u32, exclude: bool) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        spell.apply_aura = [4, 0, 0]; // SPELL_AURA_DUMMY
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        spell.spell_visual = 1;
        if exclude {
            spell.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        }
        spell
    }

    /// Gallywix answers an Ambush with `m_creature->CastSpell(nullptr, SPELL_DECIMATE, …)`: the cast
    /// names no unit.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/the_barrens.cpp` (:695)
    #[tokio::test]
    async fn gallywixs_decimate_names_no_unit() {
        // Arrange: Ambush (rank 1) as the hit spell — rogue family, Ambush mask bit 9.
        const AMBUSH: u32 = 8_676;
        let mut ambush = SpellTemplate::test_zeroed();
        ambush.id = AMBUSH;
        ambush.family_name = 8; // SPELLFAMILY_ROGUE
        ambush.family_flags = 0x200;
        let mut map = ScriptHarness::new().with_spells([ambush, self_aura(SPELL_DECIMATE, false)]);
        let rogue = map.spawn_player();
        let gallywix = map.spawn_creature(7_288, |_| {});
        let _ = map.spell_go_targets(rogue, SPELL_DECIMATE);

        // Act
        world_core::scripts::CreatureScript::spell_hit(
            &mut GallywixAi,
            &mut map.ctx(gallywix),
            rogue,
            AMBUSH,
        );

        // Assert
        assert_eq!(
            map.spell_go_targets(rogue, SPELL_DECIMATE),
            vec![(gallywix.raw(), 0, None)]
        );
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// `SMSG_SPELL_START`: an untriggered cast announces itself; a triggered one goes off
    /// unannounced.
    const SMSG_SPELL_START: u16 = 0x0131;

    /// A self aura, so a cast of it has something to land.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// Whether `observer` saw a cast start since the last read (draining its queue).
    fn announced(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
        map.sent_opcodes(observer).contains(&SMSG_SPELL_START)
    }

    /// The Venture Co. drone's and patroller's rogue counters are untriggered casts.
    /// upstream: `npc_mission_possible_but_not_probableAI::SpellHit` (`DoCastSpellIfCan(m_creature,
    /// spellId)`)
    #[tokio::test]
    async fn the_venture_co_counters_are_untriggered() {
        let rogue_spell = |id: u32, mask: u64| {
            let mut spell = self_aura(id);
            spell.family_name = SPELLFAMILY_ROGUE;
            spell.family_flags = mask;
            spell
        };
        let mut map = ScriptHarness::new().with_spells([
            self_aura(SPELL_JUGGLER_VEIN_RUPTURE),
            self_aura(SPELL_LUNG_PUNCTURE),
            rogue_spell(703, ROGUE_MASK_GARROTE_OR_AMBUSH),
            rogue_spell(1943, ROGUE_MASK_RUPTURE),
        ]);
        let player = map.spawn_player();
        let drone = map.spawn_creature(7_310, |_| {});
        let patroller = map.spawn_creature(7_308, |_| {});
        let _ = map.sent_opcodes(player);

        MutatedVentureCoDroneAi.spell_hit(&mut map.ctx(drone), player, 703);
        assert!(announced(&mut map, player), "Juggler Vein Rupture");

        VentureCoPatrollerAi.spell_hit(&mut map.ctx(patroller), player, 1943);
        assert!(announced(&mut map, player), "Lung Puncture");
    }
}
