---
unit: bg (BattleGrounds)
area: src/game/BattleGround/BattleGroundWS.cpp — Warsong Gulch (CTF)
slice: flag pickup/capture/drop/return, world-states, honor, win/linger/port-out
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F7 all resolved; F7 added and fixed 2026-08-05)
generated: 2026-06-18
---

# Summary
The WSG port is split between a pure CTF state machine (`crates/world-core/src/bg_wsg.rs`,
`WarsongGulch`) and the engine wiring in `crates/world-core/src/world.rs` (the `wsg_*`
methods + `apply_wsg_events`). The core flag flow — base pickup (carrier auras 23333 Horde /
23335 Alliance), enemy-base despawn-while-carried, capture at the base area-triggers
(3646/3647) → score + bonus honor via `honor::hk_honor_at_level`, the dropped-flag 10s ground
window with relay pickup / owner-return / auto-return, the `SMSG_UPDATE_WORLD_STATE` scoreboard
(capture counts 1581/1582, max 1601), first-to-3 win + win bonus + 1-minute linger + auto
port-out — is faithful, and the constants (`MAX_SCORE=3`, flag GO entries, drop GO entries,
drop-timer 10s, capture-trigger ids, capture/win honor kill-equivalents 2/1) match the C++ by
value. The reference (`BASELINE`) checkout is pinned at exactly the dispatched SHA; the repo
git HEAD is ahead with later Rust-side work, which is expected.

Five behavioural divergences were found, none of them in the state-machine logic itself but in
the engine integration: (F1) the flag-icon world-state values (2338/2339) are off by one from
the C++ `BG_WS_FLAG_ICON_*` constants; (F2) a flag carrier who logs out / disconnects / leaves
via portal does not drop the flag, stranding it off-field permanently; (F3) the 23s
post-capture flag respawn delay (`BG_WS_FLAG_RESPAWN_TIME`) is collapsed to an instant respawn;
(F4) the WSG flag-room exit portals (triggers 3669/3671) are unhandled; (F5) capture
reputation (factions 890/889, +35) is never awarded. The ledger claims "Missing — owners:
nothing material"; F2/F3/F5 are untracked gaps against that completeness claim.

# Findings

## F1: flag-icon world-states 2338/2339 carry the wrong values [severity: major]
- C++: `BattleGroundWS.h:96-101` (`WSFlagIconStates`: `INACTIVE=0`, `INVISIBLE=1`,
  `VISIBLE=2`) and `BattleGroundWS.cpp:268,320` (pickup → `wsFlagHUDPickedUp = VISIBLE = 2`),
  `:246,192,297,503-505` (drop/capture/return/reset → `INVISIBLE = 1`). Upstream pushes
  worldstate 2338/2339 = **1** when the flag is at base / away, **2** when a carrier holds it.
- Rust: `crates/world-core/src/world.rs:6059-6061` (`WSG_FLAG_ICON_NONE = 0`,
  `WSG_FLAG_ICON_TAKEN = 1`) and `:9689-9694` (`wsg_flag_icon`: `OnBase => 0`,
  `Carried|OnGround => 1`), pushed at `:38266-38272`, `:38294`, `:38307`, `:38354`.
- Difference: every WSG flag-icon worldstate is off by one. At base the client receives 0
  (upstream 1); while carried it receives 1 (upstream 2). Worldstate 2338/2339 drives the
  flag-carrier HUD icon ("the enemy has picked up your flag"); the 1.12 client keys its display
  on the upstream 1/2 values, so the indicator will not light correctly when a flag is taken.
  This is a constant-value mismatch of the kind the audit's hard rule targets (the Rust
  `ICON_NONE/TAKEN` names were invented rather than mirroring `BG_WS_FLAG_ICON_*` values).
  Concrete: pick up the Warsong (horde) flag → upstream sends a `2`, Rust sent a `1`. (This
  finding is about the *values* only. The **id** in the original wording was wrong — an alliance
  player taking the horde flag lights 2339, not 2338 — but that is F7's subject, not F1's; F1 is
  fixed and stays fixed.)
