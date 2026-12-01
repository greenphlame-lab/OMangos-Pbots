//! Ordered, fire-and-forget database persistence.
//!
//! Background writes (a skill change, a quest's reward, a reputation update, …) are submitted here
//! instead of being `tokio::spawn`'d ad hoc. Each write is keyed by the entity it mutates — a
//! character guid for character data. **All writes for one key run on a single worker, in
//! submission order**, so two writes to the same row (a skill's cap-raise then its value-raise, a
//! quest's complete then its reward) can never land out of order and leave the persisted state
//! wrong — the bug that previously stranded boosted skills at `5/300` on relog. Distinct keys are
//! sharded across workers, so unrelated characters persist in parallel.
//!
//! Callers only ever *submit* — a non-blocking channel send — so a slow database never stalls the
//! map tick. This is the structural replacement for the per-site `tokio::spawn` and the
//! `block_on_in_place` stop-gaps it forced.
//!
//! Writes that must return a value to the caller (the new item guid a plugin `add_item` needs to
//! immediately equip it) are *not* a fit for this fire-and-forget path; they stay synchronous.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::{
    mpsc::{self, UnboundedSender},
    oneshot,
};

/// Number of ordered shards. A key always maps to the same shard, so its writes stay ordered;
/// distinct keys spread across shards for throughput. Eight comfortably covers the write rate of a
/// single realm while keeping ordering per character strict.
const SHARDS: usize = 8;

/// Backlog depth at which a shard warns. The queues are unbounded on purpose (a slow database must
/// never stall the map tick), which also means a database that cannot keep up grows them without
/// any visible symptom — each queued write is a boxed future holding its captured row data, so a
/// sustained backlog is a memory leak in all but name. Warn on every crossing of a multiple so a
/// still-growing backlog keeps making noise (one line per [`PERSIST_BACKLOG_WARN`] further writes)
/// without per-submit log spam.
const PERSIST_BACKLOG_WARN: usize = 4096;

/// Queued **plus in-flight** writes per shard: incremented on [`submit`], decremented by the worker
/// only after the write completes — so a shard wedged inside one slow write still reads hot, and a
/// stalled consumer is visible even when nothing new is arriving.
static SHARD_DEPTHS: [AtomicUsize; SHARDS] = [const { AtomicUsize::new(0) }; SHARDS];

/// The depth counter for `shard`. `shard < SHARDS` always holds at every call site; `.get` +
/// `.expect` placates the no-indexing lint without a silently-miscounting fallback.
fn shard_depth(shard: usize) -> &'static AtomicUsize {
    SHARD_DEPTHS.get(shard).expect("shard index in range")
}

/// A snapshot of every shard's queued+in-flight write count, for the periodic memory census. Plain
/// relaxed loads — cheap enough to call every few seconds.
#[must_use]
pub fn queue_depths() -> [usize; SHARDS] {
    std::array::from_fn(|shard| shard_depth(shard).load(Ordering::Relaxed))
}

type BoxWrite = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// The per-shard senders, lazily initialised on first [`submit`] (which always runs inside the
/// tokio runtime — every caller is a map task).
static SHARD_SENDERS: OnceLock<[UnboundedSender<BoxWrite>; SHARDS]> = OnceLock::new();

/// Spawns the worker tasks if they are not running yet. Each worker drains its shard's queue in
/// submission order and lives for the process.
fn shards() -> &'static [UnboundedSender<BoxWrite>; SHARDS] {
    SHARD_SENDERS.get_or_init(|| {
        std::array::from_fn(|shard| {
            let (tx, mut rx) = mpsc::unbounded_channel::<BoxWrite>();
            tokio::spawn(async move {
                // Strictly serial: each write completes before the next on this shard begins.
                while let Some(write) = rx.recv().await {
                    write.await;
                    // Decrement only after completion so in-flight writes stay counted.
                    shard_depth(shard).fetch_sub(1, Ordering::Relaxed);
                }
            });
            tx
        })
    })
}

/// Queues `write` to run after every earlier write for `key` and before every later one.
///
/// `key` is the owning entity's id — a character guid counter for character data, or another entity
/// id (guild, group) for shared rows. The write owns everything it needs (typically its own pool
/// clone) and logs its own errors; this call neither blocks nor reports failure.
pub fn submit(key: u64, write: impl Future<Output = ()> + Send + 'static) {
    let shard = usize::try_from(key % SHARDS as u64).unwrap_or(0);
    // `shard < SHARDS` always holds, so this is infallible; `.get` placates the no-indexing lint.
    let Some(sender) = shards().get(shard) else {
        return;
    };
    let depth = shard_depth(shard).fetch_add(1, Ordering::Relaxed) + 1;
    if depth.is_multiple_of(PERSIST_BACKLOG_WARN) {
        tracing::warn!(
            shard,
            depth,
            "persist shard backlog high — writes are outrunning the DB"
        );
    }
    // The worker outlives the channel, so a send only fails during shutdown — where dropping a
    // late write is acceptable (the player has already been saved, or is leaving).
    if sender.send(Box::pin(write)).is_err() {
        shard_depth(shard).fetch_sub(1, Ordering::Relaxed);
        tracing::warn!(key, "persistence worker gone; dropping a write (shutdown?)");
    }
}

