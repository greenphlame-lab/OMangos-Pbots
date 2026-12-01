//! The plugin **durable KV store** backing the guest's `kv-get`/`kv-set`/`kv-delete` imports and
//! the SDK's `Persisted<T>` handle.
//!
//! Three properties the guest contract promises, and how each is delivered here:
//!
//! * **Survives restart** — the store is hydrated from `plugins.kv` the first time a plugin is
//!   loaded, and every write is written through to that table.
//! * **Survives reload** — the store is keyed by the plugin's registry id and outlives any one
//!   `LoadedPlugin`, so dropping and re-loading a plugin's component keeps its values.
//! * **Shared across a plugin's map instances** — each map task loads its *own*
//!   [`LoadedPlugin`](crate::driver::LoadedPlugin) (a wasmtime `Store` belongs to exactly one task),
//!   so a per-`Store` cache would give every map a private, divergent copy: a ruleset chosen in
//!   Elwynn would not exist in Orgrimmar. Every copy therefore shares **one** [`SharedKv`].
//!
//! That last point is why this is `Arc<Mutex<_>>` rather than map-owned state reached by channel:
//! this is genuinely shared mutable state with concurrent writers across map tasks, exactly like
//! [`ScriptServices::saved_variables`](world_core::world::ScriptServices) and for the same reason.
//! The lock is taken for a hash lookup and released immediately — never held across an `.await`.
//!
//! Writes go through [`world_core::persist::submit`] keyed by the KV key, not `tokio::spawn`, so two
//! writes to the same key can never land out of order. That matters: a permadeath latch set and then
//! (by a GM) cleared must not persist in the wrong order.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use sqlx::PgPool;

/// One plugin's durable KV, shared by every [`LoadedPlugin`](crate::driver::LoadedPlugin) copy of
/// that plugin (one per map task, plus the world plugin host).
pub type SharedKv = Arc<parking_lot::Mutex<PluginKv>>;

/// A plugin's durable key/value store: the in-memory cache plus the pool it writes through to.
///
/// Reads hit the cache (the `kv-*` host calls are synchronous — the guest blocks on them, so they
/// must never touch the database). Writes update the cache and queue an ordered write-through.
pub struct PluginKv {
    /// The plugin's row id in `plugins.plugin`, the `plugins.kv` partition key.
    plugin_id: i32,
    /// The cached values, authoritative for the running process.
    values: HashMap<String, Vec<u8>>,
    /// The pool writes go through. `None` for a detached store (see [`PluginKv::detached`]), whose
    /// values live only as long as the process.
    pool: Option<PgPool>,
}

impl PluginKv {
    /// A store holding `values`, writing through to `pool`.
    #[must_use]
    pub fn new(plugin_id: i32, values: HashMap<String, Vec<u8>>, pool: PgPool) -> Self {
        Self {
            plugin_id,
            values,
            pool: Some(pool),
        }
    }

    /// A store with no database behind it: reads and writes work, but nothing persists.
    ///
    /// Used where a component is instantiated outside the registry — reading a component's
    /// `metadata()` export, and in tests. A guest that writes here gets a warning rather than
    /// silent data loss.
    #[must_use]
    pub fn detached(plugin_id: i32) -> Self {
        Self {
            plugin_id,
            values: HashMap::new(),
            pool: None,
        }
    }

    /// The value stored under `key`, or `None` if unset.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        self.values.get(key).cloned()
    }

    /// Stores `value` under `key` and queues the write-through.
    pub fn set(&mut self, key: String, value: Vec<u8>) {
        self.values.insert(key.clone(), value.clone());
        self.write_through(key, Some(value));
    }

    /// Removes `key` and queues the delete. A no-op in the cache if nothing was stored, but the
    /// delete is still queued — the row may exist from an earlier process.
    pub fn delete(&mut self, key: &str) {
        self.values.remove(key);
        self.write_through(key.to_owned(), None);
    }

    /// How many keys the store holds. For diagnostics and tests.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the store holds no keys.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Queues an ordered write-through for `key`: `Some` upserts, `None` deletes.
    ///
    /// Keyed on the KV key so every write to one key stays in submission order, while unrelated keys
    /// spread across the persist shards. The submit is a non-blocking channel send, so it is safe to
    /// run under the store's lock.
    fn write_through(&self, key: String, value: Option<Vec<u8>>) {
        let Some(pool) = self.pool.clone() else {
            tracing::warn!(
                plugin_id = self.plugin_id,
                key,
                "plugin KV write on a detached store; the value will not survive this process"
            );
            return;
        };
        let plugin_id = self.plugin_id;
        world_core::persist::submit(shard_key(plugin_id, &key), async move {
            let result = match &value {
                Some(bytes) => {
                    sqlx::query(
                        "INSERT INTO plugins.kv (plugin_id, key, value) VALUES ($1, $2, $3)
                         ON CONFLICT (plugin_id, key)
                         DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
                    )
                    .bind(plugin_id)
                    .bind(&key)
                    .bind(bytes.as_slice())
                    .execute(&pool)
                    .await
                }
                None => {
                    sqlx::query("DELETE FROM plugins.kv WHERE plugin_id = $1 AND key = $2")
                        .bind(plugin_id)
                        .bind(&key)
                        .execute(&pool)
                        .await
                }
            };
            if let Err(err) = result {
                // The cache already holds the new value, so the running server stays consistent; a
                // restart re-reads whatever last persisted.
                tracing::error!(?err, plugin_id, key, "could not persist a plugin KV write");
            }
        });
    }
}

