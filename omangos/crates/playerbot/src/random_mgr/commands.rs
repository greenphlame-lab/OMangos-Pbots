//! Console / chat command surface for the random-playerbot manager.
//!
//! Ported from the C++ `HandlePlayerbotConsoleCommand` dispatch table
//! plus the pair-wise per-command handlers (`HandleConsoleReset`,
//! `HandleRandomizeFirst`, …). The Rust version splits the two
//! sub-tables into [`ConsoleCommand`] (manager-scoped) and
//! [`BotCommand`] (per-bot-scoped) and surfaces a [`CommandOutput`]
//! that the FFI layer hands back to the C++ handler to be written into
//! the chat log / RA session.
//!
//! The parser itself is intentionally loose — it matches the legacy
//! C++ `cmd.find(prefix) != 0` behaviour, so command names with
//! trailing arguments are tolerated the same way the old code tolerated
//! them.

use playerbot_world::{AhbotStore, RandomMgrWorld};

use super::ahbot::{AhbotItem, categories, pricing};
use super::events::EventCache;
use super::state::RandomMgrState;
use super::stats::print_stats;

/// Manager-scoped console command. Matches the outer `handlers` map in
/// `RandomPlayerbotMgr::HandlePlayerbotConsoleCommand`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConsoleCommand {
    /// `help` / `help commands` / `help <subcommand>`.
    Help,
    /// `reset` — wipe events and in-memory state.
    Reset,
    /// `stats <guid>` — print bot population stats.
    Stats,
    /// `update` — force an `UpdateAIInternal(0)` pass.
    Update,
    /// `pid p i d` — re-tune the PID controller.
    Pid,
    /// `diff` / `diff p e` — show or set the PID diff setpoints.
    Diff,
    /// `clean map` — unload & reload every map (C++-only side effect,
    /// Rust just emits the acknowledgement).
    CleanMap,
    /// `login debug` — toggle the login worker's debug flag.
    LoginDebug,
    /// `ahbot <stats|update|expire|<itemId>>` — drive the server-side AuctionHouseBot. The
    /// subcommand travels in the args tail. upstream: `AhBot::HandleCommand`.
    Ahbot,
}

/// Per-bot console command. Matches the inner `playerHandlers` map in
/// `HandlePlayerbotConsoleCommand`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BotCommand {
    /// `init <name>` — `RandomizeFirst`.
    Init,
    /// `upgrade <name>` — `UpdateGearSpells`.
    Upgrade,
    /// `refresh <name>` — `Refresh`.
    Refresh,
    /// `teleport <name>` — `RandomTeleportForLevel`.
    Teleport,
    /// `rpg <name>` — `RandomTeleportForRpg`.
    Rpg,
    /// `revive <name>` — `Revive`.
    Revive,
    /// `grind <name>` — `RandomTeleport`.
    Grind,
    /// `change_strategy <name>` — `ChangeStrategy`.
    ChangeStrategy,
    /// `remove <name>` — `Remove`.
    Remove,
}

/// Parsed command.
#[derive(Clone, Debug, PartialEq)]
pub enum ParsedCommand {
    /// A console command with the raw argument tail (empty string when
    /// no args were supplied).
    Console { cmd: ConsoleCommand, args: String },
    /// A per-bot command. `name_prefix` is the bot name prefix the C++
    /// code uses (`%` means "all bots").
    Bot {
        cmd: BotCommand,
        name_prefix: String,
        params: String,
    },
    /// The input did not match any known command.
    Unknown,
}

/// Output the FFI layer drains after a command runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandOutput {
    /// Lines to write back to the caller (chat handler / CLI).
    pub messages: Vec<String>,
}

impl CommandOutput {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push<S: Into<String>>(&mut self, msg: S) {
        self.messages.push(msg.into());
    }
}

