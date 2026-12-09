//! Town-services behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs` monolith
//! split).
//!
//! In-town errand leaves: collect mail, learn trainer spells, apply a talent build, vendor junk +
//! smart-destroy, repair gear, restock ammo, and turn in a completed quest. Byte-identical: the items
//! move verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{ItemId, World};

use super::{
    ERRAND_RANGE, NPC_FLAG_QUESTGIVER, NPC_FLAG_REPAIR, NPC_FLAG_VENDOR, NPC_INTERACT_DWELL_MS,
    approach_and_interact, interaction_dwell_done, qtrace, say_quest_done,
};

// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/CheckMailAction.cpp
// [CheckMailAction::Execute]
pub(crate) fn tick_check_mail<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let summary = ctx.interface.bot_mail_summary();
    if summary.total_mails == 0 {
        return BtResult::Failure;
    }
    // A bot does NOT pocket mail sent to it: it returns any item a real player mailed it straight
    // back to that player (no mailbox needed). upstream `CheckMailAction::ProcessMail`.
    if ctx.interface.bot_mail_return_to_sender() {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

pub(crate) fn tick_vendor<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::bot::purpose::Purpose;
    use crate::engine::blackboard::Key;
    let in_town_purpose =
        Purpose::from_u32(ctx.blackboard.get_u32(Key::BotPurpose).unwrap_or(0)) == Purpose::Town;
    let range = if in_town_purpose { 150.0 } else { 30.0 };
    let npcs = ctx.interface.get_nearby_npcs(range, NPC_FLAG_VENDOR);
    if let Some(vendor) = super::first_reachable_npc(ctx, &npcs) {
        return approach_and_interact(ctx, vendor, move |ctx| {
            ctx.interface.sell_grey_items();
            // Finish a selling trip right at the village vendor we passed (e.g. Bloodhoof or Camp
            // Taurajo) instead of keeping a stale capital travel leg alive.
            if in_town_purpose {
                crate::travel::planner::clear_travel_dest(ctx.blackboard);
            }
            BtResult::Success
        });
    }
    BtResult::Failure
}

