//! Native host for server-side playerbots: the in-map `World` implementation
//! and bot-session plumbing that drives the behaviour-tree AI against live map
//! state.
//!
//! This is the third crate of the playerbot split — `playerbot-world` is the
//! `World` seam, `playerbot` is the AI (generic over `W: World`), and
//! `playerbot-host` is the native implementation that depends on `world-core`.
//! It is compiled only when the world server's `playerbots` feature is enabled.
//!
//! The per-map [`MapBotHost`] owns each bot's persistent `BotState<NativeWorld>`
//! and ticks its behaviour tree in-map; [`HostFactory`] builds one per map task
//! (injected at `world::spawn`). The live-map `World` is [`NativeWorld`] (the
//! scoped-`unsafe` handle); the bot-manager / login plumbing is in
//! [`login`] (`docs/porting/PLAYERBOTS-phase-c.md`).

pub mod ahbot_store;
pub mod area_team;
pub mod coordinator;
pub mod event_store;
pub mod fishing;
mod group_broker;
pub mod item_world;
pub mod login;
pub mod market;
pub mod meeting_stones;
pub mod native_world;
pub mod random_factory_world;
pub mod random_mgr_world;
pub(crate) mod rt_bridge;
pub mod texts;
pub mod travel;

pub use event_store::EventStore;
pub use item_world::NativeItemWorld;
pub use login::HostLoginWorld;
pub use native_world::NativeWorld;
pub use random_factory_world::NativeRandomFactoryWorld;
pub use random_mgr_world::{ManagerConfig, NativeRandomMgrWorld};

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::coordinator::MapCoordinator;
use playerbot::bot::events::BotEvent;
use playerbot::bot::init::{create_bot, rebuild_for_class_spec, spec_from_tab};
use playerbot::bot::state::{BotState, PlayerClass, PlayerSpec};
use playerbot::bot::tick::tick as bot_tick;
use playerbot::factory::{self, FactoryTransaction};
use playerbot_world::World;
use world_core::bot_host::{
    BotAiCarry, BotChat, BotHost, BotHostFactory, FactoryOp, MapAccess, SelfBotOutcome,
};
use world_core::world::{DecideAccess, apply_bot_intent_capturing};

/// The bot-AI tick budget handed to each bot, matching the map's ~200 ms bot interval.
const BOT_TICK_MS: u32 = 200;

/// Wall-clock budget for a single `tick_bots` call. The bot tick shares its map task's
/// `tokio::select!` with the world tick and all `MapCommand` processing (movement relay, `.gm`,
/// casts), so a long synchronous bot pass *is* command/movement latency for that map. We process
/// bots only until this budget is spent, then return so the task can service everything else;
/// un-ticked bots resume on the next bot interval via the round-robin cursor. Combat / human-mastered
/// bots are ticked first each call (see `tick_bots`) so they are never starved mid-fight. This is the
/// primary tuning knob for the latency-vs-bot-fidelity trade; the per-map working set is kept bounded
/// by [`LIVE_AOI_CAP`] so the budget is spent on the bots a player can actually see rather than spread
/// thin across a whole spawn-pile.
const BOT_TICK_BUDGET_MS: u64 = 35;

/// How often the host reclassifies its bots into the Live (full per-tick AI) and Coarse (slow
/// heartbeat) pools, from cheap signals read off the bound map (combat / human master / instance).
/// Doing it on this interval rather than every tick is the per-bot floor reduction. Promotion latency
/// for a newly-grouped bot is bounded by this; a coarse bot that turns out to be fighting is promoted
/// immediately when its slow tick reports it hot, without waiting for the next sweep.
const CLASSIFY_INTERVAL_MS: u64 = 1_000;

/// How many Coarse bots get a full tick per call, in round-robin. This bounds the cost of the
/// far-from-any-human population: with thousands of coarse bots the rotation completes slowly (tens of
/// seconds and up), which is the point — nobody is watching them closely, so they only need to stay
/// loosely alive. WS3 replaces this full coarse tick with a cheap lazy-progression pass for a further
/// cut; until then coarse bots still act, just rarely.
///
/// Silvermoon: 32, not upstream's 4. Silvermoon's bots are meant to level on their own, not only
/// near a player, and at 4 a continent of ~400 far bots got one decision each every ~20 seconds:
/// they drifted to "idle, go to town" over and over and hardly fought (Dec 2: 1 level-up in the 20
/// minutes after a restart, 43 of 60 sampled bots holding `town`). A bot decision costs well under
/// a tenth of a millisecond since the map-thread DB caches, so 32 adds ~2 ms to a tick and cycles
/// the far population every ~2.5 s; the decide deadline still sheds the coarse tail first.
const COARSE_PER_CALL: usize = 32;

/// [`COARSE_PER_CALL`], or `OMANGOS_BOT_COARSE_PER_CALL` when set to a whole number (1 or more), so
/// the far-bot thinking budget can be tuned against tick times on a restart, without a rebuild.
/// Read once.
fn coarse_per_call() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("OMANGOS_BOT_COARSE_PER_CALL")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(COARSE_PER_CALL)
    })
}

/// How many best-effort ROTATION-tier bots (Live/just-hot, away from any human) are selected per
/// call, round-robin via `resume_after`. Under the old serial tick this tier was bounded by the
/// wall-clock budget; the parallel decide instead takes a fixed slice each call and reasons about it
/// in one batch, so a large away population sweeps in `ROTATION_PER_CALL`-sized round-robin slices.
/// Sized so the whole cohort (this + the reactive tier + a few coarse) decides within
/// [`BOT_TICK_BUDGET_MS`] across the worker pool, keeping the map task's return prompt.
const ROTATION_PER_CALL: usize = 64;

/// The wall-clock length (ms) a whole bot pass should stay under: prepare, decide, apply and the
/// bookkeeping around them. The pass runs on the map thread, so nothing else on the map — packets,
/// movement, the world tick — moves while it runs; one that runs long is felt as a lag spike.
const BOT_PASS_TARGET_MS: u64 = 60;

/// The floor [`MapBotHost::cohort_scale_pct`] shrinks to, so the far world still creeps forward.
const COHORT_SCALE_MIN_PCT: u32 = 20;

/// The next pass's cohort scale after one that took `elapsed_ms`: cut by a quarter when it ran over
/// [`BOT_PASS_TARGET_MS`], grown back five points when it used under half of it, else held.
fn next_cohort_scale(scale_pct: u32, elapsed_ms: u64) -> u32 {
    if elapsed_ms > BOT_PASS_TARGET_MS {
        (scale_pct.saturating_mul(3) / 4).max(COHORT_SCALE_MIN_PCT)
    } else if elapsed_ms.saturating_mul(2) < BOT_PASS_TARGET_MS {
        scale_pct.saturating_add(5).min(100)
    } else {
        scale_pct
    }
}

/// `cap` scaled to `scale_pct` percent, never below one.
fn scaled_cap(cap: usize, scale_pct: u32) -> usize {
    let pct = usize::try_from(scale_pct).unwrap_or(100);
    (cap.saturating_mul(pct) / 100).max(1)
}

/// Bots within this many yards of a human player are promoted to Live so they actually act around the
/// player (grind / quest / fight) instead of sitting frozen on the slow Coarse rotation. This is the
/// "living world near the player" bound: cost tracks `humans × AOI`, not total bot count — with one
/// human only the ~dozens of bots in their area of interest wake, the far thousands stay Coarse.
/// Sized to the client's visibility range so a bot is awake by the time the player can see it.
const LIVE_AOI_YARDS: f32 = 120.0;

/// `LIVE_AOI_YARDS` squared, to compare against squared distance and skip the per-check `sqrt`.
const LIVE_AOI_YARDS_SQ: f32 = LIVE_AOI_YARDS * LIVE_AOI_YARDS;

/// Size of the REACTIVE tier — the nearest-to-a-human bots that tick FIRST every call (round-robin,
/// so all of them cycle at an interactive rate), spending the [`BOT_TICK_BUDGET_MS`] on the bots a
/// player can actually see. At scale hundreds of bots pile at the newbie spawn a fresh human starts
/// in; promoting every one within [`LIVE_AOI_YARDS`] would spread the budget so thin that even the
/// near ones tick only once every ~2 minutes (visually frozen). Capping to the closest N concentrates
/// the budget so ~two dozen on-screen bots feel alive rather than a hundred frozen ones; the overflow
/// past the cap still ticks on the best-effort rotation / slow Coarse rotation. Sized so the whole
/// reactive tier cycles in ~1s given the real per-bot tick cost (see the `bot liveliness` telemetry).
const LIVE_AOI_CAP: usize = 24;

/// Stack size for the scoped bot-decide worker threads. They run a recursive behaviour-tree walk and
/// deep synchronous sim reads (`find_path`), but a `std::thread::scope` thread otherwise inherits the
/// 2 MiB std default. Match the world runtime's widened worker stack so decision-side recursion has
/// the same headroom the map thread does. Reserved lazily, so idle cost is nil.
const DECIDE_THREAD_STACK_SIZE: usize = 16 * 1024 * 1024;

/// Per-map ceiling on scoped decide workers. Uncapped this was `available_parallelism()` fresh
/// 16 MiB-stack threads *per bot map per 200 ms tick*, and `block_in_place` deliberately lets
/// sibling maps decide concurrently — a `maps × ncpu` thread-and-address-space burst every tick,
/// plus jemalloc per-thread cache churn from the constant spawn/join. Four workers still clear a
/// full cohort (≤ commanded + `LIVE_AOI_CAP` + rotation slots) inside the decide deadline on the
/// deploy target; when they don't, the deadline sheds the *coarse tail* by construction (shards
/// are round-robined in tier-priority order), which is the intended degradation.
const DECIDE_MAX_WORKERS: usize = 4;

/// The scoped-worker count for a cohort: parallelism capped by [`DECIDE_MAX_WORKERS`], never more
/// than one worker per bot.
fn decide_worker_count(parallelism: usize, cohort: usize) -> usize {
    parallelism.min(DECIDE_MAX_WORKERS).min(cohort)
}

/// How often the host re-derives a bot's class/spec from live character state. The factory wipes a
/// random bot's talents on first entry and re-applies them over the following ~minute (the
/// `ApplyTalentBuild` maintenance leaf), so a periodic re-sync lets a bot's spec converge from the
/// per-class default to its real talent build without scanning the talent DBC every tick.
const SPEC_RESYNC_MS: u64 = 30_000;

/// How long (map-clock ms) a bot that arrived from another map with a master waits for this map's
/// group roster before a missing group context is believed. The roster fan-out lands within a world
/// tick or two of the arrival; a bot genuinely kicked mid-transfer is released after this.
const ARRIVAL_ROSTER_GRACE_MS: u64 = 10_000;

/// `CHAT_MSG_WHISPER` — the channel a directed whisper to a bot arrives on (and the one its reply
/// goes back on). upstream: `ChatMsg` in `SharedDefines.h`.
const CHAT_MSG_WHISPER: u32 = 0x06;

/// Answer a non-command conversational line with a canned reply: a whisper always gets one, a
/// say/yell only when the bot is addressed by name (which bounds chatter when many bots can hear the
/// same line). upstream: `ChatReplyAction::Execute` → `GenerateReplyMessage` for a free bot.
fn try_chat_reply(map: &mut dyn MapAccess, bot: u64, chat: &BotChat<'_>) {
    use playerbot::chat_reply;
    let is_whisper = chat.chat_type == CHAT_MSG_WHISPER;
    let bot_name = map.unit_name(bot);
    let named = !bot_name.is_empty() && chat.text.to_lowercase().contains(&bot_name.to_lowercase());
    // Whisper: always answer. Say/yell: only when named (upstream's `isMentioned`); the ambient
    // 1-in-5 reply to any nearby say is dropped on purpose — at our bot density a stack of bots
    // shouting back at once reads worse than a few directed answers.
    if !is_whisper && !named {
        return;
    }
    let kind = chat_reply::classify(chat.text, named);
    let sender_name = map.unit_name(chat.sender);
    // A cheap rolling seed for the variant pick — deterministic, no clock needed.
    let seed = bot ^ chat.sender ^ chat.text.len() as u64;
    let Some(line) = chat_reply::reply_line(kind, &sender_name, seed) else {
        return;
    };
    if is_whisper {
        map.bot_whisper(bot, chat.sender, &line);
    } else {
        map.bot_say_general(bot, &line);
    }
}

