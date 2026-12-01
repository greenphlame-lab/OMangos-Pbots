---
area: maps
slice: Map relocation + respawn-relocation + visibility refresh (PlayerRelocation, CreatureRelocation, CreatureCellRelocation, CreatureRespawnRelocation, GameObjectRelocation, UpdateObjectVisibility, RemoveAllObjectsInRemoveList)
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: FIXED (F1 resolved and re-verified 2026-08-03)
---

# Summary
The grid/cell relocation machinery is architecture-translated (1024² grid with
per-player visible-set diffing, single map task, synchronous removal) and is a
PARITY-by-different-design outcome: PlayerRelocation, CreatureRelocation,
CreatureCellRelocation, GameObjectRelocation, UpdateObjectVisibility, and
RemoveAllObjectsInRemoveList all preserve the observable behavior CMaNGOS
produces. The one genuinely behavioral gap is the specific item KNOWN flagged
as the thing to check: **CreatureRespawnRelocation**. In CMaNGOS a respawning
creature is always teleported back to its DB spawn coordinates
(`Creature::Respawn` → `GetRespawnCoord` → `Map::CreatureRelocation`); in the
Rust port a plain creature "heals in place" at the corpse's death position and
is never relocated to its spawn point. A creature killed away from its spawn
(kited, chased, or leashed-walked) therefore respawns at the wrong location,
and for a random-wander creature its wander origin drifts to the death spot as
well. One finding (major).

# Findings

## F1: Respawning creature is not relocated to its spawn point [severity: major]
- C++: src/game/Entities/Creature.cpp:313-324 (`Creature::Respawn`) — on
  respawn it calls `GetRespawnCoord(x,y,z,&o)` (Creature.cpp:2517, returns
  `m_respawnPos`, the DB `creature_data` posX/Y/Z set by `ResetRespawnCoord`)
  then `GetMap()->CreatureRelocation(this, x, y, z, o)`
  (src/game/Maps/Map.cpp:1290) which moves the creature to its spawn cell and
  re-fires visibility ("teleport it to respawn point ... like normal respawn if
  player see"). The corpse may have been left anywhere it died; the respawn
  always reappears at the original spawn coordinates.
- Rust: crates/world-core/src/world.rs:14885 (`respawn_creature`), plain path
  14976-15004. It resets health and re-inits AI on the corpse entity in place;
  the entity `position` is never reset to the spawn point. The function's own
  comment at world.rs:14883-14884 states "plain ones heal in place." The
  Creature struct (crates/world-core/src/entities.rs:1468-1476) stores only a
  single mutable `position` field — there is no retained DB spawn coordinate to
  restore from, and chase/wander/evade all mutate `position` in place
  (creature_move_point world.rs:21591, evade world.rs:24904).
- Difference: kill a wandering creature ~40 yards from its spawn (within the
  150-yard leash-despawn threshold, so it never took the despawn-at-base path):
  CMaNGOS respawns it at its DB spawn point; the Rust port respawns it at the
  spot where it died. Concretely: a guard/mob chased to the edge of its leash
  and killed there will, after respawn, stand at the kite location instead of
  its post. For a MOVEMENT_TYPE_RANDOM creature the divergence compounds —
  `place_creature` (world.rs:12555,12575) seeds the new `Wander.origin` from
  `creature.position`, so the wander circle re-centres on the death location and
  the creature progressively walks away from its intended patrol area across
  death cycles.
- Note on partial masking: the divergence is hidden in the common cases. (a) A
  creature that wins or survives combat evade-walks home first (evade,
  world.rs:24840) and dies later near home; (b) a creature dragged >150 yards on
  an open-world map already despawns-and-respawns at `home` via the leash path
  (world.rs:24876-24887), which approximates the C++ relocate; (c) group, pool,
  and random-entry spawns re-select their point on respawn
  (world.rs:14897-14975) so they are unaffected. Only the plain
  single-spawn-killed-away-from-base case diverges — but that case is common for
  kited mobs and any creature finished mid-chase.
- Suggested fix: persist each plain creature's DB spawn coordinates (a
  `respawn_pos` on the Creature or a per-counter spawn record) and, in the plain
  branch of `respawn_creature`, reset the entity `position` (and re-seed the
  wanderer `origin`) to that spawn point before the in-range `refresh`, matching
  `Creature::Respawn`'s `CreatureRelocation` to `GetRespawnCoord`. Do NOT apply.
- Resolution: FIXED — the retained DB spawn coordinate the finding said did not exist now does. `MapState::relocate_to_spawn_origin` (`crates/world-core/src/world.rs`) reads `self.sim.spawn_origins.get(&guid.counter())`, sets `creature.position = spawn` and re-seeds `wander.origin = spawn` (killing the wander-circle drift the finding called out), skipping the move inside `RESPAWN_RELOCATE_EPSILON = 0.1`. It is backed by `spawn_origins: HashMap<u32, Position>` on the sim state, seeded from the DB `creature` row in the spawn loader alongside `spawns.creature_guids`, and is called from the plain branch of `respawn_creature` BEFORE the health reset, with `refresh_relocation((from, to))` firing `refresh` for observers at both ends so the corpse visibly jumps. Matches `Creature::Respawn` -> `GetRespawnCoord` -> `Map::CreatureRelocation`. Caveat carried forward honestly: no unit test pins this — `TestMap` (`crates/world-core/src/world/harness.rs`) constructs `spawn_origins: HashMap::new()`, so a harness creature has no origin and takes the `None` early return; the behaviour is verified by reading only.

