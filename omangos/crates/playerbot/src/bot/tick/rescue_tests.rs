//! The death-loop rescue (`death_loop_rescue`).

use super::{death_loop_rescue, outlevelled_move, too_high_rescue};
use crate::bot::state::{BotState, BotTrees, PlayerClass, PlayerSpec};
use crate::engine::bt::Bt;
use playerbot_world::{BotRole, BotTravelDest, MockEvent, MockUnit, MockWorld, MockWorldBuilder};

fn trees() -> BotTrees<MockWorld> {
    BotTrees {
        combat: Bt::Noop,
        world: Bt::Noop,
        dead: Bt::Noop,
        maintenance: Bt::Noop,
    }
}

fn dest(x: f32) -> BotTravelDest {
    BotTravelDest {
        entry: 0,
        quest_id: 0,
        purpose: crate::travel::destination::TravelPurpose::GRIND.bits(),
        map_id: 0,
        x,
        y: 0.0,
        z: 0.0,
        required_skill: 0,
    }
}

fn bot(level: u8) -> BotState<MockWorld> {
    bot_in(level, false)
}

fn bot_in(level: u8, in_combat: bool) -> BotState<MockWorld> {
    let world = MockWorldBuilder::default()
        .self_snap(MockUnit {
            is_alive: true,
            level,
            in_combat,
            ..MockUnit::default()
        })
        .build();
    let mut bot = BotState::new(
        1,
        world,
        PlayerClass::Warrior,
        PlayerSpec::WarriorArms,
        BotRole::DPS,
        trees(),
    );
    bot.interface.with_state(|s| {
        s.world_snap.is_overworld = true;
        s.is_random_bot = true;
        s.travel_dests = vec![dest(100.0), dest(2_000.0)];
    });
    bot
}

fn teleports(bot: &BotState<MockWorld>) -> Vec<(f32, f32)> {
    bot.interface
        .events()
        .into_iter()
        .filter_map(|e| match e {
            MockEvent::Teleport { x, y, .. } => Some((x, y)),
            _ => None,
        })
        .collect()
}

/// Brohvynlu (level 25, Arathi Highlands) died 52 times in 20 minutes: the spirit healer put him
/// back beside the mobs that killed him. Five deaths in an hour move a free bot to an easier area
/// away from the spot, and the count starts over.
#[test]
fn five_deaths_in_an_hour_move_the_bot_away_to_an_easier_area() {
    let mut bot = bot(25);
    for t in 0..4 {
        bot.recovery.note_death(t * 1_000);
    }
    death_loop_rescue(&mut bot);
    assert!(teleports(&bot).is_empty(), "four deaths: no rescue yet");

    bot.recovery.note_death(5_000);
    death_loop_rescue(&mut bot);
    assert_eq!(
        teleports(&bot),
        vec![(2_000.0, 0.0)],
        "to the easier area away from the death spot, not the one next to it"
    );
    assert_eq!(bot.recovery.deaths_last_hour(), 0, "the count starts over");
    death_loop_rescue(&mut bot);
    assert_eq!(teleports(&bot).len(), 1, "one rescue per five deaths");
}

/// A bot playing with its human, in a battleground or an instance, or too young, is never moved.
/// Wobblyhammer died 374 times in the Wetlands in four hours and was never rescued: each time it
/// revived, the mobs that killed it attacked again at once, so it was never alive and out of
/// combat. A looping bot is moved while it fights.
#[test]
fn a_looping_bot_is_rescued_even_in_combat() {
    let mut bot = bot_in(27, true);
    for t in 0..5 {
        bot.recovery.note_death(t * 1_000);
    }
    death_loop_rescue(&mut bot);
    assert_eq!(teleports(&bot), vec![(2_000.0, 0.0)]);
}

