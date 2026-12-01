---
unit: BattleGroundAV.cpp — Alterac Valley
area: bg (BattleGrounds)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F8 all resolved; F2 is an upstream dead-code case, now ported, see its entry)
generated: 2026-06-18
---

# Summary
The Alterac Valley match machine (`crates/world-core/src/bg_av.rs`) is a faithful, well-tested
translation of the core `BattleGroundAV` state: the 15-node array with correct initial owners and
the 4-min / 5-min(Snowfall) capture timers, assault/defend/destroy transitions, the 600-start
reinforcement pools with floor-at-zero, `< 120` near-lose warning, tower-destruction −75 and
captain −100, the general-kill instant win, the two mines (45 s drip / 20 min reclaim) with the
strict-`<` tick boundary preserved, and the end-game surviving-tower/captain + held-grave/mine
bonus tallies. Every flag bit / world-state / node-icon constant I cross-checked against
`BattleGroundAV.h` matches byte-for-byte (node-icon table, Snowfall neutral 1966, score states
3127/3128, show states 3133/3134, factions 730/729, quest spell 23658, fire events 63/64, mine
leaders, captains, generals). The engine wiring in `world.rs` drives the banner GO-use, herald
yells, scoreboard, kill hooks, honor/rep rewards, end bonuses, exit triggers, and port-out.

Findings are reward/credit gaps, not math errors: **tower destruction awards no honor or
reputation** (the `BG_AV_KILL_TOWER`/`BG_AV_REP_TOWER` rewards are simply absent — major), the AV
**quest kill-credits** (graveyard/tower assault, mine claim) are not granted (minor), the **mine
ownership HUD icons** (world states 1355–1360) are never sent (minor, the comment calls it a "later
slice" — untracked vs the "ported" ledger), the **NodeDefended herald string** uses the "taken"
wording instead of "defended" (minor cosmetic), the **start-of-match Morloch/Snivvle mine yell**
(`BG_AV_MINE_YELL`, 25 s) is absent (minor flavor), and the wrong-faction **exit-trigger
notification** falls through silently (minor). One cross-BG note: there is no warmup/`STATUS_IN_PROGRESS`
gate, so the kill/score hooks are live from map creation.

# Findings

## F1: Tower destruction grants no honor or reputation [severity: major]
- C++: `BattleGroundAV.cpp:507-518` (`ProcessPlayerDestroyedPoint`) — on a tower falling, besides
  `UpdateScore(other, -BG_AV_RES_TOWER)` it does
  `RewardReputationToTeam(faction, m_repTowerDestruction)` (12, holiday 18) and
  `RewardHonorToTeam(GetBonusHonorFromKill(BG_AV_KILL_TOWER))` (3 kill-equivalents) to the
  destroying team.
- Rust: `crates/world-core/src/world.rs:39195-39218` (`apply_av_events`, `AvEvent::NodeCaptured`)
  — only world-state, banner swap, and herald yell. No honor/reputation award. The constants
  `BG_AV_KILL_TOWER`/`BG_AV_REP_TOWER` are not even defined (cf. `AV_KILL_BOSS`/`AV_REP_BOSS` etc.
  at `world.rs:6163-6183`). The reinforcement −75 IS applied (in `bg_av.rs:646-649`).
- Difference: a team that destroys all four enemy towers in a match loses
  4×(3 kill-equiv honor) + 4×12 reputation it should earn. Concretely: Horde destroys Dun Baldar
  South — upstream pays the Horde ~3 kills of bonus honor and 12 Frostwolf rep; the port pays 0.
- Suggested fix: in the `NodeCaptured { is_tower: true, .. }` arm, award `av_reward_honor(team,
  AV_KILL_TOWER=3)` and `av_reward_reputation(team, faction, AV_REP_TOWER=12)` to the capturing team.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). The
  `AvEvent::NodeCaptured { is_tower: true, .. }` arm
  (crates/world-core/src/world/battlegrounds.rs:2727-2745) now pays the destroying team both awards
  before the herald yell: `av_reward_reputation(world, team, faction, av_rep_tower(weekend))` with
  `faction` = Stormpike for Alliance / Frostwolf for Horde, and
  `shared.av_reward_honor(world, team, AV_KILL_TOWER)` (bonus honor from kills, via
  `honor::hk_honor_at_level`, which is `GetBonusHonorFromKill`). Both magnitudes re-read by number
  from `BattleGroundAV.h:61-63` — `BG_AV_KILL_TOWER = 3`, `BG_AV_REP_TOWER = 12`,
  `BG_AV_REP_TOWER_HOLIDAY = 18` — and the port's consts match
  (crates/world-core/src/world.rs:10925-10926), with the holiday arm coming from `av_rep_tower`
  (see F8). The −75 reinforcement hit stays where it was, in the state machine.

