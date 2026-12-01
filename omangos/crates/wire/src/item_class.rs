//! The item class/sub-class pair as the 1.12 client reads it.
//!
//! `wow_world_base`'s `ItemClassAndSubClass` enumerates only a subset of the real vanilla matrix —
//! Trade Goods stops at `Device` (subclass 3), Miscellaneous has only `Junk` (subclass 0) — so an
//! item query for a Herb trade good (e.g. Fadeleaf, 7/9) or a Pet/Mount/Holiday misc item makes its
//! `TryFrom<u64>` fail. In `SMSG_ITEM_QUERY_SINGLE_RESPONSE` that error dropped the player's
//! connection. This is our own complete copy of that enum (gtker's variants plus the ones it omits),
//! used to serialize the field ourselves.
//!
//! The wire form is a single `u64` whose low 32 bits are the class and high 32 bits the sub-class
//! (both little-endian, so on the wire it is `class: u32` then `sub_class: u32`). upstream:
//! `Item.dbc`/`item_template.{class,subclass}` and `ItemPrototype` in the C++ reference.

/// A vanilla item's combined class and sub-class. The sub-class meaning depends on the class, so —
/// like the reference and like gtker — the two fields are modelled as one enum. Covers the full
/// 1.12.1 matrix; [`Self::wire_value`] still encodes correctly for any pair, even one not named here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ItemClassAndSubClass {
    // Class 0 — Consumable. (The client only distinguishes sub-class 0 here; the query forces it.)
    Consumable,
    CheeseOrBreadObsolete,
    LiquidObsolete,
    // Class 1 — Container.
    Bag,
    SoulBag,
    HerbBag,
    EnchantingBag,
    EngineeringBag,
    // Class 2 — Weapon.
    OneHandedAxe,
    TwoHandedAxe,
    Bow,
    Gun,
    OneHandedMace,
    TwoHandedMace,
    Polearm,
    OneHandedSword,
    TwoHandedSword,
    ObsoleteWeapon,
    Staff,
    OneHandedExotic,
    TwoHandedExotic,
    FistWeapon,
    MiscellaneousWeapon,
    Dagger,
    Thrown,
    Spear,
    Crossbow,
    Wand,
    FishingPole,
    // Class 3 — Jewelry (obsolete in vanilla).
    JewelryObsolete,
    // Class 4 — Armor.
    MiscellaneousArmor,
    ClothArmor,
    LeatherArmor,
    MailArmor,
    PlateArmor,
    BucklerObsolete,
    Shield,
    Libram,
    Idol,
    Totem,
    // Class 5 — Reagent.
    Reagent,
    // Class 6 — Projectile.
    WandObsolete,
    BoltObsolete,
    Arrow,
    Bullet,
    ThrownObsolete,
    // Class 7 — Trade Goods. gtker stops after `DeviceTradeGood`; the rest are ours.
    TradeGood,
    PartTradeGood,
    ExplosiveTradeGood,
    DeviceTradeGood,
    JewelcraftingTradeGood,
    ClothTradeGood,
    LeatherTradeGood,
    MetalAndStoneTradeGood,
    MeatTradeGood,
    HerbTradeGood,
    ElementalTradeGood,
    OtherTradeGood,
    EnchantingTradeGood,
    // Class 8 — Generic (obsolete).
    GenericObsolete,
    // Class 9 — Recipe.
    Book,
    LeatherworkingRecipe,
    TailoringRecipe,
    EngineeringRecipe,
    BlacksmithingRecipe,
    CookingRecipe,
    AlchemyRecipe,
    FirstAidRecipe,
    EnchantingRecipe,
    FishingRecipe,
    // Class 10 — Money (obsolete).
    MoneyObsolete,
    // Class 11 — Quiver.
    QuiverObsolete,
    QuiverObsolete1,
    Quiver,
    AmmoPouch,
    // Class 12 — Quest.
    Quest,
    // Class 13 — Key.
    Key,
    Lockpick,
    // Class 14 — Permanent.
    Permanent,
    // Class 15 — Miscellaneous. gtker has only `Junk`; the rest are ours.
    Junk,
    MiscReagent,
    MiscPet,
    MiscHoliday,
    MiscOther,
    MiscMount,
}

