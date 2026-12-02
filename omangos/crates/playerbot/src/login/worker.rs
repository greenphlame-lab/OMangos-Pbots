//! Background login worker thread.
//!
//! Owns a [`LoginManager`] and an `Arc<dyn LoginWorld>` handle, driven
//! by messages from the main thread over an `mpsc::channel`. The main
//! thread sends `WorkerRequest::Tick` once per world-tick with the
//! current real-player snapshot; the worker executes
//! `LoginManager::tick` against its own `LoginWorld` (taking care to
//! refresh the candidate pool on the first tick) and sends back a
//! `TickOutput` the main thread drains into
//! `perform_login`/`perform_logout` calls.
//!
//! The worker lifecycle is:
//!
//! 1. `LoginWorkerHandle::spawn(world)` — creates channels, clones the
//!    `Arc<dyn LoginWorld>`, spawns the thread.
//! 2. Worker loop blocks on `recv()` until a request arrives.
//! 3. On `Tick`: refresh pool if needed, call `LoginManager::tick`, send
//!    the `TickOutput` back.
//! 4. On `ToggleDebug`: flip `manager.debug`.
//! 5. On `Shutdown` (or channel closed): break out of the loop.
//!
//! All mutable state is local to the worker thread — the main thread
//! only sees immutable snapshots via the channels.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use playerbot_world::LoginWorld;

use crate::config;
use crate::login::manager::{LoginManager, QueuedCommand, TickOutput};
use crate::login::population::WorldSnapshot;
use crate::login::space::RealPlayerSummary;

/// One message sent from the main thread to the worker.
#[derive(Debug)]
pub enum WorkerRequest {
    /// Drive one `LoginManager::tick` against the enclosed real-player
    /// snapshot.
    Tick(Vec<RealPlayerSummary>),
    /// Drive one `LoginManager::tick_snapshot` against a full world snapshot (every online human
    /// and bot) — the production tick, which runs the population model when it is enabled.
    Snapshot(WorldSnapshot),
    /// Pin a bot online (`true`: an operator's `.bot add` / `.bot always`) or release it
    /// (`.bot remove`), so population pressure never logs a pinned bot out.
    Pin { guid: u32, pinned: bool },
    /// A human's group lacks a role no online bot could fill: log in a fitting bot near them
    /// (design D26 "spawn on demand"), stamped with the wall clock (unix seconds).
    Need {
        order: playerbot_world::GroupNeedOrder,
        now_s: u64,
    },
    /// Flip the debug log flag (matches the legacy C++
    /// `ToggleDebug` chat command).
    ToggleDebug,
    /// Stop the worker. The thread exits as soon as it pops this
    /// message.
    Shutdown,
}

/// Handle the main thread uses to talk to the spawned worker. Wraps
/// the request channel, the response channel, and the worker's
/// `JoinHandle` — `Drop` sends a `Shutdown` and joins the thread.
///
/// The handle also stores a shared `Arc<dyn LoginWorld>` so the main
/// thread can dispatch `perform_login`/`perform_logout` commands via
/// [`dispatch_commands`](LoginWorkerHandle::dispatch_commands) without
/// re-wrapping the vtable.
pub struct LoginWorkerHandle {
    tx: Sender<WorkerRequest>,
    rx: Receiver<TickOutput>,
    world: Arc<dyn LoginWorld>,
    thread: Option<JoinHandle<()>>,
}

impl LoginWorkerHandle {
    /// Spawn the worker thread. The worker owns its own `LoginManager`
    /// (seeded from `LoginWorld::query_candidates` on the first tick).
    /// The returned handle lets the main thread post requests and drain
    /// responses.
    ///
    /// # Panics
    /// Panics if the OS refuses to spawn the worker thread.
    #[must_use]
    pub fn spawn(world: Arc<dyn LoginWorld>) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<WorkerRequest>();
        let (resp_tx, resp_rx) = mpsc::channel::<TickOutput>();

        let worker_world = Arc::clone(&world);
        let thread = thread::Builder::new()
            .name("playerbot-login".into())
            .spawn(move || {
                worker_loop(&*worker_world, &req_rx, &resp_tx);
            })
            .expect("failed to spawn playerbot login worker");

