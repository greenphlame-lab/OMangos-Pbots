//! Combat barks (`say` strategy, off by default): an occasional throttled chat line on a
//! health/mana/aoe trigger. Self-fails when `say` is off, `silent` is set, or no trigger is active, so
//! it's transparent — it only wins a tick (~once per 30s per trigger) when it actually barks, falling
//! through to the rotation otherwise.
//!
//! The `say` strategy is upstream `SayStrategy::InitCombatTriggers`. Each live trigger gets its own 30s
//! throttle (`SayAction::isUseful`'s `now - lastSaid > 30`); the per-call `Throttle` key makes the four
//! slots independent per bot. Suppressed by `silent` (upstream `isUseful` bails when the `silent`
//! strategy is set). Each `SayBark` leaf evaluates its own trigger condition and returns Failure when
//! inactive, so the throttle only arms on an actual bark and the `Sel` falls through otherwise.

use crate::Sel;
use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::say::SayBark;
use playerbot_world::World;

/// The `say_bark` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "say_bark",
        placements: &[(Tree::CombatReactions, 830)],
        build: |_| {
            Node::new(Sel!(
                Bt::throttle(30_000, Bt::SayBark(SayBark::CriticalHealth)),
                Bt::throttle(30_000, Bt::SayBark(SayBark::LowHealth)),
                Bt::throttle(30_000, Bt::SayBark(SayBark::LowMana)),
                Bt::throttle(30_000, Bt::SayBark(SayBark::Aoe)),
            ))
            .when(Bt::StrategyEnabled(StrategyFlags::SAY))
            .when(Bt::StrategyEnabled(StrategyFlags::SILENT).not())
        },
    }
}
