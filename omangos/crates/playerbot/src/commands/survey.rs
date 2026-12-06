//! `survey`, `find <object>` and `get <object>` — the loot-object chat commands. `survey` lists the
//! nearest lootable object of each kind as `found` links; `find` sends the bot to wait beside one;
//! `get` sends it to loot one and come back (the `fetch` strategy).
//!
//! An object is named by the `found` link `survey` printed (shift-click it into chat) or by a part
//! of its name.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/LootStrategyAction.cpp
//! `SurveyAction::Execute`, `FindObjectAction::Execute`, `GetObjectAction::Execute`.

use super::{PendingCommand, reply};
use crate::bot::settings::{BehaviorMode, BotStateKind, FetchOrder, StrategyFlags};
use crate::bot::state::BotState;
use playerbot_world::World;

/// The longest `survey` line before the rest is summarised. upstream: the 220-character cut.
const SURVEY_LINE_MAX: usize = 220;
/// How far beside the object `find` parks the bot.
const FIND_OFFSET: f32 = 2.0;

/// The objects in sight the bot could loot, nearest first.
fn collectables<W: World + 'static>(bot: &BotState<W>) -> Vec<(u64, u32, String, f32)> {
    bot.interface
        .bot_collectables_near(crate::config::get().sight_distance)
}

/// A clickable `found` link for an object. upstream: `ChatHelper::formatGameobject`.
fn found_link(handle: u64, entry: u32, name: &str) -> String {
    format!("|cFFFFFF00|Hfound:{handle}:{entry}:|h[{name}]|h|r")
}

/// Handle `survey`.
pub(crate) fn survey<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand) {
    let mut seen = std::collections::HashSet::new();
    let nearest: Vec<String> = collectables(bot)
        .into_iter()
        .filter(|(_, entry, ..)| seen.insert(*entry))
        .map(|(handle, entry, name, _)| found_link(handle, entry, &name))
        .collect();
    if nearest.is_empty() {
        reply(bot, pc, "I see nothing to collect around here.");
        return;
    }
    let mut line = String::new();
    let mut shown = 0;
    for link in &nearest {
        let sep = if line.is_empty() { "" } else { ", " };
        if !line.is_empty() && line.len() + sep.len() + link.len() > SURVEY_LINE_MAX {
            break;
        }
        line.push_str(sep);
        line.push_str(link);
        shown += 1;
    }
    let more = nearest.len().saturating_sub(shown);
    if more > 0 {
        line.push_str(" +");
        line.push_str(&more.to_string());
        line.push_str(" more");
    }
    reply(bot, pc, &line);
}

/// The object `text` names among those the bot could loot: a `found` link's handle, else the
/// nearest whose name contains `text`.
fn named_object<W: World + 'static>(bot: &BotState<W>, text: &str) -> Option<(u64, String)> {
    let found = collectables(bot);
    if let Some(handle) = found_link_handle(text) {
        return found
            .into_iter()
            .find(|(candidate, ..)| *candidate == handle)
            .map(|(handle, _, name, _)| (handle, name));
    }
    let wanted = text.trim().to_ascii_lowercase();
    if wanted.is_empty() {
        return None;
    }
    found
        .into_iter()
        .find(|(_, _, name, _)| name.to_ascii_lowercase().contains(&wanted))
        .map(|(handle, _, name, _)| (handle, name))
}

/// The handle in a `|Hfound:<handle>:<entry>:` link. upstream: `ChatHelper::parseGameobjects`.
fn found_link_handle(text: &str) -> Option<u64> {
    let (_, after) = text.split_once("Hfound:")?;
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Handle `find <object>`: go beside it and wait there (guard mode on the spot).
pub(crate) fn find<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand, text: &str) {
    let Some((object, name)) = named_object(bot, text) else {
        reply(bot, pc, "I see nothing like that to collect around here.");
        return;
    };
    let pos = bot.interface.gameobject_position(object);
    let me = bot.interface.unit_position(bot.handle);
    let (dx, dy) = (me.x - pos.x, me.y - pos.y);
    let len = dx.hypot(dy);
    let (x, y) = if len > 0.001 {
        (
            pos.x + dx / len * FIND_OFFSET,
            pos.y + dy / len * FIND_OFFSET,
        )
    } else {
        (pos.x, pos.y)
    };
    bot.interface.move_to(x, y, pos.z);
    bot.settings.guard_position = Some((x, y, pos.z));
    super::set_behavior_mode(&mut bot.settings, BehaviorMode::Guard);
    reply(
        bot,
        pc,
        &format!("Going to {name}, I'll wait there. Say 'follow' to call me back."),
    );
}

/// Handle `get <object>`: fetch it (the `fetch` strategy walks there, loots it and comes back).
pub(crate) fn get<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand, text: &str) {
    let Some((object, name)) = named_object(bot, text) else {
        reply(bot, pc, "I see nothing like that to collect around here.");
        return;
    };
    bot.settings.fetch = Some(FetchOrder {
        object,
        name: name.clone(),
        requester: pc.sender.unwrap_or(0),
        started_ms: bot.server_time_ms,
    });
    bot.settings
        .strategies
        .get_mut(BotStateKind::NonCombat)
        .insert(StrategyFlags::FETCH);
    bot.blackboard
        .clear(crate::engine::blackboard::Key::FetchOutcome);
    bot.blackboard
        .clear(crate::engine::blackboard::Key::FetchTries);
    reply(bot, pc, &format!("Getting {name}, be right back"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_found_link_names_its_object() {
        let link = found_link(123_456, 1731, "Copper Vein");
        assert_eq!(found_link_handle(&link), Some(123_456));
        assert_eq!(found_link_handle("copper"), None);
    }
}
