# Playerbots Phase C — design note

**Goal (PLAYERBOTS.md Phase C):** drive each bot's behaviour tree synchronously inside its owning
map task on the ~200 ms bot interval, through a native `World` impl over the map's live `&mut`
state; per-bot scratch buffers. **Verify:** a trivial strategy ticks in-map and a bot performs one
observable action, with no extra task spawned per map. (Porting the *full* `World` surface by
subsystem is Phase D; Phase C implements only enough for one observable action.)

## The core constraint (decided 2026-06-19)

A4 made the whole AI `W: World + 'static` (487 sites) with **persistent** per-bot state
`BotState<W> { interface: W, trees: BotTrees<W> }`. The native `World` must read/write the map's
`&mut` state *during* the tick. A `'static` type cannot safely hold a per-tick `&mut Map`, and
storing a `&mut` in a `'static` type is — fundamentally — a raw pointer.

**Decision (user-approved): the scoped `unsafe` handle.** This is a sanctioned, narrow exception to
the workspace `unsafe_code = deny` rule, confined to **one audited block in
`playerbot-host`**. Rationale: it keeps A4 fully intact (trees persist, the `World` impl inlines,
zero per-tick allocation — the D9 goal), and it mirrors how CMaNGOS/PlayerBots tick bots in-process. The
rejected alternatives were (B) dropping `'static` and rebuilding the trees every tick (large AI
churn + per-tick allocation, fights D9) and (C) reverting A4 to `&mut dyn World` (loses the
inlining win across the whole AI).

## Tick surface

### `MapAccess` seam (world-core)

`world-core` defines a `MapAccess` trait — the coarse, bot-relevant operations the native `World`
needs (resolve a guid to a unit, read unit fields, move/cast/chat through the map's existing
internal apply-methods, spatial query, nav reachability, the `WorldHandle` for cross-map social).
`MapTask` (`world.rs`) implements it. The trait keeps `MapTask`'s internals private and gives the
host a stable, narrow surface; the AI→`World` calls still inline (generic `W`), and the only
indirection is this one coarse world-core↔host boundary.

### `BotHost` hook (world-core)

The A6 `BotHost` trait's `tick` gains the map handle:

```rust
pub trait BotHost: Send {
    /// Tick every bot this host owns on its map, once per bot-AI interval.
    fn tick_bots(&mut self, map: &mut dyn MapAccess, now_ms: u64);
    /// A bot `Player` entered/left this map (so the host knows which guids to tick).
    fn bot_entered(&mut self, guid: UnitHandle);
    fn bot_left(&mut self, guid: UnitHandle);
}
```

`BotHost` is **per-map**, created by a factory injected at `world::spawn` (the `content::registry`
pattern, "one arg over"): `Option<Arc<dyn BotHostFactory>>`, where `BotHostFactory::create(map_id,
instance_id) -> Box<dyn BotHost>`. Each `MapTask` holds `Option<Box<dyn BotHost>>`, so per-bot
state is thread-local to the map task — no cross-map locking. `run_map`'s interval branch calls
`host.tick_bots(self, now)` on the bot-AI interval (default ~200 ms, separate from the world tick).
Feature-gated: with `playerbots` off, `MapTask` has no host field and `run_map` no call.

### Native `World` (playerbot-host)

```rust
struct NativeWorld { map: NonNull<dyn MapAccess>, bot: UnitHandle, /* ... */ }
```

`NativeWorld` is `'static` (satisfies A4). `tick_bots` receives `map: &mut dyn MapAccess` **safely**
(a normal borrow for the tick's duration); the host **erases its lifetime** into the `NonNull` only
for the scope of one bot tick:

```rust
// SAFETY: `map` is borrowed `&mut` for the whole of `tick_bots`, the bot tick is
// synchronous and re-entrancy-free, and the map task is single-threaded — so the
// pointer is valid and uniquely-aliased for every `World` call made during the tick,
// and is never read after `tick_bots` returns.
```

The host stores each owned bot's persistent `BotState` (`'static`, owned) and a reusable scratch
buffer (D9). Per bot per interval: point `NativeWorld` at `map`, run the BT against
`(&mut bot_state, &mut native_world)`, drop the binding. The `unsafe` is a single small shim
(`bind`/`with`) with the SAFETY argument above; everything else is safe.

> NOTE on `BotState<W>`: the per-tick `World` (`&mut W`) is already separate from `BotState` at the
> `TickContext` level (A4b: `TickContext.interface: &'a mut W`). Phase C confirms the host owns the
> persistent `BotState<NativeWorld>` and supplies the bound `&mut NativeWorld` each tick.

## Phase C scope vs Phase D

Phase C implements the **minimum** native `MapAccess`/`World` surface for a trivial strategy + one
observable action (e.g. the bot faces/says/takes a step), with the rest of `World` left on its
trait defaults. Porting the full `World` surface by subsystem (movement → combat → inventory →
quests → social → lifecycle) is **Phase D**.

## Verify

A bot logged in (Phase B path) ticks in-map and performs one observable action a real client sees;
`htop`/logs confirm no extra task per map. DB-gated like the Phase-B e2e.
