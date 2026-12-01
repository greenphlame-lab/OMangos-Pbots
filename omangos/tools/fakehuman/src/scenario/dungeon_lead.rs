//! `dungeon-lead` (design §16 D27): a level-20 human gets a bot tank, healer and two DPS with the
//! get-a-group words for the Deadmines, walks in, summons them in, and says yes to the bot tank's "Want me to lead?".
//! The run then asserts the tank leads the route: it pulls pack after pack, the packs it heads for
//! (its why line) only ever move forward along the route, and it never pulls while anyone in the
//! group is still fighting — no chained pulls. The human follows the tank, out of the fights
//! (GM mode keeps it from being hit; it still counts as a member who must be near and ready).
//!
//! It passes once the tank leads on past route pack `expect_objective_kills` that way (the
//! `wild-questing` count option, reused; at least the third) or says the route is cleared — the
//! Deadmines' last pack is Edwin `VanCleef`, so a cleared route is `VanCleef` dead. Each boss pull
//! is logged when it comes, and a cleared route logs the tally of the bosses pulled.
//!
//! While the bot leads it also asserts the run a new player should see: the healer heals (at least
//! [`MIN_HEALS`] heals) and rezzes the dead it was up to rez; nobody dies with the healer alive, in
//! range and in mana; no follower follows the human (its why line) — the leader is the one master;
//! no member but the tank starts a fight; and no wait stands past [`UNEXPLAINED_WAIT`] without the
//! leader having said why in party chat. It closes with a tally: seconds standing per pack and what
//! for, the heals and rezzes, the deaths, the pulls and the time to each boss.
//!
//! Every run is a fresh instance: the human drops its Deadmines bind before it goes in (the group
//! is new each run, so the copy entered is the human's own, `GetBoundInstanceSaveForSelfOrGroup`).
//! A failure logs every bot's why line (D32/D33).

use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use benilla_protocol::messages;

use super::get_a_group::{explain_all, party, say_need, with_human};
use super::{Scenario, ScenarioCtx, ScenarioRun};
use crate::human::Human;
use crate::inspect::{Inspect, why_line};
use crate::mirror::Mirror;
use crate::path::{self, Pos};

pub const DUNGEON_LEAD: Scenario = Scenario {
    name: "dungeon-lead",
    summary: "a level-20 human gets a bot tank, healer and 2 DPS, enters the Deadmines and says yes \
              to \"Want me to lead?\": the tank clears pack after pack in route order, never \
              chaining a pull",
    run: run_lead,
};

/// The Deadmines entrance trigger (`areatrigger_teleport` 78, map 0 → 36) and the `game_tele`
/// spot standing on it.
const ENTRANCE_TRIGGER: u32 = 78;
const ENTRANCE_TELE: &str = "TheDeadmines";
/// The instance map.
const DEADMINES: u32 = 36;
/// The words that bring the group in, one bot each. They name the dungeon, so the bots answering
/// fit its meeting stone's band (and, with `[playerbots.get_a_group] dungeon_band_top`, come at its
/// top) — the call for a group to carry the human through it.
const NEEDS: [&str; 4] = [
    "need tank for Deadmines",
    "need healer for Deadmines",
    "need dps for Deadmines",
    "need dps for Deadmines",
];
/// How long the four bots get to gather round the human inside.
const GATHER_TIMEOUT: Duration = Duration::from_secs(300);
/// How long one `summon` is waited on before the human says it again.
const SUMMON_AGAIN: Duration = Duration::from_secs(20);
/// Within this many yards of the human a groupmate has gathered.
const GATHERED_YARDS: f32 = 30.0;
/// How long the zone-in may take, the bots following through the door included.
const ZONE_IN_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the tank may take to ask.
const OFFER_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the whole run may go on: the whole route (136 steps) took about an hour live.
const RUN_TIMEOUT: Duration = Duration::from_secs(7_200);
/// The Deadmines' bosses, in route order (`dungeon_route/routes/deadmines.toml`).
const BOSSES: [&str; 7] = [
    "Rhahk'Zor",
    "Sneed's Shredder",
    "Gilnid",
    "Mr. Smite",
    "Cookie",
    "Captain Greenskin",
    "Edwin VanCleef",
];
/// The human keeps within this many yards of the tank.
const FOLLOW_YARDS: f32 = 8.0;
/// Farther than this behind the tank (a straight walk that hung on the mine's walls and ramps, or a
/// fall), the human — a GM — catches up with `.appear` instead of walking.
const APPEAR_YARDS: f32 = 30.0;
/// A catch-up walk that has not ended in this long is given up for this poll.
const WALK_TIMEOUT: Duration = Duration::from_secs(10);
/// From the human's "yes" to the first pull at most: the walk from the entrance to pack 1 (about
/// 40 yards in the Deadmines, under 10 s), a ready check and the pull. A group that stands at the
/// door before it starts fails here.
const START_BUDGET: Duration = Duration::from_secs(60);
/// The packs a passing run must see pulled when `expect_objective_kills` is not set higher.
const MIN_PACKS: usize = 3;
/// `UNIT_FLAG_IN_COMBAT`. upstream: `UnitDefines.h` `UnitFlags`.
const UNIT_FLAG_IN_COMBAT: u32 = 0x0008_0000;

