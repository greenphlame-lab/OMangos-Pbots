//! The vendor's catalogue, ported from `vendor_npc/vendor_vanilla.lua`. Two top sections —
//! consumables (handed out as items) and world buffs (applied as auras) — each a list of
//! categories the gossip menu drills into.

use mangos_plugin_sdk::enums::{Class, Team};

/// What selecting a catalogue row does for the player.
#[derive(Clone, Copy)]
pub enum Give {
    /// Add `count` of this item id to the player's bags (`AddItem`).
    Item { count: u32 },
    /// Apply this spell's aura to the player (`AddAura`) — world buffs.
    Aura,
}

/// One selectable catalogue row: a template/spell id, its label, and what it grants.
pub struct Entry {
    pub id: u32,
    pub name: &'static str,
    pub give: Give,
}

impl Entry {
    const fn item(id: u32, name: &'static str, count: u32) -> Self {
        Self {
            id,
            name,
            give: Give::Item { count },
        }
    }

    const fn aura(id: u32, name: &'static str) -> Self {
        Self {
            id,
            name,
            give: Give::Aura,
        }
    }
}

/// A drill-down category: its label, its own gossip `sender` id, and its rows. Back-navigation to
/// the owning section is driven by the caller, not stored here.
#[derive(Clone, Copy)]
pub struct Category {
    pub name: &'static str,
    pub sender: u32,
    pub entries: &'static [Entry],
}

/// Top-section senders (and `BACK`), matching the Lua's numeric scheme.
pub const CONSUMES: u32 = 200;
pub const WORLD_BUFFS: u32 = 300;
pub const BACK: u32 = 999;

// ---- Consumables -----------------------------------------------------------------------------

const ENGINEERING: &[Entry] = &[
    Entry::item(15993, "Thorium Grenade", 10),
    Entry::item(4390, "Iron Grenade", 10),
    Entry::item(10646, "Goblin Sapper Charge", 10),
    Entry::item(18641, "Dense Dynamite", 20),
    Entry::item(16040, "Arcane Bomb", 10),
    Entry::item(18232, "Field Repair Bot 74A", 1),
];

const ELIXIRS: &[Entry] = &[
    Entry::item(13452, "Elixir of the Mongoose", 5),
    Entry::item(9206, "Elixir of Giants", 5),
    Entry::item(3825, "Elixir of Fortitude", 5),
    Entry::item(13445, "Elixir of Superior Defense", 5),
    Entry::item(9264, "Elixir of Shadow Power", 5),
    Entry::item(21546, "Elixir of Greater Firepower", 5),
    Entry::item(17708, "Elixir of Frost Power", 5),
    Entry::item(3386, "Elixir of Poison Resistance", 5),
];

const FLASKS: &[Entry] = &[
    Entry::item(13510, "Flask of the Titans", 5),
    Entry::item(13513, "Flask of Chromatic Resistance", 5),
    Entry::item(13511, "Flask of Distilled Wisdom", 5),
    Entry::item(13512, "Flask of Supreme Power", 5),
    Entry::item(13506, "Flask of Petrification", 5),
];

const ALCOHOL: &[Entry] = &[
    Entry::item(12820, "Winterfall Firewater", 10),
    Entry::item(18284, "Kreeg's Stout Beatdown", 10),
    Entry::item(18269, "Gordok Green Grog", 10),
    Entry::item(21151, "Rumsey Rum Black Label", 10),
];

const POTIONS: &[Entry] = &[
    Entry::item(13457, "Greater Fire Protection Potion", 5),
    Entry::item(13458, "Greater Nature Protection Potion", 5),
    Entry::item(13456, "Greater Frost Protection Potion", 5),
    Entry::item(13459, "Greater Shadow Protection Potion", 5),
    Entry::item(13461, "Greater Arcane Protection Potion", 5),
    Entry::item(20007, "Mageblood Potion", 5),
    Entry::item(17556, "Major Healing Potion", 5),
    Entry::item(5634, "Free Action Potion", 5),
    Entry::item(20008, "Living Action Potion", 5),
    Entry::item(3387, "Limited Invulnerability Potion", 5),
    Entry::item(9030, "Restorative Potion", 5),
    Entry::item(20004, "Major Troll's Blood Potion", 5),
    Entry::item(13444, "Major Mana Potion", 5),
];

const FOOD: &[Entry] = &[
    Entry::item(13928, "Grilled Squid", 20),
    Entry::item(13810, "Blessed Sunfruit", 20),
    Entry::item(13813, "Blessed Sunfruit Juice", 20),
    Entry::item(20452, "Smoked Desert Dumplings", 20),
    Entry::item(13931, "Nightfin Soup", 20),
    Entry::item(18254, "Runn Tum Tuber Surprise", 20),
    Entry::item(21023, "Dirge's Kickin' Chimaerok Chops", 20),
];

const WEAPON_BUFF: &[Entry] = &[
    Entry::item(18262, "Elemental Sharpening Stone", 20),
    Entry::item(12404, "Dense Sharpening Stone", 20),
    Entry::item(20748, "Brilliant Mana Oil", 1),
    Entry::item(20749, "Brilliant Wizard Oil", 1),
];

