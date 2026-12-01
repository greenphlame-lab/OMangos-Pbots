//! Consistency checks between the reports, the ledger, and the batch worklist.
//!
//! Drift is not hypothetical here: `entities__Player_regen.md` declares `status: DIVERGENT` while
//! its F1 fix is live in `world.rs` carrying an upstream tag, and `STATUS.md` stopped tracking
//! eighteen batches ago. Every check below exists because the corpus already failed it.
//!
//! Half the checks compare a report against the ledger; the other half compare a report against
//! the *shape* `parity seed` reads. That second half exists because a report can be wrong in ways
//! no reader sees: a finding under the wrong heading, an unclosed code fence, or a `## Resolution`
//! section where a `- Resolution:` bullet belongs all leave a file that looks filed and correct
//! while the ledger silently disagrees with it. Each cost real duplicate work before it was a rule.

use std::collections::{BTreeMap, BTreeSet};

use crate::ledger::{Ledger, State};
use crate::report::{Report, ResolutionMark};

/// One disagreement, rendered as `path:line: rule: message` so it drops into a quickfix list.
#[derive(Clone, Debug)]
pub struct Finding {
    /// File the problem was found in, repo-relative.
    pub path: String,
    /// 1-indexed line, or 0 when the problem is about the file as a whole.
    pub line: usize,
    /// Machine-greppable rule name.
    pub rule: &'static str,
    /// Human-readable detail.
    pub message: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}:{}: {}: {}",
            self.path, self.line, self.rule, self.message
        )
    }
}

/// The outcome of a drift run.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// Hard failures.
    pub errors: Vec<Finding>,
    /// Advisory findings.
    pub warnings: Vec<Finding>,
}

/// The repo-relative path of a report, from its stem.
fn path_of(stem: &str) -> String {
    format!("{}/{stem}.md", crate::REPORTS_DIR)
}

/// Parser warnings (missing frontmatter, unreadable severities) ride along as advisories: they are
/// their own small burndown, and guessing values for them would be worse than naming them.
fn check_parse_warnings(reports: &[Report], out: &mut Outcome) {
    for report in reports {
        for warning in &report.warnings {
            out.warnings.push(Finding {
                path: path_of(&report.stem),
                line: warning.line,
                rule: warning.rule,
                message: warning.detail.clone(),
            });
        }
    }
}

/// A report claiming to be finished while it still lists unresolved actionable findings is the
/// exact contradiction that made the corpus unusable as a status source.
fn check_declared_status(reports: &[Report], out: &mut Outcome) {
    for report in reports {
        let unresolved = report
            .findings
            .iter()
            .filter(|finding| finding.section.is_actionable() && !finding.is_resolved())
            .count();
        let Some(status) = report.declared_status() else {
            continue;
        };
        match status.as_str() {
            "FIXED" | "PARITY" if unresolved > 0 => out.errors.push(Finding {
                path: path_of(&report.stem),
                line: 1,
                rule: "status-contradicts-findings",
                message: format!(
                    "frontmatter says {status} but {unresolved} actionable finding(s) have no resolution"
                ),
            }),
            "DIVERGENT" | "MISSING" if unresolved == 0 && !report.findings.is_empty() => {
                out.warnings.push(Finding {
                    path: path_of(&report.stem),
                    line: 1,
                    rule: "status-stale",
                    message:
                        "frontmatter still says DIVERGENT but every actionable finding is resolved"
                            .to_owned(),
                });
            }
            _ => {}
        }
    }
}

/// How many finding ids a message lists before it starts counting instead.
const MAX_LISTED_IDS: usize = 6;

