//! The run report — the only durable record of what the migration decided.
//!
//! Decision 12 of the plan chose a report file over a mapping table, so this is where a support
//! question ends up being answered from: which new guid a character got, why an item is missing,
//! which bot was evicted for a name, which guild changed hands. Every stage that drops, rewrites or
//! substitutes anything is expected to say so here — a silent transformation is the failure mode
//! this file exists to prevent.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result};

use super::idmap::{IdMap, Kind};

/// A named group of report lines, rendered as one Markdown section.
#[derive(Default)]
struct Section {
    title: &'static str,
    /// What an empty section means, so "nothing here" reads as a finding rather than an omission.
    when_empty: &'static str,
    lines: Vec<String>,
}

/// Accumulates everything the run decided, then renders it.
pub struct Report {
    source: String,
    dry_run: bool,
    header: Vec<String>,
    sections: Vec<Section>,
    reconciliation: Vec<String>,
}

/// The report sections, in render order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    /// Accounts arriving with a non-zero GM level.
    Privilege,
    /// Bot characters deleted so an incoming human could keep its name.
    EvictedBots,
    /// Rows dropped because the target world DB has no such content.
    ContentDrift,
    /// Source fields with no target column at all.
    Unrepresentable,
    /// Guilds whose leader was not migrated and had to change hands.
    PromotedLeaders,
    /// Multi-attachment mails split into several target mails.
    SplitMail,
    /// Mails whose sender was not migrated.
    StubbedSenders,
    /// Auction bids refunded because the auction itself was not migrated.
    RefundedBids,
    /// Anything that does not belong to a more specific topic.
    Notes,
}

impl Topic {
    fn title(self) -> &'static str {
        match self {
            Self::Privilege => "Elevated accounts",
            Self::EvictedBots => "Evicted bot characters",
            Self::ContentDrift => "Content-drift casualties",
            Self::Unrepresentable => "Fields with no target column",
            Self::PromotedLeaders => "Promoted guild leaders",
            Self::SplitMail => "Split mail",
            Self::StubbedSenders => "Stubbed mail senders",
            Self::RefundedBids => "Refunded auction bids",
            Self::Notes => "Notes",
        }
    }

    fn when_empty(self) -> &'static str {
        match self {
            Self::Privilege => "No account arrives with GM privilege.",
            Self::EvictedBots => "No incoming name collided with an existing character.",
            Self::ContentDrift => "Every referenced item, quest and spell exists in the target.",
            Self::Unrepresentable => "No source field was dropped for lack of a target column.",
            Self::PromotedLeaders => "Every surviving guild kept its original leader.",
            Self::SplitMail => "No mail carried more than one attachment.",
            Self::StubbedSenders => "Every mail sender was migrated.",
            Self::RefundedBids => "No migrated character held a bid on a dropped auction.",
            Self::Notes => "Nothing else of note.",
        }
    }

    /// Every topic, in render order.
    fn all() -> [Self; 9] {
        [
            Self::Privilege,
            Self::EvictedBots,
            Self::ContentDrift,
            Self::Unrepresentable,
            Self::PromotedLeaders,
            Self::SplitMail,
            Self::StubbedSenders,
            Self::RefundedBids,
            Self::Notes,
        ]
    }
}

impl Report {
    /// Starts a report for a migration reading from `source`.
    pub fn new(source: impl Into<String>, dry_run: bool) -> Self {
        Self {
            source: source.into(),
            dry_run,
            header: Vec::new(),
            sections: Topic::all()
                .into_iter()
                .map(|topic| Section {
                    title: topic.title(),
                    when_empty: topic.when_empty(),
                    lines: Vec::new(),
                })
                .collect(),
            reconciliation: Vec::new(),
        }
    }

    /// Adds a summary line to the header block.
    pub fn summary(&mut self, line: impl Into<String>) {
        self.header.push(line.into());
    }

    /// Records one line under `topic`.
    pub fn note(&mut self, topic: Topic, line: impl Into<String>) {
        let index = Topic::all()
            .into_iter()
            .position(|candidate| candidate == topic)
            .unwrap_or(0);
        if let Some(section) = self.sections.get_mut(index) {
            section.lines.push(line.into());
        }
    }

    /// How many lines `topic` has collected.
    pub fn count(&self, topic: Topic) -> usize {
        Topic::all()
            .into_iter()
            .position(|candidate| candidate == topic)
            .and_then(|index| self.sections.get(index))
            .map_or(0, |section| section.lines.len())
    }

