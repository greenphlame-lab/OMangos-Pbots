//! Quiet death recovery for a wild solo bot (design D23): a free bot that dies alone gets back on
//! its feet where no human can see it — never a corpse lying in view for minutes, never a ghost
//! that visibly fails to make it back.
//!
//! 1. **Release** at once, as a lone player does (nobody is coming to rez it).
//! 2. **Run back and reclaim the corpse** — upstream's preference, since reclaiming costs no
//!    Resurrection Sickness — when the corpse lies out of every human's sight (a ghost is invisible
//!    to the living; only the revive itself is seen) and the spirit healer is not the better call
//!    ([`healer_forced`]: dying in a loop, no corpse, a corpse too far off,
//!    a run gone on too long, mobs camping the body).
//!    A run that is over without reaching the body (stuck, gone on too long, the body too far) and
//!    whose body is not camped ends in a **revive where the ghost stands**, out of sight: no
//!    durability loss, no sickness (Silvermoon's ghost rescue; see [`tick_quiet_recovery`]).
//! 3. Otherwise, if no human is within the render keep-out (`HUMAN_RENDER_KEEPOUT`, 175 yards) of
//!    the graveyard, **revive at the spirit healer** there.
//! 4. Otherwise, if the corpse is out of sight after all, run back to it unseen.
//!    A run still going after `death_logout_after_secs` is stuck: the bot asks to log out (5).
//! 5. Otherwise wait — the ghost is invisible — and once it has been dead
//!    `[playerbots.wild].death_logout_after_secs`, **ask to log out** ([`crate::login::retire`]);
//!    the population planner logs it out the first moment nobody can see it. Whichever comes
//!    first: a way back clears, or the logout.
//!
//! The spirit healer used to come first whenever nobody watched the graveyard. From level 10 that
//! revive carries Resurrection Sickness — every stat cut by three quarters for up to ten minutes —
//! and the bot walked straight back out to quest: a level-15 paladin at 141 of its 461 health died
//! to a level-5 wolf (watch4). A bot that is sick anyway waits it out (`world::wild::fit_to_pull`,
//! `bot::purpose`).
//!
//! A bot in a group (a human's, or a bot party) keeps the ordinary recovery (wait for a rez, corpse
//! run, spirit healer) — this module only takes the ungrouped, masterless bot outside instances.
//!
//! upstream: `ReleaseSpiritAction` / `AutoReleaseSpiritAction` (release when nobody can rez),
//! `ReviveFromCorpseAction` (corpse run + reclaim) preferred over `SpiritHealerAction` by
//! `ShouldSpiritHealerValue` — and here, on top, never in a human's sight.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{Key, Value};
use crate::engine::bt::{BehaviorLeaf, Bt, corpse_run_give_up, healer_forced};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::login::population::HUMAN_RENDER_KEEPOUT;
use playerbot_world::{BotPosition, World};

/// Within this many yards of its corpse a ghost reclaims it: the client's reclaim radius less a
/// safety pad. upstream: `FindCorpseAction`'s `reclaimDist = CORPSE_RECLAIM_RADIUS - 5.0f`
/// (classic/src/game/Entities/Corpse.h `CORPSE_RECLAIM_RADIUS` = 39).
const RECLAIM_DIST: f32 = 39.0 - 5.0;
/// Dead this long, a ghost reclaims its body wherever it stands — mobs or not. upstream:
/// `FindCorpseAction` ("We have walked too long already", `deadTime > 8 * MINUTE`).
const WALKED_TOO_LONG_MS: u64 = 8 * 60 * 1_000;
/// Within this many yards of the graveyard a ghost asks its spirit healer for a revive (the
/// host steers the last yards to the healer itself).
const HEALER_REACH: f32 = 10.0;
/// Least gap (ms) between two spirit-healer attempts.
const HEALER_RETRY_MS: u64 = 5_000;
/// How far (yards) from a camped body a ghost looks for a spot out of every mob's reach to wait at.
const CAMP_WAIT_RADIUS: f32 = 80.0;
/// How long a ghost waits out of reach for the mobs to leave its body before it revives there.
const CAMP_WAIT_MS: u64 = 60_000;

