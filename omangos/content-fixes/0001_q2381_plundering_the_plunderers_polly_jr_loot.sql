-- OMaNGOS content fix — Quest 2381 "Plundering the Plunderers"
--
-- The quest wants the Southsea Treasure (item 7968). You feed the level-50 Polly (creature 7167)
-- the Enormous Chemically Altered Cracker (E.C.A.C.); its use-spell 9976 "Polly Eats the E.C.A.C."
-- casts 9998 "Summon Polly Jr." (the level-18, killable creature 7168) and despawns the level-50
-- Polly. The player is then meant to kill Polly Jr. and loot the treasure.
--
-- classic-db (Full_DB z2815) only ever places the Southsea Treasure on the level-50 Polly (7167),
-- which the transform despawns, so Polly Jr. (7168) drops nothing and the intended path strands the
-- objective. cmangos scripts the transform but never gave 7168 the drop; vmangos deleted 7168's loot
-- outright ("isn't creature entry and not referenced from loot") and does not script the transform.
-- The complete retail behaviour is therefore missing from both oracles.
--
-- Give the transformed parrot the same quest drop the level-50 Polly carries. MariaDB dialect,
-- applied after the classic-db consolidation, and written self-contained so it can be upstreamed to
-- cmangos/classic-db. See `content-fixes/README.md`.

UPDATE `creature_template` SET `LootId` = 7168 WHERE `entry` = 7168;

DELETE FROM `creature_loot_template` WHERE `entry` = 7168 AND `item` = 7968;

INSERT INTO `creature_loot_template`
  (`entry`, `item`, `ChanceOrQuestChance`, `groupid`, `mincountOrRef`, `maxcount`, `condition_id`, `comments`)
VALUES
  (7168, 7968, -100, 0, 1, 1, 0, 'Southsea Treasure');
