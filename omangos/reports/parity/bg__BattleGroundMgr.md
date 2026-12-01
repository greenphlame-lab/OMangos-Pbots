---
unit: BattleGroundMgr.cpp — BG manager + SMSG packet builders
area: bg (BattleGrounds)
slice: BuildBattleGroundStatusPacket, BuildBattleGroundListPacket, Create/Get/Template, update loop, SendToBattleGround
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e (upstream CMaNGOS oracle; local HEAD e0811ab)
status: FIXED (F1-F6 all resolved; book-keeping caught up 2026-08-02)
generated: 2026-06-18
---

# Summary
The Rust BG manager (`crates/world-core/src/bg.rs` for the queue + status builder,
`crates/world-core/src/world.rs` for instance allocation / port-in / matcher tick) is a
faithful translation of the *logic* of `BattleGroundMgr.cpp` — the type→map table, the
template load from `battleground_template` joined to `world_safe_locs`, the level bracket
(`level/10`), the cross-map queue, the min/max-per-team pop, the invite/port flow, and the
faction-correct start teleport (`SendToBattleGround`) all match. However the slice's primary
artifact, the **`SMSG_BATTLEFIELD_STATUS` wire layout**, diverges from the 1.12.1 client in
two places because the port routes the packet through gtker's `wow_world_messages::vanilla`
typed model, whose generated layout disagrees with both CMaNGOS and VMaNGOS: (F1) `status_id`
is emitted as a **u8** where the 1.12 client reads a **u32** (3 bytes short), and (F2) the
"cleared/empty" status is built with the real BG map + a `None` body instead of the
upstream `queueSlot + uint32(0)` (map=0/EasternKingdoms) form, sending 14 bytes where the
client expects 8. No golden byte test pins either path. Two further gaps: (F3) the
battlemaster-list path (`CMSG_BATTLEMASTER_HELLO` → `SMSG_BATTLEFIELD_LIST`, the
`BuildBattleGroundListPacket` half of the slice) is entirely absent, and (F4) the invited-player
expiry / requeue that `BattleGroundQueue::Update` performs is not implemented — an invited
player who never accepts is drained from the queue and parked in `pending_bg` forever with no
server-side 120s timeout. The ledger row claims "`SMSG_BATTLEFIELD_STATUS` queued/invited" and
"Missing — owners: nothing material", which over-claims given F1–F4.

# Findings

## F1: SMSG_BATTLEFIELD_STATUS status_id is u8, not u32 [severity: major]
- C++: `BattleGroundMgr.cpp:88-124` (`BuildBattleGroundStatusPacket`) — writes
  `data << uint32(statusId);` (line 106), i.e. a **4-byte** status code, after the
  `uint8(0)` unknown (line 104) and `uint32(bgClientInstanceId)` (line 105).
  Cross-checked against the vanilla oracle VMaNGOS
  (`src/game/Server/Packets/Battleground.cpp:67-82` + `Battleground.h:110-130`):
  `buffer << statusId;` where `statusId` is declared `uint32`. Both classic cores agree:
  on 1.12.1 the field is a u32.
- Rust: `crates/world-core/src/bg.rs:223-258` (`status_message`) emits the typed
  `wow_world_messages::vanilla::SMSG_BATTLEFIELD_STATUS`. The gtker vanilla model
  serializes the `StatusId`/`SMSG_BATTLEFIELD_STATUS_StatusId` tag with `as_int()` =
  **u8** (registry copy `wow_world_messages-0.3.0/src/world/vanilla/smsg_battlefield_status.rs`:
  read path `read_u8_le` line ~60; size arms base `1` lines 7295/7302/7308; write
  `status_id.as_int().to_le_bytes()` line 5166). Sent verbatim via
  `world.rs:10364` `send_message_to`. No raw lane / hand-serializer overrides it
  (`rg BATTLEFIELD_STATUS crates/wire` is empty) and no golden test pins it.
