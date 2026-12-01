-- High Priestess Jeklik's Gurubashi Bat Riders (entry 14750) bank into a bombing flight path in
-- her bat-rider phase (upstream `boss_jeklikAI` summons them and runs `bat->GetMotionMaster()->
-- MovePath(1)` so they sweep the chamber raining Liquid Fire). Entry 14750 has zero
-- `creature_movement_template` rows in this DB and none in vmangos either, so the path is authored
-- here as `pathid = 1`: a circular sweep over the Jeklik platform, derived from the chamber geometry
-- (the rider spawn points ~(-12298,-1368,145) / (-12301,-1371,145) and her fly-up point
-- (-12281,-1392,146)), centred ~(-12290,-1380) at radius 14, lifted to z 149 for the bombing run.
-- Started by `ScriptCtx::summon_on_path`; the riders hover, so the exact z is not load-bearing.
-- Idempotent: re-applying replaces the path.
DELETE FROM vanilla.creature_movement_template WHERE entry = 14750 AND pathid = 1;

INSERT INTO vanilla.creature_movement_template
    (entry, pathid, point, positionx, positiony, positionz, orientation, waittime, scriptid, comment)
VALUES
    (14750, 1, 1, -12276.0, -1380.0,  149.0, 0, 0, 0, 'ZG Bat Rider bombing run'),
    (14750, 1, 2, -12280.1, -1370.1, 149.0, 0, 0, 0, 'ZG Bat Rider bombing run'),
    (14750, 1, 3, -12290.0, -1366.0, 149.0, 0, 0, 0, 'ZG Bat Rider bombing run'),
    (14750, 1, 4, -12299.9, -1370.1, 149.0, 0, 0, 0, 'ZG Bat Rider bombing run'),
    (14750, 1, 5, -12304.0, -1380.0, 149.0, 0, 0, 0, 'ZG Bat Rider bombing run'),
    (14750, 1, 6, -12299.9, -1389.9, 149.0, 0, 0, 0, 'ZG Bat Rider bombing run'),
    (14750, 1, 7, -12290.0, -1394.0, 149.0, 0, 0, 0, 'ZG Bat Rider bombing run'),
    (14750, 1, 8, -12280.1, -1389.9, 149.0, 0, 0, 0, 'ZG Bat Rider bombing run');
