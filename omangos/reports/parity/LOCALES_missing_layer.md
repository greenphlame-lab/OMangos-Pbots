---
area: coverage
slice: session locale / `locales_*` tables / script gossip option ids
cpp_root: ../mangos-classic
baseline: ead2f062 (2026-08-04)
status: RESOLVED (option 3 — the full locale layer; see "Resolution" below)
generated: 2026-08-05
---

# Summary

**This port has no locale layer at all, and the divergence was never approved.** Raised twice as an
explicit escalation by an agent that hit it while doing unrelated work, and filed here because that
escalation travelled only as a message — nothing in the repo recorded it.

The project rule this sits under is unambiguous: *"This is a faithful port. The ONLY permitted skips
are entries under 'Intentional divergences' in `docs/porting/M4I_AUDIT.md`."* And the handoff is
equally explicit that a doc comment asserting a divergence is **not** a decision. Two doc comments
assert this one. Neither `M4I_AUDIT.md` nor `MAPPING.md` mentions locales at all — verified.

# Findings

## F1: no session locale, so every DB string is enUS and script gossip options are hardcoded [severity: major]

- C++: every script gossip option resolves per session, at send time:
  ```
  ADD_GOSSIP_ITEM_ID(icon, textId, sender, action)
    -> GossipMenu::AddMenuItem(Icon, int32 itemText, ...)      // GossipDef.cpp:80
         uint32 loc_idx = m_session->GetSessionDbLocaleIndex();
         item_text = sObjectMgr.GetMangosString(itemText, loc_idx);
  ```
  The script stores an **id**; the string is looked up against the player's client locale.
- Rust: `send_gossip_menu(player, text_id, items: &[&str])` takes a finished English literal from
  the call site. There is no id, so there is nothing to resolve and no locale to resolve against.
- Three independent confirmations that this is structural, not a local slip:
  1. **No session-locale capture anywhere.** No `GetSessionDbLocaleIndex` equivalent in `crates/` or
     `bin/`. `config.dbc_locale` exists and is never consulted for DB strings.
  2. **Eleven `locales_*` tables are imported and read by nothing** — `locales_npc_text`,
     `locales_gossip_menu_option`, `locales_quest`, `locales_creature`, … readers: **0**.
  3. **Every DB-text loader takes the base column only.** `ScriptTexts::load` selects
     `content_default`; the `npc_text` query has no locale join.
- The two doc comments that assert it, and are the only "authority" for it:
  - `bin/vanilla-world/src/query.rs:994` — page text "is enUS-only here"
  - `crates/world-core/src/world/gm_readouts.rs:1619` — the port "answers in enGB like every other
    DBC string it prints"

### The cost is NOT only translations

**The strings silently drift from the content DB, and nothing can notice.**
`crates/content/src/eastern_kingdoms/molten_core.rs` sends `"Continue."` and `"I am ready."` where
`gossip_texts` -3409001/-3409002 say `"What else do you have to say?"` and `"You challenged us and we
have come. Where is this master you speak of?"`. **Two of three options carry wrong text today, at
enUS, with no locale question involved.** An id would have made that impossible; a literal cannot be
compared against anything, so no test and no parity sweep can catch it.

### Scale

| | count |
|---|---|
| upstream `ADD_GOSSIP_ITEM_ID` (id-based) | **24** across 10 files |
| upstream `ADD_GOSSIP_ITEM` (literal) | **1** |
| port `send_gossip_menu` call sites | **48** |
| …of those with options | **27** |
| …id-based | **0** |

Id-based is the upstream norm, not the exception.

### Why it is a one-way door

Adding locales later means revisiting all 27 option-bearing call sites and re-deriving each id from
upstream, rather than changing one resolver. The id is the thing that has to exist first.

- Reachability: every player who opens a scripted gossip menu; 2 of 3 Molten Core options are wrong
  in enUS today. The translation half is 0 today because no locale is served at all.
