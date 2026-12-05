//! Town idle social (design D24) — the leaves the `rpg` behaviour's subtree mounts between errand
//! rounds, and the "in town" / "at the counter" tests the town behaviours share.
//!
//! Between errand rounds (the chore rotation rests, see `Bt::RpgTownChore`) a bot does what a
//! player waiting in town does: sits down on the spot for a while, or stands about and emotes, or
//! just stands — then wanders a few steps and picks its errands up again. The sitting bot stands up
//! again on its own (the `stand_up_after_loiter` maintenance behaviour) when the loiter ends or
//! anything moves it.

use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::town_life::Draws;
use playerbot_world::World;

/// The NPCs that make a place a town for the town behaviours: an auctioneer, a banker, an innkeeper
/// or a flight master in errand range.
const TOWN_ANCHOR_FLAGS: u32 = crate::npc_flags::AUCTIONEER
    | crate::npc_flags::BANKER
    | crate::npc_flags::INNKEEPER
    | crate::npc_flags::FLIGHTMASTER;

/// `UNIT_STAND_STATE_STAND` / `UNIT_STAND_STATE_SIT`. upstream: Unit.h.
pub(crate) const STAND: u8 = 0;
/// See [`STAND`].
pub(crate) const SIT: u8 = 1;

/// The text emotes a bot standing about in town plays: `/bored` 14, `/chuckle` 23, `/laugh` 60,
/// `/nod` 67, `/shrug` 83, `/sigh` 85, `/talk` 93, `/yawn` 106. upstream: SharedDefines.h
/// `TEXTEMOTE_*`.
const IDLE_TEXT_EMOTES: &[u32] = &[14, 23, 60, 67, 83, 85, 93, 106];

/// The shortest and longest loiter, milliseconds.
const LOITER_MS: (u64, u64) = (15_000, 45_000);

/// Whether the bot stands in a town: an auctioneer, banker, innkeeper or flight master within
/// errand range.
pub(crate) fn in_town<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    !ctx.interface
        .get_nearby_npcs(crate::engine::bt::ERRAND_RANGE, TOWN_ANCHOR_FLAGS)
        .is_empty()
}

/// Whether the bot is doing business at a counter or loitering — the moments it must stay on foot
/// (the `mount_up` behaviour holds off while this is true).
fn tick_dwelling<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let now = ctx.server_time_ms;
    let at_counter = ctx
        .blackboard
        .get_u64(crate::engine::blackboard::Key::RpgChoreDwellUntil)
        .is_some_and(|until| now < until);
    if at_counter || ctx.blackboard.town.loiter_until_ms > now {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// The condition node: the bot is at an errand counter or loitering.
#[must_use]
pub(crate) fn dwelling<W: World + 'static>() -> Bt<W> {
    Bt::Custom(BehaviorLeaf {
        label: "TownDwelling",
        handler: tick_dwelling,
        display_text: None,
    })
}

/// One loiter between errand rounds: sit down (`sit_chance_pct`), or emote, or just stand, for 15
/// to 45 seconds. Running while it lasts, Success when it ends (so the wrapping throttle spaces the
/// next one out and the bot wanders a little in between); Failure out of town or with town life
/// off.
fn tick_loiter<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let cfg = &crate::config::get().town_life;
    if !cfg.enabled {
        return BtResult::Failure;
    }
    let now = ctx.server_time_ms;
    let until = ctx.blackboard.town.loiter_until_ms;
    if until > now {
        return BtResult::Running;
    }
    if until != 0 {
        // The loiter is over: get up and let the bot go about its business.
        ctx.blackboard.town.loiter_until_ms = 0;
        if ctx.blackboard.town.sitting {
            ctx.blackboard.town.sitting = false;
            ctx.interface.set_stand_state(STAND);
        }
        return BtResult::Success;
    }
    if !in_town(ctx) {
        ctx.blackboard.town.loiter_due = false;
        return BtResult::Failure;
    }
    ctx.blackboard.town.loiter_due = false;
    let mut rng = Draws::new(now, ctx.bot_handle, 0x1017);
    if ctx.interface.is_mounted() {
        ctx.interface.dismount();
    }
    ctx.interface.stop_moving();
    if rng.chance(cfg.sit_chance_pct) {
        ctx.blackboard.town.sitting = ctx.interface.set_stand_state(SIT);
    } else if !crate::engine::bt::emotes_squelched(ctx)
        && ctx.interface.bot_human_player_nearby(60.0)
        && rng.chance(50)
    {
        let idx = crate::num::usize_from_u64(rng.next()) % IDLE_TEXT_EMOTES.len();
        if let Some(&emote) = IDLE_TEXT_EMOTES.get(idx) {
            ctx.interface.do_text_emote(emote);
        }
    }
    ctx.blackboard.town.loiter_until_ms = now.saturating_add(rng.between(LOITER_MS.0, LOITER_MS.1));
    BtResult::Running
}