/// `Bt::SmartDestroyJunk`. When bags are critically full (≥ 90% used), destroy the most expendable
/// items to make room — gated like `SmartDestroyItemAction`: a bot with a real master / in a real
/// guild only destroys greys; an autonomous bot destroys by item-usage priority
/// ([`crate::item_usage::destroy_priority`]). upstream: `SmartDestroyItemAction::Execute`.
pub(crate) fn tick_smart_destroy<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    /// Bags are "critically full" at this percent used.
    const FULL_PCT: u8 = 90;
    /// `ITEM_QUALITY_POOR` (grey).
    const QUALITY_POOR: u8 = 0;

    if discard_surplus_thrown(ctx) {
        return BtResult::Success;
    }
    if ctx.interface.bot_bag_space_pct() < FULL_PCT {
        return BtResult::Failure;
    }
    let only_gray =
        ctx.interface.factory_has_real_player_master() || ctx.interface.factory_is_in_real_guild();
    if !only_gray && discard_orphaned_quest_items(ctx) {
        return BtResult::Success;
    }
    let inventory = ctx.interface.bot_get_inventory();
    let mut destroyed = false;

    // Destroy `item_id`, mark progress, and report whether bags are now under the threshold.
    let destroy = |ctx: &mut TickContext<'_, W>, item_id: u32, destroyed: &mut bool| -> bool {
        if ctx.interface.destroy_item(playerbot_world::ItemId(item_id)) {
            *destroyed = true;
        }
        ctx.interface.bot_bag_space_pct() < FULL_PCT
    };

    if only_gray {
        for item in &inventory {
            if item.quality == QUALITY_POOR && destroy(ctx, item.item_id, &mut destroyed) {
                break;
            }
        }
        return if destroyed {
            BtResult::Success
        } else {
            BtResult::Failure
        };
    }

    // Autonomous: destroy by item-usage priority until there is room again.
    let should_get_money = ctx.self_level() > 6
        && crate::item_usage::query_free_money_for(ctx, crate::budget::NeedMoneyFor::Ammo) == 0;
    let can_sell = ctx.interface.has_sellable_items();
    let priority = crate::item_usage::destroy_priority(can_sell, should_get_money);

    'outer: for usage in priority {
        for item in &inventory {
            if crate::item_usage::query_item_usage(ctx, item.item_id) == usage
                && destroy(ctx, item.item_id, &mut destroyed)
            {
                break 'outer;
            }
        }
    }
    if destroyed {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// `ITEM_CLASS_QUEST` / `BIND_QUEST_ITEM`.
const ITEM_CLASS_QUEST: u32 = 12;
const BIND_QUEST_ITEM: u32 = 4;

/// Discards one orphaned quest item (`ITEM_CLASS_QUEST` or `BIND_QUEST_ITEM`, unsellable, not
/// needed by any active quest in the bot's log) so leftover quest items (e.g. Taming Rods,
/// Containment Coffers, Empty Waterskins) don't permanently clog autonomous bots' bags.
fn discard_orphaned_quest_items<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> bool {
    let inventory = ctx.interface.bot_get_inventory();
    for item in &inventory {
        let Some(proto) = crate::itempool::host::prototype(item.item_id) else {
            continue;
        };
        if (proto.class_id != ITEM_CLASS_QUEST && proto.bonding != BIND_QUEST_ITEM)
            || proto.sell_price > 0
            || proto.start_quest != 0
        {
            continue;
        }
        if crate::item_usage::query_item_usage(ctx, item.item_id)
            == crate::item_usage::ItemUsage::None
            && !crate::item_usage::query_item_needed_for_quest(ctx, item.item_id, true)
        {
            return ctx
                .interface
                .destroy_item(playerbot_world::ItemId(item.item_id));
        }
    }
    false
}

/// `ITEM_CLASS_WEAPON` / `ITEM_SUBCLASS_WEAPON_THROWN`.
const ITEM_CLASS_WEAPON: u32 = 2;
const WEAPON_THROWN: u32 = 16;

/// Whether `item_id` is a thrown weapon (throwing knives, daggers and axes).
fn is_thrown_weapon(item_id: u32) -> bool {
    crate::itempool::host::prototype(item_id).is_some_and(|proto| {
        proto.class_id == ITEM_CLASS_WEAPON && proto.sub_class == WEAPON_THROWN
    })
}

/// How many thrown weapons of any kind the bot carries in its bags.
fn thrown_carried<W: World + ?Sized>(world: &W) -> u32 {
    world
        .bot_get_inventory()
        .iter()
        .filter(|item| is_thrown_weapon(item.item_id))
        .map(|item| item.count.max(1))
        .sum()
}

/// Silvermoon: once its bags fill past the town-trip mark (80%), a bot carrying thrown weapons of
/// more than one kind throws away one stack of a kind it holds least of. Ammo restock bought a new
/// kind each time the level's pick changed and counted only that kind, and vendors pay nothing for
/// them, so they piled up until the bags were full and the bot shuttled to an Ironforge vendor for
/// good with nothing to sell (Khurruth, level 23: 30 stacks of five kinds, Dec 6).
fn discard_surplus_thrown<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> bool {
    /// The bag fill at which a bot heads to town to empty them (`has_pressing_town_need`).
    const TOWN_TRIP_PCT: u8 = 80;
    if ctx.interface.bot_bag_space_pct() <= TOWN_TRIP_PCT
        || ctx.interface.factory_has_real_player_master()
        || ctx.interface.self_is_owned_character()
    {
        return false;
    }
    let mut kinds: Vec<(u32, u32)> = Vec::new();
    let inventory = ctx.interface.bot_get_inventory();
    for item in &inventory {
        if !is_thrown_weapon(item.item_id) {
            continue;
        }
        match kinds.iter_mut().find(|(id, _)| *id == item.item_id) {
            Some((_, count)) => *count = count.saturating_add(item.count.max(1)),
            None => kinds.push((item.item_id, item.count.max(1))),
        }
    }
    if kinds.len() < 2 {
        return false;
    }
    let Some(&(least, _)) = kinds.iter().min_by_key(|(_, count)| *count) else {
        return false;
    };
    ctx.interface.destroy_item(ItemId(least))
}

pub(crate) fn tick_repair<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    // A repairer within 60 yards is worth the walk. upstream: greenbots
    // `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonRepairNearby]` (the 60-yard search)
    // Nothing to pay with, nothing to walk over for. upstream: `[SilvermoonRepairNearby]`
    // (`!bot->GetMoney()`). Silvermoon goes further: a bot that can't pay for even one piece
    // doesn't walk over either, or a broke bot with broken gear walks there to mend nothing
    // (`policy::can_pay_repair_bill`).
    if !crate::bot::policy::can_pay_repair_bill(&*ctx.interface) {
        return BtResult::Failure;
    }
    let npcs = ctx.interface.get_nearby_npcs(60.0, NPC_FLAG_REPAIR);
    if let Some(vendor) = super::first_reachable_npc(ctx, &npcs) {
        return approach_and_interact(ctx, vendor, |ctx| {
            use crate::engine::blackboard::{Key, Value};
            note_repair_visit(ctx);
            ctx.interface.repair_all();
            // A repair clears the death-count accumulator. upstream: `RepairAllAction` resets the
            // `"death count"` AI value to 0.
            ctx.blackboard.set(Key::DeathCount, Value::U32(0));
            BtResult::Success
        });
    }
    BtResult::Failure
}

