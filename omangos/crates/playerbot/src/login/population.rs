//! The population model around humans (design D19-D22): how many random bots are online, where
//! each one logs in, and when it leaves.
//!
//! This is this server's own layer over the ported `PlayerBotLoginMgr` — upstream's
//! `randomBotLoginWithPlayer` made the default and taken further. The login manager owns every
//! random-bot login and logout ([`super::manager`]); with `[playerbots.population].enabled` it asks
//! the [`PopulationPlanner`] here, once per tick, what to do:
//!
//! * **How many** — [`population_target`]: `per_human` bots per online human for the first
//!   `shrink_after` humans, `per_human_after_shrink` for each one after, never above `cap` (D20).
//!   No human online: the population is held for `empty_grace_secs`, then it is zero (D19).
//! * **Where** — each human placed on a continent gets an even share of the target, split between
//!   their nearest friendly town (innkeepers, flight masters, auctioneers, bankers) and the wild
//!   around them — town-heavy while they stand in a town, wild-heavy while they do not
//!   ([`split_kinds`]). A wild bot logs in on a teleport-cache row of exactly its level near the
//!   human, so wild levels fit the zone; a town takes any level (D21). Every spot is at least
//!   `spawn_min_distance` (never under 175) yards from every human, and the bot is placed there
//!   BEFORE it enters the world, so nobody sees it appear (D22).
//! * **Whose side** — no bot ever stands on the other side's land: the `AreaTable` team of the
//!   spot's zone ([`LoginWorld::zone_team_at`]) must be its own side or contested, at every level.
//!   Town bots and get-a-group bots are the human's side. Wild bots are the human's side too in
//!   their own zones and in contested ones; round a human standing on the OTHER side's land they are
//!   that land's own side — a Horde GM in Westfall meets the Alliance who live there ([`wild_team`]).
//! * **Familiar faces** — a human who has met a bot before gets it again when it still fits:
//!   the human → bot memory is persisted ([`LoginWorld::load_affinity`]).
//! * **Left behind** — a bot farther than `left_behind_distance` from the human it was placed for
//!   (or whose human left) is left behind. When its own human needs bots again it is moved on to
//!   them straight away; any other left-behind bot lingers `drift_after_secs`, then is moved to a
//!   human who needs one it fits, or logs out where no human can see it.
//!
//! * **Asked to leave** — a bot whose brain asked to log out ([`super::retire`]: a dead wild bot
//!   that cannot revive unseen, design D23) is logged out on the next tick it is out of sight.
//!
//! Nothing here touches a bot in a group with a human, one pinned online by an operator
//! (`.bot add` / `.bot always`), or one fighting a battleground ([`may_log_out`]).
//!
//! Everything is pure over a [`WorldSnapshot`] and the [`LoginWorld`] seam, so the whole policy is
//! unit-tested against the mock.

use std::collections::{BTreeMap, BTreeSet};

use playerbot_world::{GroupNeedOrder, LoginSpot, LoginWorld, WildSpot, ZoneTeam, zone_team};

use crate::config::BotConfig;
use crate::config::toml::Population;
use crate::login::state::{LoginState, PlayerLoginInfo};

/// Radius (yards) around a human inside which a bot is on their screen: the client's create box
/// (~141 yd broad-phase diagonal) with margin. Matches world-core's `HUMAN_RENDER_KEEPOUT`; a bot
/// is never logged in, moved or logged out inside it.
pub const HUMAN_RENDER_KEEPOUT: f32 = 175.0;

/// How far (yards) a human may move before their placement context (town or wild, the spots
/// around them) is worked out again.
const CONTEXT_REFRESH_DISTANCE: f32 = 100.0;

/// The longest a placement context is reused, seconds.
const CONTEXT_REFRESH_SECS: u64 = 60;

/// Anchors within this many yards of the nearest one belong to the same town.
const TOWN_CLUSTER_RADIUS: f32 = 300.0;

/// How many wild spots one context query reads.
const WILD_QUERY_LIMIT: u32 = 600;

/// How far (yards) from its NPC a town bot stands.
const TOWN_SPOT_OFFSET: f32 = 4.0;

/// Ticks a chosen login waits for its character holder before the choice is dropped.
const PENDING_LOGIN_TICKS: u32 = 10;

/// How long (seconds) a `.bot always` read is trusted.
const ALWAYS_CACHE_SECS: u64 = 60;

/// `BotAlwaysOnline::ACTIVE`, the `always` KV value of a bot pinned online.
const ALWAYS_ACTIVE: u32 = 1;

/// How often (seconds) a bot logged in for a party need is told to answer it again while it is not
/// yet in the human's group.
const NEED_REANSWER_SECS: u64 = 5;

/// How long (seconds) a "never levelled" read is trusted. It only ever turns false, and only while
/// the bot is in the world (its first randomize), where the cache entry is dropped anyway.
const NEVER_LEVELLED_CACHE_SECS: u64 = 60;

/// One online human, as the registry directory sees them.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct HumanView {
    /// Low guid.
    pub guid: u32,
    /// Map id.
    pub map_id: u32,
    /// Map copy (`0` = the continent).
    pub instance_id: u32,
    /// World x.
    pub x: f32,
    /// World y.
    pub y: f32,
    /// World z.
    pub z: f32,
    /// Race id (decides the human's side).
    pub race: u8,
    /// Level.
    pub level: u32,
    /// Group id (`0` = ungrouped).
    pub group_id: u32,
    /// Guild id (`0` = guildless).
    pub guild_id: u32,
}

/// One online bot, as the registry directory sees it.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct BotView {
    /// Low guid.
    pub guid: u32,
    /// Map id.
    pub map_id: u32,
    /// Map copy (`0` = the continent).
    pub instance_id: u32,
    /// World x.
    pub x: f32,
    /// World y.
    pub y: f32,
    /// World z.
    pub z: f32,
    /// Live level.
    pub level: u32,
    /// In a group that holds a human: the human's bot, never the population's to move.
    pub grouped_with_human: bool,
    /// Inside a battleground that is still being fought.
    pub in_battleground: bool,
    /// Left town and out of every human's sight, waiting to be logged out (design D24,
    /// `crate::town_life::departures`).
    pub departed: bool,
}

/// One tick's view of the world: every online human and bot, and the wall clock.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorldSnapshot {
    /// Online humans.
    pub humans: Vec<HumanView>,
    /// Online bots.
    pub bots: Vec<BotView>,
    /// Unix seconds.
    pub now_s: u64,
}

/// Where a bot was placed for its human.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SpotKind {
    /// Near an innkeeper, flight master, auctioneer or banker of the human's nearest friendly town.
    Town,
    /// On a zone-appropriate spot in the wild around the human.
    Wild,
}

/// What the planner decided this tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PopulationPlan {
    /// Bots to log in now, each at its spot (`None` = where it logged out: a human's groupmate
    /// coming back to its party).
    pub logins: Vec<(u32, Option<LoginSpot>)>,
    /// Bots to log out now.
    pub logouts: Vec<u32>,
    /// Online bots to move now.
    pub relocations: Vec<(u32, LoginSpot)>,
}

/// `per_human` bots for each of the first `shrink_after` humans, `per_human_after_shrink` for each
/// one after, never more than `cap` nor `ceiling` — the target random-bot population for `humans`
/// online humans (design D20).
#[must_use]
pub fn population_target(humans: u32, cfg: &Population, ceiling: u32) -> u32 {
    let early = humans.min(cfg.shrink_after);
    let late = humans.saturating_sub(cfg.shrink_after);
    cfg.per_human
        .saturating_mul(early)
        .saturating_add(cfg.per_human_after_shrink.saturating_mul(late))
        .min(cfg.cap)
        .min(ceiling)
}

/// `share` bots for one human split into `(town, wild)`: `town_share_in_town_pct` percent in town
/// while the human is in a town, `town_share_in_wild_pct` percent while they are in the wild, the
/// rest in the wild (design D22).
#[must_use]
pub fn split_kinds(share: u32, in_town: bool, cfg: &Population) -> (u32, u32) {
    let pct = if in_town {
        cfg.town_share_in_town_pct
    } else {
        cfg.town_share_in_wild_pct
    }
    .min(100);
    let town = (share.saturating_mul(pct) + 50) / 100;
    (town, share - town)
}

/// `target` shared evenly across `humans` humans, the remainder to the first ones.
#[must_use]
pub fn split_share(target: u32, humans: usize) -> Vec<u32> {
    let Ok(n) = u32::try_from(humans) else {
        return Vec::new();
    };
    if n == 0 {
        return Vec::new();
    }
    let (each, rest) = (target / n, target % n);
    (0..n).map(|i| each + u32::from(i < rest)).collect()
}

/// `0` Alliance, `1` Horde — the side a race plays on (the `Player::GetTeam` convention).
#[must_use]
pub const fn team_of_race(race: u8) -> u32 {
    match race {
        zone_team::RACE_HUMAN
        | zone_team::RACE_DWARF
        | zone_team::RACE_NIGHT_ELF
        | zone_team::RACE_GNOME => zone_team::TEAM_ALLIANCE,
        _ => zone_team::TEAM_HORDE,
    }
}

/// The continents a human is placed on (Eastern Kingdoms, Kalimdor). A human in an instance or a
/// battleground still keeps the realm populated, but no bots are placed around them there.
#[must_use]
pub const fn is_continent(map_id: u32, instance_id: u32) -> bool {
    instance_id == 0 && (map_id == 0 || map_id == 1)
}

/// Whether a point on `(map_id, instance_id)` lies within `radius` (ground distance) of any human.
#[must_use]
pub fn near_any_human(
    humans: &[HumanView],
    map_id: u32,
    instance_id: u32,
    x: f32,
    y: f32,
    radius: f32,
) -> bool {
    let r_sq = radius * radius;
    humans.iter().any(|h| {
        h.map_id == map_id
            && h.instance_id == instance_id
            && (h.x - x).powi(2) + (h.y - y).powi(2) <= r_sq
    })
}

/// The one gate every population logout passes: never a bot a human could see go, never a human's
/// own bot (grouped with them), never one pinned online by an operator (`.bot add` / `.bot always`),
/// never one in a running battleground.
///
/// The battleground arm is an upstream bug fixed here (`UPSTREAM_BUGS` U127):
/// `PlayerbotLoginMgr.cpp` has no `BattleGround` reference at all, and evicting a mid-match bot
/// costs it the deserter debuff. The `.bot always` arm mirrors upstream's `IsFreeAltBot` early
/// return in `RandomPlayerbotMgr::ProcessBot(uint32)`.
#[must_use]
pub fn may_log_out(view: &BotView, humans: &[HumanView], pinned: bool, always: bool) -> bool {
    !view.grouped_with_human
        && !view.in_battleground
        && !pinned
        && !always
        && !near_any_human(
            humans,
            view.map_id,
            view.instance_id,
            view.x,
            view.y,
            HUMAN_RENDER_KEEPOUT,
        )
}

/// `splitmix64` — the planner's deterministic shuffle key.
const fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A uniform pick in `0..len` from `key`.
fn pick_index(key: u64, len: usize) -> Option<usize> {
    let len64 = u64::try_from(len).ok().filter(|&l| l > 0)?;
    usize::try_from(key % len64).ok()
}

/// A place a bot may be put, with whose land it is ([`LoginWorld::zone_team_at`], read once when the
/// context is built rather than once per candidate bot).
#[derive(Copy, Clone, Debug, PartialEq)]
struct Sided<T> {
    at: T,
    side: ZoneTeam,
}

/// What the planner knows about the ground around one human.
#[derive(Clone, Debug)]
struct HumanContext {
    map_id: u32,
    x: f32,
    y: f32,
    refreshed_s: u64,
    in_town: bool,
    /// Whose land the human stands on.
    side: ZoneTeam,
    /// Town bot spots: around the anchors of the nearest friendly town.
    town: Vec<Sided<LoginSpot>>,
    /// Zone-appropriate wild spots around the human.
    wild: Vec<Sided<WildSpot>>,
}

/// Who a bot was placed for, and how.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Assignment {
    human: u32,
    kind: SpotKind,
}

/// A login chosen but still waiting for its character holder.
#[derive(Copy, Clone, Debug, PartialEq)]
struct PendingLogin {
    human: u32,
    kind: SpotKind,
    spot: Option<LoginSpot>,
    ticks: u32,
}

/// A human's demand this tick.
#[derive(Clone, Debug)]
struct Demand {
    human: HumanView,
    /// The side of the town bots: always the human's own, in a town friendly to them.
    town_team: u32,
    /// The side of the wild bots ([`wild_team`]): the human's own, unless they stand on the other
    /// side's land, which is filled with its own inhabitants.
    wild_team: u32,
    town: u32,
    wild: u32,
}

impl Demand {
    /// The side a bot placed as `kind` for this human is on.
    const fn team_for(&self, kind: SpotKind) -> u32 {
        match kind {
            SpotKind::Town => self.town_team,
            SpotKind::Wild => self.wild_team,
        }
    }
}

/// The side whose bots fill the wild around a human of `human_team` standing on land of `side`: the
/// land's own side when it is the OTHER side's (a Horde GM in Westfall meets Alliance bots, the
/// people who live there — Horde bots cannot stand there at all), else the human's own (their own
/// zones and contested ones, where their bots are the ones they group with and the get-a-group
/// needs draw on). Design D22.
#[must_use]
const fn wild_team(human_team: u32, side: ZoneTeam) -> u32 {
    match side.owner() {
        Some(owner) => owner,
        None => human_team,
    }
}

