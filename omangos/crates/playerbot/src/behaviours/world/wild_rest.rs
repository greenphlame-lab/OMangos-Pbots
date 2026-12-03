//! A wild solo bot that is too hurt (or, for a mana user, too drained) to start a fight sits down
//! where it is and recovers to its pull threshold (`[playerbots.wild].min_pull_health_pct` /
//! `min_pull_mana_pct`, [`crate::world::wild::ready_to_pull`]) before its purpose walks it anywhere
//! (design D23, safe fights).
//!
//! `rest` (700) eats and drinks first when the bot carries food or water, and a healer heals itself
//! out of combat at `heal_party_out_of_combat` (800); this is what is left for a bot with neither:
//! sit and let natural regeneration work. Without it the purpose behaviours below (`modes`, 500)
//! walked the bot on at whatever health it had — the live capture: a priest revived at the spirit
//! healer with 36 of 153 health walked straight out into an aggressive Mine Spider and died again.
//!
//! The sit reuses the town loiter's `sitting` flag, so `stand_up_after_loiter` stands the bot up the
//! moment anything else moves it or a fight starts; the hold is stamped as a recovery
//! (`Key::RecoverActiveMs`), so the idle clock and the anti-deadlock watchdog read it as purposeful.
//!
//! A bot carrying Resurrection Sickness rests here too until the aura is gone — unless its purpose is
//! `Town` (`bot::purpose` sends a bot old enough for town there to wait it out), when the town
//! behaviours walk it in instead. Sick, it is a fraction of itself: the live capture is a level-15
//! paladin at 141 of 461 health dying to a level-5 wolf the moment it walked back out.
//!
//! A grouped bot, or one with a master, keeps the ordinary rules (it rests with its group). Upstream
//! has no rest-without-food for a random bot (`UseFoodStrategy` only eats and drinks); this is the
//! D23 safe-fight rule's resting half, the counterpart of the pull gate in `world::wild`.

use crate::behaviours::free_time::rpg_town::SIT;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{Key, Value};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// How long one tick of resting keeps the sit "loiter" alive: a little more than a skipped (LOD)
/// tick, so the bot stays seated while it rests and stands within a couple of seconds once it stops.
const SIT_HOLD_MS: u64 = 2_500;

/// How far (yards) from where it stands a hurt bot looks for a spot out of every mob's reach to
/// rest in.
const REST_CLEAR_RADIUS: f32 = 40.0;

/// The `wild_rest` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "wild_rest",
        // Below eating/drinking (`rest`, 700), above the purpose dispatch (`modes`, 500).
        placements: &[(Tree::World, 690)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "wild_rest",
                handler: tick_wild_rest,
                display_text: Some("resting before the next fight"),
            }))
            .when(Bt::InInstance.not())
        },
    }
}

