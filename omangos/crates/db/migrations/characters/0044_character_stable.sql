-- A hunter's purchased stable-slot count (0..2). Upstream stores it as `character.stable_slots`; we
-- keep it in a tiny side table so the count loads/saves with the pet subsystem rather than widening
-- the main character row. A missing row means zero slots. The stabled pets themselves are ordinary
-- `character_pet` rows with `slot` 1..2 (see 0043). upstream: `Player::m_stableSlots`.
CREATE TABLE IF NOT EXISTS vanilla.character_stable (
  owner_guid bigint   PRIMARY KEY,
  slots      smallint NOT NULL DEFAULT 0
);