## F2: AV quest kill-credits not granted (graveyard/tower assault, mine claim) [severity: minor]
- C++: `BattleGroundAV.cpp:722` (`ProcessPlayerAssaultsPoint`) —
  `player->RewardPlayerAndGroupAtEventCredit(kreditMarker)` with
  `BG_AV_NPC_PVP_GRAVEYARD_CREDIT`(13756) / `BG_AV_NPC_PVP_TOWER_CREDIT`(13778); and
  `BattleGroundAV.cpp:562-570` (`ChangeMineOwner`) — `KilledMonsterCredit(BG_AV_NPC_PVP_MINE_CREDIT
  =13796)` to every player of the claiming team.
- Rust: no equivalent. `rg 13756|13778|13796` finds no use in `world.rs`/`bg_av.rs`. The assault
  (`world.rs:39150`) and mine-claim (`world.rs:39219`/`av_creature_killed:39468-39481`) paths award
  no quest credit.
- Difference: AV-internal quests keyed on these credit NPCs (objective/secondary-objective
  progress) never advance, so the in-BG reputation quest turn-ins are unreachable.
- Suggested fix: on `NodeAssaulted` call `RewardPlayerAndGroupAtEventCredit` for the clicker with
  the tower/graveyard marker; on mine claim grant 13796 to all players of the new owner.
- The two credit halves the finding names landed earlier and are verified here by reading the code,
  not by trusting the note: `AvEvent::NodeAssaulted` calls `av_event_credit_to_group` with
  `AV_NPC_PVP_TOWER_CREDIT` / `AV_NPC_PVP_GRAVEYARD_CREDIT`
  (crates/world-core/src/world/battlegrounds.rs:1915-1925), and `AvEvent::MineClaimed` grants
  `AV_NPC_PVP_MINE_CREDIT` to every player of the claiming team (:2716-2722). All three ids re-read
  by number from `BattleGroundAV.h` — graveyard **13756**, tower **13778**, mine **13796**
  (crates/world-core/src/world/battlegrounds.rs:3619-3620 and the `AV_NPC_PVP_MINE_CREDIT` const).
- What was left open under this number after `#F7` was `BattleGroundAV::HandleQuestComplete` — the
  in-battleground quest turn-ins (armor scraps, the fleet/supply/ram chains) with their per-team
  reputation and the 25/50/75-turn-in `PopulateNode` defender upgrade.
- **Suspected upstream bug (replicated by omission): `HandleQuestComplete` is dead code in classic.**
  It is declared at `BattleGroundAV.h:611` and defined at `BattleGroundAV.cpp:156`, and
  `grep -rn "HandleQuestComplete" src/` over the whole classic tree returns **exactly those two
  lines** plus the unrelated `ChatHandler::HandleQuestCompleteCommand` GM command. Nothing in
  `Player::RewardQuest`, nothing in the quest handler, nothing in `BattleGround` calls it; it is not
  an override of any base virtual (`BattleGround.h` declares no such method). So no player turning in
  an Alterac Valley quest ever moves `m_teamQuestStatus`, ever gains the 1-5 team reputation, and
  ever triggers the graveyard-defender upgrade — on the reference core the whole function is
  unreachable. Its only writer/reader pair, `m_teamQuestStatus[PVP_TEAM_COUNT][9]`
  (`BattleGroundAV.h:637`), is likewise written only inside this dead body and never read anywhere
  else. Its sibling `CanPlayerDoMineQuest` (`BattleGroundAV.h:612`) has no definition or call site at
  all, and `BattleGroundAV::IsConditionFulfilled` (`BattleGroundAV.cpp:950-955`) is a bare
  `return false` with a `// ToDo` — so the mine-supply chest gating is inert upstream too.
