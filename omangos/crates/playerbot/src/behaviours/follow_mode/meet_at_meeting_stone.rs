//! Meet the group at the dungeon's meeting stone (design D26): a bot grouped with a human for a
//! dungeon — queued for it at the stones, or asked for it by name (`need healer for Deadmines`) —
//! travels to that dungeon's meeting stone instead of following, and waits there. Once the group
//! has had `[playerbots.get_a_group] summon_after_secs` to gather, the bot at the stone summons the
//! members still missing, one at a time, with the stone: it selects the member and uses the stone
//! (an untriggered cast whose portal reads the summonee off the user's selection), keeps them
//! selected until the portal opens, and a second member at the stone clicks the portal
//! (`maintenance::help_summoning_ritual`). A refused summon is retried, then — when a warlock bot
//! with a Soul Shard and two helpers is there — replaced by Ritual of Summoning, else given up with
//! a line to the group. A bot that cannot reach the stone on its own says so and waits to be
//! summoned (following its master meanwhile). Once everyone is there the group holds the stone, so a
//! member who walks off is summoned back; when a human has gone into the dungeon (or the gathering
//! is given up) it is over and the bot follows its master again.
//!
//! upstream has no meet-up: its bots `SummonAction`-teleport to a master standing at a stone
//! (classic/src/modules/PlayerBots/playerbot/strategy/actions/UseMeetingStoneAction.cpp). The
//! stone's own use is classic/src/game/Entities/GameObject.cpp `GameObject::Use`
//! (`GAMEOBJECT_TYPE_MEETINGSTONE`).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::lfg::{
    MEETING_STONE_PORTAL, MeetUp, RITUAL_OF_SUMMONING, RITUAL_PORTAL, SOUL_SHARD,
    SUMMON_MAX_REFUSALS, SummonAttempt, stone_for,
};
use playerbot_world::{ItemId, MeetingStone, SpellId, UnitHandle, World};

/// Within this many yards of the stone the bot stands at it (the travel leg ends a few yards
/// short; a summon steps up into the stone's reach itself).
const AT_STONE_YARDS: f32 = 8.0;
/// Within this many yards of the stone a member counts as gathered.
const GATHERED_YARDS: f32 = 20.0;
/// How near a summoning portal must be to be the bot's own.
const PORTAL_SEEN_YARDS: f32 = 10.0;
/// How long a fresh meet-up waits for the group it was started for to reach the bot.
const GROUP_FORMS_MS: u64 = 30_000;
/// A gathering nobody finishes ends after this long.
const MEET_UP_GIVE_UP_MS: u64 = 30 * 60_000;
/// No portal this long after using the stone: the summon was refused.
const SUMMON_REFUSED_AFTER_MS: u64 = 2_500;
/// A portal nobody helps with is given up after this long.
const PORTAL_TIMEOUT_MS: u64 = 60_000;
/// The continents (Eastern Kingdoms, Kalimdor): every other map is an instance.
const CONTINENTS: [u32; 2] = [0, 1];
/// `CLASS_WARLOCK`.
const CLASS_WARLOCK: u8 = 9;

/// The `meet_at_meeting_stone` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "meet_at_meeting_stone",
        placements: &[(Tree::FollowMode, 350)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "meet_the_group_at_the_meeting_stone",
                handler: meet_up,
                display_text: None,
            }))
        },
    }
}

/// `Success` unless the bot is meeting its group at a stone — the gate that keeps a far-away
/// master's follow (`world::follow_out_of_free_move_range`) from overriding the meet-up. It starts
/// a meet-up the queue owes the bot itself: the far-away follow runs first, so a meet-up started
/// only by the meet-up node would never start while the human is far away.
pub(crate) fn not_meeting<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if begin(ctx).is_some() {
        ctx.fail_why("meeting the group at the meeting stone")
    } else {
        BtResult::Success
    }
}

