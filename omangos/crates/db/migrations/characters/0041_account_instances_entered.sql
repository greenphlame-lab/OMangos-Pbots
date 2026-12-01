-- Persisted new-instance throttle: which non-raid-dungeon copies an account has recently created,
-- so the per-hour cap (`PLAYER_NEW_INSTANCE_LIMIT_PER_HOUR`) survives a relog and cannot be reset by
-- logging out. Scoped to the account (not the character) because the limit is account-wide, and one
-- account holds one in-world session at a time. `expire_unix` is the absolute unix second the entry
-- stops counting (creation time + one hour); expired rows are dropped on load. upstream:
-- `account_instances_entered` + `Player::_LoadCreatedInstanceTimers/_SaveNewInstanceIdTimer`.
-- IF NOT EXISTS keeps it idempotent.
CREATE TABLE IF NOT EXISTS vanilla.account_instances_entered (
  account_id  integer NOT NULL,
  instance_id integer NOT NULL,
  expire_unix bigint  NOT NULL,
  PRIMARY KEY (account_id, instance_id)
);
