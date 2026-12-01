//! Getting a group with bots (design D26), two ways in:
//!
//! - `lfg-keyword`: a human asks bots for a group out loud and by whisper. A stranger's command is
//!   refused with a reason; `need tank` / `need healer for <dungeon>` said near bots brings one bot
//!   of that role into the human's party with its "Joining as …" line (logged in near the human
//!   when no bot here fits); `inv` whispered to a free bot gets the human an invite from it.
//! - `meeting-stone-fill`: a human queues at a dungeon's meeting stone; level-fitting bots queue
//!   for the same dungeon and the queue groups them with the human; the bots then gather at the
//!   stone, and — the human having walked away — summon the human back to it.
//!
//! Both read the bots' why lines when something does not happen (D32/D33).

use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use benilla_protocol::messages;

use super::{Scenario, ScenarioCtx, ScenarioRun, Spot};
use crate::character::Faction;
use crate::human::Human;
use crate::inspect::Inspect;
use crate::mirror::Mirror;
use crate::path::{self, Pos};

pub const LFG_KEYWORD: Scenario = Scenario {
    name: "lfg-keyword",
    summary: "a human says `need tank` / `need healer for <dungeon>` and whispers `inv`: one fitting \
              bot per role joins with its line; a stranger's command is refused with a reason",
    run: run_keyword,
};

pub const MEETING_STONE_FILL: Scenario = Scenario {
    name: "meeting-stone-fill",
    summary: "a human queues at a meeting stone: bots fill the group, gather at the stone and \
              summon the human back to it",
    run: run_stone,
};

