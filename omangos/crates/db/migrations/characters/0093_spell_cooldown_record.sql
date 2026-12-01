-- The rest of a cooldown record: the item that made it and, on a spell row, its category.
--
-- `Player::_SaveSpellCooldowns` writes `ItemId` beside the spell and category, and
-- `_LoadSpellCooldowns` hands it back to the record; `Player::SendInitialSpells` then writes it in
-- each `SMSG_INITIAL_SPELLS` cooldown entry, which is how the client puts a used potion's cooldown
-- back on the item after a relog. The same record keeps the spell's `Category` even when that
-- category has no recovery of its own, and writes it beside the spell id too.
--
-- This table splits a record into a spell row (`category = 0`) and a category row (`spell` = the
-- owning spell), so the record's category rides the spell row as `spell_category`. Both default to
-- 0, which is what a row written before this migration meant.
--
-- upstream: classic/sql/base/characters.sql `character_spell_cooldown` (`ItemId`) +
-- classic/src/game/Entities/Player.cpp `Player::_SaveSpellCooldowns` / `_LoadSpellCooldowns`
ALTER TABLE vanilla.character_spell_cooldown
    ADD COLUMN item integer NOT NULL DEFAULT 0,
    ADD COLUMN spell_category integer NOT NULL DEFAULT 0;
