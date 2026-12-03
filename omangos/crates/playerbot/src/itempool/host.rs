//! Process-wide item pool — the cached `ItemPoolManager` plus the installed
//! `ItemWorld` used for runtime queries.
//!
//! The host calls [`install`] at startup with a native `ItemWorld`; that builds
//! every cache from the DB rows the world exposes. The factory then reads the
//! pool through the accessors below (`prototype`, `query_equip`, `stat_weight`,
//! …). State is a single `OnceLock<Mutex<Option<ItemPoolState>>>` — `None`
//! until [`install`], `Some` until [`shutdown`].

use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

use playerbot_world::{BotItemPrototype, BotSpellEntryInfo, ItemWorld};

use crate::itempool::manager::{ItemPoolManager, ManagerInputs, PreloadedCaches, SkillMembership};
use crate::itempool::random_cache::RandomCacheRow;

/// Singleton state owned by the FFI layer. `None` until
/// [`playerbot_itempool_init`] runs.
struct ItemPoolState {
    /// Cached itempool — built once during init.
    manager: ItemPoolManager,
    /// Live vtable used by runtime queries (`urand_range`, enchant
    /// lookups, …). Shared behind `Arc` so we can pass a `&dyn
    /// ItemWorld` into the manager methods without cloning the whole
    /// vtable.
    world: Arc<dyn ItemWorld>,
}

fn state() -> &'static Mutex<Option<ItemPoolState>> {
    static STATE: OnceLock<Mutex<Option<ItemPoolState>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(None))
}

fn with_state<R>(default: R, f: impl FnOnce(&ItemPoolState) -> R) -> R {
    let guard = crate::host_lock::lock_yielding(state());
    match guard.as_ref() {
        Some(st) => f(st),
        None => default,
    }
}

// ── Lifecycle ─────────────────────────────────────────────────────────────

/// Install the native item world and build every cache. A second call replaces
/// the previous state. The equip cache is loaded from `ai_playerbot_equip_cache`
/// when the persisted fingerprint still matches the current item data, config,
/// and build logic (see [`equip_cache::fingerprint`](crate::itempool::equip_cache::fingerprint));
/// otherwise it is rebuilt in parallel across all cores and re-persisted. The
/// random-item cache still loads from `ai_playerbot_rnditem_cache` when present.
pub fn install(world: Arc<dyn ItemWorld>) {
    let inputs = ManagerInputs {
        quest_items: world.query_quest_items(),
        vendor_items: world.query_vendor_items(),
        enchant_rows: world.query_item_enchantment_template(),
        crafting_reagents: world.query_crafting_skill_reagents(),
        craftable_item_reagents: world.query_craftable_item_reagents(),
        craft_item_skills: world.query_craft_item_skills(),
        item_drop_sources: world.query_item_drop_sources(),
        preloaded: PreloadedCaches {
            rarity_rows: world.query_rarity_rows(),
            // The equip cache is loaded/rebuilt inside `manager.init` itself —
            // it needs the item-info cache (built there) to compute the
            // fingerprint that gates the DB load. See `equip_cache::fingerprint`.
            random_rows: world
                .query_random_cache_rows()
                .iter()
                .map(|r| RandomCacheRow {
                    level_bucket: r.level_bucket,
                    kind_raw: r.kind,
                    item_id: r.item_id,
                })
                .collect(),
        },
    };

    // `randomBotMaxLevel` from the loaded config; fall back to 60 in tests.
    let max_level = crate::config::get().random_bot_max_level.max(1);

    let mut manager = ItemPoolManager::new();
    manager.init(world.as_ref(), max_level, &inputs);

    *state().lock() = Some(ItemPoolState { manager, world });
}

/// Drop the cached state. Safe to call more than once.
pub fn shutdown() {
    drop(state().lock().take());
}

// ── Item metadata ─────────────────────────────────────────────────────────

// ── Stat weights ──────────────────────────────────────────────────────────

// ── Pool queries ──────────────────────────────────────────────────────────

// ── Consumable pools ──────────────────────────────────────────────────────

// ── Enchant scoring ───────────────────────────────────────────────────────

