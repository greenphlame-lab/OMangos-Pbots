//! `LoginManager` — ports `PlayerBotLoginMgr::Update/FillLoginLogoutQueue/
//! LoginLogoutBots/SendHolders/UpdateOnlineBots` into pure Rust.
//!
//! The manager owns the bot pool, performs a full tick against a
//! provided `LoginWorld`, and emits a queue of `QueuedCommand`s that
//! the main thread drains. It is driven either synchronously (the
//! tests do this) or asynchronously from the background login worker
//! thread (see `super::worker`).

use crate::config::BotConfig;
use crate::login::criteria::{
    LoginCriterionFailType, RpbmLookup, criteria_for_attempt, criteria_still_valid,
    login_criteria_size, match_no_criteria,
};
use crate::login::population::{
    BotView, HUMAN_RENDER_KEEPOUT, PopulationPlanner, WorldSnapshot, near_any_human,
};
use crate::login::space::{LoginSpace, RealPlayerSummary};
use crate::login::state::{FillStep, LevelEnv, LoginState, PlayerLoginInfo};
use playerbot_world::{BotCandidateInfo, HolderState, LoginSpot, LoginWorld};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Command emitted by the worker and executed on the main thread.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum QueuedCommand {
    Login(u32),
    Logout(u32),
}

/// Per-tick output — emitted back to the main thread via mpsc.
#[derive(Clone, Debug, Default)]
pub struct TickOutput {
    pub commands: Vec<QueuedCommand>,
    /// Number of logins actually accepted this tick (used by the
    /// debug log line). Distinct from `commands.len()` because the
    /// queue also contains logouts.
    pub logins: u32,
    pub logouts: u32,
    /// Where each `Login` lands (population model): the character is placed here before it enters
    /// the world. A login without an entry comes in where it logged out.
    pub spots: BTreeMap<u32, LoginSpot>,
    /// Online bots the population model moves (out of every human's sight).
    pub relocations: Vec<(u32, LoginSpot)>,
}

/// Top-level login/logout orchestrator.
///
/// Constructed once per worker (tests reuse a single manager across
/// multiple `tick()` calls to mirror the long-lived C++ singleton).
pub struct LoginManager {
    /// All candidate bots keyed by low guid. Mirrors `botPool`.
    pool: BTreeMap<u32, PlayerLoginInfo>,
    /// Set to true after the first `load_pool` — mirrors the C++ guard
    /// that skips the main loop until the pool is populated.
    pool_loaded: bool,
    /// Debug logging flag — mirrors `PlayerBotLoginMgr::debug`.
    pub debug: bool,
    /// Logins this manager has queued but not yet seen land on the live roster, and how many ticks
    /// each has been waiting.
    ///
    /// Upstream needs no such thing: `PlayerLoginInfo::LoginBot` performs the login inline, so its
    /// `loginState` is authoritative the instant it returns. This port splits queueing from
    /// dispatch across threads, and the login itself is async, so the roster lags the queue by an
    /// unknown number of ticks. Without this the reconcile below reads an in-flight bot as Offline
    /// and queues it a second time; the first dispatch consumes the holder and the second finds
    /// nothing — 17 spurious logins per 20-bot startup, measured.
    ///
    /// Bounded: after [`LOGIN_IN_FLIGHT_TICKS`] the entry is dropped and the bot becomes queueable
    /// again, so a login that genuinely failed still retries and the pool cannot wedge.
    in_flight_logins: BTreeMap<u32, u32>,
    /// Bots an operator pinned online this session (`.bot add`, `.bot always`): never logged out
    /// or moved by population pressure. Cleared by `.bot remove`.
    pinned: BTreeSet<u32>,
    /// The population model (design D19-D22), run instead of the upstream criteria loop when
    /// `[playerbots.population].enabled`.
    planner: PopulationPlanner,
    /// Silvermoon's priority list (bots holding an owner-0 `priority` row), read with the pool:
    /// the criteria loop seats these first and only tops up from the rest of the pool.
    priority: BTreeSet<u32>,
}

/// How many ticks a queued login is given to appear on the live roster before the manager assumes
/// it failed and allows a retry. At the default one-second tick that is a five-second grace, which
/// is far longer than a healthy login (holder already loaded, the map task adds the player on its
/// next pass) and far shorter than an operator would notice.
const LOGIN_IN_FLIGHT_TICKS: u32 = 5;

