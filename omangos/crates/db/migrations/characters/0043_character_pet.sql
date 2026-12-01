-- Persistent player pets (hunter beasts, warlock minions, mage water elementals). Upstream keeps the
-- active pet in memory and writes it to `character_pet` on logout / stable / dismiss; we do the same,
-- with the DB as the source of truth across sessions. A row's `slot` carries the `PetSaveMode`: 0 =
-- the current (summoned-on-login) pet, 1..2 = the two stable slots, 100 = not in a slot (a warlock
-- minion that is not auto-resummoned). One owner has at most one current pet and at most two stabled.
--
-- `pet_number` is the globally-unique pet id (upstream's `Pet::GetPetNumber`, generated from a counter
-- here by `pet_number_seq`); it keys the pet's spells and cooldowns (added with their code in a later
-- migration). Guids are raw `ObjectGuid` low parts (bigint, like the other dynamic tables); times are
-- unix seconds. `action_bar` and `teach_spells` are upstream's space-separated `abdata` /
-- `TeachSpelldata` blobs. upstream: classic `Pet::SavePetToDB` / `LoadPetFromDB` + `character_pet`.

CREATE SEQUENCE IF NOT EXISTS vanilla.pet_number_seq AS integer START 1;

CREATE TABLE IF NOT EXISTS vanilla.character_pet (
  pet_number          integer  PRIMARY KEY,
  owner_guid          bigint   NOT NULL,
  entry               integer  NOT NULL,
  model_id            integer  NOT NULL DEFAULT 0,
  created_by_spell    integer  NOT NULL DEFAULT 0,
  pet_type            smallint NOT NULL,
  level               integer  NOT NULL DEFAULT 1,
  experience          integer  NOT NULL DEFAULT 0,
  react_state         smallint NOT NULL DEFAULT 1,
  loyalty_points      integer  NOT NULL DEFAULT 0,
  loyalty_level       smallint NOT NULL DEFAULT 1,
  xp_for_next_loyalty integer  NOT NULL DEFAULT 0,
  training_points     integer  NOT NULL DEFAULT 0,
  name                text     NOT NULL DEFAULT 'Pet',
  renamed             boolean  NOT NULL DEFAULT false,
  slot                smallint NOT NULL,
  cur_health          integer  NOT NULL DEFAULT 0,
  cur_mana            integer  NOT NULL DEFAULT 0,
  cur_happiness       integer  NOT NULL DEFAULT 0,
  save_time           bigint   NOT NULL DEFAULT 0,
  reset_talents_cost  integer  NOT NULL DEFAULT 0,
  reset_talents_time  bigint   NOT NULL DEFAULT 0,
  action_bar          text     NOT NULL DEFAULT '',
  teach_spells        text     NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS character_pet_owner_idx ON vanilla.character_pet (owner_guid, slot);
