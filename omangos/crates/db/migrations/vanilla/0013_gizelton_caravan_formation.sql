-- upstream bug: UPSTREAM_BUGS.md (The Gizelton Caravan has no formation, so it never moves).
-- classic-db ships `spawn_group` 19019 "Desolace - Gizelton Caravan" (Cork Gizelton 28714
-- in slot 0, Rigger Gizelton 28728 in slot 1, the two caravan kodos 27290 / 27289 in slots 2 and 3)
-- and its 152-node circuit `waypoint_path` 19019, but no `spawn_group_formation` row for the group.
-- All four creature rows are `MovementType` 0, so the formation is the only thing that could put the
-- caravan on its circuit: without it Cork stands at his spawn point, and during either escort
-- ("Bodyguard for Hire" 5821, "Gizelton Caravan" 5943) the kodos and Rigger do not follow him.
-- `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/desolace.cpp` `npc_cork_gizeltonAI` is written
-- against a caravan that circles the zone: it sends Cork back onto `WAYPOINT_PATH_ID` 19019 at the
-- end of each escort ("caravan doesnt despawn - it loops through zone") and drives the failure
-- clean-up through `GetCreatureGroup()`.
--
-- The row follows the classic-db convention for a patrolling group: `Id` = `PathId` = the group id,
-- `MovementType` 2 (waypoint), single file (`SPAWN_GROUP_FORMATION_TYPE_SINGLE_FILE` = 1) with the
-- three-yard spread most single-file patrols in the data use — the caravan walks the road nose to
-- tail behind Cork.
--
-- Idempotent: a re-run, or a future import that has added the row upstream, leaves it alone.

INSERT INTO "vanilla"."spawn_group_formation"
    ("id", "formationtype", "formationspread", "formationoptions", "pathid", "movementtype", "comment")
VALUES
    (19019, 1, 3, 0, 19019, 2, 'Desolace - Gizelton Caravan (Cork, Rigger, 2 kodos) - circuit 19019')
ON CONFLICT DO NOTHING;