/// Keep, start or end the meet-up for this tick; `Some((members, humans))` while there is one.
///
/// It starts when the core's queue grouped the bot with a human for the dungeon it queued for, or
/// — the bot already in the human's group — when a human of the group waits in the queue for one
/// (the queue fills the group around them, so the whole group meets at that stone).
fn begin<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> Option<(Vec<UnitHandle>, Vec<UnitHandle>)> {
    let now = ctx.server_time_ms;
    if !crate::config::get().get_a_group.meet_up {
        return None;
    }
    let members: Vec<UnitHandle> = ctx.interface.bot_group_members().as_slice().to_vec();
    let humans: Vec<UnitHandle> = members
        .iter()
        .copied()
        .filter(|&m| !ctx.interface.unit_is_bot(m))
        .collect();
    if ctx.interface.bot_in_instance() {
        ctx.blackboard.group_finder.meet_up = None;
        return None;
    }
    if humans.is_empty() {
        let finder = &mut ctx.blackboard.group_finder;
        // A meet-up starts when the bot accepts the human's invite, a tick or two before the
        // group reaches it: only a gathering that has had time to form ends for want of a human.
        // One that has formed ends the moment its human is gone — else it outlived its group and
        // walked the bot off from the next one (live R11: a healer kept the last group's
        // Deadmines meet-up into a fresh group at the instance door and walked into its Defias).
        let forming = finder
            .meet_up
            .as_ref()
            .is_some_and(|m| !m.formed && now.saturating_sub(m.since_ms) < GROUP_FORMS_MS);
        if !forming && finder.meet_up.take().is_some() {
            tracing::debug!(
                bot = ctx.bot_handle,
                "meet-up: ended, no human in the group"
            );
        }
        return forming.then_some((members, humans));
    }
    if ctx.blackboard.group_finder.meet_up.is_none() {
        if let Some((area_id, _)) = ctx.blackboard.group_finder.queued.take() {
            ctx.blackboard.group_finder.meet_up = Some(MeetUp::new(area_id, now));
            tracing::debug!(
                bot = ctx.bot_handle,
                area_id,
                "meet-up: started from the queue"
            );
        } else {
            let board = ctx.interface.lfg_board();
            let waiting = humans.iter().find_map(|&h| {
                board
                    .queued
                    .get(&shared::ObjectGuid::from_raw(h).counter())
                    .map(|q| q.area_id)
            });
            if let Some(area_id) = waiting {
                ctx.blackboard.group_finder.meet_up = Some(MeetUp::new(area_id, now));
                tracing::trace!(
                    bot = ctx.bot_handle,
                    area_id,
                    "meet-up: started, a human of the group waits in the queue"
                );
            }
        }
    }
    let meet = ctx.blackboard.group_finder.meet_up.as_mut()?;
    meet.formed = true;
    Some((members, humans))
}

/// Ground distance from `(map, x, y)` to the stone, `f32::INFINITY` off its map.
fn stone_distance(stone: &MeetingStone, map: u32, x: f32, y: f32) -> f32 {
    if map == stone.map_id {
        (x - stone.x).hypot(y - stone.y)
    } else {
        f32::INFINITY
    }
}

