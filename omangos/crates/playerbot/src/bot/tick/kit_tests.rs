//! Multi-tick tests for the `ResetStrategies` port: the default strategy kit follows the bot's group
//! context through the real per-bot [`tick`](super::tick) — rebuilt on a group roster change and on a
//! master change — and the player's own strategy edits survive the rebuild.

use playerbot_world::{MockEvent, UnitHandle};

use super::movement_tests::{MASTER, SELF, alive, at, bot, grouped_with_master, run};
use crate::bot::events::BotEvent;
use crate::bot::settings::{BotStateKind, KitContext, StrategyFlags};
use crate::bot::state::{PlayerClass, PlayerSpec};

/// Another bot in a bot-only party.
const BUDDY: UnitHandle = 2;

/// A human joining a bot's party (no leader change on the bot's side — the roster changed) swaps
/// the random-bot kit for the design-strict human-group kit; leaving it gives the kit back.
#[test]
fn joining_and_leaving_a_human_group_rebuilds_the_kit() {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    let _ = run(&mut bot, 2, |_, _| {});
    assert_eq!(bot.settings.kit, KitContext::Ungrouped);
    assert!(
        bot.settings
            .strategies
            .has(BotStateKind::NonCombat, StrategyFlags::TRAVEL)
    );

    grouped_with_master(&mut bot, at(3.0, 0.0), 3.0);
    let _ = run(&mut bot, 2, |_, _| {});

    assert_eq!(bot.settings.kit, KitContext::HumanGroup);
    let nc = bot.settings.strategies.get(BotStateKind::NonCombat);
    let co = bot.settings.strategies.get(BotStateKind::Combat);
    assert!(
        !nc.contains(StrategyFlags::TRAVEL),
        "a human's bot keeps no TRAVEL"
    );
    assert!(co.contains(StrategyFlags::FLEE), "panic flee stays");

    bot.interface.set_group(&[]);
    bot.interface
        .with_state(|s| s.group_has_real_player = false);
    bot.set_master(None);
    let _ = run(&mut bot, 2, |_, _| {});

    assert_eq!(bot.settings.kit, KitContext::Ungrouped);
    assert!(
        bot.settings
            .strategies
            .has(BotStateKind::NonCombat, StrategyFlags::TRAVEL)
    );
}

/// A leader hand-off inside an unchanged bot-only roster arrives only as `MasterChanged`: the
/// follower promoted to leader gets the leader kit.
#[test]
fn a_master_change_rebuilds_the_kit() {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    bot.interface.set_group(&[BUDDY]);
    bot.interface.with_state(|s| {
        s.units.insert(BUDDY, alive(20, at(3.0, 0.0)));
    });
    bot.set_master(Some(BUDDY));
    let _ = run(&mut bot, 2, |_, _| {});
    assert_eq!(bot.settings.kit, KitContext::BotMaster);

    bot.interface.with_state(|s| s.world_snap.is_leader = true);
    bot.set_master(Some(SELF));
    bot.events
        .lock()
        .push_back(BotEvent::MasterChanged { master: Some(SELF) });
    let _ = run(&mut bot, 1, |_, _| {});

    assert_eq!(bot.settings.kit, KitContext::Leader);
}

/// The player's own `co` / `nc` edits are re-applied on top of the rebuilt kit (upstream reloads
/// them from the bot's strategy store): an added flag stays added, a removed kit flag stays removed.
#[test]
fn the_players_strategy_edits_survive_the_rebuild() {
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    let _ = run(&mut bot, 1, |_, _| {});
    bot.settings
        .strategies
        .get_mut(BotStateKind::Combat)
        .insert(StrategyFlags::THREAT);
    bot.settings
        .strategies
        .get_mut(BotStateKind::NonCombat)
        .remove(StrategyFlags::AVOID_MOBS);

    grouped_with_master(&mut bot, at(3.0, 0.0), 3.0);
    let _ = run(&mut bot, 1, |_, _| {});

    assert_eq!(bot.settings.kit, KitContext::HumanGroup);
    assert!(
        bot.settings
            .strategies
            .has(BotStateKind::Combat, StrategyFlags::THREAT)
    );
    assert!(
        !bot.settings
            .strategies
            .has(BotStateKind::NonCombat, StrategyFlags::AVOID_MOBS)
    );
    assert!(
        !bot.settings
            .strategies
            .has(BotStateKind::NonCombat, StrategyFlags::TRAVEL)
    );
}