/// Awaits until every write submitted before this call has completed on every shard.
///
/// Enqueues a barrier behind the current tail of each shard; because a shard runs strictly in
/// submission order, the barrier completing means every earlier write on that shard is done. This is
/// the durability point for the otherwise fire-and-forget queue — called once at shutdown, after the
/// map tasks have snapshotted and enqueued their final saves, so the runtime is not dropped until the
/// backlog has been written. A no-op if nothing was ever submitted (the workers are spawned lazily on
/// first [`submit`]).
pub async fn flush() {
    let Some(senders) = SHARD_SENDERS.get() else {
        return; // no write was ever submitted — nothing to drain
    };
    let mut waiters = Vec::with_capacity(SHARDS);
    for (shard, sender) in senders.iter().enumerate() {
        let (done, wait) = oneshot::channel();
        // The barrier signals `done` only once the worker reaches it — i.e. after every write queued
        // before this call. If the worker is already gone, the send fails and that shard is empty.
        if sender
            .send(Box::pin(async move {
                let _ = done.send(());
            }))
            .is_ok()
        {
            // The worker decrements after every future it runs, barriers included — balance it.
            shard_depth(shard).fetch_add(1, Ordering::Relaxed);
            waiters.push(wait);
        }
    }
    for wait in waiters {
        let _ = wait.await;
    }
}

/// Awaits until every write submitted for `key` before this call has completed.
///
/// The one-key form of [`flush`]: the barrier goes only behind `key`'s shard, so it waits for that
/// character's queued saves (and whatever else shares the shard) rather than the whole realm's. A
/// character handed from one session to another — a server-side bot stepping aside for its owner —
/// reads its row back only after this, so it never loads the state from before its last save.
pub async fn flush_key(key: u64) {
    let Some(senders) = SHARD_SENDERS.get() else {
        return; // no write was ever submitted — nothing to wait for
    };
    let shard = usize::try_from(key % SHARDS as u64).unwrap_or(0);
    let Some(sender) = senders.get(shard) else {
        return;
    };
    let (done, wait) = oneshot::channel();
    if sender
        .send(Box::pin(async move {
            let _ = done.send(());
        }))
        .is_ok()
    {
        shard_depth(shard).fetch_add(1, Ordering::Relaxed);
        let _ = wait.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Depths count parked writes (queued + in-flight) and return to baseline once released and
    /// flushed. Delta-based: `SHARD_SENDERS` is process-global, so absolute counts are not ours.
    #[tokio::test(flavor = "multi_thread")]
    async fn queue_depths_track_queued_and_inflight_writes() {
        const PARKED: usize = 12;
        let baseline: usize = queue_depths().iter().sum();

        let mut releases = Vec::with_capacity(PARKED);
        for key in 0..PARKED as u64 {
            let (release, gate) = oneshot::channel::<()>();
            releases.push(release);
            submit(key, async move {
                let _ = gate.await;
            });
        }

        let parked: usize = queue_depths().iter().sum();
        assert!(
            parked >= baseline + PARKED,
            "expected >= {} parked writes counted, got {parked}",
            baseline + PARKED
        );

        for release in releases {
            let _ = release.send(());
        }
        flush().await;

        // The worker decrements *after* the barrier future completes, so the count can trail the
        // flush by a poll — allow it a moment to settle.
        let mut settled: usize = queue_depths().iter().sum();
        for _ in 0..100 {
            if settled == baseline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            settled = queue_depths().iter().sum();
        }
        assert_eq!(settled, baseline, "depths did not settle back to baseline");

        // `flush_key` returns only once the write queued before it for the same key has run. Kept
        // in this test: the shard workers live on the runtime of the first test that submits.
        let (written_tx, written_rx) = oneshot::channel::<()>();
        let (release, gate) = oneshot::channel::<()>();
        submit(1_000_003, async move {
            let _ = gate.await;
            let _ = written_tx.send(());
        });
        let waiter = tokio::spawn(flush_key(1_000_003));
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(
            !waiter.is_finished(),
            "flush_key returned before the write ran"
        );
        let _ = release.send(());
        waiter.await.expect("flush_key task");
        written_rx
            .await
            .expect("the write ran before flush_key returned");
    }
}
