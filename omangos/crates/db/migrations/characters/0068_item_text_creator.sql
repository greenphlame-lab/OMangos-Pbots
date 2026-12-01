-- The item's creator (`ITEM_FIELD_CREATOR`) and body-text id (`ITEM_FIELD_ITEM_TEXT_ID`). A letter
-- copied out of mail (CMSG_MAIL_CREATE_TEXT_ITEM → item 8383) records its original sender as the
-- creator and the source mail's id as the body-text id, so the existing item-text query keeps
-- serving its text and the item survives a relog. `creator_guid` is NULL for an ordinary item;
-- `item_text_id` defaults to 0 (no body). upstream: `Item`'s `ITEM_FIELD_CREATOR` /
-- `ITEM_FIELD_ITEM_TEXT_ID`. IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.item_instance
  ADD COLUMN IF NOT EXISTS creator_guid integer,
  ADD COLUMN IF NOT EXISTS item_text_id integer NOT NULL DEFAULT 0;
