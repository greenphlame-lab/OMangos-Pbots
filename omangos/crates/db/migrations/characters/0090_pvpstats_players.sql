-- One row per online participant in a finished battleground. The five generic attributes carry
-- each battleground score subclass's objective counters; unused positions remain zero.
-- upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::EndBattleGround`'s
-- `INSERT INTO pvpstats_players`.
CREATE TABLE IF NOT EXISTS "vanilla"."pvpstats_players" (
  "battleground_id"       integer NOT NULL,
  "character_guid"        integer NOT NULL,
  "score_killing_blows"   integer NOT NULL,
  "score_deaths"          integer NOT NULL,
  "score_honorable_kills" integer NOT NULL,
  "score_bonus_honor"     integer NOT NULL,
  "score_damage_done"     integer NOT NULL,
  "score_healing_done"    integer NOT NULL,
  "attr_1"                integer NOT NULL DEFAULT 0,
  "attr_2"                integer NOT NULL DEFAULT 0,
  "attr_3"                integer NOT NULL DEFAULT 0,
  "attr_4"                integer NOT NULL DEFAULT 0,
  "attr_5"                integer NOT NULL DEFAULT 0,
  PRIMARY KEY ("battleground_id", "character_guid")
);
