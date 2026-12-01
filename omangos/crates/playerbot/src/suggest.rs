//! Random-bot "suggest what to do" idle chatter.
//!
//! A random bot, when ungrouped and not in an instance, occasionally broadcasts a social line —
//! looking for a group, advertising an item, suggesting an instance, and so on. The lines come from
//! an embedded enUS catalog ([`texts`]) keyed by category; placeholders like `%my_role` /
//! `%zone_name` are filled from the bot's live state before the line is said.
//!
//! All eight `SuggestWhatToDoAction` categories are ported: `something` (social lines), `instance`
//! (level-gated dungeon LFG), `faction` (reputation grind), `quest` (advertise an incomplete quest),
//! `trade` (suggest grinding a crafting reagent), `something_toxic` / `toxic_links` (off by default
//! — chance 0), and `thunderfury` (the easter-egg spam) — and `SuggestTradeAction`'s `sell`
//! (advertise a trade good from the bags), its own action on its own roll. Each rolls its per-broadcast chance (the "trickle" gate — e.g. `something` is always on,
//! `thunderfury`/`sell`/toxic near zero) and, on success, is routed across its full reference channel
//! set — Say/Yell/Guild/World/General/LFG plus the city-only Trade and `SAY_CITY`/`YELL_CITY`
//! channels (which deliver only while the bot is in a capital city) — with the per-channel local +
//! global-config chances.
//!
//! upstream: `classic/src/modules/PlayerBots/playerbot/strategy/actions/SuggestWhatToDoAction.cpp`
//! and `BroadcastHelper.cpp` (the `BroadcastSuggest*` builders), with text from
//! `classic/src/modules/PlayerBots/sql/world/ai_playerbot_texts.sql`.

mod texts;

use playerbot_world::World;

use crate::bot::state::PlayerClass;
use crate::engine::context::TickContext;

/// The embedded enUS suggestion lines, the text manager's fallback
/// ([`crate::text_mgr::TextMgr::embedded`]).
pub(crate) fn embedded_texts() -> &'static [(&'static str, &'static str)] {
    texts::SUGGEST_TEXTS
}

/// A phrase from `category`, in the configured locale, or `None` if the catalog has no such key.
/// `seed` (a rolling value such as the server clock) selects the variant. upstream:
/// `PlayerbotTextMgr::GetBotText`'s random pick.
fn pick(category: &str, seed: u64) -> Option<&'static str> {
    let locale = crate::config::get().town_life.text_locale;
    crate::text_mgr::get()
        .bot_text(category, seed)
        .map(|entry| entry.text_for(locale))
}

/// Replace every `%name` placeholder in `text`, longest key first. upstream:
/// `PlayerbotTextMgr::ReplacePlaceholders` (see [`crate::text_mgr::replace_placeholders`]).
fn fill(text: &str, placeholders: &[(&str, &str)]) -> String {
    crate::text_mgr::replace_placeholders(text, placeholders)
}

/// The bot's class display name. upstream: `ChatHelper::formatClass(getClass())`.
fn class_word(class: PlayerClass) -> &'static str {
    match class {
        PlayerClass::Warrior => "Warrior",
        PlayerClass::Paladin => "Paladin",
        PlayerClass::Hunter => "Hunter",
        PlayerClass::Rogue => "Rogue",
        PlayerClass::Priest => "Priest",
        PlayerClass::DeathKnight => "Death Knight",
        PlayerClass::Shaman => "Shaman",
        PlayerClass::Mage => "Mage",
        PlayerClass::Warlock => "Warlock",
        PlayerClass::Druid => "Druid",
    }
}

/// A race display name from the unit-field race id. upstream: `ChatHelper::formatRace`.
fn race_word(race: u8) -> &'static str {
    match race {
        1 => "Human",
        2 => "Orc",
        3 => "Dwarf",
        4 => "Night Elf",
        5 => "Undead",
        6 => "Tauren",
        7 => "Gnome",
        8 => "Troll",
        _ => "Adventurer",
    }
}

/// Vanilla 5/10-man instances → the minimum level the bot suggests them at. upstream:
/// `SuggestWhatToDoAction::instance` (the `MANGOSBOT_ZERO` subset; higher-expansion entries never
/// qualify at the vanilla cap and are omitted).
const INSTANCES: &[(&str, u8)] = &[
    ("Ragefire Chasm", 15),
    ("Deadmines", 18),
    ("Wailing Caverns", 18),
    ("Blackfathom Deeps", 20),
    ("The Stockade", 20),
    ("Shadowfang Keep", 25),
    ("Gnomeregan", 35),
    ("Razorfen Kraul", 35),
    ("Scarlet Monastery", 40),
    ("Razorfen Downs", 40),
    ("Uldaman", 45),
    ("Zul'Farrak", 45),
    ("Maraudon", 50),
    ("Blackrock Depths", 55),
    ("Temple of Atal'Hakkar", 55),
    ("Lower Blackrock Spire", 57),
    ("Dire Maul", 58),
    ("Scholomance", 59),
    ("Stratholme", 59),
];