/// How long a role phrase may take to bring a bot in (a login on demand included).
const JOIN_TIMEOUT: Duration = Duration::from_secs(150);
/// How long the "Joining as" line may lag the join.
const LINE_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a newcomer's meet-up may take to show in its why line (a fight it was in, or a
/// death on the way and the run back, comes first).
const MEET_UP_SHOWS: Duration = Duration::from_secs(180);
/// How long a whispered command may take to be answered.
const REPLY_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the meeting-stone queue may take to group the human with bots.
const QUEUE_TIMEOUT: Duration = Duration::from_secs(420);
/// How long the grouped bots may take to gather at the stone.
const GATHER_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a summon may take to come once the human has left the stone (the summon delay is
/// `[playerbots.get_a_group] summon_after_secs`, 120 s by default, counted from the group forming).
const SUMMON_TIMEOUT: Duration = Duration::from_secs(300);
/// The stone is the nearest game object within this many yards of its spawn spot.
const STONE_PICK_YARDS: f32 = 6.0;
/// Within this many yards of the stone a member has gathered.
const GATHERED_YARDS: f32 = 25.0;
/// How far the human walks off before waiting for the summon.
const WALK_OFF_YARDS: f32 = 80.0;
/// The level the human plays at: inside both default stones' bands (17-26 / 17-24). A lower
/// character is levelled up for the run and back down after it.
const RUN_LEVEL: u32 = 20;
/// `PLAYER_FLAGS_GHOST`: the player released its spirit. upstream: Player.h `PlayerFlags`.
const PLAYER_FLAGS_GHOST: u32 = 0x10;
/// How long the human's own level change may take to show.
const LEVEL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a fresh login waits for a group list left over from an interrupted run.
const STALE_GROUP_WAIT: Duration = Duration::from_secs(5);

/// The refusal lines a stranger may get (`PlayerbotSecurity::CheckLevelFor`).
const REFUSALS: &[&str] = &[
    "Invite me to your group first",
    "You are too low level",
    "Your gearscore is too low",
    "I am in a queue for",
    "I am in a group with",
    "I am in a full group",
    "I am currently leading a group",
    "I'm kind of busy now",
];

/// Where the default runs stage: each side's Deadmines / Wailing Caverns meeting stone (levels
/// 17-26 / 17-24) and the dungeon it queues for.
const ALLIANCE_STONE: (Spot, &str) = (
    Spot {
        position: [-11_089.0, 1_561.0, 49.0],
        map: 0,
    },
    "Deadmines",
);
const HORDE_STONE: (Spot, &str) = (
    Spot {
        position: [-793.0, -2_136.0, 92.0],
        map: 1,
    },
    "Wailing Caverns",
);

fn run_keyword(ctx: ScenarioCtx) -> ScenarioRun {
    Box::pin(with_human(ctx, keyword))
}

fn run_stone(ctx: ScenarioCtx) -> ScenarioRun {
    Box::pin(with_human(ctx, stone))
}

/// Log the human in, run `body`, and always leave cleanly: bots told to leave, the group left, the
/// queue left, logged out.
pub(super) async fn with_human<F, Fut>(ctx: ScenarioCtx, body: F) -> anyhow::Result<()>
where
    F: FnOnce(ScenarioCtx, Human, Inspect) -> Fut,
    Fut: std::future::Future<Output = (Human, anyhow::Result<()>)>,
{
    let mut inspect = Inspect::connect(&ctx.inspect_endpoint).await?;
    inspect
        .list_bots()
        .await
        .context("reading the bot directory")?;
    let human = Human::login_or_create(&ctx.server, &ctx.account, &ctx.password, &ctx.character)
        .await
        .context("logging the human in")?;
    // A run that left the human dead (killed out in the field before the GM-mode walk) would
    // start the next one as a corpse, or a ghost (`PLAYER_FLAGS_GHOST`, health 1).
    let dead = |m: &Mirror| {
        m.self_fields.unit_health() == Some(0)
            || m.self_fields.player_flags() & PLAYER_FLAGS_GHOST != 0
    };
    if human.view(dead) {
        human.gm(".revive").await?;
        human
            .wait_for("the human's revive", LEVEL_TIMEOUT, |m| !dead(m))
            .await
            .context("reviving the human for the run")?;
    }
    let start_level = human.view(|m| m.self_fields.unit_level()).unwrap_or(1);
    let raised = RUN_LEVEL.saturating_sub(start_level);
    if raised > 0 {
        human.gm(&format!(".levelup {raised}")).await?;
        human
            .wait_for("the human's level-up", LEVEL_TIMEOUT, |m| {
                m.self_fields.unit_level() == Some(RUN_LEVEL)
            })
            .await
            .context("levelling the human up for the run")?;
    }
    // A run cut short (the harness killed, the client dropped) never reached the cleanup below and
    // leaves the human in last run's group: the next run's `need …` then meets "the requester's
    // group is full" from every bot. Leave it first; the group list comes in just after login.
    if human
        .wait_for("last run's group", STALE_GROUP_WAIT, |m| m.group.is_some())
        .await
        .is_ok()
    {
        tracing::info!("leaving last run's group");
        human
            .leave_group()
            .await
            .context("leaving last run's group")?;
    }
    let (human, outcome) = body(ctx, human, inspect).await;
    // The stone run walks off in GM mode; no run leaves it on.
    if let Err(err) = human.gm(".gm off").await {
        tracing::warn!(?err, "turning GM mode off at the end");
    }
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
    if let Err(err) = human.meeting_stone_leave().await {
        tracing::warn!(?err, "leaving the meeting-stone queue at the end");
    }
    if raised > 0
        && let Err(err) = human.gm(&format!(".levelup -{raised}")).await
    {
        tracing::warn!(?err, "levelling the human back down");
    }
    let logout = human.logout().await;
    outcome?;
    logout.context("logging the human out")?;
    Ok(())
}

fn stone_for(human: &Human, ctx: &ScenarioCtx) -> anyhow::Result<(Spot, &'static str)> {
    let faction = Faction::of_race_id(u32::from(human.view(|m| m.race)))
        .context("the human's race has no faction")?;
    let (spot, dungeon) = match faction {
        Faction::Alliance => ALLIANCE_STONE,
        Faction::Horde => HORDE_STONE,
    };
    Ok((ctx.spot.unwrap_or(spot), dungeon))
}

/// Names of the human's groupmates.
pub(super) fn party(m: &Mirror) -> Vec<String> {
    m.group.as_ref().map_or_else(Vec::new, |g| {
        g.members
            .iter()
            .filter(|member| member.guid != m.self_guid)
            .map(|member| member.name.clone())
            .collect()
    })
}

async fn keyword(ctx: ScenarioCtx, human: Human, inspect: Inspect) -> (Human, anyhow::Result<()>) {
    let outcome = keyword_steps(&ctx, &human, inspect).await;
    (human, outcome)
}

async fn keyword_steps(
    ctx: &ScenarioCtx,
    human: &Human,
    mut inspect: Inspect,
) -> anyhow::Result<()> {
    let (spot, dungeon) = stone_for(human, ctx)?;
    human
        .gm_teleport(spot.position, spot.map)
        .await
        .context("staging the human")?;
    let level = human.view(|m| m.self_fields.unit_level()).unwrap_or(0);
    tracing::info!(level, "staged; waiting for bots around the human");
    let free = wait_for_free_bot(human, &mut inspect, ctx.population_timeout).await?;

    tracing::info!(bot = %free, "picked a bot to whisper");
    // 1. A stranger's command is refused, with a reason (never silently). The scenario's human is a
    //    GM — `PlayerbotSecurity::LevelFor` trusts a GM with everything — so the stranger is a
    //    second, plain account, when one is given.
    stranger_is_refused(ctx, &free).await?;

    // 2. `inv` whispered to a free bot: it invites the human (who declines).
    human.whisper(&free, "inv").await?;
    human
        .wait_for("an invite from the bot", REPLY_TIMEOUT, |m| {
            m.pending_invite.is_some()
        })
        .await
        .context("`inv` brought no invite")?;
    let inviter = human.view(|m| m.pending_invite.clone()).unwrap_or_default();
    tracing::info!(%inviter, "`inv` invited the human");
    human.decline_invite().await?;

    // 3. `need tank` said aloud (a yell, so the bots around the human out of sight hear it): one
    //    tank joins with its line.
    let tank = say_need(human, &mut inspect, "need tank", None).await?;
    // 4. `need healer for <dungeon>`: a healer joins, and is bound for the dungeon's stone.
    let phrase = format!("need healer for {dungeon}");
    let healer = say_need(human, &mut inspect, &phrase, Some((dungeon, spot.position))).await?;
    let members = human.view(party);
    if members.len() != 2 {
        bail!("expected exactly the tank and the healer in the party, got {members:?}");
    }
    tracing::info!(%tank, %healer, "lfg-keyword PASSED");
    Ok(())
}

/// A plain (non-GM) player's `follow` whispered to `bot` draws a refusal line. Needs a second
/// account (`FAKEHUMAN_STRANGER_ACCOUNT` / `FAKEHUMAN_STRANGER_PASSWORD`, character
/// `FAKEHUMAN_STRANGER_CHARACTER`, default `Fakestranger`); without one the step is skipped.
async fn stranger_is_refused(ctx: &ScenarioCtx, bot: &str) -> anyhow::Result<()> {
    let (Ok(account), Ok(password)) = (
        std::env::var("FAKEHUMAN_STRANGER_ACCOUNT"),
        std::env::var("FAKEHUMAN_STRANGER_PASSWORD"),
    ) else {
        tracing::warn!(
            "no FAKEHUMAN_STRANGER_ACCOUNT: the stranger-refusal step is skipped (the GM human \
             is trusted with everything)"
        );
        return Ok(());
    };
    let mut spec = ctx.character.clone();
    spec.name =
        std::env::var("FAKEHUMAN_STRANGER_CHARACTER").unwrap_or_else(|_| "Fakestranger".to_owned());
    let stranger = Human::login_or_create(&ctx.server, &account, &password, &spec)
        .await
        .context("logging the stranger in")?;
    let cursor = stranger.view(Mirror::chat_cursor);
    stranger.whisper(bot, "follow").await?;
    let refusal = stranger
        .wait_for_chat("a refusal from the bot", cursor, REPLY_TIMEOUT, |l| {
            l.chat_type == messages::CHAT_MSG_WHISPER
                && REFUSALS.iter().any(|r| l.text.starts_with(r))
        })
        .await;
    let heard: Vec<String> = stranger.view(|m| {
        m.chat_since(cursor)
            .iter()
            .map(|l| l.text.clone())
            .collect()
    });
    let logout = stranger.logout().await;
    let refusal = refusal
        .with_context(|| format!("a stranger's `follow` drew no refusal; heard {heard:?}"))?;
    logout.context("logging the stranger out")?;
    tracing::info!(%bot, line = %refusal.text, "stranger refused with a reason");
    Ok(())
}

/// Say `phrase` and wait for one new groupmate and its "Joining as" whisper; when a dungeon is
/// named (with its stone's spot) the newcomer must meet at the stone: its why line shows it
/// heading for (or waiting at) the stone, or it has got there — a group all at the stone (the
/// human is staged at it) is gathered, and the bot follows its master again.
pub(super) async fn say_need(
    human: &Human,
    inspect: &mut Inspect,
    phrase: &str,
    dungeon: Option<(&str, Pos)>,
) -> anyhow::Result<String> {
    let before = human.view(party);
    let cursor = human.view(Mirror::chat_cursor);
    human.yell(phrase).await?;
    let joined = human
        .wait_for(&format!("a bot answering `{phrase}`"), JOIN_TIMEOUT, |m| {
            party(m).len() > before.len()
        })
        .await;
    if let Err(err) = joined {
        explain_all(inspect).await;
        return Err(err).context(format!("nobody answered `{phrase}`"));
    }
    let after = human.view(party);
    let newcomers: Vec<&String> = after.iter().filter(|n| !before.contains(n)).collect();
    if newcomers.len() != 1 {
        bail!(
            "`{phrase}` brought {} bots ({newcomers:?}), want exactly one",
            newcomers.len()
        );
    }
    let name = newcomers.first().map(|n| (*n).clone()).unwrap_or_default();
    let line = human
        .wait_for_chat("the Joining-as line", cursor, LINE_TIMEOUT, |l| {
            l.chat_type == messages::CHAT_MSG_WHISPER && l.text.starts_with("Joining as ")
        })
        .await
        .context("the bot joined without saying what as")?;
    tracing::info!(bot = %name, line = %line.text, %phrase, "a role phrase answered");
    if let Some((dungeon, at)) = dungeon {
        let bot = inspect
            .bot_named(&name)
            .await?
            .context("the newcomer is not in the bot directory")?;
        // A fight the bot was in when it joined comes first; the meet-up shows once it is over.
        let deadline = Instant::now() + MEET_UP_SHOWS;
        let mut last_why: Option<String> = None;
        loop {
            let why = inspect.why(bot.handle).await?;
            if why.contains("stone") {
                tracing::info!(bot = %name, why = %why, dungeon, "meet-up why line");
                break;
            }
            if last_why.as_deref() != Some(why.as_str()) {
                tracing::info!(bot = %name, why = %why, "the newcomer's why line");
                last_why = Some(why.clone());
            }
            let now = Instant::now();
            let arrived = human.view(|m| {
                m.unit_named(&name)
                    .is_some_and(|u| path::distance_2d(u.position(now), at) <= GATHERED_YARDS)
            });
            if arrived {
                tracing::info!(bot = %name, why = %why, dungeon, "met the group at the stone");
                break;
            }
            if Instant::now() >= deadline {
                bail!("{name} joined for {dungeon} but is not meeting at its stone: why = {why}");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    Ok(name)
}

/// The name of a bot on the human's map (a whisper reaches it at any distance).
async fn wait_for_free_bot(
    human: &Human,
    inspect: &mut Inspect,
    timeout: Duration,
) -> anyhow::Result<String> {
    let deadline = Instant::now() + timeout;
    let map = human.view(|m| m.map_id);
    loop {
        let bots = inspect.list_bots().await?;
        if let Some(bot) = bots.into_iter().find(|bot| bot.map_id == map) {
            return Ok(bot.name);
        }
        if Instant::now() >= deadline {
            bail!("no bot logged in on the human's map in {timeout:?}");
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

async fn stone(ctx: ScenarioCtx, human: Human, inspect: Inspect) -> (Human, anyhow::Result<()>) {
    let outcome = stone_steps(&ctx, &human, inspect).await;
    (human, outcome)
}

async fn stone_steps(ctx: &ScenarioCtx, human: &Human, mut inspect: Inspect) -> anyhow::Result<()> {
    let (spot, dungeon) = stone_for(human, ctx)?;
    human
        .gm_teleport(spot.position, spot.map)
        .await
        .context("staging the human at the stone")?;
    // The stone is a game object only the inspect plane names for us.
    // The inspect plane names no game object, so the stone is the nearest one at its spawn spot
    // (the human stands on it).
    let stone = inspect
        .entities_near(human.guid(), STONE_PICK_YARDS)
        .await?
        .into_iter()
        .filter(|entity| entity.kind == 2)
        .min_by(|a, b| a.distance.total_cmp(&b.distance))
        .with_context(|| {
            format!(
                "no game object within {STONE_PICK_YARDS} yards of the stone spot {:?}",
                spot.position
            )
        })?;
    human.meeting_stone_join(stone.guid).await?;
    // The server confirms the queue with `SMSG_MEETINGSTONE_SETQUEUE` (status 1, joined).
    human
        .wait_for("the queue's confirmation", REPLY_TIMEOUT, |m| {
            m.meeting_stone_queue
                .is_some_and(|(area, status)| area != 0 && status == 1)
        })
        .await
        .with_context(|| {
            format!(
                "game object {:#x} at {:.1} yards did not queue us; last queue state {:?}",
                stone.guid,
                stone.distance,
                human.view(|m| m.meeting_stone_queue)
            )
        })?;
    let area = human.view(|m| m.meeting_stone_queue.map_or(0, |(area, _)| area));
    tracing::info!(
        stone = stone.guid,
        area,
        dungeon,
        "queued at the meeting stone"
    );

    // The queue groups the human with level-fitting bots.
    let grouped = human
        .wait_for("bots to fill the group", QUEUE_TIMEOUT, |m| {
            party(m).len() >= 2
        })
        .await;
    if let Err(err) = grouped {
        explain_all(&mut inspect).await;
        return Err(err).context("the meeting-stone queue never grouped the human with bots");
    }
    let members = human.view(party);
    tracing::info!(?members, "the queue grouped the human");

    // The bots gather at the stone.
    let at: Pos = spot.position;
    let gathered = human
        .wait_for("the bots to gather at the stone", GATHER_TIMEOUT, |m| {
            let now = Instant::now();
            party(m).iter().all(|name| {
                m.unit_named(name)
                    .is_some_and(|u| path::distance_2d(u.position(now), at) <= GATHERED_YARDS)
            })
        })
        .await;
    if let Err(err) = gathered {
        // Where this client sees each groupmate (a bot the client holds at a stale spot reads as
        // not gathered however near the server has it).
        human.view(|m| {
            let now = Instant::now();
            for name in party(m) {
                match m.unit_named(&name) {
                    Some(u) => tracing::warn!(
                        member = %name,
                        seen_at = ?u.position(now),
                        last = ?u.last_position,
                        spline = u.spline.is_some(),
                        yards = path::distance_2d(u.position(now), at),
                        "groupmate as the client sees it"
                    ),
                    None => tracing::warn!(member = %name, "groupmate not in the client's view"),
                }
            }
        });
        explain_all(&mut inspect).await;
        return Err(err).context("the grouped bots never gathered at the meeting stone");
    }
    tracing::info!("the bots gathered at the stone");

    // Walk off; once the summon delay has run, the bot at the stone summons the human back. The
    // walk is made in GM mode: the human never fights, and round a dungeon's stone (Moonbrook's
    // Defias, the Barrens' raptors) the walk drew mobs that killed it — and a summon is not
    // accepted in combat (upstream `HandleSummonResponseOpcode`), so the live run's accepted
    // summon never landed. GM mode keeps it out of combat; its group, selection and the summon
    // are untouched.
    let offered = human.view(|m| m.summons_offered);
    human.gm(".gm on").await?;
    human
        .walk_forward(WALK_OFF_YARDS)
        .await
        .context("walking away from the stone")?;
    let summoned = human
        .wait_for("a summon to the stone", SUMMON_TIMEOUT, |m| {
            m.summons_offered > offered
        })
        .await;
    if let Err(err) = summoned {
        explain_all(&mut inspect).await;
        return Err(err).context("no bot summoned the human back to the stone");
    }
    let teleports = human.view(|m| m.teleports);
    human.accept_summon().await?;
    human
        .wait_for("the summon to land", Duration::from_secs(30), |m| {
            m.teleports > teleports && path::distance_2d(m.position, at) <= GATHERED_YARDS
        })
        .await
        .context("the accepted summon did not bring the human to the stone")?;
    tracing::info!("meeting-stone-fill PASSED");
    Ok(())
}

/// Log every bot's why line (the failure's explanation).
pub(super) async fn explain_all(inspect: &mut Inspect) {
    match inspect.list_bots().await {
        Ok(bots) => {
            for bot in bots {
                tracing::warn!(bot = %bot.name, why = %bot.why, "why");
            }
        }
        Err(err) => tracing::warn!(?err, "reading the bot directory to explain the failure"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refusal_lines_match_the_bots_wording() {
        assert!(
            REFUSALS
                .iter()
                .any(|r| "Invite me to your group first".starts_with(r))
        );
        assert!(
            REFUSALS.iter().any(
                |r| "You are too low level: |cffff000015|cffffffff/|cff00ff0020".starts_with(r)
            )
        );
    }
}
