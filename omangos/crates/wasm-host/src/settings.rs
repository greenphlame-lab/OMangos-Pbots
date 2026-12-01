//! Operator-editable plugin settings — the read side of `plugins.plugin_setting`.
//!
//! A plugin *declares* its settings during `on-install` (a default, a type, a line of documentation);
//! an operator overrides them with `mangos-admin plugins config`; the plugin reads the effective value
//! at runtime through `host::setting`. So a ruleset can be told which options to offer and a vendor
//! which categories to hide without either being rebuilt.
//!
//! Deliberately **not** the durable KV, even though the storage shape is nearly identical. The two have
//! opposite ownership: the KV is written by the plugin and would be corrupted by an operator editing it;
//! a setting is written by the operator and would be overwritten by a plugin writing it. One table, or
//! one accessor, would make each of those a one-typo mistake. See the migration for the full argument.
//!
//! Shared per plugin and hydrated once, exactly like [`crate::kv`] — and for the same reason: every map
//! task loads its own copy of a plugin, and they must all read one answer. Unlike the KV there is no
//! write path here at all, which is the point: `host::setting` is a read-only view for the guest.

use std::collections::HashMap;
use std::sync::Arc;

use sqlx::{PgPool, Row as _};

/// One plugin's settings, shared by every [`LoadedPlugin`](crate::driver::LoadedPlugin) copy of it.
pub type SharedSettings = Arc<parking_lot::Mutex<PluginSettings>>;

/// A setting's declared type and effective value, as the host holds it.
///
/// The value is text in the database (one column, no per-type sparseness) and parsed against the
/// declared kind on the way out — so an operator's `plugins config set` is validated once, at the point
/// they type it, and a plugin never has to cope with a value of the wrong shape.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingValue {
    /// A toggle.
    Flag(bool),
    /// A signed integer: a threshold, a level, a count.
    Number(i64),
    /// A rate or multiplier: `1.0` changes nothing, `2.0` doubles, `0.3` leaves 30%.
    Decimal(f64),
    /// Free text.
    Text(String),
    /// A set of names, edited by the operator as a comma-separated list.
    List(Vec<String>),
}

impl SettingValue {
    /// The `value_kind` column's token for this variant.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Flag(_) => "bool",
            Self::Number(_) => "int",
            Self::Decimal(_) => "decimal",
            Self::Text(_) => "string",
            Self::List(_) => "string-list",
        }
    }

    /// How this value is stored in (and shown by) the database.
    #[must_use]
    pub fn to_storage(&self) -> String {
        match self {
            Self::Flag(on) => on.to_string(),
            Self::Number(number) => number.to_string(),
            Self::Decimal(rate) => rate.to_string(),
            Self::Text(text) => text.clone(),
            // Comma-separated, because that is what an operator types. Empty list = empty string,
            // which round-trips: splitting "" yields no names (see `parse`).
            Self::List(names) => names.join(","),
        }
    }

    /// Parses `raw` as `kind`, or `None` when it does not fit.
    ///
    /// The single validator for both an operator's `set` and a hydrate of an existing row — so a value
    /// the CLI accepted can always be read back, and one hand-edited into the table to something absurd
    /// is caught rather than silently coerced.
    #[must_use]
    pub fn parse(kind: &str, raw: &str) -> Option<Self> {
        match kind {
            // Generous on input because an operator types these: `true/false`, `1/0`, `yes/no`, `on/off`
            // all mean what they look like, and refusing `yes` would be pedantry.
            "bool" => match raw.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Some(Self::Flag(true)),
                "false" | "0" | "no" | "off" => Some(Self::Flag(false)),
                _ => None,
            },
            "int" => raw.trim().parse().ok().map(Self::Number),
            // Finite only: an operator typing `inf` or `nan` would otherwise store a rate that turns
            // every reward into garbage, and the failure would surface as a gameplay bug rather than a
            // refused command.
            "decimal" => raw
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|rate| rate.is_finite())
                .map(Self::Decimal),
            "string" => Some(Self::Text(raw.to_owned())),
            "string-list" => Some(Self::List(
                raw.split(',')
                    .map(|name| name.trim().to_owned())
                    // A trailing comma, or an empty value, must not become an empty name — an empty
                    // name would match nothing and read as a mysterious no-op.
                    .filter(|name| !name.is_empty())
                    .collect(),
            )),
            _ => None,
        }
    }
}

/// One plugin's effective settings: key → value, with the declared default already resolved.
#[derive(Debug, Default)]
pub struct PluginSettings {
    values: HashMap<String, SettingValue>,
}

impl PluginSettings {
    /// A store holding `values`.
    #[must_use]
    pub fn new(values: HashMap<String, SettingValue>) -> Self {
        Self { values }
    }

