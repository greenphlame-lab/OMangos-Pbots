//! Factory `InitTaxiNodes` — grant a bot its flight network at creation.
//!
//! DELIBERATE LIVING-WORLD CHEAT — this SUPERSEDES `PlayerbotFactory::InitTaxiNodes` (which walks
//! `overworldTaxiNodeLevelsA/H` and gates each node by level / continent, randomly skipping some).
//! A bot has no client, so it never sends the gossip-hello opcode that teaches a real player a flight
//! path on arrival (`taxi_state::taxi_learn_node` only fires from client packet handlers) — and
//! simulating that gradual discovery buys nothing. A bot only PRETENDS to be a real player, so here it
//! may simply KNOW every flight path for its faction. That lets the travel layer always route a long
//! journey by TAXI (walk to the flight master → fly) instead of walking a low bot through over-level
//! zones. Knowing a node never sends the bot anywhere unsafe: WHERE it flies is chosen (and
//! level/faction-gated) by the travel chooser (`tick_take_taxi` + the faction/zone-level travel gate),
//! not by which nodes it knows.
//!
//! The team + continent filter still lives in `BotBridge::CB_GetOverworldTaxiNodes`
//! (`get_overworld_taxi_nodes`), so a bot is granted its OWN faction's overworld network — every node
//! of it, ungated.

use super::FactoryTransaction;

/// Grant the bot its faction's entire overworld flight network at creation — ungated (see the module
/// docs for why this deliberately cheats past the upstream level/continent gates). `level` and
/// `start_map` are retained for call-site parity with the C++ `InitTaxiNodes` signature but no longer
/// gate anything.
// upstream (superseded): classic/src/modules/PlayerBots/playerbot/PlayerbotFactory.cpp [PlayerbotFactory::InitTaxiNodes]
pub fn init_taxi_nodes(tx: &mut FactoryTransaction<'_>, _level: u32, team: u8, _start_map: u32) {
    let nodes = tx.get_overworld_taxi_nodes(team);
    for node in &nodes {
        tx.bot_set_taxi_node(node.index);
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::with_tx;
    use playerbot_world::{BotTaxiNode, MockEvent, MockWorld};

    /// Map ids used only to build node fixtures — the grant no longer gates on them.
    const MAP_EK: u32 = 0;
    const MAP_KALIMDOR: u32 = 1;
    const MAP_OUTLAND: u32 = 530;
    const MAP_NORTHREND: u32 = 571;

    fn node(index: u32, map_id: u32) -> BotTaxiNode {
        BotTaxiNode { index, map_id }
    }

    fn world(nodes: Vec<BotTaxiNode>) -> MockWorld {
        MockWorld::builder()
            .taxi_nodes(0, nodes.clone())
            .taxi_nodes(1, nodes)
            .build()
    }

    fn flagged(world: &MockWorld) -> Vec<u32> {
        let mut idx: Vec<u32> = world
            .events()
            .iter()
            .filter_map(|e| match e {
                MockEvent::SetTaxiNode(idx) => Some(*idx),
                _ => None,
            })
            .collect();
        idx.sort_unstable();
        idx
    }

    #[test]
    fn grants_every_faction_node_regardless_of_level_or_continent() {
        // A level-1 bot is granted the WHOLE network — EK, Kalimdor, Outland, Northrend — ungated, so
        // its travel layer can always route by taxi. The deliberate living-world cheat.
        let mut w = world(vec![
            node(10, MAP_NORTHREND),
            node(11, MAP_EK),
            node(12, MAP_KALIMDOR),
            node(13, MAP_OUTLAND),
        ]);
        with_tx(&mut w, |tx| init_taxi_nodes(tx, 1, 0, MAP_EK));
        assert_eq!(flagged(&w), vec![10, 11, 12, 13]);
    }

    #[test]
    fn grant_is_scoped_to_the_bots_faction_node_set() {
        // The team filter still lives in `get_overworld_taxi_nodes(team)`; this just flags every node
        // that query returns. An empty set flags nothing (no panic, no over-grant).
        let mut w = world(Vec::new());
        with_tx(&mut w, |tx| init_taxi_nodes(tx, 60, 1, MAP_KALIMDOR));
        assert!(flagged(&w).is_empty());
    }
}