#[test]
fn no_rescue_for_a_young_bot_or_one_in_an_instance() {
    let mut young = bot(5);
    for t in 0..5 {
        young.recovery.note_death(t * 1_000);
    }
    death_loop_rescue(&mut young);
    assert!(teleports(&young).is_empty());

    let mut inside = bot(25);
    inside
        .interface
        .with_state(|s| s.world_snap.is_overworld = false);
    for t in 0..5 {
        inside.recovery.note_death(t * 1_000);
    }
    death_loop_rescue(&mut inside);
    assert!(teleports(&inside).is_empty());
}

/// Rescued with broken gear and money for repairs, the bot lands at its nearest repairer, not in
/// a grind area it would walk back out of, past the mobs that killed it, to have the gear mended.
#[test]
fn a_bot_with_broken_gear_is_rescued_to_the_nearest_repairer() {
    let mut bot = bot(25);
    bot.interface.with_state(|s| {
        s.lowest_item_durability_pct = Some(0);
        s.money = 10_000;
        s.travel_dests = vec![dest(2_000.0), dest(300.0), dest(900.0)];
    });
    for t in 0..5 {
        bot.recovery.note_death(t * 1_000);
    }
    death_loop_rescue(&mut bot);
    assert_eq!(teleports(&bot), vec![(300.0, 0.0)], "the nearest repairer");

    let mut broke = self::bot(25);
    broke.interface.with_state(|s| {
        s.lowest_item_durability_pct = Some(0);
        s.money = 0;
    });
    for t in 0..5 {
        broke.recovery.note_death(t * 1_000);
    }
    death_loop_rescue(&mut broke);
    assert_eq!(
        teleports(&broke),
        vec![(2_000.0, 0.0)],
        "no money for repairs: the easier area"
    );
}

/// Full bags are the other pressing town need: the rescue lands the bot at the nearest vendor.
#[test]
fn a_bot_with_full_bags_is_rescued_to_the_nearest_vendor() {
    let mut bot = bot(25);
    bot.interface.with_state(|s| {
        s.world_snap.bag_space_pct = 95;
        s.has_sellable_items = true;
        s.travel_dests = vec![dest(2_000.0), dest(300.0)];
    });
    for t in 0..5 {
        bot.recovery.note_death(t * 1_000);
    }
    death_loop_rescue(&mut bot);
    assert_eq!(teleports(&bot), vec![(300.0, 0.0)]);
}

/// Prefer a rescue destination at least 1,500 yd away (genuinely different zone/subzone) over a
/// closer 700 yd spot in the same lethal zone, preventing 2-spot ping-pong loops.
#[test]
fn death_loop_rescue_prefers_far_zone_over_nearby_spot() {
    let mut bot = bot(33);
    bot.interface.with_state(|s| {
        s.travel_dests = vec![dest(700.0), dest(2_200.0)];
    });
    for t in 0..5 {
        bot.recovery.note_death(t * 1_000);
    }
    death_loop_rescue(&mut bot);
    assert_eq!(
        teleports(&bot),
        vec![(2_200.0, 0.0)],
        "must prefer >= 1,500 yd zone shift over a 700 yd spot in the same zone"
    );
}

/// A random bot standing (or lying dead) in an area more than four levels above it is revived if
/// need be and moved to an easier area; one in an area it can handle, or a bot that is not a random
/// bot, is left where it is. upstream: greenbots `SilvermoonMgr.cpp` ("far too dangerous").
#[test]
fn a_bot_in_an_area_far_above_it_is_moved() {
    let mut fits = bot(20);
    fits.interface.with_state(|s| {
        s.is_random_bot = true;
        s.area_level = 24;
    });
    too_high_rescue(&mut fits);
    assert!(teleports(&fits).is_empty(), "four levels up is fine");

    let mut own = bot(20);
    own.interface.with_state(|s| {
        s.is_random_bot = false;
        s.area_level = 30;
    });
    too_high_rescue(&mut own);
    assert!(teleports(&own).is_empty(), "not a random bot");

    let mut dead = bot(20);
    dead.interface.with_state(|s| {
        s.is_random_bot = true;
        s.area_level = 30;
        s.world_snap.self_.is_alive = false;
    });
    too_high_rescue(&mut dead);
    assert_eq!(teleports(&dead), vec![(2_000.0, 0.0)]);
    assert!(dead.interface.events().contains(&MockEvent::ResurrectFull));
    too_high_rescue(&mut dead);
    assert_eq!(
        teleports(&dead).len(),
        1,
        "looked at once every three minutes"
    );
}

