//! Multi-tick tests for the bot side of a bot-led dungeon run (design §16 D27) through the REAL
//! per-bot [`tick`]: the leading tank walks the coordinator's spot over its master's follow, a dead
//! bot releases or waits as ordered, a ghost runs back to its body inside, and the tank set (D9)
//! follows the bot's own upgrades.

use std::sync::Arc;

use playerbot_world::{BotPosition, MockEvent, MockRandomMgrWorld};

use super::movement_tests::{Move, at, bot, grouped_with_master, run};
use super::tick;
use crate::bot::coordination::{CoordinatorOrders, DeathOrder, LeadOrder, LeadWait};
use crate::bot::events::{BotEvent, GearSet};
use crate::bot::state::{BotState, PlayerClass, PlayerSpec};

/// A protection warrior in its human master's party, the master 30 yards off.
fn tank() -> Box<BotState<playerbot_world::MockWorld>> {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorProtection);
    grouped_with_master(&mut bot, at(-30.0, 0.0), 30.0);
    bot
}

fn orders(lead: Option<LeadOrder>, death: Option<DeathOrder>) -> BotEvent {
    BotEvent::OrdersAssigned {
        orders: CoordinatorOrders {
            directed: true,
            hold_pulls: false,
            lead,
            death,
            ..CoordinatorOrders::default()
        },
    }
}

/// D27: the leading tank walks to the next pull spot, away from its master, tick after tick —
/// the coordinator's lead outranks the follow — and holds it once there.
#[test]
fn the_leading_tank_walks_its_spot_over_the_follow() {
    let mut bot = tank();
    let order = LeadOrder {
        at: (20.0, 0.0, 0.0),
        pack: 1,
        waiting: LeadWait::Walking,
    };
    bot.events.lock().push_back(orders(Some(order), None));
    let applied = run(&mut bot, 10, |_, _| {});
    assert!(
        applied.iter().flatten().all(|m| *m == Move::Point),
        "only the walk to the spot, never the follow: {applied:?}"
    );
    assert!(applied.contains(&Some(Move::Point)));

    // On the spot it holds there, master or no master.
    bot.interface
        .with_state(|s| s.world_snap.self_.pos = at(20.0, 0.0));
    let applied = run(&mut bot, 10, |_, _| {});
    assert!(
        applied
            .iter()
            .flatten()
            .all(|m| !matches!(m, Move::Follow(..))),
        "holding the spot: {applied:?}"
    );
}

/// D28: the coordinator's `UseObject` has the leader use the route step's object.
#[test]
fn the_leader_uses_the_route_object_it_is_told_to() {
    const DOOR: u64 = 0xF110_0000_0036_0006;
    let mut bot = tank();
    bot.interface.clear_events();
    bot.events
        .lock()
        .push_back(BotEvent::UseObject { go: DOOR });
    tick(&mut bot, 100, false);
    assert!(
        bot.interface
            .events()
            .contains(&MockEvent::UseGameObject(DOOR))
    );
}

/// A dead bot in a human's party (it never releases on its own: it waits for its master).
fn dead_member() -> Box<BotState<playerbot_world::MockWorld>> {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(5.0, 0.0), 5.0);
    bot.interface.with_state(|s| {
        s.world_snap.self_.is_alive = false;
        s.world_snap.self_.health = 0;
    });
    bot
}

fn released(events: &[MockEvent]) -> bool {
    events.contains(&MockEvent::ReleaseSpirit)
}

/// D27: told to release, a dead bot releases; told to wait for a rez, it does not — and nor does
/// it without an order (the mastered bot's own wait).
#[test]
fn a_dead_bot_releases_only_when_told() {
    let mut waiting = dead_member();
    waiting
        .events
        .lock()
        .push_back(orders(None, Some(DeathOrder::WaitForRez)));
    let mut seen = Vec::new();
    for _ in 0..5 {
        waiting.interface.clear_events();
        tick(&mut waiting, 100, false);
        seen.extend(waiting.interface.events());
    }
    assert!(!released(&seen), "waiting for the rez");

    let mut told = dead_member();
    told.events
        .lock()
        .push_back(orders(None, Some(DeathOrder::Release)));
    told.interface.clear_events();
    tick(&mut told, 100, false);
    assert!(released(&told.interface.events()));
}

