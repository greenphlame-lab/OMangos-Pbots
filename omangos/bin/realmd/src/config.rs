//! realmd configuration: bind address and database connection.
//!
//! Sources are layered (lowest priority first): built-in defaults, an optional TOML file, then
//! environment variables prefixed `REALMD_` (with `__` separating nested keys, e.g.
//! `REALMD_DATABASE__URL`). Every field is therefore env-overridable, which suits containers.

use std::path::Path;

use anyhow::{Context, Result};
use config::{Config, Environment, File};
use db::DbConfig;
use observability::MetricsConfig;

/// Top-level realmd configuration.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct RealmdConfig {
    /// `host:port` the auth server listens on (default `0.0.0.0:3724`, the standard auth port).
    pub bind: String,
    /// `host:port` the gRPC admin endpoint listens on (default `127.0.0.1:50051`, loopback only).
    ///
    /// The admin control plane (account administration, realm discovery) is reached here by the
    /// server-maintainer CLI/TUI. It binds loopback by default; reach it remotely through an SSH
    /// tunnel. Binding a non-loopback address exposes **unauthenticated** account administration —
    /// add a bearer-token interceptor (and TLS) before doing so. See ADR 0010.
    pub grpc_bind: String,
    /// Postgres connection; realmd uses the `realm` schema within it.
    pub database: DbConfig,
    /// `MaxPingTime`: in CMaNGOS this is only the interval at which realmd pings `MySQL` to keep the
    /// connection alive. The port uses an `sqlx` connection pool, which manages liveness itself, so
    /// the key is present for parity but its behaviour is provided by the pool, not a manual ping.
    pub max_ping_time: u32,
    /// `RealmsStateUpdateDelay`: in CMaNGOS this is the realm-list cache TTL. The port reads the realm
    /// list fresh from the database on every request (no cache), so the state is always current and
    /// there is no refresh interval to tune; the key is present for parity only.
    pub realms_state_update_delay: u32,
    /// Verify the client executable's integrity at logon (`StrictVersionCheck`). When on, the logon
    /// proof's version checksum must equal `SHA1(A || exe hash)` for the client's build and OS, so a
    /// modified client is refused; a build/OS pair with no known executable hash still passes. When
    /// off, any checksum is accepted. It does not decide which builds may log on — that is each
    /// realm's `client_builds` list.
    pub strict_version_check: bool,
    /// Failed-login lockout policy (`WrongPass.*`).
    pub wrong_pass: WrongPass,
    /// Prometheus metrics endpoint settings (`[metrics]`).
    ///
    /// Only effective when the server was built with the opt-in `metrics` cargo feature; without it
    /// this section parses but is inert.
    pub metrics: MetricsConfig,
}

/// Failed-login lockout policy (`WrongPass.*`).
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct WrongPass {
    /// Wrong-password attempts before a lockout (`WrongPass.MaxCount`): 0 disables.
    pub max_count: u32,
    /// Lockout duration in seconds (`WrongPass.BanTime`).
    pub ban_time: u32,
    /// Lockout scope (`WrongPass.BanType`): 0 (default) = ban the source IP, 1 = ban the account.
    pub ban_type: u32,
}

impl Default for WrongPass {
    fn default() -> Self {
        Self {
            max_count: 0,
            ban_time: 600,
            ban_type: 0,
        }
    }
}

impl Default for RealmdConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0:3724".to_owned(),
            grpc_bind: "127.0.0.1:50051".to_owned(),
            // Default to 127.0.0.1 so the dev docker-compose Postgres is reached over IPv4.
            database: DbConfig {
                url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
                ..DbConfig::default()
            },
            max_ping_time: 30,
            realms_state_update_delay: 20,
            strict_version_check: false,
            wrong_pass: WrongPass::default(),
            // Port 9101 in the Prometheus-community 9100 block: 9101 = realmd, 9102 = world.
            metrics: MetricsConfig::disabled(std::net::SocketAddr::new(
                std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
                9101,
            )),
        }
    }
}

impl RealmdConfig {
    /// Loads configuration from the built-in defaults, an optional TOML file, and `REALMD_*`
    /// environment variables (in increasing priority).
    ///
    /// # Errors
    /// Returns an error if a source cannot be read/parsed or the merged config cannot be deserialized.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let mut builder = Config::builder()
            .add_source(Config::try_from(&Self::default()).context("seeding default config")?);
        if let Some(path) = path {
            builder = builder.add_source(File::from(path).required(true));
        }
        builder
            .add_source(
                Environment::with_prefix("REALMD")
                    .prefix_separator("_")
                    .separator("__"),
            )
            .build()
            .context("building configuration")?
            .try_deserialize()
            .context("deserializing configuration")
    }
}
