-- The `AuctionHouse.dbc` house each listing was created at.
--
-- upstream: cmangos `auction.houseid` — `AuctionHouseObject::AddAuction` stores the auctioneer's
-- house (`GetAuctionHouseEntry`), and `AuctionEntry::GetHouseId` reads it back as the sender of the
-- listing's letters and the house word of its bidder notifications. `house` stays the pool the
-- listing is in (0 Alliance, 1 Horde, 2 neutral); a pool holds several houses (Stormwind,
-- Ironforge and Darnassus all list into the Alliance pool), which `house` alone cannot tell apart.
-- NULL marks a listing saved before this column, which answers its pool's house.
ALTER TABLE vanilla.auction ADD COLUMN house_id smallint;
