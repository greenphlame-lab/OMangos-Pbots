//! Server-side playerbot population manager (Phase G4).
//!
//! Replaces the Phase-B one-static-bot bring-up with the ported
//! `RandomPlayerbotMgr`: a population loop that keeps a configured number of
//! random bots logged in, re-rolls / refreshes / teleports them over time, and
//! (when auto-create is on) mints the random-bot accounts, characters, and
//! guilds the pool draws from.
//!
//! Everything runs on a **dedicated OS thread**, not a Tokio task: the native
//! worlds bridge their synchronous trait calls to the async pool / world handle
//! via `Handle::block_on`, which panics on a Tokio worker (see
//! `docs/porting/PLAYERBOTS-phase-b.md`). The thread owns:
//!
//! * [`NativeRandomMgrWorld`] — installed via [`random_mgr::host::install`], the
//!   manager loop's view of the world (roster, event KV, per-bot dispatch).
//! * [`NativeRandomFactoryWorld`] — installed via [`random::host::install`], the
//!   account/character/guild factory.
//! * A [`LoginWorkerHandle`] (its own thread) that logs bots in/out to track the
//!   `bot_count` target, driven each tick from here.
//! * The [`update_loop::tick`] population pass.
//!
//! The whole manager is gated on `[playerbots].enabled` in the server TOML — off
//! by default, so the thread installs the config, sees the kill switch, and
//! exits, leaving the server bot-free. The grouped `[playerbots.*]` TOML tables
//! ([`playerbot::config::BotConfigToml`]) are lowered into the flat runtime
//! [`playerbot::config::BotConfig`] the AI reads via
//! [`playerbot::config::BotConfigToml::into_flat`].
//!
//! The manager also owns the receiving end of the `.bot` control plane: each
//! population tick it drains a [`BotControlRequest`] channel (the [`BotControl`]
//! seam the binary installs into `world::spawn`), resolving each request's bot
//! name to a guid against the characters DB and driving the login worker /
//! factory, then reporting the outcome back to the commanding GM by system
//! message. The control plane is asynchronous: the GM command only enqueues a
//! request, and the reply lands a tick later.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use shared::ObjectGuid;
use world_core::bot_host::{BotControl, BotControlRequest, BotDispatchOp};

use playerbot::config::{self, BotConfigToml};
use playerbot::login::{BotView, HumanView, LoginWorkerHandle, WorldSnapshot};
use playerbot::random;
use playerbot::random_mgr::{
    self, ah_mirror::MarketSnapshot, state::RandomMgrState, update_loop, update_loop::TickConfig,
};
use playerbot_host::{
    HostLoginWorld, ManagerConfig, NativeRandomFactoryWorld, NativeRandomMgrWorld,
};
use playerbot_world::{LoginWorld, RandomFactoryWorld, RandomMgrWorld};
use sqlx::PgPool;
use world_core::WorldHandle;
use world_core::config::ServerConfig;

use dbc::Dbc;

/// Lower bound on the population tick interval, so a misconfigured `0` can't spin the thread.
const MIN_TICK_INTERVAL: Duration = Duration::from_millis(500);

/// `BotAlwaysOnline::ACTIVE` — the character is pinned online as a bot (`.bot always`).
const ALWAYS_ACTIVE: u32 = 1;
/// `BotAlwaysOnline::DISABLED_BY_COMMAND` — `.bot always` was switched off by an operator (kept as a
/// distinct value from "never set" so the population loop can tell the two apart). upstream: the
/// `BotAlwaysOnline` enum in `PlayerbotAIConfig.h`.
const ALWAYS_DISABLED_BY_COMMAND: u32 = 2;

/// Handle to the spawned playerbot manager thread, used to stop it cleanly at shutdown.
///
/// The manager thread (and the login worker it owns) drive async DB / world calls via
/// `Handle::block_on` against the server runtime. If the runtime is torn down while they are still
/// running, those calls panic (`A Tokio 1.x context was found, but it is being shutdown`). [`stop`]
/// signals the loop to break and joins the thread *before* `main` returns, so every in-flight
/// `block_on` finishes against a live runtime.
///
/// [`stop`]: ManagerHandle::stop
#[must_use]
pub struct ManagerHandle {
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// How long the shutdown waits for the manager thread to finish its in-flight `block_on` and exit.
/// A manager blocked on a world reply that never comes (a wedged map task) would otherwise hold the
/// whole shutdown — no map drain, no final save — until someone kills the process (live R13: the
/// world logged "shutdown signal received" and nothing after it for three minutes).
const MANAGER_STOP_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

impl ManagerHandle {
    /// Signal the manager to stop and wait for it (and, via its `Drop`, the login worker) to finish,
    /// for at most [`MANAGER_STOP_BUDGET`]. Must be called before the Tokio runtime is dropped.
    /// Idempotent: a second call is a no-op.
    pub fn stop(&mut self) {
        self.stop_within(MANAGER_STOP_BUDGET);
    }