/// Host-level Live/Coarse pool decision, mirroring the in-AI LOD's tiers. A bot is **Live** (full AI
/// every tick) when it is in combat, serving a human master, or inside an instance; otherwise
/// **Coarse** (a slow heartbeat). The spatial case — a human standing next to a solo, ungrouped bot —
/// is deliberately not covered here: like the existing `determine_lod`, this uses only signals already
/// cheap on `MapAccess`. Closing that gap needs a new "real player within range" map query and is a
/// follow-up.
fn classify_live(in_combat: bool, has_master: bool, in_instance: bool) -> bool {
    in_combat || has_master || in_instance
}

/// Squared distance from `bot` to the NEAREST human, or `None` when `humans` is empty. `z` included so
/// a human a floor above/below is correctly far. Used to rank AOI bots nearest-first for the
/// [`LIVE_AOI_CAP`] promotion.
fn min_dist_sq_to_any(bot: (f32, f32, f32), humans: &[(f32, f32, f32)]) -> Option<f32> {
    let (bx, by, bz) = bot;
    humans
        .iter()
        .map(|&(hx, hy, hz)| {
            let (dx, dy, dz) = (bx - hx, by - hy, bz - hz);
            dx * dx + dy * dy + dz * dz
        })
        .min_by(f32::total_cmp)
}

/// Squared distance from `guid` to the nearest human on this map, or `None` if `guid` has no resolvable
/// position (mid teleport-out) or there are no humans. The map-facing wrapper of [`min_dist_sq_to_any`].
fn bot_min_dist_sq_to_human(
    map: &dyn MapAccess,
    guid: u64,
    humans: &[(f32, f32, f32)],
) -> Option<f32> {
    let (bx, by, bz, _) = map.unit_position(guid)?;
    min_dist_sq_to_any((bx, by, bz), humans)
}

/// Reduce `(dist_sq, guid)` AOI candidates to the `cap` NEAREST, in place. An O(n) partial partition
/// (`select_nth`) — we need the closest N partitioned out, never a full sort. Fewer than `cap`
/// candidates are returned untouched. This is what bounds the near-human Live pool so a dense
/// spawn-pile doesn't dilute the tick budget away from the bots a player is looking at.
fn cap_nearest(aoi: &mut Vec<(f32, u64)>, cap: usize) {
    if aoi.len() > cap {
        aoi.select_nth_unstable_by(cap, |a, b| a.0.total_cmp(&b.0));
        aoi.truncate(cap);
    }
}

/// Take up to `max` guids from `order` in round-robin order starting just after `cursor`. `order` must
/// be sorted ascending. Used to walk the Coarse pool a few bots at a time so the far-from-human
/// population is ticked slowly rather than all at once. Returns fewer than `max` only when the pool is
/// smaller than that.
fn coarse_slice(order: &[u64], cursor: u64, max: usize) -> Vec<u64> {
    let len = order.len();
    if len == 0 || max == 0 {
        return Vec::new();
    }
    let start_idx = match order.binary_search(&cursor) {
        Ok(i) => (i + 1) % len,
        Err(i) => i % len,
    };
    let take = max.min(len);
    let mut out = Vec::with_capacity(take);
    for k in 0..take {
        if let Some(&guid) = order.get((start_idx + k) % len) {
            out.push(guid);
        }
    }
    out
}

/// Whether a bot that arrived with a master is still waiting for this map's group roster:
/// `deadline` is armed `ARRIVAL_ROSTER_GRACE_MS` after the first check, and the wait ends as soon
/// as any group context is visible (`grouped`) or the deadline passes.
fn roster_still_pending(deadline: &mut Option<u64>, now_ms: u64, grouped: bool) -> bool {
    let until = *deadline.get_or_insert(now_ms.saturating_add(ARRIVAL_ROSTER_GRACE_MS));
    !grouped && now_ms < until
}

/// Per-map owner of server-side bots. Holds each bot's persistent
/// `BotState<NativeWorld>` and runs its behaviour tree on the bot-AI interval,
/// binding the live map into the bot's [`NativeWorld`] for the scope of each tick.
pub struct MapBotHost {
    // Retained for the per-map identity / future population & instance logic; not read yet.
    map_id: u32,
    instance_id: u32,
    bots: HashMap<u64, Box<BotState<NativeWorld>>>,
    /// Each bot's last-observed level, for detecting a level-up between ticks.
    last_level: HashMap<u64, u8>,
    /// Bots this host has already seen on **this map**, used only to force the first class/spec
    /// resync after the bot arrives.
    ///
    /// This is deliberately NOT a "has been randomized" marker. A `MapBotHost` is built per
    /// `(map_id, instance_id)`, so a bot that zones anywhere — into an instance above all — lands on
    /// a fresh host whose set is empty and looks brand new. Driving `factory::randomize` off that
    /// re-rolled a bot's spec, gear and strategies on every single zone-in, and bypassed the
    /// manager's max-level gear hold, so established level-60 characters had their gear churned
    /// (see `docs/design/bot-event-driven-brain.md` §1 on gear thrash). Whether a bot is due a
    /// randomize is durable state owned by the random-bot manager's `randomize` ledger row
    /// (`ai_playerbot_random_bots`), never a per-map flag.
    seen_on_map: HashSet<u64>,
    /// Real players currently self-botting (`.bot self`). A subset of `bots`, tracked so the
    /// toggle knows its direction and so these guids are never gear/spell-randomized (a self-bot
    /// drives a live player's own character — re-rolling it would wipe their gear).
    self_bots: HashSet<u64>,
    /// Each bot's last class/spec re-sync time (ms), throttling the talent-tab poll.
    last_spec_sync_ms: HashMap<u64, u64>,
    /// Bots that logged in fresh and are due their one empty-slot gear fill
    /// (`factory::fill_empty_gear`), run by the first `prepare_bot` that has the map bound.
    gear_fill_pending: HashSet<u64>,
    /// Round-robin cursor over the best-effort rotation tier (Live bots NOT near a human): the guid
    /// processed last there. The next call resumes just after it, so every away-from-human Live bot is
    /// ticked in turn even when the budget only reaches a slice of them each call.
    resume_after: u64,
    /// Round-robin cursor over the reactive tier ([`near_human`]): the near-human guid processed last.
    /// The reactive tier is ticked FIRST every call and cycles from here, so all the bots a player can
    /// see tick at an interactive rate rather than the same lowest-guid few winning every pass.
    priority_cursor: u64,
    /// The reactive tier: Live bots within a human's AOI (+ human-escort bots) — the ones a player can
    /// actually see. Ticked first every call, round-robin via [`priority_cursor`], so on-screen bots
    /// feel alive. Bounded by [`LIVE_AOI_CAP`] so the tier fits the time budget. A subset of `live`.
    /// Rebuilt every `CLASSIFY_INTERVAL_MS` by [`Self::reclassify`].
    near_human: HashSet<u64>,
    /// Bots that were "hot" (in combat or driven by a human master) on their last processed tick.
    /// Folded into the rotation tier so a bot that just entered combat keeps ticking promptly without
    /// waiting for the next reclassify; a bot we could not reach this call keeps its hot flag until a
    /// tick confirms it has cooled down.
    hot: HashSet<u64>,
    /// The Live pool: bots near the action (in combat / human-mastered / in an instance) that get a
    /// full AI tick every call. Rebuilt every `CLASSIFY_INTERVAL_MS` by [`Self::reclassify`]; bots not
    /// in this set are Coarse and ticked only on the slow round-robin. Bounded by humans-online, not
    /// total bot count — the whole point of the pool split.
    live: HashSet<u64>,
    /// Round-robin cursor over the Coarse pool, so the slow heartbeat sweeps all far-from-human bots
    /// in turn rather than always the same few.
    coarse_cursor: u64,
    /// The share (percent, [`COHORT_SCALE_MIN_PCT`]..=100) of the away-from-human tier caps
    /// ([`ROTATION_PER_CALL`], [`coarse_per_call`]) the next pass may take. A pass that ran over
    /// [`BOT_PASS_TARGET_MS`] shrinks it, a quick one grows it back, so a busy map spreads its away
    /// bots across more passes instead of blocking the map thread for one long one. The near-human
    /// and commanded tiers are never scaled: they are what a player sees respond.
    cohort_scale_pct: u32,
    /// Map-clock time (ms) at which the next Live/Coarse reclassification is due.
    next_classify_ms: u64,
    /// Telemetry: bots fully ticked since the last liveliness log flush, and when that flush is due.
    /// Confirms the near-human crowd is actually ticking at an interactive rate (the goal of the
    /// [`LIVE_AOI_CAP`] pool), and exposes the real per-bot tick cost so the cap/budget can be tuned.
    ticked_since_log: u64,
    next_liveliness_log_ms: u64,
    /// The per-map bot coordinator (the "brain above the brains"): each tick it directs the cohort by
    /// [`MapKind`](world_core::bot_host::MapKindTag) and emits assignment events the per-bot brains
    /// consume. Owned here because the host owns and ticks the bots; see [`coordinator`](crate::coordinator).
    coordinator: MapCoordinator,
    /// Bots that arrived from another map with a master, mapped to the map-clock deadline (set on
    /// their first tick here) until which a missing group context is read as "the roster has not
    /// caught up yet" rather than "no longer grouped". See [`ARRIVAL_ROSTER_GRACE_MS`].
    awaiting_roster: HashMap<u64, Option<u64>>,
    /// Process-wide shutdown flag, shared with the playerbot manager thread. Once set, `tick_bots`
    /// bails before driving any `block_on` DB work, so an in-map bot tick never races the
    /// tearing-down Tokio runtime (the "A Tokio 1.x context ... is being shutdown" panic).
    shutdown: Arc<AtomicBool>,
    /// The `lfg` / `need <role>` lines heard since the bots last ticked, resolved to one bot per
    /// open role before the next tick (design D26, [`group_broker`]).
    broker: group_broker::GroupBroker,
    /// Per bot: the refusals it told each player, so one is not repeated within the repeat delay.
    /// upstream: `PlayerbotSecurity::whispers`.
    refusals: HashMap<u64, playerbot::commands::security::RefusalMemory>,
    /// Per player: custom combat rotation saved via `.bot pol rot` (persisted across Auto toggles
    /// while on this map).
    custom_rotations: HashMap<u64, Vec<world_core::bot_host::CustomRotationEntry>>,
}

impl MapBotHost {
    /// An empty host for the `(map_id, instance_id)` map task, sharing the server's `shutdown` flag.
    #[must_use]
    pub fn new(map_id: u32, instance_id: u32, shutdown: Arc<AtomicBool>) -> Self {
        Self {
            map_id,
            instance_id,
            bots: HashMap::new(),
            last_level: HashMap::new(),
            seen_on_map: HashSet::new(),
            self_bots: HashSet::new(),
            last_spec_sync_ms: HashMap::new(),
            gear_fill_pending: HashSet::new(),
            resume_after: 0,
            priority_cursor: 0,
            near_human: HashSet::new(),
            hot: HashSet::new(),
            live: HashSet::new(),
            coarse_cursor: 0,
            cohort_scale_pct: 100,
            next_classify_ms: 0,
            ticked_since_log: 0,
            next_liveliness_log_ms: 0,
            broker: group_broker::GroupBroker::default(),
            refusals: HashMap::new(),
            custom_rotations: HashMap::new(),
            coordinator: MapCoordinator::new(),
            awaiting_roster: HashMap::new(),
            shutdown,
        }
    }

