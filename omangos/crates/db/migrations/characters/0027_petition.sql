-- Guild petitions (charters). Upstream stores these in `petition` + `petition_sign`; we mirror that.
-- A petition is keyed by the guid of the Guild Charter item (entry 5863) the buyer carries — the
-- client addresses the petition by that item's guid. `petition_sign` holds one row per signature
-- (the account is recorded so a second character on a signed account cannot sign again). When the
-- owner turns in a charter with enough signatures, the guild is created and both rows are deleted.
-- Guids are raw `ObjectGuid` low parts (bigint), like the other dynamic tables.
CREATE TABLE IF NOT EXISTS vanilla.petition (
  petition_guid bigint NOT NULL PRIMARY KEY,
  owner_guid    bigint NOT NULL,
  name          text   NOT NULL
);

CREATE TABLE IF NOT EXISTS vanilla.petition_sign (
  petition_guid bigint  NOT NULL,
  player_guid   bigint  NOT NULL,
  account_id    integer NOT NULL,
  PRIMARY KEY (petition_guid, player_guid)
);

CREATE INDEX IF NOT EXISTS petition_owner_idx ON vanilla.petition (owner_guid);
CREATE INDEX IF NOT EXISTS petition_sign_account_idx ON vanilla.petition_sign (petition_guid, account_id);
