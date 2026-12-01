//! Multi-tick tests for the dungeon coordinator's orders through the REAL per-bot [`tick`]: the
//! events land, the narration gate holds, and a gated DPS bot does not touch the tank's mob until
//! the coordinator opens it (design D5).

use playerbot_world::{MockEvent, UnitHandle};

use super::movement_tests::{MASTER, alive, at, bot, grouped_with_master, run};
use crate::bot::coordination::{CoordinatorOrders, ThreatGate};
use crate::bot::events::BotEvent;
use crate::bot::settings::NarrationVerbosity;
use crate::bot::state::{BotState, PlayerClass, PlayerSpec};

/// The bot tank the mob is on.
const TANK: UnitHandle = 7;
/// The mob the group is fighting.
const MOB: UnitHandle = 42;

fn gate(open: bool) -> CoordinatorOrders {
    CoordinatorOrders {
        gates: vec![ThreatGate {
            target: MOB,
            tank: TANK,
            open,
        }],
        ..CoordinatorOrders::default()
    }
}

/// An Arms warrior (melee DPS) in a human's party: the human and the tank are fighting `MOB`, which
/// is on the tank, three yards from the bot.
fn dps_in_a_fight() -> Box<BotState<playerbot_world::MockWorld>> {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(3.0, 0.0), 3.0);
    bot.interface.set_group(&[MASTER, TANK]);
    bot.interface.with_state(|s| {
        let mut master = alive(20, at(3.0, 0.0));
        master.in_combat = true;
        master.current_target = MOB;
        s.units.insert(MASTER, master);
        s.units.insert(TANK, alive(20, at(2.0, 0.0)));
        let mut mob = alive(20, at(1.0, 0.0));
        mob.in_combat = true;
        mob.current_target = TANK;
        s.units.insert(MOB, mob);
        s.unit_distance.insert(MOB, 3.0);
        s.unit_distance.insert(TANK, 2.0);
        s.nearby_hostile = vec![MOB];
        s.world_snap.self_.in_combat = true;
    });
    bot.nearby_units = vec![MOB, TANK, MASTER];
    bot
}

fn attacked(events: &[MockEvent]) -> bool {
    events.contains(&MockEvent::Attack(MOB))
}

/// D5: a DPS bot whose gate is shut never swings at the tank's mob, tick after tick; once the
/// coordinator opens the gate it does.
#[test]
fn a_gated_dps_waits_for_dps_open_then_attacks() {
    let mut bot = dps_in_a_fight();
    bot.events.lock().push_back(BotEvent::OrdersAssigned {
        orders: gate(false),
    });
    let mut swung = false;
    let _ = run(&mut bot, 20, |_, b| {
        swung |= attacked(&b.interface.events());
    });
    // `run` clears the events before each tick, so check the last tick's too.
    swung |= attacked(&bot.interface.events());
    assert!(!swung, "the DPS hit the mob before the tank had it");
    assert_eq!(bot.settings.coordinator, gate(false));

    bot.events
        .lock()
        .push_back(BotEvent::OrdersAssigned { orders: gate(true) });
    let mut swung = false;
    for _ in 0..5 {
        let _ = run(&mut bot, 1, |_, _| {});
        swung |= attacked(&bot.interface.events());
    }
    assert!(swung, "an open gate lets the DPS attack");
}

/// Without orders (no coordinator) the same DPS assists straight away — the gate is the only
/// thing holding it above.
#[test]
fn an_uncoordinated_dps_assists_at_once() {
    let mut bot = dps_in_a_fight();
    let mut swung = false;
    for _ in 0..5 {
        let _ = run(&mut bot, 1, |_, _| {});
        swung |= attacked(&bot.interface.events());
    }
    assert!(swung);
}

/// D12: a critical call is spoken at every verbosity; a tactical one only from `normal` up.
#[test]
fn narration_honours_the_verbosity() {
    let said = |verbosity: NarrationVerbosity, critical: bool| {
        let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorProtection);
        bot.settings.narration_verbosity = verbosity;
        bot.events.lock().push_back(BotEvent::Narrate {
            line: "Start DPS!".to_owned(),
            critical,
        });
        let _ = run(&mut bot, 1, |_, _| {});
        bot.interface.events().contains(&MockEvent::GroupSay {
            msg: "Start DPS!".to_owned(),
            warning: critical,
        })
    };
    assert!(said(NarrationVerbosity::Quiet, true));
    assert!(!said(NarrationVerbosity::Quiet, false));
    assert!(said(NarrationVerbosity::Normal, false));
    assert!(said(NarrationVerbosity::High, false));
}

/// D14: the coordinator's mark event places the icon — 1..=8 on the event, the 0..=7 marker slot
/// on the group.
#[test]
fn a_mark_event_places_the_raid_icon() {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorProtection);
    bot.events.lock().push_back(BotEvent::MarkTarget {
        target: MOB,
        icon: 8,
    });
    let _ = run(&mut bot, 1, |_, _| {});
    assert!(bot.interface.events().contains(&MockEvent::SetTargetIcon {
        target: MOB,
        icon: 7
    }));
}

