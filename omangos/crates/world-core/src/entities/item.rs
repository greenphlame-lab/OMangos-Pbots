//! Item value-types + pure item logic, extracted from [`super`](super) (the `entities.rs` monolith
//! split).
//!
//! The in-memory item model — `OwnedItem` and its impls, the `ItemTemplate`/`ItemInstanceData` DB
//! shapes, `GearBonus`/`ActionButton`/`SkillRank`/`TempEnchant`, and the pure builders
//! (`build_owned_item`, `fold_item_stats`, `make_new_item`). No `MapState`/DB coupling beyond the
//! shared row helpers. Byte-identical: the items move verbatim from `entities.rs`.

use shared::{HighGuid, ObjectGuid};

use super::Stats;

/// The bonus an item (or its enchant) grants beyond the wire's visible-item glow: the five primary
/// attributes plus the flat max-health / max-mana / armor adds that have no primary-attribute slot.
/// upstream: the `ITEM_MOD_*` arms of `Player::_ApplyItemBonuses` + `ApplyEnchantment` — including
/// `ITEM_MOD_HEALTH`/`ITEM_MOD_MANA` (flat vital pools) and the arg-0 resistance enchant (armor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GearBonus {
    /// The five primary attributes.
    pub stats: Stats,
    /// Flat maximum health added directly to the pool (`UNIT_MOD_HEALTH`, `BASE_VALUE`).
    pub health: u32,
    /// Flat maximum mana added directly to the pool (`UNIT_MOD_MANA`, `BASE_VALUE`).
    pub mana: u32,
    /// Flat armor (an arg-0 `ITEM_ENCHANTMENT_TYPE_RESISTANCE` enchant; item base armor is separate).
    pub armor: u32,
}

/// An action-bar button: a learned `action` (spell/item/macro) bound to a `button` slot, with `kind`
/// distinguishing the action type (cmangos `ActionButtonType`).
#[derive(Debug, Clone, Copy)]
pub struct ActionButton {
    /// Bar slot index (0–119).
    pub button: u8,
    /// The bound action id (spell id, item id, …).
    pub action: u32,
    /// The action type discriminator.
    pub kind: u8,
}

/// A known skill and its current/maximum rank.
///
/// The base [`value`](Self::value) is the trained rank persisted to `character_skill`; the two
/// bonus fields are transient buff modifiers (never persisted) that stack onto the value the moment
/// a skill is *read* for a check, exactly as the client shows them in its skill tab. upstream:
/// `PLAYER_SKILL_BONUS_INDEX` — a packed word of `SKILL_TEMP_BONUS` (low) + `SKILL_PERM_BONUS`
/// (high), summed into the effective skill by `Player::GetSkillValue`.
#[derive(Debug, Clone, Copy)]
pub struct SkillRank {
    /// Skill line id.
    pub skill: u16,
    /// Current (trained) value.
    pub value: u16,
    /// Maximum value at this rank.
    pub max: u16,
    /// Transient temporary bonus from `SPELL_AURA_MOD_SKILL` (item/aura buffs). upstream:
    /// `SKILL_TEMP_BONUS`.
    pub temp_bonus: i16,
    /// Transient permanent bonus from `SPELL_AURA_MOD_SKILL_TALENT`. upstream: `SKILL_PERM_BONUS`.
    pub perm_bonus: i16,
}

impl SkillRank {
    /// The skill value requirement checks read: the trained value plus the PERMANENT bonus
    /// (racial specialisations such as the gnome's +15 Engineering), never the temporary one,
    /// clamped at zero. upstream: classic/src/game/Entities/Player.h `Player::GetSkillValueBase`
    /// (`GetSkill(id, /*bonusPerm*/ true, /*bonusTemp*/ false)`)
    #[must_use]
    pub fn base_value(&self) -> u16 {
        let total = i32::from(self.value) + i32::from(self.perm_bonus);
        u16::try_from(total.max(0)).unwrap_or(u16::MAX)
    }

    /// The skill value used for skill *checks*: the trained value plus any active temporary and
    /// permanent skill bonuses, never below zero. The base [`value`](Self::value) still gates
    /// skill-ups (a buff cannot push a profession past its trained cap). upstream:
    /// `Player::GetSkillValue` (`SKILL_VALUE + SKILL_PERM_BONUS + SKILL_TEMP_BONUS`).
    #[must_use]
    pub fn effective_value(&self) -> u16 {
        let total = i32::from(self.value) + i32::from(self.temp_bonus) + i32::from(self.perm_bonus);
        u16::try_from(total.max(0)).unwrap_or(u16::MAX)
    }
}