/// Note a repair visit: it spends what the bot has, worst-off gear first, so a bot that still has
/// failing gear afterwards left short of money, and its next repair trip waits
/// ([`crate::bot::policy::can_repair`]). The money it is left with is not known until the repair
/// applies; a short repair spends it all, so the note says 0. upstream: greenbots
/// `silvermoon::NoteRepairVisit`.
fn note_repair_visit<W: World + 'static>(ctx: &mut TickContext<'_, W>) {
    use crate::engine::blackboard::{Key, Value};
    ctx.blackboard
        .set(Key::RepairVisitMs, Value::U64(ctx.server_time_ms));
    ctx.blackboard.set(Key::RepairVisitMoney, Value::U32(0));
}

/// Work out which ammo to buy and how much, or `None` when restock isn't
/// needed (non-ammo class, no ranged weapon, no suitable ammo, or still
/// well-stocked). Mirrors the factory `InitAmmo` policy so runtime top-ups
/// and character generation agree on counts.
pub(crate) fn ammo_restock_plan<W: World + 'static>(
    ctx: &TickContext<'_, W>,
) -> Option<crate::factory::ammo::RestockPlan> {
    ammo_plan_for(&*ctx.interface, ctx.self_class_id(), ctx.self_level())
}

/// [`ammo_restock_plan`] for any view of the bot (the tick's `BotState` too).
pub(crate) fn ammo_plan_for<W: World + ?Sized>(
    world: &W,
    class_id: u8,
    level: u8,
) -> Option<crate::factory::ammo::RestockPlan> {
    crate::factory::ammo::restock_plan(
        class_id,
        u32::from(level),
        world.bot_equipped_ranged_subclass(),
        world.bot_current_ammo_id(),
        |lvl, sub| world.factory_pick_ammo_for_level(lvl, sub),
        // Thrown weapons count all kinds together: counting only the level's current pick bought
        // a fresh 1,000 of each new kind (`discard_surplus_thrown`).
        |entry| {
            if is_thrown_weapon(entry) {
                thrown_carried(world)
            } else {
                world.item_count_in_bags(ItemId(entry))
            }
        },
    )
}

/// [`ammo_plan_for`] filled to the full count whatever the bot holds: the `maintenance` command.
pub(crate) fn ammo_fill_for<W: World + ?Sized>(
    world: &W,
    class_id: u8,
    level: u8,
) -> Option<crate::factory::ammo::RestockPlan> {
    crate::factory::ammo::fill_plan(
        class_id,
        u32::from(level),
        world.bot_equipped_ranged_subclass(),
        world.bot_current_ammo_id(),
        |lvl, sub| world.factory_pick_ammo_for_level(lvl, sub),
        |entry| {
            if is_thrown_weapon(entry) {
                thrown_carried(world)
            } else {
                world.item_count_in_bags(ItemId(entry))
            }
        },
    )
}

/// How many lots of `lot` rounds to buy toward `rounds` at `price` a lot with `spendable` copper:
/// as many as are wanted and paid for, never none (the vendor was picked as one the bot can pay).
pub(crate) fn ammo_lots(rounds: u32, lot: u32, spendable: u32, price: u32) -> u32 {
    rounds
        .div_ceil(lot.max(1))
        .min(spendable / price.max(1))
        .max(1)
}

/// How long an ammo trip stays off once no vendor in town sold the bot its ammo.
const AMMO_FUTILE_MS: u64 = 30 * 60 * 1_000;

