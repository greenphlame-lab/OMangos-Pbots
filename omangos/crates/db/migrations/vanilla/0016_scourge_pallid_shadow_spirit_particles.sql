-- upstream bug: UPSTREAM_BUGS.md (The Pallid Horror and the Shadow of Doom lack their purple
-- particles).
--
-- `scourge_invasion.h` names `SPELL_SPIRIT_PARTICLES_PURPLE` (28126) the "Purple Minions Aura", the
-- glow every Scourge Invasion undead wears (migration 0015 put it on the six shard-camp minions).
-- Nothing puts it on the invasion's two named horrors: the Pallid Horror that raids a capital
-- (16394 Pallid Horror, 16382 Patchwork Terror) and the Shadow of Doom a desecrated corpse rises as
-- (16143). classic-db has no addon row and no EventAI cast for them, and neither `PallidHorrorAI`
-- nor `ShadowOfDoomAI` casts it. vmangos carries it on all three templates
-- (`creature_template.auras = '28126'`, `old_migrations/20210529122700_world.sql`).
--
-- The CMaNGOS home for a template's standing auras is `creature_template_addon.auras`, which
-- `Creature::Create` → `LoadCreatureAddon` casts on every spawn and summon of the entry.
--
-- Idempotent: an aura already in the list is not appended again, and a missing row is created.

INSERT INTO "vanilla"."creature_template_addon" ("entry", "auras")
VALUES
    (16394, ''),
    (16382, ''),
    (16143, '')
ON CONFLICT DO NOTHING;

UPDATE "vanilla"."creature_template_addon"
SET "auras" = btrim(coalesce("auras", '') || ' 28126')
WHERE "entry" IN (16394, 16382, 16143)
  AND NOT ('28126' = ANY (string_to_array(coalesce("auras", ''), ' ')));
