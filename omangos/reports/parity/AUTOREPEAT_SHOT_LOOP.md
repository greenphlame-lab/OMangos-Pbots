---
area: game/Entities — Unit::_UpdateAutoRepeatSpell (Auto Shot / wand Shoot re-fire loop)
slice: Unit.cpp:4151-4228 `Unit::_UpdateAutoRepeatSpell` against world.rs `update_auto_repeat` / `valid_auto_repeat_target` / `fire_auto_shot` / `interrupt_auto_repeat_on_move`
cpp_root: ../mangos-classic/src
baseline: commit 725c1684
checked: 2026-08-01
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT — 2 confirmed divergences, 1 test defect")
---

# Summary

Opened while settling whether the combat/aura batch (`eb1d8379`) had destabilised
`e2e::hunter_auto_shot_repeats_then_cancels`. It had not (see `E2E_BASELINE.md`), but reading
`Unit::_UpdateAutoRepeatSpell` line by line against the port surfaced two real divergences in the
loop itself and one defect in the test.

What is faithful and was checked: the 0.5 s wind-up (`m_AutoRepeatFirstCast`) including its re-arm
while a non-melee cast is in flight; the movement rule, both arms — a spell carrying
`AURA_INTERRUPT_FLAG_MOVING` (wand Shoot) is cancelled, anything else (Auto Shot) only re-arms the
wind-up (`world.rs:60197 interrupt_auto_repeat_on_move`, driven from `world.rs:60882`); standing
the shooter up before the shot; ammo consumption failing the shot
(`SPELL_FAILED_NO_AMMO` → interrupt); and rescheduling before firing.

# Findings

## F1: Auto-repeat keeps shooting the original target after the shooter switches target [severity: major]

- C++: `Unit.cpp:4195-4213` re-reads the shooter's **current selection** on every tick, not the
  guid the spell was cast at:
  ```cpp
  Unit* currSpellTarget = GetMap()->GetUnit(m_currentSpells[CURRENT_AUTOREPEAT_SPELL]->m_targets.getUnitTargetGuid());
  Unit* currTarget = nullptr;
  // Check i there is new target
  ObjectGuid const& currTargetGuid = GetTargetGuid();
  if (!currTargetGuid.IsEmpty() && currTargetGuid.IsUnit())
  {
      if (!currSpellTarget || currTargetGuid != currSpellTarget->GetObjectGuid())
          currTarget = GetMap()->GetUnit(currTargetGuid);
      else
          currTarget = currSpellTarget;
  }
  if (!currTarget || !CanAttack(currTarget)) { InterruptSpell(CURRENT_AUTOREPEAT_SPELL); return; }
  SpellCastTargets targets;
  targets.setUnitTarget(currTarget);
  ```
  The shot is then aimed at `currTarget`. Switching target mid-Auto-Shot therefore retargets the
  loop with no recast — the behaviour every hunter relies on, and the reason an empty selection
  stops the loop.
- Rust: `crates/world-core/src/world.rs:59986 update_auto_repeat` reads `state.target` from
  `AutoRepeatState`, which is written once at cast time
  (`crates/world-core/src/world/cast_state.rs:642`) and never updated afterwards — `rg auto_repeat`
  finds no write to `.target` anywhere. The loop keeps firing at the original victim regardless of
  `UNIT_FIELD_TARGET`, and clearing the selection does not stop it.
- Difference: retargeting mid-shot silently does nothing; deselecting does not interrupt.
- Reachability: every hunter and every wand-using caster, on every ranged pull. Measure before
  fixing, but this is the common path, not an edge case.