/// The continent each of [`INSTANCES`] is entered from (`0` Eastern Kingdoms, `1` Kalimdor).
const INSTANCE_CONTINENT: &[(&str, u32)] = &[
    ("Ragefire Chasm", 1),
    ("Deadmines", 0),
    ("Wailing Caverns", 1),
    ("Blackfathom Deeps", 1),
    ("The Stockade", 0),
    ("Shadowfang Keep", 0),
    ("Gnomeregan", 0),
    ("Razorfen Kraul", 1),
    ("Scarlet Monastery", 0),
    ("Razorfen Downs", 1),
    ("Uldaman", 0),
    ("Zul'Farrak", 1),
    ("Maraudon", 1),
    ("Blackrock Depths", 0),
    ("Temple of Atal'Hakkar", 0),
    ("Lower Blackrock Spire", 0),
    ("Dire Maul", 1),
    ("Scholomance", 0),
    ("Stratholme", 0),
];

/// How many levels past an instance's minimum the bot still suggests it.
const INSTANCE_LEVEL_BAND: u8 = 10;

/// The instances a bot of `level` on `map_id` asks a group for in `LookingForGroup` / General (design
/// D24: the zone's level-appropriate dungeons): those whose level band (`min ..= min + 10`) holds
/// the bot and that are entered from its continent; else any in band; else upstream's rule (every
/// instance at or above its minimum level — a level-60 bot asking for Ragefire Chasm is what
/// upstream says, and it is the last resort here).
fn zone_instances(level: u8, map_id: u32) -> Vec<&'static str> {
    let in_band: Vec<&'static str> = INSTANCES
        .iter()
        .filter(|(_, min)| (*min..=min.saturating_add(INSTANCE_LEVEL_BAND)).contains(&level))
        .map(|(name, _)| *name)
        .collect();
    let on_continent: Vec<&'static str> = in_band
        .iter()
        .copied()
        .filter(|name| {
            INSTANCE_CONTINENT
                .iter()
                .any(|(n, map)| n == name && *map == map_id)
        })
        .collect();
    if !on_continent.is_empty() {
        on_continent
    } else if !in_band.is_empty() {
        in_band
    } else {
        allowed_at_level(INSTANCES, level)
    }
}

/// Vanilla reputation factions → the minimum level the bot suggests grinding them at. upstream:
/// `SuggestWhatToDoAction::grindReputation` (the `MANGOSBOT_ZERO` subset).
const FACTIONS: &[(&str, u8)] = &[
    ("Darkmoon Faire", 20),
    ("Ravenholdt", 20),
    ("Ratchet", 20),
    ("Booty Bay", 30),
    ("Bloodsail Buccaneers", 40),
    ("Thorium Brotherhood", 40),
    ("Everlook", 40),
    ("Timbermaw Hold", 50),
    ("Wintersaber Trainers", 50),
    ("Gadgetzan", 50),
    ("Cenarion Circle", 55),
    ("Argent Dawn", 60),
    ("Brood of Nozdormu", 60),
    ("Hydraxian Waterlords", 60),
];

/// Reputation tiers the bot asks to grind toward. upstream: the `levels` vector.
const REP_LEVELS: &[&str] = &["honored", "revered", "exalted"];

/// Advance a `splitmix64`-style stream and return the next value. Seeding per `(tick, bot)` keeps
/// two bots broadcasting in the same tick independent; successive draws within one call are
/// decorrelated. Mirrors [`crate::engine::bt`]'s random-chance mixing — not cryptographic.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The role/class/race/level/zone values shared by the `something` and toxic suggestion lines.
struct SocialContext {
    class: &'static str,
    race: &'static str,
    level: String,
    zone: String,
    area: String,
}

impl SocialContext {
    /// The `%my_role`/`%my_class`/`%my_race`/`%my_level`/`%zone_name`/`%area_name` placeholder pairs.
    fn placeholders(&self) -> [(&str, &str); 6] {
        [
            ("%my_role", self.class),
            ("%my_class", self.class),
            ("%my_race", self.race),
            ("%my_level", self.level.as_str()),
            ("%zone_name", self.zone.as_str()),
            ("%area_name", self.area.as_str()),
        ]
    }
}

