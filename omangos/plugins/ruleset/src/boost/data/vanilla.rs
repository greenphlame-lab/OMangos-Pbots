//! Vanilla (1.12) boost tables, transcribed from `boost_vanilla.lua`. Pure static data; see
//! [`super::Tables`] for the shape. IDs are validated against the Lua source (see the crate's
//! `tests`).

// The teleport coordinates come from the Lua source as `f64` literals; stored as `f32` (the wire
// type), some carry more digits than `f32` represents. That's inherent to transcribed coordinates,
// not a precision mistake worth hand-rounding 60-odd literals over.
#![expect(clippy::excessive_precision)]

use mangos_plugin_sdk::prelude::*;

use super::{
    BACK, BisSet, CHEST, City, FEET, Gear, HANDS, HEAD, LEGS, MAIN_HAND, NECK, OFF_HAND, Position,
    RANGED, RELIC, RING1, RING2, SHOULDERS, TRINKET1, TRINKET2, Tables, WAIST, WRIST,
};

/// The vanilla boost tables (a unit — all data is `const`).
pub struct Vanilla;

/// The shared instance behind [`super::active`].
pub static VANILLA: Vanilla = Vanilla;

const MAX_SKILL: u16 = 300;
const MAX_LEVEL: u32 = 60;
const BEST_BAG: u32 = 14156; // Mooncloth Bag
const BEST_QUIVER: u32 = 2662; // Quickdraw Quiver

const CITY_ALLIANCE: City = City {
    name: "Stormwind",
    at: Position {
        map: 0,
        x: -8833.38,
        y: 628.628,
        z: 94.0066,
        o: 1.06535,
    },
};
const CITY_HORDE: City = City {
    name: "Orgrimmar",
    at: Position {
        map: 1,
        x: 1629.36,
        y: -4373.39,
        z: 31.2564,
        o: 3.54839,
    },
};

const IRONFORGE: City = City {
    name: "Ironforge",
    at: Position {
        map: 0,
        x: -4918.8799,
        y: -940.406,
        z: 501.564,
        o: 5.42347,
    },
};
const DARNASSUS: City = City {
    name: "Darnassus",
    at: Position {
        map: 1,
        x: 9949.5596,
        y: 2284.21,
        z: 1341.394,
        o: 1.59587,
    },
};
const THUNDER_BLUFF: City = City {
    name: "Thunder Bluff",
    at: Position {
        map: 1,
        x: -1277.37,
        y: 124.804,
        z: 131.287,
        o: 5.22274,
    },
};
const UNDERCITY: City = City {
    name: "Undercity",
    at: Position {
        map: 0,
        x: 1584.0699,
        y: 241.987,
        z: -52.1534,
        o: 0.049647,
    },
};

const COMMON_SPELLS: &[u32] = &[
    3273, 3274, 7924, 19902,
    10846, // First Aid tiers (apprentice → artisan); 19902/10846 were
    // dropped in the original port, leaving Expert/Artisan First Aid unlearned despite the maxed skill
    3275, 3276, 3277, 3278, 7928, 7929, 10840, 10841, 18629, 18630, // bandages
    2550, 3102, 3413, // cooking
    7620, 7731, 7732, 18248, // fishing
    33388,
    33391, // riding: Apprentice + Journeyman. These grant skill 762 (Riding) — the line the
           // client actually shows in the skill tab and that 100% mounts require, and the spells the riding
           // trainer teaches. The 33389/33392 the Lua listed don't grant 762 here, so the racial riding
           // skill the boost also sets (e.g. 554) stayed invisible and mounts wouldn't ride.
];

const COMMON_REP: &[u32] = &[
    21,  // Booty Bay
    54,  // The Zandalar Tribe
    59,  // Thorium Brotherhood
    87,  // Bloodsail Buccaneers
    169, // Steamwheedle Cartel
    360, // Gadgetzan
    349, // Ravenholdt
    609, // Cenarion Circle
    529, // Argent Dawn
    809, // Shen'dralar
    749, // Hydraxian Waterlords
    909, // Darkmoon Faire
];

const FACTION_REP_ALLIANCE: &[u32] = &[72, 47, 54, 69, 930, 509, 730];
const FACTION_REP_HORDE: &[u32] = &[68, 76, 81, 510, 530, 729, 889];

/// `(profession learn-spell, secondary-skill id)`.
const PROFESSION_SKILLS: &[(u32, u16)] = &[
    (2259, 171),  // alchemy
    (2018, 164),  // blacksmithing
    (7411, 333),  // enchanting
    (3918, 202),  // engineering
    (2550, 185),  // cooking
    (3273, 129),  // first aid
    (7731, 356),  // fishing
    (25229, 755), // jewelcrafting
    (2368, 182),  // herbalism
    (2108, 165),  // leatherworking
    (45357, 773), // inscription
    (3908, 197),  // tailoring
    (8613, 393),  // skinning
    (2575, 186),  // mining
];

const ATTUNE_QUESTS_ALLIANCE: &[u32] = &[6624, 6610, 7848, 6502, 7761, 9123];
const ATTUNE_QUESTS_HORDE: &[u32] = &[
    6622, 6611, 6610, 7848, // first aid / cooking / MC
    1169, 1170, 1171, 1172, 1173, 4903, 4941, 4974, 6566, 6567, 6568, 6569, 6570, 6584, 6582, 6583,
    6585, 6601, 6602, // Onyxia attunement
    7761, // BWL
    9123, // Naxx
];

