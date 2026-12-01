//! `BuildEquipCache` — Rust port of `RandomItemMgr::BuildEquipCache`
//! (`RandomItemMgr.cpp` lines 3308-3475).
//!
//! This is the "what items can a bot equip at (class, spec, level, slot,
//! quality)" cache. It is the first thing consumed by the runtime
//! equipment query path — `Query(level, clazz, spec, slot, quality)`
//! simply returns the vector at that key.
//!
//! # Two code paths
//!
//! * **DB-loaded** — if the `ai_playerbot_equip_cache` table is
//!   populated, the legacy code skips the expensive build and just
//!   streams the rows into `equipCache[key]`. [`load_equip_cache_rows`]
//!   is the Rust port of that path.
//! * **Built fresh** — when the table is empty, the legacy code iterates
//!   `class × level × slot × spec × quality × prototypes` and applies a
//!   dozen filter rules. [`build_equip_cache`] is the Rust port of that
//!   path; it depends on the item-info cache (for cached `min_level` and
//!   `GetStatWeight`) built earlier by
//!   [`super::item_info::build_item_info_cache`].
//!
//! # Body / tabard special case
//!
//! Shirts (`EQUIPMENT_SLOT_BODY`) and tabards (`EQUIPMENT_SLOT_TABARD`)
//! sit outside the normal stat-weight gate — the legacy code adds every
//! prototype whose `InventoryType` matches the slot, deduped, and writes
//! them to the two fixed keys `(60, 1, 1, BODY, 1)` and
//! `(60, 1, 1, TABARD, 1)`. We replicate that exactly: the Rust port
//! scans prototypes once up front, then inserts the two lists at the
//! same fixed keys after the main loop finishes.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hash, Hasher};

use rayon::prelude::*;

use playerbot_world::{BotEquipCacheRow, BotItemPrototype};

use super::equip_filter::{can_equip_armor, can_equip_item, class, item_class};
use super::item_info::ItemInfoCache;
use super::slots::{self, slot};
use super::types::BotEquipKey;
use super::unavailable_ids::is_unavailable;

// ── Constants mirroring the C++ ────────────────────────────────────────────

/// `EQUIPMENT_SLOT_END` from `playerbot_world` `Player.h` — the exclusive upper
/// bound on equip-slot iteration. Slots `0..=18` are valid targets.
pub const EQUIPMENT_SLOT_END: u8 = 19;

/// `ITEM_QUALITY_POOR` through `ITEM_QUALITY_ARTIFACT` — the inclusive
/// range the legacy loop iterates over.
pub const ITEM_QUALITY_POOR: u32 = 0;
/// Inclusive upper bound for the quality iteration.
pub const ITEM_QUALITY_ARTIFACT: u32 = 6;

/// Matches the legacy `MAX_STAT_SCALES` — weight-scale ids run 1..=32.
pub const MAX_STAT_SCALES: u32 = 32;

/// `CLASSMASK_ALL_PLAYABLE`. `WotLK` includes death knight (bit 6),
/// Classic and TBC do not. Mirrors the same constant in
/// [`super::item_info`].
#[cfg(feature = "wotlk")]
const CLASSMASK_ALL_PLAYABLE: u32 = 0x5FF;
#[cfg(not(feature = "wotlk"))]
const CLASSMASK_ALL_PLAYABLE: u32 = 0x5DF;

/// `MAX_CLASSES` exclusive upper bound for the class iteration
/// (`CLASS_WARRIOR..MAX_CLASSES`). `CMaNGOS` classes are numbered 1..=11.
const MAX_CLASSES: u8 = 12;

/// The fixed level used by the body/tabard special-case keys. The legacy
/// code hardcodes `60` here (the vanilla max level) even on TBC/WotLK —
/// shirts and tabards are level-agnostic so the key just needs to be
/// stable.
const BODY_TABARD_FIXED_LEVEL: u32 = 60;

/// Version stamp for the equip-cache *build logic*. Bump this whenever the
/// filter rules in [`build_equip_cache`], the [`is_unavailable`] set, or the
/// [`super::item_info`] stat-weight derivation change in a way that would make
/// a previously-persisted cache wrong. It is folded into [`fingerprint`], so a
/// bump forces every persisted `ai_playerbot_equip_cache` to be rebuilt on the
/// next boot.
/// Silvermoon: 2 = vendor rows carry their condition's reputation gate (item pool classifier).
/// 3 = creature drop sources only count creatures with a non-event spawn.
pub const EQUIP_CACHE_BUILDER_VERSION: u32 = 3;

