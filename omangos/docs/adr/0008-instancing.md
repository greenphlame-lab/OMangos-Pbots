# ADR 0008 — Instancing (private map copies)

- Status: accepted
- Date: 2026-06-16

## Context

Repeated parity-sweep batches found the same subsystem behind a cluster of otherwise-fixable
gaps: **instancing**. It blocks BattleGrounds (`game/BattleGround/*`, ~9.2k loc, not started), the
bulk of the remaining ScriptDevAI dungeon/raid content in `crates/content`, the
`areatrigger_teleport` instance-target path (deferred in an earlier batch), and
`GetMapEntranceTrigger`/`GetGoBackTrigger` (relog-inside relocation). An instance is a *private
copy* of a dungeon/raid/BG map: multiple parties run separate copies of Deadmines at once, each
with its own server-internal id while sharing the same wire `map_id` and the same spawn template.

The existing world-core architecture (ADR 0001) is **actor-per-map**: each map is a tokio task
(`run_map`) that owns its entities by `&mut` (no locks), the world-registry task owns cross-map
state, and map tasks are created **lazily** — `maps.entry(map_id).or_insert_with(spawn_map)` on
first entry. Far teleport already routes through the registry: the source map ships the player via
`Outgoing::TransferToMap`, and the destination is resolved at `world.login` from
`player.position.map`.

## Decision

**Approach A — an instance is a map-task keyed by `(map_id, instance_id)`.** The registry's map
table becomes `HashMap<(u32, u32), MapHandle>`, where `instance_id = 0` is the continent/world map
(today's behavior, unchanged) and `instance_id = n` is a private copy. This is the existing grain:
continents are already separate tasks; instances become separate tasks too, reusing lazy creation,
`&mut`-owned isolation, and across-map parallelism. Instance ids are allocated **centrally** by an
`InstanceManager` (a monotonic counter) owned by the single registry task — every entry into an
instanceable map funnels through `world.login`, so the counter never races.

**Rejected — Approach B** (one task per `map_id` multiplexing instances via an internal
`HashMap<instance_id, State>`): it serializes every copy of a dungeon through one task (a raid
night bottlenecks) and re-introduces internal multiplexing, against ADR 0001's "single-threaded per
map, parallel across maps".

### Load-bearing design points

1. **`instance_id` rides the transfer on `Player`.** The destination is resolved only from the
   transferred `Player` at login, so the instance request rides a transient `Player.instance_id:
   Option<u32>` (the model of `aboard`/`stored_auras`). A dungeon-entrance area-trigger sets the
   `FRESH_INSTANCE` sentinel; `resolve_instance_id` (a pure, unit-tested fn) maps the request +
   the target's `Map.dbc` instance type to a concrete id at login (continent → 0; fresh request on
   an instanceable map → `InstanceManager::allocate`; on a continent → 0, guarded).

2. **`online` is the occupancy directory.** `OnlinePlayer` carries `(map_id, instance_id)`; the
   registry counts per-`(map, instance)` occupancy without a second structure.

3. **Empty-instance unload fires from both leave paths.** A far-teleport *out* of an instance
   re-logs the player on the destination and **never calls `world.logout`** — the `online`
   overwrite at the destination login is the only "old instance may now be empty" signal. So
   `UnloadInstanceIfEmpty` (drop the handle iff still empty → the task's `rx` closes and it ends)
   is scheduled after a grace from **both** `Logout` (real disconnect) and the `Login` overwrite.

4. **Exits need no code.** Because `instance_id = 0` is the continent, every exit (exit trigger to
   the parent continent, hearthstone, `.tele`, repop-to-graveyard) far-teleports to a continent →
   resolves to `(continent, 0)`. Logout-then-relog returns to the continent (a relogging-inside
   player has no persisted instance id).

## Consequences

- **Slice 1 (this PR)** delivers fresh-instance-per-entry: entering a dungeon-entrance trigger
  creates a private copy and teleports in; leaving returns to the continent; an empty instance
  unloads after a grace period. It closes the deferred areatrigger-teleport instance-target gap.
  Nothing new is persisted (the `instance_id` is transient; `instance_template` is not loaded), so
  no migration and no `.sqlx` change.
- **Later slices**, each its own commit-sized work: (2) party-shared instances + the new-instance
  throttle + `GetMapEntranceTrigger`/`GetGoBackTrigger`, loading `instance_template`; (3) the
  dynamic `instance` + `character_instance` tables for raid/saved-dungeon binding, reset schedules,
  and login restore (following the `character_spell_cooldown` load/save pattern); (4) the
  `InstanceData` hook (boss/door/encounter state) → unblocks raid/dungeon content scripts;
  (5) BattleGrounds (its own design, on top of instance maps).
- The blast radius is the registry-map re-keying; landed as one mechanical `(map, 0)`-everywhere
  commit so the type system enforces completeness and behavior is provably unchanged.
