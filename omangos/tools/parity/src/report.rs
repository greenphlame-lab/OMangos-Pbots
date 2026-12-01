//! Parses the sweep reports in `reports/parity/` into structured findings.
//!
//! The corpus is hand-written markdown accumulated over 26 sweep batches, so it is inconsistent in
//! every way a corpus can be: 29 files have no frontmatter, severities are spelled `major` / `Med` /
//! `High` / free prose, and "this finding is resolved" is recorded four different ways. The parser
//! is deliberately tolerant — a file it cannot understand yields warnings, never an error, because
//! aborting the whole campaign ledger over one malformed report would be worse than reporting the
//! gap. Everything it cannot classify surfaces through `parity drift`.

use std::collections::BTreeMap;

/// Where in a report a finding was written down. The section is what makes a finding *actionable*:
/// the sweep contract puts confirmed divergences under `# Findings` and parks the rest under
/// `# Deferred` / `# Acknowledged divergences` / `# Out of scope`, which must never enter a fix
/// queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Section {
    /// `# Findings` — confirmed divergences, the only actionable bucket.
    Findings,
    /// `# Flagged (needs judgment)` — real but undecided.
    Flagged,
    /// `# Untestable`.
    Untestable,
    /// `# Acknowledged divergences` — deliberate, do not "fix".
    Acknowledged,
    /// `# Deferred (tracked)` — real, owned elsewhere.
    Deferred,
    /// `# Out of scope`.
    OutOfScope,
    /// `# Verified-faithful` — checked and holds.
    VerifiedFaithful,
    /// Anything else (`# Summary`, `# Coverage`, `# Ledger & tag discrepancies`, ...).
    Other(String),
}

impl Section {
    /// Classifies a `# ` heading. Matching is prefix-based because the headings carry parenthetical
    /// tails (`# Findings (CONFIRMED-DIVERGENCE — passed all four gates)`).
    fn parse(heading: &str) -> Self {
        let lower = heading.trim().to_lowercase();
        if lower.starts_with("findings") {
            Self::Findings
        } else if lower.starts_with("flagged") {
            Self::Flagged
        } else if lower.starts_with("untestable") {
            Self::Untestable
        } else if lower.starts_with("acknowledged") {
            Self::Acknowledged
        } else if lower.starts_with("deferred") {
            Self::Deferred
        } else if lower.starts_with("out of scope") {
            Self::OutOfScope
        } else if lower.starts_with("verified-faithful") || lower.starts_with("verified faithful") {
            Self::VerifiedFaithful
        } else {
            Self::Other(heading.trim().to_owned())
        }
    }

    /// Whether findings in this section belong in the fix queue.
    #[must_use]
    pub fn is_actionable(&self) -> bool {
        matches!(self, Self::Findings)
    }

    /// A short stable label for the ledger and reports.
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Findings => "Findings",
            Self::Flagged => "Flagged",
            Self::Untestable => "Untestable",
            Self::Acknowledged => "Acknowledged",
            Self::Deferred => "Deferred",
            Self::OutOfScope => "OutOfScope",
            Self::VerifiedFaithful => "VerifiedFaithful",
            Self::Other(name) => name,
        }
    }
}

/// Normalised severity. The corpus spells these many ways; anything unrecognised becomes
/// `Unclassified` **and** raises a warning rather than being silently bucketed as minor — a
/// mis-bucketed major is exactly the kind of quiet loss this ledger exists to prevent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Nothing above this.
    Critical,
    /// Player-visible breakage.
    Major,
    /// Cosmetic or rarely reached.
    Minor,
    /// Present but unreadable.
    Unclassified,
}

impl Severity {
    /// Maps the corpus's severity vocabulary onto the normalised scale.
    ///
    /// Two vocabularies are in use. The sweep reports say `major` / `minor`; the dungeon audits say
    /// `broken-visible` / `broken-subtle` / `cosmetic`, which is the sharper of the two —
    /// "broken-visible" means a player can see it go wrong, and that is exactly the signal the
    /// ranking wants. Several tags also carry trailing prose (`minor, FLAGGED-NEEDS-JUDGMENT`,
    /// `major for 41/98, minor for 28/29`), so this scans for the strongest keyword present rather
    /// than demanding an exact match.
    fn parse(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_lowercase();
        if lower.is_empty() {
            return None;
        }
        if lower.contains("critical") {
            return Some(Self::Critical);
        }
        // `broken-obvious` is the dungeon-audit vocabulary's other spelling of `broken-visible` —
        // same meaning (a player can see it go wrong), used by two reports. Without it they rank
        // `Unclassified` (weight 5) instead of major (weight 10) and sort below minors.
        if lower.contains("broken-visible")
            || lower.contains("broken-obvious")
            || lower.contains("major")
            || lower.contains("high")
        {
            return Some(Self::Major);
        }
        if lower.contains("broken-subtle")
            || lower.contains("minor")
            || lower.contains("cosmetic")
            || lower.contains("medium")
            || lower.contains("med")
            || lower.contains("low")
            || lower.contains("trivial")
        {
            return Some(Self::Minor);
        }
        // The third vocabulary: a heading kept in the `## Fn` numbering for provenance whose body
        // concludes the port MATCHES, so no severity applies. `AURA_STACKING_SWEEP#F6` is the live
        // example — it ends "VERDICT: MATCH" and the ledger already carries it REFUTED. These are
        // deliberately `Unclassified` rather than `Minor`: they are not small divergences, they are
        // not divergences. Matched on the explicit spelling rather than a bare "none" so a genuine
        // typo still warns.
        if lower.contains("faithful-divergence") || lower.contains("no divergence") {
            return Some(Self::Unclassified);
        }
        None
    }