/// One tick: `Running` (seated, recovering) while a wild solo bot is below its pull threshold,
/// `Failure` (transparent) otherwise.
pub(crate) fn tick_wild_rest<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    // A fight in progress is the Combat tree's. The server's combat flag alone is not one: it
    // outlives the last attacker (a pack mate still running in, a mob that evaded), and a hurt bot
    // that skips its rest for it walks on into the next fight — the live capture: a level-14 warlock
    // left a fight at 104 of 238 health, walked on to its quest spot, and died there at 5 health.
    if !crate::engine::bt::wild_solo(ctx)
        || !ctx.self_is_alive()
        || !ctx.attackers.is_empty()
        || ctx.self_on_taxi()
        || crate::engine::bt::is_gather_or_cast_busy(ctx)
    {
        return BtResult::Failure;
    }
    let uses_mana = ctx.self_power_type() == 0 && ctx.self_max_mana() > 0;
    let hp = ctx.self_hp_pct();
    let mana = ctx.self_mana_pct();
    let sick = crate::world::wild::is_resurrection_sick(&*ctx.interface, ctx.bot_handle);
    if !sick && crate::world::wild::ready_to_pull(hp, mana, uses_mana) {
        return BtResult::Failure;
    }
    // Resurrection Sickness: head to the nearest friendly inn (`Purpose::Town` → `TravelPurpose::INN`),
    // then sit quietly right there until the debuff expires. Only yield to travel while NOT yet
    // standing at an innkeeper; once at an inn, hold seated here instead of wandering off on town chores.
    let at_inn = sick
        && !ctx
            .interface
            .get_nearby_npcs(25.0, crate::npc_flags::INNKEEPER)
            .is_empty();
    if sick
        && !at_inn
        && ctx.blackboard.get_u32(Key::BotPurpose)
            == Some(crate::bot::purpose::Purpose::Town.as_u32())
        && crate::world::wild::ready_to_pull(hp, mana, uses_mana)
    {
        return BtResult::Failure;
    }
    let now = ctx.server_time_ms;
    ctx.blackboard.set(Key::RecoverActiveMs, Value::U64(now));
    // Not inside a mob's aggro ring: a bot that sits down where its last fight ended, next to that
    // mob's pack mates, is pulled again before it has recovered (the Defias Bandits of Elwynn come
    // in threes). Step out of reach first, then sit.
    let me = ctx.self_pos();
    if let Some((reason, spot)) = crate::world::wild::step_clear_of_aggro(
        &*ctx.interface,
        ctx.nearby,
        me,
        me,
        REST_CLEAR_RADIUS,
        &[],
    ) {
        ctx.blackboard.town.sitting = false;
        ctx.blackboard.town.loiter_until_ms = 0;
        let _ = ctx
            .interface
            .move_to_avoiding_mobs(spot.x, spot.y, spot.z, 0);
        let away = reason.phrase(&*ctx.interface);
        ctx.why(format_args!("stepping {away} to rest"));
        return BtResult::Running;
    }
    if !ctx.blackboard.town.sitting {
        ctx.interface.stop_moving();
        ctx.blackboard.town.sitting = ctx.interface.set_stand_state(SIT);
    }
    ctx.blackboard.town.loiter_until_ms = now + SIT_HOLD_MS;
    if sick {
        ctx.why("sitting out resurrection sickness");
    } else {
        ctx.why(format_args!(
            "resting before the next fight (hp {:.0}%, mana {:.0}%)",
            hp * 100.0,
            mana * 100.0
        ));
    }
    BtResult::Running
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockEvent, MockWorld};

    /// The live death: revived at the spirit healer with 36/153 health, the bot walked straight
    /// back out. It now rests first.
    fn revived_low() -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = true;
        owned.snap.self_.health = 36;
        owned.snap.self_.max_health = 153;
        owned.snap.self_.power_type = 0;
        owned.snap.self_.max_mana = 300;
        owned.snap.self_.mana = 300;
        owned
    }

    /// A hurt bot standing on a lake bed does not sit down to rest there — it would drown, out of
    /// every mob's reach and never in combat (the live deaths at Crystal Lake). It walks out of the
    /// water first.
    #[test]
    fn a_hurt_wild_bot_under_water_walks_out_before_it_rests() {
        let mut owned = revived_low();
        owned.interface.with_state(|s| s.under_water = true);
        assert_eq!(tick_wild_rest(&mut owned.ctx()), BtResult::Running);
        assert!(
            !owned.blackboard.town.sitting,
            "it does not sit in the lake"
        );
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::MoveTo { .. })),
            "it walks out of the water: {:?}",
            owned.interface.events()
        );
    }

    #[test]
    fn a_hurt_wild_bot_sits_down_and_rests() {
        let mut owned = revived_low();
        assert_eq!(tick_wild_rest(&mut owned.ctx()), BtResult::Running);
        assert!(owned.blackboard.town.sitting);
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::StopMoving)),
            "it stops where it is"
        );
    }

    #[test]
    fn a_rested_wild_bot_gets_on_with_its_day() {
        let mut owned = revived_low();
        owned.snap.self_.health = 100;
        assert_eq!(tick_wild_rest(&mut owned.ctx()), BtResult::Failure);
    }

    #[test]
    fn a_drained_caster_rests_for_its_mana() {
        let mut owned = revived_low();
        owned.snap.self_.health = 153;
        owned.snap.self_.mana = 30;
        assert_eq!(tick_wild_rest(&mut owned.ctx()), BtResult::Running);
    }

    #[test]
    fn a_grouped_bot_does_not_take_the_wild_rest() {
        let mut owned = revived_low();
        owned.snap.group_size = 2;
        assert_eq!(tick_wild_rest(&mut owned.ctx()), BtResult::Failure);
    }

    /// Multi-tick, through the real per-bot tick: a bot revived low with a travel leg waiting does
    /// not walk it until it has rested to its pull threshold — then it sets off.
    #[test]
    fn a_revived_bot_rests_to_its_pull_threshold_before_it_walks_on() {
        use crate::bot::state::{PlayerClass, PlayerSpec};
        use playerbot_world::{BotPosition, MockUnit, MockWorld};
        let mut world = MockWorld::default();
        world.with_state(|s| {
            s.world_snap.self_ = MockUnit {
                is_alive: true,
                level: 12,
                health: 36,
                max_health: 153,
                power_type: 1,
                pos: BotPosition::default(),
                ..MockUnit::default()
            };
            s.world_snap.server_time_ms = 10_000;
            s.world_snap.durability_pct = 100;
            s.empty_bag_slots = 16;
            s.has_los_default = true;
        });
        let mut bot =
            crate::bot::init::create_bot(1, world, PlayerClass::Warrior, PlayerSpec::WarriorArms);
        bot.purpose = crate::bot::purpose::Purpose::QuestHub;
        bot.purpose_since_ms = 10_000;
        bot.blackboard
            .set(Key::TravelDest, Value::Vec3(300.0, 0.0, 0.0));
        let walks = |events: &[MockEvent]| {
            events.iter().any(|e| {
                matches!(
                    e,
                    MockEvent::MoveTo { .. }
                        | MockEvent::Follow { .. }
                        | MockEvent::SetTravelTarget { .. }
                )
            })
        };
        let mut sat = false;
        for _ in 0..50 {
            bot.interface.tick(100);
            bot.interface.clear_events();
            crate::bot::tick::tick(&mut bot, 100, false);
            let events = bot.interface.events();
            sat |= events
                .iter()
                .any(|e| matches!(e, MockEvent::StandState(SIT)));
            assert!(!walks(&events), "a hurt bot walked on: {events:?}");
        }
        assert!(sat, "it sat down to rest");

        // Regenerated past the pull threshold: it gets up and goes.
        bot.interface
            .with_state(|s| s.world_snap.self_.health = 140);
        let mut walked = false;
        for _ in 0..50 {
            bot.interface.tick(100);
            bot.interface.clear_events();
            crate::bot::tick::tick(&mut bot, 100, false);
            walked |= walks(&bot.interface.events());
        }
        assert!(walked, "a rested bot walks its leg");
    }

    /// Multi-tick, through the real per-bot tick, on a server clock past the world-buff check's 30 s
    /// throttle (a live clock always is): a hurt wild bot with a quest-spot leg waiting sits and
    /// rests; the world-buff check above the rest does not walk it to that leg. The live deaths: a
    /// level-13 priest at 141 of 252 health, "via `TravelToBlackboard`: travelling to (-9221, -671)"
    /// under `world_buffs`, walked into the next mob; a level-14 priest left three Riverpaw fights at
    /// about half health the same way and died.
    #[test]
    fn the_world_buff_check_does_not_walk_a_hurt_wild_bot_to_its_travel_leg() {
        use crate::bot::state::{PlayerClass, PlayerSpec};
        use playerbot_world::{BotPosition, MockUnit, MockWorld};
        let mut world = MockWorld::default();
        world.with_state(|s| {
            s.world_snap.self_ = MockUnit {
                is_alive: true,
                level: 13,
                health: 141,
                max_health: 252,
                power_type: 1,
                pos: BotPosition::default(),
                ..MockUnit::default()
            };
            s.world_snap.server_time_ms = 3_600_000;
            s.world_snap.durability_pct = 100;
            s.empty_bag_slots = 16;
            s.has_los_default = true;
        });
        let mut bot =
            crate::bot::init::create_bot(1, world, PlayerClass::Warrior, PlayerSpec::WarriorArms);
        bot.purpose = crate::bot::purpose::Purpose::QuestHub;
        bot.purpose_since_ms = 3_600_000;
        bot.blackboard
            .set(Key::TravelDest, Value::Vec3(300.0, 0.0, 0.0));
        let mut sat = false;
        for i in 0..50 {
            bot.interface.tick(100);
            bot.interface.clear_events();
            crate::bot::tick::tick(&mut bot, 100, false);
            let events = bot.interface.events();
            sat |= events
                .iter()
                .any(|e| matches!(e, MockEvent::StandState(SIT)));
            assert!(
                !events.iter().any(|e| matches!(
                    e,
                    MockEvent::MoveTo { .. }
                        | MockEvent::Follow { .. }
                        | MockEvent::SetTravelTarget { .. }
                )),
                "tick {i}: a hurt bot walked on: {events:?}"
            );
        }
        assert!(sat, "it sat down to rest");
    }

    /// Multi-tick, through the real per-bot tick: a level-11 bot (too young for town) carrying
    /// Resurrection Sickness at full health sits it out — it pulls nothing, not even a safe mob at
    /// its feet — and once the aura is gone it gets up and goes on. The live death: a level-15
    /// paladin fought at 141 of 461 health and lost to a level-5 wolf.
    #[test]
    fn a_resurrection_sick_bot_pulls_nothing_until_the_sickness_is_gone() {
        use crate::bot::state::{PlayerClass, PlayerSpec};
        use playerbot_world::{BotPosition, MockUnit, MockWorld};
        const MOB: playerbot_world::UnitHandle = 400;
        let mut world = MockWorld::default();
        world.with_state(|s| {
            s.world_snap.self_ = MockUnit {
                is_alive: true,
                level: 11,
                health: 200,
                max_health: 200,
                power_type: 1,
                pos: BotPosition::default(),
                ..MockUnit::default()
            };
            s.world_snap.server_time_ms = 10_000;
            s.world_snap.durability_pct = 100;
            s.empty_bag_slots = 16;
            s.has_los_default = true;
            s.global_auras
                .insert(crate::world::wild::RESURRECTION_SICKNESS.raw());
            // A lone level-10 mob ten yards off: a safe pull, were the bot fit.
            s.units.insert(
                MOB,
                MockUnit {
                    is_alive: true,
                    level: 10,
                    health: 100,
                    max_health: 100,
                    pos: BotPosition {
                        x: 10.0,
                        ..BotPosition::default()
                    },
                    ..MockUnit::default()
                },
            );
            s.unit_distance.insert(MOB, 10.0);
            s.default_unit_distance = 200.0;
            s.nearby_hostile = vec![MOB];
            s.attackable.insert(MOB);
        });
        let mut bot =
            crate::bot::init::create_bot(1, world, PlayerClass::Warrior, PlayerSpec::WarriorArms);
        bot.purpose = crate::bot::purpose::Purpose::QuestHub;
        bot.purpose_since_ms = 10_000;
        bot.blackboard
            .set(Key::TravelDest, Value::Vec3(300.0, 0.0, 0.0));
        let pulls = |events: &[MockEvent]| {
            events.iter().any(
                |e| matches!(e, MockEvent::Attack(t) | MockEvent::SelectTarget(t) if *t == MOB),
            )
        };
        let mut sat = false;
        for i in 0..60 {
            bot.interface.tick(100);
            bot.interface.clear_events();
            crate::bot::tick::tick(&mut bot, 100, false);
            let events = bot.interface.events();
            sat |= events
                .iter()
                .any(|e| matches!(e, MockEvent::StandState(SIT)));
            assert!(!pulls(&events), "tick {i}: a sick bot pulled: {events:?}");
        }
        assert!(sat, "it sat the sickness out");

        // The sickness wears off: it gets up and goes about its day — walks on, or takes the safe
        // pull standing ten yards off.
        bot.interface.with_state(|s| s.global_auras.clear());
        let mut active = false;
        for _ in 0..60 {
            bot.interface.tick(100);
            bot.interface.clear_events();
            crate::bot::tick::tick(&mut bot, 100, false);
            let events = bot.interface.events();
            active |= pulls(&events)
                || events.iter().any(|e| {
                    matches!(
                        e,
                        MockEvent::MoveTo { .. } | MockEvent::SetTravelTarget { .. }
                    )
                });
        }
        assert!(active, "a well bot walks on or pulls");
    }

    #[test]
    fn a_bot_in_a_fight_does_not_sit_down() {
        let mut owned = revived_low();
        owned.snap.self_.in_combat = true;
        owned.attackers = vec![400];
        assert_eq!(tick_wild_rest(&mut owned.ctx()), BtResult::Failure);
    }

    /// The live death: a warlock left a fight at 104 of 238 health with the server's combat flag
    /// still up and nothing attacking it, skipped its rest, walked on and died. The lingering flag
    /// does not stand in the way of resting.
    #[test]
    fn a_lingering_combat_flag_with_no_attacker_does_not_skip_the_rest() {
        let mut owned = revived_low();
        owned.snap.self_.in_combat = true;
        assert_eq!(tick_wild_rest(&mut owned.ctx()), BtResult::Running);
        assert!(owned.blackboard.town.sitting);
    }

    /// A hurt bot standing inside a mob's aggro ring steps out of it before it sits: the next Defias
    /// Bandit of the pack was standing 10 yards off.
    #[test]
    fn a_hurt_bot_steps_out_of_a_mobs_reach_before_it_sits() {
        const BANDIT: playerbot_world::UnitHandle = 401;
        let mut owned = revived_low();
        owned.interface = MockWorld::builder()
            .unit(
                BANDIT,
                playerbot_world::MockUnit {
                    is_alive: true,
                    level: 10,
                    pos: playerbot_world::BotPosition {
                        x: 10.0,
                        ..playerbot_world::BotPosition::default()
                    },
                    ..playerbot_world::MockUnit::default()
                },
            )
            .aggro_reach(BANDIT, 18.0)
            .build();
        owned.nearby = vec![BANDIT];
        assert_eq!(tick_wild_rest(&mut owned.ctx()), BtResult::Running);
        assert!(!owned.blackboard.town.sitting, "it does not sit in reach");
        let step = owned.interface.events().iter().find_map(|e| match e {
            MockEvent::MoveTo { x, y, .. } => Some((*x, *y)),
            _ => None,
        });
        let (x, y) = step.expect("it walks somewhere");
        assert!(
            (x - 10.0).hypot(y) > 18.0 + crate::world::wild::AGGRO_MARGIN,
            "out of the bandit's reach: ({x}, {y})"
        );

        // Out of reach: now it sits.
        owned.snap.self_.pos = playerbot_world::BotPosition {
            x,
            y,
            ..playerbot_world::BotPosition::default()
        };
        owned
            .interface
            .with_state(|s| s.world_snap.self_.pos = owned.snap.self_.pos);
        assert_eq!(tick_wild_rest(&mut owned.ctx()), BtResult::Running);
        assert!(owned.blackboard.town.sitting, "clear of the ring, it sits");
    }
}
