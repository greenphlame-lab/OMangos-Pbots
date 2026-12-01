//! `wild-questing` (design D23): a human stands in a starting zone's quest area for a while and the
//! free bots around them must look like careful players questing there.
//!
//! The human is staged at the faction's starting area (or `--spot`) and stands still for
//! `--watch-secs`. Every [`SAMPLE_EVERY`] the scenario reads every bot within [`AROUND_RADIUS`] of
//! the human through the inspect plane (purpose, FSM, target, vitals, the blackboard's quest-spot
//! keys and the why line) and, for a bot's target in the human's view, the mob's level and rank on
//! the wire (the creature query). At the end it asserts:
//!
//! * **safe fights** — no bot it saw in combat was fighting a mob above its own level, or an
//!   elite / rare, unless the why line says it was defending itself (a mob that jumped it);
//! * **objective kills** — at least `--expect-objective-kills` kills made at a quest spot on the
//!   spot's own objective creature, and at least `--min-kills-per-bot` of them per bot seen (bots
//!   that only stand about or die are not questing);
//! * **zero deaths** among the bots around the human;
//! * **nobody stuck in town** — no bot watched for most of the run held the `town` purpose on
//!   every sample (the old 180 s idle drift sent every busy bot to town);
//! * at least `--expect-bots` bots were seen questing (`quest_hub`) around the human;
//! * **no seen teleport** — no living bot covered ground faster than anything but a teleport
//!   ([`BLINK_SPEED`]) between two samples while either end was within [`VIEW_RADIUS`] of the
//!   human (a travel teleport-hop, a relocation) — a client would see it blink.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use admin_proto::{BotBrainSnapshot, BotSection};
use anyhow::{Context as _, bail};

use super::{Scenario, ScenarioCtx, ScenarioRun, Spot};
use crate::character::Faction;
use crate::human::Human;
use crate::inspect::{Inspect, InspectError};
use crate::path::{self, Pos};

pub const SCENARIO: Scenario = Scenario {
    name: "wild-questing",
    summary: "a human stands in a quest area; bots there fight only safe mobs, kill objective \
              mobs, never die and never sit in town all along",
    run,
};

/// A bot this close (ground yards) to the human is "around" them and watched.
const AROUND_RADIUS: f32 = 800.0;
/// How often the bots are sampled.
const SAMPLE_EVERY: Duration = Duration::from_secs(2);
/// A bot seen for at least this share of the samples counts as watched "the whole time".
const WATCHED_SHARE: f64 = 0.8;
/// The client renders a unit this far (yards) off — the create box with margin (the world's
/// `HUMAN_RENDER_KEEPOUT`).
pub const VIEW_RADIUS: f32 = 175.0;
/// Faster than this (yards a second, ground) is a teleport: a taxi flies about 32, an epic mount
/// runs 14.
pub const BLINK_SPEED: f32 = 60.0;
/// `SPELL_ID_PASSIVE_RESURRECTION_SICKNESS` — the spirit healer's price; the bot's purpose sends a
/// sick bot to town to wait it out.
const RESURRECTION_SICKNESS: u32 = 15_007;
/// The why-line phrase of a bot fighting back against a mob that attacked it
/// (`EngageWhy::DefendSelf`).
const DEFENDING: &str = "defending itself";

/// The default staging spots: each faction's first starting location, inside its first quest area
/// (Northshire Abbey for humans, the Valley of Trials for orcs).
const ALLIANCE_SPOT: Spot = Spot {
    position: [-8949.95, -132.493, 83.5312],
    map: 0,
};
const HORDE_SPOT: Spot = Spot {
    position: [-618.518, -4251.67, 38.718],
    map: 1,
};

fn run(ctx: ScenarioCtx) -> ScenarioRun {
    Box::pin(wild_questing(ctx))
}