/// Parse a raw command string. Matches the C++ dispatch logic:
///
/// 1. Try every console prefix (`help`, `reset`, `stats`, `update`,
///    `pid `, `diff`, `clean map`, `login debug`). Order matters because
///    `HandlePlayerbotConsoleCommand` walks the map in insertion order
///    and returns on the first match.
/// 2. Try every per-bot prefix (`init`, `upgrade`, `refresh`, `teleport`,
///    `rpg`, `revive`, `grind`, `change_strategy`, `remove`).
/// 3. Fall through to [`ParsedCommand::Unknown`].
#[must_use]
pub fn parse(input: &str) -> ParsedCommand {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return ParsedCommand::Console {
            cmd: ConsoleCommand::Help,
            args: String::new(),
        };
    }

    // Check two-word prefixes first so `login debug` doesn't get
    // swallowed by `login`.
    let two_word: &[(&str, ConsoleCommand)] = &[
        ("clean map", ConsoleCommand::CleanMap),
        ("login debug", ConsoleCommand::LoginDebug),
    ];
    for (prefix, cmd) in two_word {
        if let Some(rest) = match_prefix(trimmed, prefix) {
            return ParsedCommand::Console {
                cmd: *cmd,
                args: rest.to_string(),
            };
        }
    }

    let console: &[(&str, ConsoleCommand)] = &[
        ("help", ConsoleCommand::Help),
        ("reset", ConsoleCommand::Reset),
        ("stats", ConsoleCommand::Stats),
        ("update", ConsoleCommand::Update),
        ("pid", ConsoleCommand::Pid),
        ("diff", ConsoleCommand::Diff),
        ("ahbot", ConsoleCommand::Ahbot),
    ];
    for (prefix, cmd) in console {
        if let Some(rest) = match_prefix(trimmed, prefix) {
            return ParsedCommand::Console {
                cmd: *cmd,
                args: rest.to_string(),
            };
        }
    }

    let bot: &[(&str, BotCommand)] = &[
        ("init", BotCommand::Init),
        ("upgrade", BotCommand::Upgrade),
        ("refresh", BotCommand::Refresh),
        ("teleport", BotCommand::Teleport),
        ("rpg", BotCommand::Rpg),
        ("revive", BotCommand::Revive),
        ("grind", BotCommand::Grind),
        ("change_strategy", BotCommand::ChangeStrategy),
        ("remove", BotCommand::Remove),
    ];
    for (prefix, cmd) in bot {
        if let Some(rest) = match_prefix(trimmed, prefix) {
            let (name, params) = split_name_params(rest);
            return ParsedCommand::Bot {
                cmd: *cmd,
                name_prefix: name,
                params,
            };
        }
    }

    ParsedCommand::Unknown
}

/// Extract the caller-supplied epoch-seconds value from the stats
/// command args tail, or return `0` when none was supplied. The C++
/// version read this from `time(nullptr)` on the main thread — the
/// Rust FFI layer passes it in via the args tail so the cache-hit
/// paths in `print_stats` use a consistent "now" value.
fn now_epoch_s_from_args(args: &str) -> u32 {
    args.split_ascii_whitespace()
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0)
}

/// Match `prefix` against the front of `input`, accepting either exact
/// equality or a prefix followed by a space. Returns the remaining
/// slice (possibly empty) on success.
fn match_prefix<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    if input == prefix {
        return Some("");
    }
    let with_space = format!("{prefix} ");
    if let Some(rest) = input.strip_prefix(&with_space) {
        return Some(rest);
    }
    None
}

/// Split `rest` into `(name, params)` the same way the C++ code does:
/// the first whitespace-separated token is the name, everything after
/// is the parameter tail. An empty `rest` produces `("%", "")`.
fn split_name_params(rest: &str) -> (String, String) {
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return ("%".into(), String::new());
    }
    match trimmed.split_once(' ') {
        Some((name, params)) => (name.into(), params.trim().into()),
        None => (trimmed.into(), String::new()),
    }
}

/// Returns the help table — mirrors `RandomPlayerbotMgr::GetCommandTexts`.
#[must_use]
pub fn help_table() -> &'static [(&'static str, &'static str)] {
    &[
        ("init", "Randomize the first available bot.\nUsage: init"),
        (
            "upgrade",
            "Update gear and spells for all random bots.\nUsage: upgrade",
        ),
        (
            "refresh",
            "Log out and log in all random bots to refresh their status.\nUsage: refresh",
        ),
        (
            "teleport",
            "Teleport all random bots to a location suitable for their level.\nUsage: teleport",
        ),
        (
            "rpg",
            "Teleport all random bots to a location for RPG activities.\nUsage: rpg",
        ),
        ("revive", "Revive all dead random bots.\nUsage: revive"),
        (
            "grind",
            "Teleport all random bots to a grinding location.\nUsage: grind",
        ),
        (
            "change_strategy",
            "Change the AI strategy for random bots.\nUsage: change_strategy <botname> <strategy>",
        ),
        (
            "remove",
            "Remove a random bot from the server.\nUsage: remove <botname>",
        ),
        (
            "reset",
            "Reset all random bots and clear event cache.\nUsage: reset",
        ),
        (
            "diff",
            "Show server performance metrics.\nUsage: diff [player_diff] [empty_diff]",
        ),
        ("stats", "Print bot statistics.\nUsage: stats"),
        ("update", "Trigger immediate bot AI update.\nUsage: update"),
        ("pid", "Adjust PID controller values.\nUsage: pid p i d"),
        (
            "clean map",
            "Unload and reload map files.\nUsage: clean map",
        ),
        (
            "login debug",
            "Toggle login debug mode.\nUsage: login debug",
        ),
        (
            "ahbot",
            "Manage the server-side AuctionHouseBot.\n\
             Usage: ahbot stats | update | expire | <itemId>",
        ),
        ("help", "Show help for commands.\nUsage: help [command]"),
    ]
}

