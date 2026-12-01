---
area: character
slice: CharacterHandler — char enum (BuildEnumData), create, delete, login gating, rename/customize
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: FIXED
---

# Summary
The create / enum / delete happy paths are faithful: the CMSG_CHAR_CREATE field
mapping (skin/face/hair/facialhair, outfitId-is-ignored), starting-state seeding
(level 1, spells/actions/skills/items from playercreateinfo_* + CharStartOutfit),
name uniqueness as an atomic unique-index insert, and the CharCreate*/CharDelete*
result codes all line up byte-for-byte with cmangos. The BuildEnumData per-char
field order is correct *except* for the equipment block length: cmangos emits 20
gear records (19 equipment slots + the first equipped-bag slot, `slot <
INVENTORY_SLOT_BAG_START + 1`), the gtker model and the Rust port emit 19.
Several create-time validations cmangos performs are absent or differ (min-name
length, faction/two-side rules, name-error result codes via the gtker enum offset,
reserved names, no-reply on a malformed packet), and the rename flow
(CMSG_CHAR_RENAME / AT_LOGIN_RENAME) plus the delete-side guards (guild-leader,
already-loaded) are not ported. Most are minor (real client never triggers them);
the enum gear-count is the one with player-visible, core-opcode impact and needs a
client/golden check.

# Findings

## F1: SMSG_CHAR_ENUM emits 19 equipment records, cmangos emits 20 [severity: major]
- C++: Player.cpp:1804 (`BuildEnumData`) — `for (slot = 0; slot < INVENTORY_SLOT_BAG_START + 1; ++slot)`
  with `INVENTORY_SLOT_BAG_START = 19` (Player.h:585) writes 20 `(u32 DisplayInfoID, u8 InventoryType)`
  blocks per character: the 19 equipment slots (0..=18) plus slot 19, the first equipped-bag slot.
- Rust: bin/vanilla-world-server/src/character.rs:644 (`enum_entry`) builds
  `WireCharacter { equipment: [CharacterGear; 19], .. }`; the gtker model
  `wow_world_messages::vanilla::Character.equipment` is `[CharacterGear; 19]`
  (~/.cargo/.../wow_world_messages-0.3.0/src/world/vanilla/character.rs:60), and the
  equipment query in `equipment_for_account` filters `ci.slot < 19` (character.rs:608),
  so the first-bag slot is never read or emitted.
- Difference: each character record in SMSG_CHAR_ENUM is 5 bytes shorter than what the
  1.12.1 client built by cmangos sends (one u32+u8 less). If the live client expects 20
  blocks, every character after the first in a multi-character list would parse shifted.
  The repo's e2e (e2e.rs round-trips SMSG_CHAR_ENUM through the *same* gtker codec) cannot
  detect this because writer and reader agree on 19. MEMORY notes char-select was
  client-verified, but that does not establish whether the verification exercised a list
  with worn gear *and* a trailing second character — the condition that would expose a
  desync.
- Suggested fix: confirm against the real 5875 client (a 2-character account, first char
  with equipped items) whether 19 or 20 blocks is correct. If 20, the gtker model is wrong
  for vanilla and the enum must hand-serialize 19 equipment + the first bag slot (drop the
  `ci.slot < 19` filter to include slot 19), with a golden byte test pinning it.
- Resolution: SMSG_CHAR_ENUM is now hand-serialized. `enum_entry` → `enum_entry_bytes`
  (character.rs) emits 20 gear blocks; `equipment_for_account` returns `[CharacterGear; 20]`
  reading `ci.slot < 20` (slot 19 = first bag). `handle_char_enum` (server.rs) builds the body
  (count + per-char blocks) and sends it via the new `write_raw_server` on opcode `SMSG_CHAR_ENUM_OPCODE`.
  Golden byte test `enum_entry_byte_layout_is_pinned` + `enum_entry_emits_twenty_gear_blocks`
  (character.rs). NOTE — the gtker model actually wrote 20 blocks too, but hard-coded the 20th to
  zero (its `first_bag_display_id`/`first_bag_inventory_id` consts); the divergence was the *zeroed*
  20th block, not a missing one. Total byte length is unchanged, so the layout stays read-compatible
  with the existing e2e round-trip. **Flag for client re-verification** (worn first-bag slot now
  carries real display id + inventory type).