/// The `quiet_recovery` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "quiet_recovery",
        // Right after accepting a rez (900) and ahead of every waiting / corpse-run branch: an
        // ungrouped bot has nobody to wait for.
        placements: &[(Tree::DeathRecovery, 850)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "recover_unseen",
                handler: tick_quiet_recovery,
                display_text: Some("recovering out of sight"),
            }))
            .when(Bt::Custom(BehaviorLeaf {
                label: "wild_solo",
                handler: wild_solo_gate,
                display_text: None,
            }))
            .when(Bt::InInstance.not())
        },
    }
}

/// Whether the bot is a wild solo bot (no group, no master).
fn wild_solo_gate<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if crate::engine::bt::wild_solo(ctx) {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// One tick of the quiet recovery (see the module docs).
///
/// Silvermoon's ghost rescue: a random bot that could not reach its body was revived where it
/// stood (no durability loss, no sickness) rather than at the spirit healer, whose quarter off
/// every item and Resurrection Sickness kept broke bots dying (Dec 6: 437 of 439 deaths in 20
/// minutes ended at the healer, and 538 of 1,852 bots wore broken gear a day after a free repair).
/// upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` ("couldn't reach its corpse,
/// revived where it stands"; "dead for %u minutes, reviving it")
pub(crate) fn tick_quiet_recovery<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let now = ctx.server_time_ms;
    let guid = ctx.interface.factory_bot_guid_low();
    if !ctx.interface.unit_is_ghost(ctx.bot_handle) {
        let _ = ctx.interface.release_spirit();
        ctx.why("released (nobody to rez it)");
        return BtResult::Running;
    }
    let seen = |ctx: &TickContext<'_, W>, p: BotPosition| {
        ctx.interface
            .human_player_near_point(p.x, p.y, HUMAN_RENDER_KEEPOUT)
    };
    let me = ctx.self_pos();
    let grave = ctx.interface.bot_graveyard_position().unwrap_or(me);
    let logout_after = u64::from(crate::config::get().wild.death_logout_after_secs) * 1_000;
    let dead_for = ctx
        .blackboard
        .get_u64(Key::DeathTimestampMs)
        .map_or(0, |died| now.saturating_sub(died));

    let corpse = ctx.interface.get_corpse_position();
    let corpse_unseen = corpse.filter(|&c| !seen(ctx, c));

    // 1b. The run back is over (stuck, too long, the body too far) but the body is not camped:
    // revive where the ghost stands, out of sight, instead of at the spirit healer.
    if corpse.is_some()
        && ctx.blackboard.get_bool(Key::CorpseCamped) != Some(true)
        && ctx.blackboard.get_u64(Key::CorpseCampSinceMs).is_none()
        && !seen(ctx, me)
    {
        let (dead_too_long, stuck, too_far) = corpse_run_give_up(ctx);
        if dead_too_long || stuck || too_far {
            ctx.interface.bot_resurrect_full();
            revived(ctx, guid);
            crate::travel::planner::clear_travel_dest(ctx.blackboard);
            ctx.why("could not get back to my body: revived where I stand");
            return BtResult::Success;
        }
    }
    // Only the hard reasons send a wild bot to the healer (`healer_forced`); mobs round the body are
    // `run_to_corpse`'s call, made from the body's own surroundings. The old "any mob within 100
    // yards of a ghost within 100 yards of its body" rule sent nearly every run in a mob-filled
    // zone to the healer with the body in plain reach (S, Dec 6: "bots still taking too frequent
    // res sick when body is accessible").
    let spirit = healer_forced(ctx) || ctx.blackboard.get_bool(Key::CorpseCamped) == Some(true);

    // 2. The healer is not the better call: run back and reclaim the corpse even if a human is
    //    near the body (e.g. after World PvP, a ghost still runs back to its corpse like a real
    //    player instead of immediately taking Resurrection Sickness at the Spirit Healer).
    if !spirit
        && let Some(corpse) = corpse
        && let Some(result) =
            run_to_corpse(ctx, guid, me, corpse, dead_for >= logout_after, dead_for)
    {
        return result;
    }

    // 3. The graveyard is out of sight: revive at its spirit healer.
    if !seen(ctx, grave) {
        let last = ctx.blackboard.get_u64(Key::QuietDeathSinceMs);
        if last.is_none_or(|t| now.saturating_sub(t) >= HEALER_RETRY_MS) {
            ctx.blackboard.set(Key::QuietDeathSinceMs, Value::U64(now));
            if ctx.interface.use_spirit_healer() {
                revived(ctx, guid);
                ctx.why("revived at the spirit healer, out of sight");
                return BtResult::Success;
            }
        }
        // A ghost that went back for a camped body walks back to the healer first.
        if (grave.x - me.x).hypot(grave.y - me.y) > HEALER_REACH {
            let _ = ctx.interface.move_to(grave.x, grave.y, grave.z);
            ctx.why("its corpse is camped: walking back to the spirit healer");
            return BtResult::Running;
        }
        ctx.why("reviving at the spirit healer");
        return BtResult::Running;
    }

    // 4. The healer is watched, but the corpse is not: run back unseen after all.
    if let Some(corpse) = corpse_unseen
        && let Some(result) =
            run_to_corpse(ctx, guid, me, corpse, dead_for >= logout_after, dead_for)
    {
        return result;
    }

    // 5. Every way back is in someone's view: wait, invisible, and in time ask to leave.
    ctx.interface.stop_moving();
    if dead_for >= logout_after {
        crate::login::retire::request(guid);
        ctx.why("no unseen way back: asked to log out");
    } else {
        ctx.why("waiting for a moment nobody is looking");
    }
    BtResult::Running
}

