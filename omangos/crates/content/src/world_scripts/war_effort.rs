//! The Ahn'Qiraj War Effort: the cross-faction resource drive that opens the Gates of AQ.
//! The collector NPCs ([`WarEffortAi`]) feed every resource turn-in into the server-wide
//! [`world_core::world_state`] tally; the three Silithus colossi ([`SilithusBossAi`]) record
//! their deaths for the ten-hour war; and the Scarab Gong ([`ScarabGong`]) rings the
//! gather→war transition once the resources are in.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/war_effort.cpp`
//! (`QuestRewarded_war_effort`, `SilithusBossAI`, `go_scarab_gong`).

use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, GoUseScript};
use world_core::world::{EventCtx, ScriptCtx};
use world_core::world_state::{AqPhase, SilithusBoss};

/// The War Effort resource each turn-in quest feeds, by `AQResources` index (0–29; the trailing
/// five are the Horde copies of the last five Alliance resources). `None` for any other quest.
/// upstream: the `QuestRewarded_war_effort` quest→resource switch.
fn resource_for_quest(quest: u32) -> Option<usize> {
    Some(match quest {
        // Horde-gathered shared resources (indices 0–9).
        8549 | 8550 => 0, // peacebloom
        8611 | 8612 => 1, // lean wolf steak
        8542 | 8543 => 2, // tin bar
        8604 | 8605 => 3, // wool bandage
        8580 | 8581 => 4, // firebloom
        8588 | 8589 => 5, // heavy leather
        8545 | 8546 => 6, // mithril bar
        8607 | 8608 => 7, // mageweave bandage
        8600 | 8601 => 8, // rugged leather
        8615 | 8616 => 9, // baked salmon
        // Alliance-gathered shared resources (indices 10–19).
        8511 | 8512 => 10, // light leather
        8517 | 8518 => 11, // linen bandage
        8513 | 8514 => 12, // medium leather
        8503 | 8504 => 13, // stranglekelp
        8524 | 8525 => 14, // rainbow fin albacore
        8494 | 8495 => 15, // iron bar
        8526 | 8527 => 16, // roast raptor
        8520 | 8521 => 17, // silk bandage
        8499 | 8500 => 18, // thorium bar
        8509 | 8510 => 19, // arthas' tears
        // Faction-specific Alliance resources (indices 20–24).
        8492 | 8493 => 20, // copper bar (Alliance)
        8505 | 8506 => 21, // purple lotus (Alliance)
        8515 | 8516 => 22, // thick leather (Alliance)
        8528 | 8529 => 23, // spotted yellowtail (Alliance)
        8522 | 8523 => 24, // runecloth bandage (Alliance)
        // Faction-specific Horde resources (indices 25–29).
        8532 | 8533 => 25, // copper bar (Horde)
        8582 | 8583 => 26, // purple lotus (Horde)
        8590 | 8591 => 27, // thick leather (Horde)
        8613 | 8614 => 28, // spotted yellowtail (Horde)
        8609 | 8610 => 29, // runecloth bandage (Horde)
        _ => return None,
    })
}

/// upstream: `QuestRewarded_war_effort` (the `npc_war_effort` collectors) — every War Effort
/// turn-in adds its required item count to that resource's shared, server-wide tally.
pub struct WarEffortAi;

impl CreatureScript for WarEffortAi {
    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        if let Some(resource) = resource_for_quest(quest) {
            let count = ctx.quest_req_item_count(quest);
            ctx.war_effort_progress(resource, count);
        }
    }
}

// ───────────────────────────── npc_silithus_boss ─────────────────────────────

/// The three Silithus colossi. upstream: `NPC_COLOSSUS_OF_*`.
const NPC_COLOSSUS_OF_ZORA: u32 = 15_740;
const NPC_COLOSSUS_OF_REGAL: u32 = 15_741;
const NPC_COLOSSUS_OF_ASHI: u32 = 15_742;
/// Their awakening yells. upstream: the `JustRespawned` `broadcast_text` ids.
const SAY_AWAKEN_ASHI: u32 = 11_426;
const SAY_AWAKEN_REGAL: u32 = 11_424;
const SAY_AWAKEN_ZORA: u32 = 11_425;

/// upstream: `SilithusBossAI` — a Silithus War Effort colossus. It bellows on waking and, on
/// death, records itself so the ten-hour war remembers which colossi already fell. Combat is
/// the engine's plain melee (the upstream `CombatAI(creature, 0)` has no scripted abilities).
pub struct SilithusBossAi;

impl CreatureScript for SilithusBossAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: JustRespawned bellows. There is no respawn-only hook, so this plays on the
        // spawn reset (and harmlessly again on a rare evade).
        let say = match ctx.entry() {
            NPC_COLOSSUS_OF_ASHI => SAY_AWAKEN_ASHI,
            NPC_COLOSSUS_OF_REGAL => SAY_AWAKEN_REGAL,
            NPC_COLOSSUS_OF_ZORA => SAY_AWAKEN_ZORA,
            _ => return,
        };
        ctx.broadcast_text(say, None);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: JustDied → SetSilithusBossKilled.
        let boss = match ctx.entry() {
            NPC_COLOSSUS_OF_REGAL => SilithusBoss::Regal,
            NPC_COLOSSUS_OF_ZORA => SilithusBoss::Zora,
            _ => SilithusBoss::Ashi,
        };
        ctx.set_silithus_boss_killed(boss);
    }
}

// ───────────────────────────── go_scarab_gong ─────────────────────────────

/// Bang a Gong. upstream: `QUEST_BANG_A_GONG`.
const QUEST_BANG_A_GONG: u32 = 8743;

/// upstream: `go_scarab_gong` — the Scarab Gong at the Gates of Ahn'Qiraj. Once the resources
/// are transported (the War Effort is in `GongTime`), turning in "Bang a Gong" rings it and
/// begins the ten-hour war. The zone-wide gong/Qiraji broadcast yells are cosmetic and not
/// modelled here.
pub struct ScarabGong;

impl GoUseScript for ScarabGong {
    fn on_use(&self, _ctx: &mut EventCtx<'_>) -> bool {
        false
    }

    fn on_quest_rewarded(&self, ctx: &mut EventCtx<'_>, quest: u32) {
        if quest == QUEST_BANG_A_GONG && ctx.aq_phase() == AqPhase::GongTime {
            ctx.aq_transition(AqPhase::TenHourWar);
        }
    }
}