/// A finding heading in a section `parity seed` never reads is work that never reaches the ledger
/// while reading as filed to a human — the most expensive of the four shapes, because nobody
/// notices until the same divergence is found again by a later sweep.
///
/// The recognised parked buckets (`# Deferred`, `# Acknowledged divergences`, `# Out of scope`,
/// `# Flagged`, `# Untestable`, `# Verified-faithful`) are exempt: parking a finding there is the
/// documented convention, and flagging it would both drown the real strandings and discourage the
/// habit. Only a section this tool cannot classify at all — `# Coverage`, `# UBRS`, the preamble —
/// counts as stranded.
/// Two findings under one id in the same report. Every tool that resolves an id takes the FIRST
/// match — `parity seed` ledgers it, `parity show` prints it, and the `resolve.py` helper appends a
/// resolution to it — so the second finding is invisible to the ledger while a bullet written for it
/// silently lands on the first. 17 such headings exist across 11 reports, and one was created by two
/// agents picking the same next-free id in the same hour.
fn check_duplicate_ids(report: &Report, out: &mut Outcome) {
    let mut first_line: BTreeMap<&str, usize> = BTreeMap::new();
    for finding in &report.findings {
        match first_line.get(finding.local_id.as_str()) {
            None => {
                first_line.insert(finding.local_id.as_str(), finding.line);
            }
            Some(&earlier) => out.errors.push(Finding {
                path: path_of(&report.stem),
                line: finding.line,
                rule: "duplicate-finding-id",
                message: format!(
                    "{} is already declared at line {earlier}; every tool that resolves an id takes \
                     the first match, so this finding cannot be ledgered and a resolution written \
                     for it lands on the other one — renumber it to the next free id",
                    finding.local_id
                ),
            }),
        }
    }
}

fn check_stranded_findings(report: &Report, out: &mut Outcome) {
    for finding in &report.findings {
        let crate::report::Section::Other(section) = &finding.section else {
            continue;
        };
        let placed = if section == "(preamble)" {
            "before any `# ` heading".to_owned()
        } else {
            format!("under `# {section}`")
        };
        out.errors.push(Finding {
            path: path_of(&report.stem),
            line: finding.line,
            rule: "finding-outside-findings",
            message: format!(
                "{} sits {placed}, not under `# Findings`, so `parity seed` will not ledger it; \
                 move the heading under `# Findings`, or under `# Deferred (tracked)` / \
                 `# Acknowledged divergences` if it is parked on purpose",
                finding.local_id
            ),
        });
    }
}

/// An odd number of triple-backtick fences puts every heading below the last one inside a code
/// block for every reader and renderer of the file. This parser keeps reading them, so the two
/// views of the same report disagree — which is how findings go missing with nobody editing them.
fn check_code_fences(report: &Report, out: &mut Outcome) {
    let Some(line) = report.unclosed_fence else {
        return;
    };
    out.errors.push(Finding {
        path: path_of(&report.stem),
        line,
        rule: "unbalanced-code-fence",
        message: "a ``` code fence opens here and is never closed; every heading below it renders \
                  as fenced prose, so findings read as filed while being invisible"
            .to_owned(),
    });
}

/// The costliest shape and the most mechanical to fix: a `## Resolution` section instead of a
/// `- Resolution:` bullet. Only the bullet seeds the ledger, so a finding closed this way keeps
/// queueing and gets re-dispatched and re-investigated at full cost.
///
/// A REOPENED finding is exempt: its `- Reopened:` bullet already states, inside its body, that it
/// is open, so an older resolution section is history rather than a hidden close.
fn check_resolution_sections(report: &Report, out: &mut Outcome) {
    for section in &report.resolution_sections {
        let message = if let Some(id) = &section.names {
            let Some(finding) = report
                .findings
                .iter()
                .find(|finding| &finding.local_id == id)
            else {
                continue;
            };
            if !finding.section.is_actionable()
                || finding.reopened.is_some()
                || matches!(finding.resolution, Some(ResolutionMark::Bullet(_)))
            {
                continue;
            }
            format!(
                "`## {}` closes {id} from outside its body; the ledger reads only the bullet \
                 form, so write `- Resolution: <what changed, file:line>` as a bullet inside \
                 `## {id}: ...` (line {}) and delete this section",
                section.heading, finding.line
            )
        } else {
            let open: Vec<&str> = report
                .findings
                .iter()
                .filter(|finding| {
                    finding.section.is_actionable()
                        && !finding.is_resolved()
                        && finding.reopened.is_none()
                })
                .map(|finding| finding.local_id.as_str())
                .collect();
            if open.is_empty() {
                continue;
            }
            format!(
                "`## {}` names no finding, so it closes none: {} still read{} OPEN; write \
                 `- Resolution: <what changed, file:line>` as a bullet inside each finding this \
                 section covers",
                section.heading,
                list_ids(&open),
                if open.len() == 1 { "s" } else { "" },
            )
        };
        out.errors.push(Finding {
            path: path_of(&report.stem),
            line: section.line,
            rule: "resolution-section-not-bullet",
            message,
        });
    }
}

