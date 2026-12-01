---
area: game/BattleGround (Arathi Basin + Warsong Gulch match rules)
slice: BattleGroundAB.{cpp,h} + BattleGroundWS.{cpp,h} — node/tick/score/flag rules only
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-22
status: PARITY
---

# Summary
The Arathi Basin and Warsong Gulch match-rule cores (`crates/world-core/src/bg_ab.rs`,
`crates/world-core/src/bg_wsg.rs`, wired in `crates/world-core/src/world.rs`) are a faithful
port of the 1.12 oracle. Every load-bearing constant was opened and compared value-by-value
against the upstream header/source: the AB tick-interval and tick-point tables (all six entries
each), the 60 s contest timer, the 3 s banner delay, MAX_TEAM_SCORE=2000, the near-victory
warning at 1800, the honor/reputation intervals (260/160 normal), and the WSG flags-to-win=3,
23 s flag respawn, 10 s dropped-flag auto-return, capture reputation 35, capture honor 2 kills,
win honor 1 kill. The node-capture state machine (neutral→contested→occupied, defend-vs-reassault
discrimination via prev-status), the resource-accrual boundary (`m_lastTick > interval`), and the
WSG flag rules (pickup only of enemy base flag, capture gated on own flag home, own-dropped-flag
return, both-flags-out blocks capture) all match observable behavior. No DIVERGE findings.

# Findings
None.

## (Verified, no finding) AB resource tick tables — element-by-element
- C++: BattleGroundAB.h:186-187
  `abTickIntervals[6] = {0, 12000, 9000, 6000, 3000, 1000}`
  `abTickPoints[6]    = {0, 10, 10, 10, 10, 30}`
- Rust: bg_ab.rs:102-104
  `TICK_INTERVALS: [u32;6] = [0, 12_000, 9_000, 6_000, 3_000, 1_000]`
  `TICK_POINTS:    [u32;6] = [0, 10, 10, 10, 10, 30]`
- Per-index: 0→(0,0) 1→(12000,10) 2→(9000,10) 3→(6000,10) 4→(3000,10) 5→(1000,30). All MATCH.

## (Verified) AB contest timer / banner delay / scores / near-win
- BG_AB_FLAG_CAPTURING_TIME 60000 (AB.h:68) == FLAG_CAPTURING_TIME 60_000 (bg_ab.rs:23). MATCH.
- 3 s banner delay (AB.cpp:206 `m_bannerTimers[node].timer = 3000`) == BANNER_DELAY 3_000 (bg_ab.rs:26). MATCH.
- BG_AB_MAX_TEAM_SCORE 2000 (AB.h:79) == MAX_TEAM_SCORE 2000 (bg_ab.rs:18). MATCH.
- BG_AB_WARNING_NEAR_VICTORY_SCORE 1800 (AB.h:78) == WARNING_NEAR_VICTORY_SCORE 1800 (bg_ab.rs:21). MATCH.
  Threshold test is strict `>` in both (AB.cpp:136 `newValue > ...`; bg_ab.rs:570 `new_value > ...`). MATCH.

## (Verified) AB honor/reputation intervals
- BG_AB_NORMAL_HONOR_INTERVAL 260 (AB.h:70) == NORMAL_HONOR_INTERVAL 260 (bg_ab.rs:30). MATCH.
- BG_AB_NORMAL_REPUTATION_INTERVAL 160 (AB.h:72) == NORMAL_REPUTATION_INTERVAL 160 (bg_ab.rs:32). MATCH.
  Resources between ticks accumulated identically (AB.cpp:118-133 honor/rep score ticks vs
  bg_ab.rs:554-569). Tick boundary `m_lastTick > abTickIntervals[points]` (AB.cpp:108) is
  reproduced as `if last_tick <= interval { return } last_tick -= interval` (bg_ab.rs:550-553) —
  logically `last_tick > interval`. MATCH.
  Weekend intervals (160/120) are not modeled in the core, but the core seeds honor/reputation
  ticks from the normal constants and the engine never sets weekend; the C++ weekend branch is
  IsBgWeekend-gated and equivalently dormant. Faithful (weekend BG calendar is not a ported feature).

## (Verified) WSG flag rules and timers
- BG_WS_MAX_TEAM_SCORE 3 (WS.h:29) == MAX_SCORE 3 (bg_wsg.rs:14). Win on 3rd capture
  (WS.cpp:204 `== BG_WS_MAX_TEAM_SCORE` vs bg_wsg.rs:238 `score >= MAX_SCORE`). MATCH.
- BG_WS_FLAG_RESPAWN_TIME 23*IN_MILLISECONDS=23000 (WS.h:30) == WSG_FLAG_RESPAWN_TIME 23 s
  (world.rs:7311); applied on capture (WS.cpp:217 vs world.rs:43396-43397). MATCH.
- BG_WS_FLAG_DROP_TIME 10*IN_MILLISECONDS=10000 (WS.h:31) == WSG_FLAG_DROP_TIME 10 s
  (world.rs:7307); set when a flag drops (WS.cpp:250) and the dropped-flag spawn schedules
  `now + WSG_FLAG_DROP_TIME` (world.rs:43626), auto-returned by `wsg_expire_dropped_flags`
  (world.rs:18260-18262). MATCH.
- Score per capture = +1 (WS.cpp:189 vs bg_wsg.rs:225-232). MATCH.
- Pickup only of the ENEMY base flag, on base or grounded (WS.cpp:255-275 ProcessFlagPickUpFromBase
  + WS.cpp:307-325 dropped-enemy pickup) == touch_flag enemy arm (bg_wsg.rs:198-207). MATCH.
