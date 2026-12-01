# ADR 0013: Pathfinding and line of sight via an all-Rust nav stack

Date: 2026-07-03
Status: accepted

Supersedes [ADR 0005](0005-pathfinding-namigator.md).

## Context

ADR 0005 adopted the vendored C++ **namigator** (Recast/Detour + StormLib + a WoW parser, via
`namigator-sys` FFI) because it was the only thing that could read the 1.12 client `Data/` MPQs and
produce navmesh + line-of-sight geometry against our exact client — the geometry-extraction pipeline
"is the hard part and does not exist in Rust." ADR 0005 explicitly recorded the pure-Rust stack as the
long-term preference, to revisit "if a maintained Rust ADT/WMO/M2 geometry pipeline appears."

It has. `warcraft-rs` (`wow-mpq`/`wow-adt`/`wow-wmo`/`wow-m2`) exposes raw 1.12.1 collision geometry;
`rerecast` is a pure-Rust Recast port; `polyanya` is a pure-Rust any-angle navmesh query library; and
`parry3d` gives a BVH raycast for line of sight. A feasibility study de-risked the one unknown
(LoS raycast perf) by benchmark.

namigator also cost us: a `cmake`/C++17 build step, the only FFI in the workspace (against the
`unsafe_code = "deny"` rule), and a fork we had to maintain (to carry the WMO outdoor flag through for
indoor-dismount). Its runtime `Ray::IntersectBoundingBox` LoS was the #1 world-tick CPU consumer under
bot load.

## Decision

Replace namigator with an **all-Rust nav stack** behind the unchanged `crates/nav` `NavMap` facade:

- **`nav-geom`** — assembles world-space collision geometry (terrain + WMO + M2, placement transforms,
  hole masks, per-triangle tags) from the client MPQs via `warcraft-rs`.
- **`nav-build`** — offline generation. Each ADT is split into an **8×8 grid of 2×2-chunk (66.7 yd)
  sub-tiles** (mirroring namigator's per-MCNK tiling); each is voxelized by `rerecast` over a
  border-expanded AABB (Recast's `border_size` clips the walkable area to the exact sub-tile rect, so
  seams are not eroded). Peak heightfield memory drops from ~128 MB (a full-ADT 1792² field) to ~2 MB
  per sub-tile. Artifacts: `.navtile` (a `Vec<SubMesh>` of `rerecast` polygon+detail meshes) and
  `.navbvh` (the collision triangle soup for LoS), under `data/nav/rnav/<map>/`.
- **`nav-query`** — runtime. Line of sight / `is_indoors` are `parry3d` BVH raycasts over the
  collision soup (M2 triangles skipped, mirroring `ignoreM2Model`). Pathing bridges each sub-tile's
  `rerecast` mesh into an **independent** `polyanya::Mesh`; the sub-tiles are joined by a **portal
  graph** — the runtime analog of how Detour stitches tiles with edge portals. Adjacent sub-tiles
  triangulate independently, so their seams do **not** share vertices; polyanya's vertex-coincidence
  stitch cannot span the resulting T-junctions, so instead a portal is a walkable seam point sampled in
  both neighbours, and cross-sub-tile pathing is a Dijkstra over the portal graph with per-sub-tile
  polyanya legs. Each within-sub-tile search is complete (no search budget).

The facade (`NavMap`, `NavError`, `NavPoint`, `build_nav_data`) is byte-for-byte the same, so
`world-core` and `tools/extractor` are unchanged. There is now exactly one backend — the `namigator`
cargo feature and `backend_namigator.rs` are removed.

## Consequences

- **Zero FFI.** `vendor/namigator` + `vendor/namigator-sys` (and their `cmake`/C++17/StormLib build) are
  deleted; the workspace is FFI-free and every first-party crate honours `unsafe_code = "deny"`. The
  MPQ read is pure-Rust (`wow-mpq`), replacing vendored StormLib.
- **More complete within-ADT pathing.** Each sub-tile search is complete, and long intra-ADT legs route
  hierarchically across portals, so the server routes far more pairs than namigator's bounded 1024-node
  Detour search (which gives up on long open-area legs). Validated on Azeroth tile (54,30): 55/60
  on-mesh pairs routed (namigator 15/60), every path terminating exactly at its destination; navmesh
  height within 1.5 yd of terrain 95.7% of the time; LoS agreed with namigator 99.5% in the earlier A/B.
- **Two remaining vendored-but-all-Rust patches** (`rerecast`: skip bad contours like C++ Recast;
  `polyanya`: bound the search frontier so a hard query can't OOM) — to be dropped once upstreamed.
- **Cross-ADT paths are still unstitched** (the facade straight-legs across ADT boundaries, as before);
  a cross-ADT portal layer is a later refinement.
- The debugging surface is now entirely Rust and steppable, and generation memory is bounded per
  sub-tile (a full continent no longer risks the OOM killer).