/// One sample of one bot, as the scenario reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct BotSample {
    pub name: String,
    pub purpose: String,
    pub fsm: String,
    pub level: u32,
    pub alive: bool,
    pub target: u64,
    pub why: String,
    /// `QuestHubSpotKills`.
    pub spot_kills: u32,
    /// `QuestHubSpotEntry` as a creature entry (`None` for an object or giver spot, or none).
    pub spot_creature: Option<u32>,
    /// `WildFightEntry`: the creature it is fighting.
    pub fighting_entry: Option<u32>,
    /// Where it stands.
    pub pos: Pos,
    /// It carries Resurrection Sickness: a town purpose is it waiting that out (the purpose's
    /// rule), not the idle drift the stuck-in-town check is for.
    pub sick: bool,
}

/// A bot's target as the human's client sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeenMob {
    pub level: u32,
    pub rank: u32,
    pub entry: u32,
}

/// What the run saw, folded sample by sample (pure, so the verdict is unit-tested).
#[derive(Debug, Default)]
pub struct Tally {
    samples: usize,
    seen: HashMap<u64, usize>,
    in_town: HashMap<u64, usize>,
    questing: HashSet<u64>,
    alive: HashMap<u64, bool>,
    deaths: Vec<String>,
    unsafe_fights: Vec<String>,
    objective_kills: usize,
    last: HashMap<u64, BotSample>,
    /// Each bot's last living position and when (seconds into the watch).
    moved: HashMap<u64, (Pos, f64)>,
    blinks: Vec<String>,
}

impl Tally {
    /// Fold one sample: every bot around the human, and the mobs their targets are on the wire.
    pub fn add(&mut self, bots: &HashMap<u64, BotSample>, mobs: &HashMap<u64, SeenMob>) {
        self.samples += 1;
        for (&guid, bot) in bots {
            *self.seen.entry(guid).or_default() += 1;
            // A sick bot sits its Resurrection Sickness out in town by design; it counts as neither
            // in town nor away, so it can never read as stuck there.
            if bot.purpose == "town" && !bot.sick {
                *self.in_town.entry(guid).or_default() += 1;
            }
            if bot.purpose == "quest_hub" {
                self.questing.insert(guid);
            }
            let dead = !bot.alive || bot.fsm == "Dead";
            if self.alive.insert(guid, !dead) == Some(true) && dead {
                self.deaths.push(bot.name.clone());
            }
            if bot.fsm == "Combat"
                && bot.target != 0
                && !bot.why.contains(DEFENDING)
                && let Some(mob) = mobs.get(&bot.target)
                && (mob.level > bot.level || mob.rank != 0)
            {
                self.unsafe_fights.push(format!(
                    "{} (level {}) fought a level-{} rank-{} mob (entry {})",
                    bot.name, bot.level, mob.level, mob.rank, mob.entry
                ));
            }
            if let Some(prev) = self.last.get(&guid)
                && bot.spot_kills > prev.spot_kills
                && prev.spot_creature.is_some()
                && prev.fighting_entry == prev.spot_creature
            {
                self.objective_kills += 1;
            }
        }
        self.last.clone_from(bots);
    }

    /// Fold one sample's positions, taken `at` seconds into the watch with the human at `human`: a
    /// living bot that covered ground at teleport speed with either end in the human's view
    /// blinked in front of them.
    pub fn watch_moves(&mut self, bots: &HashMap<u64, BotSample>, human: Pos, at: f64) {
        for (&guid, bot) in bots {
            if !bot.alive || bot.fsm == "Dead" {
                self.moved.remove(&guid);
                continue;
            }
            if let Some(&(from, then)) = self.moved.get(&guid) {
                let dt = (at - then).max(0.001);
                let yards = path::distance_2d(from, bot.pos);
                #[expect(clippy::cast_possible_truncation, reason = "seconds are small")]
                let speed = yards / dt as f32;
                let seen = path::distance_2d(from, human).min(path::distance_2d(bot.pos, human));
                if speed > BLINK_SPEED && seen <= VIEW_RADIUS {
                    self.blinks.push(format!(
                        "{} jumped {yards:.0} y in {dt:.1} s, {seen:.0} y from the human",
                        bot.name
                    ));
                }
            }
            self.moved.insert(guid, (bot.pos, at));
        }
        self.moved.retain(|guid, _| bots.contains_key(guid));
    }

