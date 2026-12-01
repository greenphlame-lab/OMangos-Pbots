---
area: duel
slice: duel__DuelHandler (DuelHandler.cpp + Player::DuelComplete/CheckDuelDistance/UpdateDuelFlag, Spell::EffectDuel, Unit::DealDamage duel arm, CleanupsBeforeDelete)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1 verified resolved 2026-08-03 against Player::DuelComplete; F2 closed earlier. No test pins the aura strip itself)
checked: 2026-06-15
---

# Summary
The duel subsystem is faithfully ported across its visible surface: the EffectDuel
flag plant, arbiter/team field sync, the 3 s countdown, out-of-bounds 50/40-yd band
with the 10 s flee grace, the killing-blow interception (pin-at-1 / third-party
interrupt), and the logout/cancel teardown all mirror the C++ control flow, and every
wire constant I checked (AREA_FLAG_DUEL = 0x40, DuelWinnerReason Won=0/Fled=1, the
SMSG_DUEL_WINNER opponent-then-initiator field order, the duel field offsets) matches
upstream. Two real behavioral gaps remain: (F1, major) DuelComplete does not strip the
opponent's duel-applied negative auras or clear combo points, so a Rust duel loser walks
away with the winner's DoTs still ticking — which can kill them after the duel since the
1-HP pin is gone; and (F2, minor) the C++ unconditionally sends a DUEL_WON/FLED winner
packet when a participant leaves during the countdown, where Rust treats a pre-start
logout/cancel as an interrupt with no winner packet. Two ledger discrepancies: the
AREA_FLAG_DUEL gate KNOWN marks "deferred/not enforced" is in fact implemented (and the
ignore-list suppression too), and that gate keys off the broader zone id rather than the
C++ sub-area id.

# Findings

## F1: duel end does not remove opponent-applied debuffs or clear combo points [severity: major]
- C++: src/game/Entities/Player.cpp:7045-7078 (`Player::DuelComplete`) — after a duel ends,
  every non-positive aura whose caster is the opponent and whose `GetAuraApplyTime() >=
  duel->startTime` is removed from BOTH players, and combo points pointing at the opponent
  (or its pet) are cleared on both sides.
- Rust: crates/world-core/src/world.rs:12936-12985 (`MapTask::duel_complete`) — sends the
  complete/winner packets, removes the flag, clears the duel fields, and calls
  `end_attack(who)` for the two players. No aura removal, no combo-point clear. The `Duel`
  struct (world.rs:9485) does not even record a duel start `Instant`, so the
  "applied-since-startTime" filter cannot be reconstructed.
- Difference: a player who loses a duel keeps the winner's duel-cast debuffs. Concrete
  case: duel a Warlock, get pinned at 1 HP with Corruption (172) + Curse of Agony (980)
  ticking. In C++ both auras vanish at DuelComplete; in Rust they keep ticking after the
  duel, and because the 1-HP duel pin no longer applies, the next tick can drop the
  ex-duelist to 0 and kill them outright in the open world. Combo points on the duel
  opponent also persist (e.g. a Rogue carries 5 CP out of the duel onto the next target).
- Suggested fix: record the live-start `Instant` on `Duel`; in `duel_complete` remove from
  each participant the non-positive auras cast by the other since that instant, and clear
  combo points whose target is the other (or its pet). Also stop pets'/guardians' combat
  to match `CombatStopWithPets` (see note below).
- Resolution: `duel_complete` (`crates/world-core/src/world.rs:22151`) ends with the strip. For each `(me, foe)` of `[(initiator, opponent), (opponent, initiator)]` it collects every aura on `me` where `!aura.is_positive() && is_foe(aura.caster)` — `is_foe` accepting the foe or its active pet — and runs `aura_state::remove_aura`, then removes `sim.combo` and sends a zeroed combo update when the combo target satisfies the same predicate (`world.rs:22233-22256`). That is `Player::DuelComplete`'s two `auras2remove` loops and its four `ClearComboPoints` branches (`classic/src/game/Entities/Player.cpp:7044-7076`). Each participant's pet is also stopped (`end_attack` + `threat_state::clear_threat_for`, `world.rs:22222-22226`) for `CombatStopWithPets`. Two deltas, both deliberate and documented in-source at `world.rs:22228-22232`: the `GetAuraApplyTime() >= duel->startTime` filter is approximated because `Duel` carries no start `Instant` (an opponent-cast debuff cannot predate a duel that begins at full health), and the strip admits pet-cast debuffs where upstream matches only `GetCasterGuid() == GetObjectGuid()` — the widening this finding's own suggested fix asked for. The ledger row names no test and none exists for the strip itself; the surrounding duel tests (`a_logout_during_the_countdown_still_declares_the_leaver_fled`, `a_duel_only_turns_its_two_players_hostile_once_the_countdown_has_finished`, `the_duel_assist_gate_is_symmetric_and_locks_out_bystanders`) are green 2026-08-03.

