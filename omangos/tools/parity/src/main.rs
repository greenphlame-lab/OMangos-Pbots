//! `parity` — the CMaNGOS parity campaign's ledger and burndown.
//!
//! Output goes to stdout through a locked handle rather than `println!`, matching `tools/docgen`:
//! the workspace bans the `println!` *macro* in favour of `tracing`, but this is a batch tool whose
//! output is the product, not a service emitting telemetry.

use std::io::Write;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use clap::{Parser, Subcommand};

use parity::ledger::{State, Tier};
use parity::{coverage, cpp, drift, render, report};

/// Track the parity campaign against the CMaNGOS classic oracle.
#[derive(Parser)]
#[command(about, version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Fold every report finding into the ledger, preserving existing triage.
    Seed,
    /// Print the ranked backlog.
    Burndown {
        /// Only this tier (`P0`..`P3`, or `-` for untriaged).
        #[arg(long)]
        tier: Option<String>,
        /// Only this subsystem.
        #[arg(long)]
        subsystem: Option<String>,
        /// How many rows to print; 0 means all.
        #[arg(long, default_value_t = 40)]
        top: usize,
        /// Rewrite the committed `BURNDOWN.md`.
        #[arg(long)]
        write: bool,
        /// Fail if the committed `BURNDOWN.md` is stale.
        #[arg(long)]
        check: bool,
    },
    /// Print one finding's full body from its report.
    Show {
        /// Finding id, e.g. `combat__Unit_DealDamage#F7`.
        id: String,
    },
    /// Record a triage verdict.
    Triage {
        /// Finding id.
        id: String,
        /// One of `open`, `fixed`, `blocked`, `ack`, `refuted`, `dup`.
        state: String,
        /// Why. Required for every state but `open`.
        #[arg(long)]
        evidence: Option<String>,
        /// Journey tier to assign at the same time.
        #[arg(long)]
        tier: Option<String>,
        /// Commit that resolved it.
        #[arg(long)]
        commit: Option<String>,
        /// Free-text note.
        #[arg(long)]
        note: Option<String>,
    },
    /// Fold a triager's TSV verdicts into the ledger.
    Apply {
        /// Path to a `id<TAB>verdict<TAB>evidence<TAB>note` file, no header.
        file: String,
    },
    /// Check the reports, the ledger and each other for disagreement.
    Drift {
        /// Treat warnings as failures too.
        #[arg(long)]
        strict: bool,
    },
    /// Audit the port against the oracle's three closed dispatch tables.
    Coverage {
        /// Only this table (`effects`, `auras`, `opcodes`).
        #[arg(long)]
        table: Option<String>,
        /// The CMaNGOS classic checkout. Defaults to `PARITY_CPP_ROOT`, then the known locations.
        #[arg(long)]
        cpp_root: Option<String>,
        /// Fail if a constant's value contradicts the oracle's enum.
        #[arg(long)]
        check: bool,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = parity::repo_root();
    let mut out = std::io::stdout().lock();

    match cli.command {
        Command::Seed => run_seed(&root, &mut out),
        Command::Burndown {
            tier,
            subsystem,
            top,
            write,
            check,
        } => run_burndown(
            &root,
            &mut out,
            tier.as_deref(),
            subsystem.as_deref(),
            top,
            write,
            check,
        ),
        Command::Show { id } => run_show(&root, &mut out, &id),
        Command::Triage {
            id,
            state,
            evidence,
            tier,
            commit,
            note,
        } => run_triage(
            &root,
            &mut out,
            &Verdict {
                id: &id,
                state: &state,
                evidence: evidence.as_deref(),
                tier: tier.as_deref(),
                commit: commit.as_deref(),
                note: note.as_deref(),
            },
        ),
        Command::Apply { file } => run_apply(&root, &mut out, Path::new(&file)),
        Command::Drift { strict } => run_drift(&root, &mut out, strict),
        Command::Coverage {
            table,
            cpp_root,
            check,
        } => run_coverage(
            &root,
            &mut out,
            table.as_deref(),
            cpp_root.as_deref(),
            check,
        ),
    }
}

/// Folds every report finding into the ledger, preserving existing triage.
fn run_seed(root: &Path, out: &mut impl Write) -> Result<()> {
    let reports = parity::load_reports(root)?;
    let mut led = parity::load_ledger(root)?;
    let findings: Vec<report::Finding> = reports
        .iter()
        .flat_map(|report| report.findings.iter().cloned())
        .collect();
    let before = led.rows.len();
    let added = led.merge(&findings);
    parity::save_ledger(root, &led)?;
    writeln!(
        out,
        "seeded from {} reports: {added} new row(s), {before} kept",
        reports.len()
    )
    .context("writing to stdout")?;
    writeln!(out, "{}", render::headline(&led)).context("writing to stdout")
}