    /// Resolve the `lfg` / `need <role>` lines heard since the last tick: one bot per role the
    /// speaker's party still lacks gets the command (it answers as `LfgAction` does), and a role no
    /// bot here can take asks the population manager to log one in nearby (design D26).
    fn resolve_lfg_calls(&mut self, map: &mut dyn MapAccess, now_ms: u64) {
        use group_broker::{OpenRoles, Trust, open_roles};
        use playerbot::commands::{BotCommand, SecurityLevel};
        for call in self.broker.take_calls() {
            let Some(speaker) = map.unit_state(call.sender) else {
                continue; // not in the world here: `IsSafe(requester)`
            };
            let party = group_broker::party_of(map, call.sender);
            let (open, dungeon) = match open_roles(&call.command, &party) {
                OpenRoles::Fill { roles, dungeon } => (roles, dungeon),
                // A bad size: the first hearer says so (`LfgAction`'s error line).
                OpenRoles::BadSize => {
                    if let Some((bot, trust)) = call.hearers.first() {
                        self.enqueue_lfg(*bot, &call, call.command.clone(), trust);
                    }
                    continue;
                }
                OpenRoles::None => continue,
            };
            let (near, far) = self.lfg_candidates(map, &call, &party.members);
            let requester_level = u32::from(speaker.level);
            let stones = crate::meeting_stones::all();
            let at = map.unit_position(call.sender);
            let stone = at.and_then(|(x, y, _, _)| {
                playerbot::lfg::call_stone(
                    &stones,
                    dungeon.as_deref(),
                    requester_level,
                    (map.map_id(), x, y, map.unit_area_id(call.sender)),
                )
            });
            let window = playerbot::lfg::LevelWindow::for_stone_top(
                requester_level,
                stone,
                playerbot::config::get().get_a_group.dungeon_band_top,
            );
            let (picked, unfilled) = group_broker::pick_with_fallback(&open, &near, &far, window);
            for (role, bot) in picked {
                let trust = call
                    .hearers
                    .iter()
                    .find(|(hearer, _)| *hearer == bot)
                    .map_or(
                        Trust {
                            level: SecurityLevel::Invite,
                            refusal: None,
                        },
                        |(_, trust)| trust.clone(),
                    );
                let command = match &call.command {
                    BotCommand::NeedRole { dungeon, .. } => BotCommand::NeedRole {
                        role,
                        dungeon: dungeon.clone(),
                    },
                    other => other.clone(),
                };
                self.enqueue_lfg(bot, &call, command, &trust);
            }
            let slots = playerbot::lfg::slots_left(5, &party.counted);
            let unfilled: Vec<(u8, u32)> = unfilled
                .into_iter()
                .map(|role| (role, slots.left(role)))
                .collect();
            let area_id = stone.map_or(0, |s| s.area_id);
            self.request_logins(map, &call, speaker, (area_id, window), &unfilled, now_ms);
        }
    }

    /// The bots that may answer `call`, nearest pool first: everyone who heard it (for a whispered
    /// `need`, the bot it was whispered to), then every other bot on this map — a fitting bot out
    /// of earshot is a better answer than one logged in for the purpose.
    fn lfg_candidates(
        &self,
        map: &dyn MapAccess,
        call: &group_broker::LfgCall,
        party: &[u64],
    ) -> (Vec<group_broker::Candidate>, Vec<group_broker::Candidate>) {
        let near: Vec<u64> = call.hearers.iter().map(|&(bot, _)| bot).collect();
        let mut far: Vec<u64> = self
            .bots
            .keys()
            .copied()
            .filter(|bot| !near.contains(bot))
            .collect();
        far.sort_unstable();
        let whispered_to = call.whispered.then(|| near.first().copied()).flatten();
        (
            self.candidates_from(map, call, party, &near, whispered_to),
            self.candidates_from(map, call, party, &far, None),
        )
    }

    /// `pool`'s bots as broker candidates (`whispered_to` sorts first).
    fn candidates_from(
        &self,
        map: &dyn MapAccess,
        call: &group_broker::LfgCall,
        party: &[u64],
        pool: &[u64],
        whispered_to: Option<u64>,
    ) -> Vec<group_broker::Candidate> {
        let speaker_at = map.unit_position(call.sender);
        pool.iter()
            .filter_map(|&bot| {
                let state = self.bots.get(&bot)?;
                let unit = map.unit_state(bot)?;
                let dist_sq = if whispered_to == Some(bot) {
                    -1.0
                } else {
                    match (speaker_at, map.unit_position(bot)) {
                        (Some((sx, sy, sz, _)), Some((bx, by, bz, _))) => {
                            (sx - bx).powi(2) + (sy - by).powi(2) + (sz - bz).powi(2)
                        }
                        _ => f32::INFINITY,
                    }
                };
                Some(group_broker::Candidate {
                    bot,
                    role: playerbot::lfg::lfg_role_of(state.role),
                    level: u32::from(unit.level),
                    battleground: map.bot_in_battleground() || map.bot_in_battleground_queue(bot),
                    serves_human: map.bot_real_player_master(bot).is_some(),
                    in_party: party.contains(&bot),
                    dist_sq,
                    alive: unit.health > 0 && !unit.is_ghost,
                    sick: map
                        .unit_aura(bot, playerbot::world::wild::RESURRECTION_SICKNESS.0)
                        .is_some(),
                })
            })
            .collect()
    }

    /// Ask the population manager for a bot per `unfilled` role of `call`'s speaker, inside the
    /// call's level window, once per open slot per cooldown. `dungeon` is the area id of the
    /// dungeon the call is for (`0`: none) and the call's level window.
    fn request_logins(
        &mut self,
        map: &mut dyn MapAccess,
        call: &group_broker::LfgCall,
        speaker: world_core::bot_host::UnitState,
        dungeon: (u32, playerbot::lfg::LevelWindow),
        unfilled: &[(u8, u32)],
        now_ms: u64,
    ) {
        let get_a_group = playerbot::config::get().get_a_group.clone();
        if !get_a_group.spawn_on_demand || unfilled.is_empty() {
            return;
        }
        let (area_id, window) = dungeon;
        let Some((min_level, max_level)) = window.login_window() else {
            return;
        };
        let Some((x, y, z, _)) = map.unit_position(call.sender) else {
            return;
        };
        let cooldown_ms = u64::from(get_a_group.spawn_cooldown_secs).saturating_mul(1000);
        for &(role, open) in unfilled {
            if !self
                .broker
                .may_spawn(call.sender, role, open, now_ms, cooldown_ms)
            {
                continue;
            }
            let need = world_core::bot_host::GroupNeed {
                human: call.sender,
                role,
                min_level,
                max_level,
                alliance: speaker.team == 0,
                near: (map.map_id(), x, y, z),
                area_id,
            };
            if map.bot_request_group_need(need) {
                tracing::info!(
                    human = call.sender,
                    role = playerbot::lfg::role_word(role),
                    min_level,
                    max_level,
                    "get a group: no bot here fits, asking for one to log in"
                );
            }
        }
    }

    /// Hand `bot` an `lfg` / `need` command from `call`'s speaker.
    fn enqueue_lfg(
        &self,
        bot: u64,
        call: &group_broker::LfgCall,
        command: playerbot::commands::BotCommand,
        trust: &group_broker::Trust,
    ) {
        let Some(state) = self.bots.get(&bot) else {
            return;
        };
        let pc = playerbot::commands::PendingCommand::external(
            call.sender,
            trust.level,
            call.origin,
            command,
        )
        .with_refusal(trust.refusal.clone());
        state.pending_commands.lock().push_back(pc);
    }

    /// Rebuild the Live pool from cheap map signals, no more often than `CLASSIFY_INTERVAL_MS`. A bot
    /// is Live when [`classify_live`] holds (in combat / human master / instance); everything else is
    /// Coarse. This is the per-bot floor reduction: the bind/resync/master/level work of a full tick is
    /// paid every call only for Live bots, while the (potentially thousands of) Coarse bots are touched
    /// just a few at a time on the slow rotation. `is_overworld` is map-wide, so an instance promotes
    /// every bot on it to Live.
    fn reclassify(&mut self, map: &mut dyn MapAccess, now_ms: u64) {
        if now_ms < self.next_classify_ms {
            return;
        }
        self.next_classify_ms = now_ms.saturating_add(CLASSIFY_INTERVAL_MS);
        let in_instance = !map.is_overworld();
        // Refresh the cross-map group-leader cache (humans + bot leaders) once per sweep (shared across
        // every bot on this map, never per-bot), so a follower can resolve and travel to a leader who
        // crossed to another map.
        map.refresh_cross_map_masters();
        // The core bot machinery's playerbot settings (travel, summon) live in the AI config; hand
        // them down with the same sweep (idempotent, a few words).
        let cfg = playerbot::config::get();
        map.bot_configure(world_core::bot_host::BotCoreConfig {
            transport_teleport_type: cfg.transport_teleport_type,
            sight_distance: cfg.sight_distance,
            non_gm_free_summon: cfg.non_gm_free_summon,
            summon_at_innkeepers: cfg.summon_at_innkeepers_enabled,
            target_pos_recalc_distance: cfg.target_pos_recalc_distance,
        });
        // Humans on this map (sessioned only — never a bot). Fetched once per sweep, not per bot.
        // Empty in the common no-human-here case, so the proximity test below is skipped entirely.
        let humans = map.human_player_positions();
        // Publish this overworld map's humans to the process-wide presence registry, so an
        // operator's random relocation (`.rndbot`) never lands a bot on a human's screen — the
        // cross-map arrival the world-side teleport gate cannot see. Only overworld maps publish;
        // an empty list clears the map's entry when its last human leaves.
        if !in_instance {
            playerbot::human_presence::publish(self.map_id, &humans);
            // The zones those humans stand in, for the bots' channel chatter (only where a human
            // can hear it, design D24). Overworld only, like the positions: instance copies share a
            // map id, so one empty copy would clear another's entry.
            let human_zones = if humans.is_empty() {
                Vec::new()
            } else {
                map.human_player_zone_ids()
            };
            playerbot::human_presence::publish_zones(self.map_id, &human_zones);
        }
        self.live.clear();
        self.near_human.clear();
        // AOI candidates ranked nearest-first, so the LIVE_AOI_CAP is spent on the bots closest to a
        // human (the ones on screen) rather than an arbitrary slice of the spawn-pile. Proximity is
        // measured for EVERY bot (combat or not), so a bot fighting right next to the player joins the
        // reactive tier too, while an identical fight off in an empty zone does not.
        let mut aoi: Vec<(f32, u64)> = Vec::new();
        for &guid in self.bots.keys() {
            let has_master =
                self.self_bots.contains(&guid) || map.bot_real_player_master(guid).is_some();
            // Always-Live: in combat, serving a human master, or in an instance.
            if classify_live(map.unit_in_combat(guid), has_master, in_instance) {
                self.live.insert(guid);
            }
            // Reactive-tier membership is by PROXIMITY, independent of Live-ness. An escort / self-bot
            // is always reactive (it is with its human); otherwise a bot within AOI of some human is a
            // ranked candidate for the nearest-N cap.
            if has_master {
                self.live.insert(guid);
                self.near_human.insert(guid);
            } else if !humans.is_empty()
                && let Some(d2) = bot_min_dist_sq_to_human(map, guid, &humans)
                && d2 <= LIVE_AOI_YARDS_SQ
            {
                aoi.push((d2, guid));
            }
        }
        if !in_instance {
            self.bring_down_off_ironforge_roof(map);
        }
        // Keep only the nearest LIVE_AOI_CAP AOI bots; they form the reactive tier and are Live.
        cap_nearest(&mut aoi, LIVE_AOI_CAP);
        for (_, guid) in &aoi {
            self.live.insert(*guid);
            self.near_human.insert(*guid);
        }

        // Liveliness telemetry (~every 5s of map time): the Live pool size and how many bots were
        // fully ticked in the window. `ticked / window_secs / live` ≈ each Live bot's tick rate — the
        // "do the near-human bots feel alive?" number — and `window_ms / ticked` is the real per-bot
        // tick cost that sizes LIVE_AOI_CAP against BOT_TICK_BUDGET_MS.
        if now_ms >= self.next_liveliness_log_ms {
            if self.next_liveliness_log_ms != 0 && !humans.is_empty() {
                tracing::info!(
                    map_id = self.map_id,
                    instance_id = self.instance_id,
                    humans = humans.len(),
                    live = self.live.len(),
                    coarse = self.bots.len().saturating_sub(self.live.len()),
                    ticked_5s = self.ticked_since_log,
                    "bot liveliness"
                );
            }
            self.ticked_since_log = 0;
            self.next_liveliness_log_ms = now_ms.saturating_add(5_000);
        }
    }

