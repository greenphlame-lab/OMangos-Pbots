-- Each pet spell's `ActiveStates` (`ACT_ENABLED` 0xC1 = autocast on, `ACT_DISABLED` 0x81 = autocast
-- off, `ACT_PASSIVE` 0x01 = cannot autocast, `ACT_DECIDE` 0 = not decided: autocast on when the spell
-- can autocast). `Pet::_SaveSpells` writes it, `Pet::_LoadSpells` hands it to `addSpell`, so a pet's
-- autocast choices survive a relog whatever its action bar holds. upstream: `pet_spell.active`.
ALTER TABLE vanilla.pet_spell ADD COLUMN IF NOT EXISTS active integer NOT NULL DEFAULT 0;

-- Rows saved before this column read their autocast-off back from the saved bar: a spell whose
-- `abdata` button was `ACT_DISABLED` (`"129 <spell> "`) had it off. Carry that over once.
UPDATE vanilla.pet_spell ps
SET active = 129
FROM vanilla.character_pet cp
WHERE cp.pet_number = ps.pet_number
  AND ps.active = 0
  AND (' ' || cp.action_bar) LIKE ('% 129 ' || ps.spell || ' %');
