-- OMaNGOS content fix — Majordomo Executus's Ragnaros-summon dialogue has no text
--
-- Once Majordomo Executus (12018) submits, he turns friendly and opens his gossip; walking its three
-- pages summons Ragnaros. `boss_majordomo_executus.cpp` sends `npc_text` ids 4995, 5011 and 5012 for
-- those pages (`TEXT_ID_SUMMON_1..3`), and the options that advance them are `gossip_texts`
-- -3409000 "Tell me more.", -3409001 "What else do you have to say?" and -3409002 "You challenged us
-- and we have come. Where is this master you speak of?".
--
-- classic-db (88add820) has **no row at all** for npc_text 4995/5011/5012 — the options ship, the
-- pages they belong to do not — so the whole summon dialogue renders blank and the raid clicks
-- through three empty pages to reach Ragnaros. vmangos does not script this gossip chain at all, so
-- the dialogue is missing from both oracles.
--
-- This is **cmangos/classic-db#334, still open**, so it cannot come through the normal import and
-- lives here until it merges. Both review comments on that PR are addressed here:
--
--   * AnonXS — "add your fix to a normal file in /Updates, Instance Files are only for the content
--     already defined in them." `content-fixes/` is this port's equivalent of upstream's `Updates/`,
--     not an instance file.
--
--   * killerwife — "we try to use npc_text_broadcast_text whenever possible ... the other way
--     immediately works across all languages." Done, with one wrinkle worth carrying back to the PR:
--     these three lines are **not in `broadcast_text`** (every distinctive fragment searched against
--     all 11,104 rows at 88add820 — they are original text written for this fix, not retail strings
--     that can simply be looked up). `npc_text_broadcast_text` can only point at a `broadcast_text`
--     row, so the lines are inserted there first and mapped from there. That is what actually buys
--     the multi-language behaviour killerwife is after: the text now lives in the table with
--     `content_loc`-style translation support, and a translator has rows to fill in, which the
--     literal `npc_text` form of the PR could never offer.
--
-- Ids 50000-50002 are used for the new `broadcast_text` rows: classic-db's highest is 14746 and it
-- has nothing at or above 25000, so the range is clear of upstream. `VerifiedBuild = 0` marks them
-- as not sniffed from a retail build, which is exactly what they are.
--
-- DELETE-then-INSERT rather than the PR's `INSERT IGNORE`, so a re-import converges on this text
-- even if classic-db later ships its own rows for these ids. **Drop this file once #334 merges** —
-- see `content-fixes/README.md`.

-- The dialogue itself, in the localisable table.
DELETE FROM `broadcast_text` WHERE `Id` IN (50000, 50001, 50002);
INSERT INTO `broadcast_text` (`Id`, `Text`, `Text1`, `ChatTypeID`, `LanguageID`, `VerifiedBuild`) VALUES
(50000, 'You have proven your worth, $N. I... submit. The Firelord awaits those bold enough to challenge him. Seek his lair if you dare.', '', 0, 0, 0),
(50001, 'Ragnaros has returned to his full power. No mortal has ever faced him and survived. Are you truly prepared for what lies ahead?', '', 0, 0, 0),
(50002, 'Then I shall summon him. Prepare yourselves -- there is no turning back once the Firelord awakens.', '', 0, 0, 0);

-- Bind the three gossip pages to them. `ObjectMgr::LoadGossipText`'s broadcast branch overrides the
-- whole `npc_text` record, so any literal row for these ids would be dead weight — clear it.
DELETE FROM `npc_text` WHERE `ID` IN (4995, 5011, 5012);
DELETE FROM `npc_text_broadcast_text` WHERE `Id` IN (4995, 5011, 5012);
INSERT INTO `npc_text_broadcast_text` (`Id`, `Prob0`, `BroadcastTextId0`) VALUES
(4995, 1, 50000),
(5011, 1, 50001),
(5012, 1, 50002);