    /// Puts any bot standing on the Ironforge mountain top back down in the city
    /// ([`world_core::ironforge_roof`]): `bot_teleport` to its own spot lands it on the floor under
    /// it, or the nearest city floor point. A bot in combat, dead, on a flight, or driving its own
    /// player's character (`.bot self`) is left alone. Once a classify sweep, so a bot already up
    /// there (saved there, or carried up before the hop guard) comes down within a second, and an
    /// owner taking an always-online alt over is not handed it on the mountain.
    fn bring_down_off_ironforge_roof(&self, map: &mut dyn MapAccess) {
        for &guid in self.bots.keys() {
            if self.self_bots.contains(&guid) {
                continue;
            }
            let Some((x, y, z, _)) = map.unit_position(guid) else {
                continue;
            };
            if !world_core::ironforge_roof::on_roof(self.map_id, x, y, z)
                || map.unit_in_combat(guid)
                || !map.unit_is_alive(guid)
                || map.unit_on_taxi(guid)
            {
                continue;
            }
            tracing::info!(
                guid,
                x,
                y,
                z,
                "a bot on the Ironforge mountain top is put back down in the city"
            );
            map.bot_teleport(guid, self.map_id, x, y, z);
        }
    }

    /// Whether `.bot self` is allowed at all. `BotSelfBotLevel::DISABLED (0)` gates the whole
    /// feature off; the other levels (`GM_ONLY`/`ACTIVE_BY_COMMAND`/…) all permit it here, since
    /// `.bot` is already GM-gated by the command table. upstream: `PlayerbotAIConfig::selfBotLevel`.
    fn self_bot_feature_enabled() -> bool {
        playerbot::config::get().self_bot_level != 0
    }

    /// Attach AI to a real player's own live character. Pre-marks `seen_on_map` and `spoken` so the
    /// first tick neither re-rolls the player's gear (the factory pass) nor blurts the Phase-C
    /// greeting — a self-bot drives a real, geared character. The class-agnostic provisional identity
    /// is re-synced to the player's true class/spec on the first ticked pass (map bound). upstream:
    /// `OnBotLogin(master)` attaches AI without running `PlayerbotFactory::Randomize`.
    fn attach_self_bot(&mut self, guid: u64) {
        let mut state = create_bot(
            guid,
            NativeWorld::new(guid),
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
        );
        if let Some(entries) = self.custom_rotations.get(&guid) {
            state.settings.custom_rotation = entries
                .iter()
                .map(|rule| playerbot::bot::settings::CustomRotationRule {
                    spell_id: rule.spell_id,
                    name: rule.name.clone(),
                    cond: rule.cond,
                })
                .collect();
        }
        self.bots.insert(guid, state);
        self.seen_on_map.insert(guid);
        self.self_bots.insert(guid);
    }

    /// Detach AI from a self-botting character, returning manual control. upstream:
    /// `DisablePlayerBot(master->GetGUIDLow())`.
    fn detach_self_bot(&mut self, guid: u64) {
        // The player takes manual control back: the AI is dropped, not carried anywhere.
        let _ = self.bot_left(guid);
    }

    /// Re-derive a bot's real class (`unit_class`) and spec (`bot_get_spec_tab` → [`spec_from_tab`])
    /// from live map state and rebuild its behaviour trees if they changed. Requires the bot's
    /// `NativeWorld` to already be bound to the live map. A no-op once the bot runs the right
    /// `(class, spec)`. upstream: `AiFactory::createAiObjectContext` + `AddDefaultCombatStrategies`,
    /// which read the bot's class and `GetPlayerSpecTab` when the AI is built.
    fn resync_class_spec(state: &mut BotState<NativeWorld>, guid: u64) {
        let Some(class) = PlayerClass::from_class_id(state.interface.unit_class(guid)) else {
            // The unit isn't readable yet (class 0) — leave the provisional identity and retry on
            // the next poll once the character is fully on the map.
            return;
        };
        let Some(tab) = state.interface.bot_get_spec_tab() else {
            // The bot is not readable on this map yet (mid map-transfer — stepping into an instance
            // is the common case). Its talents cannot be read, so KEEP the identity it already has and
            // retry next poll. Guessing here is destructive: an unreadable read used to come back as
            // tab 0, which re-specced a Protection warrior to ARMS and a Holy priest to DISCIPLINE,
            // and `rebuild_for_class_spec` then wiped the bot's strategies, class prefs and BDI —
            // every bot randomising itself the moment the party zoned into a dungeon.
            return;
        };
        let level = state.interface.unit_level(guid);
        // A human-chosen spec outranks the talent-derived one. Picking a spec changes the AI, not
        // the character's talent investment, so re-deriving here would read the OLD tab, rebuild the
        // bot onto the old spec, and take its strategies/class-prefs with it — the addon's spec
        // button appearing to work and then reverting a few seconds later. Keep resyncing the CLASS
        // (that is read from live state and is never a preference), just not the spec.
        let spec = if state.spec_pinned {
            state.spec
        } else {
            spec_from_tab(class, tab, level)
        };
        rebuild_for_class_spec(state, class, spec);
    }

    /// Phase A of a bot's tick, on the map thread with the **live** map bound: the one-time factory
    /// pass, periodic class/spec resync, level-up bookkeeping, and master resolution — everything that
    /// reads or mutates live map state. Returns whether the bot has a master (one of the two "hot"
    /// signals; the other, in-combat, is captured during decide). The read-only decide pass runs
    /// afterwards against a `&MapData` snapshot, and apply replays its intents on the live map. Field
    /// accesses stay disjoint from the `self.bots` borrow.
    fn prepare_bot(&mut self, map: &mut dyn MapAccess, guid: u64, now_ms: u64) -> bool {
        // First time this MAP's host sees the bot. Used only to force one class/spec resync below;
        // it must never gate a factory randomize (see `seen_on_map`).
        let first_sight_here = self.seen_on_map.insert(guid);
        let fill_gear = self.gear_fill_pending.remove(&guid);
        let Some(state) = self.bots.get_mut(&guid) else {
            return false;
        };
        let state = state.as_mut();
        // Bind the live map for this one synchronous pass, then clear it.
        state.interface.bind(map);
        // Fresh login: a random bot whose level has outrun its gear gets its empty slots filled,
        // once (never touching what it wears). See `factory::fill_empty_gear`.
        if fill_gear {
            // Silvermoon: the empty-slot gear fill and the free repair are factory gifts, so they
            // only run when the bot holds the matching cheat (`item` / `repair`, both off by
            // default). Without them a bot keeps exactly what it looted, quested, crafted or bought.
            let cheats = state.interface.bot_cheat_mask();
            let mut tx = FactoryTransaction::new(&mut state.interface);
            let filled = if cheats & factory::BOT_CHEAT_ITEM != 0 {
                factory::fill_empty_gear(&mut tx)
            } else {
                0
            };
            // Restock the consumables a bot burns through — healing / mana potions, food, drink,
            // ammo, reagents — as upstream refreshes a random bot each time it is (re)placed in the
            // world. Without it a bot drank its randomize-day potions once and fought every fight
            // after that with none (live: no bot around the human carried a healing potion).
            // Gated on the item cheat inside. upstream: `RandomPlayerbotMgr::Refresh` →
            // `PlayerbotFactory::Refresh`.
            factory::refresh(&mut tx);
            tx.commit();
            if filled > 0 {
                tracing::debug!(guid, filled, "playerbot: filled empty gear slots at login");
            }
            // The same refresh mends its gear for free: a bot logs back in whole, not on the
            // broken gear its last deaths left it (live R11: a tank logged in for a Deadmines run
            // with nine of fifteen items at zero durability — no armour, no weapon damage — and
            // the run wiped on every pull). upstream: `RandomPlayerbotMgr::Refresh` →
            // `bot->DurabilityRepairAll(false, 1.0f)`.
            let mended = if cheats & factory::BOT_CHEAT_REPAIR != 0 {
                state.interface.factory_repair_all_free()
            } else {
                0
            };
            if mended > 0 {
                tracing::debug!(guid, mended, "playerbot: repaired gear at login");
            }
            // The spell half: learn the class kit the bot's level allows (trainer spells and the
            // class quests' rewards), so a bot whose spellbook was laid down before a fix to that
            // pass — or that levelled while the pass missed a spell — is whole again without waiting
            // for its next ding. Gear-free and idempotent. upstream: the `InitAvailableSpells` half
            // of `RandomPlayerbotMgr::UpdateGearSpells` (`learnClassLevelSpells(true)`).
            // Trainer spells are only handed out with `auto_learn_trainer_spells`; otherwise the bot
            // buys them from its trainer (the `train_class` behaviour) and only the class-quest kit
            // is topped up here.
            if playerbot::config::get().auto_learn_trainer_spells {
                state.interface.bot_learn_class_level_spells(true);
            } else {
                state.interface.bot_learn_class_quest_spells();
            }
            // Talents: a bot holding more talent ranks than its level allows (the decide-phase
            // level-up once spent its points over and over; Silvermoon, Dec 1) has them wiped and
            // spends its real budget again along its spec. A bot within budget is untouched.
            // upstream: `Player::UpdateFreeTalentPoints(true)`, then `PlayerbotFactory::InitTalentsTree`
            // A player's own always-online character keeps its talents as its owner left them
            // (Silvermoon, S Dec 1: "leave talents to me").
            if !state.interface.self_is_owned_character() {
                state.interface.bot_reset_talents_if_over_budget();
                playerbot::factory::talents::init_talents_tree_in(&mut state.interface, true);
            }
        }
        // NOTE: no factory pass here. Randomization is owned solely by the random-bot manager,
        // which gates it on the durable `randomize` row in `ai_playerbot_random_bots` (absent/expired
        // → randomize, and it holds gear for a max-level bot) and dispatches `FactoryOp::Randomize`
        // to this host. Running a full `factory::randomize` on first sight *here* meant every zone-in
        // re-rolled the bot, because a per-map host has never seen it before.
        // upstream: `RandomPlayerbotMgr::ProcessBot` owns the randomize timer; the factory has no
        // per-map entry point.
        // Re-derive the bot's real class/spec now that the live map is bound (the AI is created
        // class-agnostic in `bot_entered`, before any map). Runs on first entry and then on a
        // throttle so a bot's spec converges to its real talent build as the factory's deferred
        // talent application fills in over the following minute.
        let resync = first_sight_here
            || self
                .last_spec_sync_ms
                .get(&guid)
                .is_none_or(|&t| now_ms.saturating_sub(t) >= SPEC_RESYNC_MS);
        if resync {
            Self::resync_class_spec(state, guid);
            self.last_spec_sync_ms.insert(guid, now_ms);
        }
        // Level-up detection: compare the bot's live level to what we last saw. On an
        // increase (after the first observation) flag it so `bot_just_leveled` reports once.
        let current_level = state.interface.unit_level(guid);
        if self
            .last_level
            .get(&guid)
            .is_some_and(|&prev| current_level > prev)
        {
            state.interface.set_just_leveled(current_level);
            // Event-driven training: queue a `LeveledUp` so the next `process_events` trains the new
            // level's class spells and advances the fixed talent build ONCE — the event replacement
            // for the deleted 60 s `LearnTrainerSpells`/`ApplyTalentBuild` polls. Never touches gear
            // (law §7.3). See docs/design/bot-event-driven-brain.md §8 Round 2.
            state.events.lock().push_back(BotEvent::LeveledUp {
                level: current_level,
            });
        }
        self.last_level.insert(guid, current_level);
        // Resolve this bot's master for the tick. A self-botting real player is its own master;
        // every grouped random bot follows the core-selected leader when that is a human, and the
        // human of its party when a bot leads (the meeting-stone queue makes the lowest guid the
        // leader, often a bot); a bot-only party follows its bot leader. The registry is the
        // authority for leader hand-offs, so a departing human leaves a bot-led group intact
        // instead of dropping its remaining members into unrelated autonomous buckets.
        // upstream: `PlayerbotAI::UpdateAI` ("test BG master set").
        let leader = if self.self_bots.contains(&guid) {
            Some(guid)
        } else {
            state.interface.bot_group_master()
        };
        // Just arrived with a master and the map has no group context for the bot yet: that is the
        // roster lagging the hand-off, not the bot leaving its group — keep the master it arrived
        // with (no `MasterChanged`, no orphan hearth, no autonomous purpose) until the roster lands
        // or the grace runs out.
        let awaiting = self.awaiting_roster.get_mut(&guid).is_some_and(|deadline| {
            roster_still_pending(
                deadline,
                now_ms,
                leader.is_some() || state.interface.bot_group_size() > 0,
            )
        });
        if !awaiting {
            self.awaiting_roster.remove(&guid);
        }
        state.roster_pending = awaiting;
        let master = if awaiting { state.master_guid } else { leader };
        // Change-detect the master and emit `MasterChanged` on the edge only (not every tick), the
        // same way the level-up detection above emits `LeveledUp`. This is the first coordinator-class
        // event: the next `process_events` re-orients the bot (clears any stale coordinator role so a
        // fresh assignment lands) instead of the master silently flipping mid-tick. See
        // docs/design/bot-event-driven-brain.md §3.
        if master != state.master_guid {
            state
                .events
                .lock()
                .push_back(BotEvent::MasterChanged { master });
        }
        state.set_master(master);
        state.interface.unbind();
        master.is_some()
    }

