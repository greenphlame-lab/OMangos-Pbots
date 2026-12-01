-- The multiple-action-bar toggle byte (`PLAYER_FIELD_BYTES` byte 2): which extra action bars the
-- client shows (bottom-left/right, the two side bars). Set by CMSG_SET_ACTIONBAR_TOGGLES and read
-- back on relog so the UI keeps its bar layout. upstream: `Player::SetByteValue(PLAYER_FIELD_BYTES, 2, …)`.
ALTER TABLE vanilla.character
    ADD COLUMN action_bar smallint NOT NULL DEFAULT 0;
