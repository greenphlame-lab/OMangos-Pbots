-- Evolve the GM help ticket from a single live row per character into the GM-managed, history-keeping
-- model the web portal needs. Upstream's `gm_tickets` is already a surrogate-id table carrying state,
-- an assignee and a conclusion (GMTicket / GMTicketMgr); the original 0034 port collapsed that to one
-- row keyed by `character_guid` because only the player-facing CRUD was wired. The portal now provides
-- the GM-side resolution surface (status changes, comment thread), so we restore the richer shape:
--
--   * a surrogate `id` primary key, so closed/resolved tickets are retained as history rather than
--     deleted, and a character can file again after one is resolved;
--   * a `status` lifecycle (open -> assigned/escalated -> resolved/closed) the GM drives;
--   * `assignee_*` / `conclusion` / `closed_at` for who handled it and how.
--
-- The in-game "one open ticket per character" invariant is preserved by a partial unique index over
-- the *active* (not yet resolved/closed) tickets instead of the old per-character primary key, so the
-- world server's create/get/update path is unchanged in spirit. upstream: classic `gm_tickets` +
-- GMTicketMgr.

-- The old per-character primary key has to go before `character_guid` can repeat across history rows.
ALTER TABLE vanilla.gm_ticket
    DROP CONSTRAINT gm_ticket_pkey;

ALTER TABLE vanilla.gm_ticket
    ADD COLUMN id                  integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    ADD COLUMN status              text    NOT NULL DEFAULT 'open'
        CHECK (status IN ('open', 'assigned', 'escalated', 'resolved', 'closed')),
    ADD COLUMN assignee_account_id integer,           -- the GM (realm.account.id) currently handling it
    ADD COLUMN assignee_name       text,
    ADD COLUMN conclusion          text    NOT NULL DEFAULT '',
    ADD COLUMN closed_at           bigint;            -- unix seconds the ticket reached a terminal state

-- A character may have at most one *active* ticket at a time (the in-game contract); resolved/closed
-- tickets are excluded so they accumulate freely as history.
CREATE UNIQUE INDEX gm_ticket_one_active_per_character
    ON vanilla.gm_ticket (character_guid)
    WHERE status NOT IN ('resolved', 'closed');

-- List-by-character (a player's own tickets in the portal) and the GM's "all tickets" ordering.
CREATE INDEX gm_ticket_character_guid_idx ON vanilla.gm_ticket (character_guid);
CREATE INDEX gm_ticket_updated_at_idx ON vanilla.gm_ticket (updated_at);

-- The portal-only comment thread on a ticket. Players and GMs both post here; this is a web
-- side-channel and is not reflected to the in-game client (the `SMSG_GMTICKET_*` opcodes only carry
-- the ticket body). `author_account_id` references realm.account(id) but is deliberately not a foreign
-- key, matching how vanilla.character.account_id stays cross-schema and FK-free.
CREATE TABLE vanilla.gm_ticket_comment (
    id                integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    ticket_id         integer NOT NULL REFERENCES vanilla.gm_ticket (id) ON DELETE CASCADE,
    author_account_id integer NOT NULL,
    author_name       text    NOT NULL,
    is_gm             boolean NOT NULL DEFAULT false,
    body              text    NOT NULL,
    created_at        bigint  NOT NULL DEFAULT 0
);

CREATE INDEX gm_ticket_comment_ticket_id_idx ON vanilla.gm_ticket_comment (ticket_id, created_at);
