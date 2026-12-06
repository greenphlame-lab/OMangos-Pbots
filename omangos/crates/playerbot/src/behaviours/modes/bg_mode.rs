//! Battleground autonomous behaviour. A battleground's objective AI is its coordinator: its positioning
//! outranks a groupmate follow (BG raids are groups, so the maintenance follow fallback would otherwise
//! win).
//!
//! Priority: carry a held flag home > fight nearby enemies > capture objectives > follow group.

use crate::bot::settings::BehaviorMode;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::{MoveClass, World};

/// The `bg_mode` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "bg_mode",
        placements: &[(Tree::Modes, 100)],
        build: |_| {
            Node::new(bg_subtree())
                .when(Bt::ModeIs(BehaviorMode::Bg))
                .moves_as(MoveClass::Coordinator)
        },
    }
}

fn bg_subtree<W: World + 'static>() -> Bt<W> {
    Seq!(
        Bt::InCombat.not(),
        Bt::InBattleground,
        Sel!(
            // Carrying the enemy flag? Beeline to our own base to score (or, when our own flag is
            // also taken so a cap can't register, retreat to a hide spot and hold it until ours
            // returns), ahead of skirmishing — a carrier that stops to fight every passer-by never
            // caps. (When attacked the combat FSM still takes over, since this whole subtree is gated
            // on `InCombat.not()`.) Self-fails when not carrying.
            Bt::CarryFlagToBase,
            // Mid-cast (an Arathi Basin banner assault is a cast at the banner): hold still so no
            // move below breaks it.
            Bt::IsCasting,
            // Fight nearby enemy players.
            Bt::throttle(1_000, Bt::BgAttackEnemy),
            // Warsong Gulch: escort our flag carrier or hunt the enemy carrier (per role) — the heart
            // of WSG play. Running while closing, Success on station; Failure (no carrier to
            // escort/hunt, or outside WSG) falls through to grabbing the flag below. upstream:
            // BGTactics::selectObjective WSG branch.
            Bt::throttle(1_000, Bt::BgEscortFlagCarrier),
            // Alterac Valley endgame: rush the enemy general once its towers are down, rally on /
            // attack the enemy captain, or contest a nearby Snowfall graveyard (per role) — above the
            // node rotation, since these decide the match. Running while closing, Success on station
            // (combat then takes the boss/captain); Failure (no endgame objective / outside AV) falls
            // through to the node rotation below. upstream: BGTactics::SelectAvObjective.
            Bt::throttle(1_000, Bt::BgMoveToAvObjective),
            // Arathi Basin / Alterac Valley: head to the node our team+role should contest or defend
            // (not just the nearest banner), spreading bots across the map. Running while travelling;
            // falls through to the capture below once in range, transparent in non-node BGs. upstream:
            // BGTactics::selectObjective.
            Bt::BgMoveToNode,
            // Capture a nearby objective (flag, base).
            Bt::throttle(3_000, Bt::BgCaptureObjective),
            // Fall back to following the group.
            Bt::throttle(2_000, Bt::Follow),
        ),
    )
}