- Suggested fix: model the three `BG_WS_FLAG_ICON_*` values (INACTIVE 0 / INVISIBLE 1 /
  VISIBLE 2) and emit INVISIBLE(1) for OnBase|OnGround and VISIBLE(2) for Carried.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). The invented `ICON_NONE`/
  `ICON_TAKEN` pair is gone; `WSG_FLAG_ICON_INVISIBLE = 1` and `WSG_FLAG_ICON_VISIBLE = 2`
  (crates/world-core/src/world/battlegrounds.rs:3588-3589) mirror `BG_WS_FLAG_ICON_*` by value —
  re-read from `BattleGroundWS.h:96-101`, where `INACTIVE = 0` / `INVISIBLE = 1` / `VISIBLE = 2` —
  and `wsg_flag_icon` maps `OnBase | OnGround → INVISIBLE`, `Carried → VISIBLE`
  (:3455-3460), which is upstream's pickup-sets-VISIBLE / drop-capture-return-reset-sets-INVISIBLE.
  `INACTIVE` is never emitted, matching upstream (it appears in no `SetVariable` call). The three
  direct pushes on the pickup/drop/return edges use the same two consts (:2406, :2421, :2484), so
  there is one spelling.

## F2: a carrier who leaves/logs out does not drop the flag (stuck flag) [severity: major]
- C++: `BattleGroundWS.cpp:348-380` (`RemovePlayer`) — when the leaving/offline player is a
  flag carrier it calls `HandlePlayerDroppedFlag` (online → drop to ground) or, for an offline
  carrier, `ClearFlagCarrier` + `RespawnFlagAtBase` (immediate return). Also reached from
  logout via the BG framework.
- Rust: `crates/world-core/src/world.rs:38995-39007` (`bg_leave_battleground` only far-teleports
  home), the logout `WorldCommand::Logout` path `:7243-7257` (only drains queues), and the
  map-side departure `:48890-48929` (combat-stop / destroy / clear auras, no flag handling).
  The only `drop_flag` trigger is `kill_player` → `wsg_player_died` (`:27937-27940`,
  `:38475-38488`).
- Difference: a flag carrier who disconnects, logs out, or steps through an exit trigger keeps
  the flag in `FlagState::Carried(<absent guid>)` forever — the base flag stays despawned, no
  dropped-flag GO is placed, and no auto-return timer is armed, so the enemy team can never
  recapture or the owner return it for the rest of the match. Concrete: Alliance player grabs
  the Warsong flag, then alt-F4s → the Horde base flag is gone for good and Alliance cannot
  re-take it. Upstream drops/returns it.
- Suggested fix: on player removal from a BG map (logout/disconnect/leave) invoke the WSG drop
  path (`drop_flag` + place dropped GO, or immediate `return_dropped` for a vanished carrier),
  mirroring `RemovePlayer`.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). `BgWsg::player_left`
  (crates/world-core/src/world/battlegrounds.rs:698-714) returns a departing carrier's flag to base,
  and it is reached from **both** ways a player can vanish: the exit portal /
  `BgState::leave_battleground` (:1517) and the map-side departure that logout and disconnect share
  (crates/world-core/src/world.rs:62977, inside the save-and-remove path, before the entity leaves
  the map). That is `BattleGroundWS::RemovePlayer`'s offline-carrier arm — `ClearFlagCarrier` +
  `RespawnFlagAtBase`, an immediate return rather than a ground drop, which is what upstream does for
  a player who is *gone* (the `HandlePlayerDroppedFlag` ground-drop arm is for an online player, and
  in this port that arm is the death path). The base flag can no longer be stranded for the rest of a
  match.

## F3: post-capture flag respawn is instant, not the 23s BG_WS_FLAG_RESPAWN_TIME [severity: minor]
- C++: `BattleGroundWS.h:30` (`BG_WS_FLAG_RESPAWN_TIME = 23 * IN_MILLISECONDS`) and
  `BattleGroundWS.cpp:174-217` (`ProcessPlayerFlagScoreEvent`: both base flags are despawned,
  `m_flagOnRespawn[otherTeamIdx] = true`, `m_flagsTimer[otherTeamIdx] = BG_WS_FLAG_RESPAWN_TIME`)
  → `Update`/`RespawnFlagAtBase(team, true)` (`:44-58`, `:102-122`) respawns the captured flag
  ~23s later with `LANG_BG_WS_F_PLACED` + `BG_WS_SOUND_FLAGS_RESPAWNED`.
- Rust: `crates/world-core/src/world.rs:38348-38354` (`Captured` arm) calls
  `wsg_respawn_base_flag(enemy)` immediately; there is no `BG_WS_FLAG_RESPAWN_TIME` constant,
  no respawn timer, and no "flag respawned" message/sound (grep for `FLAG_RESPAWN_TIME` /
  `flag_on_respawn` returns nothing).