/// Whether the bot is out of ammo for its bow, gun, crossbow or thrown weapon (less than one stack
/// of 200 left) and has the money for a stack of it once its repair bill is paid: a town trip for
/// ammo, ranked with the repair and the full bags. Not while an earlier visit found no vendor
/// selling it ([`crate::engine::blackboard::Key::AmmoFutileUntilMs`]).
///
/// S (Dec 6): ammo "should be in their prio to get if they dont have it (on a class that can)
/// after they can afford repair".
pub(crate) fn ammo_trip_due<W: World + ?Sized>(
    world: &W,
    board: &crate::engine::blackboard::Blackboard,
    class_id: u8,
    level: u8,
    now_ms: u64,
) -> bool {
    use crate::factory::ammo::AMMO_STACK;
    // No ammo vendor in reach last time, or no in-town service the travel chooser could use
    // (`Key::ServiceFutileUntilMs`): no trip for now, or the bot would hold the town visit open for
    // an errand it cannot run.
    let futile = |key| board.get_u64(key).is_some_and(|until| now_ms < until);
    if futile(crate::engine::blackboard::Key::AmmoFutileUntilMs)
        || futile(crate::engine::blackboard::Key::ServiceFutileUntilMs)
    {
        return false;
    }
    let Some(plan) = ammo_plan_for(world, class_id, level) else {
        return false;
    };
    // Thrown weapons live in the equipped ranged slot (which `bot_get_inventory()` does not list)
    // and only disappear from that slot once the last charge is thrown. While a Rogue or Warrior
    // still has a thrown weapon equipped (e.g. Cavol's 175 Keen Throwing Knives), never pull them
    // back to town on an emergency ammo trip — `tick_restock_ammo` still tops them up in passing
    // whenever they stand near a vendor that stocks them.
    if !plan.load_as_ammo && world.bot_equipped_ranged_subclass() == WEAPON_THROWN {
        return false;
    }
    let full = (5 + u32::from(level) / 10) * AMMO_STACK;
    if plan.quantity < full {
        return false; // at least one stack left
    }
    let lot_price = crate::itempool::host::prototype(plan.entry)
        .and_then(|proto| u32::try_from(proto.buy_price).ok())
        .unwrap_or(0);
    let money = world.bot_get_money();
    money > world.bot_repair_bill() && money - world.bot_repair_bill() >= lot_price
}

