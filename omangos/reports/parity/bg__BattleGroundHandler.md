---
unit: BattleGroundHandler.cpp opcode handlers
area: bg (BattleGrounds)
slice: HandleBattlemasterHello/Join/PlayerPositions/PVPLogData/BattlefieldList/BattlefieldPort/BattlefieldStatus/LeaveBattlefield (+ AreaSpiritHealerQuery/Queue)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F9 all resolved; book-keeping caught up 2026-08-02. F8 carries one recorded residual that needs crates/world-core/src/world.rs — the duplicate arrival-time STATUS_IN_PROGRESS, see its entry.)
generated: 2026-06-18
---

# Summary
The OMaNGOS port faithfully implements the *queue-and-port* half of the
battleground handler set — `CMSG_BATTLEMASTER_JOIN` (level + double-queue gate),
`CMSG_LEAVE_BATTLEFIELD`, and `CMSG_BATTLEFIELD_PORT` (accept/decline) — routing
them through the world-owned `BgQueue` (`crates/world-core/src/bg.rs`) and the
`battleground` request handler (`crates/world-core/src/world.rs:10377-10471`), with
the wire map-id table (AV=30, WSG=489, AB=529) matching `BattleGroundMgr.cpp`. The
JOIN/LEAVE/PORT *core* flow is behavioral parity on the happy path. However a
substantial set of inbound handlers from the slice is entirely **MISSING** — they
fall through to the `unhandled in-world opcode` warn arm
(`bin/vanilla-world-server/src/server.rs:2818`): `HandleBattlemasterHelloOpcode`,
`HandleBattlefieldListOpcode`, `HandleBattlefieldStatusOpcode`,
`HandlePVPLogDataOpcode` (the MSG_PVP_LOG_DATA scoreboard), and
`HandleBattleGroundPlayerPositionsOpcode`. In addition, the deserter eligibility
gate present in C++ on both JOIN and PORT is absent, the group-join
(`joinAsGroup`) path is not ported, and the PORT-accept path omits the
`STATUS_IN_PROGRESS` status packet and the resurrect/taxi-interrupt steps. Given
LEDGER_STATUS=ported with a "Missing — owners: nothing material" note, these
untracked gaps are findings against the completeness claim.

# Findings

## F1: MSG_PVP_LOG_DATA scoreboard handler missing [severity: major]
- C++: src/game/BattleGround/BattleGroundHandler.cpp:322-335 (`HandlePVPLogDataOpcode`)
  — on `MSG_PVP_LOG_DATA`, if the player is in a BG, builds
  `BuildPvpLogDataPacket(data, bg)` and replies with the full per-player scoreboard.
- Rust: MISSING (tag searched: `upstream:.*BattleGroundHandler`, and opcode searches
  `MSG_PVP_LOG_DATA|PvpLog|PVP_LOG` across crates/ bin/). No match arm in
  `server.rs`; the opcode falls into the catch-all that logs
  `"unhandled in-world opcode"` (server.rs:2818).
- Difference: a player who opens the BG scoreboard (default end-of-match and the
  in-match score window) receives no `MSG_PVP_LOG_DATA` reply. The scoreboard the
  client shows at match end is never populated — observable to every BG player.
- Suggested fix: add a `MSG_PVP_LOG_DATA` arm routing to the match instance task to
  build the per-player kill/honor/objective scoreboard packet.
- Resolution: FIXED (ledger evidence copied back and re-verified 2026-08-02).
  `bin/vanilla-world/src/server.rs:2214-2217` routes `MSG_PVP_LOG_DATA` to
  `MapHandle::request_pvp_log_data` (crates/world-core/src/world.rs:8364), which reaches
  `BgShared::build_pvp_log_data_body` (crates/world-core/src/world/battlegrounds.rs:2742) — the
  ended/winner header, the player count, then each player's common line plus the per-battleground
  extras `bg::BgScoreExtra` models (`BattleGroundWGScore` flag captures/returns,
  `BattleGroundABScore` bases assaulted/defended, the seven `BattleGroundAVScore` counters). The
  field order of all three extras is pinned by `bg::tests::av_score_fields_are_in_the_wire_order` and
  `…::wsg_and_ab_score_fields_are_in_the_wire_order`. Opcode `MSG_PVP_LOG_DATA = 0x2E0` re-checked by
  number against `Opcodes.h:774`.

