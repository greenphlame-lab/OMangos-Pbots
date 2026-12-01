-- Server uptime tracking, one row per realm (upserted on each world-server start).
--
-- upstream: realmd `uptime` table (CMaNGOS keeps it in the LoginDatabase), written by mangosd's
-- `WUPDATE_UPTIME` world-update timer (`World::UpdateSessions` → UPDATE uptime/maxplayers every
-- `UpdateUptimeInterval` minutes; an INSERT at startup). We keep a single current row per realm
-- (PK `realm_id`) rather than CMaNGOS's `(realmid, starttime)` history — the realm DB is ours and
-- a maintainer reads "is it up, since when, peak players", which the upsert captures directly.
CREATE TABLE realm.uptime (
    realm_id      integer     NOT NULL PRIMARY KEY REFERENCES realm.list (id) ON DELETE CASCADE,
    -- When the current server instance started (reset on each start).
    started_at    timestamptz NOT NULL DEFAULT now(),
    -- The server build string that started it (e.g. the crate version).
    server_build  text        NOT NULL DEFAULT '',
    -- Seconds the current instance has been running, refreshed on the uptime timer.
    uptime_secs   bigint      NOT NULL DEFAULT 0,
    -- Peak concurrent players seen during the current instance.
    max_players   integer     NOT NULL DEFAULT 0
);
