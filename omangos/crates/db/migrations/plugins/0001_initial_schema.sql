-- Plugin data schema for the WASM mod layer (ADR 0007 / docs/design/plugins.md).
--
-- Plugin-authored data lives in a DEDICATED `plugins` schema in the world database, separate from
-- the `vanilla` content schema, so re-running `dbtool import`/`schema` (which rebuilds `vanilla`)
-- never disturbs mods. The world loader UNION-joins `vanilla` + `plugins` at load time. This
-- migrator is applied with `search_path = plugins`, so its `_sqlx_migrations` tracking table lands
-- in `plugins`, independent of `vanilla`'s and realmd's.
--
-- Scope (E1 — the meta layer): the installed-plugin registry, the host-reserved id allocator, the
-- ownership ledger, and the durable KV store. The plugin-authored CONTENT tables (the `plugins`
-- mirrors of creature_template / spawns / gossip menus the loader UNIONs in) arrive with the
-- structured installer APIs.

CREATE SCHEMA IF NOT EXISTS plugins;

-- An installed plugin. `id` is the plugin's internal key; `name` is the stable manifest name a
-- plugin is addressed by (one component per name). `enabled` gates dispatch without uninstalling.
CREATE TABLE plugins.plugin (
    id              integer     GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name            text        NOT NULL UNIQUE,
    version         text        NOT NULL,
    -- Expansion range the component was built for (`get-core-expansion` sanity check), e.g. the
    -- inclusive `[min,max]` of supported core expansion ids.
    min_expansion   smallint    NOT NULL DEFAULT 0,
    max_expansion   smallint    NOT NULL DEFAULT 0,
    -- Whether the plugin participates in dispatch. A disabled plugin keeps its owned rows and KV.
    enabled         boolean     NOT NULL DEFAULT true,
    -- Granted capabilities (e.g. `raw-sql`), as a sorted text array; empty = sandboxed default.
    capabilities    text[]      NOT NULL DEFAULT '{}',
    installed_at    timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);

-- The host-reserved id allocator. Each kind of plugin-ownable identifier draws from a range carved
-- ABOVE classic-db's id space, so a plugin id can never collide with a content-DB id. `next_id` is
-- the cursor; it only ever increases — freed ids are tombstoned (see owned_resource.released_at),
-- never recycled, because character inventories / mail / auctions can outlive the plugin that
-- created an item.
--
-- 24-bit constraint: creature and game-object ENTRIES are packed into the 1.12 ObjectGuid as a
-- 24-bit field (`guid = counter | entry << 24 | high << 48`), so a creature/GO entry MUST be
-- < 2^24 (16,777,216) or it corrupts the guid's high bits. Vanilla content uses a tiny slice of
-- that space (creature entries peak ~18k, GO entries ~328k), so plugins take a high sub-range that
-- still fits 24 bits. Gossip-menu ids are NOT guid-packed (a plain u32 in SMSG_GOSSIP_MESSAGE), so
-- that range can sit far higher. Creature SPAWN counters are the other 24-bit guid field and get
-- their own cursor in a later migration (above vanilla's max spawn guid).
CREATE TABLE plugins.id_cursor (
    id_kind         text        PRIMARY KEY,
    next_id         integer     NOT NULL
);

INSERT INTO plugins.id_cursor (id_kind, next_id) VALUES
    ('creature_entry',       8000000),   -- 24-bit guid field; vanilla peaks ~18k, ceiling 16.7M
    ('game_object_entry',   12000000),   -- 24-bit guid field; vanilla peaks ~328k, ceiling 16.7M
    ('gossip_menu',        120000000);   -- not guid-packed (u32 menu id), so unconstrained by 24 bits

-- The ownership ledger: every resource the installer creates is recorded under its plugin and a
-- stable logical name, so installs are idempotent (re-running yields the same allocated id) and
-- uninstall can delete owned resources in reverse creation order. `released_at` non-null tombstones
-- the row: the resource is gone but its id is never reused.
CREATE TABLE plugins.owned_resource (
    plugin_id       integer     NOT NULL REFERENCES plugins.plugin(id) ON DELETE CASCADE,
    id_kind         text        NOT NULL REFERENCES plugins.id_cursor(id_kind),
    logical_name    text        NOT NULL,
    -- The host-allocated id handed to the plugin for this (kind, logical_name).
    allocated_id    integer     NOT NULL,
    -- Monotonic per-plugin creation order, so uninstall can reverse it.
    created_seq     bigint      NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    -- Set when the resource is swept (declarative re-install) or uninstalled; the id stays reserved.
    released_at     timestamptz,
    PRIMARY KEY (plugin_id, id_kind, logical_name)
);

-- An allocated id is globally unique across all plugins and never reused (tombstoned on release).
CREATE UNIQUE INDEX owned_resource_allocated_id_key
    ON plugins.owned_resource (id_kind, allocated_id);

-- The durable, plugin-scoped key/value store backing the SDK's `Persisted<T>`. Values are opaque
-- bytes (the SDK serializes); the host never interprets them. This is the ungated "store/query my
-- own data" path — raw SQL stays capability-gated.
CREATE TABLE plugins.kv (
    plugin_id       integer     NOT NULL REFERENCES plugins.plugin(id) ON DELETE CASCADE,
    key             text        NOT NULL,
    value           bytea       NOT NULL,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (plugin_id, key)
);