/// D27: a ghost released out of the Deadmines stands at the graveyard on the continent; it
/// travels back to its body inside instead of waiting there for a rez that cannot reach it.
#[test]
fn a_ghost_runs_back_into_the_instance() {
    let mut bot = dead_member();
    let body = BotPosition {
        x: -16.0,
        y: -383.0,
        z: 61.0,
        o: 0.0,
        map_id: 36,
    };
    bot.interface.with_state(|s| {
        s.world_snap.self_.is_ghost = true;
        s.corpse_location = Some(body);
    });
    let mut seen = Vec::new();
    for _ in 0..3 {
        bot.interface.clear_events();
        tick(&mut bot, 100, false);
        seen.extend(bot.interface.events());
    }
    assert!(
        seen.contains(&MockEvent::SetTravelTarget {
            map: 36,
            x: -16.0,
            y: -383.0,
            z: 61.0,
        }),
        "{seen:?}"
    );
}

const GUID: u32 = 5_150;
const HELM: u32 = 8_001;
const SWORD: u32 = 8_015;
const SHIELD: u32 = 8_016;
const BETTER_SWORD: u32 = 8_115;
const STAFF: u32 = 8_200;

fn outfits() -> String {
    crate::random_mgr::host::kv_get_str(GUID, "outfit list")
}

/// A tank wearing `worn` (`(slot, item)`), carrying `bags` (`(item, the slot it goes in)`), whose
/// tank set is `HELM`, `SWORD`, `SHIELD`.
fn kitted(worn: &[(u8, u32)], bags: &[(u32, u8)]) -> Box<BotState<playerbot_world::MockWorld>> {
    crate::random_mgr::host::install(Arc::new(MockRandomMgrWorld::new()));
    let mut bot = tank();
    bot.interface.with_state(|s| {
        s.bot_guid_low = GUID;
        s.equipped_item_in_slot = worn.iter().copied().collect();
        s.equippable = bags.iter().copied().collect();
    });
    crate::random_mgr::host::kv_set_str(GUID, "outfit list", "tank=8001,8015,8016");
    bot
}

fn said_swap(events: &[MockEvent]) -> bool {
    events
        .iter()
        .any(|e| matches!(e, MockEvent::Say { msg, .. } if msg == "Swapping to my tank set."))
}

/// D9: engaging, a tank whose shield and sword were swapped for a staff puts its tank set back on
/// and says so; a tank already in it changes nothing and says nothing.
#[test]
fn the_tank_set_goes_back_on_and_only_a_real_swap_is_said() {
    let mut displaced = kitted(&[(0, HELM), (15, STAFF)], &[(SWORD, 15), (SHIELD, 16)]);
    displaced.interface.clear_events();
    displaced
        .events
        .lock()
        .push_back(BotEvent::GearSetSwap { set: GearSet::Tank });
    tick(&mut displaced, 100, false);
    let events = displaced.interface.events();
    assert!(events.contains(&MockEvent::EquipItem(SWORD)));
    assert!(events.contains(&MockEvent::EquipItem(SHIELD)));
    assert!(said_swap(&events));

    let mut dressed = kitted(&[(0, HELM), (15, SWORD), (16, SHIELD)], &[]);
    dressed.interface.clear_events();
    dressed
        .events
        .lock()
        .push_back(BotEvent::GearSetSwap { set: GearSet::Tank });
    tick(&mut dressed, 100, false);
    assert!(!said_swap(&dressed.interface.events()), "nothing changed");
}

/// D9: the bot's own upgrade pass equips a better sword; the tank set follows it on the next tick,
/// so the next engage keeps the upgrade rather than putting the old sword back on.
#[test]
fn the_tank_set_follows_the_bots_own_upgrades() {
    let mut bot = kitted(&[(0, HELM), (15, SWORD), (16, SHIELD)], &[]);
    bot.events.lock().push_back(BotEvent::ItemReceived {
        item: playerbot_world::ItemId(0),
    });
    tick(&mut bot, 100, false);
    // The upgrade pass's equip lands between ticks.
    bot.interface.with_state(|s| {
        s.equipped_item_in_slot.insert(15, BETTER_SWORD);
        s.equippable.insert(SWORD, 15);
    });
    tick(&mut bot, 100, false);
    assert_eq!(outfits(), "tank=8001,8115,8016");

    bot.interface.clear_events();
    bot.events
        .lock()
        .push_back(BotEvent::GearSetSwap { set: GearSet::Tank });
    tick(&mut bot, 100, false);
    assert!(
        !bot.interface
            .events()
            .contains(&MockEvent::EquipItem(SWORD)),
        "the old sword stays in the bag"
    );
}

/// The refresh is a tank's: a bot with no tank set stored never gets one from an upgrade.
#[test]
fn an_upgrade_never_creates_a_tank_set() {
    let mut bot = kitted(&[(0, HELM)], &[]);
    crate::random_mgr::host::kv_set_str(GUID, "outfit list", "");
    bot.events.lock().push_back(BotEvent::ItemReceived {
        item: playerbot_world::ItemId(0),
    });
    tick(&mut bot, 100, false);
    tick(&mut bot, 100, false);
    assert_eq!(outfits(), "");
}
