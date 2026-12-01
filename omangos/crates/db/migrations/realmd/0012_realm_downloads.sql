-- The files a realm advertises to its players: game clients, addon packs, tools, patches.
--
-- Not an upstream port: cmangos has no web portal. This replaces `realm.list.client_download_url`
-- (migration 0008), which could hold exactly one URL per realm — not enough for a realm that ships a
-- Windows client, an experimental Linux/macOS client and an addon pack, and with nowhere to say which
-- is which. A `realm_id` of NULL means the download is site-wide rather than tied to one realm, so an
-- addon pack shared by every realm is stored once.
--
-- It lives in the `portal` schema for the same reason `portal.settings` does (migration 0003):
-- portal-facing state never mixes with the `realm.*` (authentication) or `vanilla.*` (game) schemas.
-- Like that table it is owned — created and written — by realmd, through the AdminService control
-- plane (`mangos-admin download ...`); the web portal only reads it. The cross-schema foreign key is
-- what keeps a deleted realm from leaving its downloads behind.

CREATE TABLE portal.download (
    id         integer     GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- The realm this download belongs to; NULL = site-wide (rendered in its own section).
    realm_id   integer     REFERENCES realm.list (id) ON DELETE CASCADE,
    -- What the portal shows as the link text, e.g. "Windows Client".
    label      text        NOT NULL,
    -- Where the file lives. Off-site: the portal renders this into an `href` and never serves it.
    -- Restricted to http/https by the control plane, which is also what keeps a `javascript:` URL
    -- from reaching a player-facing page.
    url        text        NOT NULL,
    -- client | addons | tools | patch  (free text, validated in the control plane), which the portal
    -- groups the list by.
    kind       text        NOT NULL DEFAULT 'client',
    -- any | windows | macos | linux  (ditto), which picks the row's icon.
    platform   text        NOT NULL DEFAULT 'any',
    -- A short operator note rendered as a badge beside the label ("experimental", "1.12.1").
    note       text        NOT NULL DEFAULT '',
    -- Operator-chosen display order within a realm; ties break on `id`.
    sort_order integer     NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- The portal reads the whole table in display order; the admin list reads one realm's slice.
CREATE INDEX download_realm_idx ON portal.download (realm_id, sort_order, id);

-- Carry the single per-realm URL 0008 introduced across. The column itself is dropped by 0013, once
-- every reader has moved to this table — expand here, contract there, so no build sees a schema its
-- code contradicts.
INSERT INTO portal.download (realm_id, label, url, kind, platform)
SELECT id, 'Game Client', client_download_url, 'client', 'any'
  FROM realm.list
 WHERE client_download_url <> '';