- Difference: every queued/invited status packet is 3 bytes shorter than the client
  expects. The 1.12 client reads 4 bytes for the status code, so it consumes the first
  trailing time field (e.g. `average_wait_time_in_ms` / `time_to_remove_in_queue_in_ms`)
  as the upper 3 bytes of the status, then misaligns every subsequent field. Concrete:
  a WaitJoin invite (`status=2`, `time_to_remove=120000`) intended as
  `02 00 00 00 | C0 D4 01 00` is shipped by the port as `02 | C0 D4 01 00` — the client
  reads status=`0x01D4D402` and a garbage remove-time.
- Suggested fix: replace the typed-crate `SMSG_BATTLEFIELD_STATUS` for this opcode with a
  hand-serialized lane (queueSlot u32, mapId u32, unknown/bracket u8, clientInstanceId u32,
  statusId **u32**, then the per-status u32 times) and pin it with a golden byte test, the
  same way the repo already replaces other known-broken gtker models.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). The gtker typed message is gone
  from this path: `bg::status_body` (crates/world-core/src/bg.rs:259-300) hand-serializes exactly the
  suggested lane — `u32` queue slot, `u32` map id, `u8` unknown, `u32` client instance id, `u32`
  status id, then one `u32` time for `STATUS_WAIT_JOIN` and two for `STATUS_WAIT_QUEUE` /
  `STATUS_IN_PROGRESS` — and every caller (`handle_battleground_request`,
  `handle_battleground_port`, `poll_battleground_status`, `expire_battleground_invites`,
  `form_and_invite_battlegrounds`, `join_battleground_as_group`, the map-side entry send) goes through
  it, so there is exactly one spelling of this packet. All four bodies are now pinned by golden byte
  tests in `bg::tests` — `battlefield_status_invited_matches_the_cpp_byte_layout`,
  `…_cleared_matches_the_cpp_byte_layout` and the new
  `battlefield_status_queued_and_in_progress_match_the_cpp_byte_layout` (see
  `bg__BattleGroundQueue#F6`, which carries the RED transcript: reverting `status_body` to the `u8`
  status id fails two of them).

## F2: cleared/empty status uses the BG map instead of the upstream map=0 form [severity: major]
- C++: `BattleGroundMgr.cpp:92-98` — for `statusId == 0 || !bgExists` the packet is just
  `data << uint32(queueSlot); data << uint32(0);` — 8 bytes, map-id position written as 0
  (Eastern Kingdoms), no bracket/instance/status/time. VMaNGOS matches via the dedicated
  `BattlefieldStatusEmpty` packet (`Battleground.cpp:84-90`): `queueSlot` + `uint32(0)`.
- Rust: `crates/world-core/src/bg.rs:237` + `240-256` — `BgStatusKind::Cleared` sets
  `status_id = SMSG_BATTLEFIELD_STATUS_StatusId::None` but still selects
  `SMSG_BATTLEFIELD_STATUS_Map::{AlteracValley|WarsongGulch|ArathiBasin}` (the real BG map),
  so the model serializes queueSlot(4) + map(4 = 30/489/529) + bracket(1) +
  client_instance_id(4) + status_id(1) = 14 bytes. Used by the Leave/decline paths
  (`world.rs:10466`, `10413` is the queued path).
- Difference: a Leave/decline clear sends 14 bytes with a non-zero map where the client
  expects the 8-byte map=0 form. The client takes the non-EasternKingdoms branch and reads
  a bracket/instance/status that were meant to clear the slot — the queue slot is not
  cleared and trailing bytes are misparsed.
- Suggested fix: build the cleared packet as `SMSG_BATTLEFIELD_STATUS_Map::EasternKingdoms`
  (map=0) — or, with the F1 hand-lane, emit `queueSlot` + `uint32(0)` directly.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). `bg::status_body` takes the
  second option: `BgStatusKind::Cleared` returns early with just `u32 queue_slot` + `u32 0`, eight
  bytes, before the map id is ever written (crates/world-core/src/bg.rs:271-278) — the counterpart of
  `BuildBattleGroundStatusPacket`'s `if (statusId == 0 || !bgExists)` early return
  (`BattleGroundMgr.cpp:92-98`). Pinned by
  `bg::tests::battlefield_status_cleared_matches_the_cpp_byte_layout`, which asserts the whole body
  is those two words and nothing else.

