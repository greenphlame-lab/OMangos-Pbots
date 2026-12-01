-- Parties and raids, persisted across restarts so a group survives a server bounce. Upstream
-- keeps these in its `groups` / `group_member` tables; we mirror that relationally. Guids are the
-- raw `ObjectGuid` (a player's is its counter). IF NOT EXISTS keeps the migration idempotent.
CREATE TABLE IF NOT EXISTS vanilla.player_group (
  id             integer PRIMARY KEY,
  leader_guid    bigint NOT NULL,
  is_raid        boolean NOT NULL,
  loot_method    smallint NOT NULL,
  loot_threshold smallint NOT NULL,
  master_looter  bigint NOT NULL
);

CREATE TABLE IF NOT EXISTS vanilla.player_group_member (
  group_id    integer NOT NULL REFERENCES vanilla.player_group(id) ON DELETE CASCADE,
  player_guid bigint NOT NULL,
  player_name text NOT NULL,
  subgroup    smallint NOT NULL,
  assistant   boolean NOT NULL,
  PRIMARY KEY (group_id, player_guid)
);