        Self {
            tx: req_tx,
            rx: resp_rx,
            world,
            thread: Some(thread),
        }
    }

    /// Send a `Tick` request to the worker. Returns `false` if the
    /// worker has exited (the channel is closed).
    #[must_use]
    pub fn send_tick(&self, real_players: Vec<RealPlayerSummary>) -> bool {
        self.tx.send(WorkerRequest::Tick(real_players)).is_ok()
    }

    /// Send a full world snapshot for one tick (the production path). Returns `false` if the
    /// worker has exited.
    #[must_use]
    pub fn send_snapshot(&self, snapshot: WorldSnapshot) -> bool {
        self.tx.send(WorkerRequest::Snapshot(snapshot)).is_ok()
    }

    /// Pin `guid` online or release it (see [`WorkerRequest::Pin`]). Returns `false` if the worker
    /// has exited.
    #[must_use]
    pub fn pin(&self, guid: u32, pinned: bool) -> bool {
        self.tx.send(WorkerRequest::Pin { guid, pinned }).is_ok()
    }

    /// Ask for a bot to be logged in for `order` (see [`WorkerRequest::Need`]). Returns `false` if
    /// the worker has exited.
    #[must_use]
    pub fn need(&self, order: playerbot_world::GroupNeedOrder, now_s: u64) -> bool {
        self.tx.send(WorkerRequest::Need { order, now_s }).is_ok()
    }

    /// Send a `ToggleDebug` request to the worker. Returns `false` if
    /// the worker has exited.
    #[must_use]
    pub fn toggle_debug(&self) -> bool {
        self.tx.send(WorkerRequest::ToggleDebug).is_ok()
    }

    /// Block until the next `TickOutput` arrives. Used by tests that
    /// need deterministic sequencing; production code uses
    /// [`drain_tick_output`](LoginWorkerHandle::drain_tick_output).
    #[cfg(test)]
    #[must_use]
    pub fn recv_tick(&self) -> Option<TickOutput> {
        self.rx.recv().ok()
    }

    /// Drain any ready `TickOutput` messages without blocking. Each
    /// returned entry's commands should be dispatched on the main
    /// thread via [`dispatch_commands`](LoginWorkerHandle::dispatch_commands).
    #[must_use]
    pub fn drain_tick_output(&self) -> Vec<TickOutput> {
        let mut out = Vec::new();
        while let Ok(msg) = self.rx.try_recv() {
            out.push(msg);
        }
        out
    }

    /// Log one specific bot in immediately, on demand (the `.bot add` path), bypassing the
    /// population manager's count/criteria gating. Runs `perform_login` directly on the stored
    /// `LoginWorld` — sound here on the manager thread, the same place
    /// [`dispatch_commands`](LoginWorkerHandle::dispatch_commands) runs it. Returns whether the
    /// login succeeded. upstream: `.bot add <name>`.
    #[must_use]
    pub fn force_login(&self, guid: u32) -> bool {
        let _ = self.pin(guid, true);
        self.world.perform_login(guid)
    }

    /// Log a character of `account` in as a bot now, outside the random-bot pool: an always-online
    /// character its owner is not playing. Loads its holder first (the pool's holders are only
    /// loaded for pool candidates), then logs it in on the stored `LoginWorld`, on the manager
    /// thread like [`force_login`](Self::force_login). It is not pinned: the login manager only
    /// ever logs out the pool, so nothing but its owner's login or `.bot always` takes it out.
    /// Returns whether the login succeeded. upstream: `RandomPlayerbotMgr`'s always-online login
    /// (`AiPlayerbot.ToggleAlwaysOnlineChars`).
    #[must_use]
    pub fn login_character(&self, account: u32, guid: u32) -> bool {
        if self.world.holder_state(guid) == playerbot_world::HolderState::Empty {
            let _ = self.world.send_holder(account, guid);
        }
        self.world.perform_login(guid)
    }

    /// Log one specific bot out immediately, on demand (the `.bot remove` path). Runs
    /// `perform_logout` directly on the stored `LoginWorld`, on the manager thread like
    /// [`dispatch_commands`](LoginWorkerHandle::dispatch_commands). Returns whether the logout
    /// succeeded. upstream: `.bot remove <name>`.
    #[must_use]
    pub fn force_logout(&self, guid: u32) -> bool {
        let _ = self.pin(guid, false);
        self.world.perform_logout(guid)
    }

    /// Main-thread dispatch of a single [`TickOutput`]. Runs the actual
    /// `perform_login`/`perform_logout` via the stored `LoginWorld`.
    pub fn dispatch_commands(&self, output: &TickOutput) {
        for cmd in &output.commands {
            match *cmd {
                QueuedCommand::Login(guid) => {
                    let _ = self
                        .world
                        .perform_login_at(guid, output.spots.get(&guid).copied());
                }
                QueuedCommand::Logout(guid) => {
                    let _ = self.world.perform_logout(guid);
                }
            }
        }
        for &(guid, spot) in &output.relocations {
            let _ = self.world.relocate_bot(guid, spot);
        }
    }
}

