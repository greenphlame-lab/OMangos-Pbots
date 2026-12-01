-- Saved raid instances and their per-character bindings. A raid map (`instance_template.reset_delay
-- > 0`, e.g. Molten Core, Onyxia, ZG) is a *persistent* private copy: the first character to enter
-- creates an `instance` row with a global reset time, and every character who zones in is bound to
-- it, so they return to the same copy (same boss state, once slice 4 lands) until the reset. Soft
-- 5-man dungeons (`reset_delay = 0`) are not stored here — they stay the transient,
-- unload-when-empty copies of slice 2. A reset sweep deletes expired rows; the FK cascade drops the
-- bindings with the copy. upstream: `instance` + `character_instance` + `DungeonPersistentState` /
-- `DungeonResetScheduler`. IF NOT EXISTS keeps it idempotent.
CREATE TABLE IF NOT EXISTS vanilla.instance (
  id         integer PRIMARY KEY,
  map        integer NOT NULL,
  reset_unix bigint  NOT NULL
);
CREATE INDEX IF NOT EXISTS instance_map_idx ON vanilla.instance (map);

CREATE TABLE IF NOT EXISTS vanilla.character_instance (
  character_guid integer NOT NULL,
  instance_id    integer NOT NULL REFERENCES vanilla.instance (id) ON DELETE CASCADE,
  permanent      boolean NOT NULL DEFAULT true,
  PRIMARY KEY (character_guid, instance_id)
);
CREATE INDEX IF NOT EXISTS character_instance_instance_idx ON vanilla.character_instance (instance_id);
