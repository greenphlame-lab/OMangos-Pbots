//! Sender-side accounting for the per-session outbound packet channels.
//!
//! Every in-world session — a real client connection or a bot's discarding sink — receives its
//! packets over an unbounded channel. Unbounded is deliberate (the map tick must never block on a
//! slow client), but it means a connection that stops draining grows its queue silently: the drain
//! loop `.await`s the TCP write *inside* its select arm, so a client whose socket stops accepting
//! bytes parks the loop and the channel is never polled again. Receiver-side sampling is therefore
//! blind in exactly the failure mode that matters; the accounting here lives on the **sender**
//! side, where the map task still runs.
//!
//! Costs: one uncontended relaxed atomic increment per enqueued packet (the per-session counter is
//! only ever touched by the session's current map task and its own drain loop — no cross-thread
//! contention on a shared global). Totals are aggregated by the periodic memory census summing the
//! per-session meters, not by a hot-path global.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use parking_lot::Mutex;
use tokio::sync::mpsc;

use crate::world::Outgoing;

/// Per-session backlog above which the sender warns, naming the account. Warns again on every
/// further multiple, so a still-growing queue keeps making noise without per-packet spam. 4096
/// packets is far beyond any healthy in-flight window (a busy session drains within a tick).
const SESSION_OUTBOUND_BACKLOG_WARN: usize = 4096;

/// Identity and depth meter shared by a session's sender clones and its receiver.
pub struct SessionMeta {
    account_id: u32,
    /// `"client"` for a real connection, `"bot"` for a bot's discarding sink.
    kind: &'static str,
    /// Packets enqueued and not yet received. Incremented before the enqueue so a concurrent
    /// receiver-drop drain can never observe an uncounted message (no underflow).
    depth: AtomicUsize,
}

/// The live-session registry the census aggregates over. Dead entries (dropped sessions) are
/// pruned on registration and on each aggregation; ~one entry per online player/bot.
static SESSIONS: Mutex<Vec<Weak<SessionMeta>>> = Mutex::new(Vec::new());

/// The outbound channel to a connection: server packets the map wants written (encrypted) to that
/// client. The connection task owns the socket and drains the paired [`SessionReceiver`].
#[derive(Clone)]
pub struct SessionSender {
    tx: mpsc::UnboundedSender<Outgoing>,
    meta: Arc<SessionMeta>,
}

/// The receiving half a connection (or bot sink) drains.
pub struct SessionReceiver {
    rx: mpsc::UnboundedReceiver<Outgoing>,
    meta: Arc<SessionMeta>,
}

/// Creates a metered session channel and registers it for the census. `kind` is `"client"` or
/// `"bot"`; `account_id` names the session in backlog warns and census output.
#[must_use]
pub fn session_channel(account_id: u32, kind: &'static str) -> (SessionSender, SessionReceiver) {
    let meta = Arc::new(SessionMeta {
        account_id,
        kind,
        depth: AtomicUsize::new(0),
    });
    let mut sessions = SESSIONS.lock();
    sessions.retain(|weak| weak.strong_count() > 0);
    sessions.push(Arc::downgrade(&meta));
    drop(sessions);
    let (tx, rx) = mpsc::unbounded_channel();
    (
        SessionSender {
            tx,
            meta: Arc::clone(&meta),
        },
        SessionReceiver { rx, meta },
    )
}

impl SessionSender {
    /// Enqueues one packet; the exact shape of `UnboundedSender::send`, so call sites are
    /// unchanged. Counts before the enqueue (rolled back on failure) so every message visible to
    /// the receiver is already counted.
    ///
    /// # Errors
    /// Returns the message back when the receiving half has been dropped/closed (the session is
    /// gone), exactly like `UnboundedSender::send`.
    pub fn send(&self, message: Outgoing) -> Result<(), mpsc::error::SendError<Outgoing>> {
        let depth = self.meta.depth.fetch_add(1, Ordering::Relaxed) + 1;
        if depth.is_multiple_of(SESSION_OUTBOUND_BACKLOG_WARN) {
            tracing::warn!(
                account_id = self.meta.account_id,
                kind = self.meta.kind,
                depth,
                "session outbound backlog high — the connection is not draining"
            );
        }
        let result = self.tx.send(message);
        if result.is_err() {
            self.meta.depth.fetch_sub(1, Ordering::Relaxed);
        }
        result
    }
}