// ── In-process crate API ─────────────────────────────────────────────────
//
// Entry points for Rust code that lives in this crate (factory, random
// managers, …) so the itempool singleton can be queried without round-
// tripping through the C FFI. Every shim holds the mutex only for the
// duration of a single manager call — the `with_state` helper above
// enforces that.

/// Query the equip pool for `(level, class, spec, slot, quality)` as an
/// owned `Vec<u32>`. Empty when the itempool has not been initialised or
/// the bucket is empty. Mirrors `playerbot_itempool_query` but keeps
/// the data in-process for Rust-side consumers.
pub(crate) fn query_equip(
    level: u32,
    class_id: u8,
    spec_id: u8,
    slot: u8,
    quality: u32,
) -> Vec<u32> {
    with_state(Vec::new(), |st| {
        st.manager
            .query_equip(level, class_id, spec_id, slot, quality)
            .to_vec()
    })
}

/// Pre-computed base stat weight for `(item_id, spec_id)`. Returns `0`
/// when the itempool has not been initialised.
pub(crate) fn stat_weight(item_id: u32, spec_id: u32) -> u32 {
    with_state(0, |st| st.manager.stat_weight(item_id, spec_id))
}

/// Cached minimum level for `item_id`. Returns `0` when the item is not
/// in the info cache or the itempool has not been initialised.
pub(crate) fn min_level(item_id: u32) -> u32 {
    with_state(0, |st| st.manager.min_level(item_id))
}

/// Drop-rarity for `item_id` (`RandomItemMgr::GetItemRarity`) — lower is rarer. Returns `0.0`
/// (treated as "unknown", no price premium) when the itempool has not been initialised.
pub(crate) fn item_rarity(item_id: u32) -> f32 {
    with_state(0.0, |st| st.manager.item_rarity(item_id))
}

/// Live (filtered) stat weight for `(guid_low, item_id, spec_id)`.
/// Returns `0` when the itempool has not been initialised.
pub(crate) fn live_stat_weight(guid_low: u32, item_id: u32, spec_id: u32) -> u32 {
    with_state(0, |st| {
        st.manager
            .live_stat_weight(st.world.as_ref(), guid_low, item_id, spec_id)
    })
}

/// Stat weight for an item the bot ALREADY OWNS (skips factory acquisition gates such as
/// `QuestStatus::IS_ACTIVE`, so completed quest rewards in bags still score properly).
pub(crate) fn owned_stat_weight(guid_low: u32, item_id: u32, spec_id: u32) -> u32 {
    with_state(0, |st| {
        st.manager
            .owned_stat_weight(st.world.as_ref(), guid_low, item_id, spec_id)
    })
}

/// [`live_stat_weight`] for a player at `level` (see `ItemPoolManager::live_stat_weight_at`).
pub(crate) fn live_stat_weight_at(guid_low: u32, item_id: u32, spec_id: u32, level: u32) -> u32 {
    with_state(0, |st| {
        st.manager
            .live_stat_weight_at(st.world.as_ref(), guid_low, item_id, spec_id, Some(level))
    })
}

/// The weight-scale spec id for a `class_id` player on talent `tab` at `level` (see
/// `ItemPoolManager::spec_id_for`). Returns `0` when the itempool has not been initialised.
pub(crate) fn spec_id_for(class_id: u8, tab: u32, level: u32) -> u32 {
    with_state(0, |st| {
        st.manager
            .spec_id_for(st.world.as_ref(), class_id, tab, level)
    })
}

/// Best enchant score rollable on `item_id` under `spec_id`. Returns
/// `0` when the itempool has not been initialised.
pub(crate) fn best_random_enchant_stat_weight(item_id: u32, spec_id: u32) -> u32 {
    with_state(0, |st| {
        st.manager
            .best_random_enchant_stat_weight(st.world.as_ref(), item_id, spec_id)
    })
}

/// `true` when the player already holds a reward item from any quest
/// that can grant `item_id`. Returns `false` when the itempool has not
/// been initialised.
pub(crate) fn has_same_quest_rewards(guid_low: u32, item_id: u32) -> bool {
    with_state(false, |st| {
        st.manager
            .has_same_quest_rewards(st.world.as_ref(), guid_low, item_id)
    })
}

