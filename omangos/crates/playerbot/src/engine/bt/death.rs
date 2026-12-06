//! Death-recovery decisions shared by the behaviour-tree leaf and the wild solo bot's quiet
//! recovery (`behaviours::death_recovery::quiet_recovery`).

use crate::engine::context::TickContext;
use playerbot_world::World;

/// Whether a dead bot should revive at the spirit healer rather than run back to its corpse — the
/// playerbots' corpse-first preference: the healer only when the bot is dying in a loop, when there
/// is no corpse, when it has been dead too long (or its corpse run is stuck), or when mobs camp the corpse.
/// Otherwise it sticks to the corpse — reclaiming it costs no Resurrection Sickness.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/values/DeadValues.cpp
/// `ShouldSpiritHealerValue::Calculate`
pub(crate) fn should_spirit_healer<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> bool {
    /// `sPlayerbotAIConfig.sightDistance` — the enemies-near / in-sight radius.
    const SIGHT: f32 = 100.0;
    if healer_forced(ctx) {
        return true;
    }
    // A real player's own character, and a bot waiting for its real-player master: no further
    // reason sends them to the healer (see `healer_forced`).
    if super::is_self_bot(ctx)
        || ctx.interface.self_is_owned_character()
        || ctx.interface.factory_has_real_player_master()
    {
        return false;
    }
    // Enemies near corpse vs. graveyard. upstream: with hostiles around, avoid the spot
    // the bot is closest to — if the grave is in sight (enemies are there) corpse-run; if
    // the corpse is in sight (enemies camp it) take the graveyard res instead.
    //
    // A wild solo bot does not ask this (`quiet_recovery` asks [`healer_forced`] and tests the
    // body's own surroundings): any mob within 100 yards of a ghost that had come within 100 yards
    // of its body sent it to the healer, so nearly every run in a mob-filled zone ended in
    // Resurrection Sickness with the body in plain reach (S, Dec 6).
    if !ctx.interface.get_nearby_units(SIGHT, true).is_empty() {
        let me = ctx.self_pos();
        let in_sight = |pos: playerbot_world::BotPosition| {
            let (dx, dy) = (me.x - pos.x, me.y - pos.y);
            dx * dx + dy * dy < SIGHT * SIGHT
        };
        if ctx.interface.bot_graveyard_position().is_some_and(in_sight) {
            return false; // enemies near the grave → run for the corpse
        }
        if ctx.interface.get_corpse_position().is_some_and(in_sight) {
            return true; // enemies camp the corpse → revive at the grave
        }
    }
    // Stick to the corpse run.
    false
}

/// The reasons a bot takes the spirit healer whatever lies round its body: dead or running too
/// long, a corpse run that is stuck, dying in a loop, no corpse, or a corpse too far to run to —
/// never for a real player's own character, and a bot under a real player otherwise waits for
/// its master. [`should_spirit_healer`] adds the "enemies near the corpse" call on top.
pub(crate) fn healer_forced<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> bool {
    use crate::engine::blackboard::Key;
    /// upstream: `DEATH_COUNT_BEFORE_REVIVING_AT_SPIRIT_HEALER`.
    const MAX_DEATHS: u32 = 8;
    // Silvermoon: a real player's own character — `.bot self`, or one of their characters the
    // bot AI plays for them — must never be silently teleported to a graveyard and given Spirit
    // Healer Resurrection Sickness and durability loss without the player choosing it themselves.
    if super::is_self_bot(ctx) || ctx.interface.self_is_owned_character() {
        return false;
    }
    let death_count = ctx.blackboard.get_u32(Key::DeathCount).unwrap_or(0);
    // HARD GIVE-UP — overrides the wait-for-master courtesy below. A bot (grouped or not)
    // that has lain dead this long is not getting a rez; self-rescue at the spirit healer
    // (sanctioned teleport/revive) rather than break the illusion by lying dead for minutes.
    // This is exactly what stranded a bot grouped with a player who never rez'd it: the
    // master gate below made it wait FOREVER (it only revived once the group broke). The
    // 30s "wait for the master" window in the death subtree (step 2) is the courtesy; past
    // these give-up thresholds the bot stops waiting.
    let (dead_too_long, corpse_run_stuck, too_far) = corpse_run_give_up(ctx);
    // A ghost waiting out a camped body stands still by design: its wait is not a stalled run
    // (the wait ends in a revive on the spot after a minute, `quiet_recovery`).
    let waiting_out_a_camp = ctx.blackboard.get_u64(Key::CorpseCampSinceMs).is_some();
    if dead_too_long || (corpse_run_stuck && !waiting_out_a_camp) {
        return true;
    }
    // A bot under a real player's command otherwise waits for its master to rez it, not the
    // spirit healer. upstream: `ShouldSpiritHealerValue`'s `HasActivePlayerMaster() → false`.
    if ctx.interface.factory_has_real_player_master() {
        return false;
    }
    // Silvermoon: no upstream `durability < 10` "nothing to lose" gate. The healer takes a quarter
    // off every item *and* gives Resurrection Sickness, which sends the bot walking to town at a
    // quarter of its strength; for a broke bot with broken gear that walk was the next death. On
    // Dec 6 (build 2308162) 437 of 439 deaths in 20 minutes ended at the healer, three in four of
    // them through this gate, and 538 of 1,852 bots wore broken gear a day after a free repair
    // (S: "we did a free repair and it didn't help"). Reclaiming the body costs nothing.
    let dying_in_a_loop = death_count > MAX_DEATHS;
    // No body to run back to → revive at the healer. upstream: `!bot->GetCorpse()`. The
    // dead subtree releases (creating the corpse) before this evaluates, so this is the
    // abnormal-case safety net, not the common path.
    let corpse = ctx.interface.get_corpse_position();
    dying_in_a_loop || corpse.is_none() || too_far
}

