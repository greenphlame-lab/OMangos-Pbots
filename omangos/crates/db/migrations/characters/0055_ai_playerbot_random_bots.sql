-- RandomPlayerbotMgr's per-bot event KV store: every runtime event a random bot tracks
-- (Randomize cooldowns, login/logout timers, counts, …) keyed by (owner, bot, event). `owner`
-- 0 is the manager's own per-bot key/value store; a non-zero owner scopes a value to a master.
-- `value` is the numeric payload, `data` an optional text payload, `valid_in` a TTL in seconds
-- (0 = never expires) measured from `last_change_time` (unix seconds). upstream: the MySQL
-- `ai_playerbot_random_bots` table (RandomPlayerbotMgr::GetValue/SetValue).
CREATE TABLE IF NOT EXISTS vanilla.ai_playerbot_random_bots (
    id                bigint  GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    owner             bigint  NOT NULL,
    bot               bigint  NOT NULL,
    event             text    NOT NULL,
    value             bigint  NOT NULL DEFAULT 0,
    last_change_time  bigint  NOT NULL DEFAULT 0,
    valid_in          bigint  NOT NULL DEFAULT 0,
    data              text    NOT NULL DEFAULT '',
    UNIQUE (owner, bot, event)
);

CREATE INDEX IF NOT EXISTS ai_playerbot_random_bots_owner_idx
    ON vanilla.ai_playerbot_random_bots (owner);
CREATE INDEX IF NOT EXISTS ai_playerbot_random_bots_bot_idx
    ON vanilla.ai_playerbot_random_bots (bot);
CREATE INDEX IF NOT EXISTS ai_playerbot_random_bots_event_idx
    ON vanilla.ai_playerbot_random_bots (event);
