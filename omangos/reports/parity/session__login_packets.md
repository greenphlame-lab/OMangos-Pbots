---
area: session
slice: login packet train — SendInitialPacketsBeforeAddToMap + SendInitialPacketsAfterAddToMap + SendInitWorldStates
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: FIXED
---

# Summary
The login packet train is faithful in content for every packet the 1.12 client
actually consumes: SMSG_LOGIN_VERIFY_WORLD, SMSG_ACCOUNT_DATA_TIMES,
SMSG_LOGIN_SETTIMESPEED, SMSG_SET_REST_START, SMSG_BINDPOINTUPDATE,
SMSG_TUTORIAL_FLAGS, SMSG_INITIALIZE_FACTIONS, SMSG_INITIAL_SPELLS,
SMSG_ACTION_BUTTONS, and SMSG_INIT_WORLD_STATES. The candidate "missing" packets
from the slice brief — SMSG_TIME_SYNC_REQ and SMSG_SEND_UNLEARN_SPELLS — do not
exist in vanilla classic CMaNGOS (WotLK+ opcodes), so their absence is correct.
Two real divergences remain: (F1) the SMSG_INITIAL_SPELLS cooldown block is
hard-coded empty even though the player's persisted cooldowns are loaded and
re-armed server-side, so the client never shows login-time cooldowns; and (F2)
the port emits a redundant *empty* SMSG_INIT_WORLD_STATES in the before-add block
that the C++ never sends (C++ sends it once, populated, from UpdateZone in the
after-add path). Packet ordering within the before-add set differs from C++ but
only among independent-state packets the client processes order-insensitively.

**Update 2026-08-01:** all three findings are resolved — F1 earlier, F2 and F3 in
this dispatch. The before-add burst now matches
`SendInitialPacketsBeforeAddToMap` opcode-for-opcode and sends no world-states
packet, and the sequence is pinned by tests that read the opcode off the
serialized header rather than trusting the enum. Status → FIXED.

# Findings

## F1: SMSG_INITIAL_SPELLS cooldown block dropped at login [severity: minor]
- C++: src/game/Entities/Player.cpp:3036-3073 (`SendInitialSpells`) — after the
  spell list, writes a uint16 cooldown count then one record per active cooldown
  (`spellId, itemId, category, spellCDDuration, catCDDuration`), permanent
  cooldowns flagged via `catCDDuration |= 0x80000000`. The client uses this to
  paint the cooldown swirl on the action bar at login.
- Rust: crates/world-core/src/session.rs:137-153 — `SMSG_INITIAL_SPELLS { ...,
  cooldowns: Vec::new() }`. The cooldowns are unconditionally empty.
- Difference: the player's persisted cooldowns ARE loaded
  (entities.rs:2085 `load_cooldowns`, field `stored_cooldowns`) and re-armed
  server-side AFTER the packet is built (world.rs:40311 `std::mem::take`,
  world.rs:40315 `rearm_stored_cooldowns`), but they are never transmitted in
  SMSG_INITIAL_SPELLS (the only login carrier for them in vanilla) nor via a
  follow-up SMSG_SPELL_COOLDOWN. Concrete case: log out mid-Hearthstone
  cooldown, log back in — the server still blocks the recast (re-armed), but the
  client shows the button ready and only learns the truth on a rejected cast.
  Gameplay rule is enforced; the client UI state at login is wrong.
- Suggested fix: have `before_add_packets` accept the player's `stored_cooldowns`
  and emit them as the SMSG_INITIAL_SPELLS cooldown records (computing remaining
  ms from `expire_unix - now`, permanent bit for permanents), mirroring
  SendInitialSpells. Do NOT apply.
- Resolution: FIXED — re-verified 2026-08-03. The block is emitted:
  crates/world-core/src/session.rs:185 `cooldowns: cooldown_records(player),` inside
  `SMSG_INITIAL_SPELLS`, with the builder at :216-246 emitting
  `(spell_id, item_id, spell_category, spell-CD remaining, category-CD remaining)` from
  `player.stored_cooldowns` with elapsed entries filtered out. The `cooldowns: Vec::new()` the
  finding quoted IS GONE from session.rs — the only two left in the tree are `SMSG_PET_SPELLS`
  (pet/possess bars), not `SMSG_INITIAL_SPELLS`. The tuple layout matches upstream's
  Player.cpp:3070-3074.
  Ordering checked rather than assumed, because the source is drained at login: `before_add_packets`
  is called from bin/vanilla-world/src/server.rs:561, BEFORE `world.login(player, ...)` at :593
  where the map does `std::mem::take(&mut player.stored_cooldowns)` — so the packet is built while
  the vector is still populated.
  The expiry filter is the same PREDICATE as upstream, checked against
  `Player::SendInitialSpells` (Player.cpp:3008, cooldown loop :3041-3075): upstream skips only fully
  elapsed non-permanent entries (`if (!spellCDDuration && !catCDDuration && !cdData->IsPermanent())
  continue;`, :3057), and the port's `if remaining <= 0 { return None; }` (session.rs:222-225) is the
  same test at one-second resolution.
