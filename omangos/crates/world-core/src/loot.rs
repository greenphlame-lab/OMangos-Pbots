//! Creature loot: template storage, the drop roll, and the loot-window wire format.
//!
//! upstream: classic/src/game/Loot/LootMgr.cpp (`LootTemplate::Process`, `LootGroup::Roll`,
//! `Loot::GenerateMoneyLoot`, `Loot::GetLootContentFor`).
//!
//! Templates come from `vanilla.creature_loot_template` and `vanilla.reference_loot_template`,
//! static content loaded once and shared read-only with every map task (like the spell store).
//! Quest drops (negative chance) are rolled into the loot for *everyone* — the per-looter quest gate
//! is a *visibility* decision applied at view time, not a roll filter, so every group member sees
//! exactly the quest items they (and only they) qualify for.
//!
//! Conditional entries are gated in **both** places, as upstream gates them. A `condition_id` no
//! eligible owner satisfies removes the entry from the roll outright
//! (`LootTemplate::Process` / `LootGroup::Roll` `continue` past it before testing its chance), so a
//! group that awards one slot still awards it; the surviving conditional drop is then shown only to
//! the viewers who personally satisfy it.
//!
//! Each rolled [`LootSlot`] records its `needs_quest` / `condition` / `free_for_all` status;
//! [`viewer_slot_type`] turns that into the per-viewer slot type. upstream:
//! `LootItem::AllowedForPlayer` + `LootItem::GetSlotTypeForSharedLoot`.
//!
//! The `SMSG_LOOT_RESPONSE` and `SMSG_LOOT_START_ROLL` bodies are built by
//! [`wire::server::loot`], which owns those layouts and their golden tests; this module decides
//! what goes in them. (The typed crate is not used for either: its `LootItem` writes only
//! `(index, item, slot_type)` where the 1.12 wire carries
//! `(index, item, count, display_id, 0, random_property, slot_type)`.)

use std::collections::{BTreeSet, HashMap, HashSet};

use db::PgPool;
use rand::Rng;
use rand::seq::SliceRandom;
use shared::ObjectGuid;

use crate::entities::{ItemTemplate, fold_item_stats};

pub use wire::server::loot::roll_vote_mask;

/// A corpse can hold at most this many rolled items. upstream: LootMgr.h `MAX_NR_LOOT_ITEMS`.
const MAX_NR_LOOT_ITEMS: usize = 16;

/// Hard cap on `reference_loot_template` nesting depth. A negative `min_count_or_ref` points at a
/// reference template that itself may reference further; a cyclic or self-referential ref row (or a
/// chain whose entries never yield a concrete item) would recurse forever — `drops` never fills, so
/// the [`MAX_NR_LOOT_ITEMS`] cap never trips — and overflow the map-tick stack on every creature
/// death. Real reference chains are 1–2 deep (the live DB's deepest `reference → reference` hop is
/// one).
///
/// # This fuse is defence in depth, not a substitute for the load-time check
///
/// The comment this replaces named `LootTemplate::Verify` as upstream's cycle rejector. That was
/// wrong: `LootTemplate::Verify` checks group chances and carries a literal
/// `// TODO: References validity checks`. Upstream's cycle handling is
/// [`check_loot_refs`] — `LootStore::CheckLootRefs` → `IsValidReference`, which on a detected cycle
/// sets `lsi.mincountOrRef = 0` and so permanently disarms the offending row *in the store*.
///
/// That distinction decides whether the fuse can stand alone, and it cannot: two members of the
/// upstream validation family change **what ends up in the store**, and a runtime bail changes only
/// what happens once a bad row is already there.
///
/// * `IsValidReference` prunes the cycle — the fuse instead re-walks the cycle to depth 10 on
///   *every single roll* of the affected template, and silently drops whatever the truncated chain
///   would have yielded.
/// * `IsValidItemTemplate` drops rows outright ([`is_valid_item_template`]) — a reference row with
///   a negative chance, or an item row naming an entry absent from `item_template`, must never
///   reach the roller at all.
///
/// So the family is ported (this module's [`LootStore::load`] → [`is_valid_item_template`] /
/// [`verify_templates`] → [`LootStore::report_unused_loot_ids`] →
/// [`LootStore::check_reference_templates`]) **and** the fuse stays. Keeping it is deliberate: the
/// port's stores are also filled by test seams and could be filled by a future reload path that does
/// not run the load-time pass, and a map-tick stack overflow is not an acceptable failure mode for a
/// bad DB row. Removing it would be a divergence from this decision, not a cleanup.
const MAX_LOOT_REF_DEPTH: u32 = 10;

/// One `*_loot_template` row.
///
/// upstream: LootMgr.h `LootStoreItem`.
#[derive(Debug, Clone, Copy)]
struct LootEntry {
    item: u32,
    /// Drop chance in percent; the sign carried quest-ness and has been stripped.
    chance: f32,
    /// Entries sharing a non-zero group roll one drop between them.
    group: u8,
    /// Minimum stack when positive; a `reference_loot_template` id when negative.
    min_count_or_ref: i32,
    /// Maximum stack (or reference repetitions).
    max_count: u32,
    /// A quest drop: rolled in for everyone, but the slot is shown only to a viewer whose active
    /// quests need the item (`HasQuestForItem`), gated at view time by [`viewer_slot_type`].
    needs_quest: bool,
    /// `condition_id` — rolled in for everyone, then shown only to a viewer who satisfies it at view
    /// time (`0` = none). upstream: `LootStoreItem::conditionId`.
    condition: u32,
}

/// One loot id's entries, split the way the reference's `LootTemplate` stores them.
#[derive(Debug, Default)]
struct LootTemplate {
    /// Non-grouped entries: each rolls independently.
    entries: Vec<LootEntry>,
    /// Grouped entries by group id: one drop per group.
    groups: HashMap<u8, LootGroup>,
}

/// upstream: LootMgr.h `LootTemplate::LootGroup` — explicitly-chanced entries roll against their
/// chance first; if all miss, an equal-chanced entry is picked at random.
#[derive(Debug, Default)]
struct LootGroup {
    explicit: Vec<LootEntry>,
    equal: Vec<LootEntry>,
}

impl LootGroup {
    /// Whether this group holds at least one quest drop.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp [`LootTemplate::LootGroup::HasQuestDrop`]
    fn has_quest_drop(&self) -> bool {
        self.explicit
            .iter()
            .chain(&self.equal)
            .any(|entry| entry.needs_quest)
    }

    /// Whether this group holds a drop one of the viewer's active quests still wants
    /// (`needs_item` is `Player::HasQuestForItem`).
    ///
    /// A group's entries are matched by item id alone — the reference does not follow a
    /// *reference* row nested inside a group here, so a quest drop reachable only that way is not
    /// seen. Ported as-is; references are followed on the ungrouped arm of
    /// [`LootTemplate::has_quest_drop_for`], exactly like the reference.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp [`LootTemplate::LootGroup::HasQuestDropForPlayer`]
    fn has_quest_drop_for(&self, needs_item: &dyn Fn(u32) -> bool) -> bool {
        self.explicit
            .iter()
            .chain(&self.equal)
            .any(|entry| needs_item(entry.item))
    }
}

impl LootTemplate {
    /// Whether this template can ever yield a quest drop, following `reference_loot_template` rows.
    ///
    /// `group` is a reference row's own group column: a non-zero one narrows the referenced
    /// template to that single group, exactly as the reference passes its own per-entry group column.
    /// `depth` carries the same recursion fuse [`LootStore::process_ref`] uses, so a cyclic
    /// reference chain bails instead of overflowing the stack (the reference has no such fuse).
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp [`LootTemplate::HasQuestDrop`]
    fn has_quest_drop(
        &self,
        reference: &HashMap<u32, LootTemplate>,
        group: u8,
        depth: u32,
    ) -> bool {
        if depth >= MAX_LOOT_REF_DEPTH {
            tracing::warn!(
                depth,
                "loot reference recursion fuse tripped scanning for quest drops — cyclic reference_loot_template?"
            );
            return false;
        }
        if group != 0 {
            return self
                .groups
                .get(&group)
                .is_some_and(LootGroup::has_quest_drop);
        }
        for entry in &self.entries {
            if entry.min_count_or_ref < 0 {
                let Some(referenced) = reference.get(&entry.min_count_or_ref.unsigned_abs()) else {
                    continue;
                };
                if referenced.has_quest_drop(reference, entry.group, depth + 1) {
                    return true;
                }
            } else if entry.needs_quest {
                return true;
            }
        }
        self.groups.values().any(LootGroup::has_quest_drop)
    }

    /// Whether this template can yield a drop one of the viewer's active quests still wants
    /// (`needs_item` is `Player::HasQuestForItem`). The `group`/`depth` arguments work exactly as
    /// in [`has_quest_drop`](Self::has_quest_drop).
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp [`LootTemplate::HasQuestDropForPlayer`]
    fn has_quest_drop_for(
        &self,
        reference: &HashMap<u32, LootTemplate>,
        group: u8,
        needs_item: &dyn Fn(u32) -> bool,
        depth: u32,
    ) -> bool {
        if depth >= MAX_LOOT_REF_DEPTH {
            tracing::warn!(
                depth,
                "loot reference recursion fuse tripped scanning a viewer's quest drops — cyclic reference_loot_template?"
            );
            return false;
        }
        if group != 0 {
            return self
                .groups
                .get(&group)
                .is_some_and(|group| group.has_quest_drop_for(needs_item));
        }
        for entry in &self.entries {
            if entry.min_count_or_ref < 0 {
                let Some(referenced) = reference.get(&entry.min_count_or_ref.unsigned_abs()) else {
                    continue;
                };
                if referenced.has_quest_drop_for(reference, entry.group, needs_item, depth + 1) {
                    return true;
                }
            } else if needs_item(entry.item) {
                return true;
            }
        }
        self.groups
            .values()
            .any(|group| group.has_quest_drop_for(needs_item))
    }
}

/// What the client needs to show (and stack) a dropped item.
#[derive(Debug, Clone, Copy)]
pub struct ItemInfo {
    /// `item_template.displayid`.
    pub display_id: u32,
    /// `item_template.stackable` — the largest stack one slot holds.
    pub stack_size: u32,
    /// What a vendor charges per `buy_count` (`item_template.buyprice`), in copper.
    pub buy_price: u32,
    /// What a vendor pays per unit (`item_template.sellprice`); `0` = unsellable.
    pub sell_price: u32,
    /// Units per purchase click at a vendor (`item_template.buycount`).
    pub buy_count: u32,
    /// `item_template.maxdurability`; `0` for indestructible items.
    pub max_durability: u32,
    /// Class bitmask allowed to use the item (`item_template.allowableclass`).
    pub allowable_class: u32,
    /// Race bitmask allowed to use the item (`item_template.allowablerace`).
    pub allowable_race: u32,
    /// Binding rule (`item_template.bonding`); `1` = binds when picked up.
    pub bonding: u8,
    /// `item_template.FoodType` (1-indexed pet-diet category; `0` = not pet food). Feeds the pet-diet
    /// check against `CreatureFamily.petFoodMask`.
    pub food_type: u8,
    /// `item_template.itemlevel` (repair costs key off it).
    pub item_level: u32,
    /// `item_template.quality` (0 grey ... 5 legendary).
    pub quality: u8,
    /// `item_template.requiredreputationfaction` — the faction whose standing gates the item
    /// (`0` = no explicit faction; the vendor's own faction is used when only a rank is set).
    pub required_reputation_faction: u32,
    /// `item_template.requiredreputationrank` — minimum reputation rank (0 hated … 7 exalted)
    /// required to see/buy the item; `0` = no requirement.
    pub required_reputation_rank: u32,
    /// `item_template.requiredhonorrank` — minimum `PvP` honor rank required to buy; `0` = none.
    pub required_honor_rank: u32,
    /// `item_template.requiredlevel` — minimum character level the buy gate enforces alongside
    /// an honor-rank requirement.
    pub required_level: u32,
    /// `item_template.spellid_1` — the first item-spell slot's spell (`0` = none). With a negative
    /// [`spell_charges_base`](Self::spell_charges_base) it marks a charged consumable whose sell
    /// price is prorated by its remaining charges.
    pub spell_id_1: u32,
    /// `item_template.spellcharges_1` — the first slot's base charges (negative = expendable). The
    /// per-instance current charges live on `OwnedItem::spell_charges`. upstream: `proto.Spells[0]`.
    pub spell_charges_base: i32,
    /// `item_template.minmoneyloot` — the low bound of the coin an openable container yields
    /// (lockboxes, coin pouches); `0` for items that hold no money. upstream: `proto.MinMoneyLoot`.
    pub min_money_loot: u32,
    /// `item_template.maxmoneyloot` — the high bound; `0` means the container holds no coin, in which
    /// case [`roll_item`](LootStore::roll_item) yields no gold. upstream: `proto.MaxMoneyLoot`.
    pub max_money_loot: u32,
}

/// All creature/gameobject/reference loot templates plus the item info the loot window needs.
#[derive(Debug, Default)]
pub struct LootStore {
    creature: HashMap<u32, LootTemplate>,
    gameobject: HashMap<u32, LootTemplate>,
    pickpocketing: HashMap<u32, LootTemplate>,
    skinning: HashMap<u32, LootTemplate>,
    /// `disenchant_loot_template`, keyed by the item prototype's `DisenchantID` — the shards/dusts an
    /// item yields when disenchanted (effect 99). upstream: `LootTemplates_Disenchant`.
    disenchant: HashMap<u32, LootTemplate>,
    fishing: HashMap<u32, LootTemplate>,
    reference: HashMap<u32, LootTemplate>,
    /// `item_loot_template`, keyed by the container item's `item_template` entry — the loot inside
    /// openable items (clams, spice bags, etc.).
    item_containers: HashMap<u32, LootTemplate>,
    /// `mail_loot_template`, keyed by `MailTemplate.dbc` id — the items a template mail carries as
    /// its attachment (quest reward mails, the Scourge Invasion event mail).
    /// upstream: `LootTemplates_Mail`.
    mail: HashMap<u32, LootTemplate>,
    items: HashMap<u32, ItemInfo>,
    /// Each item's `item_template.name`, keyed by entry. Kept beside [`items`](Self::items) rather than
    /// on the `Copy` [`ItemInfo`] so the bot factory can read an item's display name from memory
    /// instead of the DB, without giving every cached `ItemInfo` a heap-owned `String`.
    item_names: HashMap<u32, String>,
    /// The full `item_template`-derived half of every item, keyed by entry. Lets the item-building
    /// paths (login, fresh creation, mail) read template columns from memory instead of the DB.
    templates: HashMap<u32, ItemTemplate>,
    /// `item_enchantment_template`, keyed by random-property *group* (`item_template.randomproperty`):
    /// the candidate `(ench, chance)` rolls. Used by [`LootStore::roll_random_property`].
    random_property: HashMap<i32, Vec<(u32, f32)>>,
}

/// One rolled drop sitting in a corpse.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-item flags mirroring upstream's `LootItem` members"
)]
pub struct LootSlot {
    /// The window slot index the client addresses in `CMSG_AUTOSTORE_LOOT_ITEM`.
    pub slot: u8,
    /// `item_template` entry.
    pub item: u32,
    /// Stack count.
    pub count: u32,
    /// `item_template.displayid` for the window icon.
    pub display_id: u32,
    /// `item_template.quality` (0 grey … 5 legendary), so group-loot rules can compare it against
    /// the group's loot threshold. upstream: `LootItem::isUnderThreshold`.
    pub quality: u8,
    /// This drop is a quest item (`LootStoreItem.needs_quest` / an under-threshold quest drop): it is
    /// rolled into the loot for everyone but is only *visible* to a viewer whose active quests still
    /// need it (`HasQuestForItem`), and is always forced takeable (never rolled). upstream:
    /// `LootItem::lootItemType == LOOTITEM_TYPE_QUEST`.
    pub needs_quest: bool,
    /// The `condition_id` gating this drop (`0` = none): rolled into the loot regardless of looter,
    /// then shown only to a viewer who satisfies the condition at view time. upstream:
    /// `LootItem::conditionId` (`LOOTITEM_TYPE_CONDITIONNAL`).
    pub condition: u32,
    /// `ITEM_FLAG_MULTI_DROP` — a free-for-all drop paid to *each* eligible looter independently
    /// rather than consumed globally. The single [`looted`](Self::looted) flag is only set once every
    /// owner has taken it; per-looter "already taken" tracking lives on the world side. upstream:
    /// `LootItem::freeForAll`.
    pub free_for_all: bool,
    /// Set once the item has been stored; looted slots vanish from later responses. For a
    /// [`free_for_all`](Self::free_for_all) drop this flips only after every owner has taken it.
    pub looted: bool,
    /// The `ItemRandomProperties` id ("of the Monkey") rolled when the drop entered the window
    /// (`0` = none). Every loot and roll packet shows it, and the item is stored with exactly it.
    /// upstream: `LootItem::randomPropertyId`, rolled in the `LootItem` constructor by
    /// `Item::GenerateItemRandomPropertyId`.
    pub random_property_id: u32,
    /// The corpse's round-robin current looter is not `AllowedForPlayer` for this drop (a quest
    /// item they do not need, a condition they fail, a quest starter they already hold), so any
    /// other owner may take it straight away instead of waiting for a release that never comes.
    /// Decided once, when the shared loot is filled. upstream: `LootItem::currentLooterPass`.
    pub current_looter_pass: bool,
}

/// One container item's loot window as it was persisted to `item_loot` — the contents still sitting
/// inside a lockbox/clam/sack its owner opened but never emptied.
///
/// Read back at login and handed to the map with the player, which rebuilds the live window through
/// [`LootStore::restore_item_loot`]. Without this the window lived only in map memory: a logout
/// re-sealed the container and, since its loot is rolled exactly once on open, the contents were
/// gone for good.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::LoadLootFromDB`, fed by
/// `PLAYER_LOGIN_QUERY_LOADITEMLOOT`.
#[derive(Debug, Clone)]
pub struct PersistedItemLoot {
    /// The container item's guid.
    pub item_guid: ObjectGuid,
    /// Coin left in the window (upstream's `itemid = 0` row).
    pub gold: u32,
    /// The remaining drops, in window order: `(item_template entry, stack count, random property
    /// id)`.
    pub drops: Vec<(u32, u32, u32)>,
}

/// The `LootSlotType` the client uses to decide whether a window item can be taken, only viewed, or
/// assigned by the master looter. upstream: `LootSlotType` in `LootMgr.h`.
pub mod slot_type {
    /// The item can be looted by this viewer. upstream: `LOOT_SLOT_NORMAL`.
    pub const NORMAL: u8 = 0;
    /// The item is shown but not takeable (a roll is in progress). upstream: `LOOT_SLOT_VIEW`.
    pub const VIEW: u8 = 1;
    /// Only the master looter may assign the item. upstream: `LOOT_SLOT_MASTER`.
    pub const MASTER: u8 = 2;
}

/// A dead creature's rolled loot.
#[derive(Debug, Clone, Default)]
pub struct Loot {
    /// Copper remaining in the corpse.
    pub gold: u32,
    /// Rolled drops, in window-slot order.
    pub items: Vec<LootSlot>,
    /// The one player entitled to this loot, for every loot class upstream builds with a
    /// **one-element** `m_ownerSet`: a pickpocketed or skinned creature, an opened or disenchanted
    /// item, a fishing catch, battleground bones. `None` for the classes whose entitlement is a
    /// *set* — a creature corpse, whose owners are the tapper or the tapping group and live in
    /// [`LootContext`](crate::world::LootContext) — and for loot that has not been attributed.
    ///
    /// Kept on the loot rather than beside it because upstream keeps it there: `m_ownerSet` is a
    /// `Loot` member, so it is created and destroyed with the window it guards and can never be
    /// left behind pointing at a guid whose loot is gone.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.h `Loot::m_ownerSet`, as filled by the
    /// `Loot::Loot(Player*, …)` constructors that end in `m_ownerSet.insert(player->GetObjectGuid())`.
    pub owner: Option<ObjectGuid>,
    /// A `Corpse.EmptyLootShow` window: the corpse rolled nothing, but sparkles and opens to an
    /// empty window anyway, so a mob that dropped nothing is not told apart from one already
    /// looted. Releasing it marks the corpse looted for everyone.
    /// upstream: `Loot::m_isFakeLoot` / `LOOT_STATUS_FAKE_LOOT`.
    pub fake: bool,
}

impl Loot {
    /// Whether everything has been taken (the corpse can stop sparkling).
    #[must_use]
    pub fn is_taken(&self) -> bool {
        self.gold == 0 && self.items.iter().all(|slot| slot.looted)
    }

    /// The `SMSG_LOOT_RESPONSE` for a solo looter — every unlooted item is takeable. The
    /// shared-loot windows use [`response_for`](Self::response_for).
    ///
    /// upstream: `Loot::GetLootContentFor` for `NOT_GROUP_TYPE_LOOT`.
    #[must_use]
    pub fn response(&self, corpse: ObjectGuid, client_type: u8) -> (wire::ServerOpcode, Vec<u8>) {
        self.response_for(corpse, client_type, |_| Some(slot_type::NORMAL))
    }

