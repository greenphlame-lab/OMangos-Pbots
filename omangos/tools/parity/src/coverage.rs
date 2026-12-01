//! Checks the port against the oracle's three closed tables.
//!
//! Two questions are asked here, and they are not equally strong.
//!
//! The first is **constant verification**, and it is both the cheapest and the most valuable thing
//! in this crate. Every `AURA_*` / `SPELL_EFFECT_*` constant the port declares with a literal value
//! is compared against the C++ enum member of the same name. A mismatch is unambiguously a bug and
//! an unusually nasty one: the name says the code handles one aura while the lookup reads another,
//! so a name search reports the aura as covered and the behaviour is silently wrong. Three such
//! constants existed in this tree; a check this simple would have caught all three instantly.
//!
//! The second is a **coverage diff**, and it is deliberately weak. The port does not have one clean
//! dispatch site per table row: effects are dispatched from several places on bare numeric literals,
//! and most auras are never dispatched at all — they are read at their consumption sites through
//! `modifier_total(unit, AURA_X, misc)`. Parsing match arms to infer coverage was measured to be
//! wrong in *both* directions, so this module does not try. It reports **whether the row's name
//! appears anywhere in `crates/`**, which proves only that somebody has written the name down, and
//! it says so in the output. A mentioned row may still do nothing; an unmentioned row is the
//! strongest negative available here, but it is still a hint rather than a proof, because the port
//! dispatches effects on bare numeric literals and sometimes names them only in shorthand prose.
//! For rows where somebody has actually looked, the optional `reports/parity/dispatch.toml`
//! registry records the verdict and its evidence, and that registry — not the mention count — is
//! the authoritative answer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::Deserialize;

use crate::cpp::{Coverage, Entry, Oracle, Table, TableKind, parse_int};

/// Where the port's `AURA_*` / `SPELL_EFFECT_*` constants are declared, relative to the repo root.
pub const CONSTANTS_DIR: &str = "crates/world-core/src";

/// Where a table row's name may be mentioned, relative to the repo root.
pub const MENTIONS_DIR: &str = "crates";

/// The hand-curated dispatch registry, relative to the repo root. Optional: absent means every row
/// falls back to the much weaker mention signal.
pub const REGISTRY_PATH: &str = "reports/parity/dispatch.toml";

/// A `const NAME: T = <literal>;` declaration found in the port.
#[derive(Clone, Debug)]
pub struct ConstDecl {
    /// The constant's name, e.g. `AURA_MOD_STUN`.
    pub name: String,
    /// The literal it was declared with.
    pub value: u32,
    /// Path relative to the repo root.
    pub file: String,
    /// 1-indexed line, so the report is clickable.
    pub line: usize,
}

/// What comparing one declaration against the oracle's enum concluded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConstVerdict {
    /// The port's literal equals the C++ enum id for the same name.
    Match,
    /// The port's literal is *not* the C++ enum id. This is a bug: the constant's name claims one
    /// row and its value reads another.
    Mismatch {
        /// What the oracle says the id is.
        cpp: u32,
    },
    /// No enum member of that name exists. Expected for the several unrelated `AURA_*` families the
    /// port declares (`AURA_STATE_*` aura states, `AURA_INTERRUPT_*` flag masks), so it is reported
    /// rather than failed.
    NoCounterpart,
}

/// One declaration checked against the oracle.
#[derive(Clone, Debug)]
pub struct ConstCheck {
    /// The declaration as found in the port.
    pub decl: ConstDecl,
    /// The C++ name it was looked up under.
    pub cpp_name: String,
    /// The conclusion.
    pub verdict: ConstVerdict,
}

/// A hand-recorded verdict for one table row.
#[derive(Clone, Debug, Deserialize)]
pub struct RegistryEntry {
    /// `handled`, `unhandled`, or `na`.
    pub state: String,
    /// Where the claim can be re-checked. An unevidenced registry row is a claim, not a result.
    #[serde(default)]
    pub evidence: String,
}

