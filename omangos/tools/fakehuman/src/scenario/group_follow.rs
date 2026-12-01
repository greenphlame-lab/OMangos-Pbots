//! `group-follow`, the smoke scenario: a GM human stages at a known spot, two same-faction bots
//! are summoned and invited, the human walks off, and both bots must follow — checked on the
//! wire (where this human's client sees them) and in their brains (the spatial overlay names
//! the human as master; the why line and decision trace are reported).

use std::time::{Duration, Instant};

use admin_proto::BotSummary;
use anyhow::{Context as _, bail};

use super::{Scenario, ScenarioCtx, ScenarioRun, Spot};
use crate::character::Faction;
use crate::human::Human;
use crate::inspect::Inspect;
use crate::mirror::Mirror;
use crate::path::{self, Pos};

pub const SCENARIO: Scenario = Scenario {
    name: "group-follow",
    summary: "a GM human groups two bots, walks off, and both bots must follow it",
    run,
};

/// How many bots the scenario groups.
const PARTY_BOTS: usize = 2;
/// How long a `.bot add`-ed bot may take to appear in the bot directory.
const BOT_LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long an unnamed recruit waits for the population to log bots in around the human.
const POPULATION_WAIT: Duration = Duration::from_secs(120);
/// How often the bot directory is re-read while waiting.
const POPULATION_POLL: Duration = Duration::from_secs(2);
/// How long a summoned bot may take to appear next to us.
const SUMMON_TIMEOUT: Duration = Duration::from_secs(20);
/// How close a summoned bot must land.
const SUMMON_RADIUS: f32 = 40.0;
/// How long an invited bot may take to join the roster.
const JOIN_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a name query may take.
const NAME_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a GM command's system reply may take.
const GM_REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// The default staging spots: each faction's first starting location (`playercreateinfo`:
/// Northshire Abbey for humans, the Valley of Trials for orcs), open ground on every server.
const ALLIANCE_SPOT: Spot = Spot {
    position: [-8949.95, -132.493, 83.5312],
    map: 0,
};
const HORDE_SPOT: Spot = Spot {
    position: [-618.518, -4251.67, 38.718],
    map: 1,
};

fn run(ctx: ScenarioCtx) -> ScenarioRun {
    Box::pin(group_follow(ctx))
}

async fn group_follow(ctx: ScenarioCtx) -> anyhow::Result<()> {
    let mut inspect = Inspect::connect(&ctx.inspect_endpoint).await?;
    // Fail on an unreachable / unserved inspect plane before touching the world.
    inspect
        .list_bots()
        .await
        .context("reading the bot directory")?;

    let human = Human::login_or_create(&ctx.server, &ctx.account, &ctx.password, &ctx.character)
        .await
        .context("logging the human in")?;
    let outcome = drive(&ctx, &human, &mut inspect).await;
    // Leave the world whatever happened, so the next run starts clean. A group of three that loses
    // its human stays a group of two bots, so the bots are told to leave first.
    let members: Vec<String> = human.view(|m| {
        m.group
            .as_ref()
            .map(|g| g.members.iter().map(|member| member.name.clone()).collect())
            .unwrap_or_default()
    });
    for name in &members {
        if let Err(err) = human.whisper(name, "leave").await {
            tracing::warn!(?err, bot = %name, "telling the bot to leave the group");
        }
    }
    if human.view(|m| m.group.is_some())
        && let Err(err) = human.leave_group().await
    {
        tracing::warn!(?err, "leaving the group at the end");
    }
    let logout = human.logout().await;
    outcome?;
    logout.context("logging the human out")?;
    tracing::info!("group-follow PASSED");
    Ok(())
}

