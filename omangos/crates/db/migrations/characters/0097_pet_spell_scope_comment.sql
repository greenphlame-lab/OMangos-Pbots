-- What `vanilla.pet_spell` holds, stated on the table itself. 0045's header said it kept only the
-- spells a pet *trained* beyond its free `petcreateinfo_spell` set, with the live book being their
-- union; that was never so. A pet's whole spell book is saved here — its create spells, everything
-- it trained, its passive spells — and a restored pet's book is exactly these rows. Only its family
-- passives (`PetFamilySpellsStore`, re-derived from the DBC on every arrival) are never stored.
-- upstream: classic/src/game/Entities/Pet.cpp `Pet::_SaveSpells` (:1554-1593 — every
-- `m_spells` entry but `PETSPELL_FAMILY`), `Pet::_LoadSpells` (:1538-1552).
COMMENT ON TABLE vanilla.pet_spell IS 'A pet''s whole spell book (create, trained and passive spells) with each spell''s ActiveStates; family passives are re-derived on arrival and never stored. upstream: Pet::_SaveSpells / _LoadSpells.';