/// Handle a parsed console command against the provided state / world.
///
/// This is the Rust equivalent of the `HandleConsole*` C++ helpers,
/// folded into a single dispatch function. Side effects that touch
/// global C++ state (the `update` force-tick, the login worker debug
/// flag, the map reload) are delegated back to the caller via the
/// output messages — the FFI layer reads the messages and performs
/// the matching side effect on the main thread.
///
/// `now_epoch_s` is the wall-clock the caller observed (Unix seconds). It is used by the `ahbot`
/// subcommands (`expire` stamps the auction expiry, `<itemId>` samples demand at that instant); the
/// other commands ignore it.
pub fn run_console_command(
    cmd: ConsoleCommand,
    args: &str,
    state: &mut RandomMgrState,
    world: &dyn RandomMgrWorld,
    now_epoch_s: u32,
) -> CommandOutput {
    let mut out = CommandOutput::new();
    match cmd {
        ConsoleCommand::Help => {
            let trimmed = args.trim();
            if trimmed.is_empty() {
                out.push("Type 'help commands' for all available commands.");
                out.push("Type 'help <command>' for more information on a specific command.");
                return out;
            }
            if trimmed == "commands" {
                let mut joined = String::from("Commands: ");
                let parts: Vec<&str> = help_table().iter().map(|(n, _)| *n).collect();
                joined.push_str(&parts.join(", "));
                out.push(joined);
                return out;
            }
            if let Some((_, text)) = help_table().iter().find(|(n, _)| *n == trimmed) {
                out.push(*text);
            }
        }
        ConsoleCommand::Reset => {
            world.delete_all_events();
            state.reset_in_memory();
            out.push("Random bots were reset for all players. Please restart the Server.");
        }
        ConsoleCommand::Stats => {
            // Pull a fresh per-bot snapshot from the world and fold it
            // through `stats::print_stats`. The C++ counterpart also
            // echoed a requester-only line ahead of the histogram — we
            // leave that to the FFI layer because it owns the session
            // handle.
            let rows = world.query_bot_stats();
            let now = now_epoch_s_from_args(args);
            let max_level = world.world_max_level();
            let stats_out = print_stats(&rows, &mut state.events, world, now, max_level);
            out.messages.extend(stats_out.messages);
        }
        ConsoleCommand::Update => {
            // The worker thread picks this up via a `Tick` request —
            // the FFI layer inspects the output and triggers it.
            out.push("Playerbot update triggered.");
        }
        ConsoleCommand::Pid => {
            let parts: Vec<&str> = args.split_ascii_whitespace().collect();
            let p = parts
                .first()
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            let i = parts
                .get(1)
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            let d = parts
                .get(2)
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            state.pid.adjust(p, i, d);
            out.push(format!("Pid set to p:{p:.6} i:{i:.6} d:{d:.6}"));
        }
        ConsoleCommand::Diff => {
            let trimmed = args.trim();
            if trimmed.is_empty() {
                let sample = world.world_diff_sample();
                let db = world.database_delay_ms("CharacterDatabase");
                let bots_online = world.owned_bot_guids().len();
                out.push(format!(
                    "Avg diff: {}\nMax diff: {}\nchar db ping: {}\nBots online: {}",
                    sample.average_diff_ms, sample.max_diff_ms, db, bots_online,
                ));
            } else if trimmed.contains(' ') {
                // `diff <player> <empty>` — these values live on the
                // global BotConfig which Rust owns. The FFI layer
                // reads them back via `playerbot_config_*` entries;
                // here we just echo the new values the caller should
                // install.
                let parts: Vec<&str> = trimmed.split_ascii_whitespace().collect();
                let player = parts
                    .first()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(100);
                let empty = parts
                    .get(1)
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(player);
                out.push(format!("Diff set to {player} (player), {empty} (empty)"));
            }
        }
        ConsoleCommand::CleanMap => {
            out.push("Map cleaning initiated.");
        }
        ConsoleCommand::LoginDebug => {
            out.push("Login debug toggled.");
        }
        ConsoleCommand::Ahbot => {
            return run_ahbot_command(args.trim(), now_epoch_s, state, world);
        }
    }
    out
}

