//! The admin client's persistent configuration, organized into named **contexts** — one per realmd
//! environment (e.g. `local`, `staging`, `prod`). Each realmd may live behind its own bastion, and
//! because each environment has its own realmd database, a realm id is only meaningful within its
//! context; so a realm's world-server SSH host is stored *inside* the context, never globally.
//!
//! A context is selected at launch by [`Config::select_context`]: `--context`, else
//! `default_context`, else the sole configured context, else `local`. It never silently falls back
//! to the built-in localhost defaults while the file defines a context that could have been meant —
//! that turns a typo'd or forgotten `--context` into a connection to the wrong realmd, which reads
//! as "my bastion was ignored". Its realmd endpoint and bastion can be overridden per run by
//! `--endpoint` / `--realmd-ssh` (config < env < flag, resolved in `main`).
//!
//! Per-realm world-server settings — the SSH bastion and the gRPC endpoint to dial behind it — are
//! written back under the active context; see [`RealmSettings`].
//!
//! **Key names are the same at both levels**: `grpc_endpoint` and `ssh_host` mean "where the control
//! plane listens" and "the bastion to reach it through", and the table they sit in says which server
//! they describe — realmd for a `[context.<name>]`, that realm's world for a
//! `[context.<name>.realm.<id>]`. Every table rejects unknown keys, so a stale name (the former
//! `realmd_endpoint` / `realmd_ssh_host` / `grpc_address`) is reported by name instead of being
//! silently ignored and leaving the tool pointed somewhere else.
//!
//! Stored as TOML at `$MANGOS_ADMIN_CONFIG`, else `$XDG_CONFIG_HOME/mangos-admin/config.toml`, else
//! `~/.config/mangos-admin/config.toml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

/// The default realmd gRPC endpoint when neither config, env, nor flag overrides it.
pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:50051";

/// The context name used when none is selected and no `default_context` is set.
pub const DEFAULT_CONTEXT: &str = "local";

/// The whole on-disk config: the named contexts plus the default selection, and the path it loaded
/// from (for write-back).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The context used when `--context` is omitted. Falls back to [`DEFAULT_CONTEXT`] when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_context: Option<String>,
    /// The named realmd environments, keyed by context name.
    #[serde(default)]
    pub context: BTreeMap<String, ContextConfig>,
    /// Where this config was loaded from and where [`Config::save`] writes back (not serialized).
    #[serde(skip)]
    path: Option<PathBuf>,
}

/// One realmd environment: how to reach its control plane, plus the per-realm world-server settings
/// for the realms that environment serves.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextConfig {
    /// Where this environment's **realmd** admin gRPC listens — `host`, `host:port`, or a full URL.
    /// When [`ContextConfig::ssh_host`] is set this is the address on the *far end* of that bastion
    /// (normally loopback, since the admin plane binds loopback); otherwise it is dialed directly.
    pub grpc_endpoint: String,
    /// SSH host to tunnel the realmd connection through — a `~/.ssh/config` alias or `user@host:port`.
    /// Absent = connect directly (e.g. a localhost dev realmd).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    /// The realm targeted in the console on last exit (its `realm.list` id), re-targeted next launch.
    /// Per-context, since a realm id is only meaningful within its environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_realm: Option<i32>,
    /// Per-realm world-server settings, keyed by the `realm.list` id rendered as a string (TOML
    /// table keys are strings). Use the [`Config::realm_ssh_host`] / [`Config::realm_grpc_endpoint`]
    /// accessors and their setters, which prune an entry once it holds nothing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub realm: BTreeMap<String, RealmSettings>,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self {
            grpc_endpoint: DEFAULT_ENDPOINT.to_owned(),
            ssh_host: None,
            last_realm: None,
            realm: BTreeMap::new(),
        }
    }
}