    /// [`Self::stop`] with an explicit `budget`: past it the shutdown goes on without the manager
    /// (its thread is left to end with the process) and says so, rather than wait forever.
    fn stop_within(&mut self, budget: std::time::Duration) {
        self.shutdown.store(true, Ordering::Relaxed);
        let Some(thread) = self.thread.take() else {
            return;
        };
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let joiner = std::thread::Builder::new()
            .name("playerbot-manager-join".into())
            .spawn(move || {
                let _ = done_tx.send(thread.join());
            });
        if let Err(err) = joiner {
            tracing::error!(?err, "could not spawn the playerbot manager joiner");
            return;
        }
        match done_rx.recv_timeout(budget) {
            Ok(Ok(())) => {}
            Ok(Err(err)) => tracing::error!(?err, "joining the playerbot manager thread"),
            Err(_) => tracing::warn!(
                budget_s = budget.as_secs(),
                "the playerbot manager did not stop within the shutdown budget (blocked on a world \
                 reply); shutting down without it"
            ),
        }
    }
}

/// The world-side end of the `.bot` control plane: a [`BotControl`] that forwards each request onto
/// the manager thread's channel. Installed into `world::spawn` so the GM command dispatcher can
/// submit `.bot` requests without a dependency on the bot crates.
struct ChannelBotControl {
    tx: Sender<BotControlRequest>,
}

impl BotControl for ChannelBotControl {
    fn submit(&self, req: BotControlRequest) {
        // Fire-and-forget: a closed channel means the manager thread has exited, in which case the
        // only consequence is a dropped request (no async reply), which is acceptable.
        let _ = self.tx.send(req);
    }
}

/// Build the `.bot` control plane: the [`BotControl`] seam to install into `world::spawn`, and the
/// [`Receiver`] to hand to [`spawn_manager`]. The two ends are connected by an `mpsc` channel.
#[must_use]
pub fn control_channel() -> (Arc<dyn BotControl>, Receiver<BotControlRequest>) {
    let (tx, rx) = std::sync::mpsc::channel::<BotControlRequest>();
    (Arc::new(ChannelBotControl { tx }), rx)
}

/// Spawn the playerbot manager thread. Returns a [`ManagerHandle`] for a clean shutdown; the manager
/// runs for the process lifetime until [`ManagerHandle::stop`] is called (or exits at once if
/// playerbots are disabled).
pub fn spawn_manager(
    world: WorldHandle,
    pool: PgPool,
    dbc: Arc<Dbc>,
    config: Arc<ServerConfig>,
    bot_config: BotConfigToml,
    shutdown: Arc<AtomicBool>,
    control_rx: Receiver<BotControlRequest>,
) -> ManagerHandle {
    // Captured inside the Tokio runtime so the manager thread can drive async DB / world calls via
    // `block_on` off the runtime's worker threads. `shutdown` is shared with the in-map bot hosts
    // (via `HostFactory`) so both stop driving `block_on` work the moment shutdown is signalled.
    let rt = tokio::runtime::Handle::current();
    let spawned = std::thread::Builder::new()
        .name("playerbot-manager".into())
        .spawn({
            let shutdown = Arc::clone(&shutdown);
            move || {
                run_manager(
                    &world,
                    pool,
                    dbc,
                    config,
                    bot_config,
                    &rt,
                    &shutdown,
                    &control_rx,
                );
            }
        });
    match spawned {
        Ok(thread) => ManagerHandle {
            shutdown,
            thread: Some(thread),
        },
        Err(err) => {
            tracing::error!(?err, "could not spawn the playerbot manager thread");
            ManagerHandle {
                shutdown,
                thread: None,
            }
        }
    }
}

/// Load the playerbot config, and — if playerbots are enabled — install the native worlds, start the
/// login worker, run the optional boot-time auto-population, then drive the population tick loop.
#[expect(clippy::too_many_arguments, clippy::too_many_lines)]
fn run_manager(
    world: &WorldHandle,
    pool: PgPool,
    dbc: Arc<Dbc>,
    config: Arc<ServerConfig>,
    bot_config: BotConfigToml,
    rt: &tokio::runtime::Handle,
    shutdown: &Arc<AtomicBool>,
    control_rx: &Receiver<BotControlRequest>,
) {
    config::install(bot_config.into_flat());
    if !config::get().enabled {
        tracing::info!("playerbots disabled ([playerbots].enabled = false); manager not started");
        return;
    }

    // The manager's view of the world: roster, event KV, per-bot dispatch + globals + the
    // random-teleport config (level window + map list). `shutdown` is shared with the manager loop
    // (below) and threaded into the world so long DB/world calls can bail out at shutdown.
    let mgr_config = {
        let cfg = config::get();
        ManagerConfig {
            max_player_level: u32::from(config.server.max_player_level),
            start_player_level: u32::from(config.server.start_player_level),
            randombot_starting_level: cfg.randombot_starting_level,
            random_bot_min_level: cfg.random_bot_min_level,
            random_bot_max_level: cfg.random_bot_max_level,
            random_bot_max_level_chance: cfg.random_bot_max_level_chance,
            tele_level: cfg.random_bot_tele_level,
            tele_maps: cfg.random_bot_maps.clone(),
        }
    };
    let native_mgr_world = Arc::new(NativeRandomMgrWorld::new(
        pool.clone(),
        world.clone(),
        rt.clone(),
        &mgr_config,
        Arc::clone(shutdown),
    ));
    // The population model's wild spots are teleport-cache rows: build the cache (once, if the
    // table is empty) before the first human logs in, not lazily on the first random teleport.
    native_mgr_world.ensure_teleport_cache();
    let mgr_world: Arc<dyn RandomMgrWorld> = native_mgr_world;
    random_mgr::host::install(Arc::clone(&mgr_world));

    // The account/character/guild factory.
    let factory_world: Arc<dyn RandomFactoryWorld> = Arc::new(NativeRandomFactoryWorld::new(
        pool.clone(),
        dbc,
        world.clone(),
        rt.clone(),
        config.server.start_player_level,
        config.server.start_player_money,
    ));
    random::host::install(factory_world);

    // Auto-population: mint the random-bot accounts/characters (and their guilds) the pool draws
    // from. No-op when `RandomBotAutoCreate` is off (the pool is then whatever exists already).
    if config::get().random_bot_auto_create {
        tracing::info!("playerbots: running boot-time auto-population");
        random::host::create_bots();
        random::host::create_guilds();
    }

    // A pool clone for the `.bot` control plane's name→guid resolution, kept before `pool` is moved
    // into the login world below.
    let control_pool = pool.clone();
    // The login worker (its own thread) logs bots in/out to track the population target. Keep a
    // `world`/`rt` clone so the loop below can snapshot online real players for the near-player bias.
    let login_world: Arc<dyn LoginWorld> =
        Arc::new(HostLoginWorld::new(world.clone(), pool, config, rt.clone()));
    let login = LoginWorkerHandle::spawn(login_world);

    let mut state = RandomMgrState::new();
    // Post-restart TTL catch-up so cooldowns aren't all "ready" after a downtime.
    update_loop::sync_event_timers(&mut state, mgr_world.as_ref(), now_epoch_s());

    // Low guids of real players we have already re-attached a persisted `.bot self login` self-bot to
    // this session, so we dispatch the attach once per login rather than every tick.
    let mut selfbot_reattached: std::collections::HashSet<u32> = std::collections::HashSet::new();
    // When each (human, dungeon) meeting-stone queue last had bots logged in for it.
    let mut queue_fill = QueueFill::default();
    // The players' always-online characters, kept in the world as bots while nobody plays them.
    let mut always_online = AlwaysOnline::default();

    let interval = Duration::from_millis(u64::from(config::get().random_bot_update_interval))
        .max(MIN_TICK_INTERVAL);
    tracing::info!(?interval, "playerbots: population manager started");
    loop {
        // Stop promptly when the server is shutting down — before driving any more `block_on`s, so we
        // never touch a runtime that is being torn down. Breaking here drops `login` (its `Drop` joins
        // the login worker), then the thread ends and `ManagerHandle::stop` returns.
        if shutdown.load(Ordering::Relaxed) {
            tracing::info!("playerbots: population manager stopping");
            break;
        }
        // Drain any operator `.bot` requests queued since the last tick, handling each in order.
        while let Ok(request) = control_rx.try_recv() {
            handle_control_request(
                request,
                world,
                &control_pool,
                rt,
                &login,
                &mut state,
                mgr_world.as_ref(),
            );
        }
        // Refresh the always-online character list before checking self-bot auto-attach so newly
        // logged-in always-online characters (e.g. Chino, Sayrena, ...) get Auto enabled
        // immediately on their first tick.
        always_online.refresh(&control_pool, rt);
        // Re-attach persisted self-bots (`.bot self login`) AND auto-enable Auto on login for
        // always-online characters: dispatch an idempotent attach once per login session so manual
        // toggle-off stays respected until relog. Drop those no longer online so a relog
        // re-attaches, and record fast handoff so always-online characters logged out while on
        // Auto resume as a bot within seconds instead of waiting 60 s.
        // upstream: the `selfbot`-value check in `RandomPlayerbotMgr::OnPlayerLogin`.
        let online_humans = rt.block_on(world.online_real_player_guids());
        let departed_selfbots: Vec<u32> = selfbot_reattached
            .iter()
            .copied()
            .filter(|g| !online_humans.contains(g))
            .collect();
        for low in departed_selfbots {
            always_online.note_selfbot_logout(low);
            selfbot_reattached.remove(&low);
        }
        for &low in &online_humans {
            if selfbot_reattached.contains(&low) {
                continue;
            }
            if always_online.contains(low)
                || state
                    .events
                    .get_value(low, "selfbot", now_epoch_s(), mgr_world.as_ref())
                    == 1
            {
                world.dispatch_bot(low, BotDispatchOp::SetSelfBot { on: true });
                selfbot_reattached.insert(low);
            }
        }
        // Re-read config each tick so a future `/bot reload` is picked up.
        let tick_cfg = TickConfig::from_bot_config(&config::get());
        let report = update_loop::tick(&mut state, mgr_world.as_ref(), &tick_cfg, now_epoch_s());
        // On a `RefreshAh` rebuild, republish the mirror to the in-map bots — they read it lock-free
        // when pricing items to post (the manager runs on this thread, the bots in their map tasks).
        if report.ah_mirror_rebuilt {
            playerbot_host::market::publish(MarketSnapshot::from_mirror(&state.ah_mirror));
        }
        if report.bots_processed > 0 {
            tracing::debug!(
                processed = report.bots_processed,
                randomized = report.bots_randomized,
                target = report.bot_count_target,
                "playerbot manager tick",
            );
        }

        // Drive the login worker — the single owner of every random-bot login and logout — with
        // one snapshot of every online human and bot (positions, side, level, group, whether a bot
        // is a human's groupmate or inside a running battleground) from the registry directory the
        // maps keep fresh. With `[playerbots.population]` on it places bots around the humans
        // (design D19-D22); off, it runs upstream's criteria loop, whose near-player bias
        // (`IsNearPlayer`/`IsInPlayerGroup`/`IsInPlayerGuild`) reads the same humans. `block_on` is
        // sound here on this (non-Tokio) manager thread, same as `perform_login`.
        let rows = rt.block_on(world.population_snapshot());
        queue_fill.run(&login, mgr_world.as_ref(), &rows);
        always_online.run(&login, world, &control_pool, rt);
        let snapshot = population_snapshot(&rows);
        if !login.send_snapshot(snapshot) {
            tracing::error!("playerbot login worker exited; stopping the manager");
            break;
        }
        for output in login.drain_tick_output() {
            login.dispatch_commands(&output);
        }

        // Sleep the tick interval in small slices so a shutdown signal is honoured within ~100 ms
        // rather than after a full interval.
        let mut slept = Duration::ZERO;
        while slept < interval && !shutdown.load(Ordering::Relaxed) {
            let chunk = Duration::from_millis(100).min(interval.saturating_sub(slept));
            std::thread::sleep(chunk);
            slept += chunk;
        }
    }
}

/// How often the manager reads the meeting-stone queue for humans whose queue cannot form a group.
/// upstream: the `CheckLfgQueue` cadence (30 s).
const QUEUE_FILL_INTERVAL_S: u32 = 30;

/// Logs bots in for a meeting-stone queue a human waits in that has too few players to form a
/// group (design D26: the queue fills missing roles with level-appropriate bots; upstream counts on
/// a large enough online random-bot pool). Each such bot queues for the dungeon as soon as it is in
/// the world.
#[derive(Default)]
struct QueueFill {
    last_pass_s: u32,
    /// `(human low guid, area)` → when bots were last asked for that queue.
    asked: std::collections::HashMap<(u32, u32), u32>,
}

impl QueueFill {
    fn run(
        &mut self,
        login: &LoginWorkerHandle,
        mgr_world: &dyn RandomMgrWorld,
        rows: &world_core::world::PopulationSnapshotRows,
    ) {
        let now = now_epoch_s();
        let cfg = config::get();
        if !cfg.random_bot_join_lfg
            || !cfg.get_a_group.spawn_on_demand
            || now.saturating_sub(self.last_pass_s) < QUEUE_FILL_INTERVAL_S
        {
            return;
        }
        self.last_pass_s = now;
        // A queue is asked for again only once its earlier logins had time to arrive and queue.
        let wait = cfg.get_a_group.spawn_ttl_secs;
        self.asked
            .retain(|_, &mut at| now.saturating_sub(at) < wait);
        let stones = playerbot_host::meeting_stones::all();
        for shortfall in playerbot::lfg::queue_shortfalls(&mgr_world.query_lfg_queue()) {
            let key = (shortfall.human, shortfall.area_id);
            if self.asked.contains_key(&key) {
                continue;
            }
            let Some(human) = rows.humans.iter().find(|h| h.guid == shortfall.human) else {
                continue;
            };
            let (min_level, max_level) = playerbot::lfg::stone_for(&stones, shortfall.area_id)
                .map_or((1, u32::from(human.level) + 4), |s| {
                    (
                        s.min_level.max(1),
                        if s.max_level == 0 { 60 } else { s.max_level },
                    )
                });
            for &role in &shortfall.roles {
                let order = playerbot_world::GroupNeedOrder {
                    human: ObjectGuid::from_high_counter(shared::HighGuid::Player, human.guid)
                        .raw(),
                    role,
                    min_level,
                    max_level,
                    alliance: shortfall.team == 0,
                    map_id: human.map_id,
                    x: human.x,
                    y: human.y,
                    z: human.z,
                    area_id: shortfall.area_id,
                    via_queue: true,
                };
                if !login.need(order, u64::from(now)) {
                    return;
                }
            }
            tracing::info!(
                human = shortfall.human,
                area = shortfall.area_id,
                bots = shortfall.roles.len(),
                "get a group: the meeting-stone queue is short; logging bots in to fill it"
            );
            self.asked.insert(key, now);
        }
    }
}

/// How often the always-online keeper refreshes its character list from Postgres.
const ALWAYS_ONLINE_INTERVAL_S: u32 = 30;
/// How long after its owner last played it an always-online character logs back in as a bot. Long
/// enough for the owner's logout save to land before the bot reads the character, and for a quick
/// relog to find the character still free.
const ALWAYS_ONLINE_GRACE_S: u32 = 60;
/// Short handoff grace (seconds) when an always-online character logs out with Auto (`.bot self`)
/// active — just enough for `map.leave` + DB persist flush to complete so the character resumes
/// playing on Auto almost immediately.
const ALWAYS_ONLINE_SELF_BOT_GRACE_S: u32 = 2;

/// Keeps the always-online characters in the world as bots: each character named in
/// `toggle_always_online_chars`, every character of each account in
/// `toggle_always_online_accounts`, and each character switched on with `.bot always` (its
/// `always` value 1). A character switched off with `.bot always` (value 2) is left alone, whatever
/// the config says. Only characters on player accounts: the random-bot pool has its own login
/// manager. Bots are not sessions of the account, so they play beside their owner.
///
/// A character logs in once it has been out of its owner's hands for [`ALWAYS_ONLINE_GRACE_S`] (or
/// [`ALWAYS_ONLINE_SELF_BOT_GRACE_S`] after logging out while on Auto). Its owner logging it in
/// takes it out again (`WorldHandle::hand_character_to_player`), and it comes back once they have
/// gone.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp — the
/// `ToggleAlwaysOnlineChars` / `ToggleAlwaysOnlineAccounts` login of offline player characters
/// (`BotAlwaysOnline`)
#[derive(Default)]
struct AlwaysOnline {
    last_refresh_s: u32,
    last_pass_s: u32,
    /// Cached always-online characters `(guid, account_id)`.
    chars: Vec<(u32, u32)>,
    /// character → when its owner was last seen playing it.
    last_played_s: std::collections::HashMap<u32, u32>,
    /// Always-online characters whose human session just logged out while Auto was active,
    /// eligible for fast re-login after [`ALWAYS_ONLINE_SELF_BOT_GRACE_S`].
    fast_handoff: std::collections::HashSet<u32>,
}

impl AlwaysOnline {
    fn refresh(&mut self, pool: &PgPool, rt: &tokio::runtime::Handle) {
        let now = now_epoch_s();
        if self.last_refresh_s != 0
            && now.saturating_sub(self.last_refresh_s) < ALWAYS_ONLINE_INTERVAL_S
        {
            return;
        }
        self.last_refresh_s = now;
        let cfg = config::get();
        if let Some(chars) = load_always_online_chars(
            pool,
            rt,
            &cfg.toggle_always_online_chars,
            &cfg.toggle_always_online_accounts,
        ) {
            self.chars = chars;
        }
    }

