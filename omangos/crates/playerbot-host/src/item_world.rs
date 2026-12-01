//! The native [`ItemWorld`] — the playerbot item pool's reference-data source.
//!
//! [`itempool::host::install`](playerbot::itempool::host::install) is given one of these at world
//! boot; the item pool calls [`query_item_prototypes`](ItemWorld::query_item_prototypes) once to
//! build its cache, then serves the factory's gear/enchant/consumable selection. Static data comes
//! from the world reference tables (`item_template`, `quest_template`, `npc_vendor`,
//! `item_enchantment_template`, the `ai_playerbot_weightscale*` seed) and the DBC stores; per-player
//! data comes from the characters tables (both live in the `vanilla` schema of the one pool). The
//! equip/rarity/random caches are left empty so the pool rebuilds them in RAM.
//!
//! The query bodies are filled in per Phase-F slice (F3a prototypes, F3b DBC lookups, F3c
//! quest/vendor, F3d enchant+weightscales, F3e per-player); this module starts as the install
//! scaffold with the final-form helpers (`urand_range`, `log_debug`, the empty caches) in place.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use dbc::Dbc;
use playerbot_world::{
    BotCraftSkillItemRow, BotCraftableReagentRow, BotCraftingReagentRow, BotEnchantInfo,
    BotEquipCacheRow, BotGemPropertiesRow, BotItemDropRow, BotItemEnchantmentRow,
    BotItemProtoDamage, BotItemProtoSocket, BotItemProtoSpellRef, BotItemProtoStat,
    BotItemPrototype, BotItemRarityRow, BotPlayerItemCtx, BotQuestItemRow, BotRandomCacheRow,
    BotSpellEntryInfo, BotVendorItemRow, BotWeightScaleRow, BotWeightScaleStatRow, ItemWorld,
    QuestStatus, TalentTabInfo,
};
use rand::Rng;
use sqlx::PgPool;

/// The native item-pool reference-data source (see module docs). Holds the one DB pool (world +
/// character tables, `vanilla` schema) and the shared DBC stores.
pub struct NativeItemWorld {
    pool: PgPool,
    dbc: Arc<Dbc>,
    /// A Tokio handle so the synchronous `ItemWorld` queries can drive the async pool; sound only
    /// off a Tokio worker (the item-pool init + factory run on the dedicated bot-manager thread).
    rt: tokio::runtime::Handle,
    /// Memoised `spell_template` rows keyed by spell id. `spell_template` is static reference data
    /// (immutable at runtime), and the enchant-weight scoring used by `PlayerbotFactory` resolves the
    /// same handful of enchant spells over and over — once per sort comparison, per bot, per level-up.
    /// Caching it collapses millions of synchronous per-tick DB round-trips down to one query per
    /// distinct spell id, mirroring CMaNGOS reading spell data from the in-RAM `sSpellStore`/`sSpellMgr`
    /// rather than the DB. `None` is cached too (a missing spell is a stable answer).
    spell_cache: parking_lot::RwLock<HashMap<u32, Option<BotSpellEntryInfo>>>,
}

impl NativeItemWorld {
    /// Build the item world over `pool` (the `vanilla`-schema DB), the `dbc` stores, and a runtime
    /// handle `rt` used to drive the async queries from the synchronous trait.
    #[must_use]
    pub fn new(pool: PgPool, dbc: Arc<Dbc>, rt: tokio::runtime::Handle) -> Self {
        Self {
            pool,
            dbc,
            rt,
            spell_cache: parking_lot::RwLock::new(HashMap::new()),
        }
    }

    /// Run a DB future to completion from whatever thread the item pool is reached on (the manager
    /// thread at boot, or a map-task worker during the in-map tick). See [`crate::rt_bridge`].
    fn block_on<F: std::future::Future>(&self, fut: F) -> F::Output {
        crate::rt_bridge::block_anywhere(&self.rt, fut)
    }

    /// Every `vanilla.conditions` row by entry, for [`vendor_condition_rep_gate`].
    fn load_vendor_conditions(&self) -> HashMap<u32, ConditionRow> {
        // `type` is a smallint column; widen it in SQL so it decodes into the `i32` field (an
        // INT2 → `i32` decode is a runtime error that left every vendor gate unloaded).
        let sql = "SELECT condition_entry, type::int4 AS type, value1, value2, value3, value4 \
                   FROM vanilla.conditions";
        self.block_on(async {
            sqlx::query_as::<_, ConditionRow>(sql)
                .fetch_all(&self.pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "loading conditions for the item pool's vendor gates");
            Vec::new()
        })
        .into_iter()
        .map(|row| (row.condition_entry.unsigned_abs(), row))
        .collect()
    }
}

/// One `vanilla.item_template` row, decoded with its native column types before mapping
/// to [`BotItemPrototype`]. Field names match the column names (sqlx `FromRow`); `class_`
/// is the lone rename (Rust keyword).
#[derive(sqlx::FromRow)]
struct ItemTemplateRow {
    entry: i32,
    #[sqlx(rename = "class")]
    class_: i16,
    subclass: i16,
    name: String,
    quality: i16,
    flags: i64,
    buycount: i16,
    buyprice: i64,
    sellprice: i64,
    inventorytype: i16,
    allowableclass: i32,
    allowablerace: i32,
    itemlevel: i16,
    requiredlevel: i16,
    requiredskill: i32,
    requiredskillrank: i32,
    requiredspell: i32,
    requiredhonorrank: i32,
    requiredcityrank: i32,
    requiredreputationfaction: i32,
    requiredreputationrank: i32,
    maxcount: i32,
    stackable: i32,
    containerslots: i16,
    stat_type1: i16,
    stat_value1: i16,
    stat_type2: i16,
    stat_value2: i16,
    stat_type3: i16,
    stat_value3: i16,
    stat_type4: i16,
    stat_value4: i16,
    stat_type5: i16,
    stat_value5: i16,
    stat_type6: i16,
    stat_value6: i16,
    stat_type7: i16,
    stat_value7: i16,
    stat_type8: i16,
    stat_value8: i16,
    stat_type9: i16,
    stat_value9: i16,
    stat_type10: i16,
    stat_value10: i16,
    dmg_min1: f32,
    dmg_max1: f32,
    dmg_type1: i16,
    dmg_min2: f32,
    dmg_max2: f32,
    dmg_type2: i16,
    dmg_min3: f32,
    dmg_max3: f32,
    dmg_type3: i16,
    dmg_min4: f32,
    dmg_max4: f32,
    dmg_type4: i16,
    dmg_min5: f32,
    dmg_max5: f32,
    dmg_type5: i16,
    armor: i32,
    holy_res: i16,
    fire_res: i16,
    nature_res: i16,
    frost_res: i16,
    shadow_res: i16,
    arcane_res: i16,
    delay: i32,
    ammo_type: i16,
    rangedmodrange: f32,
    spellid_1: i32,
    spelltrigger_1: i16,
    spellcharges_1: i16,
    spellppmrate_1: f32,
    spellcooldown_1: i32,
    spellcategory_1: i32,
    spellcategorycooldown_1: i32,
    spellid_2: i32,
    spelltrigger_2: i16,
    spellcharges_2: i16,
    spellppmrate_2: f32,
    spellcooldown_2: i32,
    spellcategory_2: i32,
    spellcategorycooldown_2: i32,
    spellid_3: i32,
    spelltrigger_3: i16,
    spellcharges_3: i16,
    spellppmrate_3: f32,
    spellcooldown_3: i32,
    spellcategory_3: i32,
    spellcategorycooldown_3: i32,
    spellid_4: i32,
    spelltrigger_4: i16,
    spellcharges_4: i16,
    spellppmrate_4: f32,
    spellcooldown_4: i32,
    spellcategory_4: i32,
    spellcategorycooldown_4: i32,
    spellid_5: i32,
    spelltrigger_5: i16,
    spellcharges_5: i16,
    spellppmrate_5: f32,
    spellcooldown_5: i32,
    spellcategory_5: i32,
    spellcategorycooldown_5: i32,
    bonding: i16,
    pagetext: i32,
    languageid: i16,
    pagematerial: i16,
    startquest: i32,
    lockid: i32,
    material: i16,
    sheath: i16,
    randomproperty: i32,
    block: i32,
    itemset: i32,
    maxdurability: i32,
    area: i32,
    map: i16,
    bagfamily: i32,
    duration: i64,
    disenchantid: i32,
}

/// `item_template` integer/smallint/bigint columns are non-negative game values that fit a
/// u32; clamp out-of-range/negative sentinels to 0.
fn u32i(v: i32) -> u32 {
    u32::try_from(v).unwrap_or(0)
}
fn u32s(v: i16) -> u32 {
    u32::try_from(v).unwrap_or(0)
}
fn u32l(v: i64) -> u32 {
    u32::try_from(v).unwrap_or(0)
}
/// Narrow a non-negative game value back to the `smallint` / `integer` column types used by the
/// persisted equip cache; clamp the (impossible) out-of-range case to 0.
fn i16s(v: u32) -> i16 {
    i16::try_from(v).unwrap_or(0)
}
fn i32u(v: u32) -> i32 {
    i32::try_from(v).unwrap_or(0)
}