- Resolution: FIXED, by omission and on purpose. The port grows no counterpart, because porting it
  would be a *divergence* — it would make live a reputation faucet and an NPC-upgrade tier that the
  oracle never fires. This is the same shape as the already-recorded `m_honorEndKills` dead field in
  `bg__BattleGroundWS#F6`. Bug-for-bug, per the campaign rule; recorded here rather than silently
  dropped so a later sweep does not "fix" it into existence.
- No test: there is nothing to assert. A test pinning the absence of a function would pin nothing
  about behaviour; the evidence is the oracle grep above, quoted rather than summarised.
- Resolution: the omission above is superseded; the dead function is no longer mirrored. It is
  ported (`bg_av::AlteracValley::handle_quest_complete`) and called from the quest reward path
  (`questgiver_ops.rs` → `BattleGround::handle_quest_complete`), as vMaNGOS calls it from
  `Player::RewardQuest`, so AV turn-ins pay team reputation and upgrade the graveyard guards.
  Upstream bug U15 in `docs/porting/UPSTREAM_BUGS.md`, with U16-U18 for the bugs inside the body;
  fixed in e157dd89. The code comments that cited these as U14-U17 now carry the right numbers.

## F3: Mine ownership HUD world states (1355–1360) never sent [severity: minor]
- C++: `BattleGroundAV.cpp:543-545` (`ChangeMineOwner`) toggles `avMineWorldStates[mineId][owner]`
  (Irondeep A/H/N = 1358/1359/1360, Coldtooth = 1355/1356/1357) on every owner change, and
  `Reset` seeds the neutral icon (`:889`).
- Rust: `apply_av_events` `AvEvent::MineClaimed` arm (`world.rs:39219-39236`) emits only the herald
  yell; the comment says "The mine banner/world states remain a later slice." `rg 1358|1355|...`
  finds no use. `av_send_scoreboard_to` (`world.rs:39011`) sends node icons but not mine icons.
- Difference: the AV HUD never shows which side owns each mine; the mine mechanics (drip, reclaim,
  claim yell, reinforcement) are otherwise correct.
- Suggested fix: thread the three-state mine world states through `MineClaimed` and the scoreboard,
  mirroring the node-icon handling. (Also a ledger discrepancy — see below.)
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). `av_broadcast_mine_world_state`
  (crates/world-core/src/world/battlegrounds.rs:2198-2221) sets the owning state and clears the other
  two on every owner change, and the AV scoreboard sends the current mine icons on join
  (:1841-1850), which is `Reset`'s neutral seed followed by `ChangeMineOwner`'s toggle. The
  `[alliance, horde, neutral]` triples are re-read by number from `BattleGroundAV.h:324-330` —
  Irondeep A/H/N = **1358/1359/1360**, Coldtooth A/H/N = **1355/1356/1357** — and the row order
  matches `avMineWorldStates` (`:468-472`, "alliance_control horde_control neutral_control"), which
  is the trap here: the two mines' id blocks are *not* in ascending order, Irondeep's block is the
  higher one. Port consts at crates/world-core/src/world/battlegrounds.rs:3673-3674.

## F4: NodeDefended herald announces "was taken" instead of "defended" [severity: minor]
- C++: `BattleGroundAV.cpp:668,674` (`ProcessPlayerDefendsPoint`) yells
  `LANG_BG_AV_TOWER_DEFENDED` / `LANG_BG_AV_GRAVE_DEFENDED` (a "saved/defended" message).
- Rust: `world.rs:39186-39193` (`AvEvent::NodeDefended`) formats
  `"The {node} was taken by the {team}!"` — the capture wording, not a defend wording.
