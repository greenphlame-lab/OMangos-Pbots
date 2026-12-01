//! Queue at the meeting stones for a dungeon a human of the bot's side waits for (design D26): a
//! free, ungrouped bot whose spec fills a role well enough picks, at random, a stone its level fits
//! for one of the dungeons humans wait for — near the human's continent, or anywhere from a
//! capital — and queues for it from where it stands (no walk to the stone). The core queue then
//! groups it with the human, humans first. The manager's `CheckLfgQueue` publishes what humans wait
//! for (`crate::lfg::board`).
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/LfgActions.cpp
//! `LfgJoinAction::isUseful` + `LfgJoinAction::JoinLFG` (`MANGOSBOT_ZERO`), fired by
//! classic/src/modules/PlayerBots/playerbot/strategy/generic/LfgStrategy.cpp's "random" trigger
//! (`RandomTrigger(ai, "random", 20)`: checked every `AiPlayerbot.RepeatDelay`, one time in 20).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::lfg::{JoinFacts, joinable_stones, lfg_join_refusal, lfg_role_of, role_word};
use playerbot_world::World;

/// upstream: the "random" trigger's `probability` (20).
const RANDOM_TRIGGER_ODDS: u32 = 20;

/// How long a bot's own join counts as "queued" before the next published board shows it — two
/// `CheckLfgQueue` passes.
const OWN_JOIN_MEMORY_MS: u64 = 2 * 30_000;

/// The `lfg_join` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "lfg_join",
        placements: &[(Tree::Maintenance, 225)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "join_lfg_for_a_human",
                handler: join_lfg,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .every(u64::from(crate::config::get().repeat_delay))
        },
    }
}

/// `LfgJoinAction`: the gates, then the remote `AddToQueue` for one of the joinable stones.
fn join_lfg<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.interface.random_u32(0, RANDOM_TRIGGER_ODDS - 1) != 0 {
        return BtResult::Failure;
    }
    let me = ctx.bot_handle;
    let board = ctx.interface.lfg_board();
    let low = shared::ObjectGuid::from_raw(me).counter();
    let now = ctx.server_time_ms;
    let own_join = ctx
        .blackboard
        .group_finder
        .queued
        .is_some_and(|(_, at)| now.saturating_sub(at) < OWN_JOIN_MEMORY_MS);
    let class = ctx.interface.unit_class(me);
    let level = ctx.interface.unit_level(me);
    let facts = JoinFacts {
        enabled: crate::config::get().random_bot_join_lfg,
        human_master: ctx.interface.bot_real_player_master().is_some(),
        grouped: !ctx.interface.bot_group_members().as_slice().is_empty(),
        battleground: ctx.interface.is_in_battleground()
            || ctx.interface.bot_in_battleground_queue(),
        dead: !ctx.interface.unit_is_alive(me),
        free: ctx.interface.unit_is_bot(me),
        in_instance: ctx.interface.bot_in_instance(),
        team: ctx.interface.unit_team(me),
        class,
        tab: ctx
            .interface
            .bot_get_spec_tab()
            .unwrap_or_else(|| shared::lfg_roles::highest_talent_tab(class, level, [0; 3])),
        queued: board.queued.contains_key(&low) || own_join,
    };
    if let Some(refusal) = lfg_join_refusal(&facts, &board) {
        if !matches!(refusal, crate::lfg::JoinRefusal::NothingWanted) {
            tracing::trace!(bot = me, %refusal, "lfg join: not queuing");
        }
        return ctx.fail_why(format_args!("not queuing: {refusal}"));
    }
    let stones = ctx.interface.meeting_stones();
    let here = ctx.interface.unit_position(me);
    let selected = joinable_stones(
        &stones,
        board.wanted_for(facts.team),
        u32::from(level),
        here.map_id,
        ctx.interface.is_in_capital(),
    );
    let Some(last) = selected.len().checked_sub(1) else {
        return ctx.fail_why(format_args!(
            "not queuing: {}",
            crate::lfg::JoinRefusal::NoDungeon
        ));
    };
    let pick = usize::try_from(
        ctx.interface
            .random_u32(0, u32::try_from(last).unwrap_or(u32::MAX)),
    )
    .unwrap_or(0)
    .min(last);
    let Some(stone) = selected.get(pick) else {
        return BtResult::Failure;
    };
    let (area_id, name) = (stone.area_id, stone.name.clone());
    if !ctx.interface.lfg_join(area_id) {
        return BtResult::Failure;
    }
    ctx.blackboard.group_finder.queued = Some((area_id, now));
    tracing::debug!(bot = me, area_id, dungeon = %name, "lfg join: queued for a dungeon a human waits for");
    ctx.why(format_args!(
        "queued for {name} as {}",
        role_word(lfg_role_of(ctx.role))
    ));
    BtResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{LfgBoard, LfgWanted, MeetingStone, MockEvent, MockWorld};

    const BOT: u64 = 1;

    fn deadmines() -> MeetingStone {
        MeetingStone {
            area_id: 1581,
            min_level: 17,
            max_level: 26,
            name: "The Deadmines".to_owned(),
            map_id: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            spawned: true,
        }
    }

    fn wanting_deadmines() -> LfgBoard {
        LfgBoard {
            wanted: [
                vec![LfgWanted {
                    area_id: 1581,
                    grave_map_id: 0,
                }],
                Vec::new(),
            ],
            ..LfgBoard::default()
        }
    }

    fn run(world: MockWorld, level: u8) -> (Vec<MockEvent>, Option<(u32, u64)>) {
        let mut owned = TestCtxOwned::new();
        owned.interface = world;
        owned.snap.self_.level = level;
        owned.snap.self_.is_alive = true;
        owned.snap.self_.class_id = shared::lfg_roles::CLASS_MAGE;
        let tree =
            (behaviour::<MockWorld>().build)(&Kit::new(PlayerClass::Mage, PlayerSpec::MageFrost))
                .into_bt();
        let mut ctx = owned.ctx();
        let _ = tree.tick(&mut ctx);
        let queued = ctx.blackboard.group_finder.queued;
        (owned.interface.events(), queued)
    }

    fn bot_world() -> MockWorld {
        MockWorld::default()
            .with_bot_unit(BOT)
            .with_meeting_stones(vec![deadmines()])
            .with_lfg_board(wanting_deadmines())
    }

    #[test]
    fn a_free_bot_of_the_stones_band_queues_for_the_dungeon_a_human_waits_for() {
        let (events, queued) = run(bot_world(), 20);
        assert!(
            events.contains(&MockEvent::LfgJoin { area_id: 1581 }),
            "{events:?}"
        );
        assert_eq!(queued.map(|(area, _)| area), Some(1581));
    }

    #[test]
    fn a_bot_outside_every_wanted_stones_band_does_not_queue() {
        let (events, _) = run(bot_world(), 40);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, MockEvent::LfgJoin { .. })),
            "{events:?}"
        );
    }

    #[test]
    fn a_bot_the_board_already_lists_as_queued_does_not_queue_again() {
        let mut board = wanting_deadmines();
        board.queued.insert(
            shared::ObjectGuid::from_raw(BOT).counter(),
            playerbot_world::LfgQueued {
                area_id: 1581,
                time_in_lfg_ms: 0,
                grouped: false,
            },
        );
        let (events, _) = run(bot_world().with_lfg_board(board), 20);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, MockEvent::LfgJoin { .. }))
        );
    }
}
