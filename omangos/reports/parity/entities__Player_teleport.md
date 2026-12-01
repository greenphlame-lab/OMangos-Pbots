---
area: entities (Player teleport / world transfer)
slice: Player::TeleportTo (near + far arms), HandleMoveWorldportAckOpcode, HandleMoveTeleportAckOpcode, same-map blink
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (F1-F3 verified and resolved 2026-08-03; F4 was already recorded FIXED 2026-08-01)
checked: 2026-06-16
---

# Summary
The teleport machinery is real and end-to-end: both arms exist, the near/far split is chosen
consistently at every call site (spell teleport, GM `.tele`, graveyard repop, transport crossing,
hearthstone), the far arm emits `SMSG_TRANSFER_PENDING` + `SMSG_NEW_WORLD` with a faithful
transport block, the old map releases the player, and `MSG_MOVE_WORLDPORT_ACK` re-enters the
destination map via `complete_worldport`/`worldport_packets`. General cross-map teleport WORKS
for the player (it is no longer transport-only — the GM-commands memory note "cross-map tele
blocked on transfer machinery" is stale; `gm_teleport` and the spell-teleport far branch both
dispatch `TeleportFar`). However, the implemented surface diverges from the C++ in four
behavioral ways that are squarely in-scope (not on the KNOWN deferral list): (F1) a far teleport
drops ALL of the player's auras instead of only the interrupt-flagged ones, and nothing
re-applies the survivors on arrival; (F2) a same-map teleport does not break combat; (F3) a
same-map teleport sends observers no relocation packet (no `MSG_MOVE_TELEPORT` / blink), so the
player appears frozen at the old spot to onlookers until the next movement heartbeat; (F4) the
`HasCharmer` pre-check is absent. F1 is the most serious — it is a player-visible loss of buffs
on every zone-line / portal / GM cross-map tele.

# Findings

## F1: far teleport wipes all auras instead of only interrupt-flagged ones [severity: major]
- C++: src/game/Entities/Player.cpp:2116-2117 (`Player::TeleportTo` far arm) removes only
  `RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_LEAVE_WORLD | _MOVING | _TURNING)` before
  `oldmap->Remove(this, false)`. The arrival (MovementHandler.cpp:238) additionally removes only
  `AURA_INTERRUPT_FLAG_ENTER_WORLD`. Net: long-duration buffs (Mark of the Wild, Blessings,
  food/well-fed, flasks, self-buffs) SURVIVE a cross-map teleport.
- Rust: crates/world-core/src/world.rs:39671 — `leave` (reached from `teleport_player_far`,
  world.rs:39784) calls `self.auras.clear(guid)`, removing every aura unconditionally.
  `teleport_player_far` (world.rs:39721-39789) snapshots only `position` and `aboard` onto the
  transferred `Player`; it never copies live auras into `player.stored_auras`, and `enter`
  (world.rs:39343-39346) re-applies only whatever `stored_auras` the struct carries (empty after
  an in-memory transfer — `stored_auras` is populated only by the DB login load,
  entities.rs:1964). Result: the player arrives on the new map with zero applied auras.
- Difference: cast Mark of the Wild (5232) on yourself, then `.tele Orgrimmar` from Eastern
  Kingdoms. C++: the buff is still up on arrival. Rust: the buff is gone. Same for every
  portal/zone-line cross-map tele.
- Suggested fix: in `teleport_player_far` (or `leave` when the cause is a transfer), snapshot the
  surviving (non-interrupt-flagged, non-expired) auras into `player.stored_auras` so `enter`'s
  existing `reapply_stored_auras` restores them; only the LEAVE_WORLD/MOVING/TURNING-flagged
  auras should be dropped.
- Resolution: `leave` cleared every aura and the in-memory transfer carried none, so a far teleport arrived stripped. `leave` (`crates/world-core/src/world.rs`) now snapshots each holder's remaining duration - `-1` for a permanent one, matching `_SaveAuras`' `GetAuraDuration()` - through `entities::save_aura_remaining` BEFORE `self.sim.aura.book.clear(guid)`, and `teleport_player_far` re-reads them with `entities::load_stored_auras` into `player.stored_auras` before `Outgoing::TransferToMap`, so the destination's `reapply_stored_auras` in `enter` restores them (cooldowns ride across the same way via `entities::load_cooldowns`). The surviving set is defined by the eager per-apply save gate `is_save_to_db_holder` in `crates/world-core/src/world/aura_state.rs`, a faithful port of `SpellAuraHolder::IsSaveToDbHolder` (SpellAuras.cpp:5863 - passive / channeled / single-target / LEAVE_WORLD / the eight Echoes of Lordaeron ids), so the finding's concrete case (Mark of the Wild across a `.tele`) now survives. Residual, narrower than the finding and inherent to gating on persistence rather than on the interrupt flag: a single-target or channeled holder that upstream would carry across is still dropped.