    fn contains(&self, guid: u32) -> bool {
        self.chars.iter().any(|&(g, _)| g == guid)
    }

    fn note_selfbot_logout(&mut self, guid: u32) {
        if self.contains(guid) {
            let now = now_epoch_s();
            self.last_played_s.insert(guid, now);
            self.fast_handoff.insert(guid);
        }
    }

    fn run(
        &mut self,
        login: &LoginWorkerHandle,
        world: &WorldHandle,
        pool: &PgPool,
        rt: &tokio::runtime::Handle,
    ) {
        self.refresh(pool, rt);
        if self.chars.is_empty() {
            return;
        }
        let now = now_epoch_s();
        let has_fast = !self.fast_handoff.is_empty();
        if !has_fast && now.saturating_sub(self.last_pass_s) < ALWAYS_ONLINE_INTERVAL_S {
            return;
        }
        if !has_fast {
            self.last_pass_s = now;
        }
        let humans: std::collections::HashSet<u32> = rt
            .block_on(world.online_real_player_guids())
            .into_iter()
            .collect();
        let bots: std::collections::HashSet<u32> =
            rt.block_on(world.online_bot_guids()).into_iter().collect();
        for &(guid, _) in &self.chars {
            if humans.contains(&guid) {
                self.last_played_s.insert(guid, now);
                self.fast_handoff.remove(&guid);
            }
        }
        let mut to_login = due_logins(&self.chars, &humans, &bots, &self.last_played_s, now);
        // Also admit any fast-handoff always-online character whose human session just logged out
        // on Auto once the short flush grace has elapsed.
        for &(guid, account) in &self.chars {
            if self.fast_handoff.contains(&guid)
                && !humans.contains(&guid)
                && !bots.contains(&guid)
                && self
                    .last_played_s
                    .get(&guid)
                    .is_none_or(|&at| now.saturating_sub(at) >= ALWAYS_ONLINE_SELF_BOT_GRACE_S)
                && !to_login.iter().any(|&(g, _)| g == guid)
            {
                to_login.push((guid, account));
            }
        }
        for (guid, account) in to_login {
            if login.login_character(account, guid) {
                tracing::info!(guid, "an always-online character logged in as a bot");
                self.fast_handoff.remove(&guid);
            } else {
                tracing::warn!(guid, "an always-online character could not log in");
            }
            // Either way, wait out the grace before the next try.
            self.last_played_s.insert(guid, now);
        }
    }
}

/// The always-online characters (`(guid, account)`) to log in now: in the world neither as a bot
/// nor as their owner, and out of the owner's hands for the grace period (or not seen played since
/// the server started).
fn due_logins(
    chars: &[(u32, u32)],
    humans: &std::collections::HashSet<u32>,
    bots: &std::collections::HashSet<u32>,
    last_played_s: &std::collections::HashMap<u32, u32>,
    now: u32,
) -> Vec<(u32, u32)> {
    chars
        .iter()
        .filter(|(guid, _)| {
            !humans.contains(guid)
                && !bots.contains(guid)
                && last_played_s
                    .get(guid)
                    .is_none_or(|&at| now.saturating_sub(at) >= ALWAYS_ONLINE_GRACE_S)
        })
        .copied()
        .collect()
}

/// The always-online characters, as `(guid, account)`. `None` on a database error (already
/// logged).
fn load_always_online_chars(
    pool: &PgPool,
    rt: &tokio::runtime::Handle,
    names: &[String],
    accounts: &[String],
) -> Option<Vec<(u32, u32)>> {
    let names: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let accounts: Vec<String> = accounts.iter().map(|a| a.to_uppercase()).collect();
    let sql = "SELECT c.guid, c.account_id \
               FROM vanilla.character c \
               JOIN realm.account a ON a.id = c.account_id \
               LEFT JOIN vanilla.ai_playerbot_random_bots r \
                   ON r.owner = 0 AND r.bot = c.guid AND r.event = 'always' \
               WHERE a.kind <> 'bot' \
                 AND COALESCE(r.value, 0) <> 2 \
                 AND (r.value = 1 OR lower(c.name) = ANY($1) OR upper(a.username) = ANY($2))";
    let rows = rt.block_on(async {
        sqlx::query_as::<_, (i32, i32)>(sql)
            .bind(&names)
            .bind(&accounts)
            .fetch_all(pool)
            .await
    });
    match rows {
        Ok(rows) => Some(
            rows.into_iter()
                .filter_map(|(guid, account)| {
                    Some((u32::try_from(guid).ok()?, u32::try_from(account).ok()?))
                })
                .collect(),
        ),
        Err(err) => {
            tracing::error!(?err, "reading the always-online characters");
            None
        }
    }
}

/// Lower the registry's population rows into the login manager's [`WorldSnapshot`], stamped with
/// the wall clock (the empty-realm grace and the drift delay count in it).
fn population_snapshot(rows: &world_core::world::PopulationSnapshotRows) -> WorldSnapshot {
    let human = |r: &world_core::world::PopulationPlayerRow| HumanView {
        guid: r.guid,
        map_id: r.map_id,
        instance_id: r.instance_id,
        x: r.x,
        y: r.y,
        z: r.z,
        race: r.race,
        level: u32::from(r.level),
        group_id: r.group_id,
        guild_id: r.guild_id,
    };
    let bot = |r: &world_core::world::PopulationPlayerRow| BotView {
        guid: r.guid,
        map_id: r.map_id,
        instance_id: r.instance_id,
        x: r.x,
        y: r.y,
        z: r.z,
        level: u32::from(r.level),
        grouped_with_human: r.grouped_with_human,
        in_battleground: r.in_battleground,
        // Left town and out of sight (design D24): the bot's brain marked it on its map thread.
        departed: playerbot::town_life::departures::is_departed(r.guid),
    };
    WorldSnapshot {
        humans: rows.humans.iter().map(human).collect(),
        bots: rows.bots.iter().map(bot).collect(),
        now_s: u64::from(now_epoch_s()),
    }
}

/// Wall-clock seconds since the Unix epoch — the manager's event-TTL clock.
fn now_epoch_s() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
}

