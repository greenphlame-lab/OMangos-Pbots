//! Multi-tick tests for the ranged pull (`pull` / `pull back` / the coordinator's paced pull) through
//! the REAL per-bot [`tick`]: the walk into range never attacks, the bot stops before it fires the
//! class pull action, a plain pull holds, a returning pull walks back and only ends once there,
//! nothing else moves the bot while a pull runs, and the pet waits out the pull passively.
//! upstream: `PullStrategy` / `PullActions.cpp` / `PullEndTrigger` / `ReturnToPullPosition*`.

use playerbot_world::{MockEvent, MockWorld, PetReactState, SpellId, UnitHandle};

use super::movement_tests::{MASTER, SELF, STEP_MS, alive, at, bot, grouped_with_master};
use super::tick;
use crate::bot::coordination::{CoordinatorOrders, ThreatGate};
use crate::bot::events::BotEvent;
use crate::bot::settings::{BotStateKind, StrategyFlags};
use crate::bot::state::{BotState, PlayerClass, PlayerSpec};
use crate::combat::pull::PullPhase;
use crate::commands::{BotCommand, ChatOrigin, PendingCommand, SecurityLevel};
use crate::data::spells::vanilla::{druid, paladin, ranged, shaman};

/// The mob to pull.
const MOB: UnitHandle = 42;
/// Another mob, for the self-defence case.
const ADD: UnitHandle = 43;
/// `ITEM_SUBCLASS_WEAPON_GUN` / `_WAND`.
const GUN: u32 = 3;
const WAND: u32 = 19;

type Bot = Box<BotState<MockWorld>>;

/// A bot of `class`/`spec` in a human's party (the master beside it), with the `pull` strategy on
/// and `pull back` off, casting freely, and `MOB` standing `dist` yards out along +x.
fn puller(class: PlayerClass, spec: PlayerSpec, dist: f32) -> Bot {
    let mut bot = bot(class, spec);
    grouped_with_master(&mut bot, at(1.0, 0.0), 1.0);
    let combat = bot.settings.strategies.get_mut(BotStateKind::Combat);
    combat.insert(StrategyFlags::PULL);
    combat.remove(StrategyFlags::PULL_BACK);
    bot.interface.with_state(|s| {
        s.can_cast_default = true;
        s.units.insert(MOB, alive(20, at(dist, 0.0)));
        s.unit_distance.insert(MOB, dist);
        s.nearby_hostile = vec![MOB];
        s.units.get_mut(&MASTER).expect("master").current_target = MOB;
    });
    bot
}

/// A warrior with a gun that knows Shoot Gun (30 y).
fn gunner(dist: f32) -> Bot {
    let mut bot = puller(PlayerClass::Warrior, PlayerSpec::WarriorProtection, dist);
    bot.interface.with_state(|s| {
        s.equipped_weapon_subclass.insert(2, GUN);
        s.knows_spell.insert(ranged::SHOOT_GUN.0);
        s.spell_max_range.insert(ranged::SHOOT_GUN.0, 30.0);
    });
    bot
}

fn command(bot: &mut Bot, command: BotCommand) {
    bot.pending_commands
        .lock()
        .push_back(PendingCommand::external(
            MASTER,
            SecurityLevel::AllowAll,
            ChatOrigin::INTERNAL,
            command,
        ));
}

/// One full tick; returns the events it produced.
fn step(bot: &mut Bot) -> Vec<MockEvent> {
    bot.interface.tick(STEP_MS);
    bot.interface.clear_events();
    tick(bot, STEP_MS, false);
    bot.interface.events()
}

/// Move the bot to `x` on the line to the mob (at `mob_x`), keeping the mock distance in step.
fn place(bot: &mut Bot, x: f32, mob_x: f32) {
    bot.interface.with_state(|s| {
        s.world_snap.self_.pos = at(x, 0.0);
        s.units.get_mut(&MOB).expect("mob").pos = at(mob_x, 0.0);
        s.unit_distance.insert(MOB, (mob_x - x).abs());
    });
}

