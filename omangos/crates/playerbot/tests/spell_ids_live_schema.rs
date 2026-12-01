//! Live-schema guard for every spell id the bot class trees cast.
//!
//! The class rotations address spells by raw id. Nothing in the type system says an id is a real
//! 1.12.1 spell, let alone the spell the constant is *named* for, so wrong ids sat in the tree for
//! months without a single test going red — a bot simply never cast the ability. Three real
//! examples that this file exists to make impossible:
//!
//! * `druid::MAUL` was `10628`, which is **Grace of Air Totem rank 2**. The feral bear rotation's
//!   headline ability had therefore never fired.
//! * `druid::SWIPE_BEAR` was `26996` and `druid::DEMORALIZING_ROAR` was `26998` — Burning Crusade
//!   ids that do not exist in `vanilla.spell_template` at all.
//! * `rogue::VANISH` was `11327`, the stealth-form-locked effect half. The castable spell is
//!   1856/1857; 11327 carries a `stances` mask the rogue can never satisfy from the open.
//!
//! The test parses the constant tables out of the source rather than listing ids, so a *newly
//! added* constant is covered the moment it is written. It is named to be collected by
//! `just check-db` and is `#[ignore]`d in the offline suite, exactly like the other live-schema
//! guards in this workspace. Read-only: it runs `SELECT`s and nothing else.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use sqlx::Row as _;

const DATABASE_URL: &str = "postgres://mangos:mangos@127.0.0.1:5432/mangos";

/// `SPELL_EFFECT_LEARN_SPELL`. Every trainable rank has a second row carrying this effect whose
/// `effecttriggerspell1` is the castable rank — that is the row `npc_trainer` points at, and it is
/// never what a rotation wants to cast. upstream: `SharedDefines.h` `SPELL_EFFECT_LEARN_SPELL`.
const SPELL_EFFECT_LEARN_SPELL: i64 = 36;

/// Constants whose declared name does not normalise onto the `spell_template` name.
const NAME_ALIASES: &[(&str, &str)] = &[
    // The bear-form Swipe, disambiguated from the (TBC) cat-form one in the constant's name.
    ("SWIPE_BEAR", "Swipe"),
    // Blizzard renamed it "Curse of the Elements"; every server and addon says "Curse of Elements".
    ("CURSE_OF_ELEMENTS", "Curse of the Elements"),
    // Apostrophes are dropped by the identifier, not by the normaliser.
    ("NATURE_SWIFTNESS", "Nature's Swiftness"),
    // The aura the castable Bloodrage applies (29131), named apart from the cast it comes from.
    ("BLOODRAGE_AURA", "Bloodrage"),
];

/// Ids in the `cast <name>` chat table that deliberately name a post-vanilla spell. The table is
/// shared across expansions (`data/spells.rs` is not feature-gated), so these are expected to be
/// absent from `vanilla.spell_template` and are exempt from the existence check.
const NON_VANILLA_CHAT_SPELLS: &[u32] = &[
    31789, // Righteous Defense (TBC paladin taunt)
    62124, // Hand of Reckoning (WotLK paladin taunt)
    31224, // Cloak of Shadows (TBC rogue)
    47585, // Dispersion (WotLK priest)
    30758, // "aedm" — the RTSC movement spell, not a player ability
];

/// Ids that are a *form-locked effect half*: the spell that the castable one applies, gated behind
/// the very form it creates, so a bot can never cast it from the open.
///
/// There is deliberately no general rule here. A `stances` mask is normal and correct for most of
/// these abilities — Maul really does require bear form, Ambush really does require stealth — so
/// "has a form requirement" cannot be the test. Vanish is the pathological case: the rogue presses
/// 1856/1857, which *apply* 11327/11329, and those carry the stealth-form mask. Naming the handful
/// that behave this way is precise and cannot produce a false positive; a heuristic could not say
/// the same.
const FORM_LOCKED_EFFECT_HALVES: &[(u32, &str)] = &[
    (11327, "Vanish rank 1 — the castable spell is 1856"),
    (11329, "Vanish rank 2 — the castable spell is 1857"),
];

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Lowercase, alphanumerics only — `Power Word: Fortitude` and `POWER_WORD_FORTITUDE` both become
/// `powerwordfortitude`.
fn normalise(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// One parsed constant: where it came from, what it is called, and the id it names.
#[derive(Debug)]
struct SpellConst {
    origin: String,
    ident: String,
    id: u32,
    /// `false` for a constant the source explicitly marks as a TBC/WotLK id.
    vanilla: bool,
    /// `true` for a singular named constant, whose id must also *be* the spell the name claims.
    /// `false` for a rank/family table or a chat alias, where several distinct spells are pooled on
    /// purpose and only the existence claim applies.
    strict: bool,
}

/// Parses `pub const NAME: SpellId = SpellId(<id>);` out of `data/spells/vanilla.rs`, skipping the
/// `deathknight` module (WotLK-only, behind `#[cfg(feature = "wotlk")]`) and any constant whose
/// trailing comment marks it `(tbc)` / `(wotlk)`.
fn parse_vanilla_constants(source: &str) -> Vec<SpellConst> {
    let mut module = String::new();
    let mut out = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("pub mod ") {
            module.clear();
            module.push_str(rest.trim_end_matches(" {"));
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("pub const ") else {
            continue;
        };
        let Some((ident, tail)) = rest.split_once(": SpellId = SpellId(") else {
            continue;
        };
        let Some((digits, comment)) = tail.split_once(");") else {
            continue;
        };
        let Ok(id) = digits.parse::<u32>() else {
            continue;
        };
        if module == "deathknight" {
            continue;
        }
        let vanilla = !comment.contains("(tbc") && !comment.contains("(wotlk");
        out.push(SpellConst {
            origin: format!("vanilla.rs {module}"),
            ident: ident.to_owned(),
            id,
            vanilla,
            strict: true,
        });
    }
    out
}

/// Every `SpellId(<id>)` inside a `pub const NAME: &[SpellId]` rank table in `aura_helpers.rs`,
/// tagged with the table it came from.
fn parse_rank_tables(source: &str) -> Vec<SpellConst> {
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("pub const ")
            && let Some((ident, _)) = rest.split_once(": &[SpellId]")
        {
            current = Some(ident.to_owned());
        }
        let Some(table) = current.clone() else {
            continue;
        };
        let mut rest = trimmed;
        while let Some(at) = rest.find("SpellId(") {
            rest = &rest[at + "SpellId(".len()..];
            let end = rest.find(')').unwrap_or(0);
            if let Ok(id) = rest[..end].parse::<u32>() {
                out.push(SpellConst {
                    origin: "aura_helpers.rs".to_owned(),
                    ident: table.clone(),
                    id,
                    vanilla: true,
                    strict: false,
                });
            }
            rest = &rest[end..];
        }
        if trimmed.ends_with("];") {
            current = None;
        }
    }
    out
}

