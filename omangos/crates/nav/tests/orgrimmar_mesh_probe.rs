//! Offline navmesh probe for the "bot sinks under Orgrimmar" bug. Loads a built navmesh and maps the
//! walkable surface around a real coordinate (read off the client `player.position`).
//!
//! ```text
//! NAV_DIR=$PWD/data/nav NAV_MAP=Kalimdor PROBE_X=1395 PROBE_Y=-4367 PROBE_Z=25 \
//!   [PROBE_TO_X=.. PROBE_TO_Y=.. PROBE_TO_Z=..] \
//!   cargo test -p nav --test orgrimmar_mesh_probe -- --ignored --nocapture
//! ```

// This is a manual diagnostic probe (run with --nocapture); println! is how it reports, and a few
// pedantic lints (lossy small-int casts, format-into-string) are noise in throwaway probe output.
#![expect(
    clippy::disallowed_macros,
    clippy::cast_precision_loss,
    clippy::format_push_string
)]

use std::path::{Path, PathBuf};

use nav::NavMap;

fn env_f32(key: &str) -> Option<f32> {
    std::env::var(key).ok()?.trim().parse().ok()
}

/// The nav data root: `NAV_DIR` when set, else the repository's own `data/nav`.
///
/// The default used to be the bare relative `"data/nav"`, which is a trap: an integration test runs
/// with its **package** root as the working directory, so that resolved to `crates/nav/data/nav` —
/// a path that never exists. The facade treats a missing nav directory as the documented fail-open
/// case, so the probe then reported "off-mesh" at every coordinate on a machine whose artifacts were
/// perfectly good, and the natural reading of that output was that the navmesh was broken. Resolve
/// against the workspace root instead, and say which directory was used.
fn nav_data_root() -> PathBuf {
    if let Ok(dir) = std::env::var("NAV_DIR") {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| dir.join("Cargo.toml").is_file() && dir.join("data/nav/rnav").is_dir())
        .map_or_else(|| PathBuf::from("data/nav"), |root| root.join("data/nav"))
}

#[test]
#[ignore = "needs a built navmesh (NAV_DIR) and a real coordinate (PROBE_X/Y/Z)"]
fn probe_navmesh_at_coordinate() {
    let nav_dir = nav_data_root();
    let map = std::env::var("NAV_MAP").unwrap_or_else(|_| "Kalimdor".into());
    let (cx, cy, cz) = (
        env_f32("PROBE_X").expect("set PROBE_X"),
        env_f32("PROBE_Y").expect("set PROBE_Y"),
        env_f32("PROBE_Z").expect("set PROBE_Z"),
    );

    let mut nav = NavMap::load(&nav_dir, &map).expect("nav map loads");
    // Which directory and how much of it is actually there — the first thing to check when the grid
    // below comes back all "off". An empty tile list means the probe found no data, not that the
    // navmesh has no surface here.
    let available = nav.available_tiles();
    println!(
        "\nnav dir: {} ({} tiles on disk for {map})",
        nav_dir.display(),
        available.len()
    );
    assert!(
        !available.is_empty(),
        "no nav artifacts for {map} under {} — the probe would report off-mesh everywhere \
         regardless of the navmesh. Set NAV_DIR, or build them with `extractor nav`.",
        nav_dir.display()
    );
    // `NavMap::load` no longer preloads and `ensure_loaded` only POSTS a build — it returns before
    // the tile is resident, and every query until then takes the fail-open path. A probe that asked
    // once and printed the answer reported "off-mesh" everywhere regardless of the artifacts on
    // disk, which is worse than no diagnostic at all. Each `ensure_loaded` drains completed builds,
    // so poll until the tile answers or the wait expires.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        nav.ensure_loaded(cx, cy);
        if nav.height_at(cx, cy, cz).is_some() || std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    println!("\n=== navmesh surface map: {map} around ({cx:.1}, {cy:.1}), Z-hint {cz:.1} ===");
    // A grid of `height_at(hint = cz)` at 1-yd steps: shows where the player's surface (≈cz) exists
    // vs. where the nearest mesh layer drops to something lower (the layer the bot sinks onto).
    // '.' = on the hinted surface (±1.5y); a number = how far the nearest layer is BELOW the hint.
    println!("  rows = +Y (north) down to -Y; cols = -X (west) to +X (east); center = the coord\n");
    for dy in (-5..=5).rev() {
        let mut row = String::new();
        for dx in -5..=5 {
            let (x, y) = (cx + dx as f32, cy + dy as f32);
            match nav.height_at(x, y, cz) {
                Some(h) if (h - cz).abs() <= 1.5 => row.push_str("   .  "),
                Some(h) => row.push_str(&format!("{:+5.1} ", h - cz)),
                None => row.push_str("  off "),
            }
        }
        let mark = if dy == 0 { "  <- center row" } else { "" };
        println!("  {row}{mark}");
    }

    println!("\n  layers directly under center (1395-ish):");
    for hint in [cz + 60.0, cz, cz - 10.0, -500.0] {
        match nav.height_at(cx, cy, hint) {
            Some(h) => println!("    height_at(hint={hint:>7.1}) -> {h:.2}"),
            None => println!("    height_at(hint={hint:>7.1}) -> off-mesh"),
        }
    }

    // Reachability: can the bot path from where it sank back to the player, and at what Z?
    if let (Some(tx), Some(ty), Some(tz)) = (
        env_f32("PROBE_TO_X"),
        env_f32("PROBE_TO_Y"),
        env_f32("PROBE_TO_Z"),
    ) {
        println!(
            "\n  find_path (SPARSE corners) ({cx:.1},{cy:.1},{cz:.1}) -> ({tx:.1},{ty:.1},{tz:.1}):"
        );
        match nav.find_path((cx, cy, cz), (tx, ty, tz)) {
            Some(path) => {
                for (i, (px, py, pz)) in path.iter().enumerate() {
                    println!("    [{i}] ({px:.2}, {py:.2}, {pz:.2})");
                }
            }
            None => {
                println!("    NONE — no corridor (movement would use the straight-line fallback)");
            }
        }

        println!(
            "\n  find_path_smooth (DENSE, surface-hugging) ({cx:.1},{cy:.1},{cz:.1}) -> ({tx:.1},{ty:.1},{tz:.1}):"
        );
        match nav.find_path_smooth((cx, cy, cz), (tx, ty, tz)) {
            Some(path) => {
                println!(
                    "    {} points (vs sparse above); first/last + step Δ:",
                    path.len()
                );
                let mut prev: Option<(f32, f32, f32)> = None;
                for (i, &(px, py, pz)) in path.iter().enumerate() {
                    let step = prev.map_or(0.0, |(qx, qy, _)| (px - qx).hypot(py - qy));
                    println!("    [{i}] ({px:.2}, {py:.2}, {pz:.2})  step={step:.2}y");
                    prev = Some((px, py, pz));
                }
            }
            None => println!("    NONE — smooth walk failed (caller falls back to find_path)"),
        }
    }
    println!("=== end ===\n");
}
