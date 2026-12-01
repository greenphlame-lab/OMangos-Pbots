---
area: entities
slice: entities__Player_pvp_flagging — Player::UpdatePvP / UpdatePvPContested / SetPvP(Contested) / pvpInfo / the PvP & contested flag/timer state machine
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT (F1 FIXED 2026-08-02; F2 newly filed, blocked on crates/dbc)")
checked: 2026-08-02
---

# Summary
The open-world PvP-flag state machine is entirely absent from the Rust port. None of
`pvpInfo`, `UpdatePvP`, `UpdatePvPContested`, `SetPvP`, `SetPvPContested`, the
`UNIT_FLAG_PVP` (0x1000) unit-flag bit, or the `PLAYER_FLAGS_CONTESTED_PVP` (0x100) /
`PLAYER_FLAGS_PVP_DESIRED` (0x200) player-flag bits exist anywhere in `crates/`. The
only player-vs-player attackability the port models is the duel subsystem
(`world.rs` DuelInfo). The `Player.player_flags` field carries only `GHOST` (0x10) and
`RESTING` (0x20); `Unit`/creature `unit_flags` are loaded from the DB template but a
player's `UNIT_FIELD_FLAGS` is never toggled for PvP. Because this is a not-started
state machine rather than a wrong implementation, there is one consolidated MISSING
finding with a precise build scope. Note the slice brief names `UNIT_BYTE2_FLAG_PVP`
and `PLAYER_FLAGS_IN_PVP`: those are TBC+/later names — in this 1.12.1 branch the
visible PvP flag is `UNIT_FLAG_PVP` in `UNIT_FIELD_FLAGS`, and there is no
`PLAYER_FLAGS_IN_PVP` (the equivalent permanent-preference bit is
`PLAYER_FLAGS_PVP_DESIRED`).

# Findings
## F1: PvP-flag / contested-flag state machine not ported [severity: major]
- C++:
  - `src/game/Entities/Player.h:263-273` (`struct PvPInfo`) — six fields:
    `inPvPCombat`, `inPvPEnforcedArea`, `inPvPCapturePoint`, `isPvPFlagCarrier`,
    `timerPvPRemaining` (ms), `timerPvPContestedRemaining` (ms).
  - `src/game/Entities/Player.cpp:17879-17902` (`Player::UpdatePvP(bool state,
    bool overriding)`) — set path: if not already PvP, `SetPvP(true)`, then refresh
    `timerPvPRemaining = 300000` (5 min). Clear path: only when the timer has run to
    0 (or `overriding`) flip `SetPvP(false)`.
  - `src/game/Entities/Player.cpp:17904-17933` (`Player::UpdatePvPContested`) —
    same shape with `timerPvPContestedRemaining = 30000` (30 s) and on first set
    calls `UpdateVisibilityAndView()` so nearby contested guards re-evaluate LoS.
  - `src/game/Entities/Player.cpp:16668-16686`
    (`UpdatePvPFlagTimer` / `UpdatePvPContestedFlagTimer`, called from the player
    update at `Player.cpp:1432-1434`) — decrement the timer by `diff` each tick, but
    *freeze* it while `inPvPCombat || inPvPEnforcedArea || inPvPCapturePoint ||
    isPvPFlagCarrier || PLAYER_FLAGS_PVP_DESIRED`; then call `UpdatePvP(false)` /
    `UpdatePvPContested(false)` to attempt the drop.
  - `src/game/Entities/Unit.cpp:11044-11059` (`Unit::SetPvP`) — set/clear
    `UNIT_FLAG_PVP` (0x00001000) in `UNIT_FIELD_FLAGS`, propagate to controlled
    pets/totems/guardians/charm, and mark `GROUP_UPDATE_FLAG_STATUS` if grouped.
  - `src/game/Entities/Unit.cpp:11094-11103` (`Unit::SetPvPContested`) — set/clear
    `PLAYER_FLAGS_CONTESTED_PVP` (0x00000100) in `PLAYER_FLAGS`.
  - Flag values (verified by opening the headers, not the tags):
    `UNIT_FLAG_PVP = 0x00001000` (`Unit.h:478`);
    `PLAYER_FLAGS_CONTESTED_PVP = 0x00000100`,
    `PLAYER_FLAGS_PVP_DESIRED = 0x00000200` (`Player.h:377-378`).
  - Toggle call sites (the engagement edges):
    - Enter enemy zone: `Player.cpp:6940-6958` `UpdateZone` sets
      `pvpInfo.inPvPEnforcedArea` from the zone's `AREATEAM_ALLY/HORDE/NONE`
      (`DBCEnums.h:54-56`, values 2/4/0) + `AREA_FLAG_CAPITAL` (0x100) and
      PvP-realm state, then `UpdatePvP(true)`.
    - Aggressor/victim/assist edges: `Unit.cpp:8064-8168`
      (`SetInCombatWithAggressor` / `SetInCombatWithVictim` /
      `SetInCombatWithAssisted`) — when both ends are player-controlled, not the
      same player, and not duelling, set `inPvPCombat`, `UpdatePvP(true)`, and (for
      victim/assist) `UpdatePvPContested(true)`.
    - Clear/override edges: `Player.cpp:2095` (far teleport) and `Player.cpp:2543`
      (GM mode on) call `UpdatePvPContested(false, true)`; `Unit.cpp:8337` clears
      `inPvPCombat` on combat exit.