// ── Cache types ────────────────────────────────────────────────────────────

/// Alias for the per-key item list. Mirrors the C++ typedef
/// `typedef std::vector<uint32> RandomItemList`.
pub type RandomItemList = Vec<u32>;

/// Top-level cache — `std::map<BotEquipKey, RandomItemList>`. A
/// [`BTreeMap`] preserves the legacy reverse-packed sort order the
/// [`BotEquipKey`] `Ord` impl encodes.
pub type BotEquipCache = BTreeMap<BotEquipKey, RandomItemList>;

// ── DB-loaded path ─────────────────────────────────────────────────────────

/// One row from `ai_playerbot_equip_cache`. The bridge is responsible
/// for running the `SELECT` and converting the six `uint32` columns into
/// this struct.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct EquipCacheRow {
    pub clazz: u8,
    pub spec: u8,
    pub level: u32,
    pub slot: u8,
    pub quality: u32,
    pub item_id: u32,
}

/// Load a pre-built equip cache from raw DB rows. Mirrors the legacy
/// `while (results->NextRow()) { equipCache[key].push_back(itemId); }`
/// pump at lines 3320-3334.
#[must_use]
pub fn load_equip_cache_rows(rows: &[EquipCacheRow]) -> BotEquipCache {
    let mut cache: BotEquipCache = BTreeMap::new();
    for row in rows {
        let key = BotEquipKey::new(row.level, row.clazz, row.spec, row.slot, row.quality);
        cache.entry(key).or_default().push(row.item_id);
    }
    cache
}

// ── Build path ─────────────────────────────────────────────────────────────

/// Inputs to [`build_equip_cache`]. Keeping this as a struct means the
/// function signature doesn't change when future passes need extra
/// context (e.g. an override unavailable-id set for tests).
pub struct EquipCacheBuildCtx<'a> {
    /// All item prototypes to scan. The legacy code iterates
    /// `sItemStorage`; the manager supplies the sorted list up front.
    pub prototypes: &'a [BotItemPrototype],
    /// Weight-scale slice used only to learn which (class, spec)
    /// combinations exist. The actual stat weights are read from
    /// `item_info`.
    pub scales: &'a [super::types::WeightScale],
    /// Per-item metadata from [`super::item_info::build_item_info_cache`]
    /// — provides `GetStatWeight` and `GetMinLevelFromCache`.
    pub item_info: &'a ItemInfoCache,
    /// Inclusive max bot level (capped by server config in the legacy
    /// code at `sPlayerbotAIConfig.randomBotMaxLevel`).
    pub max_level: u32,
}

/// Fast lookup mirroring the C++
/// `RandomItemMgr::GetStatWeight(itemId, specId)`.
///
/// Returns zero for any combination that doesn't have a cached entry.
#[inline]
#[must_use]
fn get_stat_weight(item_info: &ItemInfoCache, item_id: u32, spec_id: u32) -> u32 {
    if spec_id == 0 || item_id == 0 {
        return 0;
    }
    item_info
        .get(&item_id)
        .map_or(0, |entry| entry.weight(spec_id))
}

/// Fast lookup mirroring the C++
/// `RandomItemMgr::GetMinLevelFromCache(itemId)`.
#[inline]
#[must_use]
fn get_min_level(item_info: &ItemInfoCache, item_id: u32) -> u32 {
    item_info.get(&item_id).map_or(0, |entry| entry.min_level)
}

/// Scan `prototypes` once and collect the body / tabard item lists. The
/// legacy code inlines this inside the main loop and runs it once per
/// `(class, level, spec, quality)` combination — a staggering amount of
/// wasted work, but the resulting lists are identical for every key.
/// The Rust port precomputes them once.
fn collect_body_tabard_lists(prototypes: &[BotItemPrototype]) -> (RandomItemList, RandomItemList) {
    let mut shirts: RandomItemList = Vec::new();
    let mut tabards: RandomItemList = Vec::new();

    for proto in prototypes {
        if is_unavailable(proto.item_id) {
            continue;
        }

        let inv = u8::try_from(proto.inventory_type).unwrap_or(0);

        if slots::slot_accepts(slot::BODY, inv) && !shirts.contains(&proto.item_id) {
            shirts.push(proto.item_id);
        }
        if slots::slot_accepts(slot::TABARD, inv) && !tabards.contains(&proto.item_id) {
            tabards.push(proto.item_id);
        }
    }

    (shirts, tabards)
}