/// The `"<name>" => <id>,` arms of `lookup_spell_by_name`.
fn parse_chat_lookup(source: &str) -> Vec<SpellConst> {
    let mut out = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        let Some((keys, tail)) = trimmed.split_once("=>") else {
            continue;
        };
        if !keys.trim_start().starts_with('"') {
            continue;
        }
        let value = tail.split("//").next().unwrap_or(tail).trim();
        let Ok(id) = value.trim_end_matches(',').parse::<u32>() else {
            continue;
        };
        let first = keys.trim().trim_matches(|c| c == '"' || c == ' ');
        let name = first.split('"').next().unwrap_or(first);
        out.push(SpellConst {
            origin: "spells.rs lookup_spell_by_name".to_owned(),
            ident: name.to_owned(),
            id,
            vanilla: !NON_VANILLA_CHAT_SPELLS.contains(&id),
            strict: false,
        });
    }
    out
}

/// The spec-local `const NAME: SpellId = SpellId(<id>);` declarations inside `src/classes/`.
///
/// Three of the ids this guard was written for lived here, not in the shared table: all three
/// warlock specs declared their own `CURSE_OF_AGONY = 11722`, which is Curse of the Elements.
/// `&[SpellId]` tables in the same files are collected too, but only under the existence claim.
///
/// A spec-local rank table routinely names its top rank by *constant* (`SEAL_OF_RIGHTEOUSNESS`)
/// rather than by literal, so bare identifiers are resolved against the file's own constants and
/// then `data/spells/vanilla.rs`, preferring the module named after the class directory (the two
/// identifiers that repeat across modules, `DEATH_COIL` and `NATURE_SWIFTNESS`, are both
/// single-rank). Anything left unresolved is pushed to `unresolved` — an identifier the parser
/// cannot see is an id the guard cannot check, which is the vacuous pass this file exists to stop.
fn parse_class_tree(
    dir: &Path,
    vanilla: &[SpellConst],
    unresolved: &mut Vec<String>,
    aura_checks: &mut Vec<SpellConst>,
) -> anyhow::Result<Vec<SpellConst>> {
    // ident -> [(module, id)], from `data/spells/vanilla.rs`.
    let mut by_ident: HashMap<&str, Vec<(&str, u32)>> = HashMap::new();
    for spell in vanilla {
        let module = spell.origin.strip_prefix("vanilla.rs ").unwrap_or("");
        by_ident
            .entry(spell.ident.as_str())
            .or_default()
            .push((module, spell.id));
    }

    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        for entry in std::fs::read_dir(&path)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            // The death-knight tree is WotLK-only and compiled out of a vanilla build.
            let is_rust = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"));
            if !is_rust || path.to_string_lossy().contains("deathknight") {
                continue;
            }
            parse_class_file(&path, &by_ident, &mut out, unresolved, aura_checks)?;
        }
    }
    Ok(out)
}

/// One `src/classes/**.rs`: its spec-local constants, its `&[SpellId]` tables, and its single-id
/// aura-presence checks. Split out of [`parse_class_tree`], which is now just the directory walk.
fn parse_class_file(
    path: &Path,
    by_ident: &HashMap<&str, Vec<(&str, u32)>>,
    out: &mut Vec<SpellConst>,
    unresolved: &mut Vec<String>,
    aura_checks: &mut Vec<SpellConst>,
) -> anyhow::Result<()> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    // `classes/paladin/holy.rs` belongs to `paladin`; `classes/rogue.rs` to `rogue`.
    let class_module = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .filter(|&d| d != "classes")
        .map_or_else(
            || {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_owned()
            },
            str::to_owned,
        );
    // Path-relative so `paladin/holy.rs` and `priest/holy.rs` stay distinct — they declare
    // different tables, and collapsing them onto one key would hide a gap in either.
    let origin = path.to_string_lossy().rsplit_once("/classes/").map_or_else(
        || format!("classes/{name}"),
        |(_, rel)| format!("classes/{rel}"),
    );
    let source = std::fs::read_to_string(path)?;

    // File-local `const NAME: SpellId = SpellId(<id>);`, collected first so a table below can
    // name one.
    let mut local: HashMap<&str, u32> = HashMap::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("pub const ")
            .or_else(|| trimmed.strip_prefix("const "))
            && let Some((ident, tail)) = rest.split_once(": SpellId = SpellId(")
            && let Some((digits, _)) = tail.split_once(");")
            && let Ok(id) = digits.parse::<u32>()
        {
            local.insert(ident, id);
        }
    }
    let resolve = |ident: &str| -> Option<u32> {
        if let Some(&id) = local.get(ident) {
            return Some(id);
        }
        let candidates = by_ident.get(ident)?;
        candidates
            .iter()
            .find(|(module, _)| *module == class_module)
            .or_else(|| (candidates.len() == 1).then(|| candidates.first())?)
            .map(|&(_, id)| id)
    };

    parse_single_id_aura_checks(&source, &origin, &resolve, unresolved, aura_checks);
    parse_class_file_constants(&source, &origin, &resolve, unresolved, out);
    Ok(())
}