/// The loiter leaf (mounted by `rpg`'s subtree, throttled there).
#[must_use]
pub(crate) fn loiter<W: World + 'static>() -> Bt<W> {
    Bt::Custom(BehaviorLeaf {
        label: "TownLoiter",
        handler: tick_loiter,
        display_text: Some("loitering in town"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockEvent, MockWorld};

    fn in_town_ctx() -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::builder().nearby_npcs(vec![77]).build();
        owned
    }

    #[test]
    fn a_loiter_holds_the_bot_then_ends_and_it_stands_up() {
        let mut owned = in_town_ctx();
        // Find a seed time whose roll sits the bot down.
        let mut start = owned.time_ms;
        loop {
            let mut probe = in_town_ctx();
            probe.time_ms = start;
            let mut ctx = probe.ctx();
            let _ = tick_loiter(&mut ctx);
            if ctx.blackboard.town.sitting {
                break;
            }
            start += 1;
        }
        owned.time_ms = start;
        let r = {
            let mut ctx = owned.ctx();
            tick_loiter(&mut ctx)
        };
        assert_eq!(r, BtResult::Running);
        assert!(owned.blackboard.town.sitting);
        assert!(
            owned
                .interface
                .events()
                .contains(&MockEvent::StandState(SIT))
        );
        let until = owned.blackboard.town.loiter_until_ms;
        assert!((start + LOITER_MS.0..=start + LOITER_MS.1).contains(&until));

        // Mid-loiter: still loitering, still sitting.
        owned.time_ms = until - 1;
        assert_eq!(tick_loiter(&mut owned.ctx()), BtResult::Running);

        // Over: stand up, Success so the throttle spaces the next one.
        owned.time_ms = until;
        assert_eq!(tick_loiter(&mut owned.ctx()), BtResult::Success);
        assert!(!owned.blackboard.town.sitting);
        assert_eq!(
            owned.interface.last_event(),
            Some(MockEvent::StandState(STAND))
        );
    }

    #[test]
    fn out_of_town_there_is_no_loiter() {
        let mut owned = TestCtxOwned::new();
        assert_eq!(tick_loiter(&mut owned.ctx()), BtResult::Failure);
        assert_eq!(owned.blackboard.town.loiter_until_ms, 0);
    }

    #[test]
    fn the_bot_counts_as_dwelling_while_loitering_or_at_a_counter() {
        let mut owned = TestCtxOwned::new();
        assert_eq!(tick_dwelling(&mut owned.ctx()), BtResult::Failure);
        owned.blackboard.town.loiter_until_ms = owned.time_ms + 5;
        assert_eq!(tick_dwelling(&mut owned.ctx()), BtResult::Success);
        owned.blackboard.town.loiter_until_ms = 0;
        owned.blackboard.set(
            crate::engine::blackboard::Key::RpgChoreDwellUntil,
            crate::engine::blackboard::Value::U64(owned.time_ms + 5),
        );
        assert_eq!(tick_dwelling(&mut owned.ctx()), BtResult::Success);
    }
}
