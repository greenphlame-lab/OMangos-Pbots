//! `town-life` (design D24): a human idles in a town and watches the bots live there.
//!
//! The human logs in, stands in a capital (Stormwind's or Orgrimmar's centre by default, or
//! `--spot` with `--zone-name`), joins the zone's General and Trade channels and `LookingForGroup`,
//! and idles for `--idle-mins`. Everything is read off the wire — what this player's client sees —
//! plus the inspect plane's bot directory for who logs in and out:
//!
//! * **errands** — a bot that stands within [`COUNTER_RADIUS`] of an auctioneer, banker, vendor,
//!   trainer, repairer or flight master for [`VISIT_DWELL`] visited it; at least
//!   `--expect-visits` visits, at `--expect-visit-kinds` or more kinds of counter;
//! * **idle social** — bots emoting (`SMSG_TEXT_EMOTE` / `SMSG_EMOTE`), and at least one bot sitting
//!   (`UNIT_FIELD_BYTES_1` stand state) or mounted (`UNIT_FIELD_MOUNTDISPLAYID`, arriving or
//!   leaving);
//! * **chatter** — every bot line in a channel is an `ai_playerbot_texts` suggestion line
//!   (`--texts-sql`, the playerbots checkout's catalog) in a channel its category posts to upstream
//!   ([`category_channels`]), and no channel carries two bot lines closer together than its
//!   interval (`--general-interval-secs` / `--trade-interval-secs` / `--lfg-interval-secs`, the
//!   world's `[playerbots.town_life]` values) — at least `--expect-channel-lines` lines in all;
//! * **turnover** — at least `--expect-turnover` bots log out and as many log in during the idle
//!   (the population model replacing bots that rode or flew out of town).
//!
//! Run it with no other human online, against a world whose `[playerbots.population]` puts most of
//! a human's bots in town (`town_share_in_town_pct`).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use benilla_protocol::messages;

use super::{Scenario, ScenarioCtx, ScenarioRun, Spot};
use crate::character::Faction;
use crate::human::Human;
use crate::inspect::Inspect;
use crate::path;
use crate::texts::Catalog;

pub const TOWN_LIFE: Scenario = Scenario {
    name: "town-life",
    summary: "a human idles in town: bots run errands, sit and emote, chatter at the configured rate, come and go",
    run: run_town_life,
};

/// A bot this close (ground yards) to a counter NPC is at it.
const COUNTER_RADIUS: f32 = 8.0;
/// A bot at a counter this long visited it.
const VISIT_DWELL: Duration = Duration::from_secs(5);
/// How often the scene is sampled.
const SAMPLE_EVERY: Duration = Duration::from_secs(1);
/// How often the bot directory is read (turnover).
const DIRECTORY_EVERY: Duration = Duration::from_secs(5);
/// Slack on a channel interval: lines are timestamped on arrival, not when the bot said them.
const INTERVAL_SLACK: Duration = Duration::from_secs(3);
/// How long a channel join may take to be confirmed.
const JOIN_TIMEOUT: Duration = Duration::from_secs(10);
/// `UNIT_STAND_STATE_SIT`.
const STAND_STATE_SIT: u8 = 1;

/// The default stages: each side's capital square (the bots' town-loiter points,
/// `crate::data::named_locations` in the omangos playerbot crate), with the zone name its
/// channels carry.
const ALLIANCE_TOWN: (Spot, &str) = (
    Spot {
        position: [-8833.4, 625.0, 94.0],
        map: 0,
    },
    "Stormwind City",
);
const HORDE_TOWN: (Spot, &str) = (
    Spot {
        position: [1629.9, -4373.4, 31.3],
        map: 1,
    },
    "Orgrimmar",
);

/// The counters (vanilla `UNIT_NPC_FLAG_*` bits) a town errand visits, with a label.
const COUNTERS: &[(u32, &str)] = &[
    (0x0000_1000, "auctioneer"),
    (0x0000_0100, "banker"),
    (0x0000_0004, "vendor"),
    (0x0000_0010, "trainer"),
    (0x0000_4000, "repairer"),
    (0x0000_0008, "flight master"),
];

/// The catalog categories a channel line may come from (`SuggestWhatToDoAction`).
fn is_chatter_category(name: &str) -> bool {
    name.starts_with("suggest_") || name == "thunderfury_spam"
}

/// A public channel the human listens to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Public {
    General,
    Trade,
    Lfg,
}

