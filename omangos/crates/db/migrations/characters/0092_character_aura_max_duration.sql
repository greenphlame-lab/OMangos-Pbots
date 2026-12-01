-- A saved aura holder's maximum duration.
--
-- `Player::_SaveAuras` writes `maxduration` beside `remaintime`, and `_LoadAuras` hands both to
-- `SpellAuraHolder::SetLoadedState`; `Aura::SetLoadedState` then resumes a periodic aura's tick
-- count at `maxticks - remaintime / periodictime`. Without the maximum a reloaded Curse of Agony
-- restarted at tick 1 and replayed its weak early ticks, and a reloaded holder's maximum shrank to
-- whatever was left of it.
--
-- Nullable on purpose: a row written before this migration carries no maximum, and NULL tells the
-- loader to restore no tick position rather than read `0` as a zero-length holder.
--
-- upstream: classic/sql/base/characters.sql `character_aura` (`maxduration`) +
-- classic/src/game/Entities/Player.cpp `Player::_SaveAuras` / `Player::_LoadAuras`
ALTER TABLE vanilla.character_aura
    ADD COLUMN max_duration_ms integer;