## F2: same-map teleport does not break combat [severity: major]
- C++: src/game/Entities/Player.cpp:2029-2030 (near arm) — `if (!(options &
  TELE_TO_NOT_LEAVE_COMBAT)) CombatStop();`. The callers in this slice
  (graveyard repop, GM `.tele` same map, resurrect-response rez) pass default options, so combat
  IS stopped.
- Rust: crates/world-core/src/world.rs:24098-24110 (`teleport_player`) — only
  `update_pvp_contested(.., false, true)` and a visibility refresh; no `end_attack` /
  `clear_threat_for` / combat stop. (The far arm gets it for free because `leave` ends combat at
  world.rs:39653-39663; the near arm does not.)
- Difference: die in melee range of a mob and repop at a same-map graveyard, or `.tele` to a
  same-map location while a creature is attacking you — in C++ the attacker drops you from its
  threat/combat; in Rust the creature stays latched onto you (the attacker's combat state is
  never cleared by the near teleport).
- Suggested fix: in `teleport_player`, mirror the far arm's combat teardown (`end_attack(guid)`,
  clear threat for/against the player) unless a NOT_LEAVE_COMBAT flag is threaded through.
- Resolution: the near arm never broke combat. `teleport_player` in `crates/world-core/src/world.rs` now calls `self.combat_stop(player_guid)` - tagged `upstream: Player::TeleportTo near arm - CombatStop()` - immediately before `update_pvp_contested(.., false, true)`, and `combat_stop`/`combat_stop_with` clears the player's threat, ends its own swing AND ends every melee state whose `target` is the player, which is the "creature stays latched" half the finding described. Oracle re-read 2026-08-03: the near arm is `if (!(options & TELE_TO_NOT_LEAVE_COMBAT)) CombatStop();`. `TELE_TO_NOT_LEAVE_COMBAT` is not threaded through, and no in-scope caller passes it.

## F3: same-map teleport sends observers no relocation / blink [severity: minor]
- C++: src/game/Entities/Unit.cpp:10985-10988 (`SendTeleportPacket`, invoked from the near arm at
  Player.cpp:2059) broadcasts `MSG_MOVE_TELEPORT` with the teleport `MovementInfo` to everyone in
  the set except the teleporter, so onlookers see the player jump to the new position.
- Rust: crates/world-core/src/world.rs:24105-24109 (`teleport_player`) only calls `refresh` on
  the teleporter and nearby observers. `refresh` (world.rs:39837-39840) keeps an
  already-visible entity in `now_visible` WITHOUT resending anything, so an observer who stays in
  range receives no destroy, no create, and no `MSG_MOVE_TELEPORT`. (The creature path
  `creature_near_teleport`, world.rs:21291-21320, DOES blink via destroy+create; the player path
  does not.)
- Difference: a mage Blinks (or a GM same-map-teleports) within view of another player; the
  observer sees the mage frozen at the old spot until the mage next sends a movement heartbeat,
  then snap. C++ shows the relocation immediately.
- Suggested fix: after the position update, broadcast a `MSG_MOVE_TELEPORT` (or the
  destroy+recreate blink the creature path already uses) to in-range observers.
- Resolution: observers received nothing on a same-map teleport. `teleport_player` in `crates/world-core/src/world.rs` now sends `destroy(player_guid)` to every observer near the OLD position and a `build_create` to every observer near the new one (both skipping the mover), then re-runs `refresh` per observer; the mover itself gets `MSG_MOVE_TELEPORT_ACK` built from a copy of its live `movement_info`, matching `Unit::SendTeleportPacket`'s "copy the MovementInfo, rewrite only the position" shape. Upstream broadcasts `MSG_MOVE_TELEPORT` to the others instead - an idiom divergence with the same observable relocation, and the same destroy+create blink the creature path (`creature_near_teleport`) already used. The mover's own visibility stays deferred to `teleport_acknowledged` on purpose (a refresh sent now is dropped by the still-teleporting client).