/// Gather the bot's social placeholders. `%zone_name` / `%area_name` are the zone and area names as
/// the client shows them (`Elwynn Forest` / `Goldshire`); a world that cannot name them falls back
/// to the lowercased area name, then to a catalog "unknown area" phrase. upstream:
/// `BroadcastHelper`'s `current_zone ? GetLocalizedAreaName(current_zone) :
/// BOT_TEXT("string_unknown_area")` (and the same for the area).
fn social_context<W: World + 'static>(ctx: &TickContext<'_, W>, rng: &mut u64) -> SocialContext {
    let (zone, area) = ctx.interface.bot_zone_and_area_names();
    let mut fallback = || {
        let lower = ctx.interface.bot_area_name_lower();
        if lower.is_empty() {
            pick("string_unknown_area", next(rng))
                .unwrap_or("somewhere")
                .to_owned()
        } else {
            lower
        }
    };
    let zone = if zone.is_empty() { fallback() } else { zone };
    let area = if area.is_empty() { zone.clone() } else { area };
    SocialContext {
        class: class_word(ctx.class),
        race: race_word(ctx.interface.unit_race(ctx.bot_handle)),
        level: ctx.self_level().to_string(),
        zone,
        area,
    }
}

/// A placeholder-only social line (role/class/race/level/zone). upstream:
/// `SuggestWhatToDoAction::something` → `BroadcastHelper::BroadcastSuggestSomething`.
fn something_line<W: World + 'static>(ctx: &TickContext<'_, W>, rng: &mut u64) -> Option<String> {
    if !category_gate(crate::config::get().broadcast_chance_suggest_something, rng) {
        return None;
    }
    let text = pick("suggest_something", next(rng))?;
    let social = social_context(ctx, rng);
    Some(fill(text, &social.placeholders()))
}

/// A toxic riff on the social line, dropping in a link to a random bag item. Off by default
/// (`broadcast_chance_suggest_something_toxic == 0`). upstream:
/// `SuggestWhatToDoAction::somethingToxic` → `BroadcastHelper::BroadcastSuggestSomethingToxic`.
fn something_toxic_line<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    rng: &mut u64,
) -> Option<String> {
    if !category_gate(
        crate::config::get().broadcast_chance_suggest_something_toxic,
        rng,
    ) {
        return None;
    }
    let text = pick("suggest_something_toxic", next(rng))?;
    let social = social_context(ctx, rng);
    let item = random_item_link(ctx, rng);
    let mut placeholders = social.placeholders().to_vec();
    placeholders.push(("%random_inventory_item_link", item.as_str()));
    Some(fill(text, &placeholders))
}

/// A "toxic links" line, pairing a random bag item with a quest/item link and the configured
/// prefix. Off by default (`broadcast_chance_suggest_toxic_links == 0`). upstream:
/// `SuggestWhatToDoAction::toxicLinks` → `BroadcastHelper::BroadcastSuggestToxicLinks`.
fn toxic_links_line<W: World + 'static>(ctx: &TickContext<'_, W>, rng: &mut u64) -> Option<String> {
    if !category_gate(
        crate::config::get().broadcast_chance_suggest_toxic_links,
        rng,
    ) {
        return None;
    }
    let text = pick("suggest_toxic_links", next(rng))?;
    let social = social_context(ctx, rng);
    let item = random_item_link(ctx, rng);
    // A random incomplete quest's link, falling back to the item link when the bot has no quests.
    let incomplete: Vec<u32> = ctx
        .interface
        .get_quest_log()
        .iter()
        .filter(|quest| !quest.complete)
        .map(|quest| quest.quest_id)
        .collect();
    let quest_or_item = incomplete
        .get(usize_index(next(rng), incomplete.len()).unwrap_or(0))
        .map(|&id| ctx.interface.quest_link(id))
        .filter(|link| !link.is_empty())
        .unwrap_or_else(|| item.clone());
    let prefix = crate::config::get().toxic_links_prefix.clone();
    let mut placeholders = social.placeholders().to_vec();
    placeholders.push(("%random_inventory_item_link", item.as_str()));
    placeholders.push(("%random_taken_quest_or_item_link", quest_or_item.as_str()));
    placeholders.push(("%prefix", prefix.as_str()));
    Some(fill(text, &placeholders))
}

/// A chat link for a random item in the bot's bags, or the catalog "empty link" filler when it has
/// none. upstream: the `botItems.size() > 0 ? formatItem(...) : BOT_TEXT("string_empty_link")` choice.
fn random_item_link<W: World + 'static>(ctx: &TickContext<'_, W>, rng: &mut u64) -> String {
    let link = ctx.interface.random_item_link(next(rng));
    if link.is_empty() {
        pick("string_empty_link", next(rng))
            .unwrap_or("[an item]")
            .to_owned()
    } else {
        link
    }
}

