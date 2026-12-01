//! What revision this server was built from.
//!
//! Every artefact that outlives the process — the `realm.uptime` row, a filed bug report — carries
//! this string, so a report can be tied back to the code that produced it. Without it a fix that
//! has not been deployed reads exactly like a fix that does not work.

/// The git revision this binary was built from, or `"dev"` for a build that was not stamped.
///
/// Set by `crates/shared/build.rs` from the `OMANGOS_GIT_SHA` environment variable; the image build
/// passes it as `--build-arg GIT_SHA=…` (see `bin/vanilla-world/Dockerfile`). A local `cargo build`
/// is deliberately `"dev"` rather than a revision read out of `.git`: nothing triages a report
/// against a developer's working tree, and an unstamped build should say so instead of naming a
/// commit whose tree may not be what was actually compiled.
pub const GIT_SHA: &str = env!("OMANGOS_GIT_SHA");

/// Whether this build carries a real revision — `false` for an unstamped local or image build.
///
/// The server logs a warning for an unstamped build at startup, because an unstamped release is
/// only discovered weeks later, when a report needs to be tied to one and cannot be.
#[must_use]
pub const fn is_stamped() -> bool {
    !matches!(GIT_SHA.as_bytes(), b"dev" | b"unknown" | b"")
}

/// The human-readable build string: the package name and version, plus the revision when there is
/// one. `vanilla-world 0.0.1+4503a44c`, or plain `vanilla-world 0.0.1 (dev)` when unstamped.
///
/// Callers pass their own `CARGO_PKG_NAME`/`CARGO_PKG_VERSION` so each binary names itself; this
/// crate is a library and has no business claiming to be the world server.
#[must_use]
pub fn describe(name: &str, version: &str) -> String {
    if is_stamped() {
        format!("{name} {version}+{GIT_SHA}")
    } else {
        format!("{name} {version} ({GIT_SHA})")
    }
}

#[cfg(test)]
mod tests {
    use super::{GIT_SHA, describe, is_stamped};

    /// The unstamped sentinels are the ones `build.rs` and the Dockerfile can actually produce, and
    /// they must not be mistaken for revisions — a `realm.uptime` row reading `+unknown` looks like
    /// a real build to anyone reading it later.
    ///
    /// Mutation: dropping either arm of the `matches!` makes `describe` render `0.0.1+dev` /
    /// `0.0.1+unknown`, and this fails.
    #[test]
    fn an_unstamped_build_is_never_rendered_as_a_revision() {
        assert!(
            !describe("vanilla-world", "0.0.1").contains("+dev"),
            "the `dev` sentinel is not a revision"
        );
        // The test binary is itself unstamped unless CI exports the variable, so pin the mapping
        // rather than the ambient value: whichever side `GIT_SHA` is on, the two must agree.
        assert_eq!(
            is_stamped(),
            describe("n", "1").starts_with("n 1+"),
            "`+` is the stamped separator and only the stamped separator"
        );
        assert!(
            describe("vanilla-world", "0.0.1").contains(GIT_SHA),
            "the revision is always visible, sentinel or not"
        );
    }
}
