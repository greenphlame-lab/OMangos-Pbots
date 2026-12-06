//! Factory ammo initialization — mirrors `PlayerbotFactory::InitAmmo`.
//!
//! Only warriors, rogues, and hunters are considered (the three classes that
//! can equip a ranged weapon that consumes ammo). The bot's ranged slot is
//! inspected: gun → bullet, bow/crossbow → arrow, thrown → thrown (except for
//! hunters, whose "thrown" category is handled by the weapon itself and does
//! not need ammo). The correct ammo stack count is `5 + level/10` stacks of
//! 200, topped up from whatever the bot currently carries.
//!
//! Pure policy. All state lives on the C++ side; this module reads the
//! current ranged weapon / ammo id / inventory count over the FFI and calls
//! `bot_set_ammo` + `inventory_add_item` to top up.
//!
//! Constants come straight from `Entities/ItemPrototype.h`.

use super::FactoryTransaction;

// ── Class gate (matches `CLASS_*` from SharedDefines.h) ───────────────────
const CLASS_WARRIOR: u8 = 1;
const CLASS_HUNTER: u8 = 3;
const CLASS_ROGUE: u8 = 4;

/// The three classes that can equip an ammo-consuming ranged weapon. Shared
/// with the runtime ammo-restock leaf.
pub(crate) fn is_ammo_class(class_id: u8) -> bool {
    matches!(class_id, CLASS_WARRIOR | CLASS_HUNTER | CLASS_ROGUE)
}

// ── Weapon subclasses we care about ──────────────────────────────────────
const WEAPON_BOW: u32 = 2;
const WEAPON_GUN: u32 = 3;
const WEAPON_THROWN: u32 = 16;
const WEAPON_CROSSBOW: u32 = 18;

// ── Ammo subclasses (ITEM_CLASS_PROJECTILE / ITEM_CLASS_WEAPON thrown) ────
const AMMO_ARROW: u32 = 2;
const AMMO_BULLET: u32 = 3;
const AMMO_THROWN: u32 = 4;

// Ammo is stored in stacks of 200 (hard-coded in the C++ source). Stack size
// and the min-refill threshold are both in units of 200.
pub(crate) const AMMO_STACK: u32 = 200;
pub(crate) const LOW_STACKS: u32 = 2;

/// Decide the ammo subclass for the given ranged weapon subclass, or
/// `None` when no ammo is required.
pub(crate) fn ammo_for_weapon(weapon_subclass: u32, class_id: u8) -> Option<u32> {
    match weapon_subclass {
        WEAPON_GUN => Some(AMMO_BULLET),
        WEAPON_BOW | WEAPON_CROSSBOW => Some(AMMO_ARROW),
        WEAPON_THROWN if class_id != CLASS_HUNTER => Some(AMMO_THROWN),
        _ => None,
    }
}

/// Whether ammo of this subclass is *loaded* into `PLAYER_AMMO_ID`, as opposed to merely carried.
///
/// Arrows and bullets are; a thrown weapon is not. A thrown weapon is `INVTYPE_THROWN` (25), and
/// `Player::CanUseAmmo` refuses anything that is not `INVTYPE_AMMO` (24) with
/// `EQUIP_ERR_ONLY_AMMO_CAN_GO_HERE` — it is spent from the ranged *equipment* slot instead. So a
/// thrown-weapon bot is still stocked with stacks to throw, it just never loads them as ammo.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseAmmo` (:9913) /
/// classic/src/game/Entities/ItemPrototype.h:133-134. Upstream's own `PlayerbotFactory::InitAmmo`
/// never reaches `SetAmmo` for a thrown weapon either, though by accident: it asks
/// `GetAmmo(level, ITEM_SUBCLASS_THROWN /* 4 */)` while `BuildAmmoCache` wrote the thrown entry at
/// `ITEM_SUBCLASS_WEAPON_THROWN /* 16 */` (RandomItemMgr.cpp:3522-3533), so the lookup answers 0
/// and `InitAmmo` returns before the stock loop as well.
pub(crate) fn loads_into_ammo_slot(ammo_subclass: u32) -> bool {
    matches!(ammo_subclass, AMMO_ARROW | AMMO_BULLET)
}

/// What a restock needs to buy/grant: `quantity` units of ammo `entry`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RestockPlan {
    pub(crate) entry: u32,
    pub(crate) quantity: u32,
    /// Whether `entry` may be pointed at by `PLAYER_AMMO_ID` — false for a thrown weapon, which
    /// `Player::CanUseAmmo` would refuse. See [`loads_into_ammo_slot`].
    pub(crate) load_as_ammo: bool,
}

