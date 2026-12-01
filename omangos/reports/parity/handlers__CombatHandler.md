---
area: handlers
slice: handlers__CombatHandler — CMSG_ATTACKSWING (HandleAttackSwingOpcode), CMSG_ATTACKSTOP (HandleAttackStopOpcode), CMSG_SETSHEATHED (HandleSetSheathedOpcode); SkillHandler CMSG_LEARN_TALENT / CMSG_UNLEARN_SKILL noted
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (one finding re-opened 2026-08-03 by the ledger audit — see its `- Status:` bullet)
checked: 2026-06-15
---

# Summary
The three CombatHandler request handlers are present and routed through the
map task. `HandleSetSheathedOpcode` is faithful in its gate and wire write
(rejects `sheathed >= MAX_SHEATH_STATE` = 3, writes `UNIT_FIELD_BYTES_2`,
broadcasts to onlookers) but omits the `Player::SetSheath` virtual-item-slot
update, so a remote observer's weapon-draw visual never changes (F3, minor).
`HandleAttackStopOpcode` maps cleanly to `end_attack` (client-initiated, no
combo/cast interrupt, no forced cancel — matching `AttackStop(false,false,
false,true)`). The attack-*start* path is where the divergences live: the Rust
`begin_player_attack` reproduces the alive/GM/already-in-combat gates of
`Unit::Attack`/`CanAttackNow` but **drops the entire `CanAttack` faction
check** — a player can `CMSG_ATTACKSWING` a friendly/same-faction/immune unit
and the server starts auto-attack and lands real damage (F1, major); and
because the handler early-returns when the attacker already has a combat
entry, a player **cannot switch melee targets** by attack-swinging a new enemy
the way `Unit::Attack`'s `AttackStop(true)`→re-engage does (F2, major). Neither
F1 nor F2 is enumerated under a "Missing — owners" task, so both are
untracked-gap findings. The known-open player attack-swing-cancel cosmetic is
correctly scoped to combat__Unit_target_selection F5 and is *not* re-reported
here. On the SkillHandler side, `CMSG_LEARN_TALENT` is handled; `CMSG_UNLEARN_SKILL`
is unimplemented (warns + drops — F5, minor).

# Findings

## F1: Player attack-swing has no faction/friendly gate — CanAttack is not enforced [severity: major]
- C++: src/game/Combat/CombatHandler.cpp:47-56 (`HandleAttackSwingOpcode`) →
  `mover->CanAttackNow(enemy)`; src/game/Entities/Relations.cpp
  (`Unit::CanAttackNow` → alive + not mounted + target alive + `CanAttack`).
  `Unit::CanAttack` rejects attacking a unit that `IsFriend`, carries
  `UNIT_FLAG_NOT_ATTACKABLE_1 | UNTARGETABLE | SPAWNING | TAXI_FLIGHT |
  UNINTERACTIBLE`, or is immune (`UNIT_FLAG_IMMUNE_TO_PLAYER/_NPC`), and gates
  player-vs-player on duel team / PvP / FFA. On failure the handler calls
  `mover->SendMeleeAttackStop(*enemy)` and returns — no combat starts.
- Rust: bin/vanilla-world-server/src/server.rs:853-855 dispatches to
  `map.attack(..)` → crates/world-core/src/world.rs:16362-16371
  (`begin_player_attack`) → :16374-16435 (`begin_attack`). The only gates are
  target-exists/not-respawning (:16364), attacker/target alive (:16379), GM
  mode (:16386), and not-already-in-combat (:16389). There is **no**
  `is_hostile`/`CanAttack` check anywhere on this path (the only `can_attack`
  helper, world.rs:401 `can_attack_source`, is used by the creature aggro scan,
  not the player request). `swing` (world.rs:21266) likewise does not re-check
  hostility before rolling the hit table and applying damage (:21321 onward).
- Difference: a player who sends `CMSG_ATTACKSWING` with the GUID of a friendly
  NPC, a same-faction non-PvP player, or an immune/untargetable unit starts a
  real auto-attack and deals melee damage to it. Concrete case: target a
  same-faction guard or a questgiver and swing — retail rejects it and sends
  the melee-attack-stop; here `begin_attack` inserts a `CombatState` and the
  next `resolve_combat` tick lands damage on the friendly unit. (The PvP duel /
  FFA / sanctuary cross-checks of `CanAttack` are entirely absent for the same
  reason.)