/// Main entry point — mirrors `RandomItemMgr::BuildEquipCache` in
/// purpose. Returns the populated equip cache keyed by `BotEquipKey`.
#[must_use]
pub fn build_equip_cache(ctx: &EquipCacheBuildCtx<'_>) -> BotEquipCache {
    // Precompute body/tabard once — see [`collect_body_tabard_lists`].
    let (shirts, tabards) = collect_body_tabard_lists(ctx.prototypes);

    // Build an (class -> Vec<&WeightScale>) index so the innermost loop
    // doesn't rescan the scale slice for every prototype.
    let mut scales_by_class: std::collections::HashMap<u8, Vec<&super::types::WeightScale>> =
        std::collections::HashMap::new();
    for scale in ctx.scales {
        if scale.info.id == 0 {
            continue;
        }
        scales_by_class
            .entry(scale.info.class_id)
            .or_default()
            .push(scale);
    }

    // Flatten the outer key-space into independent `(class, scales, level)`
    // work units. Every unit produces a disjoint set of `(key, items)`
    // pairs — no two units ever write the same `BotEquipKey` — so the units
    // can be built in parallel and merged with no coordination.
    let units: Vec<(u8, &Vec<&super::types::WeightScale>, u32)> = (class::WARRIOR..MAX_CLASSES)
        .filter(|&clazz| {
            let class_bit = 1u32 << (u32::from(clazz).saturating_sub(1));
            (class_bit & CLASSMASK_ALL_PLAYABLE) != 0
        })
        .filter_map(|clazz| scales_by_class.get(&clazz).map(|scales| (clazz, scales)))
        .flat_map(|(clazz, scales)| (1u32..=ctx.max_level).map(move |level| (clazz, scales, level)))
        .collect();

    // Parallel fan-out: one task per `(class, level)`. rayon work-stealing
    // balances the per-class spec-count variance across `≈classes × max_level`
    // units (far more than core count). The merge is order-independent —
    // `BotEquipCache` is keyed by `BotEquipKey`, and per-key item order is
    // preserved because each task scans `ctx.prototypes` in order, so the
    // result is bit-identical to the sequential build.
    let mut cache: BotEquipCache = units
        .into_par_iter()
        .flat_map_iter(|(clazz, class_scales, level)| {
            let mut out: Vec<(BotEquipKey, RandomItemList)> = Vec::new();
            for slot_id in 0u8..EQUIPMENT_SLOT_END {
                // Body / tabard slots are handled once at the end of
                // the function via the pre-computed lists — the legacy
                // code's inline loop body for those slots is equivalent
                // to inserting the same list at every key, so we skip
                // them here to keep the cache compact.
                if slot_id == slot::BODY || slot_id == slot::TABARD {
                    continue;
                }

                for scale in class_scales {
                    let spec_id = scale.info.id;
                    if spec_id == 0 || spec_id > MAX_STAT_SCALES {
                        continue;
                    }

                    for quality in ITEM_QUALITY_POOR..=ITEM_QUALITY_ARTIFACT {
                        let key = BotEquipKey::new(
                            level,
                            clazz,
                            u8::try_from(spec_id).unwrap_or(0),
                            slot_id,
                            quality,
                        );
                        let mut items: RandomItemList = Vec::new();

                        for proto in ctx.prototypes {
                            if proto.quality != key.quality {
                                continue;
                            }
                            if is_unavailable(proto.item_id) {
                                continue;
                            }

                            // Stat-weight gate — cached from item_info.
                            let stat_weight =
                                get_stat_weight(ctx.item_info, proto.item_id, spec_id);
                            if stat_weight == 0 {
                                continue;
                            }
                            // "Useless" filler items (weight == 1) only
                            // survive past level 30 if they have a
                            // random-property roll.
                            if stat_weight == 1 && level > 30 && proto.random_property == 0 {
                                continue;
                            }

                            let min_level = get_min_level(ctx.item_info, proto.item_id);
                            if min_level > level {
                                continue;
                            }
                            // Level window: within 20 levels below `level`.
                            if level.saturating_sub(min_level) > 20 {
                                continue;
                            }

                            // Class gate (weapon/armor/container/projectile only).
                            if proto.class_id != item_class::WEAPON
                                && proto.class_id != item_class::ARMOR
                                && proto.class_id != item_class::CONTAINER
                                && proto.class_id != item_class::PROJECTILE
                            {
                                continue;
                            }

                            if !can_equip_item(key, proto, min_level) {
                                continue;
                            }

                            // Armor class-specific filter (plate at 40+, etc.).
                            if proto.class_id == item_class::ARMOR
                                && is_armor_body_slot(slot_id)
                                && !can_equip_armor(clazz, spec_id, level, proto)
                            {
                                continue;
                            }

                            // Rogue offhand must be a weapon.
                            if slot_id == slot::OFFHAND
                                && key.clazz == class::ROGUE
                                && proto.class_id != item_class::WEAPON
                            {
                                continue;
                            }

                            items.push(proto.item_id);
                        }

                        out.push((key, items));
                    }
                }
            }
            out
        })
        .collect();

    // Insert the body / tabard lists at their fixed keys.
    let tabard_key = BotEquipKey::new(BODY_TABARD_FIXED_LEVEL, 1, 1, slot::TABARD, 1);
    let shirt_key = BotEquipKey::new(BODY_TABARD_FIXED_LEVEL, 1, 1, slot::BODY, 1);
    cache.insert(tabard_key, tabards);
    cache.insert(shirt_key, shirts);

    cache
}