/// The mob turns on the bot.
fn mob_on_me(bot: &mut Bot) {
    bot.interface.with_state(|s| {
        let mob = s.units.get_mut(&MOB).expect("mob");
        mob.current_target = SELF;
        mob.in_combat = true;
    });
}

fn casts(events: &[MockEvent], spell: SpellId) -> bool {
    events.iter().any(
        |e| matches!(e, MockEvent::CastSpell { spell: s, target } if *s == spell && *target == MOB),
    )
}

fn attacked(events: &[MockEvent]) -> bool {
    events.iter().any(|e| matches!(e, MockEvent::Attack(_)))
}

fn moved(events: &[MockEvent]) -> bool {
    events.iter().any(|e| {
        matches!(
            e,
            MockEvent::MoveTo { .. }
                | MockEvent::Follow { .. }
                | MockEvent::Chase(_)
                | MockEvent::StopMoving
        )
    })
}

/// Tick until `spell` is cast at the mob (at most `limit` ticks); every tick's events are checked
/// for an `attack`, which a pull must never issue. Returns the events of the casting tick.
fn until_cast(bot: &mut Bot, spell: SpellId, limit: usize) -> Vec<MockEvent> {
    for i in 0..limit {
        let events = step(bot);
        assert!(
            !attacked(&events),
            "tick {i}: the pull attacked: {events:?}"
        );
        if casts(&events, spell) {
            return events;
        }
    }
    panic!("no {spell:?} at the mob in {limit} ticks");
}

/// Out of range, `pull` walks the bot to the reach-pull point (5 y inside Shoot Gun's 30 y, less
/// contact: 24.5 y short of the mob) — and never attacks.
#[test]
fn an_out_of_range_pull_walks_into_range_and_never_attacks() {
    let mut bot = gunner(40.0);
    command(&mut bot, BotCommand::Pull(None));
    for i in 0..5 {
        let events = step(&mut bot);
        assert!(!attacked(&events), "tick {i}: {events:?}");
        assert!(
            !casts(&events, ranged::SHOOT_GUN),
            "fired out of range on tick {i}"
        );
        if i == 0 {
            assert!(
                events.iter().any(|e| matches!(e,
                    MockEvent::MoveTo { x, .. } if (x - 15.5).abs() < 0.1)),
                "walks to 24.5 y short of the mob: {events:?}"
            );
        }
    }
    let pull = bot.blackboard.pull.expect("the pull is on");
    assert_eq!(pull.phase, PullPhase::Approach);
    assert_eq!(bot.settings.focus_target, Some(MOB));
}

/// In range, the bot stops first and only then fires (the cast would fail on the move).
#[test]
fn in_range_the_bot_stops_then_shoots() {
    let mut bot = gunner(40.0);
    command(&mut bot, BotCommand::Pull(None));
    let _ = step(&mut bot); // the walk starts
    place(&mut bot, 15.5, 40.0);
    let mut stopped = false;
    for i in 0..20 {
        let events = step(&mut bot);
        assert!(!attacked(&events));
        stopped |= events.contains(&MockEvent::StopMoving);
        if casts(&events, ranged::SHOOT_GUN) {
            assert!(stopped, "fired on tick {i} before stopping");
            assert_eq!(
                bot.blackboard.pull.expect("pulling").phase,
                PullPhase::Pulled
            );
            return;
        }
    }
    panic!("never shot");
}

