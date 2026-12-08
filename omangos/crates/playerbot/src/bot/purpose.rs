//! Per-bot out-of-combat PURPOSE — what a free (ungrouped, masterless) bot sets out to do between
//! fights (design D23, `docs/design/bot-role-and-raid-coordination.md` §16). The combat policy
//! (`bot::policy`) decides what to fight; this decides what the bot pursues, so a free bot lives a
//! believable life instead of milling around.
//!
//! | Purpose | What the bot does | Run by |
//! |---|---|---|
//! | [`QuestHub`](Purpose::QuestHub) | plausible questing: walks to a spot the zone's quests send players to, fights the objective mobs there, loots, sometimes uses the quest object, rests, moves to the next spot | `behaviours::free_time::quest_hub` |
//! | [`Gather`](Purpose::Gather) | works the herb / ore nodes its gathering skill can take | the travel chooser's gather branch + `gather_nodes` |
//! | [`Travel`](Purpose::Travel) | no quest spot near: goes to the nearest one further away (walking, flying, sailing) | the travel chooser |
//! | [`Town`](Purpose::Town) | sells, repairs, runs its errands and loiters | the town / RPG behaviours |
//!
//! A purpose is COMMITTED, not re-decided every tick: a bot keeps it until a meaningful event moves
//! it.
//! - **Town** has hysteresis: once in town the bot stays until its errands are done (bags below the
//!   low-water mark, gear repaired) and at least `town_dwell_secs` have passed; then it goes back
//!   out to quest.
//! - A pressing need (full bags, failing gear), `kills_before_town` kills since the last visit, or
//!   Resurrection Sickness send a bot old enough for town ([`TOWN_MIN_LEVEL`], or already standing
//!   in one) to town; a sick bot stays there until the aura is gone. Failing gear sends a younger
//!   bot too, on a repair errand to the nearest repairer, never to a capital.
//! - A quest hub with no quest spot in range turns into **Travel**; arriving ends the travel.
//! - A gatherer gathers one `gather_stint_secs` stint for every [`QUEST_STINTS_PER_GATHER`] stints of
//!   questing; a broke miner or herbalist with broken gear gathers in half-hour sessions.
//! - **Idle** — nothing meaningful done for `idle_secs` — sends the bot to town when it has
//!   business there, otherwise somewhere new. The idle clock is reset by ANY meaningful activity ([`meaningful_activity`]): a fight,
//!   looting, gathering, eating, an errand, or walking to a destination — not only combat, so a bot
//!   busy looting or walking to its next spot is never yanked to town.
//!
//! The movement arbiter damps the movement side of a purpose change; this module only decides.
//! A grouped bot has no self-directed purpose — it serves its master (see `bot::policy`).

use playerbot_world::World;

use crate::bot::state::BotState;
use crate::engine::blackboard::{Key, Value};

/// Level at and below which `Purpose::Town` is refused for a bot that is not already in a town: a
/// bot this young is still in its racial starting zone, and a trip to a capital is absurd — Red
/// Cloud Mesa to Thunder Bluff is far enough to trip the long-distance travel fallback, so the bot
/// teleport-hops out of its starting zone and loiters in a city instead of levelling where a new
/// player would actually meet it. Matches `playerbot_world::zone_team::RACE_HOME_MAX_LEVEL`.
pub const TOWN_MIN_LEVEL: u8 = 13;

/// Bag-fill % at/below which a town errand is considered DONE, so the bot leaves town again. The
/// town run is TRIGGERED by `policy::has_pressing_town_need` (bags > 80% used); the gap down to this
/// low-water mark is the hysteresis band that stops Gather↔Town flip-flop at the fill line.
const BAG_DONE_PCT: u8 = 50;

/// Questing stints a gatherer holds for every gathering stint (`gather_stint_secs` each). Gathering
/// pays little next to quest rewards and no XP, so it is the side job: half of every gatherer's time
/// on nodes kept 358 of 805 online bots gathering on Dec 6 (115 the evening before), with 161 left
/// questing and 7.8 levels an hour across the realm. upstream: greenbots
/// `playerbot/silvermoon/GoalScorer.cpp` (`GoalKind::Gather` worth a few minutes of XP, against a
/// quest's full reward).
pub const QUEST_STINTS_PER_GATHER: u64 = 5;

/// How long (ms) a broke miner or herbalist with broken gear gathers in one session before it
/// quests again for as long. upstream: greenbots `playerbot/silvermoon/Recovery.cpp`
/// `[SilvermoonRecoveryTick]` (the catch-up session: 30 minutes in the gathering area, then a rest).
pub const BROKE_GATHER_SESSION_MS: u64 = 30 * 60 * 1_000;

/// Bag fill (%) above which a stint's worth of kills makes a town visit worth it: below it there is
/// too little loot to sell for the walk. upstream: greenbots `GoalScorer.cpp` (`GoalKind::Vendor`
/// is worth something only from 65% full).
const STINT_SELL_PCT: u8 = 65;

/// Kills since the last town visit after which a broke bot with broken gear takes its loot to a
/// vendor whatever its bag fill. upstream: greenbots `GoalScorer.cpp` (the cash-out: "broke: sell
/// loot for repairs", straight to a vendor with loot worth selling).
const CASH_OUT_KILLS: u32 = 10;

/// How long (ms) a failed quest-spot / travel search is remembered before the bot tries again.
pub const SEARCH_RETRY_MS: u64 = 60_000;

/// How fresh (ms) an activity stamp must be to count as "doing it now".
const ACTIVITY_FRESH_MS: u64 = 3_000;

/// Radius (yards) within which a town anchor NPC (innkeeper, flight master, banker, auctioneer)
/// means the bot stands in a town.
const IN_TOWN_RADIUS: f32 = 80.0;

/// What a free bot is doing out of combat.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Purpose {
    /// Plausible questing at the zone's quest spots (design D23).
    QuestHub,
    /// Work gather nodes (herbalism / mining) for a gathering profession.
    Gather,
    /// Head for a quest spot further away: nothing to quest at around here.
    Travel,
    /// A town visit: sell, repair, errands, loiter.
    #[default]
    Town,
}

impl Purpose {
    /// Short lowercase label for inspection / addon state.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::QuestHub => "quest_hub",
            Self::Gather => "gather",
            Self::Travel => "travel",
            Self::Town => "town",
        }
    }

    /// Stable discriminant for the blackboard / inspection wire (kept in sync with [`from_u32`]).
    #[must_use]
    pub fn as_u32(self) -> u32 {
        match self {
            Self::QuestHub => 0,
            Self::Gather => 1,
            Self::Travel => 2,
            Self::Town => 3,
        }
    }

    /// The purpose as the "why" line says it.
    #[must_use]
    pub fn phrase(self) -> &'static str {
        match self {
            Self::QuestHub => "questing",
            Self::Gather => "gathering",
            Self::Travel => "travelling to a new area",
            Self::Town => "visiting town",
        }
    }

    /// Inverse of [`as_u32`]; unknown values fall back to [`Purpose::Town`].
    #[must_use]
    pub fn from_u32(v: u32) -> Self {
        match v {
            0 => Self::QuestHub,
            1 => Self::Gather,
            2 => Self::Travel,
            _ => Self::Town,
        }
    }
}