/// Resolve a bot character name to its low guid, replying to `commander` (and returning `None`) when
/// the lookup errors or finds nothing. Dedups the resolve + early-reply the name-bearing `.bot` arms
/// share.
fn resolve_bot_or_reply(
    world: &WorldHandle,
    pool: &PgPool,
    rt: &tokio::runtime::Handle,
    commander: u64,
    name: &str,
) -> Option<u32> {
    match resolve_bot_by_name(pool, rt, name) {
        Ok(Some(guid)) => Some(guid),
        Ok(None) => {
            reply(world, commander, &format!("No bot character named {name}."));
            None
        }
        Err(()) => {
            reply(world, commander, &format!("Could not look up bot {name}."));
            None
        }
    }
}

/// Handle one operator `.bot` request on the manager thread, reporting the outcome back to the
/// commanding GM by system message. Name-resolution and DB errors are surfaced as a reply, never a
/// panic. upstream: `PlayerbotMgr::HandlePlayerbotMgrCommand`.
// A flat dispatch over the .bot control variants; the match is long but each arm is small and
// self-contained, so keep it as one readable table rather than splitting per-arm helpers.
#[expect(clippy::too_many_lines)]
fn handle_control_request(
    request: BotControlRequest,
    world: &WorldHandle,
    pool: &PgPool,
    rt: &tokio::runtime::Handle,
    login: &LoginWorkerHandle,
    state: &mut RandomMgrState,
    mgr_world: &dyn RandomMgrWorld,
) {
    match request {
        BotControlRequest::Add { commander, name } => {
            let Some(guid) = resolve_bot_or_reply(world, pool, rt, commander, &name) else {
                return;
            };
            let msg = if login.force_login(guid) {
                format!("Bot {name} logged in.")
            } else {
                format!("Bot {name} could not be logged in (already online or unavailable).")
            };
            reply(world, commander, &msg);
        }
        BotControlRequest::Remove { commander, name } => {
            let Some(guid) = resolve_bot_or_reply(world, pool, rt, commander, &name) else {
                return;
            };
            let msg = if login.force_logout(guid) {
                format!("Bot {name} logged out.")
            } else {
                format!("Bot {name} could not be logged out (not online).")
            };
            reply(world, commander, &msg);
        }
        BotControlRequest::Init { commander, name } => {
            let Some(guid) = resolve_bot_or_reply(world, pool, rt, commander, &name) else {
                return;
            };
            // The same full-reroll factory path the population loop drives, by character low guid.
            mgr_world.dispatch_randomize(guid);
            reply(world, commander, &format!("Bot {name} re-rolled."));
        }
        BotControlRequest::Factory {
            commander,
            name,
            op,
        } => {
            let Some(guid) = resolve_bot_or_reply(world, pool, rt, commander, &name) else {
                return;
            };
            // The bot must be online for an in-map factory pass; `dispatch_bot` is a no-op if it
            // isn't, so re-check online membership first to give the operator a useful reply.
            let online = rt.block_on(world.online_bot_guids());
            if !online.contains(&guid) {
                return reply(world, commander, &format!("Bot {name} is not online."));
            }
            world.dispatch_bot(guid, BotDispatchOp::Factory(op));
            reply(world, commander, &format!("Bot {name}: {op:?} applied."));
        }
        BotControlRequest::Always { commander, name } => {
            // Any character, not only the pool's: `.bot always` on a player's character is how it
            // becomes always-online (`AlwaysOnline` logs it in while nobody plays its account).
            let (guid, pooled) = match resolve_character_by_name(pool, rt, &name) {
                Ok(Some(found)) => found,
                Ok(None) => {
                    return reply(world, commander, &format!("No character named {name}."));
                }
                Err(()) => {
                    return reply(world, commander, &format!("Could not look up {name}."));
                }
            };
            // Toggle the persisted `always` flag (sticky, no TTL). `BotAlwaysOnline`: DISABLED 0 /
            // ACTIVE 1 / DISABLED_BY_COMMAND 2 — disabling keeps a 2 so the population loop can tell
            // "switched off by an operator" from "never set". The reconcile in `process_bot` keeps an
            // ACTIVE char logged in; here we also force the immediate login/logout so the effect is
            // instant. upstream: the `always` arm of `PlayerbotMgr::HandlePlayerbotCommand`.
            let now = now_epoch_s();
            let msg = if state.events.get_value(guid, "always", now, mgr_world) == ALWAYS_ACTIVE {
                state.events.set_value(
                    guid,
                    "always",
                    ALWAYS_DISABLED_BY_COMMAND,
                    0,
                    "",
                    now,
                    mgr_world,
                );
                let _ = login.force_logout(guid);
                format!("Disabled offline player ai for {name}.")
            } else {
                state
                    .events
                    .set_value(guid, "always", ALWAYS_ACTIVE, 0, "", now, mgr_world);
                if pooled {
                    let _ = login.force_login(guid);
                    format!("Enabled offline player ai for {name}.")
                } else {
                    format!(
                        "Enabled offline player ai for {name}: it logs in as a bot within a \
                         minute or two whenever you are not playing it."
                    )
                }
            };
            reply(world, commander, &msg);
        }
        BotControlRequest::PersistSelfBot { guid, on } => {
            // Store/clear the sticky `selfbot` flag (no TTL) so the re-attach loop knows to re-enable
            // the player's own-character AI on their next login. Fire-and-forget — the operator
            // already saw the in-map toggle result. The event store keys on the low guid. upstream:
            // `SetValue(guid, "selfbot", …)`.
            let low = ObjectGuid::from_raw(guid).counter();
            state.events.set_value(
                low,
                "selfbot",
                u32::from(on),
                0,
                "",
                now_epoch_s(),
                mgr_world,
            );
        }
        BotControlRequest::List { commander } => {
            // THE ADDON'S ROSTER FEED. The Mangosbot addon populates its bot list — the "all" view
            // every global toggle (`@all passive`, login/logout/invite-all) is driven from — by
            // parsing a system line of EXACTLY this shape:
            //
            //     Bot roster: +Name Class, -Name2 Class2, …
            //
            // `+` = online, `-` = offline, then the character name, a space, and the ENGLISH class
            // name (the addon lowercases it for `cls_<class>.tga` and uppercases it for
            // `RAID_CLASS_COLORS`). It requires the message to START with `Bot roster: `
            // (`string.find(message, 'Bot roster: ') == 1`) and it REPLACES its whole table on each
            // such message — so the line cannot be chunked, and anything else leaves the view empty
            // and the bots unconfigurable. The old `Online bots (N): a, b` reply matched none of
            // that, which is why the view never populated.
            let guids = rt.block_on(world.online_bot_guids());
            if guids.is_empty() {
                return reply(world, commander, "No bots are currently online.");
            }
            match load_roster_entries(pool, rt, &guids) {
                Ok(entries) if !entries.is_empty() => {
                    reply(world, commander, &format_bot_roster(&entries));
                }
                // A DB error (already logged) or no rows: reply in a shape the addon ignores, so it
                // keeps its previous table instead of blanking the view.
                _ => reply(world, commander, "No bots are currently online."),
            }
        }
        BotControlRequest::Need(need) => {
            // A human's group lacks a role no online bot could take: the login worker logs a
            // fitting bot in near them (design D26 "spawn on demand").
            let order = playerbot_world::GroupNeedOrder {
                human: need.human,
                role: need.role,
                min_level: need.min_level,
                max_level: need.max_level,
                alliance: need.alliance,
                map_id: need.near.0,
                x: need.near.1,
                y: need.near.2,
                z: need.near.3,
                area_id: need.area_id,
                via_queue: false,
            };
            if !login.need(order, u64::from(now_epoch_s())) {
                tracing::error!("playerbot login worker exited; dropping a group need");
            }
        }
        BotControlRequest::Ahbot { commander, sub } => {
            // Run the AHbot console command here on the manager thread — it owns the AHbot cadence
            // (`state.timers.ahbot_check`) and reaches the market-memory store through `mgr_world`.
            // Relay each output line back to the commanding GM. upstream: `AhBot::HandleCommand`.
            let out = random_mgr::run_console_command(
                random_mgr::ConsoleCommand::Ahbot,
                &sub,
                state,
                mgr_world,
                now_epoch_s(),
            );
            for line in out.messages {
                reply(world, commander, &line);
            }
        }
    }
}

