//! BG / LFG queue accounting — ports `CheckBgQueue` and `CheckLfgQueue`.
//!
//! The C++ originals at `RandomPlayerbotMgr.cpp:1132` and `1478` both:
//!
//! 1. Skip early if less than 30 seconds have elapsed since the last
//!    pass (`BgCheckTimer + 30 > now`).
//! 2. Clear the current bucket matrices.
//! 3. Walk the real-player list + the bot roster, bumping the matching
//!    cell for each queued entry and flipping `need_bots` / pushing
//!    dungeon ids where appropriate.
//!
//! The Rust versions defer the walk-and-classify step to the world
//! trait. `world.query_bg_queue()` yields a pre-flattened
//! [`BgQueueEntry`] per queued player/bot, and `world.query_lfg_queue()`
//! yields one [`LfgQueueEntry`] per player waiting at a meeting stone.
//! We just rebuild `state.buckets` from those rows; the LFG read is also
//! published to the bots ([`crate::lfg::board`]), whose own `LfgJoinAction`
//! (`behaviours::maintenance::lfg_join`) queues them for what humans wait for.

use playerbot_world::{BgQueueEntry, LfgQueueEntry, RandomMgrWorld};

use super::buckets::{ArenaKey, BgKey};
use super::state::RandomMgrState;

/// Minimum seconds between successive [`check_bg_queue`] passes.
/// Mirrors the literal `30` in the C++ `CheckBgQueue` prologue.
pub const BG_CHECK_INTERVAL_S: u32 = 30;

/// Minimum seconds between successive [`check_lfg_queue`] passes.
/// Matches the same `30`-second cadence on the LFG side.
pub const LFG_CHECK_INTERVAL_S: u32 = 30;

/// Run one `CheckBgQueue` pass if the cadence allows. Returns `true`
/// if the bucket matrices were rebuilt this tick.
///
/// The rebuild itself is idempotent — if the cadence hits twice at the
/// same `now_epoch_s`, the second call rewrites the same counters.
pub fn check_bg_queue(
    state: &mut RandomMgrState,
    world: &dyn RandomMgrWorld,
    now_epoch_s: u32,
) -> bool {
    // The C++ seeds the timer to `now` on the first tick and returns
    // without doing any work. We replicate that so the first 30-second
    // window stays empty instead of immediately rebuilding.
    if state.timers.bg_check == 0 {
        state.timers.bg_check = now_epoch_s;
        return false;
    }
    if now_epoch_s < state.timers.bg_check + BG_CHECK_INTERVAL_S {
        return false;
    }
    state.timers.bg_check = now_epoch_s;

    // Clear everything — the C++ does this before walking the players
    // map so stale cells from the previous pass don't leak in.
    state.buckets.reset_bg_counters();

    let rows = world.query_bg_queue();
    for row in rows {
        apply_bg_row(state, &row);
    }

    true
}

/// A battleground's minimum level by `battleground_template.id` (1 AV, 2 WSG, 3 AB), or `None` for
/// an unknown type. Mirrors the vanilla templates' `min_level`.
fn bg_min_level(bg_type: u32) -> Option<u8> {
    match bg_type {
        1 => Some(51),
        2 => Some(10),
        3 => Some(20),
        _ => None,
    }
}

/// A battleground's max players per team (`GetMaxPlayersPerTeam`): AV 40, WSG 10, AB 15.
fn bg_team_size(bg_type: u32) -> Option<u32> {
    match bg_type {
        1 => Some(40),
        2 => Some(10),
        3 => Some(15),
        _ => None,
    }
}

/// The BG-relative level bracket for `level` in `bg_type` (`(level - min) / 10`, clamped to the top
/// band 5). upstream: `BattleGroundMgr::GetBattleGroundBracketIdFromLevel`.
fn bg_bracket(level: u8, bg_type: u32) -> Option<u32> {
    let min = bg_min_level(bg_type)?;
    Some(u32::from((level.saturating_sub(min) / 10).min(5)))
}

