-- PvP honor accumulation. The stored rank points fix the rank (the weekly maintenance writes them;
-- a dishonorable kill subtracts immediately); the contribution + kill totals feed the honor UI.
-- The today/session kill counters are not persisted (they reset daily and the dated kill log will
-- recompute them). upstream: the `Player` honor members saved by `Player::SaveToDB`.
-- IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.character
  ADD COLUMN IF NOT EXISTS stored_honor real NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS this_week_cp real NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS this_week_kills integer NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS lifetime_honorable_kills integer NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS lifetime_dishonorable_kills integer NOT NULL DEFAULT 0;
