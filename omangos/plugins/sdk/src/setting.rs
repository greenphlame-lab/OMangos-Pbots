//! Operator-editable settings — read what the server operator configured.
//!
//! A plugin **declares** its settings in `on_install` ([`InstallCtx::declare_setting`]) and reads them
//! here at runtime. So which options a menu offers, which categories a vendor lists, a multiplier or a
//! threshold, are all an operator's decision rather than something recompiled into the component.
//!
//! ```ignore
//! // in on_install:
//! ctx.declare_setting("offer.hardcore", Setting::flag(true), "Offer the Hardcore ruleset")?;
//! ctx.declare_setting("boost.multiplier", Setting::number(3), "What Boosted multiplies rewards by")?;
//! ctx.declare_setting("vendor.hidden", Setting::list(&[]), "Categories to hide")?;
//!
//! // at runtime:
//! if setting::flag("offer.hardcore") { /* … */ }
//! let multiplier = setting::number("boost.multiplier").unwrap_or(3);
//! let hidden = setting::list("vendor.hidden");
//! ```
//!
//! # Reading a setting you never declared
//!
//! Every accessor returns the type's "nothing" answer (`false`, `None`, an empty list) for a key this
//! plugin did not declare. That is a **plugin bug** — a typo in a key — not an operator's doing, so the
//! accessors log a warning when it happens rather than failing quietly. There is no way for an operator
//! to cause it: they can only edit keys the plugin declared.
//!
//! # Reading one at the wrong type
//!
//! [`number`] on a key declared as a flag returns `None` and warns, rather than coercing. A silent
//! coercion here would turn a declaration mistake into gameplay that is subtly wrong.

use crate::mangos::scripting::host;
use crate::mangos::scripting::lifecycle::SettingValue;

/// Builders for a setting's declared default, so `on_install` reads as prose.
///
/// A thin wrapper over the contract's `setting-value` variant; the type it builds is what fixes the
/// setting's type for the operator's later edits.
pub struct Setting;

impl Setting {
    /// A toggle.
    #[must_use]
    pub const fn flag(default: bool) -> SettingValue {
        SettingValue::Flag(default)
    }

    /// A signed integer: a threshold, a level, a count.
    #[must_use]
    pub const fn number(default: i64) -> SettingValue {
        SettingValue::Number(default)
    }

    /// A rate or multiplier: `1.0` changes nothing, `2.0` doubles, `0.3` leaves 30%.
    ///
    /// Reach for this whenever an operator would naturally write a fraction. An integer-only rate
    /// quietly rules out every value between 1 and 2, which is most of the interesting ones.
    #[must_use]
    pub const fn decimal(default: f64) -> SettingValue {
        SettingValue::Decimal(default)
    }

    /// Free text.
    #[must_use]
    pub fn text(default: &str) -> SettingValue {
        SettingValue::Text(default.to_owned())
    }

    /// A set of names. The operator edits it as a comma-separated list.
    #[must_use]
    pub fn list(default: &[&str]) -> SettingValue {
        SettingValue::List(default.iter().map(|name| (*name).to_owned()).collect())
    }
}

/// Warns that `key` did not resolve, naming the likely cause. Reading a setting the plugin never
/// declared is always the plugin's mistake, so it should be visible in the log.
fn warn_missing(key: &str, wanted: &str) {
    crate::log::warn(&format!(
        "setting `{key}` read as {wanted} but not declared at that type — check the \
         `declare_setting` call in on_install"
    ));
}

/// A toggle's value, or `false` if the key was not declared as one.
///
/// `false` rather than an `Option` because a toggle's caller almost always wants "is this on", and a
/// missing declaration is a bug the warning surfaces rather than something to branch on.
#[must_use]
pub fn flag(key: &str) -> bool {
    match host::setting(key) {
        Some(SettingValue::Flag(on)) => on,
        _ => {
            warn_missing(key, "a flag");
            false
        }
    }
}

/// A number's value, or `None` if the key was not declared as one.
///
/// `Option` here, unlike [`flag`], because there is no sensible universal default for a number: the
/// caller's own `unwrap_or` is the honest place to put one.
#[must_use]
pub fn number(key: &str) -> Option<i64> {
    match host::setting(key) {
        Some(SettingValue::Number(number)) => Some(number),
        _ => {
            warn_missing(key, "a number");
            None
        }
    }
}

/// A rate's value, or `None` if the key was not declared as one.
///
/// Always finite: the host refuses a non-finite value at the point the operator types it, so a rate read
/// here can be multiplied without checking.
#[must_use]
pub fn decimal(key: &str) -> Option<f64> {
    match host::setting(key) {
        Some(SettingValue::Decimal(rate)) => Some(rate),
        _ => {
            warn_missing(key, "a rate");
            None
        }
    }
}

/// Text's value, or `None` if the key was not declared as text.
#[must_use]
pub fn text(key: &str) -> Option<String> {
    match host::setting(key) {
        Some(SettingValue::Text(text)) => Some(text),
        _ => {
            warn_missing(key, "text");
            None
        }
    }
}

/// A list's names, or an empty list if the key was not declared as one.
///
/// Empty rather than `Option`, because a list is almost always used as a filter and an empty filter is
/// the natural "nothing configured" behaviour.
#[must_use]
pub fn list(key: &str) -> Vec<String> {
    match host::setting(key) {
        Some(SettingValue::List(names)) => names,
        _ => {
            warn_missing(key, "a list");
            Vec::new()
        }
    }
}

/// Whether `name` appears in the list setting `key`, compared case-insensitively.
///
/// The shape almost every list setting is actually used in — "is this category hidden", "is this option
/// offered" — and case-insensitive because an operator typing `Darkmoon` should not silently fail to
/// match `darkmoon`.
#[must_use]
pub fn list_contains(key: &str, name: &str) -> bool {
    list(key)
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(name))
}
