//! Level-up "Ding!" — one-tick flag, fires the instant the bot levels (even mid-combat). Self-gates to
//! Failure on every other tick.
//!
//! Learning level spells and advancing the talent build are EVENT-DRIVEN: a ding queues a
//! `BotEvent::LeveledUp` whose handler trains once (bot/tick.rs `process_events`;
//! docs/design/bot-event-driven-brain.md §8 Round 2). The old `throttle(60_000, LearnTrainerSpells)` +
//! `throttle(60_000, ApplyTalentBuild)` polls re-checked a level-gated no-op every minute; deleted, not
//! throttled. Spawn-time training is handled by the factory, so this event path is purely for levels
//! gained after spawn.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `announce_level_up` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "announce_level_up",
        placements: &[(Tree::Maintenance, 380)],
        build: |_| Node::new(Bt::AnnounceLevelUp),
    }
}
