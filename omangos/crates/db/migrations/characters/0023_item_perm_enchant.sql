-- The permanent enchantment applied to an item (PERM_ENCHANTMENT_SLOT), distinct from the
-- temporary slot already stored. `0`/absent means unenchanted. upstream: the `enchantments` blob
-- on `item_instance`; we keep the perm slot as its own column. IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.item_instance
  ADD COLUMN IF NOT EXISTS perm_enchant_id integer NOT NULL DEFAULT 0;