/// The meet-up: start it, travel to the stone, wait there, summon the missing, end it.
fn meet_up<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let now = ctx.server_time_ms;
    let Some((members, humans)) = begin(ctx) else {
        return BtResult::Failure;
    };
    if humans.is_empty() {
        // Still forming: wait for the group to reach the bot.
        return BtResult::Failure;
    }
    let Some(mut meet) = ctx.blackboard.group_finder.meet_up.take() else {
        return BtResult::Failure;
    };
    if now.saturating_sub(meet.since_ms) > MEET_UP_GIVE_UP_MS {
        return ctx.fail_why("gave up gathering at the meeting stone");
    }
    let stones = ctx.interface.meeting_stones();
    let Some(stone) = stone_for(&stones, meet.area_id) else {
        return BtResult::Failure;
    };
    // A human has gone in — onto an instance map (neither the stone's map nor a continent): the
    // gathering is over, follow them. (The stone's own `areaID` is the dungeon's subzone on the
    // continent, e.g. Westfall's "The Deadmines" on map 0, so it does not name the dungeon's map.)
    //
    // A human off this map is read through the master's true location: `unit_position` of an
    // off-map unit falls back to the bot's own spot (and map), so a human who had gone in read as
    // still on the stone's continent, the meet-up never ended and the bots stood "bound for the
    // stone" while the human waited inside (live R11 dl6).
    let gone_in = |map: u32| map != stone.map_id && !CONTINENTS.contains(&map);
    let master_in = ctx
        .interface
        .master_location()
        .is_some_and(|(map, _)| gone_in(map));
    if master_in
        || humans
            .iter()
            .any(|&h| gone_in(ctx.interface.unit_position(h).map_id))
    {
        return ctx.fail_why(format_args!("the group went into {}", stone.name));
    }
    let result = gather(ctx, &mut meet, stone, &members, now);
    if result != BtResult::Failure || meet.unreachable {
        ctx.blackboard.group_finder.meet_up = Some(meet);
    } else {
        tracing::debug!(
            bot = ctx.bot_handle,
            area_id = meet.area_id,
            "meet-up: over"
        );
    }
    result
}

/// Travel to the stone, or — standing at it — wait and summon.
fn gather<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    meet: &mut MeetUp,
    stone: &MeetingStone,
    members: &[UnitHandle],
    now: u64,
) -> BtResult {
    let here = ctx.interface.unit_position(ctx.bot_handle);
    if stone_distance(stone, here.map_id, here.x, here.y) > AT_STONE_YARDS {
        if ctx.interface.travel_route_exists(stone.map_id) {
            ctx.interface
                .set_travel_target(stone.map_id, stone.x, stone.y, stone.z);
            ctx.why(format_args!("going to the {} meeting stone", stone.name));
            return BtResult::Running;
        }
        meet.unreachable = true;
        if !meet.told_unreachable {
            meet.told_unreachable = true;
            let line = format!(
                "I can't get to {} on my own - summon me from the meeting stone.",
                stone.name
            );
            let _ = ctx.interface.group_say(&line, false);
        }
        return ctx.fail_why(format_args!(
            "no route to the {} stone; waiting to be summoned",
            stone.name
        ));
    }
    meet.unreachable = false;
    if ctx.interface.travel_target_active() {
        ctx.interface.clear_travel_target();
    }
    let present = |ctx: &TickContext<'_, W>, m: UnitHandle| {
        let at = ctx.interface.unit_position(m);
        stone_distance(stone, at.map_id, at.x, at.y) <= GATHERED_YARDS
    };
    let gathered: Vec<UnitHandle> = members
        .iter()
        .copied()
        .filter(|&m| present(ctx, m))
        .collect();
    let missing: Vec<UnitHandle> = members
        .iter()
        .copied()
        .filter(|&m| !present(ctx, m))
        .collect();
    if missing.is_empty() {
        // Everyone is here: the group holds the stone until a human goes in (or the gathering is
        // given up), so a member who walks off is summoned back. Ending the gathering here sent the
        // bots after the human the moment they walked away (live meeting-stone-fill: the queue
        // group gathered, the human walked 80 yards off, and both bots followed at 2 y).
        ctx.why(format_args!(
            "the group is gathered at the {} stone",
            stone.name
        ));
        return BtResult::Success;
    }
    let summon_after_ms =
        u64::from(crate::config::get().get_a_group.summon_after_secs).saturating_mul(1000);
    if now.saturating_sub(meet.since_ms) < summon_after_ms {
        ctx.why(format_args!(
            "waiting at the {} stone for the group",
            stone.name
        ));
        return BtResult::Success;
    }
    // One summoner: the lowest-guid bot at the stone. A summon needs a second member there to
    // click the portal.
    let summoner = gathered
        .iter()
        .copied()
        .filter(|&m| ctx.interface.unit_is_bot(m))
        .chain(std::iter::once(ctx.bot_handle))
        .min()
        .unwrap_or(ctx.bot_handle);
    if summoner != ctx.bot_handle {
        ctx.why("waiting at the stone; another bot summons");
        return BtResult::Success;
    }
    if gathered.is_empty() {
        ctx.why("at the stone; a summon needs a second member here");
        return BtResult::Success;
    }
    summon(ctx, meet, stone, &gathered, &missing, now)
}

