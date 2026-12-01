//! Diagnostic probe for the Orgrimmar city / transport nav-routing gap (RC-M2).
//!
//! Run with: `cargo test -p nav --test org_nav_probe -- --ignored --nocapture`
//!
//! It answers the "missing mesh DATA vs QUERY bug" question: it loads the whole
//! Kalimdor navmesh, confirms Orgrimmar points are on-mesh, and then measures how
//! far `find_path` can actually route from the Orgrimmar inn. If near on-mesh
//! targets already fail, it is a query/connectivity bug; if only far ones fail,
//! it is cross-tile stitching.
#![expect(clippy::disallowed_macros)]
// a `--nocapture` diagnostic: eprintln is its whole output
// A coordinate-heavy diagnostic: server X/Y/Z, ADT indices and tile spans are cast between i32/f32/usize
// and mesh arrays are indexed directly for probe arithmetic and printing — the pedantic/restriction
// lints below are pure noise in a `--nocapture` diagnostic, not shipped code.
#![expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::collapsible_if,
    clippy::too_many_lines,
    clippy::items_after_statements,
    clippy::imprecise_flops,
    clippy::manual_midpoint,
    clippy::doc_markdown
)]

use nav::NavMap;
use std::path::PathBuf;

fn nav_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/nav")
}