/// An item the player owns, with where it sits and (for weapons) its melee damage.
#[derive(Debug, Clone, Copy)]
pub struct OwnedItem {
    /// The item's object guid (high part [`HighGuid::Item`]).
    pub guid: ObjectGuid,
    /// `item_template` entry id.
    pub entry: u32,
    /// Container: `255` is the built-in slots (equipment/bag/backpack); else an equipped bag.
    pub bag: u8,
    /// Slot index within `bag` (cmangos inventory slot numbering for bag `255`).
    pub slot: u8,
    /// Stack size.
    pub count: u32,
    /// Weapon minimum melee damage (`item_template.dmg_min1`); `0` for non-weapons.
    pub min_damage: f32,
    /// Weapon maximum melee damage (`item_template.dmg_max1`); `0` for non-weapons.
    pub max_damage: f32,
    /// Weapon swing time in milliseconds (`item_template.delay`).
    pub delay_ms: u32,
    /// Item class (`item_template.class`; `2` = weapon).
    pub item_class: u8,
    /// Item subclass (the weapon type for class 2).
    pub item_subclass: u8,
    /// `item_template.itemset`; `0` when the item belongs to no equipment set.
    pub item_set: u32,
    /// Maximum durability (`item_template.maxdurability`); `0` for indestructible items.
    pub max_durability: u32,
    /// Current durability (`item_instance.durability`, `NULL` = full).
    pub durability: u32,
    /// Armor contributed while worn (`item_template.armor`).
    pub armor: u32,
    /// Shield block value (`item_template.block`; non-zero only on shields).
    pub block: u32,
    /// Remaining lifetime in seconds (`item_template.duration`); `0` for permanent items.
    pub duration: u32,
    /// First-slot spell charges (`item_template.spellcharges_1`; `-1` = expendable consumable).
    pub spell_charges: i32,
    /// Where the item is worn (`item_template.inventorytype`; `0` = not equippable).
    pub inventory_type: u8,
    /// Minimum level to use (`item_template.requiredlevel`).
    pub required_level: u8,
    /// Class mask (`item_template.allowableclass`; `-1` = everyone). Bit `1 << (class - 1)`.
    pub allowable_class: i32,
    /// Race mask (`item_template.allowablerace`; `-1` = everyone). Bit `1 << (race - 1)`.
    pub allowable_race: i32,
    /// Slots offered when equipped as a bag (`item_template.containerslots`).
    pub container_slots: u8,
    /// Live temporary enchantment (Rockbiter et al.); `None` when unenchanted.
    pub temp_enchant: Option<TempEnchant>,
    /// Permanent enchantment (`SpellItemEnchantment.dbc` id) in the item's perm slot; `0` when
    /// none. upstream: `PERM_ENCHANTMENT_SLOT`.
    pub perm_enchant: u32,
    /// Rolled random property (`ItemRandomProperties.dbc` id) — the "of the …" suffix and its
    /// enchant bonuses; `0` for a plain item. upstream: `ITEM_FIELD_RANDOM_PROPERTIES_ID`.
    pub random_prop: u32,
    /// Stat + flat-vital bonuses this item grants while equipped (`item_template.stat_type/value`,
    /// folded onto the five attributes plus flat health/mana). upstream: `Player::_ApplyItemBonuses`.
    pub bonus_stats: GearBonus,
    /// Magic-school resistances this item grants (holy, fire, nature, frost, shadow, arcane).
    /// upstream: the `*_res` item fields.
    pub resistances: [u16; 6],
    /// Stat + flat-vital + armor bonuses from the resolved permanent enchant (computed when the
    /// enchant is applied/loaded, so the aggregate needs no DBC at read time). upstream: the
    /// `ITEM_ENCHANTMENT_TYPE_STAT`/`_RESISTANCE` effects of `ApplyEnchantment`.
    pub enchant_stats: GearBonus,
    /// Resistance bonuses from the resolved permanent enchant (same school order as `resistances`).
    /// upstream: the `ITEM_ENCHANTMENT_TYPE_RESISTANCE` effects.
    pub enchant_resistances: [u16; 6],
    /// Max copies a player may hold (`item_template.MaxCount`; `0` = unlimited). upstream:
    /// `_CanTakeMoreSimilarItems`.
    pub max_count: u32,
    /// `item_template.Flags` (`ITEM_FLAG_*`); bit 19 `ITEM_FLAG_UNIQUE_EQUIPPABLE`. upstream:
    /// `CanEquipUniqueItem`.
    pub flags: u32,
    /// `item_template.BagFamily` — which specialized container accepts this item (`0` = any).
    /// upstream: `ItemCanGoIntoBag`.
    pub bag_family: u32,
    /// `item_template.bonding` (`ItemBondingType`): `BIND_WHEN_PICKED_UP` (1), `BIND_WHEN_USE`
    /// (3) and `BIND_QUEST_ITEM` (4) soulbind the instance on first use. upstream:
    /// `HandleUseItemOpcode`'s bind-on-use block / `Item::SetBinding`.
    pub bonding: u8,
    /// Required skill line + rank to use (`item_template.RequiredSkill`/`Rank`; `0` = none).
    /// upstream: `CanUseItem`.
    pub req_skill: u16,
    /// Minimum value of `req_skill`.
    pub req_skill_rank: u16,
    /// Required known spell to use (`item_template.RequiredSpell`; `0` = none). upstream: `CanUseItem`.
    pub req_spell: u32,
    /// Required reputation faction + rank to use (`item_template.RequiredReputationFaction`/`Rank`;
    /// `0` = none). upstream: `CanUseItem`.
    pub req_rep_faction: u32,
    /// Minimum reputation rank for `req_rep_faction`.
    pub req_rep_rank: u32,
    /// Maximum stack size (`item_template.stackable`; `1` = non-stackable). upstream:
    /// `ItemPrototype::GetMaxStackSize` — gift wrapping requires a stackable wrapper and a
    /// non-stackable target.
    pub max_stack: u32,
    /// Dynamic per-instance flags (`ITEM_FIELD_FLAGS` / `ITEM_DYNFLAG_*`), persisted in
    /// `item_instance.dyn_flags`. Today only `ITEM_DYNFLAG_WRAPPED` (0x08). upstream:
    /// `Item`'s `ITEM_FIELD_FLAGS`.
    pub dyn_flags: u32,
    /// The player who wrapped this item into a gift (`ITEM_FIELD_GIFTCREATOR`), or the zero guid
    /// when it is not a wrapped gift. Loaded from `character_gifts.owner_guid`. upstream:
    /// `Item`'s `ITEM_FIELD_GIFTCREATOR`.
    pub gift_creator: ObjectGuid,
    /// The original `item_template` entry to restore when this wrapped gift is unwrapped (`0` when
    /// not a gift). Loaded from `character_gifts.entry`; the live `entry` field meanwhile holds the
    /// wrapper-paper entry. upstream: the `entry` column of `character_gifts`.
    pub gift_entry: u32,
    /// `item_template.LockID` (`Lock.dbc`; `0` = unlocked). A locked container is opened only with
    /// the key/lockpicking spell, never `CMSG_OPEN_ITEM`. upstream: `ItemPrototype::LockID`.
    pub lock_id: u32,
    /// `item_template.PageText` (`0` = not readable). A readable item (a book/note/letter) opens its
    /// page chain via `CMSG_READ_ITEM` → `CMSG_PAGE_TEXT_QUERY`. upstream: `ItemPrototype::PageText`.
    pub page_text: u32,
    /// `item_template.Area` — zone the item is limited to (`0` = unbound). upstream:
    /// `ItemPrototype::Area`.
    pub area: u32,
    /// `item_template.Map` — map the item is limited to (`0` = unbound). upstream:
    /// `ItemPrototype::Map`.
    pub map: u32,
    /// The item's creator (`ITEM_FIELD_CREATOR`), or the zero guid when it has none. A letter copied
    /// out of mail records its original sender here. upstream: `Item`'s `ITEM_FIELD_CREATOR`.
    pub creator: ObjectGuid,
    /// `ITEM_FIELD_ITEM_TEXT_ID` — the id of the body text the client fetches with
    /// `CMSG_ITEM_TEXT_QUERY` (`0` = no body). A letter copied out of mail carries the mail's id so
    /// the existing item-text query keeps serving its body. upstream: `Item`'s `ITEM_FIELD_ITEM_TEXT_ID`.
    pub item_text_id: u32,
}