impl ItemClassAndSubClass {
    /// Every modelled variant, the single source of truth behind [`Self::from_int`].
    pub const ALL: [Self; 85] = [
        Self::Consumable,
        Self::CheeseOrBreadObsolete,
        Self::LiquidObsolete,
        Self::Bag,
        Self::SoulBag,
        Self::HerbBag,
        Self::EnchantingBag,
        Self::EngineeringBag,
        Self::OneHandedAxe,
        Self::TwoHandedAxe,
        Self::Bow,
        Self::Gun,
        Self::OneHandedMace,
        Self::TwoHandedMace,
        Self::Polearm,
        Self::OneHandedSword,
        Self::TwoHandedSword,
        Self::ObsoleteWeapon,
        Self::Staff,
        Self::OneHandedExotic,
        Self::TwoHandedExotic,
        Self::FistWeapon,
        Self::MiscellaneousWeapon,
        Self::Dagger,
        Self::Thrown,
        Self::Spear,
        Self::Crossbow,
        Self::Wand,
        Self::FishingPole,
        Self::JewelryObsolete,
        Self::MiscellaneousArmor,
        Self::ClothArmor,
        Self::LeatherArmor,
        Self::MailArmor,
        Self::PlateArmor,
        Self::BucklerObsolete,
        Self::Shield,
        Self::Libram,
        Self::Idol,
        Self::Totem,
        Self::Reagent,
        Self::WandObsolete,
        Self::BoltObsolete,
        Self::Arrow,
        Self::Bullet,
        Self::ThrownObsolete,
        Self::TradeGood,
        Self::PartTradeGood,
        Self::ExplosiveTradeGood,
        Self::DeviceTradeGood,
        Self::JewelcraftingTradeGood,
        Self::ClothTradeGood,
        Self::LeatherTradeGood,
        Self::MetalAndStoneTradeGood,
        Self::MeatTradeGood,
        Self::HerbTradeGood,
        Self::ElementalTradeGood,
        Self::OtherTradeGood,
        Self::EnchantingTradeGood,
        Self::GenericObsolete,
        Self::Book,
        Self::LeatherworkingRecipe,
        Self::TailoringRecipe,
        Self::EngineeringRecipe,
        Self::BlacksmithingRecipe,
        Self::CookingRecipe,
        Self::AlchemyRecipe,
        Self::FirstAidRecipe,
        Self::EnchantingRecipe,
        Self::FishingRecipe,
        Self::MoneyObsolete,
        Self::QuiverObsolete,
        Self::QuiverObsolete1,
        Self::Quiver,
        Self::AmmoPouch,
        Self::Quest,
        Self::Key,
        Self::Lockpick,
        Self::Permanent,
        Self::Junk,
        Self::MiscReagent,
        Self::MiscPet,
        Self::MiscHoliday,
        Self::MiscOther,
        Self::MiscMount,
    ];

    /// The wire `u64`: `(sub_class << 32) | class`.
    #[must_use]
    pub const fn as_int(self) -> u64 {
        match self {
            Self::Consumable => 0x0,
            Self::CheeseOrBreadObsolete => 0x1_0000_0000,
            Self::LiquidObsolete => 0x2_0000_0000,
            Self::Bag => 0x1,
            Self::SoulBag => 0x1_0000_0001,
            Self::HerbBag => 0x2_0000_0001,
            Self::EnchantingBag => 0x3_0000_0001,
            Self::EngineeringBag => 0x4_0000_0001,
            Self::OneHandedAxe => 0x2,
            Self::TwoHandedAxe => 0x1_0000_0002,
            Self::Bow => 0x2_0000_0002,
            Self::Gun => 0x3_0000_0002,
            Self::OneHandedMace => 0x4_0000_0002,
            Self::TwoHandedMace => 0x5_0000_0002,
            Self::Polearm => 0x6_0000_0002,
            Self::OneHandedSword => 0x7_0000_0002,
            Self::TwoHandedSword => 0x8_0000_0002,
            Self::ObsoleteWeapon => 0x9_0000_0002,
            Self::Staff => 0xA_0000_0002,
            Self::OneHandedExotic => 0xB_0000_0002,
            Self::TwoHandedExotic => 0xC_0000_0002,
            Self::FistWeapon => 0xD_0000_0002,
            Self::MiscellaneousWeapon => 0xE_0000_0002,
            Self::Dagger => 0xF_0000_0002,
            Self::Thrown => 0x10_0000_0002,
            Self::Spear => 0x11_0000_0002,
            Self::Crossbow => 0x12_0000_0002,
            Self::Wand => 0x13_0000_0002,
            Self::FishingPole => 0x14_0000_0002,
            Self::JewelryObsolete => 0x3,
            Self::MiscellaneousArmor => 0x4,
            Self::ClothArmor => 0x1_0000_0004,
            Self::LeatherArmor => 0x2_0000_0004,
            Self::MailArmor => 0x3_0000_0004,
            Self::PlateArmor => 0x4_0000_0004,
            Self::BucklerObsolete => 0x5_0000_0004,
            Self::Shield => 0x6_0000_0004,
            Self::Libram => 0x7_0000_0004,
            Self::Idol => 0x8_0000_0004,
            Self::Totem => 0x9_0000_0004,
            Self::Reagent => 0x5,
            Self::WandObsolete => 0x6,
            Self::BoltObsolete => 0x1_0000_0006,
            Self::Arrow => 0x2_0000_0006,
            Self::Bullet => 0x3_0000_0006,
            Self::ThrownObsolete => 0x4_0000_0006,
            Self::TradeGood => 0x7,
            Self::PartTradeGood => 0x1_0000_0007,
            Self::ExplosiveTradeGood => 0x2_0000_0007,
            Self::DeviceTradeGood => 0x3_0000_0007,
            Self::JewelcraftingTradeGood => 0x4_0000_0007,
            Self::ClothTradeGood => 0x5_0000_0007,
            Self::LeatherTradeGood => 0x6_0000_0007,
            Self::MetalAndStoneTradeGood => 0x7_0000_0007,
            Self::MeatTradeGood => 0x8_0000_0007,
            Self::HerbTradeGood => 0x9_0000_0007,
            Self::ElementalTradeGood => 0xA_0000_0007,
            Self::OtherTradeGood => 0xB_0000_0007,
            Self::EnchantingTradeGood => 0xC_0000_0007,
            Self::GenericObsolete => 0x8,
            Self::Book => 0x9,
            Self::LeatherworkingRecipe => 0x1_0000_0009,
            Self::TailoringRecipe => 0x2_0000_0009,
            Self::EngineeringRecipe => 0x3_0000_0009,
            Self::BlacksmithingRecipe => 0x4_0000_0009,
            Self::CookingRecipe => 0x5_0000_0009,
            Self::AlchemyRecipe => 0x6_0000_0009,
            Self::FirstAidRecipe => 0x7_0000_0009,
            Self::EnchantingRecipe => 0x8_0000_0009,
            Self::FishingRecipe => 0x9_0000_0009,
            Self::MoneyObsolete => 0xA,
            Self::QuiverObsolete => 0xB,
            Self::QuiverObsolete1 => 0x1_0000_000B,
            Self::Quiver => 0x2_0000_000B,
            Self::AmmoPouch => 0x3_0000_000B,
            Self::Quest => 0xC,
            Self::Key => 0xD,
            Self::Lockpick => 0x1_0000_000D,
            Self::Permanent => 0xE,
            Self::Junk => 0xF,
            Self::MiscReagent => 0x1_0000_000F,
            Self::MiscPet => 0x2_0000_000F,
            Self::MiscHoliday => 0x3_0000_000F,
            Self::MiscOther => 0x4_0000_000F,
            Self::MiscMount => 0x5_0000_000F,
        }
    }