## F2: pre-start logout/cancel during the countdown sends no winner packet [severity: minor]
- C++: src/game/Entities/Player.cpp:706-712 (`CleanupsBeforeDelete`) calls
  `DuelComplete(DUEL_FLED)` UNCONDITIONALLY on logout; src/game/Entities/Player.cpp:7032-7039
  — because `DUEL_FLED != DUEL_INTERRUPTED`, this always emits SMSG_DUEL_WINNER (reason byte
  1 = fled) naming the leaver as the loser, even when the duel was still in the 3 s
  countdown (`startTime == 0`).
- Rust: crates/world-core/src/world.rs:34442-34451 (`drop_session_state`) and
  world.rs:12922-12932 (`duel_cancelled`) gate the winner packet on `duel.started`: a
  pending (countdown) logout or `/forfeit` resolves as `Interrupted`, sending only
  SMSG_DUEL_COMPLETE (interrupted) with NO SMSG_DUEL_WINNER.
- Difference: player A challenges B, B accepts, and during the 3 s countdown A logs out (or
  presses the discard/forfeit). C++ shows nearby clients "B has defeated A" (fled); Rust
  shows only the silent duel-cancelled. Note the CMSG_DUEL_CANCELLED handler
  (DuelHandler.cpp:75-95) IS faithful — a pre-start cancel there is genuinely
  `DUEL_INTERRUPTED`; the divergence is specifically the logout path, which upstream routes
  through `DuelComplete(DUEL_FLED)` rather than the cancel opcode.
- Suggested fix: in `drop_session_state` treat a duel-participant logout as
  `Decided(leaver, Fled)` regardless of `started`, matching `CleanupsBeforeDelete`'s
  unconditional `DUEL_FLED`. Leave the CMSG_DUEL_CANCELLED path as-is.

