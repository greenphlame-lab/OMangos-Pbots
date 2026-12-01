---
area: handlers / GroupHandler
slice: all GroupHandler.cpp opcode handlers (invite/accept/decline/uninvite/_guid/set-leader/disband/loot-method/raid-convert/change-sub-group/swap-sub-group/req-party-member-stats/assistant-leader/minimap-ping/random-roll/raid-target-update/raid-ready-check) + request-side parse, permission/state gates, unhandled opcodes
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1-F8 resolved and re-verified 2026-08-03; F9 and F10 filed open — the ready-check answer is fanned to the whole group rather than the leader, and raid-convert has no in-battleground gate)
checked: 2026-08-03
---

# Summary
Most GroupHandler opcodes are wired and route through the world registry
(invite, accept, decline, disband/leave, set-leader, uninvite + _guid,
loot-method, raid-convert, change-sub-group, request-party-member-stats,
raid-ready-check, raid-target-update). The group *logic* is intentionally
swept under groups__Group, so this report audits only the handler surface:
parse, permission/state gates, and which opcodes are wired at all. Four
client opcodes that GroupHandler.cpp handles are NOT dispatched and fall
through to the warn-and-drop default: **MSG_RANDOM_ROLL** (the /roll command,
F1, major), **CMSG_GROUP_ASSISTANT_LEADER** (set/clear assistant, F2, major —
and because nothing else can set the `assistant` bit, the entire
assistant-aware permission surface and the raid leader-handoff's
assistant-preference are dead state), **MSG_MINIMAP_PING** (group minimap
pings, F3, minor), and **CMSG_GROUP_SWAP_SUB_GROUP** (F4, minor). On the
gates that *are* wired, two permission checks present in C++ are missing:
raid-target marker set has no leader/assistant gate (F5, major — any party
member can place/clear world markers), and ready-check *start* has no
leader/assistant gate (F6, minor). Raid-convert drops the
`GetMembersCount() >= GetMembersMinCount()` (>=2) floor (F7, minor), and the
invite path omits the recipient-ignore, already-pending-invite,
cross-instance, GM cross-faction bypass, and existing-group leader/assistant
permission gates (F8, major in aggregate — but note party invite UX feedback
via SMSG_PARTY_COMMAND_RESULT is a documented later slice). None of F1–F8 is
listed under a "Missing — owners" task and the ledger calls parties
"complete", so each unwired opcode and dropped gate is an untracked-gap
finding against that completeness claim.

# Findings

## F1: CMSG/MSG_RANDOM_ROLL (/roll) is unhandled — warn-and-drop [severity: major]
- C++: src/game/Groups/GroupHandler.cpp:426-451 (`HandleRandomRollOpcode`) —
  reads `minimum`, `maximum` (u32 each); rejects `minimum > maximum ||
  maximum > 10000`; rolls `urand(minimum, maximum)`; broadcasts
  `MSG_RANDOM_ROLL {min, max, roll, playerGuid}` to the whole group
  (`BroadcastPacket(data, false)`), or back to self when ungrouped.
- Rust: no dispatch arm for `MSG_RANDOM_ROLL` in
  bin/vanilla-world-server/src/server.rs (searched all of server.rs +
  groups.rs + world.rs for `RANDOM_ROLL`/`RandomRoll` — no hits). The opcode
  IS modeled by the typed crate (wow_world_messages vanilla opcodes.rs:525,
  `0x01FB => MSG_RANDOM_ROLL(MSG_RANDOM_ROLL_Client)`), so it decodes into a
  `ClientOpcodeMessage` variant with no handler and falls into the
  `tracing::warn!(opcode, "unhandled in-world opcode")` default at
  server.rs:2271.
- Difference: a player typing `/roll` (or `/random 1 100`) gets nothing —
  no roll result is broadcast to the group or echoed back. Concrete input:
  client sends `MSG_RANDOM_ROLL { minimum=1, maximum=100 }`; retail
  broadcasts a roll, the port logs "unhandled in-world opcode" and drops it.
- Suggested fix: add a dispatch arm that validates `minimum <= maximum &&
  maximum <= 10000`, rolls with the shared RNG, and broadcasts
  `MSG_RANDOM_ROLL` to the group (or self when ungrouped). Do NOT apply.
- Resolution: the opcode really was unrouted; it is dispatched at HEAD — `ClientOpcodeMessage::MSG_RANDOM_ROLL` in `bin/vanilla-world/src/server.rs` (tagged `// upstream: WorldSession::HandleRandomRollOpcode`) forwards `GroupRequest::RandomRoll { minimum, maximum }` to `fan_random_roll` in `crates/world-core/src/world/group_state.rs`, which reproduces `HandleRandomRollOpcode` (`GroupHandler.cpp:426-450`) arm for arm: the `minimum > maximum || maximum > 10000` reject (cap checked BY NUMBER against `GroupHandler.cpp:433`), `rand::rng().random_range(minimum..=maximum)` for `urand`, and an `MSG_RANDOM_ROLL_Server { minimum, maximum, actual_roll, guid }` fanned to every member via `registry.group_of(player)` or back to the sender alone when ungrouped — upstream's `BroadcastPacket(data, false)` / `SendPacket(data)` split, including the sender being a recipient. Opcode verified BY NUMBER: `MSG_RANDOM_ROLL = 0x1FB` (`Opcodes.h:545`) decodes to that variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:525`. The row cites no test and none exists.