#[test]
#[ignore = "needs the real data/nav artifacts; run explicitly"]
fn probe_org_nav() {
    let mut nav = NavMap::load(&nav_dir(), "Kalimdor").expect("load Kalimdor nav");
    let tiles = nav.load_all().expect("load_all");
    eprintln!("== Kalimdor: {tiles} tiles with nav data ==");

    // Orgrimmar inn (server coords, confirmed live from bot Omascon).
    let inn = (1634.0_f32, -4440.0_f32, 15.6_f32);
    eprintln!(
        "inn height_at        : {:?}",
        nav.height_at(inn.0, inn.1, inn.2)
    );
    eprintln!("inn wmo area info    : {:?}", nav.area_info(inn));
    eprintln!("inn indoors          : {:?}", nav.is_indoors(inn));

    // Reachability scan: sample on-mesh targets within an increasing radius and
    // measure how often find_path returns a real corridor. Uses random_point_around
    // so every target is a genuine walkable mesh point — a find_path failure is
    // then a routing failure, not a bad coord.
    for r in [15.0_f32, 30.0, 60.0, 120.0, 250.0, 500.0, 1000.0, 2000.0] {
        let mut sampled = 0;
        let mut routed = 0;
        let mut smooth = 0;
        for _ in 0..12 {
            let Some(tgt) = nav.random_point_around(inn, r) else {
                continue;
            };
            sampled += 1;
            if nav.find_path(inn, tgt).is_some_and(|p| p.len() >= 2) {
                routed += 1;
            }
            if nav.find_path_smooth(inn, tgt).is_some_and(|p| p.len() >= 2) {
                smooth += 1;
            }
        }
        eprintln!(
            "r<={r:>6}: on-mesh sampled={sampled:>2}  find_path ok={routed:>2}/12  smooth ok={smooth:>2}/12"
        );
    }

    // Directional far legs toward the Orgrimmar exit / Barrens (where the Ratchet
    // boat + a grind route live) — the kind of leg Omascon needed and couldn't
    // walk. Report on-mesh status of the target and whether a route exists.
    let far_targets = [
        ("valley-of-strength AH-ish", (1680.0_f32, -4360.0, 20.0)),
        ("org gate / drag south", (1400.0, -4560.0, 25.0)),
        ("org east exit toward Barrens", (700.0, -4300.0, 25.0)),
        // The ACTUAL dock stop-nodes the bot walks to (from TaxiPathNode.dbc,
        // flags&2). These are the zeppelin DECK positions (Z=71.9), ~26yd to the
        // side of the platform where a player stands — over open air beside the
        // tower. If find_path can't reach them, that is why the bot holds at the
        // inn "walking to dock".
        ("STOP 302 Org<->UC deck", (1318.1, -4658.0, 71.9)),
        ("STOP 285 Grom'gol<->Org deck", (1360.9, -4631.3, 71.9)),
        // The player-reachable platform for comparison (proven routable earlier).
        ("platform (player stood here)", (1341.28, -4639.23, 53.54)),
    ];
    for (label, tgt) in far_targets {
        let on_mesh = nav.height_at(tgt.0, tgt.1, tgt.2);
        let los = nav.line_of_sight(inn, tgt, nav::IGNORE_M2);
        let path = nav.find_path(inn, tgt).map(|p| p.len());
        let smooth = nav.find_path_smooth(inn, tgt).map(|p| p.len());
        eprintln!(
            "{label:>32}: on_mesh={on_mesh:?}  LoS={los}  find_path={path:?}  smooth={smooth:?}"
        );
    }

    // THROUGH-WALL REPRO: inn -> zeppelin platform. A correct route exits the inn door and detours
    // around buildings (path length >> straight-line). A path that clips through walls is nearly
    // straight (ratio ~1). Dump the corridor's turn count + length ratio to tell them apart.
    // Org inn -> zeppelin tower platform: the maintainer reports a wild up/down/under-ground path.
    // Dump the full smooth Z profile to see every level-change.
    // Inn -> tabard vendor: the maintainer reports it cheats and jumps UP several metres instead of
    // walking around. A clean path stays near the surface Z (15..26); a jump spikes far above.
    let tabard = (1576.6_f32, -4294.6, 26.3);
    let inn_t = (1637.6_f32, -4446.2, 15.7);
    match nav.find_path_smooth(inn_t, tabard) {
        None => eprintln!("== inn -> tabard: None"),
        Some(p) => {
            let hi = p.iter().map(|q| q.2).fold(f32::MIN, f32::max);
            let zs: Vec<i32> = p.iter().map(|q| q.2.round() as i32).collect();
            eprintln!(
                "== inn -> tabard: {} pts, max Z={hi:.0} (>>26 = jumps up), Z: {zs:?}",
                p.len()
            );
        }
    }

    // Maintainer's seam-detour repro: inn -> a point just across a sub-mesh boundary. A clean path is
    // near straight (length ~= straight-line); a seam-detour zigzags (ratio >> 1). Dump corner XY.
    let seam_src = (1639.5_f32, -4443.7, 15.7);
    for (label, dst) in [
        ("seam A", (1531.1_f32, -4412.5, 12.9)),
        ("seam B", (1528.1_f32, -4424.3, 14.1)),
    ] {
        match nav.find_path(seam_src, dst) {
            None => eprintln!("== {label} {dst:?}: None"),
            Some(p) => {
                let straight = ((dst.0 - seam_src.0).powi(2) + (dst.1 - seam_src.1).powi(2)).sqrt();
                let mut len = 0.0f32;
                for w in p.windows(2) {
                    len += ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
                }
                let xy: Vec<(i32, i32)> = p.iter().map(|q| (q.0 as i32, q.1 as i32)).collect();
                eprintln!(
                    "== {label} -> {dst:?}: {} corners, len {len:.0} vs straight {straight:.0} (ratio {:.2}) XY: {xy:?}",
                    p.len(),
                    len / straight
                );
            }
        }
    }

    let inn2 = (1639.1_f32, -4444.0, 15.7);
    let tower = (1324.3_f32, -4645.1, 54.5);
    eprintln!("== inn -> zeppelin tower {inn2:?} -> {tower:?} ==");
    match nav.find_path_smooth(inn2, tower) {
        None => eprintln!("    smooth: None"),
        Some(p) => {
            let zs: Vec<i32> = p.iter().map(|q| q.2.round() as i32).collect();
            eprintln!("    smooth {} pts, Z path: {zs:?}", p.len());
        }
    }

    // The maintainer's two near-identical legs: same start, destinations 7yd apart, one routes fine
    // and the other dives under the WMO. Sweep each destination's surfaces + dump both corridors' Z.
    let start: (f32, f32, f32) = (1366.8, -4372.6, 26.4);
    let dests = [
        ("GOOD dest", (1452.2_f32, -4421.4, 25.6)),
        ("BAD dest ", (1460.2_f32, -4420.2, 25.6)),
    ];
    for (label, dst) in dests {
        eprintln!("== {label} {dst:?}: surfaces at dest ==");
        let mut found: Vec<f32> = Vec::new();
        for hint in [-10.0_f32, 0.0, 8.0, 16.0, 26.0, 40.0] {
            if let Some(z) = nav.height_at(dst.0, dst.1, hint) {
                if !found.iter().any(|&f| (f - z).abs() < 1.0) {
                    found.push(z);
                }
            }
        }
        found.sort_by(f32::total_cmp);
        eprintln!("    dest surfaces: {found:?}");
        if let Some(p) = nav.find_path_smooth(start, dst) {
            let min_z = p.iter().map(|q| q.2).fold(f32::MAX, f32::min);
            let max_z = p.iter().map(|q| q.2).fold(f32::MIN, f32::max);
            eprintln!(
                "    smooth: {} pts, Z range [{min_z:.1}, {max_z:.1}] (dips far below 25 => under the WMO)",
                p.len()
            );
        } else {
            eprintln!("    smooth: None");
        }
    }

    // INN-CREVICE REPRO: walk from inside the inn toward the innkeeper spot (the
    // saved crevice coord (1634,-4439), at the FLOOR Z ~15). If the smooth
    // corridor dips to Z ~ -2.8, find_path_smooth is snapping onto the
    // disconnected crevice poly ~18yd under the floor — the "bot drops under the
    // inn and disappears" bug.
    let inn_interior = (1650.0_f32, -4410.0, 17.0);
    let innkeeper = (1634.0_f32, -4439.4, 15.0);
    eprintln!("== inn-crevice repro: inn_interior -> innkeeper ==");
    eprintln!(
        "  innkeeper height_at(floor Z hint): {:?}",
        nav.height_at(innkeeper.0, innkeeper.1, innkeeper.2)
    );
    eprintln!(
        "  innkeeper height_at(crevice Z hint): {:?}",
        nav.height_at(innkeeper.0, innkeeper.1, -2.8)
    );

    // STACKED-SURFACE SWEEP: sweep height hints at the valley points where the inn->tabard corridor
    // dips. Multiple distinct surfaces at one XY = a buried artifact stacked under the real floor (the
    // "path under the hill" source); a single surface = real ground.
    eprintln!("== stacked-surface sweep (Org valley) ==");
    let sweep_pts = [
        ("inn floor", 1636.6_f32, -4442.2),
        ("corridor dip", 1589.6, -4400.0),
        ("AH-ish", 1650.0, -4459.0),
        ("tabard", 1521.7, -4352.3),
    ];
    for (label, x, y) in sweep_pts {
        let mut found: Vec<f32> = Vec::new();
        for hint in [-10.0_f32, 0.0, 8.0, 16.0, 25.0, 40.0, 55.0] {
            if let Some(z) = nav.height_at(x, y, hint) {
                if !found.iter().any(|&f| (f - z).abs() < 1.0) {
                    found.push(z);
                }
            }
        }
        found.sort_by(f32::total_cmp);
        eprintln!(
            "  {label:>14} ({x:.0},{y:.0}): {} surface(s) {found:?}",
            found.len()
        );
    }
    if let Some(corridor) = nav.find_path_smooth(inn_interior, innkeeper) {
        let min_z = corridor.iter().map(|p| p.2).fold(f32::MAX, f32::min);
        let max_z = corridor.iter().map(|p| p.2).fold(f32::MIN, f32::max);
        eprintln!(
            "  smooth corridor: {} pts, Z range [{min_z:.2}, {max_z:.2}]",
            corridor.len()
        );
        for (i, p) in corridor.iter().enumerate() {
            if p.2 < 5.0 {
                eprintln!("    pt[{i}] DIPS to ({:.1},{:.1},{:.2})", p.0, p.1, p.2);
            }
        }
    } else {
        eprintln!("  smooth corridor: None");
    }

    // CITY-EXIT REPRO: Tathih (grind bot) at the Org AH tried to reach a grind
    // spot SW of Org but blacklisted the gate area — can it path out at all?
    let tathih = (1689.0_f32, -4380.0, 24.0);
    let exits = [
        ("Tathih -> grind dest SW", (1497.0_f32, -4744.0, 18.0)),
        ("Tathih -> gate area (blacklisted)", (1465.0, -4700.0, 18.0)),
        ("Tathih -> just past gate", (1300.0, -4560.0, 25.0)),
    ];
    eprintln!("== city-exit repro (from Org AH {tathih:?}) ==");
    for (label, tgt) in exits {
        let on_mesh = nav.height_at(tgt.0, tgt.1, tgt.2);
        let smooth = nav.find_path_smooth(tathih, tgt).map(|p| p.len());
        let plain = nav.find_path(tathih, tgt).map(|p| p.len());
        eprintln!("  {label:>34}: on_mesh={on_mesh:?} find_path={plain:?} smooth={smooth:?}");
    }
}