/// A free bot's wild-life memory across ticks (design D23).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WildLife {
    /// Kills since the bot last left town — after `kills_before_town` it goes back.
    pub stint_kills: u32,
    /// Until when (server ms) a broke gatherer quests before its next gathering session: set as it
    /// leaves a gathering stint, [`BROKE_GATHER_SESSION_MS`] on.
    pub gather_rest_until_ms: u64,
    /// The first purpose has been picked (a bot logs in holding the default and picks from where
    /// it stands: in a town it starts with a town visit, anywhere else out questing).
    pub started: bool,
    /// Where the bot stood last tick (`map`, whole yards `x`, `y`): a jump past
    /// [`RELOCATED_YARDS`] — the population model or the random manager moving it, a hearthstone —
    /// starts it afresh from where it now stands.
    pub last_at: Option<(u32, i32, i32)>,
    /// A relocated bot picks its purpose afresh only from this time: where
    /// it landed is named on the server's one-second zone clock, so a pick on the landing tick read
    /// the zone it came from (a bot drifted into Stormwind still stood "in Elwynn" and went
    /// questing among the city's quest givers).
    pub repick_at_ms: u64,
}

/// How long (ms) a relocated bot settles before its purpose is picked afresh: past
/// one turn of the zone clock (upstream `ZONE_UPDATE_INTERVAL`, one second).
pub const SETTLE_MS: u64 = 2_000;

/// A bot that moved farther than this (yards) in one tick, or changed map, was relocated, not
/// walked: no walk, mount, flight or teleport-hop of its own covers it in a tick.
pub const RELOCATED_YARDS: f32 = 300.0;

/// One tick's bookkeeping for a free bot, run before [`update`]: count a kill when the mob it was
/// fighting has died, and refresh the idle clock (`last_action_ms`) on any meaningful activity.
pub fn observe<W: World + 'static>(bot: &mut BotState<W>, now_ms: u64) {
    observe_fight(bot);
    if bot.last_action_ms == 0 || meaningful_activity(bot, now_ms) {
        bot.last_action_ms = now_ms;
    }
}

/// Remember the mob the bot fights; when it has died, count a kill (stint and current spot).
fn observe_fight<W: World + 'static>(bot: &mut BotState<W>) {
    if let Some(fought) = bot.blackboard.get_handle(Key::WildFightTarget)
        && !bot.interface.unit_is_alive(fought)
    {
        bot.blackboard.clear(Key::WildFightTarget);
        bot.blackboard.clear(Key::WildFightEntry);
        bot.wild.stint_kills = bot.wild.stint_kills.saturating_add(1);
        let spot = bot.blackboard.get_u32(Key::QuestHubSpotKills).unwrap_or(0);
        bot.blackboard
            .set(Key::QuestHubSpotKills, Value::U32(spot.saturating_add(1)));
    }
    if bot.self_in_combat() {
        let target = bot.interface.unit_current_target(bot.handle);
        if target != 0 && target != bot.handle && bot.interface.unit_is_alive(target) {
            bot.blackboard
                .set(Key::WildFightTarget, Value::Handle(target));
            bot.blackboard.set(
                Key::WildFightEntry,
                Value::U32(bot.interface.unit_npc_entry(target)),
            );
        }
    }
}

/// Whether the bot is doing something worth doing right now: fighting, casting (gathering,
/// skinning, a conjure), eating or drinking, looting, approaching a gather node, on an errand or a
/// town visit, or walking to a destination (a travel leg, or its next quest spot).
#[must_use]
pub fn meaningful_activity<W: World + 'static>(bot: &BotState<W>, now_ms: u64) -> bool {
    let bb = &bot.blackboard;
    let fresh = |key: Key| {
        bb.get_u64(key)
            .is_some_and(|t| now_ms.saturating_sub(t) < ACTIVITY_FRESH_MS)
    };
    let walking_somewhere = bot.self_is_moving()
        && (bb.get_vec3(Key::TravelDest).is_some()
            || (bb.get_vec3(Key::QuestHubSpot).is_some()
                && bb.get_u64(Key::QuestHubSpotSinceMs).is_none()));
    bot.self_in_combat()
        || bot.self_is_casting()
        || bot.self_is_channeling()
        || bot.self_on_taxi()
        || fresh(Key::RecoverActiveMs)
        || fresh(Key::LootActiveMs)
        || bb.get_u64(Key::GatherApproachSinceMs).is_some()
        || bb.get_vec3(Key::RpgChoreDest).is_some()
        || bb
            .get_u64(Key::TownErrandUntilMs)
            .is_some_and(|t| now_ms < t)
        || walking_somewhere
}

/// Update the bot's committed purpose in place (free bots only), moving it only on a meaningful
/// event — see the module docs. A change restarts the dwell clock (`purpose_since_ms`) and the idle
/// clock, and leaving town starts a fresh kill stint.
pub fn update<W: World + 'static>(bot: &mut BotState<W>, now_ms: u64) {
    // A relocation (the population model drifting the bot to a human's town or quest area) picks
    // the purpose afresh from where it now stands, as a login does: a questing bot moved into
    // Stormwind kept questing and walked straight back out of town (the live town-life run — one
    // counter visit in eight minutes, every bot in town holding `quest_hub`).
    let me = bot.self_pos();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "whole yards of a world coordinate"
    )]
    let here = (me.map_id, me.x as i32, me.y as i32);
    let relocated = bot.wild.last_at.is_some_and(|(map, x, y)| {
        map != here.0
            || crate::num::f32_from_i32(x - here.1).hypot(crate::num::f32_from_i32(y - here.2))
                > RELOCATED_YARDS
    });
    if relocated {
        bot.wild.started = false;
        bot.wild.repick_at_ms = now_ms.saturating_add(SETTLE_MS);
    }
    bot.wild.last_at = Some(here);
    if !bot.wild.started && now_ms < bot.wild.repick_at_ms {
        return;
    }
    let next = if bot.wild.started {
        next_purpose(bot, now_ms)
    } else {
        bot.wild.started = true;
        // Only start in `Town` when the bot actually has town business (sell, repair, train,
        // full bags, AH, or Resurrection Sickness) — never pick `Town` as filler just because it
        // spawned near an innkeeper or flight master.
        if in_town(bot) && (town_business_remaining(bot) || sick(bot)) {
            Purpose::Town
        } else if bot.interface.is_in_capital() {
            Purpose::Travel
        } else {
            Purpose::QuestHub
        }
    };
    if next != bot.purpose {
        if bot.purpose == Purpose::QuestHub {
            crate::behaviours::free_time::quest_hub::clear_spot_keys(&mut bot.blackboard);
        }
        if bot.purpose == Purpose::Town || next == Purpose::Town {
            bot.wild.stint_kills = 0;
        }
        if next == Purpose::Travel {
            bot.blackboard.clear(Key::TravelLegChosen);
        }
        if bot.purpose == Purpose::Gather {
            bot.wild.gather_rest_until_ms = now_ms.saturating_add(BROKE_GATHER_SESSION_MS);
        }
        if next == Purpose::Town {
            // A leg chosen for the purpose being left (a quest spot, a grind spot, a far questing
            // area) is not a way into town; left standing it would hold the visit open as "still on
            // the way in" for as long as the bot kept walking it (see `next_purpose`).
            bot.blackboard.clear(Key::TravelDest);
            bot.blackboard.clear(Key::TravelDestMap);
            bot.blackboard.clear(Key::TravelLegChosen);
        }
        bot.purpose = next;
        bot.purpose_since_ms = now_ms;
        bot.last_action_ms = now_ms;
    }
}