    /// The variant for a wire `u64`, or `None` if it is not a modelled pair.
    #[must_use]
    pub fn from_int(value: u64) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_int() == value)
    }

    /// The variant for a raw `(class, sub_class)`, or `None` if the pair is not modelled.
    #[must_use]
    pub fn from_class_subclass(class: u32, sub_class: u32) -> Option<Self> {
        Self::from_int((u64::from(sub_class) << 32) | u64::from(class))
    }

    /// The wire `u64` for a raw `(class, sub_class)`. Resolves through the enum so the modelled
    /// matrix stays the source of truth, but falls back to the raw packing for any pair we do not
    /// name — the client reads two plain `u32`s, so the bytes are correct either way and the query
    /// never fails on unexpected data.
    #[must_use]
    pub fn wire_value(class: u32, sub_class: u32) -> u64 {
        Self::from_class_subclass(class, sub_class).map_or_else(
            || (u64::from(sub_class) << 32) | u64::from(class),
            Self::as_int,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_int_round_trips_through_from_int() {
        for variant in ItemClassAndSubClass::ALL {
            assert_eq!(
                ItemClassAndSubClass::from_int(variant.as_int()),
                Some(variant)
            );
        }
    }

    #[test]
    fn every_modelled_variant_has_a_distinct_wire_value() {
        let mut seen = std::collections::HashSet::new();
        for variant in ItemClassAndSubClass::ALL {
            assert!(
                seen.insert(variant.as_int()),
                "duplicate wire value for {variant:?}"
            );
        }
    }

    #[test]
    fn names_the_trade_good_and_misc_pairs_gtker_drops() {
        // The exact gaps that disconnected the client: Fadeleaf (Trade Goods / Herb) and the
        // Pet/Mount/Holiday miscellaneous items.
        assert_eq!(ItemClassAndSubClass::wire_value(7, 9), 0x9_0000_0007);
        assert_eq!(
            ItemClassAndSubClass::from_class_subclass(7, 9),
            Some(ItemClassAndSubClass::HerbTradeGood)
        );
        assert_eq!(
            ItemClassAndSubClass::from_class_subclass(15, 5),
            Some(ItemClassAndSubClass::MiscMount)
        );
        // An unmodelled pair still encodes correctly rather than failing.
        assert_eq!(ItemClassAndSubClass::wire_value(7, 30), (30_u64 << 32) | 7);
    }
}
