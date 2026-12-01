---
area: handlers
slice: handlers__QueryHandler — NameQuery, CreatureQuery, GameObjectQuery, NpcTextQuery, PageTextQuery, QueryTime, CorpseQuery (+ ItemQuerySingle named in slice, lives in ItemHandler.cpp)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: PARTIAL
---

**2026-08-01 residual sweep.** All findings whose fix lands in `bin/vanilla-world/src/query.rs` or
`server.rs` are now closed: F1, F2, F3 were fixed by earlier passes without a Resolution being
recorded and have been re-verified against the oracle at HEAD (see each); F5, F6, F7 were already
resolved. The one open finding, F4 (corpse instance→entrance remap), is world-core work and is
noted as such on the finding.

# Summary
The query responses that exist are largely faithful in field order and wire
layout. `SMSG_NAME_QUERY_RESPONSE`, `SMSG_CREATURE_QUERY_RESPONSE`,
`SMSG_NPC_TEXT_UPDATE`, `MSG_CORPSE_QUERY`, `SMSG_QUERY_TIME_RESPONSE`, and the
hand-serialized `SMSG_GAMEOBJECT_QUERY_RESPONSE` all order their fields exactly
as the C++ does, and the hand-serialized GO/quest raw lanes correctly work
around the known typed-crate word-count shortfalls. The divergences are: (1)
`CMSG_PAGE_TEXT_QUERY` is entirely unhandled and not tracked in the ledger
(untracked gap — item-page books/scrolls show nothing); (2) the creature query
drops two fields the C++ populates from the template — `PetSpellDataId` and the
`Civilian` flag are hardcoded to 0 instead of read from `creature_template`
columns that exist; (3) the corpse query never performs the instance→ghost-
entrance-map remap, so a corpse left in an instance points the arrow at the
instance map id rather than its outdoor entrance; (4) the name query answers a
missing guid with silence (`None`) rather than the C++ "Unknown" placeholder;
(5) the item query (named in the slice, implemented in query.rs) sends stored
spell ids verbatim without the C++ Spell.dbc cooldown fallback or the
`!spell` zeroing branch. Localization fallbacks are uniformly absent (enUS-only
server). None of (1)-(3) is enumerated under a "Missing — owners" task, so they
are untracked-gap / fidelity findings.

# Findings

## F1: CMSG_PAGE_TEXT_QUERY is unhandled and untracked [severity: major]
- C++: src/game/Entities/QueryHandler.cpp:375-418 (`HandlePageTextQueryOpcode`).
  Reads `pageID`, loops the page chain, and for each page sends
  `SMSG_PAGE_TEXT_QUERY_RESPONSE { uint32 pageID, CString text, uint32 next_page }`,
  with a "Item page missing." placeholder + next=0 when the page is absent, then
  walks `Next_Page` until zero.
- Rust: MISSING. Tags searched: `CMSG_PAGE_TEXT`, `PageTextQuery`,
  `HandlePageText`, `SMSG_PAGE_TEXT`, `page_text` — no handler in crates/ or
  bin/ (the `page_text`/`n` rg hits are `typos`-filter display artifacts inside
  query.rs, not a handler). The opcode is not in `query_response`
  (server.rs:710-731) nor the sync dispatch, so it falls through to the
  unhandled-opcode warn arm.
- Difference: any item with a non-zero `pagetext` (books, scrolls, letters —
  e.g. the item query already sends `page_text` at query.rs:311) opens its
  read-window and the client fires `CMSG_PAGE_TEXT_QUERY`; the server never
  answers, so the page body never renders. Concrete input: read any quest letter
  or "Tablet of …" book item.
- Suggested fix: add a `page_text_response(pool, page_id)` that reads
  `vanilla.page_text` (Text + next_page), serialize
  `SMSG_PAGE_TEXT_QUERY_RESPONSE` (typed crate or raw lane), and loop the
  Next_Page chain as the C++ does; route it from `query_response`. Do NOT apply.