    /// The `SMSG_LOOT_RESPONSE` as one viewer sees it: `slot_for` decides each unlooted item's
    /// [`slot_type`], or `None` to hide it — the group-loot "not your turn" case, which upstream
    /// `continue`s past so the row occupies no slot in the list at all.
    ///
    /// The layout is [`wire::server::loot::loot_response`]; this only chooses the rows.
    ///
    /// upstream: `Loot::GetLootContentFor`.
    #[must_use]
    pub fn response_for(
        &self,
        corpse: ObjectGuid,
        client_type: u8,
        slot_for: impl Fn(&LootSlot) -> Option<u8>,
    ) -> (wire::ServerOpcode, Vec<u8>) {
        let shown: Vec<wire::server::loot::LootResponseItem> = self
            .items
            .iter()
            .filter(|slot| !slot.looted)
            .filter_map(|slot| {
                slot_for(slot).map(|kind| wire::server::loot::LootResponseItem {
                    loot_slot: slot.slot,
                    id: slot.item,
                    count: slot.count,
                    display_id: slot.display_id,
                    random_property_id: slot.random_property_id,
                    slot_type: kind,
                })
            })
            .collect();
        wire::server::loot::loot_response(corpse.raw(), client_type, self.gold, &shown)
    }
}

impl LootStore {
    /// Loads every loot template table and the dependent item info, dropping the rows the
    /// load-time validity gate rejects and reporting the group-chance defects upstream reports.
    ///
    /// `item_template` is read **first** because the gate needs it: an entry naming an item that
    /// does not exist is dropped, which is upstream's ordering too (`LoadLootTables` runs long
    /// after `ObjectMgr::LoadItemPrototypes`).
    ///
    /// The two whole-store passes are separate calls, as upstream separates them:
    /// [`report_unused_loot_ids`](Self::report_unused_loot_ids) needs the owning tables, and
    /// [`check_reference_templates`](Self::check_reference_templates) needs the battleground
    /// templates.
    ///
    /// # Errors
    /// Returns the database error if a query fails.
    // One sequential table load per store; the length is the field count, not branching.
    #[expect(clippy::too_many_lines)]
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!(
            r#"SELECT entry, name, displayid, stackable, buyprice, sellprice, buycount, maxdurability,
                    allowableclass, allowablerace, bonding, itemlevel, quality,
                    requiredreputationfaction, requiredreputationrank, requiredhonorrank,
                    requiredlevel, spellid_1, spellcharges_1, foodtype,
                    minmoneyloot, maxmoneyloot,
                    dmg_min1::real AS "dmg_min1!", dmg_max1::real AS "dmg_max1!", delay,
                    class, subclass, itemset, duration, inventorytype, containerslots,
                    armor, block, maxcount, flags, bagfamily, lockid, pagetext, area, map,
                    startquest, extraflags,
                    requiredskill, requiredskillrank, requiredspell, randomproperty, disenchantid,
                    stat_type1, stat_value1, stat_type2, stat_value2, stat_type3, stat_value3,
                    stat_type4, stat_value4, stat_type5, stat_value5, stat_type6, stat_value6,
                    stat_type7, stat_value7, stat_type8, stat_value8, stat_type9, stat_value9,
                    stat_type10, stat_value10,
                    holy_res, fire_res, nature_res, frost_res, shadow_res, arcane_res
             FROM vanilla.item_template"#
        )
        .fetch_all(pool)
        .await?;
        let mut items = HashMap::with_capacity(rows.len());
        let mut item_names = HashMap::with_capacity(rows.len());
        let mut templates = HashMap::with_capacity(rows.len());
        for row in rows {
            let entry = row.entry.unsigned_abs();
            item_names.insert(entry, row.name);
            let info = ItemInfo {
                display_id: row.displayid.max(0).unsigned_abs(),
                stack_size: row.stackable.max(1).unsigned_abs(),
                buy_price: u32::try_from(row.buyprice).unwrap_or(0),
                sell_price: u32::try_from(row.sellprice).unwrap_or(0),
                buy_count: u32::from(row.buycount.max(1).unsigned_abs()),
                max_durability: row.maxdurability.max(0).unsigned_abs(),
                allowable_class: u32::from_ne_bytes(row.allowableclass.to_ne_bytes()),
                allowable_race: u32::from_ne_bytes(row.allowablerace.to_ne_bytes()),
                bonding: u8::try_from(row.bonding).unwrap_or(0),
                food_type: u8::try_from(row.foodtype).unwrap_or(0),
                item_level: u32::from(row.itemlevel.unsigned_abs()),
                quality: u8::try_from(row.quality).unwrap_or(0),
                required_reputation_faction: u32::try_from(row.requiredreputationfaction)
                    .unwrap_or(0),
                required_reputation_rank: u32::try_from(row.requiredreputationrank).unwrap_or(0),
                required_honor_rank: u32::try_from(row.requiredhonorrank).unwrap_or(0),
                required_level: u32::from(row.requiredlevel.unsigned_abs()),
                spell_id_1: u32::try_from(row.spellid_1).unwrap_or(0),
                spell_charges_base: i32::from(row.spellcharges_1),
                min_money_loot: u32::try_from(row.minmoneyloot).unwrap_or(0),
                max_money_loot: u32::try_from(row.maxmoneyloot).unwrap_or(0),
            };
            let template = ItemTemplate {
                min_damage: row.dmg_min1,
                max_damage: row.dmg_max1,
                delay_ms: u32::try_from(row.delay).unwrap_or(0),
                item_class: u8::try_from(row.class).unwrap_or(0),
                item_subclass: u8::try_from(row.subclass).unwrap_or(0),
                item_set: row.itemset.max(0).unsigned_abs(),
                max_durability: row.maxdurability.max(0).unsigned_abs(),
                armor: u32::try_from(row.armor).unwrap_or(0),
                block: u32::try_from(row.block).unwrap_or(0),
                duration: u32::try_from(row.duration).unwrap_or(0),
                spell_charges: i32::from(row.spellcharges_1),
                inventory_type: u8::try_from(row.inventorytype).unwrap_or(0),
                required_level: u8::try_from(row.requiredlevel).unwrap_or(0),
                allowable_class: row.allowableclass,
                allowable_race: row.allowablerace,
                container_slots: u8::try_from(row.containerslots).unwrap_or(0),
                bonus_stats: fold_item_stats(
                    &[
                        i32::from(row.stat_type1),
                        i32::from(row.stat_type2),
                        i32::from(row.stat_type3),
                        i32::from(row.stat_type4),
                        i32::from(row.stat_type5),
                        i32::from(row.stat_type6),
                        i32::from(row.stat_type7),
                        i32::from(row.stat_type8),
                        i32::from(row.stat_type9),
                        i32::from(row.stat_type10),
                    ],
                    &[
                        i32::from(row.stat_value1),
                        i32::from(row.stat_value2),
                        i32::from(row.stat_value3),
                        i32::from(row.stat_value4),
                        i32::from(row.stat_value5),
                        i32::from(row.stat_value6),
                        i32::from(row.stat_value7),
                        i32::from(row.stat_value8),
                        i32::from(row.stat_value9),
                        i32::from(row.stat_value10),
                    ],
                ),
                resistances: [
                    u16::try_from(row.holy_res).unwrap_or(0),
                    u16::try_from(row.fire_res).unwrap_or(0),
                    u16::try_from(row.nature_res).unwrap_or(0),
                    u16::try_from(row.frost_res).unwrap_or(0),
                    u16::try_from(row.shadow_res).unwrap_or(0),
                    u16::try_from(row.arcane_res).unwrap_or(0),
                ],
                max_count: u32::try_from(row.maxcount).unwrap_or(0),
                flags: u32::try_from(row.flags).unwrap_or(0),
                bag_family: u32::try_from(row.bagfamily).unwrap_or(0),
                bonding: u8::try_from(row.bonding).unwrap_or(0),
                req_skill: u16::try_from(row.requiredskill).unwrap_or(0),
                req_skill_rank: u16::try_from(row.requiredskillrank).unwrap_or(0),
                req_spell: u32::try_from(row.requiredspell).unwrap_or(0),
                req_rep_faction: u32::try_from(row.requiredreputationfaction).unwrap_or(0),
                req_rep_rank: u32::try_from(row.requiredreputationrank).unwrap_or(0),
                max_stack: u32::try_from(row.stackable).unwrap_or(1).max(1),
                lock_id: u32::try_from(row.lockid).unwrap_or(0),
                page_text: u32::try_from(row.pagetext).unwrap_or(0),
                random_property_group: row.randomproperty,
                disenchant_id: u32::try_from(row.disenchantid).unwrap_or(0),
                area: u32::try_from(row.area).unwrap_or(0),
                map: u32::try_from(row.map).unwrap_or(0),
                start_quest: u32::try_from(row.startquest).unwrap_or(0),
                extra_flags: u32::try_from(row.extraflags).unwrap_or(0),
            };
            items.insert(entry, info);
            templates.insert(entry, template);
        }
        // upstream: `IsValidItemTemplate` asks `ObjectMgr::GetItemPrototype`; only existence is
        // read, so the gate takes the entry set rather than the prototypes themselves.
        let known_items: HashSet<u32> = items.keys().copied().collect();
        let creature = load_templates(pool, LootTable::Creature, &known_items).await?;
        let gameobject = load_templates(pool, LootTable::Gameobject, &known_items).await?;
        let reference = load_templates(pool, LootTable::Reference, &known_items).await?;
        let pickpocketing = load_templates(pool, LootTable::Pickpocketing, &known_items).await?;
        let skinning = load_templates(pool, LootTable::Skinning, &known_items).await?;
        let disenchant = load_templates(pool, LootTable::Disenchant, &known_items).await?;
        let fishing = load_templates(pool, LootTable::Fishing, &known_items).await?;
        let item_containers = load_templates(pool, LootTable::Item, &known_items).await?;
        let mail = load_mail_templates(pool, &known_items).await?;
        let random_property = load_random_properties(pool).await?;
        Ok(Self {
            creature,
            gameobject,
            pickpocketing,
            skinning,
            disenchant,
            fishing,
            reference,
            item_containers,
            mail,
            items,
            item_names,
            templates,
            random_property,
        })
    }

    /// An empty store (when loading failed; corpses simply drop nothing).
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// An otherwise-empty store in which each `(entry, name)` is a KNOWN item — the unit-test seam
    /// for every path that first asks "does this item exist?" and then prints its name (`.additem`,
    /// `.npc additem`, `.npc delitem`).
    ///
    /// The default store answers `None` for every entry, which is the "unknown `item_template`"
    /// path, so a test written without this seam exercises only the refusal and passes whether the
    /// success branch is right or not. The [`ItemInfo`] it seeds is deliberately minimal — display
    /// `0`, unstackable, free — so nothing about *pricing or stacking* should be asserted against it.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_named_items<'a>(items: impl IntoIterator<Item = (u32, &'a str)>) -> Self {
        let mut store = Self::default();
        for (entry, name) in items {
            store.items.insert(
                entry,
                ItemInfo {
                    display_id: 0,
                    stack_size: 1,
                    buy_price: 0,
                    sell_price: 0,
                    buy_count: 1,
                    max_durability: 0,
                    allowable_class: u32::MAX,
                    allowable_race: u32::MAX,
                    bonding: 0,
                    food_type: 0,
                    item_level: 1,
                    quality: 1,
                    required_reputation_faction: 0,
                    required_reputation_rank: 0,
                    required_honor_rank: 0,
                    required_level: 0,
                    spell_id_1: 0,
                    spell_charges_base: 0,
                    min_money_loot: 0,
                    max_money_loot: 0,
                },
            );
            store.item_names.insert(entry, name.to_owned());
        }
        store
    }

    /// An otherwise-empty store in which each `(entry, display_id, inventory_type)` is a known item
    /// with a MODEL — the seam for the projectile block a ranged cast carries
    /// (`Spell::WriteAmmoToPacket`), which reads the display id off [`ItemInfo`] and the inventory
    /// type off [`ItemTemplate`], two different halves of the store.
    ///
    /// The sibling seams both seed `display_id: 0` and no template at all, which is exactly the
    /// value a *missing* projectile lookup produces — so a test written on them passes whether the
    /// ammo arm resolves anything or not. That is the hole the arrow-projectile bug hid in.
    #[cfg(any(test, feature = "testkit"))]
    #[must_use]
    pub(crate) fn with_modeled_items(items: impl IntoIterator<Item = (u32, u32, u8)>) -> Self {
        let mut store = Self::default();
        for (entry, display_id, inventory_type) in items {
            let info = ItemInfo {
                display_id,
                stack_size: 1,
                buy_price: 0,
                sell_price: 0,
                buy_count: 1,
                max_durability: 0,
                allowable_class: u32::MAX,
                allowable_race: u32::MAX,
                bonding: 0,
                food_type: 0,
                item_level: 1,
                quality: 1,
                required_reputation_faction: 0,
                required_reputation_rank: 0,
                required_honor_rank: 0,
                required_level: 0,
                spell_id_1: 0,
                spell_charges_base: 0,
                min_money_loot: 0,
                max_money_loot: 0,
            };
            store.items.insert(entry, info);
            let mut template = crate::entities::ItemTemplate::test_zeroed();
            template.inventory_type = inventory_type;
            store.templates.insert(entry, template);
        }
        store
    }

    /// An otherwise-empty store in which each `(entry, spell_charges_base)` is a known item that
    /// carries CHARGES — the seam for the charge-display paths (the auction browser, the mail
    /// inbox), whose fallback only differs from zero when the template has a non-zero base.
    ///
    /// [`with_named_items`](Self::with_named_items) seeds `spell_charges_base: 0`, which makes the
    /// template fallback indistinguishable from a hard-coded zero, so a test written on that seam
    /// passes whether the fallback is wired or not. Everything else about the seeded [`ItemInfo`]
    /// is the same deliberate minimum — display `0`, unstackable, free.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_charged_items(items: impl IntoIterator<Item = (u32, i32)>) -> Self {
        let mut store = Self::default();
        for (entry, spell_charges_base) in items {
            store.items.insert(
                entry,
                ItemInfo {
                    display_id: 0,
                    stack_size: 1,
                    buy_price: 0,
                    sell_price: 0,
                    buy_count: 1,
                    max_durability: 0,
                    allowable_class: u32::MAX,
                    allowable_race: u32::MAX,
                    bonding: 0,
                    food_type: 0,
                    item_level: 1,
                    quality: 1,
                    required_reputation_faction: 0,
                    required_reputation_rank: 0,
                    required_honor_rank: 0,
                    required_level: 0,
                    spell_id_1: 0,
                    spell_charges_base,
                    min_money_loot: 0,
                    max_money_loot: 0,
                },
            );
        }
        store
    }

    /// An otherwise-empty store in which each `(entry, stack_size)` is a known item that STACKS —
    /// the seam for every stack-merge path (trade, mail, loot store), which can only merge onto a
    /// partial stack when the template's `stackable` is above 1.
    ///
    /// The sibling seams all seed `stack_size: 1`, under which no merge branch is reachable, so a
    /// test written on them passes whether the merge is right or not. Everything else about the
    /// seeded [`ItemInfo`] is the same deliberate minimum as
    /// [`with_named_items`](Self::with_named_items).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_stackable_items(items: impl IntoIterator<Item = (u32, u32)>) -> Self {
        let items: Vec<(u32, u32)> = items.into_iter().collect();
        let mut store = Self::with_named_items(items.iter().map(|&(entry, _)| (entry, "")));
        for (entry, stack_size) in items {
            if let Some(info) = store.items.get_mut(&entry) {
                info.stack_size = stack_size;
            }
        }
        store
    }

    /// An otherwise-empty store in which each `(entry, sell_price)` is a known item with that
    /// vendor value — the seam for the auction deposit, which every sibling seam leaves at zero
    /// and so prices at the `Auction.Deposit.Min` floor whatever the house charges.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_priced_items(items: impl IntoIterator<Item = (u32, u32)>) -> Self {
        let items: Vec<(u32, u32)> = items.into_iter().collect();
        let mut store = Self::with_named_items(items.iter().map(|&(entry, _)| (entry, "")));
        for (entry, sell_price) in items {
            if let Some(info) = store.items.get_mut(&entry) {
                info.sell_price = sell_price;
            }
        }
        store
    }

    /// An otherwise-empty store in which each `(entry, required_level, required_skill,
    /// required_skill_rank, required_spell)` is a known item carrying those `CanUseItem`
    /// requirements — the seam for the usability gates (need-before-greed), which every sibling
    /// seam leaves at zero and so passes whether the gate reads them or not.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_required_items(
        items: impl IntoIterator<Item = (u32, u32, u16, u16, u32)>,
    ) -> Self {
        let items: Vec<(u32, u32, u16, u16, u32)> = items.into_iter().collect();
        let mut store = Self::with_modeled_items(items.iter().map(|&(entry, ..)| (entry, 0, 0)));
        for (entry, level, skill, skill_rank, spell) in items {
            if let Some(info) = store.items.get_mut(&entry) {
                info.required_level = level;
            }
            if let Some(template) = store.templates.get_mut(&entry) {
                template.required_level = u8::try_from(level).unwrap_or(u8::MAX);
                template.req_skill = skill;
                template.req_skill_rank = skill_rank;
                template.req_spell = spell;
            }
        }
        store
    }

    /// Gives the known item `entry` the `item_template.class` and `stackable` named — the seam for
    /// the prototype tests every sibling seam leaves at class 0 (consumable) and stack 1.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_item_class(mut self, entry: u32, item_class: u8, max_stack: u32) -> Self {
        if let Some(template) = self.templates.get_mut(&entry) {
            template.item_class = item_class;
            template.max_stack = max_stack;
        }
        if let Some(info) = self.items.get_mut(&entry) {
            info.stack_size = max_stack;
        }
        self
    }

    /// Gives the known item `entry` the random-property group `group`, whose only row is
    /// `property_id` at 100% — the seam for the random-suffix paths, which every sibling seam
    /// leaves at group 0 ("no random property") and so passes whether the roll is wired or not.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_random_property(mut self, entry: u32, group: i32, property_id: u32) -> Self {
        if let Some(template) = self.templates.get_mut(&entry) {
            template.random_property_group = group;
        }
        self.random_property
            .insert(group, vec![(property_id, 100.0)]);
        self
    }

    /// Adds a **certain** single drop of `item` to `table`'s `loot_id` — the chaining form of
    /// [`with_certain_drops`](Self::with_certain_drops), for a store another seam already built.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_certain_drop(mut self, table: LootTable, loot_id: u32, item: u32) -> Self {
        let certain = Self::with_certain_drops([(table, loot_id, item)]);
        let (from, to) = match table {
            LootTable::Creature => (certain.creature, &mut self.creature),
            LootTable::Gameobject => (certain.gameobject, &mut self.gameobject),
            LootTable::Pickpocketing => (certain.pickpocketing, &mut self.pickpocketing),
            LootTable::Skinning => (certain.skinning, &mut self.skinning),
            LootTable::Disenchant => (certain.disenchant, &mut self.disenchant),
            LootTable::Fishing => (certain.fishing, &mut self.fishing),
            LootTable::Item => (certain.item_containers, &mut self.item_containers),
            LootTable::Reference => (certain.reference, &mut self.reference),
        };
        to.extend(from);
        self
    }

    /// An otherwise-empty store in which each `(table, loot_id, item)` is a **certain** single
    /// drop — the unit-test seam for every loot class whose window only exists once its template
    /// yielded something.
    ///
    /// The default store rolls nothing, so `roll_fishing` / `roll_item` / `roll_disenchant` and
    /// their siblings all take their "no rows, nothing to open" early return and a test written
    /// without this seam never reaches the window at all — it passes whether the success branch is
    /// right or not. The seeded entry is deliberately minimal: 100% chance, stack of one, no quest
    /// or condition gate, so nothing about *drop rates or grouping* should be asserted against it.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_certain_drops(
        drops: impl IntoIterator<Item = (LootTable, u32, u32)>,
    ) -> Self {
        let mut store = Self::default();
        for (table, loot_id, item) in drops {
            let table = match table {
                LootTable::Creature => &mut store.creature,
                LootTable::Gameobject => &mut store.gameobject,
                LootTable::Pickpocketing => &mut store.pickpocketing,
                LootTable::Skinning => &mut store.skinning,
                LootTable::Disenchant => &mut store.disenchant,
                LootTable::Fishing => &mut store.fishing,
                LootTable::Item => &mut store.item_containers,
                LootTable::Reference => &mut store.reference,
            };
            table.entry(loot_id).or_default().entries.push(LootEntry {
                item,
                chance: 100.0,
                group: 0,
                min_count_or_ref: 1,
                max_count: 1,
                needs_quest: false,
                condition: 0,
            });
        }
        store
    }

    /// Display and stacking info for an item entry.
    #[must_use]
    pub fn item_info(&self, entry: u32) -> Option<ItemInfo> {
        self.items.get(&entry).copied()
    }

    /// The item's `item_template.name`, or `None` if the entry is unknown.
    #[must_use]
    pub fn item_name(&self, entry: u32) -> Option<&str> {
        self.item_names.get(&entry).map(String::as_str)
    }

    /// The cached `item_template`-derived half of an item, or `None` if the entry is unknown.
    #[must_use]
    pub fn item_template(&self, entry: u32) -> Option<&ItemTemplate> {
        self.templates.get(&entry)
    }

    /// Whether a gameobject loot id can ever yield a quest drop — the static half of the highlight
    /// gate, which decides whether a chest belongs to the "activates for quests" set at all.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp [`LootStore::HaveQuestLootFor`]
    /// (`LootTemplates_Gameobject`)
    #[must_use]
    pub fn gameobject_has_quest_loot(&self, loot_id: u32) -> bool {
        self.gameobject
            .get(&loot_id)
            .is_some_and(|template| template.has_quest_drop(&self.reference, 0, 0))
    }

    /// Whether a gameobject loot id can yield a drop one *particular* viewer's active quests still
    /// want. `needs_item` is the viewer's `Player::HasQuestForItem` — in this port,
    /// `MapData::player_quest_needs` membership.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp [`LootStore::HaveQuestLootForPlayer`]
    /// (`LootTemplates_Gameobject`)
    #[must_use]
    pub fn gameobject_has_quest_loot_for(
        &self,
        loot_id: u32,
        needs_item: &dyn Fn(u32) -> bool,
    ) -> bool {
        self.gameobject
            .get(&loot_id)
            .is_some_and(|template| template.has_quest_drop_for(&self.reference, 0, needs_item, 0))
    }

    /// Test seam: seeds one `gameobject_loot_template` **quest** drop (a negative
    /// `chanceorquestchance`, which is how the reference marks one) under `loot_id`.
    ///
    /// [`with_certain_drops`](Self::with_certain_drops) cannot reach this: its rows are all
    /// `needs_quest: false`, so a store built with it answers "no quest loot" for every chest and a
    /// highlight test written against it can never distinguish a working gate from a dead one.
    #[cfg(test)]
    pub(crate) fn push_gameobject_quest_drop(&mut self, loot_id: u32, item: u32) {
        self.gameobject
            .entry(loot_id)
            .or_default()
            .entries
            .push(LootEntry {
                item,
                chance: 100.0,
                group: 0,
                min_count_or_ref: 1,
                max_count: 1,
                needs_quest: true,
                condition: 0,
            });
    }

    /// Test seam: seeds one `creature_loot_template` **quest** drop (a negative
    /// `chanceorquestchance`) under `loot_id` — the shape of every mob-dropped quest objective, and
    /// the only kind of drop 24 % of classic's creature loot ids consist of *entirely*.
    ///
    /// [`with_certain_drops`](Self::with_certain_drops) cannot reach this for the same reason
    /// [`push_gameobject_quest_drop`](Self::push_gameobject_quest_drop) exists: its rows are all
    /// `needs_quest: false`, so a corpse built with it is visible to everyone and a test written
    /// against it cannot tell a working per-viewer quest gate from a dead one.
    #[cfg(test)]
    pub(crate) fn push_creature_quest_drop(&mut self, loot_id: u32, item: u32) {
        self.creature
            .entry(loot_id)
            .or_default()
            .entries
            .push(LootEntry {
                item,
                chance: 100.0,
                group: 0,
                min_count_or_ref: 1,
                max_count: 1,
                needs_quest: true,
                condition: 0,
            });
    }

    /// Test seam: registers one entry's [`ItemInfo`] and [`ItemTemplate`], so the placement and
    /// stacking paths can be driven without a database. Loot tables stay empty.
    #[cfg(test)]
    pub(crate) fn push_item(&mut self, entry: u32, info: ItemInfo, template: ItemTemplate) {
        self.items.insert(entry, info);
        self.templates.insert(entry, template);
    }

    /// Test seam: seeds one **guaranteed** `mail_loot_template` row — a 100%-chance, ungrouped,
    /// unconditional `(item, count)` — under `mail_template_id`, which is the exact shape all 75
    /// live rows have. The generic [`with_certain_drops`](Self::with_certain_drops) seam cannot
    /// reach this table: `mail_loot_template` is the one loot class loaded outside
    /// [`load_templates`], so it has no [`LootTable`] variant.
    #[cfg(test)]
    pub(crate) fn push_mail_drop(&mut self, mail_template_id: u32, item: u32, count: u32) {
        self.push_conditional_mail_drop(mail_template_id, item, count, 0);
    }

    /// Test seam: [`push_mail_drop`](Self::push_mail_drop) with a `condition_id`. No shipped
    /// `mail_loot_template` row carries one (all 75 are unconditional), which is exactly why the
    /// receiver gate needs a fixture to be pinned at all.
    #[cfg(test)]
    pub(crate) fn push_conditional_mail_drop(
        &mut self,
        mail_template_id: u32,
        item: u32,
        count: u32,
        condition: u32,
    ) {
        self.mail
            .entry(mail_template_id)
            .or_default()
            .entries
            .push(LootEntry {
                item,
                chance: 100.0,
                group: 0,
                min_count_or_ref: i32::try_from(count).unwrap_or(1),
                max_count: count,
                needs_quest: false,
                condition,
            });
    }

    /// Rolls an `ItemRandomProperties` id from a random-property `group`
    /// (`item_template.randomproperty`) against the cached `chance` column (`0` when the group is
    /// empty or unknown). The in-memory equivalent of the old per-item `item_enchantment_template`
    /// read; the roll itself is [`pick_random_property`].
    /// upstream: `ObjectMgr::GetItemEnchantMod`.
    #[must_use]
    pub fn roll_random_property(&self, group: i32) -> u32 {
        if group == 0 {
            return 0;
        }
        let Some(rows) = self.random_property.get(&group) else {
            return 0;
        };
        pick_random_property(rows, &mut rand::rng())
    }

    /// How many creature loot templates loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.creature.len()
    }

    /// Whether the store has no creature templates.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.creature.is_empty()
    }

    /// Whether `reference_loot_template` holds `ref_loot_id`. The battleground loader asks this of
    /// its `battleground_template.PlayerSkinReflootId` before trusting it.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `LootMgr::ExistsRefLootTemplate` (:3342) →
    /// `LootTemplates_Reference.HaveLootFor`
    #[must_use]
    pub fn exists_ref_loot_template(&self, ref_loot_id: u32) -> bool {
        self.reference.contains_key(&ref_loot_id)
    }

    /// Reports every loot id an owning table names but no loot template defines, and every loot
    /// template nothing names. **Log-only**: not one row or template is dropped here.
    ///
    /// `area_ids` are `AreaTable.dbc` ids and `mail_template_ids` are `MailTemplate.dbc` ids — the
    /// two owning "tables" that are DBC-side, passed in so this module stays free of the DBC
    /// facade. The `reference_loot_template` sweep is *not* here: its ids are still being claimed
    /// at this point and are only judged by [`check_reference_templates`](Self::check_reference_templates).
    ///
    /// The three runtime `sqlx::query` statements below are not compile-time checked — the `.sqlx`
    /// cache is frozen in this workspace — so
    /// `the_loot_id_sweep_queries_decodes_against_the_live_schema` runs them against the real
    /// schema. `reference_loot_template_names.entry` is a `bigint` and decoding it as `i32` would
    /// fail at runtime only.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `LoadLootTemplates_Creature` (:2771) and its
    /// siblings, driven by `LoadLootTables` (LootMgr.h:473) from World.cpp:1198.
    ///
    /// # Errors
    /// Returns the database error if one of the owning-table queries fails.
    pub async fn report_unused_loot_ids(
        &self,
        pool: &PgPool,
        area_ids: &BTreeSet<u32>,
        mail_template_ids: &BTreeSet<u32>,
    ) -> Result<(), sqlx::Error> {
        let creature_ids: Vec<(i32, i32, i32)> = sqlx::query_as(
            "SELECT lootid, pickpocketlootid, skinninglootid FROM plugins.creature_template_all",
        )
        .fetch_all(pool)
        .await?;
        // upstream: `LoadLootTemplates_Creature` also erases id 0 — Alterac Valley's player loot
        // lives in `creature_loot_template` id 0 rather than in a table of its own.
        sweep_ids(
            &self.creature,
            LootTable::Creature.names(),
            creature_ids.iter().map(|row| row.0.unsigned_abs()),
            true,
            &[0],
        );
        sweep_ids(
            &self.pickpocketing,
            LootTable::Pickpocketing.names(),
            creature_ids.iter().map(|row| row.1.unsigned_abs()),
            true,
            &[],
        );
        sweep_ids(
            &self.skinning,
            LootTable::Skinning.names(),
            creature_ids.iter().map(|row| row.2.unsigned_abs()),
            true,
            &[],
        );
        // upstream: `GameObjectInfo::GetLootId` — `data1` is `chest.lootId` for
        // `GAMEOBJECT_TYPE_CHEST` (3) and `fishinghole.lootId` for `GAMEOBJECT_TYPE_FISHINGHOLE`
        // (25); every other type has no loot id at all.
        let gameobject_ids: Vec<(i16, i32)> =
            sqlx::query_as("SELECT type, data1 FROM vanilla.gameobject_template")
                .fetch_all(pool)
                .await?;
        sweep_ids(
            &self.gameobject,
            LootTable::Gameobject.names(),
            gameobject_ids
                .iter()
                .filter(|(kind, _)| *kind == 3 || *kind == 25)
                .map(|(_, loot_id)| loot_id.unsigned_abs()),
            true,
            &[],
        );
        sweep_ids(
            &self.disenchant,
            LootTable::Disenchant.names(),
            self.templates
                .values()
                .map(|template| template.disenchant_id),
            true,
            &[],
        );
        // upstream: `LoadLootTemplates_Fishing` erases id 0 — with the "fishing junk" config on, a
        // failed catch loots `fishing_loot_template` id 0, which no area owns.
        sweep_ids(
            &self.fishing,
            LootTable::Fishing.names(),
            area_ids.iter().copied(),
            false,
            &[0],
        );
        sweep_ids(
            &self.mail,
            MAIL_STORE_NAMES,
            mail_template_ids.iter().copied(),
            false,
            &[],
        );
        self.sweep_item_container_ids();
        self.check_reference_names(pool).await
    }

    /// `item_loot_template`'s sweep, which is the odd one out twice over: a lootable item with a
    /// non-zero `MaxMoneyLoot` counts as owning its id even with no loot rows (it opens for money
    /// alone), and the missing-id report is suppressed by the `DbStrictedCheck` log filter that
    /// `mangosd.conf.dist` ships **enabled** — "wdb have wrong data cases, so skip by default".
    ///
    /// The port has no log-filter switch, so the suppressed report stays suppressed: it is the
    /// shipped default and it fires on 181 of this DB's items. Only the unused half is reported.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `LoadLootTemplates_Item` (:2869)
    fn sweep_item_container_ids(&self) {
        /// `ITEM_FLAG_HAS_LOOT` — the item can be "opened" for loot.
        /// upstream: classic/src/game/Entities/ItemPrototype.h.
        const ITEM_FLAG_HAS_LOOT: u32 = 0x0000_0004;

        let mut ids: BTreeSet<u32> = self.item_containers.keys().copied().collect();
        for (&entry, template) in &self.templates {
            if template.flags & ITEM_FLAG_HAS_LOOT == 0 {
                continue;
            }
            let has_money = self
                .items
                .get(&entry)
                .is_some_and(|info| info.max_money_loot > 0);
            if ids.contains(&entry) || has_money {
                ids.remove(&entry);
            }
        }
        report_unused_ids(LootTable::Item.names(), &ids);
    }

    /// Cross-checks `reference_loot_template_names` against the reference store: an empty name, a
    /// name with no template, and a template with no name are each reported.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `LootStore::LoadAndCheckReferenceNames` (:232),
    /// called by `LoadLootTemplates_Reference`.
    async fn check_reference_names(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        // `entry` is a `bigint` in this schema, unlike every other loot id.
        let rows: Vec<(i64, String)> =
            sqlx::query_as("SELECT entry, name FROM vanilla.reference_loot_template_names")
                .fetch_all(pool)
                .await?;
        let mut without_name: BTreeSet<u32> = self.reference.keys().copied().collect();
        for (entry, name) in rows {
            let entry = u32::try_from(entry).unwrap_or(0);
            if name.is_empty() {
                tracing::error!(entry, "reference_loot_template_names row has an empty name");
            }
            if !without_name.remove(&entry) {
                tracing::error!(
                    entry,
                    "reference_loot_template_names row has a name but no reference template"
                );
            }
        }
        for entry in without_name {
            tracing::error!(
                entry,
                "reference_loot_template has an entry but no name in reference_loot_template_names"
            );
        }
        Ok(())
    }

    /// Walks every loot store's references: reports the dangling ones, **disarms the looping ones**,
    /// and finally reports the `reference_loot_template` ids nothing reaches.
    ///
    /// `used_ref_loot_ids` are the reference ids claimed outside the loot tables — today only
    /// `battleground_template.PlayerSkinReflootId`. That set is why upstream splits this out of
    /// `LoadLootTables` and runs it later (World.cpp:1395, after the battleground manager exists),
    /// and it is load-bearing on the live DB: reference id 1 is reached from no loot row at all and
    /// would be reported useless without it.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `CheckLootTemplates_Reference` (:2967)
    pub fn check_reference_templates(&mut self, used_ref_loot_ids: &BTreeSet<u32>) {
        let mut walk = ReferenceWalk {
            reference: &self.reference,
            unused: self.reference.keys().copied().collect(),
            disarmed: BTreeSet::new(),
        };
        // Upstream's order, which decides which of two mutually-looping rows is the one disarmed.
        for (store, table) in [
            (&self.creature, LootTable::Creature),
            (&self.fishing, LootTable::Fishing),
            (&self.gameobject, LootTable::Gameobject),
            (&self.item_containers, LootTable::Item),
            (&self.pickpocketing, LootTable::Pickpocketing),
            (&self.skinning, LootTable::Skinning),
            (&self.disenchant, LootTable::Disenchant),
        ] {
            walk.check_store(store, table.names(), false);
        }
        walk.check_store(&self.mail, MAIL_STORE_NAMES, false);
        walk.check_store(&self.reference, REFERENCE_STORE_NAMES, true);
        let mut unused = walk.unused;
        let disarmed = walk.disarmed;
        for id in used_ref_loot_ids {
            unused.remove(id);
        }
        report_unused_ids(REFERENCE_STORE_NAMES, &unused);
        disarm_rows(&mut self.reference, &disarmed);
    }

    /// Rolls a creature's drops and money.
    ///
    /// upstream: `Loot::CreateLoot` (corpse case) — fill from the creature template, then roll
    /// gold between the template bounds.
    #[must_use]
    /// Quest-flagged (negative chance) entries are rolled in for *everyone*; their per-looter
    /// visibility is decided later by [`viewer_slot_type`], not here. A conditional entry `conditions`
    /// rejects is dropped before its roll — see [`process`](Self::process).
    pub fn roll(
        &self,
        loot_id: u32,
        min_gold: u32,
        max_gold: u32,
        drop_rates: &crate::config::DropRates,
        conditions: &dyn Fn(u32) -> bool,
        rng: &mut impl Rng,
    ) -> Loot {
        let mut drops = Vec::new();
        if let Some(template) = self.creature.get(&loot_id) {
            self.process(template, drop_rates, conditions, &mut drops, rng);
        }
        Loot {
            gold: roll_gold(min_gold, max_gold, drop_rates.money, rng),
            items: index_slots(&drops, self),
            owner: None,
            fake: false,
        }
    }

    /// Whether `loot_id` names a `creature_loot_template` that exists — `Loot::FillLoot`'s success
    /// value, which is `true` whenever the template is found, however every roll inside it lands.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::FillLoot` (`if (!tab) return false;`)
    #[must_use]
    pub fn has_creature_loot(&self, loot_id: u32) -> bool {
        loot_id != 0 && self.creature.contains_key(&loot_id)
    }

    /// An otherwise-empty store holding a `creature_loot_template` `loot_id` that rolls nothing —
    /// the seam for a corpse whose template EXISTS (so `FillLoot` succeeds) but whose every roll
    /// missed, which the default store cannot express: there, no template exists at all.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_empty_creature_loot(loot_id: u32) -> Self {
        let mut store = Self::default();
        store.creature.entry(loot_id).or_default();
        store
    }

    /// upstream: `LootTemplate::Process` — independent rolls for plain entries (references expand
    /// into the referenced template `max_count` times), then one roll per group.
    ///
    /// Yields no money: a GO chest calls `GenerateMoneyLoot(GetGOInfo()->MinMoneyLoot, MaxMoneyLoot)`,
    /// but those two fields are never populated from `gameobject_template` on vanilla (a
    /// later-expansion column), so they are always `0`. Money in containers comes from the looted
    /// *item* instead — see [`roll_item`](Self::roll_item).
    #[must_use]
    pub fn roll_gameobject(
        &self,
        loot_id: u32,
        drop_rates: &crate::config::DropRates,
        conditions: &dyn Fn(u32) -> bool,
        rng: &mut impl Rng,
    ) -> Loot {
        let mut drops = Vec::new();
        if let Some(template) = self.gameobject.get(&loot_id) {
            self.process(template, drop_rates, conditions, &mut drops, rng);
        }
        Loot {
            gold: 0,
            items: index_slots(&drops, self),
            owner: None,
            fake: false,
        }
    }

    /// Rolls the loot inside an openable container item (clams, spice bags, lockboxes), keyed by the
    /// container's `item_template` entry, plus any coin the item itself yields
    /// (`item_template.min/maxmoneyloot`). upstream:
    /// `Loot::FillLoot(item->GetEntry(), LootTemplates_Item, ...)` then
    /// `GenerateMoneyLoot(proto->MinMoneyLoot, proto->MaxMoneyLoot)`.
    #[must_use]
    pub fn roll_item(
        &self,
        item_entry: u32,
        drop_rates: &crate::config::DropRates,
        conditions: &dyn Fn(u32) -> bool,
        rng: &mut impl Rng,
    ) -> Loot {
        let mut drops = Vec::new();
        if let Some(template) = self.item_containers.get(&item_entry) {
            self.process(template, drop_rates, conditions, &mut drops, rng);
        }
        let (min_money, max_money) = self
            .items
            .get(&item_entry)
            .map_or((0, 0), |info| (info.min_money_loot, info.max_money_loot));
        Loot {
            gold: roll_gold(min_money, max_money, drop_rates.money, rng),
            items: index_slots(&drops, self),
            owner: None,
            fake: false,
        }
    }

    /// Rebuilds an opened container item's loot window from its persisted [`PersistedItemLoot`]
    /// rows instead of rolling it — the login half of the `item_loot` round trip.
    ///
    /// The drops are re-indexed into window slots the way a fresh roll would be, so the restored
    /// window addresses its slots exactly as the pre-logout one did. Nothing is re-rolled: a
    /// container's contents are decided once, when it is first opened.
    ///
    /// Quest / condition status is not persisted and comes back `false` / `0`, which is upstream's
    /// own behaviour — `Item::LoadLootFromDB` calls the plain `Loot::AddItem(itemid, count, 0,
    /// propid)` overload, whose comment reads "at load its all will added as normal, but this not
    /// important for item loot case": a container item's window has a single owner, so there is no
    /// per-viewer gate left to apply.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::LoadLootFromDB`.
    #[must_use]
    pub fn restore_item_loot(&self, saved: &PersistedItemLoot, owner: ObjectGuid) -> Loot {
        let drops: Vec<DropItem> = saved
            .drops
            .iter()
            .map(|&(item, count, _)| DropItem {
                item,
                count,
                needs_quest: false,
                condition: 0,
            })
            .collect();
        let mut items = index_slots(&drops, self);
        // The saved property comes back as it was rolled, never re-rolled.
        // upstream: `Item::LoadLootFromDB` → `Loot::AddItem(item_id, item_amount, 0, item_propid)`.
        for (slot, &(_, _, random_property_id)) in items.iter_mut().zip(&saved.drops) {
            slot.random_property_id = random_property_id;
        }
        Loot {
            gold: saved.gold,
            items,
            owner: Some(owner),
            fake: false,
        }
    }

    /// Rolls a pickpocketing window for a live target (`PickpocketLootId`); the caller adds
    /// the level-scaled coin. Quest entries are rolled in for everyone and gated per viewer at view
    /// time; conditional ones are gated at the roll by `conditions`.
    /// upstream: `Loot::CreateLoot` (`LOOT_PICKPOCKETING`).
    #[must_use]
    pub fn roll_pickpocket(
        &self,
        loot_id: u32,
        drop_rates: &crate::config::DropRates,
        conditions: &dyn Fn(u32) -> bool,
        rng: &mut impl Rng,
    ) -> Loot {
        let mut drops = Vec::new();
        if let Some(template) = self.pickpocketing.get(&loot_id) {
            self.process(template, drop_rates, conditions, &mut drops, rng);
        }
        Loot {
            gold: 0,
            items: index_slots(&drops, self),
            owner: None,
            fake: false,
        }
    }

    /// Rolls a skinning window (`SkinningLootId`).
    /// upstream: `Loot::CreateLoot` (`LOOT_SKINNING`).
    #[must_use]
    pub fn roll_skinning(
        &self,
        loot_id: u32,
        drop_rates: &crate::config::DropRates,
        conditions: &dyn Fn(u32) -> bool,
        rng: &mut impl Rng,
    ) -> Loot {
        let mut drops = Vec::new();
        if let Some(template) = self.skinning.get(&loot_id) {
            self.process(template, drop_rates, conditions, &mut drops, rng);
        }
        Loot {
            gold: 0,
            items: index_slots(&drops, self),
            owner: None,
            fake: false,
        }
    }

    /// Rolls an item's disenchant yield (`item_template.DisenchantID`) into a loot window.
    /// upstream: `Loot(LOOT_DISENCHANTING)` → `FillLoot(DisenchantID, LootTemplates_Disenchant)`.
    #[must_use]
    pub fn roll_disenchant(
        &self,
        disenchant_id: u32,
        drop_rates: &crate::config::DropRates,
        conditions: &dyn Fn(u32) -> bool,
        rng: &mut impl Rng,
    ) -> Loot {
        let mut drops = Vec::new();
        if let Some(template) = self.disenchant.get(&disenchant_id) {
            self.process(template, drop_rates, conditions, &mut drops, rng);
        }
        Loot {
            gold: 0,
            items: index_slots(&drops, self),
            owner: None,
            fake: false,
        }
    }

    /// Rolls a fishing catch: the area's `fishing_loot_template`, falling back to the
    /// parent zone's. upstream: `Loot(LOOT_FISHING)` → `LootTemplates_Fishing`.
    pub fn roll_fishing(
        &self,
        area: u32,
        zone: u32,
        drop_rates: &crate::config::DropRates,
        conditions: &dyn Fn(u32) -> bool,
        rng: &mut impl Rng,
    ) -> Loot {
        let mut drops = Vec::new();
        let template = self.fishing.get(&area).or_else(|| self.fishing.get(&zone));
        if let Some(template) = template {
            self.process(template, drop_rates, conditions, &mut drops, rng);
        }
        Loot {
            gold: 0,
            items: index_slots(&drops, self),
            owner: None,
            fake: false,
        }
    }

    /// Rolls the attachment a template mail carries: the `mail_loot_template` rows keyed by the
    /// mail's `MailTemplate.dbc` id. Yields no money — a mail's copper rides the `mail` row, not the
    /// loot. An id with no rows rolls nothing, which is the reference's `noEmptyError` case (most
    /// mail templates are text-only).
    ///
    /// Deliberately takes **no** [`DropRates`](crate::config::DropRates): `LootTemplates_Mail` is
    /// one of the two stores the reference constructs with `ratesAllowed = false`, so a server
    /// running `Rate.Drop.Item.*` above 1 must not make a quest's reward mail *more* likely to carry
    /// its item than Blizzard's, and one running below 1 must not make a promised reward vanish. The
    /// rate-neutral default is passed instead.
    ///
    /// `conditions` is the **receiver's** gate: upstream builds the window as
    /// `Loot mailLoot(receiver, …)`, so the lone owner is the player the mail is addressed to and
    /// every conditional entry is judged against them. Both callers supply that receiver — the
    /// send-time arm from the map it posts on, the deferred arm from the map the receiver logs in
    /// to.
    ///
    /// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::prepareItems` —
    /// `Loot mailLoot(receiver, m_mailTemplateId, LOOT_MAIL)` →
    /// `FillLoot(id, LootTemplates_Mail, player, true, true)` with
    /// `LootStore LootTemplates_Mail(..., false)`.
    #[must_use]
    pub fn roll_mail(
        &self,
        mail_template_id: u32,
        conditions: &dyn Fn(u32) -> bool,
        rng: &mut impl Rng,
    ) -> Loot {
        let mut drops = Vec::new();
        let rates = crate::config::DropRates::default();
        if let Some(template) = self.mail.get(&mail_template_id) {
            self.process(template, &rates, conditions, &mut drops, rng);
        }
        Loot {
            gold: 0,
            items: index_slots(&drops, self),
            owner: None,
            fake: false,
        }
    }

    /// Rolls a `reference_loot_template` directly by its id — the path the battleground insignia takes
    /// (`FillLoot(refLootId, LootTemplates_Reference, …)`). Yields no money. upstream:
    /// `Loot::CreateLoot` (`LOOT_INSIGNIA`) reading `BattleGround::GetPlayerSkinRefLootId`.
    #[must_use]
    pub fn roll_reference(
        &self,
        ref_id: u32,
        drop_rates: &crate::config::DropRates,
        conditions: &dyn Fn(u32) -> bool,
        rng: &mut impl Rng,
    ) -> Loot {
        let mut drops = Vec::new();
        if let Some(template) = self.reference.get(&ref_id) {
            self.process(template, drop_rates, conditions, &mut drops, rng);
        }
        Loot {
            gold: 0,
            items: index_slots(&drops, self),
            owner: None,
            fake: false,
        }
    }

    /// Rolls one template into `drops`.
    ///
    /// **Quest** entries are not filtered here: they are rolled in for everyone and carry their
    /// `needs_quest` status forward on the [`DropItem`], so the per-viewer visibility gate
    /// ([`viewer_slot_type`]) decides who sees them — upstream likewise rolls every quest item into
    /// the loot and gates it per player at `AllowedForPlayer` / `GetSlotTypeForSharedLoot`.
    ///
    /// **Conditional** entries are different, and the difference is load-bearing: upstream drops an
    /// entry whose `conditionId` the loot's owners do not satisfy *before* it is rolled at all
    /// (`LootTemplate::Process` and both arms of `LootGroup::Roll` `continue` past it ahead of the
    /// chance test). In a group that awards exactly one slot, letting a condition-locked entry win
    /// the roll and hiding it at view time would make the corpse drop one item fewer. So `conditions`
    /// — "the loot owner, or any eligible owner under group loot, satisfies this `condition_id`" —
    /// gates the roll here, and the per-viewer gate still applies afterwards to decide *which* owner
    /// sees it.
    ///
    /// upstream: `LootTemplate::Process` + `LootTemplate::PlayerOrGroupFulfilsCondition`.
    fn process(
        &self,
        template: &LootTemplate,
        drop_rates: &crate::config::DropRates,
        conditions: &dyn Fn(u32) -> bool,
        drops: &mut Vec<DropItem>,
        rng: &mut impl Rng,
    ) {
        self.process_ref(template, drop_rates, conditions, drops, rng, 0);
    }

    /// The recursive body of [`process`](Self::process), carrying the `reference_loot_template`
    /// nesting `depth` so a cyclic/self-referential ref row bails at [`MAX_LOOT_REF_DEPTH`] instead
    /// of overflowing the stack. Callers outside the reference chain enter at depth 0 via `process`.
    fn process_ref(
        &self,
        template: &LootTemplate,
        drop_rates: &crate::config::DropRates,
        conditions: &dyn Fn(u32) -> bool,
        drops: &mut Vec<DropItem>,
        rng: &mut impl Rng,
        depth: u32,
    ) {
        if depth >= MAX_LOOT_REF_DEPTH {
            tracing::warn!(
                depth,
                "loot reference recursion fuse tripped — cyclic reference_loot_template? bailing"
            );
            return;
        }
        for entry in &template.entries {
            if drops.len() >= MAX_NR_LOOT_ITEMS {
                return;
            }
            // An entry nobody may see never reaches its chance roll. upstream: `Process` skips a
            // conditional entry the loot owners do not satisfy (`PlayerOrGroupFulfilsCondition`)
            // *before* it calls `LootStoreItem::Roll` on that entry.
            if entry.condition != 0 && !conditions(entry.condition) {
                continue;
            }
            // upstream: `LootStoreItem::Roll` — a base-100% entry is guaranteed before any rate;
            // otherwise the chance is scaled by the rate keyed to the entry's kind. Quest status
            // does not gate the roll, only the later view.
            if !self.entry_rolls(entry, drop_rates, rng) {
                continue;
            }
            if entry.min_count_or_ref < 0 {
                let Some(referenced) = self.reference.get(&entry.min_count_or_ref.unsigned_abs())
                else {
                    continue;
                };
                for _ in 0..entry.max_count {
                    self.process_ref(referenced, drop_rates, conditions, drops, rng, depth + 1);
                }
            } else {
                drops.push(DropItem::from_entry(entry, rng));
            }
        }
        for group in template.groups.values() {
            if drops.len() >= MAX_NR_LOOT_ITEMS {
                return;
            }
            // `drops` so far is this loot's accumulated items — the reference's `IsItemAlreadyIn`.
            if let Some(entry) = roll_group(
                group,
                &|item| drops.iter().any(|drop| drop.item == item),
                conditions,
                rng,
            ) {
                if entry.min_count_or_ref < 0 {
                    if let Some(referenced) =
                        self.reference.get(&entry.min_count_or_ref.unsigned_abs())
                    {
                        for _ in 0..entry.max_count {
                            self.process_ref(
                                referenced,
                                drop_rates,
                                conditions,
                                drops,
                                rng,
                                depth + 1,
                            );
                        }
                    }
                } else {
                    drops.push(DropItem::from_entry(&entry, rng));
                }
            }
        }
    }

    /// Whether one non-grouped loot entry passes its drop roll. A base-100% entry is guaranteed
    /// regardless of rate; otherwise the chance is scaled by the rate keyed to the entry's kind —
    /// `Rate.Drop.Item.Referenced` for a reference entry, `.Quest` for a quest entry, else the
    /// item's per-quality rate. upstream: `LootStoreItem::Roll`.
    fn entry_rolls(
        &self,
        entry: &LootEntry,
        drop_rates: &crate::config::DropRates,
        rng: &mut impl Rng,
    ) -> bool {
        if entry.chance >= 100.0 {
            return true;
        }
        let rate = if entry.min_count_or_ref < 0 {
            drop_rates.item_referenced
        } else if entry.needs_quest {
            drop_rates.item_quest
        } else {
            self.quality_rate(entry.item, drop_rates)
        };
        rng.random_range(0.0..100.0) < entry.chance * rate
    }

    /// The configured drop multiplier for an item's quality (1.0 when the item is unknown).
    fn quality_rate(&self, item: u32, drop_rates: &crate::config::DropRates) -> f32 {
        self.item_info(item)
            .map_or(1.0, |info| drop_rates.for_quality(info.quality))
    }
}

