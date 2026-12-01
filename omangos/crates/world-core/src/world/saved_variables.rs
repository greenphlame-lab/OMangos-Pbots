//! Server-global saved-variable store, relocated verbatim from [`super`](super).
//!
//! The cross-session `key -> value` cache mirroring `vanilla.saved_variables` (the `ObjectMgr`
//! saved-variable equivalent), plus its async load and off-task write-through. Byte-identical moves —
//! bodies, doc comments, and `upstream:` provenance tags are carried unchanged.

use std::collections::HashMap;

use db::PgPool;

/// The server-global saved-variable store: an in-memory `key -> value` map mirroring the
/// `vanilla.saved_variables` table, loaded once at startup and written through on every change. The
/// `ObjectMgr` saved-variable equivalent — cross-session and cross-instance, distinct from the
/// per-map [`VariableManager`](crate::conditions::VariableManager). Reads hit the cache; writes
/// update it and fire-and-forget the DB upsert. upstream: `ObjectMgr::GetSavedVariable` /
/// `SetSavedVariable` (the `saved_variables` mechanism).
#[derive(Debug, Default)]
pub struct SavedVariables {
    values: HashMap<String, i64>,
}

impl SavedVariables {
    /// The value stored for `key`, or `None` if unset. upstream: `ObjectMgr::GetSavedVariable`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<i64> {
        self.values.get(key).copied()
    }

    /// Sets `key` to `value` in the cache, returning whether the value actually changed (so the
    /// caller can skip a redundant DB write). upstream: `ObjectMgr::SetSavedVariable`'s in-memory
    /// half.
    pub fn set(&mut self, key: &str, value: i64) -> bool {
        match self.values.get(key) {
            Some(&existing) if existing == value => false,
            _ => {
                self.values.insert(key.to_owned(), value);
                true
            }
        }
    }
}

/// Loads the persisted saved variables into an in-memory cache, falling back to an empty store when
/// the query fails (the scripts then start from defaults). upstream: `ObjectMgr::LoadSavedVariable`.
pub(crate) async fn load_saved_variables(pool: &PgPool) -> SavedVariables {
    match sqlx::query!("SELECT var_key, value FROM vanilla.saved_variables")
        .fetch_all(pool)
        .await
    {
        Ok(rows) => SavedVariables {
            values: rows
                .into_iter()
                .map(|row| (row.var_key, row.value))
                .collect(),
        },
        Err(err) => {
            tracing::error!(
                ?err,
                "could not load saved variables; scripts start from defaults"
            );
            SavedVariables::default()
        }
    }
}

/// Writes one saved variable through to `vanilla.saved_variables` (insert or update), off-task. A
/// failed write is logged, not propagated — the in-memory cache already holds the new value, so the
/// running session is consistent; the next restart re-reads whatever last persisted.
pub(crate) fn spawn_saved_variable_write(pool: PgPool, key: String, value: i64) {
    tokio::spawn(async move {
        if let Err(err) = sqlx::query!(
            "INSERT INTO vanilla.saved_variables (var_key, value) VALUES ($1, $2) \
             ON CONFLICT (var_key) DO UPDATE SET value = EXCLUDED.value",
            key,
            value,
        )
        .execute(&pool)
        .await
        {
            tracing::error!(?err, key, value, "could not persist saved variable");
        }
    });
}
