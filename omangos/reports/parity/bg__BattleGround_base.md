---
unit: BattleGround.cpp — base BG state machine
area: bg (BattleGrounds)
slice: BattleGround.cpp (1973 lines) + BattleGround.h — shared base class only
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e (upstream oracle; CPP_ROOT HEAD confirmed at this SHA)
status: PARTIAL (F1, F3-F9 resolved; F2 deliberately NOT taken — flagged a regression risk, see its entry)
generated: 2026-06-18
---

# Summary
The OMaNGOS battleground port faithfully implements the per-BG *content* (flag/node
mechanics, world-state scoreboards, the honor/reputation reward arithmetic, graveyard
relinking, banner objects, captain/general kills), and its constants — honor kill-equivalents,
reputation amounts, faction ids, sound ids, world-state field numbers — match
`BattleGround.h`/`BattleGroundAV.h`/`.../AB.h`/`.../WS.h` byte-for-byte where I spot-checked
them. However, the *shared base-class machinery* of `BattleGround.cpp` that this unit is
charged with is **substantially absent or only partially present**, and the port has no
single shared base type: the lifecycle is woven directly into the per-BG handlers in
`world.rs`, each carrying its own copy of the end/port-out logic.

Five base-class behaviours that the C++ runs for *every* battleground are not ported:
(1) the **start-delay state machine** (`BG_STARTING_EVENT` 2-min/1-min/30s/15s countdown,
the door close/open, the begin announcement + `SOUND_BG_START`); (2) **AFK/deserter +
offline removal** (`AT_LOGIN_ADD_BG_DESERTER`, `m_offlineQueue`, `MAX_OFFLINE_TIME`);
(3) the **per-player score model + `SMSG_PVP_LOG_DATA` scoreboard** (`UpdatePlayerScore`,
`BuildPvpLogDataPacket`, `HandleKillPlayer`); (4) **`RewardMark` / `RewardQuestComplete`** —
the WSG/AV/AB mark-item spells and the WS/AV final quest-credit spells (AV's `23658` is the
sole one ported); (5) **premature-finish balance** (`GetPrematureWinner`, the under-min
countdown + warnings). These are real player-observable gaps. The honor/rep on capture/win
and graveyard ownership — the parts KNOWN claims — are present and correct.

Because LEDGER_STATUS is `ported` and KNOWN says "Missing — owners: nothing material", the
completeness claim itself is under audit, and these gaps are untracked findings, not
deferrals.

# Findings

## F1: Start-delay countdown state machine is absent [severity: major]
- C++: `BattleGround.cpp:355-432` (`BattleGround::Update`, the STARTING SYSTEM block) +
  ctor `:247-255` — `m_startDelayTimes`/`m_startMessageIds` drive a four-stage countdown:
  `BG_START_DELAY_2M` (close doors, send `LANG_BG_WS_START_TWO_MINUTES`/equivalent),
  `_1M` (`LANG_BG_WS_START_ONE_MINUTE`), `_30S` (`..._HALF_MINUTE`), then at expiry
  `StartingEventOpenDoors`, `SetStatus(STATUS_IN_PROGRESS)`, `SendMessageToAll(..._HAS_BEGUN)`,
  `PlaySoundToAll(SOUND_BG_START)`, and the `LANG_BG_STARTED_ANNOUNCE_WORLD` world text.
  A `STATUS_WAIT_JOIN` valid-start-position teleport (`:355-378`) also fires here.
- Rust: MISSING. `crates/world-core/src/world.rs:12136` initialises `bg_game` only when the
  map is a WSG instance, and the WSG/AB/AV games (`bg_wsg.rs:142`, `bg_ab.rs`, `bg_av.rs`)
  have no status field, no door state, and no start timer. `WarsongGulch::new()` produces a
  match already live. Searched: `rg "upstream:.*StartingEvent|BG_START_DELAY|preparation|
  SOUND_BG_START|HAS_BEGUN"` → no hits. The doors-closed gate period and all four start
  announcements never reach the client.
- Difference: a player teleported into a fresh BG can move and score immediately; the C++
  holds them behind closed doors for 1-2 minutes with on-screen "begins in N" warnings and
  the start klaxon. Concrete: enter WSG, grab the enemy flag at t=0 — the Rust port permits
  it; the C++ has the doors shut for `BG_START_DELAY_2M`.
- Suggested fix: add a shared start-delay phase (status + remaining-delay timer) to the BG
  runtime, ticked in the map update, firing the four `BG_STARTING_EVENT` announcements and the
  door open/close before flipping to in-progress.
- Overtaken in part: the warmup, the announcement schedule (with the two-minute message correctly
  suppressed) and the in-progress flip all landed earlier. Three items were left, and reading the
  oracle for them turned up a **fourth, more serious one**:
  - `StartingEventCloseDoors` is an *empty base virtual* with no override in classic
    (`grep -rn StartingEventCloseDoors src/` → `BattleGround.h:271` `{}` and the one call site).
    Nothing closes the doors because they are spawned closed; only the *opening* was unported.
  - **The gates were never opened.** Every gameobject the port spawns starts at
    `state: 1` (`GO_STATE_READY`, closed — `crates/world-core/src/entities/creature_stats.rs:1023`),
    `select … from vanilla.gameobject_addon where guid in (…)` returns 0 rows for all ten door
    spawns, and nothing in the port ever opened them: the ten `gameobject_battleground` rows with
    `event1 = 254` (`BG_EVENT_DOOR`) — 6 on map 489, 2 on 529, 2 on 30 — sat closed for the whole
    match. A real client is walled into the start pen for the entire battleground.
  - `PlaySoundToAll(SOUND_BG_START)`, id 3439 by number at `BattleGround.h:54`, was never played.
  - The `STATUS_WAIT_JOIN` start-position sweep (`BattleGround.cpp:355-377`) was absent;
    `battleground_template.startmaxdist` is 75 / 75 / 100 (live DB), i.e. **not** disabled, so the
    sweep is live upstream for all three battlegrounds.
- Resolution: FIXED — `tick_warmup` now runs the once-a-second start-pen sweep
  (`bg_return_strays_to_start`, crates/world-core/src/world/battlegrounds.rs:1034-1065, distances
  against `bg_start_max_dist` / `bg_team_start_loc`, :982-1032) and, at zero, opens every gate
  (`bg_open_start_doors`, :1067-1084 → `MapState::change_door`, upstream's
  `UseDoorOrButton(RESPAWN_ONE_DAY)`) and plays `SOUND_BG_START`
  (crates/world-core/src/world/battlegrounds.rs:346-372; consts `SOUND_BG_START` /
  `BG_DOOR_ENTRIES` / `BG_DOOR_OPEN_SECS` / `BG_START_POSITION_CHECK` at :3406-3424). Pinned by
  `world::battlegrounds::tests::the_start_gates_open_on_a_fanfare_from_a_pinned_door_set` and
  `…::the_start_pen_keeps_each_team_at_its_own_world_safe_loc`.
  `LANG_BG_STARTED_ANNOUNCE_WORLD` stays unported on purpose: it is gated on
  `CONFIG_BOOL_BATTLEGROUND_QUEUE_ANNOUNCER_START`, which defaults false (`World.cpp:717`).