/// One persisted `vanilla.ai_playerbot_equip_cache` row in native column types.
#[derive(sqlx::FromRow)]
struct EquipCacheDbRow {
    clazz: i16,
    spec: i16,
    level: i32,
    slot: i16,
    quality: i16,
    item_id: i32,
}

/// The `vanilla.spell_template` columns the bot's [`BotSpellEntryInfo`] needs, in native column
/// types (Classic stores most `SpellEntry` scalars as bigint). `durationindex` resolves to ms via
/// `SpellDuration.dbc`; there is no `EffectMiscValueB` column (TBC+).
#[derive(sqlx::FromRow)]
struct SpellTemplateRow {
    school: i64,
    recoverytime: i64,
    procchance: i64,
    durationindex: i64,
    effect1: i64,
    effect2: i64,
    effect3: i64,
    effectapplyauraname1: i64,
    effectapplyauraname2: i64,
    effectapplyauraname3: i64,
    effectbasepoints1: i32,
    effectbasepoints2: i32,
    effectbasepoints3: i32,
    effectmiscvalue1: i32,
    effectmiscvalue2: i32,
    effectmiscvalue3: i32,
    effectdiesides1: i32,
    effectdiesides2: i32,
    effectdiesides3: i32,
    effecttriggerspell1: i64,
    effecttriggerspell2: i64,
    effecttriggerspell3: i64,
    effectitemtype1: i64,
    effectitemtype2: i64,
    effectitemtype3: i64,
    reagent1: i32,
    reagent2: i32,
    reagent3: i32,
    reagent4: i32,
    reagent5: i32,
    reagent6: i32,
    reagent7: i32,
    reagent8: i32,
    reagentcount1: i64,
    reagentcount2: i64,
    reagentcount3: i64,
    reagentcount4: i64,
    reagentcount5: i64,
    reagentcount6: i64,
    reagentcount7: i64,
    reagentcount8: i64,
    requiresspellfocus: i64,
    spellname: String,
}

/// The `vanilla.quest_template` columns a quest's reward / reward-choice item rows need.
#[derive(sqlx::FromRow)]
struct QuestTemplateRow {
    entry: i32,
    minlevel: i16,
    requiredclasses: i32,
    requiredraces: i32,
    zoneorsort: i16,
    specialflags: i16,
    rewrepfaction1: i32,
    rewrepvalue1: i32,
    rewitemid1: i32,
    rewitemid2: i32,
    rewitemid3: i32,
    rewitemid4: i32,
    rewchoiceitemid1: i32,
    rewchoiceitemid2: i32,
    rewchoiceitemid3: i32,
    rewchoiceitemid4: i32,
    rewchoiceitemid5: i32,
    rewchoiceitemid6: i32,
}

/// One `vanilla.npc_vendor` sale joined to the vendor creature's faction template.
#[derive(sqlx::FromRow)]
struct VendorRow {
    item: i32,
    entry: i32,
    condition_id: i32,
    faction: i32,
    maxcount: i16,
}

/// One `vanilla.conditions` row, as far as the vendor reputation gate needs it.
#[derive(sqlx::FromRow)]
struct ConditionRow {
    condition_entry: i32,
    #[sqlx(rename = "type")]
    kind: i32,
    value1: i32,
    value2: i32,
    value3: i32,
    value4: i32,
}

/// `CONDITION_OR`. upstream: `ConditionType` `CONDITION_OR = -2`.
const CONDITION_OR: i32 = -2;
/// `CONDITION_REPUTATION_RANK_MIN`. upstream: `ConditionType` `CONDITION_REPUTATION_RANK_MIN = 5`.
const CONDITION_REPUTATION_RANK_MIN: i32 = 5;
/// `REP_EXALTED`, the gate used for a condition the item pool cannot evaluate for a bot.
const REP_EXALTED: u32 = 7;

/// Silvermoon (our fork): the `(faction, rank)` reputation a bot needs before the item pool may
/// count a vendor row as a source, from the row's `condition_id`.
///
/// Classic gates quartermaster stock (Warsong Gulch, Arathi Basin, Alterac Valley, Argent Dawn,
/// Cenarion Circle rewards) on the vendor row's condition, not on the item, so without this every
/// bot of either faction was handed items like Sentinel's Medallion. A reputation-minimum
/// condition maps directly; an OR of reputation minimums (the Silverwing Sentinels / Warsong
/// Outriders pair) takes the branch for the vendor's own faction. Any other condition is one the
/// pool cannot judge for a bot, so it is treated as out of reach (exalted with the vendor).
fn vendor_condition_rep_gate(
    conditions: &HashMap<u32, ConditionRow>,
    condition_id: u32,
    vendor_faction: u32,
) -> (u32, u32) {
    if condition_id == 0 {
        return (0, 0);
    }
    let rep_min = |row: &ConditionRow| {
        (row.kind == CONDITION_REPUTATION_RANK_MIN)
            .then(|| (row.value1.unsigned_abs(), row.value2.unsigned_abs()))
    };
    let unreachable = (vendor_faction, REP_EXALTED);
    let Some(row) = conditions.get(&condition_id) else {
        return unreachable;
    };
    if let Some(gate) = rep_min(row) {
        return gate;
    }
    if row.kind != CONDITION_OR {
        return unreachable;
    }
    let branches: Vec<(u32, u32)> = [row.value1, row.value2, row.value3, row.value4]
        .into_iter()
        .filter(|&id| id != 0)
        .filter_map(|id| conditions.get(&id.unsigned_abs()).and_then(rep_min))
        .collect();
    branches
        .iter()
        .copied()
        .find(|&(faction, _)| faction == vendor_faction)
        .or_else(|| branches.first().copied())
        .unwrap_or(unreachable)
}

/// One `vanilla.spell_template` row reduced to its reagent item ids (for the crafting reagent map).
#[derive(sqlx::FromRow)]
struct SpellReagentsRow {
    id: i64,
    reagent1: i32,
    reagent2: i32,
    reagent3: i32,
    reagent4: i32,
    reagent5: i32,
    reagent6: i32,
    reagent7: i32,
    reagent8: i32,
}

/// One `vanilla.spell_template` row reduced to its `CREATE_ITEM` effect outputs and reagents (for
/// the craftable-item → reagents map).
#[derive(sqlx::FromRow)]
struct CreateItemSpellRow {
    effect1: i64,
    effect2: i64,
    effect3: i64,
    effectitemtype1: i64,
    effectitemtype2: i64,
    effectitemtype3: i64,
    reagent1: i32,
    reagent2: i32,
    reagent3: i32,
    reagent4: i32,
    reagent5: i32,
    reagent6: i32,
    reagent7: i32,
    reagent8: i32,
    reagentcount1: i64,
    reagentcount2: i64,
    reagentcount3: i64,
    reagentcount4: i64,
    reagentcount5: i64,
    reagentcount6: i64,
    reagentcount7: i64,
    reagentcount8: i64,
}

/// One `vanilla.spell_template` row reduced to its `CREATE_ITEM` effect outputs (for the
/// craft-by-skill map — only the produced item matters, not the reagents).
#[derive(sqlx::FromRow)]
struct CreateItemEffectRow {
    id: i64,
    effect1: i64,
    effect2: i64,
    effect3: i64,
    effectitemtype1: i64,
    effectitemtype2: i64,
    effectitemtype3: i64,
}

/// One `vanilla.item_enchantment_template` weighted random-enchant entry.
#[derive(sqlx::FromRow)]
struct ItemEnchantmentRow {
    entry: i32,
    ench: i32,
    chance: f32,
}

/// One `vanilla.ai_playerbot_weightscales` header row.
#[derive(sqlx::FromRow)]
struct WeightScaleRow {
    id: i32,
    name: String,
    class: i16,
}

/// One `vanilla.ai_playerbot_weightscale_data` per-stat weight row.
#[derive(sqlx::FromRow)]
struct WeightScaleStatRow {
    id: i32,
    field: String,
    val: i32,
}

/// A bot character's [`BotPlayerItemCtx`] source columns from `vanilla.character`.
#[derive(sqlx::FromRow)]
struct CharacterCtxRow {
    race: i16,
    class: i16,
    level: i16,
    map: i32,
    stored_honor: f32,
}

/// The race/class and earned standing for one faction (the `character_reputation` left join).
#[derive(sqlx::FromRow)]
struct ReputationRow {
    race: i16,
    class: i16,
    standing: i32,
}

/// A character against one quest template (the `character_quest` left join, so the log columns are
/// nullable when the bot never took the quest).
#[derive(sqlx::FromRow)]
struct QuestStatusRow {
    class: i16,
    race: i16,
    level: i16,
    requiredclasses: i32,
    requiredraces: i32,
    minlevel: i16,
    status: Option<i16>,
    rewarded: Option<bool>,
}

