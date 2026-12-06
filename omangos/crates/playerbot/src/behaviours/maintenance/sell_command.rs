//! The commanded vendor pass: `s *` / `sell *` / `sell all` (sell everything the bot can spare),
//! `vendor` / `s gray` (grey junk only) and `s <item>` (one item). The bot walks to the nearest
//! vendor within 30 yards, sells, and tells the requester what it got: `Sold 7 items for 1g 20s`,
//! `Nothing to sell.` or `I need a vendor nearby.`
//!
//! Before this, `s *` looked up an item literally named `*` and `sell *` only sold greys, and only
//! from inside the 5-yard interaction range, both without a word back; a bot standing behind its
//! master at the vendor, or one carrying no greys, simply did nothing.
//!
//! What "everything it can spare" means is old Silvermoon's `sell all`: anything with a sell price
//! that is not a quest item, whose usage is "vendor", plus grey items the bot has no use for, plus,
//! on a player's own character, white items it has no use for (not worn, not an upgrade, not a
//! profession material, not food or a consumable it uses).
//!
//! upstream: greenbots `playerbot/strategy/actions/SellAction.cpp` (`SellAction::Execute`,
//! `SellAllLegacy`), `ChatFilter.cpp` (`sell all` → `s legacy all`).

use crate::bot::settings::SellScope;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{Key, Value};
use crate::engine::bt::{BehaviorLeaf, Bt, NPC_FLAG_VENDOR, approach_and_interact};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::item_usage::ItemUsage;
use playerbot_world::{BotItemPrototype, ItemId, World};

use super::ah_command::money_text;

/// How far the bot looks for a vendor (as its cash-out trip does).
const VENDOR_RANGE: f32 = 30.0;
/// `ITEM_CLASS_QUEST`.
const ITEM_CLASS_QUEST: u32 = 12;
/// `BIND_QUEST_ITEM`.
const BIND_QUEST: u32 = 4;
/// `ITEM_CLASS_WEAPON` / `ITEM_SUBCLASS_WEAPON_FISHING_POLE`.
const ITEM_CLASS_WEAPON: u32 = 2;
const SUBCLASS_FISHING_POLE: u32 = 20;
/// `ITEM_QUALITY_POOR` / `ITEM_QUALITY_NORMAL`.
const QUALITY_POOR: u32 = 0;
const QUALITY_NORMAL: u32 = 1;

/// The `sell_command` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "sell_command",
        // Beside `ah_command` (745): a commanded errand, below the follow leash (750).
        placements: &[(Tree::World, 744)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "SellCommand",
                handler: tick_sell_order,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
        },
    }
}

/// Whether `sell all` sells this bag item. upstream: `SellAllLegacy`'s filter (sell price, not a
/// quest item; usage "vendor", or a grey — or, on a player's own character, a white — the bot has no
/// use for), plus the cash-out guards for quest-bound items and profession tools.
pub(crate) fn sellable_junk(
    item_id: u32,
    proto: &BotItemPrototype,
    usage: ItemUsage,
    own_character: bool,
) -> bool {
    if proto.sell_price == 0
        || proto.class_id == ITEM_CLASS_QUEST
        || proto.bonding == BIND_QUEST
        || (proto.class_id == ITEM_CLASS_WEAPON && proto.sub_class == SUBCLASS_FISHING_POLE)
        || crate::item_usage::is_item_needed_for_skill(item_id, |_| true)
    {
        return false;
    }
    if usage == ItemUsage::Vendor {
        return true;
    }
    let loose = proto.quality == QUALITY_POOR || (proto.quality == QUALITY_NORMAL && own_character);
    loose
        && matches!(
            usage,
            ItemUsage::None | ItemUsage::BadEquip | ItemUsage::Ah | ItemUsage::BrokenAh
        )
}

/// Whether this bag item falls in the order's scope.
fn in_scope<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    scope: SellScope,
    item_id: u32,
    proto: &BotItemPrototype,
) -> bool {
    match scope {
        SellScope::Item(wanted) => item_id == wanted && proto.sell_price > 0,
        SellScope::Grey => proto.quality == QUALITY_POOR && proto.sell_price > 0,
        SellScope::Junk => {
            let usage = crate::item_usage::query_item_usage(ctx, item_id);
            sellable_junk(
                item_id,
                proto,
                usage,
                ctx.interface.self_is_owned_character(),
            )
        }
    }
}

/// Tell the requester how the pass went, on the channel the order came in on.
fn tell<W: World + 'static>(ctx: &mut TickContext<'_, W>, requester: u64, addon: bool, msg: &str) {
    if requester == 0 {
        ctx.interface.say(msg, 0);
    } else if addon {
        ctx.interface.tell_addon(requester, msg);
    } else {
        ctx.interface.whisper(requester, msg);
    }
}

