//! The instant-max-level boost, as a **service a ruleset can refuse**.
//!
//! Moved here from the standalone `boost` plugin, which had a hole it could not close: it could be asked
//! to hand level 60 and full pre-raid BiS to a character whose whole Aura was that it must not be given
//! anything. Neither plugin could prevent it, because a plugin's KV is scoped to that plugin — the boost
//! had no way to ask what Aura a character was on, and no contract addition short of a cross-plugin read
//! would have given it one.
//!
//! Living in the same component as the ruleset makes that a one-line check ([`may_boost`]) instead of a
//! contract change. It also makes the boost what it always logically was: not a rival to the Auras but
//! one of the things an Aura decides you may or may not have.
//!
//! Everything the old plugin did is preserved — the max-level grant, the pre-raid BiS sets, the class
//! spells and proficiencies, the maxed reputations and secondary skills, riding and the racial mount,
//! flavour and attunement quests, and the capital/trainer teleports. What changed is that each of them
//! is now gated, and that the boost also *closes the choice* rather than sitting outside it.

use mangos_plugin_sdk::prelude::*;

use crate::record::Aura;

pub mod data;

use data::active;

/// The standing the boost grants for every listed faction (Exalted; the Lua's `214748364`).
const MAX_STANDING: i32 = 214_748_364;
/// The value a granted riding skill is set to (apprentice/journeyman threshold).
const RIDING_VALUE: u16 = 150;
/// The copper the boost hands out (the Lua's `1000000000`).
const BOOST_COINAGE: u64 = 1_000_000_000;

// Secondary-skill ids the boost maxes for everyone. upstream: `globals.lua` had these inline.
const SKILL_FIRST_AID: u16 = 129;
const SKILL_COOKING: u16 = 185;
const SKILL_FISHING: u16 = 356;
/// The Riding skill every faction mount requires at rank 150.
const SKILL_RIDING: u16 = 762;

/// Where the Aura NPC is placed, one per starting area, so every new character has one within reach of
/// where it wakes up.
///
/// These are the **character-create positions** from `playercreateinfo`, not hand-picked spots. Two
/// reasons: they are guaranteed-valid ground (a hand-picked offset can land inside a rock or off a
/// ledge, and a plugin cannot check terrain), and they put the NPC exactly where a new character
/// appears — which is the whole point, since this is the way back to a menu somebody closed.
///
/// Six entries cover all eight races: gnomes start with dwarves, trolls with orcs.
///
/// A GM can move or delete any of them afterwards; they are ordinary spawns owned by this plugin, and
/// uninstalling removes them.
pub const START_ZONES: &[(&str, Position)] = &[
    // Northshire Valley — human.
    (
        "shroomie_elwynn",
        Position {
            map: 0,
            x: -8932.369,
            y: -135.82732,
            z: 83.03286,
            o: 2.4857898,
        },
    ),
    // Coldridge Valley — dwarf, gnome.
    (
        "shroomie_dun_morogh",
        Position {
            map: 0,
            x: -6214.5854,
            y: 329.7862,
            z: 383.53738,
            o: 3.436127,
        },
    ),
    // Deathknell — undead.
    (
        "shroomie_tirisfal",
        Position {
            map: 0,
            x: 1656.4581,
            y: 1674.1259,
            z: 120.71908,
            o: 0.44869137,
        },
    ),
    // Valley of Trials — orc, troll.
    (
        "shroomie_durotar",
        Position {
            map: 1,
            x: -607.63934,
            y: -4253.3228,
            z: 38.956226,
            o: 3.0213866,
        },
    ),
    // Shadowglen — night elf.
    (
        "shroomie_teldrassil",
        Position {
            map: 1,
            x: 10329.543,
            y: 827.4017,
            z: 1326.3678,
            o: 2.9591947,
        },
    ),
    // Camp Narache — tauren.
    (
        "shroomie_mulgore",
        Position {
            map: 1,
            x: -2912.9531,
            y: -259.6672,
            z: 53.048878,
            o: 2.8476892,
        },
    ),
];

/// Whether a character carrying `aura` may be handed the boost at all.
///
/// The rule the standalone plugin could not enforce, and the reason the boost lives inside this one.
/// Only [`Aura::Unknown`] is refused, and it is refused whatever an operator configures: that Aura is a
/// token this build cannot read, belonging to a character who chose *something* — quite possibly an Aura
/// whose entire point was that it must never be handed levels or gear. Granting a boost is the one thing
/// here that cannot be taken back, so it is the one place to fail closed.
///
/// A GM can still put such a character on a known Aura (`.ruleset set`) or clear it (`.ruleset unclaim`),
/// so this is a locked door with a key, not a dead end.
#[must_use]
pub const fn may_boost(aura: Option<Aura>) -> bool {
    !matches!(aura, Some(Aura::Unknown))
}

