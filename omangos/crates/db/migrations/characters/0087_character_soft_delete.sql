-- Soft character deletion (`CharDelete.Method = 1`) plus the restore path.
--
-- `Player::DeleteFromDB` has two modes. Mode 0 removes every row the character owns. Mode 1 keeps
-- the row and only unlinks it: "the character gets unlinked from the account, the name gets freed
-- up and appears as deleted ingame". Upstream spells that as one UPDATE:
--
--   UPDATE characters SET deleteInfos_Name = name, deleteInfos_Account = account,
--                         deleteDate = <now>, name = '', account = 0
--   WHERE guid = <guid>
--
-- so the three columns below are exactly upstream's, renamed to this schema's snake_case:
-- `deleteInfos_Name` -> `delete_infos_name`, `deleteInfos_Account` -> `delete_infos_account`,
-- `deleteDate` -> `delete_date`. All three are NULL for a live character; `delete_date IS NOT NULL`
-- is the "this character is deleted" predicate every upstream query uses, and it is the predicate
-- used here too.
--
-- `delete_date` is `bigint`: upstream stores `uint64(time(nullptr))` in a `bigint(20) unsigned`
-- column, and both the `KeepDays` sweep and the listing compare it against a unix timestamp.
--
-- The unique name index has to become PARTIAL. Upstream frees the name by blanking it, and MySQL's
-- `characters` table has only a non-unique `KEY idx_name`, so any number of rows may sit at `''`.
-- This schema instead enforces realm-wide name uniqueness with `character_name_lower_key` (0001),
-- which would (a) reject the second soft-deleted character, both at `''`, and (b) keep a
-- soft-deleted character's ORIGINAL name reserved if we kept it in `name`. Restricting the index to
-- live rows reproduces upstream's semantics exactly: deleted rows are outside the namespace, so the
-- name really is freed and a restore is the one that has to re-check availability (which
-- `HandleCharacterDeletedRestoreHelper` does, via `GetPlayerGuidByName`).
--
-- Purely additive: three nullable columns and an index swap. Existing rows get NULL, i.e. "live",
-- so every pre-existing character keeps behaving exactly as before, and a rollback to a build that
-- does not read the columns only loses the ability to see soft-deleted rows (which cannot exist
-- unless `CharDelete.Method = 1` was set).
--
-- upstream: classic/sql/base/characters.sql `characters` (`deleteInfos_Account`, `deleteInfos_Name`,
-- `deleteDate`) + classic/src/game/Entities/Player.cpp `Player::DeleteFromDB` (:4027) /
-- `Player::DeleteOldCharacters` (:4243) + classic/src/game/Chat/Chat.cpp
-- `ChatHandler::GetDeletedCharacterInfoList` (:3754)
ALTER TABLE vanilla.character
    ADD COLUMN IF NOT EXISTS delete_date          bigint,
    ADD COLUMN IF NOT EXISTS delete_infos_name    text,
    ADD COLUMN IF NOT EXISTS delete_infos_account integer;

DROP INDEX IF EXISTS vanilla.character_name_lower_key;

-- Live characters only: a soft-deleted row parks at `name = ''` and must not collide with another
-- soft-deleted row, nor reserve the name it used to hold.
CREATE UNIQUE INDEX IF NOT EXISTS character_name_lower_key
    ON vanilla.character (lower(name))
    WHERE delete_date IS NULL;

-- The `CharDelete.KeepDays` sweep is `WHERE delete_date IS NOT NULL AND delete_date < <cutoff>`, and
-- `.character deleted list` is the same predicate without the cutoff. Partial, because the
-- overwhelming majority of rows are live and never match.
CREATE INDEX IF NOT EXISTS character_delete_date_idx
    ON vanilla.character (delete_date)
    WHERE delete_date IS NOT NULL;
