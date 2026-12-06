//! **The behaviour registry** — every bot behaviour, one module each (design D31,
//! `docs/design/bot-behaviour-modules.md`).
//!
//! A bot's trees are assembled from here: [`assemble`] takes every behaviour placed in a [`Tree`],
//! highest priority first, and composes them with the tree's compositor. To find a behaviour, open
//! the directory named after its tree; to add one, write a module (see `engine::behaviour` for the
//! declaration) and add it to [`registry`].
//!
//! | Directory | Tree | Mounted by |
//! |---|---|---|
//! | `world/` | `World` | the World FSM |
//! | `modes/` | `Modes` | `world::modes` |
//! | `follow_mode/` | `FollowMode` | `modes::follow_mode` |
//! | `free_time/` | `FreeTime` | `follow_mode::free_time` |
//! | `combat/` | `Combat` | the Combat FSM |
//! | `combat_reactions/` | `CombatReactions` | `combat::fight` |
//! | `combat_pipeline/` | `CombatPipeline` | `combat_reactions::combat_pipeline` |
//! | `combat_positioning/` | `CombatPositioning` | `combat_pipeline::position` |
//! | `combat_rotation/` | `CombatRotation` | `combat_pipeline::rotate` |
//! | `dead/` | `Dead` | the Dead FSM |
//! | `death_recovery/` | `DeathRecovery` | `dead::recover_from_death` |
//! | `maintenance/` | `Maintenance` | after the primary tree, every FSM but Dead |
//! | `common/` | several | — |
//!
//! The encounter overlay is the running encounter's own `phase_bt()` (`crate::encounters`), not a
//! registry tree.