impl Public {
    /// Which of the three a joined channel name is (`General - <zone>`, `Trade - <zone>`,
    /// `LookingForGroup`).
    fn of(name: &str) -> Option<Self> {
        if name.starts_with("General") {
            Some(Self::General)
        } else if name.starts_with("Trade") {
            Some(Self::Trade)
        } else if name.eq_ignore_ascii_case("LookingForGroup") {
            Some(Self::Lfg)
        } else {
            None
        }
    }
}

/// The public channels a suggestion category posts to: its upstream `BroadcastHelper` channel list
/// (`BroadcastSuggestInstance` / `Quest` / `GrindReputation`: LFG, General; `GrindMaterials`:
/// Trade, LFG, General; `Sell`: Trade, General; `Something` / toxic / thunderfury: General — the
/// say, yell, guild and world routes post nothing a listener in town would read).
fn category_channels(category: &str) -> &'static [Public] {
    match category {
        "suggest_instance" | "suggest_quest" | "suggest_faction" => &[Public::Lfg, Public::General],
        "suggest_trade" => &[Public::Trade, Public::Lfg, Public::General],
        "suggest_sell" => &[Public::Trade, Public::General],
        _ => &[Public::General],
    }
}

/// The counter kind an NPC's flags make it, if any (first match in [`COUNTERS`] order).
fn counter_kind(npc_flags: u32) -> Option<&'static str> {
    COUNTERS
        .iter()
        .find(|(bit, _)| npc_flags & bit != 0)
        .map(|(_, label)| *label)
}

/// The first gap between consecutive arrival `times` that is shorter than `interval` (less
/// [`INTERVAL_SLACK`]), if any.
fn too_close(times: &[Instant], interval: Duration) -> Option<Duration> {
    times
        .windows(2)
        .filter_map(|w| match w {
            [a, b] => Some(b.saturating_duration_since(*a)),
            _ => None,
        })
        .find(|gap| *gap + INTERVAL_SLACK < interval)
}

fn run_town_life(ctx: ScenarioCtx) -> ScenarioRun {
    Box::pin(town_life(ctx))
}

/// What the idle saw.
#[derive(Default)]
struct Seen {
    /// (bot, counter npc) → how long it has stood there in one go, and since when.
    at_counter: HashMap<(u64, u64), Instant>,
    /// (bot, counter npc) pairs already counted as a visit, with the counter kind.
    visits: HashMap<(u64, u64), &'static str>,
    sat: HashSet<u64>,
    mounted: HashSet<u64>,
    logged_out: HashSet<u64>,
    logged_in: HashSet<u64>,
}