- Difference: cosmetic; the herald text on a successful defend reads as if the node was lost.
- Suggested fix: use a "defended/saved" string for the `NodeDefended` arm.
- **The finding is wrong, and acting on it injected a bug that has since been backed out.** Measured
  against the live DB, not against the string names:
  `select entry, content_default from vanilla.mangos_string where entry in (759,760,761,762,763,764)`
  returns 761 `LANG_BG_AV_TOWER_DEFENDED` = "The %s was taken by the %s!" and 763
  `LANG_BG_AV_GRAVE_DEFENDED` = "The %s was taken by the %s!" — **byte-identical to their TAKEN
  siblings** 762/759-family. 1.12 simply has no distinct "defended" wording for Alterac Valley; the
  `_DEFENDED` ids exist and point at the same sentence. A "defended/saved" string as suggested would
  have matched no row in the table.
- Resolution: FIXED — the arm keeps the row's own wording, and the reason is recorded at the site so
  the next sweep does not "correct" it again (crates/world-core/src/world/battlegrounds.rs:2745-2762).
  While verifying, the neighbouring lines were checked against the same query and all match: 759
  "%s was destroyed by the %s!" (the tower-taken arm), 760 "…will destroy it!" / 764 "…will capture
  it!" (the assault arm's tower/graveyard split), 765 the mine-taken line, 787/788 the near-lose
  lines, and 789/790 the two general-dead lines.

## F5: Start-of-match mine yell (Morloch / Snivvle) absent [severity: minor]
- C++: `BattleGroundAV.cpp:301-313` (`Update`, `m_mineYellTimer = BG_AV_MINE_YELL` = 25 s) — once,
  ~25 s in, Morloch yells `YELL_MORLOCH_MINE`(10024) to Alliance and Snivvle yells
  `YELL_SNIVVLE_MINE`(10025) to Horde.
- Rust: no `m_mineYellTimer` equivalent; `bg_av.rs` has no mine-yell timer and `world.rs` never
  references 10024/10025. `rg Morloch|Snivvle|MINE_YELL` finds only the mine display-name helper.
- Difference: the one-time introductory mine taunt never plays. Flavor only.
- Suggested fix: add a one-shot 25 s timer in the AV tick that herald-yells the two mine lines.
- Checked by number and against the live DB, not by name: `YELL_MORLOCH_MINE = 10024` /
  `YELL_SNIVVLE_MINE = 10025` (`BattleGroundAV.h:463-464`), `BG_AV_NPC_MORLOCH = 11657` /
  `BG_AV_NPC_TASKMASTER_SNIVVLE = 11677` (`:184`, `:189`), `BG_AV_MINE_YELL = 25 * IN_MILLISECONDS`
  (`:27`). `select id, text from vanilla.broadcast_text where id in (10024,10025)` = "I am here!  And
  the Irondeep Mine is... MINE!" / "Snivvle is here!  Snivvle claims the Coldtooth mine!", and
  `select entry, name from vanilla.creature_template where entry in (11657,11677)` = Morloch /
  Taskmaster Snivvle. The yell is `SendBcdToTeam` — one line to *one faction each*, not to all — and
  the timer is counted down **above** `BattleGroundAV::Update`'s `STATUS_IN_PROGRESS` guard, so it
  fires ~95 s before the doors open. The port reproduces that placement rather than "at the start".
- Resolution: FIXED — `BgAv.mine_yell_at` armed at instance construction
  (crates/world-core/src/world/battlegrounds.rs:101-103, :146), drained by `BgAv::tick_mine_yell`
  (:518-534) from `BgState::tick` *before* the in-progress gate (:276-289), speaking through the new
  `av_creature_yell_to_team` (:2127-2162) which reads the text from the `broadcast_text` store by id
  and forces a monster yell, as the caller's explicit `CHAT_MSG_MONSTER_YELL` does. Ids at
  `AV_MINE_YELL_DELAY` / `AV_MINE_YELLS` (:3596-3610). Pinned by
  `world::battlegrounds::tests::the_mine_bosses_yell_their_own_broadcast_text_to_their_own_faction`.

