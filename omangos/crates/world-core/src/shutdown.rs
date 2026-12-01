//! Timed server shutdown / restart with a player-facing countdown.
//!
//! upstream: `World::ShutdownServ` / `ShutdownMsg` / `ShutdownCancel` (classic/src/game/World/World.cpp).
//!
//! A countdown broadcasts `SMSG_SERVER_MESSAGE` to every in-world player on upstream's
//! decreasing-interval cadence (frequent near the end, sparse far out), then flips the process
//! shutdown signal when the timer reaches zero. The whole countdown is one task driven by a
//! [`CancellationToken`]; a cancel drops it cleanly (no orphaned task, no double-fire) and announces
//! the cancellation. The schedule is owned by a single task and talks to the rest of the server
//! through the [`WorldHandle`] broadcast and the `watch` stop signal — no shared mutable state.

use std::time::Duration;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::world::WorldHandle;

/// The cadence rules, as `(below_remaining, step)`: a notice fires at remaining `R` when
/// `R < below_remaining && R % step == 0`. The rules overlap (every `R` satisfies the first rule
/// whose band it falls in), exactly as upstream's chained `||` checks. The 0–15s window is a separate
/// per-second rule. upstream: the `m_ShutdownTimer < N && m_ShutdownTimer % step == 0` ladder of
/// `World::ShutdownMsg`.
const CADENCE: &[(i64, i64)] = &[
    (5 * 60, 15),          // < 5 min: every 15 s
    (15 * 60, 60),         // < 15 min: every 1 min
    (30 * 60, 5 * 60),     // < 30 min: every 5 min
    (12 * 3600, 3600),     // < 12 h: every 1 h
    (i64::MAX, 12 * 3600), // >= 12 h: every 12 h
];

/// At or below this many seconds remaining, a notice fires every second. upstream: the
/// `m_ShutdownTimer <= 15` arm of `World::ShutdownMsg`.
const PER_SECOND_AT_OR_BELOW: i64 = 15;

/// Whether upstream's `ShutdownMsg` would broadcast at exactly `remaining` seconds left. upstream: the
/// chained threshold checks of `World::ShutdownMsg`.
#[must_use]
pub fn is_notice(remaining: i64) -> bool {
    if remaining < 0 {
        return false;
    }
    if remaining <= PER_SECOND_AT_OR_BELOW {
        return true;
    }
    CADENCE
        .iter()
        .any(|&(below, step)| remaining < below && remaining % step == 0)
}

/// Returns the next (strictly smaller) remaining-time, in seconds, at which a shutdown notice should
/// fire — or `None` once the timer is spent. Stepping by these values reproduces upstream's
/// per-second `ShutdownMsg` check without waking every second: the returned value is the largest
/// `n` in `0..remaining` with [`is_notice(n)`] true (and `0` always qualifies — the final shutdown).
/// upstream: the threshold ladder of `World::ShutdownMsg`.
#[must_use]
pub fn next_notice(remaining: i64) -> Option<i64> {
    if remaining <= 0 {
        return None;
    }
    // Within / just above the per-second window every integer second is a notice.
    if remaining <= PER_SECOND_AT_OR_BELOW + 1 {
        return Some(remaining - 1);
    }
    // The next notice is the largest cadence-aligned value strictly below `remaining`. Each band
    // contributes its largest multiple of `step` that is `< remaining` and `< below`; the answer is
    // the max of those (and the per-second window's top, 15). upstream's overlapping `||` rules.
    let mut best = PER_SECOND_AT_OR_BELOW;
    for &(below, step) in CADENCE {
        // The largest multiple of `step` strictly below both `remaining` and `below`.
        let ceil = remaining.min(below);
        let candidate = (ceil - 1) / step * step;
        if candidate < remaining {
            best = best.max(candidate);
        }
    }
    Some(best)
}