/// One `*_loot_template` row, reduced to what the drop map needs: the source loot id (`entry`), the
/// dropped `item` (0 for a reference row), and `mincountorref` (negative = a `reference_loot_template`
/// id). Shared across the creature / gameobject / item / reference loot tables (same schema).
#[derive(sqlx::FromRow)]
struct LootSrcRow {
    entry: i32,
    item: i32,
    mincountorref: i32,
}

/// A `creature_template` row's loot binding: the creature `entry` and its `lootid`.
#[derive(sqlx::FromRow)]
struct CreatureLootIdRow {
    entry: i32,
    lootid: i32,
}

/// A loot-bearing `gameobject_template` row: the GO `entry` and `data1` (its loot id for a chest /
/// fishing hole). upstream: `GameObjectInfo::GetLootId`.
#[derive(sqlx::FromRow)]
struct GoLootIdRow {
    entry: i32,
    data1: i32,
}

/// Index a flat list of `LootSrcRow` by loot id (`entry`). Reference rows keep their negative
/// `mincountorref` so the resolver can follow them.
fn index_loot(rows: Vec<LootSrcRow>) -> HashMap<u32, Vec<(u32, i32)>> {
    let mut map: HashMap<u32, Vec<(u32, i32)>> = HashMap::new();
    for r in rows {
        map.entry(u32i(r.entry))
            .or_default()
            .push((u32i(r.item), r.mincountorref));
    }
    map
}

/// Collect every distinct item a loot id yields, following `reference_loot_template` references
/// (negative `mincountorref`). `primary` is the table for this level (creature / gameobject / item
/// loot at the top, `references` once a reference is followed); `references` is always the reference
/// table. A depth guard breaks any reference cycle. upstream: `LootTemplate::Process` recursion,
/// flattened to the item set the drop map needs.
fn collect_loot_items(
    loot_id: u32,
    primary: &HashMap<u32, Vec<(u32, i32)>>,
    references: &HashMap<u32, Vec<(u32, i32)>>,
    depth: u32,
    out: &mut HashSet<u32>,
) {
    if depth > 10 {
        return;
    }
    let Some(entries) = primary.get(&loot_id) else {
        return;
    };
    for &(item, min_count_or_ref) in entries {
        if min_count_or_ref < 0 {
            let ref_id = u32i(-min_count_or_ref);
            collect_loot_items(ref_id, references, references, depth + 1, out);
        } else if item != 0 {
            out.insert(item);
        }
    }
}