- Return your OWN dropped flag (WS.cpp:287-305) == touch_flag own-OnGround arm (bg_wsg.rs:189-196). MATCH.
- Capture requires carrying the enemy flag AND own flag home: WS.cpp HandleAreaTrigger
  (WS.cpp:392-401) gates on `picked[enemy] && !picked[own]`; with own-flag ON_GROUND = -1 the
  `!(-1)` is false so capture is blocked. Ours requires `flag(player_team) == OnBase`
  (bg_wsg.rs:218-219), so OnGround/Carried own flag both block. MATCH (both: own flag strictly home).
- Both-flags-out blocks capture (test cannot_capture_while_own_flag_is_taken, bg_wsg.rs:313). MATCH.
- WSG capture reputation 35 (BG_WS_NORMAL_FLAG_CAPTURE_REPUTATION, WS.h:36) == WSG_CAPTURE_REPUTATION 35
  (world.rs:7340). Capture honor = GetBonusHonorFromKill(2) (WS.cpp:185) == WSG_HONOR_CAPTURE_KILLS 2
  (world.rs:7336). Win honor = GetBonusHonorFromKill(m_honorWinKills=1 normal) (WS.cpp:542) ==
  WSG_HONOR_WIN_KILLS 1 (world.rs:7337). MATCH. (Weekend kill/rep multipliers dormant, as in C++.)

## (Verified) Win condition / tie handling / score cap (both)
- AB: resource cap clamps to MAX_TEAM_SCORE on each tick (AB.cpp:115-116 vs bg_ab.rs:558
  `.min(MAX_TEAM_SCORE)`). Win test runs Alliance-first then Horde (AB.cpp:149-152); ours tests
  Alliance first and stops at the first winner (bg_ab.rs:516-522) — the C++ second
  EndBattleGround is a no-op once status changes, so behavior is identical. MATCH.
- AB premature winner = higher resources, else player-count fallback (AB.cpp:469-481). The core
  exposes resources for the engine; the fallback lives engine-side. Faithful idiom.
- WSG: win on the capture that reaches 3 (WS.cpp:204-214 vs bg_wsg.rs:238-241). MATCH.
- WSG premature winner = higher capture count else player-count fallback (WS.cpp:577-589). Faithful.
- Both: a decided match ignores further input (bg_ab.rs:407-409 / 470-472; bg_wsg.rs:186-188,
  213-215) — matches the `GetStatus()!=STATUS_IN_PROGRESS` guards (AB.cpp:41-42,258-259;
  WS.cpp:41-42,334-335).

# Acknowledged divergences
- Manager singleton / world-state VariableManager → owned `ArathiBasin`/`WarsongGulch` core
  structs emitting an event enum the engine applies. Idiom (MAPPING.md services/channels). Behavior preserved.
- AB capture path emits NodeWorldState before process_node_capture (bg_ab.rs:502-503) whereas C++
  calls ProcessNodeCapture before DoUpdateNodeWorldstate (AB.cpp:78-79). Both are independent
  effect emissions with no shared-state coupling; observable result identical. Faithful.
- Weekend BG honor/reputation/kill multipliers (AB 160/120, WSG 45/3/4) are not driven — the cores
  seed from the normal constants and no weekend calendar exists, exactly the dormant C++ branch.

# Deferred (tracked)
None — ledger declares "Missing — owners: nothing material" and the audited surface is complete.

# Ledger & tag discrepancies
None. UPSTREAM_SYNC.md:57 marks BattleGrounds "ported" with WSG/AB described accurately
(60 s+3 s AB timers, win-at-2000, 23333/23335 WSG auras, 10 s ground window, first-to-3, rep
509/510 AB, quest 24061/24064). All provenance tags in bg_ab.rs / bg_wsg.rs point at the correct
BattleGroundAB/WS symbols; the AB tick-table tags resolve to the verified header lines.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot symbols in this slice).

# Coverage
- C++ rule symbols in slice: AB tick tables (2), AB timers/scores (4), AB honor/rep intervals (2),
  AB node state machine (HandlePlayerClickedOnFlag + Update + ProcessNodeCapture), AB win/cap;
  WSG timers (3), WSG max score, WSG flag pickup/return/drop/capture, WSG rep/honor (3), WSG win/cap.
  All mapped via tags + engine wiring; missing: none.
- Constants opened and value-compared in CPP_ROOT: abTickIntervals, abTickPoints,
  BG_AB_FLAG_CAPTURING_TIME, BG_AB_MAX_TEAM_SCORE, BG_AB_WARNING_NEAR_VICTORY_SCORE,
  BG_AB_NORMAL_HONOR/REPUTATION_INTERVAL, BG_AB_SPELL_QUEST_REWARD_4/5_BASES, 3000 banner delay;
  BG_WS_MAX_TEAM_SCORE, BG_WS_FLAG_RESPAWN_TIME, BG_WS_FLAG_DROP_TIME,
  BG_WS_NORMAL_FLAG_CAPTURE_REPUTATION, BG_WS_NORMAL_WIN_KILLS, GetBonusHonorFromKill(2) capture.
  All MATCH.
- Delegated (wow_srp/gtker): none in this slice.
- Tests run: none requested (TEST_CMD not provided); the in-file unit tests in bg_ab.rs and
  bg_wsg.rs were read and exercise the audited transitions.

Counts: 0 findings (0 critical / 0 major / 0 minor). 1 area PARITY.
