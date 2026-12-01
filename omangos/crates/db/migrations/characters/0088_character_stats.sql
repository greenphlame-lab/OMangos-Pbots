-- The armory stats snapshot (`PlayerSave.Stats.MinLevel` / `PlayerSave.Stats.SaveOnlyOnLogout`).
--
-- `Player::_SaveStats` (Player.cpp:16283) writes one row per character holding the paperdoll values
-- an external site would otherwise have to re-derive from gear and auras: max health, the power
-- pools, the five stats, armour and the six school resistances, the five defensive/offensive
-- percentages, and both attack powers. Nothing in the server ever reads it back — it exists purely
-- "for external usage in database", which is why upstream gates it behind a config that defaults to
-- off and refreshes it with a DELETE + INSERT rather than tracking dirty state.
--
-- Columns are upstream's, snake_cased to match the rest of this schema: `maxhealth` -> `max_health`,
-- `maxpower1` -> `max_power1`, `resHoly` -> `res_holy`, `blockPct` -> `block_pct`, and so on.
--
-- `max_power6` / `max_power7` are carried because `classic/sql/base/characters.sql` carries them,
-- but they are always 0: classic's `MAX_POWERS` is 5 (Globals/SharedDefines.h:159), so the upstream
-- INSERT lists only `maxpower1`..`maxpower5` and the last two keep their column default. They are
-- part of the shared schema, not of anything classic writes.
--
-- `guid` is the primary key (one row per character) with `ON DELETE CASCADE`, so a hard character
-- delete takes the snapshot with it — upstream leaves the row behind, because its `character_stats`
-- has no foreign key at all and `Player::DeleteFromDB` never lists the table among its DELETEs. That
-- is an upstream leak, not a behaviour: the row is unreachable (its guid can be handed to a new
-- character, which would then read as the old one's stats until its own first save). Filed in
-- docs/porting/UPSTREAM_BUGS.md.
--
-- Purely additive: a new table with no rows, safe to re-run and safe to roll back to a build that
-- does not write it.
--
-- upstream: classic/sql/base/characters.sql `character_stats` +
-- classic/src/game/Entities/Player.cpp `Player::_SaveStats` (:16283)
CREATE TABLE IF NOT EXISTS vanilla.character_stats (
    guid                integer NOT NULL PRIMARY KEY
                            REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    max_health          integer NOT NULL DEFAULT 0,
    -- POWER_MANA, POWER_RAGE, POWER_FOCUS, POWER_ENERGY, POWER_HAPPINESS. A class only has one of
    -- them; the rest are 0, exactly as `GetMaxPower` reports them.
    max_power1          integer NOT NULL DEFAULT 0,
    max_power2          integer NOT NULL DEFAULT 0,
    max_power3          integer NOT NULL DEFAULT 0,
    max_power4          integer NOT NULL DEFAULT 0,
    max_power5          integer NOT NULL DEFAULT 0,
    -- Never written by classic (`MAX_POWERS` is 5); present because upstream's schema has them.
    max_power6          integer NOT NULL DEFAULT 0,
    max_power7          integer NOT NULL DEFAULT 0,
    strength            integer NOT NULL DEFAULT 0,
    agility             integer NOT NULL DEFAULT 0,
    stamina             integer NOT NULL DEFAULT 0,
    intellect           integer NOT NULL DEFAULT 0,
    spirit              integer NOT NULL DEFAULT 0,
    armor               integer NOT NULL DEFAULT 0,
    res_holy            integer NOT NULL DEFAULT 0,
    res_fire            integer NOT NULL DEFAULT 0,
    res_nature          integer NOT NULL DEFAULT 0,
    res_frost           integer NOT NULL DEFAULT 0,
    res_shadow          integer NOT NULL DEFAULT 0,
    res_arcane          integer NOT NULL DEFAULT 0,
    block_pct           real    NOT NULL DEFAULT 0,
    dodge_pct           real    NOT NULL DEFAULT 0,
    parry_pct           real    NOT NULL DEFAULT 0,
    crit_pct            real    NOT NULL DEFAULT 0,
    ranged_crit_pct     real    NOT NULL DEFAULT 0,
    attack_power        integer NOT NULL DEFAULT 0,
    ranged_attack_power integer NOT NULL DEFAULT 0
);
