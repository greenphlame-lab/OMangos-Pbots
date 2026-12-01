-- upstream bug: UPSTREAM_BUGS.md (Scourge Invasion shard minions lack their purple particles and the
-- Spectral Soldier its second weapon).
--
-- `scourge_invasion.h` names `SPELL_SPIRIT_PARTICLES_PURPLE` (28126) the "Purple Minions Aura", and
-- classic-db's EventAI casts it on spawn for the city invaders (Skeletal Soldier 16422, Spectral
-- Apparition 16423, Spectral Spirit 16437, Skeletal Trooper 16438) — but nothing puts it on the six
-- minions a Necrotic Shard's camp summons, so they stand without the glow. vmangos carries it on
-- all six templates (`creature_template.auras`, `20210529122700_world.sql`), and gives the Spectral
-- Soldier 16298 Dual Wield (674) beside it. classic-db marks no Spectral Soldier
-- `DUAL_WIELD_FORCED`, so it swings with one hand.
--
-- The CMaNGOS home for a template's standing auras is `creature_template_addon.auras`, which
-- `Creature::Create` → `LoadCreatureAddon` casts on every spawn and summon of the entry; migration
-- 0014 gave the six minions their rows (the despawn timers). This appends the two auras to them.
--
-- Idempotent: an aura already in the list is not appended again, and a missing row is created.

INSERT INTO "vanilla"."creature_template_addon" ("entry", "auras")
VALUES
    (16141, ''),
    (16298, ''),
    (16299, ''),
    (14697, ''),
    (16379, ''),
    (16380, '')
ON CONFLICT DO NOTHING;

UPDATE "vanilla"."creature_template_addon"
SET "auras" = btrim(coalesce("auras", '') || ' 28126')
WHERE "entry" IN (16141, 16298, 16299, 14697, 16379, 16380)
  AND NOT ('28126' = ANY (string_to_array(coalesce("auras", ''), ' ')));

UPDATE "vanilla"."creature_template_addon"
SET "auras" = btrim(coalesce("auras", '') || ' 674')
WHERE "entry" = 16298
  AND NOT ('674' = ANY (string_to_array(coalesce("auras", ''), ' ')));