fn run_lead(ctx: ScenarioCtx) -> ScenarioRun {
    Box::pin(with_human(ctx, lead))
}

async fn lead(ctx: ScenarioCtx, human: Human, inspect: Inspect) -> (Human, anyhow::Result<()>) {
    let outcome = lead_steps(&ctx, &human, inspect).await;
    // Say in party chat that the run is over and why, before the human logs out and the group
    // goes with it: a spectator otherwise sees bots drop to their solo trees for no reason.
    let verdict = match &outcome {
        Ok(()) => "passed".to_owned(),
        Err(err) => format!("failed: {err:#}"),
    };
    let line: String = format!("[test run over: {verdict}] Logging out; the group disbands.")
        .chars()
        .take(250)
        .collect();
    if let Err(err) = human.party(&line).await {
        tracing::warn!(%err, "could not say the run is over");
    }
    tracing::info!(%verdict, "the run is over; the human logs out and the group disbands");
    (human, outcome)
}

/// Whether the client sees `name` (a groupmate) in combat.
fn in_combat(m: &Mirror, name: &str) -> bool {
    m.unit_named(name)
        .is_some_and(|u| u.fields.unit_flags() & UNIT_FLAG_IN_COMBAT != 0)
}

/// The pack number in a leader's why line ("Leading the run to pack 3 — …").
fn pack_in(why: &str) -> Option<u32> {
    let rest = why.split("Leading the run to pack ").nth(1)?;
    rest.split_whitespace().next()?.parse().ok()
}