- Note 2026-08-03 (NEW residuals inside the same packet, NOT closed by the bullet above — the
  ledger's implied "upstream emits item_id 0" is WRONG and should not be carried forward):
  (1) upstream does NOT send 0 — Player.cpp:3071 is `data << uint16(cdData->GetItemId()); // cast
  item id` — while the port hardcodes `item_id: 0` (session.rs:227). The root cause is the
  persistence shape: `StoredCooldown { spell, category, expire_unix }`
  (crates/world-core/src/entities.rs:474) has no item column, so an item-triggered cooldown
  (trinkets, potions) loses its cast-item id across a relog. The doc comment at session.rs:210-215
  does not disclose this.
  (2) upstream computes `spellCDDuration` and `catCDDuration` INDEPENDENTLY from one record and can
  emit both non-zero; the port's single `expire_unix` fills exactly one of the two based on
  `category == 0` (session.rs:233-241), and a stored category-only row also emits `spell_id: 0`.
  (3) the permanent-cooldown branch (Player.cpp:3059-3063, `spellCDDuration = 1; catCDDuration |=
  0x80000000`) is unported; session.rs:214-215 claims the persisted set never holds permanents,
  which is consistent with `rearm_stored_cooldowns` but is an assumption rather than an enforced
  invariant.
  (4) the one-second resolution drops a sub-second remainder upstream would send (cosmetic).

## F2: redundant empty SMSG_INIT_WORLD_STATES in the before-add block [severity: minor]
- C++: src/game/Entities/Player.cpp:18248 (`SendInitialPacketsAfterAddToMap` →
  `UpdateZone` → 6917 `SendInitWorldStates`) — SMSG_INIT_WORLD_STATES is sent
  exactly ONCE, populated, in the AFTER-add path. The before-add function
  (18204-18238) sends no world-states packet at all.
- Rust: crates/world-core/src/session.rs:164 — `worldport_packets` (called by
  `before_add_packets`) appends `init_world_states_packet(map, area, &[])`, an
  EMPTY states packet, in the before-add burst. world.rs:5897-5901 then sends a
  second, populated SMSG_INIT_WORLD_STATES after the player enters.
- Difference: the client receives two SMSG_INIT_WORLD_STATES (empty, then full)
  where C++ sends one. The empty packet sets the client's state set to {} for the
  zone; the later populated packet overwrites it, so the final on-screen state is
  correct — but the extra packet is unnecessary and lands at the wrong point in
  the C++ sequence (before-add vs after-add). No observed client bug, but it
  diverges from the wire the client is tested against.
- Suggested fix: drop the `init_world_states_packet(map, area, &[])` entry from
  `worldport_packets`; rely solely on the populated send in world.rs after entry.
  (Confirm the worldport/teleport callers of `worldport_packets` also expect the
  populated post-entry send rather than this placeholder.) Do NOT apply.
- Resolution: the empty packet is gone — `before_add_sequence` now ends with the
  time-speed packet and carries a comment naming the after-add
  `UpdateZone` → `SendInitWorldStates` as the single populated send
  (crates/world-core/src/session.rs:203-207). Confirmed the worldport caller is
  covered: the populated send lives in the world registry's login handler
  (crates/world-core/src/world.rs:11815-11822), which a far teleport re-runs (the
  MOTD comment at world.rs:11824-11830 documents exactly that). The stale comment
  citing a `WorldState::FillInitialWorldStates` call inside
  `SendInitialPacketsBeforeAddToMap` is deleted — no such call exists there.
  Pinned by `session::tests::the_before_add_burst_sends_no_world_states_packet`
  (session.rs:373-397), which reads opcode `0x02C2` off the serialized header.
  - Fail-first transcript (pre-fix, same test):
    ```
    FAIL world-core session::tests::the_before_add_burst_sends_no_world_states_packet
    panicked at crates/world-core/src/session.rs:388:9:
    the before-add block must not carry an empty world-states packet
    ```
  - Post-fix: `3 tests run: 3 passed` (`-E 'test(session::tests)'`).

## F3: before-add packet order diverges from C++ (independent-state packets) [severity: minor]
- C++: src/game/Entities/Player.cpp:18206-18234 — order is SET_REST_START,
  BINDPOINTUPDATE, tutorials, INITIAL_SPELLS, ACTION_BUTTONS,
  `m_reputationMgr.SendInitialReputations()` (INITIALIZE_FACTIONS), then
  LOGIN_SETTIMESPEED last; the caller (CharacterHandler.cpp:744-765) precedes
  this with LOGIN_VERIFY_WORLD then SendAccountDataTimes.
- Rust: crates/world-core/src/session.rs:56-69 + 99-165 — order is
  LOGIN_VERIFY_WORLD, ACCOUNT_DATA_TIMES, LOGIN_SETTIMESPEED (moved to the front),
  then SET_REST_START, BINDPOINTUPDATE, TUTORIAL_FLAGS, INITIALIZE_FACTIONS
  (moved before spells), INITIAL_SPELLS, ACTION_BUTTONS, INIT_WORLD_STATES.
- Difference: LOGIN_SETTIMESPEED is emitted at the head instead of the tail of the
  before-add block, and INITIALIZE_FACTIONS is emitted before INITIAL_SPELLS/
  ACTION_BUTTONS instead of after them. All four packets set independent client
  state (clock, reputation list, spellbook, action bar) with no inter-dependency,
  so the 1.12 client processes them order-insensitively — no observable bug. Noted
  for exact-wire fidelity, not a client-state hazard.
- Suggested fix: reorder to match C++ (time-speed last, factions after action
  buttons) if byte-for-byte sequence parity is desired; otherwise document the
  intentional reordering. Do NOT apply.
- Resolution: reordered. `before_add_packets` is now
  `login_head_packets` (session.rs:58-84, LOGIN_VERIFY_WORLD then
  ACCOUNT_DATA_TIMES) followed by `worldport_packets`
  (session.rs:92-98) → `before_add_sequence` (session.rs:136-207), whose body is
  SET_REST_START, BINDPOINTUPDATE, TUTORIAL_FLAGS, INITIAL_SPELLS,
  ACTION_BUTTONS, INITIALIZE_FACTIONS (session.rs:194), LOGIN_SETTIMESPEED
  (session.rs:198-202). The DBC-backed reputation list moved into
  `initialize_factions` (session.rs:105-131) purely so the *order* is testable
  without a loaded DBC store; its contents are unchanged.
  Verified by number against classic/src/game/Server/Opcodes.h:
  0x021E, 0x0155, 0x00FD, 0x012A, 0x0129, 0x0122, 0x0042 (head 0x0236, 0x0209).
  Pinned by `session::tests::the_before_add_burst_matches_the_upstream_packet_order`
  and `…::the_login_head_precedes_the_before_add_burst`, which read each packet's
  opcode out of the serialized 1.12.1 server header rather than matching on the
  enum.
  - Fail-first transcript (pre-fix, same test):
    ```
    FAIL world-core session::tests::the_before_add_burst_matches_the_upstream_packet_order
    panicked at crates/world-core/src/session.rs:357:9:
    assertion `left == right` failed
      left: [542, 341, 253, 290, 298, 297, 706]
     right: [542, 341, 253, 298, 297, 290, 66]
    ```
    (left = the old order with INITIALIZE_FACTIONS 0x122=290 before the spellbook
    and INIT_WORLD_STATES 0x2C2=706 at the tail; right = upstream's, ending in
    LOGIN_SETTIMESPEED 0x042=66.)
  - Post-fix: `3 tests run: 3 passed`.
- Incidental fix, same edit: SMSG_LOGIN_SETTIMESPEED is now also sent on a far
  teleport. It used to sit in the login-only head, but
  `HandleMoveWorldportAckOpcode` (classic/src/game/MotionGenerators/MovementHandler.cpp:173)
  calls the same `SendInitialPacketsBeforeAddToMap`, so upstream re-sends the
  clock on every map change; the port did not.

# Acknowledged divergences
- SMSG_LOGIN_SETTIMESPEED carries a FIXED server clock (session.rs:210-212
  `server_datetime` = 9 June 2026) instead of C++ `secsToTimeBitFields(GetGameTime())`.
  The port documents (session.rs:204-209) that `timescale` (not this value) drives
  the client clock and the displayed wall-clock is cosmetic. Confirmed intentional,
  flagged as a later refinement; not a finding.
- timescale 0.016_666_668 (Rust) vs 0.01666667f (C++) — both = 1/60 to float
  precision; the wire f32 rounds identically. Parity.
- SMSG_INITIALIZE_FACTIONS standing semantics: wire carries the EARNED delta
  (`FactionState::Standing`, ReputationMgr.cpp:72 `GetBaseReputation + Standing`),
  client adds the Faction.dbc base. Rust (session.rs:127-131) matches exactly. The
  64-entry / 0x40-header layout is delegated to wow_world_messages and the call
  site feeds exactly 64 entries (dbc::initial_reputations → [(u8,u32); 64]). Parity.
- SMSG_ACTION_BUTTONS: 120-slot array (MAX_ACTION_BUTTONS=120, Player.h:183),
  packing `action | (kind<<24)` == C++ `ACTION_BUTTON_ACTION` low-24 + type byte
  (Player.h:157). Action ids are validated <2^24 upstream on insert, so the
  unmasked OR is safe under the same invariant. Parity.
- SMSG_TUTORIAL_FLAGS: 8×uint32 (WorldSession.cpp SendTutorialsData) ==
  Rust [u32; 8]. Parity.
- SMSG_INIT_WORLD_STATES populated content: vanilla SendInitWorldStates
  (Player.cpp:7816-7851) emits NO generic per-zone defaults — only OutdoorPvP
  (EPL 139 / Silithus 1377), instance data, sWorldState (AQ/Scourge), and the
  variable manager. The Rust `fill_initial_world_states` (AQ war-effort + Scourge
  Invasion bars, OutdoorPvP towers) covers exactly the sWorldState + OutdoorPvP
  arms; KNOWN confirms that arm shipped and audited. Parity for implemented
  subsystems.
- SMSG_TRIGGER_CINEMATIC first-login (world.rs:33515-33558), INITIALIZE_FACTIONS
  reputation overlay, and SMSG_ADDON_INFO (auth handshake) are all present per
  KNOWN; not re-flagged.
- After-add social (SendFriendList/SendIgnoreList) ported (world.rs:5861-5862
  `send_initial_social`). LOGINEFFECT (spell 836) cast on add: the C++
  `CastSpell(836)` at Player.cpp:18250 has no observable client packet beyond the
  generic visual; not load-bearing for login state.

# Deferred (tracked)
None in this slice. LEDGER_STATUS=partial; the enter-world surface that exists is
under audit and is faithful except F1-F3. No KNOWN "Missing — owners" item covers
the cooldown block, so F1 is an untracked content gap (see Ledger discrepancies).

# Ledger & tag discrepancies
- F1 (empty SMSG_INITIAL_SPELLS cooldown block) is NOT listed in the
  UPSTREAM_SYNC.md partial-port note for `session`/enter-world, yet the persisted
  cooldown plumbing exists (load + re-arm). This is an untracked gap between the
  re-armed server state and the wire the client sees; record it in the ledger so
  the cooldown-at-login send is owned.
- session.rs module tag (lines 2-4) cites CharacterHandler.cpp
  `HandlePlayerLoginOpcode`; the actual function in this checkout is
  `WorldSession::HandlePlayerLogin` (CharacterHandler.cpp:710). Minor symbol-name
  drift in the provenance tag (the file is right).

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat symbols in the slice).