/// Buy ammo at a vendor in reach when it runs low.
///
/// Ammo comes after the repair: only money beyond the current repair bill buys it (S, Dec 6:
/// "after they can afford repair"), as many 200-round lots as that pays for, up to the restock.
/// A vendor sells ammo by the lot (`buy_count`, 200), and the buy takes lots: asking for the
/// restock's rounds asked for up to 255 lots, which no bot under 25 silver could pay, so the buy was
/// refused and the quiver stayed empty (Dec 6: 96 of 130 random-bot hunters carried none).
///
/// While an ammo trip is due ([`ammo_trip_due`]) the bot looks for an ammo vendor across the town
/// ([`ERRAND_RANGE`]), not only beside it; a bot standing in town that finds none it can pay stops
/// asking for the trip for [`AMMO_FUTILE_MS`].
pub(crate) fn tick_restock_ammo<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key, Value};
    /// How far a bot looks for an ammo vendor when it is not on an ammo trip.
    const NEARBY_VENDOR_RANGE: f32 = 30.0;
    let Some(plan) = ammo_restock_plan(ctx) else {
        return BtResult::Failure;
    };
    let (ammo_id, rounds, load_as_ammo) = (plan.entry, plan.quantity, plan.load_as_ammo);
    let now = ctx.server_time_ms;
    let trip = ammo_trip_due(
        &*ctx.interface,
        ctx.blackboard,
        ctx.self_class_id(),
        ctx.self_level(),
        now,
    );
    let money = ctx.interface.bot_get_money();
    let spendable = money.saturating_sub(ctx.interface.bot_repair_bill());
    // When a bow/gun quiver is completely empty, allow an emergency 1–2 lot refill from raw money
    // even if a large repair bill is still pending: 200–400 arrows cost a few copper/silver and
    // let a hunter actually kill mobs to earn the rest of its repair bill.
    let empty_quiver = load_as_ammo && ctx.interface.item_count_in_bags(ItemId(ammo_id)) == 0;
    let lot = crate::itempool::host::prototype(ammo_id)
        .map_or(crate::factory::ammo::AMMO_STACK, |proto| {
            proto.buy_count.max(1)
        });
    let range = if trip {
        ERRAND_RANGE
    } else {
        NEARBY_VENDOR_RANGE
    };
    let vendors: Vec<u64> = ctx
        .interface
        .get_nearby_npcs(range, NPC_FLAG_VENDOR)
        .iter()
        .copied()
        .collect();
    let has_vendors = !vendors.is_empty();
    // Only approach a vendor that actually stocks this ammo (and that the bot can afford), so a
    // bot never walks up to a bread/armor vendor and triggers "The item was not found.".
    let stocking_vendor = vendors.into_iter().find_map(|vendor| {
        if super::npc_blacklisted(ctx, vendor) {
            return None;
        }
        ctx.interface
            .vendor_item_price(vendor, ammo_id)
            .and_then(|price| {
                if spendable >= price {
                    Some((vendor, price, spendable))
                } else if empty_quiver && money >= price {
                    Some((vendor, price, money.min(price.saturating_mul(2))))
                } else {
                    None
                }
            })
    });
    let Some((vendor, price, budget)) = stocking_vendor else {
        if trip
            && (crate::behaviours::free_time::rpg_town::in_town(ctx) || has_vendors)
            && ctx.blackboard.get_vec3(Key::TravelDest).is_none()
        {
            ctx.blackboard.set(
                Key::AmmoFutileUntilMs,
                Value::U64(now.saturating_add(AMMO_FUTILE_MS)),
            );
            ctx.monitor(format_args!(
                "AMMO: no vendor in town sells {ammo_id} for {spendable} copper — no ammo trip for now"
            ));
        }
        return BtResult::Failure;
    };
    let lots = ammo_lots(rounds, lot, budget, price);
    approach_and_interact(ctx, vendor, move |ctx| {
        if ctx.interface.buy_from_vendor(ammo_id, lots) {
            // A thrown weapon is carried, not loaded: `Player::CanUseAmmo` refuses anything
            // that is not `INVTYPE_AMMO`. See `factory::ammo::loads_into_ammo_slot`.
            if load_as_ammo {
                ctx.interface.bot_set_ammo(ammo_id);
            }
            ctx.monitor(format_args!(
                "AMMO: bought {lots} lot(s) of {ammo_id} for {} copper",
                price.saturating_mul(lots)
            ));
            BtResult::Success
        } else {
            BtResult::Failure
        }
    })
}

/// Park a quest whose turn-in the NPC keeps rejecting, so the bot stops looping.
fn turn_in_cooldown<W: World + 'static>(ctx: &mut TickContext<'_, W>, quest_id: u32, now: u64) {
    use crate::engine::blackboard::{Key, Value};
    let idx = ctx.blackboard.get_u32(Key::TurnInCdIdx).unwrap_or(0) % 3;
    let (kq, km) = match idx {
        0 => (Key::TurnInCdQ0, Key::TurnInCdMs0),
        1 => (Key::TurnInCdQ1, Key::TurnInCdMs1),
        _ => (Key::TurnInCdQ2, Key::TurnInCdMs2),
    };
    ctx.blackboard.set(kq, Value::U32(quest_id));
    ctx.blackboard
        .set(km, Value::U64(now.saturating_add(120_000)));
    ctx.blackboard
        .set(Key::TurnInCdIdx, Value::U32((idx + 1) % 3));
}

/// True if `quest_id` is in a non-expired turn-in cooldown slot.
pub(crate) fn turn_in_on_cooldown<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    quest_id: u32,
    now: u64,
) -> bool {
    use crate::engine::blackboard::Key;
    const SLOTS: [(Key, Key); 3] = [
        (Key::TurnInCdQ0, Key::TurnInCdMs0),
        (Key::TurnInCdQ1, Key::TurnInCdMs1),
        (Key::TurnInCdQ2, Key::TurnInCdMs2),
    ];
    SLOTS.iter().any(|&(kq, km)| {
        matches!(
            (ctx.blackboard.get_u32(kq), ctx.blackboard.get_u64(km)),
            (Some(q), Some(until)) if q == quest_id && now < until
        )
    })
}