/// A human's bot that cannot follow (its master is somewhere the travel executor cannot route)
/// waits — it does not fall through to grinding the mob next to it.
#[test]
fn a_human_groups_bot_that_cannot_follow_does_not_go_grinding() {
    const MOB: UnitHandle = 800;
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    grouped_with_master(&mut bot, at(3.0, 0.0), 3.0);
    bot.interface.with_state(|s| {
        s.master_location = Some((1, at(100.0, 100.0)));
        s.travel_route_exists = false;
        s.units.insert(MOB, alive(20, at(10.0, 0.0)));
        s.unit_distance.insert(MOB, 10.0);
        s.nearby_friendly = vec![MOB];
        s.nearby_hostile = vec![MOB];
        s.attackable.insert(MOB);
    });

    let mut engaged = false;
    for _ in 0..30 {
        let _ = run(&mut bot, 1, |_, _| {});
        engaged |= bot
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::Attack(MOB) | MockEvent::SelectTarget(MOB)));
    }

    assert!(!engaged, "a human's bot must not grind on its own");
    assert_eq!(bot.master_guid, Some(MASTER));
}

/// A bot that just crossed into a dungeon with its master arrives before the dungeon map's group
/// roster does. While the host marks the roster pending, "no group context yet" is not "solo": the
/// bot keeps its group and its human-group kit instead of reverting to the random-bot kit.
#[test]
fn an_arriving_bot_keeps_its_group_until_the_roster_lands() {
    let mut bot = bot(PlayerClass::Priest, PlayerSpec::PriestHoly);
    grouped_with_master(&mut bot, at(3.0, 0.0), 3.0);
    let _ = run(&mut bot, 2, |_, _| {});
    assert_eq!(bot.settings.kit, KitContext::HumanGroup);

    // The hand-off into the instance: the new map has no roster for the bot yet.
    bot.reset_after_map_change();
    bot.roster_pending = true;
    bot.interface.set_group(&[]);
    bot.interface.with_state(|s| {
        s.group_has_real_player = false;
        s.world_snap.instance_id = 7;
    });
    let _ = run(&mut bot, 5, |_, _| {});

    assert!(
        bot.group_state.is_some(),
        "the group is kept while the roster is pending"
    );
    assert_eq!(bot.settings.kit, KitContext::HumanGroup);
}

/// What the bot whispered during the last `run` tick.
fn whispers(bot: &crate::bot::state::BotState<playerbot_world::MockWorld>) -> Vec<(u64, String)> {
    bot.interface
        .events()
        .iter()
        .filter_map(|e| match e {
            MockEvent::Whisper { target, msg } => Some((*target, msg.clone())),
            _ => None,
        })
        .collect()
}

/// A core travel notice reaches the master once: a refusal is always said, a "Wait for me" only at
/// high narration verbosity, and an already-handled notice is never repeated.
#[test]
fn core_travel_notices_are_whispered_once_and_narration_waits_for_high_verbosity() {
    use crate::bot::settings::NarrationVerbosity;
    use playerbot_world::{BotNotice, BotNoticeKind};
    let notice = |seq: u64, kind: BotNoticeKind, text: &str| BotNotice {
        seq,
        kind,
        to: MASTER,
        text: text.to_owned(),
    };
    let mut bot = bot(PlayerClass::Warrior, PlayerSpec::WarriorArms);
    bot.interface.with_state(|s| {
        s.notices
            .push(notice(10, BotNoticeKind::WaitForMe, "Wait for me"));
        s.notices.push(notice(
            11,
            BotNoticeKind::Refused,
            "I can't enter: I need a raid group.",
        ));
    });
    let _ = run(&mut bot, 1, |_, _| {});
    assert_eq!(
        whispers(&bot),
        vec![(MASTER, "I can't enter: I need a raid group.".to_owned())],
        "normal verbosity: the refusal, not the narration"
    );
    let _ = run(&mut bot, 1, |_, _| {});
    assert!(whispers(&bot).is_empty(), "nothing is said twice");

    bot.settings.narration_verbosity = NarrationVerbosity::High;
    bot.interface.with_state(|s| {
        s.notices
            .push(notice(12, BotNoticeKind::WaitForMe, "Wait for me"));
    });
    let _ = run(&mut bot, 1, |_, _| {});
    assert_eq!(whispers(&bot), vec![(MASTER, "Wait for me".to_owned())]);
}