impl OwnedItem {
    /// Whether this item must be destroyed because its owner is no longer in the zone/map the item is
    /// bound to: a non-zero `Map` that differs from the current map, or a non-zero `Area` that differs
    /// from the current zone. upstream: `Item::IsLimitedToAnotherMapOrZone`.
    #[must_use]
    pub fn is_limited_to_another_map_or_zone(&self, cur_map: u32, cur_zone: u32) -> bool {
        (self.map != 0 && self.map != cur_map) || (self.area != 0 && self.area != cur_zone)
    }
}

/// The `item_template`-derived half of an [`OwnedItem`]: everything that depends only on the item's
/// entry, not on the per-instance row. Cached in memory (see [`crate::loot::LootStore`]) so building
/// an `OwnedItem` no longer needs a per-item `item_template` read. The per-instance fields (guid,
/// placement, stack, durability, enchants, random property, dyn-flags, gift) are supplied separately
/// by [`build_owned_item`]. upstream: the `ItemPrototype` half of an `Item`.
#[derive(Debug, Clone, Copy)]
pub struct ItemTemplate {
    /// `item_template.dmg_min1`.
    pub min_damage: f32,
    /// `item_template.dmg_max1`.
    pub max_damage: f32,
    /// `item_template.delay` (swing time, ms).
    pub delay_ms: u32,
    /// `item_template.class`.
    pub item_class: u8,
    /// `item_template.subclass`.
    pub item_subclass: u8,
    /// `item_template.itemset`.
    pub item_set: u32,
    /// `item_template.maxdurability`.
    pub max_durability: u32,
    /// `item_template.armor`.
    pub armor: u32,
    /// `item_template.block`.
    pub block: u32,
    /// `item_template.duration` (default; an instance may override via `item_instance.duration`).
    pub duration: u32,
    /// `item_template.spellcharges_1` (base charges; `-1` = expendable consumable).
    pub spell_charges: i32,
    /// `item_template.inventorytype`.
    pub inventory_type: u8,
    /// `item_template.requiredlevel`.
    pub required_level: u8,
    /// `item_template.allowableclass`.
    pub allowable_class: i32,
    /// `item_template.allowablerace`.
    pub allowable_race: i32,
    /// `item_template.containerslots`.
    pub container_slots: u8,
    /// The ten `stat_type`/`stat_value` pairs, folded onto the attributes plus flat health/mana.
    pub bonus_stats: GearBonus,
    /// `item_template` resistances (holy, fire, nature, frost, shadow, arcane).
    pub resistances: [u16; 6],
    /// `item_template.maxcount` (`0` = unlimited).
    pub max_count: u32,
    /// `item_template.flags`.
    pub flags: u32,
    /// `item_template.bagfamily`.
    pub bag_family: u32,
    /// `item_template.bonding`.
    pub bonding: u8,
    /// `item_template.requiredskill`.
    pub req_skill: u16,
    /// `item_template.requiredskillrank`.
    pub req_skill_rank: u16,
    /// `item_template.requiredspell`.
    pub req_spell: u32,
    /// `item_template.requiredreputationfaction`.
    pub req_rep_faction: u32,
    /// `item_template.requiredreputationrank`.
    pub req_rep_rank: u32,
    /// `item_template.stackable` (max stack size; clamped to at least 1).
    pub max_stack: u32,
    /// `item_template.lockid`.
    pub lock_id: u32,
    /// `item_template.pagetext`.
    pub page_text: u32,
    /// `item_template.randomproperty` — the random-property *group* to roll a suffix from (`0` = no
    /// random property). upstream: `ItemPrototype::RandomProperty`.
    pub random_property_group: i32,
    /// `item_template.disenchantid` — the `disenchant_loot_template` id the item rolls when disenchanted
    /// (`0` = not disenchantable). upstream: `ItemPrototype::DisenchantID`.
    pub disenchant_id: u32,
    /// `item_template.area` — the zone (`AreaTable.dbc`) this item is bound to; the item is destroyed
    /// when its owner leaves that zone (`0` = unbound). upstream: `ItemPrototype::Area`.
    pub area: u32,
    /// `item_template.map` — the map (`Map.dbc`) this item is bound to; the item is destroyed when its
    /// owner is on a different map (`0` = unbound). upstream: `ItemPrototype::Map`.
    pub map: u32,
    /// `item_template.startquest` — the quest this item offers when used (`0` = none). Routes the
    /// questgiver query/accept opcodes when the giver guid is an owned item, and hides the drop
    /// from a looter already on (or past) the quest. upstream: `ItemPrototype::StartQuest` /
    /// `Item::HasQuest`.
    pub start_quest: u32,
    /// `item_template.extraflags` — server-side extra flags; bit `0x02`
    /// ([`crate::loot::ITEM_EXTRA_IGNORE_QUEST_STATUS`]) lets a quest-starting item drop
    /// regardless of the looter's quest status. upstream: `ItemPrototype::ExtraFlags`.
    pub extra_flags: u32,
}