impl Drop for LoginWorkerHandle {
    fn drop(&mut self) {
        // Best-effort: send shutdown. If the receiver is already gone
        // the worker has exited on its own.
        let _ = self.tx.send(WorkerRequest::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Core loop run by the worker thread. Exits on `Shutdown` or when the
/// request channel closes. The first `Tick` seeds the candidate pool
/// from a fresh `query_candidates` call; subsequent ticks reuse the
/// in-memory pool (the legacy C++ manager only re-queried at startup).
fn worker_loop(
    world: &dyn LoginWorld,
    req_rx: &Receiver<WorkerRequest>,
    resp_tx: &Sender<TickOutput>,
) {
    let mut manager = LoginManager::new();

    while let Ok(msg) = req_rx.recv() {
        match msg {
            WorkerRequest::Tick(real_players) => {
                let cfg = config::get();
                if !manager.pool_loaded() {
                    let rows = world.query_candidates(&cfg.random_bot_account_prefix);
                    manager.load_pool(&rows, &cfg);
                }
                let out = manager.tick(&cfg, world, &real_players);
                if resp_tx.send(out).is_err() {
                    // Main thread dropped the receiver — shut down.
                    break;
                }
            }
            WorkerRequest::Snapshot(snapshot) => {
                let cfg = config::get();
                if !manager.pool_loaded() {
                    let rows = world.query_candidates(&cfg.random_bot_account_prefix);
                    manager.load_pool(&rows, &cfg);
                }
                let out = manager.tick_snapshot(&cfg, world, &snapshot);
                if resp_tx.send(out).is_err() {
                    break;
                }
            }
            WorkerRequest::Pin { guid, pinned } => manager.set_pinned(guid, pinned),
            WorkerRequest::Need { order, now_s } => manager.add_need(order, now_s),
            WorkerRequest::ToggleDebug => {
                manager.debug = !manager.debug;
            }
            WorkerRequest::Shutdown => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TEST_LOCK;
    use playerbot_world::{BotCandidateInfo, MockLoginEvent, MockLoginWorld};

    fn install_cfg() {
        let cfg = crate::config::typed::BotConfig {
            random_bot_account_prefix: "rndbot".into(),
            random_bots_max_logins_per_interval: 10,
            free_room_for_non_spare_bots: 0,
            random_bot_min_level: 1,
            sync_level_max_above: 5,
            default_login_criteria: vec!["maxbots".into()],
            login_criteria: vec![vec!["online".into()]],
            ..Default::default()
        };
        crate::config::install(cfg);
    }

    fn mk_candidate(guid: u32, level: u32) -> BotCandidateInfo {
        BotCandidateInfo {
            account_id: 1,
            guid,
            race: 1,
            cls: 1,
            level,
            is_online: false,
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
    fn worker_processes_tick_and_returns_commands() {
        let _g = TEST_LOCK.lock();
        install_cfg();

        let mock = Arc::new(MockLoginWorld::new());
        mock.set_max_online_bot_count(10);
        mock.set_world_max_level(80);
        mock.set_candidates(vec![mk_candidate(42, 10)]);

        let handle = LoginWorkerHandle::spawn(mock.clone());
        // First tick dispatches the holder and queues nothing — a login is only queued once its
        // holder is `Received` (upstream's `PlayerLoginInfo::LoginBot`). Mark it arrived, then the
        // second tick carries the command this test is about.
        assert!(handle.send_tick(Vec::new()), "live worker accepts the tick");
        let primer = handle.recv_tick().expect("tick output");
        assert!(
            primer.commands.is_empty(),
            "nothing may be queued before the holder arrives: {:?}",
            primer.commands
        );
        mock.set_holder_state(42, playerbot_world::HolderState::Received);

        assert!(handle.send_tick(Vec::new()), "live worker accepts the tick");
        let out = handle.recv_tick().expect("tick output");
        assert_eq!(out.commands.len(), 1);
        assert!(matches!(
            out.commands.first(),
            Some(QueuedCommand::Login(42))
        ));

        // Dispatch — should call perform_login on the mock.
        handle.dispatch_commands(&out);
        drop(handle);
        let events = mock.events();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, MockLoginEvent::PerformLogin(42))),
            "expected perform_login(42) event"
        );
    }

    #[test]
    fn worker_exits_on_shutdown_message() {
        let _g = TEST_LOCK.lock();
        install_cfg();

        let mock = Arc::new(MockLoginWorld::new());
        mock.set_max_online_bot_count(5);
        mock.set_world_max_level(80);
        let handle = LoginWorkerHandle::spawn(mock);
        // Drop without sending a tick should still cleanly join.
        drop(handle);
    }

    #[test]
    fn worker_toggle_debug_emits_log_lines() {
        let _g = TEST_LOCK.lock();
        install_cfg();

        let mock = Arc::new(MockLoginWorld::new());
        mock.set_max_online_bot_count(5);
        mock.set_world_max_level(80);
        mock.set_candidates(vec![mk_candidate(1, 10)]);

        let handle = LoginWorkerHandle::spawn(mock.clone());
        assert!(handle.toggle_debug());
        assert!(handle.send_tick(Vec::new()), "live worker accepts the tick");
        let _ = handle.recv_tick().expect("tick output");
        drop(handle);

        // With debug on, the tick should have produced at least one
        // `Debug` event.
        let events = mock.events();
        assert!(
            events.iter().any(|e| matches!(e, MockLoginEvent::Debug(_))),
            "expected a Debug event after toggling debug"
        );
    }

    /// The production tick: a world snapshot runs the population model, and the dispatch hands
    /// each login its spot so the bot enters the world there.
    #[test]
    fn a_snapshot_tick_logs_bots_in_at_their_spots() {
        let _g = TEST_LOCK.lock();
        let mut cfg = crate::config::typed::BotConfig {
            random_bot_account_prefix: "rndbot".into(),
            random_bots_max_logins_per_interval: 10,
            ..Default::default()
        };
        cfg.population.per_human = 1;
        crate::config::install(cfg);

        let mock = Arc::new(MockLoginWorld::new());
        mock.set_max_online_bot_count(10);
        mock.set_world_max_level(60);
        mock.set_candidates(vec![mk_candidate(42, 20)]);
        mock.set_holder_state(42, playerbot_world::HolderState::Received);
        let at = playerbot_world::LoginSpot {
            map_id: 0,
            x: -10_100.0,
            y: 1_000.0,
            z: 30.0,
            orientation: 0.0,
        };
        mock.set_wild_spots(vec![playerbot_world::WildSpot {
            level: 20,
            spot: at,
        }]);

        let handle = LoginWorkerHandle::spawn(mock.clone());
        let snapshot = WorldSnapshot {
            humans: vec![crate::login::population::HumanView {
                guid: 900,
                map_id: 0,
                x: -10_500.0,
                y: 1_000.0,
                race: 1,
                level: 20,
                ..Default::default()
            }],
            bots: Vec::new(),
            now_s: 100,
        };
        assert!(handle.send_snapshot(snapshot));
        let out = handle.recv_tick().expect("tick output");
        handle.dispatch_commands(&out);
        drop(handle);
        assert!(
            mock.events()
                .iter()
                .any(|e| matches!(e, MockLoginEvent::PerformLoginAt(42, spot) if *spot == at)),
            "{:?}",
            mock.events()
        );
    }
}
