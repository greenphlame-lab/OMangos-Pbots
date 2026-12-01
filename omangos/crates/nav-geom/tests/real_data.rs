//! Real-data validation for the collision-geometry extractor (M1).
//!
//! These are `#[ignore]`d because they need a 1.12.1 client install and the extracted `data/maps`.
//! Point them with env vars and run with `--ignored`:
//!
//! ```text
//! OMANGOS_CLIENT_DIR=/path/to/WoW/Data \
//! OMANGOS_MAPS_DIR=/path/to/omangos/data/maps \
//!   cargo test -p nav-geom --test real_data -- --ignored --nocapture
//! ```
//!
//! The key assertion is the height cross-check: an extracted terrain vertex `(x, y, z)`, looked up
//! in the shipping `terrain::HeightMap` at `(x, y)`, must return `≈ z`. If the collision geometry
//! were in a different world frame than the server, this would diverge.
#![expect(
    clippy::indexing_slicing,
    clippy::disallowed_macros,
    clippy::cast_precision_loss,
    clippy::too_many_lines,
    clippy::similar_names,
    reason = "an ignored real-data diagnostic: direct indexing over our own extracted mesh, and eprintln for --nocapture output"
)]

use std::path::PathBuf;

use nav_geom::GeometryExtractor;

/// Azeroth (Eastern Kingdoms) is map id 0. Tile `Azeroth_30_54.adt` (world-Y block 30, world-X
/// block 54) is inland Eastern Kingdoms — dense terrain, present in a standard install. Its
/// `tile_of` key is `(world_x_block, world_y_block) = (54, 30)`.
const MAP_NAME: &str = "Azeroth";
const MAP_ID: u32 = 0;
const TILE: (i32, i32) = (54, 30);

fn client_dir() -> Option<PathBuf> {
    std::env::var("OMANGOS_CLIENT_DIR")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.exists())
}

fn maps_dir() -> Option<PathBuf> {
    std::env::var("OMANGOS_MAPS_DIR")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.exists())
}