/// Drive one summon at a time: start it, hold the summonee selected until the portal opens, and
/// read the outcome off the portal.
fn summon<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    meet: &mut MeetUp,
    stone: &MeetingStone,
    gathered: &[UnitHandle],
    missing: &[UnitHandle],
    now: u64,
) -> BtResult {
    if let Some(attempt) = meet.summon {
        return follow_attempt(ctx, meet, attempt, stone, gathered, now);
    }
    start_next(ctx, meet, stone, gathered, missing, now)
}

/// The summon in flight: hold the summonee selected until the portal opens, then read the
/// outcome off the portal — retrying a refusal, falling back to a warlock's ritual, or giving up.
fn follow_attempt<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    meet: &mut MeetUp,
    mut attempt: SummonAttempt,
    stone: &MeetingStone,
    gathered: &[UnitHandle],
    now: u64,
) -> BtResult {
    {
        let portal_up = [MEETING_STONE_PORTAL, RITUAL_PORTAL]
            .into_iter()
            .any(|entry| {
                !ctx.interface
                    .gameobject_hazards_by_entry(entry, PORTAL_SEEN_YARDS)
                    .is_empty()
            });
        let name = ctx.interface.unit_name(attempt.summonee);
        if portal_up {
            attempt.casting_seen = true;
            if now.saturating_sub(attempt.used_at_ms) > PORTAL_TIMEOUT_MS {
                meet.summoned.push(attempt.summonee);
                meet.summon = None;
                ctx.why(format_args!("nobody helped the summon of {name}"));
                return BtResult::Success;
            }
            meet.summon = Some(attempt);
            ctx.why(format_args!(
                "summoning {name}: waiting for a helper at the portal"
            ));
            return BtResult::Running;
        }
        if attempt.casting_seen {
            meet.summoned.push(attempt.summonee);
            meet.summon = None;
            ctx.why(format_args!("summoned {name}"));
            return BtResult::Success;
        }
        // The summonee is read off the selection when the portal opens: keep them selected.
        let _ = ctx.interface.select_target(attempt.summonee);
        let casting = ctx
            .interface
            .unit_is_casting_spell(ctx.bot_handle, SpellId(RITUAL_OF_SUMMONING));
        if casting || now.saturating_sub(attempt.used_at_ms) < SUMMON_REFUSED_AFTER_MS {
            meet.summon = Some(attempt);
            return BtResult::Running;
        }
        // No portal: the stone (or the ritual) refused.
        attempt.refusals += 1;
        if attempt.refusals < SUMMON_MAX_REFUSALS
            && ctx.interface.meeting_stone_summon(attempt.summonee)
        {
            attempt.used_at_ms = now;
            meet.summon = Some(attempt);
            ctx.why(format_args!("summon of {name} refused; trying again"));
            return BtResult::Running;
        }
        meet.summon = None;
        if try_ritual(ctx, attempt.summonee, gathered) {
            meet.summon = Some(SummonAttempt {
                summonee: attempt.summonee,
                used_at_ms: now,
                casting_seen: false,
                refusals: SUMMON_MAX_REFUSALS,
            });
            ctx.why(format_args!(
                "the stone won't summon {name}; Ritual of Summoning"
            ));
            return BtResult::Running;
        }
        meet.summoned.push(attempt.summonee);
        let line = format!(
            "I couldn't summon {name} - come to the {} meeting stone.",
            stone.name
        );
        let _ = ctx.interface.group_say(&line, false);
        ctx.why(format_args!("gave up summoning {name}"));
        BtResult::Success
    }
}

