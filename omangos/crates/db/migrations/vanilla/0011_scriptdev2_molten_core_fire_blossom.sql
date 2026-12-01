-- upstream: classic/sql/scriptdev2/spell.sql (19636) and
-- classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/molten_core/
-- molten_coreScripts.cpp `FireBlossom`.
--
-- The imported classic-db snapshot predates CMaNGOS's Fire Blossom registration. Keep the
-- database name aligned with the corrected `RegisterSpellScript` name in ca0775fe so startup can
-- pair spell 19636 with the native AuraScript.

INSERT INTO "vanilla"."spell_scripts" ("id", "scriptname") VALUES
(19636, 'spell_fire_blossom')
ON CONFLICT ("id") DO UPDATE SET "scriptname" = EXCLUDED."scriptname";