/// The single-id aura-presence checks in one class file (`Bt::target_missing(IMMOLATE)`), resolved
/// to ids so the guard can insist the spell they name really has only one rank — the `_any_rank`
/// form is mandatory for everything else.
fn parse_single_id_aura_checks(
    source: &str,
    origin: &str,
    resolve: &dyn Fn(&str) -> Option<u32>,
    unresolved: &mut Vec<String>,
    aura_checks: &mut Vec<SpellConst>,
) {
    for line in source.lines() {
        for verb in [
            "self_missing(",
            "self_has(",
            "target_missing(",
            "target_has(",
            "target_aura_stacks_below(",
        ] {
            let mut rest = line;
            while let Some(at) = rest.find(verb) {
                rest = &rest[at + verb.len()..];
                let arg = rest
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .next()
                    .unwrap_or("");
                if arg.is_empty() {
                    continue;
                }
                match resolve(arg) {
                    Some(id) => aura_checks.push(SpellConst {
                        origin: origin.to_owned(),
                        ident: format!("{verb}{arg})"),
                        id,
                        vanilla: true,
                        strict: false,
                    }),
                    None => unresolved.push(format!(
                        "{origin} :: Bt::{verb}{arg}) names an unresolvable constant"
                    )),
                }
            }
        }
    }
}

/// The `const NAME: SpellId = SpellId(<id>);` declarations and `&[SpellId]` rank tables in one
/// class file. Table entries may be literals or constants, so both forms are read.
fn parse_class_file_constants(
    source: &str,
    origin: &str,
    resolve: &dyn Fn(&str) -> Option<u32>,
    unresolved: &mut Vec<String>,
    out: &mut Vec<SpellConst>,
) {
    let mut table: Option<String> = None;
    for line in source.lines() {
        let trimmed = line.trim();
        let decl = trimmed
            .strip_prefix("pub const ")
            .or_else(|| trimmed.strip_prefix("const "));
        if let Some(rest) = decl {
            if let Some((ident, tail)) = rest.split_once(": SpellId = SpellId(")
                && let Some((digits, _)) = tail.split_once(");")
                && let Ok(id) = digits.parse::<u32>()
            {
                out.push(SpellConst {
                    origin: origin.to_owned(),
                    ident: ident.to_owned(),
                    id,
                    vanilla: true,
                    strict: true,
                });
                continue;
            }
            if let Some((ident, _)) = rest.split_once(": &[SpellId]") {
                table = Some(ident.to_owned());
            }
        }
        let Some(name) = table.clone() else {
            continue;
        };
        // Strip a trailing `// …` so a comment's words are never read as entries.
        let code = trimmed.split("//").next().unwrap_or(trimmed);
        let mut rest = code;
        while let Some(at) = rest.find("SpellId(") {
            rest = &rest[at + "SpellId(".len()..];
            let end = rest.find(')').unwrap_or(0);
            if let Ok(id) = rest[..end].parse::<u32>() {
                out.push(SpellConst {
                    origin: origin.to_owned(),
                    ident: name.clone(),
                    id,
                    vanilla: true,
                    strict: false,
                });
            }
            rest = &rest[end..];
        }
        // Bare `UPPER_SNAKE` entries: a constant standing in for a literal id.
        for token in code
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|t| {
                !t.is_empty()
                    && t.chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                    && t.chars().any(|c| c.is_ascii_uppercase())
            })
        {
            if token == name || token == "SpellId" {
                continue;
            }
            match resolve(token) {
                Some(id) => out.push(SpellConst {
                    origin: origin.to_owned(),
                    ident: name.clone(),
                    id,
                    vanilla: true,
                    strict: false,
                }),
                None => unresolved.push(format!("{origin} :: {name} names `{token}`")),
            }
        }
        if trimmed.ends_with("];") {
            table = None;
        }
    }
}

/// What `vanilla.spell_template` says about one id.
#[derive(Debug, Clone)]
struct Template {
    name: String,
    rank: Option<i32>,
    effect1: i64,
}

/// Every spell id the bot AI can cast, gathered from the four places they are declared.
///
/// Each source carries a length floor. The parsers key off declaration syntax, so a refactor that
/// changes how a table is written would otherwise silently yield an empty set and let the guard
/// below pass vacuously — the failure mode a data-driven test has to rule out explicitly.
fn collect_spell_constants() -> anyhow::Result<Vec<SpellConst>> {
    let root = crate_root();
    let read = |rel: &str| -> anyhow::Result<String> {
        Ok(std::fs::read_to_string(Path::new(&root).join(rel))?)
    };

    let mut constants = parse_vanilla_constants(&read("src/data/spells/vanilla.rs")?);
    assert!(
        constants.len() > 150,
        "parsed only {} constants out of data/spells/vanilla.rs — the parser has drifted off the \
         source and this guard would pass vacuously",
        constants.len()
    );

    let mut unresolved = Vec::new();
    let mut aura_checks = Vec::new();
    let class_tree = parse_class_tree(
        &root.join("src/classes"),
        &constants,
        &mut unresolved,
        &mut aura_checks,
    )?;
    assert!(
        class_tree.len() > 30,
        "parsed only {} spec-local ids out of src/classes — parser drift",
        class_tree.len()
    );
    assert!(
        unresolved.is_empty(),
        "spec-local rank tables naming a constant this parser cannot resolve to an id — those \
         entries would go unchecked:\n  {}",
        unresolved.join("\n  ")
    );

    let rank_tables = parse_rank_tables(&read("src/engine/aura_helpers.rs")?);
    assert!(
        rank_tables.len() > 100,
        "parsed only {} rank-table ids out of engine/aura_helpers.rs — parser drift",
        rank_tables.len()
    );

    let chat = parse_chat_lookup(&read("src/data/spells.rs")?);
    assert!(
        chat.len() > 200,
        "parsed only {} chat-lookup ids out of data/spells.rs — parser drift",
        chat.len()
    );

    constants.extend(class_tree);
    constants.extend(rank_tables);
    constants.extend(chat);
    Ok(constants)
}

