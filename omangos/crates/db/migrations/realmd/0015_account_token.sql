-- Per-account second logon factor.
--
-- upstream: cmangos realmd `account.token` — a base32 TOTP secret. When set, the logon challenge
-- asks a 1.12 client for a PIN on its number grid (`SECURITY_FLAG_PIN`) and a 2.4.3+ client for an
-- authenticator code (`SECURITY_FLAG_AUTHENTICATOR`), and the logon proof must carry the current
-- six-digit code. Like upstream, it is set by editing the row; `NULL` or empty means password only.
ALTER TABLE realm.account ADD COLUMN token text;
