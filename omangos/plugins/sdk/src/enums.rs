//! Typed domain enums, so plugin authors write `Slot::Head` and `Class::Hunter` instead of
//! magic numbers. Values are the vanilla 1.12 client/server constants (`CLASS_*`,
//! `EQUIPMENT_SLOT_*`, `GOSSIP_ICON_*`); the host speaks the same integers over the WIT.
//!
//! These are deliberately plain (not `#[non_exhaustive]`) closed sets so authors can match
//! exhaustively, matching the design's worked example. Expansion growth (Death Knight, etc.) is
//! selected at compile time via the plugin's expansion feature, not by widening these at runtime.

/// A player class. upstream: `Classes` (`CLASS_*`) / `ChrClasses.dbc` ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// `CLASS_WARRIOR` (1).
    Warrior,
    /// `CLASS_PALADIN` (2).
    Paladin,
    /// `CLASS_HUNTER` (3).
    Hunter,
    /// `CLASS_ROGUE` (4).
    Rogue,
    /// `CLASS_PRIEST` (5).
    Priest,
    /// `CLASS_DEATH_KNIGHT` (6) — Wrath; absent on a vanilla core.
    DeathKnight,
    /// `CLASS_SHAMAN` (7).
    Shaman,
    /// `CLASS_MAGE` (8).
    Mage,
    /// `CLASS_WARLOCK` (9).
    Warlock,
    /// `CLASS_DRUID` (11).
    Druid,
}

impl Class {
    /// The numeric class id the host uses.
    #[must_use]
    pub fn id(self) -> u8 {
        match self {
            Self::Warrior => 1,
            Self::Paladin => 2,
            Self::Hunter => 3,
            Self::Rogue => 4,
            Self::Priest => 5,
            Self::DeathKnight => 6,
            Self::Shaman => 7,
            Self::Mage => 8,
            Self::Warlock => 9,
            Self::Druid => 11,
        }
    }

    /// Parses a host class id, or `None` for an unused/invalid id (6 and 10 are unused on
    /// vanilla; 0 is "no class").
    #[must_use]
    pub fn from_id(id: u8) -> Option<Self> {
        Some(match id {
            1 => Self::Warrior,
            2 => Self::Paladin,
            3 => Self::Hunter,
            4 => Self::Rogue,
            5 => Self::Priest,
            6 => Self::DeathKnight,
            7 => Self::Shaman,
            8 => Self::Mage,
            9 => Self::Warlock,
            11 => Self::Druid,
            _ => return None,
        })
    }
}

/// The two factions a character belongs to. Derived from race, not a wire value of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Team {
    /// The Alliance.
    Alliance,
    /// The Horde.
    Horde,
}

/// A player race. upstream: `Races` (`RACE_*`) / `ChrRaces.dbc` ids. The eight vanilla races; the
/// later-expansion races (Blood Elf, Draenei, …) are added under the expansion feature when needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Race {
    /// `RACE_HUMAN` (1).
    Human,
    /// `RACE_ORC` (2).
    Orc,
    /// `RACE_DWARF` (3).
    Dwarf,
    /// `RACE_NIGHTELF` (4).
    NightElf,
    /// `RACE_UNDEAD_PLAYER` (5) — the Forsaken.
    Undead,
    /// `RACE_TAUREN` (6).
    Tauren,
    /// `RACE_GNOME` (7).
    Gnome,
    /// `RACE_TROLL` (8).
    Troll,
}

impl Race {
    /// The numeric race id the host uses.
    #[must_use]
    pub fn id(self) -> u8 {
        match self {
            Self::Human => 1,
            Self::Orc => 2,
            Self::Dwarf => 3,
            Self::NightElf => 4,
            Self::Undead => 5,
            Self::Tauren => 6,
            Self::Gnome => 7,
            Self::Troll => 8,
        }
    }

    /// Parses a host race id, or `None` for an id outside the vanilla set.
    #[must_use]
    pub fn from_id(id: u8) -> Option<Self> {
        Some(match id {
            1 => Self::Human,
            2 => Self::Orc,
            3 => Self::Dwarf,
            4 => Self::NightElf,
            5 => Self::Undead,
            6 => Self::Tauren,
            7 => Self::Gnome,
            8 => Self::Troll,
            _ => return None,
        })
    }

    /// The team this race belongs to.
    #[must_use]
    pub fn team(self) -> Team {
        match self {
            Self::Human | Self::Dwarf | Self::NightElf | Self::Gnome => Team::Alliance,
            Self::Orc | Self::Undead | Self::Tauren | Self::Troll => Team::Horde,
        }
    }
}

/// An equipment slot. upstream: `EquipmentSlots` (`EQUIPMENT_SLOT_*`) + the bag slots that follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// `EQUIPMENT_SLOT_HEAD` (0).
    Head,
    /// `EQUIPMENT_SLOT_NECK` (1).
    Neck,
    /// `EQUIPMENT_SLOT_SHOULDERS` (2).
    Shoulders,
    /// `EQUIPMENT_SLOT_BODY` (3) — the shirt.
    Shirt,
    /// `EQUIPMENT_SLOT_CHEST` (4).
    Chest,
    /// `EQUIPMENT_SLOT_WAIST` (5).
    Waist,
    /// `EQUIPMENT_SLOT_LEGS` (6).
    Legs,
    /// `EQUIPMENT_SLOT_FEET` (7).
    Feet,
    /// `EQUIPMENT_SLOT_WRISTS` (8).
    Wrists,
    /// `EQUIPMENT_SLOT_HANDS` (9).
    Hands,
    /// `EQUIPMENT_SLOT_FINGER1` (10).
    Finger1,
    /// `EQUIPMENT_SLOT_FINGER2` (11).
    Finger2,
    /// `EQUIPMENT_SLOT_TRINKET1` (12).
    Trinket1,
    /// `EQUIPMENT_SLOT_TRINKET2` (13).
    Trinket2,
    /// `EQUIPMENT_SLOT_BACK` (14).
    Back,
    /// `EQUIPMENT_SLOT_MAINHAND` (15).
    MainHand,
    /// `EQUIPMENT_SLOT_OFFHAND` (16).
    OffHand,
    /// `EQUIPMENT_SLOT_RANGED` (17).
    Ranged,
    /// `EQUIPMENT_SLOT_TABARD` (18).
    Tabard,
    /// An equipped bag slot (`INVENTORY_SLOT_BAG_START` + index), 0..=3.
    Bag(u8),
}

