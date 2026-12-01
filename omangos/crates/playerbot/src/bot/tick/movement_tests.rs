//! Multi-tick movement-ownership tests: each scenario runs the REAL per-bot [`tick`] (primary tree,
//! encounter overlay, maintenance tree, commands, policy) for many ticks against a [`MockWorld`] and
//! checks the movement it emits — at most one movement op per tick (the movement arbiter's single
//! owner), and no generator flip-flop (a movement kind coming back after the bot switched away from
//! it) for each named oscillation the arbiter work fixed.

use playerbot_world::{BotPosition, MockEvent, MockUnit, MockWorld, UnitHandle};

use super::tick;
use crate::bot::init::create_bot;
use crate::bot::state::{BotState, PlayerClass, PlayerSpec};
use crate::engine::macro_fsm::ActiveFsm;

/// One tick of simulated time.
pub(super) const STEP_MS: u32 = 100;
/// The bot's own handle (the mock's default `self_handle`).
pub(super) const SELF: UnitHandle = 1;
/// The human master's handle.
pub(super) const MASTER: UnitHandle = 999;

pub(super) fn at(x: f32, y: f32) -> BotPosition {
    BotPosition {
        x,
        y,
        ..BotPosition::default()
    }
}

pub(super) fn alive(level: u8, pos: BotPosition) -> MockUnit {
    MockUnit {
        health: 1_000,
        max_health: 1_000,
        mana: 1_000,
        max_mana: 1_000,
        level,
        is_alive: true,
        pos,
        ..MockUnit::default()
    }
}

/// A fresh bot of `class`/`spec` standing at the origin, level 20, near a human.
pub(super) fn bot(class: PlayerClass, spec: PlayerSpec) -> Box<BotState<MockWorld>> {
    let mut world = MockWorld::default();
    world.with_state(|s| {
        s.world_snap.self_ = alive(20, at(0.0, 0.0));
        s.world_snap.human_player_nearby = true;
        s.world_snap.server_time_ms = 10_000;
        s.default_unit_distance = 200.0;
        s.empty_bag_slots = 16;
        s.world_snap.durability_pct = 100;
        s.has_los_default = true;
        s.can_cast_default = false;
    });
    create_bot(SELF, world, class, spec)
}

/// Put the bot in a party led by a human `MASTER` standing at `pos`, `dist` yards away.
pub(super) fn grouped_with_master(bot: &mut BotState<MockWorld>, pos: BotPosition, dist: f32) {
    bot.interface.set_group(&[MASTER]);
    bot.interface.with_state(|s| {
        s.units.insert(MASTER, alive(20, pos));
        s.unit_distance.insert(MASTER, dist);
        s.has_real_player_master = true;
        s.group_has_real_player = true;
    });
    bot.set_master(Some(MASTER));
}

/// A movement op the mock recorded, reduced to its generator kind (+ target) — what a flip-flop
/// is measured over. Non-movement events map to `None`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Move {
    Point,
    Follow(UnitHandle, i32),
    Chase(UnitHandle),
    Stop,
    Travel,
}

fn as_move(event: &MockEvent) -> Option<Move> {
    match event {
        MockEvent::MoveTo { .. } => Some(Move::Point),
        // Bucket the follow angle so "behind" (π) and "front" (0) offsets are different generators.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a coarse angle bucket for comparison"
        )]
        MockEvent::Follow { target, angle, .. } => {
            Some(Move::Follow(*target, (*angle * 2.0) as i32))
        }
        MockEvent::Chase(target) => Some(Move::Chase(*target)),
        MockEvent::StopMoving => Some(Move::Stop),
        MockEvent::SetTravelTarget { .. } => Some(Move::Travel),
        _ => None,
    }
}

/// Run `ticks` full bot ticks, calling `each(tick_index, bot)` before every tick (to vary the world),
/// and return the movement applied on each tick. Asserts the single-owner contract: at most ONE
/// movement op per tick.
pub(super) fn run(
    bot: &mut BotState<MockWorld>,
    ticks: usize,
    mut each: impl FnMut(usize, &mut BotState<MockWorld>),
) -> Vec<Option<Move>> {
    let mut applied = Vec::with_capacity(ticks);
    for i in 0..ticks {
        bot.interface.tick(STEP_MS);
        each(i, bot);
        bot.interface.clear_events();
        tick(bot, STEP_MS, false);
        let moves: Vec<Move> = bot.interface.events().iter().filter_map(as_move).collect();
        assert!(
            moves.len() <= 1,
            "tick {i}: {} movement ops in one tick ({moves:?}) — the arbiter must apply one",
            moves.len()
        );
        applied.push(moves.first().copied());
    }
    applied
}

