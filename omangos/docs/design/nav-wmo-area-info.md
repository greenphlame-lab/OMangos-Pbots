# WMO area info (`getAreaInfo`) in the all-Rust nav stack

**Status:** implemented. `NAV_FORMAT_VERSION` 4 → **5**; **a full nav re-extract is required.**
(Superseded on disk by v6, which adds the WMO liquid volumes — see
[`nav-wmo-liquid.md`](nav-wmo-liquid.md). Both bumps are unreleased, so one extraction run covers
them.)

## The problem

`AreaTable.dbc` ids drive a large amount of gameplay: no-duel and no-mount areas, capital-city rest,
graveyard selection, exploration credit, area-scoped GM listings, and the whole `conditions` /
`area_trigger` family. The port resolved them from one source — the flat per-MCNK area grid the
extractor folds into `.map`, read by `terrain::HeightMap::area_at(x, y)`.

That grid is a **2D** structure with one id per 33⅓-yard chunk. Building interiors do not appear in
it at all. Measured against the shipped `data/` (2429 `.map` files, 892 distinct grid ids,
`WMOAreaTable.dbc` referencing 283 areas):

> **75 `AreaTable.dbc` areas are named by `WMOAreaTable.dbc` and by no MCNK chunk anywhere.**

Among them: **1537 Ironforge**, **1497 Undercity**, 1581 The Deadmines, 721 Gnomeregan, 718 Wailing
Caverns, 1337 Uldaman, 1477 The Temple of Atal'Hakkar, 2100 Maraudon, 2557 Dire Maul, 2159 Onyxia's
Lair, 2839 Alterac Valley, 25 Blackrock Mountain, and every named inn (Stoutlager, Gallows' End,
Deepwater Tavern, …). Standing in Ironforge, a grid-only lookup answers **1 Dun Morogh**.

## How the reference gets them

`TerrainInfo::GetAreaFlag` prefers a WMO answer and falls back to the grid:

```
VMapManager2::getAreaInfo(map, x, y, z, flags, adtId, rootId, groupId)
  └ StaticMapTree::getAreaInfo        — walk model instances whose bound contains the point
      └ ModelInstance::intersectPoint — skip MOD_M2, transform into model space
          └ WorldModel::IntersectPoint    — walk the group tree
              └ GroupModel::IsInsideObject — cast straight DOWN, keep the nearest hit
GetWMOAreaTableEntriesByTripple(rootId, adtId, groupId) → the AreaTable id
```

The triple's three fields come from three different client structures:

| reference field | client source | `WMOAreaTable.dbc` column |
|---|---|---|
| `rootId`  | the root WMO's `MOHD.RootWMOID` | `wmo_id` (`m_WMOID`) |
| `adtId`   | the placement's `MODF.nameSet` | `name_set_id` (`m_NameSetID`) |
| `groupId` | the group file's `MOGP.groupWMOID` | `wmo_group_id` (`m_WMOGroupID`) |

`adtId` belongs to the **placement**, the other two to the **model file** — so the association cannot
be recovered from geometry alone.

## Why the artifact had to change

Our `.navbvh` is one flat world-space triangle soup per ADT with a one-byte class tag per triangle
(`TERRAIN`/`WMO`/`M2` + an indoor bit). The reference keeps `rootId`/`groupId`/`mogpFlags` on the
`GroupModel` a hit belongs to and `adtId` on the `ModelSpawn` that placed it; we have neither object
at runtime. So v5 stores the association explicitly:

```
header   magic(4) version(2) kind(1) pad(1) verts(4) tris(4) groups(4)      <- 20 bytes, was 16
verts    f32[3] × verts
tris     u32[3] × tris
tags     u8     × tris
groups   { root_wmo_id: u32, name_set_id: u32, group_wmo_id: i32, mogp_flags: u32 } × groups
triGroup u32    × tris            <- index into `groups`, or NO_WMO_GROUP (u32::MAX)
                                     (terrain and M2 triangles are always NO_WMO_GROUP)
[64-aligned] the pre-built parry3d BVH, rkyv, unchanged
```

One entry per **(placement, group)** pair, because the name set is per placement. The group table
rides on `query_geometry()`'s WMO+M2 subset, so the cost is paid only on the triangles that are
actually persisted — measured on real tiles: Ironforge's ADT (41, 33) carries 170 337 query
triangles and **106** group entries; Goldshire's (49, 31) 340 475 and 331.

## The runtime chain

`CollisionBvh::area_info(point)` collapses the reference's four layers into one downward cast that
keeps the nearest WMO triangle — the same surface, because every layer of the reference chain is
also "nearest below" (`WModelAreaCallback` keeps the smallest `zDist`, `intersectPoint` the largest
`ground_Z`). M2 triangles never participate (`intersectPoint`'s `if (flags & MOD_M2) return;`), nor
does terrain (not vmap geometry at all).

`world::area_at_parts(nav, height, dbc, map_id, x, y, z)` is `GetAreaFlag`'s selection:

1. `NavMap::area_info` → the triple + the hit's `ground_z`;
2. upstream's terrain guard — reject the hit when the ground sits between the query and the model
   (`z + 2.0 > map_height && map_height > ground_z`);
3. `Dbc::wmo_area(root, adt, group, map_id)` — `WMOAreaTable.dbc` rows for the triple, filtered to
   areas whose `AreaTable.mapid` is this map, **last** match wins (the reference does not break out
   of its loop);
4. otherwise `HeightMap::area_at(x, y)`, the flat grid.

There is deliberately **no** `(rootId, adtId, -1)` fallback: upstream has one only in `GetAreaName`,
for the display string, not in `GetAreaFlag`.

## Verified against the shipped client

Extracting the real ADT and probing it (1.12.1 client, `data/dbc/WMOAreaTable.dbc`):

| point | triple | area |
|---|---|---|
| Ironforge, the Great Forge `(-4981.25, -881.54, 501.66)` | root 208, adt 0, group 3565 | **1537 Ironforge** |
| Undercity, the bank `(1595, 240, -43.1)` | root 1150, adt 1, group 3127 | **1497 Undercity** |
| Goldshire, open ground `(-9464, 62, 56)` | — | no WMO below → the grid |

## Re-extract

`NAV_FORMAT_VERSION` is bumped, so **every existing `.navtile` and `.navbvh` is rejected** (the
decoder refuses a version mismatch rather than misreading it) and must be rebuilt with
`extractor nav`. Until then a map loads no tiles, and every nav query — pathing and line of sight
included — takes its documented fail-open path (ADR 0005). There is no partial-upgrade path: the
group table sits between the tags and the 64-aligned BVH trailer, so its absence is not
distinguishable from a short file.

`.map` (terrain) and `gameobject_models.navgo` are untouched and do **not** need re-extraction.

## Known limits

- `MapData::unit_area_id` (and the other two `HeightMap::area_at_resident` callers, the `&self`
  bot-decide reads) still answer from the grid alone. `MapData` is the `Sync` half of a map and does
  not hold the `!Sync` `NavMap`, so the probe is not reachable from there; giving those callers the
  WMO answer needs the resident `LosView::area_info` threaded into the bot read path.
- `.tele` destination lookups (`world.rs`, `HeightMap::new(&maps_root, tele.map)`) read a *different*
  map's grid on demand and have no nav for it, so they stay grid-only — as they were.
