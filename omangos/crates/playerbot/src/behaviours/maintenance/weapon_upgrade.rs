//! Weapon upgrade: a melee or hunter bot whose main hand is a one-hander (or empty) buys the best
//! plain vendor one-hander it can use when that does at least 1.5 times the damage per second, for
//! at most 70% of its spending money (never the money its full repair would cost), from a vendor
//! within 30 yards that sells it, at the vendor's price. The old weapon goes to the bags, where the
//! next vendor visit sells it.
//!
//! The rules are Silvermoon's: rogues, warriors, hunters, paladins and shamans only; a two-hander is
//! left to loot and quests; a green-or-better weapon that is not broken stays; the bot needs the
//! weapon skill and the item's required level. Upstream bought while resting in town without a
//! vendor in sight; here the bot walks to a vendor in reach and pays it. A player's own characters
//! don't buy here: on Silvermoon their "weapon skills" policy decides, and policies are not ported
//! yet.
//!
//! upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonWeaponUpgrade]`,
//! `[SilvermoonWeaponDps]`; `playerbot/strategy/silvermoon/Policies.cpp` `[SilvermoonUpgradeBudget]`

use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt, NPC_FLAG_VENDOR, Setting, approach_and_interact};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{ItemId, World};

/// Plain vendor one-handers `(item, weapon skill, required level)`, best first.
/// upstream: `silvermoonVendorWeapons`.
const WEAPONS: [(u32, u32, u8); 15] = [
    (2526, 173, 29),
    (2209, 173, 19),
    (927, 44, 19),
    (2028, 54, 16),
    (2029, 44, 15),
    (2208, 173, 14),
    (2027, 43, 14),
    (2207, 173, 11),
    (853, 44, 11),
    (851, 43, 10),
    (852, 54, 9),
    (2490, 44, 4),
    (2488, 43, 4),
    (2494, 173, 3),
    (2492, 54, 2),
];
/// Plain vendor staves `(item, SKILL_STAVES, required level)`, best first — for casters still
/// holding starter/plain weapons (e.g. Bent Staff).
const CASTER_STAVES: [(u32, u32, u8); 6] = [
    (2527, 136, 31),
    (928, 136, 20),
    (2030, 136, 15),
    (854, 136, 11),
    (2495, 136, 3),
    (2132, 136, 1),
];
/// Plain vendor wands `(item, SKILL_WANDS, required level)`, best first — for wand-using casters
/// (`Mage`, `Priest`, `Warlock`) with an empty, broken, or plain wand slot.
const CASTER_WANDS: [(u32, u32, u8); 6] = [
    (5347, 228, 30),
    (5236, 228, 29),
    (5211, 228, 20),
    (5210, 228, 20),
    (5209, 228, 16),
    (5208, 228, 15),
];
/// `EQUIPMENT_SLOT_MAINHAND`.
const MAIN_HAND: u8 = 15;
/// `EQUIPMENT_SLOT_RANGED`.
const RANGED_SLOT: u8 = 17;
/// `INVTYPE_2HWEAPON`.
const INVTYPE_2HWEAPON: u32 = 17;
/// `ITEM_QUALITY_UNCOMMON` (green).
const QUALITY_UNCOMMON: u32 = 2;
/// How far the bot looks for a vendor selling one. Same reach as the bag errand.
const VENDOR_RANGE: f32 = 30.0;
/// Share of spending money a weapon may cost. upstream: `SilvermoonUpgradeBudget(bot, 70)`.
const BUDGET_PCT: u32 = 70;
/// The new weapon must do this many times the old one's damage per second.
/// upstream: `SilvermoonWeaponDps(proto) < current * 1.5f`.
const DPS_FACTOR: f32 = 1.5;
/// The fullest the bags may be: the old weapon and the bought one each need a free slot for a
/// moment (upstream stored the old one and equipped the new one straight from the vendor). With the
/// 16-slot backpack alone this still leaves two free.
const MAX_BAG_FULL_PCT: u8 = 90;

