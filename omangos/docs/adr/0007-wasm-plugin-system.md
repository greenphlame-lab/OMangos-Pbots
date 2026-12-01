# ADR 0007 — WASM plugin system (the Eluna replacement)

- Status: accepted
- Date: 2026-06-13

## Context

ADR 0006 placed the WASM mod layer at **M7, after full parity**, and named its home
(`crates/wasm-host`, `wit/`) without designing it. An out-of-tree `PLUGINS.md` then worked
out the design: an Eluna-style scripting system on the WASM Component Model — a WIT
contract, a wasmtime host, and a Rust-first SDK so a plugin author writes less than the
Eluna Lua equivalent. Its guest-facing ergonomics are sound. Its **host-side** sketches,
written without the codebase in view, contradicted the real architecture
(`crates/world-core`: actor-per-map, `MapTask` owns its entities by `&mut`, channels
between maps, **no `Arc<Mutex>`**, **FFI-free** (no C boundary; ADR 0013), headless daemons) and
ignored the existing native `content` (ScriptDevAI) scripting layer.

This ADR records the architecture decision and the resolved forks of that design pass. It
does not bring the milestone forward — nothing is built until M7. The long-form design
lives in [`docs/design/plugins.md`](../design/plugins.md).

## Decision

A WIT/wasmtime mod layer, designed against the (eventual) finished gameplay core. The
load-bearing choices, each reconciling `PLUGINS.md` with the core's constraints:

1. **Host↔world bridge — shuttle, not a shared handle.** `Store<T: 'static>` cannot hold a
   `&mut MapTask` borrow, so the doc's `Arc<RwLock>` `WorldHandle` is out. The
   plugin-reachable slice of `MapTask` is consolidated into a movable `MapState`,
   `mem::take`-n into the Store's data for the dispatch window and moved back after (even on
   guest trap). Safe; no `Arc`/`Mutex`; no second `unsafe` island. Rejected: scoped
   `NonNull<MapTask>` (Eluna's C++ way — breaks the unsafe rule); command-queue+snapshot
   (cannot serve arbitrary reads at parity scale).
2. **Instance-per-map + scheduled world instance** (Eluna's multistate model; fits
   actor-per-map). Player-attached events are **map-scoped** — dispatched on the instance
   that owns the player, the only place the shuttle is coherent (corrects the doc's
   "world-scoped `on_login`"). A dedicated world instance hosts the genuinely map-less events
   (guild, mail, server-tick); it is a **scheduled** capability (those events are in the
   parity target — Guild/Group at tier 3), sequenced after the map-scoped core, not a
   speculative "future extension." (it2 clarifies the framing — see Iteration 2.)
3. **Parallel to native content, native-first.** WASM plugins are a separate registry at
   the **same** hook sites as native `CreatureScript` dispatch; native runs first and
   defines default behavior, plugins run after and may suppress via the AND-combinator.
   Native keeps its direct `&mut MapTask` ctx; WASM gets the shuttle + fuel/isolation. They
   coexist permanently — native = ported content, WASM = user mods.
4. **Plugin data in a separate `plugins` Postgres schema** + reserved id ranges above
   classic-db's id space; the world loader `UNION`-joins it with `vanilla`. Re-importing content
   never disturbs mods. Home for the ownership ledger, KV, and declarative install/purge.
5. **Control plane reconciled with the headless rule.** Install/uninstall/enable/grant via
   the out-of-band REST/gRPC API + CLI; reload additionally as a `.plugin reload` GM chat
   command (wire-driven, not the banned console) and a dev-mode file watcher.
6. **The contract is generated from an IDL.** A Rust-defined IDL owns the class hierarchy,
   per-method `@since`, event scope (map|world), and docs; WIT + SDK traits + reference docs
   are codegen artifacts (hand-flattening the Unit surface at parity is untenable).
7. **`on-command` rides the `/` channel**, distinct from the `.` GM pipeline — zero
   shadowing, matches the CMaNGOS/Eluna convention.

The guest-facing design (the WIT resource/borrow model, the `mangos-plugin-sdk` macro and
contexts, expansion-data-behind-features inheritance, the lifecycle ledger, the worked
boost-NPC example) carries over from `PLUGINS.md` largely intact.

## Iteration 2 (2026-06-18) — DX pass

A second design pass grilled the load-bearing choices against the paramount goal (plugin
developer experience), with the real codebase in view. The substrate was **not** reopened
(WASM Component Model confirmed — the only substrate giving true per-plugin sandbox + fuel +
dlopen-free hot reload for *untrusted* mods; the no-in-guest-debugger cost is bounded and
mitigated by the SDK + a `MockCtx`). The milestone was **not** brought forward (ADR 0006 / "mod
layer LAST" hold). Seven resolutions, each augmenting or superseding a decision above. Long
form in [`docs/design/plugins.md`](../design/plugins.md); where this list conflicts with
earlier prose, this list wins.

1. **Commands are name-keyed, not a catch-all** (supersedes decision 13's dispatch shape, not
   its `/`-channel). `on-player-command(p, string)` — which fanned every `/` command to every
   plugin — is retired. Plugins register by verb (`registration::command("boost")`); a single
   `on-command(p, verb, args)` export is routed by the host, the tail arriving as `args`. This
   makes the contract consistent with its own "keyed routing is correctness, not optimization"
   principle (gossip was keyed; commands now are too). Buys correct routing, install-time
   conflict detection on duplicate verbs, command discoverability (`/help` / `.plugin
   commands`), and `#[command("…")]` SDK sugar. Eluna's `OnCommand` is itself a catch-all, so a
   plugin can also subscribe to **`on-any-command`** for full parity — **built,
   capability-gated** (security-sensitive), not deferred. Keyed routing is the ergonomic default
   layered on top, not a replacement.
2. **IDL format resolved** (closes the Open Item under decision 12): a **plain Rust
   declarative data model** — `Class { name, parent, methods: [Method { name, since, scope,
   sig }] }` over an `IdlType` enum that maps onto both WIT and Rust — walked by an `xtask` that
   prints WIT + SDK + docs. Rejected: a proc-macro DSL (grammar to build/debug, opaque errors)
   and `syn`-parsing real Rust traits (fragile). The `IdlType` enum is the only real design
   work, and it is **designed against the whole Eluna surface from the start** (Unit hierarchy,
   lists/results, resource handles), not just Player — the generator exists *because* the full
   ~22-class surface is a known requirement, not speculation. It will still flex as later
   classes land, but that is refinement of a full-surface model, not "model Player, discover the
   rest later."
3. **Shuttle: operations live on `MapState`, `MapTask` delegates** (makes decision 1 explicit).
   Because `MapState` is `mem::take`-n *out* of `MapTask` for the dispatch window, plugin
   host-functions cannot call the existing `&mut MapTask` methods. Resolution: move the
   plugin-reachable operations onto `MapState`; `MapTask` methods become thin delegators. Native
   `ScriptCtx` reaches them via `task.state`, WASM host-fns on the moved `MapState` — **one
   implementation of every gameplay effect, shared by faithful content and user mods**.
   `MapState` converges on ~all of `MapTask`'s owned mutable fields (Arcs stay behind, cloned
   into `PluginCtx`); grow the operation surface tier-by-tier with the IDL rollout; the
   extraction stays inside M7. Sharper rejection of the scoped-`NonNull` bridge: its aliasing
   argument is Miri-adjacent, not merely a rule violation; the shuttle's single-owner invariant
   is simpler to reason about.
4. **Durable KV made field-ergonomic** (refines decision, three-tier state). The middle tier
   (`&mut self`, silently per-map under instance-per-map) stays, but the footgun is closed by
   ergonomics, not just docs: a typed `Persisted<T>` handle (`ctx.persisted::<T>(p)`, `.get()`,
   `.update(|r| …)` = one host call) makes durable state as natural as a struct field, so the
   middle tier is only ever reached for true ephemeral scratch. Plus an SDK rule and, ideally, a
   clippy lint on accumulating non-`Copy` fields.
5. **Raw SQL stays gated; KV covers the common case** (refines decision 9 / lifecycle).
   `execute-sql`/`query-sql` remain capability-gated (install and runtime / ElunaQuery parity).
   The common "store/query my own data" case is served ungated by `Persisted<T>`. Every Eluna DB
   capability is present; a structured query-builder over plugin-owned tables is **out of scope**
   (not deferred) — Eluna has no such feature, so it is a net-new convenience declined, not a
   parity gap. Ungated-raw-SQL-scoped-to-own-tables is rejected (SQL-parsing-for-security is a
   footgun).
6. **Batch atomicity** (refines decision 5). Multi-step effects are steered toward single
   host-atomic batch calls so a fuel-exhaustion strike can't half-apply (e.g. a half-boosted
   player). The partial-mutation-on-trap policy is unchanged for the granular path; full
   transactionality is rejected (snapshotting `MapState` fights the shuttle's mutate-in-place
   design for a case — guest trap — that is a bug, not a flow).
