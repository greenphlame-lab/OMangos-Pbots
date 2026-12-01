-- OMaNGOS content fix — Naxxramas wing return portals dump players onto the Frostwyrm teleporter
--
-- Each wing's return portal (GO 181575-578 "Naxxramas Portal", a GAMEOBJECT_TYPE_GOOBER) casts
-- teleport spell 28444 to send the player back to the central hub. In classic-db, 28444's
-- spell_target_position lands the player at (3005.74, -3434.27, 304.196).
--
-- Area trigger 4156 ("Teleport to Frostwyrm Lair") sits at (3006.1, -3434.2, 306.2) with radius 6.0
-- and teleports to the Frostwyrm Lair / Sapphiron area (533, 3498.28, -5349.9, 144.968). The classic-db
-- return point is ~2 yd inside that trigger, so once all four end-wing bosses are down (which lifts the
-- instance script's veto on 4156) a player taking ANY wing portal back to the hub is immediately
-- bounced to Sapphiron instead of arriving at the hub — exactly the reported "the teleport in Maexxna's
-- room takes you to Sapphiron and not back to the entrance".
--
-- vmangos fixes this in data: its spell_target_position for 28444 drops the player at z=294
-- (~12 yd below area trigger 4156, clear of its 6.0 radius), matching the "Naxxramas (Exit)" return
-- height. classic-db still carries the buggy z=304.196. Port vmangos's corrected destination.
-- (cmangos/classic-db bug; report upstream and drop this file on the next classic-db bump.)

UPDATE `spell_target_position`
SET `target_position_x` = 3005.8, `target_position_y` = -3434.3, `target_position_z` = 294
WHERE `id` = 28444;