/// D14: with the gates open, the DPS kills the skull first — not the mob its master is hitting.
#[test]
fn the_dps_follows_the_skull() {
    const SKULL: UnitHandle = 43;
    let mut bot = dps_in_a_fight();
    bot.interface.with_state(|s| {
        let mut mob = alive(20, at(1.0, 1.0));
        mob.in_combat = true;
        mob.current_target = TANK;
        s.units.insert(SKULL, mob);
        s.unit_distance.insert(SKULL, 3.0);
        s.nearby_hostile = vec![MOB, SKULL];
        s.attackable.insert(SKULL);
    });
    bot.interface.set_raid_target_icon(7, SKULL);
    let mut orders = gate(true);
    orders.gates.push(ThreatGate {
        target: SKULL,
        tank: TANK,
        open: true,
    });
    bot.events
        .lock()
        .push_back(BotEvent::OrdersAssigned { orders });
    let mut hit_skull = false;
    let mut hit_other = false;
    for _ in 0..5 {
        let _ = run(&mut bot, 1, |_, _| {});
        let events = bot.interface.events();
        hit_skull |= events.contains(&MockEvent::Attack(SKULL));
        hit_other |= attacked(&events);
    }
    assert!(hit_skull, "the skull is the DPS's first target");
    assert!(!hit_other, "the master's mob waits its turn");
}

/// D14: with the coordinator holding its pulls, a bot never opens on a mob nobody is fighting —
/// not even the one its human master has selected while fighting something else.
#[test]
fn a_bot_holding_pulls_never_opens_on_an_unpulled_mob() {
    let unpulled = |held: bool| {
        let mut bot = dps_in_a_fight();
        bot.interface.with_state(|s| {
            if let Some(mob) = s.units.get_mut(&MOB) {
                mob.in_combat = false;
                mob.current_target = 0;
            }
        });
        if held {
            bot.events.lock().push_back(BotEvent::OrdersAssigned {
                orders: CoordinatorOrders {
                    directed: true,
                    hold_pulls: true,
                    ..CoordinatorOrders::default()
                },
            });
        }
        let mut swung = false;
        for _ in 0..10 {
            let _ = run(&mut bot, 1, |_, _| {});
            swung |= attacked(&bot.interface.events());
        }
        swung
    };
    assert!(
        unpulled(false),
        "uncoordinated, the bot assists onto its master's pick"
    );
    assert!(!unpulled(true), "held, the pull is the leader's");
}

/// D14: the coordinator's paced pull opens on the mob exactly like a `pull` order.
#[test]
fn a_pull_order_opens_on_the_mob() {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorProtection);
    bot.interface.with_state(|s| {
        s.units.insert(MOB, alive(20, at(15.0, 0.0)));
        s.unit_distance.insert(MOB, 15.0);
        s.nearby_hostile = vec![MOB];
        // A gun to pull with: a tank with no ranged pull refuses the order.
        s.equipped_weapon_subclass.insert(2, 3);
        s.knows_spell
            .insert(crate::data::spells::vanilla::ranged::SHOOT_GUN.0);
    });
    bot.events
        .lock()
        .push_back(BotEvent::PullOrder { target: MOB });
    let _ = run(&mut bot, 1, |_, _| {});
    assert_eq!(bot.settings.focus_target, Some(MOB));
    assert!(bot.bdi.forced_intention.is_some(), "committed to the pull");
}

/// D14: between pulls the bot walks to its spot behind the tank and holds it there, outranking
/// the formation follow.
#[test]
fn a_bot_waits_in_line_behind_the_tank() {
    use crate::bot::coordination::HoldBehind;
    let mut bot = bot(PlayerClass::Mage, PlayerSpec::MageFrost);
    grouped_with_master(&mut bot, at(30.0, 0.0), 30.0);
    bot.interface.with_state(|s| {
        // The tank 20 yards out, facing +x: rank 0's spot is 8 yards behind it, at x = 12.
        let mut tank = alive(20, at(20.0, 0.0));
        tank.pos.o = 0.0;
        s.units.insert(TANK, tank);
        s.unit_distance.insert(TANK, 20.0);
    });
    bot.events.lock().push_back(BotEvent::OrdersAssigned {
        orders: CoordinatorOrders {
            directed: true,
            hold_pulls: true,
            hold_behind: Some(HoldBehind {
                anchor: TANK,
                index: 0,
                facing: None,
            }),
            ..CoordinatorOrders::default()
        },
    });
    let _ = run(&mut bot, 1, |_, _| {});
    let walked = bot.interface.events().iter().any(
        |e| matches!(e, MockEvent::MoveTo { x, y, .. } if (x - 12.0).abs() < 0.1 && y.abs() < 0.1),
    );
    assert!(
        walked,
        "walks to its spot behind the tank, not after the master: {:?}",
        bot.interface.events()
    );
    // On the spot it holds there (a coordinator-class stop outranks the follow).
    bot.interface
        .with_state(|s| s.world_snap.self_.pos = at(12.0, 0.0));
    let _ = run(&mut bot, 3, |_, _| {});
    assert!(
        !bot.interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::Follow { .. } | MockEvent::MoveTo { .. })),
        "holds its spot: {:?}",
        bot.interface.events()
    );
}