async fn drive(ctx: &ScenarioCtx, human: &Human, inspect: &mut Inspect) -> anyhow::Result<()> {
    let faction = Faction::of_race_id(u32::from(human.view(|m| m.race)))
        .context("the human's race has no faction")?;
    let spot = ctx.spot.unwrap_or(match faction {
        Faction::Alliance => ALLIANCE_SPOT,
        Faction::Horde => HORDE_SPOT,
    });
    human
        .gm_teleport(spot.position, spot.map)
        .await
        .context("staging the human at the spot")?;
    tracing::info!(
        x = spot.position[0],
        y = spot.position[1],
        z = spot.position[2],
        map = spot.map,
        "staged"
    );

    let party = recruit(ctx, human, inspect, faction).await?;
    let names: Vec<&str> = party.iter().map(|bot| bot.name.as_str()).collect();
    tracing::info!(bots = ?names, "party formed");

    // Bots that were just summoned and grouped first settle around us.
    let here = human.position();
    wait_near(
        human,
        &names,
        here,
        ctx.follow_radius,
        ctx.follow_timeout,
        None,
    )
    .await
    .context("the bots never settled next to the human after joining")?;

    // One start position per bot, in `names` order: `wait_near` pairs them by index.
    let before: Vec<Pos> = human
        .view(|m| {
            names
                .iter()
                .map(|name| m.unit_named(name).map(|u| u.position(Instant::now())))
                .collect::<Option<Vec<Pos>>>()
        })
        .context("a bot left the human's view right after settling")?;
    let end = human
        .walk_forward(ctx.walk_yards)
        .await
        .context("walking away from the bots")?;
    tracing::info!(
        yards = ctx.walk_yards,
        x = end[0],
        y = end[1],
        "walked; waiting for the bots"
    );
    let started_follow = Instant::now();
    let followed = wait_near(
        human,
        &names,
        end,
        ctx.follow_radius,
        ctx.follow_timeout,
        Some((&before, ctx.walk_yards * 0.5)),
    )
    .await;
    if let Err(err) = followed {
        // Ask each bot why, while the human is still online and the bots still in the state that
        // failed (design D32/D33) — a failed follow is only actionable with its reason.
        for bot in &party {
            explain_brain(inspect, bot).await;
        }
        return Err(err.context("the bots did not follow the human"));
    }
    tracing::info!(
        after_ms = u64::try_from(started_follow.elapsed().as_millis()).unwrap_or(u64::MAX),
        "both bots followed (seen on the wire)"
    );

    for bot in &party {
        check_brain(inspect, bot, human.guid()).await?;
    }
    Ok(())
}

/// Bring `PARTY_BOTS` same-faction bots online, next to us, and into our group.
async fn recruit(
    ctx: &ScenarioCtx,
    human: &Human,
    inspect: &mut Inspect,
    faction: Faction,
) -> anyhow::Result<Vec<BotSummary>> {
    let mut party: Vec<BotSummary> = Vec::new();
    if !ctx.bots.is_empty() {
        let mut named = Vec::new();
        for name in &ctx.bots {
            named.push(ensure_online(human, inspect, name).await?);
        }
        group_from(ctx, human, faction, named, &mut party).await?;
    } else {
        // With the population model (D19-D22) an empty realm has no bots: they log in around the
        // human after it arrives, so keep re-reading the directory until enough have come.
        let deadline = Instant::now() + POPULATION_WAIT;
        let mut tried = std::collections::HashSet::new();
        while party.len() < PARTY_BOTS && Instant::now() < deadline {
            let fresh: Vec<BotSummary> = inspect
                .list_bots()
                .await?
                .into_iter()
                .filter(|bot| bot.active_fsm != "Dead" && tried.insert(bot.handle))
                .collect();
            group_from(ctx, human, faction, fresh, &mut party).await?;
            if party.len() < PARTY_BOTS {
                tokio::time::sleep(POPULATION_POLL).await;
            }
        }
    }
    if party.len() < PARTY_BOTS {
        bail!(
            "only {} of {PARTY_BOTS} same-faction ({faction:?}) bots could be grouped; name \
             bots with `--bot <name>` or raise the bot population",
            party.len()
        );
    }
    Ok(party)
}

/// Try `candidates` in order, grouping each same-faction one until the party is full.
async fn group_from(
    ctx: &ScenarioCtx,
    human: &Human,
    faction: Faction,
    candidates: Vec<BotSummary>,
    party: &mut Vec<BotSummary>,
) -> anyhow::Result<()> {
    for bot in candidates {
        if party.len() == PARTY_BOTS {
            break;
        }
        match bot_faction(human, bot.handle).await {
            Ok(Some(f)) if f == faction => {}
            Ok(_) => {
                if !ctx.bots.is_empty() {
                    bail!(
                        "bot {} is not of the human's faction ({faction:?})",
                        bot.name
                    );
                }
                continue;
            }
            Err(err) => {
                tracing::warn!(bot = %bot.name, ?err, "no name-query answer; skipping");
                continue;
            }
        }
        match bring_into_group(human, &bot.name).await {
            Ok(()) => party.push(bot),
            Err(err) if ctx.bots.is_empty() => {
                tracing::warn!(bot = %bot.name, ?err, "could not group this bot; trying the next");
            }
            Err(err) => return Err(err.context(format!("grouping bot {}", bot.name))),
        }
    }
    Ok(())
}

