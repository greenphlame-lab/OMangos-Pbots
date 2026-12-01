//! Multi-tick self-defence tests for a wild solo bot, through the REAL per-bot [`tick`] against a
//! [`MockWorld`]: a bot jumped on its way somewhere stops and fights, and a caster fighting back
//! keeps the mob that is hitting it as its target.
//!
//! The live captures these pin (watch4): a level-9 priest attacked on its way to a quest spot kept
//! walking its 230-yard leg for twenty seconds while it "fought" — every cast cut short — and lost
//! half its health; and a priest fighting a Defias Rogue Wizard read `tgt=0 "In combat, choosing a
//! target"` the whole fight, because a caster's engage never selected its mob.

use playerbot_world::{MockEvent, MockUnit, MockWorld, MoveGoal, UnitHandle, World};

use super::movement_tests::{STEP_MS, at};
use super::tick;
use crate::bot::init::create_bot;
use crate::bot::state::{BotState, PlayerClass, PlayerSpec};
use crate::data::spells::vanilla::priest;
use crate::engine::blackboard::{Key, Value};

const SELF: UnitHandle = 1;
const MOB: UnitHandle = 900;

fn unit(level: u8, health: u32, mana: u32) -> MockUnit {
    MockUnit {
        health,
        max_health: health,
        mana,
        max_mana: mana,
        level,
        is_alive: true,
        ..MockUnit::default()
    }
}

/// A level-9 shadow priest alone in the wild at `(0, 0)`, rested, out of combat, with nothing near.
fn lone_priest() -> Box<BotState<MockWorld>> {
    let mut world = MockWorld::default();
    world.with_state(|s| {
        let mut me = unit(12, 207, 400);
        me.pos = at(0.0, 0.0);
        s.world_snap.self_ = me;
        s.world_snap.server_time_ms = 10_000;
        s.world_snap.durability_pct = 100;
        s.empty_bag_slots = 16;
        s.has_los_default = true;
        s.can_cast_default = true;
        s.default_unit_distance = 200.0;
    });
    let mut bot = create_bot(SELF, world, PlayerClass::Priest, PlayerSpec::PriestHoly);
    bot.purpose = crate::bot::purpose::Purpose::QuestHub;
    bot.purpose_since_ms = 10_000;
    bot
}

/// A level-9 mob at `dist` yards, fighting the bot.
fn attacker_at(bot: &mut BotState<MockWorld>, dist: f32) {
    bot.interface.with_state(|s| {
        let mut mob = unit(9, 300, 0);
        mob.pos = at(dist, 0.0);
        mob.in_combat = true;
        mob.current_target = SELF;
        s.units.insert(MOB, mob);
        s.unit_distance.insert(MOB, dist);
        s.nearby_hostile = vec![MOB];
        s.attackable.insert(MOB);
        s.attackers = vec![MOB];
        s.world_snap.self_.in_combat = true;
    });
}

fn step(bot: &mut BotState<MockWorld>) -> Vec<MockEvent> {
    bot.interface.tick(STEP_MS);
    bot.interface.clear_events();
    tick(bot, STEP_MS, false);
    bot.interface.events()
}

/// Whether the arbiter has the bot walking toward `(x, _)` (a point move or an avoiding one).
fn walking_to(bot: &mut BotState<MockWorld>, x: f32) -> bool {
    bot.interface
        .movement_arbiter()
        .and_then(|a| a.committed())
        .is_some_and(|c| match c.goal {
            MoveGoal::MoveTo { x: gx, .. } | MoveGoal::MoveAvoiding { x: gx, .. } => {
                (gx - x).abs() < 1.0
            }
            _ => false,
        })
}