- Resolution: FIXED by an earlier pass; **verified against the oracle at HEAD 2026-08-01** rather
  than taken on trust, because this report carried no Resolution for it. `page_text_responses`
  (bin/vanilla-world/src/query.rs:998-1033) walks the `next_page` chain exactly as
  `HandlePageTextQueryOpcode`'s `while (pageID)` loop does (`QueryHandler.cpp:375-418`), emits one
  body per page as `u32 pageID`, `CString text`, `u32 next_page`, and reproduces the
  missing-page arm verbatim — the literal `"Item page missing."` placeholder with `next = 0`,
  which also ends the loop (`:389-394`). Dispatched at
  bin/vanilla-world/src/server.rs:1087-1092, one frame per body.
  `SMSG_PAGE_TEXT_QUERY_RESPONSE = 0x005B` (query.rs:986) re-checked by number against
  `Opcodes.h`. One deliberate hardening beyond the reference: `MAX_PAGES = 100` bounds a cyclic
  `next_page` chain that would spin the reference forever — a malformed-data guard, not a
  behavioural change, since no shipped chain approaches it. The localisation arm
  (`GetPageTextLocale`) stays absent on this enUS-only server, consistent with the rest of the file.

## F2: Creature query drops PetSpellDataId (hardcoded 0) [severity: major]
- C++: src/game/Entities/QueryHandler.cpp:177 — `data << uint32(ci->PetSpellDataId)`
  (wdbField12), the CreatureSpellData.dbc id used by the client to render a
  tamed/controlled pet's spell list.
- Rust: bin/vanilla-world-server/src/query.rs:71 (SELECT omits the column) and
  :92 (`spell_data_id: 0`). The `vanilla.creature_template.petspelldataid`
  column exists (migration 0001_initial_schema.sql:531) but is never read.
- Difference: for any creature with a non-zero PetSpellDataId (hunter pet
  families, controllable creatures) the client receives 0 and shows the wrong /
  empty pet-ability set. Concrete input: query a tameable beast whose template
  sets PetSpellDataId.
- Suggested fix: add `petspelldataid` to the SELECT and pass it into
  `spell_data_id`. Do NOT apply.
- Resolution: FIXED by an earlier pass; **verified at HEAD 2026-08-01**. The column is in the SELECT
  (bin/vanilla-world/src/query.rs:111) and feeds `spell_data_id: nonneg(row.petspelldataid)`
  (query.rs:134), which is the reference's `data << uint32(ci->PetSpellDataId)`
  (`QueryHandler.cpp:177`) in the same field position.

## F3: Creature query drops the Civilian flag (hardcoded 0) [severity: minor]
- C++: src/game/Entities/QueryHandler.cpp:180 — `data << uint16(ci->Civilian)`
  (the last field, a single 16-bit value; classic has no racial_leader byte).
  The typed crate models the same two trailing bytes as `u8 civilian` +
  `u8 racial_leader`, which is byte-identical only while civilian < 256, which
  it always is here.
- Rust: bin/vanilla-world-server/src/query.rs:94-95 (`civilian: 0,
  racial_leader: 0`); the SELECT (query.rs:71) omits the column, which exists at
  migration 0001_initial_schema.sql:547 (`creature_template.civilian`).
- Difference: a creature flagged Civilian (e.g. critters/quest civilians) sends
  `00 00` instead of `01 00`. The Civilian gameplay effects (no-aggro,
  reputation-loss on kill) are computed server-side from the server's own data
  and are unaffected; this is the wire field only, hence minor.
- Suggested fix: SELECT `civilian` and set
  `civilian: u8::try_from(nonneg(row.civilian)).unwrap_or(0)`. Do NOT apply.
- Resolution: FIXED by an earlier pass; **verified at HEAD 2026-08-01**. `civilian` is in the SELECT
  (bin/vanilla-world/src/query.rs:111) and emitted as
  `civilian: u8::try_from(nonneg(row.civilian)).unwrap_or(0)` with `racial_leader: 0`
  (query.rs:139-140) — the low and high bytes of the reference's single
  `data << uint16(ci->Civilian)` (`QueryHandler.cpp:180`), which is byte-identical for every
  `civilian < 256`, and the port's own comment at query.rs:137 records exactly that reasoning.

## F4: Corpse query never remaps an instance corpse to its ghost-entrance map [severity: minor]
- C++: src/game/Entities/QueryHandler.cpp:256-289 (`HandleCorpseQueryOpcode`).
  When `corpsemapid != player map`, it looks up `InstanceTemplate` and, if
  `ghost_entrance_map >= 0`, sends `mapid = ghost_entrance_map` with the
  entrance x/y and a terrain-derived z, while `corpsemapid` (the last uint32)
  stays the instance map. The wire is
  `uint8(1), int32(mapid), float x,y,z, uint32(corpsemapid)`.
