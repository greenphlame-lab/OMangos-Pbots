//! Derives human-facing reference docs from the code, so they cannot drift from it:
//! - [`gm_commands_markdown`] — every GM command, grouped by security tier, from the doc comments
//!   on `GmCommand` (and its sub-command enums) plus the `required_level` tier table.
//! - [`world_config_toml`] / [`realmd_config_toml`] — an example config per server, the runtime
//!   `Default` values commented with each field's doc comment.
//!
//! The source files are embedded with `include_str!` and parsed with `syn`, so the parsed text is
//! always the exact source that was compiled. `main` writes the strings to `docs/`; the crate's
//! `up_to_date` test asserts the committed files still match.

use std::collections::HashMap;
use std::fmt::Write as _;

use anyhow::{Context, Result};

/// The GM command module, embedded so the parse matches the compiled source.
const COMMANDS_SRC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/world-core/src/commands.rs"
));
/// The world-server config module.
const WORLD_CONFIG_SRC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../bin/vanilla-world/src/config.rs"
));
/// The realmd config module.
const REALMD_CONFIG_SRC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../bin/realmd/src/config.rs"
));
/// The shared Postgres config module (the `[database]` section of both servers).
const DB_CONFIG_SRC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/db/src/config.rs"
));
/// The shared Prometheus metrics config module (the `[metrics]` section of both servers).
const OBSERVABILITY_CONFIG_SRC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/observability/src/config.rs"
));
/// The `mangosd.conf` gameplay/server config module (`ServerConfig` and its section structs),
/// flattened into the world config.
const SERVER_CONFIG_SRC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/world-core/src/config.rs"
));
/// The grouped playerbot config module (`BotConfigToml` and its section structs), nested under the
/// world config's `[playerbots]` table.
const PLAYERBOT_CONFIG_SRC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/playerbot/src/config/toml.rs"
));