    /// The lowercase name used in the ledger's `sev` column.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::Major => "major",
            Self::Minor => "minor",
            Self::Unclassified => "unclassified",
        }
    }

    /// Ranking weight. Deliberately crude — its only job is to order a list.
    #[must_use]
    pub fn weight(self) -> u32 {
        match self {
            Self::Critical => 100,
            Self::Major => 10,
            Self::Minor => 1,
            Self::Unclassified => 5,
        }
    }
}

/// How a report recorded that a finding was resolved. Four conventions accumulated across the
/// batches; all four must be recognised or the ledger over-counts the backlog by hundreds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolutionMark {
    /// `- Resolution: <text>` bullet inside the finding body (the `/parity-fix` contract).
    Bullet(String),
    /// `[FIXED <sha>]` / `[FIXED — <prose>]` inline marker (the dungeon-audit convention).
    Inline(String),
    /// `**F3 FIXED**` inline emphasis naming the finding.
    Emphasis(String),
    /// A `## Resolution` / `## Resolution (F3)` section elsewhere in the report.
    SectionHeading(String),
}

impl ResolutionMark {
    /// The recorded evidence text, whatever form it arrived in.
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::Bullet(text)
            | Self::Inline(text)
            | Self::Emphasis(text)
            | Self::SectionHeading(text) => text,
        }
    }
}

/// A `## Resolution`-shaped heading, recorded wherever it appears.
///
/// It is kept even when it names no finding — *especially* then. Only the `- Resolution:` bullet
/// and a `## Resolution (F3)` heading close anything; a bare `## Resolution (2026-06-22)` reads to
/// a human as "this batch is done" while every finding under it stays OPEN in the ledger, which is
/// how a dozen closed findings were re-dispatched and re-investigated. `parity drift` turns these
/// into the `resolution-section-not-bullet` error.
#[derive(Clone, Debug)]
pub struct ResolutionSection {
    /// 1-indexed line of the heading.
    pub line: usize,
    /// The heading text as written, without its leading `##`.
    pub heading: String,
    /// The local finding id in the heading's parentheses, when it holds exactly one.
    pub names: Option<String>,
}

/// A reference to code, recovered from a `- C++:` or `- Rust:` bullet.
#[derive(Clone, Debug, Default)]
pub struct CodeRef {
    /// The path as written, e.g. `crates/world-core/src/world.rs`.
    pub path: String,
    /// The whole bullet text, kept because line numbers in this corpus are stale and the prose
    /// around them is what actually locates the code.
    pub raw: String,
}

/// One numbered finding.
#[derive(Clone, Debug)]
pub struct Finding {
    /// `<report-stem>#<native id>`, e.g. `combat__Unit_DealDamage#F7`.
    pub id: String,
    /// The report file stem.
    pub report: String,
    /// The native id within the report (`F7`, `ES-1`, `G-18`).
    pub local_id: String,
    /// Heading text with the id and severity tag stripped.
    pub title: String,
    /// Normalised severity.
    pub severity: Severity,
    /// The severity exactly as written, for auditing the normalisation.
    pub severity_raw: String,
    /// Which report section it sits under.
    pub section: Section,
    /// `- C++:` bullets.
    pub cpp: Vec<CodeRef>,
    /// `- Rust:` bullets.
    pub rust: Vec<CodeRef>,
    /// `- Difference:` text — the best source of a plain-language player symptom.
    pub difference: Option<String>,
    /// `- Suggested fix:` text.
    pub suggested_fix: Option<String>,
    /// `- Reachability:` text, present on only a small minority of findings.
    pub reachability: Option<String>,
    /// Whichever resolution convention marked this finding done, if any.
    pub resolution: Option<ResolutionMark>,
    /// `- Reopened:` text: a later audit found the resolution does not hold. It cancels every
    /// resolution written ABOVE it; a `- Resolution:` below it closes the finding again.
    pub reopened: Option<String>,
    /// 1-indexed line of the heading, for `parity show`.
    pub line: usize,
}

