//! Dumps the Orgrimmar zeppelin stop-node coords so we can test whether the
//! cross-continent walk-to-dock target is nav-reachable.
//! `cargo test -p dbc --test zeppelin_dock_probe -- --ignored --nocapture`
#![expect(clippy::disallowed_macros)]

use dbc::Dbc;
use std::path::PathBuf;

#[test]
#[ignore = "needs data/dbc; run explicitly"]
fn dump_org_zeppelin_stop_nodes() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/dbc");
    let dbc = Dbc::load(&dir).expect("load dbc");
    // 302 = Org<->Undercity, 285 = Grom'gol<->Org (gameobject_template.data0).
    for path in [302u32, 285] {
        eprintln!("== taxi path {path} nodes (map,x,y,z,flags,delay) ==");
        for (i, node) in dbc.taxi_path_nodes(path).iter().enumerate() {
            let (map, x, y, z, flags, delay) = *node;
            let stop = if flags & 2 != 0 { "  <-- STOP(2)" } else { "" };
            eprintln!(
                "  [{i:>2}] map={map} ({x:>9.1},{y:>9.1},{z:>7.1}) flags={flags} delay={delay}{stop}"
            );
        }
    }
}
