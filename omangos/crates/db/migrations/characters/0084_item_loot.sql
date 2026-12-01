-- The contents still sitting inside an opened-but-unemptied container item — a lockbox a rogue
-- picked and walked away from, a clam opened with a full bag, a Bulging Sack whose owner logged out
-- mid-window.
--
-- Without this table those contents lived only in the map task's in-memory loot window and were
-- lost on logout: the container came back sealed and, since the roll happens once on open, its
-- items were gone for good.
--
-- One row per surviving slot. `item_id = 0` is the money row, the reference's own encoding
-- ("save money as 0 itemid data") — `amount` is then the coin in copper and `random_property` is 0.
-- The rows cascade with the container, so destroying an emptied clam clears them.
--
-- upstream: classic/src/game/Entities/Item.cpp `Item::SaveToDB` / `Item::LoadLootFromDB`
-- (the `item_loot` table) + `Loot::GetLootItemsListFor`
CREATE TABLE IF NOT EXISTS vanilla.item_loot (
    item_guid       integer NOT NULL REFERENCES vanilla.item_instance (item_guid) ON DELETE CASCADE,
    owner_guid      integer NOT NULL,
    item_id         integer NOT NULL,
    amount          integer NOT NULL,
    random_property integer NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS item_loot_item_guid_idx ON vanilla.item_loot (item_guid);
