-- OMaNGOS content fix — seven `pool_*` pools with no `pool_template` row
--
-- `pool_gameobject` places 198 spawn points into seven pool ids that `pool_template` never
-- defines. A pool with no template is not an error either server treats as one: cmangos's
-- `PoolManager::LoadFromDB` sizes `mPoolTemplate` to `MAX(entry)` and fills only the rows that
-- exist, so an in-range id with no row keeps a default-constructed `PoolTemplateData` whose
-- `MaxLimit` is 0 — and `PoolGroup::SpawnObject` spawns while `m_SpawnedPoolAmount < limit`, so
-- zero objects ever come up. The nodes are silently absent from the world, in cmangos exactly as
-- here. (This port reports it: `world_core::pools` warns "pool missing from pool_template".)
--
-- Four of the seven are **every Plaguebloom pool in the database**, so the herb cannot be gathered
-- anywhere in Azeroth on classic-db head. The other three are mineral multinode pools.
--
--   8648  41 points  Plaguebloom - Eastern Plaguelands - subzone 1
--   8654  56 points  Plaguebloom - Eastern Plaguelands - subzone 2
--   8660  51 points  Plaguebloom - Eastern Plaguelands - subzone 3
--   8667  43 points  Plaguebloom - Eastern Plaguelands - subzone 4
--   5645   2 points  Mineral nodes - Searing Gorge - multinodes subzone 19
--   5936   4 points  Mineral nodes - Feralas - subzone 57
--   5937   1 point   Mineral nodes - Feralas - subzone 58
--
-- vmangos is the oracle for the counts. It models the same zone as 15 single-node pools
-- (`max_limit` 1, one per named location) over 96 spawn points, i.e. **15 Plaguebloom nodes up at
-- once in Eastern Plaguelands**. classic-db carries 191 spawn points across four subzone pools
-- instead, so the 15 are apportioned by each pool's share of those points (largest-remainder):
-- 41/191→3, 56/191→5, 51/191→4, 43/191→3. Total 15, matching vmangos exactly.
--
-- The mineral pools take `max_limit` 1, which is what every one of their siblings carries —
-- 5641, 5646, 5647, 5648 and 5650 in the same Searing Gorge multinode group, 5934, 5938 and 5939
-- in the same Feralas run.
--
-- Neither oracle has these rows: cmangos/classic-db is missing them (this is the defect), and
-- vmangos's pool ids are its own and do not map onto classic-db's. Written self-contained so it
-- can be contributed back to cmangos/classic-db verbatim. See `content-fixes/README.md`.

DELETE FROM `pool_template` WHERE `entry` IN (5645, 5936, 5937, 8648, 8654, 8660, 8667);

INSERT INTO `pool_template` (`entry`, `max_limit`, `description`) VALUES
(5645, 1, 'Mineral nodes - Searing Gorge - multinodes subzone 19'),
(5936, 1, 'Mineral nodes - Feralas - subzone 57'),
(5937, 1, 'Mineral nodes - Feralas - subzone 58'),
(8648, 3, 'Plaguebloom - Eastern Plaguelands - subzone 1'),
(8654, 5, 'Plaguebloom - Eastern Plaguelands - subzone 2'),
(8660, 4, 'Plaguebloom - Eastern Plaguelands - subzone 3'),
(8667, 3, 'Plaguebloom - Eastern Plaguelands - subzone 4');