/// `SKILL_MINING` / `SKILL_HERBALISM`: the gathering skills whose nodes sell without a fight.
const SKILL_MINING: u32 = 186;
const SKILL_HERBALISM: u32 = 182;

/// Whether a free bot is broke with broken gear and can mine or pick herbs (skinning needs a kill).
fn broke_gatherer<W: World + 'static>(bot: &BotState<W>, now_ms: u64) -> bool {
    !bot.interface.factory_has_real_player_master()
        && !bot.interface.self_is_owned_character()
        && (bot.interface.bot_has_skill(SKILL_MINING)
            || bot.interface.bot_has_skill(SKILL_HERBALISM))
        && crate::bot::policy::broke_with_broken_gear(&bot.interface, &bot.blackboard, now_ms)
}

/// The purpose the bot should hold this tick given its current one and the commitment rules.
#[expect(
    clippy::too_many_lines,
    reason = "flat priority-ordered state machine for out-of-combat purpose transitions"
)]
fn next_purpose<W: World + 'static>(bot: &BotState<W>, now_ms: u64) -> Purpose {
    let cfg = &crate::config::get().wild;
    let current = bot.purpose;
    let held_ms = now_ms.saturating_sub(bot.purpose_since_ms);
    // Resurrection Sickness always allows a town/inn visit (even for level 10–12 bots below
    // `TOWN_MIN_LEVEL`) so any sick bot heads to the nearest friendly inn and waits out the debuff.
    let town_ok = town_allowed(bot) || sick(bot);

    // 1. Town, with hysteresis: stay while errands remain and for the visit's minimum length, then
    //    go back out. A bot too young for town holds it only for a repair errand: on the way to
    //    the repairer, or there with its gear still failing.
    if current == Purpose::Town {
        // Still on the way in (a travel leg to the capital or a vendor) counts as the visit too, so
        // a long trip does not use up the dwell before the bot arrives.
        let on_the_way = bot.blackboard.get_vec3(Key::TravelDest).is_some();
        if !town_ok
            && (on_the_way
                || repair_errand(bot, now_ms)
                || cash_out_now(bot, now_ms)
                || train_trip_due(bot, now_ms))
        {
            return Purpose::Town;
        }
        // Stay in `Town` only while real business remains, still walking in, or waiting out
        // Resurrection Sickness — never hold `Town` as filler once errands are finished.
        if town_ok
            && (sick(bot)
                || (held_ms < TOWN_MAX_HOLD_MS && (town_business_remaining(bot) || on_the_way)))
        {
            return Purpose::Town;
        }
        // A visit over in a capital leaves it for an area with work for the bot's level: questing
        // from a capital found the city's quest givers and canal objectives in range, and the bot
        // stayed on in town "questing" for good, never doing an errand or leaving (live town-life
        // after a wild run: Irenari L35, Klesku L36, Fyllas L37 held `quest_hub` in Stormwind for
        // the whole eight minutes). Elsewhere (a village inn) it quests on from where it stands.
        return if bot.interface.is_in_capital() {
            Purpose::Travel
        } else {
            Purpose::QuestHub
        };
    }

    // 2. Hard pulls to town: a pressing maintenance need, a stint's worth of kills with loot to
    //    sell, a broke bot's cash-out, or Resurrection Sickness — a sick bot is a fraction of itself
    //    and waits it out in town, not out questing. A stint of kills with little in the bags is no
    //    reason to walk in: those visits held 248 of 805 online bots in town on Dec 6.
    if town_ok
        && (crate::bot::policy::has_pressing_town_need(bot)
            || train_trip_due(bot, now_ms)
            || ah_trip_due(bot, now_ms)
            || cash_out_now(bot, now_ms)
            || (bot.wild.stint_kills >= cfg.kills_before_town.max(1)
                && town_in_reach(bot)
                && bot.interface.bot_bag_space_pct() > STINT_SELL_PCT
                && bot.interface.has_sellable_items())
            || (bot.wild.stint_kills >= CASH_OUT_KILLS && cash_out(bot, now_ms))
            || sick(bot))
    {
        return Purpose::Town;
    }
    // A bot too young for town still goes to have failing gear mended — to the nearest repairer
    // (the travel chooser's REPAIR need, never a capital) — or to cash out bag loot when broke
    // with broken gear so it can afford that repair, or to train affordable class spells.
    if !town_ok
        && (repair_errand(bot, now_ms) || cash_out_now(bot, now_ms) || train_trip_due(bot, now_ms))
    {
        return Purpose::Town;
    }

    // 2b. Broke with broken gear and a miner or herbalist: gather until it can pay for a repair —
    //    money without fighting, which it can no longer win. upstream: greenbots
    //    `playerbot/silvermoon/Recovery.cpp` `[SilvermoonRecoveryTick]` (the "broke with nothing to
    //    sell, gathers with" catch-up session; S, Dec 6: "focus on gathering ... if low money").
    //    In half-hour sessions, each followed by as long questing green mobs, so the bot still earns
    //    XP and quest rewards (a session with no end kept broke gatherers on nodes for good).
    if broke_gatherer(bot, now_ms) {
        match current {
            Purpose::Gather if held_ms < BROKE_GATHER_SESSION_MS => return Purpose::Gather,
            Purpose::Gather => return Purpose::QuestHub,
            _ if now_ms < bot.wild.gather_rest_until_ms => {}
            _ => return Purpose::Gather,
        }
    }

    // 3. Idle too long: nothing meaningful done for `idle_secs` (the idle clock is reset by every
    //    meaningful activity, see `observe`). Drift to town, or — too young for town — somewhere new.
    //    Town only with business there (loot to sell, an errand): an idle walk into town for nothing
    //    is ten minutes of no XP. upstream: greenbots `GoalScorer.cpp` (an idle bot picks its next
    //    best goal; town chores are worth something only when needed).
    if now_ms.saturating_sub(bot.last_action_ms) > secs(cfg.idle_secs)
        && bot.blackboard.get_vec3(Key::TravelDest).is_none()
    {
        if town_ok && town_in_reach(bot) && town_business_remaining(bot) {
            return Purpose::Town;
        }
        return if current == Purpose::Travel {
            Purpose::QuestHub
        } else {
            Purpose::Travel
        };
    }

    let failed_recently = |key: Key| {
        bot.blackboard
            .get_u64(key)
            .is_some_and(|t| now_ms.saturating_sub(t) < SEARCH_RETRY_MS)
    };
    let gatherer = bot.interface.has_gathering_skill();
    match current {
        Purpose::QuestHub => {
            if failed_recently(Key::QuestHubSearchFailedMs) {
                if !failed_recently(Key::TravelSearchFailedMs) {
                    return Purpose::Travel;
                }
                if gatherer {
                    return Purpose::Gather;
                }
            }
            if gatherer
                && held_ms >= secs(cfg.gather_stint_secs).saturating_mul(QUEST_STINTS_PER_GATHER)
            {
                return Purpose::Gather;
            }
            Purpose::QuestHub
        }
        Purpose::Gather => {
            if !gatherer || held_ms >= secs(cfg.gather_stint_secs) {
                return Purpose::QuestHub;
            }
            Purpose::Gather
        }
        Purpose::Travel => {
            let arrived = bot.blackboard.get_bool(Key::TravelLegChosen) == Some(true)
                && bot.blackboard.get_vec3(Key::TravelDest).is_none();
            if arrived || failed_recently(Key::TravelSearchFailedMs) {
                return Purpose::QuestHub;
            }
            Purpose::Travel
        }
        Purpose::Town => Purpose::Town,
    }
}

