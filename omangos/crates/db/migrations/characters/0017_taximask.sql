-- Discovered flight nodes: eight little-endian u32 words (256 node bits, node id - 1 =
-- bit index), like upstream characters.taximask. Empty = fresh character; the world
-- seeds the race's starting mask (ChrRaces.startingTaxiMask) at first enter.
ALTER TABLE vanilla.character
  ADD COLUMN taximask bytea NOT NULL DEFAULT ''::bytea;