impl Finding {
    /// Whether the report itself claims this finding is resolved.
    #[must_use]
    pub fn is_resolved(&self) -> bool {
        self.resolution.is_some()
    }
}

/// A problem the parser met but recovered from.
#[derive(Clone, Debug)]
pub struct Warning {
    /// Report file stem.
    pub report: String,
    /// 1-indexed line, where meaningful.
    pub line: usize,
    /// Machine-greppable rule name.
    pub rule: &'static str,
    /// Human-readable detail.
    pub detail: String,
}

/// One parsed report.
#[derive(Clone, Debug)]
pub struct Report {
    /// File stem, e.g. `combat__Unit_DealDamage`.
    pub stem: String,
    /// Frontmatter keys, verbatim. Empty for the 29 files that have none.
    pub front: BTreeMap<String, String>,
    /// Findings in file order.
    pub findings: Vec<Finding>,
    /// `## Resolution`-shaped headings in file order, whether or not they name a finding.
    pub resolution_sections: Vec<ResolutionSection>,
    /// 1-indexed line of a triple-backtick fence that is never closed. An odd fence count leaves
    /// every heading below it inside a code block for every reader but this parser.
    pub unclosed_fence: Option<usize>,
    /// Recoverable parse problems.
    pub warnings: Vec<Warning>,
}

impl Report {
    /// The declared `status:` frontmatter value, uppercased, if any.
    #[must_use]
    pub fn declared_status(&self) -> Option<String> {
        self.front.get("status").map(|s| {
            s.split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches(&[',', ':'][..])
                .to_uppercase()
        })
    }

    /// The `checked:` date, if present and parseable.
    #[must_use]
    pub fn checked(&self) -> Option<jiff::civil::Date> {
        self.front.get("checked")?.trim().parse().ok()
    }
}

/// Splits `## F3: Title [severity: major]` into its id, title and raw severity.
///
/// Returns `None` for headings that merely *look* numbered but are prose, such as
/// `## F4 assessment — minor tail (2026-06-14)`. The discriminator is the `:` or `.` immediately
/// after the id: every real finding heading has one, and the prose headings do not.
fn parse_finding_heading(rest: &str) -> Option<(String, String, Option<String>)> {
    let trimmed = rest.trim_start();
    let end = trimmed.find([':', '.'])?;
    let id = trimmed.get(..end)?.trim();
    if !is_finding_id(id) {
        return None;
    }
    let tail = trimmed.get(end + 1..).unwrap_or("").trim();
    let (title, severity) = match split_severity_tag(tail) {
        Some((title, sev)) => (title, Some(sev)),
        None => (tail.to_owned(), None),
    };
    Some((id.to_owned(), title, severity))
}

/// A finding id is 1-4 uppercase letters, an optional hyphen, then digits: `F7`, `ES-1`, `BRD-12`.
fn is_finding_id(candidate: &str) -> bool {
    let mut letters = 0_usize;
    let mut digits = 0_usize;
    let mut seen_hyphen = false;
    for ch in candidate.chars() {
        if ch.is_ascii_uppercase() && digits == 0 && !seen_hyphen {
            letters += 1;
        } else if ch == '-' && letters > 0 && digits == 0 && !seen_hyphen {
            seen_hyphen = true;
        } else if ch.is_ascii_digit() && letters > 0 {
            digits += 1;
        } else {
            return false;
        }
    }
    (1..=4).contains(&letters) && digits > 0
}

/// Pulls a trailing severity tag off a heading, returning the title without it.
///
/// Two spellings are in the corpus and both are load-bearing. The sweep reports write
/// `[severity: major]`; the dungeon audits write the grade bare, as `[broken-visible]`,
/// `[broken-subtle]` or `[cosmetic]`. Only the first was recognised, so every dungeon-audit
/// finding parsed as `Unclassified` — 33 of them arrived that way the day the audits were first
/// seeded, ranking below genuine minors despite `broken-visible` being the sharper grade of the
/// two vocabularies. A bare bracket is accepted only when its whole contents are a grade
/// [`Severity::parse`] recognises, so an ordinary trailing bracket in a title is left alone.
fn split_severity_tag(text: &str) -> Option<(String, String)> {
    let open = text.rfind('[')?;
    let close = text.get(open..)?.find(']')? + open;
    let inner = text.get(open + 1..close)?;
    let value = match inner.split_once(':') {
        Some((key, value)) if key.trim().eq_ignore_ascii_case("severity") => value,
        // A bare grade: `[broken-visible]`. Anything else keeps its bracket in the title.
        None if Severity::parse(inner).is_some() => inner,
        Some(_) | None => return None,
    };
    let mut title = String::new();
    title.push_str(text.get(..open).unwrap_or("").trim());
    title.push_str(text.get(close + 1..).unwrap_or("").trim_end());
    Some((title.trim().to_owned(), value.trim().to_owned()))
}

