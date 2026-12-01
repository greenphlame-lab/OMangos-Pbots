-- The server-wide world-event state (the Ahn'Qiraj War Effort, the Scourge Invasion …),
-- persisted across restarts. One row per event key. Upstream keeps the equivalent behind its
-- SAVE_ID_* saved-variables string blobs (WorldState::Save/Load); we store it relationally.
-- The 'ahn_qiraj' row holds the phase, its countdown (ms), the Silithus boss-kill bitmask, and
-- the 30 War Effort resource turn-in counters. The 'scourge_invasion' row reuses these columns
-- (phase = state, killed_bosses = battles won, timer_ms = last attack zone).
-- IF NOT EXISTS makes the migration idempotent: a tree that already had the table applied
-- out-of-band (an early dev DB) records the migration without erroring; a fresh deploy creates it.
CREATE TABLE IF NOT EXISTS vanilla.world_event_state (
  event_key     text PRIMARY KEY,
  phase         integer NOT NULL,
  timer_ms      bigint NOT NULL,
  killed_bosses integer NOT NULL,
  counters      integer[] NOT NULL
);