impl ItemTemplate {
    /// Test seam: an all-zero template; mutate the fields under test.
    #[cfg(any(test, feature = "testkit"))]
    #[must_use]
    pub(crate) fn test_zeroed() -> Self {
        Self {
            min_damage: 0.0,
            max_damage: 0.0,
            delay_ms: 0,
            item_class: 0,
            item_subclass: 0,
            item_set: 0,
            max_durability: 0,
            armor: 0,
            block: 0,
            duration: 0,
            spell_charges: 0,
            inventory_type: 0,
            required_level: 0,
            allowable_class: 0,
            allowable_race: 0,
            container_slots: 0,
            bonus_stats: GearBonus::default(),
            resistances: [0; 6],
            max_count: 0,
            flags: 0,
            bag_family: 0,
            bonding: 0,
            req_skill: 0,
            req_skill_rank: 0,
            req_spell: 0,
            req_rep_faction: 0,
            req_rep_rank: 0,
            max_stack: 1,
            lock_id: 0,
            page_text: 0,
            random_property_group: 0,
            disenchant_id: 0,
            area: 0,
            map: 0,
            start_quest: 0,
            extra_flags: 0,
        }
    }
}

/// The per-instance half of an [`OwnedItem`] — everything the cached [`ItemTemplate`] does not
/// carry: identity, placement, and the values that live on the `item_instance`/`character_gifts`
/// rows. Passed to [`build_owned_item`] alongside the template.
pub struct ItemInstanceData {
    /// `item_instance.item_guid` (the object guid's counter).
    pub item_guid: u32,
    /// `item_template` entry (the live entry — for a wrapped gift this is the wrapper, not the gift).
    pub entry: u32,
    /// Container (`255` = built-in slots).
    pub bag: u8,
    /// Slot within `bag`.
    pub slot: u8,
    /// Stack size.
    pub count: u32,
    /// Current durability; `None` means "full" (the template max).
    pub durability: Option<u32>,
    /// A per-instance duration override (`item_instance.duration`); `None` uses the template default.
    pub duration_override: Option<u32>,
    /// The persisted remaining `ITEM_FIELD_SPELL_CHARGES` (`item_instance.spell_charges`); `None`
    /// uses the template's `spellcharges_1`. Upstream draws the same distinction: `Item::Create`
    /// seeds every charge slot from `itemProto->Spells[i].SpellCharges`, and `Item::LoadFromDB`
    /// overrides them only when the stored `charges` column parses.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB` (`ITEM_FIELD_SPELL_CHARGES`)
    pub spell_charges: Option<i32>,
    /// Live temporary enchantment, when present.
    pub temp_enchant: Option<TempEnchant>,
    /// Permanent enchantment id (`0` = none).
    pub perm_enchant: u32,
    /// Resolved random property id (`0` = none).
    pub random_prop: u32,
    /// Stat/vital/armor bonuses from the resolved permanent enchant.
    pub enchant_stats: GearBonus,
    /// Resistance bonuses from the resolved permanent enchant.
    pub enchant_resistances: [u16; 6],
    /// `item_instance.dyn_flags`.
    pub dyn_flags: u32,
    /// The wrapping player's guid (`character_gifts.owner_guid`), or the empty guid.
    pub gift_creator: ObjectGuid,
    /// The wrapped item's original entry (`character_gifts.entry`), or `0`.
    pub gift_entry: u32,
    /// `ITEM_FIELD_CREATOR` — the item's creator guid, or the empty guid.
    pub creator: ObjectGuid,
    /// `ITEM_FIELD_ITEM_TEXT_ID` — the body-text id (`0` = none).
    pub item_text_id: u32,
}

