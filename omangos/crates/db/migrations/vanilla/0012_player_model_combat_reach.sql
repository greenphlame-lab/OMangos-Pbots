-- upstream: classic/sql/base/mangos.sql `creature_model_info` (the 17 player-race rows) and
-- classic/src/game/Entities/Unit.cpp `Unit::UpdateModelData`.
--
-- The imported classic-db snapshot pre-multiplies the model's scale into `combat_reach` for exactly
-- the four player models whose native size is not 1.0 — Tauren male 59 (4.05), Tauren female 60
-- (3.75) and both gnomes 1563/1564 (1.725) — while CMaNGOS's own core DB ships a flat 1.5 for every
-- player race, Tauren and gnome included. Every other column of all 17 player rows already matches
-- the reference byte for byte, `bounding_radius` included, so this is the one divergence.
--
-- It matters because `Unit::UpdateModelData` scales the stored value by `object_scale /
-- native_scale` and puts the result in `UNIT_FIELD_COMBATREACH`, which pads melee and spell range:
-- left as imported, two Tauren would close to 4.05 + 4.05 + 1.33 = 9.4 yards instead of the 5-yard
-- melee window, and the scale would effectively be counted twice.
--
-- Idempotent: the WHERE clause is the divergence itself.

UPDATE "vanilla"."creature_model_info"
   SET "combat_reach" = 1.5
 WHERE "modelid" IN (59, 60, 1563, 1564)
   AND "combat_reach" <> 1.5;
