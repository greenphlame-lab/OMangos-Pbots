-- Server-side account data: the zlib-compressed UI config / key-bindings / macros / chat-cache /
-- layout blobs the client uploads via CMSG_UPDATE_ACCOUNT_DATA and re-downloads via
-- CMSG_REQUEST_ACCOUNT_DATA. Classic splits the eight data types (NUM_ACCOUNT_DATA_TYPES = 8) into a
-- per-account set (types 0, 2, 4 — GLOBAL_CACHE_MASK 0x15) and a per-character set (types 1, 3, 5, 6,
-- 7 — PER_CHARACTER_CACHE_MASK 0xEA). Both live in the world-owned schema here, keyed by their owner.
-- We store the DECOMPRESSED bytes (the wire blob is recompressed on request); `decompressed_size`
-- is the client-reported length and `change_time` the upload timestamp.
-- upstream: `WorldSession::SetAccountData`/`GetAccountData` (the `account_data` / `character_account_data` tables).

CREATE TABLE IF NOT EXISTS vanilla.account_data (
    account_id        integer NOT NULL,
    data_type         smallint NOT NULL,
    decompressed_size integer NOT NULL DEFAULT 0,
    data              bytea   NOT NULL DEFAULT '\x',
    change_time       bigint  NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, data_type)
);

CREATE TABLE IF NOT EXISTS vanilla.character_account_data (
    character_guid    integer NOT NULL REFERENCES vanilla.character (guid) ON DELETE CASCADE,
    data_type         smallint NOT NULL,
    decompressed_size integer NOT NULL DEFAULT 0,
    data              bytea   NOT NULL DEFAULT '\x',
    change_time       bigint  NOT NULL DEFAULT 0,
    PRIMARY KEY (character_guid, data_type)
);
