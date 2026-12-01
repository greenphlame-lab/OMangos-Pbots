---
area: game/BattleGround/BattleGroundAV (Alterac Valley match rules — reinforcement economy)
slice: reinforcement scoring + nodes/towers/captains/general/graveyards/mines
cpp_root: ../mangos-classic
baseline: synced (CMaNGOS classic)
status: PARITY
checked: 2026-06-22
---

# Summary
The Alterac Valley reinforcement economy in `crates/world-core/src/bg_av.rs` (the pure
state machine) plus its engine wiring in `crates/world-core/src/world.rs` is a faithful
port of `BattleGroundAV`. Every audited numeric constant (initial 600, near-lose 120,
per-death -1, tower -75, captain -100, mine tick 45s, reclaim 20min, capture 4min,
snowfall first-cap 5min, kill/rep reward constants) matches the upstream `.h` defines
value-for-value. The win logic (pool hits 0 → other team wins; general slain → instant
other-team win), the near-lose one-time warning, the mine tick/reclaim edge semantics
(strict `<` on tick, `>` on reclaim), and the tower-destruction reinforcement debit to
the former defenders are all behaviorally identical. No divergences found.

# Findings
None.

# Verified constants (oracle value @ file:line  vs  ours @ file:line)

1. INITIAL REINFORCEMENTS — MATCH
   - ORACLE: BattleGroundAV.h:47 `BG_AV_SCORE_INITIAL_POINTS = 600`
   - OURS: bg_av.rs:15 `INITIAL_REINFORCEMENTS = 600`; defaulted for both teams at
     bg_av.rs:335-336.

2. NEAR-LOSE THRESHOLD — MATCH
   - ORACLE: BattleGroundAV.h:48 `BG_AV_SCORE_NEAR_LOSE = 120`; strict `<` test at
     BattleGroundAV.cpp:287 (`newVal < BG_AV_SCORE_NEAR_LOSE`), one-time via
     `m_wasInformedNearLose[teamIdx]`.
   - OURS: bg_av.rs:18 `NEAR_LOSE = 120`; strict `<` + one-time flag at bg_av.rs:419-422.

3. PER-DEATH LOSS (-1) — MATCH
   - ORACLE: BattleGroundAV.cpp:44 `UpdateScore(team, -1)` from HandleKillPlayer.
   - OURS: bg_av.rs:442-444 `player_killed` → `lose_reinforcements(team, 1)`; wired at
     world.rs:31862-31863 → world.rs:44774-44782 on the AV map only.

