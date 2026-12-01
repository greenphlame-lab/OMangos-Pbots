-- A per-realm URL where players can download the game client this realm serves. Surfaced by the web
-- portal's realm listing as a download link; empty means "no link advertised". The realm `address`
-- is where the client connects; this is purely an out-of-band download pointer for the portal.
ALTER TABLE realm.list ADD COLUMN client_download_url text NOT NULL DEFAULT '';