/// Builds an [`OwnedItem`] from its cached [`ItemTemplate`] and the per-instance [`ItemInstanceData`].
/// The single place every item-construction path (login, fresh creation, mail) folds the two halves
/// together, so the template columns are read from the in-memory cache rather than the database.
#[must_use]
pub fn build_owned_item(template: &ItemTemplate, instance: &ItemInstanceData) -> OwnedItem {
    OwnedItem {
        guid: ObjectGuid::from_high_counter(HighGuid::Item, instance.item_guid),
        entry: instance.entry,
        bag: instance.bag,
        slot: instance.slot,
        count: instance.count,
        min_damage: template.min_damage,
        max_damage: template.max_damage,
        delay_ms: template.delay_ms,
        item_class: template.item_class,
        item_subclass: template.item_subclass,
        item_set: template.item_set,
        max_durability: template.max_durability,
        durability: instance.durability.unwrap_or(template.max_durability),
        armor: template.armor,
        block: template.block,
        duration: instance.duration_override.unwrap_or(template.duration),
        // A persisted per-instance charge count wins over the template's base, so a half-spent
        // 20-use bandage stack does not come back full after a relog. `None` (a fresh item, or one
        // whose charges never moved) falls back to the template, exactly as `Item::Create` seeds it.
        // upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB` over `Item::Create`.
        spell_charges: instance.spell_charges.unwrap_or(template.spell_charges),
        inventory_type: template.inventory_type,
        required_level: template.required_level,
        allowable_class: template.allowable_class,
        allowable_race: template.allowable_race,
        container_slots: template.container_slots,
        temp_enchant: instance.temp_enchant,
        perm_enchant: instance.perm_enchant,
        random_prop: instance.random_prop,
        bonus_stats: template.bonus_stats,
        resistances: template.resistances,
        enchant_stats: instance.enchant_stats,
        enchant_resistances: instance.enchant_resistances,
        max_count: template.max_count,
        flags: template.flags,
        bag_family: template.bag_family,
        bonding: template.bonding,
        req_skill: template.req_skill,
        req_skill_rank: template.req_skill_rank,
        req_spell: template.req_spell,
        req_rep_faction: template.req_rep_faction,
        req_rep_rank: template.req_rep_rank,
        max_stack: template.max_stack,
        dyn_flags: instance.dyn_flags,
        gift_creator: instance.gift_creator,
        gift_entry: instance.gift_entry,
        lock_id: template.lock_id,
        page_text: template.page_text,
        area: template.area,
        map: template.map,
        creator: instance.creator,
        item_text_id: instance.item_text_id,
    }
}

