//! Inventory slot rules: where an item may go and whether the player may wear it.
//!
//! upstream: classic/src/game/Entities/Player.cpp (`Player::CanEquipItem`, `CanUseItem`,
//! `SwapItem`) and Item.h (`InventoryResult`). The slot layout of the built-in bag (255):
//! equipment 0–18, bag slots 19–22, backpack 23–38.

use crate::entities::{OwnedItem, Player};

pub use wire::opcodes::SMSG_INVENTORY_CHANGE_FAILURE;

mod equip_err;
#[cfg(test)]
mod equip_err_tests;
pub use equip_err::InventoryResult;

/// `InventoryResult` codes this server sends. upstream: Item.h.
pub mod fail {
    /// `EQUIP_ERR_CANT_EQUIP_LEVEL_I`.
    pub const LEVEL: u8 = 1;
    /// `EQUIP_ERR_CANT_EQUIP_SKILL` — the skill line is known but below `RequiredSkillRank`.
    pub const SKILL: u8 = 2;
    /// `EQUIP_ERR_ITEM_DOESNT_GO_TO_SLOT`.
    pub const WRONG_SLOT: u8 = 3;
    /// `EQUIP_ERR_NO_REQUIRED_PROFICIENCY`.
    pub const PROFICIENCY: u8 = 8;
    /// `EQUIP_ERR_YOU_CAN_NEVER_USE_THAT_ITEM`.
    pub const NEVER_USABLE: u8 = 10;
    /// `EQUIP_ERR_CANT_EQUIP_WITH_TWOHANDED`.
    pub const TWO_HANDED: u8 = 13;
    /// `EQUIP_ERR_CANT_DUAL_WIELD` — an off-hand weapon without the Dual Wield passive.
    pub const DUAL_WIELD: u8 = 14;
    /// `EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG`.
    pub const WRONG_BAG: u8 = 15;
    /// `EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG2` — the target bag's storing condition refuses the item
    /// (a specialized bag's family, the keyring); the packet's trailing byte names that bag's slot.
    pub const WRONG_BAG2: u8 = 16;
    /// `EQUIP_ERR_INT_BAG_ERROR` — the target bag is missing or the slot is past its size; the
    /// packet's trailing byte names that bag's slot.
    pub const INT_BAG_ERROR: u8 = 40;
    /// `EQUIP_ERR_CANT_CARRY_MORE_OF_THIS` — would exceed the item's `MaxCount`.
    pub const TOO_MANY: u8 = 17;
    /// `EQUIP_ERR_ITEM_CANT_BE_EQUIPPED` — a second unique-equipped copy.
    pub const CANT_BE_EQUIPPED: u8 = 20;
    /// `EQUIP_ERR_CANT_EQUIP_REPUTATION` — below the item's required reputation rank.
    pub const REPUTATION: u8 = 64;
    /// `EQUIP_ERR_ITEM_NOT_FOUND`.
    pub const NOT_FOUND: u8 = 23;
    /// `EQUIP_ERR_ITEM_CANT_STACK` — a split/merge onto a slot holding a different item.
    pub const ITEM_CANT_STACK: u8 = 19;
    /// `EQUIP_ERR_COULDNT_SPLIT_ITEMS` — the requested split amount is out of range.
    pub const COULDNT_SPLIT_ITEMS: u8 = 27;
    /// `EQUIP_ERR_NONEMPTY_BAG_OVER_OTHER_BAG`.
    pub const BAG_IN_BAG: u8 = 5;
    /// `EQUIP_ERR_MUST_PURCHASE_THAT_BAG_SLOT`.
    pub const MUST_PURCHASE: u8 = 34;
    /// `EQUIP_ERR_YOU_ARE_DEAD`.
    pub const DEAD: u8 = 38;
    /// `EQUIP_ERR_INVENTORY_FULL`.
    pub const INVENTORY_FULL: u8 = 50;
    /// `EQUIP_ERR_BANK_FULL`.
    pub const BANK_FULL: u8 = 51;
    /// `EQUIP_ERR_ITEM_LOCKED` — a locked item opened without the key/lockpicking.
    pub const ITEM_LOCKED: u8 = 36;
    /// `EQUIP_ERR_CANT_DO_RIGHT_NOW` — e.g. wrapping while casting (anti-exploit).
    pub const CANT_DO_RIGHT_NOW: u8 = 39;
    /// `EQUIP_ERR_STACKABLE_CANT_BE_WRAPPED`.
    pub const STACKABLE_CANT_BE_WRAPPED: u8 = 43;
    /// `EQUIP_ERR_EQUIPPED_CANT_BE_WRAPPED`.
    pub const EQUIPPED_CANT_BE_WRAPPED: u8 = 44;
    /// `EQUIP_ERR_WRAPPED_CANT_BE_WRAPPED`.
    pub const WRAPPED_CANT_BE_WRAPPED: u8 = 45;
    /// `EQUIP_ERR_BOUND_CANT_BE_WRAPPED`.
    pub const BOUND_CANT_BE_WRAPPED: u8 = 46;
    /// `EQUIP_ERR_UNIQUE_CANT_BE_WRAPPED`.
    pub const UNIQUE_CANT_BE_WRAPPED: u8 = 47;
    /// `EQUIP_ERR_BAGS_CANT_BE_WRAPPED`.
    pub const BAGS_CANT_BE_WRAPPED: u8 = 48;
    /// `EQUIP_ERR_LOOT_CANT_LOOT_THAT_NOW` — opening an item above the required level.
    pub const LOOT_CANT_LOOT_THAT_NOW: u8 = 66;
    /// `EQUIP_ERR_NONE` — 59, NOT zero (the zero code is `EQUIP_ERR_OK`, which sends a bare
    /// one-byte packet). Upstream sends it to "free gray item after use fail", so the client drops
    /// the pending-use lock the `CMSG_USE_ITEM` put on the item.
    pub const NONE: u8 = 59;
}

