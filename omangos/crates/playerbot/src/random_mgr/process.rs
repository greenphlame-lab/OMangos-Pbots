//! `ProcessBot` port — the per-bot pass the random-bot manager runs once per tick: the bot's one
//! factory randomize.
//!
//! Split from the C++ `RandomPlayerbotMgr::ProcessBot(uint32 bot)`
//! and `ProcessBot(Player* player)` overloads:
//!
//! * The first overload walked the manager's `players` map and logged bots in and out on their
//!   `add` / `login` timers. **None of that lives here any more**: the login manager
//!   (`crate::login`) is the single owner of every random-bot login AND logout (design D19-D22), so
//!   the bot lifecycle has one place that decides it, one battleground / `.bot always` / human-master
//!   gate, and no second cache to disagree with. This manager used to run its own `add`-expiry and
//!   "no real players" logouts off a load-once [`EventCache`] that never saw the `add` timer the
//!   login path writes to the database, so it read a stale `add == 0` and could log a just-logged-in
//!   bot straight back out — the re-logout hazard the single owner removes. What is left is
//!   [`step_bot_lifecycle`]: skip a bot that is not in the world.
//! * The second overload ran the idle-bot cycle: randomize, then
//!   `change_strategy`, then teleport, each on a repeating timer. Only the bot's FIRST randomize
//!   survives ([`step_first_randomize`]): it is what gives a freshly created random bot its level
//!   and gear. The periodic re-randomize, the `change_strategy` relocation and the idle teleport are
//!   gone (D25, `docs/design/bot-autonomy-deletion-list.md` §4) — placement belongs to the
//!   population model, not a timer.
//!
//! The Rust version operates on `&mut EventCache` rather than the
//! whole `RandomMgrState` so callers can share the cache between the
//! worker tick and the console commands without borrow conflicts.

use playerbot_world::RandomMgrWorld;

use super::events::EventCache;

/// Decisions a single `ProcessBot` pass can emit. The worker tick
/// folds these into counters for the log line.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ProcessOutcome {
    /// Nothing to do this tick — bot is between scheduled actions.
    Idle,
    /// The bot's first randomize ran — `dispatch_randomize` (or, at max level,
    /// `dispatch_learn_spells`) was invoked and the `randomize` row written for good.
    Randomized,
    /// The bot was skipped — not in the world, or in / queued for a battleground.
    Skipped,
}

/// Flags the worker tick passes down so we don't have to drag the full config through a long call
/// chain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub struct ProcessContext {
    /// `sPlayerbotAIConfig.disableRandomLevels` — when true, the
    /// randomize branch short-circuits.
    pub disable_random_levels: bool,
    /// Whether random bots hold the `item` cheat. Silvermoon: without it the first-login randomize
    /// (a fresh level, gear, consumables and gold) is a gift, so the bot only learns its spells.
    pub free_items: bool,
}

/// What is left of the first half of the C++ `ProcessBot(uint32 bot)`: a bot that is not in the
/// world is skipped (`Some(Skipped)`); `None` means proceed to [`step_first_randomize`]. It never
/// logs a bot out — the login manager owns that (see the module docs).
pub fn step_bot_lifecycle(world: &dyn RandomMgrWorld, bot: u32) -> Option<ProcessOutcome> {
    if world.has_player_bot(bot) {
        None
    } else {
        Some(ProcessOutcome::Skipped)
    }
}

/// upstream `RandomPlayerbotMgr::ChangeStrategy`: relocate an idle bot — `rpg_chance` of the time to
/// an RPG/inn hub (towns and capitals), otherwise a level-appropriate grind spot — and teleport
/// there. `active_only` mirrors the `players.size()` argument upstream passes (teleport only near
/// online players). Despite the upstream name, this does NOT change AI strategies; it only moves the
/// bot. Only the operator's `change_strategy` console command runs it now — no timer does (D25 §4).
pub(crate) fn change_strategy_teleport(
    world: &dyn RandomMgrWorld,
    bot: u32,
    rpg_chance: f32,
    active_only: bool,
) {
    let threshold = crate::num::trunc_f32_u32(100.0 * rpg_chance);
    // A GATHERER is never sent to an RPG hub (a capital/inn): its disposition is to be out
    // gathering/grinding, so an RPG teleport would drop it in a city it immediately runs out of
    // ("teleport in, run out"). It takes the level-appropriate draw instead, landing where it can
    // actually work. Crafters / non-gatherers still populate the hubs.
    if !world.bot_is_gatherer(bot) && world.urand_range(0, 100) <= threshold {
        world.dispatch_random_teleport_for_rpg(bot, active_only);
    } else {
        world.dispatch_random_teleport_for_level(bot, active_only);
    }
}