const ATTUNE_ITEMS: &[u32] = &[12344, 12382, 13704, 18249, 11000];

// ----- class faction quests -----------------------------------------------------------------

const ALLIANCE_ROGUE_QUESTS: &[u32] = &[2176, 2177, 2178, 2179, 2180, 2181];
const ALLIANCE_HUNTER_QUESTS: &[u32] = &[1311, 1312, 1313];
const HORDE_ROGUE_QUESTS: &[u32] = &[2460, 2458, 2479, 2480];
const HORDE_WARRIOR_QUESTS: &[u32] = &[1505, 1498, 1502, 1503, 1718];
const HORDE_DRUID_QUESTS: &[u32] = &[
    1515, 1516, 1517, 1518, 1519, 1520, 1521, 1522, 1523, 1524, // bear
    1545, 1546, 1547, 1548, 1549, 1550, // cat
];
const HORDE_PRIEST_QUESTS: &[u32] = &[
    5658, 5660, 5661, 5662, 5663, // touch of weakness
    1475, 1476, 1477, // desperate prayer
    1478, 1479, 1480, // shackle undead
];
const HORDE_WARLOCK_QUESTS: &[u32] = &[
    8419, 7562, // imp
    1667, 1668, 1669, // succubus
    1976, 1977, 1978, 1979, // dreadsteed
];

// ----- class (non-faction) quests -----------------------------------------------------------

const SHAMAN_QUESTS: &[u32] = &[1500, 1501, 1506, 7667, 8410, 8258];
const PALADIN_QUESTS: &[u32] = &[1461, 1462, 1463, 1464];

// ----- class trainers -----------------------------------------------------------------------

const fn pos(map: u32, x: f32, y: f32, z: f32, o: f32) -> Position {
    Position { map, x, y, z, o }
}

const TRAINER_A_WARRIOR: Position = pos(0, -8687.2568, 323.7831, 109.4381, 2.8120739);
const TRAINER_A_DRUID: Position = pos(0, -8774.584, 1096.8268, 92.54056, 2.0420179);
const TRAINER_A_WARLOCK: Position = pos(0, -8986.846, 1033.3209, 101.40389, 2.792044);
const TRAINER_A_HUNTER: Position = pos(0, -8411.69, 547.4782, 95.44878, 0.6361393);
const TRAINER_A_MAGE: Position = pos(0, -9008.286, 883.7924, 29.620701, 0.6456004);
const TRAINER_A_PRIEST: Position = pos(0, -8519.094, 860.5745, 109.98899, 1.7474629);
const TRAINER_A_ROGUE: Position = pos(0, -8751.74, 379.89456, 101.05646, 4.409575);
const TRAINER_A_PALADIN: Position = pos(0, -8576.046, 879.7819, 106.5191, 2.2422726);

const TRAINER_H_WARRIOR: Position = pos(1, 1972.03, -4804.49, 56.7638, 4.45557);
const TRAINER_H_DRUID: Position = pos(1, -1060.34, -287.324, 159.03, 6.176987);
const TRAINER_H_WARLOCK: Position = pos(1, 1841.37, -4354.46, -14.8708, 0.268071);
const TRAINER_H_HUNTER: Position = pos(1, 2107.32, -4631.1, 58.5406, 4.79245);
const TRAINER_H_MAGE: Position = pos(1, 1474.1, -4220.49, 42.9592, 2.00878);
const TRAINER_H_PRIEST: Position = pos(1, 1454.49, -4180.27, 44.0506, 2.89013);
const TRAINER_H_ROGUE: Position = pos(1, 1773.1869, -4286.0786, 7.4444194, 2.4409814);
const TRAINER_H_SHAMAN: Position = pos(1, 1935.77, -4222.25, 42.0951, 5.84966);

// ----- class spells -------------------------------------------------------------------------

const WARRIOR_SPELLS: &[u32] = &[
    2457, 71, 2458, // stances
    20252, 7386, 2565, 6552, 1680, 23920, // abilities (23881 Bloodthirst is a Fury talent)
    9116, 674, 15590, 266, 196, 198, 201, 200, 227, 197, 199, 202, 264, 5011, 1180, 107, 3127,
    9077, 8737, 750, // proficiencies
];
const MAGE_SPELLS: &[u32] = &[
    23028, 10140, 28612, 118, 10, 130, 5019, 1180, 201, 227, 5009,
];
const ROGUE_SPELLS: &[u32] = &[
    1787, 1725, 11294, 8676, 2094, 11305, // abilities
    3127, 2764, 9077, 264, 5011, 1180, 674, 15590, 266, 196, 198, 201, // proficiencies
    1804, // Pick Lock — grants the Lockpicking skill so advance_skills_to_max can take it to its
         // max (rogues otherwise only learn it from a trainer, after the boost has maxed skills).
];
const DRUID_SPELLS: &[u32] = &[
    // talent-gated spells removed: 24858 Moonkin Form, 16857 Faerie Fire (Feral),
    // 5570 Insect Swarm, 16689 Nature's Grasp — the boost grants only trainable abilities.
    5487, 768, 8983, 9634, 24844, 1066, 6807, // abilities
    27764, 9077, 1180, 15590, 198, 200, 227, 199, // proficiencies
];
const HUNTER_SPELLS: &[u32] = &[
    1515, 1494, 24650, 13161, 19288, 883, 982, 13481, // abilities
    3127, 9077, 8737, 264, 5011, 1180, 674, 15590, 266, 196, 201, 200, 227, 197,
    202, // proficiencies
];
const SHAMAN_SPELLS: &[u32] = &[
    8071, 3599, 5394, 8177, 2484, 20608, 8035, 8143, // totems/abilities
    107, 9077, 8737, 9116, 27763, 1180, 674, 15590, 196, 198, 227, 197, 199, // proficiencies
];
const PRIEST_SPELLS: &[u32] = &[
    21562, 21564, 6064, 2054, 14906,
    6346, // abilities (10060 Power Infusion is a Discipline talent)
    5019, 1180, 198, 227, 5009, // proficiencies
];
const WARLOCK_SPELLS: &[u32] = &[
    688, 697, 712, 691, 1122, 23161, 20707, 27285, // summons/abilities
    5019, 1180, 201, 227, 5009, // proficiencies
];
const PALADIN_SPELLS: &[u32] = &[
    750, 7328, 13883, 23214, 10278, 25916, // abilities
    196, 198, 201, 200, 197, 199, 202, 107, 3127, 9077, 8737, 750, 9116,
    27762, // proficiencies
];

