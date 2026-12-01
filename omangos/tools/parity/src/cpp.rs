//! Extracts the three closed dispatch tables the C++ oracle drives spells, auras and opcodes from.
//!
//! These tables are the only places in CMaNGOS where the whole domain is enumerated in one array,
//! which makes them the only tables a port can be checked against *exhaustively* rather than
//! sampled. Three hand-run audits over them found things nothing else could: effects that silently
//! do nothing, constants declared with the wrong numeric id, and an opcode whose handler could never
//! run. This module is the machine-readable half of those audits.
//!
//! Every extractor asserts its row count against the array bound declared in the matching header
//! (`MAX_SPELL_EFFECTS`, `TOTAL_AURAS`, `NUM_MSG_TYPES`). That assertion is not ceremony: a parser
//! that silently drops rows after an upstream reformat produces a *confidently wrong* coverage
//! number, which is worse than having none at all.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

/// Where the C++ oracle checkout is expected, in the order the tool tries them.
///
/// `CLAUDE.md` names the `forgejo` path and `docs/porting/MAPPING.md` names a relative one; both
/// have been true at different times, so the tool probes rather than hard-codes. `--cpp-root` and
/// `PARITY_CPP_ROOT` override this list.
const CPP_ROOT_CANDIDATES: [&str; 3] = [
    "../mangos-classic",
    "../mangos-classic",
    "../../cmangos-classic",
];

/// The environment variable that overrides the oracle location.
pub const CPP_ROOT_ENV: &str = "PARITY_CPP_ROOT";

/// A file that must exist for a directory to be a plausible oracle checkout.
const CPP_ROOT_SENTINEL: &str = "src/game/Spells/SpellAuras.cpp";

/// Resolves the oracle checkout: the explicit argument, then the environment, then the candidates.
///
/// # Errors
///
/// Fails if the chosen path is not a CMaNGOS classic checkout, naming every location tried — a
/// coverage report against the wrong tree is worse than no report.
pub fn resolve_root(explicit: Option<&str>, repo_root: &Path) -> Result<PathBuf> {
    let mut tried: Vec<String> = Vec::new();
    let mut candidates: Vec<String> = Vec::new();
    if let Some(path) = explicit {
        candidates.push(path.to_owned());
    } else {
        if let Ok(path) = std::env::var(CPP_ROOT_ENV) {
            candidates.push(path);
        }
        candidates.extend(CPP_ROOT_CANDIDATES.iter().map(|path| (*path).to_owned()));
    }

    for candidate in candidates {
        let path = if Path::new(&candidate).is_absolute() {
            PathBuf::from(&candidate)
        } else {
            repo_root.join(&candidate)
        };
        if path.join(CPP_ROOT_SENTINEL).is_file() {
            return Ok(path);
        }
        tried.push(path.display().to_string());
    }
    bail!(
        "no CMaNGOS classic checkout found (looked for `{CPP_ROOT_SENTINEL}` under: {}); \
         pass --cpp-root or set {CPP_ROOT_ENV}",
        tried.join(", ")
    )
}

/// How much of a table row the oracle actually implements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Coverage {
    /// A genuine handler: the oracle runs code when this row is dispatched.
    Real,
    /// `HandleNoImmediateEffect` — the aura *is* implemented, just at its consumption sites rather
    /// than at apply time. The trailing comment usually names where. Counting these as unhandled
    /// would report 47 of 192 auras missing when they are the most heavily used ones in the game.
    Elsewhere,
    /// Nothing to port: an unused id, a server-only opcode, or a hard no-op.
    NotApplicable,
}

impl Coverage {
    /// The short label used in the report.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Real => "real",
            Self::Elsewhere => "elsewhere",
            Self::NotApplicable => "n/a",
        }
    }

    /// Whether the port is expected to contain something for this row.
    #[must_use]
    pub fn is_expected(self) -> bool {
        matches!(self, Self::Real | Self::Elsewhere)
    }
}

/// One row of a dispatch table.
#[derive(Clone, Debug)]
pub struct Entry {
    /// The row index, which is also the wire/DBC id.
    pub id: u32,
    /// The `SPELL_EFFECT_*` / `SPELL_AURA_*` / `CMSG_*` name.
    pub name: String,
    /// The handler symbol, without its class prefix.
    pub handler: String,
    /// The trailing comment with the id and name stripped. For `HandleNoImmediateEffect` rows this
    /// is the single most useful field in the table: it names where the aura is really read.
    pub comment: String,
    /// The oracle's own coverage of this row.
    pub coverage: Coverage,
    /// The opcode's `STATUS_*` gate. `None` for the spell tables, which have no such column.
    pub status: Option<String>,
}