- Rust: crates/world-core/src/world.rs:22186-22204 (`corpse_query`). Builds
  `MSG_CORPSE_QUERY_Server::Found` with `corpse_map` and `map` BOTH set to the
  current map task's `self.map_id` and `position` from the stored corpse — no
  instance-template lookup, no entrance remap. (Field order in the typed crate —
  status u8, map, position, corpse_map — matches the C++ exactly; the bug is the
  value of `map`, not the layout.)
- Difference: a player who dies in an instance and queries from outside gets the
  corpse arrow/"find your body" pointing at the instance map id rather than the
  outdoor entrance the C++ would supply. No instances ship yet, so the impact is
  latent; recorded for when instance maps land.
- Suggested fix: when the corpse map differs from the player's map and an
  instance template with `ghost_entrance_map >= 0` exists, set `map` to the
  entrance map + entrance coords (terrain z), keeping `corpse_map` as the corpse
  map. Do NOT apply.
- **STILL OPEN — BLOCKED on `crates/world-core/src/world.rs`, checked 2026-08-01.** The whole handler
  is `MapState::corpse_query` (world.rs), which owns the stored corpse and the map id; the dispatch
  layer sees neither, and the `instance_template` read plus terrain-z sampling are map-side work.
  Nothing in this finding lands in `bin/vanilla-world/src/`.
- Resolution: FIXED, together with `instancing__Map_instance#F5` which supplied the resolved entrance.
  **The premise was worse than filed**: `corpse_query` did not merely fail to remap — for a ghost
  OUTSIDE the dungeon it answered `NotFound` outright, because `sim.corpse.corpses` is per-map. The
  cross-map body lives on `Player.corpse: Option<(map, x, y, z)>` (`entities.rs:331`) and was already
  maintained; making that the fallback is what makes upstream's global `GetPlayer()->GetCorpse()`
  reachable at all.
  `corpse_query` (`world.rs:41177`) now does live-corpse-then-`Player.corpse`, remaps when
  `corpse_map != self.sim.map_id`, and leaves the trailing `corpse_map` unchanged, per
  `QueryHandler.cpp:256-289`.
  RED: `a ghost with a remembered corpse must be told where it lies`.

## F8: `use_spellcaster`'s doc comment inverts `data1` and `data2` [severity: minor]
Filed 2026-08-03. Not a behaviour divergence today — the cast arm is correct — but a live TRAP: a
fixer implementing the remaining SPELLCASTER arms from this comment ships an inverted gate.
- C++: `GameObject.h:257-264` — `data0 = spellId`, **`data1 = charges`**, **`data2 = partyOnly`**.
  Confirmed against live data: Lightwell 181102 is `(7001, 5, 1)`, i.e. charges 5, partyOnly 1.
- Rust: the doc comment at `crates/world-core/src/world.rs:56264-56266` says "the `partyOnly` gate
  (`data1`) and the charge -> `GO_FLAG_LOCKED` lifecycle (`data2`)" — the two are swapped.
- Difference: none yet, since neither arm is implemented. It becomes a real inverted gate the moment
  `gameobject__types#F1`'s residue is taken from this comment rather than from the oracle.
- Also worth recording for that fixer: upstream's `GO_FLAG_LOCKED` arm
  (`if (charges > 0 && !GetUseCount())`, evaluated AFTER `AddUse()`) is dead code upstream and never
  fires. Port it bug-for-bug or omit it, but do not "fix" it — the real lifecycle is the `GO_READY`
  charge-expiry despawn at `GameObject.cpp:528-533`.
- Owner slice: `crates/world-core/src/world.rs`.
- Resolution: **REFUTED — filed against a stale tree, and neither the comment nor the code needs a
  change.** The inverted doc comment does not exist at HEAD: commit `41367286` (2026-08-03 01:30)
  implemented both arms from the oracle and rewrote it to the correct
  `data0 = spellId, data1 = charges, data2 = partyOnly`. Verified at `world.rs:58608`. The code at
  `:58604` reads `(data[0], data[1], data[2])` as `(spell, charges, party_only)`, which matches.
