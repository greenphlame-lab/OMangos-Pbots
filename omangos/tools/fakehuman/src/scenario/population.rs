//! The population scenarios (design D19-D22): bots follow the humans — none when the realm is
//! empty, a share around each human that logs in out of sight, re-placed as the human moves.
//!
//! * `empty-realm-drains` — the human logs out; after the world's `empty_grace_secs` every bot is
//!   gone from the bot directory.
//! * `population-near-human` — the human logs in at a spot; bots appear around them, and not one
//!   appears (or is moved) within sight of the human.
//! * `human-moves-zones` — the human jumps to a far spot; bots come to the new place, again never
//!   in sight, and the ones left at the old place thin out.
//!
//! "In sight" is checked two ways: through the inspect plane (every bot's world position, sampled
//! twice a second — a bot that first shows up, or jumps more than [`JUMP_YARDS`], inside
//! [`SIGHT_RADIUS`] of the human is a failure) and on the wire (a player unit that enters the
//! human's view closer than [`POP_IN_RADIUS`] popped in rather than walked in).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use admin_proto::BotSection;
use anyhow::{Context as _, bail};

use super::{Scenario, ScenarioCtx, ScenarioRun, Spot};
use crate::character::Faction;
use crate::human::Human;
use crate::inspect::Inspect;
use crate::path::{self, Pos};

pub const EMPTY_REALM_DRAINS: Scenario = Scenario {
    name: "empty-realm-drains",
    summary: "the only human logs out and every bot logs out after the empty-realm grace",
    run: run_empty_realm_drains,
};

pub const POPULATION_NEAR_HUMAN: Scenario = Scenario {
    name: "population-near-human",
    summary: "a human logs in and bots appear around them, none within sight at its spawn",
    run: run_population_near_human,
};

pub const HUMAN_MOVES_ZONES: Scenario = Scenario {
    name: "human-moves-zones",
    summary: "the human jumps zones and bots rebalance to the new place, none popping in view",
    run: run_human_moves_zones,
};

/// A bot that shows up or is moved this close to the human (ground yards) appeared in sight: the
/// client's create box with margin, the population model's `HUMAN_RENDER_KEEPOUT`.
const SIGHT_RADIUS: f32 = 175.0;
/// A player unit that enters the human's view this close popped in; walking in enters at the
/// ~100 yd visibility edge.
const POP_IN_RADIUS: f32 = 60.0;
/// After the human's own teleport, how long the arrival create burst (the units already standing
/// at the destination) gets before the watch takes its "already there" snapshot.
const ARRIVAL_SETTLE: Duration = Duration::from_secs(2);
/// Between two samples a bot moving farther than this was teleported, not walked.
const JUMP_YARDS: f32 = 150.0;
/// How far around the human (ground yards) a bot counts as "around them".
const AROUND_RADIUS: f32 = 1_200.0;
/// How often the bot positions are sampled.
const SAMPLE_EVERY: Duration = Duration::from_millis(500);

/// The default staging spots: each faction's first starting location (`playercreateinfo`).
const ALLIANCE_SPOT: Spot = Spot {
    position: [-8949.95, -132.493, 83.5312],
    map: 0,
};
const HORDE_SPOT: Spot = Spot {
    position: [-618.518, -4251.67, 38.718],
    map: 1,
};
/// The default far spots for `human-moves-zones`: Sentinel Hill for the Alliance (Westfall, ~2100 yd
/// from Northshire), the Crossroads for the Horde (the Barrens, ~1600 yd from the Valley of Trials).
/// Both must lie beyond `AROUND_RADIUS` of the first spot, or the same bots count for both places and
/// the rebalance check passes without anything moving (Goldshire and Razor Hill, the first defaults,
/// were both inside it).
const ALLIANCE_FAR_SPOT: Spot = Spot {
    position: [-10628.0, 1036.0, 34.0],
    map: 0,
};
const HORDE_FAR_SPOT: Spot = Spot {
    position: [-452.0, -2650.0, 96.0],
    map: 1,
};

fn run_empty_realm_drains(ctx: ScenarioCtx) -> ScenarioRun {
    Box::pin(empty_realm_drains(ctx))
}

fn run_population_near_human(ctx: ScenarioCtx) -> ScenarioRun {
    Box::pin(population_near_human(ctx))
}

fn run_human_moves_zones(ctx: ScenarioCtx) -> ScenarioRun {
    Box::pin(human_moves_zones(ctx))
}

/// One online bot as the inspect plane places it.
#[derive(Debug, Clone)]
struct BotAt {
    name: String,
    map: u32,
    pos: Pos,
}

/// Every online bot's name, map and world position, by guid (core-tier vitals).
async fn bot_positions(inspect: &mut Inspect) -> anyhow::Result<HashMap<u64, BotAt>> {
    let mut out = HashMap::new();
    for bot in inspect.list_bots().await? {
        let brain = match inspect.brain(bot.handle, BotSection::Vitals as u32).await {
            Ok(brain) => brain,
            // The bot logged out between the listing and the read.
            Err(crate::inspect::InspectError::NotFound(_)) => continue,
            Err(err) => return Err(err.into()),
        };
        let Some(v) = brain.vitals else { continue };
        out.insert(
            bot.handle,
            BotAt {
                name: bot.name,
                map: bot.map_id,
                pos: [v.x, v.y, v.z],
            },
        );
    }
    Ok(out)
}