/// Decide whether a bot needs an ammo top-up right now, and for how much.
///
/// The single source of truth for restock policy, shared by the vendor chore
/// ([`crate::engine::bt::town::ammo_restock_plan`]) and the event-driven top-up so character
/// generation and runtime never disagree on counts. Mirrors the factory `InitAmmo` policy:
/// restock only once stock is down to [`LOW_STACKS`], then fill back to `5 + level/10` stacks.
///
/// Reads are injected so this stays a pure decision: `pick_for_level(level, ammo_subclass)`
/// resolves the best ammo item for the bot, `count_in_bags(entry)` counts what it already holds.
pub(crate) fn restock_plan(
    class_id: u8,
    level: u32,
    weapon_subclass: u32,
    current_ammo_id: u32,
    pick_for_level: impl FnOnce(u32, u32) -> u32,
    count_in_bags: impl Fn(u32) -> u32,
) -> Option<RestockPlan> {
    if !is_ammo_class(class_id) {
        return None;
    }
    if weapon_subclass == u32::MAX {
        return None; // no ranged weapon equipped
    }
    let ammo_sub = ammo_for_weapon(weapon_subclass, class_id)?; // weapon that uses ammo

    let mut entry = current_ammo_id;
    if entry == 0 {
        entry = pick_for_level(level, ammo_sub);
        if entry == 0 {
            return None; // no suitable ammo exists for this level/type
        }
    }

    let stacks = count_in_bags(entry) / AMMO_STACK;
    if stacks > LOW_STACKS {
        return None; // still well-stocked
    }
    fill(entry, level, stacks, ammo_sub)
}

/// The top-up that fills the bot's ammo back to `5 + level/10` stacks whatever it holds now — the
/// `maintenance` command's free refill, which does not wait for the stock to run low.
pub(crate) fn fill_plan(
    class_id: u8,
    level: u32,
    weapon_subclass: u32,
    current_ammo_id: u32,
    pick_for_level: impl FnOnce(u32, u32) -> u32,
    count_in_bags: impl Fn(u32) -> u32,
) -> Option<RestockPlan> {
    if !is_ammo_class(class_id) || weapon_subclass == u32::MAX {
        return None;
    }
    let ammo_sub = ammo_for_weapon(weapon_subclass, class_id)?;
    let entry = if current_ammo_id == 0 {
        pick_for_level(level, ammo_sub)
    } else {
        current_ammo_id
    };
    if entry == 0 {
        return None;
    }
    fill(entry, level, count_in_bags(entry) / AMMO_STACK, ammo_sub)
}

/// Fill `entry` from `stacks` held to `5 + level/10` stacks (factory `InitAmmo`'s count).
fn fill(entry: u32, level: u32, stacks: u32, ammo_sub: u32) -> Option<RestockPlan> {
    let max_stacks = 5 + level / 10;
    let quantity = max_stacks.saturating_sub(stacks) * AMMO_STACK;
    (quantity > 0).then_some(RestockPlan {
        entry,
        quantity,
        load_as_ammo: loads_into_ammo_slot(ammo_sub),
    })
}

