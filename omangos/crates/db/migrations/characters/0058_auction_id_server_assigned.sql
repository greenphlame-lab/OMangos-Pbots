-- Auction ids become server-assigned, matching CMaNGOS's in-memory `ObjectMgr::m_AuctionId`
-- counter. The world process is the single source of truth for auction identity: it seeds an
-- allocator from `MAX(id)` at startup (see `db::auction_ids::seed_from_db`) and hands out the next
-- value on each listing, supplying it explicitly in the INSERT. This lets the listing happen
-- synchronously on the map tick and fire-and-forget only the row write.
--
-- Dropping the IDENTITY leaves the column a plain `integer PRIMARY KEY`. Existing rows keep their
-- ids untouched; the allocator seeds *above* the current MAX, so server-minted ids can never alias a
-- surviving row. `IF EXISTS` keeps this idempotent for any DB already lacking the identity.
ALTER TABLE vanilla.auction
    ALTER COLUMN id DROP IDENTITY IF EXISTS;