/// Jumped on a travel leg, the bot stops walking it at once and fights back; the leg does not
/// resume while the mob is on it.
#[test]
fn a_bot_jumped_on_its_way_stops_and_fights() {
    let mut bot = lone_priest();
    bot.blackboard
        .set(Key::TravelDest, Value::Vec3(300.0, 0.0, 0.0));
    let mut set_off = false;
    for _ in 0..30 {
        let _ = step(&mut bot);
        if walking_to(&mut bot, 300.0) {
            set_off = true;
            break;
        }
    }
    assert!(set_off, "the bot sets off on its leg");

    attacker_at(&mut bot, 20.0);
    // The attacker list refreshes on its own cadence (`attacker_refresh_ms`): the fight starts
    // within that.
    let mut stopped = false;
    let mut fighting_since = None;
    let mut re_issued = false;
    for i in 0..40 {
        let events = step(&mut bot);
        if bot.active_fsm == crate::engine::macro_fsm::ActiveFsm::Combat && fighting_since.is_none()
        {
            fighting_since = Some(i);
        }
        stopped |= events.iter().any(|e| matches!(e, MockEvent::StopMoving));
        let Some(since) = fighting_since else {
            continue;
        };
        re_issued |= events
            .iter()
            .any(|e| matches!(e, MockEvent::MoveTo { x, .. } if (*x - 300.0).abs() < 1.0));
        assert!(
            !walking_to(&mut bot, 300.0),
            "tick {i} ({} into the fight): still walking the leg while being hit: {events:?}",
            i - since
        );
    }
    assert!(fighting_since.is_some(), "the bot took up the fight");
    assert!(stopped, "the bot stopped walking when it was attacked");
    assert!(!re_issued, "the leg is not re-issued mid-fight");
}

/// A caster hit by a mob makes that mob its target — selected, as a player's target frame shows it
/// — and keeps it selected, casting at it, for the whole fight.
#[test]
fn a_caster_being_hit_targets_its_attacker() {
    let mut world = MockWorld::default();
    world.with_state(|s| {
        let mut me = unit(12, 207, 400);
        me.pos = at(0.0, 0.0);
        me.in_combat = true;
        s.world_snap.self_ = me;
        s.world_snap.server_time_ms = 10_000;
        s.world_snap.durability_pct = 100;
        s.empty_bag_slots = 16;
        s.has_los_default = true;
        s.can_cast_default = true;
        // Not learned by level 12, or on cooldown (the mock applies no auras and no cooldowns, so
        // Inner Focus, Fade and the shield a mob on it calls for would otherwise be re-cast forever
        // ahead of the rotation).
        s.uncastable = [
            priest::FADE,
            priest::POWER_WORD_SHIELD,
            priest::INNER_FOCUS,
            priest::FLASH_HEAL,
            priest::GREATER_HEAL,
            priest::HEAL,
            priest::HOLY_FIRE,
        ]
        .iter()
        .map(|s| s.raw())
        .collect();
        let mut mob = unit(11, 400, 0);
        mob.pos = at(20.0, 0.0);
        mob.in_combat = true;
        mob.current_target = SELF;
        s.units.insert(MOB, mob);
        s.unit_distance.insert(MOB, 20.0);
        s.default_unit_distance = 200.0;
        s.nearby_hostile = vec![MOB];
        s.attackable.insert(MOB);
        s.attackers = vec![MOB];
    });
    let mut bot = create_bot(SELF, world, PlayerClass::Priest, PlayerSpec::PriestHoly);
    bot.purpose = crate::bot::purpose::Purpose::QuestHub;
    bot.purpose_since_ms = 10_000;
    let mut cast_at_mob = 0;
    let mut selected = false;
    for i in 0..80 {
        let events = step(&mut bot);
        selected |= events
            .iter()
            .any(|e| matches!(e, MockEvent::SelectTarget(t) if *t == MOB));
        cast_at_mob += events
            .iter()
            .filter(|e| matches!(e, MockEvent::CastSpell { target, .. } if *target == MOB))
            .count();
        if i >= 2 {
            assert_eq!(
                bot.interface.unit_current_target(SELF),
                MOB,
                "tick {i}: the bot's target is the mob hitting it"
            );
        }
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, MockEvent::Attack(t) if *t == MOB)),
            "tick {i}: a caster never swings into melee at 20 yards"
        );
    }
    assert!(selected, "the attacker was selected");
    assert!(cast_at_mob > 0, "the caster fought back");
}
