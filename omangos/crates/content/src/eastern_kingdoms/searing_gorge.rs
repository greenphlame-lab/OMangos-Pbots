//! Searing Gorge: "Rise, Obsidion!" (quest 3566) — the Dying Archaeologist sends a player to wake
//! the slumbering golem Obsidion. Obsidion lies dead and immune until the quest is accepted, then
//! summons Dorius, who delivers a graveside monologue, morphs into Lathoric the Black, and finishes
//! his taunt — at which point Obsidion rises and the pair turn on the player.
//!
//! Adaptations: the C++ captures the accepting player (and group) into Obsidion's player list and
//! attacks the first online member when the monologue ends; with no player payload on the cross-AI
//! signal, Obsidion instead opens on the nearest player at the fight transition — the same result.
//! The vmangos dialogue ladder's `+= 10` jump arithmetic is a no-op quirk; the *intended* sequence
//! (Dorius D1–D6 → morph → Lathoric L1 → L2 → fight) is implemented directly. The monologue text
//! ids (vmangos `broadcast_text` 4391–4399) are absent from the 1.12 DB this port loads, so the lines
//! are silent — a data-block on the *text*, not the event, which plays out in full.
//!
//! Also ports **Dorius Stonetender** ([`DoriusStonetenderAi`], creature 8284 — a different Dorius):
//! the "Suntara Stones" (3367) escort out of the Slag Pit, ending when a Dark Iron Marksman shoots
//! him down.
//!
//! upstream: vmangos `src/scripts/eastern_kingdoms/searing_gorge/searing_gorge.cpp`
//! [`npc_obsidionAI`], [`GossipHello_npc_dying_archaeologist`],
//! [`QuestAccept_npc_dying_archaeologist`] (cmangos inert/missing).
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/searing_gorge.cpp`
//! [`npc_dorius_stonetenderAI`].

use rand::seq::IndexedRandom;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{
    EscortStart, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
    TempSpawn,
};

/// Rise, Obsidion! upstream: `QUEST_RISE_OBSIDION`.
const QUEST_RISE_OBSIDION: u32 = 3566;

/// Dorius, the summoned mourner. upstream: `NPC_DORIUS`.
const NPC_DORIUS: u32 = 8421;
/// Lathoric the Black — what Dorius is revealed to be. upstream: `NPC_LATHORIC_THE_BLACK`.
const NPC_LATHORIC_THE_BLACK: u32 = 8391;
/// Obsidion himself. upstream: `NPC_OBSIDION`.
const NPC_OBSIDION: u32 = 8400;

/// Ground Smash — Obsidion's `AoE` stun. upstream: `SPELL_GROUND_SMASH`.
const SPELL_GROUND_SMASH: u32 = 12_734;
/// Knock Away — his threat-shedding knockback. upstream: `SPELL_KNOCK_AWAY`.
const SPELL_KNOCK_AWAY: u32 = 10_101;

/// Where Dorius is summoned at the foot of the grave. upstream: the `SummonCreature` coordinates.
const DORIUS_SPAWN: (f32, f32, f32, f32) = (-6_460.25, -1_244.86, 180.36, 3.04);
/// Dorius despawns after three minutes if the event stalls. upstream:
/// `TEMPSUMMON_TIMED_OR_DEAD_DESPAWN, 3 * MINUTE * IN_MILLISECONDS`.
const DORIUS_DESPAWN_MS: u32 = 180_000;

/// `UNIT_STAND_STATE_DEAD` / `_STAND`. upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;
const STAND_STATE_STAND: u8 = 0;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER` | `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;

/// How long Obsidion waits before Dorius's first line, and between every line. upstream:
/// `m_uiTalkTimer` (`5000` on start, `6000` between).
const TALK_FIRST_MS: u32 = 5_000;
const TALK_STEP_MS: u32 = 6_000;
/// How close a player must be for Obsidion to open on them when the monologue ends — visible range.
const FIGHT_TARGET_RANGE: f32 = 100.0;
/// Combat ability cooldowns. upstream: `m_uiGroundSmashTimer` / `m_uiKnockAwayTimer`.
const GROUND_SMASH_MS: u32 = 8_000;
const KNOCK_AWAY_MS: u32 = 12_000;

/// The cross-AI signal the Dying Archaeologist raises on Obsidion to start the event. upstream: the
/// `QuestAccept` handler calling `pObsidionAI->StartEvent()` directly.
const NOTIFY_START_EVENT: u32 = 1;

/// The monologue lines, in delivery order. The first six are Dorius's (D1–D6); the morph to Lathoric
/// happens before L1; L2 ends the monologue and triggers the fight. upstream: the `SAY_DORIUS*` /
/// `SAY_LATHORIC*` ladder, reordered to its intended sequence. (D7/`EMOTE_DORIUS7` 4399 is never
/// reached in the upstream ladder, so it is not part of the sequence.)
const MONOLOGUE: [i32; 8] = [
    4393, // SAY_DORIUS1
    4394, // SAY_DORIUS2
    4395, // SAY_DORIUS3
    4396, // SAY_DORIUS4
    4397, // SAY_DORIUS5
    4398, // SAY_DORIUS6
    4391, // SAY_LATHORIC1 (spoken as Lathoric)
    4392, // SAY_LATHORIC2 (last line → fight)
];
/// Index of the first Lathoric line; the morph fires when the ladder reaches it.
const LATHORIC_LINE_START: usize = 6;

/// The staged Obsidion event. The same AI is bound to Obsidion (it drives everything); Dorius is a
/// summon it steers.
///
/// upstream: `npc_obsidionAI`.
#[derive(Default)]
pub struct ObsidionAi {
    /// Whether the staged event is underway. upstream: `m_IsEventRunning`.
    event_running: bool,
    /// The summoned Dorius/Lathoric. upstream: `m_Dorius`.
    dorius: Option<ObjectGuid>,
    /// Whether Dorius has been morphed into Lathoric yet. upstream: implicit in the `UpdateEntry`
    /// guard.
    morphed: bool,
    /// Index of the next monologue line, or [`MONOLOGUE`]'s length once the monologue is done.
    /// upstream: `m_nextText` (collapsed to a plain cursor).
    line: usize,
    /// Time left before the next monologue line. upstream: `m_uiTalkTimer`.
    talk_timer: u32,
    /// Whether the fight has begun. Separates the monologue phase from the combat rotation.
    fighting: bool,
    /// Time left on Ground Smash. upstream: `m_uiGroundSmashTimer`.
    ground_smash_timer: u32,
    /// Time left on Knock Away. upstream: `m_uiKnockAwayTimer`.
    knock_away_timer: u32,
}

impl ObsidionAi {
    /// Pose Obsidion back to his dormant, immune corpse and clear all event state. upstream:
    /// `Reset` (and `JustRespawned`).
    fn lie_dormant(&mut self, ctx: &mut ScriptCtx<'_>) {
        if let Some(dorius) = self.dorius.take() {
            // upstream: `cr->DeleteLater()` — drop the summon if it is still around.
            ctx.remove_summon(dorius);
        }
        *self = Self::default();
        self.ground_smash_timer = GROUND_SMASH_MS;
        self.knock_away_timer = KNOCK_AWAY_MS;
        ctx.set_stand_state(STAND_STATE_DEAD);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
    }

    /// Begin the staged monologue: summon Dorius and arm the first line. upstream: `StartEvent`.
    fn start_event(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.event_running {
            return;
        }
        self.event_running = true;
        self.line = 0;
        self.talk_timer = TALK_FIRST_MS;
        // `notify` arrival = NPC_DORIUS, so `on_summoned` records the guid.
        ctx.summon_at(
            NPC_DORIUS,
            DORIUS_SPAWN,
            TempSpawn::timed_ooc(DORIUS_DESPAWN_MS),
            None,
            None,
        );
    }

    /// Advance the monologue one beat. upstream: the not-in-combat talk block in `UpdateAI`.
    fn advance_monologue(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(dorius) = self.dorius else {
            return;
        };

        // upstream: the morph to Lathoric happens as the ladder reaches the first Lathoric line.
        if self.line == LATHORIC_LINE_START && !self.morphed {
            ctx.morph_creature(dorius, NPC_LATHORIC_THE_BLACK);
            self.morphed = true;
        }

        if self.talk_timer > diff {
            self.talk_timer -= diff;
            return;
        }

        if let Some(&line) = MONOLOGUE.get(self.line) {
            ctx.creature_text(dorius, line, None);
            self.line += 1;
            self.talk_timer = TALK_STEP_MS;
        }
    }

    /// The monologue is over: Obsidion rises and the pair set on the nearest player. upstream: the
    /// `m_nextText == SAY_LATHORIC2` fight transition.
    fn begin_fight(&mut self, ctx: &mut ScriptCtx<'_>) {
        let Some(target) = ctx
            .players_within_guids(FIGHT_TARGET_RANGE)
            .into_iter()
            .next()
        else {
            return;
        };
        self.fighting = true;
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
        ctx.attack(target);

        if let Some(lathoric) = self.dorius {
            ctx.set_unit_flag_on(lathoric, UNIT_FLAG_IMMUNE_TO_PLAYER, false);
            ctx.start_attack(lathoric, target);
        }
    }

    /// The combat rotation once Obsidion is up. upstream: the fighting block of `UpdateAI`.
    fn fight(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(victim) = ctx.victim() else {
            return;
        };

        if self.ground_smash_timer < diff {
            if ctx.cast(victim, SPELL_GROUND_SMASH) {
                self.ground_smash_timer = GROUND_SMASH_MS;
            }
        } else {
            self.ground_smash_timer -= diff;
        }

        if self.knock_away_timer < diff {
            if ctx.cast(victim, SPELL_KNOCK_AWAY) {
                self.knock_away_timer = KNOCK_AWAY_MS;
            }
        } else {
            self.knock_away_timer -= diff;
        }
    }
}

impl CreatureScript for ObsidionAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.lie_dormant(ctx);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == NOTIFY_START_EVENT {
            self.start_event(ctx);
        }
    }

    fn on_summoned(&mut self, _ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        if entry == NPC_DORIUS {
            self.dorius = Some(summon);
        }
    }

    fn on_summon_despawn(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // upstream: `SummonedCreatureDespawn` — if Lathoric leaves while Obsidion is not fighting,
        // reset the whole event.
        if self.dorius == Some(summon) && !self.fighting {
            self.lie_dormant(ctx);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: `Aggro` clears the immunity so a pre-emptive pull still lets him be fought.
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if !self.event_running {
            return;
        }

        if !self.fighting {
            if self.line < MONOLOGUE.len() {
                self.advance_monologue(ctx, diff);
                return;
            }
            // Monologue exhausted — rise and fight.
            self.begin_fight(ctx);
            return;
        }

        self.fight(ctx, diff);
    }
}

/// The Dying Archaeologist (8417) — the questgiver who wakes Obsidion. upstream:
/// `GossipHello_npc_dying_archaeologist` / `QuestAccept_npc_dying_archaeologist`.
pub struct DyingArchaeologistAi;

impl CreatureScript for DyingArchaeologistAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid) -> bool {
        // upstream: if Obsidion is already up nearby, fall through to the default menu; otherwise the
        // C++ prepares the quest menu. Either way the engine's default quest menu is what we want, so
        // let it run.
        let _obsidion_up = ctx.nearest_creature(NPC_OBSIDION, FIGHT_TARGET_RANGE);
        false
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        if quest != QUEST_RISE_OBSIDION {
            return;
        }
        // upstream: find Obsidion; only start if he is up and not already running the event. The
        // running guard lives in Obsidion's own `start_event`.
        if let Some(obsidion) = ctx.nearest_creature(NPC_OBSIDION, FIGHT_TARGET_RANGE)
            && ctx.unit_alive(obsidion)
        {
            ctx.notify(obsidion, NOTIFY_START_EVENT);
        }
    }
}

// ── npc_dorius_stonetender (the "Suntara Stones" escort) ────────────────────────────────────────
// upstream: searing_gorge.cpp `npc_dorius_stonetenderAI`.
//
// A *different* Dorius from the summoned mourner above: creature 8284, the Dark Iron prisoner
// playing dead outside the Slag Pit. Accepting "Suntara Stones" (3367) stands him up, swaps him to
// the active escort faction and walks him out along path 8284. Halfway he stops to point the player
// at the stones; near the end he turns to face them. Dark Iron Steelshifters ambush the route (the
// path's own DB scripts summon them) and charge him as they land. The escort ends when a Dark Iron
// Marksman's shot (12198) fells him: the player and their group get event credit for 3367, and the
// death scene — his last words, the fall, the respawned object, the four-minute despawn — is the
// DB relay script 8284.

/// Suntara Stones. upstream: `QUEST_ID_SUNTARA_STONES`.
const QUEST_SUNTARA_STONES: u32 = 3367;
/// His `waypoint_path` id — also his creature entry. upstream: `PATH_ID`.
const DORIUS_PATH_ID: u32 = 8284;
/// The relay script that plays his death scene. upstream: `RELAY_SCRIPT_FINISHED`.
const DORIUS_RELAY_FINISHED: u32 = 8284;
/// His three aggro barks (`broadcast_text`). upstream: `SAY_DORIUS_AGGRO_1`..`_3`.
const SAY_DORIUS_AGGRO: [u32; 3] = [4351, 4352, 4353];
/// The line he says while pointing the player onward. upstream: `SAY_DORIUS_TO_PLAYER`.
const SAY_DORIUS_TO_PLAYER: u32 = 4354;
/// The Dark Iron ambushers the route's DB scripts summon. upstream: `NPC_DARK_IRON_STEELSHIFTER`.
const NPC_DARK_IRON_STEELSHIFTER: u32 = 8337;
/// The marksman's shot that ends the escort. upstream: `SPELL_MARKSMAN_HIT`.
const SPELL_MARKSMAN_HIT: u32 = 12_198;
/// `FACTION_ESCORT_A_NEUTRAL_ACTIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_A_NEUTRAL_ACTIVE: u32 = 231;
/// `EMOTE_ONESHOT_POINT`. upstream: SharedDefines.h.
const EMOTE_ONESHOT_POINT: u32 = 25;
/// The waypoint where he stops to point the player at the stones. upstream: `WaypointReached(37)`.
const DORIUS_POINT_WAYPOINT: u32 = 37;
/// The waypoint where he turns back to face the player. upstream: `WaypointReached(53)`.
const DORIUS_FACE_WAYPOINT: u32 = 53;
/// The move point a summoned Steelshifter charges from. upstream: `SummonedMovementInform(..., 2)`.
const STEELSHIFTER_CHARGE_POINT: u32 = 2;

