//! The Deadmines (map 36): the authored overrides on its generated route
//! (`routes/deadmines.toml`, `route-gen --map 36`).
//!
//! The route runs entrance → the mine → Rhahk'Zor → the lumber mill → Sneed's Shredder → the mast
//! room → the foundry → Gilnid → the tunnel to the cove → the Iron Clad Door → Mr. Smite → Cookie →
//! Captain Greenskin → Edwin `VanCleef`. Its doors, from the instance script and the content's
//! levers:
//!
//! - the Factory Door, the Mast Room Door and the Foundry Door open when Rhahk'Zor, Sneed and Gilnid
//!   die (`instance_deadmines::SetData` → `DoUseDoorOrButton`); each lever beside them is on the far
//!   side, the way back out;
//! - the two Heavy Doors (lock 86, `LOCKTYPE_QUICK_OPEN` with no skill) are doors anyone clicks
//!   open: the one into the lumber mill and the one out of the mast room toward the foundry;
//! - the Iron Clad Door opens when someone uses the Defias Cannon (`GOUse_go_defias_cannon`); half
//!   a second later it blows, Mr. Smite sounds the alarm and the door's three guards run (two) and
//!   walk (one) to it, and 15 seconds after that he sounds it again.
//!
//! Pack ids are the generator's, in clearing order; the tests pin each one an override names to a
//! spawn it must contain, so a regenerate that renumbers the packs fails them instead of silently
//! moving an override onto the wrong pack. After a regenerate, re-find each pinned spawn's pack
//! (`DungeonRoute::pack_of_spawn`) and update the ids here.

use super::{Point, RouteOverride};

/// The Deadmines' instance map.
pub(super) const MAP_ID: u32 = 36;

/// The doors and the cannon (`gameobject.guid`s; the instance script's `GO_*` entries).
// upstream: classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/deadmines/deadmines.h [GO_FACTORY_DOOR]
const FACTORY_DOOR: u32 = 3_600_001;
const IRON_CLAD_DOOR: u32 = 3_600_002;
const DEFIAS_CANNON: u32 = 3_600_003;
const FOUNDRY_DOOR: u32 = 3_600_004;
const MAST_ROOM_DOOR: u32 = 3_600_005;
/// `GO_HEAVY_DOOR_1`, "to sneed": into the lumber mill.
const HEAVY_DOOR_TO_SNEED: u32 = 3_600_006;
/// `GO_HEAVY_DOOR_2`, "to gilnid": out of the mast room toward the foundry.
const HEAVY_DOOR_TO_GILNID: u32 = 3_600_007;

/// The first pack past the Factory Door (Rhahk'Zor's).
const PAST_FACTORY_DOOR: u32 = 31;
/// The first pack in the lumber mill, behind the first Heavy Door.
const LUMBER_MILL: u32 = 43;
/// The first pack past the Mast Room Door (Sneed's).
const PAST_MAST_ROOM_DOOR: u32 = 52;
/// The first pack past the second Heavy Door: the Goblin Craftsmen at the top of the foundry ramp.
const FOUNDRY_RAMP: u32 = 66;
/// The first pack past the Foundry Door (Gilnid's).
const PAST_FOUNDRY_DOOR: u32 = 80;
/// The Iron Clad Door's first guard, the one that runs to the door when the cannon fires.
const IRON_CLAD_GUARD: u32 = 94;
/// The pirates on the beach behind the ship: off the way to every boss (and partly in the water).
const BEACH: [u32; 4] = [108, 115, 116, 117];

/// Where the group waits out the Iron Clad Door: beside the cannon, on the tunnel side of the door,
/// where the guards that come running meet them (the generated spot is in the doorway, past the
/// door, which is shut until the cannon fires).
const AT_THE_CANNON: Point = Point {
    x: -105.5,
    y: -655.0,
    z: 7.4,
};

/// How long the group holds at the cannon: the door blows half a second after the shot and the
/// guards arrive with Mr. Smite's alarm; the instance's second alarm is 15 seconds later.
// upstream: classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/deadmines/instance_deadmines.cpp [instance_deadmines::Update]
const IRON_CLAD_ALARM_MS: u32 = 15_000;

/// The Deadmines' overrides.
pub(super) const OVERRIDES: &[RouteOverride] = &[
    RouteOverride::AwaitDoor {
        pack: PAST_FACTORY_DOOR,
        door: FACTORY_DOOR,
    },
    RouteOverride::UseObject {
        pack: LUMBER_MILL,
        object: HEAVY_DOOR_TO_SNEED,
    },
    RouteOverride::AwaitDoor {
        pack: LUMBER_MILL,
        door: HEAVY_DOOR_TO_SNEED,
    },
    RouteOverride::AwaitDoor {
        pack: PAST_MAST_ROOM_DOOR,
        door: MAST_ROOM_DOOR,
    },
    RouteOverride::UseObject {
        pack: FOUNDRY_RAMP,
        object: HEAVY_DOOR_TO_GILNID,
    },
    RouteOverride::AwaitDoor {
        pack: FOUNDRY_RAMP,
        door: HEAVY_DOOR_TO_GILNID,
    },
    RouteOverride::AwaitDoor {
        pack: PAST_FOUNDRY_DOOR,
        door: FOUNDRY_DOOR,
    },
    RouteOverride::UseObject {
        pack: IRON_CLAD_GUARD,
        object: DEFIAS_CANNON,
    },
    RouteOverride::AwaitDoor {
        pack: IRON_CLAD_GUARD,
        door: IRON_CLAD_DOOR,
    },
    RouteOverride::PullSpot {
        pack: IRON_CLAD_GUARD,
        at: AT_THE_CANNON,
    },
    RouteOverride::WaitBefore {
        pack: IRON_CLAD_GUARD,
        ms: IRON_CLAD_ALARM_MS,
    },
    RouteOverride::SkipPack(BEACH[0]),
    RouteOverride::SkipPack(BEACH[1]),
    RouteOverride::SkipPack(BEACH[2]),
    RouteOverride::SkipPack(BEACH[3]),
];