- Resolution: the `started` branch is gone from the LOGOUT path only.
  `crates/world-core/src/world.rs:62569-62583` (`drop_session_state`; the report's `:34442` and the
  triage's `:62361` are both stale) now runs
  `self.duel_complete(key, DuelOutcome::Decided(guid, DuelWinnerReason::Fled))` unconditionally,
  matching `Player::CleanupsBeforeDelete` (Player.cpp:706-712), which calls `DuelComplete(DUEL_FLED)`
  with no guard, and `Player::DuelComplete` (Player.cpp:7020-7040), whose only early-out is
  `if (!duel) return;`. So `SMSG_DUEL_COMPLETE` carries 1 and `SMSG_DUEL_WINNER`'s reason byte is 1
  (fled) on every logout, countdown or not.
- The `CMSG_DUEL_CANCELLED` handler is untouched: `DuelHandler.cpp:75-95` really is
  `DUEL_INTERRUPTED`, and that arm was already faithful.
- No unit test: the seam is `MapState::drop_session_state`, which needs a live `PgPool` — there is
  **no harness** for it, so this is a read-the-reference fix with no transcript rather than one whose
  transcript is implied. The whole `world-core` suite is green (1223 passed).

# Acknowledged divergences
- Killing-blow interception (world.rs:20937-20964) faithfully mirrors the
  `Unit::DealDamage` duel arm (Unit.cpp:970-1010, 1169-1177, 1264-1279): a hit from the
  opponent or its pet/guardian (resolved via `controlling_player`) pins the loser at 1 HP
  and ends with DUEL_WON; a real death by a third party interrupts. The "beg" spell 7267
  is not cast (cosmetic-only; no observable effect), an acknowledged simplification.
- Async flag plant via TempObjectArrived with a deterministic guid from the reserved
  summon counter, arbiter/SMSG_DUEL_REQUESTED sent synchronously (world.rs:12863-12891) —
  the documented architecture translation; observable arbiter + request behavior preserved.
- SMSG_DUEL_REQUESTED field order (arbiter guid, then caster guid) matches EffectDuel
  despite the typed crate's misleading field names; comment at world.rs:12869 is correct.
- SMSG_DUEL_COUNTDOWN encodes 3000 through `Duration::as_secs()` so the raw u32 = 3000 ms
  reaches the client (world.rs:12909-12915) — wire value matches `SendDuelCountdown(3000)`.
- `request_duel` adds a both-alive guard (world.rs:12830) absent from EffectDuel; this is a
  behavior-preserving precondition (a dead unit is never a valid duel target), not a divergence.
- Idiom translations (singleton DuelInfo -> map-owned `duels` HashMap keyed by initiator
  with `duel_of` resolution; ByteBuffer -> typed wow_world_messages; pointer teardown ->
  `duels.remove`) all behavior-preserving.

# Deferred (tracked)
None of the slice's gaps are listed under "Missing — owners" in KNOWN. KNOWN's two
NEED_TESTING deferrals (AREA_FLAG_DUEL location gate, ignore-list suppression) are in fact
implemented — see Ledger discrepancies, not Deferred.

# Ledger & tag discrepancies
- KNOWN states: "Limitations (NEED_TESTING, deferred): the AREA_FLAG_DUEL location gate and
  ignore-list suppression are not enforced." Both ARE enforced in the current tree:
  - AREA_FLAG_DUEL gate: world.rs:12833-12839 calls `dbc.area_allows_dueling(...)` for both
    players (dbc/src/lib.rs:834-840, flag bit 0x40 verified against DBCEnums.h:67).
  - Ignore-list suppression: world.rs:12840-12844 refuses when `other.ignores.contains(&caster)`,
    matching `target->GetSocial()->HasIgnore(caster)` in EffectDuel.
  The ledger note should be updated to "implemented" (modulo the granularity caveat below).
- Granularity: C++ EffectDuel checks `GetAreaId()` (the specific sub-area); the Rust gate
  keys off `me.position.zone` (world.rs:12835), which is populated from CMSG_ZONEUPDATE
  (the broader zone id, set at world.rs:27288) rather than the player's resolved area id.
  For sub-areas whose duel flag differs from their parent zone the check can misfire. Minor;
  feeds the ledger note rather than a code finding given KNOWN already flagged this area
  NEED_TESTING.
- Provenance tags spot-checked (`Duel`/`duel_of`/`duel_complete`/`tick_duels`/`request_duel`/
  the killing-blow arm) all point at the correct upstream symbols; no wrong tags found.

# Out of scope
Eluna hooks in the C++ (OnDuelStart/OnDuelEnd/OnDuelRequest, Player.cpp:16693-16697,
7090-7103; SpellEffects.cpp:4312-4316) are MAPPING "Do NOT port" — correctly absent.

# Coverage
- C++ symbols in slice: HandleDuelAcceptedOpcode, HandleDuelCancelledOpcode,
  Player::DuelComplete, CheckDuelDistance, UpdateDuelFlag, the inline SetDuelTeam
  (SetUInt32Value PLAYER_DUEL_TEAM — no standalone method in this build), Spell::EffectDuel,
  Unit::DealDamage/Kill/HandleDamageDealt duel arm, CleanupsBeforeDelete. All 9 mapped via
  `upstream:` tags. Missing: none (no untracked gaps; F1/F2 are partial-faithfulness
  divergences, not absent symbols).
- Constants verified against upstream headers: AREA_FLAG_DUEL = 0x40 (DBCEnums.h:67, matches
  dbc/lib.rs:0x40); DuelCompleteType {INTERRUPTED=0,WON=1,FLED=2} (Player.h:651-656);
  DuelWinnerReason wire {Won=0,Fled=1} (wow_world_base, matches C++ `(type==DUEL_WON)?0:1`);
  PLAYER_DUEL_ARBITER/_TEAM offsets (UpdateFields.h:178/185) delegated to the typed builder.
- Delegated (gtker): SMSG_DUEL_REQUESTED/COMPLETE/COUNTDOWN/WINNER/OUTOFBOUNDS/INBOUNDS via
  wow_world_messages; layouts pinned by the crate's own golden tests. No repo-local golden
  test for these opcodes (acceptable — none is movement/auth and the crate is the
  parity-bearing artifact for them).
- Tests run: `cargo nextest run -p world-core` — 298 passed, 8 skipped. No duel-specific
  unit tests exist in the crate (the subsystem is exercised only via the typed-message and
  e2e paths).
