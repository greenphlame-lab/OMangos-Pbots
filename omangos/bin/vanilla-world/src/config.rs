//! vanilla-world configuration: bind address and database connection.
//!
//! Sources are layered (lowest priority first): built-in defaults, an optional TOML file, then
//! environment variables prefixed `WORLD_` (with `__` separating nested keys, e.g.
//! `WORLD_DATABASE__URL`). Every field is therefore env-overridable, which suits containers.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use config::{Config, Environment, File};
use db::DbConfig;
use world_core::config::ServerConfig;

/// Top-level world-server configuration: the deployment settings (bind, data dir, database) plus the
/// full `mangosd.conf` gameplay/server surface ([`ServerConfig`]), flattened so its sections —
/// `[server]`, `[rate]`, `[corpse]`, … — sit at the TOML root like `mangosd.conf`.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct WorldConfig {
    /// `host:port` the world server listens on (default `0.0.0.0:8085`, the standard world port).
    pub bind: String,
    /// Directory holding extracted client data: DBC tables from `<data_dir>/dbc`, terrain from
    /// `<data_dir>/maps`, navigation from `<data_dir>/nav`, and the cinematic fly-by camera models
    /// from `<data_dir>/cameras`.
    ///
    /// Populate it with `cargo run -p extractor -- all`.
    // upstream: `mangosd.conf` `DataDir`.
    pub data_dir: PathBuf,
    /// Postgres connection; the world server reads session keys from the shared `realm` schema.
    pub database: DbConfig,
    /// `host:port` the gRPC admin endpoint listens on (default `127.0.0.1:50052`, loopback only).
    ///
    /// The server-maintainer CLI/TUI reaches this server's admin ops (announce, online list, kick,
    /// shutdown) here after selecting the realm from realmd. Loopback by default; reach it remotely
    /// through an SSH tunnel. Binding a non-loopback address exposes **unauthenticated** server
    /// administration — add a bearer-token interceptor (and TLS) before doing so. See ADR 0010.
    pub grpc_bind: String,
    /// This world server's `realm.list` id, so the admin client can map a selected realm to this
    /// server's gRPC endpoint (`0` = unset).
    // upstream: `mangosd.conf` `RealmID`.
    pub realm_id: u32,
    /// Hard address-space ceiling in GiB (`RLIMIT_AS`); `0` = uncapped. With a cap, a runaway
    /// allocation FAILS — Rust prints `memory allocation of N bytes failed` and aborts, leaving a
    /// core that names the allocation site — instead of ballooning until the kernel OOM-kills the
    /// process with SIGKILL (no message, no core). Size it well above the healthy virtual footprint
    /// (~50 GiB with the navmesh mmaps) and below physical-RAM exhaustion; `96` fits the 64 GiB
    /// deploy host. Containers can't set this from outside (`docker --ulimit` rejects `as`), hence
    /// a config knob.
    pub address_space_cap_gib: u32,
    /// Read-only inspection service settings (`[inspect]`).
    #[serde(default)]
    pub inspect: InspectConfig,
    /// Prometheus metrics endpoint settings (`[metrics]`).
    ///
    /// Only effective when the server was built with the opt-in `metrics` cargo feature; without it
    /// this section parses but is inert (the same compile-time-gate pattern as `[inspect]`).
    #[serde(default)]
    pub metrics: observability::MetricsConfig,
    /// The `mangosd.conf` gameplay and server-behaviour settings, flattened to the TOML root.
    #[serde(flatten)]
    pub game: ServerConfig,
    /// Server-side playerbot configuration (`[playerbots.*]`), grouped TOML tables lowered into the
    /// flat runtime `BotConfig` the AI reads. Off by default (`[playerbots].enabled = false`). Only
    /// present when the `playerbots` feature is compiled in.
    #[cfg(feature = "playerbots")]
    #[serde(default)]
    pub playerbots: playerbot::config::BotConfigToml,
}

/// The read-only inspection service (`[inspect]`) settings.
///
/// The `WorldInspectService` (live maps, entities, and player-bot brains over the gRPC admin plane)
/// is only ever compiled in when the server is built with the default-on `inspect` feature; this
/// runtime toggle gates whether it is then actually registered. A `--no-default-features` build has
/// no inspection surface at all and ignores this section. The player-bot brain half of the service
/// additionally needs the default-OFF `bot-debug` feature; without it the bot RPCs answer "built
/// without bot-debug" (see docs/inspection.md).
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct InspectConfig {
    /// Register the read-only `WorldInspectService` on the gRPC admin endpoint. Default `true`.
    pub enabled: bool,
}