/// Prints or renders the ranked backlog.
fn run_burndown(
    root: &Path,
    out: &mut impl Write,
    tier: Option<&str>,
    subsystem: Option<&str>,
    top: usize,
    write: bool,
    check: bool,
) -> Result<()> {
    let reports = parity::load_reports(root)?;
    let led = parity::load_ledger(root)?;

    if write || check {
        let today = jiff::Zoned::now().date().to_string();
        let rendered = render::burndown(&led, &today, reports.len());
        let path = root.join(render::BURNDOWN_PATH);
        if check {
            let current = std::fs::read_to_string(&path).unwrap_or_default();
            // Compare everything but the generation date, which moves on its own.
            if strip_generated(&current) != strip_generated(&rendered) {
                bail!(
                    "{} is stale; run `just parity-write`",
                    render::BURNDOWN_PATH
                );
            }
            return writeln!(out, "{} is current", render::BURNDOWN_PATH)
                .context("writing to stdout");
        }
        std::fs::write(&path, rendered).with_context(|| format!("writing {}", path.display()))?;
        return writeln!(out, "wrote {}", render::BURNDOWN_PATH).context("writing to stdout");
    }

    let wanted_tier = tier.map(parse_tier).transpose()?;
    let rows: Vec<_> = led
        .ranked_open()
        .into_iter()
        .filter(|row| wanted_tier.is_none_or(|want| row.tier == want))
        .filter(|row| subsystem.is_none_or(|want| row.subsystem == want))
        .collect();

    writeln!(out, "{}", render::headline(&led)).context("writing to stdout")?;
    let limit = if top == 0 { rows.len() } else { top };
    for row in rows.iter().take(limit) {
        writeln!(
            out,
            "{:<4} {:<9} {:<46} {}",
            row.tier.label(),
            row.severity.label(),
            row.id,
            row.title
        )
        .context("writing to stdout")?;
    }
    if rows.len() > limit {
        writeln!(out, "... and {} more", rows.len() - limit).context("writing to stdout")?;
    }
    Ok(())
}

/// Prints one finding's body straight out of its report.
fn run_show(root: &Path, out: &mut impl Write, id: &str) -> Result<()> {
    let reports = parity::load_reports(root)?;
    let (stem, local) = id
        .split_once('#')
        .with_context(|| format!("`{id}` is not a `report#Fn` id"))?;
    let report = reports
        .iter()
        .find(|report| report.stem == stem)
        .with_context(|| format!("no report `{stem}`"))?;
    let index = report
        .findings
        .iter()
        .position(|finding| finding.local_id == local)
        .with_context(|| format!("no finding `{local}` in `{stem}`"))?;
    let finding = report
        .findings
        .get(index)
        .context("the finding index is in range")?;
    let end = report
        .findings
        .get(index + 1)
        .map_or(usize::MAX, |next| next.line - 1);

    let path = root.join(parity::REPORTS_DIR).join(format!("{stem}.md"));
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    writeln!(
        out,
        "{}:{}  [{}]",
        path.display(),
        finding.line,
        finding.severity.label()
    )
    .context("writing to stdout")?;
    for (offset, line) in text.lines().enumerate() {
        let number = offset + 1;
        if number >= finding.line && number <= end {
            writeln!(out, "{line}").context("writing to stdout")?;
        }
    }
    Ok(())
}

/// One triage decision, as typed on the command line.
struct Verdict<'a> {
    /// Finding id.
    id: &'a str,
    /// The new state.
    state: &'a str,
    /// Why. Required for every state but `open`.
    evidence: Option<&'a str>,
    /// Journey tier to assign at the same time.
    tier: Option<&'a str>,
    /// Commit that resolved it.
    commit: Option<&'a str>,
    /// Free-text note.
    note: Option<&'a str>,
}

/// Records a triage verdict against one finding.
fn run_triage(root: &Path, out: &mut impl Write, verdict: &Verdict<'_>) -> Result<()> {
    let mut led = parity::load_ledger(root)?;
    let new_state = parse_state(verdict.state)?;
    let evidence = verdict.evidence.unwrap_or_default();
    if new_state.needs_evidence() && evidence.trim().is_empty() {
        bail!(
            "state {} requires --evidence; an unevidenced verdict is a claim, not a result",
            new_state.label()
        );
    }
    let row = led
        .rows
        .get_mut(verdict.id)
        .with_context(|| format!("`{}` is not in the ledger; run `parity seed`", verdict.id))?;
    row.state = new_state;
    if !evidence.trim().is_empty() {
        evidence.clone_into(&mut row.evidence);
    }
    if let Some(tier) = verdict.tier {
        row.tier = parse_tier(tier)?;
    }
    if let Some(commit) = verdict.commit {
        commit.clone_into(&mut row.commit);
    }
    if let Some(note) = verdict.note {
        note.clone_into(&mut row.note);
    }
    parity::save_ledger(root, &led)?;
    writeln!(out, "{} -> {}", verdict.id, new_state.label()).context("writing to stdout")
}

