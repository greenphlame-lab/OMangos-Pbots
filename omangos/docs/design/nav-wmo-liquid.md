# WMO liquid (`MLIQ`) in the all-Rust nav stack

**Status:** implemented. `NAV_FORMAT_VERSION` 5 → **6**; **a full nav re-extract is required.**

## The problem

`TerrainInfo::getLiquidStatus` has two layers, and the port only had the second:

```
TerrainInfo::getLiquidStatus(x, y, z, ReqLiquidType, data, collisionHeight)
  ├ VMapManager2::GetLiquidLevel      — the WMO layer, from the group file's MLIQ chunk
  └ GridMap::getLiquidStatus          — the ADT layer, from the MCNK MCLQ chunk
```

The extractor read `MCLQ` (`crates/terrain`, `HeightMap::liquid_status`) and `MLIQ` appeared nowhere
in `crates/nav-geom`. For a continent that costs the water inside buildings; for a **WMO-only
instance** it costs everything, because such a map has no ADT at all and therefore no `.map` liquid
grid to fall back to:

| map | what was missing |
|---|---|
| 409 Molten Core, 230 Blackrock Depths | lava — no `IN_MAGMA`, no `DAMAGE_LAVA` mirror timer |
| 90 Gnomeregan | slime |
| 48 Blackfathom Deeps, 109 Sunken Temple | water — no breath timer, no drowning, no swimming |

## How the reference gets it

```
VMapManager2::GetLiquidLevel(map, x, y, z, ReqLiquidTypeMask, level&, floor&, type&)
  └ StaticMapTree::GetLocationInfo    — the nearest model instance whose group sits below the point
      └ WorldModel::GetLocationInfo       — keeps the whole GroupModel, not just its area triple
          └ GroupModel::IsInsideObject    — casts straight DOWN, keeps the smallest zDist
  ├ floor = info.ground_Z              — written even when the call then returns false
  ├ type  = hitModel->GetLiquidType()  — the GroupModel's WmoLiquid::iType, or 0 for no liquid
  ├ if (ReqLiquidTypeMask && !(GetLiquidMask(type) & ReqLiquidTypeMask)) return false
  └ ModelInstance::GetLiquidLevel     — transform into model space, sample, lift back
      └ WmoLiquid::GetLiquidHeight    — two-triangle interpolation over the MLIQ tile grid
```

The group→liquid association is the same shape as the v5 group table's: a `WmoLiquid` hangs off the
`GroupModel`, and the placement (`ModelInstance`) supplies the transform. Note the two-value split —
`iCorner`/`iHeight` are in the **model's** coordinate space, so the query point is transformed in
rather than the grid transformed out. That is deliberate on upstream's part: the heightfield only
exists along the model's own Z, which is why tilted WMOs are documented as approximate there.

### The liquid *type* is not in the chunk

`MLIQ`'s own `type` field is overwritten by the extractor. `WMOGroup::ConvertToVMAPGroupWmo` resolves
the real `LiquidType.dbc` entry from four inputs — the root's `MOHD.flags` bit `0x4`, the group's
`MOGP.liquidType`, the group's `MOGP` flags bit `0x80000` (ocean), and the `MLIQ` tile flags — and
special-cases the Stratholme raid WMO onto Naxxramas' slime entry 21. All four are ported verbatim in
`nav_geom::wmo::liquid_entry`.

## Why the artifact had to change

Same reason the v5 group table had to exist: our `.navbvh` is one flat **world-space** triangle soup
per ADT, with no `WorldModel`, no `GroupModel` and no `ModelInstance` at runtime. So v6 stores the
association and the transform explicitly:

```
header   magic(4) version(2) kind(1) pad(1) verts(4) tris(4) groups(4) liquids(4)   <- 24 bytes, was 20
verts    f32[3] × verts
tris     u32[3] × tris
tags     u8     × tris
groups   { root_wmo_id: u32, name_set_id: u32, group_wmo_id: i32, mogp_flags: u32 } × groups
triGroup u32    × tris
liquids  × liquids:                                       <- NEW in v6
           group: u32            index into `groups`
           liquid_type: u32      the resolved LiquidType.dbc entry
           tiles_x: u32, tiles_y: u32
           corner: f32[3]        model space
           world_to_model: f32[16]   the inverse of the placement matrix
           heights: f32[(tiles_x + 1) * (tiles_y + 1)]
           flags:   u8[tiles_x * tiles_y]
[64-aligned] the pre-built parry3d BVH, rkyv, unchanged
```