impl Default for InspectConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0:8085".to_owned(),
            data_dir: PathBuf::from("data"),
            // Default to 127.0.0.1 so the dev docker-compose Postgres is reached over IPv4, and put
            // the connection's `search_path` in the `vanilla` schema this server owns — so its
            // character-migration history lands in `vanilla._sqlx_migrations`, isolated from realmd's.
            database: DbConfig {
                url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
                search_path: "vanilla".to_owned(),
                ..DbConfig::default()
            },
            grpc_bind: "127.0.0.1:50052".to_owned(),
            realm_id: 0,
            address_space_cap_gib: 0,
            inspect: InspectConfig::default(),
            // Port 9102 in the Prometheus-community 9100 block: 9101 = realmd, 9102 = world.
            metrics: observability::MetricsConfig::disabled(std::net::SocketAddr::new(
                std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
                9102,
            )),
            game: ServerConfig::default(),
            #[cfg(feature = "playerbots")]
            playerbots: playerbot::config::BotConfigToml::default(),
        }
    }
}

impl WorldConfig {
    /// Loads configuration from the built-in defaults, an optional TOML file, and `WORLD_*`
    /// environment variables (in increasing priority).
    ///
    /// # Errors
    /// Returns an error if a source cannot be read/parsed or the merged config cannot be deserialized.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let mut builder = Config::builder()
            .add_source(Config::try_from(&Self::default()).context("seeding default config")?);
        if let Some(path) = path {
            warn_unknown_keys(path)?;
            builder = builder.add_source(File::from(path).required(true));
        }
        builder
            .add_source(env_source())
            .build()
            .context("building configuration")?
            .try_deserialize()
            .context("deserializing configuration")
    }
}

/// Logs a warning for every key in the config file that no field claims.
///
/// Serde ignores unknown keys, and it has to: `WorldConfig` flattens `ServerConfig`, and
/// `deny_unknown_fields` is incompatible with `flatten`. Silence is the wrong answer though — a
/// misspelled key (`skip_cinematic` for `skip_cinematics`) parses, loads, and then does nothing,
/// which reads to an operator exactly like a broken feature. So the file's key paths are diffed
/// against the serialized defaults, which carry every key a field can accept.
///
/// Keys nested inside arrays-of-tables (`[[playerbots.class_race.prob]]`) are not walked: the array
/// is compared as a whole, so a typo inside one of those entries is not caught here.
fn warn_unknown_keys(path: &Path) -> Result<()> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading config {}", path.display()))?;
    let file: toml::Table =
        toml::from_str(&text).with_context(|| format!("parsing config {}", path.display()))?;
    let known =
        toml::Table::try_from(WorldConfig::default()).context("serializing default config")?;
    for key in unknown_keys(&file, &known, "") {
        tracing::warn!(
            key,
            config = %path.display(),
            "unknown key in the world config — it is ignored; check the spelling against \
             docs/config/world.example.toml"
        );
    }
    Ok(())
}

/// The dotted paths present in `file` that `known` has no field for, deepest match first.
fn unknown_keys(file: &toml::Table, known: &toml::Table, prefix: &str) -> Vec<String> {
    let mut unknown = Vec::new();
    for (key, value) in file {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match known.get(key) {
            None => unknown.push(path),
            Some(default) => {
                if let (Some(sub_file), Some(sub_known)) = (value.as_table(), default.as_table()) {
                    unknown.extend(unknown_keys(sub_file, sub_known, &path));
                }
            }
        }
    }
    unknown
}

