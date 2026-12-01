//! Equipment-set threshold spell reconciliation.
//!
//! upstream: classic/src/game/Entities/Item.cpp `AddItemsSetItem` / `RemoveItemsSetItem` and
//! classic/src/game/Entities/Player.cpp `Player::UpdateEquipSpellsAtFormChange`.

use std::collections::{HashMap, HashSet};

use shared::ObjectGuid;

use super::{Entity, MapState, aura_state, cast_state};
use crate::entities::OwnedItem;

#[derive(Clone, Copy)]
struct ItemSetRule {
    id: u32,
    required_skill: u32,
    required_skill_rank: u32,
    spells: [u32; 8],
    thresholds: [u32; 8],
}

#[derive(Clone, Default)]
pub(crate) struct ItemSetState {
    counted_items: HashMap<ObjectGuid, u32>,
    unlocked: HashSet<u32>,
    active: HashSet<u32>,
}

#[cfg(test)]
fn equipped_counts<'a>(items: impl IntoIterator<Item = &'a OwnedItem>) -> HashMap<u32, u32> {
    let mut counts = HashMap::new();
    for item in items.into_iter().filter(|item| {
        item.bag == crate::inventory::BUILTIN_BAG
            && item.slot <= crate::inventory::LAST_EQUIPMENT_SLOT
            && item.item_set != 0
    }) {
        *counts.entry(item.item_set).or_default() += 1;
    }
    counts
}

fn threshold_spells(
    counts: &HashMap<u32, u32>,
    rules: impl IntoIterator<Item = ItemSetRule>,
) -> HashSet<u32> {
    let mut spells = HashSet::new();
    for rule in rules {
        let count = counts.get(&rule.id).copied().unwrap_or(0);
        if count == 0 {
            continue;
        }
        for (&spell, &threshold) in rule.spells.iter().zip(&rule.thresholds) {
            if spell != 0 && threshold <= count {
                spells.insert(spell);
            }
        }
    }
    spells
}

fn counted_items<'a>(
    previous: &HashMap<ObjectGuid, u32>,
    items: impl IntoIterator<Item = &'a OwnedItem>,
    skills: &HashMap<u32, u32>,
    rules: &HashMap<u32, ItemSetRule>,
) -> HashMap<ObjectGuid, u32> {
    let worn: HashMap<ObjectGuid, u32> = items
        .into_iter()
        .filter(|item| {
            item.bag == crate::inventory::BUILTIN_BAG
                && item.slot <= crate::inventory::LAST_EQUIPMENT_SLOT
                && item.item_set != 0
        })
        .map(|item| (item.guid, item.item_set))
        .collect();
    let mut counted: HashMap<ObjectGuid, u32> = previous
        .iter()
        .filter(|(guid, set)| worn.get(guid) == Some(set))
        .map(|(&guid, &set)| (guid, set))
        .collect();
    for (&guid, &set) in &worn {
        if counted.contains_key(&guid) {
            continue;
        }
        let Some(rule) = rules.get(&set) else {
            continue;
        };
        let skilled = rule.required_skill == 0
            || skills.get(&rule.required_skill).copied().unwrap_or(0) >= rule.required_skill_rank;
        if skilled {
            counted.insert(guid, set);
        }
    }
    counted
}

fn spell_delta(previous: &HashSet<u32>, desired: &HashSet<u32>) -> (Vec<u32>, Vec<u32>) {
    (
        previous.difference(desired).copied().collect(),
        desired.difference(previous).copied().collect(),
    )
}

fn refresh_active(world: &mut MapState, player: ObjectGuid) {
    let (unlocked, previous, form) = match (
        world.sim.aura.item_set.get(&player),
        world.sim.map.get(player),
    ) {
        (Some(state), Some(Entity::Player(entity))) => (
            state.unlocked.clone(),
            state.active.clone(),
            entity.shapeshift_form,
        ),
        _ => return,
    };
    let desired: HashSet<u32> = unlocked
        .into_iter()
        .filter(|spell_id| {
            world.sim.spell_store.get(*spell_id).is_some_and(|spell| {
                crate::spells::error_at_shapeshifted_cast(&world.sim.dbc, spell, form).is_none()
            })
        })
        .collect();
    let (removed, added) = spell_delta(&previous, &desired);
    if let Some(state) = world.sim.aura.item_set.get_mut(&player) {
        // Record first, as upstream stores the threshold spell in ItemSetEffect before applying it.
        state.active = desired;
    }
    for spell in removed {
        aura_state::remove_aura(world, player, spell);
    }
    for spell in added {
        cast_state::mark_next_cast_untargeted(world);
        cast_state::execute_cast(world, player, spell, player, 0, None, None, true);
    }
}