/// Run the factory `InitAmmo` step for a bot.
///
/// `class_id`, `level` come from `MockBot.self` — the dispatcher
/// snapshots these once and passes them in, avoiding a repeated FFI call.
pub fn init_ammo(tx: &mut FactoryTransaction<'_>, class_id: u8, level: u32) {
    // Only the three ammo-using classes.
    if class_id != CLASS_WARRIOR && class_id != CLASS_HUNTER && class_id != CLASS_ROGUE {
        return;
    }

    let weapon_sub = tx.bot_equipped_ranged_subclass();
    if weapon_sub == u32::MAX {
        return; // No ranged weapon equipped.
    }
    let Some(ammo_sub) = ammo_for_weapon(weapon_sub, class_id) else {
        return;
    };

    let max_count = 5 + level / 10;

    let mut entry = tx.bot_current_ammo_id();
    let mut count = if entry == 0 {
        0
    } else {
        tx.item_count_in_bags(playerbot_world::ItemId(entry)) / AMMO_STACK
    };

    // Pick fresh ammo if none equipped or stack count is critically low.
    if entry == 0 || count <= LOW_STACKS {
        entry = tx.factory_pick_ammo_for_level(level, ammo_sub);
        if entry == 0 {
            return;
        }
        count = tx.item_count_in_bags(playerbot_world::ItemId(entry)) / AMMO_STACK;
    }

    // Top up to max_count stacks.
    if count < max_count {
        let missing = max_count - count;
        for _ in 0..missing {
            tx.inventory_add_item(playerbot_world::ItemId(entry), AMMO_STACK);
        }
    }

    // Load it as the active ammo if it isn't already — but only if it CAN be: `Player::CanUseAmmo`
    // refuses a thrown weapon (`INVTYPE_THROWN`), which the bot throws from its ranged slot.
    if loads_into_ammo_slot(ammo_sub) && tx.bot_current_ammo_id() != entry {
        tx.bot_set_ammo(entry);
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::with_tx;
    use playerbot_world::{MockEvent, MockWorld, World};

    fn ammo_world(ranged_subclass: u32, pick_returns: u32) -> MockWorld {
        MockWorld::builder()
            .equipped_ranged_subclass(ranged_subclass)
            .ammo_pick(60, AMMO_BULLET, pick_returns)
            .ammo_pick(60, AMMO_ARROW, pick_returns)
            .ammo_pick(60, AMMO_THROWN, pick_returns)
            .ammo_pick(40, AMMO_BULLET, pick_returns)
            .ammo_pick(40, AMMO_ARROW, pick_returns)
            .ammo_pick(40, AMMO_THROWN, pick_returns)
            .ammo_pick(20, AMMO_BULLET, pick_returns)
            .ammo_pick(20, AMMO_ARROW, pick_returns)
            .ammo_pick(20, AMMO_THROWN, pick_returns)
            .build()
    }

    fn add_count(world: &MockWorld) -> usize {
        world
            .events()
            .iter()
            .filter(|e| matches!(e, MockEvent::InventoryAddItem { .. }))
            .count()
    }

    fn set_ammo_calls(world: &MockWorld) -> Vec<u32> {
        world
            .events()
            .iter()
            .filter_map(|e| match e {
                MockEvent::SetAmmo(id) => Some(*id),
                _ => None,
            })
            .collect()
    }

    // ── restock_plan: the policy shared by the vendor chore and the event-driven top-up ──

    /// A bot that shot its quiver empty (Renkalgu's shape: level 60 warrior, bow, zero arrows).
    #[test]
    fn restock_plan_refills_a_bot_that_shot_itself_dry() {
        let plan = restock_plan(
            CLASS_WARRIOR,
            60,
            WEAPON_BOW,
            2512,     // arrows already selected...
            |_, _| 0, // ...so no fresh pick is needed
            |_| 0,    // ...but none are left in the bags
        )
        .expect("an empty quiver must restock");
        assert_eq!(plan.entry, 2512);
        // 5 + 60/10 = 11 stacks of 200, none held.
        assert_eq!(plan.quantity, 11 * AMMO_STACK);
    }

    #[test]
    fn restock_plan_picks_ammo_when_none_is_selected() {
        let plan = restock_plan(
            CLASS_HUNTER,
            20,
            WEAPON_GUN,
            0,
            |_, sub| {
                assert_eq!(sub, AMMO_BULLET, "a gun must ask for bullets");
                2519
            },
            |_| 0,
        )
        .expect("a gun with no selected ammo must pick some");
        assert_eq!(plan.entry, 2519);
        // 5 + 20/10 = 7 stacks.
        assert_eq!(plan.quantity, 7 * AMMO_STACK);
    }

    #[test]
    fn restock_plan_leaves_a_well_stocked_bot_alone() {
        assert_eq!(
            restock_plan(
                CLASS_HUNTER,
                60,
                WEAPON_BOW,
                2512,
                |_, _| 0,
                |_| AMMO_STACK * 20
            ),
            None,
            "plenty of arrows in the bags is not a restock"
        );
    }

    #[test]
    fn restock_plan_ignores_weapons_that_draw_no_ammo() {
        // A hunter's thrown weapon spends itself, and no ranged weapon at all means nothing to feed.
        assert_eq!(
            restock_plan(CLASS_HUNTER, 60, WEAPON_THROWN, 0, |_, _| 999, |_| 0),
            None
        );
        assert_eq!(
            restock_plan(CLASS_WARRIOR, 60, u32::MAX, 0, |_, _| 999, |_| 0),
            None
        );
        // And a class that never draws ammo is out of scope entirely.
        assert_eq!(
            restock_plan(8 /* mage */, 60, WEAPON_BOW, 0, |_, _| 2512, |_| 0),
            None
        );
    }

    #[test]
    fn noop_for_non_ammo_class() {
        let mut w = ammo_world(WEAPON_BOW, 2512);
        with_tx(&mut w, |tx| init_ammo(tx, 8 /* mage */, 60));
        assert_eq!(add_count(&w), 0);
        assert!(set_ammo_calls(&w).is_empty());
    }

    #[test]
    fn noop_when_no_ranged_equipped() {
        let mut w = ammo_world(u32::MAX, 2512);
        with_tx(&mut w, |tx| init_ammo(tx, CLASS_HUNTER, 60));
        assert_eq!(add_count(&w), 0);
    }

    #[test]
    fn hunter_with_thrown_weapon_is_noop() {
        let mut w = ammo_world(WEAPON_THROWN, 999);
        with_tx(&mut w, |tx| init_ammo(tx, CLASS_HUNTER, 60));
        assert_eq!(add_count(&w), 0);
    }

    /// A thrown weapon is stocked but never *loaded*: it is `INVTYPE_THROWN` (25), which
    /// `Player::CanUseAmmo` refuses with `EQUIP_ERR_ONLY_AMMO_CAN_GO_HERE`, and it is spent from
    /// the ranged equipment slot rather than through `PLAYER_AMMO_ID`. Measured against the live
    /// `vanilla.item_template` (2026-08-01): all 20 `class = 2 AND subclass = 16 AND quality = 1`
    /// rows carry `inventorytype = 25`, so *every* entry this branch can pick would be rejected.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseAmmo` (:9913)
    #[test]
    fn rogue_with_thrown_weapon_is_stocked_but_never_loads_it_as_ammo() {
        let mut w = ammo_world(WEAPON_THROWN, 2512);
        with_tx(&mut w, |tx| init_ammo(tx, CLASS_ROGUE, 60));
        // 5 + 60/10 = 11 stacks of 200 are still granted — the bot must have something to throw.
        assert_eq!(add_count(&w), 11);
        for e in w.events() {
            if let MockEvent::InventoryAddItem { item, count } = e {
                assert_eq!(item.0, 2512);
                assert_eq!(count, AMMO_STACK);
            }
        }
        // But `PLAYER_AMMO_ID` is never pointed at it.
        assert!(
            set_ammo_calls(&w).is_empty(),
            "a thrown weapon must never be loaded into PLAYER_AMMO_ID"
        );
        assert_eq!(w.bot_current_ammo_id(), 0);
    }

    #[test]
    fn bow_gets_arrows_level_scales_stack_count() {
        let mut w = ammo_world(WEAPON_BOW, 2516);
        with_tx(&mut w, |tx| init_ammo(tx, CLASS_HUNTER, 40));
        // 5 + 40/10 = 9 stacks
        assert_eq!(add_count(&w), 9);
    }

    #[test]
    fn gun_gets_bullets() {
        let mut w = ammo_world(WEAPON_GUN, 2519);
        with_tx(&mut w, |tx| init_ammo(tx, CLASS_WARRIOR, 20));
        // 5 + 20/10 = 7 stacks
        assert_eq!(add_count(&w), 7);
        assert_eq!(w.bot_current_ammo_id(), 2519);
    }

    #[test]
    fn keeps_current_ammo_when_stocked() {
        let mut w = MockWorld::builder()
            .equipped_ranged_subclass(WEAPON_BOW)
            .current_ammo_id(2512)
            .ammo_pick(60, AMMO_ARROW, 2516)
            // Pre-seed inventory with 20 stacks of the already-equipped ammo (>LOW).
            .item_in_bags(2512, AMMO_STACK * 20)
            .build();
        with_tx(&mut w, |tx| init_ammo(tx, CLASS_HUNTER, 60));
        assert_eq!(add_count(&w), 0);
        assert!(set_ammo_calls(&w).is_empty());
    }

    #[test]
    fn replaces_low_stock_ammo() {
        let mut w = MockWorld::builder()
            .equipped_ranged_subclass(WEAPON_BOW)
            .current_ammo_id(2512)
            .ammo_pick(60, AMMO_ARROW, 2516)
            // Only 2 stacks of the old ammo → ≤ LOW_STACKS triggers replacement.
            .item_in_bags(2512, AMMO_STACK * 2)
            .build();
        with_tx(&mut w, |tx| init_ammo(tx, CLASS_HUNTER, 60));
        assert_eq!(w.bot_current_ammo_id(), 2516);
        assert_eq!(set_ammo_calls(&w), vec![2516]);
        // 11 stacks of the new ammo added.
        assert_eq!(add_count(&w), 11);
    }
}
