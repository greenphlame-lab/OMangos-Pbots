//! Bakes the build's git revision into the binary as `OMANGOS_GIT_SHA`.
//!
//! The value comes from the environment and nowhere else — this deliberately does not shell out to
//! `git` or read `.git`, for two reasons:
//!
//! * `.git` is excluded from the Docker build context (`.dockerignore`), so a repo read would
//!   answer `unknown` in exactly the build that matters;
//! * `shared` is a leaf every other crate depends on, so a `rerun-if-changed` on `.git/HEAD` would
//!   force a full-workspace rebuild after every commit and checkout.
//!
//! `cargo:rerun-if-env-changed` is the whole point of doing this in a build script rather than with
//! a bare `option_env!` in the source: `option_env!` registers no dependency, so under the
//! Dockerfile's `--mount=type=cache,target=/src/target` a rebuild that did not otherwise touch
//! `shared` would keep the PREVIOUS image's sha and stamp it onto a new release. A stale revision is
//! worse than none — it points triage at the wrong commit.

// `println!` is the build-script mechanism for emitting cargo directives; the workspace-wide
// `clippy::disallowed_macros` (which steers runtime code to `tracing`) does not apply here.
#[expect(clippy::disallowed_macros)]
fn main() {
    println!("cargo:rerun-if-env-changed=OMANGOS_GIT_SHA");
    let sha = std::env::var("OMANGOS_GIT_SHA")
        .ok()
        .map(|sha| sha.trim().to_owned())
        .filter(|sha| !sha.is_empty())
        .unwrap_or_else(|| "dev".to_owned());
    println!("cargo:rustc-env=OMANGOS_GIT_SHA={sha}");
}