/// Pick the best random enchant id rollable for `item_id` under
/// `(class, spec)`. Returns `0` when the itempool has not been
/// initialised or the item has no rollable enchant.
pub(crate) fn calculate_best_random_enchant_id(class_id: u8, spec_id: u32, item_id: u32) -> u32 {
    with_state(0, |st| {
        st.manager
            .calculate_best_random_enchant_id(st.world.as_ref(), class_id, spec_id, item_id)
    })
}

/// Score an enchant id for `(class, spec)`. Returns `0` when the
/// itempool has not been initialised or the scale does not exist.
pub(crate) fn calculate_enchant_weight(class_id: u8, spec_id: u32, enchant_id: u32) -> u32 {
    with_state(0, |st| {
        st.manager
            .calculate_enchant_weight(st.world.as_ref(), class_id, spec_id, enchant_id)
    })
}

/// Look up a prototype by id. Returns an owned copy because the
/// singleton lock is released before the value is returned — callers
/// must not hold the lock while accessing the result. `BotItemPrototype`
/// is `Copy` (POD) so this is a cheap `memcpy` (~648 bytes).
pub(crate) fn prototype(item_id: u32) -> Option<BotItemPrototype> {
    with_state(None, |st| st.manager.prototype(item_id).cloned())
}

/// Iterate every cached item prototype together with its drop-rarity and a [`SkillMembership`] view,
/// under a single lock.
///
/// The closure runs while the itempool mutex is held, so it MUST NOT call back into any other
/// `itempool::host` accessor (the lock is not reentrant — re-entering would deadlock). It is handed
/// the prototype, its `item_rarity`, and the live manager *as* a [`SkillMembership`] so the AHbot
/// category registry can resolve `TradeSkill` membership without re-locking. A no-op before the
/// itempool is initialised. Used by the server-side AHbot to build its available-items bag in one
/// pass without cloning the whole prototype table. upstream: `AvailableItemsBag::Load`'s scan over
/// `sItemStorage`.
pub(crate) fn for_each_prototype_with_rarity(
    mut f: impl FnMut(&BotItemPrototype, f32, &dyn SkillMembership),
) {
    with_state((), |st| {
        for proto in &st.manager.prototypes {
            let rarity = st.manager.item_rarity(proto.item_id);
            f(proto, rarity, &st.manager);
        }
    });
}

/// Whether `item_id` is a reagent consumed by a spell of crafting skill `skill_id`. Returns `false`
/// when the itempool has not been initialised. upstream: `ItemUsageValue::IsItemUsedBySkill`.
pub(crate) fn is_item_used_by_skill(item_id: u32, skill_id: u32) -> bool {
    with_state(false, |st| {
        st.manager.is_item_used_by_skill(item_id, skill_id)
    })
}

/// Whether `item_id` is created by a `CREATE_ITEM` spell of crafting skill `skill_id`. Returns
/// `false` when the itempool has not been initialised. upstream: the `IsCraftedBySpell` (non-reagent)
/// branch of `ahbot::TradeSkill::ContainsInternal`.
pub(crate) fn item_crafted_by_skill(item_id: u32, skill_id: u32) -> bool {
    with_state(false, |st| {
        st.manager.item_crafted_by_skill(item_id, skill_id)
    })
}

/// A [`SkillMembership`] backed by the installed itempool singleton — each query takes (and releases)
/// the itempool lock, so it is for callers NOT already holding it (e.g. categorizing a single live
/// auction listing). Do NOT use it inside [`for_each_prototype_with_rarity`]'s closure: that path is
/// already under the lock and passes the manager directly, so re-entering here would deadlock.
pub(crate) struct HostSkillMembership;

impl SkillMembership for HostSkillMembership {
    fn used_by_skill(&self, item_id: u32, skill_id: u32) -> bool {
        is_item_used_by_skill(item_id, skill_id)
    }
    fn crafted_by_skill(&self, item_id: u32, skill_id: u32) -> bool {
        item_crafted_by_skill(item_id, skill_id)
    }
}