async fn town_life(ctx: ScenarioCtx) -> anyhow::Result<()> {
    let catalog = Catalog::load(&ctx.town.texts_sql).context(
        "loading the bot text catalog (pass --texts-sql to the playerbots checkout's \
         sql/world/ai_playerbot_texts.sql)",
    )?;
    tracing::info!(templates = catalog.len(), "loaded the bot text catalog");
    let mut inspect = Inspect::connect(&ctx.inspect_endpoint).await?;
    let mut directory: HashSet<u64> = inspect
        .list_bots()
        .await
        .context("reading the bot directory")?
        .into_iter()
        .map(|b| b.handle)
        .collect();

    let human = Human::login_or_create(&ctx.server, &ctx.account, &ctx.password, &ctx.character)
        .await
        .context("logging the human in")?;
    let faction = Faction::of_race_id(u32::from(human.view(|m| m.race)))
        .context("the human's race has no faction")?;
    let (default_spot, default_zone) = match faction {
        Faction::Alliance => ALLIANCE_TOWN,
        Faction::Horde => HORDE_TOWN,
    };
    let spot = ctx.spot.unwrap_or(default_spot);
    let zone = ctx
        .town
        .zone_name
        .clone()
        .unwrap_or_else(|| default_zone.to_owned());
    let outcome = async {
        human
            .gm_teleport(spot.position, spot.map)
            .await
            .context("staging the human in town")?;
        let channels = [
            (format!("General - {zone}"), ctx.town.general_interval),
            (format!("Trade - {zone}"), ctx.town.trade_interval),
            ("LookingForGroup".to_owned(), ctx.town.lfg_interval),
        ];
        let mut joined = Vec::new();
        for (name, _) in &channels {
            match human.join_channel(name, JOIN_TIMEOUT).await {
                Ok(()) => joined.push(name.clone()),
                Err(err) => tracing::warn!(channel = %name, %err, "could not join"),
            }
        }
        if joined.is_empty() {
            bail!("joined none of the channels {channels:?}");
        }
        tracing::info!(?joined, zone = %zone, idle = ?ctx.town.idle, "idling in town");

        let chat_cursor = human.view(crate::mirror::Mirror::chat_cursor);
        let emote_cursor = human.view(|m| m.emotes.len());
        let started = Instant::now();
        let deadline = started + ctx.town.idle;
        let mut seen = Seen::default();
        let mut next_directory = started;
        while Instant::now() < deadline {
            let now = Instant::now();
            if now >= next_directory {
                next_directory = now + DIRECTORY_EVERY;
                let current: HashSet<u64> = inspect
                    .list_bots()
                    .await?
                    .into_iter()
                    .map(|b| b.handle)
                    .collect();
                seen.logged_out.extend(directory.difference(&current));
                seen.logged_in.extend(current.difference(&directory));
                directory = current;
            }
            sample(&human, &directory, &mut seen, now);
            tokio::time::sleep(SAMPLE_EVERY).await;
        }

        // ── what the bots said and did ──
        let (lines, emoting) = human.view(|m| {
            let lines: Vec<(String, String, Instant, u64)> = m
                .chat_since(chat_cursor)
                .iter()
                .filter(|l| {
                    directory.contains(&l.sender_guid) || seen.logged_out.contains(&l.sender_guid)
                })
                .map(|l| {
                    (
                        if l.chat_type == messages::CHAT_MSG_CHANNEL {
                            l.channel.clone().unwrap_or_default()
                        } else {
                            format!("chat type {}", l.chat_type)
                        },
                        l.text.clone(),
                        l.received,
                        l.sender_guid,
                    )
                })
                .collect();
            let emoting: HashSet<u64> = m
                .emotes
                .get(emote_cursor..)
                .unwrap_or_default()
                .iter()
                .map(|emote| emote.guid)
                .filter(|g| directory.contains(g) || seen.logged_out.contains(g))
                .collect();
            (lines, emoting)
        });
        let mut problems: Vec<String> = Vec::new();
        let mut per_channel: HashMap<&str, Vec<Instant>> = HashMap::new();
        let mut channel_lines = 0usize;
        for (channel, text, at, _) in &lines {
            let Some((name, _)) = channels
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(channel))
            else {
                continue;
            };
            channel_lines += 1;
            per_channel.entry(name.as_str()).or_default().push(*at);
            let public = Public::of(name);
            let fits = |category: &str| {
                is_chatter_category(category)
                    && public.is_some_and(|p| category_channels(category).contains(&p))
            };
            match (
                catalog.category_of(text, fits),
                catalog.category_of(text, is_chatter_category),
            ) {
                (Some(category), _) => {
                    tracing::info!(channel = %name, category, line = %text, "bot chatter");
                }
                (None, Some(category)) => problems.push(format!(
                    "`{text}` ({category}) in {name}, a channel {category} never posts to"
                )),
                (None, None) => problems.push(format!("`{text}` in {name} is no suggestion line")),
            }
        }
        for (name, interval) in &channels {
            if let Some(gap) = per_channel
                .get(name.as_str())
                .and_then(|t| too_close(t, *interval))
            {
                problems.push(format!(
                    "two bot lines in {name} only {gap:?} apart (interval {interval:?})"
                ));
            }
        }
        for (channel, text, _, _) in lines.iter().filter(|(c, ..)| c.starts_with("chat type")) {
            let category = catalog
                .category_of(text, |_| true)
                .unwrap_or("not in the catalog");
            tracing::info!(%channel, category, line = %text, "bot said");
        }

        let kinds: HashSet<&str> = seen.visits.values().copied().collect();
        tracing::info!(
            visits = seen.visits.len(),
            ?kinds,
            sat = seen.sat.len(),
            emoted = emoting.len(),
            mounted = seen.mounted.len(),
            channel_lines,
            logged_out = seen.logged_out.len(),
            logged_in = seen.logged_in.len(),
            "town-life summary"
        );
        if seen.visits.len() < ctx.town.expect_visits
            || kinds.len() < ctx.town.expect_visit_kinds.min(ctx.town.expect_visits)
        {
            problems.push(format!(
                "only {} counter visit(s), at {kinds:?} (want {} at {} or more kinds)",
                seen.visits.len(),
                ctx.town.expect_visits,
                ctx.town.expect_visit_kinds
            ));
        }
        if emoting.is_empty() {
            problems.push("no bot emoted".to_owned());
        }
        if seen.sat.is_empty() && seen.mounted.is_empty() {
            problems.push("no bot sat down or rode a mount".to_owned());
        }
        if channel_lines < ctx.town.expect_channel_lines {
            problems.push(format!(
                "{channel_lines} bot channel line(s), want at least {}",
                ctx.town.expect_channel_lines
            ));
        }
        if seen.logged_out.len() < ctx.town.expect_turnover
            || seen.logged_in.len() < ctx.town.expect_turnover
        {
            problems.push(format!(
                "turnover: {} bot(s) left and {} arrived, want {} each",
                seen.logged_out.len(),
                seen.logged_in.len(),
                ctx.town.expect_turnover
            ));
        }
        if problems.is_empty() {
            tracing::info!("town-life PASSED");
            Ok(())
        } else {
            for p in &problems {
                tracing::error!(problem = %p, "town-life");
            }
            bail!("town-life: {}", problems.join("; "))
        }
    }
    .await;
    let logout = human.logout().await;
    outcome?;
    logout.context("logging the human out")
}