/// Formats a remaining-seconds count the way upstream's `secsToTimeString` does for the notice text:
/// the non-zero units, largest first — `"1 Hour(s) 5 Minute(s) 5 Second(s)."`, `"30 Second(s)."`.
///
/// The separators are upstream's and are deliberately not tidied, because this string goes out on
/// the wire in `SMSG_SERVER_MESSAGE`: each unit is emitted with a TRAILING space and the seconds
/// unit terminates with a PERIOD. A whole number of hours therefore ends in a dangling space and
/// prints no seconds at all (`"2 Hour(s) "`), while anything reaching the seconds branch ends in
/// `.`. A non-positive input is not clamped either — upstream takes modulos of the negative, and
/// Rust's `%` and `/` truncate toward zero exactly as C's do.
///
/// This is the LONG form (`shortText = false`), which is what both callers want:
/// `World::ShutdownMsg`'s `secsToTimeString(m_ShutdownTimer)` (`World.cpp:2259`) and `.server info`'s
/// `secsToTimeString(sWorld.GetUptime())` (`Level0.cpp:94`) both take the default. Callers wanting
/// `shortText = true` (`1d5h3m2s`) want
/// [`crate::world::gm_readouts::secs_to_time_string_short`] instead — they are different renderers,
/// not variants of one.
///
/// upstream: classic/src/shared/Util/Util.cpp `secsToTimeString` (:211-232)
#[must_use]
pub fn secs_to_time_string(total: i64) -> String {
    use std::fmt::Write as _;

    let seconds = total % 60;
    let minutes = total % 3_600 / 60;
    let hours = total % 86_400 / 3_600;
    let days = total / 86_400;
    let mut out = String::new();
    if days != 0 {
        let _ = write!(out, "{days} Day(s) ");
    }
    if hours != 0 {
        let _ = write!(out, "{hours} Hour(s) ");
    }
    if minutes != 0 {
        let _ = write!(out, "{minutes} Minute(s) ");
    }
    if seconds != 0 || (days == 0 && hours == 0 && minutes == 0) {
        let _ = write!(out, "{seconds} Second(s).");
    }
    out
}

/// What a graceful drain actually wrote, reported by [`WorldHandle::shutdown`] and forwarded to the
/// admin client on the terminal [`ShutdownPhase::Complete`]. Measured, not assumed: the counts come
/// from the map tasks' own acks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShutdownSummary {
    /// How many map tasks acknowledged the drain within their budget.
    pub maps_drained: usize,
    /// How many online players those maps persisted.
    pub players_saved: usize,
}

/// How far along a shutdown is, published on the [`ShutdownProgress`] watch channel so an admin
/// client can block until the world has actually drained. Has no upstream counterpart — upstream's
/// only shutdown observer is the player-facing `SMSG_SERVER_MESSAGE` broadcast.
///
/// [`Complete`](Self::Complete) and [`Cancelled`](Self::Cancelled) are terminal: nothing is published
/// after either, so an observer that breaks on them cannot hang.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShutdownPhase {
    /// No shutdown in progress — the resting value the channel is created with.
    #[default]
    Idle,
    /// A countdown was accepted and armed.
    Scheduled,
    /// One countdown notice fired (the same one the players just received).
    Countdown,
    /// The countdown elapsed: sessions kicked, maps persisting their players.
    Draining,
    /// Terminal. The world drained and every player was persisted; the process is exiting.
    Complete,
    /// Terminal. A concurrent cancel called the countdown off; the server keeps running.
    Cancelled,
}

impl ShutdownPhase {
    /// Whether this phase ends the shutdown story — nothing is published after one, so an observer
    /// must stop watching rather than wait for more.
    #[must_use]
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Complete | Self::Cancelled)
    }
}

/// The latest state of a shutdown, carried on a `watch` channel.
///
/// A `watch` (rather than a broadcast) is deliberate: it always delivers the *latest* value, so a
/// slow observer can never miss a terminal phase — only intermediate countdown notices, which are
/// cosmetic mirrors of what the players already saw.
#[derive(Debug, Clone, Default)]
pub struct ShutdownProgress {
    /// How far along the shutdown is.
    pub phase: ShutdownPhase,
    /// Seconds left on the countdown ([`ShutdownPhase::Scheduled`] / [`ShutdownPhase::Countdown`]).
    pub remaining_secs: i64,
    /// Whether the countdown is framed as a restart.
    pub restart: bool,
    /// The remaining time rendered exactly as the players' notice rendered it.
    pub message: String,
    /// How many online players the drain persisted ([`ShutdownPhase::Complete`]).
    pub players_saved: usize,
    /// How many map tasks acknowledged the drain ([`ShutdownPhase::Complete`]).
    pub maps_drained: usize,
}

