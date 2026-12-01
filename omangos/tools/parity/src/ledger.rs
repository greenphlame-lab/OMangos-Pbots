//! The burndown ledger: `reports/parity/BURNDOWN.tsv`.
//!
//! The reports are prose evidence; this file is status. That split exists because status kept in
//! prose drifted — four "resolved" conventions, frontmatter contradicting the code, and a batch
//! ledger eighteen batches stale. One row per finding, tab-separated so a row diff is readable and
//! `awk` can answer most questions without this tool.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use anyhow::{Context as _, Result, bail};

use crate::report::{Finding, Severity};

/// Where the ledger lives, relative to the repo root.
pub const LEDGER_PATH: &str = "reports/parity/BURNDOWN.tsv";

/// The column header, written first and required on read.
const HEADER: &str =
    "id\treport\ttitle\tsev\ttier\tsubsystem\ttarget\tstate\tevidence\tcommit\tnote";

/// Triage state. `Open` is the only state that needs no evidence — which is deliberate: it makes
/// hand-waving the *expensive* answer, because an unevidenced claim stays in the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    /// Real, unfixed, in the queue.
    Open,
    /// Fixed in the code. Evidence must cite `file:line` plus the implementing expression.
    Fixed,
    /// Real, but needs infrastructure/schema/data that does not exist yet.
    Blocked,
    /// A deliberate divergence or no 1.12 consumer. Never enters a fix queue.
    Ack,
    /// The finding was wrong when written — the over-claiming era's residue.
    Refuted,
    /// Duplicate of another finding; evidence names it.
    Dup,
}

impl State {
    /// Parses the ledger's `state` column.
    fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_uppercase().as_str() {
            "OPEN" => Ok(Self::Open),
            "FIXED" => Ok(Self::Fixed),
            "BLOCKED" => Ok(Self::Blocked),
            "ACK" => Ok(Self::Ack),
            "REFUTED" => Ok(Self::Refuted),
            "DUP" => Ok(Self::Dup),
            other => bail!("unknown state `{other}`"),
        }
    }

    /// The uppercase name written to the ledger.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Fixed => "FIXED",
            Self::Blocked => "BLOCKED",
            Self::Ack => "ACK",
            Self::Refuted => "REFUTED",
            Self::Dup => "DUP",
        }
    }

    /// Whether a row in this state still counts against the backlog.
    #[must_use]
    pub fn is_outstanding(self) -> bool {
        self == Self::Open
    }

    /// Whether this state requires evidence to be credible.
    #[must_use]
    pub fn needs_evidence(self) -> bool {
        self != Self::Open
    }
}

/// Journey tier: how often a level 1-60 player touches the affected behaviour. Severity alone is a
/// poor order for "I want a working server" — it was assigned by the over-claiming era, and only a
/// small minority of findings carry reachability evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// Touched every minute: combat, auras, movement, loot, quests, regen, visibility.
    P0,
    /// Touched every session: groups, trade, mail, pets, talents, dungeons.
    P1,
    /// Weekly, endgame, or opt-in: battlegrounds, auction, guild, GM commands.
    P2,
    /// No player-visible symptom: ledger drift, missing golden tests.
    P3,
    /// Not yet triaged.
    Unset,
}

impl Tier {
    /// Parses the ledger's `tier` column.
    fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_uppercase().as_str() {
            "P0" => Ok(Self::P0),
            "P1" => Ok(Self::P1),
            "P2" => Ok(Self::P2),
            "P3" => Ok(Self::P3),
            "" | "-" | "UNSET" => Ok(Self::Unset),
            other => bail!("unknown tier `{other}`"),
        }
    }

    /// The name written to the ledger.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::P0 => "P0",
            Self::P1 => "P1",
            Self::P2 => "P2",
            Self::P3 => "P3",
            Self::Unset => "-",
        }
    }

    /// Ranking weight, dominating severity so a P0 minor outranks a P3 major.
    #[must_use]
    pub fn weight(self) -> u32 {
        match self {
            Self::P0 => 1000,
            Self::P1 => 100,
            Self::P2 => 10,
            Self::P3 => 1,
            Self::Unset => 50,
        }
    }
}

