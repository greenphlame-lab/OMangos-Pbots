# Contributing

Thanks for working on this codebase. Most of our style is enforced automatically
so you don't have to think about it — see [Automated checks](#automated-checks).
This document exists for the conventions a linter *can't* enforce: the judgment
calls around error handling, logging, API shape, and review etiquette. Treat
these as the defaults. Deviating is fine when you have a reason — say so in the
PR or a comment.

## Development environment

New here? `README.md` has the from-zero setup and a "Start here (contributing
code)" section; `AGENTS.md` is the project contract. The code's navigation map
is rustdoc — run `just doc` and read `world-core`'s crate doc.

The toolchain is pinned in `rust-toolchain.toml`, so `rustup` will install the
correct `rustc`, `clippy`, and `rustfmt` automatically. Do not rely on a
globally installed toolchain — `fmt` and `clippy` change behavior between
releases, and an unpinned toolchain produces results that differ from everyone
else's.

**There is no CI.** The local check suite is the only gate, so run it before
every change is reviewable:

```sh
just setup-tools    # once: sqlx-cli, taplo, nextest, ast-grep, typos, cargo-deny
just check          # the gate — all offline, no database needed
```

`just check` runs `cargo fmt --check`, `taplo fmt --check`, `cargo clippy
--workspace --all-targets -- -D warnings`, a second clippy pass over
`world-core --no-default-features`, `cargo check`, `cargo nextest run`, the
doctests, `ast-grep scan`, `typos`, the `docgen`/`plugingen` `--check` passes
that prove the generated docs still match the code they derive from, and
`cargo deny check`.
There is no pre-commit hook — running `just check` yourself is the workflow.

## Automated checks

These are non-negotiable and mostly auto-fixable, so there's little to discuss:

- **Formatting** — `cargo fmt`. Settings live in `rustfmt.toml`. Configure your
  editor to format on save and you'll never think about it.
- **Lints** — `cargo clippy` with `-D warnings`. Levels are centralized in
  `[workspace.lints]` in the root `Cargo.toml`; configurable lints live in
  `clippy.toml`. Run `cargo clippy --fix` for the auto-fixable ones.
  `clippy.toml` additionally disallows `.unwrap()` (use `.expect("invariant")`
  or `?`) and `println!`/`eprintln!` (use `tracing`) — everywhere, tests
  included.
- **Naming guards** — `clippy::disallowed_names` flags single-character bindings
  like `e`. Structural rules (e.g. enforced `tracing` field shapes) run via
  `ast-grep`.

If you think a lint is wrong for our codebase, change the config in a dedicated
commit rather than sprinkling `#[allow(...)]`. A local `#[allow]` is acceptable only
with a comment explaining the specific reason.

---

The rest of this document covers conventions that are *not* lint-enforced.

## Naming

- **Name error bindings `err`, not `e`.** Applies everywhere: `match` arms,
  `map_err(|err| ...)` closures, and `Err(err)` patterns. Single letters are
  fine for genuinely generic loop/coordinate indices (`i`, `j`, `x`, `y`, `n`),
  which are allow-listed in `clippy.toml`. The point is greppability and
  consistency, not ceremony.
- **Spell things out.** Avoid cryptic abbreviations. Well-established ones are
  fine — `ctx`, `cfg`, `db`, `req`/`resp`, `idx`, `buf` — but invent no new ones.
- **Booleans read as questions:** `is_ready`, `has_capacity`, `should_retry`,
  `can_send`.
- **Conversions follow the Rust API Guidelines:** `as_` for cheap borrowed
  conversions (`as_str`), `to_` for expensive ones (`to_string`), `into_` for
  consuming ones (`into_bytes`).
- **No `get_` prefix on getters:** `fn name(&self) -> &str`, not `get_name`.
  (`get`/`get_mut` for fallible index-style access is the exception.)
- **Put units in the name** when otherwise ambiguous: `timeout_ms`,
  `size_bytes`, `retry_after`.

## Error handling

- **Libraries use typed errors** (`thiserror`); **binaries and services may use
  `anyhow`** at the top layer. Don't leak `anyhow::Error` out of a
  library's public API — callers can't match on it.
- **Add context when crossing an abstraction boundary.** A raw
  `io::Error` saying "file not found" is useless three layers up; attach what you
  were doing:

  ```rust
  let config = fs::read_to_string(&path)
      .with_context(|| format!("reading config from {}", path.display()))?;
  ```

- **Propagate with `?`** rather than `match`-and-rewrap when you have nothing to
  add. Only destructure when you're actually handling the error or enriching it.
- **Error messages are lowercase, no trailing period, and describe what failed**
  — `"failed to bind socket"`, not `"Failed to bind socket."`. This matches std
  and reads correctly when wrapped in a chain.
- **Never swallow errors silently.** If you genuinely mean to ignore one, make it
  loud: `let _ = ...;` with a comment, or log at `debug`/`warn`. An empty
  `Err(_) => {}` arm is almost always a bug.
- **Avoid `unwrap()`/`expect()` outside tests.** If a value is truly infallible,
  use `expect("...")` with a message that states the *invariant* that makes it
  safe, not a restatement of the call.

## Logging and tracing

- **Use structured fields, never string interpolation.** This is what makes logs
  queryable.

  ```rust
  // good
  tracing::error!(?err, user_id = %user.id, "failed to place call");

  // bad
  tracing::error!("failed to place call for {}: {}", user.id, err);
  ```

  `?` records the `Debug` representation, `%` records `Display`. The error field
  is named `err` (`?err`); don't invent `e`, `error`, or `cause`. For errors with
  a source chain, prefer recording the chain explicitly over a flat `?err` if the
  context would otherwise be lost.

