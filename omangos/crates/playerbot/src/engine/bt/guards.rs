//! Movement guards: the shared follow / bounding-radius constants, flee (`ShouldFlee`), the combat
//! leash and the follow free-move range.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{MoveClass, UnitHandle, World};

// ── Follow ──────────────────────────────────────────────────────────────────

/// Re-issue a chase/move command once the bot drifts farther than this
/// from its follow target. Matches `PlayerBots` `PlayerbotAIConfig::tooFarDistance`
/// — chase is sticky inside this radius, so we avoid thrashing the
/// movement generator on every tick. The **per-bot** follow distance
/// itself comes from `ctx.settings.follow_distance` (`PlayerBots` default 1.5,
/// overridable via the `follow <n>` chat command); the formation offset
/// on top of it is resolved via [`bot::formation::resolve_formation`].
pub(crate) const REFOLLOW_THRESHOLD: f32 = 8.0;

/// How fresh `Key::RecoverActiveMs` must be for [`Bt::Recovering`]: `Consumables` restamps it every
/// tick it holds the bot at rest, so a couple of seconds tolerates a skipped (LOD) tick.
pub(crate) const RECOVERING_FRESH_MS: u64 = 2_000;

/// Humanoid collision-pad radius — `PlayerBots` `Unit::GetObjectBoundingRadius()`
/// returns ~0.389 for a player character. Used by the `near` formation
/// so tightly packed bots don't clip into the leader.
pub(crate) const HUMANOID_BOUNDING_RADIUS: f32 = 0.389;

/// How long a flight may go on with the bot still under attack before it is judged hopeless (the
/// bot cannot outrun / shake its attackers) and abandoned. See [`Bt::ShouldFlee`].
pub(crate) const FLEE_GIVE_UP_MS: u64 = 8_000;
/// The give-up window of a wild solo bot's Silvermoon disengage or back-off: long enough for its
/// attackers to leash. A creature chases for its pursuit window (`creature_template.pursuit`,
/// 15 s by default) after the last hit it took, then evades once its victim is past the 30-yard
/// leash radius; the 8-second window stopped every such run before that and stood the bot back up
/// against all three (S's Chino, 2026-12-05: died fighting three mobs it had started to run from).
pub(crate) const DISENGAGE_GIVE_UP_MS: u64 = 25_000;
/// How long an abandoned flight stays abandoned: the bot fights back instead of turning to run
/// again on the very next tick.
pub(crate) const FLEE_RETRY_MS: u64 = 15_000;

/// The most levels above a player a mob can be and still con yellow in the 1.12 client (`+3` and
/// `+4` are orange, `+5` and up red).
const YELLOW_CON_LEVELS: i16 = 2;