/// Floods reachability from the Orgrimmar inn-floor polygon and reports how far below it the graph
/// still reaches (buried welds) + whether the Cleft of Shadow survives the occlusion cull.
#[test]
#[ignore = "needs the real data/nav artifacts; run explicitly"]
fn probe_org_layer_connectivity() {
    let mut nav = NavMap::load(&nav_dir(), "Kalimdor").expect("load");
    nav.load_all().expect("load_all");
    let Some((_, mesh)) = nav
        .debug_resident_tiles()
        .find(|((tx, ty), _)| *tx == 28 && *ty == 40)
    else {
        eprintln!("Org tile (28,40) not resident");
        return;
    };
    let mut poly_z: std::collections::HashMap<u32, f32> = std::collections::HashMap::new();
    for t in mesh.debug_surface() {
        let z = (t.verts[0].z + t.verts[1].z + t.verts[2].z) / 3.0;
        poly_z.entry(t.poly).or_insert(z);
    }
    let seed = mesh
        .poly_at((1637.0, -4442.0, 15.4))
        .expect("inn floor poly");
    let seed_z = poly_z.get(&seed).copied().unwrap_or(15.4);
    let reach = mesh.reachable_from(seed);
    let cleft = mesh.poly_at((1800.7, -4374.5, -17.3));
    let cleft_reachable = cleft.is_some_and(|c| reach.get(c as usize).copied().unwrap_or(false));
    let (mut reachable, mut buried) = (0u32, 0u32);
    let mut min_z = f32::MAX;
    for (p, &r) in reach.iter().enumerate() {
        if !r {
            continue;
        }
        reachable += 1;
        if let Some(&z) = poly_z.get(&(p as u32)) {
            min_z = min_z.min(z);
            if z < seed_z - 8.0 {
                buried += 1;
            }
        }
    }
    eprintln!("== Org layer connectivity: seed @ Z{seed_z:.1} ==");
    eprintln!("   reachable={reachable}; >8yd-below-seed={buried}; lowest reachable Z={min_z:.1}");
    eprintln!("   Cleft of Shadow (Neeru Z-17.3) reachable = {cleft_reachable} (MUST stay true)");
}

