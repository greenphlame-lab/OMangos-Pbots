//! The dedicated game-object collision-model pass, driven end to end through the `extractor`
//! binary against a data root whose navmesh is *already built*.
//!
//! `extractor nav` skips a map whose `rnav/<map>/` is populated before it ever reaches the
//! model pass, so on a live server's `data/` the artifact could only be produced by deleting a
//! map's navmesh and rebuilding it. `extractor gameobject-models` is the path that does not.
//!
//! upstream: `classic/contrib/vmap_extractor/vmapextract/vmapexport.cpp` (`ExtractGameobjectModels`)
//! — its own binary invocation, writing the model list unconditionally, independent of any map.

use std::path::{Path, PathBuf};
use std::process::Command;

use nav_geom::GameObjectModels;
use wow_dbc::DbcTable;
use wow_dbc::vanilla_tables::game_object_display_info::{
    GameObjectDisplayInfo, GameObjectDisplayInfoKey, GameObjectDisplayInfoRow,
};
use wow_mpq::ArchiveBuilder;

/// The display row the fixture client offers.
const DISPLAY_ID: u32 = 4001;
/// How `GameObjectDisplayInfo.dbc` spells the model (1.12 stores `.mdx`)…
const MODEL_REF: &str = r"World\TestGeneric\IceBlock\IceBlock.mdx";
/// …and the `.m2` the extractor must resolve it to.
const MODEL_FILE: &str = r"World\TestGeneric\IceBlock\IceBlock.m2";
/// The already-built navmesh tile the pass must leave strictly alone.
const RNAV_TILE_BYTES: &[u8] = b"pre-existing navmesh tile";

/// A private scratch directory, wiped so a re-run starts clean.
fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("extractor-gomodels-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("creating the scratch directory");
    dir
}

/// A minimal classic (`MD20`, version 256) M2 carrying one collision triangle.
///
/// The collision arrays live at header offset `0xEC` as `indexCount`, `indicesPosition`,
/// `vertexCount`, `verticesPosition` — see `crates/nav-geom/src/m2.rs`. Three distinct vertices
/// keep the bounds non-degenerate, which is what stops the extractor discarding the display.
fn collidable_m2() -> Vec<u8> {
    const HEADER_LEN: usize = 0x100;
    const INDICES_AT: u32 = 0x100;
    const VERTICES_AT: u32 = 0x108;

    let mut bytes = vec![0u8; HEADER_LEN];
    bytes.splice(0..4, *b"MD20");
    bytes.splice(4..8, 256u32.to_le_bytes());
    bytes.splice(0xEC..0xF0, 3u32.to_le_bytes());
    bytes.splice(0xF0..0xF4, INDICES_AT.to_le_bytes());
    bytes.splice(0xF4..0xF8, 3u32.to_le_bytes());
    bytes.splice(0xF8..0xFC, VERTICES_AT.to_le_bytes());

    // Indices at 0x100 (three u16), then two pad bytes to reach 0x108.
    for index in [0u16, 1, 2] {
        bytes.extend_from_slice(&index.to_le_bytes());
    }
    bytes.extend_from_slice(&[0, 0]);
    // Vertices at 0x108 (three C3Vectors).
    for vertex in [[0.0f32, 0.0, 0.0], [2.0f32, 0.0, 0.0], [0.0f32, 3.0, 4.0]] {
        for component in vertex {
            bytes.extend_from_slice(&component.to_le_bytes());
        }
    }
    bytes
}

/// `GameObjectDisplayInfo.dbc` with the single row pointing at [`MODEL_REF`].
fn display_info_dbc() -> Vec<u8> {
    let table = GameObjectDisplayInfo {
        rows: vec![GameObjectDisplayInfoRow {
            id: GameObjectDisplayInfoKey::new(DISPLAY_ID),
            model_name: MODEL_REF.to_owned(),
            sound_entry: [0; 10],
        }],
    };
    let mut bytes = Vec::new();
    table.write(&mut bytes).expect("writing the fixture DBC");
    bytes
}

/// Lays out `<root>/Data/dbc.MPQ` holding the fixture DBC and its model.
fn fixture_client(root: &Path) -> PathBuf {
    let data = root.join("Data");
    std::fs::create_dir_all(&data).expect("creating the fixture client Data directory");
    ArchiveBuilder::new()
        .add_file_data(
            display_info_dbc(),
            r"DBFilesClient\GameObjectDisplayInfo.dbc",
        )
        .add_file_data(collidable_m2(), MODEL_FILE)
        .build(data.join("dbc.MPQ"))
        .expect("building the fixture MPQ");
    root.to_path_buf()
}

/// Lays out a data root that already has a built navmesh for one map, returning the tile path.
fn built_data_root(root: &Path) -> PathBuf {
    let map_dir = root.join("nav").join("rnav").join("Azeroth");
    std::fs::create_dir_all(&map_dir).expect("creating the fixture rnav directory");
    let tile = map_dir.join("32_48.navtile");
    std::fs::write(&tile, RNAV_TILE_BYTES).expect("writing the fixture navmesh tile");
    tile
}

/// Runs `extractor gameobject-models --client <client> --out <out>`.
fn run_pass(client: &Path, out: &Path) {
    let status = Command::new(env!("CARGO_BIN_EXE_extractor"))
        .arg("gameobject-models")
        .arg("--client")
        .arg(client)
        .arg("--out")
        .arg(out)
        .status()
        .expect("spawning the extractor");
    assert!(status.success(), "extractor exited with {status}");
}

#[test]
fn produces_the_artifact_against_an_already_built_data_root() {
    let root = scratch("built");
    let client = fixture_client(&root.join("client"));
    let out = root.join("data");
    let tile = built_data_root(&out);

    run_pass(&client, &out);

    let artifact = out.join("nav").join("gameobject_models.navgo");
    let bytes = std::fs::read(&artifact).expect("the gameobject model artifact must exist");
    let models = GameObjectModels::decode(&bytes).expect("decoding the artifact");
    assert_eq!(
        models.display_count(),
        1,
        "the fixture display is collidable"
    );
    let mesh = models
        .get(DISPLAY_ID)
        .expect("the fixture display resolves to a mesh");
    assert_eq!(mesh.tris.len(), 1, "the M2's single collision triangle");

    // The already-built navmesh must be untouched: this pass never rebuilds or deletes nav data.
    assert_eq!(
        std::fs::read(&tile).expect("reading the fixture navmesh tile"),
        RNAV_TILE_BYTES,
        "the built navmesh tile must survive the model pass byte for byte"
    );
}

#[test]
fn regenerates_a_stale_artifact() {
    let root = scratch("stale");
    let client = fixture_client(&root.join("client"));
    let out = root.join("data");
    built_data_root(&out);

    // An operator re-extracting after a client patch has an artifact already on disk; the
    // dedicated pass must replace it rather than leave the stale one, matching the reference's
    // unconditional `fopen(..., "wb")` in `exportGameobjectModels`.
    let artifact = out.join("nav").join("gameobject_models.navgo");
    std::fs::write(&artifact, b"stale artifact from an older client")
        .expect("seeding a stale artifact");

    run_pass(&client, &out);

    let bytes = std::fs::read(&artifact).expect("reading the regenerated artifact");
    let models = GameObjectModels::decode(&bytes).expect("the stale bytes must have been replaced");
    assert_eq!(
        models.display_count(),
        1,
        "the fixture display is collidable"
    );
}