/// One ledger row.
#[derive(Clone, Debug)]
pub struct Row {
    /// `<report-stem>#<local id>`.
    pub id: String,
    /// Report file stem.
    pub report: String,
    /// The finding's heading text, so a row is readable without opening the report.
    pub title: String,
    /// Normalised severity, carried from the report.
    pub severity: Severity,
    /// Journey tier, assigned during triage.
    pub tier: Tier,
    /// Coarse subsystem, derived from the report stem prefix.
    pub subsystem: String,
    /// The Rust file the fix most likely touches — the write-isolation key.
    pub target: String,
    /// Triage state.
    pub state: State,
    /// Why the state is what it is. Mandatory for every state but `Open`.
    pub evidence: String,
    /// Commit that resolved it, when known.
    pub commit: String,
    /// Free-text, including the `pre-hardening` era flag.
    pub note: String,
}

impl Row {
    /// Ranking score: tier dominates, severity orders within a tier.
    #[must_use]
    pub fn score(&self) -> u32 {
        self.tier.weight().saturating_add(self.severity.weight())
    }
}

/// The whole ledger, indexed by finding id so a re-seed is an idempotent merge.
#[derive(Clone, Debug, Default)]
pub struct Ledger {
    /// Rows by finding id, kept sorted for a stable diff.
    pub rows: BTreeMap<String, Row>,
}

/// Replaces the characters that would corrupt a TSV row. Prose evidence routinely contains
/// newlines when pasted; silently flattening beats rejecting a fixer's honest write-up.
fn sanitise(field: &str) -> String {
    field.replace(['\t', '\n', '\r'], " ").trim().to_owned()
}

/// Derives the coarse subsystem from a report stem: `combat__Unit_DealDamage` -> `combat`.
#[must_use]
pub fn subsystem_of(stem: &str) -> String {
    match stem.split_once("__") {
        Some((prefix, _)) => prefix.to_lowercase(),
        None => stem.split('_').next().unwrap_or(stem).to_lowercase(),
    }
}

/// Reports whose findings a player meets in the first minute of play: the combat loop, spells and
/// auras, movement, visibility, loot, quests, vendors, regen and death.
const P0_REPORTS: [&str; 18] = [
    "AURA_STACKING_SWEEP",
    "DELTA_aoe_avoid_small_auras",
    "DELTA_areaaura_fleeing_detect",
    "DELTA_chase_backpedal",
    "DELTA_conditions_engine",
    "DELTA_effect_aura_tail",
    "DELTA_eventai_fill",
    "DELTA_resistance_auras",
    "DELTA_server_loop",
    "DELTA_split_damage",
    "MOVEMENT_SWEEP",
    "QUEST_STATE_SWEEP",
    "SPELL_CAST_SWEEP",
    "conditions__Conditions",
    "death__Player_Corpse",
    "maps__visibility",
    "object__update_movement",
    "object__values_update_visibility",
];

/// P0 subsystem prefixes — every report under them is core-loop.
const P0_SUBSYSTEMS: [&str; 8] = [
    "combat", "spells", "spell", "auras", "aura", "movement", "loot", "quests",
];

/// Reports a player meets every session but not every minute.
const P1_REPORTS: [&str; 12] = [
    "INSTANCE_FRAMEWORK_SWEEP",
    "PET_FORMULAS_SWEEP",
    "REPUTATION_SWEEP",
    "DELTA_new_content_aqu_hint_scourge",
    "ai__TotemAI_PetAI",
    "combat__durability_attrition",
    "entities__Player_talents",
    "entities__Unit_mount",
    "handlers__GroupHandler",
    "handlers__PetHandler",
    "handlers__QueryHandler",
    "handlers__SkillHandler",
];

/// P1 subsystem prefixes.
const P1_SUBSYSTEMS: [&str; 18] = [
    "dungeon",
    "instancing",
    "instance",
    "pet",
    "groups",
    "inventory",
    "reputation",
    "taxi",
    "transports",
    "gameobject",
    "session",
    "spawn_groups",
    "mail",
    "social",
    "channels",
    "maps",
    "wire",
    "world",
];