/// A group need the planner is serving: the order, when it came, and the bot logged in for it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OpenNeed {
    order: GroupNeedOrder,
    since_s: u64,
    bot: Option<u32>,
    /// When the bot was last told to answer (unix seconds).
    answered_s: Option<u64>,
}

/// The first build a never-levelled bot is logged in with (design D21, [`shared::first_build`]):
/// the level of the place it was chosen for, and, for a group need, the talent tab that plays the
/// role asked for (`None`: its factory rolls one, as for any random bot).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FirstBuild {
    level: u32,
    spec_tab: Option<u32>,
}

/// The talent tabs of `cls` that play LFG `role`, by the same reading [`offline_role`] gives a
/// levelled bot's spec: protection warrior or paladin tank; holy / discipline priest, holy paladin,
/// restoration shaman or druid heal; every other tab deals damage.
fn role_tabs(cls: u8, role: u8) -> Vec<u32> {
    (0..3)
        .filter(|&tab| crate::lfg::lfg_role_of(crate::lfg::player_roles(cls, tab)) == role)
        .collect()
}

/// The role an offline bot plays: by the talent tab its factory picked (`specNo`, stored as tab + 1)
/// or, before any pick, its class's default tab. upstream: `AiFactory::GetPlayerRoles`.
fn offline_role(world: &dyn LoginWorld, info: &PlayerLoginInfo) -> u8 {
    let level = u8::try_from(info.level).unwrap_or(u8::MAX);
    let tab = match world.random_mgr_get_value(info.guid, "specNo") {
        0 => shared::lfg_roles::highest_talent_tab(info.cls, level, [0; 3]),
        stored => stored - 1,
    };
    crate::lfg::lfg_role_of(crate::lfg::player_roles(info.cls, tab))
}

/// The population model's memory across ticks. Owned by the login manager (one thread).
#[derive(Debug, Default)]
pub struct PopulationPlanner {
    /// When a human was last online (unix seconds), for the empty-realm grace.
    last_human_seen_s: Option<u64>,
    assignments: BTreeMap<u32, Assignment>,
    /// Bot → since when it has been left behind.
    left_behind: BTreeMap<u32, u64>,
    contexts: BTreeMap<u32, HumanContext>,
    /// Human → the bots they have met (familiar faces), loaded once per session.
    affinity: BTreeMap<u32, Vec<(u32, u32)>>,
    pending: BTreeMap<u32, PendingLogin>,
    /// Bot → when its time in the world is up (`random_bot_timed_logout`).
    in_world_until: BTreeMap<u32, u64>,
    always_cache: BTreeMap<u32, (bool, u64)>,
    /// Bot → until when (unix seconds) it is not logged in again: it left town and was logged out,
    /// so the bot that arrives in its place is someone else (`away_after_leaving_secs`).
    away_until: BTreeMap<u32, u64>,
    /// Group needs no online bot could fill (design D26 "spawn on demand").
    needs: Vec<OpenNeed>,
    /// Bot → whether it has never been levelled, and when that was read ([`Self::never_levelled`]).
    never_levelled_cache: BTreeMap<u32, (bool, u64)>,
    tick: u64,
}

impl PopulationPlanner {
    /// A planner with no memory.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Serve `order`: log in a bot that fits it near the human (deduplicated per human and role
    /// while one is being found).
    pub fn add_need(&mut self, order: GroupNeedOrder, now_s: u64) {
        let open = self
            .needs
            .iter()
            .any(|n| n.order.human == order.human && n.order.role == order.role && n.bot.is_none());
        if !open {
            self.needs.push(OpenNeed {
                order,
                since_s: now_s,
                bot: None,
                answered_s: None,
            });
        }
    }

    /// The group needs still being served.
    #[must_use]
    pub fn open_needs(&self) -> usize {
        self.needs.len()
    }

    /// The bots currently placed for `human`.
    #[must_use]
    pub fn placed_for(&self, human: u32) -> Vec<u32> {
        self.assignments
            .iter()
            .filter(|(_, a)| a.human == human)
            .map(|(&bot, _)| bot)
            .collect()
    }

    /// Whether `bot` is currently left behind.
    #[must_use]
    pub fn is_left_behind(&self, bot: u32) -> bool {
        self.left_behind.contains_key(&bot)
    }

    /// Whether `bot` is pinned online by `.bot always` (the `always` KV), read through a short cache.
    fn always_active(&mut self, world: &dyn LoginWorld, bot: u32, now: u64) -> bool {
        if let Some(&(value, at)) = self.always_cache.get(&bot)
            && now.saturating_sub(at) < ALWAYS_CACHE_SECS
        {
            return value;
        }
        let value = world.random_mgr_get_value(bot, "always") == ALWAYS_ACTIVE;
        self.always_cache.insert(bot, (value, now));
        value
    }

    /// The offline bots of `pool` that have never been levelled: still at the starting level and
    /// never through their first randomize (no `randomize` or `level` KV). Such a bot takes its first
    /// level from the place it is logged in for (design D21: it is not a misfit being re-levelled,
    /// it has no level yet). Nothing is fresh while random levels are off — its first randomize
    /// would never run. upstream: `RandomPlayerbotMgr::ProcessBot(Player*)` randomizes a bot whose
    /// `randomize` event is unset; `RandomizeFirst` gives it its level.
    fn never_levelled(
        &mut self,
        world: &dyn LoginWorld,
        cfg: &BotConfig,
        pool: &BTreeMap<u32, PlayerLoginInfo>,
        now: u64,
    ) -> BTreeSet<u32> {
        if cfg.disable_random_levels {
            return BTreeSet::new();
        }
        let mut fresh = BTreeSet::new();
        for info in pool.values() {
            if info.login_state != LoginState::Offline || info.level > cfg.randombot_starting_level
            {
                continue;
            }
            let cached = self
                .never_levelled_cache
                .get(&info.guid)
                .filter(|&&(_, at)| now.saturating_sub(at) < NEVER_LEVELLED_CACHE_SECS)
                .map(|&(value, _)| value);
            let value = cached.unwrap_or_else(|| {
                let value = world.random_mgr_get_value(info.guid, "randomize") == 0
                    && world.random_mgr_get_value(info.guid, "level") == 0;
                self.never_levelled_cache.insert(info.guid, (value, now));
                value
            });
            if value {
                fresh.insert(info.guid);
            }
        }
        fresh
    }

    /// Leave `build` for `bot`'s first randomize and first factory pass to take
    /// ([`shared::first_build`]).
    fn pin_first_build(world: &dyn LoginWorld, bot: u32, build: FirstBuild) {
        use shared::first_build::{FIRST_BUILD_TTL_SECS, FIRST_LEVEL_KEY, FIRST_SPEC_KEY};
        world.random_mgr_set_value(bot, FIRST_LEVEL_KEY, build.level, FIRST_BUILD_TTL_SECS);
        if let Some(tab) = build.spec_tab {
            world.random_mgr_set_value(bot, FIRST_SPEC_KEY, tab + 1, FIRST_BUILD_TTL_SECS);
        }
    }

    /// Work out (or reuse) the placement context around `human`.
    fn context_for(
        &mut self,
        world: &dyn LoginWorld,
        cfg: &Population,
        human: &HumanView,
        now: u64,
    ) -> &HumanContext {
        let stale = self.contexts.get(&human.guid).is_none_or(|ctx| {
            ctx.map_id != human.map_id
                || (ctx.x - human.x).powi(2) + (ctx.y - human.y).powi(2)
                    > CONTEXT_REFRESH_DISTANCE * CONTEXT_REFRESH_DISTANCE
                || now.saturating_sub(ctx.refreshed_s) > CONTEXT_REFRESH_SECS
        });
        if stale {
            let team = team_of_race(human.race);
            let anchors =
                world.town_anchors(human.map_id, human.x, human.y, cfg.town_search_radius, team);
            let in_town = anchors.first().is_some_and(|a| {
                (a.spot.x - human.x).powi(2) + (a.spot.y - human.y).powi(2)
                    <= cfg.town_radius * cfg.town_radius
            });
            let sided = |spot: LoginSpot| world.zone_team_at(spot.map_id, spot.x, spot.y);
            let town = anchors.first().map_or_else(Vec::new, |nearest| {
                let cluster_sq = TOWN_CLUSTER_RADIUS * TOWN_CLUSTER_RADIUS;
                anchors
                    .iter()
                    .filter(|a| {
                        (a.spot.x - nearest.spot.x).powi(2) + (a.spot.y - nearest.spot.y).powi(2)
                            <= cluster_sq
                    })
                    .enumerate()
                    .map(|(i, a)| {
                        let at = town_spot_near(a.spot, i);
                        Sided {
                            at,
                            side: sided(at),
                        }
                    })
                    .collect()
            });
            let wild = world
                .wild_spots(
                    human.map_id,
                    human.x,
                    human.y,
                    spawn_min(cfg),
                    cfg.wild_max_distance.max(spawn_min(cfg)),
                    WILD_QUERY_LIMIT,
                )
                .into_iter()
                .map(|at| Sided {
                    at,
                    side: sided(at.spot),
                })
                .collect();
            let side = world.zone_team_at(human.map_id, human.x, human.y);
            self.contexts.insert(
                human.guid,
                HumanContext {
                    map_id: human.map_id,
                    x: human.x,
                    y: human.y,
                    refreshed_s: now,
                    in_town,
                    side,
                    town,
                    wild,
                },
            );
        }
        self.contexts
            .get(&human.guid)
            .expect("the context was just inserted or was already present")
    }

    /// The familiar faces of `human`, loaded on first use this session.
    fn affinity_of(&mut self, world: &dyn LoginWorld, human: u32) -> &[(u32, u32)] {
        self.affinity
            .entry(human)
            .or_insert_with(|| world.load_affinity(human))
    }

