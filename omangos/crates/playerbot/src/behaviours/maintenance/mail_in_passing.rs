//! Mail in passing: a bot with money or items waiting in its mail that comes within 40 yards of a
//! mailbox walks over and takes them. A letter is only taken standing at a mailbox, which bots seldom
//! chose to walk to, so returned auctions and sale money piled up unread: old Silvermoon found 183
//! characters with such mail before this ran. Every auction house has a mailbox nearby.
//!
//! The rules are Silvermoon's: checked once a minute, out of combat, off a taxi, not inside an
//! instance or battleground, and only for mail carrying money or items. It runs after sell in
//! passing, so a bot near a vendor sells first (which also makes room in its bags).
//!
//! upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonMailInPassing]`

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// How far a bot looks for a mailbox it is passing. upstream: `float best = 40.0f`.
const MAILBOX_RANGE: f32 = 40.0;
/// Close enough to the mailbox to open it. upstream: `INTERACTION_DISTANCE - 1.0f` (5 - 1 yards).
const MAILBOX_REACH: f32 = 4.0;
/// How far short of the mailbox the bot stops, so it stands in front of it rather than in it.
const MAILBOX_STOP: f32 = 2.5;

/// The `mail_in_passing` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "mail_in_passing",
        // Just below `sell_in_passing` (71) and the grey vendor errand (70): upstream sells first and
        // leaves the mailbox for the next check.
        placements: &[(Tree::Maintenance, 69)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "mail_in_passing",
                handler: mail_in_passing,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .when(Bt::OnTaxi.not())
            .when(Bt::InInstance.not())
            .when(Bt::InBattleground.not())
            // upstream: `mailAt[bot] = time(nullptr) + MINUTE`.
            .every(60_000)
        },
    }
}

/// Whether the mail is worth a walk: some letter carries money or an item.
/// upstream: `ai::SilvermoonHasPlayerMail`.
pub(crate) fn mail_worth_taking(mails_with_money: u32, mails_with_items: u32) -> bool {
    mails_with_money > 0 || mails_with_items > 0
}

/// The point `stop` yards short of `target` on the line from `from`, or `target` itself when the
/// two coincide.
pub(crate) fn stand_off(from: (f32, f32), target: (f32, f32, f32), stop: f32) -> (f32, f32, f32) {
    let (dx, dy) = (from.0 - target.0, from.1 - target.1);
    let len = dx.hypot(dy);
    if len <= stop {
        return target;
    }
    let k = stop / len;
    (target.0 + dx * k, target.1 + dy * k, target.2)
}

/// Walk to the mailbox in reach and take the mail.
fn mail_in_passing<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(mailbox) = ctx.interface.nearest_mailbox(MAILBOX_RANGE) else {
        return BtResult::Failure;
    };
    let summary = ctx.interface.bot_mail_summary();
    if !mail_worth_taking(summary.mails_with_money, summary.mails_with_items) {
        return BtResult::Failure;
    }
    let me = ctx.self_pos();
    let p = ctx.interface.gameobject_position(mailbox);
    if (me.x - p.x).hypot(me.y - p.y) > MAILBOX_REACH {
        let (x, y, z) = stand_off((me.x, me.y), (p.x, p.y, p.z), MAILBOX_STOP);
        return if ctx.interface.move_to(x, y, z) {
            BtResult::Running
        } else {
            BtResult::Failure
        };
    }
    if !ctx.interface.bot_mail_take_all() {
        return BtResult::Failure;
    }
    ctx.monitor(format_args!(
        "MAIL IN PASSING: taking my mail at a mailbox ({} letters, {} copper)",
        summary.total_mails, summary.total_money
    ));
    BtResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mail_with_money_or_items_is_worth_the_walk() {
        assert!(!mail_worth_taking(0, 0));
        assert!(mail_worth_taking(1, 0));
        assert!(mail_worth_taking(0, 2));
    }

    #[test]
    fn the_bot_stops_in_front_of_the_mailbox() {
        let (x, y, _) = stand_off((10.0, 0.0), (0.0, 0.0, 5.0), MAILBOX_STOP);
        assert!((x - MAILBOX_STOP).abs() < 1e-4 && y.abs() < 1e-4);
        assert_eq!(
            stand_off((1.0, 0.0), (0.0, 0.0, 5.0), MAILBOX_STOP),
            (0.0, 0.0, 5.0)
        );
    }
}
