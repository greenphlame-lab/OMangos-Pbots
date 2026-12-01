//! Forces a rebuild of this crate whenever any migration file changes.
//!
//! `sqlx::migrate!` embeds the `.sql` files into the binary at compile time, but cargo does not
//! otherwise treat those files as inputs to the `db` crate — so adding or editing a migration does
//! not invalidate the compiled artifact, and a `cargo run` happily reuses a stale rlib that embeds
//! an older migration set. That manifests at startup as sqlx's
//! `migration N was previously applied but is missing in the resolved migrations`. These
//! `rerun-if-changed` lines close the gap by making each migration directory a build input.
fn main() {
    // `println!` is the build-script mechanism for emitting cargo directives; the workspace-wide
    // `clippy::disallowed_macros` (which steers runtime code to `tracing`) does not apply here.
    #[expect(clippy::disallowed_macros)]
    for dir in ["realmd", "vanilla", "characters", "plugins"] {
        println!("cargo:rerun-if-changed=migrations/{dir}");
    }
}
