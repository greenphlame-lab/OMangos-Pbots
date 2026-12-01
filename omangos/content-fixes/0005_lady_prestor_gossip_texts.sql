-- OMaNGOS content fix — Lady Katrana Prestor's four gossip options have no text
--
-- `npc_lady_katrana_prestor` (`stormwind_city.cpp:456-459`, used at :468/:480/:484/:488) walks a
-- four-step conversation whose options are `gossip_texts` -3000120..-3000123
-- (`GOSSIP_ITEM_KAT_1..4`). **classic-db has no row for any of the four** — verified at the current
-- import:
--
--   SELECT entry FROM gossip_texts WHERE entry BETWEEN -3000130 AND -3000100 ORDER BY entry;
--   -> -3000111, -3000110, -3000109, -3000108, -3000107, -3000106, -3000105   (7 rows; 120..123 absent)
--
-- Without them `ObjectMgr::GetMangosString` returns the literal "<error>" for every option, which is
-- what upstream renders on this same data — so the port is faithful and the conversation is still
-- unplayable. The fix belongs in the content database, which is here.
--
-- WHY THIS IS NOT A STRAIGHT CARRY FROM AN ORACLE
--
-- cmangos DOES ship these four rows, but not in classic-db — they live in the server repo, at
-- `mangos-classic/sql/scriptdev2/scriptdev2.sql:2539-2542`, which this port does not import. And two
-- of the four are **truncated** there:
--
--   -3000122  'Begging your pardon'        vs retail 'Begging your pardon, Lady Prestor. That was not my intent.'
--   -3000123  'Thank you for your time'    vs retail 'Thank you for your time, Lady Prestor.'
--
-- vmangos has the full lines, but under a different system entirely — DB-driven `gossip_menu_option`
-- rows (menus 2044 -> 60400 -> 60401 -> 60402 in
-- `vmangos-core/sql/old_migrations/20200627201552_world.sql:68-71`), not the script-driven
-- `gossip_texts` a ScriptDev2 `ADD_GOSSIP_ITEM_ID` requires. So neither oracle carries correct data
-- in a form that can simply be carried across: cmangos's is the right shape but wrong text,
-- vmangos's is the right text but wrong shape. That is what earns this file its place under the
-- README's "absent from both oracles" bar.
--
-- WHERE THE TEXT COMES FROM
--
-- vmangos's rows name their `OptionBroadcastTextID`: 4991, 4993, 4995, 4997. Those ids are already
-- in **this** database — classic-db's own `broadcast_text` — carrying the full lines and, in
-- `broadcast_text_locale`, deDE/esES/frFR translations. So the text below is not invented and not
-- hand-translated: every string is copied from `broadcast_text` / a `broadcast_text_locale` row
-- already present at import, trailing newlines trimmed (4993 and 4995 store a trailing "\n" that
-- must not reach a gossip button).
--
-- IS IT ACTUALLY 1.12 TEXT? — the evidence, because `broadcast_text` alone does NOT settle it
--
-- Every row in classic-db's `broadcast_text` carries `verifiedbuild = 31882` — a BfA-era client,
-- not 1.12.1 (5875). All 11,104 of them, not just these four, so the table is wholesale
-- modern-verified. On its own that is not proof of vanilla wording. Three things settle it:
--
--   1. **vmangos ships the identical full lines.** vmangos targets 1.12.1 and nothing else, and its
--      `gossip_menu_option` chain for Lady Katrana Prestor — creature 1749, `gossip_menu_id` 2044,
--      menus 2044 -> 60400 -> 60401 -> 60402 — carries "Begging your pardon, Lady Prestor. That was
--      not my intent." and "Thank you for your time, Lady Prestor." verbatim. That is a
--      vanilla-only project independently agreeing with the retail-sourced text.
--   2. **The truncations are transparently authoring shorthand, not game text.** -3000122 and
--      -3000123 are the only two rows in the whole `gossip_texts` table with no terminal
--      punctuation, and they read as sentence fragments while their three siblings in the same
--      conversation all end "…, Lady Prestor." A script author typed a stub; Blizzard did not ship
--      a gossip button reading "Thank you for your time".
--   3. **The four are one conversation.** -3000120 and -3000121 are full sentences in cmangos's own
--      file and match `broadcast_text` exactly. Only the last two are stubs — a partial transcription,
--      not a wording change between expansions.
--
-- So the full lines are the correct vanilla data and the truncations are the defect. If a genuine
-- 1.12-verified contradiction ever turns up, it beats all three points above; nothing here is
-- stronger than a real vanilla-build source would be.
--
-- The locale columns follow 1.12's `LocaleConstant`: loc1 koKR, loc2 frFR, loc3 deDE, loc4 zhCN,
-- loc5 zhTW, loc6 esES. `MAX_LOCALE` is 7, so loc7/loc8 are left NULL deliberately — no 1.12 client
-- can name a locale beyond esES, and `broadcast_text_locale`'s esMX/ptBR/ruRU rows are therefore
-- unreachable and deliberately not carried. koKR/zhCN/zhTW have no rows upstream and stay NULL.
--
-- ONE DELIBERATE DIFFERENCE FROM CMANGOS
--
-- -3000122 and -3000123 below carry the **full vanilla lines**, not cmangos's truncated ones, so
-- these two options read differently here than on a stock cmangos server. That is intended: the
-- maintainer's ruling is the correct vanilla data, and cmangos's stubs are a transcription defect
-- rather than the 1.12 wording (see the evidence above). It is the same call `content-fixes/0004`
-- made — prefer `broadcast_text`-sourced text so translations come for free.
--
-- Contribute upstream: this belongs in classic-db as a `gossip_texts` insert. Drop this file on the
-- next classic-db bump if it lands there.