/// Run the standing sell order until its pass ends, then mark it done (by its issue time, so a new
/// order runs again).
fn tick_sell_order<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(order) = ctx.settings.sell_order.as_ref() else {
        return BtResult::Failure;
    };
    let (scope, requester, addon, issued) =
        (order.scope, order.requester, order.addon, order.issued_ms);
    if ctx.blackboard.get_u64(Key::SellOrderDoneMs) == Some(issued) {
        return BtResult::Failure;
    }
    let finish = |ctx: &mut TickContext<'_, W>, msg: Option<&str>| {
        ctx.blackboard.set(Key::SellOrderDoneMs, Value::U64(issued));
        if let Some(msg) = msg {
            tell(ctx, requester, addon, msg);
        }
    };

    // Each stack is sold on its own (the sell verb takes the first stack of an entry, so the same
    // entry listed twice sells both stacks in turn).
    let to_sell: Vec<(u32, u32)> = ctx
        .interface
        .bot_get_inventory()
        .iter()
        .filter_map(|item| {
            let proto = crate::itempool::host::prototype(item.item_id)?;
            in_scope(ctx, scope, item.item_id, &proto).then(|| {
                (
                    item.item_id,
                    proto.sell_price.saturating_mul(item.count.max(1)),
                )
            })
        })
        .collect();
    if to_sell.is_empty() {
        let msg = match scope {
            SellScope::Item(_) => "I don't have that item in my bags, or a vendor won't buy it.",
            _ => "Nothing to sell.",
        };
        finish(ctx, Some(msg));
        return BtResult::Failure;
    }

    let nearest = ctx
        .interface
        .get_nearby_npcs(VENDOR_RANGE, NPC_FLAG_VENDOR)
        .iter()
        .copied()
        .min_by(|&a, &b| {
            ctx.interface
                .unit_distance(a)
                .total_cmp(&ctx.interface.unit_distance(b))
        });
    let Some(vendor) = nearest else {
        finish(ctx, Some("I need a vendor nearby."));
        return BtResult::Failure;
    };

    let mut outcome: Option<(u32, u32)> = None;
    let result = approach_and_interact(ctx, vendor, |ctx| {
        let (mut sold, mut value) = (0u32, 0u32);
        for (item_id, worth) in to_sell {
            if ctx.interface.sell_item(ItemId(item_id)) {
                sold += 1;
                value = value.saturating_add(worth);
            }
        }
        outcome = Some((sold, value));
        if sold == 0 {
            BtResult::Failure
        } else {
            BtResult::Success
        }
    });
    if result == BtResult::Running {
        return result;
    }
    let msg = match outcome {
        Some((0, _)) => "I couldn't sell anything here.".to_owned(),
        Some((sold, value)) => format!(
            "Sold {sold} {} for {}",
            if sold == 1 { "item" } else { "items" },
            money_text(value)
        ),
        None => "I can't reach the vendor.".to_owned(),
    };
    finish(ctx, Some(&msg));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proto(class_id: u32, quality: u32, sell_price: u32) -> BotItemPrototype {
        BotItemPrototype {
            class_id,
            quality,
            sell_price,
            ..BotItemPrototype::default()
        }
    }

    #[test]
    fn grey_junk_sells() {
        assert!(sellable_junk(
            1,
            &proto(15, QUALITY_POOR, 10),
            ItemUsage::None,
            false
        ));
    }

    #[test]
    fn vendor_usage_sells_at_any_quality() {
        assert!(sellable_junk(
            1,
            &proto(4, 2, 500),
            ItemUsage::Vendor,
            false
        ));
    }

    #[test]
    fn unused_whites_sell_only_on_an_own_character() {
        let cloth = proto(7, QUALITY_NORMAL, 150);
        assert!(sellable_junk(1, &cloth, ItemUsage::Ah, true));
        assert!(!sellable_junk(1, &cloth, ItemUsage::Ah, false));
    }

    #[test]
    fn what_the_bot_uses_is_kept() {
        for usage in [
            ItemUsage::Use,
            ItemUsage::Equip,
            ItemUsage::Skill,
            ItemUsage::Keep,
            ItemUsage::Quest,
        ] {
            assert!(!sellable_junk(
                1,
                &proto(0, QUALITY_NORMAL, 50),
                usage,
                true
            ));
        }
    }

    #[test]
    fn unsellable_and_quest_items_are_kept() {
        assert!(!sellable_junk(
            1,
            &proto(15, QUALITY_POOR, 0),
            ItemUsage::None,
            true
        ));
        assert!(!sellable_junk(
            1,
            &proto(ITEM_CLASS_QUEST, QUALITY_NORMAL, 10),
            ItemUsage::None,
            true
        ));
    }

    #[test]
    fn green_gear_without_vendor_usage_is_kept() {
        assert!(!sellable_junk(
            1,
            &proto(4, 2, 500),
            ItemUsage::BadEquip,
            true
        ));
    }
}
