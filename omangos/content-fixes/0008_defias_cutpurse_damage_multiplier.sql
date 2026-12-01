-- OMaNGOS content fix — the Defias Cutpurse (94) hits five times as hard as its level
-- (UPSTREAM_BUGS.md U196)
--
-- classic-db `Updates/4835_charm_cls.sql:83` sets the level 5-6 Defias Cutpurse to
-- `DamageMultiplier=5`, `DamageVariance=0.2`. Through the class-level damage path
-- (`Creature::SelectLevel`) it swings for 31-35: four times the level-6 warrior mobs the same update
-- writes around it (Kobold Miner 40, Riverpaw Gnoll 285, … at 1.2 → 7-9), and more than the level
-- 8-9 Defias Bandit 116 (1.4 → 10-14). It one-shots the level 5-6 players and bots the Elwynn camps
-- are made for. The earlier rework of the same table (`4833_cls_rework.sql:359`) carries 1.4632803
-- with the usual 0.4 variance; classic-db's head state lost it, so the import cannot carry it.
--
-- Restore the rework's multiplier and variance, and rescale the stored min/max melee damage (the
-- fallback off the class-level path) to match. Idempotent: only the oversized row is touched.

UPDATE creature_template
SET DamageMultiplier = 1.4632803,
    DamageVariance = 0.4,
    MinMeleeDmg = 8.523,
    MaxMeleeDmg = 11.007
WHERE Entry = 94
  AND DamageMultiplier = 5;