/// Whether the applied-movement sequence switches away from a generator and later back to it.
fn flip_flops(applied: &[Option<Move>]) -> Option<(Move, Move)> {
    let mut runs: Vec<Move> = Vec::new();
    for m in applied.iter().flatten() {
        if runs.last() != Some(m) {
            runs.push(*m);
        }
    }
    for (i, a) in runs.iter().enumerate() {
        if let Some(b) = runs.get(i + 1)
            && runs.get(i + 2..).is_some_and(|rest| rest.contains(a))
        {
            return Some((*a, *b));
        }
    }
    None
}

fn assert_no_flip_flop(applied: &[Option<Move>], scenario: &str) {
    assert!(
        flip_flops(applied).is_none(),
        "{scenario}: movement generator flip-flopped {:?} in {applied:?}",
        flip_flops(applied)
    );
}

/// LOOT ↔ FOLLOW. A grouped bot walking to a corpse inside the master-relative loot range used to
/// have its loot walk replaced by a formation re-follow every second, which the loot leaf then
/// replaced again. The follow now holds station while a loot is in progress.
#[test]
fn a_grouped_bot_walks_to_loot_without_the_follow_yanking_it_back() {
    const CORPSE: UnitHandle = 500;
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(3.0, 0.0), 3.0);
    bot.interface.with_state(|s| {
        s.units.insert(
            CORPSE,
            MockUnit {
                pos: at(9.0, 0.0),
                ..MockUnit::default()
            },
        );
        s.unit_distance.insert(CORPSE, 9.0);
        s.nearby_lootable = vec![CORPSE];
    });

    let applied = run(&mut bot, 60, |_, _| {});

    assert!(
        applied.contains(&Some(Move::Point)),
        "the bot must walk to the corpse: {applied:?}"
    );
    assert_no_flip_flop(&applied, "loot vs follow");
}

/// REST ↔ FOLLOW. A bot eating/drinking (the world tree's `Consumables` holds it seated) used to be
/// stood up every 2 s by the maintenance follow fallback, which cancelled the meal.
#[test]
fn an_eating_bot_is_not_stood_up_by_the_follow_fallback() {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(3.0, 0.0), 3.0);
    bot.interface.with_state(|s| {
        s.world_snap.self_.health = 300;
        s.food_drink_in_bags = 4_536;
    });

    let applied = run(&mut bot, 60, |_, _| {});

    assert!(
        !applied.iter().any(|m| matches!(m, Some(Move::Follow(..)))),
        "an eating bot must not be moved to its formation slot: {applied:?}"
    );
}

/// REST vs a master who walks off. Found live with the fakehuman `group-follow` scenario: a bot
/// that had sat down to eat stayed seated (`World tree > Consumables`, move goal Idle Stop) while
/// its human walked 40 y away. upstream: "out of free move range" → follow at `ACTION_HIGH`
/// outranks food/drink, so the bot gets up and follows.
#[test]
fn an_eating_bot_gets_up_and_follows_a_master_who_walks_off() {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(30.0, 0.0), 30.0);
    bot.interface.with_state(|s| {
        s.world_snap.self_.health = 300;
        s.food_drink_in_bags = 4_536;
    });

    let applied = run(&mut bot, 20, |_, _| {});

    assert!(
        applied
            .iter()
            .any(|m| matches!(m, Some(Move::Follow(MASTER, _)))),
        "a resting bot 30 y from its master must get up and follow: {applied:?}"
    );
}

/// A ranged combatant fighting `TARGET` `dist` yards away, in combat.
fn ranged_fight(dist: f32) -> Box<BotState<MockWorld>> {
    const TARGET: UnitHandle = 700;
    let mut bot = bot(PlayerClass::Mage, PlayerSpec::MageFrost);
    bot.interface.with_state(|s| {
        s.units.insert(TARGET, alive(20, at(dist, 0.0)));
        s.unit_distance.insert(TARGET, dist);
        s.attackers = vec![TARGET];
        s.nearby_hostile = vec![TARGET];
        s.attackable.insert(TARGET);
        s.world_snap.self_.current_target = TARGET;
        s.world_snap.self_.in_combat = true;
    });
    bot
}

