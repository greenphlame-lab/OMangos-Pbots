# Supply-chain advisories

`cargo deny check` gates the dependency tree (`deny.toml`). It is named in `AGENTS.md` as a gate, and
as of 2026-08-03 it is also wired into `just check`, so it runs with everything else.

It had **not** been wired in before that, and nothing else invoked it — the same failure mode the
generated-doc check had. Three findings were sitting in it unread.

## Open

None. `cargo deny check` is clean as of 2026-10-19.

## Resolved 2026-10-20

- **`rustls-webpki`** RUSTSEC-2026-0382 and **`webpki-roots`** RUSTSEC-2026-0381 (both published after the
  morning's clean run: the bundled roots and the path builder trusted the distrusted emSign intermediates).
  `cargo update -p rustls-webpki -p webpki-roots@1.0.7` (0.103.15 → 0.103.16, 1.0.7 → 1.0.10). Lockfile only.
  The spec must be version-qualified, because the tree also carries `webpki-roots` 0.26.x.
- **`wasmtime`** RUSTSEC-2026-0378/0379 (published after the 49.0.3 bump: Cranelift aarch64 `br_table`
  mis-target; a panic lowering a host-created component-model stream into a guest expecting a different
  payload type). Fixed by `cargo update -p wasmtime -p wasmtime-wasi` (49.0.3 → 49.0.4, the same major).
  Lockfile only. `cargo nextest run -p wasm-host --run-ignored all`: 24/24, real components and Postgres
  included.

## Resolved 2026-10-19

- **`rustls`** RUSTSEC-2026-0285/0346/0348/0349 (TLS secrets in `Debug`, Brotli certificate
  decompression allocating ~1 GiB before authentication, ServerHello downgrade) and **`h2`**
  RUSTSEC-2026-0258 (unbounded empty DATA frames): `cargo update -p rustls -p h2` (rustls 0.23.40 →
  0.23.46, h2 0.4.15 → 0.4.20). Lockfile only. Yanked `der` 0.8.0 and `chacha20` 0.10.0 moved to 0.8.2
  and 0.10.2 in the same pass.
- **`wasmtime`**: 20+ advisories (GC heap corruption, a native stack overflow in async-lifted
  callbacks, fuel-accounting escapes, host panics). Taken from **47.0.3** to **49.0.3** in the
  workspace dependency table. As in August, `crates/wasm-host` compiled unchanged, and that was not
  taken as proof. The component-loading tests run against real plugin builds:
  - Passing on 49: `loads_hello_and_routes_its_registrations`,
    `read_metadata_returns_the_components_identity`,
    `loads_ruleset_and_registers_every_hook_its_rules_need`.
  - Not yet run: `installs_the_hello_component` and
    `load_enabled_discovers_and_loads_registered_plugins` also need Postgres, which was down. Run
    `cargo nextest run -p wasm-host --run-ignored all` once the database is up.

  The plugin builds need the `wasm32-wasip2` target. It is now in `rust-toolchain.toml`, because the
  1.98.1 toolchain bump had silently left it uninstalled.
- **`zvariant` / `zbus_names` / `zvariant_derive`** RUSTSEC-2026-0370/0371/0372, unmaintained after
  being merged into zbus 6: **ignored** in `deny.toml`. They are reached only through eframe → accesskit →
  atspi in the two egui dev tools, and `atspi` 0.29 still pins zbus 5. There is no upgrade path until
  the egui stack moves.

## Resolved 2026-08-13

- **RUSTSEC-2026-0257** — `webbrowser`: on Unix, the caller-supplied URL was substituted into the
  `BROWSER` template *before* the result was tokenized, so a URL retaining spaces could inject extra
  browser arguments (the advisory reproduces it with Chromium's `--remote-debugging-port` and
  `--proxy-server`). Fixed by `cargo update -p webbrowser` (1.2.1 → 1.2.4; the fix landed in 1.2.2).
  Lockfile only.

  It reaches us transitively through `eframe` → the two egui tools (`bot-inspector`, `nav-viewer`), and
  neither passes an attacker-controlled URL — they open documentation links — so the exposure here was
  theoretical. Verified with `cargo check -p bot-inspector -p nav-viewer` after the bump.

## Resolved 2026-08-03

- **RUSTSEC-2026-0222** — `wasmtime`: stores can mix up type indices between engines. We were on
  **45.0.3**, and the advisory's fixed ranges start at 46.0.2 — there is no fix on the 45.x line, so
  this was a major upgrade of the plugin host rather than a lockfile bump. Taken to **47.0.3**
  (`wasmtime` + `wasmtime-wasi` in the workspace dependency table).
  The API surface `crates/wasm-host` uses is small — `component::{bindgen, HasSelf, Resource,
  ResourceTable}`, `Config::new`, `error::Context`, `format_err`, `Result`, and `wasmtime_wasi`'s
  `WasiCtx`/`WasiCtxBuilder`/`WasiCtxView`/`WasiView` — and it compiled unchanged across both majors.
  **Compiling is weak evidence for a runtime bump, so it was not taken as proof**: all 13 `wasm-host`
  tests were run with `--run-ignored all`, including the four that load a real component
  (`installs_the_hello_component`, `loads_hello_and_routes_its_registrations`,
  `load_enabled_discovers_and_loads_registered_plugins`, `read_metadata_returns_the_components_identity`).
  13/13 pass. Those four need `plugins/target/wasm32-wasip2/debug/hello_plugin.wasm` to exist —
  build it with `cd plugins && cargo build --target wasm32-wasip2 -p hello-plugin`, or they fail on a
  missing file rather than on anything to do with the runtime.

- **RUSTSEC-2026-0204** — `crossbeam-epoch` invalid pointer dereference in the `fmt::Pointer` impl for
  `Atomic`/`Shared`. Fixed by `cargo update -p crossbeam-epoch` (0.9.18 → 0.9.20). Lockfile only.
- **Yanked crate `spin` 0.9.8** — `cargo update -p spin@0.9.8` (→ 0.9.9). Lockfile only. Note the tree
  carries both `spin` 0.9.x and 0.10.0, so the spec must be version-qualified or `cargo update`
  reports it as ambiguous.

Both verified with `cargo check -p wasm-host -p nav -p nav-query` after the bump.