/// The longest a town visit holds (Resurrection Sickness aside): past it the bot goes back out
/// whatever is left — a walk still under way, an errand that never completes. Every hold that
/// "could not end" so far (an unaffordable repair, a capital across the continent) parked bots in
/// `town` for hours. Silvermoon: no upstream counterpart (its goals expired on their own).
const TOWN_MAX_HOLD_MS: u64 = 15 * 60 * 1_000;

/// Whether a town is within reach for a visit with no errand: the bot stands in one, or its
/// capital is within [`crate::engine::bt::travel_select::TOWN_LOITER_RANGE`]. Otherwise an idle
/// spell or a stint of kills does not send it across the map to town.
fn town_in_reach<W: World + 'static>(bot: &BotState<W>) -> bool {
    let me = bot.self_pos();
    in_town(bot)
        || crate::engine::bt::travel_select::capital_within_reach(
            bot.self_team(),
            me.map_id,
            me.x,
            me.y,
        )
}

/// Whether the bot carries Resurrection Sickness (`world::wild::is_resurrection_sick`).
fn sick<W: World + 'static>(bot: &BotState<W>) -> bool {
    crate::world::wild::is_resurrection_sick(&bot.interface, bot.handle)
}

/// `secs` seconds as milliseconds.
fn secs(secs: u32) -> u64 {
    u64::from(secs) * 1_000
}

/// Whether a bot too young for town has a repair errand: gear failing (the repair half of
/// `policy::has_pressing_town_need`, not full bags — a young bot keeps questing with those), and
/// no recent finding that no repairer is in reach (`Key::ServiceFutileUntilMs`, set by the travel
/// chooser when it finds none).
fn repair_errand<W: World + 'static>(bot: &BotState<W>, now_ms: u64) -> bool {
    crate::bot::policy::gear_failing(&bot.interface)
        && crate::bot::policy::can_repair(&bot.interface, &bot.blackboard, now_ms)
        && bot
            .blackboard
            .get_u64(Key::ServiceFutileUntilMs)
            .is_none_or(|until| now_ms >= until)
}

/// Whether this bot may hold `Purpose::Town`: old enough ([`TOWN_MIN_LEVEL`]), or already standing
/// in a town (a young bot that logged in by an inn visits it before heading out).
fn town_allowed<W: World + 'static>(bot: &BotState<W>) -> bool {
    bot.self_level() >= TOWN_MIN_LEVEL || in_town(bot)
}

/// Whether the bot stands in a town: a capital, or near an innkeeper, flight master, banker or
/// auctioneer.
#[must_use]
pub fn in_town<W: World + 'static>(bot: &BotState<W>) -> bool {
    stands_in_town(&bot.interface)
}

/// [`in_town`] asked of the world directly (the travel chooser has no `BotState`).
#[must_use]
pub(crate) fn stands_in_town<W: World + ?Sized>(world: &W) -> bool {
    use crate::npc_flags::{AUCTIONEER, BANKER, FLIGHTMASTER, INNKEEPER};
    world.is_in_capital()
        || !world
            .get_nearby_npcs(
                IN_TOWN_RADIUS,
                INNKEEPER | FLIGHTMASTER | BANKER | AUCTIONEER,
            )
            .is_empty()
}

/// Whether a bot currently in town still has business there: a pressing maintenance need, or bags
/// still above the low-water mark with something left to sell. The gap between the fill trigger
/// and this low-water mark is the hysteresis that prevents Gather↔Town flip-flop. Bags full of
/// things no vendor takes (soulbound gear, quest items) are no business: counting them held the
/// visit open forever, since selling can never bring the bags down.
fn town_business_remaining<W: World + 'static>(bot: &BotState<W>) -> bool {
    crate::bot::policy::has_pressing_town_need(bot)
        || train_trip_due(bot, bot.server_time_ms)
        || cash_out_now(bot, bot.server_time_ms)
        || cash_out(bot, bot.server_time_ms)
        || bot
            .blackboard
            .get_u64(Key::AhTripUntilMs)
            .is_some_and(|until| bot.server_time_ms < until)
        || (bot.interface.bot_bag_space_pct() > BAG_DONE_PCT && bot.interface.has_sellable_items())
}

/// Whether the bot can afford learnable class spells right now and should visit its class trainer.
fn train_trip_due<W: World + 'static>(bot: &BotState<W>, now_ms: u64) -> bool {
    crate::behaviours::maintenance::train_class::training_trip_due(
        &bot.interface,
        &bot.blackboard,
        bot.self_level(),
        now_ms,
    )
}

/// Whether a broke bot with broken gear already carries enough cash-out loot (green `BoE` gear,
/// trade goods, ore, herbs, greys) to pay for at least one repair piece — go to a vendor right now
/// instead of dying trying to get 10 kills bare-fisted.
fn cash_out_now<W: World + 'static>(bot: &BotState<W>, now_ms: u64) -> bool {
    !bot.interface.factory_has_real_player_master()
        && !bot.interface.self_is_owned_character()
        && crate::behaviours::maintenance::cash_out::cash_out_worth_trip(
            &bot.interface,
            &bot.blackboard,
            now_ms,
        )
}

/// Whether a broke bot with broken gear has loot to sell toward its repair: it should take it to a
/// vendor whatever its bag fill. upstream: greenbots `playerbot/silvermoon/Recovery.cpp` (`cashOut`:
/// broken gear and no money for the repair) + `GoalScorer.cpp` ("broke: sell loot for repairs").
fn cash_out<W: World + 'static>(bot: &BotState<W>, now_ms: u64) -> bool {
    !bot.interface.factory_has_real_player_master()
        && !bot.interface.self_is_owned_character()
        && (bot.interface.has_sellable_items()
            || (!crate::behaviours::maintenance::cash_out::cash_out_futile(
                &bot.blackboard,
                now_ms,
            ) && crate::behaviours::maintenance::cash_out::has_cash_out_broken_gear(
                &bot.interface,
            ) && crate::behaviours::maintenance::cash_out::cash_out_bag_value(&bot.interface)
                > 0))
        && crate::bot::policy::broke_with_broken_gear(&bot.interface, &bot.blackboard, now_ms)
}