impl Default for LoginManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LoginManager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            pool: BTreeMap::new(),
            pool_loaded: false,
            debug: false,
            in_flight_logins: BTreeMap::new(),
            pinned: BTreeSet::new(),
            planner: PopulationPlanner::new(),
            priority: BTreeSet::new(),
        }
    }

    /// Pin `guid` online (an operator's `.bot add` / `.bot always`), or release it.
    /// Serve a group need with an on-demand login (design D26). See
    /// [`PopulationPlanner::add_need`].
    pub fn add_need(&mut self, order: playerbot_world::GroupNeedOrder, now_s: u64) {
        self.planner.add_need(order, now_s);
    }

    pub fn set_pinned(&mut self, guid: u32, pinned: bool) {
        if pinned {
            self.pinned.insert(guid);
        } else {
            self.pinned.remove(&guid);
        }
    }

    /// The population model's memory, for tests and diagnostics.
    #[must_use]
    pub const fn planner(&self) -> &PopulationPlanner {
        &self.planner
    }

    /// Read-only pool accessor — tests use this to inspect state.
    #[must_use]
    pub fn pool(&self) -> &BTreeMap<u32, PlayerLoginInfo> {
        &self.pool
    }

    /// Mutable pool accessor — tests (and the worker thread) use this
    /// to seed state without re-loading from the DB.
    pub fn pool_mut(&mut self) -> &mut BTreeMap<u32, PlayerLoginInfo> {
        &mut self.pool
    }

    /// Toggle the debug flag. Exposed as a standalone method to
    /// mirror `PlayerBotLoginMgr::ToggleDebug`.
    pub fn toggle_debug(&mut self) {
        self.debug = !self.debug;
    }

    /// Populate the pool from a freshly-queried candidate row set.
    /// Mirrors `PlayerBotLoginMgr::LoadBotsFromDb` + the
    /// `instant_randomize` correction applied at each row.
    pub fn load_pool(&mut self, rows: &[BotCandidateInfo], cfg: &BotConfig) {
        self.pool.clear();
        self.priority = rows.iter().filter(|r| r.priority).map(|r| r.guid).collect();
        for row in rows {
            let mut info = PlayerLoginInfo::from_candidate(row);
            // C++ `isNew` computation:
            //   instant_randomize ? totaltime == 0 : level == 1
            info.is_new = if cfg.instant_randomize {
                row.total_played_time == 0
            } else {
                row.level == 1
            };
            self.pool.insert(row.guid, info);
        }
        self.pool_loaded = true;
    }

    /// True once `load_pool` has been called.
    #[must_use]
    pub const fn pool_loaded(&self) -> bool {
        self.pool_loaded
    }

    /// One full tick of the manager against a live `LoginWorld`.
    ///
    /// The C++ `PlayerBotLoginMgr::Update` does:
    /// 1. `UpdateOnlineBots()` — snapshot online bots' current state.
    ///    We skip this because the Rust port doesn't cache
    ///    `Player*` pointers; the `LoadBotsFromDb` pass already
    ///    captures `is_online` via the `characters.online` column.
    /// 2. If pool empty, kick off `LoadBotsFromDb` via a future and
    ///    return. We model this by the `pool_loaded` flag — the
    ///    worker is responsible for calling `load_pool` before the
    ///    first `tick`.
    /// 3. `FillLoginLogoutQueue` → returns a vector of candidate
    ///    pointers; iterate over attempts evaluating criteria.
    /// 4. `LoginLogoutBots(queue)` → dispatch `LoginBot`/`LogoutBot`.
    ///    We defer actual dispatch to the main thread by returning a
    ///    `TickOutput { commands }` vector.
    pub fn tick(
        &mut self,
        cfg: &BotConfig,
        world: &dyn LoginWorld,
        real_players: &[RealPlayerSummary],
    ) -> TickOutput {
        self.tick_legacy(cfg, world, real_players, None)
    }

    /// One tick against a full [`WorldSnapshot`] (every online human and bot): the population
    /// model when `[playerbots.population].enabled`, else the upstream criteria loop with the
    /// snapshot feeding its logout gate. This is the entry the worker drives in production.
    pub fn tick_snapshot(
        &mut self,
        cfg: &BotConfig,
        world: &dyn LoginWorld,
        snapshot: &WorldSnapshot,
    ) -> TickOutput {
        if cfg.population.enabled {
            return self.tick_population(cfg, world, snapshot);
        }
        if cfg.random_bot_login_with_player && snapshot.humans.is_empty() {
            return self.drain_without_players(cfg, world, snapshot);
        }
        let real_players: Vec<RealPlayerSummary> = snapshot
            .humans
            .iter()
            .map(RealPlayerSummary::from)
            .collect();
        self.tick_legacy(cfg, world, &real_players, Some(snapshot))
    }

    /// `randomBotLoginWithPlayer` with no real player online: nobody logs in, and every bot logs
    /// out (through the single owner's gate). upstream: `RandomPlayerbotMgr::ProcessBot(uint32)`'s
    /// `botsAllowedInWorld = !randomBotLoginWithPlayer || !players.empty()` → `isValid = false`.
    fn drain_without_players(
        &mut self,
        cfg: &BotConfig,
        world: &dyn LoginWorld,
        snapshot: &WorldSnapshot,
    ) -> TickOutput {
        let mut out = TickOutput::default();
        if !self.pool_loaded {
            return out;
        }
        let online: std::collections::HashSet<u32> = snapshot.bots.iter().map(|b| b.guid).collect();
        self.reconcile(&online);
        let leaving: Vec<u32> = self
            .pool
            .keys()
            .copied()
            .filter(|guid| online.contains(guid))
            .collect();
        for guid in leaving {
            if !self.legacy_may_log_out(world, guid, Some(snapshot)) {
                continue;
            }
            out.commands.push(QueuedCommand::Logout(guid));
            Self::schedule_offline(cfg, world, guid);
            if let Some(info) = self.pool.get_mut(&guid) {
                info.login_state = LoginState::Offline;
            }
            out.logouts += 1;
        }
        out
    }

    /// Age the in-flight logins against the live roster and set every pool entry's login state
    /// from it — the port of `PlayerBotLoginMgr::UpdateOnlineBots` (see `tick_legacy`).
    fn reconcile(&mut self, online: &std::collections::HashSet<u32>) {
        self.in_flight_logins.retain(|guid, ticks| {
            *ticks += 1;
            !online.contains(guid) && *ticks <= LOGIN_IN_FLIGHT_TICKS
        });
        for (guid, info) in &mut self.pool {
            info.login_state = if online.contains(guid) || self.in_flight_logins.contains_key(guid)
            {
                LoginState::Online
            } else {
                LoginState::Offline
            };
        }
    }

    /// The population-model tick (design D19-D22): reconcile, let the [`PopulationPlanner`]
    /// decide, and turn its plan into commands. The single owner of every random-bot login and
    /// logout.
    fn tick_population(
        &mut self,
        cfg: &BotConfig,
        world: &dyn LoginWorld,
        snapshot: &WorldSnapshot,
    ) -> TickOutput {
        if !self.pool_loaded {
            return TickOutput::default();
        }
        let online: std::collections::HashSet<u32> = snapshot.bots.iter().map(|b| b.guid).collect();
        self.reconcile(&online);
        let in_flight: BTreeSet<u32> = self.in_flight_logins.keys().copied().collect();
        let plan = self.planner.plan(
            cfg,
            world,
            &mut self.pool,
            snapshot,
            &self.pinned,
            &in_flight,
        );
        let mut out = TickOutput::default();
        for (guid, spot) in plan.logins {
            out.commands.push(QueuedCommand::Login(guid));
            if let Some(spot) = spot {
                out.spots.insert(guid, spot);
            }
            self.in_flight_logins.insert(guid, 0);
            if let Some(info) = self.pool.get_mut(&guid) {
                info.login_state = LoginState::Online;
            }
            out.logins += 1;
        }
        for guid in plan.logouts {
            out.commands.push(QueuedCommand::Logout(guid));
            if let Some(info) = self.pool.get_mut(&guid) {
                info.login_state = LoginState::Offline;
            }
            Self::schedule_offline(cfg, world, guid);
            out.logouts += 1;
        }
        out.relocations = plan.relocations;
        if self.debug {
            world.log_debug(&format!(
                "PlayerbotLoginMgr (population): humans {}, bots {}, in {}, out {}, moved {}",
                snapshot.humans.len(),
                snapshot.bots.len(),
                out.logins,
                out.logouts,
                out.relocations.len()
            ));
        }
        out
    }

    /// `randomBotTimedOffline`: a bot the manager logs out stays offline for a random stretch
    /// (the `logout` KV the `offline` login criterion reads). This used to be written by the
    /// random-bot manager's own logout, which no longer exists: the login manager is the only
    /// owner of logouts. upstream: `RandomPlayerbotMgr::ProcessBot(uint32)`'s
    /// `SetEventValue(bot, "logout", 1, urand(minRandomBotInWorldTime, maxRandomBotInWorldTime))`.
    fn schedule_offline(cfg: &BotConfig, world: &dyn LoginWorld, guid: u32) {
        if !cfg.random_bot_timed_offline || world.random_mgr_get_value(guid, "logout") != 0 {
            return;
        }
        let (lo, hi) = (
            cfg.min_random_bot_in_world_time,
            cfg.max_random_bot_in_world_time
                .max(cfg.min_random_bot_in_world_time),
        );
        // A stable spread over the window without an RNG on this thread.
        let span = hi - lo;
        let ttl = lo
            + if span == 0 {
                0
            } else {
                guid.wrapping_mul(2_654_435_761) % span
            };
        world.random_mgr_set_value(guid, "logout", 1, i32::try_from(ttl).unwrap_or(i32::MAX));
    }

    /// The gate every logout of the upstream criteria path passes on top of its own battleground
    /// guard: never an operator-pinned bot, never one pinned by `.bot always`, and — when a
    /// snapshot is at hand — never a human's groupmate nor one a human could see go.
    fn legacy_may_log_out(
        &self,
        world: &dyn LoginWorld,
        guid: u32,
        snapshot: Option<&WorldSnapshot>,
    ) -> bool {
        if self.pinned.contains(&guid) || world.random_mgr_get_value(guid, "always") == 1 {
            return false;
        }
        let Some(snapshot) = snapshot else {
            return true;
        };
        let Some(view): Option<&BotView> = snapshot.bots.iter().find(|b| b.guid == guid) else {
            return true;
        };
        !view.grouped_with_human
            && !view.in_battleground
            && !near_any_human(
                &snapshot.humans,
                view.map_id,
                view.instance_id,
                view.x,
                view.y,
                HUMAN_RENDER_KEEPOUT,
            )
    }

    /// The upstream criteria-loop tick (`PlayerBotLoginMgr::Update`).
    fn tick_legacy(
        &mut self,
        cfg: &BotConfig,
        world: &dyn LoginWorld,
        real_players: &[RealPlayerSummary],
        snapshot: Option<&WorldSnapshot>,
    ) -> TickOutput {
        if !self.pool_loaded {
            return TickOutput::default();
        }

        // UpdateOnlineBots: reconcile the in-memory pool against the world's live online roster before
        // deciding anything. The random-population manager (`random_mgr`) logs bots out independently on
        // their in-world timer WITHOUT touching this pool, so without this pass the pool's `login_state`
        // drifts to "everyone online", `current_space` stays at zero, and the manager stops refilling —
        // the population then drains to zero and never recovers. A bot present in the live set is Online;
        // any other pool entry is Offline (a login/logout we queued last tick has since been dispatched,
        // so the live roster already reflects its outcome — this is self-correcting and retries a login
        // whose holder was not yet ready). upstream: `PlayerBotLoginMgr::UpdateOnlineBots`.
        let online: std::collections::HashSet<u32> = match snapshot {
            Some(snapshot) => snapshot.bots.iter().map(|b| b.guid).collect(),
            None => world.online_bots().into_iter().collect(),
        };
        // A login we queued is NOT reflected on the roster yet — it is dispatched by another thread
        // and the login itself is async — so an in-flight bot must not be flattened to Offline and
        // queued again: `reconcile` holds it Online until it lands, and ages it out after
        // `LOGIN_IN_FLIGHT_TICKS` so a login that never arrives retries, which is what keeps the
        // drained-pool recovery working.
        self.reconcile(&online);

        let env = LevelEnv {
            disable_random_levels: cfg.disable_random_levels,
            random_bot_min_level: cfg.random_bot_min_level,
            sync_level_max_above: cfg.sync_level_max_above,
            players_level: world.players_level(),
            world_max_level: world.world_max_level(),
        };

        let (mut space, potential_queue) =
            self.run_login_attempts(cfg, world, &env, real_players, snapshot);
        self.build_tick_output(cfg, world, &mut space, &potential_queue, snapshot)
    }

    /// Run the criteria attempt loop: build the login space, debit online
    /// candidates, and walk each login-criteria attempt marking candidates
    /// wanted/queued. Returns the final space and the ordered queue of
    /// candidate guids selected for a login/logout transition.
    fn run_login_attempts(
        &mut self,
        cfg: &BotConfig,
        world: &dyn LoginWorld,
        env: &LevelEnv,
        real_players: &[RealPlayerSummary],
        snapshot: Option<&WorldSnapshot>,
    ) -> (LoginSpace, Vec<u32>) {
        let max_online = world.max_online_bot_count();
        let mut space = LoginSpace::empty();
        space.populate_from_config(cfg, env, max_online);
        space.real_players = real_players.to_vec();

        // Build initial space by debiting every "next-step" online
        // candidate. Mirrors `FillLoginSpace(pool, space, NEXT_STEP)`
        // + the inline `currentSpace--` loop.
        for info in self.pool.values() {
            space.fill_login_space(info, env, FillStep::NextStep);
            if matches!(
                info.login_state,
                LoginState::Online | LoginState::OnLogoutQueue
            ) {
                space.current_space -= 1;
            }
        }

        if self.debug {
            world.log_debug(&format!(
                "PlayerbotLoginMgr: Initial space {}",
                space.total_space
            ));
        }

        let lookup = RpbmLookupWorld { world };
        let mut login_fails: HashMap<u32, LoginCriterionFailType> = HashMap::new();
        let mut potential_queue: Vec<u32> = Vec::new();
        let seated =
            self.seat_priority_bots(world, env, &mut space, &mut potential_queue, snapshot);

        // Attempt loop — exactly matches the C++ `for (attempt = 0;
        // attempt <= GetLoginCriteriaSize(); attempt++)` that runs
        // one extra iteration for the "default only" baseline.
        let attempts = u8::try_from(login_criteria_size(cfg)).unwrap_or(u8::MAX);
        for attempt in 0..=attempts {
            let criteria = criteria_for_attempt(cfg, attempt);

            // Walk every candidate and evaluate the criteria for this
            // attempt. Uses a stable key order so the queue ordering
            // is deterministic across runs.
            let guids: Vec<u32> = self.pool.keys().copied().collect();
            for guid in guids {
                if seated.contains(&guid) {
                    continue;
                }
                let prev_fail = login_fails.get(&guid).copied().unwrap_or_default();
                if criteria_still_valid(prev_fail, &criteria) {
                    continue;
                }

                // Temporarily pretend the bot isn't logged in — the C++
                // version calls `EmptyLoginSpace(NOW) → MatchNoCriteria
                // → FillLoginSpace(NOW)` so the criteria see the
                // hypothetical space.
                let Some(info_snapshot) = self.pool.get(&guid).cloned() else {
                    continue;
                };
                space.empty_login_space(&info_snapshot, env, FillStep::Now);
                let new_fail = match_no_criteria(&info_snapshot, &space, &criteria, &lookup);
                space.fill_login_space(&info_snapshot, env, FillStep::Now);
                login_fails.insert(guid, new_fail);

                let is_wanted = new_fail == LoginCriterionFailType::LoginOk;
                if !is_wanted && attempt > 0 {
                    continue;
                }

                // `SetQueue` — now look up the mutable reference and
                // apply the state transition + matching bucket update
                // on the *live* state.
                let Some(info) = self.pool.get_mut(&guid) else {
                    continue;
                };
                apply_set_queue(info, is_wanted, &mut space, env);

                if info.login_state.is_queued() && !potential_queue.contains(&guid) {
                    potential_queue.push(guid);
                }

                if attempt > 0 && space.total_space <= 0 {
                    break;
                }
            }

            if self.debug {
                let variable = cfg
                    .login_criteria
                    .get(attempt as usize)
                    .cloned()
                    .unwrap_or_default();
                let joined = variable.join(",");
                world.log_debug(&format!(
                    "PlayerbotLoginMgr: Attempt {} ({}), space left {}",
                    attempt, joined, space.total_space
                ));
            }

            if space.total_space <= 0 {
                break;
            }
        }

        (space, potential_queue)
    }

    /// Seat Silvermoon's priority list ahead of the criteria loop: every priority bot that is
    /// offline is queued for login, and when the server is full an online bot off the list makes
    /// room for it (the lowest level first, and only one the logout gate would let go). Priority
    /// bots are never balanced by level or class/race, and never logged out by the criteria loop.
    /// Returns every bot this decided (priority bots and the bots making room), which the criteria
    /// loop then leaves alone.
    ///
    /// Old Silvermoon's random-bot manager logged in exactly its owner-0 `add` list (one-year
    /// lifetime), so the same 800 bots stayed online; this port's criteria loop instead spreads
    /// the population over level brackets and races, which pulled in low-level bots. The list is
    /// kept under its own `priority` key because this port also writes `add` (the in-world timer)
    /// for every bot it logs in. With no `priority` rows this does nothing.
    fn seat_priority_bots(
        &mut self,
        world: &dyn LoginWorld,
        env: &LevelEnv,
        space: &mut LoginSpace,
        potential_queue: &mut Vec<u32>,
        snapshot: Option<&WorldSnapshot>,
    ) -> BTreeSet<u32> {
        let mut seated = BTreeSet::new();
        if self.priority.is_empty() {
            return seated;
        }
        let mut room: Vec<(u32, u32)> = self
            .pool
            .iter()
            .filter(|&(guid, info)| {
                !self.priority.contains(guid)
                    && info.login_state == LoginState::Online
                    && !self.in_flight_logins.contains_key(guid)
                    && !world.bot_in_battleground(*guid)
                    && self.legacy_may_log_out(world, *guid, snapshot)
            })
            .map(|(&guid, info)| (info.level, guid))
            .collect();
        room.sort_unstable();
        let mut room = room.into_iter();
        let priority: Vec<u32> = self.priority.iter().copied().collect();
        for guid in priority {
            let Some(state) = self.pool.get(&guid).map(|info| info.login_state) else {
                continue;
            };
            seated.insert(guid);
            if state != LoginState::Offline {
                continue;
            }
            if space.total_space <= 0 {
                let Some((_, out)) = room.next() else {
                    continue;
                };
                if let Some(info) = self.pool.get_mut(&out) {
                    apply_set_queue(info, false, space, env);
                }
                seated.insert(out);
                potential_queue.push(out);
            }
            if let Some(info) = self.pool.get_mut(&guid) {
                apply_set_queue(info, true, space, env);
            }
            potential_queue.push(guid);
        }
        seated
    }

    /// Build the login/logout command queue from the criteria-selected
    /// `potential_queue`, dispatch DB holders, and record the transitions.
    fn build_tick_output(
        &mut self,
        cfg: &BotConfig,
        world: &dyn LoginWorld,
        space: &mut LoginSpace,
        potential_queue: &[u32],
        snapshot: Option<&WorldSnapshot>,
    ) -> TickOutput {
        let mut out = TickOutput::default();
        let mut logins: u32 = 0;
        for &guid in potential_queue {
            let Some(info) = self.pool.get(&guid) else {
                continue;
            };
            // A login is only queued once the bot's holder has actually finished loading. Holders
            // are dispatched further down THIS tick, so a candidate becomes queueable on the next
            // one — the two-tick protocol `dispatch_holders` documents ("on the next tick the
            // holder is `Received` and the candidate can be actually logged in") and which this
            // queue did not previously honour.
            //
            // Requiring `Received` is also what stops a bot being queued twice. The pool marks a
            // queued candidate `Online` optimistically, but the next tick reconciles that against
            // the live online roster — and a bot whose login is still in flight is not on it yet,
            // so it fell back to `OnLoginQueue` and was queued again. The first `perform_login`
            // consumed the holder and the second found nothing: measured as 17 spurious logins for
            // a 20-bot population, every one a duplicate of a login that had already succeeded.
            // A consumed holder leaves the slot `Empty`, so the duplicate cannot pass this gate.
            if info.login_state == LoginState::OnLoginQueue
                && world.holder_state(guid) == HolderState::Received
            {
                out.commands.push(QueuedCommand::Login(guid));
                self.in_flight_logins.insert(guid, 0);
                logins += 1;
                if logins >= cfg.random_bots_max_logins_per_interval {
                    break;
                }
            }
        }
        out.logins = logins;
        space.current_space -= i32::try_from(logins).unwrap_or(i32::MAX);

        let max_logouts: i32 = if space.current_space
            < i32::try_from(cfg.free_room_for_non_spare_bots).unwrap_or(i32::MAX)
        {
            i32::try_from(cfg.free_room_for_non_spare_bots).unwrap_or(i32::MAX)
                - space.current_space
        } else {
            0
        };

        let mut logouts: u32 = 0;
        if max_logouts > 0 {
            for &guid in potential_queue {
                let Some(info) = self.pool.get(&guid) else {
                    continue;
                };
                if info.login_state == LoginState::OnLogoutQueue {
                    if i32::try_from(logouts).unwrap_or(i32::MAX) >= max_logouts {
                        break;
                    }
                    // A bot fighting a battleground is passed over, and the pressure is taken out on
                    // the next candidate instead. Evicting it would empty the match its side is
                    // fighting AND — since this port's battleground holds a logged-out participant's
                    // slot for `MAX_OFFLINE_TIME` before flagging them — stamp
                    // `AT_LOGIN_ADD_BG_DESERTER` on it, locking the bot out of the very queues it
                    // exists to fill. Bounded by construction: the match ends and the bot becomes
                    // evictable again. Only reached for a candidate already selected for logout, so
                    // the cross-map lookup costs nothing on an unpressured server.
                    //
                    // **Deliberately NOT a transcription — the reference does not guard this path.**
                    // `PlayerbotLoginMgr.cpp` contains no `BattleGround` reference at all; upstream's
                    // login manager evicts a mid-match bot without hesitation. The guard is borrowed
                    // from the population manager's teleport/randomize gate and applied here by
                    // maintainer decision (2026-08-03), the same decision already recorded on
                    // `step_bot_lifecycle`'s logout gate.
                    //
                    // upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp
                    // `RandomPlayerbotMgr::ProcessBot(Player*)` `:2295`
                    // (`if (player->InBattleGround()) return false;`).
                    if world.bot_in_battleground(guid) {
                        continue;
                    }
                    // The single owner's gate: operator pins, `.bot always`, a human's groupmate,
                    // a bot a human could see go.
                    if !self.legacy_may_log_out(world, guid, snapshot) {
                        continue;
                    }
                    out.commands.push(QueuedCommand::Logout(guid));
                    Self::schedule_offline(cfg, world, guid);
                    logouts += 1;
                }
            }
        }
        out.logouts = logouts;

        if self.debug {
            world.log_debug(&format!(
                "PlayerbotLoginMgr: Queued to log in: {logins}, out: {logouts}"
            ));
        }

        // Holder dispatch — mirrors `SendHolders(queue)` /
        // `SendHolders(pool)`. The async pattern is preserved: every
        // candidate that will be processed this tick goes through
        // `send_holder` to kick off its DB holder. On the next tick
        // the C++ side will have marked the holder as `Received` and
        // the candidate can be actually logged in.
        self.dispatch_holders(cfg, world, potential_queue);

        // After the queue is built, run `LoginLogoutBots` — in the
        // Rust port that just transitions the candidates and hands
        // the command list back to the caller. The main thread
        // executes `perform_login`/`perform_logout`.
        self.apply_commands(&out.commands);

        out
    }

    /// Port of the C++ `SendHolders` dispatch logic. If
    /// `preload_holders` is true the entire pool is polled; otherwise
    /// only the `potential_queue` is. Respects the
    /// `database_delay_ms` back-off.
    fn dispatch_holders(&self, cfg: &BotConfig, world: &dyn LoginWorld, potential_queue: &[u32]) {
        world.database_ping();

        if cfg.preload_holders {
            for (guid, info) in &self.pool {
                if world.database_delay_ms() > 100 {
                    break;
                }
                Self::maybe_send_holder(world, *guid, info);
            }
        } else {
            for &guid in potential_queue {
                if world.database_delay_ms() > 100 {
                    break;
                }
                if let Some(info) = self.pool.get(&guid) {
                    Self::maybe_send_holder(world, guid, info);
                }
            }
        }
    }

    /// Equivalent of `PlayerLoginInfo::SendHolder` gating + dispatch.
    fn maybe_send_holder(world: &dyn LoginWorld, guid: u32, info: &PlayerLoginInfo) {
        let state = world.holder_state(guid);
        match state {
            HolderState::Sent | HolderState::Received => return,
            HolderState::Empty => {}
        }
        // `SendHolder` returned false for ONLINE / OFFLINE /
        // ON_LOGOUTQUEUE in the C++ version — only ON_LOGINQUEUE
        // candidates actually kicked off a holder.
        if info.login_state != LoginState::OnLoginQueue {
            return;
        }
        // Mirrors `sRandomPlayerbotMgr.GetValue(guid, "logout")` line
        // in the original SendHolder; it was purely for a side-effect
        // of extending the KV entry's TTL, so we reproduce the call.
        let _ = world.random_mgr_get_value(guid, "logout");
        let _ = world.send_holder(info.account, guid);
    }

    /// Apply the command queue to the local pool state. The main
    /// thread's `perform_login`/`perform_logout` dispatch still
    /// happens separately; this is the local-state transition that
    /// mirrors `LoginLogoutBots`.
    fn apply_commands(&mut self, commands: &[QueuedCommand]) {
        for cmd in commands {
            match cmd {
                QueuedCommand::Login(guid) => {
                    if let Some(info) = self.pool.get_mut(guid)
                        && info.login_state == LoginState::OnLoginQueue
                    {
                        info.login_state = LoginState::Online;
                    }
                }
                QueuedCommand::Logout(guid) => {
                    if let Some(info) = self.pool.get_mut(guid)
                        && info.login_state == LoginState::OnLogoutQueue
                    {
                        info.login_state = LoginState::Offline;
                    }
                }
            }
        }
    }
}