/// Processes equipped item-set additions/removals. The required-skill gate is checked only when a
/// piece is newly added; already-counted pieces survive later skill, form, and durability changes.
/// upstream: classic/src/game/Entities/Item.cpp `AddItemsSetItem` / `RemoveItemsSetItem`.
pub(crate) fn reconcile(world: &mut MapState, player: ObjectGuid) {
    let Some(Entity::Player(entity)) = world.sim.map.get(player) else {
        return;
    };
    let previous = world
        .sim
        .aura
        .item_set
        .get(&player)
        .cloned()
        .unwrap_or_default();
    let skills: HashMap<u32, u32> = entity
        .skills
        .iter()
        .map(|rank| (u32::from(rank.skill), u32::from(rank.effective_value())))
        .collect();
    let rules: HashMap<u32, ItemSetRule> = world
        .sim
        .dbc
        .item_sets
        .rows
        .iter()
        .filter_map(|row| {
            let id = u32::try_from(row.id.id).ok()?;
            Some((
                id,
                ItemSetRule {
                    id,
                    required_skill: row.required_skill.id,
                    required_skill_rank: row.required_skill_rank,
                    spells: row.set_spell,
                    thresholds: row.set_threshold,
                },
            ))
        })
        .collect();
    let counted = counted_items(&previous.counted_items, &entity.items, &skills, &rules);
    let counts = counted.values().fold(HashMap::new(), |mut counts, &set| {
        *counts.entry(set).or_default() += 1;
        counts
    });
    let unlocked = threshold_spells(&counts, rules.values().copied());
    let empty = counted.is_empty();
    world.sim.aura.item_set.insert(
        player,
        ItemSetState {
            counted_items: counted,
            unlocked,
            active: previous.active,
        },
    );
    refresh_active(world, player);
    if empty {
        world.sim.aura.item_set.remove(&player);
    }
}

/// Re-evaluates only shapeshift compatibility for already-unlocked set spells.
/// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateEquipSpellsAtFormChange`.
pub(crate) fn refresh_form(world: &mut MapState, player: ObjectGuid) {
    refresh_active(world, player);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule() -> ItemSetRule {
        ItemSetRule {
            id: 10,
            required_skill: 0,
            required_skill_rank: 0,
            spells: [100, 200, 0, 0, 0, 0, 0, 0],
            thresholds: [2, 3, 0, 0, 0, 0, 0, 0],
        }
    }

    #[test]
    fn thresholds_apply_once_and_removal_drops_only_the_lost_bonus() {
        let two = threshold_spells(&HashMap::from([(10, 2)]), [rule()]);
        let three = threshold_spells(&HashMap::from([(10, 3)]), [rule()]);
        assert_eq!(two, HashSet::from([100]));
        assert_eq!(three, HashSet::from([100, 200]));
        assert_eq!(spell_delta(&two, &three), (Vec::new(), vec![200]));
        assert_eq!(spell_delta(&three, &two), (vec![200], Vec::new()));
    }

    #[test]
    fn login_reconciliation_restores_bonuses_without_duplicates() {
        let desired = HashSet::from([100, 200]);
        let (_, first_login_adds) = spell_delta(&HashSet::new(), &desired);
        let (_, repeated_adds) = spell_delta(&desired, &desired);
        assert_eq!(first_login_adds.len(), 2);
        assert!(repeated_adds.is_empty());
    }

    #[test]
    fn broken_equipped_pieces_continue_to_count() {
        let mut intact = OwnedItem::test_dummy(1);
        intact.slot = 0;
        intact.item_set = 10;
        intact.max_durability = 100;
        intact.durability = 50;
        let mut broken = intact;
        broken.guid = ObjectGuid::from_high_counter(shared::HighGuid::Item, 2);
        broken.slot = 1;
        broken.durability = 0;

        assert_eq!(
            equipped_counts([&intact, &broken]),
            HashMap::from([(10, 2)])
        );
    }

    #[test]
    fn required_skill_is_checked_when_a_piece_is_added_not_rechecked_later() {
        let mut skilled = rule();
        skilled.required_skill = 164;
        skilled.required_skill_rank = 300;
        let rules = HashMap::from([(10, skilled)]);
        let mut item = OwnedItem::test_dummy(1);
        item.item_set = 10;
        item.slot = 0;

        let blocked = counted_items(
            &HashMap::new(),
            [&item],
            &HashMap::from([(164, 299)]),
            &rules,
        );
        assert!(blocked.is_empty());

        let admitted = counted_items(
            &HashMap::new(),
            [&item],
            &HashMap::from([(164, 300)]),
            &rules,
        );
        let retained = counted_items(&admitted, [&item], &HashMap::from([(164, 1)]), &rules);
        assert_eq!(retained, admitted);
    }
}
