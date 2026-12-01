-- upstream: classic/sql/scriptdev2/spell.sql (the "-- Mage" block, :361-381), reconciling the
-- imported classic-db snapshot's `spell_scripts` with the reference's.
--
-- Two divergences were verified against the live `vanilla.spell_scripts` before writing this:
--
-- 1. The nine `spell_fire_ward_mage` / `spell_frost_ward_mage` rows the reference ships are ABSENT
--    from the import (its shatter and blizzard rows are present). The port binds both wards by id
--    in `content::spells::mage::register`, so the gap is invisible today; the names still have to
--    exist for a data-driven binding to resolve the way upstream's does.
--
-- 2. Five `spell_arcane_concentration` rows (11213, 12574-12577) are present in the import and
--    exist in NO upstream source: cmangos deleted both the script and its registration in
--    20cbeb408 ("Mage: Remove now redundant arcane concentration impl"), and the reference's
--    `sql/scriptdev2/spell.sql` names no such script. They resolve to nothing, so the loader logs
--    and skips them on every start.

DELETE FROM "vanilla"."spell_scripts"
WHERE "scriptname" = 'spell_arcane_concentration';

INSERT INTO "vanilla"."spell_scripts" ("id", "scriptname") VALUES
(543, 'spell_fire_ward_mage'),
(8457, 'spell_fire_ward_mage'),
(8458, 'spell_fire_ward_mage'),
(10223, 'spell_fire_ward_mage'),
(10225, 'spell_fire_ward_mage'),
(6143, 'spell_frost_ward_mage'),
(8461, 'spell_frost_ward_mage'),
(8462, 'spell_frost_ward_mage'),
(10177, 'spell_frost_ward_mage')
ON CONFLICT ("id") DO NOTHING;