impl ShutdownProgress {
    /// A countdown notice at `remaining` seconds left, rendered the way the player broadcast renders
    /// it.
    #[must_use]
    fn notice(phase: ShutdownPhase, remaining: i64, restart: bool) -> Self {
        Self {
            phase,
            remaining_secs: remaining,
            restart,
            message: secs_to_time_string(remaining),
            ..Self::default()
        }
    }

    /// A phase carrying no countdown detail.
    #[must_use]
    fn plain(phase: ShutdownPhase, restart: bool) -> Self {
        Self {
            phase,
            restart,
            ..Self::default()
        }
    }
}

/// Whether a scheduled shutdown is framed as a restart (different `SMSG_SERVER_MESSAGE` type and
/// notice wording) and whether it waits for an empty server before stopping. upstream:
/// `SHUTDOWN_MASK_RESTART` / `SHUTDOWN_MASK_IDLE`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShutdownOptions {
    /// Frame as a restart (`SERVER_MSG_RESTART_TIME`) rather than a shutdown. upstream:
    /// `SHUTDOWN_MASK_RESTART`.
    pub restart: bool,
    /// Idle mode: only stop once no players are online, and suppress the countdown notices.
    /// upstream: `SHUTDOWN_MASK_IDLE`.
    pub idle: bool,
}

/// The timed shutdown in progress, as the world registry remembers it for players who log in
/// mid-countdown. upstream: `World::m_ShutdownTimer` + `m_ShutdownMask`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShutdownSchedule {
    /// When the countdown reaches zero.
    pub ends_at: tokio::time::Instant,
    /// The countdown's restart / idle framing.
    pub options: ShutdownOptions,
}

impl ShutdownSchedule {
    /// The notice a player logging in at `now` gets: the remaining time, as a restart or shutdown
    /// message — none in idle mode, which shows no notices at all.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::ShutdownMsg(show = true, player)`
    #[must_use]
    pub fn login_notice(&self, now: tokio::time::Instant) -> Option<(ServerMessage, String)> {
        if self.options.idle {
            return None;
        }
        let remaining =
            i64::try_from(self.ends_at.saturating_duration_since(now).as_secs()).unwrap_or(0);
        let message_type = if self.options.restart {
            ServerMessage::RestartTime
        } else {
            ServerMessage::ShutdownTime
        };
        Some((message_type, secs_to_time_string(remaining)))
    }
}

