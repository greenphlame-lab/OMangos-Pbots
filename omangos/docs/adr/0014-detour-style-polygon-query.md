# ADR 0014: Detour-style polygon-corridor pathfinding over the coarse Recast mesh

Date: 2026-07-04
Status: proposed

Amends [ADR 0013](0013-pathfinding-all-rust.md) — replaces only its **query layer** (the polyanya +
portal-graph pathing in `nav-query`). ADR 0013's geometry extraction (`nav-geom`), navmesh generation
(`nav-build`), line-of-sight (`parry3d` BVH), and the `crates/nav` `NavMap` facade are unchanged.

## Context

ADR 0013 removed the C++ **namigator** (Recast **+** Detour, bundled) in favour of an all-Rust stack.
It kept `rerecast` (the Recast/generation half) but replaced **Detour — the query engine — with
`polyanya`**, an any-angle navmesh library, joined across sub-tiles by a runtime **portal graph**.

Under ~200-bot load this query layer is the server's dominant cost and the direct cause of the
multi-second map-thread stalls. A single map task is a synchronous `select!` loop, so any long tick
freezes the whole map. Profiling this session (release/`profiling` build, 200 bots on maps 0+1, 16
cores; `perf` 205k samples + `eu-stack` wallclock) established, with evidence:

- **~70% of all server CPU is inside polyanya's A* (`SearchInstance::next`)**, on the map-task workers
  (bot-tick `find_path`) and the background tile builders (portal-adjacency precompute). It is
  CPU-bound, not blocked.
- One logical `find_path` **fans out into many polyanya searches**: `NavMesh::plan` →
  `boundary_edges` runs one full polyanya query **per portal** on the start/end sub-tiles (`~30+`
  portals each) to weight the portal graph. `SubTile::path_len` was the top wallclock frame.
- polyanya searches the **fine detail mesh** (`mesh_from_detail`: ~160k triangles per dense ADT, each
  triangle a polyanya polygon), because it is an any-angle library that needs a fine mesh.
- A per-successor full-path clone made each search additionally ~O(nodes × path_len)
  (`SmallVec::clone` was ~40% of CPU). **Fixed** in `03e62618` (Arc-shared `PathList`) — world-tick p99
  ~4.3 s → ~0.3 s, bot-tick p99 ~6.5 s → ~1.5 s — but multi-second stalls **remain**, now dominated by
  the sheer *number* of searches (fan-out) and the any-angle search over the fine mesh.

**namigator/Detour did not have this stall.** Detour runs a *bounded* A* over the **coarse polygon
graph** (a few thousand convex polys per tile, with adjacency baked at build), producing a polygon
*corridor*, then *string-pulls* it with the funnel algorithm — hundreds of node expansions, no
per-portal fan-out, no fine-mesh search. ADR 0013's own A/B noted namigator routed only 15/60 long
pairs — but that was a **too-small 1024-node pool on our fine mesh**, not an any-angle deficiency; a
properly-sized pool over the coarse mesh routes them.

Decisively: **the coarse mesh Detour needs is already generated and on disk.** Every `.navtile`
stores, per sub-tile, a `rerecast` `PolygonNavmesh` — convex polygons **plus `polygon_neighbors`
(the edge adjacency graph)** — right next to the detail mesh. We generate Detour's exact input and
then query the *wrong* mesh with the *wrong* algorithm. Measured: coarse ≈ 62k polys/ADT vs detail ≈
160k tris/ADT.

SIMD and mmap were considered and rejected as fixes: the cost is the **number of nodes** explored in a
branchy heap+hashmap search (not vectorizable arithmetic), and the stall is CPU-bound in the query
(not tile I/O — mmap would only speed load/memory).

## Decision

Replace the polyanya + portal-graph query in `nav-query` with a faithful **Detour-style
polygon-corridor query in pure Rust**, over the coarse `PolygonNavmesh` we already generate:

1. **`find_path` — bounded A\* over the polygon adjacency graph.** Nodes are polygons; edges are
   `polygon_neighbors` (plus the runtime cross-sub-tile links below). A fixed **node pool** (Detour's
   `dtNavMeshQuery` default sizing, target 2048–4096) bounds the search; cost is edge-crossing distance
   scaled by area cost, heuristic is straight-line to the goal polygon. Yields a **polygon corridor**.
   upstream: `dtNavMeshQuery::findPath`.
2. **`find_straight_path` — the funnel (string-pull).** The Simple Stupid Funnel algorithm over the
   corridor's left/right portal endpoints yields the waypoint list. upstream:
   `dtNavMeshQuery::findStraightPath`.
3. **Height from the detail mesh.** Z along the path is sampled from the **detail sub-mesh of the
   corridor polygon** containing each point (barycentric over its detail triangles) — the detail mesh
   becomes a *height source only*, which is exactly why the ADR-0013-era "coarse mesh" experiment's
   height regressed (it sampled the coarse mesh). upstream: `dtNavMeshQuery::getPolyHeight`.
