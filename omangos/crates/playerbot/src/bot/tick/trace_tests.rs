//! The decision trace, the movement arbiter's decision log and the "why" line through the REAL
//! per-bot [`tick`] (design D32): a traced tick records every node it visits with its result and
//! stated reason, marks the winning path, and logs which movement request won and why the others
//! were dropped; an untraced tick records nothing; the `why` whisper answers with the line.

#![expect(
    clippy::indexing_slicing,
    reason = "assertions index logs of a known length"
)]

use playerbot_world::{MockEvent, MoveClass, World as _};

use super::movement_tests::{MASTER, STEP_MS, at, bot, grouped_with_master};
use super::tick;
use crate::bot::state::{BotState, BotTrees, PlayerClass, PlayerSpec};
use crate::commands::{BotCommand, ChatOrigin, PendingCommand, SecurityLevel};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::MockWorld;

type Bot = Box<BotState<MockWorld>>;

/// A movement-class subtree that asks to follow the master, then fails.
fn follow_then_fail(ctx: &mut TickContext<'_, MockWorld>) -> BtResult {
    ctx.interface.follow(MASTER, 2.0, 0.0);
    BtResult::Failure
}

/// A coordinator-style gate that is shut, and says why.
fn shut_gate(ctx: &mut TickContext<'_, MockWorld>) -> BtResult {
    ctx.fail_why(format_args!("threat gate shut on 0x{:X}", 0x42))
}

/// The action that wins: walks somewhere and says so.
fn walk(ctx: &mut TickContext<'_, MockWorld>) -> BtResult {
    ctx.interface.move_to(10.0, 0.0, 0.0);
    ctx.why("walking to the spot");
    BtResult::Running
}

const fn leaf(
    label: &'static str,
    handler: fn(&mut TickContext<'_, MockWorld>) -> BtResult,
) -> Bt<MockWorld> {
    Bt::Custom(BehaviorLeaf {
        label,
        handler,
        display_text: None,
    })
}

/// A grouped bot whose World tree is
/// `Sel[ MoveClass(Follow, follow_then_fail), shut_gate, Seq[ Noop, walk ] ]`.
fn traced_bot(traced: bool) -> Bot {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(5.0, 0.0), 5.0);
    bot.trees = BotTrees {
        combat: Bt::Noop,
        world: Bt::Sel(vec![
            Bt::move_class(
                MoveClass::Follow,
                leaf("follow_then_fail", follow_then_fail),
            ),
            leaf("shut_gate", shut_gate),
            Bt::Seq(vec![Bt::Noop, leaf("walk", walk)]),
        ]),
        dead: Bt::Noop,
        maintenance: Bt::Noop,
    };
    bot.trace_enabled = traced;
    bot
}

fn step(bot: &mut Bot) -> Vec<MockEvent> {
    bot.interface.tick(STEP_MS);
    bot.interface.clear_events();
    tick(bot, STEP_MS, false);
    bot.interface.events()
}

/// The traced tick's summary names the winning leaf and the first gate that refused with a reason.
#[test]
fn a_traced_tick_names_the_winner_and_the_refused_gate() {
    let mut bot = traced_bot(true);
    let _ = step(&mut bot);
    let traced = bot
        .why
        .traced
        .clone()
        .expect("a traced tick records a decision");
    let (winner, reason) = traced.winner.expect("the walk won");
    assert_eq!(winner, "walk");
    assert_eq!(reason.as_deref(), Some("walking to the spot"));
    assert_eq!(
        traced.refusal,
        Some((
            "shut_gate".to_string(),
            "threat gate shut on 0x42".to_string()
        ))
    );
}

/// Untraced, the tick records no decision and no arbiter log — and still moves the bot the same.
#[test]
fn an_untraced_tick_records_nothing() {
    let mut traced = traced_bot(true);
    let mut plain = traced_bot(false);
    let traced_events = step(&mut traced);
    let plain_events = step(&mut plain);
    assert!(plain.why.traced.is_none());
    assert_eq!(
        traced_events, plain_events,
        "tracing must not change what the bot does"
    );
    assert!(plain.inspect.decisions.is_none());
    assert!(plain.inspect.arbiter_log.is_empty());
}

/// The full node list: every visited node with its depth, result, reason and path flag, the
/// policy's root first and each tree as a root.
#[test]
fn the_trace_records_every_visited_node_with_its_result_and_reason() {
    use BtResult::{Failure, Running, Success};
    /// One node: depth, label, result, reason, on the winning path.
    type Row<'a> = (u16, &'a str, Option<BtResult>, Option<&'a str>, bool);
    let mut bot = traced_bot(true);
    let _ = step(&mut bot);
    let (_, trace) = bot.inspect.decisions.as_ref().expect("trace stored");
    let rows: Vec<Row<'_>> = trace
        .nodes()
        .iter()
        .map(|n| {
            (
                n.depth,
                n.label.as_str(),
                n.result,
                n.reason.as_deref(),
                n.on_path,
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                0,
                "Engagement policy",
                Some(Failure),
                Some("no focus: master not in combat"),
                false
            ),
            (0, "World tree", Some(Running), None, true),
            (1, "Sel[3]", Some(Running), None, true),
            (2, "MoveClass(Follow)", Some(Failure), None, false),
            (3, "follow_then_fail", Some(Failure), None, false),
            (
                2,
                "shut_gate",
                Some(Failure),
                Some("threat gate shut on 0x42"),
                false
            ),
            (2, "Seq[2]", Some(Running), None, true),
            (3, "Noop", Some(Success), None, true),
            (3, "walk", Some(Running), Some("walking to the spot"), true),
            (0, "Maintenance tree", Some(Success), None, true),
            (1, "Noop", Some(Success), None, true),
        ]
    );
}