/// Queues idle, level-matching bots into the battleground brackets a real player is waiting in, on
/// the under-represented side, until each side reaches `max_per_team` — so the queue pops and the
/// two teams stay balanced.
///
/// Manager-driven dispatch — our threading model has the manager drive per-bot actions, unlike the
/// reference's bot-side `BattleGroundJoinAction` reading `NeedBots` — but the join rule is the same:
/// a bot queues only when its team is not ahead (`needAlly = HCount >= ACount`) and that side is not
/// already full. The registry dedups a duplicate queue. Call right after a fresh [`check_bg_queue`]
/// pass (it recomputes the `need_bots`/count matrix). upstream: `BattleGroundJoinAction`'s join gate.
pub fn fill_bg_queues(state: &RandomMgrState, world: &dyn RandomMgrWorld) {
    // A real player flips both teams of a bracket, so collapse to the distinct (bg_type, bracket).
    let mut needy: Vec<(u32, u32)> = state
        .buckets
        .need_bots
        .iter()
        .filter(|&(_, &need)| need)
        .map(|(key, _)| (key.bg_type, key.bracket_id))
        .collect();
    needy.sort_unstable();
    needy.dedup();
    if needy.is_empty() {
        return;
    }

    let bots = world.owned_bot_guids();
    for (bg_type, bracket) in needy {
        let Some(team_size) = bg_team_size(bg_type) else {
            continue;
        };
        // Current per-side queue depth (real players + bots already queued). upstream: ACount/HCount.
        let alliance_key = BgKey::new(bg_type, bracket, 0);
        let horde_key = BgKey::new(bg_type, bracket, 1);
        let mut alliance =
            state.buckets.bg_bots(alliance_key) + state.buckets.bg_players(alliance_key);
        let mut horde = state.buckets.bg_bots(horde_key) + state.buckets.bg_players(horde_key);

        // The bots whose level lands in this bracket, shuffled so a different set fills over time.
        let mut candidates: Vec<u32> = bots
            .iter()
            .copied()
            .filter(|&guid| {
                world
                    .bot_level(guid)
                    .and_then(|level| u8::try_from(level).ok())
                    .and_then(|level| bg_bracket(level, bg_type))
                    .is_some_and(|computed| computed == bracket)
            })
            .collect();
        for i in (1..candidates.len()).rev() {
            let j = usize::try_from(world.urand_range(0, u32::try_from(i).unwrap_or(u32::MAX)))
                .unwrap_or(0)
                .min(i);
            candidates.swap(i, j);
        }

        for guid in candidates {
            // Stop once both sides are full (the bracket can field a match). upstream: the
            // `BgCount >= BracketSize && ACount >= TeamSize && HCount >= TeamSize` early return.
            if alliance >= team_size && horde >= team_size {
                break;
            }
            let Some(team) = world.bot_team(guid) else {
                continue;
            };
            // Queue only on the side that is not ahead and not yet full. upstream:
            // `needAlly = HCount >= ACount` / `needHorde = ACount >= HCount` + the per-team cap.
            let join = if team == 0 {
                horde >= alliance && alliance < team_size
            } else {
                alliance >= horde && horde < team_size
            };
            if !join {
                continue;
            }
            world.dispatch_bg_join(guid, bg_type);
            if team == 0 {
                alliance += 1;
            } else {
                horde += 1;
            }
        }
    }
}