/// A C++ enum flattened to both lookup directions.
#[derive(Clone, Debug, Default)]
pub struct EnumTable {
    /// Name to id — the direction the constant check needs.
    pub by_name: BTreeMap<String, u32>,
    /// Id to name — used to backfill the one effect row whose comment omits its name.
    pub by_id: BTreeMap<u32, String>,
}

impl EnumTable {
    /// Collects every `PREFIX_SOMETHING = <literal>` entry in a header.
    ///
    /// Prefix-scoped rather than brace-scoped because these headers interleave the enum body with
    /// doxygen blocks; anchoring on the name prefix is both simpler and immune to comment nesting.
    /// The array bounds (`MAX_SPELL_EFFECTS`, `TOTAL_AURAS`) do not carry the prefix, so they are
    /// excluded for free.
    #[must_use]
    pub fn parse(src: &str, prefix: &str) -> Self {
        let mut table = Self::default();
        for line in src.lines() {
            let text = line.trim();
            if !text.starts_with(prefix) {
                continue;
            }
            let Some((name, tail)) = text.split_once('=') else {
                continue;
            };
            let name = name.trim();
            if !name
                .chars()
                .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
            {
                continue;
            }
            let literal = tail
                .trim()
                .split([',', ' ', '/'])
                .next()
                .unwrap_or("")
                .trim();
            let Some(value) = parse_int(literal) else {
                continue;
            };
            table.by_name.insert(name.to_owned(), value);
            table.by_id.entry(value).or_insert_with(|| name.to_owned());
        }
        table
    }
}

/// Parses a Rust or C++ integer literal, tolerating `0x` and digit separators.
///
/// Returns `None` for anything that is not a single literal — `0x8 | 0x10` is a composed flag mask,
/// not a table id, and guessing at its value would be worse than skipping it.
#[must_use]
pub fn parse_int(literal: &str) -> Option<u32> {
    let cleaned: String = literal.trim().chars().filter(|ch| *ch != '_').collect();
    let text = strip_int_suffix(&cleaned);
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).ok();
    }
    text.parse().ok()
}

/// Rust integer type suffixes, longest first so `u8` cannot shadow `usize`.
const INT_SUFFIXES: [&str; 10] = [
    "usize", "isize", "u64", "i64", "u32", "i32", "u16", "i16", "u8", "i8",
];

/// Strips a Rust type suffix (`130u32`) without touching the digits of a bare literal.
fn strip_int_suffix(text: &str) -> &str {
    for suffix in INT_SUFFIXES {
        if let Some(head) = text.strip_suffix(suffix)
            && !head.is_empty()
        {
            return head;
        }
    }
    text
}

/// Reads a declared array bound, whether it is an enum member or a `#define`.
///
/// # Errors
///
/// Fails if the bound is absent, which means the header moved and every row count below it is
/// unverifiable.
pub fn parse_bound(src: &str, name: &str) -> Result<usize> {
    for line in src.lines() {
        let text = line.trim();
        let text = text.strip_prefix("#define ").unwrap_or(text).trim_start();
        let Some(rest) = text.strip_prefix(name) else {
            continue;
        };
        // Whole-word only: `NUM_MSG_TYPES` must not match `NUM_MSG_TYPES_EXTRA`.
        if rest.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '_') {
            continue;
        }
        let literal = rest.trim_start().trim_start_matches('=').trim();
        let literal = literal.split([',', ' ', '/']).next().unwrap_or("").trim();
        if let Some(value) = parse_int(literal) {
            return Ok(value as usize);
        }
    }
    bail!("no `{name}` bound declared")
}