/// One look around: who stands at which counter, who sits, who is mounted.
fn sample(human: &Human, bots: &HashSet<u64>, seen: &mut Seen, now: Instant) {
    human.view(|m| {
        let counters: Vec<(u64, path::Pos, &'static str)> = m
            .units
            .values()
            .filter(|u| !u.is_player())
            .filter_map(|u| {
                counter_kind(u.fields.unit_npc_flags()).map(|k| (u.guid, u.position(now), k))
            })
            .collect();
        let mut here: HashSet<(u64, u64)> = HashSet::new();
        for bot in m
            .units
            .values()
            .filter(|u| u.is_player() && bots.contains(&u.guid))
        {
            if bot.fields.unit_stand_state() == STAND_STATE_SIT {
                seen.sat.insert(bot.guid);
            }
            if bot.fields.unit_mount_display_id() != 0 {
                seen.mounted.insert(bot.guid);
            }
            let at = bot.position(now);
            for (npc, pos, kind) in &counters {
                if path::distance_2d(at, *pos) <= COUNTER_RADIUS {
                    let key = (bot.guid, *npc);
                    here.insert(key);
                    let since = *seen.at_counter.entry(key).or_insert(now);
                    if now.saturating_duration_since(since) >= VISIT_DWELL {
                        seen.visits.entry(key).or_insert(kind);
                    }
                }
            }
        }
        seen.at_counter.retain(|key, _| here.contains(key));
    });
}

/// The `town-life` options.
#[derive(Debug, Clone)]
pub struct TownLifeOptions {
    pub idle: Duration,
    pub texts_sql: PathBuf,
    /// The zone name the town's channels carry (`General - <zone>`); `None` uses the default
    /// town's.
    pub zone_name: Option<String>,
    pub general_interval: Duration,
    pub trade_interval: Duration,
    pub lfg_interval: Duration,
    pub expect_visits: usize,
    pub expect_visit_kinds: usize,
    pub expect_channel_lines: usize,
    pub expect_turnover: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_counter_is_known_by_its_npc_flag() {
        assert_eq!(counter_kind(0x1000), Some("auctioneer"));
        assert_eq!(counter_kind(0x0100 | 0x0001), Some("banker"));
        assert_eq!(counter_kind(0x0004 | 0x4000), Some("vendor"));
        assert_eq!(
            counter_kind(0x0001),
            None,
            "a gossip-only NPC is no counter"
        );
    }

    #[test]
    fn two_lines_inside_the_interval_are_too_close() {
        let t0 = Instant::now();
        let ok = [
            t0,
            t0 + Duration::from_secs(90),
            t0 + Duration::from_secs(200),
        ];
        assert_eq!(too_close(&ok, Duration::from_secs(90)), None);
        let bad = [t0, t0 + Duration::from_secs(30)];
        assert_eq!(
            too_close(&bad, Duration::from_secs(90)),
            Some(Duration::from_secs(30))
        );
    }

    #[test]
    fn each_suggestion_category_posts_only_to_its_upstream_channels() {
        assert_eq!(
            Public::of("General - Stormwind City"),
            Some(Public::General)
        );
        assert_eq!(Public::of("Trade - Stormwind City"), Some(Public::Trade));
        assert_eq!(Public::of("LookingForGroup"), Some(Public::Lfg));
        assert!(category_channels("suggest_trade").contains(&Public::Lfg));
        assert!(!category_channels("suggest_sell").contains(&Public::Lfg));
        assert!(!category_channels("suggest_instance").contains(&Public::Trade));
        assert_eq!(category_channels("suggest_something"), &[Public::General]);
    }

    #[test]
    fn channel_lines_must_be_suggestions() {
        assert!(is_chatter_category("suggest_instance"));
        assert!(is_chatter_category("thunderfury_spam"));
        assert!(!is_chatter_category("hello"));
    }
}