/// Runs a timed shutdown/restart countdown to completion (or until `cancel` fires), broadcasting
/// notices through `world` and flipping `stop` when the timer reaches zero.
///
/// On cancellation it announces the cancellation (unless `idle`) and returns without flipping `stop`.
/// This future is cancellation-safe: dropping it at any `.await` leaves only the (idempotent) `stop`
/// signal untouched, so a second countdown can replace it.
///
/// Every step is also published on `progress`, so an admin client watching the channel sees the same
/// story the players do. Idle mode suppresses the *player* broadcasts (upstream) but still publishes
/// progress — the watcher asked for it explicitly, and it is not a broadcast.
///
/// upstream: `World::ShutdownServ` (scheduling + initial notice) + the per-tick `ShutdownMsg` +
/// `ShutdownCancel`.
pub async fn run_countdown(
    world: WorldHandle,
    stop: watch::Sender<bool>,
    progress: watch::Sender<ShutdownProgress>,
    cancel: CancellationToken,
    delay_secs: i64,
    options: ShutdownOptions,
) {
    let mut remaining = delay_secs.max(0);
    // The registry remembers the schedule so a login mid-countdown is told the time left.
    // upstream: `ShutdownServ` setting `m_ShutdownTimer` / `m_ShutdownMask`.
    world.set_shutdown_schedule(Some(ShutdownSchedule {
        ends_at: tokio::time::Instant::now()
            + Duration::from_secs(u64::try_from(remaining).unwrap_or(0)),
        options,
    }));
    // The initial notice always fires (upstream's `ShutdownMsg(true)`), unless idle.
    if !options.idle {
        broadcast_notice(&world, remaining, options.restart);
    }
    let _ = progress.send(ShutdownProgress::notice(
        ShutdownPhase::Scheduled,
        remaining,
        options.restart,
    ));
    while let Some(next) = next_notice(remaining) {
        let sleep_for = Duration::from_secs(u64::try_from(remaining - next).unwrap_or(0));
        tokio::select! {
            () = cancel.cancelled() => {
                // upstream: `ShutdownCancel` zeroes `m_ShutdownTimer` / `m_ShutdownMask`.
                world.set_shutdown_schedule(None);
                if !options.idle {
                    broadcast_cancelled(&world, options.restart);
                }
                let _ = progress.send(ShutdownProgress::plain(
                    ShutdownPhase::Cancelled,
                    options.restart,
                ));
                tracing::warn!("timed server shutdown cancelled");
                return;
            }
            () = tokio::time::sleep(sleep_for) => {}
        }
        remaining = next;
        if remaining > 0 {
            if !options.idle {
                broadcast_notice(&world, remaining, options.restart);
            }
            let _ = progress.send(ShutdownProgress::notice(
                ShutdownPhase::Countdown,
                remaining,
                options.restart,
            ));
        }
    }
    // Idle mode waits for an empty server before actually stopping. upstream: the `SHUTDOWN_MASK_IDLE`
    // re-arm (`m_ShutdownTimer = 1`) that defers the stop until the session count hits zero.
    if options.idle {
        wait_for_empty(&world, &cancel).await;
        if cancel.is_cancelled() {
            world.set_shutdown_schedule(None);
            let _ = progress.send(ShutdownProgress::plain(
                ShutdownPhase::Cancelled,
                options.restart,
            ));
            tracing::warn!("idle server shutdown cancelled while draining");
            return;
        }
    }
    tracing::warn!(
        restart = options.restart,
        "server shutting down (countdown elapsed)"
    );
    let _ = progress.send(ShutdownProgress::plain(
        ShutdownPhase::Draining,
        options.restart,
    ));
    // Drop every session before the process stops, so a player is disconnected deliberately (and
    // their character is persisted by the logout path) rather than by the listener dying under them.
    // Also empties the login queue, so nobody is admitted into a world that is going away.
    // upstream: the `KickAll(true)` that opens `World::CleanupsBeforeStop`.
    world.kick_all().await;
    let _ = stop.send(true);
}

