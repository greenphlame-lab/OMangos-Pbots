//! Fails if the committed docs differ from what `docgen` generates from the current code, so a GM
//! command or config field cannot change without the reference being regenerated.

use std::path::PathBuf;

/// The workspace root, relative to this crate.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `docs/gm-commands.md` is an operator's reference manual, not a porting artifact: a GM reading it
/// to find out what `.go graveyard` does has no use for a C++ handler name. The provenance the
/// `GmCommand` doc comments carry (required by `docs/porting/MAPPING.md`) is parsed off and
/// discarded by the generator — this pins that it neither renders nor leaks into the prose.
#[test]
fn the_gm_command_reference_carries_no_source_provenance() {
    // Arrange
    let generated = docgen::artifacts().expect("generate docs");
    let (_, doc) = generated
        .iter()
        .find(|(rel, _)| *rel == "docs/gm-commands.md")
        .expect("the GM command reference is generated");

    // Act / Assert: the word must not appear at all — not as the tag the generator strips, and not
    // mid-sentence in a description, which would be the same leak by another route. The needle is
    // assembled at runtime so this assertion cannot match itself.
    let word = format!("up{}", "stream");
    assert!(
        !doc.contains(word.as_str()),
        "docs/gm-commands.md names its source: strip the tag in tools/docgen, and word the \
         `GmCommand` description prose without it"
    );
}

/// The example configs are operator documentation too: a field's doc comment says what the key
/// does, and its source provenance (the `upstream:` tag and the C++ file it cites, required by
/// `docs/porting/MAPPING.md`) stays in the code as a plain `//` comment the generator never reads.
#[test]
fn the_example_configs_carry_no_source_provenance() {
    // The needles are assembled at runtime so this assertion cannot match itself.
    let tag = format!("up{}:", "stream");
    let source = format!("classic{}src/", "/");
    for (rel, doc) in docgen::artifacts().expect("generate docs") {
        if std::path::Path::new(rel).extension() != Some(std::ffi::OsStr::new("toml")) {
            continue;
        }
        let leaks: Vec<&str> = doc
            .lines()
            .filter(|line| line.contains(tag.as_str()) || line.contains(source.as_str()))
            .collect();
        assert!(
            leaks.is_empty(),
            "{rel} copies source provenance from a field's doc comment; move it to a `//` \
             comment on the field: {leaks:#?}"
        );
    }
}

#[test]
fn generated_docs_match_the_committed_files() {
    for (rel, expected) in docgen::artifacts().expect("generate docs") {
        let path = repo_root().join(rel);
        let committed =
            std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("reading {rel}: {err}"));
        assert_eq!(
            committed, expected,
            "{rel} is out of date — run `cargo run -p docgen` to regenerate it"
        );
    }
}