- Proved non-vacuous rather than asserted: inverting `data1`/`data2` per the stale comment fails
  `a_partyonly_spellcaster_serves_only_its_conjurers_group_and_dies_with_its_charges` with *"the
  conjurer and their group-mate are both served"*.
- Resolution: the dead `GO_FLAG_LOCKED` arm named above is filed, not mirrored: the port despawns
  on the last charge, which is what the lock was meant to do. Upstream bug U137 in
  `docs/porting/UPSTREAM_BUGS.md` (497e445a); see `gameobject__types#F1`.

## F5: Name query answers a missing guid with silence instead of the "Unknown" placeholder [severity: minor]
- C++: src/game/Entities/QueryHandler.cpp:36-54 (`SendNameQueryResponse`) +
  :65-98 (DB callback). Even with an empty name the C++ still sends
  `SMSG_NAME_QUERY_RESPONSE`, substituting `GetMangosString(LANG_NON_EXIST_CHARACTER)`
  ("Unknown") for the name (the DB callback only returns early when the SQL row
  itself is absent).
- Rust: bin/vanilla-world-server/src/query.rs:36-51 — returns `Ok(None)` (no
  packet) when the `vanilla.character` row is missing or its race/class/gender
  is corrupt; server.rs:711-714 maps `None` to "send nothing".
- Difference: for a guid with no character row (or corrupt class data) the C++
  sends a response naming the unit "Unknown" so the client stops showing "…";
  the Rust port stays silent and the client's name placeholder never resolves.
  In practice queried guids almost always exist, so this is an edge case.
- Suggested fix: on the missing/corrupt branch, send a response with the
  placeholder name and default race/class/gender rather than `None`. Do NOT
  apply.
- CORRECTION to this finding: the placeholder is **not** "Unknown".
  `LANG_NON_EXIST_CHARACTER` is classic/src/game/Tools/Language.h:73 = **47**, and
  `mangos_string` 47 is `<non-existing character>` (verified against the live DB
  and against classic sql/base/mangos.sql:3465). Also, the *missing-row* half of
  the finding's own suggested fix contradicts its C++ reading: the DB callback
  does `if (!result) return;`, so a guid with no character row is answered with
  silence upstream too — the port was already right there and stays right.
- Resolution: `name_response` (bin/vanilla-world/src/query.rs:28-45) now delegates
  to `name_query_response` (query.rs:59-102), which always produces a reply for a
  row that exists: an empty stored name is answered with `NON_EXIST_CHARACTER`
  (query.rs:51), and a race/class/gender that does not fit the wire enum is
  answered with the placeholder identity instead of silence. Opcode checked by
  number: Opcodes.h:119 `SMSG_NAME_QUERY_RESPONSE = 0x051` == the crate's
  `OPCODE = 0x0051`.
  - Residual, recorded as F7 below: upstream's blank row carries race/gender/class
    = 0, which `Race`/`Gender`/`Class` cannot represent; the port sends
    Human/Male/Warrior. Measured 2026-08-01: 0 of 21,811 `vanilla.character` rows
    have an empty name or an out-of-range race/class/gender, so nothing reaches
    this today.
  - Fail-first transcript (pre-fix, same tests):
    ```
    FAIL vanilla-world query::tests::a_blank_character_name_answers_with_the_non_existing_placeholder
    panicked at bin/vanilla-world/src/query.rs:1146:9:
    assertion `left == right` failed
      left: ""
     right: "<non-existing character>"
    FAIL vanilla-world query::tests::a_corrupt_character_row_still_gets_an_answer
    ```
  - Post-fix: `5 tests run: 5 passed` (`-E 'test(query::tests)'`).

## F6: Item query sends stored spell fields verbatim — no Spell.dbc cooldown fallback, no `!spell` zeroing [severity: minor]
- C++: src/game/Entities/ItemHandler.cpp:354-391 (`HandleItemQuerySingleOpcode`
  spell loop). Three branches per spell: (a) spell exists + db cooldown set →
  send db values; (b) spell exists + db cooldown unset (`SpellCooldown < 0 &&
  SpellCategoryCooldown < 0`) → send `spell->RecoveryTime / Category /
  CategoryRecoveryTime` from Spell.dbc; (c) spell NOT in Spell.dbc → send
  `0,0,0,uint32(-1),0,uint32(-1)` (id, trigger, charges all blanked).