/// Whether any vendor sells `item_id`. Returns `false` when the itempool has not been initialised.
/// upstream: `ItemUsageValue::IsItemSoldByAnyVendor`.
pub(crate) fn is_item_sold_by_any_vendor(item_id: u32) -> bool {
    with_state(false, |st| st.manager.is_item_sold_by_any_vendor(item_id))
}

/// The `(reagent item, count)` list `item_id` is crafted from (owned copy; the singleton lock is
/// released before returning). Empty when `item_id` is not a known craftable or the itempool has not
/// been initialised. upstream: `ItemUsageValue::GetAllReagentItemIdsForCraftingItem`.
pub(crate) fn all_reagent_item_ids_for_crafting_item(item_id: u32) -> Vec<(u32, u32)> {
    with_state(Vec::new(), |st| {
        st.manager
            .all_reagent_item_ids_for_crafting_item(item_id)
            .to_vec()
    })
}

/// Resolve an item id from a (case-insensitive) name. Returns `0` when nothing matches or the
/// itempool has not been initialised. Public so the native host can parse a guild's `Share:` GINFO
/// (which resolves item names) when a bot publishes its share list. upstream:
/// `GuildOrderValue::FindItemByName`.
#[must_use]
pub fn find_item_by_name(name: &str) -> u32 {
    with_state(0, |st| st.manager.find_item_by_name(name))
}

/// Look up the spell-entry info (effects, reagents, categories, …) for `spell_id` through the
/// installed `ItemWorld`. Returns `None` when the itempool has not been initialised or the spell is
/// unknown. Used by the item-valuation predicates that inspect a proto spell's effects/reagents.
pub(crate) fn lookup_spell_entry(spell_id: u32) -> Option<BotSpellEntryInfo> {
    with_state(None, |st| st.world.lookup_spell_entry(spell_id))
}

/// Resolve the bot's talent-derived spec id. Returns `0` when the
/// itempool has not been initialised or the bot's active tree has no
/// registered weight scale.
pub(crate) fn player_spec_id(guid_low: u32) -> u32 {
    with_state(0, |st| {
        st.manager.player_spec_id(st.world.as_ref(), guid_low)
    })
}

/// Test-only helper to install a pre-built manager + world. Used by
/// equipment-factory unit tests that need to drive the real
/// `ItemPoolManager::query_equip` / `stat_weight` / … path without
/// going through the full `playerbot_itempool_init` vtable installation
/// dance. Tests using this helper must run serially — the singleton is
/// process-wide.
#[cfg(test)]
pub(crate) fn install_state_for_test(manager: ItemPoolManager, world: Arc<dyn ItemWorld>) {
    let mut guard = state().lock();
    *guard = Some(ItemPoolState { manager, world });
}

// ── Helpers ───────────────────────────────────────────────────────────────

// ── Tests ─────────────────────────────────────────────────────────────────

// These tests exercise the process-wide singleton, so they assume serial
// execution (each starts from `shutdown()`).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_on_fresh_state_is_noop() {
        shutdown();
        shutdown();
    }

    #[test]
    fn query_equip_empty_without_install() {
        shutdown();
        assert!(query_equip(60, 1, 1, 4, 3).is_empty());
    }

    #[test]
    fn metadata_zero_without_install() {
        shutdown();
        assert_eq!(min_level(1234), 0);
        assert_eq!(stat_weight(1234, 1), 0);
        assert!(prototype(1234).is_none());
    }

    #[test]
    fn enchants_zero_without_install() {
        shutdown();
        assert_eq!(calculate_enchant_weight(1, 1, 42), 0);
        assert_eq!(calculate_best_random_enchant_id(1, 1, 42), 0);
    }

    #[test]
    fn live_scoring_zero_without_install() {
        shutdown();
        assert_eq!(player_spec_id(42), 0);
        assert_eq!(live_stat_weight(42, 1234, 1), 0);
        assert_eq!(best_random_enchant_stat_weight(1234, 1), 0);
        assert!(!has_same_quest_rewards(42, 1234));
    }
}
