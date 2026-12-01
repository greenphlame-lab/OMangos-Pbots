-- The rest of a saved aura holder's live state: its stack count, the proc charges it has left, and
-- each effect slot's current amount.
--
-- `Player::_SaveAuras` writes `stackcount`, `remaincharges` and `basepoints0..2` (each effect's
-- current `m_amount`) and `_LoadAuras` hands them back through `SetLoadedState`. Without them a
-- relog, or any far teleport (which reloads the carried auras from this table), rebuilt every
-- holder fresh: Lightning Shield back to 3 charges, Inner Fire to 20, a half-spent Power Word:
-- Shield to its full pool, a five-stack debuff to one stack.
--
-- Nullable on purpose: a row written before this migration carries no state, and NULL tells the
-- loader to keep the freshly rebuilt holder's values rather than read a `0` as "no charges left".
--
-- upstream: classic/sql/base/characters.sql `character_aura` (`stackcount`, `remaincharges`,
-- `basepoints0`, `basepoints1`, `basepoints2`) + classic/src/game/Entities/Player.cpp
-- `Player::_SaveAuras` / `Player::_LoadAuras`
ALTER TABLE vanilla.character_aura
    ADD COLUMN stacks integer,
    ADD COLUMN charges integer,
    ADD COLUMN amount1 integer,
    ADD COLUMN amount2 integer,
    ADD COLUMN amount3 integer;
