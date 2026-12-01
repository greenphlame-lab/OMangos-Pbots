//! Per-map movement path templates, extracted from [`MapState`](super::MapState).
//!
//! The DB-loaded movement path tables a map keeps — waypoint paths, native and shared escort paths,
//! formation patrol paths, and the `creature_movement_template` paths — grouped into one owned
//! sub-struct. Read-mostly reference data (loaded at map start, resumed by patrollers/escorts); the
//! movement handlers that consume it stay on `MapState`. Byte-identical — the fields and their docs
//! move verbatim.

use std::collections::HashMap;

use crate::entities;

/// A map's DB-loaded movement path templates.
#[derive(Default)]
pub(crate) struct PathTemplates {
    /// Waypoint paths by creature db counter, retained so reactivated patrollers resume them.
    pub(crate) waypoint: HashMap<u32, Vec<entities::Waypoint>>,
    /// Native escort paths (`script_waypoint`), keyed by creature entry and path id.
    /// upstream: the WP store.
    pub(crate) escort: HashMap<(u32, u32), Vec<entities::EscortWaypoint>>,
    /// Shared `waypoint_path` escort paths, keyed by path id — the fallback source for an escort
    /// started with a global path id that has no per-entry `script_waypoint` (the Disciple of
    /// Naralex's `PATH_ID_NARALEX`). upstream: `WaypointManager::GetPathFromOrigin`.
    pub(crate) waypoint_escort: HashMap<u32, Vec<entities::EscortWaypoint>>,
    /// The shared formation patrol paths (`waypoint_path`), by path id.
    pub(crate) formation: HashMap<u32, Vec<entities::Waypoint>>,
    /// The waypoint paths (`creature_movement_template`), keyed by `(entry, pathid)` — path 0 is the
    /// default path a creature (often a summon, which has no per-guid `creature_movement` row) walks
    /// via `ScriptCtx::walk_movement_template`; higher path ids are scripted alternates a summon is
    /// dropped onto (`SummonState::pending_paths`). upstream: `ObjectMgr::m_creatureMovementTemplate`.
    pub(crate) movement: HashMap<(u32, u32), Vec<entities::Waypoint>>,
}

/// Which table a creature's default waypoint path was loaded from — the half of upstream's
/// `WaypointPathOrigin` this port can actually construct.
///
/// Only these two exist here. `PATH_FROM_EXTERNAL` (3) has no store in this port at all, and
/// `PATH_FROM_WAYPOINT_PATH` (4) names a `movement_template` table that appears in neither
/// upstream's own DDL nor this schema — `WaypointManager::AddNode` refuses both.
///
/// upstream: classic/src/game/MotionGenerators/WaypointManager.h `WaypointPathOrigin`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaypointOrigin {
    /// `PATH_FROM_GUID` (1) — `creature_movement`, keyed by the spawn's guid.
    Guid,
    /// `PATH_FROM_ENTRY` (2) — `creature_movement_template`, keyed by `(entry, pathid)`.
    Entry,
}

impl PathTemplates {
    /// The path a creature walks when nothing names one: its own per-spawn `creature_movement`
    /// path, else its entry's `creature_movement_template` path 0. Returns which table answered,
    /// the path id (always `0` on the guid arm — `creature_movement` has no `pathid` column) and
    /// the nodes.
    ///
    /// This is the ONE place that fallback lives. It had been inlined in three: the spawn-time
    /// patrol arm, `walk_default_waypoints_patrol`, and the marker summon — and the marker copy
    /// consulted only the guid half, so every city guard, Undercity roamer and dungeon captive
    /// (which carry a template path and no per-spawn one) answered `.wp show on` with "has no
    /// path".
    ///
    /// upstream: classic/src/game/MotionGenerators/WaypointManager.h [`GetDefaultPath`] (:68-89)
    pub(crate) fn default_path(
        &self,
        guid_counter: u32,
        entry: u32,
    ) -> Option<(WaypointOrigin, u32, &Vec<entities::Waypoint>)> {
        if let Some(path) = self.waypoint.get(&guid_counter).filter(|p| !p.is_empty()) {
            return Some((WaypointOrigin::Guid, 0, path));
        }
        self.movement
            .get(&(entry, 0))
            .filter(|p| !p.is_empty())
            .map(|path| (WaypointOrigin::Entry, 0, path))
    }

