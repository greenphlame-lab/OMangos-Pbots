-- Guilds, persisted across restarts. Upstream keeps these in its `guild` / `guild_rank` /
-- `guild_member` tables; we mirror that relationally. Guids are the raw `ObjectGuid` (a player's is
-- its counter). IF NOT EXISTS keeps the migration idempotent.
CREATE TABLE IF NOT EXISTS vanilla.guild (
  id               integer PRIMARY KEY,
  name             text NOT NULL UNIQUE,
  leader_guid      bigint NOT NULL,
  motd             text NOT NULL,
  info             text NOT NULL,
  created_unix     bigint NOT NULL,
  emblem_style     integer NOT NULL,
  emblem_color     integer NOT NULL,
  border_style     integer NOT NULL,
  border_color     integer NOT NULL,
  background_color integer NOT NULL
);

CREATE TABLE IF NOT EXISTS vanilla.guild_rank (
  guild_id integer NOT NULL REFERENCES vanilla.guild(id) ON DELETE CASCADE,
  rank_id  smallint NOT NULL,
  name     text NOT NULL,
  rights   integer NOT NULL,
  PRIMARY KEY (guild_id, rank_id)
);

CREATE TABLE IF NOT EXISTS vanilla.guild_member (
  guild_id     integer NOT NULL REFERENCES vanilla.guild(id) ON DELETE CASCADE,
  player_guid  bigint NOT NULL,
  player_name  text NOT NULL,
  rank_id      smallint NOT NULL,
  level        smallint NOT NULL,
  class        smallint NOT NULL,
  zone         integer NOT NULL,
  account_id   integer NOT NULL,
  public_note  text NOT NULL,
  officer_note text NOT NULL,
  logout_unix  bigint NOT NULL,
  PRIMARY KEY (guild_id, player_guid)
);