## F3: SMSG_BATTLEFIELD_LIST / CMSG_BATTLEMASTER_HELLO not implemented [severity: minor]
- C++: `BattleGroundQueue::BuildBattleGroundListPacket` (`BattleGroundQueue.cpp:1168-1192`)
  builds `SMSG_BATTLEFIELD_LIST` (battlemaster guid, mapId, min-level-offset u8, count, the
  per-bracket client-visible instance ids), sent in response to `CMSG_BATTLEMASTER_HELLO`
  (`BattleGroundHandler.cpp`). The dispatching prompt names this builder as part of the slice.
- Rust: MISSING. `rg BATTLEFIELD_LIST|BattlefieldList|BATTLEMASTER_HELLO crates/ bin/` finds
  no sender/handler; `bin/vanilla-world-server/src/server.rs:1607-1633` handles only
  `CMSG_BATTLEMASTER_JOIN`/`CMSG_LEAVE_BATTLEFIELD`/`CMSG_BATTLEFIELD_PORT`.
- Difference: opening a battlemaster (or the minimap battlefield button) yields no
  battlefield list — the player cannot see running instances to pick one. Queueing still
  works because the client sends `CMSG_BATTLEMASTER_JOIN` from the gossip path directly.
  Player-observable only for the list UI, hence minor.
- Suggested fix: add a `CMSG_BATTLEMASTER_HELLO` handler that emits `SMSG_BATTLEFIELD_LIST`
  for the type's bracket (the per-bracket client-instance-id set, see F4).
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). Both inbound arms exist —
  `bin/vanilla-world/src/server.rs:2218-2225` routes `CMSG_BATTLEMASTER_HELLO` and
  `CMSG_BATTLEFIELD_LIST` to `MapHandle::battlemaster_hello` / `battlefield_list`
  (crates/world-core/src/world.rs:8369-8377) — and the reply is hand-serialized by
  `bg::battlefield_list_body` (crates/world-core/src/bg.rs:251-258): `u64` battlemaster guid, `u32`
  map id, `u8` min-level offset, `u32` instance count. The count is deliberately 0, which is
  `BuildBattleGroundListPacket` with an empty per-bracket set — the client then offers only "First
  Available", and the join allocates a fresh instance, which is what this port's queue does anyway.
  Now pinned by the golden test `bg::tests::battlefield_list_pins_its_wire_layout` (opcode
  `SMSG_BATTLEFIELD_LIST = 0x23D` re-checked by number against `Opcodes.h:611`).

## F4: no invited-player expiry / requeue in the matcher tick [severity: minor]
- C++: `BattleGroundQueue::Update` (`BattleGroundQueue.cpp:1061+`) times out invited
  players who do not accept within `INVITE_ACCEPT_WAIT_TIME` (2 min), removing them from the
  BG and decrementing the invited count so the slot can be re-offered; the player is not
  drained from the queue until they actually port in.
- Rust: `world.rs:10475-10504` (`form_and_invite_battlegrounds`) drains matched players out
  of the queue immediately (`BgQueue::form_matches`, `bg.rs:356-382` `drain(..take)`), sends
  the 120s `Invited` status, and parks the roster in `pending_bg`. The matcher tick
  (`world.rs:6950-6958`) only calls `form_and_invite_battlegrounds`; nothing ever expires a
  stale `pending_bg` entry. The 120s value is sent to the client (`INVITE_WAIT_SECS`) but
  never enforced server-side.
- Difference: an invited player who never clicks Enter is removed from the queue at invite
  time and never returned — the roster slot is held until they explicitly Leave/decline. In
  C++ the un-accepting player is dropped after 120s and the slot frees. Observable when a
  match partially accepts: the never-accepting members occupy `pending_bg` indefinitely.