4. TOWER DESTRUCTION LOSS (-75) — MATCH
   - ORACLE: BattleGroundAV.h:64 `BG_AV_RES_TOWER = 75`; debited to the FORMER defenders
     at BattleGroundAV.cpp:514 `UpdateScore(GetOtherTeamIndex(ownerTeamIdx), -BG_AV_RES_TOWER)`
     (ownerTeamIdx is the assaulting team by the time the node is destroyed).
   - OURS: bg_av.rs:20 `RES_TOWER = 75`; in `destroy_node` (bg_av.rs:646-649) the captor
     `team`'s opposite (the defenders) is debited `lose_reinforcements(team.opposite(),
     RES_TOWER)`. Direct `tower_destroyed` helper at bg_av.rs:448-450.

5. CAPTAIN DEATH LOSS (-100) — MATCH
   - ORACLE: BattleGroundAV.h:59 `BG_AV_RES_CAPTAIN = 100`; Stoneheart → Alliance loses
     (cpp:88), Galvangar → Horde loses (cpp:99).
   - OURS: bg_av.rs:22 `RES_CAPTAIN = 100`; `captain_slain` (bg_av.rs:454-456). Wiring
     maps Stoneheart→`captain_slain(Alliance)` (world.rs:45205-45210) and
     Galvangar→`captain_slain(Horde)` (world.rs:45212-45215). Team mapping correct.

6. GENERAL DEATH = INSTANT WIN — MATCH
   - ORACLE: BattleGroundAV.cpp:57-81 Vanndar(11948) killed → `EndBattleGround(HORDE)`;
     Drek'Thar(11946) → `EndBattleGround(ALLIANCE)`.
   - OURS: bg_av.rs:460-467 `general_slain(team)` sets winner = `team.opposite()`,
     ignoring further changes once a winner exists. Wiring: Vanndar→`general_slain(Alliance)`
     (Horde wins) world.rs:45185-45194; Drek'Thar→`general_slain(Horde)` (Alliance wins)
     world.rs:45196-45203. Reinforcement pools untouched (verified by test
     `slaying_a_general_wins_for_the_other_team_at_once`, bg_av.rs:976-993).

7. MINE TICK INTERVAL + REINFORCEMENT PER TICK — MATCH
   - ORACLE: BattleGroundAV.h:28 `BG_AV_MINE_TICK_TIMER = 45 * IN_MILLISECONDS` (45s);
     +1 per tick at BattleGroundAV.cpp:325 `UpdateScore(m_mineOwner[mine], 1)`; strict
     `<` test at cpp:323 (`m_mineTimer[mine] < diff`), timer reset to TICK after firing.
   - OURS: bg_av.rs:29 `MINE_TICK_MS = 45 * 1000`; +1 at bg_av.rs:601-606 with the same
     strict `<` (`tick_timer_ms < diff`) then reset to `MINE_TICK_MS`. Comment at
     bg_av.rs:600 documents the deliberate strict-`<` match.

8. MINE RECLAIM TIMER (20 min) + NEUTRAL REVERT — MATCH
   - ORACLE: BattleGroundAV.h:29 `BG_AV_MINE_RECLAIM_TIMER = 20 * MINUTE * IN_MILLISECONDS`;
     reclaim countdown only while owned, `if timer > diff` else `ChangeMineOwner(NEUTRAL)`
     (cpp:331-334). Reclaim/tick armed on claim (cpp:553-554).
   - OURS: bg_av.rs:32 `MINE_RECLAIM_MS = 20 * 60 * 1000`; bg_av.rs:607-611 same `>`
     guard, reverting to `None` (neutral). Both timers armed on claim at
     `change_mine_owner` bg_av.rs:677-680. Mine ticks only when `owner` is Some
     (bg_av.rs:596-599), matching cpp's `!= NEUTRAL` guard.

9. MINE OWNERSHIP FLIP (kill mine boss) — MATCH
   - ORACLE: BattleGroundAV.cpp:105-114 Irondeep leaders (11657/13078/13079) →
     `ChangeMineOwner(IRONDEEP, killer team)`; Coldtooth leaders (11677/13086/13088) →
     `ChangeMineOwner(COLDTOOTH, killer team)`. Redundant change ignored (cpp:537-538).
   - OURS: world.rs:7432/7435 leader id arrays match; world.rs:45217-45230 routes by
     killer team. `change_mine_owner` ignores a redundant flip (bg_av.rs:672). Mines start
     neutral (bg_av.rs:340).

10. NODE CAPTURE TIMER (4 min) — MATCH
    - ORACLE: BattleGroundAV.h:31 `BG_AV_CAPTIME = 4 * MINUTE * IN_MILLISECONDS`.
    - OURS: bg_av.rs:24 `NODE_CAPTURE_MS = 4 * 60 * 1000`; applied on assault at
      bg_av.rs:546-552, decremented in `update` (bg_av.rs:614-624) with `> diff` guard
      matching cpp:343-346.

11. SNOWFALL FIRST CAPTURE (5 min) — MATCH
    - ORACLE: BattleGroundAV.h:32 `BG_AV_SNOWFALL_FIRSTCAP = 5 * MINUTE * IN_MILLISECONDS`.
    - OURS: bg_av.rs:27 `SNOWFALL_FIRST_CAPTURE_MS = 5 * 60 * 1000`; the longer timer is
      used when the previous owner is neutral (`prev_owner.is_none()`, bg_av.rs:546-550).

12. NODE LAYOUT (towers vs graveyards) + DEFAULT OWNERS — MATCH
    - ORACLE: AVNodeIds (BattleGroundAV.h:206-227): indices 0-6 graveyards (3 ally, 1
      neutral Snowfall at idx 3, 3 horde), indices 7-14 towers (4 ally bunkers, 4 horde
      towers). avNodeDefaults (cpp .h:521-542) sets initial owners; graveyardId==0 marks
      towers (cpp:499).
    - OURS: `AvNode` enum bg_av.rs:36-67 in identical order; `is_tower` = index>=7
      (bg_av.rs:114-116); `initial_owner` (bg_av.rs:121-139) matches: idx0-2+7-10 Alliance,
      idx3 None (Snowfall), idx4-6+11-14 Horde. Verified by test
      `nodes_start_with_their_default_owners` (bg_av.rs:795-802).

13. WIN DETERMINATION (pool empty) — MATCH
    - ORACLE: BattleGroundAV.cpp:281-285 `if (newVal < 1) EndBattleGround(other team)`;
      newVal floored at 0 via `std::max(..,0)` (cpp:275).
    - OURS: saturating_sub floors at 0 (bg_av.rs:408); `new_value == 0` → winner =
      `team.opposite()` (bg_av.rs:415-418). `< 1` and `== 0` equivalent on a u32 floored at
      zero. Finished match ignores further changes (bg_av.rs:405-406, 429, 460-463).

14. END-GAME TALLIES (surviving towers / owned graves / owned mines) — MATCH
    - ORACLE: EndBattleGround (cpp:367-419) uses `m_homeTowersControlled[i]` for surviving-
      tower honor (cpp:386) and owned-grave/mine reputation; KILL_SURVIVING_TOWER=2,
      REP_SURVIVING_TOWER=12, REP_OWNED_GRAVE=12, REP_OWNED_MINE=24, KILL_SURVIVING_CAPTAIN=2,
      REP_SURVIVING_CAPTAIN=125 (.h:69-84).
    - OURS: `surviving_home_towers` / `graves_owned` / `mines_owned` (bg_av.rs:485-520);
      end-bonus constants at world.rs:7460-7467 all match. Tallies exercised by test
      `end_game_tallies_track_surviving_towers_graves_and_mines` (bg_av.rs:756-774).

# Acknowledged divergences
- Idiom: the C++ singleton-on-map `BattleGroundAV` is split into a pure state machine
  (`AlteracValley`) returning an `AvEvent` stream that the `MapTask` (`world.rs`) applies —
  the documented manager→owned-service idiom. World states stored via the map variable
  manager in C++ are broadcast as `WS_AV_SCORE_*` (world.rs:44794-44799). Behavior-
  preserving.
- Idiom: `BG_AV_STATE_SCORE_*` world-state read-modify-write in `UpdateScore` becomes a
  plain `u32` field per team; the `std::max(..,0)` floor becomes `saturating_sub`. Same
  observable score.

# Deferred (tracked)
None in scope. (Honor/reputation/quest-credit rewards ARE wired — see findings 5/6/14 —
not deferred.)

# Ledger & tag discrepancies
None. Every audited item carries a correct `upstream:` tag pointing at the right symbol;
spot-checked tag→value pairs (RES_TOWER, RES_CAPTAIN, MINE_TICK_TIMER, CAPTIME,
SNOWFALL_FIRSTCAP, SCORE_INITIAL_POINTS, SCORE_NEAR_LOSE) all resolve to the cited
defines with matching values.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot symbols in this slice).

# Coverage
- C++ reinforcement-economy symbols in slice: HandleKillPlayer, HandleKillUnit,
  UpdateScore, Update (mine+node loops), ProcessPlayerDestroyedPoint, ChangeMineOwner,
  GetPrematureWinner, plus all BG_AV reinforcement/timer/reward defines — all mapped via
  tags; missing: none.
- Delegated (wow_srp/gtker): none (pure gameplay state, no wire layout in this slice).
- Tests run: none executed (read-only audit); bg_av.rs ships 18 unit tests covering
  initial pool, per-death, tower+captain costs, near-lose-once, pool-empty win,
  general-slain win, node assault/defend/capture, snowfall first-cap, mine
  tick/reclaim/claim, and end-game tallies.

# Counts
Findings: 0 (0 critical / 0 major / 0 minor). Constants verified: 14 groups, all MATCH.
Unported mechanics: 0. Divergences: 0.