/// Folds an item's ten `stat_type`/`stat_value` pairs onto the five primary attributes plus the
/// flat max-health / max-mana pools (`ITEM_MOD_HEALTH`/`ITEM_MOD_MANA`, which raise the vital pools
/// directly rather than via stamina/intellect). Other non-primary stat types (regen, etc.) are
/// ignored. upstream: `Player::_ApplyItemBonuses` (the `ITEM_MOD_*` arms).
#[must_use]
pub fn fold_item_stats(types: &[i32], values: &[i32]) -> GearBonus {
    /// `ITEM_MOD_*` indices. upstream: ItemPrototype.h.
    const MANA: i32 = 0;
    const HEALTH: i32 = 1;
    const AGILITY: i32 = 3;
    const STRENGTH: i32 = 4;
    const INTELLECT: i32 = 5;
    const SPIRIT: i32 = 6;
    const STAMINA: i32 = 7;
    let mut bonus = GearBonus::default();
    for (&kind, &value) in types.iter().zip(values) {
        let value = u32::try_from(value).unwrap_or(0);
        match kind {
            MANA => bonus.mana += value,
            HEALTH => bonus.health += value,
            AGILITY => bonus.stats.agility += value,
            STRENGTH => bonus.stats.strength += value,
            INTELLECT => bonus.stats.intellect += value,
            SPIRIT => bonus.stats.spirit += value,
            STAMINA => bonus.stats.stamina += value,
            _ => {}
        }
    }
    bonus
}