## F4: no HasCharmer pre-check on teleport [severity: minor] — FIXED 2026-08-01
- C++: src/game/Entities/Player.cpp:1931-1932 — `if (HasCharmer()) return false;` (a
  charmed/possessed player cannot teleport).
- Rust: no teleport path (`teleport_player`, `teleport_player_far`, `gm_teleport`) consults
  `self.charmed`. A possessed player would still teleport.
- Difference: edge case (possess + simultaneous teleport trigger). Low impact while the
  player-charm path is itself partial.
- Suggested fix: early-return from the teleport entry points when the player is in `self.charmed`.
- RE-DERIVED 2026-08-01 against cpp_root `../mangos-classic`
  @2137d9922 (the `forgejo` path above is dead). `Player::TeleportTo` is
  `src/game/Entities/Player.cpp:1920`; the guard is at **:1930-1932**
  (`// do not let charmed players/creatures teleport` / `if (HasCharmer()) return false;`),
  immediately after the `IsValidMapCoord` / `mEntry` lookup and **before** the battleground,
  instance, near/far and dismount arms — so it governs both arms of the split.
- The finding's Rust half is stale: the **near arm was already done** before this dispatch
  (`teleport_player`, an early return on `Controlled::is_charmed`), and charmed players are now
  modelled (`sim.controlled`, `drive_charmed_players`). Only the far arm was missing, and
  `gm_teleport` (`crates/world-core/src/world/gm_state.rs:740-751`) posts
  `MapCommand::TeleportFar` directly for a cross-map target, bypassing `teleport_player`
  altogether — so the near-arm guard could not cover it.
- Resolution: **FIXED** — the guard is now shared by both arms and cannot drift. New pure helper
  `teleport_blocked_by_charmer(Option<&pets::Aspect>)` (`crates/world-core/src/world.rs:573`) plus
  the thin accessor `MapState::charmer_blocks_teleport(guid)`
  (`crates/world-core/src/world.rs:39009`), consumed at
  `crates/world-core/src/world.rs:39021` (`teleport_player`, the pre-existing near guard rewritten
  onto the helper) and `crates/world-core/src/world.rs:61887-61890` (`teleport_player_far`, new —
  ahead of the session lookup and `SMSG_TRANSFER_PENDING`). Regression test:
  `a_charmed_player_may_not_teleport_by_either_arm` (world.rs tests), which also pins that a
  `SummonPet` aspect is *not* a charmer.
  - Fail-first transcript:
    ```
    $ cargo nextest run -p world-core a_charmed_player_may_not
    error[E0425]: cannot find function `teleport_blocked_by_charmer` in this scope   (x4)
    error: could not compile `world-core` (lib test) due to 4 previous errors
    ```
  - Green transcript:
    ```
    $ cargo nextest run -p world-core a_charmed_player_may_not
        PASS [   0.002s] (1/1) world-core
          world::tests::a_charmed_player_may_not_teleport_by_either_arm
         Summary [   0.003s] 1 test run: 1 passed, 1112 skipped
    ```
  - `clippy::too_many_lines` bites here: `teleport_player_far` was at 91 lines, so the guard was
    factored into `charmer_blocks_teleport` rather than inlined (104/100 with the inline form).
- Newly-reachable path check (post-fix): every `MapCommand::TeleportFar` poster can now be refused
  — `gm_state.rs:740`, the portal/areatrigger arms (world.rs:19437/19969/23052/31365/38987/49996),
  `world.rs:51728/51736`, `resurrect_ops.rs:183` (graveyard repop) and `battlegrounds.rs:286/1029`.
  The one that could strand a player is the graveyard repop, so it was checked: `kill_player`
  clears the victim's auras through `aura_state::on_aura_removed` → `handle_charm`
  (`crates/world-core/src/world.rs:39179` `self.uncharm(charmed)`), so a mind-controlled player is
  uncharmed by their own death *before* the repop teleport is posted. No stranding. Upstream has
  the identical refusal, so the remaining cases are bug-for-bug.