/// Polls the client-session count once a second until it is zero (or the shutdown is cancelled).
///
/// It counts socket sessions, in the world or waiting in the login queue — not in-world
/// characters: a playerbot holds no session (so a bot realm still stops), while a player at
/// character select or in the queue holds one (so the server does not stop under them).
///
/// upstream: the idle re-arm that keeps `m_ShutdownTimer = 1` until
/// `GetActiveAndQueuedSessionCount() == 0` (classic/src/game/World/World.cpp :2063-2067, :2094-2097).
async fn wait_for_empty(world: &WorldHandle, cancel: &CancellationToken) {
    loop {
        if world.active_and_queued_session_count().await == 0 {
            return;
        }
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

/// Broadcasts one countdown notice to every in-world player. upstream:
/// `World::SendServerMessage(SERVER_MSG_SHUTDOWN_TIME | RESTART_TIME, secsToTimeString(...))`.
fn broadcast_notice(world: &WorldHandle, remaining: i64, restart: bool) {
    let message_type = if restart {
        ServerMessage::RestartTime
    } else {
        ServerMessage::ShutdownTime
    };
    world.broadcast_server_message(message_type, secs_to_time_string(remaining));
}

/// Broadcasts the cancellation notice. upstream: `World::ShutdownCancel`'s `SendServerMessage`.
fn broadcast_cancelled(world: &WorldHandle, restart: bool) {
    let message_type = if restart {
        ServerMessage::RestartCancelled
    } else {
        ServerMessage::ShutdownCancelled
    };
    world.broadcast_server_message(message_type, String::new());
}

/// The `SMSG_SERVER_MESSAGE` type the countdown sends. A thin local mirror of the wire enum so the
/// `WorldHandle` API does not leak the wire crate's type. upstream: `ServerMessageType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerMessage {
    /// Time remaining until shutdown (`SERVER_MSG_SHUTDOWN_TIME`).
    ShutdownTime,
    /// Time remaining until restart (`SERVER_MSG_RESTART_TIME`).
    RestartTime,
    /// A shutdown was cancelled (`SERVER_MSG_SHUTDOWN_CANCELLED`).
    ShutdownCancelled,
    /// A restart was cancelled (`SERVER_MSG_RESTART_CANCELLED`).
    RestartCancelled,
}

impl ServerMessage {
    /// The `SMSG_SERVER_MESSAGE` carrying this type and `text`. upstream: `World::SendServerMessage`.
    #[must_use]
    pub fn packet(self, text: &str) -> (wire::ServerOpcode, Vec<u8>) {
        /// `SERVER_MSG_*`. upstream: classic/src/game/World/World.h:55-62.
        const SHUTDOWN_TIME: u32 = 1;
        /// upstream: classic/src/game/World/World.h:58.
        const RESTART_TIME: u32 = 2;
        /// upstream: classic/src/game/World/World.h:60.
        const SHUTDOWN_CANCELLED: u32 = 4;
        /// upstream: classic/src/game/World/World.h:61.
        const RESTART_CANCELLED: u32 = 5;
        let message_type = match self {
            Self::ShutdownTime => SHUTDOWN_TIME,
            Self::RestartTime => RESTART_TIME,
            Self::ShutdownCancelled => SHUTDOWN_CANCELLED,
            Self::RestartCancelled => RESTART_CANCELLED,
        };
        wire::server::notices::server_message(message_type, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Collects every phase the countdown publishes, so a test can assert on the whole story. The
    /// receiver is drained eagerly (rather than sampled) because a `watch` coalesces: sampling would
    /// silently miss notices and make a broken cadence look fine.
    fn watch_phases(
        mut rx: watch::Receiver<ShutdownProgress>,
    ) -> tokio::task::JoinHandle<Vec<(ShutdownPhase, i64)>> {
        tokio::spawn(async move {
            let mut seen = Vec::new();
            while rx.changed().await.is_ok() {
                let progress = rx.borrow_and_update();
                seen.push((progress.phase, progress.remaining_secs));
                if progress.phase.is_terminal() {
                    break;
                }
            }
            seen
        })
    }

    /// The whole point of the progress channel: an admin client watching it sees the shutdown arm,
    /// count down on the ported cadence, and reach the drain.
    #[tokio::test(start_paused = true)]
    async fn a_countdown_publishes_its_whole_story() {
        // Arrange
        let (progress, rx) = watch::channel(ShutdownProgress::default());
        let (stop, mut stop_rx) = watch::channel(false);
        let seen = watch_phases(rx);

        // Act: a 60 s countdown, which the cadence walks at 15 s steps down to the per-second window.
        run_countdown(
            WorldHandle::stopped(),
            stop,
            progress,
            CancellationToken::new(),
            60,
            ShutdownOptions::default(),
        )
        .await;

        // Assert: armed at 60, every cadence notice on the way down, then the drain — and the
        // process stop signal actually flipped.
        let seen = seen.await.expect("the watcher task ran");
        assert_eq!(seen.first(), Some(&(ShutdownPhase::Scheduled, 60)));
        assert_eq!(seen.last(), Some(&(ShutdownPhase::Draining, 0)));
        let countdown: Vec<i64> = seen
            .iter()
            .filter(|(phase, _)| *phase == ShutdownPhase::Countdown)
            .map(|&(_, remaining)| remaining)
            .collect();
        assert_eq!(countdown.get(..3), Some(&[45, 30, 15][..]));
        assert!(countdown.iter().all(|&remaining| is_notice(remaining)));
        assert!(*stop_rx.borrow_and_update());
    }

    /// A cancelled countdown must be visible to a waiting admin client as a cancellation — not as a
    /// stream that simply stops, which the client would (rightly) report as an unconfirmed shutdown.
    #[tokio::test(start_paused = true)]
    async fn a_cancelled_countdown_publishes_cancelled_and_never_drains() {
        // Arrange
        let (progress, rx) = watch::channel(ShutdownProgress::default());
        let (stop, mut stop_rx) = watch::channel(false);
        let cancel = CancellationToken::new();
        let seen = watch_phases(rx);

        // Act: cancel it a few notices in.
        let countdown = tokio::spawn(run_countdown(
            WorldHandle::stopped(),
            stop,
            progress,
            cancel.clone(),
            600,
            ShutdownOptions::default(),
        ));
        tokio::time::sleep(Duration::from_mins(2)).await;
        cancel.cancel();
        countdown.await.expect("the countdown task ran");

        // Assert: it ends on Cancelled, never reaches the drain, and leaves the server running.
        let seen = seen.await.expect("the watcher task ran");
        assert_eq!(
            seen.last().map(|&(phase, _)| phase),
            Some(ShutdownPhase::Cancelled)
        );
        assert!(
            !seen
                .iter()
                .any(|&(phase, _)| phase == ShutdownPhase::Draining)
        );
        assert!(!*stop_rx.borrow_and_update());
    }

    /// Idle mode suppresses the *player* broadcasts (upstream), but the admin who asked to watch
    /// still gets the progress — otherwise `--idle --wait` would block against a silent channel.
    #[tokio::test(start_paused = true)]
    async fn idle_mode_still_publishes_progress() {
        // Arrange
        let (progress, rx) = watch::channel(ShutdownProgress::default());
        let (stop, _stop_rx) = watch::channel(false);
        let seen = watch_phases(rx);

        // Act: a stopped registry reports an empty online list, so the idle drain proceeds at once.
        run_countdown(
            WorldHandle::stopped(),
            stop,
            progress,
            CancellationToken::new(),
            30,
            ShutdownOptions {
                restart: false,
                idle: true,
            },
        )
        .await;

        // Assert
        let seen = seen.await.expect("the watcher task ran");
        assert_eq!(
            seen.first().map(|&(phase, _)| phase),
            Some(ShutdownPhase::Scheduled)
        );
        assert_eq!(seen.last(), Some(&(ShutdownPhase::Draining, 0)));
    }

    /// Runs an idle countdown against a registry reporting `bots` in-world playerbots and
    /// `sessions` client sessions, and reports whether the stop signal flipped within an hour of
    /// (paused) time.
    async fn idle_stop_fires(bots: u32, sessions: usize) -> bool {
        let (progress, _rx) = watch::channel(ShutdownProgress::default());
        let (stop, stop_rx) = watch::channel(false);
        let countdown = run_countdown(
            WorldHandle::scripted_sessions(bots, sessions),
            stop,
            progress,
            CancellationToken::new(),
            5,
            ShutdownOptions {
                restart: true,
                idle: true,
            },
        );
        let finished = tokio::time::timeout(Duration::from_secs(3600), countdown)
            .await
            .is_ok();
        finished && *stop_rx.borrow()
    }

    /// The idle stop waits on socket sessions, active and queued, not on in-world characters: a
    /// realm whose only online characters are playerbots stops, and one whose only human sits at
    /// character select (in no map) does not.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::Update` / `ShutdownServ` (:2063-2067,
    /// :2094-2097 — `GetActiveAndQueuedSessionCount() == 0`); bots live in
    /// `RandomPlayerbotMgr`'s own sessions, outside `m_sessions`
    #[tokio::test(start_paused = true)]
    async fn the_idle_stop_counts_client_sessions_not_bots() {
        assert!(idle_stop_fires(3, 0).await, "a bot-only realm stops");
        assert!(
            !idle_stop_fires(0, 1).await,
            "a human at character select holds the stop"
        );
    }

    #[test]
    fn a_terminal_phase_is_the_end_of_the_story() {
        // Arrange / Act / Assert: only the two phases nothing is published after.
        assert!(ShutdownPhase::Complete.is_terminal());
        assert!(ShutdownPhase::Cancelled.is_terminal());
        for phase in [
            ShutdownPhase::Idle,
            ShutdownPhase::Scheduled,
            ShutdownPhase::Countdown,
            ShutdownPhase::Draining,
        ] {
            assert!(!phase.is_terminal(), "{phase:?} is not terminal");
        }
    }

    #[test]
    fn the_final_window_steps_every_second() {
        // Arrange / Act / Assert: each value 1..=15 steps down by exactly one second.
        assert_eq!(next_notice(15), Some(14));
        assert_eq!(next_notice(10), Some(9));
        assert_eq!(next_notice(1), Some(0));
        assert_eq!(next_notice(0), None);
    }

    #[test]
    fn the_sub_five_minute_window_steps_every_fifteen_seconds() {
        // Arrange: just under 5 minutes.
        // Act / Assert: snaps down to the next lower multiple of 15.
        assert_eq!(next_notice(4 * 60), Some(4 * 60 - 15));
        assert_eq!(next_notice(61), Some(60));
        // From a non-multiple it rounds down to the previous multiple of 15.
        assert_eq!(next_notice(100), Some(90));
    }

    #[test]
    fn the_window_boundary_drops_into_the_per_second_zone() {
        // Arrange: 16s remaining is in the 15-second cadence band, but the next notice must not skip
        // the per-second window — it lands on 15.
        // Act / Assert
        assert_eq!(next_notice(16), Some(15));
    }

    #[test]
    fn the_hour_scale_window_steps_every_hour_then_finer() {
        // Arrange / Act / Assert: from 2h the next hourly notice is 1h.
        assert_eq!(next_notice(2 * 3600), Some(3600));
        // From exactly 1h the next notice drops into the 5-minute band (25 min), matching upstream's
        // overlapping rules (R < 30min && R % 5min == 0).
        assert_eq!(next_notice(3600), Some(25 * 60));
        // Every value the hourly band emits is itself a notice.
        assert!(is_notice(2 * 3600));
        assert!(is_notice(3600));
        assert!(!is_notice(3600 - 1));
    }

    #[test]
    fn a_full_countdown_visits_only_cadence_seconds_and_ends_at_zero() {
        // Arrange: walk a 10-minute countdown the way the driver does.
        let mut remaining = 10 * 60;
        let mut visited = Vec::new();

        // Act
        while let Some(next) = next_notice(remaining) {
            visited.push(next);
            remaining = next;
        }

        // Assert: it terminates at 0 and every step is strictly decreasing.
        assert_eq!(visited.last().copied(), Some(0));
        assert!(visited.is_sorted_by(|a, b| a > b));
    }

    /// Upstream's long form is byte-for-byte peculiar and the peculiarities go out on the wire in
    /// `SMSG_SERVER_MESSAGE`: every unit carries a TRAILING space, and the seconds unit terminates
    /// with a PERIOD rather than a space. So a whole number of hours ends in a dangling space and no
    /// seconds at all, while anything reaching the seconds branch ends in `.`.
    ///
    /// upstream: classic/src/shared/Util/Util.cpp `secsToTimeString` (:211-232), `shortText = false`
    #[test]
    fn time_string_uses_largest_nonzero_units() {
        assert_eq!(secs_to_time_string(30), "30 Second(s).");
        assert_eq!(
            secs_to_time_string(3905),
            "1 Hour(s) 5 Minute(s) 5 Second(s)."
        );
        // `if (secs || (!days && !hours && !minutes))` is false here, so the string simply ends
        // after the hours unit — trailing space included.
        assert_eq!(secs_to_time_string(7200), "2 Hour(s) ");
        assert_eq!(
            secs_to_time_string(90_061),
            "1 Day(s) 1 Hour(s) 1 Minute(s) 1 Second(s)."
        );
        // A zero unit in the middle is skipped rather than printed as `0 Hour(s) `.
        assert_eq!(secs_to_time_string(86_460), "1 Day(s) 1 Minute(s) ");
        // The all-zero case still reaches the seconds branch.
        assert_eq!(secs_to_time_string(0), "0 Second(s).");
        // Upstream takes modulos of a negative rather than clamping, and Rust's `%` and `/`
        // truncate toward zero exactly as C's do.
        assert_eq!(secs_to_time_string(-90), "-1 Minute(s) -30 Second(s).");
    }
}
