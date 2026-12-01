-- The Ahn'Qiraj War Effort Phase-2 caravan tier (m_phase2Tier): during the five-day transport
-- phase the visible resource caravan shrinks one tier per remaining day. Upstream persists it in
-- the SAVE_ID_AHN_QIRAJ blob alongside the phase, timer, counters and killed-boss bitmask; we add
-- a dedicated column rather than overload one of the generic world_event_state fields.
-- The 'scourge_invasion' row leaves this at its default 0 (it has no caravan tier).
ALTER TABLE vanilla.world_event_state
  ADD COLUMN IF NOT EXISTS phase2_tier integer NOT NULL DEFAULT 0;
