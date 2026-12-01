-- Item GUIDs become server-assigned, matching CMaNGOS's in-memory `ObjectMgr::m_hiItemGuid`
-- counter. The world process is the single source of truth for item identity: it seeds an
-- allocator from `MAX(item_guid)` at startup (see `db::item_ids::seed_from_db`) and hands out the
-- next value on each item creation, supplying it explicitly in the INSERT.
--
-- Dropping the IDENTITY leaves the column a plain `integer PRIMARY KEY`. Existing rows keep their
-- GUIDs untouched; the allocator seeds *above* the current MAX, so server-minted GUIDs can never
-- alias a surviving row. `IF EXISTS` keeps this idempotent for any DB already lacking the identity.
ALTER TABLE vanilla.item_instance
    ALTER COLUMN item_guid DROP IDENTITY IF EXISTS;
