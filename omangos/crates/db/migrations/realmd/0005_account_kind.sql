-- The authoritative player-vs-bot account distinction.
--
-- Server-side playerbots (the random-bot factory) run as real accounts and
-- characters; this column is how they are separated from human player accounts.
-- The random-bot factory creates accounts with `kind = 'bot'`; every other
-- account defaults to `'player'`. The bot population policy enumerates and caps
-- bot accounts off this column rather than relying on a name prefix.
--
-- oracle: cmangos `playerbots` module (`RandomPlayerbotMgr` / `PlayerbotMgr`)
-- tracks random-bot accounts in side state keyed by a name prefix; we fold the
-- distinction into the account row itself as a first-class enum. This is a
-- mangos-rs design choice (see docs/porting/PLAYERBOTS.md and the playerbots
-- oracle in docs/porting/MAPPING.md), consistent with the hand-designed,
-- descriptive realmd schema (enum over a magic flag).
CREATE TYPE realm.account_kind AS ENUM ('player', 'bot');

ALTER TABLE realm.account
    ADD COLUMN kind realm.account_kind NOT NULL DEFAULT 'player';