- Difference: after a capture the captured flag reappears on its base instantly instead of
  after 23s, so the next pickup can happen ~23s sooner, and the `LANG_BG_WS_F_PLACED` system
  message + 8232 respawn sound are never emitted. Behaviour-affecting (pickup timing) but small.
- Suggested fix: arm a 23s timer after a capture before re-placing the enemy base flag, and
  play the respawn message/sound, mirroring `m_flagsTimer` + `RespawnFlagAtBase(team, true)`.
- The 23 s timer half was overtaken by an earlier pass; only the announcement and the sound were
  left. Both ids checked by number and against the live DB, not by name:
  `BG_WS_SOUND_FLAGS_RESPAWNED = 8232` (`BattleGroundWS.h:44-52`) and `LANG_BG_WS_F_PLACED = 613`
  (`Language.h:661`) → `select entry, content_default from vanilla.mangos_string where entry = 613`
  = "The flags are now placed at their bases." The line is `CHAT_MSG_BG_SYSTEM_NEUTRAL` and is sent
  once, not per team, and only on the `wasCaptured` path — a plain flag return sends neither.
- Resolution: FIXED — `BgWsg::respawn_base_flag` now takes upstream's `wasCaptured` argument and,
  on that path only, announces and plays the fanfare
  (crates/world-core/src/world/battlegrounds.rs:732-761, callers at :496 (post-capture timer, true)
  and :2381 (flag returned, false); `WSG_SOUND_FLAGS_RESPAWNED` / `WSG_FLAGS_PLACED_MESSAGE` at
  crates/world-core/src/world/battlegrounds.rs:3466-3472). Pinned by
  `world::battlegrounds::tests::the_post_capture_flag_respawn_announcement_matches_its_string_row`.

Fail-first transcript (RED, before the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
error[E0432]: unresolved imports `super::WSG_FLAGS_PLACED_MESSAGE`, `super::WSG_SOUND_FLAGS_RESPAWNED`
    --> crates/world-core/src/world/battlegrounds.rs:3672:9
```

Green (after the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
        PASS [   0.006s] world-core world::battlegrounds::tests::the_post_capture_flag_respawn_announcement_matches_its_string_row
     Summary: 11 tests run: 11 passed
```

## F4: WSG flag-room exit portals (triggers 3669/3671) are unhandled [severity: minor]
- C++: `BattleGroundWS.cpp:403-414` (`HandleAreaTrigger` cases 3669 horde / 3671 alliance):
  the matching-faction player calls `LeaveBattleground()`; a wrong-faction player gets
  `LANG_BATTLEGROUND_ONLY_{HORDE,ALLIANCE}_USE`.
- Rust: `crates/world-core/src/world.rs:39598-39611` handles only the capture triggers 3646/3647
  for WSG; AB (3948/3949) and AV exit triggers are wired, but 3669/3671 appear nowhere
  (grep for `3669`/`3671` returns nothing).
- Difference: a WSG player cannot leave the match early by stepping into the flag-room exit
  portal — they remain until the match ends and the linger/port-out fires. AB/AV players can.
  Minor (no incorrect state, just a missing manual-exit affordance + missing wrong-faction
  notification).
- Suggested fix: add WSG exit-trigger ids 3669/3671 to the area-trigger dispatch with the
  faction gate, calling `bg_leave_battleground`.
- Resolution: FIXED (ledger evidence copied back and re-verified 2026-08-02).
  `crates/world-core/src/world.rs:52718-52737` gates one shared exit-portal dispatch on
  `(mode, trigger)`, with `AT_WSG_ALLIANCE_EXIT = 3671` / `AT_WSG_HORDE_EXIT = 3669`
  (:10764-10765) — ids by number against `BattleGroundWS.cpp:403-414`, where **3671 is Alliance and
  3669 is Horde**, the reverse of numeric order and the easy thing to transpose. A matching-faction
  player is far-teleported out via `BgState::leave_battleground`; a wrong-faction one gets
  `bg_wrong_faction_exit_notice` and stays, which is upstream's `LeaveBattleground()` /
  `SendNotification(LANG_BATTLEGROUND_ONLY_{HORDE,ALLIANCE}_USE)` split. The notification *text* was
  wrong for all three battlegrounds — it matched no `mangos_string` row — and is fixed under
  `bg__BattleGroundAV#F6`.

## F5: WSG capture reputation (factions 890/889, +35) is never awarded [severity: minor]
- C++: `BattleGroundWS.cpp:182` (`RewardReputationToTeam(team == ALLIANCE ? 890 : 889,
  m_reputationCapture, team)`) and `BattleGroundWS.h:36-37` (`BG_WS_NORMAL_FLAG_CAPTURE_REPUTATION
  = 35`). Each capture grants the scoring team +35 with Silverwing Sentinels (890) / Warsong
  Outriders (889).
- Rust: `crates/world-core/src/world.rs:38348-38368` (`Captured` arm) rewards bonus honor and
  updates the scoreboard but issues no reputation; grep for `890`/`889`/WSG capture rep finds
  nothing. (The rep machinery exists — AB rewards 509/510 per the ledger.)
- Difference: WSG captures yield no faction reputation. Affects only reputation progress with
  the two WSG factions; no combat/match-state effect. Minor.
- Suggested fix: in the `Captured` arm, reward the scoring team +35 rep with 890 (Alliance) /
  889 (Horde), mirroring `RewardReputationToTeam`.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). `wsg_reward_reputation`
  (crates/world-core/src/world/battlegrounds.rs:806-822) pays every player of the scoring team, called
  from the `Captured` arm. Factions re-read by number from `BattleGroundWS.cpp:182`
  (`RewardReputationToTeam(team == ALLIANCE ? 890 : 889, m_reputationCapture, team)`) — **890
  Silverwing Sentinels for Alliance, 889 Warsong Outriders for Horde**, an easy pair to transpose;
  the port's consts are `WSG_REP_FACTION_ALLIANCE = 890` / `WSG_REP_FACTION_HORDE = 889`
  (:3604-3605). The amount comes from `wsg_capture_reputation(weekend)` — 35 normally, 45 on the Call
  to Arms weekend — so this finding and F6 share one value rather than two.