/// Start the next member's summon: humans first.
fn start_next<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    meet: &mut MeetUp,
    stone: &MeetingStone,
    gathered: &[UnitHandle],
    missing: &[UnitHandle],
    now: u64,
) -> BtResult {
    let mut candidates: Vec<UnitHandle> = missing
        .iter()
        .copied()
        .filter(|m| !meet.summoned.contains(m) && ctx.interface.unit_is_alive(*m))
        .collect();
    candidates.sort_by_key(|&m| (ctx.interface.unit_is_bot(m), m));
    let Some(&next) = candidates.first() else {
        ctx.why("at the stone; nobody left to summon");
        return BtResult::Success;
    };
    if !ctx.interface.meeting_stone_summon(next) {
        // Not quite in the stone's reach: step up to it.
        let _ = ctx.interface.move_to(stone.x, stone.y, stone.z);
        return BtResult::Running;
    }
    meet.summon = Some(SummonAttempt {
        summonee: next,
        used_at_ms: now,
        casting_seen: false,
        refusals: 0,
    });
    let name = ctx.interface.unit_name(next);
    if !ctx.interface.unit_is_bot(next) {
        let line = format!("Summoning you to {} - accept the summon.", stone.name);
        let _ = ctx.interface.whisper(next, &line);
    }
    // With only humans here to help, tell them to click.
    if gathered.iter().all(|&m| !ctx.interface.unit_is_bot(m)) {
        let line = format!("Click the summoning portal at the stone to help bring {name}.");
        let _ = ctx.interface.group_say(&line, false);
    }
    ctx.why(format_args!(
        "summoning {name} with the {} stone",
        stone.name
    ));
    BtResult::Running
}