/// Per-realm tool-local settings (the DB-backed realm fields live in `realm.list`, not here).
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RealmSettings {
    /// SSH host to tunnel this realm's **world** server through — a `~/.ssh/config` alias or
    /// `user@host:port`. Absent = connect directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    /// Where this realm's **world** admin gRPC listens — `host`, `host:port`, or a full URL. It
    /// overrides `realm.list`'s `address`, which is the *client-facing game* address and is
    /// routinely a public IP the admin plane never answers on. The world gRPC binds loopback, so
    /// this is normally `127.0.0.1`. Interpreted from wherever the dial originates: from this
    /// machine when no [`RealmSettings::ssh_host`] is set, otherwise from the far end of that
    /// bastion. Absent = `127.0.0.1` when tunnelling, else the `realm.list` address host. An
    /// omitted port means the realm's `grpc_port`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grpc_endpoint: Option<String>,
}

impl Config {
    /// Loads the config from `explicit` (the `--config` flag) if given, else `$MANGOS_ADMIN_CONFIG`,
    /// else the XDG default. A missing file yields the defaults; the resolved path is remembered for
    /// [`Config::save`].
    ///
    /// # Errors
    /// Returns an error if the file exists but cannot be read or is not valid TOML.
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let path = resolve_path(explicit);
        let mut config = match &path {
            Some(p) if p.exists() => {
                let text = std::fs::read_to_string(p)
                    .with_context(|| format!("reading config {}", p.display()))?;
                toml::from_str(&text).with_context(|| format!("parsing config {}", p.display()))?
            }
            _ => Self::default(),
        };
        config.path = path;
        Ok(config)
    }

    /// Writes the config back to the path it was loaded from, creating parent directories as needed.
    /// A no-op when no path could be resolved (e.g. neither `$HOME` nor `$XDG_CONFIG_HOME` is set).
    ///
    /// # Errors
    /// Returns an error if the directory cannot be created or the file cannot be written.
    pub fn save(&self) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating config directory {}", parent.display()))?;
        }
        let text = toml::to_string_pretty(self).context("serializing config")?;
        std::fs::write(path, text).with_context(|| format!("writing config {}", path.display()))?;
        Ok(())
    }

    /// The context name to use, given the `--context` value and whether this run also passed
    /// `--endpoint`/`--realmd-ssh` (`registering`, which legitimately names a brand-new context).
    ///
    /// Resolution order: the explicit value, else `default_context`, else — when the file defines
    /// exactly one context — that one, else [`DEFAULT_CONTEXT`]. A name the file does not define is
    /// an error unless it is being registered or the file defines no contexts at all, and an
    /// ambiguous choice between several is an error too. Both used to resolve silently to the
    /// built-in localhost defaults, which dialed a *different realmd* than the one configured and
    /// skipped its bastion entirely.
    ///
    /// # Errors
    /// Returns an error if `explicit` names an unknown context, if `default_context` names one, or
    /// if several contexts are configured and none was selected.
    pub fn select_context(&self, explicit: Option<&str>, registering: bool) -> Result<String> {
        if let Some(name) = explicit {
            if registering || self.context.is_empty() || self.context.contains_key(name) {
                return Ok(name.to_owned());
            }
            anyhow::bail!(
                "no context named {name:?} in the config; configured: {}. Pass --endpoint or \
                 --realmd-ssh to register it.",
                self.context_names()
            );
        }
        if let Some(name) = &self.default_context {
            if self.context.contains_key(name) || self.context.is_empty() {
                return Ok(name.clone());
            }
            anyhow::bail!(
                "default_context is {name:?}, which the config does not define; configured: {}",
                self.context_names()
            );
        }
        // No selection at all. One configured context is unambiguous; several are not, and the old
        // silent fallback to localhost was how a `[context.prod]` block got ignored wholesale.
        let mut names = self.context.keys();
        match (names.next(), names.next()) {
            (Some(only), None) => Ok(only.clone()),
            (Some(_), Some(_)) => {
                if self.context.contains_key(DEFAULT_CONTEXT) {
                    return Ok(DEFAULT_CONTEXT.to_owned());
                }
                anyhow::bail!(
                    "several contexts are configured ({}) and none is selected; pass --context \
                     <name> or set default_context",
                    self.context_names()
                )
            }
            _ => Ok(DEFAULT_CONTEXT.to_owned()),
        }
    }

    /// The configured context names, comma-separated, for error messages.
    fn context_names(&self) -> String {
        if self.context.is_empty() {
            return "none".to_owned();
        }
        self.context
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The stored settings for context `name`, if it exists.
    #[must_use]
    pub fn context(&self, name: &str) -> Option<&ContextConfig> {
        self.context.get(name)
    }

    /// The settings for context `name`, inserting a default environment if it is new.
    pub fn context_entry(&mut self, name: &str) -> &mut ContextConfig {
        self.context.entry(name.to_owned()).or_default()
    }

    /// The realm last targeted in context `ctx`, if any.
    #[must_use]
    pub fn last_realm(&self, ctx: &str) -> Option<i32> {
        self.context.get(ctx).and_then(|c| c.last_realm)
    }

    /// Records the realm last targeted in context `ctx`.
    pub fn set_last_realm(&mut self, ctx: &str, id: i32) {
        self.context_entry(ctx).last_realm = Some(id);
    }

    /// The SSH host configured for realm `id`'s world server within context `ctx`, if any.
    #[must_use]
    pub fn realm_ssh_host(&self, ctx: &str, id: i32) -> Option<&str> {
        self.context
            .get(ctx)?
            .realm
            .get(&id.to_string())
            .and_then(|settings| settings.ssh_host.as_deref())
    }

    /// Sets (or, with `None`, clears) the SSH host for realm `id`'s world server within context
    /// `ctx`. Clearing the last setting drops the realm's table entry so the file stays tidy.
    pub fn set_realm_ssh_host(&mut self, ctx: &str, id: i32, host: Option<String>) {
        let context = self.context_entry(ctx);
        if let Some(host) = host {
            context.realm.entry(id.to_string()).or_default().ssh_host = Some(host);
        } else {
            if let Some(settings) = context.realm.get_mut(&id.to_string()) {
                settings.ssh_host = None;
            }
            prune_realm(context, id);
        }
    }

    /// The world gRPC endpoint configured for realm `id` within context `ctx`, if any. See
    /// [`RealmSettings::grpc_endpoint`] for how it is interpreted.
    #[must_use]
    pub fn realm_grpc_endpoint(&self, ctx: &str, id: i32) -> Option<&str> {
        self.context
            .get(ctx)?
            .realm
            .get(&id.to_string())
            .and_then(|settings| settings.grpc_endpoint.as_deref())
    }

    /// Sets (or, with `None`, clears) the world gRPC endpoint for realm `id` within context `ctx`.
    /// Clearing the last setting drops the realm's table entry so the file stays tidy.
    pub fn set_realm_grpc_endpoint(&mut self, ctx: &str, id: i32, endpoint: Option<String>) {
        let context = self.context_entry(ctx);
        if let Some(endpoint) = endpoint {
            context
                .realm
                .entry(id.to_string())
                .or_default()
                .grpc_endpoint = Some(endpoint);
        } else {
            if let Some(settings) = context.realm.get_mut(&id.to_string()) {
                settings.grpc_endpoint = None;
            }
            prune_realm(context, id);
        }
    }
}