## F2: gtker WorldResult name-error bytes are offset from the 1.12 CHAR_NAME_* codes [severity: minor]
- C++: SharedDefines.h:1788-1801 — CHAR_NAME_NO_NAME=0x43, TOO_SHORT=0x44, TOO_LONG=0x45,
  INVALID_CHARACTER=0x46, MIXED_LANGUAGES=0x47, RESERVED=0x49; CHAR_NAME_SUCCESS=0x50.
- Rust: server.rs:2335-2356 (`normalize_name`) returns `WorldResult::CharNameNoName` /
  `CharNameTooLong` / `CharNameOnlyLetters`. The gtker `WorldResult::as_int`
  (~/.cargo/.../smsg_char_rename.rs:362-373) serializes `CharNameNoName => 69 (0x45)`,
  `CharNameTooShort => 70 (0x46)`, `CharNameTooLong => 71 (0x47)`, `CharNameOnlyLetters => 72 (0x48)`,
  `CharNameMixedLanguages => 73 (0x49)`, `CharNameSuccess => 80 (0x50)`.
- Difference: the *create/delete/success* codes match cmangos exactly (CharCreateSuccess=0x2E,
  CharCreateNameInUse=0x31, CharCreateAccountLimit=0x35, CharDeleteSuccess=0x39, CharNameSuccess=0x50
  — all verified equal). But the name-*error* variants are shifted +2: Rust's `CharNameNoName`
  goes on the wire as 0x45, which the 1.12 client reads as CHAR_NAME_TOO_LONG; `CharNameTooLong`
  goes as 0x47 (= MIXED_LANGUAGES). So a rejected name shows the wrong client-side error string.
  Low impact: the client does primary name validation, so the server backstop rarely fires.
- Suggested fix: this is a delegated-crate (gtker) wire-value bug for the CHAR_NAME_* range;
  either send the correct raw byte for the name-error path or pin/flag it. No code change to
  the create logic itself is needed.
- Resolution: added a `NameError` enum (server.rs) carrying the exact `SharedDefines.h` bytes
  (NoName=0x43, TooShort=0x44, TooLong=0x45, InvalidCharacter=0x46); `normalize_name` now returns it.
  SMSG_CHAR_CREATE / SMSG_CHAR_RENAME are hand-serialized so the name-error path emits the raw byte
  (create/delete/success codes still come from the correct `WorldResult::as_int`). Pinned by
  `name_error_bytes_match_the_1_12_codes` (server.rs:tests).

## F3: Minimum name length not enforced [severity: minor]
- C++: ObjectMgr.cpp:8153-8155 (`CheckPlayerName`) rejects `wname.size() < CONFIG_UINT32_MIN_PLAYER_NAME`
  with CHAR_NAME_TOO_SHORT; default min is 2 (World.cpp:541).
- Rust: server.rs:2335-2343 (`normalize_name`) only rejects the empty string; a single-letter
  name passes.
- Difference: a 1-character name ("X") is accepted by Rust, rejected as CHAR_NAME_TOO_SHORT by
  cmangos. Reachable only by a client that bypasses its own min-length UI gate.
- Suggested fix: reject `letters.len() < 2` with the too-short result.
- Resolution: `normalize_name` (server.rs) now rejects `letters.len() < MIN_PLAYER_NAME` (=2) with
  `NameError::TooShort` (wire 0x44). Test `rejects_a_too_short_name` (server.rs:tests).

## F4: No faction / two-side-account create rules (CHAR_CREATE_PVP_TEAMS_VIOLATION) [severity: minor]
- C++: CharacterHandler.cpp:455-495 — on a PvP realm without ALLOW_TWO_SIDE_ACCOUNTS, the first
  character fixes the account's team and a cross-faction create is rejected with
  CHAR_CREATE_PVP_TEAMS_VIOLATION (Player::TeamForRace).
- Rust: `create_character` (server.rs:2280-2327) has no team/faction check; any account may mix
  Alliance and Horde freely.
- Difference: on what cmangos would treat as a PvP realm with two-side disabled, Rust permits a
  mixed-faction account. Observable only under that config; the port has no realm-type/two-side
  config, so the default cmangos behavior (PvE realm or two-side allowed) is matched and this is
  config-gated, not a default-path divergence.
- Suggested fix: track per-account team when a realm-type/two-side config is introduced; not
  required while the server has no PvP-realm concept.
- Resolution: CONFIG-GATED, no change. cmangos gates this on `IsPvPRealm() && !ALLOW_TWO_SIDE_ACCOUNTS`;
  this server has no realm-type / two-side config surface, and the cmangos default
  (`AllowTwoSideAccounts = true` on a PvE realm) is "mixed-faction allowed" — which is exactly the
  current behavior. Adding the rule now would require a dead config knob (YAGNI). Documented; revisit
  when a realm-config layer lands.