    /// Phase B: run each cohort bot's behaviour tree **read-only** against the `Sync` sim view,
    /// recording its commands as [`BotIntent`](world_core::world::BotIntent)s instead of applying
    /// them, across a scoped worker pool. Behaviour-identical to ticking in place — the BT never
    /// depends on seeing its own commands' effects mid-tick (the `MockWorld` suite proves this) — save
    /// for a few reads degraded off a bare `&MapData` (nav line-of-sight etc.), re-validated on apply.
    /// In-combat is captured while the decide view is bound so apply need not touch the unbound
    /// interface. Returns `(guid, intents, in_combat)` for each bot decided before `deadline`.
    ///
    /// The map thread is stalled for the (worker-count-shortened) decide window: the workers borrow
    /// `&self.sim` (which is `Sync`) and a disjoint `&mut BotState` each, so the barrier is sound with
    /// no copy. `block_in_place` frees the map's tokio worker so sibling maps keep running on other
    /// runtime threads. Falls back to a serial pass off a multi-thread runtime (where `block_in_place`
    /// would panic) or for a trivially small batch.
    fn decide_cohort(
        bots: &mut HashMap<u64, Box<BotState<NativeWorld>>>,
        sim: &world_core::world::MapData,
        los: nav::LosView<'_>,
        cohort: &[u64],
        deadline: Instant,
    ) -> Vec<(u64, Vec<world_core::world::BotIntent>, bool)> {
        let mut refs = Self::cohort_refs(bots, cohort);
        let handle = tokio::runtime::Handle::try_current().ok();
        let multi = handle
            .as_ref()
            .is_some_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
        let workers = decide_worker_count(
            std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
            refs.len(),
        );
        if !multi || workers <= 1 {
            return Self::decide_shard(&mut refs, sim, los, deadline);
        }
        let handle = handle.expect("multi-thread flavor implies a current handle");
        // Round-robin the priority-ordered refs into `workers` shards, so every shard's earliest bots
        // are the highest-priority ones — a deadline then truncates each shard's tail (the
        // least-important bots) rather than starving a whole tier stuck on one slow shard.
        let mut shards: Vec<Vec<&mut BotState<NativeWorld>>> =
            (0..workers).map(|_| Vec::new()).collect();
        for (i, state) in refs.into_iter().enumerate() {
            shards
                .get_mut(i % workers)
                .expect("i % workers is in 0..workers")
                .push(state);
        }
        tokio::task::block_in_place(|| {
            std::thread::scope(|scope| {
                let joins: Vec<_> = shards
                    .into_iter()
                    .map(|mut shard| {
                        let handle = handle.clone();
                        // Bot decision runs a recursive behaviour-tree walk here; a scoped thread
                        // inherits the 2 MiB std default, so widen it to match the world runtime's
                        // worker stack and keep a deep tree (or a deep sim read) off the overflow edge.
                        std::thread::Builder::new()
                            .stack_size(DECIDE_THREAD_STACK_SIZE)
                            .spawn_scoped(scope, move || {
                                // A scoped thread is not a tokio worker; lend the blocking sim reads a
                                // runtime to drive on for this thread's lifetime, cleared on the way out.
                                world_core::set_decide_runtime(Some(handle));
                                let out = Self::decide_shard(&mut shard, sim, los, deadline);
                                world_core::set_decide_runtime(None);
                                out
                            })
                            .expect("spawning a scoped bot-decide thread")
                    })
                    .collect();
                joins
                    .into_iter()
                    .flat_map(|join| join.join().expect("bot decide worker panicked"))
                    .collect()
            })
        })
    }

    /// Gather the cohort's bot states as a `Vec` of disjoint `&mut BotState`, ordered by the cohort's
    /// tier priority. `HashMap::iter_mut` is the only borrow-checkable way to take many `&mut` values
    /// at once (a per-guid `get_mut` in a closure would escape it), so collect in map order then
    /// reorder to cohort order — the tier-priority order the decide phase should process (and shard)
    /// in, so a deadline truncates the least-important bots first.
    fn cohort_refs<'b>(
        bots: &'b mut HashMap<u64, Box<BotState<NativeWorld>>>,
        cohort: &[u64],
    ) -> Vec<&'b mut BotState<NativeWorld>> {
        let order: HashMap<u64, usize> = cohort.iter().enumerate().map(|(i, g)| (*g, i)).collect();
        let mut refs: Vec<&mut BotState<NativeWorld>> = bots
            .iter_mut()
            .filter(|(guid, _)| order.contains_key(*guid))
            .map(|(_, st)| st.as_mut())
            .collect();
        refs.sort_unstable_by_key(|st| order.get(&st.handle).copied().unwrap_or(usize::MAX));
        refs
    }

    /// Decide one shard of bots (a disjoint slice of `&mut BotState`) against the shared sim view,
    /// stopping at `deadline` (but always deciding at least the first). Runs on the map thread
    /// (serial path) or a scoped worker thread (parallel path) — identical logic either way.
    fn decide_shard(
        shard: &mut [&mut BotState<NativeWorld>],
        sim: &world_core::world::MapData,
        los: nav::LosView<'_>,
        deadline: Instant,
    ) -> Vec<(u64, Vec<world_core::world::BotIntent>, bool)> {
        let mut out = Vec::with_capacity(shard.len());
        for state in shard.iter_mut() {
            if !out.is_empty() && Instant::now() >= deadline {
                break;
            }
            let mut decide = DecideAccess::new(sim, los);
            state.interface.bind(&mut decide);
            bot_tick(state, BOT_TICK_MS, false);
            // While the decide view is still bound, capture in-combat (a read off the live sim) so
            // phase C never touches the now-unbound interface.
            let in_combat = state.self_in_combat();
            state.interface.unbind();
            out.push((state.handle, std::mem::take(&mut decide.intents), in_combat));
        }
        out
    }
}

/// Extract `(quest_id, quest_action, phase_label)` from a self-bot's blackboard for the
/// `SilvermoonBrain` status panel (`1` = picking up, `2` = turning in, `3` = working objective).
fn self_bot_quest_phase(
    bb: &playerbot::engine::blackboard::Blackboard,
    purpose: playerbot::bot::purpose::Purpose,
) -> (Option<u32>, u8, String) {
    use playerbot::engine::blackboard::{Key, QUEST_SPOT_ROLE_PICKUP, QUEST_SPOT_ROLE_TURNIN};
    let turnin_try = bb.get_u32(Key::TurnInTryQ).filter(|&q| q != 0);
    let hub_quest = bb.get_u32(Key::QuestHubSpotQuestId).filter(|&q| q != 0);
    let hub_role = bb.get_u32(Key::QuestHubSpotRole).unwrap_or(0);
    let arrived = bb.get_u64(Key::QuestHubSpotSinceMs).is_some();
    let kills = bb.get_u32(Key::QuestHubSpotKills).unwrap_or(0);
    let kill_goal = bb.get_u32(Key::QuestHubSpotKillGoal).unwrap_or(0);

    let (quest_id, quest_action) = if let Some(qid) = turnin_try {
        (Some(qid), 2)
    } else if purpose == playerbot::bot::purpose::Purpose::QuestHub
        && let Some(qid) = hub_quest
    {
        let action = match hub_role {
            QUEST_SPOT_ROLE_PICKUP => 1,
            QUEST_SPOT_ROLE_TURNIN => 2,
            _ => 3,
        };
        (Some(qid), action)
    } else {
        (None, 0)
    };
    let phase = match quest_action {
        1 => {
            if arrived {
                "Talking to quest giver".to_owned()
            } else {
                "Heading to quest giver".to_owned()
            }
        }
        2 => {
            if arrived || turnin_try.is_some() {
                "Talking to quest giver".to_owned()
            } else {
                "Heading to turn in".to_owned()
            }
        }
        3 => {
            if !arrived {
                "Heading to quest area".to_owned()
            } else if kill_goal > 0 {
                format!("Working objective ({kills}/{kill_goal})")
            } else {
                "Working objective".to_owned()
            }
        }
        _ => String::new(),
    };
    (quest_id, quest_action, phase)
}