/// Drops realm `id`'s entry from `context` once it carries no settings at all, so clearing the last
/// one leaves no empty table behind. Every field must be checked here: pruning on `ssh_host` alone
/// would silently discard a realm's `grpc_endpoint`.
fn prune_realm(context: &mut ContextConfig, id: i32) {
    let key = id.to_string();
    if context
        .realm
        .get(&key)
        .is_some_and(|settings| settings.ssh_host.is_none() && settings.grpc_endpoint.is_none())
    {
        context.realm.remove(&key);
    }
}

/// Resolves the config path: the explicit `--config` value, else `$MANGOS_ADMIN_CONFIG`, else
/// `$XDG_CONFIG_HOME/mangos-admin/config.toml`, else `~/.config/mangos-admin/config.toml`. `None`
/// when no home directory can be determined.
fn resolve_path(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return Some(path.to_owned());
    }
    if let Ok(path) = std::env::var("MANGOS_ADMIN_CONFIG")
        && !path.is_empty()
    {
        return Some(PathBuf::from(path));
    }
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME")
        && !dir.is_empty()
    {
        return Some(Path::new(&dir).join("mangos-admin").join("config.toml"));
    }
    let home = std::env::var("HOME").ok()?;
    Some(
        Path::new(&home)
            .join(".config")
            .join("mangos-admin")
            .join("config.toml"),
    )
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn per_realm_ssh_host_is_scoped_to_its_context() {
        // Arrange
        let mut config = Config::default();
        config.set_realm_ssh_host("prod", 2, Some("worldbox-prod".to_owned()));
        config.set_realm_ssh_host("staging", 2, Some("worldbox-staging".to_owned()));

        // Act
        let text = toml::to_string_pretty(&config).expect("serialize");
        let parsed: Config = toml::from_str(&text).expect("parse");

        // Assert — the same realm id resolves differently per context.
        assert_eq!(parsed.realm_ssh_host("prod", 2), Some("worldbox-prod"));
        assert_eq!(
            parsed.realm_ssh_host("staging", 2),
            Some("worldbox-staging")
        );
        assert_eq!(parsed.realm_ssh_host("local", 2), None);
    }

    #[test]
    fn clearing_the_last_realm_setting_drops_its_entry() {
        // Arrange
        let mut config = Config::default();
        config.set_realm_ssh_host("local", 5, Some("box".to_owned()));

        // Act
        config.set_realm_ssh_host("local", 5, None);

        // Assert
        assert!(config.context_entry("local").realm.is_empty());
        assert_eq!(config.realm_ssh_host("local", 5), None);
    }

    /// A config with no file on disk still resolves to the built-in localhost defaults.
    #[test]
    fn an_empty_config_resolves_to_the_default_context() {
        let config = Config::default();
        assert_eq!(
            config.select_context(None, false).expect("select"),
            super::DEFAULT_CONTEXT
        );
        // Naming a context no file defines is fine when there is nothing to contradict it.
        assert_eq!(
            config.select_context(Some("prod"), false).expect("select"),
            "prod"
        );
    }

    #[test]
    fn an_explicit_context_wins_over_the_stored_default() {
        let mut config = Config::default();
        config.context_entry("prod");
        config.context_entry("staging");
        config.default_context = Some("staging".to_owned());
        assert_eq!(
            config.select_context(None, false).expect("select"),
            "staging"
        );
        assert_eq!(
            config.select_context(Some("prod"), false).expect("select"),
            "prod"
        );
    }

    /// The reported bug: a config defining only `[context.prod]`, run without `--context`, silently
    /// resolved to `local` — dialing the built-in localhost endpoint and ignoring prod's bastion.
    #[test]
    fn the_sole_configured_context_is_selected_without_a_flag() {
        // Arrange
        let mut config = Config::default();
        let prod = config.context_entry("prod");
        prod.ssh_host = Some("bastion".to_owned());

        // Act
        let selected = config.select_context(None, false).expect("select");

        // Assert
        assert_eq!(selected, "prod");
        assert_eq!(
            config
                .context(&selected)
                .and_then(|c| c.ssh_host.as_deref()),
            Some("bastion"),
            "the selected context must carry its bastion, not the localhost defaults"
        );
    }

    #[test]
    fn an_ambiguous_selection_is_an_error_naming_the_candidates() {
        // Arrange — two contexts, neither named `local`, no default_context.
        let mut config = Config::default();
        config.context_entry("prod");
        config.context_entry("staging");

        // Act
        let err = config.select_context(None, false).expect_err("ambiguous");

        // Assert
        let msg = err.to_string();
        assert!(msg.contains("prod") && msg.contains("staging"), "{msg}");
    }

    /// `local` alongside other contexts keeps working bare — naming it is the opt-in.
    #[test]
    fn local_still_wins_when_it_is_one_of_several() {
        let mut config = Config::default();
        config.context_entry("local");
        config.context_entry("prod");
        assert_eq!(
            config.select_context(None, false).expect("select"),
            super::DEFAULT_CONTEXT
        );
    }

    #[test]
    fn an_unknown_context_errors_unless_it_is_being_registered() {
        // Arrange
        let mut config = Config::default();
        config.context_entry("prod");

        // Act + Assert — a typo is caught rather than silently dialing localhost...
        let err = config
            .select_context(Some("prd"), false)
            .expect_err("unknown");
        assert!(err.to_string().contains("prod"), "{err}");
        // ...but `--endpoint`/`--realmd-ssh` legitimately registers a new one.
        assert_eq!(
            config.select_context(Some("prd"), true).expect("register"),
            "prd"
        );
    }

    #[test]
    fn a_default_context_the_file_does_not_define_is_an_error() {
        let mut config = Config::default();
        config.context_entry("prod");
        config.default_context = Some("staging".to_owned());
        let err = config
            .select_context(None, false)
            .expect_err("dangling default");
        assert!(err.to_string().contains("staging"), "{err}");
    }

    /// The rename is hard, so a config still using a pre-rename key must say so by name rather than
    /// let serde drop it and leave the tool dialing somewhere else.
    #[test]
    fn a_pre_rename_key_is_rejected_by_name() {
        for (text, stale) in [
            (
                "[context.prod]\nrealmd_endpoint = \"http://127.0.0.1:50051\"\n",
                "realmd_endpoint",
            ),
            (
                "[context.prod]\ngrpc_endpoint = \"http://127.0.0.1:50051\"\nrealmd_ssh_host = \"box\"\n",
                "realmd_ssh_host",
            ),
            (
                "[context.prod]\ngrpc_endpoint = \"http://127.0.0.1:50051\"\n\n[context.prod.realm.1]\ngrpc_address = \"127.0.0.1\"\n",
                "grpc_address",
            ),
        ] {
            let err = toml::from_str::<Config>(text).expect_err("stale key must be rejected");
            assert!(
                err.to_string().contains(stale),
                "error should name {stale}: {err}"
            );
        }
    }

    #[test]
    fn a_realm_keeps_its_grpc_endpoint_when_its_ssh_host_is_cleared() {
        // Arrange — both settings on one realm.
        let mut config = Config::default();
        config.set_realm_ssh_host("prod", 1, Some("bastion".to_owned()));
        config.set_realm_grpc_endpoint("prod", 1, Some("http://127.0.0.1:50052".to_owned()));

        // Act — clearing one must not prune the entry holding the other.
        config.set_realm_ssh_host("prod", 1, None);

        // Assert
        assert_eq!(config.realm_ssh_host("prod", 1), None);
        assert_eq!(
            config.realm_grpc_endpoint("prod", 1),
            Some("http://127.0.0.1:50052")
        );

        // And clearing the last one does tidy the entry away.
        config.set_realm_grpc_endpoint("prod", 1, None);
        assert!(config.context_entry("prod").realm.is_empty());
    }

    #[test]
    fn the_grpc_endpoint_survives_a_round_trip_and_is_scoped_per_context() {
        // Arrange
        let mut config = Config::default();
        config.set_realm_grpc_endpoint("prod", 1, Some("http://127.0.0.1:50052".to_owned()));
        config.set_realm_grpc_endpoint("staging", 1, Some("http://10.0.0.5:50060".to_owned()));

        // Act
        let text = toml::to_string_pretty(&config).expect("serialize");
        let parsed: Config = toml::from_str(&text).expect("parse");

        // Assert
        assert_eq!(
            parsed.realm_grpc_endpoint("prod", 1),
            Some("http://127.0.0.1:50052")
        );
        assert_eq!(
            parsed.realm_grpc_endpoint("staging", 1),
            Some("http://10.0.0.5:50060")
        );
        assert_eq!(parsed.realm_grpc_endpoint("local", 1), None);
    }
}