    /// One tick of the population model: decide which bots log in (and where), which move, which
    /// log out. `pool` is the login manager's candidate pool (login states already reconciled
    /// against the live roster), `pinned` the operator-pinned bots, `in_flight` the logins already
    /// on their way.
    #[expect(
        clippy::too_many_lines,
        reason = "one linear per-tick pass: forget → target → classify → drift → fill; the steps share \
                  the tick's budgets and counts, and splitting them scatters that bookkeeping"
    )]
    pub fn plan(
        &mut self,
        cfg: &BotConfig,
        world: &dyn LoginWorld,
        pool: &mut BTreeMap<u32, PlayerLoginInfo>,
        snapshot: &WorldSnapshot,
        pinned: &BTreeSet<u32>,
        in_flight: &BTreeSet<u32>,
    ) -> PopulationPlan {
        let pc = &cfg.population;
        let now = snapshot.now_s;
        self.away_until.retain(|_, &mut until| until > now);
        self.tick = self.tick.wrapping_add(1);
        let humans = &snapshot.humans;
        let mut plan = PopulationPlan::default();

        // ── forget what no longer exists ──
        let online: BTreeMap<u32, &BotView> = snapshot.bots.iter().map(|b| (b.guid, b)).collect();
        let human_ids: BTreeSet<u32> = humans.iter().map(|h| h.guid).collect();
        self.contexts.retain(|h, _| human_ids.contains(h));
        self.affinity.retain(|h, _| human_ids.contains(h));
        self.assignments.retain(|b, _| online.contains_key(b));
        self.left_behind.retain(|b, _| online.contains_key(b));
        self.in_world_until.retain(|b, _| online.contains_key(b));
        self.pending.retain(|b, p| {
            p.ticks += 1;
            !online.contains_key(b) && p.ticks <= PENDING_LOGIN_TICKS
        });
        // ── group needs: a bot logged in for one answers it once it is in; stale ones go ──
        let need_ttl = u64::from(cfg.get_a_group.spawn_ttl_secs);
        self.needs
            .retain(|n| now.saturating_sub(n.since_s) < need_ttl);
        // A bot answers once it is in the world AT a level the need takes: a never-levelled one
        // logs in at the starting level and only reaches its pinned level with its first randomize.
        // A party need is answered again every `NEED_REANSWER_SECS` until the bot is in the human's
        // group: its brain weighs the answer by the role it plays NOW, and a fresh bot's role
        // converges to its new talents only on the brain's next spec re-sync — an answer that came
        // first was skipped silently and the need was gone (the live "nobody answered `need tank`"
        // with the right protection warrior standing there). A queue need is answered once.
        let pending = &self.pending;
        self.needs.retain_mut(|need| {
            let Some(bot) = need.bot else {
                return true;
            };
            let Some(view) = online.get(&bot) else {
                // A login that will never land — its holder load failed, or the wait for it ran
                // out — leaves the need to be served again by someone else; it used to keep the
                // need booked on a bot that never came (live: `need dps` went unanswered for its
                // whole window after a "no holder slot" login).
                if !pending.contains_key(&bot) && !in_flight.contains(&bot) {
                    need.bot = None;
                    need.answered_s = None;
                }
                return true;
            };
            if view.grouped_with_human {
                return false;
            }
            let fits = (need.order.min_level..=need.order.max_level).contains(&view.level);
            let due = need
                .answered_s
                .is_none_or(|at| now.saturating_sub(at) >= NEED_REANSWER_SECS);
            if fits && due {
                world.answer_group_need(bot, &need.order);
                need.answered_s = Some(now);
                return !need.order.via_queue;
            }
            true
        });
        // The live level of every online bot, so a later placement knows where it fits now.
        for view in online.values() {
            self.never_levelled_cache.remove(&view.guid);
            if let Some(info) = pool.get_mut(&view.guid)
                && view.level > 0
            {
                info.level = view.level;
            }
        }
        self.never_levelled_cache
            .retain(|bot, _| pool.contains_key(bot));
        let fresh = self.never_levelled(world, cfg, pool, now);

        // ── how many ──
        let ceiling = world.max_online_bot_count();
        let target = if humans.is_empty() {
            match self.last_human_seen_s {
                Some(seen) if now.saturating_sub(seen) < u64::from(pc.empty_grace_secs) => {
                    // The grace: nobody is online, but someone may be back in a moment. Hold the
                    // population exactly as it is — no logins, no logouts, no moves.
                    return plan;
                }
                _ => 0,
            }
        } else {
            self.last_human_seen_s = Some(now);
            let n = u32::try_from(humans.len()).unwrap_or(u32::MAX);
            population_target(n, pc, ceiling)
        };

        // ── who is free to manage ──
        let free: Vec<&BotView> = online
            .values()
            .copied()
            .filter(|v| !v.grouped_with_human && !v.in_battleground && !pinned.contains(&v.guid))
            .collect();
        let free_set: BTreeSet<u32> = free.iter().map(|v| v.guid).collect();
        self.assignments.retain(|b, _| free_set.contains(b));
        self.left_behind.retain(|b, _| free_set.contains(b));
        let landing = in_flight.iter().filter(|g| !online.contains_key(g)).count();
        let mut free_total =
            u32::try_from(free.len() + landing + self.pending.len()).unwrap_or(u32::MAX);

        let placeable: Vec<HumanView> = humans
            .iter()
            .filter(|h| is_continent(h.map_id, h.instance_id))
            .copied()
            .collect();

        // ── left behind / adopted / expired ──
        let left_sq = pc.left_behind_distance * pc.left_behind_distance;
        let mut expired: Vec<u32> = Vec::new();
        for view in &free {
            let assignment = self.assignments.get(&view.guid).copied();
            let owner = assignment.and_then(|a| humans.iter().find(|h| h.guid == a.human));
            let left = match owner {
                Some(h) => {
                    let dist_sq = (h.x - view.x).powi(2) + (h.y - view.y).powi(2);
                    // A town bot placed for the human's last town (Goldshire, while they quested
                    // in Northshire) is no town life in the town they have walked into
                    // (Stormwind): it never comes over and holds the share fresh town bots need
                    // (live town-life after a wild run: five town bots online, two of them at the
                    // Goldshire inn, none at the human's counters). Left behind, it follows them
                    // unseen into a spot of their town, as any left-behind bot does.
                    let elsewhere = assignment.is_some_and(|a| {
                        in_another_town(
                            a.kind,
                            self.contexts.get(&h.guid).is_some_and(|c| c.in_town),
                            dist_sq,
                            pc,
                        )
                    });
                    h.map_id != view.map_id
                        || h.instance_id != view.instance_id
                        || dist_sq > left_sq
                        || elsewhere
                }
                None if self.assignments.contains_key(&view.guid) => true,
                None => {
                    // A bot nobody placed (logged in by an operator then released, or online since
                    // before this planner): adopt it for the nearest human it is near, else it is a
                    // stray and drifts like any left-behind bot.
                    let nearest = placeable
                        .iter()
                        .filter(|h| h.map_id == view.map_id && h.instance_id == view.instance_id)
                        .map(|h| ((h.x - view.x).powi(2) + (h.y - view.y).powi(2), h.guid))
                        .filter(|(d, _)| *d <= left_sq)
                        .min_by(|a, b| a.0.total_cmp(&b.0));
                    if let Some((_, human)) = nearest {
                        self.assignments.insert(
                            view.guid,
                            Assignment {
                                human,
                                kind: SpotKind::Wild,
                            },
                        );
                        false
                    } else {
                        true
                    }
                }
            };
            if left {
                self.left_behind.entry(view.guid).or_insert(now);
            } else {
                self.left_behind.remove(&view.guid);
            }
            if cfg.random_bot_timed_logout
                && self
                    .in_world_until
                    .get(&view.guid)
                    .is_some_and(|&until| until <= now)
            {
                expired.push(view.guid);
            }
        }

        // ── each human's demand ──
        let shares = split_share(target, placeable.len());
        let mut demands: Vec<Demand> = Vec::with_capacity(placeable.len());
        for (human, share) in placeable.iter().zip(shares) {
            let ctx = self.context_for(world, pc, human, now);
            let (in_town, has_town, side) = (ctx.in_town, !ctx.town.is_empty(), ctx.side);
            let (town, wild) = split_kinds(share, in_town, pc);
            // No friendly town in reach: the town share goes to the wild.
            let (town, wild) = if has_town {
                (town, wild)
            } else {
                (0, town + wild)
            };
            let mut have_town = 0u32;
            let mut have_wild = 0u32;
            for (bot, a) in &self.assignments {
                if a.human == human.guid && !self.left_behind.contains_key(bot) {
                    match a.kind {
                        SpotKind::Town => have_town += 1,
                        SpotKind::Wild => have_wild += 1,
                    }
                }
            }
            for p in self.pending.values() {
                if p.human == human.guid {
                    match p.kind {
                        SpotKind::Town => have_town += 1,
                        SpotKind::Wild => have_wild += 1,
                    }
                }
            }
            let team = team_of_race(human.race);
            demands.push(Demand {
                human: *human,
                town_team: team,
                wild_team: wild_team(team, side),
                town: town.saturating_sub(have_town),
                wild: wild.saturating_sub(have_wild),
            });
        }

        let budget = pc.moves_per_tick.max(1);
        let mut moves_left = budget;
        let mut logins_left = budget.min(cfg.random_bots_max_logins_per_interval.max(1));

        // ── 0. a bot that left town (D24) logs out where nobody sees it; a fresh face takes its
        // place — the demand below refills its human's share next tick, and it stays away a while
        // so the arrival is someone else ──
        let mut handled: BTreeSet<u32> = BTreeSet::new();
        let away = u64::from(cfg.town_life.away_after_leaving_secs);
        let departed: Vec<u32> = free.iter().filter(|v| v.departed).map(|v| v.guid).collect();
        for bot in departed {
            if moves_left == 0 {
                break;
            }
            let Some(view) = online.get(&bot) else {
                continue;
            };
            handled.insert(bot);
            let always = self.always_active(world, bot, now);
            if may_log_out(view, humans, pinned.contains(&bot), always) {
                plan.logouts.push(bot);
                crate::town_life::departures::forget(bot);
                self.away_until.insert(bot, now.saturating_add(away));
                free_total = free_total.saturating_sub(1);
                moves_left -= 1;
            }
        }

        // ── 1. a human's own left-behind bots follow them, out of sight ──
        let left_now: Vec<(u32, u64)> = self.left_behind.iter().map(|(&b, &t)| (b, t)).collect();
        for demand_idx in 0..demands.len() {
            let human = demands.get(demand_idx).map(|d| d.human.guid);
            for &(bot, _) in &left_now {
                if moves_left == 0 {
                    break;
                }
                if handled.contains(&bot) || self.assignments.get(&bot).map(|a| a.human) != human {
                    continue;
                }
                if let Some(spot) = self.relocate_into(
                    world,
                    pool,
                    &online,
                    humans,
                    &mut demands,
                    demand_idx,
                    bot,
                    pc,
                ) {
                    plan.relocations.push((bot, spot));
                    handled.insert(bot);
                    moves_left -= 1;
                }
            }
        }

        // ── 2. bots left behind long enough drift: moved where needed, else logged out ──
        for &(bot, since) in &left_now {
            if handled.contains(&bot) || now.saturating_sub(since) < u64::from(pc.drift_after_secs)
            {
                continue;
            }
            if moves_left == 0 {
                break;
            }
            let mut moved = false;
            for demand_idx in 0..demands.len() {
                if let Some(spot) = self.relocate_into(
                    world,
                    pool,
                    &online,
                    humans,
                    &mut demands,
                    demand_idx,
                    bot,
                    pc,
                ) {
                    plan.relocations.push((bot, spot));
                    moved = true;
                    break;
                }
            }
            handled.insert(bot);
            if moved {
                moves_left -= 1;
                continue;
            }
            if let Some(view) = online.get(&bot) {
                let always = self.always_active(world, bot, now);
                if may_log_out(view, humans, pinned.contains(&bot), always) {
                    plan.logouts.push(bot);
                    free_total = free_total.saturating_sub(1);
                    moves_left -= 1;
                }
            }
        }

        // ── 2b. a bot that asked to leave — a dead wild bot with no unseen way back (design D23) —
        //        logs out, never in sight ──
        for bot in super::retire::open() {
            if moves_left == 0 {
                break;
            }
            if handled.contains(&bot) || !free_set.contains(&bot) {
                continue;
            }
            let Some(view) = online.get(&bot) else {
                continue;
            };
            let always = self.always_active(world, bot, now);
            if may_log_out(view, humans, pinned.contains(&bot), always) {
                plan.logouts.push(bot);
                handled.insert(bot);
                free_total = free_total.saturating_sub(1);
                moves_left -= 1;
                super::retire::done(bot);
            }
        }

        // ── 3. over the target: log out the least-needed, never in sight ──
        let mut excess = free_total.saturating_sub(target);
        if excess > 0 {
            // Left-behind first, then expired, then the bots farthest from any human.
            let mut order: Vec<(u8, f32, u32)> = free
                .iter()
                .filter(|v| !handled.contains(&v.guid))
                .map(|v| {
                    let rank = if self.left_behind.contains_key(&v.guid) {
                        0
                    } else if expired.contains(&v.guid) {
                        1
                    } else {
                        2
                    };
                    let nearest = humans
                        .iter()
                        .filter(|h| h.map_id == v.map_id && h.instance_id == v.instance_id)
                        .map(|h| (h.x - v.x).powi(2) + (h.y - v.y).powi(2))
                        .fold(f32::INFINITY, f32::min);
                    (rank, -nearest, v.guid)
                })
                .collect();
            order.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
            for (_, _, bot) in order {
                if excess == 0 || moves_left == 0 {
                    break;
                }
                let Some(view) = online.get(&bot) else {
                    continue;
                };
                let always = self.always_active(world, bot, now);
                if may_log_out(view, humans, pinned.contains(&bot), always) {
                    plan.logouts.push(bot);
                    handled.insert(bot);
                    excess -= 1;
                    free_total = free_total.saturating_sub(1);
                    moves_left -= 1;
                }
            }
        }

        // ── 4. a timed-out bot leaves for a fresh face, out of sight ──
        for bot in expired {
            if moves_left == 0 {
                break;
            }
            if handled.contains(&bot) {
                continue;
            }
            let Some(view) = online.get(&bot) else {
                continue;
            };
            let always = self.always_active(world, bot, now);
            if may_log_out(view, humans, pinned.contains(&bot), always) {
                plan.logouts.push(bot);
                handled.insert(bot);
                free_total = free_total.saturating_sub(1);
                moves_left -= 1;
            }
        }

        // ── 5. a human's offline groupmates come back to their party ──
        let groups: BTreeSet<u32> = humans
            .iter()
            .map(|h| h.group_id)
            .filter(|&g| g != 0)
            .collect();
        if !groups.is_empty() {
            let mates: Vec<u32> = pool
                .values()
                .filter(|i| {
                    i.login_state == LoginState::Offline
                        && groups.contains(&i.group_id)
                        && !in_flight.contains(&i.guid)
                })
                .map(|i| i.guid)
                .collect();
            for bot in mates {
                if logins_left == 0 {
                    break;
                }
                if self.queue_login(world, pool, bot, None, None, &mut plan) {
                    logins_left -= 1;
                }
            }
        }

        // ── 5b. a role a human's group lacks and no online bot could take: log one in near them,
        //        out of sight (design D26) ──
        for idx in 0..self.needs.len() {
            if logins_left == 0 {
                break;
            }
            let Some(need) = self.needs.get(idx).copied() else {
                continue;
            };
            if need.bot.is_some() {
                continue;
            }
            let Some((bot, spot, first)) =
                self.choose_for_need(world, pool, &need.order, humans, in_flight, &fresh, pc)
            else {
                continue;
            };
            if let Some(build) = first {
                Self::pin_first_build(world, bot, build);
            }
            if let Some(slot) = self.needs.get_mut(idx) {
                slot.bot = Some(bot);
            }
            let human = shared::ObjectGuid::from_raw(need.order.human).counter();
            if self.queue_login(
                world,
                pool,
                bot,
                Some(spot),
                Some((human, SpotKind::Wild)),
                &mut plan,
            ) {
                logins_left -= 1;
                self.land_assignment(world, cfg, bot, human, SpotKind::Wild, now);
            }
        }

        // ── 6. fill each human's demand: fresh faces logged in at their spots ──
        let mut room = target.saturating_sub(free_total);
        // Logins whose holders have arrived go first: they were chosen on an earlier tick.
        let ready: Vec<(u32, PendingLogin)> = self.pending.iter().map(|(&b, &p)| (b, p)).collect();
        for (bot, pending) in ready {
            if logins_left == 0 {
                break;
            }
            if world.holder_state(bot) != playerbot_world::HolderState::Received {
                continue;
            }
            // Re-check the spot: a human may have walked up to it since it was chosen.
            let spot = pending
                .spot
                .filter(|s| !near_any_human(humans, s.map_id, 0, s.x, s.y, spawn_min(pc)));
            if pending.spot.is_some() && spot.is_none() {
                self.pending.remove(&bot);
                continue;
            }
            self.pending.remove(&bot);
            plan.logins.push((bot, spot));
            logins_left -= 1;
            self.land_assignment(world, cfg, bot, pending.human, pending.kind, now);
        }
        // New choices: a holder is sent now and the login goes out once it arrives.
        let mut taken: BTreeSet<u32> = BTreeSet::new();
        'humans: for demand_idx in 0..demands.len() {
            for kind in [SpotKind::Town, SpotKind::Wild] {
                loop {
                    if room == 0 || logins_left == 0 {
                        break 'humans;
                    }
                    let Some(demand) = demands.get(demand_idx).cloned() else {
                        continue 'humans;
                    };
                    let need = match kind {
                        SpotKind::Town => demand.town,
                        SpotKind::Wild => demand.wild,
                    };
                    if need == 0 {
                        break;
                    }
                    let Some((bot, spot, placed_kind, first)) = self.choose_offline(
                        world, pool, &demand, kind, humans, in_flight, &taken, &fresh, pc,
                    ) else {
                        // Nobody fits this kind here: a town with no room left over goes to the wild.
                        if let (SpotKind::Town, Some(d)) = (kind, demands.get_mut(demand_idx)) {
                            d.wild += d.town;
                            d.town = 0;
                        }
                        break;
                    };
                    taken.insert(bot);
                    if let Some(build) = first {
                        Self::pin_first_build(world, bot, build);
                    }
                    if let Some(d) = demands.get_mut(demand_idx) {
                        match placed_kind {
                            SpotKind::Town => d.town = d.town.saturating_sub(1),
                            SpotKind::Wild => d.wild = d.wild.saturating_sub(1),
                        }
                    }
                    room -= 1;
                    if self.queue_login(
                        world,
                        pool,
                        bot,
                        Some(spot),
                        Some((demand.human.guid, placed_kind)),
                        &mut plan,
                    ) {
                        logins_left -= 1;
                        self.land_assignment(world, cfg, bot, demand.human.guid, placed_kind, now);
                    }
                }
            }
        }
        plan
    }

    /// Log `bot` in now if its holder is ready, else send the holder and remember the choice.
    /// Returns whether a login went out this tick.
    fn queue_login(
        &mut self,
        world: &dyn LoginWorld,
        pool: &BTreeMap<u32, PlayerLoginInfo>,
        bot: u32,
        spot: Option<LoginSpot>,
        placed: Option<(u32, SpotKind)>,
        plan: &mut PopulationPlan,
    ) -> bool {
        // A stale "left town" mark from its last session must not send it straight back out.
        crate::town_life::departures::forget(bot);
        if world.holder_state(bot) == playerbot_world::HolderState::Received {
            plan.logins.push((bot, spot));
            return true;
        }
        if world.holder_state(bot) == playerbot_world::HolderState::Empty
            && let Some(info) = pool.get(&bot)
        {
            let _ = world.send_holder(info.account, bot);
        }
        if let Some((human, kind)) = placed {
            self.pending.insert(
                bot,
                PendingLogin {
                    human,
                    kind,
                    spot,
                    ticks: 0,
                },
            );
        }
        false
    }

    /// Book a login that has gone out: who it is for, the familiar-faces memory, and its time in
    /// the world.
    fn land_assignment(
        &mut self,
        world: &dyn LoginWorld,
        cfg: &BotConfig,
        bot: u32,
        human: u32,
        kind: SpotKind,
        now: u64,
    ) {
        self.assignments.insert(bot, Assignment { human, kind });
        world.record_affinity(human, bot);
        if let Some(list) = self.affinity.get_mut(&human) {
            if let Some(slot) = list.iter_mut().find(|(b, _)| *b == bot) {
                slot.1 = slot.1.saturating_add(1);
            } else {
                list.push((bot, 1));
            }
        }
        let (lo, hi) = (
            cfg.min_random_bot_in_world_time,
            cfg.max_random_bot_in_world_time
                .max(cfg.min_random_bot_in_world_time),
        );
        let span = u64::from(hi - lo) + 1;
        let dwell = u64::from(lo) + mix(self.tick ^ u64::from(bot)) % span;
        self.in_world_until.insert(bot, now.saturating_add(dwell));
    }

    /// Move an online left-behind `bot` into `demands[idx]` when that human still needs a bot it
    /// fits; returns the spot and books the move.
    #[expect(clippy::too_many_arguments)] // the tick's shared state, threaded through one call
    fn relocate_into(
        &mut self,
        world: &dyn LoginWorld,
        pool: &BTreeMap<u32, PlayerLoginInfo>,
        online: &BTreeMap<u32, &BotView>,
        humans: &[HumanView],
        demands: &mut [Demand],
        idx: usize,
        bot: u32,
        pc: &Population,
    ) -> Option<LoginSpot> {
        let view = online.get(&bot)?;
        let info = pool.get(&bot)?;
        let demand = demands.get(idx)?.clone();
        let team = team_of_race(info.race);
        // Never yank a bot someone can see.
        if near_any_human(
            humans,
            view.map_id,
            view.instance_id,
            view.x,
            view.y,
            HUMAN_RENDER_KEEPOUT,
        ) {
            return None;
        }
        let ctx = self.contexts.get(&demand.human.guid)?;
        let level = if view.level > 0 {
            view.level
        } else {
            info.level
        };
        let key = mix(self.tick ^ (u64::from(bot) << 20));
        // Each kind keeps its own side ([`Demand::team_for`]): a bot of the human's side may take a
        // town share, only a bot of the wild's side a wild one.
        let (spot, kind) = if demand.town > 0
            && team == demand.team_for(SpotKind::Town)
            && let Some(spot) = pick_spot_town(ctx, humans, info.race, level, key, pc)
        {
            (spot, SpotKind::Town)
        } else if demand.wild > 0
            && team == demand.team_for(SpotKind::Wild)
            && let Some(spot) = pick_spot_wild(ctx, humans, info.race, level, key, pc)
        {
            (spot, SpotKind::Wild)
        } else {
            return None;
        };
        let d = demands.get_mut(idx)?;
        match kind {
            SpotKind::Town => d.town -= 1,
            SpotKind::Wild => d.wild -= 1,
        }
        if !world.relocate_bot(bot, spot) {
            match kind {
                SpotKind::Town => d.town += 1,
                SpotKind::Wild => d.wild += 1,
            }
            return None;
        }
        self.assignments.insert(
            bot,
            Assignment {
                human: demand.human.guid,
                kind,
            },
        );
        self.left_behind.remove(&bot);
        world.record_affinity(demand.human.guid, bot);
        Some(spot)
    }

    /// The offline bot to log in for a group need, and its spot: the human's side, a level inside
    /// the window, the role asked for, at a spot near where the human stood that no human can see.
    /// A levelled bot must already fit (level and spec; design D21: never re-levelled). Only when
    /// none does is a never-levelled bot of a class that can play the role taken: its first build
    /// (returned, for the caller to pin) is a level inside the window and a tab of that role.
    #[expect(clippy::too_many_arguments)] // the tick's shared state, threaded through one call
    fn choose_for_need(
        &self,
        world: &dyn LoginWorld,
        pool: &BTreeMap<u32, PlayerLoginInfo>,
        order: &GroupNeedOrder,
        humans: &[HumanView],
        in_flight: &BTreeSet<u32>,
        fresh: &BTreeSet<u32>,
        pc: &Population,
    ) -> Option<(u32, LoginSpot, Option<FirstBuild>)> {
        // Always the human's side: the bot joins their group or their meeting-stone queue.
        let team = u32::from(!order.alliance);
        let spots: Vec<Sided<LoginSpot>> = world
            .wild_spots(
                order.map_id,
                order.x,
                order.y,
                spawn_min(pc),
                pc.wild_max_distance.max(spawn_min(pc)),
                WILD_QUERY_LIMIT,
            )
            .into_iter()
            .map(|w| w.spot)
            .chain(
                world
                    .town_anchors(order.map_id, order.x, order.y, pc.town_search_radius, team)
                    .into_iter()
                    .enumerate()
                    .map(|(i, a)| town_spot_near(a.spot, i)),
            )
            .filter(|s| !near_any_human(humans, s.map_id, 0, s.x, s.y, spawn_min(pc)))
            .map(|at| Sided {
                at,
                side: world.zone_team_at(at.map_id, at.x, at.y),
            })
            .collect();
        let free = |i: &&PlayerLoginInfo| {
            i.login_state == LoginState::Offline
                && !in_flight.contains(&i.guid)
                && !self.pending.contains_key(&i.guid)
                && !self.away_until.contains_key(&i.guid)
                && !self.needs.iter().any(|n| n.bot == Some(i.guid))
                && team_of_race(i.race) == team
        };
        let place = |key: u64, info: &PlayerLoginInfo, level: u32| {
            let ok: Vec<&LoginSpot> = spots
                .iter()
                .filter(|s| spot_suits(info.race, level, s))
                .map(|s| &s.at)
                .collect();
            pick_index(key, ok.len())
                .and_then(|i| ok.get(i))
                .map(|s| **s)
        };
        let mut levelled: Vec<(u64, &PlayerLoginInfo)> = pool
            .values()
            .filter(free)
            .filter(|i| {
                !fresh.contains(&i.guid)
                    && (order.min_level..=order.max_level).contains(&i.level)
                    && offline_role(world, i) == order.role
            })
            .map(|i| (mix(self.tick ^ u64::from(i.guid)), i))
            .collect();
        levelled.sort_by_key(|&(key, _)| key);
        for (key, info) in levelled {
            if let Some(spot) = place(key, info, info.level) {
                return Some((info.guid, spot, None));
            }
        }
        let mut never_levelled: Vec<(u64, &PlayerLoginInfo, Vec<u32>)> = pool
            .values()
            .filter(free)
            .filter(|i| fresh.contains(&i.guid))
            .filter_map(|i| {
                let tabs = role_tabs(i.cls, order.role);
                (!tabs.is_empty()).then(|| (mix(self.tick ^ u64::from(i.guid)), i, tabs))
            })
            .collect();
        never_levelled.sort_by_key(|&(key, _, _)| key);
        let window = u64::from(order.max_level.saturating_sub(order.min_level)) + 1;
        for (key, info, tabs) in never_levelled {
            let level = order.min_level + u32::try_from(key % window).unwrap_or(0);
            let tab = pick_index(key >> 8, tabs.len())
                .and_then(|i| tabs.get(i))
                .copied();
            if let Some(spot) = place(key, info, level) {
                let build = FirstBuild {
                    level,
                    spec_tab: tab,
                };
                return Some((info.guid, spot, Some(build)));
            }
        }
        None
    }

    /// The offline bot to log in for `demand` as `kind`, and its spot: familiar faces first, then a
    /// shuffled pick, always the side [`Demand::team_for`] names for `kind` (a town bot the human's,
    /// a wild bot the land's own when the human stands on the other side's), a level that fits a
    /// wild spot, never a spot near a human. A never-levelled bot (`fresh`) has no level to fit yet: it takes any wild spot and,
    /// with it, that spot's level as its first build (returned for the caller to pin; design D21).
    /// Falls back from town to wild only through the caller.
    #[expect(clippy::too_many_arguments)] // the tick's shared state, threaded through one call
    fn choose_offline(
        &mut self,
        world: &dyn LoginWorld,
        pool: &BTreeMap<u32, PlayerLoginInfo>,
        demand: &Demand,
        kind: SpotKind,
        humans: &[HumanView],
        in_flight: &BTreeSet<u32>,
        taken: &BTreeSet<u32>,
        fresh: &BTreeSet<u32>,
        pc: &Population,
    ) -> Option<(u32, LoginSpot, SpotKind, Option<FirstBuild>)> {
        let familiar: BTreeMap<u32, u32> = self
            .affinity_of(world, demand.human.guid)
            .iter()
            .copied()
            .collect();
        let ctx = self.contexts.get(&demand.human.guid)?;
        let tick = self.tick;
        let mut candidates: Vec<(u32, u64, &PlayerLoginInfo)> = pool
            .values()
            .filter(|i| {
                i.login_state == LoginState::Offline
                    && !in_flight.contains(&i.guid)
                    && !taken.contains(&i.guid)
                    && !self.pending.contains_key(&i.guid)
                    && !self.away_until.contains_key(&i.guid)
                    && team_of_race(i.race) == demand.team_for(kind)
            })
            .map(|i| {
                (
                    familiar.get(&i.guid).copied().unwrap_or(0),
                    mix(tick ^ u64::from(i.guid)),
                    i,
                )
            })
            .collect();
        // Most familiar first, then a shuffle that changes every tick.
        candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, key, info) in candidates {
            if fresh.contains(&info.guid) {
                // Never a town bot: it would stand in town at the starting level until its first
                // randomize, and a town spot carries no level to give it.
                if kind == SpotKind::Wild
                    && let Some(wild) = pick_spot_wild_any_level(ctx, humans, info.race, key, pc)
                {
                    let build = FirstBuild {
                        level: wild.level,
                        spec_tab: None,
                    };
                    return Some((info.guid, wild.spot, kind, Some(build)));
                }
                continue;
            }
            let spot = match kind {
                SpotKind::Town => pick_spot_town(ctx, humans, info.race, info.level, key, pc),
                SpotKind::Wild => pick_spot_wild(ctx, humans, info.race, info.level, key, pc),
            };
            if let Some(spot) = spot {
                return Some((info.guid, spot, kind, None));
            }
        }
        None
    }
}