- Suggested fix: before `begin_attack` on the player request path, run a
  faction/flag attackability check mirroring `Unit::CanAttack` (friendly,
  not-attackable/untargetable/immune flags, PvP/duel rules); on rejection send
  the melee-attack-stop to the requesting client and do not engage. Do NOT apply.
- Resolution: `begin_player_attack` had no faction or flag gate, so a swing at a friendly/immune unit engaged and landed damage. `fn begin_player_attack` (`crates/world-core/src/world.rs`) now calls `fn can_player_attack` before engaging and, on refusal, replies `update::attack_stop(attacker, target, false)` to the nearby observer set - upstream's `SendMeleeAttackStop` -> `SendMessageToSet(data, true)` - and returns. `can_player_attack` ports `Unit::CanAttack` (Relations.cpp:351-417) with every flag checked by number against Unit.h: `NO_ATTACK_MASK` = SPAWNING 0x2 | NOT_ATTACKABLE_1 0x80 | UNTARGETABLE 0x10000 | TAXI_FLIGHT 0x100000 | UNINTERACTIBLE 0x2000000 (Unit.h:470/499/482/486/490), identical to the C++ `mask`; the IMMUNE_TO_PLAYER 0x100 / IMMUNE_TO_NPC 0x200 cross-checks in both directions (Unit.h:476-477); `in_duel_with` early-true for the PLAYER_DUEL_ARBITER arm; the `self.sim.dbc.is_friendly` rejection with the FFA-vs-FFA escape and the FACTION_FLAG_AT_WAR escape for reputation-tracked factions; and `combat_math::pvp_attack_admits` for player targets. A released-spirit ghost target is refused too (`Unit::isTargetableForAttack`'s `!IsAlive()`). Real location is `world.rs` `begin_player_attack` / `can_player_attack`, not the report's :16362.
- Reopened: DEEP_W0b 2026-10-19 — can_player_attack applies the PvP arm only when the target is an Entity::Player. A pet or totem owned by an unflagged enemy-faction player falls through to `true`, so the swing intent is accepted. Upstream keys on UNIT_FLAG_PLAYER_CONTROLLED and requires the owner's duel, PvP or FFA, and otherwise replies SendMeleeAttackStop. Damage is still blocked per swing by the faithful can_attack. What remains is begin_attack: it sends SMSG_ATTACKSTART and raises the pet's Aggro trigger when it was not already in combat. A stock client normally refuses this request on its own side, so in practice the gap is reached through bots or crafted packets. Proof: `reports/parity/deep_proofs/w0/handlers__CombatHandler_F1.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-delta-combat @bfe4614a7, merged to main): Same fix as relations#F2: a swing intent at an unflagged enemy player's totem or pet is refused, and becomes allowed once the owner is PvP-flagged. Test: world-core world::tests::a_swing_at_an_unflagged_players_totem_is_refused (RED before, GREEN after).

## F2: A player cannot switch melee targets — ATTACKSWING on a new enemy while engaged is a no-op [severity: major]
- C++: src/game/Entities/Unit.cpp:6539-6563 (`Unit::Attack`) — when
  `m_attacking` is set and the new `victim != m_attacking`, it calls
  `AttackStop(true)` (clears the old target) and falls through to engage the
  new victim (`_addAttacker`, `m_attacking = victim`, `MeleeAttackStart`). The
  1.12 client sends `CMSG_ATTACKSWING` with the new GUID (not ATTACKSTOP first)
  when you click a new enemy mid-fight, so this server-side switch is the only
  mechanism.
- Rust: crates/world-core/src/world.rs:16389 — `begin_attack` returns early on
  `self.combat.contains_key(&attacker)`, i.e. once a player is already swinging
  at target A, a `CMSG_ATTACKSWING` at target B is dropped and the player keeps
  attacking A. No code on the `begin_player_attack` path rewrites
  `CombatState.target` for a player (the `state.target =` mutations at
  world.rs:15714, :23181, :24150 are taunt/threat-driven creature switches, not
  the player request).
- Difference: in a multi-mob pull, clicking a second enemy and pressing attack
  does nothing — the player keeps auto-attacking the first target until it dies
  or the player sends an explicit ATTACKSTOP. Retail switches immediately.
- Suggested fix: on the player request path, when the attacker already has a
  combat entry whose `target` differs from the requested one, end the old
  engagement (the `AttackStop(true)` analogue) and begin the new one, rather
  than early-returning. Do NOT apply.
- Resolution: the player path early-returned whenever the attacker already had a combat entry, so a swing at a second mob was dropped. `fn begin_player_attack` (`crates/world-core/src/world.rs`) now does `if let Some(state) = self.sim.melee.state.get(&attacker) { if state.target == target { return; } self.end_attack(attacker); }` before `self.begin_attack(attacker, target, now)` - the `AttackStop(true)`-then-re-engage of `Unit::Attack` (Unit.cpp:6539-6563). The `if self.sim.melee.state.contains_key(&attacker) { return; }` the finding cited still exists but only inside `fn begin_attack`, and is unreachable from the player path because the previous engagement was just ended. Re-swinging the SAME target stays a deliberate no-op so the swing timer is not restarted, matching upstream where `victim == m_attacking` falls through without restarting timers.

## F3: SetSheath does not update virtual item slots — observers see no weapon draw/sheathe [severity: minor]
- C++: src/game/Entities/Player.cpp:7916-7944 (`Player::SetSheath`) — before
  the byte write it sets the three `UNIT_VIRTUAL_ITEM_SLOT_*` fields per state
  (melee → main/off-hand weapons; ranged → ranged weapon; unarmed → all null)
  via `SetVirtualItemSlot`, "so other players see the sheath change", then
  calls `Unit::SetSheath` (Unit.h:1372) to write
  `UNIT_FIELD_BYTES_2[SHEATH_STATE]`.
- Rust: crates/world-core/src/world.rs:30519-30536 (`set_sheathed`) writes
  `player.sheath_state` and broadcasts only `UNIT_FIELD_BYTES_2`
  (index 164). The virtual-item-slot fields are never touched on a sheath change.
- Difference: the sheath byte flips (the local client redraws its own
  pose from BYTES_2), but a remote observer relying on the virtual-item-slot
  fields to show the weapon model moving to/from the hand does not see it
  update on a draw/sheathe. Cosmetic, observer-only.
- Suggested fix: on sheath change, also set the three virtual-item-slot fields
  per state (melee/ranged/unarmed) and include them in the broadcast. Do NOT apply.
- Resolution: REFUTED — the port is already faithful and no change was made. The finding says
  `Player::SetSheath` "sets the three `UNIT_VIRTUAL_ITEM_SLOT_*` fields ... so other players see the
  sheath change". In 1.12 it does not: `Player::SetVirtualItemSlot` (`Player.cpp:7896`) **writes no
  update field at all** — it only burns a `TEMP_ENCHANTMENT_SLOT` charge, and only for `i < 2 && item`.
  The `UNIT_VIRTUAL_ITEM_*` fields are written for CREATURES only (`Creature::SetVirtualItem`,
  `Creature.cpp:2775-2794`) plus one GM command.
  So "players have no virtual item slots" is upstream's behaviour, not a gap, and `set_sheathed` is
  already correct. A do-not-fix note citing those line numbers was added at the call site so the next
  reader does not re-open it.
- Residual, real but wider and unfiled: drawing a melee weapon consumes a temp-enchant CHARGE upstream.
  The port's `TempEnchant` is duration-only with no charge model, which is a DB-column-level change.

## F4: Unarmed/out-of-range sheath value normalisation is a hard reject, not a clamp [severity: minor]
- C++: src/game/Combat/CombatHandler.cpp:71-75 rejects only `sheathed >=
  MAX_SHEATH_STATE` (>= 3). For 0/1/2 it calls `Player::SetSheath`, whose
  `switch` has a `default:` arm — but with the >= 3 guard upstream that arm is
  unreachable, so the C++ behavior for any accepted value is exact and the
  Rust `>= 3` reject (world.rs:30525) matches byte-for-byte.
- This is a confirmation, not a divergence: `MAX_SHEATH_STATE` = 3 verified at
  src/game/Entities/Unit.h:137; the Rust constant (world.rs:30523) matches.
  Listed only so the constant audit is on record.

## F5: CMSG_UNLEARN_SKILL is unimplemented (SkillHandler note) [severity: minor]
- C++: src/game/Entities/SkillHandler.cpp:69-81 (`HandleUnlearnSkillOpcode`) —
  reads `skill_id`, and if the skill has `SKILL_FLAG_CAN_UNLEARN`
  (`GetSkillInfo` predicate), calls `SetSkillStep(skill_id, 0)` to drop it
  (the "unlearn profession" button).
- Rust: no dispatch for `CMSG_UNLEARN_SKILL` (opcode 0x0202) in
  bin/vanilla-world-server/src/server.rs; the opcode IS modeled in the vanilla
  typed crate (`ClientOpcodeMessage::CMSG_UNLEARN_SKILL`), so it parses and
  falls into the `_ => tracing::warn!(opcode, "unhandled in-world opcode")`
  arm (server.rs:2228) — it warns and drops, which respects the
  no-silent-ignore policy but provides no behavior.
- Difference: a player who clicks "unlearn" on a profession sees nothing
  happen; the skill is not dropped. `CMSG_LEARN_TALENT` (the sibling handler,
  SkillHandler.cpp:26) IS handled (server.rs:2118, `map.learn_talent`).
- Suggested fix: implement the unlearn-skill path (validate the
  `CAN_UNLEARN` flag against the skill's race/class info, then set the skill
  step to 0 and replicate the skill removal). Note: outside the CombatHandler
  focus — recorded per the slice's SkillHandler note request. Do NOT apply.
- Resolution: `CMSG_UNLEARN_SKILL` (0x0202, Opcodes.h:552 == the crate's 0x0202) had no dispatch arm; it now dispatches at `ClientOpcodeMessage::CMSG_UNLEARN_SKILL` in `bin/vanilla-world/src/server.rs` -> `MapHandle::unlearn_skill` -> `fn unlearn_skill` in `crates/world-core/src/world.rs`. The unlearnable predicate is `Dbc::skill_can_unlearn` (`crates/dbc/src/lib.rs`), which walks `SkillRaceClassInfo` filtered by race and class mask and tests `flags & 0x020` - `SKILL_FLAG_CAN_UNLEARN` = 0x020 verified by number at DBCEnums.h:121 - i.e. the `GetSkillInfo` lambda of `HandleUnlearnSkillOpcode` (SkillHandler.cpp:69-81). It then zeroes the skill's three `PLAYER_SKILL_INFO_1_1` words (base 718 = 0x212 + `UNIT_END` 188 = 0xb6 + `OBJECT_END` 6, UpdateFields.h:216/176/31), unlearns the line's auto-trained spells and deletes the persisted row. That is not "beyond the C++" as the ledger row supposed: `SetSkillStep(id, 0)` -> `SetSkill(itr, 0, 0)` (Player.cpp:5412-5432) zeroes the same three words, calls `UpdateSkillTrainedSpells(id, 0)` and marks the row SKILL_DELETED. The port keeps the Vec slot with value/max zeroed so the other skills hold their positional slots.

# Acknowledged divergences
- `HandleAttackStopOpcode` → `attack_stop`/`end_attack`
  (server.rs:857-859, world.rs:16438-16453) faithfully maps
  `AttackStop(false,false,false,true)`: client-initiated (no forced
  attack-swing-cancel), no combo-point clear, no non-melee cast interrupt — it
  only removes the combat entry, broadcasts `SMSG_ATTACKSTOP`, and re-derives
  the in-combat flags. Matches the C++ argument set.
- The `IsUnit()` guid-type guard (CombatHandler.cpp:33-37) is implicitly
  enforced: `begin_player_attack` resolves the target via `self.map.get`
  (world.rs:16364), which returns `None` for a GameObject/Item GUID, so a
  non-unit target is rejected with the same observable (no attack) as the C++
  early return. The "target not found on the map" branch (CombatHandler.cpp:41-45)
  maps to the same `is_none()` guard.
- `begin_attack`'s alive (world.rs:16379) and GM-mode (:16386) gates stand in
  for `Unit::Attack`'s `IsAlive()`/`victim->IsAlive()` (Unit.cpp:6516) and the
  `Player::IsGameMaster` attackability check (Unit.cpp:6526) — behavior-preserving.
- Manager-singleton → map-owned-service translation (`CombatManager` →
  `Task::combat`) is the documented combat partial-port idiom and is not a
  finding (already acknowledged in combat__Unit_target_selection).
- `CMSG_LEARN_TALENT` is present and audited under the M4.q talents slice
  (server.rs:2118 → `learn_talent`); not re-audited here.

# Deferred (tracked)
- Ranged auto-shot (`CMSG_*` shoot / the ranged branch of attack start) is
  absent — KNOWN: "Ranged auto-shot is absent (no hunters)". Not a finding.

# Ledger & tag discrepancies
- The player attack-swing-cancel cosmetic (`SendAttackSwingCancelAttack` on a
  *server-side* AttackStop of a player) is correctly ledgered as
  combat__Unit_target_selection F5 (minor, known-open). The KNOWN note frames
  it as "Player attack-swing-cancel cosmetic"; that item covers ONLY the
  non-client-initiated stop. The faction-gate gap (F1 here) and the
  target-switch gap (F2 here) are distinct from it and are **not** tracked
  under any "Missing — owners" task — they should be added to the Combat
  partial-port note.
- `set_sheathed` (world.rs:30519) carries `upstream: HandleSetSheathedOpcode`
  and the constant `upstream: MAX_SHEATH_STATE` — both tags point at the right
  symbol and the value (3) is correct (Unit.h:137). No tag mismatch. The
  handler's tag does not advertise the missing `Player::SetSheath` virtual-item
  half (F3); the comment at world.rs:30532-30534 acknowledges the BYTES_2
  sub-byte simplification but not the virtual-item-slot omission.

# Out of scope
- Melee damage / hit-table internals (`RollMeleeOutcomeAgainst`,
  `CalculateMeleeDamage`, armor reduction, glancing) — swept under
  combat__Unit_* reports; not re-audited.
- `Player::SetSheath`'s `GetWeaponForAttack`/`SetVirtualItemSlot` machinery
  beyond the observable F3 gap.

# Coverage
- C++ symbols in slice: 3 CombatHandler handlers (HandleAttackSwingOpcode,
  HandleAttackStopOpcode, HandleSetSheathedOpcode) + their helpers
  (CanAttackNow, CanAttack, Unit::Attack, Unit::AttackStop, Player::SetSheath,
  Unit::SetSheath) + 2 SkillHandler notes (HandleLearnTalentOpcode,
  HandleUnlearnSkillOpcode). Mapped via dispatch + map-task handlers: ATTACKSWING
  → begin_player_attack/begin_attack; ATTACKSTOP → attack_stop/end_attack;
  SETSHEATHED → set_sheathed; LEARN_TALENT → learn_talent. Missing handler:
  CMSG_UNLEARN_SKILL (F5).
- Constants verified against upstream: MAX_SHEATH_STATE = 3 (Unit.h:137 vs
  world.rs:30523) — match. SMSG_ATTACKSWING_NOTINRANGE = 0x0145,
  SMSG_ATTACKSWING_BADFACING = 0x0146 (world.rs:14143/:14163) — used on the
  swing-resolve path (out of this slice's request scope) but values consistent
  with Opcodes.h. UNIT_FIELD_BYTES_2 = 164 (world.rs:30521) — matches the
  vanilla UpdateFields layout.
- Delegated (wow_srp/gtker): none on this path beyond the typed
  CMSG_ATTACKSWING/CMSG_ATTACKSTOP/CMSG_SETSHEATHED decode (delegation verified
  — server.rs reads `swing.guid`, `sheathed.sheathed.as_int()` straight from
  the gtker models).
- Tests run: none available (no TEST_CMD supplied; no golden test pins the
  sheath BYTES_2 broadcast or the attack-start gates).
