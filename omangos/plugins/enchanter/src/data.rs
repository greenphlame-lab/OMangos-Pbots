//! The enchanter's per-slot catalogue. The Lua `enchanter_npc.lua` shipped WotLK enchant ids that
//! don't exist on a vanilla 1.12 core, so this is a curated **vanilla** list: every id below is a
//! real `SpellItemEnchantment.dbc` entry from the 1.12 client (verified against the extracted DBC),
//! labelled by its in-game effect. Ranged is omitted — vanilla scopes are item-applied, not
//! permanent enchants.

use mangos_plugin_sdk::enums::Slot;

/// An extra constraint on the equipped item before an enchant applies, mirroring the Lua's
/// two-handed / shield checks.
#[derive(Clone, Copy)]
pub enum Require {
    /// Any item in the slot.
    Any,
    /// A two-handed weapon (`item_template.subclass` in {axe2, mace2, polearm, sword2, staff}).
    TwoHand,
    /// A shield (armor subclass 6).
    Shield,
}

/// Subclasses that count as two-handed weapons. upstream: the Lua's `WType` set {1,5,6,8,10}.
pub const TWO_HAND_SUBCLASSES: [u32; 5] = [1, 5, 6, 8, 10];
/// The shield armor subclass. upstream: the Lua's `WType == 6`.
pub const SHIELD_SUBCLASS: u32 = 6;

/// One offered enchant: a label and its `SpellItemEnchantment.dbc` id.
pub struct Ench {
    pub name: &'static str,
    pub id: u32,
}

impl Ench {
    const fn new(name: &'static str, id: u32) -> Self {
        Self { name, id }
    }
}

/// A menu of enchants for one equipment slot, with an optional item constraint.
pub struct SlotMenu {
    pub label: &'static str,
    pub slot: Slot,
    pub require: Require,
    pub enchants: &'static [Ench],
}

const HEAD: &[Ench] = &[
    Ench::new("Attack Speed +1%", 2543),
    Ench::new("Healing & Spell Damage +8", 2544),
    Ench::new("Dodge +1%", 2545),
];

const SHOULDERS: &[Ench] = &[
    Ench::new("Attack Power +30 (Zandalar)", 2606),
    Ench::new("Healing Spells +33 (Zandalar)", 2604),
    Ench::new("Spell Damage & Healing +18 (Zandalar)", 2605),
    Ench::new("Attack Power +26, +1% Crit (Scourge)", 2717),
    Ench::new("Spell Damage +15, +1% Spell Crit (Scourge)", 2721),
];

const CHEST: &[Ench] = &[
    Ench::new("All Stats +4", 1891),
    Ench::new("Health +100", 1892),
    Ench::new("Mana +100", 1893),
    Ench::new("All Resistances +5", 1888),
];

const LEGS: &[Ench] = &[
    Ench::new("Attack Speed +1%", 2543),
    Ench::new("Healing & Spell Damage +8", 2544),
    Ench::new("Dodge +1%", 2545),
];

const FEET: &[Ench] = &[
    Ench::new("Agility +7", 1887),
    Ench::new("Stamina +9", 1886),
    Ench::new("Spirit +7", 907),
    Ench::new("Minor Speed Increase", 911),
];

const WRISTS: &[Ench] = &[
    Ench::new("Strength +9", 1885),
    Ench::new("Stamina +9", 1886),
    Ench::new("Intellect +7", 1883),
    Ench::new("Spirit +9", 1884),
    Ench::new("Agility +7", 1887),
];

const HANDS: &[Ench] = &[Ench::new("Agility +15", 883), Ench::new("Strength +5", 856)];

const BACK: &[Ench] = &[
    Ench::new("All Resistances +5", 1888),
    Ench::new("Armor +70", 1889),
    Ench::new("Agility +3", 849),
];

const MAIN_HAND: &[Ench] = &[
    Ench::new("Crusader", 1900),
    Ench::new("Fiery Weapon", 803),
    Ench::new("Lifestealing", 1898),
    Ench::new("Icy Weapon", 1894),
    Ench::new("Unholy Weapon", 1899),
    Ench::new("Weapon Damage +9", 1896),
];

const TWO_HANDED: &[Ench] = &[
    Ench::new("Crusader", 1900),
    Ench::new("Fiery Weapon", 803),
    Ench::new("Weapon Damage +9", 1896),
];

const OFF_HAND: &[Ench] = &[Ench::new("Crusader", 1900), Ench::new("Fiery Weapon", 803)];

const SHIELD: &[Ench] = &[
    Ench::new("Stamina +9", 1886),
    Ench::new("Blocking +2%", 863),
    Ench::new("All Resistances +5", 1888),
];

/// The slot menus, in display order. The gossip `sender` of each is its 1-based index here.
pub const SLOT_MENUS: &[SlotMenu] = &[
    SlotMenu {
        label: "Headpiece",
        slot: Slot::Head,
        require: Require::Any,
        enchants: HEAD,
    },
    SlotMenu {
        label: "Shoulders",
        slot: Slot::Shoulders,
        require: Require::Any,
        enchants: SHOULDERS,
    },
    SlotMenu {
        label: "Chest",
        slot: Slot::Chest,
        require: Require::Any,
        enchants: CHEST,
    },
    SlotMenu {
        label: "Legs",
        slot: Slot::Legs,
        require: Require::Any,
        enchants: LEGS,
    },
    SlotMenu {
        label: "Boots",
        slot: Slot::Feet,
        require: Require::Any,
        enchants: FEET,
    },
    SlotMenu {
        label: "Bracers",
        slot: Slot::Wrists,
        require: Require::Any,
        enchants: WRISTS,
    },
    SlotMenu {
        label: "Gloves",
        slot: Slot::Hands,
        require: Require::Any,
        enchants: HANDS,
    },
    SlotMenu {
        label: "Cloak",
        slot: Slot::Back,
        require: Require::Any,
        enchants: BACK,
    },
    SlotMenu {
        label: "Main-Hand Weapon",
        slot: Slot::MainHand,
        require: Require::Any,
        enchants: MAIN_HAND,
    },
    SlotMenu {
        label: "Two-Handed Weapon",
        slot: Slot::MainHand,
        require: Require::TwoHand,
        enchants: TWO_HANDED,
    },
    SlotMenu {
        label: "Off-Hand Weapon",
        slot: Slot::OffHand,
        require: Require::Any,
        enchants: OFF_HAND,
    },
    SlotMenu {
        label: "Shield",
        slot: Slot::OffHand,
        require: Require::Shield,
        enchants: SHIELD,
    },
];