## F2: Battlemaster hello handler missing [severity: major]
- C++: BattleGroundHandler.cpp:36-68 (`HandleBattlemasterHelloOpcode`) — on
  `CMSG_BATTLEMASTER_HELLO`, validates the target is a battlemaster, maps the
  creature entry → `BattleGroundTypeId`, checks `GetBGAccessByLevel`, and on
  success sends the battleground list (`SendBattleGroundList`).
- Rust: MISSING (searched `BATTLEMASTER_HELLO|Battlemaster.*[Hh]ello`). Falls to the
  unhandled-opcode warn.
- Difference: talking to a battlemaster NPC produces no battleground-list window.
  The intended client UX for entering a BG queue from the NPC (the
  `SMSG_BATTLEFIELD_LIST` shown on hello) is absent; the player cannot reach the
  list/queue UI through the battlemaster gossip. (Join can still be issued by the
  client's saved list, but the discovery path is broken.)
- Suggested fix: add a `CMSG_BATTLEMASTER_HELLO` arm that resolves the creature's
  BG type and level access and emits `SMSG_BATTLEFIELD_LIST`.
- Resolution: FIXED (ledger evidence copied back and re-verified 2026-08-02).
  `bin/vanilla-world/src/server.rs:2218-2221` routes `CMSG_BATTLEMASTER_HELLO` with the target guid
  to `MapHandle::battlemaster_hello` (crates/world-core/src/world.rs:8369), which resolves the
  creature entry → battleground through `sim.battlemaster_bgs` (loaded from
  `vanilla.battlemaster_entry`, the same table upstream's `GetBattleMasterBG` reads) and replies with
  `bg::battlefield_list_body`. The reply layout is now pinned by
  `bg::tests::battlefield_list_pins_its_wire_layout`.

## F3: Battlefield list handler missing [severity: major]
- C++: BattleGroundHandler.cpp:338-363 (`HandleBattlefieldListOpcode`) — on
  `CMSG_BATTLEFIELD_LIST` with a map id, validates the type and sends the
  battleground list packet built by `BuildBattleGroundListPacket`.
- Rust: MISSING (searched `BATTLEFIELD_LIST|BattlefieldList`). Falls to the
  unhandled-opcode warn.
- Difference: the client's "request battleground list" (the PvP UI list refresh)
  receives no `SMSG_BATTLEFIELD_LIST`; the list of available BG instances never
  populates from the server.
- Suggested fix: add a `CMSG_BATTLEFIELD_LIST` arm building the list packet for the
  requested map's BG type.
- Resolution: FIXED (ledger evidence copied back and re-verified 2026-08-02).
  `bin/vanilla-world/src/server.rs:2222-2225` forwards the requested map id to
  `MapHandle::battlefield_list` (crates/world-core/src/world.rs:8374), which gates on
  `BattlegroundType::from_map_id` — upstream's "invalid bg map received" check — and answers with
  `bg::battlefield_list_body`. Same builder as F2, one spelling, now pinned by
  `bg::tests::battlefield_list_pins_its_wire_layout`.

## F4: Battlefield status handler missing [severity: major]
- C++: BattleGroundHandler.cpp:527-593 (`HandleBattlefieldStatusOpcode`) — on
  `CMSG_BATTLEFIELD_STATUS`, iterates the player's BG queue slots and re-sends the
  appropriate `SMSG_BATTLEFIELD_STATUS` for each (in-progress, invited, or queued
  with current avg/elapsed time).
- Rust: MISSING (searched `BATTLEFIELD_STATUS` for an *inbound* `CMSG_` handler — only
  the *outbound* `SMSG_BATTLEFIELD_STATUS` builder exists in bg.rs:172-258). Falls
  to the unhandled-opcode warn.
- Difference: the client periodically requests a status refresh (and on UI events
  like reopening the queue window); the server never answers. A player whose queue
  window desyncs (e.g. after a relog, or an invite re-check) gets no refresh — the
  port prompt / queue-time display can go stale. The Rust port only ever *pushes*
  status on join/invite/clear; it never responds to the client's status *poll*.
- Suggested fix: add a `CMSG_BATTLEFIELD_STATUS` arm that re-emits the current
  status for each of the player's active queue/invite slots.
- Resolution: FIXED (ledger evidence copied back and re-verified 2026-08-02).
  `bin/vanilla-world/src/server.rs:2163-2166` maps `CMSG_BATTLEFIELD_STATUS` to
  `BgRequest::StatusPoll`, which the world registry answers in `poll_battleground_status`
  (crates/world-core/src/world/battlegrounds.rs:3770-3819): in-progress for a player already on a
  battleground map, then the invited/queued status for each of the three types they hold a slot in —
  upstream's per-slot loop. Two knowingly-imperfect values, recorded rather than hidden: the
  in-progress send carries `time_to_autoleave_ms`/`time_since_start_ms` of 0 where upstream sends
  `bg->GetEndTime()`/`GetStartTime()`, and the invited re-send restates the full
  `INVITE_WAIT_SECS` rather than the remainder — both because the world registry cannot see the
  running match's clock (the same seam `bg__BattleGroundQueue#F7` escalates).

## F5: Battleground player-positions handler missing [severity: minor]
- C++: BattleGroundHandler.cpp:257-319 (`HandleBattleGroundPlayerPositionsOpcode`)
  — on `MSG_BATTLEGROUND_PLAYER_POSITIONS`, for WSG builds the friendly-team
  position list + flag-carrier block; for AB/AV sends the empty default
  (`uint32(0) uint8(0)`).
- Rust: MISSING (searched `BATTLEGROUND_PLAYER_POSITIONS|PlayerPositions`). Falls
  to the unhandled-opcode warn.
- Difference: the WSG minimap flag-carrier / teammate dots are never sent; the AB/AV
  empty-default reply is also absent. Cosmetic minimap feature, hence minor, but it
  is a per-poll opcode the client expects a reply to in WSG.
- Suggested fix: add a `MSG_BATTLEGROUND_PLAYER_POSITIONS` arm; WSG builds the
  position+carrier list, AB/AV send the empty default.

- Resolution: the Warsong Gulch arm is built. `crates/world-core/src/world.rs:51995` (
  `send_bg_player_positions`) now matches `MapKind::Battleground(BgState { mode: BgMode::Wsg(..) })`
  and writes the same-team `{u64 guid, f32 x, f32 y}` list behind a back-patched `u32` count, then
  the `u8` carrier flag and — when set — one more 16-byte entry, exactly as
  `BattleGroundHandler.cpp:267-305`. AB and AV keep the empty default (`:306-315`), which is now the
  *same* builder called with an empty list and no carrier rather than a second spelling.
- Carrier semantics checked against the reference rather than guessed: an Alliance viewer is sent
  `GetFlagCarrierGuid(TEAM_INDEX_ALLIANCE)`, and `BattleGroundWS::ProcessFlagPickUpFromBase`
  (BattleGroundWS.cpp:266) keys the entry by the FLAG's owning team (`SetFlagCarrier(otherTeamIdx,
  player)`), so that is the enemy running *your* flag — which is what the minimap arrow points at.
  The port's `wsg.game.flag(Team::Alliance)`'s `FlagState::Carried(guid)` is the same value.
- Wire layout pinned by a golden byte test: `world::tests::battleground_player_positions_pins_its_wire_layout`
  over the new pure `bg_player_positions_body` (`world.rs:64398`). It asserts the empty body is
  exactly five zero bytes, that one entry is 4 + 16 + 1 = 21 bytes with a **plain** little-endian
  `u64` guid (1.12's `ObjectGuid` stream operator, NOT a packed guid) and two `f32`s, and that the
  carrier tail adds exactly 16 more.

## F6: Deserter eligibility gate not enforced on JOIN or PORT [severity: major]
- C++: BattleGroundHandler.cpp:151-157 (JOIN: `CanJoinToBattleground()` →
  `BG_GROUP_JOIN_STATUS_DESERTERS` packet + return) and 419-437 (PORT accept:
  if `!canJoinToBg`, send deserters packet and force `action = 0`, i.e. drop the
  invite instead of porting). The Deserter debuff blocks both queueing and porting.
- Rust: MISSING gate. `bg::BgRequest::Join` (world.rs:10388-10415) checks only
  level range and double-queue; `bg::BgRequest::Port` (world.rs:10425-10469) checks
  only that the player is in a pending match. No `CanJoinToBattleground`/deserter
  equivalent exists in the BG path (rg for `deserter`/`CanJoinToBattleground` in
  world-core finds only the unrelated `Battleground.CastDeserter` config flag).
- Difference: a player carrying the Deserter debuff can re-queue and port straight
  back into a battleground, and never receives the `BG_GROUP_JOIN_STATUS_DESERTERS`
  notification. Concrete: leave a BG early (which should apply Deserter), immediately
  re-queue — C++ refuses with the deserters message, the Rust port queues them
  normally.
- Suggested fix: gate both Join and Port on a deserter-aura check and emit the
  group-joined-deserters packet; on port, drop the invite as C++ does.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). I first read this as needing a
  held file and drafted an escalation — that was wrong, and the correction is worth recording: the
  world registry genuinely cannot see auras (`OnlinePlayer`, `crates/world-core/src/world.rs:14519`,
  mirrors name/faction/level/party stats and no aura state), but the gate does not live there. It is a
  **session pre-gate**: `bin/vanilla-world/src/server.rs:1369-1393` marks `CMSG_BATTLEMASTER_JOIN`
  and the `EnterBattle` action of `CMSG_BATTLEFIELD_PORT` as `deserter_gated`, `await`s
  `MapHandle::battleground_deserter` (`crates/world-core/src/world.rs:8427-8437`) — an async round
  trip to the player's own map task, which *does* hold the aura — and on a hit replies
  `SMSG_GROUP_JOINED_BATTLEGROUND` with `-2` and `continue`s, so the request never reaches the queue.
  That is upstream's shape: refuse the join outright, and on a port force `action = 0` (drop the
  invite) rather than teleport.
- Constants checked by number: `BG_GROUP_JOIN_STATUS_DESERTERS = -2`
  (`classic/src/game/BattleGround/BattleGroundDefines.h:44`) — **not** `-1`, which is
  `..._NOT_ELIGIBLE`, the neighbouring value — and `SMSG_GROUP_JOINED_BATTLEGROUND = 0x2E8`. The body
  is a bare `int32`, matching `BuildGroupJoinedBattlegroundPacket`'s deserters arm
  (`BattleGroundMgr.cpp:204-207`), which writes the status rather than the map id.
- The other half of the story is likewise ported: `BgState::leave_battleground`
  (`crates/world-core/src/world/battlegrounds.rs:1467-1484`) casts `SPELL_BATTLEGROUND_DESERTER`
  (26013 by number, `:3433`) on an early exit from an undecided match, behind
  `config.battleground.cast_deserter` and skipping GMs — so the debuff that this gate reads is the
  one the port applies.
- Residual, filed here rather than left silent: the gate covers the *acting* player only.
  `Group::CanJoinBattleGroundQueue`'s `BG_JOIN_ERR_GROUP_DESERTER` also refuses a join-as-group when
  **any party member** carries the debuff, and a member can be on a different map task than the
  leader's, which the one-shot `battleground_deserter` round trip cannot reach. Noted at the
  validator (`join_battleground_as_group`, crates/world-core/src/world/battlegrounds.rs:3784-3790)
  rather than faked.

## F7: Group-join (joinAsGroup) path not ported [severity: major]
- C++: BattleGroundHandler.cpp:166-180, 188-227 — when `joinAsGroup` is set, the
  handler validates the party via `Group::CanJoinBattleGroundQueue`
  (offline/too-many/mixed-faction/mixed-levels/already-in-queue/deserter/free-slots),
  computes premade status, and enqueues every party member together, sending each a
  status packet and the `BG_GROUP_JOIN_STATUS_SUCCESS` packet.
- Rust: MISSING. The `CMSG_BATTLEMASTER_JOIN` arm (server.rs:1609-1614) ignores the
  `joinAsGroup`/instance fields entirely and always enqueues only the single
  requesting player (`BgRequest::Join`). No `Group::CanJoinBattleGroundQueue`
  equivalent, no `SendBattleGroundJoinError` (the LANG_BG_GROUP_* chat errors,
  C++ 639-675) exists.
- Difference: a party leader pressing "Join as Group" queues only themselves; the
  rest of the party is not enqueued and the leader gets no group-join error/success
  feedback. Party BG queueing — a core BG feature — does not work.
- Suggested fix: parse `joinAsGroup` + instance id from `CMSG_BATTLEMASTER_JOIN`,
  validate the group, enqueue all members, and send the success/error packets.
- The path landed earlier — `bin/vanilla-world/src/server.rs:2147-2158` forwards `join.join_as_group`,
  and `join_battleground_as_group` (crates/world-core/src/world/battlegrounds.rs:3741) validates and
  enqueues the party. Re-auditing it against `Group::CanJoinBattleGroundQueue` (`Group.cpp:1288-1330`)
  and `WorldSession::SendBattleGroundJoinError` (`BattleGroundHandler.cpp:639-675`) turned up **three**
  divergences, all now fixed:
  * **All five refusal strings matched no `mangos_string` row.** The port had invented wordings such
    as "A member of your party is offline. Your group has not joined the queue."; the rows
    (`select entry, content_default from vanilla.mangos_string where entry in (720,727,728,729,730)`,
    ids by number from `Language.h:735-747`) read "Your group has an offline member. Please remove him
    before joining.", "Your group is too large for this battleground. Please regroup to join.", and so
    on — including row 729's own misspelling **"brakets"**, which the port now reproduces because the
    data has it. Five of five lines were wrong.
  * **Wrong packet.** They were sent as `SMSG_NOTIFICATION`; upstream's `SendBattleGroundJoinError`
    ends in `ChatHandler::BuildChatPacket(data, CHAT_MSG_BG_SYSTEM_NEUTRAL, …)` — a battleground
    system *chat* line.
  * **Wrong audience for the success packet.** The port sent `SMSG_GROUP_JOINED_BATTLEGROUND` once, to
    the leader; upstream sends it (and the queued status) **inside the per-member loop**
    (`BattleGroundHandler.cpp:194-215`), so every party member's client confirms.
  * A fourth, smaller one fixed with them: the check *order*. Upstream tests the party size first,
    against the whole roster including offline members, and only then walks members, returning on the
    first offender — so an oversized party that is also missing a member is told it is oversized, and
    a party whose second member is already queued and whose third is cross-faction is told about the
    second. The port had evaluated one predicate at a time across all members, in a different order.
- Not modelled, deliberately, and both recorded rather than faked: `BG_JOIN_ERR_GROUP_DESERTER` needs
  the aura state the world registry does not hold (see F6's escalation), and
  `BG_JOIN_ERR_ALL_QUEUES_USED` has no counterpart because this port gives a character one
  battleground queue slot, not `PLAYER_MAX_BATTLEGROUND_QUEUES = 3`. `BG_JOIN_ERR_GROUP_NOT_ENOUGH` is
  unreachable upstream too — the handler passes `MinPlayerCount = 0` (`BattleGroundHandler.cpp:172`)
  and `SendBattleGroundJoinError` returns without a message for it anyway.
- Resolution: FIXED — `join_battleground_as_group`
  (crates/world-core/src/world/battlegrounds.rs:3791-3914) now runs the size-then-per-member order,
  emits the five verbatim rows as `SMSG_MESSAGECHAT` / `BgSystemNeutral`, and sends the SUCCESS packet
  to every member alongside their queued status. Pinned by
  `world::battlegrounds::tests::the_group_join_refusals_match_their_string_rows`, which asserts each
  const against its row.

Fail-first transcript (RED, before the fix):

```
$ PGPASSWORD=… psql … -c "select entry, content_default from vanilla.mangos_string where entry in (720,727,728,729,730)"
 720 | Your group is too large for this battleground. Please regroup to join.
 727 | Your group has an offline member. Please remove him before joining.
 728 | Your group has players from the opposing faction. You can't join the battleground as a group.
 729 | Your group has players from different battleground brakets. You can't join as group.
 730 | Someone in your party is already in this battleground queue. (S)he must leave it before joining as group.
$ rg -n 'Some\("Your group|Some\("A member' crates/world-core/src/world/battlegrounds.rs
3777:        Some("A member of your party is offline. Your group has not joined the queue.")
3779:        Some("Your group is too large to join this battleground.")
3781:        Some("Your group has members of the opposing faction.")
3786:        Some("Your group has members in different battleground level ranges.")
3791:        Some("A member of your group is already queued for this battleground.")
  (five for five, none of them a row in the table; and all sent via chat::SMSG_NOTIFICATION)
```

Green (after the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
        PASS [   0.004s] world-core world::battlegrounds::tests::the_group_join_refusals_match_their_string_rows
     Summary: 11 tests run: 11 passed
```

## F8: Port-accept omits STATUS_IN_PROGRESS, resurrect, and taxi interrupt [severity: minor]
- C++: BattleGroundHandler.cpp:455-485 — on port accept the player is resurrected if
  dead (`ResurrectPlayer(1.0f)` + `SpawnCorpseBones`), `TaxiFlightInterrupt()` is
  called, and a `STATUS_IN_PROGRESS` `SMSG_BATTLEFIELD_STATUS` (carrying the bg start
  time) is sent before `SendToBattleGround`.
- Rust: `bg::BgRequest::Port` accept (world.rs:10435-10455) → `EnterBattleground`
  (world.rs:12442-12453) only stamps the instance id and far-teleports. `BgStatusKind`
  (bg.rs:206-218) has no `InProgress` variant, so no in-progress status is ever sent;
  no resurrect-if-dead and no taxi-interrupt is performed on the BG entry path.
- Difference: a player who accepts the port while dead enters the BG still a ghost
  (C++ resurrects them at full health first); a player porting mid-taxi-flight is not
  pulled off the flight path; and the client's queue slot is not transitioned to the
  in-progress state via the status packet. Lower severity because the far-teleport
  itself succeeds, but the entry state diverges (dead vs alive, on-taxi vs grounded).
- Suggested fix: on port accept, resurrect if dead, interrupt taxi, and send a
  `STATUS_IN_PROGRESS` status packet before the far-teleport.

- Resolution: PARTIAL — the two `world.rs` items land here; the third needs a held file.
  * **Taxi interrupt landed.** `crates/world-core/src/world.rs:15518-15546`, the
    `MapCommand::EnterBattleground` arm, now calls `task.land_taxi(player)` when
    `sim.transport.taxi_flights` holds an entry for the player, before the far teleport. `land_taxi`
    is the port's `Player::TaxiFlightInterrupt(cancel = true)` (Player.cpp:17387): drop the flight,
    clear the persisted chain, dismount. The `contains_key` gate is upstream's
    `GetCurrentMovementGeneratorType() == TAXI_MOTION_TYPE`. Accepting the port mid-flight no longer
    leaves the player flying inside the battleground.
  * **Resurrect-if-dead was already covered, at a different seam** (the report's premise is stale
    here): `crates/world-core/src/world.rs:62141-62145`, in the destination map's add-player path,
    already runs `battlegrounds::bg_revive_player` when the arriving player `is_dead()`, tagged to
    `HandleBattlefieldPortOpcode`'s `ResurrectPlayer(1.0f)`. Observable end state matches — you enter
    the battleground alive, not as a ghost. `SpawnCorpseBones` has no separate port analogue
    (corpses are in-memory only; see `entities__Player_save_load.md`'s acknowledged divergences).
  * **STATUS_IN_PROGRESS is also already sent** (`world.rs:62148-62161`), likewise on arrival rather
    than at accept, with `time_since_start_ms: 0` instead of `bg->GetStartTime()`. NOT closed: the
    accept-time send and the real start time need `crates/world-core/src/world/battlegrounds.rs`,
    which is outside this dispatch's allowed files. Recorded here rather than parked as a spec.
- No unit test: the arm is inside `run_map`'s command loop and needs a live `PgPool`; there is **no
  harness** for it. `cargo check --workspace` and the full `world-core` suite (1223 passed) are the
  only evidence, and they are not behavioural evidence for this arm. Stated plainly.

- Resolution (2026-08-02): the accept-time packet — the last item of F8 — is now sent.
  `handle_battleground_port` (`crates/world-core/src/world/battlegrounds.rs:4051-4148`, extracted out
  of `handle_battleground_request` so the arm stays under the 100-line lint) emits
  `SMSG_BATTLEFIELD_STATUS` with `BgStatusKind::InProgress { time_to_autoleave_ms: 0,
  time_since_start_ms }` **before** `handle.enter_battleground(..)`, which is upstream's order:
  `BuildBattleGroundStatusPacket(..., STATUS_IN_PROGRESS, 0, startTime)` then `SendToBattleGround`
  (`BattleGroundHandler.cpp:459-484`). The two time slots were re-read from the builder rather than
  assumed — `BattleGroundMgr.cpp:107-118` documents `time1` as "time to bg auto leave, 0 at bg start"
  and `time2` as "time from bg start", and the handler passes literal `0` for the first.
- `bg->GetStartTime()` resolved, not guessed: `m_startTime` is zeroed in the battleground's
  constructor (`BattleGround.cpp:199`) / `Reset` (`:1181`, `:1208`) and only ever accumulates `diff`
  in `BattleGround::Update` (`:458`), so it is *wall time since the battleground object was created*,
  i.e. since the pop. The port's counterpart is `BgMatch::formed_at` (`crates/world-core/src/bg.rs`),
  stamped when the match is formed, so the packet carries
  `Instant::now().saturating_duration_since(bg_match.formed_at).as_millis()`. It also uses
  `bg_match.client_instance_id` (the low per-(type,bracket) number) rather than the server instance
  id, matching `bgInQueue->GetClientInstanceId()`.
- **Residual, and it needs a held file.** `crates/world-core/src/world.rs:62258-62272` sends a
  *second* `STATUS_IN_PROGRESS` on arrival at the destination map, with `time_since_start_ms: 0`,
  which lands after this one and resets the client's match clock to zero. Upstream has no such send:
  `BattleGround::AddPlayer` reaches `PlayerAddedToBgCheckIfBgIsRunning`, which
  (`BattleGround.cpp:1882-1885`) **early-returns unless the status is already `STATUS_WAIT_LEAVE`** —
  it fires only when you join an already-decided match. The arrival send is therefore a second
  spelling of the same packet and should be deleted (or narrowed to the decided-match case and given
  the real elapsed time); `poll_battleground_status`
  (`crates/world-core/src/world/battlegrounds.rs:3770`) already covers the relog case that arrival
  send was standing in for. ESCALATED for `crates/world-core/src/world.rs`; not approximated here
  because deleting it from outside the file is impossible and leaving both is the status quo.
- Fail-first: none available. This arm is the world-registry dispatch, which needs a populated
  `HashMap<ObjectGuid, OnlinePlayer>` with live `SessionSender`s plus a `MapHandle` — there is **no
  harness** in `world-core` that can build one, so there is no RED transcript for it and none is
  implied. The evidence is the packet builder it feeds, which *is* pinned:
  `bg::tests::battlefield_status_queued_and_in_progress_match_the_cpp_byte_layout` asserts the
  `STATUS_IN_PROGRESS` body byte-for-byte (status id as a `u32`, then autoleave then elapsed).

## F9: AreaSpiritHealer Query/Queue not handled via the BG handler [severity: minor]
- C++: BattleGroundHandler.cpp:596-637 (`HandleAreaSpiritHealerQueryOpcode` /
  `HandleAreaSpiritHealerQueueOpcode`) — gate on being in a BG, validate the target
  is a spirit-service creature, then `SendAreaSpiritHealerQueryOpcode` /
  `OnGossipHello`.
- Rust: MISSING for the `CMSG_AREA_SPIRIT_HEALER_QUERY` / `_QUEUE` opcodes (searched
  `AREA_SPIRIT_HEALER`). The related `CMSG_SPIRIT_HEALER_ACTIVATE` IS handled
  (server.rs:2730, world.rs:28365), but the BG mass-resurrect spirit-healer
  query/queue timer opcodes are not. Falls to the unhandled-opcode warn.
- Difference: in a battleground, the spirit-healer countdown timer query and the
  enqueue for the next mass-resurrect tick get no reply; the BG graveyard
  mass-resurrect UI/timer is not driven. (Scored minor: these two are arguably
  outside the strict slice list but are part of the same handler file and the BG
  death loop.)
- Suggested fix: add the two `CMSG_AREA_SPIRIT_HEALER_*` arms gated on BG membership
  and a spirit-service target.
- Resolution: FIXED (ledger evidence copied back and re-verified 2026-08-02).
  `bin/vanilla-world/src/server.rs:2230-2237` routes both opcodes to the map task
  (crates/world-core/src/world.rs:8384-8391), which reaches
  `BgShared::spirit_healer_query` (crates/world-core/src/world/battlegrounds.rs:1361) — replying
  `SMSG_AREA_SPIRIT_HEALER_TIME` with the milliseconds left on the 30 s mass-resurrect pulse — and
  `BgShared::spirit_healer_queue` (:1384), which inserts a *dead* player into `revive_queue`. The
  pulse that drains it is `BgShared::tick_revive` (:453), on `BG_REVIVE_INTERVAL` = upstream's
  `RESURRECTION_INTERVAL` (30000 ms).

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md row 57 (BattleGrounds) is `ported` with "**Missing — owners:
  nothing material**". That is inaccurate for the inbound handler surface: the
  scoreboard (`MSG_PVP_LOG_DATA`), the battlemaster-hello list, the battlefield
  list, the status poll, player-positions, the deserter gate, and group-join are all
  absent. These are material, player-observable handler gaps. The ledger note
  describes the queue+port-in pipeline accurately but overstates completeness of the
  WorldSession handler set. Recommend amending the note to enumerate these as
  tracked gaps rather than "nothing material".
- No provenance tag points at `BattleGroundHandler` in the code (rg
  `upstream:.*BattleGroundHandler` → no hits); the JOIN/LEAVE/PORT logic is tagged
  via the prose comment at world.rs:10377 referencing
  `HandleBattlemasterJoinOpcode`/`HandleLeaveBattlefieldOpcode` but not by a
  per-symbol `upstream:` tag. Minor tagging gap, not a code defect.

# Untestable
- TEST_CMD: none provided. The missing handlers cannot be exercised by a wire/golden
  test because no inbound arm exists to route them; verification was by source
  comparison only. The JOIN/LEAVE/PORT core flow has unit tests in bg.rs
  (queue brackets / min-per-team pop / double-queue), all of which pass on the queue
  model but do not cover the deserter gate, group-join, or the status/scoreboard
  packets (which are absent).

# Coverage
- C++ handlers in slice: 9 (Hello, Join, PlayerPositions, PVPLogData, BattlefieldList,
  BattlefieldPort, BattlefieldStatus, LeaveBattlefield, + AreaSpiritHealer Query/Queue).
  Mapped/ported: 3 (Join — partial, Port — partial, Leave). Missing/divergent: 6 full
  (Hello, PlayerPositions, PVPLogData, BattlefieldList, BattlefieldStatus, AreaSpiritHealer)
  + 3 partials inside Join/Port (deserter gate, group-join, in-progress/resurrect/taxi).
- Constants verified against CPP_ROOT: BG map-id table AV=30 / WSG=489 / AB=529
  (bg.rs:46-74 vs BattleGroundMgr.cpp:160-185) — MATCH. Bracket = level/10 capped at 6
  (bg.rs:167-169 vs `GetBattleGroundBracketIdFromLevel`) — MATCH.
- Delegated (wow_srp/gtker): `SMSG_BATTLEFIELD_STATUS` built via the typed
  wow_world_messages model (bg.rs:220-258) — delegation is correct for the variants
  used (Queued/Invited/Cleared); no golden test pins the layout but the model is the
  prescribed crate. No INPROGRESS variant is used (see F8).
- Tests run: none (no TEST_CMD); bg.rs unit tests reviewed, cover queue model only.
