---
area: handlers
slice: handlers__MiscHandler — AreaTrigger, TogglePvP, ResurrectResponse, StandStateChange, SetSelection, SetActionButton, Logout flow
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-15
---

# Summary
The implemented handlers are faithful where present. `HandleAreaTriggerOpcode`
(taxi guard, in-volume range check, exploration credit, tavern rest),
`HandleStandStateChangeOpcode` (0–3 validation, ANIM/STANDING aura interrupt,
seated-state polarity), and `HandleSetActionButtonOpcode` (24-bit action /
type split, MAX_ACTION_BUTTONS clamp, async persistence) match the C++
behavior and are correctly tagged. The selection map is present but only
server-side. The logout flow and three opcodes were the gaps: logout was
**unconditionally instant** (no 20s timer, no combat/duel/jump denial, no
logout-stun, always sends Success/Instant on the wire) — F1 is now closed
except for the sit gate split out as F7, see F1's `Resolution:`; `CMSG_TOGGLE_PVP` /
`CMSG_SET_PVP`, `CMSG_RESURRECT_RESPONSE`, `CMSG_LOGOUT_CANCEL`, and
`CMSG_SET_TARGET` are unhandled (they warn, never silently pass — good).
`HandleSetSelectionOpcode` stores the target only in the server `selections`
map and never writes the visible `UNIT_FIELD_TARGET`, so observers cannot see
who a player targets. None of these gaps is enumerated under a "Missing —
owners" task in the ledger, so they are untracked-gap findings.

**2026-08-01 residual sweep** (pass scoped to `bin/vanilla-world/src/{server,gmticket,query}.rs`).
F2, F3 and F5 were fixed by earlier passes without a Resolution being recorded; each has now been
re-verified against the oracle at HEAD and closed on that evidence. F3 also carried a mis-scope —
**there is no `CMSG_SET_PVP` opcode in 1.12** (see the finding). F4 is mostly closed by
`DISPATCH_COVERAGE_OPCODES#F17` but is deliberately left open for its last sliver (the non-player
mover mirror). F6 stays open and is world-core work. The summary paragraph below is as filed and is
now stale in the places the findings say so.

# Findings

## F1: Logout is always instant — no 20s timer, no combat/duel/jump denial [severity: major]
- C++: src/game/Entities/MiscHandler.cpp:279-309 (`HandleLogoutRequestOpcode`)
  + src/game/Server/WorldSession.h:284-287 (`ShouldLogOut` = `currTime >= _logoutTime + 20`).
  Logout is denied (`cantLogout`) when `IsInCombat() || duel ||
  MOVEFLAG_JUMPING|FALLINGFAR`; instant only when `PLAYER_FLAGS_RESTING ||
  IsTaxiFlying() || security >= CONFIG_UINT32_INSTANT_LOGOUT`; otherwise the
  player sits stunned (`SetStunnedByLogout(true)`) and leaves the world 20s
  later via `LogoutRequest(time(nullptr))` + the session-update tick.
  The wire fields are `result = cantLogout?1:0`, `speed =
  (instLogout && !cantLogout)?1:0`.
- Rust: bin/vanilla-world-server/src/server.rs:793-794 (request returns `true`
  unconditionally) and :601-611 (the loop sends
  `SMSG_LOGOUT_RESPONSE { Success, Instant }` then `SMSG_LOGOUT_COMPLETE`
  immediately and exits to character select). No `selections`/combat/duel/jump
  check, no sit timer, no logout-stun, no rested/security gating.
- Difference: a player can `CMSG_LOGOUT_REQUEST` while in combat or a duel and
  the server logs them out instantly; the client expected the response field
  `result=1` ("you cannot logout now") and to stay in-world. Conversely a
  normal (non-rested, out-of-town) logout that the C++ delays 20 seconds with
  a root happens instantly here — a free combat-log/escape and a missing sit
  animation. The wire response always claims `Instant` regardless of state.
- Suggested fix: gate the response on combat/duel/jump (deny → `result=1`,
  keep the session in-world) and on rested/town/security (instant), and for
  the ordinary case schedule a 20s deferred logout with a movement root,
  mirroring `LogoutRequest`/`ShouldLogOut`. Do NOT apply.