/// Run one `CheckLfgQueue` pass if the cadence allows: rebuild the per-side list of dungeons humans
/// wait for (and who is queued) and publish it to the bots. Returns whether a pass ran.
/// upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp
/// `RandomPlayerbotMgr::CheckLfgQueue` (`MANGOSBOT_ZERO`).
pub fn check_lfg_queue(
    state: &mut RandomMgrState,
    world: &dyn RandomMgrWorld,
    now_epoch_s: u32,
) -> bool {
    if state.timers.lfg_check == 0 {
        state.timers.lfg_check = now_epoch_s;
        return false;
    }
    if now_epoch_s < state.timers.lfg_check + LFG_CHECK_INTERVAL_S {
        return false;
    }
    state.timers.lfg_check = now_epoch_s;

    state.buckets.lfg_board = playerbot_world::LfgBoard::default();
    let rows = world.query_lfg_queue();
    for row in rows {
        apply_lfg_row(state, &row);
    }
    let board = &state.buckets.lfg_board;
    if !board.queued.is_empty() {
        tracing::debug!(
            queued = board.queued.len(),
            alliance_wants = board.wanted_for(0).len(),
            horde_wants = board.wanted_for(1).len(),
            "CheckLfgQueue: the meeting-stone queue"
        );
    }
    crate::lfg::board::publish(board.clone());

    true
}

/// Fold a single [`BgQueueEntry`] into the bucket matrices. Exposed
/// separately so tests can drive the classifier without stubbing a
/// full queue query.
pub fn apply_bg_row(state: &mut RandomMgrState, row: &BgQueueEntry) {
    let key = BgKey::new(row.queue_type, row.bracket_id, row.team_id);
    if row.is_bot {
        state.buckets.inc_bg_bots(key);
    } else {
        state.buckets.inc_bg_players(key);
    }

    // Arena rows also bump the arena counter. The C++ keyed this on
    // `(queueType, bracket, team, rated-or-not)`; we use the incoming
    // arena_type field directly (2/3/5) so the caller can distinguish
    // 2v2 / 3v3 / 5v5 without an extra lookup.
    if row.arena_type != 0 {
        let ak = ArenaKey::new(
            row.queue_type,
            row.bracket_id,
            row.team_id,
            u32::from(row.arena_type),
        );
        state.buckets.inc_arena_bots(ak);
        if row.arena_rating > 0 {
            state.buckets.rating.insert(key, row.arena_rating);
        }
    }

    // The C++ only flips `need_bots` for rows where the player is
    // still waiting (not yet invited, not yet in-world). Our trait
    // flattens that into the row list — every real-player row is
    // treated as "needs more bots on its side". Bot rows never flip
    // the flag; they're the filler.
    if !row.is_bot {
        if row.arena_type != 0 {
            state.buckets.set_need_bots(key, true);
        } else {
            state
                .buckets
                .set_need_bots(BgKey::new(row.queue_type, row.bracket_id, 0), true);
            state
                .buckets
                .set_need_bots(BgKey::new(row.queue_type, row.bracket_id, 1), true);
        }
    }
}