#[test]
#[ignore = "needs a client install (OMANGOS_CLIENT_DIR)"]
fn terrain_tile_extracts_in_the_server_frame() {
    let Some(client) = client_dir() else {
        eprintln!("skipping: set OMANGOS_CLIENT_DIR to the client Data dir");
        return;
    };
    let mut extractor = GeometryExtractor::open(&client).expect("open client MPQ chain");
    let tile = extractor
        .extract_tile(MAP_NAME, TILE)
        .expect("extract tile")
        .expect("tile has an ADT");

    assert!(tile.tags_consistent(), "tags must align with triangles");
    assert!(
        tile.triangle_count() > 10_000,
        "a populated ADT should have many triangles, got {}",
        tile.triangle_count()
    );

    // Classify triangles by source.
    let (mut terrain_tris, mut wmo_tris, mut m2_tris, mut indoor_tris) = (0u32, 0u32, 0u32, 0u32);
    for tag in &tile.tags {
        if tag.is_terrain() {
            terrain_tris += 1;
        } else if tag.is_wmo() {
            wmo_tris += 1;
        } else if tag.is_m2() {
            m2_tris += 1;
        }
        if tag.is_indoor() {
            indoor_tris += 1;
        }
    }
    eprintln!("tris: terrain {terrain_tris}, WMO {wmo_tris} (indoor {indoor_tris}), M2 {m2_tris}");
    assert!(terrain_tris > 10_000, "expected dense terrain");
    assert!(
        wmo_tris + m2_tris > 0,
        "an inland tile should place objects"
    );

    // Object (WMO/M2) verts sit near the tile, not thousands of yards off — a gross placement-matrix
    // error (wrong `mid` flip, unswapped axes) would fling them far outside this window.
    let adt = nav_geom::ADT_SIZE;
    let (xb, yb) = (TILE.0 as f32, TILE.1 as f32);
    let (ox_hi, ox_lo) = (adt * (32.0 - xb) + 250.0, adt * (31.0 - xb) - 250.0);
    let (oy_hi, oy_lo) = (adt * (32.0 - yb) + 250.0, adt * (31.0 - yb) - 250.0);
    for (t, tag) in tile.tris.iter().zip(&tile.tags) {
        if tag.is_terrain() {
            continue;
        }
        for idx in *t {
            let v = tile.verts[idx as usize];
            assert!(
                (ox_lo..=ox_hi).contains(&v.x) && (oy_lo..=oy_hi).contains(&v.y),
                "object vertex ({}, {}) far outside tile — placement transform likely wrong",
                v.x,
                v.y
            );
        }
    }

    // Terrain bounds: every terrain vertex lies within this tile's world span widened by the one
    // quad strip each neighbour lends along the shared edge. Tile key (x_block, y_block); world X in
    // (ADT*(31-x_block), ADT*(32-x_block)], same for Y. (Objects may straddle the tile edge, so only
    // terrain is bounds-checked.) An inland tile has all four neighbours, so terrain lies beyond
    // every edge. upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadMap`
    // (`LEFT` / `RIGHT` / `TOP` / `BOTTOM`)
    let (x_hi, x_lo) = (adt * (32.0 - xb), adt * (31.0 - xb));
    let (y_hi, y_lo) = (adt * (32.0 - yb), adt * (31.0 - yb));
    let quad = adt / 128.0;
    let margin = quad + 1.0;
    let mut beyond = [0u32; 4];

    // Terrain normals point up (+Z) in the server frame — required for rerecast walkable detection.
    let mut up = 0u32;
    let mut total = 0u32;
    for (t, tag) in tile.tris.iter().zip(&tile.tags) {
        if !tag.is_terrain() {
            continue;
        }
        let (a, b, c) = (
            tile.verts[t[0] as usize],
            tile.verts[t[1] as usize],
            tile.verts[t[2] as usize],
        );
        for v in [a, b, c] {
            beyond[0] += u32::from(v.x > x_hi + 0.5);
            beyond[1] += u32::from(v.x < x_lo - 0.5);
            beyond[2] += u32::from(v.y > y_hi + 0.5);
            beyond[3] += u32::from(v.y < y_lo - 0.5);
            assert!(
                v.x >= x_lo - margin && v.x <= x_hi + margin,
                "terrain vertex X {} outside tile X ({x_lo}, {x_hi}]",
                v.x
            );
            assert!(
                v.y >= y_lo - margin && v.y <= y_hi + margin,
                "terrain vertex Y {} outside tile Y ({y_lo}, {y_hi}]",
                v.y
            );
        }
        let n = (b - a).cross(c - a);
        total += 1;
        if n.z > 0.0 {
            up += 1;
        }
    }
    assert!(total > 0, "expected terrain triangles");
    eprintln!("terrain vertices beyond the +X/-X/+Y/-Y edges: {beyond:?}");
    assert!(
        beyond.iter().all(|&n| n > 0),
        "each neighbour lends its edge strip: {beyond:?}"
    );
    assert!(
        up * 100 >= total * 95,
        "at least 95% of terrain normals should point up, got {up}/{total}"
    );

    // The decisive check: extracted TERRAIN vertex heights match the shipping server height source.
    let Some(maps) = maps_dir() else {
        eprintln!("skipping height cross-check: set OMANGOS_MAPS_DIR to data/maps");
        return;
    };
    let mut height = terrain::HeightMap::new(&maps, MAP_ID);
    let mut checked = 0u32;
    let mut worst = 0.0f32;
    for (i, (t, tag)) in tile.tris.iter().zip(&tile.tags).enumerate() {
        if !tag.is_terrain() || i % 37 != 0 {
            continue;
        }
        let v = tile.verts[t[0] as usize];
        if let Some(h) = height.height_at(v.x, v.y) {
            let err = (h - v.z).abs();
            worst = worst.max(err);
            checked += 1;
            assert!(
                err < 1.5,
                "height mismatch at ({}, {}): terrain {h} vs extracted {} (err {err})",
                v.x,
                v.y,
                v.z
            );
        }
    }
    assert!(checked > 50, "expected to cross-check many vertices");
    eprintln!("height cross-check: {checked} terrain vertices, worst error {worst:.4} yd");
}