- Resolution: not an upstream bug. Refusing to teleport a charmed player is the intended guard
  (`Player::TeleportTo`'s `HasCharmer` check); "bug-for-bug" above only means identical. No
  UPSTREAM_BUGS entry.

# Acknowledged divergences
- Singleton/service + ByteBuffer->typed-crate + GUID->ObjectGuid idioms throughout: PARITY.
- Far-transfer as "old map releases the player, session stages it, new map re-adds on ack"
  (the teleport semaphore modelled as `pending_teleports` + `staged_transfer`/`worldport_acked`
  in bin/.../server.rs:499-614): faithful translation of the
  `SemaphoreTeleportFar`/`HandleMoveWorldportAckOpcode` handshake; the ack/staged-player race is
  handled both ways (server.rs:565-578 and 599-613).
- `SMSG_TRANSFER_PENDING` transport block (entry + source map) and `SMSG_NEW_WORLD` deck-local
  coordinates when riding a transport (world.rs:39737-39768): matches Player.cpp:2123-2179
  byte-for-byte in field order; delegated to wow_world_messages.
- `pending_teleports` gating stale inbound movement (world.rs:39484-39486) mirrors
  `ProcessMovementInfo`'s `IsBeingTeleported` early-out.
- Far arm combat/aura/pet teardown via `leave` (combat ended, pet/guardian dismissed): the
  combat and pet teardown match the C++ far arm; only the aura scope (F1) diverges.

# Deferred (tracked)
KNOWN (Movement ledger note) lists "movement validation/anticheat, swim/fly flags, transports"
as Missing. Anticheat order-counter handling on `MSG_MOVE_TELEPORT_ACK` is therefore DEFERRED,
not a finding: the Rust `teleport_ack` builder (update.rs:2178-2194) hardcodes
`movement_counter: 0` rather than the per-session `GetOrderCounter()`
(Unit.cpp:10974-10982), and the inbound `MSG_MOVE_TELEPORT_ACK` (server.rs:1454-1455) does not
validate the echoed counter. This is exactly the anticheat surface the ledger defers.

# Ledger & tag discrepancies
- The GM-commands memory note "cross-map tele blocked on transfer machinery" is STALE: general
  player cross-map teleport is fully wired (`gm_teleport` world.rs:29786-29799 dispatches
  `TeleportFar` for `map != self.map_id`; the spell-teleport far branch does the same,
  world.rs:24086-24093). Cross-map tele is NOT transport-only. Recommend updating the note.
- Provenance tags in this slice point at the correct upstream symbols (`Unit::NearTeleportTo`,
  `Player::TeleportTo`, `HandleMoveWorldportAckOpcode`, `SendInitialPacketsBeforeAddToMap`).
  No mis-tagged constants found.

# Out of scope
- Anticheat (`m_anticheat->Teleport`/`OrderAck`/`OrderSent`, MovementHandler.cpp:215/281/351):
  MAPPING.md "Do NOT port" + KNOWN-deferred.
- PlayerBot blocks (Player.cpp:1934-1939, MovementHandler.cpp:289-338 ENABLE_PLAYERBOTS): Do NOT
  port.

# Coverage
- C++ symbols in slice: Player::TeleportTo (near arm, far arm), HandleMoveWorldportAckOpcode,
  HandleMoveTeleportAckOpcode, Unit::SendTeleportPacket — 5; all mapped via tags. Missing
  behaviors (not whole symbols): aura-scope on far (F1), CombatStop on near (F2), observer
  MSG_MOVE_TELEPORT on near (F3), HasCharmer gate (F4). BG/instance/area-trigger lock-status
  branches of HandleMoveWorldportAck are stubs of larger absent subsystems (battlegrounds,
  dungeon persistence) — out of this slice's scope.
- Delegated (gtker): SMSG_TRANSFER_PENDING, SMSG_NEW_WORLD, MSG_MOVE_TELEPORT_ACK_Server via
  wow_world_messages — field order verified against C++ packet construction; end-to-end layout
  validated by the (ignored, Postgres-gated) e2e test `gm_tele_crosses_maps`
  (bin/.../e2e.rs:882-946) which asserts the client accepts PENDING+NEW_WORLD and the new map
  delivers the self-create. No standalone golden byte test for these three opcodes.
- Tests run: `cargo test -p world-core` — 360 passed, 0 failed, 8 ignored (the cross-map e2e is
  among the ignored, Postgres/MANGOS_DATA_DIR-gated).