/// The spawn-distance floor: the configured one, never under [`HUMAN_RENDER_KEEPOUT`].
fn spawn_min(cfg: &Population) -> f32 {
    cfg.spawn_min_distance.max(HUMAN_RENDER_KEEPOUT)
}

/// A town bot's spot: a few yards off its NPC, facing it.
/// Whether a bot placed as `kind` for a human `dist_sq` (squared yards) away stands in another
/// town than theirs: a town bot of a human who stands in a town is theirs only inside the human's
/// town — the town spots lie in the cluster round the anchor nearest the human
/// ([`TOWN_CLUSTER_RADIUS`], that anchor within `town_radius` of the human). A human in the wild
/// keeps the town bots of the town nearby, however far it is.
fn in_another_town(kind: SpotKind, human_in_town: bool, dist_sq: f32, pc: &Population) -> bool {
    let own_town = TOWN_CLUSTER_RADIUS + pc.town_radius;
    kind == SpotKind::Town && human_in_town && dist_sq > own_town * own_town
}

fn town_spot_near(anchor: LoginSpot, index: usize) -> LoginSpot {
    let angle = f32::from(u16::try_from(index % 8).unwrap_or(0)) * std::f32::consts::FRAC_PI_4;
    LoginSpot {
        map_id: anchor.map_id,
        x: anchor.x + TOWN_SPOT_OFFSET * angle.cos(),
        y: anchor.y + TOWN_SPOT_OFFSET * angle.sin(),
        z: anchor.z,
        orientation: (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU),
    }
}

