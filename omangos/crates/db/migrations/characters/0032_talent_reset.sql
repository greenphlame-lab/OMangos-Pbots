-- Talent reset (MSG_TALENT_WIPE_CONFIRM / Player::resetTalents).
--
-- The escalating talent-reset cost curve is stateful: `reset_talents_cost` is the last cost paid
-- (copper), and `reset_talents_time` is the unix second of the last reset. The next cost climbs
-- 1g → 5g → 10g → +5g per reset to a 50g cap, decaying 5g/month back toward a 10g floor.
-- 0/0 means "never reset" (the first reset costs 1 gold). upstream: the `m_resetTalentsCost` /
-- `m_resetTalentsTime` character fields. IF NOT EXISTS keeps it idempotent.
ALTER TABLE vanilla.character
  ADD COLUMN IF NOT EXISTS reset_talents_cost integer NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS reset_talents_time bigint  NOT NULL DEFAULT 0;
