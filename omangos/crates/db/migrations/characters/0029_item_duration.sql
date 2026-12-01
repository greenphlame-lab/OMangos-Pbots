-- The remaining lifetime of a time-limited item (conjured food/water, temporary quest items),
-- in seconds. NULL means "use the template's full duration" (a freshly-created or non-expiring
-- item); the server counts it down and destroys the item at zero, persisting the remainder here
-- so a relog continues the countdown. upstream: `item_instance.duration` (ITEM_FIELD_DURATION).
-- IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.item_instance
  ADD COLUMN IF NOT EXISTS duration integer;