/// Whether the bot carries enough to list ([`Key::AhStacks`], 6 or more stacks) and no auction
/// house trip was made in the last half hour: a town visit for the auction house. upstream:
/// Silvermoon's AH goal in `RequestGoalAction::Execute` (`ahItems.size() >= 6u`), which the goal
/// chooser could pick over questing.
fn ah_trip_due<W: World + 'static>(bot: &BotState<W>, now_ms: u64) -> bool {
    /// Minimum silver (5s) required before making a capital AH trip so broke bots don't walk to
    /// an auctioneer they can't even pay deposits at.
    const AH_TRIP_MIN_COPPER: u32 = 500;
    let load = bot.blackboard.get_u32(Key::AhStacks).unwrap_or(0);
    usize::try_from(load).unwrap_or(usize::MAX) >= crate::engine::bt::travel_select::AH_TRIP_STACKS
        && bot.interface.bot_get_money() >= AH_TRIP_MIN_COPPER
        && !crate::bot::policy::broke_with_broken_gear(&bot.interface, &bot.blackboard, now_ms)
        && bot
            .blackboard
            .get_u64(Key::AhTripNextMs)
            .is_none_or(|next| now_ms >= next)
}

#[cfg(test)]
mod tests {
    use super::{
        Purpose, SEARCH_RETRY_MS, TOWN_MIN_LEVEL, WildLife, next_purpose, observe, update,
    };
    use crate::bot::state::{BotState, BotTrees, PlayerClass, PlayerSpec};
    use crate::engine::blackboard::{Key, Value};
    use crate::engine::bt::Bt;
    use playerbot_world::{BotRole, MockUnit, MockWorld, MockWorldBuilder, World};

    const MOB: u64 = 500;

    fn trees() -> BotTrees<MockWorld> {
        BotTrees {
            combat: Bt::Noop,
            world: Bt::Noop,
            dead: Bt::Noop,
            maintenance: Bt::Noop,
        }
    }

    fn cfg() -> crate::config::toml::Wild {
        crate::config::get().wild.clone()
    }

    fn ms(secs: u32) -> u64 {
        u64::from(secs) * 1_000
    }