    /// The bots watched for most of the run that held `town` on every sample they were seen.
    fn stuck_in_town(&self) -> Vec<u64> {
        let mut stuck: Vec<u64> = self
            .seen
            .iter()
            .filter(|&(guid, &n)| {
                #[expect(clippy::cast_precision_loss, reason = "sample counts are small")]
                let watched = n as f64 >= WATCHED_SHARE * self.samples as f64;
                watched && self.in_town.get(guid).copied().unwrap_or(0) == n
            })
            .map(|(&guid, _)| guid)
            .collect();
        stuck.sort_unstable();
        stuck
    }

    /// Objective kills per bot seen around the human (`0` with none seen).
    #[must_use]
    pub fn kills_per_bot(&self) -> f64 {
        if self.seen.is_empty() {
            return 0.0;
        }
        #[expect(clippy::cast_precision_loss, reason = "kill and bot counts are small")]
        let per_bot = self.objective_kills as f64 / self.seen.len() as f64;
        per_bot
    }

    /// The verdict: every D23 claim at once, each failure named.
    pub fn verdict(
        &self,
        expect_bots: usize,
        expect_objective_kills: usize,
        min_kills_per_bot: f64,
    ) -> anyhow::Result<()> {
        let mut failures = Vec::new();
        if !self.unsafe_fights.is_empty() {
            failures.push(format!("unsafe fights: {}", self.unsafe_fights.join("; ")));
        }
        if !self.deaths.is_empty() {
            failures.push(format!("bots died: {}", self.deaths.join(", ")));
        }
        if !self.blinks.is_empty() {
            failures.push(format!("seen teleports: {}", self.blinks.join("; ")));
        }
        let stuck = self.stuck_in_town();
        if !stuck.is_empty() {
            let names: Vec<String> = stuck
                .iter()
                .filter_map(|g| self.last.get(g).map(|b| b.name.clone()))
                .collect();
            failures.push(format!(
                "{} bot(s) sat in the town purpose the whole time: {}",
                stuck.len(),
                names.join(", ")
            ));
        }
        if self.objective_kills < expect_objective_kills {
            failures.push(format!(
                "only {} objective kill(s) at quest spots, expected {expect_objective_kills}",
                self.objective_kills
            ));
        }
        if self.kills_per_bot() < min_kills_per_bot {
            failures.push(format!(
                "{:.2} objective kill(s) per bot seen ({} kill(s), {} bot(s)), expected {min_kills_per_bot:.2}",
                self.kills_per_bot(),
                self.objective_kills,
                self.seen.len()
            ));
        }
        if self.questing.len() < expect_bots {
            failures.push(format!(
                "only {} bot(s) seen questing around the human, expected {expect_bots}",
                self.questing.len()
            ));
        }
        if failures.is_empty() {
            Ok(())
        } else {
            bail!("{}", failures.join(" | "))
        }
    }
}

/// A blackboard row's value, by key.
fn row<'a>(snapshot: &'a BotBrainSnapshot, key: &str) -> Option<&'a str> {
    snapshot
        .blackboard
        .as_ref()?
        .entries
        .iter()
        .find(|entry| entry.key == key)
        .map(|entry| entry.value.as_str())
}

/// A blackboard `u32` row read as a creature entry: positive and non-zero (an object spot is
/// stored as the negative entry's bits, a giver hub as `0`).
fn creature_row(snapshot: &BotBrainSnapshot, key: &str) -> Option<u32> {
    row(snapshot, key)?
        .parse::<u32>()
        .ok()
        .filter(|&v| v != 0 && v < 0x8000_0000)
}

/// One bot's sample from its brain snapshot.
pub fn sample_of(name: &str, snapshot: &BotBrainSnapshot) -> BotSample {
    let vitals = snapshot.vitals.unwrap_or_default();
    BotSample {
        name: name.to_owned(),
        purpose: snapshot.purpose.clone(),
        fsm: snapshot.active_fsm.clone(),
        level: vitals.level,
        alive: vitals.alive,
        target: snapshot.current_target,
        why: snapshot.why.clone(),
        spot_kills: row(snapshot, "QuestHubSpotKills")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        spot_creature: creature_row(snapshot, "QuestHubSpotEntry"),
        fighting_entry: creature_row(snapshot, "WildFightEntry"),
        pos: [vitals.x, vitals.y, vitals.z],
        sick: false,
    }
}

