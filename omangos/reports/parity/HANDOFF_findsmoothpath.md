# Handoff: implement the real `findSmoothPath` in namigator

Implement a faithful CMaNGOS/recastdemo **`findSmoothPath`** (Detour `moveAlongSurface` +
`getPolyHeight`, stepping the surface every 4 yds) in the vendored namigator, expose it through the
FFI, and route bot movement through it. This makes follow/move paths hug the **connected** mesh
surface densely.

## Why (context — the bug saga, condensed)

OMaNGOS playerbots moved badly; the locomotion layer (`MotionMaster`/`MoveSpline`, ADR 0011) was
ported but had bugs. Two are fixed and on `main`:
- **H1** — a re-issued leg now starts from the unit's exact interpolated position (no backward snap).
- **Crevice fix** (`daf81381`) — the code was snapping a leg's destination Z (and every densified
  point) through `ground_z`/`height_at`, which resolve the surface nearest a hint at an exact (x,y)
  **with no regard for connectivity**. Orgrimmar's navmesh has thin (~1-yd) crevices between WMO
  seams whose floor is 7-12 yds below the city floor; the snap dropped the destination onto a gash
  floor, `find_path` then found no corridor, and the straight-line fallback walked the bot
  underground and trapped it. Fixed by handing `find_path` the target's **raw Z** and using its
  connected corridor corners as-is — **no `ground_z` anywhere in path construction**.

**Residual to fix now:** removing the (flawed) densify left `find_path`'s **sparse** corners (Detour
`findStraightPath` = string-pulled). Between two corners on a **slope**, the straight spline segment
chords **under** the surface, so a long catch-up leg while the player runs dips below ("bot under the
world sometimes"). Also the path Z is the navmesh poly height (~1-2 cm above render ground → a small
"land animation" as the client drops it).

