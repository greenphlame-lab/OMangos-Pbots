//! Emits a WIT package from a [`Contract`].
//!
//! This is the first of the contract's generated artifacts. The output is a single `.wit` file
//! that `wasmtime::component::bindgen!` (host) and `wit-bindgen` (guest SDK) both consume, so
//! the WIT is the one place the host and every guest language agree on the ABI — and nobody
//! edits it by hand.

use core::fmt::Write as _;
use std::borrow::Cow;

use crate::model::{Contract, Func, IdlType, Interface, Resource};

/// The WIT keywords (wit-parser 0.252 lexer). An identifier that collides with one of these must
/// be `%`-escaped to be used as a name; `wit-bindgen` strips the `%` when generating bindings, so
/// the author-facing name is unchanged (e.g. `position.map` stays `map` in every guest language).
const WIT_KEYWORDS: &[&str] = &[
    "use",
    "type",
    "func",
    "u8",
    "u16",
    "u32",
    "u64",
    "s8",
    "s16",
    "s32",
    "s64",
    "f32",
    "f64",
    "char",
    "resource",
    "own",
    "borrow",
    "record",
    "flags",
    "variant",
    "enum",
    "bool",
    "string",
    "option",
    "result",
    "future",
    "stream",
    "error-context",
    "list",
    "map",
    "_",
    "as",
    "from",
    "static",
    "interface",
    "tuple",
    "world",
    "import",
    "export",
    "package",
    "constructor",
    "include",
    "with",
    "async",
];

/// `%`-escapes `name` iff it is a WIT keyword. Borrows in the common (non-keyword) case.
fn esc(name: &str) -> Cow<'_, str> {
    if WIT_KEYWORDS.contains(&name) {
        Cow::Owned(format!("%{name}"))
    } else {
        Cow::Borrowed(name)
    }
}

/// Renders an [`IdlType`] in its WIT spelling. Shared with the docs emitter, which shows
/// authors the same type spellings the contract uses.
pub(crate) fn render_type(ty: &IdlType) -> String {
    match ty {
        IdlType::Bool => "bool".into(),
        IdlType::U8 => "u8".into(),
        IdlType::U16 => "u16".into(),
        IdlType::U32 => "u32".into(),
        IdlType::U64 => "u64".into(),
        IdlType::S32 => "s32".into(),
        IdlType::S64 => "s64".into(),
        IdlType::F32 => "f32".into(),
        IdlType::F64 => "f64".into(),
        IdlType::String => "string".into(),
        IdlType::Option(inner) => format!("option<{}>", render_type(inner)),
        IdlType::List(inner) => format!("list<{}>", render_type(inner)),
        IdlType::Tuple(parts) => {
            let inner = parts.iter().map(render_type).collect::<Vec<_>>().join(", ");
            format!("tuple<{inner}>")
        }
        IdlType::Result { ok, err } => match (ok, err) {
            (None, None) => "result".into(),
            (Some(ok), None) => format!("result<{}>", render_type(ok)),
            (None, Some(err)) => format!("result<_, {}>", render_type(err)),
            (Some(ok), Some(err)) => format!("result<{}, {}>", render_type(ok), render_type(err)),
        },
        IdlType::Named(name) | IdlType::Owned(name) => (*name).into(),
        IdlType::Borrow(name) => format!("borrow<{name}>"),
    }
}

