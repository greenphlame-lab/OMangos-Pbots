-- Gift wrapping (CMSG_WRAP_ITEM / CMSG_OPEN_ITEM).
--
-- Dynamic per-instance item flags (ITEM_FIELD_FLAGS / ITEM_DYNFLAG_*). Today this carries the
-- wrapped-gift bit (ITEM_DYNFLAG_WRAPPED = 0x08); 0 = none. upstream: the ITEM_FIELD_FLAGS field
-- that cmangos persists inside item_instance. IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.item_instance
  ADD COLUMN IF NOT EXISTS dyn_flags integer NOT NULL DEFAULT 0;

-- A wrapped gift's original identity, restored when the recipient unwraps it (CMSG_OPEN_ITEM
-- restores entry + flags from here, then deletes the row). `owner_guid` is the player who wrapped
-- it (the gift's creator, shown in the tooltip). upstream: the `character_gifts` table
-- (item_guid, entry, flags, owner). On wrap the item's own entry is rewritten to the wrapper paper.
CREATE TABLE IF NOT EXISTS vanilla.character_gifts (
    item_guid  integer PRIMARY KEY REFERENCES vanilla.item_instance (item_guid) ON DELETE CASCADE,
    owner_guid integer NOT NULL,
    entry      integer NOT NULL,
    flags      integer NOT NULL DEFAULT 0
);
