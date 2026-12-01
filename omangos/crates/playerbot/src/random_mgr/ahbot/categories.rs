//! AHbot item categories — a data-driven port of the C++ `ahbot::CategoryList`.
//!
//! upstream: `playerbots/ahbot/Category.{h,cpp}`, `ConsumableCategory.h`, `TradeCategory.{h,cpp}`,
//! and `ItemBag.cpp`'s `CategoryList` ctor (the registration order).
//!
//! The C++ `CategoryList` registers SUBCATEGORIES, not the broad `Trade`/`Consumable` bases: five
//! per-consumable buckets (alchemy / scroll / food / bandage / enchant) and, per crafting
//! profession, a reagent and a craft `TradeSkill` bucket. Because `TradeSkill` is parameterized by
//! skill id, the registry is a data-carrying [`Category`] enum enumerated once in [`ALL`] (the C++
//! registration order). Each entry is wrapped per quality (`QualityCategoryWrapper`), so the bag key
//! is a [`Cell`] = `(category, quality)` and grey (POOR) items are never posted.
//!
//! The broad [`Category::Trade`] base still exists (it is the precondition every `TradeSkill` shares,
//! mirroring the C++ `Trade` base class) but is deliberately NOT in [`ALL`] — only its per-skill
//! subcategories are auctioned.

use playerbot_world::BotItemPrototype;

use crate::itempool::equip_filter::item_class;
use crate::itempool::manager::SkillMembership;
use crate::itempool::rarity::quality;

// Trade-goods subclasses the `DevicesAndParts` category matches. upstream: ItemPrototype.h
// `ITEM_SUBCLASS_PARTS` (1), `ITEM_SUBCLASS_EXPLOSIVES` (2), `ITEM_SUBCLASS_DEVICES` (3).
const TRADE_SUBCLASS_PARTS: u32 = 1;
const TRADE_SUBCLASS_EXPLOSIVES: u32 = 2;
const TRADE_SUBCLASS_DEVICES: u32 = 3;

// Consumable subclasses (`enum ItemSubclassConsumable` in classic `ItemPrototype.h`).
/// `ITEM_SUBCLASS_CONSUMABLE` — the generic "consumable" subclass (food/drink on `MANGOSBOT_ZERO`).
const CONSUMABLE_SUBCLASS_GENERIC: u32 = 0;
const CONSUMABLE_SUBCLASS_POTION: u32 = 1;
const CONSUMABLE_SUBCLASS_ELIXIR: u32 = 2;
const CONSUMABLE_SUBCLASS_FLASK: u32 = 3;
const CONSUMABLE_SUBCLASS_SCROLL: u32 = 4;
const CONSUMABLE_SUBCLASS_FOOD: u32 = 5;
const CONSUMABLE_SUBCLASS_ITEM_ENHANCEMENT: u32 = 6;
const CONSUMABLE_SUBCLASS_BANDAGE: u32 = 7;
const CONSUMABLE_SUBCLASS_CONSUMABLE_OTHER: u32 = 8;

/// The lowest auctionable quality — grey/POOR is never posted. upstream: `CategoryList::Add` loops
/// `ITEM_QUALITY_NORMAL..=ITEM_QUALITY_LEGENDARY`.
pub const MIN_QUALITY: u32 = quality::NORMAL;
/// The highest auctionable quality. upstream: the same `CategoryList::Add` loop bound.
pub const MAX_QUALITY: u32 = quality::LEGENDARY;

/// A consumable subcategory. upstream: the `ahbot::Alchemy`/`Scroll`/`Food`/`Bandage`/`ItemEnchant`
/// subclasses of `ahbot::Consumable`, each = `Consumable::Contains` + a subclass test.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Consumable {
    /// Potions, elixirs, flasks. upstream: `ahbot::Alchemy` (`consumables.alchemy`).
    Alchemy,
    /// Scrolls and item enhancements (sharpening stones, …). upstream: `ahbot::Scroll`.
    Scroll,
    /// Food and drink. On vanilla (`MANGOSBOT_ZERO`) this also covers the generic CONSUMABLE
    /// subclass. upstream: `ahbot::Food` (`consumables.food`).
    Food,
    /// Bandages. upstream: `ahbot::Bandage` (`consumables.bandage`).
    Bandage,
    /// Item enchants (the `CONSUMABLE_OTHER` subclass). upstream: `ahbot::ItemEnchant`.
    Enchant,
}