/// Splits `&Class::Handler,   // 14 SPELL_AURA_FOO  implemented in Bar::Baz` into its parts.
fn parse_handler_row(line: &str, class: &str) -> Option<(u32, Option<String>, String, String)> {
    let text = line.trim();
    let rest = text.strip_prefix('&')?.strip_prefix(class)?;
    let rest = rest.strip_prefix("::")?;
    let (handler, tail) = rest.split_once(',')?;
    let comment = tail.trim().strip_prefix("//")?.trim();
    let (id_token, tail) = comment
        .split_once(char::is_whitespace)
        .unwrap_or((comment, ""));
    let id = id_token.parse().ok()?;
    let tail = tail.trim();
    // The name is the next token, when the row carries one — effect row 0 does not.
    let (name, comment) = if tail.starts_with("SPELL_") {
        match tail.split_once(char::is_whitespace) {
            Some((first, rest)) => (Some(first.to_owned()), rest.trim().to_owned()),
            None => (Some(tail.to_owned()), String::new()),
        }
    } else {
        (None, tail.to_owned())
    };
    Some((id, name, handler.trim().to_owned(), comment))
}

/// Reads a `&Class::Handler` dispatch array between its declaration marker and the closing `};`.
///
/// `absent` names the handlers that mean "nothing here"; `elsewhere` names the ones that mean
/// "implemented at the consumption site". Everything else is a real handler.
fn parse_handler_table(
    src: &str,
    decl_marker: &str,
    class: &str,
    enums: &EnumTable,
    absent: &[&str],
    elsewhere: &[&str],
) -> Result<Vec<Entry>> {
    let start = src
        .find(decl_marker)
        .with_context(|| format!("no `{decl_marker}` declaration"))?;
    let body = src.get(start..).unwrap_or_default();
    let end = body
        .find("\n};")
        .with_context(|| format!("`{decl_marker}` array is not terminated by `}};`"))?;
    let body = body.get(..end).unwrap_or_default();

    let mut entries = Vec::new();
    for line in body.lines() {
        let Some((id, name, handler, comment)) = parse_handler_row(line, class) else {
            continue;
        };
        let coverage = if absent.contains(&handler.as_str()) {
            Coverage::NotApplicable
        } else if elsewhere.contains(&handler.as_str()) {
            Coverage::Elsewhere
        } else {
            Coverage::Real
        };
        let name = name
            .or_else(|| enums.by_id.get(&id).cloned())
            .unwrap_or_else(|| format!("{class}_{id}"));
        entries.push(Entry {
            id,
            name,
            handler,
            comment,
            coverage,
            status: None,
        });
    }
    Ok(entries)
}

/// Extracts `pEffect SpellEffects[MAX_SPELL_EFFECTS]`.
///
/// # Errors
///
/// Fails if the array cannot be located or terminated.
pub fn parse_effect_table(src: &str, enums: &EnumTable) -> Result<Vec<Entry>> {
    parse_handler_table(
        src,
        "pEffect SpellEffects[",
        "Spell",
        enums,
        &["EffectNULL", "EffectUnused"],
        &[],
    )
}

/// Extracts `pAuraHandler AuraHandler[TOTAL_AURAS]`.
///
/// # Errors
///
/// Fails if the array cannot be located or terminated.
pub fn parse_aura_table(src: &str, enums: &EnumTable) -> Result<Vec<Entry>> {
    parse_handler_table(
        src,
        "pAuraHandler AuraHandler[",
        "Aura",
        enums,
        &["HandleNULL", "HandleUnused"],
        &["HandleNoImmediateEffect"],
    )
}

/// Handlers that mean an opcode is not something a 1.12 client sends us to act on.
const OPCODE_INERT_HANDLERS: [&str; 3] = ["Handle_NULL", "Handle_ServerSide", "Handle_Deprecated"];

