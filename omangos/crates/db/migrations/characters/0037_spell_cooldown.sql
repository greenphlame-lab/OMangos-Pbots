-- Persisted spell + category cooldowns, so a relog does not wipe them (a logout/login must not
-- reset a long cooldown like Hearthstone or a trinket). A row is either a spell cooldown
-- (spell > 0, category = 0) or a category cooldown (spell = 0, category > 0); `expire_unix` is the
-- absolute unix second the cooldown ends. Expired rows are dropped on load. upstream:
-- `character_spell_cooldown` + `Player::_Save/_LoadSpellCooldowns`. IF NOT EXISTS keeps it idempotent.
CREATE TABLE IF NOT EXISTS vanilla.character_spell_cooldown (
  character_guid integer NOT NULL,
  spell          integer NOT NULL DEFAULT 0,
  category       integer NOT NULL DEFAULT 0,
  expire_unix    bigint  NOT NULL,
  PRIMARY KEY (character_guid, spell, category)
);