/// A temporary item enchantment occupying the item's temp enchant slot.
///
/// upstream: `Item::SetEnchantment` (`TEMP_ENCHANTMENT_SLOT`).
#[derive(Debug, Clone, Copy)]
pub struct TempEnchant {
    /// `SpellItemEnchantment.dbc` id.
    pub id: u32,
    /// The unix second it wears off.
    pub expires_at: i64,
    /// The enchantment modifier in percent — the Improved-Weapon-Totems talent amount stamped on
    /// the weapon when a Windfury/Flametongue Totem enchants it, folded into the Windfury Totem
    /// aura value and the Flametongue Totem proc damage. `0` for every other enchant. Transient
    /// like upstream's `Item::m_enchantmentModifier` (an in-memory `Item` field, never persisted —
    /// a relog reads it back as `0` until the totem re-enchants).
    /// upstream: `Item::SetEnchantmentModifier` / `Item::GetEnchantmentModifier`.
    pub modifier: u32,
}

/// Sentinel for [`Player::instance_id`] meaning "allocate a fresh instance for me": set by a
/// dungeon-entrance area-trigger, resolved to a concrete id by the registry at login. Reserves the
/// top of the id space (real instance ids count up from 1).
pub const FRESH_INSTANCE: u32 = u32::MAX;

/// How many *new* non-raid-dungeon instances a non-GM may create per hour before the entrance
/// refuses with `TOO_MANY_INSTANCES`. upstream: `PLAYER_NEW_INSTANCE_LIMIT_PER_HOUR`.
pub const NEW_INSTANCE_LIMIT_PER_HOUR: usize = 5;

/// How long (in seconds) a created-instance entry counts against the per-hour throttle. upstream:
/// the `Clock::now() + std::chrono::hours(1)` expiry in `Player::AddNewInstanceId`.
pub(crate) const NEW_INSTANCE_WINDOW_SECS: i64 = 60 * 60;

#[cfg(test)]
impl OwnedItem {
    /// A plain, everyone-usable backpack item at item guid `counter` for unit tests; mutate the
    /// `inventory_type`/`item_class`/requirement fields as the case needs.
    pub(crate) fn test_dummy(counter: u32) -> Self {
        Self {
            guid: ObjectGuid::from_high_counter(HighGuid::Item, counter),
            entry: counter,
            bag: 255,
            slot: 23,
            count: 1,
            min_damage: 0.0,
            max_damage: 0.0,
            delay_ms: 0,
            item_class: 0,
            item_subclass: 0,
            item_set: 0,
            max_durability: 0,
            durability: 0,
            armor: 0,
            block: 0,
            duration: 0,
            spell_charges: 0,
            inventory_type: 0,
            required_level: 0,
            allowable_class: -1,
            allowable_race: -1,
            container_slots: 0,
            temp_enchant: None,
            perm_enchant: 0,
            random_prop: 0,
            bonus_stats: GearBonus::default(),
            resistances: [0; 6],
            enchant_stats: GearBonus::default(),
            enchant_resistances: [0; 6],
            max_count: 0,
            flags: 0,
            bag_family: 0,
            bonding: 0,
            req_skill: 0,
            req_skill_rank: 0,
            req_spell: 0,
            req_rep_faction: 0,
            req_rep_rank: 0,
            max_stack: 1,
            dyn_flags: 0,
            gift_creator: ObjectGuid::EMPTY,
            gift_entry: 0,
            lock_id: 0,
            page_text: 0,
            area: 0,
            map: 0,
            creator: ObjectGuid::EMPTY,
            item_text_id: 0,
        }
    }
}

/// Builds a freshly created item entirely in memory — no database access.
///
/// The caller mints `item_guid` (via [`db::item_ids::allocate`]); the template comes from the
/// in-memory cache (`loot`), and the "of the …" random property is rolled in memory like
/// `Item::Create` does for `RandomProperty` items. The DB row is written separately and
/// asynchronously by [`insert_new_item`] — placement no longer waits on a round-trip.
///
/// Returns `None` when the item template is not in the cache.
#[must_use]
pub fn make_new_item(
    item_guid: u32,
    entry: u32,
    stack: u32,
    bag: u8,
    slot: u8,
    loot: &crate::loot::LootStore,
) -> Option<OwnedItem> {
    make_new_item_with_property(item_guid, entry, stack, bag, slot, loot, None)
}