/// The `WORLD_*` environment source, shared by [`WorldConfig::load`] and its tests. `try_parsing`
/// coerces env strings into each field's scalar type; without it every `WORLD_*` value stays a
/// string, so `bool`/numeric fields (e.g. `plugins.enabled`, the rate multipliers) fail to
/// deserialize — only `String`/path fields worked.
///
/// The always-online name lists are the only list-valued keys set from the environment; each
/// takes a comma-separated value (`WORLD_PLAYERBOTS__RANDOM_BOTS__TOGGLE_ALWAYS_ONLINE_CHARS=
/// Sayrena,Guile`). Every other key stays a plain string.
fn env_source() -> Environment {
    Environment::with_prefix("WORLD")
        .prefix_separator("_")
        .separator("__")
        .try_parsing(true)
        .list_separator(",")
        .with_list_parse_key("playerbots.random_bots.toggle_always_online_chars")
        .with_list_parse_key("playerbots.random_bots.toggle_always_online_accounts")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_with_no_file_yields_the_flattened_defaults() {
        // Act: defaults seeded + deserialized through the config crate (exercises serde flatten).
        let config = WorldConfig::load(None).expect("defaults load");

        // Assert: deployment + flattened mangosd.conf sections are all present at their defaults.
        assert_eq!(config.bind, "0.0.0.0:8085");
        assert_eq!(config.database.search_path, "vanilla");
        assert_eq!(config.game.server.max_player_level, 60);
        assert_eq!(config.game.rate.xp.kill.to_bits(), 1.0_f32.to_bits());
    }

    #[cfg(feature = "playerbots")]
    #[test]
    fn example_config_file_deserializes() {
        // The shipped example documents the full `[playerbots.*]` surface; it must parse cleanly into
        // `WorldConfig` (and so lower into a `BotConfig`) or the docs have drifted from the structs.
        let example =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/config/world.example.toml");
        let config = WorldConfig::load(Some(&example)).expect("example config loads");

        // A representative grouped value proves the nested tables landed where they should, and the
        // lowering runs end to end.
        let flat = config.playerbots.into_flat();
        assert_eq!(flat.react_delay, 100);
        assert!(!flat.enabled);
    }

    #[test]
    fn env_bool_override_is_coerced_from_a_string() {
        // Regression: a `WORLD_*` value arrives as a string, so without `try_parsing` a bool field
        // like `plugins.enabled` fails to deserialize ("invalid type: string, expected a boolean").
        // The source is injected explicitly, so the test never mutates the process environment.
        // Overriding to `false` (the layer defaults on under the `plugins` feature) proves the
        // string actually flips the value rather than coincidentally matching the default.
        let env = std::collections::HashMap::from([(
            "WORLD_PLUGINS__ENABLED".to_owned(),
            "false".to_owned(),
        )]);

        let config: WorldConfig = Config::builder()
            .add_source(Config::try_from(&WorldConfig::default()).expect("seed defaults"))
            .add_source(env_source().source(Some(env)))
            .build()
            .expect("build config")
            .try_deserialize()
            .expect("deserialize config");

        assert!(!config.game.plugins.enabled);
    }

    /// The always-online name list comes from the environment as a comma-separated value, while
    /// the other string keys stay plain strings.
    #[cfg(feature = "playerbots")]
    #[test]
    fn env_always_online_chars_is_a_comma_separated_list() {
        let env = std::collections::HashMap::from([
            (
                "WORLD_PLAYERBOTS__RANDOM_BOTS__TOGGLE_ALWAYS_ONLINE_CHARS".to_owned(),
                "Sayrena,Guile".to_owned(),
            ),
            (
                "WORLD_DATABASE__URL".to_owned(),
                "postgres://a,b@host/db".to_owned(),
            ),
        ]);

        let config: WorldConfig = Config::builder()
            .add_source(Config::try_from(&WorldConfig::default()).expect("seed defaults"))
            .add_source(env_source().source(Some(env)))
            .build()
            .expect("build config")
            .try_deserialize()
            .expect("deserialize config");

        assert_eq!(config.database.url, "postgres://a,b@host/db");
        let flat = config.playerbots.into_flat();
        assert_eq!(flat.toggle_always_online_chars, vec!["Sayrena", "Guile"]);
    }

    /// A misspelled key must be *named*, not silently dropped. `skip_cinematic` for
    /// `skip_cinematics` parsed, loaded, and did nothing — indistinguishable from the feature being
    /// broken. Keys that do exist, at any depth, must stay quiet.
    #[test]
    fn a_misspelled_key_is_reported_and_a_real_one_is_not() {
        // Arrange: one typo in a real section, one whole bogus section, one correct key.
        let file: toml::Table = toml::from_str(
            "[server]\nskip_cinematic = 1\nskip_cinematics = 2\n\n[nonsense]\nwhat = 1\n",
        )
        .expect("the fixture parses");
        let known = toml::Table::try_from(WorldConfig::default()).expect("defaults serialize");

        // Act
        let mut unknown = unknown_keys(&file, &known, "");
        unknown.sort();

        // Assert
        assert_eq!(unknown, ["nonsense", "server.skip_cinematic"]);
    }

    /// The shipped example must not itself trip the unknown-key check — it is generated from the
    /// same structs, so any hit means the generator and the config have drifted apart.
    #[test]
    fn the_example_config_has_no_unknown_keys() {
        // Arrange
        let example =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/config/world.example.toml");
        let text = std::fs::read_to_string(&example).expect("the example config is readable");
        let file: toml::Table = toml::from_str(&text).expect("the example config parses");
        let known = toml::Table::try_from(WorldConfig::default()).expect("defaults serialize");

        // Act
        let unknown = unknown_keys(&file, &known, "");

        // Assert
        assert_eq!(unknown, Vec::<String>::new());
    }
}