/// Finds an `[FIXED ...]` marker and returns its contents.
fn inline_fixed_marker(line: &str) -> Option<String> {
    let start = line.find("[FIXED")?;
    let rest = line.get(start + 1..)?;
    let end = rest.find(']').unwrap_or(rest.len());
    Some(rest.get(..end).unwrap_or(rest).trim().to_owned())
}

/// Finds a `**F3 FIXED**`-style marker and returns the finding id it names.
fn emphasis_fixed_marker(line: &str) -> Option<(String, String)> {
    let start = line.find("**")?;
    let rest = line.get(start + 2..)?;
    let end = rest.find("**")?;
    let inner = rest.get(..end)?.trim();
    let (id, tail) = inner.split_once(char::is_whitespace)?;
    if !tail.trim().to_uppercase().starts_with("FIXED") || !is_finding_id(id) {
        return None;
    }
    Some((id.to_owned(), inner.to_owned()))
}

/// Recognised `- Label:` bullets inside a finding body.
///
/// The corpus emphasises some of these — `- **Resolution: FIXED.**` — and 41 bullets across 13
/// reports are written that way. Reading only the plain form made `parity drift` report those
/// findings as unresolved and would have let a writer append a SECOND resolution to an
/// already-closed finding, so the leading `**` is stripped before matching. The trailing `**` stays
/// in the captured value: it is prose, and the value is only ever displayed.
fn bullet_label(line: &str) -> Option<(&'static str, String)> {
    let body = line
        .trim_start()
        .strip_prefix("- ")?
        .trim_start_matches('*');
    for label in [
        "C++",
        "Rust",
        "Difference",
        "Suggested fix",
        "Reachability",
        "Resolution",
        "Reopened",
    ] {
        if let Some(rest) = body.strip_prefix(label) {
            // A qualifier may sit between the label and the colon — `- Resolution (2026-08-01):`,
            // `- Resolution (the purge half):`, `- **Resolution (FIXED, 2026-07-02)**:`. 21 bullets
            // across the corpus are written that way, and reading only the bare `Label:` form left
            // them looking unresolved. The emphasis close (`**`) may also precede the colon.
            let rest = rest.strip_prefix(" (").map_or(rest, |after| {
                after.find(')').map_or(rest, |end| &after[end + 1..])
            });
            let rest = rest.trim_start_matches('*');
            if let Some(value) = rest.strip_prefix(':') {
                return Some((label, value.trim().to_owned()));
            }
        }
    }
    None
}

/// Pulls the leading path-looking token out of a `- C++:` / `- Rust:` bullet.
fn code_ref(raw: &str) -> CodeRef {
    let path = raw
        .split_whitespace()
        .find(|token| token.contains('/') && token.contains('.'))
        .unwrap_or("")
        .trim_end_matches([',', ';', ')'])
        .split(':')
        .next()
        .unwrap_or("")
        .to_owned();
    CodeRef {
        path,
        raw: raw.to_owned(),
    }
}

/// Reads the leading `---` frontmatter block, returning the line the body starts on.
///
/// 29 reports have no frontmatter at all, so an absent block is normal, not an error.
fn parse_frontmatter(lines: &[&str], front: &mut BTreeMap<String, String>) -> usize {
    if lines.first().map(|line| line.trim()) != Some("---") {
        return 0;
    }
    let mut cursor = 1_usize;
    while let Some(line) = lines.get(cursor) {
        cursor += 1;
        if line.trim() == "---" {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            front.insert(key.trim().to_lowercase(), value.trim().to_owned());
        }
    }
    cursor
}

/// Normalises a heading's severity tag, recording a warning for anything unrecognised.
fn resolve_severity(
    raw: Option<&str>,
    stem: &str,
    line: usize,
    warnings: &mut Vec<Warning>,
) -> Severity {
    let Some(raw) = raw else {
        return Severity::Unclassified;
    };
    if let Some(severity) = Severity::parse(raw) {
        return severity;
    }
    warnings.push(Warning {
        report: stem.to_owned(),
        line,
        rule: "unknown-severity",
        detail: format!("`{raw}` is not a recognised severity"),
    });
    Severity::Unclassified
}

