//! Redridge Mountains: Corporal Keeshan (the Missing in Action escort — the freed POW marches
//! the player back to Lakeshire, resting once along the way).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/redridge_mountains.cpp`
//! [`npc_corporal_keeshan_escortAI`].

use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{EscortStart, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN};

/// Missing in Action. upstream: `QUEST_MISSING_IN_ACTION`.
const QUEST_MISSING_IN_ACTION: u32 = 219;
/// His waypoint path. upstream: `KEESHAN_PATH_ID`.
const KEESHAN_PATH_ID: u32 = 349;
/// upstream: the `SAY_CORPORAL_KEESHAN_*` `broadcast_text` ids.
const SAY_CORPORAL_KEESHAN_1: u32 = 25;
const SAY_CORPORAL_KEESHAN_2: u32 = 26;
const SAY_CORPORAL_KEESHAN_3: u32 = 27;
const SAY_CORPORAL_KEESHAN_4: u32 = 30;
/// `FACTION_ESCORT_A_NEUTRAL_ACTIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_A_NEUTRAL_ACTIVE: u32 = 231;
/// `UNIT_STAND_STATE_STAND` / `_SIT`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_SIT: u8 = 1;

/// upstream: `npc_corporal_keeshan_escortAI` — accepting Missing in Action starts the escort; he
/// sits to rest then stands to resume, and rewards the quest at the end of the path.
#[derive(Default)]
pub struct CorporalKeeshanAi;

impl CreatureScript for CorporalKeeshanAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → AI_EVENT_START_ESCORT → greeting + escort faction + Start.
        if quest != QUEST_MISSING_IN_ACTION {
            return;
        }
        ctx.broadcast_text(SAY_CORPORAL_KEESHAN_1, Some(player));
        ctx.set_faction_temporary(FACTION_ESCORT_A_NEUTRAL_ACTIVE, TEMPFACTION_RESTORE_RESPAWN);
        // upstream: `Start(false, invoker, quest, true, false, KEESHAN_PATH_ID)` — instant respawn.
        ctx.start_escort_with(
            Some(player),
            quest,
            KEESHAN_PATH_ID,
            EscortStart::WALK_INSTANT_RESPAWN,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            25 => {
                ctx.set_stand_state(STAND_STATE_SIT);
                if let Some(player) = ctx.escort_player() {
                    ctx.broadcast_text(SAY_CORPORAL_KEESHAN_2, Some(player));
                }
            }
            26 => {
                ctx.set_stand_state(STAND_STATE_STAND);
                if let Some(player) = ctx.escort_player() {
                    ctx.broadcast_text(SAY_CORPORAL_KEESHAN_3, Some(player));
                }
            }
            69 => {
                // quest_complete: reward the freed-POW turn-in.
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_MISSING_IN_ACTION);
                    ctx.broadcast_text(SAY_CORPORAL_KEESHAN_4, Some(player));
                }
            }
            _ => {}
        }
    }
}
