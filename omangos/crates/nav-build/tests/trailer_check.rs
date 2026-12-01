//! RC-M1 regression guard: every deployed `.navbvh` must carry a BVH trailer that deserializes under
//! the CURRENT parry version, so the runtime loads the tree (~12 ms) instead of rebuilding it
//! (~220 ms) — the CPU-pegging path `nav_build::encode_collision` was written to eliminate.
//!
//! `#[ignore]`d because it reads the (gitignored, ~1 GB) extracted `data/nav/` set — like the sibling
//! `real_navmesh.rs` tests, it is an on-demand check to run after any nav re-extraction:
//!
//! ```text
//! cargo test -p nav-build --test trailer_check -- --ignored --nocapture
//! ```
#![expect(
    clippy::disallowed_macros,
    clippy::indexing_slicing,
    reason = "an ignored real-data diagnostic using eprintln; the header bytes are length-guaranteed \
              by decode_collision_bvh having just parsed them"
)]

use std::path::PathBuf;

#[test]
#[ignore = "reads the extracted data/nav set; run after a nav re-extraction"]
fn every_deployed_tile_carries_a_deserializable_bvh_trailer() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/nav/rnav");
    if !root.exists() {
        eprintln!("skip: no extracted nav data at {}", root.display());
        return;
    }
    let mut checked = 0usize;
    let mut empty = 0usize; // tc == 0: nothing to cast against, no trailer expected
    let mut fast = 0usize; // trailer present and deserialized → the ~12 ms load path
    let mut rebuilt = 0usize; // has triangles but no readable trailer → the ~220 ms runtime rebuild
    let mut offenders: Vec<String> = Vec::new();
    for map in std::fs::read_dir(&root).expect("read nav root") {
        let mapdir = map.expect("map entry").path();
        if !mapdir.is_dir() {
            continue;
        }
        for f in std::fs::read_dir(&mapdir).expect("read map dir") {
            let p = f.expect("tile entry").path();
            if p.extension().and_then(|e| e.to_str()) != Some("navbvh") {
                continue;
            }
            let bytes = std::fs::read(&p).expect("read tile");
            let tc = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
            match nav_build::decode_collision_bvh(&bytes) {
                Ok((_, Some(_))) => fast += 1,
                Ok((_, None)) if tc == 0 => empty += 1,
                Ok((_, None)) => {
                    rebuilt += 1;
                    if offenders.len() < 20 {
                        offenders.push(format!("{} ({tc} tris)", p.display()));
                    }
                }
                Err(e) => panic!("decode error {}: {e}", p.display()),
            }
            checked += 1;
        }
    }
    eprintln!("checked={checked} fast_load={fast} empty={empty} runtime_rebuild={rebuilt}");
    for o in &offenders {
        eprintln!("  NEEDS REBUILD: {o}");
    }
    assert_eq!(
        rebuilt, 0,
        "{rebuilt} deployed tiles lack a readable BVH trailer and rebuild at runtime (RC-M1); \
         re-extract the nav data with the current extractor",
    );
}
