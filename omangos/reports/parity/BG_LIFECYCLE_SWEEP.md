---
area: game/BattleGround (lifecycle — queue/start/end/honor/AFK/leave; NOT per-BG scoring)
slice: BattleGround.cpp/.h start+end+reward, BattleGroundQueue.cpp invite/bracket, BattleGroundHandler.cpp join/port
cpp_root: ../mangos-classic
baseline: CMaNGOS classic (BattleGround/* as checked out)
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-22
---

# Summary
The battleground lifecycle is faithfully ported in the common cases: the 2-minute door
countdown, the 80s invite-accept timeout, the level-bracket function, the win/loss mark+quest
reward spells (and the correct ABSENCE of any flat win-honor in classic), the deserter gate on
join/port, the deserter-on-leave debuff, premature-finish, and the port-out flow all match the
oracle. Two real constant/announcement divergences exist: (F1) the start-countdown fires an extra
"begins in 2 minutes" announcement that classic deliberately suppresses (message id 0), and (F2)
the post-end scoreboard linger is 1 minute but the oracle's TIME_TO_AUTOREMOVE is 2 minutes — a
wire-visible field. The AFK auto-report/auto-remove mechanic (F4 in the brief) does NOT exist in
CMaNGOS classic and is therefore not a porting gap. Several minor cosmetic announcement gaps
(invite reminder at 60s, premature-finish countdown text) are noted but non-behavioral.

# Findings

## F1: Spurious "begins in 2 minutes" start announcement [severity: minor]
- C++: BattleGround.cpp:252-255, :382-391 (`BattleGround::Update` start system) — the four start
  events are 2m/1m/30s/begin, but `m_startMessageIds[BG_STARTING_EVENT_FIRST] = 0`, so the FIRST
  event (the 2-minute mark) sends NO chat line; it only closes the doors. The announced beats are
  therefore exactly: "1 minute" (LANG_BG_WS_START_ONE_MINUTE), "30 seconds"
  (LANG_BG_WS_START_HALF_MINUTE), then "has begun" (LANG_BG_WS_HAS_BEGUN).
- Rust: crates/world-core/src/world.rs:44238-44241 (`tick_bg_warmup`) — bit 0 fires
  "The Battle for {bg} begins in 2 minutes." immediately at warmup start.
- Difference: our match start sends one extra system message ("begins in 2 minutes") that the
  retail 1.12 client never received. The 1m / 30s / "has begun" beats are otherwise correct.
- Suggested fix: drop the `announced & 0b001` "2 minutes" announcement (keep the bit reserved or
  collapse to two beats); match the oracle's message-id-0 first event.
- Resolution: done as suggested (`dd2cec84`). The warmup countdown now announces only three beats —
  `crates/world-core/src/world/battlegrounds.rs:382-394` has `if remaining <= 60 && announced &
  0b010 == 0` (`BgStartPhase::OneMinute`) and `if remaining <= 30 && announced & 0b100 == 0`
  (`BgStartPhase::HalfMinute`), with `BgStartPhase::Begun` fired at `battlegrounds.rs:363-366` when
  the doors open; there is no `announced & 0b001` arm left, and the comment at
  `battlegrounds.rs:379-381` records why (`m_startMessageIds[FIRST] = 0`, only sent
  `if (m_startMessageIds[FIRST])`). NOTE: the code moved out of `world.rs` into
  `world/battlegrounds.rs` since this finding was written, so the `- Rust:` line above cites a file
  that no longer holds it.

## F2: Post-end scoreboard linger is 1 minute, oracle is 2 minutes [severity: major]
- C++: BattleGround.h:94 `TIME_TO_AUTOREMOVE = 120000` (ms = 2 minutes); BattleGround.cpp:768
  `m_endTime = TIME_TO_AUTOREMOVE` and :853 sends it in the STATUS_IN_PROGRESS packet at end —
  i.e. the autoleave time is wire-visible to the client after EndBattleGround.
- Rust: crates/world-core/src/world.rs:7347-7349 `WSG_END_LINGER = Duration::from_mins(1)`, used
  by both the normal end and `bg_end_premature` (world.rs:44378) to set `bg_end_at`. The doc
  comment itself cites `TIME_TO_AUTOREMOVE` but the value is half.
- Difference: players are ported out of the finished battleground after 60s instead of 120s; the
  scoreboard-linger window is halved. If our SMSG_BATTLEFIELD_STATUS / MSG_PVP_LOG_DATA end packet
  carries the autoleave time, the client also shows the wrong countdown.
- Suggested fix: change `WSG_END_LINGER` to `Duration::from_secs(120)` (rename to match the shared
  TIME_TO_AUTOREMOVE; it is not WSG-specific).
- Resolution: value fixed (`dd2cec84`); the rename was not taken.
  `crates/world-core/src/world/battlegrounds.rs:3611` is now
  `pub(crate) const WSG_END_LINGER: Duration = Duration::from_mins(2);` — 120 s, matching
  `TIME_TO_AUTOREMOVE = 120000` (BattleGround.h:94) — and its doc comment at
  `battlegrounds.rs:3608-3610` states it is shared by every battleground. It is what sets `end_at` on
  the normal end (`battlegrounds.rs:1447`) and on each premature/objective end
  (`battlegrounds.rs:2519, 2569, 2712`), so players linger the full two minutes. DISTRUSTED THE NAME,
  CHECKED THE NUMBER: the constant is still called `WSG_*` but is used by AB and AV as well, which is
  the residual the suggested rename would have removed — cosmetic, no behaviour attached.

## F3: No invite reminder at the 60s mark [severity: minor]
- C++: BattleGroundQueue.cpp:456,:962 + BattleGround.h:92 `INVITATION_REMIND_TIME = 60000` — a
  reminder STATUS_WAIT_JOIN packet is re-sent partway through the 80s window
  (INVITE_ACCEPT_WAIT_TIME - INVITATION_REMIND_TIME) so the prompt re-appears.
- Rust: crates/world-core/src/world.rs:12163 `expire_battleground_invites` only fires the final
  80s timeout; there is no intermediate reminder re-send.
- Difference: an invited player gets the prompt once and the final timeout, but not the mid-window
  re-prompt. Cosmetic — the 80s accept window itself is correct (F-brief item 2 = MATCH).
- Suggested fix: optionally re-send the STATUS_WAIT_JOIN packet once at the 60s-remaining mark.
- Resolution: done (`c2375f79`), at the 60 s ELAPSED mark, which is where upstream puts it — the
  suggested-fix line above says "60s-remaining", but BattleGroundQueue.cpp:456 schedules the
  `BgQueueInviteEvent` at `INVITATION_REMIND_TIME` (60000 ms) INTO the 80 s window.
  `expire_battleground_invites` (`crates/world-core/src/world/battlegrounds.rs:4144-4172`) re-sends
  `SMSG_BATTLEFIELD_STATUS` once per invitee when
  `!bg_match.reminded && elapsed >= remind && elapsed < timeout`, then sets the one-shot
  `bg_match.reminded` (`crates/world-core/src/bg.rs:548-550`). The payload is
  `BgStatusKind::Invited { seconds: INVITE_WAIT_SECS - INVITE_REMIND_SECS }` = 20 s, and
  `bg::status_body` multiplies it out to 20000 ms on the wire (`crates/world-core/src/bg.rs:284`),
  matching BattleGroundQueue.cpp:962's
  `INVITE_ACCEPT_WAIT_TIME - INVITATION_REMIND_TIME`. Constants checked by number against
  BattleGround.h:92-93: `INVITE_REMIND_SECS = 60` (`world.rs:1344`) and `INVITE_WAIT_SECS = 80`
  (`world.rs:1341`).

# Acknowledged divergences (verified MATCH / faithful translation)

- Start door delay: BG_START_DELAY_2M = 120000 (BattleGround.h:103) == `BG_WARMUP =
  Duration::from_mins(2)` (world.rs:192). MATCH. (Brief item 1 timer constant.)
- Invite-accept timeout: INVITE_ACCEPT_WAIT_TIME = 80000 (BattleGround.h:93) == `INVITE_WAIT_SECS
  = 80` (world.rs:195), enforced in `expire_battleground_invites`. MATCH. (Brief item 2.)
- End reward spells: RewardMark/RewardQuestComplete (BattleGround.cpp:839-843, :903-923, :1038)
  cast SPELL_{WS,AB,AV}_MARK_{WINNER,LOSER} (winner=3 marks, loser=1) + the win quest-credit spell
  to winners only; our `bg_reward_end_of_match` (world.rs:44260-44321) casts the identical spell
  ids (24951/24950/43483 WS, 24953/24952/43484 AB, 24955/24954/43475 AV) winner/loser/winners.
  MATCH. (Brief item 3.)
- NO flat win/loss honor or reputation in classic EndBattleGround: BattleGround.cpp:705-855 awards
  NO RewardHonorToTeam/RewardReputationToTeam at end (honor/rep come only from kills + objective
  bonus-honor during the match, ported in bg_wsg/bg_ab/bg_av). Our end-of-match also awards none.
  MATCH — note the F-brief's "winner/loser honor + reputation" at end does not exist in classic.
- Win sound: PlaySoundToTeam(SOUND_{ALLIANCE,HORDE}_WINS, winner) to the winning team only
  (BattleGround.cpp:725,:735) == 8455/8454 sent to winners only (world.rs:216-217,:44296-44307).
  MATCH.
- AV end-message suppression: `winmsg_id && GetTypeId()!=AV` (the winner SendMessageToAll is
  skipped for AV) == our `if bg_type != AlteracValley` (world.rs:44314). MATCH.
- Level bracket: `(playerLevel - bg->GetMinLevel())/10`, clamp to BG_BRACKET_ID_LAST=5
  (BattleGroundMgr.cpp:874-885, BattleGround.h:162) == `bracket_of` `(level-min_level)/10 .min(5)`
  (bg.rs:181-183). MATCH for all reachable levels (cap 60 → max bracket 5). See L&T note on the
  oracle's `> MAX_BATTLEGROUND_BRACKETS(6)` off-by-one (unreachable). (Brief item 5.)
- Minimum-to-start / premature finish: STATUS_IN_PROGRESS + a team < GetMinPlayersPerTeam starts
  m_prematureCountDownTimer = GetPrematureFinishTime(), ends with GetPrematureWinner, resets on
  refill (BattleGround.cpp:317-349). Our `tick_bg_premature_finish` (world.rs:44327-44371) reads
  `min_per_team()` (AV 20 / WSG 5 / AB 8, bg.rs:54-60), the config premature_finish_timer, ends
  with the larger team (draw = no winner), resets on refill. MATCH on mechanics. (Brief item 5.)
- Join validation: deserter gate, no-double-queue, level range, in-BG ignore
  (BattleGroundHandler.cpp:119,:148-164) — deserter is gated at the session seam (server.rs:1016-
  1035 for both JOIN and PORT-EnterBattle, querying map.battleground_deserter via the
  STATUS_DESERTERS -2 reply), double-queue + level range in `handle_battleground_request`
  (world.rs:12069-12074). MATCH. (Brief items 5/6.)
- Deserter-on-leave: Player.cpp:17976-17988 casts SPELL_ID_BATTLEGROUND_DESERTER (26013) when
  leaving a STATUS_IN_PROGRESS/WAIT_JOIN BG, gated on CONFIG_BOOL_BATTLEGROUND_CAST_DESERTER and
  !GM == `bg_leave_battleground` (world.rs:44164-44199): casts 26013 when `cast_deserter` &&
  on a live (non-ended) BG && !GM. MATCH. (Brief item 6.)
- Port out / leave: exit area triggers AT_WSG_*/AT_AB_* and the end-of-match auto port-out
  (`wsg_port_out_if_ended` world.rs:43490, `bg_leave_battleground`, exit-trigger arms at
  world.rs:45396-45447) teleport the player to their stored home (BattleGroundEntryPoint). MATCH.
- Clear chat-AFK flag on entry: BattleGround.cpp:1230-1232 (AddPlayer toggles off chat-AFK) — a
  trivial flag clear; observably immaterial to lifecycle. (See F4.)

# Needs-data / not-applicable

## F4 (brief item 4): BG AFK auto-report / auto-remove does NOT exist in CMaNGOS classic
- C++: the ONLY "afk" reference in the whole BattleGround/ tree is BattleGround.cpp:1230-1232,
  which clears the player's *chat* AFK flag on entering. There is no StartTimeAFK, no
  m_AFKReportedList, no ReportPvPAFK / CMSG report opcode, no idle-removal threshold, no
  report-count. (`grep -rin afk BattleGround/*` returns only those 3 lines; no PvP-AFK opcode in
  Server/Opcodes.cpp.) The AFK-report-and-kick mechanic is a TBC+ addition.
- Rust: correctly absent.
- VERDICT: NOT a porting gap — the brief's "AFK threshold + report-count to remove" mechanic is
  not present in the classic oracle. NEEDS-DATA only in the sense that there is nothing to port.

# Ledger & tag discrepancies
- bg.rs:171-183 `bracket_of` clamps with `.min(5)`; the oracle clamps with
  `bracket_id > MAX_BATTLEGROUND_BRACKETS` (=6, BattleGround.h:165) returning BG_BRACKET_ID_LAST.
  The oracle thus would return an out-of-range bracket 6 for a hypothetical bracket_id==6; our
  `.min(5)` is stricter/safer. Unreachable at level cap 60 (max bracket = 5), so behaviorally
  identical. Our clamp is the more-correct one; no fix needed — note only.
- world.rs:7347-7349: `WSG_END_LINGER` is named per-WSG but is the shared TIME_TO_AUTOREMOVE used
  by AB/AV ends too; the doc comment cites TIME_TO_AUTOREMOVE while the value (1 min) disagrees
  with the cited constant (2 min). See F2.

# Out of scope
- Per-BG scoring/objective rules (WSG flag captures, AB resources, AV reinforcements) — audited
  separately (bg_wsg.rs / bg_ab.rs / bg_av.rs).
- Eluna OnBGStart/OnBGEnd — Do-NOT-port; our `PendingPluginEvent::BgStart/BgEnd` is the WASM
  plugin equivalent, not the audited Eluna path.
- pvpstats_battlegrounds/pvpstats_players DB rows (BattleGround.cpp:746-835) — optional
  statistics behind CONFIG_BOOL_BATTLEGROUND_SCORE_STATISTICS, not lifecycle; not ported (note).

# Coverage
- C++ lifecycle symbols in slice: BattleGround::Update (start+premature systems), EndBattleGround,
  RewardMark/RewardQuestComplete/RewardSpellCast, RewardHonorToTeam/RewardReputationToTeam (used
  by scoring not end), RemovePlayerAtLeave/Player::LeaveBattleground, CanJoinToBattleground,
  HandleBattlemasterJoinOpcode, HandleBattleFieldPortOpcode, HandleLeaveBattlefieldOpcode,
  BattleGroundQueue invite/bracket, GetBattleGroundBracketIdFromLevel. ~14 symbols; all mapped to
  bg.rs / world.rs via upstream: tags except where mechanic is absent (F4).
- Delegated (wow_srp/gtker): SMSG_BATTLEFIELD_STATUS / SMSG_BATTLEFIELD_LIST are hand-serialized
  in bg.rs (the gtker typed message is deliberately bypassed — status id is u32 not u8, cleared
  form differs; documented bg.rs:254-259). Golden byte tests present and passing for the invited
  and cleared status layouts + the PVP_LOG_DATA score field order (bg.rs tests:736-800). No
  separate golden test for the InProgress(autoleave) layout — minor (covered by the same body fn).
- Tests run: none (read-only audit; cargo not invoked). Existing bg.rs unit tests reviewed by
  inspection — they pin bracket math, match-pop minimums, double-queue, and the wire layouts.

# Counts
Findings: 3 (0 critical / 1 major / 2 minor). Not-applicable: 1 (AFK, absent in classic).
Verified MATCH: ~16 lifecycle mechanics/constants. Ledger/tag notes: 2.

---

## Fix history (2026-06-22, all on `main`)

HISTORICAL. Each finding's `- Resolution:` bullet above carries the re-verified 2026-08-02 evidence
and today's `file:line`; the BG lifecycle code has since moved from `world.rs` into
`world/battlegrounds.rs`.

Re-verified F1/F2 against `BattleGround.cpp` + `BattleGround.h`. AB/AV/WSG match rules are covered in
their own sweep reports (both PARITY).

- **F2 — FIXED** (`dd2cec84`). `WSG_END_LINGER` is now 2 min, matching `TIME_TO_AUTOREMOVE = 120000 ms`
  (also the value sent in the in-progress status packet). Players no longer port out a minute early.
- **F1 — FIXED** (`dd2cec84`). The countdown no longer announces "begins in 2 minutes" — classic
  suppresses the first start-event message (`m_startMessageIds[FIRST] = 0`); only 1 min / 30 s / begun
  are announced.
- **F3 — FIXED** (`c2375f79`). The invite is now re-sent once at `INVITATION_REMIND_TIME` (60 s),
  showing the remaining accept time (`INVITE_ACCEPT_WAIT_TIME - INVITATION_REMIND_TIME` = 20 s), via a
  one-shot `BgMatch.reminded` flag in the invite-expiry sweep.
- **F4 — N/A.** Classic has no BG AFK auto-report/auto-remove; our omission is faithful.

Status: BG lifecycle at parity (F1/F2 fixed; F3 a cosmetic reminder, F4 not a vanilla mechanic).