/// Send a `.bot` outcome line to the commanding GM (a no-op if they have logged off).
fn reply(world: &WorldHandle, commander: u64, message: &str) {
    world.player_system_message(ObjectGuid::from_raw(commander), message);
}

/// Resolve a bot character's name (case-insensitive) to its low guid, restricted to characters on a
/// `bot`-kind account. `Ok(None)` = no such bot; `Err(())` = a DB error (already logged). Mirrors the
/// bot-account join in `playerbot-host`'s login candidate query.
fn resolve_bot_by_name(
    pool: &PgPool,
    rt: &tokio::runtime::Handle,
    name: &str,
) -> Result<Option<u32>, ()> {
    let row = rt.block_on(async {
        sqlx::query_scalar::<_, i32>(
            "SELECT c.guid FROM vanilla.character c \
             JOIN realm.account a ON a.id = c.account_id \
             WHERE a.kind = 'bot' AND lower(c.name) = lower($1)",
        )
        .bind(name)
        .fetch_optional(pool)
        .await
    });
    match row {
        Ok(Some(guid)) => Ok(Some(u32::try_from(guid).unwrap_or(0))),
        Ok(None) => Ok(None),
        Err(err) => {
            tracing::error!(?err, name, "resolving bot by name for a .bot command");
            Err(())
        }
    }
}