/// Extracts `OpcodeHandler opcodeTable[NUM_MSG_TYPES]`.
///
/// A row is client-sendable only if it is neither a placeholder handler nor gated `STATUS_NEVER`.
/// Two rows (`CMSG_PING`, `CMSG_AUTH_SESSION`) are genuinely client-sent yet declared `STATUS_NEVER`
/// because the socket layer answers them before the session exists; they are excluded here by the
/// same rule as everything else, and that is a known, deliberate under-count of two.
///
/// # Errors
///
/// Fails if the array cannot be located or terminated.
pub fn parse_opcode_table(src: &str) -> Result<Vec<Entry>> {
    let start = src
        .find("opcodeTable[")
        .context("no `opcodeTable[` declaration")?;
    let body = src.get(start..).unwrap_or_default();
    let end = body
        .find("\n};")
        .context("`opcodeTable[` array is not terminated by `}};`")?;
    let body = body.get(..end).unwrap_or_default();

    let mut entries = Vec::new();
    for line in body.lines() {
        let text = line.trim();
        let Some(rest) = text.strip_prefix("/*") else {
            continue;
        };
        let Some((id_token, rest)) = rest.split_once("*/") else {
            continue;
        };
        let Some(id) = parse_int(id_token.trim()) else {
            continue;
        };
        let Some((_, rest)) = rest.split_once('"') else {
            continue;
        };
        let Some((name, rest)) = rest.split_once('"') else {
            continue;
        };
        let fields: Vec<&str> = rest
            .trim_start_matches(',')
            .split(',')
            .map(str::trim)
            .collect();
        let status = fields.first().copied().unwrap_or("").to_owned();
        let handler = fields
            .iter()
            .find_map(|field| field.split("::").nth(1))
            .unwrap_or("")
            .trim_end_matches(['}', ']', ' '])
            .to_owned();
        let coverage =
            if status == "STATUS_NEVER" || OPCODE_INERT_HANDLERS.contains(&handler.as_str()) {
                Coverage::NotApplicable
            } else {
                Coverage::Real
            };
        entries.push(Entry {
            id,
            name: name.to_owned(),
            handler,
            comment: String::new(),
            coverage,
            status: Some(status),
        });
    }
    Ok(entries)
}

/// Which of the three tables a command is talking about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableKind {
    /// `pEffect SpellEffects[]`.
    Effects,
    /// `pAuraHandler AuraHandler[]`.
    Auras,
    /// `OpcodeHandler opcodeTable[]`.
    Opcodes,
}

impl TableKind {
    /// Every table, in report order.
    pub const ALL: [Self; 3] = [Self::Effects, Self::Auras, Self::Opcodes];

    /// The `--table` argument spelling.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Effects => "effects",
            Self::Auras => "auras",
            Self::Opcodes => "opcodes",
        }
    }

    /// The C++ symbol whose value bounds the array.
    #[must_use]
    pub fn bound_name(self) -> &'static str {
        match self {
            Self::Effects => "MAX_SPELL_EFFECTS",
            Self::Auras => "TOTAL_AURAS",
            Self::Opcodes => "NUM_MSG_TYPES",
        }
    }
}

/// One extracted table with the bound it was checked against.
#[derive(Clone, Debug)]
pub struct Table {
    /// Which table this is.
    pub kind: TableKind,
    /// The rows, in id order.
    pub entries: Vec<Entry>,
    /// The bound declared in the header, which equals `entries.len()`.
    pub bound: usize,
}

impl Table {
    /// How many rows carry the given coverage.
    #[must_use]
    pub fn count(&self, coverage: Coverage) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.coverage == coverage)
            .count()
    }
}

/// All three tables, plus the enums the constant check compares against.
#[derive(Clone, Debug)]
pub struct Oracle {
    /// Where it was read from.
    pub root: PathBuf,
    /// `enum SpellEffects`.
    pub effect_enum: EnumTable,
    /// `enum AuraType`.
    pub aura_enum: EnumTable,
    /// The three dispatch tables.
    pub tables: Vec<Table>,
}

/// Checks every extracted table against the bound its own header declares.
///
/// This is the assertion the whole report rests on. An extractor that silently drops rows after an
/// upstream reformat still produces a plausible-looking coverage percentage, and a plausible-looking
/// wrong number is worse than an error: it gets quoted. Row ids are checked to equal their index for
/// the same reason — the tables are positional, so an id that has drifted from its slot means every
/// name in the report is attached to the wrong number.
///
/// # Errors
///
/// Fails on the first table whose row count or id ordering disagrees with the oracle.
pub fn assert_tables_intact(tables: &[Table]) -> Result<()> {
    for table in tables {
        if table.entries.len() != table.bound {
            bail!(
                "{} extracted {} rows but `{}` declares {}; the extractor is out of date with the \
                 oracle and every number derived from it would be wrong",
                table.kind.label(),
                table.entries.len(),
                table.kind.bound_name(),
                table.bound
            );
        }
        for (index, entry) in table.entries.iter().enumerate() {
            if entry.id as usize != index {
                bail!(
                    "{} row {index} carries id {}; the table is not in index order and ids cannot \
                     be trusted",
                    table.kind.label(),
                    entry.id
                );
            }
        }
    }
    Ok(())
}

