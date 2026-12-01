---
area: lfg (LFGMgr + LFGQueue + LFGHandler — meeting-stone queue)
slice: whole area (JOIN/LEAVE/INFO + matcher + wire + roles)
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARITY
checked: 2026-06-16
---

# Summary
The classic (1.12) meeting-stone LFG subsystem is a faithful port. Every constant,
opcode number, role/priority table, and wire body was opened against upstream and
matches byte-for-byte: opcodes SETQUEUE=0x295, JOINFAILED=0x2BB, MEMBER_ADDED=0x299,
IN_PROGRESS=0x298, COMPLETE=0x297 (Opcodes.h); status/fail enums (LFGDefines.h);
role masks and GetPriority/CalculateRoles (LFGMgr.cpp); and FillPremadeLFG /
CalculateLFGRoles (Group.cpp). The matcher (player-timer tick, group-fill,
FindRoleToGroup arbitration, per-tick single-completion break, 5-min still-waiting
re-broadcast, and the 5-solo-players form-group branch) is a line-for-line
translation of LFGQueue::Update. The JOIN gates (party-leader / raid / full),
the LEAVE leader-vs-member split, and the INFO reply all match HandleMeetingStone*.
No findings. The one structural simplification (the never-populated m_offlinePlayers
list) is provably behavior-equivalent to upstream. The matcher cadence moved from a
500ms thread to a 2s world-loop tick, which is documented in KNOWN and only affects
minute-scale thresholds.

# Findings
None.

# Acknowledged divergences
- Matcher cadence: upstream LFGQueue::Update is a dedicated thread sleeping 500ms;
  the port ticks lfg_queue.update(dt) on the world loop every 2s (LFG_MATCH_TICK,
  world.rs:5145). dt is fed in from the interval, so player time-priority (30 min)
  and the group still-waiting timer (5 min) accumulate correctly. Documented in KNOWN.
  Observable behavior (minute-scale thresholds) preserved.
- Manager singleton -> owned services/channels: sLFGMgr / sWorld.GetLFGQueue() +
  Messager callbacks become a world-loop-owned lfg::LfgQueue plus LfgAction values
  carried out by execute_lfg_actions (world.rs:8447). Idiom translation; behavior
  preserved (FormGroup/FillGroup/GroupComplete/GroupStillWaiting map 1:1 to the
  upstream sWorld.GetMessager() lambdas).
- BTreeMap<ObjectGuid> / BTreeMap<u32> replaces std::map; lowest-guid leader and
  lowest-guid FindInArea member are preserved by the ordered iteration (form_new_group,
  lfg.rs:449). Match.
- m_offlinePlayers (HandleMeetingStoneInfo -> RestoreOfflinePlayer) is intentionally
  not modeled. Verified upstream NEVER writes m_offlinePlayers (grep: only read in
  RestoreOfflinePlayer, declared in LFGQueue.h:104), so upstream's RestoreOfflinePlayer
  ALWAYS takes the else branch -> SETQUEUE(0, NONE) for every solo player. The port's
  INFO arm (solo -> NONE, world.rs:8691) is therefore exactly faithful, including for
  an online actively-queued solo player. No observable loss.
- FindRoleToGroup classPriority/otherClassPriority: upstream narrows
  GetRolePriority(role) to bool; the bool comparison `otherClassPriority > classPriority`
  is reproduced as `other_class_priority && !class_priority` (lfg.rs:413). Equivalent
  for booleans.

# Deferred (tracked)
- Talent-tree role refinement (CalculateTalentRoles / GetHighestTalentTree /
  GetTalentTrees, LFGMgr.cpp:160-275) is matchmaking-config-gated
  (CONFIG_BOOL_LFG_MATCHMAKING) and intentionally left to class-based roles per KNOWN.
  Not a gap.

# Ledger & tag discrepancies
- None affecting code. Provenance tags in lfg.rs were spot-checked against the cited
  upstream symbols and are accurate: ROLE_* (LFGDefines.h LfgRoles), MAX_DPS_SLOTS
  (LFGMgr::GetMaximumDPSSlots returns 3u), QUEUE_PRIORITY_MS (30*MINUTE), the opcode
  constants (Opcodes.h), and the FillPremadeLFG/CalculateLFGRoles attribution
  (Group.cpp:1624/1669). No mistagged constants found.

# Out of scope
- PlayerBots LfgActions/LfgStrategy/LfgValues/LfgTriggers (src/modules/PlayerBots/...)
  and the ENABLE_PLAYERBOTS-only LFGQueue members (m_MeetingStonesMap, LoadMeetingStones,
  GetDungeonsForPlayer, GetPlayer/GroupQueueInfo) — Do-NOT-port (PlayerBot).

# Coverage
- C++ symbols in slice: LFGMgr::{AddToQueue, CalculateRoles, GetPriority, UpdateGroup,
  Build{SetQueue,MemberAdded,InProgress,Complete}Packet}; LFGQueue::{Update, AddPlayer,
  AddGroup, UpdateGroup, FindInArea, FindRoleToGroup, RemovePlayerFromQueue,
  RemoveGroupFromQueue, IsPlayerInQueue, IsGroupInQueue, RestoreOfflinePlayer};
  LFGPlayerQueueInfo::{CalculateRoles, GetRolePriority}; Group::{CalculateLFGRoles,
  FillPremadeLFG}; WorldSession::HandleMeetingStone{Join,Leave,Info}Opcode +
  Send{MeetingstoneFailed,MeetingstoneSetqueue}. All mapped via tags to lfg.rs +
  world.rs (handle_meetingstone_request / execute_lfg_actions / meetingstone_join) +
  server.rs (opcode dispatch). Missing: none (talent role refinement = config-gated
  deferral, not missing).
- Delegated (wow_srp/gtker): inbound CMSG_MEETINGSTONE_JOIN/LEAVE/INFO parsed via
  wow_world_messages ClientOpcodeMessage (server.rs:1426-1437); JOIN guid read via
  join.guid.guid(). Outbound SMSG_MEETINGSTONE_* are hand-serialized (typed crate only
  models SETQUEUE); bodies verified byte-for-byte vs Build*Packet. Golden coverage:
  setqueue_body_is_area_then_status pins SETQUEUE area-then-status, JOINFAILED, and
  MEMBER_ADDED u64-LE layouts (lfg.rs:546). Adequate for these fixed bodies.
- Tests run: `cargo test -p world-core lfg` -> 12 passed, 0 failed.
