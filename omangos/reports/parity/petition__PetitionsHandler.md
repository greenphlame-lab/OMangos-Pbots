---
area: petition
slice: whole-file — buy/sign/decline/query/show-sigs/rename/offer/turn-in → guild
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-15
---

# Summary
The petition subsystem is faithfully ported in structure: the 9-signature gate,
the buy/sign/offer/decline/rename/turn-in lifecycle, the charter-item destroy on
success, the DB-backed persistence (vanilla.petition / petition_sign), and the
SMSG_PETITION_QUERY_RESPONSE / SMSG_PETITION_SHOW_SIGNATURES wire bodies all match
the C++ field-for-field. However there is one **critical wire bug**: the two
SMSG_TURN_IN_PETITION_RESULTS error codes are sent with the wrong numeric values
(the C++ PetitionTurns enum is 0/2/4, the Rust port sends 0/1/2), so the client
shows the wrong failure dialog on turn-in. A second, delegated-crate wire gap
(SMSG_PETITION_SHOWLIST missing the trailing required-signs u32) and several
ported-but-degraded sign rejections round out the findings.

# Findings

## F1: SMSG_TURN_IN_PETITION_RESULTS sends wrong result codes [severity: critical]
- C++: src/game/Entities/PetitionsHandler.cpp:543-565 (`HandleTurnInPetitionOpcode`)
  and src/game/Guilds/Guild.h:119-124 (`enum PetitionTurns`). The upstream codes are
  `PETITION_TURN_OK = 0`, `PETITION_TURN_ALREADY_IN_GUILD = 2`,
  `PETITION_TURN_NEED_MORE_SIGNATURES = 4`.
- Rust: crates/world-core/src/world.rs:29154-29218 (`petition_turn_in`). Sends
  `PetitionResult::AlreadySigned` (= 1) for the already-in-a-guild branch and
  `PetitionResult::AlreadyInGuild` (= 2) for the need-more-signatures branch. The
  result field serializes through `PetitionResult::as_int()`
  (wow_world_base petition_result.rs: Ok=0, AlreadySigned=1, AlreadyInGuild=2,
  CantSignOwn=3, NeedMore=4).
- Difference: turn-in errors go out on the wire as 0/1/2 instead of the client's
  expected 0/2/4. Concrete: turn in a charter with 8 signatures → server sends
  result 2 (client interprets PETITION_TURN_ALREADY_IN_GUILD) instead of 4
  (PETITION_TURN_NEED_MORE_SIGNATURES); the player sees "already in a guild"
  instead of "needs more signatures". Likewise an already-guilded owner gets
  result 1, which is not a defined PetitionTurns value at all. The in-source
  comment at world.rs:29155-29156 documents this remapping as intentional, but it
  contradicts the upstream enum — the client decodes by numeric value, not by the
  Rust variant name.
- Suggested fix: send the NeedMore variant (= 4) for the signature-shortfall branch
  and AlreadyInGuild (= 2) for the already-in-guild branch, so the wire bytes are
  0/2/4. Add a golden byte test pinning the three turn-in codes.
- Resolution: turn-in now sends `AlreadyInGuild` (= 2) and `NeedMore` (= 4)
  (world.rs:29143-29162, `petition_turn_in`); the misleading comment was rewritten to
  document the real `PetitionTurns` values. The guild-membership check was also moved
  before the ownership check to match the C++ order (a guilded non-owner now gets the
  ALREADY_IN_GUILD toast). Added `turn_in_result_codes_match_the_petition_turns_enum`
  (petition.rs) pinning 0/2/4.

## F2: SMSG_PETITION_SHOWLIST omits the trailing required-signs u32 [severity: major]
- C++: src/game/Entities/PetitionsHandler.cpp:658-666 (`SendPetitionShowList`). Each
  petition entry is **six** u32: index, charter_entry(5863), display_id(16161),
  cost(1000), unknown(1), and `uint32(9)` required signs. Body =
  8(npc guid)+1(count)+24 = 33 bytes.
- Rust: crates/world-core/src/petition.rs:36-47 (`showlist`) → gtker
  `PetitionShowlist` (wow_world_messages petition_showlist.rs) serializes only
  **five** u32 (index/charter_entry/display_id/cost/unknown1); per-entry size is 20
  bytes, body = 8+1+20 = 29 bytes. The trailing `required_signs = 9` field is not
  modeled by the crate, so it is never written.