/// LOS WALK ↔ CHASE. At a pillar edge the line of sight flickers sample to sample; `CloseToTarget`
/// used to switch generator (pathfinding walk ↔ chase) on every sample.
#[test]
fn a_flickering_line_of_sight_does_not_swap_walk_and_chase() {
    let mut bot = ranged_fight(36.0);

    let applied = run(&mut bot, 60, |i, bot| {
        bot.interface.with_state(|s| s.has_los_default = i % 2 == 1);
    });

    assert!(
        applied.iter().any(Option::is_some),
        "the caster must close on its target: {applied:?}"
    );
    assert_no_flip_flop(&applied, "LoS walk vs chase");
}

/// BEHIND ↔ STICK. The behind positioning was throttled to once a second, and on the throttled
/// ticks the BEHIND branch fell through to a FRONT chase — a rogue alternated a behind-offset and
/// a front chase every second.
#[test]
fn a_rogue_getting_behind_its_target_does_not_alternate_with_a_front_chase() {
    const TARGET: UnitHandle = 700;
    let mut bot = bot(PlayerClass::Rogue, PlayerSpec::RogueCombat);
    bot.interface.with_state(|s| {
        s.units.insert(TARGET, alive(20, at(7.0, 0.0)));
        s.unit_distance.insert(TARGET, 7.0);
        s.attackers = vec![TARGET];
        s.nearby_hostile = vec![TARGET];
        s.attackable.insert(TARGET);
        s.world_snap.self_.current_target = TARGET;
        s.world_snap.self_.in_combat = true;
    });

    // Approach from the front, reach the spot behind it, then the mob steps a few yards off while
    // the rogue is still behind it — the moment the throttled branch used to fall through to the
    // front chase.
    let applied = run(&mut bot, 60, |i, bot| {
        bot.interface.with_state(|s| {
            let (behind, dist) = match i {
                0..10 => (false, 7.0),
                10 => (true, 4.0),
                _ => (true, 6.0),
            };
            s.behind_target = behind;
            s.unit_distance.insert(TARGET, dist);
        });
    });

    assert!(
        applied
            .iter()
            .any(|m| matches!(m, Some(Move::Chase(TARGET)))),
        "the rogue must close on its target: {applied:?}"
    );
    assert_no_flip_flop(&applied, "behind vs stick");
}

/// A solo rogue whose mob is hitting it faces the mob and swings; it does not chase the spot behind
/// a mob that turns with it. The live death: a level-7 rogue stood three minutes beside a Kobold
/// Worker at 47%, "moving: combat chase … at 2y", facing 90° off it, and never landed a hit — the
/// behind chase owned the tick, so the facing turn below it never ran.
#[test]
fn a_solo_rogue_its_mob_is_hitting_turns_to_face_it_instead_of_chasing_behind() {
    const MOB: UnitHandle = 701;
    let mut bot = bot(PlayerClass::Rogue, PlayerSpec::RogueCombat);
    bot.interface.with_state(|s| {
        // Two yards north of the rogue, fighting it — so facing it: the rogue is never behind it.
        let mut mob = alive(5, at(0.0, 2.0));
        mob.current_target = SELF;
        mob.in_combat = true;
        s.units.insert(MOB, mob);
        s.unit_distance.insert(MOB, 2.0);
        s.attackers = vec![MOB];
        s.nearby_hostile = vec![MOB];
        s.attackable.insert(MOB);
        s.world_snap.self_.current_target = MOB;
        s.world_snap.self_.in_combat = true;
        s.behind_target = false;
    });

    let mut faced = false;
    let applied = run(&mut bot, 30, |_, bot| {
        faced |= bot.interface.events().iter().any(|e| {
            matches!(e, MockEvent::SetFacing(a) if (a - std::f32::consts::FRAC_PI_2).abs() < 0.01)
        });
    });
    faced |= bot.interface.events().iter().any(
        |e| matches!(e, MockEvent::SetFacing(a) if (a - std::f32::consts::FRAC_PI_2).abs() < 0.01),
    );

    assert!(
        !applied
            .iter()
            .any(|m| matches!(m, Some(Move::Follow(MOB, _)))),
        "no behind chase on a mob that is hitting the rogue: {applied:?}"
    );
    assert!(faced, "the rogue turns to face its mob");
}