/// A "looking for a group for <instance>" line, or `None` if the bot is below every instance's
/// level. The instance is one of [`zone_instances`]. upstream: `SuggestWhatToDoAction::instance` →
/// `BroadcastHelper::BroadcastSuggestInstance`.
fn instance_line<W: World + 'static>(ctx: &TickContext<'_, W>, rng: &mut u64) -> Option<String> {
    if !category_gate(crate::config::get().broadcast_chance_suggest_instance, rng) {
        return None;
    }
    let map_id = ctx.interface.unit_position(ctx.bot_handle).map_id;
    let allowed = zone_instances(ctx.self_level(), map_id);
    let name = allowed
        .get(usize_index(next(rng), allowed.len())?)
        .copied()?;
    let text = pick("suggest_instance", next(rng))?;
    Some(fill(
        text,
        &[
            ("%instance_name", name),
            ("%my_role", class_word(ctx.class)),
        ],
    ))
}

/// A "grinding <faction> to <tier>" line, or `None` if the bot is below every faction's level.
/// upstream: `SuggestWhatToDoAction::grindReputation` → `BroadcastHelper::BroadcastSuggestGrindReputation`.
fn faction_line<W: World + 'static>(ctx: &TickContext<'_, W>, rng: &mut u64) -> Option<String> {
    if !category_gate(
        crate::config::get().broadcast_chance_suggest_grind_reputation,
        rng,
    ) {
        return None;
    }
    let allowed = allowed_at_level(FACTIONS, ctx.self_level());
    let faction = allowed
        .get(usize_index(next(rng), allowed.len())?)
        .copied()?;
    let rep = REP_LEVELS
        .get(usize_index(next(rng), REP_LEVELS.len())?)
        .copied()?;
    let rnd_k = format!("{}K", 1 + next(rng) % 5);
    let text = pick("suggest_faction", next(rng))?;
    Some(fill(
        text,
        &[
            ("%faction", faction),
            ("%rep_level", rep),
            ("%rndK", rnd_k.as_str()),
        ],
    ))
}

/// Reduce a random draw to a `0..len` index, or `None` when `len == 0`.
fn usize_index(draw: u64, len: usize) -> Option<usize> {
    (len != 0).then(|| crate::num::usize_from_u64(draw) % len)
}

/// The famous item-19019 legendary link (orange) that the `thunderfury_spam` lines reference.
/// upstream: `formatItem(GetItemPrototype(19019))`.
const THUNDERFURY_LINK: &str =
    "|cffff8000|Hitem:19019:0:0:0|h[Thunderfury, Blessed Blade of the Windseeker]|h|r";

/// Roll a category's per-broadcast chance (`urand(1,max) <= chance`) — the "trickle" gate each
/// `BroadcastSuggest*` opens with. `false` when broadcasts are disabled (`max == 0`). upstream:
/// `if (urand(1, broadcastChanceMaxValue) <= broadcastChanceSuggestX)`.
fn category_gate(chance: u32, rng: &mut u64) -> bool {
    let max = u64::from(crate::config::get().broadcast_chance_max_value);
    max != 0 && (1 + next(rng) % max) <= u64::from(chance)
}

/// The `thunderfury` easter-egg spam line (gated near-zero by default). upstream:
/// `SuggestWhatToDoAction::thunderfury` → `BroadcastHelper::BroadcastSuggestThunderfury`.
fn thunderfury_line(rng: &mut u64) -> Option<String> {
    if !category_gate(
        crate::config::get().broadcast_chance_suggest_thunderfury,
        rng,
    ) {
        return None;
    }
    let text = pick("thunderfury_spam", next(rng))?;
    Some(fill(text, &[("%thunderfury_link", THUNDERFURY_LINK)]))
}

/// A "looking for help with <quest>" line advertising one of the bot's incomplete quests, or `None`
/// when it has none. upstream: `SuggestWhatToDoAction::specificQuest` (`GetIncompletedQuests`) →
/// `BroadcastHelper::BroadcastSuggestQuest`.
fn quest_line<W: World + 'static>(ctx: &TickContext<'_, W>, rng: &mut u64) -> Option<String> {
    if !category_gate(crate::config::get().broadcast_chance_suggest_quest, rng) {
        return None;
    }
    let incomplete: Vec<u32> = ctx
        .interface
        .get_quest_log()
        .iter()
        .filter(|quest| !quest.complete)
        .map(|quest| quest.quest_id)
        .collect();
    let quest_id = *incomplete.get(usize_index(next(rng), incomplete.len())?)?;
    let link = ctx.interface.quest_link(quest_id);
    if link.is_empty() {
        return None;
    }
    let text = pick("suggest_quest", next(rng))?;
    Some(fill(
        text,
        &[
            ("%quest_link", link.as_str()),
            ("%my_role", class_word(ctx.class)),
        ],
    ))
}