Fail-first transcript (RED, before the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
error[E0432]: unresolved imports `super::BG_DOOR_ENTRIES`, `super::BgStartPhase`,
  `super::SOUND_BG_START`, `super::bg_start_max_dist`, `super::bg_start_message`,
  `super::bg_team_start_loc`
    --> crates/world-core/src/world/battlegrounds.rs:3844:29
```

Green (after the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [   0.383s] 1216 tests run: 1216 passed, 15 skipped
```

## F2: AFK / deserter / offline-player removal not ported [severity: major]
- C++: `BattleGround.cpp:293-311` (offline queue: after `MAX_OFFLINE_TIME` a logged-out
  player is `RemovePlayerAtLeave`'d and flagged `AT_LOGIN_ADD_BG_DESERTER`),
  `:1323-1334` (`EventPlayerLoggedOut` pushes to `m_offlineQueue` + drops the flag on
  in-progress), `:1298-1316` (`EventPlayerLoggedIn` clears it), `:1231-1232` (`AddPlayer`
  clears the AFK flag).
- Rust: MISSING. `rg "deserter|AT_LOGIN_ADD_BG_DESERTER|MAX_OFFLINE|offlineRemove|EventPlayerLoggedOut"`
  across `world.rs`/`bg_*.rs` → no hits. There is no offline-removal timer, no deserter
  debuff at next login, and no on-logout flag-drop path for a carrier.
- Difference: a player can queue, enter, and immediately log out with no deserter penalty;
  a flag carrier who logs out does not drop the flag. The C++ penalises desertion and
  reclaims the carried flag.
- Suggested fix: track per-player offline-remove deadlines in the BG runtime; on expiry
  remove + persist the `at_login` deserter bit; drop the carried flag in the logout handler.
- **NOT taken in the 2026-08-02 pass, by explicit dispatch instruction: regression risk.** Two notes
  for whoever does take it, from reading the oracle while nearby. (a) The carried-flag half is
  already done and should be struck from this finding's scope: the map-side departure path calls
  `BgWsg::player_left` (crates/world-core/src/world.rs:62977 →
  crates/world-core/src/world/battlegrounds.rs:726), so a carrier who logs out or disconnects no
  longer strands the flag. (b) What is left is *only* the offline-removal timer, and it is not a
  second deserter cast: upstream's is `MAX_OFFLINE_TIME` (5 minutes of being logged out while the
  match runs) after which `RemovePlayerAtLeave` fires and the character is flagged
  `AT_LOGIN_ADD_BG_DESERTER` — a persisted at-login bit, applied on the *next* login. The port
  already casts 26013 on the exit-portal leave
  (crates/world-core/src/world/battlegrounds.rs:1467-1484); adding a naive "deserter on logout" on
  top would double-punish. No `- Resolution:` bullet here on purpose — this finding stays open.
- Status 2026-08-03: **HELD WITH CAUSE — the bot-hazard analysis says do not land this yet, and the
  reason compounds with `bg__BattleGroundQueue#F7`, which just landed.**
  `step_bot_lifecycle` (`crates/playerbot/src/random_mgr/process.rs:118-164`) logs bots out on two
  triggers, **neither of which knows the bot is inside a battleground**: the per-bot `add_expired` TTL,
  and `force_logout = !bots_allowed_in_world`. The second is a MASS event — it drains the entire bot
  population the moment the last real player goes offline. The BG map task stays loaded for the
  30-minute empty grace, so this finding's 300-second timer would still fire and stamp
  `at_login |= 0x80` on every bot that was inside. Up to 80 in one AV, against a measured level-51+
  population of 790.
  **The specific block is not live TODAY, and that is the trap**: `battleground_deserter` is consulted
  only from the session path (`bin/vanilla-world/src/server.rs:1388`); the registry's `bg::BgRequest::Join`
  arm has no deserter check, so `dispatch_bg_join` bypasses it. That bypass is itself an unfiled parity
  gap — filed as `#F11` — and the day someone moves the gate into the registry join arm where it
  belongs, the loop becomes live: the manager logs bots out of a BG, they get the deserter debuff, they
  cannot fill the next BG, and `fill_bg_queues` keeps dispatching them while the real player's bracket
  never fills. `#F7` makes it worse by design, since far more bots are now inside running battlegrounds
  at any instant.
  **Prerequisite before this can land:** the bot manager must exempt a bot inside a battleground from
  `add_expired`/`force_logout`, or the offline-removal timer must skip server-side bots. That is
  `crates/playerbot/**`.
- Scope note, independent of the hazard: `#F2` and `#F10` are ONE feature and a large one — an offline
  roster with 300 s deadlines on the BG map, the `RemovePlayer` vs `RemovePlayerAtLeave` split, the
  `at_login` bit plus its read/clear/cast at next login, rejoin-the-same-match on relog (which needs
  `bg_entry_point` persisted, and `entities.rs:319-324` documents that it deliberately is not, with no
  column in the 1.12 classic-db `characters` schema), and registry-side accounting so the held slot is
  not handed away by the top-up `#F7` just widened. Landing part of it would leave `world.rs` and
  `battlegrounds.rs` half-applied.
- Resolution: fixed, together with `#F10` and `#F11` as the one feature they are. The registry now
  keeps a `bg_offline` roster: armed on logout, cleared on login (upstream's `EventPlayerLoggedIn`),
  drained on the battleground tick by `bg::drain_expired_offline_holds`, torn down at
  `BattlegroundEnded + TIME_TO_AUTOREMOVE` and dropped outright on instance unload. Expiry casts the
  at-login deserter bit, paid at the NEXT login in `MapState::enter` and cleared there — not a cast at
  logout, which would have double-punished on top of the exit-portal 26013 the port already casts.
  `AT_LOGIN_ADD_BG_DESERTER` = **0x80**, checked by number against `Player.h:507`.
- **No migration, and none is needed** — which contradicts this finding's own scope note. `at_login_flags`
  already exists on `vanilla.character` (singular, not `characters`), and the rejoin-on-relog half needs
  no `character_battleground_data` table either: no `areatrigger_teleport` row targets maps 30/489/529,
  so `resolve_relog_relocation` finds no entrance trigger and returns the saved position unchanged. A
  relogging participant already lands on the same map AND the same instance id, because
  `character.instance` is persisted (`fields.rs:63`, `load.rs:389`). The claim at `entities.rs:319-324`
  that `bg_entry_point` and `instance_id` are both "never persisted" is half wrong: `instance_id` is.
- The prerequisite this finding was held on was FIRST closed by the second arm of its own OR — the
  offline hold skipping server-side bots (`!entry.is_bot`) rather than a bot-manager exemption. **That
  was the wrong arm and it is being reverted; see the correction below.**
- **CORRECTION 2026-08-03, maintainer decision.** The carve-out was justified in this report's first
  draft on the grounds that "the default-build reference has no server-side bots, so there is no
  behaviour to diverge from". That reasoning does not hold, on two counts the maintainer named:
  (1) this port's own bots sit behind a default-ON `playerbots` feature, which is the same shape as
  `#ifdef ENABLE_PLAYERBOTS` — a flag does not make the behaviour unported; and (2) the port's bot
  subsystem explicitly TRACKS the playerbot manager as an upstream — `step_bot_lifecycle` carries
  `upstream: RandomPlayerbotMgr.cpp:1891+`. Deviating from it is therefore a divergence from a
  reference this port follows, whatever the flag state.
  Verified against that reference: `RandomPlayerbotMgr::ProcessBot(uint32)` — the LOGOUT path — has no
  `InBattleGround()` guard at all. It delays two minutes for a grouped bot, and even that delay is
  skipped when `botsAllowedInWorld` is false, which is exactly the mass-drain case. So the composed
  reference behaviour is: bots ARE logged out of battlegrounds and ARE stamped.
  (Note the reference checkout's `src/modules/PlayerBots` is a maintainer-vendored copy, not part of CMaNGOS
  classic — it is a reference for the bot subsystem specifically, not for the core.)
- **Resolution of the correction: faithful, plus the guard ported where it belongs.** Two changes,
  tracked as `#F15`: drop `!entry.is_bot` so a bot that leaves a battleground takes the hold and the
  deserter bit exactly as a player does, AND give `step_bot_lifecycle` the `InBattleGround()` arm that
  `ProcessBot(Player*)` has at `RandomPlayerbotMgr.cpp:2295`, so a bot inside a running battleground is
  not logged out in the first place. With the guard in front, the hold never arms for a bot on the
  mass-drain path, and dropping the exemption costs nothing; a bot that leaves by any OTHER route
  (disconnect, operator command, shutdown) is then treated exactly like a player.
  This is deliberately NOT bug-for-bug: `:2295` governs teleport/randomize upstream, not logout, so
  giving the logout path the same guard is an improvement on the reference rather than a transcription
  of it. Recorded as the maintainer's explicit call, and noted here so it is not mistaken for a slip.
  A bot therefore lingers in an emptied battleground only until the match ends on its own timer — a
  bounded wait, not the indefinite one the first draft feared.
- Resolution: the guard that is "NOT bug-for-bug" above fixes an upstream bug and is now filed as
  one: U127 in `docs/porting/UPSTREAM_BUGS.md` (A bot in a battleground is logged out or evicted
  mid-match), filed in 5eb335aa; the code is `#F15`/`#F16`'s. No code change in this pass.
- Upstream bug replicated, not fixed: `BattleGround::Update`'s offline block pops `m_offlineQueue`
  only inside the `itr != m_players.end()` branch, so a guid that left `m_players` by another path
  becomes a permanent stale head and blocks every later entry. `drain_expired_offline_holds` avoids
  the stall but reproduces the observable consequence — such a player is never flagged — via
  `roster_until`.
- Resolution: the stall is not replicated, and the "never flagged" half is correct, not a bug. The
  port keeps no head-of-queue scan: `drain_expired_offline_holds` (`bg.rs`) drains every due hold at
  once, so a guid that left the roster cannot block a later one (pinned by
  `a_participant_offline_past_five_minutes_is_removed_and_flagged`, which drains two holds in one
  pass). A participant who is no longer on the roster is not a deserter, so not flagging him is
  right. Upstream bug filed in `docs/porting/UPSTREAM_BUGS.md` (A participant who leaves the roster
  while offline stalls the offline queue). No code change.
- RED: neutering `drain_expired_offline_holds` to its unfixed state fails
  `a_participant_offline_past_five_minutes_is_removed_and_flagged` (`left: []`, `right: [ObjectGuid(2),
  ObjectGuid(1)]`) and `a_hold_outlived_by_its_match_is_dropped_without_a_deserter_flag`, while
  `a_participant_offline_under_five_minutes_keeps_their_slot` correctly stays green — it pins the half
  that was already true. `the_offline_hold_lasts_five_minutes_and_the_end_linger_two` has NO obtainable
  RED and this is stated rather than faked: it pins `MAX_OFFLINE_TIME`/`TIME_TO_AUTOREMOVE` by number
  and neither constant existed before. 3916 tests.
- Dead code woken, named: `leave_battleground`'s 26013 cast on bots is now consequential — it fired
  before and nothing downstream consumed it, and `#F11`'s gate now refuses a debuffed bot for 15
  minutes. And `Player.at_login_flags` is now read on the map for the first time; measured zero live
  rows carry 0x80 (all 21,812 characters are `32`), so nothing latent detonates on first boot.
- Deliberately NOT done, named rather than half-built: **`bg_entry_point` is still not persisted**, so a
  participant who relogs into their held match and later walks the exit portal ports to their home bind
  rather than their pre-queue spot. That is upstream's own error fallback (`TeleportToBGEntryPoint`), so
  it is not broken — but this change makes it reachable for the first time. Filed as `#F12`.

## F3: No per-player score model or SMSG_PVP_LOG_DATA scoreboard [severity: major]
- C++: `BattleGround.cpp:1401-1432` (`UpdatePlayerScore`: killing-blows/deaths/honorable-
  kills/bonus-honor per player), `:1828-1852` (`HandleKillPlayer`: +1 death to victim, +1
  KB/HK to killer, +1 HK to each nearby same-team player at group-reward distance),
  `EndBattleGround` `:849-850` + `PlayerAddedToBgCheckIfBgIsRunning` `:1893` build and send
  `BuildPvpLogDataPacket` (`SMSG_PVP_LOG_DATA`, the in-game TAB scoreboard).
- Rust: MISSING. No `BattleGroundScore`-equivalent: `bg_wsg.rs:117` `WarsongGulch` holds only
  team capture counts; `bg_ab.rs`/`bg_av.rs` hold only resource/reinforcement totals. `rg
  "PVP_LOG|PvpLog|killing_blow|honorable_kill|UpdatePlayerScore"` across `crates/`/`bin/` →
  no hits. The kill-credit fan-out to nearby teammates is also absent.
- Difference: the battleground scoreboard (Killing Blows / Deaths / Honorable Kills / Bonus
  Honor columns) is never populated or sent; pressing the score key shows nothing. Bonus
  honor *is* awarded (via the per-BG honor helpers), but it is not recorded per player nor
  reflected in a log packet.
- Suggested fix: add a per-player score map to the BG runtime, increment it from the kill
  path with the group-reward-distance HK fan-out, and emit `SMSG_PVP_LOG_DATA` on join-when-
  ended and at `EndBattleGround`.

- Resolution: the fan-out residual the triage described (the score model and scoreboard were
  already done). new `MapState::bg_handle_kill_player(victim, killer)`
  (`crates/world-core/src/world.rs:51163`), called from the player-death path at
  `crates/world-core/src/world.rs:38599-38601`, is a direct port of
  `BattleGround::HandleKillPlayer` (BattleGround.cpp:1828-1852):
  * the victim's death, the killer's killing blow AND honorable kill;
  * **one honorable kill to every other same-team player in the match** within reward distance of
    the victim — the whole `m_players` roster, not the killer's group, and with none of
    `RewardHonor`'s eligibility gates. A trivial-level or Honorless-Target kill now moves the HK
    column; an ungrouped teammate standing on the kill now gets credit.
  * `SetFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_SKINNABLE)` on the victim (`0x04000000`, re-checked by
    number against `classic/src/game/Entities/Unit.h:491`).
  Distance: a battleground map is `MAP_BATTLEGROUND`, so `Map::IsDungeon()` is false and
  `Player::IsAtGroupRewardDistance` (Player.cpp:19020) reduces to the `MaxGroupXPDistance` test —
  74.0 by number (`World.cpp:474`), which is the port's existing `GROUP_REWARD_DISTANCE`
  (`world.rs:14764`). Reused rather than respelled.
- Rule-4 (one spelling): the old HK increment inside `award_honorable_kill` (which credited the
  killer's *group*, behind the honor eligibility gates) is DELETED, with a comment at the site
  saying why, so the BG HK column has exactly one writer and cannot double-count.
- No unit test: `bg_handle_kill_player` reads `MapState` (`sim.kind`, `sim.sessions`, `sim.map`) and
  `MapState` needs a live `PgPool` — there is **no harness** for it. The whole `world-core` suite is
  green (1223 passed), which is a regression check, not behavioural evidence for this arm.

## F4: RewardMark and (WSG/AB) RewardQuestComplete not ported [severity: major]
- C++: `BattleGround.cpp:837-843` (`EndBattleGround`: winners get `RewardMark(ITEM_WINNER_COUNT)`
  + `RewardQuestComplete`, losers `RewardMark(ITEM_LOSER_COUNT)`), `:903-928` (`RewardMark`
  casts `SPELL_{AV,WS,AB}_MARK_{WINNER,LOSER}`), `:1020-1039` (`RewardQuestComplete` casts
  `SPELL_{AV,WS,AB}_QUEST_REWARD`), `:955-1013` (`RewardItem`/`SendRewardMarkByMail` mail
  fallback when bags are full).
- Rust: PARTIAL/MISSING. No mark-winner/loser spell is cast anywhere (`rg "MARK_WINNER|
  MARK_LOSER|RewardMark|17502|17503"` → no hits). The AB *interim* 4/5-base quest casts exist
  (`bg_ab.rs:36/39`, `SPELL_QUEST_REWARD_4/5_BASES` 24061/24064) and AV's general-kill
  quest-complete `23658` is cast (`world.rs:39438/39449`), but the WSG end quest reward and
  every BG's mark-item reward are absent. The mail fallback is absent.
- Difference: at match end a winner receives no battleground mark tokens (the WSG/AB/AV
  currency for the original reward vendors), and a WSG win grants no end quest credit. Players
  cannot accumulate marks for reputation/reward turn-ins.
- Suggested fix: in each BG's win path cast the per-type mark-winner/loser spell to every
  player by team, plus the WSG/AB final quest-reward spell, with the full-bags mail fallback.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). `bg_reward_end_of_match`
  (crates/world-core/src/world/battlegrounds.rs:1171-1262) is the shared funnel all four end paths
  reach; it picks the per-type triple and, per player, casts the winner mark + the quest reward to the
  winning team and the loser mark to the other, as triggered self-casts —
  `BattleGround::RewardSpellCast`'s `CastSpell(player, spellInfo, TRIGGERED_OLD_TRIGGERED)`. All six
  mark ids re-read by number from `BattleGround.h:69-74`: WS **24950**/**24951**, AB
  **24952**/**24953**, AV **24954**/**24955**, loser-then-winner in each pair — the pairs are
  adjacent and easy to swap, so they were checked against the live DB too:
  `select id, spellname, effectitemtype2 from vanilla.spell_template where id in (24950..24955)`
  confirms each name carries its own "(Loser)"/"(Winner)" and its battleground's token
  (20558 Warsong / 20559 Arathi / 20560 Alterac). The port's consts match
  (crates/world-core/src/world/battlegrounds.rs:3446-3453).
- Suspected upstream bug (replicated): `RewardQuestComplete` is inert on classic. The three ids it
  casts — `SPELL_AV_QUEST_REWARD` **43475**, `SPELL_WS_QUEST_REWARD` **43483**,
  `SPELL_AB_QUEST_REWARD` **43484** (`BattleGround.h:59-61`) — are TBC-era spells that **do not exist
  in the 1.12 spell table**: the same query above returns *zero* rows for them. Upstream's
  `RewardSpellCast` therefore hits `LookupEntry` → `nullptr` → `sLog.outError("Battleground reward
  casting spell %u not exist.")` and returns, every match, for every winner. The port keeps the call
  and the ids so the shape matches, and its `execute_cast` on an unknown spell is likewise a no-op;
  the observable behaviour is identical (no quest credit is granted on either core). Recorded so a
  later sweep does not "fix" the missing reward into existence.
- Resolution: not a bug on classic, so no code changed. The three spells are TBC-era rewards for
  quests 1.12 does not have; with no spell row and no quest behind them there is no reward to
  restore, and the port's cast of an unknown spell is the same no-op upstream's is.
- Not ported, and it cannot be reached: the `RewardItem` / `SendRewardMarkByMail` full-bags fallback
  (`BattleGround.cpp:955-1013`). It is only called from `RewardMark`'s *item* branch, which classic's
  `RewardMark` does not have — the switch above casts a spell for all three battlegrounds and has no
  `RewardItem` path at all. Dead on this core.

## F5: Premature-finish balance system not ported [severity: minor]
- C++: `BattleGround.cpp:317-349` (BALLANCE SYSTEM: when in-progress and one team is below
  `GetMinPlayersPerTeam`, start `GetPrematureFinishTime` countdown with per-minute / per-15s
  `LANG_BATTLEGROUND_PREMATURE_FINISH_WARNING[_SECS]` warnings, then `EndBattleGround(
  GetPrematureWinner())`), `:1477-1489` (`GetPrematureWinner`: the side with more players, else
  `TEAM_NONE`).
- Rust: MISSING. `rg "premature|PrematureWinner|PREMATURE_FINISH"` → no hits. A match with one
  side emptied never auto-resolves; it only ends on the normal win condition.
- Difference: if a faction's players all leave mid-match, the C++ ends the BG in the other
  team's favour after the configured grace; the Rust port leaves it running indefinitely.
- Suggested fix: track team counts in the in-progress tick; below the per-team minimum, run the
  premature countdown with warnings and end to `GetPrematureWinner`.
- The countdown and the `GetPrematureWinner` end landed earlier — `BgShared::tick_premature_finish`
  (crates/world-core/src/world/battlegrounds.rs:405-476) arms `premature_at` from
  `config.battleground.premature_finish_timer` when either side is under
  `GetMinPlayersPerTeam`, disarms when both refill, and on expiry ends the match to the larger side
  (equal counts → a draw, which is `GetPrematureWinner`'s `TEAM_NONE`). Gates verified against
  `BattleGround.cpp:318`: in progress only, and the whole arm is skipped when the config timer is 0
  (`World.cpp:720` defaults it to 5 minutes, so it is on by default).
- **The warnings were not ported**, and they are the only player-visible part of this finding. Fixed
  now.
- Resolution: FIXED — the tick keeps `BgShared::premature_last_remaining` (the previous tick's
  remaining, which is upstream's pre-subtraction `m_prematureCountDownTimer`) and feeds it with the
  new remaining to the pure `premature_finish_warning`
  (crates/world-core/src/world/battlegrounds.rs:854-871), which announces on each whole-minute
  boundary while more than a minute is left and on each 15-second boundary below that. Three details
  taken from the oracle rather than assumed:
  * the number announced is the **previous** value, not the new one, so a 5-minute countdown opens
    with "5 mins" rather than "4";
  * the minute arm is `newtime > 60000` **strictly**, so exactly one minute left already uses the
    seconds wording;
  * the line is `CHAT_MSG_SYSTEM` (`PSendMessageToAll(..., CHAT_MSG_SYSTEM, ...)`), not one of the
    `CHAT_MSG_BG_SYSTEM_*` types the rest of this file uses.
  Both strings are their `mangos_string` rows verbatim, checked against the live DB rather than
  against the constant names: `select entry, content_default from vanilla.mangos_string where entry
  in (750,751)` → "Not enough players. This game will close in %u mins." /
  "… in %u seconds." (ids by number from `Language.h:766-767`). Pinned by
  `world::battlegrounds::tests::the_premature_finish_warning_announces_on_minute_then_fifteen_second_boundaries`.
- Not ported, and unreachable: `BattleGroundMgr::IsTesting()` suppresses the warnings entirely
  (`BattleGround.cpp:329`). It is the `.bg testing` GM toggle, which this port has no counterpart for;
  with it off — the only state a live server has — the branch always runs.

Fail-first transcript (RED, before the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
error[E0425]: cannot find function `premature_finish_warning` in module `super`
    --> crates/world-core/src/world/battlegrounds.rs:4513:20
$ rg -n "Not enough players" crates/world-core/src/
  (no hits — the countdown ran silently to the end of the match)
```

Green (after the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
        PASS [   0.003s] world-core world::battlegrounds::tests::the_premature_finish_warning_announces_on_minute_then_fifteen_second_boundaries
     Summary [   0.015s] 12 tests run: 12 passed, 1259 skipped
```

## F6: EndBattleGround win sound + winner broadcast incomplete [severity: minor]
- C++: `BattleGround.cpp:722-741` (`PlaySoundToTeam(SOUND_ALLIANCE_WINS|SOUND_HORDE_WINS,
  winner)`) + `:857-859` (`SendMessageToAll(LANG_BG_A_WINS|LANG_BG_H_WINS)`, suppressed only
  for AV). Plus `:770-779` makes every non-client-controlled creature immune+stunned at end,
  and `:795-808` resurrects the dead / `CombatStop`s the living.
- Rust: PARTIAL. The WSG `Won` arm (`world.rs:38369-38375`) and AB/AV win paths award the win
  honor and set `bg_end_at`, but emit no win sound (`SOUND_ALLIANCE_WINS` 8455 / `SOUND_HORDE_
  WINS` 8454) and no `LANG_BG_*_WINS` winner message. The end-of-match creature freeze and the
  resurrect/CombatStop pass are also absent. `rg "8455|8454|SOUND_ALLIANCE_WINS|_WINS!"` → no
  hits.
- Difference: at match end players hear no victory fanfare, see no "The Alliance/Horde wins!"
  message, dead players are not auto-resurrected, and creatures keep acting during the linger.
- Suggested fix: in the shared end path play the team win sound, broadcast the winner message
  (skip for AV per upstream), stun-immune the BG creatures, and resurrect/combat-stop players.
- The sound (8455/8454, to the winning team only) and the winner message with its AV suppression
  landed earlier; the creature freeze and the per-player settle did not.
- Resolution: FIXED — `bg_reward_end_of_match` now opens with `bg_freeze_creatures`
  (crates/world-core/src/world/battlegrounds.rs:1207-1233: every creature the map holds that no
  player controls gets `UNIT_FLAG_IMMUNE_TO_PLAYER` + `_IMMUNE_TO_NPC` + `UNIT_FLAG_STUNNED` and is
  dropped out of combat, mirroring `SetImmuneToNPC`/`SetImmuneToPlayer`/`SetStunned` and skipping
  `IsClientControlled` via `player_controller_of`) and then settles every player with
  `bg_settle_player_at_end` (:1235-1252: `RemoveSpellsCausingAura(SPELL_AURA_MOD_SHAPESHIFT)` when
  the player is in Spirit of Redemption, then a full-health revive for the dead, else `CombatStop` —
  upstream's own reason: "needed cause else in av some creatures will kill the players at the end").
  Both run before the marks, as upstream does. `BlockMovement` / `CombatStopWithPets` from the same
  block are filed separately as `bg__BattleGround_base#F9`.

Fail-first transcript (RED, before the fix) — engine wiring on `MapState`, which no `world-core`
test can construct, so the evidence is the absence of the primitives at the owning call site:

```
$ rg -n "combat_stop|IMMUNE|player_controller_of|bg_revive_player" crates/world-core/src/world/battlegrounds.rs
448:            bg_revive_player(world, player);          # the 30 s spirit-healer pulse only
1030:pub(super) fn bg_revive_player(world: &mut MapState, player_guid: ObjectGuid) {
  (nothing in bg_reward_end_of_match: no immunity, no stun, no combat stop)
```

Green (after the fix):

```
$ rg -n "bg_freeze_creatures|bg_settle_player_at_end" crates/world-core/src/world/battlegrounds.rs
1150:    bg_freeze_creatures(world);
1162:        bg_settle_player_at_end(world, player);
1207:fn bg_freeze_creatures(world: &mut MapState) {
1235:fn bg_settle_player_at_end(world: &mut MapState, player: ObjectGuid) {
$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [   0.383s] 1216 tests run: 1216 passed, 15 skipped
```

## F7: the start-delay countdown announced strings that match no `mangos_string` row [severity: minor]
- C++: each battleground names its own countdown strings — `BattleGroundWS.cpp:31-34`
  (`LANG_BG_WS_START_ONE_MINUTE` 602 / `_HALF_MINUTE` 603 / `LANG_BG_WS_HAS_BEGUN` 604),
  `BattleGroundAB.cpp:31-34` (661/662/663), `BattleGroundAV.cpp:32-35` (784/785/786), ids read by
  number from `Language.h:649-651, 683-685, 802-804`. The three sets are **not** one wording with
  the battleground's name substituted.
- Rust: `tick_warmup` built all three from one template —
  `format!("The Battle for {bg_name} begins in 1 minute.")` /
  `"… begins in 30 seconds."` / `"The Battle for {bg_name} has begun!"`.
- Difference: only Arathi Basin matched its row. Against
  `select entry, content_default from vanilla.mangos_string where entry in (602,603,604,661,662,663,784,785,786)`:
  WSG is lower-case ("The battle for Warsong Gulch begins in 1 minute."), its 30-second line ends
  "Prepare yourselves!", and its start line is "Let the battle for Warsong Gulch begin!"; all three
  AV lines are phrased the other way round ("1 minute until the battle for Alterac Valley begins.").
  Six of the nine emitted lines matched no row in the table — the exact failure mode the campaign's
  process-injected-bug note warns about.
- Resolution: FIXED — `bg_start_message(bg_type, BgStartPhase)` carries the nine rows verbatim
  (crates/world-core/src/world/battlegrounds.rs:944-980), used at all three announcement points
  (:346-399). Pinned by
  `world::battlegrounds::tests::the_countdown_announcements_match_their_string_rows`, which asserts
  each line against its `mangos_string` row.

## F8: each battleground's `Update` body runs during the start-delay warmup [severity: minor]
- C++: `BattleGroundWS::Update:40-41`, `BattleGroundAB::Update:41-42` and
  `BattleGroundAV::Update:315-316` each call `BattleGround::Update(diff)` and then
  `if (GetStatus() != STATUS_IN_PROGRESS) return;` — the whole per-battleground body (flag respawn
  timers, node/banner timers, resource accrual, mine ticks) is frozen until the gates open. Only
  Alterac Valley's mine-yell timer sits above that guard.
- Rust: `BgState::tick` ran the per-mode tick unconditionally, so the WSG flag timers and the AB/AV
  node and mine timers advanced through the warmup.
- Difference: nothing observable today — every one of those timers is provably idle during the
  warmup (no flag can be picked up, no banner clicked, no mine owned, nothing contested, because
  those gates already existed) — but the port drifts from upstream the moment any of them gains a
  state that is non-zero at match start.
- Resolution: FIXED — `BgState::tick` returns after the shared framework while
  `shared.warmup.is_some()`, with the AV mine yell deliberately hoisted above it to keep upstream's
  ordering (crates/world-core/src/world/battlegrounds.rs:276-289).

## F9: end-of-match `CombatStopWithPets` + `BlockMovement` not ported [severity: minor]
- C++: `BattleGround.cpp:838-840` — after the marks, *every* player in the match (winner and loser,
  alive and just-resurrected alike) gets `plr->CombatStopWithPets(true)` and then
  `BlockMovement(plr)`, i.e. `plr->SetClientControl(plr, 0)`; control is handed back in
  `RemovePlayerAtLeave` (`:1050`, `SetClientControl(plr, 1)`).
- Rust: neither is emitted. `bg_reward_end_of_match`
  (crates/world-core/src/world/battlegrounds.rs:1147-1225) settles and rewards the players but never
  stops their pets' combat and never sends `SMSG_CLIENT_CONTROL_UPDATE`; the primitive exists
  (`MapState::send_client_control`, crates/world-core/src/world.rs:39599).
- Difference: after a battleground is decided, players can still run around (and their pets can
  still fight) for the two-minute scoreboard linger; upstream freezes them where they stand.
  Cosmetic, and strictly *less* restrictive than upstream, so nothing is blocked that should not be.
- Not fixed in this pass on purpose: a `SetClientControl(0)` with no restore strands a player
  unable to move. The restore has to be sent on **every** way out of a decided match —
  `BgShared::port_out_if_ended` and `BgState::leave_battleground` (both in
  `crates/world-core/src/world/battlegrounds.rs`) — and wants a live two-client check, not a unit
  test, before it goes near a running server. Scoped, low risk, but it is a behaviour change to
  player movement and should be dispatched deliberately rather than ridden in on F6.

- **The stranding worry is answered by upstream itself**, which is why this could land. `BlockMovement`'s
  own comment at `BattleGround.cpp:1044-1050` reads: *"control will be automatically reset by client
  when the player changes the map, so not needed to restore in RemovePlayerAtLeave()"*. Upstream
  therefore sends **no** re-enable anywhere — `grep -rn "BlockMovement" src/` returns exactly the
  declaration (`BattleGround.h:424`), the definition, and three call sites (`:847`, `:1891`), and
  `SetClientControl(plr, 1)` does not appear in `BattleGround.cpp` at all (the finding's premise that
  `RemovePlayerAtLeave:1050` restores it was wrong — what that line does is
  `RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_CLIENT_CONTROL_LOST)`, at `:1086-1087`, and its comment
  says so: "Remove flag set in BattleGround::BlockMovement()"). Every way out of a decided
  battleground in this port is a far teleport to another map, so the client restores its own control
  exactly as upstream relies on.
- Constants re-read by number, not by name: `UNIT_FLAG_CLIENT_CONTROL_LOST = 0x00000004`
  (`classic/src/game/Entities/Unit.h:471`) — **bit 2, not** the adjacent
  `UNIT_FLAG_PLAYER_CONTROLLED = 0x00000008`; older cores and this repo's `crates/content` scripts
  call the same bit `UNIT_FLAG_DISABLE_MOVE`, which is why it is spelled out at the const rather than
  reused across crates. `SMSG_CLIENT_CONTROL_UPDATE = 0x159` (`Opcodes.h:383`) already matched the
  existing primitive.
- `CombatStopWithPets(true)` unfolded from the oracle rather than aliased to the existing
  `combat_stop`: `Unit::CombatStopWithPets(includingCast, includingCombo)` (`Unit.cpp:6667-6671`) is
  `CombatStop` on the unit **plus** the same on `CONTROLLED_PET | CONTROLLED_GUARDIANS |
  CONTROLLED_CHARM`, and `CombatStop` → `AttackStop(true, includingCast, …)` (`:6590-6597`)
  interrupts the non-melee spell when `includingCast` is set. The call site passes `true`, so the
  cast interrupt is live — `combat_stop` alone would have been a silent under-port.
- Resolution: FIXED — `bg_reward_end_of_match`'s per-player reward loop now closes with
  `bg_combat_stop_with_pets(world, player)` then `bg_block_movement(world, player)`
  (crates/world-core/src/world/battlegrounds.rs:1247-1248), in upstream's order: after the marks and
  the quest credit, before the scoreboard packet.
  * `bg_combat_stop_with_pets` (:1273-1290) walks the map for every unit whose commanding unit is
    this player (`sim.controlled.owner_of` — pet, guardian and charm alike, which is the same trio),
    and runs `interrupt_cast` + `combat_stop` on the player and each of them.
  * `bg_block_movement` (:1295-1298) sends `SMSG_CLIENT_CONTROL_UPDATE` with `enabled = 0` through
    the existing `MapState::send_client_control` and raises `UNIT_FLAG_CLIENT_CONTROL_LOST` (:1266).
  * `bg_release_client_control` (:1304-1306) clears that marker on **both** ways out —
    `BgShared::port_out_if_ended` (:335) and `BgState::leave_battleground` (:1546) — which
    is `RemovePlayerAtLeave`'s `RemoveFlag`. No re-enable packet is sent, deliberately, for the
    reason upstream gives.
- Reachability for bots (they play battlegrounds here): nothing in `world-core` reads unit-flag bit
  `0x4` — `rg '0x0000_0004'` over `crates/world-core` finds only a melee `HitInfo` constant and these
  new lines — so a bot cannot be frozen by the marker; the effect is the packet plus the field bit,
  and player `unit_flags` are rebuilt at load (`crates/world-core/src/entities.rs:729` seeds them to
  `UNIT_FLAG_PLAYER_CONTROLLED`), never persisted, so no bit can survive a relog either.
- Fail-first: **no harness, stated plainly rather than implied.** All three helpers take
  `&mut MapState`, which needs a live `PgPool`; no `world-core` test can construct one. The RED
  evidence is the absence of the calls at the owning site, and the one thing that *is* unit-testable
  — the flag's numeric value, the exact class of mistake this campaign keeps hitting — is pinned by
  `world::battlegrounds::tests::the_end_of_match_movement_block_uses_the_client_control_lost_bit`.

```
$ rg -n "send_client_control|CLIENT_CONTROL_LOST|combat_stop_with_pets" crates/world-core/src/world/battlegrounds.rs
  (RED: no hits — bg_reward_end_of_match paid the marks and stopped there)

$ rg -n "send_client_control|bg_combat_stop_with_pets|bg_block_movement|bg_release_client_control\(" crates/world-core/src/world/battlegrounds.rs
335:            bg_release_client_control(world, player);
1247:        bg_combat_stop_with_pets(world, player);
1248:        bg_block_movement(world, player);
1273:fn bg_combat_stop_with_pets(world: &mut MapState, player: ObjectGuid) {
1295:fn bg_block_movement(world: &mut MapState, player: ObjectGuid) {
1296:    world.send_client_control(player, player, false);
1304:fn bg_release_client_control(world: &mut MapState, player: ObjectGuid) {
1546:        bg_release_client_control(world, player);

$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [   0.263s] 1226 tests run: 1226 passed, 15 skipped
```

## F10: a battleground logout removes the player immediately; upstream holds the slot for 5 minutes [severity: minor]
Filed 2026-08-03 while scoping `#F2`. Same timer as `#F2`'s deserter bit, so they should land together,
but it is a distinct behaviour the finding does not mention.
- C++: `EventPlayerLoggedOut` (`BattleGround.cpp:1323-1334`) calls `RemovePlayer`, **not**
  `RemovePlayerAtLeave`, keeping the player in `m_players` for `MAX_OFFLINE_TIME` = **300** s
  (`BattleGround.h:95`) so a reconnecting player rejoins the same match.
- Rust: `world.rs:66527` calls `BgWsg::player_left` (`battlegrounds.rs:698`) immediately on departure.
- Difference: a player who disconnects mid-match loses their slot at once and cannot rejoin, where
  upstream gives them five minutes. On a full battleground the slot is also handed to someone else
  immediately.
- Reachability: 2,358 characters are level >= 10 (WSG-eligible), 790 are level >= 51, 451 at 60.
- Suggested fix: scope into `#F2` — the offline timer that arms the deserter bit is the same timer that
  holds the slot.
- Owner slice: `crates/world-core/src/world/battlegrounds.rs` + `crates/world-core/src/world.rs`.
- Resolution: fixed with `#F2` — same timer, as this finding predicted. A logged-out participant's
  slot is now counted against the free slots in `top_up_running_battlegrounds`, so the queue top-up
  cannot hand it away for `MAX_OFFLINE_TIME` = 300 s (`BattleGround.h:95`, checked by number).
- RED, re-verified independently of the fixer by mutation — dropping `held_a`/`held_h` from the
  free-slot arithmetic (`battlegrounds.rs:4300-4301`) fails
  `a_logged_out_participants_slot_is_held_not_handed_to_the_queue`: *"a held slot must not be handed to
  the queue"*.
- Premise confirmed and one correction: upstream's `EventPlayerLoggedOut` calls `RemovePlayer`, not
  `RemovePlayerAtLeave` — but it is also gated on `STATUS_IN_PROGRESS`, which the port's
  `player_left` is not. That gate is pre-existing and out of this finding's scope; filed as `#F13`.

## F11: the deserter gate is bypassed on the registry battleground-join path [severity: minor]
Filed 2026-08-03 while scoping `#F2`. Not a live bug today only because `#F2` is unimplemented, so
nothing sets the debuff — but it is a real hole, and it is the thing that makes `#F2` dangerous to land.
- C++: the deserter aura gates every battleground join, wherever the join originates.
- Rust: `battleground_deserter` is consulted only from the session path
  (`bin/vanilla-world/src/server.rs:1388`). The registry's `bg::BgRequest::Join` arm has no deserter
  check at all, so anything reaching `dispatch_bg_join` — including the bot manager's
  `fill_bg_queues` — bypasses it entirely.
- Difference: once `#F2` lands and the debuff exists, a deserter can still queue through the registry
  path. And moving the gate into the registry arm, which is where it belongs, is precisely what turns
  `#F2`'s bot interaction into a live loop: the bot manager logs bots out of a battleground, they take
  the debuff, they can no longer fill the next one, and `fill_bg_queues` keeps dispatching them while
  the real player's bracket never fills.
- Reachability: currently zero, because nothing sets the debuff. Becomes 2,358 level-10+ characters the
  moment `#F2` lands.
- Suggested fix: move the deserter check into the registry `BgRequest::Join` arm so both paths share it —
  **but only together with the bot-manager exemption named in `#F2`'s status note**, or the loop opens.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/bg.rs`.
- Resolution: fixed with `#F2`/`#F10`. The deserter gate is applied at every producer that can reach
  `dispatch_bg_join` — there are exactly three (`server.rs:2163`, `bot_ops.rs:2180`, `bot_ops.rs:5529`);
  only the first was gated. `MapState::battleground_deserter_blocked` is the shared check.
- The gate could NOT be moved into the registry `BgRequest::Join` arm as this finding suggested: the
  aura lives on the map task and the registry has no mirror of it. Applying it at each producer is the
  faithful equivalent. **If a fourth producer is ever added it must call
  `battleground_deserter_blocked`** — that is the standing hazard this shape carries, stated plainly.
- **This finding's reachability claim was FALSE and it was a live bug, not a latent one.**
  "Currently zero, because nothing sets the debuff" is wrong: `battlegrounds.rs:1534` already casts
  26013 on the exit-portal leave, with `cast_deserter` defaulting **true** (`config.rs:1067`) and no bot
  exemption. A bot that walked its exit trigger took Deserter today, and `fill_bg_queues` re-dispatched
  it into a queue it could not join. The loop this finding predicted for after `#F2` landed was already
  running.
- RED: deleting the 26013 arm from `deserter_blocks_battleground_join` fails
  `only_the_deserter_debuff_bars_a_battleground_join`.

## F15: the battleground offline hold exempts bots; the bot manager should hold the guard instead [severity: major]
Filed 2026-08-03 as a maintainer correction to `#F2`'s landed shape. See `#F2`'s "CORRECTION" bullet
for why the original justification does not hold.
- C++: `BattleGround::EventPlayerLoggedOut` makes no bot distinction, and the bot manager's logout path
  `RandomPlayerbotMgr::ProcessBot(uint32)` has no `InBattleGround()` guard — its only delay is two
  minutes for a grouped bot, itself skipped when `botsAllowedInWorld` is false. So the reference logs
  bots out of battlegrounds AND stamps them with `AT_LOGIN_ADD_BG_DESERTER`.
- Rust: `world.rs` (the logout arm of the `bg_offline` insert) carries `&& !entry.is_bot`, so a bot
  never takes the hold and never takes the bit.
- Difference: an omangos-only carve-out inside a ported CMaNGOS function. It was added to stop the mass
  `force_logout` drain from locking the entire bot population out of the queues it exists to fill.
- Fix, decided by the maintainer 2026-08-03: **both halves, together.**
  (1) Drop `&& !entry.is_bot` — a bot that leaves a battleground takes the hold and the deserter bit
  exactly as a player does.
  (2) Give `step_bot_lifecycle` (`crates/playerbot/src/random_mgr/process.rs:118-164`) an
  `InBattleGround()` arm mirroring `ProcessBot(Player*)` at `RandomPlayerbotMgr.cpp:2295`, so a bot
  inside a running battleground is exempt from `add_expired` and `force_logout` and never reaches the
  hold on the drain path. Follow the existing `always_active` exemption three lines above for shape.
  Needs a `RandomMgrWorld::bot_in_battleground` seam, implemented in `crates/playerbot-world/` and
  `crates/playerbot-host/`.
  **(2) is knowingly NOT bug-for-bug** — `:2295` governs teleport/randomize upstream, not logout.
  Recorded as a deliberate improvement on the reference, not a transcription of it.
- Hazard: landing (1) without (2) reopens exactly the loop `#F11` describes — the drain stamps every
  bot in every battleground, and `fill_bg_queues` keeps dispatching bots that cannot join. Land
  together or not at all.
- Reachability: the mass drain needs `[playerbots.login] with_player = true`; the shipped default is
  `false`, so `bots_allowed_in_world` is currently always true. Every other logout route (disconnect,
  operator command, shutdown) reaches it regardless.
- Owner slice: `crates/world-core/src/world.rs` + `crates/playerbot/**` + `crates/playerbot-world/**`
  + `crates/playerbot-host/**`.
- Resolution: fixed, both halves in one commit as the hazard required. (1) `&& !entry.is_bot` is gone
  from the offline-hold arm — the logic moved into `offline_hold_on_logout`
  (`battlegrounds.rs:4268`), and a bot that leaves a running battleground now takes the hold and the
  deserter bit exactly as a player does. (2) `step_bot_lifecycle` (`process.rs:147-170`) gained the
  battleground guard, placed INSIDE the `(add_expired || force_logout) && !always_active` arm so it
  short-circuits — one registry round trip per bot actually about to be drained, not one per bot per
  tick. It returns `ProcessOutcome::Skipped`, mirroring `ProcessBot(Player*)` returning `false`;
  returning `None` would have fallen through to `step_bot_actions` and teleported the bot out of the
  match instead.
- Premise re-verified independently at `RandomPlayerbotMgr.cpp:2171-2286`: the `uint32` overload's
  `isValid` chain is only the timed-logout and `botsAllowedInWorld` arms, its sole delay
  (`SetEventValue(bot, "add", 1, 120)` at `:2193`) is itself gated on `botsAllowedInWorld` and so is
  skipped in exactly the mass-drain case, and there is no `InBattleGround()` anywhere in it. The
  guards live at `:2295`/`:2298` on `ProcessBot(Player*)`, the teleport/randomize path.
- **This was not latent — it was live.** The `force_logout` arm is indeed dead today
  (`[playerbots.login] with_player` defaults `false`, so `bots_allowed_in_world` is always true), but
  `random_bots.timed_logout` defaults **`true`** (`config/toml.rs:420`), so the `add_expired` arm was
  logging bots out of battlegrounds mid-match on their per-bot TTL right now. Half (2) fixes a running
  defect, not a hypothetical one.
- Half (2) is knowingly NOT bug-for-bug and the code says so at the site: `:2295` governs
  teleport/randomize upstream, not logout. Recorded as the maintainer's 2026-08-03 decision.
- Resolution: half (2) fixes an upstream bug and is filed as U127 in `docs/porting/UPSTREAM_BUGS.md`
  (A bot in a battleground is logged out or evicted mid-match). No code change in this pass.
- RED, both genuine fail-first runs rather than deletions of the arm being pinned:
  `a_bot_inside_a_running_battleground_survives_both_logout_triggers` — *"force_logout = false: a bot
  in a running battleground is skipped"*, `left: LoggedOut, right: Skipped`; and
  `a_bot_that_leaves_a_running_battleground_takes_the_hold_like_a_player` — *"is_bot = true: a
  departing participant takes the offline hold"*, obtained by extracting the inline arm out of the
  `run_world` loop verbatim (carve-out included) and testing against that. Re-verified independently by
  mutation: re-adding `|| entry.is_bot` to `offline_hold_on_logout` fails that test alone. 3935 tests
  (+4). `cargo check -p vanilla-world --no-default-features` clean — the new `WorldCommand` variant,
  handler and `WorldHandle` method are all `#[cfg(feature = "playerbots")]`.
- The exemption is bounded by construction: `bg_free_slots` loses the instance at `BattlegroundEnded`
  and again at instance unload, so the guard lapses the moment the match is decided — and symmetrically
  no hold arms after that point, so the two can never both fire on one departure.
- Dead code woken: the whole chain `offline_hold_on_logout` → `bg_offline` →
  `drain_expired_offline_holds` → `add_at_login_flag` → next-login 26013 cast →
  `battleground_deserter_blocked` is now open to server-side bots for the first time. Measured
  exposure: **2,356** bot characters at level 10+; **0** characters currently carry the bit. Bot holds
  also count against free slots in `top_up_running_battlegrounds`, which is correct — upstream's
  `m_players` entry does the same.
- One narrow race left open and named: a bot that walks the exit trigger and logs out before the
  registry's `online` entry updates could take both the immediate 26013 and, five minutes later, the
  at-login bit. Normally impossible — the exit-portal walk far-teleports off the battleground map
  before any logout, so `in_running_battleground` is already false. The race is pre-existing and
  identical for real players; this change makes it newly reachable for bots.
- Two gaps found while doing this and filed rather than folded in: `#F16` (the login manager is a
  second, unguarded logout producer) and `#F17` (`step_bot_actions` has neither `:2295` nor `:2298`,
  so a bot can still be TELEPORTED out of its match — which partially undercuts this fix's intent).

## F16: the bot login manager is a second logout producer with no battleground guard [severity: minor]
Filed 2026-08-03 while landing `#F15`. Faithful to the reference today — filed because `#F15` made it
consequential, not because it is a new divergence.
- C++: `PlayerbotLoginMgr.cpp` contains no `BattleGround` reference at all, so upstream's login manager
  is equally unguarded. The port matches.
- Rust: `PlayerBotLoginMgr` (`crates/playerbot/src/login/manager.rs:304-327`) queues
  `QueuedCommand::Logout` whenever `space.current_space < free_room_for_non_spare_bots` (default 1),
  and `perform_logout` (`crates/playerbot-host/src/login.rs:421`) reaches the same
  `WorldCommand::Logout` that `#F15`'s hold now arms from.
- Difference: `#F15` guards the population manager's logout path, not this one. On a full server the
  login manager can still evict a bot out of a running battleground, which now costs it the deserter
  bit. Reachable whenever the bot population is at its ceiling.
- Note: fixing this deviates from the reference the same way `#F15`'s half (2) does, so it needs the
  same explicit decision rather than being folded in silently.
- Owner slice: `crates/playerbot/src/login/**` + `crates/playerbot-host/src/login.rs`.
- Resolution: fixed by applying the maintainer's `#F15` decision, which transfers unchanged. The
  logout loop in `PlayerBotLoginMgr` now skips a bot inside a running battleground, via a new
  `LoginWorld` seam and its native impl.
- Premise confirmed: `PlayerbotLoginMgr.cpp` (`.cpp` and `.h`) contains **zero** `BattleGround`
  references, so the port was faithful and this is a deliberate improvement on the reference, not a
  transcription. The code says exactly that at the site and cites `:2295` as the borrowed guard.
- RED, and the first attempt's own premise was wrong and was corrected:
  `population_pressure_evicts_a_bot_outside_the_battleground_instead` (`left: [1], right: [2]`) and
  `population_pressure_evicts_nobody_when_all_candidates_are_mid_match` (`left: 1, right: 0`). The
  second was rewritten after RED because its original fixture assumed a spare candidate existed — with
  cap 1 and two bots online only ONE is on the logout queue — and RED was then re-confirmed on the
  rewritten test by neutering the guard to `if false && ...` before restoring it.

## F17: `step_bot_actions` has neither the `InBattleGround` nor the `InBattleGroundQueue` teleport guard [severity: major]
Filed 2026-08-03 while landing `#F15`. Unlike `#F16` this IS a plain bug-for-bug gap — the reference
guards it and the port does not.
- C++: `RandomPlayerbotMgr::ProcessBot(Player*)` opens with `if (player->InBattleGround()) return
  false;` (`:2295`) and `if (player->InBattleGroundQueue()) return false;` (`:2298`), so a bot in a
  match — or merely queued for one — is never teleported or re-randomised.
- Rust: the port's equivalent, `step_bot_actions`, has neither guard, and `BotDispatchOp::Teleport`'s
  map-side handler (`world.rs:54093-54148`) gates on dead/claimed/near-human but not on being in a
  battleground or its queue.
- Difference: a bot kept from LOGGING OUT of its match by `#F15`'s guard can still be TELEPORTED out of
  it by the `change_strategy`/`teleport` events — so `#F15`'s intent is only half delivered. A queued
  bot can likewise be teleported away from its invitation.
- Reachability: every `change_strategy` tick against the 2,356 level-10+ bot characters.
- Owner slice: `crates/playerbot/src/random_mgr/**` + `crates/world-core/src/world.rs`.
- Resolution: fixed, and the batch caught its own wrong assumption on the way, which turned into a
  fifth fix. `step_bot_actions` now carries both guards, evaluated LAZILY inside the three already-due
  arms rather than at the top: upstream's two pointer reads become cross-map registry round trips
  here, and this function runs per-bot-per-tick, so a top-of-function check would have cost a round
  trip for every idle bot. A bot with no event window open dispatches nothing either way; the only
  trace is `bots_idle` vs `bots_skipped` in the tick counters, documented at the site.
- **The fifth fix, from a refuted assumption.** The fixer initially assumed upstream leaves the GM
  `.rndbot` relocation path unguarded and re-read the oracle rather than trusting itself:
  `RandomTeleport(Player*, locs, hearth, activeOnly)` guards BOTH at `:2395`/`:2398`, and
  `RandomTeleportForLevel` `:2954` / `RandomTeleport(Player*)` `:2986` repeat the first. Every
  `.rndbot` relocation funnels through it, so the same guard now fronts `Teleport|Rpg|Grind|
  ChangeStrategy` in `random_mgr/commands.rs`.
- RED: `a_bot_inside_a_battleground_is_never_randomized_or_relocated` and
  `a_bot_queued_for_a_battleground_is_never_randomized_or_relocated` (`left: Randomized, right:
  Skipped`), plus `no_rndbot_relocation_command_moves_a_bot_out_of_its_battleground`.
- Deliberately NOT done, named: **no guard on `BotDispatchOp::Teleport`'s map-side handler**
  (`world.rs:54093`), which this finding names. Upstream's refusals live in `ProcessBot` and the
  `RandomTeleport` primitives, both now covered on the producer side, and every producer of that op is
  `dispatch_random_teleport_for_level|_for_rpg` from those two guarded call sites. A third gate on the
  consumer would be a non-upstream layer that also could not tell an operator command from a timer.
- Together with `c9bff036` this closes the loop: a bot can now neither be logged out NOR teleported
  out of a running match, so the hold → deserter-bit → join-refusal chain can no longer be armed by
  the manager at all.

## F18: four `at_login` bits are unported, and `AT_LOGIN_FIRST` is defined twice [severity: minor]
Filed 2026-08-03 while landing `#F14`.
- C++: `AtLoginFlags` (`Player.h:503-507`) — `AT_LOGIN_RENAME` (0x01), `AT_LOGIN_RESET_SPELLS` (0x02),
  `AT_LOGIN_RESET_TALENTS` (0x04), `AT_LOGIN_RESET_TAXINODES` (0x08), each paid off at the next login
  in `CharacterHandler.cpp` (`resetSpells()` / `resetTalents()` / `InitTaxiNodes()` and the rename
  prompt) and then cleared.
- Rust: none of the four is honoured. `at_login_flags_paid_on_login` (`entities.rs:564`) deliberately
  leaves them SET rather than consuming a bit it does not act on — pinned by assertion, so a later
  change cannot quietly eat one.
- Difference: a character stamped with any of the four keeps the bit forever and the action never
  happens. Currently unreachable (nothing sets them — measured, `at_login_flags` is `32 × 21812` plus
  one `0`), but `.reset spells|taxinodes` (absent, `gm__commands#F3`) is exactly the feature that would
  start setting them, so this must land before or with that.
- Second, smaller: `AT_LOGIN_FIRST = 0x20` is now defined in BOTH `crates/character` and
  `crates/world-core/src/entities.rs`, because `world-core` has no dependency on `character`.
  De-duplicating needs a `Cargo.toml` edit; until then the two must not drift.
- Owner slice: `crates/world-core/src/entities.rs` + `crates/world-core/src/world.rs` +
  `crates/character/**` + `Cargo.toml`.
- Resolution: fixed — **and two of this finding's premises were wrong, one of them dangerously.**
  (1) **`AT_LOGIN_RESET_TAXINODES` is `0x40`, not `0x08`.** `Player.h:496-508` shows `0x08` and `0x10`
  commented out as post-3.x (`AT_LOGIN_CUSTOMIZE`, `RESET_PET_TALENTS`); taxinodes sits at `0x40`
  between `AT_LOGIN_FIRST` and `AT_LOGIN_ADD_BG_DESERTER`. Verified by reading the enum. Following this
  finding's number would have wired the payoff to a bit nothing ever sets.
  (2) **`AT_LOGIN_RENAME` (0x01) is already fully ported and is NOT a login payoff.** It is consumed by
  `HandleCharRenameOpcode` on the character screen; it appears nowhere in `HandlePlayerLogin`'s
  at-login block, confirmed by grep. The port already matches (`character::rename` clears it under a
  masked `WHERE`). **Paying it at login would have silently eaten a pending rename the character
  screen still owed the player.**
  So the real gap is **three** bits, not four.
- All three now land in upstream's order — `RESET_SPELLS` via a new `reset_spells_to_defaults` (a port
  of `Player::resetSpells` including its snapshot-then-iterate, which matters because `unlearn_spell`
  recurses into higher ranks and taught dependants), `RESET_TALENTS` via the existing
  `reset_talents(guid, true)`, and `RESET_TAXINODES` via a new `reset_taxi_nodes` porting
  `PlayerTaxi::InitTaxiNodes` — distinct from the existing login seeding, which only fires on an
  all-zero mask, because discarding a NON-empty mask is the whole point.
- The pinned assertion was updated deliberately rather than incidentally: it now enumerates every bit
  the login block consumes, asserts each by number, and asserts that `0x01` and the post-3.x
  `0x08 | 0x10` space survive untouched.
- Dead code until `.reset spells|taxinodes` lands (`gm__commands#F3`): re-measured, `at_login_flags` is
  `32 × 21,812` plus one row at `0`, so nothing sets any of the three today. That is exactly why this
  wants to land before or with that feature.
- **The `AT_LOGIN_FIRST` de-duplication was deliberately NOT done, with `Cargo.toml` permission in
  hand.** The natural home is `crates/shared` (already a dependency of both) and that was outside the
  file set; the only in-set alternative was a new `world-core → character` edge to share one integer,
  which would pull the character-persistence layer into the world engine and change the build graph,
  `cargo deny` surface and docgen output for zero parity gain. Both sites now document the duplication
  and **both are pinned by number**, so a drift on either side fails a test. Needs someone with
  `crates/shared` write access.

## F12: `bg_entry_point` is not persisted, so a relogged participant's exit portal sends them home [severity: minor]
Filed 2026-08-03 while landing `#F2`/`#F10`/`#F11`. Reachable for the first time BECAUSE those landed —
before the offline hold, relogging into a running match was an accident rather than a supported path.
- C++: `Player::_SaveBGData` (`Player.cpp:19973`) writes `character_battleground_data`
  (guid, bgInstanceID, bgTeam, x, y, z, o, map) and `_LoadBGData` (`:14111`, called from `:14340`) reads
  it back, so `TeleportToBGEntryPoint` returns the player to where they queued from.
- Rust: `bg_entry_point` is in-memory only (`entities.rs:319-324`), and no
  `character_battleground_data` table exists in this schema (verified against the live DB).
- Difference: a participant who relogs into their held match and then walks the exit portal is sent to
  their **home bind**, not their pre-queue position. Not broken — that is upstream's own error fallback
  when the entry point is missing — but it is a divergence, and one this port now reaches routinely.
- Suggested fix: upstream's `character_battleground_data` table, or five columns on `vanilla.character`.
  Needs a migration and re-authoring the `.sqlx` entry for the large `load.rs:58` SELECT by hand
  (`cargo sqlx prepare` is banned in this repo).
- Owner slice: `crates/world-core/src/entities/player/**` + `crates/db/migrations/characters/**`.
- Resolution: fixed. `bg_entry_point` now persists through
  `crates/db/migrations/characters/0079_character_battleground_data.sql`, so a participant who relogs
  into a held match and walks the exit portal returns to where they queued from rather than their home
  bind. Read and write are runtime `sqlx::query`/`query_as` (`save_bg_entry_point` /
  `load_bg_entry_point`), so no `.sqlx` entry and no banned `cargo sqlx prepare`.
- **What it writes, and when:** the table is created empty. One upsert at
  `MapCommand::EnterBattleground`, when the entry point is set from the pre-teleport position; one
  delete at `BgState::leave_battleground`, when the exit portal consumes it. **No row is ever written
  for a character who never enters a battleground**, and the ordinary save path is untouched.
  `CREATE TABLE IF NOT EXISTS` plus an upsert keyed on `character_guid` makes it idempotent.
- Two of upstream's columns are deliberately dropped: `instance_id` and `team`. This port already
  persists the battleground copy on `vanilla.character.instance` (migration 0073) and derives team from
  faction, so both would be a second, never-read spelling of state that already has one. `join_zone`
  IS carried, because this port's `Position` includes zone and dropping it would land a relogged player
  at zone 0.
- Migration bookkeeping verified independently, because the 0078 precedent is that a hand-written
  `_sqlx_migrations` row with a wrong checksum fails the migration check: `vanilla._sqlx_migrations`
  now reads version **79**, and its recorded checksum matches `sha384sum` of the file exactly. It was
  recorded by the runner during the batch's own `#[ignore]`d DB test, not hand-inserted, so the next
  server start is clean.
- RED: *"a relogged participant must still know where they queued from"*, `left: None`,
  `right: Some(Position { map: 1, zone: 1637, .. })`.

## F13: `player_left` runs on every logout; upstream only removes at `STATUS_IN_PROGRESS` [severity: minor]
Filed 2026-08-03 while landing `#F10`. Pre-existing, and distinct from the offline hold.
- C++: `BattleGround::EventPlayerLoggedOut` (`BattleGround.cpp:1323-1334`) takes its removal path only
  when the match status is `STATUS_IN_PROGRESS`.
- Rust: `world.rs` calls `BgWsg::player_left` unconditionally on departure.
- Difference: a logout during the start countdown, or while the finished match lingers on the
  scoreboard, tears the player out of the roster where upstream leaves them in place.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/world/battlegrounds.rs`.
- Resolution: fixed, and the shape was not the one this finding described. The port had **fused
  upstream's two removal paths into a single `leave()`**, so gating that call on
  `STATUS_IN_PROGRESS` would have introduced a NEW divergence on the teleport path:
  `RemovePlayerAtLeave` (`BattleGround.cpp:1102`) calls removal **unconditionally**, while
  `EventPlayerLoggedOut` gates it. The fix splits them — `leave(guid, logging_out: bool)`, with
  `MapCommand::Leave` passing `true` (status-gated) and `teleport_player_far` passing `false`
  (unconditional) — rather than gating both.
- RED, obtained by extracting the arm verbatim first (`logout_runs_removal(_shared) -> bool { true }`,
  the port's actual behaviour) and testing against it:
  `only_a_live_match_removes_a_logging_out_participant` — *"a logout during the start countdown must
  not run the removal"*.
- Dead code woken: none — an arm is NARROWED. A WSG carrier who logs out during warmup or the
  post-match linger no longer has their flag force-returned, which is unreachable in practice (warmup
  leaves objectives inert; the match is already over during the linger), so observable behaviour is
  unchanged.

## F14: `AT_LOGIN_FIRST` is never cleared — all 21,812 characters still carry it [severity: minor]
Filed 2026-08-03, noticed while adding the at-login deserter arm. Not a battleground defect; filed here
because this is where the `at_login` machinery was built.
- C++: `AT_LOGIN_FIRST` = 0x20 (`Player.h:505`) marks a character's first login and is cleared once it
  has been paid, like every other `at_login` bit.
- Rust: measured against the live DB — `select at_login_flags, count(*) from vanilla.character group by 1`
  returns a single row, `32` × **21,812**. Nothing clears it, so no character has ever had its
  first-login work marked done.
- Difference: whatever `AT_LOGIN_FIRST` is meant to gate either never runs or runs on every login. The
  new `clear_at_login_flag` helper (`entities/player/fields.rs`) is the seam to fix it with.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/entities/player/fields.rs`.
- Resolution: fixed — **and the re-scope this was dispatched with reversed the expected answer.** It
  was sent out with instructions to establish what `AT_LOGIN_FIRST` actually gates and to close it as
  a non-divergence if the answer was "nothing this port implements". The answer was the opposite: it
  gates a byte that IS ported, so this is a **live wire divergence**.
- `Player.cpp:1776` — `p_data << uint8(atLoginFlags & AT_LOGIN_FIRST ? 1 : 0)` in `BuildEnumData`,
  i.e. the first-login byte of `SMSG_CHAR_ENUM`. The port writes that byte at
  `crates/character/src/lib.rs:905`. Nothing ever cleared the bit, so **every character has been
  reporting "first login = 1" forever.** Upstream clears it at `CharacterHandler.cpp:934-935`; classic
  has exactly four other uses, of which two are `#ifdef BUILD_ELUNA` hooks that are absent here.
- Live measurement, re-run independently and refined from the finding: **21,813** characters, not
  21,812 — `at_login_flags` is `32 × 21812` **plus one row at 0**. And `cinematic = 1 × 21806`, so at
  least 21,806 of them demonstrably logged in and still carry the bit.
- RED, obtained by extracting `at_login_flags_paid_on_login` with only the deserter arm (the port's
  verbatim behaviour): *"a freshly created character's first login must clear AT_LOGIN_FIRST"*,
  `left: 0, right: 32`. Re-verified independently by mutation: deleting the `AT_LOGIN_FIRST` arm fails
  that test alone.
- Dead code woken — the loud one: the `first_login` byte in `SMSG_CHAR_ENUM` has been stuck at `1` for
  all 21,812 flagged characters and now flips to `0` on each character's next login, one `UPDATE` per
  login through the existing `persist::submit` queue. That column is the byte's **only** reader
  anywhere in the repo, so nothing regresses. Note it persists eagerly where upstream's
  `RemoveAtLoginFlag` rides the next `SaveToDB`; this port never writes `at_login_flags` on save, so
  eager is the only route to the same end state.
- Deliberately NOT done, named: `AT_LOGIN_RENAME`, `AT_LOGIN_RESET_SPELLS`, `AT_LOGIN_RESET_TALENTS`
  and `AT_LOGIN_RESET_TAXINODES` remain unported, and `at_login_flags_paid_on_login` leaves them SET
  rather than silently eating them — pinned by assertion so a later change cannot quietly consume a
  bit it does not honour. Filed as `#F18`. Also `AT_LOGIN_FIRST = 0x20` is now defined twice (once in
  `crates/character`, once in `world-core/src/entities.rs`) because `world-core` has no dependency on
  `character`; de-duplicating needs a `Cargo.toml` edit and is filed with it.

# Ledger & tag discrepancies
- The BattleGrounds ledger note (UPSTREAM_SYNC.md, "Missing — owners: nothing material") and
  LEDGER_STATUS `ported` overstate completeness of the *base* state machine. The six findings
  above (start-delay countdown, deserter/offline removal, PvP-log scoreboard + per-player
  score, mark/quest rewards, premature-finish, end sound/message/cleanup) are real,
  player-observable base-class behaviours that are not implemented. Recommend the ledger note
  enumerate them under "Missing — owners" so they become tracked deferrals rather than silent
  gaps.
- RUST_HINT located `bg.rs` as "the shared BG state (rosters, status, start/end, score,
  scoreboard, reward helpers)". In reality `crates/world-core/src/bg.rs` is exclusively the
  *queue* half — it is tagged `upstream: BattleGroundQueue.cpp + BattleGroundMgr.cpp` (bg.rs:9)
  and contains no rosters/status/score/start-end machinery. The runtime state machine lives
  inline in `world.rs` per-BG. This is a doc/locator discrepancy, not a code defect.

# Untestable
- The map-task-internal BG runtime is not unit-tested for the base lifecycle; the existing
  tests (`bg.rs:415-480`, `bg_ab.rs`, etc.) cover the queue matcher and node arithmetic. No
  TEST_CMD was supplied; I did not run golden byte tests (none exist for `SMSG_PVP_LOG_DATA`
  because it is unported). The honor/rep arithmetic and constants were verified by static
  comparison against the C++ headers, not by execution.
