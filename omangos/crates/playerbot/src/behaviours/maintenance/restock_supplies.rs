//! Buy food (and water, for a mana user) with the bot's own money when it runs low and a vendor that
//! sells some is near. Silvermoon bots get no free consumables (the `item` cheat is off), so without
//! this they ran dry after their first few fights and rested on natural regen.
//!
//! The rules are Silvermoon's: a mana user wants a stack of water and half a stack of food, anyone
//! else a stack of food; it shops when under a quarter of that; it spends at most a tenth of its
//! money per hour on supplies, and never the money its full repair would cost. Only the vendor's
//! unlimited, unconditional rows are bought, the best tier the bot's level allows, then cheapest.
//! Gated on the same `AutoVendor` setting as selling and ammo.
//!
//! upstream: greenbots `playerbot/silvermoon/Recovery.cpp` `[SilvermoonBuySupplies]`,
//! `[SilvermoonSupplies]`, `[SilvermoonSupplyBudget]`

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{Key, Value};
use crate::engine::bt::{BehaviorLeaf, Bt, NPC_FLAG_VENDOR, Setting, approach_and_interact};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// Spell category of food. upstream: `IsFood` (`Spells[0].SpellCategory == 11`).
pub(crate) const CATEGORY_FOOD: u32 = 11;
/// Spell category of drink. upstream: `IsWater` (`Spells[0].SpellCategory == 59`).
pub(crate) const CATEGORY_DRINK: u32 = 59;
/// One stack, the unit of what a bot wants to carry. upstream: `STACK`.
const STACK: u32 = 20;
/// How far the bot looks for a vendor. upstream: the 30-yard unit search.
const VENDOR_RANGE: f32 = 30.0;
/// The budget window. upstream: `SilvermoonSupplyBudget` (per hour).
const HOUR_MS: u64 = 60 * 60 * 1000;

/// The `restock_supplies` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "restock_supplies",
        // Right after the ammo restock: both are "buy what you burn" vendor errands.
        placements: &[(Tree::Maintenance, 61)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "restock_supplies",
                handler: restock_supplies,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .when(Bt::SettingEnabled(Setting::AutoVendor))
            // upstream: at most once a minute.
            .every(60_000)
        },
    }
}

/// What a bot carries and wants. upstream: `SilvermoonSupplyNeed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SupplyNeed {
    pub food: u32,
    pub water: u32,
    pub food_wanted: u32,
    pub water_wanted: u32,
}

impl SupplyNeed {
    /// A mana user wants a stack of water and half a stack of food, anyone else a stack of food.
    /// upstream: `SilvermoonSupplies`.
    pub(crate) fn new(food: u32, water: u32, uses_mana: bool) -> Self {
        Self {
            food,
            water,
            food_wanted: if uses_mana { STACK / 2 } else { STACK },
            water_wanted: if uses_mana { STACK } else { 0 },
        }
    }

    /// Shopping is due below a quarter of what it wants. upstream: `need.low`.
    pub(crate) fn low(&self) -> bool {
        self.food * 4 < self.food_wanted || self.water * 4 < self.water_wanted
    }
}

/// One vendor offer: `(item, buy_count, buy_price)` per purchase click.
type Offer = (u32, u32, u32);

/// The clicks to buy, as `(item, clicks, cost)`: water first for a mana user, then food, each topped
/// up to what the bot wants and capped by what is left of `budget`.
/// upstream: the purchase loop of `SilvermoonBuySupplies`.
pub(crate) fn plan_supply_buys(
    need: SupplyNeed,
    water: Option<Offer>,
    food: Option<Offer>,
    budget: u32,
) -> Vec<(u32, u32, u32)> {
    let mut left = budget;
    let mut plan = Vec::new();
    let orders = [
        (water, need.water_wanted.saturating_sub(need.water)),
        (food, need.food_wanted.saturating_sub(need.food)),
    ];
    for (offer, missing) in orders {
        let Some((item, buy_count, price)) = offer else {
            continue;
        };
        if missing == 0 {
            continue;
        }
        let lot = buy_count.max(1);
        let price = price.max(1);
        let clicks = missing.div_ceil(lot).min(left / price);
        if clicks == 0 {
            continue;
        }
        let cost = clicks * price;
        left -= cost;
        plan.push((item, clicks, cost));
    }
    plan
}