/// Every bot around the human, sampled.
async fn sample_bots(
    inspect: &mut Inspect,
    map: u32,
    here: Pos,
) -> anyhow::Result<HashMap<u64, BotSample>> {
    let mut out = HashMap::new();
    for bot in inspect.list_bots().await? {
        if bot.map_id != map {
            continue;
        }
        let sections = BotSection::Vitals as u32 | BotSection::Blackboard as u32;
        let snapshot = match inspect.brain(bot.handle, sections).await {
            Ok(snapshot) => snapshot,
            Err(InspectError::NotFound(_)) => continue,
            Err(err) => return Err(err.into()),
        };
        let Some(v) = snapshot.vitals.as_ref() else {
            continue;
        };
        if path::distance_2d([v.x, v.y, v.z], here) > AROUND_RADIUS {
            continue;
        }
        if snapshot.blackboard.is_none() {
            return Err(InspectError::BotDebugMissing {
                what: format!("the blackboard of bot {}", bot.name),
                detail: "the server answered without the requested BLACKBOARD section".to_owned(),
            }
            .into());
        }
        let mut sample = sample_of(&bot.name, &snapshot);
        if sample.purpose == "town" {
            sample.sick = match inspect.auras(bot.handle).await {
                Ok(auras) => auras.contains(&RESURRECTION_SICKNESS),
                Err(InspectError::NotFound(_)) => false,
                Err(err) => return Err(err.into()),
            };
        }
        out.insert(bot.handle, sample);
    }
    Ok(out)
}

/// The bots' targets the human's client sees, with level and rank.
fn seen_mobs(human: &Human, bots: &HashMap<u64, BotSample>) -> HashMap<u64, SeenMob> {
    let targets: HashSet<u64> = bots.values().map(|b| b.target).collect();
    human.view(|m| {
        m.units
            .values()
            .filter(|u| targets.contains(&u.guid) && !u.is_player())
            .filter_map(|u| {
                let entry = u.entry?;
                Some((
                    u.guid,
                    SeenMob {
                        level: u.level()?,
                        rank: m.creature_ranks.get(&entry).copied().unwrap_or(0),
                        entry,
                    },
                ))
            })
            .collect()
    })
}