use crate::engine::behaviour::{Behaviour, Compose, Kit, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// Behaviours placed in more than one tree.
pub(crate) mod common {
    pub(crate) mod answer_duel;
    pub(crate) mod coordinator_cc;
    pub(crate) mod idle;
    pub(crate) mod resurrect_party;
    pub(crate) mod rpg_jump;
}

/// The World tree (the World FSM's root): out-of-combat priorities above the mode dispatch.
pub(crate) mod world {
    pub(crate) mod fetch;
    pub(crate) mod follow_out_of_free_move_range;
    pub(crate) mod heal_party_out_of_combat;
    pub(crate) mod hold_behind_tank;
    pub(crate) mod lead_the_way;
    pub(crate) mod modes;
    pub(crate) mod on_taxi;
    pub(crate) mod rest;
    pub(crate) mod wild_rest;
    pub(crate) mod world_buffs;
}

/// Per-mode dispatch (`Tree::Modes`): one behaviour per `BehaviorMode`.
pub(crate) mod modes {
    pub(crate) mod bg_mode;
    pub(crate) mod follow_mode;
    pub(crate) mod grind_mode;
    pub(crate) mod guard_mode;
    pub(crate) mod quest_mode;
    pub(crate) mod rpg_mode;
    pub(crate) mod stay_mode;
}

/// The follow mode's branches (`Tree::FollowMode`).
pub(crate) mod follow_mode {
    pub(crate) mod follow_master;
    pub(crate) mod free_time;
    pub(crate) mod hearth_out_of_orphaned_instance;
    pub(crate) mod meet_at_meeting_stone;
    pub(crate) mod stay_with_raid_in_instance;
}

/// A free bot's self-directed time (`Tree::FreeTime`).
pub(crate) mod free_time {
    pub(crate) mod continue_fishing;
    pub(crate) mod grind_mob_underfoot;
    pub(crate) mod grind_nearby;
    pub(crate) mod quest_hub;
    pub(crate) mod rpg;
    pub(crate) mod rpg_depart;
    pub(crate) mod rpg_town;
    pub(crate) mod travel;
}

/// The Combat tree (the Combat FSM's root): passive, duels, then the fight.
pub(crate) mod combat {
    pub(crate) mod fight;
    pub(crate) mod stay_passive;
}

/// The fight's reactions (`Tree::CombatReactions`): any one short-circuits the rest.
pub(crate) mod combat_reactions {
    pub(crate) mod auto_cc;
    pub(crate) mod avoid_specific_creatures;
    pub(crate) mod combat_leash;
    pub(crate) mod combat_pipeline;
    pub(crate) mod dispel;
    pub(crate) mod emergency_potion;
    pub(crate) mod finish_cast;
    pub(crate) mod flee;
    pub(crate) mod free_rooted_ally;
    pub(crate) mod interrupt;
    pub(crate) mod interrupt_heal;
    pub(crate) mod preheal;
    pub(crate) mod protect_low_ally;
    pub(crate) mod pull;
    pub(crate) mod racials;
    pub(crate) mod say_bark;
    pub(crate) mod snare;
    pub(crate) mod tell_target;
    pub(crate) mod threat_dump;
    pub(crate) mod utility_potion;
    pub(crate) mod wait_for_attack;
}

/// The combat pipeline (`Tree::CombatPipeline`), run in order.
pub(crate) mod combat_pipeline {
    pub(crate) mod acquire_target;
    pub(crate) mod coordinator_hold;
    pub(crate) mod pet_attack;
    pub(crate) mod position;
    pub(crate) mod rotate;
}

/// Combat positioning (`Tree::CombatPositioning`): one system per bot type.
pub(crate) mod combat_positioning {
    pub(crate) mod face_target;
    pub(crate) mod position_behind;
    pub(crate) mod position_close;
    pub(crate) mod position_ranged;
}

/// The rotation step (`Tree::CombatRotation`): threat holds, upkeep, the class rotation.
pub(crate) mod combat_rotation {
    pub(crate) mod class_rotation;
    pub(crate) mod configured_curse;
    pub(crate) mod hold_on_high_threat;
    pub(crate) mod hold_when_pulling_aggro;
}

/// The Dead tree (the Dead FSM's root), run in order.
pub(crate) mod dead {
    pub(crate) mod record_death_time;
    pub(crate) mod recover_from_death;
}

/// The ways back from death (`Tree::DeathRecovery`).
pub(crate) mod death_recovery {
    pub(crate) mod accept_resurrect;
    pub(crate) mod battleground_death;
    pub(crate) mod corpse_run;
    pub(crate) mod dungeon_death_order;
    pub(crate) mod quiet_recovery;
    pub(crate) mod reclaim_corpse;
    pub(crate) mod release_spirit;
    pub(crate) mod run_back_to_corpse;
    pub(crate) mod spirit_heal_last_resort;
    pub(crate) mod spirit_heal_when_worthwhile;
    pub(crate) mod struggle_ghost_hearth;
    pub(crate) mod wait_for_group_rez;
    pub(crate) mod wait_for_master_rez;
}

/// Low-priority upkeep (`Tree::Maintenance`), after the primary tree in every FSM but Dead.
pub(crate) mod maintenance {
    pub(crate) mod accept_bg_invite;
    pub(crate) mod accept_summon;
    pub(crate) mod accept_trade;
    pub(crate) mod activate_area_trigger;
    pub(crate) mod ah_command;
    pub(crate) mod announce_level_up;
    pub(crate) mod answer_ready_check;
    pub(crate) mod auto_loot_roll;
    pub(crate) mod buff_group;
    pub(crate) mod buy_auctions;
    pub(crate) mod buy_bag;
    pub(crate) mod cannibalize;
    pub(crate) mod cash_out;
    pub(crate) mod clear_needless_war;
    pub(crate) mod destroy_junk;
    pub(crate) mod equip_bigger_bags;
    pub(crate) mod fear_ward_incoming;
    pub(crate) mod fear_ward_party;
    pub(crate) mod follow_fallback;
    pub(crate) mod gather_nodes;
    pub(crate) mod general_chatter;
    pub(crate) mod greet_nearby_player;
    pub(crate) mod help_summoning_ritual;
    pub(crate) mod hunter_aspect;
    pub(crate) mod leave_afk_leader_group;
    pub(crate) mod leave_drifted_group;
    pub(crate) mod lfg_join;
    pub(crate) mod lfg_leave;
    pub(crate) mod loot_corpses;
    pub(crate) mod mage_conjured_supplies;
    pub(crate) mod mail_in_passing;
    pub(crate) mod mount_flourish;
    pub(crate) mod mount_up;
    pub(crate) mod paladin_aura;
    pub(crate) mod paladin_blessings;
    pub(crate) mod pet_care;
    pub(crate) mod post_auctions;
    pub(crate) mod random_emote;
    pub(crate) mod rebind_hearthstone;
    pub(crate) mod repair;
    pub(crate) mod restock_ammo;
    pub(crate) mod restock_supplies;
    pub(crate) mod return_mail;
    pub(crate) mod reveal_gathering_node;
    pub(crate) mod rogue_poisons;
    pub(crate) mod rogue_unstealth;
    pub(crate) mod rpg_bank;
    pub(crate) mod sell_command;
    pub(crate) mod sell_in_passing;
    pub(crate) mod sell_to_vendor;
    pub(crate) mod shaman_imbues;
    pub(crate) mod shed_res_sickness_in_bg;
    pub(crate) mod skin_corpses;
    pub(crate) mod stand_up_after_loiter;
    pub(crate) mod step_out_of_collision;
    pub(crate) mod struggle_hearth;
    pub(crate) mod train_class;
    pub(crate) mod use_consumables;
    pub(crate) mod use_meeting_stone;
    pub(crate) mod warlock_soulstones;
    pub(crate) mod warrior_stance;
    pub(crate) mod weapon_upgrade;
}

/// Every behaviour declaration. Order here is only for reading; a tree's order is its behaviours'
/// priorities.
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "one line per behaviour: the registry is the list"
)]
pub(crate) fn registry<W: World + 'static>() -> Vec<Behaviour<W>> {
    vec![
        common::coordinator_cc::behaviour(),
        common::resurrect_party::behaviour(),
        common::answer_duel::behaviour(),
        common::rpg_jump::behaviour(),
        common::idle::behaviour(),
        world::on_taxi::behaviour(),
        world::world_buffs::behaviour(),
        world::heal_party_out_of_combat::behaviour(),
        world::follow_out_of_free_move_range::behaviour(),
        world::fetch::behaviour(),
        world::rest::behaviour(),
        world::wild_rest::behaviour(),
        world::hold_behind_tank::behaviour(),
        world::lead_the_way::behaviour(),
        world::modes::behaviour(),
        modes::follow_mode::behaviour(),
        modes::stay_mode::behaviour(),
        modes::grind_mode::behaviour(),
        modes::quest_mode::behaviour(),
        modes::guard_mode::behaviour(),
        modes::rpg_mode::behaviour(),
        modes::bg_mode::behaviour(),
        follow_mode::hearth_out_of_orphaned_instance::behaviour(),
        follow_mode::meet_at_meeting_stone::behaviour(),
        follow_mode::follow_master::behaviour(),
        follow_mode::stay_with_raid_in_instance::behaviour(),
        follow_mode::free_time::behaviour(),
        free_time::continue_fishing::behaviour(),
        free_time::grind_mob_underfoot::behaviour(),
        free_time::quest_hub::behaviour(),
        free_time::rpg_depart::behaviour(),
        free_time::travel::behaviour(),
        free_time::grind_nearby::behaviour(),
        free_time::rpg::behaviour(),
        combat::stay_passive::behaviour(),
        combat::fight::behaviour(),
        combat_reactions::flee::behaviour(),
        combat_reactions::emergency_potion::behaviour(),
        combat_reactions::finish_cast::behaviour(),
        combat_reactions::pull::behaviour(),
        combat_reactions::avoid_specific_creatures::behaviour(),
        combat_reactions::combat_leash::behaviour(),
        combat_reactions::interrupt::behaviour(),
        combat_reactions::interrupt_heal::behaviour(),
        combat_reactions::dispel::behaviour(),
        combat_reactions::racials::escapes(),
        combat_reactions::protect_low_ally::behaviour(),
        combat_reactions::free_rooted_ally::behaviour(),
        combat_reactions::threat_dump::behaviour(),
        combat_reactions::snare::behaviour(),
        combat_reactions::utility_potion::behaviour(),
        combat_reactions::wait_for_attack::behaviour(),
        combat_reactions::preheal::behaviour(),
        combat_reactions::auto_cc::behaviour(),
        combat_reactions::racials::boosts(),
        combat_reactions::say_bark::behaviour(),
        combat_reactions::tell_target::behaviour(),
        combat_reactions::combat_pipeline::behaviour(),
        combat_pipeline::acquire_target::behaviour(),
        combat_pipeline::coordinator_hold::behaviour(),
        combat_pipeline::pet_attack::behaviour(),
        combat_pipeline::position::behaviour(),
        combat_pipeline::rotate::behaviour(),
        combat_positioning::position_behind::behaviour(),
        combat_positioning::position_close::behaviour(),
        combat_positioning::position_ranged::behaviour(),
        combat_positioning::face_target::behaviour(),
        combat_rotation::hold_on_high_threat::behaviour(),
        combat_rotation::hold_when_pulling_aggro::behaviour(),
        combat_rotation::configured_curse::behaviour(),
        combat_rotation::class_rotation::behaviour(),
        dead::record_death_time::behaviour(),
        dead::recover_from_death::behaviour(),
        death_recovery::accept_resurrect::behaviour(),
        death_recovery::struggle_ghost_hearth::behaviour(),
        death_recovery::quiet_recovery::behaviour(),
        death_recovery::run_back_to_corpse::behaviour(),
        death_recovery::dungeon_death_order::behaviour(),
        death_recovery::wait_for_master_rez::behaviour(),
        death_recovery::wait_for_group_rez::behaviour(),
        death_recovery::battleground_death::behaviour(),
        death_recovery::release_spirit::behaviour(),
        death_recovery::reclaim_corpse::behaviour(),
        death_recovery::spirit_heal_when_worthwhile::behaviour(),
        death_recovery::corpse_run::behaviour(),
        death_recovery::spirit_heal_last_resort::behaviour(),
        maintenance::announce_level_up::behaviour(),
        maintenance::accept_summon::behaviour(),
        maintenance::help_summoning_ritual::behaviour(),
        maintenance::answer_ready_check::behaviour(),
        maintenance::buff_group::behaviour(),
        maintenance::paladin_aura::behaviour(),
        maintenance::hunter_aspect::behaviour(),
        maintenance::warrior_stance::behaviour(),
        maintenance::paladin_blessings::behaviour(),
        maintenance::shaman_imbues::behaviour(),
        maintenance::rogue_unstealth::behaviour(),
        maintenance::rogue_poisons::behaviour(),
        maintenance::mage_conjured_supplies::behaviour(),
        maintenance::warlock_soulstones::behaviour(),
        maintenance::fear_ward_party::behaviour(),
        maintenance::fear_ward_incoming::behaviour(),
        maintenance::cannibalize::behaviour(),
        maintenance::rebind_hearthstone::behaviour(),
        maintenance::activate_area_trigger::behaviour(),
        maintenance::accept_bg_invite::behaviour(),
        maintenance::use_meeting_stone::behaviour(),
        maintenance::lfg_join::behaviour(),
        maintenance::lfg_leave::behaviour(),
        maintenance::use_consumables::behaviour(),
        maintenance::accept_trade::behaviour(),
        maintenance::reveal_gathering_node::behaviour(),
        maintenance::clear_needless_war::behaviour(),
        maintenance::step_out_of_collision::behaviour(),
        maintenance::shed_res_sickness_in_bg::behaviour(),
        maintenance::stand_up_after_loiter::behaviour(),
        maintenance::mount_flourish::behaviour(),
        maintenance::leave_afk_leader_group::behaviour(),
        maintenance::leave_drifted_group::behaviour(),
        maintenance::auto_loot_roll::behaviour(),
        maintenance::return_mail::behaviour(),
        maintenance::pet_care::behaviour(),
        maintenance::equip_bigger_bags::behaviour(),
        maintenance::loot_corpses::behaviour(),
        maintenance::gather_nodes::behaviour(),
        maintenance::skin_corpses::behaviour(),
        maintenance::mount_up::behaviour(),
        maintenance::sell_in_passing::behaviour(),
        maintenance::mail_in_passing::behaviour(),
        maintenance::buy_bag::behaviour(),
        maintenance::weapon_upgrade::behaviour(),
        maintenance::ah_command::behaviour(),
        maintenance::sell_command::behaviour(),
        maintenance::buy_auctions::behaviour(),
        maintenance::post_auctions::behaviour(),
        maintenance::rpg_bank::behaviour(),
        maintenance::sell_to_vendor::behaviour(),
        maintenance::restock_ammo::behaviour(),
        maintenance::restock_supplies::behaviour(),
        maintenance::destroy_junk::behaviour(),
        maintenance::cash_out::behaviour(),
        maintenance::repair::behaviour(),
        maintenance::train_class::behaviour(),
        maintenance::struggle_hearth::behaviour(),
        maintenance::general_chatter::behaviour(),
        maintenance::random_emote::behaviour(),
        maintenance::greet_nearby_player::behaviour(),
        maintenance::follow_fallback::behaviour(),
    ]
}

