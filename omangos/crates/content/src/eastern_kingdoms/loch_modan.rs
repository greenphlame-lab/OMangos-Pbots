//! Loch Modan: Miran's "Protecting the Shipment" — escort the dwarf courier through the
//! pass, survive a Dark Iron ambush, and see the shipment through.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/loch_modan.cpp`
//! [`npc_miranAI`].

use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{ScriptCtx, TempSpawn};

/// Protecting the Shipment. upstream: `QUEST_PROTECTING_THE_SHIPMENT`.
const QUEST_PROTECTING_THE_SHIPMENT: u32 = 309;
/// upstream: the `SAY_*` `broadcast_text` ids (positive-id table).
const SAY_MIRAN_1: u32 = 510;
const SAY_MIRAN_2: u32 = 511;
const SAY_MIRAN_3: u32 = 498;
const SAY_DARK_IRON_RAIDER: u32 = 512;
/// The ambushers. upstream: `NPC_DARK_IRON_RAIDER`.
const NPC_DARK_IRON_RAIDER: u32 = 2149;
/// Miran's escort path (distinct from the entry). upstream: `MIRAN_ESCORT_PATH`.
const MIRAN_ESCORT_PATH: u32 = 1379;
/// The two ambush spawn points. upstream: `m_afAmbushSpawn`.
const AMBUSH_SPAWNS: [(f32, f32, f32, f32); 2] = [
    (-5_705.012, -3_736.657, 318.567, 0.576),
    (-5_696.194, -3_736.78, 318.581, 2.409),
];
/// The raiders despawn as corpses 25 s out. upstream: `TEMPSPAWN_CORPSE_TIMED_DESPAWN, 25000`.
const RAIDER_DESPAWN_MS: u32 = 25_000;
/// Miran walks off 15 s after delivering. upstream: `ForcedDespawn(15000)`.
const MIRAN_DESPAWN_MS: u32 = 15_000;

/// upstream: `npc_miranAI` — a guarded courier escort: Miran narrates the trek, is ambushed by
/// two Dark Iron Raiders at the pass (they attack him; clearing them resumes the walk), and
/// completes the quest at the end before heading off.
#[derive(Default)]
pub struct MiranAi {
    /// Live ambushers; clearing them resumes the escort. upstream: `m_uiDwarves`.
    raiders_alive: u8,
}

impl CreatureScript for MiranAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → Start on the dedicated escort path.
        if quest == QUEST_PROTECTING_THE_SHIPMENT {
            ctx.start_escort_path(Some(player), quest, MIRAN_ESCORT_PATH);
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        match point_id {
            16 => ctx.broadcast_text(SAY_MIRAN_1, None),
            17 => {
                // The pass: pause and spring the Dark Iron ambush.
                ctx.set_escort_paused(true);
                let me = ctx.me();
                for &(x, y, z, o) in &AMBUSH_SPAWNS {
                    ctx.summon_at(
                        NPC_DARK_IRON_RAIDER,
                        (x, y, z, o),
                        TempSpawn::corpse_timed(RAIDER_DESPAWN_MS),
                        Some(me),
                        None,
                    );
                }
            }
            21 => {
                // Delivered: reward, then walk off.
                ctx.broadcast_text(SAY_MIRAN_3, None);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_PROTECTING_THE_SHIPMENT);
                }
                ctx.set_escort_paused(true);
                ctx.despawn_after(MIRAN_DESPAWN_MS);
            }
            _ => {}
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: JustSummoned — the raider attacks Miran and taunts.
        if entry == NPC_DARK_IRON_RAIDER {
            self.raiders_alive += 1;
            ctx.broadcast_text_by(summon, SAY_DARK_IRON_RAIDER, None);
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // upstream: SummonedCreatureJustDied — the cleared ambush resumes the escort.
        if entry == NPC_DARK_IRON_RAIDER {
            self.raiders_alive = self.raiders_alive.saturating_sub(1);
            if self.raiders_alive == 0 {
                ctx.broadcast_text(SAY_MIRAN_2, None);
                ctx.set_escort_paused(false);
            }
        }
    }
}