/// Renders a function signature body, `(params) -> ret` or `(params)`, without the trailing
/// name or semicolon — shared by free functions and resource methods.
fn render_signature(func: &Func) -> String {
    let params = func
        .params
        .iter()
        .map(|p| format!("{}: {}", esc(p.name), render_type(&p.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    match &func.ret {
        Some(ret) => format!("func({params}) -> {}", render_type(ret)),
        None => format!("func({params})"),
    }
}

/// Writes a doc comment as `///` lines at the given indent. No-op when `doc` is `None`.
fn write_doc(out: &mut String, indent: &str, doc: Option<&str>) {
    if let Some(doc) = doc {
        for line in doc.lines() {
            // An empty paragraph line stays a bare `///` (no trailing space).
            if line.is_empty() {
                let _ = writeln!(out, "{indent}///");
            } else {
                let _ = writeln!(out, "{indent}/// {line}");
            }
        }
    }
}

/// Writes one resource block.
fn write_resource(out: &mut String, res: &Resource) {
    write_doc(out, "  ", res.doc);
    let _ = writeln!(out, "  resource {} {{", esc(res.name));
    for method in &res.methods {
        write_doc(out, "    ", method.doc);
        let _ = writeln!(
            out,
            "    {}: {};",
            esc(method.name),
            render_signature(method)
        );
    }
    let _ = writeln!(out, "  }}");
}

/// Writes one interface block.
fn write_interface(out: &mut String, iface: &Interface) {
    write_doc(out, "", iface.doc);
    let _ = writeln!(out, "interface {} {{", esc(iface.name));

    for u in &iface.uses {
        let items = u
            .items
            .iter()
            .map(|i| esc(i))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "  use {}.{{{items}}};", esc(u.interface));
    }
    if !iface.uses.is_empty() {
        out.push('\n');
    }

    for rec in &iface.records {
        write_doc(out, "  ", rec.doc);
        let fields = rec
            .fields
            .iter()
            .map(|f| format!("{}: {}", esc(f.name), render_type(&f.ty)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "  record {} {{ {fields} }}", esc(rec.name));
    }

    for en in &iface.enums {
        write_doc(out, "  ", en.doc);
        let _ = writeln!(out, "  enum {} {{", esc(en.name));
        for case in &en.cases {
            let _ = writeln!(out, "    {},", esc(case));
        }
        let _ = writeln!(out, "  }}");
    }

    for var in &iface.variants {
        write_doc(out, "  ", var.doc);
        let _ = writeln!(out, "  variant {} {{", esc(var.name));
        for case in &var.cases {
            write_doc(out, "    ", case.doc);
            match &case.payload {
                Some(payload) => {
                    let _ = writeln!(out, "    {}({}),", esc(case.name), render_type(payload));
                }
                None => {
                    let _ = writeln!(out, "    {},", esc(case.name));
                }
            }
        }
        let _ = writeln!(out, "  }}");
    }

    for res in &iface.resources {
        write_resource(out, res);
    }

    for func in &iface.funcs {
        write_doc(out, "  ", func.doc);
        let _ = writeln!(out, "  {}: {};", esc(func.name), render_signature(func));
    }

    let _ = writeln!(out, "}}");
}

/// Renders the whole [`Contract`] to a WIT package source string.
#[must_use]
pub fn render(contract: &Contract) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "package {};", contract.package);
    out.push('\n');

    for iface in &contract.interfaces {
        write_interface(&mut out, iface);
        out.push('\n');
    }

    let _ = writeln!(out, "world {} {{", esc(contract.world.name));
    for import in &contract.world.imports {
        let _ = writeln!(out, "  import {};", esc(import));
    }
    for export in &contract.world.exports {
        let _ = writeln!(out, "  export {};", esc(export));
    }
    let _ = writeln!(out, "}}");

    out
}

#[cfg(test)]
mod tests {
    use crate::contract::v1;

    use super::*;

    #[test]
    fn renders_the_package_header() {
        // Arrange
        let contract = v1();

        // Act
        let wit = render(&contract);

        // Assert
        assert!(
            wit.starts_with("package mangos:scripting@0.1.0;\n"),
            "WIT must open with the package id, got:\n{wit}"
        );
    }

    #[test]
    fn renders_the_position_record() {
        // Arrange
        let contract = v1();

        // Act
        let wit = render(&contract);

        // Assert
        // `map` is a WIT keyword, so the field name is %-escaped; wit-bindgen restores it to
        // `map` in the bindings, so authors still write `pos.map`.
        assert!(
            wit.contains("record position { %map: u32, x: f32, y: f32, z: f32, o: f32 }"),
            "position record missing or malformed:\n{wit}"
        );
    }

    #[test]
    fn renders_player_read_and_write_methods() {
        // Arrange
        let contract = v1();

        // Act
        let wit = render(&contract);

        // Assert
        assert!(wit.contains("resource player {"), "player resource missing");
        assert!(
            wit.contains("get-level: func() -> u32;"),
            "get-level read method missing:\n{wit}"
        );
        assert!(
            wit.contains("set-level: func(level: u32);"),
            "set-level write method missing:\n{wit}"
        );
    }

    #[test]
    fn renders_the_registration_variant_with_payloads() {
        // Arrange
        let contract = v1();

        // Act
        let wit = render(&contract);

        // Assert
        assert!(
            wit.contains("variant registration {"),
            "registration variant missing"
        );
        assert!(
            wit.contains("command(string),"),
            "keyed command route missing from registration:\n{wit}"
        );
        assert!(
            wit.contains("any-command,"),
            "any-command catch-all missing from registration:\n{wit}"
        );
    }

    #[test]
    fn renders_borrow_handles_in_events() {
        // Arrange
        let contract = v1();

        // Act
        let wit = render(&contract);

        // Assert — events take the player by borrow so the handle dies with the call.
        assert!(
            wit.contains(
                "on-command: func(p: borrow<player>, verb: string, args: string) -> bool;"
            ),
            "name-keyed on-command export missing or malformed:\n{wit}"
        );
    }

    #[test]
    fn renders_the_world_imports_and_exports() {
        // Arrange
        let contract = v1();

        // Act
        let wit = render(&contract);

        // Assert
        assert!(wit.contains("world plugin {"), "plugin world missing");
        assert!(
            wit.contains("  import game-types;"),
            "game-types import missing"
        );
        assert!(wit.contains("  import host;"), "host import missing");
        assert!(wit.contains("  export events;"), "events export missing");
    }

    #[test]
    fn generated_wit_parses_and_resolves() {
        // Arrange
        let wit = render(&v1());

        // Act — feed the generated package to the real WIT parser/resolver (the one
        // wasmtime/wit-bindgen use). This catches any malformed type, dangling `use`, or bad
        // resource/world reference at test time, long before section C's `bindgen!`.
        let mut resolve = wit_parser::Resolve::new();
        let result = resolve.push_str("plugin.wit", &wit);

        // Assert
        result.expect("generated WIT must parse and resolve as a valid package");
    }

    #[test]
    fn result_spellings_cover_every_arm() {
        assert_eq!(
            render_type(&IdlType::Result {
                ok: None,
                err: None
            }),
            "result"
        );
        assert_eq!(
            render_type(&IdlType::Result {
                ok: Some(Box::new(IdlType::U32)),
                err: None
            }),
            "result<u32>"
        );
        assert_eq!(
            render_type(&IdlType::Result {
                ok: None,
                err: Some(Box::new(IdlType::Named("stale")))
            }),
            "result<_, stale>"
        );
        assert_eq!(
            render_type(&IdlType::Result {
                ok: Some(Box::new(IdlType::U32)),
                err: Some(Box::new(IdlType::Named("stale")))
            }),
            "result<u32, stale>"
        );
    }
}