/// The built-in container (`INVENTORY_SLOT_BAG_0`).
pub const BUILTIN_BAG: u8 = 255;
/// Equipment slots 0–18 (head … tabard).
pub const LAST_EQUIPMENT_SLOT: u8 = 18;
/// Main-hand weapon slot.
pub const SLOT_MAIN_HAND: u8 = 15;
/// Off-hand slot.
pub const SLOT_OFF_HAND: u8 = 16;
/// Ranged slot.
pub const SLOT_RANGED: u8 = 17;
/// First trinket slot (`EQUIPMENT_SLOT_TRINKET1`); the second is the next slot.
pub const SLOT_TRINKET_1: u8 = 12;
/// Equipped-bag slots 19–22.
pub const FIRST_BAG_SLOT: u8 = 19;
/// Last equipped-bag slot.
pub const LAST_BAG_SLOT: u8 = 22;
/// First backpack slot.
pub const BACKPACK_START: u8 = 23;
/// One past the last backpack slot.
pub const BACKPACK_END: u8 = 39;
/// First core bank slot (`BANK_SLOT_ITEM_START`) — 24 slots every character owns.
pub const BANK_ITEM_START: u8 = 39;
/// One past the last core bank slot (`BANK_SLOT_ITEM_END`).
pub const BANK_ITEM_END: u8 = 63;
/// First bank bag slot (`BANK_SLOT_BAG_START`) — each must be purchased.
pub const BANK_BAG_START: u8 = 63;
/// One past the last bank bag slot (`BANK_SLOT_BAG_END`).
pub const BANK_BAG_END: u8 = 69;
/// `ITEM_CLASS_QUIVER` — quivers and ammo pouches. upstream: ItemPrototype.h `ItemClass`.
pub const ITEM_CLASS_QUIVER: u8 = 11;
/// `ITEM_SUBCLASS_AMMO_POUCH`. upstream: ItemPrototype.h `ItemSubclassQuiver`.
pub const ITEM_SUBCLASS_AMMO_POUCH: u8 = 3;
/// First keyring slot (`KEYRING_SLOT_START`) — 16 built-in slots holding only key-family items.
pub const KEYRING_START: u8 = 81;
/// One past the last keyring slot (`KEYRING_SLOT_END`).
pub const KEYRING_END: u8 = 97;

/// Whether a built-in-container slot is a *bag position*: one of the four equipped bag slots
/// (19-22) or one of the six purchasable bank bag slots (63-68). A bind-on-equip container binds
/// when it lands in one of these, which is why the two ranges travel together.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::IsBagPos` (:8464-8472)
#[must_use]
pub fn is_bag_pos(slot: u8) -> bool {
    (FIRST_BAG_SLOT..=LAST_BAG_SLOT).contains(&slot)
        || (BANK_BAG_START..BANK_BAG_END).contains(&slot)
}

/// `ItemPrototype.BagFamily` value for keys (`BAG_FAMILY_KEYS`); the keyring accepts only these.
pub const BAG_FAMILY_KEYS: u32 = 9;