/// Why a ghost's run back to its body is over: `(dead too long, run stuck, body too far)`.
///
/// * dead too long — upstream's two `deadTime` gates (`DeathTimestampMs` is stamped by
///   `RecordDeathTime`);
/// * run stuck — it has come no closer for a minute, or has run for six;
/// * body too far — further off than a ghost runs in the give-up window: take the way out now
///   rather than after a doomed run. (Not upstream's — its 10/20-minute gates bound the run.)
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/values/DeadValues.cpp
/// `ShouldSpiritHealerValue::Calculate` (the `deadTime` gates)
pub(crate) fn corpse_run_give_up<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> (bool, bool, bool) {
    use crate::engine::blackboard::Key;
    /// Dead this long *and* having died before → stop corpse-running. upstream:
    /// `deadTime > 10 * MINUTE && deathCount > 1`.
    const LONG_DEAD_REPEAT_MS: u64 = 10 * 60 * 1000;
    /// Dead this long regardless of death count. upstream: `deadTime > 20 * MINUTE`.
    const LONG_DEAD_MS: u64 = 20 * 60 * 1000;
    /// Corpse-run give-up: a ghost that has come no closer to its corpse for this long is stuck
    /// (no path, a mountain in the way, a body on a ledge). Silvermoon: the old flat 90 s cut
    /// every run longer than that — a 500-yard graveyard walk was "stuck" halfway there — and
    /// 5,768 of 5,855 bot deaths in one afternoon ended at the healer, each taking a quarter off
    /// every item: half the bots ran with broken gear (S watched their own character pulled back
    /// to the graveyard halfway to its body, 2026-12-05).
    const CORPSE_RUN_STALL_MS: u64 = 60 * 1000;
    /// Progress closer than this (yards, squared) counts as coming closer to the body.
    const CORPSE_RUN_PROGRESS_SQ: f32 = 3.0 * 3.0;
    /// A run still going this long gives up whatever its progress.
    const CORPSE_RUN_GIVEUP_MS: u64 = 6 * 60 * 1000;
    /// The farthest corpse a ghost sets out for: what it runs in the give-up window at run speed
    /// (7 yd/s, `baseMoveSpeed[MOVE_RUN]`) with half spare for the path not being a straight line.
    const CORPSE_RUN_MAX_YARDS: f32 = 7.0 * 360.0 * 0.5;
    let death_count = ctx.blackboard.get_u32(Key::DeathCount).unwrap_or(0);
    let dead_ms = ctx
        .blackboard
        .get_u64(Key::DeathTimestampMs)
        .map_or(0, |died_at| ctx.server_time_ms.saturating_sub(died_at));
    let dead_too_long =
        (dead_ms > LONG_DEAD_REPEAT_MS && death_count > 1) || dead_ms > LONG_DEAD_MS;
    let stuck = dead_ms > CORPSE_RUN_GIVEUP_MS
        || corpse_run_stalled(ctx, CORPSE_RUN_STALL_MS, CORPSE_RUN_PROGRESS_SQ);
    let too_far = ctx.interface.get_corpse_position().is_some_and(|c| {
        let me = ctx.self_pos();
        (c.x - me.x).hypot(c.y - me.y) > CORPSE_RUN_MAX_YARDS
    });
    (dead_too_long, stuck, too_far)
}