- Suggested fix — a hypothesis, and explicitly NOT to be actioned without a decision: a
  `gossip_texts` store keyed by the negative ids, `send_gossip_menu` taking ids instead of `&[&str]`,
  and a session-locale index threaded from the client's `CMSG_AUTH_SESSION` build/locale. An agent
  began exactly this without being asked and was stopped; it reverted cleanly.
- Owner slice: `crates/world-core/src/scripts.rs`, `crates/world-core/src/world.rs`
  (`send_gossip_menu`), ~27 sites in `crates/content`, plus the loaders in
  `bin/vanilla-world/src/query.rs`.

# The decision this needs

Not a fix — a call. Three options, and the campaign's rules say one of them must be *recorded*:

1. **Accept it as an intentional divergence** — then it belongs in `M4I_AUDIT.md` under "Intentional
   divergences" with a rationale, which currently has exactly two entries and does not include this.
   Note that accepting the *locale* half does not excuse the *drift* half: the gossip option ids are
   worth having purely so the strings cannot silently diverge from the content DB.
2. **Build the id layer only** (no locale serving) — kills the drift, leaves translations for later,
   and stops the one-way door closing.
3. **Build the full locale layer** — the faithful port, and the largest of the three.

Until one is recorded, the port carries an unapproved divergence that two doc comments describe as
though it were settled.

- Resolution (2026-08-05, `5423e905`, merged to `main` as `2381f0ca`): **option 3 — the layer is
  built.** realmd writes `account.locale` from `CMD_AUTH_LOGON_CHALLENGE` (migration
  `realmd/0011`) and the world reads it back, so a session has a language the way upstream gives it
  one — *not* from `CMSG_AUTH_SESSION`, which carries no locale in 1.12. Gossip options that
  upstream builds from a `gossip_texts` id carry the id here too, resolved through
  `broadcast_text_locale` (66,624 rows, previously unread); the eleven `locales_*` tables hold zero
  rows each and were deliberately left unread rather than given dead readers. The ~7 upstream sites
  that use a string literal keep a literal: the id-using and literal-using files are disjoint
  upstream, so converting all 27 would have been the divergence, not the fix. Three enUS-only drifts
  died with it (Majordomo's two lines, Nagmara's, the last under a stale comment claiming its id was
  absent from the DB — it is present since the classic-db carry). Mutation-checked, five mutations;
  full gate green. **Not live-verified**, and the deferred pieces are listed under "Not done" below.

# Resolution

**The maintainer ruled: option 3, build the layer.** Done. Four premises in the finding above were
wrong, and each changed the work — they are corrected here so the record is not misleading.

## Corrections to the finding

1. **The session locale does not come from `CMSG_AUTH_SESSION`.** The 1.12 auth packet carries build,
   account, seed and proof — no locale (`WorldSocket.cpp` `HandleAuthSession`, the `recvPacket >>`
   block). Upstream reads it from **`account.locale`** (field 8 of the account SELECT,
   `WorldSocket.cpp:349`/`:411`) and passes it to the `WorldSession` constructor. The realmd logon
   server is what learns it, from `CMD_AUTH_LOGON_CHALLENGE`, and writes it
   (`AuthSocket.cpp:1154`). This port had **no `locale` column on `realm.account` at all**, so the
   layer needed a migration and a realmd write before any of it could be non-inert.
2. **Upstream is not "24 id-based vs 1 literal".** It is **25 id-based** (24 `ADD_GOSSIP_ITEM_ID` +
   1 `ADD_GOSSIP_ITEM_ID_BCT`) against **17 literal** `ADD_GOSSIP_ITEM` call sites in real scripts
   (plus 2 in `scripts/examples/`). Literals are upstream's *normal* form in
   `npc_professions.cpp` (7), `npcs_special.cpp` (2), `thousand_needles`, `winterspring`,
   `the_barrens`, `silithus`, `felwood`, `burning_steppes`. The id-using and literal-using files are
   **disjoint sets** — no upstream menu mixes the two. So a wholesale conversion of all 27
   option-bearing port sites would have been *unfaithful*; the correct target was the ~20 sites
   whose upstream counterpart is id-based.