/// upstream: `npc_dorius_stonetenderAI`.
pub struct DoriusStonetenderAi;

impl CreatureScript for DoriusStonetenderAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // He plays dead in the dirt until someone takes his quest. upstream: `Reset`'s
        // `if (!HasEscortState(STATE_ESCORT_ESCORTING)) SetStandState(UNIT_STAND_STATE_DEAD)`.
        if !ctx.is_escorting() {
            ctx.set_stand_state(STAND_STATE_DEAD);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: `Aggro` — one of three barks at whoever pulled (`urand(0, 2)`).
        if let Some(&line) = SAY_DORIUS_AGGRO.choose(&mut rand::rng()) {
            ctx.broadcast_text(line, Some(who));
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: `QuestAccept` → `SendAIEvent(AI_EVENT_START_ESCORT)` → `ReceiveAIEvent`.
        if quest != QUEST_SUNTARA_STONES {
            return;
        }
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.set_faction_temporary(
            FACTION_ESCORT_A_NEUTRAL_ACTIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
        // upstream: `Start(false, invoker, quest, true, false, PATH_ID)` — instant respawn.
        ctx.start_escort_with(
            Some(player),
            quest,
            DORIUS_PATH_ID,
            EscortStart::WALK_INSTANT_RESPAWN,
        );
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // The marksman's shot is the end of the road: credit the escorting player (and their group),
        // hand the death scene to the relay script, and close the escort so his fall does not fail
        // the quest he just completed. upstream: `SpellHit` → `RewardPlayerAndGroupAtEventExplored`
        // + `ScriptsStart(SCRIPT_TYPE_RELAY, RELAY_SCRIPT_FINISHED)` + `End()`.
        if spell != SPELL_MARKSMAN_HIT {
            return;
        }
        if let Some(player) = ctx.escort_player() {
            ctx.complete_quest_event(player, QUEST_SUNTARA_STONES);
        }
        ctx.start_relay(DORIUS_RELAY_FINISHED);
        ctx.end_escort();
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point_id: u32,
    ) {
        // An ambusher that finished its approach turns on him. upstream: `SummonedMovementInform`.
        if point_id == STEELSHIFTER_CHARGE_POINT
            && ctx.unit_entry(summon) == NPC_DARK_IRON_STEELSHIFTER
        {
            let me = ctx.me();
            ctx.start_attack(summon, me);
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: `WaypointReached` — the mid-route pointer and the closing turn.
        let Some(player) = ctx.escort_player() else {
            return;
        };
        if point_id == DORIUS_POINT_WAYPOINT {
            ctx.broadcast_text(SAY_DORIUS_TO_PLAYER, Some(player));
            ctx.emote(EMOTE_ONESHOT_POINT);
        } else if point_id == DORIUS_FACE_WAYPOINT {
            ctx.face_object(player);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LATHORIC_LINE_START, MONOLOGUE};

    #[test]
    fn monologue_morphs_to_lathoric_before_its_final_two_lines() {
        // Arrange / Act — the table's shape encodes the event beats.
        let lathoric_lines = &MONOLOGUE[LATHORIC_LINE_START..];

        // Assert — six Dorius lines precede the morph, then exactly the two Lathoric lines, ending
        // on SAY_LATHORIC2 (4392), the fight trigger.
        assert_eq!(LATHORIC_LINE_START, 6);
        assert_eq!(lathoric_lines, &[4391, 4392]);
        assert_eq!(*MONOLOGUE.last().expect("monologue is non-empty"), 4392);
    }
}