impl Oracle {
    /// One table by kind.
    #[must_use]
    pub fn table(&self, kind: TableKind) -> Option<&Table> {
        self.tables.iter().find(|table| table.kind == kind)
    }

    /// Reads and validates every table under `root`.
    ///
    /// # Errors
    ///
    /// Fails if a source file is unreadable, an array cannot be parsed, or — critically — a row
    /// count disagrees with the bound declared in its own header. That last case is the one worth
    /// failing loudly on: it means the extractor silently lost rows, and every coverage number
    /// derived from it would be confidently wrong.
    pub fn load(root: &Path) -> Result<Self> {
        let read = |relative: &str| -> Result<String> {
            let path = root.join(relative);
            std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))
        };

        let effect_header = read("src/game/Spells/SpellEffectDefines.h")?;
        let aura_header = read("src/game/Spells/SpellAuraDefines.h")?;
        let opcode_header = read("src/game/Server/Opcodes.h")?;
        let effect_enum = EnumTable::parse(&effect_header, "SPELL_EFFECT_");
        let aura_enum = EnumTable::parse(&aura_header, "SPELL_AURA_");

        let tables = vec![
            Table {
                kind: TableKind::Effects,
                entries: parse_effect_table(
                    &read("src/game/Spells/SpellEffects.cpp")?,
                    &effect_enum,
                )?,
                bound: parse_bound(&effect_header, TableKind::Effects.bound_name())?,
            },
            Table {
                kind: TableKind::Auras,
                entries: parse_aura_table(&read("src/game/Spells/SpellAuras.cpp")?, &aura_enum)?,
                bound: parse_bound(&aura_header, TableKind::Auras.bound_name())?,
            },
            Table {
                kind: TableKind::Opcodes,
                entries: parse_opcode_table(&read("src/game/Server/Opcodes.cpp")?)?,
                bound: parse_bound(&opcode_header, TableKind::Opcodes.bound_name())?,
            },
        ];

        assert_tables_intact(&tables)?;

        Ok(Self {
            root: root.to_owned(),
            effect_enum,
            aura_enum,
            tables,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real shape of `pEffect SpellEffects[]`, including row 0 (which carries no name) and the
    /// `EffectUnused` rows whose trailing prose explains why they are dead.
    #[test]
    fn the_effect_table_separates_real_handlers_from_unused_ids() {
        // Arrange
        let enums = EnumTable::parse(
            "enum SpellEffects\n{\n    SPELL_EFFECT_NONE = 0,\n    \
             SPELL_EFFECT_INSTAKILL = 1,\n};\n",
            "SPELL_EFFECT_",
        );
        let src = "pEffect SpellEffects[MAX_SPELL_EFFECTS] =\n{\n\
             \x20   &Spell::EffectNULL,                                     //  0\n\
             \x20   &Spell::EffectInstaKill,                                //  1 SPELL_EFFECT_INSTAKILL\n\
             \x20   &Spell::EffectUnused,                                   //  4 SPELL_EFFECT_PORTAL_TELEPORT          unused from pre-1.2.1\n\
             };\n";

        // Act
        let entries = parse_effect_table(src, &enums).expect("the array parses");

        // Assert
        assert_eq!(entries.len(), 3, "every row is extracted");
        let first = entries.first().expect("row 0 exists");
        assert_eq!(
            first.name, "SPELL_EFFECT_NONE",
            "row 0 has no name in the table and is backfilled from the enum"
        );
        assert_eq!(
            first.coverage,
            Coverage::NotApplicable,
            "EffectNULL is not a handler"
        );
        assert_eq!(
            entries.get(1).map(|e| e.coverage),
            Some(Coverage::Real),
            "EffectInstaKill is a real handler"
        );
        let unused = entries.get(2).expect("the unused row exists");
        assert_eq!(
            unused.coverage,
            Coverage::NotApplicable,
            "EffectUnused is nothing to port"
        );
        assert_eq!(
            unused.comment, "unused from pre-1.2.1",
            "the trailing prose survives, since it is the reason the row is dead"
        );
    }

    /// `HandleNoImmediateEffect` is the single easiest way to misread this table: it looks like a
    /// no-op and is in fact 47 of the game's most-used auras, implemented at their read sites. The
    /// comment naming that site must survive, because it is the only pointer to the real code.
    #[test]
    fn no_immediate_effect_auras_count_as_implemented_elsewhere() {
        // Arrange
        let enums = EnumTable::default();
        let src = "pAuraHandler AuraHandler[TOTAL_AURAS] =\n{\n\
             \x20   &Aura::HandleNULL,                                      //  0 SPELL_AURA_NONE\n\
             \x20   &Aura::HandleBindSight,                                 //  1 SPELL_AURA_BIND_SIGHT\n\
             \x20   &Aura::HandleNoImmediateEffect,                         // 15 SPELL_AURA_DAMAGE_SHIELD      implemented in Unit::DealMeleeDamage\n\
             \x20   &Aura::HandleUnused,                                    // 189 SPELL_AURA_MOD_RATING (not used in 1.12.1)\n\
             };\n";

        // Act
        let entries = parse_aura_table(src, &enums).expect("the array parses");

        // Assert
        assert_eq!(entries.len(), 4, "every row is extracted");
        let shield = entries.get(2).expect("the damage shield row exists");
        assert_eq!(
            shield.coverage,
            Coverage::Elsewhere,
            "HandleNoImmediateEffect means implemented elsewhere, not unhandled"
        );
        assert!(
            shield.coverage.is_expected(),
            "so the port is still expected to contain something for it"
        );
        assert_eq!(
            shield.comment, "implemented in Unit::DealMeleeDamage",
            "the comment names where, which is the only pointer to the real code"
        );
        assert_eq!(
            entries.first().map(|e| e.coverage),
            Some(Coverage::NotApplicable),
            "HandleNULL is nothing to port"
        );
        assert_eq!(
            entries.get(3).map(|e| e.coverage),
            Some(Coverage::NotApplicable),
            "HandleUnused is nothing to port"
        );
    }

    /// The opcode table's exclusions decide the denominator, so each one is pinned.
    #[test]
    fn only_client_sendable_opcodes_count_as_expected() {
        // Arrange
        let src = "OpcodeHandler opcodeTable[NUM_MSG_TYPES] =\n{\n\
             \x20   /*0x000*/ { \"MSG_NULL_ACTION\",   STATUS_NEVER,    PROCESS_INPLACE,      &WorldSession::Handle_NULL},\n\
             \x20   /*0x001*/ { \"SMSG_DBLOOKUP\",     STATUS_NEVER,    PROCESS_INPLACE,      &WorldSession::Handle_ServerSide},\n\
             \x20   /*0x002*/ { \"CMSG_MESSAGECHAT\",  STATUS_LOGGEDIN, PROCESS_THREADUNSAFE, &WorldSession::HandleMessagechatOpcode},\n\
             \x20   /*0x003*/ { \"CMSG_OLD_THING\",    STATUS_LOGGEDIN, PROCESS_INPLACE,      &WorldSession::Handle_Deprecated},\n\
             };\n";

        // Act
        let entries = parse_opcode_table(src).expect("the array parses");

        // Assert
        assert_eq!(entries.len(), 4, "every row is extracted");
        let expected: Vec<&str> = entries
            .iter()
            .filter(|entry| entry.coverage.is_expected())
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(
            expected,
            vec!["CMSG_MESSAGECHAT"],
            "STATUS_NEVER, Handle_ServerSide and Handle_Deprecated are all excluded"
        );
        assert_eq!(
            entries.get(2).map(|e| e.handler.as_str()),
            Some("HandleMessagechatOpcode"),
            "the handler symbol is recovered without its class"
        );
        assert_eq!(
            entries.get(2).and_then(|e| e.status.as_deref()),
            Some("STATUS_LOGGEDIN"),
            "and so is the status gate"
        );
        assert_eq!(entries.get(2).map(|e| e.id), Some(2), "ids are hex-parsed");
    }

    /// Both bound spellings in the oracle's headers must read, since a missing bound disables the
    /// only assertion protecting the whole report.
    #[test]
    fn array_bounds_read_from_both_an_enum_member_and_a_define() {
        // Arrange / Act / Assert
        let header = "enum SpellEffects\n{\n    SPELL_EFFECT_NONE = 0,\n    \
             MAX_SPELL_EFFECTS                      = 130\n};\n";
        assert_eq!(
            parse_bound(header, "MAX_SPELL_EFFECTS").expect("the bound reads"),
            130,
            "an enum member bound is read"
        );

        let header =
            "#define NUM_MSG_TYPES 0x33C\nextern OpcodeHandler opcodeTable[NUM_MSG_TYPES];\n";
        assert_eq!(
            parse_bound(header, "NUM_MSG_TYPES").expect("the bound reads"),
            0x33C,
            "a hex `#define` bound is read, and the `extern` reference does not shadow it"
        );

        assert!(
            parse_bound("nothing here\n", "TOTAL_AURAS").is_err(),
            "an absent bound is an error, not a silent zero"
        );
    }

    /// The enum parse feeds the constant check, so its literal handling is pinned separately.
    #[test]
    fn the_enum_parse_reads_names_and_skips_the_array_bound() {
        // Arrange
        let src = "enum AuraType\n{\n\
             \x20   SPELL_AURA_NONE = 0,\n\
             \x20   /** doxygen prose mentioning SPELL_AURA_MOD_STEALTH */\n\
             \x20   SPELL_AURA_MOD_STUN = 12,\n\
             \x20   TOTAL_AURAS = 192\n};\n";

        // Act
        let table = EnumTable::parse(src, "SPELL_AURA_");

        // Assert
        assert_eq!(
            table.by_name.len(),
            2,
            "only real enum members are collected"
        );
        assert_eq!(
            table.by_name.get("SPELL_AURA_MOD_STUN"),
            Some(&12),
            "the id is the enum value, not the line number"
        );
        assert!(
            !table.by_name.contains_key("TOTAL_AURAS"),
            "the array bound is not an aura"
        );
        assert_eq!(
            table.by_id.get(&0).map(String::as_str),
            Some("SPELL_AURA_NONE"),
            "the reverse direction is available for backfilling names"
        );
    }

    /// The guard against a silent parse regression. Without it a reformat upstream would shrink the
    /// extracted table and the report would still print a confident, wrong percentage.
    #[test]
    fn a_row_count_that_disagrees_with_the_declared_bound_is_an_error() {
        // Arrange: three real rows, but the header says the array holds four.
        let enums = EnumTable::default();
        let entries = parse_aura_table(
            "pAuraHandler AuraHandler[TOTAL_AURAS] =\n{\n\
             \x20   &Aura::HandleNULL,         //  0 SPELL_AURA_NONE\n\
             \x20   &Aura::HandleBindSight,    //  1 SPELL_AURA_BIND_SIGHT\n\
             \x20   &Aura::HandleModPossess,   //  2 SPELL_AURA_MOD_POSSESS\n\
             };\n",
            &enums,
        )
        .expect("the fixture parses");

        // Act / Assert
        let intact = Table {
            kind: TableKind::Auras,
            bound: 3,
            entries: entries.clone(),
        };
        assert!(
            assert_tables_intact(std::slice::from_ref(&intact)).is_ok(),
            "a table matching its bound passes"
        );

        let short = Table {
            kind: TableKind::Auras,
            bound: 4,
            entries: entries.clone(),
        };
        let error = assert_tables_intact(std::slice::from_ref(&short))
            .expect_err("a short table must not pass");
        assert!(
            error.to_string().contains("TOTAL_AURAS"),
            "the error names the bound that was violated, got: {error}"
        );

        let mut shuffled = entries;
        if let Some(row) = shuffled.get_mut(1) {
            row.id = 7;
        }
        let misordered = Table {
            kind: TableKind::Auras,
            bound: 3,
            entries: shuffled,
        };
        assert!(
            assert_tables_intact(std::slice::from_ref(&misordered)).is_err(),
            "an id that has drifted from its slot is caught too"
        );
    }

    /// Composed flag masks are not table ids; guessing at their value would be worse than skipping.
    #[test]
    fn only_single_integer_literals_parse() {
        // Arrange / Act / Assert
        assert_eq!(parse_int("130"), Some(130), "decimal parses");
        assert_eq!(parse_int("0x33C"), Some(0x33C), "hex parses");
        assert_eq!(
            parse_int("0x0000_8000"),
            Some(0x8000),
            "Rust digit separators are tolerated"
        );
        assert_eq!(parse_int("0x8 | 0x10"), None, "a composed mask is skipped");
        assert_eq!(parse_int("MAX_THING"), None, "a symbolic value is skipped");
    }
}