/// [`make_new_item`] with the random property decided by the caller: `Some(id)` creates the item
/// with exactly that `ItemRandomProperties` id (`0` = none) — a loot drop, whose property was
/// rolled when it entered the window — and `None` rolls one as a fresh grant does.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::StoreNewItem(dest, item, update,
/// randomPropertyId)` → `Item::CreateItem(item, count, this, randomPropertyId)`
#[must_use]
pub fn make_new_item_with_property(
    item_guid: u32,
    entry: u32,
    stack: u32,
    bag: u8,
    slot: u8,
    loot: &crate::loot::LootStore,
    random_property: Option<u32>,
) -> Option<OwnedItem> {
    let template = loot.item_template(entry)?;
    let random_prop = match random_property {
        Some(id) => id,
        None => loot.roll_random_property(template.random_property_group),
    };
    Some(build_owned_item(
        template,
        &ItemInstanceData {
            item_guid,
            entry,
            bag,
            slot,
            count: stack,
            // A fresh item is at full durability and carries the template duration and charge
            // defaults, exactly as `Item::Create` seeds them from the prototype.
            durability: None,
            duration_override: None,
            spell_charges: None,
            temp_enchant: None,
            perm_enchant: 0,
            random_prop,
            enchant_stats: GearBonus::default(),
            enchant_resistances: [0; 6],
            // A freshly created item (loot/vendor/reward) is never a wrapped gift.
            dyn_flags: 0,
            gift_creator: ObjectGuid::EMPTY,
            gift_entry: 0,
            // A loot/vendor/reward item has no creator or body text; a mail-copied letter sets these
            // on the returned item before it is persisted.
            creator: ObjectGuid::EMPTY,
            item_text_id: 0,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::{ItemInstanceData, ItemTemplate, build_owned_item};
    use crate::entities::GearBonus;
    use shared::ObjectGuid;

    /// An `ItemInstanceData` carrying only the fields this module's tests vary.
    fn instance(spell_charges: Option<i32>) -> ItemInstanceData {
        ItemInstanceData {
            item_guid: 41,
            entry: 8545,
            bag: 255,
            slot: 23,
            count: 1,
            durability: None,
            duration_override: None,
            spell_charges,
            temp_enchant: None,
            perm_enchant: 0,
            random_prop: 0,
            enchant_stats: GearBonus::default(),
            enchant_resistances: [0; 6],
            dyn_flags: 0,
            gift_creator: ObjectGuid::EMPTY,
            gift_entry: 0,
            creator: ObjectGuid::EMPTY,
            item_text_id: 0,
        }
    }

    /// A charged item's charges are PER-INSTANCE state: the persisted count wins over the
    /// template's base, and only a `NULL` column falls back to the base.
    ///
    /// Before this, every load re-seeded `spell_charges` from `item_template.spellcharges_1`, so a
    /// Heavy Runecloth Bandage stack spent down to 3 of its 20 uses was back at 20 after a relog —
    /// an infinite-charge duplication of every charged consumable. Upstream draws exactly this
    /// distinction: `Item::Create` seeds the slots from `itemProto->Spells[i].SpellCharges`, and
    /// `Item::LoadFromDB` then overwrites them from the stored `charges` column when it parses.
    ///
    /// Mutation-checked: replace the `unwrap_or` in `build_owned_item` with
    /// `template.spell_charges` and this test fails (and only this test).
    ///
    /// upstream: classic/src/game/Entities/Item.cpp:224 `Item::Create` /
    /// classic/src/game/Entities/Item.cpp:440 `Item::LoadFromDB`
    #[test]
    fn persisted_charges_beat_the_template_and_null_falls_back() {
        // Arrange: a 20-use bandage template (negative = expendable, counted toward zero).
        let mut template = ItemTemplate::test_zeroed();
        template.spell_charges = -20;

        // Act
        let spent = build_owned_item(&template, &instance(Some(-3)));
        let untouched = build_owned_item(&template, &instance(None));

        // Assert
        assert_eq!(
            spent.spell_charges, -3,
            "a persisted charge count must survive the load, not be re-seeded from the template"
        );
        assert_eq!(
            untouched.spell_charges, -20,
            "no persisted row means the template's base, exactly as `Item::Create` seeds it"
        );
    }
}
