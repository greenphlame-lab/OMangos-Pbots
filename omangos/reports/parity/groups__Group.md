---
area: game/Groups (Group.cpp core — the Group manager)
slice: Group.cpp class internals (membership add/remove, leader transfer + disband, subgroup assignment + counts, target-icon storage, member-stats wire, raid-convert, persistence). NOT GroupHandler.cpp (batch 12); loot-roll lifecycle lives in LootMgr.cpp (separate area).
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (F1-F2 both resolved; verified against the oracle 2026-08-03)
checked: 2026-08-03
---

# Summary
The Rust `Group`/`GroupRegistry` port (`crates/world-core/src/groups.rs`) is a faithful, idiomatic
translation of `Group.cpp` for the party surface: leader handoff (`_chooseLeader`), the
disband-below-two rule (`RemoveMember`/`GetMembersMinCount`), the `SMSG_GROUP_LIST` body
(`SendUpdateTo`), the target-icon de-dup recursion (`SetTargetIcon`), the `SMSG_PARTY_MEMBER_STATS`
field order (`BuildPartyMemberStatsChangedPacket`), the `LootMethod` enum values, the uncommon
default threshold, raid-convert gating, and persistence all match. The constants I opened
(LootMethod 0–4, ITEM_QUALITY_UNCOMMON=2, MAX_GROUP_SIZE=5, MAX_RAID_SUBGROUPS=8, the
GroupUpdateFlag bits) check out against the upstream headers. Two real behavioral divergences exist
in the **raid subgroup-change path**, both untracked by the ledger (which claims "subgroups"
complete): the destination-subgroup 5-cap gate (`HasFreeSlotSubGroup`) is absent, and the move is
leader-only where C++ allows leader-or-assistant. Two further structural omissions (main-tank/
main-assistant designation; target-icon persistence) are noted as untracked ledger gaps.

# Findings

## F1: raid subgroup-change has no 5-member-per-subgroup cap gate [severity: major]
- C++: `GroupHandler.cpp:522-523` (`HandleGroupChangeSubGroupOpcode`) refuses the move unless
  `group->HasFreeSlotSubGroup(groupNr)` — i.e. the destination subgroup currently holds < 5
  (`Group.h:189-192`, `m_subGroupsCounts[subgroup] < MAX_GROUP_SIZE`). The same gate is the reason
  `Group::_addMember` (`Group.cpp:852-873`) scans for the first subgroup with a free slot. The
  per-subgroup counters (`m_subGroupsCounts`, `SubGroupCounterIncrease/Decrease`,
  `_initRaidSubGroupsCounter`) exist solely to enforce this 5-cap.
- Rust: `crates/world-core/src/groups.rs:834-852` (`set_member_subgroup`) only checks
  `subgroup < MAX_RAID_SIZE / MAX_PARTY_SIZE` (= < 8). There are no per-subgroup counters anywhere in
  the port — `is_full`/`add_member` use a flat 40-member roster cap, and the world wiring
  (`world.rs:7436-7442`, `GroupRequest::ChangeSubgroup`) does no free-slot check either.
- Difference: in a full 40-player raid, a leader can stack more than 5 members into one subgroup
  (e.g. move members until subgroup 0 holds 6+), which vanilla forbids. Concrete repro: form a raid,
  move 6 members all to subgroup 0 via `CMSG_GROUP_CHANGE_SUB_GROUP`; C++ rejects the 6th, the port
  accepts it. The malformed `SMSG_GROUP_LIST` then mis-renders raid frames on every client.
- Suggested fix: track per-subgroup occupancy (a `[u8; 8]` on `Group`, or count on demand) and have
  `set_member_subgroup`/`swap_member_subgroups` refuse a move into a subgroup already at
  `MAX_PARTY_SIZE`, mirroring `HasFreeSlotSubGroup`.
- Resolution: `set_member_subgroup` only bounded the destination index. `crates/world-core/src/groups.rs` `set_member_subgroup` now counts the destination's occupancy first -- `let occupancy = group.members.iter().filter(|m| m.subgroup == subgroup).count(); if occupancy >= MAX_PARTY_SIZE { return None; }` -- reproducing `Group::HasFreeSlotSubGroup` (`m_subGroupsCounts[subgroup] < MAX_GROUP_SIZE`, Group.h:189-192) as the gate on `HandleGroupChangeSubGroupOpcode` (GroupHandler.cpp:522-523). Recomputing per call instead of keeping `m_subGroupsCounts` is behaviour-equivalent, including the upstream edge case where a member already sitting in a full subgroup cannot re-select it (the counter includes them there too). Constants checked BY NUMBER: `MAX_PARTY_SIZE = 5` / `MAX_RAID_SIZE = 40` against `#define MAX_GROUP_SIZE 5` / `#define MAX_RAID_SIZE 40` (Group.h:40-41), and the `MAX_RAID_SIZE / MAX_PARTY_SIZE` bound is upstream's `MAX_RAID_SUBGROUPS` (Group.h:42); the non-raid early return matches upstream's null `m_subGroupsCounts`, which is allocated only for raids. Pinned by `a_full_subgroup_rejects_another_member_move` (`crates/world-core/src/groups.rs:1376`). Tests present by source-grep but NOT executed 2026-08-03: `cargo nextest run -p world-core` fails to compile today on an unrelated in-flight `commands::Modify` GM-command refactor (`no variant named Combat`/`SpellHaste`, missing `CombatField`/`StatKind` in `crates/world-core/src/commands.rs` + `world/gm_state.rs`), which touches nothing in this slice.