impl BotHost for MapBotHost {
    #[expect(
        clippy::too_many_lines,
        reason = "one linear per-tick orchestration: reclassify → cohort selection → prepare → coordinate → decide → apply; splitting it would scatter the phase ordering the comments carry"
    )]
    fn tick_bots(&mut self, map: &mut dyn MapAccess, now_ms: u64) {
        if self.shutdown.load(Ordering::Relaxed) {
            // Server is shutting down: skip the tick so no bot drives a synchronous `block_on` DB
            // call into a runtime that is being torn down. Keeping this branch instant also lets the
            // map task handle `MapCommand::Shutdown` promptly, inside the drain budget.
            return;
        }
        if self.bots.is_empty() {
            return;
        }

        let pass_start = Instant::now();
        self.reclassify(map, now_ms);
        self.resolve_lfg_calls(map, now_ms);

        let start = Instant::now();
        let budget = Duration::from_millis(BOT_TICK_BUDGET_MS);
        let was_hot = std::mem::take(&mut self.hot);

        // --- Cohort selection: the same three LOD tiers, in priority order, but now *gathering* the
        // guids to tick this call rather than ticking each inline — so the reasoning (phase B) can run
        // as one batch across a worker pool. Each tier round-robins from its cursor so every bot in it
        // comes up in turn; the tiers are disjoint by construction, so the concatenation needs no
        // dedup. Each tier is capped so the serial prepare/apply stay cheap and the whole cohort fits
        // the wall-clock budget under parallel decide (which is what preserves the old coarse "always
        // creep forward" floor: the cohort is small enough to decide in full before the deadline).

        // Tier 1: REACTIVE — near-human bots, cycled via `priority_cursor` so all on-screen bots feel
        // alive. Already bounded by LIVE_AOI_CAP in `reclassify`, so the whole tier is taken.
        let mut priority: Vec<u64> = self
            .bots
            .keys()
            .copied()
            .filter(|guid| self.near_human.contains(guid))
            .collect();
        priority.sort_unstable();
        let t1 = coarse_slice(&priority, self.priority_cursor, priority.len());

        // Tier 2: BEST-EFFORT ROTATION — other Live (or just-hot) bots away from any human, round-robin
        // via `resume_after`, capped at ROTATION_PER_CALL so a large away population sweeps in slices.
        let mut rotation: Vec<u64> = self
            .bots
            .keys()
            .copied()
            .filter(|guid| {
                (self.live.contains(guid) || was_hot.contains(guid))
                    && !self.near_human.contains(guid)
            })
            .collect();
        rotation.sort_unstable();
        let t2 = coarse_slice(
            &rotation,
            self.resume_after,
            scaled_cap(ROTATION_PER_CALL, self.cohort_scale_pct),
        );

        // Tier 3: COARSE — far-from-any-human bots, slow round-robin, COARSE_PER_CALL per call so the
        // far world keeps creeping forward. Tracked in `coarse_set` so one found hot (it wandered into
        // a fight) is promoted to Live at once rather than waiting for the next reclassify.
        let mut coarse_order: Vec<u64> = self
            .bots
            .keys()
            .copied()
            .filter(|guid| {
                !self.live.contains(guid)
                    && !self.near_human.contains(guid)
                    && !was_hot.contains(guid)
            })
            .collect();
        coarse_order.sort_unstable();
        let t3 = coarse_slice(
            &coarse_order,
            self.coarse_cursor,
            scaled_cap(coarse_per_call(), self.cohort_scale_pct),
        );
        let coarse_set: HashSet<u64> = t3.iter().copied().collect();

        // Tier 0: COMMANDED — a bot holding a queued human command ticks THIS call, whatever its LOD
        // tier says. Commands are only drained inside a bot's own tick (`process_commands`), and the
        // tiers below are bounded + round-robin, so a bot that is away from its commander (or simply
        // loses the rotation lottery) sat on the order for many ticks — the "the addon is sometimes
        // not responsive" report, and why it looked random: it depended on proximity and population.
        // A human order is a hard input, not best-effort ambience, so it pre-empts the LOD schedule.
        // Ordered first so the budgeted decide phase (which walks the cohort in order) never drops it.
        let commanded: Vec<u64> = self
            .bots
            .iter()
            .filter(|(_, state)| !state.pending_commands.lock().is_empty())
            .map(|(&guid, _)| guid)
            .collect();

        // Dedupe while preserving the tier-priority order: commanded first, then the normal tiers.
        let mut cohort: Vec<u64> = Vec::with_capacity(commanded.len() + t1.len() + t2.len());
        let mut seen: HashSet<u64> = HashSet::new();
        for guid in commanded
            .into_iter()
            .chain(t1.iter().copied())
            .chain(t2.iter().copied())
            .chain(t3.iter().copied())
        {
            if seen.insert(guid) {
                cohort.push(guid);
            }
        }

        if cohort.is_empty() {
            // Nothing to tick, but still carry the hot flag forward so hot bots the reclassify hasn't
            // caught yet aren't briefly demoted to Coarse.
            for &guid in &was_hot {
                if self.bots.contains_key(&guid) {
                    self.hot.insert(guid);
                }
            }
            return;
        }

        // --- Phase A: PREPARE (serial, live map bound): the one-time factory pass, spec resync, level
        // bookkeeping, and master resolution — everything that reads or mutates live map state. Records
        // the master-hot signal per bot for the phase-C bookkeeping.
        let mut master_hot: HashSet<u64> = HashSet::new();
        for &guid in &cohort {
            if self.prepare_bot(map, guid, now_ms) {
                master_hot.insert(guid);
            }
        }

        // --- Coordinator: the per-`MapKind` "brain above the brains". Runs after prepare (so masters
        // are freshly resolved) and before decide (so the assignment events it emits are drained by
        // this same tick's `process_events`). It only produces events onto the cohort's queues — it
        // never mutates a bot directly. `map_kind_tag()` borrows the map read-only and returns before
        // the coordinator touches `self.bots`, so the two field borrows stay disjoint.
        let map_kind = map.map_kind_tag();
        self.coordinator
            .tick(map_kind, map, &cohort, &mut self.bots);

        // --- Phase B: DECIDE (read-only against the `Sync` sim view): run each bot's behaviour tree,
        // recording its commands as intents, until the wall-clock budget is spent. The immutable sim
        // borrow is scoped to `decided`, so it ends before the `&mut map` apply below.
        let deadline = start + budget;
        let decided = {
            // Two shared borrows of the live map, both held only for the decide window (the map thread
            // is blocked, so no nav mutation races them) and dropped before the `&mut map` apply below:
            // the `Sync` sim view and the `Sync` resident-LoS view the workers raycast against.
            let sim = map.sim_data();
            let los = map.los_view();
            Self::decide_cohort(&mut self.bots, sim, los, &cohort, deadline)
        };

        // --- Phase C: APPLY (serial, live map bound) + hot/live bookkeeping. Replay each bot's intents
        // in guid order, so the apply is deterministic regardless of the decide pool's finish order.
        let mut decided = decided;
        decided.sort_unstable_by_key(|(guid, _, _)| *guid);
        let mut ticked: HashSet<u64> = HashSet::with_capacity(decided.len());
        for (guid, intents, in_combat) in decided {
            for intent in intents {
                // Replay the intent on the live map; the three status-enum commands (gather / skin /
                // fishing) hand back their real 0/1/2 result and a unit-targeted cast whether it
                // started, which we stash on the bot for its next decide to read (the read-only
                // decide can't compute either — see `bot_status`).
                if let Some(feedback) = apply_bot_intent_capturing(map, intent)
                    && let Some(bot) = self.bots.get_mut(&guid)
                {
                    bot.interface.record_intent_feedback(feedback, map.now_ms());
                }
            }
            // The pet stance the bot set this decide (a pull sets its pet passive and restores it
            // after) has no recorded-intent form: write it on the live map now.
            if let Some(stance) = self
                .bots
                .get_mut(&guid)
                .and_then(|bot| bot.interface.take_pending_pet_react())
                && let Some(live) = map.live_map_state()
            {
                live.bot_set_pet_react_state(guid, stance.raw());
            }
            ticked.insert(guid);
            self.ticked_since_log = self.ticked_since_log.saturating_add(1);
            // A bot fighting, or escorting/serving a human master, must keep ticking promptly next call.
            let hot = master_hot.contains(&guid) || in_combat;
            if hot {
                self.hot.insert(guid);
            }
            if hot && coarse_set.contains(&guid) {
                self.live.insert(guid);
            }
        }

        // Advance each tier's round-robin cursor ONLY to the last bot that actually decided before
        // the wall-clock deadline, so bots shed by the budget are picked up first on the next tick
        // instead of being skipped for an entire rotation.
        if let Some(&last) = t1.iter().rev().find(|g| ticked.contains(g)) {
            self.priority_cursor = last;
        }
        if let Some(&last) = t2.iter().rev().find(|g| ticked.contains(g)) {
            self.resume_after = last;
        }
        if let Some(&last) = t3.iter().rev().find(|g| ticked.contains(g)) {
            self.coarse_cursor = last;
        }

        // Carry forward the hot flag for hot bots the budget didn't reach, so they aren't briefly
        // demoted to Coarse before the next reclassify catches them.
        for &guid in &was_hot {
            if !ticked.contains(&guid) && self.bots.contains_key(&guid) {
                self.hot.insert(guid);
            }
        }
        let elapsed_ms = u64::try_from(pass_start.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.cohort_scale_pct = next_cohort_scale(self.cohort_scale_pct, elapsed_ms);
    }

    fn bot_entered(&mut self, guid: u64, carried: Option<BotAiCarry>) {
        // A far teleport hands over the bot's AI from the map it left: keep it — its mode,
        // strategies, formation, spec pin and guard post are the player's configuration — and only
        // re-arm the transient state. upstream: `HandleTeleportAck` keeps the `PlayerbotAI` and
        // calls `Reset()`.
        if let Some(mut state) =
            carried.and_then(BotAiCarry::downcast::<Box<BotState<NativeWorld>>>)
            && state.handle == guid
        {
            state.reset_after_map_change();
            if state.master_guid.is_some() {
                // The group roster reaches this map a beat after the bot; until it does (or the
                // grace runs out) the bot keeps the master it arrived with.
                self.awaiting_roster.insert(guid, None);
            }
            self.bots.insert(guid, state);
            return;
        }
        // A fresh login: only the guid is known — no map is bound here, so the bot's real class
        // isn't yet readable. Create a provisional Warrior/Arms identity; the first `tick_bots` pass
        // (where the live map IS bound) re-derives the real class/spec via `resync_class_spec` and
        // rebuilds the behaviour trees before the bot's first AI tick.
        let state = create_bot(
            guid,
            NativeWorld::new(guid),
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
        );
        self.bots.insert(guid, state);
        self.gear_fill_pending.insert(guid);
    }

    fn bot_left(&mut self, guid: u64) -> Option<BotAiCarry> {
        self.last_level.remove(&guid);
        self.seen_on_map.remove(&guid);
        self.self_bots.remove(&guid);
        self.last_spec_sync_ms.remove(&guid);
        self.gear_fill_pending.remove(&guid);
        self.hot.remove(&guid);
        self.live.remove(&guid);
        self.awaiting_roster.remove(&guid);
        self.bots.remove(&guid).map(BotAiCarry::new)
    }

    fn toggle_self_bot(&mut self, guid: u64) -> SelfBotOutcome {
        if !Self::self_bot_feature_enabled() {
            return SelfBotOutcome::FeatureDisabled;
        }
        if self.self_bots.contains(&guid) {
            self.detach_self_bot(guid);
            SelfBotOutcome::Disabled
        } else {
            self.attach_self_bot(guid);
            SelfBotOutcome::Enabled
        }
    }

    fn set_self_bot(&mut self, guid: u64, on: bool) -> bool {
        // Idempotent variant used by the manager to re-attach a persisted self-bot on login. Returns
        // whether the state changed. Honours the same feature gate as the operator toggle.
        if !Self::self_bot_feature_enabled() {
            return false;
        }
        match (on, self.self_bots.contains(&guid)) {
            (true, false) => {
                self.attach_self_bot(guid);
                true
            }
            (false, true) => {
                self.detach_self_bot(guid);
                true
            }
            _ => false,
        }
    }

    fn is_self_bot(&self, guid: u64) -> bool {
        self.self_bots.contains(&guid)
    }

    fn self_bot_brain_status(&self, guid: u64) -> Option<world_core::bot_host::SelfBotBrainStatus> {
        if !self.self_bots.contains(&guid) {
            return None;
        }
        let state = self.bots.get(&guid)?;
        let sanitize = |s: &str| s.replace(';', ",");
        let goal = match state.active_fsm {
            playerbot::engine::macro_fsm::ActiveFsm::Dead => "Dead",
            playerbot::engine::macro_fsm::ActiveFsm::Combat => "Fighting",
            playerbot::engine::macro_fsm::ActiveFsm::World => match state.purpose {
                playerbot::bot::purpose::Purpose::QuestHub => "Questing",
                playerbot::bot::purpose::Purpose::Gather => "Gathering",
                playerbot::bot::purpose::Purpose::Travel => "Travelling",
                playerbot::bot::purpose::Purpose::Town => "Visiting town",
            },
        };
        let (quest_id, quest_action, quest_phase) =
            self_bot_quest_phase(&state.blackboard, state.purpose);
        #[cfg(feature = "bot-debug")]
        let raw_line = {
            let summary = playerbot::bot::inspect::summary(state, self.map_id, self.instance_id);
            let stripped = summary
                .why
                .strip_prefix("On its own: ")
                .unwrap_or(&summary.why);
            // Strip raw internal movement coordinates (" — moving: idle to (-5835, -183) ...")
            // so the player-facing panel stays readable.
            let cleaned = stripped.split(" — moving:").next().unwrap_or(stripped);
            let mut chars = cleaned.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => goal.to_owned(),
            }
        };
        #[cfg(not(feature = "bot-debug"))]
        let raw_line = goal.to_owned();
        let reason = if quest_id.is_some()
            && state.active_fsm == playerbot::engine::macro_fsm::ActiveFsm::World
        {
            quest_phase
        } else {
            String::new()
        };
        Some(world_core::bot_host::SelfBotBrainStatus {
            goal: sanitize(goal),
            target: String::new(),
            reason: sanitize(&reason),
            line: sanitize(&raw_line),
            quest_id,
            quest_action,
        })
    }

    fn set_custom_rotation(
        &mut self,
        guid: u64,
        entries: Vec<world_core::bot_host::CustomRotationEntry>,
        append: bool,
    ) {
        let slot = self.custom_rotations.entry(guid).or_default();
        if append {
            slot.extend(entries);
        } else {
            *slot = entries;
        }
        let mapped: Vec<playerbot::bot::settings::CustomRotationRule> = slot
            .iter()
            .map(|rule| playerbot::bot::settings::CustomRotationRule {
                spell_id: rule.spell_id,
                name: rule.name.clone(),
                cond: rule.cond,
            })
            .collect();
        if slot.is_empty() {
            self.custom_rotations.remove(&guid);
        }
        if let Some(state) = self.bots.get_mut(&guid) {
            state.settings.custom_rotation = mapped;
        }
    }

    fn custom_rotation(&self, guid: u64) -> Vec<world_core::bot_host::CustomRotationEntry> {
        self.custom_rotations
            .get(&guid)
            .cloned()
            .unwrap_or_default()
    }

    fn run_factory(
        &mut self,
        map: &mut dyn MapAccess,
        guid: u64,
        incremental: bool,
        target_level: Option<u32>,
    ) {
        let Some(state) = self.bots.get_mut(&guid) else {
            return;
        };
        let state = state.as_mut();
        // Bind the live map for this one synchronous factory run, then clear it (see tick_bots).
        state.interface.bind(map);
        // `RandomizeFirst` supplies a freshly-rolled level (`Some`) so the factory levels the bot up;
        // an in-place upgrade (`None`) rebuilds at the bot's current level. upstream: the
        // caller-supplied level on the `PlayerbotFactory(bot, level)` ctor.
        let bot_level = target_level.unwrap_or_else(|| u32::from(state.interface.unit_level(guid)));
        let mut tx = FactoryTransaction::new(&mut state.interface);
        factory::randomize(&mut tx, bot_level, incremental, false, 0);
        tx.commit();
        state.interface.unbind();
        // The bot has been seen on this map (the re-roll bound it here); randomize scheduling itself
        // lives in the manager's `randomize` ledger row, not in this set.
        self.seen_on_map.insert(guid);
    }

    fn run_refresh(&mut self, map: &mut dyn MapAccess, guid: u64) {
        let Some(state) = self.bots.get_mut(&guid) else {
            return;
        };
        let state = state.as_mut();
        state.interface.bind(map);
        let mut tx = FactoryTransaction::new(&mut state.interface);
        factory::refresh(&mut tx);
        tx.commit();
        state.interface.unbind();
    }

    fn run_factory_op(&mut self, map: &mut dyn MapAccess, guid: u64, op: FactoryOp) {
        use factory::ConsumableKind;
        let Some(state) = self.bots.get_mut(&guid) else {
            return;
        };
        let state = state.as_mut();
        // Bind the live map for this one synchronous factory run, then clear it (see `tick_bots`).
        state.interface.bind(map);
        let level = u32::from(state.interface.unit_level(guid));
        let mut tx = FactoryTransaction::new(&mut state.interface);
        // Each arm is the Rust analogue of one `PlayerbotHolder::ProcessBotCommand` factory arm.
        match op {
            FactoryOp::EquipGear { quality } => factory::equip_gear(&mut tx, quality),
            FactoryOp::EquipPartial => factory::equip_gear_partial(&mut tx),
            FactoryOp::UpgradeGear { sync } => factory::upgrade_gear(&mut tx, sync),
            FactoryOp::Train => factory::learn_class_spells(&mut tx),
            FactoryOp::Food => factory::init_consumables(&mut tx, ConsumableKind::Food),
            FactoryOp::Potions => factory::init_consumables(&mut tx, ConsumableKind::Potions),
            FactoryOp::Consumes => {
                factory::init_consumables(&mut tx, ConsumableKind::AdditionalConsumables);
            }
            FactoryOp::Reagents => factory::init_consumables(&mut tx, ConsumableKind::Reagents),
            FactoryOp::Prepare => factory::refresh(&mut tx),
            FactoryOp::Init { quality, sync } => {
                factory::randomize(&mut tx, level, false, sync, quality);
            }
            FactoryOp::Enchants => factory::enchant_equipment(&mut tx),
            FactoryOp::Ammo => factory::add_ammo(&mut tx),
            FactoryOp::Pet => {
                factory::init_pet(&mut tx);
                factory::init_pet_spells(&mut tx);
            }
            FactoryOp::LevelUp => factory::randomize(&mut tx, level, true, false, 0),
        }
        tx.commit();
        state.interface.unbind();
        // A re-roll/upgrade just rewrote the bot's gear or consumables; its provisional class/spec may
        // need re-derivation on the next tick, but that already runs on the `SPEC_RESYNC_MS` throttle.
    }

    fn unheard_say(&mut self, _map: &mut dyn MapAccess, speaker: u64, chat_type: u32, text: &str) {
        use playerbot::commands::{BotCommand, ChatOrigin, parser};
        // Only the get-a-group phrases matter when nobody heard: the broker asks for logins.
        if let Some(command @ (BotCommand::NeedRole { .. } | BotCommand::Lfg(_))) =
            parser::parse(text.trim())
        {
            self.broker
                .unheard(speaker, text, ChatOrigin::new(chat_type, 0), command);
        }
    }

    fn answer_group_need(
        &mut self,
        map: &mut dyn MapAccess,
        bot: u64,
        need: world_core::bot_host::AnsweredNeed,
    ) {
        use playerbot::commands::{BotCommand, ChatOrigin, PendingCommand, SecurityLevel};
        if need.via_queue {
            // Logged in to fill a meeting-stone queue: it queues for the dungeon at once (the core
            // queue then groups it with the human), and meets the group at the stone after.
            if let Some(state) = self.bots.get_mut(&bot)
                && map.bot_lfg_join(bot, need.area_id)
            {
                state.blackboard.group_finder.queued = Some((need.area_id, map.now_ms()));
            }
            return;
        }
        let Some(state) = self.bots.get(&bot) else {
            return;
        };
        // The bot answers as if the human had whispered `need <role> [for <dungeon>]` to it.
        let dungeon = (need.area_id != 0)
            .then(|| {
                playerbot::lfg::stone_for(&crate::meeting_stones::all(), need.area_id)
                    .map(|stone| stone.name.clone())
            })
            .flatten();
        let pc = PendingCommand::external(
            need.human,
            SecurityLevel::Invite,
            ChatOrigin::new(CHAT_MSG_WHISPER, 0),
            BotCommand::NeedRole {
                role: need.role,
                dungeon,
            },
        );
        state.pending_commands.lock().push_back(pc);
    }

    fn ready_check_answer(&mut self, leader: u64, member: u64, ready: bool) {
        if self.bots.contains_key(&leader) {
            self.coordinator.note_ready_answer(leader, member, ready);
        }
    }

    fn guild_invite_prompt(
        &mut self,
        map: &mut dyn MapAccess,
        bot: u64,
        chat: BotChat<'_>,
    ) -> Option<bool> {
        use playerbot::commands::SecurityLevel;
        if !self.bots.contains_key(&bot) {
            return None;
        }
        // upstream `GuildAcceptAction`: a bot already in a guild says so and declines (the registry
        // refuses such an invite before it is sent, so this is only a race).
        if map.bot_guild(bot).is_some() {
            return Some(false);
        }
        // The inviter needs invite-level trust, with the bot's group left out of it: upstream
        // passes `ignoreGroup = true`, so a bot in someone else's group (the only arms that give
        // `Guild`) still joins. Its master always may.
        let is_master = self
            .bots
            .get(&bot)
            .is_some_and(|s| s.master_guid == Some(chat.sender));
        let trust = group_broker::trust_for(map, bot, &chat);
        if is_master || trust.level >= SecurityLevel::Guild {
            return Some(true);
        }
        // upstream: `CheckLevelFor(PLAYERBOT_SECURITY_INVITE, false, inviter, true)` tells the
        // inviter why, then `TellError("Sorry, I don't want to join your guild :(")`. Never to a
        // bot.
        let sender_is_bot = self.bots.contains_key(&chat.sender)
            || chat.sender_facts.is_some_and(|facts| facts.is_bot);
        if group_broker::refusal_is_spoken(&chat, sender_is_bot) {
            if let Some(line) = trust.refusal.as_deref() {
                map.bot_whisper(bot, chat.sender, line);
            }
            map.bot_whisper(
                bot,
                chat.sender,
                "Sorry, I don't want to join your guild :(",
            );
        }
        Some(false)
    }

    fn ready_check_prompt(&mut self, bot: u64, requester: u64) {
        if let Some(state) = self.bots.get(&bot) {
            state
                .events
                .lock()
                .push_back(BotEvent::ReadyCheckRequested { requester });
        }
    }

    fn deliver_chat(&mut self, map: &mut dyn MapAccess, bot: u64, chat: BotChat<'_>) {
        use playerbot::commands::{
            BotCommand, ChatOrigin, SecurityLevel, parser, preprocess, security,
        };
        if !self.bots.contains_key(&bot) {
            return;
        }
        // A bot must never conversationally answer another bot: one canned greeting heard by a named
        // bot answers with another, heard in turn — the "Hello there!" cascade that made a field of
        // bots spam each other. `self.bots` holds every bot on this map, so a sender in it is a bot.
        let sender_is_bot = self.bots.contains_key(&chat.sender)
            || chat.sender_facts.is_some_and(|facts| facts.is_bot);
        // Trust: the ported `PlayerbotSecurity::LevelFor` over what the map (or, for a whisper from
        // elsewhere, the registry) knows of the sender. The bot's master is its group leader, so
        // the group arm covers them.
        let mut trust = group_broker::trust_for(map, bot, &chat);
        if self
            .bots
            .get(&bot)
            .is_some_and(|s| s.master_guid == Some(chat.sender))
        {
            trust = group_broker::Trust {
                level: SecurityLevel::AllowAll,
                refusal: None,
            };
        }
        let origin = ChatOrigin::new(chat.chat_type, chat.lang);
        let text = chat.text.trim_start_matches("BOT\t");
        // Anything but the open verbs needs full trust; a refused player is told why — on a
        // whisper, never twice within the repeat delay. upstream: `PlayerbotAI::HandleCommand`'s
        // `!IsAllowedCommand(filtered) && !CheckLevelFor(PLAYERBOT_SECURITY_ALLOW_ALL, …)`.
        if trust.level < SecurityLevel::AllowAll && !security::is_unsecured_command(text) {
            if group_broker::refusal_is_spoken(&chat, sender_is_bot)
                && let Some(line) = trust.refusal.as_deref()
            {
                let repeat_ms = u64::from(playerbot::config::get().repeat_delay);
                let now = map.now_ms();
                if self
                    .refusals
                    .entry(bot)
                    .or_default()
                    .may_tell(chat.sender, line, now, repeat_ms)
                {
                    map.bot_whisper(bot, chat.sender, line);
                }
            }
            return;
        }
        // The bot-led run's words (design §16 D27) are the group's, not one bot's: the map's dungeon
        // coordinator takes `lead` / `stop leading` / `wait` / `go`, and a plain yes / no while its
        // bot tank's "Want me to lead?" is out. A bare `stop` also holds the run, and still stops
        // the bot that heard it.
        if !sender_is_bot {
            let parsed = parser::parse(text.trim());
            let word = match parsed {
                Some(BotCommand::Lead(word)) => Some(word),
                Some(BotCommand::Stop) => {
                    self.coordinator.hear_lead_word(
                        bot,
                        chat.sender,
                        playerbot::commands::LeadCommand::Wait,
                    );
                    None
                }
                _ if self.coordinator.lead_offer_pending(bot, chat.sender) => {
                    parser::parse_lead_answer(text)
                }
                _ => None,
            };
            if let Some(word) = word
                && self.coordinator.hear_lead_word(bot, chat.sender, word)
            {
                return;
            }
        }
        // `lfg` said aloud and `need <role>` go to the broker, which picks one bot per open role.
        match parser::parse(text.trim()) {
            Some(command @ BotCommand::NeedRole { .. }) => {
                self.broker
                    .hear(bot, chat.sender, text, origin, command, trust);
                return;
            }
            // A said `join` too: every hearer joining would overfill the party, so the broker
            // hands it to one bot per open role like a said `lfg`.
            Some(command @ (BotCommand::Lfg(_) | BotCommand::Join))
                if chat.chat_type != CHAT_MSG_WHISPER =>
            {
                self.broker
                    .hear(bot, chat.sender, text, origin, command, trust);
                return;
            }
            _ => {}
        }
        let Some(state) = self.bots.get_mut(&bot) else {
            return;
        };
        let state = state.as_mut();
        let security = (trust.level, trust.refusal.as_deref());
        // Route through the addon-protocol preprocessor: it strips Mangosbot's `BOT\t` whisper
        // wrapper, decodes `PB:v1:` command batches (`@selectors` + colon args → space args), and
        // enqueues each command for the next tick's `process_commands`. Plain typed text falls
        // through to the direct parser. upstream: `PlayerbotAI::HandleCommand` (BOT-prefix strip +
        // command split). Without this a raw `BOT\tPB:v1:attack` parses to `Unknown` and no-ops.
        let before = state.pending_commands.lock().len();
        preprocess::preprocess_and_enqueue(state, chat.sender, security, origin, chat.text);
        let enqueued = state.pending_commands.lock().len() != before;
        // Nothing parsed into a command — a conversational line. A free bot answers a HUMAN whisper,
        // or a say/yell that names it, with a canned reply (upstream `ChatReplyAction`); a bot
        // speaker and addon noise are dropped silently.
        if !enqueued && !sender_is_bot {
            try_chat_reply(map, bot, &chat);
        }
    }

    #[cfg(feature = "inspect")]
    fn bot_count(&self) -> usize {
        self.bots.len()
    }

    #[cfg(feature = "bot-debug")]
    fn list_bots(&self) -> Vec<world_core::inspect::BotSummary> {
        // Cheap directory rows from each owned `BotState`'s per-tick inspection cache; the map
        // identity comes from this host. No live map needed — safe between ticks.
        self.bots
            .values()
            .map(|state| playerbot::bot::inspect::summary(state, self.map_id, self.instance_id))
            .collect()
    }

    #[cfg(feature = "bot-debug")]
    fn snapshot_bot(
        &self,
        guid: u64,
        sections: world_core::inspect::BotSections,
    ) -> Option<world_core::inspect::BotBrainSnapshot> {
        // Project the owned bot's brain into the neutral DTO. Map-free: the snapshot reads the
        // tick-captured vitals cache plus the bot-owned cognitive layers (BDI/GOAP/blackboard/…).
        self.bots
            .get(&guid)
            .map(|state| playerbot::bot::inspect::snapshot(state, sections))
    }

    #[cfg(feature = "bot-debug")]
    fn set_trace_enabled(&mut self, guid: u64, on: bool) {
        // Flip per-bot BT-trace capture for the next tick (the repurposed disk-monitor machinery).
        if let Some(state) = self.bots.get_mut(&guid) {
            state.trace_enabled = on;
        }
    }
}