/// Fold one queued player into the LFG read: everyone is recorded as queued, and a human's wait adds
/// its dungeon (with their graveyard's continent) to their side's list — once per human, so a
/// dungeon more humans wait for is picked more often. upstream: the per-player body of
/// `CheckLfgQueue` (`LfgDungeons[player->GetTeam()].push_back((zoneId << 16) | areaId)`, over the
/// real players only).
pub fn apply_lfg_row(state: &mut RandomMgrState, row: &LfgQueueEntry) {
    let board = &mut state.buckets.lfg_board;
    board.queued.insert(
        row.guid,
        playerbot_world::LfgQueued {
            area_id: row.area_id,
            time_in_lfg_ms: row.time_in_lfg_ms,
            grouped: row.grouped,
        },
    );
    if !row.is_bot
        && let Some(wanted) = board.wanted.get_mut(usize::from(row.team_id))
    {
        wanted.push(playerbot_world::LfgWanted {
            area_id: row.area_id,
            grave_map_id: row.grave_map_id,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::{MockRandomMgrEvent, MockRandomMgrWorld};

    fn mk_world() -> MockRandomMgrWorld {
        MockRandomMgrWorld::new()
    }

    #[test]
    fn bracket_is_relative_to_each_battlegrounds_min_level() {
        // Warsong (id 2, min 10): 10-19 → 0, 20-29 → 1.
        assert_eq!(bg_bracket(15, 2), Some(0));
        assert_eq!(bg_bracket(25, 2), Some(1));
        // Alterac Valley (id 1, min 51): the whole 51-60 band is bracket 0.
        assert_eq!(bg_bracket(60, 1), Some(0));
        assert_eq!(bg_bracket(40, 9), None, "unknown battleground type");
    }

    /// Drive a Warsong bracket-0 need and return the `(guid, bg_type)` joins the fill dispatched.
    fn run_wsg_fill(
        world: &MockRandomMgrWorld,
        levels: &[(u32, u32)],
        teams: &[(u32, u32)],
    ) -> Vec<(u32, u32)> {
        let mut state = RandomMgrState::new();
        // A real Warsong (id 2) alliance player waiting in bracket 0 flips it to "needs bots".
        world.set_bg_queue(vec![BgQueueEntry {
            queue_type: 2,
            bracket_id: 0,
            team_id: 0,
            is_bot: false,
            level: 15,
            map_id: 489,
            arena_rating: 0,
            arena_type: 0,
        }]);
        let _ = check_bg_queue(&mut state, world, 1000); // seeds the timer
        assert!(check_bg_queue(&mut state, world, 1040)); // a real pass → need_bots + counts set
        world.set_owned_guids(levels.iter().map(|&(g, _)| g).collect());
        world.set_bot_levels(levels.iter().copied().collect());
        world.set_bot_teams(teams.iter().copied().collect());
        fill_bg_queues(&state, world);
        world
            .events()
            .into_iter()
            .filter_map(|event| match event {
                MockRandomMgrEvent::BgJoin(guid, bg_type) => Some((guid, bg_type)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn fill_nudges_only_level_matching_bots_into_needy_brackets() {
        let world = mk_world();
        // 100: level 15 → WSG bracket 0; 200: level 55 → bracket 4 (wrong bracket).
        let joins = run_wsg_fill(&world, &[(100, 15), (200, 55)], &[(100, 1), (200, 1)]);
        assert!(joins.contains(&(100, 2)));
        assert!(!joins.iter().any(|&(guid, _)| guid == 200));
    }

    #[test]
    fn fill_balances_teams_filling_the_under_represented_side() {
        let world = mk_world();
        // One real alliance player is waiting (alliance count 1, horde 0). The fill should queue a
        // horde bot first (the lagging side), not pile onto alliance.
        let joins = run_wsg_fill(
            &world,
            &[(100, 15), (200, 15)],
            &[(100, 0), (200, 1)], // 100 alliance, 200 horde
        );
        // The first dispatch goes to the horde bot (200); the alliance bot may follow once even.
        assert!(
            joins.contains(&(200, 2)),
            "the lagging horde side is filled"
        );
    }

    #[test]
    fn first_pass_seeds_timer_and_does_no_work() {
        let mut state = RandomMgrState::new();
        let world = mk_world();
        let rebuilt = check_bg_queue(&mut state, &world, 1000);
        assert!(!rebuilt);
        assert_eq!(state.timers.bg_check, 1000);
    }

    #[test]
    fn second_pass_within_cadence_is_skipped() {
        let mut state = RandomMgrState::new();
        let world = mk_world();
        let _ = check_bg_queue(&mut state, &world, 1000);
        let rebuilt = check_bg_queue(&mut state, &world, 1020);
        assert!(!rebuilt);
    }

    #[test]
    fn second_pass_after_cadence_rebuilds_matrix() {
        let mut state = RandomMgrState::new();
        let world = mk_world();
        world.set_bg_queue(vec![
            BgQueueEntry {
                queue_type: 1,
                bracket_id: 2,
                team_id: 0,
                is_bot: false,
                level: 40,
                map_id: 30,
                arena_rating: 0,
                arena_type: 0,
            },
            BgQueueEntry {
                queue_type: 1,
                bracket_id: 2,
                team_id: 1,
                is_bot: true,
                level: 40,
                map_id: 30,
                arena_rating: 0,
                arena_type: 0,
            },
        ]);

        let _ = check_bg_queue(&mut state, &world, 1000);
        let rebuilt = check_bg_queue(&mut state, &world, 1040);
        assert!(rebuilt);

        assert_eq!(state.buckets.bg_players(BgKey::new(1, 2, 0)), 1);
        assert_eq!(state.buckets.bg_bots(BgKey::new(1, 2, 1)), 1);
        // Player row flipped need_bots for both teams.
        assert!(state.buckets.need_bots(BgKey::new(1, 2, 0)));
        assert!(state.buckets.need_bots(BgKey::new(1, 2, 1)));
    }

    #[test]
    fn arena_row_populates_arena_bucket_and_rating() {
        let mut state = RandomMgrState::new();
        let world = mk_world();
        world.set_bg_queue(vec![BgQueueEntry {
            queue_type: 6,
            bracket_id: 3,
            team_id: 0,
            is_bot: false,
            level: 70,
            map_id: 559,
            arena_rating: 1550,
            arena_type: 2,
        }]);
        let _ = check_bg_queue(&mut state, &world, 1000);
        let _ = check_bg_queue(&mut state, &world, 1040);

        let ak = ArenaKey::new(6, 3, 0, 2);
        assert_eq!(state.buckets.arena_bots(ak), 1);
        let bk = BgKey::new(6, 3, 0);
        assert_eq!(state.buckets.rating.get(&bk).copied(), Some(1550));
    }

    #[test]
    fn rebuild_clears_previous_counters() {
        let mut state = RandomMgrState::new();
        state.buckets.inc_bg_players(BgKey::new(9, 9, 0));
        let world = mk_world();
        // Empty queue — rebuild should zero the stale cell.
        let _ = check_bg_queue(&mut state, &world, 1000);
        let _ = check_bg_queue(&mut state, &world, 1040);
        assert_eq!(state.buckets.bg_players(BgKey::new(9, 9, 0)), 0);
    }

    #[test]
    fn lfg_first_pass_seeds_timer() {
        let mut state = RandomMgrState::new();
        let world = mk_world();
        let rebuilt = check_lfg_queue(&mut state, &world, 500);
        assert!(!rebuilt);
        assert_eq!(state.timers.lfg_check, 500);
    }

    fn entry(guid: u32, team_id: u8, area_id: u32, is_bot: bool) -> LfgQueueEntry {
        LfgQueueEntry {
            guid,
            team_id,
            area_id,
            is_bot,
            grouped: false,
            roles: 0,
            time_in_lfg_ms: 1_000,
            grave_map_id: 0,
        }
    }

    #[test]
    fn lfg_rebuild_lists_what_humans_wait_for_and_who_is_queued() {
        let mut state = RandomMgrState::new();
        let world = mk_world();
        world.set_lfg_queue(vec![
            entry(1, 0, 1581, false),
            entry(2, 1, 718, false),
            entry(3, 0, 717, true),
        ]);
        let _ = check_lfg_queue(&mut state, &world, 500);
        assert!(check_lfg_queue(&mut state, &world, 540));

        let board = &state.buckets.lfg_board;
        let areas =
            |team| -> Vec<u32> { board.wanted_for(team).iter().map(|w| w.area_id).collect() };
        assert_eq!(areas(0), vec![1581], "a bot's own queue is not a want");
        assert_eq!(areas(1), vec![718]);
        assert_eq!(board.queued.len(), 3, "every queued player is recorded");
        assert_eq!(
            *crate::lfg::board::current(),
            *board,
            "the read is published"
        );
    }

    #[test]
    fn lfg_rebuild_clears_previous_lists() {
        let mut state = RandomMgrState::new();
        state.buckets.lfg_board.wanted[0].push(playerbot_world::LfgWanted {
            area_id: 999,
            grave_map_id: 0,
        });
        let world = mk_world();
        let _ = check_lfg_queue(&mut state, &world, 500);
        let _ = check_lfg_queue(&mut state, &world, 540);
        assert!(state.buckets.lfg_board.wanted_for(0).is_empty());
    }
}