/// Assemble `tree` for a bot with `kit`: every behaviour placed in it, highest priority first, each
/// built into its node and wrapped in [`Bt::Named`] (its decision-trace label, design D32), composed
/// with the tree's compositor.
#[must_use]
pub fn assemble<W: World + 'static>(kit: &Kit, tree: Tree) -> Bt<W> {
    let mut placed: Vec<(u16, Behaviour<W>)> = registry()
        .into_iter()
        .filter_map(|b| b.priority_in(tree).map(|p| (p, b)))
        .collect();
    placed.sort_by_key(|&(priority, _)| std::cmp::Reverse(priority));
    let children = placed
        .into_iter()
        .map(|(_, b)| Bt::Named(b.name, Box::new((b.build)(kit).into_bt())))
        .collect();
    match tree.compose() {
        Compose::Select => Bt::Sel(children),
        Compose::Sequence => Bt::Seq(children),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::MockWorld;
    use std::collections::HashSet;

    #[test]
    fn behaviour_names_are_unique_snake_case() {
        let mut seen = HashSet::new();
        for b in registry::<MockWorld>() {
            assert!(seen.insert(b.name), "duplicate behaviour name {}", b.name);
            assert!(
                b.name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "behaviour name {} is not snake_case",
                b.name
            );
            assert!(!b.placements.is_empty(), "{} is placed nowhere", b.name);
        }
    }

    /// A tree's order is its priorities, so two behaviours may not share one.
    #[test]
    fn priorities_are_unique_within_each_tree() {
        for tree in Tree::ALL {
            let mut seen = HashSet::new();
            for b in registry::<MockWorld>() {
                if let Some(priority) = b.priority_in(tree) {
                    assert!(
                        seen.insert(priority),
                        "{tree:?}: priority {priority} is used twice (again by {})",
                        b.name
                    );
                }
            }
        }
    }

    #[test]
    fn every_tree_has_behaviours() {
        for tree in Tree::ALL {
            assert!(
                registry::<MockWorld>()
                    .iter()
                    .any(|b| b.priority_in(tree).is_some()),
                "{tree:?} has no behaviours"
            );
        }
    }

    /// Placing a behaviour twice in one tree would silently drop one placement.
    #[test]
    fn a_behaviour_is_placed_at_most_once_per_tree() {
        for b in registry::<MockWorld>() {
            let mut trees = HashSet::new();
            for &(tree, _) in b.placements {
                assert!(trees.insert(tree), "{} is placed twice in {tree:?}", b.name);
            }
        }
    }
}
