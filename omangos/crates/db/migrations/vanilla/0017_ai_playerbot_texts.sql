-- The playerbot text catalog: every line a bot says (suggestions, channel chatter, greetings,
-- goodbyes, chat replies, combat barks, loot / quest / level-up broadcasts, command replies), keyed by
-- `name`, with up to eight localised variants. `ai_playerbot_texts_chance` holds the per-name
-- probability a line is said at all (`taunt`, `aoe`, `loot`). Read once at world boot by
-- `PlayerbotTextMgr` (`crates/playerbot/src/text_mgr.rs`, loaded by `playerbot-host::texts`).
--
-- Structure only: the ~1 900 rows are content, so they ride `dbtool import` like classic-db (the
-- import applies the playerbots checkout's `sql/world/ai_playerbot_texts.sql` to MariaDB and the
-- generic load copies both tables here). A migration-held seed would be truncated by every
-- re-import. The column names are upstream's, which is what lets the generic `COPY` load them.
-- upstream: playerbots sql/world/ai_playerbot_texts.sql (MySQL -> Postgres; AUTO_INCREMENT ids kept
-- as plain integers, varchar(1024)/varchar(255) as text).
CREATE TABLE IF NOT EXISTS vanilla.ai_playerbot_texts (
    id         integer  NOT NULL PRIMARY KEY,
    -- The category the code selects by (`suggest_instance`, `hello`, `reply`, …).
    name       text     NOT NULL,
    text       text     NOT NULL,
    -- 0 = say, 1 = yell.
    say_type   smallint NOT NULL DEFAULT 0,
    -- For `name = 'reply'`: the `ChatReplyType` this line answers (0 = not understood).
    reply_type smallint NOT NULL DEFAULT 0,
    text_loc1  text     NOT NULL DEFAULT '',
    text_loc2  text     NOT NULL DEFAULT '',
    text_loc3  text     NOT NULL DEFAULT '',
    text_loc4  text     NOT NULL DEFAULT '',
    text_loc5  text     NOT NULL DEFAULT '',
    text_loc6  text     NOT NULL DEFAULT '',
    text_loc7  text     NOT NULL DEFAULT '',
    text_loc8  text     NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS ai_playerbot_texts_name_idx ON vanilla.ai_playerbot_texts (name);

CREATE TABLE IF NOT EXISTS vanilla.ai_playerbot_texts_chance (
    id          bigint NOT NULL PRIMARY KEY,
    name        text   NOT NULL,
    -- Percent (`urand(0, 100) < probability`); a name with no row is always said.
    probability bigint NOT NULL
);
