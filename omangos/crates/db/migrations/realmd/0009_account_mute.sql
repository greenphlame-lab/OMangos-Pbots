-- Per-account chat mute (the `.mute` GM command).
--
-- upstream: cmangos `account.mutetime` + `WorldSession::m_muteTime` — a mute is per-ACCOUNT, so
-- muting one character silences every character on the account. The oracle stores a unix-epoch
-- `bigint`; translated here to `timestamptz` per the realm schema conventions.
--
-- `mute_until > now()` ⇒ the account is muted (say/yell/whisper/channel are dropped, matching
-- `WorldSession::CanSpeak`). `NULL` or a past value ⇒ not muted. `.unmute` clears it to `NULL`.
ALTER TABLE realm.account ADD COLUMN mute_until timestamptz;
