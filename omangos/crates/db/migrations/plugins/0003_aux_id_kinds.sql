-- Host-internal id-cursor kinds beyond the guest-facing `id-kind` WIT enum.
--
-- The installer records every resource it creates in `plugins.owned_resource`, keyed by an
-- `id_kind` that has a cursor row here (the ledger's `id_kind` foreign-keys this table). Creature
-- entries / gossip menus / game-object entries are guest-allocatable kinds. Plugin-owned auxiliary
-- TABLES (the `create-table` installer API) are not guest ids, but still need a ledger entry so
-- uninstall can drop them in reverse creation order — so they get their own cursor whose
-- `allocated_id` is just a unique sequence number (no game meaning), starting at 1.

INSERT INTO plugins.id_cursor (id_kind, next_id) VALUES
    ('table', 1);