# Coverage
- C++ symbols in slice: SendInitialPacketsBeforeAddToMap,
  SendInitialPacketsAfterAddToMap, SendInitWorldStates, SendInitialSpells,
  SendInitialActionButtons, SendTutorialsData, SendAccountDataTimes,
  ReputationMgr::SendInitialReputations, HandlePlayerLogin caller flow — all read
  and mapped to crates/world-core/src/session.rs +
  bin/vanilla-world-server/src/server.rs + crates/world-core/src/world.rs.
- Verified absent-and-correct: SMSG_TIME_SYNC_REQ, SMSG_SEND_UNLEARN_SPELLS — no
  such opcodes in vanilla classic CMaNGOS (grep over src/game returned nothing).
- Delegated (wow_world_messages): SMSG_INITIAL_SPELLS, SMSG_ACTION_BUTTONS,
  SMSG_INITIALIZE_FACTIONS, SMSG_LOGIN_SETTIMESPEED, SMSG_INIT_WORLD_STATES,
  SMSG_BINDPOINTUPDATE, SMSG_SET_REST_START, SMSG_TUTORIAL_FLAGS,
  SMSG_LOGIN_VERIFY_WORLD, SMSG_ACCOUNT_DATA_TIMES — wire layout owned by the
  crate; call-site field mapping verified faithful. Golden byte test status: NONE
  found for any login opcode (no tests in crates/world-core/tests, crates/wire/
  tests, or session.rs). Minor: these are non-movement/non-auth login packets and
  layout is crate-tested upstream, but the hand-written faction-overlay and
  action-button packing have no local unit test.
- Tests run: none (read-only audit; no TEST_CMD provided).