/// One tick of the unseen corpse run. upstream: `FindCorpseAction` + `ReviveFromCorpseAction` —
///
/// * within [`RECLAIM_DIST`] of the body, revive — but only where no mob's aggro reach covers the
///   bot (`getUnitsAggro(...) == 0`), unless it has been dead [`WALKED_TOO_LONG_MS`] already;
/// * within the reaction distance of the body, make for the safe spot nearest the bot inside
///   [`RECLAIM_DIST`] of it (`FleeManager`: "moving to revive some where safe"), not the body itself
///   — reclaiming beside the mob that killed it only dies again (the live capture: a ghost revived
///   next to its Kobold Miner and was killed on its feet);
/// * further out, walk to the body.
///
/// `None` when the body is camped: the bot is in reclaim range, every spot round it is inside a
/// mob's reach, and the run is not yet too long — the caller then tries the spirit healer
/// (upstream's `ShouldSpiritHealerValue` "enemies near corpse"). A run still going after the logout
/// window (`stuck`) asks to log out.
fn run_to_corpse<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    guid: u32,
    me: BotPosition,
    corpse: BotPosition,
    stuck: bool,
    dead_for: u64,
) -> Option<BtResult> {
    use crate::world::wild::AGGRO_MARGIN;
    let dist = (corpse.x - me.x).hypot(corpse.y - me.y);
    let walked_too_long = dead_for > WALKED_TOO_LONG_MS;
    // The aggro test is the map's own (`safe_spot_near` reads every creature round the body), not
    // the ghost's `nearby` scan: a ghost's scan can come back empty around mobs that will aggro
    // the moment it stands up (the live capture: a priest reclaimed at Jasperlode Mine's mouth with
    // a clear scan and died six seconds later).
    let near = dist < crate::config::get().react_distance;
    let spot = if near {
        ctx.interface
            .safe_spot_near(corpse.x, corpse.y, corpse.z, RECLAIM_DIST, AGGRO_MARGIN)
    } else {
        None
    };
    // The search answers the ghost's own position when it stands in reclaim range, clear.
    let here_is_clear = spot.is_some_and(|s| (s.x - me.x).hypot(s.y - me.y) < 1.5);
    if dist < RECLAIM_DIST && (here_is_clear || walked_too_long) {
        if ctx.interface.reclaim_corpse() {
            revived(ctx, guid);
            ctx.why("reclaimed its corpse, out of sight");
            return Some(BtResult::Success);
        }
        ctx.interface.stop_moving();
        ctx.why("at its corpse, waiting to reclaim it");
        return Some(BtResult::Running);
    }
    let camp_waiting = ctx.blackboard.get_u64(Key::CorpseCampSinceMs).is_some();
    let goal = match spot {
        Some(spot) => {
            ctx.blackboard.clear(Key::CorpseCampSinceMs);
            spot
        }
        // Every spot round the body is in some mob's reach. Close enough to see that, wait for
        // the mobs to move on — out of their reach — and revive there if they do not.
        None if near && (dist < RECLAIM_DIST || camp_waiting) && !walked_too_long => {
            return wait_out_the_camp(ctx, guid, me, corpse);
        }
        None => corpse,
    };
    let threat = near && dist < RECLAIM_DIST;
    let _ = ctx.interface.move_to(goal.x, goal.y, goal.z);
    if stuck {
        // A run this long is stuck (the body is out of reach): leave unseen rather than run on.
        crate::login::retire::request(guid);
        ctx.why("corpse run stuck: asked to log out");
    } else if threat {
        ctx.why("running back to its corpse, unseen — to a spot out of the mobs' reach");
    } else {
        ctx.why("running back to its corpse, unseen");
    }
    Some(BtResult::Running)
}

