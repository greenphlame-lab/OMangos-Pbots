//! Dustwallow Marsh: Morokk's Challenge (a duel-escort), Stinky's Escape (a bogbean-gathering
//! escort), Ogron's "Questioning Reethe" (the staged interrogation), Private Hendel (the Missing
//! Diplomat brawl), and Combat Master Szigeti's Theramore sparring exhibition.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`
//! [`npc_morokkAI`], [`npc_stinky_ignatzAI`], [`npc_ogronAI`], [`npc_private_hendelAI`],
//! [`npc_theramore_spar_controller`].

use std::collections::VecDeque;

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{
    AreaTriggerScript, CreatureScript, GossipRow, gossip_action, gossip_icon, gossip_sender,
};
use world_core::world::{
    EscortStart, EventCtx, ScriptCtx, TEMPFACTION_RESTORE_COMBAT_STOP, TEMPFACTION_RESTORE_RESPAWN,
    TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TempSpawn,
};

/// `REACT_PASSIVE` / `_AGGRESSIVE`. upstream: CreatureAI.h.
const REACT_PASSIVE: u8 = 0;
const REACT_AGGRESSIVE: u8 = 2;

// ───────────────────────────── npc_morokk ─────────────────────────────

/// Challenge to a Duel. upstream: `QUEST_CHALLENGE_MOROKK`.
const QUEST_CHALLENGE_MOROKK: u32 = 1173;
/// upstream: `SAY_MOROKK_CHALLENGE` / `SAY_MOROKK_SCARED`.
const SAY_MOROKK_CHALLENGE: i32 = -1_000_499;
const SAY_MOROKK_SCARED: i32 = -1_000_500;
/// upstream: `FACTION_MOROKK_HOSTILE` / `FACTION_MOROKK_RUNNING` / `FACTION_MOROKK_SPAWN`.
const FACTION_MOROKK_HOSTILE: u32 = 168;
const FACTION_MOROKK_RUNNING: u32 = 35;
const FACTION_MOROKK_SPAWN: u32 = 29;
/// He challenges within this range and yields at this health. upstream: the `70` and `30.0f`.
const MOROKK_CHALLENGE_RANGE: f32 = 70.0;
const MOROKK_YIELD_PCT: f32 = 0.30;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;

/// upstream: `npc_morokkAI` — the Brackenwall bruiser escorts the player out, then turns and
/// duels them; at 30% health he yields and the quest completes. Adaptation: the
/// `JustReachedHome` flee-fail (player runs away → Morokk leashes home → quest fails) relies
/// on the escort runtime's player-range fail rather than a separate leash hook.
#[derive(Default)]
pub struct MorokkAi {
    /// The duel is on (paused at the challenge point). upstream: `STATE_ESCORT_PAUSED` use.
    challenging: bool,
    /// He has yielded; don't re-challenge. upstream: `m_bIsSuccess`.
    yielded: bool,
}

impl CreatureScript for MorokkAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: JustRespawned restores the spawn faction.
        if !ctx.is_escorting() {
            self.challenging = false;
            self.yielded = false;
            ctx.set_faction(FACTION_MOROKK_SPAWN);
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_morokk — a run escort to the challenge point
        // (`Start(true, pPlayer, pQuest)`).
        if quest == QUEST_CHALLENGE_MOROKK {
            ctx.start_escort_with(Some(player), quest, 0, EscortStart::RUN);
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached(1) pauses for the challenge.
        if point_id == 1 {
            ctx.set_escort_paused(true);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        if ctx.victim().is_some() {
            // Fighting: yield at 30% — reward, go passive, flee.
            // upstream: the GetHealthPercent() <= 30 block.
            if self.challenging && !self.yielded && ctx.health_pct() <= MOROKK_YIELD_PCT {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_CHALLENGE_MOROKK);
                }
                ctx.set_faction(FACTION_MOROKK_RUNNING);
                ctx.stop_combat();
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
                ctx.set_react_state(REACT_PASSIVE);
                ctx.script_text(SAY_MOROKK_SCARED, None);
                ctx.set_escort_paused(false);
                self.yielded = true;
                self.challenging = false;
            }
            return;
        }
        // Out of combat at the challenge point: start the duel when the player is near.
        // upstream: the STATE_ESCORT_PAUSED branch.
        if self.yielded || self.challenging {
            return;
        }
        let Some(player) = ctx.escort_player() else {
            return;
        };
        if ctx.within_dist(player, MOROKK_CHALLENGE_RANGE) {
            self.challenging = true;
            ctx.script_text(SAY_MOROKK_CHALLENGE, Some(player));
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
            ctx.set_react_state(REACT_AGGRESSIVE);
            ctx.set_faction(FACTION_MOROKK_HOSTILE);
            ctx.attack(player);
        }
    }
}

// ───────────────────────────── npc_stinky_ignatz ─────────────────────────────

/// Stinky's Escape (Alliance 1222 / Horde 1270). upstream: `QUEST_ID_STINKYS_ESCAPE_*`.
const QUEST_STINKY_ALLIANCE: u32 = 1222;
const QUEST_STINKY_HORDE: u32 = 1270;
/// upstream: the `SAY_STINKY_*` `script_texts` (aggro lines `_AGGRO_1.._4`).
const SAY_STINKY_BEGIN: i32 = -1_000_958;
const SAY_STINKY_FIRST_STOP: i32 = -1_000_959;
const SAY_STINKY_SECOND_STOP: i32 = -1_001_141;
const SAY_STINKY_THIRD_STOP_1: i32 = -1_001_142;
const SAY_STINKY_THIRD_STOP_2: i32 = -1_001_143;
const SAY_STINKY_THIRD_STOP_3: i32 = -1_001_144;
const SAY_STINKY_PLANT_GATHERED: i32 = -1_001_145;
const SAY_STINKY_END: i32 = -1_000_962;
const SAY_STINKY_END_EMOTE: i32 = -1_010_032;
/// The four aggro lines (non-contiguous ids); the last is aimed at the attacker.
const SAY_STINKY_AGGRO: [i32; 4] = [-1_000_960, -1_000_961, -1_001_146, -1_001_147];
/// The bogbean plant he gathers. upstream: `GO_BOGBEAN_PLANT`.
const GO_BOGBEAN_PLANT: u32 = 20_939;
/// `EMOTE_STATE_USESTANDING` (the gathering pose) / clear. upstream: SharedDefines.h.
const EMOTE_STATE_USESTANDING: u32 = 69;
const EMOTE_STATE_NONE: u32 = 0;
/// `FACTION_ESCORT_N_NEUTRAL_PASSIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_N_NEUTRAL_PASSIVE: u32 = 113;
/// `UNIT_STAND_STATE_STAND`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;
/// How near the bogbean plant must be to face it. upstream: `DEFAULT_VISIBILITY_DISTANCE`.
const BOGBEAN_REACH: f32 = 90.0;

/// upstream: `npc_stinky_ignatzAI` — the alchemist escorted to a bogbean plant in the marsh,
/// narrating at stops; he gathers the plant near the end and finishes. Adaptation: the live
/// `GameObject::Use` on the plant is a gather animation only — ported as the standing-use
/// emote + the "plant gathered" line (the GO is not consumed).
#[derive(Default)]
pub struct StinkyIgnatzAi {
    /// The plant he found at the third stop, faced for the gather. upstream: `m_bogbeanPlantGuid`.
    plant: Option<ObjectGuid>,
}

impl CreatureScript for StinkyIgnatzAi {
    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — one of four lines (the last aimed at the attacker).
        let (line, target) = match rand::rng().random_range(0..4_u32) {
            0 => (SAY_STINKY_AGGRO[0], None),
            1 => (SAY_STINKY_AGGRO[1], None),
            2 => (SAY_STINKY_AGGRO[2], None),
            _ => (SAY_STINKY_AGGRO[3], Some(who)),
        };
        ctx.script_text(line, target);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → SendAIEvent(START_ESCORT).
        if quest != QUEST_STINKY_ALLIANCE && quest != QUEST_STINKY_HORDE {
            return;
        }
        ctx.script_text(SAY_STINKY_BEGIN, None);
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(
            FACTION_ESCORT_N_NEUTRAL_PASSIVE,
            TEMPFACTION_RESTORE_RESPAWN,
        );
        ctx.set_stand_state(STAND_STATE_STAND);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            6 => ctx.script_text(SAY_STINKY_FIRST_STOP, None),
            11 => ctx.script_text(SAY_STINKY_SECOND_STOP, None),
            25 => ctx.script_text(SAY_STINKY_THIRD_STOP_1, None),
            26 => {
                ctx.script_text(SAY_STINKY_THIRD_STOP_2, None);
                if let Some(plant) = ctx.nearest_gameobject_guid(GO_BOGBEAN_PLANT, BOGBEAN_REACH) {
                    self.plant = Some(plant);
                }
            }
            27 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_STINKY_THIRD_STOP_3, Some(player));
                }
            }
            30 => ctx.set_emote_state(EMOTE_STATE_USESTANDING),
            31 => ctx.script_text(SAY_STINKY_PLANT_GATHERED, None),
            40 => {
                if let Some(player) = ctx.escort_player() {
                    // The two faction-specific quests share the path; credit whichever the
                    // player carries (the runtime increments only a matching objective).
                    ctx.complete_quest_event(player, QUEST_STINKY_ALLIANCE);
                    ctx.complete_quest_event(player, QUEST_STINKY_HORDE);
                    ctx.script_text(SAY_STINKY_END, Some(player));
                }
            }
            41 => ctx.script_text(SAY_STINKY_END_EMOTE, None),
            _ => {}
        }
    }

    fn waypoint_start(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointStart(31) — gather the plant, clear the pose.
        if point_id == 31 {
            self.plant = None;
            ctx.set_emote_state(EMOTE_STATE_NONE);
        }
    }
}

