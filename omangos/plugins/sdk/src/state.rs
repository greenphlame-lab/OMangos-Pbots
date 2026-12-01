//! Durable, plugin-scoped state — as ergonomic as a struct field, but it survives reload and
//! restart and is shared across the plugin's map instances.
//!
//! This is the tier the SDK docs steer you to whenever losing a value would be a bug (instance
//! `&mut self` fields are per-map and die on reload). A [`Persisted<T>`] is a typed handle over the
//! host KV store, keyed however you like (commonly by player guid). Values are serialized with
//! `serde_json`, so the protobuf-style evolution rules apply to `T`: add fields with
//! `#[serde(default)]`, deprecate, never remove or reuse.
//!
//! ```ignore
//! let boosted = sdk::state::persisted::<BoostRecord>(&key(player));
//! boosted.get();                                // Option<BoostRecord>
//! boosted.update(|r| r.bis_role_taken = Some(role)); // load-modify-save
//! ```

use core::marker::PhantomData;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::mangos::scripting::host;

/// A typed handle to a durable, plugin-scoped value stored under `key`.
///
/// Construct with [`persisted`]. The handle is cheap (just the key); it performs no I/O until a
/// method is called.
pub struct Persisted<T> {
    key: String,
    // The handle neither owns nor borrows a `T`; this only ties the type parameter.
    _ty: PhantomData<fn() -> T>,
}

/// A durable, plugin-scoped handle for values of type `T` under `key`.
#[must_use]
pub fn persisted<T>(key: &str) -> Persisted<T> {
    Persisted {
        key: key.to_owned(),
        _ty: PhantomData,
    }
}

impl<T> Persisted<T> {
    /// Deletes the stored value. A no-op if nothing was stored.
    pub fn clear(&self) {
        host::kv_delete(&self.key);
    }
}

impl<T: DeserializeOwned> Persisted<T> {
    /// Reads the value, or `None` if nothing was ever stored.
    ///
    /// If bytes are present but fail to deserialize (a `T` that broke the evolution rules), this
    /// logs a warning and returns `None` rather than trapping.
    #[must_use]
    pub fn get(&self) -> Option<T> {
        let bytes = host::kv_get(&self.key)?;
        match serde_json::from_slice(&bytes) {
            Ok(value) => Some(value),
            Err(err) => {
                crate::log::warn(&format!(
                    "Persisted: key `{}` failed to deserialize: {err}",
                    self.key
                ));
                None
            }
        }
    }
}

impl<T: DeserializeOwned + Default> Persisted<T> {
    /// Reads the value, or `T::default()` if nothing was stored (or it failed to deserialize).
    #[must_use]
    pub fn get_or_default(&self) -> T {
        self.get().unwrap_or_default()
    }
}

impl<T: Serialize> Persisted<T> {
    /// Overwrites the stored value. A serialization failure (a non-JSON-serializable `T`) is
    /// logged and skipped rather than trapping.
    pub fn set(&self, value: T) {
        match serde_json::to_vec(&value) {
            Ok(bytes) => host::kv_set(&self.key, &bytes),
            Err(err) => {
                crate::log::warn(&format!(
                    "Persisted: key `{}` failed to serialize: {err}",
                    self.key
                ));
            }
        }
    }
}

impl<T: Serialize + DeserializeOwned + Default> Persisted<T> {
    /// Load-modify-save: reads the current value (or default), applies `f`, and writes it back.
    pub fn update(&self, f: impl FnOnce(&mut T)) {
        let mut value = self.get_or_default();
        f(&mut value);
        self.set(value);
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
    struct V1 {
        boosted_at: u64,
    }

    #[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
    struct V2 {
        boosted_at: u64,
        #[serde(default)]
        bis_role: Option<u32>,
    }

    #[test]
    fn serde_json_round_trips_a_record() {
        // Arrange
        let original = V2 {
            boosted_at: 1234,
            bis_role: Some(7),
        };

        // Act
        let bytes = serde_json::to_vec(&original).expect("serialize");
        let restored: V2 = serde_json::from_slice(&bytes).expect("deserialize");

        // Assert
        assert_eq!(restored, original);
    }

    #[test]
    fn an_added_field_defaults_when_reading_old_data() {
        // Arrange — bytes written by an older plugin version (no `bis_role` field).
        let old = serde_json::to_vec(&V1 { boosted_at: 99 }).expect("serialize v1");

        // Act — read with the evolved type.
        let restored: V2 = serde_json::from_slice(&old).expect("deserialize v1 as v2");

        // Assert — the new field takes its #[serde(default)].
        assert_eq!(
            restored,
            V2 {
                boosted_at: 99,
                bis_role: None
            }
        );
    }
}
