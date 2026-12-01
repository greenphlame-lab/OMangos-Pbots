//! Positioning (fire-and-forget), [`Tree::CombatPositioning`]. ONE movement system per bot type to
//! avoid conflicting chase commands — BEHIND: `chase(target, 2, PI)` via `MoveBehind`, handling both
//! approach AND behind positioning in one command; CLOSE (not BEHIND): `chase(target, 5, 0)` via
//! `StickToTarget` — melee approach + facing; RANGED: `MaintainRange` retreat + `CloseToTarget` chase;
//! NONE of the above: `FaceTarget` for casters/healers. Only ONE of these fires per tick. Suppressed in
//! Stay.
//!
//! Don't reposition while mid-cast/channel: chase/face/maintain-range all issue movement orders, and any
//! movement cancels a cast-time spell server-side. This was the "bot starts casting then immediately
//! cancels" loop — `FaceTarget` re-issued `chase()` every tick. Between casts (not casting) positioning
//! resumes, so kiting still works.

use crate::Seq;
use crate::bot::settings::BehaviorMode;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `position` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "position",
        placements: &[(Tree::CombatPipeline, 200)],
        build: |kit| {
            Node::new(Bt::Optional(Box::new(Seq!(
                Bt::ModeIs(BehaviorMode::Stay).not(),
                Bt::IsCasting.not(),
                kit.tree(Tree::CombatPositioning),
            ))))
        },
    }
}