- Difference: the SMSG_PETITION_SHOWLIST body is 4 bytes short of what the 1.12
  client/C++ produces. Delegated wire layout: this is a gap in the gtker model, not
  hand-written code, but the field is part of the packet the C++ emits.
- Suggested fix: hand-serialize the showlist (raw lane) with the trailing
  `uint32(9)`, or carry a local patched message; add a golden test against the C++
  33-byte body.
- Resolution: replaced the typed `petition::showlist` with `petition::showlist_body`
  (petition.rs:36-58), which hand-serializes the 33-byte body incl. the trailing
  `uint32(9)`, and added the `SMSG_PETITION_SHOWLIST = 0x01BC` opcode const. The
  handler now sends it on the raw lane (world.rs `petition_showlist`,
  `self.send_raw`). Added `the_showlist_body_pins_the_thirty_three_byte_layout`
  (petition.rs) asserting the exact 33 bytes.

## F3: petition-sign rejections diverge from C++ packet/path [severity: minor]
- C++: src/game/Entities/PetitionsHandler.cpp:349-369 (`HandlePetitionSignOpcode`).
  For "sign your own petition" C++ simply `return`s with **no** packet. For
  already-in-guild it sends `SendGuildCommandResult(GUILD_INVITE_S, name,
  ERR_ALREADY_IN_GUILD_S)` — a guild-command-result packet, not a sign-results
  packet. It also rejects `GetGuildIdInvited()` with `ERR_ALREADY_INVITED_TO_GUILD_S`,
  and rejects opposite-faction signers via `ERR_GUILD_NOT_ALLIED`.
- Rust: crates/world-core/src/world.rs:29055-29104 (`petition_sign`). Sends an
  `SMSG_PETITION_SIGN_RESULTS` with `CantSignOwn` (own) and `AlreadyInGuild`
  (in-guild). No pending-invite check (no `guild_id_invited` is tracked anywhere in
  world.rs). No opposite-faction (two-side-interaction) check.
- Difference: (a) signing your own charter elicits a sign-results packet the client
  did not expect (cosmetic); (b) the already-in-guild rejection uses the wrong
  packet family (sign-results vs guild-command-result), so the client shows the
  wrong/no message; (c) a player with a pending guild invite can sign (C++ blocks);
  (d) cross-faction signing is allowed when CONFIG_BOOL_ALLOW_TWO_SIDE_INTERACTION_
  GUILD is off (C++ default blocks it). The SLICE explicitly asks to verify the
  opposite-faction sign rejection — it is absent.
- Suggested fix: mirror the C++ branches: bare return on own-petition; route
  already-in-guild through the guild-command-result path; add the pending-invite and
  faction checks (the faction check needs the owner's team, available via the
  petition owner guid).
- Resolution: (world.rs `petition_sign`) own-petition is now a bare return (no
  packet); the cross-faction gate sends `SMSG_GUILD_COMMAND_RESULT`
  (GUILD_CREATE_S + GuildNotAllied); already-in-guild and already-invited send
  GUILD_INVITE_S + AlreadyInGuildS / AlreadyInvitedToGuildS (the guild-command-result
  lane, not sign-results), in the C++ order own→faction→guild→invited. The
  team/guild/invite status of the (possibly cross-map) owner and of the signer is
  resolved from the world registry via a new request/reply
  `WorldCommand::PlayerPetitionInfo` (`WorldHandle::petition_player_info`), answered
  from the online directory (`alliance`) + the guild registry
  (`guild_id_of`/`invite_of`).
