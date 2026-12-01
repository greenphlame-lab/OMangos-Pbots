-- Player corpses persist across restarts and exist independently of their owner being online, so
-- another player can see (and, in a battleground, loot) a corpse whose owner has logged off, and the
-- periodic stale-corpse sweep can convert an abandoned resurrectable body into bones. We previously
-- stored only the corpse *location* on the character row and rebuilt the corpse cosmetically when its
-- owner re-entered the map; this table snapshots the whole resurrectable body the way upstream's
-- `corpse` table does (Corpse::SaveToDB), so it no longer depends on the owner relogging.
--
-- Bones are never persisted (they are short-lived, in-memory only), matching upstream which asserts
-- `GetType() != CORPSE_BONES` in SaveToDB. The character-row corpse_map/x/y/z columns stay: they drive
-- the owner's own corpse-run reclaim.
--
-- upstream: classic/sql/base/characters.sql `corpse` + Corpse::SaveToDB / LoadFromDB.
CREATE TABLE vanilla.corpse (
    owner_guid    integer  NOT NULL,                 -- the dead character (PK: one corpse per player)
    map           integer  NOT NULL,
    instance      integer  NOT NULL DEFAULT 0,
    position_x    real     NOT NULL,
    position_y    real     NOT NULL,
    position_z    real     NOT NULL,
    orientation   real     NOT NULL,
    zone          integer  NOT NULL DEFAULT 0,
    death_time    bigint   NOT NULL,                 -- unix seconds; drives the 3-day stale sweep
    display_id    integer  NOT NULL,
    race          smallint NOT NULL,
    gender        smallint NOT NULL,
    skin          smallint NOT NULL,
    face          smallint NOT NULL,
    hair_style    smallint NOT NULL,
    hair_color    smallint NOT NULL,
    facial_hair   smallint NOT NULL,
    flags         integer  NOT NULL,                 -- CORPSE_FIELD_FLAGS (CORPSE_FLAG_*)
    dynamic_flags integer  NOT NULL DEFAULT 0,       -- CORPSE_FIELD_DYNAMIC_FLAGS
    rank_snapshot smallint NOT NULL DEFAULT 0,       -- PvP rank at death, for insignia loot
    -- Worn gear snapshot for the corpse visual: packed little-endian pairs of (slot: u8,
    -- value: u32) where value = display_id | (inventory_type << 24). One row holds the whole set.
    equipment     bytea    NOT NULL DEFAULT '\x'::bytea,
    PRIMARY KEY (owner_guid)
);

CREATE INDEX corpse_map_instance_idx ON vanilla.corpse (map, instance);
CREATE INDEX corpse_death_time_idx ON vanilla.corpse (death_time);