/// The persist-shard key for `(plugin_id, key)`. Hashed rather than derived from the plugin id alone
/// so one busy plugin's writes still spread across shards, while any single key keeps a stable
/// shard and therefore strict ordering.
fn shard_key(plugin_id: i32, key: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    plugin_id.hash(&mut hasher);
    key.hash(&mut hasher);
    hasher.finish()
}

/// Loads a plugin's persisted KV rows into a cache.
///
/// A failed query yields an empty cache and an error line rather than failing the load: a plugin
/// starting from no state is recoverable, a server that will not start is not. The plugin sees
/// "nothing stored", which every `Persisted<T>` consumer already has to handle.
pub(crate) async fn load(pool: &PgPool, plugin_id: i32) -> HashMap<String, Vec<u8>> {
    let rows: Result<Vec<(String, Vec<u8>)>, sqlx::Error> =
        sqlx::query_as("SELECT key, value FROM plugins.kv WHERE plugin_id = $1")
            .bind(plugin_id)
            .fetch_all(pool)
            .await;
    match rows {
        Ok(rows) => rows.into_iter().collect(),
        Err(err) => {
            tracing::error!(
                ?err,
                plugin_id,
                "could not load a plugin's durable KV; it starts from empty"
            );
            HashMap::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A detached store still behaves as a store: set/get/delete round-trip in memory, so a
    /// component instantiated outside the registry (metadata read, tests) is not a special case for
    /// the guest.
    #[test]
    fn a_detached_store_round_trips_in_memory() {
        // Arrange
        let mut kv = PluginKv::detached(7);

        // Act
        kv.set("char:5".to_owned(), b"{\"ruleset\":\"hardcore\"}".to_vec());

        // Assert
        assert_eq!(
            kv.get("char:5").as_deref(),
            Some(b"{\"ruleset\":\"hardcore\"}".as_slice()),
        );
        assert_eq!(kv.len(), 1);

        kv.delete("char:5");
        assert_eq!(kv.get("char:5"), None, "the key is gone after a delete");
        assert!(kv.is_empty());
    }

    /// One key always hashes to one shard, so its writes stay strictly ordered; distinct keys and
    /// distinct plugins generally land elsewhere, so they persist in parallel.
    #[test]
    fn a_key_keeps_a_stable_shard_and_distinct_keys_differ() {
        assert_eq!(
            shard_key(3, "char:5"),
            shard_key(3, "char:5"),
            "the same (plugin, key) must always shard the same way, or writes can reorder",
        );
        assert_ne!(shard_key(3, "char:5"), shard_key(3, "char:6"));
        assert_ne!(
            shard_key(3, "char:5"),
            shard_key(4, "char:5"),
            "two plugins' identically-named keys are unrelated rows",
        );
    }

    /// Reading a key that was never written is `None`, not a default — the SDK's `Persisted::get`
    /// contract, and what the ruleset plugin's "claimed" sentinel depends on.
    #[test]
    fn an_unwritten_key_reads_as_none() {
        let kv = PluginKv::detached(1);
        assert_eq!(kv.get("never-written"), None);
    }

    /// The durability contract end to end: a value written on one store is readable by a *fresh*
    /// hydrate (i.e. it really reached `plugins.kv`, so it survives a restart), and a delete really
    /// removes the row. Multi-thread runtime because the write rides the persist workers.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires a running Postgres with the plugins schema (docker-compose)"]
    async fn a_written_value_survives_into_a_fresh_hydrate() -> Result<(), sqlx::Error> {
        // Arrange: a throwaway plugin row to own the keys.
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "plugins".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let plugin_id: i32 = sqlx::query_scalar(
            "INSERT INTO plugins.plugin (name, version) VALUES ($1, '0.0.0') RETURNING id",
        )
        .bind(format!("kv-itest-{}", std::process::id()))
        .fetch_one(&pool)
        .await?;

        // Act: write two keys, drop the store entirely, then hydrate a new one.
        {
            let mut kv = PluginKv::new(plugin_id, HashMap::new(), pool.clone());
            kv.set("char:5".to_owned(), b"boosted".to_vec());
            kv.set("char:6".to_owned(), b"hardcore".to_vec());
            kv.delete("char:6");
        }
        world_core::persist::flush().await;
        let rehydrated = load(&pool, plugin_id).await;

        // Assert: the surviving key came back from the table, the deleted one did not.
        assert_eq!(
            rehydrated.get("char:5").map(Vec::as_slice),
            Some(b"boosted".as_slice()),
            "a set value reached plugins.kv and hydrates back",
        );
        assert!(
            !rehydrated.contains_key("char:6"),
            "a deleted key leaves no row behind",
        );

        // Cleanup: the plugin row cascades its kv rows away.
        sqlx::query("DELETE FROM plugins.plugin WHERE id = $1")
            .bind(plugin_id)
            .execute(&pool)
            .await?;
        Ok(())
    }
}