async fn wild_questing(ctx: ScenarioCtx) -> anyhow::Result<()> {
    let mut inspect = Inspect::connect(&ctx.inspect_endpoint).await?;
    inspect
        .list_bots()
        .await
        .context("reading the bot directory")?;
    let human = Human::login_or_create(&ctx.server, &ctx.account, &ctx.password, &ctx.character)
        .await
        .context("logging the human in")?;
    let faction = Faction::of_race_id(u32::from(human.view(|m| m.race)))
        .context("the human's race has no faction")?;
    let spot = ctx.spot.unwrap_or(match faction {
        Faction::Alliance => ALLIANCE_SPOT,
        Faction::Horde => HORDE_SPOT,
    });
    human
        .gm_teleport(spot.position, spot.map)
        .await
        .context("staging the human")?;
    tracing::info!(
        x = spot.position[0],
        y = spot.position[1],
        map = spot.map,
        watch_s = ctx.watch.as_secs(),
        "staged in the quest area; watching"
    );
    let outcome = async {
        let mut tally = Tally::default();
        let started = Instant::now();
        let deadline = started + ctx.watch;
        while Instant::now() < deadline {
            let here = human.position();
            let bots = sample_bots(&mut inspect, spot.map, here).await?;
            let mobs = seen_mobs(&human, &bots);
            tally.add(&bots, &mobs);
            tally.watch_moves(&bots, here, started.elapsed().as_secs_f64());
            tokio::time::sleep(SAMPLE_EVERY).await;
        }
        tracing::info!(
            samples = tally.samples,
            bots_seen = tally.seen.len(),
            questing = tally.questing.len(),
            objective_kills = tally.objective_kills,
            kills_per_bot = tally.kills_per_bot(),
            seen_teleports = tally.blinks.len(),
            "watch over"
        );
        for bot in tally.last.values() {
            tracing::info!(
                bot = %bot.name,
                purpose = %bot.purpose,
                fsm = %bot.fsm,
                why = %bot.why,
                "last seen"
            );
        }
        tally.verdict(
            ctx.expect_bots,
            ctx.expect_objective_kills,
            ctx.min_kills_per_bot,
        )?;
        tracing::info!("wild-questing PASSED");
        Ok::<(), anyhow::Error>(())
    }
    .await;
    let logout = human.logout().await;
    outcome?;
    logout.context("logging the human out")
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOT: u64 = 0x10;
    const MOB: u64 = 0xF130_0000_0000_0001;

    fn questing(level: u32) -> BotSample {
        BotSample {
            name: "Aldren".to_owned(),
            purpose: "quest_hub".to_owned(),
            fsm: "World".to_owned(),
            level,
            alive: true,
            target: 0,
            why: String::new(),
            spot_kills: 0,
            spot_creature: Some(299),
            fighting_entry: None,
            pos: [0.0, 0.0, 0.0],
            sick: false,
        }
    }

    fn one(bot: BotSample) -> HashMap<u64, BotSample> {
        HashMap::from([(BOT, bot)])
    }

    fn fighting(level: u32, why: &str) -> BotSample {
        BotSample {
            fsm: "Combat".to_owned(),
            target: MOB,
            why: why.to_owned(),
            fighting_entry: Some(299),
            ..questing(level)
        }
    }

    #[test]
    fn a_clean_run_with_an_objective_kill_passes() {
        let mut tally = Tally::default();
        tally.add(&one(questing(5)), &HashMap::new());
        let mob = SeenMob {
            level: 5,
            rank: 0,
            entry: 299,
        };
        tally.add(&one(fighting(5, "")), &HashMap::from([(MOB, mob)]));
        tally.add(
            &one(BotSample {
                spot_kills: 1,
                ..questing(5)
            }),
            &HashMap::new(),
        );
        tally.verdict(1, 1, 0.0).expect("clean");
    }

    #[test]
    fn an_over_level_or_elite_pull_fails_but_self_defence_does_not() {
        let over = SeenMob {
            level: 7,
            rank: 0,
            entry: 1,
        };
        let mut tally = Tally::default();
        tally.add(&one(fighting(5, "")), &HashMap::from([(MOB, over)]));
        assert!(tally.verdict(0, 0, 0.0).is_err());

        let elite = SeenMob {
            level: 5,
            rank: 1,
            entry: 1,
        };
        let mut tally = Tally::default();
        tally.add(&one(fighting(5, "")), &HashMap::from([(MOB, elite)]));
        assert!(tally.verdict(0, 0, 0.0).is_err());

        let mut tally = Tally::default();
        tally.add(
            &one(fighting(5, "Fighting Kobold — defending itself")),
            &HashMap::from([(MOB, over)]),
        );
        tally
            .verdict(0, 0, 0.0)
            .expect("a mob that jumped the bot is not its pull");
    }

    #[test]
    fn a_death_fails() {
        let mut tally = Tally::default();
        tally.add(&one(questing(5)), &HashMap::new());
        tally.add(
            &one(BotSample {
                alive: false,
                fsm: "Dead".to_owned(),
                ..questing(5)
            }),
            &HashMap::new(),
        );
        let err = tally.verdict(0, 0, 0.0).expect_err("a death");
        assert!(err.to_string().contains("died"), "{err}");
    }

    #[test]
    fn a_bot_in_town_on_every_sample_fails_one_that_left_does_not() {
        let town = BotSample {
            purpose: "town".to_owned(),
            ..questing(20)
        };
        let mut tally = Tally::default();
        for _ in 0..5 {
            tally.add(&one(town.clone()), &HashMap::new());
        }
        let err = tally.verdict(0, 0, 0.0).expect_err("stuck in town");
        assert!(err.to_string().contains("town purpose"), "{err}");

        let mut tally = Tally::default();
        for _ in 0..4 {
            tally.add(&one(town.clone()), &HashMap::new());
        }
        tally.add(&one(questing(20)), &HashMap::new());
        tally.verdict(0, 0, 0.0).expect("it went back out");

        // A bot waiting out its Resurrection Sickness in town is where its purpose sends it.
        let sick = BotSample { sick: true, ..town };
        let mut tally = Tally::default();
        for _ in 0..5 {
            tally.add(&one(sick.clone()), &HashMap::new());
        }
        tally.verdict(0, 0, 0.0).expect("a sick bot waits in town");
    }

    #[test]
    fn a_bot_blinking_in_view_fails_one_running_or_out_of_view_does_not() {
        let at = |x: f32| BotSample {
            pos: [x, 0.0, 0.0],
            ..questing(5)
        };
        // Ran 14 y in 2 s, in view: fine.
        let mut tally = Tally::default();
        tally.watch_moves(&one(at(0.0)), [0.0, 0.0, 0.0], 0.0);
        tally.watch_moves(&one(at(14.0)), [0.0, 0.0, 0.0], 2.0);
        tally.verdict(0, 0, 0.0).expect("a run");
        // 150 y in 2 s, starting in view: a blink.
        tally.watch_moves(&one(at(164.0)), [0.0, 0.0, 0.0], 4.0);
        let err = tally.verdict(0, 0, 0.0).expect_err("a blink");
        assert!(err.to_string().contains("seen teleports"), "{err}");
        // The same hop 1000 y away: nobody saw it.
        let mut tally = Tally::default();
        tally.watch_moves(&one(at(1_000.0)), [0.0, 0.0, 0.0], 0.0);
        tally.watch_moves(&one(at(1_150.0)), [0.0, 0.0, 0.0], 2.0);
        tally.verdict(0, 0, 0.0).expect("out of view");
    }

    #[test]
    fn a_kill_on_another_creature_is_not_an_objective_kill() {
        let mut tally = Tally::default();
        tally.add(
            &one(BotSample {
                fighting_entry: Some(77),
                ..fighting(5, "")
            }),
            &HashMap::new(),
        );
        tally.add(
            &one(BotSample {
                spot_kills: 1,
                ..questing(5)
            }),
            &HashMap::new(),
        );
        assert!(tally.verdict(0, 1, 0.0).is_err());
    }

    #[test]
    fn the_blackboard_rows_read_as_a_sample() {
        let snapshot = BotBrainSnapshot {
            purpose: "quest_hub".to_owned(),
            active_fsm: "World".to_owned(),
            blackboard: Some(admin_proto::Blackboard {
                entries: vec![
                    admin_proto::BlackboardEntry {
                        key: "QuestHubSpotKills".to_owned(),
                        value: "3".to_owned(),
                    },
                    admin_proto::BlackboardEntry {
                        key: "QuestHubSpotEntry".to_owned(),
                        value: "299".to_owned(),
                    },
                    admin_proto::BlackboardEntry {
                        key: "WildFightEntry".to_owned(),
                        value: (u32::MAX - 5).to_string(),
                    },
                ],
            }),
            ..BotBrainSnapshot::default()
        };
        let sample = sample_of("Aldren", &snapshot);
        assert_eq!(sample.spot_kills, 3);
        assert_eq!(sample.spot_creature, Some(299));
        assert_eq!(
            sample.fighting_entry, None,
            "a negative (object) entry is no creature"
        );
    }

    #[test]
    fn too_few_objective_kills_per_bot_seen_fails() {
        let mut tally = Tally::default();
        let mob = SeenMob {
            level: 5,
            rank: 0,
            entry: 299,
        };
        let two = |a: BotSample, b: BotSample| HashMap::from([(BOT, a), (BOT + 1, b)]);
        tally.add(&two(questing(5), questing(5)), &HashMap::new());
        tally.add(
            &two(fighting(5, ""), questing(5)),
            &HashMap::from([(MOB, mob)]),
        );
        tally.add(
            &two(
                BotSample {
                    spot_kills: 1,
                    ..questing(5)
                },
                questing(5),
            ),
            &HashMap::new(),
        );
        assert!((tally.kills_per_bot() - 0.5).abs() < 1e-9);
        tally
            .verdict(1, 1, 0.5)
            .expect("half a kill per bot is enough for 0.5");
        let err = tally.verdict(1, 1, 0.9).expect_err("too few kills per bot");
        assert!(err.to_string().contains("per bot seen"), "{err}");
    }
}
