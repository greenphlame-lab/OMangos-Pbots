//! Passive — stop FIGHTING, not stop existing. Drops auto-attack and breaks off the chase
//! (`Disengage`), then KEEPS FOLLOWING its master. Checks both `BehaviorMode::Passive` (the bare
//! `passive` command / addon toggle) and `Reactivity::Passive` (`react passive`).
//!
//! The follow is load-bearing. `ActiveFsm::determine` holds the Combat FSM for as long as anything is
//! attacking the bot — which a passive bot near a fight very much is — while the World FSM's follow is
//! gated `InCombatFsm.not()`. So a passive bot anywhere near a fight ran `Disengage`'s `stop_moving()`
//! every tick with nothing to re-issue movement, and simply stood there. Passive must mean "I won't
//! fight", not "I am furniture": the bot still walks with you, so you can lead it out of trouble.
//! `Stay` is the mode that deliberately roots a bot, so it still wins here.
//!
//! The whole branch is follow-class for the movement arbiter: the disengage stop and the follow are one
//! decision ("walk with the master, not at the mob"), so within that class the follow (issued last)
//! wins over the stop.

use crate::bot::settings::BehaviorMode;
use crate::bot::settings::Reactivity;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::{MoveClass, World};

/// The `stay_passive` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "stay_passive",
        placements: &[(Tree::Combat, 400)],
        build: |_| {
            Node::new(Seq!(
                Bt::Disengage,
                Sel!(
                    Seq!(Bt::ModeIs(BehaviorMode::Stay).not(), Bt::Follow),
                    Bt::Noop
                ),
            ))
            .moves_as(MoveClass::Follow)
            .when(Sel!(
                Bt::ModeIs(BehaviorMode::Passive),
                Bt::ReactivityIs(Reactivity::Passive),
            ))
        },
    }
}
