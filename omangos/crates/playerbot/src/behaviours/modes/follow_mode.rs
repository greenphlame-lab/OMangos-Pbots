//! Follow mode — try to follow (tank → master → group member), see [`Tree::FollowMode`].
//!
//! `Follow` returns Success whenever a follow target exists, even if the bot is already close enough
//! to stay put; only when the bot is genuinely solo and masterless does it return Failure and fall
//! through to RPG/Grind so unclaimed random bots still do something. This matches `PlayerBots`'
//! semantics and prevents grouped bots from wandering off to grind while standing next to their master
//! ("restless" bug).
//!
//! Not throttled: `tick_follow` already gates the actual re-follow call on
//! `unit_distance > REFOLLOW_THRESHOLD`, so running it every tick is cheap and avoids leaving a
//! Follow-mode bot in a gap where the throttle had started cooling and the selector would otherwise
//! route into RPG/Grind.

use crate::bot::settings::BehaviorMode;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `follow_mode` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "follow_mode",
        placements: &[(Tree::Modes, 700)],
        build: |kit| Node::new(kit.tree(Tree::FollowMode)).when(Bt::ModeIs(BehaviorMode::Follow)),
    }
}
