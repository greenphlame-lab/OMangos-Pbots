//! Operator-configurable portal branding and deployment settings.
//!
//! Read from `PORTAL_*` environment variables at startup (see [`PortalConfig::from_env`]) and shared
//! with the views via Leptos context. Every field has a sensible default, so an unconfigured portal
//! still works (and is branded "MaNGOS RS"); operators override only what they want to rebrand.

/// Branding and deployment values an operator can override to run their own portal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalConfig {
    /// Display name used in the page title and card headings (e.g. "MaNGOS RS").
    pub site_name: String,
    /// URL or path of the logo shown above the cards.
    pub logo_url: String,
    /// `host:port` of the auth server to probe in the status panel; `None` hides that row.
    pub account_server: Option<String>,
    /// Whether the player-facing "Hire a Bot" feature is available; off unless `PORTAL_HIRE_A_BOT`
    /// is set. The home-page entry point is hidden and the hire server functions refuse when off.
    pub hire_enabled: bool,
}

impl Default for PortalConfig {
    fn default() -> Self {
        Self {
            site_name: "MaNGOS RS".to_owned(),
            logo_url: "/logo_small.png".to_owned(),
            account_server: None,
            hire_enabled: false,
        }
    }
}

/// Reads a boolean deployment flag from the environment. Truthy values are `1`, `true`, `yes`, and
/// `on` (case-insensitive); an unset or any other value is `false`.
#[cfg(feature = "ssr")]
#[must_use]
pub fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

#[cfg(feature = "ssr")]
impl PortalConfig {
    /// Reads the configuration from the `PORTAL_*` environment variables, falling back to the
    /// defaults for anything unset or empty.
    #[must_use]
    pub fn from_env() -> Self {
        let defaults = Self::default();
        let var = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
        Self {
            site_name: var("PORTAL_SITE_NAME").unwrap_or(defaults.site_name),
            logo_url: var("PORTAL_LOGO_URL").unwrap_or(defaults.logo_url),
            account_server: var("PORTAL_ACCOUNT_SERVER"),
            hire_enabled: env_flag("PORTAL_HIRE_A_BOT"),
        }
    }
}
