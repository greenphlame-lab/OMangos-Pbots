//! Teldrassil scripts: Mist (the white tiger led home to Arynia — "Mist") and Treshala
//! Fallowbrook (her grieving cry on completing "Mortality Wanes").
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/teldrassil.cpp` /
//! `vmangos-core/src/scripts/kalimdor/teldrassil/teldrassil.cpp`
//! [`npc_mistAI`] + [`QuestComplete_npc_treshala_fallowbrook`] (cmangos inert/missing for Treshala).

use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::ScriptCtx;

/// Mist. upstream: `QUEST_MIST`.
const QUEST_MIST: u32 = 938;
/// Arynia Cloudsbreak, whom Mist is led to. upstream: `NPC_ARYNIA`.
const NPC_ARYNIA: u32 = 3519;
/// upstream: `SAY_AT_HOME` (Arynia speaks) / `EMOTE_AT_HOME` (Mist).
const SAY_AT_HOME: i32 = -1_000_323;
const EMOTE_AT_HOME: i32 = -1_000_324;
/// `FACTION_DARNASSUS`. upstream: the follow faction.
const FACTION_DARNASSUS: u32 = 79;
/// How near Arynia ends the reunion. upstream: the `IsWithinDist(10.0f)` check.
const ARYNIA_REACH: f32 = 10.0;

/// upstream: `npc_mistAI` — a `FollowerAI` tiger led to Arynia Cloudsbreak; the reunion
/// rewards the quest and ends the follow.
#[derive(Default)]
pub struct MistAi {
    /// Reunited with Arynia. upstream: `STATE_FOLLOW_COMPLETE`.
    done: bool,
}

impl CreatureScript for MistAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.done = false;
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_mist → StartFollow.
        if quest == QUEST_MIST {
            ctx.start_follow_quest(player, FACTION_DARNASSUS, quest);
        }
    }

    fn reacts_to_sight(&self) -> bool {
        !self.done
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: MoveInLineOfSight — reaching Arynia ends the reunion.
        if self.done
            || ctx.victim().is_some()
            || ctx.unit_entry(who) != NPC_ARYNIA
            || !ctx.within_dist(who, ARYNIA_REACH)
        {
            return;
        }
        // Arynia greets Mist, Mist nuzzles home. upstream: DoScriptText(SAY_AT_HOME, pWho)
        // + DoComplete's EMOTE.
        ctx.creature_text(who, SAY_AT_HOME, None);
        ctx.script_text(EMOTE_AT_HOME, None);
        if let Some(player) = ctx.follow_leader()
            && ctx.quest_incomplete(player, QUEST_MIST)
        {
            ctx.complete_quest_event(player, QUEST_MIST);
        }
        ctx.set_follow_complete(false);
        self.done = true;
    }
}

// ───────────────────────── npc_treshala_fallowbrook ─────────────────────────

/// Mortality Wanes. upstream: `QUEST_MORTALITY_WANES`.
const QUEST_MORTALITY_WANES: u32 = 1142;
/// `EMOTE_ONESHOT_CRY`. upstream: SharedDefines.h.
const EMOTE_ONESHOT_CRY: u32 = 18;

/// upstream: `QuestComplete_npc_treshala_fallowbrook` — Treshala (4521) cries when "Mortality
/// Wanes" is handed in (she learns of her son's death).
pub struct TreshalaFallowbrookAi;

impl CreatureScript for TreshalaFallowbrookAi {
    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        // upstream: the `EMOTE_ONESHOT_CRY` on the quest's reward.
        if quest == QUEST_MORTALITY_WANES {
            ctx.emote(EMOTE_ONESHOT_CRY);
        }
    }
}