/// A two-handed weapon (`INVTYPE_2HWEAPON`).
const INVTYPE_TWO_HAND: u8 = 17;

/// Whether an `item_template.inventorytype` is a two-handed weapon.
#[must_use]
pub fn is_two_handed(inventory_type: u8) -> bool {
    inventory_type == INVTYPE_TWO_HAND
}

/// Where an item of a given `item_template.inventorytype` may sit in the built-in bag.
///
/// upstream: `Player::FindEquipSlot`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    /// Wearable in these equipment slots.
    Equip(&'static [u8]),
    /// A container for the bag slots (19–22).
    Bag,
    /// Anything else: carried in the backpack.
    Backpack,
}

/// Maps `item_template.inventorytype` onto its allowed built-in slots.
#[must_use]
pub fn slot_kind(inventory_type: u8) -> SlotKind {
    match inventory_type {
        1 => SlotKind::Equip(&[0]),       // head
        2 => SlotKind::Equip(&[1]),       // neck
        3 => SlotKind::Equip(&[2]),       // shoulders
        4 => SlotKind::Equip(&[3]),       // shirt
        5 | 20 => SlotKind::Equip(&[4]),  // chest / robe
        6 => SlotKind::Equip(&[5]),       // waist
        7 => SlotKind::Equip(&[6]),       // legs
        8 => SlotKind::Equip(&[7]),       // feet
        9 => SlotKind::Equip(&[8]),       // wrists
        10 => SlotKind::Equip(&[9]),      // hands
        11 => SlotKind::Equip(&[10, 11]), // finger
        12 => SlotKind::Equip(&[12, 13]), // trinket
        16 => SlotKind::Equip(&[14]),     // cloak (back)
        13 => SlotKind::Equip(&[15, 16]), // one-hand weapon (either hand)
        // Main-hand-only (21) and two-hand (17) both sit in the main hand; the 2H exclusion keys
        // on `is_two_handed`, not the slot.
        17 | 21 => SlotKind::Equip(&[15]),
        14 | 22 | 23 => SlotKind::Equip(&[16]), // shield / off-hand / held-in-off-hand
        15 | 25 | 26 | 28 => SlotKind::Equip(&[17]), // ranged / thrown / relic
        19 => SlotKind::Equip(&[18]),           // tabard
        18 | 27 => SlotKind::Bag,               // bag / quiver
        _ => SlotKind::Backpack,
    }
}

/// The skill line required to wear an item, or `None` for skill-free items.
///
/// This is the **`CanUseItem` gate**, which is not the same question as "which line does swinging
/// this train?" — and fist weapons are the one place the two answers differ. `Item::GetSkill`
/// answers `SKILL_UNARMED` 162 for subclass 13, but `Player::CanUseItem(Item*)` overrides it to
/// `SKILL_FIST_WEAPONS` 473 *before* the presence test, with the comment "Fist weapons use unarmed
/// skill calculations, but we must query fist weapon skill presence to use this item". So the equip
/// gate asks 473 while every swing still trains 162, and both of this function's callers
/// ([`usable_by`] and the auction house's usable-items filter) are modelling that same gate.
///
/// Without the override the proficiency check was vacuous for fist weapons: measured live, all 40
/// `class = 2 subclass = 13` `item_template` rows carry `requiredskill = 0` (so this is the only
/// gate) and 21,812 of 21,813 characters know 162 — while 846 level-10+ paladins, priests, mages and
/// warlocks do not know 473 at all and could equip any fist weapon.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseItem(Item*)` (:9855-9861) over
/// classic/src/game/Entities/Item.cpp `Item::GetSkill` (:577-584)
#[must_use]
pub fn required_skill(item_class: u8, item_subclass: u8) -> Option<u16> {
    match (item_class, item_subclass) {
        // `if (pProto->SubClass == ITEM_SUBCLASS_WEAPON_FIST) skill = SKILL_FIST_WEAPONS;` —
        // ITEM_SUBCLASS_WEAPON_FIST 13 (`ItemPrototype.h:208`), SKILL_FIST_WEAPONS 473
        // (`SharedDefines.h:1383`). Deliberately NOT pushed into `weapon_skill_id`, which the
        // skill-up, melee and character-create paths share and which must keep answering 162.
        (2, 13) => Some(473),
        // A fishing pole requires Fishing: `Item::GetSkill`'s table holds `SKILL_FISHING` 356 at
        // subclass 20, where `weapon_skill_id` widens to Unarmed for its skill-up callers.
        (2, 20) => Some(356),
        // The table's literal `0` slots (subclasses 9, 11, 12, 14 — Miscellaneous among them) gate
        // nothing: `if (uint32 skill = pItem->GetSkill())` skips the presence test.
        (2, 9 | 11 | 12 | 14) => None,
        // Weapons train (and require) their weapon line.
        (2, _) => Some(crate::combat::weapon_skill_id(item_class, item_subclass)),
        // Armor: cloth/leather/mail/plate/shield proficiencies; misc (0) is skill-free.
        (4, 1) => Some(415),
        (4, 2) => Some(414),
        (4, 3) => Some(413),
        (4, 4) => Some(293),
        (4, 6) => Some(433),
        _ => None,
    }
}

