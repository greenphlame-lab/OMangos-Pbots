-- A schema-agnostic `creature_template` surface: the faithful `vanilla.creature_template` UNION'd
-- with the plugin-authored `plugins.creature_template`. A lookup by `entry` now resolves a template
-- no matter which schema owns it, so a GM command (`.npc add <entry>`) or a summon can place a
-- creature whose template a plugin registered via `HostInstaller::define_creature_template`. Before
-- this view those paths joined `vanilla.creature_template` alone and reported "Unknown creature
-- entry" for every plugin-defined id, even though the template existed in `plugins`.
--
-- The view lives in `plugins` (owned by this migrator) but reads `vanilla.creature_template`, which
-- the content migrations create first — `dbtool import` runs the content migrator before this one.
--
-- UNION ALL, not UNION: plugin entries occupy the host-reserved id range (see `plugins.id_cursor`),
-- far above classic-db's, so the two halves never overlap on `entry` and a dedup pass would be
-- wasted work. `SELECT *` is frozen at creation — Postgres pins the column list, which is identical
-- across both tables (`plugins.creature_template` is `LIKE vanilla.creature_template INCLUDING
-- ALL`). If a schema re-transpile adds a `creature_template` column, mirror it onto
-- `plugins.creature_template` and recreate this view in a follow-up migration.
CREATE OR REPLACE VIEW plugins.creature_template_all AS
    SELECT * FROM vanilla.creature_template
    UNION ALL
    SELECT * FROM plugins.creature_template;