/// The optional `reports/parity/dispatch.toml`, keyed by the oracle's own row name.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Registry {
    /// `SPELL_EFFECT_*` verdicts.
    #[serde(default)]
    pub effects: BTreeMap<String, RegistryEntry>,
    /// `SPELL_AURA_*` verdicts.
    #[serde(default)]
    pub auras: BTreeMap<String, RegistryEntry>,
    /// `CMSG_*` / `MSG_*` verdicts.
    #[serde(default)]
    pub opcodes: BTreeMap<String, RegistryEntry>,
}

impl Registry {
    /// Loads the registry, or an empty one if the file does not exist yet.
    ///
    /// # Errors
    ///
    /// Fails if the file exists but is unreadable or malformed — a half-understood registry would
    /// quietly downgrade rows to the mention signal without saying so.
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join(REGISTRY_PATH);
        if !path.is_file() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// The recorded verdict for one row, if any.
    #[must_use]
    pub fn lookup(&self, kind: TableKind, name: &str) -> Option<&RegistryEntry> {
        match kind {
            TableKind::Effects => self.effects.get(name),
            TableKind::Auras => self.auras.get(name),
            TableKind::Opcodes => self.opcodes.get(name),
        }
    }
}

/// What the port appears to say about one table row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowSignal {
    /// The registry declares it handled.
    DeclaredHandled,
    /// The registry declares it unhandled.
    DeclaredUnhandled,
    /// The registry declares it out of scope for the port.
    DeclaredNotApplicable,
    /// No registry row; the name does appear somewhere under `crates/`. Weak: a mention is not
    /// dispatch.
    Mentioned,
    /// No registry row and the name appears nowhere under `crates/`. The one strong negative this
    /// module can give: nobody has so much as written the name down.
    Absent,
}

impl RowSignal {
    /// The short label used in the report.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::DeclaredHandled => "handled",
            Self::DeclaredUnhandled => "unhandled",
            Self::DeclaredNotApplicable => "n/a",
            Self::Mentioned => "mentioned",
            Self::Absent => "absent",
        }
    }
}

/// One table row, paired with what the port says about it.
#[derive(Clone, Debug)]
pub struct RowStatus {
    /// The oracle's row.
    pub entry: Entry,
    /// The port's signal.
    pub signal: RowSignal,
    /// Registry evidence, when the signal came from the registry.
    pub evidence: String,
}

/// The whole coverage answer for one table.
#[derive(Clone, Debug)]
pub struct TableCoverage {
    /// Which table.
    pub kind: TableKind,
    /// The declared array bound, already asserted to equal the row count.
    pub bound: usize,
    /// Every row the port is expected to cover, with its signal.
    pub rows: Vec<RowStatus>,
    /// Rows the oracle itself does not implement (unused ids, server-only opcodes).
    pub not_applicable: usize,
    /// Rows whose handler is `HandleNoImmediateEffect`.
    pub elsewhere: usize,
    /// Rows with a registry verdict, of any kind.
    pub declared: usize,
}

impl TableCoverage {
    /// Rows carrying a given signal.
    #[must_use]
    pub fn with_signal(&self, signal: RowSignal) -> Vec<&RowStatus> {
        self.rows
            .iter()
            .filter(|row| row.signal == signal)
            .collect()
    }
}

/// The full report.
#[derive(Clone, Debug)]
pub struct Report {
    /// Where the oracle was read from.
    pub cpp_root: PathBuf,
    /// Every `AURA_*` / `SPELL_EFFECT_*` declaration, checked.
    pub constants: Vec<ConstCheck>,
    /// Per-table coverage, in `TableKind::ALL` order.
    pub tables: Vec<TableCoverage>,
}

impl Report {
    /// The declarations whose value contradicts the oracle. Non-empty means a real bug.
    #[must_use]
    pub fn mismatches(&self) -> Vec<&ConstCheck> {
        self.constants
            .iter()
            .filter(|check| matches!(check.verdict, ConstVerdict::Mismatch { .. }))
            .collect()
    }