## F2: raid subgroup-change is leader-only; C++ allows leader OR assistant [severity: minor]
- C++: `GroupHandler.cpp:518-520` (`HandleGroupChangeSubGroupOpcode`) permits the move when the
  actor `IsLeader() || IsAssistant()`. The swap handler (`HandleGroupSwapSubGroupOpcode`,
  GroupHandler.cpp:910+) uses the same leader-or-assistant gate.
- Rust: `crates/world-core/src/groups.rs:842` (`set_member_subgroup`) requires
  `group.leader == requester` — assistants are refused. (Inconsistently, the sibling
  `swap_member_subgroups` at groups.rs:799 correctly uses `is_leader_or_assistant`, and the
  ready-check and raid-target handlers also gate on leader-or-assistant — so single-member subgroup
  *change* is the lone outlier.)
- Difference: a raid assistant can swap two members' subgroups but cannot move one member to a
  subgroup, where vanilla lets them do both. Concrete repro: assistant issues
  `CMSG_GROUP_CHANGE_SUB_GROUP`; C++ performs it, the port silently no-ops.
- Suggested fix: replace the `group.leader == requester` check in `set_member_subgroup` with
  `is_leader_or_assistant(requester)`, matching the swap path and the C++ handler.
- Resolution: the leader-only outlier is gone -- `set_member_subgroup` (`crates/world-core/src/groups.rs:973`) opens with `if !self.is_leader_or_assistant(requester) { return None; }`, matching `HandleGroupChangeSubGroupOpcode`'s `if (!group->IsLeader(...) && !group->IsAssistant(...)) return;` (GroupHandler.cpp:518-520) and bringing it in line with its sibling `swap_member_subgroups`. Pinned by `an_assistant_may_change_a_members_subgroup` (`crates/world-core/src/groups.rs:1396`). Tests present by source-grep but NOT executed 2026-08-03: `cargo nextest run -p world-core` fails to compile today on an unrelated in-flight `commands::Modify` GM-command refactor (`no variant named Combat`/`SpellHaste`, missing `CombatField`/`StatKind` in `crates/world-core/src/commands.rs` + `world/gm_state.rs`), which touches nothing in this slice.

# Acknowledged divergences
- Round-robin looter advancement (`m_currentLooterGuid`): the ledger (UPSTREAM_SYNC.md:735-736)
  documents the intentional architecture translation — a per-map looter pointer keyed by group id
  replaces the cross-map `Group::m_currentLooterGuid`. The Group.cpp-side `SetNextLooterGuid`/
  `m_currentLooterGuid = guid` (Group.cpp:114,184) is therefore not modeled on `Group`; verified the
  divergence is the documented one, not a behavior change. (The loot-roll lifecycle / winner
  resolution + tie-break the dispatch named — `StartLootRoll`/`CountTheRoll`/`GroupLootRoll` — lives
  in `LootMgr.cpp` in this cmangos version and in `crates/world-core/src/loot.rs` in the port; that
  is the Loot audit area, out of this Group.cpp slice. Spot-checked: `loot_roll_winner` is described
  as need>greed, highest roll, ties-to-earliest-voter, consistent with upstream.)
- Markers (target icons) stored transiently in the registry rather than on the group/DB — see L&T
  below; the de-dup + per-clear broadcast behavior (`SetTargetIcon` recursion) is faithfully
  reproduced in `set_marker` (groups.rs:603-628) and `fan_raid_target` (world.rs:7553+).
- Leader handoff (`_chooseLeader`, Group.cpp:989-1032): prefer online, raid prefers an online
  assistant, fall back to first slot — matched exactly by `choose_leader` (groups.rs:329-343),
  including the "still nobody online → front()" tail.
- Disband-below-two (`RemoveMember`/`GetMembersMinCount`==2): `remove` (groups.rs:673-703) removes
  then disbands at `len() < 2`, behaviorally identical to C++'s `count > 2 ? remove : Disband`.