/// Each class pulls with its own action. upstream: the class `"pull"` strategy factories.
#[test]
fn every_class_fires_its_own_pull_action() {
    // A mage shoots its wand.
    let mut mage = puller(PlayerClass::Mage, PlayerSpec::MageFrost, 28.0);
    mage.interface.with_state(|s| {
        s.equipped_weapon_subclass.insert(2, WAND);
        s.knows_spell.insert(ranged::SHOOT.0);
        s.spell_max_range.insert(ranged::SHOOT.0, 30.0);
    });
    command(&mut mage, BotCommand::Pull(None));
    let _ = until_cast(&mut mage, ranged::SHOOT, 5);

    // A shaman needs no ranged weapon for Lightning Bolt.
    let mut shaman_bot = puller(PlayerClass::Shaman, PlayerSpec::ShamanElemental, 28.0);
    shaman_bot.interface.with_state(|s| {
        s.knows_spell.insert(shaman::LIGHTNING_BOLT.0);
        s.spell_max_range.insert(shaman::LIGHTNING_BOLT.0, 30.0);
    });
    command(&mut shaman_bot, BotCommand::Pull(None));
    let _ = until_cast(&mut shaman_bot, shaman::LIGHTNING_BOLT, 5);
}

/// A paladin seals itself first, then judges from 9.5 y.
#[test]
fn a_paladin_seals_then_judges() {
    let mut bot = puller(PlayerClass::Paladin, PlayerSpec::PaladinProtection, 9.0);
    bot.interface.with_state(|s| {
        s.knows_spell
            .extend([paladin::JUDGEMENT.0, paladin::SEAL_OF_RIGHTEOUSNESS.0]);
        s.spell_max_range.insert(paladin::JUDGEMENT.0, 10.0);
    });
    command(&mut bot, BotCommand::Pull(None));
    let events = step(&mut bot);
    assert!(
        events.contains(&MockEvent::CastSpell {
            spell: paladin::SEAL_OF_RIGHTEOUSNESS,
            target: SELF,
        }),
        "the seal comes first: {events:?}"
    );
    assert!(!casts(&events, paladin::JUDGEMENT));
    bot.interface.with_state(|s| {
        s.auras
            .entry(SELF)
            .or_default()
            .push(playerbot_world::BotAuraInfo {
                spell_id: paladin::SEAL_OF_RIGHTEOUSNESS.0,
                ..playerbot_world::BotAuraInfo::default()
            });
    });
    let _ = until_cast(&mut bot, paladin::JUDGEMENT, 5);
}

/// A paladin out of Judgement's range walks to a point inside it — never the melee pursuit, which
/// needs a victim a puller does not have (live R11: a paladin tank stood "approaching" for minutes).
#[test]
fn a_paladin_out_of_judgement_range_walks_into_it() {
    let mut bot = puller(PlayerClass::Paladin, PlayerSpec::PaladinProtection, 18.5);
    bot.interface.with_state(|s| {
        s.knows_spell
            .extend([paladin::JUDGEMENT.0, paladin::SEAL_OF_RIGHTEOUSNESS.0]);
        s.spell_max_range.insert(paladin::JUDGEMENT.0, 10.0);
        s.auras
            .entry(SELF)
            .or_default()
            .push(playerbot_world::BotAuraInfo {
                spell_id: paladin::SEAL_OF_RIGHTEOUSNESS.0,
                ..playerbot_world::BotAuraInfo::default()
            });
    });
    command(&mut bot, BotCommand::Pull(None));
    let events = step(&mut bot);
    assert!(
        !events.iter().any(|e| matches!(e, MockEvent::Chase(_))),
        "no melee pursuit: {events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(e,
            MockEvent::MoveTo { x, .. } if (x - 14.0).abs() < 0.1)),
        "walks to 4.5 y short of the mob: {events:?}"
    );
}