impl Consumable {
    /// Whether `sub_class` (of a `CONSUMABLE`-class item) belongs to this subcategory. upstream: each
    /// subclass's `Contains` subclass test.
    const fn matches_subclass(self, sub_class: u32) -> bool {
        match self {
            Consumable::Alchemy => matches!(
                sub_class,
                CONSUMABLE_SUBCLASS_POTION | CONSUMABLE_SUBCLASS_ELIXIR | CONSUMABLE_SUBCLASS_FLASK
            ),
            Consumable::Scroll => matches!(
                sub_class,
                CONSUMABLE_SUBCLASS_SCROLL | CONSUMABLE_SUBCLASS_ITEM_ENHANCEMENT
            ),
            // `MANGOSBOT_ZERO` (vanilla) folds the generic CONSUMABLE subclass into Food.
            Consumable::Food => matches!(
                sub_class,
                CONSUMABLE_SUBCLASS_FOOD | CONSUMABLE_SUBCLASS_GENERIC
            ),
            Consumable::Bandage => sub_class == CONSUMABLE_SUBCLASS_BANDAGE,
            Consumable::Enchant => sub_class == CONSUMABLE_SUBCLASS_CONSUMABLE_OTHER,
        }
    }

    /// The `GetName` suffix segment (`"consumables.<x>"`). upstream: each subclass's `GetName`.
    const fn name(self) -> &'static str {
        match self {
            Consumable::Alchemy => "consumables.alchemy",
            Consumable::Scroll => "consumables.scroll",
            Consumable::Food => "consumables.food",
            Consumable::Bandage => "consumables.bandage",
            Consumable::Enchant => "consumables.enchant",
        }
    }
}

/// A crafting/gathering profession a `TradeSkill` category is keyed on. upstream: the `SKILL_*` ids
/// the `ahbot::TradeSkill` switch maps to `"trade.<name>"`. (`JEWELCRAFTING` is TBC+ and absent.)
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Profession {
    Tailoring,
    Leatherworking,
    Engineering,
    Blacksmithing,
    Alchemy,
    Enchanting,
    Fishing,
    FirstAid,
    Cooking,
    Mining,
    Herbalism,
    Skinning,
}

impl Profession {
    /// The `SkillLine` id. upstream: the `SKILL_*` constants in `SharedDefines.h`.
    const fn skill_id(self) -> u32 {
        match self {
            Profession::FirstAid => 129,
            Profession::Blacksmithing => 164,
            Profession::Leatherworking => 165,
            Profession::Alchemy => 171,
            Profession::Herbalism => 182,
            Profession::Cooking => 185,
            Profession::Mining => 186,
            Profession::Tailoring => 197,
            Profession::Engineering => 202,
            Profession::Enchanting => 333,
            Profession::Fishing => 356,
            Profession::Skinning => 393,
        }
    }

