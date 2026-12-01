-- The escalating corpse-reclaim death window (unix second). Repeated deaths within 5-minute steps
-- push it out, raising the reclaim delay 30→60→120s; persisted so the escalation survives a relog.
-- upstream: `characters.death_expire_time` (`m_deathExpireTime`). IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.character
  ADD COLUMN IF NOT EXISTS death_expire_time bigint NOT NULL DEFAULT 0;