- Rust: MISSING.
  - Tags searched: `upstream:.*UpdatePvP`, `upstream:.*SetPvP`,
    `upstream:.*pvpInfo` — no hits in `crates/` or `bin/`.
  - Symbol/flag search across `crates/world-core/src/{entities,update,world,
    combat,spells}.rs` and `crates/{wire,shared}`: no `pvpInfo`, no `inPvPCombat`,
    no `UpdatePvP`, no `UNIT_FLAG_PVP`/`0x1000` set on a player, no
    `PLAYER_FLAGS_CONTESTED_PVP`/`0x100`, no `PLAYER_FLAGS_PVP_DESIRED`/`0x200`,
    no contested timer. (All textual "pvp"/"contested"/"FLAG_PVP" hits are either
    comments, the unrelated `garments.rs` aura, or duel code.)
  - `crates/world-core/src/entities.rs:379-386` defines only `PLAYER_FLAGS_GHOST`
    (0x10) and `PLAYER_FLAGS_RESTING` (0x20); `Player.player_flags`
    (`entities.rs:252`) is otherwise never written with a PvP bit.
- Difference: a concrete divergence. In CMaNGOS, an Alliance player who melees a
  flagged Horde player (or steps into Orgrimmar / any enemy capital, `AREA_FLAG_CAPITAL`)
  gains `UNIT_FLAG_PVP` (0x1000), the client paints the red "PvP" name plate, and the
  flag persists for 5 min after leaving combat/zone (30 s `CONTESTED_PVP` toward
  guards). In the Rust port none of this happens: a player's `UNIT_FIELD_FLAGS` stays
  unflagged, so the client never shows the PvP state, the 5-min/30-s decay never runs,
  and any future "is this player a legal target" check that keys on `UNIT_FLAG_PVP`
  (the natural port of `IsPvP()`) will read `false` for everyone. Today only duels are
  modelled, so the observable gap is "no open-world flagging at all"; it becomes a
  correctness gate the moment open-world PvP attackability is wired up.
