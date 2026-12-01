-- Character (dynamic) data for the vanilla expansion.
--
-- These tables live in the per-expansion `vanilla` schema alongside the (1:1-transpiled) world
-- content, but are hand-authored: they are written by our world server at runtime, not imported from
-- classic-db. They are applied by the world server (which owns the `vanilla` schema) via a migrator
-- whose tracking table lives in `vanilla` (set via `search_path`), independent of realmd's.
--
-- Scope (M2, identity-only): enough to enumerate, create, and delete characters. The rest of the
-- character bring-up — starting outfit/`equipment_cache`, stats, spells, action bars, pets, guild
-- membership — arrives with the "enter world" milestone and is intentionally absent here.

CREATE SCHEMA IF NOT EXISTS vanilla;

-- A player character on this realm. `guid` is the low part of the player `ObjectGuid`.
CREATE TABLE vanilla.character (
    guid            integer     GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- Owning account: `realm.account(id)`. Deliberately not a foreign key — the shared `realm` schema
    -- and the per-expansion `vanilla` schema have separate lifecycles, so we don't couple them.
    account_id      integer     NOT NULL,
    name            text        NOT NULL,
    race            smallint    NOT NULL,
    class           smallint    NOT NULL,
    gender          smallint    NOT NULL,
    -- Appearance, decomposed from cmangos's packed `playerBytes`/`playerBytes2` (recomposed at the
    -- codec boundary): skin/face/hair_style/hair_color from `playerBytes`, facial_hair from `playerBytes2`.
    skin            smallint    NOT NULL,
    face            smallint    NOT NULL,
    hair_style      smallint    NOT NULL,
    hair_color      smallint    NOT NULL,
    facial_hair     smallint    NOT NULL,
    level           smallint    NOT NULL,
    -- Starting position, resolved from `vanilla.playercreateinfo` at creation.
    map             integer     NOT NULL,
    zone            integer     NOT NULL,
    position_x      real        NOT NULL,
    position_y      real        NOT NULL,
    position_z      real        NOT NULL,
    orientation     real        NOT NULL,
    player_flags    integer     NOT NULL DEFAULT 0,
    -- `at_login` action bitmask (bit 0 = first login, then rename/customize/…), as cmangos stores it.
    at_login_flags  integer     NOT NULL DEFAULT 0,
    created_at      timestamptz NOT NULL DEFAULT now()
);

-- Character names are unique across the realm, case-insensitively (the client title-cases them).
CREATE UNIQUE INDEX character_name_lower_key ON vanilla.character (lower(name));

-- Enumerating a character list is "all characters on an account".
CREATE INDEX character_account_id_idx ON vanilla.character (account_id);