// ── Persistence (fingerprint + row conversion) ──────────────────────────────

/// Fingerprint of every input the equip cache is built from. A persisted
/// `ai_playerbot_equip_cache` is reusable on the next boot **iff** the stored
/// fingerprint equals the one this returns; otherwise the cache is stale and
/// must be rebuilt.
///
/// The hash folds:
/// * [`EQUIP_CACHE_BUILDER_VERSION`] — the build/filter logic version,
/// * the expansion class-mask ([`CLASSMASK_ALL_PLAYABLE`]),
/// * `max_level` (`randomBotMaxLevel`),
/// * per item, the prototype fields the equip filters read directly
///   (`quality`, `bonding`, `class_id`, `sub_class`, `inventory_type`,
///   `required_level`, `random_property`, the unavailable-flag bit of
///   `duration`),
/// * per item, its `item_info` entry (`min_level` + the `(spec, weight)`
///   vector). `item_info` is itself derived from prototype stats, weight
///   scales, and the quest/vendor/drop classifier, so hashing it captures all
///   of those upstream inputs at once.
///
/// Per-item hashes are combined with `wrapping_add`, so the result is
/// independent of prototype slice order (robust against a changed `ORDER BY`).
/// The hasher is a fixed-seed [`foldhash`] state, so the value is stable across
/// processes and restarts.
#[must_use]
pub fn fingerprint(
    prototypes: &[BotItemPrototype],
    item_info: &ItemInfoCache,
    max_level: u32,
) -> i64 {
    let state = foldhash::fast::FixedState::default();

    // Header — global inputs that don't vary per item.
    let mut header = state.build_hasher();
    EQUIP_CACHE_BUILDER_VERSION.hash(&mut header);
    CLASSMASK_ALL_PLAYABLE.hash(&mut header);
    max_level.hash(&mut header);
    prototypes.len().hash(&mut header);
    let mut acc: u64 = header.finish();

    for proto in prototypes {
        let mut h = state.build_hasher();
        proto.item_id.hash(&mut h);
        proto.quality.hash(&mut h);
        proto.bonding.hash(&mut h);
        proto.class_id.hash(&mut h);
        proto.sub_class.hash(&mut h);
        proto.inventory_type.hash(&mut h);
        proto.required_level.hash(&mut h);
        proto.random_property.hash(&mut h);
        // The equip filter only reads the top "unavailable" bit of `duration`.
        (proto.duration & 0x8000_0000).hash(&mut h);

        // Computed item-info inputs (captures stats / scales / classifier).
        if let Some(info) = item_info.get(&proto.item_id) {
            info.min_level.hash(&mut h);
            let mut weights: Vec<(u32, u32)> =
                info.weights.iter().map(|(&spec, &w)| (spec, w)).collect();
            weights.sort_unstable();
            weights.hash(&mut h);
        }

        acc = acc.wrapping_add(h.finish());
    }

    // Reinterpret the bits as i64 for `bigint` storage — bit-preserving, so
    // the round-trip through the DB compares equal.
    i64::from_ne_bytes(acc.to_ne_bytes())
}

/// Flatten a built [`BotEquipCache`] into the flat row form persisted in
/// `ai_playerbot_equip_cache` — one row per `(key, item_id)`.
#[must_use]
pub fn cache_to_rows(cache: &BotEquipCache) -> Vec<BotEquipCacheRow> {
    let mut rows = Vec::with_capacity(cache.values().map(Vec::len).sum());
    for (key, items) in cache {
        for &item_id in items {
            rows.push(BotEquipCacheRow {
                clazz: u32::from(key.clazz),
                spec: u32::from(key.spec),
                level: key.level,
                slot: u32::from(key.slot),
                quality: key.quality,
                item_id,
            });
        }
    }
    rows
}