    /// The live path an editing `.wp` leaf mutates, by origin.
    ///
    /// upstream: classic/src/game/MotionGenerators/WaypointManager.cpp
    /// [`WaypointManager::GetPathFromOrigin`]
    fn path_mut(&mut self, key: PathKey) -> Option<&mut Vec<entities::Waypoint>> {
        match key.origin {
            WaypointOrigin::Guid => self.waypoint.get_mut(&key.guid_counter),
            WaypointOrigin::Entry => self.movement.get_mut(&(key.entry, key.path_id)),
        }
    }

    /// Inserts a node, shifting the nodes at and after `point_id` up by one to make room.
    ///
    /// `point_id` of `0` means "append": the node lands one past the highest existing id, or at `1`
    /// on an empty path. Upstream takes it as an in/out parameter; it is returned here.
    ///
    /// Returns the id the node took, plus **the ids that must be bumped in the database, in
    /// descending order** — descending because each is written as `point = point + 1`, and a lower
    /// row must not be raised onto an id a higher row still holds.
    ///
    /// **The shift stops at the first gap.** Upstream's `do { swap } while (find->first ==
    /// nextPoint)` walks only the CONTIGUOUS run starting at `point_id`, so inserting at 2 into a
    /// path numbered 1,2,3,7 moves 2 and 3 and leaves 7 alone. Only **8 of the live
    /// `creature_movement` paths** have a gap at all, so a naive tail-shift is indistinguishable
    /// from this on the other 2,948 — which is why the test uses a gapped fixture.
    ///
    /// The new node takes the caller's facing. Upstream builds it as
    /// `WaypointNode(x, y, z, 100, 0, 0)` — the no-facing sentinel — while the `INSERT` beside it
    /// writes the caller's `orientation`, so its memory and its row disagree until the next reload.
    /// That is `docs/porting/UPSTREAM_BUGS.md` U4 and is not reproduced.
    ///
    /// upstream: classic/src/game/MotionGenerators/WaypointManager.cpp
    /// [`WaypointManager::AddNode`] (:532-589)
    pub(crate) fn insert_node(
        &mut self,
        key: PathKey,
        point_id: u32,
        node: entities::Waypoint,
    ) -> Option<(u32, Vec<u32>)> {
        let path = self.path_mut(key)?;
        // `if (pointId == 0 && !path.empty()) pointId = path.rbegin()->first + 1;
        //  else if (pointId == 0) pointId = 1;`
        let point_id = if point_id == 0 {
            path.iter().map(|node| node.point_id).max().unwrap_or(0) + 1
        } else {
            point_id
        };
        // The contiguous run starting at `point_id` — exactly what the swap loop walks.
        let mut shifted: Vec<u32> = Vec::new();
        let mut next = point_id;
        while path.iter().any(|node| node.point_id == next) {
            shifted.push(next);
            next += 1;
        }
        for node in path.iter_mut() {
            if shifted.contains(&node.point_id) {
                node.point_id += 1;
            }
        }
        path.push(entities::Waypoint { point_id, ..node });
        path.sort_unstable_by_key(|node| node.point_id);
        shifted.reverse();
        Some((point_id, shifted))
    }

    /// Removes one node. Returns whether it was there.
    ///
    /// upstream: classic/src/game/MotionGenerators/WaypointManager.cpp
    /// [`WaypointManager::DeleteNode`] (:591-616)
    pub(crate) fn delete_node(&mut self, key: PathKey, point_id: u32) -> bool {
        let Some(path) = self.path_mut(key) else {
            return false;
        };
        let before = path.len();
        path.retain(|node| node.point_id != point_id);
        path.len() != before
    }

    /// Applies one field edit to one node. Returns whether the node was there.
    ///
    /// The five setters are one function because upstream's five differ only in which field they
    /// assign — same origin guard, same lookup, same miss behaviour.
    ///
    /// upstream: classic/src/game/MotionGenerators/WaypointManager.cpp
    /// [`WaypointManager::SetNodePosition`] (:630) / [`SetNodeWaittime`] (:663) /
    /// [`SetNodeOrientation`] (:692) / [`SetNodeScriptId`] (:722)
    pub(crate) fn set_node(&mut self, key: PathKey, point_id: u32, edit: NodeEdit) -> bool {
        let Some(path) = self.path_mut(key) else {
            return false;
        };
        let Some(node) = path.iter_mut().find(|node| node.point_id == point_id) else {
            return false;
        };
        match edit {
            NodeEdit::Position { x, y, z } => {
                node.x = x;
                node.y = y;
                node.z = z;
            }
            NodeEdit::WaitTime(ms) => node.wait_ms = ms,
            NodeEdit::Orientation(orientation) => node.orientation = orientation,
            NodeEdit::ScriptId(id) => node.script_id = id,
        }
        true
    }
}