- Resolution: (offline-owner arm, `crates/world-core/src/world/petition_ops.rs:246-303`) the
  earlier "Partial" note below was **wrong about the blocker** and is retracted. There is no
  separate characters DB: `vanilla.character` lives in the same pool the handler was already
  querying three lines earlier (`petition::load(&world.sim.pool, petition)`), and is read that way
  at `crates/world-core/src/entities/misc_db.rs:212`. The owner's team now comes from
  `petition_owner_team` (`petition_ops.rs:259-278`): the world registry when the owner is online
  (upstream's "prevent DB access for online player" fast path, `ObjectMgr.cpp:2412-2414`), else
  `guild_state::stored_race` — one `SELECT race FROM vanilla.character WHERE guid = $1` — mapped
  through `is_alliance_race`. The decision itself is the pure fn `cross_faction_sign_refused`
  (`petition_ops.rs:246-257`), written as `owner_team != Some(signer_alliance)` so that a `None`
  **refuses**: `GetPlayerTeamByGUID` returns `TEAM_NONE` for a missing character row
  (`ObjectMgr.cpp:2426`) and `TEAM_NONE` equals neither `ALLIANCE` nor `HORDE`, so upstream's `!=`
  rejects too. The old code's `if let Some(..) &&` fell *open* on `None`.
  - RED (before, the predicate still short-circuiting on an unresolved owner):
    ```
    FAIL [   0.002s] (1/4) world-core world::petition_ops::tests::an_unresolvable_owner_team_is_refused
      thread ... panicked at crates/world-core/src/world/petition_ops.rs:537:9:
      an owner whose team cannot be resolved must not fall through the gate
    Summary [   0.005s] 4 tests run: 3 passed, 1 failed, 1215 skipped
    ```
  - GREEN (after):
    ```
    PASS (1/4) world-core world::petition_ops::tests::a_same_team_signer_is_admitted
    PASS (2/4) world-core world::petition_ops::tests::an_enemy_signer_is_refused
    PASS (3/4) world-core world::petition_ops::tests::an_unresolvable_owner_team_is_refused
    PASS (4/4) world-core world::petition_ops::tests::two_side_interaction_admits_everyone
    Summary [   0.004s] 4 tests run: 4 passed, 1215 skipped
    ```
  - Architecture note for anyone copying the shape: `petition_owner_team` takes `&mut MapState`,
    not `&MapState`. `MapState` is deliberately `Send + !Sync` (it owns a `RefCell` sight cache and
    the nav tile receiver on its single map thread, ADR 0001), and `&T: Send` needs `T: Sync` while
    `&mut T: Send` only needs `T: Send` — a shared borrow held across the `.await` makes
    `run_map`'s future non-`Send` and breaks `tokio::spawn` at `world.rs:14870`.
  - Reachability, measured: `vanilla.petition` holds 711 rows and **0** of their owners lack a
    `vanilla.character` row, so the new lookup always resolves and the `TEAM_NONE` refusal arm
    never fires on live data.

## F4: opposite-faction / already-in-guild checks missing on OFFER [severity: minor]
- C++: src/game/Entities/PetitionsHandler.cpp:468-484 (`HandleOfferPetitionOpcode`).
  Before sending signatures to the target, C++ rejects opposite-faction targets
  (ERR_GUILD_NOT_ALLIED), already-guilded targets (ERR_ALREADY_IN_GUILD_S), and
  already-invited targets (ERR_ALREADY_INVITED_TO_GUILD_S).
- Rust: crates/world-core/src/world.rs:29034-29051 (`petition_offer`). Sends the
  signatures packet unconditionally to the target with none of these gates.
- Difference: a charter can be offered to an enemy-faction or already-guilded player;
  the player just receives the signature list. Observable only as a missing
  guild-command-result error.
- Suggested fix: port the three pre-checks against the target before sending.
- Resolution: (world.rs `petition_offer`) the target's team/guild/invite status is
  resolved via `petition_player_info` (offline target → bare return, matching the C++
  `FindPlayer` null check). Opposite-faction → GUILD_CREATE_S + GuildNotAllied;
  already-guilded → GUILD_INVITE_S + AlreadyInGuildS; already-invited → GUILD_INVITE_S
  + AlreadyInvitedToGuildS, the result string being the offerer's own name (as in C++),
  all before the signatures packet is sent. Both offerer and target are reliably online
  here, so this branch matches C++ fully.

## F5: PETITION_SHOW_SIGNATURES skips the already-in-guild guard [severity: minor]
- C++: src/game/Entities/PetitionsHandler.cpp:190-191
  (`HandlePetitionShowSignOpcode`) returns early if `_player->GetGuildId()`.
- Rust: crates/world-core/src/world.rs:28992-28997 (`petition_show_signatures`) has
  no such guard.
- Difference: a guilded player viewing a charter's signatures still gets the packet.
  Cosmetic; the client gates the UI itself.
- Suggested fix: add the guild-membership early return for exact parity (low value).
- Resolution: added the `_player->GetGuildId()` early return to
  `petition_show_signatures` (world.rs) — a guilded player now gets no signatures
  packet.

# Acknowledged divergences
- Manager singletons → owned services: `sGuildMgr` becomes the world-owned
  `GuildRegistry`; turn-in delegates name-taken validation to
  `GuildRegistry::create` (guilds.rs:319-320 → `GuildNameExistsS`), which faithfully
  reproduces the C++ turn-in `GetGuildByName` check (PetitionsHandler.cpp:567-571).
- CharacterDatabase PQuery → sqlx queries against vanilla.petition / petition_sign
  (petition.rs:104-230). Behavior-preserving; persistence in scope and faithful
  (insert/load/rename/signatures/account_has_signed/add_signature/delete).
- The buy handler's stale-petition cleanup (PetitionsHandler.cpp:149-173, deleting
  any prior petition owned by the same player) is simplified: Rust inserts the new
  petition only. In practice the owner can hold at most one charter at a time and the
  insert is keyed by the unique charter item guid, so the observable outcome matches;
  noted, not a finding.