## F6: Call-to-Arms weekend WSG reward values not applied [severity: minor]
- C++: `BattleGroundWS.cpp:527-530` (`Reset`) — `m_reputationCapture`, `m_honorWinKills` and
  `m_honorEndKills` take the weekend values when `BattleGroundMgr::IsBgWeekend(GetTypeId())`
  (`BattleGroundMgr.cpp:720-724` → `sGameEventMgr.IsActiveHoliday(HOLIDAY_CALL_TO_ARMS_WS)`):
  `BG_WS_WEEKEND_FLAG_CAPTURE_REPUTATION` 45 / `BG_WS_WEEKEND_WIN_KILLS` 3 /
  `BG_WS_WEEKEND_MAP_COMPLETE_KILLS` 4, versus the normal 35 / 1 / 2 (`BattleGroundWS.h:36-41`).
- Rust: the three values are compile-time constants with no weekend arm —
  `crates/world-core/src/world/battlegrounds.rs:2949` `WSG_CAPTURE_REPUTATION = 35`,
  `crates/world-core/src/world.rs:10743-10744` `WSG_HONOR_CAPTURE_KILLS = 2` /
  `WSG_HONOR_WIN_KILLS = 1`. No `IsBgWeekend` call exists (`rg 'IsBgWeekend|bg_weekend'` → 0 hits).
- Difference: during a Warsong Gulch Call-to-Arms weekend the port pays the off-weekend
  reputation and win/end honor. Measured duty cycle: `vanilla.game_event` entry 19 (holiday 284)
  runs `length` 6240 of every `occurence` 30240 minutes = **20.6 % of wall-clock time**, so this is
  not a rare edge. The `IsActiveHoliday` infrastructure the fix needs already exists
  (`crates/world-core/src/game_events.rs:275` `is_active_holiday`, reached from the map task at
  `crates/world-core/src/world.rs:63949` `holiday_active`).
- Suggested fix: resolve `is_active_holiday(HOLIDAY_CALL_TO_ARMS_WS = 284)` at match construction
  and select the weekend triple, mirroring `BattleGroundWS::Reset`. Same gap as
  `bg__BattleGroundAB#F1` (AB) and `bg__BattleGroundAV#F8` (AV) — fix all three together.
- **Correction, verified by reading the oracle**: this is a *pair*, not a triple, and the port's
  `WSG_HONOR_CAPTURE_KILLS = 2` is not one of the three. The flag-capture honor upstream is a
  literal `RewardHonorToTeam(GetBonusHonorFromKill(2), team)` (`BattleGroundWS.cpp:185`), never
  `m_honorEndKills`. Only `m_reputationCapture` (35 → 45) and `m_honorWinKills` (1 → 3) are live.