/// The four ways a constant can be wrong, each collected separately so a failure names its own
/// bug class rather than dumping one undifferentiated list.
#[derive(Default)]
struct Findings {
    absent: Vec<String>,
    learn_half: Vec<String>,
    misnamed: Vec<String>,
    form_locked: Vec<String>,
}

/// Classifies every parsed constant against what `vanilla.spell_template` says about its id.
fn classify(
    constants: &[SpellConst],
    templates: &HashMap<u32, Template>,
    aliases: &BTreeMap<&str, &str>,
) -> Findings {
    let mut found = Findings::default();
    for spell in constants {
        if !spell.vanilla {
            continue;
        }
        let Some(template) = templates.get(&spell.id) else {
            found.absent.push(format!(
                "{} :: {} = {}",
                spell.origin, spell.ident, spell.id
            ));
            continue;
        };
        if !spell.strict {
            continue;
        }
        if let Some((_, why)) = FORM_LOCKED_EFFECT_HALVES
            .iter()
            .find(|(id, _)| *id == spell.id)
        {
            found.form_locked.push(format!(
                "{} :: {} = {} ({why})",
                spell.origin, spell.ident, spell.id
            ));
            continue;
        }
        if template.effect1 == SPELL_EFFECT_LEARN_SPELL {
            found.learn_half.push(format!(
                "{} :: {} = {} is the trainer's teaching half of '{}'",
                spell.origin, spell.ident, spell.id, template.name
            ));
            continue;
        }
        let expected = aliases
            .get(spell.ident.as_str())
            .map_or_else(|| normalise(&spell.ident), |alias| normalise(alias));
        if normalise(&template.name) != expected {
            found.misnamed.push(format!(
                "{} :: {} = {} is actually '{}'{}",
                spell.origin,
                spell.ident,
                spell.id,
                template.name,
                template
                    .rank
                    .map(|r| format!(" rank {r}"))
                    .unwrap_or_default(),
            ));
        }
    }
    found
}

/// Guards every spell id the bot AI can cast against the live 1.12.1 spell table.
///
/// Three claims, each one a bug class that shipped silently before this existed:
///
/// 1. **The id exists.** A Burning Crusade rank is simply absent from a classic
///    `spell_template`, and every cast of it fails `knows_spell` in silence.
/// 2. **The id is not a trainer's teaching half.** `effect1 = SPELL_EFFECT_LEARN_SPELL` marks the
///    row a trainer sells, whose `effecttriggerspell1` is the castable rank. Casting the teaching
///    half does nothing.
/// 3. **The id is the spell the constant is named for.** `MAUL = 10628` was Grace of Air Totem;
///    nothing but a name comparison catches that.
///
/// Claims 2 and 3 apply to the singular named constants — in `data/spells/vanilla.rs` and the
/// spec-local ones under `src/classes/`. The rank tables in `aura_helpers.rs` deliberately mix
/// related spells (Frost/Ice Armor, Demon Skin/Demon Armor, Power Word: Fortitude/Prayer of
/// Fortitude) so that any of them counts as "buff already up", and the chat table is keyed by what
/// a player types, not by a Rust identifier; both carry the existence claim only.
///
/// Named to be collected by `just check-db`. Read-only: it runs `SELECT`s and nothing else.
#[tokio::test]
#[ignore = "requires a running Postgres with imported content (docker-compose)"]
async fn the_class_tree_spell_id_table_decodes_against_the_live_schema() -> anyhow::Result<()> {
    let constants = collect_spell_constants()?;

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(DATABASE_URL)
        .await?;

    let ids: Vec<i64> = constants
        .iter()
        .filter(|c| c.vanilla)
        .map(|c| i64::from(c.id))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let rows = sqlx::query(
        "SELECT id, spellname, rank1, effect1 FROM vanilla.spell_template WHERE id = ANY($1)",
    )
    .bind(&ids[..])
    .fetch_all(&pool)
    .await?;

    let mut templates: HashMap<u32, Template> = HashMap::new();
    for row in &rows {
        let id: i64 = row.try_get("id")?;
        let rank: Option<String> = row.try_get("rank1")?;
        templates.insert(
            u32::try_from(id).unwrap_or(0),
            Template {
                name: row.try_get("spellname")?,
                rank: rank
                    .as_deref()
                    .and_then(|r| r.strip_prefix("Rank "))
                    .and_then(|r| r.parse().ok()),
                effect1: row.try_get("effect1")?,
            },
        );
    }

    let aliases: BTreeMap<&str, &str> = NAME_ALIASES.iter().copied().collect();
    let found = classify(&constants, &templates, &aliases);

    assert!(
        found.absent.is_empty(),
        "spell ids the bot AI casts that are not in vanilla.spell_template (a TBC/WotLK id, or a \
         typo — every cast of these fails knows_spell in silence):\n  {}",
        found.absent.join("\n  ")
    );
    assert!(
        found.learn_half.is_empty(),
        "spell constants pointing at a trainer's SPELL_EFFECT_LEARN_SPELL row instead of the \
         castable rank it teaches:\n  {}",
        found.learn_half.join("\n  ")
    );
    assert!(
        found.misnamed.is_empty(),
        "spell constants naming a different spell than their id resolves to:\n  {}",
        found.misnamed.join("\n  ")
    );
    assert!(
        found.form_locked.is_empty(),
        "spell constants pointing at a form-locked effect half the bot can never cast:\n  {}",
        found.form_locked.join("\n  ")
    );

    Ok(())
}

