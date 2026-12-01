//! `InventoryResult` — the `EQUIP_ERR_*` code that says why an item could not be moved, equipped,
//! bought or traded.
//!
//! A newtype over the wire byte rather than a closed enum, for the reason the `crates/wire`
//! migration exists: the field is an integer with an open value space.
//!
//! Generated from `Item.h` by `docs/porting/gen_equip_err.py`, which cross-checks the shared names
//! against `wow_world_base`'s own transcription before writing. The hand-written goldens live next
//! door in `equip_err_tests.rs`, NOT here: this file is overwritten by every generator run.
//!
//! upstream: classic/src/game/Entities/Item.h `enum InventoryResult`

/// Why an item operation was refused. `OK` (0) is the success arm.
///
/// upstream: classic/src/game/Entities/Item.h `enum InventoryResult`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InventoryResult(u8);

impl InventoryResult {
    /// The raw byte, for the packet builder.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// A code the reference's table does not name.
    #[must_use]
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }
}

impl InventoryResult {
    /// `EQUIP_ERR_OK`
    pub const OK: Self = Self(0);
    /// `EQUIP_ERR_CANT_EQUIP_LEVEL_I` — `ERR_CANT_EQUIP_LEVEL_I`
    pub const CANT_EQUIP_LEVEL_I: Self = Self(1);
    /// `EQUIP_ERR_CANT_EQUIP_SKILL` — `ERR_CANT_EQUIP_SKILL`
    pub const CANT_EQUIP_SKILL: Self = Self(2);
    /// `EQUIP_ERR_ITEM_DOESNT_GO_TO_SLOT` — `ERR_WRONG_SLOT`
    pub const ITEM_DOESNT_GO_TO_SLOT: Self = Self(3);
    /// `EQUIP_ERR_BAG_FULL` — `ERR_BAG_FULL`
    pub const BAG_FULL: Self = Self(4);
    /// `EQUIP_ERR_NONEMPTY_BAG_OVER_OTHER_BAG` — `ERR_BAG_IN_BAG`
    pub const NONEMPTY_BAG_OVER_OTHER_BAG: Self = Self(5);
    /// `EQUIP_ERR_CANT_TRADE_EQUIP_BAGS` — `ERR_TRADE_EQUIPPED_BAG`
    pub const CANT_TRADE_EQUIP_BAGS: Self = Self(6);
    /// `EQUIP_ERR_ONLY_AMMO_CAN_GO_HERE` — `ERR_AMMO_ONLY`
    pub const ONLY_AMMO_CAN_GO_HERE: Self = Self(7);
    /// `EQUIP_ERR_NO_REQUIRED_PROFICIENCY` — `ERR_PROFICIENCY_NEEDED`
    pub const NO_REQUIRED_PROFICIENCY: Self = Self(8);
    /// `EQUIP_ERR_NO_EQUIPMENT_SLOT_AVAILABLE` — `ERR_NO_SLOT_AVAILABLE`
    pub const NO_EQUIPMENT_SLOT_AVAILABLE: Self = Self(9);
    /// `EQUIP_ERR_YOU_CAN_NEVER_USE_THAT_ITEM` — `ERR_CANT_EQUIP_EVER`
    pub const YOU_CAN_NEVER_USE_THAT_ITEM: Self = Self(10);
    /// `EQUIP_ERR_YOU_CAN_NEVER_USE_THAT_ITEM2` — `ERR_CANT_EQUIP_EVER`
    pub const YOU_CAN_NEVER_USE_THAT_ITEM2: Self = Self(11);
    /// `EQUIP_ERR_NO_EQUIPMENT_SLOT_AVAILABLE2` — `ERR_NO_SLOT_AVAILABLE`
    pub const NO_EQUIPMENT_SLOT_AVAILABLE2: Self = Self(12);
    /// `EQUIP_ERR_CANT_EQUIP_WITH_TWOHANDED` — `ERR_2HANDED_EQUIPPED`
    pub const CANT_EQUIP_WITH_TWOHANDED: Self = Self(13);
    /// `EQUIP_ERR_CANT_DUAL_WIELD` — `ERR_2HSKILLNOTFOUND`
    pub const CANT_DUAL_WIELD: Self = Self(14);
    /// `EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG` — `ERR_WRONG_BAG_TYPE`
    pub const ITEM_DOESNT_GO_INTO_BAG: Self = Self(15);
    /// `EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG2` — `ERR_WRONG_BAG_TYPE`
    pub const ITEM_DOESNT_GO_INTO_BAG2: Self = Self(16);
    /// `EQUIP_ERR_CANT_CARRY_MORE_OF_THIS` — `ERR_ITEM_MAX_COUNT`
    pub const CANT_CARRY_MORE_OF_THIS: Self = Self(17);
    /// `EQUIP_ERR_NO_EQUIPMENT_SLOT_AVAILABLE3` — `ERR_NO_SLOT_AVAILABLE`
    pub const NO_EQUIPMENT_SLOT_AVAILABLE3: Self = Self(18);
    /// `EQUIP_ERR_ITEM_CANT_STACK` — `ERR_CANT_STACK`
    pub const ITEM_CANT_STACK: Self = Self(19);
    /// `EQUIP_ERR_ITEM_CANT_BE_EQUIPPED` — `ERR_NOT_EQUIPPABLE`
    pub const ITEM_CANT_BE_EQUIPPED: Self = Self(20);
    /// `EQUIP_ERR_ITEMS_CANT_BE_SWAPPED` — `ERR_CANT_SWAP`
    pub const ITEMS_CANT_BE_SWAPPED: Self = Self(21);
    /// `EQUIP_ERR_SLOT_IS_EMPTY` — `ERR_SLOT_EMPTY`
    pub const SLOT_IS_EMPTY: Self = Self(22);
    /// `EQUIP_ERR_ITEM_NOT_FOUND` — `ERR_ITEM_NOT_FOUND`
    pub const ITEM_NOT_FOUND: Self = Self(23);
    /// `EQUIP_ERR_CANT_DROP_SOULBOUND` — `ERR_DROP_BOUND_ITEM`
    pub const CANT_DROP_SOULBOUND: Self = Self(24);
    /// `EQUIP_ERR_OUT_OF_RANGE` — `ERR_OUT_OF_RANGE`
    pub const OUT_OF_RANGE: Self = Self(25);
    /// `EQUIP_ERR_TRIED_TO_SPLIT_MORE_THAN_COUNT` — `ERR_TOO_FEW_TO_SPLIT`
    pub const TRIED_TO_SPLIT_MORE_THAN_COUNT: Self = Self(26);
    /// `EQUIP_ERR_COULDNT_SPLIT_ITEMS` — `ERR_SPLIT_FAILED`
    pub const COULDNT_SPLIT_ITEMS: Self = Self(27);
    /// `EQUIP_ERR_MISSING_REAGENT` — `ERR_SPELL_FAILED_REAGENTS_GENERIC`
    pub const MISSING_REAGENT: Self = Self(28);
    /// `EQUIP_ERR_NOT_ENOUGH_MONEY` — `ERR_NOT_ENOUGH_MONEY`
    pub const NOT_ENOUGH_MONEY: Self = Self(29);
    /// `EQUIP_ERR_NOT_A_BAG` — `ERR_NOT_A_BAG`
    pub const NOT_A_BAG: Self = Self(30);
    /// `EQUIP_ERR_CAN_ONLY_DO_WITH_EMPTY_BAGS` — `ERR_DESTROY_NONEMPTY_BAG`
    pub const CAN_ONLY_DO_WITH_EMPTY_BAGS: Self = Self(31);
    /// `EQUIP_ERR_DONT_OWN_THAT_ITEM` — `ERR_NOT_OWNER`
    pub const DONT_OWN_THAT_ITEM: Self = Self(32);
    /// `EQUIP_ERR_CAN_EQUIP_ONLY1_QUIVER` — `ERR_ONLY_ONE_QUIVER`
    pub const CAN_EQUIP_ONLY1_QUIVER: Self = Self(33);
    /// `EQUIP_ERR_MUST_PURCHASE_THAT_BAG_SLOT` — `ERR_NO_BANK_SLOT`
    pub const MUST_PURCHASE_THAT_BAG_SLOT: Self = Self(34);
    /// `EQUIP_ERR_TOO_FAR_AWAY_FROM_BANK` — `ERR_NO_BANK_HERE`
    pub const TOO_FAR_AWAY_FROM_BANK: Self = Self(35);
    /// `EQUIP_ERR_ITEM_LOCKED` — `ERR_ITEM_LOCKED`
    pub const ITEM_LOCKED: Self = Self(36);
    /// `EQUIP_ERR_YOU_ARE_STUNNED` — `ERR_GENERIC_STUNNED`
    pub const YOU_ARE_STUNNED: Self = Self(37);
    /// `EQUIP_ERR_YOU_ARE_DEAD` — `ERR_PLAYER_DEAD`
    pub const YOU_ARE_DEAD: Self = Self(38);
    /// `EQUIP_ERR_CANT_DO_RIGHT_NOW` — `ERR_CLIENT_LOCKED_OUT`
    pub const CANT_DO_RIGHT_NOW: Self = Self(39);
    /// `EQUIP_ERR_INT_BAG_ERROR` — `ERR_INTERNAL_BAG_ERROR`
    pub const INT_BAG_ERROR: Self = Self(40);
    /// `EQUIP_ERR_CAN_EQUIP_ONLY1_BOLT` — `ERR_ONLY_ONE_BOLT`
    pub const CAN_EQUIP_ONLY1_BOLT: Self = Self(41);
    /// `EQUIP_ERR_CAN_EQUIP_ONLY1_AMMOPOUCH` — `ERR_ONLY_ONE_AMMO`
    pub const CAN_EQUIP_ONLY1_AMMOPOUCH: Self = Self(42);
    /// `EQUIP_ERR_STACKABLE_CANT_BE_WRAPPED` — `ERR_CANT_WRAP_STACKABLE`
    pub const STACKABLE_CANT_BE_WRAPPED: Self = Self(43);
    /// `EQUIP_ERR_EQUIPPED_CANT_BE_WRAPPED` — `ERR_CANT_WRAP_EQUIPPED`
    pub const EQUIPPED_CANT_BE_WRAPPED: Self = Self(44);
    /// `EQUIP_ERR_WRAPPED_CANT_BE_WRAPPED` — `ERR_CANT_WRAP_WRAPPED`
    pub const WRAPPED_CANT_BE_WRAPPED: Self = Self(45);
    /// `EQUIP_ERR_BOUND_CANT_BE_WRAPPED` — `ERR_CANT_WRAP_BOUND`
    pub const BOUND_CANT_BE_WRAPPED: Self = Self(46);
    /// `EQUIP_ERR_UNIQUE_CANT_BE_WRAPPED` — `ERR_CANT_WRAP_UNIQUE`
    pub const UNIQUE_CANT_BE_WRAPPED: Self = Self(47);
    /// `EQUIP_ERR_BAGS_CANT_BE_WRAPPED` — `ERR_CANT_WRAP_BAGS`
    pub const BAGS_CANT_BE_WRAPPED: Self = Self(48);
    /// `EQUIP_ERR_ALREADY_LOOTED` — `ERR_LOOT_GONE`
    pub const ALREADY_LOOTED: Self = Self(49);
    /// `EQUIP_ERR_INVENTORY_FULL` — `ERR_INV_FULL`
    pub const INVENTORY_FULL: Self = Self(50);
    /// `EQUIP_ERR_BANK_FULL` — `ERR_BAG_FULL`
    pub const BANK_FULL: Self = Self(51);
    /// `EQUIP_ERR_ITEM_IS_CURRENTLY_SOLD_OUT` — `ERR_VENDOR_SOLD_OUT`
    pub const ITEM_IS_CURRENTLY_SOLD_OUT: Self = Self(52);
    /// `EQUIP_ERR_BAG_FULL3` — `ERR_BAG_FULL`
    pub const BAG_FULL3: Self = Self(53);
    /// `EQUIP_ERR_ITEM_NOT_FOUND2` — `ERR_ITEM_NOT_FOUND`
    pub const ITEM_NOT_FOUND2: Self = Self(54);
    /// `EQUIP_ERR_ITEM_CANT_STACK2` — `ERR_CANT_STACK`
    pub const ITEM_CANT_STACK2: Self = Self(55);
    /// `EQUIP_ERR_BAG_FULL4` — `ERR_BAG_FULL`
    pub const BAG_FULL4: Self = Self(56);
    /// `EQUIP_ERR_ITEM_SOLD_OUT` — `ERR_VENDOR_SOLD_OUT`
    pub const ITEM_SOLD_OUT: Self = Self(57);
    /// `EQUIP_ERR_OBJECT_IS_BUSY` — `ERR_OBJECT_IS_BUSY`
    pub const OBJECT_IS_BUSY: Self = Self(58);
    /// `EQUIP_ERR_NONE` — `ERR_CANT_BE_DISENCHANTED`
    pub const NONE: Self = Self(59);
    /// `EQUIP_ERR_NOT_IN_COMBAT` — `ERR_NOT_IN_COMBAT`
    pub const NOT_IN_COMBAT: Self = Self(60);
    /// `EQUIP_ERR_NOT_WHILE_DISARMED` — `ERR_NOT_WHILE_DISARMED`
    pub const NOT_WHILE_DISARMED: Self = Self(61);
    /// `EQUIP_ERR_BAG_FULL6` — `ERR_BAG_FULL`
    pub const BAG_FULL6: Self = Self(62);
    /// `EQUIP_ERR_CANT_EQUIP_RANK` — `ERR_CANT_EQUIP_RANK`
    pub const CANT_EQUIP_RANK: Self = Self(63);
    /// `EQUIP_ERR_CANT_EQUIP_REPUTATION` — `ERR_CANT_EQUIP_REPUTATION`
    pub const CANT_EQUIP_REPUTATION: Self = Self(64);
    /// `EQUIP_ERR_TOO_MANY_SPECIAL_BAGS` — `ERR_TOO_MANY_SPECIAL_BAGS`
    pub const TOO_MANY_SPECIAL_BAGS: Self = Self(65);
    /// `EQUIP_ERR_LOOT_CANT_LOOT_THAT_NOW` — `ERR_LOOT_CANT_LOOT_THAT_NOW`
    pub const LOOT_CANT_LOOT_THAT_NOW: Self = Self(66);
}
