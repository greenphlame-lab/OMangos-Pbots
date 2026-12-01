-- Rested-XP state and the innkeeper home bind. rest_source: 0 = not resting, 1 = tavern
-- (rest_trigger holds the areatrigger id), 2 = capital city. home_* NULL = the race/class
-- start point still applies.
ALTER TABLE vanilla.character
    ADD COLUMN rest_bonus   real     NOT NULL DEFAULT 0,
    ADD COLUMN rest_source  smallint NOT NULL DEFAULT 0,
    ADD COLUMN rest_trigger integer  NOT NULL DEFAULT 0,
    ADD COLUMN logout_time  bigint   NOT NULL DEFAULT 0,
    ADD COLUMN home_map     integer,
    ADD COLUMN home_zone    integer,
    ADD COLUMN home_x       real,
    ADD COLUMN home_y       real,
    ADD COLUMN home_z       real;