4. **Cross-sub-tile links computed at load (Detour ext-links).** The 8×8 sub-tiles keep their
   independent meshes (ADR 0013's generation-memory bound is preserved); at tile load — off the map
   thread, in the existing background builder — boundary edges on a shared seam are linked to the
   overlapping boundary edge of the neighbour sub-tile by **edge overlap**, not vertex coincidence.
   This sidesteps the T-junction problem that defeated polyanya's vertex-stitch (the reason the portal
   graph existed). upstream: `dtNavMesh::connectExtLinks`.
5. **Point location (`find_nearest_poly`).** A small per-ADT spatial index (poly-AABB grid/BVH) built
   at load locates the start/end polygon. upstream: `dtNavMeshQuery::findNearestPoly` (Detour's
   per-tile BVTree).

Drop `polyanya` (and the vendored fork, including the `03e62618` clone fix, now moot) and the portal
Dijkstra. `line_of_sight` / `is_indoors` stay on the `parry3d` collision BVH. The `crates/nav`
`NavMap` facade (`find_path`, `find_path_smooth`, `line_of_sight`, `height_at`,
`random_point_around`, `ensure_loaded`, `evict_idle`, …) is byte-for-byte unchanged, so `world-core`
and `tools/extractor` are untouched. **No re-extraction** — the existing `.navtile` already carries the
coarse mesh, adjacency, and detail.

## Consequences

- **Query cost returns to Detour levels.** A bot `find_path` becomes one bounded poly-corridor A* +
  funnel over a few-thousand-poly graph instead of dozens of any-angle searches over a 160k-triangle
  mesh. The map-thread stall is expected to go from seconds to sub-millisecond–low-ms (to be measured
  against the 200-bot baseline in this ADR's validation).
- **Faithful to CMaNGOS**, which shipped exactly Recast (build) + Detour (query). Every ported piece
  carries an `upstream: Detour/...` provenance tag per `docs/porting/MAPPING.md`.
- **Still all-Rust / FFI-free.** Nothing here reintroduces C++.
- **`vendor/polyanya` is removed** once the cutover lands; the vendored `rerecast` contour patch stays
  (generation is unchanged).
- **Height accuracy preserved** (~95% within 1.5 yd) via the detail-mesh sampler; ADR 0013's routing
  completeness is preserved via a correctly-sized node pool over the coarse mesh.
- **Cross-ADT paths remain unstitched** (the facade straight-legs across ADT boundaries, as in 0013);
  a cross-ADT ext-link layer is a later refinement using the same edge-overlap mechanism.
- **Risk**: funnel correctness (paths must not clip geometry or sink through the mesh) and ext-link
  stitching across T-junction seams. Mitigated by unit tests (corridor, funnel, ext-link, height), the
  existing `ab_path` height/route harness, and live 200-bot validation before the polyanya deletion is
  committed.
- **A dense ADT routes a small fraction of its point pairs, and that is correct.** Measured
  2026-08-07 over all 44 maps' `data/nav` artifacts: the largest connected component's share of a
  tile's walkable surface falls smoothly with polygon count — 99.5% below 5k polygons, 70% at 15–30k,
  43% above 45k — because polygon count *is* terrain complexity. `Azeroth 48_31` is Stormwind City
  (streets and interiors 37%, the rest roofs, wall walkways, tower tops and sewers); `Azeroth 52_38`
  is Nethergarde Keep, where the Blasted Lands plateau (z ≈ 130) and the Swamp of Sorrows below
  (z ≈ 53) are 32%/30% of the surface either side of one continuous ~80 yd escarpment. The chance
  that two random points route is `Σ (component share)²`, so ~15–20% on such a tile — nothing to do
  with the query layer.
  **Not a stitching gap**, established three ways: sub-tile seams cut the mesh *less* often than plain
  interior at matched probe locations; walkable coverage shows no dip near a seam (so the per-sub-tile
  small-region cull is not eating corridors); and the "same level, both on-mesh, different component"
  rate collapses to zero once the probe separation drops below the agent-radius erosion band, which is
  the signature of barriers with real thickness rather than missing links. What the query layer *is*
  held to is now asserted directly in `crates/nav-query/tests/real_poly_mesh.rs`: `find_path`
  succeeds on **exactly** the pairs whose endpoints share a connected component — verified on 26 real
  tiles across 8 maps, up to the 137k-polygon `AhnQiraj 49_28`, with zero connected-but-unrouted pairs
  (so the `MAX_NODES` pool never abandons a reachable goal in practice either).

See `docs/design/nav-detour-query.md` for the algorithm detail, module layout, staging, and the
validation plan.