// ───────────────────────────── npc_ogron ─────────────────────────────

/// upstream: the `npc_ogron` enum.
const QUEST_QUESTIONING: u32 = 1273;
const NPC_REETHE: u32 = 4980;
const NPC_CALDWELL: u32 = 5046;
const NPC_HALLAN: u32 = 5045;
const NPC_SKIRMISHER: u32 = 5044;
const SPELL_FAKE_SHOT: u32 = 7105;
/// `FACTION_GENERIC_FRIENDLY` / `FACTION_THERAMORE_HOSTILE` (Theramore) / the escort faction. upstream: enums.
const FACTION_GENERIC_FRIENDLY: u32 = 35;
const FACTION_THERAMORE_HOSTILE: u32 = 151;
const FACTION_ESCORT_N_FRIEND_PASSIVE: u32 = 290;
/// upstream: the `SAY_OGR_*` / `EMOTE_OGR_*` `script_texts` (chronological).
const SAY_OGR_START: i32 = -1_000_452;
const SAY_OGR_SPOT: i32 = -1_000_453;
const SAY_OGR_RET_WHAT: i32 = -1_000_454;
const SAY_OGR_RET_SWEAR: i32 = -1_000_455;
const SAY_OGR_REPLY_RET: i32 = -1_000_456;
const SAY_OGR_RET_TAKEN: i32 = -1_000_457;
const SAY_OGR_TELL_FIRE: i32 = -1_000_458;
const SAY_OGR_RET_NOCLOSER: i32 = -1_000_459;
const SAY_OGR_RET_NOFIRE: i32 = -1_000_460;
const SAY_OGR_RET_HEAR: i32 = -1_000_461;
const SAY_OGR_CAL_FOUND: i32 = -1_000_462;
const SAY_OGR_CAL_MERCY: i32 = -1_000_463;
const SAY_OGR_HALL_GLAD: i32 = -1_000_464;
const EMOTE_OGR_RET_ARROW: i32 = -1_000_465;
const SAY_OGR_RET_ARROW: i32 = -1_000_466;
const SAY_OGR_CAL_CLEANUP: i32 = -1_000_467;
const SAY_OGR_NODIE: i32 = -1_000_468;
const SAY_OGR_SURVIVE: i32 = -1_000_469;
const SAY_OGR_RET_LUCKY: i32 = -1_000_470;
const SAY_OGR_THANKS: i32 = -1_000_471;
/// Lieutenant Caldwell's interrogation stand. upstream: `m_afMoveTo` (the guests' destination —
/// they are summoned here rather than walked in from `m_afSpawn`, which is cosmetic staging).
const GUEST_STAND: (f32, f32, f32) = (-3_371.415, -3_212.18, 34.21);
/// The Theramore party despawns five minutes out. upstream: `TEMPSPAWN_TIMED_OOC_OR_DEAD, 300000`.
const GUEST_DESPAWN_MS: u32 = 300_000;
/// The interrogation's per-beat cadence. upstream: `m_uiGlobalTimer = 5000`.
const BEAT_MS: u32 = 5000;

/// upstream: `npc_ogronAI` — an escort that pauses at Reethe to stage the Theramore
/// interrogation: a timed dialogue between Ogron, the captured Lieutenant Reethe, and a
/// summoned party (Caldwell + Hallan + two Skirmishers) who arrive friendly, fake-shoot
/// Reethe to silence him, then turn on Ogron. Surviving the ambush completes the quest.
#[derive(Default)]
pub struct OgronAi {
    /// The interrogation is running (paused at waypoint 12). upstream: the paused-update block.
    active: bool,
    /// The linear beat counter (0..14). upstream: `m_uiPhaseCounter` + `m_uiPhase`.
    step: u32,
    step_ms: u32,
    /// Holds the beat counter while the ambush is fought. upstream: `PHASE_FIGHT`.
    fighting: bool,
    /// The captured lieutenant (a world spawn, found at the pause). upstream: `GetCreature`.
    reethe: Option<ObjectGuid>,
    caldwell: Option<ObjectGuid>,
    hallan: Option<ObjectGuid>,
    /// The four summoned guests, for the turn-hostile. upstream: `lCreatureList` (minus Reethe).
    guests: Vec<ObjectGuid>,
    guests_alive: u8,
}

impl OgronAi {
    /// Speaks `text` as Reethe if it is present (it may have wandered/died). upstream: the
    /// `if (Creature* pReethe = GetCreature(NPC_REETHE))` guards.
    fn reethe_says(&mut self, ctx: &mut ScriptCtx<'_>, text: i32) {
        if let Some(reethe) = self.reethe {
            ctx.creature_text(reethe, text, None);
        }
    }

    /// Summons the Theramore party at the interrogation stand. upstream: the four
    /// `SummonCreature` calls (here at the destination, not walked in from the spawn).
    fn summon_guests(ctx: &mut ScriptCtx<'_>) {
        let (x, y, z) = GUEST_STAND;
        // Caldwell centre; the others fan a half-yard off (upstream's MoveFollow offsets).
        let spots = [
            (NPC_CALDWELL, x, y),
            (NPC_HALLAN, x, y - 0.5),
            (NPC_SKIRMISHER, x + 0.5, y),
            (NPC_SKIRMISHER, x, y + 0.5),
        ];
        for &(entry, sx, sy) in &spots {
            ctx.summon_at(
                entry,
                (sx, sy, z, 0.0),
                TempSpawn::timed_ooc_or_dead(GUEST_DESPAWN_MS),
                None,
                None,
            );
        }
    }

    /// The guests drop their disguise and set on Ogron. upstream: `DoStartAttackMe`.
    fn start_ambush(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        for guest in self.guests.clone() {
            ctx.set_creature_faction(guest, FACTION_THERAMORE_HOSTILE);
            ctx.start_attack(guest, me);
        }
    }

    /// Runs one interrogation beat. upstream: the `m_uiPhaseCounter` switch.
    fn run_beat(&mut self, ctx: &mut ScriptCtx<'_>) {
        match self.step {
            0 => self.reethe_says(ctx, SAY_OGR_RET_SWEAR),
            1 => ctx.script_text(SAY_OGR_REPLY_RET, None),
            2 => self.reethe_says(ctx, SAY_OGR_RET_TAKEN),
            3 => {
                ctx.script_text(SAY_OGR_TELL_FIRE, None);
                self.reethe_says(ctx, SAY_OGR_RET_NOCLOSER);
            }
            4 => self.reethe_says(ctx, SAY_OGR_RET_NOFIRE),
            5 => {
                self.reethe_says(ctx, SAY_OGR_RET_HEAR);
                Self::summon_guests(ctx);
            }
            6 => {
                if let Some(caldwell) = self.caldwell {
                    ctx.creature_text(caldwell, SAY_OGR_CAL_FOUND, None);
                }
            }
            7 => {
                if let Some(caldwell) = self.caldwell {
                    ctx.creature_text(caldwell, SAY_OGR_CAL_MERCY, None);
                }
            }
            8 => {
                if let (Some(hallan), Some(reethe)) = (self.hallan, self.reethe) {
                    ctx.creature_text(hallan, SAY_OGR_HALL_GLAD, None);
                    ctx.creature_cast(hallan, reethe, SPELL_FAKE_SHOT);
                }
            }
            9 => {
                self.reethe_says(ctx, EMOTE_OGR_RET_ARROW);
                self.reethe_says(ctx, SAY_OGR_RET_ARROW);
            }
            10 => {
                if let Some(caldwell) = self.caldwell {
                    ctx.creature_text(caldwell, SAY_OGR_CAL_CLEANUP, None);
                }
                ctx.script_text(SAY_OGR_NODIE, None);
            }
            11 => {
                self.start_ambush(ctx);
                self.fighting = true;
            }
            12 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_QUESTIONING);
                }
                ctx.script_text(SAY_OGR_SURVIVE, None);
            }
            13 => self.reethe_says(ctx, SAY_OGR_RET_LUCKY),
            _ => {
                ctx.script_text(SAY_OGR_THANKS, None);
                ctx.set_escort_run(true);
                ctx.set_escort_paused(false);
                self.active = false;
            }
        }
    }
}