// ── Rank-table completeness ──────────────────────────────────────────────────────────────────
//
// The guard above proves each id in a rank table is a real 1.12.1 spell. It says nothing about the
// table being *complete*, and an incomplete table is silently wrong in exactly the way this whole
// mechanism exists to prevent: `engine::bt::cast` down-ranks every cast through
// `highest_known_rank`, so a level-30 warlock casts Immolate rank 4 — and a presence check that
// only knows the level-60 rank never sees that aura and re-casts it every single GCD.

/// Rank tables that deliberately pool more than one spell chain, with the reason. Every other table
/// must name exactly one chain: a stray id from an unrelated spell is the "wrong rank" bug class.
const CROSS_CHAIN_RANK_TABLES: &[(&str, &str)] = &[
    (
        "DEMON_ARMOR_RANKS",
        "Demon Skin is the level 10-20 occupant of the same self-buff slot",
    ),
    (
        "MAGE_ARMOR_RANKS",
        "Frost Armor, Ice Armor and Mage Armor share the one mage armor slot",
    ),
    (
        "ARCANE_INTELLECT_RANKS",
        "Arcane Brilliance is the group version of the same buff",
    ),
    (
        "FAERIE_FIRE_RANKS",
        "Faerie Fire (Feral) is a separate chain applying the same debuff",
    ),
    (
        "PW_FORTITUDE_RANKS",
        "Prayer of Fortitude is the group version of the same buff",
    ),
    (
        "SEAL_RANKS",
        "seals are mutually exclusive — any one of the three chains means a seal is up",
    ),
    (
        "BLESSING_RANKS",
        "blessings are mutually exclusive — any one means the paladin is blessed",
    ),
];

/// A rank chain: every spell id that shares a `first` rank, plus a display name for the root.
#[derive(Debug, Default)]
struct Chains {
    /// spell id -> the chain's first (lowest) rank. A spell in no chain maps to itself.
    root: HashMap<u32, u32>,
    /// chain root -> every member, the root included.
    members: HashMap<u32, HashSet<u32>>,
}

impl Chains {
    fn root_of(&self, spell: u32) -> u32 {
        self.root.get(&spell).copied().unwrap_or(spell)
    }

    /// Members of `spell`'s chain, or just `spell` when it is in no chain.
    fn chain_of(&self, spell: u32) -> HashSet<u32> {
        let root = self.root_of(spell);
        self.members
            .get(&root)
            .cloned()
            .unwrap_or_else(|| HashSet::from([spell]))
    }
}

/// Builds the server's rank-chain map the way the server builds it: the `spell_chain` table first,
/// then `SkillLineAbility.SupercededBySpell` folded in for every spell the table did not already
/// carry. Combat abilities (Rupture, Slice and Dice, Stealth, …) have no `spell_chain` row at all —
/// their ranks exist only in the DBC — so neither source alone is ground truth.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (the ability pass,
/// then the `spell_chain` query overlaying it), mirrored in
/// `world_core::spells::SpellStore::augment_chains`.
fn build_chains(table_rows: &[(u32, u32)], dbc_links: &[(u32, u32)]) -> Chains {
    // The table is authoritative: `spell_id -> first_spell` straight off the row.
    let mut root: HashMap<u32, u32> = table_rows.iter().copied().collect();

    // Fold in the DBC forward links for spells the table did not claim. `prev`'s own root may
    // itself still be pending, so resolve iteratively until nothing more settles rather than
    // recursing (the reference's `LoadSpellChains_AbilityHelper` recursion with a depth fuse).
    let mut pending: HashMap<u32, u32> = dbc_links
        .iter()
        .copied()
        .filter(|(prev, spell)| *prev != 0 && *spell != 0 && !root.contains_key(spell))
        .map(|(prev, spell)| (spell, prev))
        .collect();
    loop {
        let settled: Vec<(u32, u32)> = pending
            .iter()
            .filter(|(_, prev)| !pending.contains_key(prev))
            .map(|(&spell, &prev)| (spell, root.get(&prev).copied().unwrap_or(prev)))
            .collect();
        if settled.is_empty() {
            break;
        }
        for (spell, chain_root) in settled {
            pending.remove(&spell);
            root.insert(spell, chain_root);
        }
    }

    let mut members: HashMap<u32, HashSet<u32>> = HashMap::new();
    for (&spell, &chain_root) in &root {
        members.entry(chain_root).or_default().insert(spell);
        // The root is a member of its own chain even when it carries no row of its own.
        members.entry(chain_root).or_default().insert(chain_root);
    }
    Chains { root, members }
}