/// A random bot well above its area, with no mobs worth XP around, is moved to an area fitted to
/// its level: first looked at one interval after login, then every interval.
#[test]
fn a_bot_that_outlevelled_its_area_is_moved() {
    let hour = 60 * 60 * 1_000;
    let mut fits = bot(35);
    fits.interface.with_state(|s| {
        s.is_random_bot = true;
        s.area_level = 30;
    });
    fits.server_time_ms = 1_000;
    outlevelled_move(&mut fits);
    fits.server_time_ms += hour;
    outlevelled_move(&mut fits);
    assert!(teleports(&fits).is_empty(), "five levels over is fine");

    let mut over = bot(40);
    over.interface.with_state(|s| {
        s.is_random_bot = true;
        s.area_level = 30;
    });
    over.server_time_ms = 1_000;
    outlevelled_move(&mut over);
    assert!(teleports(&over).is_empty(), "not on the first look");
    over.server_time_ms += hour;
    outlevelled_move(&mut over);
    assert_eq!(teleports(&over), vec![(2_000.0, 0.0)]);
    over.server_time_ms += 1_000;
    outlevelled_move(&mut over);
    assert_eq!(teleports(&over).len(), 1, "then not again for a while");

    let mut own = bot(40);
    own.interface.with_state(|s| {
        s.is_random_bot = false;
        s.area_level = 30;
    });
    own.server_time_ms = 1_000;
    outlevelled_move(&mut own);
    own.server_time_ms += hour;
    outlevelled_move(&mut own);
    assert!(teleports(&own).is_empty(), "not a random bot");
}

/// A rescued bot is nearly always broke with its gear at zero durability, so the rescue mends it
/// for free; a bot that is not rescued keeps its gear as it is.
#[test]
fn the_death_loop_rescue_repairs_the_bots_gear_for_free() {
    let repairs = |bot: &BotState<MockWorld>| {
        bot.interface
            .events()
            .into_iter()
            .filter(|e| matches!(e, MockEvent::RepairAllFree))
            .count()
    };
    let mut bot = bot(25);
    for t in 0..4 {
        bot.recovery.note_death(t * 1_000);
    }
    death_loop_rescue(&mut bot);
    assert_eq!(repairs(&bot), 0, "four deaths: no rescue, no free repair");
    bot.recovery.note_death(4_000);
    death_loop_rescue(&mut bot);
    assert_eq!(teleports(&bot).len(), 1);
    assert_eq!(repairs(&bot), 1, "the rescue mends the gear once");
}

/// A player's own character in auto mode, or a bot that is not a random bot, is never rescued:
/// no teleport and no free repair, however often it dies.
#[test]
fn an_owned_character_or_a_non_random_bot_gets_no_rescue_and_no_free_repair() {
    for owned in [true, false] {
        let mut bot = bot(25);
        bot.interface.with_state(|s| {
            if owned {
                s.self_is_owned_character = true;
            } else {
                s.is_random_bot = false;
            }
        });
        for t in 0..6 {
            bot.recovery.note_death(t * 1_000);
        }
        death_loop_rescue(&mut bot);
        assert!(teleports(&bot).is_empty(), "owned={owned}: no rescue");
        assert!(
            !bot.interface
                .events()
                .into_iter()
                .any(|e| matches!(e, MockEvent::RepairAllFree)),
            "owned={owned}: no free repair"
        );
    }
}