/// A feral druid shifts to bear form, then pulls with Faerie Fire (Feral).
#[test]
fn a_feral_druid_pulls_with_feral_faerie_fire_from_bear_form() {
    // 28 y: inside Faerie Fire's range, outside the 25 y at which a caster-form (so "ranged")
    // druid's pull would end at once.
    let mut bot = puller(PlayerClass::Druid, PlayerSpec::DruidFeral, 28.0);
    bot.interface.with_state(|s| {
        s.knows_spell
            .extend([druid::FAERIE_FIRE_FERAL.0, druid::BEAR_FORM.0]);
        s.spell_max_range.insert(druid::FAERIE_FIRE_FERAL.0, 30.0);
    });
    command(&mut bot, BotCommand::Pull(None));
    let events = step(&mut bot);
    assert!(
        events.contains(&MockEvent::CastSpell {
            spell: druid::BEAR_FORM,
            target: SELF,
        }),
        "bear form first: {events:?}"
    );
    bot.interface
        .with_state(|s| s.world_snap.self_.shapeshift_form = 5);
    let _ = until_cast(&mut bot, druid::FAERIE_FIRE_FERAL, 5);
}

/// No ranged weapon: the bot refuses with upstream's line, and neither moves nor attacks.
#[test]
fn a_bot_with_no_way_to_pull_refuses_and_stays_put() {
    let mut bot = puller(PlayerClass::Warrior, PlayerSpec::WarriorProtection, 40.0);
    bot.interface
        .with_state(|s| s.knows_spell.insert(ranged::SHOOT.0));
    command(&mut bot, BotCommand::Pull(None));
    let events = step(&mut bot);
    assert!(
        events.contains(&MockEvent::Whisper {
            target: MASTER,
            msg: "Can't perform pull action 'shoot'".to_owned(),
        }),
        "{events:?}"
    );
    assert!(bot.blackboard.pull.is_none());
    for _ in 0..5 {
        let events = step(&mut bot);
        assert!(!attacked(&events), "{events:?}");
        assert!(
            !events.iter().any(|e| matches!(e,
                MockEvent::MoveTo { x, .. } if *x > 2.0)),
            "walked toward the mob: {events:?}"
        );
    }
}

/// A target beyond three react distances is refused.
#[test]
fn a_target_too_far_away_is_refused() {
    let mut bot = gunner(500.0);
    command(&mut bot, BotCommand::Pull(None));
    let events = step(&mut bot);
    assert!(events.contains(&MockEvent::Whisper {
        target: MASTER,
        msg: "The target is too far away".to_owned(),
    }));
    assert!(bot.blackboard.pull.is_none());
}

/// Shot from range: run the pull up to the landed shot with the mob coming for the bot, which
/// stands at `x` (the mob at `mob_x`).
fn shot_and_coming(bot: &mut Bot, x: f32, mob_x: f32) {
    let _ = step(bot);
    place(bot, x, mob_x);
    let _ = until_cast(bot, ranged::SHOOT_GUN, 20);
    mob_on_me(bot);
}

/// Tick until the bot is sent back to the origin (the pull spot) — the movement arbiter holds the
/// stop before the shot for its dwell, so the walk back starts within about a second.
fn until_walks_home(bot: &mut Bot) -> bool {
    (0..15).any(|_| {
        step(bot)
            .iter()
            .any(|e| matches!(e, MockEvent::MoveTo { x, y, .. } if x.abs() < 0.1 && y.abs() < 0.1))
    })
}

/// `pull back`: once the mob is coming the bot walks back to where it stood, and the pull only
/// ends once it is there — even with the mob already in melee.
#[test]
fn pull_back_walks_home_and_ends_only_there() {
    let mut bot = gunner(40.0);
    command(&mut bot, BotCommand::PullBack(None));
    shot_and_coming(&mut bot, 15.5, 40.0);
    assert!(until_walks_home(&mut bot), "walks back to the pull spot");
    assert_eq!(
        bot.blackboard.pull.expect("still pulling").phase,
        PullPhase::Returning
    );
    // The mob catches up halfway: in melee, but the bot is not home yet — still pulling.
    place(&mut bot, 8.0, 10.0);
    let _ = step(&mut bot);
    assert!(
        bot.blackboard.pull.is_some(),
        "a returning pull does not end in melee before it is home"
    );
    // Home, with the mob on it: over.
    place(&mut bot, 0.0, 2.0);
    let _ = step(&mut bot);
    assert!(bot.blackboard.pull.is_none(), "home and in melee: done");
}

