# Design: Detour-style polygon-corridor query for `nav-query`

Implements [ADR 0014](../adr/0014-detour-style-polygon-query.md). Replaces the polyanya + portal-graph
query with a faithful pure-Rust port of Detour's polygon-corridor pathfinding, over the coarse
`rerecast::PolygonNavmesh` already stored in every `.navtile`. Generation (`nav-build`), line-of-sight
(`parry3d`), and the `crates/nav` `NavMap` facade are unchanged.

## Why this is the fix (recap of the evidence)

- `perf` (200 bots, 205k samples): ~70% of all CPU in polyanya `SearchInstance::next`; one `find_path`
  fans out into one polyanya query **per portal** (`boundary_edges`); polyanya searches the ~160k-tri
  **detail** mesh.
- Detour ran a bounded A* over the **coarse** poly graph (~62k polys/ADT, adjacency baked) → corridor →
  funnel. No fan-out, no fine-mesh search, node-pool-bounded.
- The coarse mesh (`PolygonNavmesh.vertices` + `.polygons` + `.polygon_neighbors` + `.areas`) and the
  detail mesh are **both already on disk** in `.navtile`. No re-extraction.

## Data already available (per `.navtile`, per sub-tile `SubMesh`)

- `poly: PolygonNavmesh` — `vertices: Vec<U16Vec3>` (cell-space, world via `aabb.min + v*cell_size`),
  `polygons: Vec<u16>` (`max_vertices_per_polygon` slots/poly, `NO_INDEX`-terminated, CCW, convex),
  `polygon_neighbors: Vec<u16>` (per-edge neighbour poly, `NO_CONNECTION` = border), `areas`, `regions`.
- `detail: DetailNavmesh` — one sub-mesh **per coarse polygon** (`meshes[i]` ↔ polygon `i`), with
  `vertices` + `triangles` giving the sub-triangulated height surface.

## Runtime module layout (`crates/nav-query`)

Replace `nav_mesh.rs` (polyanya `Mesh` + `SubTile` + `Portal` graph) with:

- **`poly_mesh.rs` — `PolyNavMesh`** (one per ADT, built at load from the tile's 64 `SubMesh`es):
  - Flattened polygon array in **world space**: each poly = its vertex ring + per-edge neighbour link.
    Links are `(sub_tile, poly)` pairs; a sub-tile-local `polygon_neighbors` becomes an internal link.
  - **`connect_ext_links`** — for every border edge (`NO_CONNECTION`) lying on an internal sub-tile
    seam, find the neighbour sub-tile's border edge that **overlaps in world space** (collinear + range
    overlap, within an epsilon) and record a cross-sub-tile link with the overlap interval (the
    *portal* the funnel will use). Edge overlap, not vertex coincidence → T-junction-proof. upstream:
    `dtNavMesh::connectExtLinks` / `findConnectingPolys`.
  - **`nearest_poly(pt) -> PolyRef`** — a poly-AABB grid (or small BVH) over the ADT; return the poly
    containing `(x,y)` (point-in-convex-poly) nearest in Z, else the nearest boundary poly within a
    search box. upstream: `dtNavMeshQuery::findNearestPoly` + `queryPolygons`.
  - **`poly_height(poly, x, y) -> Option<f32>`** — barycentric height over the poly's detail sub-mesh
    triangles. upstream: `dtNavMeshQuery::getPolyHeight` / `closestPointOnDetailEdges`.
- **`find_path.rs` — `find_path(from, to) -> Vec<PolyRef>`**: A* over the poly graph.
  - Node pool: fixed-capacity arena of search nodes keyed by `PolyRef`, open set a binary heap, closed
    via a flag — Detour's `dtNodePool`/`dtNodeQueue` shape. Cap = `MAX_PATH_NODES` (target 2048–4096;
    tune against routing completeness, cf. ADR 0013's 55/60 baseline).
  - Cost = distance between edge midpoints × `area_cost`; heuristic = `dist(cur_center, to) * H_SCALE`
    (`0.999`). On pool exhaustion / open-empty, return the corridor to the closest-to-goal node
    (partial path — Detour semantics; the facade already straight-legs on failure). upstream:
    `dtNavMeshQuery::findPath`.