/// Renders a finding-id list, truncated so one bad report cannot produce an unreadable line.
fn list_ids(ids: &[&str]) -> String {
    let head = ids
        .iter()
        .take(MAX_LISTED_IDS)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    match ids.len().checked_sub(MAX_LISTED_IDS) {
        Some(rest) if rest > 0 => format!("{head} and {rest} more"),
        _ => head,
    }
}

/// The three checks a report fails on its own shape, before the ledger is consulted.
fn check_report_shape(reports: &[Report], out: &mut Outcome) {
    for report in reports {
        check_duplicate_ids(report, out);
        check_stranded_findings(report, out);
        check_code_fences(report, out);
        check_resolution_sections(report, out);
    }
}

/// Checks the ledger against itself and against the corpus.
fn check_ledger(reports: &[Report], led: &Ledger, out: &mut Outcome) {
    // The evidence bar. A FIXED row nobody can re-check is an unverified claim.
    for row in led.unevidenced() {
        out.errors.push(Finding {
            path: crate::ledger::LEDGER_PATH.to_owned(),
            line: 0,
            rule: "unevidenced-state",
            message: format!(
                "{} is {} with no evidence; state it or set it back to OPEN",
                row.id,
                row.state.label()
            ),
        });
    }

    // A ledger row whose finding vanished means a report was renumbered or deleted under it, and
    // its triage judgment is now attached to nothing.
    let known: BTreeSet<&str> = reports
        .iter()
        .flat_map(|report| report.findings.iter())
        .filter(|finding| finding.section.is_actionable())
        .map(|finding| finding.id.as_str())
        .collect();
    for row in led.rows.values() {
        if !known.contains(row.id.as_str()) {
            out.errors.push(Finding {
                path: crate::ledger::LEDGER_PATH.to_owned(),
                line: 0,
                rule: "orphan-row",
                message: format!(
                    "{} has no matching actionable finding in {}",
                    row.id,
                    path_of(&row.report)
                ),
            });
        }
    }

    for report in reports {
        for finding in report
            .findings
            .iter()
            .filter(|finding| finding.section.is_actionable())
        {
            // A finding the ledger never learned about is work invisible to the burndown.
            let Some(row) = led.rows.get(&finding.id) else {
                out.errors.push(Finding {
                    path: path_of(&report.stem),
                    line: finding.line,
                    rule: "unledgered-finding",
                    message: format!("{} is not in the ledger; run `parity seed`", finding.id),
                });
                continue;
            };
            // Prose and ledger disagreeing means one was updated without the other.
            if finding.is_resolved() && row.state == State::Open {
                out.warnings.push(Finding {
                    path: path_of(&report.stem),
                    line: finding.line,
                    rule: "report-ahead-of-ledger",
                    message: format!(
                        "{} is marked resolved in prose but OPEN in the ledger",
                        finding.id
                    ),
                });
            }
        }
        check_ledger_ahead(report, led, out);
    }
}