/// Resolve any character's name (case-insensitive) to its low guid and whether it is on a
/// `bot`-kind account (a random bot) rather than a player's. `Ok(None)` = no such character;
/// `Err(())` = a DB error (already logged).
fn resolve_character_by_name(
    pool: &PgPool,
    rt: &tokio::runtime::Handle,
    name: &str,
) -> Result<Option<(u32, bool)>, ()> {
    let row = rt.block_on(async {
        sqlx::query_as::<_, (i32, bool)>(
            "SELECT c.guid, a.kind = 'bot' FROM vanilla.character c \
             JOIN realm.account a ON a.id = c.account_id \
             WHERE lower(c.name) = lower($1)",
        )
        .bind(name)
        .fetch_optional(pool)
        .await
    });
    match row {
        Ok(Some((guid, pooled))) => Ok(u32::try_from(guid).ok().map(|guid| (guid, pooled))),
        Ok(None) => Ok(None),
        Err(err) => {
            tracing::error!(?err, name, "resolving a character by name for .bot always");
            Err(())
        }
    }
}

/// How many bots the `Bot roster:` line carries. Bounded on purpose: the addon REPLACES its whole
/// table on every `Bot roster:` message, so the line cannot be split across several messages, and a
/// 1.12 chat line is length-capped — an unbounded roster (this server runs hundreds of bots) would
/// overflow it and the view would break exactly as it does with the wrong format.
const ROSTER_MAX: usize = 60;