/// `PlayerLoginInfo::SetQueue` — the state transition happens against
/// the *candidate*, but the space bookkeeping updates the same
/// `LoginSpace` we're evaluating the criteria against.
fn apply_set_queue(
    info: &mut PlayerLoginInfo,
    is_wanted: bool,
    space: &mut LoginSpace,
    env: &LevelEnv,
) {
    if is_wanted {
        match info.login_state {
            LoginState::Offline => {
                info.login_state = LoginState::OnLoginQueue;
                space.fill_login_space(info, env, FillStep::NextStep);
            }
            LoginState::OnLogoutQueue => {
                info.login_state = LoginState::Online;
                space.fill_login_space(info, env, FillStep::NextStep);
            }
            _ => {}
        }
    } else {
        match info.login_state {
            LoginState::Online => {
                space.empty_login_space(info, env, FillStep::NextStep);
                info.login_state = LoginState::OnLogoutQueue;
            }
            LoginState::OnLoginQueue => {
                space.empty_login_space(info, env, FillStep::NextStep);
                info.login_state = LoginState::Offline;
            }
            _ => {}
        }
    }
}

/// Plumbing to let `match_no_criteria` reach the `LoginWorld`'s KV
/// store without exposing the whole trait to `criteria.rs`.
struct RpbmLookupWorld<'a> {
    world: &'a dyn LoginWorld,
}

