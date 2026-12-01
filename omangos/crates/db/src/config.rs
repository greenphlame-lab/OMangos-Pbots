//! Postgres connection configuration.
//!
//! [`DbConfig`] is `serde`-deserializable so it slots into the binaries' layered config (defaults ←
//! TOML ← environment). Its [`Debug`] impl redacts the password so it is never logged.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};

/// Connection settings for a single Postgres database.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct DbConfig {
    /// Full Postgres connection URL, e.g. `postgres://user:password@host:5432/database`.
    /// The password is redacted in [`Debug`].
    pub url: String,
    /// Optional `search_path` for every pooled connection (e.g. `vanilla`).
    ///
    /// Cross-schema objects are always queried schema-qualified, so this only affects where unqualified
    /// names resolve — most importantly sqlx's `_sqlx_migrations` tracking table, which lets each
    /// service own an isolated migration history in its own schema. Empty means the server default
    /// (`public`).
    #[serde(default)]
    pub search_path: String,
    /// Upper bound on pooled connections.
    pub max_connections: u32,
    /// Timeout, in seconds, when acquiring a connection from the pool.
    pub acquire_timeout_secs: u64,
}

impl Default for DbConfig {
    /// Defaults match the development `docker-compose.yml` Postgres service.
    fn default() -> Self {
        Self {
            url: "postgres://mangos:mangos@localhost:5432/mangos".to_owned(),
            search_path: String::new(),
            max_connections: 10,
            acquire_timeout_secs: 10,
        }
    }
}

impl fmt::Debug for DbConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DbConfig")
            .field("url", &redact_url_password(&self.url))
            .field("search_path", &self.search_path)
            .field("max_connections", &self.max_connections)
            .field("acquire_timeout_secs", &self.acquire_timeout_secs)
            .finish()
    }
}

/// Masks the password in a `postgres://user:password@host/db` URL for logging. Anything that does not
/// look like a URL with credentials is returned unchanged.
fn redact_url_password(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    // The authority ends at the first `/`, `?`, or `#`; credentials (if any) end at the last `@`
    // within it.
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let Some((creds, host)) = authority.rsplit_once('@') else {
        return url.to_owned();
    };
    let user = creds.split_once(':').map_or(creds, |(user, _)| user);
    format!("{scheme}://{user}:<redacted>@{host}{tail}")
}

impl DbConfig {
    /// Builds the `sqlx` connect options for this configuration.
    ///
    /// # Errors
    /// Returns the `sqlx` error if [`Self::url`] is not a valid Postgres connection URL.
    pub fn connect_options(&self) -> Result<PgConnectOptions, sqlx::Error> {
        let options = PgConnectOptions::from_str(&self.url)?;
        Ok(if self.search_path.is_empty() {
            options
        } else {
            options.options([("search_path", self.search_path.as_str())])
        })
    }

    /// Opens a connection pool to the configured database.
    ///
    /// # Errors
    /// Returns the `sqlx` error if [`Self::url`] is invalid or the pool cannot establish its initial
    /// connection.
    pub async fn connect(&self) -> Result<PgPool, sqlx::Error> {
        PgPoolOptions::new()
            .max_connections(self.max_connections)
            .acquire_timeout(Duration::from_secs(self.acquire_timeout_secs))
            .connect_with(self.connect_options()?)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_dev_compose_service() {
        let config = DbConfig::default();
        assert_eq!(config.url, "postgres://mangos:mangos@localhost:5432/mangos");
        assert_eq!(config.max_connections, 10);
    }

    #[test]
    fn deserialization_applies_partial_overrides_over_defaults() {
        // Arrange: only override the search_path; the rest fall back to defaults.
        let toml = r#"search_path = "vanilla""#;

        // Act
        let config: DbConfig = toml::from_str(toml).expect("valid config");

        // Assert
        assert_eq!(config.search_path, "vanilla");
        assert_eq!(
            config.url, "postgres://mangos:mangos@localhost:5432/mangos",
            "unspecified fields keep defaults"
        );
        assert_eq!(config.max_connections, 10);
    }

    #[test]
    fn connect_options_rejects_a_malformed_url() {
        let config = DbConfig {
            url: "not-a-url".to_owned(),
            ..DbConfig::default()
        };
        assert!(config.connect_options().is_err());
    }

    #[test]
    fn debug_redacts_the_password() {
        let config = DbConfig {
            url: "postgres://mangos:super-secret@db.example.com:5432/mangos".to_owned(),
            ..DbConfig::default()
        };
        let rendered = format!("{config:?}");
        assert!(
            !rendered.contains("super-secret"),
            "password must not appear"
        );
        assert!(rendered.contains("<redacted>"));
        assert!(rendered.contains("db.example.com"), "host stays visible");
    }
}