/// Folds a triage batch into the ledger.
///
/// Rejects the whole file rather than applying it partially: a half-applied batch leaves the ledger
/// in a state nobody can reason about, and re-running the triager is cheap by comparison.
fn run_apply(root: &Path, out: &mut impl Write, file: &Path) -> Result<()> {
    let text =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let mut led = parity::load_ledger(root)?;

    // Validate every row before mutating anything.
    let mut pending = Vec::new();
    for (offset, line) in text.lines().enumerate() {
        let number = offset + 1;
        if line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let (Some(id), Some(verdict)) = (fields.first(), fields.get(1)) else {
            bail!(
                "{}:{number}: expected at least `id<TAB>verdict`",
                file.display()
            );
        };
        let state = parse_state(verdict).with_context(|| format!("{}:{number}", file.display()))?;
        let evidence = fields.get(2).copied().unwrap_or("").trim();
        if state.needs_evidence() && evidence.is_empty() {
            bail!(
                "{}:{number}: {id} is {} with no evidence; an unevidenced verdict is a claim, not a result",
                file.display(),
                state.label()
            );
        }
        if !led.rows.contains_key(*id) {
            bail!("{}:{number}: `{id}` is not in the ledger", file.display());
        }
        pending.push((
            (*id).to_owned(),
            state,
            evidence.to_owned(),
            fields.get(3).copied().unwrap_or("").to_owned(),
        ));
    }

    let mut changed = 0_usize;
    for (id, state, evidence, note) in pending {
        let Some(row) = led.rows.get_mut(&id) else {
            continue;
        };
        if row.state != state || row.evidence != evidence {
            changed += 1;
        }
        row.state = state;
        if !evidence.is_empty() {
            row.evidence = evidence;
        }
        if !note.is_empty() {
            row.note = note;
        }
    }
    parity::save_ledger(root, &led)?;
    writeln!(out, "applied {}: {changed} row(s) changed", file.display())
        .context("writing to stdout")?;
    writeln!(out, "{}", render::headline(&led)).context("writing to stdout")
}

/// Reports every disagreement between the reports and the ledger.
fn run_drift(root: &Path, out: &mut impl Write, strict: bool) -> Result<()> {
    let reports = parity::load_reports(root)?;
    let led = parity::load_ledger(root)?;
    let outcome = drift::check(&reports, &led);
    for finding in &outcome.warnings {
        writeln!(out, "warning: {finding}").context("writing to stdout")?;
    }
    for finding in &outcome.errors {
        writeln!(out, "error: {finding}").context("writing to stdout")?;
    }
    writeln!(
        out,
        "{} error(s), {} warning(s) across {} reports and {} ledger rows",
        outcome.errors.len(),
        outcome.warnings.len(),
        reports.len(),
        led.rows.len()
    )
    .context("writing to stdout")?;
    if !outcome.errors.is_empty() || (strict && !outcome.warnings.is_empty()) {
        bail!("parity drift found inconsistencies");
    }
    Ok(())
}

/// Audits the port against the oracle's three closed dispatch tables.
///
/// The two halves of the output are not equally strong and the report says so on every run: the
/// constant check is a proof, the coverage numbers are a hint. Printing them together without that
/// caveat would let a reader take "126/129 auras mentioned" for a parity claim, which it is not.
fn run_coverage(
    root: &Path,
    out: &mut impl Write,
    table: Option<&str>,
    cpp_root: Option<&str>,
    check: bool,
) -> Result<()> {
    let only = table.map(parse_table_kind).transpose()?;
    let cpp_root = cpp::resolve_root(cpp_root, root)?;
    let report = coverage::run(root, &cpp_root, only)?;

    writeln!(out, "oracle: {}", report.cpp_root.display()).context("writing to stdout")?;
    writeln!(out).context("writing to stdout")?;
    write_constant_section(out, &report)?;
    for table in &report.tables {
        write_table_section(out, table)?;
    }

    let mismatches = report.mismatches().len();
    if check && mismatches > 0 {
        bail!(
            "{mismatches} constant(s) contradict the oracle; the name says one row and the lookup \
             reads another"
        );
    }
    Ok(())
}