/// Watches every bot for the human: a bot that appears or jumps within sight of them is recorded
/// as a violation; a player unit entering the human's view too close is a pop-in.
struct Watch {
    last: HashMap<u64, BotAt>,
    seen_on_wire: HashMap<u64, ()>,
    violations: Vec<String>,
}

impl Watch {
    /// Start from the bots already online (they were there before the human looked).
    async fn new(inspect: &mut Inspect, human: &Human) -> anyhow::Result<Self> {
        let last = bot_positions(inspect).await?;
        let seen_on_wire = human.view(|m| {
            m.units
                .values()
                .filter(|u| u.is_player())
                .map(|u| (u.guid, ()))
                .collect()
        });
        Ok(Self {
            last,
            seen_on_wire,
            violations: Vec::new(),
        })
    }

    /// One sample: compare every bot against the last one and the human's position now.
    async fn sample(&mut self, inspect: &mut Inspect, human: &Human) -> anyhow::Result<()> {
        let (here, map) = (human.position(), human.view(|m| m.map_id));
        let now = bot_positions(inspect).await?;
        for (guid, bot) in &now {
            if bot.map != map {
                continue;
            }
            let near = path::distance_2d(bot.pos, here) < SIGHT_RADIUS;
            let arrived = match self.last.get(guid) {
                None => Some("logged in"),
                Some(prev)
                    if prev.map != bot.map || path::distance_2d(prev.pos, bot.pos) > JUMP_YARDS =>
                {
                    Some("was moved")
                }
                Some(_) => None,
            };
            if let (true, Some(how)) = (near, arrived) {
                self.violations.push(format!(
                    "bot {} {how} {:.0} yd from the human",
                    bot.name,
                    path::distance_2d(bot.pos, here)
                ));
            }
        }
        self.last = now;
        let self_guid = human.guid();
        let fresh: Vec<(u64, String, f32)> = human.view(|m| {
            m.units
                .values()
                .filter(|u| u.is_player() && u.guid != self_guid)
                .filter(|u| !self.seen_on_wire.contains_key(&u.guid))
                .map(|u| {
                    (
                        u.guid,
                        u.name.clone().unwrap_or_default(),
                        path::distance_2d(u.position(Instant::now()), here),
                    )
                })
                .collect()
        });
        for (guid, name, distance) in fresh {
            self.seen_on_wire.insert(guid, ());
            if distance < POP_IN_RADIUS {
                self.violations.push(format!(
                    "player {name} ({guid:#x}) popped into view {distance:.0} yd from the human"
                ));
            }
        }
        Ok(())
    }

    /// How many bots stand around `spot` on `map` right now.
    fn around(&self, map: u32, spot: Pos) -> usize {
        self.last
            .values()
            .filter(|b| b.map == map && path::distance_2d(b.pos, spot) <= AROUND_RADIUS)
            .count()
    }

    fn check(&self) -> anyhow::Result<()> {
        if self.violations.is_empty() {
            return Ok(());
        }
        for line in &self.violations {
            tracing::error!(violation = %line, "seen");
        }
        bail!(
            "{} bot(s) appeared within sight of the human: {}",
            self.violations.len(),
            self.violations.join("; ")
        )
    }
}

/// Sample until `done` holds or `timeout` passes; `Ok(true)` when it held.
async fn watch_until(
    watch: &mut Watch,
    inspect: &mut Inspect,
    human: &Human,
    timeout: Duration,
    mut done: impl FnMut(&Watch) -> bool,
) -> anyhow::Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        watch.sample(inspect, human).await?;
        if done(watch) {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(SAMPLE_EVERY).await;
    }
}

