-- The dated PvP honor contribution log: one row per AddHonorCP award, used to recompute the
-- yesterday / last-week honor UI fields by date. `cp_day` is the day number (unix seconds / 86400,
-- UTC; epoch day 0 is a Thursday, so `cp_day % 7 == 0` marks the maintenance day). upstream:
-- `character_honor_cp` aggregated by `UpdateHonor`. IF NOT EXISTS keeps it idempotent.
CREATE TABLE IF NOT EXISTS vanilla.character_honor_cp (
  id            bigserial PRIMARY KEY,
  character_guid integer  NOT NULL,
  victim_id     integer   NOT NULL DEFAULT 0,
  victim_type   smallint  NOT NULL DEFAULT 0,
  honor         real      NOT NULL,
  cp_day        integer   NOT NULL,
  is_kill       boolean   NOT NULL DEFAULT false,
  kill_type     smallint  NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS idx_character_honor_cp_guid_day
  ON vanilla.character_honor_cp (character_guid, cp_day);

-- The weekly honor maintenance's last-run day, so a restart on the maintenance day cannot re-run it.
CREATE TABLE IF NOT EXISTS vanilla.honor_maintenance (
  id           integer PRIMARY KEY DEFAULT 1,
  last_run_day integer NOT NULL DEFAULT 0
);
INSERT INTO vanilla.honor_maintenance (id, last_run_day) VALUES (1, 0)
  ON CONFLICT (id) DO NOTHING;