/// Prints the constant check — the half of the report that is a proof rather than a hint.
fn write_constant_section(out: &mut impl Write, report: &coverage::Report) -> Result<()> {
    let mismatches = report.mismatches();
    let no_counterpart = report.constants.len() - report.verified();
    writeln!(out, "constants ({})", coverage::CONSTANTS_DIR).context("writing to stdout")?;
    writeln!(
        out,
        "  {} declared with a literal value, {} verified against the C++ enum, {} mismatched",
        report.constants.len(),
        report.verified(),
        mismatches.len()
    )
    .context("writing to stdout")?;
    writeln!(
        out,
        "  {no_counterpart} with no enum counterpart (the `AURA_STATE_*` / `AURA_INTERRUPT_*` \
         families are different enums)"
    )
    .context("writing to stdout")?;
    for mismatch in &mismatches {
        let coverage::ConstVerdict::Mismatch { cpp } = mismatch.verdict else {
            continue;
        };
        writeln!(
            out,
            "  MISMATCH {}:{}  the port declares {} = {}, but the oracle's {} is {cpp}",
            mismatch.decl.file,
            mismatch.decl.line,
            mismatch.decl.name,
            mismatch.decl.value,
            mismatch.cpp_name
        )
        .context("writing to stdout")?;
    }
    Ok(())
}

/// Prints one table's coverage, with its own caveat attached rather than buried in a preamble.
fn write_table_section(out: &mut impl Write, table: &coverage::TableCoverage) -> Result<()> {
    let mentioned = table.with_signal(coverage::RowSignal::Mentioned).len();
    let absent = table.with_signal(coverage::RowSignal::Absent);
    writeln!(out).context("writing to stdout")?;
    writeln!(
        out,
        "{} — {} rows, matching the declared `{}`",
        table.kind.label(),
        table.bound,
        table.kind.bound_name()
    )
    .context("writing to stdout")?;
    writeln!(
        out,
        "  {} rows the port owes ({} implemented elsewhere upstream), {} not applicable",
        table.rows.len(),
        table.elsewhere,
        table.not_applicable
    )
    .context("writing to stdout")?;
    writeln!(
        out,
        "  {} with a `{}` verdict; of the rest {mentioned} are mentioned in `{}/` and {} are not",
        table.declared,
        coverage::REGISTRY_PATH,
        coverage::MENTIONS_DIR,
        absent.len()
    )
    .context("writing to stdout")?;
    writeln!(
        out,
        "  a mention is NOT dispatch — it proves only that the name is written down somewhere"
    )
    .context("writing to stdout")?;
    for row in table.with_signal(coverage::RowSignal::DeclaredUnhandled) {
        writeln!(
            out,
            "  {:<15} {:>4} {:<44} {}",
            row.signal.label(),
            row.entry.id,
            row.entry.name,
            row.evidence
        )
        .context("writing to stdout")?;
    }
    for row in absent {
        writeln!(
            out,
            "  {:<15} {:>4} {:<44} [{}] {} {}",
            row.signal.label(),
            row.entry.id,
            row.entry.name,
            row.entry.coverage.label(),
            row.entry.handler,
            row.entry.comment
        )
        .context("writing to stdout")?;
    }
    Ok(())
}

/// Parses a `--table` argument.
fn parse_table_kind(raw: &str) -> Result<cpp::TableKind> {
    match raw.trim().to_lowercase().as_str() {
        "effects" | "effect" => Ok(cpp::TableKind::Effects),
        "auras" | "aura" => Ok(cpp::TableKind::Auras),
        "opcodes" | "opcode" => Ok(cpp::TableKind::Opcodes),
        other => bail!("unknown table `{other}`; expected effects, auras or opcodes"),
    }
}

/// Drops the generation-date line so `--check` compares content, not the clock.
fn strip_generated(text: &str) -> String {
    text.lines()
        .filter(|line| !line.starts_with("Generated "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parses a tier argument.
fn parse_tier(raw: &str) -> Result<Tier> {
    match raw.trim().to_uppercase().as_str() {
        "P0" => Ok(Tier::P0),
        "P1" => Ok(Tier::P1),
        "P2" => Ok(Tier::P2),
        "P3" => Ok(Tier::P3),
        "-" | "UNSET" => Ok(Tier::Unset),
        other => bail!("unknown tier `{other}`; expected P0..P3 or -"),
    }
}

/// Parses a state argument.
fn parse_state(raw: &str) -> Result<State> {
    match raw.trim().to_lowercase().as_str() {
        "open" => Ok(State::Open),
        "fixed" => Ok(State::Fixed),
        "blocked" => Ok(State::Blocked),
        "ack" => Ok(State::Ack),
        "refuted" => Ok(State::Refuted),
        "dup" => Ok(State::Dup),
        other => bail!("unknown state `{other}`; expected open/fixed/blocked/ack/refuted/dup"),
    }
}