impl CreatureScript for OgronAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Only a fresh (non-escorting) spawn wipes state; an in-event evade keeps it.
        // upstream: `Reset`'s `!HasEscortState(STATE_ESCORT_ESCORTING)` guard.
        if ctx.is_escorting() {
            return;
        }
        *self = Self::default();
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → Start + the temp escort faction + the opening line.
        if quest != QUEST_QUESTIONING {
            return;
        }
        // upstream: `Start(false, pPlayer, pQuest, true)` — instant respawn.
        ctx.start_escort_with(Some(player), quest, 0, EscortStart::WALK_INSTANT_RESPAWN);
        ctx.set_faction_temporary(
            FACTION_ESCORT_N_FRIEND_PASSIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
        ctx.script_text(SAY_OGR_START, Some(player));
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        match point_id {
            10 => ctx.script_text(SAY_OGR_SPOT, None),
            11 => {
                // Reethe is right here at the pause; remember him for the dialogue.
                self.reethe = ctx.nearest_creature(NPC_REETHE, 40.0);
                self.reethe_says(ctx, SAY_OGR_RET_WHAT);
            }
            12 => {
                ctx.set_escort_paused(true);
                self.active = true;
                self.step = 0;
                self.step_ms = BEAT_MS;
            }
            _ => {}
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: JustSummoned — the party arrives friendly; remember the speakers.
        ctx.set_creature_faction(summon, FACTION_GENERIC_FRIENDLY);
        match entry {
            NPC_CALDWELL => self.caldwell = Some(summon),
            NPC_HALLAN => self.hallan = Some(summon),
            _ => {}
        }
        self.guests.push(summon);
        self.guests_alive += 1;
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // The ambush is beaten: resume the dialogue at the survival beat.
        // upstream: Reset flipping PHASE_FIGHT → PHASE_COMPLETE once combat ends.
        self.guests_alive = self.guests_alive.saturating_sub(1);
        if self.guests_alive == 0 && self.fighting {
            self.fighting = false;
            self.step = 12;
            self.step_ms = BEAT_MS;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if !self.active {
            return;
        }
        // A lost escort (player gone) ends the event with the runtime's despawn.
        if !ctx.is_escorting() {
            self.active = false;
            return;
        }
        // The dialogue only advances out of combat (the ambush owns the fight beats).
        if self.fighting || ctx.victim().is_some() {
            return;
        }
        if self.step_ms > diff {
            self.step_ms -= diff;
            return;
        }
        self.step_ms = BEAT_MS;
        self.run_beat(ctx);
        // The fight beat (11) holds the counter; every other beat advances.
        if self.active && !self.fighting {
            self.step += 1;
        }
    }
}

// ───────────────────────────── npc_private_hendel ─────────────────────────────

/// The Missing Diplomat (part 16). upstream: `QUEST_MISSING_DIPLO_PT16`.
const QUEST_MISSING_DIPLO_PT16: u32 = 1324;
/// His surrender emote. upstream: `EMOTE_SURRENDER` `script_texts`.
const EMOTE_SURRENDER: i32 = -1_000_415;
/// The hostile faction he and his sentries take during the fight. upstream: `FACTION_HOSTILE`.
const FACTION_HOSTILE: u32 = 168;
/// The Theramore sentries that help him, and the outro cast. upstream: `NPC_SENTRY`,
/// `NPC_TERVOSH`/`NPC_JAINA`/`NPC_PAINED`, `SPELL_TELEPORT_VISUAL`/`SPELL_TELEPORT`.
const NPC_SENTRY: u32 = 5184;
const NPC_TERVOSH: u32 = 4967;
const NPC_JAINA: u32 = 4968;
const NPC_PAINED: u32 = 4965;
const SPELL_TELEPORT_VISUAL: u32 = 12980;
const SPELL_TELEPORT: u32 = 7079;
/// He surrenders at this health fraction (`health_pct` is 0.0–1.0). upstream:
/// `GetHealthPercent() < 20.0f`.
const HENDEL_SURRENDER_PCT: f32 = 0.20;
/// Where the routed sentries flee to. upstream: `fSentryFleePoint`.
const SENTRY_FLEE_POINT: (f32, f32, f32) = (-2_917.56, -3_329.9, 30.37);
const SENTRY_DESPAWN_MS: u32 = 4000;
/// upstream: `3 * MINUTE * IN_MILLISECONDS`.
const OUTRO_DESPAWN_MS: u32 = 180_000;
/// The npc flags Tervosh arrives without. upstream: Unit.h `UNIT_NPC_FLAG_GOSSIP` /
/// `UNIT_NPC_FLAG_QUESTGIVER`.
const UNIT_NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
const UNIT_NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;

/// One outro actor's spawn + arrival points and entry. upstream: `OutroSpawnLocation`.
struct OutroSpawn {
    spawn: (f32, f32, f32, f32),
    dest: (f32, f32, f32),
    entry: u32,
}

/// upstream: `lOutroSpawns` — Tervosh, Jaina, and Pained teleport in once Hendel yields.
const OUTRO_SPAWNS: [OutroSpawn; 3] = [
    OutroSpawn {
        spawn: (-2_857.604, -3_354.785, 35.37, 3.166),
        dest: (-2_881.547, -3_346.478, 34.144),
        entry: NPC_TERVOSH,
    },
    OutroSpawn {
        spawn: (-2_858.12, -3_358.47, 36.086, 3.166),
        dest: (-2_879.698, -3_347.789, 34.773),
        entry: NPC_JAINA,
    },
    OutroSpawn {
        spawn: (-2_857.38, -3_351.37, 34.178, 3.166),
        dest: (-2_879.96, -3_344.47, 34.671),
        entry: NPC_PAINED,
    },
];

/// Whether a hit of `damage` makes Hendel throw up his hands: the blow would overshoot what is left
/// of his pool, or he is already under a fifth of it. Both health reads are the PRE-hit pool, as
/// upstream's are (`DealDamageMods` runs ahead of `DealDamage`). The lethality arm is `>=`, matching
/// `DealDamage`'s `health <= damage` kill test; upstream's strict `>` lets a blow landing exactly on
/// his remaining health kill him. Fixed, see `UPSTREAM_BUGS.md` (an exactly-lethal blow slips past
/// a surrender check).
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`
/// `npc_private_hendelAI::DamageTaken`'s
/// `damage > m_creature->GetHealth() || m_creature->GetHealthPercent() < 20.0f`.
fn hendel_surrenders(damage: u32, health: u32, health_pct: f32) -> bool {
    damage >= health || health_pct < HENDEL_SURRENDER_PCT
}

/// upstream: `npc_private_hendelAI` — he and two Theramore sentries turn hostile and attack the
/// player; at 20% health he surrenders, the sentries flee, and Tervosh/Jaina/Pained teleport in
/// (Tervosh's `DBScript` runs the outro speech and casts Teleport on Hendel to grant quest credit).
#[derive(Default)]
pub struct PrivateHendelAi {
    /// Whether the surrender has already fired (it is a one-shot). upstream: implicit in the evade.
    surrendered: bool,
    /// The player owed quest credit once the outro Teleport lands. upstream: `guidPlayer`.
    player: Option<ObjectGuid>,
}

/// Hendel's and his sentries' hostility: it ends when they leave combat (his surrender's evade) or
/// respawn. upstream: `TEMPFACTION_RESTORE_COMBAT_STOP | TEMPFACTION_RESTORE_RESPAWN`.
const HENDEL_HOSTILE_FLAGS: u32 = TEMPFACTION_RESTORE_COMBAT_STOP | TEMPFACTION_RESTORE_RESPAWN;

impl CreatureScript for PrivateHendelAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept — he and his sentries turn hostile and attack the questgiver.
        if quest != QUEST_MISSING_DIPLO_PT16 {
            return;
        }
        self.surrendered = false;
        ctx.set_faction_temporary(FACTION_HOSTILE, HENDEL_HOSTILE_FLAGS);
        let me = ctx.me();
        ctx.start_attack(me, player);
        for sentry in ctx.creatures_near(NPC_SENTRY, 40.0) {
            ctx.set_creature_faction_temporary(sentry, FACTION_HOSTILE, HENDEL_HOSTILE_FLAGS);
            ctx.start_attack(sentry, player);
        }
    }

    fn damage_taken(&mut self, ctx: &mut ScriptCtx<'_>, dealer: ObjectGuid, amount: &mut u32) {
        // At 20% health — or on a hit that would overshoot his pool — he yields. The health reads
        // are the PRE-hit pool, as upstream's are (`DealDamageMods` runs ahead of `DealDamage`).
        // Upstream's lethality test is a strict `damage > GetHealth()`, so a blow landing EXACTLY
        // on his remaining health slips past it and kills him; replicated verbatim — see "Suspected
        // upstream bug" in `reports/parity/DELTA_new_content_aqu_hint_scourge.md` F4.
        // upstream: `if (damage > m_creature->GetHealth() || m_creature->GetHealthPercent() < 20.0f)`.
        if self.surrendered || !hendel_surrenders(*amount, ctx.health(), ctx.health_pct()) {
            return;
        }
        self.surrendered = true;
        if dealer.is_player()
            && ctx.quest_status(dealer, QUEST_MISSING_DIPLO_PT16)
                == world_core::quests::status::INCOMPLETE
        {
            self.player = Some(dealer);
        }
        // The blow is swallowed whole — he surrenders instead of taking it.
        // upstream: `damage = 0;`.
        *amount = 0;
        ctx.script_text(EMOTE_SURRENDER, None);
        // The evade's combat stop ends his temporary hostility.
        ctx.enter_evade();
        // The two sentries break off, run off, and despawn. upstream: `CombatStop(true)` +
        // `SetWalk(false)` + `MovePoint(0, fSentryFleePoint)` + `ForcedDespawn(4000)`.
        for sentry in ctx.creatures_near(NPC_SENTRY, 40.0) {
            ctx.stop_creature_combat(sentry);
            ctx.set_creature_walk(sentry, false);
            ctx.move_creature_to(
                sentry,
                SENTRY_FLEE_POINT.0,
                SENTRY_FLEE_POINT.1,
                SENTRY_FLEE_POINT.2,
            );
            ctx.despawn_creature_after(sentry, SENTRY_DESPAWN_MS);
        }
        // Tervosh, Jaina, and Pained teleport in and walk to their marks; Tervosh's DBScript drives
        // the speech and the Teleport cast that completes the quest. Each summon loads off-task, so
        // what is asked of it here is made as it lands.
        for outro in &OUTRO_SPAWNS {
            let actor = ctx.summon_at(
                outro.entry,
                outro.spawn,
                TempSpawn::timed(OUTRO_DESPAWN_MS),
                None,
                None,
            );
            // upstream: `pCreature->CastSpell(pCreature, SPELL_TELEPORT_VISUAL, TRIGGERED_NONE)`.
            ctx.creature_cast_at_self(actor, SPELL_TELEPORT_VISUAL);
            ctx.move_creature_to(actor, outro.dest.0, outro.dest.1, outro.dest.2);
            // Tervosh's outro is a speech and a visual cast held by his own DBScript, on the node of
            // his waypoint path 0; his gossip and quests return from that script.
            // upstream: `RemoveFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_QUESTGIVER | UNIT_NPC_FLAG_GOSSIP)`
            // + `GetMotionMaster()->MoveWaypoint(0)`.
            if outro.entry == NPC_TERVOSH {
                ctx.set_creature_npc_flag(actor, UNIT_NPC_FLAG_QUESTGIVER, false);
                ctx.set_creature_npc_flag(actor, UNIT_NPC_FLAG_GOSSIP, false);
                ctx.creature_move_waypoint(actor, 0);
            }
        }
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — Tervosh's outro Teleport grants the stored player quest credit.
        if spell == SPELL_TELEPORT
            && let Some(player) = self.player
        {
            ctx.complete_quest_event(player, QUEST_MISSING_DIPLO_PT16);
        }
    }
}

// ───────────────────── npc_theramore_spar_controller ─────────────────────

/// The six sparring guards. upstream: `theramore_blue_team` / `theramore_red_team`.
const NPC_GUARD_EDWARD: u32 = 4922;
const NPC_GUARD_JARAD: u32 = 4923;
const NPC_GUARD_KAHIL: u32 = 5091;
const NPC_GUARD_LANA: u32 = 5092;
const NPC_GUARD_NARRISHA: u32 = 5093;
const NPC_GUARD_TARK: u32 = 5094;
const BLUE_TEAM_ENTRIES: [u32; 3] = [NPC_GUARD_EDWARD, NPC_GUARD_KAHIL, NPC_GUARD_NARRISHA];
const RED_TEAM_ENTRIES: [u32; 3] = [NPC_GUARD_JARAD, NPC_GUARD_LANA, NPC_GUARD_TARK];

/// The supporting cast. upstream: `NPC_MEDIC_*` / `NPC_MASTER_*` / `NPC_*_CAPTAIN`.
const NPC_MEDIC_HELAINA: u32 = 5200; // red medic
const NPC_MEDIC_TAMBERLYN: u32 = 5199; // blue medic
const NPC_MASTER_CRITON: u32 = 4924; // the announcer
const NPC_BLUE_CAPTAIN: u32 = 5096;
const NPC_RED_CAPTAIN: u32 = 5095;

/// The medic's heal. upstream: `SPELL_FIRST_AID`.
const SPELL_FIRST_AID: u32 = 7162;

/// Faction templates. upstream: `BLUE_TEAM` / `RED_TEAM` (hostile during a bout) and
/// `FACTION_THERAMORE_FRIENDLY` (the resting faction).
const BLUE_TEAM: u32 = 1621;
const RED_TEAM: u32 = 1622;
const FACTION_THERAMORE_FRIENDLY: u32 = 151;

/// Broadcast lines. upstream: the `SAY_*` enum (raw `broadcast_text` ids).
const SAY_RED_WINNER: u32 = 1794;
const SAY_BLUE_WINNER: u32 = 1795;
const SAY_RED_WINNER_OVERALL: u32 = 1773;
const SAY_BLUE_WINNER_OVERALL: u32 = 1774;
const SAY_BACK_TO_CORNERS: u32 = 1636;
const SAY_FOR_THE_RED: u32 = 1778;
const SAY_FOR_THE_BLUE: u32 = 1777;
const SAY_FIRST_COMBATANTS: u32 = 1771;
const SAY_FIGHT_INTRO: u32 = 1643;
const SAY_FIGHT_START: u32 = 1641;
const SAY_EDWARD_LOSS: u32 = 1760;
const SAY_KAHIL_LOSS: u32 = 1762;
const SAY_NARRISHA_LOSS: u32 = 1763;
const SAY_JARAD_LOSS: u32 = 1766;
const SAY_LANA_LOSS: u32 = 1767;
const SAY_TARK_LOSS: u32 = 1768;
const SAY_RED_MOTIVATION_WIN: u32 = 1769;
const SAY_RED_MOTIVATION_LOSS: u32 = 1770;
const SAY_BLUE_MOTIVATION_LOSS: u32 = 1765;
const SAY_BLUE_MOTIVATION_WIN: u32 = 1764;
const SAY_RED_FIRST: u32 = 1776;
const SAY_BLUE_FIRST: u32 = 1775;

/// Oneshot emotes. upstream: `EMOTE_ONESHOT_CHEER` / `_POINT` / `_SALUTE`.
const EMOTE_ONESHOT_CHEER: u32 = 4;
const EMOTE_ONESHOT_POINT: u32 = 25;
const EMOTE_ONESHOT_SALUTE: u32 = 66;

/// The team corners the combatants square off from. upstream: `startingPositions`.
const BLUE_CORNER: (f32, f32, f32) = (-3643.57, -4505.72, 9.46);
const RED_CORNER: (f32, f32, f32) = (-3652.41, -4514.13, 9.46);

/// How close the controller looks for its supporting cast. upstream: the `15.f`/`20.f` ranges.
const SPAR_SEARCH_RANGE: f32 = 20.0;

/// A bout ends once either fighter is beaten down to this health fraction (`creature_health_pct` is
/// 0.0–1.0). upstream: the `<= 30` in `CheckCombatantHP`.
const SPAR_END_PCT: f32 = 0.30;

/// Whether the bout is over — either fighter at or below three tenths of its pool. upstream:
/// `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`
/// `npc_theramore_spar_controllerAI::CheckCombatantHP`'s `redHealth <= 30 || blueHealth <= 30`.
fn spar_bout_over(red_pct: f32, blue_pct: f32) -> bool {
    red_pct <= SPAR_END_PCT || blue_pct <= SPAR_END_PCT
}

/// The captain's loss line for a fallen combatant. upstream: the `switch (active[..].GetEntry())`
/// in `HandleBlueWin` / `HandleRedWin`.
fn loss_line(entry: u32) -> Option<u32> {
    match entry {
        NPC_GUARD_EDWARD => Some(SAY_EDWARD_LOSS),
        NPC_GUARD_KAHIL => Some(SAY_KAHIL_LOSS),
        NPC_GUARD_NARRISHA => Some(SAY_NARRISHA_LOSS),
        NPC_GUARD_JARAD => Some(SAY_JARAD_LOSS),
        NPC_GUARD_LANA => Some(SAY_LANA_LOSS),
        NPC_GUARD_TARK => Some(SAY_TARK_LOSS),
        _ => None,
    }
}

/// upstream: `npc_theramore_spar_controller` — Combat Master Szigeti's ambient sparring
/// exhibition. The controller gathers the two teams of Theramore guards, marches a pair to the
/// corners with intro/salute fanfare, sets them at one another with team factions, watches their
/// health, and once one drops to 30% restores both to friendly, heals them, and announces the
/// winner; the loser's slot rotates in a teammate until one team is exhausted, then it re-gathers
/// and starts over. Pure ambient flavor — no player interaction.
///
/// The C++ runs on `CombatAI`'s custom-action timer framework; this port mirrors it with a set of
/// one-shot countdown timers driven from `update`. Two cosmetic adaptations: foreign `SetReactState`
/// and `GetRespawnPosition` aren't exposed, so a defeated combatant is returned to friendly faction
/// and left to evade home (rather than being explicitly walked to its spawn), and the run/walk
/// movement flags are dropped (`move_creature_to` walks them).
#[derive(Default)]
pub struct TheramoreSparAi {
    /// Reserve combatants per team (guid + entry), drawn from as the bouts rotate. upstream: `teams`.
    red_team: VecDeque<(ObjectGuid, u32)>,
    blue_team: VecDeque<(ObjectGuid, u32)>,
    /// The team medics. upstream: `medics`.
    medic_red: Option<ObjectGuid>,
    medic_blue: Option<ObjectGuid>,
    /// The combatants currently in the ring. upstream: `active`.
    active_red: Option<(ObjectGuid, u32)>,
    active_blue: Option<(ObjectGuid, u32)>,
    /// The most recent bout's winner. upstream: `m_uiWinningTeam`.
    winning_team: u32,
    // One-shot timers (None = disabled). upstream: the `COMBATANT_*` custom actions.
    get_all_ms: Option<u32>,
    start_position_ms: Option<u32>,
    salute_ms: Option<u32>,
    intro_ms: Option<u32>,
    start_spar_ms: Option<u32>,
    check_hp_ms: Option<u32>,
    win_ms: Option<u32>,
    separate_ms: Option<u32>,
    switch_ms: Option<u32>,
    motivation_ms: Option<u32>,
}

impl TheramoreSparAi {
    /// upstream: `GetCombatants` — (re)gather the living team members and medics, set the teams
    /// friendly, and clear the ring.
    fn get_combatants(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.red_team.clear();
        self.blue_team.clear();
        self.active_red = None;
        self.active_blue = None;
        for &entry in &RED_TEAM_ENTRIES {
            if let Some(guid) = ctx.nearest_creature(entry, SPAR_SEARCH_RANGE)
                && ctx.unit_health(guid) > 0
            {
                ctx.set_creature_faction(guid, FACTION_THERAMORE_FRIENDLY);
                self.red_team.push_back((guid, entry));
            }
        }
        for &entry in &BLUE_TEAM_ENTRIES {
            if let Some(guid) = ctx.nearest_creature(entry, SPAR_SEARCH_RANGE)
                && ctx.unit_health(guid) > 0
            {
                ctx.set_creature_faction(guid, FACTION_THERAMORE_FRIENDLY);
                self.blue_team.push_back((guid, entry));
            }
        }
        self.medic_red = ctx.nearest_creature(NPC_MEDIC_HELAINA, SPAR_SEARCH_RANGE);
        self.medic_blue = ctx.nearest_creature(NPC_MEDIC_TAMBERLYN, SPAR_SEARCH_RANGE);
    }

    /// upstream: `MoveIntoPosition` — pick the first combatants if the ring is empty, then walk the
    /// active pair to their corners.
    fn move_into_position(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.active_red.is_none()
            && self.active_blue.is_none()
            && !(self.red_team.is_empty() && self.blue_team.is_empty())
        {
            self.active_red = self.red_team.pop_front();
            self.active_blue = self.blue_team.pop_front();
            if let Some(criton) = ctx.nearest_creature(NPC_MASTER_CRITON, SPAR_SEARCH_RANGE) {
                ctx.broadcast_text_by(criton, SAY_FIRST_COMBATANTS, None);
            }
            if let Some(captain) = ctx.nearest_creature(NPC_RED_CAPTAIN, SPAR_SEARCH_RANGE) {
                ctx.broadcast_text_by(captain, SAY_RED_FIRST, None);
            }
            if let Some(captain) = ctx.nearest_creature(NPC_BLUE_CAPTAIN, SPAR_SEARCH_RANGE) {
                ctx.broadcast_text_by(captain, SAY_BLUE_FIRST, None);
            }
        }
        if let Some((red, _)) = self.active_red {
            ctx.move_creature_to(red, RED_CORNER.0, RED_CORNER.1, RED_CORNER.2);
        }
        if let Some((blue, _)) = self.active_blue {
            ctx.move_creature_to(blue, BLUE_CORNER.0, BLUE_CORNER.1, BLUE_CORNER.2);
        }
        self.salute_ms = Some(5000);
    }

    /// upstream: `CombatantSalute` — both fighters salute and pledge for their colors.
    fn combatant_salute(&mut self, ctx: &mut ScriptCtx<'_>) {
        if let (Some((red, _)), Some((blue, _))) = (self.active_red, self.active_blue)
            && ctx.unit_health(red) > 0
            && ctx.unit_health(blue) > 0
        {
            ctx.creature_emote(red, EMOTE_ONESHOT_SALUTE);
            ctx.broadcast_text_by(red, SAY_FOR_THE_RED, None);
            ctx.creature_emote(blue, EMOTE_ONESHOT_SALUTE);
            ctx.broadcast_text_by(blue, SAY_FOR_THE_BLUE, None);
        }
        self.intro_ms = Some(3000);
    }

    /// upstream: `CombatantIntro` — Criton calls the bout.
    fn combatant_intro(&mut self, ctx: &mut ScriptCtx<'_>) {
        if let Some(criton) = ctx.nearest_creature(NPC_MASTER_CRITON, SPAR_SEARCH_RANGE) {
            ctx.broadcast_text_by(criton, SAY_FIGHT_INTRO, None);
        }
        self.start_spar_ms = Some(3000);
    }

    /// upstream: `StartSparring` — set the pair at one another under their team factions.
    fn start_sparring(&mut self, ctx: &mut ScriptCtx<'_>) {
        if let Some(criton) = ctx.nearest_creature(NPC_MASTER_CRITON, SPAR_SEARCH_RANGE) {
            ctx.broadcast_text_by(criton, SAY_FIGHT_START, None);
        }
        if let (Some((red, _)), Some((blue, _))) = (self.active_red, self.active_blue) {
            // upstream: `SetFactionTemporary(RED_TEAM / BLUE_TEAM, TEMPFACTION_RESTORE_COMBAT_STOP)`.
            ctx.set_creature_faction_temporary(red, RED_TEAM, TEMPFACTION_RESTORE_COMBAT_STOP);
            ctx.set_creature_faction_temporary(blue, BLUE_TEAM, TEMPFACTION_RESTORE_COMBAT_STOP);
            ctx.start_attack(red, blue);
            ctx.start_attack(blue, red);
            self.check_hp_ms = Some(1000);
        }
    }

    /// upstream: `CheckCombatantHP` — end the bout once either fighter drops to 30%, restoring both
    /// to friendly and letting the medics patch them up.
    fn check_combatant_hp(&mut self, ctx: &mut ScriptCtx<'_>) {
        let (Some((red, _)), Some((blue, _))) = (self.active_red, self.active_blue) else {
            return;
        };
        if ctx.unit_health(red) == 0 || ctx.unit_health(blue) == 0 {
            self.check_hp_ms = Some(1000);
            return;
        }
        let red_pct = ctx.creature_health_pct(red);
        let blue_pct = ctx.creature_health_pct(blue);
        if spar_bout_over(red_pct, blue_pct) {
            self.winning_team = if red_pct < blue_pct {
                BLUE_TEAM
            } else {
                RED_TEAM
            };
            self.win_ms = Some(100);
            // Restore both to friendly (drops combat) and heal them. upstream: RestoreOriginalFaction
            // + CombatStop + the medics' First Aid.
            ctx.set_creature_faction(red, FACTION_THERAMORE_FRIENDLY);
            ctx.set_creature_faction(blue, FACTION_THERAMORE_FRIENDLY);
            if let Some(medic) = self.medic_red
                && ctx.unit_health(medic) > 0
                && ctx.unit_health(red) > 0
            {
                ctx.creature_cast(medic, red, SPELL_FIRST_AID);
            }
            if let Some(medic) = self.medic_blue
                && ctx.unit_health(medic) > 0
                && ctx.unit_health(blue) > 0
            {
                ctx.creature_cast(medic, blue, SPELL_FIRST_AID);
            }
        } else {
            self.check_hp_ms = Some(1000);
        }
    }

    /// upstream: `HandleBlueWin` / `HandleRedWin` — Szigeti points to the victor, the winning team
    /// cheers, and the losing captain laments the fallen.
    fn handle_win(&mut self, ctx: &mut ScriptCtx<'_>) {
        let winner_is_blue = self.winning_team == BLUE_TEAM;
        ctx.emote(EMOTE_ONESHOT_POINT);
        ctx.broadcast_text(
            if winner_is_blue {
                SAY_BLUE_WINNER
            } else {
                SAY_RED_WINNER
            },
            None,
        );
        let (winners, winner_active, loser_active, loser_captain) = if winner_is_blue {
            (
                &BLUE_TEAM_ENTRIES,
                self.active_blue,
                self.active_red,
                NPC_RED_CAPTAIN,
            )
        } else {
            (
                &RED_TEAM_ENTRIES,
                self.active_red,
                self.active_blue,
                NPC_BLUE_CAPTAIN,
            )
        };
        let active_entry = winner_active.map_or(0, |(_, entry)| entry);
        for &member in winners {
            if member != active_entry
                && let Some(guid) = ctx.nearest_creature(member, SPAR_SEARCH_RANGE)
                && ctx.unit_health(guid) > 0
            {
                ctx.creature_emote(guid, EMOTE_ONESHOT_CHEER);
            }
        }
        if let Some((_, loser_entry)) = loser_active
            && let Some(line) = loss_line(loser_entry)
            && let Some(captain) = ctx.nearest_creature(loser_captain, SPAR_SEARCH_RANGE)
            && ctx.unit_health(captain) > 0
        {
            ctx.broadcast_text_by(captain, line, None);
        }

        // upstream: `HandleWin` — Criton sends them back to the corners and, if the loser team is
        // spent, crowns the overall winner and queues the captains' motivation.
        if let Some(criton) = ctx.nearest_creature(NPC_MASTER_CRITON, SPAR_SEARCH_RANGE) {
            ctx.broadcast_text_by(criton, SAY_BACK_TO_CORNERS, None);
            let losers_spent = if winner_is_blue {
                self.red_team.is_empty()
            } else {
                self.blue_team.is_empty()
            };
            if losers_spent {
                ctx.broadcast_text_by(
                    criton,
                    if winner_is_blue {
                        SAY_BLUE_WINNER_OVERALL
                    } else {
                        SAY_RED_WINNER_OVERALL
                    },
                    None,
                );
                self.motivation_ms = Some(8000);
            }
        }
        self.separate_ms = Some(100);
    }

    /// upstream: `CombatantSeparate` — send the pair back to their corners before the next bout.
    fn combatant_separate(&mut self, ctx: &mut ScriptCtx<'_>) {
        if let Some((red, _)) = self.active_red {
            ctx.move_creature_to(red, RED_CORNER.0, RED_CORNER.1, RED_CORNER.2);
        }
        if let Some((blue, _)) = self.active_blue {
            ctx.move_creature_to(blue, BLUE_CORNER.0, BLUE_CORNER.1, BLUE_CORNER.2);
        }
        self.switch_ms = Some(5000);
    }

    /// upstream: `SwitchMembers` — keep the winner, rotate in the loser team's next fighter (or
    /// re-gather everyone for a fresh round once a team is spent). The defeated fighter is left to
    /// evade home (foreign `GetRespawnPosition`/`SetReactState` aren't exposed).
    fn switch_members(&mut self, ctx: &mut ScriptCtx<'_>) {
        let winner_is_blue = self.winning_team == BLUE_TEAM;
        let (winner, winner_corner) = if winner_is_blue {
            (self.active_blue, BLUE_CORNER)
        } else {
            (self.active_red, RED_CORNER)
        };
        if let Some((guid, _)) = winner {
            ctx.move_creature_to(guid, winner_corner.0, winner_corner.1, winner_corner.2);
        }
        let next_loser = if winner_is_blue {
            self.red_team.pop_front()
        } else {
            self.blue_team.pop_front()
        };
        if let Some(slot) = next_loser {
            if winner_is_blue {
                self.active_red = Some(slot);
            } else {
                self.active_blue = Some(slot);
            }
            self.start_position_ms = Some(5000);
        } else {
            self.get_combatants(ctx);
            self.start_position_ms = Some(20000);
        }
    }

    /// upstream: `HandleMotivation` — the captains rally (or chide) their teams after the round.
    fn handle_motivation(&mut self, ctx: &mut ScriptCtx<'_>) {
        let (Some(red_captain), Some(blue_captain)) = (
            ctx.nearest_creature(NPC_RED_CAPTAIN, SPAR_SEARCH_RANGE),
            ctx.nearest_creature(NPC_BLUE_CAPTAIN, SPAR_SEARCH_RANGE),
        ) else {
            return;
        };
        if ctx.unit_health(red_captain) == 0 || ctx.unit_health(blue_captain) == 0 {
            return;
        }
        if self.winning_team == RED_TEAM {
            ctx.broadcast_text_by(red_captain, SAY_RED_MOTIVATION_WIN, None);
            ctx.broadcast_text_by(blue_captain, SAY_BLUE_MOTIVATION_LOSS, None);
        } else if self.winning_team == BLUE_TEAM {
            ctx.broadcast_text_by(blue_captain, SAY_BLUE_MOTIVATION_WIN, None);
            ctx.broadcast_text_by(red_captain, SAY_RED_MOTIVATION_LOSS, None);
        }
    }

    /// Decrements one timer, returning whether it fired this tick.
    fn tick(timer: &mut Option<u32>, diff: u32) -> bool {
        match timer {
            Some(remaining) if *remaining <= diff => {
                *timer = None;
                true
            }
            Some(remaining) => {
                *remaining -= diff;
                false
            }
            None => false,
        }
    }
}

impl CreatureScript for TheramoreSparAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor arms the initial gather + first march.
        *self = Self::default();
        self.get_all_ms = Some(2000);
        self.start_position_ms = Some(10000);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: each `COMBATANT_*` custom action fires its handler, which schedules the next
        // step. Order is logical; handlers always schedule into the future, so none re-fires here.
        if Self::tick(&mut self.get_all_ms, diff) {
            self.get_combatants(ctx);
        }
        if Self::tick(&mut self.start_position_ms, diff) {
            self.move_into_position(ctx);
        }
        if Self::tick(&mut self.salute_ms, diff) {
            self.combatant_salute(ctx);
        }
        if Self::tick(&mut self.intro_ms, diff) {
            self.combatant_intro(ctx);
        }
        if Self::tick(&mut self.start_spar_ms, diff) {
            self.start_sparring(ctx);
        }
        if Self::tick(&mut self.check_hp_ms, diff) {
            self.check_combatant_hp(ctx);
        }
        if Self::tick(&mut self.win_ms, diff) {
            self.handle_win(ctx);
        }
        if Self::tick(&mut self.separate_ms, diff) {
            self.combatant_separate(ctx);
        }
        if Self::tick(&mut self.switch_ms, diff) {
            self.switch_members(ctx);
        }
        if Self::tick(&mut self.motivation_ms, diff) {
            self.handle_motivation(ctx);
        }
    }
}

// ───────────────────────────── npc_lady_jaina_proudmoore ─────────────────────────────
// upstream: vmangos dustwallow_marsh.cpp `npc_lady_jaina_proudmoore` (cmangos inert/missing).
// We already place Jaina as set-dressing (the Private Hendel outro above); this adds her own
// combat AI and her "Jaina's Autograph" gossip.

/// Jaina's Autograph. upstream: `QUEST_JAINAS_AUTOGRAPH`.
const QUEST_JAINAS_AUTOGRAPH: u32 = 558;
/// The Water Elemental she conjures. upstream: `NPC_SUMMONED_WATER_ELEMENTAL`.
const NPC_SUMMONED_WATER_ELEMENTAL: u32 = 10_955;
/// upstream: `SPELL_JAINA_*`.
const SPELL_JAINA_FIREBALL: u32 = 20_678;
const SPELL_JAINA_FIREBLAST: u32 = 20_679;
const SPELL_JAINA_BLIZZARD: u32 = 20_680;
const SPELL_JAINA_WATER_ELEMENTAL: u32 = 20_681;
const SPELL_JAINA_TELEPORT: u32 = 20_682;
const SPELL_JAINAS_AUTOGRAPH: u32 = 23_122;
/// The combat-start sound. upstream: `PlayDistanceSound(5882)`.
const SOUND_JAINA_AGGRO: u32 = 5882;
/// Theramore's anchor: a teleport that drops the victim beyond this from it wipes their threat,
/// so Jaina does not chase a flung-away melee attacker. upstream:
/// `GetDistance2d(-4018.1, -4525.24) > 40.0f`.
const THERAMORE_ANCHOR: (f32, f32) = (-4018.1, -4525.24);
const TELEPORT_WIPE_RANGE: f32 = 40.0;
/// Blizzard's random-target reach. upstream: the `25.0f` select.
const BLIZZARD_RANGE: f32 = 25.0;
/// The autograph gossip line. upstream: `GOSSIP_ITEM_JAINA`.
const GOSSIP_ITEM_JAINA: &str = "I know this is rather silly but i have a young ward who is a bit shy and would like your autograph.";
/// The autograph reply menu. upstream: `SEND_GOSSIP_MENU(7012, …)`.
const GOSSIP_TEXT_AUTOGRAPH: u32 = 7012;

/// upstream: `npc_lady_jaina_proudmooreAI` — Jaina's combat rotation (Fireball / Fire Blast /
/// Blizzard), a periodic Water Elemental, and a teleport that flings (and de-threats) anyone who
/// closes to melee; plus her "Jaina's Autograph" gossip.
pub struct LadyJainaProudmooreAi {
    /// The Fireball/Fire Blast/Blizzard rotation clock. upstream: `m_uiSpellTimer`.
    spell_ms: u32,
    /// The Water-Elemental / teleport special clock. upstream: `m_uiSpecialTimer`.
    special_ms: u32,
    /// Whether a Water Elemental of hers is currently up — the Rust stand-in for
    /// `GetGuardianCountWithEntry(NPC_SUMMONED_WATER_ELEMENTAL)`. upstream: that live count.
    elemental_up: bool,
}

impl Default for LadyJainaProudmooreAi {
    fn default() -> Self {
        // upstream: Reset's opening timers.
        Self {
            spell_ms: 3000,
            special_ms: 15_000,
            elemental_up: false,
        }
    }
}

impl CreatureScript for LadyJainaProudmooreAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = Self::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: EnterCombat — a distance sound.
        ctx.play_sound(SOUND_JAINA_AGGRO);
    }

    fn on_summoned(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // Track her elemental so the special never doubles it up. upstream: the live guardian count.
        if entry == NPC_SUMMONED_WATER_ELEMENTAL {
            self.elemental_up = true;
        }
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        if entry == NPC_SUMMONED_WATER_ELEMENTAL {
            self.elemental_up = false;
        }
    }

    fn on_summon_despawn(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        if entry == NPC_SUMMONED_WATER_ELEMENTAL {
            self.elemental_up = false;
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: GossipHello — the autograph row only shows while the quest is underway. The
        // Missing Diplomat welcome menus (3157/3158) are left to the default gossip; only the
        // scripted autograph row is added here.
        if ctx.quest_status(player, QUEST_JAINAS_AUTOGRAPH) == 3 {
            // 3 = QUEST_STATUS_INCOMPLETE.
            ctx.send_gossip_menu(
                player,
                world_core::npc::DEFAULT_GOSSIP_MESSAGE,
                &[GossipRow::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_JAINA,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 1,
                )],
            );
            return true;
        }
        false
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: GossipSelect — reply and stamp the autograph onto the player.
        if action != gossip_action::INFO_DEF + 1 {
            return;
        }
        ctx.send_gossip_menu(player, GOSSIP_TEXT_AUTOGRAPH, &[]);
        ctx.player_cast_spell(player, player, SPELL_JAINAS_AUTOGRAPH);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — hold off while mid-cast.
        if ctx.victim().is_none() || ctx.is_channeling() {
            return;
        }
        let Some(victim) = ctx.victim() else { return };

        // The special: a periodic Water Elemental (1-in-5, only if none up), else a teleport that
        // flings a melee attacker off and wipes their threat. upstream: the m_uiSpecialTimer block.
        if self.special_ms < diff {
            if rand::rng().random_range(0..5) == 0 && !self.elemental_up {
                let me = ctx.me();
                if ctx.cast(me, SPELL_JAINA_WATER_ELEMENTAL) {
                    self.special_ms = rand::rng().random_range(10_000..=20_000);
                }
            } else if ctx.cast(victim, SPELL_JAINA_TELEPORT) {
                self.special_ms = rand::rng().random_range(10_000..=30_000);
                let (x, y, _, _) = ctx.position();
                let dx = x - THERAMORE_ANCHOR.0;
                let dy = y - THERAMORE_ANCHOR.1;
                if dx.hypot(dy) > TELEPORT_WIPE_RANGE {
                    // Drop the flung victim from the threat list so she stays put. upstream:
                    // _removeAttacker + modifyThreatPercent(-101).
                    ctx.modify_threat_pct(victim, -101);
                }
            }
        } else {
            self.special_ms -= diff;
        }

        // The damage rotation. upstream: the m_uiSpellTimer switch (40% Fireball, 40% Fire Blast,
        // 20% Blizzard on a random target).
        if self.spell_ms < diff {
            match rand::rng().random_range(0..5) {
                0 | 1 => {
                    if ctx.cast(victim, SPELL_JAINA_FIREBALL) {
                        self.spell_ms = rand::rng().random_range(3_000..=10_000);
                    }
                }
                2 | 3 => {
                    if ctx.cast(victim, SPELL_JAINA_FIREBLAST) {
                        self.spell_ms = rand::rng().random_range(3_000..=10_000);
                    }
                }
                _ => {
                    let target = ctx.random_attacker().unwrap_or(victim);
                    if ctx.within_dist(target, BLIZZARD_RANGE)
                        && ctx.cast(target, SPELL_JAINA_BLIZZARD)
                    {
                        self.spell_ms = rand::rng().random_range(1_000..=3_000);
                    }
                }
            }
        } else {
            self.spell_ms -= diff;
        }
    }
}

// ───────────────────────── at_sentry_point ─────────────────────────

/// The Missing Diplomat (part 14). upstream: `QUEST_MISSING_DIPLO_PT14`.
const QUEST_MISSING_DIPLO_PT14: u32 = 1265;
/// Tervosh's arrival flash. upstream: `SPELL_TELEPORT_VISUAL_2` (the "TODO find the correct spell"
/// id kept faithfully).
const SPELL_TELEPORT_VISUAL_2: u32 = 799;
/// The guard stationed at Sentry Point who salutes the archmage. upstream: `NPC_SENTRY_POINT_GUARD`.
const NPC_SENTRY_POINT_GUARD: u32 = 5085;
/// Where Tervosh teleports in, and how long he lingers. upstream: the `SummonCreature(NPC_TERVOSH,
/// …, TEMPSPAWN_TIMED_DESPAWN, 60000)` literal.
const TERVOSH_SPAWN: (f32, f32, f32, f32) = (-3476.51, -4105.94, 17.1, 5.3816);
const TERVOSH_DESPAWN_MS: u32 = 60_000;
/// How far an existing Tervosh suppresses a re-summon. upstream: the `GetClosestCreatureWithEntry(.,
/// NPC_TERVOSH, 100.0f)` guard.
const TERVOSH_PRESENT_RANGE: f32 = 100.0;
/// The salute search radius around the just-summoned Tervosh (searched from the point he lands
/// on). upstream: the `GetClosestCreatureWithEntry(pTervosh, NPC_SENTRY_POINT_GUARD, 15.0f)` scan.
const GUARD_SALUTE_RANGE: f32 = 15.0;

/// upstream: `AreaTrigger_at_sentry_point` (area-trigger 302) — while on "The Missing Diplomat"
/// (part 14), crossing into Sentry Point teleports Archmage Tervosh in for ~60 s (a salute from the
/// nearby guard), unless he is already present.
pub struct SentryPoint;

impl AreaTriggerScript for SentryPoint {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: skip the dead, and anyone not actively on the quest (NONE or COMPLETE).
        if !ctx.is_alive(player) || !ctx.quest_incomplete(player, QUEST_MISSING_DIPLO_PT14) {
            return false;
        }
        // upstream: do nothing more if Tervosh is already here — the crossing is still handled.
        if ctx
            .nearest_creature(NPC_TERVOSH, TERVOSH_PRESENT_RANGE)
            .is_some()
        {
            return true;
        }
        // upstream: summon Tervosh, flash his teleport visual, and have the guard salute him. He
        // loads off-task: the visual goes off as he lands, and the guard is found beside, and faces,
        // the point he lands on.
        let tervosh = ctx.summon_at(
            NPC_TERVOSH,
            TERVOSH_SPAWN,
            TempSpawn::timed(TERVOSH_DESPAWN_MS),
            None,
            None,
        );
        // upstream: `pTervosh->CastSpell(pTervosh, SPELL_TELEPORT_VISUAL_2, …)`.
        ctx.creature_cast_triggered_at_self(tervosh, SPELL_TELEPORT_VISUAL_2);
        if let Some(guard) =
            ctx.nearest_creature_to(NPC_SENTRY_POINT_GUARD, tervosh, GUARD_SALUTE_RANGE)
        {
            ctx.set_creature_facing_to(guard, tervosh);
            ctx.creature_emote(guard, EMOTE_ONESHOT_SALUTE);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{MOROKK_YIELD_PCT, hendel_surrenders, spar_bout_over};

    /// Private Hendel (4966) is a fixed level-30 pool — `creature_template.minlevelhealth` checked
    /// by number in `vanilla`.
    const HENDEL_HEALTH: u32 = 1342;
    /// The sparring guards (4922/4923/5091/5092/5093/5094) all share one pool.
    const GUARD_HEALTH: u32 = 2768;

    #[expect(
        clippy::cast_precision_loss,
        reason = "mirrors `ScriptCtx::health_pct`'s health / max_health"
    )]
    fn pct(health: u32, max: u32) -> f32 {
        health as f32 / max as f32
    }

    /// The surrender is decided inside the hit and on the PRE-hit pool: a scratch at full health is
    /// nothing, and only a blow that STRICTLY overshoots what is left counts through the second arm.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`
    /// `npc_private_hendelAI::DamageTaken`
    #[test]
    fn hendel_fights_on_at_full_health_and_yields_below_a_fifth() {
        // A single point of damage at full health leaves him fighting.
        assert!(
            !hendel_surrenders(1, HENDEL_HEALTH, pct(HENDEL_HEALTH, HENDEL_HEALTH)),
            "the first point of damage must not make him yield"
        );
        // Half health is still well above the threshold.
        assert!(
            !hendel_surrenders(50, HENDEL_HEALTH / 2, pct(HENDEL_HEALTH / 2, HENDEL_HEALTH)),
            "half health is nowhere near the 20% surrender line"
        );
        // A fifth of 1342 is 268.4: standing on 269 he fights on, on 268 he yields to any hit.
        assert!(
            !hendel_surrenders(1, 269, pct(269, HENDEL_HEALTH)),
            "269/1342 is 20.04% — above the line, so he fights on"
        );
        assert!(
            hendel_surrenders(1, 268, pct(268, HENDEL_HEALTH)),
            "268/1342 is 19.97% — below the line, so he yields"
        );
    }

    /// A blow landing exactly on his remaining health is lethal (`DealDamage`'s `health <=
    /// damage`), so it makes him yield. Upstream's strict `damage > GetHealth()` lets it kill him;
    /// fixed here, see `UPSTREAM_BUGS.md` (an exactly-lethal blow slips past a surrender check).
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`
    /// `npc_private_hendelAI::DamageTaken`
    #[test]
    fn hendel_yields_to_an_exactly_lethal_blow_from_high_health() {
        assert!(
            hendel_surrenders(HENDEL_HEALTH, HENDEL_HEALTH, 1.0),
            "a blow landing exactly on his pool would kill him, so he yields"
        );
        assert!(
            !hendel_surrenders(HENDEL_HEALTH - 1, HENDEL_HEALTH, 1.0),
            "a blow that leaves him a point does not"
        );
        assert!(
            hendel_surrenders(HENDEL_HEALTH + 1, HENDEL_HEALTH, 1.0),
            "one point of overkill does make him yield"
        );
    }

    /// Morokk keeps the fraction convention the rest of the file lost — pinned here so the duel
    /// cannot slip back to a 0-100 threshold that ends it on the first blow.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`
    /// `npc_morokkAI::UpdateEscortAI`'s `GetHealthPercent() <= 30.0f`
    #[test]
    fn morokk_yields_at_three_tenths_of_his_pool() {
        /// Morokk (4500) is a fixed level-32 pool — `creature_template.minlevelhealth` checked by
        /// number in `vanilla`.
        const MOROKK_HEALTH: u32 = 14_784;

        assert!(
            pct(MOROKK_HEALTH, MOROKK_HEALTH) > MOROKK_YIELD_PCT,
            "a full-health Morokk must fight, not yield on the first blow"
        );
        // Three tenths of 14_784 is 4435.2: at 4436 he fights on, at 4435 he yields.
        assert!(pct(4_436, MOROKK_HEALTH) > MOROKK_YIELD_PCT);
        assert!(pct(4_435, MOROKK_HEALTH) <= MOROKK_YIELD_PCT);
    }

    /// The bout runs until a fighter is beaten to 30%; a fresh pair at full health keeps swinging.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`
    /// `npc_theramore_spar_controllerAI::CheckCombatantHP`
    #[test]
    fn the_spar_runs_until_a_guard_is_beaten_to_three_tenths() {
        let full = pct(GUARD_HEALTH, GUARD_HEALTH);
        assert!(
            !spar_bout_over(full, full),
            "two guards at full health must not end the bout on the first HP check"
        );
        // Three tenths of 2768 is 830.4: at 831 the bout runs on, at 830 it is called.
        let above = pct(831, GUARD_HEALTH);
        assert!(
            !spar_bout_over(above, full) && !spar_bout_over(full, above),
            "831/2768 is 30.02% — the bout runs on"
        );
        let at_or_below = pct(830, GUARD_HEALTH);
        assert!(
            spar_bout_over(at_or_below, full),
            "the red fighter dropping to 29.98% calls the bout"
        );
        assert!(
            spar_bout_over(full, at_or_below),
            "the blue fighter dropping to 29.98% calls the bout"
        );
    }
}

