-- Spell 14108 Venomhide Poison loses its poison dispel type.
--
-- upstream: classic/sql/base/dbc/cmangos_fixes/Spell.sql (447297886)
-- `UPDATE spell_template SET Dispel = 0 WHERE id = 14108;` — "was 4 (poison) - and source has
-- immunity to it - so it prevents itself with applying aura - had to remove it."
--
-- 14108 is the Venomhide Ravasaur's (6508) `creature_template_addon` aura. The Ravasaur is
-- poison-dispel immune (`creature_immunities` 6508/0/DISPEL/4), so with Dispel = 4 its own addon
-- self-cast is refused as immune and the aura's 10% proc poison never lands.
--
-- WHY POST-LOAD. classic-db ships `spell_template` without the mangos-server `cmangos_fixes`, and a
-- migration's UPDATE would be discarded by the import's TRUNCATE (see 0001's header).
--
-- Idempotent: an unconditional UPDATE to a constant.

UPDATE "vanilla"."spell_template" SET "dispel" = 0 WHERE "id" = 14108;