/// The inverse of `report-ahead-of-ledger`: findings the ledger has closed while the prose still
/// reads as open work. A fixer dispatched on such a report re-investigates them, which is the same
/// bill `resolution-section-not-bullet` exists to stop.
///
/// It is a **warning, not an error**, and **one per report, not one per finding**. `parity triage`
/// deliberately records a fix in the ledger with its own evidence — `ledger.rs` states the split:
/// the reports are prose evidence, the ledger is status — so demanding a matching report edit in
/// the same breath would make honest triage the expensive path. And per finding it would be 425
/// lines over the current corpus, drowning every other rule; per report it is 128 lines that each
/// tell a fixer something before they open the file.
fn check_ledger_ahead(report: &Report, led: &Ledger, out: &mut Outcome) {
    let stale: Vec<&str> = report
        .findings
        .iter()
        .filter(|finding| finding.section.is_actionable() && !finding.is_resolved())
        .filter(|finding| {
            led.rows
                .get(&finding.id)
                .is_some_and(|row| row.state == State::Fixed)
        })
        .map(|finding| finding.local_id.as_str())
        .collect();
    if stale.is_empty() {
        return;
    }
    out.warnings.push(Finding {
        path: path_of(&report.stem),
        line: 1,
        rule: "ledger-ahead-of-report",
        message: format!(
            "{} finding(s) ({}) are FIXED in the ledger but the report records no resolution; \
             copy the ledger evidence back as a `- Resolution:` bullet so the next reader does not \
             re-investigate them",
            stale.len(),
            list_ids(&stale),
        ),
    });
}