/// Which stored path an editing `.wp` leaf addresses: the origin plus whichever key that origin
/// uses. `guid_counter` is read on the [`WaypointOrigin::Guid`] arm and `(entry, path_id)` on the
/// [`WaypointOrigin::Entry`] one.
///
/// **The entry arm's DB key is the bare `entry`.** Five of upstream's six mutators bind
/// `((entry << 8) + pathId)` — the in-memory `WaypointPathMap` key — to the `Entry` COLUMN, so they
/// match zero rows and `.wp modify` silently reverts on the next reload for all 620 entry-origin
/// paths. `AddNode` alone unpacks it correctly, and that is the form ported here. See
/// `docs/porting/UPSTREAM_BUGS.md` U1.
///
/// upstream: the `(entry, dbGuid, pathId, wpOrigin)` quadruple every `WaypointManager` mutator takes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PathKey {
    /// Which table.
    pub(crate) origin: WaypointOrigin,
    /// `creature.guid` — the `creature_movement` key.
    pub(crate) guid_counter: u32,
    /// `creature_template.entry` — half the `creature_movement_template` key.
    pub(crate) entry: u32,
    /// The path id; always `0` on the guid arm (`creature_movement` has no `pathid` column).
    pub(crate) path_id: u32,
}

/// One field edit `.wp modify` applies to one node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum NodeEdit {
    /// `.wp modify move` — the node moves to the GM's own position.
    Position {
        /// New x.
        x: f32,
        /// New y.
        y: f32,
        /// New z.
        z: f32,
    },
    /// `.wp modify waittime <ms>`.
    WaitTime(u32),
    /// `.wp modify orientation <ori>`. `None` stores upstream's `100.0` no-facing sentinel.
    Orientation(Option<f32>),
    /// `.wp modify scriptid <id>`.
    ScriptId(u32),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(point_id: u32) -> entities::Waypoint {
        entities::Waypoint {
            x: f32::from(u16::try_from(point_id).unwrap_or(0)),
            y: 0.0,
            z: 0.0,
            orientation: None,
            point_id,
            script_id: 0,
            wait_ms: 0,
        }
    }

    fn guid_key() -> PathKey {
        PathKey {
            origin: WaypointOrigin::Guid,
            guid_counter: 7,
            entry: 0,
            path_id: 0,
        }
    }

    fn ids(paths: &PathTemplates, key: PathKey) -> Vec<u32> {
        paths
            .waypoint
            .get(&key.guid_counter)
            .map(|path| path.iter().map(|node| node.point_id).collect())
            .unwrap_or_default()
    }

    /// THE hazard of this whole batch. `AddNode`'s swap loop is
    /// `do { swap } while (find != path.end() && find->first == nextPoint)` — it walks only the
    /// CONTIGUOUS run starting at the insertion point and stops dead at the first gap.
    ///
    /// **The fixture is gapped on purpose.** Only 8 of the ~2,956 live `creature_movement` paths
    /// have a gap, so a naive `iter_mut().skip(i)` tail-shift is indistinguishable from the correct
    /// implementation on the other 2,948 — a test built from a contiguous path passes against wrong
    /// code, which is exactly the trap this campaign keeps re-learning.
    ///
    /// Mutation-checked: replace the `while path.iter().any(|n| n.point_id == next)` run-walk with
    /// "every node at or above `point_id`" and this test fails alone on the untouched `7`.
    ///
    /// upstream: classic/src/game/MotionGenerators/WaypointManager.cpp `WaypointManager::AddNode`
    /// (:551-563)
    #[test]
    fn inserting_shifts_only_the_contiguous_run_and_stops_at_the_first_gap() {
        let key = guid_key();
        let mut paths = PathTemplates::default();
        paths
            .waypoint
            .insert(key.guid_counter, vec![node(1), node(2), node(3), node(7)]);

        // Insert at 2: 2 and 3 move up, 7 does NOT.
        let (point_id, bumped) = paths.insert_node(key, 2, node(0)).expect("the path exists");

        assert_eq!(point_id, 2, "the new node takes the id it was inserted at");
        assert_eq!(
            bumped,
            vec![3, 2],
            "the rows to renumber, DESCENDING — a lower row must not be raised onto an id a \
             higher row still holds"
        );
        assert_eq!(
            ids(&paths, key),
            vec![1, 2, 3, 4, 7],
            "1 stays, the new node is 2, old 2 and 3 became 3 and 4, and 7 is untouched"
        );
    }

    /// `pointId == 0` is upstream's append: one past the highest id, or 1 on an empty path.
    ///
    /// Mutation-checked: use `path.len() + 1` instead of `max(point_id) + 1` and the gapped case
    /// fails alone — on a 1,2,3,7 path those are 5 and 8.
    #[test]
    fn a_zero_point_id_appends_past_the_highest_node_not_past_the_count() {
        let key = guid_key();
        let mut paths = PathTemplates::default();
        paths
            .waypoint
            .insert(key.guid_counter, vec![node(1), node(2), node(3), node(7)]);

        let (point_id, bumped) = paths.insert_node(key, 0, node(0)).expect("the path exists");
        assert_eq!(point_id, 8, "one past the HIGHEST id, not past the count");
        assert!(bumped.is_empty(), "an append renumbers nothing");

        // …and on an empty path, node 1.
        let mut empty = PathTemplates::default();
        empty.waypoint.insert(key.guid_counter, Vec::new());
        assert_eq!(
            empty
                .insert_node(key, 0, node(0))
                .expect("the path exists")
                .0,
            1
        );
    }

    /// The entry arm addresses `creature_movement_template` by `(entry, path_id)`, and a path that
    /// is not there is a miss rather than a silent no-op on the wrong table.
    ///
    /// Mutation-checked: make `path_mut`'s `Entry` arm read `self.waypoint` and both asserts fail.
    #[test]
    fn the_entry_arm_addresses_the_template_table_by_entry_and_path() {
        let key = PathKey {
            origin: WaypointOrigin::Entry,
            guid_counter: 7,
            entry: 42,
            path_id: 1,
        };
        let mut paths = PathTemplates::default();
        // A same-numbered guid path, to catch an arm reading the wrong store.
        paths.waypoint.insert(7, vec![node(1)]);
        paths.movement.insert((42, 1), vec![node(1), node(2)]);

        assert!(paths.set_node(key, 2, NodeEdit::WaitTime(500)));
        assert_eq!(
            paths
                .movement
                .get(&(42, 1))
                .and_then(|p| p.get(1))
                .map(|n| n.wait_ms),
            Some(500)
        );
        // Path 0 of the same entry does not exist — a miss, not a write elsewhere.
        assert!(!paths.set_node(PathKey { path_id: 0, ..key }, 2, NodeEdit::WaitTime(1)));
    }

    /// The four field edits and the delete, each on its own field.
    ///
    /// The fixture sets every field away from its zeroed default first, so an edit that writes the
    /// wrong field is visible — with everything at 0 a mis-targeted write reads the same as a
    /// correct one.
    ///
    /// Mutation-checked: swap `WaitTime`'s and `ScriptId`'s assignments and this fails alone.
    #[test]
    fn each_node_edit_touches_only_its_own_field() {
        let key = guid_key();
        let mut paths = PathTemplates::default();
        let mut seeded = node(1);
        seeded.wait_ms = 11;
        seeded.script_id = 22;
        seeded.orientation = Some(3.0);
        paths
            .waypoint
            .insert(key.guid_counter, vec![seeded, node(2)]);

        assert!(paths.set_node(key, 1, NodeEdit::WaitTime(500)));
        assert!(paths.set_node(key, 2, NodeEdit::ScriptId(77)));
        assert!(paths.set_node(key, 2, NodeEdit::Orientation(None)));
        assert!(paths.set_node(
            key,
            1,
            NodeEdit::Position {
                x: 9.0,
                y: 8.0,
                z: 7.0
            }
        ));

        let path = paths.waypoint.get(&key.guid_counter).expect("the path");
        let first = path.first().expect("node 1");
        assert_eq!(first.wait_ms, 500);
        assert_eq!(first.script_id, 22, "the script id was not touched");
        assert_eq!(first.orientation, Some(3.0), "nor the facing");
        assert!((first.x - 9.0).abs() < f32::EPSILON);
        let second = path.get(1).expect("node 2");
        assert_eq!(second.script_id, 77);
        assert_eq!(second.orientation, None, "the sentinel is storable");
        assert_eq!(second.wait_ms, 0, "node 2's wait was not touched");

        // A node that is not there is a miss, on every verb.
        assert!(!paths.set_node(key, 9, NodeEdit::WaitTime(1)));
        assert!(!paths.delete_node(key, 9));
        assert!(paths.delete_node(key, 1));
        assert_eq!(ids(&paths, key), vec![2]);
    }
}