/// Dumps the raw COLLISION surfaces (all tags) stacked over the zeppelin tower, to see whether a ramp
/// from the ground to the platform exists in the geometry at all, and if so what tag it carries (an M2
/// ramp is excluded from the walkable input; a WMO ramp over 50° is dropped by the slope filter).
#[test]
#[ignore = "needs the real data/nav artifacts; run explicitly"]
fn probe_tower_collision() {
    let bytes = std::fs::read(nav_dir().join("rnav/Kalimdor/29_40.navbvh")).expect("read navbvh");
    let cd = nav_build::decode_collision(&bytes).expect("decode");
    // Every collision triangle whose centroid is within `R` of the tower centre, by Z + tag.
    let (cx, cy) = (1324.3_f32, -4645.1);
    let mut hits: Vec<(f32, &'static str)> = Vec::new();
    for (tri, &tag) in cd.tris.iter().zip(&cd.tags) {
        let vs = [
            cd.verts[tri[0] as usize],
            cd.verts[tri[1] as usize],
            cd.verts[tri[2] as usize],
        ];
        let mx = (vs[0][0] + vs[1][0] + vs[2][0]) / 3.0;
        let my = (vs[0][1] + vs[1][1] + vs[2][1]) / 3.0;
        if (mx - cx).hypot(my - cy) < 14.0 {
            let mz = (vs[0][2] + vs[1][2] + vs[2][2]) / 3.0;
            let t = nav_geom::TriTag::from_bits(tag);
            let src = if t.is_wmo() {
                "WMO"
            } else if t.is_m2() {
                "M2"
            } else {
                "TERRAIN"
            };
            hits.push((mz, src));
        }
    }
    // Slope distribution of WMO ramp-band surfaces (Z 28..52): a walkable ramp is <50deg from
    // horizontal; if most are steeper, the 50deg slope filter is why recast drops it.
    let (mut walkable, mut steep) = (0u32, 0u32);
    let mut min_slope = 90.0_f32;
    for (tri, &tag) in cd.tris.iter().zip(&cd.tags) {
        if !nav_geom::TriTag::from_bits(tag).is_wmo() {
            continue;
        }
        let vs = [
            cd.verts[tri[0] as usize],
            cd.verts[tri[1] as usize],
            cd.verts[tri[2] as usize],
        ];
        let mx = (vs[0][0] + vs[1][0] + vs[2][0]) / 3.0;
        let my = (vs[0][1] + vs[1][1] + vs[2][1]) / 3.0;
        let mz = (vs[0][2] + vs[1][2] + vs[2][2]) / 3.0;
        if (mx - cx).hypot(my - cy) >= 14.0 || !(28.0..52.0).contains(&mz) {
            continue;
        }
        // Triangle normal; slope = angle between normal and vertical (z-up).
        let e1 = [
            vs[1][0] - vs[0][0],
            vs[1][1] - vs[0][1],
            vs[1][2] - vs[0][2],
        ];
        let e2 = [
            vs[2][0] - vs[0][0],
            vs[2][1] - vs[0][1],
            vs[2][2] - vs[0][2],
        ];
        let nz = e1[0] * e2[1] - e1[1] * e2[0];
        let nlen = (e1[1] * e2[2] - e1[2] * e2[1])
            .hypot(e1[2] * e2[0] - e1[0] * e2[2])
            .hypot(nz);
        if nlen < 1e-6 {
            continue;
        }
        let slope = (nz.abs() / nlen).clamp(0.0, 1.0).acos().to_degrees();
        min_slope = min_slope.min(slope);
        if slope <= 50.0 {
            walkable += 1;
        } else {
            steep += 1;
        }
    }
    eprintln!(
        "== tower ramp band (Z28..52) WMO slopes: walkable(<=50deg)={walkable} steep(>50deg)={steep} min_slope={min_slope:.0}deg =="
    );

    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Histogram by 5yd Z band + tag mix.
    eprintln!("== tower collision surfaces within 14yd of centre (bottom→top) ==");
    let mut band = f32::MIN;
    let (mut wmo, mut m2, mut terr) = (0u32, 0u32, 0u32);
    for (z, src) in &hits {
        if *z > band + 5.0 {
            if wmo + m2 + terr > 0 {
                eprintln!("   Z~{band:>6.0}: WMO={wmo} M2={m2} TERRAIN={terr}");
            }
            band = (*z / 5.0).floor() * 5.0;
            (wmo, m2, terr) = (0, 0, 0);
        }
        match *src {
            "WMO" => wmo += 1,
            "M2" => m2 += 1,
            _ => terr += 1,
        }
    }
    eprintln!("   Z~{band:>6.0}: WMO={wmo} M2={m2} TERRAIN={terr}");
    eprintln!("   (a ramp = a continuous stack of surfaces from the ground band up to ~54)");
}

/// Distinguishes "cross-ADT stitching gap" from "find_path range limit" on the Org→Crossroads route:
/// sweeps find_path from the inn to points at increasing distance toward Crossroads. If it works up to
/// ~1500yd then stops, that's the by-design range cap (long trips take a taxi); if it fails at a
/// specific nearer boundary, that's a stitching gap.
#[test]
#[ignore = "needs the real data/nav artifacts; run explicitly"]
fn probe_org_to_crossroads() {
    let mut nav = NavMap::load(&nav_dir(), "Kalimdor").expect("load");
    nav.load_all().expect("load_all");
    let inn = (1634.0_f32, -4440.0, 15.6);
    // Unit direction inn -> Crossroads (~ -450, -2600).
    let (dx, dy) = (-0.75_f32, 0.66);
    eprintln!("== inn -> Crossroads distance sweep (find_path) ==");
    for dist in [
        200.0_f32, 500.0, 800.0, 1100.0, 1400.0, 1800.0, 2500.0, 4000.0,
    ] {
        let (x, y) = (inn.0 + dx * dist, inn.1 + dy * dist);
        // Find the ground Z by sampling a few hints.
        let onm = [40.0_f32, 20.0, 10.0, 60.0, 100.0]
            .into_iter()
            .find_map(|h| nav.height_at(x, y, h));
        let tz = onm.unwrap_or(30.0);
        let fp = nav.find_path(inn, (x, y, tz)).map(|p| p.len());
        eprintln!("  ~{dist:>5.0}yd ({x:>6.0},{y:>6.0}) on_mesh={onm:?} find_path={fp:?}");
    }
}

/// Diagnoses the zeppelin-tower platform disconnection: floods reachability from the PLATFORM polygon
/// and reports its connected-component size + Z span (a tiny high-Z island = the ramp isn't walkable /
/// the tower WMO isn't stitched to the ground), and sweeps surfaces up the tower to see the ramp.
#[test]
#[ignore = "needs the real data/nav artifacts; run explicitly"]
fn probe_zeppelin_tower() {
    let mut nav = NavMap::load(&nav_dir(), "Kalimdor").expect("load");
    nav.load_all().expect("load_all");
    // The maintainer's exact ground->platform leg: does the ramp path climb cleanly now?
    let ground = (1326.1_f32, -4604.0, 24.2);
    let platform = (1325.8_f32, -4647.4, 54.5);
    match nav.find_path_smooth(ground, platform) {
        None => eprintln!("== ground -> platform: None"),
        Some(p) => {
            let zs: Vec<i32> = p.iter().map(|q| q.2.round() as i32).collect();
            eprintln!("== ground -> platform: {} pts, Z: {zs:?}", p.len());
        }
    }
    match nav.find_path(ground, platform) {
        None => eprintln!("   ground->platform find_path (coarse): None"),
        Some(p) => {
            let zs: Vec<i32> = p.iter().map(|q| q.2.round() as i32).collect();
            eprintln!(
                "   ground->platform find_path (coarse) corner Z: {zs:?} (gradual=ramp, jumpy=weld)"
            );
        }
    }
    // Sweep the tower FIRST (nav.height_at needs &mut, before the immutable tile borrow below).
    eprintln!("== zeppelin tower surfaces (centre + ring) ==");
    for (label, x, y) in [
        ("centre", 1324.3_f32, -4645.1),
        ("+x", 1334.0, -4645.1),
        ("-x", 1314.0, -4645.1),
        ("+y", 1324.3, -4635.0),
        ("-y", 1324.3, -4655.0),
    ] {
        let mut zs: Vec<f32> = Vec::new();
        for hint in [10.0_f32, 20.0, 30.0, 40.0, 50.0, 55.0, 60.0, 71.0] {
            if let Some(z) = nav.height_at(x, y, hint) {
                if !zs.iter().any(|&f| (f - z).abs() < 1.5) {
                    zs.push(z);
                }
            }
        }
        zs.sort_by(f32::total_cmp);
        eprintln!("  {label:>7} ({x:.0},{y:.0}): {zs:?}");
    }
    // Tower platform is in ADT tile (29,40).
    let Some((_, mesh)) = nav
        .debug_resident_tiles()
        .find(|((tx, ty), _)| *tx == 29 && *ty == 40)
    else {
        eprintln!("tower tile (29,40) not resident");
        return;
    };
    let mut poly_z: std::collections::HashMap<u32, f32> = std::collections::HashMap::new();
    for t in mesh.debug_surface() {
        let z = (t.verts[0].z + t.verts[1].z + t.verts[2].z) / 3.0;
        poly_z.entry(t.poly).or_insert(z);
    }
    // The platform's connected component.
    if let Some(plat) = mesh.poly_at((1324.3, -4645.1, 54.5)) {
        let reach = mesh.reachable_from(plat);
        let comp: Vec<f32> = reach
            .iter()
            .enumerate()
            .filter(|&(_, &r)| r)
            .filter_map(|(p, _)| poly_z.get(&(p as u32)).copied())
            .collect();
        let n = comp.len();
        let (lo, hi) = comp
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), &z| (a.min(z), b.max(z)));
        eprintln!(
            "== platform poly {plat} component: {n} polys, Z span [{lo:.1}, {hi:.1}] (tiny+high => isolated island)"
        );
    } else {
        eprintln!("== platform: no poly at (1324,-4645,54.5)");
    }
}

