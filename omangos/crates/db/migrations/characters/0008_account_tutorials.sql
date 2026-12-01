-- Per-account "seen tutorial" bits (8 little-endian u32 words) the client reports through
-- CMSG_TUTORIAL_FLAG and reads back from SMSG_TUTORIAL_FLAGS at login.
CREATE TABLE vanilla.account_tutorial (
    account_id integer PRIMARY KEY,
    flags      bytea   NOT NULL
);