## F2: CMSG_GROUP_ASSISTANT_LEADER is unhandled — assistant role is unreachable dead state [severity: major]
- C++: src/game/Groups/GroupHandler.cpp:536-554
  (`HandleGroupAssistantLeaderOpcode`) — reads `guid` + `flag` (u8); requires
  `group->IsLeader(self)`; calls `group->SetAssistant(guid, flag != 0)`. This
  is the ONLY opcode that sets a member's assistant bit, and assistant status
  feeds every "leader OR assistant" gate (invite, kick via
  `CanUninviteFromGroup`, change-subgroup, raid-target, ready-check) plus the
  raid leader-handoff preference.
- Rust: no dispatch arm for `CMSG_GROUP_ASSISTANT_LEADER` (typed crate models
  it at opcodes.rs:581, `0x028F`). No `SetAssistant`/`set_assistant` path
  anywhere (searched groups.rs/world.rs/server.rs for `assistant`/
  `ASSISTANT_LEADER`). The opcode falls to the warn-and-drop default
  (server.rs:2271). The `Member::assistant` field exists
  (crates/world-core/src/groups.rs:213-214) and the leader-handoff
  (groups.rs:325-336) and SMSG_GROUP_LIST flags byte (groups.rs:400-403,
  `0x80`) read it — but it is hard-wired `false` at every construction
  (groups.rs:250, :295) and never mutated, so the assistant feature is dead
  code.
- Difference: a raid leader cannot promote any member to assistant; the
  client's "promote assistant" never takes effect. Downstream, the
  raid-handoff's "prefer an online assistant" branch can never fire, and the
  raid leader is the only entity that can invite/kick/mark/start-ready-check
  (consistent internally, but divergent from C++ where assistants share those
  rights). Concrete input: client sends `CMSG_GROUP_ASSISTANT_LEADER {guid,
  flag=1}`; retail flips the assistant bit and SMSG_GROUP_LIST shows the
  0x80 flag; the port drops it.
- Suggested fix: dispatch to a `SetAssistant` request gated on
  `group.leader == requester`, set `Member::assistant`, mark the group dirty,
  and refresh SMSG_GROUP_LIST. Then the existing leader-handoff and flags-byte
  code becomes live. Do NOT apply.