/// Whether `player` may use/wear `item` at all (class, race, level, proficiency).
///
/// upstream: `Player::CanUseItem`.
///
/// # Errors
/// Returns the `InventoryResult` code the client should display.
pub fn usable_by(player: &Player, item: &OwnedItem) -> Result<(), u8> {
    let class_bit = 1i32 << (i32::from(player.class) - 1);
    let race_bit = 1i32 << (i32::from(player.race) - 1);
    if item.allowable_class & class_bit == 0 || item.allowable_race & race_bit == 0 {
        return Err(fail::NEVER_USABLE);
    }
    // RequiredSkill: the line must be known at all (PROFICIENCY) and meet RequiredSkillRank (SKILL).
    if item.req_skill != 0 {
        match player
            .skills
            .iter()
            .find(|rank| rank.skill == item.req_skill)
        {
            None => return Err(fail::PROFICIENCY),
            Some(rank) if rank.value < item.req_skill_rank => return Err(fail::SKILL),
            Some(_) => {}
        }
    }
    if item.req_spell != 0 && !player.spells.contains(&item.req_spell) {
        return Err(fail::PROFICIENCY);
    }
    if item.required_level > player.level {
        return Err(fail::LEVEL);
    }
    // The item's implicit weapon/armor proficiency line must be trained at all. upstream:
    // CanUseItem(Item*) `GetSkill()` branch.
    if let Some(skill) = required_skill(item.item_class, item.item_subclass)
        && !player.skills.iter().any(|rank| rank.skill == skill)
    {
        return Err(fail::PROFICIENCY);
    }
    Ok(())
}

/// The Dual Wield passive spell every off-hand-capable class trains. upstream:
/// `Spell::EffectDualWield` sets `m_canDualWield`; this is the spell that carries that effect.
const SPELL_DUAL_WIELD: u32 = 674;

/// Whether `player` may wield a weapon in the off-hand. upstream: `Unit::CanDualWield`.
#[must_use]
pub fn can_dual_wield(player: &Player) -> bool {
    player.spells.contains(&SPELL_DUAL_WIELD)
}

/// Whether `item` may be stored inside a bag of the given container class/subclass. upstream:
/// `ItemCanGoIntoBag` — the plain backpack accepts anything; specialized bags only their family.
#[must_use]
pub fn item_can_go_into_bag(item: &OwnedItem, bag_class: u8, bag_subclass: u8) -> bool {
    /// `ITEM_CLASS_CONTAINER`.
    const CONTAINER: u8 = 1;
    /// `ITEM_CLASS_QUIVER`.
    const QUIVER: u8 = 11;
    match (bag_class, bag_subclass) {
        // Generic container: anything goes.
        (CONTAINER, 0) => true,
        // Soul / herb / enchanting / engineering bags accept only their BagFamily.
        (CONTAINER, 1) => item.bag_family == 3, // BAG_FAMILY_SOUL_SHARDS
        (CONTAINER, 2) => item.bag_family == 6, // BAG_FAMILY_HERBS
        (CONTAINER, 3) => item.bag_family == 7, // BAG_FAMILY_ENCHANTING_SUPP
        (CONTAINER, 4) => item.bag_family == 8, // BAG_FAMILY_ENGINEERING_SUPP
        // Quiver / ammo pouch accept only arrows / bullets.
        (QUIVER, 2) => item.bag_family == 1, // BAG_FAMILY_ARROWS
        (QUIVER, 3) => item.bag_family == 2, // BAG_FAMILY_BULLETS
        _ => false,
    }
}

