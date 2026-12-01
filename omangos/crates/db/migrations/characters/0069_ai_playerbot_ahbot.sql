-- The standalone server-side AuctionHouseBot ("AHbot") needs a stable character
-- guid to own the auctions it posts and the bids it places, so that
-- `auction.owner_guid` / `auction.bidder_guid` and the `item_instance.owner_guid`
-- foreign key resolve to a real row. This seeds that dedicated system character.
--
-- The guid is fixed (not IDENTITY-assigned) so the running server can address it
-- by a compile-time constant — see `playerbot::random_mgr::ahbot::SYSTEM_CHARACTER_GUID`.
-- 50,000,000 sits far above any realistic per-realm character count, so the
-- ordinary IDENTITY sequence (which keeps allocating from the real-character high
-- water mark) will never collide with it.
--
-- v1 keeps no history/price/category tables; the AHbot reads the live auction
-- table and prices items in-process. Those `ai_playerbot_ahbot_{history,price,
-- category}` tables are a v2 follow-up (dynamic supply/demand multipliers,
-- history-derived available money, buy/sell-interval throttles).

INSERT INTO vanilla.character
    (guid, account_id, name, race, class, gender,
     skin, face, hair_style, hair_color, facial_hair,
     level, map, zone, position_x, position_y, position_z, orientation)
OVERRIDING SYSTEM VALUE
VALUES
    (50000000, 0, 'AHBot', 1, 1, 0,
     0, 0, 0, 0, 0,
     1, 0, 0, 0, 0, 0, 0);