/// Rebuild the in-memory cache from the flat `ai_playerbot_equip_cache` rows
/// returned by [`playerbot_world::ItemWorld::query_equip_cache_rows`].
#[must_use]
pub fn load_pod_equip_cache_rows(rows: &[BotEquipCacheRow]) -> BotEquipCache {
    let mut cache: BotEquipCache = BTreeMap::new();
    for row in rows {
        let key = BotEquipKey::new(
            row.level,
            u8::try_from(row.clazz).unwrap_or(0),
            u8::try_from(row.spec).unwrap_or(0),
            u8::try_from(row.slot).unwrap_or(0),
            row.quality,
        );
        cache.entry(key).or_default().push(row.item_id);
    }
    cache
}

/// True if `slot_id` is one of the armor body slots the legacy
/// `BuildEquipCache` checks for the `CanEquipArmor` gate (head, shoulders,
/// chest, waist, legs, feet, wrists, hands).
#[inline]
#[must_use]
fn is_armor_body_slot(slot_id: u8) -> bool {
    matches!(
        slot_id,
        slot::HEAD
            | slot::SHOULDERS
            | slot::CHEST
            | slot::WAIST
            | slot::LEGS
            | slot::FEET
            | slot::WRISTS
            | slot::HANDS
    )
}

// ── Query ──────────────────────────────────────────────────────────────────

/// Mirrors `RandomItemMgr::Query(level, clazz, spec, slot, quality)`.
/// Returns an empty slice when the key is absent from the cache.
#[must_use]
pub fn query_equip_cache(
    cache: &BotEquipCache,
    level: u32,
    clazz: u8,
    spec: u8,
    slot: u8,
    quality: u32,
) -> &[u32] {
    let key = BotEquipKey::new(level, clazz, spec, slot, quality);
    cache.get(&key).map_or(&[][..], Vec::as_slice)
}

// ── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::itempool::equip_filter::{armor_sub, bonding};
    use crate::itempool::types::{ItemInfoEntry, WeightScale, WeightScaleInfo};

    fn scale(id: u32, name: &str, class_id: u8) -> WeightScale {
        WeightScale {
            info: WeightScaleInfo {
                id,
                name: name.to_string(),
                class_id,
            },
            stats: Vec::new(),
        }
    }

    fn warrior_scales() -> Vec<WeightScale> {
        vec![scale(1, "arms", class::WARRIOR)]
    }

    /// Build a minimally-valid mail chest prototype at the given item id
    /// and required level, quality `NORMAL` (2). Mail is used so the
    /// warrior `CanEquipArmor` gate (warriors <40 need mail) accepts it.
    fn chest_proto(item_id: u32, required_level: u32) -> BotItemPrototype {
        BotItemPrototype {
            item_id,
            class_id: item_class::ARMOR,
            sub_class: armor_sub::MAIL,
            inventory_type: u32::from(slots::inv::CHEST),
            quality: 2,
            required_level,
            allowable_class: -1,
            bonding: bonding::NO_BIND,
            ..Default::default()
        }
    }

    /// Convenience: build an item-info cache populated with one entry
    /// per prototype, each claiming a fixed stat weight of 10 for
    /// spec 1 and a `min_level` matching `required_level`.
    fn make_item_info(prototypes: &[BotItemPrototype], spec_id: u32) -> ItemInfoCache {
        let mut cache: ItemInfoCache = ItemInfoCache::new();
        for proto in prototypes {
            let mut entry = ItemInfoEntry::new(proto.item_id);
            entry.min_level = proto.required_level;
            entry.weights.insert(spec_id, 10);
            cache.insert(proto.item_id, entry);
        }
        cache
    }

    #[test]
    fn packed_key_order_matches_legacy() {
        let lo = BotEquipKey::new(10, 1, 1, 0, 1);
        let hi = BotEquipKey::new(60, 1, 1, 0, 1);
        // Legacy operator< returns `other.key < this->key` — reverse.
        assert!(hi < lo);
    }

    #[test]
    fn load_equip_cache_rows_groups_items_per_key() {
        let rows = vec![
            EquipCacheRow {
                clazz: 1,
                spec: 1,
                level: 60,
                slot: slot::HEAD,
                quality: 3,
                item_id: 1001,
            },
            EquipCacheRow {
                clazz: 1,
                spec: 1,
                level: 60,
                slot: slot::HEAD,
                quality: 3,
                item_id: 1002,
            },
            EquipCacheRow {
                clazz: 1,
                spec: 1,
                level: 60,
                slot: slot::CHEST,
                quality: 3,
                item_id: 2001,
            },
        ];
        let cache = load_equip_cache_rows(&rows);
        assert_eq!(cache.len(), 2);
        let head = query_equip_cache(&cache, 60, 1, 1, slot::HEAD, 3);
        assert_eq!(head, &[1001, 1002][..]);
        let chest = query_equip_cache(&cache, 60, 1, 1, slot::CHEST, 3);
        assert_eq!(chest, &[2001][..]);
    }

    #[test]
    fn query_missing_key_returns_empty() {
        let cache: BotEquipCache = BTreeMap::new();
        assert!(query_equip_cache(&cache, 60, 1, 1, slot::HEAD, 3).is_empty());
    }

    #[test]
    fn build_empty_prototypes_still_inserts_body_tabard_fixed_keys() {
        let scales = warrior_scales();
        let item_info = ItemInfoCache::new();
        let ctx = EquipCacheBuildCtx {
            prototypes: &[],
            scales: &scales,
            item_info: &item_info,
            max_level: 1,
        };
        let cache = build_equip_cache(&ctx);
        // Even with no prototypes, the fixed keys exist with empty lists.
        let tabard = query_equip_cache(&cache, BODY_TABARD_FIXED_LEVEL, 1, 1, slot::TABARD, 1);
        let shirt = query_equip_cache(&cache, BODY_TABARD_FIXED_LEVEL, 1, 1, slot::BODY, 1);
        assert_eq!(tabard, &[] as &[u32]);
        assert_eq!(shirt, &[] as &[u32]);
    }

    #[test]
    fn build_places_shirt_and_tabard_at_fixed_keys() {
        let shirt = BotItemPrototype {
            item_id: 10,
            class_id: item_class::ARMOR,
            sub_class: armor_sub::CLOTH,
            inventory_type: u32::from(slots::inv::BODY),
            quality: 1,
            ..Default::default()
        };

        let tabard = BotItemPrototype {
            item_id: 20,
            class_id: item_class::ARMOR,
            sub_class: armor_sub::CLOTH,
            inventory_type: u32::from(slots::inv::TABARD),
            quality: 1,
            ..Default::default()
        };

        let prototypes = vec![shirt, tabard];
        let scales = warrior_scales();
        let item_info = ItemInfoCache::new();
        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 1,
        };
        let cache = build_equip_cache(&ctx);
        let shirts = query_equip_cache(&cache, BODY_TABARD_FIXED_LEVEL, 1, 1, slot::BODY, 1);
        let tabards = query_equip_cache(&cache, BODY_TABARD_FIXED_LEVEL, 1, 1, slot::TABARD, 1);
        assert_eq!(shirts, &[10][..]);
        assert_eq!(tabards, &[20][..]);
    }

    #[test]
    fn build_includes_eligible_chest_in_warrior_key() {
        let proto = chest_proto(500, 20);
        let prototypes = vec![proto];
        let scales = warrior_scales();
        let item_info = make_item_info(&prototypes, 1);

        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 25,
        };
        let cache = build_equip_cache(&ctx);
        // (level=25, warrior, spec=1, CHEST, quality=2) — the proto
        // has required_level=20 (within the 20-level window), quality 2
        // and is plate (warrior-friendly even at 40+, though we're at 25).
        let items = query_equip_cache(&cache, 25, class::WARRIOR, 1, slot::CHEST, 2);
        assert!(
            items.contains(&500),
            "chest should be in cache, got {items:?}"
        );
    }

    #[test]
    fn build_skips_out_of_window_min_level() {
        // min_level 5 vs target level 40 — delta > 20, should be skipped.
        let proto = chest_proto(501, 5);
        let prototypes = vec![proto];
        let scales = warrior_scales();
        let item_info = make_item_info(&prototypes, 1);

        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 45,
        };
        let cache = build_equip_cache(&ctx);
        let items = query_equip_cache(&cache, 40, class::WARRIOR, 1, slot::CHEST, 2);
        assert!(!items.contains(&501));
    }

    #[test]
    fn build_skips_when_min_level_above_target() {
        let proto = chest_proto(502, 50);
        let prototypes = vec![proto];
        let scales = warrior_scales();
        let item_info = make_item_info(&prototypes, 1);

        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 45,
        };
        let cache = build_equip_cache(&ctx);
        let items = query_equip_cache(&cache, 45, class::WARRIOR, 1, slot::CHEST, 2);
        assert!(!items.contains(&502));
    }

    #[test]
    fn build_skips_quality_mismatch() {
        let mut proto = chest_proto(503, 20);
        proto.quality = 3; // uncommon vs queried quality 2
        let prototypes = vec![proto];
        let scales = warrior_scales();
        let item_info = make_item_info(&prototypes, 1);

        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 25,
        };
        let cache = build_equip_cache(&ctx);
        let items = query_equip_cache(&cache, 25, class::WARRIOR, 1, slot::CHEST, 2);
        assert!(!items.contains(&503));
        // But the quality-3 key should contain it.
        let items3 = query_equip_cache(&cache, 25, class::WARRIOR, 1, slot::CHEST, 3);
        assert!(items3.contains(&503));
    }

    #[test]
    fn build_skips_zero_stat_weight() {
        // item_info cache without a weight entry → GetStatWeight returns 0.
        let proto = chest_proto(504, 20);
        let prototypes = vec![proto];
        let scales = warrior_scales();
        let item_info: ItemInfoCache = {
            let mut c = ItemInfoCache::new();
            let mut e = ItemInfoEntry::new(504);
            e.min_level = 20;
            // no weights inserted — get returns 0
            c.insert(504, e);
            c
        };

        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 25,
        };
        let cache = build_equip_cache(&ctx);
        let items = query_equip_cache(&cache, 25, class::WARRIOR, 1, slot::CHEST, 2);
        assert!(!items.contains(&504));
    }

    #[test]
    fn build_skips_weight_one_above_level_30_without_random_property() {
        let proto = chest_proto(505, 30);
        let prototypes = vec![proto];
        let scales = warrior_scales();
        // weight of exactly 1 → culled at levels > 30 unless random_property.
        let mut item_info: ItemInfoCache = ItemInfoCache::new();
        let mut e = ItemInfoEntry::new(505);
        e.min_level = 30;
        e.weights.insert(1, 1);
        item_info.insert(505, e);

        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 35,
        };
        let cache = build_equip_cache(&ctx);
        // level 31 is > 30 → should be skipped
        let items = query_equip_cache(&cache, 31, class::WARRIOR, 1, slot::CHEST, 2);
        assert!(!items.contains(&505));
        // level 30 is not > 30 → still included
        let items30 = query_equip_cache(&cache, 30, class::WARRIOR, 1, slot::CHEST, 2);
        assert!(items30.contains(&505));
    }

    #[test]
    fn build_weight_one_with_random_property_survives_past_30() {
        let mut proto = chest_proto(506, 30);
        proto.random_property = 42;
        let prototypes = vec![proto];
        let scales = warrior_scales();
        let mut item_info: ItemInfoCache = ItemInfoCache::new();
        let mut e = ItemInfoEntry::new(506);
        e.min_level = 30;
        e.weights.insert(1, 1);
        item_info.insert(506, e);

        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 35,
        };
        let cache = build_equip_cache(&ctx);
        let items = query_equip_cache(&cache, 35, class::WARRIOR, 1, slot::CHEST, 2);
        assert!(items.contains(&506));
    }

    #[test]
    fn build_filters_rogue_offhand_non_weapon() {
        // A shield prototype offered to a rogue in OFFHAND — rejected.
        let shield = BotItemPrototype {
            item_id: 700,
            class_id: item_class::ARMOR,
            sub_class: armor_sub::SHIELD,
            inventory_type: u32::from(slots::inv::SHIELD),
            quality: 2,
            required_level: 20,
            allowable_class: -1,
            bonding: bonding::NO_BIND,
            ..Default::default()
        };

        let prototypes = vec![shield];
        let scales = vec![scale(1, "assassination", class::ROGUE)];
        let item_info = make_item_info(&prototypes, 1);

        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 25,
        };
        let cache = build_equip_cache(&ctx);
        let items = query_equip_cache(&cache, 25, class::ROGUE, 1, slot::OFFHAND, 2);
        assert!(!items.contains(&700));
    }

    #[test]
    fn build_filters_armor_by_can_equip_armor_for_warrior_at_40_plus() {
        // A cloth chest offered to a warrior at level 40+ — CanEquipArmor
        // rejects it because warriors need plate (or cloak) at 40+.
        let cloth = BotItemPrototype {
            item_id: 800,
            class_id: item_class::ARMOR,
            sub_class: armor_sub::CLOTH,
            inventory_type: u32::from(slots::inv::CHEST),
            quality: 2,
            required_level: 40,
            allowable_class: -1,
            bonding: bonding::NO_BIND,
            ..Default::default()
        };

        let prototypes = vec![cloth];
        let scales = warrior_scales();
        let item_info = make_item_info(&prototypes, 1);

        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 45,
        };
        let cache = build_equip_cache(&ctx);
        let items = query_equip_cache(&cache, 45, class::WARRIOR, 1, slot::CHEST, 2);
        assert!(!items.contains(&800));
    }

    #[test]
    fn parallel_build_is_deterministic() {
        // Arrange — a fixture broad enough to span many parallel `(class,
        // level)` work units across multiple qualities, so a scheduling-order
        // bug in the merge would surface as a difference between two runs.
        let prototypes: Vec<BotItemPrototype> = (0..32u32)
            .map(|i| {
                let mut p = chest_proto(2000 + i, 1 + i);
                p.quality = i % 5; // spread across qualities 0..=4
                p
            })
            .collect();
        let scales = warrior_scales();
        // `make_item_info` keys each entry's min_level off the proto's
        // required_level; the spread of required_levels (1..=32) keeps the
        // low-level keys populated.
        let item_info = make_item_info(&prototypes, 1);
        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 50,
        };

        // Act — build twice through the parallel path.
        let first = build_equip_cache(&ctx);
        let second = build_equip_cache(&ctx);

        // Assert — identical output (order-independent merge), and the build
        // populated real keys beyond the two body/tabard fixed keys.
        assert_eq!(first, second);
        assert!(
            first.len() > 2,
            "expected real equip keys, got only {}",
            first.len()
        );
    }

    #[test]
    fn cache_to_rows_round_trips_through_load() {
        // Arrange — a built cache with at least one real key.
        let prototypes = vec![chest_proto(500, 20)];
        let scales = warrior_scales();
        let item_info = make_item_info(&prototypes, 1);
        let ctx = EquipCacheBuildCtx {
            prototypes: &prototypes,
            scales: &scales,
            item_info: &item_info,
            max_level: 25,
        };
        let cache = build_equip_cache(&ctx);

        // Act — flatten to rows and reload.
        let reloaded = load_pod_equip_cache_rows(&cache_to_rows(&cache));

        // Assert — every non-empty key round-trips exactly. Empty-list keys are
        // dropped on persist because a missing key and an empty-list key are
        // query-identical (see `query_equip_cache`), so dropping them is lossless.
        let mut expected = cache.clone();
        expected.retain(|_, items| !items.is_empty());
        assert!(!expected.is_empty(), "fixture should yield a non-empty key");
        assert_eq!(expected, reloaded);
    }

    #[test]
    fn fingerprint_is_stable_for_identical_inputs() {
        let prototypes = vec![chest_proto(500, 20)];
        let item_info = make_item_info(&prototypes, 1);
        assert_eq!(
            fingerprint(&prototypes, &item_info, 60),
            fingerprint(&prototypes, &item_info, 60)
        );
    }

    #[test]
    fn fingerprint_changes_with_max_level() {
        let prototypes = vec![chest_proto(500, 20)];
        let item_info = make_item_info(&prototypes, 1);
        assert_ne!(
            fingerprint(&prototypes, &item_info, 60),
            fingerprint(&prototypes, &item_info, 50)
        );
    }

    #[test]
    fn fingerprint_changes_when_prototype_field_changes() {
        let prototypes = vec![chest_proto(500, 20)];
        let item_info = make_item_info(&prototypes, 1);
        let base = fingerprint(&prototypes, &item_info, 60);

        let mut mutated = prototypes.clone();
        // Flip an equip-relevant field the filter reads.
        if let Some(first) = mutated.first_mut() {
            first.quality = 5;
        }
        assert_ne!(base, fingerprint(&mutated, &item_info, 60));
    }

    #[test]
    fn fingerprint_changes_when_item_info_weight_changes() {
        let prototypes = vec![chest_proto(500, 20)];
        let base = fingerprint(&prototypes, &make_item_info(&prototypes, 1), 60);

        // Same prototypes, a different computed stat weight — captures a stat /
        // weight-scale / classifier edit that flows through item_info.
        let mut heavier = ItemInfoCache::new();
        let mut entry = ItemInfoEntry::new(500);
        entry.min_level = 20;
        entry.weights.insert(1, 99);
        heavier.insert(500, entry);
        assert_ne!(base, fingerprint(&prototypes, &heavier, 60));
    }
}
