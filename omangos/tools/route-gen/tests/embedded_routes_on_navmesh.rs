//! Every embedded route's planned pull spots (the generated ones and the authored overrides) are
//! reachable on the real navmesh from the route's entrance.
//!
//! Needs the `data/nav` artifacts, so it is `#[ignore]`d; run it after regenerating a route or
//! editing its overrides:
//!
//! ```text
//! OMANGOS_DATA_DIR=/path/to/data cargo nextest run -p route-gen --run-ignored only
//! ```
//!
//! (`OMANGOS_DATA_DIR` defaults to the checkout's `data/`.)

use std::path::PathBuf;

use playerbot::dungeon_route::{overrides_for_map, plan, route_for_map};

use route_gen::ARRIVAL_SLACK;

fn data_dir() -> PathBuf {
    std::env::var("OMANGOS_DATA_DIR").map_or_else(
        |_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data"),
        PathBuf::from,
    )
}

#[test]
#[ignore = "needs the real data/nav and data/dbc artifacts; run explicitly"]
fn every_pull_spot_is_reachable_from_the_entrance() {
    let data = data_dir();
    let dbc = dbc::Dbc::load(data.join("dbc")).expect("DBCs load");
    for map_id in [36] {
        let route = route_for_map(map_id).expect("route embedded");
        let internal = dbc.map_internal_name(map_id).expect("map in Map.dbc");
        let mut nav = nav::NavMap::load(&data.join("nav"), internal).expect("navmesh opens");
        assert!(
            nav.load_all().expect("tiles load") > 0,
            "no nav tiles for {internal}"
        );
        let e = route.entrance;
        let mut failures = Vec::new();
        for step in plan(route, overrides_for_map(map_id)) {
            let to = step.pull_spot;
            let end = nav
                .find_path((e.x, e.y, e.z), (to.x, to.y, to.z))
                .and_then(|path| path.last().copied());
            let reached = end.is_some_and(|(x, y, z)| {
                ((x - to.x).powi(2) + (y - to.y).powi(2) + (z - to.z).powi(2)).sqrt()
                    <= ARRIVAL_SLACK
            });
            if !reached {
                failures.push((step.pack.id, end));
            }
        }
        assert!(
            failures.is_empty(),
            "map {map_id}: pull spots of packs (id, where the path ends) {failures:?} are not reachable from the entrance"
        );
    }
}