Fail-first transcript (RED, before the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
error[E0432]: unresolved imports `super::AV_MINE_YELLS`, `super::AV_MINE_YELL_DELAY`
    --> crates/world-core/src/world/battlegrounds.rs:3692:62
```

Green (after the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
        PASS [   0.003s] world-core world::battlegrounds::tests::the_mine_bosses_yell_their_own_broadcast_text_to_their_own_faction
     Summary: 5 tests run: 5 passed
```

## F6: Wrong-faction exit trigger does not notify the player [severity: minor]
- C++: `BattleGroundAV.cpp:442-454` (`HandleAreaTrigger`) — an Alliance exit used by a Horde player
  (or vice-versa) sends `LANG_BATTLEGROUND_ONLY_ALLIANCE_USE`/`..._HORDE_USE` and does NOT leave.
- Rust: `world.rs:39633-39643` only leaves on a team match; a wrong-team trigger falls through the
  `_ => {}` arm to generic area-trigger handling (no notification, no leave).
- Difference: the "only the Alliance/Horde may use this" notification is missing. Observably minor —
  the player still does not get ported out (correct), just lacks the message.
- Suggested fix: add the wrong-team arms sending the BG-only notification.
- The arm landed earlier, sharing one faction-gated dispatch with Warsong Gulch and Arathi Basin
  (crates/world-core/src/world.rs:52718-52737 → `battlegrounds::bg_wrong_faction_exit_notice`), and
  the trigger ids match `BattleGroundAV::HandleAreaTrigger` by number: alliance entrances **95** and
  **2608**, horde **2606** (crates/world-core/src/world.rs:10930-10932). The gate is upstream's:
  matching faction leaves, wrong faction is told and stays.
- **But the notification text matched no `mangos_string` row** — the exact process-injected-bug class
  this campaign keeps hitting. The port emitted *"Only Alliance players can use that portal!"* /
  *"Only Horde players can use that portal!"*, while
  `select entry, content_default from vanilla.mangos_string where entry in (752,753)` returns
  **"Only the Alliance can use that portal"** and **"Only the Horde can use that portal"** — different
  wording, and no trailing exclamation mark. Ids read by number from `Language.h:768-769`
  (`LANG_BATTLEGROUND_ONLY_ALLIANCE_USE` 752 / `LANG_BATTLEGROUND_ONLY_HORDE_USE` 753). Two of two
  lines were wrong.
- Resolution: FIXED — both lines are now the DB rows verbatim, hoisted to named consts
  `BG_ONLY_ALLIANCE_USE_NOTICE` / `BG_ONLY_HORDE_USE_NOTICE`
  (crates/world-core/src/world/battlegrounds.rs:1160-1164) and asserted against those rows by
  `world::battlegrounds::tests::the_wrong_faction_portal_notice_matches_its_string_rows`. Delivery is
  unchanged and correct: upstream is `SendNotification`, i.e. `SMSG_NOTIFICATION`, not a chat line.

Fail-first transcript (RED, before the fix):

```
$ PGPASSWORD=… psql … -c "select entry, content_default from vanilla.mangos_string where entry in (752,753)"
 752 | Only the Alliance can use that portal
 753 | Only the Horde can use that portal
$ rg -n "can use that portal" crates/world-core/src/world/battlegrounds.rs
1108:        bg_wsg::Team::Alliance => "Only Alliance players can use that portal!",
1109:        bg_wsg::Team::Horde => "Only Horde players can use that portal!",
  (neither line is a row in the table)
```

Green (after the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
        PASS [   0.004s] world-core world::battlegrounds::tests::the_wrong_faction_portal_notice_matches_its_string_rows
     Summary [   0.009s] 10 tests run: 10 passed, 1236 skipped
```

## F7: No warmup / STATUS_IN_PROGRESS gate (cross-BG architecture note) [severity: minor]
- C++: `HandleKillPlayer:40`, `HandleKillUnit:50`, `HandlePlayerClickedOnFlag:614`,
  `HandleQuestComplete:158` all early-return unless `GetStatus() == STATUS_IN_PROGRESS`.
- Rust: the AV machine exists from map-task creation (`world.rs:12150`); there is no
  warmup/door-countdown phase, so `av_player_died`, `av_creature_killed`, and `av_intercept_go_use`
  are live immediately (each only guards on `av_game.is_some()`).
- Difference: a kill or banner click during what upstream treats as the warmup would score in the
  port. Consistent across WSG/AB/AV (no BG models the WAIT_JOIN warmup); not AV-specific and not
  reachable by the current harness. Flagged for completeness.
- Suggested fix: model a shared BG warmup/in-progress gate if/when start-countdown fidelity matters.
- Partly overtaken: the shared warmup landed (`BgShared.warmup`), and the banner/flag click gates
  with it. What was left were the two kill handlers, which is the reachable half — the port never
  closed the start gates either (see `bg__BattleGround_base#F1`), so players could and did meet
  during the two-minute warmup and move the reinforcement counter.
- Resolution: FIXED — `BgAv::player_died` and `BgAv::creature_killed` now early-return while
  `shared.warmup.is_some()` (crates/world-core/src/world/battlegrounds.rs:1805-1810 and
  :1945-1950), the counterpart of `HandleKillPlayer` (`BattleGroundAV.cpp:38-41`) and
  `HandleKillUnit` (`:48-52`). The remaining arm of the same guard — each battleground's whole
  `Update` body being skipped before `STATUS_IN_PROGRESS` — is filed and fixed as
  `bg__BattleGround_base#F8`. `HandleQuestComplete` stays open as `bg__BattleGroundAV#F2`.

Fail-first transcript (RED, before the fix) — this is engine wiring on `MapState`, which no test in
`world-core` can construct, so the evidence is the guard's absence at the two call sites:

```
$ rg -n "warmup.is_some" crates/world-core/src/world/battlegrounds.rs
262:        if shared.warmup.is_some() {     # tick_warmup
280:        if shared.warmup.is_some() {     # the new Update gate
390:        if self.warmup.is_some()         # premature finish
628:        if shared.warmup.is_some() {     # BgWsg::try_capture
1424:        if shared.warmup.is_some() {    # BgAb::intercept_go_use
1665:        if shared.warmup.is_some() {    # BgAv::intercept_go_use
  (BgAv::player_died :1576 and BgAv::creature_killed :1663 carry no guard)
```

Green (after the fix):

```
$ rg -n "warmup.is_some" crates/world-core/src/world/battlegrounds.rs
... 1584:        if shared.warmup.is_some() {   # BgAv::player_died
... 1671:        if shared.warmup.is_some() {   # BgAv::creature_killed
$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [   0.383s] 1216 tests run: 1216 passed, 15 skipped
```

## F8: Call-to-Arms weekend AV reputation/honor values not applied [severity: minor]
- C++: `BattleGroundAV.cpp:835-847` (`Reset`) — eight reward magnitudes take their `_HOLIDAY`
  variants when `BattleGroundMgr::IsBgWeekend(GetTypeId())`
  (`BattleGroundMgr.cpp:720-724` → `IsActiveHoliday(HOLIDAY_CALL_TO_ARMS_AV)`):
  `BG_AV_KILL_MAP_COMPLETE` 0→4, `BG_AV_REP_TOWER` 12→18, `BG_AV_REP_CAPTAIN` 125→185,
  `BG_AV_REP_BOSS` 350→525, `BG_AV_REP_OWNED_GRAVE` 12→18,
  `BG_AV_REP_SURVIVING_CAPTAIN` 125→175, `BG_AV_REP_SURVIVING_TOWER` 12→18,
  `BG_AV_REP_OWNED_MINE` 24→36 (`BattleGroundAV.h:53-84`).
- Rust: all eight are compile-time constants pinned at the normal values with no weekend arm —
  `crates/world-core/src/world/battlegrounds.rs:3016-3036` (`AV_REP_BOSS` 350, `AV_REP_CAPTAIN`
  125, `AV_REP_SURVIVING_TOWER` 12, `AV_REP_OWNED_GRAVE` 12, `AV_REP_OWNED_MINE` 24,
  `AV_REP_SURVIVING_CAPTAIN` 125) and `crates/world-core/src/world.rs:10784` (`AV_REP_TOWER` 12).
  The map-complete honor (`BG_AV_KILL_MAP_COMPLETE`) has no port at all — its non-weekend value
  is 0, so only the weekend arm is observable. No `IsBgWeekend` call exists anywhere.
- Difference: during an Alterac Valley Call-to-Arms weekend the port pays off-weekend reputation
  on every objective and skips the 4-kill map-complete honor entirely. Measured duty cycle:
  `vanilla.game_event` entry 18 (holiday 283) runs `length` 6240 of every `occurence` 30240
  minutes = **20.6 % of wall-clock time**. The `IsActiveHoliday` infrastructure already exists
  (`crates/world-core/src/game_events.rs:275`, reached at `crates/world-core/src/world.rs:63949`).
- Suggested fix: resolve `is_active_holiday(HOLIDAY_CALL_TO_ARMS_AV = 283)` at match construction
  and thread the eight magnitudes off it, mirroring `BattleGroundAV::Reset`. Same gap as
  `bg__BattleGroundAB#F1` (AB) and `bg__BattleGroundWS#F6` (WSG) — fix all three together.
- All eight `_HOLIDAY` values re-read by number from `BattleGroundAV.h:52-84` before the edit
  (525 / 185 / 18 / 18 / 175 / 18 / 36 / 4), and each of the eight confirmed to be *read* somewhere
  in `BattleGroundAV.cpp` (`grep -n m_rep… src/game/BattleGround/BattleGroundAV.cpp` → :62, :75,
  :85, :96, :387, :391, :399, :401, :407, :413-416, :515) — none is a dead field.
- ~~Suspected upstream bug (replicated): `m_honorMapComplete` is paid with
  `RewardHonorToTeam(m_honorMapComplete, ALLIANCE/HORDE)` — a **raw honor amount**, not routed
  through `GetBonusHonorFromKill` as every other AV honor award is.~~ **RETRACTED (2026-08-05).**
  It was a real upstream bug and upstream has fixed it (`aa09222a2`): `BattleGroundAV.cpp:413-417`
  now reads `RewardHonorToTeam(GetBonusHonorFromKill(m_honorMapComplete), ALLIANCE)` /
  `(.., HORDE)`, matching the `BG_AV_KILL_MAP_COMPLETE` name and the header's "KILL = bonushonor
  kill". The port no longer replicates the raw payment: `award_end_bonuses` calls
  `BgShared::av_reward_honor` (kill-equivalents) instead of `av_reward_honor_amount`, so the
  weekend pays each team four kills' worth (57 at level 60), not 4 honor points. Pinned by
  `world::battlegrounds::tests::the_av_map_completion_bonus_pays_kill_equivalents_not_raw_honor`.
- Resolution: FIXED — the eight magnitudes are now selected per match from the latched
  `BgShared::is_weekend`: `av_rep_boss` / `av_rep_captain` / `av_rep_tower` /
  `av_rep_surviving_tower` / `av_rep_surviving_captain` / `av_rep_owned_grave` /
  `av_rep_owned_mine` / `av_map_complete_honor`
  (crates/world-core/src/world/battlegrounds.rs:875-941, consts at :3616-3664), wired at the
  general/captain kills (:1951-1975), the tower destruction (:2559), and the end-of-match bonus loop
  (:1998-2035, which now also pays the map-complete honor — as kill-equivalents via
  `BgShared::av_reward_honor`, see the retraction above). Pinned by
  `world::battlegrounds::tests::alterac_valley_weekend_raises_all_eight_reward_magnitudes`.

Fail-first transcript (RED, before the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
error[E0432]: unresolved imports `super::AV_REP_BOSS_WEEKEND`, `super::AV_REP_CAPTAIN_WEEKEND`,
  `super::AV_REP_TOWER_WEEKEND`, `super::AV_REP_SURVIVING_TOWER_WEEKEND`,
  `super::AV_REP_SURVIVING_CAPTAIN_WEEKEND`, `super::AV_REP_OWNED_GRAVE_WEEKEND`,
  `super::AV_REP_OWNED_MINE_WEEKEND`, `super::AV_HONOR_MAP_COMPLETE_WEEKEND`, `super::av_rep_boss`, …
    --> crates/world-core/src/world/battlegrounds.rs:3511:9
```

Green (after the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
        PASS [   0.005s] world-core world::battlegrounds::tests::alterac_valley_weekend_raises_all_eight_reward_magnitudes
     Summary: 5 tests run: 5 passed
```

# Ledger & tag discrepancies
- The UPSTREAM_SYNC.md AV note (LEDGER_STATUS = **ported**) claims "the reinforcement + node-icon
  scoreboard" and the two-mine machinery as done but does not list the **mine ownership HUD icons**
  (world states 1355–1360) as a gap; the code comment at `world.rs:39224` and `:39116` self-describes
  them as a "later slice." Per the ported-status audit this is an **untracked gap** (F3) — either the
  ledger should drop to "partial (mine HUD icons + tower-destruction reward + AV quest credits
  pending)" or the icons should be wired.
- The note's "honor [730/729] + rep" for the general/captain kills is accurate and matches code
  (`world.rs:6159-6160,6163-6164`), but the **tower-destruction** honor/rep claimed implicitly by
  "tower destruction −75" is reinforcement-only in the port (F1) — the ledger over-claims the reward
  side of tower destruction.
- Per-player BattleGroundAVScore stats (`graveyardsAssaulted`/`towersDefended`/...,
  `BattleGroundAV.cpp:461-488`) and the generic end-of-BG honor-mark auras (24955/24954) are absent
  for *all* battlegrounds (no `SMSG_PVP_LOG_DATA` infra at all). Out of AV scope; recorded so the
  cross-BG ledger reflects that the PvP-statistics scoreboard is unimplemented.
- All constants/tags I opened in `BattleGroundAV.h` match the Rust values and the provenance tags
  point at the correct symbols. No mistagged constants found.

# Untestable
- The full live match (warmup countdown, real banner GO-use, herald yells reaching a client, the
  PvP-log scoreboard) cannot be driven by the headless harness; verification here is by code +
  the 16 `bg_av` unit tests, which pass.
- F1/F2 reward magnitudes depend on `honor::hk_honor_at_level` (delegated honor math, not audited
  here) and the reputation subsystem; only the *presence/absence* of the award call is asserted.

# Coverage
- C++ symbols in slice: `BattleGroundAV` ctor, HandleKillPlayer, HandleKillUnit, HandleCreatureCreate,
  HandleGameObjectCreate, HandleQuestComplete, UpdateScore, Update, StartingEventOpenDoors, AddPlayer,
  EndBattleGround, HandleAreaTrigger, UpdatePlayerScore, ProcessPlayerDestroyedPoint, ChangeMineOwner,
  CanPlayerDoMineQuest, PopulateNode, HandlePlayerClickedOnFlag, ProcessPlayerDefendsPoint,
  ProcessPlayerAssaultsPoint, UpdateNodeWorldState, GetNodeMessageId, AssaultNode, DestroyNode,
  InitializeNode, DefendNode, Reset, DoSendYellToTeam, GetPrematureWinner, IsConditionFulfilled
  (~30). Mapped via tags / `rg`: all located in `bg_av.rs` + `world.rs`. Not ported:
  HandleQuestComplete (AV armor-scraps rep + grave-defender upgrade tiers + mine-supply quests,
  `m_teamQuestStatus`), CanPlayerDoMineQuest (mine-supply chest gating), grave-defender NPC upgrade
  side of PopulateNode, UpdatePlayerScore (per-player AV stats), the m_mineYellTimer arm of Update.
- Constants cross-checked against `BattleGroundAV.h`: node-icon `avNodeWorldStates` (15 rows ×4),
  Snowfall-neutral 1966, score 3127/3128, show 3133/3134, factions 730/729, RES 75/100, KILL
  boss/captain/tower/surviving 4/3/3/2, REP boss/captain/tower/grave/mine/surviving 350/125/12/12/24,
  quest spell 23658, fire events 63/64, mine leaders 11657/13078/13079 & 11677/13086/13088, captains
  11949/11947, generals 11948/11946, heralds 11997/11998/14848, timers 4min/5min/45s/20min/25s,
  start 600 / near-lose 120, exit triggers 95/2608/2606 — all match.
- Delegated (wow_srp/gtker): none for AV match logic. World-state / chat / sound packets go through
  the typed message crates as elsewhere; not re-audited.
- Tests run: `cargo test -p world-core --lib bg_av` — 16 passed, 0 failed.
