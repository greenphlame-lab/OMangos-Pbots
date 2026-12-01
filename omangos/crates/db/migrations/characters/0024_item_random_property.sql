-- The rolled random property (`ItemRandomProperties.dbc` id) an item instance carries — the "of the
-- Bear"-style suffix and its enchant bonuses, rolled once at creation from `item_enchantment_template`.
-- `0` = none. upstream: `item_instance.randomPropertyId`. IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.item_instance
  ADD COLUMN IF NOT EXISTS randomprop_id integer NOT NULL DEFAULT 0;
