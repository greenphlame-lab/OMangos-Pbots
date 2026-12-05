//! Pins for the "stay with the group" rules: the `OutNumbered` flee guards and its exit, and the
//! combat leash.

use playerbot_world::{BotPosition, MockEvent, MockUnit, MockWorld, UnitHandle};

use super::{Bt, DISENGAGE_GIVE_UP_MS, FLEE_GIVE_UP_MS, FLEE_RETRY_MS};
use crate::bot::settings::{BotStateKind, KitContext, StrategyFlags};
use crate::engine::bt_nodes::{BtNode, BtResult};
use crate::engine::context::tests::TestCtxOwned;

const FOE_A: UnitHandle = 42;
const FOE_B: UnitHandle = 43;
const FRIEND: UnitHandle = 77;

fn mob(level: u8) -> MockUnit {
    MockUnit {
        level,
        health: 1_000,
        max_health: 1_000,
        is_alive: true,
        ..MockUnit::default()
    }
}

/// A level-20 warrior at full HP under the `flee` strategy, attacked by two mobs four levels up —
/// a fight it loses on raw power (foe ~1600 vs friend ~200), so a lone bot in the open world runs.
fn outnumbered() -> TestCtxOwned {
    let mut owned = TestCtxOwned::new();
    owned
        .settings
        .strategies
        .set(BotStateKind::Combat, StrategyFlags::FLEE);
    owned.snap.self_.level = 20;
    owned.snap.self_.health = 1_000;
    owned.snap.self_.max_health = 1_000;
    owned.snap.self_.max_mana = 0;
    owned.snap.self_.is_alive = true;
    owned.attackers = vec![FOE_A, FOE_B];
    owned.interface = MockWorld::builder()
        .unit(FOE_A, mob(24))
        .unit(FOE_B, mob(24))
        .build();
    owned
}

#[test]
fn a_lone_bot_flees_a_fight_it_is_losing() {
    let mut owned = outnumbered();
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Success);
}

/// upstream `OutNumberedTrigger`: never inside a dungeon or raid — there the bot holds its place.
#[test]
fn a_bot_in_a_dungeon_does_not_flee_at_full_health() {
    let mut owned = outnumbered();
    owned.snap.instance_id = 7;
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Failure);
}

/// upstream `OutNumberedTrigger`: never in a group with a real player master.
#[test]
fn a_bot_in_a_human_group_does_not_flee_at_full_health() {
    let mut owned = outnumbered();
    owned.snap.group_size = 2;
    owned.settings.kit = KitContext::HumanGroup;
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Failure);
}

/// upstream `OutNumberedTrigger`: never in a raid group.
#[test]
fn a_bot_in_a_raid_group_does_not_flee_at_full_health() {
    let mut owned = outnumbered();
    owned.snap.group_size = 10;
    owned.snap.is_raid_group = true;
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Failure);
}

/// upstream `OutNumberedTrigger`: a foe ten or more levels below the bot is skipped outright — it
/// neither adds to the threat nor (through the formula's negative values far below the bot) offsets
/// it. Two orange mobs (2 × ~600 vs the bot's ~200) are a losing fight however many grey critters
/// are also on the bot — thirty of them at the formula's −50 each would otherwise cancel it out.
/// (Orange, not yellow: a wild solo bot leaves yellow-con fights to the back-off, U178.)
#[test]
fn trivially_low_foes_neither_add_to_nor_offset_the_threat() {
    let mut owned = outnumbered();
    owned.attackers = vec![FOE_A, FOE_B];
    owned.attackers.extend(100..130);
    let mut builder = MockWorld::builder()
        .unit(FOE_A, mob(23))
        .unit(FOE_B, mob(23));
    for h in 100..130 {
        builder = builder.unit(h, mob(5));
    }
    owned.interface = builder.build();
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Success);
}

/// upstream `OutNumberedTrigger`: each friendly player within 10 yards adds its power.
#[test]
fn a_friend_standing_by_tips_the_balance() {
    // One mob four levels up: foe ~800 vs the bot's own ~200 — a lone bot runs …
    let mut owned = outnumbered();
    owned.attackers = vec![FOE_A];
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Success);

    // … but with a level-26 friend (~1200) at its side it stands (~1400 vs ~800).
    let mut owned = outnumbered();
    owned.attackers = vec![FOE_A];
    owned.snap.group_members[0] = FRIEND;
    owned.snap.group_size = 2;
    owned.interface = MockWorld::builder()
        .unit(FOE_A, mob(24))
        .unit(FRIEND, mob(26))
        .unit_distance(FRIEND, 4.0)
        .build();
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Failure);
}

/// EXIT: a flight still being hit after `FLEE_GIVE_UP_MS` is hopeless — the bot fights back, and
/// does not turn to run again until `FLEE_RETRY_MS` has passed.
#[test]
fn a_bot_that_cannot_escape_stops_fleeing_and_fights_back() {
    let mut owned = outnumbered();
    owned.time_ms = 10_000;
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Success);
    owned.time_ms = 10_000 + FLEE_GIVE_UP_MS - 1;
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Success);

    owned.time_ms = 10_000 + FLEE_GIVE_UP_MS;
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Failure);
    owned.time_ms = 10_000 + FLEE_GIVE_UP_MS + FLEE_RETRY_MS - 1;
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Failure);

    owned.time_ms = 10_000 + FLEE_GIVE_UP_MS + FLEE_RETRY_MS;
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Success);
}