- Suspected upstream bug (replicated by omission): `m_honorEndKills` is dead. It is initialised in
  the constructor (`BattleGroundWS.cpp:28`) and assigned in `Reset` (`:530`) and then **never read**
  — `grep -rn m_honorEndKills src/` over the whole classic tree returns exactly those two writes
  plus its declaration (`BattleGroundWS.h:256`). `BG_WS_{NORMAL,WEEKEND}_MAP_COMPLETE_KILLS` (2/4)
  therefore pay nothing upstream, so the port deliberately grows no counterpart; the omission is
  documented at the `WSG_HONOR_WIN_KILLS_WEEKEND` const.
- Resolution: FIXED — `wsg_capture_reputation(weekend)` 35/45 and `wsg_win_kills(weekend)` 1/3
  (crates/world-core/src/world/battlegrounds.rs:856-873, consts at :3253-3266), read off the
  per-match latched `BgShared::is_weekend` (:1293-1298) at the capture
  (crates/world-core/src/world/battlegrounds.rs:2424-2431) and win
  (:2450-2456) sites. Pinned by
  `world::battlegrounds::tests::warsong_gulch_weekend_raises_the_capture_reputation_and_win_honor`.
- Resolution: the dead `m_honorEndKills` recorded above is no longer replicated. Both Warsong Gulch
  end paths (a capture win, and a premature or GM end) now pay both teams the map-completion honor
  (2 kills, 4 on the weekend) after the winners' bonus, as Arathi Basin and Alterac Valley do.
  Upstream bug filed as U135 in `docs/porting/UPSTREAM_BUGS.md`; fixed in 16c6d03f.

## F7: the flag-carrier HUD is keyed to the flag's owner, not the carrier [severity: major]
- C++: every write to the HUD pair is `SetVariable(wsFlagHUDPickedUp[teamIdx], ..)` where `teamIdx`
  is the **acting player's** team index — `ProcessPlayerFlagScoreEvent` (`BattleGroundWS.cpp:192`,
  the scoring team), `HandlePlayerDroppedFlag` (`:246`, the dropping team),
  `ProcessFlagPickUpFromBase` (`:268`) and `ProcessDroppedFlagActions` (`:297`, `:320`). The array
  is `wsFlagHUDPickedUp[] = { BG_WS_STATE_FLAG_ALLIANCE, BG_WS_STATE_FLAG_HORDE }`
  (`BattleGroundWS.h:149`), i.e. `{ 2339, 2338 }`. Note the flag-state writes right next to them
  use `wsFlagPickedUp[otherTeamIdx]` — the two arrays are deliberately indexed differently.
- Rust: `crates/world-core/src/world/battlegrounds.rs` derived all of them from the **flag's owner**
  instead — the on-join snapshot (`:602-611`), `WsgEvent::FlagTaken` (`:2417`) and
  `WsgEvent::Captured` (`:2493-2497`). A carrier always holds the *enemy* base flag, so owner and
  carrier are always opposites and the icon lit was always the wrong one.
