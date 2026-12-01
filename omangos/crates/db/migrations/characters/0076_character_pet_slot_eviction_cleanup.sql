-- One-off cleanup of the `character_pet` rows leaked before `pets::save_pet` performed upstream's
-- slot bookkeeping. `Pet::SavePetToDB` demotes whoever holds the target slot to
-- `PET_SAVE_NOT_IN_SLOT` and, for a HUNTER_PET saved as `PET_SAVE_AS_CURRENT` (or dismissed past the
-- last stable slot), deletes every other row of that owner in the current / not-in-slot range — so
-- an owner holds at most one live pet. The port only deleted by pet_number, so every fresh tame
-- minted a row and the old ones survived: 24316 rows over 312 owners on the reference deployment,
-- one owner holding 2995, where upstream permits 312. `load_current_pet` reads the slot without an
-- ORDER BY, so a hunter could also be handed an old pet at login. `pet_spell` rows follow the delete
-- through its ON DELETE CASCADE.
-- upstream: classic/src/game/Entities/Pet.cpp `Pet::SavePetToDB`.

-- Hunter pets: keep only the newest current/not-in-slot row per owner (the pet the owner logged out
-- with), matching the "prevent existence another hunter pet" DELETE.
DELETE FROM vanilla.character_pet cp
WHERE cp.pet_type = 1
  AND (cp.slot = 0 OR cp.slot > 2)
  AND EXISTS (
      SELECT 1
      FROM vanilla.character_pet newer
      WHERE newer.owner_guid = cp.owner_guid
        AND newer.pet_type = 1
        AND (newer.slot = 0 OR newer.slot > 2)
        AND (newer.save_time, newer.pet_number) > (cp.save_time, cp.pet_number)
  );

-- Other pet types (warlock minions, guardians, mini pets): upstream never deletes these, it demotes
-- the previous occupant of the slot to PET_SAVE_NOT_IN_SLOT (100), so retire stale duplicates in the
-- current and stable slots the same way rather than dropping them. No such row is known to exist —
-- every leaked row on the reference deployment is a hunter pet — but the statement keeps the
-- one-row-per-(owner, slot) invariant the fixed save path now maintains.
UPDATE vanilla.character_pet cp
SET slot = 100
WHERE cp.pet_type <> 1
  AND cp.slot BETWEEN 0 AND 2
  AND EXISTS (
      SELECT 1
      FROM vanilla.character_pet newer
      WHERE newer.owner_guid = cp.owner_guid
        AND newer.pet_type = cp.pet_type
        AND newer.slot = cp.slot
        AND (newer.save_time, newer.pet_number) > (cp.save_time, cp.pet_number)
  );