/// A "go grind <reagent>" line advertising a random crafting material, for bots above level 5.
/// upstream: `SuggestWhatToDoAction::grindMaterials` → `BroadcastHelper::BroadcastSuggestGrindMaterials`.
fn trade_line<W: World + 'static>(ctx: &TickContext<'_, W>, rng: &mut u64) -> Option<String> {
    if ctx.self_level() <= 5 {
        return None;
    }
    if !category_gate(
        crate::config::get().broadcast_chance_suggest_grind_materials,
        rng,
    ) {
        return None;
    }
    let category = ctx.interface.random_trade_good_link(next(rng));
    if category.is_empty() {
        return None;
    }
    let text = pick("suggest_trade", next(rng))?;
    Some(fill(
        text,
        &[
            ("%category", category.as_str()),
            ("%my_role", class_word(ctx.class)),
        ],
    ))
}

/// A "WTS <trade good> for <price>" line advertising a trade good from the bot's bags. upstream:
/// `SuggestTradeAction::Execute` → `BroadcastHelper::BroadcastSuggestSell` (uniform pick over the
/// bot's trade goods, rather than upstream's quality weighting).
fn sell_line<W: World + 'static>(ctx: &TickContext<'_, W>, rng: &mut u64) -> Option<String> {
    if !category_gate(crate::config::get().broadcast_chance_suggest_sell, rng) {
        return None;
    }
    let (item_link, cost_gold) = ctx.interface.sell_suggestion(next(rng))?;
    let text = pick("suggest_sell", next(rng))?;
    Some(fill(
        text,
        &[
            ("%item_formatted_link", item_link.as_str()),
            ("%cost_gold", cost_gold.as_str()),
        ],
    ))
}