/// Whether a ghost's run to its corpse has stalled: it has come no closer than
/// `progress_sq` (squared yards) to its best distance for `stall_ms`. Each call books the run's
/// best distance and when it last improved ([`Key::CorpseRunBestDistSq`],
/// [`Key::CorpseRunProgressMs`]); a living bot, or one with no corpse on this map, clears them.
fn corpse_run_stalled<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    stall_ms: u64,
    progress_sq: f32,
) -> bool {
    use crate::engine::blackboard::{Key, Value};
    let now = ctx.server_time_ms;
    let corpse = ctx.interface.get_corpse_position();
    let (Some(corpse), true) = (corpse, ctx.self_is_ghost()) else {
        ctx.blackboard.clear(Key::CorpseRunBestDistSq);
        ctx.blackboard.clear(Key::CorpseRunProgressMs);
        return false;
    };
    let me = ctx.self_pos();
    let dist_sq = (corpse.x - me.x).powi(2) + (corpse.y - me.y).powi(2);
    let best = ctx.blackboard.get_f32(Key::CorpseRunBestDistSq);
    let since = ctx.blackboard.get_u64(Key::CorpseRunProgressMs);
    if let (Some(best), Some(since)) = (best, since)
        && dist_sq + progress_sq >= best
    {
        return now.saturating_sub(since) > stall_ms;
    }
    // The first look at this run, or a step closer.
    ctx.blackboard
        .set(Key::CorpseRunBestDistSq, Value::F32(dist_sq));
    ctx.blackboard
        .set(Key::CorpseRunProgressMs, Value::U64(now));
    false
}

/// A ghost runs back to a body on another map for at most this long (ms since it died), then
/// gives up to the spirit-healer fallbacks below it. A dungeon's graveyard lies a short walk from
/// its entrance, but the walk can wind through a mine or up a mountain; five minutes is far past
/// any real run and well short of upstream's 10/20-minute gates.
const RUN_BACK_GIVEUP_MS: u64 = 5 * 60 * 1000;

/// `Bt::RunBackToCorpse` — a ghost whose body lies on another map travels back to it. That is
/// what dying in an instance leaves: the release puts the ghost at the graveyard outside, on the
/// continent, while the body stays inside. The core travel executor walks the ghost to the
/// instance's door, and the door itself revives it on the way in (the core's dungeon-entrance
/// check), so the bot comes back alive at the entrance. `Running` while the trip is on; `Failure`
/// (fall through to the same-map corpse run and the spirit healer) with no such body, no way to
/// it, or once the run has gone on past [`RUN_BACK_GIVEUP_MS`].
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/ReviveFromCorpseAction.cpp
/// `FindCorpseAction::Execute` (the `MoveTo` to the corpse's map and position)
pub(crate) fn tick_run_back_to_corpse<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> crate::engine::bt_nodes::BtResult {
    use crate::engine::blackboard::Key;
    use crate::engine::bt_nodes::BtResult;
    use playerbot_world::MoveClass;
    if !ctx.self_is_ghost() {
        return ctx.fail_why("not a ghost");
    }
    // upstream: `if (bot->InBattleGround()) return false;`
    if ctx.interface.is_in_battleground() {
        return ctx.fail_why("in a battleground");
    }
    let Some(corpse) = ctx.interface.corpse_location() else {
        return ctx.fail_why("no corpse");
    };
    if corpse.map_id == ctx.self_pos().map_id {
        return ctx.fail_why("the body is on this map — the plain corpse run's");
    }
    let dead_ms = ctx
        .blackboard
        .get_u64(Key::DeathTimestampMs)
        .map_or(0, |died_at| ctx.server_time_ms.saturating_sub(died_at));
    if dead_ms > RUN_BACK_GIVEUP_MS {
        return ctx.fail_why(format_args!(
            "ran back for {dead_ms}ms — giving up to the spirit healer"
        ));
    }
    if !ctx.interface.travel_route_exists(corpse.map_id) {
        return ctx.fail_why(format_args!("no way back to map {}", corpse.map_id));
    }
    let prev = ctx.interface.movement_set_class(MoveClass::Loot);
    ctx.interface
        .set_travel_target(corpse.map_id, corpse.x, corpse.y, corpse.z);
    ctx.interface.movement_set_class(prev);
    ctx.why(format_args!(
        "ghost: running back to my body on map {}",
        corpse.map_id
    ));
    BtResult::Running
}

#[cfg(test)]
mod run_back_tests {
    use playerbot_world::{BotPosition, MockEvent, MockWorld};

    use crate::engine::blackboard::{Key, Value};
    use crate::engine::bt::Bt;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::TestCtxOwned;