/// P2 subsystem prefixes: weekly, endgame, or opt-in.
const P2_SUBSYSTEMS: [&str; 9] = [
    "bg",
    "honor",
    "outdoor_pvp",
    "duel",
    "guilds",
    "petition",
    "gm",
    "gmticket",
    "addons",
];

/// Reports with no player-visible symptom at all.
const P3_REPORTS: [&str; 2] = ["dbc__DBCStores", "world__World_lifecycle"];

/// The journey tier a report's findings default to.
///
/// Severity alone is a poor queue order for "I just want a working server": it was assigned by the
/// sweep era that over-claimed, and only a small minority of findings carry reachability evidence.
/// What a level 1-60 player actually touches is a better signal, and it can be read straight off
/// the report name. This is a *default* — `parity triage --tier` overrides it per finding.
#[must_use]
pub fn default_tier(stem: &str) -> Tier {
    if P3_REPORTS.contains(&stem) {
        return Tier::P3;
    }
    if P0_REPORTS.contains(&stem) {
        return Tier::P0;
    }
    if P1_REPORTS.contains(&stem) {
        return Tier::P1;
    }

    // The `entities__` and `handlers__` families straddle tiers, so they are decided by what the
    // report is about rather than by its prefix.
    if let Some(rest) = stem.strip_prefix("entities__") {
        return if rest.starts_with("Pet") || rest == "GameObject_construct" {
            Tier::P1
        } else if rest == "Player_pvp_flagging" {
            Tier::P2
        } else {
            Tier::P0
        };
    }
    if let Some(rest) = stem.strip_prefix("handlers__") {
        return if rest == "GuildHandler" {
            Tier::P2
        } else {
            Tier::P0
        };
    }

    let subsystem = subsystem_of(stem);
    if P0_SUBSYSTEMS.contains(&subsystem.as_str()) {
        Tier::P0
    } else if P1_SUBSYSTEMS.contains(&subsystem.as_str()) {
        Tier::P1
    } else if P2_SUBSYSTEMS.contains(&subsystem.as_str()) {
        Tier::P2
    } else {
        // `ai`, `npc`, `quest`, `object`, `death`, `conditions` and friends: core loop.
        Tier::P0
    }
}

impl Ledger {
    /// Parses a ledger file.
    ///
    /// # Errors
    ///
    /// Fails if the header does not match, a row has the wrong field count, or a row carries an
    /// unknown state or tier.
    pub fn parse(text: &str) -> Result<Self> {
        let mut ledger = Self::default();
        let mut lines = text.lines();
        let header = lines.next().unwrap_or("");
        if header.trim() != HEADER {
            bail!("ledger header mismatch; expected `{HEADER}`");
        }
        for (offset, line) in lines.enumerate() {
            let number = offset + 2;
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() != 11 {
                bail!(
                    "{LEDGER_PATH}:{number}: expected 11 tab-separated fields, found {}",
                    fields.len()
                );
            }
            let get = |index: usize| fields.get(index).copied().unwrap_or("").to_owned();
            let severity = match get(3).trim() {
                "critical" => Severity::Critical,
                "major" => Severity::Major,
                "minor" => Severity::Minor,
                _ => Severity::Unclassified,
            };
            let row = Row {
                id: get(0),
                report: get(1),
                title: get(2),
                severity,
                tier: Tier::parse(&get(4)).with_context(|| format!("{LEDGER_PATH}:{number}"))?,
                subsystem: get(5),
                target: get(6),
                state: State::parse(&get(7)).with_context(|| format!("{LEDGER_PATH}:{number}"))?,
                evidence: get(8),
                commit: get(9),
                note: get(10),
            };
            ledger.rows.insert(row.id.clone(), row);
        }
        Ok(ledger)
    }