/// The full max-level boost: level, bags, reputations, spells, quests, skills, mount, attunements,
/// class items, and gold. Mirrors the Lua `OnGossipSelect` boost arm.
pub fn boost_character(player: Player<'_>) {
    let tables = active();
    let Some(class) = player.class() else {
        return;
    };
    let Some(race) = player.race() else {
        return;
    };
    let team = player.team();

    player.set_level(tables.max_level());

    // Bags (equipped-bag slots 0..=3); a hunter's first slot gets the quiver instead.
    for index in 0..4u8 {
        let bag = if index == 0 && class == Class::Hunter {
            tables.best_quiver()
        } else {
            tables.best_bag()
        };
        let slot = Slot::bag(index);
        if let Some(old) = player.equipped_item(slot)
            && old.entry().unwrap_or(0) != bag
        {
            player.remove_item(&old, old.count().unwrap_or(1));
        }
        if let Some(item) = player.add_item(bag, 1) {
            player.equip_item(&item, slot);
        }
    }

    // Reputations: the shared set plus the team set, all maxed.
    let reputations: Vec<(u32, i32)> = tables
        .common_rep()
        .iter()
        .chain(tables.faction_rep(team))
        .map(|&faction| (faction, MAX_STANDING))
        .collect();
    player.set_reputations(&reputations);

    // Spells and proficiencies.
    player.learn_spells(tables.common_spells());
    player.learn_spells(tables.class_spells(class));

    // Flavor / class quests.
    player.finish_quests(tables.class_faction_quests(team, class));
    player.finish_quests(tables.class_quests(class));

    // Secondary skills.
    let max_skill = tables.max_skill();
    player.set_skill(SKILL_FIRST_AID, max_skill, max_skill);
    player.set_skill(SKILL_COOKING, max_skill, max_skill);
    player.set_skill(SKILL_FISHING, max_skill, max_skill);

    // Riding skill + the racial mount. Faction mounts require skill 762 (Riding) at rank 150, so
    // grant it directly like the other secondary skills above. The old racial riding line (713)
    // does not unlock a 1.12 mount, and learning a riding *spell* does not create skill 762 (a
    // Rank skill the engine never auto-adds), so the boosted mount was unusable.
    player.set_skill(SKILL_RIDING, RIDING_VALUE, RIDING_VALUE);
    if let Some(mount) = tables.mount(race) {
        // The granted mount item lands in the player's bags; we don't need the handle.
        let _ = player.add_item(mount, 1);
    }

    player.advance_skills_to_max();
    player.send_message("You are now max level!");

    // Attunement quests + key items (only granted if not already held).
    player.finish_quests(tables.attune_quests(team));
    for &item in tables.attune_items() {
        if player.item_by_entry(item).is_none() {
            let _ = player.add_item(item, 1);
        }
    }

    // Extra class reward items.
    for &item in tables.class_items(class) {
        let _ = player.add_item(item, 1);
    }

    player.set_coinage(BOOST_COINAGE);
}

/// Lists the player's class's pre-raid BiS sets, each selectable to equip.
pub fn bis_sets(class: Class) -> &'static [data::BisSet] {
    active().class_bis(class)
}

/// Equips the `index`-th (0-based) BiS set for the player's class: each slot's item is added if absent,
/// and equipped only when the slot is empty or holds a low-level (`< 20`) item — so a player's better
/// gear is left in place. Mirrors the Lua `GiveItems`.
pub fn give_bis(player: Player<'_>, index: usize) {
    let Some(class) = player.class() else {
        return;
    };
    let Some(spec) = bis_sets(class).get(index) else {
        return;
    };
    for gear in spec.items {
        if gear.item == 0 {
            continue;
        }
        let Some(slot) = Slot::from_index(gear.slot) else {
            continue; // a slot with no vanilla equip slot (the Lua's relic = 28)
        };
        let new_item = player
            .item_by_entry(gear.item)
            .or_else(|| player.add_item(gear.item, 1));
        let mut keep_existing = false;
        if let Some(old) = player.equipped_item(slot) {
            if old.item_level().unwrap_or(0) < 20 {
                player.remove_item(&old, 1);
            } else {
                keep_existing = true;
            }
        }
        if !keep_existing && let Some(item) = new_item {
            player.equip_item(&item, slot);
        }
    }
}

/// Teleports the player to their class trainer, if one is mapped for their team.
pub fn teleport_to_trainer(player: Player<'_>) {
    let tables = active();
    if let Some(class) = player.class()
        && let Some(location) = tables.class_trainer(player.team(), class)
    {
        player.teleport(*location);
    }
}

/// The team's capital, for the teleport option's label and destination.
#[must_use]
pub fn main_city(team: Team) -> &'static data::City {
    active().main_city(team)
}

/// The race's own capital, when it differs from the team's.
#[must_use]
pub fn secondary_city(race: Race) -> Option<&'static data::City> {
    active().secondary_city(race)
}

/// The level the boost grants, for the menu label.
#[must_use]
pub fn max_level() -> u32 {
    active().max_level()
}

/// The secondary-skill id a just-learned profession spell corresponds to, and the cap to set it to.
///
/// Behind the `on_learn_spell` hook: the old plugin maxed a profession the moment it was learned, which
/// is part of the boost's "kitted out" promise rather than a rule, so it is gated by the same setting.
#[must_use]
pub fn profession_skill(learn_spell: u32) -> Option<(u16, u16)> {
    let tables = active();
    tables
        .profession_skill(learn_spell)
        .map(|skill| (skill, tables.max_skill()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule the standalone plugin could not enforce: an Aura this build cannot read is never handed
    /// levels or gear, whatever an operator configures. That token may belong to an Aura whose whole
    /// point was that it must not be, and the boost is the one grant here that cannot be undone.
    #[test]
    fn an_unreadable_aura_is_never_boosted() {
        assert!(!may_boost(Some(Aura::Unknown)));
    }

    /// An ordinary character, and one on the faster pace, may be boosted. `None` covers both the
    /// unchosen character taking the Boost track and one that declined an Aura entirely.
    #[test]
    fn an_ordinary_or_paced_character_may_be_boosted() {
        assert!(may_boost(None));
        assert!(may_boost(Some(Aura::Boosted)));
    }
}