    /// The reagent-variant name (`"trade.<skill>"`). upstream: `TradeSkill::GetName` with `reagent`.
    const fn reagent_name(self) -> &'static str {
        match self {
            Profession::Tailoring => "trade.tailoring",
            Profession::Leatherworking => "trade.leatherworking",
            Profession::Engineering => "trade.engineering",
            Profession::Blacksmithing => "trade.blacksmithing",
            Profession::Alchemy => "trade.alchemy",
            Profession::Enchanting => "trade.enchanting",
            Profession::Fishing => "trade.fishing",
            Profession::FirstAid => "trade.firstaid",
            Profession::Cooking => "trade.cooking",
            Profession::Mining => "trade.mining",
            Profession::Herbalism => "trade.herbalism",
            Profession::Skinning => "trade.skinning",
        }
    }

    /// The craft-variant name (`"trade.<skill>.craft"`). upstream: `TradeSkill::GetName` without
    /// `reagent`. (The gather skills — mining/herbalism/skinning — have no craft variant in [`ALL`];
    /// their names are still defined here so the match stays total.)
    const fn craft_name(self) -> &'static str {
        match self {
            Profession::Tailoring => "trade.tailoring.craft",
            Profession::Leatherworking => "trade.leatherworking.craft",
            Profession::Engineering => "trade.engineering.craft",
            Profession::Blacksmithing => "trade.blacksmithing.craft",
            Profession::Alchemy => "trade.alchemy.craft",
            Profession::Enchanting => "trade.enchanting.craft",
            Profession::Fishing => "trade.fishing.craft",
            Profession::FirstAid => "trade.firstaid.craft",
            Profession::Cooking => "trade.cooking.craft",
            Profession::Mining => "trade.mining.craft",
            Profession::Herbalism => "trade.herbalism.craft",
            Profession::Skinning => "trade.skinning.craft",
        }
    }
}

/// An AHbot category. upstream: the `ahbot::Category` subclasses. Most are class-level; `Consumable`
/// carries its subcategory and `TradeSkill` its profession + reagent/craft flag (the parameterized
/// registrations from `ItemBag.cpp`'s `CategoryList`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    /// Weapons and armor above item level 1. upstream: `ahbot::Equip`.
    Equip,
    /// Quivers and ammo pouches above item level 1. upstream: `ahbot::Quiver`.
    Quiver,
    /// Bags and containers. upstream: `ahbot::Container`.
    Container,
    /// Ammunition. upstream: `ahbot::Projectile`.
    Projectile,
    /// Recipes and patterns. upstream: `ahbot::Recipe`.
    Recipe,
    /// A consumable subcategory. upstream: the `ahbot::Consumable` subclasses.
    Consumable(Consumable),
    /// Reagents. upstream: `ahbot::Reagent`.
    Reagent,
    /// Quest items. upstream: `ahbot::Quest`.
    Quest,
    /// Engineering devices, parts, and explosives. upstream: `ahbot::DevicesAndParts`.
    DevicesAndParts,
    /// A per-profession trade bucket — reagents of (`reagent = true`) or items crafted by
    /// (`reagent = false`) a profession. upstream: `ahbot::TradeSkill`.
    TradeSkill {
        /// The profession the bucket is keyed on.
        skill: Profession,
        /// `true` = reagents the profession consumes; `false` = items the profession crafts.
        reagent: bool,
    },
    /// The broad trade-goods base. upstream: `ahbot::Trade` — a precondition base, NOT registered in
    /// [`ALL`]; only its `TradeSkill` subcategories are auctioned. Defined so the throttle/mail tests
    /// (and any direct categorization) can name it.
    Trade,
}

/// Every *registered* category, in the C++ `CategoryList` ctor order (`ItemBag.cpp`). The broad
/// `Trade`/`Consumable` bases are intentionally absent — only the subcategories below are auctioned.
///
/// Coverage caveat (faithful): a trade good / consumable matching none of these subcategories is not
/// auctioned, exactly as upstream. `Reagent` + `DevicesAndParts` + the per-profession `TradeSkill`
/// set + the consumable subcategories are the full intended coverage; the bag-build path logs any
/// item left uncovered so the deliberate gap does not read as a bug.
pub const ALL: [Category; 34] = [
    Category::Equip,
    Category::Quiver,
    Category::Container,
    Category::Projectile,
    Category::Recipe,
    Category::Consumable(Consumable::Alchemy),
    Category::Consumable(Consumable::Scroll),
    Category::Consumable(Consumable::Food),
    Category::Consumable(Consumable::Bandage),
    Category::Consumable(Consumable::Enchant),
    Category::Reagent,
    Category::Quest,
    Category::DevicesAndParts,
    // TradeSkill reagent variants (12, incl. the three gather skills).
    Category::TradeSkill {
        skill: Profession::Tailoring,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::Leatherworking,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::Engineering,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::Blacksmithing,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::Alchemy,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::Enchanting,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::Fishing,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::FirstAid,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::Cooking,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::Mining,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::Herbalism,
        reagent: true,
    },
    Category::TradeSkill {
        skill: Profession::Skinning,
        reagent: true,
    },
    // TradeSkill craft variants (9 — the same minus the gather skills).
    Category::TradeSkill {
        skill: Profession::Tailoring,
        reagent: false,
    },
    Category::TradeSkill {
        skill: Profession::Leatherworking,
        reagent: false,
    },
    Category::TradeSkill {
        skill: Profession::Engineering,
        reagent: false,
    },
    Category::TradeSkill {
        skill: Profession::Blacksmithing,
        reagent: false,
    },
    Category::TradeSkill {
        skill: Profession::Alchemy,
        reagent: false,
    },
    Category::TradeSkill {
        skill: Profession::Enchanting,
        reagent: false,
    },
    Category::TradeSkill {
        skill: Profession::Fishing,
        reagent: false,
    },
    Category::TradeSkill {
        skill: Profession::FirstAid,
        reagent: false,
    },
    Category::TradeSkill {
        skill: Profession::Cooking,
        reagent: false,
    },
];

