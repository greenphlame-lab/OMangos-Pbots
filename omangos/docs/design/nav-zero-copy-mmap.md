# Nav zero-copy mmap load (design, ready to execute)

Goal: eliminate the per-tile **deserialize** on nav load (~4–7% of steady-state CPU, higher
under travel / small `OMANGOS_NAV_MAX_RESIDENT_TILES`). The flatten already moved to build time
(v4 rkyv artifacts); this step drops the runtime deserialize copy by querying the **archived**
form in place over an `mmap`.

## Why it's a real change (not a loader tweak)

`from_bytes` (fs::read → AlignedVec → rkyv deserialize) is dominated by the *structural rebuild*
(allocating every `Vec`), not the copies — so mmap-then-deserialize saves only ~1%. The win
requires running the query algorithms directly on `ArchivedPolyNavMesh` (no deserialize). That
touches the whole runtime query surface in `crates/nav-query/src/poly_mesh.rs`:

- Single-tile: `poly_ring`, `poly_ring_z`, `point_in_poly`, `poly_height`, `nearest_poly`,
  `height_at`, `contains`, `random_point_around`, `find_path`, `find_path_smooth`, `route`,
  `corridor`, `corridor_height`, `link_portal`, `straight_path`, `reattach_heights`, the debug
  accessors.
- `TileSet` (the `cross_tile_route` path): `new`, `stitch`, `route`, `corridor`, `straight_path`,
  `step_portal`, `neighbors`, `height_at_any`, `reattach` — all hold `&PolyNavMesh` today.

Build-time only (stay on owned `PolyNavMesh`): `from_tile`, `connect_ext_links`,
`compute_border_edges`, `to_bytes`.

## Plan: two commits

**Increment 1 — refactor queries behind `MeshView` (owned-only, zero behavior change).**
The existing query tests query the owned mesh through the trait and guard it byte-for-byte. No
mmap yet. This is the large, safe, test-covered part.

**Increment 2 — archived impl + mmap holder + loader swap.** Add `impl MeshView for
ArchivedPolyNavMesh`, an mmap-backed runtime holder, and switch `nav/src/backend_rust.rs`
`load_mesh_from_disk` to mmap + `rkyv::access` (validated) instead of read + deserialize. Where
the ~5–7% lands. **Live-verify on a bot world** (fly around, watch for under-terrain / air-walk /
seam-weld regressions — unit tests won't catch those).

## The `MeshView` trait

```rust
struct PolyView { sub: u32, local: u32, first: u32, count: u32, center: Vec2, bmin: Vec2, bmax: Vec2, area: u8 }
struct LinkView { neighbor: PolyRef, edge: u32, portal: Option<[Vec2; 2]> }
struct SubMeshView { base_vertex: usize, vertex_count: usize, base_tri: usize, tri_count: usize }

trait MeshView {
    fn poly_count(&self) -> usize;
    fn poly(&self, p: PolyRef) -> PolyView;              // to_native for archived scalar fields
    fn ring(&self) -> &[Vec2];                           // both deref to &[Vec2] (glam archives as Self)
    fn ring_z_at(&self, i: usize) -> f32;                // f32_le -> f32 for archived
    fn adjacency(&self, p: PolyRef) -> impl Iterator<Item = LinkView> + '_;
    fn sub_index(&self, pos: (u8, u8)) -> Option<PolyRef>;   // by_pos / ArchivedHashMap
    fn origin(&self) -> (f32, f32);
    fn grid_cell(&self, x: f32, y: f32) -> impl Iterator<Item = PolyRef> + '_;  // u32_le -> u32
    fn sub_mesh(&self, sub: u32, local: u32) -> Option<SubMeshView>;
    fn detail_vertices(&self, sub: u32) -> &[Vec3];      // Vec3 archives as Self -> &[Vec3]
    fn detail_triangles(&self, sub: u32) -> &[[u8; 3]];  // [u8;3] archives as Self -> &[[u8;3]]
    fn border_edges(&self) -> impl Iterator<Item = BorderEdgeView> + '_;  // TileSet stitch
}
```

Query methods become generic free fns (e.g. `fn poly_height<M: MeshView>(m: &M, ...)`), so the
owned impl serves build + tests and the archived impl serves the runtime.

## Archived-type gotchas (confirmed while scoping)

- **glam `Vec2`/`Vec3` archive as `Self`** (`glam/src/features/impl_rkyv.rs`: `type Archived = Self`).
  So `ring`, detail `vertices` (`Vec3`), detail `triangles` (`[u8;3]`, `u8`) are directly usable as
  slices — no conversion. This is most of the bytes.
- **Bare scalar fields become `rkyv::rend::*_le`** (`u32_le`, `f32_le`): `Poly.{sub,local,first,count}`,
  `Link.{neighbor,edge}`, `ring_z`, grid cells (`u32`), `SubMesh` counts. Read with `.to_native()`.
- **`by_pos` HashMap → `ArchivedHashMap`**; `.get(k)` returns `Option<&ArchivedU32>`.
- **Alignment already handled**: navtile 16-byte header (body 16-aligned), navbvh 64-aligned trailer.
  `rkyv::access` over the mmapped body works with no re-extract.
- **No unsafe needed for access**: use validated `rkyv::access` (safe, bytecheck already on) at load;
  the query holder re-derives `&Archived` per query batch. The existing `#![allow(unsafe_code)]` in
  poly_mesh.rs (rkyv derives) already covers any `access_unchecked` if a per-query fast path is wanted.
- **mmap holder**: store `memmap2::Mmap` in the tile cache (was `Arc<NavMesh>`); the archived root has
  no lifetime param (`Portable`), so recompute `&ArchivedPolyNavMesh` from the mmap bytes per query.

## Status

Design complete. Six prior perf wins (navmesh + BVH rkyv, corridor A* dead-scan, AI/tick foldhash)
are committed and green. This is the remaining nav finisher — largest single change, needs live
verification, best done as a dedicated session using the two-increment split above.