/// COMMANDED > FOLLOW, one owner per tick. An RTSC waypoint (a player's command) is driven every
/// tick by the command consumer while the world tree's formation follow also re-issues every
/// second: both used to reach the server in the same tick. The command is the only movement
/// applied.
#[test]
fn a_commanded_move_owns_the_tick_over_the_formation_follow() {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(3.0, 0.0), 3.0);
    bot.bdi.forced_intention = Some(crate::bdi::intentions::ForcedIntention::MoveToRtsc {
        x: 40.0,
        y: 0.0,
        z: 0.0,
        exact: false,
    });

    let applied = run(&mut bot, 40, |_, _| {});

    assert!(
        applied.iter().flatten().all(|m| *m == Move::Point),
        "only the commanded walk may move the bot: {applied:?}"
    );
    assert!(applied.contains(&Some(Move::Point)));
}

/// GRIND (ranged) WORLD ↔ COMBAT. A caster grinding at range used to open with a MELEE swing; its
/// ranged engage then stopped the swing, which dropped its target, which dropped it back to the
/// World tree, which swung again. It now engages by selection and stays in its combat tree.
#[test]
fn a_caster_grinding_at_range_engages_by_selection_and_stays_in_combat() {
    const MOB: UnitHandle = 800;
    let mut bot = bot(PlayerClass::Mage, PlayerSpec::MageFrost);
    bot.interface.with_state(|s| {
        s.units.insert(MOB, alive(20, at(12.0, 0.0)));
        s.unit_distance.insert(MOB, 12.0);
        s.nearby_friendly = vec![MOB];
        s.nearby_hostile = vec![MOB];
        s.attackable.insert(MOB);
    });

    // An ambient (masterless) bot out questing.
    bot.purpose = crate::bot::purpose::Purpose::QuestHub;
    bot.purpose_since_ms = 10_000;
    let mut fsm = Vec::new();
    let mut swung = false;
    for _ in 0..40 {
        bot.interface.tick(STEP_MS);
        bot.interface.clear_events();
        tick(&mut bot, STEP_MS, false);
        swung |= bot
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::Attack(MOB)));
        fsm.push(bot.active_fsm);
    }

    // And it fights: the combat tree opens on its own pull and casts. It used to sit in the Combat
    // FSM doing nothing — no attacker, no focus, so the fight's gate stayed shut — until the mob
    // wandered into it (the live `Fighting Mangy Wolf (100%)` wedge, and casters killing only what
    // attacked them).
    bot.interface.with_state(|s| s.can_cast_default = true);
    let mut cast = false;
    for _ in 0..20 {
        bot.interface.tick(STEP_MS);
        bot.interface.clear_events();
        tick(&mut bot, STEP_MS, false);
        cast |= bot
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::CastSpell { target: MOB, .. }));
    }
    assert!(cast, "the caster must cast at its own pull");
    assert!(!swung, "a caster at range must not open with a melee swing");
    let first_combat = fsm
        .iter()
        .position(|f| *f == ActiveFsm::Combat)
        .expect("the caster must engage the mob");
    assert!(
        fsm.iter()
            .skip(first_combat)
            .all(|f| *f == ActiveFsm::Combat),
        "once engaged the caster must stay in its combat tree: {fsm:?}"
    );
}

/// The ranged engage is a SELECTION, and a selection outlives its target: a dead (no longer
/// attackable) selected mob must not hold the bot in its combat tree with nothing to do.
#[test]
fn a_dead_selected_target_releases_the_combat_tree() {
    const CORPSE: UnitHandle = 800;
    let mut bot = bot(PlayerClass::Mage, PlayerSpec::MageFrost);
    bot.interface.with_state(|s| {
        s.units.insert(
            CORPSE,
            MockUnit {
                pos: at(12.0, 0.0),
                ..MockUnit::default()
            },
        );
        s.world_snap.self_.current_target = CORPSE;
    });

    let _ = run(&mut bot, 5, |_, _| {});

    assert_eq!(bot.active_fsm, ActiveFsm::World);
}