/// Build the exact system line the Mangosbot addon parses into its roster:
/// `Bot roster: +Name Class, -Name2 Class2, …`. Every listed bot is online here (they come from
/// `online_bot_guids`), so each entry carries the `+` marker. Truncated to [`ROSTER_MAX`] because the
/// addon replaces its whole table per message — the line cannot be continued in a second one.
fn format_bot_roster(entries: &[(String, &'static str)]) -> String {
    let listed: Vec<String> = entries
        .iter()
        .take(ROSTER_MAX)
        .map(|(name, class)| format!("+{name} {class}"))
        .collect();
    format!("Bot roster: {}", listed.join(", "))
}

/// `(name, class-name)` for each of `guids`, name-ordered — the rows behind the `Bot roster:` line.
/// One query for the whole set rather than one per guid. `Err(())` = a DB error (already logged).
fn load_roster_entries(
    pool: &PgPool,
    rt: &tokio::runtime::Handle,
    guids: &[u32],
) -> Result<Vec<(String, &'static str)>, ()> {
    let ids: Vec<i32> = guids
        .iter()
        .map(|&guid| i32::try_from(guid).unwrap_or(0))
        .collect();
    let rows = rt.block_on(async {
        sqlx::query_as::<_, (String, i16)>(
            "SELECT name, class FROM vanilla.character WHERE guid = ANY($1) ORDER BY name",
        )
        .bind(&ids)
        .fetch_all(pool)
        .await
    });
    rows.map(|rows| {
        rows.into_iter()
            .map(|(name, class)| (name, class_name(class)))
            .collect()
    })
    .map_err(|err| {
        tracing::error!(?err, "loading the bot roster for .bot list");
    })
}

/// Vanilla class id → the English class name the Mangosbot addon keys its icon and class colour off
/// (`cls_<lowercase>.tga` / `RAID_CLASS_COLORS[<UPPERCASE>]`). upstream: `ChrClasses.dbc` ids.
fn class_name(class: i16) -> &'static str {
    match class {
        1 => "Warrior",
        2 => "Paladin",
        3 => "Hunter",
        4 => "Rogue",
        5 => "Priest",
        7 => "Shaman",
        8 => "Mage",
        9 => "Warlock",
        11 => "Druid",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::{ALWAYS_ONLINE_GRACE_S, due_logins};
    use std::collections::{HashMap, HashSet};

    const GUILE: (u32, u32) = (10, 1);
    const KOJIMBO: (u32, u32) = (11, 1);

    /// Characters of the account its owner is playing on log in beside them; one already in the
    /// world, as a bot or as its owner, does not.
    #[test]
    fn always_online_characters_log_in_beside_their_owner() {
        let none = HashMap::new();
        // The owner plays God (guid 1) on the same account.
        let humans = HashSet::from([1]);
        assert_eq!(
            due_logins(&[GUILE, KOJIMBO], &humans, &HashSet::new(), &none, 1_000),
            vec![GUILE, KOJIMBO]
        );
        assert_eq!(
            due_logins(
                &[GUILE, KOJIMBO],
                &humans,
                &HashSet::from([10]),
                &none,
                1_000
            ),
            vec![KOJIMBO]
        );
        assert!(
            due_logins(
                &[GUILE],
                &HashSet::from([10]),
                &HashSet::new(),
                &none,
                1_000
            )
            .is_empty()
        );
    }

    /// After its owner played it, a character waits out the grace before it logs back in.
    #[test]
    fn a_character_its_owner_just_left_waits_out_the_grace() {
        let played = HashMap::from([(10, 1_000)]);
        let (humans, bots) = (HashSet::new(), HashSet::new());
        assert!(
            due_logins(
                &[GUILE],
                &humans,
                &bots,
                &played,
                1_000 + ALWAYS_ONLINE_GRACE_S - 1
            )
            .is_empty()
        );
        assert_eq!(
            due_logins(
                &[GUILE],
                &humans,
                &bots,
                &played,
                1_000 + ALWAYS_ONLINE_GRACE_S
            ),
            vec![GUILE]
        );
    }

    /// A manager wedged in a `block_on` that never returns does not hold the shutdown: the stop
    /// gives up after its budget and returns.
    #[test]
    fn a_wedged_manager_does_not_hold_the_shutdown() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};
        let spawn = |body: fn()| {
            std::thread::Builder::new()
                .name("test-manager".into())
                .spawn(body)
                .expect("spawning the stand-in manager")
        };
        let wedged = spawn(|| std::thread::sleep(Duration::from_secs(30)));
        let mut handle = super::ManagerHandle {
            shutdown: Arc::new(AtomicBool::new(false)),
            thread: Some(wedged),
        };
        let started = Instant::now();
        handle.stop_within(Duration::from_millis(200));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(handle.thread.is_none());
        // A manager that stops at once is joined.
        let mut quick = super::ManagerHandle {
            shutdown: Arc::new(AtomicBool::new(false)),
            thread: Some(spawn(|| {})),
        };
        quick.stop_within(Duration::from_secs(5));
        assert!(quick.thread.is_none());
    }

    use super::{ROSTER_MAX, class_name, format_bot_roster};

    /// The addon gates on `string.find(message, 'Bot roster: ') == 1` and then splits the remainder
    /// on ", ", reading `<+|-><name> <class>`. Every part of that shape is load-bearing: the old
    /// `Online bots (N): a, b` reply matched none of it, so the roster view stayed empty and the
    /// bots could not be configured globally.
    #[test]
    fn roster_line_matches_the_addon_parser() {
        let entries = vec![
            ("Aliya".to_owned(), "Priest"),
            ("Borg".to_owned(), "Warrior"),
        ];
        let line = format_bot_roster(&entries);
        assert_eq!(line, "Bot roster: +Aliya Priest, +Borg Warrior");
        assert!(
            line.starts_with("Bot roster: "),
            "the addon anchors on this"
        );
    }

    #[test]
    fn roster_line_is_bounded() {
        // The addon replaces its whole table per message, so the line cannot be chunked — it must be
        // truncated instead of overflowing a 1.12 chat line with hundreds of bots.
        let entries: Vec<(String, &'static str)> = (0..ROSTER_MAX + 25)
            .map(|i| (format!("Bot{i}"), "Mage"))
            .collect();
        let line = format_bot_roster(&entries);
        assert_eq!(line.matches(", ").count(), ROSTER_MAX - 1);
    }

    #[test]
    fn class_names_are_the_addon_icon_keys() {
        // Lowercased these become `cls_<class>.tga`; uppercased they index RAID_CLASS_COLORS.
        assert_eq!(class_name(1), "Warrior");
        assert_eq!(class_name(5), "Priest");
        assert_eq!(class_name(11), "Druid");
        // 6 (Death Knight) does not exist in vanilla — never invent an icon key for it.
        assert_eq!(class_name(6), "Unknown");
    }
}