    /// Adds a row to the reconciliation table.
    pub fn reconciliation(&mut self, row: impl Into<String>) {
        self.reconciliation.push(row.into());
    }

    /// Renders the whole report as Markdown.
    pub fn render(&self, map: &IdMap) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "# CMaNGOS player migration");
        let _ = writeln!(out);
        let _ = writeln!(out, "- Source: `{}`", self.source);
        if self.dry_run {
            let _ = writeln!(out, "- **Dry run — nothing was written.**");
        }
        for line in &self.header {
            let _ = writeln!(out, "- {line}");
        }

        for section in &self.sections {
            let _ = writeln!(out);
            let _ = writeln!(out, "## {}", section.title);
            let _ = writeln!(out);
            if section.lines.is_empty() {
                let _ = writeln!(out, "{}", section.when_empty);
            } else {
                for line in &section.lines {
                    let _ = writeln!(out, "- {line}");
                }
            }
        }

        let _ = writeln!(out);
        let _ = writeln!(out, "## Reconciliation");
        let _ = writeln!(out);
        if self.reconciliation.is_empty() {
            let _ = writeln!(out, "Not run.");
        } else {
            let _ = writeln!(out, "| Character | Check | Source | Target | Delta |");
            let _ = writeln!(out, "|---|---|---|---|---|");
            for row in &self.reconciliation {
                let _ = writeln!(out, "{row}");
            }
        }

        let _ = writeln!(out);
        let _ = writeln!(out, "## Identifier map");
        for kind in [
            Kind::Account,
            Kind::Character,
            Kind::Guild,
            Kind::Item,
            Kind::Mail,
            Kind::Pet,
        ] {
            let entries = map.entries(kind);
            let _ = writeln!(out);
            let _ = writeln!(out, "### {} ({} mapped)", kind.label(), entries.len());
            let _ = writeln!(out);
            if entries.is_empty() {
                let _ = writeln!(out, "None.");
                continue;
            }
            let _ = writeln!(out, "| old | new |");
            let _ = writeln!(out, "|---|---|");
            for (old, new) in entries {
                let _ = writeln!(out, "| {old} | {new} |");
            }
        }
        out
    }

    /// Writes the rendered report to `path`.
    ///
    /// # Errors
    /// Returns an error if the file cannot be written.
    pub fn write(&self, path: &Path, map: &IdMap) -> Result<()> {
        std::fs::write(path, self.render(map))
            .with_context(|| format!("writing the migration report to {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty section must say what its emptiness means. A bare heading reads as "this was not
    /// checked", which is the opposite of what it is meant to convey.
    #[test]
    fn an_empty_section_states_what_nothing_means() {
        let report = Report::new("classic_characters", true);

        let rendered = report.render(&IdMap::default());

        assert!(rendered.contains("## Content-drift casualties"));
        assert!(
            rendered.contains("Every referenced item, quest and spell exists in the target."),
            "an empty section must assert the absence, not just be blank"
        );
    }

    #[test]
    fn a_dry_run_says_so_before_anything_else() {
        let report = Report::new("classic_characters", true);

        assert!(
            report
                .render(&IdMap::default())
                .contains("**Dry run — nothing was written.**")
        );
    }

    #[test]
    fn notes_render_under_their_topic_and_are_counted() {
        let mut report = Report::new("classic_characters", false);
        report.note(Topic::EvictedBots, "deleted bot `Knugen` (guid 40021)");

        let rendered = report.render(&IdMap::default());

        assert_eq!(report.count(Topic::EvictedBots), 1);
        assert!(rendered.contains("## Evicted bot characters"));
        assert!(rendered.contains("deleted bot `Knugen` (guid 40021)"));
    }

    #[test]
    fn the_identifier_map_renders_every_kind_sorted_by_source_id() {
        let mut map = IdMap::default();
        map.insert(Kind::Character, 1803, 5).expect("first");
        map.insert(Kind::Character, 1, 4).expect("second");

        let rendered = Report::new("classic_characters", false).render(&map);

        let first = rendered.find("| 1 | 4 |").expect("guid 1 row");
        let second = rendered.find("| 1803 | 5 |").expect("guid 1803 row");
        assert!(first < second, "the map must sort by source id");
        assert!(rendered.contains("### character (2 mapped)"));
    }
}