/// The `weapon_upgrade` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "weapon_upgrade",
        // Just after the bag errand (62): another "spend your own money at a vendor" errand.
        placements: &[(Tree::Maintenance, 63)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "weapon_upgrade",
                handler: weapon_upgrade,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .when(Bt::OnTaxi.not())
            .when(Bt::SettingEnabled(Setting::AutoVendor))
            .every(300_000)
        },
    }
}

/// Whether the class buys melee one-handers. upstream: the class check in `SilvermoonWeaponUpgrade`.
pub(crate) fn buys_weapons(class: PlayerClass) -> bool {
    matches!(
        class,
        PlayerClass::Rogue
            | PlayerClass::Warrior
            | PlayerClass::Hunter
            | PlayerClass::Paladin
            | PlayerClass::Shaman
    )
}

/// Whether the class buys caster staves when still holding a starter/plain weapon.
pub(crate) fn buys_caster_staves(class: PlayerClass) -> bool {
    matches!(
        class,
        PlayerClass::Mage | PlayerClass::Priest | PlayerClass::Warlock | PlayerClass::Druid
    )
}

/// Whether the class buys vendor wands.
pub(crate) fn buys_caster_wands(class: PlayerClass) -> bool {
    matches!(
        class,
        PlayerClass::Mage | PlayerClass::Priest | PlayerClass::Warlock
    )
}

/// Damage per second of a weapon from its first damage range and its swing delay (milliseconds);
/// 0 without a delay. upstream: `SilvermoonWeaponDps`.
pub(crate) fn weapon_dps(damage_min: f32, damage_max: f32, delay_ms: u32) -> f32 {
    if delay_ms == 0 {
        return 0.0;
    }
    #[expect(clippy::cast_precision_loss)] // a swing delay in milliseconds fits an f32 exactly
    let secs = delay_ms as f32 / 1000.0;
    f32::midpoint(damage_min, damage_max) / secs
}

/// Whether the main-hand weapon stays: a two-hander, or a green-or-better one that is not broken.
pub(crate) fn keeps_main_hand(inventory_type: u32, quality: u32, broken: bool) -> bool {
    inventory_type == INVTYPE_2HWEAPON || (quality >= QUALITY_UNCOMMON && !broken)
}

/// Copper a weapon may cost: 70% of what is left over a full repair.
pub(crate) fn weapon_budget(money: u32, repair_cost: u32) -> u32 {
    let spendable = u64::from(money.saturating_sub(repair_cost));
    u32::try_from(spendable * u64::from(BUDGET_PCT) / 100).unwrap_or(u32::MAX)
}

/// The weapon to buy from `catalog`: the first (best) one the bot's level and skills allow that
/// this vendor sells (`price(item)`, `None` = not sold there) within `budget`, doing at least 1.5
/// times `current_dps` (`dps(item)`). `(item, price)`.
pub(crate) fn weapon_wanted_from(
    catalog: &[(u32, u32, u8)],
    level: u8,
    has_skill: impl Fn(u32) -> bool,
    budget: u32,
    current_dps: f32,
    price: impl Fn(u32) -> Option<u32>,
    dps: impl Fn(u32) -> f32,
) -> Option<(u32, u32)> {
    catalog
        .iter()
        .filter(|&&(_, skill, req)| req <= level && has_skill(skill))
        .find_map(|&(item, _, _)| {
            let p = price(item).filter(|&p| p <= budget)?;
            (dps(item) >= current_dps * DPS_FACTOR).then_some((item, p))
        })
}

/// Melee one-hander upgrade lookup from [`WEAPONS`].
#[cfg(test)]
pub(crate) fn weapon_wanted(
    level: u8,
    has_skill: impl Fn(u32) -> bool,
    budget: u32,
    current_dps: f32,
    price: impl Fn(u32) -> Option<u32>,
    dps: impl Fn(u32) -> f32,
) -> Option<(u32, u32)> {
    weapon_wanted_from(&WEAPONS, level, has_skill, budget, current_dps, price, dps)
}