/// The bot of that name in the directory, `.bot add`-ing it first when it is offline.
async fn ensure_online(
    human: &Human,
    inspect: &mut Inspect,
    name: &str,
) -> anyhow::Result<BotSummary> {
    if let Some(bot) = inspect.bot_named(name).await? {
        return Ok(bot);
    }
    human
        .gm_expect(
            &format!(".bot add {name}"),
            GM_REPLY_TIMEOUT,
            |line| line.contains("logged in"),
            |line| {
                line.contains("could not")
                    || line.contains("not found")
                    || line.contains("disabled")
            },
        )
        .await
        .with_context(|| format!("logging bot {name} in"))?;
    let deadline = Instant::now() + BOT_LOGIN_TIMEOUT;
    loop {
        if let Some(bot) = inspect.bot_named(name).await? {
            return Ok(bot);
        }
        if Instant::now() >= deadline {
            bail!("bot {name} never appeared in the bot directory after `.bot add`");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// A player's faction, by name-query race.
async fn bot_faction(human: &Human, guid: u64) -> anyhow::Result<Option<Faction>> {
    if human.view(|m| !m.player_names.contains_key(&guid)) {
        human.name_query(guid).await?;
        human
            .wait_for("a name-query answer", NAME_TIMEOUT, |m| {
                m.player_names.contains_key(&guid)
            })
            .await?;
    }
    Ok(human.view(|m| {
        m.player_names
            .get(&guid)
            .and_then(|p| Faction::of_race_id(p.race))
    }))
}

/// `.summon` the bot to us and invite it, waiting for each to land.
async fn bring_into_group(human: &Human, name: &str) -> anyhow::Result<()> {
    let here = human.position();
    human.gm(&format!(".summon {name}")).await?;
    human
        .wait_for(
            &format!("{name} to arrive by summon"),
            SUMMON_TIMEOUT,
            |m| {
                m.unit_named(name).is_some_and(|u| {
                    path::distance_2d(u.position(Instant::now()), here) <= SUMMON_RADIUS
                })
            },
        )
        .await?;
    let mut refused = invite_and_wait(human, name).await?;
    if refused == Some(PARTY_RESULT_ALREADY_IN_GROUP) {
        // Still grouped from an earlier run: the GM tells it to leave, then invites again.
        human.whisper(name, "leave").await?;
        tokio::time::sleep(LEAVE_SETTLE).await;
        refused = invite_and_wait(human, name).await?;
    }
    if let Some(result) = refused {
        bail!("the invite was refused (SMSG_PARTY_COMMAND_RESULT result {result})");
    }
    tracing::info!(bot = name, "joined the group");
    Ok(())
}

/// `PARTY_RESULT_ALREADY_IN_GROUP` (`ERR_ALREADY_IN_GROUP_S`): the invitee is in another group.
const PARTY_RESULT_ALREADY_IN_GROUP: u32 = 4;
/// How long a bot told to `leave` gets before the invite is retried.
const LEAVE_SETTLE: Duration = Duration::from_secs(2);

/// Invite `name` and wait until it joins or the server refuses; the refusal code, if any.
async fn invite_and_wait(human: &Human, name: &str) -> anyhow::Result<Option<u32>> {
    let results_before = human.view(|m| m.party_results.len());
    human.invite(name).await?;
    human
        .wait_for(&format!("{name} to join the group"), JOIN_TIMEOUT, |m| {
            m.group.as_ref().is_some_and(|g| g.has_member(name))
                || refused_invite(m, results_before, name).is_some()
        })
        .await?;
    Ok(human.view(|m| refused_invite(m, results_before, name)))
}

/// A non-zero party-command verdict naming `name`, received after the first `since` results.
fn refused_invite(m: &Mirror, since: usize, name: &str) -> Option<u32> {
    m.party_results
        .get(since..)
        .unwrap_or_default()
        .iter()
        .find(|r| r.result != 0 && r.member.eq_ignore_ascii_case(name))
        .map(|r| r.result)
}

/// Wait until every bot in `names` stands within `radius` (ground distance) of `spot`, and, with
/// `moved_from`, has also moved at least that far from where it stood.
async fn wait_near(
    human: &Human,
    names: &[&str],
    spot: Pos,
    radius: f32,
    timeout: Duration,
    moved_from: Option<(&[Pos], f32)>,
) -> anyhow::Result<()> {
    let result = human
        .wait_for("the bots to stand next to the human", timeout, |m| {
            names.iter().enumerate().all(|(i, name)| {
                let Some(unit) = m.unit_named(name) else {
                    return false;
                };
                let now = unit.position(Instant::now());
                let close = path::distance_2d(now, spot) <= radius;
                let moved = moved_from.is_none_or(|(before, min)| {
                    before
                        .get(i)
                        .is_none_or(|start| path::distance_2d(now, *start) >= min)
                });
                close && moved
            })
        })
        .await;
    if result.is_err() {
        // Say where each bot ended up: the failure is only useful with the distances.
        human.view(|m| {
            for name in names {
                match m.unit_named(name) {
                    Some(unit) => {
                        let at = unit.position(Instant::now());
                        tracing::error!(
                            bot = name,
                            distance = path::distance_2d(at, spot),
                            x = at[0],
                            y = at[1],
                            radius,
                            "bot not next to the human"
                        );
                    }
                    None => tracing::error!(bot = name, "bot is out of the human's view"),
                }
            }
        });
    }
    result.map_err(anyhow::Error::from)
}

/// Log what a bot's brain says it is doing: why line, committed move goal, the winning decision
/// path, the gates that refused with a reason, and the movement arbiter's verdicts. Best effort —
/// a read that fails is logged, never fatal.
async fn explain_brain(inspect: &mut Inspect, bot: &BotSummary) {
    let why = inspect
        .why(bot.handle)
        .await
        .unwrap_or_else(|err| format!("<{err}>"));
    let goal = match inspect.spatial(bot.handle).await {
        Ok(spatial) => spatial
            .move_goal
            .as_ref()
            .map_or_else(|| "none".to_owned(), |g| format!("{} {}", g.class, g.kind)),
        Err(err) => format!("<{err}>"),
    };
    match inspect.decision_trace(bot.handle).await {
        Ok(trace) => {
            let winning: Vec<&str> = trace
                .decisions
                .iter()
                .filter(|node| node.on_path)
                .map(|node| node.label.as_str())
                .collect();
            let refused: Vec<String> = trace
                .decisions
                .iter()
                .filter(|node| !node.reason.is_empty() && !node.on_path)
                .take(12)
                .map(|node| format!("{}: {}", node.label, node.reason))
                .collect();
            let arbiter: Vec<String> = trace
                .arbiter
                .iter()
                .map(|entry| {
                    format!(
                        "{} {} from {} -> {} {}",
                        entry.class, entry.goal, entry.source, entry.outcome, entry.detail
                    )
                })
                .collect();
            tracing::error!(
                bot = %bot.name,
                %why,
                move_goal = %goal,
                winning_path = %winning.join(" > "),
                refused = %refused.join(" | "),
                arbiter = %arbiter.join(" | "),
                "brain of a bot that did not follow"
            );
        }
        Err(err) => {
            tracing::error!(bot = %bot.name, %why, move_goal = %goal, %err, "brain of a bot that did not follow");
        }
    }
}

/// The brain-side proof: the spatial overlay names the human as master; the why line and the
/// decision trace's winning path are reported.
async fn check_brain(
    inspect: &mut Inspect,
    bot: &BotSummary,
    human_guid: u64,
) -> anyhow::Result<()> {
    let spatial = inspect
        .spatial(bot.handle)
        .await
        .with_context(|| format!("reading bot {}'s spatial overlay", bot.name))?;
    let master = spatial.master.as_ref().map(|m| m.guid);
    if master != Some(human_guid) {
        bail!(
            "bot {}'s brain does not follow the human: its master is {master:?}, not {human_guid:#x}",
            bot.name
        );
    }
    let goal = spatial
        .move_goal
        .as_ref()
        .map(|g| format!("{} {}", g.class, g.kind))
        .unwrap_or_default();
    let why = inspect
        .why(bot.handle)
        .await
        .with_context(|| format!("reading bot {}'s why line", bot.name))?;
    let trace = inspect
        .decision_trace(bot.handle)
        .await
        .with_context(|| format!("reading bot {}'s decision trace", bot.name))?;
    let winning: Vec<&str> = trace
        .decisions
        .iter()
        .filter(|node| node.on_path)
        .map(|node| node.label.as_str())
        .collect();
    tracing::info!(
        bot = %bot.name,
        %why,
        move_goal = %goal,
        winning_path = %winning.join(" > "),
        "brain follows the human"
    );
    Ok(())
}