impl ItemWorld for NativeItemWorld {
    #[expect(
        clippy::too_many_lines,
        reason = "flat, mechanical column-to-field mapping of the ~120-column item_template row"
    )]
    fn query_item_prototypes(&self) -> Vec<BotItemPrototype> {
        let sql = "SELECT entry, class, subclass, name, quality, flags, buycount, buyprice, sellprice, inventorytype, allowableclass, allowablerace, itemlevel, requiredlevel, requiredskill, requiredskillrank, requiredspell, requiredhonorrank, requiredcityrank, requiredreputationfaction, requiredreputationrank, maxcount, stackable, containerslots, stat_type1, stat_value1, stat_type2, stat_value2, stat_type3, stat_value3, stat_type4, stat_value4, stat_type5, stat_value5, stat_type6, stat_value6, stat_type7, stat_value7, stat_type8, stat_value8, stat_type9, stat_value9, stat_type10, stat_value10, dmg_min1, dmg_max1, dmg_type1, dmg_min2, dmg_max2, dmg_type2, dmg_min3, dmg_max3, dmg_type3, dmg_min4, dmg_max4, dmg_type4, dmg_min5, dmg_max5, dmg_type5, armor, holy_res, fire_res, nature_res, frost_res, shadow_res, arcane_res, delay, ammo_type, rangedmodrange, spellid_1, spelltrigger_1, spellcharges_1, spellppmrate_1, spellcooldown_1, spellcategory_1, spellcategorycooldown_1, spellid_2, spelltrigger_2, spellcharges_2, spellppmrate_2, spellcooldown_2, spellcategory_2, spellcategorycooldown_2, spellid_3, spelltrigger_3, spellcharges_3, spellppmrate_3, spellcooldown_3, spellcategory_3, spellcategorycooldown_3, spellid_4, spelltrigger_4, spellcharges_4, spellppmrate_4, spellcooldown_4, spellcategory_4, spellcategorycooldown_4, spellid_5, spelltrigger_5, spellcharges_5, spellppmrate_5, spellcooldown_5, spellcategory_5, spellcategorycooldown_5, bonding, pagetext, languageid, pagematerial, startquest, lockid, material, sheath, randomproperty, block, itemset, maxdurability, area, map, bagfamily, duration, disenchantid FROM vanilla.item_template";
        let rows: Vec<ItemTemplateRow> = self
            .block_on(async {
                sqlx::query_as::<_, ItemTemplateRow>(sql)
                    .fetch_all(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading item_template for the playerbot item pool");
                Vec::new()
            });
        let protos: Vec<BotItemPrototype> = rows
            .into_iter()
            .map(|r| {
                let stats = [
                    BotItemProtoStat {
                        stat_type: u32s(r.stat_type1),
                        stat_value: i32::from(r.stat_value1),
                    },
                    BotItemProtoStat {
                        stat_type: u32s(r.stat_type2),
                        stat_value: i32::from(r.stat_value2),
                    },
                    BotItemProtoStat {
                        stat_type: u32s(r.stat_type3),
                        stat_value: i32::from(r.stat_value3),
                    },
                    BotItemProtoStat {
                        stat_type: u32s(r.stat_type4),
                        stat_value: i32::from(r.stat_value4),
                    },
                    BotItemProtoStat {
                        stat_type: u32s(r.stat_type5),
                        stat_value: i32::from(r.stat_value5),
                    },
                    BotItemProtoStat {
                        stat_type: u32s(r.stat_type6),
                        stat_value: i32::from(r.stat_value6),
                    },
                    BotItemProtoStat {
                        stat_type: u32s(r.stat_type7),
                        stat_value: i32::from(r.stat_value7),
                    },
                    BotItemProtoStat {
                        stat_type: u32s(r.stat_type8),
                        stat_value: i32::from(r.stat_value8),
                    },
                    BotItemProtoStat {
                        stat_type: u32s(r.stat_type9),
                        stat_value: i32::from(r.stat_value9),
                    },
                    BotItemProtoStat {
                        stat_type: u32s(r.stat_type10),
                        stat_value: i32::from(r.stat_value10),
                    },
                ];
                let stats_count =
                    u32::try_from(stats.iter().filter(|s| s.stat_type != 0).count()).unwrap_or(0);
                let damages = [
                    BotItemProtoDamage {
                        damage_min: r.dmg_min1,
                        damage_max: r.dmg_max1,
                        damage_type: u32s(r.dmg_type1),
                    },
                    BotItemProtoDamage {
                        damage_min: r.dmg_min2,
                        damage_max: r.dmg_max2,
                        damage_type: u32s(r.dmg_type2),
                    },
                    BotItemProtoDamage {
                        damage_min: r.dmg_min3,
                        damage_max: r.dmg_max3,
                        damage_type: u32s(r.dmg_type3),
                    },
                    BotItemProtoDamage {
                        damage_min: r.dmg_min4,
                        damage_max: r.dmg_max4,
                        damage_type: u32s(r.dmg_type4),
                    },
                    BotItemProtoDamage {
                        damage_min: r.dmg_min5,
                        damage_max: r.dmg_max5,
                        damage_type: u32s(r.dmg_type5),
                    },
                ];
                let spells = [
                    BotItemProtoSpellRef {
                        spell_id: r.spellid_1,
                        spell_trigger: u32s(r.spelltrigger_1),
                        spell_charges: i32::from(r.spellcharges_1),
                        spell_ppm_rate: r.spellppmrate_1,
                        spell_cooldown: r.spellcooldown_1,
                        spell_category: u32i(r.spellcategory_1),
                        spell_category_cooldown: r.spellcategorycooldown_1,
                    },
                    BotItemProtoSpellRef {
                        spell_id: r.spellid_2,
                        spell_trigger: u32s(r.spelltrigger_2),
                        spell_charges: i32::from(r.spellcharges_2),
                        spell_ppm_rate: r.spellppmrate_2,
                        spell_cooldown: r.spellcooldown_2,
                        spell_category: u32i(r.spellcategory_2),
                        spell_category_cooldown: r.spellcategorycooldown_2,
                    },
                    BotItemProtoSpellRef {
                        spell_id: r.spellid_3,
                        spell_trigger: u32s(r.spelltrigger_3),
                        spell_charges: i32::from(r.spellcharges_3),
                        spell_ppm_rate: r.spellppmrate_3,
                        spell_cooldown: r.spellcooldown_3,
                        spell_category: u32i(r.spellcategory_3),
                        spell_category_cooldown: r.spellcategorycooldown_3,
                    },
                    BotItemProtoSpellRef {
                        spell_id: r.spellid_4,
                        spell_trigger: u32s(r.spelltrigger_4),
                        spell_charges: i32::from(r.spellcharges_4),
                        spell_ppm_rate: r.spellppmrate_4,
                        spell_cooldown: r.spellcooldown_4,
                        spell_category: u32i(r.spellcategory_4),
                        spell_category_cooldown: r.spellcategorycooldown_4,
                    },
                    BotItemProtoSpellRef {
                        spell_id: r.spellid_5,
                        spell_trigger: u32s(r.spelltrigger_5),
                        spell_charges: i32::from(r.spellcharges_5),
                        spell_ppm_rate: r.spellppmrate_5,
                        spell_cooldown: r.spellcooldown_5,
                        spell_category: u32i(r.spellcategory_5),
                        spell_category_cooldown: r.spellcategorycooldown_5,
                    },
                ];
                BotItemPrototype {
                    item_id: u32i(r.entry),
                    class_id: u32s(r.class_),
                    sub_class: u32s(r.subclass),
                    unk0: 0,
                    quality: u32s(r.quality),
                    flags: u32l(r.flags),
                    flags2: 0,
                    buy_count: u32s(r.buycount),
                    buy_price: i32::try_from(r.buyprice).unwrap_or(0),
                    sell_price: u32l(r.sellprice),
                    inventory_type: u32s(r.inventorytype),
                    allowable_class: r.allowableclass,
                    allowable_race: r.allowablerace,
                    item_level: u32s(r.itemlevel),
                    required_level: u32s(r.requiredlevel),
                    required_skill: u32i(r.requiredskill),
                    required_skill_rank: u32i(r.requiredskillrank),
                    required_spell: u32i(r.requiredspell),
                    required_honor_rank: u32i(r.requiredhonorrank),
                    required_city_rank: u32i(r.requiredcityrank),
                    required_reputation_faction: u32i(r.requiredreputationfaction),
                    required_reputation_rank: u32i(r.requiredreputationrank),
                    max_count: u32i(r.maxcount),
                    stackable: u32i(r.stackable),
                    container_slots: u32s(r.containerslots),
                    stats_count,
                    scaling_stat_distribution: 0,
                    scaling_stat_value: 0,
                    armor: u32i(r.armor),
                    holy_res: u32s(r.holy_res),
                    fire_res: u32s(r.fire_res),
                    nature_res: u32s(r.nature_res),
                    frost_res: u32s(r.frost_res),
                    shadow_res: u32s(r.shadow_res),
                    arcane_res: u32s(r.arcane_res),
                    delay: u32i(r.delay),
                    ammo_type: u32s(r.ammo_type),
                    ranged_mod_range: r.rangedmodrange,
                    bonding: u32s(r.bonding),
                    page_text: r.pagetext,
                    lang: u32s(r.languageid),
                    page_material: u32s(r.pagematerial),
                    start_quest: u32i(r.startquest),
                    lock_id: u32i(r.lockid),
                    material: i32::from(r.material),
                    sheath: u32s(r.sheath),
                    random_property: r.randomproperty,
                    random_suffix: 0,
                    block: u32i(r.block),
                    itemset: u32i(r.itemset),
                    max_durability: u32i(r.maxdurability),
                    area: u32i(r.area),
                    map: i32::from(r.map),
                    bag_family: u32i(r.bagfamily),
                    totem_category: 0,
                    socket_bonus: 0,
                    gem_properties: 0,
                    required_disenchant_skill: -1,
                    disenchant_id: u32i(r.disenchantid),
                    armor_damage_modifier: 0.0,
                    duration: u32l(r.duration),
                    item_limit_category: 0,
                    holiday_id: 0,
                    name: r.name,
                    stats,
                    damages,
                    sockets: core::array::from_fn(|_| BotItemProtoSocket {
                        color: 0,
                        content: 0,
                    }),
                    spells,
                }
            })
            .collect();
        tracing::info!(
            prototypes = protos.len(),
            "playerbot itempool: loaded item prototypes"
        );
        protos
    }

    fn lookup_spell_entry(&self, spell_id: u32) -> Option<BotSpellEntryInfo> {
        // Spell data is the DB `spell_template` table (no `Spell.dbc` is loaded); the duration
        // *index* it stores resolves to milliseconds through `SpellDuration.dbc`. The enchant-weight
        // scoring hits the same spell ids repeatedly (once per sort comparison, per bot), so the
        // result is memoised in `spell_cache` — the DB is touched at most once per distinct spell id.
        if let Some(hit) = self.spell_cache.read().get(&spell_id) {
            return hit.clone();
        }
        // Cold path: fetch once, then memoise (including a `None` miss — a stable answer).
        let entry = (|| {
            let sql = "SELECT school, recoverytime, procchance, durationindex, \
                   effect1, effect2, effect3, \
                   effectapplyauraname1, effectapplyauraname2, effectapplyauraname3, \
                   effectbasepoints1, effectbasepoints2, effectbasepoints3, \
                   effectmiscvalue1, effectmiscvalue2, effectmiscvalue3, \
                   effectdiesides1, effectdiesides2, effectdiesides3, \
                   effecttriggerspell1, effecttriggerspell2, effecttriggerspell3, \
                   effectitemtype1, effectitemtype2, effectitemtype3, \
                   reagent1, reagent2, reagent3, reagent4, \
                   reagent5, reagent6, reagent7, reagent8, \
                   reagentcount1, reagentcount2, reagentcount3, reagentcount4, \
                   reagentcount5, reagentcount6, reagentcount7, reagentcount8, \
                   requiresspellfocus, spellname \
                   FROM vanilla.spell_template WHERE id = $1";
            let row: Option<SpellTemplateRow> = self
                .block_on(async {
                    sqlx::query_as::<_, SpellTemplateRow>(sql)
                        .bind(i64::from(spell_id))
                        .fetch_optional(&self.pool)
                        .await
                })
                .unwrap_or_else(|err| {
                    tracing::error!(
                        ?err,
                        spell_id,
                        "looking up spell_template for the item pool"
                    );
                    None
                });
            let r = row?;
            // Classic stores the school as a single index; the mask is `1 << school`. EffectMiscValueB
            // is a TBC+ field, absent in Classic → zeroed.
            let school = u32::try_from(r.school).unwrap_or(0).min(6);
            Some(BotSpellEntryInfo {
                id: spell_id,
                effect: [u32l(r.effect1), u32l(r.effect2), u32l(r.effect3)],
                effect_apply_aura_name: [
                    u32l(r.effectapplyauraname1),
                    u32l(r.effectapplyauraname2),
                    u32l(r.effectapplyauraname3),
                ],
                effect_base_points: [
                    r.effectbasepoints1,
                    r.effectbasepoints2,
                    r.effectbasepoints3,
                ],
                effect_misc_value: [r.effectmiscvalue1, r.effectmiscvalue2, r.effectmiscvalue3],
                effect_misc_value_b: [0; 3],
                effect_die_sides: [
                    u32i(r.effectdiesides1),
                    u32i(r.effectdiesides2),
                    u32i(r.effectdiesides3),
                ],
                effect_trigger_spell: [
                    u32l(r.effecttriggerspell1),
                    u32l(r.effecttriggerspell2),
                    u32l(r.effecttriggerspell3),
                ],
                effect_item_type: [
                    u32l(r.effectitemtype1),
                    u32l(r.effectitemtype2),
                    u32l(r.effectitemtype3),
                ],
                reagent: [
                    u32i(r.reagent1),
                    u32i(r.reagent2),
                    u32i(r.reagent3),
                    u32i(r.reagent4),
                    u32i(r.reagent5),
                    u32i(r.reagent6),
                    u32i(r.reagent7),
                    u32i(r.reagent8),
                ],
                reagent_count: [
                    u32l(r.reagentcount1),
                    u32l(r.reagentcount2),
                    u32l(r.reagentcount3),
                    u32l(r.reagentcount4),
                    u32l(r.reagentcount5),
                    u32l(r.reagentcount6),
                    u32l(r.reagentcount7),
                    u32l(r.reagentcount8),
                ],
                duration_ms: i32::try_from(self.dbc.spell_duration_ms(u32l(r.durationindex)))
                    .unwrap_or(0),
                recovery_time_ms: u32l(r.recoverytime),
                proc_chance: i32::try_from(r.procchance).unwrap_or(0),
                school_mask: 1_u32 << school,
                requires_spell_focus: u32l(r.requiresspellfocus),
                name: r.spellname,
            })
        })();
        self.spell_cache.write().insert(spell_id, entry.clone());
        entry
    }

    fn query_weight_scales(&self) -> Vec<BotWeightScaleRow> {
        // The stat-weight scale headers (id, class, name). upstream:
        // ItemBridge::CB_QueryWeightScales.
        let sql = "SELECT id, name, class FROM vanilla.ai_playerbot_weightscales";
        let rows: Vec<WeightScaleRow> = self
            .block_on(async {
                sqlx::query_as::<_, WeightScaleRow>(sql)
                    .fetch_all(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading ai_playerbot_weightscales for the item pool");
                Vec::new()
            });
        rows.into_iter()
            .map(|r| BotWeightScaleRow {
                id: u32i(r.id),
                class_id: u32s(r.class),
                name: r.name,
            })
            .collect()
    }

    fn query_weight_scale_stats(&self) -> Vec<BotWeightScaleStatRow> {
        // Each scale's per-stat weights (scale id → stat field @ weight). upstream:
        // ItemBridge::CB_QueryWeightScaleStats.
        let sql = "SELECT id, field, val FROM vanilla.ai_playerbot_weightscale_data";
        let rows: Vec<WeightScaleStatRow> = self
            .block_on(async {
                sqlx::query_as::<_, WeightScaleStatRow>(sql)
                    .fetch_all(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(
                    ?err,
                    "loading ai_playerbot_weightscale_data for the item pool"
                );
                Vec::new()
            });
        rows.into_iter()
            .map(|r| BotWeightScaleStatRow {
                scale_id: u32i(r.id),
                stat: r.field,
                weight: r.val,
            })
            .collect()
    }

    fn query_quest_items(&self) -> Vec<BotQuestItemRow> {
        // One row per non-zero quest reward / reward-choice item. The reputation reward (faction +
        // raw value) and the level/class/race/zone gates come from the quest itself.
        // upstream: ItemBridge::CB_QueryQuestItems.
        let sql = "SELECT entry, minlevel, requiredclasses, requiredraces, zoneorsort, \
                   specialflags, \
                   rewrepfaction1, rewrepvalue1, \
                   rewitemid1, rewitemid2, rewitemid3, rewitemid4, \
                   rewchoiceitemid1, rewchoiceitemid2, rewchoiceitemid3, \
                   rewchoiceitemid4, rewchoiceitemid5, rewchoiceitemid6 \
                   FROM vanilla.quest_template";
        let rows: Vec<QuestTemplateRow> = self
            .block_on(async {
                sqlx::query_as::<_, QuestTemplateRow>(sql)
                    .fetch_all(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading quest_template for the item pool");
                Vec::new()
            });
        let mut out = Vec::new();
        for q in rows {
            // `zoneorsort` is signed (negative ids are sort buckets); preserve the bit pattern, as
            // the bridge's `static_cast<uint32_t>` did.
            let zone_or_sort = u32::from_ne_bytes(i32::from(q.zoneorsort).to_ne_bytes());
            // upstream: Quest::IsRepeatable — QUEST_SPECIAL_FLAG_REPEATABLE (bit 0).
            let repeatable = q.specialflags & 0x1 != 0;
            let make = |item_id: u32, is_choice: bool| BotQuestItemRow {
                item_id,
                quest_id: u32i(q.entry),
                min_level: u32s(q.minlevel),
                required_classes: u32i(q.requiredclasses),
                required_races: u32i(q.requiredraces),
                zone_or_sort,
                reward_rep_faction: u32i(q.rewrepfaction1),
                reward_rep_value: q.rewrepvalue1,
                is_choice,
                repeatable,
            };
            for item in [q.rewitemid1, q.rewitemid2, q.rewitemid3, q.rewitemid4] {
                if item != 0 {
                    out.push(make(u32i(item), false));
                }
            }
            for item in [
                q.rewchoiceitemid1,
                q.rewchoiceitemid2,
                q.rewchoiceitemid3,
                q.rewchoiceitemid4,
                q.rewchoiceitemid5,
                q.rewchoiceitemid6,
            ] {
                if item != 0 {
                    out.push(make(u32i(item), true));
                }
            }
        }
        out
    }

    fn query_vendor_items(&self) -> Vec<BotVendorItemRow> {
        // Every (vendor, item) sold, joined to the vendor creature's faction template; the actual
        // reputation faction comes from `FactionTemplate.dbc`. Classic `npc_vendor` has no per-row
        // rep-rank column; its gate is the row's condition, resolved by
        // `vendor_condition_rep_gate`. upstream: ItemBridge::CB_QueryVendorItems.
        let sql = "SELECT v.item, v.entry, v.condition_id, c.faction, v.maxcount \
                   FROM vanilla.npc_vendor v \
                   JOIN vanilla.creature_template c ON c.entry = v.entry \
                   WHERE v.item <> 0 AND v.entry <> 0";
        let rows: Vec<VendorRow> = self
            .block_on(async {
                sqlx::query_as::<_, VendorRow>(sql)
                    .fetch_all(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading npc_vendor for the item pool");
                Vec::new()
            });
        let conditions = self.load_vendor_conditions();
        rows.into_iter()
            .map(|v| {
                let faction_template = u32i(v.faction);
                let vendor_faction = self.dbc.faction_template_faction(faction_template);
                let condition_id = u32i(v.condition_id);
                let (required_reputation_faction, required_reputation_rank) =
                    vendor_condition_rep_gate(&conditions, condition_id, vendor_faction);
                BotVendorItemRow {
                    vendor_entry: u32i(v.entry),
                    item_id: u32i(v.item),
                    vendor_faction_template: faction_template,
                    vendor_faction,
                    required_reputation_rank,
                    required_reputation_faction,
                    condition_id,
                    limited_max_count: v.maxcount > 0,
                }
            })
            .collect()
    }

    fn query_item_enchantment_template(&self) -> Vec<BotItemEnchantmentRow> {
        // The weighted random-enchant pools (entry → enchant id @ chance). upstream:
        // ItemBridge::CB_QueryItemEnchantmentTemplate.
        let sql = "SELECT entry, ench, chance FROM vanilla.item_enchantment_template";
        let rows: Vec<ItemEnchantmentRow> = self
            .block_on(async {
                sqlx::query_as::<_, ItemEnchantmentRow>(sql)
                    .fetch_all(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading item_enchantment_template for the item pool");
                Vec::new()
            });
        rows.into_iter()
            .map(|r| BotItemEnchantmentRow {
                entry: u32i(r.entry),
                ench: u32i(r.ench),
                chance: r.chance,
            })
            .collect()
    }

    fn lookup_enchant_info(&self, enchant_id: u32) -> Option<BotEnchantInfo> {
        // `SpellItemEnchantment.dbc`. The name doubles as the existence check; the three effect
        // triples are `(enchantment_type, effect_arg, amount)` — the bot reads `type_`/`spell_id`
        // (the arg)/`amount` per slot.
        let description = self.dbc.enchant_name(enchant_id)?;
        let [e0, e1, e2] = self.dbc.enchant_effects(enchant_id);
        Some(BotEnchantInfo {
            id: enchant_id,
            type_: [
                u32::try_from(e0.0).unwrap_or(0),
                u32::try_from(e1.0).unwrap_or(0),
                u32::try_from(e2.0).unwrap_or(0),
            ],
            amount: [e0.2, e1.2, e2.2],
            spell_id: [
                u32::try_from(e0.1).unwrap_or(0),
                u32::try_from(e1.1).unwrap_or(0),
                u32::try_from(e2.1).unwrap_or(0),
            ],
            description,
            is_valid: true,
        })
    }

    fn lookup_random_property_enchants(&self, property_id: i32) -> Option<[u32; 4]> {
        // `ItemRandomProperties.dbc`. A negative id is a random *suffix* (`ItemRandomSuffix.dbc`), a
        // TBC+ feature absent in Classic, so it never resolves here. The dbc row carries five enchant
        // slots; the bot uses the first four (Classic populates at most three).
        let pid = u32::try_from(property_id).ok()?;
        let [e0, e1, e2, e3, _e4] = self.dbc.random_property_enchants_checked(pid)?;
        Some([e0, e1, e2, e3])
    }

    fn query_rarity_rows(&self) -> Vec<BotItemRarityRow> {
        // No `ai_playerbot_rarity_cache` seed shipped → the pool computes rarity itself.
        Vec::new()
    }

    fn query_equip_cache_rows(&self, fingerprint: i64) -> Vec<BotEquipCacheRow> {
        // Load the persisted equip cache only when its stored fingerprint still
        // matches the current inputs; a mismatch (or a never-built table) is
        // reported as empty so the pool rebuilds and re-persists. See
        // `playerbot::itempool::equip_cache::fingerprint`.
        self.block_on(async {
            let stored: Option<i64> = sqlx::query_scalar(
                "SELECT fingerprint FROM vanilla.ai_playerbot_equip_cache_meta LIMIT 1",
            )
            .fetch_optional(&self.pool)
            .await?;

            if stored != Some(fingerprint) {
                return Ok(Vec::new());
            }

            let rows: Vec<EquipCacheDbRow> = sqlx::query_as::<_, EquipCacheDbRow>(
                "SELECT clazz, spec, level, slot, quality, item_id \
                 FROM vanilla.ai_playerbot_equip_cache",
            )
            .fetch_all(&self.pool)
            .await?;
            Ok::<_, sqlx::Error>(rows)
        })
        .map_or_else(
            |err| {
                tracing::error!(?err, "loading persisted playerbot equip cache");
                Vec::new()
            },
            |rows| {
                rows.into_iter()
                    .map(|r| BotEquipCacheRow {
                        clazz: u32s(r.clazz),
                        spec: u32s(r.spec),
                        level: u32i(r.level),
                        slot: u32s(r.slot),
                        quality: u32s(r.quality),
                        item_id: u32i(r.item_id),
                    })
                    .collect()
            },
        )
    }

    fn persist_equip_cache_rows(&self, rows: &[BotEquipCacheRow], fingerprint: i64) {
        // Replace the persisted cache and its fingerprint atomically. The rows
        // can number in the low millions, so insert in `UNNEST`-batched chunks
        // rather than one statement.
        const CHUNK: usize = 10_000;

        let result = self.block_on(async {
            let mut tx = self.pool.begin().await?;
            sqlx::query("DELETE FROM vanilla.ai_playerbot_equip_cache")
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM vanilla.ai_playerbot_equip_cache_meta")
                .execute(&mut *tx)
                .await?;

            for chunk in rows.chunks(CHUNK) {
                let mut clazz = Vec::with_capacity(chunk.len());
                let mut spec = Vec::with_capacity(chunk.len());
                let mut level = Vec::with_capacity(chunk.len());
                let mut slot = Vec::with_capacity(chunk.len());
                let mut quality = Vec::with_capacity(chunk.len());
                let mut item_id = Vec::with_capacity(chunk.len());
                for r in chunk {
                    clazz.push(i16s(r.clazz));
                    spec.push(i16s(r.spec));
                    level.push(i32u(r.level));
                    slot.push(i16s(r.slot));
                    quality.push(i16s(r.quality));
                    item_id.push(i32u(r.item_id));
                }
                sqlx::query(
                    "INSERT INTO vanilla.ai_playerbot_equip_cache \
                     (clazz, spec, level, slot, quality, item_id) \
                     SELECT * FROM UNNEST($1::smallint[], $2::smallint[], $3::integer[], \
                     $4::smallint[], $5::smallint[], $6::integer[])",
                )
                .bind(&clazz)
                .bind(&spec)
                .bind(&level)
                .bind(&slot)
                .bind(&quality)
                .bind(&item_id)
                .execute(&mut *tx)
                .await?;
            }

            sqlx::query(
                "INSERT INTO vanilla.ai_playerbot_equip_cache_meta (fingerprint) VALUES ($1)",
            )
            .bind(fingerprint)
            .execute(&mut *tx)
            .await?;
            tx.commit().await
        });

        if let Err(err) = result {
            // Non-fatal: the cache just isn't persisted, so the next boot
            // rebuilds it. Don't fail boot over a cache write.
            tracing::error!(?err, "persisting playerbot equip cache");
        }
    }

    fn query_random_cache_rows(&self) -> Vec<BotRandomCacheRow> {
        // No pre-built random-item cache → rebuilt in RAM at init.
        Vec::new()
    }

    fn query_gem_properties(&self) -> Vec<BotGemPropertiesRow> {
        // GemProperties is empty on Classic (no sockets).
        Vec::new()
    }

    fn query_crafting_skill_reagents(&self) -> Vec<BotCraftingReagentRow> {
        // The crafting-skill → spell pairs come from the DBC (SkillLine category filter +
        // SkillLineAbility); each spell's reagents come from `spell_template`. Join them into
        // (skill, reagent) rows. upstream: ItemUsageValue::PopulateProfessionReagentIds.
        let skill_spells = self.dbc.crafting_skill_spells();
        if skill_spells.is_empty() {
            return Vec::new();
        }
        let mut spell_ids: Vec<i64> = skill_spells
            .iter()
            .map(|&(_, spell)| i64::from(spell))
            .collect();
        spell_ids.sort_unstable();
        spell_ids.dedup();

        let sql = "SELECT id, reagent1, reagent2, reagent3, reagent4, \
                   reagent5, reagent6, reagent7, reagent8 \
                   FROM vanilla.spell_template WHERE id = ANY($1)";
        let rows: Vec<SpellReagentsRow> = self
            .block_on(async {
                sqlx::query_as::<_, SpellReagentsRow>(sql)
                    .bind(&spell_ids)
                    .fetch_all(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading spell reagents for the item pool");
                Vec::new()
            });

        // spell id → its reagent item ids (nonzero).
        let reagents_by_spell: std::collections::HashMap<u32, Vec<u32>> = rows
            .into_iter()
            .map(|r| {
                let reagents = [
                    r.reagent1, r.reagent2, r.reagent3, r.reagent4, r.reagent5, r.reagent6,
                    r.reagent7, r.reagent8,
                ]
                .into_iter()
                .map(u32i)
                .filter(|&id| id != 0)
                .collect();
                (u32l(r.id), reagents)
            })
            .collect();

        let mut out = Vec::new();
        for (skill_id, spell) in skill_spells {
            if let Some(reagents) = reagents_by_spell.get(&spell) {
                for &reagent_item_id in reagents {
                    out.push(BotCraftingReagentRow {
                        skill_id,
                        reagent_item_id,
                    });
                }
            }
        }
        out
    }

    fn query_craftable_item_reagents(&self) -> Vec<BotCraftableReagentRow> {
        // Every spell that any SkillLineAbility references; for those with a CREATE_ITEM effect,
        // pair the crafted item with that spell's reagents. upstream:
        // ItemUsageValue::PopulateReagentItemIdsForCraftableItemIds.
        const SPELL_EFFECT_CREATE_ITEM: u32 = 24;

        let spell_ids: Vec<i64> = self
            .dbc
            .skill_line_ability_spells()
            .into_iter()
            .map(i64::from)
            .collect();
        if spell_ids.is_empty() {
            return Vec::new();
        }

        let sql = "SELECT effect1, effect2, effect3, \
                   effectitemtype1, effectitemtype2, effectitemtype3, \
                   reagent1, reagent2, reagent3, reagent4, \
                   reagent5, reagent6, reagent7, reagent8, \
                   reagentcount1, reagentcount2, reagentcount3, reagentcount4, \
                   reagentcount5, reagentcount6, reagentcount7, reagentcount8 \
                   FROM vanilla.spell_template WHERE id = ANY($1)";
        let rows: Vec<CreateItemSpellRow> = self
            .block_on(async {
                sqlx::query_as::<_, CreateItemSpellRow>(sql)
                    .bind(&spell_ids)
                    .fetch_all(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading craftable-item reagents for the item pool");
                Vec::new()
            });

        let mut out = Vec::new();
        for r in rows {
            let effects = [u32l(r.effect1), u32l(r.effect2), u32l(r.effect3)];
            let crafted = [
                u32l(r.effectitemtype1),
                u32l(r.effectitemtype2),
                u32l(r.effectitemtype3),
            ];
            let reagents = [
                r.reagent1, r.reagent2, r.reagent3, r.reagent4, r.reagent5, r.reagent6, r.reagent7,
                r.reagent8,
            ];
            let counts = [
                u32l(r.reagentcount1),
                u32l(r.reagentcount2),
                u32l(r.reagentcount3),
                u32l(r.reagentcount4),
                u32l(r.reagentcount5),
                u32l(r.reagentcount6),
                u32l(r.reagentcount7),
                u32l(r.reagentcount8),
            ];
            for (&effect, &crafted_item_id) in effects.iter().zip(crafted.iter()) {
                if effect != SPELL_EFFECT_CREATE_ITEM || crafted_item_id == 0 {
                    continue;
                }
                for (&reagent, &count) in reagents.iter().zip(counts.iter()) {
                    let reagent_item_id = u32i(reagent);
                    if reagent_item_id == 0 {
                        continue;
                    }
                    out.push(BotCraftableReagentRow {
                        crafted_item_id,
                        reagent_item_id,
                        reagent_count: count,
                    });
                }
            }
        }
        out
    }

    fn query_craft_item_skills(&self) -> Vec<BotCraftSkillItemRow> {
        // The crafting-skill → spell pairs come from the DBC (SkillLine category filter +
        // SkillLineAbility); a spell's crafted item is its CREATE_ITEM effect output in
        // `spell_template`. Join them into (skill, crafted item) rows. upstream: the
        // IsCraftedBySpell (non-reagent branch) scan in ahbot::TradeSkill::ContainsInternal.
        const SPELL_EFFECT_CREATE_ITEM: u32 = 24;

        let skill_spells = self.dbc.crafting_skill_spells();
        if skill_spells.is_empty() {
            return Vec::new();
        }
        let mut spell_ids: Vec<i64> = skill_spells
            .iter()
            .map(|&(_, spell)| i64::from(spell))
            .collect();
        spell_ids.sort_unstable();
        spell_ids.dedup();

        let sql = "SELECT id, effect1, effect2, effect3, \
                   effectitemtype1, effectitemtype2, effectitemtype3 \
                   FROM vanilla.spell_template WHERE id = ANY($1)";
        let rows: Vec<CreateItemEffectRow> = self
            .block_on(async {
                sqlx::query_as::<_, CreateItemEffectRow>(sql)
                    .bind(&spell_ids)
                    .fetch_all(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading craft-item effects for the AHbot");
                Vec::new()
            });

        // spell id → the item ids it creates (nonzero CREATE_ITEM outputs).
        let crafted_by_spell: std::collections::HashMap<u32, Vec<u32>> = rows
            .into_iter()
            .map(|r| {
                let effects = [u32l(r.effect1), u32l(r.effect2), u32l(r.effect3)];
                let crafted = [
                    u32l(r.effectitemtype1),
                    u32l(r.effectitemtype2),
                    u32l(r.effectitemtype3),
                ];
                let items = effects
                    .into_iter()
                    .zip(crafted)
                    .filter_map(|(effect, item)| {
                        (effect == SPELL_EFFECT_CREATE_ITEM && item != 0).then_some(item)
                    })
                    .collect();
                (u32l(r.id), items)
            })
            .collect();

        let mut out = Vec::new();
        for (skill_id, spell) in skill_spells {
            if let Some(items) = crafted_by_spell.get(&spell) {
                for &item_id in items {
                    out.push(BotCraftSkillItemRow { skill_id, item_id });
                }
            }
        }
        out
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the drop map is one flat builder: load tables, then creature/gameobject/item passes"
    )]
    fn query_item_drop_sources(&self) -> Vec<BotItemDropRow> {
        // Load the loot tables + the creature/gameobject loot bindings in one runtime entry, then
        // build the drop map host-side, resolving reference_loot_template. upstream:
        // DropMapValue::Calculate (creature corpse loot → +entry, gameobject loot → -entry, plus the
        // item-from-item fold). GO loot ids come from gameobject_template.data1 for chests (type 3)
        // and fishing holes (type 25). References are resolved (our loot tables use them heavily), so
        // an item behind a reference still maps to its source — more complete than upstream's raw
        // iteration, which the gather/mob classification relies on to not be empty.
        let loaded = self.block_on(async {
            let creature_loot = sqlx::query_as::<_, LootSrcRow>(
                "SELECT entry, item, mincountorref FROM vanilla.creature_loot_template",
            )
            .fetch_all(&self.pool)
            .await?;
            let go_loot = sqlx::query_as::<_, LootSrcRow>(
                "SELECT entry, item, mincountorref FROM vanilla.gameobject_loot_template",
            )
            .fetch_all(&self.pool)
            .await?;
            let item_loot = sqlx::query_as::<_, LootSrcRow>(
                "SELECT entry, item, mincountorref FROM vanilla.item_loot_template",
            )
            .fetch_all(&self.pool)
            .await?;
            let ref_loot = sqlx::query_as::<_, LootSrcRow>(
                "SELECT entry, item, mincountorref FROM vanilla.reference_loot_template",
            )
            .fetch_all(&self.pool)
            .await?;
            // Silvermoon: only creatures a bot can actually meet count as a drop source: one with a
            // world spawn (directly, through a random-entry spawn, or in a spawn group) that is not
            // tied to a game event. Every creature with a loot table used to count, so event bosses
            // that never spawn outside their event (Scorn during the Scourge Invasion, Stitches)
            // put their loot in the item pool and bots were geared with Scorn's Icy Choker while the
            // invasion was off. Script-summoned creatures with no spawn row drop out too, which only
            // narrows the pool.
            let creatures = sqlx::query_as::<_, CreatureLootIdRow>(
                "SELECT ct.entry, ct.lootid FROM vanilla.creature_template ct \
                 WHERE ct.lootid <> 0 AND ( \
                   EXISTS (SELECT 1 FROM vanilla.creature c \
                           WHERE c.id = ct.entry AND NOT EXISTS ( \
                             SELECT 1 FROM vanilla.game_event_creature g \
                             WHERE g.guid = c.guid AND g.event > 0)) \
                   OR EXISTS (SELECT 1 FROM vanilla.creature_spawn_entry se \
                           WHERE se.entry = ct.entry AND NOT EXISTS ( \
                             SELECT 1 FROM vanilla.game_event_creature g \
                             WHERE g.guid = se.guid AND g.event > 0)) \
                   OR EXISTS (SELECT 1 FROM vanilla.spawn_group_entry sge \
                           WHERE sge.entry = ct.entry))",
            )
            .fetch_all(&self.pool)
            .await?;
            let gameobjects = sqlx::query_as::<_, GoLootIdRow>(
                "SELECT entry, data1 FROM vanilla.gameobject_template \
                 WHERE type IN (3, 25) AND data1 <> 0",
            )
            .fetch_all(&self.pool)
            .await?;
            Ok::<_, sqlx::Error>((
                creature_loot,
                go_loot,
                item_loot,
                ref_loot,
                creatures,
                gameobjects,
            ))
        });
        let (creature_loot, go_loot, item_loot, ref_loot, creatures, gameobjects) = match loaded {
            Ok(v) => v,
            Err(err) => {
                tracing::error!(?err, "loading loot tables for the item drop map");
                return Vec::new();
            }
        };
        let creature_loot = index_loot(creature_loot);
        let go_loot = index_loot(go_loot);
        let item_loot = index_loot(item_loot);
        let ref_loot = index_loot(ref_loot);

        // item -> distinct source entries (signed). A set dedups the cross-product and backs the fold.
        let mut drops: HashMap<u32, HashSet<i32>> = HashMap::new();

        // Creatures (mobs → +entry). Group by loot id so each loot id resolves once, then attach the
        // resolved items to every creature entry sharing it.
        let mut creatures_by_loot: HashMap<u32, Vec<i32>> = HashMap::new();
        for c in creatures {
            creatures_by_loot
                .entry(u32i(c.lootid))
                .or_default()
                .push(c.entry);
        }
        for (&loot_id, entries) in &creatures_by_loot {
            let mut items = HashSet::new();
            collect_loot_items(loot_id, &creature_loot, &ref_loot, 0, &mut items);
            for item in items {
                for &entry in entries {
                    drops.entry(item).or_default().insert(entry);
                }
            }
        }

        // Gameobjects (gather nodes / chests → -entry).
        let mut gos_by_loot: HashMap<u32, Vec<i32>> = HashMap::new();
        for g in gameobjects {
            gos_by_loot.entry(u32i(g.data1)).or_default().push(g.entry);
        }
        for (&loot_id, entries) in &gos_by_loot {
            let mut items = HashSet::new();
            collect_loot_items(loot_id, &go_loot, &ref_loot, 0, &mut items);
            for item in items {
                for &entry in entries {
                    drops.entry(item).or_default().insert(-entry);
                }
            }
        }

        // Item-from-item: a container item's contents inherit the container's own sources (a reagent
        // inside a lockbox that drops from a creature maps to that creature). One fold pass, as
        // upstream. `item_loot` is keyed by the container item id.
        let container_ids: Vec<u32> = item_loot.keys().copied().collect();
        for container in container_ids {
            let Some(sources) = drops.get(&container).cloned() else {
                continue;
            };
            let mut contents = HashSet::new();
            collect_loot_items(container, &item_loot, &ref_loot, 0, &mut contents);
            for item in contents {
                let entry = drops.entry(item).or_default();
                for src in &sources {
                    entry.insert(*src);
                }
            }
        }

        let item_count = drops.len();
        let mut out = Vec::new();
        for (item_id, sources) in drops {
            for source_entry in sources {
                out.push(BotItemDropRow {
                    item_id,
                    source_entry,
                });
            }
        }
        tracing::info!(
            items = item_count,
            sources = out.len(),
            "playerbot itempool: built item drop map"
        );
        out
    }

    fn player_item_ctx(&self, guid_low: u32) -> Option<BotPlayerItemCtx> {
        // The bot's persisted character row. `team` is race-derived and `pvp_rank` is the honor rank
        // for the stored RP (no separate highest-rank column exists). upstream:
        // ItemBridge::CB_GetPlayerItemCtx (which reads the live Player; the global item pool can only
        // reach the DB, so this is the persisted equivalent).
        let sql =
            "SELECT race, class, level, map, stored_honor FROM vanilla.character WHERE guid = $1";
        let row: Option<CharacterCtxRow> = self
            .block_on(async {
                sqlx::query_as::<_, CharacterCtxRow>(sql)
                    .bind(i32::try_from(guid_low).unwrap_or(0))
                    .fetch_optional(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, guid_low, "loading character for the item pool");
                None
            });
        let r = row?;
        // upstream: Player::TeamForRace — Alliance is human/dwarf/night elf/gnome; 0 = Alliance,
        // 1 = Horde.
        let team = u32::from(!matches!(r.race, 1 | 3 | 4 | 7));
        let pvp_rank = u32::from(world_core::honor::calculate_honor_rank(r.stored_honor).rank);
        Some(BotPlayerItemCtx {
            guid_low,
            level: u32s(r.level),
            class_id: u32s(r.class),
            race_id: u32s(r.race),
            team,
            pvp_rank,
            map_id: u32i(r.map),
            // These per-player methods are only invoked for a logged-in bot (the factory runs on map
            // entry), so a persisted character is a live one.
            in_world: true,
        })
    }

    fn player_reputation_rank(&self, guid_low: u32, faction_id: u32) -> i32 {
        // Effective standing = the `Faction.dbc` race/class base + the earned delta in
        // `character_reputation`; the rank comes from the standard thresholds. upstream:
        // ItemBridge::CB_GetPlayerReputationRank (`Player::GetReputationRank`).
        let sql = "SELECT c.race, c.class, COALESCE(r.standing, 0) AS standing \
                   FROM vanilla.character c \
                   LEFT JOIN vanilla.character_reputation r \
                       ON r.character_guid = c.guid AND r.faction = $2 \
                   WHERE c.guid = $1";
        let row: Option<ReputationRow> = self
            .block_on(async {
                sqlx::query_as::<_, ReputationRow>(sql)
                    .bind(i32::try_from(guid_low).unwrap_or(0))
                    .bind(i32::try_from(faction_id).unwrap_or(0))
                    .fetch_optional(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, guid_low, faction_id, "loading character_reputation");
                None
            });
        let Some(r) = row else {
            return 0;
        };
        let base = self.dbc.faction_base_standing(
            faction_id,
            u8::try_from(r.race).unwrap_or(0),
            u8::try_from(r.class).unwrap_or(0),
        );
        i32::from(world_core::conditions::reputation_rank(base + r.standing))
    }

    fn player_skill_value(&self, guid_low: u32, skill_id: u32) -> u32 {
        // upstream: ItemBridge::CB_GetPlayerSkillValue (`Player::GetSkillValue`).
        let sql =
            "SELECT value FROM vanilla.character_skill WHERE character_guid = $1 AND skill = $2";
        let value: Option<i16> = self
            .block_on(async {
                sqlx::query_scalar::<_, i16>(sql)
                    .bind(i32::try_from(guid_low).unwrap_or(0))
                    .bind(i32::try_from(skill_id).unwrap_or(0))
                    .fetch_optional(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, guid_low, skill_id, "loading character_skill");
                None
            });
        value.map_or(0, u32s)
    }

    fn player_quest_status(&self, guid_low: u32, quest_id: u32) -> QuestStatus {
        // Satisfies-class/race/level come from the quest template against the character; the
        // active/completed/rewarded bits come from the character's quest log (a left join, so the
        // status columns are null when the bot never took the quest). upstream:
        // ItemBridge::CB_PlayerQuestStatus.
        let sql = "SELECT c.class, c.race, c.level, \
                          q.requiredclasses, q.requiredraces, q.minlevel, \
                          cq.status, cq.rewarded \
                   FROM vanilla.character c \
                   CROSS JOIN vanilla.quest_template q \
                   LEFT JOIN vanilla.character_quest cq \
                       ON cq.character_guid = c.guid AND cq.quest = q.entry \
                   WHERE c.guid = $1 AND q.entry = $2";
        let row: Option<QuestStatusRow> = self
            .block_on(async {
                sqlx::query_as::<_, QuestStatusRow>(sql)
                    .bind(i32::try_from(guid_low).unwrap_or(0))
                    .bind(i32::try_from(quest_id).unwrap_or(0))
                    .fetch_optional(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, guid_low, quest_id, "loading character quest status");
                None
            });
        let Some(r) = row else {
            return QuestStatus::NONE;
        };
        let mut flags = QuestStatus::NONE.0;
        let class_bit = 1_u32 << u32::from(u8::try_from(r.class).unwrap_or(1).saturating_sub(1));
        if r.requiredclasses == 0 || (u32i(r.requiredclasses) & class_bit) != 0 {
            flags |= QuestStatus::SATISFIES_CLASS.0;
        }
        let race_bit = 1_u32 << u32::from(u8::try_from(r.race).unwrap_or(1).saturating_sub(1));
        if r.requiredraces == 0 || (u32i(r.requiredraces) & race_bit) != 0 {
            flags |= QuestStatus::SATISFIES_RACE.0;
        }
        if r.level >= r.minlevel {
            flags |= QuestStatus::SATISFIES_LEVEL.0;
        }
        let rewarded = r.rewarded.unwrap_or(false);
        // A quest in the log (non-`NONE` status) that hasn't been rewarded yet is active.
        if r.status
            .is_some_and(|s| s != i16::from(world_core::quests::status::NONE))
            && !rewarded
        {
            flags |= QuestStatus::IS_ACTIVE.0;
        }
        if r.status == Some(i16::from(world_core::quests::status::COMPLETE)) {
            flags |= QuestStatus::IS_COMPLETED.0;
        }
        if rewarded {
            flags |= QuestStatus::IS_REWARDED.0;
        }
        QuestStatus(flags)
    }

    fn player_has_item(&self, guid_low: u32, item_id: u32) -> bool {
        // Any owned instance of the item (inventory, bank, or equipped — all are `item_instance`
        // rows). upstream: ItemBridge::CB_PlayerHasItem (`Player::HasItemCount`).
        let sql = "SELECT EXISTS(SELECT 1 FROM vanilla.item_instance \
                   WHERE owner_guid = $1 AND entry = $2)";
        self.block_on(async {
            sqlx::query_scalar::<_, bool>(sql)
                .bind(i32::try_from(guid_low).unwrap_or(0))
                .bind(i32::try_from(item_id).unwrap_or(0))
                .fetch_one(&self.pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid_low, item_id, "checking character item ownership");
            false
        })
    }

    fn player_talent_tab(&self, guid_low: u32) -> TalentTabInfo {
        // The best tab is computed from the bot's known spells against `Talent.dbc`; `meditation_rank`
        // is always 0 (the bridge never fills it). upstream: ItemBridge::CB_GetPlayerTalentTab /
        // ComputeBestTalentTab.
        let gid = i32::try_from(guid_low).unwrap_or(0);
        let class: Option<i16> = self
            .block_on(async {
                sqlx::query_scalar::<_, i16>("SELECT class FROM vanilla.character WHERE guid = $1")
                    .bind(gid)
                    .fetch_optional(&self.pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, guid_low, "loading character class for the talent tab");
                None
            });
        let Some(class) = class else {
            return TalentTabInfo::default();
        };
        let spells: Vec<i32> = self
            .block_on(async {
                sqlx::query_scalar::<_, i32>(
                    "SELECT spell FROM vanilla.character_spell WHERE character_guid = $1",
                )
                .bind(gid)
                .fetch_all(&self.pool)
                .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(
                    ?err,
                    guid_low,
                    "loading character spells for the talent tab"
                );
                Vec::new()
            });
        let known: HashSet<u32> = spells.into_iter().map(u32i).collect();
        let best_tab = self
            .dbc
            .best_talent_tab(u8::try_from(class).unwrap_or(0), |id| known.contains(&id));
        TalentTabInfo {
            best_tab,
            meditation_rank: 0,
        }
    }

    fn urand_range(&self, min: u32, max: u32) -> u32 {
        // upstream: CMaNGOS `urand(min, max)` (inclusive).
        rand::rng().random_range(min..=max.max(min))
    }

    fn log_debug(&self, msg: &str) {
        tracing::debug!(target: "playerbot_itempool", message = msg);
    }
}

/// Install a [`NativeItemWorld`] as the global item-pool reference source at world boot. Call once,
/// before any bot factory runs. `rt` must be a handle to the server runtime (the queries run off
/// the dedicated bot-manager thread).
pub fn install(pool: PgPool, dbc: Arc<Dbc>, rt: tokio::runtime::Handle) {
    playerbot::itempool::host::install(Arc::new(NativeItemWorld::new(pool, dbc, rt)));
}

#[cfg(test)]
mod vendor_condition_tests {
    use std::collections::HashMap;

    use super::{ConditionRow, vendor_condition_rep_gate};

    fn row(entry: i32, kind: i32, values: [i32; 4]) -> (u32, ConditionRow) {
        (
            entry.unsigned_abs(),
            ConditionRow {
                condition_entry: entry,
                kind,
                value1: values[0],
                value2: values[1],
                value3: values[2],
                value4: values[3],
            },
        )
    }

    fn warsong_conditions() -> HashMap<u32, ConditionRow> {
        // classic-db 1536: Honored (5) with Silverwing Sentinels (890) OR Warsong Outriders (889).
        HashMap::from([
            row(1534, 5, [890, 5, 0, 0]),
            row(1535, 5, [889, 5, 0, 0]),
            row(1536, -2, [1534, 1535, 0, 0]),
            row(9, 8, [1234, 0, 0, 0]),
        ])
    }

    #[test]
    fn unconditioned_rows_have_no_gate() {
        assert_eq!(
            vendor_condition_rep_gate(&warsong_conditions(), 0, 890),
            (0, 0)
        );
    }

    #[test]
    fn or_of_reputations_takes_the_vendors_own_faction() {
        let conditions = warsong_conditions();
        assert_eq!(vendor_condition_rep_gate(&conditions, 1536, 890), (890, 5));
        assert_eq!(vendor_condition_rep_gate(&conditions, 1536, 889), (889, 5));
    }

    #[test]
    fn a_single_reputation_minimum_maps_directly() {
        assert_eq!(
            vendor_condition_rep_gate(&warsong_conditions(), 1535, 0),
            (889, 5)
        );
    }

    #[test]
    fn conditions_the_pool_cannot_judge_are_out_of_reach() {
        let conditions = warsong_conditions();
        assert_eq!(vendor_condition_rep_gate(&conditions, 9, 890), (890, 7));
        assert_eq!(vendor_condition_rep_gate(&conditions, 4242, 890), (890, 7));
    }
}