/// The world reports a mob the bot could fight through the unfriendly scan only (the friendly scan
/// holds friendly units). A questing bot standing at its spot must see — and pull — its objective
/// mob from it: the bot's nearby list was the friendly scan alone, so live no questing bot ever
/// pulled anything and fought only what jumped it.
#[test]
fn a_questing_bot_pulls_the_objective_mob_the_unfriendly_scan_reports() {
    use crate::engine::blackboard::{Key, Value};
    const MOB: UnitHandle = 800;
    const ENTRY: u32 = 299;
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    bot.interface.with_state(|s| {
        s.units.insert(
            MOB,
            MockUnit {
                npc_entry: ENTRY,
                ..alive(20, at(12.0, 0.0))
            },
        );
        s.unit_distance.insert(MOB, 12.0);
        s.nearby_hostile = vec![MOB];
        s.attackable.insert(MOB);
    });
    bot.purpose = crate::bot::purpose::Purpose::QuestHub;
    bot.purpose_since_ms = 10_000;
    bot.blackboard
        .set(Key::QuestHubSpot, Value::Vec3(10.0, 0.0, 0.0));
    bot.blackboard.set(Key::QuestHubSpotMap, Value::U32(0));
    bot.blackboard
        .set(Key::QuestHubSpotEntry, Value::U32(ENTRY));
    bot.blackboard.set(Key::QuestHubSpotKillGoal, Value::U32(3));
    bot.blackboard.set(Key::QuestHubSpotKills, Value::U32(0));
    bot.blackboard
        .set(Key::QuestHubSpotSinceMs, Value::U64(10_000));
    bot.blackboard
        .set(Key::QuestHubSpotLastFightMs, Value::U64(10_000));

    let mut pulled = false;
    for _ in 0..30 {
        bot.interface.tick(STEP_MS);
        bot.interface.clear_events();
        tick(&mut bot, STEP_MS, false);
        pulled |= bot
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::Attack(MOB)));
    }
    assert!(pulled, "the questing bot pulls its objective mob");
}

/// A selection outlives the fight: a mob the bot fled from, that evaded back to its spawn, stays
/// selected and is attackable again once home. Not fighting the bot, it must not hold the Combat FSM
/// — the combat tree has nothing to open on, and the World tree (the one that moves) would never run
/// again: the live wedge, `Fighting Mangy Wolf (100%)` for three minutes, the wolf 155 yards off.
#[test]
fn a_selected_mob_that_is_not_fighting_the_bot_releases_the_combat_tree() {
    const WOLF: UnitHandle = 800;
    let mut bot = bot(PlayerClass::Rogue, PlayerSpec::RogueCombat);
    bot.interface.with_state(|s| {
        s.units.insert(WOLF, alive(6, at(155.0, 0.0)));
        s.unit_distance.insert(WOLF, 155.0);
        s.attackable.insert(WOLF);
        s.nearby_hostile = vec![WOLF];
        s.world_snap.self_.current_target = WOLF;
    });
    bot.purpose = crate::bot::purpose::Purpose::QuestHub;
    bot.purpose_since_ms = 10_000;

    let _ = run(&mut bot, 5, |_, _| {});

    assert_eq!(bot.active_fsm, ActiveFsm::World);
}

/// The other side of it: a selected mob that IS fighting the bot (its victim is the bot) keeps the
/// bot in its combat tree even before the attacker list catches up.
#[test]
fn a_selected_mob_fighting_the_bot_holds_the_combat_tree() {
    const WOLF: UnitHandle = 800;
    let mut bot = bot(PlayerClass::Rogue, PlayerSpec::RogueCombat);
    let me = bot.handle;
    bot.interface.with_state(|s| {
        s.units.insert(
            WOLF,
            MockUnit {
                current_target: me,
                ..alive(6, at(4.0, 0.0))
            },
        );
        s.unit_distance.insert(WOLF, 4.0);
        s.attackable.insert(WOLF);
        s.nearby_hostile = vec![WOLF];
        s.world_snap.self_.current_target = WOLF;
    });

    let _ = run(&mut bot, 3, |_, _| {});

    assert_eq!(bot.active_fsm, ActiveFsm::Combat);
}

