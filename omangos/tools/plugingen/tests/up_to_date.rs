//! Fails if the committed plugin-contract artifacts differ from what the current IDL generates, so
//! a hook cannot be added, renamed, or re-documented without `wit/plugin.wit` and
//! `docs/plugin-api.md` being regenerated alongside it.
//!
//! Without this, only a *missing* function is caught (the host's `bindgen!` reads the committed WIT
//! and fails to build), while a changed doc string, a new enum case, or a changed parameter list
//! rots the reference silently. `docgen` has had the same guard since it was written; this is the
//! plugin contract's copy of it.

use std::path::PathBuf;

/// The workspace root, relative to this crate.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn generated_plugin_artifacts_match_the_committed_files() {
    for (rel, expected) in plugin_idl::artifacts() {
        let path = repo_root().join(rel);
        let committed =
            std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("reading {rel}: {err}"));
        assert_eq!(
            committed, expected,
            "{rel} is out of date — run `cargo run -p plugingen` to regenerate it"
        );
    }
}

/// Every artifact the generator claims to own is actually committed at that path. A generator that
/// silently starts writing somewhere new (a renamed doc, a moved WIT package) would otherwise leave
/// the old file in the tree, still committed and now wrong.
#[test]
fn every_generated_artifact_is_committed() {
    let artifacts = plugin_idl::artifacts();
    assert!(
        !artifacts.is_empty(),
        "the plugin IDL generates no artifacts at all"
    );
    for (rel, _) in artifacts {
        let path = repo_root().join(rel);
        assert!(
            path.is_file(),
            "{rel} is generated but not committed — run `cargo run -p plugingen`"
        );
    }
}