/// One rolled drop, carrying the quest/condition status forward from its [`LootEntry`] so the
/// per-viewer visibility gate can apply it without re-reading the template. upstream: the fields
/// `LootItem` copies from `LootStoreItem` in its constructor.
#[derive(Debug, Clone, Copy)]
struct DropItem {
    item: u32,
    count: u32,
    needs_quest: bool,
    condition: u32,
}

impl DropItem {
    /// A plain (non-reference) entry with its stack size rolled. upstream: `LootItem::LootItem`.
    fn from_entry(entry: &LootEntry, rng: &mut impl Rng) -> Self {
        Self {
            item: entry.item,
            count: roll_count(entry, rng),
            needs_quest: entry.needs_quest,
            condition: entry.condition,
        }
    }
}

/// The dropped stack size: `urand(min_count, max_count)`. upstream: `LootItem::LootItem`.
fn roll_count(entry: &LootEntry, rng: &mut impl Rng) -> u32 {
    let min = entry.min_count_or_ref.unsigned_abs().max(1);
    let max = entry.max_count.max(min);
    rng.random_range(min..=max)
}

/// upstream: `LootTemplate::LootGroup::Roll` — explicitly-chanced entries consume one shared roll
/// in shuffled order; if none hits, an equal-chanced entry is picked.
///
/// **Quest** items stay in the roll: their per-looter visibility is decided later by
/// [`viewer_slot_type`], so the group pays out a slot for everyone and each viewer sees it only if
/// they qualify. A **conditional** item whose condition the owners do not satisfy is skipped instead
/// — in both arms, *before* the chance test, so its chance is never subtracted from the shared roll
/// and the group still awards its slot to some other candidate. An equal-chanced item already in the
/// loot (`already_looted`) gets a 50% chance to be passed over for the next candidate.
fn roll_group(
    group: &LootGroup,
    already_looted: &dyn Fn(u32) -> bool,
    conditions: &dyn Fn(u32) -> bool,
    rng: &mut impl Rng,
) -> Option<LootEntry> {
    let mut explicit: Vec<&LootEntry> = group.explicit.iter().collect();
    explicit.shuffle(rng);
    let mut chance = rng.random_range(0.0..100.0);
    for entry in explicit {
        // upstream: "In explicit chance -> This item cannot be added!" — the `continue` sits ahead of
        // both the `chance >= 100` shortcut and the `chance -= lsi->chance` subtraction.
        if entry.condition != 0 && !conditions(entry.condition) {
            continue;
        }
        if entry.chance >= 100.0 {
            return Some(*entry);
        }
        chance -= entry.chance;
        if chance < 0.0 {
            return Some(*entry);
        }
    }
    // Equal-chanced: shuffle, then take the first candidate — but an item already in the loot is
    // skipped half the time in favour of the next. upstream: LootGroup::Roll's `IsItemAlreadyIn`
    // 50%-reroll on the EqualChanced pass, then its own condition `continue`, in that order.
    let mut equal: Vec<&LootEntry> = group.equal.iter().collect();
    equal.shuffle(rng);
    for entry in equal {
        if already_looted(entry.item) && rng.random_range(0..2) == 1 {
            continue;
        }
        if entry.condition != 0 && !conditions(entry.condition) {
            continue;
        }
        return Some(*entry);
    }
    None
}

