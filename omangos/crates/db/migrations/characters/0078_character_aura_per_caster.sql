-- One persisted `character_aura` row per HOLDER, not per spell id.
--
-- `Player::_SaveAuras` writes one row per `SpellAuraHolder`, and a player can carry two holders of
-- one spell id at once — a cross-caster-stackable aura (a DoT, or any uncategorized buff/debuff the
-- stack rules let one holder per caster hold) gets its own holder for every caster. The oracle keys
-- the table on `(guid, caster_guid, item_guid, spell)`; `item_guid` only ever separates PASSIVE
-- holders, which `SpellAuraHolder::IsSaveToDbHolder` rejects, so the effective identity of every row
-- that is ever written is `(guid, caster_guid, spell)` and this port carries no `item_guid` column.
--
-- Keyed on `(character_guid, spell)` the second caster's holder did not merely fail to persist: the
-- upsert's `DO UPDATE SET caster_guid = …` CLOBBERED the first caster's row (caster, all three
-- rolled values and the remaining time), and the by-`(guid, spell)` delete removed the single row
-- for BOTH holders when either one ended.
--
-- The new key is a strict superset of the old one, so every existing row stays unique by
-- construction: no de-duplication and no data loss.
--
-- upstream: classic/sql/base/characters.sql `character_aura` (`PRIMARY KEY (guid, caster_guid,
-- item_guid, spell)`) + classic/src/game/Entities/Player.cpp `Player::_SaveAuras`
ALTER TABLE vanilla.character_aura
    DROP CONSTRAINT character_aura_pkey;

ALTER TABLE vanilla.character_aura
    ADD PRIMARY KEY (character_guid, spell, caster_guid);