// ----- class items --------------------------------------------------------------------------

const SHAMAN_ITEMS: &[u32] = &[5175, 5176, 5177, 5178]; // totems
const DRUID_ITEMS: &[u32] = &[13210, 11287];
const WARLOCK_ITEMS: &[u32] = &[18698, 18699];
const PALADIN_ITEMS: &[u32] = &[18961];

// ----- pre-raid BiS gear --------------------------------------------------------------------

const WARRIOR_BIS: &[BisSet] = &[
    BisSet {
        name: "Fury DPS",
        items: &[
            Gear {
                slot: HEAD,
                item: 13404,
            },
            Gear {
                slot: NECK,
                item: 15411,
            },
            Gear {
                slot: SHOULDERS,
                item: 12927,
            },
            Gear {
                slot: BACK,
                item: 13340,
            },
            Gear {
                slot: CHEST,
                item: 11726,
            },
            Gear {
                slot: WRIST,
                item: 12936,
            },
            Gear {
                slot: HANDS,
                item: 15063,
            },
            Gear {
                slot: WAIST,
                item: 13959,
            },
            Gear {
                slot: LEGS,
                item: 15062,
            },
            Gear {
                slot: FEET,
                item: 12555,
            },
            Gear {
                slot: RING1,
                item: 13098,
            },
            Gear {
                slot: RING2,
                item: 18500,
            },
            Gear {
                slot: TRINKET1,
                item: 11815,
            },
            Gear {
                slot: TRINKET2,
                item: 13965,
            },
            Gear {
                slot: MAIN_HAND,
                item: 12940,
            },
            Gear {
                slot: OFF_HAND,
                item: 12939,
            },
            Gear {
                slot: RANGED,
                item: 18323,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
    BisSet {
        name: "Protection Tank",
        items: &[
            Gear {
                slot: HEAD,
                item: 12952,
            },
            Gear {
                slot: NECK,
                item: 13091,
            },
            Gear {
                slot: SHOULDERS,
                item: 14552,
            },
            Gear {
                slot: BACK,
                item: 18413,
            },
            Gear {
                slot: CHEST,
                item: 14624,
            },
            Gear {
                slot: WRIST,
                item: 12550,
            },
            Gear {
                slot: HANDS,
                item: 14525,
            },
            Gear {
                slot: WAIST,
                item: 14620,
            },
            Gear {
                slot: LEGS,
                item: 11927,
            },
            Gear {
                slot: FEET,
                item: 14621,
            },
            Gear {
                slot: RING1,
                item: 11669,
            },
            Gear {
                slot: RING2,
                item: 22331,
            },
            Gear {
                slot: TRINKET1,
                item: 11810,
            },
            Gear {
                slot: TRINKET2,
                item: 10779,
            },
            Gear {
                slot: MAIN_HAND,
                item: 15806,
            },
            Gear {
                slot: OFF_HAND,
                item: 12602,
            },
            Gear {
                slot: RANGED,
                item: 12651,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
];

const DRUID_BIS: &[BisSet] = &[
    BisSet {
        name: "Feral Tank",
        items: &[
            Gear {
                slot: HEAD,
                item: 8345,
            },
            Gear {
                slot: NECK,
                item: 15411,
            },
            Gear {
                slot: SHOULDERS,
                item: 15061,
            },
            Gear {
                slot: BACK,
                item: 13340,
            },
            Gear {
                slot: CHEST,
                item: 13944,
            },
            Gear {
                slot: WRIST,
                item: 13211,
            },
            Gear {
                slot: HANDS,
                item: 15063,
            },
            Gear {
                slot: WAIST,
                item: 13252,
            },
            Gear {
                slot: LEGS,
                item: 15062,
            },
            Gear {
                slot: FEET,
                item: 13954,
            },
            Gear {
                slot: RING1,
                item: 17713,
            },
            Gear {
                slot: RING2,
                item: 12548,
            },
            Gear {
                slot: TRINKET1,
                item: 13966,
            },
            Gear {
                slot: TRINKET2,
                item: 11815,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13368,
            },
            Gear {
                slot: OFF_HAND,
                item: 0,
            },
            Gear {
                slot: RANGED,
                item: 0,
            },
            Gear {
                slot: RELIC,
                item: 22397,
            },
        ],
    },
    BisSet {
        name: "Feral DPS",
        items: &[
            Gear {
                slot: HEAD,
                item: 8345,
            },
            Gear {
                slot: NECK,
                item: 15411,
            },
            Gear {
                slot: SHOULDERS,
                item: 12927,
            },
            Gear {
                slot: BACK,
                item: 13340,
            },
            Gear {
                slot: CHEST,
                item: 14637,
            },
            Gear {
                slot: WRIST,
                item: 16710,
            },
            Gear {
                slot: HANDS,
                item: 15063,
            },
            Gear {
                slot: WAIST,
                item: 13252,
            },
            Gear {
                slot: LEGS,
                item: 15062,
            },
            Gear {
                slot: FEET,
                item: 12553,
            },
            Gear {
                slot: RING1,
                item: 17713,
            },
            Gear {
                slot: RING2,
                item: 2246,
            },
            Gear {
                slot: TRINKET1,
                item: 11815,
            },
            Gear {
                slot: TRINKET2,
                item: 13965,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13167,
            },
            Gear {
                slot: OFF_HAND,
                item: 0,
            },
            Gear {
                slot: RANGED,
                item: 0,
            },
            Gear {
                slot: RELIC,
                item: 22397,
            },
        ],
    },
    BisSet {
        name: "Restoration",
        items: &[
            Gear {
                slot: HEAD,
                item: 13102,
            },
            Gear {
                slot: NECK,
                item: 13141,
            },
            Gear {
                slot: SHOULDERS,
                item: 15061,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 13346,
            },
            Gear {
                slot: WRIST,
                item: 13208,
            },
            Gear {
                slot: HANDS,
                item: 12554,
            },
            Gear {
                slot: WAIST,
                item: 14553,
            },
            Gear {
                slot: LEGS,
                item: 15060,
            },
            Gear {
                slot: FEET,
                item: 13954,
            },
            Gear {
                slot: RING1,
                item: 13178,
            },
            Gear {
                slot: RING2,
                item: 16058,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 11819,
            },
            Gear {
                slot: MAIN_HAND,
                item: 11923,
            },
            Gear {
                slot: OFF_HAND,
                item: 11928,
            },
            Gear {
                slot: RANGED,
                item: 13396,
            },
            Gear {
                slot: RELIC,
                item: 23197,
            },
        ],
    },
    BisSet {
        name: "Balance",
        items: &[
            Gear {
                slot: HEAD,
                item: 13102,
            },
            Gear {
                slot: NECK,
                item: 12103,
            },
            Gear {
                slot: SHOULDERS,
                item: 11782,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 14153,
            },
            Gear {
                slot: WRIST,
                item: 11766,
            },
            Gear {
                slot: HANDS,
                item: 13253,
            },
            Gear {
                slot: WAIST,
                item: 11662,
            },
            Gear {
                slot: LEGS,
                item: 13170,
            },
            Gear {
                slot: FEET,
                item: 11822,
            },
            Gear {
                slot: RING1,
                item: 12543,
            },
            Gear {
                slot: RING2,
                item: 12545,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 13968,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13964,
            },
            Gear {
                slot: OFF_HAND,
                item: 10796,
            },
            Gear {
                slot: RANGED,
                item: 13396,
            },
            Gear {
                slot: RELIC,
                item: 23197,
            },
        ],
    },
];

const WARLOCK_BIS: &[BisSet] = &[
    BisSet {
        name: "Affliction",
        items: &[
            Gear {
                slot: HEAD,
                item: 18727,
            },
            Gear {
                slot: NECK,
                item: 12103,
            },
            Gear {
                slot: SHOULDERS,
                item: 14112,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 14153,
            },
            Gear {
                slot: WRIST,
                item: 13107,
            },
            Gear {
                slot: HANDS,
                item: 13253,
            },
            Gear {
                slot: WAIST,
                item: 11662,
            },
            Gear {
                slot: LEGS,
                item: 13170,
            },
            Gear {
                slot: FEET,
                item: 18735,
            },
            Gear {
                slot: RING1,
                item: 12543,
            },
            Gear {
                slot: RING2,
                item: 12545,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 13968,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13964,
            },
            Gear {
                slot: OFF_HAND,
                item: 15984,
            },
            Gear {
                slot: RANGED,
                item: 13938,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
    BisSet {
        name: "Demonology",
        items: &[
            Gear {
                slot: HEAD,
                item: 18727,
            },
            Gear {
                slot: NECK,
                item: 12103,
            },
            Gear {
                slot: SHOULDERS,
                item: 14112,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 14153,
            },
            Gear {
                slot: WRIST,
                item: 13107,
            },
            Gear {
                slot: HANDS,
                item: 13253,
            },
            Gear {
                slot: WAIST,
                item: 11662,
            },
            Gear {
                slot: LEGS,
                item: 13170,
            },
            Gear {
                slot: FEET,
                item: 13954,
            },
            Gear {
                slot: RING1,
                item: 12543,
            },
            Gear {
                slot: RING2,
                item: 12545,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 13968,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13964,
            },
            Gear {
                slot: OFF_HAND,
                item: 15984,
            },
            Gear {
                slot: RANGED,
                item: 13938,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
    BisSet {
        name: "Destruction",
        items: &[
            Gear {
                slot: HEAD,
                item: 18727,
            },
            Gear {
                slot: NECK,
                item: 12103,
            },
            Gear {
                slot: SHOULDERS,
                item: 14112,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 14153,
            },
            Gear {
                slot: WRIST,
                item: 13107,
            },
            Gear {
                slot: HANDS,
                item: 13253,
            },
            Gear {
                slot: WAIST,
                item: 11662,
            },
            Gear {
                slot: LEGS,
                item: 13170,
            },
            Gear {
                slot: FEET,
                item: 13954,
            },
            Gear {
                slot: RING1,
                item: 12543,
            },
            Gear {
                slot: RING2,
                item: 12545,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 13968,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13964,
            },
            Gear {
                slot: OFF_HAND,
                item: 15984,
            },
            Gear {
                slot: RANGED,
                item: 13938,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
];

const HUNTER_BIS: &[BisSet] = &[BisSet {
    name: "Marksman",
    items: &[
        Gear {
            slot: HEAD,
            item: 13404,
        },
        Gear {
            slot: NECK,
            item: 15411,
        },
        Gear {
            slot: SHOULDERS,
            item: 12927,
        },
        Gear {
            slot: BACK,
            item: 13340,
        },
        Gear {
            slot: CHEST,
            item: 11726,
        },
        Gear {
            slot: WRIST,
            item: 13211,
        },
        Gear {
            slot: HANDS,
            item: 15063,
        },
        Gear {
            slot: WAIST,
            item: 14502,
        },
        Gear {
            slot: LEGS,
            item: 15062,
        },
        Gear {
            slot: FEET,
            item: 13967,
        },
        Gear {
            slot: RING1,
            item: 13098,
        },
        Gear {
            slot: RING2,
            item: 17713,
        },
        Gear {
            slot: TRINKET1,
            item: 13965,
        },
        Gear {
            slot: TRINKET2,
            item: 11815,
        },
        Gear {
            slot: MAIN_HAND,
            item: 12940,
        },
        Gear {
            slot: OFF_HAND,
            item: 12939,
        },
        Gear {
            slot: RANGED,
            item: 18738,
        },
        Gear {
            slot: RELIC,
            item: 0,
        },
    ],
}];

const MAGE_BIS: &[BisSet] = &[
    BisSet {
        name: "Fire",
        items: &[
            Gear {
                slot: HEAD,
                item: 18727,
            },
            Gear {
                slot: NECK,
                item: 12103,
            },
            Gear {
                slot: SHOULDERS,
                item: 11782,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 14152,
            },
            Gear {
                slot: WRIST,
                item: 13107,
            },
            Gear {
                slot: HANDS,
                item: 13253,
            },
            Gear {
                slot: WAIST,
                item: 11662,
            },
            Gear {
                slot: LEGS,
                item: 13170,
            },
            Gear {
                slot: FEET,
                item: 11822,
            },
            Gear {
                slot: RING1,
                item: 942,
            },
            Gear {
                slot: RING2,
                item: 942,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 13968,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13964,
            },
            Gear {
                slot: OFF_HAND,
                item: 10796,
            },
            Gear {
                slot: RANGED,
                item: 13938,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
    BisSet {
        name: "Frost",
        items: &[
            Gear {
                slot: HEAD,
                item: 18727,
            },
            Gear {
                slot: NECK,
                item: 12103,
            },
            Gear {
                slot: SHOULDERS,
                item: 11782,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 14152,
            },
            Gear {
                slot: WRIST,
                item: 13107,
            },
            Gear {
                slot: HANDS,
                item: 13253,
            },
            Gear {
                slot: WAIST,
                item: 11662,
            },
            Gear {
                slot: LEGS,
                item: 13170,
            },
            Gear {
                slot: FEET,
                item: 11822,
            },
            Gear {
                slot: RING1,
                item: 942,
            },
            Gear {
                slot: RING2,
                item: 942,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 13968,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13964,
            },
            Gear {
                slot: OFF_HAND,
                item: 10796,
            },
            Gear {
                slot: RANGED,
                item: 13938,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
];

const PRIEST_BIS: &[BisSet] = &[
    BisSet {
        name: "Healer",
        items: &[
            Gear {
                slot: HEAD,
                item: 13102,
            },
            Gear {
                slot: NECK,
                item: 13141,
            },
            Gear {
                slot: SHOULDERS,
                item: 13013,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 14154,
            },
            Gear {
                slot: WRIST,
                item: 13107,
            },
            Gear {
                slot: HANDS,
                item: 12554,
            },
            Gear {
                slot: WAIST,
                item: 14143,
            },
            Gear {
                slot: LEGS,
                item: 11841,
            },
            Gear {
                slot: FEET,
                item: 11822,
            },
            Gear {
                slot: RING1,
                item: 16058,
            },
            Gear {
                slot: RING2,
                item: 13178,
            },
            Gear {
                slot: TRINKET1,
                item: 11819,
            },
            Gear {
                slot: TRINKET2,
                item: 12930,
            },
            Gear {
                slot: MAIN_HAND,
                item: 11923,
            },
            Gear {
                slot: OFF_HAND,
                item: 11928,
            },
            Gear {
                slot: RANGED,
                item: 16997,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
    BisSet {
        name: "Shadow",
        items: &[
            Gear {
                slot: HEAD,
                item: 18727,
            },
            Gear {
                slot: NECK,
                item: 18691,
            },
            Gear {
                slot: SHOULDERS,
                item: 14112,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 14136,
            },
            Gear {
                slot: WRIST,
                item: 13107,
            },
            Gear {
                slot: HANDS,
                item: 13253,
            },
            Gear {
                slot: WAIST,
                item: 13956,
            },
            Gear {
                slot: LEGS,
                item: 13170,
            },
            Gear {
                slot: FEET,
                item: 18735,
            },
            Gear {
                slot: RING1,
                item: 13001,
            },
            Gear {
                slot: RING2,
                item: 12545,
            },
            Gear {
                slot: TRINKET1,
                item: 11819,
            },
            Gear {
                slot: TRINKET2,
                item: 12930,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13349,
            },
            Gear {
                slot: OFF_HAND,
                item: 10796,
            },
            Gear {
                slot: RANGED,
                item: 13396,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
];

const ROGUE_BIS: &[BisSet] = &[
    BisSet {
        name: "Combat Sword",
        items: &[
            Gear {
                slot: HEAD,
                item: 13404,
            },
            Gear {
                slot: NECK,
                item: 15411,
            },
            Gear {
                slot: SHOULDERS,
                item: 12927,
            },
            Gear {
                slot: BACK,
                item: 13340,
            },
            Gear {
                slot: CHEST,
                item: 14637,
            },
            Gear {
                slot: WRIST,
                item: 13120,
            },
            Gear {
                slot: HANDS,
                item: 15063,
            },
            Gear {
                slot: WAIST,
                item: 13252,
            },
            Gear {
                slot: LEGS,
                item: 15062,
            },
            Gear {
                slot: FEET,
                item: 16711,
            },
            Gear {
                slot: RING1,
                item: 17713,
            },
            Gear {
                slot: RING2,
                item: 13098,
            },
            Gear {
                slot: TRINKET1,
                item: 11815,
            },
            Gear {
                slot: TRINKET2,
                item: 13965,
            },
            Gear {
                slot: MAIN_HAND,
                item: 12940,
            },
            Gear {
                slot: OFF_HAND,
                item: 12939,
            },
            Gear {
                slot: RANGED,
                item: 18323,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
    BisSet {
        name: "Assassination",
        items: &[
            Gear {
                slot: HEAD,
                item: 13404,
            },
            Gear {
                slot: NECK,
                item: 15411,
            },
            Gear {
                slot: SHOULDERS,
                item: 12927,
            },
            Gear {
                slot: BACK,
                item: 13340,
            },
            Gear {
                slot: CHEST,
                item: 14637,
            },
            Gear {
                slot: WRIST,
                item: 13120,
            },
            Gear {
                slot: HANDS,
                item: 15063,
            },
            Gear {
                slot: WAIST,
                item: 13252,
            },
            Gear {
                slot: LEGS,
                item: 15062,
            },
            Gear {
                slot: FEET,
                item: 16711,
            },
            Gear {
                slot: RING1,
                item: 17713,
            },
            Gear {
                slot: RING2,
                item: 13098,
            },
            Gear {
                slot: TRINKET1,
                item: 11815,
            },
            Gear {
                slot: TRINKET2,
                item: 13965,
            },
            Gear {
                slot: MAIN_HAND,
                item: 12783,
            },
            Gear {
                slot: OFF_HAND,
                item: 14555,
            },
            Gear {
                slot: RANGED,
                item: 18323,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
];

const SHAMAN_BIS: &[BisSet] = &[
    BisSet {
        name: "Elemental DPS",
        items: &[
            Gear {
                slot: HEAD,
                item: 18727,
            },
            Gear {
                slot: NECK,
                item: 12103,
            },
            Gear {
                slot: SHOULDERS,
                item: 11782,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 14153,
            },
            Gear {
                slot: WRIST,
                item: 13107,
            },
            Gear {
                slot: HANDS,
                item: 13253,
            },
            Gear {
                slot: WAIST,
                item: 11662,
            },
            Gear {
                slot: LEGS,
                item: 13170,
            },
            Gear {
                slot: FEET,
                item: 11822,
            },
            Gear {
                slot: RING1,
                item: 12543,
            },
            Gear {
                slot: RING2,
                item: 12545,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 13968,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13964,
            },
            Gear {
                slot: OFF_HAND,
                item: 15984,
            },
            Gear {
                slot: RANGED,
                item: 0,
            },
            Gear {
                slot: RELIC,
                item: 23200,
            },
        ],
    },
    BisSet {
        name: "Enhancement DPS",
        items: &[
            Gear {
                slot: HEAD,
                item: 13404,
            },
            Gear {
                slot: NECK,
                item: 15411,
            },
            Gear {
                slot: SHOULDERS,
                item: 12927,
            },
            Gear {
                slot: BACK,
                item: 13340,
            },
            Gear {
                slot: CHEST,
                item: 11726,
            },
            Gear {
                slot: WRIST,
                item: 13211,
            },
            Gear {
                slot: HANDS,
                item: 15063,
            },
            Gear {
                slot: WAIST,
                item: 13252,
            },
            Gear {
                slot: LEGS,
                item: 15062,
            },
            Gear {
                slot: FEET,
                item: 13954,
            },
            Gear {
                slot: RING1,
                item: 17713,
            },
            Gear {
                slot: RING2,
                item: 18500,
            },
            Gear {
                slot: TRINKET1,
                item: 11815,
            },
            Gear {
                slot: TRINKET2,
                item: 13965,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13368,
            },
            Gear {
                slot: OFF_HAND,
                item: 13368,
            },
            Gear {
                slot: RANGED,
                item: 0,
            },
            Gear {
                slot: RELIC,
                item: 23199,
            },
        ],
    },
    BisSet {
        name: "Restoration Healer",
        items: &[
            Gear {
                slot: HEAD,
                item: 13102,
            },
            Gear {
                slot: NECK,
                item: 18723,
            },
            Gear {
                slot: SHOULDERS,
                item: 14112,
            },
            Gear {
                slot: BACK,
                item: 18389,
            },
            Gear {
                slot: CHEST,
                item: 13346,
            },
            Gear {
                slot: WRIST,
                item: 16696,
            },
            Gear {
                slot: HANDS,
                item: 12554,
            },
            Gear {
                slot: WAIST,
                item: 11662,
            },
            Gear {
                slot: LEGS,
                item: 13170,
            },
            Gear {
                slot: FEET,
                item: 13954,
            },
            Gear {
                slot: RING1,
                item: 13178,
            },
            Gear {
                slot: RING2,
                item: 11819,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 13968,
            },
            Gear {
                slot: MAIN_HAND,
                item: 11932,
            },
            Gear {
                slot: OFF_HAND,
                item: 0,
            },
            Gear {
                slot: RANGED,
                item: 0,
            },
            Gear {
                slot: RELIC,
                item: 23200,
            },
        ],
    },
];

const PALADIN_BIS: &[BisSet] = &[
    BisSet {
        name: "Holy Healer",
        items: &[
            Gear {
                slot: HEAD,
                item: 18727,
            },
            Gear {
                slot: NECK,
                item: 12103,
            },
            Gear {
                slot: SHOULDERS,
                item: 11782,
            },
            Gear {
                slot: BACK,
                item: 13386,
            },
            Gear {
                slot: CHEST,
                item: 39492,
            },
            Gear {
                slot: WRIST,
                item: 13107,
            },
            Gear {
                slot: HANDS,
                item: 13253,
            },
            Gear {
                slot: WAIST,
                item: 11662,
            },
            Gear {
                slot: LEGS,
                item: 13170,
            },
            Gear {
                slot: FEET,
                item: 11822,
            },
            Gear {
                slot: RING1,
                item: 13098,
            },
            Gear {
                slot: RING2,
                item: 17713,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 13968,
            },
            Gear {
                slot: MAIN_HAND,
                item: 13964,
            },
            Gear {
                slot: OFF_HAND,
                item: 10796,
            },
            Gear {
                slot: RANGED,
                item: 13938,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
    BisSet {
        name: "Protection Tank",
        items: &[
            Gear {
                slot: HEAD,
                item: 11629,
            },
            Gear {
                slot: NECK,
                item: 11925,
            },
            Gear {
                slot: SHOULDERS,
                item: 11810,
            },
            Gear {
                slot: BACK,
                item: 11628,
            },
            Gear {
                slot: CHEST,
                item: 11736,
            },
            Gear {
                slot: WRIST,
                item: 11680,
            },
            Gear {
                slot: HANDS,
                item: 11604,
            },
            Gear {
                slot: WAIST,
                item: 11732,
            },
            Gear {
                slot: LEGS,
                item: 11735,
            },
            Gear {
                slot: FEET,
                item: 11817,
            },
            Gear {
                slot: RING1,
                item: 12028,
            },
            Gear {
                slot: RING2,
                item: 13303,
            },
            Gear {
                slot: TRINKET1,
                item: 12930,
            },
            Gear {
                slot: TRINKET2,
                item: 11812,
            },
            Gear {
                slot: MAIN_HAND,
                item: 12798,
            },
            Gear {
                slot: OFF_HAND,
                item: 11681,
            },
            Gear {
                slot: RANGED,
                item: 13010,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
    BisSet {
        name: "Retribution",
        items: &[
            Gear {
                slot: HEAD,
                item: 14506,
            },
            Gear {
                slot: NECK,
                item: 13096,
            },
            Gear {
                slot: SHOULDERS,
                item: 14522,
            },
            Gear {
                slot: BACK,
                item: 18512,
            },
            Gear {
                slot: CHEST,
                item: 14545,
            },
            Gear {
                slot: WRIST,
                item: 14552,
            },
            Gear {
                slot: HANDS,
                item: 14616,
            },
            Gear {
                slot: WAIST,
                item: 14637,
            },
            Gear {
                slot: LEGS,
                item: 14554,
            },
            Gear {
                slot: FEET,
                item: 14619,
            },
            Gear {
                slot: RING1,
                item: 18501,
            },
            Gear {
                slot: RING2,
                item: 18504,
            },
            Gear {
                slot: TRINKET1,
                item: 19163,
            },
            Gear {
                slot: TRINKET2,
                item: 13968,
            },
            Gear {
                slot: MAIN_HAND,
                item: 19170,
            },
            Gear {
                slot: OFF_HAND,
                item: 0,
            },
            Gear {
                slot: RANGED,
                item: 18738,
            },
            Gear {
                slot: RELIC,
                item: 0,
            },
        ],
    },
];

impl Tables for Vanilla {
    fn max_skill(&self) -> u16 {
        MAX_SKILL
    }
    fn max_level(&self) -> u32 {
        MAX_LEVEL
    }
    fn best_bag(&self) -> u32 {
        BEST_BAG
    }
    fn best_quiver(&self) -> u32 {
        BEST_QUIVER
    }

    fn main_city(&self, team: Team) -> &'static City {
        match team {
            Team::Alliance => &CITY_ALLIANCE,
            Team::Horde => &CITY_HORDE,
        }
    }

    fn secondary_city(&self, race: Race) -> Option<&'static City> {
        match race {
            Race::Dwarf | Race::Gnome => Some(&IRONFORGE),
            Race::NightElf => Some(&DARNASSUS),
            Race::Tauren => Some(&THUNDER_BLUFF),
            Race::Undead => Some(&UNDERCITY),
            Race::Human | Race::Orc | Race::Troll => None,
        }
    }

    fn mount(&self, race: Race) -> Option<u32> {
        Some(match race {
            Race::Human => 18778,
            Race::Orc => 18798,
            Race::Dwarf => 18785,
            Race::NightElf => 18767,
            Race::Undead => 18791,
            Race::Tauren => 18795,
            Race::Gnome => 18773,
            Race::Troll => 19872,
        })
    }

    fn common_spells(&self) -> &'static [u32] {
        COMMON_SPELLS
    }
    fn common_rep(&self) -> &'static [u32] {
        COMMON_REP
    }

    fn faction_rep(&self, team: Team) -> &'static [u32] {
        match team {
            Team::Alliance => FACTION_REP_ALLIANCE,
            Team::Horde => FACTION_REP_HORDE,
        }
    }

    fn profession_skill(&self, learn_spell: u32) -> Option<u16> {
        PROFESSION_SKILLS
            .iter()
            .find(|(spell, _)| *spell == learn_spell)
            .map(|(_, skill)| *skill)
    }

    fn attune_quests(&self, team: Team) -> &'static [u32] {
        match team {
            Team::Alliance => ATTUNE_QUESTS_ALLIANCE,
            Team::Horde => ATTUNE_QUESTS_HORDE,
        }
    }
    fn attune_items(&self) -> &'static [u32] {
        ATTUNE_ITEMS
    }

    fn class_faction_quests(&self, team: Team, class: Class) -> &'static [u32] {
        match (team, class) {
            (Team::Alliance, Class::Rogue) => ALLIANCE_ROGUE_QUESTS,
            (Team::Alliance, Class::Hunter) => ALLIANCE_HUNTER_QUESTS,
            (Team::Horde, Class::Rogue) => HORDE_ROGUE_QUESTS,
            (Team::Horde, Class::Warrior) => HORDE_WARRIOR_QUESTS,
            (Team::Horde, Class::Druid) => HORDE_DRUID_QUESTS,
            (Team::Horde, Class::Priest) => HORDE_PRIEST_QUESTS,
            (Team::Horde, Class::Warlock) => HORDE_WARLOCK_QUESTS,
            _ => &[],
        }
    }

    fn class_quests(&self, class: Class) -> &'static [u32] {
        match class {
            Class::Shaman => SHAMAN_QUESTS,
            Class::Paladin => PALADIN_QUESTS,
            _ => &[],
        }
    }

    fn class_trainer(&self, team: Team, class: Class) -> Option<&'static Position> {
        Some(match (team, class) {
            (Team::Alliance, Class::Warrior) => &TRAINER_A_WARRIOR,
            (Team::Alliance, Class::Druid) => &TRAINER_A_DRUID,
            (Team::Alliance, Class::Warlock) => &TRAINER_A_WARLOCK,
            (Team::Alliance, Class::Hunter) => &TRAINER_A_HUNTER,
            (Team::Alliance, Class::Mage) => &TRAINER_A_MAGE,
            (Team::Alliance, Class::Priest) => &TRAINER_A_PRIEST,
            (Team::Alliance, Class::Rogue) => &TRAINER_A_ROGUE,
            (Team::Alliance, Class::Paladin) => &TRAINER_A_PALADIN,
            (Team::Horde, Class::Warrior) => &TRAINER_H_WARRIOR,
            (Team::Horde, Class::Druid) => &TRAINER_H_DRUID,
            (Team::Horde, Class::Warlock) => &TRAINER_H_WARLOCK,
            (Team::Horde, Class::Hunter) => &TRAINER_H_HUNTER,
            (Team::Horde, Class::Mage) => &TRAINER_H_MAGE,
            (Team::Horde, Class::Priest) => &TRAINER_H_PRIEST,
            (Team::Horde, Class::Rogue) => &TRAINER_H_ROGUE,
            (Team::Horde, Class::Shaman) => &TRAINER_H_SHAMAN,
            _ => return None,
        })
    }

    fn class_spells(&self, class: Class) -> &'static [u32] {
        match class {
            Class::Warrior => WARRIOR_SPELLS,
            Class::Mage => MAGE_SPELLS,
            Class::Rogue => ROGUE_SPELLS,
            Class::Druid => DRUID_SPELLS,
            Class::Hunter => HUNTER_SPELLS,
            Class::Shaman => SHAMAN_SPELLS,
            Class::Priest => PRIEST_SPELLS,
            Class::Warlock => WARLOCK_SPELLS,
            Class::Paladin => PALADIN_SPELLS,
            Class::DeathKnight => &[],
        }
    }

    fn class_items(&self, class: Class) -> &'static [u32] {
        match class {
            Class::Shaman => SHAMAN_ITEMS,
            Class::Druid => DRUID_ITEMS,
            Class::Warlock => WARLOCK_ITEMS,
            Class::Paladin => PALADIN_ITEMS,
            _ => &[],
        }
    }

    fn class_bis(&self, class: Class) -> &'static [BisSet] {
        match class {
            Class::Warrior => WARRIOR_BIS,
            Class::Druid => DRUID_BIS,
            Class::Warlock => WARLOCK_BIS,
            Class::Hunter => HUNTER_BIS,
            Class::Mage => MAGE_BIS,
            Class::Priest => PRIEST_BIS,
            Class::Rogue => ROGUE_BIS,
            Class::Shaman => SHAMAN_BIS,
            Class::Paladin => PALADIN_BIS,
            Class::DeathKnight => &[],
        }
    }
}
