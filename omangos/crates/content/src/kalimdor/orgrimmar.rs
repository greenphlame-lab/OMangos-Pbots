//! Orgrimmar scripts: the city captains who offer the Rallying Cry of the Dragonslayer buff while
//! a slain dragon's head hangs over the gates.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/orgrimmar.cpp`
//! [`GossipHello_npc_high_overlord_saurfang`, `GossipHello_npc_overlord_runthalak`].

use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::ScriptCtx;

/// The dragon-head trophy gameobjects over Orgrimmar's gates. upstream: the orgrimmar enum.
const GO_HEAD_OF_NEFARIAN_OG: u32 = 179_881;
const GO_HEAD_OF_ONYXIA_OG: u32 = 179_556;
/// The shared head-present gossip menu (the dragonslayer buff). upstream: `GOSSIP_HEAD_OG`.
const GOSSIP_HEAD_OG: u32 = 6024;
/// upstream: `GetClosestGameObjectWithEntry(..., 100.f)`.
const HEAD_RANGE: f32 = 100.0;

/// upstream: `GossipHello_npc_high_overlord_saurfang` — shows the dragonslayer-buff menu while
/// Onyxia's head hangs over the gates; otherwise the engine shows his default menu.
pub struct HighOverlordSaurfangAi;

impl CreatureScript for HighOverlordSaurfangAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        if ctx
            .nearest_gameobject_guid(GO_HEAD_OF_ONYXIA_OG, HEAD_RANGE)
            .is_some()
        {
            ctx.prepare_db_gossip(player, GOSSIP_HEAD_OG);
            return true;
        }
        false
    }
}

/// upstream: `GossipHello_npc_overlord_runthalak` — the Nefarian-head counterpart of
/// [`HighOverlordSaurfangAi`].
pub struct OverlordRunthalakAi;

impl CreatureScript for OverlordRunthalakAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        if ctx
            .nearest_gameobject_guid(GO_HEAD_OF_NEFARIAN_OG, HEAD_RANGE)
            .is_some()
        {
            ctx.prepare_db_gossip(player, GOSSIP_HEAD_OG);
            return true;
        }
        false
    }
}