/// How much of a `count`-sized acquisition of `entry` does NOT fit under the item's `MaxCount`
/// (`0` = it all fits, and `0` whenever `max_count` is `0`, which is upstream's "no maximum").
///
/// `skip` is upstream's `pItem`: the item being MOVED, which `GetItemCount` excludes so a pure
/// move/swap of an already-held stack never trips its own limit. A grant passes `None`.
///
/// The returned overflow is upstream's `*no_space_count`: `count + curcount - MaxCount`. Held stacks
/// are floored at one apiece (a zero-count row is a corrupt inventory, never a free copy).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_CanTakeMoreSimilarItems` (:8640) over
/// `Player::GetItemCount(entry, /*inBankAlso*/ true, pItem)` (:8258)
#[must_use]
pub fn similar_item_overflow(
    player: &Player,
    entry: u32,
    count: u32,
    max_count: u32,
    skip: Option<shared::ObjectGuid>,
) -> u32 {
    if max_count == 0 {
        return 0;
    }
    let held: u32 = player
        .items
        .iter()
        .filter(|other| Some(other.guid) != skip && other.entry == entry)
        .map(|other| other.count.max(1))
        .sum();
    (held + count).saturating_sub(max_count)
}

/// The unique-equipped + `MaxCount` carry limits for `item` (counting the player's other copies).
///
/// upstream: `Player::CanEquipUniqueItem` (`ITEM_FLAG_UNIQUE_EQUIPPABLE`) and
/// `Player::_CanTakeMoreSimilarItems` (`MaxCount`). `equipping` selects the equip-only
/// unique-equipped gate; the count limit applies to both store and equip.
///
/// # Errors
/// `EQUIP_ERR_ITEM_CANT_BE_EQUIPPED` for a second unique-equipped copy, or
/// `EQUIP_ERR_CANT_CARRY_MORE_OF_THIS` when the stack would exceed `MaxCount`.
pub fn carry_limits(player: &Player, item: &OwnedItem, equipping: bool) -> Result<(), u8> {
    /// `ITEM_FLAG_UNIQUE_EQUIPPABLE`.
    const UNIQUE_EQUIPPABLE: u32 = 0x0008_0000;
    if equipping && item.flags & UNIQUE_EQUIPPABLE != 0 {
        let already_equipped = player.items.iter().any(|other| {
            other.guid != item.guid
                && other.entry == item.entry
                && other.bag == BUILTIN_BAG
                && other.slot <= LAST_EQUIPMENT_SLOT
        });
        if already_equipped {
            return Err(fail::CANT_BE_EQUIPPED);
        }
    }
    if similar_item_overflow(
        player,
        item.entry,
        item.count.max(1),
        item.max_count,
        Some(item.guid),
    ) > 0
    {
        return Err(fail::TOO_MANY);
    }
    Ok(())
}

/// How many keyring slots the 1.12 client actually draws for a player of `level` — the ceiling
/// `_CanStoreItem` free-places keys within (the merge arm scans the full 16 regardless).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetMaxKeyringClientSize` (:11185) over
/// the `LevelUpKeyringSize` table (:145) — 4 through level 39, 8 through 49, 12 through 69, and the
/// full [`KEYRING_START`]..[`KEYRING_END`] span for an out-of-band (GM) level.
#[must_use]
pub fn max_keyring_client_size(level: u8) -> u8 {
    /// Slots per level decade. upstream: `LevelUpKeyringSize`.
    const LEVEL_UP_KEYRING_SIZE: [u8; 7] = [4, 4, 4, 4, 8, 12, 12];
    /// `DEFAULT_MAX_LEVEL`. upstream: DBCStructure.h.
    const DEFAULT_MAX_LEVEL: u8 = 60;
    if level > DEFAULT_MAX_LEVEL {
        return KEYRING_END - KEYRING_START;
    }
    LEVEL_UP_KEYRING_SIZE
        .get(usize::from(level / 10))
        .copied()
        .unwrap_or(KEYRING_END - KEYRING_START)
}

/// Whether `item` may sit in built-in `slot` (ignoring occupancy, two-hand rules, and
/// bank-bag-slot purchases — the caller gates those).
#[must_use]
pub fn fits_slot(item: &OwnedItem, slot: u8) -> bool {
    match slot {
        0..=LAST_EQUIPMENT_SLOT => match slot_kind(item.inventory_type) {
            SlotKind::Equip(candidates) => candidates.contains(&slot),
            SlotKind::Bag | SlotKind::Backpack => false,
        },
        FIRST_BAG_SLOT..=LAST_BAG_SLOT => slot_kind(item.inventory_type) == SlotKind::Bag,
        BACKPACK_START..BACKPACK_END | BANK_ITEM_START..BANK_ITEM_END => true,
        BANK_BAG_START..BANK_BAG_END => slot_kind(item.inventory_type) == SlotKind::Bag,
        // The keyring holds only key-family items. upstream: Player::CanStoreItem's
        // IsKeyringSlot gate on `ItemPrototype.BagFamily == BAG_FAMILY_KEYS`.
        KEYRING_START..KEYRING_END => item.bag_family == BAG_FAMILY_KEYS,
        _ => false,
    }
}