/// The `pull back` strategy makes a plain `pull` return too (upstream).
#[test]
fn the_pull_back_strategy_makes_every_pull_return() {
    let mut bot = gunner(40.0);
    bot.settings
        .strategies
        .get_mut(BotStateKind::Combat)
        .insert(StrategyFlags::PULL_BACK);
    command(&mut bot, BotCommand::Pull(None));
    shot_and_coming(&mut bot, 15.5, 40.0);
    assert!(until_walks_home(&mut bot));
}

/// A plain `pull` holds where it shot while the mob comes, and ends when it arrives.
#[test]
fn a_plain_pull_holds_until_the_mob_arrives() {
    let mut bot = gunner(40.0);
    command(&mut bot, BotCommand::Pull(None));
    shot_and_coming(&mut bot, 15.5, 40.0);
    place(&mut bot, 15.5, 30.0);
    for i in 0..10 {
        let events = step(&mut bot);
        assert!(!moved(&events), "tick {i}: moved while holding: {events:?}");
        assert!(!attacked(&events));
        assert!(
            !casts(&events, ranged::SHOOT_GUN),
            "tick {i}: shot again at a mob already coming"
        );
    }
    assert!(bot.blackboard.pull.is_some());
    place(&mut bot, 15.5, 20.0);
    let _ = step(&mut bot);
    assert!(
        bot.blackboard.pull.is_none(),
        "the mob arrived: the pull is over"
    );
    assert_eq!(
        bot.settings.focus_target,
        Some(MOB),
        "and the bot fights it"
    );
}

/// A `pull` order ends with its pull: once the pulled mob has arrived, a tank takes an add off its
/// groupmate (`tank assist`) instead of the order pinning it to the pulled mob until that dies.
/// upstream: `PullEndAction::Execute` → `PullStrategy::OnPullEnded` clears the pull target.
#[test]
fn a_tank_whose_pull_is_over_takes_an_add_off_a_groupmate() {
    let mut bot = gunner(40.0);
    command(&mut bot, BotCommand::Pull(None));
    shot_and_coming(&mut bot, 15.5, 40.0);
    place(&mut bot, 15.5, 20.0);
    bot.interface.with_state(|s| {
        s.attackers = vec![MOB];
        s.threat.insert(
            MOB,
            vec![playerbot_world::BotThreatEntry {
                unit: SELF,
                threat: 100.0,
                is_online: true,
                is_taunted: false,
            }],
        );
    });
    let _ = step(&mut bot);
    assert!(bot.blackboard.pull.is_none(), "the mob arrived");
    // An add turns on the master, beside the bot.
    bot.interface.with_state(|s| {
        let mut add = alive(20, at(17.0, 1.0));
        add.current_target = MASTER;
        add.in_combat = true;
        s.units.insert(ADD, add);
        s.unit_distance.insert(ADD, 2.0);
        s.nearby_hostile = vec![MOB, ADD];
    });
    let took = (0..15).any(|_| {
        step(&mut bot)
            .iter()
            .any(|e| matches!(e, MockEvent::Attack(t) if *t == ADD))
    });
    assert!(took, "the tank never went for the add on its groupmate");
    assert!(
        bot.bdi.forced_intention.is_none(),
        "the pull order ended with the pull"
    );
}

