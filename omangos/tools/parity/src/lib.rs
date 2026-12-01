//! Tracks the CMaNGOS parity campaign.
//!
//! Twenty-six sweep batches produced hundreds of numbered findings across `reports/parity/`, but
//! their status lived in prose that drifted: four different "resolved" conventions, frontmatter
//! contradicting the code it describes, and a batch ledger eighteen batches stale. This crate
//! reduces that corpus to one machine-readable ledger, so the backlog is a number that shrinks
//! rather than a pile nobody can measure.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

pub mod coverage;
pub mod cpp;
pub mod drift;
pub mod ledger;
pub mod render;
pub mod report;

/// Where the sweep reports live, relative to the repo root.
pub const REPORTS_DIR: &str = "reports/parity";

/// Report stems excluded from the campaign.
///
/// The bot AI is a refactor of a different upstream (the C++ playerbots module), not a 1:1 port of
/// the core, so its coverage reports answer a different question and are out of scope here.
const EXCLUDED_PREFIXES: [&str; 1] = ["PLAYERBOT_COVERAGE"];

/// Control and summary documents that are not findings reports.
const CONTROL_FILES: [&str; 10] = [
    "README",
    "DEEP_2026-10",
    "STATUS",
    "INDEX",
    "LEDGER_DRIFT",
    "COVERAGE",
    "COVERAGE_GRANULAR",
    "COVERAGE_PROGRESS",
    "COVERAGE_VERIFICATION",
    "COVERAGE_DOC_EDITS",
];

/// The workspace root, derived from this crate's location.
#[must_use]
pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Whether a report stem participates in the campaign.
#[must_use]
pub fn is_campaign_report(stem: &str) -> bool {
    !EXCLUDED_PREFIXES
        .iter()
        .any(|prefix| stem.starts_with(prefix))
        && !CONTROL_FILES.contains(&stem)
}

/// Reads and parses every campaign report under `reports/parity/`.
///
/// # Errors
///
/// Fails if the reports directory cannot be listed or a report cannot be read. Individual reports
/// never fail to parse — malformed ones yield `Report::warnings`.
pub fn load_reports(root: &Path) -> Result<Vec<report::Report>> {
    let dir = root.join(REPORTS_DIR);
    let entries = std::fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))?;

    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let path = entry
            .with_context(|| format!("reading {}", dir.display()))?
            .path();
        if path.extension().is_some_and(|ext| ext == "md") {
            paths.push(path);
        }
    }
    paths.sort();

    let mut reports = Vec::new();
    for path in paths {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_campaign_report(stem) {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        reports.push(report::parse(stem, &text));
    }
    Ok(reports)
}

/// Loads the ledger, or an empty one if it does not exist yet.
///
/// # Errors
///
/// Fails if the ledger exists but cannot be read or has a malformed header or row.
pub fn load_ledger(root: &Path) -> Result<ledger::Ledger> {
    let path = root.join(ledger::LEDGER_PATH);
    if !path.exists() {
        return Ok(ledger::Ledger::default());
    }
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    ledger::Ledger::parse(&text).with_context(|| format!("parsing {}", path.display()))
}

/// Writes the ledger back to disk.
///
/// # Errors
///
/// Fails if the parent directory cannot be created or the file cannot be written.
pub fn save_ledger(root: &Path, led: &ledger::Ledger) -> Result<()> {
    let path = root.join(ledger::LEDGER_PATH);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(&path, led.render()).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bot coverage answers a different question against a different oracle; including it would
    /// pad the burndown with work the user explicitly scoped out.
    #[test]
    fn playerbot_coverage_reports_are_out_of_scope() {
        // Arrange / Act / Assert
        assert!(
            !is_campaign_report("PLAYERBOT_COVERAGE_combat"),
            "bot coverage is excluded"
        );
        assert!(
            is_campaign_report("combat__Unit_DealDamage"),
            "a core sweep report is included"
        );
    }

    /// The control documents describe the campaign; they are not findings in it.
    #[test]
    fn control_documents_are_not_treated_as_findings_reports() {
        // Arrange / Act / Assert
        for stem in ["STATUS", "INDEX", "README", "LEDGER_DRIFT"] {
            assert!(
                !is_campaign_report(stem),
                "{stem} is a control document, not a report"
            );
        }
        assert!(
            is_campaign_report("AURA_STACKING_SWEEP"),
            "a themed sweep is a real report"
        );
    }
}