    const CORPSE: BotPosition = BotPosition {
        x: -16.0,
        y: -383.0,
        z: 61.0,
        o: 0.0,
        map_id: 36,
    };

    /// A ghost at the Moonbrook graveyard (map 0), its body inside the Deadmines (map 36).
    fn ghost(corpse: BotPosition) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = false;
        owned.snap.self_.is_ghost = true;
        owned.snap.self_.pos = BotPosition {
            x: -11_000.0,
            y: 1_500.0,
            z: 40.0,
            o: 0.0,
            map_id: 0,
        };
        owned.interface = MockWorld::builder().corpse_location(corpse).build();
        owned.time_ms = 1_000_000;
        owned
            .blackboard
            .set(Key::DeathTimestampMs, Value::U64(990_000));
        owned
    }

    fn travelled(owned: &TestCtxOwned) -> bool {
        owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::SetTravelTarget { .. }))
    }

    /// D27: a ghost released out of an instance travels back to its body inside — the instance
    /// door revives it on the way in.
    #[test]
    fn a_ghost_runs_back_into_the_instance_its_body_lies_in() {
        let mut owned = ghost(CORPSE);
        assert_eq!(
            Bt::RunBackToCorpse.tick(&mut owned.ctx()),
            BtResult::Running
        );
        assert!(
            owned
                .interface
                .events()
                .contains(&MockEvent::SetTravelTarget {
                    map: 36,
                    x: -16.0,
                    y: -383.0,
                    z: 61.0,
                })
        );
    }

    /// A body on the ghost's own map is the plain corpse run's; a living bot has no run; a map no
    /// route reaches is not travelled to; a run gone on too long gives up to the spirit healer.
    #[test]
    fn the_run_back_is_only_for_a_ghost_with_a_way_to_a_body_elsewhere() {
        let mut same_map = ghost(BotPosition {
            map_id: 0,
            ..CORPSE
        });
        assert_eq!(
            Bt::RunBackToCorpse.tick(&mut same_map.ctx()),
            BtResult::Failure
        );
        assert!(!travelled(&same_map));

        let mut alive = ghost(CORPSE);
        alive.snap.self_.is_alive = true;
        alive.snap.self_.is_ghost = false;
        assert_eq!(
            Bt::RunBackToCorpse.tick(&mut alive.ctx()),
            BtResult::Failure
        );
        assert!(!travelled(&alive));

        let mut no_way = ghost(CORPSE);
        no_way
            .interface
            .with_state(|s| s.travel_route_exists = false);
        assert_eq!(
            Bt::RunBackToCorpse.tick(&mut no_way.ctx()),
            BtResult::Failure
        );
        assert!(!travelled(&no_way));

        let mut too_long = ghost(CORPSE);
        too_long.time_ms = 990_000 + super::RUN_BACK_GIVEUP_MS + 1;
        assert_eq!(
            Bt::RunBackToCorpse.tick(&mut too_long.ctx()),
            BtResult::Failure
        );
        assert!(!travelled(&too_long));
    }

    /// A real player's own character running in Auto mode (`.bot self`) must never be silently
    /// auto-resurrected at a Spirit Healer even after the 90-second stuck-ghost timeout.
    #[test]
    fn a_self_bot_never_auto_spirit_heals() {
        let mut owned = ghost(CORPSE);
        owned.time_ms = 990_000 + 600_000; // well past 90s give-up
        let mut ctx = owned.ctx();
        ctx.master_guid = Some(ctx.bot_handle);
        assert!(
            !super::should_spirit_healer(&mut ctx),
            "self-bot must not silently trigger Spirit Healer Resurrection Sickness"
        );
    }

    /// A dead `.bot self` character (who is its own master) must skip `wait_for_master_rez` and
    /// release spirit so it can corpse-run back to its body.
    #[test]
    fn a_dead_self_bot_releases_spirit_instead_of_waiting_for_itself() {
        use crate::bot::init::build_bot_trees;
        use crate::bot::state::PlayerSpec;
        use crate::engine::bt::PlayerClass;

        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = false;
        owned.snap.self_.is_ghost = false;
        let trees = build_bot_trees::<MockWorld>(PlayerClass::Rogue, PlayerSpec::RogueCombat);
        {
            let mut ctx = owned.ctx();
            ctx.master_guid = Some(ctx.bot_handle);
            let _ = trees.dead.tick(&mut ctx);
        }
        assert!(
            owned.interface.events().contains(&MockEvent::ReleaseSpirit),
            "self-bot must release spirit instead of waiting for itself in wait_for_master_rez"
        );
    }
}