impl Slot {
    /// `INVENTORY_SLOT_BAG_START` — the first equipped-bag slot.
    const BAG_START: u8 = 19;

    /// The `n`-th equipped bag slot (`n` in `0..=3`).
    #[must_use]
    pub fn bag(n: u8) -> Self {
        Self::Bag(n)
    }

    /// The slot for a host slot index, or `None` for an index with no equip slot (e.g. the TBC+
    /// relic slot 28 on a vanilla core). Inverse of [`Slot::index`].
    #[must_use]
    pub fn from_index(index: u8) -> Option<Self> {
        Some(match index {
            0 => Self::Head,
            1 => Self::Neck,
            2 => Self::Shoulders,
            3 => Self::Shirt,
            4 => Self::Chest,
            5 => Self::Waist,
            6 => Self::Legs,
            7 => Self::Feet,
            8 => Self::Wrists,
            9 => Self::Hands,
            10 => Self::Finger1,
            11 => Self::Finger2,
            12 => Self::Trinket1,
            13 => Self::Trinket2,
            14 => Self::Back,
            15 => Self::MainHand,
            16 => Self::OffHand,
            17 => Self::Ranged,
            18 => Self::Tabard,
            19..=22 => Self::Bag(index - Self::BAG_START),
            _ => return None,
        })
    }

    /// The numeric slot index the host uses.
    #[must_use]
    pub fn index(self) -> u8 {
        match self {
            Self::Head => 0,
            Self::Neck => 1,
            Self::Shoulders => 2,
            Self::Shirt => 3,
            Self::Chest => 4,
            Self::Waist => 5,
            Self::Legs => 6,
            Self::Feet => 7,
            Self::Wrists => 8,
            Self::Hands => 9,
            Self::Finger1 => 10,
            Self::Finger2 => 11,
            Self::Trinket1 => 12,
            Self::Trinket2 => 13,
            Self::Back => 14,
            Self::MainHand => 15,
            Self::OffHand => 16,
            Self::Ranged => 17,
            Self::Tabard => 18,
            Self::Bag(n) => Self::BAG_START + n,
        }
    }
}

/// The icon shown next to a gossip menu row. upstream: `GossipOptionIcon` (`GOSSIP_ICON_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    /// `GOSSIP_ICON_CHAT` (0) — a speech bubble.
    Chat,
    /// `GOSSIP_ICON_VENDOR` (1).
    Vendor,
    /// `GOSSIP_ICON_TAXI` (2).
    Taxi,
    /// `GOSSIP_ICON_TRAINER` (3).
    Trainer,
    /// `GOSSIP_ICON_INTERACT_1` (4) — a gear.
    Interact1,
    /// `GOSSIP_ICON_INTERACT_2` (5) — a gear.
    Interact2,
    /// `GOSSIP_ICON_MONEY_BAG` (6).
    MoneyBag,
    /// `GOSSIP_ICON_TALK` (7) — a chat bubble with `...`.
    Talk,
    /// `GOSSIP_ICON_TABARD` (8).
    Tabard,
    /// `GOSSIP_ICON_BATTLE` (9) — crossed swords.
    Battle,
    /// `GOSSIP_ICON_DOT` (10).
    Dot,
}

impl Icon {
    /// The numeric icon id the host uses.
    #[must_use]
    pub fn id(self) -> u8 {
        self as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_ids_round_trip_for_vanilla_classes() {
        for class in [
            Class::Warrior,
            Class::Paladin,
            Class::Hunter,
            Class::Rogue,
            Class::Priest,
            Class::Shaman,
            Class::Mage,
            Class::Warlock,
            Class::Druid,
        ] {
            assert_eq!(Class::from_id(class.id()), Some(class));
        }
    }

    #[test]
    fn unused_vanilla_class_ids_are_rejected() {
        // 6 is Death Knight (Wrath) and parses; 10 (Monk) and 0 do not exist pre-Wrath.
        assert_eq!(Class::from_id(10), None);
        assert_eq!(Class::from_id(0), None);
    }

    #[test]
    fn equipment_and_bag_slot_indices_match_the_client() {
        assert_eq!(Slot::Head.index(), 0);
        assert_eq!(Slot::MainHand.index(), 15);
        assert_eq!(Slot::Tabard.index(), 18);
        assert_eq!(Slot::bag(0).index(), 19);
        assert_eq!(Slot::bag(3).index(), 22);
    }

    #[test]
    fn gossip_icon_ids_are_contiguous_from_chat() {
        assert_eq!(Icon::Chat.id(), 0);
        assert_eq!(Icon::Trainer.id(), 3);
        assert_eq!(Icon::Dot.id(), 10);
    }
}