impl RpbmLookup for RpbmLookupWorld<'_> {
    fn get_value(&self, guid: u32, key: &str) -> u32 {
        self.world.random_mgr_get_value(guid, key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::MockLoginWorld;

    fn cfg_with_defaults() -> BotConfig {
        let mut cfg = BotConfig {
            random_bots_max_logins_per_interval: 10,
            free_room_for_non_spare_bots: 0,
            random_bot_min_level: 1,
            sync_level_max_above: 5,
            login_bots_near_player_range: 25,
            default_login_criteria: vec!["maxbots".into()],
            login_criteria: vec![vec!["online".into()]],
            ..Default::default()
        };
        *cfg.class_race_probability
            .get_mut(1)
            .and_then(|r| r.get_mut(1))
            .expect("in range") = 100;
        cfg.class_race_probability_total = 100;
        for lvl in 1..=80 {
            if let Some(p) = cfg.level_probability.get_mut(lvl) {
                *p = 100;
            }
        }
        cfg
    }

    fn mk_row(guid: u32, level: u32, is_online: bool) -> BotCandidateInfo {
        BotCandidateInfo {
            account_id: 1,
            guid,
            race: 1,
            cls: 1,
            level,
            is_online,
            total_played_time: 100,
            map_id: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            o: 0.0,
            guild_id: 0,
            group_id: 0,
            priority: false,
        }
    }

    #[test]
    fn tick_without_pool_is_noop() {
        let mut mgr = LoginManager::new();
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(10);
        world.set_world_max_level(80);
        let out = mgr.tick(&cfg_with_defaults(), &world, &[]);
        assert!(out.commands.is_empty());
        assert!(!mgr.pool_loaded());
    }

    #[test]
    fn reconcile_refills_after_bots_drain_out_of_world() {
        // Population-drain regression. The pool remembers two bots as online (the manager logged them
        // in earlier), but the world's live roster says NEITHER is online any more — the random-
        // population manager logged them out on their in-world timer without touching this pool. The
        // UpdateOnlineBots reconcile must notice and re-queue both for login; without it the pool would
        // stay "all online", `current_space` would sit at zero, and the manager would refill nobody —
        // the population draining to zero and never recovering (observed on prod at 0 bots).
        let mut mgr = LoginManager::new();
        let cfg = cfg_with_defaults();
        mgr.load_pool(&[mk_row(1, 10, true), mk_row(2, 11, true)], &cfg);
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(5);
        world.set_world_max_level(80);
        world.set_online_bots(vec![]); // both timed out — nobody actually online

        // The re-queue still happens; it just takes the tick after the holders arrive, because a
        // login is not queued until its holder is `Received` (upstream's
        // `PlayerLoginInfo::LoginBot`). The property under test — that a drained pool refills at
        // all — is unchanged, and is what the prod outage above was about.
        prime_holders(&mut mgr, &cfg, &world, &[1, 2]);
        let out = mgr.tick(&cfg, &world, &[]);
        let logins: Vec<u32> = out
            .commands
            .iter()
            .filter_map(|c| match c {
                QueuedCommand::Login(g) => Some(*g),
                QueuedCommand::Logout(_) => None,
            })
            .collect();
        assert!(
            logins.contains(&1) && logins.contains(&2),
            "both drained bots must be re-queued for login, got {logins:?}"
        );
    }

    #[test]
    fn load_pool_populates_state() {
        let mut mgr = LoginManager::new();
        let rows = vec![mk_row(1, 10, false), mk_row(2, 20, true)];
        mgr.load_pool(&rows, &cfg_with_defaults());
        assert_eq!(mgr.pool.len(), 2);
        assert_eq!(
            mgr.pool.get(&1).map(|p| p.login_state),
            Some(LoginState::Offline)
        );
        assert_eq!(
            mgr.pool.get(&2).map(|p| p.login_state),
            Some(LoginState::Online)
        );
    }

    /// Runs the holder-dispatch tick and marks every dispatched holder `Received`, so the NEXT
    /// tick is the one that queues logins.
    ///
    /// Exists because a login is only queued once its holder has arrived — upstream's
    /// `PlayerLoginInfo::LoginBot` returns false on `holderState != HOLDER_RECEIVED`. A test that
    /// asserts against the very first tick is asserting the port's old, divergent behaviour.
    fn prime_holders(
        mgr: &mut LoginManager,
        cfg: &BotConfig,
        world: &MockLoginWorld,
        guids: &[u32],
    ) {
        let _ = mgr.tick(cfg, world, &[]);
        for &guid in guids {
            world.set_holder_state(guid, HolderState::Received);
        }
    }

    #[test]
    fn a_login_is_queued_only_once_its_holder_has_arrived() {
        let mut mgr = LoginManager::new();
        let cfg = cfg_with_defaults();
        mgr.load_pool(&[mk_row(1, 10, false), mk_row(2, 11, false)], &cfg);

        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(10);
        world.set_world_max_level(80);

        // First tick: the candidates are selected and their holders dispatched, but nothing is
        // queued yet — the holders have not arrived. This test previously asserted the opposite
        // (two Login commands on the first tick), which was the port diverging from the reference:
        // `PlayerLoginInfo::LoginBot` refuses outright with
        // `if (holderState != HolderState::HOLDER_RECEIVED) return false;`.
        let out = mgr.tick(&cfg, &world, &[]);
        assert!(
            out.commands.is_empty(),
            "no login may be queued before its holder is Received: {:?}",
            out.commands
        );
        assert_eq!(
            world.holder_state(1),
            HolderState::Sent,
            "but the holder must have been dispatched"
        );
        assert_eq!(world.holder_state(2), HolderState::Sent);

        // Second tick, holders now loaded: both are queued, and only now does the pool mark them
        // Online.
        world.set_holder_state(1, HolderState::Received);
        world.set_holder_state(2, HolderState::Received);
        let out = mgr.tick(&cfg, &world, &[]);
        assert_eq!(out.commands.len(), 2);
        assert!(out.commands.contains(&QueuedCommand::Login(1)));
        assert!(out.commands.contains(&QueuedCommand::Login(2)));
        assert_eq!(
            mgr.pool.get(&1).map(|p| p.login_state),
            Some(LoginState::Online)
        );
        assert_eq!(
            mgr.pool.get(&2).map(|p| p.login_state),
            Some(LoginState::Online)
        );
    }

    #[test]
    fn max_logins_per_interval_is_enforced() {
        let mut mgr = LoginManager::new();
        let mut cfg = cfg_with_defaults();
        cfg.random_bots_max_logins_per_interval = 2;
        mgr.load_pool(
            &[
                mk_row(1, 10, false),
                mk_row(2, 11, false),
                mk_row(3, 12, false),
                mk_row(4, 13, false),
            ],
            &cfg,
        );
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(20);
        world.set_world_max_level(80);

        prime_holders(&mut mgr, &cfg, &world, &[1, 2, 3, 4]);
        let out = mgr.tick(&cfg, &world, &[]);
        assert_eq!(out.logins, 2);
        assert_eq!(out.commands.len(), 2);
    }

    #[test]
    fn cap_hit_stops_further_logins() {
        let mut mgr = LoginManager::new();
        let cfg = cfg_with_defaults();
        mgr.load_pool(
            &[
                mk_row(1, 10, false),
                mk_row(2, 11, false),
                mk_row(3, 12, false),
            ],
            &cfg,
        );
        let world = MockLoginWorld::new();
        // Cap of 1 — only one login should be queued.
        world.set_max_online_bot_count(1);
        world.set_world_max_level(80);
        prime_holders(&mut mgr, &cfg, &world, &[1, 2, 3]);
        let out = mgr.tick(&cfg, &world, &[]);
        assert_eq!(out.commands.len(), 1);
    }

    /// Silvermoon's priority list: a priority bot that is offline takes the seat of the
    /// lowest-level online bot off the list, and nobody on the list is logged out to make room.
    #[test]
    fn a_priority_bot_takes_the_seat_of_the_lowest_level_bot_off_the_list() {
        let mut mgr = LoginManager::new();
        let mut cfg = cfg_with_defaults();
        cfg.free_room_for_non_spare_bots = 1;
        let mut listed = mk_row(3, 30, false);
        listed.priority = true;
        let mut seated = mk_row(4, 2, true);
        seated.priority = true;
        mgr.load_pool(
            &[mk_row(1, 5, true), mk_row(2, 40, true), listed, seated],
            &cfg,
        );
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(3);
        world.set_world_max_level(80);
        world.set_online_bots(vec![1, 2, 4]);

        // Full: the level-5 bot off the list goes, and the priority bot's holder is sent.
        let out = mgr.tick(&cfg, &world, &[]);
        assert_eq!(out.commands, vec![QueuedCommand::Logout(1)]);
        assert_eq!(world.holder_state(3), HolderState::Sent);

        // Next tick, with the seat free and the holder in: the priority bot logs in, and the
        // level-40 bot off the list keeps its seat.
        world.set_online_bots(vec![2, 4]);
        world.set_holder_state(3, HolderState::Received);
        let out = mgr.tick(&cfg, &world, &[]);
        assert_eq!(out.commands, vec![QueuedCommand::Login(3)]);
    }

    #[test]
    fn second_tick_queues_online_bots_for_logout_when_cap_drops() {
        let mut mgr = LoginManager::new();
        let mut cfg = cfg_with_defaults();
        cfg.free_room_for_non_spare_bots = 1;
        // Start with 2 bots online, then drop the cap so one of them
        // must be logged out.
        mgr.load_pool(&[mk_row(1, 10, true), mk_row(2, 11, true)], &cfg);
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(1);
        world.set_world_max_level(80);
        // Both bots are genuinely online in the world (the reconcile reads this).
        world.set_online_bots(vec![1, 2]);

        let out = mgr.tick(&cfg, &world, &[]);
        // Exactly one of them must be logged out — the other stays
        // online to satisfy the cap.
        assert_eq!(
            out.commands
                .iter()
                .filter(|c| matches!(c, QueuedCommand::Logout(_)))
                .count(),
            1
        );
    }

    /// Population pressure must never evict a bot out of a running battleground: this port's
    /// battleground holds a logged-out participant's slot and then stamps the deserter bit on them.
    /// The pressure is real, so the manager evicts a bot that is NOT in a match instead — bot 2
    /// here, whichever order the candidate queue happens to be in.
    ///
    /// An upstream bug fixed here (`UPSTREAM_BUGS` U127): `PlayerbotLoginMgr.cpp` has no `BattleGround` reference at
    /// all. See `LoginWorld::bot_in_battleground`.
    #[test]
    fn population_pressure_evicts_a_bot_outside_the_battleground_instead() {
        let mut mgr = LoginManager::new();
        let mut cfg = cfg_with_defaults();
        cfg.free_room_for_non_spare_bots = 1;
        mgr.load_pool(
            &[
                mk_row(1, 10, true),
                mk_row(2, 11, true),
                mk_row(3, 12, true),
            ],
            &cfg,
        );
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(1);
        world.set_world_max_level(80);
        world.set_online_bots(vec![1, 2, 3]);
        world.set_in_battleground(1); // bot 1 is mid-match

        let out = mgr.tick(&cfg, &world, &[]);
        let logouts: Vec<u32> = out
            .commands
            .iter()
            .filter_map(|c| match c {
                QueuedCommand::Logout(g) => Some(*g),
                QueuedCommand::Login(_) => None,
            })
            .collect();
        assert!(
            !logouts.contains(&1),
            "the bot in the battleground must never be evicted, got {logouts:?}"
        );
        assert!(
            !logouts.is_empty(),
            "the pressure must still be relieved by evicting a bot that is not mid-match"
        );
    }

    /// When every candidate for eviction is inside a battleground, nobody is evicted — the manager
    /// runs over its ceiling for the rest of the match rather than deserting anyone.
    #[test]
    fn population_pressure_evicts_nobody_when_all_candidates_are_mid_match() {
        let mut mgr = LoginManager::new();
        let mut cfg = cfg_with_defaults();
        cfg.free_room_for_non_spare_bots = 1;
        mgr.load_pool(&[mk_row(1, 10, true), mk_row(2, 11, true)], &cfg);
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(1);
        world.set_world_max_level(80);
        world.set_online_bots(vec![1, 2]);
        world.set_in_battleground(1);
        world.set_in_battleground(2);

        let out = mgr.tick(&cfg, &world, &[]);
        assert_eq!(
            out.logouts, 0,
            "no bot may be evicted out of a running battleground, got {:?}",
            out.commands
        );
        assert!(
            !out.commands
                .iter()
                .any(|c| matches!(c, QueuedCommand::Logout(_))),
            "no logout command may be queued, got {:?}",
            out.commands
        );
    }

    #[test]
    fn debug_flag_emits_log_lines() {
        let mut mgr = LoginManager::new();
        mgr.debug = true;
        let cfg = cfg_with_defaults();
        mgr.load_pool(&[mk_row(1, 10, false)], &cfg);
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(5);
        world.set_world_max_level(80);

        mgr.tick(&cfg, &world, &[]);
        let events = world.events();
        let debug_lines: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                playerbot_world::MockLoginEvent::Debug(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert!(!debug_lines.is_empty());
        assert!(debug_lines.iter().any(|l| l.contains("Initial space")));
        assert!(debug_lines.iter().any(|l| l.contains("Queued to log in")));
    }

    /// The upstream criteria path passes the same single-owner gate as the population model: an
    /// operator-pinned bot (`.bot add`) and a `.bot always` bot are passed over by population
    /// pressure, and the pressure is taken out on a free bot instead.
    #[test]
    fn population_pressure_never_evicts_a_pinned_or_always_bot() {
        let mut mgr = LoginManager::new();
        let mut cfg = cfg_with_defaults();
        cfg.free_room_for_non_spare_bots = 1;
        mgr.load_pool(
            &[
                mk_row(1, 10, true),
                mk_row(2, 11, true),
                mk_row(3, 12, true),
                mk_row(4, 13, true),
            ],
            &cfg,
        );
        mgr.set_pinned(1, true);
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(1);
        world.set_world_max_level(80);
        world.set_online_bots(vec![1, 2, 3, 4]);
        world.set_value(2, "always", 1);

        let out = mgr.tick(&cfg, &world, &[]);
        let logouts: Vec<u32> = out
            .commands
            .iter()
            .filter_map(|c| match c {
                QueuedCommand::Logout(g) => Some(*g),
                QueuedCommand::Login(_) => None,
            })
            .collect();
        // Bots 1-3 are selected for logout (4 keeps the one slot); 1 and 2 are protected.
        assert_eq!(logouts, vec![3], "only the free bot goes");
    }

    /// A logout from the single owner starts `randomBotTimedOffline`'s offline cooldown (the
    /// `logout` KV), which the random-bot manager used to write on ITS logout — gone now.
    #[test]
    fn a_logout_starts_the_timed_offline_cooldown() {
        let mut mgr = LoginManager::new();
        let mut cfg = cfg_with_defaults();
        cfg.free_room_for_non_spare_bots = 1;
        cfg.random_bot_timed_offline = true;
        mgr.load_pool(&[mk_row(1, 10, true), mk_row(2, 11, true)], &cfg);
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(1);
        world.set_world_max_level(80);
        world.set_online_bots(vec![1, 2]);

        let out = mgr.tick(&cfg, &world, &[]);
        assert_eq!(out.logouts, 1);
        assert!(
            world.events().iter().any(|e| matches!(
                e,
                playerbot_world::MockLoginEvent::SetValue { key, value: 1, .. } if key == "logout"
            )),
            "{:?}",
            world.events()
        );
    }

    /// Upstream mode (`[playerbots.population].enabled = false`) with
    /// `[playerbots.login].with_player`: the moment no real player is online, nobody logs in and
    /// every free bot logs out — the `botsAllowedInWorld` drain, now in the single owner.
    #[test]
    fn with_player_drains_the_world_when_nobody_is_online() {
        let mut mgr = LoginManager::new();
        let mut cfg = cfg_with_defaults();
        cfg.population.enabled = false;
        cfg.random_bot_login_with_player = true;
        mgr.load_pool(
            &[
                mk_row(1, 10, true),
                mk_row(2, 11, true),
                mk_row(3, 12, false),
            ],
            &cfg,
        );
        mgr.set_pinned(2, true);
        let world = MockLoginWorld::new();
        world.set_max_online_bot_count(10);
        world.set_world_max_level(80);
        let snapshot = WorldSnapshot {
            bots: vec![
                BotView {
                    guid: 1,
                    ..BotView::default()
                },
                BotView {
                    guid: 2,
                    ..BotView::default()
                },
            ],
            ..WorldSnapshot::default()
        };
        let out = mgr.tick_snapshot(&cfg, &world, &snapshot);
        assert_eq!(out.commands, vec![QueuedCommand::Logout(1)]);
    }
}
