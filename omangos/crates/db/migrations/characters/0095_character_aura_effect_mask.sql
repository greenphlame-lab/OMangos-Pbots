-- The effect slots a saved aura holder was built from.
--
-- A cast can strip slots from the holder it lands: the ones its target is immune to, and a mana
-- leech aimed at a unit without mana when the spell has other effects. `Player::_SaveAuras` writes
-- the surviving slots as `effIndexMask`, and `Player::_LoadAuras` rebuilds only those, so a relog
-- does not bring back a slot the cast never applied.
--
-- Nullable on purpose: a row written before this migration was built from every slot, and NULL
-- tells the loader so.
--
-- upstream: classic/sql/base/characters.sql `character_aura` (`effIndexMask`) +
-- classic/src/game/Entities/Player.cpp `Player::_SaveAuras` / `Player::_LoadAuras`
ALTER TABLE vanilla.character_aura
    ADD COLUMN effect_mask smallint;