/// upstream: `Loot::GenerateMoneyLoot` — equal bounds pay the maximum; wide ranges roll in
/// 256-copper steps to stay inside the reference's 16-bit random. The rolled amount is scaled by
/// `Rate.Drop.Money` and truncated (`uint32(amount * rate)`), per banding branch.
fn roll_gold(min: u32, max: u32, money_rate: f32, rng: &mut impl Rng) -> u32 {
    if max == 0 {
        0
    } else if max <= min {
        scale_money(max, money_rate)
    } else if max - min < 32700 {
        scale_money(rng.random_range(min..=max), money_rate)
    } else {
        scale_money(rng.random_range((min >> 8)..=(max >> 8)), money_rate) << 8
    }
}

/// Scales a coin amount by `Rate.Drop.Money` and truncates, matching the reference's
/// `uint32(amount * rate)`. upstream: `Loot::GenerateMoneyLoot` / the pickpocket coin roll.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "coin amounts are small; truncation matches the reference's uint32 cast"
)]
pub fn scale_money(amount: u32, rate: f32) -> u32 {
    (f64::from(amount) * f64::from(rate)) as u32
}

/// Picks an `ItemRandomProperties` id from a random-property group's `(ench, chance)` candidates,
/// in the order the group was loaded.
///
/// The roll is a *fixed* `[0, 100)` — **not** the group's own total — walked against the running
/// cumulative chance. That distinction is the whole behaviour: most vanilla groups sum to more than
/// 100 (544 of the shipped 772, up to 131.01), and for those every candidate past the point where
/// the running sum reaches 100 is unreachable. Normalising the roll to the group total would make
/// those tails reachable and hand every affected item a different suffix distribution than retail.
///
/// A group summing *below* 100 can fall out of the first pass with nothing chosen; upstream then
/// re-rolls it as `irand(0, floor(sum * 100) + 1) / 100` — C integer division, so the second roll is
/// a whole number of percent — and walks the same list again. Only groups summing under 100 ever
/// reach it (204 of the 772, all in 99.52–100.0).
///
/// An empty candidate list (group `0` / an unknown group) yields `0`, as does a list whose chances
/// are all non-positive.
///
/// upstream: classic/src/game/Entities/ItemEnchantmentMgr.cpp `GetItemEnchantMod`
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the second-pass bound is `(int)floor(fCount * 100) + 1` upstream; fCount is below \
              100 on this path, so the product fits an i32 with room to spare"
)]
pub(crate) fn pick_random_property(rows: &[(u32, f32)], rng: &mut impl Rng) -> u32 {
    if rows.is_empty() {
        return 0;
    }
    // upstream: `double dRoll = rand_chance();` — uniform [0, 100).
    let mut roll: f64 = rng.random_range(0.0..100.0);
    let mut cumulative = 0.0_f64;
    for &(ench, chance) in rows {
        cumulative += f64::from(chance);
        if cumulative > roll {
            return ench;
        }
    }
    // "we could get here only if sum of all enchantment chances is lower than 100%".
    let bound = (cumulative * 100.0).floor() as i32 + 1;
    roll = f64::from(rng.random_range(0..=bound) / 100);
    cumulative = 0.0;
    for &(ench, chance) in rows {
        cumulative += f64::from(chance);
        if cumulative > roll {
            return ench;
        }
    }
    0
}

/// Loads `item_enchantment_template` into a per-group `(ench, chance)` list, the in-memory backing
/// for [`LootStore::roll_random_property`].
///
/// Rows outside `(0.000001, 100]` are dropped at load, exactly as upstream drops them — they must
/// not contribute to the cumulative sum [`pick_random_property`] walks.
///
/// upstream: `LoadRandomEnchantmentsTable` (ItemEnchantmentMgr.cpp).
async fn load_random_properties(
    pool: &PgPool,
) -> Result<HashMap<i32, Vec<(u32, f32)>>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT entry, ench, chance::real AS "chance!"
           FROM vanilla.item_enchantment_template"#
    )
    .fetch_all(pool)
    .await?;
    let mut groups: HashMap<i32, Vec<(u32, f32)>> = HashMap::new();
    for row in rows {
        if row.chance <= 0.000_001 || row.chance > 100.0 {
            continue;
        }
        groups
            .entry(row.entry)
            .or_default()
            .push((u32::try_from(row.ench).unwrap_or(0), row.chance));
    }
    Ok(groups)
}

/// Loads one loot-template table into grouped form.
///
/// upstream: `LootStore::LoadLootTable` + `LootTemplate::AddEntry`.
///
/// One literal SELECT per table (sqlx's compile-time checking needs each spelled out); the length is
/// the table count, not branching.
async fn load_templates(
    pool: &PgPool,
    table: LootTable,
    known_items: &HashSet<u32>,
) -> Result<HashMap<u32, LootTemplate>, sqlx::Error> {
    // The two loot tables share a schema; sqlx's compile-time checking needs a literal per table.
    let rows = match table {
        LootTable::Creature => {
            sqlx::query_as!(
                LootRow,
                "SELECT entry, item, chanceorquestchance, groupid, mincountorref, maxcount, \
                        condition_id \
                 FROM vanilla.creature_loot_template",
            )
            .fetch_all(pool)
            .await?
        }
        LootTable::Gameobject => {
            sqlx::query_as!(
                LootRow,
                "SELECT entry, item, chanceorquestchance, groupid, mincountorref, maxcount, \
                        condition_id \
                 FROM vanilla.gameobject_loot_template",
            )
            .fetch_all(pool)
            .await?
        }
        LootTable::Reference => {
            sqlx::query_as!(
                LootRow,
                "SELECT entry, item, chanceorquestchance, groupid, mincountorref, maxcount, \
                        condition_id \
                 FROM vanilla.reference_loot_template",
            )
            .fetch_all(pool)
            .await?
        }
        LootTable::Pickpocketing => {
            sqlx::query_as!(
                LootRow,
                "SELECT entry, item, chanceorquestchance, groupid, mincountorref, maxcount, \
                        condition_id \
                 FROM vanilla.pickpocketing_loot_template",
            )
            .fetch_all(pool)
            .await?
        }
        LootTable::Skinning => {
            sqlx::query_as!(
                LootRow,
                "SELECT entry, item, chanceorquestchance, groupid, mincountorref, maxcount, \
                        condition_id \
                 FROM vanilla.skinning_loot_template",
            )
            .fetch_all(pool)
            .await?
        }
        LootTable::Disenchant => {
            sqlx::query_as!(
                LootRow,
                "SELECT entry, item, chanceorquestchance, groupid, mincountorref, maxcount, \
                        condition_id \
                 FROM vanilla.disenchant_loot_template",
            )
            .fetch_all(pool)
            .await?
        }
        LootTable::Fishing => {
            sqlx::query_as!(
                LootRow,
                "SELECT entry, item, chanceorquestchance, groupid, mincountorref, maxcount, \
                        condition_id \
                 FROM vanilla.fishing_loot_template",
            )
            .fetch_all(pool)
            .await?
        }
        LootTable::Item => {
            sqlx::query_as!(
                LootRow,
                "SELECT entry, item, chanceorquestchance, groupid, mincountorref, maxcount, \
                        condition_id \
                 FROM vanilla.item_loot_template",
            )
            .fetch_all(pool)
            .await?
        }
    };
    let templates = group_rows(rows, table.names(), known_items);
    // upstream: `LootStore::LoadLootTable` ends with `Verify()`.
    verify_templates(&templates, table.names());
    Ok(templates)
}