## F5: CHAR_CREATE_DISABLED (creation-disabled-by-faction) not implemented [severity: minor]
- C++: CharacterHandler.cpp:352-372 — CONFIG_UINT32_CHARACTERS_CREATING_DISABLED can block
  Alliance/Horde creation, replying CHAR_CREATE_DISABLED.
- Rust: not present.
- Difference: no way to disable creation per faction. Config feature with no current Rust config
  surface; default cmangos (mask 0) is "all enabled", which Rust matches.
- Suggested fix: add when a server-config layer exists; not a default-path divergence.
- Resolution: CONFIG-GATED, no change. `CONFIG_UINT32_CHARACTERS_CREATING_DISABLED` defaults to mask 0
  ("all factions enabled"); with no config surface, this server's behavior already matches the default.
  No dead config knob added (YAGNI). Documented; revisit when a server-config layer lands.

## F6: Delete-path guards missing — guild-leader and already-loaded character [severity: minor]
- C++: CharacterHandler.cpp:542-555 — refuses to delete a currently-loaded character (silent
  return) and refuses a guild leader with CHAR_DELETE_FAILED_GUILD_LEADER.
- Rust: `handle_char_delete` (server.rs:2360-2380) → `character::delete` (character.rs:563-574)
  deletes by `(guid, account_id)` unconditionally; ownership is enforced (good), but there is no
  guild-leader or in-world check.
- Difference: a guild leader can be deleted (cmangos blocks it); deleting a logged-in character is
  not specifically guarded. Guilds are a later milestone, so the guild-leader case is currently
  unreachable (no guild membership persisted); the in-world case is mitigated because delete only
  happens at character-select, when the character is not in world for this session.
- Suggested fix: add the guild-leader guard when guilds land; consider an "is this guid currently
  in world" check if multi-session races become possible.
- Resolution: guild-leader guard added. `character::is_guild_leader` (character.rs) queries
  `vanilla.guild WHERE leader_guid = <raw player ObjectGuid>` (the column stores the raw guid as
  bigint, matching `save_guild`); `handle_char_delete` (server.rs) refuses a leader with
  `CHAR_DELETE_FAILED_GUILD_LEADER` (= wire 0x3A = `CharDeleteFailed`, identical in 1.12 —
  SharedDefines.h marks the three 0x3A delete-fail codes equal). The already-loaded guard is
  documented as structurally mitigated: delete only arrives at character-select, when this session's
  character is not in world. NEW SQL — see "SQL delta" below; the offline `.sqlx` cache must be
  regenerated by the dispatcher.

## F7: Malformed CMSG_CHAR_CREATE yields no reply instead of CHAR_CREATE_FAILED/ERROR [severity: minor]
- C++: CharacterHandler.cpp:375-392 — unknown race/class → CHAR_CREATE_FAILED;
  bad appearance → CHAR_CREATE_FAILED; Player::Create failure → CHAR_CREATE_ERROR.
- Rust: a CMSG_CHAR_CREATE carrying an invalid race/class/gender byte fails to decode in the
  typed message (gtker `Race`/`Class`/`Gender` enums), hitting the skip arm at server.rs:302-305
  which logs and continues *without sending any SMSG_CHAR_CREATE*. `ValidateAppearance`
  (Player.cpp:720) has no Rust counterpart, so out-of-range appearance bytes are persisted as-is.
- Difference: a hacked client gets silence where cmangos answers with a result code; appearance
  fields are not range-validated. The real 1.12 client never sends invalid race/class/gender or
  out-of-range appearance, so this is cheat-tool-only.
- Suggested fix: on an undecodable CMSG_CHAR_CREATE, reply CHAR_CREATE_FAILED rather than dropping
  it silently; optionally port ValidateAppearance.
- Resolution: the character-select read loop (server.rs) now detects a CMSG_CHAR_CREATE parse
  failure via `is_char_create_parse_error` (the gtker `ParseError` names the failing opcode in its
  Display; no structured accessor exists) and replies `CHAR_CREATE_FAILED` via
  `reply_char_create_failed` instead of silently skipping. ValidateAppearance (range-checking
  appearance bytes) is NOT ported — the real client never sends out-of-range appearance and there is
  no per-race/class appearance-bounds DBC wired in this server; left as an acknowledged cheat-tool-only
  gap (the bytes are persisted as received, as before).