DELETE FROM gossip_texts WHERE entry IN (-3000120,-3000121,-3000122,-3000123);

INSERT INTO gossip_texts (entry, content_default, content_loc2, content_loc3, content_loc6, comment) VALUES
(-3000120,
 'Pardon the intrusion, Lady Prestor, but Highlord Bolvar suggested that I seek your advice.',
 'Pardon pour cette intrusion, dame Prestor, mais le généralissime Bolvar m''a suggéré de solliciter vos conseils.',
 'Bitte entschuldigt die Störung, Lady Prestor, aber Hochlord Bolvar schlug vor, dass ich Euren Rat suche.',
 'Perdón por la intromisión, Lady Prestor, pero el Alto Señor Bolvar me sugirió que pidiera su consejo.',
 'npc_lady_katrana_prestor GOSSIP_ITEM_KAT_1 (broadcast_text 4991)'),
(-3000121,
 'My apologies, Lady Prestor.',
 'Mille excuses, dame Prestor.',
 'Entschuldigt bitte, Lady Prestor.',
 'Discúlpame, Lady Prestor.',
 'npc_lady_katrana_prestor GOSSIP_ITEM_KAT_2 (broadcast_text 4993)'),
(-3000122,
 'Begging your pardon, Lady Prestor. That was not my intent.',
 'Je vous demande pardon, dame Prestor. Telle n''était pas mon intention.',
 'Pardon, Lady Prestor. Das war nicht meine Absicht.',
 'Pido que me disculpes, Lady Prestor. Esa no era mi intención.',
 'npc_lady_katrana_prestor GOSSIP_ITEM_KAT_3 (broadcast_text 4995)'),
(-3000123,
 'Thank you for your time, Lady Prestor.',
 'Merci de m''avoir consacré du temps, dame Prestor.',
 'Ich danke Euch für die Zeit, die Ihr aufgewendet habt, Lady Prestor.',
 'Gracias por tu tiempo, Lady Prestor.',
 'npc_lady_katrana_prestor GOSSIP_ITEM_KAT_4 (broadcast_text 4997)');