- Rust: bin/vanilla-world-server/src/query.rs:206-258 — always emits the stored
  `spellid/trigger/charges/cooldown/category/category_cooldown` with no
  Spell.dbc lookup and no `!spell` zeroing. The code comment (query.rs:204-205)
  acknowledges the Spell.dbc fallback is deferred to "the Spell.dbc store",
  describing it as tooltip-only.
- Difference: items whose template leaves cooldowns at -1 get a 0 cooldown in
  the tooltip instead of the spell's real RecoveryTime, and items referencing a
  spell absent from Spell.dbc send a live id where the C++ blanks it. Tooltip
  text only — no behavioral/cooldown enforcement difference (the server gates
  cooldowns elsewhere). Note: ITEM_QUERY_SINGLE lives in ItemHandler.cpp, just
  outside this file's slice, but is named in the dispatch and implemented in
  query.rs, so it is recorded here.
- Suggested fix: once a Spell.dbc store exists, branch on stored-cooldown sign
  and fall back to dbc RecoveryTime/Category/CategoryRecoveryTime, and zero the
  whole record when the spell is unknown. Do NOT apply.
- CORRECTION to the triage measurement. The triage recorded "4559 templates,
  40 spells with a non-zero recoverytime" and called branch (c) "DEAD DATA - 0
  item spells are missing from spell_template". Re-measured 2026-08-01 against
  the live `vanilla` schema (17,718 `item_template` rows), across all **five**
  spell slots rather than slot 1 only:
  - branch (b) (`spellid <> 0`, both stored cooldowns `< 0`): **5,574 slots on
    4,629 distinct item templates**; **46 of those items** get a non-zero
    `recoverytime`/`categoryrecoverytime` from `spell_template` (76 items if the
    `Category` field counts). Examples: 997 Fire Sword of Crippling (spell 89,
    30 s), 2686 Thunder Ale (spell 11007, category 59 / 10 s), 2000 Archeus
    (spell 18091, 8 s). The triage's 4559/40 is exactly the slot-1-only subset.
  - branch (c): 0 slots carry a **non-zero** spell id absent from
    `spell_template` — that part of the triage holds. But `LookupEntry(0)` is
    also null, so **every unused slot takes branch (c) too**: 81,155 slots carry
    spell id 0, and on **14,857 distinct item templates** at least one of those
    slots stores something other than the `0,0,0,-1,0,-1` upstream emits (the
    common shapes are `cooldown 0 / categorycooldown 0` and
    `cooldown 0 / categorycooldown -1`). It is not dead data and it is not a
    one-line guard.