/// A mob running away at low health has no victim, but the bot is still on its threat list: it is
/// still the bot's fight. Releasing it let the runner fetch its camp while the bot sat down to eat
/// (live: a Defias Bandit fled at 23%, the mage rested, walked on and died to three Bandits).
/// upstream: `AttackersValue::InCombat` (`getThreatManager().getThreat(player) > 0`).
#[test]
fn a_fleeing_selected_mob_with_the_bot_on_its_threat_list_holds_the_combat_tree() {
    const BANDIT: UnitHandle = 800;
    // The same stage as the evaded-wolf test above (a mob 155 yards off, the bot questing), so the
    // threat entry is the only difference.
    let mut bot = bot(PlayerClass::Rogue, PlayerSpec::RogueCombat);
    let me = bot.handle;
    bot.interface.with_state(|s| {
        s.units.insert(BANDIT, alive(9, at(155.0, 0.0)));
        s.unit_distance.insert(BANDIT, 155.0);
        s.attackable.insert(BANDIT);
        s.nearby_hostile = vec![BANDIT];
        s.world_snap.self_.current_target = BANDIT;
        s.threat.insert(
            BANDIT,
            vec![playerbot_world::BotThreatEntry {
                unit: me,
                threat: 120.0,
                is_online: true,
                is_taunted: false,
            }],
        );
    });
    bot.purpose = crate::bot::purpose::Purpose::QuestHub;
    bot.purpose_since_ms = 10_000;

    let _ = run(&mut bot, 5, |_, _| {});

    assert_eq!(bot.active_fsm, ActiveFsm::Combat);
}

/// COORDINATOR > COMBAT: a grouped bot fighting beyond its leash from the master runs back to the
/// group instead of chasing its target further away — the leash outranks the combat chase in the
/// same tick.
#[test]
fn a_bot_fighting_beyond_its_leash_runs_back_to_the_master() {
    const TARGET: UnitHandle = 700;
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(-60.0, 0.0), 60.0);
    bot.interface.with_state(|s| {
        s.units.insert(TARGET, alive(20, at(7.0, 0.0)));
        s.unit_distance.insert(TARGET, 7.0);
        s.attackers = vec![TARGET];
        s.nearby_hostile = vec![TARGET];
        s.attackable.insert(TARGET);
        s.world_snap.self_.current_target = TARGET;
        s.world_snap.self_.in_combat = true;
    });

    let applied = run(&mut bot, 20, |_, _| {});

    assert!(
        applied.contains(&Some(Move::Follow(MASTER, 0))),
        "the bot must head back to its master: {applied:?}"
    );
    assert!(
        !applied
            .iter()
            .any(|m| matches!(m, Some(Move::Follow(TARGET, _)))),
        "the bot must not chase its target beyond the leash: {applied:?}"
    );
}

/// A grouped bot attacked hundreds of yards from its master (grouped while it quested on its own)
/// fights back where it stands: the follow chase cannot close that gap and the travel executor holds
/// still through a fight, so a leash that ran it back would only freeze it under the mob. Live
/// (R9 dl1): the tank stood 620 yards out in the water, a murloc at 100% beating it down, for minutes.
#[test]
fn a_bot_attacked_far_beyond_sight_of_its_master_fights_instead_of_freezing() {
    const TARGET: UnitHandle = 700;
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(-620.0, 0.0), 620.0);
    bot.interface.with_state(|s| {
        s.units.insert(TARGET, alive(20, at(7.0, 0.0)));
        s.unit_distance.insert(TARGET, 7.0);
        s.attackers = vec![TARGET];
        s.nearby_hostile = vec![TARGET];
        s.attackable.insert(TARGET);
        s.world_snap.self_.current_target = TARGET;
        s.world_snap.self_.in_combat = true;
    });

    let applied = run(&mut bot, 20, |_, _| {});

    assert!(
        !applied.contains(&Some(Move::Follow(MASTER, 0))),
        "the chase cannot run 620 yards back: {applied:?}"
    );
    assert!(
        applied.contains(&Some(Move::Chase(TARGET))),
        "the bot closes on the mob attacking it: {applied:?}"
    );
}
