-- One row per finished battleground, written when `Battleground.ScoreStatistics` is on. Purely a
-- record for operators and out-of-game tooling; nothing in the server reads it back.
--
-- upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::EndBattleGround`'s
-- `INSERT INTO pvpstats_battlegrounds (id, winner_team, bracket_id, type, date)`, and the
-- `pvpstats_battlegrounds` table of the reference character schema.
CREATE TABLE IF NOT EXISTS "vanilla"."pvpstats_battlegrounds" (
  -- The battleground instance id the match ran in.
  "id"           integer     NOT NULL,
  -- 0 = alliance, 1 = horde, 2 = no winner (a premature finish that ended level).
  "winner_team"  smallint    NOT NULL,
  -- The level bracket, as `min_level / 10`.
  "bracket_id"   smallint    NOT NULL,
  -- `battleground_template.id`: 1 = Alterac Valley, 2 = Warsong Gulch, 3 = Arathi Basin.
  "type"         smallint    NOT NULL,
  -- When the match ended.
  "date"         timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY ("id", "date")
);
