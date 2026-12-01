-- Each character's friends and ignore list, persisted. Upstream keeps this in `character_social`;
-- we mirror it (guids are the raw `ObjectGuid`). `is_ignore` distinguishes a friend (false) from
-- an ignored contact (true). IF NOT EXISTS keeps the migration idempotent.
CREATE TABLE IF NOT EXISTS vanilla.character_social (
  char_guid    bigint NOT NULL,
  contact_guid bigint NOT NULL,
  is_ignore    boolean NOT NULL,
  PRIMARY KEY (char_guid, contact_guid, is_ignore)
);