/// Damage per second of an item by its prototype, 0 when unknown.
fn item_dps(item: u32) -> f32 {
    crate::itempool::host::prototype(item).map_or(0.0, |proto| {
        weapon_dps(
            proto.damages[0].damage_min,
            proto.damages[0].damage_max,
            proto.delay,
        )
    })
}

/// Check whether `slot` needs a vendor upgrade and return `(current_item_id, current_dps)`, or
/// `None` if the slot already holds a sound weapon we want to keep.
fn slot_needing_upgrade<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    slot: u8,
    keep_two_handers: bool,
) -> Option<(u32, f32)> {
    let current = ctx.interface.factory_bot_equipped_item_in_slot(slot);
    if current == 0 {
        return Some((0, 0.0));
    }
    let proto = crate::itempool::host::prototype(current)?;
    let broken = ctx.interface.factory_bot_equipped_item_broken(slot);
    let keep = if keep_two_handers {
        keeps_main_hand(proto.inventory_type, proto.quality, broken)
    } else {
        proto.quality >= QUALITY_UNCOMMON && !broken
    };
    if keep {
        return None;
    }
    Some((
        current,
        weapon_dps(
            proto.damages[0].damage_min,
            proto.damages[0].damage_max,
            proto.delay,
        ),
    ))
}

/// One slot's vendor weapon upgrade plan.
struct UpgradePlan {
    label: &'static str,
    catalog: &'static [(u32, u32, u8)],
    current: u32,
    current_dps: f32,
}