/// The names in `table` the bot has reached the minimum level for. upstream: the `if (level >= …)`
/// filters that build `allowedInstances` / `allowedFactions`.
fn allowed_at_level(table: &[(&'static str, u8)], level: u8) -> Vec<&'static str> {
    table
        .iter()
        .filter(|(_, min)| level >= *min)
        .map(|(name, _)| *name)
        .collect()
}

/// A channel a suggestion can go out on. Each maps to a `World` delivery primitive and a per-channel
/// global-chance config knob. upstream: `BroadcastHelper::ToChannel` (the subset the suggestion
/// categories use; the defense/recruitment channels are not wired). The `*City` variants and Trade
/// only deliver while the bot is in a capital city.
#[derive(Clone, Copy)]
enum Channel {
    Say,
    Yell,
    SayCity,
    YellCity,
    Guild,
    World,
    General,
    Lfg,
    Trade,
}

impl Channel {
    /// The per-channel global-chance knob (`0..=broadcast_chance_max_value`). upstream: the
    /// `broadcastTo<Channel>GlobalChance` reads in `BroadcastToChannelWithGlobalChance`.
    fn global_chance(self, cfg: &crate::config::BotConfig) -> u32 {
        match self {
            // SAY_CITY/YELL_CITY share the plain say/yell global knobs upstream.
            Channel::Say | Channel::SayCity => cfg.broadcast_to_say_global_chance,
            Channel::Yell | Channel::YellCity => cfg.broadcast_to_yell_global_chance,
            Channel::Guild => cfg.broadcast_to_guild_global_chance,
            Channel::World => cfg.broadcast_to_world_global_chance,
            Channel::General => cfg.broadcast_to_general_global_chance,
            Channel::Lfg => cfg.broadcast_to_lfg_global_chance,
            Channel::Trade => cfg.broadcast_to_trade_global_chance,
        }
    }

    /// The public channel this is, under the town-life chatter (design D24): suggestions go out in
    /// General, Trade and `LookingForGroup` only, each rate-limited per zone. Upstream's say / yell /
    /// guild / world routes stay in the channel lists — their rolls still run in upstream's order —
    /// but post nothing: a bot shouting suggestions on the street, or in a "World" channel no human
    /// is in, is the spam D24 rules out.
    fn public(self) -> Option<crate::town_life::chatter::ChatChannel> {
        use crate::town_life::chatter::ChatChannel;
        match self {
            Channel::General => Some(ChatChannel::General),
            Channel::Lfg => Some(ChatChannel::Lfg),
            Channel::Trade => Some(ChatChannel::Trade),
            Channel::Say
            | Channel::Yell
            | Channel::SayCity
            | Channel::YellCity
            | Channel::Guild
            | Channel::World => None,
        }
    }

    /// Deliver `msg` on this channel. Returns whether a line was dispatched — a channel that is not
    /// public ([`Self::public`]), whose zone posted too recently, or that does not apply (Trade
    /// outside a capital) posts nothing, so the caller continues to the next.
    fn deliver<W: World + 'static>(self, ctx: &mut TickContext<'_, W>, msg: &str) -> bool {
        use crate::town_life::chatter::{ChatChannel, may_post, posted};
        let Some(public) = self.public() else {
            return false;
        };
        let zone = ctx.interface.bot_zone_id();
        let now = ctx.server_time_ms;
        let interval = public.interval_ms(&crate::config::get().town_life);
        if !may_post(public, zone, now, interval) {
            return false;
        }
        let sent = match public {
            ChatChannel::General => ctx.interface.say_general(msg),
            ChatChannel::Lfg => ctx.interface.say_channel("LookingForGroup", msg),
            ChatChannel::Trade => ctx.interface.is_in_capital() && ctx.interface.say_trade(msg),
        };
        if sent {
            posted(public, zone, now);
        }
        sent
    }
}

/// `BroadcastSuggestSomething`'s channel list (local chances). upstream: `{ {TO_SAY,70}, {TO_YELL,10},
/// {TO_GUILD,10}, {TO_WORLD,70}, {TO_GENERAL,100} }`.
const SOMETHING_CHANNELS: &[(Channel, u32)] = &[
    (Channel::Say, 70),
    (Channel::Yell, 10),
    (Channel::Guild, 10),
    (Channel::World, 70),
    (Channel::General, 100),
];

/// The instance/faction/quest channel list. upstream: `{ {TO_SAY_CITY,50}, {TO_YELL_CITY,10},
/// {TO_LFG,50}, {TO_GUILD,50}, {TO_WORLD,50}, {TO_GENERAL,100} }`.
const GRIND_CHANNELS: &[(Channel, u32)] = &[
    (Channel::SayCity, 50),
    (Channel::YellCity, 10),
    (Channel::Lfg, 50),
    (Channel::Guild, 50),
    (Channel::World, 50),
    (Channel::General, 100),
];

/// The trade (grind-materials) channel list. upstream: `{ {TO_SAY_CITY,50}, {TO_YELL_CITY,10},
/// {TO_TRADE,50}, {TO_LFG,50}, {TO_GUILD,50}, {TO_WORLD,50}, {TO_GENERAL,100} }`.
const TRADE_CHANNELS: &[(Channel, u32)] = &[
    (Channel::SayCity, 50),
    (Channel::YellCity, 10),
    (Channel::Trade, 50),
    (Channel::Lfg, 50),
    (Channel::Guild, 50),
    (Channel::World, 50),
    (Channel::General, 100),
];

/// The sell channel list. upstream: `{ {TO_SAY_CITY,50}, {TO_YELL_CITY,10}, {TO_TRADE,90},
/// {TO_GENERAL,100} }`.
const SELL_CHANNELS: &[(Channel, u32)] = &[
    (Channel::SayCity, 50),
    (Channel::YellCity, 10),
    (Channel::Trade, 90),
    (Channel::General, 100),
];

/// The thunderfury channel list. upstream: `{ {TO_SAY,70}, {TO_YELL,10}, {TO_WORLD,70},
/// {TO_GENERAL,100} }` (no guild).
const THUNDERFURY_CHANNELS: &[(Channel, u32)] = &[
    (Channel::Say, 70),
    (Channel::Yell, 10),
    (Channel::World, 70),
    (Channel::General, 100),
];

/// Try each channel in order; the first whose local roll, global roll, and delivery all succeed
/// wins. Disabled broadcasts (`broadcast_chance_max_value == 0`) silence every channel. upstream:
/// `BroadcastHelper::BroadcastToChannelWithGlobalChance`.
fn broadcast_to_channels<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    rng: &mut u64,
    channels: &[(Channel, u32)],
    msg: &str,
) -> bool {
    let cfg = crate::config::get();
    let max = u64::from(cfg.broadcast_chance_max_value);
    for &(channel, local) in channels {
        // upstream: `roll(1..100) <= chance && broadcastRoll(1..max) <= globalChance && SayTo…`.
        let local_pass = (1 + next(rng) % 100) <= u64::from(local);
        let global_pass =
            max != 0 && (1 + next(rng) % max) <= u64::from(channel.global_chance(&cfg));
        if local_pass && global_pass && channel.deliver(ctx, msg) {
            return true;
        }
    }
    false
}

/// How often (ms) the chatter checks upstream's "often" trigger: `AiPlayerbot.RepeatDelay`.
pub(crate) const OFTEN_CHECK_MS: u64 = 5_000;
/// upstream's "often" trigger fires one check in this many (`RandomTrigger(ai, "often", 5)`).
const OFTEN_ONE_IN: u64 = 5;
/// `suggest what to do` stays quiet this long (ms) past its "last said".
const SUGGEST_QUIET_MS: u64 = 30_000;
/// Each `suggest what to do` sets its "last said" up to this far (ms) into the future.
const SUGGEST_LAST_SAID_JITTER_MS: u64 = 60_000;

/// The bot's two idle-chatter actions, each on its own "often" roll: `suggest what to do` (a random
/// category from the eight `SuggestWhatToDoAction` suggestions, at most once per 30-90 s per bot)
/// and `suggest trade` (advertise a trade good from the bags). Returns whether a line was sent.
/// upstream: `EmoteStrategy::InitNonCombatTriggers` (`often` → `suggest what to do`, `often` →
/// `suggest trade`), `SuggestWhatToDoAction::isUseful` / `Execute` (the "last said" gate and the
/// uniform pick over `suggestions`) and `SuggestTradeAction::Execute`, feeding
/// `BroadcastToChannelWithGlobalChance`.
///
/// Town-life gate (design D24): nothing at all unless `[playerbots.town_life].chatter_enabled` and a
/// real human stands in the bot's zone — a line nobody can read is not said.
pub(crate) fn broadcast<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> bool {
    use crate::engine::blackboard::{Key, Value};
    if !crate::config::get().town_life.chatter_enabled
        || !crate::human_presence::zone_has_human(ctx.interface.bot_zone_id())
    {
        return false;
    }
    let now = ctx.server_time_ms;
    let mut rng = now.wrapping_mul(0x9E37_79B1_7F4A_7C15)
        ^ ctx.bot_handle.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let mut said = false;

    // `suggest what to do`.
    let last_said = ctx.blackboard.get_u64(Key::SuggestLastSaidMs).unwrap_or(0);
    if next(&mut rng).is_multiple_of(OFTEN_ONE_IN)
        && now.saturating_sub(last_said) > SUGGEST_QUIET_MS
    {
        // The chosen category may say nothing — its per-broadcast chance gate fails, or it has no
        // data (a low-level bot with no allowed instances). Like upstream, the bot then stays silent
        // this round rather than substituting another category, and the round counts as said.
        let (line, channels) = match next(&mut rng) % 8 {
            0 => (instance_line(ctx, &mut rng), GRIND_CHANNELS),
            1 => (quest_line(ctx, &mut rng), GRIND_CHANNELS),
            2 => (trade_line(ctx, &mut rng), TRADE_CHANNELS),
            3 => (faction_line(ctx, &mut rng), GRIND_CHANNELS),
            4 => (something_line(ctx, &mut rng), SOMETHING_CHANNELS),
            5 => (something_toxic_line(ctx, &mut rng), SOMETHING_CHANNELS),
            6 => (toxic_links_line(ctx, &mut rng), SOMETHING_CHANNELS),
            _ => (thunderfury_line(&mut rng), THUNDERFURY_CHANNELS),
        };
        let jitter = 1_000 * (1 + next(&mut rng) % (SUGGEST_LAST_SAID_JITTER_MS / 1_000));
        ctx.blackboard.set(
            Key::SuggestLastSaidMs,
            Value::U64(now.saturating_add(jitter)),
        );
        if let Some(line) = line {
            said |= broadcast_to_channels(ctx, &mut rng, channels, &line);
        }
    }

    // `suggest trade`.
    if next(&mut rng).is_multiple_of(OFTEN_ONE_IN)
        && let Some(line) = sell_line(ctx, &mut rng)
    {
        said |= broadcast_to_channels(ctx, &mut rng, SELL_CHANNELS, &line);
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_replaces_each_placeholder() {
        let got = fill(
            "%my_role at %my_level",
            &[("%my_role", "Mage"), ("%my_level", "60")],
        );
        assert_eq!(got, "Mage at 60");
    }

    #[test]
    fn fill_applies_the_longer_key_first() {
        // `%my` is a prefix of `%my_role`; the longer key must win, leaving no `%my` to corrupt.
        let got = fill("%my_role", &[("%my", "X"), ("%my_role", "Healer")]);
        assert_eq!(got, "Healer");
    }

    #[test]
    fn instances_unlock_with_level() {
        assert!(allowed_at_level(INSTANCES, 1).is_empty());
        // The table is level-ordered, so the first to unlock is Ragefire Chasm at 15.
        assert_eq!(allowed_at_level(INSTANCES, 15), vec!["Ragefire Chasm"]);
        assert_eq!(allowed_at_level(INSTANCES, 60).len(), INSTANCES.len());
    }

    #[test]
    fn factions_unlock_with_level() {
        assert!(allowed_at_level(FACTIONS, 10).is_empty());
        assert_eq!(allowed_at_level(FACTIONS, 60).len(), FACTIONS.len());
    }

    #[test]
    fn pick_returns_a_phrase_for_a_known_category() {
        assert!(pick("suggest_something", 0).is_some());
    }

    #[test]
    fn pick_returns_none_for_an_unknown_category() {
        assert!(pick("no_such_category", 0).is_none());
    }

    #[test]
    fn a_bot_asks_for_the_dungeons_of_its_level_on_its_continent() {
        // A level-20 bot in the Eastern Kingdoms: Deadmines (18) and the Stockade (20), not
        // Kalimdor's Wailing Caverns (18) / Blackfathom Deeps (20) / Ragefire Chasm (15).
        assert_eq!(zone_instances(20, 0), vec!["Deadmines", "The Stockade"]);
        assert_eq!(
            zone_instances(20, 1),
            vec!["Ragefire Chasm", "Wailing Caverns", "Blackfathom Deeps"]
        );
        // A level-60 bot no longer asks for Ragefire Chasm.
        assert!(!zone_instances(60, 0).contains(&"Ragefire Chasm"));
        assert!(zone_instances(60, 0).contains(&"Stratholme"));
        // Below every instance: nothing to ask for.
        assert!(zone_instances(5, 0).is_empty());
    }

    /// Drive one bot's broadcast once a second for `secs` seconds and return the channel lines.
    fn chatter_for(zone: u32, secs: u64) -> Vec<(String, String)> {
        use crate::engine::context::tests::TestCtxOwned;
        use playerbot_world::MockEvent;
        let mut owned = TestCtxOwned::new();
        owned.snap.zone_id = zone;
        owned.snap.self_.level = 30;
        for s in 0..secs {
            owned.time_ms = 1_000_000 + s * 1_000;
            let mut ctx = owned.ctx();
            let _ = broadcast(&mut ctx);
        }
        owned
            .interface
            .events()
            .into_iter()
            .filter_map(|e| match e {
                MockEvent::ChannelSay { channel, msg } => Some((channel, msg)),
                MockEvent::Say { msg, .. } => Some(("say".to_owned(), msg)),
                MockEvent::Yell(msg) => Some(("yell".to_owned(), msg)),
                _ => None,
            })
            .collect()
    }

    /// upstream's cadence: the "often" check every 5 s fires one time in five, and a bot's next
    /// `suggest what to do` waits 30 s past its "last said", which each one sets up to a minute
    /// ahead — so a bot suggests something every 30-90 s or so, never twice inside 30 s. (It used to
    /// try once every three minutes: five lines in eight minutes from a whole town of bots.)
    #[test]
    fn a_bot_suggests_what_to_do_about_once_a_minute() {
        use crate::engine::blackboard::Key;
        use crate::engine::context::tests::TestCtxOwned;
        let zone = 55_103;
        crate::human_presence::publish_zones(5_103, &[zone]);
        let mut owned = TestCtxOwned::new();
        owned.snap.zone_id = zone;
        owned.snap.self_.level = 30;
        let mut rounds: Vec<u64> = Vec::new();
        let mut last = None;
        let secs = 60 * 60;
        for s in (0..secs).step_by(5) {
            owned.time_ms = 1_000_000 + s * 1_000;
            let mut ctx = owned.ctx();
            let _ = broadcast(&mut ctx);
            let said = owned.blackboard.get_u64(Key::SuggestLastSaidMs);
            if said != last {
                rounds.push(owned.time_ms);
                last = said;
            }
        }
        crate::human_presence::publish_zones(5_103, &[]);
        // About 30 + 30 s of "last said", plus ~25 s waiting on the one-in-five roll: ~42 an hour
        // (without the roll ~57; once every three minutes, the old cadence, 20).
        let n = rounds.len() as u64;
        assert!((30..=50).contains(&n), "{n} suggestion rounds in an hour");
        assert!(
            rounds
                .windows(2)
                .all(|w| matches!(w, [a, b] if b - a > 30_000)),
            "two rounds inside 30 s: {rounds:?}"
        );
    }

    #[test]
    fn nobody_chatters_in_a_zone_no_human_is_in() {
        // Zone ids unique to each test: the presence registry and the limiter are process-wide.
        crate::human_presence::publish_zones(5_101, &[]);
        assert!(chatter_for(55_101, 600).is_empty());
    }

    #[test]
    fn chatter_in_a_peopled_zone_stays_under_each_channels_rate_and_never_shouts() {
        let zone = 55_102;
        crate::human_presence::publish_zones(5_102, &[zone]);
        let secs = 30 * 60;
        let lines = chatter_for(zone, secs);
        crate::human_presence::publish_zones(5_102, &[]);
        let cfg = crate::config::get().town_life.clone();
        let count = |channel: &str| lines.iter().filter(|(c, _)| c == channel).count() as u64;
        let general = count("General");
        assert!(general >= 1, "a peopled zone hears something: {lines:?}");
        assert!(
            general <= secs / u64::from(cfg.general_interval_secs) + 1,
            "{general} General lines in {secs}s"
        );
        assert!(count("LookingForGroup") <= secs / u64::from(cfg.lfg_interval_secs) + 1);
        assert_eq!(count("say") + count("yell"), 0, "no street shouting");
        // Every line is a catalog line, placeholders filled.
        for (_, msg) in &lines {
            assert!(
                !msg.contains("%zone_name") && !msg.contains("%my_role"),
                "{msg}"
            );
        }
    }
}