/// Copper the bot may still spend on supplies: a tenth of its money per hour in all, and never the
/// cost of a full repair. upstream: `SilvermoonSupplyBudget` + `SilvermoonSpendable`.
fn supply_budget<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> u32 {
    let now = ctx.server_time_ms;
    let window_open = ctx
        .blackboard
        .get_u64(Key::SupplyHourStartMs)
        .is_some_and(|start| now.saturating_sub(start) < HOUR_MS);
    if !window_open {
        ctx.blackboard.set(Key::SupplyHourStartMs, Value::U64(now));
        ctx.blackboard.set(Key::SupplySpentCopper, Value::U32(0));
    }
    let spent = ctx.blackboard.get_u32(Key::SupplySpentCopper).unwrap_or(0);
    let money = ctx.interface.bot_get_money();
    let hourly_left = (money.saturating_add(spent) / 10).saturating_sub(spent);
    let spendable = money.saturating_sub(ctx.interface.bot_max_repair_cost());
    hourly_left.min(spendable)
}

/// Buy supplies at the first vendor in reach that sells something the bot needs.
/// upstream: greenbots `playerbot/silvermoon/Recovery.cpp` `[SilvermoonBuySupplies]`
fn restock_supplies<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.self_on_taxi() {
        return BtResult::Failure;
    }
    let uses_mana = ctx.self_power_type() == 0;
    let need = SupplyNeed::new(
        ctx.interface.food_drink_count(CATEGORY_FOOD),
        if uses_mana {
            ctx.interface.food_drink_count(CATEGORY_DRINK)
        } else {
            0
        },
        uses_mana,
    );
    if !need.low() {
        return BtResult::Failure;
    }
    let budget = supply_budget(ctx);
    if budget == 0 {
        return BtResult::Failure;
    }
    let vendors: Vec<u64> = ctx
        .interface
        .get_nearby_npcs(VENDOR_RANGE, NPC_FLAG_VENDOR)
        .iter()
        .copied()
        .collect();
    for vendor in vendors {
        if crate::engine::bt::npc_blacklisted(ctx, vendor) {
            continue;
        }
        let water = if uses_mana {
            ctx.interface.vendor_food_drink(vendor, CATEGORY_DRINK)
        } else {
            None
        };
        let food = ctx.interface.vendor_food_drink(vendor, CATEGORY_FOOD);
        let plan = plan_supply_buys(need, water, food, budget);
        if plan.is_empty() {
            continue;
        }
        return approach_and_interact(ctx, vendor, move |ctx| {
            let mut spent = 0u32;
            for (item, clicks, cost) in plan {
                if ctx.interface.buy_from_vendor(item, clicks) {
                    spent = spent.saturating_add(cost);
                }
            }
            if spent == 0 {
                return BtResult::Failure;
            }
            let total = ctx
                .blackboard
                .get_u32(Key::SupplySpentCopper)
                .unwrap_or(0)
                .saturating_add(spent);
            ctx.blackboard
                .set(Key::SupplySpentCopper, Value::U32(total));
            ctx.monitor(format_args!(
                "SUPPLIES: bought food/water for {spent} copper (had {} food, {} water)",
                need.food, need.water
            ));
            BtResult::Success
        });
    }
    BtResult::Failure
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mana_user_wants_water_and_half_a_stack_of_food() {
        let need = SupplyNeed::new(0, 0, true);
        assert_eq!((need.food_wanted, need.water_wanted), (10, 20));
        let need = SupplyNeed::new(0, 0, false);
        assert_eq!((need.food_wanted, need.water_wanted), (20, 0));
    }

    #[test]
    fn shopping_starts_below_a_quarter() {
        assert!(SupplyNeed::new(4, 0, false).low());
        assert!(!SupplyNeed::new(5, 0, false).low());
        assert!(SupplyNeed::new(10, 4, true).low());
        assert!(!SupplyNeed::new(3, 5, true).low());
    }

    #[test]
    fn water_comes_first_and_the_budget_caps_the_rest() {
        // Needs 20 water and 10 food; water sells 5 a click at 25c, food 5 a click at 25c.
        let need = SupplyNeed::new(0, 0, true);
        let plan = plan_supply_buys(need, Some((159, 5, 25)), Some((4540, 5, 25)), 125);
        assert_eq!(plan, vec![(159, 4, 100), (4540, 1, 25)]);
    }

    #[test]
    fn no_money_buys_nothing() {
        let need = SupplyNeed::new(0, 0, false);
        assert!(plan_supply_buys(need, None, Some((4540, 5, 25)), 24).is_empty());
    }

    #[test]
    fn a_full_bag_buys_nothing() {
        let need = SupplyNeed::new(20, 0, false);
        assert!(plan_supply_buys(need, None, Some((4540, 5, 25)), 10_000).is_empty());
    }
}