/// Applies a `- Label:` bullet to the finding currently being read.
fn apply_bullet(current: &mut Finding, label: &str, value: String) {
    match label {
        "C++" => current.cpp.push(code_ref(&value)),
        "Rust" => current.rust.push(code_ref(&value)),
        "Difference" => current.difference = Some(value),
        "Suggested fix" => current.suggested_fix = Some(value),
        "Reachability" => current.reachability = Some(value),
        "Resolution" => current.resolution = Some(ResolutionMark::Bullet(value)),
        "Reopened" => {
            current.resolution = None;
            current.reopened = Some(value);
        }
        _ => {}
    }
}

/// Handles a `## `/`### ` heading, returning true if it was consumed.
///
/// `## Resolution (F3)` attributes to F3; a bare `## Resolution` is report-level and deliberately
/// ignored — it names no finding, so crediting it to one would be a guess.
fn handle_subheading(
    heading: &str,
    stem: &str,
    line: usize,
    section: &Section,
    report: &mut Report,
    detached: &mut BTreeMap<String, ResolutionMark>,
) {
    if heading
        .trim_start()
        .to_lowercase()
        .starts_with("resolution")
    {
        let mut credited = None;
        if let Some(open) = heading.find('(')
            && let Some(close) = heading.get(open..).and_then(|rest| rest.find(')'))
        {
            let named = heading.get(open + 1..open + close).unwrap_or("").trim();
            if is_finding_id(named) {
                detached.insert(
                    named.to_owned(),
                    ResolutionMark::SectionHeading(heading.trim().to_owned()),
                );
                credited = Some(named.to_owned());
            }
        }
        report.resolution_sections.push(ResolutionSection {
            line,
            heading: heading.trim().to_owned(),
            names: credited,
        });
        return;
    }

    let Some((local_id, title, severity_raw)) = parse_finding_heading(heading) else {
        return;
    };
    let severity = resolve_severity(severity_raw.as_deref(), stem, line, &mut report.warnings);
    report.findings.push(Finding {
        id: format!("{stem}#{local_id}"),
        report: stem.to_owned(),
        local_id,
        title,
        severity,
        severity_raw: severity_raw.unwrap_or_default(),
        section: section.clone(),
        cpp: Vec::new(),
        rust: Vec::new(),
        difference: None,
        suggested_fix: None,
        reachability: None,
        resolution: None,
        reopened: None,
        line,
    });
}