- Resolution: ported all three branches. `item_spell_record`
  (bin/vanilla-world/src/query.rs:215-262) takes the stored slot plus the spell's
  own recovery fields and reproduces the reference's `db_data` test
  (`SpellCooldown >= 0 || SpellCategoryCooldown >= 0`), its `spell->RecoveryTime /
  Category / CategoryRecoveryTime` fallback, and its `0,0,0,-1,0,-1` blanking for
  an unresolved spell. The lookup is `spell_recoveries` (query.rs:180-212), one
  `id = ANY($1)` read of `vanilla.spell_template` per item query, wired in at
  query.rs:398-400. `signed` (query.rs:158-160) reinterprets the reference's
  `data << uint32(...)` as the `i32` the wire struct models.
  - Note: written as a runtime `sqlx::query_as` (the idiom already used at
    crates/world-core/src/world/item_helpers.rs:168) rather than `sqlx::query!`,
    to avoid regenerating the shared `.sqlx/` offline data while other fixers
    hold the tree.
  - Cost: one extra `WHERE id = ANY($1)` read per item query, against
    `spell_template_pkey` with at most 5 ids. `CMSG_ITEM_QUERY_SINGLE` is
    client-cached in ItemCache.wdb, so this is not a per-tick path. If it ever
    matters, the right move is to hand `item_response` the in-memory
    `world_core::spells::SpellStore` (which already holds `recovery_time`,
    `category` and `category_recovery_ms` — spells.rs:1494-1500) instead of the
    read; that needs a `bin/vanilla-world/src/server.rs` signature change, which
    this dispatch may not make.
  - Fail-first transcript (pre-fix, same test):
    ```
    FAIL vanilla-world query::tests::item_spell_slots_follow_the_reference_cooldown_branches
    panicked at bin/vanilla-world/src/query.rs:1182:9:
    assertion `left == right` failed
      left: -1
     right: 4000
    ```
    (branch (b): the stored `-1` was going out where the spell's 4000 ms
    `RecoveryTime` belongs.)
  - Golden wire test:
    `query::tests::the_item_query_spell_block_carries_the_spell_templates_cooldowns`
    (query.rs:1189-1240, DB-backed, `#[ignore]`d like its neighbours) re-frames the
    real response body for entry 997 "Fire Sword of Crippling" with the 1.12.1
    server header (`0x0058`, Opcodes.h:126) and decodes it back through
    `ServerOpcodeMessage::read_unencrypted`. Slot 1 (`-1`/`-1` stored) must carry
    spell 89's 30 s `RecoveryTime`; slot 2 (empty) must be blanked to
    `0/0/0/-1/0/-1` instead of echoing its stored zeroes. Fail-first, with
    `item_spell_record` reverted to the pass-through:
    ```
    FAIL vanilla-world query::tests::the_item_query_spell_block_carries_the_spell_templates_cooldowns
    panicked at bin/vanilla-world/src/query.rs:1216:9:
    assertion `left == right` failed: spell 89's RecoveryTime
      left: -1
     right: 30000
    ```
  - Post-fix: `9 tests run: 9 passed`
    (`-p vanilla-world --run-ignored all -E 'test(query::tests)'`).

## F7: name-query placeholder cannot carry upstream's race/gender/class = 0 [severity: minor]
- C++: src/game/Server/WorldSession.h:145-153 — `CharacterNameQueryResponse`
  defaults `race`/`gender`/`classid` to `0`, and
  src/game/Entities/QueryHandler.cpp:65-98 only fills them
  `if (!response.name.empty())`. So a row with a blank name goes out as
  `<non-existing character>` with **0, 0, 0** in the three trailing `uint32`s.
- Rust: bin/vanilla-world/src/query.rs:79-92 sends `Race::Human` /
  `Gender::Male` / `Class::Warrior` instead. `wow_world_messages`'
  `SMSG_NAME_QUERY_RESPONSE` types those fields as the `Race`/`Gender`/`Class`
  enums, none of which has a `0` discriminant (Race::Human = 0x1), so the value
  is unrepresentable through the typed message.
- Difference: 12 bytes at the tail of one packet, on a branch nothing reaches
  today — measured 2026-08-01, 0 of 21,811 `vanilla.character` rows have an empty
  name or an out-of-range race/class/gender.
- Fix requires a shared file this dispatch may not edit: a raw-body lane for
  `SMSG_NAME_QUERY_RESPONSE` in bin/vanilla-world/src/server.rs (the same
  `write_raw_reply` pattern `CMSG_ITEM_QUERY_SINGLE` already uses at
  server.rs:1233-1238), with `name_response` returning `Option<Vec<u8>>`. Opcode
  0x0051 (Opcodes.h:119). Everything else for this branch is already in place.
- Resolution: FIXED. `name_query_response` (typed) replaced by the raw-body
  `name_query_body` (bin/vanilla-world/src/query.rs:63-104) behind the new
  `SMSG_NAME_QUERY_RESPONSE_OPCODE = 0x0051`
  (bin/vanilla-world/src/query.rs:23-28); `name_response` now returns
  `Result<Option<Vec<u8>>>` (query.rs:35-56). Dispatched on the raw lane at
  bin/vanilla-world/src/server.rs:1094-1104, next to the sibling
  `CMSG_PAGE_TEXT_QUERY` / `CMSG_ITEM_NAME_QUERY` lanes; the
  `CMSG_NAME_QUERY` arm was **removed** from `query_response`
  (server.rs:1497) rather than left beside the new one, so there is one
  handler, not two. Body layout `u64 guid`, `CString name`, `CString realm`,
  `u32 race`, `u32 gender`, `u32 classid` — pinned by the golden byte test
  `the_name_query_body_matches_the_reference_layout`.
