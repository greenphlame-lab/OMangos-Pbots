-- The creature-spawn guid-counter cursor.
--
-- A spawned creature's guid is `counter | entry << 24 | high << 48` (see 0001's 24-bit note); the
-- COUNTER is the other 24-bit field. Plugin spawn counters must therefore (a) stay < 2^24
-- (16,777,216) and (b) sit above vanilla's highest `creature.guid` so a UNION-loaded plugin spawn
-- never collides with a content spawn. Vanilla's max spawn guid is ~5.3M, so plugins start at 10M
-- (≈2x growth headroom for content, ~6.7M plugin spawns available below the ceiling).
--
-- This is a host-internal cursor (no guest `id-kind` enum value) used by the `spawn-creature`
-- installer API; like `table` (0003) it records ownership so uninstall can remove the spawns.

INSERT INTO plugins.id_cursor (id_kind, next_id) VALUES
    ('creature_spawn', 10000000);