/// Whether a bot of `race` and `level` may stand at `spot`: never on the other side's land (the
/// `AreaTable` team of the spot's zone, [`ZoneTeam::forbids`]) — so never a Horde bot in Westfall
/// nor an Alliance one in the Barrens, at any level — and never as a youngster in another race's
/// starting zone.
fn spot_suits(race: u8, level: u32, spot: &Sided<LoginSpot>) -> bool {
    let at = &spot.at;
    !spot.side.forbids(team_of_race(race))
        && !zone_team::is_implausible_for_race(race, level, at.map_id, at.x, at.y)
}

/// A town spot for a bot, out of every human's sight. Never for a bot too young to hold the `Town`
/// purpose ([`crate::bot::purpose::TOWN_MIN_LEVEL`]): it would walk straight out of town into
/// whatever the town's zone holds — the live capture: a level-1 bot placed at Goldshire left for
/// its quests through the level-5 Mangy Wolves and died there three runs running. It gets a wild
/// spot of its own level instead.
fn pick_spot_town(
    ctx: &HumanContext,
    humans: &[HumanView],
    race: u8,
    level: u32,
    key: u64,
    pc: &Population,
) -> Option<LoginSpot> {
    if level < u32::from(crate::bot::purpose::TOWN_MIN_LEVEL) {
        return None;
    }
    let ok: Vec<&LoginSpot> = ctx
        .town
        .iter()
        .filter(|s| {
            spot_suits(race, level, s)
                && !near_any_human(humans, s.at.map_id, 0, s.at.x, s.at.y, spawn_min(pc))
        })
        .map(|s| &s.at)
        .collect();
    pick_index(key, ok.len())
        .and_then(|i| ok.get(i))
        .map(|s| **s)
}

/// A wild spot of exactly the bot's level (the teleport-cache contract: the zone's mobs sit in the
/// window below it), out of every human's sight.
fn pick_spot_wild(
    ctx: &HumanContext,
    humans: &[HumanView],
    race: u8,
    level: u32,
    key: u64,
    pc: &Population,
) -> Option<LoginSpot> {
    let ok: Vec<LoginSpot> = ctx
        .wild
        .iter()
        .filter(|w| w.at.level == level)
        .map(|w| Sided {
            at: w.at.spot,
            side: w.side,
        })
        .filter(|s| {
            spot_suits(race, level, s)
                && !near_any_human(humans, s.at.map_id, 0, s.at.x, s.at.y, spawn_min(pc))
        })
        .map(|s| s.at)
        .collect();
    pick_index(key, ok.len()).and_then(|i| ok.get(i)).copied()
}