- Two things the raw lane fixed beyond the filed 12 bytes:
  - the blank-name branch now sends `0/0/0`, which is the finding;
  - the *out-of-range* branch is now faithful too. The typed code replaced the
    **name** with `<non-existing character>` for a row whose race/class/gender
    missed the enums. Upstream does no such thing: `Field::GetUInt8()` truncates
    into a `uint32` field and `SendNameQueryResponse` forwards it, name intact.
    `low_byte` (query.rs:63-66) reproduces the truncation;
    `a_corrupt_character_row_still_gets_an_answer` was rewritten to assert the
    real name plus `class = 99` on the wire.
- Constants re-checked BY NUMBER against the oracle, not trusted from the row
  above: `SMSG_NAME_QUERY_RESPONSE = 0x051` (Opcodes.h:119),
  `CMSG_NAME_QUERY = 0x050` (Opcodes.h:118).
- Reachability re-measured against the live DB (not estimated), 2026-08-01:
  `SELECT count(*) ... FROM vanilla.character` → `21811 total | 0 blank_name |
  0 bad_race | 0 bad_class | 0 bad_gender`. Still fidelity, not breakage.
- Dead-code check (rule 4): nothing else consumed `name_response` or
  `name_query_response` (`rg name_response bin crates` = the one dispatch site),
  and the `no_early_dispatch_layer_shadows_an_in_world_handler` guard still
  passes — `CMSG_NAME_QUERY` has no `handle_in_world` arm to shadow.

## F7 — RED (before the fix)

Probe added against the *unfixed* `name_query_response`, encoding the typed
message and asserting the 12-byte tail:

```
        FAIL [   0.003s] (1/1) vanilla-world query::tests::red_blank_row_tail_is_zero
    thread 'query::tests::red_blank_row_tail_is_zero' panicked at bin/vanilla-world/src/query.rs:1257:9:
    assertion `left == right` failed: race/gender/class must be 0/0/0
      left: [1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]
     right: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 110 skipped
```

`left` is `Race::Human` (1) / `Gender::Male` (0) / `Class::Warrior` (1) — the
placeholder identity the finding describes, in the exact three `uint32` slots.

## F7 — GREEN (after the fix)

The probe was replaced by the three permanent tests (it asserted the same bytes
the golden test now pins):

```
        PASS [   0.003s] (1/3) vanilla-world query::tests::a_blank_character_name_answers_with_the_non_existing_placeholder
        PASS [   0.003s] (2/3) vanilla-world query::tests::a_corrupt_character_row_still_gets_an_answer
        PASS [   0.003s] (3/3) vanilla-world query::tests::the_name_query_body_matches_the_reference_layout
     Summary [   0.003s] 3 tests run: 3 passed, 108 skipped
```

Package-wide: `61 tests run: 61 passed, 50 skipped`; `cargo clippy -p
vanilla-world --all-targets -- -D warnings` clean.

# Acknowledged divergences
- `CMSG_GAMEOBJECT_QUERY` and `CMSG_QUEST_QUERY` hand-serialized via raw lanes
  (query.rs:671-729 / :342-493, dispatched at server.rs:596-610) — verified
  byte-for-byte against the C++ (`HandleGameObjectQueryOpcode` writes entry,
  type, displayId, Name, three empty names, IconName, then 24 raw uint32 data
  words; the Rust writes exactly entry, go_type, displayid, name, 3 empty-string
  null bytes, 1 empty icon-name null byte, then 24× little-endian 4-byte words).
  This is the documented workaround for the typed crate carrying 6 of 24 data
  words. KNOWN item confirmed present.
- GameObject `IconName`: the Rust sends an empty string (query.rs:724) with the
  comment "no column in classic-db". Confirmed: `vanilla.gameobject_template`
  (migration 0001:1175-1214) has no IconName column, so the C++ would also send
  empty here — faithful to the available data, not a finding.
- NPC text broadcast-text path: the C++ `gossip->Options[i].broadcastTextId`
  branch (QueryHandler.cpp:330-335) is a CMaNGOS column absent from classic-db's
  `npc_text`; the active path for classic-db is the direct Text_0/Text_1 read,
  which the Rust port mirrors (query.rs:540-563), including the
  empty-text-falls-back-to-the-other-gender behavior. Faithful.