- **`funnel.rs` — `straight_path(corridor, from, to) -> Vec<Vec3>`**: Simple Stupid Funnel over the
  corridor's left/right portal endpoints (internal edges from the shared vertices; ext-link edges from
  the stored overlap interval). Emits corner waypoints; re-attach Z via `poly_height` per waypoint.
  upstream: `dtNavMeshQuery::findStraightPath` (`stringPull`).

The `NavMesh` type `crates/nav`'s `backend_rust.rs` builds per tile becomes `PolyNavMesh`; its methods
map 1:1 onto what the facade calls:

| facade (`NavMap`) call | new impl |
| --- | --- |
| `find_path` | A* corridor → funnel (sparse corners) |
| `find_path_smooth` | A* corridor → funnel, then densify by sampling `poly_height` every ~N yd along each segment (replaces polyanya's dense surface walk) |
| `route_filtered_avoiding` (was `find_path_avoiding`) | the filtered route with every polygon an `AvoidZone` touches costing the zone's multiplier per yard (Detour `getCost` × area cost, the reference's `setArea` + `setAreaCost`); no separate engine |
| `height_at` | `nearest_poly` → `poly_height` |
| `random_point_around` | sample polys by area, random point in poly, `poly_height` |
| `line_of_sight` / `is_indoors` | **unchanged** (`parry3d` collision BVH) |

## Staging (each stage compiles, tests green, no placeholders)

1. **S1 — `PolyNavMesh` load + point location + height.** Build the world-space poly graph from a
   `.navtile` (intra-sub-tile links only), `nearest_poly`, `poly_height`. Tests: point-in-poly,
   height within tolerance of the detail mesh, on a real Azeroth tile. *No behaviour change yet
   (polyanya still wired).* 
2. **S2 — ext-links.** `connect_ext_links` across sub-tile seams; test that a path-relevant boundary
   edge gets a neighbour link and the overlap interval is correct on a real multi-sub-tile ADT.
3. **S3 — A* + funnel.** `find_path` corridor + `straight_path`. Tests: corridor connects
   start→goal polys; funnel corners lie on shared edges; a known intra-ADT route matches expected
   waypoints; degrades to partial on an unreachable goal.
4. **S4 — cutover.** Point `backend_rust.rs` at `PolyNavMesh`; implement `find_path`,
   `find_path_smooth` (densified), `find_path_avoiding`, `height_at`, `random_point_around` on it.
   Delete `nav_mesh.rs` (polyanya path) + `mesh_from_detail`. Facade API unchanged.
5. **S5 — drop polyanya.** Remove the `polyanya` dependency, `vendor/polyanya`, and its
   `[patch.crates-io]` entry. Run `just check`.
6. **S6 — validate live.** 200-bot `profiling` run, both continents; capture tick_metrics + `perf`.
   Confirm the map-thread stall is gone (target: world/bot tick p99 in the low-ms) and that the CPU is
   no longer polyanya. Inspect bot movement via the MCP (smooth, correct Z, enters cities).

## Validation

- **Unit**: point location, poly-height accuracy vs detail mesh, ext-link overlap, A* corridor
  connectivity + partial-on-unreachable, funnel corner-on-edge, densified-path Z monotonicity.
- **Route/height harness**: reuse the ADR-0013 `ab_path` methodology on Azeroth (54,30) — height
  within 1.5 yd ≥ ~95%, coverage ≥ the polyanya baseline (tune the node pool to hit it).
- **Perf (the point)**: the same 200-bot repro as the root-cause report; before = this session's
  numbers (bot-tick p99 ~1.5 s after the clone fix), after = target low-ms; `perf` must show polyanya
  gone and no new dominant frame.
- **Live behaviour**: MCP `capture_bot_brain` on travelling bots — smooth movement, accurate Z, no
  under-mesh dipping, cities enterable (the Orgrimmar/wall cases from the movement-parity work).

## Non-goals / later

- Cross-ADT ext-links (still straight-legged, as in ADR 0013) — same edge-overlap mechanism, later.
- Off-mesh connections (jumps/ladders) — not modelled today; unchanged.
- Re-extraction — not required for this change; a future pass could bake ext-links and a BVTree into
  the `.navtile` to move that load-time work offline.