async fn lead_steps(ctx: &ScenarioCtx, human: &Human, mut inspect: Inspect) -> anyhow::Result<()> {
    human
        .gm_tele(ENTRANCE_TELE)
        .await
        .context("staging the human at the Deadmines entrance")?;
    // A fresh instance each run: last run's copy (its packs dead, its doors open) is the human's
    // bind until dropped. Nothing is selected yet, so the bind dropped is the human's own.
    human.gm(&format!(".instance unbind {DEADMINES}")).await?;
    // The human never fights: it follows the tank and is counted, but is not what the run tests.
    human.gm(".gm on").await?;
    let mut members = Vec::new();
    for phrase in NEEDS {
        members.push(say_need(human, &mut inspect, phrase, None).await?);
    }
    let tank = members.first().cloned().unwrap_or_default();
    tracing::info!(?members, %tank, "the group is made");
    // In first, then call the group in: a bot that answered from across the zone (or the next one)
    // would walk for minutes through Westfall's Defias to get here, so the group is called in the
    // way players call their bots in: `summon` in party chat (`SummonAction`) — from inside, which
    // also ends the meet-up the dungeon's name started (the group has gone in). The human is a GM,
    // so the summon is free.
    let cursor = human.view(Mirror::chat_cursor);
    human.enter_area_trigger(ENTRANCE_TRIGGER).await?;
    human
        .wait_for("the human in the Deadmines", ZONE_IN_TIMEOUT, |m| {
            m.map_id == DEADMINES
        })
        .await
        .context("the entrance did not take the human in")?;
    let at = human.position();
    // A bot in a fight is not summoned (`SummonAction` refuses one in combat), so the call is
    // repeated until the whole group is in, as a player repeats it.
    let deadline = Instant::now() + GATHER_TIMEOUT;
    let gathered = loop {
        human.party("summon").await?;
        let waited = human
            .wait_for("the group to gather inside", SUMMON_AGAIN, |m| {
                let now = Instant::now();
                // Gathered and out of any fight: a bot summoned out of a fight carries it along.
                party(m).iter().all(|name| {
                    m.unit_named(name)
                        .is_some_and(|u| path::distance_2d(u.position(now), at) <= GATHERED_YARDS)
                        && !in_combat(m, name)
                })
            })
            .await;
        if waited.is_ok() || Instant::now() >= deadline {
            break waited;
        }
    };
    if let Err(err) = gathered {
        explain_all(&mut inspect).await;
        return Err(err).context("the group never gathered inside the Deadmines");
    }

    let mut bots: Vec<(String, u64)> = Vec::new();
    for name in &members {
        let bot = inspect
            .bot_named(name)
            .await?
            .with_context(|| format!("{name} is not in the bot directory"))?;
        bots.push((name.clone(), bot.handle));
    }
    // Scenario-only GM help, for speed (the user's exception): the human clears Resurrection
    // Sickness off its own group's members, so a bot that answered fresh from a spirit healer does
    // not stand the run for ten minutes. A real player gets no such help; the need never picks a
    // sick bot in the first place.
    clear_sickness(human, &bots).await?;
    let offer = human
        .wait_for_chat("the tank's offer to lead", cursor, OFFER_TIMEOUT, |l| {
            l.chat_type == messages::CHAT_MSG_PARTY && l.text.starts_with("Want me to lead?")
        })
        .await;
    let offer = match offer {
        Ok(line) => line,
        Err(err) => {
            explain_all(&mut inspect).await;
            return Err(err).context("the bot tank never offered to lead");
        }
    };
    tracing::info!(from = ?offer.sender_name, "the tank offered to lead");
    let cursor = human.view(Mirror::chat_cursor);
    human.party("yes").await?;

    // `NEEDS` asks for the healer second.
    let healer = members.get(1).cloned().unwrap_or_default();
    let healer_bot = bots
        .iter()
        .find(|(name, _)| *name == healer)
        .map(|&(_, handle)| handle)
        .context("the healer is not in the group")?;
    let mut casts = inspect.watch_casts(healer_bot).await?;
    let mut dead_before: Vec<String> = Vec::new();
    let mut tally = RunTally::default();
    let started = Instant::now();
    let mut first_pull: Option<Duration> = None;
    let mut boss_pulls: Vec<(&'static str, Duration)> = Vec::new();
    let want = ctx.expect_objective_kills.max(MIN_PACKS);
    let deadline = Instant::now() + RUN_TIMEOUT;
    let mut seen_lines = cursor;
    let mut pulls: Vec<String> = Vec::new();
    let mut packs: Vec<u32> = Vec::new();
    let mut last_why = String::new();
    // Who was fighting at the previous poll. A pull is chained when it was said while a fight was
    // still on — read from the poll BEFORE the line arrived: by the time the line is read (up to a
    // second later) the pull's own fight has started, and a tank that walks in to body-pull is in
    // combat with the pulled mob at once.
    let mut fighting_before: Vec<String> = Vec::new();
    // Who the server had in combat at the last poll (the bots' own vitals). The client's
    // `UNIT_FLAG_IN_COMBAT` can outlive a fight it was not told the end of (live r13-run6: two
    // bots read "in combat" to the human for two minutes after their fight, at full health, on
    // their World trees), so a chained pull needs the server to agree.
    let mut server_fighting: Vec<String> = Vec::new();
    loop {
        // Keep up with the tank (the leader waits for anyone trailing).
        let tank_at: Option<Pos> = human.view(|m| {
            let now = Instant::now();
            m.unit_named(&tank).map(|u| u.position(now))
        });
        // Every step of it is bounded: a walk that has not ended (one that ran into a wall, or the
        // session busy with it) must not hold the run (live r13-run8: the harness stopped at pack
        // 31 for good, the tank "Waiting for Fakehuman to catch up"). A walk cut off is halted, so
        // the next command — the `.appear` — is not queued behind it.
        if let Some(tank_at) = tank_at {
            let gap = path::distance_2d(human.position(), tank_at);
            if gap > APPEAR_YARDS {
                if tokio::time::timeout(WALK_TIMEOUT, human.stop())
                    .await
                    .is_err()
                {
                    tracing::warn!("a walk before the .appear did not halt");
                }
                match tokio::time::timeout(WALK_TIMEOUT, human.gm(&format!(".appear {tank}"))).await
                {
                    Ok(appeared) => appeared?,
                    Err(_) => tracing::warn!(%tank, "the .appear to the tank did not return"),
                }
            } else if gap > FOLLOW_YARDS {
                match tokio::time::timeout(WALK_TIMEOUT, human.move_to(tank_at)).await {
                    Ok(walked) => {
                        walked?;
                    }
                    Err(_) => {
                        if tokio::time::timeout(WALK_TIMEOUT, human.stop())
                            .await
                            .is_err()
                        {
                            tracing::warn!("a cut-off walk did not halt");
                        }
                    }
                }
            }
        }

        // Each "Pulling …" the tank says must come with nobody in a fight.
        let (lines, next_cursor, fighting) = human.view(|m| {
            let lines: Vec<String> = m
                .chat_since(seen_lines)
                .iter()
                .filter(|l| l.chat_type == messages::CHAT_MSG_PARTY)
                .map(|l| l.text.clone())
                .collect();
            let fighting: Vec<String> = party(m)
                .into_iter()
                .filter(|name| in_combat(m, name))
                .collect();
            (lines, m.chat_cursor(), fighting)
        });
        seen_lines = next_cursor;
        // The group must hold for the whole run: a member gone from it (left, kicked, disbanded)
        // ends the run at once.
        let in_group = human.view(party);
        if let Some(gone) = members.iter().find(|name| !in_group.contains(name)) {
            explain_all(&mut inspect).await;
            tally.report();
            bail!("{gone} is no longer in the group (group now {in_group:?})");
        }
        let still_fighting: Vec<String> = fighting_before
            .iter()
            .filter(|name| fighting.contains(name) && server_fighting.contains(name))
            .cloned()
            .collect();
        let stale: Vec<&String> = fighting
            .iter()
            .filter(|name| !server_fighting.contains(name))
            .collect();
        if !stale.is_empty() && !server_fighting.is_empty() {
            tracing::debug!(
                ?stale,
                "the client shows them in combat, the server does not"
            );
        }
        fighting_before = fighting;
        let polled = Instant::now();
        while let Ok(spell) = casts.try_recv() {
            tally.cast(&spell);
        }
        for line in lines {
            if !line.contains('\t') {
                tally.said.push(polled);
            }
            if line.starts_with("Pulling ") && first_pull.is_none() {
                let took = started.elapsed();
                tracing::info!(secs = took.as_secs(), "from yes to the first pull");
                first_pull = Some(took);
            }
            if line.starts_with("Pulling ") {
                if !still_fighting.is_empty() {
                    explain_all(&mut inspect).await;
                    bail!("a chained pull: `{line}` while {still_fighting:?} were still fighting");
                }
                if let Some(boss) = BOSSES.iter().find(|b| line == format!("Pulling {b}.")) {
                    tracing::info!(%boss, n = pulls.len() + 1, "a boss pull");
                    boss_pulls.push((boss, started.elapsed()));
                }
                tracing::info!(%line, n = pulls.len() + 1, "a pull");
                pulls.push(line);
            } else if line.contains("route cleared") {
                let bosses = bosses_pulled(&pulls);
                tracing::info!(?pulls, ?packs, ?bosses, "the tank cleared the route");
                if pulls.len() < MIN_PACKS {
                    bail!(
                        "the route ended after only {} pulls: {pulls:?}",
                        pulls.len()
                    );
                }
                return close_run(&tally, &pulls, &boss_pulls, started);
            } else {
                tracing::info!(%line, "party");
            }
        }

        if first_pull.is_none() && started.elapsed() > START_BUDGET {
            explain_all(&mut inspect).await;
            tally.report();
            bail!("no pull within {START_BUDGET:?} of the yes: the group stood at the door");
        }
        // Everyone as the run sees them: the why lines, alive, fighting, mana, where.
        let mut seen = Vec::new();
        for (name, handle) in &bots {
            let snapshot =
                tokio::time::timeout(INSPECT_TIMEOUT, inspect.brain(*handle, BRAIN_SECTIONS))
                    .await
                    .context("the world stopped answering inspection (wedged)")??;
            let vitals = snapshot.vitals.unwrap_or_default();
            let mana_pct = if vitals.power_type == 0 && vitals.max_power > 0 {
                vitals.power * 100 / vitals.max_power
            } else {
                100
            };
            seen.push(Seen {
                name: name.clone(),
                why: why_line(*handle, snapshot).unwrap_or_default(),
                alive: vitals.alive,
                in_combat: vitals.in_combat,
                mana_pct,
                at: [vitals.x, vitals.y, vitals.z],
            });
        }
        // A member counts as fighting when the server has it in combat AND its brain is in a fight
        // (the combat tree: "Fighting …", "Holding off …", "In combat …", or its own "Pulling …").
        // A combat flag on a bot standing on its World tree with no fight is the linger the leader
        // pulls through after 10 s by design (lead.rs `COMBAT_LINGER_MAX_MS`; live r13-run7: the
        // tank and a dps read in combat for 17 s after their last kill, eating, at full health);
        // it is tallied, not failed.
        server_fighting = seen
            .iter()
            .filter(|m| m.in_combat && in_a_fight(&m.why))
            .map(|m| m.name.clone())
            .collect();
        for m in seen.iter().filter(|m| m.in_combat && !in_a_fight(&m.why)) {
            tally.lingered.insert(m.name.clone());
        }
        let Some(leader_at) = seen.iter().position(|m| m.name == tank) else {
            bail!("the tank left the group");
        };
        let leader = seen.remove(leader_at);
        tally.poll(polled, &leader, &seen, human.name(), &healer);
        // A member back on its feet (a rez, the run back in) may carry Resurrection Sickness.
        let revived: Vec<(String, u64)> = std::iter::once(&leader)
            .chain(&seen)
            .filter(|m| m.alive && dead_before.contains(&m.name))
            .filter_map(|m| bots.iter().find(|(name, _)| *name == m.name).cloned())
            .collect();
        if !revived.is_empty() {
            clear_sickness(human, &revived).await?;
        }
        dead_before = std::iter::once(&leader)
            .chain(&seen)
            .filter(|m| !m.alive)
            .map(|m| m.name.clone())
            .collect();
        if let Some(failure) = tally.verdict(polled) {
            explain_all(&mut inspect).await;
            tally.report();
            bail!("{failure}");
        }

        // The packs the tank heads for only ever move forward along the route.
        let why = leader.why.clone();
        if why != last_why {
            tracing::info!(%why, "the tank's why line");
            last_why.clone_from(&why);
        }
        if let Some(pack) = pack_in(&why)
            && packs.last() != Some(&pack)
        {
            if packs.contains(&pack) {
                explain_all(&mut inspect).await;
                bail!("the tank went back to pack {pack} after {packs:?}");
            }
            packs.push(pack);
        }

        // Passed once the tank leads on past pack `want` — the route's packs, not its pull lines:
        // a pull that never lands is re-ordered, and each order is a fresh "Pulling …" (live R11:
        // 25 lines for one Miner a paladin never reached).
        let led_past = packs
            .last()
            .is_some_and(|&p| usize::try_from(p).is_ok_and(|p| p > want));
        if led_past {
            tracing::info!(?pulls, ?packs, "led past the goal pack");
            return close_run(&tally, &pulls, &boss_pulls, started);
        }
        if Instant::now() >= deadline {
            explain_all(&mut inspect).await;
            tally.report();
            bail!(
                "not past pack {want} in {RUN_TIMEOUT:?}: {} pulls {pulls:?}; packs {packs:?}",
                pulls.len()
            );
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// How long one bot's brain read may take: a world whose maps stopped answering would otherwise
/// hang the run silently (live R13 run14: 33 minutes of nothing, read off a core dump).
const INSPECT_TIMEOUT: Duration = Duration::from_secs(20);

/// The spirit healer's Resurrection Sickness. upstream: `SPELL_ID_PASSIVE_RESURRECTION_SICKNESS`.
const RESURRECTION_SICKNESS: u32 = 15_007;

/// Clear Resurrection Sickness off each of `bots` (the human's own groupmates): select it, GM
/// `.unaura`. Logged, as the run's one GM help to its bots.
async fn clear_sickness(human: &Human, bots: &[(String, u64)]) -> anyhow::Result<()> {
    for (name, handle) in bots {
        human.target(*handle).await?;
        human
            .gm(&format!(".unaura {RESURRECTION_SICKNESS}"))
            .await?;
        tracing::info!(%name, "GM help: cleared any resurrection sickness off a groupmate");
    }
    human.target(0).await?;
    Ok(())
}

/// Whether a why line is a bot's fight: its combat tree, or its own pull going out.
fn in_a_fight(why: &str) -> bool {
    ["Fighting ", "Holding off ", "In combat", "Pulling "]
        .iter()
        .any(|head| why.starts_with(head))
}

/// The brain sections a poll reads: the why line and the vitals.
const BRAIN_SECTIONS: u32 =
    admin_proto::BotSection::Fsm as u32 | admin_proto::BotSection::Vitals as u32;

/// The end of a run that reached its goal: the tally, then its closing assertions.
fn close_run(
    tally: &RunTally,
    pulls: &[String],
    boss_pulls: &[(&'static str, Duration)],
    started: Instant,
) -> anyhow::Result<()> {
    tally.report();
    for (boss, at) in boss_pulls {
        tracing::info!(%boss, at_s = at.as_secs(), "time to the boss pull");
    }
    tracing::info!(
        total_s = started.elapsed().as_secs(),
        pulls = pulls.len(),
        "the run"
    );
    if let Some(failure) = tally.closing_verdict() {
        bail!("{failure}");
    }
    tracing::info!("dungeon-lead PASSED");
    Ok(())
}

/// The bosses a run's pull lines name, in route order.
fn bosses_pulled(pulls: &[String]) -> Vec<&'static str> {
    BOSSES
        .into_iter()
        .filter(|b| pulls.iter().any(|l| *l == format!("Pulling {b}.")))
        .collect()
}

/// The heals the run counts: every direct heal of the healer classes in 1.12 (a shield or a buff
/// is no heal).
const HEALS: [&str; 10] = [
    "Lesser Heal",
    "Heal",
    "Greater Heal",
    "Flash Heal",
    "Renew",
    "Holy Light",
    "Flash of Light",
    "Healing Touch",
    "Rejuvenation",
    "Healing Wave",
];
/// The rezzes: a priest's, a paladin's, a shaman's, a druid's battle rez.
const REZZES: [&str; 4] = ["Resurrection", "Redemption", "Ancestral Spirit", "Rebirth"];
/// A run that passes must have seen the healer heal at least this often.
const MIN_HEALS: u32 = 3;
/// The longest a wait may stand without the leader having said why in party chat.
const UNEXPLAINED_WAIT: Duration = Duration::from_secs(20);
/// A party line said this soon before a wait began counts as its explanation (the line goes out
/// with the order, the why line is read up to a second later).
const EXPLAINED_BEFORE: Duration = Duration::from_secs(3);
/// A healer this far or nearer from a dying member, alive and above [`HEALER_LOW_MANA_PCT`] mana,
/// could have healed it.
const HEAL_RANGE: f32 = 40.0;
const HEALER_LOW_MANA_PCT: u32 = 20;
/// A death is a measurement, not a stop: the group gets this long, every member down, to run back
/// and get on its feet before the wipe fails the run.
const WIPE_RECOVERY: Duration = Duration::from_mins(8);

/// One groupmate as the run's poll saw it.
#[derive(Debug, Clone, Default)]
struct Seen {
    name: String,
    why: String,
    alive: bool,
    in_combat: bool,
    mana_pct: u32,
    at: Pos,
}

/// The standing wait a leader's why line names: `(pack, reason)` for "Leading the run to pack N —
/// <reason>", unless the reason is a walk, the pull going out, or a `wait` it was told.
fn standing_wait(why: &str) -> Option<(u32, String)> {
    let rest = why.strip_prefix("Leading the run to pack ")?;
    let (pack, reason) = rest.split_once(" — ")?;
    let reason = reason.split(" — ").next().unwrap_or(reason).trim();
    if reason.starts_with("walking") || reason.starts_with("pulling") || reason.starts_with("held")
    {
        return None;
    }
    Some((pack.trim().parse().ok()?, reason.to_owned()))
}

/// A wait's kind with any member handle cut out, so a wait on one member is one wait however its
/// numbers move.
fn wait_kind(reason: &str) -> String {
    reason
        .split_whitespace()
        .map(|w| if w.starts_with("0x") { "X" } else { w })
        .filter(|w| !w.ends_with("ms"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// What the run saw, for its assertions and its closing report.
#[derive(Debug, Default)]
struct RunTally {
    heals: u32,
    rezzes: u32,
    /// `(member, the healer could have saved it, the healer was up to rez it)` per death.
    deaths: Vec<(String, bool, bool)>,
    /// Members that followed the human while a bot led.
    followed_human: Vec<String>,
    /// Non-tank members that started a fight while nobody, the tank included, was fighting.
    ninja: Vec<String>,
    /// Non-tank members a mob came for while nobody was fighting (they defended themselves).
    jumped: Vec<String>,
    /// Members whose combat flag outlived their fight (World tree, no fight, flagged in combat).
    lingered: std::collections::BTreeSet<String>,
    /// The leader's current standing wait: kind, pack, since, explained.
    wait: Option<(String, u32, Instant, bool)>,
    /// A wait that stood past [`UNEXPLAINED_WAIT`] unexplained.
    unexplained: Vec<String>,
    /// Seconds standing per pack, by wait kind.
    standing: std::collections::BTreeMap<u32, std::collections::BTreeMap<String, f32>>,
    /// When the leader's party lines arrived.
    said: Vec<Instant>,
    last_poll: Option<Instant>,
    /// The leader has given its first order: the run is led from here on.
    led: bool,
    fighting_before: bool,
    alive_before: std::collections::BTreeMap<String, bool>,
    /// Since when every member has been down, while they all are.
    wiped_since: Option<Instant>,
    /// The wipes: every member down at once.
    wipes: u32,
}

impl RunTally {
    fn cast(&mut self, spell: &str) {
        if HEALS.contains(&spell) {
            self.heals += 1;
        } else if REZZES.contains(&spell) {
            self.rezzes += 1;
        }
    }

    /// One poll: the leader's why line, every member as seen, the human's name and who heals.
    fn poll(&mut self, now: Instant, leader: &Seen, members: &[Seen], human: &str, healer: &str) {
        let dt = self
            .last_poll
            .map_or(0.0, |was| now.saturating_duration_since(was).as_secs_f32());
        self.last_poll = Some(now);
        // Standing, and its explanation.
        match standing_wait(&leader.why) {
            Some((pack, reason)) => {
                let kind = wait_kind(&reason);
                *self
                    .standing
                    .entry(pack)
                    .or_default()
                    .entry(kind.clone())
                    .or_default() += dt;
                let same = self
                    .wait
                    .as_ref()
                    .is_some_and(|(k, p, _, _)| *k == kind && *p == pack);
                if !same {
                    self.wait = Some((kind, pack, now, false));
                }
                if let Some((kind, pack, since, explained)) = self.wait.as_mut() {
                    let from = since.checked_sub(EXPLAINED_BEFORE).unwrap_or(*since);
                    *explained |= self.said.iter().any(|&t| t >= from);
                    if !*explained && now.saturating_duration_since(*since) > UNEXPLAINED_WAIT {
                        self.unexplained.push(format!("pack {pack}: {kind}"));
                        *explained = true;
                    }
                }
            }
            None => self.wait = None,
        }
        // Nobody follows the human while a bot leads — from the leader's first order on (the
        // "yes" takes a tick or two to reach it).
        self.led |= leader.why.starts_with("Leading the run");
        let following = format!("Following {human} ");
        for m in members {
            if self.led
                && m.alive
                && m.why.starts_with(&following)
                && !self.followed_human.contains(&m.name)
            {
                self.followed_human.push(m.name.clone());
            }
        }
        // A fight a non-tank member started with nobody else fighting.
        let fighting = leader.in_combat || members.iter().any(|m| m.in_combat);
        // The leader's own pull (its why line "Pulling …") starts the fight it is pulling, whoever
        // the pulled mob reaches first.
        let pulling = leader.why.starts_with("Pulling ");
        if !self.fighting_before && !leader.in_combat && !pulling {
            for m in members.iter().filter(|m| m.in_combat) {
                // Only a member fighting by its own choice pulled ("Fighting …" for any reason but
                // defending). One a mob came for ("defending itself / a groupmate": a patrol, or it
                // stood in a pack's reach), or one still on its World tree when the flag came up
                // (live r13-run9: a rogue "Following Irini" the second an Evoker reached him) did
                // not; it is counted, not failed.
                if m.why.starts_with("Fighting ") && !m.why.contains("defending") {
                    self.ninja.push(m.name.clone());
                } else {
                    self.jumped.push(m.name.clone());
                }
            }
        }
        self.fighting_before = fighting;
        // Deaths, and whether the healer could have saved each.
        let healer_seen = std::iter::once(leader)
            .chain(members)
            .find(|m| m.name == healer);
        let all_down = std::iter::once(leader).chain(members).all(|m| !m.alive);
        match (all_down, self.wiped_since) {
            (true, None) => {
                self.wiped_since = Some(now);
                self.wipes += 1;
            }
            (false, Some(_)) => self.wiped_since = None,
            _ => {}
        }
        for m in std::iter::once(leader).chain(members) {
            let was = self.alive_before.insert(m.name.clone(), m.alive);
            if was == Some(true) && !m.alive {
                let up = m.name != healer && healer_seen.is_some_and(|h| h.alive);
                let savable = up
                    && healer_seen.is_some_and(|h| {
                        h.mana_pct > HEALER_LOW_MANA_PCT
                            && path::distance_2d(h.at, m.at) <= HEAL_RANGE
                    });
                self.deaths.push((m.name.clone(), savable, up));
            }
        }
    }

    /// Why the run stops failed, or `None`. A death does not stop it — it is counted, and the group
    /// recovers (a rez, or the run back) — only a wipe that stays down past [`WIPE_RECOVERY`] does.
    fn verdict(&self, now: Instant) -> Option<String> {
        if let Some(since) = self.wiped_since
            && now.saturating_duration_since(since) > WIPE_RECOVERY
        {
            return Some(format!(
                "a wipe that never recovered: everyone down for {WIPE_RECOVERY:?}"
            ));
        }
        if !self.followed_human.is_empty() {
            return Some(format!(
                "followed the human while a bot led: {:?}",
                self.followed_human
            ));
        }
        if !self.ninja.is_empty() {
            return Some(format!("a non-tank pulled: {:?}", self.ninja));
        }
        if !self.unexplained.is_empty() {
            return Some(format!(
                "waits over {UNEXPLAINED_WAIT:?} with no word in party chat: {:?}",
                self.unexplained
            ));
        }
        None
    }

    /// Why a run that reached its goal still fails: a member died beside a healer that was up, in
    /// range and in mana, the healer never healed, or a death it could have rezzed went unrezzed.
    fn closing_verdict(&self) -> Option<String> {
        let savable: Vec<&str> = self
            .deaths
            .iter()
            .filter(|(_, s, _)| *s)
            .map(|(n, _, _)| n.as_str())
            .collect();
        if !savable.is_empty() {
            return Some(format!(
                "died with the healer alive, in range and in mana: {savable:?}"
            ));
        }
        if self.heals < MIN_HEALS {
            return Some(format!(
                "the healer cast {} heals (at least {MIN_HEALS} wanted)",
                self.heals
            ));
        }
        let rezzable = self.deaths.iter().filter(|(_, _, up)| *up).count();
        if u32::try_from(rezzable).unwrap_or(u32::MAX) > self.rezzes {
            return Some(format!(
                "{rezzable} deaths with the healer up but {} rezzes",
                self.rezzes
            ));
        }
        None
    }

    /// The closing report: standing per pack with what it waited on, the casts, the deaths.
    fn report(&self) {
        let mut total = 0.0;
        for (pack, kinds) in &self.standing {
            let secs: f32 = kinds.values().sum();
            total += secs;
            let detail: Vec<String> = kinds.iter().map(|(k, s)| format!("{k} {s:.0}s")).collect();
            let secs = secs.round();
            tracing::info!(pack, secs, waits = ?detail, "standing at a pack");
        }
        let standing_s = total.round();
        tracing::info!(
            standing_s,
            packs = self.standing.len(),
            heals = self.heals,
            rezzes = self.rezzes,
            deaths = ?self.deaths,
            wipes = self.wipes,
            jumped = ?self.jumped,
            lingered = ?self.lingered,
            "the run's tally"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{RunTally, Seen, bosses_pulled, pack_in, standing_wait};
    use std::time::{Duration, Instant};

    #[test]
    fn the_bosses_pulled_are_read_off_the_pull_lines() {
        let pulls = [
            "Pulling Defias Miner.".to_owned(),
            "Pulling Gilnid.".to_owned(),
            "Pulling Rhahk'Zor.".to_owned(),
        ];
        assert_eq!(bosses_pulled(&pulls), ["Rhahk'Zor", "Gilnid"]);
    }

    #[test]
    fn the_pack_is_read_off_the_leaders_why_line() {
        assert_eq!(
            pack_in("Leading the run to pack 3 — waiting for Mira's mana"),
            Some(3)
        );
        assert_eq!(pack_in("Following Mira (12y)"), None);
    }

    fn member(name: &str, why: &str) -> Seen {
        Seen {
            name: name.to_owned(),
            why: why.to_owned(),
            alive: true,
            in_combat: false,
            mana_pct: 100,
            at: [0.0, 0.0, 0.0],
        }
    }

    #[test]
    fn a_standing_wait_is_read_off_the_leaders_why_line() {
        assert_eq!(
            standing_wait("Leading the run to pack 3 — waiting for 0x9C5's mana — casting"),
            Some((3, "waiting for 0x9C5's mana".to_owned()))
        );
        assert_eq!(
            standing_wait("Leading the run to pack 3 — walking to the spot"),
            None
        );
        assert_eq!(standing_wait("Fighting Defias Miner (80%)"), None);
    }

    /// A wait past 20 s with no party line fails the run; one the leader spoke about does not.
    #[test]
    fn a_wait_the_leader_never_explained_fails_the_run() {
        let t0 = Instant::now();
        let waiting = member(
            "Tank",
            "Leading the run to pack 2 — waiting for 0x12 to catch up",
        );
        let mut quiet = RunTally::default();
        for s in 0..25 {
            quiet.poll(t0 + Duration::from_secs(s), &waiting, &[], "Human", "Heals");
        }
        assert!(quiet.verdict(t0).is_some_and(|v| v.contains("pack 2")));
        let mut spoken = RunTally::default();
        spoken.said.push(t0);
        for s in 0..25 {
            spoken.poll(t0 + Duration::from_secs(s), &waiting, &[], "Human", "Heals");
        }
        assert_eq!(spoken.verdict(t0), None);
    }

    #[test]
    fn a_follower_following_the_human_fails_the_run() {
        let t0 = Instant::now();
        let leader = member("Tank", "Leading the run to pack 2 — walking to the spot");
        let mut tally = RunTally::default();
        // Before the leader's first order the human is still the master.
        tally.poll(
            t0,
            &member("Tank", "Following Human (3y)"),
            &[member("Mage", "Following Human (0y)")],
            "Human",
            "Heals",
        );
        assert_eq!(tally.verdict(t0), None);
        tally.poll(
            t0,
            &leader,
            &[member("Mage", "Following Tank (8y)")],
            "Human",
            "Heals",
        );
        assert_eq!(tally.verdict(t0), None);
        tally.poll(
            t0,
            &leader,
            &[member(
                "Mage",
                "Following Human (8y) — holding behind the tank (Tank)",
            )],
            "Human",
            "Heals",
        );
        assert!(tally.verdict(t0).is_some_and(|v| v.contains("Mage")));
    }

    /// A member dying beside a healer that is up and in mana is counted, not a stop: the run goes
    /// on and fails at its close; the healer's casts are counted, and a death it was up for wants a
    /// rez.
    #[test]
    fn a_death_is_counted_and_judged_at_the_close() {
        let t0 = Instant::now();
        let leader = member("Tank", "Fighting Rhahk'Zor (40%)");
        let healer = member("Heals", "Fighting Rhahk'Zor (40%)");
        let mut tally = RunTally::default();
        tally.poll(t0, &leader, std::slice::from_ref(&healer), "Human", "Heals");
        let dead = Seen {
            alive: false,
            ..leader.clone()
        };
        tally.poll(t0, &dead, std::slice::from_ref(&healer), "Human", "Heals");
        assert_eq!(tally.verdict(t0), None, "a death does not stop the run");
        for spell in ["Flash Heal", "Heal", "Renew", "Power Word: Fortitude"] {
            tally.cast(spell);
        }
        assert_eq!(tally.heals, 3);
        assert!(
            tally
                .closing_verdict()
                .is_some_and(|v| v.contains("Tank") && v.contains("healer alive"))
        );
        tally.deaths[0].1 = false;
        assert!(
            tally
                .closing_verdict()
                .is_some_and(|v| v.contains("rezzes"))
        );
        tally.cast("Resurrection");
        assert_eq!(tally.closing_verdict(), None);
    }

    /// Everyone down is a wipe: counted, and given [`super::WIPE_RECOVERY`] to run back before it
    /// fails the run; one member up again ends it.
    #[test]
    fn a_wipe_fails_the_run_only_when_it_never_recovers() {
        let t0 = Instant::now();
        let down = |name: &str| Seen {
            alive: false,
            ..member(name, "Dead")
        };
        let mut tally = RunTally::default();
        tally.poll(t0, &down("Tank"), &[down("Heals")], "Human", "Heals");
        assert_eq!(tally.wipes, 1);
        let later = t0 + super::WIPE_RECOVERY / 2;
        tally.poll(later, &down("Tank"), &[down("Heals")], "Human", "Heals");
        assert_eq!(tally.verdict(later), None, "still running back");
        let up = t0 + super::WIPE_RECOVERY - Duration::from_secs(1);
        tally.poll(
            up,
            &member("Tank", "Idle"),
            &[down("Heals")],
            "Human",
            "Heals",
        );
        let after = t0 + super::WIPE_RECOVERY * 2;
        assert_eq!(tally.verdict(after), None, "the tank is back up");
        tally.poll(after, &down("Tank"), &[down("Heals")], "Human", "Heals");
        assert_eq!(tally.wipes, 2);
        let never = after + super::WIPE_RECOVERY + Duration::from_secs(1);
        assert!(
            tally
                .verdict(never)
                .is_some_and(|v| v.contains("never recovered"))
        );
    }

    /// A mob coming for a member (it defends itself) is no pull of the member's: counted, not
    /// failed.
    #[test]
    fn a_member_a_mob_comes_for_is_no_ninja_puller() {
        let t0 = Instant::now();
        let leader = member(
            "Tank",
            "Leading the run to pack 7 — walking to the pull spot",
        );
        let jumped = Seen {
            in_combat: true,
            ..member("Mage", "Fighting Defias Miner (100%) — defending itself")
        };
        let mut tally = RunTally::default();
        tally.poll(
            t0,
            &leader,
            &[member("Mage", "Following Tank")],
            "Human",
            "Heals",
        );
        tally.poll(t0, &leader, &[jumped], "Human", "Heals");
        assert_eq!(tally.verdict(t0), None);
        assert_eq!(tally.jumped, ["Mage"]);
    }

    #[test]
    fn a_fight_a_non_tank_starts_alone_is_a_ninja_pull() {
        let t0 = Instant::now();
        let leader = member("Tank", "Leading the run to pack 2 — walking to the spot");
        let mage = Seen {
            in_combat: true,
            ..member("Mage", "Fighting Defias Miner (100%) — its own pull")
        };
        let mut tally = RunTally::default();
        tally.poll(
            t0,
            &leader,
            &[member("Mage", "Following Tank")],
            "Human",
            "Heals",
        );
        tally.poll(t0, &leader, std::slice::from_ref(&mage), "Human", "Heals");
        assert!(tally.verdict(t0).is_some_and(|v| v.contains("Mage")));
        // The mob the tank is pulling reaching the mage first is the tank's pull.
        let pulling = member("Tank", "Pulling Defias Evoker (pulled, holding for it)");
        let mut pulled = RunTally::default();
        pulled.poll(
            t0,
            &leader,
            &[member("Mage", "Following Tank")],
            "Human",
            "Heals",
        );
        pulled.poll(t0, &pulling, &[mage], "Human", "Heals");
        assert_eq!(pulled.verdict(t0), None);
    }
}
