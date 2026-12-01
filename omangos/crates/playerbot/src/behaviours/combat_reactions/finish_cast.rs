//! WHILE CASTING, DO NOTHING ELSE — just let the cast finish. Flee (above) is the ONLY thing allowed
//! to interrupt our own cast, and it does so explicitly (cancels it to escape). Without this gate, every
//! reaction AND the whole target→position→rotation pipeline below kept running each tick DURING the
//! cast (re-targeting, repositioning, CC, auto-shoot, etc.); any of those disrupts a cast-time spell so
//! it never completes — the bot "interrupts its own cast", mana never drops, the mob never dies. A
//! casting bot holds still and finishes the cast. The snapshot's `is_casting` is authoritative (set from
//! `IsNonMeleeSpellCasted` each tick), so there is no lag: the tick after a cast starts, this gate
//! engages.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `finish_cast` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "finish_cast",
        placements: &[(Tree::CombatReactions, 980)],
        build: |_| Node::new(Bt::Noop).when(Bt::IsCasting),
    }
}