- The 9-signature gate, charter cost (1000c), charter entry (5863), display id
  (16161), and SMSG_PETITION_QUERY_RESPONSE static body (min/max=9, flags=1) all
  match the C++ constants byte-for-byte. Sign-results codes (OK=0, ALREADY_SIGNED=1,
  CANT_SIGN_OWN=3, ALREADY_IN_GUILD=2) match the C++ PetitionSigns enum.
- Charter-item destroy on success (world.rs:29203-29208 DestroyItem) matches
  PetitionsHandler.cpp:583.

# Deferred (tracked)
None — LEDGER_STATUS is `ported`; KNOWN lists no "Missing — owners" gaps for
petitions, so F1–F5 are findings (the ported-completeness claim is under audit).

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md KNOWN: "Guild charters / petitions: ported (migration 0027;
  buy/sign/offer/decline/rename/turn-in → guild)." The turn-in result-code bug (F1)
  and the showlist field gap (F2) mean the wire surface is not byte-faithful; the
  ledger should not claim unqualified "ported" while the turn-in codes are wrong.
- The in-source comment at world.rs:29155-29156 asserts the turn-in code remapping
  (Ok=0 / AlreadySigned=1 = already-in-guild / AlreadyInGuild=2 = need-more) as the
  intended mapping. This documents the wrong values (C++ PetitionTurns is 0/2/4) and
  should be corrected alongside the fix.
- No provenance-tag/value mismatch found for the petition constants themselves
  (GUILD_CHARTER=5863, COST=1000, DISPLAY_ID=16161, MIN_SIGNATURES=9 all verified
  against PetitionsHandler.cpp:40-42 and the query/showlist bodies).

# Out of scope
- Anticheat `ValidateGuildName` / spam-name rejection (PetitionsHandler.cpp:101-106):
  Anticheat is on the MAPPING "Do NOT port" list; absence is not a finding.
- `IsReservedName` / `IsValidCharterName` (PetitionsHandler.cpp:108, 302) name
  validation at buy/rename: not ported; reserved-name policy is an ObjectMgr concern
  outside this slice. Noted, not scored.

# Coverage
- C++ symbols in slice: 11 (HandlePetitionBuy, HandlePetitionShowSign,
  HandlePetitionQuery, SendPetitionQueryOpcode, HandlePetitionRename,
  HandlePetitionSign, HandlePetitionDecline, HandleOfferPetition,
  HandleTurnInPetition, HandlePetitionShowList, SendPetitionShowList).
  Mapped via tags/locator: all 11 (petition.rs module doc + world.rs handlers).
  Missing: none structurally; behavioral gaps in F1-F5.
- Delegated (gtker wow_world_messages): SMSG_PETITION_QUERY_RESPONSE (field order
  verified, matches), SMSG_PETITION_SHOW_SIGNATURES (field order verified, matches),
  SMSG_PETITION_SHOWLIST (verified — missing trailing required-signs u32, F2),
  SMSG_PETITION_SIGN_RESULTS / SMSG_TURN_IN_PETITION_RESULTS (PetitionResult enum
  values verified against Guild.h — sign codes match, turn-in codes misused, F1).
  Golden byte tests: NONE for any petition opcode (the 3 unit tests assert struct
  field values, not serialized bytes). Missing golden tests for migrated opcodes are
  themselves a gap; combined with F1/F2 the wire bugs are unguarded.
- Tests run: `cargo nextest run -p world-core petition` → 3 passed, 0 failed. None
  cover turn-in codes, sign-result polarity, or the showlist body length.