## F8: CMSG_CHAR_RENAME / AT_LOGIN_RENAME flow not ported [severity: minor]
- C++: CharacterHandler.cpp:1189-1272 (`HandleCharRenameOpcode`, `HandleChangePlayerNameOpcodeCallBack`)
  — validates the new name, requires AT_LOGIN_RENAME set and name-free, renames, clears the flag,
  replies SMSG_CHAR_RENAME.
- Rust: no handler; CMSG_CHAR_RENAME falls through to the `other => warn` arm (server.rs:330). The
  enum already maps AT_LOGIN_RENAME → CharacterFlags::RENAME (character.rs:711) but nothing ever
  sets the flag and no rename handler exists.
- Difference: the rename-at-login feature is absent. The SLICE includes "rename/customize if
  present"; the ledger's KNOWN note only claims enum/create/delete, so this is a scope/ledger
  gap rather than a regression — see Ledger discrepancies.
- Suggested fix: port HandleCharRenameOpcode when a `.character rename` / forced-rename feature is
  wanted; otherwise record it as deferred in the ledger.
- Resolution: ported faithfully. `handle_char_rename` (server.rs) validates the new name
  (min-length + letters via `normalize_name`), then `character::rename` (character.rs) does the
  cmangos guard in one statement — `WHERE guid=? AND account_id=? AND (at_login_flags & RENAME)=RENAME
  AND NOT EXISTS(lower(name)=lower(?))` then `UPDATE name=?, at_login_flags = at_login_flags & ~RENAME`.
  On success it replies `SMSG_CHAR_RENAME` = RESPONSE_SUCCESS(0x00) + guid + new name; no eligible row
  → `CHAR_CREATE_ERROR`; name-taken race → `CHAR_CREATE_NAME_IN_USE`; bad name → the raw `CHAR_NAME_*`
  byte. Dormant until something sets `AT_LOGIN_RENAME` (no forced-rename feature yet), as noted in the
  handler doc. NEW SQL — see "SQL delta" below.

# Acknowledged divergences
- outfitId from the client is ignored on create; cmangos explicitly ignores it too
  (Player.cpp:753 `/*outfitId*/`, comment "FIXME: outfitId not used") and looks up
  CharStartOutfit by race/class/gender — character.rs `dbc.starting_outfit(race, class, gender)`
  matches. Not a finding.
- Starting money: cmangos sets PLAYER_FIELD_COINAGE = CONFIG_UINT32_START_PLAYER_MONEY, default 0
  (World.cpp:559); the Rust character.money column defaults to 0 (migration 0004). Equal.
- Manager-singleton → owned-service and ByteBuffer → gtker idioms are behavior-preserving here.
- Account-ownership on delete (`WHERE guid=$1 AND account_id=$2`) faithfully reproduces cmangos's
  `accountId != GetAccountId()` guard (CharacterHandler.cpp:567-569).
- Starting-skill range handling (Language 300/300, Level 1/5, Mono 1/1-or-maxed, Rank/None skipped)
  in `grant_starting_skills` matches the GetSkillRangeType switch cmangos uses for default skills.

# Deferred (tracked)
None — the KNOWN note carries no "Missing — owners" list for this subsystem (status is `ported`,
not `partial`), so in-scope gaps are findings, not deferrals.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:34 marks "Character selection (enum/create/delete)" as `ported`. The completeness
  claim is mostly accurate for those three paths, but: (a) the BuildEnumData equipment block is
  5 bytes short per char (F1); (b) rename (CharacterHandler.cpp:1189-1272) is unported and not
  mentioned (F8); (c) several create-time validations (min-name, faction, disabled-by-faction,
  appearance) and delete guards (guild-leader, loaded) are unported (F3-F7). Recommend either
  narrowing the ledger note to "enum/create/delete happy path" or downgrading to `partial` with a
  Missing-owners list covering rename + the validation gaps.
- character.rs:3-9 module tag attributes BuildEnumData/Create to Player.cpp + CharacterHandler.cpp
  correctly. character.rs:351 tags the skill-range logic to Player.cpp GetSkillRangeType — accurate.
- No constant/flag/opcode value mismatches found in the *tagged Rust constants*: AT_LOGIN_FIRST=0x20
  (Player.h), AT_LOGIN_RENAME=0x01, PLAYER_FLAGS_GHOST=0x10, HIDE_HELM=0x400, HIDE_CLOAK=0x800 all
  match the upstream headers. The wire-byte mismatch in F2 lives in the gtker crate's WorldResult
  enum, not in a repo-local tagged constant.