/// A warlock with a Soul Shard and two helpers at the stone opens Ritual of Summoning on
/// `summonee` when the stone will not. Whether it started.
fn try_ritual<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    summonee: UnitHandle,
    gathered: &[UnitHandle],
) -> bool {
    if ctx.interface.unit_class(ctx.bot_handle) != CLASS_WARLOCK
        || gathered.len() < 2
        || !ctx.interface.knows_spell(SpellId(RITUAL_OF_SUMMONING))
        || !ctx.interface.has_item(ItemId(SOUL_SHARD))
    {
        return false;
    }
    let _ = ctx.interface.select_target(summonee);
    ctx.interface
        .cast_spell(SpellId(RITUAL_OF_SUMMONING), summonee)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{BotPosition, MockEvent, MockUnit, MockWorld};

    const HUMAN: u64 = 50;
    const OTHER_BOT: u64 = 60;

    fn stone() -> MeetingStone {
        MeetingStone {
            area_id: 1581,
            min_level: 17,
            max_level: 26,
            name: "The Deadmines".to_owned(),
            map_id: 0,
            x: 100.0,
            y: 100.0,
            z: 0.0,
            spawned: true,
        }
    }

    fn at(x: f32, y: f32) -> BotPosition {
        BotPosition {
            x,
            y,
            z: 0.0,
            o: 0.0,
            map_id: 0,
        }
    }

    fn unit(pos: BotPosition) -> MockUnit {
        MockUnit {
            pos,
            is_alive: true,
            level: 20,
            ..MockUnit::default()
        }
    }

    /// A bot at `bot_at`, grouped with a human at `human_at` (and, with `helper`, a second bot at
    /// the stone), meeting for the Deadmines since `since_ms`.
    fn owned(
        bot_at: BotPosition,
        human_at: BotPosition,
        helper: bool,
        since_ms: u64,
    ) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_ = unit(bot_at);
        owned.snap.group_members[0] = HUMAN;
        owned.snap.group_size = 1;
        let mut world = MockWorld::builder()
            .unit(HUMAN, unit(human_at))
            .build()
            .with_bot_unit(1)
            .with_meeting_stones(vec![stone()]);
        if helper {
            owned.snap.group_members[1] = OTHER_BOT;
            owned.snap.group_size = 2;
            world = MockWorld::builder()
                .unit(HUMAN, unit(human_at))
                .unit(OTHER_BOT, unit(at(101.0, 101.0)))
                .build()
                .with_bot_unit(1)
                .with_bot_unit(OTHER_BOT)
                .with_meeting_stones(vec![stone()]);
        }
        owned.interface = world;
        owned.blackboard.group_finder.meet_up = Some(MeetUp::new(1581, since_ms));
        owned
    }

    fn tick(owned: &mut TestCtxOwned) -> BtResult {
        let tree =
            (behaviour::<MockWorld>().build)(&Kit::new(PlayerClass::Mage, PlayerSpec::MageFrost))
                .into_bt();
        let mut ctx = owned.ctx();
        tree.tick(&mut ctx)
    }

    #[test]
    fn a_bot_away_from_the_stone_travels_to_it() {
        let mut owned = owned(at(0.0, 0.0), at(500.0, 500.0), false, 9_000);
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            owned
                .interface
                .events()
                .contains(&MockEvent::SetTravelTarget {
                    map: 0,
                    x: 100.0,
                    y: 100.0,
                    z: 0.0
                })
        );
    }

    #[test]
    fn a_bot_waits_at_the_stone_until_the_summon_delay() {
        let mut owned = owned(at(100.0, 100.0), at(500.0, 500.0), true, 9_000);
        owned = owned_with_reach(owned);
        assert_eq!(tick(&mut owned), BtResult::Success);
        assert!(
            !owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::MeetingStoneSummon { .. }))
        );
    }

    fn owned_with_reach(mut owned: TestCtxOwned) -> TestCtxOwned {
        owned.interface = std::mem::take(&mut owned.interface).with_stone_in_reach();
        owned
    }

    /// The summoner selects the human and uses the stone; the human is told to accept; the
    /// selection is held while the portal is pending; the portal closing reads as summoned.
    #[test]
    fn the_summoner_summons_the_missing_human_and_holds_the_selection() {
        let mut owned = owned_with_reach(owned(at(100.0, 100.0), at(5_000.0, 5_000.0), true, 0));
        owned.time_ms = 200_000;
        assert_eq!(tick(&mut owned), BtResult::Running);
        let events = owned.interface.events();
        assert!(events.contains(&MockEvent::MeetingStoneSummon { summonee: HUMAN }));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, MockEvent::Whisper { target, .. } if *target == HUMAN)),
            "{events:?}"
        );
        // Next tick, no portal yet: still within the refusal window, the human stays selected.
        owned.time_ms += 500;
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::SelectTarget(t) if *t == HUMAN))
        );
    }

    #[test]
    fn a_refused_summon_is_retried_then_given_up_with_a_line() {
        let mut owned = owned_with_reach(owned(at(100.0, 100.0), at(5_000.0, 5_000.0), true, 0));
        owned.time_ms = 200_000;
        let _ = tick(&mut owned);
        for _ in 0..SUMMON_MAX_REFUSALS {
            owned.time_ms += SUMMON_REFUSED_AFTER_MS + 1;
            let _ = tick(&mut owned);
        }
        let events = owned.interface.events();
        let uses = events
            .iter()
            .filter(|e| matches!(e, MockEvent::MeetingStoneSummon { .. }))
            .count();
        assert_eq!(uses, usize::try_from(SUMMON_MAX_REFUSALS).expect("small"));
        assert!(
            events.iter().any(
                |e| matches!(e, MockEvent::GroupSay { msg, .. } if msg.contains("couldn't summon"))
            ),
            "{events:?}"
        );
        let meet = owned.blackboard.group_finder.meet_up.clone();
        assert!(meet.is_some_and(|m| m.summoned.contains(&HUMAN)));
    }

    #[test]
    fn the_only_bot_at_the_stone_waits_for_a_second_member() {
        let mut owned = owned_with_reach(owned(at(100.0, 100.0), at(5_000.0, 5_000.0), false, 0));
        owned.time_ms = 200_000;
        assert_eq!(tick(&mut owned), BtResult::Success);
        assert!(
            !owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::MeetingStoneSummon { .. }))
        );
    }

    #[test]
    fn a_gathered_group_holds_the_stone_and_summons_a_human_who_walks_off() {
        let mut owned = owned_with_reach(owned(at(100.0, 100.0), at(105.0, 100.0), true, 0));
        owned.time_ms = 200_000;
        assert_eq!(tick(&mut owned), BtResult::Success);
        assert!(
            owned.blackboard.group_finder.meet_up.is_some(),
            "the gathering holds with everyone at the stone"
        );
        // The human walks off: the bots stay and the summoner brings them back.
        owned.interface.with_state(|s| {
            if let Some(human) = s.units.get_mut(&HUMAN) {
                human.pos = at(185.0, 100.0);
            }
        });
        owned.time_ms += 1_000;
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            owned
                .interface
                .events()
                .contains(&MockEvent::MeetingStoneSummon { summonee: HUMAN })
        );
    }

    /// A human standing on the stone's own continent (the stone's subzone shares its map) has not
    /// gone in: the bots still travel to the stone.
    #[test]
    fn a_human_on_the_stones_continent_keeps_the_gathering() {
        let mut owned = owned(at(0.0, 0.0), at(100.0, 100.0), false, 0);
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(owned.blackboard.group_finder.meet_up.is_some());
    }

    /// The human's party leader has gone into the dungeon — on another map task, so only the
    /// master's true location shows it: the gathering is over (live R11 dl6: the bots stood "bound
    /// for the stone" while the human waited inside, because an off-map unit's position reads as
    /// the bot's own).
    #[test]
    fn a_human_gone_into_the_dungeon_off_this_map_ends_the_gathering() {
        let mut owned = owned(at(0.0, 0.0), at(100.0, 100.0), false, 0);
        owned
            .interface
            .with_state(|s| s.master_location = Some((36, at(-16.0, -383.0))));
        assert_eq!(tick(&mut owned), BtResult::Failure);
        assert!(owned.blackboard.group_finder.meet_up.is_none());
    }

    /// The bot accepted the human's invite this tick and the group has not reached it yet: the
    /// fresh meet-up waits for it; one that has had time to form ends without a human.
    #[test]
    fn a_fresh_meet_up_survives_the_group_still_forming() {
        let mut owned = owned(at(0.0, 0.0), at(500.0, 500.0), false, 0);
        owned.snap.group_size = 0;
        owned.snap.group_members[0] = 0;
        owned.time_ms = 5_000;
        owned.blackboard.group_finder.meet_up = Some(MeetUp::new(1581, 4_000));
        assert_eq!(tick(&mut owned), BtResult::Failure);
        assert!(
            owned.blackboard.group_finder.meet_up.is_some(),
            "kept while forming"
        );
        owned.time_ms = 4_000 + GROUP_FORMS_MS;
        assert_eq!(tick(&mut owned), BtResult::Failure);
        assert!(
            owned.blackboard.group_finder.meet_up.is_none(),
            "ended once stale"
        );
    }

    /// A meet-up that has seen its group ends the moment the human is gone from it — the forming
    /// grace is for a group not yet reached, not one already left (live R11: a healer carried the
    /// last group's meet-up into the next run's group and walked off into the Defias).
    #[test]
    fn a_formed_meet_up_ends_as_soon_as_its_human_leaves() {
        let mut owned = owned(at(0.0, 0.0), at(500.0, 500.0), false, 0);
        owned.time_ms = 5_000;
        owned.blackboard.group_finder.meet_up = Some(MeetUp::new(1581, 4_000));
        assert_eq!(
            tick(&mut owned),
            BtResult::Running,
            "gathering with the human"
        );
        owned.snap.group_size = 0;
        owned.snap.group_members[0] = 0;
        owned.time_ms = 6_000;
        let _ = tick(&mut owned);
        assert!(
            owned.blackboard.group_finder.meet_up.is_none(),
            "the human left: over, well inside the forming grace"
        );
    }

    /// A far-away master's follow yields to a meet-up and runs otherwise.
    #[test]
    fn a_meet_up_holds_off_the_far_master_follow() {
        let mut owned = TestCtxOwned::new();
        {
            let mut ctx = owned.ctx();
            assert_eq!(not_meeting(&mut ctx), BtResult::Success);
        }
        owned.blackboard.group_finder.meet_up = Some(MeetUp::new(1581, 0));
        let mut ctx = owned.ctx();
        assert_eq!(not_meeting(&mut ctx), BtResult::Failure);
    }

    #[test]
    fn the_gathering_ends_when_a_human_goes_in() {
        let mut inside = at(0.0, 0.0);
        inside.map_id = 36;
        let mut owned = owned(at(0.0, 0.0), inside, false, 0);
        assert_eq!(tick(&mut owned), BtResult::Failure);
        assert!(owned.blackboard.group_finder.meet_up.is_none());
    }

    #[test]
    fn a_queued_bot_grouped_with_a_human_starts_a_gathering() {
        let mut owned = owned(at(0.0, 0.0), at(500.0, 500.0), false, 0);
        owned.blackboard.group_finder.meet_up = None;
        owned.blackboard.group_finder.queued = Some((1581, 0));
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert_eq!(
            owned
                .blackboard
                .group_finder
                .meet_up
                .as_ref()
                .map(|m| m.area_id),
            Some(1581)
        );
    }

    /// The far-away master's follow runs before the meet-up node, so its gate starts the meet-up
    /// the queue owes the bot: else a far-away human's queue group never meets.
    #[test]
    fn the_far_follow_gate_starts_a_queued_bots_meet_up() {
        let mut owned = owned(at(0.0, 0.0), at(500.0, 500.0), false, 0);
        owned.blackboard.group_finder.meet_up = None;
        owned.blackboard.group_finder.queued = Some((1581, 0));
        let mut ctx = owned.ctx();
        assert_eq!(not_meeting(&mut ctx), BtResult::Failure);
        assert_eq!(
            owned
                .blackboard
                .group_finder
                .meet_up
                .as_ref()
                .map(|m| m.area_id),
            Some(1581)
        );
    }

    /// A bot already in the human's group meets at the stone the human waits in the queue at.
    #[test]
    fn a_groupmate_of_a_queued_human_meets_at_the_stone() {
        let mut owned = owned(at(0.0, 0.0), at(500.0, 500.0), false, 0);
        owned.blackboard.group_finder.meet_up = None;
        let mut board = playerbot_world::LfgBoard::default();
        board.queued.insert(
            shared::ObjectGuid::from_raw(HUMAN).counter(),
            playerbot_world::LfgQueued {
                area_id: 1581,
                time_in_lfg_ms: 0,
                grouped: true,
            },
        );
        let world = std::mem::replace(&mut owned.interface, MockWorld::builder().build());
        owned.interface = world.with_lfg_board(board);
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert_eq!(
            owned
                .blackboard
                .group_finder
                .meet_up
                .as_ref()
                .map(|m| m.area_id),
            Some(1581)
        );
    }
}
