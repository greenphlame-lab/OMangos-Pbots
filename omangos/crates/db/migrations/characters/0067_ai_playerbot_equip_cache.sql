-- The playerbot equip cache: for every (class, spec, level, slot, quality) the list of item ids a
-- bot of that build may equip there. Computing it from scratch is a `class × level × slot × spec ×
-- quality × prototypes` scan that stalls boot for minutes, so the result is persisted here and
-- reused across restarts (RandomItemMgr::BuildEquipCache; the MySQL `ai_playerbot_equip_cache`).
--
-- Invalidation is automatic via a fingerprint (see `equip_cache::fingerprint`): the companion
-- `_meta` table stores the hash of every input the cache was built from — `randomBotMaxLevel`, the
-- item prototypes, the per-item stat weights / min-levels (which fold in weight scales and the
-- quest/vendor/drop classifier), the expansion class-mask, and a build-logic version stamp. On boot
-- the pool recomputes that hash; if it differs from the stored one the persisted rows are ignored
-- and the cache is rebuilt (in parallel) and re-persisted. Truncating either table also forces a
-- rebuild, as an operator escape hatch.
CREATE TABLE IF NOT EXISTS vanilla.ai_playerbot_equip_cache (
    clazz   smallint NOT NULL,
    spec    smallint NOT NULL,
    level   integer  NOT NULL,
    slot    smallint NOT NULL,
    quality smallint NOT NULL,
    item_id integer  NOT NULL
);

-- The pool queries the whole table in one shot at init; no per-key index is needed (it is loaded
-- into the in-memory BTreeMap and queried there), but index the build key for ad-hoc inspection.
CREATE INDEX IF NOT EXISTS ai_playerbot_equip_cache_key_idx
    ON vanilla.ai_playerbot_equip_cache (level, clazz, spec, slot, quality);

-- Single-row fingerprint of the inputs the persisted rows were built from. A mismatch (or an empty
-- table) on boot triggers a rebuild + rewrite.
CREATE TABLE IF NOT EXISTS vanilla.ai_playerbot_equip_cache_meta (
    fingerprint bigint NOT NULL
);
