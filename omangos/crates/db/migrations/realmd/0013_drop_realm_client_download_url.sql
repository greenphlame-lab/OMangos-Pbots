-- Retire the single per-realm download link.
--
-- 0012 created `portal.download` and carried every non-empty `realm.list.client_download_url` into
-- it. Now that realmd, mangos-admin and the web portal all read the new table, drop the column: two
-- sources of truth for the same link is exactly the state 0012 exists to leave behind. The `Realm`
-- proto message reserves the field numbers this column used, so the wire contract cannot silently
-- reuse them.
ALTER TABLE realm.list DROP COLUMN client_download_url;