#[cfg(test)]
mod summon_landing_tests {
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::scripts::AreaTriggerScript;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        NPC_JAINA, NPC_PAINED, NPC_SENTRY_POINT_GUARD, NPC_TERVOSH, OUTRO_SPAWNS, PrivateHendelAi,
        QUEST_MISSING_DIPLO_PT14, QUEST_MISSING_DIPLO_PT16, SPELL_TELEPORT_VISUAL,
        SPELL_TELEPORT_VISUAL_2, SentryPoint, TERVOSH_SPAWN,
    };

    /// `UNIT_NPC_FLAG_GOSSIP | UNIT_NPC_FLAG_QUESTGIVER`. upstream: Unit.h.
    const GOSSIP_AND_QUESTGIVER: u32 = 0x0000_0001 | 0x0000_0002;

    /// An instant self-cast with a visual, so its `SMSG_SPELL_GO` reaches the clients.
    fn visual(id: u32) -> world_core::spells::SpellTemplate {
        let mut spell = world_core::spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [3, 0, 0]; // SPELL_EFFECT_DUMMY
        spell.implicit_target_a = [1, 0, 0]; // TARGET_UNIT_CASTER
        spell.spell_visual = 1;
        spell
    }

    /// Hendel's outro actors teleport in: each flashes its teleport visual and walks to its mark,
    /// and Archmage Tervosh loses his gossip and questgiver flags and walks waypoint path 0 — the
    /// path whose node runs the outro `DBScript` (speech + the Teleport that credits the quest).
    /// The summons load off-task, so all of it is made as each one lands.
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`
    /// `npc_private_hendelAI::DamageTaken` (:577-596)
    #[tokio::test]
    async fn hendels_outro_actors_act_as_they_land() {
        let mut map = ScriptHarness::new().with_spells([visual(SPELL_TELEPORT_VISUAL)]);
        let player = map.spawn_player();
        map.take_quest(player, QUEST_MISSING_DIPLO_PT16);
        let hendel = map.spawn_scripted(4966, Box::<PrivateHendelAi>::default(), |_| {});
        let tervosh_path = OUTRO_SPAWNS[0].dest;
        map.add_movement_path(
            NPC_TERVOSH,
            0,
            &[
                (1, tervosh_path.0, tervosh_path.1, tervosh_path.2),
                (2, tervosh_path.0 + 1.0, tervosh_path.1, tervosh_path.2),
            ],
        );

        map.dispatch(hendel, |script, ctx| {
            let mut amount = u32::MAX;
            script.damage_taken(ctx, player, &mut amount);
        });
        let actors: Vec<_> = map
            .summon_requests()
            .iter()
            .map(|request| (request.guid, request.entry))
            .collect();
        assert_eq!(
            actors.iter().map(|&(_, entry)| entry).collect::<Vec<_>>(),
            vec![NPC_TERVOSH, NPC_JAINA, NPC_PAINED]
        );
        let _ = map.spell_go_targets(player, SPELL_TELEPORT_VISUAL);
        for &(actor, entry) in &actors {
            map.land_summon_with(actor, hendel, |creature| {
                creature.npc_flags = GOSSIP_AND_QUESTGIVER;
            });
            assert_eq!(
                map.spell_go_targets(player, SPELL_TELEPORT_VISUAL).len(),
                1,
                "{entry} flashes its teleport visual as it lands"
            );
            let flags = map.creature(actor).map(|creature| creature.npc_flags);
            if entry == NPC_TERVOSH {
                assert_eq!(flags, Some(0), "Tervosh arrives without gossip or quests");
                assert_eq!(
                    map.motion_kind(actor),
                    Some(GeneratorKind::Waypoint),
                    "Tervosh walks his outro path"
                );
            } else {
                assert_eq!(flags, Some(GOSSIP_AND_QUESTGIVER));
                assert_eq!(
                    map.motion_kind(actor),
                    Some(GeneratorKind::Point),
                    "{entry} walks to its mark"
                );
            }
        }
    }

    /// Crossing into Sentry Point summons Archmage Tervosh, who flashes his teleport visual as he
    /// lands, and the guard within 15 yards of him turns to face him and salutes.
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`
    /// `AreaTrigger_at_sentry_point` (:774-794)
    #[tokio::test]
    async fn sentry_point_tervosh_flashes_as_he_lands_and_is_saluted() {
        let mut map = ScriptHarness::new().with_spells([visual(SPELL_TELEPORT_VISUAL_2)]);
        let player = map.spawn_player();
        map.take_quest(player, QUEST_MISSING_DIPLO_PT14);
        // Ten yards east of where Tervosh lands, facing away from him.
        let guard = map.spawn_creature(NPC_SENTRY_POINT_GUARD, |creature| {
            creature.position.x = TERVOSH_SPAWN.0 + 10.0;
            creature.position.y = TERVOSH_SPAWN.1;
            creature.position.z = TERVOSH_SPAWN.2;
            creature.position.orientation = 0.0;
        });

        assert!(SentryPoint.on_trigger(&mut map.event_ctx(player, player)));

        let facing = map
            .creature(guard)
            .map(|creature| creature.position.orientation)
            .expect("the guard stands on the map");
        assert!(
            (facing.rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI).abs() < 1e-3,
            "the guard turns west to face the landing Tervosh, got {facing}"
        );
        let tervosh = map
            .summon_requests()
            .iter()
            .find(|request| request.entry == NPC_TERVOSH)
            .map(|request| request.guid)
            .expect("Tervosh is summoned");
        let _ = map.spell_go_targets(player, SPELL_TELEPORT_VISUAL_2);
        map.land_summon(tervosh, player);
        assert_eq!(
            map.spell_go_targets(player, SPELL_TELEPORT_VISUAL_2).len(),
            1,
            "Tervosh flashes his teleport visual as he lands"
        );
    }
}
