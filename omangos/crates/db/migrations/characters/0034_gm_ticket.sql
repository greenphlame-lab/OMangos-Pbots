-- A player's open GM help ticket. One per character (the in-game "open a ticket to a GM" UI). The
-- player-facing CRUD (create/view/update/delete) is served here; GM-side resolution needs the
-- future admin interface. upstream: the `gm_tickets` table behind `GMTicketMgr`.
CREATE TABLE IF NOT EXISTS vanilla.gm_ticket (
    character_guid integer  PRIMARY KEY REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    category       smallint NOT NULL DEFAULT 0,
    map            integer  NOT NULL DEFAULT 0,
    position_x     real     NOT NULL DEFAULT 0,
    position_y     real     NOT NULL DEFAULT 0,
    position_z     real     NOT NULL DEFAULT 0,
    text           text     NOT NULL DEFAULT '',
    created_at     bigint   NOT NULL DEFAULT 0,
    updated_at     bigint   NOT NULL DEFAULT 0
);