/// The `///` doc lines of an item, each trimmed (a blank `///` line yields an empty string, marking
/// a paragraph break).
fn doc_lines(attrs: &[syn::Attribute]) -> Vec<String> {
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("doc"))
        .filter_map(|attr| match &attr.meta {
            syn::Meta::NameValue(nv) => match &nv.value {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) => Some(s.value().trim().to_owned()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

// ---- GM commands ----------------------------------------------------------------------------

/// One documented command, ready to render.
struct Command {
    /// The `.cmd <usage>` syntax, taken from the first backtick span of the variant's doc.
    usage: String,
    /// The prose that follows the usage in the doc (may be empty).
    description: String,
    /// `(field name, field doc)` for each named argument.
    args: Vec<(String, String)>,
    /// Whether the command is reachable at more than one security tier (e.g. `.lookup`, whose tier
    /// depends on the lookup kind); rendered with a caveat.
    spans_tiers: bool,
}

/// Strips rustdoc intra-doc-link brackets (`` [`Foo`] `` → `` `Foo` ``) so doc text reads cleanly
/// as prose outside the API docs.
fn clean_doc(text: &str) -> String {
    text.replace("[`", "`").replace("`]", "`")
}

/// Splits a command's joined doc into `(usage, description)`. The doc convention is
/// `` `.cmd <usage>` — <optional prose> — upstream: `Handler`. ``; the source-provenance tail is
/// cut here and never rendered. `docs/gm-commands.md` is an operator's reference manual — the
/// provenance stays where it belongs, on the item in `commands.rs`.
fn parse_command_doc(doc: &str, fallback_usage: &str) -> (String, String) {
    let head = match doc.find("upstream:") {
        Some(idx) => doc[..idx]
            .trim_end()
            .trim_end_matches('—')
            .trim_end()
            .to_owned(),
        None => doc.trim().to_owned(),
    };
    // The usage is the first backtick-delimited span; anything after it is description (the doc
    // separates the two with an em dash, which is dropped from the prose).
    if let Some(open) = head.find('`')
        && let Some(close_rel) = head[open + 1..].find('`')
    {
        let close = open + 1 + close_rel;
        let usage = head[open + 1..close].trim().to_owned();
        let description = clean_doc(head[close + 1..].trim().trim_start_matches('—').trim());
        (usage, description)
    } else {
        (fallback_usage.to_owned(), clean_doc(&head))
    }
}

/// The named-field arguments of a variant, each as `(name, doc)`.
fn variant_args(variant: &syn::Variant) -> Vec<(String, String)> {
    match &variant.fields {
        syn::Fields::Named(named) => named
            .named
            .iter()
            .filter_map(|field| {
                let name = field.ident.as_ref()?.to_string();
                Some((name, clean_doc(&doc_lines(&field.attrs).join(" "))))
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// If a variant is a tuple wrapping another enum defined in the same file, returns that enum's name
/// (the sub-command family to expand, e.g. `Modify`). Struct and unit variants return `None`.
fn wrapped_enum(variant: &syn::Variant, enums: &HashMap<String, syn::ItemEnum>) -> Option<String> {
    let syn::Fields::Unnamed(fields) = &variant.fields else {
        return None;
    };
    let field = fields.unnamed.first()?;
    let syn::Type::Path(path) = &field.ty else {
        return None;
    };
    let ident = path.path.segments.last()?.ident.to_string();
    enums.contains_key(&ident).then_some(ident)
}

/// The variant ident named by a match pattern (`Self::Foo`, `Self::Foo(..)`, `Self::Foo { .. }`).
fn pattern_variants(pat: &syn::Pat, out: &mut Vec<String>) {
    let path = match pat {
        syn::Pat::Or(or) => {
            for case in &or.cases {
                pattern_variants(case, out);
            }
            return;
        }
        syn::Pat::Path(p) => &p.path,
        syn::Pat::TupleStruct(t) => &t.path,
        syn::Pat::Struct(s) => &s.path,
        _ => return,
    };
    if let Some(seg) = path.segments.last() {
        out.push(seg.ident.to_string());
    }
}

/// `security::TIER` → its numeric level.
fn tier_level(expr: &syn::Expr) -> Option<u8> {
    let path = match expr {
        syn::Expr::Path(p) => &p.path,
        syn::Expr::Block(block) => {
            return block.block.stmts.iter().find_map(|stmt| match stmt {
                syn::Stmt::Expr(inner, _) => tier_level(inner),
                _ => None,
            });
        }
        _ => return None,
    };
    match path.segments.last()?.ident.to_string().as_str() {
        "PLAYER" => Some(0),
        "MODERATOR" => Some(1),
        "GAMEMASTER" => Some(2),
        "ADMINISTRATOR" => Some(3),
        _ => None,
    }
}

/// Maps each `GmCommand` variant ident to the security tier(s) its `required_level` arm assigns.
fn tier_map(file: &syn::File) -> HashMap<String, Vec<u8>> {
    let mut map: HashMap<String, Vec<u8>> = HashMap::new();
    for item in &file.items {
        let syn::Item::Impl(imp) = item else { continue };
        let syn::Type::Path(self_ty) = imp.self_ty.as_ref() else {
            continue;
        };
        if self_ty.path.segments.last().map(|s| s.ident.to_string()) != Some("GmCommand".to_owned())
        {
            continue;
        }
        for impl_item in &imp.items {
            let syn::ImplItem::Fn(func) = impl_item else {
                continue;
            };
            if func.sig.ident != "required_level" {
                continue;
            }
            for stmt in &func.block.stmts {
                let syn::Stmt::Expr(syn::Expr::Match(m), _) = stmt else {
                    continue;
                };
                for arm in &m.arms {
                    let Some(level) = tier_level(&arm.body) else {
                        continue;
                    };
                    let mut variants = Vec::new();
                    pattern_variants(&arm.pat, &mut variants);
                    for variant in variants {
                        map.entry(variant).or_default().push(level);
                    }
                }
            }
        }
    }
    map
}

/// Renders the GM command reference: every command grouped under the security tier it requires.
///
/// # Errors
/// Returns an error if the embedded `commands.rs` cannot be parsed.
pub fn gm_commands_markdown() -> Result<String> {
    let file = syn::parse_file(COMMANDS_SRC).context("parsing commands.rs")?;
    let enums: HashMap<String, syn::ItemEnum> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Enum(item_enum) => Some((item_enum.ident.to_string(), item_enum.clone())),
            _ => None,
        })
        .collect();
    let gm = enums.get("GmCommand").context("GmCommand enum not found")?;
    let tiers = tier_map(&file);

    // tier (1..=3) -> commands
    let mut by_tier: HashMap<u8, Vec<Command>> = HashMap::new();
    for variant in &gm.variants {
        let ident = variant.ident.to_string();
        let levels = tiers.get(&ident).cloned().unwrap_or_default();
        let tier = levels.iter().copied().min().unwrap_or(3);
        let spans_tiers = levels
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            > 1;

        let make = |v: &syn::Variant| -> Command {
            let (usage, description) =
                parse_command_doc(&doc_lines(&v.attrs).join(" "), &v.ident.to_string());
            Command {
                usage,
                description,
                args: variant_args(v),
                spans_tiers,
            }
        };

        if let Some(inner) = wrapped_enum(variant, &enums).and_then(|name| enums.get(&name)) {
            // A command family (`.modify …`, `.npc …`): expand into each sub-command.
            for sub_variant in &inner.variants {
                by_tier.entry(tier).or_default().push(make(sub_variant));
            }
        } else {
            by_tier.entry(tier).or_default().push(make(variant));
        }
    }

    let mut out = String::new();
    out.push_str("# GM commands\n\n");
    out.push_str(
        "_Auto-generated from `crates/world-core/src/commands.rs` by `cargo run -p docgen`. \
         Do not edit by hand — change the doc comments on `GmCommand` instead._\n\n",
    );
    out.push_str(
        "GM commands are dot-prefixed chat messages (e.g. `.additem 2589 20`) a flagged account \
         issues in-world. Each command lists the security tier it requires \
         (`realm.account.security_level`), what it does, and its arguments. \
         Account and server administration are deliberately out of scope.\n\n",
    );

    for (tier, name) in [
        (0_u8, "Player"),
        (1, "Moderator"),
        (2, "Game Master"),
        (3, "Administrator"),
    ] {
        let Some(commands) = by_tier.get_mut(&tier) else {
            continue;
        };
        commands.sort_by(|a, b| a.usage.cmp(&b.usage));
        let _ = writeln!(out, "## {name} (`security_level` {tier})\n");
        for command in commands.iter() {
            let _ = writeln!(out, "### `.{}`\n", command.usage.trim_start_matches('.'));
            if !command.description.is_empty() {
                let _ = writeln!(out, "{}\n", command.description);
            }
            if command.spans_tiers {
                out.push_str(
                    "_Some forms of this command require a higher security tier (see arguments)._\n\n",
                );
            }
            let documented: Vec<&(String, String)> =
                command.args.iter().filter(|(_, d)| !d.is_empty()).collect();
            if !documented.is_empty() {
                out.push_str("**Arguments:**\n\n");
                for (arg, doc) in documented {
                    let _ = writeln!(out, "- `{arg}` — {doc}");
                }
                out.push('\n');
            }
        }
    }
    Ok(out)
}

// ---- Example configs ------------------------------------------------------------------------

/// One config-struct field: its TOML key, doc lines, declared type name, and whether `serde` flattens
/// it into the parent (so its sub-fields are hoisted to this level).
struct FieldDef {
    name: String,
    docs: Vec<String>,
    type_name: String,
    flatten: bool,
}

/// Whether a field carries `#[serde(flatten)]`.
fn is_flatten(field: &syn::Field) -> bool {
    field.attrs.iter().any(|attr| {
        attr.path().is_ident("serde")
            && attr
                .parse_args::<syn::Ident>()
                .is_ok_and(|ident| ident == "flatten")
    })
}

/// The last path segment of a field's type (`pub rate: Rates` → `"Rates"`, `pub bind: String` →
/// `"String"`); the renderer treats a type present in the registry as a sub-table and any other as a
/// scalar leaf.
fn type_name(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .map_or_else(|| "?".to_owned(), |seg| seg.ident.to_string()),
        _ => "?".to_owned(),
    }
}

/// Parses every struct in `src` into the registry: struct name → its fields in declaration order.
fn collect_structs(src: &str, registry: &mut HashMap<String, Vec<FieldDef>>) -> Result<()> {
    let file = syn::parse_file(src).context("parsing a config source")?;
    for item in &file.items {
        let syn::Item::Struct(item_struct) = item else {
            continue;
        };
        let syn::Fields::Named(named) = &item_struct.fields else {
            continue;
        };
        let fields = named
            .named
            .iter()
            .filter_map(|field| {
                let name = field.ident.as_ref()?.to_string();
                Some(FieldDef {
                    name,
                    docs: doc_lines(&field.attrs),
                    type_name: type_name(&field.ty),
                    flatten: is_flatten(field),
                })
            })
            .collect();
        registry.insert(item_struct.ident.to_string(), fields);
    }
    Ok(())
}

/// The registry of every config struct across all the config-module sources.
fn config_registry() -> Result<HashMap<String, Vec<FieldDef>>> {
    let mut registry = HashMap::new();
    for src in [
        WORLD_CONFIG_SRC,
        REALMD_CONFIG_SRC,
        DB_CONFIG_SRC,
        OBSERVABILITY_CONFIG_SRC,
        SERVER_CONFIG_SRC,
        PLAYERBOT_CONFIG_SRC,
    ] {
        collect_structs(src, &mut registry)?;
    }
    Ok(registry)
}

/// A struct's effective fields with any `#[serde(flatten)]` field replaced by the (recursively
/// resolved) fields of the struct it flattens — matching how serde hoists them to this TOML level.
fn effective_fields<'a>(
    struct_name: &str,
    registry: &'a HashMap<String, Vec<FieldDef>>,
) -> Vec<FieldRef<'a>> {
    let mut out = Vec::new();
    for field in registry.get(struct_name).into_iter().flatten() {
        if field.flatten {
            out.extend(effective_fields(&field.type_name, registry));
        } else {
            out.push(FieldRef {
                name: &field.name,
                docs: &field.docs,
                type_name: &field.type_name,
            });
        }
    }
    out
}

/// A borrowed view of a resolved field (so flatten hoisting doesn't clone).
struct FieldRef<'a> {
    name: &'a str,
    docs: &'a [String],
    type_name: &'a str,
}

/// `taplo`'s `column_width`, mirrored from `.taplo.toml`. Arrays whose single-line form exceeds this
/// are wrapped one-element-per-line, matching how `taplo fmt` would rewrite the generated file.
const COLUMN_WIDTH: usize = 120;

/// Renders `key = value\n` for a value, producing `taplo`-canonical output so the generated artifact
/// passes `taplo fmt --check` unchanged. Arrays are reordered (lexicographically, per `.taplo.toml`'s
/// `reorder_arrays`) and wrapped when the inline form would exceed [`COLUMN_WIDTH`]; everything else
/// defers to `toml`'s own escaping.
fn render_kv(key: &str, value: &toml::Value) -> String {
    if let toml::Value::Array(items) = value {
        return render_array(key, items);
    }
    let mut table = toml::Table::new();
    table.insert(key.to_owned(), value.clone());
    toml::to_string(&table).unwrap_or_else(|_| format!("{key} = ?\n"))
}

/// Renders an array `taplo`-style: elements reordered by their lexical form, inline when it fits in
/// [`COLUMN_WIDTH`], otherwise one element per line with a trailing comma and two-space indent.
fn render_array(key: &str, items: &[toml::Value]) -> String {
    let mut rendered: Vec<String> = items.iter().map(render_array_element).collect();
    rendered.sort();

    let inline = format!("{key} = [{}]\n", rendered.join(", "));
    // `len()` is byte length; the generated configs are ASCII, so this matches `taplo`'s column count.
    if rendered.is_empty() || inline.trim_end().len() <= COLUMN_WIDTH {
        return inline;
    }

    let mut out = format!("{key} = [\n");
    for element in &rendered {
        let _ = writeln!(out, "  {element},");
    }
    out.push_str("]\n");
    out
}

/// Renders a single array element using `toml`'s escaping (via a throwaway one-element array).
fn render_array_element(value: &toml::Value) -> String {
    let mut table = toml::Table::new();
    table.insert("x".to_owned(), toml::Value::Array(vec![value.clone()]));
    let line = toml::to_string(&table).unwrap_or_default();
    // `toml::to_string` yields `x = [element]\n`; lift the element back out.
    line.trim()
        .strip_prefix("x = [")
        .and_then(|s| s.strip_suffix(']'))
        .map_or("?", str::trim)
        .to_owned()
}

/// Renders a doc-comment block as `#` comment lines (a blank doc line becomes a bare `#`).
fn comment_block(docs: &[String], out: &mut String) {
    for line in docs {
        if line.is_empty() {
            out.push_str("#\n");
        } else {
            let _ = writeln!(out, "# {}", clean_doc(line));
        }
    }
}

/// Recursively renders `struct_name`'s table: its scalar fields first (TOML requires it), then each
/// sub-struct field as a `[prefix.field]` section, walking the value tree alongside the registry.
fn render_table(
    struct_name: &str,
    prefix: &str,
    values: &toml::Table,
    registry: &HashMap<String, Vec<FieldDef>>,
    out: &mut String,
) {
    let fields = effective_fields(struct_name, registry);
    // Scalars (a type not in the registry) come first so they precede any sub-table header.
    for field in fields
        .iter()
        .filter(|f| !registry.contains_key(f.type_name))
    {
        if let Some(value) = values.get(field.name) {
            comment_block(field.docs, out);
            out.push_str(&render_kv(field.name, value));
            out.push('\n');
        }
    }
    // Sub-tables.
    for field in fields.iter().filter(|f| registry.contains_key(f.type_name)) {
        let Some(toml::Value::Table(sub)) = values.get(field.name) else {
            continue;
        };
        let header = if prefix.is_empty() {
            field.name.to_owned()
        } else {
            format!("{prefix}.{}", field.name)
        };
        comment_block(field.docs, out);
        let _ = writeln!(out, "[{header}]");
        render_table(field.type_name, &header, sub, registry, out);
    }
}

/// Renders a full example config from a root struct's `Default` values + the source doc comments.
fn render_config(
    title: &str,
    env_prefix: &str,
    root_struct: &str,
    values: &toml::Table,
    registry: &HashMap<String, Vec<FieldDef>>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# {title} configuration — AUTO-GENERATED by `cargo run -p docgen`. Do not edit by hand."
    );
    let _ = writeln!(
        out,
        "# Sources layer lowest-first: these defaults < this file < `{env_prefix}_*` env vars \
         (nested keys joined by `__`)."
    );
    out.push('\n');
    render_table(root_struct, "", values, registry, &mut out);
    // Collapse the trailing blank line the per-entry spacing leaves, to a single newline (taplo).
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

/// The world-server example config (deployment settings + the flattened `mangosd.conf` surface).
///
/// # Errors
/// Returns an error if a config module cannot be parsed or the defaults cannot be serialized.
pub fn world_config_toml() -> Result<String> {
    let values = toml::Table::try_from(vanilla_world::config::WorldConfig::default())
        .context("serializing WorldConfig defaults")?;
    let registry = config_registry()?;
    Ok(render_config(
        "vanilla-world",
        "WORLD",
        "WorldConfig",
        &values,
        &registry,
    ))
}

/// The realmd example config.
///
/// # Errors
/// Returns an error if a config module cannot be parsed or the defaults cannot be serialized.
pub fn realmd_config_toml() -> Result<String> {
    let values = toml::Table::try_from(realmd::config::RealmdConfig::default())
        .context("serializing RealmdConfig defaults")?;
    let registry = config_registry()?;
    Ok(render_config(
        "realmd",
        "REALMD",
        "RealmdConfig",
        &values,
        &registry,
    ))
}

/// The generated artifacts, as `(repo-relative path, contents)`.
///
/// # Errors
/// Returns an error if any generator fails.
pub fn artifacts() -> Result<Vec<(&'static str, String)>> {
    Ok(vec![
        ("docs/gm-commands.md", gm_commands_markdown()?),
        ("docs/config/world.example.toml", world_config_toml()?),
        ("docs/config/realmd.example.toml", realmd_config_toml()?),
    ])
}