/// Folds raw `*_loot_template` rows into per-id templates, splitting grouped entries into the
/// explicitly-chanced and equal-chanced halves the group roll wants, **dropping every row the
/// load-time validity gate rejects**.
///
/// A rejected row never reaches the store, exactly as upstream's `continue` past a `false`
/// [`is_valid_item_template`] keeps it out of `m_LootTemplates`. On the live DB not one row of the
/// nine tables is rejected (measured 2026-08-06; see the module tests), so this gate is a guard
/// against future content edits, not a filter that changes today's drops.
///
/// # Two `LoadLootTable` gates are deliberately NOT ported
///
/// Upstream rejects a row before the [`is_valid_item_template`] call when its `condition_id` is not
/// in `conditions`, and when a *reference* row (`mincountOrRef < 0`) carries a condition that
/// `ConditionEntry::CanBeUsedWithoutPlayer` refuses. The second needs upstream's static
/// `ConditionTargets[]` requirement table, which this port's `conditions` module does not have —
/// its [`satisfied_without_player`](crate::conditions::ConditionStore::satisfied_without_player) is
/// an *evaluation*, not the structural predicate. Porting one of the pair without the other would
/// be a half-gate, so neither is here; both are reported as an open item rather than approximated.
/// Neither would drop a row from the live DB (0 unknown `condition_id`s across the nine tables; the
/// six condition-bearing reference rows all resolve to `CONDITION_REQ_MAP_OR_WORLDOBJECT`, which
/// `CanBeUsedWithoutPlayer` admits).
///
/// upstream: `LootStore::LoadLootTable` + `LootTemplate::AddEntry` / `LootGroup::AddEntry`.
fn group_rows(
    rows: Vec<LootRow>,
    names: StoreNames,
    known_items: &HashSet<u32>,
) -> HashMap<u32, LootTemplate> {
    let mut templates: HashMap<u32, LootTemplate> = HashMap::new();
    for row in rows {
        let store_entry = row.entry.unsigned_abs();
        let item = row.item.unsigned_abs();
        // upstream reads these two with `Field::GetUInt8` / `GetUInt32`, which *truncate* rather
        // than clamp: a `groupid` of 300 arrives as 44 and a negative `maxcount` as a huge
        // `uint32` that the "maxcount too large" gate then rejects. Reproduced exactly so a future
        // out-of-range row is judged the way upstream judges it (the live tables hold
        // `groupid` 0–9 and `maxcount` 1–200, so nothing here is exercised by real data).
        let group = u8::try_from(row.groupid.rem_euclid(256)).unwrap_or(0);
        let max_count = u32::from_ne_bytes(i32::from(row.maxcount).to_ne_bytes());
        if max_count > u32::from(u8::MAX) {
            tracing::error!(
                table = names.table,
                entry = store_entry,
                item,
                max_count,
                limit = u32::from(u8::MAX),
                "loot row maxcount value too large - skipped"
            );
            continue;
        }
        if !is_valid_item_template(
            names,
            store_entry,
            item,
            group,
            row.mincountorref,
            row.chanceorquestchance,
            max_count,
            known_items,
        ) {
            continue;
        }
        let entry = LootEntry {
            item,
            chance: row.chanceorquestchance.abs(),
            group,
            min_count_or_ref: row.mincountorref,
            max_count,
            needs_quest: row.chanceorquestchance < 0.0,
            condition: row.condition_id.unsigned_abs(),
        };
        let template = templates.entry(store_entry).or_default();
        if entry.group == 0 {
            template.entries.push(entry);
        } else {
            let slot = template.groups.entry(entry.group).or_default();
            // upstream: `LootGroup::AddEntry` — zero chance means equal-chanced.
            if entry.chance == 0.0 {
                slot.equal.push(entry);
            } else {
                slot.explicit.push(entry);
            }
        }
    }
    templates
}

/// The table name and the human name upstream gives a store's `entry` column. Both appear verbatim
/// in every load-time diagnostic, so they travel together rather than being spelled at each site.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp — the `LootStore` constructor arguments
/// (`LootTemplates_Creature("creature_loot_template", "creature entry", true)`, …), read back
/// through `LootStore::GetName` / `LootStore::GetEntryName`.
#[derive(Debug, Clone, Copy)]
struct StoreNames {
    /// upstream: `LootStore::GetName`.
    table: &'static str,
    /// upstream: `LootStore::GetEntryName`.
    entry: &'static str,
}

/// upstream: `LootTemplates_Reference("reference_loot_template", "reference id", false)`. Named
/// separately because the reference store is the one every other store's diagnostics also name (a
/// dangling or looping ref is reported *against `reference_loot_template`*, not against the table
/// that pointed at it).
const REFERENCE_STORE_NAMES: StoreNames = StoreNames {
    table: "reference_loot_template",
    entry: "reference id",
};

/// upstream: `LootTemplates_Mail("mail_loot_template", "mail template id", false)`. Spelled as a
/// constant rather than a [`LootTable`] variant because `mail_loot_template` is loaded outside
/// [`load_templates`] (its query is a runtime one).
const MAIL_STORE_NAMES: StoreNames = StoreNames {
    table: "mail_loot_template",
    entry: "mail template id",
};

/// Whether one raw `*_loot_template` row is admissible. A `false` **drops the row from the store**
/// — this is not a log-only check: the caller `continue`s past it, so the entry never reaches the
/// roller and can never drop.
///
/// The `mincountOrRef < 0` arms deliberately do *not* check that the referenced template exists;
/// that is the whole-store pass ([`LootStore::check_reference_templates`]), because the reference
/// store may not be loaded yet when this runs.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `LootStore::IsValidItemTemplate` (:310)
#[expect(clippy::too_many_arguments)]
fn is_valid_item_template(
    names: StoreNames,
    entry: u32,
    item_id: u32,
    group: u8,
    min_count_or_ref: i32,
    chance_or_quest_chance: f32,
    max_count: u32,
    known_items: &HashSet<u32>,
) -> bool {
    let chance = chance_or_quest_chance.abs();
    // `group` is a `uint8` upstream and the field it is packed into is 7 bits wide.
    if group >= 1 << 7 {
        tracing::error!(
            table = names.table,
            entry,
            item = item_id,
            group,
            limit = 1 << 7,
            "loot row group must be smaller than the 7-bit field - skipped"
        );
        return false;
    }
    if min_count_or_ref == 0 {
        tracing::error!(
            table = names.table,
            entry,
            item = item_id,
            min_count_or_ref,
            "loot row has wrong mincountOrRef - skipped"
        );
        return false;
    }
    if min_count_or_ref > 0 {
        // An item entry (quest or not), possibly grouped.
        if !known_items.contains(&item_id) {
            tracing::error!(
                table = names.table,
                entry,
                item = item_id,
                "loot row item entry not listed in `item_template` - skipped"
            );
            return false;
        }
        // Zero chance is allowed for grouped entries only.
        if chance == 0.0 && group == 0 {
            tracing::error!(
                table = names.table,
                entry,
                item = item_id,
                "loot row is an equal-chanced grouped entry, but group not defined - skipped"
            );
            return false;
        }
        if chance != 0.0 && chance < 0.000_001 {
            tracing::error!(
                table = names.table,
                entry,
                item = item_id,
                chance,
                "loot row has too low a chance - skipped"
            );
            return false;
        }
        if max_count < min_count_or_ref.unsigned_abs() {
            tracing::error!(
                table = names.table,
                entry,
                item = item_id,
                max_count,
                min_count = min_count_or_ref,
                "loot row max count is less than its min count - skipped"
            );
            return false;
        }
    } else {
        // A reference row. A negative chance would mean "quest drop", which a reference cannot be.
        if chance_or_quest_chance < 0.0 {
            tracing::error!(
                table = names.table,
                entry,
                item = item_id,
                "negative chance is given for a loot reference - skipped"
            );
            return false;
        }
        if chance == 0.0 && group == 0 {
            tracing::error!(
                table = names.table,
                entry,
                item = item_id,
                "zero chance is given for a loot reference, it would never be used - skipped"
            );
            return false;
        }
    }
    // Referenced template existence is checked at whole-store level.
    true
}

/// Loads `mail_loot_template` — the items a template mail attaches.
///
/// This is a **runtime** `sqlx::query`, not the compile-time-checked macro that the other eight loot
/// tables use: a new macro query would have to be baked into the committed `.sqlx` cache, and
/// regenerating it is forbidden in this workspace. Nothing offline therefore proves the column types
/// here, so `the_mail_loot_template_query_decodes_against_the_live_schema` runs the real statement
/// against the real schema.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `LootTemplates_Mail` /
/// `LoadLootTemplates_Mail`.
async fn load_mail_templates(
    pool: &PgPool,
    known_items: &HashSet<u32>,
) -> Result<HashMap<u32, LootTemplate>, sqlx::Error> {
    use sqlx::Row as _;

    let rows = sqlx::query(
        "SELECT entry, item, chanceorquestchance, groupid, mincountorref, maxcount, condition_id \
         FROM vanilla.mail_loot_template",
    )
    .fetch_all(pool)
    .await?;
    let mut parsed = Vec::with_capacity(rows.len());
    for row in rows {
        parsed.push(LootRow {
            entry: row.try_get("entry")?,
            item: row.try_get("item")?,
            chanceorquestchance: row.try_get("chanceorquestchance")?,
            groupid: row.try_get("groupid")?,
            mincountorref: row.try_get("mincountorref")?,
            maxcount: row.try_get("maxcount")?,
            condition_id: row.try_get("condition_id")?,
        });
    }
    let templates = group_rows(parsed, MAIL_STORE_NAMES, known_items);
    // upstream: `LootStore::LoadLootTable` ends with `Verify()`.
    verify_templates(&templates, MAIL_STORE_NAMES);
    Ok(templates)
}

/// The overall chance of a group's *explicitly-chanced* half, quest drops excluded.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `LootTemplate::LootGroup::RawTotalChance` (:2536)
fn raw_total_chance(group: &LootGroup) -> f32 {
    group
        .explicit
        .iter()
        .filter(|entry| !entry.needs_quest)
        .map(|entry| entry.chance)
        .sum()
}

/// Reports the two group-chance defects upstream looks for. **Log-only** — nothing is dropped, and
/// a group over 100% still rolls exactly as it did before this ran.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `LootTemplate::LootGroup::Verify` (:2559) and
/// `LootTemplate::Verify` (:2742). `LootTemplate::Verify` carries a literal
/// `// TODO: References validity checks` — it does *not* check references; that is
/// [`LootStore::check_reference_templates`].
fn verify_templates(templates: &HashMap<u32, LootTemplate>, names: StoreNames) {
    for (&id, template) in templates {
        // Upstream stores groups in a vector indexed `group - 1` and reports `i + 1`, so the
        // reported group id is the group key either way; sorted for a deterministic log order.
        let mut group_ids: Vec<u8> = template.groups.keys().copied().collect();
        group_ids.sort_unstable();
        for group_id in group_ids {
            let Some(group) = template.groups.get(&group_id) else {
                continue;
            };
            let chance = raw_total_chance(group);
            // The reference's own comment: "TODO: replace with 100% when DBs will be ready".
            if chance > 101.0 {
                tracing::error!(
                    table = names.table,
                    entry = id,
                    group = group_id,
                    chance,
                    "loot group has total chance > 100%"
                );
            }
            if chance >= 100.0 && !group.equal.is_empty() {
                tracing::error!(
                    table = names.table,
                    entry = id,
                    group = group_id,
                    chance,
                    "loot group has items with chance=0% but a group total chance >= 100%"
                );
            }
        }
    }
}

/// Which loot-template table to read.
#[derive(Debug, Clone, Copy)]
pub(crate) enum LootTable {
    Creature,
    Gameobject,
    Reference,
    Pickpocketing,
    Skinning,
    Disenchant,
    Fishing,
    Item,
}

impl LootTable {
    /// The table name and `entry`-column description this store puts in its diagnostics.
    const fn names(self) -> StoreNames {
        match self {
            Self::Creature => StoreNames {
                table: "creature_loot_template",
                entry: "creature entry",
            },
            Self::Gameobject => StoreNames {
                table: "gameobject_loot_template",
                entry: "gameobject lootid",
            },
            Self::Reference => REFERENCE_STORE_NAMES,
            Self::Pickpocketing => StoreNames {
                table: "pickpocketing_loot_template",
                entry: "creature pickpocket lootid",
            },
            Self::Skinning => StoreNames {
                table: "skinning_loot_template",
                entry: "creature skinning id",
            },
            Self::Disenchant => StoreNames {
                table: "disenchant_loot_template",
                entry: "item disenchant id",
            },
            Self::Fishing => StoreNames {
                table: "fishing_loot_template",
                entry: "area id",
            },
            Self::Item => StoreNames {
                table: "item_loot_template",
                entry: "item entry with ITEM_FLAG_LOOTABLE",
            },
        }
    }
}

/// Where one `LootStoreItem` sits inside a [`LootTemplate`]. The reference walk finds cycles while
/// holding the reference store immutably, so the row it must disarm is addressed rather than
/// mutated on the spot.
///
/// upstream: the `lsi` reference `IsValidReference` writes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EntrySlot {
    /// `LootTemplate::Entries[i]` — an ungrouped entry.
    Ungrouped(usize),
    /// `LootTemplate::Groups[g - 1].ExplicitlyChanced[i]`.
    Explicit(u8, usize),
    /// `LootTemplate::Groups[g - 1].EqualChanced[i]`.
    Equal(u8, usize),
}

/// Every entry of one template, in the order upstream's `CheckLootRefs` visits them: the ungrouped
/// entries, then each group (ascending) explicitly-chanced-first. Copied out because the walk
/// recurses while holding the store.
fn template_entry_slots(template: &LootTemplate) -> Vec<(EntrySlot, LootEntry)> {
    let mut slots: Vec<(EntrySlot, LootEntry)> = template
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (EntrySlot::Ungrouped(index), *entry))
        .collect();
    let mut group_ids: Vec<u8> = template.groups.keys().copied().collect();
    group_ids.sort_unstable();
    for group_id in group_ids {
        let Some(group) = template.groups.get(&group_id) else {
            continue;
        };
        slots.extend(
            group
                .explicit
                .iter()
                .enumerate()
                .map(|(index, entry)| (EntrySlot::Explicit(group_id, index), *entry)),
        );
        slots.extend(
            group
                .equal
                .iter()
                .enumerate()
                .map(|(index, entry)| (EntrySlot::Equal(group_id, index), *entry)),
        );
    }
    slots
}

/// The whole-store reference pass: it finds dangling references, finds looping ones, and marks
/// which `reference_loot_template` ids are actually reachable.
///
/// This is the member of the validation family that **mutates the store** — a detected loop
/// disarms the row that closes it, which is upstream's cycle *prevention*. The runtime
/// [`MAX_LOOT_REF_DEPTH`] fuse cannot do this job; see that constant's documentation.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `LootStore::CheckLootRefs` (:271),
/// `LootTemplate::CheckLootRefs` (:2752), `LootTemplate::LootGroup::CheckLootRefs` (:2573) and
/// `IsValidReference` (:73)
struct ReferenceWalk<'refs> {
    /// The `reference_loot_template` store. Held immutably: prunes are collected in
    /// [`disarmed`](Self::disarmed) and applied afterwards.
    reference: &'refs HashMap<u32, LootTemplate>,
    /// Reference ids not yet seen used by anything. upstream: the `ref_set` pointer threaded
    /// through `CheckLootRefs`, whose leftovers `CheckLootTemplates_Reference` reports.
    unused: BTreeSet<u32>,
    /// The `(reference template id, slot)` pairs upstream disarms with `lsi.mincountOrRef = 0`.
    ///
    /// The walk consults this set exactly where upstream would have read the already-zeroed field,
    /// so a row disarmed while checking one store is no longer a reference when the next store's
    /// walk reaches it — which is what makes deferring the write equivalent to writing in place.
    disarmed: BTreeSet<(u32, EntrySlot)>,
}

impl ReferenceWalk<'_> {
    /// One store's pass. A template is abandoned at its first bad reference, exactly as upstream's
    /// `LootTemplate::CheckLootRefs` returns `false` on the first failure and leaves the rest of
    /// that template unchecked.
    ///
    /// `in_reference_store` says whether `store` *is* the reference store, whose rows an earlier
    /// pass may already have disarmed — upstream reads `mincountOrRef` back as `0` there and treats
    /// the row as a plain entry.
    fn check_store(
        &mut self,
        store: &HashMap<u32, LootTemplate>,
        names: StoreNames,
        in_reference_store: bool,
    ) {
        let mut ids: Vec<u32> = store.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(template) = store.get(&id) else {
                continue;
            };
            // upstream clears `prevRefs` once per template, not once per entry; every entry's
            // insert is undone before the next one is visited, so this is the same thing.
            let mut ok = true;
            for (slot, entry) in template_entry_slots(template) {
                if in_reference_store && self.disarmed.contains(&(id, slot)) {
                    continue;
                }
                let Some(ref_id) = reference_id(&entry) else {
                    continue;
                };
                let mut prev_refs = BTreeSet::new();
                if !self.enter_reference(ref_id, &mut prev_refs) {
                    ok = false;
                    break;
                }
            }
            if !ok {
                tracing::error!(
                    table = names.table,
                    entry_name = names.entry,
                    entry = id,
                    "critical error found in loot template references"
                );
            }
        }
    }

    /// Descends into reference `ref_id`, which the caller has just found named by a live row.
    /// upstream: the body of `IsValidReference` once `lsi.mincountOrRef < 0` holds.
    fn enter_reference(&mut self, ref_id: u32, prev_refs: &mut BTreeSet<u32>) -> bool {
        let Some(referenced) = self.reference.get(&ref_id) else {
            report_not_existed_id(REFERENCE_STORE_NAMES, ref_id);
            return false;
        };
        if !prev_refs.insert(ref_id) {
            // The pathway upstream prints is `prevRefs` in ascending id order (it is a `std::set`),
            // not visit order, with the repeating id appended.
            let mut pathway = String::new();
            for id in prev_refs.iter() {
                pathway.push_str(&id.to_string());
                pathway.push_str(" > ");
            }
            pathway.push_str(&ref_id.to_string());
            pathway.push('!');
            tracing::error!(
                table = REFERENCE_STORE_NAMES.table,
                entry_name = REFERENCE_STORE_NAMES.entry,
                reference = ref_id,
                pathway,
                "critical: loot reference is pointing to itself"
            );
            // Upstream counts a looping reference as used even so.
            self.unused.remove(&ref_id);
            return false;
        }
        let slots = template_entry_slots(referenced);
        let mut ok = true;
        for (slot, entry) in slots {
            if self.disarmed.contains(&(ref_id, slot)) {
                continue;
            }
            let Some(next) = reference_id(&entry) else {
                continue;
            };
            if !self.walk_from(ref_id, slot, next, prev_refs) {
                ok = false;
                break;
            }
        }
        prev_refs.remove(&ref_id);
        if ok {
            self.unused.remove(&ref_id);
        }
        ok
    }

    /// `IsValidReference` for one row *inside* the reference store — the only place a cycle can
    /// close, and so the only place a row is ever disarmed.
    ///
    /// A cycle cannot close on a top-level row: [`check_store`](Self::check_store) visits those
    /// with an empty `prev_refs`, so the first `insert` always succeeds.
    fn walk_from(
        &mut self,
        owner: u32,
        slot: EntrySlot,
        ref_id: u32,
        prev_refs: &mut BTreeSet<u32>,
    ) -> bool {
        if self.reference.contains_key(&ref_id) && prev_refs.contains(&ref_id) {
            // Disarm the row that closes the loop before reporting it, so the next store's walk
            // sees the same store upstream would have.
            self.disarmed.insert((owner, slot));
        }
        self.enter_reference(ref_id, prev_refs)
    }
}

/// The `reference_loot_template` id a row names, or `None` when the row is a plain item entry.
/// upstream: the `lsi.mincountOrRef < 0` test that opens `IsValidReference`.
fn reference_id(entry: &LootEntry) -> Option<u32> {
    (entry.min_count_or_ref < 0).then(|| entry.min_count_or_ref.unsigned_abs())
}

/// upstream: classic/src/game/Loot/LootMgr.cpp `LootStore::ReportNotExistedId` (:300)
fn report_not_existed_id(names: StoreNames, id: u32) {
    tracing::error!(
        table = names.table,
        entry_name = names.entry,
        entry = id,
        "loot id used in DB does not exist in its loot table"
    );
}

/// The shape every `LoadLootTemplates_X` sweep shares: walk the ids the *owning* table names, split
/// them into "this loot store has it" and "it does not" (`report_missing` decides whether the
/// second half is logged), then report whatever the loot store still holds that nothing named.
///
/// A `0` id is never a candidate — upstream guards each with `if (uint32 lootid = …)` or starts its
/// scan at index 1 — and `always_used` carries the ids upstream erases by hand before reporting
/// (the Alterac Valley player loot and the fishing-junk table, both id 0).
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `LoadLootTemplates_Creature` (:2771) and siblings
fn sweep_ids(
    store: &HashMap<u32, LootTemplate>,
    names: StoreNames,
    used: impl IntoIterator<Item = u32>,
    report_missing: bool,
    always_used: &[u32],
) {
    let (missing, unused) = partition_ids(store.keys().copied(), used, always_used);
    if report_missing {
        for id in missing {
            report_not_existed_id(names, id);
        }
    }
    report_unused_ids(names, &unused);
}

/// The pure half of [`sweep_ids`]: `(ids the owning table names but the loot store lacks, ids the
/// loot store holds that nothing names)`.
///
/// Kept separate from the logging so the sweep can be asserted on rather than watched in a log.
fn partition_ids(
    store_ids: impl IntoIterator<Item = u32>,
    used: impl IntoIterator<Item = u32>,
    always_used: &[u32],
) -> (BTreeSet<u32>, BTreeSet<u32>) {
    let mut unused: BTreeSet<u32> = store_ids.into_iter().collect();
    let mut missing = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for id in used {
        if id == 0 {
            continue;
        }
        if unused.contains(&id) {
            seen.insert(id);
        } else {
            missing.insert(id);
        }
    }
    for id in seen {
        unused.remove(&id);
    }
    for id in always_used {
        unused.remove(id);
    }
    (missing, unused)
}