- Second, independent gap found alongside it: `WsgEvent::FlagDropped` (`:2471-2483`) broadcast **no**
  world state at all, so a dropped flag left the carrier indicator lit for the rest of the match
  (nothing else clears it before that team's next capture). Upstream clears it at `:246`.
- Difference: the client's "your flag is taken / we have their flag" indicator lights on the wrong
  faction for the entire match, and never goes out on a drop.
- Resolution: FIXED (2026-08-05, upstream `2d55ee392`). `wsg_flag_world_state(flag_owner)` is now
  `wsg_carrier_hud_world_state(carrier)`, the three sites pass the carrying team, and the
  `FlagDropped` arm broadcasts `INVISIBLE` for the dropper's team. The `FlagReturned` HUD write is
  additionally gated on a player actor: upstream writes the HUD only in
  `ProcessDroppedFlagActions`' own-flag arm (`:297`), never in `RespawnDroppedFlag` (`:125-146`) or
  `RespawnFlagAtBase` (`:102-122`), so an unattended drop-timer return must not dim a team's icon
  while one of its players still carries the enemy flag. Pinned by
  `world::battlegrounds::tests::{the_wsg_flag_hud_is_indexed_by_the_carriers_team_not_the_flags_owner,
  a_dropped_wsg_flag_dims_the_carriers_hud_icon,
  a_timed_out_wsg_flag_return_leaves_the_other_teams_carrier_icon_alone}` — each driven by an
  alliance carrier holding the horde flag, so carrier and owner never coincide.

Fail-first transcript (RED, before the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
error[E0432]: unresolved imports ... `super::wsg_capture_reputation`, `super::wsg_win_kills`
    --> crates/world-core/src/world/battlegrounds.rs:3511:9
```

Green (after the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(battlegrounds)'
        PASS [   0.002s] world-core world::battlegrounds::tests::warsong_gulch_weekend_raises_the_capture_reputation_and_win_honor
     Summary: 5 tests run: 5 passed
```

# Ledger & tag discrepancies
- The BattleGrounds ledger row (UPSTREAM_SYNC.md:57) marks WSG **ported** with "Missing —
  owners: nothing material". F2 (stuck flag on carrier leave), F3 (the 23s post-capture
  respawn), and F5 (capture reputation) are in-scope behaviours not represented in the port and
  not listed anywhere — untracked gaps against the completeness claim. The note's enumerated
  WSG surface ("carrier auras 23333/23335, base-flag despawn-while-carried, capture … → score +
  bonus honor, the dropped-flag 10s ground window with relay/return, the SMSG_UPDATE_WORLD_STATE
  scoreboard, first-to-3 win + win bonus + linger + port-out") is all present and faithful.
- Dispatch said the post-capture respawn was "30s" and the flag respawn "30s"; the C++ value is
  `BG_WS_FLAG_RESPAWN_TIME = 23s` (`BattleGroundWS.h:30`). The audit is against 23s.
- Worldstates `BG_WS_STATE_FLAG_PICKED_UP_FLAG_STATE_ALLIANCE/HORDE` (1545/1546) are not modeled
  in Rust. In the C++ they are only zeroed in `Reset` and on win and never set non-zero during
  play (effectively vestigial), so their absence is immaterial — noted, not a finding.
- The provenance tags checked (`world.rs:6038-6065`, `bg_wsg.rs:14-20`) point at the correct
  C++ symbols and the GO entries / capture-count worldstates / drop-timer / honor kill-counts /
  carrier-aura ids all match by value; only the flag-icon values (F1) were invented rather than
  mirrored.

# Untestable
- No golden / wire byte test pins the WSG `SMSG_UPDATE_WORLD_STATE` values, so F1 (the off-by-one
  icon values) is not caught by an automated test. The `bg_wsg.rs` unit tests cover the pure
  state machine (pickup/capture/return/drop/win) and pass, but they exercise no worldstate,
  honor, reputation, timer, or carrier-leave behaviour — exactly the surface where F1–F5 live.
  TEST_CMD: none supplied; `bg_wsg` unit tests are state-machine-only and green.
- No longer true as of F7 (2026-08-05): the three `world::battlegrounds::tests` listed under F7 read
  `SMSG_UPDATE_WORLD_STATE` off the wire and assert both the id and the value, so the icon ids
  (2338/2339) and the `BG_WS_FLAG_ICON_*` values (1/2) are now pinned by test.

# Coverage
- C++ symbols in slice: BattleGroundWS::{Update, StartingEventOpenDoors, AddPlayer,
  RespawnFlagAtBase, RespawnDroppedFlag, GetFlagState, ProcessPlayerFlagScoreEvent,
  HandlePlayerDroppedFlag, ProcessFlagPickUpFromBase, ProcessDroppedFlagActions,
  HandlePlayerClickedOnFlag, RemovePlayer, HandleAreaTrigger, HandleGameObjectCreate,
  HandleEvent, Reset, EndBattleGround, HandleKillPlayer, UpdatePlayerScore, GetPrematureWinner}
  + the WSWorldStates/WSSpells/WSTimers/WSGameObjects/WSAreaTriggers/WSVariables enums.
  Mapped via `bg_wsg.rs` + `world.rs` `wsg_*`: all except RemovePlayer-on-leave (F2 gap),
  the 23s respawn branch of Update/RespawnFlagAtBase (F3 gap), the 3669/3671 portal arms of
  HandleAreaTrigger (F4 gap), and the capture-rep line (F5 gap). UpdatePlayerScore /
  BattleGroundWGScore (per-player flagCaptures/flagReturns) have no Rust counterpart, but there
  is no SMSG_PVP_LOG_DATA end-screen anywhere in the BG framework — a framework-level absence,
  not WSG-specific, hence noted rather than filed.
- Delegated (wow_srp/gtker): none in this slice (worldstate sends are hand-built via
  `send_world_state_to`; no gtker model on the WSG path).
- Tests run: `bg_wsg` unit tests (state machine) — green; no wire/worldstate golden tests exist.