/// The broad `Trade::Contains` precondition every `TradeSkill` shares: trade goods, miscellaneous, or
/// reagents. upstream: `ahbot::Trade::Contains` (the `MANGOSBOT_ZERO`/vanilla form, which excludes
/// the TBC+ `GEM` class).
fn trade_contains(proto: &BotItemPrototype) -> bool {
    let class = proto.class_id;
    class == item_class::TRADE_GOODS
        || class == item_class::MISC
        || class == item_class::REAGENT
        // GEM is a TBC+ class (`#ifndef MANGOSBOT_ZERO`); absent on vanilla.
        || (cfg!(not(feature = "vanilla")) && class == item_class::GEM)
}

impl Category {
    /// Whether `proto` belongs to this category. `skills` resolves the itempool-backed `TradeSkill`
    /// reagent/craft predicates (unused by every other variant). upstream: each `Category::Contains`.
    #[must_use]
    pub fn contains(self, proto: &BotItemPrototype, skills: &dyn SkillMembership) -> bool {
        let class = proto.class_id;
        match self {
            Category::Equip => {
                (class == item_class::WEAPON || class == item_class::ARMOR) && proto.item_level > 1
            }
            Category::Quiver => class == item_class::QUIVER && proto.item_level > 1,
            Category::Container => class == item_class::CONTAINER,
            Category::Projectile => class == item_class::PROJECTILE,
            Category::Recipe => class == item_class::RECIPE,
            Category::Consumable(kind) => {
                class == item_class::CONSUMABLE && kind.matches_subclass(proto.sub_class)
            }
            Category::Reagent => class == item_class::REAGENT,
            Category::Quest => class == item_class::QUEST,
            Category::DevicesAndParts => {
                class == item_class::TRADE_GOODS
                    && matches!(
                        proto.sub_class,
                        TRADE_SUBCLASS_PARTS | TRADE_SUBCLASS_EXPLOSIVES | TRADE_SUBCLASS_DEVICES
                    )
            }
            Category::TradeSkill { skill, reagent } => {
                trade_contains(proto)
                    && if reagent {
                        skills.used_by_skill(proto.item_id, skill.skill_id())
                    } else {
                        skills.crafted_by_skill(proto.item_id, skill.skill_id())
                    }
            }
            Category::Trade => trade_contains(proto),
        }
    }