/// Removes the rows the reference walk found closing a loop.
///
/// Upstream instead writes `lsi.mincountOrRef = 0` with the comment "set it to 0 so it will be
/// ignored from now" — but a zeroed row is no longer `< 0`, so `LootTemplate::Process` takes its
/// plain-item branch and adds `itemid` with `urand(0, maxcount)` rather than ignoring anything.
/// That defect is filed in `docs/porting/UPSTREAM_BUGS.md`; here the row is removed, which is what
/// the comment describes and what the disarming is for.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `IsValidReference` (:73), the loop arm
fn disarm_rows(reference: &mut HashMap<u32, LootTemplate>, disarmed: &BTreeSet<(u32, EntrySlot)>) {
    // Descending, so removing one row never shifts the index of a row still to be removed.
    for &(id, slot) in disarmed.iter().rev() {
        let Some(template) = reference.get_mut(&id) else {
            continue;
        };
        let rows = match slot {
            EntrySlot::Ungrouped(index) => Some((&mut template.entries, index)),
            EntrySlot::Explicit(group, index) => template
                .groups
                .get_mut(&group)
                .map(|group| (&mut group.explicit, index)),
            EntrySlot::Equal(group, index) => template
                .groups
                .get_mut(&group)
                .map(|group| (&mut group.equal, index)),
        };
        if let Some((rows, index)) = rows
            && index < rows.len()
        {
            rows.remove(index);
        }
    }
}

/// upstream: classic/src/game/Loot/LootMgr.cpp `LootStore::ReportUnusedIds` (:289)
fn report_unused_ids(names: StoreNames, ids: &BTreeSet<u32>) {
    for &id in ids {
        tracing::error!(
            table = names.table,
            entry_name = names.entry,
            entry = id,
            "loot template entry is not referenced from anywhere, and so is useless"
        );
    }
}

/// `ClientLootType` bytes for [`Loot::response`]. upstream: LootMgr.h.
pub mod client_loot {
    /// `CLIENT_LOOT_CORPSE` (also chests).
    pub const CORPSE: u8 = 1;
    /// `CLIENT_LOOT_PICKPOCKETING` (also skinning on the 1.12 wire).
    pub const PICKPOCKETING: u8 = 2;
    /// `CLIENT_LOOT_FISHING`.
    pub const FISHING: u8 = 3;
}

/// Whether the viewer may see the item at all: an owner whose active quests still need a quest
/// item, who satisfies a conditional item's condition, and who does not already hold the quest a
/// quest-starting drop begins — unless they are the master looter under master loot, who must
/// still be able to assign it.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `LootItem::AllowedForPlayer` (the QUEST /
/// CONDITIONAL arms and the `StartQuest` block, `player != masterLooter` — `masterLooter` being
/// resolved only when `m_lootMethod == MASTER_LOOT`) + `LootItem::IsAllowed`
#[must_use]
pub fn allowed_for_player(rules: Option<SharedLootRules>, item: &ViewerItem) -> bool {
    use crate::groups::LootMethod;
    item.is_owner
        && (!item.needs_quest || item.viewer_needs_quest)
        && (item.condition == 0 || item.viewer_satisfies_condition)
        && (!item.starts_taken_quest
            || rules.is_some_and(|r| r.method == LootMethod::Master && r.viewer == r.master))
}

/// The full per-viewer slot-type decision: the `AllowedForPlayer` visibility gate (owner, quest,
/// condition, free-for-all already-taken) followed by `GetSlotTypeForSharedLoot`. Returns the
/// [`slot_type`] the viewer sees, or `None` when the item is hidden from them.
///
/// `rules` is `None` for solo, ungrouped loot (`NOT_GROUP_TYPE_LOOT`): every item the viewer is
/// *allowed* to see is takeable. With group rules it applies the round-robin / threshold / master /
/// roll-in-progress (`blocked`) / released gates.
///
/// upstream: `LootItem::AllowedForPlayer` + `LootItem::GetSlotTypeForSharedLoot` in `LootMgr.cpp`.
#[must_use]
pub fn viewer_slot_type(rules: Option<SharedLootRules>, item: ViewerItem) -> Option<u8> {
    use crate::groups::LootMethod;
    // The master looter has to see a conditional item above the threshold to distribute it, even
    // when he does not fulfil the condition himself; the receiver is still checked when he assigns
    // it (`master_loot_give`). upstream: classic/src/game/Loot/LootMgr.cpp
    // `LootItem::GetSlotTypeForSharedLoot`'s `isMasterForConditionalOverThreshold` (4fb9b180a).
    let master_for_conditional_over_threshold = !item.under_threshold
        && item.condition != 0
        && !item.needs_quest
        && rules.is_some_and(|r| r.method == LootMethod::Master && r.viewer == r.master);
    // --- AllowedForPlayer / IsAllowed: can this viewer see the item at all? ---
    if !allowed_for_player(rules, &item) && !master_for_conditional_over_threshold {
        return None;
    }
    // A free-for-all (multi-drop) item is takeable by each eligible looter once, then hidden from
    // them. upstream: `if (freeForAll) return LOOT_SLOT_NORMAL;` + the per-looter `allowedGuid` erase.
    if item.free_for_all {
        return (!item.viewer_took_ffa).then_some(slot_type::NORMAL);
    }
    // --- GetSlotTypeForSharedLoot ---
    let Some(rules) = rules else {
        // NOT_GROUP_TYPE_LOOT: anything allowed above is takeable.
        return Some(slot_type::NORMAL);
    };
    // Round-robin gate: the current looter (or anyone, once released) may take it; nobody else.
    let round_robin =
        || (item.released || rules.viewer == rules.current_looter).then_some(slot_type::NORMAL);
    // Quest and conditional items take the dedicated branch: a quest item is forced takeable (never
    // rolled, regardless of quality), so it round-robins to whoever needs it. Under free-for-all
    // loot they are simply takeable. A conditional item above the threshold under master loot falls
    // through to the normal master-assign logic. upstream: the inner
    // `LOOTITEM_TYPE_QUEST || LOOTITEM_TYPE_CONDITIONNAL` switch over `m_lootMethod`.
    if item.needs_quest || item.condition != 0 {
        if rules.method == LootMethod::FreeForAll {
            return Some(slot_type::NORMAL);
        }
        let conditional_master = !item.under_threshold
            && !item.needs_quest
            && item.condition != 0
            && rules.method == LootMethod::Master;
        if !conditional_master {
            if item.blocked {
                return Some(slot_type::VIEW);
            }
            return round_robin();
        }
    }
    match rules.method {
        LootMethod::FreeForAll => Some(slot_type::NORMAL),
        LootMethod::RoundRobin => round_robin(),
        LootMethod::Group | LootMethod::NeedBeforeGreed => {
            if !item.under_threshold && item.blocked {
                Some(slot_type::VIEW)
            } else {
                round_robin()
            }
        }
        LootMethod::Master => {
            if item.under_threshold {
                round_robin()
            } else if rules.viewer == rules.master {
                Some(slot_type::MASTER)
            } else if item.blocked || rules.show_all_in_master_loot {
                // "give a chance to let others just see the content of the loot".
                Some(slot_type::VIEW)
            } else {
                None
            }
        }
    }
}

/// How a shared-loot item appears to one group member, for a plain (non-quest, non-conditional,
/// non-FFA) drop — a thin wrapper over [`viewer_slot_type`] kept for the group slot-type tests.
///
/// `blocked` means a group/need-before-greed roll is currently running on the item (shown but not
/// takeable); `released` means the round-robin current looter has released the corpse, opening its
/// items to everyone. A non-owner always sees `None`.
///
/// upstream: `LootItem::GetSlotTypeForSharedLoot` (the non-quest branch) in `LootMgr.cpp`.
#[must_use]
pub fn shared_slot_type(rules: SharedLootRules, item: SharedLootItem) -> Option<u8> {
    viewer_slot_type(
        Some(rules),
        ViewerItem {
            is_owner: item.is_owner,
            under_threshold: item.under_threshold,
            blocked: item.blocked,
            released: item.released,
            needs_quest: false,
            viewer_needs_quest: false,
            condition: 0,
            viewer_satisfies_condition: true,
            free_for_all: false,
            viewer_took_ffa: false,
            starts_taken_quest: false,
        },
    )
}

/// `ItemPrototype.ExtraFlags` bit: a quest-starting item drops regardless of the looter's status
/// on that quest. upstream: classic/src/game/Entities/ItemPrototype.h `ITEM_EXTRA_IGNORE_QUEST_STATUS`.
pub const ITEM_EXTRA_IGNORE_QUEST_STATUS: u32 = 0x02;

/// Whether a drop whose template starts `start_quest` must be hidden from a viewer who is already
/// on (or past) that quest: a non-zero `startquest`, no `ITEM_EXTRA_IGNORE_QUEST_STATUS` opt-out,
/// and a viewer quest status other than NONE. The world side resolves `viewer_on_or_past_quest`
/// (log status or completed history) and feeds the answer to [`ViewerItem::starts_taken_quest`].
/// upstream: classic/src/game/Loot/LootMgr.cpp `LootItem::AllowedForPlayer` (the `StartQuest`
/// block: `GetQuestStatus(StartQuest) != QUEST_STATUS_NONE`).
#[must_use]
pub fn start_quest_hides_drop(
    start_quest: u32,
    extra_flags: u32,
    viewer_on_or_past_quest: bool,
) -> bool {
    start_quest != 0 && extra_flags & ITEM_EXTRA_IGNORE_QUEST_STATUS == 0 && viewer_on_or_past_quest
}

/// The full per-item facts [`viewer_slot_type`] needs, including the per-viewer quest / condition /
/// free-for-all answers the world side has resolved for this looker.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-item predicates mirroring the reference's AllowedForPlayer/slot gates"
)]
pub struct ViewerItem {
    /// Whether the viewer is one of the corpse's eligible owners (`true` for solo loot).
    pub is_owner: bool,
    /// Whether the item's quality is below the group's loot threshold (goes round-robin, not roll).
    pub under_threshold: bool,
    /// Whether a roll is currently running on the item (shown as view-only).
    pub blocked: bool,
    /// Whether the corpse's current looter has released it (its items open to all owners).
    pub released: bool,
    /// Whether the drop is a quest item (`LootItem::lootItemType == QUEST`).
    pub needs_quest: bool,
    /// Whether *this* viewer's active quests still need the item (`HasQuestForItem`).
    pub viewer_needs_quest: bool,
    /// The drop's `condition_id` (`0` = none).
    pub condition: u32,
    /// Whether *this* viewer satisfies [`condition`](Self::condition) (`true` when there is none).
    pub viewer_satisfies_condition: bool,
    /// Whether the drop is a free-for-all (`ITEM_FLAG_MULTI_DROP`) item.
    pub free_for_all: bool,
    /// Whether *this* viewer has already taken the free-for-all item (then hidden from them).
    pub viewer_took_ffa: bool,
    /// Whether the drop starts a quest *this* viewer has already accepted or completed (and the
    /// template lacks `ITEM_EXTRA_IGNORE_QUEST_STATUS`) — see [`start_quest_hides_drop`].
    /// upstream: `LootItem::AllowedForPlayer`'s `StartQuest` block.
    pub starts_taken_quest: bool,
}

/// The group-wide loot rules in force on one corpse, as one viewer sees them.
#[derive(Debug, Clone, Copy)]
pub struct SharedLootRules {
    /// The group's loot method (snapshotted when the loot was generated).
    pub method: crate::groups::LootMethod,
    /// The member viewing the window.
    pub viewer: ObjectGuid,
    /// The round-robin current looter for this corpse.
    pub current_looter: ObjectGuid,
    /// The master looter (only meaningful under [`LootMethod::Master`](crate::groups::LootMethod::Master)).
    pub master: ObjectGuid,
    /// `Corpse.AllowAllItemsShowInMasterLoot`: under master loot, show every item to every owner
    /// as view-only rather than hiding what the master has not assigned. Only affects what the
    /// window *renders* — nothing becomes takeable.
    /// upstream: classic/src/game/Loot/LootMgr.cpp `GetSlotTypeForSharedLoot` (:570)
    pub show_all_in_master_loot: bool,
}

/// The per-item facts [`shared_slot_type`] needs about one drop.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-item predicates mirroring the reference's slot-type gates"
)]
pub struct SharedLootItem {
    /// Whether the viewer is one of the corpse's eligible owners.
    pub is_owner: bool,
    /// Whether the item's quality is below the group's loot threshold (goes round-robin, not roll).
    pub under_threshold: bool,
    /// Whether a roll is currently running on the item (shown as view-only).
    pub blocked: bool,
    /// Whether the corpse's current looter has released it (its items open to all owners).
    pub released: bool,
}

/// `ITEM_FLAG_MULTI_DROP` — a free-for-all drop paid to each eligible looter independently.
/// upstream: ItemPrototype.h `ITEM_FLAG_MULTI_DROP`.
const ITEM_FLAG_MULTI_DROP: u32 = 0x0000_0800;

/// Numbers rolled drops into window slots with display info, carrying each drop's quest/condition
/// status, resolving its free-for-all flag from the item template's flags and rolling its random
/// property.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `LootItem::LootItem(LootStoreItem const&, …)`
/// (`randomPropertyId = Item::GenerateItemRandomPropertyId(itemId)`)
fn index_slots(drops: &[DropItem], store: &LootStore) -> Vec<LootSlot> {
    drops
        .iter()
        .enumerate()
        .map(|(index, drop)| {
            let info = store.item_info(drop.item);
            let template = store.item_template(drop.item);
            let free_for_all =
                template.is_some_and(|template| template.flags & ITEM_FLAG_MULTI_DROP != 0);
            let random_property_id = template.map_or(0, |template| {
                store.roll_random_property(template.random_property_group)
            });
            LootSlot {
                slot: u8::try_from(index).unwrap_or(u8::MAX),
                item: drop.item,
                count: drop.count,
                display_id: info.map_or(0, |info| info.display_id),
                quality: info.map_or(0, |info| info.quality),
                needs_quest: drop.needs_quest,
                condition: drop.condition,
                free_for_all,
                looted: false,
                random_property_id,
                current_looter_pass: false,
            }
        })
        .collect()
}

/// A `*_loot_template` row as stored.
struct LootRow {
    entry: i32,
    item: i32,
    chanceorquestchance: f32,
    groupid: i16,
    mincountorref: i32,
    maxcount: i16,
    condition_id: i32,
}

#[cfg(test)]
mod tests {
    use shared::HighGuid;

    use super::*;

    /// The roll-time conditional gate for a test whose entries carry no condition (or whose owner
    /// satisfies them all) — upstream's `lootOwner == nullptr` / satisfied arm.
    fn all_conditions_met(_condition: u32) -> bool {
        true
    }

    fn plain_entry(item: u32, chance: f32) -> LootEntry {
        LootEntry {
            item,
            chance,
            group: 0,
            min_count_or_ref: 1,
            max_count: 1,
            needs_quest: false,
            condition: 0,
        }
    }

    /// A guaranteed reference entry pointing at `reference_loot_template` id `ref_abs` (stored as the
    /// negative `min_count_or_ref` the DB uses to mark a reference).
    fn ref_entry(ref_abs: u32, chance: f32) -> LootEntry {
        LootEntry {
            item: 0,
            chance,
            group: 0,
            min_count_or_ref: -(i32::try_from(ref_abs).expect("ref id fits i32")),
            max_count: 1,
            needs_quest: false,
            condition: 0,
        }
    }

    fn store_with(template: LootTemplate) -> LootStore {
        LootStore {
            creature: HashMap::from([(1, template)]),
            gameobject: HashMap::new(),
            pickpocketing: HashMap::new(),
            skinning: HashMap::new(),
            disenchant: HashMap::new(),
            fishing: HashMap::new(),
            reference: HashMap::new(),
            item_containers: HashMap::new(),
            mail: HashMap::new(),
            items: HashMap::from([(
                21,
                ItemInfo {
                    display_id: 9,
                    stack_size: 5,
                    buy_price: 0,
                    sell_price: 0,
                    buy_count: 1,
                    max_durability: 0,
                    allowable_class: u32::MAX,
                    allowable_race: u32::MAX,
                    bonding: 0,
                    food_type: 0,
                    item_level: 1,
                    quality: 1,
                    required_reputation_faction: 0,
                    required_reputation_rank: 0,
                    required_honor_rank: 0,
                    required_level: 0,
                    spell_id_1: 0,
                    spell_charges_base: 0,
                    min_money_loot: 0,
                    max_money_loot: 0,
                },
            )]),
            item_names: HashMap::new(),
            templates: HashMap::new(),
            random_property: HashMap::new(),
        }
    }

    /// An openable container item (no item-loot rows) whose only loot is `min..=max` copper.
    fn money_only_container(entry: u32, min: u32, max: u32) -> LootStore {
        let info = ItemInfo {
            display_id: 0,
            stack_size: 1,
            buy_price: 0,
            sell_price: 0,
            buy_count: 1,
            max_durability: 0,
            allowable_class: u32::MAX,
            allowable_race: u32::MAX,
            bonding: 0,
            food_type: 0,
            item_level: 1,
            quality: 1,
            required_reputation_faction: 0,
            required_reputation_rank: 0,
            required_honor_rank: 0,
            required_level: 0,
            spell_id_1: 0,
            spell_charges_base: 0,
            min_money_loot: min,
            max_money_loot: max,
        };
        LootStore {
            items: HashMap::from([(entry, info)]),
            ..LootStore::default()
        }
    }

    #[test]
    fn item_name_reads_back_the_cached_name() {
        // Arrange: a store carrying one item's cached name.
        let store = LootStore {
            item_names: HashMap::from([(21, "Linen Cloth".to_owned())]),
            ..LootStore::default()
        };

        // Act / Assert
        assert_eq!(store.item_name(21), Some("Linen Cloth"));
        assert_eq!(store.item_name(99), None, "unknown entry => None");
    }

    #[test]
    fn openable_item_yields_its_money_even_with_no_item_drops() {
        // Arrange: a lockbox (entry 5) carrying 10–20 copper and no item-loot rows.
        let store = money_only_container(5, 10, 20);
        let mut rng = rand::rng();

        // Act
        let loot = store.roll_item(
            5,
            &crate::config::DropRates::default(),
            &all_conditions_met,
            &mut rng,
        );

        // Assert
        assert!(loot.items.is_empty(), "no item_loot_template rows");
        assert!(
            (10..=20).contains(&loot.gold),
            "coin rolls within the item's money band, got {}",
            loot.gold
        );
    }

    #[test]
    fn openable_item_without_money_yields_no_coin() {
        // Arrange: a container whose item has no money band.
        let store = money_only_container(5, 0, 0);
        let mut rng = rand::rng();

        // Act
        let loot = store.roll_item(
            5,
            &crate::config::DropRates::default(),
            &all_conditions_met,
            &mut rng,
        );

        // Assert
        assert_eq!(loot.gold, 0, "a zero money band yields no coin");
    }

    #[test]
    fn certain_entries_always_drop() {
        // Arrange
        let store = store_with(LootTemplate {
            entries: vec![plain_entry(21, 100.0)],
            groups: HashMap::new(),
        });
        let mut rng = rand::rng();

        // Act
        let loot = store.roll(
            1,
            0,
            0,
            &crate::config::DropRates::default(),
            &all_conditions_met,
            &mut rng,
        );

        // Assert
        assert_eq!(loot.items.len(), 1, "a 100% entry drops every kill");
        let dropped = loot.items.first().expect("one drop");
        assert_eq!(dropped.item, 21);
        assert_eq!(dropped.display_id, 9);
    }

    #[test]
    fn reference_roll_yields_the_referenced_template() {
        // Arrange: a reference template (id 1) holding a guaranteed insignia-style item.
        let mut store = store_with(LootTemplate {
            entries: Vec::new(),
            groups: HashMap::new(),
        });
        store.reference.insert(
            1,
            LootTemplate {
                entries: vec![plain_entry(21, 100.0)],
                groups: HashMap::new(),
            },
        );
        let mut rng = rand::rng();

        // Act: the battleground insignia path rolls the reference directly.
        let loot = store.roll_reference(
            1,
            &crate::config::DropRates::default(),
            &all_conditions_met,
            &mut rng,
        );

        // Assert: the referenced item lands; an unknown reference id yields nothing.
        assert_eq!(loot.items.len(), 1);
        assert_eq!(loot.items.first().expect("one drop").item, 21);
        let empty = store.roll_reference(
            999,
            &crate::config::DropRates::default(),
            &all_conditions_met,
            &mut rng,
        );
        assert!(empty.items.is_empty());
    }

    #[test]
    fn cyclic_reference_loot_bails_instead_of_overflowing() {
        // Arrange: creature template 1 references reference-template 1, whose only entry references
        // reference-template 1 again — a self-referential `reference_loot_template` cycle. Both
        // entries are base-100% references, so `entry_rolls` always passes but no concrete item is
        // ever produced: `drops` stays empty, the MAX_NR_LOOT_ITEMS cap never trips, and without the
        // depth fuse `process_ref` would recurse until the map-tick stack overflows on the kill.
        let mut store = store_with(LootTemplate {
            entries: vec![ref_entry(1, 100.0)],
            groups: HashMap::new(),
        });
        store.reference.insert(
            1,
            LootTemplate {
                entries: vec![ref_entry(1, 100.0)],
                groups: HashMap::new(),
            },
        );
        let mut rng = rand::rng();

        // Act: reaching the assertion at all is the crash-prevention proof — the fuse bails at
        // MAX_LOOT_REF_DEPTH instead of overflowing.
        let loot = store.roll(
            1,
            0,
            0,
            &crate::config::DropRates::default(),
            &all_conditions_met,
            &mut rng,
        );

        // Assert: a pure reference cycle yields no items and, crucially, terminates.
        assert!(
            loot.items.is_empty(),
            "a cyclic reference produces no item and does not overflow the stack"
        );
    }