Volumes are self-describing (the two arrays' lengths follow from the extent), so the decoder walks
them without a side table. A volume whose `group` is out of range is a **decode error**, not a
silent drop — a dropped volume is invisible lava.

The cost is paid only where liquid exists. `WmoLiquid` is null on the overwhelming majority of
groups, so almost every tile writes a `liquids` count of 0 and nothing else.

## The runtime chain

`CollisionBvh::liquid_level(point)` collapses the reference's four layers into the *same* downward
cast `area_info` uses — `GetLocationInfo` and `getAreaInfo` share `WModelAreaCallback`, differing only
in what they keep from the hit — then reads the hit group's volume through a per-group index built at
tile load.

It answers `Some` whenever a WMO group is below the point, *even when that group carries no liquid*,
with `level: None`. That is not a convenience: upstream writes `floor` and `type` through their
references before the mask check can make it answer `false`, and the caller's GridMap fallback then
compares its water against that overwritten floor. Losing that is what makes a lake show through the
boards of a pier.

`world::liquid_status_parts(nav, height, dbc, x, y, z, collision_height)` is
`TerrainInfo::getLiquidStatus`:

1. `NavMap::liquid_level` → the probe;
2. the `ReqLiquidType` gate, as `VMapManager2::GetLiquidMask` keyed on the **entry** — every ported
   caller is one of upstream's `MAP_ALL_LIQUIDS` sites, so it reduces to "a liquid we recognise";
3. `Dbc::liquid_flag_index` → `1 << LiquidType.Type`, mapped into `crates/terrain`'s bit order;
4. the vmap arm's own `level > floor && z > floor - 2` guard (both strict — a shade tighter than the
   GridMap arm's, which admits equality) and the `delta` ladder;
5. **otherwise** `HeightMap::liquid_status`, gated by the floor the probe wrote.

When the vmap arm answers *anything*, including "no water", the GridMap layer is not consulted —
upstream's `if (vmap) {…} else if (gmap) {…}`.

## Deliberate divergences

- **`AreaTable.LiquidTypeOverride` is not modelled.** Upstream re-reads the liquid entry from the
  area (then its zone) the point is in. All 1081 rows of the 1.12.1 `AreaTable.dbc` carry `0` there,
  so the branch cannot fire on vanilla data.
- **An entry `LiquidType.dbc` does not hold is no liquid, not magma.** Upstream leaves its
  `liquidFlagType` at the initialiser and stores `1 << 0`, which is its magma bit, so a swimmer takes
  lava damage. Filed as `UPSTREAM_BUGS.md` U22; the GridMap arm of the same function already declines
  and so do we.

## Known limits

- Where upstream's GridMap fallback has **no** vmap probe at all it still compares its water against
  `GetHeightStatic(x, y, z, true, DEFAULT_WATER_SEARCH)`. The port compares against the WMO floor
  when there is one and against nothing when there is not — which is what it did before this change.
  Closing that needs `ground_z` threaded into the liquid path.
- `ReqLiquidType` is not a parameter. Every ported caller is a `MAP_ALL_LIQUIDS` site; upstream's one
  `MAP_LIQUID_TYPE_WATER | MAP_LIQUID_TYPE_OCEAN` caller is `TerrainInfo::IsUnderWater`, which this
  port does not have.
- A tilted WMO's liquid is as approximate here as it is upstream, for the same reason and by the same
  arithmetic.

## Re-extract

`NAV_FORMAT_VERSION` is bumped 5 → 6, so **every existing `.navtile` and `.navbvh` is rejected** (the
decoder refuses a version mismatch rather than misreading it) and must be rebuilt with
`extractor nav`. Until then a map loads no tiles and every nav query — pathing, line of sight, the
area probe and this liquid probe — takes its documented fail-open path (ADR 0005).

This bump lands on top of v5's, which is also unreleased: a data root that has not yet been rebuilt
for the WMO group table needs **one** extraction run, not two.

`.map` (terrain) and `gameobject_models.navgo` are untouched and do **not** need re-extraction.