/// Validates the "cull terrain enclosed by WMO" test WITHOUT a re-extraction: for a vertical up-ray at
/// each point, counts WMO-triangle crossings above it. Buried terrain inside the closed WMO city should
/// see an ODD count (still inside the solid when the ray leaves); open/edge terrain an EVEN count.
#[test]
#[ignore = "needs the real data/nav artifacts; run explicitly"]
fn probe_wmo_occlusion_parity() {
    let bytes = std::fs::read(nav_dir().join("rnav/Kalimdor/28_40.navbvh")).expect("read navbvh");
    let cd = nav_build::decode_collision(&bytes).expect("decode collision");
    // Barycentric Z of triangle (a,b,c) at (x,y), if the vertical line is inside its XY projection.
    let tri_z = |a: [f32; 3], b: [f32; 3], c: [f32; 3], x: f32, y: f32| -> Option<f32> {
        let (v0x, v0y) = (b[0] - a[0], b[1] - a[1]);
        let (v1x, v1y) = (c[0] - a[0], c[1] - a[1]);
        let (v2x, v2y) = (x - a[0], y - a[1]);
        let den = v0x * v1y - v1x * v0y;
        if den.abs() < 1e-9 {
            return None;
        }
        let v = (v2x * v1y - v1x * v2y) / den;
        let w = (v0x * v2y - v2x * v0y) / den;
        let u = 1.0 - v - w;
        (u >= 0.0 && v >= 0.0 && w >= 0.0).then_some(u * a[2] + v * b[2] + w * c[2])
    };
    let count_above = |x: f32, y: f32, z: f32, wmo_only: bool| -> u32 {
        let mut n = 0u32;
        for (tri, &tag) in cd.tris.iter().zip(&cd.tags) {
            let t = nav_geom::TriTag::from_bits(tag);
            if wmo_only && !t.is_wmo() {
                continue;
            }
            if !wmo_only && t.is_m2() {
                continue;
            }
            let vs = [
                cd.verts[tri[0] as usize],
                cd.verts[tri[1] as usize],
                cd.verts[tri[2] as usize],
            ];
            if let Some(tz) = tri_z(vs[0], vs[1], vs[2], x, y) {
                if tz > z + 0.2 {
                    n += 1;
                }
            }
        }
        n
    };
    let pts = [
        ("buried terrain (crevice)", 1589.6_f32, -4400.0, -2.3),
        ("inn floor (WMO surface)", 1636.6, -4442.2, 15.5),
        ("valley AH area", 1680.0, -4360.0, 20.0),
        ("gate/drag south", 1400.0, -4560.0, 25.0),
        ("east exit toward Barrens", 700.0, -4300.0, 25.0),
    ];
    eprintln!("== WMO-occlusion parity (odd WMO-above => enclosed => cull if terrain) ==");
    for (label, x, y, z) in pts {
        eprintln!(
            "  {label:>28}: WMO-above={} all-above={}",
            count_above(x, y, z, true),
            count_above(x, y, z, false)
        );
    }
}