/// Every `&[SpellId]` rank table the *aura-presence* checks read: the shared ones in
/// `engine/aura_helpers.rs` and the spec-local ones under `src/classes/`, grouped by table name.
fn collect_aura_rank_tables(
    aura_checks: &mut Vec<SpellConst>,
) -> anyhow::Result<BTreeMap<String, Vec<u32>>> {
    let root = crate_root();
    let shared = parse_rank_tables(&std::fs::read_to_string(
        root.join("src/engine/aura_helpers.rs"),
    )?);
    let vanilla = parse_vanilla_constants(&std::fs::read_to_string(
        root.join("src/data/spells/vanilla.rs"),
    )?);
    let mut unresolved = Vec::new();
    let class_local = parse_class_tree(
        &root.join("src/classes"),
        &vanilla,
        &mut unresolved,
        aura_checks,
    )?;
    assert!(
        unresolved.is_empty(),
        "spec-local rank tables naming a constant this parser cannot resolve to an id — those \
         entries would go unchecked:\n  {}",
        unresolved.join("\n  ")
    );

    let mut tables: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for spell in shared
        .into_iter()
        .chain(class_local.into_iter().filter(|c| !c.strict))
    {
        if !spell.ident.ends_with("_RANKS") {
            continue;
        }
        // Keyed by origin as well as name: `SEAL_RANKS` is declared separately in the paladin
        // protection and retribution trees, and merging them would hide a gap in either.
        let ids = tables
            .entry(format!("{} :: {}", spell.origin, spell.ident))
            .or_default();
        if !ids.contains(&spell.id) {
            ids.push(spell.id);
        }
    }
    Ok(tables)
}

/// Loads the two rank-chain sources and merges them: `vanilla.spell_chain`, then
/// `SkillLineAbility.SupercededBySpell` for the combat abilities the table does not carry. Each
/// source carries a size floor, because an empty one would make every completeness check below
/// pass without testing anything.
async fn load_live_chains(pool: &sqlx::PgPool) -> anyhow::Result<Chains> {
    let rows = sqlx::query("SELECT spell_id, first_spell FROM vanilla.spell_chain")
        .fetch_all(pool)
        .await?;
    let mut table_rows = Vec::with_capacity(rows.len());
    for row in &rows {
        let spell: i32 = row.try_get("spell_id")?;
        let first: i32 = row.try_get("first_spell")?;
        table_rows.push((spell.unsigned_abs(), first.unsigned_abs()));
    }
    assert!(
        table_rows.len() > 500,
        "vanilla.spell_chain returned only {} rows — the content import is incomplete and this \
         guard would pass vacuously",
        table_rows.len()
    );

    // `/data` is gitignored, so a git worktree has no client tables of its own; `MANGOS_DATA_DIR`
    // is the same override the character crate uses to point at the canonical checkout's copy.
    let data_dir = std::env::var("MANGOS_DATA_DIR")
        .map_or_else(|_| crate_root().join("../../data"), PathBuf::from);
    let dbc_dir = data_dir.join("dbc");
    let dbc = dbc::Dbc::load(&dbc_dir).map_err(|err| {
        anyhow::anyhow!(
            "loading {}: {err} — set MANGOS_DATA_DIR to the directory holding `dbc/` if this \
             checkout has none",
            dbc_dir.display()
        )
    })?;
    let dbc_links: Vec<(u32, u32)> = dbc.ability_rank_links().collect();
    assert!(
        dbc_links.len() > 500,
        "SkillLineAbility.dbc yielded only {} SupercededBySpell links — the combat-ability chains \
         would be invisible and this guard would pass vacuously",
        dbc_links.len()
    );

    Ok(build_chains(&table_rows, &dbc_links))
}