/// A wild solo bot running from three attackers (Silvermoon's disengage) keeps running until they
/// can leash — not just the eight seconds an ordinary flight gets — and only then gives up.
#[test]
fn a_disengaging_bot_runs_long_enough_for_its_attackers_to_leash() {
    const FOE_C: UnitHandle = 44;
    let mut owned = outnumbered();
    owned.attackers = vec![FOE_A, FOE_B, FOE_C];
    owned.interface = MockWorld::builder()
        .unit(FOE_A, mob(20))
        .unit(FOE_B, mob(20))
        .unit(FOE_C, mob(20))
        .build();
    owned.time_ms = 10_000;
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Success);
    owned.time_ms = 10_000 + FLEE_GIVE_UP_MS + 5_000;
    assert_eq!(
        Bt::ShouldFlee.tick(&mut owned.ctx()),
        BtResult::Success,
        "still running past the ordinary give-up"
    );
    owned.time_ms = 10_000 + DISENGAGE_GIVE_UP_MS;
    assert_eq!(Bt::ShouldFlee.tick(&mut owned.ctx()), BtResult::Failure);
}

const MASTER: UnitHandle = 999;

fn leashed(dist: f32) -> TestCtxOwned {
    let mut owned = TestCtxOwned::new();
    owned.interface = MockWorld::builder()
        .unit(
            MASTER,
            MockUnit {
                is_alive: true,
                pos: BotPosition::default(),
                ..MockUnit::default()
            },
        )
        .unit_distance(MASTER, dist)
        .build();
    owned
}

fn follows_master(events: &[MockEvent]) -> bool {
    events
        .iter()
        .any(|e| matches!(e, MockEvent::Follow { target, .. } if *target == MASTER))
}

/// Inside the leash the bot fights where it is; beyond it, it runs back to its master and keeps
/// running until it is within half the leash (the hysteresis), then is released again.
#[test]
fn the_combat_leash_pulls_a_strayed_bot_back_with_hysteresis() {
    let mut owned = leashed(30.0);
    let leash = owned.settings.max_combat_range;
    {
        let mut ctx = owned.ctx();
        ctx.master_guid = Some(MASTER);
        assert_eq!(Bt::CombatLeash.tick(&mut ctx), BtResult::Failure);
    }

    owned
        .interface
        .with_state(|s| s.unit_distance.insert(MASTER, leash + 5.0));
    {
        let mut ctx = owned.ctx();
        ctx.master_guid = Some(MASTER);
        assert_eq!(Bt::CombatLeash.tick(&mut ctx), BtResult::Running);
    }
    assert!(follows_master(&owned.interface.events()));

    // Back inside the leash but not yet within half of it: still returning.
    owned
        .interface
        .with_state(|s| s.unit_distance.insert(MASTER, leash * 0.75));
    {
        let mut ctx = owned.ctx();
        ctx.master_guid = Some(MASTER);
        assert_eq!(Bt::CombatLeash.tick(&mut ctx), BtResult::Running);
    }

    owned
        .interface
        .with_state(|s| s.unit_distance.insert(MASTER, leash * 0.4));
    let mut ctx = owned.ctx();
    ctx.master_guid = Some(MASTER);
    assert_eq!(Bt::CombatLeash.tick(&mut ctx), BtResult::Failure);
}

/// A bot with no master of its own (solo, or the group's leader) is never leashed.
#[test]
fn the_combat_leash_ignores_a_masterless_bot() {
    let mut owned = leashed(500.0);
    assert_eq!(Bt::CombatLeash.tick(&mut owned.ctx()), BtResult::Failure);
}

const TANK: UnitHandle = 50;
const MOB: UnitHandle = 60;

fn tank_selecting_mob(tank_in_combat: bool) -> TestCtxOwned {
    let mut owned = TestCtxOwned::new();
    owned.snap.group_size = 2;
    owned.snap.group_members[0] = TANK;
    owned.interface = MockWorld::builder()
        .unit(
            TANK,
            MockUnit {
                is_alive: true,
                in_combat: tank_in_combat,
                current_target: MOB,
                ..MockUnit::default()
            },
        )
        .unit(MOB, mob(20))
        .group_tank(TANK)
        .build();
    owned.interface.with_state(|s| {
        s.attackable.insert(MOB);
    });
    owned
}

fn engaged(events: &[MockEvent]) -> bool {
    events
        .iter()
        .any(|e| matches!(e, MockEvent::Attack(MOB) | MockEvent::SelectTarget(MOB)))
}

/// Assist joins a fight: a tank that has only SELECTED a mob (inspecting / marking it before the
/// pull) does not send the bot in ahead of it; once the tank is fighting it, the bot assists.
#[test]
fn assist_waits_for_the_tank_to_be_in_combat() {
    let mut owned = tank_selecting_mob(false);
    assert_eq!(Bt::AssistLeader.tick(&mut owned.ctx()), BtResult::Failure);
    assert!(!engaged(&owned.interface.events()));

    let mut owned = tank_selecting_mob(true);
    assert_eq!(Bt::AssistLeader.tick(&mut owned.ctx()), BtResult::Success);
    assert!(engaged(&owned.interface.events()));
}