- Resolution: the timer / instant / combat+duel arms had already landed
  (`bin/vanilla-world/src/server.rs`, the `logout_state` + `set_logout_stun` +
  20 s `tokio` sleep path); this pass closed the three arms that had not.
  The inline decision is now the pure, unit-tested `LogoutState::request` /
  `LogoutState::cancel` state machine
  (`bin/vanilla-world/src/server.rs:739-826` — `LOGOUT_COUNTDOWN`:742,
  `LogoutAction`:748, `LogoutState`:762, `impl`:767), driven from the in-world
  loop at `bin/vanilla-world/src/server.rs:1245-1283`. Fixed:
  (a) **the `MOVEFLAG_JUMPING | MOVEFLAG_FALLINGFAR` (0x2000 | 0x4000) arm of
  `cantLogout`** — the session now tracks the client's last movement flags the
  way upstream refreshes `Player::m_movementInfo`
  (`reported_jump_or_fall`, `bin/vanilla-world/src/server.rs:3492-3501`, fed
  from the loop at `:1026-1028`; the `ProcessMovementInfo` reject — an absolute
  transport offset — leaves the tracked flags untouched, as upstream does);
  (b) **`cantLogout` → `LogoutRequest(0)`** — a refused request now disarms a
  countdown started earlier, so a player pulled into combat mid-countdown no
  longer drops out of the world when the 20 s elapse (this was a free
  combat-log);
  (c) **`HandleLogoutCancelOpcode`'s unconditional `SetStunnedByLogout(false)`**
  — the cancel released the sit/root only when a countdown was pending, which
  left a player rooted forever after (b)'s refusal; upstream's
  `Unit::SetStunned` takes its body unconditionally for the logout case
  (`(logout && !apply)`), so the release is now unconditional.
  The instant arm (`PLAYER_FLAGS_RESTING` = 0x20 / `IsTaxiFlying()` /
  `security >= InstantLogout`, default 1 = `SEC_MODERATOR`) and the wire pair
  (`result` u32 `cantLogout?1:0`, `speed` u8 `instLogout && !cantLogout`,
  `SMSG_LOGOUT_RESPONSE` = 0x004C, `SMSG_LOGOUT_CANCEL_ACK` = 0x004F) were
  re-verified against `Opcodes.h` / `Object.h` / `World.cpp` and are correct.
  Residual, split out because it needs a file this pass could not touch:
  **F7** (the sit is unconditional; upstream only sits a *stationary* player).
  Tests: `logout_in_combat_is_refused_with_the_1_12_response_bytes`,
  `logout_in_a_duel_is_refused`, `logout_while_jumping_or_falling_is_refused`,
  `a_resting_player_logs_out_instantly`,
  `an_ordinary_logout_arms_the_twenty_second_countdown`,
  `a_refused_request_disarms_a_running_countdown`,
  `logout_cancel_releases_the_root_even_with_no_countdown_pending`,
  `logout_cancel_disarms_the_countdown`,
  `jump_and_fall_flags_are_read_off_the_movement_packet`
  (`bin/vanilla-world/src/server.rs`, `mod tests`). Transcripts below.
- Resolution: the refused-logout stun this finding ported bug-for-bug (see "Suspected upstream
  bug" below: `cantLogout` disarms the countdown with `LogoutRequest(0)` but never calls
  `SetStunnedByLogout(false)`) is no longer mirrored. `LogoutAction::Denied` now carries
  `release_stun` when a countdown was pending, and the session lifts the stun. Upstream bug filed as
  U128 in `docs/porting/UPSTREAM_BUGS.md`; fixed in d4c85dfc.

## F2: CMSG_RESURRECT_RESPONSE / resurrect-request accept flow is missing [severity: major]
- C++: src/game/Entities/MiscHandler.cpp:645-667 (`HandleResurrectResponseOpcode`):
  on a non-alive player, `status==0` clears the request; otherwise, if the
  request came from `guid` (`isRessurectRequestedBy`),
  `ResurrectUsingRequestDataInit()` revives the player (spawns corpse bones).
  This is the accept/decline for any caster-initiated revive (`SMSG_RESURRECT_REQUEST`
  from a Rebirth/Redemption/soulstone/resurrect spell or another player).
- Rust: MISSING. Tags searched: `upstream:.*ResurrectResponse`,
  `resurrect_response`, `RESURRECT_REQUEST`, `isRessurectRequested`,
  `clearResurrectRequest`, `ResurrectUsingRequest` — no hits in crates/ or bin/.
  The opcode falls through to the `unhandled in-world opcode` warn arm
  (server.rs:2160). Only the spirit-healer self-revive path
  (world.rs:21782, `CMSG_SPIRIT_HEALER_ACTIVATE`) exists.
- Difference: a player who casts a resurrect spell on a corpse, or is offered
  a rez, sees the accept dialog but clicking Accept does nothing — no revive,
  no request clear. Any caster-initiated resurrection is non-functional.
- Suggested fix: model a per-player pending-resurrect request (source guid,
  target health/mana/map/position) set when the revive spell lands; on
  `CMSG_RESURRECT_RESPONSE` decline/clear or revive-using-request-data. Do NOT apply.
- Resolution: FIXED by an earlier pass; **verified against the oracle at HEAD 2026-08-01** rather
  than assumed, because this report carried no Resolution for it. The pending request is modelled
  (`ResurrectRequest`, stored in `sim.resurrect_requests`, armed by
  crates/world-core/src/world/resurrect_ops.rs:541-571 with the `SMSG_RESURRECT_REQUEST`
  round-trip at :578-598, the port of `Player::SendResurrectRequest`), and the accept/decline is
  `resurrect_ops::resurrect_response` (:605-627), which reproduces
  `MiscHandler.cpp:645-667`: `status == 0` clears the request (:617), otherwise the stored request
  must have come from the answering guid before the revive runs, and the entry is removed either
  way (:627). Dispatched at bin/vanilla-world/src/server.rs:2126-2133 as
  `map.resurrect_response(player_guid, ObjectGuid::from_raw(response.guid.guid()), response.status
  != 0)` — the `!= 0` matching the reference's `uint8 status` test rather than a `bool` decode.

## F3: CMSG_TOGGLE_PVP / CMSG_SET_PVP unhandled [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:332-348 (`HandleTogglePvP`): a 1-byte
  body sets `PLAYER_FLAGS_PVP_DESIRED` explicitly, an empty body toggles it;
  when desired is set, `UpdatePvP(true)` flags the player for PvP.
- Rust: MISSING. Tags searched: `upstream:.*TogglePvP`, `toggle_pvp`,
  `pvp_desired`, `PVP_DESIRED`, `CMSG_SET_PVP` — no hits. Both opcodes exist in
  the typed crate (`cmsg_toggle_pvp_vanilla_tbc_wrath`) and reach the warn arm.