const MISC: &[Entry] = &[
    Entry::item(14530, "Heavy Runecloth Bandage", 20),
    Entry::item(19440, "Powerful Anti-Venom", 10),
    Entry::item(9088, "Gift of Arthas", 5),
    Entry::item(5509, "Healthstone", 1),
];

const ROGUE_ITEMS: &[Entry] = &[
    Entry::item(7676, "Thistle Tea", 10),
    Entry::item(3776, "Crippling Poison II", 20),
    Entry::item(8928, "Instant Poison VI", 20),
    Entry::item(8985, "Deadly Poison IV", 20),
];

/// The class-agnostic consumable categories, in menu order. Senders `201..`.
pub const CONSUME_CATEGORIES: &[Category] = &[
    Category {
        name: "Engineering",
        sender: 201,
        entries: ENGINEERING,
    },
    Category {
        name: "Elixirs",
        sender: 202,
        entries: ELIXIRS,
    },
    Category {
        name: "Flasks",
        sender: 203,
        entries: FLASKS,
    },
    Category {
        name: "Alcohol",
        sender: 204,
        entries: ALCOHOL,
    },
    Category {
        name: "Potions",
        sender: 205,
        entries: POTIONS,
    },
    Category {
        name: "Food",
        sender: 206,
        entries: FOOD,
    },
    Category {
        name: "Weapon Buff",
        sender: 208,
        entries: WEAPON_BUFF,
    },
    Category {
        name: "Misc",
        sender: 209,
        entries: MISC,
    },
];

/// The class-specific consumable category (sender `207`), if the class has one. upstream: the Lua's
/// `ClassConsumes[class]` (only Rogue has entries).
#[must_use]
pub fn class_category(class: Class) -> Option<Category> {
    let entries: &'static [Entry] = match class {
        Class::Rogue => ROGUE_ITEMS,
        _ => return None,
    };
    Some(Category {
        name: "Class Items",
        sender: 207,
        entries,
    })
}

// ---- World buffs -----------------------------------------------------------------------------

const DARKMOON: &[Entry] = &[
    Entry::aura(23768, "Sayge's Dark Fortune of Damage"),
    Entry::aura(23769, "Sayge's Dark Fortune of Resistance"),
    Entry::aura(23767, "Sayge's Dark Fortune of Armor"),
    Entry::aura(23766, "Sayge's Dark Fortune of Intelligence"),
    Entry::aura(23738, "Sayge's Dark Fortune of Spirit"),
    Entry::aura(23737, "Sayge's Dark Fortune of Stamina"),
    Entry::aura(23735, "Sayge's Dark Fortune of Strength"),
    Entry::aura(23736, "Sayge's Dark Fortune of Agility"),
];

const DIRE_MAUL: &[Entry] = &[
    Entry::aura(22818, "Mol'dar's Moxie"),
    Entry::aura(22817, "Fengus' Ferocity"),
    Entry::aura(22820, "Slip'kik's Savvy"),
];

const WORLD_OTHER_COMMON: &[Entry] = &[
    Entry::aura(22888, "Rallying Cry of the Dragonslayer"),
    Entry::aura(24425, "Spirit of Zandalar"),
    Entry::aura(15366, "Songflower Serenade"),
    Entry::aura(15123, "Resist Fire"),
];

const WORLD_OTHER_HORDE: &[Entry] = &[
    Entry::aura(22888, "Rallying Cry of the Dragonslayer"),
    Entry::aura(24425, "Spirit of Zandalar"),
    Entry::aura(15366, "Songflower Serenade"),
    Entry::aura(15123, "Resist Fire"),
    Entry::aura(16609, "Warchief's Blessing"),
];

/// The world-buff categories for a team, in menu order. Senders `301..`. The "Other" list adds
/// Warchief's Blessing for Horde. upstream: the Lua's `WorldBuffs(faction)`.
#[must_use]
pub fn world_buff_categories(team: Team) -> [Category; 3] {
    let other = match team {
        Team::Horde => WORLD_OTHER_HORDE,
        Team::Alliance => WORLD_OTHER_COMMON,
    };
    [
        Category {
            name: "Darkmoon Fair",
            sender: DARKMOON_CATEGORY,
            entries: DARKMOON,
        },
        Category {
            name: "Dire Maul",
            sender: 302,
            entries: DIRE_MAUL,
        },
        Category {
            name: "Other",
            sender: 303,
            entries: other,
        },
    ]
}

/// The Darkmoon Faire category's gossip `sender`. Its buffs (Sayge's Dark Fortune of …) are mutually
/// exclusive — only one at a time — unlike the Dire Maul / Other buffs, which stack. In vanilla the
/// fortune-teller NPC enforces this by removing the previous fortune; this vendor does the same on
/// select. The other world buffs are not in any exclusive spell group, so they are left to stack.
pub const DARKMOON_CATEGORY: u32 = 301;