# Out of scope
- Eluna OnCreate/OnDelete hooks (CharacterHandler.cpp:528-531, 575-578) — Do-NOT-port.
- PlayerBot login branch (CharacterHandler.cpp:611-639, 688-696) — Do-NOT-port.
- Anticheat SendCharEnum wrapper (CharacterHandler.cpp:316) — the Rust path writes SMSG_CHAR_ENUM
  directly; the anticheat indirection is Do-NOT-port.
- PlayerDumpWriter char-dump on delete (CharacterHandler.cpp:580-584) — operator tooling.

# Coverage
- C++ symbols in slice: HandleCharEnumOpcode/HandleCharEnum, Player::BuildEnumData,
  HandleCharCreateOpcode (+ Player::Create / CheckPlayerName / normalizePlayerName / isValidString /
  ValidateAppearance), HandleCharDeleteOpcode, HandlePlayerLoginOpcode (gating prologue),
  HandleCharRenameOpcode (+ callback) = ~9 symbols. Mapped via tags: enum/create/delete/seeding
  (7). Missing: ValidateAppearance, HandleCharRenameOpcode (F8), the min-name/faction/disabled
  validation branches (F3-F5, F7).
- Delegated (gtker): CMSG_CHAR_CREATE field order verified equal; SMSG_CHAR_ENUM Character.equipment
  length is the F1 conflict (gtker 19 vs cmangos 20) — NO golden byte test exists for the enum
  layout, only an e2e round-trip through the same codec (cannot detect F1). WorldResult create/delete
  codes verified byte-equal to SharedDefines.h; name-error codes diverge (F2). Golden test status:
  none for CHAR_ENUM/CHAR_CREATE/CHAR_DELETE wire layouts.
- Tests run: `cargo nextest run -p vanilla-world-server character` — 3 passed, 27 skipped
  (the create/list/delete DB round-trip is `#[ignore]`, needs Postgres + MANGOS_DATA_DIR).

# SQL delta (regenerate the offline `.sqlx` cache — do NOT hand-edit)
Three queries changed/added in bin/vanilla-world-server/src/character.rs; the dispatcher must run
`cargo sqlx prepare` (with the dev Postgres up) to refresh the committed cache. All three were
verified to compile against the live `vanilla` schema in online mode (`SQLX_OFFLINE=false`).

1. `equipment_for_account` (CHANGED) — filter widened from `ci.slot < 19` to `ci.slot < 20`:
   ```sql
   SELECT ci.owner_guid, ci.slot, it.displayid, it.inventorytype
   FROM vanilla.character_inventory ci
   JOIN vanilla.item_instance ii ON ii.item_guid = ci.item_guid
   JOIN vanilla.item_template it ON it.entry = ii.entry
   JOIN vanilla.character c ON c.guid = ci.owner_guid
   WHERE c.account_id = $1 AND ci.bag = 255 AND ci.slot < 20
   ```
2. `is_guild_leader` (NEW):
   ```sql
   SELECT EXISTS(SELECT 1 FROM vanilla.guild WHERE leader_guid = $1) AS "exists!"
   ```
   ($1 = i64, the raw player ObjectGuid bit pattern.)
3. `rename` (NEW):
   ```sql
   UPDATE vanilla.character
   SET name = $1, at_login_flags = at_login_flags & ~$2
   WHERE guid = $3 AND account_id = $4 AND (at_login_flags & $2) = $2
     AND NOT EXISTS (SELECT 1 FROM vanilla.character WHERE lower(name) = lower($1))
   ```
   ($1 = new name, $2 = AT_LOGIN_RENAME flag i32, $3 = guid i32, $4 = account_id i32.)

# Verdict
FIXED — 8/8 findings resolved (F1, F2, F3, F6, F7, F8 implemented; F4, F5 documented as
config-gated with the default behavior verified to match the oracle, no dead config added). All
`-p vanilla-world-server` tests pass (10 run, incl. 4 character + name-code/golden-byte tests);
`cargo clippy --all-targets -- -D warnings` clean. F1 should be CLIENT RE-VERIFIED (the first-bag
gear block now carries real data instead of zeros). ValidateAppearance left as an acknowledged
cheat-tool-only gap (no appearance-bounds source wired). NEW SQL requires the dispatcher to
regenerate the `.sqlx` cache (see "SQL delta").