- Resolution: FIXED (2026-08-02), `crates/world-core/src/world.rs:62372` `auto_repeat_target`.
  The loop re-reads the shooter's current target guid every tick (`MapData::unit_target` — a
  player's `CMSG_SET_SELECTION` selection, else the melee victim `Unit::Attack` set, which is this
  port's `GetTargetGuid`), writes it back onto the armed state when it moved
  (`world.rs:62345-62355`) and aims the shot at it, so switching target retargets the loop with no
  recast and an empty target guid interrupts it. Bot arm (the "fixing something makes dead code
  live" check): a bot has no client to send `CMSG_SET_SELECTION`, and `.bot pull`
  (`playerbot/src/commands.rs:1686`) plus the ranged-pull leaf
  (`playerbot/src/engine/bt/combat_engage.rs:371`) call `auto_shoot` WITHOUT a preceding
  `attack()`, so a bot can hold an armed loop with an empty target guid — for a bot only, the armed
  target stands in for the selection its client would have sent, or every commanded ranged pull
  would cancel on its first tick. A human shooter still takes the reference's interrupt.

## F2: The interrupt condition is range-and-respawn, not `CanAttack` [severity: minor]

- C++: `Unit.cpp:4209` interrupts on `!currTarget || !CanAttack(currTarget)` — target gone,
  or no longer a legal victim (faction flipped, evading, immune, feign death, friendly). The
  out-of-range interrupt is separate and comes from the `spell->SpellStart(&targets) != SPELL_CAST_OK`
  arm at `Unit.cpp:4222`, which runs `Spell::CheckCast` — so **both** the min-range
  (`SPELL_FAILED_TOO_CLOSE`) and max-range checks apply to every re-fire.
- Rust: `crates/world-core/src/world.rs:60025 valid_auto_repeat_target` checks only
  (a) the target is not awaiting respawn and (b) horizontal distance ≤ `spell_range_max` plus both
  combat reaches. There is no `CanAttack` equivalent and no **minimum**-range check, though
  `spell_range_min` is available (`crates/world-core/src/world/cast_state.rs:545`).
- Difference: a target that becomes unattackable without dying — evade/leash home, a faction
  change, a shapeshift-immune or feigning target — keeps drawing shots; and a shooter whose target
  closes inside Auto Shot's dead zone keeps firing where upstream would interrupt on
  `SPELL_FAILED_TOO_CLOSE`.
- Note the two halves live in different places upstream: fold `CanAttack` into
  `valid_auto_repeat_target` and the range pair into the `fire_auto_shot` cast result, rather than
  piling both into the pre-check.
- Resolution: FIXED (2026-08-02), each half where the reference puts it.
  - `crates/world-core/src/world.rs:62372` — `valid_auto_repeat_target` is gone, replaced by
    `auto_repeat_target`: target-gone (`is_empty` / awaiting respawn) **and** `can_attack`, the
    port's `Unit::CanAttack`. That is the whole pre-check, with no range in it.
  - `crates/world-core/src/world.rs:62428` `fire_auto_shot` (now returning the reference's
    `SpellStart(&targets) != SPELL_CAST_OK`) opens with
    `crates/world-core/src/world.rs:62397 auto_repeat_in_range` →
    `crates/world-core/src/world.rs:586 auto_repeat_range_ok`: `dist > maxRange + rangeMod` is
    `SPELL_FAILED_OUT_OF_RANGE`, `minRange && dist < minRange + rangeMod` is
    `SPELL_FAILED_TOO_CLOSE`. The re-fire is NOT a triggered cast — `TRIGGERED_AUTOREPEAT` is
    `0x10` (SpellDefines.h:436) while `m_IsTriggeredSpell` reads `TRIGGERED_OLD_TRIGGERED`
    (Spell.cpp:436) — so `CheckRange` really does run on every shot.
  - Constants read by number, not by name: `SpellRange.dbc` was dumped directly (28 rows) — index
    74 is `8..30`, 94 `8..40`, 5 `0..40`, and **only** index 2 (the 0..5 melee row) carries a
    non-zero `flags` word, so `GetMinMaxRange`'s `SPELL_RANGE_FLAG_RANGED` arm is unreachable in
    1.12 and the minimum takes the same `rangeMod` widening as the maximum.
  - Ordering note: upstream `CheckItems` (Spell.cpp:5026) precedes `CheckRange` (:5050), but it
    only *checks* the round — `TakeAmmo` spends it after every check passes, so the port runs the
    range gate before the ammo draw; both refusals end in the same `InterruptSpell`.
  - Test: `world.rs:65980` `an_auto_repeat_refire_checks_both_ends_of_the_ranged_band`.
  - Red transcript (against the tree as it stood — the max-only gate):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(an_auto_repeat_refire_checks_both_ends)'
        thread 'world::tests::an_auto_repeat_refire_checks_both_ends_of_the_ranged_band'
        panicked at crates/world-core/src/world.rs:65718:9:
        inside the dead zone: SPELL_FAILED_TOO_CLOSE
         Summary 1 test run: 0 passed, 1 failed, 1274 skipped
    ```
    Green after the fix; `1260 tests run: 1260 passed` for the crate.
  - No harness note: `update_auto_repeat`/`fire_auto_shot` hang off `MapState` (live `PgPool`), so
    the transcript covers the pure range predicate; the `CanAttack` arm and the target re-read are
    wiring, verified by construction and by `cargo nextest run -p world-core`.

## F3: `hunter_auto_shot_repeats_then_cancels` asserts three shots against ambient creature AI [severity: minor]

- The test (`bin/vanilla-world/src/e2e.rs:4874`) targets whatever creature the login burst creates
  first, stands 12 yards away, and demands three uninterrupted `SMSG_SPELL_GO`s. That creature
  aggroes, walks, fights back, and sometimes kills the level-1 hunter.
- Measured alone on `725c1684`: 5 failures in 30 runs (17 %); on `eb1d8379~1`: 4 in 11 (36 %).
  Every failure is a re-fire, never the first shot, and every one is preceded by
  `SMSG_CANCEL_AUTO_REPEAT` — twice with `SMSG_DURABILITY_DAMAGE_DEATH` behind it (the hunter
  died). Full trails in `E2E_BASELINE.md`.
- The server's cancel is faithful (F2's arm: the target left range / stopped being attackable), so
  the defect is the test's, not the port's. The repair is a target the test controls — a seeded,
  non-retaliating creature at a fixed distance — not a longer deadline: 40 s is already four times
  the 8.8-9.5 s a passing run takes.
- The failure now names the interrupt: the wait records the opcodes it saw and reports them in its
  error context (`e2e.rs:5086`), instead of the bare "no matching server packet within the deadline"
  that made this look like a timing problem for two sessions.
- Resolution: FIXED — but the stated cause was PARTLY REFUTED and the real mechanism is different.
  The finding calls the test flaky (5/30). It is not flaky today: it fails **4 out of 4** at HEAD, and
  it fails on the FIRST shot rather than a re-fire. Three defects, all the test's own, established by
  experiment rather than inference:
  (1) It never sent `CMSG_SET_SELECTION`. `Unit::_UpdateAutoRepeatSpell` (`Unit.cpp:4195-4214`)
  re-reads `GetTargetGuid()` and interrupts when empty; the port's `auto_repeat_target` is faithful and
  substitutes the armed target only for bots. This was the sole combat e2e that never selected —
  and adding selection ALONE did not fix it, so the investigation continued rather than declaring victory.
  (2) 12 yards is inside Auto Shot's DEAD ZONE. `SpellRange.dbc` row 114 (spell 75's `rangeindex`) is
  min 8 / max 35, and `Spell::CheckRange` widens both by combined combat reach. Measured by bisection
  against a seeded immobile target: refused at 12, fires at 20, refused at 40, so combined reach is in
  (4,5). The old test stood 1.5 yards from the dead-zone edge, and which side it landed on depended on
  which creature the login burst created first and how big its model was — that IS the "ambient AI"
  flake the finding named, but the mechanism is range, not AI.
  (3) The target was arbitrary (`objects.first()` of the first creature-bearing update): sometimes
  unattackable, sometimes far away.
  Fix: a seeded dummy the test owns — a Boar-template clone (2809, real model and reach) with faction
  14 and `staticflags1 = UNKILLABLE 0x8 | SESSILE 0x100 | NO_MELEE_FLEE 0x100000` (verified live:
  SESSILE -> `ai_rooted` blocks the chase push, UNKILLABLE -> `death_prevented`, NO_MELEE_FLEE ->
  `set_melee_disabled`), spawned 20 yards along +x from the `playercreateinfo` row so the hunter never
  moves, with selection sent. Rows cleaned up.
- Evidence: RED four consecutive runs at HEAD (0 passed, 1 failed each), GREEN five consecutive runs
  plus a serial re-check — 6/6, all well under the 40 s deadline. A single green would not have been
  evidence for a test filed as flaky.
- One hypothesis explicitly refuted along the way: inbound heartbeats being dropped. Probe — heartbeat
  the hunter to 40 yards from a seeded dummy; it failed OUT OF RANGE, proving relocation packets are
  applied. No server regression there.