/// Runs every consistency check.
#[must_use]
pub fn check(reports: &[Report], led: &Ledger) -> Outcome {
    let mut out = Outcome::default();
    check_parse_warnings(reports, &mut out);
    check_report_shape(reports, &mut out);
    check_declared_status(reports, &mut out);
    check_ledger(reports, led, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::Ledger;
    use crate::report;

    /// The contradiction that motivated the whole tool.
    #[test]
    fn a_report_claiming_fixed_while_findings_are_open_is_an_error() {
        // Arrange
        let text = "---\nstatus: FIXED\n---\n# Findings\n## F1: still broken [severity: major]\n";
        let reports = vec![report::parse("sample", text)];
        let mut led = Ledger::default();
        led.merge(
            &reports
                .iter()
                .flat_map(|r| r.findings.clone())
                .collect::<Vec<_>>(),
        );

        // Act
        let out = check(&reports, &led);

        // Assert
        assert!(
            out.errors
                .iter()
                .any(|f| f.rule == "status-contradicts-findings"),
            "the contradiction is a hard failure, got {:?}",
            out.errors
        );
    }

    /// The `entities__Player_regen` shape: prose says DIVERGENT, every finding is actually closed.
    #[test]
    fn a_report_still_saying_divergent_with_all_findings_closed_is_flagged_stale() {
        // Arrange
        let text = "---\nstatus: DIVERGENT\n---\n# Findings\n\
             ## F1: sitting regen [severity: minor]\n- Resolution: world.rs:20266.\n";
        let reports = vec![report::parse("entities__Player_regen", text)];
        let mut led = Ledger::default();
        led.merge(
            &reports
                .iter()
                .flat_map(|r| r.findings.clone())
                .collect::<Vec<_>>(),
        );

        // Act
        let out = check(&reports, &led);

        // Assert
        assert!(
            out.warnings.iter().any(|f| f.rule == "status-stale"),
            "the stale frontmatter is surfaced, got {:?}",
            out.warnings
        );
        assert!(out.errors.is_empty(), "but it is not a hard failure");
    }

    /// A finding nobody seeded is work the burndown cannot see.
    #[test]
    fn a_finding_missing_from_the_ledger_is_an_error() {
        // Arrange
        let reports = vec![report::parse(
            "sample",
            "# Findings\n## F1: a divergence [severity: major]\n",
        )];

        // Act
        let out = check(&reports, &Ledger::default());

        // Assert
        assert!(
            out.errors.iter().any(|f| f.rule == "unledgered-finding"),
            "an unseeded finding fails the check, got {:?}",
            out.errors
        );
    }

    /// A ledger row whose finding disappeared has a judgment attached to nothing.
    #[test]
    fn a_ledger_row_with_no_surviving_finding_is_an_error() {
        // Arrange
        let mut led = Ledger::default();
        led.merge(
            &report::parse(
                "sample",
                "# Findings\n## F1: gone tomorrow [severity: major]\n",
            )
            .findings,
        );
        let reports = vec![report::parse("sample", "# Findings\n")];

        // Act
        let out = check(&reports, &led);

        // Assert
        assert!(
            out.errors.iter().any(|f| f.rule == "orphan-row"),
            "the orphaned row is reported, got {:?}",
            out.errors
        );
    }

    /// Two findings under one id: the second is invisible to every tool, and a resolution written
    /// for it lands on the first. One such collision was created by two agents picking the same
    /// next-free id within an hour of each other.
    #[test]
    fn a_second_finding_reusing_an_id_is_an_error() {
        // Arrange
        let text = "---\narea: handlers\nstatus: DIVERGENT\nchecked: 2026-06-14\n---\n\n\
             # Findings\n\n\
             ## F5: the first one [severity: minor]\n\
             - Rust: crates/world-core/src/world.rs:1 (`a`).\n\n\
             ## F5: a different defect, same id [severity: minor]\n\
             - Rust: crates/world-core/src/world.rs:2 (`b`).\n";
        let report = crate::report::parse("handlers__QueryHandler", text);
        let mut out = Outcome::default();

        // Act
        check_duplicate_ids(&report, &mut out);

        // Assert
        let hit = out
            .errors
            .iter()
            .find(|finding| finding.rule == "duplicate-finding-id")
            .unwrap_or_else(|| panic!("the reused id is an error, got {:?}", out.errors));
        assert_eq!(
            hit.line, 12,
            "it points at the SECOND heading, not the first"
        );
    }

    /// Shape 1: six findings were appended after `# Coverage` and were absent from the ledger
    /// entirely while reading as filed to a human. `parity seed` only ledgers `# Findings`.
    #[test]
    fn a_finding_heading_outside_the_findings_section_is_an_error() {
        // Arrange
        let text = "---\nstatus: DIVERGENT\n---\n\
             # Findings\n\
             ## F1: a real divergence [severity: major]\n\
             # Coverage\n\
             ## F2: appended after the wrong heading [severity: major]\n";
        let reports = vec![report::parse("sample", text)];
        let mut led = Ledger::default();
        led.merge(
            &reports
                .iter()
                .flat_map(|r| r.findings.clone())
                .collect::<Vec<_>>(),
        );

        // Act
        let out = check(&reports, &led);

        // Assert
        let hit = out
            .errors
            .iter()
            .find(|f| f.rule == "finding-outside-findings")
            .unwrap_or_else(|| panic!("the stranded heading is an error, got {:?}", out.errors));
        assert_eq!(hit.line, 7, "the error points at the stranded heading");
        assert!(
            hit.message.contains("F2") && hit.message.contains("Coverage"),
            "it names the id and the section it is stranded under, got {}",
            hit.message
        );
    }

    /// The parked buckets are a documented convention, not an accident: flagging them would drown
    /// the real strandings in noise and push authors to stop parking findings at all.
    #[test]
    fn a_finding_parked_in_a_recognised_bucket_is_not_stranded() {
        // Arrange
        let text = "---\nstatus: DIVERGENT\n---\n\
             # Findings\n## F1: a real divergence [severity: major]\n\
             # Acknowledged divergences\n## A1: kept on purpose [severity: minor]\n\
             # Deferred (tracked)\n## F9: owned elsewhere [severity: minor]\n\
             # Out of scope\n## F8: anticheat [severity: minor]\n";
        let reports = vec![report::parse("sample", text)];
        let mut led = Ledger::default();
        led.merge(
            &reports
                .iter()
                .flat_map(|r| r.findings.clone())
                .collect::<Vec<_>>(),
        );

        // Act
        let out = check(&reports, &led);

        // Assert
        assert!(
            out.errors
                .iter()
                .all(|f| f.rule != "finding-outside-findings"),
            "a deliberate bucket is not a stranding, got {:?}",
            out.errors
        );
    }

    /// Shape 2: two unmatched fences turned every heading below them into fenced prose.
    #[test]
    fn an_unclosed_code_fence_is_an_error() {
        // Arrange
        let text = "---\nstatus: DIVERGENT\n---\n\
             # Findings\n\
             ## F1: a real divergence [severity: major]\n\
             ```rust\n\
             let x = 1;\n\
             ## F2: swallowed by the fence [severity: major]\n";
        let reports = vec![report::parse("sample", text)];
        let mut led = Ledger::default();
        led.merge(
            &reports
                .iter()
                .flat_map(|r| r.findings.clone())
                .collect::<Vec<_>>(),
        );

        // Act
        let out = check(&reports, &led);

        // Assert
        let hit = out
            .errors
            .iter()
            .find(|f| f.rule == "unbalanced-code-fence")
            .unwrap_or_else(|| panic!("the unclosed fence is an error, got {:?}", out.errors));
        assert_eq!(hit.line, 6, "the error points at the opening fence");
    }

    /// Shape 3, the expensive one: twelve findings were fully fixed under a `## Resolution` section
    /// and still read OPEN, so they were re-dispatched and re-investigated.
    #[test]
    fn a_resolution_section_without_the_bullet_is_an_error() {
        // Arrange
        let text = "---\nstatus: DIVERGENT\n---\n\
             # Findings\n\
             ## F1: closed by a named section [severity: major]\n\
             ## F2: closed by a bare section [severity: major]\n\
             # Notes\n\
             ## Resolution (F1)\n\
             Landed in world.rs:100.\n\
             ## Resolution (2026-06-22, all on `main`)\n\
             F2 landed too.\n";
        let reports = vec![report::parse("sample", text)];
        let mut led = Ledger::default();
        led.merge(
            &reports
                .iter()
                .flat_map(|r| r.findings.clone())
                .collect::<Vec<_>>(),
        );

        // Act
        let out = check(&reports, &led);
        let hits: Vec<&Finding> = out
            .errors
            .iter()
            .filter(|f| f.rule == "resolution-section-not-bullet")
            .collect();

        // Assert
        assert_eq!(
            hits.len(),
            2,
            "both the named and the bare section are reported, got {:?}",
            out.errors
        );
        assert!(
            hits.iter().all(|f| f.message.contains("- Resolution:")),
            "each message names the bullet form that actually closes a finding, got {hits:?}"
        );
        assert!(
            hits.iter().any(|f| f.line == 8) && hits.iter().any(|f| f.line == 10),
            "each points at its own heading, got {hits:?}"
        );
    }

    /// A finding a later audit reopened says so in its own body, so the resolution sections written
    /// before the reopening are history, not a hidden close.
    #[test]
    fn a_resolution_section_beside_a_reopened_finding_is_not_reported() {
        // Arrange
        let text = "---\nstatus: DIVERGENT\n---\n\
             # Findings\n\
             ## F1: fixed, then found partial [severity: major]\n\
             - Resolution: world.rs:100.\n\
             - Reopened: DEEP_W0b, the guard is still missing.\n\
             ## Resolution (F1)\n\
             The original close.\n\
             # Notes\n\
             ## Resolution (2026-06-22)\n\
             Landed in one batch.\n";
        let reports = vec![report::parse("sample", text)];
        let mut led = Ledger::default();
        led.merge(
            &reports
                .iter()
                .flat_map(|r| r.findings.clone())
                .collect::<Vec<_>>(),
        );

        // Act
        let out = check(&reports, &led);

        // Assert
        assert!(
            out.errors
                .iter()
                .all(|f| f.rule != "resolution-section-not-bullet"),
            "the reopening is explicit, so nothing is hidden, got {:?}",
            out.errors
        );
    }

    /// A bare `## Resolution` above findings that all carry bullets is narrative, not a lie.
    #[test]
    fn a_resolution_section_over_fully_bulleted_findings_is_not_reported() {
        // Arrange
        let text = "---\nstatus: FIXED\n---\n\
             # Findings\n\
             ## F1: closed properly [severity: major]\n\
             - Resolution: world.rs:100.\n\
             # Notes\n\
             ## Resolution (2026-06-22)\n\
             Both landed in one batch.\n";
        let reports = vec![report::parse("sample", text)];
        let mut led = Ledger::default();
        led.merge(
            &reports
                .iter()
                .flat_map(|r| r.findings.clone())
                .collect::<Vec<_>>(),
        );

        // Act
        let out = check(&reports, &led);

        // Assert
        assert!(
            out.errors
                .iter()
                .all(|f| f.rule != "resolution-section-not-bullet"),
            "nothing is hidden, so nothing is reported, got {:?}",
            out.errors
        );
    }

    /// Shape 4's detectable half: the ledger closed findings the prose still reads as open, so a
    /// fixer sent at this report re-investigates them. Reported once per report — see
    /// `check_ledger_ahead` for why per finding would be unreadable.
    #[test]
    fn a_ledger_row_fixed_with_no_resolution_in_prose_is_a_warning() {
        // Arrange
        let text = "---\nstatus: DIVERGENT\n---\n\
             # Findings\n## F1: a divergence [severity: major]\n\
             ## F2: another [severity: minor]\n";
        let reports = vec![report::parse("sample", text)];
        let mut led = Ledger::default();
        led.merge(
            &reports
                .iter()
                .flat_map(|r| r.findings.clone())
                .collect::<Vec<_>>(),
        );
        for id in ["sample#F1", "sample#F2"] {
            let row = led.rows.get_mut(id).expect("the row seeded");
            row.state = State::Fixed;
            row.evidence = "world.rs:100 applies the multiplier".to_owned();
        }

        // Act
        let out = check(&reports, &led);
        let hits: Vec<&Finding> = out
            .warnings
            .iter()
            .filter(|f| f.rule == "ledger-ahead-of-report")
            .collect();

        // Assert
        assert_eq!(
            hits.len(),
            1,
            "one warning per report, not per finding, got {:?}",
            out.warnings
        );
        assert!(
            hits.first()
                .is_some_and(|f| f.message.contains("F1, F2") && f.message.contains('2')),
            "and it names every finding the prose has not caught up with, got {hits:?}"
        );
        assert!(
            out.errors.is_empty(),
            "but `parity triage` is allowed to run ahead of the prose, got {:?}",
            out.errors
        );
    }

    /// A clean corpus produces no hard failures — the check must be satisfiable.
    #[test]
    fn a_consistent_corpus_and_ledger_report_no_errors() {
        // Arrange
        let text = "---\nstatus: DIVERGENT\nchecked: 2026-06-14\n---\n\
             # Findings\n## F1: a divergence [severity: major]\n\
             - Rust: crates/world-core/src/world.rs:100 (`x`).\n";
        let reports = vec![report::parse("sample", text)];
        let mut led = Ledger::default();
        led.merge(
            &reports
                .iter()
                .flat_map(|r| r.findings.clone())
                .collect::<Vec<_>>(),
        );

        // Act
        let out = check(&reports, &led);

        // Assert
        assert!(
            out.errors.is_empty(),
            "a consistent pair is clean, got {:?}",
            out.errors
        );
    }
}