/// The game-object display models extract, and the one the whole Sapphiron encounter turns on —
/// `GameObjectDisplayInfo` 6752 `World\Goober\G_IceBlock.mdx`, the model of GO 181247 "Ice Block"
/// summoned by spell 28535 — is present with real collision geometry.
///
/// Checked BY NUMBER against the client: 20 collision vertices / 36 triangles, spanning roughly
/// ±2 yd horizontally and z ∈ [-4.8, 24.1] in model space. A shelter that tall is what lets the
/// un-encased raid hide from Frost Breath.
///
/// upstream: `classic/contrib/vmap_extractor/vmapextract/gameobject_extract.cpp`
/// `ExtractGameobjectModels`
#[test]
#[ignore = "needs a client install (OMANGOS_CLIENT_DIR)"]
fn the_sapphiron_ice_block_display_has_collision_geometry() {
    /// `gameobject_template` 181247 "Ice Block" → `displayId`.
    const ICE_BLOCK_DISPLAY: u32 = 6752;

    let Some(client) = client_dir() else {
        eprintln!("skipping: set OMANGOS_CLIENT_DIR to the client Data dir");
        return;
    };
    let mut extractor = GeometryExtractor::open(&client).expect("open client MPQ chain");
    let models = extractor.gameobject_models().expect("extract GO models");
    eprintln!(
        "gameobject models: {} displays over {} meshes",
        models.display_count(),
        models.mesh_count()
    );
    assert!(
        models.display_count() > 100,
        "a 1.12 client has hundreds of collidable GO displays, got {}",
        models.display_count()
    );

    let block = models
        .get(ICE_BLOCK_DISPLAY)
        .expect("display 6752 (G_IceBlock) is collidable");
    assert_eq!(block.verts.len(), 20, "ice block collision vertices");
    assert_eq!(block.tris.len(), 36, "ice block collision triangles");
    let (lo, hi) = block.bounds().expect("non-empty");
    eprintln!("ice block model bounds: {lo:?} .. {hi:?}");
    assert!(
        (hi.z - lo.z) > 25.0,
        "the ice block is a tall spike; z span {}",
        hi.z - lo.z
    );
    assert!(
        (hi.x - lo.x) < 6.0 && (hi.y - lo.y) < 6.0,
        "its footprint is only a few yards across"
    );

    // The artifact the server maps at startup round-trips this exactly.
    let bytes = models.encode();
    let back = nav_geom::GameObjectModels::decode(&bytes).expect("decode artifact");
    assert_eq!(back.get(ICE_BLOCK_DISPLAY), models.get(ICE_BLOCK_DISPLAY));
}

/// The `MLIQ` liquid volumes of the WMO-only instances, straight out of the client.
///
/// These maps have **no ADT at all** (verified: 0 `<map>_<a>_<b>.adt` files in the archives), so the
/// `.map` liquid grid is empty for them and the WMO volumes are the *only* possible source of lava,
/// slime or water inside. The assertion is the resolved `LiquidType.dbc` entry.
///
/// Gnomeregan is listed with an **empty** expectation on purpose. Its 73 group files contain no
/// `MLIQ` chunk at all (checked by scanning the raw group bytes for the reversed `QILM` tag), and it
/// has no ADT either — so there is no slime anywhere in the client for that map, and the reference
/// reports no liquid there for exactly the same reason. Pinning the zero keeps that fact from being
/// mistaken for a regression later.
///
/// upstream: `classic/contrib/vmap_extractor/vmapextract/wmo.cpp` `WMOGroup::ConvertToVMAPGroupWmo`
#[test]
#[ignore = "needs a client install (OMANGOS_CLIENT_DIR)"]
fn wmo_only_instances_carry_their_liquid() {
    let Some(client) = client_dir() else {
        eprintln!("skipping: set OMANGOS_CLIENT_DIR to the client Data dir");
        return;
    };
    let mut extractor = GeometryExtractor::open(&client).expect("open client MPQ chain");

    // (map name, the LiquidType.dbc entries its liquid may resolve to; empty = it genuinely has none)
    let cases: &[(&str, &[u32])] = &[
        ("MoltenCore", &[3]),        // magma
        ("BlackrockDepths", &[3]),   // magma
        ("Blackfathom", &[1, 2]),    // water / ocean
        ("SunkenTemple", &[1, 2]),   // water / ocean
        ("GnomeragonInstance", &[]), // no MLIQ in any of its 73 groups
    ];

    for (map, allowed) in cases {
        // A WMO-only map's geometry is bucketed into ADT tiles on the first request; sweep the grid
        // and collect every liquid volume the buckets carry.
        let mut volumes = Vec::new();
        let (mut tiles, mut tris) = (0u32, 0usize);
        for tx in 0..64 {
            for ty in 0..64 {
                let Some(tile) = extractor.extract_tile(map, (tx, ty)).expect("extract") else {
                    continue;
                };
                tiles += 1;
                tris += tile.tris.len();
                volumes.extend(tile.wmo_liquids.iter().map(|v| v.grid.liquid_type));
            }
        }
        volumes.sort_unstable();
        let total = volumes.len();
        volumes.dedup();
        eprintln!("{map}: {tiles} tiles, {tris} tris, {total} liquid volumes, entries {volumes:?}");

        // Every one of these maps must at least extract, or the sweep proves nothing about liquid.
        assert!(tris > 0, "{map} extracted no geometry at all");

        if allowed.is_empty() {
            assert!(
                volumes.is_empty(),
                "{map} has no MLIQ chunk in the client, so it must yield no volumes; got {volumes:?}"
            );
            continue;
        }
        assert!(
            !volumes.is_empty(),
            "{map} is a WMO-only instance whose liquid exists nowhere else; it must carry some"
        );
        assert!(
            volumes.iter().all(|entry| allowed.contains(entry)),
            "{map} resolved entries {volumes:?}, outside the expected {allowed:?}"
        );
    }
}