    /// The stable category name, used for config keys, stats, and `Cell` display. upstream:
    /// `Category::GetName`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Category::Equip => "equip",
            Category::Quiver => "quiver",
            Category::Container => "container",
            Category::Projectile => "projectile",
            Category::Recipe => "recipe",
            Category::Consumable(kind) => kind.name(),
            Category::Reagent => "reagent",
            Category::Quest => "quest",
            Category::DevicesAndParts => "devices",
            Category::TradeSkill { skill, reagent } => {
                if reagent {
                    skill.reagent_name()
                } else {
                    skill.craft_name()
                }
            }
            Category::Trade => "trade",
        }
    }

    /// The most auctions of one item id this category allows live at once. upstream: each category's
    /// `defaultMaxType` (`GetMaxAllowedItemAuctionCount`).
    #[must_use]
    pub fn default_max_item_count(self) -> u32 {
        match self {
            Category::Consumable(_) => 10,
            Category::Quest
            | Category::Projectile
            | Category::TradeSkill { .. }
            | Category::Trade => 5,
            Category::Equip
            | Category::Quiver
            | Category::Container
            | Category::Recipe
            | Category::Reagent
            | Category::DevicesAndParts => 1,
        }
    }

    /// The maximum stack size to roll for a new auction of `proto`. `rarity_multiplier` is the
    /// pricing rarity factor (`PricingStrategy::GetRarityPriceMultiplier`), not the raw drop rarity.
    /// upstream: each category's `GetStackCount` (the base divides the item's max stack by the rarity
    /// factor; equip/quiver/recipe/container are singletons; projectiles stack fully).
    #[must_use]
    pub fn stack_count(self, max_stack: u32, item_quality: u32, rarity_multiplier: f64) -> u32 {
        match self {
            Category::Equip | Category::Quiver | Category::Recipe | Category::Container => 1,
            Category::Projectile => max_stack.max(1),
            Category::Consumable(_)
            | Category::Reagent
            | Category::Quest
            | Category::DevicesAndParts
            | Category::TradeSkill { .. }
            | Category::Trade => {
                if item_quality > quality::UNCOMMON {
                    return 1;
                }
                let scaled = f64::from(max_stack.max(1)) / rarity_multiplier.max(f64::MIN_POSITIVE);
                // upstream: `(uint32)std::max(1.0, GetMaxStackSize() / rarity)`.
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "scaled is a small positive stack size floored to u32, as upstream"
                )]
                let n = scaled.max(1.0) as u32;
                n.max(1)
            }
        }
    }
}

/// A `(category, quality)` cell — the bag key the C++ `QualityCategoryWrapper` forms. upstream:
/// the per-quality wrapping in `CategoryList::Add`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    /// The base category.
    pub category: Category,
    /// The item quality (`ITEM_QUALITY_NORMAL..=ITEM_QUALITY_LEGENDARY`).
    pub quality: u32,
}

/// The cells `proto` belongs to (one per matching registered category, all sharing the item's
/// quality), or empty when its quality is out of the auctionable band. `skills` resolves the
/// itempool-backed `TradeSkill` predicates. upstream: the `for each category: if Contains` loop in
/// `ItemBag::Add`, combined with the per-quality wrapper.
#[must_use]
pub fn cells_for(proto: &BotItemPrototype, skills: &dyn SkillMembership) -> Vec<Cell> {
    if !(MIN_QUALITY..=MAX_QUALITY).contains(&proto.quality) {
        return Vec::new();
    }
    ALL.iter()
        .filter(|cat| cat.contains(proto, skills))
        .map(|&category| Cell {
            category,
            quality: proto.quality,
        })
        .collect()
}

/// The quality word in a cell's display name. EPIC and LEGENDARY both render "epic", matching the C++
/// `QualityCategoryWrapper` switch (so their supply multipliers share a key). upstream: that switch.
#[must_use]
pub fn quality_word(quality: u32) -> &'static str {
    match quality {
        quality::POOR => "gray",
        quality::NORMAL => "white",
        quality::UNCOMMON => "green",
        quality::RARE => "blue",
        _ => "epic",
    }
}

impl Cell {
    /// The supply-multiplier key: `"<category>.<qualityword>"`. upstream: `QualityCategoryWrapper`'s
    /// `GetDisplayName` (`combinedName`).
    #[must_use]
    pub fn display_name(self) -> String {
        format!("{}.{}", self.category.name(), quality_word(self.quality))
    }

    /// The demand-multiplier / history key: the base category name (no quality). upstream: the
    /// `category->GetName()` used in `GetCategoryPriceMultiplier` and `AddToHistory`.
    #[must_use]
    pub fn demand_key(self) -> &'static str {
        self.category.name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `SkillMembership` that answers from explicit `(item, skill)` reagent/craft sets — lets the
    /// `TradeSkill` predicate be exercised without an installed itempool.
    #[derive(Default)]
    struct FakeSkills {
        reagent_of: Vec<(u32, u32)>,
        crafted_by: Vec<(u32, u32)>,
    }