3. **The eleven `locales_*` tables are not merely unread — they are EMPTY.** All eleven hold **0
   rows**. Readers for them would be textbook dead code. The shipped content database moved its
   translations to **`broadcast_text_locale`**, which holds **66,624 rows** across 6 locales — and
   that table is real, live, and equally unread. That is where the locale work actually pays.
4. **`gossip_texts` is the right table**, and it is now populated (25 rows, all in the
   `-3999998..=-3000000` script band). But **all 25 rows have `content_loc1..8` NULL** — it carries
   no translations yet.

## Measurements

| | count |
|---|---|
| `locales_*` tables (all eleven), total rows | **0** |
| `gossip_texts` rows | 25 |
| …carrying any locale override | **0** |
| `broadcast_text_locale` rows | **66,624** (6 locales × 11,104) |
| …in locales 1.12 actually has (deDE, esES, frFR) | **33,312** |
| …in post-classic locales (esMX, ptBR, ruRU), which no 1.12 session can name | 33,312 |
| upstream id-based gossip options | 25 (24 + 1 `_BCT`) |
| …whose id resolves in `gossip_texts` | **20** |
| …whose id has no row (`GOSSIP_ITEM_KAT_1..4`, `-3000120..-3000123`) | **4** |
| …addressing `broadcast_text` instead (Un'Goro, bct 9755) | 1 |
| port `send_gossip_menu` call sites before | 48 |
| port `send_gossip_menu_ids` call sites after | **19** |

## The dead-code hazard, named

Three parts of a locale layer can compile, read correctly, and never execute:

- **An index nothing seeds.** If `realm.account.locale` is never written, every session is `enUS`
  and the resolver is decorative. Closed by writing it in realmd's logon-proof `UPDATE`, next to the
  session key, exactly where upstream writes it — and pinned by
  `realmd server::tests::the_challenge_locale_becomes_the_account_locale_name`.
- **A resolver whose fallback masks every miss.** `LocaleText::get` falls back to the default
  column, so a resolver that ignored its argument entirely would look perfect against the shipped
  data — which has no overrides to disagree with it. Closed by testing against **synthetic**
  overrides rather than the real table, and by mutation-checking that ignoring the locale fails.
- **Readers for empty tables.** The eleven `locales_*` readers are exactly this, and were
  deliberately **not** written. `locales_page_text`'s absence is now documented at
  `bin/vanilla-world/src/query.rs` as a data gap, not a missing layer.

## What was built

- `crates/world-core/src/locales.rs` — `Locale` (the seven 1.12 locales; `MAX_LOCALE` 7, so
  `content_loc7`/`content_loc8` are never read), `Locale::by_name` with upstream's `enGB` alias and
  default-on-unknown, and `LocaleText` (default + overrides, upstream's exact fallback). Documents
  why upstream's compacted storage index (`m_LocalForIndex`) cancels out and needs no port.
- `crates/db/migrations/realmd/0011_account_locale.sql` — `realm.account.locale varchar(4)`.
- `bin/realmd/src/server.rs` — the challenge's locale is persisted with the session key.
- `bin/vanilla-world/src/server.rs` — `load_account` reads it, `Session.locale` carries it,
  `player.locale` is set at login beside `client_build`.
- `crates/world-core/src/entities.rs` — `Player::locale` (session state, never persisted).
- `crates/world-core/src/scripts.rs` — `GossipTexts`, range-checked and locale-aware, logging its
  override count so an inert layer is visible to an operator.
- `crates/world-core/src/world.rs` — `ScriptCtx::send_gossip_menu_ids`, resolving per player.
- 19 converted call sites across 10 `crates/content` files.
- `bin/vanilla-world/src/query.rs` — `SMSG_NPC_TEXT_UPDATE` resolves `broadcast_text_locale` for the
  querying session, matching upstream's `BroadcastText::GetText(loc_idx, gender)`.

## Drift the id layer killed

Three option rows were sending text that disagrees with `gossip_texts` at enUS, with no locale
question involved:

| site | was | `gossip_texts` says |
|---|---|---|
| `molten_core.rs` -3409001 | `Continue.` | `What else do you have to say?` |
| `molten_core.rs` -3409002 | `I am ready.` | `You challenged us and we have come. Where is this master you speak of?` |
| `blackrock_depths.rs` -3230003 | `Give Mistress Nagmara the love potion.` | `Why don't you and Rocknot go find somewhere private...` |

The Nagmara literal carried a stale comment asserting the id "is not in the DB" — it is, since the
classic-db carry. That is the drift class an id makes structurally impossible.

## Deliberately not done

- ~~**`GetSessionDbcLocale`**~~ — **done (2026-08-05); see "The DBC locale axis" below.** The claim
  recorded here — "the `dbc` crate exposes one string column per record, so there is nothing to
  select between" — was **wrong**, and the maintainer's ruling ("if the extractor is missing shit
  then add the shit") was right. `wow_dbc`'s vanilla `LocalizedString` already parses all eight
  slots; only the *readers* were taking `.en_gb`.
- **The eleven `locales_*` readers** — 0 rows each; see the hazard above.
- **Per-receiver monster chat** (`broadcast_text` speech via `crates/world-core/src/ai.rs`).
  Upstream localises this in `WorldObject::BuildMonsterChat`, which builds *one packet per
  receiver*; the port builds one packet and fans it out. Real, live-data work, but a change to the
  chat fan-out shape rather than to the locale layer.
- **`GOSSIP_ITEM_KAT_1..4`** — left as literals with a comment; see the measurement table.
- **Andorov's vendor option** (`GOSSIP_ITEM_TRADE`, -3509001) — a script gossip option here carries
  no icon and no `(sender, action)` routing, so `GOSSIP_ICON_VENDOR` → `GOSSIP_ACTION_TRADE` has no
  faithful form yet.

# The DBC locale axis (2026-08-05)

The second half of the layer: `WorldSession::m_sessionDbcLocale`, which indexes **DBC** string slots
and is a different axis from the `m_sessionDbLocaleIndex` work above.

## The binary layout, measured not remembered

A vanilla `string_ref_loc` column is **nine consecutive DBC fields**: eight string offsets into the
string block, then a flags bitmask. Verified three ways:

- `DBCfmt.h` `MapEntryfmt = "nxixssssssssxxxxxxxixxxxxxxxxxxxxxxxxxixxx"` — eight `'s'` at fields
  4-11, then an ignored `'x'` at 12, matching `DBCStructure.h`'s `char* name[8]; // 4-11` +
  `// 12 string flags`.
- `wow_dbc`'s vanilla `LocalizedString` reads exactly eight strings + a `u32` flags.
- Parsing the extracted `Map.dbc` directly (44 rows, 42 fields, 168-byte records): map 0's slots are
  `["Eastern Kingdoms", "", "", "", "", "", "", ""]`, flags `0x3f007e`.

Slot → `LocaleConstant`: 0 enUS, 1 koKR, 2 frFR, 3 deDE, 4 zhCN, 5 zhTW, 6 esES; **slot 7 has no
`LocaleConstant`** (`MAX_LOCALE` is 7) and is never indexed. `wow_dbc` labels slots 4/5
`en_cn`/`en_tw`, so reading its *field names* as locale names would put Chinese sessions on Spanish
strings — the positions are pinned by a test rather than trusted.

## Why one file is never enough

The measurement above is the whole reason the extractor had to change: `dbc.MPQ` fills slot 0 and
leaves 1-7 blank. The translations live in `Data/<locale>/locale-<locale>.MPQ`, and upstream
assembles the eight-slot array by loading the base table and then overlaying one table per installed
locale (`LoadDBC` → `DBCStorage::LoadStringsFrom` against `dbc/<locale>/<Table>.dbc`, filling **only
empty slots**). The port's extractor emitted no locale sub-directories at all, so no amount of reader
work could have produced a second locale.

## What was built

- `tools/extractor` — `extract_locale_dbc` walks `Data/<locale>/` for each name in upstream's
  `fullLocaleNameList` (`enGB` included) and dumps its `locale-*.MPQ` chain into `<out>/dbc/<locale>/`.
- `crates/dbc` — `DBC_LOCALE_SLOTS`, `locale_string(&LocalizedString, slot)`, and
  `Dbc::load_locale_strings`, which overlays every localized table of every `dbc/<locale>/` present,
  filling only empty slots (upstream's `AutoProduceStrings` guard) and retiring a locale whole on the
  first missing table (upstream's `availableDbcLocales &= ~(1 << i)`).
- `crates/world-core/src/locales.rs` — `DbcLocales` (`DetectDBCLang` + `GetAvailableDbcLocale`),
  wiring the previously-dead `config.server.dbc_locale`.
- `bin/vanilla-world` — detection at startup (fatal if undeterminable, as upstream's `exit(1)`),
  `Session::dbc_locale` from `GetAvailableDbcLocale(account locale)`, carried onto
  `Player::dbc_locale` at login.
- Read sites converted: `map_display_name` / the new `area_display_name`, `.list areatriggers`, and
  the `.instance listbinds` / `.instance unbind` bind lines.

## Deployer action

**A re-extraction is required to get any second locale**: `bin/extractor dbc` (or `all`) now emits
`<data_dir>/dbc/<locale>/`, and an existing data root has none. Without it the server is
byte-for-byte unchanged — one available locale, everything answering slot 0 — which is exactly what
the local data root at `<dbc-root>` does today (158 flat `.dbc` files,
no locale sub-directories, slots 1-7 empty). A second locale also needs the client's
`Data/<locale>/` for that language actually installed.

## Still not done

- ~~**`ObjectMgr::GetMangosStringForDbcLocale` / `SetDbc2StorageLocaleIndex`**~~ — **done**, once
  `cb68f87a` landed the `mangos_string` store this had been waiting on. It is the one place the two
  axes meet: a **DBC** locale selecting a **DB** string.

  `mangos_strings.rs` shipped with an explicit seam — "when [the DBC-locale axis] lands it owns
  `config.server.dbc_locale`, and this function is the one call site to route through its resolver"
  — and `console_locale` now takes the DBC stores and returns
  `DbcLocales::detect(..).default_locale()` instead of indexing `ALL_LOCALES` by the raw key. That
  is `SetDbc2StorageLocaleIndex(GetDefaultDbcLocale())`, and it closes two reachable divergences:
  `DBC.Locale = 255` (**the shipped default**) read literally lands on `enUS`, where upstream
  auto-detects and answers the locale the data carries; and a configured locale the data lacks was
  pinned rather than refused, which would answer empty strings. Pinned by
  `mangos_strings::tests::the_console_locale_is_the_detected_dbc_locale_not_the_raw_config_key`.
- **`CliHandler::GetSessionDbcLocale`** returns `sWorld.GetDefaultDbcLocale()`, but the port's
  session-less readouts (`gm_readouts::caller_dbc_locale`, `World::player_dbc_locale`) answer
  `DEFAULT_LOCALE`. Identical on every single-locale data root — which is every data root until the
  extractor change is deployed — and differs only when `DBC.Locale` pins a non-`enUS` default on
  multi-locale data. Closing it needs `DbcLocales` resident on the map task.
- **Unconverted DBC read sites**, all `.en_gb` and all upstream-`GetSessionDbcLocale()`-indexed:
  `crates/world-core/src/world/gm_state.rs:1146-1211` (the five `.lookup` scans — upstream's
  `Level2.cpp:1475`/`Level3.cpp:2470,2533,2897` pattern, which *searches* the session locale first
  and then falls back to scanning all locales, a two-pass shape this port's single-pass `.lookup`
  does not have yet), `crates/world-core/src/world/social_state.rs:98` (the who-list area filter),
  and `crates/dbc/src/lib.rs:1161,1401,1736,1921` (area/enchant/skill-line names taken inside the
  `dbc` crate, which has no session to ask and would need the locale threaded in).