- Suggested fix: add a `PvPInfo` to `Player` (two `Duration`/`u32` ms timers + the
  four bools), constants `UNIT_FLAG_PVP = 0x1000`, `PLAYER_FLAGS_CONTESTED_PVP = 0x100`,
  `PLAYER_FLAGS_PVP_DESIRED = 0x200`, and `AREATEAM_ALLY/HORDE = 2/4`,
  `AREA_FLAG_CAPITAL = 0x100`. Port `update_pvp`/`update_pvp_contested` with the
  set-refresh / timer-gated-clear semantics exactly, drive the two timers from the
  map update tick with the same freeze conditions, set the `UNIT_FLAG_PVP` bit through
  the player's values-update so it ships in `SMSG_UPDATE_OBJECT`, and call them from
  (a) the zone-change handler (enemy/capital/PvP-realm) and (b) the player-vs-player
  combat-engagement edges. Keep the duel exclusion (`IsInDuelWith`) on those edges.
  Do NOT apply.
- **The report body above is STALE** (written 2026-06-15 against a not-started subsystem). The state
  machine landed since; what remained at 2026-08-01 was the five-item list in
  `reports/parity/TRIAGE_p2_p3.md` (`entities__Player_pvp_flagging#F1`, re-tiered P2→P1), headed by
  an INVERSION. The resolution below is against that list.