/// Buy a better weapon (melee one-hander, caster staff, or caster wand) at a vendor in reach.
fn weapon_upgrade<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let melee = buys_weapons(ctx.class);
    let caster_staff = buys_caster_staves(ctx.class);
    let caster_wand = buys_caster_wands(ctx.class);
    if (!melee && !caster_staff && !caster_wand) || ctx.interface.self_is_owned_character() {
        return BtResult::Failure;
    }
    if ctx.interface.bot_bag_space_pct() > MAX_BAG_FULL_PCT {
        return BtResult::Failure;
    }
    let budget = weapon_budget(
        ctx.interface.bot_get_money(),
        ctx.interface.bot_max_repair_cost(),
    );
    if budget == 0 {
        return BtResult::Failure;
    }
    let level = ctx.self_level();
    let vendors: Vec<u64> = ctx
        .interface
        .get_nearby_npcs(VENDOR_RANGE, NPC_FLAG_VENDOR)
        .iter()
        .copied()
        .collect();

    // Build the ordered list of upgrades this class needs. Casters check wands first (a huge DPS
    // leap over a bare slot) then staves.
    let mut plans: Vec<UpgradePlan> = Vec::new();
    if caster_wand
        && let Some((current, current_dps)) = slot_needing_upgrade(ctx, RANGED_SLOT, false)
    {
        plans.push(UpgradePlan {
            label: "wand",
            catalog: &CASTER_WANDS,
            current,
            current_dps,
        });
    }
    if caster_staff
        && let Some((current, current_dps)) = slot_needing_upgrade(ctx, MAIN_HAND, false)
    {
        plans.push(UpgradePlan {
            label: "staff",
            catalog: &CASTER_STAVES,
            current,
            current_dps,
        });
    }
    if melee && let Some((current, current_dps)) = slot_needing_upgrade(ctx, MAIN_HAND, true) {
        plans.push(UpgradePlan {
            label: "main hand",
            catalog: &WEAPONS,
            current,
            current_dps,
        });
    }
    if plans.is_empty() {
        return BtResult::Failure;
    }

    for vendor in vendors {
        if crate::engine::bt::npc_blacklisted(ctx, vendor) {
            continue;
        }
        for plan in &plans {
            let (label, current, current_dps) = (plan.label, plan.current, plan.current_dps);
            let Some((item, price)) = weapon_wanted_from(
                plan.catalog,
                level,
                |skill| ctx.interface.bot_has_skill(skill),
                budget,
                current_dps,
                |item| ctx.interface.vendor_item_price(vendor, item),
                item_dps,
            ) else {
                continue;
            };
            return approach_and_interact(ctx, vendor, move |ctx| {
                // The old weapon goes to the bags first, so the new one lands in the right slot
                // rather than a dual-wielder's empty off hand.
                if current != 0 && !ctx.interface.unequip_item(ItemId(current)) {
                    return BtResult::Failure;
                }
                if !ctx.interface.buy_from_vendor(item, 1)
                    || !ctx.interface.equip_item(ItemId(item))
                {
                    return BtResult::Failure;
                }
                ctx.monitor(format_args!(
                    "WEAPON: bought a {label} (item {item}) for {price} copper ({current_dps:.1} -> {:.1} dps)",
                    item_dps(item)
                ));
                BtResult::Success
            });
        }
    }
    BtResult::Failure
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn melee_and_caster_classes_have_weapon_upgrade_paths() {
        assert!(buys_weapons(PlayerClass::Rogue));
        assert!(buys_weapons(PlayerClass::Shaman));
        assert!(!buys_weapons(PlayerClass::Mage));
        assert!(buys_caster_staves(PlayerClass::Mage));
        assert!(buys_caster_staves(PlayerClass::Priest));
        assert!(buys_caster_staves(PlayerClass::Warlock));
        assert!(buys_caster_staves(PlayerClass::Druid));
        assert!(buys_caster_wands(PlayerClass::Mage));
        assert!(!buys_caster_wands(PlayerClass::Druid));
    }

    #[test]
    fn dps_is_the_average_hit_over_the_swing() {
        assert!((weapon_dps(2.0, 4.0, 2_000) - 1.5).abs() < 1e-5);
        assert!(weapon_dps(2.0, 4.0, 0).abs() < f32::EPSILON);
    }

    #[test]
    fn two_handers_and_sound_greens_stay() {
        assert!(keeps_main_hand(INVTYPE_2HWEAPON, 1, false));
        assert!(keeps_main_hand(13, QUALITY_UNCOMMON, false));
        assert!(!keeps_main_hand(13, QUALITY_UNCOMMON, true));
        assert!(!keeps_main_hand(13, 1, false));
    }

    #[test]
    fn the_budget_is_seventy_percent_of_what_a_repair_leaves() {
        assert_eq!(weapon_budget(10_000, 2_000), 5_600);
        assert_eq!(weapon_budget(1_000, 2_000), 0);
    }

    #[test]
    fn the_best_usable_affordable_and_much_better_weapon_is_bought() {
        let price = |_| Some(400);
        let dps = |item| match item {
            2494 => 3.3, // Stiletto (daggers, level 3)
            2490 => 4.0, // Tomahawk (one-hand axes, level 4)
            _ => 10.0,
        };
        let daggers = |skill| skill == 173;
        // Guile at level 5 with a 0.9 dps Worn Dagger: the Stiletto.
        assert_eq!(
            weapon_wanted(5, daggers, 500, 0.9, price, dps),
            Some((2494, 400))
        );
        // Too poor, too low, or not 1.5 times better.
        assert_eq!(weapon_wanted(5, daggers, 300, 0.9, price, dps), None);
        assert_eq!(weapon_wanted(2, daggers, 500, 0.9, price, dps), None);
        assert_eq!(weapon_wanted(5, daggers, 500, 2.5, price, dps), None);
        // Only what this vendor sells.
        assert_eq!(weapon_wanted(5, daggers, 500, 0.9, |_| None, dps), None);
        // The best first: axes at level 4 beat a dagger the bot also knows.
        assert_eq!(
            weapon_wanted(5, |s| s == 173 || s == 44, 500, 0.9, price, dps),
            Some((2490, 400))
        );
    }
}