/// Whether the built-in bag's own storing condition refuses `item` at `slot`: a non-key-family
/// item into the keyring, or any item into a buyback slot or past `PLAYER_SLOT_END` ("prevent
/// cheating"). Each is `EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG2` naming the built-in bag.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_CanStoreItem_InSpecificSlot` (the
/// `INVENTORY_SLOT_BAG_0` arm)
#[must_use]
pub fn refuses_into_builtin_storage_slot(item: &OwnedItem, slot: u8) -> bool {
    /// `BUYBACK_SLOT_START`.
    const BUYBACK_START: u8 = 69;
    /// `BUYBACK_SLOT_END`.
    const BUYBACK_END: u8 = 81;
    /// `PLAYER_SLOT_END`.
    const PLAYER_SLOT_END: u8 = 118;
    ((KEYRING_START..KEYRING_END).contains(&slot) && item.bag_family != BAG_FAMILY_KEYS)
        || (BUYBACK_START..BUYBACK_END).contains(&slot)
        || slot >= PLAYER_SLOT_END
}

/// Whether an item routed to the ranged slot is a relic subclass usable by `class`.
/// Ordinary ranged, thrown, and ranged-right items are unaffected.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ViableEquipSlots` (`INVTYPE_RELIC`).
#[must_use]
pub fn relic_usable_by_class(class: u8, item: &OwnedItem) -> bool {
    if item.inventory_type != 28 {
        return true;
    }
    matches!(
        (item.item_subclass, class),
        (7, 2) | (8, 11) | (9, 7) | (0, 9)
    )
}