/// Parses one report. Never fails: problems become `Report::warnings`.
#[must_use]
pub fn parse(stem: &str, text: &str) -> Report {
    let mut report = Report {
        stem: stem.to_owned(),
        front: BTreeMap::new(),
        findings: Vec::new(),
        resolution_sections: Vec::new(),
        unclosed_fence: None,
        warnings: Vec::new(),
    };

    let lines: Vec<&str> = text.lines().collect();
    let mut cursor = parse_frontmatter(&lines, &mut report.front);
    let mut section = Section::Other("(preamble)".to_owned());
    // Resolutions declared away from their finding, keyed by local id, applied in a second pass.
    let mut detached: BTreeMap<String, ResolutionMark> = BTreeMap::new();

    // The line an unclosed ``` fence opened on, tracked but never acted on: fences are a *reader's*
    // problem, so this parser deliberately keeps reading headings inside them and lets
    // `parity drift` report the imbalance rather than quietly dropping findings a second way.
    let mut open_fence: Option<usize> = None;

    while let Some(raw_line) = lines.get(cursor) {
        let line = *raw_line;
        let number = cursor + 1;
        cursor += 1;

        if line.trim_start().starts_with("```") {
            open_fence = if open_fence.is_some() {
                None
            } else {
                Some(number)
            };
        }

        if let Some(heading) = line.strip_prefix("# ") {
            section = Section::parse(heading);
            continue;
        }

        if let Some(heading) = line
            .strip_prefix("### ")
            .or_else(|| line.strip_prefix("## "))
        {
            handle_subheading(heading, stem, number, &section, &mut report, &mut detached);
            continue;
        }

        // An emphasis marker can name any finding, including one defined earlier.
        if let Some((named, marker)) = emphasis_fixed_marker(line) {
            detached.insert(named, ResolutionMark::Emphasis(marker));
        }

        let Some(current) = report.findings.last_mut() else {
            continue;
        };

        let label = bullet_label(line).map(|(label, value)| {
            apply_bullet(current, label, value);
            label
        });

        // Checked even on a labelled bullet: the dungeon audits routinely close a finding with a
        // trailing `[FIXED <sha>]` on the same line as its prose, and returning early on the label
        // would silently leave those findings in the queue.
        // ...except the reopening line itself, whose prose names the fix it overturns.
        if current.resolution.is_none()
            && label != Some("Reopened")
            && let Some(marker) = inline_fixed_marker(line)
        {
            current.resolution = Some(ResolutionMark::Inline(marker));
        }
    }

    report.unclosed_fence = open_fence;

    for finding in &mut report.findings {
        // A detached mark sits outside the finding body, so it cannot be ordered against a
        // `- Reopened:` bullet; the reopening wins.
        if finding.resolution.is_none()
            && finding.reopened.is_none()
            && let Some(mark) = detached.get(&finding.local_id)
        {
            finding.resolution = Some(mark.clone());
        }
    }

    // Only a report that DECLARES findings needs frontmatter: without it `status-contradicts-findings`
    // and `status-stale` can never fire on it, so its findings are invisible to both status checks.
    // Handoffs, baselines, triage notes and coverage tables carry no findings and legitimately have
    // no frontmatter — warning on those buried the seven that mattered under twenty that did not.
    if report.front.is_empty() && !report.findings.is_empty() {
        report.warnings.push(Warning {
            report: stem.to_owned(),
            line: 1,
            rule: "no-frontmatter",
            detail: "report declares findings but has no `---` frontmatter block, so its status                      cannot be checked against them"
                .to_owned(),
        });
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 41 bullets across 13 reports emphasise the label — `- **Resolution: FIXED.**` — and reading
    /// only the plain form made `parity drift` report those findings as unresolved, and would have
    /// let a writer append a second resolution to an already-closed finding.
    /// `broken-obvious` is the dungeon-audit vocabulary's other spelling of `broken-visible`. Two
    /// reports use it; unrecognised it ranks `Unclassified` and sorts below a minor.
    #[test]
    fn broken_obvious_ranks_as_major_like_broken_visible() {
        assert_eq!(Severity::parse("broken-obvious"), Some(Severity::Major));
        assert_eq!(Severity::parse("broken-visible"), Some(Severity::Major));
        assert_eq!(Severity::parse("broken-subtle"), Some(Severity::Minor));
    }

    /// A qualifier between the label and the colon — `- Resolution (2026-08-01):` and friends. 21
    /// bullets are written that way, and reading only the bare form left them looking unresolved.
    #[test]
    fn a_qualified_resolution_bullet_is_read_like_a_plain_one() {
        // Arrange
        let text = "---\narea: spells\nstatus: DIVERGENT\nchecked: 2026-06-14\n---\n\n\
             # Findings\n\n\
             ## F1: dated qualifier [severity: minor]\n\
             - Resolution (2026-08-01): closed on that date.\n\n\
             ## F2: emphasised and qualified [severity: minor]\n\
             - **Resolution (FIXED, 2026-07-02)**: both at once.\n\n\
             ## F3: prose qualifier [severity: minor]\n\
             - Resolution (the purge half): only half of it.\n";

        // Act
        let report = parse("spells__qualified", text);

        // Assert
        let resolved = report
            .findings
            .iter()
            .filter(|finding| finding.resolution.is_some())
            .count();
        assert_eq!(resolved, 3, "every qualified spelling closes its finding");
    }

    #[test]
    fn an_emphasised_resolution_bullet_is_read_like_a_plain_one() {
        // Arrange
        let text = "---\narea: auras\nstatus: DIVERGENT\nchecked: 2026-06-14\n---\n\n\
             # Findings\n\n\
             ## F1: plain form [severity: minor]\n\
             - Resolution: fixed the ordinary way.\n\n\
             ## F2: emphasised form [severity: minor]\n\
             - **Resolution: FIXED.** the bolded way the corpus also uses.\n";

        // Act
        let report = parse("auras__emphasis", text);

        // Assert
        let resolved = report
            .findings
            .iter()
            .filter(|finding| finding.resolution.is_some())
            .count();
        assert_eq!(resolved, 2, "both spellings close their finding");
    }

    /// The shape the sweep contract prescribes, and the one most of the corpus uses.
    #[test]
    fn a_standard_finding_carries_its_severity_refs_and_prose() {
        // Arrange
        let text = "---\narea: combat\nstatus: DIVERGENT\nchecked: 2026-06-14\n---\n\n\
             # Findings\n\n\
             ## F1: Miss beyond 10-point deficit uses the wrong factor [severity: major]\n\
             - C++: src/game/Entities/Unit.cpp:3806-3820 (`CalculateEffectiveMissChance`).\n\
             - Rust: crates/world-core/src/combat.rs:174-178 (`avoidance`).\n\
             - Difference: the Rust player connects 14 points more often than vanilla.\n\
             - Suggested fix: add the second 0.4 factor.\n";

        // Act
        let report = parse("combat__Unit_RollMeleeOutcome", text);

        // Assert
        assert_eq!(report.findings.len(), 1, "exactly one finding is declared");
        let finding = report.findings.first().expect("the finding parsed");
        assert_eq!(
            finding.id, "combat__Unit_RollMeleeOutcome#F1",
            "the id is report-scoped"
        );
        assert_eq!(finding.severity, Severity::Major, "severity normalises");
        assert!(
            finding.section.is_actionable(),
            "a `# Findings` entry is actionable"
        );
        assert_eq!(
            finding.cpp.first().map(|r| r.path.as_str()),
            Some("src/game/Entities/Unit.cpp"),
            "the C++ path is recovered without its line range"
        );
        assert_eq!(
            finding.rust.first().map(|r| r.path.as_str()),
            Some("crates/world-core/src/combat.rs"),
            "the Rust path is recovered"
        );
        assert!(
            finding.difference.is_some() && finding.suggested_fix.is_some(),
            "the prose bullets are captured"
        );
        assert!(!finding.is_resolved(), "nothing marked it resolved");
    }

    /// A deep-check reopening overturns the resolution above it, whatever convention that used,
    /// and a fix written after the reopening closes the finding again.
    #[test]
    fn a_reopened_bullet_cancels_the_resolution_above_it() {
        // Arrange
        let text = "# Findings\n\
             ## F1: bullet then reopened [severity: minor]\n\
             - Resolution: fixed in world.rs:20266.\n\
             - Reopened: DEEP_W0b, the fix was partial (was [FIXED d595362b]).\n\
             ## F2: inline then reopened [severity: minor]\n\
             - Difference: something. [FIXED d595362b]\n\
             - Reopened: DEEP_W0b.\n\
             ## F3: reopened then fixed again [severity: minor]\n\
             - Resolution: first fix.\n\
             - Reopened: DEEP_W0b.\n\
             - Resolution: second fix.\n\
             ## F4: emphasis then reopened [severity: minor]\n\
             - Reopened: DEEP_W0b.\n\
             # Coverage\n\
             Also **F4 FIXED** in a later batch.\n";

        // Act
        let report = parse("sample", text);

        // Assert
        let resolved: Vec<bool> = report.findings.iter().map(Finding::is_resolved).collect();
        assert_eq!(
            resolved,
            [false, false, true, false],
            "a reopening cancels the resolution above it; a later one closes it again"
        );
    }

    /// The whole point of the parser: all four "this is done" conventions must count, or the
    /// backlog reads hundreds of findings larger than it is.
    #[test]
    fn every_resolution_convention_marks_a_finding_resolved() {
        // Arrange
        let text = "# Findings\n\
             ## F1: bullet convention [severity: minor]\n\
             - Resolution: fixed in world.rs:20266.\n\
             ## F2: inline convention [severity: minor]\n\
             - Difference: something. [FIXED d595362b]\n\
             ## F3: section convention [severity: minor]\n\
             - Difference: something.\n\
             ## F4: emphasis convention [severity: minor]\n\
             - Difference: something.\n\
             # Coverage\n\
             ## Resolution (F3)\n\
             Landed alongside F1.\n\
             Also **F4 FIXED** in a later batch.\n";

        // Act
        let report = parse("sample", text);

        // Assert
        assert_eq!(report.findings.len(), 4, "four findings are declared");
        for finding in &report.findings {
            assert!(
                finding.is_resolved(),
                "{} should be recognised as resolved",
                finding.local_id
            );
        }
        assert!(
            matches!(
                report.findings.first().and_then(|f| f.resolution.as_ref()),
                Some(ResolutionMark::Bullet(_))
            ),
            "F1 resolved via the bullet convention"
        );
        assert!(
            matches!(
                report.findings.get(1).and_then(|f| f.resolution.as_ref()),
                Some(ResolutionMark::Inline(_))
            ),
            "F2 resolved via the inline marker"
        );
    }

    /// Findings parked under `# Deferred` / `# Acknowledged` are real but must never reach a fixer:
    /// "restoring parity" on a deliberate divergence reintroduces a bug on purpose.
    #[test]
    fn only_findings_under_the_findings_heading_are_actionable() {
        // Arrange
        let text = "# Findings\n\
             ## F1: a real divergence [severity: major]\n\
             # Acknowledged divergences\n\
             ## F2: kept on purpose [severity: minor]\n\
             # Deferred (tracked)\n\
             ## F3: owned by the inventory rework [severity: minor]\n\
             # Out of scope\n\
             ## F4: anticheat [severity: minor]\n";

        // Act
        let report = parse("sample", text);
        let actionable: Vec<&str> = report
            .findings
            .iter()
            .filter(|f| f.section.is_actionable())
            .map(|f| f.local_id.as_str())
            .collect();

        // Assert
        assert_eq!(actionable, vec!["F1"], "only the `# Findings` entry queues");
        assert_eq!(
            report.findings.len(),
            4,
            "the others are still recorded, just not actionable"
        );
    }

    /// `## F4 assessment — minor tail` looks numbered but is prose. Counting it as a finding would
    /// inflate the backlog with headings nobody can fix.
    #[test]
    fn a_prose_heading_that_merely_starts_with_an_id_is_not_a_finding() {
        // Arrange
        let text = "# Findings\n\
             ## F1: a real one [severity: minor]\n\
             ## F4 assessment — minor tail (2026-06-14)\n\
             ## Batch 6 notes\n";

        // Act
        let report = parse("sample", text);

        // Assert
        assert_eq!(
            report.findings.len(),
            1,
            "only the colon-terminated heading is a finding"
        );
    }

    /// The dungeon audits number findings `ES-1` / `BRD-12` / `G-18`, not `F1`.
    #[test]
    fn the_dungeon_audit_id_scheme_parses_too() {
        // Arrange
        let text = "# Findings\n\
             ## ES-1: engine sweep item [severity: major]\n\
             ## BRD-12: escort credit [severity: minor]\n\
             ## RC-3: another [severity: minor]\n";

        // Act
        let report = parse("DUNGEON_AUDIT_engine_sweep", text);
        let ids: Vec<&str> = report
            .findings
            .iter()
            .map(|f| f.local_id.as_str())
            .collect();

        // Assert
        assert_eq!(
            ids,
            vec!["ES-1", "BRD-12", "RC-3"],
            "hyphenated ids are findings too"
        );
    }

    /// The dungeon audits grade findings by whether a player can *see* the breakage. That
    /// vocabulary carries more signal than major/minor, so it must map rather than fall through to
    /// unclassified — 56 real findings depend on it.
    #[test]
    fn the_dungeon_audit_severity_vocabulary_maps_onto_the_scale() {
        // Arrange
        let cases = [
            ("broken-visible", Severity::Major),
            ("broken-subtle", Severity::Minor),
            ("cosmetic", Severity::Minor),
            ("broken-visible, CRITICAL", Severity::Critical),
            ("broken-subtle; general-engine; pattern P4", Severity::Minor),
            (
                "minor, FLAGGED-NEEDS-JUDGMENT, PRE-EXISTING",
                Severity::Minor,
            ),
            ("major for 41/98, minor for 28/29", Severity::Major),
            // The MATCH vocabulary: not a small divergence, not a divergence at all.
            ("Faithful-divergence (none)", Severity::Unclassified),
        ];

        for (raw, expected) in cases {
            // Act
            let text = format!("# Findings\n## F1: something [severity: {raw}]\n");
            let report = parse("DUNGEON_AUDIT_engine_sweep", &text);

            // Assert
            assert_eq!(
                report.findings.first().map(|f| f.severity),
                Some(expected),
                "`{raw}` should normalise to {expected:?}"
            );
            assert!(
                report.warnings.iter().all(|w| w.rule != "unknown-severity"),
                "`{raw}` is a known vocabulary and must not warn"
            );
        }
    }

    /// An unrecognised severity must be loud, not quietly filed as minor.
    #[test]
    fn an_unrecognised_severity_warns_instead_of_guessing() {
        // Arrange
        let text = "# Findings\n## F1: something [severity: spicy]\n";

        // Act
        let report = parse("sample", text);

        // Assert
        assert_eq!(
            report.findings.first().map(|f| f.severity),
            Some(Severity::Unclassified),
            "it is not guessed into a bucket"
        );
        assert!(
            report.warnings.iter().any(|w| w.rule == "unknown-severity"),
            "and the oddity is reported"
        );
        assert_eq!(
            report.findings.first().map(|f| f.severity_raw.as_str()),
            Some("spicy"),
            "the raw text is preserved for auditing"
        );
    }

    /// 29 real reports have no frontmatter; they must still yield their findings.
    #[test]
    fn a_report_without_frontmatter_still_parses_its_findings() {
        // Arrange
        let text = "# Findings\n## F1: still a finding [severity: major]\n";

        // Act
        let report = parse("EFFECT_HANDLER_SWEEP", text);

        // Assert
        assert_eq!(
            report.findings.len(),
            1,
            "findings survive the missing head"
        );
        assert!(
            report.warnings.iter().any(|w| w.rule == "no-frontmatter"),
            "the missing frontmatter is reported as its own small burndown"
        );
        assert_eq!(report.declared_status(), None, "no status to declare");
    }
}