/// `Bt::ShouldFlee`. See the variant docs.
pub(super) fn tick_should_flee<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key, Value};
    // Command-driven override takes precedence (and is never abandoned).
    if ctx.server_time_ms < ctx.settings.flee_override_until_ms {
        ctx.why("ordered to flee");
        return BtResult::Success;
    }
    // A wild solo bot backs off a fight it is losing before it gets desperate (design D23): its
    // health under `[playerbots.wild].back_off_health_pct` while its mob still has more, and no
    // mana left to heal or kill with (upstream `PanicTrigger`'s mana gate — see `should_back_off`).
    let wild = super::combat_engage::wild_solo(ctx);
    let wild_back_off = wild
        && ctx.current_target().is_some_and(|t| {
            crate::world::wild::should_back_off(
                ctx.self_hp_pct(),
                ctx.interface.unit_hp_pct(t),
                out_of_mana(ctx),
            )
        });
    // Silvermoon's disengage: a wild solo bot out in the open world runs from three attackers, from
    // two once under half health, and from a mob four or more levels up once under half health — a
    // fight it cannot win, whatever its strategies say. upstream: greenbots
    // `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonDisengage]`
    let disengage = wild && !ctx.in_instance() && {
        let my_level = i16::from(ctx.self_level());
        let live: Vec<_> = ctx
            .attackers
            .iter()
            .copied()
            .filter(|&attacker| ctx.interface.unit_is_alive(attacker))
            .collect();
        let top_level_over = live
            .iter()
            .map(|&attacker| i16::from(ctx.interface.get_unit_level(attacker)) - my_level)
            .max()
            .unwrap_or(i16::MIN);
        crate::world::wild::disengage_due(live.len(), top_level_over, ctx.self_hp_pct())
    };
    // Self-flee only runs under the `flee` strategy (the wild back-off and disengage aside).
    // upstream: `FleeStrategy` is gated on the `flee` strategy.
    if !wild_back_off
        && !disengage
        && !ctx
            .settings
            .strategies
            .has_any(crate::bot::settings::StrategyFlags::FLEE)
    {
        return ctx.fail_why("flee strategy off");
    }
    let now = ctx.server_time_ms;
    // A flight that was just abandoned as hopeless stays abandoned for a while.
    if ctx
        .blackboard
        .get_u64(Key::FleeBlockedUntilMs)
        .is_some_and(|until| now < until)
    {
        return ctx.fail_why("gave up fleeing — fighting back");
    }
    let hp = ctx.self_hp_pct();
    // A wild solo bot fighting yellow-con mobs (none more than `YELLOW_CON_LEVELS` above it) is not
    // "outnumbered": that call belongs to the back-off above, which also knows whether the bot can
    // still turn the fight. Upstream's power formula weighs a single foe one level up as
    // `max(100 + 10, 1 * 200) = 200`, and two same-level foes as 200, against the bot's own
    // `100 + 100 * hp`, so any wounded bot "loses" from the first hit and runs from a fight it
    // could win — on foot, from mobs as fast as it is, taking every hit in the back without
    // fighting back (live captures: a level-9 bot fled a Defias Bandit eleven times at 88% health
    // and then killed it; a priest at 90%, a mage at 96% and a level-11 caster at 90% fled two
    // Murlocs / Forest Spiders for eight seconds each, never casting, and died once they turned).
    // An orange or red attacker still runs the upstream check: that fight is not one to stand in.
    // UPSTREAM_BUGS: U178 (`OutNumberedTrigger` makes one mob a level up outnumber any wounded bot).
    let lone_yellow = wild
        && ctx.attackers.iter().all(|&attacker| {
            i16::from(ctx.interface.get_unit_level(attacker)) - i16::from(ctx.self_level())
                <= YELLOW_CON_LEVELS
        });
    let outnumbered = !lone_yellow && flee_outnumbered(ctx, hp);
    let triggered = wild_back_off
        || disengage
        || flee_panic(ctx, hp)
        || outnumbered
        // Backstop: an explicit command-set HP threshold (`flee_hp_pct` defaults to 0).
        || (ctx.settings.flee_hp_pct > 0.0 && hp < ctx.settings.flee_hp_pct);
    if !triggered {
        ctx.blackboard.clear(Key::FleeSinceMs);
        if ctx.tracing_decisions() {
            let hp_pct = hp * 100.0;
            let where_ = if ctx.in_instance() && !ctx.interface.is_in_battleground() {
                ", in dungeon (no outnumbered check)"
            } else {
                ""
            };
            ctx.why(format_args!("no flee trigger (hp {hp_pct:.0}%{where_})"));
        }
        return BtResult::Failure;
    }
    // EXIT: still being hit after `FLEE_GIVE_UP_MS` (a disengage: `DISENGAGE_GIVE_UP_MS`) of
    // running means the bot cannot escape — a caster that cannot outrun its pack, a bot cornered
    // in a dead end. Fleeing on regardless just turns its back on the mobs until it dies; stop,
    // fight back, and only consider running again after `FLEE_RETRY_MS`.
    let since = ctx.blackboard.get_u64(Key::FleeSinceMs).unwrap_or_else(|| {
        ctx.blackboard.set(Key::FleeSinceMs, Value::U64(now));
        now
    });
    let give_up_ms = if wild_back_off || disengage {
        DISENGAGE_GIVE_UP_MS
    } else {
        FLEE_GIVE_UP_MS
    };
    if now.saturating_sub(since) >= give_up_ms && !ctx.attackers.is_empty() {
        ctx.blackboard.clear(Key::FleeSinceMs);
        ctx.blackboard
            .set(Key::FleeBlockedUntilMs, Value::U64(now + FLEE_RETRY_MS));
        ctx.monitor(format_args!(
            "FLEE: cannot shake the attackers — fighting back"
        ));
        return ctx.fail_why("cannot shake the attackers — fighting back");
    }
    ctx.why(format_args!("fleeing (hp {:.0}%)", hp * 100.0));
    BtResult::Success
}