- Suggested fix: stamp an invite deadline on each `BgMatch`, and in the bg tick drop expired
  un-accepted players (returning them to the queue per upstream) and clear their slot.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping) — same work as
  `bg__BattleGroundQueue#F2`, which carries the detail. `BgMatch::invited_at` + `reminded` stamp the
  deadline, and `expire_battleground_invites`
  (crates/world-core/src/world/battlegrounds.rs:4031-4083), driven from the world loop's battleground
  tick (crates/world-core/src/world.rs:11402), re-sends the invitation once at the reminder mark and
  clears the slot with `STATUS_NONE` at expiry. One correction to this finding's premise: the wait is
  **80 s**, not 2 min — `INVITE_ACCEPT_WAIT_TIME = 80000` (`BattleGround.h:93`) — and the port's
  `INVITE_WAIT_SECS` is 80 to match (`bg__BattleGroundQueue#F3`).

## F5: client-visible instance id conflated with the server instance id [severity: minor]
- C++: `BattleGroundQueue::CreateClientVisibleInstanceId` (`BattleGroundQueue.cpp:1200-1220`)
  hands out a low per-(type,bracket) counter starting at 1, distinct from the real map
  `instanceId`; that low id is what `SMSG_BATTLEFIELD_STATUS`/`_LIST` carry.
- Rust: `world.rs:10487` sets `bg_match.instance_id = instances.allocate()` (the global
  `InstanceManager` counter, `world.rs:6502-6508`) and passes that same value as
  `client_instance_id` into `status_message`.
- Difference: the wire `client_instance_id` is the global server instance id, not the low
  per-type/bracket cosmetic counter. Cosmetic (the field only labels the instance in the UI),
  hence minor; no functional break.
- Suggested fix: maintain a per-(type,bracket) client-instance-id set and send that, keeping
  the server instance id internal.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). `BgMatch` now carries
  `client_instance_id` next to `instance_id` (crates/world-core/src/bg.rs:534-540), and
  `form_and_invite_battlegrounds` hands out the low per-`(type, bracket)` counter from a
  `HashMap<(BattlegroundType, u8), u32>` owned by the world loop
  (crates/world-core/src/world.rs:11293 `bg_client_ids`;
  crates/world-core/src/world/battlegrounds.rs:4221-4225 increments and assigns it) — upstream's
  `CreateClientVisibleInstanceId`, starting at 1. Every wire send now passes
  `client_instance_id`, and the top-up wave copies the running match's number so a battleground keeps
  one label for its whole life; the global `InstanceManager` id stays server-internal.

## F6: deserter / no-eligibility join gate not modeled [severity: minor]
- C++: `HandleBattlemasterJoinOpcode` rejects with `BG_GROUP_JOIN_STATUS_DESERTERS` /
  `BG_GROUP_JOIN_STATUS_NOT_ELIGIBLE` (see `BuildGroupJoinedBattlegroundPacket`,
  `BattleGroundMgr.cpp:199-212`) when the player carries the Deserter aura or is otherwise
  ineligible.
- Rust: `world.rs:10388-10401` gates only on level range and already-queued; no Deserter
  check, no `SMSG_GROUP_JOINED_BATTLEGROUND` failure reply.
- Difference: a player with the Deserter debuff can re-queue immediately. Minor (the debuff
  itself, applied on early leave, is the gate upstream).