    #[test]
    fn quest_entries_are_rolled_in_for_everyone_and_flagged() {
        // A quest drop is now rolled into the loot regardless of looter; the per-viewer quest gate
        // is applied later by `viewer_slot_type`, not at roll time. The slot carries `needs_quest`.
        // Arrange
        let mut entry = plain_entry(21, 100.0);
        entry.needs_quest = true;
        let store = store_with(LootTemplate {
            entries: vec![entry],
            groups: HashMap::new(),
        });
        let mut rng = rand::rng();

        // Act
        let loot = store.roll(
            1,
            0,
            0,
            &crate::config::DropRates::default(),
            &all_conditions_met,
            &mut rng,
        );

        // Assert: present in the loot, flagged as a quest item.
        let dropped = loot.items.first().expect("the quest item is rolled in");
        assert_eq!(dropped.item, 21);
        assert!(dropped.needs_quest, "the slot records its quest status");
    }

    #[test]
    fn viewer_slot_type_gates_quest_and_conditional_items_per_viewer() {
        // A quest item is takeable only by a viewer who needs it; a conditional item only by one who
        // satisfies the condition. Solo loot (`rules = None`) shows anything allowed as takeable.
        let quest = |viewer_needs| ViewerItem {
            is_owner: true,
            under_threshold: false,
            blocked: false,
            released: false,
            needs_quest: true,
            viewer_needs_quest: viewer_needs,
            condition: 0,
            viewer_satisfies_condition: true,
            free_for_all: false,
            viewer_took_ffa: false,
            starts_taken_quest: false,
        };
        assert_eq!(viewer_slot_type(None, quest(true)), Some(slot_type::NORMAL));
        assert_eq!(viewer_slot_type(None, quest(false)), None);

        let conditional = |satisfies| ViewerItem {
            condition: 5,
            viewer_satisfies_condition: satisfies,
            needs_quest: false,
            ..quest(false)
        };
        assert_eq!(
            viewer_slot_type(None, conditional(true)),
            Some(slot_type::NORMAL)
        );
        assert_eq!(viewer_slot_type(None, conditional(false)), None);
    }

    /// The master looter sees an over-threshold CONDITIONAL item he does not satisfy himself, as a
    /// MASTER slot, so he can assign it to an eligible member.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `LootItem::GetSlotTypeForSharedLoot`'s
    /// `isMasterForConditionalOverThreshold` bypass of `IsAllowed` (4fb9b180a).
    #[test]
    fn viewer_slot_type_shows_an_over_threshold_conditional_item_to_the_master_looter() {
        // Arrange
        let master = ObjectGuid::from_raw(2);
        let rules = SharedLootRules {
            method: crate::groups::LootMethod::Master,
            viewer: master,
            current_looter: master,
            master,
            show_all_in_master_loot: false,
        };
        let item = ViewerItem {
            is_owner: true,
            under_threshold: false,
            blocked: false,
            released: false,
            needs_quest: false,
            viewer_needs_quest: false,
            condition: 5,
            viewer_satisfies_condition: false,
            free_for_all: false,
            viewer_took_ffa: false,
            starts_taken_quest: false,
        };

        // Act + Assert
        assert_eq!(
            viewer_slot_type(Some(rules), item),
            Some(slot_type::MASTER),
            "the master looter must see the conditional item to distribute it"
        );
    }

    #[test]
    fn viewer_slot_type_pays_a_free_for_all_item_once_per_viewer() {
        let ffa = |took| ViewerItem {
            is_owner: true,
            under_threshold: false,
            blocked: false,
            released: false,
            needs_quest: false,
            viewer_needs_quest: false,
            condition: 0,
            viewer_satisfies_condition: true,
            free_for_all: true,
            viewer_took_ffa: took,
            starts_taken_quest: false,
        };
        // Takeable until this viewer has taken it, then hidden from them — even under a group method.
        assert_eq!(viewer_slot_type(None, ffa(false)), Some(slot_type::NORMAL));
        assert_eq!(viewer_slot_type(None, ffa(true)), None);
    }

    #[test]
    fn viewer_slot_type_hides_a_quest_starting_drop_from_a_viewer_already_on_the_quest() {
        // upstream: LootItem::AllowedForPlayer's StartQuest block — a drop that starts a quest the
        // viewer has already accepted/completed is invisible to them.
        // Arrange
        let item = ViewerItem {
            is_owner: true,
            under_threshold: false,
            blocked: false,
            released: false,
            needs_quest: false,
            viewer_needs_quest: false,
            condition: 0,
            viewer_satisfies_condition: true,
            free_for_all: false,
            viewer_took_ffa: false,
            starts_taken_quest: true,
        };

        // Act + Assert: hidden solo and under a non-master group method.
        assert_eq!(viewer_slot_type(None, item), None);
        let group_rules = SharedLootRules {
            method: crate::groups::LootMethod::Group,
            viewer: ObjectGuid::from_raw(1),
            current_looter: ObjectGuid::from_raw(1),
            master: ObjectGuid::from_raw(2),
            show_all_in_master_loot: false,
        };
        assert_eq!(viewer_slot_type(Some(group_rules), item), None);
    }

    #[test]
    fn viewer_slot_type_shows_a_quest_starting_drop_to_the_master_looter() {
        // upstream: LootItem::AllowedForPlayer's `player != masterLooter` — the master looter still
        // sees the drop under master loot so they can assign it to an eligible member.
        // Arrange
        let item = ViewerItem {
            is_owner: true,
            under_threshold: true,
            blocked: false,
            released: false,
            needs_quest: false,
            viewer_needs_quest: false,
            condition: 0,
            viewer_satisfies_condition: true,
            free_for_all: false,
            viewer_took_ffa: false,
            starts_taken_quest: true,
        };
        let master = ObjectGuid::from_raw(2);
        let rules = |viewer| SharedLootRules {
            method: crate::groups::LootMethod::Master,
            viewer,
            current_looter: master,
            master,
            show_all_in_master_loot: false,
        };

        // Act + Assert: visible to the master looter, hidden from everyone else.
        assert_eq!(
            viewer_slot_type(Some(rules(master)), item),
            Some(slot_type::NORMAL)
        );
        assert_eq!(
            viewer_slot_type(Some(rules(ObjectGuid::from_raw(3))), item),
            None
        );
    }

    #[test]
    fn start_quest_hides_drop_honors_the_ignore_flag_and_quest_status() {
        // upstream: LootMgr.cpp's `!(ExtraFlags & ITEM_EXTRA_IGNORE_QUEST_STATUS) &&
        // GetQuestStatus(StartQuest) != QUEST_STATUS_NONE` conjunction.
        // A non-starter never hides; a starter hides only from a viewer on/past the quest.
        assert!(!start_quest_hides_drop(0, 0, true));
        assert!(!start_quest_hides_drop(373, 0, false));
        assert!(start_quest_hides_drop(373, 0, true));
        // The ignore-quest-status extra flag lets it drop regardless.
        assert!(!start_quest_hides_drop(
            373,
            ITEM_EXTRA_IGNORE_QUEST_STATUS,
            true
        ));
    }

    #[test]
    fn disenchant_rolls_the_keyed_template() {
        // Arrange: a disenchant template keyed by DisenchantID 7 yielding a guaranteed shard.
        let store = LootStore {
            disenchant: HashMap::from([(
                7,
                LootTemplate {
                    entries: vec![plain_entry(10978, 100.0)],
                    groups: HashMap::new(),
                },
            )]),
            ..LootStore::default()
        };
        let mut rng = rand::rng();

        // Act
        let loot = store.roll_disenchant(
            7,
            &crate::config::DropRates::default(),
            &all_conditions_met,
            &mut rng,
        );

        // Assert
        assert_eq!(loot.gold, 0, "disenchant yields no coin");
        assert_eq!(
            loot.items.iter().map(|slot| slot.item).collect::<Vec<_>>(),
            vec![10978],
            "the guaranteed shard rolls from the keyed template"
        );
    }

    #[test]
    fn disenchant_of_an_unknown_id_is_empty() {
        // Arrange: a store with no matching disenchant template.
        let store = LootStore::default();
        let mut rng = rand::rng();

        // Act
        let loot = store.roll_disenchant(
            999,
            &crate::config::DropRates::default(),
            &all_conditions_met,
            &mut rng,
        );

        // Assert
        assert!(
            loot.items.is_empty(),
            "an unknown DisenchantID yields nothing"
        );
    }

    #[test]
    fn a_group_drops_exactly_one_item() {
        // Arrange: two equal-chanced entries in one group.
        let mut a = plain_entry(21, 0.0);
        a.group = 1;
        let mut b = plain_entry(22, 0.0);
        b.group = 1;
        let store = store_with(LootTemplate {
            entries: Vec::new(),
            groups: HashMap::from([(
                1,
                LootGroup {
                    explicit: Vec::new(),
                    equal: vec![a, b],
                },
            )]),
        });
        let mut rng = rand::rng();

        // Act / Assert
        for _ in 0..50 {
            let loot = store.roll(
                1,
                0,
                0,
                &crate::config::DropRates::default(),
                &all_conditions_met,
                &mut rng,
            );
            assert_eq!(loot.items.len(), 1, "groups pay out exactly one entry");
        }
    }

    #[test]
    fn an_unlooted_equal_chanced_entry_always_drops() {
        // A lone equal-chanced entry that is not already in the loot is always selected.
        let group = LootGroup {
            explicit: Vec::new(),
            equal: vec![plain_entry(21, 0.0)],
        };
        let mut rng = rand::rng();
        let always = (0..50).all(|_| {
            roll_group(&group, &|_| false, &all_conditions_met, &mut rng).map(|e| e.item)
                == Some(21)
        });
        assert!(always, "an un-looted equal entry is selected every time");
    }

    #[test]
    fn an_already_looted_equal_chanced_entry_is_sometimes_rerolled_away() {
        // The only equal-chanced entry is already in the loot: the 50% reroll leaves the group empty
        // some of the time and keeps it the rest.
        let group = LootGroup {
            explicit: Vec::new(),
            equal: vec![plain_entry(21, 0.0)],
        };
        let mut rng = rand::rng();
        let kept = (0..200)
            .filter(|_| roll_group(&group, &|_| true, &all_conditions_met, &mut rng).is_some())
            .count();
        assert!(
            (1..200).contains(&kept),
            "the already-looted reroll both keeps and skips, got {kept}/200"
        );
    }

    #[test]
    fn group_quest_and_conditional_entries_are_rolled_in_and_flagged() {
        // A grouped quest entry is rolled into the loot for everyone, carrying its status onto the
        // slot; per-viewer visibility is the job of `viewer_slot_type`. A grouped conditional entry
        // is rolled in too *when the owners satisfy it*, and likewise records its condition id.
        let rates = crate::config::DropRates::default();
        let mut rng = rand::rng();

        let mut quest = plain_entry(21, 0.0);
        quest.group = 1;
        quest.needs_quest = true;
        let quest_store = store_with(LootTemplate {
            entries: Vec::new(),
            groups: HashMap::from([(
                1,
                LootGroup {
                    explicit: Vec::new(),
                    equal: vec![quest],
                },
            )]),
        });
        let rolled = quest_store.roll(1, 0, 0, &rates, &all_conditions_met, &mut rng);
        let slot = rolled
            .items
            .first()
            .expect("the grouped quest item is rolled in");
        assert_eq!(slot.item, 21);
        assert!(slot.needs_quest, "the slot records its quest status");

        let mut cond = plain_entry(22, 0.0);
        cond.group = 1;
        cond.condition = 5;
        let cond_store = store_with(LootTemplate {
            entries: Vec::new(),
            groups: HashMap::from([(
                1,
                LootGroup {
                    explicit: Vec::new(),
                    equal: vec![cond],
                },
            )]),
        });
        let rolled = cond_store.roll(1, 0, 0, &rates, &all_conditions_met, &mut rng);
        let slot = rolled
            .items
            .first()
            .expect("the grouped conditional item is rolled in");
        assert_eq!(slot.condition, 5, "the slot records its condition id");
    }

    /// A mixed group — one condition-locked entry, one plain — still awards its full item count
    /// when nobody satisfies the condition. Both entries are equal-chanced, so the locked one is
    /// the shuffle's first pick roughly half the time; gating it at *view* time instead of at the
    /// roll would let it win the group's single slot and then hide it from every viewer, and the
    /// corpse would silently drop one item fewer on those kills.
    ///
    /// upstream: `LootTemplate::LootGroup::Roll` — "In equal chance -> This item cannot be added!".
    #[test]
    fn a_mixed_group_still_awards_its_slot_when_the_condition_is_unmet() {
        // Arrange: group 1 = {locked item 22 (condition 5), plain item 21}.
        let mut locked = plain_entry(22, 0.0);
        locked.group = 1;
        locked.condition = 5;
        let mut plain = plain_entry(21, 0.0);
        plain.group = 1;
        let store = store_with(LootTemplate {
            entries: Vec::new(),
            groups: HashMap::from([(
                1,
                LootGroup {
                    explicit: Vec::new(),
                    equal: vec![locked, plain],
                },
            )]),
        });
        let rates = crate::config::DropRates::default();
        let mut rng = rand::rng();

        // Act / Assert: nobody satisfies condition 5, so every roll must still pay out — and must
        // pay out the *plain* item, never the locked one.
        for _ in 0..200 {
            let rolled = store.roll(1, 0, 0, &rates, &|_| false, &mut rng);
            assert_eq!(
                rolled.items.len(),
                1,
                "the group awards its slot even though one candidate is condition-locked"
            );
            assert_eq!(
                rolled.items.first().expect("one drop").item,
                21,
                "the condition-locked entry must never be the one awarded"
            );
        }
    }

    /// The explicitly-chanced arm gates the same way, and — this is the part a view-time gate
    /// cannot reproduce — a skipped entry does **not** consume any of the group's shared roll.
    /// Here the locked entry claims 99% of the group, so if its chance were still subtracted the
    /// plain 1% entry would almost never win; upstream skips it outright, so the 1% entry takes the
    /// slot every time the roll lands under it.
    ///
    /// upstream: `LootTemplate::LootGroup::Roll` — the `continue` sits ahead of `chance -= …`.
    #[test]
    fn an_unmet_condition_does_not_consume_the_explicit_group_roll() {
        // Arrange: group 1 = {locked item 22 at 99%, plain item 21 at 1%}.
        let mut locked = plain_entry(22, 99.0);
        locked.group = 1;
        locked.condition = 5;
        let mut plain = plain_entry(21, 1.0);
        plain.group = 1;
        let group = LootGroup {
            explicit: vec![locked, plain],
            equal: Vec::new(),
        };
        let mut rng = rand::rng();

        // Act: 400 rolls with the condition unmet.
        let winners: Vec<u32> = (0..400)
            .filter_map(|_| roll_group(&group, &|_| false, &|_| false, &mut rng))
            .map(|entry| entry.item)
            .collect();

        // Assert: item 22 never wins, and item 21 wins only against its own 1% — about 4 of 400.
        // Were the condition checked *after* `chance -= lsi->chance`, the locked entry's 99% would
        // be consumed first on the ~50% of shuffles that put it in front, and item 21 would win on
        // roughly half of all draws. Anything under 40 rules that out with room to spare.
        assert!(
            !winners.contains(&22),
            "a condition-locked entry never wins the roll"
        );
        let won = winners.len();
        assert!(
            won < 40,
            "a skipped entry must not spend the group's shared roll; item 21 won {won}/400"
        );
    }

    /// The random-suffix roll is against a fixed `[0, 100)`, not the group's own total. 544 of the
    /// 772 shipped `item_enchantment_template` groups sum to more than 100 (up to 131.01), and in
    /// those groups every candidate past the point where the running sum reaches 100 is unreachable
    /// — that is the retail distribution. Normalising the roll to the group total (rolling
    /// `0..sum`) would hand those tails a share they never have upstream.
    ///
    /// upstream: `GetItemEnchantMod` — `double dRoll = rand_chance();`
    #[test]
    fn a_random_property_group_summing_past_100_can_never_reach_its_tail() {
        // Arrange: three candidates summing to 130 — the tail (id 3) sits entirely above 100.
        let rows = [(1_u32, 60.0_f32), (2, 40.0), (3, 30.0)];
        let mut rng = rand::rng();

        // Act / Assert: the running sum passes the roll at 60 or at 100, never later.
        for _ in 0..2000 {
            let picked = pick_random_property(&rows, &mut rng);
            assert_ne!(
                picked, 3,
                "the tail of an over-100 group is unreachable upstream"
            );
            assert!(picked == 1 || picked == 2, "one of the reachable two");
        }
    }

    /// A group summing *below* 100 falls out of the first pass whenever the roll lands in the gap,
    /// and upstream then re-rolls it as `irand(0, floor(sum * 100) + 1) / 100` — C integer division,
    /// so a whole number of percent — and walks the list again. Without that second pass a
    /// sub-100 group would return `0` (no suffix) for the whole gap.
    ///
    /// upstream: `GetItemEnchantMod` — "we could get here only if sum of all enchantment chances is
    /// lower than 100%".
    #[test]
    fn a_random_property_group_summing_under_100_falls_through_to_the_second_pass() {
        // Arrange: one candidate at 20% — the first pass misses it on 80% of draws.
        let rows = [(7_u32, 20.0_f32)];
        let mut rng = rand::rng();

        // Act: 2000 draws.
        let picked = (0..2000)
            .map(|_| pick_random_property(&rows, &mut rng))
            .collect::<Vec<_>>();

        // Assert: the second pass rescues nearly all of the 80% the first pass missed — it rolls a
        // whole percent in 0..=20 and 20.0 beats every value below 20, so only a second-pass 20
        // yields nothing. A first-pass-only implementation would return 0 about 80% of the time.
        let misses = picked.iter().filter(|&&id| id == 0).count();
        assert!(
            misses < 400,
            "the second pass must rescue the sub-100 gap; {misses}/2000 came back empty"
        );
        assert!(picked.contains(&7), "the sole candidate is reachable");
    }

    /// An empty group (`randomproperty = 0`, or a group with no surviving rows) yields no suffix.
    #[test]
    fn an_empty_random_property_group_yields_nothing() {
        assert_eq!(pick_random_property(&[], &mut rand::rng()), 0);
    }

    /// A container item's loot window comes back from `item_loot` with the same slots, counts and
    /// coin it had — and, crucially, *without* being re-rolled: a lockbox opened before a logout
    /// holds exactly what it held, not a fresh draw.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::LoadLootFromDB`.
    #[test]
    fn a_persisted_container_window_is_restored_rather_than_re_rolled() {
        // Arrange: an empty store (the restore reads nothing from the templates but display info),
        // and a saved two-slot window with coin.
        let store = LootStore::default();
        let owner = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let saved = PersistedItemLoot {
            item_guid: ObjectGuid::from_high_counter(HighGuid::Item, 99),
            gold: 4321,
            drops: vec![(21, 3, 0), (22, 1, 0)],
        };

        // Act
        let restored = store.restore_item_loot(&saved, owner);

        // Assert: coin, ownership, and both stacks land in their persisted order under slots 0 and 1.
        assert_eq!(restored.gold, 4321, "the money row comes back as coin");
        assert_eq!(
            restored.owner,
            Some(owner),
            "the opener still owns the window"
        );
        assert_eq!(
            restored
                .items
                .iter()
                .map(|slot| (slot.slot, slot.item, slot.count, slot.looted))
                .collect::<Vec<_>>(),
            vec![(0, 21, 3, false), (1, 22, 1, false)],
            "the window is rebuilt slot-for-slot from the persisted rows"
        );
    }

    #[test]
    fn gold_rolls_between_the_template_bounds() {
        // Arrange
        let mut rng = rand::rng();

        // Act / Assert
        for _ in 0..100 {
            let gold = roll_gold(10, 20, 1.0, &mut rng);
            assert!((10..=20).contains(&gold), "gold {gold} outside 10..=20");
        }
        assert_eq!(
            roll_gold(7, 7, 1.0, &mut rng),
            7,
            "equal bounds pay the maximum"
        );
        assert_eq!(
            roll_gold(5, 0, 1.0, &mut rng),
            0,
            "no maximum means no gold"
        );
        // The money rate scales and truncates: 20 copper at 1.5× → 30.
        assert_eq!(
            roll_gold(20, 20, 1.5, &mut rng),
            30,
            "money rate scales the payout"
        );
    }

    #[test]
    fn the_response_body_matches_the_reference_wire() {
        // Arrange
        let corpse = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7, 2);
        let loot = Loot {
            gold: 35,
            items: vec![LootSlot {
                slot: 0,
                item: 21,
                count: 2,
                display_id: 9,
                quality: 1,
                needs_quest: false,
                condition: 0,
                free_for_all: false,
                looted: false,
                random_property_id: 0,
                current_looter_pass: false,
            }],
            owner: None,
            fake: false,
        };

        // Act
        let (_, body) = loot.response(corpse, client_loot::CORPSE);