/// Reports the SOURCE (terrain vs WMO vs M2) of the collision triangles stacked at the Org valley
/// points, to decide the "cut terrain where it's buried under a WMO" fix. Reads the raw `.navbvh`
/// collision geometry (which keeps per-triangle `TriTag`), unlike the nav mesh (which drops it).
#[test]
#[ignore = "needs the real data/nav artifacts; run explicitly"]
fn probe_org_collision_tags() {
    let path = nav_dir().join("rnav/Kalimdor/28_40.navbvh");
    let bytes = std::fs::read(&path).expect("read navbvh");
    let cd = nav_build::decode_collision(&bytes).expect("decode collision");
    let pts = [
        ("inn", 1636.6_f32, -4442.2),
        ("corridor dip", 1589.6, -4400.0),
        ("AH", 1650.0, -4459.0),
    ];
    for (label, px, py) in pts {
        let mut hits: Vec<(f32, u8)> = Vec::new(); // (centroid z, tag)
        for (tri, tag) in cd.tris.iter().zip(&cd.tags) {
            let vs = [
                cd.verts[tri[0] as usize],
                cd.verts[tri[1] as usize],
                cd.verts[tri[2] as usize],
            ];
            let cx = (vs[0][0] + vs[1][0] + vs[2][0]) / 3.0;
            let cy = (vs[0][1] + vs[1][1] + vs[2][1]) / 3.0;
            if (cx - px).hypot(cy - py) < 6.0 {
                let cz = (vs[0][2] + vs[1][2] + vs[2][2]) / 3.0;
                hits.push((cz, *tag));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        hits.dedup_by(|a, b| (a.0 - b.0).abs() < 1.0 && a.1 == b.1);
        eprintln!("== {label} ({px:.0},{py:.0}): stacked collision surfaces (bottom→top) ==");
        for (z, tag) in &hits {
            let t = nav_geom::TriTag::from_bits(*tag);
            let src = if t.is_wmo() {
                "WMO"
            } else if t.is_m2() {
                "M2"
            } else if t.is_terrain() {
                "TERRAIN"
            } else {
                "?"
            };
            eprintln!("    z={z:8.2}  {src} (raw 0x{tag:02x})");
        }
    }
}

/// Finds the "km spike" vertices the viewer showed: a triangle vertex thrown far OUTSIDE the ADT tile
/// it belongs to. `tile_of(x,y) = (32 - x/533, 32 - y/533).floor()`, so tile `(tx,ty)` should only
/// hold vertices within `[(31-tx)*533, (32-tx)*533]` on each axis. A vertex more than `MARGIN` yards
/// beyond that box is an extraction/serialization artifact — a spike that corrupts routing near it.
#[test]
#[ignore = "needs the real data/nav artifacts; run explicitly"]
fn scan_mesh_spikes() {
    use nav_geom::ADT_SIZE;
    /// Allowed overshoot past a tile's box — sub-tile seams legitimately share a strip of the
    /// neighbour, but never more than a fraction of an ADT.
    const MARGIN: f32 = 200.0;

    for map in ["Kalimdor", "Azeroth"] {
        let mut nav = NavMap::load(&nav_dir(), map).expect("load nav");
        let tiles = nav.load_all().expect("load_all");
        let mut spikes: Vec<(i32, i32, f32, f32, f32, f32)> = Vec::new(); // tile + vert + overshoot
        // Per-triangle spike analysis: a triangle with 1-2 spike verts is CONNECTED to the walkable
        // surface (a bot walking it gets launched skyward); an all-3-spike triangle is isolated junk.
        let (mut tri_1, mut tri_2, mut tri_3) = (0u32, 0u32, 0u32);
        let mut spike_z: Vec<f32> = Vec::new();
        let mut spike_tiles: std::collections::HashSet<(i32, i32)> =
            std::collections::HashSet::new();
        // Verify the "z' = MID - z recovers the real height" hypothesis: for a 1-spike triangle,
        // compare MID - spike_z to the mean Z of its two normal verts. Small residual => confirmed.
        const MID: f32 = 32.0 * ADT_SIZE;
        let mut correction_resid: Vec<f32> = Vec::new();
        for ((tx, ty), mesh) in nav.debug_resident_tiles() {
            for t in mesh.debug_surface() {
                let spike: Vec<f32> = t
                    .verts
                    .iter()
                    .filter(|v| v.z.abs() > 3000.0)
                    .map(|v| v.z)
                    .collect();
                let normal: Vec<f32> = t
                    .verts
                    .iter()
                    .filter(|v| v.z.abs() <= 3000.0)
                    .map(|v| v.z)
                    .collect();
                if spike.len() == 1 && normal.len() == 2 {
                    let corrected = MID - spike[0];
                    let neighbor_mean = (normal[0] + normal[1]) / 2.0;
                    correction_resid.push((corrected - neighbor_mean).abs());
                }
                let n = t.verts.iter().filter(|v| v.z.abs() > 3000.0).count();
                match n {
                    1 => tri_1 += 1,
                    2 => tri_2 += 1,
                    3 => tri_3 += 1,
                    _ => {}
                }
                if n > 0 {
                    spike_tiles.insert((tx, ty));
                    for v in t.verts {
                        if v.z.abs() > 3000.0 {
                            spike_z.push(v.z);
                        }
                    }
                }
            }
        }
        spike_z.sort_by(f32::total_cmp);
        eprintln!(
            "\n## {map}: spike TRIANGLES — 1-vert(connected)={tri_1} 2-vert={tri_2} 3-vert(isolated)={tri_3}; affected tiles={}",
            spike_tiles.len()
        );
        if let (Some(lo), Some(hi)) = (spike_z.first(), spike_z.last()) {
            eprintln!(
                "   spike Z range [{lo:.1}, {hi:.1}]; median {:.1}",
                spike_z[spike_z.len() / 2]
            );
        }
        correction_resid.sort_by(f32::total_cmp);
        if !correction_resid.is_empty() {
            let n = correction_resid.len();
            let mean = correction_resid.iter().sum::<f32>() / n as f32;
            eprintln!(
                "   CORRECTION (z' = MID - z) vs neighbour height: median residual {:.2}yd, mean {:.2}yd, worst {:.1}yd — small => confirmed",
                correction_resid[n / 2],
                mean,
                correction_resid[n - 1]
            );
        }
        for ((tx, ty), mesh) in nav.debug_resident_tiles() {
            // Server-frame box this tile is responsible for (x = 32-tx.. north, y = 32-ty.. west).
            let x_hi = (32 - tx) as f32 * ADT_SIZE;
            let x_lo = (31 - tx) as f32 * ADT_SIZE;
            let y_hi = (32 - ty) as f32 * ADT_SIZE;
            let y_lo = (31 - ty) as f32 * ADT_SIZE;
            /// Terrain Z never legitimately exceeds this in vanilla (highest peaks ~1.5k); beyond it
            /// is a spike vertex.
            const Z_LIMIT: f32 = 3000.0;
            let mut check = |v: glam::Vec3| {
                let ox = (v.x - x_hi).max(x_lo - v.x).max(0.0);
                let oy = (v.y - y_hi).max(y_lo - v.y).max(0.0);
                let oz = (v.z.abs() - Z_LIMIT).max(0.0);
                let over = ox.max(oy).max(oz);
                if over > MARGIN {
                    spikes.push((tx, ty, v.x, v.y, v.z, over));
                }
            };
            for t in mesh.debug_surface() {
                for v in t.verts {
                    check(v);
                }
            }
            for e in mesh.debug_border_edges() {
                check(e[0]);
                check(e[1]);
            }
            for s in mesh.debug_seam_portals() {
                check(s[0]);
                check(s[1]);
            }
        }
        spikes.sort_by(|a, b| b.5.total_cmp(&a.5));
        eprintln!(
            "\n== {map}: {tiles} tiles, {} spike vertices (> {MARGIN}yd outside their tile) ==",
            spikes.len()
        );
        eprintln!("  tile        vertex(x,y,z)                overshoot(yd)");
        for (tx, ty, x, y, z, over) in spikes.iter().take(40) {
            eprintln!("  ({tx:>3},{ty:>3})  ({x:>10.1},{y:>10.1},{z:>8.1})  {over:>10.1}");
        }
        if spikes.len() > 40 {
            eprintln!("  … and {} more", spikes.len() - 40);
        }
    }
}