/// What is left of the second half of `ProcessBot(Player*)`: the bot's first randomize. A random
/// bot that has never been randomized (no `randomize` row) gets one factory pass — at or below the
/// starting level that rolls its random level and gears it (`dispatch_randomize` →
/// `RandomizeFirst`), above it only refreshes its trainable spell kit, and a bot already at the
/// server's max level only learns its spells (its gear is never churned). The `randomize` row is
/// then written with no expiry, so the pass never repeats: there is no periodic re-randomize, no
/// `change_strategy` relocation and no idle teleport any more (D25 §4).
///
/// upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp
/// `RandomPlayerbotMgr::ProcessBot(Player*)` — its `randomize` branch, minus the
/// `ScheduleRandomize` re-arm; the `change_strategy` / `teleport` branches are not carried.
pub fn step_first_randomize(
    events: &mut EventCache,
    world: &dyn RandomMgrWorld,
    bot: u32,
    ctx: ProcessContext,
    now_epoch_s: u32,
) -> ProcessOutcome {
    if ctx.disable_random_levels || events.get_value(bot, "randomize", now_epoch_s, world) != 0 {
        return ProcessOutcome::Idle;
    }
    // upstream opens `ProcessBot(Player*)` with two hard refusals: a bot standing inside a
    // battleground (`:2295`) or merely waiting in a battleground queue (`:2298`) is not
    // randomised — the factory re-roll would re-gear it mid-game. Each predicate is a round trip
    // to the cross-map world registry, so it is read only when the randomize would dispatch.
    if world.bot_in_battleground(bot) || world.bot_in_battleground_queue(bot) {
        return ProcessOutcome::Skipped;
    }
    // `world_max_level` is 0 until the first real player seeds it; treat that as "cap unknown"
    // and don't gate.
    let max_level = world.world_max_level();
    let at_max_level = max_level > 0 && world.bot_level(bot).is_some_and(|lvl| lvl >= max_level);
    if at_max_level || !ctx.free_items {
        // An established max-level character keeps its gear + player gifts; it still learns its
        // spells/skills (a warrior with no stances just auto-attacks).
        world.dispatch_learn_spells(bot);
    } else {
        world.dispatch_randomize(bot);
    }
    // `valid_in == 0` never expires: the randomize is done for good.
    events.set_value(bot, "randomize", 1, 0, "", now_epoch_s, world);
    ProcessOutcome::Randomized
}