    /// The effective value for `key`, or `None` for a key this plugin never declared.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<SettingValue> {
        self.values.get(key).cloned()
    }

    /// Replaces the whole set — used when a re-install or an operator edit changes it.
    pub fn replace(&mut self, values: HashMap<String, SettingValue>) {
        self.values = values;
    }

    /// How many settings the plugin declared.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the plugin declared none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// Loads a plugin's effective settings: the operator's override where set, the declared default
/// otherwise.
///
/// A row whose stored text does not parse as its declared kind is skipped with an error line rather
/// than failing the load — the plugin then sees `none` for that key, which its own code already has to
/// handle, and the rest of the realm's configuration still applies. Failing the whole plugin over one
/// hand-mangled row would be the worse trade.
pub(crate) async fn load(pool: &PgPool, plugin_id: i32) -> HashMap<String, SettingValue> {
    let rows = sqlx::query(
        "SELECT key, value_kind, declared_value, value
         FROM plugins.plugin_setting WHERE plugin_id = $1",
    )
    .bind(plugin_id)
    .fetch_all(pool)
    .await;
    let rows = match rows {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!(
                ?err,
                plugin_id,
                "could not load a plugin's settings; it falls back to its compiled-in defaults"
            );
            return HashMap::new();
        }
    };
    let mut values = HashMap::with_capacity(rows.len());
    for row in rows {
        let key: String = match row.try_get("key") {
            Ok(key) => key,
            Err(err) => {
                tracing::error!(?err, plugin_id, "unreadable plugin_setting row; skipping");
                continue;
            }
        };
        let kind: String = row.try_get("value_kind").unwrap_or_default();
        let declared: String = row.try_get("declared_value").unwrap_or_default();
        let override_: Option<String> = row.try_get("value").unwrap_or_default();
        let raw = override_.as_deref().unwrap_or(&declared);
        if let Some(value) = SettingValue::parse(&kind, raw) {
            values.insert(key, value);
        } else {
            tracing::error!(
                plugin_id,
                key,
                kind,
                raw,
                "plugin setting does not parse as its declared type; the plugin will see it as unset"
            );
        }
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every value round-trips through storage and back, so what the operator sees listed is what the
    /// plugin reads.
    #[test]
    fn every_value_kind_round_trips_through_storage() {
        for value in [
            SettingValue::Flag(true),
            SettingValue::Flag(false),
            SettingValue::Number(0),
            SettingValue::Number(-7),
            SettingValue::Number(i64::MAX),
            SettingValue::Decimal(3.0),
            SettingValue::Decimal(0.3),
            SettingValue::Decimal(-1.5),
            SettingValue::Text("Shroomie".to_owned()),
            SettingValue::List(vec!["darkmoon".to_owned(), "world_buffs".to_owned()]),
            SettingValue::List(Vec::new()),
        ] {
            let stored = value.to_storage();
            assert_eq!(
                SettingValue::parse(value.kind(), &stored),
                Some(value.clone()),
                "{value:?} stored as {stored:?}",
            );
        }
    }

    /// An operator types these by hand, so the obvious spellings of a boolean all work. Refusing `yes`
    /// would be pedantry the operator pays for.
    #[test]
    fn a_flag_accepts_the_spellings_an_operator_will_type() {
        for raw in ["true", "TRUE", " true ", "1", "yes", "on"] {
            assert_eq!(
                SettingValue::parse("bool", raw),
                Some(SettingValue::Flag(true)),
                "{raw:?}",
            );
        }
        for raw in ["false", "FALSE", "0", "no", "off"] {
            assert_eq!(
                SettingValue::parse("bool", raw),
                Some(SettingValue::Flag(false)),
                "{raw:?}",
            );
        }
    }

    /// A value of the wrong shape is refused rather than coerced, so the CLI can reject it at the point
    /// the operator types it.
    #[test]
    fn a_value_that_does_not_fit_its_kind_is_refused() {
        assert_eq!(SettingValue::parse("bool", "maybe"), None);
        assert_eq!(SettingValue::parse("int", "three"), None);
        assert_eq!(SettingValue::parse("int", "1.5"), None);
        assert_eq!(SettingValue::parse("decimal", "two"), None);
        assert_eq!(
            SettingValue::parse("decimal", "inf"),
            None,
            "a non-finite rate would turn every reward into garbage",
        );
        assert_eq!(SettingValue::parse("decimal", "nan"), None);
        assert_eq!(SettingValue::parse("nonsense-kind", "x"), None);
    }

    /// A trailing comma or an empty value yields no names, not an empty name — an empty name would match
    /// nothing and read as a mysterious no-op in whatever the plugin filters with it.
    #[test]
    fn a_list_never_yields_an_empty_name() {
        assert_eq!(
            SettingValue::parse("string-list", "a, b,"),
            Some(SettingValue::List(vec!["a".to_owned(), "b".to_owned()])),
        );
        assert_eq!(
            SettingValue::parse("string-list", ""),
            Some(SettingValue::List(Vec::new())),
        );
        assert_eq!(
            SettingValue::parse("string-list", " , , "),
            Some(SettingValue::List(Vec::new())),
        );
    }

    /// Free text is taken verbatim, including whitespace and commas — it is not a list.
    #[test]
    fn text_is_taken_verbatim() {
        assert_eq!(
            SettingValue::parse("string", "  a, b  "),
            Some(SettingValue::Text("  a, b  ".to_owned())),
        );
    }

    /// An undeclared key reads as `None`, which is what tells a plugin author they have a typo rather
    /// than handing them a plausible-looking default.
    #[test]
    fn an_undeclared_key_reads_as_none() {
        let settings = PluginSettings::new(HashMap::new());
        assert!(settings.is_empty());
        assert_eq!(settings.get("never.declared"), None);
    }

    /// The whole contract end to end against a real database: a declaration lands, its default is what
    /// the plugin reads, an operator's override wins over it, a reset returns to the default, and — the
    /// one that matters most — **re-declaring does not discard the override**, because a plugin upgrade
    /// must not silently reset a realm's configuration.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires a running Postgres with the plugins schema (docker-compose)"]
    async fn a_declared_setting_survives_an_override_and_a_redeclare() -> Result<(), sqlx::Error> {
        use crate::host_installer::InstallerState;

        // Arrange: a throwaway plugin row to own the settings.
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
        .bind(format!("setting-itest-{}", std::process::id()))
        .fetch_one(&pool)
        .await?;
        let mut installer = InstallerState::new(pool.clone(), plugin_id)
            .await
            .expect("open an installer session");

        // Act 1: declare two settings, as `on_install` would.
        installer
            .declare_setting("offer.boost", &SettingValue::Flag(true), "Offer the boost")
            .await
            .expect("declare a flag");
        installer
            .declare_setting("boost.multiplier", &SettingValue::Number(3), "Multiplier")
            .await
            .expect("declare a number");

        // Assert 1: the declared defaults are what a plugin reads.
        let loaded = load(&pool, plugin_id).await;
        assert_eq!(loaded.get("offer.boost"), Some(&SettingValue::Flag(true)));
        assert_eq!(
            loaded.get("boost.multiplier"),
            Some(&SettingValue::Number(3)),
        );

        // Act 2: the operator overrides one.
        sqlx::query(
            "UPDATE plugins.plugin_setting SET value = '6'
             WHERE plugin_id = $1 AND key = 'boost.multiplier'",
        )
        .bind(plugin_id)
        .execute(&pool)
        .await?;

        // Assert 2: the override wins; the untouched one still reads its default.
        let loaded = load(&pool, plugin_id).await;
        assert_eq!(
            loaded.get("boost.multiplier"),
            Some(&SettingValue::Number(6)),
            "an operator's override is what the plugin reads",
        );
        assert_eq!(loaded.get("offer.boost"), Some(&SettingValue::Flag(true)));

        // Act 3: the plugin is re-installed and re-declares, with a CHANGED default.
        let mut reinstall = InstallerState::new(pool.clone(), plugin_id)
            .await
            .expect("reopen");
        reinstall
            .declare_setting("offer.boost", &SettingValue::Flag(false), "Offer the boost")
            .await
            .expect("re-declare a flag");
        reinstall
            .declare_setting("boost.multiplier", &SettingValue::Number(4), "Multiplier")
            .await
            .expect("re-declare a number");

        // Assert 3: the override SURVIVED the upgrade, and the un-overridden default moved.
        let loaded = load(&pool, plugin_id).await;
        assert_eq!(
            loaded.get("boost.multiplier"),
            Some(&SettingValue::Number(6)),
            "an upgrade must never silently reset an operator's configuration",
        );
        assert_eq!(
            loaded.get("offer.boost"),
            Some(&SettingValue::Flag(false)),
            "but a default the operator never touched follows the new version",
        );

        // Act 4: a reset clears the override.
        sqlx::query(
            "UPDATE plugins.plugin_setting SET value = NULL
             WHERE plugin_id = $1 AND key = 'boost.multiplier'",
        )
        .bind(plugin_id)
        .execute(&pool)
        .await?;

        // Assert 4: back to the declared default — the new one, not the original.
        let loaded = load(&pool, plugin_id).await;
        assert_eq!(
            loaded.get("boost.multiplier"),
            Some(&SettingValue::Number(4)),
            "a reset returns to the CURRENT declared default",
        );

        // Cleanup: the plugin row cascades its settings away.
        sqlx::query("DELETE FROM plugins.plugin WHERE id = $1")
            .bind(plugin_id)
            .execute(&pool)
            .await?;
        Ok(())
    }
}