- Suggested fix: check the Deserter aura at join and send the deserter failure code.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping) — duplicate of
  `bg__BattleGroundHandler#F6`, where the detail and the constants live. Short form: the refusal is a
  **session pre-gate**, not a queue check — `bin/vanilla-world/src/server.rs:1369-1393` asks the
  player's own map task (`MapHandle::battleground_deserter`, crates/world-core/src/world.rs:8427)
  whether the Deserter aura is up before `CMSG_BATTLEMASTER_JOIN` / a `CMSG_BATTLEFIELD_PORT` accept
  reaches the world queue, and on a hit answers `SMSG_GROUP_JOINED_BATTLEGROUND` with
  `BG_GROUP_JOIN_STATUS_DESERTERS` = **-2** (`BattleGroundDefines.h:44`, checked by number against
  the neighbouring `-1` `NOT_ELIGIBLE`). `BG_GROUP_JOIN_STATUS_NOT_ELIGIBLE` itself deliberately has
  no port and this finding's mention of it is moot: `grep -rn BG_GROUP_JOIN_STATUS_NOT_ELIGIBLE src/`
  over the whole classic tree returns only its enum line and the `BuildGroupJoinedBattlegroundPacket`
  switch arm that would serialize it — **nothing ever sends it**, so it is dead upstream.

# Ledger & tag discrepancies
- `UPSTREAM_SYNC.md:57` (BattleGrounds row) claims the queue produces
  "`SMSG_BATTLEFIELD_STATUS` queued/invited" and "**Missing — owners**: nothing material".
  F1 and F2 are wire-layout defects in exactly that packet, and F3/F4 are real gaps; the row
  over-claims. Recommend noting the SMSG_BATTLEFIELD_STATUS status_id/cleared-form wire bugs,
  the absent SMSG_BATTLEFIELD_LIST, and the missing invite-timeout as tracked gaps.
- Provenance tags in `bg.rs` are accurate as references (they point at
  `BattleGroundQueue.cpp`/`BattleGroundMgr.cpp` symbols that exist and do what the comment
  says); the divergence is in the delegated typed-crate model, not a mis-tag. `bg.rs:9-10`
  correctly attributes the type→map table to `BattleGroundMgr.cpp`.
- The dispatch BASELINE `2137d99` is the upstream CMaNGOS oracle SHA (the reference checkout),
  not a OMaNGOS commit; it is not an ancestor of local HEAD `e0811ab` and is expected to be
  absent from this repo's history. Not a STOP condition — the audit is against the upstream
  reference, which is present at CPP_ROOT.

# Acknowledged divergences
- Manager singleton → owned world-task state + channels (`BgQueue` owned by the world
  registry task, requests via `WorldCommand::Battleground`): the documented idiom, behavior
  preserved.
- `GetBattleGround`/`GetBattleGroundTemplate`/`CreateNewBattleGround` (the per-type template
  copy + `CreateBgMap` instance allocation) collapse into `InstanceManager::allocate` +
  `MapCommand::EnterBattleground` per ADR 0008 (a map-task per `(map,instance)`); the
  observable behavior — one shared instance-type-3 instance, rosters far-teleported to their
  `world_safe_locs` starts — is preserved (`world.rs:3517-3520`, `12442-12453`).
- `SendToBattleGround` faction-correct start pick: C++ uses `GetBGTeam()||GetTeam()`; Rust
  derives alliance/horde from the roster membership the match already split on
  (`world.rs:10440-10441`). Equivalent.
- Bracket/level math: `GetBattleGroundBracketIdFromLevel` = `level/10` matches
  `bracket_of` (`bg.rs:166-169`), clamped to 6 (top bracket), verified against the C++
  `(playerLevel - GetMinLevel())/10` semantics for the standard 10..60 templates.
- Template load (`CreateInitialBattleGrounds`): the `world_safe_locs` join + skip-unknown-id
  filter matches `load_battleground_templates` (`bg.rs:119-161`); rows whose id is not a
  queued type are dropped exactly as the C++ `default` BG placeholder is inert.

# Untestable
- No golden byte test exists for `SMSG_BATTLEFIELD_STATUS` (or `_LIST`); the wire defects
  F1/F2 are established by reading the gtker vanilla model's serializer against the C++ and
  VMaNGOS packet builders rather than by running bytes. TEST_CMD: none provided; no BG wire
  test to run. A golden test for both packets is the recommended pin (and would have caught
  F1/F2).