/// Handle the `ahbot {stats,update,expire,<itemId>}` subcommands. upstream: `AhBot::HandleCommand`.
///
/// The reads (`stats`, `<itemId>`) and the `expire` write go through the [`RandomMgrWorld`] /
/// [`AhbotStore`] seam; `update` arms the AHbot cadence so the next manager pass runs a full AHbot
/// tick. When no market-memory store is wired the AHbot is effectively off, so the whole verb is a
/// no-op with an explanatory message (mirrors the C++ `if (!sAhBotConfig.enabled) return;`).
fn run_ahbot_command(
    sub: &str,
    now_epoch_s: u32,
    state: &mut RandomMgrState,
    world: &dyn RandomMgrWorld,
) -> CommandOutput {
    let mut out = CommandOutput::new();
    let Some(store) = world.ahbot_store() else {
        out.push("AHbot is not enabled on this server.");
        return out;
    };
    match sub {
        "" => {
            out.push("ahbot stats - show AHbot auction counts per house");
            out.push("ahbot update - run an AHbot pass now");
            out.push("ahbot expire - expire all AHbot auctions");
            out.push("ahbot <itemId> - show the computed sell/buy/market price");
        }
        "stats" => ahbot_stats(world, &mut out),
        "update" => {
            // Arm the cadence so the next manager tick runs a full AHbot pass at once. A non-zero
            // timer bypasses `ahbot::tick`'s seed-then-fire branch (which only triggers on `== 0`),
            // and `1` is far enough in the past that `now >= ahbot_check + interval` holds for any
            // sane interval. upstream: `activateAhbotThread` (wake the AHbot thread to run a pass).
            state.timers.ahbot_check = 1;
            out.push("AHbot update scheduled; the next manager pass will run it.");
        }
        "expire" => {
            let count = world.expire_ahbot_auctions(i64::from(now_epoch_s));
            store.expire_history();
            out.push(format!(
                "Expired {count} AHbot auction(s); cleared category multipliers and aged history back a day."
            ));
        }
        other => match other.parse::<u32>() {
            Ok(item_id) if item_id != 0 => {
                ahbot_item_price(item_id, now_epoch_s, world, store, &mut out);
            }
            _ => out.push("Unknown ahbot subcommand. Try: stats, update, expire, <itemId>."),
        },
    }
    out
}

/// `ahbot stats`: count the live auctions owned by the AHbot system characters, grouped by house.
///
/// upstream `PrintStats` reports every auction in each house; the AHbot-meaningful figure is the
/// bot-owned count, so this narrows to owners in the [`RandomMgrWorld::ahbot_owner_guids`] pool.
fn ahbot_stats(world: &dyn RandomMgrWorld, out: &mut CommandOutput) {
    const HOUSE_NAMES: [&str; 3] = ["Alliance", "Horde", "Neutral"];
    let owners: std::collections::HashSet<u32> = world.ahbot_owner_guids().into_iter().collect();
    let mut counts = [0u32; 3];
    for row in world.query_auction_listings() {
        if owners.contains(&row.owner)
            && let Some(slot) = counts.get_mut(usize::from(row.house))
        {
            *slot += 1;
        }
    }
    out.push("AHbot auctions per house:");
    for (house, name) in HOUSE_NAMES.iter().enumerate() {
        let n = counts.get(house).copied().unwrap_or(0);
        out.push(format!("  house {house} ({name}): {n}"));
    }
}

/// `ahbot <itemId>`: print the computed sell/buy/market price of an item per house and category.
///
/// Read-only — reuses the same [`pricing`] + [`AhbotStore`] the sell/buy phases use. Needs the item
/// pool installed (the host loads it once content is up); off-tick / in tests it reports the item as
/// unavailable rather than guessing. upstream: the `itemId` branch of `AhBot::HandleCommand`.
fn ahbot_item_price(
    item_id: u32,
    now_epoch_s: u32,
    world: &dyn RandomMgrWorld,
    store: &dyn AhbotStore,
    out: &mut CommandOutput,
) {
    use crate::itempool::equip_filter::item_class;
    use crate::itempool::host as itempool;

    let Some(proto) = itempool::prototype(item_id) else {
        out.push(format!(
            "No item template {item_id} (or the item pool is not loaded yet)."
        ));
        return;
    };
    let cells = categories::cells_for(&proto, &itempool::HostSkillMembership);
    if cells.is_empty() {
        out.push(format!(
            "{} (item {item_id}) is not in any AHbot category.",
            proto.name
        ));
        return;
    }

    let cfg = super::update_loop::TickConfig::from_bot_config(&crate::config::get()).ahbot;
    // The vendorless-price fallback level: quest items use the quest level, else max(item, req) —
    // matching `ahbot::build_available_bag`.
    let default_level = if proto.class_id == item_class::QUEST {
        world.ahbot_quest_item_level(item_id)
    } else {
        proto.item_level.max(proto.required_level)
    };
    let item = AhbotItem {
        class_id: proto.class_id,
        quality: proto.quality,
        item_level: proto.item_level,
        default_level,
        sell_price: proto.sell_price,
        buy_price: proto.buy_price,
        max_stack: proto.stackable.max(1),
        rarity: itempool::item_rarity(item_id),
    };
    let now = i64::from(now_epoch_s);
    let category_rows = store.load_category_rows();

    out.push(format!("{} (item {item_id}):", proto.name));
    for cell in cells {
        let display = cell.display_name();
        let supply = category_rows
            .iter()
            .find(|r| r.category == display)
            .map_or(1.0, |r| r.multiplier);
        out.push(format!("  {display}:"));
        for house in [0u8, 1, 2] {
            let sell = pricing::sell_price(
                &item,
                item_id,
                cell.demand_key(),
                house,
                now,
                supply,
                &cfg,
                store,
            );
            let buy =
                pricing::buy_price(&item, item_id, cell.demand_key(), house, now, &cfg, store);
            let market = store.market_price(item_id, house);
            out.push(format!(
                "    house {house}: sell {sell}, buy {buy}, market {market}"
            ));
        }
    }
}

