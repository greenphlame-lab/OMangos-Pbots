-- The random-bot manager's level-bucketed teleport destination cache. Each row is a world position
-- (a normal-creature spawn point) tagged with the bot level it is appropriate for; the manager draws
-- a random row at the bot's level when it periodically teleports a bot to keep it spread across the
-- world. Built once by scanning creature spawns (RandomPlayerbotMgr::PrepareTeleportCache) and reused
-- across restarts; rebuilt when the table is empty. upstream: the MySQL `ai_playerbot_tele_cache`
-- table.
CREATE TABLE IF NOT EXISTS vanilla.ai_playerbot_tele_cache (
    level   smallint NOT NULL,
    map_id  integer  NOT NULL,
    x       real     NOT NULL,
    y       real     NOT NULL,
    z       real     NOT NULL
);

-- The manager queries one random destination per (level); index the bucket key.
CREATE INDEX IF NOT EXISTS ai_playerbot_tele_cache_level_idx
    ON vanilla.ai_playerbot_tele_cache (level);
