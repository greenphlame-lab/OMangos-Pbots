-- Group-level instance binds. Upstream a party's dungeon lock is ONE object shared by the group
-- (`Group::BindToInstance` writes a `group_instance` row and the group holds its own
-- `BoundInstancesMap`), for 5-man dungeons and raids alike; this port had no such table, so a raid
-- lockout was N per-character `character_instance` rows that happened to point at the same copy.
-- Nothing then represented "this GROUP is saved to this copy" independently of its current
-- membership, so the upstream behaviours keyed on the group bind — a player joining an already-saved
-- group inheriting its lock, `DungeonPersistentState::GetGroupCount`, and the group half of
-- `Group::ResetInstances` — had no object to key on.
--
-- Keyed on `player_group.id` rather than upstream's `leaderGuid`. Upstream keys on the leader
-- because its `group_instance` predates a stable group id being convenient to join against, and it
-- therefore has to `UPDATE group_instance SET leaderGuid` on every leader change. This port already
-- persists the group's own id (upstream's `groups.groupId`), so the group's identity survives a
-- leader change with no rewrite. The *behaviour* upstream attaches to a leader change — dropping the
-- group's permanent binds and adopting the new leader's — is behaviour, not bookkeeping, and is
-- ported at the call site.
--
-- Both foreign keys cascade, which is what upstream's `_DelHelper` cleanup passes do by hand:
-- `group_instance` rows are deleted when their group is gone (`LEFT JOIN groups ... WHERE
-- groups.leaderGuid IS NULL`) and when their instance is gone (`LEFT JOIN instance ... WHERE
-- instance.id IS NULL`), and `DungeonPersistentState::DeleteFromDB` drops the copy's group rows
-- along with its character rows.
--
-- upstream: classic/src/game/Groups/Group.cpp `Group::BindToInstance` (:1458) /
-- `Group::UnbindInstance` (:1492), classic/src/game/Maps/MapPersistentStateMgr.cpp
-- `MapPersistentStateManager::DeleteInstanceFromDB` (:701) / `CleanupInstances` (:775-782).
-- IF NOT EXISTS keeps it idempotent.
CREATE TABLE IF NOT EXISTS vanilla.group_instance (
  group_id integer NOT NULL REFERENCES vanilla.player_group (id) ON DELETE CASCADE,
  instance_id integer NOT NULL REFERENCES vanilla.instance (id) ON DELETE CASCADE,
  permanent boolean NOT NULL DEFAULT false,
  PRIMARY KEY (group_id, instance_id)
);

-- The reset sweep and the `.instance stats` group count both walk by copy, not by group.
CREATE INDEX IF NOT EXISTS group_instance_instance_id_idx
  ON vanilla.group_instance (instance_id);