/// Builds a per-map [`MapBotHost`]. Injected once into `world::spawn`; each map task calls
/// [`create`](BotHostFactory::create) for its own thread-local host. Carries the server's shutdown
/// flag so every host it builds observes shutdown.
#[derive(Debug, Default)]
pub struct HostFactory {
    shutdown: Arc<AtomicBool>,
}

impl HostFactory {
    /// A factory that builds an empty `MapBotHost` per map, each sharing `shutdown`.
    #[must_use]
    pub fn new(shutdown: Arc<AtomicBool>) -> Self {
        Self { shutdown }
    }
}

impl BotHostFactory for HostFactory {
    fn create(&self, map_id: u32, instance_id: u32) -> Box<dyn BotHost> {
        Box::new(MapBotHost::new(
            map_id,
            instance_id,
            Arc::clone(&self.shutdown),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{
        ARRIVAL_ROSTER_GRACE_MS, BOT_PASS_TARGET_MS, COHORT_SCALE_MIN_PCT, DECIDE_MAX_WORKERS,
        LIVE_AOI_YARDS_SQ, MapBotHost, classify_live, coarse_slice, decide_worker_count,
        min_dist_sq_to_any, next_cohort_scale, roster_still_pending, scaled_cap,
    };
    use world_core::bot_host::BotHost;

    /// A pass that overran the target shrinks the next cohort, a run of them bottoms out at the floor
    /// rather than starving the far world, and quick passes grow it back to the full caps.
    #[test]
    fn the_cohort_shrinks_after_a_long_pass_and_recovers_after_quick_ones() {
        let long = BOT_PASS_TARGET_MS + 1;
        assert_eq!(next_cohort_scale(100, long), 75);
        let mut scale = 100;
        for _ in 0..20 {
            scale = next_cohort_scale(scale, long);
        }
        assert_eq!(
            scale, COHORT_SCALE_MIN_PCT,
            "a saturated map holds at the floor"
        );
        assert_eq!(
            next_cohort_scale(40, BOT_PASS_TARGET_MS),
            40,
            "a pass inside the target but over half of it holds the scale"
        );
        for _ in 0..40 {
            scale = next_cohort_scale(scale, 0);
        }
        assert_eq!(scale, 100, "quick passes restore the full caps, never more");
        assert_eq!(scaled_cap(64, 20), 12);
        assert_eq!(
            scaled_cap(3, 20),
            1,
            "a scaled tier still ticks at least one bot"
        );
    }

    /// Test mirror of `reclassify`'s AOI membership test: is the bot within the Live radius of the
    /// nearest human? Exercises the exact production predicate (`min_dist_sq_to_any` + the squared
    /// threshold) rather than a test-only helper.
    fn within_aoi(bot: (f32, f32, f32), humans: &[(f32, f32, f32)]) -> bool {
        min_dist_sq_to_any(bot, humans).is_some_and(|d2| d2 <= LIVE_AOI_YARDS_SQ)
    }

    fn hot(guids: &[u64]) -> HashSet<u64> {
        guids.iter().copied().collect()
    }

    #[test]
    fn live_classification_tracks_combat_master_and_instance() {
        assert!(classify_live(true, false, false), "in combat is Live");
        assert!(classify_live(false, true, false), "human-mastered is Live");
        assert!(
            classify_live(false, false, true),
            "inside an instance is Live"
        );
        assert!(
            !classify_live(false, false, false),
            "solo, idle, overworld is Coarse"
        );
    }

    #[test]
    fn coarse_slice_walks_a_few_bots_in_round_robin() {
        // Resume just after the cursor and take at most `max`, wrapping.
        assert_eq!(coarse_slice(&[1, 2, 3, 4, 5], 2, 2), vec![3, 4]);
        assert_eq!(coarse_slice(&[1, 2, 3, 4, 5], 4, 3), vec![5, 1, 2]);
    }

    #[test]
    fn coarse_slice_is_empty_for_degenerate_inputs() {
        assert!(coarse_slice(&[], 0, 4).is_empty());
        assert!(coarse_slice(&[1, 2, 3], 0, 0).is_empty());
    }

    #[test]
    fn coarse_slice_never_exceeds_the_pool_size() {
        // Asking for more than exist yields each bot once, no repeats.
        let slice = coarse_slice(&[1, 2, 3], 3, 10);
        assert_eq!(slice, vec![1, 2, 3]);
    }

    #[test]
    fn coarse_slice_resumes_after_a_departed_cursor() {
        // Cursor bot 2 logged out; resume at its insertion point (guid 3).
        assert_eq!(coarse_slice(&[1, 3, 5], 2, 2), vec![3, 5]);
    }

    #[test]
    fn no_humans_never_wakes_a_bot() {
        assert!(!within_aoi((0.0, 0.0, 0.0), &[]));
    }

    #[test]
    fn a_human_inside_the_radius_wakes_the_bot() {
        // ~70 yards away in the plane, well inside 120.
        assert!(within_aoi((0.0, 0.0, 0.0), &[(50.0, 50.0, 0.0)]));
    }

    #[test]
    fn a_human_outside_the_radius_does_not_wake_the_bot() {
        // 200 yards away, outside 120.
        assert!(!within_aoi((0.0, 0.0, 0.0), &[(200.0, 0.0, 0.0)]));
    }

    #[test]
    fn nearest_of_several_humans_decides() {
        let humans = [(300.0, 0.0, 0.0), (0.0, 100.0, 0.0), (500.0, 500.0, 0.0)];
        assert!(within_aoi((0.0, 0.0, 0.0), &humans)); // the (0,100) one is inside 120
    }

    #[test]
    fn a_human_far_below_does_not_wake_a_bot_overhead() {
        // Same x/y, but 130 yards down a shaft — out of the 3D sphere.
        assert!(!within_aoi((0.0, 0.0, 0.0), &[(0.0, 0.0, -130.0)]));
    }

    #[test]
    fn cap_nearest_keeps_only_the_closest_bots() {
        // Five AOI candidates at increasing distance; keep the 3 nearest regardless of input order.
        let mut aoi = vec![(90.0, 5), (10.0, 1), (50.0, 3), (30.0, 2), (70.0, 4)];
        super::cap_nearest(&mut aoi, 3);
        let kept: HashSet<u64> = aoi.iter().map(|&(_, g)| g).collect();
        assert_eq!(
            kept,
            hot(&[1, 2, 3]),
            "the three closest guids survive the cap"
        );
    }

    #[test]
    fn cap_nearest_is_a_noop_below_the_cap() {
        // Fewer candidates than the cap: every bot stays Live, none dropped.
        let mut aoi = vec![(10.0, 1), (20.0, 2)];
        super::cap_nearest(&mut aoi, 100);
        assert_eq!(aoi.len(), 2);
    }

    #[test]
    fn a_full_round_robin_covers_every_bot_once_from_the_cursor() {
        // The reactive / rotation tiers order their pool with `coarse_slice(pool, cursor, pool.len())`
        // — a full round-robin resuming just after the cursor. Every bot appears exactly once.
        let seq = coarse_slice(&[1, 2, 3, 4, 5], 2, 5);
        assert_eq!(seq, vec![3, 4, 5, 1, 2]);
        let unique: HashSet<u64> = seq.iter().copied().collect();
        assert_eq!(unique.len(), seq.len());
    }

    /// A far teleport hands the bot's AI from the map it left to the map it enters: the player's
    /// configuration survives (mode, strategies, formation, spec pin, guard post, master) and the
    /// transient state pointing into the old map (focus target, command intention) is dropped.
    /// upstream: `HandleTeleportAck` keeps the `PlayerbotAI` and calls `Reset()`.
    #[test]
    fn the_bot_ai_survives_a_map_handoff() {
        use playerbot::bot::settings::{
            BehaviorMode, BotStateKind, FollowFormation, StrategyFlags,
        };
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;
        const GUID: u64 = 42;
        let shutdown = Arc::new(AtomicBool::new(false));
        let mut from = MapBotHost::new(0, 0, Arc::clone(&shutdown));
        let mut to = MapBotHost::new(36, 7, shutdown);
        from.bot_entered(GUID, None);
        {
            let bot = from.bots.get_mut(&GUID).expect("entered");
            bot.settings.mode = BehaviorMode::Stay;
            bot.settings.follow_formation = FollowFormation::Line;
            bot.settings.guard_position = Some((1.0, 2.0, 3.0));
            bot.settings
                .strategies
                .get_mut(BotStateKind::Combat)
                .insert(StrategyFlags::THREAT);
            bot.settings.focus_target = Some(0xBEEF);
            bot.spec_pinned = true;
            bot.set_master(Some(999));
        }

        let carried = from.bot_left(GUID);
        assert!(!from.bots.contains_key(&GUID));
        to.bot_entered(GUID, carried);

        let bot = to.bots.get(&GUID).expect("re-adopted");
        assert_eq!(bot.settings.mode, BehaviorMode::Stay);
        assert_eq!(bot.settings.follow_formation, FollowFormation::Line);
        assert_eq!(bot.settings.guard_position, Some((1.0, 2.0, 3.0)));
        assert!(
            bot.settings
                .strategies
                .has(BotStateKind::Combat, StrategyFlags::THREAT)
        );
        assert!(bot.spec_pinned);
        assert_eq!(bot.master_guid, Some(999));
        assert_eq!(bot.settings.focus_target, None, "old-map target dropped");
        assert!(
            to.awaiting_roster.contains_key(&GUID),
            "a mastered arrival waits for the roster"
        );
    }

    /// A fresh login (nothing carried) still builds a new AI.
    #[test]
    fn a_fresh_login_builds_a_new_ai() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;
        let mut host = MapBotHost::new(0, 0, Arc::new(AtomicBool::new(false)));
        host.bot_entered(7, None);
        assert!(host.bots.contains_key(&7));
        assert!(!host.awaiting_roster.contains_key(&7));
    }

    /// The arrival grace: armed on the first check, ended by any visible group context, and
    /// released after `ARRIVAL_ROSTER_GRACE_MS` for a bot that really did lose its group.
    #[test]
    fn the_arrival_roster_grace_waits_then_releases() {
        let mut deadline = None;
        assert!(roster_still_pending(&mut deadline, 1_000, false));
        assert!(roster_still_pending(
            &mut deadline,
            1_000 + ARRIVAL_ROSTER_GRACE_MS - 1,
            false
        ));
        assert!(
            !roster_still_pending(&mut deadline, 1_200, true),
            "roster landed"
        );
        assert!(!roster_still_pending(
            &mut deadline,
            1_000 + ARRIVAL_ROSTER_GRACE_MS,
            false
        ));
    }

    #[test]
    fn decide_workers_are_capped_by_ceiling_parallelism_and_cohort() {
        // A wide machine is clamped to the ceiling…
        assert_eq!(decide_worker_count(16, 100), DECIDE_MAX_WORKERS);
        // …a narrow machine to its cores…
        assert_eq!(decide_worker_count(2, 100), 2);
        // …and a tiny cohort never gets more workers than bots.
        assert_eq!(decide_worker_count(16, 3), 3);
        assert_eq!(decide_worker_count(16, 0), 0);
    }
}
