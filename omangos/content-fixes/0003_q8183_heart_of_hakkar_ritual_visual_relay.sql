-- OMaNGOS content fix — Heart of Hakkar (quest 8183) turn-in plays no ritual visual
--
-- Turning in "The Heart of Hakkar" (quest 8183) to Molthor (14875, Yojamba Isle) runs
-- quest_template.CompleteScript = dbscripts_on_quest_end id 8183: Molthor faces the altar, walks his
-- ritual path and summons four Servants of the Hand (15080). classic-db ALSO ships the ritual's
-- visual chain as dbscripts_on_relay id 29 —
--   24202 "Create Heart of Hakkar Rift", 24203 "Heart of Hakkar Banning",
--   24215 "Create Heart of Hakkar Explosion", 24204 "Heart of Hakkar Implode", + sound 7059
-- — but it never wires a SCRIPT_COMMAND_START_RELAY_SCRIPT (command 45) to fire relay 29, so the
-- relay is orphaned and the turn-in shows no rift/explosion/lightning ("There is no lightning when
-- you turn in heart of hakkar"). vmangos implements the same ritual visuals (its Servants cast
-- 17321/24217/24221), confirming the effect belongs on this turn-in; classic-db simply left its own
-- relay untriggered.
--
-- Complete classic-db's intent by starting relay 29 from the quest-end script. The quest-end script's
-- source is the questgiver (Molthor), so relay 29's resSource casts fire from Molthor at the altar.
-- Delay 3000 aligns the relay with Molthor beginning the ceremony (its internal offsets then play the
-- rift at ~10s, explosion at ~25s and implode at ~28s, all within the ~68s event).
-- (cmangos/classic-db bug — the START_RELAY_SCRIPT row is missing; report upstream and drop this file
-- on the next classic-db bump.)

DELETE FROM `dbscripts_on_quest_end` WHERE `id` = 8183 AND `command` = 45 AND `datalong` = 29;

INSERT INTO `dbscripts_on_quest_end`
  (`id`, `delay`, `command`, `datalong`, `comments`)
VALUES
  (8183, 3000, 45, 29, 'The Heart of Hakkar: fire the ritual visual relay 29 (Rift/Banning/Explosion/Implode) that classic-db left untriggered');
