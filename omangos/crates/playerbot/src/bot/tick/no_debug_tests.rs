//! A build WITHOUT the `bot-debug` feature (the production default) through the REAL per-bot
//! [`tick`]: the debug-information commands still answer — with a plain "not available" line, so a
//! player is not left wondering whether the bot is broken — and the bot keeps working.
//!
//! The capture itself is not tested here because it does not exist: the decision trace, the "why"
//! line, the arbiter log and the spatial lease live in modules (`engine::decision`, `bot::why`,
//! `bot::inspect`, `bot::inspect_spatial`) and fields (`TickContext::decisions` / `monitor_trace`,
//! `BotState::trace_enabled` / `why` / `inspect`) that are `#[cfg(feature = "bot-debug")]`, so any
//! ungated use is a compile error in this build. `cargo nextest run --workspace` compiles this
//! build; the `--features bot-debug` run in the gate compiles the other one (`trace_tests`).

use playerbot_world::{MockEvent, MockWorld};

use super::movement_tests::{MASTER, STEP_MS, at, bot, grouped_with_master};
use super::tick;
use crate::bot::state::{BotState, PlayerClass, PlayerSpec};
use crate::commands::{BotCommand, ChatOrigin, DEBUG_UNAVAILABLE, PendingCommand, SecurityLevel};

/// Queue `command` from the master, tick once, and return what the bot whispered back.
fn ask(bot: &mut BotState<MockWorld>, command: BotCommand) -> String {
    bot.pending_commands
        .lock()
        .push_back(PendingCommand::external(
            MASTER,
            SecurityLevel::Talk,
            ChatOrigin::INTERNAL,
            command,
        ));
    bot.interface.tick(STEP_MS);
    bot.interface.clear_events();
    tick(bot, STEP_MS, false);
    bot.interface
        .events()
        .iter()
        .find_map(|e| match e {
            MockEvent::Whisper { target, msg } if *target == MASTER => Some(msg.clone()),
            _ => None,
        })
        .expect("the bot whispers an answer")
}

fn grouped_bot() -> Box<BotState<MockWorld>> {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(5.0, 0.0), 5.0);
    bot
}

/// `why` still parses and answers, saying the debug info is not in this build.
#[test]
fn the_why_whisper_says_debug_info_is_not_available() {
    assert!(matches!(
        crate::commands::parser::parse("why?"),
        Some(BotCommand::Why)
    ));
    let mut bot = grouped_bot();
    assert_eq!(ask(&mut bot, BotCommand::Why), DEBUG_UNAVAILABLE);
}

/// `debug bt` answers the same way instead of claiming no path was recorded.
#[test]
fn the_debug_bt_reply_says_debug_info_is_not_available() {
    let mut bot = grouped_bot();
    assert_eq!(
        ask(&mut bot, BotCommand::DebugBt),
        format!("BT: {DEBUG_UNAVAILABLE}")
    );
}