- Resolution: the opcode really was unrouted and `Member::assistant` really was dead state; both are live at HEAD. `ClientOpcodeMessage::CMSG_GROUP_ASSISTANT_LEADER` in `bin/vanilla-world/src/server.rs` (tagged `// upstream: WorldSession::HandleGroupAssistantLeaderOpcode`) forwards `GroupRequest::SetAssistant { target, assistant }` to `GroupRegistry::set_assistant` in `crates/world-core/src/groups.rs`, which reproduces `HandleGroupAssistantLeaderOpcode` (`GroupHandler.cpp:536-553`): leader-only (`group.leader != requester` → `None`, upstream's `IsLeader` gate — note it is `IsLeader`, NOT leader-or-assistant), target must be a member, then `member.assistant = assistant` and `dirty.insert(id)`. The bit is now read by `GroupRegistry::is_leader_or_assistant` (`groups.rs`), which is what F5/F6/F8 and the sub-group moves gate on, so the assistant surface is no longer dead. Opcode verified BY NUMBER: `CMSG_GROUP_ASSISTANT_LEADER = 0x28F` (`Opcodes.h:693`); the body is hand-parsed in `crates/wire/src/lib.rs` (`const GROUP_ASSISTANT_LEADER: u32 = 0x028F`, `read_bool_flag_message`) because the typed crate decodes the trailing flag with a panicking `read_bool_u8` — the port uses upstream's `(flag != 0)` test, pinned by `group_assistant_leader_accepts_any_nonzero_flag_byte` in `crates/wire/src/lib.rs`. The row cites no other test.

## F3: MSG_MINIMAP_PING is unhandled — group minimap pings are dropped [severity: minor]
- C++: src/game/Groups/GroupHandler.cpp:404-424 (`HandleMinimapPingOpcode`) —
  reads `x`, `y` (float each); requires `GetPlayer()->GetGroup()`; broadcasts
  `MSG_MINIMAP_PING {playerGuid, x, y}` to the group with the sender excluded
  (`BroadcastPacket(data, true, -1, self->GetObjectGuid())`).
- Rust: no dispatch arm for `MSG_MINIMAP_PING` (typed crate models it at
  opcodes.rs:518, `0x01D5`). Falls to the warn-and-drop default
  (server.rs:2271).
- Difference: a player Ctrl-clicking the minimap to ping for the group
  produces nothing on groupmates' minimaps. Concrete input: client sends
  `MSG_MINIMAP_PING { position_x, position_y }`; retail relays the ping to
  the rest of the group; the port drops it.
- Suggested fix: dispatch to a fan-out that, if the sender is grouped,
  broadcasts `MSG_MINIMAP_PING {sender_guid, x, y}` to the other online
  members. Do NOT apply.
- Resolution: the opcode really was unrouted; it is dispatched at HEAD — `ClientOpcodeMessage::MSG_MINIMAP_PING` in `bin/vanilla-world/src/server.rs` (tagged `// upstream: WorldSession::HandleMinimapPingOpcode`) forwards `GroupRequest::MinimapPing { x, y }` to `fan_minimap_ping` in `crates/world-core/src/world/group_state.rs`, which matches `HandleMinimapPingOpcode` (`GroupHandler.cpp:404-423`): return unless `registry.group_of(player)`, then `MSG_MINIMAP_PING_Server { guid, position_x, position_y }` to every member with `if member.guid == player { continue; }` — upstream's `BroadcastPacket(data, true, -1, GetPlayer()->GetObjectGuid())` sender-exclusion. Opcode verified BY NUMBER: `MSG_MINIMAP_PING = 0x1D5` (`Opcodes.h:507`) decodes to that variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:518`. The row cites no test and none exists.

## F4: CMSG_GROUP_SWAP_SUB_GROUP is unhandled — raid sub-group swap is dropped [severity: minor]
- C++: src/game/Groups/GroupHandler.cpp:910-953
  (`HandleGroupSwapSubGroupOpcode`) — reads two player names; requires a raid
  group and `IsLeader || IsAssistant`; resolves both names to member slots;
  if their subgroups differ, swaps them via two `ChangeMembersGroup` calls.
- Rust: no dispatch arm for `CMSG_GROUP_SWAP_SUB_GROUP` (typed crate models it
  at opcodes.rs:576, `0x0280`). Falls to the warn-and-drop default
  (server.rs:2271). Only the single-move `CMSG_GROUP_CHANGE_SUB_GROUP`
  (server.rs:1655) is wired.
- Difference: in the raid UI, dragging two members to swap their subgroups
  does nothing. (Most clients can express a swap as a single change; this is
  the explicit two-name swap form.) Concrete input: client sends
  `CMSG_GROUP_SWAP_SUB_GROUP {name1, name2}`; retail swaps; the port drops it.
- Suggested fix: dispatch to a swap that gates on raid + leader/assistant,
  resolves both names against the roster, and swaps subgroups when they
  differ. Do NOT apply.
- Resolution: the opcode really was unrouted; it is dispatched at HEAD — `ClientOpcodeMessage::CMSG_GROUP_SWAP_SUB_GROUP` in `bin/vanilla-world/src/server.rs` (tagged `// upstream: WorldSession::HandleGroupSwapSubGroupOpcode`) forwards `GroupRequest::SwapSubgroup { name1, name2 }` to `GroupRegistry::swap_member_subgroups` in `crates/world-core/src/groups.rs`, which reproduces `HandleGroupSwapSubGroupOpcode` (`GroupHandler.cpp:910-953`) gate for gate: `is_leader_or_assistant(requester)` (upstream's `IsLeader || IsAssistant`), `group.kind != GroupKind::Raid` reject (`!group->IsRaidGroup()`), both names must resolve to member slots (`getMemberSlotInfo`), `sub1 == sub2` reject, then the two-way subgroup swap standing in for the paired `ChangeMembersGroup` calls. Opcode verified BY NUMBER: `CMSG_GROUP_SWAP_SUB_GROUP = 0x280` (`Opcodes.h:678`) decodes to that variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:576`. The row cites no test and none exists.

## F5: Raid-target marker SET has no leader/assistant permission gate [severity: major]
- C++: src/game/Groups/GroupHandler.cpp:466-479
  (`HandleRaidTargetUpdateOpcode`, the `x != 0xFF` set branch) — requires
  `group->IsLeader(self) || group->IsAssistant(self)` before reading the
  target guid and calling `group->SetTargetIcon(x, guid)`. The `0xFF` query
  branch is open to any member.
- Rust: bin/vanilla-world-server/src/server.rs:1674-1693 maps every
  `MSG_RAID_TARGET_UPDATE` variant to `GroupRequest::RaidTarget`, dispatched
  to `fan_raid_target` (crates/world-core/src/world.rs:7278-7327) →
  `registry.set_marker` (crates/world-core/src/groups.rs:547-572). Neither
  `fan_raid_target` (the set path, world.rs:7300) nor `set_marker` checks
  `group.leader == player` or any assistant bit — the only gate is
  membership (`self.member_of.get(&player)`, groups.rs:553).
- Difference: any non-leader party/raid member can place or clear world
  raid-target markers (skull/cross/etc.) on units, which retail forbids
  outside leader/assistant. Concrete input: a plain member sends
  `MSG_RAID_TARGET_UPDATE { index=0 (skull), target=<mob guid> }`; the port
  marks the mob and fans the update to the whole group; retail silently
  ignores it.
- Suggested fix: in the set branch of `fan_raid_target` (index != 0xFF),
  reject unless the requester is the group leader (or, once F2 lands, an
  assistant). Leave the 0xFF query branch open. Do NOT apply.
- Resolution: the set branch really was ungated. `fan_raid_target` in `crates/world-core/src/world/group_state.rs` now returns early on `if !registry.is_leader_or_assistant(player)` placed AFTER the `index == 0xFF` query branch returns, so the query stays open to every member and only the set/clear is gated — exactly the shape of `HandleRaidTargetUpdateOpcode` (`GroupHandler.cpp:466-478`), whose `IsLeader || IsAssistant` reject sits inside the `else` of `if (x == 0xFF)`. The sentinel is checked BY NUMBER: upstream `x == 0xFF` vs the `Target::RequestIcons => (0xFF, …)` mapping in the `MSG_RAID_TARGET_UPDATE` arm of `bin/vanilla-world/src/server.rs`. `is_leader_or_assistant` (`crates/world-core/src/groups.rs`) is `group.leader == player || members.any(|m| m.guid == player && m.assistant)` — and the assistant bit it reads is now settable, see F2. Opcode verified BY NUMBER: `MSG_RAID_TARGET_UPDATE = 0x321` (`Opcodes.h:839`). The row cites no test and none exists.

## F6: Ready-check START has no leader/assistant permission gate [severity: minor]
- C++: src/game/Groups/GroupHandler.cpp:556-573 (`HandleRaidReadyCheckOpcode`,
  the `recv_data.empty()` request branch) — requires `IsLeader || IsAssistant`
  before broadcasting `MSG_RAID_READY_CHECK` to the group. The non-empty
  answer branch (lines 574-591) is open to any member.
- Rust: bin/vanilla-world-server/src/server.rs:1665-1672 maps
  `MSG_RAID_READY_CHECK` to `GroupRequest::ReadyCheck { answer:
  check.answer.map(|a| a.state) }`, dispatched to `fan_ready_check`
  (crates/world-core/src/world.rs:7255-7274). `fan_ready_check` gates only on
  group membership (world.rs:7261); the `answer.is_none()` *start* case is not
  restricted to the leader/assistant.
- Difference: any member can trigger a raid-wide ready-check prompt, not just
  the leader/assistant. Concrete input: a plain member sends an empty
  `MSG_RAID_READY_CHECK`; the port prompts the whole group; retail ignores it.
- Suggested fix: when `answer` is `None`, require the requester to be the
  group leader (or assistant once F2 lands) before fanning the prompt. The
  answer path stays open. Do NOT apply.
- Resolution: the start branch really was ungated. `fan_ready_check` in `crates/world-core/src/world/group_state.rs` now returns early on `if answer.is_none() && !registry.is_leader_or_assistant(player)`, which is precisely `HandleRaidReadyCheckOpcode`'s split (`GroupHandler.cpp:556-591`) — the `recv_data.empty()` request branch carries the `IsLeader || IsAssistant` reject, the non-empty answer branch carries none. The `answer` `Option` is the port's model of `recv_data.empty()`: the `MSG_RAID_READY_CHECK` arm in `bin/vanilla-world/src/server.rs` builds it as `check.answer.as_ref().map(|a| a.state)`. Opcode verified BY NUMBER: `MSG_RAID_READY_CHECK = 0x322` (`Opcodes.h:840`) decodes to the `_Client` variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:628`. Divergence that remains and is NOT this finding's: the port fans the answer to every member where upstream sends it only to `group->GetLeaderGuid()`'s session. The row cites no test and none exists.

## F7: Raid-convert drops the MembersMinCount (>=2) floor [severity: minor]
- C++: src/game/Groups/GroupHandler.cpp:482-499
  (`HandleGroupRaidConvertOpcode`) — gates on `!InBattleGround()`,
  `group->IsLeader(self)`, AND `group->GetMembersCount() >=
  group->GetMembersMinCount()` (min count is 2 for a normal group). A
  one-person "group" cannot be converted to a raid.
- Rust: bin/vanilla-world-server/src/server.rs:1363 → `convert_to_raid`
  (crates/world-core/src/groups.rs:687-696) gates only on `group.leader ==
  requester`. No member-count floor (and no battleground gate, but BGs are
  out of scope / absent).
- Difference: a leader can convert to raid below the minimum member count
  that retail requires. In practice a "group" of one is already disbanded by
  the leave/remove logic (a lone survivor dissolves the group, groups.rs:626),
  so the smallest convertible group here is 2 — which happens to satisfy
  MembersMinCount=2. The observable gap is narrow but the explicit floor is
  absent.
- Suggested fix: add the `members.len() >= 2` floor to `convert_to_raid`
  to mirror `GetMembersMinCount`. Do NOT apply.
- Resolution: the floor really was absent. `GroupRegistry::convert_to_raid` in `crates/world-core/src/groups.rs` now reads `if group.leader != requester || group.members.len() < 2 { return None; }` before `group.kind = GroupKind::Raid`, mirroring `HandleGroupRaidConvertOpcode`'s `!group->IsLeader(...) || group->GetMembersCount() < group->GetMembersMinCount()` (`GroupHandler.cpp:495`). The floor is verified BY NUMBER against the oracle rather than assumed: `GetMembersMinCount() const { return (IsBattleGroup() ? 1 : 2); }` (`Group.h:200`), so 2 is the non-battleground value and the literal is right. Opcode verified BY NUMBER: `CMSG_GROUP_RAID_CONVERT = 0x28E` (`Opcodes.h:692`) decodes to the fieldless variant at `wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:580`. The row cites no test and none exists. Upstream's other conjunct on this handler — the `if (_player->InBattleGround()) return;` guard at `GroupHandler.cpp:488` — is still unported; it is outside this finding's title and is left to the battleground slice.

## F8: Invite path omits several C++ gates (ignore / pending-invite / cross-instance / GM cross-faction / existing-group permission) [severity: major]
- C++: src/game/Groups/GroupHandler.cpp:58-186 (`HandleGroupInviteOpcode`)
  gates, in order: bad/normalize name; no-such-player or self; cross-faction
  unless GM or `CONFIG_BOOL_ALLOW_TWO_SIDE_INTERACTION_GROUP` (line 83 — note
  the **GM bypass**); cross-instance same-map (lines 89-93); recipient
  `HasIgnore(initiator)` (lines 96-100); recipient already has a pending
  invite (lines 115-119); recipient already in another group (lines 121-130);
  for an existing initiator group: `IsLeader || IsAssistant` else `ERR_NOT_LEADER`
  (lines 135-140) and `IsFull` (lines 142-146).
- Rust: bin/vanilla-world-server/src/server.rs:1308 →
  `apply_invite` (crates/world-core/src/world.rs:7331-7359) +
  `registry.invite` (crates/world-core/src/groups.rs:498-521). Present gates:
  target online (world.rs:7340), faction equality (world.rs:7346 — **no GM
  bypass**), self-invite (world.rs:7346), already-in-group (groups.rs:504),
  group-full (groups.rs:516). **Missing**: recipient-ignores-initiator;
  recipient-already-has-a-pending-invite (the Rust `invites` map is keyed by
  target so a second inviter silently overwrites the first rather than
  rejecting with `ERR_ALREADY_IN_GROUP_S`); cross-instance gate; GM bypass of
  the faction check; and the existing-group leader/assistant permission gate
  (any member of an existing group can issue an invite that forms/extends it).
- Difference: concrete cases — (a) a player on someone's ignore list still
  receives the invite; (b) a non-leader member of an existing party can pull
  new players into it; (c) a GM cannot cross-faction invite; (d) a player
  already pending one invite gets their pending invite silently replaced by a
  second inviter instead of the second invite being refused. The party-result
  *feedback* packets (`SMSG_PARTY_COMMAND_RESULT`) are a documented later
  slice (world.rs:7344 comment) and are NOT counted here; only the behavioral
  gates are.
- Suggested fix: add the ignore check, the pending-invite check (reject when
  `invites` already holds the target), the existing-group leader/assistant
  permission gate, and the GM cross-faction bypass to `apply_invite`. The
  cross-instance gate is moot until instances exist. Do NOT apply.
- Resolution (2026-08-01): the last missing gate — cross-instance same-map — now sits
  in `apply_invite` between the faction check and the ignore check, exactly where
  `HandleGroupInviteOpcode:89-93` puts it
  (`crates/world-core/src/world/group_state.rs:690`). All four conjuncts are
  reproduced verbatim: both sides' `instance_id != 0`, the ids differ, and the map ids
  are equal → `PartyResult::AlreadyInGroup` (upstream's own comment: "error message is
  not so appropriated but no other option for classic"). `OnlinePlayer` already
  carried `map_id`/`instance_id` (the world registry doubles as the
  per-`(map_id, instance_id)` occupancy directory), so no shared type changed.
  The other four gates this finding lists were already present at HEAD and were
  re-read to confirm: ignore (`group_state.rs:684`), leader/assistant
  (`group_state.rs:696`), GM cross-faction bypass (`group_state.rs:678`,
  `!inviter.gm_mode`), and pending-invite (`groups.rs:562`,
  `InviteOutcome::AlreadyPending`). F8 is now fully resolved.
- Reachability (measured): the "moot until instances exist" note in the suggested fix
  is stale — the port runs a `MapHandle` per `(map_id, instance_id)` and binds players
  through `instance_bindings`. At this DB snapshot `vanilla.instance` and
  `vanilla.character_instance` are both empty and 0 of 21,811 characters are parked on
  an `instance_template` map, so nothing is *currently* inside two copies of one map;
  the gate is legal-but-unexercised rather than dead.
- Fail-first transcript (`cargo nextest run -p world-core -E 'test(group_state)'`,
  before the gate; note the negative-case test already passed, so the RED is the gate
  itself and not the fixture):

  ```
  PASS [0.002s] (1/2) world::group_state::tests::the_cross_instance_gate_leaves_every_other_placement_alone
  FAIL [0.003s] (2/2) world::group_state::tests::an_invite_across_two_copies_of_one_instance_map_is_refused
  thread '…an_invite_across_two_copies_of_one_instance_map_is_refused' panicked at
    crates/world-core/src/world/group_state.rs:1300:9: assertion `left == right` failed
  Summary [0.004s] 2 tests run: 1 passed, 1 failed, 1177 skipped
  ```

  After the fix:

  ```
  PASS [0.002s] (1/2) world::group_state::tests::an_invite_across_two_copies_of_one_instance_map_is_refused
  PASS [0.002s] (2/2) world::group_state::tests::the_cross_instance_gate_leaves_every_other_placement_alone
  Summary [0.004s] 2 tests run: 2 passed, 1178 skipped
  ```
## F9: the ready-check ANSWER is fanned to the whole group, not just the leader [severity: minor]
- C++: src/game/Groups/GroupHandler.cpp:574-591 (`HandleRaidReadyCheckOpcode`, the non-empty answer branch) — reads `state`, then sends the 9-byte `MSG_RAID_READY_CHECK {playerGuid, state}` to exactly one session: `if (Player* gleader = sObjectMgr.GetPlayer(group->GetLeaderGuid())) … gleader->GetSession()->SendPacket(data);`. Only the *start* branch broadcasts (`BroadcastPacket(data, true, -1)`).
- Rust: `fan_ready_check` (`crates/world-core/src/world/group_state.rs`) uses one loop for both branches — `for member in &group.members { … send(MSG_RAID_READY_CHECK_Server { state_check }) }` — so a member's answer goes to every online member instead of to the leader alone. The leader/assistant gate added for F6 correctly guards only `answer.is_none()`, so this is the recipient set, not the permission.
- Difference: every raid member receives every other member's ready-check reply. Observably the whole raid sees the ready/not-ready roll-up that retail shows only to the leader, and the port emits N packets per answer where upstream emits 1 (N² per check across a 40-man raid rather than N). The report's "Acknowledged divergences" entry calling the answer branch faithful was reasoning about who may answer, not about who is told.
- Suggested fix: split the loop — keep the all-members fan-out for `answer.is_none()`, and for `Some(state)` send the single `MSG_RAID_READY_CHECK_Server` to `group.leader` only (skipping when the leader is offline, as upstream's `if (Player* gleader = …)` does).
- Resolution: fixed. `GroupHandler.cpp:583-590` — the ready-check ANSWER branch is a single
  `gleader->GetSession()->SendPacket(data)`; only the START branch calls `BroadcastPacket`. Checked
  `BroadcastPacket`'s second parameter while there: it is `ignorePlayersInBGRaid`, not an include-self
  flag.
- RED: *"an uninvolved member hears nothing about someone else's answer"*, `left: 1, right: 0`.

## F10: raid-convert has no in-battleground gate, and the premise that licensed dropping it is now stale [severity: minor]
- C++: src/game/Groups/GroupHandler.cpp:482-499 (`HandleGroupRaidConvertOpcode`) has three rejects, not two: `if (!group) return;`, **`if (_player->InBattleGround()) return;`** (line 488), and the leader + `GetMembersCount() >= GetMembersMinCount()` conjunct (line 495). The battleground reject is on the *player standing in a battleground*, not on the group being a `BattleGroup` — a normal party cannot be converted to a raid while its leader is inside a BG.
- Rust: the `GroupRequest::ConvertToRaid` arm of `handle_group_request` (`crates/world-core/src/world/group_state.rs`) is `if let Some(group_id) = registry.convert_to_raid(player)`, and `GroupRegistry::convert_to_raid` (`crates/world-core/src/groups.rs`) gates only on `group.leader != requester || group.members.len() < 2` (the F7 fix). Nothing on the path consults battleground state.
- Difference: F7's report closed over this with "(and no battleground gate, but BGs are out of scope / absent)". That premise no longer holds — battlegrounds are implemented (`crates/world-core/src/bg.rs` with `RunningBattleground` / `BgMatch` / `BgQueue`, plus `bg_ab.rs`, `bg_av.rs`, `bg_wsg.rs`), so a party leader standing in WSG/AB/AV can convert their party to a raid where retail refuses. Note the near-miss: `GroupRegistry`'s own doc comment on `update_offline_leaders` (`crates/world-core/src/groups.rs`) reasons about `IsBattleGroup()` — the *group* kind — which is a different predicate from `_player->InBattleGround()` and does not cover this.
- Suggested fix: gate the `ConvertToRaid` arm on the requester not standing in a battleground before calling `registry.convert_to_raid`, mirroring `GroupHandler.cpp:488`. There is no `is_battleground` / `in_battleground` predicate today; the reachable signals are `MapKind::Battleground` via `map_kind` (`crates/world-core/src/world.rs`) and `BgMode::for_map(map_id, instance_id)` (`crates/world-core/src/world/battlegrounds.rs`). Keeping the check in the world layer rather than in `GroupRegistry` preserves the registry's deliberate "real player parties only, BG-unaware" invariant.
- Resolution: fixed. `GroupHandler.cpp:488` is `if (_player->InBattleGround()) return;`, and
  `Player.h:1911` defines that as `m_bgData.bgInstanceID != 0` — **the player's placement**, set at
  BG-port acceptance, not the group kind. That is why the premise which once licensed dropping the
  gate is stale. Gated in the world layer on `instance_id != 0 && BattlegroundType::from_map_id(map_id)
  .is_some()`, so `GroupRegistry` keeps its BG-unaware invariant.
- RED: *"a leader standing in a battleground is refused the conversion"*, `left: Some(Raid),
  right: Some(Party)`. The test also pins that instance id 0 on a BG map is NOT the predicate, so the
  gate cannot drift into "BG map".

# Acknowledged divergences
- Manager-singleton → world-registry-owned-service translation (`Group*` /
  `sObjectMgr.AddGroup` → `groups::GroupRegistry` owned by the world task,
  routed via `GroupRequest`) is the documented party subsystem idiom and is
  not a finding.
- ByteBuffer → typed-crate decode: CMSG_GROUP_INVITE/SET_LEADER/UNINVITE(_GUID)/
  RAID_CONVERT/CHANGE_SUB_GROUP/LOOT_METHOD/REQUEST_PARTY_MEMBER_STATS/
  RAID_TARGET_UPDATE/RAID_READY_CHECK all read their fields straight off the
  gtker models (server.rs:1308-1693). CMSG_GROUP_SET_LEADER takes a `guid` in
  this 1.12 build (GroupHandler.cpp:355-356) and the port reads
  `set_leader.guid` (server.rs:1333) — match (not a name).
- CMSG_LOOT_METHOD lives in LootHandler.cpp:241-262 in upstream, not
  GroupHandler.cpp; the port wires it (server.rs:1367) with the correct
  leader-only gate (`set_loot_method`, groups.rs:674) matching
  `HandleLootMethodOpcode`'s `IsLeader` check. Faithful.
- CMSG_GROUP_DISBAND mapping to `GroupRequest::Leave` (server.rs:1325):
  upstream `HandleGroupDisbandOpcode` (GroupHandler.cpp:373-402) for a *member*
  is `RemoveFromGroup` (a leave), and for a leader of a not-yet-created
  pending group is a cancel; the port's leave/remove path
  (groups.rs:592-647) reproduces the member-leave + lone-survivor-dissolve.
  The BG branch is moot (no battlegrounds).
- CMSG_GROUP_UNINVITE / _GUID both wired (server.rs:1338, :1347) with the
  leader-only kick gate (`kick`, groups.rs:603-614). The C++ self-uninvite
  reject (`guid == self`) is covered by `target == requester` (groups.rs:610);
  the leader-cannot-be-kicked reject is covered by membership + the leader
  being the requester. The only divergence is the missing assistant share of
  `CanUninviteFromGroup` (rolled into F2 — assistants are unreachable).
- The raid-target 0xFF query branch (any member may query the icon set) is
  faithfully open in `fan_raid_target` (world.rs:7286-7299); only the *set*
  branch is mis-gated (F5).
- The ready-check *answer* branch (any member may answer) is faithfully open
  in `fan_ready_check` (world.rs:7264-7273); only the *start* branch is
  mis-gated (F6).

# Deferred (tracked)
- None. KNOWN lists no "Missing — owners" item for any GroupHandler opcode;
  the ledger asserts parties are "complete", so every gap above is an
  untracked-gap finding rather than a deferred item.

# Ledger & tag discrepancies
- docs/porting/UPSTREAM_SYNC.md:52 claims parties are "complete
  (formation/promote/kick/chat/member-stats/shared XP+quest-credit/
  raid-convert+subgroups+ready-check+markers/persistence/loot-method …)".
  Reality: MSG_RANDOM_ROLL (F1), CMSG_GROUP_ASSISTANT_LEADER (F2),
  MSG_MINIMAP_PING (F3), and CMSG_GROUP_SWAP_SUB_GROUP (F4) are not wired at
  all, and the "markers"/"ready-check" claims omit that the set/start
  permission gates are missing (F5/F6). The completeness claim should be
  narrowed or these opcodes/gates added.
- `fan_ready_check` (world.rs:7254) and `fan_raid_target` (world.rs:7277)
  carry `upstream: WorldSession::HandleRaidReadyCheckOpcode` /
  `…HandleRaidTargetUpdateOpcode` tags, but each implements only the
  un-gated subset of its handler — the tag advertises a fidelity (the
  leader/assistant gate) the code does not have. Worth a tag note.
- `set_loot_method`'s tag reads `upstream:
  WorldSession::HandleLootMethodOpcode` (groups.rs:664) — correct symbol, but
  that handler is in src/game/Loot/LootHandler.cpp, not Groups/. Minor path
  imprecision in the tag; the symbol is right.

# Out of scope
- Group *logic* (formation/promote/kick/loot-method/raid-convert/subgroups/
  ready-check fan-out/markers/shared XP) internals — swept under
  groups__Group per the dispatch instructions; only handler-side parse and
  gates audited here.
- BuildPartyMemberStatsChangedPacket / the SMSG_PARTY_MEMBER_STATS_FULL packet
  body (GroupHandler.cpp:594-902) — the wire layout is groups__Group's; only
  the dispatch wiring of CMSG_REQUEST_PARTY_MEMBER_STATS (present,
  server.rs:1356) is confirmed here.
- CMSG_REQUEST_RAID_INFO (GroupHandler.cpp:904-908) is wired (server.rs:792);
  its SendRaidInfo body is raid-instance content, out of this slice.
- BattleGround branches in disband/raid-convert — no battlegrounds in the port.

# Coverage
- C++ symbols in slice (GroupHandler.cpp handlers): 16 — HandleGroupInvite,
  HandleGroupAccept, HandleGroupDecline, HandleGroupUninviteGuid,
  HandleGroupUninvite, HandleGroupSetLeader, HandleGroupDisband,
  HandleMinimapPing, HandleRandomRoll, HandleRaidTargetUpdate,
  HandleGroupRaidConvert, HandleGroupChangeSubGroup,
  HandleGroupAssistantLeader, HandleRaidReadyCheck,
  HandleRequestPartyMemberStats, HandleGroupSwapSubGroup (+ the read-side
  HandleRequestRaidInfo and the LootHandler.cpp HandleLootMethod cross-ref).
  Wired (12): invite, accept, decline, uninvite, uninvite_guid, set-leader,
  disband, raid-convert, change-sub-group, request-party-member-stats,
  raid-ready-check, raid-target-update (+ loot-method, request-raid-info).
  Unwired (4): random-roll (F1), assistant-leader (F2), minimap-ping (F3),
  swap-sub-group (F4) — all decode in the typed crate and hit the
  warn-and-drop default at server.rs:2271.
- Gates audited: invite (F8 — multiple missing), kick (leader-only ok bar
  assistant share = F2), set-leader (leader-only ok), raid-convert (F7),
  change-sub-group (leader+raid+slot ok; assistant share = F2), loot-method
  (leader-only ok), raid-target set (F5), ready-check start (F6).
- Constants verified against upstream: MAX_RAID_SUBGROUPS — C++ gate
  `groupNr >= MAX_RAID_SUBGROUPS` (GroupHandler.cpp:509); Rust
  `usize::from(subgroup) >= MAX_RAID_SIZE / MAX_PARTY_SIZE` = 40/5 = 8
  (groups.rs:711) — matches (MAX_RAID_SUBGROUPS = 8). RANDOM_ROLL cap
  `maximum > 10000` (GroupHandler.cpp:433) — n/a, handler unwired.
  Raid-target query sentinel 0xFF (GroupHandler.cpp:466 vs server.rs:1686 /
  world.rs:7286) — matches.
- Delegated (wow_srp/gtker): opcode decode for all wired group messages is
  delegated to wow_world_messages vanilla; decode verified against opcode
  numbers (MSG_MINIMAP_PING 0x01D5, MSG_RANDOM_ROLL 0x01FB,
  CMSG_GROUP_SWAP_SUB_GROUP 0x0280, CMSG_GROUP_ASSISTANT_LEADER 0x028F,
  MSG_RAID_TARGET_UPDATE 0x0321, MSG_RAID_READY_CHECK 0x0322 in the crate's
  opcodes.rs) — the four unwired ones DO parse, confirming they reach the
  warn-and-drop default rather than failing to decode. No golden tests in
  this slice's scope (wire bodies belong to groups__Group).
- Tests run: none available (no TEST_CMD supplied).
