-- Per-instance creature respawn times, so a dead spawn stays dead across a restart.
--
-- Respawn timers were process-lived (`RespawnState::respawns`, an in-memory map), so every creature
-- in every instance respawned on a fresh clock after a restart. On a continent that is nearly
-- invisible — the timers simply restart — but inside an instance it is what makes a saved copy
-- meaningless: upstream derives a fought-in dungeon's reset window from `MAX(respawntime) + 2h`
-- (`MapPersistentStateMgr.cpp:399-418`), so with no store the window collapses to
-- `NORMAL_INSTANCE_RESET_TIME` (1800 s) from creation and a party can never rejoin the copy they
-- left. `instancing__MapPersistentStateMgr#F5` is held on exactly that.
--
-- Column shape is upstream's `creature_respawn (guid, respawntime, instance)`. `instance = 0` is the
-- continent copy, matching `MapPersistentState::m_instanceid` for a non-instanceable map.
-- `respawntime` is unix seconds — upstream stores a `uint64` `time_t`, and `bigint` is its analogue;
-- the in-memory timer is a monotonic `Instant` and is converted at the boundary, because a monotonic
-- clock is meaningless across a restart, which is the whole point of persisting it.
--
-- Both keys cascade nothing on purpose: a `creature` row is static data this schema does not own,
-- and an `instance` row going away is handled by the same startup sweep upstream uses
-- (`DELETE ... WHERE instance <> 0 AND instance NOT IN (SELECT id FROM instance)`), not by an FK —
-- an FK would delete rows for a copy that is merely not loaded yet.
--
-- upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
-- `MapPersistentState::SaveCreatureRespawnTime` (:73-96) / `LoadCreatureRespawnTimes` (:990),
-- with the expired-row purge at :993 and the orphan purge at :785.
-- IF NOT EXISTS keeps it idempotent.
CREATE TABLE IF NOT EXISTS vanilla.creature_respawn (
  guid bigint NOT NULL,
  respawntime bigint NOT NULL,
  instance integer NOT NULL DEFAULT 0,
  PRIMARY KEY (guid, instance)
);

-- The startup load reads by instance, and the per-copy purge deletes by it.
CREATE INDEX IF NOT EXISTS creature_respawn_instance_idx
  ON vanilla.creature_respawn (instance);
