-- Purchased bank bag slots (0-6), shown in PLAYER_BYTES_2 byte 2 and priced by
-- BankBagSlotPrices.dbc. The bank items themselves are ordinary character_item rows in
-- built-in slots 39-62 (core) and 63-68 (the purchased bag slots).
ALTER TABLE vanilla.character
    ADD COLUMN bank_bag_slots smallint NOT NULL DEFAULT 0;
