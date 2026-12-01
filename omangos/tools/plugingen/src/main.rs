//! Writes the generated WASM plugin contract artifacts (the `wit/` package, and later the SDK
//! traits and reference docs) into the repo, or — with `--check` — verifies the committed
//! copies are still up to date. Mirrors `bin/docgen` for the plugin contract.

use std::io::Write as _;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;

/// Generate (or verify) the artifacts derived from the plugin IDL.
#[derive(Parser)]
struct Cli {
    /// Verify the committed files match the generated output instead of rewriting them.
    #[arg(long)]
    check: bool,
}

/// The workspace root, relative to this crate.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = repo_root();
    let mut stdout = std::io::stdout().lock();
    let mut stale = Vec::new();

    for (rel, contents) in plugin_idl::artifacts() {
        let path = root.join(rel);
        if cli.check {
            let current = std::fs::read_to_string(&path).unwrap_or_default();
            if current != contents {
                stale.push(rel);
            }
        } else {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("creating {}", parent.display()))?;
            }
            std::fs::write(&path, contents).with_context(|| format!("writing {rel}"))?;
            writeln!(stdout, "wrote {rel}").context("writing to stdout")?;
        }
    }

    if !stale.is_empty() {
        bail!(
            "generated plugin artifacts are stale ({}). Run `cargo run -p plugingen` to regenerate.",
            stale.join(", ")
        );
    }
    Ok(())
}