    impl SkillMembership for FakeSkills {
        fn used_by_skill(&self, item_id: u32, skill_id: u32) -> bool {
            self.reagent_of.contains(&(item_id, skill_id))
        }
        fn crafted_by_skill(&self, item_id: u32, skill_id: u32) -> bool {
            self.crafted_by.contains(&(item_id, skill_id))
        }
    }

    fn proto(class: u32, sub: u32, quality_v: u32, item_level: u32) -> BotItemPrototype {
        BotItemPrototype {
            class_id: class,
            sub_class: sub,
            quality: quality_v,
            item_level,
            ..BotItemPrototype::default()
        }
    }

    #[test]
    fn equip_requires_weapon_or_armor_above_level_one() {
        let skills = FakeSkills::default();
        assert!(
            Category::Equip.contains(&proto(item_class::WEAPON, 0, quality::RARE, 10), &skills)
        );
        assert!(
            Category::Equip.contains(&proto(item_class::ARMOR, 1, quality::NORMAL, 2), &skills)
        );
        // Item level 1 is excluded (starter/no-stat gear).
        assert!(
            !Category::Equip.contains(&proto(item_class::ARMOR, 1, quality::NORMAL, 1), &skills)
        );
        assert!(!Category::Equip.contains(
            &proto(item_class::CONSUMABLE, 0, quality::NORMAL, 10),
            &skills
        ));
    }

    #[test]
    fn consumable_subcategories_split_by_subclass() {
        let skills = FakeSkills::default();
        let alchemy = Category::Consumable(Consumable::Alchemy);
        let food = Category::Consumable(Consumable::Food);
        let bandage = Category::Consumable(Consumable::Bandage);

        // A potion (subclass 1) is alchemy, not food.
        let potion = proto(
            item_class::CONSUMABLE,
            CONSUMABLE_SUBCLASS_POTION,
            quality::NORMAL,
            0,
        );
        assert!(alchemy.contains(&potion, &skills));
        assert!(!food.contains(&potion, &skills));

        // The generic CONSUMABLE subclass (0) folds into food on vanilla.
        let generic = proto(
            item_class::CONSUMABLE,
            CONSUMABLE_SUBCLASS_GENERIC,
            quality::NORMAL,
            0,
        );
        assert!(food.contains(&generic, &skills));
        assert!(!alchemy.contains(&generic, &skills));

        // A bandage (subclass 7) is only bandage.
        let band = proto(
            item_class::CONSUMABLE,
            CONSUMABLE_SUBCLASS_BANDAGE,
            quality::NORMAL,
            0,
        );
        assert!(bandage.contains(&band, &skills));
        assert!(!alchemy.contains(&band, &skills));
    }

    #[test]
    fn devices_match_only_their_trade_subclasses() {
        let skills = FakeSkills::default();
        assert!(Category::DevicesAndParts.contains(
            &proto(
                item_class::TRADE_GOODS,
                TRADE_SUBCLASS_DEVICES,
                quality::UNCOMMON,
                0
            ),
            &skills,
        ));
        // Plain trade goods (cloth) are not devices.
        assert!(!Category::DevicesAndParts.contains(
            &proto(item_class::TRADE_GOODS, 5, quality::NORMAL, 0),
            &skills,
        ));
    }

    #[test]
    fn trade_skill_reagent_needs_both_class_and_skill_membership() {
        // Tailoring (197) reagent: Bolt of Linen Cloth (id 2589) used by tailoring.
        let cat = Category::TradeSkill {
            skill: Profession::Tailoring,
            reagent: true,
        };
        let skills = FakeSkills {
            reagent_of: vec![(2589, 197)],
            ..FakeSkills::default()
        };
        let mut cloth = proto(item_class::TRADE_GOODS, 5, quality::NORMAL, 0);
        cloth.item_id = 2589;
        assert!(cat.contains(&cloth, &skills));

        // Same item, but the skill set doesn't know it → no match (class precondition alone is not
        // enough).
        assert!(!cat.contains(&cloth, &FakeSkills::default()));

        // A consumable can never match a TradeSkill (fails the Trade precondition).
        let mut potion = proto(
            item_class::CONSUMABLE,
            CONSUMABLE_SUBCLASS_POTION,
            quality::NORMAL,
            0,
        );
        potion.item_id = 2589;
        assert!(!cat.contains(&potion, &skills));
    }