/// Log the human in and stage them at `spot` (or the faction default).
async fn stage(ctx: &ScenarioCtx, at: Option<Spot>) -> anyhow::Result<(Human, Faction, Spot)> {
    let human = Human::login_or_create(&ctx.server, &ctx.account, &ctx.password, &ctx.character)
        .await
        .context("logging the human in")?;
    let faction = Faction::of_race_id(u32::from(human.view(|m| m.race)))
        .context("the human's race has no faction")?;
    let spot = at.unwrap_or(match faction {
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
        "staged"
    );
    Ok((human, faction, spot))
}

async fn empty_realm_drains(ctx: ScenarioCtx) -> anyhow::Result<()> {
    let mut inspect = Inspect::connect(&ctx.inspect_endpoint).await?;
    let (human, _, spot) = stage(&ctx, ctx.spot).await?;
    // Give the population a moment to arrive, so the drain has something to drain.
    let mut watch = Watch::new(&mut inspect, &human).await?;
    let arrived = watch_until(
        &mut watch,
        &mut inspect,
        &human,
        ctx.population_timeout,
        |w| w.around(spot.map, spot.position) >= 1,
    )
    .await?;
    let before = watch.last.len();
    tracing::info!(bots = before, arrived, "logging the human out");
    human.logout().await.context("logging the human out")?;

    // No human online now: within the grace the population holds, after it every bot leaves.
    let started = Instant::now();
    let deadline = started + ctx.drain_timeout;
    loop {
        let online = inspect.list_bots().await?.len();
        if online == 0 {
            tracing::info!(
                after_s = started.elapsed().as_secs(),
                from = before,
                "empty-realm-drains PASSED: no bot online"
            );
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!(
                "{online} bot(s) still online {}s after the last human left (raise \
                 --drain-timeout-secs past the world's `empty_grace_secs`, or another human, \
                 a `.bot add`/`.bot always` pin or a battleground is keeping them)",
                started.elapsed().as_secs()
            );
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

async fn population_near_human(ctx: ScenarioCtx) -> anyhow::Result<()> {
    let mut inspect = Inspect::connect(&ctx.inspect_endpoint).await?;
    inspect
        .list_bots()
        .await
        .context("reading the bot directory")?;
    let (human, _, spot) = stage(&ctx, ctx.spot).await?;
    let outcome = async {
        let mut watch = Watch::new(&mut inspect, &human).await?;
        let filled = watch_until(
            &mut watch,
            &mut inspect,
            &human,
            ctx.population_timeout,
            |w| w.around(spot.map, spot.position) >= ctx.expect_bots,
        )
        .await?;
        watch.check()?;
        let around = watch.around(spot.map, spot.position);
        if !filled {
            bail!(
                "only {around} of {} bots came within {AROUND_RADIUS} yd of the human in {:?}",
                ctx.expect_bots,
                ctx.population_timeout
            );
        }
        tracing::info!(around, "population-near-human PASSED");
        Ok(())
    }
    .await;
    let logout = human.logout().await;
    outcome?;
    logout.context("logging the human out")
}

async fn human_moves_zones(ctx: ScenarioCtx) -> anyhow::Result<()> {
    let mut inspect = Inspect::connect(&ctx.inspect_endpoint).await?;
    inspect
        .list_bots()
        .await
        .context("reading the bot directory")?;
    let (human, faction, first) = stage(&ctx, ctx.spot).await?;
    let far = ctx.far_spot.unwrap_or(match faction {
        Faction::Alliance => ALLIANCE_FAR_SPOT,
        Faction::Horde => HORDE_FAR_SPOT,
    });
    let outcome = async {
        let mut watch = Watch::new(&mut inspect, &human).await?;
        let filled = watch_until(
            &mut watch,
            &mut inspect,
            &human,
            ctx.population_timeout,
            |w| w.around(first.map, first.position) >= ctx.expect_bots,
        )
        .await?;
        watch.check()?;
        let at_first = watch.around(first.map, first.position);
        if !filled {
            bail!(
                "only {at_first} of {} bots came to the first spot",
                ctx.expect_bots
            );
        }
        tracing::info!(at_first, "first spot populated; moving zones");

        human
            .gm_teleport(far.position, far.map)
            .await
            .context("moving the human to the far spot")?;
        // The jump itself moves the human, not the bots: start the far-side watch from here so
        // bots that were already standing around the far spot are not counted as arrivals. The
        // server sends the units already there in a create burst just after the teleport lands, so
        // let that burst settle first or every one of them reads as a pop-in.
        tokio::time::sleep(ARRIVAL_SETTLE).await;
        let mut watch = Watch::new(&mut inspect, &human).await?;
        let rebalanced = watch_until(
            &mut watch,
            &mut inspect,
            &human,
            ctx.population_timeout,
            |w| w.around(far.map, far.position) >= ctx.expect_bots,
        )
        .await?;
        watch.check()?;
        let at_far = watch.around(far.map, far.position);
        let left = watch.around(first.map, first.position);
        if !rebalanced {
            bail!(
                "only {at_far} of {} bots came to the far spot ({left} still at the first)",
                ctx.expect_bots
            );
        }
        tracing::info!(
            at_far,
            left_at_first = left,
            was_at_first = at_first,
            "human-moves-zones PASSED"
        );
        Ok(())
    }
    .await;
    let logout = human.logout().await;
    outcome?;
    logout.context("logging the human out")
}

#[cfg(test)]
mod tests {
    use super::{ALLIANCE_FAR_SPOT, ALLIANCE_SPOT, AROUND_RADIUS, HORDE_FAR_SPOT, HORDE_SPOT};
    use crate::path;

    /// The default far spot must lie beyond the "around" radius of the start, or the rebalance
    /// check passes with nothing moving (the first defaults, Goldshire and Razor Hill, did).
    #[test]
    fn the_default_far_spots_are_outside_the_start_spots_radius() {
        for (start, far) in [
            (ALLIANCE_SPOT, ALLIANCE_FAR_SPOT),
            (HORDE_SPOT, HORDE_FAR_SPOT),
        ] {
            assert_eq!(start.map, far.map);
            assert!(path::distance_2d(start.position, far.position) > AROUND_RADIUS);
        }
    }
}
