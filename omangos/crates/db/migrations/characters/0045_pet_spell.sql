-- Spells a player's pet has *trained* (learned at a pet trainer or by leveling) beyond the initial
-- `petcreateinfo_spell` set its entry grants for free. Keyed by the pet's number (see 0043); cascades
-- when the pet is deleted. A pet's live spell book is the initial set ∪ these trained rows; an
-- "unlearn pet" clears these. upstream: `pet_spell` + `Pet::_SaveSpells`/`_LoadSpells`.
CREATE TABLE IF NOT EXISTS vanilla.pet_spell (
  pet_number integer NOT NULL REFERENCES vanilla.character_pet (pet_number) ON DELETE CASCADE,
  spell      integer NOT NULL,
  PRIMARY KEY (pet_number, spell)
);