    /// How many declarations were actually compared, rather than skipped for having no counterpart.
    #[must_use]
    pub fn verified(&self) -> usize {
        self.constants
            .iter()
            .filter(|check| check.verdict != ConstVerdict::NoCounterpart)
            .count()
    }
}

/// The C++ enum name a port constant should be compared against.
///
/// The port drops the `SPELL_` prefix from aura types (`SPELL_AURA_MOD_STUN` is `AURA_MOD_STUN`)
/// but keeps effect names verbatim. Anything else — the `AURA_STATE_*` and `AURA_INTERRUPT_*`
/// families, which belong to different enums entirely — resolves to a name no enum has, and is
/// reported as having no counterpart rather than failed.
#[must_use]
pub fn cpp_name_for(rust_name: &str) -> Option<(TableKind, String)> {
    if let Some(rest) = rust_name.strip_prefix("AURA_") {
        return Some((TableKind::Auras, format!("SPELL_AURA_{rest}")));
    }
    if rust_name.starts_with("SPELL_EFFECT_") {
        return Some((TableKind::Effects, rust_name.to_owned()));
    }
    None
}

/// Pulls a `const NAME: T = <literal>;` declaration out of one line.
///
/// Only single-literal values are returned: `AURA_INTERRUPT_MOVING_TURNING: u32 = 0x8 | 0x10` is a
/// composed flag mask, not a table id, and there is nothing to compare it against.
#[must_use]
pub fn parse_const_decl(line: &str) -> Option<(String, u32)> {
    let body = line.trim_start();
    let rest = [
        "pub(crate) const ",
        "pub(super) const ",
        "pub const ",
        "const ",
    ]
    .into_iter()
    .find_map(|prefix| body.strip_prefix(prefix))?;
    let (name, tail) = rest.split_once(':')?;
    let name = name.trim();
    if !(name.starts_with("AURA_") || name.starts_with("SPELL_EFFECT_")) {
        return None;
    }
    let (_type, value) = tail.split_once('=')?;
    let literal = value.trim().trim_end_matches(';').trim();
    parse_int(literal).map(|value| (name.to_owned(), value))
}