    fn bot_with(level: u8, world: MockWorldBuilder) -> BotState<MockWorld> {
        let world = world
            .self_snap(MockUnit {
                is_alive: true,
                level,
                ..MockUnit::default()
            })
            .build();
        let mut bot = BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
            BotRole::DPS,
            trees(),
        );
        bot.wild = WildLife {
            started: true,
            ..WildLife::default()
        };
        bot
    }

    /// The population model drifts a questing bot into the town a human stands in: it takes a town
    /// visit there, as a bot logging in does, instead of walking straight back out to quest (the
    /// live town-life run: one counter visit in eight minutes). Walking about does not reset it.
    #[test]
    fn a_bot_relocated_into_a_town_visits_it_only_with_business() {
        let mut bot = bot(40, Purpose::QuestHub, 0, 1_000);
        update(&mut bot, 1_000);
        assert_eq!(bot.purpose, Purpose::QuestHub);
        // A short walk in the capital: no relocation, the purpose stands.
        bot.interface.with_state(|s| {
            s.in_capital = true;
            s.world_snap.self_.pos.x = 50.0;
        });
        update(&mut bot, 2_000);
        assert_eq!(bot.purpose, Purpose::QuestHub, "a walk is no relocation");
        // Moved 2 000 yards in one tick into a capital with real town business (sellable bags).
        bot.interface.with_state(|s| {
            s.world_snap.self_.pos.x = 2_050.0;
            s.world_snap.bag_space_pct = 70;
            s.has_sellable_items = true;
        });
        update(&mut bot, 3_000);
        // It settles one turn of the zone clock before picking (see the next test) ...
        assert_eq!(bot.purpose, Purpose::QuestHub);
        update(&mut bot, 3_000 + super::SETTLE_MS);
        // ... then takes the town visit.
        assert_eq!(bot.purpose, Purpose::Town);
    }

    /// The tick a bot lands in a capital it still reads the zone it came from (the zone clock runs
    /// once a second): its purpose is picked once it has settled, from the zone it now stands in,
    /// not from the stale one on the landing tick. With no town business, it travels out of the
    /// capital instead of picking `Town` as filler.
    #[test]
    fn a_relocated_bot_picks_its_purpose_once_its_zone_has_caught_up() {
        let mut bot = bot(40, Purpose::QuestHub, 0, 1_000);
        update(&mut bot, 1_000);
        // Landed 2 000 yards away; the zone still names the wild.
        bot.interface
            .with_state(|s| s.world_snap.self_.pos.x = 2_000.0);
        update(&mut bot, 2_000);
        assert_eq!(
            bot.purpose,
            Purpose::QuestHub,
            "nothing is picked on landing"
        );
        // A second later the zone clock has named the capital.
        bot.interface.with_state(|s| s.in_capital = true);
        update(&mut bot, 3_000);
        assert_eq!(bot.purpose, Purpose::QuestHub, "still settling");
        update(&mut bot, 2_000 + super::SETTLE_MS);
        assert_eq!(
            bot.purpose,
            Purpose::Travel,
            "in a capital with no town need, travels out instead of filler Town"
        );
    }

    /// A free bot out in the wild with nothing pressing.
    fn bot(level: u8, purpose: Purpose, since: u64, last_action: u64) -> BotState<MockWorld> {
        let mut bot = bot_with(level, MockWorld::builder());
        bot.purpose = purpose;
        bot.purpose_since_ms = since;
        bot.last_action_ms = last_action;
        bot
    }

    #[test]
    fn a_fresh_bot_in_the_wild_starts_questing() {
        let mut bot = bot_with(30, MockWorld::builder());
        bot.wild = WildLife::default();
        update(&mut bot, 1_000);
        assert_eq!(bot.purpose, Purpose::QuestHub);
    }

    #[test]
    fn a_fresh_bot_by_an_inn_without_business_starts_questing() {
        let mut bot = bot_with(5, MockWorld::builder().nearby_npcs(vec![77]));
        bot.wild = WildLife::default();
        update(&mut bot, 1_000);
        assert_eq!(
            bot.purpose,
            Purpose::QuestHub,
            "no town need means no filler Town visit"
        );
    }

    /// The bug this rework fixes: the idle clock moved only in combat, so a bot looting, walking to
    /// its next spot or eating for three minutes drifted to town. Every meaningful activity resets it.
    #[test]
    fn looting_walking_to_a_spot_and_eating_all_reset_the_idle_clock() {
        let idle_ms = ms(cfg().idle_secs);
        for (what, key, value) in [
            ("looting", Key::LootActiveMs, None),
            ("eating", Key::RecoverActiveMs, None),
            (
                "an errand",
                Key::RpgChoreDest,
                Some(Value::Vec3(1.0, 2.0, 3.0)),
            ),
        ] {
            let now = 10 * idle_ms;
            // Idle since t=1 (0 would be "never stamped", which observe stamps regardless).
            let mut bot = bot(40, Purpose::QuestHub, 0, 1);
            bot.blackboard
                .set(key, value.unwrap_or(Value::U64(now - 500)));
            observe(&mut bot, now);
            assert_eq!(bot.last_action_ms, now, "{what} is meaningful activity");
            assert_eq!(
                next_purpose(&bot, now + 1_000),
                Purpose::QuestHub,
                "{what}: the bot keeps questing instead of drifting to town"
            );
        }
        // Walking to the next quest spot.
        let now = 10 * idle_ms;
        let mut bot = bot(40, Purpose::QuestHub, 0, 1);
        bot.interface
            .with_state(|s| s.world_snap.self_.is_moving = true);
        bot.blackboard
            .set(Key::QuestHubSpot, Value::Vec3(50.0, 0.0, 0.0));
        observe(&mut bot, now);
        assert_eq!(bot.last_action_ms, now, "walking to a spot is activity");
    }

    /// Idling moves the bot on: to a town in reach when it has business there (loot to sell),
    /// otherwise somewhere new — an idle walk into town for nothing is time with no XP.
    #[test]
    fn standing_around_is_not_activity_and_still_drifts_to_town() {
        let idle_ms = ms(cfg().idle_secs);
        let now = 10 * idle_ms;
        let mut bot = bot(40, Purpose::QuestHub, 0, 1);
        observe(&mut bot, now);
        assert_eq!(bot.last_action_ms, 1, "idling stamps nothing");
        assert_eq!(
            next_purpose(&bot, now),
            Purpose::Travel,
            "no town in reach: somewhere new, not a march across the map"
        );
        near_stormwind(&mut bot);
        assert_eq!(
            next_purpose(&bot, now),
            Purpose::Travel,
            "a town in reach but nothing to do there"
        );
        bot.interface.with_state(|s| {
            s.world_snap.bag_space_pct = 60;
            s.has_sellable_items = true;
        });
        assert_eq!(next_purpose(&bot, now), Purpose::Town, "loot to sell");
    }

    /// Puts the bot in Elwynn, 800 yards from Stormwind: a town within reach.
    fn near_stormwind(bot: &mut BotState<MockWorld>) {
        bot.interface.with_state(|s| {
            s.world_snap.self_.pos.x = -8_033.0;
            s.world_snap.self_.pos.y = 625.0;
        });
    }

    #[test]
    fn an_idle_bot_too_young_for_town_goes_somewhere_new_instead() {
        let now = 10 * ms(cfg().idle_secs);
        let bot = bot(TOWN_MIN_LEVEL - 1, Purpose::QuestHub, 0, 1);
        assert_eq!(next_purpose(&bot, now), Purpose::Travel);
    }

    #[test]
    fn a_town_visit_ends_immediately_once_no_real_business_remains() {
        let dwell = ms(cfg().town_dwell_secs);
        let now = 10 * dwell;
        let idle_in_town = bot(40, Purpose::Town, now - dwell / 2, now);
        assert_eq!(
            next_purpose(&idle_in_town, now),
            Purpose::QuestHub,
            "without real town business, Town is never held as filler"
        );
        let mut with_business = bot(40, Purpose::Town, now - dwell / 2, now);
        with_business.interface.with_state(|s| {
            s.world_snap.bag_space_pct = 70;
            s.has_sellable_items = true;
        });
        assert_eq!(next_purpose(&with_business, now), Purpose::Town);
    }

    /// A visit over in a capital takes the bot out to travel, not to quest among the city's givers.
    #[test]
    fn a_town_visit_over_in_a_capital_travels_out() {
        let dwell = ms(cfg().town_dwell_secs);
        let now = 10 * dwell;
        let mut leaving = bot(40, Purpose::Town, now - dwell - 1, 0);
        leaving.interface.with_state(|s| s.in_capital = true);
        assert_eq!(next_purpose(&leaving, now), Purpose::Travel);
    }

    #[test]
    fn full_bags_hold_a_bot_in_town_past_its_dwell() {
        let dwell = ms(cfg().town_dwell_secs);
        let now = 2 * dwell;
        let mut bot = bot(40, Purpose::Town, 0, now);
        bot.interface.with_state(|s| {
            s.world_snap.bag_space_pct = 70;
            s.has_sellable_items = true;
        });
        assert_eq!(next_purpose(&bot, now), Purpose::Town);
        // But no visit holds past its limit: an errand that never completes does not park the bot.
        let later = super::TOWN_MAX_HOLD_MS + 1;
        bot.last_action_ms = later;
        assert_eq!(next_purpose(&bot, later), Purpose::QuestHub);
    }

    /// Bags full of things no vendor takes never empty by selling, so they must not hold the visit
    /// open: the bot leaves once the dwell is over.
    #[test]
    fn full_bags_with_nothing_to_sell_do_not_hold_a_bot_in_town() {
        let dwell = ms(cfg().town_dwell_secs);
        let now = 10 * dwell;
        let mut bot = bot(40, Purpose::Town, 0, now);
        bot.interface
            .with_state(|s| s.world_snap.bag_space_pct = 70);
        assert_eq!(next_purpose(&bot, now), Purpose::QuestHub);
    }

    /// The live capture: a bot switching to Town kept the quest-spot leg it was walking, and a leg
    /// in progress holds a visit open, so it walked quest spot after quest spot "visiting town".
    #[test]
    fn going_to_town_drops_the_leg_the_bot_was_walking() {
        let mut bot = bot(40, Purpose::QuestHub, 0, 10_000);
        near_stormwind(&mut bot);
        bot.wild.stint_kills = cfg().kills_before_town;
        bot.interface.with_state(|s| {
            s.world_snap.bag_space_pct = 70;
            s.has_sellable_items = true;
        });
        bot.blackboard
            .set(Key::TravelDest, Value::Vec3(-9441.0, 448.0, 50.0));
        update(&mut bot, 10_000);
        assert_eq!(bot.purpose, Purpose::Town);
        assert_eq!(bot.blackboard.get_vec3(Key::TravelDest), None);
        // Sold out.
        bot.interface
            .with_state(|s| s.world_snap.bag_space_pct = 10);
        let later = 10_000 + ms(cfg().town_dwell_secs) + 1;
        assert_eq!(
            next_purpose(&bot, later),
            Purpose::QuestHub,
            "with no town leg and the dwell over, the visit ends"
        );
    }

    /// A stint of kills sends the bot to sell its loot, but only with the bags filling up: a visit
    /// for a few items is a walk for nothing.
    #[test]
    fn a_stint_of_kills_sends_the_bot_back_to_town() {
        let mut bot = bot(40, Purpose::QuestHub, 0, 10_000);
        near_stormwind(&mut bot);
        bot.wild.stint_kills = cfg().kills_before_town;
        bot.interface.with_state(|s| {
            s.world_snap.bag_space_pct = 40;
            s.has_sellable_items = true;
        });
        assert_eq!(
            next_purpose(&bot, 10_000),
            Purpose::QuestHub,
            "little to sell"
        );
        bot.interface
            .with_state(|s| s.world_snap.bag_space_pct = 70);
        assert_eq!(next_purpose(&bot, 10_000), Purpose::Town);
        bot.wild.stint_kills -= 1;
        assert_eq!(next_purpose(&bot, 10_000), Purpose::QuestHub);
    }

    /// A broke bot with broken gear and loot to sell takes it to a vendor after a few kills,
    /// whatever its bag fill: the loot is its repair money.
    #[test]
    fn a_broke_bot_with_loot_cashes_out() {
        let now = 100_000;
        let mut bot = bot(30, Purpose::QuestHub, 0, now);
        bot.interface.with_state(|s| {
            s.lowest_item_durability_pct = Some(0);
            s.money = 0;
            s.repair_bill = 5_000;
            s.world_snap.bag_space_pct = 20;
            s.has_sellable_items = true;
        });
        bot.wild.stint_kills = super::CASH_OUT_KILLS - 1;
        assert_eq!(next_purpose(&bot, now), Purpose::QuestHub, "just left town");
        bot.wild.stint_kills = super::CASH_OUT_KILLS;
        assert_eq!(next_purpose(&bot, now), Purpose::Town);
    }

    /// A bot revived with Resurrection Sickness spends it in town — not out questing at a quarter of
    /// its strength — and stays past its dwell until the aura is gone. The live death: a level-15
    /// paladin back out at 141 of 461 health, killed by a level-5 wolf.
    #[test]
    fn resurrection_sickness_is_spent_in_town() {
        let dwell = ms(cfg().town_dwell_secs);
        let now = 10 * dwell;
        let mut bot = bot(15, Purpose::QuestHub, 0, now);
        let sicken = |bot: &mut BotState<MockWorld>, sick: bool| {
            bot.interface.with_state(|s| {
                if sick {
                    s.global_auras
                        .insert(crate::world::wild::RESURRECTION_SICKNESS.raw());
                } else {
                    s.global_auras.clear();
                }
            });
        };
        sicken(&mut bot, true);
        assert_eq!(next_purpose(&bot, now), Purpose::Town, "sick: off to town");
        bot.purpose = Purpose::Town;
        bot.purpose_since_ms = 0;
        assert_eq!(
            next_purpose(&bot, now),
            Purpose::Town,
            "still sick past the dwell: it stays"
        );
        sicken(&mut bot, false);
        assert_eq!(
            next_purpose(&bot, now),
            Purpose::QuestHub,
            "well again, back out"
        );
    }

    #[test]
    fn full_bags_send_a_questing_bot_to_town_at_once() {
        let mut bot = bot(40, Purpose::QuestHub, 9_000, 10_000);
        bot.interface.with_state(|s| {
            s.world_snap.bag_space_pct = 90;
            s.has_sellable_items = true;
        });
        assert_eq!(next_purpose(&bot, 10_000), Purpose::Town);
    }

    #[test]
    fn a_young_bot_never_drifts_to_town_from_the_wild() {
        let mut bot = bot(1, Purpose::QuestHub, 0, 10_000);
        bot.wild.stint_kills = 10 * cfg().kills_before_town;
        bot.interface
            .with_state(|s| s.world_snap.bag_space_pct = 90);
        assert_eq!(next_purpose(&bot, 10_000), Purpose::QuestHub);
    }

    /// The live death spiral: a level-7 rogue with every equipped item at durability 0, too young
    /// for town, kept questing and died fight after fight. Failing gear sends even a young bot on a
    /// repair errand; it holds the errand while its gear is failing and leaves once it is mended —
    /// or at once when no repairer is in reach.
    #[test]
    fn a_young_bot_with_failing_gear_goes_to_have_it_mended() {
        let now = 100_000;
        let mut bot = bot(7, Purpose::QuestHub, 0, now);
        bot.interface.with_state(|s| {
            s.lowest_item_durability_pct = Some(0);
            s.money = 300;
        });
        assert_eq!(
            next_purpose(&bot, now),
            Purpose::Town,
            "off to the repairer"
        );

        // On the errand, arrived (no leg left) with its gear still failing: it stays.
        bot.purpose = Purpose::Town;
        assert_eq!(next_purpose(&bot, now), Purpose::Town);

        // Mended: back out to quest.
        bot.interface
            .with_state(|s| s.lowest_item_durability_pct = Some(100));
        assert_eq!(next_purpose(&bot, now), Purpose::QuestHub);

        // No repairer in reach (the chooser marked it futile): it does not hold the errand.
        bot.interface
            .with_state(|s| s.lowest_item_durability_pct = Some(0));
        bot.blackboard
            .set(Key::ServiceFutileUntilMs, Value::U64(now + 1_000));
        assert_eq!(next_purpose(&bot, now), Purpose::QuestHub);
        bot.purpose = Purpose::QuestHub;
        assert_eq!(next_purpose(&bot, now), Purpose::QuestHub);
    }

    /// A broke miner or herbalist with broken gear gathers instead of fighting until it can pay for
    /// its repair; one with no node skill quests on (five levels down); one with money goes to town.
    #[test]
    fn a_broke_gatherer_with_broken_gear_gathers() {
        let now = 100_000;
        let mut bot = bot(34, Purpose::QuestHub, 0, now);
        bot.interface.with_state(|s| {
            s.lowest_item_durability_pct = Some(0);
            s.money = 0;
            s.repair_bill = 5_000;
            s.skills.insert(super::SKILL_MINING, (120, 150));
        });
        assert_eq!(next_purpose(&bot, now), Purpose::Gather);
        bot.purpose = Purpose::Gather;
        bot.purpose_since_ms = now;
        let session = super::BROKE_GATHER_SESSION_MS;
        assert_eq!(
            next_purpose(&bot, now + session - 1),
            Purpose::Gather,
            "held for its session"
        );
        assert_eq!(
            next_purpose(&bot, now + session),
            Purpose::QuestHub,
            "then it quests for a while"
        );
        bot.purpose = Purpose::QuestHub;
        bot.purpose_since_ms = now + session;
        bot.wild.gather_rest_until_ms = now + 2 * session;
        bot.last_action_ms = now + 2 * session;
        assert_eq!(next_purpose(&bot, now + 2 * session - 1), Purpose::QuestHub);
        assert_eq!(
            next_purpose(&bot, now + 2 * session),
            Purpose::Gather,
            "and gathers again while still broke"
        );

        bot.interface.with_state(|s| s.skills.clear());
        bot.purpose = Purpose::QuestHub;
        assert_eq!(next_purpose(&bot, now), Purpose::QuestHub, "no node skill");
    }

    /// The live stall (Dec 2): 302 of 801 bots under a repair threshold with a median of 40 copper,
    /// held in town by a repair they could never pay for, and almost nobody gaining XP. A bot with
    /// failing gear and no money is not pulled to town, and one already there goes back out.
    #[test]
    fn a_broke_bot_with_failing_gear_is_not_held_in_town() {
        let now = 100_000;
        let mut bot = bot(30, Purpose::QuestHub, 0, now);
        bot.interface
            .with_state(|s| s.lowest_item_durability_pct = Some(0));
        assert_eq!(
            next_purpose(&bot, now),
            Purpose::QuestHub,
            "nothing to pay with: no town pull"
        );
        let dwell = ms(cfg().town_dwell_secs);
        let mut visiting = bot;
        visiting.purpose = Purpose::Town;
        visiting.purpose_since_ms = 0;
        let later = dwell + 1;
        visiting.last_action_ms = later;
        assert_ne!(
            next_purpose(&visiting, later),
            Purpose::Town,
            "the visit ends once its dwell is up"
        );
    }

    /// A repair visit that left the gear failing (short of money) holds off the next repair trip for
    /// half an hour, unless the bot has earned 5 silver since. upstream: `RepairOnCooldown`.
    #[test]
    fn a_short_repair_holds_off_the_next_trip_until_money_or_time() {
        use crate::bot::policy::{REPAIR_VISIT_COOLDOWN_MS, can_repair};
        let now = 10_000_000;
        let mut bot = bot(30, Purpose::QuestHub, 0, now);
        bot.interface.with_state(|s| {
            s.lowest_item_durability_pct = Some(0);
            s.money = 40;
        });
        assert!(
            can_repair(&bot.interface, &bot.blackboard, now),
            "never tried"
        );
        assert_eq!(next_purpose(&bot, now), Purpose::Town);

        bot.blackboard
            .set(Key::RepairVisitMs, Value::U64(now - 60_000));
        bot.blackboard.set(Key::RepairVisitMoney, Value::U32(0));
        assert!(!can_repair(&bot.interface, &bot.blackboard, now));
        assert_eq!(
            next_purpose(&bot, now),
            Purpose::QuestHub,
            "just tried with what it had"
        );

        bot.interface.with_state(|s| s.money = 500);
        assert!(
            can_repair(&bot.interface, &bot.blackboard, now),
            "5 silver earned"
        );

        bot.interface.with_state(|s| s.money = 40);
        let later = now - 60_000 + REPAIR_VISIT_COOLDOWN_MS;
        assert!(
            can_repair(&bot.interface, &bot.blackboard, later),
            "half an hour on"
        );

        // No repairer it can use in reach: no trip, and no town visit held open for one.
        bot.blackboard
            .set(Key::ServiceFutileUntilMs, Value::U64(later + 1_000));
        assert!(
            !can_repair(&bot.interface, &bot.blackboard, later),
            "nothing in reach"
        );
    }

    /// Chino (Dec 5): level 17, 19 copper, three pieces at 0 durability. Some money is not enough —
    /// the repairer mends nothing it can't be paid for — so no repair trip until the bot can pay
    /// for at least one piece, and the broken-gear recovery keeps it earning instead.
    #[test]
    fn a_bot_that_cannot_pay_the_whole_bill_keeps_earning() {
        use crate::bot::policy::{can_pay_repair_bill, can_repair};
        let now = 10_000_000;
        let mut bot = bot(17, Purpose::QuestHub, 0, now);
        bot.interface.with_state(|s| {
            s.lowest_item_durability_pct = Some(0);
            s.money = 19;
            s.repair_bill = 412;
            s.cheapest_repair = 120;
        });
        assert!(!can_pay_repair_bill(&bot.interface));
        assert!(!can_repair(&bot.interface, &bot.blackboard, now));
        assert_eq!(
            next_purpose(&bot, now),
            Purpose::QuestHub,
            "19 copper against a 4 silver bill: no trip"
        );

        // Enough for one piece but not the whole bill: worth the walk, the repairer mends what
        // the money covers (Nongu, Dec 5: every piece at 0, a bill of several gold).
        bot.interface.with_state(|s| s.money = 150);
        assert!(
            can_repair(&bot.interface, &bot.blackboard, now),
            "one piece paid for"
        );
        assert_eq!(next_purpose(&bot, now), Purpose::Town);
    }

    #[test]
    fn no_quest_spot_in_range_turns_questing_into_travel() {
        let now = 100_000;
        let mut bot = bot(20, Purpose::QuestHub, 0, now);
        bot.blackboard
            .set(Key::QuestHubSearchFailedMs, Value::U64(now - 1_000));
        assert_eq!(next_purpose(&bot, now), Purpose::Travel);
        // The failure ages out: questing is tried again.
        let later = now + SEARCH_RETRY_MS;
        bot.last_action_ms = later;
        assert_eq!(next_purpose(&bot, later), Purpose::QuestHub);
    }

    #[test]
    fn arriving_ends_the_travel_purpose() {
        let now = 100_000;
        let mut bot = bot(20, Purpose::Travel, 0, now);
        bot.blackboard
            .set(Key::TravelDest, Value::Vec3(1.0, 1.0, 1.0));
        bot.blackboard.set(Key::TravelLegChosen, Value::Bool(true));
        assert_eq!(next_purpose(&bot, now), Purpose::Travel, "still on the way");
        bot.blackboard.clear(Key::TravelDest);
        assert_eq!(next_purpose(&bot, now), Purpose::QuestHub, "arrived");
    }

    #[test]
    fn a_gatherer_alternates_questing_and_gathering() {
        let stint = ms(cfg().gather_stint_secs);
        let now = 10 * stint;
        let world = MockWorld::builder().skill(182, 50, 75);
        let mut bot = bot_with(30, world);
        bot.purpose = Purpose::QuestHub;
        bot.purpose_since_ms = now - stint;
        bot.last_action_ms = now;
        assert!(bot.interface.has_gathering_skill(), "fixture: a herbalist");
        assert_eq!(
            next_purpose(&bot, now),
            Purpose::QuestHub,
            "questing is the main job"
        );
        bot.purpose_since_ms = now - stint * super::QUEST_STINTS_PER_GATHER;
        assert_eq!(next_purpose(&bot, now), Purpose::Gather);
        bot.purpose = Purpose::Gather;
        assert_eq!(next_purpose(&bot, now), Purpose::QuestHub);
        bot.purpose_since_ms = now - stint / 2;
        assert_eq!(
            next_purpose(&bot, now),
            Purpose::Gather,
            "mid-stint it keeps gathering"
        );
    }

    #[test]
    fn a_dead_fight_target_counts_as_a_kill() {
        let mut bot = bot_with(
            10,
            MockWorld::builder().unit(
                MOB,
                MockUnit {
                    is_alive: true,
                    npc_entry: 299,
                    ..MockUnit::default()
                },
            ),
        );
        bot.interface.with_state(|s| {
            s.world_snap.self_.in_combat = true;
            s.world_snap.self_.current_target = MOB;
        });
        observe(&mut bot, 1_000);
        assert_eq!(bot.blackboard.get_handle(Key::WildFightTarget), Some(MOB));
        assert_eq!(bot.blackboard.get_u32(Key::WildFightEntry), Some(299));
        bot.interface.with_state(|s| {
            s.world_snap.self_.in_combat = false;
            if let Some(mob) = s.units.get_mut(&MOB) {
                mob.is_alive = false;
            }
        });
        observe(&mut bot, 2_000);
        assert_eq!(bot.wild.stint_kills, 1);
        assert_eq!(bot.blackboard.get_u32(Key::QuestHubSpotKills), Some(1));
        assert_eq!(bot.blackboard.get_handle(Key::WildFightTarget), None);
        observe(&mut bot, 3_000);
        assert_eq!(bot.wild.stint_kills, 1, "a kill is counted once");
    }

    #[test]
    fn leaving_town_starts_a_fresh_stint() {
        let dwell = ms(cfg().town_dwell_secs);
        let now = 10 * dwell;
        let mut bot = bot(40, Purpose::Town, 0, 0);
        bot.wild.stint_kills = 99;
        update(&mut bot, now);
        assert_eq!(bot.purpose, Purpose::QuestHub);
        assert_eq!(bot.wild.stint_kills, 0);
        assert_eq!(
            bot.last_action_ms, now,
            "a new purpose gets a fresh idle window"
        );
    }

    #[test]
    fn purpose_u32_round_trips() {
        for p in [
            Purpose::QuestHub,
            Purpose::Gather,
            Purpose::Travel,
            Purpose::Town,
        ] {
            assert_eq!(Purpose::from_u32(p.as_u32()), p);
        }
    }

    #[test]
    fn unknown_u32_is_town() {
        assert_eq!(Purpose::from_u32(999), Purpose::Town);
    }
}