/// upstream `PanicTrigger`: critically wounded (`criticalHealth`) with nothing left to fight back
/// with — a manaless class (warrior/rogue) panics on HP alone, a caster only once mana is also
/// spent (`lowMana`). Never in PvP (`!ai->IsInPvp()`).
pub(super) fn flee_panic<W: World + 'static>(ctx: &TickContext<'_, W>, hp: f32) -> bool {
    let critical = crate::num::f32_from_u32(crate::config::get().critical_health) / 100.0;
    !ctx.interface.is_in_battleground() && hp < critical && out_of_mana(ctx)
}

/// upstream `PanicTrigger`'s mana half: `!has mana || mana < lowMana` — a manaless class always
/// counts as out of mana.
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `PanicTrigger::IsActive`
pub(super) fn out_of_mana<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    let low_mana = crate::num::f32_from_u32(crate::config::get().low_mana) / 100.0;
    ctx.self_max_mana() == 0 || ctx.self_mana_pct() < low_mana
}

/// upstream `OutNumberedTrigger::IsActive`: flee a fight being lost on level-scaled power, even at
/// full HP — the mechanism that keeps a low-level bot from suiciding on a much higher-level mob.
///
/// Never inside a dungeon or raid, never in a raid group, never in a group with a real player
/// master: there the bot holds its place in the group (fleeing a pull through unpulled packs is the
/// wipe). Foes ten or more levels below the bot are not a threat and add nothing; every friendly
/// player within 10 yards adds its own level-scaled power. upstream: GenericTriggers.cpp
/// `OutNumberedTrigger::IsActive` (`IsDungeon() || IsRaid()`, `IsRaidGroup()`, `HasRealPlayerMaster()`,
/// `dLevel > -10`, `nearest friendly players` within 10 yd).
pub(super) fn flee_outnumbered<W: World + 'static>(ctx: &TickContext<'_, W>, hp: f32) -> bool {
    /// upstream's helper radius for `friendPower`.
    const FRIEND_RANGE: f32 = 10.0;
    if ctx.in_instance() && !ctx.interface.is_in_battleground() {
        return false;
    }
    let grouped = ctx.group_size() > 0;
    if grouped && ctx.interface.bot_is_raid_group() {
        return false;
    }
    if grouped
        && (ctx.interface.factory_has_real_player_master()
            || ctx.settings.kit == crate::bot::settings::KitContext::HumanGroup)
    {
        return false;
    }
    let my_level = i16::from(ctx.self_level());
    let mut foe_power = 0.0_f32;
    for &attacker in ctx.attackers {
        let d_level = i16::from(ctx.interface.get_unit_level(attacker)) - my_level;
        if d_level <= -10 {
            continue;
        }
        let d_level = f32::from(d_level);
        let health_mod = ctx.interface.unit_hp_pct(attacker);
        foe_power += (100.0 + 10.0 * d_level).max(d_level * 200.0) * health_mod;
    }
    if foe_power <= 0.0 {
        return false;
    }
    // friendPower: the bot itself scaled by its HP, plus each friendly player close by.
    let mut friend_power = 100.0 + 100.0 * hp;
    let mut helpers: Vec<UnitHandle> = ctx.group_members().iter().copied().collect();
    helpers.extend(
        ctx.nearby
            .iter()
            .copied()
            .filter(|&u| ctx.interface.unit_kind(u) == 1 && !ctx.interface.can_attack(u)),
    );
    helpers.sort_unstable();
    helpers.dedup();
    for helper in helpers {
        if helper == 0
            || helper == ctx.bot_handle
            || !ctx.interface.unit_is_alive(helper)
            || ctx.interface.unit_distance(helper) >= FRIEND_RANGE
        {
            continue;
        }
        let d_level = f32::from(i16::from(ctx.interface.unit_level(helper)) - my_level);
        friend_power +=
            (200.0 + 20.0 * d_level).max(d_level * 200.0) * ctx.interface.unit_hp_pct(helper);
    }
    friend_power < foe_power
}