7. **Conflict semantics** (refines decision 6). Two dispatch shapes made explicit: **keyed
   routes** (gossip-by-entry, command-by-verb) are exclusive ownership — duplicate registration
   is an install/registration **error**; **broadcast events** (`on-login`, …) run all
   registered plugins, AND-combined, in install order.

One non-change worth recording: the "spawns prerequisite" (installer `spawn-creature`, the
declarative sweep, the hot-reload NPC loop) is **already satisfied today** — `Map::add`/`remove`
(`crates/world-core/src/maps.rs`) driven by `.npc add`/`.npc delete` already hot-mutate loaded
grids synchronously. The installer reuses that path; it is not future work.

## Consequences

- No `wit/`, `wasm-host`, or `MapState` refactor exists until M7 (the no-placeholder rule);
  this is design only.
- A sound `MapTask` refactor (the movable `MapState`) and three new dispatch sites
  (`on_login`, `on_command`, `on_profession_learned`) are sanctioned as part of building
  the layer, not contortions around today's code.
- The IDL format open item is **resolved** by Iteration 2 (item 2: a Rust declarative data
  model over an `IdlType` enum). The `/`-command channel (decision 7) is confirmed — `/`-text
  already reaches Eluna's server-side handler in CMaNGOS, so the 1.12.1 client forwards it; what
  changed in Iteration 2 is only the *dispatch shape* on that channel (name-keyed, not
  catch-all).
- `docs/porting/{MAPPING,UPSTREAM_SYNC}.md` repoint their LuaEngine rows here; ADR 0006
  gains a forward-reference to this ADR as the M7 design.