/// A ghost whose body every mob round it covers: step out of their reach (within
/// [`CAMP_WAIT_RADIUS`] of the body) and wait there; still camped after [`CAMP_WAIT_MS`], revive
/// where it waits, out of sight — Silvermoon's ghost rescue, the way a body it cannot reach is
/// handled — not at the spirit healer, whose Resurrection Sickness and quarter off every item
/// kept broke bots dying. With no clear spot that near, `None`: the caller tries the spirit healer
/// (`CorpseCamped`).
fn wait_out_the_camp<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    guid: u32,
    me: BotPosition,
    corpse: BotPosition,
) -> Option<BtResult> {
    use crate::world::wild::AGGRO_MARGIN;
    let now = ctx.server_time_ms;
    let Some(wait) =
        ctx.interface
            .safe_spot_near(corpse.x, corpse.y, corpse.z, CAMP_WAIT_RADIUS, AGGRO_MARGIN)
    else {
        ctx.blackboard.clear(Key::CorpseCampSinceMs);
        ctx.blackboard.set(Key::CorpseCamped, Value::Bool(true));
        return None;
    };
    let since = if let Some(since) = ctx.blackboard.get_u64(Key::CorpseCampSinceMs) {
        since
    } else {
        ctx.blackboard.set(Key::CorpseCampSinceMs, Value::U64(now));
        now
    };
    if (wait.x - me.x).hypot(wait.y - me.y) > 1.5 {
        let _ = ctx.interface.move_to(wait.x, wait.y, wait.z);
        ctx.why("its corpse is camped: stepping out of the mobs' reach to wait");
        return Some(BtResult::Running);
    }
    if now.saturating_sub(since) >= CAMP_WAIT_MS {
        ctx.interface.bot_resurrect_full();
        revived(ctx, guid);
        crate::travel::planner::clear_travel_dest(ctx.blackboard);
        ctx.why("its corpse stayed camped: revived out of the mobs' reach");
        return Some(BtResult::Success);
    }
    ctx.interface.stop_moving();
    ctx.why("waiting out of reach for the mobs to leave its corpse");
    Some(BtResult::Running)
}