- `SMSG_GROUP_LIST` body, `SMSG_PARTY_MEMBER_STATS` field order, LootMethod codes (0–4),
  ITEM_QUALITY_UNCOMMON=2 default, raid-convert min-2 gate — all verified against upstream and fine.
- Persistence: the hand-designed `vanilla.player_group`/`player_group_member` schema (descriptive
  columns, i64/bytea guids) is the documented dynamic-DB idiom (per the schema-conventions note),
  not the 1:1 `groups`/`group_member` transpile; faithful for the modeled fields.

# Deferred (tracked)
None — the Groups ledger row (UPSTREAM_SYNC.md:58) carries no "Missing — owners" list; it claims the
party surface (incl. "subgroups") complete.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:58 lists "raid-convert+subgroups" as complete with no caveat, yet the
  subgroup-change path has the two divergences in F1/F2 (untracked gaps, since the ledger asserts
  completeness rather than deferring them).
- main-tank / main-assistant designation (`SetMainTank`/`SetMainAssistant`/`_setMainTank`/
  `_setMainAssistant`, `m_mainTankGuid`/`m_mainAssistantGuid`, Group.cpp/Group.h; persisted in the
  C++ `groups.mainTank`/`mainAssistant` columns) is entirely unmodeled in the port — no
  `main_tank`/`main_assistant` symbol exists in world-core. A vanilla raid feature; not listed in
  the ledger as either done or deferred. Feeds a doc update (add to the row, or to a Missing list).
- Target-icon (raid marker) persistence: C++ `LoadGroupFromDB`/`Create` round-trip
  `m_targetIcons[0..8]` through the `groups.icon1..icon8` columns (Group.cpp:130-138,181-182); the
  port stores markers transiently in `GroupRegistry::markers` (groups.rs:453, "Transient") and does
  not persist them. Minor (markers are cosmetic and reset on restart), but a behavior the "markers …
  persistence" ledger phrasing implies is covered when it is not.
- `LoadGroupFromDB` sets `m_currentLooterGuid = m_masterLooterGuid` on load (Group.cpp:184); the
  port's per-map looter pointer is rebuilt per corpse instead — consistent with the documented
  looter divergence, noted for completeness.

# Out of scope
- Battleground raid plumbing (`IsBattleGroup`, `SetBattleGroundRaid`, `m_bgGroup`), instance binds
  (`BindToInstance`/`GetBoundInstance`/`group_instance`), and LFG role calc (`CalculateLFGRoles`/
  `FillPremadeLFG`) — BG/instancing/LFG subsystems, not the Group core party surface.
- Eluna hooks (`#ifdef BUILD_ELUNA` OnCreate/OnAddMember/OnDisband) and PlayerBot blocks — MAPPING
  "Do NOT port".

# Coverage
- C++ symbols in slice: ~30 (Create, LoadGroupFromDB, LoadMemberFromDB, ConvertToRaid, AddInvite,
  AddLeaderInvite, RemoveInvite, AddMember, RemoveMember, Disband, SetTargetIcon, SendTargetIconList,
  SendUpdateTo, SendUpdate, GetDataForXPAtKill, RewardGroupAtKill, _addMember×2, _removeMember,
  _chooseLeader, _setLeader, _setMembersGroup, _setAssistantFlag, _setMainTank, _setMainAssistant,
  ChangeMembersGroup×2, IsFull, HasFreeSlotSubGroup, GetMembersMinCount, _initRaidSubGroupsCounter).
  Mapped via reading the tagged Rust counterparts in groups.rs + world.rs (the file header tags
  `game/Groups/Group.*`; each method carries an `upstream:` doc tag). Not individually mapped (no
  port counterpart, by design): BG raid (IsBattleGroup branches), instance binds, LFG calc, Eluna.
  Unmodeled findings: F1/F2 (subgroup gate), main-tank/main-assistant (L&T), icon persistence (L&T).
- Delegated (wow_srp/gtker): `MSG_RAID_TARGET_UPDATE_Server`, `MSG_RAID_READY_CHECK_Server`,
  `MSG_RANDOM_ROLL_Server` are typed gtker messages used at the call sites as MAPPING prescribes
  (world.rs:7539-7600). `SMSG_GROUP_LIST` + `SMSG_PARTY_MEMBER_STATS` are hand-serialized in
  groups.rs (no vanilla typed variant) — golden byte tests present and passing
  (group_list_*, party_member_stats_serializes_the_named_fields_after_the_mask).
- Tests run: `cargo test -p world-core group` — 37 passed, 0 failed (the groups:: + lfg:: +
  spawn_groups:: + loot:: group-loot tests).