/// The two-hand exclusion: a two-hander needs an empty off-hand, and nothing can occupy the
/// off-hand while a two-hander is wielded.
///
/// upstream: `Player::CanEquipItem` (the `INVTYPE_2HWEAPON` cases).
///
/// # Errors
/// Returns `EQUIP_ERR_CANT_EQUIP_WITH_TWOHANDED` when the rule is violated.
pub fn two_hand_rule(player: &Player, _item: &OwnedItem, dst_slot: u8) -> Result<(), u8> {
    let equipped_in = |slot: u8| {
        player
            .items
            .iter()
            .find(|other| other.bag == BUILTIN_BAG && other.slot == slot)
    };
    // A two-hander into the main hand is allowed even with an occupied off-hand: the caller
    // auto-unequips the off-hand to a free slot (or fails for lack of room). upstream:
    // Player::SwapItem → AutoUnequipOffhandIfNeed (the CanEquipItem check itself succeeds).
    if dst_slot == SLOT_OFF_HAND
        && equipped_in(SLOT_MAIN_HAND).is_some_and(|main| main.inventory_type == INVTYPE_TWO_HAND)
    {
        return Err(fail::TWO_HANDED);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::SkillRank;

    #[test]
    fn slots_match_their_inventory_types() {
        assert_eq!(
            slot_kind(17),
            SlotKind::Equip(&[15]),
            "two-handers main-hand"
        );
        assert_eq!(slot_kind(18), SlotKind::Bag);
        assert_eq!(slot_kind(0), SlotKind::Backpack, "non-equipment is carried");
    }

    #[test]
    fn relic_subclasses_accept_only_their_viable_class() {
        let relic = |subclass| {
            let mut item = OwnedItem::test_dummy(1);
            item.inventory_type = 28;
            item.item_subclass = subclass;
            item
        };

        assert!(relic_usable_by_class(2, &relic(7)), "paladin libram");
        assert!(relic_usable_by_class(11, &relic(8)), "druid idol");
        assert!(relic_usable_by_class(7, &relic(9)), "shaman totem");
        assert!(relic_usable_by_class(9, &relic(0)), "warlock misc relic");
        assert!(
            !relic_usable_by_class(1, &relic(7)),
            "warrior refuses libram"
        );
        assert!(!relic_usable_by_class(2, &relic(8)), "paladin refuses idol");
        assert!(
            !relic_usable_by_class(9, &relic(9)),
            "warlock refuses totem"
        );
    }

    #[test]
    fn ordinary_ranged_items_keep_their_existing_class_behavior() {
        let mut bow = OwnedItem::test_dummy(1);
        bow.inventory_type = 15;
        bow.item_subclass = 2;

        assert!(relic_usable_by_class(1, &bow));
        assert!(fits_slot(&bow, SLOT_RANGED));
    }

    #[test]
    fn armor_requires_its_proficiency_line() {
        assert_eq!(required_skill(4, 2), Some(414), "leather");
        assert_eq!(
            required_skill(4, 0),
            None,
            "misc armor (rings) is skill-free"
        );
        assert_eq!(required_skill(2, 15), Some(173), "daggers");
    }

    /// Fist weapons are the one case where the equip gate and the skill-up table disagree, and
    /// upstream says so in a comment: "Fist weapons use unarmed skill calculations, but we must
    /// query fist weapon skill presence to use this item" (`Player.cpp:9856`). So `CanUseItem`
    /// tests `SKILL_FIST_WEAPONS` 473 while every swing still trains `SKILL_UNARMED` 162.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseItem(Item*)` (:9855-9861) over
    /// classic/src/game/Entities/Item.cpp `Item::GetSkill` (:577-584)
    #[test]
    fn a_fist_weapon_is_gated_on_473_but_still_trains_162() {
        // Assert: the equip/auction gate asks for the fist-weapon line...
        assert_eq!(
            required_skill(2, 13),
            Some(473),
            "CanUseItem overrides fist to SKILL_FIST_WEAPONS"
        );
        // ...while the skill-up and melee path keeps unarmed, which is what actually rises.
        assert_eq!(
            crate::combat::weapon_skill_id(2, 13),
            162,
            "Item::GetSkill still answers SKILL_UNARMED for fist"
        );
        // The override is subclass-specific: its neighbours must be untouched.
        assert_eq!(required_skill(2, 15), Some(173), "daggers unaffected");
        assert_eq!(required_skill(2, 17), Some(253), "spears unaffected");
    }

    #[test]
    fn required_skill_rank_blocks_below_the_threshold() {
        // Arrange: an item needing 100 in skill line 333 (enchanting), player has only 50.
        let player = {
            let mut p = Player::test_dummy();
            p.skills.push(SkillRank {
                skill: 333,
                value: 50,
                max: 75,
                temp_bonus: 0,
                perm_bonus: 0,
            });
            p
        };
        let item = {
            let mut i = OwnedItem::test_dummy(1);
            i.req_skill = 333;
            i.req_skill_rank = 100;
            i
        };

        // Act
        let result = usable_by(&player, &item);

        // Assert
        assert_eq!(result, Err(fail::SKILL));
    }

    /// A fishing pole's implicit proficiency is Fishing (356), not Unarmed: a character who knows
    /// Unarmed but not Fishing cannot equip one. upstream: classic/src/game/Entities/Item.cpp
    /// `Item::GetSkill` (:560-569, subclass 20 → `SKILL_FISHING`) and
    /// classic/src/game/Entities/Player.cpp `Player::CanUseItem` (:9800-9806).
    #[test]
    fn a_fishing_pole_needs_the_fishing_skill() {
        // Arrange: Unarmed known, Fishing not; item 6256 Fishing Pole (class 2, subclass 20).
        let player = {
            let mut p = Player::test_dummy();
            p.skills.push(SkillRank {
                skill: 162,
                value: 1,
                max: 5,
                temp_bonus: 0,
                perm_bonus: 0,
            });
            p
        };
        let pole = {
            let mut i = OwnedItem::test_dummy(1);
            i.entry = 6256;
            i.item_class = 2;
            i.item_subclass = 20;
            i
        };

        // Act + Assert
        assert_eq!(usable_by(&player, &pole), Err(fail::PROFICIENCY));
        let angler = {
            let mut p = player.clone();
            p.skills.push(SkillRank {
                skill: 356,
                value: 1,
                max: 75,
                temp_bonus: 0,
                perm_bonus: 0,
            });
            p
        };
        assert_eq!(usable_by(&angler, &pole), Ok(()), "an angler may wield it");
    }

    /// The `Item::GetSkill` table's empty weapon slots (9, 11, 12, 14 — Miscellaneous among them)
    /// gate nothing: `CanUseItem` only tests a skill it got back, so even a character who knows no
    /// weapon line at all may hold one. upstream: classic/src/game/Entities/Item.cpp
    /// `Item::GetSkill` (`item_weapon_skills`'s literal `0`s) and
    /// classic/src/game/Entities/Player.cpp `Player::CanUseItem` (`if (uint32 skill = ...)`).
    #[test]
    fn an_empty_weapon_skill_slot_gates_nothing() {
        for subclass in [9, 11, 12, 14] {
            assert_eq!(required_skill(2, subclass), None, "subclass {subclass}");
        }
    }

    #[test]
    fn required_spell_must_be_known() {
        // Arrange: item gated on a spell the player does not know.
        let player = Player::test_dummy();
        let item = {
            let mut i = OwnedItem::test_dummy(1);
            i.req_spell = 9999;
            i
        };

        // Act + Assert
        assert_eq!(usable_by(&player, &item), Err(fail::PROFICIENCY));
    }

    #[test]
    fn unique_equipped_rejects_a_second_equipped_copy() {
        // Arrange: a unique-equipped trinket already worn, attempting to equip another of the entry.
        let item = {
            let mut i = OwnedItem::test_dummy(7);
            i.entry = 42;
            i.flags = 0x0008_0000; // ITEM_FLAG_UNIQUE_EQUIPPABLE
            i.inventory_type = 12; // trinket
            i
        };
        let worn = {
            let mut w = OwnedItem::test_dummy(8);
            w.entry = 42;
            w.flags = 0x0008_0000;
            w.bag = BUILTIN_BAG;
            w.slot = 13; // trinket slot (equipped)
            w
        };
        let player = {
            let mut p = Player::test_dummy();
            p.items.push(worn);
            p
        };

        // Act + Assert
        assert_eq!(
            carry_limits(&player, &item, true),
            Err(fail::CANT_BE_EQUIPPED)
        );
        // Storing (not equipping) the same item is allowed — the unique gate is equip-only.
        assert_eq!(carry_limits(&player, &item, false), Ok(()));
    }

    #[test]
    fn max_count_caps_the_total_held() {
        // Arrange: a MaxCount=1 token already held once; acquiring a second would exceed it.
        let held = {
            let mut h = OwnedItem::test_dummy(8);
            h.entry = 99;
            h.max_count = 1;
            h
        };
        let incoming = {
            let mut i = OwnedItem::test_dummy(9);
            i.entry = 99;
            i.max_count = 1;
            i
        };
        let player = {
            let mut p = Player::test_dummy();
            p.items.push(held);
            p
        };

        // Act + Assert: a second copy is refused; moving the already-held one is not.
        assert_eq!(carry_limits(&player, &incoming, false), Err(fail::TOO_MANY));
        assert_eq!(carry_limits(&player, &held, false), Ok(()));
    }

    #[test]
    fn keyring_accepts_only_key_family_items() {
        // Arrange: a key (BagFamily 9) and a non-key item.
        let key = {
            let mut k = OwnedItem::test_dummy(0);
            k.bag_family = BAG_FAMILY_KEYS;
            k
        };
        let potion = OwnedItem::test_dummy(0);

        // Act + Assert: a key fits a keyring slot; a non-key does not; the backpack takes both.
        assert!(
            fits_slot(&key, KEYRING_START),
            "key into first keyring slot"
        );
        assert!(
            fits_slot(&key, KEYRING_END - 1),
            "key into last keyring slot"
        );
        assert!(!fits_slot(&potion, KEYRING_START), "non-key rejected");
        assert!(
            fits_slot(&potion, BACKPACK_START),
            "backpack takes anything"
        );
    }

    #[test]
    fn soul_bag_accepts_only_shards() {
        // Arrange: a soul shard (BagFamily 3) and a plain item, against a soul container (1/1).
        let shard = {
            let mut s = OwnedItem::test_dummy(1);
            s.bag_family = 3;
            s
        };
        let junk = OwnedItem::test_dummy(2);

        // Act + Assert
        assert!(item_can_go_into_bag(&shard, 1, 1), "shard into soul bag");
        assert!(!item_can_go_into_bag(&junk, 1, 1), "junk rejected");
        assert!(
            item_can_go_into_bag(&junk, 1, 0),
            "generic bag takes anything"
        );
    }

    #[test]
    fn dual_wield_requires_the_passive() {
        // Arrange
        let mut player = Player::test_dummy();
        assert!(!can_dual_wield(&player));

        // Act
        player.spells.push(674);

        // Assert
        assert!(can_dual_wield(&player));
    }
}