/// Every `.rs` file under `dir`, depth-first, sorted for a stable report.
///
/// # Errors
///
/// Fails if the directory cannot be listed.
pub fn rust_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(current) = stack.pop() {
        let entries = std::fs::read_dir(&current)
            .with_context(|| format!("reading {}", current.display()))?;
        for entry in entries {
            let entry = entry.with_context(|| format!("reading {}", current.display()))?;
            let path = entry.path();
            let file_type = entry
                .file_type()
                .with_context(|| format!("stat {}", path.display()))?;
            if file_type.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Finds every `AURA_*` / `SPELL_EFFECT_*` constant the port declares with a literal value.
///
/// # Errors
///
/// Fails if a source file cannot be listed or read.
pub fn scan_constants(root: &Path) -> Result<Vec<ConstDecl>> {
    let dir = root.join(CONSTANTS_DIR);
    let mut decls = Vec::new();
    for path in rust_files(&dir)? {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        for (offset, line) in text.lines().enumerate() {
            if let Some((name, value)) = parse_const_decl(line) {
                decls.push(ConstDecl {
                    name,
                    value,
                    file: relative.clone(),
                    line: offset + 1,
                });
            }
        }
    }
    Ok(decls)
}

/// Splits a line into identifier-shaped tokens, so `// SPELL_AURA_MOD_STUN` yields the name.
fn tokens(line: &str) -> impl Iterator<Item = &str> {
    line.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .filter(|token| !token.is_empty())
}

/// Reports which of `wanted` appear as whole identifiers anywhere under `dir`.
///
/// Tokenising and testing set membership keeps this linear in the size of the tree; searching for
/// eleven hundred names by substring would not be.
///
/// # Errors
///
/// Fails if a source file cannot be listed or read.
pub fn scan_mentions(dir: &Path, wanted: &BTreeSet<String>) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    for path in rust_files(dir)? {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        for line in text.lines() {
            for token in tokens(line) {
                if wanted.contains(token) {
                    found.insert(token.to_owned());
                }
            }
        }
    }
    Ok(found)
}

/// The names that would count as a mention of one row.
///
/// The oracle's own name always counts. Both spell tables additionally accept the port's naming
/// idiom, which drops the leading `SPELL_` — `SPELL_AURA_MOD_STUN` is declared `AURA_MOD_STUN` and
/// `SPELL_EFFECT_HEAL` is declared `EFFECT_HEAL`. The alias stops there on purpose: the bare tail
/// (`MOD_STUN`, `HEAL`) would collide with unrelated identifiers all over the tree and inflate the
/// number, and inflating this particular number is the one failure mode the module exists to avoid.
/// Opcode names are already unambiguous and get no alias.
#[must_use]
pub fn mention_aliases(kind: TableKind, name: &str) -> Vec<String> {
    let mut aliases = vec![name.to_owned()];
    if kind != TableKind::Opcodes
        && let Some(rest) = name.strip_prefix("SPELL_")
    {
        aliases.push(rest.to_owned());
    }
    aliases
}

/// Verifies every port constant against the oracle's enums.
#[must_use]
pub fn check_constants(decls: Vec<ConstDecl>, oracle: &Oracle) -> Vec<ConstCheck> {
    let mut checks = Vec::new();
    for decl in decls {
        let Some((kind, cpp_name)) = cpp_name_for(&decl.name) else {
            continue;
        };
        let table = match kind {
            TableKind::Auras => &oracle.aura_enum,
            _ => &oracle.effect_enum,
        };
        let verdict = match table.by_name.get(&cpp_name) {
            Some(&cpp) if cpp == decl.value => ConstVerdict::Match,
            Some(&cpp) => ConstVerdict::Mismatch { cpp },
            None => ConstVerdict::NoCounterpart,
        };
        checks.push(ConstCheck {
            decl,
            cpp_name,
            verdict,
        });
    }
    checks
}

/// Pairs one table's rows with the port's signal for each.
#[must_use]
pub fn cover_table(
    table: &Table,
    registry: &Registry,
    mentioned: &BTreeSet<String>,
) -> TableCoverage {
    let mut rows = Vec::new();
    let mut declared = 0_usize;
    for entry in &table.entries {
        if !entry.coverage.is_expected() {
            continue;
        }
        let (signal, evidence) = if let Some(declaration) = registry.lookup(table.kind, &entry.name)
        {
            declared += 1;
            let signal = match declaration.state.trim().to_lowercase().as_str() {
                "handled" => RowSignal::DeclaredHandled,
                "na" | "n/a" => RowSignal::DeclaredNotApplicable,
                _ => RowSignal::DeclaredUnhandled,
            };
            (signal, declaration.evidence.clone())
        } else {
            let seen = mention_aliases(table.kind, &entry.name)
                .iter()
                .any(|alias| mentioned.contains(alias));
            let signal = if seen {
                RowSignal::Mentioned
            } else {
                RowSignal::Absent
            };
            (signal, String::new())
        };
        rows.push(RowStatus {
            entry: entry.clone(),
            signal,
            evidence,
        });
    }
    TableCoverage {
        kind: table.kind,
        bound: table.bound,
        rows,
        not_applicable: table.count(Coverage::NotApplicable),
        elsewhere: table.count(Coverage::Elsewhere),
        declared,
    }
}

/// Runs the whole check against a repo and an oracle checkout.
///
/// # Errors
///
/// Fails if the oracle cannot be read or an extractor's row count disagrees with its declared array
/// bound, and if the port's sources cannot be listed.
pub fn run(root: &Path, cpp_root: &Path, only: Option<TableKind>) -> Result<Report> {
    let oracle = Oracle::load(cpp_root)?;
    let registry = Registry::load(root)?;
    let constants = check_constants(scan_constants(root)?, &oracle);

    let kinds: Vec<TableKind> = TableKind::ALL
        .into_iter()
        .filter(|kind| only.is_none_or(|wanted| wanted == *kind))
        .collect();

    let mut wanted: BTreeSet<String> = BTreeSet::new();
    for kind in &kinds {
        let Some(table) = oracle.table(*kind) else {
            continue;
        };
        for entry in &table.entries {
            if entry.coverage.is_expected() {
                wanted.extend(mention_aliases(*kind, &entry.name));
            }
        }
    }
    let mentioned = scan_mentions(&root.join(MENTIONS_DIR), &wanted)?;

    let tables = kinds
        .iter()
        .filter_map(|kind| oracle.table(*kind))
        .map(|table| cover_table(table, &registry, &mentioned))
        .collect();

    Ok(Report {
        cpp_root: oracle.root.clone(),
        constants,
        tables,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpp::EnumTable;

    fn oracle_with(aura_src: &str, effect_src: &str) -> Oracle {
        Oracle {
            root: PathBuf::from("/oracle"),
            aura_enum: EnumTable::parse(aura_src, "SPELL_AURA_"),
            effect_enum: EnumTable::parse(effect_src, "SPELL_EFFECT_"),
            tables: Vec::new(),
        }
    }

    fn decl(name: &str, value: u32) -> ConstDecl {
        ConstDecl {
            name: name.to_owned(),
            value,
            file: "crates/world-core/src/auras.rs".to_owned(),
            line: 42,
        }
    }

    /// THE test. Three constants in this tree were declared with the wrong id, which makes a name
    /// search report the aura as handled while the lookup reads a different one. If this check ever
    /// stops catching a planted mismatch, the most valuable thing in this crate is gone.
    #[test]
    fn a_constant_declared_with_the_wrong_id_is_caught() {
        // Arrange: the port says stealth is 16 (right) and mounted is 77 (wrong; the oracle says 78).
        let oracle = oracle_with(
            "SPELL_AURA_MOD_STEALTH = 16,\nSPELL_AURA_MOUNTED = 78,\n",
            "SPELL_EFFECT_HEAL = 10,\n",
        );
        let decls = vec![
            decl("AURA_MOD_STEALTH", 16),
            decl("AURA_MOUNTED", 77),
            decl("SPELL_EFFECT_HEAL", 10),
        ];

        // Act
        let checks = check_constants(decls, &oracle);

        // Assert
        assert_eq!(checks.len(), 3, "all three declarations are compared");
        assert_eq!(
            checks.first().map(|c| c.verdict.clone()),
            Some(ConstVerdict::Match),
            "the correct aura id passes"
        );
        assert_eq!(
            checks.get(1).map(|c| c.verdict.clone()),
            Some(ConstVerdict::Mismatch { cpp: 78 }),
            "the wrong aura id is caught, and the report names the oracle's value"
        );
        assert_eq!(
            checks.get(2).map(|c| c.verdict.clone()),
            Some(ConstVerdict::Match),
            "effect names are compared verbatim, without the aura prefix rewrite"
        );
    }

    /// The port declares several unrelated `AURA_*` families. Failing on those would make the check
    /// noisy enough that people would stop running it, which loses the three real bugs too.
    #[test]
    fn constants_from_an_unrelated_aura_family_are_reported_not_failed() {
        // Arrange
        let oracle = oracle_with("SPELL_AURA_MOD_STUN = 12,\n", "");
        let decls = vec![
            decl("AURA_STATE_FROZEN", 4),
            decl("AURA_INTERRUPT_FLAG_MOVING", 8),
            decl("AURA_MOD_STUN", 12),
        ];

        // Act
        let checks = check_constants(decls, &oracle);
        let mismatches: Vec<&ConstCheck> = checks
            .iter()
            .filter(|c| matches!(c.verdict, ConstVerdict::Mismatch { .. }))
            .collect();

        // Assert
        assert!(
            mismatches.is_empty(),
            "an aura state and an interrupt flag are not aura types, so neither can mismatch"
        );
        assert_eq!(
            checks.first().map(|c| c.verdict.clone()),
            Some(ConstVerdict::NoCounterpart),
            "they are reported as having no counterpart instead"
        );
        assert_eq!(
            checks.get(2).map(|c| c.verdict.clone()),
            Some(ConstVerdict::Match),
            "and the real aura beside them still verifies"
        );
    }

    /// The declaration scanner has to survive every visibility spelling the port uses, and must not
    /// invent a value for a composed flag mask.
    #[test]
    fn the_declaration_scanner_reads_every_visibility_and_skips_composed_masks() {
        // Arrange / Act / Assert
        assert_eq!(
            parse_const_decl("pub const AURA_MOUNTED: u32 = 78;"),
            Some(("AURA_MOUNTED".to_owned(), 78)),
            "a plain public constant reads"
        );
        assert_eq!(
            parse_const_decl("    pub(crate) const AURA_MOD_STEALTH_LEVEL: u32 = 154;"),
            Some(("AURA_MOD_STEALTH_LEVEL".to_owned(), 154)),
            "an indented crate-visible constant reads"
        );
        assert_eq!(
            parse_const_decl("        const SPELL_EFFECT_LEARN_SPELL: i64 = 36;"),
            Some(("SPELL_EFFECT_LEARN_SPELL".to_owned(), 36)),
            "a function-local constant of a different integer type reads"
        );
        assert_eq!(
            parse_const_decl("const AURA_INTERRUPT_FLAG_SHAPESHIFTING: u32 = 0x0000_8000;"),
            Some(("AURA_INTERRUPT_FLAG_SHAPESHIFTING".to_owned(), 0x8000)),
            "a hex literal with separators reads"
        );
        assert_eq!(
            parse_const_decl("const AURA_INTERRUPT_MOVING_TURNING: u32 = 0x8 | 0x10;"),
            None,
            "a composed mask has no single value to compare and is skipped"
        );
        assert_eq!(
            parse_const_decl("pub const MAX_AURAS: u32 = 48;"),
            None,
            "an unrelated constant is not collected"
        );
        assert_eq!(
            parse_const_decl("/// AURA_MOUNTED: u32 = 78 in upstream."),
            None,
            "a doc comment mentioning the shape is not a declaration"
        );
    }

    /// A row nobody has written the name of is the one strong negative available here; a row the
    /// registry speaks for must take the registry's word over the mention.
    #[test]
    fn the_registry_overrides_the_much_weaker_mention_signal() {
        // Arrange
        let enums = EnumTable::default();
        let table = Table {
            kind: TableKind::Auras,
            bound: 3,
            entries: crate::cpp::parse_aura_table(
                "pAuraHandler AuraHandler[TOTAL_AURAS] =\n{\n\
                 \x20   &Aura::HandleModStun,      //  1 SPELL_AURA_MOD_STUN\n\
                 \x20   &Aura::HandleBindSight,    //  2 SPELL_AURA_BIND_SIGHT\n\
                 \x20   &Aura::HandleUnused,       //  3 SPELL_AURA_MOD_RATING\n\
                 };\n",
                &enums,
            )
            .expect("the fixture parses"),
        };
        let mut registry = Registry::default();
        registry.auras.insert(
            "SPELL_AURA_MOD_STUN".to_owned(),
            RegistryEntry {
                state: "unhandled".to_owned(),
                evidence: "no consumer reads it".to_owned(),
            },
        );
        // The port mentions both names, but only one has been looked at.
        let mentioned: BTreeSet<String> =
            ["AURA_MOD_STUN".to_owned(), "AURA_BIND_SIGHT".to_owned()]
                .into_iter()
                .collect();

        // Act
        let coverage = cover_table(&table, &registry, &mentioned);

        // Assert
        assert_eq!(
            coverage.rows.len(),
            2,
            "the HandleUnused row is not something the port owes"
        );
        assert_eq!(
            coverage.rows.first().map(|row| row.signal),
            Some(RowSignal::DeclaredUnhandled),
            "a mention does not override an examined verdict"
        );
        assert_eq!(
            coverage.rows.get(1).map(|row| row.signal),
            Some(RowSignal::Mentioned),
            "an unexamined row falls back to the weak signal"
        );
        assert_eq!(coverage.declared, 1, "one row has been looked at");
        assert_eq!(coverage.not_applicable, 1, "and one is not ours to cover");
    }

    /// A name that appears nowhere is unported, and that negative must survive the alias rules.
    #[test]
    fn a_row_whose_name_appears_nowhere_is_reported_absent() {
        // Arrange
        let enums = EnumTable::default();
        let table = Table {
            kind: TableKind::Effects,
            bound: 2,
            entries: crate::cpp::parse_effect_table(
                "pEffect SpellEffects[MAX_SPELL_EFFECTS] =\n{\n\
                 \x20   &Spell::EffectHeal,        // 10 SPELL_EFFECT_HEAL\n\
                 \x20   &Spell::EffectSkinning,    // 82 SPELL_EFFECT_SKINNING\n\
                 };\n",
                &enums,
            )
            .expect("the fixture parses"),
        };
        let mentioned: BTreeSet<String> = ["SPELL_EFFECT_HEAL".to_owned()].into_iter().collect();

        // Act
        let coverage = cover_table(&table, &Registry::default(), &mentioned);
        let absent: Vec<&str> = coverage
            .with_signal(RowSignal::Absent)
            .iter()
            .map(|row| row.entry.name.as_str())
            .collect();

        // Assert
        assert_eq!(
            absent,
            vec!["SPELL_EFFECT_SKINNING"],
            "only the never-written name is absent"
        );
    }

    /// The alias must stop after one prefix. Accepting the bare tail (`DUMMY`, `HEAL`) would match
    /// unrelated identifiers all over the tree and make coverage look better than it is.
    #[test]
    fn the_alias_strips_one_prefix_and_no_more() {
        // Arrange / Act / Assert
        assert_eq!(
            mention_aliases(TableKind::Auras, "SPELL_AURA_MOD_STUN"),
            vec!["SPELL_AURA_MOD_STUN", "AURA_MOD_STUN"],
            "the port's aura idiom drops the SPELL_ prefix"
        );
        assert_eq!(
            mention_aliases(TableKind::Effects, "SPELL_EFFECT_DUMMY"),
            vec!["SPELL_EFFECT_DUMMY", "EFFECT_DUMMY"],
            "the effect idiom drops it too, but the bare `DUMMY` is never accepted"
        );
        assert_eq!(
            mention_aliases(TableKind::Opcodes, "CMSG_MESSAGECHAT"),
            vec!["CMSG_MESSAGECHAT"],
            "opcode names are already unambiguous and get no alias"
        );
    }

    /// Names inside comments count as mentions, because that is exactly how the port records the
    /// numeric effect ids it dispatches on — and pretending otherwise would understate coverage.
    #[test]
    fn a_name_written_in_a_comment_counts_as_a_mention() {
        // Arrange
        let line = "        spell.effect[0] = 2; // SPELL_EFFECT_SCHOOL_DAMAGE";
        let wanted: BTreeSet<&str> = ["SPELL_EFFECT_SCHOOL_DAMAGE"].into_iter().collect();

        // Act
        let hits: Vec<&str> = tokens(line).filter(|t| wanted.contains(t)).collect();

        // Assert
        assert_eq!(
            hits,
            vec!["SPELL_EFFECT_SCHOOL_DAMAGE"],
            "the tokeniser recovers the name from a trailing comment"
        );
    }
}