    #[test]
    fn trade_skill_craft_uses_the_craft_predicate() {
        // Engineering (202) craft variant: an item created by an engineering spell.
        let cat = Category::TradeSkill {
            skill: Profession::Engineering,
            reagent: false,
        };
        let skills = FakeSkills {
            crafted_by: vec![(4359, 202)], // Handful of Copper Bolts, crafted
            ..FakeSkills::default()
        };
        let mut part = proto(
            item_class::TRADE_GOODS,
            TRADE_SUBCLASS_PARTS,
            quality::NORMAL,
            0,
        );
        part.item_id = 4359;
        assert!(cat.contains(&part, &skills));
        // The reagent predicate must not satisfy a craft category.
        let reagent_only = FakeSkills {
            reagent_of: vec![(4359, 202)],
            ..FakeSkills::default()
        };
        assert!(!cat.contains(&part, &reagent_only));
    }

    #[test]
    fn poor_quality_lands_in_no_cell() {
        let skills = FakeSkills::default();
        let grey = proto(item_class::WEAPON, 0, quality::POOR, 10);
        assert!(cells_for(&grey, &skills).is_empty());
    }

    #[test]
    fn a_reagent_lands_in_the_reagent_cell() {
        let skills = FakeSkills::default();
        // A green reagent (class REAGENT) lands in the Reagent cell at its own quality.
        let reagent = proto(item_class::REAGENT, 0, quality::UNCOMMON, 0);
        let cells = cells_for(&reagent, &skills);
        assert!(cells.contains(&Cell {
            category: Category::Reagent,
            quality: quality::UNCOMMON,
        }));
    }

    #[test]
    fn names_follow_the_upstream_scheme() {
        assert_eq!(
            Category::Consumable(Consumable::Alchemy).name(),
            "consumables.alchemy"
        );
        assert_eq!(
            Category::TradeSkill {
                skill: Profession::Tailoring,
                reagent: true
            }
            .name(),
            "trade.tailoring"
        );
        assert_eq!(
            Category::TradeSkill {
                skill: Profession::FirstAid,
                reagent: false
            }
            .name(),
            "trade.firstaid.craft"
        );
    }

    #[test]
    fn registry_has_the_expected_shape() {
        // 5 class-level + 5 consumable subcats + 3 (reagent/quest/devices) + 12 reagent + 9 craft.
        assert_eq!(ALL.len(), 34);
        // The broad Trade base is deliberately NOT registered.
        assert!(!ALL.contains(&Category::Trade));
        // Twelve reagent variants, nine craft variants.
        let reagent = ALL
            .iter()
            .filter(|c| matches!(c, Category::TradeSkill { reagent: true, .. }))
            .count();
        let craft = ALL
            .iter()
            .filter(|c| matches!(c, Category::TradeSkill { reagent: false, .. }))
            .count();
        assert_eq!((reagent, craft), (12, 9));
    }

    #[test]
    fn stack_count_is_one_for_equip_and_full_for_projectiles() {
        assert_eq!(Category::Equip.stack_count(20, quality::NORMAL, 1.0), 1);
        assert_eq!(
            Category::Projectile.stack_count(200, quality::NORMAL, 1.0),
            200
        );
        // Rare consumables collapse to a single unit.
        assert_eq!(
            Category::Consumable(Consumable::Alchemy).stack_count(20, quality::RARE, 1.0),
            1
        );
        // Common reagents scale the stack down by the rarity factor.
        assert_eq!(Category::Reagent.stack_count(20, quality::NORMAL, 2.0), 10);
    }
}