- Resolution: all five items of the triage list.
  1. **The contested side was INVERTED and is now correct.** `arm_combat_for_attack`
     (`crates/world-core/src/world.rs:27568-27586`) previously ran
     `flag_pvp_combat(attacker_owner, false)` + `flag_pvp_combat(target_owner, true)` — putting
     `PLAYER_FLAGS_CONTESTED_PVP` on the VICTIM. Upstream `SetInCombatWithVictim` ("we are the
     aggressor", Unit.cpp:8141-8161) is the only edge that calls `UpdatePvPContested(true)`;
     `SetInCombatWithAggressor` (:8069-8090) runs `UpdatePvP(true)` alone.
  2. **The `IsPvP()` preconditions are ported.** Each side's pulse is now gated on the *other*
     already carrying `UNIT_FLAG_PVP`, in upstream's order: the victim's edge is applied first
     (`target->SetInCombatWithAggressor(realCaster); realCaster->SetInCombatWithVictim(target);`,
     Unit.cpp:6053-6054 and :8319-8320), so the aggressor's own `victim->IsPvP()` gate reads the
     flag the victim's edge may have just set. Upstream reads the *unit's* flag; the port reads the
     controlling player's, which `Unit::SetPvP` keeps in step with pets/totems/guardians/charm — and
     which survives the port's narrower (active-pet-only) propagation.
  3. **`SetInCombatWithAssisted` is ported.** New `pvp_assist_edge` + `MapState::flag_pvp_assist`
     (`world.rs:27633`), called from `land_spell` (`world.rs:25211`) under upstream's
     `else if (realCaster->CanAssist(target) && target->IsInCombat())` arm
     (`Unit::CasterHitTargetWithSpell`, Unit.cpp:6064-6070). The assister refreshes its own PvP
     flag, enters `inPvPCombat` only if the assisted is in PvP combat, and inherits the contested
     flag only if the assisted already carries one. No duel exclusion — upstream's assist arm has
     none. The two `controlling_player` tests are hoisted ahead of the costlier predicates because
     `land_spell` is per-target-per-cast; upstream reaches the same rejection inside
     `SetInCombatWithAssisted`'s own player-controlled gate.
  4. **`inPvPCapturePoint` / `isPvPFlagCarrier` are back in the freeze set** (`tick_pvp_timers`,
     `world.rs:27958`), derived rather than mirrored because `crates/world-core/src/entities.rs`
     (where `PvpInfo` lives) is outside this dispatch's allowed files:
     `MapState::is_pvp_flag_carrier` reads the carrier auras (`bg_wsg::SPELL_WARSONG_FLAG` 23333 /
     `SPELL_SILVERWING_FLAG` 23335 / `outdoor_pvp::SPELL_SILITHYST` 29519 — ids re-checked by number
     against `sql/scriptdev2/spell.sql:510-512`, which binds all three to `spell_flag_aura_bg`, whose
     `OnApply` is upstream's ONLY writer of that bool), and `MapState::is_in_pvp_capture_point` reads
     `OutdoorPvpState::capture_users`, the port's `GameObject::m_UniqueUsers` — written by the same
     enter/leave transition as `GameObject::TickCapturePoint`'s `inPvPCapturePoint = true/false`
     (GameObject.cpp:2283 / :2298). *Shared-file follow-up, NOT applied:* the doc comment at
     `crates/world-core/src/entities.rs:509-512` ("BG capture-point / flag-carrier are not [modelled],
     so they are omitted from the freeze") is now stale and should point at the two derived
     predicates instead.
  5. **`UpdateVisibilityAndView()` on first contested set has no port analogue and needs none.**
     Upstream's own comment calls it "Legacy way of calling MoveInLineOfSight for nearby contested
     guards"; the port does not drive aggro off visibility deltas at all — `acquire_targets`
     (`world.rs:22243`) re-scans on a fixed cadence, so a freshly-contested player is re-evaluated
     within one scan with no push needed. What this DID expose is that *nothing reads the contested
     flag* — filed as F2 below.
- Fail-first transcript (RED against the unfixed inversion, then GREEN). The decision was first
  extracted as the pure `pvp_engagement_edges` **carrying the old, inverted behaviour** and wired
  into `arm_combat_for_attack`; the upstream-correct test was then run against it:
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(only_the_aggressor_of_a_pvp_engagement_becomes_contested)'
  FAIL [0.002s] world-core world::tests::only_the_aggressor_of_a_pvp_engagement_becomes_contested
  panicked at crates/world-core/src/world.rs:64215:
  assertion `left == right` failed: the aggressor of a PvP engagement is the one who becomes contested
    left: PvpEdge { in_combat: true, pvp: true, contested: false }
   right: PvpEdge { in_combat: true, pvp: true, contested: true }
  Summary [0.003s] 1 test run: 0 passed, 1 failed
  ```
  after the fix:
  ```
  Summary [0.003s] 1 test run: 1 passed, 1232 skipped
  ```
  Tests: `only_the_aggressor_of_a_pvp_engagement_becomes_contested` and
  `assisting_a_flagged_fighter_flags_the_helper_without_contesting_it` (both `world::tests`).
  The `MapState` seams themselves (`arm_combat_for_attack`, `flag_pvp_assist`, `tick_pvp_timers`)
  have **no harness** — `MapState` needs a live `PgPool` — so they are covered only through the pure
  decision functions they now delegate to. Said plainly rather than implied.
- Rule-3 (bot) check on the new gate: `can_player_attack` (`world.rs:27311-27317`) already refuses
  an attack on an unflagged player outside a battleground, so in the open world the aggressor's
  `victim->IsPvP()` gate is satisfied whenever an attack happens at all. The fix adds the contested
  flag where none existed and removes it from the victim; no bot loses an engagement.

## F2: nothing reads `PLAYER_FLAGS_CONTESTED_PVP` — the contested-guard arm of `GetReactionTo` is unported [severity: minor] [NEW, filed 2026-08-02]
- C++: `classic/src/game/Entities/Relations.cpp:168` and `:246` — both directions of
  `Unit::GetReactionTo` short-circuit to `REP_HOSTILE` when
  `unitPlayer->HasFlag(PLAYER_FLAGS, PLAYER_FLAGS_CONTESTED_PVP) && thisTemplate->IsContestedGuardFaction()`.
  `FactionTemplateEntry::IsContestedGuardFaction()` is
  `factionFlags & FACTION_TEMPLATE_FLAG_ATTACK_PVP_ACTIVE_PLAYERS` (`0x00001000`, DBCEnums.h:87;
  accessor at DBCStructure.h:450). This is the entire mechanism by which a contested player becomes
  attackable by enemy-faction guards.
- Rust: MISSING. A repo-wide grep for `PLAYER_FLAGS_CONTESTED_PVP` outside `entities.rs` returns
  only `world.rs`'s own writers (`set_pvp_contested` :27821, `update_pvp_contested` :27893) and doc
  comments — **no reader anywhere**. There is no `IsContestedGuardFaction` analogue either: grep for
  `contested_guard` / `0x1000` over `crates/world-core/src/world*.rs` + `crates/dbc/src/lib.rs` = 0
  hits. `crates/dbc`'s faction reaction pair (`is_hostile` :1863, `is_friend` :1883) is
  faction-template-only and has no player-flag arm.
- Difference: the contested flag is currently client-cosmetic. Attacking a flagged player in Tarren
  Mill correctly sets `PLAYER_FLAGS_CONTESTED_PVP` (after the F1 fix, on the right player), the
  client shows it, and the town guards ignore it forever. Upstream they aggro on sight. This is what
  makes F1's fix inert on the server side today, though the F1 fix is still required and correct.
- Reachability: `wow_dbc`'s `FactionTemplateRow` already carries `flags: PvpFlags`
  (`faction_template.rs:242`), `crates/world-core` already depends on `wow_dbc`, and
  `Dbc::faction_templates` is `pub` (`crates/dbc/src/lib.rs:182`) — the data is in hand.
- Suggested fix: an `is_contested_guard_faction(template_id)` accessor on `Dbc`, consumed by the
  port's reaction / attack-on-sight predicates so a contested player reads hostile to
  contested-guard factions in both directions. NOT applied: this belongs to the
  `entities__Unit_relations` slice, and the accessor's natural home is `crates/dbc/src/lib.rs`,
  held by a concurrent dispatch. Deliberately NOT written as a `- Resolution:` bullet.
- Resolution: FIXED — and the dispatch's suggested Rust home was WRONG in a way that would have left the
  fix inert. The `:168` twin belongs in `MapData::creature_hostile_to_player`
  (`world/map_data_reads.rs:3639`), NOT the `world.rs` delegate: `world.rs:1372` is the real
  creature-aggro scan, so putting the arm only on the `MapState` wrapper would have left the aggro
  compute blind. Upstream also orders the contested test BEFORE `GetForcedRankIfAny`, which is matched.
  New `Dbc::is_contested_guard_faction` testing `FACTION_TEMPLATE_FLAG_ATTACK_PVP_ACTIVE_PLAYERS`
  = `0x00001000` (`DBCEnums.h:87`), plus the `:246` twin inside `HasReputation` ahead of `IsAtWar`.
  Verified by parsing `data/dbc/FactionTemplate.dbc` directly (314 rows): **exactly 8** templates carry
  the bit — 121, 475, 637, 854, 1254, 1615, 1625, 1635 — and the live DB gives 17 of them spawns, 230
  total. Three stale doc comments corrected; the persuasion arm remains genuinely absent
  (`UNIT_FLAG_PERSUADED` is unmodelled) and the comment now claims only that.
  Seams: `Dbc::mark_contested_guard_faction` and `Dbc::push_faction` — the latter required because the
  `:246` arm sits inside `HasReputation` and is unreachable on an empty store.
  RED: `a contested player is hostile to a contested-guard faction (Relations.cpp:168) /
  left: Neutral / right: Hostile`, with both baseline asserts passing so the arm was provably the only
  difference.
- **Bot hazard — analysed rather than assumed, and a death loop is STRUCTURALLY IMPOSSIBLE.** Contested
  is set only on the AGGRESSOR of a player-vs-player engagement (`pvp_engagement_edges`,
  `world.rs:68095-68109`: the victim edge is `contested: false`), and `arm_combat_for_attack` requires
  both sides player-owned — so **a bruiser beating a bot cannot re-arm the flag.** That missing feedback
  edge is the loop-breaker; the 30-44k-deaths/hr incident in this project's history was self-sustaining
  precisely because bot targeting re-armed itself.
  Death also clears it: `kill_player` sets `in_pvp_combat = false`, unfreezing the 30 s contested timer
  in `tick_pvp_timers`, which iterates ALL sessions including ghosts — so the flag drops during the
  corpse run. Teleport and GM mode drop it outright. Worst case is ONE extra death per episode.
  Reaching contested at all is hard here: `game_type` defaults to 0 (PvE), bots never send
  `CMSG_TOGGLE_PVP` (zero hits across the playerbot crates), and `units_near_los`'s `pvp_admits` gate
  only lets a bot target an already-flagged enemy player.
  The hazard is one-directional and worse than filed, but in the SAFE direction: `bot_can_attack` uses
  raw `dbc.is_friendly`, and a Booty Bay Bruiser reads FRIENDLY to both factions, so a contested bot
  cannot fight back at all — it takes the beating and dies once. That is a separate unfiled bot-side
  gap, not a regression introduced here.

# Acknowledged divergences
None — nothing in this slice is implemented to acknowledge.

# Deferred (tracked)
None applicable. There is no PvP row in UPSTREAM_SYNC.md, so this gap is NOT on a
"Missing — owners" list. Per classification rule 4, an in-scope gap that the ledger
does not track is an **untracked gap** (reported above as F1), not a deferral. The
honor/RP weekly-decay economy is a separate not-started peripheral and is out of
scope for this slice by the brief.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md has no row for open-world PvP flagging. The state machine is
  untracked rather than deferred — the ledger should gain a PvP row (status
  not-started) with this slice as its scope so completeness audits flag it.
- Slice-brief naming nit (for the doc, not a code defect): `UNIT_BYTE2_FLAG_PVP` and
  `PLAYER_FLAGS_IN_PVP` are post-1.12 names. In the 2137d99 classic branch the
  visible flag is `UNIT_FLAG_PVP` in `UNIT_FIELD_FLAGS` (`Unit.h:478`), and the
  permanent-preference bit is `PLAYER_FLAGS_PVP_DESIRED` (`Player.h:378`). Any port
  should follow the 1.12 headers, not the later names.

# Out of scope
- Honor / RP weekly-decay economy (not-started peripheral) — excluded by brief.
- `IsPvPFreeForAll` / `PLAYER_FLAGS_FFA_PVP` (FFA-arena flag, `Unit.cpp:11061-11085`)
  — adjacent but a distinct mechanic, not part of the UpdatePvP/contested machine.
- BattleGround / capture-point hooks (`inPvPCapturePoint`, `isPvPFlagCarrier`) — these
  feed the same timers but the BG subsystem itself is out of scope here; the build
  scope above keeps the two bools so the freeze condition stays faithful.

# Coverage
- C++ symbols in slice: 8 core (`PvPInfo`, `UpdatePvP`, `UpdatePvPContested`,
  `UpdatePvPFlagTimer`, `UpdatePvPContestedFlagTimer`, `Unit::SetPvP`,
  `Unit::SetPvPContested`, the `UpdateZone`/`SetInCombatWith*` toggle edges) +
  3 flag constants (`UNIT_FLAG_PVP`, `PLAYER_FLAGS_CONTESTED_PVP`,
  `PLAYER_FLAGS_PVP_DESIRED`). Mapped via tags: 0. Missing: all of the above.
- Constants opened and value-checked against the upstream headers (not trusting tags):
  `UNIT_FLAG_PVP = 0x00001000` (Unit.h:478),
  `PLAYER_FLAGS_CONTESTED_PVP = 0x00000100`,
  `PLAYER_FLAGS_PVP_DESIRED = 0x00000200` (Player.h:377-378),
  `AREATEAM_NONE/ALLY/HORDE = 0/2/4` (DBCEnums.h:54-56),
  `AREA_FLAG_CAPITAL = 0x00000100` (DBCEnums.h:69).
- Delegated (wow_srp/gtker): none — this is pure server-side state + a unit-flag bit
  in the values update; no message-crate wire layout to delegate.
- Tests run: none. Nothing to test (feature absent); TEST_CMD not exercised since the
  finding is a clean MISSING confirmed by symbol/tag search.