        // Assert: guid + type 1 + gold + count, then the 22-byte item record.
        let mut expected = corpse.raw().to_le_bytes().to_vec();
        expected.push(1);
        expected.extend_from_slice(&35u32.to_le_bytes());
        expected.push(1);
        expected.push(0);
        expected.extend_from_slice(&21u32.to_le_bytes());
        expected.extend_from_slice(&2u32.to_le_bytes());
        expected.extend_from_slice(&9u32.to_le_bytes());
        expected.extend_from_slice(&[0; 8]);
        expected.push(0);
        assert_eq!(body, expected);
    }

    #[test]
    fn looted_slots_leave_the_window() {
        // Arrange
        let corpse = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7, 2);
        let loot = Loot {
            gold: 0,
            items: vec![LootSlot {
                slot: 0,
                item: 21,
                count: 1,
                display_id: 9,
                quality: 1,
                needs_quest: false,
                condition: 0,
                free_for_all: false,
                looted: true,
                random_property_id: 0,
                current_looter_pass: false,
            }],
            owner: None,
            fake: false,
        };

        // Act
        let (_, body) = loot.response(corpse, client_loot::CORPSE);

        // Assert: item count byte is zero and nothing follows.
        assert_eq!(body.get(13), Some(&0), "looted items are not re-offered");
        assert_eq!(body.len(), 14);
    }

    fn rules(method: crate::groups::LootMethod, viewer: u64, current: u64) -> SharedLootRules {
        SharedLootRules {
            show_all_in_master_loot: false,
            method,
            viewer: ObjectGuid::from_raw(viewer),
            current_looter: ObjectGuid::from_raw(current),
            master: ObjectGuid::from_raw(99),
        }
    }

    fn item(under_threshold: bool, blocked: bool, released: bool) -> SharedLootItem {
        SharedLootItem {
            is_owner: true,
            under_threshold,
            blocked,
            released,
        }
    }

    /// Clearing Need under need-before-greed clears exactly one bit. The 29-byte layout the mask
    /// rides in is pinned by `wire::server::loot`'s own golden test, not re-asserted here.
    #[test]
    fn dropping_need_from_the_vote_mask_clears_only_that_bit() {
        // Arrange / Act
        let mask = roll_vote_mask::ALL & !roll_vote_mask::NEED;

        // Assert
        assert_eq!(mask, 0x0D);
        assert_eq!(mask & roll_vote_mask::NEED, 0, "Need is gone");
        assert_eq!(mask & roll_vote_mask::PASS, roll_vote_mask::PASS);
        assert_eq!(mask & roll_vote_mask::GREED, roll_vote_mask::GREED);
        assert_eq!(
            mask & roll_vote_mask::DISENCHANT,
            roll_vote_mask::DISENCHANT
        );
    }

    #[test]
    fn a_non_owner_sees_nothing() {
        use crate::groups::LootMethod;
        let mut it = item(true, false, false);
        it.is_owner = false;
        assert_eq!(
            shared_slot_type(rules(LootMethod::FreeForAll, 1, 1), it),
            None
        );
    }

    #[test]
    fn free_for_all_is_takeable_by_every_owner() {
        use crate::groups::LootMethod;
        // Viewer 2 is not the current looter, yet FFA still lets them take it.
        assert_eq!(
            shared_slot_type(
                rules(LootMethod::FreeForAll, 2, 1),
                item(false, false, false)
            ),
            Some(slot_type::NORMAL)
        );
    }

    #[test]
    fn round_robin_only_lets_the_current_looter_take_until_released() {
        use crate::groups::LootMethod;
        // Not your turn → hidden.
        assert_eq!(
            shared_slot_type(
                rules(LootMethod::RoundRobin, 2, 1),
                item(true, false, false)
            ),
            None
        );
        // Your turn → takeable.
        assert_eq!(
            shared_slot_type(
                rules(LootMethod::RoundRobin, 1, 1),
                item(true, false, false)
            ),
            Some(slot_type::NORMAL)
        );
        // Released → anyone takes it.
        assert_eq!(
            shared_slot_type(rules(LootMethod::RoundRobin, 2, 1), item(true, false, true)),
            Some(slot_type::NORMAL)
        );
    }

    #[test]
    fn group_loot_shows_a_rolling_item_as_view_only() {
        use crate::groups::LootMethod;
        // Over-threshold item with a roll in progress → view only, even for the current looter.
        assert_eq!(
            shared_slot_type(rules(LootMethod::Group, 1, 1), item(false, true, false)),
            Some(slot_type::VIEW)
        );
        // Under-threshold item is round-robin, not rolled.
        assert_eq!(
            shared_slot_type(rules(LootMethod::Group, 2, 1), item(true, false, false)),
            None
        );
    }

    #[test]
    fn master_loot_marks_over_threshold_items_for_the_master_only() {
        use crate::groups::LootMethod;
        let master = 99;
        // The master sees the assignable slot.
        assert_eq!(
            shared_slot_type(
                rules(LootMethod::Master, master, 1),
                item(false, false, false)
            ),
            Some(slot_type::MASTER)
        );
        // A non-master owner sees nothing for an over-threshold item.
        assert_eq!(
            shared_slot_type(rules(LootMethod::Master, 2, 1), item(false, false, false)),
            None
        );
        // Under-threshold items still go round-robin to the current looter.
        assert_eq!(
            shared_slot_type(rules(LootMethod::Master, 1, 1), item(true, false, false)),
            Some(slot_type::NORMAL)
        );
    }

    /// A conditional `mail_loot_template` row is judged against the **receiver**, and against
    /// nobody else.
    ///
    /// Upstream builds the window as `Loot mailLoot(receiver, m_mailTemplateId, LOOT_MAIL)`, so the
    /// owner set holds exactly the addressee and `LootTemplate::PlayerOrGroupFulfilsCondition` asks
    /// them. This port used to hand `roll_mail` no receiver at all and admit every conditional entry
    /// unconditionally — inert against shipped data (all 75 rows carry `condition_id = 0`) but wrong
    /// the moment a realm adds one, and wrong in the direction that hands out a reward the addressee
    /// was never eligible for.
    ///
    /// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::prepareItems` →
    /// classic/src/game/Loot/LootMgr.cpp `Loot::FillLoot` /
    /// `LootTemplate::PlayerOrGroupFulfilsCondition` (:2726)
    #[test]
    fn a_conditional_mail_entry_is_judged_against_the_receiver() {
        use std::cell::RefCell;

        const TEMPLATE: u32 = 84;
        const CONDITIONAL_ITEM: u32 = 21_746;
        const PLAIN_ITEM: u32 = 21_747;
        const CONDITION: u32 = 4_242;

        // Arrange: one conditional row beside one unconditional one, so a gate that refuses is
        // visibly different from a store that rolled nothing at all.
        let mut store = LootStore::with_named_items([
            (CONDITIONAL_ITEM, "Conditional Reward"),
            (PLAIN_ITEM, "Plain Reward"),
        ]);
        store.push_conditional_mail_drop(TEMPLATE, CONDITIONAL_ITEM, 1, CONDITION);
        store.push_mail_drop(TEMPLATE, PLAIN_ITEM, 1);

        // Act: the receiver does not satisfy the condition. The gate records what it was asked, so
        // the test also pins that the ROW's condition id reaches it rather than some other number.
        let asked: RefCell<Vec<u32>> = RefCell::new(Vec::new());
        let refused = store.roll_mail(
            TEMPLATE,
            &|condition| {
                asked.borrow_mut().push(condition);
                false
            },
            &mut rand::rng(),
        );

        // Assert: the conditional reward is withheld, the unconditional one still lands.
        let refused_items: Vec<u32> = refused.items.iter().map(|slot| slot.item).collect();
        assert_eq!(
            asked.into_inner(),
            vec![CONDITION],
            "only the conditional row is put to the gate, with its own condition id"
        );
        assert!(
            !refused_items.contains(&CONDITIONAL_ITEM),
            "an ineligible receiver must not be handed the conditional reward"
        );
        assert!(
            refused_items.contains(&PLAIN_ITEM),
            "the unconditional row is unaffected"
        );

        // Act: the same mail to a receiver who does satisfy it.
        let admitted = store.roll_mail(TEMPLATE, &|_| true, &mut rand::rng());

        // Assert
        let admitted_items: Vec<u32> = admitted.items.iter().map(|slot| slot.item).collect();
        assert!(
            admitted_items.contains(&CONDITIONAL_ITEM),
            "an eligible receiver gets it"
        );
    }

    /// [`load_mail_templates`] is a runtime `sqlx::query`, not the checked macro the other eight
    /// loot tables use (a new macro query would have to be baked into the frozen `.sqlx` cache), so
    /// nothing offline proves that `mail_loot_template` has these seven columns or that
    /// `chanceorquestchance` is a `real` and `groupid`/`maxcount` are `smallint`. A wrong decode
    /// makes the whole table load fail — and every quest reward mail arrive empty, which is the
    /// exact bug this loader fixes.
    ///
    /// This runs the real statement against the real schema and asserts the table actually
    /// populated: 75 live rows across 75 template ids, one item each.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_mail_loot_template_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act: the production loader, on the real table. The load-time validity gate drops a row
        // naming an item outside `item_template`, so it gets the real entry set.
        let templates = load_mail_templates(&pool, &live_item_ids(&pool).await?).await?;

        // Assert: it decoded, and it decoded into something — an empty map would mean every
        // template mail silently reverts to the pre-fix "arrives with nothing" behaviour.
        let expected: i64 =
            sqlx::query_scalar("SELECT COUNT(DISTINCT entry) FROM vanilla.mail_loot_template")
                .fetch_one(&pool)
                .await?;
        assert!(expected > 0, "the live table must not be empty");
        assert_eq!(
            i64::try_from(templates.len()).unwrap_or(-1),
            expected,
            "every mail template id must survive the load"
        );
        // Every live row is a guaranteed, ungrouped, unconditional single item, so each template
        // rolls exactly one attachment for everybody.
        for (id, template) in &templates {
            assert!(
                template.groups.is_empty(),
                "mail template {id} has grouped rows the live data does not"
            );
            for entry in &template.entries {
                assert!(entry.item != 0, "mail template {id} rolls a real item");
            }
        }
        Ok(())
    }

    /// Every `item_template` entry — all [`is_valid_item_template`] reads of the item store.
    async fn live_item_ids(pool: &PgPool) -> Result<HashSet<u32>, sqlx::Error> {
        let rows: Vec<(i32,)> = sqlx::query_as("SELECT entry FROM vanilla.item_template")
            .fetch_all(pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(entry,)| entry.unsigned_abs())
            .collect())
    }

    /// One raw row, valid unless a field is overridden.
    fn row(mincountorref: i32) -> LootRow {
        LootRow {
            entry: 100,
            item: ITEM,
            chanceorquestchance: 50.0,
            groupid: 0,
            mincountorref,
            maxcount: 1,
            condition_id: 0,
        }
    }

    /// The item every gate test names, and the only one the store knows about.
    const ITEM: i32 = 4444;

    /// Rows this gate accepts, folded into templates.
    fn admitted(rows: Vec<LootRow>) -> HashMap<u32, LootTemplate> {
        group_rows(
            rows,
            LootTable::Creature.names(),
            &HashSet::from([ITEM.unsigned_abs()]),
        )
    }

    /// How many rows survived, across the ungrouped entries and both halves of every group.
    fn admitted_rows(templates: &HashMap<u32, LootTemplate>) -> usize {
        templates
            .values()
            .map(|template| {
                template.entries.len()
                    + template
                        .groups
                        .values()
                        .map(|group| group.explicit.len() + group.equal.len())
                        .sum::<usize>()
            })
            .sum()
    }

    /// The positive control for [`the_load_time_gate_drops_every_kind_of_bad_loot_row`]: without
    /// it, a gate that rejected *everything* would pass every rejection case below.
    ///
    /// upstream: `LootStore::IsValidItemTemplate` returning `true`.
    #[test]
    fn a_well_formed_loot_row_survives_the_load_time_gate() {
        assert_eq!(admitted_rows(&admitted(vec![row(1)])), 1);
        // A quest drop (negative chance) and a reference (negative mincountOrRef) too.
        let quest = LootRow {
            chanceorquestchance: -50.0,
            ..row(1)
        };
        let reference = row(-70);
        assert_eq!(admitted_rows(&admitted(vec![quest, reference])), 2);
        // A zero-chance row is legal inside a group — that is what "equal-chanced" means.
        let equal = LootRow {
            chanceorquestchance: 0.0,
            groupid: 3,
            ..row(1)
        };
        assert_eq!(admitted_rows(&admitted(vec![equal])), 1);
    }

    /// Every arm of the load-time gate **drops the row**, which is the reason the runtime
    /// [`MAX_LOOT_REF_DEPTH`] fuse cannot stand in for this family: the fuse changes what happens
    /// to a bad row, this changes whether the row is there at all.
    ///
    /// upstream: `LootStore::IsValidItemTemplate` (:310) plus the `maxcount` gate that opens
    /// `LootStore::LoadLootTable` (:152).
    #[test]
    fn the_load_time_gate_drops_every_kind_of_bad_loot_row() {
        let rejected = [
            (
                "maxcount over the uint8 the client packs it into",
                LootRow {
                    maxcount: 256,
                    ..row(1)
                },
            ),
            (
                "group id outside the 7-bit field",
                LootRow {
                    groupid: 128,
                    ..row(1)
                },
            ),
            ("mincountOrRef of zero", row(0)),
            (
                "an item entry with no item_template row",
                LootRow {
                    item: ITEM + 1,
                    ..row(1)
                },
            ),
            (
                "zero chance outside a group",
                LootRow {
                    chanceorquestchance: 0.0,
                    ..row(1)
                },
            ),
            (
                "a chance too low to ever roll",
                LootRow {
                    chanceorquestchance: 0.000_000_1,
                    ..row(1)
                },
            ),
            (
                "a max count below the min count",
                LootRow {
                    mincountorref: 5,
                    maxcount: 2,
                    ..row(1)
                },
            ),
            (
                "a negative chance on a reference",
                LootRow {
                    chanceorquestchance: -50.0,
                    ..row(-70)
                },
            ),
            (
                "a zero chance on an ungrouped reference",
                LootRow {
                    chanceorquestchance: 0.0,
                    ..row(-70)
                },
            ),
        ];
        for (why, bad) in rejected {
            assert_eq!(
                admitted_rows(&admitted(vec![bad])),
                0,
                "a loot row with {why} must never reach the store"
            );
        }
    }

    /// A store holding exactly the given reference templates, each a single row pointing at
    /// `targets` (a negative `min_count_or_ref`) or, for a positive value, dropping [`ITEM`].
    fn store_with_references(templates: &[(u32, i32)]) -> LootStore {
        let mut store = LootStore::default();
        for &(id, min_count_or_ref) in templates {
            store
                .reference
                .entry(id)
                .or_default()
                .entries
                .push(LootEntry {
                    item: ITEM.unsigned_abs(),
                    chance: 100.0,
                    group: 0,
                    min_count_or_ref,
                    max_count: 1,
                    needs_quest: false,
                    condition: 0,
                });
        }
        store
    }

    /// How many rows reference template `id` still holds.
    fn reference_rows(store: &LootStore, id: u32) -> usize {
        store.reference.get(&id).map_or(0, |template| {
            template.entries.len()
                + template
                    .groups
                    .values()
                    .map(|group| group.explicit.len() + group.equal.len())
                    .sum::<usize>()
        })
    }

    /// A reference that points at itself is **removed from the store**, which is upstream's cycle
    /// prevention and the thing no runtime fuse can do: with the row gone the chain simply ends,
    /// instead of being re-walked ten deep on every roll of every template that reaches it.
    ///
    /// upstream: `IsValidReference` (:73) — the `lsi.mincountOrRef = 0` arm.
    #[test]
    fn a_self_referential_reference_row_is_removed_from_the_store() {
        let mut store = store_with_references(&[(70, -70)]);
        assert_eq!(reference_rows(&store, 70), 1);

        store.check_reference_templates(&BTreeSet::new());

        assert_eq!(
            reference_rows(&store, 70),
            0,
            "the row closing the loop must be gone, not merely fused at roll time"
        );
    }

    /// A two-step loop is broken at the row that closes it, and only there — the other leg of the
    /// cycle survives, so a reference chain is never truncated further than the defect requires.
    ///
    /// upstream: `IsValidReference` (:73) walking `prevRefs`.
    #[test]
    fn a_two_step_reference_loop_is_broken_at_the_row_that_closes_it() {
        let mut store = store_with_references(&[(70, -71), (71, -70)]);

        store.check_reference_templates(&BTreeSet::new());

        let broken = reference_rows(&store, 70) + reference_rows(&store, 71);
        assert_eq!(broken, 1, "exactly one leg of the loop must be removed");
    }

    /// A reference that no loot row reaches, and no template loops through, is left alone: the
    /// pass reports it, it does not prune it.
    #[test]
    fn an_unreferenced_reference_template_is_reported_but_kept() {
        let mut store = store_with_references(&[(70, 1)]);

        store.check_reference_templates(&BTreeSet::new());

        assert_eq!(
            reference_rows(&store, 70),
            1,
            "an unused reference is a report, never a removal"
        );
    }

    /// The battleground insignia reference is claimed by `battleground_template`, not by any loot
    /// row, and [`LootStore::exists_ref_loot_template`] is how the battleground loader checks it.
    /// This is the whole reason upstream splits `CheckLootTemplates_Reference` out of
    /// `LoadLootTables` and runs it after the battleground manager.
    ///
    /// upstream: `LootMgr::ExistsRefLootTemplate` (:3342) ← `BattleGroundMgr.cpp:512`.
    #[test]
    fn the_reference_a_battleground_claims_is_visible_to_the_battleground_loader() {
        let store = store_with_references(&[(1, 1)]);

        assert!(store.exists_ref_loot_template(1));
        assert!(!store.exists_ref_loot_template(2));
    }

    /// The unused/missing split every `LoadLootTemplates_X` sweep shares: an id the owning table
    /// names but the loot store lacks is "missing", an id the loot store holds that nothing names
    /// is "unused", a `0` id is neither, and `always_used` silences the ids upstream erases by
    /// hand (Alterac Valley's player loot, the fishing-junk table).
    ///
    /// upstream: `LoadLootTemplates_Creature` (:2771) and siblings.
    #[test]
    fn the_loot_id_sweep_splits_missing_ids_from_unused_ones() {
        let (missing, unused) = partition_ids([0, 10, 11, 12], [0, 10, 99], &[]);

        assert_eq!(missing, BTreeSet::from([99]));
        assert_eq!(unused, BTreeSet::from([0, 11, 12]));

        // `always_used` takes an id out of the unused half without making it a use.
        let (missing, unused) = partition_ids([0, 10], [10], &[0]);
        assert!(missing.is_empty());
        assert!(unused.is_empty());
    }

    /// The three loot-id sweep statements are runtime `sqlx::query`s (the `.sqlx` cache is frozen),
    /// so nothing offline proves their columns. `reference_loot_template_names.entry` is a
    /// **`bigint`** where every other loot id is an `integer` — decoding it as `i32` fails only at
    /// runtime, and only on the machine that has the data.
    ///
    /// It also pins the claim this whole change rests on: the load-time validity gate drops **zero**
    /// rows from the live content. A gate that quietly ate rows would change what every creature in
    /// the world drops, so the assertion is per table and by exact row count.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_loot_id_sweep_queries_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let store = LootStore::load(&pool).await?;

        // Literal statements, not one interpolated per table: `sqlx::query_scalar` refuses a
        // `String` (`SqlSafeStr`), and spelling them out keeps the table names greppable.
        for (table, count_rows, loaded) in [
            (
                "creature_loot_template",
                "SELECT COUNT(*) FROM vanilla.creature_loot_template",
                &store.creature,
            ),
            (
                "gameobject_loot_template",
                "SELECT COUNT(*) FROM vanilla.gameobject_loot_template",
                &store.gameobject,
            ),
            (
                "reference_loot_template",
                "SELECT COUNT(*) FROM vanilla.reference_loot_template",
                &store.reference,
            ),
            (
                "pickpocketing_loot_template",
                "SELECT COUNT(*) FROM vanilla.pickpocketing_loot_template",
                &store.pickpocketing,
            ),
            (
                "skinning_loot_template",
                "SELECT COUNT(*) FROM vanilla.skinning_loot_template",
                &store.skinning,
            ),
            (
                "disenchant_loot_template",
                "SELECT COUNT(*) FROM vanilla.disenchant_loot_template",
                &store.disenchant,
            ),
            (
                "fishing_loot_template",
                "SELECT COUNT(*) FROM vanilla.fishing_loot_template",
                &store.fishing,
            ),
            (
                "item_loot_template",
                "SELECT COUNT(*) FROM vanilla.item_loot_template",
                &store.item_containers,
            ),
            (
                "mail_loot_template",
                "SELECT COUNT(*) FROM vanilla.mail_loot_template",
                &store.mail,
            ),
        ] {
            let rows: i64 = sqlx::query_scalar(count_rows).fetch_one(&pool).await?;
            assert_eq!(
                i64::try_from(admitted_rows(loaded)).unwrap_or(-1),
                rows,
                "the load-time gate dropped rows from {table}; live loot would change"
            );
        }

        // Act: the three sweep statements, against the real schema. The DBC-side id sets are empty
        // here (this test has no data root); they only decide what the *log* says, never what is
        // stored, so an empty set cannot hide a decode failure.
        store
            .report_unused_loot_ids(&pool, &BTreeSet::new(), &BTreeSet::new())
            .await?;
        Ok(())
    }
}
