-- Runtime settings for the player web portal.
--
-- Not an upstream port: cmangos has no web portal. This table is owned (created and written) by
-- realmd, since the portal toggle is driven through the realmd AdminService gRPC control plane
-- (`mangos-admin portal registration ...`). The web portal only *reads* it to decide whether to
-- accept new registrations. It lives in its own `portal` schema so portal-facing state never mixes
-- with the `realm.*` (authentication) or `vanilla.*` (game) schemas.

CREATE SCHEMA IF NOT EXISTS portal;

-- A single-row settings table: the `id = 1` check makes the singleton explicit, so readers can
-- `SELECT ... WHERE id = 1` and writers `UPDATE ... WHERE id = 1` without ambiguity.
CREATE TABLE portal.settings (
    id                integer     PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    -- When false, the portal refuses new account registrations (existing accounts are unaffected).
    registration_open boolean     NOT NULL DEFAULT true,
    updated_at        timestamptz NOT NULL DEFAULT now()
);

INSERT INTO portal.settings (id) VALUES (1);