#[cfg(test)]
mod tests {
    use super::super::{DungeonRoute, overrides_for_map, plan, route_for_map};
    use super::*;

    fn route() -> &'static DungeonRoute {
        route_for_map(MAP_ID).expect("the Deadmines route is embedded")
    }

    fn pack_id_of(spawn: u32) -> u32 {
        route()
            .pack_of_spawn(spawn)
            .unwrap_or_else(|| panic!("spawn {spawn} is in no pack"))
            .id
    }

    #[test]
    fn the_bosses_are_cleared_in_encounter_order() {
        let bosses: Vec<&str> = route()
            .packs
            .iter()
            .filter_map(|p| p.boss.as_deref())
            .collect();
        assert_eq!(
            bosses,
            [
                "Rhahk'Zor",
                "Sneed's Shredder",
                "Gilnid",
                "Mr. Smite",
                "Cookie",
                "Captain Greenskin",
                "Edwin VanCleef",
            ]
        );
        // Each boss's pack holds that boss's own spawn.
        for (name, guid) in [
            ("Rhahk'Zor", 3_600_074),
            ("Sneed's Shredder", 3_600_073),
            ("Gilnid", 3_600_095),
            ("Mr. Smite", 3_600_076),
            ("Cookie", 3_600_075),
            ("Captain Greenskin", 3_600_077),
            ("Edwin VanCleef", 3_600_059),
        ] {
            assert_eq!(
                route().pack_of_spawn(guid).and_then(|p| p.boss.as_deref()),
                Some(name)
            );
        }
    }

    #[test]
    fn every_override_names_the_pack_it_was_written_for() {
        for (pack, spawn) in [
            (PAST_FACTORY_DOOR, 3_600_029), // Defias Miner beyond the Factory Door
            (LUMBER_MILL, 3_600_060),       // Goblin Woodcarver behind the Heavy Door
            (PAST_MAST_ROOM_DOOR, 3_600_195), // Defias Taskmaster in the mast room
            (FOUNDRY_RAMP, 3_600_083),      // Goblin Craftsman at the top of the ramp
            (PAST_FOUNDRY_DOOR, 3_600_198), // Defias Taskmaster past the Foundry Door
            (IRON_CLAD_GUARD, 3_600_148),   // the guard that runs to the Iron Clad Door
            (BEACH[0], 3_600_182),
            (BEACH[1], 3_600_184),
            (BEACH[2], 3_600_183),
            (BEACH[3], 3_600_186),
        ] {
            assert_eq!(pack_id_of(spawn), pack, "spawn {spawn}");
        }
    }

    #[test]
    fn each_door_waits_on_the_first_pack_past_it() {
        // The pack before each door pack is the boss whose death opens it, or the last pack on
        // the near side of a clickable door.
        let before = |pack: u32| {
            route()
                .packs
                .iter()
                .take_while(|p| p.id != pack)
                .last()
                .expect("a pack before it")
        };
        assert_eq!(before(PAST_FACTORY_DOOR).boss.as_deref(), Some("Rhahk'Zor"));
        assert_eq!(before(PAST_FOUNDRY_DOOR).boss.as_deref(), Some("Gilnid"));
        // Sneed's door: every pack between the Shredder and the mast room is in the lumber mill,
        // north of the door.
        let shredder = pack_id_of(3_600_073);
        let mast_door_y = -537.0;
        for p in route()
            .packs
            .iter()
            .filter(|p| p.id > shredder && p.id < PAST_MAST_ROOM_DOOR)
        {
            assert!(p.center.y > mast_door_y, "pack {} is past the door", p.id);
        }
        assert!(
            route()
                .packs
                .iter()
                .find(|p| p.id == PAST_MAST_ROOM_DOOR)
                .is_some_and(|p| p.center.y < mast_door_y)
        );
    }

    #[test]
    fn the_cannon_step_fires_it_waits_for_the_door_and_holds_for_the_guards() {
        let steps = plan(route(), overrides_for_map(MAP_ID));
        let cannon = steps
            .iter()
            .find(|s| s.pack.id == IRON_CLAD_GUARD)
            .expect("the guard's step");
        assert_eq!(cannon.use_objects, [DEFIAS_CANNON]);
        assert_eq!(cannon.await_doors, [IRON_CLAD_DOOR]);
        assert_eq!(cannon.pull_spot, AT_THE_CANNON);
        assert_eq!(cannon.wait_ms, IRON_CLAD_ALARM_MS);
        // The two clickable doors are opened, then awaited, on their own steps.
        for (pack, door) in [
            (LUMBER_MILL, HEAVY_DOOR_TO_SNEED),
            (FOUNDRY_RAMP, HEAVY_DOOR_TO_GILNID),
        ] {
            let step = steps.iter().find(|s| s.pack.id == pack).expect("door step");
            assert_eq!(step.use_objects, [door]);
            assert_eq!(step.await_doors, [door]);
        }
        // The beach is skipped, and every pack off the walked path; nothing else is.
        let walked = route()
            .packs
            .iter()
            .filter(|p| !p.off_path && !BEACH.contains(&p.id))
            .count();
        assert_eq!(steps.len(), walked);
        assert!(steps.iter().all(|s| !BEACH.contains(&s.pack.id)));
    }
}