/// Checks each rank table for the two table-level claims, returning `(incomplete, multi_chain)`:
/// every rank of every chain it names is listed, and it names only one chain unless
/// `CROSS_CHAIN_RANK_TABLES` says otherwise.
fn audit_rank_tables(
    tables: &BTreeMap<String, Vec<u32>>,
    chains: &Chains,
    describe: &dyn Fn(u32) -> String,
    retired: &dyn Fn(u32) -> bool,
) -> (Vec<String>, Vec<String>) {
    let cross_chain: BTreeMap<&str, &str> = CROSS_CHAIN_RANK_TABLES.iter().copied().collect();
    let mut incomplete: Vec<String> = Vec::new();
    let mut multi_chain: Vec<String> = Vec::new();

    for (table, ids) in tables {
        let listed: HashSet<u32> = ids.iter().copied().collect();
        let roots: BTreeSet<u32> = ids.iter().map(|&id| chains.root_of(id)).collect();
        let name = table.rsplit(" :: ").next().unwrap_or(table);

        if roots.len() > 1 && !cross_chain.contains_key(name) {
            multi_chain.push(format!(
                "{table} spans {} chains: {}",
                roots.len(),
                roots
                    .iter()
                    .map(|&r| describe(r))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }

        for &root in &roots {
            let mut missing: Vec<u32> = chains
                .chain_of(root)
                .into_iter()
                .filter(|id| !listed.contains(id) && !retired(*id))
                .collect();
            if missing.is_empty() {
                continue;
            }
            missing.sort_unstable();
            incomplete.push(format!(
                "{table} omits {} rank(s) of the {} chain: {}",
                missing.len(),
                describe(root),
                missing
                    .into_iter()
                    .map(describe)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }

    (incomplete, multi_chain)
}

/// Guards every aura-presence rank table against the live rank chains.
///
/// `engine::bt::cast` resolves each rotation's fixed (usually max-rank) spell id down to the
/// highest rank the bot has actually trained. The matching presence check therefore has to accept
/// *any* rank: `Bt::target_missing(IMMOLATE)` on a level-30 warlock holding Immolate rank 4 reports
/// "missing" forever and the bot re-casts it every GCD, doing no damage and never reaching its
/// filler nuke. `Bt::target_missing_any_rank(IMMOLATE_RANKS)` fixes that only while the table is
/// complete — one absent rank reopens the same hole for exactly the levels that rank covers.
///
/// Three claims, all derived from the server's own chain data rather than from hardcoded rank
/// counts (`vanilla.spell_chain`, plus `SkillLineAbility.SupercededBySpell` for the combat
/// abilities the table does not carry):
///
/// 1. **Single-id checks are single-rank.** `Bt::target_missing(X)` is only legitimate when `X`
///    has exactly one rank. This is the original bug stated directly, so it cannot come back by
///    someone adding a new bare-id check next to the fixed ones.
/// 2. **Complete.** For every chain a table names, the table lists all of that chain's ranks.
/// 3. **One chain.** A table names exactly one chain, unless it is on `CROSS_CHAIN_RANK_TABLES`
///    with a reason — that is what catches an id pasted in from an unrelated spell.
///
/// Named to be collected by `just check-db`. Read-only: it runs `SELECT`s and nothing else.
#[tokio::test]
#[ignore = "requires a running Postgres with imported content (docker-compose) and data/dbc"]
async fn the_aura_rank_tables_decodes_against_the_live_schema() -> anyhow::Result<()> {
    let mut aura_checks = Vec::new();
    let tables = collect_aura_rank_tables(&mut aura_checks)?;
    // A floor only, not a fixture: the point is that the scanner still sees the class trees at
    // all. The *shape* it reads is pinned offline by `the_aura_check_scanner_reads_the_call_forms`,
    // which is what stops this claim going vacuous if the call syntax changes. The remaining
    // single-id checks are the genuinely single-rank ones (the two druid forms, Righteous Fury,
    // Nature's Swiftness, Weakened Soul, Fire Vulnerability, Shadowform x2, Vampiric Embrace).
    assert!(
        aura_checks.len() >= 5,
        "collected only {} single-id aura checks out of src/classes — the scanner has drifted off \
         the source and the single-rank claim below would pass vacuously",
        aura_checks.len()
    );
    assert!(
        tables.len() > 25,
        "collected only {} rank tables — the parsers have drifted off the source and this guard \
         would pass vacuously",
        tables.len()
    );

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(DATABASE_URL)
        .await?;
    let chains = load_live_chains(&pool).await?;

    // Every id the tables mention, so one query can name the spells in any failure message.
    let ids: Vec<i64> = tables
        .values()
        .flatten()
        .copied()
        .chain(aura_checks.iter().map(|c| c.id))
        .flat_map(|id| chains.chain_of(id))
        .map(i64::from)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let name_rows =
        sqlx::query("SELECT id, spellname, rank1 FROM vanilla.spell_template WHERE id = ANY($1)")
            .bind(&ids[..])
            .fetch_all(&pool)
            .await?;
    let mut names: HashMap<u32, String> = HashMap::new();
    for row in &name_rows {
        let id: i64 = row.try_get("id")?;
        let name: String = row.try_get("spellname")?;
        let rank: Option<String> = row.try_get("rank1")?;
        names.insert(
            u32::try_from(id).unwrap_or(0),
            rank.map_or_else(|| name.clone(), |r| format!("{name} ({r})")),
        );
    }
    let describe = |id: u32| -> String {
        names
            .get(&id)
            .map_or_else(|| format!("{id}"), |n| format!("{id} '{n}'"))
    };

    // `zzOLD…` is Blizzard's own marker for a row kept in the client tables but removed from the
    // game — `zzOLDRetribution Aura` rank 6 is level 99 and no character can ever hold it. It sits
    // in the chain, so it must be excluded from the completeness claim rather than listed.
    let retired = |id: u32| -> bool {
        names
            .get(&id)
            .is_some_and(|n| n.to_ascii_lowercase().starts_with("zzold"))
    };

    let (incomplete, multi_chain) = audit_rank_tables(&tables, &chains, &describe, &retired);

    // A single-id check on a *ranked* spell is the original bug: `cast` down-ranks, the check does
    // not, so the bot never sees the aura it just applied. Only a genuinely single-rank spell
    // (Shadowform, Weakened Soul, Bear Form, …) may be checked by bare id.
    let mut ranked_single_id: Vec<String> = aura_checks
        .iter()
        .filter(|check| {
            chains
                .chain_of(check.id)
                .iter()
                .filter(|&&id| !retired(id))
                .count()
                > 1
        })
        .map(|check| {
            format!(
                "{} :: Bt::{} — {} has {} ranks; use the `_any_rank` form with a rank table",
                check.origin,
                check.ident,
                describe(check.id),
                chains.chain_of(check.id).len()
            )
        })
        .collect();
    ranked_single_id.sort();
    ranked_single_id.dedup();
    assert!(
        ranked_single_id.is_empty(),
        "single-id aura checks naming a spell that has more than one rank — `engine::bt::cast` \
         down-ranks, so the bot casts a rank this check can never see and re-casts it every \
         GCD:\n  {}",
        ranked_single_id.join("\n  ")
    );

    assert!(
        incomplete.is_empty(),
        "aura rank tables missing ranks the bot can actually be holding — every omitted rank is a \
         level band in which the bot re-casts the aura every GCD:\n  {}",
        incomplete.join("\n  ")
    );
    assert!(
        multi_chain.is_empty(),
        "aura rank tables pooling more than one spell chain without an entry in \
         CROSS_CHAIN_RANK_TABLES — an id from an unrelated spell is how a wrong rank gets in:\n  {}",
        multi_chain.join("\n  ")
    );

    Ok(())
}

mod parser_tests {
    use super::{build_chains, parse_chat_lookup, parse_rank_tables, parse_vanilla_constants};

    /// The single-id aura-check scanner decides whether the "this spell must be single-rank" claim
    /// sees anything at all, so its shape is pinned here rather than only behind `#[ignore]`. The
    /// two behaviours that matter: a bare-id check is read (with its constant resolved), and the
    /// `_any_rank` form — the fix for the down-ranked-aura bug — is *not* mistaken for one.
    #[test]
    fn the_aura_check_scanner_reads_the_call_forms() {
        let source = "\
        Seq!(Bt::self_missing(SHADOWFORM), CastOnSelf(SHADOWFORM)),\n\
        Seq!(Bt::target_missing_any_rank(IMMOLATE_RANKS), CastOnTarget(IMMOLATE)),\n\
        Seq!(Bt::target_aura_stacks_below(FIRE_VULNERABILITY, 5), CastOnTarget(SCORCH)),\n";
        let resolve = |ident: &str| -> Option<u32> {
            match ident {
                "SHADOWFORM" => Some(15473),
                "FIRE_VULNERABILITY" => Some(22959),
                _ => None,
            }
        };
        let mut unresolved = Vec::new();
        let mut checks = Vec::new();
        super::parse_single_id_aura_checks(
            source,
            "classes/shadow.rs",
            &resolve,
            &mut unresolved,
            &mut checks,
        );

        assert_eq!(
            checks.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![15473, 22959],
            "the bare-id checks are read and their constants resolved; the `_any_rank` call is not \
             one of them"
        );
        assert!(
            unresolved.is_empty(),
            "nothing in this source is unresolvable: {unresolved:?}"
        );
    }

    /// `build_chains` is the ground truth the completeness guard measures against, and it runs
    /// offline, so its two sources get an explicit test rather than only being exercised behind
    /// `#[ignore]`. The behaviours that matter:
    ///
    /// * a `spell_chain` row wins outright — that is upstream's precedence, the DB rows being
    ///   loaded over the ability pass;
    /// * a DBC link whose own previous rank is *also* only a DBC link still resolves to the right
    ///   root, which is the whole reason Rupture and Stealth (no `spell_chain` rows at all) can be
    ///   checked for completeness;
    /// * a spell in neither source is its own one-member chain, so an unranked buff is never
    ///   reported as "missing ranks".
    #[test]
    fn build_chains_merges_the_table_over_the_dbc_links() {
        // Table: Immolate ranks 1-3. DBC: a three-deep ability chain (900 -> 901 -> 902) listed
        // deepest-first so the resolver cannot rely on input order, plus a link the table already
        // owns (1094 under a bogus root) that must be ignored.
        let chains = build_chains(
            &[(348, 348), (707, 348), (1094, 348)],
            &[(901, 902), (900, 901), (5000, 1094)],
        );

        assert_eq!(chains.root_of(707), 348, "the table's own rows are kept");
        assert_eq!(
            chains.root_of(1094),
            348,
            "a DBC link must not re-root a spell the spell_chain table already claims"
        );
        assert_eq!(
            chains.root_of(902),
            900,
            "a DBC link resolves through a previous rank that is itself DBC-only"
        );

        let mut immolate: Vec<u32> = chains.chain_of(707).into_iter().collect();
        immolate.sort_unstable();
        assert_eq!(immolate, vec![348, 707, 1094]);

        let mut ability: Vec<u32> = chains.chain_of(902).into_iter().collect();
        ability.sort_unstable();
        assert_eq!(
            ability,
            vec![900, 901, 902],
            "the root is a member of its own chain even though it carries no row"
        );

        assert_eq!(
            chains.chain_of(20217),
            std::collections::HashSet::from([20217]),
            "a spell in neither source is a one-member chain, not a gap"
        );
    }

    /// The three parsers are the load-bearing half of the live guard: if any of them silently
    /// stops matching the source, the guard passes on an empty set. The length floors in the guard
    /// catch wholesale drift; these catch the shape.
    #[test]
    fn the_parsers_read_the_declaration_forms_the_sources_use() {
        let vanilla = parse_vanilla_constants(
            "pub mod druid {\n\
             \x20   pub const MAUL: SpellId = SpellId(9881); // rank 7 (Bear)\n\
             \x20   pub const MANGLE_CAT: SpellId = SpellId(33876); // (tbc)\n\
             }\n\
             #[cfg(feature = \"wotlk\")]\n\
             pub mod deathknight {\n\
             \x20   pub const ICY_TOUCH: SpellId = SpellId(49909); // rank 4\n\
             }\n",
        );
        assert_eq!(
            vanilla
                .iter()
                .map(|c| (c.ident.as_str(), c.id, c.vanilla))
                .collect::<Vec<_>>(),
            vec![("MAUL", 9881_u32, true), ("MANGLE_CAT", 33876, false)],
            "the deathknight module is skipped wholesale, and a `(tbc)` comment exempts a constant \
             from the existence claim without dropping it"
        );

        let tables = parse_rank_tables(
            "pub const RAKE_RANKS: &[SpellId] = &[SpellId(1822), SpellId(9904)];\n\
             pub const RIP_RANKS: &[SpellId] = &[\n\
             \x20   SpellId(1079),\n\
             \x20   SpellId(9896),\n\
             ];\n",
        );
        assert_eq!(
            tables.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![1822, 9904, 1079, 9896],
            "both the one-line and the multi-line table forms are read"
        );

        let chat = parse_chat_lookup(
            "        \"maul\" => 9881,\n\
             \x20       \"multi shot\" | \"multishot\" => 25294,\n\
             \x20       _ => return None,\n",
        );
        assert_eq!(
            chat.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![9881, 25294],
            "the catch-all arm is not a spell, and an aliased arm is read exactly once"
        );
    }
}
