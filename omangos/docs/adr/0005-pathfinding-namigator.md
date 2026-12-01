# ADR 0005: Pathfinding and line of sight via namigator

Date: 2026-06-10
Status: **superseded by [ADR 0013](0013-pathfinding-all-rust.md)** (2026-07-03) — the vendored C++
namigator stack was replaced by an all-Rust nav stack (`nav-geom` + `nav-build` + `nav-query`). The
decision below is retained for history; the "revisit if a maintained Rust ADT/WMO/M2 geometry
pipeline appears" consequence is exactly what came to pass (`warcraft-rs`).

## Context

M4.e (plan slice "pathfinding bake-off + vmaps/LoS") requires creatures to chase along walkable
ground instead of straight lines, and the server to answer "can A see B" for aggro, spells, and
ranged behavior. The plan's candidates:

1. **Pure-Rust stack**: `rerecast` (recastnavigation port) + `landmass` (agent navigation),
   zero `unsafe`.
2. **FFI stack**: `namigator` / `namigator-sys` — Rust bindings (gtker) to namreeb's namigator,
   the C++ pathfinding library purpose-built for the game's clients, replacing the originally planned
   `detour-sys` slot.

## Bake-off

| Criterion | rerecast + landmass | namigator |
|---|---|---|
| Input data | Generic triangle soup — **we** must write the full ADT/WMO/M2 geometry pipeline (terrain stitching, WMO interiors, doodad placement, liquids). That pipeline *is* the hard part of the game's pathfinding and does not exist in Rust. | Reads the 1.12 client `Data/` MPQs directly; one offline `build_bvh` + `build_map` call per map. Verified against our 1.12.1 install. |
| Line of sight (vmaps) | Not provided. A separate BVH/raycast layer over the same not-yet-extractable geometry would be needed. | Included (`line_of_sight` over the built BVH), plus `find_height`, `get_zone_and_area`, `find_random_point_around_circle`. |
| Safety | Zero `unsafe`. | `unsafe` confined to `namigator-sys` behind a safe wrapper crate — consistent with the project rule that FFI lives in exactly one `-sys` crate (this replaces the planned `detour-sys`). |
| Toolchain | Pure cargo. | Requires `cmake` + a C++ toolchain at build time. Verified building clean on the dev machine. |
| Maturity for the game | General-purpose; correctness against the game's geometry would be ours to earn. | Battle-tested by multiple vanilla server projects against this exact client. |

The deciding factor is the input pipeline: with namigator, the entire geometry problem is
already solved against our exact client; with the pure-Rust stack we would spend the slice (and
several more) writing extraction before producing the first path, and still have no LoS story.

## Decision

Adopt **namigator** (feature `vanilla`):

- A thin safe facade crate (`crates/nav`) owns the dependency; world-core consumes only that.
- Nav data is an offline artifact like maps/DBCs (`bin/extractor` gains a `nav` step producing
  `data/nav` via `build_bvh` + `build_map`), per the established server-consumes-artifacts rule.
- Each map task owns its `PathfindMap` (single-threaded mutable access fits ADR 0001); ADTs are
  loaded lazily around players.

## Consequences

- Creature chase legs, wander targets, and LoS gates (aggro, spell targets) can be grounded in
  real geometry now, not after a multi-month extraction project.
- The build gains a C++/cmake dependency and the debugging surface of a foreign library; both
  are confined to `namigator-sys`.
- The pure-Rust stack remains the long-term preference: revisit if a maintained Rust ADT/WMO/M2
  geometry pipeline appears (the facade crate keeps the swap localized).