/// `Bt::CombatLeash`. A grouped bot fights within `max_combat_range` yards of its master; once it
/// has strayed past that it runs back (formation follow, classified as coordinator positioning so
/// it outranks the combat chase it abandons) until it is back within half of it — the hysteresis
/// that keeps it from oscillating on the edge. A bot that IS the leader (or has no master) is not
/// leashed. upstream: `FollowMasterStrategy`'s "out of free move range" → `follow` in combat, with
/// the free-move range of `FreeMoveValues.cpp` centred on the follow target.
pub(super) fn tick_combat_leash<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key, Value};
    let Some(master) = ctx.master_guid.filter(|&m| m != 0 && m != ctx.bot_handle) else {
        return ctx.fail_why("no master to leash to");
    };
    // A master on another map is the travel executor's job, not the leash's.
    if ctx
        .interface
        .master_location()
        .is_some_and(|(map, _)| map != ctx.self_pos().map_id)
    {
        return ctx.fail_why("master on another map");
    }
    let leash = ctx.settings.max_combat_range;
    let dist = ctx.interface.unit_distance(master);
    // Beyond sight the run back is no follow: upstream's `MovementAction::Follow` turns it into a
    // long `MoveTo` past `sightDistance`, which is the core travel executor here — and the executor
    // holds still while its bot fights. A leash that asked the follow chase for it anyway froze the
    // bot: it neither ran (the chase cannot close hundreds of yards) nor fought (the leash owned
    // the tick), while the mob beat on it. So a bot that far off fights where it stands, and the
    // follow's executor brings it back once the fight is over.
    let sight = crate::config::get().sight_distance;
    if dist > sight {
        ctx.blackboard.set(Key::LeashReturning, Value::Bool(false));
        return ctx.fail_why(format_args!(
            "{dist:.0}y from master, past sight ({sight:.0}y) — fighting here, regrouping after"
        ));
    }
    let returning = ctx
        .blackboard
        .get_bool(Key::LeashReturning)
        .unwrap_or(false);
    let returning = if returning {
        dist > leash * 0.5
    } else {
        dist > leash
    };
    ctx.blackboard
        .set(Key::LeashReturning, Value::Bool(returning));
    if !returning {
        return ctx.fail_why(format_args!("inside leash ({dist:.0}y of {leash:.0}y)"));
    }
    ctx.why(format_args!(
        "{dist:.0}y from master > leash {leash:.0}y — returning"
    ));
    ctx.monitor(format_args!(
        "LEASH: {dist:.0}y from master (leash {leash:.0}y) -> returning"
    ));
    let prev = ctx.interface.movement_set_class(MoveClass::Coordinator);
    let follow_distance = ctx.settings.follow_distance;
    ctx.interface.follow(master, follow_distance, 0.0);
    ctx.interface.movement_set_class(prev);
    BtResult::Running
}

/// Slack (yards) added to the follow distance before a resting bot counts as out of its free-move
/// range. Upstream's follow free-move range is the bare `followDistance` (1.5 y), which would stand a
/// bot up from its meal whenever the master shuffles inside the formation; the slack keeps a bot
/// eating in its formation slot and only breaks the meal when the master actually walks off.
pub(super) const FREE_MOVE_SLACK: f32 = 5.0;

/// `Bt::OutOfFreeMoveRange`. upstream: `OutOfFreeMoveRangeTrigger` (`!CanFreeMoveValue`, the
/// distance from the free-move centre — the follow target — against `FreeMoveRangeValue`, which is
/// `GetRange("follow")` in the follow strategy). `FollowMasterStrategy` fires `follow` on it at
/// `ACTION_HIGH`, above `UseFoodStrategy`'s food/drink (3.0) — so a bot stops eating to follow.
pub(super) fn tick_out_of_free_move_range<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    if ctx.settings.mode != crate::bot::settings::BehaviorMode::Follow {
        return ctx.fail_why("not in follow mode");
    }
    // A dungeon coordinator's hold-behind-the-tank order owns the bot's resting spot (D14): its
    // free-move centre is the hold, not the master, so the meal is not broken to chase the master.
    if ctx.settings.coordinator.hold_behind.is_some() {
        return ctx.fail_why("holding behind the tank (coordinator)");
    }
    // The leader of a bot-led run (design §16 D27) leads: its master follows it, not the reverse.
    if ctx.settings.coordinator.lead.is_some() {
        return ctx.fail_why("leading the run (coordinator)");
    }
    let Some(master) = ctx.master_guid.filter(|&m| m != 0 && m != ctx.bot_handle) else {
        return ctx.fail_why("no master");
    };
    if ctx
        .interface
        .master_location()
        .is_some_and(|(map, _)| map != ctx.self_pos().map_id)
    {
        return ctx.fail_why("master on another map");
    }
    let range = ctx.settings.follow_distance + FREE_MOVE_SLACK;
    let dist = ctx.interface.unit_distance(master);
    if dist <= range {
        return ctx.fail_why(format_args!(
            "within free-move range ({dist:.0}y of {range:.0}y)"
        ));
    }
    ctx.why(format_args!(
        "{dist:.0}y from master > free-move range {range:.0}y"
    ));
    BtResult::Success
}
