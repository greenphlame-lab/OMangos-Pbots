//! The boost plugin's data model: typed tables of ids/locations, ported from the Eluna `boost_*.lua`.
//!
//! The active table set is chosen at runtime by core expansion. Only vanilla is ported so far; the
//! TBC/WotLK arms in [`active`] light up when their `vanilla`-shaped modules land.

use mangos_plugin_sdk::prelude::*;

pub mod vanilla;

/// A city the boost can teleport the player to.
pub struct City {
    pub name: &'static str,
    pub at: Position,
}

/// One slot of a BiS set: the equipment-slot index and the item entry (`0` = leave the slot empty,
/// matching the Lua's `{ Slot, 0 }` rows).
pub struct Gear {
    pub slot: u8,
    pub item: u32,
}

/// A named pre-raid BiS set (one role/spec) for a class.
pub struct BisSet {
    pub name: &'static str,
    pub items: &'static [Gear],
}

/// The full per-expansion boost data, as static tables. Implemented once per expansion; the lookups
/// that the Lua keyed by class/team/race become typed methods here.
pub trait Tables: Sync {
    /// The profession/secondary-skill cap (vanilla: 300).
    fn max_skill(&self) -> u16;
    /// The level the boost grants (vanilla: 60).
    fn max_level(&self) -> u32;
    /// The bag the boost equips in every bag slot.
    fn best_bag(&self) -> u32;
    /// The quiver the boost equips in the first bag slot for hunters.
    fn best_quiver(&self) -> u32;
    /// The team's capital city.
    fn main_city(&self, team: Team) -> &'static City;
    /// The race's own capital (Ironforge for dwarves/gnomes, Darnassus for night elves, …), or
    /// `None` when it is the team capital already (humans, orcs/trolls).
    fn secondary_city(&self, race: Race) -> Option<&'static City>;
    /// The race's faction mount item.
    fn mount(&self, race: Race) -> Option<u32>;
    /// Spells every boosted character learns (first aid/cooking/fishing/riding ranks).
    fn common_spells(&self) -> &'static [u32];
    /// Reputations maxed for everyone (Booty Bay, Argent Dawn, …).
    fn common_rep(&self) -> &'static [u32];
    /// Reputations maxed per team (capital cities + PvP factions).
    fn faction_rep(&self, team: Team) -> &'static [u32];
    /// The secondary-skill id a just-learned profession `learn_spell` corresponds to.
    fn profession_skill(&self, learn_spell: u32) -> Option<u16>;
    /// Attunement/raid-access quests completed per team.
    fn attune_quests(&self, team: Team) -> &'static [u32];
    /// Attunement key items granted (if not already held).
    fn attune_items(&self) -> &'static [u32];
    /// Class+team flavor quests (poison/pet/stance/form quests) completed.
    fn class_faction_quests(&self, team: Team, class: Class) -> &'static [u32];
    /// Class flavor quests not gated on faction (totems, seals).
    fn class_quests(&self, class: Class) -> &'static [u32];
    /// The class trainer's location for a team, if one is mapped.
    fn class_trainer(&self, team: Team, class: Class) -> Option<&'static Position>;
    /// Class spells/proficiencies learned by the boost.
    fn class_spells(&self, class: Class) -> &'static [u32];
    /// Extra class reward items granted (idols, summoned-mount items).
    fn class_items(&self, class: Class) -> &'static [u32];
    /// The class's pre-raid BiS sets (one per role/spec), shown in the gossip submenu.
    fn class_bis(&self, class: Class) -> &'static [BisSet];
}

/// The boost tables for the running core's expansion.
#[must_use]
pub fn active() -> &'static dyn Tables {
    // Only vanilla is ported so far; the TBC (1) / WotLK (2) arms land with their tables. On a
    // vanilla core `get_core_expansion()` is 0, so this is exact today.
    &vanilla::VANILLA
}

// Equipment-slot indices used by the BiS tables — named for readability and to match `globals.lua`'s
// slot map. They mirror `Slot::index()`; `Slot::from_index` skips any with no vanilla equip slot
// (the Lua's `Relic` = 28, which never equipped on a vanilla core either).
pub(crate) const HEAD: u8 = 0;
pub(crate) const NECK: u8 = 1;
pub(crate) const SHOULDERS: u8 = 2;
pub(crate) const BACK: u8 = 14;
pub(crate) const CHEST: u8 = 4;
pub(crate) const WRIST: u8 = 8;
pub(crate) const HANDS: u8 = 9;
pub(crate) const WAIST: u8 = 5;
pub(crate) const LEGS: u8 = 6;
pub(crate) const FEET: u8 = 7;
pub(crate) const RING1: u8 = 10;
pub(crate) const RING2: u8 = 11;
pub(crate) const TRINKET1: u8 = 12;
pub(crate) const TRINKET2: u8 = 13;
pub(crate) const MAIN_HAND: u8 = 15;
pub(crate) const OFF_HAND: u8 = 16;
pub(crate) const RANGED: u8 = 17;
pub(crate) const RELIC: u8 = 28;