/// The arbiter log of the traced tick: the follow (Follow class) won over the later walk (Idle
/// class), and each row names the node that asked.
#[test]
fn the_arbiter_log_records_the_winner_and_the_outranked_request() {
    use playerbot_world::{ArbiterOutcome, MoveGoal};
    let mut bot = traced_bot(true);
    let events = step(&mut bot);
    let log = &bot.inspect.arbiter_log;
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(log[0].source, "follow_then_fail");
    assert_eq!(log[0].request.class, MoveClass::Follow);
    assert!(matches!(
        log[0].request.goal,
        MoveGoal::Follow { target: MASTER, .. }
    ));
    assert_eq!(log[0].outcome, ArbiterOutcome::Applied);
    assert_eq!(log[1].source, "walk");
    assert_eq!(
        log[1].outcome,
        ArbiterOutcome::Outranked {
            by: MoveClass::Follow
        }
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, MockEvent::Follow { target: MASTER, .. })),
        "the follow was the one applied: {events:?}"
    );

    // The snapshot carries both, with the winner flagged.
    let view = crate::bot::inspect::snapshot(&bot, world_core::inspect::BotSections::BT_TRACE)
        .bt_trace
        .expect("section requested");
    assert!(view.traced_at_ms > 0);
    assert_eq!(view.arbiter.len(), 2);
    assert!(view.arbiter[0].won && !view.arbiter[1].won);
    assert_eq!(view.arbiter[1].outcome, "outranked");
    assert_eq!(view.arbiter[1].detail, "by Follow");
    let walk = view
        .decisions
        .iter()
        .find(|n| n.label == "walk")
        .expect("walk node");
    assert!(walk.on_path);
    assert_eq!(walk.reason, "walking to the spot");
}

/// The `why` whisper answers the commander with the bot's line.
#[test]
fn the_why_command_whispers_the_why_line() {
    let mut bot = traced_bot(false);
    bot.pending_commands
        .lock()
        .push_back(PendingCommand::external(
            MASTER,
            SecurityLevel::Talk,
            ChatOrigin::INTERNAL,
            BotCommand::Why,
        ));
    let events = step(&mut bot);
    let reply = events
        .iter()
        .find_map(|e| match e {
            MockEvent::Whisper { target, msg } if *target == MASTER => Some(msg.clone()),
            _ => None,
        })
        .expect("a whispered reply");
    assert!(
        reply.starts_with("Following 0x3E7 (5y)"),
        "unexpected why line: {reply:?}"
    );
}

/// The `why` keyword parses to the command, with or without the question mark.
#[test]
fn why_parses() {
    assert!(matches!(
        crate::commands::parser::parse("why"),
        Some(BotCommand::Why)
    ));
    assert!(matches!(
        crate::commands::parser::parse("why?"),
        Some(BotCommand::Why)
    ));
}

/// The inspection summary row carries the why line once the bot has ticked.
#[test]
fn the_summary_carries_the_why_line() {
    let mut bot = traced_bot(false);
    assert_eq!(crate::bot::inspect::summary(&bot, 0, 0).why, "");
    let _ = step(&mut bot);
    let why = crate::bot::inspect::summary(&bot, 0, 0).why;
    assert!(why.starts_with("Following 0x3E7 (5y)"), "{why:?}");
}

/// With the real registry-assembled trees (design D31), each behaviour the tick visits is its own
/// decision-trace entry labelled with its registry name, and the winning behaviour is named.
#[test]
fn a_traced_tick_through_the_real_trees_names_each_behaviour() {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(30.0, 0.0), 30.0);
    bot.trace_enabled = true;
    let _ = step(&mut bot);
    let (_, trace) = bot.inspect.decisions.as_ref().expect("trace stored");
    let names: std::collections::HashSet<&str> = crate::behaviours::registry::<MockWorld>()
        .iter()
        .map(|b| b.name)
        .collect();
    let visited: Vec<&str> = trace
        .nodes()
        .iter()
        .filter(|n| n.behaviour)
        .map(|n| n.label.as_str())
        .collect();
    assert!(
        visited.contains(&"on_taxi"),
        "the World tree's first behaviour: {visited:?}"
    );
    assert!(
        visited.iter().all(|label| names.contains(label)),
        "every behaviour entry is a registry name: {visited:?}"
    );
    let winning = trace.winning_behaviour().expect("a behaviour won the tick");
    assert_eq!(winning.label, "follow_out_of_free_move_range");
}