- Difference: the "Enable/Disable PvP" toggle does nothing; a player on a PvE
  realm cannot flag themselves for PvP, and `PLAYER_FLAGS_PVP_DESIRED` is never
  set or cleared.
- Suggested fix: handle both opcodes — set/toggle the desired flag and run the
  PvP-flag update — once a player PvP-flag field is modeled. Do NOT apply.
- **CORRECTION to this finding: there is no `CMSG_SET_PVP` in 1.12.** `Opcodes.h` has only
  `CMSG_TOGGLE_PVP = 0x253` (:633); the two nearest names are `CMSG_SET_PVP_RANK_CHEAT` (0x288) and
  `CMSG_SET_PVP_TITLE` (0x28B), both `STATUS_NEVER` + `Handle_NULL` (`Opcodes.cpp:676`, `:679`).
  "Both opcodes" was a mis-scope; the slice is one opcode.
- Resolution: FIXED by an earlier pass; **verified at HEAD 2026-08-01**. `CMSG_TOGGLE_PVP` is
  dispatched at bin/vanilla-world/src/server.rs:2142-2145 as
  `map.toggle_pvp(player_guid, toggle.set.as_ref().map(|set| set.enable_pvp))` — the `Option`
  carries the reference's two shapes apart: `Some(flag)` is the 1-byte explicit-set body, `None` the
  empty-body toggle (`HandleTogglePvP`'s `if (recv_data.size() == 1) … else ToggleFlag(…)`).
  `MapHandle::toggle_pvp` (crates/world-core/src/world.rs) owns the desired-flag write and the
  `UpdatePvP` follow-up. Note the residual filed as `DISPATCH_COVERAGE_OPCODES#F2`: the typed model
  `panic!`s on a body byte other than 0/1 and rejects `body_size > 1`, where the reference accepts
  any byte and treats any size other than 1 as the toggle form — that is a `crates/wire` migration,
  tracked there, not here.

## F4: SetSelection does not publish UNIT_FIELD_TARGET to observers [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:383-401 (`HandleSetSelectionOpcode`)
  → src/game/Entities/Unit.h:1891,2607 (`SetSelectionGuid` → `SetTargetGuid`
  → `SetGuidValue(UNIT_FIELD_TARGET, guid)`): the selection is written to a
  visible object field broadcast to nearby clients (plus the mover's selection
  and reputation visibility for the target's faction).
- Rust: crates/world-core/src/world.rs:9469-9475 (`MapCommand::SetSelection`):
  stores/removes the guid in the server-side `selections` HashMap only. No
  `UNIT_FIELD_TARGET` values-update, no broadcast, no reputation-visibility,
  no mover propagation.
- Difference: other players never see who a given player is targeting (the
  target ring/UI on observers is wrong); the server-internal selection (used by
  the meeting-stone / cast / summon logic at world.rs:9735, 26878, 27078) is
  correct. Reputation-list visibility on selecting an NPC is also skipped.
- Suggested fix: on SetSelection also write `UNIT_FIELD_TARGET` for the player
  and broadcast the values-update to nearby observers; optionally add the
  faction reputation-visibility call. Do NOT apply.
- **MOSTLY FIXED — deliberately left open for the last sliver, checked 2026-08-01.** Two of the
  three named gaps closed under `DISPATCH_COVERAGE_OPCODES#F17`: the `SetSelection` map arm now runs
  `broadcast_target_field` (crates/world-core/src/world.rs:15871, the values-update of
  `UNIT_FIELD_TARGET` = 16 to `players_near`, i.e. `SetTargetGuid`) and then `reveal_faction_of`
  (:15876), the port of the handler's trailing
  `GetReputationMgr().SetVisible(factionTemplateEntry)`. **Not** ported, and the reason this finding
  is not closed: the reference's `if (mover != _player) mover->SetSelectionGuid(guid)` — the
  selection is *also* mirrored onto a non-player mover during a possess. That is
  `crates/world-core/src/world.rs` work (it needs `MapState::client_mover`), so it is out of a
  dispatch-layer pass's reach; `DISPATCH_COVERAGE_OPCODES#F17` records the same narrowing.
- Resolution: FIXED — the last sliver is now in the `SetSelection` map arm
  (crates/world-core/src/world.rs:16038), which after publishing the player's own `UNIT_FIELD_TARGET`
  asks the pure `selection_mirror_target(player, task.client_mover(player))` (world.rs:490) for the
  extra unit and, when it answers `Some`, runs `broadcast_target_field` on that guid too.
  `client_mover` already existed (world.rs:56676, the port of `Unit::GetMover`, retargeted only by a
  *possess*), so the mirror lands exactly where the reference's `if (mover != _player)` does.
  What deliberately does **not** move is the server-side `sim.selections` entry: the base
  `Unit::SetSelectionGuid` is `SetTargetGuid`, i.e. `SetGuidValue(UNIT_FIELD_TARGET, guid)` and
  nothing else (Unit.h:1891 / :2607). Only `Player::SetSelectionGuid` (Player.h:1409) additionally
  writes `m_curSelectionGuid`, and the mover in this branch is by definition not the player — so a
  possessed creature gets the visible target field and no selection bookkeeping, which is what the
  port's split into `sim.selections` (= `m_curSelectionGuid`) + `broadcast_target_field`
  (= `SetTargetGuid`) already models.
  - RED (pristine `git archive HEAD` tree carrying only the new test):
    `error[E0425]: cannot find function `selection_mirror_target` in this scope`.
  - GREEN: `PASS [   0.003s] (1061/1228) world-core
    world::tests::a_selection_only_mirrors_onto_a_possessed_mover` — an unpossessed player publishes
    exactly one target field (`None`), a possessed creature mover publishes a second.
  - No harness for the map arm itself (it needs a live `MapState`/`PgPool`); the predicate is pinned,
    the wiring is diff evidence.

## F5: CMSG_LOGOUT_CANCEL unhandled [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:317-330 (`HandleLogoutCancelOpcode`):
  clears the pending logout (`LogoutRequest(0)`), sends `SMSG_LOGOUT_CANCEL_ACK`,
  and undoes the logout stun (`SetStunnedByLogout(false)`).
- Rust: MISSING. The opcode (`cmsg_logout_cancel_vanilla_tbc_wrath`) reaches
  the warn arm; `SMSG_LOGOUT_CANCEL_ACK` is never sent.
- Difference: largely moot today because F1 makes every logout instant (there
  is no pending logout to cancel). It becomes correctness-relevant the moment
  the 20s timer in F1 is implemented; until then a client that sent
  LOGOUT_REQUEST and then LOGOUT_CANCEL gets no ACK.
- Suggested fix: implement together with F1 — cancel the deferred logout, send
  the ACK, clear the logout root. Do NOT apply.
- Resolution: FIXED with F1, as that finding's suggested fix predicted; **verified at HEAD
  2026-08-01** because no Resolution was recorded on this finding itself. The arm is
  bin/vanilla-world/src/server.rs:1292-1299: it disarms the pending countdown, writes
  `SMSG_LOGOUT_CANCEL_ACK` (const at server.rs:52-53, `0x004F`, checked by number against
  `Opcodes.h`) with an empty body, and releases the logout sit/root via `map.set_logout_stun(…,
  false)`. Behaviour is pinned by `logout_cancel_disarms_the_countdown` and
  `logout_cancel_releases_the_root_even_with_no_countdown_pending` (server.rs `mod tests`), the
  latter covering the reference's unconditional un-stun — `HandleLogoutCancelOpcode` calls
  `SetStunnedByLogout(false)` whether or not a logout was pending.

## F6: SetActionButton accepts unknown action-button types [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:871-887: the type switch
  (SPELL=0x00, MACRO=0x40, CMACRO, ITEM=0x80; Player.h:150-154) rejects any
  other type via the `default` arm (`sLog.outError` + `return`) and does NOT
  store the button.
- Rust: crates/world-core/src/world.rs:30074-30080 (`set_action_button`):
  stores the button for any non-zero `(action, kind)` without validating
  `kind` against the known type set.
- Difference: a crafted `CMSG_SET_ACTION_BUTTON` with an out-of-set type byte
  is persisted and re-sent to the client on login, where the C++ would drop it.
  Low impact (the client only ever sends the four valid types), but it is a
  faithfulness gap and a (tiny) trust-the-client surface.
- Suggested fix: match `kind` against {0x00, 0x40, 0x40|0x01, 0x80} and return
  without storing on an unknown type. Do NOT apply.
- **STILL OPEN — BLOCKED on `crates/world-core/src/world.rs`, checked 2026-08-01.** The store is
  `MapState::set_action_button` (world.rs:30074-30080) and the type gate belongs in front of the
  store, not in the dispatch: the session arm at bin/vanilla-world/src/server.rs already only
  forwards `(action, kind)`, and rejecting there would put the reference's `default:` arm in a
  different place from the state it guards. Nothing in this finding lands in
  `bin/vanilla-world/src/`.
- Resolution: FIXED — **and the behavioural half was already at HEAD, unrecorded.** `git log -S
  ACTION_TYPE_CMACRO` finds commit `3a749032` *fix(handlers): reject unknown action-button types
  (MiscHandler F6)*, which added the gate in front of `MapState::set_action_button` on 2026-06-15 but
  wrote no `Resolution:` bullet and no test — which is why the 2026-08-01 check re-read this finding
  as open. Verified at HEAD by reading the code, not by trusting the commit message.
  What this pass added is the missing pin and one correction of shape: the inline `matches!` is now
  the named pure `action_button_type_admitted(kind)` (crates/world-core/src/world.rs:457), and the
  gate is guarded by `(action != 0 || kind != 0)` (world.rs:57212) because the reference runs its type
  `switch` **only on the non-clearing branch** — `if (!packetData) removeActionButton(button); else
  switch (type) { … default: return; }`. A zeroed packet therefore removes the button whatever its
  type bits read, which the previous unconditional gate happened to get right only because
  `ACTION_BUTTON_SPELL` is `0x00`.
  Type values re-read from `Player.h`'s `ActionButtonType` rather than from their names: `SPELL 0x00`,
  `C 0x01`, `MACRO 0x40`, `CMACRO 0x41 = C | MACRO`, `ITEM 0x80` — note `ACTION_BUTTON_C` alone is
  **not** a `case`, so `0x01` must be rejected; the test asserts that specifically.
  - RED: the pin cannot fail behaviourally at HEAD (the gate was already there); the honest RED is
    the missing seam — `error[E0425]: cannot find function `action_button_type_admitted` in this
    scope` against a pristine `git archive HEAD` tree carrying only the test. Stated plainly rather
    than staged.
  - GREEN: `PASS [   0.003s] (1161/1228) world-core
    world::tests::set_action_button_admits_only_the_four_known_types`.

## F7: the logout sit is unconditional — upstream only sits a stationary player [severity: minor]
- C++: src/game/Entities/Unit.cpp:10372-10392 (`Unit::SetStunnedByLogout`):
  after `SetStunned(true, …, logout=true)` the sit is doubly gated —
  `if (IsStandState())` **and**
  `if (!m_movementInfo.HasMovementFlag(MovementFlags(movementFlagsMask |
  MOVEFLAG_SWIMMING | MOVEFLAG_SPLINE_ENABLED)))`. `movementFlagsMask`
  (Object.h:792-796) is
  `FORWARD|BACKWARD|STRAFE_LEFT|STRAFE_RIGHT|PITCH_UP|PITCH_DOWN|JUMPING|
  FALLINGFAR|SPLINE_ELEVATION`. A player who presses logout while running or
  swimming is therefore rooted **standing**, not sat; only the root
  (`SetImmobilizedState` → `SendMoveRoot(true)`) is unconditional. The un-stun
  side is gated the other way: `else if (getStandState() ==
  UNIT_STAND_STATE_SIT) SetStandState(UNIT_STAND_STATE_STAND)` — exactly
  `SIT` (1), so a player sat in a chair (2/4/5/6) is not stood up by the cancel.
- Rust: crates/world-core/src/world.rs:27217-27234 (`set_logout_stun`) sits
  (`set_stand_state(player, 1, false)`) and roots unconditionally on `on`, and
  stands (`set_stand_state(player, 0, false)`) unconditionally on `!on`.
- Difference: a player who hits the logout key mid-run or while swimming is
  sat down by this port and would not be by the reference (a visible animation
  divergence at the exact moment a 20 s countdown starts), and a cancel stands
  up a chair-seated player the reference would leave seated.
- Suggested fix: pass the predicate down rather than re-deriving it — the
  session already tracks the client's last movement flags for F1
  (`reported_jump_or_fall`), so the exact upstream mask is available there.
  `MapHandle::set_logout_stun(player, on)` →
  `set_logout_stun(player, on, sit)` (+ the `MapCommand::SetLogoutStun` field
  and the task-side `fn set_logout_stun`), with the caller passing
  `!(movementFlagsMask | SWIMMING | SPLINE_ENABLED)`; and gate the stand-up on
  `stand_state == 1`. `self.sim.player_moving` (world.rs:61558) is a *near*
  proxy but not equal to the upstream mask (it adds `TURN_LEFT|TURN_RIGHT`,
  which upstream still sits for, and omits `SWIMMING|SPLINE_ENABLED`), so it
  must not be substituted. Blocked here: the whole change is in
  crates/world-core/src/world.rs, which another agent holds this pass.
- **Resolution: BLOCKED on `bin/vanilla-world/src/server.rs` — and the earlier
  "the whole change is in world.rs" note was wrong.** Re-checked 2026-08-01 with
  world.rs in hand: the *state* half is in world.rs
  (`MapCommand::SetLogoutStun` at world.rs:6349, `MapHandle::set_logout_stun` at
  :8037, the map-loop arm at :15262, `MapState::set_logout_stun` at :27221), but
  the `sit` predicate can only be computed by the session, because **world.rs
  stores no movement-flag word for a player at all**. `MapState::move_player`
  (world.rs:61860) receives only the three derived booleans `moving` / `falling`
  / `walking`; `sim.player_moving` holds `moving_or_turning(info)` and
  `sim.player_walking` the walk bit, and neither is the upstream mask
  (`movementFlagsMask | MOVEFLAG_SWIMMING | MOVEFLAG_SPLINE_ENABLED`,
  `Object.h:792-796`). Re-deriving the mask inside world.rs from the raw relay
  body would create a second, disagreeing spelling of the movement flags — the
  exact hazard the filing agent warned about.
  Ready-to-apply diff, once `bin/vanilla-world/src/server.rs` is in the file set:
  add `sit: bool` to `MapCommand::SetLogoutStun`, to `MapHandle::set_logout_stun`
  and to `MapState::set_logout_stun`; on `on` the handler sits only when
  `sit && IsStandState()`, and on `!on` it stands only when `stand_state == 1`.
  Both predicates re-read from the oracle 2026-08-01, by number, and they are NOT
  the same test: `Unit::IsStandState` (Unit.cpp:10488-10492) is
  `!IsSitState() && s != UNIT_STAND_STATE_SLEEP && s != UNIT_STAND_STATE_KNEEL`,
  i.e. stand state **not** in {1, 2, 4, 5, 6} (the SIT family), **not** 3 (SLEEP)
  and **not** 8 (KNEEL) — enum values from `Unit.h:97-106`. The cancel arm is the
  bare `getStandState() == UNIT_STAND_STATE_SIT`, i.e. exactly **1**, so a
  chair-seated player (2/4/5/6) is left seated. `movementFlagsMask` was likewise re-read (Object.h:791-796):
  `FORWARD|BACKWARD|STRAFE_LEFT|STRAFE_RIGHT|PITCH_UP|PITCH_DOWN|JUMPING|
  FALLINGFAR|SPLINE_ELEVATION`, and note that `movementOrTurningFlagsMask`
  (Object.h:798) — which is what `sim.player_moving` mirrors — is a *different*
  constant one line below it. The root / unroot stays unconditional in both
  directions (`SetImmobilizedState` is outside the sit gate). The caller at
  `bin/vanilla-world/src/server.rs:1170` passes
  `!info.flags.has_any(movementFlagsMask | SWIMMING | SPLINE_ENABLED)` from the
  last movement packet, and `:1183` needs no new argument.
- **Pass 6 (world.rs + server.rs owned together): FIXED.** Both C++ arms re-read
  before editing (`Unit.cpp:10372-10392` `SetStunnedByLogout`, `Unit.cpp:10488`
  `IsStandState`, `Unit.h:97-106` for the enum, `Object.h:791-800` for the two
  masks) and every flag checked by number against `wow_world_base`'s vanilla
  `MovementFlags` (`FORWARD 0x1, BACKWARD 0x2, STRAFE_LEFT 0x4, STRAFE_RIGHT 0x8,
  PITCH_UP 0x40, PITCH_DOWN 0x80, JUMPING 0x2000, FALLINGFAR 0x4000,
  SWIMMING 0x200000, SPLINE_ENABLED 0x400000, SPLINE_ELEVATION 0x4000000`) — all
  agree with `Object.h`.
  - Fail-first transcript (RED, against unfixed code — the predicate did not
    exist, which is itself the divergence):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(logout_stun_sits)'
    error[E0425]: cannot find function `logout_stun_stand_state` in this scope
         --> crates/world-core/src/world.rs:65020:13
    error[E0425]: cannot find function `logout_stun_stand_state` in this scope
         --> crates/world-core/src/world.rs:65057:17
    error: could not compile `world-core` (lib test) due to 8 previous errors
    ```
  - GREEN:
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(logout_stun_sits)'
        PASS world::tests::logout_stun_sits_only_a_stationary_standing_player
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(logout)'
        PASS server::tests::logout_sit_gate_is_the_movement_mask_not_the_moving_or_turning_mask
        PASS server::tests::logout_cancel_disarms_the_countdown
        PASS server::tests::logout_cancel_releases_the_root_even_with_no_countdown_pending
        PASS server::tests::logout_while_jumping_or_falling_is_refused
        PASS server::tests::logout_in_a_duel_is_refused
        PASS server::tests::logout_in_combat_is_refused_with_the_1_12_response_bytes
    ```
  - Dead-spelling cleanup (rule 4): `reported_jump_or_fall` was split into
    `reported_movement` (the accepted-`MovementInfo` lookup) + `jump_or_fall_flags`,
    so the jump/fall flag and the sit mask are read from ONE tracked copy of
    `m_movementInfo` instead of two independent lookups. The old single-purpose
    spelling is deleted, not left beside the new one.
  - Also fixed in passing, in the same file: `mount_interrupt_mask`'s doc comment
    (with its `upstream:` tag) had been orphaned onto the unrelated
    `NotActiveMoverAction` enum by an earlier insertion; moved back onto its item
    (crates/world-core/src/world.rs:672).
- **Resolution: FIXED** — pure predicate `logout_stun_stand_state`
  (crates/world-core/src/world.rs:572), consumed by `MapState::set_logout_stun`
  (world.rs:27431); `sit` threaded through `MapCommand::SetLogoutStun`
  (world.rs:6482) and `MapHandle::set_logout_stun` (world.rs:8208); the session
  predicate `logout_sit_eligible` (bin/vanilla-world/src/server.rs:3542) fed from
  `reported_movement` into `logout_may_sit` (server.rs:918, :1030) and passed at
  server.rs:1300/:1312. Tests:
  `logout_stun_sits_only_a_stationary_standing_player` (world.rs) and
  `logout_sit_gate_is_the_movement_mask_not_the_moving_or_turning_mask`
  (server.rs).

## F8: CMSG_PLAYER_LOGOUT reached the unhandled-opcode fallthrough [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:312-315
  (`WorldSession::HandlePlayerLogoutOpcode`): the whole handler is a
  `DEBUG_LOG` — the packet (0x04A, empty body) is read and dropped.
- Rust: bin/vanilla-world/src/server.rs — no arm, so the opcode fell through to
  `tracing::warn!(… "unhandled in-world opcode")`. Reading-and-dropping *is*
  the reference behaviour here; the warning is not.
- Difference: log-only, but it hid a real "is this opcode known?" signal behind
  a false warning.
- Resolution: added to the read-and-acknowledge arm with the reference's
  reasoning, `bin/vanilla-world/src/server.rs:3404-3406` (comment) and `:3418`
  (the match arm). Test:
  `player_logout_is_dispatched_rather_than_reaching_the_unhandled_fallthrough`
  (the repo's `in_world_dispatch_body` guard idiom, as used for
  `CMSG_WARDEN_DATA`). Transcripts below.

# Suspected upstream bug
- `HandleLogoutRequestOpcode`'s `cantLogout` arm calls `LogoutRequest(0)` but
  never `SetStunnedByLogout(false)`. A player who starts an ordinary logout
  (sat + rooted, `UNIT_STAT_LOGOUT_TIMER` set), is then pulled into combat and
  presses logout again is refused — and stays sat, rooted and stunned with no
  countdown left to end it. Only `CMSG_LOGOUT_CANCEL` frees them (which the
  client does send when the player dismisses the logout dialog, so it is
  recoverable in practice). Replicated bug-for-bug: `LogoutState::request`
  clears `pending` on the `Denied` arm and deliberately does **not** release the
  stun (bin/vanilla-world/src/server.rs:795-800). This is exactly why F1's
  cancel arm had to become unconditional — it is the only exit.

Resolution: no longer replicated; the refused request lifts the stun (U128 in
`docs/porting/UPSTREAM_BUGS.md`, fixed in d4c85dfc — see F1's last bullet).

# Verification transcripts (F1, F8)

## F1 — RED (before the fix)
The three parity assertions were run against the existing in-world logic,
extracted verbatim into `LogoutState` (`cant_logout = combat_or_duel` only;
`cancel()` returning the old `if logout_pending` guard) so the failure is the
*shipped* behaviour failing, not a missing symbol:

```text
$ SQLX_OFFLINE=true cargo nextest run -p vanilla-world --no-fail-fast \
    -E 'test(/logout|jump_and_fall|refused_request/)'
 Nextest run ID d12c3de8-5265-4412-9f6b-abe5ae54194f with nextest profile: default
    Starting 8 tests across 2 binaries (92 tests skipped)
        FAIL [   0.007s] (1/8) vanilla-world server::tests::logout_while_jumping_or_falling_is_refused
    thread '…logout_while_jumping_or_falling_is_refused' panicked at bin/vanilla-world/src/server.rs:4236:9:
    assertion `left == right` failed
      left: Immediate
     right: Denied
        PASS [   0.008s] (2/8) vanilla-world server::tests::logout_in_combat_is_refused_with_the_1_12_response_bytes
        PASS [   0.008s] (3/8) vanilla-world server::tests::logout_in_a_duel_is_refused
        FAIL [   0.008s] (4/8) vanilla-world server::tests::a_refused_request_disarms_a_running_countdown
    thread '…a_refused_request_disarms_a_running_countdown' panicked at bin/vanilla-world/src/server.rs:4302:9:
    LogoutRequest(0) cancels the pending logout, so the countdown must not fire
        PASS [   0.008s] (5/8) vanilla-world server::tests::logout_cancel_disarms_the_countdown
        FAIL [   0.008s] (6/8) vanilla-world server::tests::logout_cancel_releases_the_root_even_with_no_countdown_pending
    thread '…logout_cancel_releases_the_root_even_with_no_countdown_pending' panicked at bin/vanilla-world/src/server.rs:4321:9:
    assertion failed: !logout.pending
        PASS [   0.008s] (7/8) vanilla-world server::tests::an_ordinary_logout_arms_the_twenty_second_countdown
        PASS [   0.008s] (8/8) vanilla-world server::tests::jump_and_fall_flags_are_read_off_the_movement_packet
     Summary [   0.008s] 8 tests run: 5 passed, 3 failed, 92 skipped
error: test run failed
```

## F1 — GREEN (after the fix)
```text
$ SQLX_OFFLINE=true cargo nextest run -p vanilla-world --no-fail-fast \
    -E 'test(/logout|jump_and_fall|refused_request/)'
 Nextest run ID e6329fc5-0617-40cd-8a6e-3795c281ceb3 with nextest profile: default
    Starting 8 tests across 2 binaries (92 tests skipped)
        PASS [   0.007s] (1/8) vanilla-world server::tests::logout_cancel_disarms_the_countdown
        PASS [   0.007s] (2/8) vanilla-world server::tests::logout_cancel_releases_the_root_even_with_no_countdown_pending
        PASS [   0.007s] (3/8) vanilla-world server::tests::logout_while_jumping_or_falling_is_refused
        PASS [   0.007s] (4/8) vanilla-world server::tests::logout_in_a_duel_is_refused
        PASS [   0.007s] (5/8) vanilla-world server::tests::jump_and_fall_flags_are_read_off_the_movement_packet
        PASS [   0.007s] (6/8) vanilla-world server::tests::an_ordinary_logout_arms_the_twenty_second_countdown
        PASS [   0.007s] (7/8) vanilla-world server::tests::logout_in_combat_is_refused_with_the_1_12_response_bytes
        PASS [   0.008s] (8/8) vanilla-world server::tests::a_refused_request_disarms_a_running_countdown
     Summary [   0.008s] 8 tests run: 8 passed, 92 skipped
```

## F8 — RED then GREEN
```text
$ SQLX_OFFLINE=true cargo nextest run -p vanilla-world --no-fail-fast \
    -E 'test(player_logout_is_dispatched_rather_than_reaching_the_unhandled_fallthrough)'
 Nextest run ID f2416ee5-582d-4081-b1da-23181ab5ed40 with nextest profile: default
        FAIL [   0.004s] (1/1) vanilla-world server::tests::player_logout_is_dispatched_rather_than_reaching_the_unhandled_fallthrough
    thread '…' panicked at bin/vanilla-world/src/server.rs:4438:9:
    CMSG_PLAYER_LOGOUT has no arm in handle_in_world, so it is logged as an unhandled in-world opcode; the reference reads and drops it
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 100 skipped
error: test run failed
```
Then, with the arm added, the whole package is green:
```text
$ SQLX_OFFLINE=true cargo nextest run -p vanilla-world
     Summary [   0.057s] 52 tests run: 52 passed, 49 skipped
$ SQLX_OFFLINE=true cargo clippy -p vanilla-world --all-targets -- -D warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.82s
$ rustfmt --edition 2024 --check bin/vanilla-world/src/server.rs
FMT OK
```

# Acknowledged divergences
- `area_trigger` (world.rs:28204): faithful to `HandleAreaTriggerOpcode` for
  the implemented surface — `taxi_flights` guard (IsTaxiFlying), `DELTA=5.0`
  in-volume range check via `point_in_area_trigger`, exploration credit
  (`AreaExploredOrEventHappens` → `quest_explored`), and tavern rest that does
  not overwrite city rest (`rest_source == 2`). Teleport / instance-portal
  triggers intentionally fall through (documented). Battleground/OutdoorPvP
  area-trigger branches are out of scope (those subsystems absent).
- `set_stand_state` (world.rs:29899): faithful — validates state 0–3 (rejects
  4–7 like the C++ `default`), breaks `ANIM_CANCELS` (0x20) before the new
  state, breaks `STANDING_CANCELS` (0x40000) only when the new state is
  STAND/SLEEP (matches `Unit::SetStandState`'s `if (!IsSeatedState())`,
  Unit.cpp:10494-10515). PREVENT_ANIM gate correctly noted as moot (no player
  unit-flags field). Verified the seated-state polarity by reading the C++.
- `set_action_button` (world.rs:30064): the 24-bit action / type split is
  reconstructed correctly. server.rs:908 builds `action = set.action |
  (set.misc << 16)` and passes `set.action_type` as `kind`; against
  Player.h:157-158 (`ACTION = X & 0x00FFFFFF`, `TYPE = (X & 0xFF000000) >> 24`)
  and the typed packet split (button:u8, action:u16, misc:u8, action_type:u8)
  this is byte-exact. MAX_ACTION_BUTTONS=120 clamp present; remove-on-zero
  (`action != 0 || kind != 0`) equals the C++ `if (!packetData)`. (Type
  validation is the only gap — F6.)
- Unhandled opcodes warn (`tracing::warn!(... "unhandled in-world opcode")`,
  server.rs:2160) rather than silently pass — consistent with the
  never-silence-unhandled-opcodes rule.

# Deferred (tracked)
None of the gaps in this slice are enumerated under a "Missing — owners" task
in UPSTREAM_SYNC.md. The dispatch's KNOWN note flags logout / action-button /
resurrect-response as "may be partial or missing" but assigns no owner/task,
so they are recorded as untracked-gap findings (F1, F2, F5) per rule 4.

# Ledger & tag discrepancies
- The "Social (who / friends / inspect / trade / duels)" ledger row
  (UPSTREAM_SYNC.md:53) cites `game/Handlers/MiscHandler.cpp`; the upstream
  path at this baseline is `src/game/Entities/MiscHandler.cpp` (the file was
  not relocated to a `Handlers/` directory in this checkout). Doc-only nit.
- Neither the "Social" row nor "World tick / runtime" (UPSTREAM_SYNC.md:60,
  partial) mentions the logout flow, toggle-pvp, resurrect-response, or
  set-target opcodes as implemented or as gaps. F1–F6 should be reflected in
  one of these rows' partial-notes so the ledger's completeness claim is honest.
- The `selections` map and the area-trigger rested/explore handlers are
  implemented but untagged in any ledger row (the KNOWN note acknowledges them
  as "known-present"); consider listing them under the Social/World-tick row.

# Out of scope
- ScriptDevAI area-trigger hook (`sScriptDevAIMgr.OnAreaTrigger`,
  MiscHandler.cpp:705): content scripting, handled by crates/content, not this
  slice.
- Battleground / OutdoorPvP area-trigger branches (MiscHandler.cpp:728-737):
  subsystems not present in this port.
- `CONFIG_UINT32_INSTANT_LOGOUT` / GM-security instant-logout: tied to the
  config + GM-security model, only relevant once F1's timer lands.

# Coverage
- C++ symbols in slice: 8 (HandleAreaTriggerOpcode, HandleTogglePvP,
  HandleResurrectResponseOpcode, HandleStandStateChangeOpcode,
  HandleSetSelectionOpcode, HandleSetActionButtonOpcode,
  HandleLogoutRequestOpcode, HandleLogoutCancelOpcode). Also read
  HandleSetTargetOpcode (the obsolete sibling of SetSelection) and
  Unit::SetStandState / SetSelectionGuid for the field-write semantics.
- Mapped via tags / implemented: 4 (AreaTrigger, StandStateChange,
  SetSelection [partial — F4], SetActionButton [F6]) + the logout-request
  acknowledgement path (server.rs).
- Missing / divergent: Logout timer+guards (F1), ResurrectResponse (F2),
  TogglePvP/SetPvP (F3), LogoutCancel (F5); plus the obsolete CMSG_SET_TARGET
  (unhandled, low value — folded into the SetSelection discussion).
- Constants verified against upstream lines: ACTION_BUTTON_ACTION/TYPE masks
  (Player.h:157-158), ACTION_BUTTON type values 0x00/0x40/0x80 (Player.h:150-154),
  MAX_ACTION_BUTTONS=120, AURA_INTERRUPT_FLAG_ANIM_CANCELS=0x20 /
  _STANDING_CANCELS=0x40000, ShouldLogOut +20 / ShouldDisconnect +60
  (WorldSession.h:284-292), SMSG_LOGOUT_RESPONSE layout (uint32 result + uint8
  speed) — all match.
- Delegated (wow_srp/gtker): SMSG_LOGOUT_RESPONSE, CMSG_SET_ACTION_BUTTON,
  CMSG_TOGGLE_PVP/SET_PVP, CMSG_RESURRECT_RESPONSE, CMSG_LOGOUT_CANCEL,
  CMSG_SET_TARGET all present in wow_world_messages 0.3.0; SMSG_LOGOUT_RESPONSE
  carries a typed-crate golden test (RAW0). No hand-written wire in this slice.
- Tests run: none (read-only audit; no slice-specific golden test needed —
  no hand-serialized packets here).