/// Handle a parsed per-bot command.
///
/// `bots` is the guid list already filtered against `name_prefix` by
/// the caller (the FFI side walks the world's playerbot roster, applies
/// the prefix filter, and passes the matching guids here).
pub fn run_bot_command(
    cmd: BotCommand,
    bots: &[u32],
    params: &str,
    _events: &mut EventCache,
    world: &dyn RandomMgrWorld,
) -> CommandOutput {
    let _ = params; // change_strategy currently ignores its body — the strategy
    // set lives on the C++ side. We keep the field in case the
    // port folds that in later.

    let mut out = CommandOutput::new();
    if bots.is_empty() {
        out.push("No matching random bot.");
        return out;
    }
    for &bot in bots {
        // Upstream does not only guard the timer-driven relocation in `ProcessBot`; the funnel every
        // relocation reaches, `RandomTeleport(bot, locs, hearth, activeOnly)`, opens with
        // `if (bot->InBattleGround()) return;` (`:2395`) and `if (bot->InBattleGroundQueue())
        // return;` (`:2398`) — and `RandomTeleportForLevel` (`:2954`) and `RandomTeleport(bot)`
        // (`:2986`) repeat the first. So an operator's `.rndbot teleport|rpg|grind|change_strategy`
        // is refused for a bot in a match, or queued for one, exactly as the timer is. The refusal
        // is reported rather than silent (upstream returns its fixed message list either way, so
        // this only tells the operator more).
        //
        // upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp
        // `RandomPlayerbotMgr::RandomTeleport`
        if matches!(
            cmd,
            BotCommand::Teleport | BotCommand::Rpg | BotCommand::Grind | BotCommand::ChangeStrategy
        ) && (world.bot_in_battleground(bot) || world.bot_in_battleground_queue(bot))
        {
            out.push(format!(
                "bot #{bot} is in a battleground (or its queue) — not relocated"
            ));
            continue;
        }
        match cmd {
            BotCommand::Init => {
                world.dispatch_randomize_first(bot);
                out.push(format!("init applied to bot #{bot}"));
            }
            BotCommand::Upgrade => {
                world.dispatch_update_gear_spells(bot);
                out.push(format!("upgrade applied to bot #{bot}"));
            }
            BotCommand::Refresh => {
                world.dispatch_refresh(bot);
                out.push(format!("refresh applied to bot #{bot}"));
            }
            BotCommand::Teleport => {
                let ok = world.dispatch_random_teleport_for_level(bot, false);
                if ok {
                    out.push(format!("teleport applied to bot #{bot}"));
                } else {
                    out.push(format!("teleport had no cached location for bot #{bot}"));
                }
            }
            BotCommand::Rpg => {
                let ok = world.dispatch_random_teleport_for_rpg(bot, false);
                if ok {
                    out.push(format!("rpg applied to bot #{bot}"));
                } else {
                    out.push(format!("rpg had no cached location for bot #{bot}"));
                }
            }
            BotCommand::Revive => {
                world.dispatch_revive(bot);
                out.push(format!("revive applied to bot #{bot}"));
            }
            BotCommand::Grind => {
                world.dispatch_random_teleport(bot);
                out.push(format!("grind applied to bot #{bot}"));
            }
            BotCommand::ChangeStrategy => {
                // upstream `HandleChangeStrategy` → `ChangeStrategy(bot)`: relocate the bot to an
                // RPG/grind spot by the configured RPG chance (it does not alter AI strategies).
                let rpg_chance = crate::config::get().random_bot_rpg_chance;
                super::process::change_strategy_teleport(world, bot, rpg_chance, false);
                out.push(format!("change_strategy applied to bot #{bot}"));
            }
            BotCommand::Remove => {
                world.dispatch_remove(bot);
                out.push(format!("remove applied to bot #{bot}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::{MockRandomMgrEvent, MockRandomMgrWorld};

    #[test]
    fn parses_console_commands_with_and_without_args() {
        assert!(matches!(
            parse("help"),
            ParsedCommand::Console {
                cmd: ConsoleCommand::Help,
                ..
            }
        ));
        assert!(matches!(
            parse("help commands"),
            ParsedCommand::Console {
                cmd: ConsoleCommand::Help,
                ..
            }
        ));
        if let ParsedCommand::Console { cmd, args } = parse("pid 0.1 0.01 0.5") {
            assert_eq!(cmd, ConsoleCommand::Pid);
            assert_eq!(args, "0.1 0.01 0.5");
        } else {
            panic!("expected Pid");
        }
    }

    #[test]
    fn parses_two_word_commands_before_single_word_ones() {
        assert!(matches!(
            parse("clean map"),
            ParsedCommand::Console {
                cmd: ConsoleCommand::CleanMap,
                ..
            }
        ));
        assert!(matches!(
            parse("login debug"),
            ParsedCommand::Console {
                cmd: ConsoleCommand::LoginDebug,
                ..
            }
        ));
    }

    #[test]
    fn parses_bot_commands_with_name_and_params() {
        if let ParsedCommand::Bot {
            cmd,
            name_prefix,
            params,
        } = parse("change_strategy BobTheBot +tank")
        {
            assert_eq!(cmd, BotCommand::ChangeStrategy);
            assert_eq!(name_prefix, "BobTheBot");
            assert_eq!(params, "+tank");
        } else {
            panic!("expected Bot");
        }

        if let ParsedCommand::Bot {
            cmd,
            name_prefix,
            params,
        } = parse("remove Alice")
        {
            assert_eq!(cmd, BotCommand::Remove);
            assert_eq!(name_prefix, "Alice");
            assert_eq!(params, "");
        } else {
            panic!("expected Bot");
        }
    }

    #[test]
    fn parses_bot_command_with_no_name_to_wildcard() {
        if let ParsedCommand::Bot {
            cmd,
            name_prefix,
            params,
        } = parse("refresh")
        {
            assert_eq!(cmd, BotCommand::Refresh);
            assert_eq!(name_prefix, "%");
            assert_eq!(params, "");
        } else {
            panic!("expected Bot");
        }
    }

    #[test]
    fn empty_input_returns_help() {
        assert!(matches!(
            parse(""),
            ParsedCommand::Console {
                cmd: ConsoleCommand::Help,
                ..
            }
        ));
    }

    #[test]
    fn reset_wipes_state_and_emits_message() {
        let world = MockRandomMgrWorld::new();
        let mut state = RandomMgrState::new();
        state.players_level = 42;
        state.process_ticks = 10;

        let out = run_console_command(ConsoleCommand::Reset, "", &mut state, &world, 0);
        assert_eq!(out.messages.len(), 1);
        assert!(
            out.messages
                .first()
                .is_some_and(|m| m.contains("Random bots were reset"))
        );
        assert_eq!(state.players_level, 0);
        assert_eq!(state.process_ticks, 0);

        let ev = world.events();
        assert!(
            ev.iter()
                .any(|e| matches!(e, MockRandomMgrEvent::DeleteAllEvents))
        );
    }

    #[test]
    fn pid_adjusts_pid_controller_gains() {
        let world = MockRandomMgrWorld::new();
        let mut state = RandomMgrState::new();
        let _ = run_console_command(ConsoleCommand::Pid, "0.2 0.02 0.3", &mut state, &world, 0);
        // The pid controller uses the gains on the next calculate()
        // call — we assert by running a non-trivial calculate().
        let out = state.pid.calculate(100.0, 50.0);
        assert!(out.abs() > 0.0);
    }

    #[test]
    fn diff_empty_args_reports_world_state() {
        let world = MockRandomMgrWorld::new();
        world.set_world_diff_sample(playerbot_world::WorldDiffSample {
            current_diff_ms: 10.0,
            average_diff_ms: 20.0,
            max_diff_ms: 30.0,
        });
        let mut state = RandomMgrState::new();
        let out = run_console_command(ConsoleCommand::Diff, "", &mut state, &world, 0);
        assert_eq!(out.messages.len(), 1);
        let msg = out.messages.first().expect("expected a status message");
        assert!(msg.contains("Avg diff: 20"));
        assert!(msg.contains("Max diff: 30"));
    }

    #[test]
    fn help_commands_lists_every_command() {
        let world = MockRandomMgrWorld::new();
        let mut state = RandomMgrState::new();
        let out = run_console_command(ConsoleCommand::Help, "commands", &mut state, &world, 0);
        assert_eq!(out.messages.len(), 1);
        assert!(out.messages.first().is_some_and(|m| m.contains("init")));
        assert!(
            out.messages
                .first()
                .is_some_and(|m| m.contains("change_strategy"))
        );
        assert!(
            out.messages
                .first()
                .is_some_and(|m| m.contains("clean map"))
        );
    }

    #[test]
    fn bot_command_dispatches_for_each_guid() {
        let world = MockRandomMgrWorld::new();
        let mut events = EventCache::new();
        let out = run_bot_command(BotCommand::Refresh, &[7, 9], "", &mut events, &world);
        assert_eq!(out.messages.len(), 2);
        let ev = world.events();
        let refresh_count = ev
            .iter()
            .filter(|e| matches!(e, MockRandomMgrEvent::Refresh(_)))
            .count();
        assert_eq!(refresh_count, 2);
    }

    /// upstream: the relocation funnel `RandomPlayerbotMgr::RandomTeleport(Player*,
    /// std::vector<WorldLocation>&, bool, bool)` opens with `if (bot->InBattleGround()) return;`
    /// (`:2395`) and `if (bot->InBattleGroundQueue()) return;` (`:2398`), and
    /// `RandomTeleportForLevel` (`:2954`) / `RandomTeleport(Player*)` (`:2986`) repeat the first.
    /// Every `.rndbot` relocation reaches that funnel, so the operator-driven relocations are
    /// refused mid-match exactly like the timer-driven ones.
    #[test]
    fn no_rndbot_relocation_command_moves_a_bot_out_of_its_battleground() {
        for cmd in [
            BotCommand::Teleport,
            BotCommand::Rpg,
            BotCommand::Grind,
            BotCommand::ChangeStrategy,
        ] {
            for queued in [false, true] {
                let world = MockRandomMgrWorld::new();
                if queued {
                    world.set_in_battleground_queue(4);
                } else {
                    world.set_in_battleground(4);
                }
                let mut events = EventCache::new();
                let out = run_bot_command(cmd, &[4], "", &mut events, &world);
                let dispatched = world.events();
                assert!(
                    dispatched.is_empty(),
                    "{cmd:?} must not relocate a bot in a battleground (queued={queued}), got {dispatched:?}"
                );
                assert!(
                    out.messages.iter().any(|m| m.contains("battleground")),
                    "the operator must be told why {cmd:?} did nothing, got {:?}",
                    out.messages
                );
            }
        }
    }

    /// The refusal is narrow — the same commands still work on a bot outside a battleground.
    #[test]
    fn the_rndbot_battleground_refusal_does_not_block_an_ordinary_bot() {
        let world = MockRandomMgrWorld::new();
        let mut events = EventCache::new();
        let _ = run_bot_command(BotCommand::Teleport, &[4], "", &mut events, &world);
        assert!(
            world
                .events()
                .iter()
                .any(|e| matches!(e, MockRandomMgrEvent::RandomTeleportForLevel(4, _))),
            "a bot outside a battleground must still be relocated on command"
        );
    }

    #[test]
    fn bot_command_with_empty_list_reports_no_match() {
        let world = MockRandomMgrWorld::new();
        let mut events = EventCache::new();
        let out = run_bot_command(BotCommand::Init, &[], "", &mut events, &world);
        assert_eq!(out.messages.len(), 1);
        assert!(
            out.messages
                .first()
                .is_some_and(|m| m.contains("No matching"))
        );
    }

    #[test]
    fn stats_command_drains_snapshot_and_emits_histogram() {
        use playerbot_world::{BotStatsFlags, BotStatsSnapshotRow};
        let world = MockRandomMgrWorld::new();
        world.set_bot_stats(vec![
            BotStatsSnapshotRow {
                guid: 1,
                race: 1,
                class_id: 1,
                team: 0,
                level: 20,
                flags: BotStatsFlags::ACTIVE,
            },
            BotStatsSnapshotRow {
                guid: 2,
                race: 2,
                class_id: 5,
                team: 1,
                level: 20,
                flags: BotStatsFlags::ACTIVE,
            },
        ]);
        let mut state = RandomMgrState::new();
        let out = run_console_command(ConsoleCommand::Stats, "0", &mut state, &world, 0);
        // Header line + level bucket + race/class/role/status lines
        // should all be present. We only assert on the anchor lines.
        let joined = out.messages.join("\n");
        assert!(joined.contains("2 Random Bots online"));
        assert!(joined.contains("20..29: 1 alliance, 1 horde"));
        assert!(joined.contains("Active: 2"));
    }

    #[test]
    fn parses_ahbot_subcommands_including_numeric_tail() {
        for (input, want) in [
            ("ahbot", ""),
            ("ahbot stats", "stats"),
            ("ahbot expire", "expire"),
            ("ahbot 12345", "12345"),
        ] {
            if let ParsedCommand::Console { cmd, args } = parse(input) {
                assert_eq!(cmd, ConsoleCommand::Ahbot, "{input}");
                assert_eq!(args, want, "{input}");
            } else {
                panic!("expected an Ahbot console command for {input:?}");
            }
        }
    }

    #[test]
    fn ahbot_without_a_store_reports_disabled() {
        let world = MockRandomMgrWorld::new();
        let mut state = RandomMgrState::new();

        let out = run_console_command(ConsoleCommand::Ahbot, "stats", &mut state, &world, 1000);

        assert!(
            out.messages
                .first()
                .is_some_and(|m| m.contains("not enabled"))
        );
    }

    #[test]
    fn ahbot_stats_counts_only_bot_owned_auctions_per_house() {
        use std::sync::Arc;

        use playerbot_world::{AhListingRow, MockAhbotStore};

        // Arrange
        let store = Arc::new(MockAhbotStore::new());
        let world = MockRandomMgrWorld::new().with_ahbot_store(Arc::clone(&store));
        let sys = crate::random_mgr::ahbot::SYSTEM_CHARACTER_GUID;
        world.set_ahbot_owner_guids(vec![sys]);
        let listing = |id, house, owner| AhListingRow {
            id,
            house,
            item_entry: 1,
            item_count: 1,
            owner,
            start_bid: 1,
            current_bid: 0,
            buyout: 0,
            bidder: 0,
        };
        world.set_ahbot_listings(vec![
            listing(1, 0, sys),
            listing(2, 0, sys),
            listing(3, 1, sys),
            listing(4, 2, 999), // a real player's listing — must not be counted
        ]);
        let mut state = RandomMgrState::new();

        // Act
        let out = run_console_command(ConsoleCommand::Ahbot, "stats", &mut state, &world, 1000);

        // Assert
        let joined = out.messages.join("\n");
        assert!(joined.contains("house 0 (Alliance): 2"), "{joined}");
        assert!(joined.contains("house 1 (Horde): 1"), "{joined}");
        assert!(joined.contains("house 2 (Neutral): 0"), "{joined}");
    }

    #[test]
    fn ahbot_update_arms_the_cadence_timer() {
        use std::sync::Arc;

        use playerbot_world::MockAhbotStore;

        // Arrange
        let world = MockRandomMgrWorld::new().with_ahbot_store(Arc::new(MockAhbotStore::new()));
        let mut state = RandomMgrState::new();
        state.timers.ahbot_check = 999_999;

        // Act
        let out = run_console_command(ConsoleCommand::Ahbot, "update", &mut state, &world, 1000);

        // Assert
        assert_eq!(state.timers.ahbot_check, 1);
        assert!(
            out.messages
                .first()
                .is_some_and(|m| m.contains("scheduled"))
        );
    }

    #[test]
    fn ahbot_expire_marks_auctions_and_resets_market_memory() {
        use std::sync::Arc;

        use playerbot_world::{
            AhListingRow, AhbotCategoryRow, AhbotHistoryRow, MockAhbotStore, MockRandomMgrEvent,
            won,
        };

        // Arrange
        let store = Arc::new(MockAhbotStore::new());
        store.set_category_rows(vec![AhbotCategoryRow {
            category: "equip.white".to_owned(),
            multiplier: 2.0,
            max_auction_count: 5,
            expire_time: 9999,
        }]);
        store.add_history(&AhbotHistoryRow {
            buy_time: 100_000,
            item_id: 1,
            bid: 1,
            buyout: 2,
            won: won::PLAYER,
            category: "equip".to_owned(),
            house: 0,
        });
        let world = MockRandomMgrWorld::new().with_ahbot_store(Arc::clone(&store));
        let sys = crate::random_mgr::ahbot::SYSTEM_CHARACTER_GUID;
        world.set_ahbot_owner_guids(vec![sys]);
        world.set_ahbot_listings(vec![AhListingRow {
            id: 1,
            house: 0,
            item_entry: 1,
            item_count: 1,
            owner: sys,
            start_bid: 1,
            current_bid: 0,
            buyout: 0,
            bidder: 0,
        }]);
        let mut state = RandomMgrState::new();

        // Act
        let out = run_console_command(ConsoleCommand::Ahbot, "expire", &mut state, &world, 5000);

        // Assert
        assert!(
            world
                .events()
                .iter()
                .any(|e| matches!(e, MockRandomMgrEvent::AhbotExpire(5000)))
        );
        assert!(store.load_category_rows().is_empty());
        assert_eq!(
            store.history().first().map(|r| r.buy_time),
            Some(100_000 - 3600 * 24)
        );
        assert!(
            out.messages
                .first()
                .is_some_and(|m| m.contains("Expired 1"))
        );
    }

    #[test]
    fn ahbot_item_price_reports_missing_when_pool_unloaded() {
        use std::sync::Arc;

        use playerbot_world::MockAhbotStore;

        // The item pool is not installed in a unit test, so the price lookup reports the item as
        // unavailable rather than guessing — the pricing math itself is covered in `pricing`.
        let world = MockRandomMgrWorld::new().with_ahbot_store(Arc::new(MockAhbotStore::new()));
        let mut state = RandomMgrState::new();

        let out = run_console_command(ConsoleCommand::Ahbot, "777", &mut state, &world, 1000);

        assert!(out.messages.first().is_some_and(|m| m.contains("777")));
    }
}