/// Combined `step_bot_lifecycle` + `step_first_randomize`: the worker tick counts a `Randomized`
/// against the `updateBots` budget, like the C++ `bool ProcessBot(uint32 bot)` return value.
pub fn process_bot(
    events: &mut EventCache,
    world: &dyn RandomMgrWorld,
    bot: u32,
    ctx: ProcessContext,
    now_epoch_s: u32,
) -> ProcessOutcome {
    if let Some(outcome) = step_bot_lifecycle(world, bot) {
        return outcome;
    }
    step_first_randomize(events, world, bot, ctx, now_epoch_s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::{MockRandomMgrEvent, MockRandomMgrWorld};

    fn ctx() -> ProcessContext {
        ProcessContext {
            disable_random_levels: false,
            free_items: true,
        }
    }

    #[test]
    fn missing_bot_is_skipped() {
        let world = MockRandomMgrWorld::new();
        let mut events = EventCache::new();
        let outcome = process_bot(&mut events, &world, 42, ctx(), 100);
        assert_eq!(outcome, ProcessOutcome::Skipped);
    }

    /// The re-logout regression: the login path writes a bot's `add` in-world timer to the
    /// database on login, but this manager's [`EventCache`] is load-once and still holds the
    /// stale `add == 0` from before. The manager used to read that as "time in world is up" and log
    /// the just-logged-in bot straight back out. It no longer logs anyone out at all, whatever its
    /// cache says — the login manager is the single owner.
    #[test]
    fn a_stale_add_timer_in_the_cache_never_logs_a_bot_out() {
        let world = MockRandomMgrWorld::new();
        world.set_owned_guids(vec![42]);
        let mut events = EventCache::new();
        // The cache loaded `add = 0` for this bot before it logged in; the fresh DB row the login
        // path wrote is not in it.
        events.set_value(42, "add", 0, 0, "", 0, &world);
        events.set_value(42, "randomize", 1, 0, "", 0, &world);
        let _ = world.events();

        for now in [100, 10_000, 1_000_000] {
            let outcome = process_bot(&mut events, &world, 42, ctx(), now);
            assert_eq!(outcome, ProcessOutcome::Idle, "at {now}");
        }
        assert!(
            !world
                .events()
                .iter()
                .any(|e| matches!(e, MockRandomMgrEvent::Logout(_))),
            "the random-bot manager must never log a bot out"
        );
    }

    /// No real player online is not this manager's business either: the empty-realm drain
    /// (design D19) belongs to the login manager, with its grace period.
    #[test]
    fn an_empty_realm_does_not_make_the_random_manager_log_bots_out() {
        let world = MockRandomMgrWorld::new();
        world.set_owned_guids(vec![9]);
        let mut events = EventCache::new();
        events.set_value(9, "randomize", 1, 0, "", 0, &world);
        let _ = world.events();
        assert_eq!(
            process_bot(&mut events, &world, 9, ctx(), 100),
            ProcessOutcome::Idle
        );
        assert!(world.events().is_empty(), "{:?}", world.events());
    }

    #[test]
    fn max_level_bot_keeps_its_gear_on_the_randomize_window() {
        let world = MockRandomMgrWorld::new();
        world.set_owned_guids(vec![7]);
        world.set_world_max_level(60);
        world.set_bot_levels(std::collections::HashMap::from([(7, 60)]));
        let mut events = EventCache::new();
        events.set_value(7, "add", 1, 10_000, "", 0, &world);

        let outcome = process_bot(&mut events, &world, 7, ctx(), 100);
        // The window still fires and re-arms so it doesn't busy-spin next tick...
        assert_eq!(outcome, ProcessOutcome::Randomized);
        assert_eq!(events.get_value(7, "randomize", 200, &world), 1);
        // ...but no gear re-roll was dispatched for the max-level bot.
        assert!(
            !world
                .events()
                .iter()
                .any(|e| matches!(e, MockRandomMgrEvent::Randomize(7))),
            "a max-level bot must not have its gear randomized on the timer"
        );
    }

    #[test]
    fn sub_max_level_bot_still_randomizes_on_the_window() {
        let world = MockRandomMgrWorld::new();
        world.set_owned_guids(vec![7]);
        world.set_world_max_level(60);
        world.set_bot_levels(std::collections::HashMap::from([(7, 40)]));
        let mut events = EventCache::new();
        events.set_value(7, "add", 1, 10_000, "", 0, &world);

        let outcome = process_bot(&mut events, &world, 7, ctx(), 100);
        assert_eq!(outcome, ProcessOutcome::Randomized);
        assert!(
            world
                .events()
                .iter()
                .any(|e| matches!(e, MockRandomMgrEvent::Randomize(7))),
            "a still-levelling bot should keep the incremental randomize pass"
        );
    }

    #[test]
    fn without_the_item_cheat_the_first_randomize_only_learns_spells() {
        let world = MockRandomMgrWorld::new();
        world.set_owned_guids(vec![7]);
        world.set_world_max_level(60);
        world.set_bot_levels(std::collections::HashMap::from([(7, 40)]));
        let mut events = EventCache::new();
        events.set_value(7, "add", 1, 10_000, "", 0, &world);

        let no_gifts = ProcessContext {
            free_items: false,
            ..ctx()
        };
        let outcome = process_bot(&mut events, &world, 7, no_gifts, 100);
        assert_eq!(outcome, ProcessOutcome::Randomized);
        assert!(
            !world
                .events()
                .iter()
                .any(|e| matches!(e, MockRandomMgrEvent::Randomize(7))),
            "no free gear, gold or consumables without the item cheat"
        );
    }

    #[test]
    fn change_strategy_never_sends_a_gatherer_to_an_rpg_hub() {
        // A gatherer's disposition is to be out gathering/grinding, so even at rpg_chance 1.0 it takes
        // the level-appropriate draw, never the RPG hub (a capital it would immediately run out of).
        let world = MockRandomMgrWorld::new();
        world.set_gatherer(7);
        change_strategy_teleport(&world, 7, 1.0, true);
        let ev = world.events();
        assert!(
            ev.iter()
                .any(|e| matches!(e, MockRandomMgrEvent::RandomTeleportForLevel(7, _))),
            "a gatherer must relocate to a level spot, not an RPG hub"
        );
        assert!(
            !ev.iter()
                .any(|e| matches!(e, MockRandomMgrEvent::RandomTeleportForRpg(7, _))),
            "a gatherer must NEVER be sent to an RPG hub"
        );

        // A non-gatherer at the same rpg_chance still populates the hub.
        let world = MockRandomMgrWorld::new();
        change_strategy_teleport(&world, 8, 1.0, true);
        assert!(
            world
                .events()
                .iter()
                .any(|e| matches!(e, MockRandomMgrEvent::RandomTeleportForRpg(8, _))),
            "a non-gatherer at rpg_chance 1.0 must still go to the RPG hub"
        );
    }

    /// The guard is narrow: a bot that is neither in a match nor queued still takes every action.
    #[test]
    fn the_battleground_guard_does_not_freeze_an_ordinary_bot() {
        let world = MockRandomMgrWorld::new();
        world.set_owned_guids(vec![7]);
        let mut events = EventCache::new();
        events.set_value(7, "add", 1, 10_000, "", 0, &world);
        let outcome = process_bot(&mut events, &world, 7, ctx(), 100);
        assert_eq!(outcome, ProcessOutcome::Randomized);
    }

    /// A never-randomized bot gets its one factory pass, and the `randomize` row is written with no
    /// expiry, so it never runs again however much time passes (D25 §4: no periodic re-randomize).
    #[test]
    fn the_first_randomize_runs_once_and_never_again() {
        let world = MockRandomMgrWorld::new();
        world.set_owned_guids(vec![7]);
        let mut events = EventCache::new();
        events.set_value(7, "add", 1, 0, "", 0, &world);

        assert_eq!(
            process_bot(&mut events, &world, 7, ctx(), 100),
            ProcessOutcome::Randomized
        );
        assert!(
            world
                .events()
                .iter()
                .any(|e| matches!(e, MockRandomMgrEvent::Randomize(7))),
            "expected Randomize(7)"
        );

        // A year later: still randomized, nothing dispatched.
        let later = 100 + 365 * 24 * 3600;
        assert_eq!(
            process_bot(&mut events, &world, 7, ctx(), later),
            ProcessOutcome::Idle
        );
        let dispatched = world.events();
        assert!(
            dispatched.is_empty(),
            "a randomized bot is never re-randomized or relocated, got {dispatched:?}"
        );
    }

    /// No timer relocates a bot: with its randomize done and the old `change_strategy` / `teleport`
    /// rows long expired, a pass dispatches nothing (D25 §4).
    #[test]
    fn no_timer_relocates_a_bot() {
        let world = MockRandomMgrWorld::new();
        world.set_owned_guids(vec![5]);
        let mut events = EventCache::new();
        events.set_value(5, "add", 1, 0, "", 0, &world);
        events.set_value(5, "randomize", 1, 0, "", 0, &world);
        events.set_value(5, "change_strategy", 1, 10, "", 0, &world);
        events.set_value(5, "teleport", 1, 10, "", 0, &world);
        let _ = world.events(); // drop the arrangement's bookkeeping

        assert_eq!(
            process_bot(&mut events, &world, 5, ctx(), 10_000),
            ProcessOutcome::Idle
        );
        let dispatched = world.events();
        assert!(
            dispatched.is_empty(),
            "no relocation may be dispatched, got {dispatched:?}"
        );
    }

    /// upstream: `RandomPlayerbotMgr::ProcessBot(Player*)` `:2295` / `:2298` — a bot inside a
    /// battleground, or queued for one, is not randomized (the factory re-roll would re-gear it
    /// mid-game); the pass waits for the match to end.
    #[test]
    fn a_bot_in_or_queued_for_a_battleground_is_not_randomized() {
        for queued in [false, true] {
            let world = MockRandomMgrWorld::new();
            world.set_owned_guids(vec![5]);
            if queued {
                world.set_in_battleground_queue(5);
            } else {
                world.set_in_battleground(5);
            }
            let mut events = EventCache::new();
            events.set_value(5, "add", 1, 0, "", 0, &world);
            let _ = world.events();

            assert_eq!(
                process_bot(&mut events, &world, 5, ctx(), 100),
                ProcessOutcome::Skipped,
                "queued={queued}"
            );
            assert!(world.events().is_empty(), "queued={queued}");
            assert_eq!(events.get_value(5, "randomize", 100, &world), 0);
        }
    }

    #[test]
    fn disable_random_levels_skips_randomize() {
        let world = MockRandomMgrWorld::new();
        world.set_owned_guids(vec![1]);
        let mut events = EventCache::new();
        events.set_value(1, "add", 1, 10_000, "", 0, &world);

        let mut c = ctx();
        c.disable_random_levels = true;
        assert_eq!(
            process_bot(&mut events, &world, 1, c, 100),
            ProcessOutcome::Idle
        );
    }
}
