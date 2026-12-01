-- Auction house listings. Upstream keeps an in-memory `AuctionHouseObject` per house backed by the
-- `auction` table; we treat the DB as the source of truth and query it per request (auctions are
-- global and the owner/bidder are usually offline). The listed item lives in `item_instance` (its
-- `owner_guid` is reassigned as the auction resolves) with no `character_inventory` row while listed;
-- when the auction sells, expires, or is cancelled it becomes a mail attachment (see migration 0025).
-- `house` is the auction-house type (0 alliance, 1 horde, 2 neutral). Guids are raw `ObjectGuid` low
-- parts (bigint); money is copper; `expire_time` is unix seconds (matching upstream's `time_t`).
--
-- auction is a runtime/characters table, so `dbtool schema` excludes it from the transpiled content
-- schema and `dbtool import` skips it (see `RUNTIME_TABLES`); this hand-designed table (descriptive
-- names, an identity primary key) is the only `vanilla.auction`. The `DROP` is belt-and-braces for
-- databases that still carry the old 1:1 transpiled table from before that exclusion.
DROP TABLE IF EXISTS vanilla.auction;

CREATE TABLE vanilla.auction (
  id            integer  GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  house         smallint NOT NULL DEFAULT 0,
  item_guid     bigint   NOT NULL,
  item_entry    integer  NOT NULL,
  item_count    integer  NOT NULL DEFAULT 1,
  owner_guid    bigint   NOT NULL,
  start_bid     integer  NOT NULL DEFAULT 0,
  current_bid   integer  NOT NULL DEFAULT 0,
  buyout        integer  NOT NULL DEFAULT 0,
  bidder_guid   bigint   NOT NULL DEFAULT 0,
  deposit       integer  NOT NULL DEFAULT 0,
  expire_time   bigint   NOT NULL
);

CREATE INDEX auction_house_idx ON vanilla.auction (house);
CREATE INDEX auction_owner_idx ON vanilla.auction (owner_guid);
CREATE INDEX auction_bidder_idx ON vanilla.auction (bidder_guid);