- **Log an error once.** Log it at the layer that *handles* it, not at every `?`
  hop on the way up. Propagating *and* logging the same error produces duplicate
  noisy entries that are hard to correlate. The rule: propagate **or** log, not
  both.

- **Use spans for operation context** (request id, tenant, call id) and don't
  repeat fields the surrounding span already carries.

- **Level guidance:**
  - `error!` — something failed and a human or alert should care.
  - `warn!` — recoverable or degraded; worth noticing in aggregate.
  - `info!` — significant lifecycle events (startup, shutdown, connection
    established). Sparse enough to read in production.
  - `debug!` — diagnostic detail for development and incident investigation.
  - `trace!` — very high volume; off in production.

- **Never log secrets, tokens, credentials, PII, or full request/response
  bodies.** When in doubt, log an identifier, not the payload.

## Types and API design

- **Make illegal states unrepresentable.** Prefer an enum to a pile of booleans
  and "this field is only valid when that one is set" comments.
- **Use newtypes over primitive obsession.** `UserId(u64)` and `Port(u16)`
  prevent whole classes of argument-swap bugs that `u64`/`u16` invite.
- **Accept borrowed, return owned.** Take `&str`, `&[T]`, or `impl AsRef<...>` in
  parameters; don't demand `String`/`Vec<T>` just to read them.
- **Mark growable public enums/structs `#[non_exhaustive]`** so adding a variant
  later isn't a breaking change.
- **Use a builder** when a constructor has more than a few arguments or several
  optional ones.
- **Keep the public surface minimal.** Default to `pub(crate)`; promote to `pub`
  deliberately. Consult the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/)
  for anything published.

## Async

- **Never block the runtime.** No `std::fs`, blocking `std::net`, blocking
  `sleep`, or heavy CPU work inside an `async fn`. Use the async equivalents, or
  push blocking/CPU work to `spawn_blocking`.
- **Don't hold a `std::sync` lock guard across an `.await`.** Either use
  `tokio::sync` primitives or restructure so the guard drops before the await.
- **Mind cancellation safety** in `select!` — assume any branch can be dropped at
  an await point, and don't leave shared state half-updated.
- **Prefer structured concurrency.** Track spawned work with `JoinSet` or a task
  handle rather than fire-and-forget `tokio::spawn`, so failures and shutdown are
  observable.

## `unsafe`

- **Denied by default.** The workspace sets `unsafe_code = "deny"`, and the stack is
  FFI-free — no `-sys` crate, no C boundary (the navigation stack is all-Rust, ADR
  0013, replacing the vendored C++ namigator). Don't reach for `unsafe`; find a safe
  formulation. A genuine need is a design discussion, not a quiet `#[allow]`.

- When it's genuinely unavoidable it becomes an explicit, `#[allow(unsafe_code)]`'d,
  audited exception — today the only first-party one is the scoped native-world
  handle in `crates/playerbot-host`. Keep any such block minimal, wrap it in a safe
  API, and give it a `// SAFETY:` comment explaining *why* the invariants hold,
  written for the reviewer. Other `unsafe` lives only in vendored / third-party deps.

  ```rust
  // SAFETY: `idx < self.len` is checked above, so the offset is in bounds.
  let value = unsafe { *self.ptr.add(idx) };
  ```

## Comments and documentation

- **`///` doc comments on all public items**, covering what it does plus any
  `# Panics`, `# Errors`, and important invariants.
- **Comments explain *why*, not *what*.** The code already says what it does; the
  comment captures the reasoning, the gotcha, or the link to the spec.
- **Keep doctests compiling.** Examples in `///` docs are tested — they're the
  most honest documentation we have, so don't let them rot.
- **`TODO`/`FIXME` carry an owner or an issue link.** An orphaned `// TODO` is
  noise that never gets done.
- **Delete commented-out code.** Git remembers it; the file shouldn't.

## Tests

- **Unit tests live next to the code** in `#[cfg(test)] mod tests`; integration
  tests live in `tests/`.
- **Name tests for the scenario and expectation**, e.g.
  `retries_after_transient_error`, not `test_retry`.
- **One behavior per test**, and add an assertion message when the check isn't
  self-evident.
- **Keep tests deterministic.** No `sleep`-based synchronization, no reliance on
  wall-clock time or the network unless the test is explicitly gated as an
  integration test.
- **Test the error paths**, not just the happy path. The error handling above
  only matters if it's exercised.
- **Arrange Act Assert** in tests

## Commits and pull requests

- **Small, focused PRs.** One logical change. Don't mix a refactor with a
  behavior change — they need different kinds of review.
- **Commit subjects are imperative and under ~72 chars** ("add retry backoff to
  call setup"); the body explains *why*, not what the diff already shows.
- **Each commit compiles and passes tests** so `git bisect` stays useful.
- **The PR description states motivation, what changed, and how it was tested**,
  and links the relevant issue.

## Code review

- **Review priority is correctness, then design, then style** — style is mostly
  automated, so spend your attention where the machine can't.
- **Explain the reasoning** behind a request, and distinguish blocking concerns
  from preferences. Prefix the latter with `nit:` so the author can judge them.
- **The author responds to or resolves every thread** before merging.
- **Review the code, not the person.** Assume good intent; phrase suggestions as
  suggestions.