/// While a pull runs, the combat leash (a master far away) and the coordinator's holds cannot move
/// or stop the bot: it walks to its pull and shoots.
#[test]
fn the_leash_and_the_coordinator_cannot_preempt_a_pull() {
    let mut bot = gunner(40.0);
    // The master 60 y behind: beyond the 40 y leash.
    bot.interface.with_state(|s| {
        s.units.get_mut(&MASTER).expect("master").pos = at(-60.0, 0.0);
        s.unit_distance.insert(MASTER, 60.0);
    });
    bot.events.lock().push_back(BotEvent::OrdersAssigned {
        orders: CoordinatorOrders {
            directed: true,
            hold_pulls: true,
            gates: vec![ThreatGate {
                target: MOB,
                tank: MASTER,
                open: false,
            }],
            ..CoordinatorOrders::default()
        },
    });
    command(&mut bot, BotCommand::Pull(None));
    let events = step(&mut bot);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, MockEvent::Follow { target, .. } if *target == MASTER)),
        "the leash pulled the bot back: {events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(e,
            MockEvent::MoveTo { x, .. } if (x - 15.5).abs() < 0.1)),
        "walks to its pull: {events:?}"
    );
    place(&mut bot, 15.5, 40.0);
    let _ = until_cast(&mut bot, ranged::SHOOT_GUN, 20);
}

/// Another mob hitting the bot ends the pull: the bot defends itself.
#[test]
fn an_add_on_the_bot_ends_the_pull() {
    let mut bot = gunner(40.0);
    command(&mut bot, BotCommand::Pull(None));
    let _ = step(&mut bot);
    bot.interface.with_state(|s| {
        let mut add = alive(20, at(1.0, 0.0));
        add.current_target = SELF;
        add.in_combat = true;
        s.units.insert(ADD, add);
        s.unit_distance.insert(ADD, 1.0);
        s.attackers = vec![ADD];
    });
    bot.attackers = vec![ADD];
    let _ = step(&mut bot);
    assert!(bot.blackboard.pull.is_none());
}

/// A pull that never fires — the mob never turns on the bot — is given up once it has gone 10 s
/// without the mob coming, and the bot does not then walk in and body-pull it.
#[test]
fn a_pull_that_cannot_fire_is_given_up_without_a_body_pull() {
    let mut bot = gunner(40.0);
    command(&mut bot, BotCommand::Pull(None));
    let _ = step(&mut bot);
    place(&mut bot, 15.5, 40.0);
    bot.interface.with_state(|s| s.can_cast_default = false);
    for _ in 0..5 {
        let _ = step(&mut bot);
    }
    assert!(bot.blackboard.pull.is_some(), "still trying inside 10 s");
    bot.interface.tick(9_000);
    let _ = step(&mut bot);
    assert!(
        bot.blackboard.pull.is_some(),
        "still trying just short of 10 s"
    );
    bot.interface.tick(1_000);
    for i in 0..5 {
        let events = step(&mut bot);
        assert!(!attacked(&events), "tick {i}: body-pulled after giving up");
    }
    assert!(bot.blackboard.pull.is_none(), "given up");
    assert_eq!(bot.settings.focus_target, None, "the order is dropped");
}

/// However the pull goes, it lasts at most 15 s from its last landed pull action: a mob that is on
/// the bot but never arrives (rooted out at range) does not hold the bot forever.
#[test]
fn a_pull_lasts_at_most_fifteen_seconds() {
    let mut bot = gunner(40.0);
    command(&mut bot, BotCommand::Pull(None));
    shot_and_coming(&mut bot, 15.5, 40.0);
    bot.interface.tick(14_000);
    let _ = step(&mut bot);
    assert!(bot.blackboard.pull.is_some(), "inside 15 s, still holding");
    bot.interface.tick(1_000);
    let _ = step(&mut bot);
    assert!(bot.blackboard.pull.is_none(), "15 s: over");
}