# Acknowledged divergences
- Grid/NGrid cell datastructure replaced by the 1024² grid with per-player
  visible-set diffing — KNOWN, architecture-translated, not reported.
- `Map::UpdateObjectVisibility` (Map.cpp:1459) → `Self::refresh`
  (world.rs:40409) plus the `players_near_pos`/destroy+create pattern used by
  `creature_near_teleport` (world.rs:21627-21634), `move_player`
  (world.rs:40115-40124), and `GameObjectRelocation`'s analog. The C++
  notifier visits the cell and calls `UpdateVisibilityOf` for unvisited
  players; the Rust diff recomputes the in-range set and sends create/destroy.
  Observable result (who gets a create, who gets a destroy) matches. Verified
  the per-pair 2D distance gate (world.rs:40419-40433) mirrors
  `_IsWithinDist(is3D=false)` against `GetVisibilityDistance`.
- `Map::PlayerRelocation` (Map.cpp:1252) → `move_player` (world.rs:40055):
  relocate, then refresh self and everyone whose range was entered/left
  (world.rs:40115-40124), then relay the movement packet. The grid-state
  activation / EnsureGridLoaded steps have no analog (no lazy grids) and are
  correctly absent.
- `Map::CreatureRelocation` / `CreatureCellRelocation` (Map.cpp:1290/1343):
  scripted creature moves go through `creature_move_point` (world.rs:21575) and
  `creature_near_teleport` (world.rs:21606), which update position and reconcile
  visibility via `players_near_pos`. The "can't move to unloaded grid → move to
  respawn cell or unload" fallback is vacuous in a model with no unloaded grids
  (every position is always live), so its absence is faithful — EXCEPT for the
  respawn-coordinate effect captured in F1.
- `Map::GameObjectRelocation` (Map.cpp:1310): GO moves update position +
  `UpdateModelPosition` + `UpdateObjectVisibility`; the Rust GO move/refresh
  path preserves the visibility recreate. No grid-load gate needed.
- `Map::RemoveAllObjectsInRemoveList` (Map.cpp:1605): the C++ deferred
  delete-queue exists to defer destruction past grid-visitor iteration and to
  flush before grid unload (UnloadGrid, Map.cpp:1410-1423). The Rust port
  removes entities synchronously via `map.remove` (e.g. world.rs:14894,14965)
  on the single map task; there is no concurrent grid-visitor iteration to
  invalidate, so the deferral has no behavioral purpose to reproduce. Faithful
  by-different-design.

# Deferred (tracked)
None applicable. KNOWN explicitly names CreatureRespawnRelocation as the
behavior to verify rather than listing it under "Missing — owners", so F1 is a
findable gap, not a tracked deferral.

# Ledger & tag discrepancies
- crates/world-core/src/entities.rs:1476 doc-comments the Creature `position`
  field as "Spawn position", but the field is mutated in place by movement
  (creature_move_point world.rs:21591, evade world.rs:24904, near_teleport
  world.rs:21626). It holds the *current* position, not the spawn position.
  This stale doc is what makes F1 easy to miss — there is no field that actually
  retains the spawn coordinate. Doc-fix candidate (and root cause of F1).
- No provenance-tag/constant mismatches found in this slice (the relocation
  paths carry no numeric constants of the wire/movement/combat kind requiring
  value verification; the one constant nearby, FLIGHT_SPEED world.rs:21647, is
  a deliberate server-side tuning value, not an upstream constant).

# Out of scope
ENABLE_PLAYERBOTS branch in `Map::UpdateObjectVisibility` (Map.cpp:1469-1472):
PlayerBot, Do-NOT-port. Eluna hooks in `AddObjectToRemoveList`
(Map.cpp:1590-1598): Do-NOT-port.

# Coverage
- C++ symbols in slice: 7 (PlayerRelocation, CreatureRelocation,
  CreatureCellRelocation, CreatureRespawnRelocation, GameObjectRelocation,
  UpdateObjectVisibility, RemoveAllObjectsInRemoveList). All 7 located and
  mapped to their architecture-translated Rust analogs; 0 unmapped. Also read
  the call-site `Creature::Respawn` (Creature.cpp:280-328) and `GetRespawnCoord`
  (Creature.cpp:2517) needed to judge CreatureRespawnRelocation.
- Delegated (wow_srp/gtker): none in this slice (no wire layout under audit
  here; movement relay packets are out of this slice's scope).
- Tests run: none available (TEST_CMD none). No golden test exists for the
  respawn-location behavior; an integration test that kills a plain wander
  creature away from its spawn and asserts it respawns at the spawn point would
  pin F1.