- NPC text default-id placeholder: unknown ids reply with 8 pages of "Greetings
  $N" / probability 0 (query.rs:527-538) — matches QueryHandler.cpp:307-322.
- Corpse / name-query offline gates: the C++ `m_offlineNameQueries` dedup and
  `m_offlineNameResponses` deferral (QueryHandler.cpp:107-113, 128-129) only
  apply pre-WORLD_SESSION_STATE_READY; the Rust query path runs only in-world,
  so the gate is N/A (idiom: deferred-while-loading state not modeled here).
- `CMSG_QUERY_TIME` → `SMSG_QUERY_TIME_RESPONSE { time }` (world.rs:9562-9565)
  matches QueryHandler.cpp:420-425 (a single uint32 unix time).

# Deferred (tracked)
- None in this slice. The quest-query "Missing" sub-items in UPSTREAM_SYNC.md
  (repeatable/timed/reputation objectives, etc.) are Quest-subsystem gaps, not
  QueryHandler wire gaps, and are out of this slice.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md does not mention `CMSG_PAGE_TEXT_QUERY` anywhere; F1 is an
  untracked gap (the ledger's "ported queries" implication is incomplete).
- The module doc-tag at query.rs:4-6 lists only `HandleNameQueryOpcode`,
  `HandleCreatureQueryOpcode`, and `HandleItemQuerySingleOpcode`, but the file
  also ports `HandleNpcTextQueryOpcode`, `HandleGameObjectQueryOpcode`, and
  `HandleQuestQueryOpcode` — the provenance header under-lists what the file
  actually covers (corpse/time live in world.rs and are tagged there). Doc-only;
  feeds a tag update, not a code fix.
- UPSTREAM_SYNC.md:165-166 GO note is accurate (6-of-24 data words, raw lane);
  no discrepancy there.

# Out of scope
- None. No Do-NOT-port symbols (Eluna/PlayerBot/SOAP/AHBot/anticheat/extractors)
  appear in QueryHandler.cpp.

# Coverage
- C++ symbols in slice: 9 handlers/senders — `SendNameQueryResponse`,
  `SendNameQueryResponseFromDB(+CallBack)`, `HandleNameQueryOpcode`,
  `HandleQueryTimeOpcode`/`SendQueryTimeResponse`, `HandleCreatureQueryOpcode`,
  `HandleGameObjectQueryOpcode`, `HandleCorpseQueryOpcode`,
  `HandleNpcTextQueryOpcode`, `HandlePageTextQueryOpcode`. Mapped via code:
  8 of 9 (name, creature, GO, npc-text, quest, item, corpse, query-time).
  Missing: `HandlePageTextQueryOpcode` (F1). ITEM_QUERY_SINGLE (named in slice,
  C++ in ItemHandler.cpp) mapped to query.rs:120-332.
- Constants/layout verified against CPP_ROOT lines: creature tail `uint16(Civilian)`
  vs typed `u8 civilian + u8 racial_leader` (QueryHandler.cpp:180 vs crate
  smsg_creature_query_response.rs:22-23,100-104); GO `data.append(raw.data, 24)`
  = 24 uint32 (QueryHandler.cpp:227); name-query field order guid/name/realm/
  race/gender/class (QueryHandler.cpp:41-52 vs crate serializer); corpse field
  order status/map/position/corpse_map (QueryHandler.cpp:283-288 vs crate
  msg_corpse_query_server.rs:153-160); quest faction fields = uint32 on the wire
  (raw-lane workaround, query.rs:404-407). No mis-tagged constant found.
- Delegated (wow_srp/gtker): name/creature/npc-text/item via typed
  wow_world_messages structs (field order spot-checked against the crate
  serializers and the C++); GO + quest deliberately bypass the typed model
  (raw lane) per KNOWN. Golden byte tests: none present for these query
  opcodes (the query.rs tests at :731-808 are DB-backed `#[ignore]` value
  checks, not wire golden tests). A golden test for the GO and quest raw lanes
  would harden the documented workarounds — noted, not raised as a finding since
  KNOWN does not require them for these non-movement/non-auth opcodes.
- Tests run: none (no TEST_CMD; query.rs unit tests require a populated Postgres
  and are `#[ignore]`). Static read-only audit only.
