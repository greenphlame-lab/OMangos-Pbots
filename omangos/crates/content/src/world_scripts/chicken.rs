//! The CLUCK! chicken: `/chicken` at it long enough and it befriends you with the
//! quest; `/cheer` once the quest is complete to finish the trade.
//!
//! upstream: `scripts/world/npcs_special.cpp` `npc_chicken_cluckAI` (quest 3861).

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::ScriptCtx;

/// upstream: `npcs_special.cpp` `EMOTE_CLUCK_TEXT1/2`.
const EMOTE_CLUCK_TEXT1: i32 = -1_000_204;
const EMOTE_CLUCK_TEXT2: i32 = -1_000_205;
/// upstream: quest 3861 "CLUCK!".
const QUEST_CLUCK: u32 = 3861;
/// upstream: `FACTION_FRIENDLY` / `FACTION_CHICKEN`.
const FACTION_FRIENDLY: u32 = 35;
const FACTION_CHICKEN: u32 = 31;
/// upstream: `UNIT_NPC_FLAG_QUESTGIVER`.
const NPC_FLAG_QUESTGIVER: u32 = 0x2;
/// upstream: `TEXTEMOTE_CHICKEN` / `TEXTEMOTE_CHEER`.
const TEXTEMOTE_CHICKEN: u32 = 22;
const TEXTEMOTE_CHEER: u32 = 21;
/// upstream: `quests::status::COMPLETE` (ready to turn in).
const QUEST_STATUS_COMPLETE: u8 = 1;
/// upstream: `m_uiResetFlagTimer` — the window before the event re-arms.
const RESET_FLAG_MS: u32 = 20_000;

/// upstream: `npc_chicken_cluckAI`.
pub struct ChickenCluckAi {
    reset_flag_ms: u32,
}

impl Default for ChickenCluckAi {
    fn default() -> Self {
        ChickenCluckAi {
            reset_flag_ms: RESET_FLAG_MS,
        }
    }
}

impl ChickenCluckAi {
    /// upstream: `Reset` — back to an ordinary hostile chicken.
    fn rearm(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.reset_flag_ms = RESET_FLAG_MS;
        ctx.set_faction(FACTION_CHICKEN);
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, false);
    }
}

impl CreatureScript for ChickenCluckAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.rearm(ctx);
    }

    fn receive_emote(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, emote: u32) {
        if emote == TEXTEMOTE_CHICKEN && rand::rng().random_range(0..50) == 0 {
            ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, true);
            ctx.set_faction(FACTION_FRIENDLY);
            ctx.script_text(EMOTE_CLUCK_TEXT1, None);
        } else if emote == TEXTEMOTE_CHEER
            && ctx.quest_status(player, QUEST_CLUCK) == QUEST_STATUS_COMPLETE
        {
            ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, true);
            ctx.set_faction(FACTION_FRIENDLY);
            ctx.script_text(EMOTE_CLUCK_TEXT2, None);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The befriended window closes after 20s so the next player starts over.
        // upstream: `UpdateAI`'s EnterEvadeMode (whose effect here is Reset()).
        if ctx.npc_flags() & NPC_FLAG_QUESTGIVER != 0 {
            if self.reset_flag_ms < diff {
                self.rearm(ctx);
            } else {
                self.reset_flag_ms -= diff;
            }
        }
    }
}
