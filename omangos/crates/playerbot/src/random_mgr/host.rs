//! Process-wide handle to the random-bot manager's `RandomMgrWorld` plus the
//! event KV cache the per-bot subsystems read/write.
//!
//! The host installs a native `RandomMgrWorld` impl via [`install`]. Only the
//! per-bot KV accessors ([`kv_get_str`] / [`kv_set_str`]) are consumed by the
//! AI; the population worker / scheduler that the C-ABI surface used to drive is
//! re-wired by the bot manager (PLAYERBOTS.md Phase G), not here.

use std::sync::{Arc, OnceLock};

use parking_lot::{Mutex, MutexGuard};
use playerbot_world::RandomMgrWorld;

use super::events::EventCache;

struct RandomMgrHostState {
    /// The installed `RandomMgrWorld` impl (DB-authoritative side of the KV).
    world: Arc<dyn RandomMgrWorld>,
    /// In-memory mirror of the event KV cache the accessors consult.
    cache_snapshot: Arc<Mutex<EventCache>>,
}

fn state() -> &'static Mutex<Option<RandomMgrHostState>> {
    static STATE: OnceLock<Mutex<Option<RandomMgrHostState>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(None))
}

/// Install the native random-mgr world. A second call replaces the state.
pub fn install(world: Arc<dyn RandomMgrWorld>) {
    *state().lock() = Some(RandomMgrHostState {
        world,
        cache_snapshot: Arc::new(Mutex::new(EventCache::new())),
    });
}

/// Drop the cached state. Safe to call more than once.
pub fn shutdown() {
    drop(state().lock().take());
}

fn with_state<F, R>(default: R, f: F) -> R
where
    F: FnOnce(&RandomMgrHostState) -> R,
{
    match crate::host_lock::lock_yielding(state()).as_ref() {
        Some(st) => f(st),
        None => default,
    }
}

fn lock_cache(st: &RandomMgrHostState) -> MutexGuard<'_, EventCache> {
    crate::host_lock::lock_yielding(&st.cache_snapshot)
}

fn now_epoch_s() -> u32 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
}

/// Read a per-bot string value (the `data` column) from the event KV store.
/// Empty when the key is absent or the manager is uninstalled. Mirrors `PlayerBots`'
/// `RandomPlayerbotMgr::GetData`.
pub(crate) fn kv_get_str(guid: u32, key: &str) -> String {
    with_state(String::new(), |st| {
        let mut cache = lock_cache(st);
        cache.get_data(guid, key, now_epoch_s(), st.world.as_ref())
    })
}

/// Write a never-expiring per-bot string value (the `data` column). Value is
/// fixed at 1 (a 0 would delete the row), TTL `Some(0)` never expires. Mirrors
/// `PlayerBots`' `RandomPlayerbotMgr::SetValue(bot, key, 1, data)`.
pub(crate) fn kv_set_str(guid: u32, key: &str, data: &str) {
    with_state((), |st| {
        let mut cache = lock_cache(st);
        cache.set_value_default_ttl(
            guid,
            key,
            1,
            data,
            Some(0),
            now_epoch_s(),
            st.world.as_ref(),
        );
    });
}