`findSmoothPath` is the proper fix: `moveAlongSurface` walks the **connected poly corridor** densely,
so it (a) hugs the surface between corners (no chord-under) and (b) **cannot** snap into a
disconnected crevice (the gash isn't in the corridor), and `getPolyHeight` reads the corridor poly's
own height. Strictly better than the removed densify.

## Implementation (all layers are vendored in-repo)

Oracle to port faithfully: `/home/cg/Code/forgejo/Karatefylla/mangos/classic/source/src/game/MotionGenerators/PathFinder.cpp`
— `findSmoothPath` (~L1226), `getSteerTarget` (~L1189), `fixupCorridor` (~L1141), `inRangeYZX`
(~L1438); constants `SMOOTH_PATH_STEP_SIZE 4.0`, `SMOOTH_PATH_SLOP 0.3` in `PathFinder.h`. The
existing `Map::FindPath` (`vendor/namigator-sys/vendor/pathfind/Map.cpp` ~L540) is the API template.

1. **`vendor/namigator-sys/vendor/pathfind/Map.hpp`** — declare after `FindPath` (~L134):
   `bool FindSmoothPath(const math::Vertex& start, const math::Vertex& end, std::vector<math::Vertex>& output, bool allowPartial = false) const;`

2. **`vendor/namigator-sys/vendor/pathfind/Map.cpp`** — add `#include <cstring>` (memmove). Add
   file-local `static` helpers (`inRangeR`, `getSteerTarget`, `fixupCorridor`) and `Map::FindSmoothPath`.
   namigator API specifics:
   - Members (all by value, query methods are `const`): `dtNavMesh m_navMesh; dtNavMeshQuery m_navQuery; dtQueryFilter m_queryFilter;`
   - Convert: `math::Convert::VertexToRecast(const Vector3&, float*)` / `VertexToWow(const float*, Vector3&)`. `math::Vertex == math::Vector3` (`.X .Y .Z`). `static constexpr int MaxPathHops = 4096;`. Detour headers already included.
   - Work in **recast space** (the query operates on `recastStart/recastEnd`; convert outputs back with `VertexToWow`). `inRangeR`: horizontal = idx 0 & 2, height = idx 1. Body mirrors `FindPath`: `findNearestPoly` extents `{5,5,5}` → `findPath` corridor → then the recastdemo smooth loop (`closestPointOnPolyBoundary` to seed `iterPos`/`targetPos`; loop `getSteerTarget` → `moveAlongSurface` → `fixupCorridor` → `getPolyHeight`).
   - **Gotchas:** omit off-mesh-connection handling — `break` on `DT_STRAIGHTPATH_OFFMESH_CONNECTION` (vanilla rarely has them; avoids complexity + an infinite-loop risk). Bound the loop by `maxSmooth = MaxPathHops`. Do **NOT** add CMaNGOS's `result[1] += 0.5f` lift (keep the bot ON the surface). Return `false` on any failure or a `< 2`-point result so the caller falls back to `FindPath`.

3. **`vendor/namigator-sys/vendor/pathfind/pathfind_c_bindings.{cpp,hpp}`** — add
   `pathfind_find_smooth_path(...)` mirroring `pathfind_find_path` exactly (same args + the
   `BUFFER_TOO_SMALL` retry), calling `map->FindSmoothPath`.

4. **`vendor/namigator-sys/src/lib.rs`** — add the extern `pub fn pathfind_find_smooth_path(...) -> PathfindResultType;`
   (mirror `pathfind_find_path`; the existing `pathfind_is_indoor` patch is the precedent).

5. **`vendor/namigator/src/pathfind.rs`** — add `pub fn find_smooth_path(&mut self, start, stop) -> Result<&[Vector3d], NamigatorError>`
   mirroring `find_path` (~L193: the `inner_path` buffer + resize-on-`BUFFER_TOO_SMALL` retry). Add
   the symbol to the extern `use` block at the top.

6. **`crates/nav/src/lib.rs`** — add `pub fn find_path_smooth(&mut self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>>`
   mirroring `find_path` (~L100): `ensure_loaded` both ends → `inner.find_smooth_path` → map to `Vec`, `None` on error/empty.

7. **`crates/world-core/src/world.rs` `launch_leg`** (~L34790, right after the crevice-fix comment) —
   for the nav route prefer `find_path_smooth` when `avoid` is empty; fall back to
   `find_path_avoiding` corners, then the straight `[here, dest]` fallback. Keep the **raw dest Z**
   (the `daf81381` fix); **no `ground_z`**. Mind the sequential `self.nav.as_mut()` borrows.

## Build, validate, test

- **Build:** `cargo build --release -p vanilla-world` recompiles the namigator-sys C++ via `cc`
  (~6 min); `cargo build -p vanilla-world` (debug) for faster checks. Gate: `cargo fmt`,
  `cargo clippy -p world-core -p nav -- -D warnings`, `cargo nextest run -p world-core`. NOTE:
  `clippy --all-targets` on `nav` trips the `println!` ban in the untracked probe
  `crates/nav/tests/orgrimmar_mesh_probe.rs` — add `#![allow(clippy::disallowed_macros)]` to it or
  don't `--all-targets` nav.
- **Offline first:** extend the probe (`crates/nav/tests/orgrimmar_mesh_probe.rs`, untracked) to call
  `find_path_smooth` and print the dense path, then run against the live mesh:
  `NAV_DIR=$PWD/data/nav NAV_MAP=Kalimdor PROBE_X=1395 PROBE_Y=-4367 PROBE_Z=25 cargo test -p nav --test orgrimmar_mesh_probe -- --ignored --nocapture`.
  Confirm the smooth path is dense and stays on the surface vs `find_path`'s sparse corners. (Use an
  absolute `NAV_DIR` — cargo runs the test with cwd = crate dir.)
- **Live:** the `wow` MCP drives a real 1.12.1 client (`mcp__wow__snapshot`/`get_field`/`query`;
  `mcp__omangos__*` is server-side but `:50052` was down last session). Server runs
  `target/release/vanilla-world` from the repo root and **must be restarted after a rebuild** (a
  prior session ran a stale binary and looked unfixed). The `wow` MCP has **no account creds**, so
  the **user** restarts the server + relogs the client — coordinate. Test: bot follows the player
  **running** around Orgrimmar (sink spots seen near `1395,-4367,25` and `1582,-4430,7`); read
  `bot.z` vs `player.z` — it should stay on the floor, and the slope-chord/land-animation should be
  gone.

## State

`main` @ `daf81381` (crevice fix, unpushed). namigator-sys is unmodified (clean start). Probe
`crates/nav/tests/orgrimmar_mesh_probe.rs` is untracked (uses `println!`). Full saga in memory
`faithful-movement-port`. User wants the real `findSmoothPath` (not the densify approximation).