/// A wild spot of any level for a never-levelled bot, which takes the spot's level as its first one:
/// the spot must suit the bot at THAT level, out of every human's sight.
fn pick_spot_wild_any_level(
    ctx: &HumanContext,
    humans: &[HumanView],
    race: u8,
    key: u64,
    pc: &Population,
) -> Option<WildSpot> {
    let ok: Vec<&WildSpot> = ctx
        .wild
        .iter()
        .filter(|w| {
            let spot = Sided {
                at: w.at.spot,
                side: w.side,
            };
            w.at.level > 0
                && spot_suits(race, w.at.level, &spot)
                && !near_any_human(
                    humans,
                    w.at.spot.map_id,
                    0,
                    w.at.spot.x,
                    w.at.spot.y,
                    spawn_min(pc),
                )
        })
        .map(|w| &w.at)
        .collect();
    pick_index(key, ok.len())
        .and_then(|i| ok.get(i))
        .map(|w| **w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::login::manager::{LoginManager, QueuedCommand, TickOutput};
    use playerbot_world::{
        BotCandidateInfo, HolderState, MockLoginEvent, MockLoginWorld, TownAnchor,
    };

    /// Westfall-ish open ground on Eastern Kingdoms: outside every starting-zone box, so the race
    /// gate never fires, and contested in the mock unless a test makes it someone's land
    /// (`set_zone_team`).
    const HX: f32 = -10_500.0;
    const HY: f32 = 1_000.0;
    /// The level every test bot and wild spot carries.
    const LEVEL: u32 = 20;

    fn cfg(per_human: u32) -> BotConfig {
        let mut cfg = BotConfig::default();
        cfg.population.per_human = per_human;
        cfg.population.moves_per_tick = 100;
        cfg.random_bots_max_logins_per_interval = 100;
        cfg
    }

    /// `n` offline human-race (Alliance) bots at `LEVEL`, guids `1..=n`, holders already loaded.
    fn pool(world: &MockLoginWorld, n: u32, mgr: &mut LoginManager, cfg: &BotConfig) {
        let rows: Vec<BotCandidateInfo> = (1..=n)
            .map(|guid| BotCandidateInfo {
                account_id: 1,
                guid,
                race: zone_team::RACE_HUMAN,
                cls: 1,
                level: LEVEL,
                total_played_time: 100,
                ..BotCandidateInfo::default()
            })
            .collect();
        for row in &rows {
            world.set_holder_state(row.guid, HolderState::Received);
        }
        mgr.load_pool(&rows, cfg);
    }

    fn spot(x: f32, y: f32) -> LoginSpot {
        LoginSpot {
            map_id: 0,
            x,
            y,
            z: 30.0,
            orientation: 0.0,
        }
    }

    /// A ring of wild spots `radius` yards around `(cx, cy)`, all at `LEVEL`.
    fn wild_ring(cx: f32, cy: f32, radius: f32, count: u16) -> Vec<WildSpot> {
        (0..count)
            .map(|i| {
                let a = f32::from(i) * std::f32::consts::TAU / f32::from(count);
                WildSpot {
                    level: LEVEL,
                    spot: spot(cx + radius * a.cos(), cy + radius * a.sin()),
                }
            })
            .collect()
    }

    fn human(guid: u32, x: f32, y: f32) -> HumanView {
        HumanView {
            guid,
            map_id: 0,
            x,
            y,
            z: 30.0,
            race: zone_team::RACE_HUMAN,
            level: LEVEL,
            ..HumanView::default()
        }
    }

    fn world_with_spots() -> MockLoginWorld {
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(1_000);
        world.set_world_max_level(60);
        world.set_wild_spots(wild_ring(HX, HY, 400.0, 64));
        world
    }

    /// The bots a tick output logs in, with their spots.
    fn logins(out: &TickOutput) -> Vec<(u32, Option<LoginSpot>)> {
        out.commands
            .iter()
            .filter_map(|c| match c {
                QueuedCommand::Login(g) => Some((*g, out.spots.get(g).copied())),
                QueuedCommand::Logout(_) => None,
            })
            .collect()
    }

    fn logouts(out: &TickOutput) -> Vec<u32> {
        out.commands
            .iter()
            .filter_map(|c| match c {
                QueuedCommand::Logout(g) => Some(*g),
                QueuedCommand::Login(_) => None,
            })
            .collect()
    }

    /// Land a tick's logins and relocations in the snapshot, and drop its logouts — what the world
    /// does between two manager ticks.
    fn land(snapshot: &mut WorldSnapshot, out: &TickOutput) {
        for (guid, spot) in logins(out) {
            let at = spot.unwrap_or_default();
            snapshot.bots.push(BotView {
                guid,
                map_id: at.map_id,
                x: at.x,
                y: at.y,
                z: at.z,
                level: LEVEL,
                ..BotView::default()
            });
        }
        for &(guid, at) in &out.relocations {
            if let Some(bot) = snapshot.bots.iter_mut().find(|b| b.guid == guid) {
                bot.map_id = at.map_id;
                bot.x = at.x;
                bot.y = at.y;
            }
        }
        let gone = logouts(out);
        snapshot.bots.retain(|b| !gone.contains(&b.guid));
    }

    fn ground(a: (f32, f32), b: (f32, f32)) -> f32 {
        (a.0 - b.0).hypot(a.1 - b.1)
    }

    // ── the target formula (D20) ──

    #[test]
    fn the_target_is_per_human_then_shrinks_then_caps() {
        let pc = Population::default();
        assert_eq!(population_target(0, &pc, 10_000), 0, "no human, no bots");
        assert_eq!(population_target(1, &pc, 10_000), 40);
        assert_eq!(population_target(5, &pc, 10_000), 200);
        // Past `shrink_after` each human adds only 10: the share per human shrinks.
        assert_eq!(population_target(10, &pc, 10_000), 250);
        assert_eq!(population_target(100, &pc, 10_000), 500, "capped");
        assert_eq!(
            population_target(3, &pc, 70),
            70,
            "never above the world ceiling"
        );
    }

    #[test]
    fn the_split_is_town_heavy_in_town_and_wild_heavy_outside() {
        let pc = Population::default();
        assert_eq!(split_kinds(40, true, &pc), (28, 12));
        assert_eq!(split_kinds(40, false, &pc), (12, 28));
        assert_eq!(split_share(10, 3), vec![4, 3, 3]);
        assert!(split_share(10, 0).is_empty());
    }

    // ── empty realm (D19) ──

    #[test]
    fn an_empty_realm_logs_nobody_in() {
        let (cfg, world, mut mgr) = (cfg(10), world_with_spots(), LoginManager::new());
        pool(&world, 20, &mut mgr, &cfg);
        let out = mgr.tick_snapshot(&cfg, &world, &WorldSnapshot::default());
        assert!(out.commands.is_empty(), "{:?}", out.commands);
    }

    #[test]
    fn the_last_human_leaving_drains_every_bot_after_the_grace() {
        let (cfg, world, mut mgr) = (cfg(10), world_with_spots(), LoginManager::new());
        pool(&world, 20, &mut mgr, &cfg);
        let mut snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 1_000,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(logins(&out).len(), 10, "one human brings per_human bots");
        land(&mut snap, &out);

        // The human logs out. Inside the grace nothing moves at all.
        snap.humans.clear();
        snap.now_s = 1_001;
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(
            out.commands.is_empty(),
            "the grace holds: {:?}",
            out.commands
        );
        snap.now_s = 1_000 + u64::from(cfg.population.empty_grace_secs) - 1;
        assert!(mgr.tick_snapshot(&cfg, &world, &snap).commands.is_empty());

        // After the grace every bot logs out.
        snap.now_s = 1_000 + u64::from(cfg.population.empty_grace_secs) + 1;
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(logouts(&out).len(), 10, "{:?}", out.commands);
        land(&mut snap, &out);
        assert!(snap.bots.is_empty());
    }

    // ── placement (D21 / D22) ──

    #[test]
    fn bots_log_in_at_spots_out_of_every_humans_sight() {
        let (cfg, world, mut mgr) = (cfg(30), world_with_spots(), LoginManager::new());
        // A spot right next to a second human must never be used.
        let mut spots = wild_ring(HX, HY, 400.0, 64);
        spots.push(WildSpot {
            level: LEVEL,
            spot: spot(HX + 400.0, HY + 20.0),
        });
        world.set_wild_spots(spots);
        pool(&world, 60, &mut mgr, &cfg);
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY), human(501, HX + 400.0, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        let landed = logins(&out);
        assert!(!landed.is_empty());
        for (guid, at) in landed {
            let at = at.expect("every population login carries a spot");
            for h in &snap.humans {
                let d = ground((at.x, at.y), (h.x, h.y));
                assert!(
                    d >= cfg.population.spawn_min_distance,
                    "bot {guid} would appear {d} yd from human {}",
                    h.guid
                );
            }
        }
    }

    /// The live death: a level-1 bot placed at Goldshire walked out through the level-5 Mangy
    /// Wolves to its quests and died, three runs running. A bot too young to hold the `Town`
    /// purpose is not placed in town; an older one is.
    #[test]
    fn a_bot_too_young_for_town_is_not_placed_in_one() {
        let ctx = HumanContext {
            map_id: 0,
            x: HX,
            y: HY,
            refreshed_s: 0,
            in_town: true,
            side: ZoneTeam::Contested,
            town: vec![Sided {
                at: spot(HX + 1_000.0, HY),
                side: ZoneTeam::Contested,
            }],
            wild: Vec::new(),
        };
        let pc = Population::default();
        let young = u32::from(crate::bot::purpose::TOWN_MIN_LEVEL) - 1;
        assert_eq!(
            pick_spot_town(&ctx, &[], zone_team::RACE_HUMAN, young, 1, &pc),
            None
        );
        assert!(
            pick_spot_town(&ctx, &[], zone_team::RACE_HUMAN, young + 1, 1, &pc).is_some(),
            "a bot old enough for town is placed there"
        );
    }

    #[test]
    fn a_human_in_town_gets_mostly_town_bots_and_one_in_the_wild_mostly_wild() {
        // The human stands at one anchor of a town whose other anchors sit ~265 yd away, so the
        // town has room for bots out of the human's sight.
        let world = world_with_spots();
        let town_x = HX + 1_000.0;
        world.set_town_anchors(vec![
            TownAnchor {
                spot: spot(town_x, HY),
            },
            TownAnchor {
                spot: spot(town_x + 260.0, HY),
            },
            TownAnchor {
                spot: spot(town_x + 270.0, HY + 40.0),
            },
        ]);
        world.set_wild_spots(
            [
                wild_ring(HX, HY, 400.0, 64),
                wild_ring(town_x, HY, 400.0, 64),
            ]
            .concat(),
        );
        let cfg = cfg(20);
        let mut mgr = LoginManager::new();
        pool(&world, 100, &mut mgr, &cfg);
        let snap = WorldSnapshot {
            humans: vec![human(500, town_x, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        let near_far_anchors =
            |s: LoginSpot| ground((s.x, s.y), (town_x + 265.0, HY + 20.0)) < 60.0;
        let town = logins(&out)
            .iter()
            .filter(|(_, s)| s.is_some_and(near_far_anchors))
            .count();
        assert_eq!(logins(&out).len(), 20);
        assert_eq!(town, 14, "70% of 20 in town while the human is in a town");

        // A human out in the wild, a town 1200 yd off: 30% town.
        let world2 = world_with_spots();
        world2.set_town_anchors(vec![TownAnchor {
            spot: spot(HX + 1_200.0, HY),
        }]);
        let mut mgr2 = LoginManager::new();
        pool(&world2, 100, &mut mgr2, &cfg);
        let snap2 = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out2 = mgr2.tick_snapshot(&cfg, &world2, &snap2);
        let town2 = logins(&out2)
            .iter()
            .filter(|(_, s)| s.is_some_and(|s| ground((s.x, s.y), (HX + 1_200.0, HY)) < 10.0))
            .count();
        assert_eq!(logins(&out2).len(), 20);
        assert_eq!(town2, 6, "30% of 20 in town while the human is in the wild");
    }

    #[test]
    fn a_bot_whose_level_has_no_spot_here_is_not_placed_in_the_wild() {
        let (cfg, world, mut mgr) = (cfg(5), world_with_spots(), LoginManager::new());
        world.set_wild_spots(
            wild_ring(HX, HY, 400.0, 16)
                .into_iter()
                .map(|w| WildSpot { level: 50, ..w })
                .collect(),
        );
        pool(&world, 10, &mut mgr, &cfg);
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(
            logins(&out).is_empty(),
            "level-20 bots never land on level-50 ground: {:?}",
            out.commands
        );
    }

    // ── familiar faces ──

    #[test]
    fn a_remembered_bot_that_still_fits_comes_back_first() {
        let (cfg, world, mut mgr) = (cfg(2), world_with_spots(), LoginManager::new());
        pool(&world, 50, &mut mgr, &cfg);
        world.set_affinity(500, vec![(37, 5), (41, 2)]);
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        let mut ids: Vec<u32> = logins(&out).iter().map(|(g, _)| *g).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![37, 41], "the familiar faces, not strangers");
        assert!(
            world.events().iter().any(|e| matches!(
                e,
                MockLoginEvent::RecordAffinity {
                    human: 500,
                    bot: 37
                }
            )),
            "the meeting is remembered"
        );
    }

    // ── left behind / drift ──

    #[test]
    fn a_human_who_moves_on_gets_their_bots_re_placed_out_of_sight() {
        let (cfg, world, mut mgr) = (cfg(6), world_with_spots(), LoginManager::new());
        let far_x = HX - 3_000.0;
        world.set_wild_spots(
            [
                wild_ring(HX, HY, 400.0, 64),
                wild_ring(far_x, HY, 400.0, 64),
            ]
            .concat(),
        );
        pool(&world, 30, &mut mgr, &cfg);
        let mut snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        land(&mut snap, &out);
        let first: Vec<u32> = snap.bots.iter().map(|b| b.guid).collect();
        assert_eq!(first.len(), 6);

        // The human rides 3000 yd west. Their bots are left behind and follow them, unseen.
        snap.humans = vec![human(500, far_x, HY)];
        snap.now_s = 20;
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(out.relocations.len(), 6, "{out:?}");
        assert!(
            logins(&out).is_empty(),
            "no fresh faces while old ones can follow"
        );
        for &(_, at) in &out.relocations {
            let d = ground((at.x, at.y), (far_x, HY));
            assert!(d >= cfg.population.spawn_min_distance, "{d}");
            assert!(d <= cfg.population.wild_max_distance + 1.0, "{d}");
        }
        land(&mut snap, &out);
        let _ = mgr.tick_snapshot(&cfg, &world, &snap);
        for bot in first {
            assert!(!mgr.planner().is_left_behind(bot), "bot {bot}");
        }
    }

    /// The town bots placed for a human's last town (Goldshire, while they quested nearby) are
    /// left behind once the human stands in another town within the left-behind distance
    /// (Stormwind): they follow the human, unseen, into spots of the town the human is in.
    #[test]
    fn town_bots_of_the_humans_last_town_follow_them_into_the_town_they_entered() {
        let world = world_with_spots();
        let (old_x, new_x) = (HX + 520.0, HX - 200.0);
        world.set_town_anchors(vec![
            TownAnchor {
                spot: spot(old_x, HY),
            },
            TownAnchor {
                spot: spot(old_x, HY + 260.0),
            },
            TownAnchor {
                spot: spot(new_x, HY),
            },
            TownAnchor {
                spot: spot(new_x, HY + 260.0),
            },
        ]);
        let cfg = cfg(10);
        let mut mgr = LoginManager::new();
        pool(&world, 40, &mut mgr, &cfg);
        // Out in the wild, the old town nearest.
        let mut snap = WorldSnapshot {
            humans: vec![human(500, HX + 250.0, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        land(&mut snap, &out);
        let in_old_town = |snap: &WorldSnapshot| -> Vec<u32> {
            snap.bots
                .iter()
                .filter(|b| ground((b.x, b.y), (old_x, HY + 130.0)) < 200.0)
                .map(|b| b.guid)
                .collect()
        };
        let old_town = in_old_town(&snap);
        assert!(!old_town.is_empty(), "town bots placed in the old town");
        // The human walks into the new town, 720 yards from the old one (inside the left-behind
        // distance): the old town's bots follow them there.
        snap.humans = vec![human(500, new_x, HY)];
        for now in [20, 30, 40] {
            snap.now_s = now;
            let out = mgr.tick_snapshot(&cfg, &world, &snap);
            land(&mut snap, &out);
        }
        assert!(
            in_old_town(&snap).is_empty(),
            "the old town's bots moved on: {:?}",
            snap.bots
        );
        for bot in old_town {
            let at = snap.bots.iter().find(|b| b.guid == bot);
            assert!(
                at.is_some_and(|b| ground((b.x, b.y), (new_x, HY + 130.0)) < 200.0),
                "bot {bot} is in the new town: {at:?}"
            );
        }
    }

    /// Only a town bot, only while its human stands in a town, and only outside that town.
    #[test]
    fn a_town_bot_is_in_another_town_only_while_its_human_is_in_a_town() {
        let pc = Population::default();
        let far = (TOWN_CLUSTER_RADIUS + pc.town_radius + 1.0).powi(2);
        let near = (TOWN_CLUSTER_RADIUS + pc.town_radius - 1.0).powi(2);
        assert!(in_another_town(SpotKind::Town, true, far, &pc));
        assert!(!in_another_town(SpotKind::Town, true, near, &pc));
        assert!(
            !in_another_town(SpotKind::Town, false, far, &pc),
            "human in the wild"
        );
        assert!(
            !in_another_town(SpotKind::Wild, true, far, &pc),
            "a wild bot"
        );
    }

    #[test]
    fn a_left_behind_bot_nobody_needs_logs_out_after_the_drift_delay() {
        let (cfg, world, mut mgr) = (cfg(4), world_with_spots(), LoginManager::new());
        // Far to the west the ground is level 50: nothing in this level-20 pool fits there.
        let far_x = HX - 3_000.0;
        world.set_wild_spots(
            [
                wild_ring(HX, HY, 400.0, 64),
                wild_ring(far_x, HY, 400.0, 64)
                    .into_iter()
                    .map(|w| WildSpot { level: 50, ..w })
                    .collect(),
            ]
            .concat(),
        );
        pool(&world, 20, &mut mgr, &cfg);
        let mut snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        land(&mut snap, &out);
        assert_eq!(snap.bots.len(), 4);

        // The human rides west. The population is at target, so nothing is in excess: the four
        // are left behind, cannot follow (wrong level for the new ground), and linger.
        snap.humans = vec![human(500, far_x, HY)];
        snap.now_s = 20;
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(
            out.commands.is_empty() && out.relocations.is_empty(),
            "{out:?}"
        );
        snap.now_s = 20 + u64::from(cfg.population.drift_after_secs) - 1;
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(
            logouts(&out).is_empty(),
            "they linger until the drift delay"
        );

        // Past the drift delay they log out, out of the human's sight.
        snap.now_s = 20 + u64::from(cfg.population.drift_after_secs) + 1;
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(logouts(&out).len(), 4, "{out:?}");
    }

    /// The gate itself, arm by arm (the planner also keeps protected bots out of its free set,
    /// so this pins the gate on its own).
    #[test]
    fn the_logout_gate_refuses_each_protected_case() {
        let humans = [human(500, HX, HY)];
        let free = BotView {
            guid: 1,
            map_id: 1,
            ..BotView::default()
        };
        assert!(may_log_out(&free, &humans, false, false));
        let grouped = BotView {
            grouped_with_human: true,
            ..free
        };
        assert!(!may_log_out(&grouped, &humans, false, false));
        let in_bg = BotView {
            in_battleground: true,
            ..free
        };
        assert!(!may_log_out(&in_bg, &humans, false, false));
        assert!(!may_log_out(&free, &humans, true, false), "pinned");
        assert!(!may_log_out(&free, &humans, false, true), ".bot always");
        let in_sight = BotView {
            map_id: 0,
            x: HX + 170.0,
            y: HY,
            ..free
        };
        assert!(!may_log_out(&in_sight, &humans, false, false));
        let just_out = BotView {
            x: HX + 180.0,
            ..in_sight
        };
        assert!(may_log_out(&just_out, &humans, false, false));
    }

    // ── the single owner's gate ──

    #[test]
    fn a_groupmate_a_pinned_bot_a_bg_bot_an_always_bot_and_a_visible_bot_never_log_out() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        pool(&world, 10, &mut mgr, &cfg);
        mgr.set_pinned(3, true);
        world.set_value(5, "always", 1);
        let far = |guid: u32| BotView {
            guid,
            map_id: 1,
            level: LEVEL,
            ..BotView::default()
        };
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: vec![
                BotView {
                    grouped_with_human: true,
                    ..far(1)
                },
                BotView {
                    in_battleground: true,
                    ..far(2)
                },
                far(3),
                BotView {
                    map_id: 0,
                    x: HX + 50.0,
                    y: HY,
                    ..far(4)
                },
                far(5),
            ],
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(
            logouts(&out).is_empty(),
            "target 0, but every one of these is protected: {:?}",
            out.commands
        );
    }

    /// A dead wild bot with no unseen way back asks to leave (`retire`, design D23): the planner
    /// logs it out even under target — but only out of sight, and the request is settled.
    #[test]
    fn a_bot_that_asked_to_leave_logs_out_out_of_sight_only() {
        let (cfg, world, mut mgr) = (cfg(40), world_with_spots(), LoginManager::new());
        pool(&world, 10, &mut mgr, &cfg);
        let bot = |guid: u32, x: f32| BotView {
            guid,
            map_id: 0,
            x,
            y: HY,
            level: LEVEL,
            ..BotView::default()
        };
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: vec![bot(7, HX + 400.0), bot(8, HX + 60.0)],
            now_s: 10,
        };
        super::super::retire::request(7);
        super::super::retire::request(8);
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(
            logouts(&out),
            vec![7],
            "the requester out of sight leaves; the one in view stays: {:?}",
            out.commands
        );
        assert!(!super::super::retire::is_requested(7), "settled");
        assert!(
            super::super::retire::is_requested(8),
            "still waiting for a moment nobody sees it"
        );
        super::super::retire::withdraw(8);
    }

    #[test]
    fn a_bot_that_left_town_logs_out_unseen_and_a_different_face_takes_its_place() {
        let (cfg, world, mut mgr) = (cfg(4), world_with_spots(), LoginManager::new());
        pool(&world, 10, &mut mgr, &cfg);
        let mut snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        land(&mut snap, &out);
        assert_eq!(snap.bots.len(), 4);
        let leaver = snap.bots.first().map(|b| b.guid).expect("a bot");

        // It left town but is still on the human's screen: nothing happens yet.
        if let Some(b) = snap.bots.iter_mut().find(|b| b.guid == leaver) {
            b.departed = true;
            b.x = HX + 50.0;
            b.y = HY;
        }
        snap.now_s = 11;
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(logouts(&out).is_empty(), "{out:?}");

        // Out of sight: it logs out, and someone else logs in for the human.
        if let Some(b) = snap.bots.iter_mut().find(|b| b.guid == leaver) {
            b.x = HX + HUMAN_RENDER_KEEPOUT + 10.0;
        }
        snap.now_s = 12;
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(logouts(&out), vec![leaver]);
        land(&mut snap, &out);
        for now in 13..20 {
            snap.now_s = now;
            let out = mgr.tick_snapshot(&cfg, &world, &snap);
            assert!(
                !logins(&out).iter().any(|(g, _)| *g == leaver),
                "the leaver came straight back: {out:?}"
            );
            land(&mut snap, &out);
        }
        assert_eq!(snap.bots.len(), 4, "the human's share is whole again");
        assert!(snap.bots.iter().all(|b| b.guid != leaver));
    }

    #[test]
    fn a_free_bot_out_of_sight_is_logged_out_when_over_target() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        pool(&world, 10, &mut mgr, &cfg);
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: vec![BotView {
                guid: 6,
                map_id: 1,
                level: LEVEL,
                ..BotView::default()
            }],
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(logouts(&out), vec![6]);
    }

    #[test]
    fn a_login_waits_for_its_holder_keeps_its_spot_and_is_not_queued_twice() {
        let (cfg, world, mut mgr) = (cfg(1), world_with_spots(), LoginManager::new());
        pool(&world, 1, &mut mgr, &cfg);
        world.set_holder_state(1, HolderState::Empty);
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(out.commands.is_empty());
        assert!(
            world
                .events()
                .iter()
                .any(|e| matches!(e, MockLoginEvent::SendHolder { guid: 1, .. }))
        );
        world.set_holder_state(1, HolderState::Received);
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(logins(&out).len(), 1);
        assert!(out.spots.contains_key(&1));
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(logins(&out).is_empty(), "{:?}", out.commands);
    }

    // ── spawn on demand (D26) ──

    /// A tank need from human 500 (raw guid = its low guid here), levels 18-22.
    fn tank_need() -> GroupNeedOrder {
        GroupNeedOrder {
            human: 500,
            role: shared::lfg_roles::ROLE_TANK,
            min_level: 18,
            max_level: 22,
            alliance: true,
            map_id: 0,
            x: HX,
            y: HY,
            z: 30.0,
            area_id: 1581,
            via_queue: false,
        }
    }

    /// A human's group need logs in an offline bot whose spec plays the role (warrior 1 is
    /// protection: `specNo` 3 = tab 2), out of the human's sight, and once that bot is in the world
    /// it is told to answer the need — exactly once.
    #[test]
    fn a_group_need_logs_in_a_bot_of_that_role_out_of_sight_which_then_answers_it() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        pool(&world, 4, &mut mgr, &cfg);
        world.set_value(1, "specNo", 3);
        for arms in 2..=4 {
            world.set_value(arms, "specNo", 1);
        }
        let mut snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        mgr.add_need(tank_need(), 10);

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        let logged = logins(&out);
        assert_eq!(logged.len(), 1, "{:?}", out.commands);
        let (bot, at) = logged.first().copied().expect("one login");
        assert_eq!(bot, 1, "the protection warrior");
        let at = at.expect("placed");
        assert!(ground((at.x, at.y), (HX, HY)) >= HUMAN_RENDER_KEEPOUT);

        land(&mut snap, &out);
        snap.now_s = 20;
        let _ = mgr.tick_snapshot(&cfg, &world, &snap);
        let answers: Vec<u32> = world
            .events()
            .iter()
            .filter_map(|e| match e {
                MockLoginEvent::AnswerGroupNeed(bot, need) if need.role == tank_need().role => {
                    Some(*bot)
                }
                _ => None,
            })
            .collect();
        assert_eq!(answers, vec![1]);
        // It joined the human's group: the need is served, nothing more is said.
        if let Some(view) = snap.bots.iter_mut().find(|b| b.guid == 1) {
            view.grouped_with_human = true;
        }
        snap.now_s = 30;
        let _ = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(
            world
                .events()
                .iter()
                .filter(|e| matches!(e, MockLoginEvent::AnswerGroupNeed(..)))
                .count(),
            1,
            "answered once"
        );
        assert_eq!(mgr.planner().open_needs(), 0, "served");
    }

    /// A need whose chosen bot never arrives (its holder never loads, so the wait for it runs out)
    /// is served again: once a holder is there, the login goes out. It used to stay booked on the
    /// lost login until the need expired.
    #[test]
    fn a_need_whose_login_never_lands_is_served_again() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        pool(&world, 1, &mut mgr, &cfg);
        world.set_value(1, "specNo", 3);
        world.set_holder_state(1, HolderState::Sent);
        let mut snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        mgr.add_need(tank_need(), 10);
        let mut logged = Vec::new();
        for tick in 0..14_u64 {
            snap.now_s = 10 + tick;
            if tick == 12 {
                world.set_holder_state(1, HolderState::Received);
            }
            let out = mgr.tick_snapshot(&cfg, &world, &snap);
            logged.extend(logins(&out).into_iter().map(|(g, _)| g));
        }
        assert_eq!(
            logged,
            vec![1],
            "the need was served again once a holder was there"
        );
    }

    /// The live miss: a fresh warrior built for a tank need was told to answer while its brain
    /// still played the arms it was created as, skipped the answer, and the need was gone. Until it
    /// is in the human's group it is told again every few seconds — never more often.
    #[test]
    fn a_bot_that_has_not_joined_yet_is_told_to_answer_again() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        pool(&world, 1, &mut mgr, &cfg);
        world.set_value(1, "specNo", 3);
        let mut snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        mgr.add_need(tank_need(), 10);
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        land(&mut snap, &out);

        for now in [20, 22, 26] {
            snap.now_s = now;
            let _ = mgr.tick_snapshot(&cfg, &world, &snap);
        }

        assert_eq!(
            need_answers(&world),
            vec![1, 1],
            "at 20 and again at 26, not at 22"
        );
        assert_eq!(mgr.planner().open_needs(), 1, "still open");
    }

    #[test]
    fn a_group_need_nobody_fits_logs_nobody_in_and_expires() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        pool(&world, 2, &mut mgr, &cfg);
        // Both are arms: no tank among them.
        world.set_value(1, "specNo", 1);
        world.set_value(2, "specNo", 1);
        let mut snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        mgr.add_need(tank_need(), 10);
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(logins(&out).is_empty(), "{:?}", out.commands);
        assert_eq!(mgr.planner().open_needs(), 1);
        snap.now_s = 10 + u64::from(cfg.get_a_group.spawn_ttl_secs);
        let _ = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(mgr.planner().open_needs(), 0, "expired");
    }

    // ── a never-levelled bot's first level (D21) ──

    /// Offline Alliance bots `(guid, class, level)`, holders loaded. `randomized` ones carry the
    /// `randomize` + `level` KV a first randomize leaves; the rest have never been levelled.
    fn pool_of(
        world: &MockLoginWorld,
        mgr: &mut LoginManager,
        cfg: &BotConfig,
        bots: &[(u32, u8, u32, bool)],
    ) {
        let rows: Vec<BotCandidateInfo> = bots
            .iter()
            .map(|&(guid, cls, level, randomized)| {
                world.set_holder_state(guid, HolderState::Received);
                if randomized {
                    world.set_value(guid, "randomize", 1);
                    world.set_value(guid, "level", level);
                }
                BotCandidateInfo {
                    account_id: 1,
                    guid,
                    race: zone_team::RACE_HUMAN,
                    cls,
                    level,
                    total_played_time: 100,
                    ..BotCandidateInfo::default()
                }
            })
            .collect();
        mgr.load_pool(&rows, cfg);
    }

    /// Every KV value the planner wrote for `guid` under `key`.
    fn kv_writes(world: &MockLoginWorld, guid: u32, key: &str) -> Vec<u32> {
        world
            .events()
            .iter()
            .filter_map(|e| match e {
                MockLoginEvent::SetValue {
                    guid: g,
                    key: k,
                    value,
                    ..
                } if *g == guid && k == key => Some(*value),
                _ => None,
            })
            .collect()
    }

    fn need_answers(world: &MockLoginWorld) -> Vec<u32> {
        world
            .events()
            .iter()
            .filter_map(|e| match e {
                MockLoginEvent::AnswerGroupNeed(bot, _) => Some(*bot),
                _ => None,
            })
            .collect()
    }

    const WARRIOR: u8 = shared::lfg_roles::CLASS_WARRIOR;
    const MAGE: u8 = shared::lfg_roles::CLASS_MAGE;
    const ROGUE: u8 = shared::lfg_roles::CLASS_ROGUE;
    const PRIEST: u8 = shared::lfg_roles::CLASS_PRIEST;
    use shared::first_build::{FIRST_LEVEL_KEY, FIRST_SPEC_KEY};

    /// The live blocker: a fresh pool is all level 1, so a tank need for 18-22 found nobody and
    /// nobody logged in. A never-levelled warrior is logged in for it with its first build pinned —
    /// a level inside the window and the protection tab — and answers only once its first
    /// randomize has put it at that level.
    #[test]
    fn a_never_levelled_bot_answers_a_need_at_the_needs_level() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        pool_of(&world, &mut mgr, &cfg, &[(1, WARRIOR, 1, false)]);
        let mut snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        mgr.add_need(tank_need(), 10);

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        assert_eq!(logins(&out).len(), 1, "{:?}", out.commands);
        let (bot, at) = logins(&out).first().copied().expect("one login");
        assert_eq!(bot, 1);
        let at = at.expect("placed");
        assert!(ground((at.x, at.y), (HX, HY)) >= HUMAN_RENDER_KEEPOUT);
        let levels = kv_writes(&world, 1, FIRST_LEVEL_KEY);
        assert_eq!(levels.len(), 1, "one first level pinned");
        assert!(
            levels.iter().all(|l| (18..=22).contains(l)),
            "inside the need's window: {levels:?}"
        );
        assert_eq!(
            kv_writes(&world, 1, FIRST_SPEC_KEY),
            vec![3],
            "protection (tab 2, stored + 1)"
        );

        // In the world, still at the starting level: it does not answer yet.
        snap.bots.push(BotView {
            guid: 1,
            map_id: at.map_id,
            x: at.x,
            y: at.y,
            z: at.z,
            level: 1,
            ..BotView::default()
        });
        snap.now_s = 20;
        let _ = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(
            need_answers(&world).is_empty(),
            "not before its first randomize"
        );

        // Its first randomize built it at the pinned level: now it answers, once.
        let pinned = levels.first().copied().expect("pinned");
        if let Some(view) = snap.bots.iter_mut().find(|b| b.guid == 1) {
            view.level = pinned;
        }
        snap.now_s = 30;
        let _ = mgr.tick_snapshot(&cfg, &world, &snap);
        assert_eq!(need_answers(&world), vec![1]);
    }

    /// A bot with a level history is never re-levelled to fit (D21): a level-30 protection warrior
    /// and a level-3 one that has been through its first randomize are both outside the 18-22
    /// window, so nobody logs in and nothing is pinned — even at the starting level, a randomized
    /// bot is not "fresh".
    #[test]
    fn a_levelled_misfit_is_never_re_levelled() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        pool_of(
            &world,
            &mut mgr,
            &cfg,
            &[(1, WARRIOR, 30, true), (2, WARRIOR, 3, true)],
        );
        world.set_value(1, "specNo", 3);
        world.set_value(2, "specNo", 3);
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        mgr.add_need(tank_need(), 10);

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        assert!(logins(&out).is_empty(), "{:?}", out.commands);
        for bot in [1, 2] {
            assert!(
                kv_writes(&world, bot, FIRST_LEVEL_KEY).is_empty(),
                "bot {bot}"
            );
            assert!(
                kv_writes(&world, bot, FIRST_SPEC_KEY).is_empty(),
                "bot {bot}"
            );
        }
    }

    /// A levelled bot that already fits goes before a never-levelled one.
    #[test]
    fn a_levelled_fit_is_preferred_to_a_fresh_bot() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        pool_of(
            &world,
            &mut mgr,
            &cfg,
            &[(1, WARRIOR, 1, false), (2, WARRIOR, 20, true)],
        );
        world.set_value(2, "specNo", 3);
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        mgr.add_need(tank_need(), 10);

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        let logged: Vec<u32> = logins(&out).iter().map(|&(g, _)| g).collect();
        assert_eq!(logged, vec![2], "{:?}", out.commands);
        assert!(kv_writes(&world, 2, FIRST_LEVEL_KEY).is_empty());
    }

    /// Only a class with a tab that plays the role is given a first build for it: a fresh mage and
    /// rogue never tank, and a fresh priest healing is pinned to a healing tab (discipline or holy).
    #[test]
    fn the_class_and_spec_filter_holds_for_a_never_levelled_bot() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        pool_of(
            &world,
            &mut mgr,
            &cfg,
            &[
                (1, MAGE, 1, false),
                (2, ROGUE, 1, false),
                (3, PRIEST, 1, false),
            ],
        );
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        mgr.add_need(tank_need(), 10);

        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        assert!(logins(&out).is_empty(), "no tank class: {:?}", out.commands);

        mgr.add_need(
            GroupNeedOrder {
                role: shared::lfg_roles::ROLE_HEALER,
                ..tank_need()
            },
            10,
        );
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        let logged: Vec<u32> = logins(&out).iter().map(|&(g, _)| g).collect();
        assert_eq!(logged, vec![3], "{:?}", out.commands);
        let spec = kv_writes(&world, 3, FIRST_SPEC_KEY);
        assert!(
            spec == vec![1] || spec == vec![2],
            "discipline or holy: {spec:?}"
        );
    }

    /// The ordinary placement had the same hole: a never-levelled bot fits no wild spot of its own
    /// level, so a fresh pool never logged in around a human out of the starting zones (and, where
    /// one did, its first randomize rolled any level at all). It now takes a wild spot and that
    /// spot's level as its first level; a levelled bot of another level still never goes there.
    #[test]
    fn a_never_levelled_bot_takes_its_first_level_from_its_wild_spot() {
        let (cfg, world, mut mgr) = (cfg(2), world_with_spots(), LoginManager::new());
        pool_of(
            &world,
            &mut mgr,
            &cfg,
            &[(1, MAGE, 1, false), (2, ROGUE, 45, true)],
        );
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        let logged: Vec<u32> = logins(&out).iter().map(|&(g, _)| g).collect();
        assert_eq!(logged, vec![1], "{:?}", out.commands);
        assert_eq!(kv_writes(&world, 1, FIRST_LEVEL_KEY), vec![LEVEL]);
        assert!(
            kv_writes(&world, 1, FIRST_SPEC_KEY).is_empty(),
            "spec rolled"
        );
        assert!(kv_writes(&world, 2, FIRST_LEVEL_KEY).is_empty());
    }

    /// With random levels off there is no first randomize to take a pin, so nobody is fresh.
    #[test]
    fn nobody_is_fresh_while_random_levels_are_off() {
        let (mut cfg, world, mut mgr) = (cfg(2), world_with_spots(), LoginManager::new());
        cfg.disable_random_levels = true;
        pool_of(&world, &mut mgr, &cfg, &[(1, MAGE, 1, false)]);
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        assert!(logins(&out).is_empty(), "{:?}", out.commands);
        assert!(kv_writes(&world, 1, FIRST_LEVEL_KEY).is_empty());
    }

    // ── whose land a bot stands on, and whose side fills a place (D22) ──

    /// Westfall in the mock: Alliance land over the whole ground round `(HX, HY)`.
    const WESTFALL_X: (f32, f32) = (-11_000.0, -10_000.0);
    const WESTFALL_Y: (f32, f32) = (0.0, 2_000.0);

    /// The first Horde bot's guid in [`sided_pool`].
    const FIRST_HORDE: u32 = 101;

    /// `alliance` human bots (guids `1..`) and `horde` orc bots (guids [`FIRST_HORDE`]`..`), all
    /// warriors at `LEVEL`, offline with their holders loaded.
    fn sided_pool(
        world: &MockLoginWorld,
        mgr: &mut LoginManager,
        cfg: &BotConfig,
        alliance: u32,
        horde: u32,
    ) {
        let rows: Vec<BotCandidateInfo> = (1..=alliance)
            .map(|guid| (guid, zone_team::RACE_HUMAN))
            .chain((0..horde).map(|i| (FIRST_HORDE + i, zone_team::RACE_ORC)))
            .map(|(guid, race)| {
                world.set_holder_state(guid, HolderState::Received);
                BotCandidateInfo {
                    account_id: 1,
                    guid,
                    race,
                    cls: 1,
                    level: LEVEL,
                    total_played_time: 100,
                    ..BotCandidateInfo::default()
                }
            })
            .collect();
        mgr.load_pool(&rows, cfg);
    }

    fn orc(guid: u32, x: f32, y: f32) -> HumanView {
        HumanView {
            race: zone_team::RACE_ORC,
            ..human(guid, x, y)
        }
    }

    fn is_horde(bot: u32) -> bool {
        bot >= FIRST_HORDE
    }

    fn in_westfall(at: &LoginSpot) -> bool {
        (WESTFALL_X.0..=WESTFALL_X.1).contains(&at.x)
            && (WESTFALL_Y.0..=WESTFALL_Y.1).contains(&at.y)
    }

    /// The spot gate itself: a Horde bot never stands on Alliance land, an Alliance bot never on
    /// Horde land, at any level; each stands on its own and on contested land.
    #[test]
    fn neither_side_may_stand_on_the_others_land() {
        let at = |side| Sided {
            at: spot(HX, HY),
            side,
        };
        for level in [1, 30, 60] {
            assert!(!spot_suits(
                zone_team::RACE_ORC,
                level,
                &at(ZoneTeam::Alliance)
            ));
            assert!(spot_suits(
                zone_team::RACE_HUMAN,
                level,
                &at(ZoneTeam::Alliance)
            ));
            assert!(!spot_suits(
                zone_team::RACE_HUMAN,
                level,
                &at(ZoneTeam::Horde)
            ));
            assert!(spot_suits(zone_team::RACE_ORC, level, &at(ZoneTeam::Horde)));
            assert!(spot_suits(
                zone_team::RACE_ORC,
                level,
                &at(ZoneTeam::Contested)
            ));
            assert!(spot_suits(
                zone_team::RACE_HUMAN,
                level,
                &at(ZoneTeam::Contested)
            ));
        }
    }

    /// A human on contested ground at the edge of the other side's land gets bots of their own side,
    /// and none of them is put down over the border: the Horde human's Horde bots stay off the
    /// Alliance half of the ring, the Alliance human's off the Horde half.
    #[test]
    fn a_bot_is_never_placed_on_the_other_sides_land() {
        for (human_view, own_horde, other) in [
            (orc(500, HX, HY), true, ZoneTeam::Alliance),
            (human(500, HX, HY), false, ZoneTeam::Horde),
        ] {
            let (cfg, world, mut mgr) = (cfg(30), world_with_spots(), LoginManager::new());
            // The west half of the ring is the other side's land; the human stands just east of it.
            world.set_zone_team(0, (-20_000.0, HX - 1.0), (-20_000.0, 20_000.0), other);
            let rows: Vec<BotCandidateInfo> = (1..=40)
                .map(|guid| {
                    world.set_holder_state(guid, HolderState::Received);
                    BotCandidateInfo {
                        account_id: 1,
                        guid,
                        race: if own_horde {
                            zone_team::RACE_ORC
                        } else {
                            zone_team::RACE_HUMAN
                        },
                        cls: 1,
                        level: LEVEL,
                        total_played_time: 100,
                        ..BotCandidateInfo::default()
                    }
                })
                .collect();
            mgr.load_pool(&rows, &cfg);
            let snap = WorldSnapshot {
                humans: vec![human_view],
                bots: Vec::new(),
                now_s: 10,
            };

            let out = mgr.tick_snapshot(&cfg, &world, &snap);

            let landed = logins(&out);
            assert!(!landed.is_empty(), "the own half of the ring takes bots");
            for (bot, at) in landed {
                let at = at.expect("placed");
                assert!(
                    at.x >= HX,
                    "bot {bot} (horde: {own_horde}) put on {other:?} land at {},{}",
                    at.x,
                    at.y
                );
            }
        }
    }

    /// The prod report: a Horde GM in Westfall found it full of Horde bots. The wild round a human on
    /// the other side's land is filled with that land's own side — the Alliance who live there.
    #[test]
    fn a_horde_human_in_westfall_gets_alliance_wild_bots() {
        let (cfg, world, mut mgr) = (cfg(20), world_with_spots(), LoginManager::new());
        world.set_zone_team(0, WESTFALL_X, WESTFALL_Y, ZoneTeam::Alliance);
        sided_pool(&world, &mut mgr, &cfg, 30, 30);
        let snap = WorldSnapshot {
            humans: vec![orc(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        let landed = logins(&out);
        assert!(!landed.is_empty(), "Westfall is populated");
        for (bot, at) in landed {
            assert!(
                !is_horde(bot),
                "Horde bot {bot} placed in Westfall at {at:?}"
            );
        }
    }

    /// An Alliance human in Westfall: their own land, so their own side — Alliance bots.
    #[test]
    fn an_alliance_human_in_westfall_gets_alliance_bots() {
        let (cfg, world, mut mgr) = (cfg(20), world_with_spots(), LoginManager::new());
        world.set_zone_team(0, WESTFALL_X, WESTFALL_Y, ZoneTeam::Alliance);
        sided_pool(&world, &mut mgr, &cfg, 30, 30);
        let snap = WorldSnapshot {
            humans: vec![human(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        let landed = logins(&out);
        assert!(!landed.is_empty());
        for (bot, _) in landed {
            assert!(
                !is_horde(bot),
                "Horde bot {bot} placed round an Alliance human"
            );
        }
    }

    /// Contested land keeps the human's side, which their grouping and needs draw on: a Horde human
    /// in contested ground gets Horde bots, an Alliance one Alliance bots.
    #[test]
    fn a_contested_zone_keeps_the_humans_side() {
        for (view, horde) in [(orc(500, HX, HY), true), (human(500, HX, HY), false)] {
            let (cfg, world, mut mgr) = (cfg(20), world_with_spots(), LoginManager::new());
            sided_pool(&world, &mut mgr, &cfg, 30, 30);
            let snap = WorldSnapshot {
                humans: vec![view],
                bots: Vec::new(),
                now_s: 10,
            };

            let out = mgr.tick_snapshot(&cfg, &world, &snap);

            let landed = logins(&out);
            assert!(!landed.is_empty());
            for (bot, _) in landed {
                assert_eq!(is_horde(bot), horde, "bot {bot} for a horde={horde} human");
            }
        }
    }

    /// Town bots stay the human's side, in the town friendly to them, while the wild round them is
    /// the land's: a Horde human in Westfall with a (contested) friendly town in reach gets Horde
    /// town bots there and Alliance bots in the Westfall wild.
    #[test]
    fn town_bots_stay_the_humans_side_while_the_wild_is_the_lands() {
        let (cfg, world, mut mgr) = (cfg(20), world_with_spots(), LoginManager::new());
        world.set_zone_team(0, WESTFALL_X, WESTFALL_Y, ZoneTeam::Alliance);
        world.set_town_anchors(vec![TownAnchor {
            spot: spot(HX + 900.0, HY),
        }]);
        sided_pool(&world, &mut mgr, &cfg, 30, 30);
        let snap = WorldSnapshot {
            humans: vec![orc(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        let landed: Vec<(u32, LoginSpot)> = logins(&out)
            .into_iter()
            .map(|(bot, at)| (bot, at.expect("placed")))
            .collect();
        let town: Vec<u32> = landed
            .iter()
            .filter(|(_, at)| !in_westfall(at))
            .map(|&(bot, _)| bot)
            .collect();
        let wild: Vec<u32> = landed
            .iter()
            .filter(|(_, at)| in_westfall(at))
            .map(|&(bot, _)| bot)
            .collect();
        assert!(!town.is_empty() && !wild.is_empty(), "{landed:?}");
        assert!(
            town.iter().all(|&b| is_horde(b)),
            "town bots are the human's side: {town:?}"
        );
        assert!(
            wild.iter().all(|&b| !is_horde(b)),
            "wild bots are Westfall's: {wild:?}"
        );
    }

    /// A group need is always the human's side — the bot joins their party. On contested land the
    /// Horde human's need takes the Horde tank over an Alliance one that fits as well.
    #[test]
    fn a_need_is_served_by_the_humans_side() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        sided_pool(&world, &mut mgr, &cfg, 1, 1);
        world.set_value(1, "specNo", 3);
        world.set_value(FIRST_HORDE, "specNo", 3);
        let snap = WorldSnapshot {
            humans: vec![orc(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        mgr.add_need(
            GroupNeedOrder {
                alliance: false,
                ..tank_need()
            },
            10,
        );

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        let logged: Vec<u32> = logins(&out).into_iter().map(|(bot, _)| bot).collect();
        assert_eq!(logged, vec![FIRST_HORDE], "{:?}", out.commands);
    }

    /// A need stays the human's side even on the other side's land: a Horde human in Westfall gets no
    /// Alliance tank for their party, and no Horde one is put down in Westfall either.
    #[test]
    fn a_need_never_takes_the_lands_side() {
        let (cfg, world, mut mgr) = (cfg(0), world_with_spots(), LoginManager::new());
        world.set_zone_team(0, WESTFALL_X, WESTFALL_Y, ZoneTeam::Alliance);
        sided_pool(&world, &mut mgr, &cfg, 1, 1);
        world.set_value(1, "specNo", 3);
        world.set_value(FIRST_HORDE, "specNo", 3);
        let snap = WorldSnapshot {
            humans: vec![orc(500, HX, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        mgr.add_need(
            GroupNeedOrder {
                alliance: false,
                ..tank_need()
            },
            10,
        );

        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        assert!(logins(&out).is_empty(), "{:?}", out.commands);
    }

    /// A human's own left-behind bots follow them only into a share of their own side: a Horde
    /// human who rides from contested ground into Westfall does not drag their Horde wild bots
    /// after them — not even onto the contested fringe of the new ring, since the wild round a
    /// human on Alliance land is the Alliance's.
    #[test]
    fn left_behind_bots_do_not_follow_into_the_other_sides_wild() {
        let (cfg, world, mut mgr) = (cfg(6), world_with_spots(), LoginManager::new());
        let start_x = HX + 3_000.0;
        world.set_wild_spots(
            [
                wild_ring(start_x, HY, 400.0, 64),
                wild_ring(HX, HY, 400.0, 64),
            ]
            .concat(),
        );
        // Westfall's west half of the new ring, where the human stands; the east half is contested.
        world.set_zone_team(0, (WESTFALL_X.0, HX + 1.0), WESTFALL_Y, ZoneTeam::Alliance);
        sided_pool(&world, &mut mgr, &cfg, 0, 30);
        let mut snap = WorldSnapshot {
            humans: vec![orc(500, start_x, HY)],
            bots: Vec::new(),
            now_s: 10,
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snap);
        land(&mut snap, &out);
        assert_eq!(
            snap.bots.len(),
            6,
            "the Horde human's own bots on contested ground"
        );

        // The human rides 3000 yd west, into Westfall.
        snap.humans = vec![orc(500, HX, HY)];
        snap.now_s = 20;
        let out = mgr.tick_snapshot(&cfg, &world, &snap);

        assert!(
            out.relocations.is_empty(),
            "Horde bots followed into the Westfall wild: {:?}",
            out.relocations
        );
    }
}