pub(crate) fn tick_turn_in_quest<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let now = ctx.server_time_ms;
    let complete: Vec<u32> = {
        let quests = ctx.interface.get_quest_log();
        quests
            .iter()
            .filter(|q| q.complete && !turn_in_on_cooldown(ctx, q.quest_id, now))
            .map(|q| q.quest_id)
            .collect()
    };
    if complete.is_empty() {
        return BtResult::Failure;
    }

    let npcs = ctx
        .interface
        .get_nearby_npcs(ERRAND_RANGE, NPC_FLAG_QUESTGIVER);
    // Find ANY (nearby npc, complete quest) pair where the npc actually accepts
    // that quest's turn-in — not just the first complete quest, and not the
    // nearest giver. A bot often holds several completed quests whose turn-in
    // NPCs are scattered; checking only the first one means standing right next
    // to a valid turn-in NPC for a *different* completed quest never fires, and
    // the bot oscillates. Match the right (npc, quest) so it always hands in.
    let pair = npcs.iter().copied().find_map(|n| {
        complete
            .iter()
            .copied()
            .find(|&q| ctx.interface.npc_can_turn_in_quest(n, q))
            .map(|q| (n, q))
    });
    if let Some((npc, quest_id)) = pair {
        const TURN_IN_RANGE: f32 = 10.0;
        use crate::engine::blackboard::{Key, Value};
        qtrace(ctx, &format!("turning in quest {quest_id} at nearby npc"));

        // Hand in from a RELAXED range with line-of-sight. Some turn-in NPCs are
        // unreachable within the strict 5y interact range — most notably "Captured"
        // prisoners behind bars (e.g. the Scarlet Zealot in the Gallow's End
        // cellar for quest 407): a player turns them in THROUGH the bars, but the
        // bot can't path inside the cage, so the old approach_and_interact (move
        // to <5y, then interact) oscillated forever and never handed in.
        // CB_TurnInQuest needs neither an open gossip nor a hard 5y, so a direct
        // hand-in at <=10y with LOS works and matches what the player does.
        let dist = ctx.interface.unit_distance(npc);
        if dist <= TURN_IN_RANGE && ctx.interface.has_los(npc) {
            // Pause a beat at the NPC before handing in, like a real player.
            if !interaction_dwell_done(ctx, npc, NPC_INTERACT_DWELL_MS) {
                ctx.interface.stop_moving();
                return BtResult::Running;
            }
            ctx.blackboard.clear(Key::TurnInTryQ);
            if ctx.interface.turn_in_quest(npc, quest_id) {
                crate::log_info!("QUEST: bot {} turned in quest {}", ctx.bot_handle, quest_id);
                say_quest_done(ctx, quest_id);
                return BtResult::Success;
            }
            // Reached it but the core rejected the hand-in (CanRewardQuest false,
            // e.g. a deliver-item it no longer has) — park it and move on.
            turn_in_cooldown(ctx, quest_id, now);
            return BtResult::Failure;
        }

        // Out of range / no LOS — walk toward the NPC, but PARK the quest if we
        // can't get there within ~10s (genuinely unreachable) so the bot stops
        // looping and works its other quests.
        if ctx.interface.move_to(
            ctx.interface.unit_position(npc).x,
            ctx.interface.unit_position(npc).y,
            ctx.interface.unit_position(npc).z,
        ) {
            let same = ctx.blackboard.get_u32(Key::TurnInTryQ) == Some(quest_id);
            let since = ctx.blackboard.get_u64(Key::TurnInTryMs).unwrap_or(now);
            if same && now.saturating_sub(since) > 10_000 {
                turn_in_cooldown(ctx, quest_id, now);
                ctx.blackboard.clear(Key::TurnInTryQ);
                return BtResult::Failure;
            }
            if !same {
                ctx.blackboard.set(Key::TurnInTryQ, Value::U32(quest_id));
                ctx.blackboard.set(Key::TurnInTryMs, Value::U64(now));
            }
            return BtResult::Running;
        }
        // Can't path there at all — park and move on.
        turn_in_cooldown(ctx, quest_id, now);
        ctx.blackboard.clear(Key::TurnInTryQ);
        return BtResult::Failure;
    }
    qtrace(
        ctx,
        &format!(
            "have {} complete quest(s), {} nearby questgiver(s), none can turn in",
            complete.len(),
            npcs.len()
        ),
    );
    BtResult::Failure
}