/// A rank's spot the navmesh cannot route to (inside a mine's rock wall) is not walked to: the bot
/// takes the nearer spot straight behind the tank instead (live R12: a rogue sent into the rock).
#[test]
fn a_bot_never_walks_to_a_spot_behind_the_tank_it_cannot_reach() {
    use crate::bot::coordination::HoldBehind;
    let mut bot = bot(PlayerClass::Rogue, PlayerSpec::RogueCombat);
    grouped_with_master(&mut bot, at(30.0, 0.0), 30.0);
    bot.interface.with_state(|s| {
        // The tank at x = 20 facing +x: rank 1's spot is 8 yards behind and 3 to the side, at
        // (12, ±3); straight behind is (12, 0); half as far behind is (16, 0).
        let mut tank = alive(20, at(20.0, 0.0));
        tank.pos.o = 0.0;
        s.units.insert(TANK, tank);
        s.unit_distance.insert(TANK, 20.0);
        s.unpathable = vec![(12.0, 3.0), (12.0, -3.0), (12.0, 0.0)];
    });
    bot.events.lock().push_back(BotEvent::OrdersAssigned {
        orders: CoordinatorOrders {
            directed: true,
            hold_pulls: true,
            hold_behind: Some(HoldBehind {
                anchor: TANK,
                index: 1,
                facing: None,
            }),
            ..CoordinatorOrders::default()
        },
    });
    let _ = run(&mut bot, 1, |_, _| {});
    let moves: Vec<(f32, f32)> = bot
        .interface
        .events()
        .iter()
        .filter_map(|e| match e {
            MockEvent::MoveTo { x, y, .. } => Some((*x, *y)),
            _ => None,
        })
        .collect();
    assert!(
        moves
            .iter()
            .any(|&(x, y)| (x - 16.0).abs() < 0.1 && y.abs() < 0.1),
        "walks to the reachable spot half as far behind: {moves:?}"
    );
    assert!(
        moves.iter().all(|&(x, _)| (x - 12.0).abs() > 0.5),
        "never to the unreachable rank spot: {moves:?}"
    );
}

/// A leading tank walking back to its pull spot faces away from the pack; the coordinator's facing
/// (toward the pack, +x) puts the line on the far side from it, not "behind" the tank's back —
/// which would be toward the pack.
#[test]
fn a_bot_lines_up_by_the_coordinators_facing_not_the_tanks() {
    use crate::bot::coordination::HoldBehind;
    let mut bot = bot(PlayerClass::Mage, PlayerSpec::MageFrost);
    grouped_with_master(&mut bot, at(30.0, 0.0), 30.0);
    bot.interface.with_state(|s| {
        // The tank 20 yards out, facing -x (walking back), the pack ahead along +x.
        let mut tank = alive(20, at(20.0, 0.0));
        tank.pos.o = core::f32::consts::PI;
        s.units.insert(TANK, tank);
        s.unit_distance.insert(TANK, 20.0);
    });
    bot.events.lock().push_back(BotEvent::OrdersAssigned {
        orders: CoordinatorOrders {
            directed: true,
            hold_pulls: true,
            hold_behind: Some(HoldBehind {
                anchor: TANK,
                index: 0,
                facing: Some(0.0),
            }),
            ..CoordinatorOrders::default()
        },
    });
    let _ = run(&mut bot, 1, |_, _| {});
    let walked = bot.interface.events().iter().any(
        |e| matches!(e, MockEvent::MoveTo { x, y, .. } if (x - 12.0).abs() < 0.1 && y.abs() < 0.1),
    );
    assert!(
        walked,
        "waits at x = 12, away from the pack: {:?}",
        bot.interface.events()
    );
}

/// A ready check a leader starts reaches the bot as an event and is answered — once — on the real
/// tick (the server hands bots the prompt they have no session to receive).
#[test]
fn a_ready_check_is_answered_once_through_the_tick() {
    let mut bot = bot(PlayerClass::Paladin, PlayerSpec::PaladinHoly);
    bot.events
        .lock()
        .push_back(BotEvent::ReadyCheckRequested { requester: MASTER });
    let answered = |bot: &BotState<playerbot_world::MockWorld>| {
        bot.interface
            .events()
            .iter()
            .filter(|e| matches!(e, MockEvent::AcceptReadyCheck))
            .count()
    };
    // `run` clears the mock's events before each tick: tally each tick's before the next.
    let mut answers = 0;
    let _ = run(&mut bot, 3, |_, bot| answers += answered(bot));
    answers += answered(&bot);
    assert_eq!(answers, 1);
}