/// A return position beyond the react distance is given up: the bot pulls from where it is and
/// tells its master (upstream's line).
#[test]
fn a_return_position_too_far_away_is_replaced_by_here() {
    let mut bot = gunner(40.0);
    command(&mut bot, BotCommand::PullBack(None));
    shot_and_coming(&mut bot, 15.5, 40.0);
    // Somehow 200 y from where the pull started.
    place(&mut bot, 200.0, 225.0);
    let events = step(&mut bot);
    assert!(events.contains(&MockEvent::Whisper {
        target: MASTER,
        msg: "The pull position is too far to return. I am going to pull where I am now".to_owned(),
    }));
    assert!(
        !events.iter().any(|e| matches!(e,
            MockEvent::MoveTo { x, .. } if x.abs() < 0.1)),
        "did not head for the old spot"
    );
    let pull = bot.blackboard.pull.expect("still pulling");
    assert_eq!(pull.position, Some((200.0, 0.0, 0.0)));
}

/// The pet is passive for the pull and gets its stance back — and the mob — at the end. A second
/// pull order mid-pull does not save the passive stance as the one to restore (the upstream bug).
#[test]
fn the_pet_waits_out_the_pull_and_gets_its_stance_back() {
    let mut bot = gunner(40.0);
    bot.interface.with_state(|s| {
        s.has_pet = true;
        s.pet_react = PetReactState::Defensive;
    });
    command(&mut bot, BotCommand::Pull(None));
    let events = step(&mut bot);
    assert!(events.contains(&MockEvent::SetPetReact(PetReactState::Passive)));
    // Re-ordered mid-pull: the pet is passive now, which must not become the stance to restore.
    command(&mut bot, BotCommand::Pull(None));
    let _ = step(&mut bot);
    shot_and_coming(&mut bot, 15.5, 40.0);
    place(&mut bot, 15.5, 18.0);
    let events = step(&mut bot);
    assert!(bot.blackboard.pull.is_none());
    assert!(
        events.contains(&MockEvent::SetPetReact(PetReactState::Defensive)),
        "{events:?}"
    );
    assert!(events.contains(&MockEvent::PetAttack(MOB)));
}

/// The dungeon coordinator's paced pull is the same pull.
#[test]
fn a_coordinator_pull_order_is_a_ranged_pull() {
    let mut bot = gunner(40.0);
    bot.events
        .lock()
        .push_back(BotEvent::PullOrder { target: MOB });
    let events = step(&mut bot);
    assert!(!attacked(&events));
    assert!(bot.blackboard.pull.is_some());
    place(&mut bot, 15.5, 40.0);
    let _ = until_cast(&mut bot, ranged::SHOOT_GUN, 20);
}

/// The live stall: a protection warrior with no ranged weapon was given the coordinator's paced
/// pull, refused it ("Can't perform pull action"), and the coordinator asked again for good. It now
/// body-pulls: it opens on the mob and makes it its focus, with no ranged pull record.
#[test]
fn a_coordinator_pull_order_without_a_ranged_weapon_is_a_body_pull() {
    let mut bot = puller(PlayerClass::Warrior, PlayerSpec::WarriorProtection, 20.0);
    bot.events
        .lock()
        .push_back(BotEvent::PullOrder { target: MOB });
    let events = step(&mut bot);
    assert!(attacked(&events), "{events:?}");
    assert!(bot.blackboard.pull.is_none(), "no ranged pull to make");
    assert_eq!(bot.settings.focus_target, Some(MOB));
}

/// A tank that has a ranged pull never body-pulls the coordinator's order.
#[test]
fn a_coordinator_pull_order_with_a_gun_is_not_a_body_pull() {
    let mut bot = gunner(20.0);
    bot.events
        .lock()
        .push_back(BotEvent::PullOrder { target: MOB });
    let events = step(&mut bot);
    assert!(!attacked(&events));
    assert!(bot.blackboard.pull.is_some());
}

/// `pull back` and `pullback` parse to the returning pull; plain `pull` does not.
#[test]
fn pull_back_parses() {
    use crate::commands::parser::parse;
    assert_eq!(parse("pull back"), Some(BotCommand::PullBack(None)));
    assert_eq!(parse("pullback"), Some(BotCommand::PullBack(None)));
    assert_eq!(parse("pull"), Some(BotCommand::Pull(None)));
}