    /// Renders the ledger back to TSV.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::from(HEADER);
        out.push('\n');
        for row in self.rows.values() {
            let _ = writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                sanitise(&row.id),
                sanitise(&row.report),
                sanitise(&row.title),
                row.severity.label(),
                row.tier.label(),
                sanitise(&row.subsystem),
                sanitise(&row.target),
                row.state.label(),
                sanitise(&row.evidence),
                sanitise(&row.commit),
                sanitise(&row.note),
            );
        }
        out
    }

    /// Folds parsed findings into the ledger.
    ///
    /// Existing rows keep their triage columns — a re-seed must never discard a human judgment.
    /// Only severity and the derived columns refresh from the corpus. Returns how many rows were
    /// added.
    pub fn merge(&mut self, findings: &[Finding]) -> usize {
        let mut added = 0_usize;
        for finding in findings {
            if !finding.section.is_actionable() {
                continue;
            }
            let target = finding
                .rust
                .iter()
                .map(|r| r.path.as_str())
                .find(|path| !path.is_empty())
                .unwrap_or("")
                .to_owned();

            if let Some(existing) = self.rows.get_mut(&finding.id) {
                existing.title.clone_from(&finding.title);
                existing.severity = finding.severity;
                existing.subsystem = subsystem_of(&finding.report);
                if existing.target.is_empty() {
                    existing.target = target;
                }
                // Only fill a tier nobody has decided: a triaged row keeps its human verdict.
                if existing.tier == Tier::Unset {
                    existing.tier = default_tier(&finding.report);
                }
            } else {
                let (state, evidence) = match &finding.resolution {
                    Some(mark) => (State::Fixed, mark.text().to_owned()),
                    None => (State::Open, String::new()),
                };
                self.rows.insert(
                    finding.id.clone(),
                    Row {
                        id: finding.id.clone(),
                        report: finding.report.clone(),
                        title: finding.title.clone(),
                        severity: finding.severity,
                        tier: default_tier(&finding.report),
                        subsystem: subsystem_of(&finding.report),
                        target,
                        state,
                        evidence,
                        commit: String::new(),
                        note: String::new(),
                    },
                );
                added += 1;
            }
        }
        added
    }

    /// Rows whose state fails the evidence bar. A `FIXED` row nobody can re-check is not a fixed
    /// finding; it is an unverified claim, and the campaign's whole credibility rests on that
    /// distinction.
    #[must_use]
    pub fn unevidenced(&self) -> Vec<&Row> {
        self.rows
            .values()
            .filter(|row| row.state.needs_evidence() && row.evidence.trim().is_empty())
            .collect()
    }

    /// Outstanding rows, ranked most-urgent first.
    #[must_use]
    pub fn ranked_open(&self) -> Vec<&Row> {
        let mut open: Vec<&Row> = self
            .rows
            .values()
            .filter(|row| row.state.is_outstanding())
            .collect();
        open.sort_by(|a, b| b.score().cmp(&a.score()).then_with(|| a.id.cmp(&b.id)));
        open
    }

    /// Counts by state, for the headline line.
    #[must_use]
    pub fn tally_states(&self) -> BTreeMap<&'static str, usize> {
        let mut tally = BTreeMap::new();
        for row in self.rows.values() {
            *tally.entry(row.state.label()).or_insert(0) += 1;
        }
        tally
    }

    /// Counts of outstanding rows by tier, then severity.
    #[must_use]
    pub fn tally_open(&self) -> BTreeMap<(Tier, Severity), usize> {
        let mut tally = BTreeMap::new();
        for row in self.rows.values().filter(|r| r.state.is_outstanding()) {
            *tally.entry((row.tier, row.severity)).or_insert(0) += 1;
        }
        tally
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report;

    fn findings(text: &str) -> Vec<Finding> {
        report::parse("combat__Unit_DealDamage", text).findings
    }

    /// The queue order is only as good as this classification, so the families that straddle
    /// tiers are pinned by test rather than left to a prefix rule.
    #[test]
    fn the_journey_tier_follows_what_a_levelling_player_touches() {
        // Arrange / Act / Assert
        for stem in [
            "combat__Unit_DealDamage",
            "spells__Spell_CheckCast",
            "auras__SpellAuras_periodic",
            "maps__visibility",
            "entities__Player_regen",
            "handlers__LootHandler",
            "npc__vendor",
            "death__Player_Corpse",
        ] {
            assert_eq!(default_tier(stem), Tier::P0, "{stem} is core-loop");
        }

        for stem in [
            "entities__Pet",
            "entities__GameObject_construct",
            "handlers__PetHandler",
            "DUNGEON_AUDIT_brd",
            "instancing__MapManager",
            "mail__MailHandler",
        ] {
            assert_eq!(default_tier(stem), Tier::P1, "{stem} is every-session");
        }

        for stem in [
            "bg__BattleGroundAV",
            "honor__Formulas",
            "guilds__Guild",
            "handlers__GuildHandler",
            "entities__Player_pvp_flagging",
            "gm__commands",
        ] {
            assert_eq!(default_tier(stem), Tier::P2, "{stem} is opt-in or endgame");
        }

        for stem in ["dbc__DBCStores", "world__World_lifecycle"] {
            assert_eq!(
                default_tier(stem),
                Tier::P3,
                "{stem} has no visible symptom"
            );
        }
    }

    /// A human tier decision must survive a corpus refresh, or triage is Sisyphean.
    #[test]
    fn re_seeding_fills_an_unset_tier_but_never_overwrites_a_decided_one() {
        // Arrange
        let mut ledger = Ledger::default();
        ledger.merge(&findings(
            "# Findings\n## F1: a divergence [severity: major]\n",
        ));
        let row_id = "combat__Unit_DealDamage#F1";
        assert_eq!(
            ledger.rows.get(row_id).map(|row| row.tier),
            Some(Tier::P0),
            "a fresh row takes the derived tier"
        );
        ledger.rows.get_mut(row_id).expect("the row exists").tier = Tier::P2;

        // Act
        ledger.merge(&findings(
            "# Findings\n## F1: a divergence [severity: major]\n",
        ));

        // Assert
        assert_eq!(
            ledger.rows.get(row_id).map(|row| row.tier),
            Some(Tier::P2),
            "the human override survives a re-seed"
        );
    }

    /// A ledger round-trips so a hand edit and a tool write produce the same file.
    #[test]
    fn a_ledger_round_trips_through_render_and_parse() {
        // Arrange
        let mut ledger = Ledger::default();
        ledger.merge(&findings(
            "# Findings\n## F1: a divergence [severity: major]\n\
             - Rust: crates/world-core/src/world.rs:100 (`deal_damage`).\n",
        ));

        // Act
        let rendered = ledger.render();
        let reparsed = Ledger::parse(&rendered).expect("the rendered ledger parses");

        // Assert
        assert_eq!(reparsed.rows.len(), 1, "the row survives the round trip");
        let row = reparsed
            .rows
            .get("combat__Unit_DealDamage#F1")
            .expect("keyed by finding id");
        assert_eq!(row.state, State::Open, "an unresolved finding starts open");
        assert_eq!(row.severity, Severity::Major, "severity carries over");
        assert_eq!(
            row.target, "crates/world-core/src/world.rs",
            "the target file is the write-isolation key"
        );
        assert_eq!(row.subsystem, "combat", "subsystem derives from the stem");
    }

    /// The re-seed guarantee: triage is expensive human judgment and a corpus refresh must never
    /// silently revert it.
    #[test]
    fn re_seeding_preserves_triage_but_refreshes_severity() {
        // Arrange
        let mut ledger = Ledger::default();
        ledger.merge(&findings(
            "# Findings\n## F1: a divergence [severity: minor]\n",
        ));
        {
            let row = ledger
                .rows
                .get_mut("combat__Unit_DealDamage#F1")
                .expect("the row exists");
            row.state = State::Blocked;
            row.evidence = "needs the ammo-slot inventory hook".to_owned();
            row.tier = Tier::P0;
        }

        // Act: the report was re-graded major and re-parsed.
        let added = ledger.merge(&findings(
            "# Findings\n## F1: a divergence [severity: major]\n",
        ));

        // Assert
        let row = ledger
            .rows
            .get("combat__Unit_DealDamage#F1")
            .expect("the row survives");
        assert_eq!(added, 0, "an existing finding is not re-added");
        assert_eq!(row.state, State::Blocked, "the triage verdict is preserved");
        assert_eq!(row.tier, Tier::P0, "so is the tier");
        assert_eq!(row.severity, Severity::Major, "but severity refreshes");
    }

    /// A resolved finding seeds as FIXED, carrying the report's own words as evidence.
    #[test]
    fn a_report_marked_resolved_seeds_as_fixed_with_its_evidence() {
        // Arrange / Act
        let mut ledger = Ledger::default();
        ledger.merge(&findings(
            "# Findings\n## F1: a divergence [severity: major]\n\
             - Resolution: world.rs:20266 applies the 1.5x multiplier.\n",
        ));

        // Assert
        let row = ledger
            .rows
            .get("combat__Unit_DealDamage#F1")
            .expect("the row exists");
        assert_eq!(
            row.state,
            State::Fixed,
            "the report's claim is carried over"
        );
        assert!(
            row.evidence.contains("20266"),
            "and its evidence comes with it"
        );
        assert!(ledger.ranked_open().is_empty(), "so it is off the queue");
    }

    /// The honesty lever: a non-open state with no evidence is a claim, not a result.
    #[test]
    fn a_state_change_without_evidence_is_reported_as_unevidenced() {
        // Arrange
        let mut ledger = Ledger::default();
        ledger.merge(&findings(
            "# Findings\n## F1: one [severity: major]\n## F2: two [severity: minor]\n",
        ));
        ledger
            .rows
            .get_mut("combat__Unit_DealDamage#F1")
            .expect("F1 exists")
            .state = State::Refuted;

        // Act
        let unevidenced = ledger.unevidenced();

        // Assert
        assert_eq!(
            unevidenced.len(),
            1,
            "only the evidence-free row is flagged"
        );
        assert_eq!(
            unevidenced.first().map(|row| row.id.as_str()),
            Some("combat__Unit_DealDamage#F1"),
            "and it is the one whose state was changed"
        );
    }

    /// Ranking must put a P0 minor above a P3 major — an every-minute annoyance beats an invisible
    /// one, which is what "I just want a working server" means.
    #[test]
    fn tier_outranks_severity_when_ordering_the_queue() {
        // Arrange
        let mut ledger = Ledger::default();
        ledger.merge(&findings(
            "# Findings\n## F1: invisible [severity: major]\n## F2: constant [severity: minor]\n",
        ));
        ledger
            .rows
            .get_mut("combat__Unit_DealDamage#F1")
            .expect("F1 exists")
            .tier = Tier::P3;
        ledger
            .rows
            .get_mut("combat__Unit_DealDamage#F2")
            .expect("F2 exists")
            .tier = Tier::P0;

        // Act
        let order: Vec<&str> = ledger
            .ranked_open()
            .iter()
            .map(|row| row.id.as_str())
            .collect();

        // Assert
        assert_eq!(
            order,
            vec!["combat__Unit_DealDamage#F2", "combat__Unit_DealDamage#F1"],
            "the P0 minor is queued ahead of the P3 major"
        );
    }

    /// Prose pasted into evidence must not be able to corrupt the row grid.
    #[test]
    fn tabs_and_newlines_in_evidence_cannot_break_the_row_grid() {
        // Arrange
        let mut ledger = Ledger::default();
        ledger.merge(&findings("# Findings\n## F1: one [severity: major]\n"));
        ledger
            .rows
            .get_mut("combat__Unit_DealDamage#F1")
            .expect("F1 exists")
            .evidence = "line one\nline\ttwo".to_owned();

        // Act
        let rendered = ledger.render();
        let reparsed = Ledger::parse(&rendered).expect("the ledger still parses");

        // Assert
        assert_eq!(rendered.lines().count(), 2, "header plus exactly one row");
        assert_eq!(
            reparsed
                .rows
                .get("combat__Unit_DealDamage#F1")
                .map(|row| row.evidence.as_str()),
            Some("line one line two"),
            "the separators are flattened to spaces"
        );
    }

    /// Non-actionable findings are evidence, not work — they must not seed queue rows.
    #[test]
    fn deferred_and_acknowledged_findings_never_enter_the_ledger() {
        // Arrange / Act
        let mut ledger = Ledger::default();
        let added = ledger.merge(&findings(
            "# Findings\n## F1: real [severity: major]\n\
             # Acknowledged divergences\n## F2: deliberate [severity: minor]\n\
             # Deferred (tracked)\n## F3: owned elsewhere [severity: minor]\n",
        ));

        // Assert
        assert_eq!(added, 1, "only the actionable finding seeds a row");
        assert!(
            ledger.rows.contains_key("combat__Unit_DealDamage#F1"),
            "and it is the one under `# Findings`"
        );
    }
}