/// The bot is alive again: settle the death bookkeeping and withdraw any logout request.
fn revived<W: World + 'static>(ctx: &mut TickContext<'_, W>, guid: u32) {
    ctx.blackboard.clear(Key::QuietDeathSinceMs);
    ctx.blackboard.clear(Key::CorpseCamped);
    ctx.blackboard.clear(Key::CorpseCampSinceMs);
    ctx.blackboard.clear(Key::DeathTimestampMs);
    crate::login::retire::withdraw(guid);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockEvent, MockWorld};

    const GUID: u32 = 9_200_000;

    fn pos(x: f32, y: f32) -> BotPosition {
        BotPosition {
            x,
            y,
            ..BotPosition::default()
        }
    }

    /// A dead (not yet released) bot at `(0, 0)` in sound gear; its graveyard at `(300, 0)`, its
    /// corpse here.
    fn owned(world: playerbot_world::MockWorldBuilder, guid: u32) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.interface = world
            .graveyard_at(pos(300.0, 0.0))
            .corpse_at(pos(0.0, 0.0))
            .build();
        owned.interface.with_state(|s| s.bot_guid_low = guid);
        owned.snap.self_.is_alive = false;
        owned.snap.durability_pct = 100;
        owned
    }

    /// The ghost reached its corpse: stand it there.
    fn arrive_at_corpse(owned: &mut TestCtxOwned) {
        owned
            .interface
            .with_state(|s| s.world_snap.self_.pos = pos(1.0, 0.0));
        owned.snap.self_.pos = pos(1.0, 0.0);
    }

    fn moved_to_corpse(owned: &TestCtxOwned) -> bool {
        owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::MoveTo { x, .. } if x.abs() < 0.1))
    }

    fn tick(owned: &mut TestCtxOwned) -> BtResult {
        let mut ctx = owned.ctx();
        let result = tick_quiet_recovery(&mut ctx);
        owned.snap = owned.interface.with_state(|s| s.world_snap.clone());
        result
    }

    fn happened(owned: &TestCtxOwned, want: &MockEvent) -> bool {
        owned.interface.events().iter().any(|e| e == want)
    }

    /// Nobody watches the corpse or the graveyard: the ghost runs back and reclaims its body — no
    /// Resurrection Sickness — rather than take the spirit healer beside it. The live death: a
    /// level-15 paladin revived at the healer walked back out at 141 of 461 health and died to a
    /// level-5 wolf. upstream: `ShouldSpiritHealerValue` ("Stick to corpse").
    #[test]
    fn a_lone_bot_runs_back_to_its_corpse_rather_than_take_the_healer() {
        let mut owned = owned(MockWorld::builder(), GUID + 1);
        owned
            .blackboard
            .set(Key::DeathTimestampMs, Value::U64(owned.time_ms));
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            happened(&owned, &MockEvent::ReleaseSpirit),
            "released at once"
        );
        for _ in 0..3 {
            assert_eq!(tick(&mut owned), BtResult::Running);
        }
        assert!(moved_to_corpse(&owned), "runs back to its corpse");
        assert!(
            !happened(&owned, &MockEvent::UseSpiritHealer),
            "never takes the sickness while its body is in reach"
        );
        arrive_at_corpse(&mut owned);
        assert_eq!(tick(&mut owned), BtResult::Success);
        assert!(happened(&owned, &MockEvent::ReclaimCorpse));
    }

    /// Resurrection-sick, the ghost still runs back for its body: the healer would renew the
    /// sickness and take another quarter off its gear (Silvermoon; upstream counts sickness as
    /// "nothing to lose").
    #[test]
    fn a_resurrection_sick_ghost_still_runs_back_for_its_body() {
        let mut owned = owned(MockWorld::builder(), GUID + 7);
        owned
            .blackboard
            .set(Key::DeathTimestampMs, Value::U64(owned.time_ms));
        owned.interface.with_state(|s| {
            s.global_auras
                .insert(crate::world::wild::RESURRECTION_SICKNESS.raw());
        });
        let _ = tick(&mut owned); // release
        for _ in 0..3 {
            assert_eq!(tick(&mut owned), BtResult::Running);
        }
        assert!(moved_to_corpse(&owned), "runs back to its corpse");
        assert!(!happened(&owned, &MockEvent::UseSpiritHealer));
    }

    /// A corpse further off than a ghost runs in the give-up window, or a run gone on that long,
    /// ends in a revive where the ghost stands, out of sight — not the spirit healer, whose
    /// durability loss and sickness kept broke bots dying (Silvermoon's ghost rescue).
    #[test]
    fn a_corpse_out_of_reach_is_revived_where_it_stands() {
        // Far: the corpse 1,500 yards from the graveyard the ghost stands at.
        let mut far = TestCtxOwned::new();
        far.interface = MockWorld::builder()
            .graveyard_at(pos(1_500.0, 0.0))
            .corpse_at(pos(0.0, 0.0))
            .build();
        far.interface.with_state(|s| s.bot_guid_low = GUID + 8);
        far.snap.self_.is_alive = false;
        far.snap.durability_pct = 100;
        let _ = tick(&mut far);
        assert_eq!(tick(&mut far), BtResult::Success);
        assert!(happened(&far, &MockEvent::ResurrectFull), "too far to run");
        assert!(!happened(&far, &MockEvent::UseSpiritHealer));

        // Long: a near corpse, but the run has gone on past the give-up window.
        let mut long = owned(MockWorld::builder(), GUID + 9);
        long.blackboard
            .set(Key::DeathTimestampMs, Value::U64(long.time_ms));
        let _ = tick(&mut long);
        let _ = tick(&mut long);
        assert!(!happened(&long, &MockEvent::UseSpiritHealer));
        // Back at the graveyard, the run given up.
        long.time_ms += 6 * 60 * 1_000 + 1_000;
        assert_eq!(tick(&mut long), BtResult::Success);
        assert!(
            happened(&long, &MockEvent::ResurrectFull),
            "a run that long is stuck"
        );
        assert!(!happened(&long, &MockEvent::UseSpiritHealer));
    }

    /// A ghost that keeps coming closer to its body runs on past the old 90-second cut — S's own
    /// character was pulled back to the graveyard halfway there — while one that comes no closer
    /// for a minute is stuck and is revived where it stands.
    #[test]
    fn a_corpse_run_gives_up_only_when_it_stops_getting_closer() {
        let set_pos = |owned: &mut TestCtxOwned, x: f32| {
            owned
                .interface
                .with_state(|s| s.world_snap.self_.pos = pos(x, 0.0));
            owned.snap.self_.pos = pos(x, 0.0);
        };
        let mut run = owned(MockWorld::builder(), GUID + 10);
        run.blackboard
            .set(Key::DeathTimestampMs, Value::U64(run.time_ms));
        let _ = tick(&mut run); // release
        // Back from the graveyard 20 yards every 9 seconds: past 90 s and still coming closer.
        let mut x = 300.0;
        for _ in 0..12 {
            run.time_ms += 9_000;
            x -= 20.0;
            set_pos(&mut run, x);
            let _ = tick(&mut run);
        }
        assert!(
            !happened(&run, &MockEvent::UseSpiritHealer),
            "a run that is getting there is never cut short"
        );

        // Stuck where it stands for over a minute: it gives up and is revived on the spot.
        run.time_ms += 61_000;
        let _ = tick(&mut run);
        assert!(
            happened(&run, &MockEvent::ResurrectFull),
            "a stalled run ends in a revive where it stands"
        );
    }

    #[test]
    fn a_watched_graveyard_sends_the_ghost_back_to_an_unwatched_corpse() {
        // A human at the graveyard; the corpse 300 yards away is out of their sight. Sick already,
        // the bot would take the healer — but not in a human's sight.
        let mut owned = owned(MockWorld::builder().human_at(310.0, 0.0), GUID + 2);
        owned.interface.with_state(|s| {
            s.global_auras
                .insert(crate::world::wild::RESURRECTION_SICKNESS.raw());
        });
        let _ = tick(&mut owned); // release → the ghost is at the graveyard
        for _ in 0..3 {
            let _ = tick(&mut owned);
        }
        assert!(
            !happened(&owned, &MockEvent::UseSpiritHealer),
            "never revives in a human's sight"
        );
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::MoveTo { x, .. } if x.abs() < 0.1)),
            "runs back to its corpse: {:?}",
            owned.interface.events()
        );
        // At the corpse it reclaims it.
        owned
            .interface
            .with_state(|s| s.world_snap.self_.pos = pos(1.0, 0.0));
        owned.snap.self_.pos = pos(1.0, 0.0);
        assert_eq!(tick(&mut owned), BtResult::Success);
        assert!(happened(&owned, &MockEvent::ReclaimCorpse));
    }

    #[test]
    fn a_bot_killed_near_a_human_still_runs_back_to_its_corpse() {
        // Human standing right next to the corpse (310, 0), graveyard (0, 0) unseen:
        // the bot must still corpse-run instead of immediately taking Res Sickness.
        let mut owned = owned(MockWorld::builder().human_at(310.0, 0.0), GUID + 10);
        let _ = tick(&mut owned); // release
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            moved_to_corpse(&owned),
            "ghost must path back to its corpse even when a human is nearby"
        );
        assert!(
            !happened(&owned, &MockEvent::UseSpiritHealer),
            "must not immediately take Res Sickness at the spirit healer"
        );
    }

    #[test]
    fn when_corpse_is_camped_and_healer_is_watched_the_ghost_waits_then_asks_to_log_out() {
        let logout_after = u64::from(crate::config::get().wild.death_logout_after_secs) * 1_000;
        let mut owned = owned(
            MockWorld::builder().human_at(310.0, 0.0).human_at(5.0, 0.0),
            GUID + 3,
        );
        // Corpse is camped (so step 2 declines the corpse run) and both the corpse and the spirit
        // healer are in a human's view: the ghost waits quietly and eventually asks to log out.
        owned.blackboard.set(Key::CorpseCamped, Value::Bool(true));
        owned
            .blackboard
            .set(Key::DeathTimestampMs, Value::U64(owned.time_ms));
        let _ = tick(&mut owned); // release
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(!happened(&owned, &MockEvent::UseSpiritHealer));
        assert!(!happened(&owned, &MockEvent::ReclaimCorpse));
        assert!(
            !crate::login::retire::is_requested(GUID + 3),
            "too early to give up"
        );
        owned.time_ms += logout_after;
        let _ = tick(&mut owned);
        assert!(
            crate::login::retire::is_requested(GUID + 3),
            "dead long enough with no unseen way back: asks to leave"
        );
        crate::login::retire::withdraw(GUID + 3);
    }

    #[test]
    fn a_corpse_run_that_never_arrives_asks_to_log_out() {
        let logout_after = u64::from(crate::config::get().wild.death_logout_after_secs) * 1_000;
        let mut owned = owned(MockWorld::builder().human_at(310.0, 0.0), GUID + 6);
        owned
            .blackboard
            .set(Key::DeathTimestampMs, Value::U64(owned.time_ms));
        let _ = tick(&mut owned); // release
        let _ = tick(&mut owned); // running back
        assert!(!crate::login::retire::is_requested(GUID + 6));
        owned.time_ms += logout_after;
        let _ = tick(&mut owned);
        assert!(
            crate::login::retire::is_requested(GUID + 6),
            "still running after the give-up window: stuck, asks to leave"
        );
        crate::login::retire::withdraw(GUID + 6);
    }

    #[test]
    fn reviving_withdraws_an_earlier_logout_request() {
        crate::login::retire::request(GUID + 4);
        let mut owned = owned(MockWorld::builder(), GUID + 4);
        // Dying in a loop: the healer it is.
        owned.blackboard.set(Key::DeathCount, Value::U32(9));
        let _ = tick(&mut owned);
        assert_eq!(tick(&mut owned), BtResult::Success);
        assert!(!crate::login::retire::is_requested(GUID + 4));
    }

    #[test]
    fn a_grouped_bot_keeps_the_ordinary_recovery() {
        let tree = (behaviour::<MockWorld>().build)(&crate::engine::behaviour::Kit::new(
            crate::bot::state::PlayerClass::Warrior,
            crate::bot::state::PlayerSpec::WarriorArms,
        ))
        .into_bt();
        let mut owned = owned(MockWorld::builder(), GUID + 5);
        owned.snap.group_size = 2;
        let mut ctx = owned.ctx();
        assert_eq!(
            crate::engine::bt_nodes::BtNode::tick(&tree, &mut ctx),
            BtResult::Failure
        );
        assert!(!happened(&owned, &MockEvent::ReleaseSpirit));
    }

    const KILLER: playerbot_world::UnitHandle = 700;

    /// The mob that killed the bot, still standing over its body, aggroing at `reach` yards.
    fn camped(reach: f32, guid: u32) -> TestCtxOwned {
        let killer = playerbot_world::MockUnit {
            is_alive: true,
            level: 10,
            pos: pos(3.0, 0.0),
            ..playerbot_world::MockUnit::default()
        };
        let mut owned = owned(
            MockWorld::builder()
                .unit(KILLER, killer)
                .aggro_reach(KILLER, reach),
            guid,
        );
        // A ghost's own scan sees nothing: the aggro test is the map's.
        owned.nearby = Vec::new();
        owned
            .blackboard
            .set(Key::DeathTimestampMs, Value::U64(owned.time_ms));
        owned
    }

    /// The live death: the ghost ran back, reclaimed its body beside the Kobold Miner that killed
    /// it and died again on its feet. It now revives from a spot inside the reclaim radius that is
    /// out of the mob's reach. upstream: `FindCorpseAction` ("moving to revive some where safe").
    #[test]
    fn a_ghost_revives_out_of_its_killers_reach() {
        let mut owned = camped(18.0, GUID + 20);
        let _ = tick(&mut owned); // release
        arrive_at_corpse(&mut owned);
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            !happened(&owned, &MockEvent::ReclaimCorpse),
            "not beside the mob that killed it"
        );
        let spot = owned
            .interface
            .events()
            .iter()
            .find_map(|e| match e {
                MockEvent::MoveTo { x, y, .. } => Some((*x, *y)),
                _ => None,
            })
            .expect("it walks to a safe spot");
        assert!(
            (spot.0 - 3.0).hypot(spot.1) > 18.0 + crate::world::wild::AGGRO_MARGIN,
            "out of the killer's reach: {spot:?}"
        );
        assert!(
            spot.0.hypot(spot.1) < RECLAIM_DIST,
            "inside the reclaim radius"
        );

        // At that spot, it reclaims.
        owned.interface.with_state(|s| {
            s.world_snap.self_.pos = pos(spot.0, spot.1);
        });
        owned.snap.self_.pos = pos(spot.0, spot.1);
        owned.interface.clear_events();
        assert_eq!(tick(&mut owned), BtResult::Success);
        assert!(happened(&owned, &MockEvent::ReclaimCorpse));
    }

    /// Every spot inside the reclaim radius is in the camper's reach: the ghost steps out of the
    /// mob's reach and waits; still camped a minute on, it revives there — not at the spirit
    /// healer (S, Dec 6: "too frequent res sick when body is accessible").
    #[test]
    fn a_camped_corpse_is_waited_out_then_revived_out_of_reach() {
        let mut owned = camped(40.0, GUID + 22);
        let _ = tick(&mut owned); // release
        arrive_at_corpse(&mut owned);
        assert_eq!(tick(&mut owned), BtResult::Running);
        let spot = owned
            .interface
            .events()
            .iter()
            .find_map(|e| match e {
                MockEvent::MoveTo { x, y, .. } => Some((*x, *y)),
                _ => None,
            })
            .expect("it steps out of reach");
        assert!(
            (spot.0 - 3.0).hypot(spot.1) > 40.0 + crate::world::wild::AGGRO_MARGIN,
            "out of the camper's reach: {spot:?}"
        );
        assert!(
            (spot.0 - 300.0).abs() > 1.0,
            "not back to the graveyard: {spot:?}"
        );
        owned.interface.with_state(|s| {
            s.world_snap.self_.pos = pos(spot.0, spot.1);
        });
        owned.snap.self_.pos = pos(spot.0, spot.1);
        owned.interface.clear_events();
        assert_eq!(
            tick(&mut owned),
            BtResult::Running,
            "waits for the mob to move on"
        );
        assert!(!happened(&owned, &MockEvent::ResurrectFull));
        owned.time_ms += CAMP_WAIT_MS + 1_000;
        assert_eq!(tick(&mut owned), BtResult::Success);
        assert!(happened(&owned, &MockEvent::ResurrectFull));
        assert!(!happened(&owned, &MockEvent::UseSpiritHealer));
    }

    /// Every spot even well round the body is in the camper's reach: the unwatched spirit healer
    /// it is. upstream: `ShouldSpiritHealerValue` ("Enemies near corpse so try grave first").
    #[test]
    fn a_camped_corpse_sends_the_ghost_to_the_healer() {
        let mut owned = camped(200.0, GUID + 21);
        let _ = tick(&mut owned); // release
        arrive_at_corpse(&mut owned);
        let _ = tick(&mut owned);
        assert!(!happened(&owned, &MockEvent::ReclaimCorpse));
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::MoveTo { x, .. } if (*x - 300.0).abs() < 0.1)),
            "it walks back to the graveyard"
        );
        owned.interface.with_state(|s| {
            s.world_snap.self_.pos = pos(300.0, 0.0);
        });
        owned.snap.self_.pos = pos(300.0, 0.0);
        owned.time_ms += 6_000;
        let _ = tick(&mut owned);
        assert!(!happened(&owned, &MockEvent::ReclaimCorpse));
        assert!(happened(&owned, &MockEvent::UseSpiritHealer));
    }
}
