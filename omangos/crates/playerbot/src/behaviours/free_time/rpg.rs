//! RPG behaviour — run town errands, visit NPCs, loiter, wander. Mirrors the old `PlayerBots`
//! `RpgStrategy`: an idle bot in a town acts like a real player passing through — repairing, selling
//! junk, strolling between the auction house, bank, mailbox, vendors, trainers and the flight
//! master, sitting about between rounds (design D24, `crate::town_life`) — and only falls back to
//! aimless wandering when there's nothing to do.
//!
//! The same [`rpg_subtree`] runs as `rpg_mode` (one builder, so the two share throttle state).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt::{
    self, ContinueFishing, GoFishing, InCombat, RpgEmote, RpgErrands, RpgHeal, RpgWander,
    StopMoving,
};
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `rpg` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rpg",
        placements: &[(Tree::FreeTime, 100)],
        build: |_| Node::new(rpg_subtree()),
    }
}

/// RPG behaviour — town errands, NPC visits, wander.
#[must_use]
pub(crate) fn rpg_subtree<W: World + 'static>() -> Bt<W> {
    Seq!(
        InCombat.not(),
        Sel!(
            // If a fishing line is already out, keep at it — reel in bites and
            // recast. First so errands/wander never yank the bot off mid-cast.
            ContinueFishing,
            // Highest-weight rpg sub-action upstream (1.025 vs 1.001): a healer
            // tops up its party with the efficient class heal when a hurt
            // friendly NPC is wandering nearby. Self-gates to Failure for
            // non-healers / no candidate, so it's transparent then; the throttle
            // paces successful heals (mirrors RpgHealAction's RpgDelay DoDelay)
            // and stays transparent on Failure (no arm).
            Bt::throttle(3_000, RpgHeal),
            // Productive business first — walk to a nearby vendor / repairer /
            // quest giver and do something useful. Throttled so a bot with
            // nothing to do isn't grid-scanning every tick, but commits to the
            // walk once it finds an errand (Running is throttle-transparent).
            Bt::throttle(5_000, RpgErrands),
            // Value-weighted town-errand loop — the believable "what a real
            // player does with idle time in a city": walk the auction house →
            // bank → profession trainer → inn circuit, dwelling at each, rather
            // than pacing a random 45yd bubble. Ahead of the random-NPC visit
            // and wander so a bot standing in a town heads for the high-value
            // nodes first; self-Fails out in the wild (no town NPCs in reach),
            // so it's transparent then and the tree falls through. Holds its
            // destination + dwell across ticks (Running is throttle-transparent),
            // so the throttle only paces the gap between completed chores.
            Bt::throttle(5_000, Bt::RpgTownChore),
            // Between errand rounds (the rotation rests) a bot in town loiters like a player
            // waiting about — sits down for a while, or emotes, or just stands (D24 idle social).
            // Running while it lasts; the throttle lets a little wandering in between loiters.
            // Self-fails out of town, so the wild falls through as before.
            Bt::throttle(20_000, super::rpg_town::loiter()),
            // (Removed: the old "stroll to ANY random town NPC and dwell" visit.
            // It parked bots ON pointless NPCs — a tabard vendor, an innkeeper —
            // which reads as doing nothing, and the innkeeper case dropped them
            // under the Org inn. The value-weighted `RpgTownChore` above is the
            // purposeful in-town dwell (auction house → bank → trainer); if none
            // of those are in reach the bot wanders/holds rather than loitering
            // on an arbitrary NPC.)
            // Every so often, if we're a fisher with a known fishing spot in
            // reach, walk over and fish. Throttled so bots don't all drop
            // everything to fish — they fish a while (sticky above), then go do
            // other things, then fish again.
            Bt::throttle(30_000, GoFishing),
            // Occasional emote.
            Bt::throttle(60_000, RpgEmote),
            // Last resort: wander to a random nearby point. Short re-roll gap
            // (a few seconds, not 10) so the bot strings legs together and
            // walks around continuously like a player, instead of taking one
            // short hop then standing still for ages (reads as "tapping W").
            Bt::throttle(3_000, RpgWander),
            // Stand still if truly nothing to do.
            StopMoving,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::rpg_subtree;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::MockWorld;

    /// A town bot with a loiter due between two errands loiters (the subtree reaches the loiter
    /// leaf past the yielding chore rotation), and only then picks its next errand up.
    #[test]
    fn a_due_loiter_is_reached_through_the_rpg_subtree() {
        let tree = rpg_subtree::<MockWorld>();
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::builder().nearby_npcs(vec![7]).build();
        // Gear intact: no repair errand ahead of the town round.
        owned
            .interface
            .with_state(|s| s.world_snap.durability_pct = 100);
        owned.blackboard.town.loiter_due = true;
        // Well into the server's uptime, past every throttle's first interval.
        owned.time_ms = 600_000;
        let r = tree.tick(&mut owned.ctx());
        assert_eq!(r, BtResult::Running, "{:?}", owned.interface.events());
        assert!(!owned.blackboard.town.loiter_due);
        assert!(owned.blackboard.town.loiter_until_ms > owned.time_ms);
    }
}