impl SessionReceiver {
    /// Receives the next packet; cancel-safe like the inner `recv`. Decrements the meter per
    /// message handed out.
    pub async fn recv(&mut self) -> Option<Outgoing> {
        let message = self.rx.recv().await;
        if message.is_some() {
            self.meta.depth.fetch_sub(1, Ordering::Relaxed);
        }
        message
    }

    /// Non-blocking receive, the shape of `UnboundedReceiver::try_recv` (used by the test
    /// harness's packet drains). Decrements the meter per message handed out.
    ///
    /// # Errors
    /// `Empty` when nothing is queued, `Disconnected` when every sender is gone — exactly like
    /// `UnboundedReceiver::try_recv`.
    pub fn try_recv(&mut self) -> Result<Outgoing, mpsc::error::TryRecvError> {
        let message = self.rx.try_recv();
        if message.is_ok() {
            self.meta.depth.fetch_sub(1, Ordering::Relaxed);
        }
        message
    }
}

impl Drop for SessionReceiver {
    /// Reconciles the meter for packets abandoned in a dying session's queue: close the channel
    /// (subsequent sends fail and self-roll-back), then drain what was already enqueued. The meta
    /// itself leaves the census when its registry `Weak` dies with the last sender clone.
    fn drop(&mut self) {
        self.rx.close();
        while self.rx.try_recv().is_ok() {
            self.meta.depth.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// An aggregate of every live session's outbound backlog, for the periodic memory census.
#[derive(Debug, Clone, Copy, Default)]
pub struct OutboundStats {
    /// Packets currently enqueued across every session.
    pub total: usize,
    /// The single worst session's queued-packet count.
    pub max_depth: usize,
    /// The account owning the worst session (`0` when no sessions are live).
    pub max_account: u32,
    /// The worst session's kind (`"client"` / `"bot"`; empty when no sessions are live).
    pub max_kind: &'static str,
}

/// Sums the live per-session meters (pruning dead registry entries). O(sessions) relaxed loads
/// under a short lock — cheap at census cadence.
#[must_use]
pub fn outbound_stats() -> OutboundStats {
    let mut stats = OutboundStats {
        max_kind: "",
        ..OutboundStats::default()
    };
    let mut sessions = SESSIONS.lock();
    sessions.retain(|weak| {
        let Some(meta) = weak.upgrade() else {
            return false;
        };
        let depth = meta.depth.load(Ordering::Relaxed);
        stats.total += depth;
        if depth > stats.max_depth {
            stats.max_depth = depth;
            stats.max_account = meta.account_id;
            stats.max_kind = meta.kind;
        }
        true
    });
    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(n: u8) -> Outgoing {
        Outgoing::Packet {
            opcode: wire::ServerOpcode::new(u16::from(n)),
            body: vec![n],
        }
    }

    /// The per-session meter tracks send/recv, and the census aggregate names the worst session.
    #[tokio::test]
    async fn meters_track_sends_receives_and_the_worst_session() {
        let before = outbound_stats().total;

        let (busy_tx, mut busy_rx) = session_channel(7, "client");
        let (idle_tx, _idle_rx) = session_channel(8, "bot");
        for n in 0..5 {
            busy_tx.send(raw(n)).expect("open channel");
        }
        idle_tx.send(raw(9)).expect("open channel");

        let stats = outbound_stats();
        assert_eq!(stats.total, before + 6);
        assert_eq!(stats.max_depth, 5);
        assert_eq!(stats.max_account, 7);
        assert_eq!(stats.max_kind, "client");

        let _ = busy_rx.recv().await.expect("queued message");
        assert_eq!(outbound_stats().max_depth, 4);
    }

    /// Dropping a receiver with a backlog reconciles the totals; its meta leaves the registry once
    /// the sender side is gone too.
    #[tokio::test]
    async fn dropping_a_backlogged_receiver_reconciles_the_total() {
        let before = outbound_stats().total;

        let (tx, rx) = session_channel(11, "client");
        for n in 0..4 {
            tx.send(raw(n)).expect("open channel");
        }
        assert_eq!(outbound_stats().total, before + 4);

        drop(rx);
        assert_eq!(outbound_stats().total, before);
        // Post-close sends fail and roll their count back.
        assert!(tx.send(raw(9)).is_err());
        assert_eq!(outbound_stats().total, before);
    }
}
