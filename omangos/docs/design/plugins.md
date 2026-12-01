# WASM plugin system (the Eluna replacement)

> **Status of this document.** This is the in-tree design for the WASM mod layer, the
> decision record for which is [ADR 0007](../adr/0007-wasm-plugin-system.md). It supersedes
> the out-of-tree `PLUGINS.md` that seeded it. Per [ADR 0006](../adr/0006-mod-layer-after-parity.md)
> the mod layer is **M7 — built only after a full CMaNGOS→Rust port and parity**. Nothing
> here is implemented yet; the goal is to decide *how to build it properly*. Where the
> design prescribes a refactor of the eventual core (the movable `MapState`, new dispatch
> sites), that refactor is a deliberate, sound choice — recorded here so the ABI is designed
> against a known shape rather than a moving target.

A design for an Eluna-style scripting system using the WASM Component Model (WIT), with a
Rust host (wasmtime) and guests in Rust or any WIT-supported language. It **replaces Eluna**
(user scripting); it does not replace the native `crates/content` (ScriptDevAI) port, which
remains the faithful shipped content. The two coexist — see [Coexistence with native
content](#coexistence-with-native-content).

## Goals

**Plugin developer experience is a first-class design goal.** A person who today writes 200
lines of Eluna Lua should find writing the Rust equivalent *easier*, not harder — the
wasm/component machinery must stay invisible behind an SDK crate. Every API decision below
is weighed against "what does the plugin author have to type?"

- Guest plugins register for events dynamically (Eluna `RegisterPlayerEvent` parity)
- **Hot reload after install** — save, rebuild, swap, no server restart; failed builds keep
  the old instance running
- Guests can read **and mutate** host state (players, items) during event callbacks
- Guests cannot retain references to host state past the callback
- **Rust is first-class supported** via an SDK/macro crate (see [The Rust SDK](#developer-experience-the-rust-sdk));
  other languages are supported through the WIT contract with their own bindgens
- One WIT contract → plugins in Rust, Python, Go, JS, etc.
- Per-plugin isolation: memory limits, fuel/epoch interruption for runaway scripts

## Core Ideas

| Lua/Eluna concept | Component model equivalent |
|---|---|
| `Player` userdata | Host-defined `resource player` — guest holds an opaque handle, every method traps back into the host |
| Passing player to callback | `borrow<player>` — wasmtime **dynamically enforces** the handle dies at end of call; stashing it and using it later traps. This is `&mut Player` semantics across the boundary, checked at runtime |
| `RegisterPlayerEvent(id, fn)` | You **cannot pass function references across the boundary.** Guest exports fixed entry points; registration tells the host *which* exports to call, via an enum/variant |
| `Player:SetLevel(80)` mutation | Resource methods are host functions receiving `&mut self` over the store data — they mutate real world state (via the shuttled `MapState`; see [Host side](#host-side-wasmtime)) |
| Monkey-patching `function Player:FinishQuest(...)` | Extension trait on the generated `Player` binding |
| Expansion data tables (`EXP` + `Merge(prevExp...)`) | Additive Cargo features (`wotlk = ["tbc"]`, `tbc = ["vanilla"]`) selected via `cfg_select!` (Rust 1.95+); layered slices + fallback lookups model the inheritance; `get-core-expansion` becomes an init-time sanity check |
| Writing Eluna scripts by hand | `mangos-plugin-sdk` crate: prelude, `Script` trait with defaults, `#[plugin]` attribute (derives registrations from implemented methods), typed enums, menu builder |
| Out-of-band SQL files for NPC creation | `on-install`/`on-uninstall` hooks with a host-side ownership ledger; structured installer APIs, raw SQL capability-gated |

## The WIT Contract

The WIT below is **illustrative of the v1 surface**. The contract is not hand-authored as
the source of truth: it is a **generated artifact** from a Rust-defined IDL that owns the
class hierarchy, per-method `@since`, event scope (`map | world`), and docs (see
[Scaling to Eluna parity](#scaling-to-eluna-parity)). Read this section as "what the
generated contract looks like," not "the file someone edits."

```wit
package mangos:scripting@0.1.0;

interface game-types {
  record position { map: u32, x: f32, y: f32, z: f32, o: f32 }

  enum player-event-kind {
    on-login,
    on-profession-learned,
    // ... support all eluna events
    // NOTE: commands are NOT a player-event-kind — they are keyed by verb,
    // see registration::command below.
  }

  /// Parameterized registration. Gossip and commands are keyed
  /// subscriptions (exclusive-ownership routes); player-events are
  /// broadcast routes. See "Conflict semantics" in Design notes.
  variant registration {
    player-event(player-event-kind),
    command(string),        // slash-command verb, e.g. "boost" (exclusive route)
    any-command,            // Eluna OnCommand parity: every command; capability-gated
    creature-gossip(u32),   // creature entry
    player-gossip(u32),     // menu id
  }

  record gossip-item {
    icon: u8,
    text: string,
    sender: u32,
    action: u32,
  }

  variant gossip-source {
    creature(u64),   // guid of the npc
    self-menu,       // player gossip (e.g. opened via a chat command)
  }

  /// Owned handle backed by item GUID — degrades gracefully if the
  /// item is deleted while the guest still holds the handle.
  /// Item handles can be invalidated mid-callback (e.g. by the
  /// plugin's own remove-item) — all methods are fallible.
  /// Player methods stay infallible: the player is owned by the
  /// dispatching map thread for the duration of the callback.
  resource item {
    entry: func() -> result<u32, stale>;
    count: func() -> result<u32, stale>;
    item-level: func() -> result<u32, stale>;
  }

  /// Host-defined resource. All methods execute in the host against
  /// real world state (the shuttled MapState).
  resource player {
    guid: func() -> u64;
    get-location: func() -> position;
    get-level: func() -> u32;
    get-class: func() -> u8;
    get-faction: func() -> u32;
    set-level: func(level: u32);
    set-coinage: func(copper: u64);
    send-broadcast-message: func(msg: string);
    teleport: func(pos: position);

    // Items — returned handles are OWNED by the guest (auto-dropped)
    get-equipped-item: func(slot: u8) -> option<item>;
    get-item-by-entry: func(entry: u32) -> option<item>;
    add-item: func(entry: u32, count: u32) -> option<item>;
    equip-item: func(it: borrow<item>, slot: u8) -> bool;
    remove-item: func(it: borrow<item>, count: u32);

    // Skills / spells / quests / rep — batch APIs (see Design Notes)
    learn-spells: func(spells: list<u32>);
    finish-quests: func(quests: list<u32>);
    set-reputations: func(reps: list<tuple<u32, s32>>);
    set-skill: func(skill: u16, current: u16, max: u16);
    advance-skills-to-max: func();

    // Gossip — one batched call replaces clear/add×N/send (see Design Notes)
    send-gossip-menu: func(
      text-id: u32,
      source: gossip-source,
      menu-id: u32,
      items: list<gossip-item>,
    );
  }
}

interface host {
  use game-types.{registration};
  register: func(reg: registration);
  get-core-expansion: func() -> u32;
  log: func(msg: string);
}

interface events {
  use game-types.{player, gossip-source};

  init: func();

  on-player-login: func(p: borrow<player>) -> bool;
  /// One export for all registered commands; the host routes by the
  /// registered verb and passes the argument tail. `/boost give bis`
  /// with registration::command("boost") arrives as verb="boost",
  /// args="give bis".
  on-command: func(p: borrow<player>, verb: string, args: string) -> bool;
  on-profession-learned: func(p: borrow<player>, spell: u32) -> bool;

  on-gossip-hello: func(p: borrow<player>, source: gossip-source);
  on-gossip-select: func(
    p: borrow<player>,
    source: gossip-source,
    sender: u32,
    action: u32,
    code: option<string>,
  );
}

world plugin {
  import game-types;
  import host;
  export events;
}
```

## Host side (wasmtime)

### The bridge problem and the shuttle

This is the design's stated #1 integration risk, and the place the seed `PLUGINS.md` was
wrong about the codebase. `crates/world-core` is **actor-per-map** (ADR 0001): each `Map`'s
entities are owned by exactly one `MapTask` with plain `&mut` access, single-threaded,
**no `Arc<Mutex>`**, channels between maps. There is no globally shared `WorldHandle`.

wasmtime forces all host-function world access to go *through* the Store: a host method
receives only `&mut store.data()` (the `PluginCtx`), never `&mut MapTask`. And `Store<T>`
requires `T: 'static`, so you **cannot** stash a `&mut MapTask` borrow inside `PluginCtx`
ahead of the call. That single fact rules out the obvious `PluginCtx { world: WorldHandle }`
/ `Arc<RwLock>` design.

**Resolution — shuttle the state in.** Consolidate the plugin-reachable slice of `MapTask`
into one movable `MapState`. For the dispatch window only, `mem::take` it into the Store's
data; after the call returns (or traps), move it back. Fully safe, no `Arc`/`Mutex`, no
second `unsafe` island — it honors every concurrency non-negotiable.

```rust
wasmtime::component::bindgen!({ path: "wit", world: "plugin" });

/// The plugin-reachable slice of MapTask, made movable so it can be
/// shuttled into the Store for a dispatch. Holds entities + the bits a
/// host function legitimately touches (send queue, deferred-op queue,
/// world-state reads). Shared, read-only data (DBC, templates) stays
/// behind Arc and is cloned in, not moved.
struct MapState { /* entities, sessions/send queue, deferred ops, ... */ }

struct PluginCtx {
    table: ResourceTable,
    state: Option<MapState>,   // Some(..) only during a dispatch
}

struct PlayerHandle { guid: u64 }
struct ItemHandle   { player_guid: u64, item_guid: u64 }

impl PluginCtx {
    fn state(&mut self) -> &mut MapState {
        self.state.as_mut().expect("MapState shuttled in for the dispatch window")
    }
}

impl game_types::HostPlayer for PluginCtx {
    fn get_level(&mut self, this: Resource<PlayerHandle>) -> u32 {
        let guid = self.table.get(&this).expect("live handle").guid;
        self.state().player(guid).level()
    }
    fn set_level(&mut self, this: Resource<PlayerHandle>, level: u32) {
        let guid = self.table.get(&this).expect("live handle").guid;
        self.state().player_mut(guid).set_level(level);
    }
    fn drop(&mut self, this: Resource<PlayerHandle>) -> wasmtime::Result<()> {
        self.table.delete(this)?;
        Ok(())
    }
    // ...
}
```

The take/put is cheap: `MapState` is moved by value, which moves `HashMap` headers
(pointer + len + cap), not their contents. The move-back **must happen even if the guest
traps** — wrap it in a drop guard so a panicking/trapping dispatch still returns the state
to the `MapTask`. Partial mutations made before the trap persist (the documented
Eluna-equivalent policy; see resolved decisions).

#### Where the plugin-reachable behavior lives (operations on `MapState`)

A consequence the shuttle forces, made explicit. While `MapState` is shuttled *out* of
`MapTask`, every existing `&mut MapTask` method that touches that state is unavailable — so
plugin host-functions **cannot reuse the methods native `ScriptCtx` calls** if those methods
live on `MapTask`. Two ways out: duplicate every gameplay effect (native on `MapTask`, WASM on
`MapState`) — the DRY trap, since a parity fix to "learn spell" would have to land in both and
will drift — or **move the plugin-reachable operations onto `MapState` and make `MapTask`
methods thin delegators.** We take the latter:

```rust
// MapTask owns the shared Arcs + tick scaffolding + the movable state.
struct MapTask { dbc: Arc<Dbc>, /* …Arcs… */ self_tx: …, /* …tick… */, state: MapState }

impl MapState {
    // the single implementation of every plugin-reachable effect
    fn set_level(&mut self, who: ObjectGuid, level: u32) { /* … */ }
    fn add_item(&mut self, who: ObjectGuid, entry: u32, count: u32) -> Option<ObjectGuid> { /* … */ }
    // …
}

impl MapTask {
    // native ScriptCtx and the rest of the engine reach effects through here
    fn set_level(&mut self, who: ObjectGuid, level: u32) { self.state.set_level(who, level) }
}
```

Native `ScriptCtx` (holding `&mut MapTask`) reaches effects via `task.state`; WASM host-fns
reach the same methods on the moved `MapState`. The result is **one implementation of every
gameplay effect, shared by the faithful `content` port and user mods** — they cannot diverge on
what an effect does, which is the right architecture independent of WASM.

Scope and sequencing: at Eluna parity `MapState` converges on ~all of `MapTask`'s *owned
mutable* fields (entity map, send queue, deferred-op queue, auras, combat, …); the `Arc<…>`
shared stores (`dbc`, `spell_store`, `item_store`, …) stay on `MapTask` and are **cloned into
`PluginCtx`**, not moved. Do not carve the whole thing at once: **grow `MapState`'s operation
surface tier-by-tier alongside the IDL rollout** (the first de-risking slice needs only the
Player/Item/gossip operations — see [Rollout tiers](#rollout-tiers); the *released* surface is
the full one). Keep the extraction **inside M7** — the final boundary depends on what parity
leaves `MapTask` looking like, so it is not a speculative refactor to do now.

**Rejected bridges**, recorded so they are not re-proposed:

- **Scoped raw pointer** (`NonNull<MapTask>` pushed into the table for the dispatch). Sound
  *because* borrow enforcement guarantees the guest can't use a handle after the call — and
  it is exactly what Eluna does in C++ (a bare `Player*`). But it adds a second `unsafe`
  island, against the workspace `unsafe_code = deny` rule.
- **Command queue + snapshot** (reads served from a pre-dispatch snapshot, writes enqueued).
  Pure-safe and sidesteps re-entrancy, but cannot serve arbitrary reads
  (`get-item-by-entry`, `item-level`) at Eluna-parity scale, and mutations aren't visible
  mid-callback. The command queue survives in a narrower role: **deferred ops** like
  `teleport` (see decision 7).

### Registration and dispatch

`register` inserts into a per-plugin (or global) map:

```rust
enum RegKey {
    PlayerEvent(PlayerEventKind),
    Command(String),     // slash-command verb — EXCLUSIVE owner (dup = install error)
    CreatureGossip(u32), // creature entry — exclusive
    PlayerGossip(u32),   // menu id — exclusive
}
// broadcast keys (PlayerEvent): HashMap<RegKey, Vec<PluginId>>
// exclusive keys (Command/*Gossip): HashMap<RegKey, PluginId>
```

Populated when the host calls `init()` after instantiation. Firing a command = look up the
**single** owner for the verb, shuttle state in, push handle, call the one `on-command` export
with `(verb, args)`, delete handle, shuttle state out:

```rust
fn fire_command(&mut self, guid: u64, verb: &str, args: &str) -> bool {
    let Some(plugin) = self.command_owner(verb) else { return false }; // unhandled
    // move the map-owned slice into the plugin Store for the call window
    plugin.store.data_mut().state = Some(self.take_map_state());
    let res = plugin.store.data_mut().table.push(PlayerHandle { guid })
        .expect("resource table push");
    let handled = plugin.bindings.mangos_scripting_events()
        .call_on_command(&mut plugin.store, res, verb, args)
        .unwrap_or(true); // a trap → treat as "not handled"
    // delete the handle; any handle the guest stashed is now dead (using it traps)
    // … then move the state back (drop-guard ensures this runs even on trap):
    self.restore_map_state(plugin.store.data_mut().state.take().expect("shuttled state"));
    handled
}
```

### Isolation knobs

Per-plugin `Store` gives you:

- **Epoch interruption / fuel** — kills runaway scripts (something Eluna can't do)
- **Memory limits** per plugin
- A crash in one plugin traps that instance only

## Coexistence with native content

The native `crates/content` (ScriptDevAI) port already provides the same *shape* of
extension this design generalizes: a `CreatureScript` trait with `on_gossip_hello` /
`on_gossip_select`, fired via a `dispatch_script` site, over a `ScriptCtx` / `EventCtx`
facade that holds `&mut MapTask` **directly**. WASM plugins do **not** replace it and do
**not** unify with it.

- **Parallel registries, same hook sites.** WASM dispatch is a second loop at the very
  sites where native scripts already run.
- **Native-first.** Native content (the faithful port) runs first and defines default
  behavior; registered WASM plugins run after and may suppress it via the AND-combinator
  (decision 4). A `false` from a plugin suppresses the *core/native default*, never blocks
  another plugin.
- **Different trust, different cost.** Native scripts keep their direct `&mut MapTask` ctx —
  zero-overhead, trusted, in-process. WASM plugins pay the shuttle + fuel/isolation, because
  they are untrusted user mods.

Native = shipped content (ScriptDevAI). WASM = user mods (the Eluna replacement). They are
permanent neighbors, not a migration.

## Developer Experience: the Rust SDK

Plugin authors must never touch `wit-bindgen`, resource handles, or `export!` wiring
directly. A `mangos-plugin-sdk` crate owns all of it:

```
mangos-plugin-sdk
├── generated bindings (wit_bindgen::generate! lives HERE, not in plugins)
├── prelude        — Player, Item, GossipSource, host fns, typed enums
├── Script trait   — default methods for every event (implement only what you use),
│                    including on_install/on_uninstall lifecycle hooks
├── #[plugin] attr — export wiring + expansion assertion; DERIVES
│                    registrations from implemented methods; keyed
│                    gossip ids via attribute args, incl. owned("...")
│                    for install-time-allocated entry ids
├── typed enums    — Class, Slot, Faction, Team, PlayerEventKind
│                    (no more magic numbers: `Slot::Head`, not `0`)
├── contexts       — EventCtx / GossipCtx / InstallCtx: event-scoped
│                    access; handles are Player<'ctx>, can't escape the
│                    event at compile time; MockCtx for unit tests
├── PlayerExt      — main_faction(), attune-style helpers, common patterns
└── GossipMenu     — builder for send-gossip-menu
```

What a plugin author actually writes — the *entire* boilerplate:

```rust
use mangos_plugin_sdk::prelude::*;

#[derive(Default)]
struct BoostNpc;

#[plugin(creature_gossip = owned("boost-npc"), player_gossip = owned("main-menu"))]
impl Script for BoostNpc {
    fn on_login(&mut self, ctx: &mut EventCtx) -> bool {
        let p = ctx.player();
        if p.get_level() == 1 { self.show_main_menu(p, &GossipSource::SelfMenu); }
        true
    }
    // implementing a method IS registering for it — the attribute
    // macro reads the impl block and derives the registrations.
    // Only keyed events (gossip routing ids) are written explicitly,
    // because an id is inherent to them, not ceremony.
}
```

The `#[plugin]` attribute macro expands to the `Guest` impl, the `export!` call, the
expansion sanity check, and an `init()` that registers **exactly the events the impl block
implements** plus the keyed gossip subscriptions from the attribute args. There is no
`register: [...]` list to maintain — which retires the classic Eluna bug of writing a
handler and forgetting to register it, and its dual: stale registrations for handlers you
deleted.

Additional SDK affordances:

- **`GossipMenu` builder** — `GossipMenu::new(MENU_ID).item(Icon::Chat, format!("Boost to {}", exp().max_level), 1, 1).send(p, &src)`
- **`cargo generate` template** — new plugin in one command: SDK dep, feature flags,
  `wasm32-wasip2` target config, and a `cargo watch` dev profile that pairs with the host's
  `.plugin reload` / directory watcher for a save-to-in-game loop of a few seconds
- **`xtask` / justfile** — builds all expansion variants of a plugin
- The SDK is versioned against the WIT package version; plugins state one dependency and get
  a coherent toolchain

Non-Rust guests get the same WIT contract through their own bindgens (componentize-py,
TinyGo, jco). They won't get the macro sugar — that's the meaning of "Rust first-class,
everything else supported."

## A complete plugin, end to end

The boost plugin in full, following every resolved decision: stateful (`&mut self`), durable
state through `sdk::state`, fallible item handles, owned ids, declarative install,
AND-combinator returns. **All of its events are map-scoped** (decision 5) — they dispatch on
the instance that owns the player.

```toml
# Cargo.toml
[package]
name = "boost-npc"
version = "0.2.0"
edition = "2024"
rust-version = "1.95"

[lib]
crate-type = ["cdylib"]

[dependencies]
mangos-plugin-sdk = "0.1"
serde = { version = "1", features = ["derive"] }

[features]
default = ["vanilla"]
vanilla = []
tbc = ["vanilla"]
wotlk = ["tbc"]
```

```rust
// src/lib.rs
use mangos_plugin_sdk::prelude::*;

mod data; // vanilla.rs / tbc.rs / wotlk.rs behind cfg_select! — see
          // "Expansion data behind feature flags"; exposes exp()

const SENDER_MAIN: u32 = 1;
const SENDER_BIS: u32 = 2;

/// Durable, plugin-scoped, survives reload/restart. Protobuf rules:
/// add fields with #[serde(default)], deprecate, never remove/reuse.
#[derive(Serialize, Deserialize, Default)]
struct BoostRecord {
    boosted_at: u64,        // unix seconds
    #[serde(default)]
    bis_role_taken: Option<u32>,
}

/// Instance state: per map instance, dies on reload. Only things we can
/// afford to lose — here, a menu-spam debounce.
#[derive(Default)]
struct BoostNpc {
    last_menu: HashMap<u64 /* player guid */, u64 /* event counter */>,
    events_seen: u64,
}

#[plugin(creature_gossip = owned("boost-npc"), player_gossip = owned("main-menu"))]
impl Script for BoostNpc {
    // ---- lifecycle -----------------------------------------------------

    fn on_install(&mut self, ctx: &mut InstallCtx, _from: Option<String>) -> Result<(), String> {
        // declarative: anything previously owned but not re-declared
        // here is swept by the host at the end of this call
        let entry = ctx.define_creature_template("boost-npc", &CreatureTemplate {
            name: "Shroomie".into(),
            subname: Some("Bringer of Boosts".into()),
            min_level: 63,
            max_level: 63,
            display_id: 10008,
            faction: 35, // friendly to all
            npc_flags: (NpcFlags::GOSSIP | NpcFlags::QUEST_GIVER).bits(), // 3
            unit_flags: 1,
            scale: 1.15,
            equipment_template_id: Some(10667),
            overrides: vec![("ExtraFlags".into(), SqlValue::Uint(1))],
        })?;
        ctx.allocate_id(IdKind::GossipMenu, "main-menu")?;
        ctx.spawn_creature("spawn-orgrimmar", entry, data::ORGRIMMAR_SPAWN)?;
        ctx.spawn_creature("spawn-stormwind", entry, data::STORMWIND_SPAWN)?;
        Ok(())
        // no on_uninstall impl: nothing here used execute-sql,
        // the ledger reverts everything
    }

    // ---- events --------------------------------------------------------

    // MAP-scoped: dispatched on the instance that owns the player.
    // Shares NOTHING with the gossip handlers below except sdk::state —
    // because a player can log in on a different map than the one where
    // they last gossiped, so even same-tier state must go through KV.
    fn on_login(&mut self, ctx: &mut EventCtx) -> bool {
        let p = ctx.player(); // Player<'ctx> — cannot escape this event
        let fresh = p.get_level() == 1
            || (p.get_class() == Class::DeathKnight && p.get_level() == 55);
        // Persisted<T>: durable, plugin-scoped, as ergonomic as a field.
        let boosted = sdk::state::persisted::<BoostRecord>(&key(p));
        if fresh && boosted.get().is_none() {
            self.show_main_menu(p, &GossipSource::SelfMenu);
        }
        true // AND-combinator: never suppress login default
    }

    // Commands ride the `/` channel (decision 13) and are name-keyed:
    // one method per verb, each registered by `#[command("…")]`. The
    // argument tail arrives as `args`. No central `match` to maintain,
    // and `/boost` routes ONLY here — not to every plugin.
    #[command("boost")]
    fn boost(&mut self, ctx: &mut EventCtx, _args: &str) -> bool {
        self.show_main_menu(ctx.player(), &GossipSource::SelfMenu);
        false
    }

    #[command("location")]
    fn location(&mut self, ctx: &mut EventCtx, _args: &str) -> bool {
        let pos = ctx.player().get_location();
        host::log(&format!("{{ map = {}, x = {}, y = {}, z = {}, o = {} }}",
            pos.map, pos.x, pos.y, pos.z, pos.o));
        true
    }

    fn on_profession_learned(&mut self, ctx: &mut EventCtx, spell: u32) -> bool {
        let p = ctx.player();
        if let Some(skill) = data::profession_skill(spell) {
            p.set_skill(skill, exp().max_skill, exp().max_skill);
            p.send_broadcast_message(&format!(
                "Profession leveled to {}", exp().max_skill));
        }
        true
    }

    fn on_gossip_hello(&mut self, ctx: &mut GossipCtx) {
        self.show_main_menu(ctx.player(), &ctx.source());
    }

    fn on_gossip_select(&mut self, ctx: &mut GossipCtx,
                        sender: u32, action: u32, _code: Option<String>) {
        let p = ctx.player();
        let src = ctx.source();
        match (sender, action) {
            (0, 999) => self.show_main_menu(p, &src),
            (SENDER_MAIN, 1) => { self.do_boost(p); self.show_main_menu(p, &src); }
            (SENDER_MAIN, 2) => self.show_bis_menu(p, &src),
            (SENDER_MAIN, 3) => {
                if let Some(t) = data::class_trainer(p.main_faction(), p.get_class()) {
                    p.teleport(t); // DEFERRED: applied after this callback returns
                }
            }
            (SENDER_MAIN, 4) => p.teleport(exp().main_city(p.main_faction()).location),
            (SENDER_BIS, role) => {
                self.give_bis(p, role as usize);
                // load-modify-save in one host call
                sdk::state::persisted::<BoostRecord>(&key(p))
                    .update(|r| r.bis_role_taken = Some(role));
                self.show_main_menu(p, &src);
            }
            _ => {}
        }
    }
}

// ---- plain impl: helpers, not part of the event surface ----------------
// Player<'e> is a Copy proxy bound to the event's lifetime — helpers can
// take it by value, but nothing can store it past the event.

impl BoostNpc {
    fn show_main_menu(&mut self, p: Player<'_>, src: &GossipSource) {
        // instance-tier state: debounce double-clicks; harmless to lose
        self.events_seen += 1;
        if let Some(last) = self.last_menu.insert(p.guid(), self.events_seen) {
            if self.events_seen - last < 2 { return; }
        }

        let mut menu = GossipMenu::new(owned_id!(GossipMenu, "main-menu"));
        if p.get_level() != exp().max_level {
            menu = menu.item(Icon::Trainer,
                format!("Boost to level {}", exp().max_level), SENDER_MAIN, 1);
        }
        menu = menu.item(Icon::Vendor, "Give Pre-Raid BiS", SENDER_MAIN, 2)
                   .item(Icon::Taxi, "Teleport to class trainer", SENDER_MAIN, 3)
                   .item(Icon::Taxi,
                       format!("Teleport to {}", exp().main_city(p.main_faction()).name),
                       SENDER_MAIN, 4);
        menu.send(p, src);
    }

    fn do_boost(&mut self, p: Player<'_>) {
        // reads first, then writes; batch APIs are host-atomic, so a trap
        // can't half-finish a quest chain
        let class = p.get_class();
        let team = p.main_faction();

        p.set_level(exp().max_level);
        self.equip_bags(p, class);
        p.set_reputations(&data::reputations(team));
        p.learn_spells(&data::spells(class));
        p.finish_quests(&data::class_quests(team, class));
        for (skill, cur, max) in data::secondary_skills() {
            p.set_skill(skill, cur, max);
        }
        p.advance_skills_to_max();
        p.set_coinage(1_000_000_000);
        p.send_broadcast_message("You are now max level!");

        sdk::state::persisted::<BoostRecord>(&key(p)).set(BoostRecord {
            boosted_at: host::now_unix(),
            bis_role_taken: None,
        });
    }

    fn equip_bags(&mut self, p: Player<'_>, class: Class) {
        for i in 0..4u8 {
            let bag = if i == 0 && class == Class::Hunter {
                exp().best_quiver.unwrap_or(exp().best_bag)
            } else { exp().best_bag };
            let slot = Slot::bag(i);

            // item methods are fallible — a stale handle is an Err,
            // handled, never a trap
            if let Some(old) = p.get_equipped_item(slot) {
                if old.entry().is_ok_and(|e| e != bag) {
                    let count = old.count().unwrap_or(1);
                    p.remove_item(&old, count);
                }
            }
            if let Some(new) = p.add_item(bag, 1) {
                p.equip_item(&new, slot);
            }
        }
    }

    fn give_bis(&mut self, p: Player<'_>, role: usize) {
        let Some(set) = data::class_bis(p.get_class()).get(role) else { return };
        for &(slot, entry) in set.items {
            if entry == 0 { continue; }
            let worn_is_junk = p.get_equipped_item(slot)
                .map(|it| it.item_level().is_ok_and(|lvl| lvl < 20))
                .unwrap_or(true);
            if !worn_is_junk { continue; }
            if let Some(item) = p.add_item(entry, 1) {
                p.equip_item(&item, slot);
            }
        }
    }
}

fn key(p: Player<'_>) -> String { format!("boost:{}", p.guid()) }
```

What to notice, mapped to the decisions:

- **Contexts carry the event; `self` carries the plugin.** `ctx.player()` returns
  `Player<'ctx>` — a Copy proxy that helpers take by value but nothing can store past the
  event. The runtime borrow rule at the boundary is a compile-time borrow rule in here.
- **State in all three tiers.** `last_menu`/`events_seen` are instance state — a per-map
  debounce that's harmless to lose on reload. `BoostRecord` is durable: written by a gossip
  handler, read by `on_login` — and because login can happen on a different map instance
  than the last gossip, even this crosses instances and so *must* go through `sdk::state`.
- **The Lua original couldn't express the "already boosted" check at all** — a player who
  relogged at level 1 after boosting got the menu again. Durable state isn't just possible,
  it fixes a real bug.
- `give_bis`/`equip_bags` use the **fallible item surface** without a single `unwrap` that
  can trap on a stale handle.
- `do_boost` follows **reads-then-writes** and leans on host-atomic batch calls.
- `teleport` from inside gossip select is safe because it's **deferred** (decision 7).

## Guest side (Rust)

What follows is what the SDK is built from — plugin authors see the section above; SDK
maintainers see this one.

### Trait with defaults + macro-managed singleton + contexts

wit-bindgen's generated `Guest` trait uses associated functions — no `self` — which would
make plugins stateless by accident. The SDK's `Script` trait takes `&mut self` (plugin
instance state) plus a **context** (event-scoped access), and the `#[plugin]` attribute owns
a per-instance singleton that forwards events into it (the wasm guest is single-threaded, so
a `thread_local!` `RefCell` is effectively a plain static).

Contexts follow two rules:

- **Per-event-family context types** — capabilities as types. `EventCtx` (player events:
  `.player()`), `GossipCtx` (adds `.source()`), `InstallCtx` (the installer). Accessors are
  total: no `Option` on things the event always has.
- **Event-scoped things live on ctx; plugin-scoped things stay free functions.** Player,
  source, deferred ops → ctx. Durable state (`sdk::state`) and `host::log` are plugin-scoped,
  so they stay free.

The headline win is lifetimes: `ctx.player()` returns `Player<'ctx>`, so a handle **cannot
escape the event at compile time** — the exact mistake wasmtime's borrow tracking traps at
runtime becomes a borrow error in Rust guests. Same rule, enforced twice: dynamically at the
boundary for every language, statically in the type system for Rust. The same applies to
items: `ctx.player().item_by_entry(e)` returns `Option<Item<'ctx>>`.

`Player<'ctx>` *feels* like `&mut Player` and is *checked* like one, but it's a proxy —
mutation happens host-side through the handle. A literal `&mut` across a wasm boundary
doesn't exist; this is as close as physics allows.

```rust
pub trait Script: Default + 'static {
    // no registrations() to implement: the #[plugin] attribute macro
    // reads the impl block and generates the registration list —
    // implemented method = registered event

    fn on_install(&mut self, _ctx: &mut InstallCtx, _from: Option<String>)
        -> Result<(), String> { Ok(()) }

    fn on_login(&mut self, _ctx: &mut EventCtx) -> bool { true }
    fn on_profession_learned(&mut self, _ctx: &mut EventCtx, _spell: u32) -> bool { true }
    // NOTE: there is no `on_command` trait method. Commands are name-keyed:
    // each verb is its own inherent method tagged `#[command("verb")]`
    // (signature `fn(&mut self, &mut EventCtx, args: &str) -> bool`), which
    // the #[plugin] macro discovers and turns into a registration::command.
    // This routes `/verb` ONLY to the owning plugin and makes duplicate
    // verbs an install-time conflict.
    fn on_gossip_hello(&mut self, _ctx: &mut GossipCtx) {}
    fn on_gossip_select(&mut self, _ctx: &mut GossipCtx,
                        _sender: u32, _action: u32, _code: Option<String>) {}
}

impl<'e> EventCtx<'e> {
    pub fn player(&self) -> Player<'e> { /* wraps the borrow handle */ }
    pub fn world(&self) -> World<'e>   { /* announce, now, ... */ }
}

impl<'e> GossipCtx<'e> {
    pub fn player(&self) -> Player<'e>;
    pub fn source(&self) -> GossipSource;
    pub fn world(&self) -> World<'e>;
}

// what #[plugin] expands to (per concrete Script type S):
struct Shim;

thread_local! {
    static INSTANCE: RefCell<S> = RefCell::new(S::default());
}

impl Guest for Shim {
    fn init() {
        // expansion range assertion, then the DERIVED registrations:
        // one per implemented method + keyed ids from attribute args
        for reg in DERIVED_REGISTRATIONS { host::register(reg); }
    }
    fn on_player_login(p: &bindings::Player) -> bool {
        let mut ctx = EventCtx::new(p);
        INSTANCE.with(|s| s.borrow_mut().on_login(&mut ctx))
        // ctx drop: flush deferred ops, drop any owned item handles
    }
    fn on_command(p: &bindings::Player, verb: String, args: String) -> bool {
        let mut ctx = EventCtx::new(p);
        // the macro builds this match from the #[command("…")] methods
        INSTANCE.with(|s| {
            let mut s = s.borrow_mut();
            match verb.as_str() {
                "boost" => s.boost(&mut ctx, &args),
                "location" => s.location(&mut ctx, &args),
                _ => true, // host only routes verbs we registered; defensive
            }
        })
    }
    fn on_gossip_select(p: &bindings::Player, src: bindings::GossipSource,
                        sender: u32, action: u32, code: Option<String>) {
        let mut ctx = GossipCtx::new(p, src);
        INSTANCE.with(|s| s.borrow_mut().on_gossip_select(&mut ctx, sender, action, code))
    }
    // ... one forwarder per event
}
export!(Shim);
```

Contexts are **pure SDK sugar — the WIT is untouched**. Exports still receive
`borrow<player>` plus params; the shim assembles the ctx. Other languages keep the
runtime-trap protection; the compile-time version is a Rust-first-class perk. Contexts also
make plugins **unit-testable**: the SDK ships a `MockCtx` so `do_boost` logic runs in
`cargo test` with no server.

`Default` constructs the singleton at instance start — which, per the threading decision,
means **once per map instance** (and once on the world instance, which hosts map-less events
and ships in tier 3).

### The three tiers of plugin state

| Tier | Lives in | Survives | Use for |
|---|---|---|---|
| Per-event locals | stack | the event | almost everything |
| Instance state (`&mut self` fields) | guest memory | between events, **per map instance only**; dies on reload, restart, strike-disable | caches, debounce, cheap counters you can afford to lose |
| Durable state (`sdk::state` over KV) | host, plugin-scoped | reload, restart; the only thing shared across instances | anything that matters |

The sharp edge is the middle tier: with instance-per-map, a field like `self.boost_count`
counts *per map*, silently. Two map instances (and `on_login` for a player who just arrived
on a fresh map) share nothing except KV. The SDK docs state this rule as: *if losing it
would be a bug, it goes in `sdk::state`.*

**Why the footgun exists — and how the SDK closes it.** Authors reach for `&mut self` even
when they need durability because raw KV is clunkier than a struct field (`load → unwrap_or_default
→ mutate → save`). The fix is ergonomic, not just a doc warning: a typed `Persisted<T>` handle
makes the durable tier feel like a field.

```rust
// plugin-scoped + durable; keyed by whatever you like (here, player guid).
// Free function, NOT on ctx — durable state is plugin-scoped, so it stays
// free like host::log (see "Event-scoped vs plugin-scoped").
let boosted = sdk::state::persisted::<BoostRecord>(&key(p));

boosted.get();                              // -> Option<BoostRecord> (None if never written)
boosted.get_or_default();                   // -> BoostRecord  (T: Default)
boosted.update(|r| r.bis_role_taken = Some(role)); // load-modify-save, ONE host call
boosted.set(rec);                           // overwrite
boosted.clear();                            // delete
```

When the durable thing is this cheap to use, the only reason left to put state in `&mut self`
is a genuinely-ephemeral per-map cache — which is exactly what the middle tier is *for*. The
footgun stops being a discipline problem ("remember the rule") and becomes a "you wouldn't
bother" problem. Backstop: an SDK clippy lint flags accumulating non-`Copy` `&mut self` fields
(the shape of state that usually wants to be durable). `Persisted<T>` is sugar over the
`kv-get`/`kv-set`/`kv-delete` host calls and the protobuf-style evolution rules (decision 15)
apply to `T`.

Note: `borrow<player>` surfaces as `&Player` in the Rust guest — the code reads like normal
Rust. Other languages get a class/struct with methods via their respective bindgens; nothing
at the boundary is Rust-specific.

### Extension traits replace monkey-patching

```rust
trait PlayerExt {
    fn main_faction(&self) -> Team;
    fn show_main_menu(&self, src: &GossipSource);
    fn attune(&self);
}

impl PlayerExt for Player {
    fn main_faction(&self) -> Team {
        match Faction::from(self.get_faction()) {
            Faction::Human | Faction::Dwarf
            | Faction::NightElf | Faction::Gnome => Team::Alliance,
            _ => Team::Horde,
        }
    }
    // ...
}
```

### Expansion data behind feature flags, with inheritance

Expansion data is selected at **compile time** via Cargo features — one component artifact
per expansion. No point bloating a vanilla component with wotlk tables: dead-code elimination
strips everything unused from the `.wasm`, `exp()` is a plain `&'static` with no `OnceLock`,
and expansion-specific concepts (Death Knight handling, quivers, riding data) can be `cfg`'d
out entirely instead of carried as `Option`s.

The Lua data files **inherit**: wotlk merges tbc which merges vanilla, because most data
stays valid across expansions — only some fields (BiS lists, max level, main city,
attunements) are replaced wholesale. This maps onto **additive** features:

```toml
[features]
default = ["vanilla"]
vanilla = []
tbc = ["vanilla"]
wotlk = ["tbc"]
```

With additive features, `cfg_select!` (Rust 1.95+, first true predicate wins) ordered
**highest tier first** is the entire selection mechanism:

```rust
mod vanilla;                     // always present: it's the base layer
#[cfg(feature = "tbc")]   mod tbc;
#[cfg(feature = "wotlk")] mod wotlk;

cfg_select! {
    feature = "wotlk"   => { use wotlk   as expansion; }
    feature = "tbc"     => { use tbc     as expansion; }
    _                   => { use vanilla as expansion; }
}

const fn exp() -> &'static ExpansionData { &expansion::DATA }
```

#### Modeling the Lua `Merge` in static Rust

**Appended flat lists** (`CommonRep`, `CommonSpells`): a layered slice type, mirroring the
Lua merge structure one-to-one with zero allocation:

```rust
pub struct Layered<T: 'static>(pub &'static [&'static [T]]);

impl<T: Copy> Layered<T> {
    pub fn iter(&self) -> impl Iterator<Item = T> + '_ {
        self.0.iter().flat_map(|s| s.iter().copied())
    }
}

// wotlk.rs
use super::tbc as prev;

const ADDED_REP: &[u32] = &[1106, 1098, 1090 /* ... */];

pub const COMMON_REP: Layered<u32> =
    Layered(&[vanilla::COMMON_REP_BASE, ADDED_REP]);
```

**Keyed tables** (`ClassSpells`, `ClassQuests`): lookup functions that **fall back to the
previous expansion**:

```rust
// wotlk.rs
pub fn class_spells(class: Class) -> Layered<u32> {
    match class {
        Class::DeathKnight => Layered(&[DK_SPELLS]),
        _ => prev::class_spells(class),   // inherit tbc → vanilla chain
    }
}
```

**Replaced wholesale** (`MAX_LEVEL`, `MAIN_CITY`, `ClassBiS`, attunements): plain consts/fns
in each expansion module. Data identical across expansions (`ProfessionSkills`) is defined
**once** in the base module and inherited.

```rust
pub struct ExpansionData {
    pub max_level: u32,
    pub max_skill: u16,
    pub best_bag: u32,
    pub best_quiver: Option<u32>,
    pub common_spells: Layered<u32>,
    pub common_rep: Layered<u32>,
    pub class_spells: fn(Class) -> Layered<u32>,
    pub class_quests: fn(Class) -> Layered<u32>,
    pub class_bis: fn(Class) -> &'static [BisSet],
    pub attune_quests: fn(Team) -> &'static [u32],
    pub attune_items: &'static [u32],
    // ...
}

pub struct BisSet {
    pub name: &'static str,
    pub items: &'static [(Slot, u32)],
}
```

Build per expansion:

```sh
cargo build --target wasm32-wasip2 --release --no-default-features --features wotlk
```

Keep `get-core-expansion` as an **init-time assertion**: a wotlk-built component loaded on a
vanilla core should fail loudly in `init()`, not misbehave at runtime.

```rust
fn init() {
    let core = host::get_core_expansion();
    assert!(expansion::SUPPORTED.contains(&core),
        "plugin supports expansions {:?} but core reports {core}",
        expansion::SUPPORTED);
    // ... register events
}
```

A `Slot` enum makes `{ Head, 13404 }` typos a compile error. Translating existing Lua data
files is mechanical (a one-off conversion script).

## Plugin lifecycle: install / upgrade / uninstall

Plugins that add content (the boost NPC, its spawn, gossip menus, custom tables) need
world-DB changes at install time and clean removal at uninstall. Guiding principles:

1. **No raw SQL by default.** A sandboxed plugin that can run arbitrary SQL isn't sandboxed.
   Structured installer APIs cover the common *install* cases; raw SQL is a capability-gated
   escape hatch (`raw-sql` manifest + admin grant), and the gate extends to runtime
   (`ElunaQuery` parity) under the same grant. The common *runtime* "store and query my own
   data" case never touches that gate — it is served ungated and ergonomically by `Persisted<T>`
   over the KV store (see [The three tiers of plugin state](#the-three-tiers-of-plugin-state)).
   A structured query-builder over plugin-owned tables is **out of scope** (not deferred):
   Eluna has no such feature — it offers raw SQL, which we provide (gated) — so inventing a
   query DSL is a net-new convenience with no precedent and no caller, declined rather than
   shipped. (Ungated-raw-SQL-scoped-to-own-tables is separately **rejected** — having the host
   parse SQL to prove it only touches `plugin_<name>_*` is SQL-parsing-for-security, a footgun.)
   Net result, better than Eluna's implicit full DB access: custom data is free, arbitrary SQL
   is a deliberate grant — but every Eluna DB capability is present.
2. **Uninstall is driven by a host-side ownership ledger, not plugin code.** Everything
   created through the installer is recorded under the plugin's id; uninstall deletes owned
   resources in reverse creation order. This works even when the plugin binary is broken or
   deleted — which is exactly when you most need uninstall to work.
3. **Idempotent by construction.** Creation is keyed by `(plugin-id, logical-name)`, so
   `on-install` is safely re-runnable and plugins get stable handles (`"boost-npc"`) instead
   of hardcoded entry ids.

### Where plugin data lives

Plugin-authored rows do **not** go into the `vanilla` content schema. The world content
schemas are regenerated by `dbtool schema` and repopulated by the value-mapper import from
classic-db; mixing mod data into them would put faithful-port data and user content in the
same bucket and make every reimport a merge.

Instead, **a dedicated `plugins` Postgres schema** holds plugin-authored rows
(creature_template, spawns, gossip menus), the ownership ledger, and the KV store. The world
loader does a **`UNION`** over `vanilla` (content) + `plugins` at load time. Re-running `dbtool
import`/`schema` rebuilds `vanilla` and never touches plugin data.

Plugin ids are drawn from **host-reserved ranges per id-kind, carved above classic-db's id
space**, so a plugin id can never collide with a content-DB id or with another plugin. On
uninstall, allocated ids are **tombstoned, not recycled** — reusing a freed creature entry
for a different plugin would resurrect stale references (character inventories, mail, auction
rows can outlive the plugin that created the item).

### WIT additions

```wit
interface lifecycle {
  use game-types.{position};

  /// Typed core fields + host baseline defaults + validated escape
  /// hatch. The real creature_template is ~90 columns and PER-CORE —
  /// mirroring it into WIT would make the contract hostage to every
  /// schema change. Instead: the fields plugins actually mean are
  /// typed; the host fills the rest from a "harmless friendly NPC"
  /// baseline; the long tail goes through overrides, validated against
  /// the live core's schema at install — unknown column or failed
  /// sanity check (e.g. min-dmg > max-dmg) is install-error::invalid,
  /// loudly, instead of a silently wrong row.
  record creature-template {
    name: string,
    subname: option<string>,
    min-level: u32,
    max-level: u32,
    display-id: u32,
    faction: u32,
    npc-flags: u32,
    unit-flags: u32,
    scale: f32,
    equipment-template-id: option<u32>,
    overrides: list<tuple<string, sql-value>>,
  }

  enum install-error { conflict, denied, database, invalid }

  /// Kinds of host-allocated identifiers a plugin can own.
  enum id-kind {
    creature-entry,
    gossip-menu,
    game-object-entry,
    // item-entry: DEFERRED, where it returns as a validation rule
    // (templates must reference existing client ItemDisplayInfo ids)
  }

  /// Typed SQL parameters — the host binds these properly; plugins
  /// never string-format values into queries. blob covers binary data.
  variant sql-value {
    null,
    int(s64),
    uint(u64),
    float(f64),
    text(string),
    blob(list<u8>),
  }

  /// Only valid during on-install / on-uninstall (passed as borrow).
  /// Conceptually this IS the db/world handle: the guest holds an
  /// opaque handle, every method executes on the host where the real
  /// connection pool lives. Everything created through it lands in the
  /// host's ownership ledger under this plugin's id, in the `plugins`
  /// schema.
  resource installer {
    allocate-id: func(kind: id-kind, logical-name: string) -> result<u32, install-error>;

    /// DECLARATIVE: install is a ledger diff. Declared resources are
    /// created or overwritten; ledger resources NOT re-declared during
    /// this install run are swept (deleted) at the end. Owned rows
    /// belong to the plugin — admin hand-edits are clobbered by design.
    define-creature-template:
      func(logical-name: string, tpl: creature-template) -> result<u32, install-error>;

    spawn-creature:
      func(logical-name: string, entry: u32, pos: position) -> result<u64, install-error>;

    /// Table name is namespaced by the host (e.g. plugin_boost_<name>);
    /// returns the real name. Dropped automatically on uninstall.
    create-table:
      func(logical-name: string, ddl: string) -> result<string, install-error>;

    /// Capability-gated: requires `raw-sql` in the plugin manifest and
    /// admin approval. The host CANNOT auto-revert these — pair every
    /// use with cleanup in on-uninstall. Returns affected row count.
    execute-sql:
      func(query: string, params: list<sql-value>) -> result<u64, install-error>;

    /// Capability-gated read, mainly for migrations.
    query-sql:
      func(query: string, params: list<sql-value>)
        -> result<list<list<sql-value>>, install-error>;
  }
}

// added to interface events:
on-install:   func(ctx: borrow<installer>, from-version: option<string>) -> result<_, string>;
on-uninstall: func(ctx: borrow<installer>) -> result<_, string>;

// in interface host (runtime, outside install):
lookup-id: func(kind: id-kind, logical-name: string) -> option<u32>;
```

`from-version` doubles as the upgrade hook: `none` means fresh install, `some("0.1.0")`
means migrate. The idempotent creation calls make most upgrades a no-op re-run;
version-specific migration logic goes behind a match on the version.

### Control plane

The servers are **headless daemons** (AGENTS.md non-negotiable 6): no in-process console,
stdin unread, all runtime control out-of-band. The plugin control plane respects that:

- **Install / uninstall / enable-disable / capability-grant** go through the **out-of-band
  REST/gRPC admin API + CLI.** This works with no GM online and is the correct place for
  security-sensitive capability grants. A *manifest* is a self-asserted request;
  *capabilities* are grants recorded at install through this channel.
- **Reload** is additionally available as an in-game `.plugin reload <name>` **GM chat
  command** (wire-driven from a logged-in GM — *not* the banned in-process console) and a
  **dev-mode directory watcher**, so the save→swap→test dev loop stays fast.

### Host flow

```
install (via REST/gRPC admin API):
  begin DB transaction (plugins schema)
  instantiate component, push installer handle
  call on-install(ctx, from-version)
  ledger rows written inside the same transaction
  trap or Err → rollback, plugin not activated
  ok → record (plugin-id, version, content-hash) in plugin_registry, commit

every server start:
  instantiate, call init()        — registrations only, NO db writes

reload (GM command, REST/gRPC, or dev-mode file watch):
  compile + validate new component OFF-THREAD   — world keeps ticking
  validation fails → keep old instance running, report error
  wait for a tick boundary (never swap mid-dispatch)
  call init() on the NEW instance → build new registration set
  atomically swap {instance, registrations}; drop old instance entirely
  on-install is NOT re-run — DB state persists; lookup-id resolves the
  same ids the previous build allocated

uninstall (via REST/gRPC admin API):
  call on-uninstall(ctx)          — best-effort custom cleanup
                                    (mainly reverting raw-sql effects);
                                    a trap here does not block uninstall
  host deletes ledger resources in reverse creation order
  drop namespaced tables, remove registry row — transactional
```

The transactional install means a plugin that traps halfway through `on-install` leaves
nothing behind. The ledger-driven uninstall means the only thing a plugin can leak is what
it did through the raw-SQL escape hatch — the argument for keeping that hatch rarely granted.

### Hot reload

Plugins MUST be hot reloadable after install — restart-to-test makes plugin development
hell. The component model makes this nearly free: each plugin owns its `Store`, so reload is
"instantiate new, swap, drop old" with no `dlopen` hazards, no leaked TLS, no stale-vtable UB
that native `.so` plugins suffer.

**A failed reload is zero-downtime.** Compilation and validation of the new component happen
off-thread while the old instance keeps serving events. Only a validated instance gets
swapped in, at a tick boundary, never mid-dispatch.

**Guest state does not survive reload — by design.** The new instance gets fresh linear
memory. Anything that must survive a reload (or a server restart — same thing from the
plugin's perspective) goes through the host-side, plugin-scoped KV store, which lives in the
`plugins` schema:

```wit
// in interface host:
kv-get: func(key: string) -> option<list<u8>>;
kv-set: func(key: string, value: list<u8>);
kv-delete: func(key: string);
```

Plugin-scoped (no cross-plugin reads), persisted by the host with a **single serialized
writer** and concurrent reads, recorded in the ledger (purge-uninstall drops it).

**Reload is the boot path, not the install path.** `init()` runs and registrations are
rebuilt; `on-install` is skipped. Stable ids via `lookup-id(kind, logical-name)` are what
make this safe — the recompiled plugin resolves "boost-npc" to the same entry the DB already
has. A player with the gossip menu open across a reload is fine: menu ids and sender/action
codes are stable data, and the select event simply dispatches into the new instance.

### Spawns prerequisite

The installer's `spawn-creature`, the declarative sweep, and the hot-reload NPC dev loop all
require **hot-add / hot-remove of spawns into loaded grids**. This is a faithful CMaNGOS
capability (`.npc add` / `.npc delete` mutate loaded grids live), and — confirmed in Iteration
2 — it **already exists today**, synchronously: `Map::add` / `Map::remove`
(`crates/world-core/src/maps.rs`) insert/remove an entity into the spatial-indexed grid and
refresh nearby observers, driven by the `GmCommand::Npc(Add/Delete)` handlers in
`crates/world-core/src/world.rs`. So this is **not** future work the mod layer must wait for —
the installer simply **reuses** that path. Unloaded grids: the DB row materializes on grid load.

## Bidirectional hooks: modifiers and gates

Most hooks are notifications. Some have to answer back — a plugin that implements a *ruleset* must be
able to change what a reward is worth and to refuse an action outright. Two shapes exist:

- **Amount modifiers** return the value to use: `on-give-xp`, `on-modify-money`,
  `on-modify-skill-gain`, `on-modify-reputation`, `on-modify-honor`. Each carries a *reason* enum
  (`xp-source`, `money-source`, …) so a plugin can scale one category without touching another. Several
  subscribers **chain in load order**: each sees the previous one's result, so two plugins that each
  double an award produce 4x rather than one silently winning. A trapping plugin leaves the running
  amount untouched — an amount has no "deny", and zeroing a player's reward because a plugin is broken
  is a worse failure than ignoring the plugin.
- **Gates** return a verdict: `on-can-trade`, `on-can-send-mail`, `on-can-take-mail-item`,
  `on-can-auction`, `on-can-resurrect`, `on-addon-message`, plus the pre-existing `on-can-use-item` and
  the chat hooks. These **AND-combine** as the older bool hooks always did, and a trap counts as a
  refusal (a broken plugin must not silently allow a gated action). `on-addon-message` inverts the
  polarity — `false` means "I consumed this" — so there a trap must *not* consume, or a broken plugin
  would swallow a whole addon protocol and look like a dead one.

### Why a value-returning hook cannot fire from where the value is computed

The shuttle is a **move**: `PluginCtx::shuttle_in` takes `MapState` by value, and the guest call needs
it in the plugin's wasmtime store for the duration. So a hook can only be fired where the map state is
*owned*, which in this codebase is exactly three places in `run_map`: a `MapCommand` arm, the
once-per-iteration drain, and the tick boundaries. Every reward site and every opcode handler is a
`&mut self` method or a free function over `&mut MapState` — a borrow, not ownership — and therefore
cannot call a guest at all. That constraint, not preference, is what shapes the four mechanisms:

| Mechanism | What it is | Used for |
|---|---|---|
| **Arm gate** | Fire in the `MapCommand` arm, before the handler; on `false` send the refusal the handler would have sent | every veto: trade, mail, auction, resurrect, the inbound addon frame |
| **Deferred reward** | The deep site queues the computed amount on `PendingReward` and returns; the loop drains it *before* the notification queue, fires the modifier, and calls the matching `apply_*` | kill XP, loot coin, skill gains, on-kill reputation, honor |
| **Pre-resolved parameter** | Compute the value in the arm with a pure function, fire the hook, pass the decided value into the handler | quest turn-in XP + money, whose amounts also go into the completion panel |
| **Self-command re-entry** | A deep site that needs a gate sends itself a `MapCommand` so it lands in an arm | the three revive paths that are not opcode handlers: battleground spirit guide, dungeon entrance, GM `.revive` |

### What deferring costs, and why it is safe anyway

A deferred reward lands one loop iteration later — same tick, ahead of any other command — so its
packets now follow the rest of the triggering event's packets instead of interleaving. And `apply_*`
re-reads the player, so a player who died or left the map in between silently loses the reward.

Both are acceptable only because **nothing is ever deferred unless a plugin subscribes**. `RewardHooks`
is a bitmask built at plugin load (and refreshed on reload) and cached on `MapData`, so a deep site
costs one bool test and a branch — `try_skill_up` runs per melee swing — and with no modifier plugin
loaded the reward path is exactly what it was before any of this existed. That is the whole safety
argument for deferring a reward at all.

Two invariants keep the queue honest: entries carry **deltas, never targets** (a skill *gain*, not a
resulting value), so the apply re-reads current state; and the apply half is a separate function the
gate does not re-enter, so a hook can never fire twice for one reward.

## Scaling to Eluna parity

The target API surface is Eluna's: ~22 classes (Player, Creature, Unit, GameObject, Item,
Map, Group, Guild, Quest, Aura, Spell, BattleGround, Vehicle, WorldPacket, ...) with an
explicit inheritance hierarchy — Player and Creature both inherit Object → WorldObject →
Unit; Item inherits Object. Reference: https://elunaluaengine.github.io/

### The hierarchy problem — and the IDL

WIT resources have no inheritance, and the hierarchy is load-bearing: Player and Creature
share the entire Unit surface (health, auras, casting, movement — hundreds of methods).
Hand-flattening that across every concrete resource, and keeping `@since`/scope consistent as
the surface grows, is untenable.

**Decision: the contract is generated from an IDL.** A source IDL is the single source of
truth for the hierarchy, per-method `@since` versions, event scopes (`map | world`), and
per-event/method docs. The **WIT, the SDK trait surface, and the reference docs are all
generated artifacts** — each concrete resource carries its full flattened method set,
exactly how Eluna's own docs present it ("Player inherits all methods from Object,
WorldObject, Unit"). The host implements via shared Rust traits either way, so flattening
costs nothing host-side.

**IDL form (resolved — Iteration 2):** a **plain Rust declarative data model**, walked by an
`xtask` generator that emits `wit/` + SDK + docs. Not a proc-macro DSL (you would build and
debug a grammar for a contract you already control, and macro errors are opaque to the SDK
maintainer) and not `syn`-parsing real Rust traits (parsing Rust to re-emit Rust/WIT is the
most fragile option and couples the generator to surface syntax). The model is just data:

```rust
struct Class { name: &'static str, parent: Option<&'static Class>, methods: &'static [Method] }
struct Method { name: &'static str, since: Expansion, scope: Scope, params: &'static [IdlType], ret: IdlType }

// the only real design work: a type model that lowers to BOTH WIT and Rust
enum IdlType {
    U8, U16, U32, U64, S32, F32, Bool, Str,
    Resource(&'static str),          // -> WIT `own<r>` / Rust handle
    Borrow(&'static str),            // -> WIT `borrow<r>` / Rust &Handle
    Option(&'static IdlType),
    Result(&'static IdlType, &'static IdlType),
    List(&'static IdlType),
    Tuple(&'static [IdlType]),
    Record(&'static str),            // named record defined elsewhere in the model
}
```

The generator flattens each `Class` down its `parent` chain (so `Player` carries the full
`Unit` surface, exactly how Eluna's docs present it) and stamps `@since`/scope onto every
method. This is the least-powerful tool that fits and matches how the project already does
build-time codegen. **Design the type model against the *whole* Eluna surface from the start**
— the Unit inheritance hierarchy, `list`/`result`/`option`, resource handles and borrows — not
just Player's needs, even though the surface is *wired and shipped* tier-by-tier (see
[Rollout tiers](#rollout-tiers)). `IdlType` and `Class`/`Method` will still flex as later
classes land (you can't foresee every signature against one resource), but that is refinement
of a model built for the full surface — not "model Player now, discover the rest later."

The rejected alternative is **upcast handles** (`resource unit` carries the shared surface;
`player.as-unit()` returns a second handle): a smaller contract, but every shared call in
every guest language reads `p.as_unit().get_health()`, and SDK trait sugar would fix only
Rust.

### Rollout tiers

**These tiers are the implementer's *build order*, not the shipped product's scope.** The
target — and the requirement — is the full Eluna-class surface; that completeness is *why* the
IDL generator is built up front (a known requirement, not speculation). The plugin API is **not
"released to plugin developers" until the surface covers the real use cases.** A partial surface
is for internal de-risking and dogfooding only: you cannot honestly tell an author "build your
mod" against Player-only, because the things people actually write — creature AI, custom
bosses — live at tier 2+. Nothing in the Eluna surface is dropped along the way: the
`on-any-command` catch-all is built (gated), and the only genuinely-absent thing is the
non-Eluna SQL query-builder (out of scope, never in the target). YAGNI never applies to the
class surface whose completeness is the entire point of replacing Eluna; it only ever rules out
inventing *new* non-Eluna machinery.

1. **First slice (de-risking, not a release):** Player, Item, gossip, lifecycle — the boost
   plugin's surface. Exists to prove the shuttle round-trip and the IDL→WIT→SDK pipeline
   end-to-end. Not yet usable for real mods.
2. **Unit core + Creature:** flattened Unit surface, creature AI hooks ("give life to
   creatures with new AI" is Eluna's marquee use case), GameObject. **This is the first tier
   that's genuinely useful to authors** — the minimum bar for a public release.
3. **Map, Group, Guild, Quest, Aura/Spell** — mostly read surfaces plus a handful of hooks
   each.
4. **BattleGround, Vehicle, WorldPacket** — see below. Parity is reached here.

### Special cases

- **Runtime DB access (`ElunaQuery` parity):** Eluna scripts can run arbitrary queries at any
  time, not just install. Parity means extending the `raw-sql` manifest capability to runtime
  — same gate, same admin grant, same "host cannot revert this" caveat.
- **`WorldPacket` hooks** are simultaneously the most powerful surface (raw client traffic)
  and the highest-frequency — capability-gated AND the strongest case for
  registration-gated dispatch in the whole API.
- **`Vehicle` is wotlk-only** — the first expansion-conditional API. Policy: uniform WIT,
  methods return `result<_, unsupported>` on cores without the feature; the manifest's
  expansion range already tells the host what a plugin expects. No per-expansion contracts.

## Design notes

### No callbacks across the boundary — and that's fine

Registration is by variant + fixed export names. A single plugin component can still contain
many internal handlers and fan out inside (exactly like an Eluna file registering multiple
functions); the boundary only sees one set of exports. Host-level registration controls which
event *kinds* cross the boundary at all.

### Registration: derived, not written

Could the host skip registration and just call every plugin's exports, since defaults make
that safe? Mechanically yes — and for low-frequency events it would even be cheap. It stays
for three reasons:

1. **Keyed routing isn't an optimization.** `creature-gossip(entry)` means "route gossip *for
   this NPC* to me," and `command("boost")` means "route `/boost` to me." Blanket dispatch
   would call every plugin for every vendor click in Orgrimmar — or every plugin for every `/`
   command anyone types — and make each one filter: wrong routing, not just overhead. (Commands
   were the one place the original design leaked blanket dispatch — a flat `on-command` that
   each plugin filtered with a `match`. Iteration 2 keyed them by verb, restoring consistency.)
2. **High-frequency events make blanket dispatch real money.** Eluna parity eventually means
   `on-damage` / `on-spell-cast` / `on-update` at thousands of events/sec; the per-call cost
   is arg lowering (string copies into each guest memory, handle push/delete per resource
   table), not just the trampoline.
3. **Three resolved decisions operate on the registration set** — version-gated dispatch,
   deterministic ordering, and strike-disable all read or mutate it.

The *authored* register list was redundant, though: implementing a method is the declaration
of interest. The `#[plugin]` attribute macro reads the impl block and derives the
registrations; authors write ids only for keyed events (`#[command("verb")]`, gossip ids). The
chain is compiler-checked: a typo'd handler name is E0407 before the macro runs. (One edge:
attribute macros run before inner-macro expansion, so handler methods generated by a
`macro_rules!` *inside* the `#[plugin]` block are invisible to derivation — write handlers as
plain `fn`s.)

### Conflict semantics: keyed routes vs broadcast events

Two dispatch shapes, two conflict rules — make them explicit so authors and admins know what
happens when plugins collide:

- **Keyed routes** (`command(verb)`, `creature-gossip(entry)`, `player-gossip(menu)`) are
  **exclusive ownership.** A given verb / NPC / menu routes to exactly one plugin. Two plugins
  registering the same key is an **install/registration-time error**, surfaced to the admin —
  not a silent first-wins (Eluna's footgun, where every script sees every command). This is
  what makes `/boost` unambiguous and command discoverability meaningful.
- **Broadcast events** (`on-login`, `on-profession-learned`, future `on-damage`, …) run **all**
  registered plugins, results AND-combined (a `false` suppresses the core/native default, never
  another plugin), in **deterministic install order** (decision 6). Collisions here are normal
  and intended — multiple plugins legitimately react to a login.

### Batched value APIs over chatty stateful protocols

`GossipClearMenu` → N× `GossipMenuAddItem` → `GossipSendMenu` is mutable builder state on the
player across the boundary. Replace it with one `send-gossip-menu(items: list<gossip-item>)`
call: one lowering, and the clear/add/send invariant becomes unrepresentable. Same reasoning
for `finish-quests(list<u32>)`: the batch API lets the host implement the
has/add/complete/can-reward/reward dance **atomically in one place**. Keep granular methods
too; batch methods are conveniences.

Atomicity is also the **fuel-safety** argument (Iteration 2). A multi-step effect built from N
granular calls (`set_level`, then bags, then reps, then spells…) can be interrupted by fuel
exhaustion mid-sequence, leaving a half-applied state (a half-boosted player) *and* costing the
plugin a strike — a nasty pairing. A single host-atomic batch call can't be interrupted partway,
so the SDK steers multi-step effects toward batch APIs (the `do_boost` worked example follows
reads-then-writes and leans on them). This does not change the partial-mutation-on-trap policy
for the granular path (decision 5) — full transactionality is rejected because snapshotting
`MapState` to roll back fights the shuttle's mutate-in-place design for a case (guest trap) that
is a bug, not a flow.

### Owned item handles and staleness

Items returned from host methods are owned handles backed by GUID. Scripts do things like
remove an item and keep going — with GUID-backed handles, a method on a deleted item just
fails its lookup. Those paths return `option`/`result` rather than trapping.
Dangling-handle-tolerant by construction.

### Re-entrancy

Guest-internal chaining (a select handler calling the hello handler) is fine. But a guest
calling a host function that **synchronously fires another event back into the same component
instance** hits the component model's re-entrancy restriction and traps. Host APIs that
trigger gameplay (open menu, teleport) are plain calls or fire-and-forget commands processed
after the callback — never synchronous event re-dispatch.

The shuttle model makes this natural: `send-gossip-menu` from inside `on-gossip-select`
operates on the shuttled `MapState` and *queues* output (a packet to send, an entry in the
send queue) — it does not re-enter dispatch. And because the bridge moves state instead of
holding a lock across the script call, there is no lock to deadlock on (the failure mode the
seed doc warned about under an `Arc<RwLock>` design).

### No busy-wait sleeps

Under fuel/epoch limits, a busy-wait loop burns the plugin's budget or gets it killed. "Do X
in 5 seconds" is a host API (`schedule: func(delay-ms: u64, token: u32)` that later invokes a
guest export), routed through the host's event loop.

### Performance

- Component calls in wasmtime are fast (sub-microsecond); resource methods are guest→host
  trampolines with no serialization for scalars.
- For genuinely hot events (per-tick), pass a snapshot `record` (level, class, position)
  alongside the borrow so cheap reads don't round-trip; reserve the resource for mutation and
  expensive/lazy accessors.

## Resolved design decisions

Outcome of the design review and the in-tree design passes (ADR 0007, including the Iteration 2
DX pass). Where earlier prose conflicts with this section, this section wins. Items carrying an
**(it2)** note were augmented or superseded by Iteration 2.

**Nothing in the Eluna parity surface is deferred.** Per the project's full-port doctrine, a
feature Eluna exposes is *missing or done* — never "deferred because it seems niche." Every
event and class Eluna offers is committed. What looks like "deferred" below is always one of
three things, none of which drops a parity feature:

- **Scheduled** — built in a later tier (the world instance, out-of-event/cross-player access).
  This is *build order only* (see [Rollout tiers](#rollout-tiers)), a commitment, not a maybe.
- **Capability-gated** — built, but admin-granted because the surface is security-sensitive
  (raw SQL, the `on-any-command` catch-all, `WorldPacket`). Gated ≠ omitted; the plugin gets it
  once the capability is granted.
- **Mechanical** — `teleport` is "deferred" = enqueued and applied after the callback. Execution
  timing, not scope.

The only things genuinely absent are ideas **Eluna never had** (e.g. a structured SQL
query-builder over plugin tables — Eluna offers raw SQL, which we provide, gated). Those are
**out of scope**, not deferred: you cannot defer what was never in the target.

1. **Host↔world bridge: shuttle.** (it2) The plugin-reachable slice of `MapTask` is
   consolidated into a movable `MapState`, shuttled into the Store's data for the dispatch
   window and moved back after (even on trap). No `Arc<Mutex>`, no `unsafe`. Supersedes the seed
   doc's `Arc<RwLock>` `WorldHandle`. Rejected: scoped `NonNull` — Eluna's C++ way; its aliasing
   argument is Miri-adjacent (the sharper objection) *and* it breaks the unsafe rule — and
   command-queue+snapshot for *all* access (can't serve arbitrary reads). **it2:** the
   plugin-reachable *operations* live **on `MapState`**, with `MapTask` methods delegating, so
   native content and WASM mods share one implementation; `MapState` ≈ all owned mutable fields,
   grown tier-by-tier. See [Host side](#host-side-wasmtime).
2. **Threading:** **instance per map**, plus a **world instance** for map-less events. `init()`
   runs per instance and MUST be pure registration. Every event in the contract documents its
   scope (`map | world`). The world instance is a **scheduled** capability, not speculative:
   Eluna's world-scoped event classes — **Guild events, server lifecycle/tick, mail** — require
   it, and they are in the parity target (Guild/Group land in tier 3; see
   [Rollout tiers](#rollout-tiers)). The map-scoped core simply ships first.
3. **Event scope:** player-attached events (login, command, profession) are **map-scoped** —
   dispatched on the instance that owns the player, where the shuttle is coherent. The world
   instance hosts the genuinely map-less events (guild, mail, server-tick). It is sequenced
   *after* the map-scoped core (build order), **not** "earned by" some hypothetical first
   map-less event — those events are a known requirement, so the world instance is a commitment.
   Supersedes the seed doc's "world-scoped `on_login`."
4. **Native coexistence:** WASM plugins are a **parallel** registry at the same hook sites as
   native `content` (ScriptDevAI) scripts; **native runs first**, plugins run after and may
   suppress via the AND-combinator. Native keeps its direct `&mut MapTask` ctx; WASM gets the
   shuttle + isolation. No unified dispatch trait.
5. **Mutation model:** (it2) a trap mid-event leaves **partial mutations**, documented loudly
   (Eluna-equivalent). SDK convention: reads-then-writes; **prefer host-atomic batch APIs** —
   it2 sharpens this to a fuel-safety rule: a multi-step effect from N granular calls can be
   cut off by fuel exhaustion mid-sequence (half-boosted player + a strike), a single batch call
   can't. The shuttle's move-back runs on trap via a drop guard. Full transactionality rejected
   (snapshotting `MapState` fights mutate-in-place for a bug-only case).
6. **Multi-plugin combinator:** (it2) two shapes. **Broadcast events** (`on-login`, …) run
   **all** registered plugins, **AND** the results (`false` = suppress core/native default,
   never blocks other plugins), in deterministic install order. **Keyed routes** (`command(verb)`,
   gossip-by-entry/menu) are **exclusive ownership** — a duplicate registration is an
   install/registration-time **error**, not silent first-wins.
7. **Trap policy:** **N strikes → disable** (windowed), all instances of the plugin,
   persisted in the registry, admin re-enables. Fuel exhaustion counts as a strike. **Reload
   resets the counter** — protects the dev loop.
8. **Handle fallibility split:** item methods return `result` (the plugin can invalidate
   items mid-callback); player methods stay infallible because the dispatching map instance
   owns the player. Corollary: **`teleport` is deferred** — enqueued via the command queue,
   applied after the callback returns — or the player invariant breaks on cross-map transfer.
9. **Plugin data home:** a dedicated **`plugins` Postgres schema** + **reserved id ranges
   above classic-db's id space**; the world loader `UNION`-joins it with `vanilla`. Re-importing
   content never disturbs mods. Home for the ownership ledger and KV. Ids tombstoned (not
   recycled) on uninstall.
10. **Install semantics: declarative** (terraform-style). `define-*` APIs overwrite owned
    rows every install; install is a **ledger diff** — declared vs existing → create / update
    / **sweep undeclared**. Plugin-owned rows belong to the plugin; admin hand-edits get
    clobbered by design.
11. **Control plane (headless-consistent):** install / uninstall / enable-disable /
    capability-grant via the **REST/gRPC admin API + CLI**; **reload** additionally as a
    `.plugin reload` GM chat command and a dev-mode file watcher. No in-process console.
12. **Contract source-of-truth: an IDL with codegen.** (it2) A **Rust-defined** IDL owns the
    hierarchy, `@since`, scope, and docs; WIT + SDK + docs are generated. it2 resolves the
    *format* (the former Open Item): a **plain Rust declarative data model**
    (`Class`/`Method`/`IdlType`), not a proc-macro DSL or `syn`-parsed traits; the `IdlType`
    enum (lowers to both WIT and Rust) is the only real design work. Implemented host-side as
    registration-gated dispatch + dynamic export lookup keyed by each plugin's declared contract
    version (so the host only calls exports that provably exist).
13. **`on-command`: the `/` channel, name-keyed.** (it2) Plugin/player commands ride
    `/`-prefixed chat; `.` stays the GM pipeline. Distinct prefixes → zero shadowing; matches
    the CMaNGOS/Eluna convention. **it2 changes the dispatch shape:** commands are **keyed by
    verb** (`registration::command("boost")` + one `on-command(p, verb, args)` export), not a
    flat catch-all every plugin filters. Routing is exclusive (duplicate verb = install error),
    discoverable, and avoids N-way string-lowering. AND-combinator still applies to the owning
    plugin's result; no GM gate. **Confirmed against CMaNGOS+Eluna:** `/boost` / `/location`
    already reach the server-side script today, so the 1.12.1 client forwards unrecognized
    slash commands — a faithful-port call site, not a new one. Eluna's `OnCommand` is itself a
    catch-all, so for full parity a plugin can also subscribe to **`on-any-command`** to see
    commands it did *not* register (logging, interception, custom dispatchers). That is **built,
    capability-gated** (the surface is security-sensitive), **not deferred** — keyed-by-verb
    routing is the *ergonomic default layered on top* of parity (a custom grammar gets the verb +
    `args` tail, so `/myaddon foo bar` parses fine), not a replacement that lets us drop the
    catch-all.
14. **Spawns:** (it2) hot-add/hot-remove into loaded grids is reused from the faithful core
    (`.npc add`/`.npc delete`). it2 confirms this **already exists today** (`Map::add`/`remove`
    in `maps.rs`, driven by the `GmCommand::Npc` handlers) — not future work. Unloaded grids: DB
    row materializes on grid load.
15. **KV evolution:** (it2) protobuf principle — add fields, deprecate, never remove/reuse.
    Owned by the SDK over a tagged self-describing format with a CI-checkable compat helper
    (`assert_state_compat!(V1, V2)`); single serialized writer, concurrent reads. it2 surfaces
    the author API as the ergonomic **`Persisted<T>`** handle (`sdk::state::persisted::<T>(key)`
    → `.get()` / `.update()` / `.set()` / `.clear()`) so durable state feels like a field.
16. **Manifest:** wasm **custom section** (single-file distribution, read pre-instantiation).
    Manifest is a self-asserted *request*; capabilities are *grants* recorded at install.
    **Registry content-hash verified at every load**; admin-initiated reload updates the hash.
17. **Out-of-event / cross-player access: scheduled, not optional.** The in-event path (the
    event's own player) ships first; reaching a player *outside* the originating event — Eluna's
    global `GetPlayerByGUID`, and timed callbacks that act on a player — is a **known parity
    capability** sequenced later, not a maybe. The designed mechanism is
    enqueue-host-actions-by-guid (composes with handle lifetimes; "is the player online" never
    surfaces in plugin code), paired with the `schedule` API re-dispatching a guest export.
    Within-event access to *related* entities (group members, a gossip NPC) rides the relevant
    resource handle (Group/Creature) and is not gated by this.
18. **Expansion compatibility:** manifest declares a **supported range**; host checks core
    membership. Data-driven plugins are effectively single-tier; logic-only plugins declare
    ranges.

## Open items

- *None remain.* The former open item — **IDL format detail** — is **resolved** by Iteration 2: a Rust
  declarative data model (`Class`/`Method`/`IdlType`) walked by an `xtask`. The exact `IdlType`
  variants and `Class`/`Method` shape will still flex when Creature/Unit land (designed against
  Player today), but that is expected evolution of a settled approach, not an open fork. See
  [Scaling to Eluna parity](#scaling-to-eluna-parity) and decision 12.

(The earlier `/`-command client-forwarding question is closed — see decision 13: `/`-text
reaches Eluna's server-side handler in CMaNGOS today, so the client forwards it. Iteration 2
only changed the dispatch shape on that channel to name-keyed.)

## First step (when M7 begins)

The riskiest integration point is **the shuttle / `MapState` refactor** — how the
plugin-reachable slice of `MapTask` is carved out (operations moved onto `MapState`, `MapTask`
delegating) and moved into the Store given the existing ownership and tick structure. Prototype
that first, with:

1. A minimal `MapState` (Player slice only) carved out of `MapTask`, `MapTask` delegating —
   verify native `ScriptCtx` still works through `task.state` before any WASM is involved.
2. One **registered command** (`registration::command("ping")` → `on-command(p, verb, args)`),
   exercising the name-keyed routing path end to end.
3. One resource (`player`) with two methods (one read `get-level`, one write `set-level`).
4. Verify the shuttle round-trip (move in → mutate via host-fn → move back, **including the
   trap path** via the drop guard) against real world state during a live dispatch.

before generating the full Eluna-sized event surface from the IDL.
