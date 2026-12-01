---
area: entities
slice: entities__Player_regen (Player::Regenerate / RegenerateHealth / RegenerateAll + OCTRegen{HP,MP}PerSpirit, REGEN_TIME_FULL cadence)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F4 all verified and resolved 2026-08-03)
checked: 2026-06-15
---

# Summary
The core regen loop is faithful: the 2 s cadence (500 ms × 4 = REGEN_TIME_FULL=2000), the
spirit-based OCT health/mana formulas (per-class coefficients verified line-by-line against
Unit.cpp's OCTRegenHPPerSpirit / OCTRegenMPPerSpirit, with the per-tick/per-second halving
correctly cancelled), the five-second mana rule (5000 ms, keyed on last_mana_use), the
out-of-combat-only rage decay (25 raw = 2.5 displayed per 2 s), energy refill (+20 per 2 s),
in-combat health suppression with the dedicated combat-regen auras, and the dead/ghost gate all
match upstream. Four behavioural gaps remain, all minor: the ×1.5 sitting health-regen bonus is
not applied; the in-FSR partial spirit regen (m_modManaRegenInterrupt via MOD_MANA_REGEN_INTERRUPT)
is treated as full suppression; SPELL_AURA_INTERRUPT_REGEN (94) does not block rage decay; and
SPELL_AURA_MOD_POWER_REGEN_PERCENT (110) is not applied to rage/energy. None are named in KNOWN,
so all four are untracked-gap findings, but each affects a narrow, low-population set of vanilla
spells/states. No critical wire or combat-math defect.

# Findings

## F1: Sitting players miss the ×1.5 out-of-combat health regen [severity: minor]
- C++: src/game/Entities/Player.cpp:2414-2415 (`RegenerateHealth`) — `if (!IsStandState()) addvalue *= 1.5;`
  multiplies the spirit-based health regen by 1.5 while sitting, out of combat.
- Rust: crates/world-core/src/world.rs:13355-13376 (`regenerate_players`, health block). The player's
  `stand_state` (entities.rs:277, tracked and broadcast) is never read here; the regen amount is
  `per_second * 2 * (100+pct)/100` with no sitting multiplier.
- Difference: a seated, non-eating player out of combat regenerates health at 1.0× instead of 1.5×.
  Concrete: a level-1 priest (spirit ~ low) sitting OOC heals 50% slower than the reference; the
  classic "sit to recover faster" behaviour is absent. (Food/drink eat-down uses the separate
  periodic AURA_MOD_REGEN/POWER_REGEN path and is unaffected.)
- Suggested fix: in the OOC health branch, multiply `amount` by 1.5 when `player.stand_state != 0`.
- Resolution: the sitting x1.5 out-of-combat health bonus was simply not applied. `regenerate_players` in `crates/world-core/src/world.rs` now reads `let sitting = player.stand_state != 0;` and multiplies the out-of-combat health amount by 1.5, tagged `upstream: RegenerateHealth `if (!IsStandState()) addvalue *= 1.5``; re-verified 2026-08-03 against `Player::RegenerateHealth` (Player.cpp), where that line closes the normal-regen block. Narrower residual, outside the finding's out-of-combat scope: C++ also applies the x1.5 in the MOD_REGEN_DURING_COMBAT in-combat arm, while the port's in-combat arm collapses to `amount * combat_allowed/100 + combat_flat` without it. No regen golden test exists in the crate; verified by reading.

## F2: Five-second rule fully suppresses spirit mana regen, ignoring MOD_MANA_REGEN_INTERRUPT [severity: minor]
- C++: Player.cpp:2335-2345 (`Regenerate`, POWER_MANA) + StatSystem.cpp:570-576 (`UpdateManaRegen`).
  During the FSR, C++ uses `m_modManaRegenInterrupt = power_regen_mp5 + power_regen * interrupt%/100`,
  where interrupt% comes from SPELL_AURA_MOD_MANA_REGEN_INTERRUPT (capped at 100). So a caster with
  Arcane Meditation / Reflection / Mage Armor keeps a fraction of spirit regen while casting; gear
  mp5 (power_regen_mp5) regenerates regardless.
- Rust: world.rs:13396-13411 (`regenerate_players`, PowerKind::Mana). `if !recently_cast { ... }`
  regenerates 0 from spirit during the 5 s window; `MOD_MANA_REGEN_INTERRUPT` (kind 144) is not read.
- Difference: a mage with rank-3 Arcane Meditation (interrupt% = 30) regenerates 0 mana while casting
  in the FSR instead of 30% of spirit regen. The mp5 component is modeled separately as a periodic
  drink/food aura (AURA_MOD_POWER_REGEN, auras.rs:186-193), so true gear mp5 does keep ticking — the
  gap is specifically the interrupt-percent partial-spirit slice.
- Suggested fix: when `recently_cast`, regenerate `mana_per_spirit * clamp(interrupt%,0,100)/100`
  using the MOD_MANA_REGEN_INTERRUPT total, rather than zero.
- Resolution: the five-second rule suppressed spirit regen entirely instead of keeping the interrupt fraction. `regenerate_power` (`PowerKind::Mana` arm) in `crates/world-core/src/world.rs` now scales the per-tick spirit value by `self.sim.aura.book.modifier_total(guid, MOD_MANA_REGEN_INTERRUPT, 0).clamp(0, 100) / 100` while `recently_cast`, with `const MOD_MANA_REGEN_INTERRUPT: u32 = 134` - checked BY NUMBER against `SPELL_AURA_MOD_MANA_REGEN_INTERRUPT = 134` (SpellAuraDefines.h:269), so the report's "kind 144" was the wrong constant and the port uses the right one; the shape matches `Player::UpdateManaRegen`'s `m_modManaRegenInterrupt = power_regen_mp5 + power_regen * modManaRegenInterrupt / 100.0f` including the >100 clamp. Gear mp5 still rides the separate periodic AURA_MOD_POWER_REGEN path, exactly as the finding scoped it.

## F3: SPELL_AURA_INTERRUPT_REGEN does not block rage decay [severity: minor]
- C++: Player.cpp:2313 (`RegenerateAll`) — rage decay runs only when
  `!IsInCombat() && !HasAuraType(SPELL_AURA_INTERRUPT_REGEN)` (aura 94, SpellAuraDefines.h:229).
- Rust: world.rs:13389-13395 (PowerKind::Rage). Decay is gated on `!in_combat` only; aura 94 is not
  modeled anywhere (no hit in world-core/auras).
- Difference: a warrior carrying an INTERRUPT_REGEN aura out of combat still loses 2.5 rage/2 s in the
  port, where the reference would hold rage. Low impact in vanilla (aura 94 is rare).
- Suggested fix: skip the rage-decay branch when the player has aura kind 94.
- Resolution: rage decay was gated on `!in_combat` alone. The `PowerKind::Rage` arm of `regenerate_power` (`crates/world-core/src/world.rs`) now also requires `!self.sim.aura.book.has_kind(guid, INTERRUPT_REGEN)` with `const INTERRUPT_REGEN: u32 = 94` - checked BY NUMBER against `SPELL_AURA_INTERRUPT_REGEN = 94` (SpellAuraDefines.h:229) and against `Player::RegenerateAll`'s `if (!IsInCombat() && !HasAuraType(SPELL_AURA_INTERRUPT_REGEN)) Regenerate(POWER_RAGE, diff)`.

## F4: MOD_POWER_REGEN_PERCENT not applied to rage/energy regen [severity: minor]
- C++: Player.cpp:2352-2355 (rage) and 2362-2365 (energy) — each multiplies addvalue by
  `(amount+100)/100` for every SPELL_AURA_MOD_POWER_REGEN_PERCENT aura whose miscvalue matches the
  power type.
- Rust: world.rs:13383-13395 — energy is a flat +20, rage a flat -25; no MOD_POWER_REGEN_PERCENT (110)
  multiplier is applied to either. (The mana path also omits it, but mana is the dominant case and the
  base-rate question is excluded from this slice.)
- Difference: an effect that scales a rogue's energy regen or a warrior's rage decay via aura 110 has
  no effect in the port. Rare in vanilla.
- Suggested fix: scale the rage/energy amount by the summed MOD_POWER_REGEN_PERCENT for the matching
  power before truncation.
- Resolution: energy gain and rage decay were flat +20 / -25 with no percent aura. Both arms of `regenerate_power` (`crates/world-core/src/world.rs`) now fold in `modifier_total(guid, MOD_POWER_REGEN_PERCENT, POWER_ENERGY | POWER_RAGE)` as `(base * (100 + pct.max(-100))) / 100`, with `const MOD_POWER_REGEN_PERCENT: u32 = 110` (SpellAuraDefines.h:245) and misc values POWER_RAGE = 1 / POWER_ENERGY = 3 - mirroring the two miscvalue loops in `Player::Regenerate` (`addvalue *= (m_amount + 100) / 100.0f`); the raw bases were re-derived at diff = 2000 from `uint32(diff/100)` = 20 and `uint32(diff/200) * 2.5` = 25. The port sums the matching auras and applies the percent once where C++ multiplies per aura - identical for a single aura, which is every 1.12 case.

# Acknowledged divergences
- Spirit source uses EFFECTIVE (gear+enchant) spirit via `equipped_stats().spirit`
  (world.rs:13359, 13404). The base-vs-effective-spirit question is excluded from this slice (covered
  by entities__Player_UpdateStats) and is not re-filed here.
- The OCT mana formula's per-second halving in C++ (`addvalue /= 2.0`) is intentionally folded out in
  Rust: `mana_per_spirit` returns the per-2s value and is applied once, matching C++'s
  `(raw/2) × uint32(diff/1000)` = raw at diff=2000. Documented at world.rs:35220-35221. Parity.
- In-combat health suppression: C++ gates the whole RegenerateHealth normal block on combat; Rust
  always enters the block but collapses it to `amount*combat_allowed/100 + combat_flat` in combat, so
  with no combat-regen auras the result is 0 — same observable outcome (world.rs:13362-13369).
- Five-second value 5000 ms (Unit.h:2255 SetLastManaUse) matches `Duration::from_secs(5)`
  (world.rs:13401). Energy +20 and rage -25 raw match `uint32(2000/100)*1.0` and
  `uint32(2000/200)*2.5*1.0` at the default rate configs.
- Rage stored at ×10 scale (raw 25 = 2.5 displayed); consistent with the documented rage scale.

# Deferred (tracked)
None. KNOWN names "Player vitals (health/mana/spirit) are live; five-second rule modeled
(last_mana_use); rage ×10 scale" as the implemented surface — the four gaps above are not named there,
so they are untracked-gap findings, not deferrals.

# Ledger & tag discrepancies
- The provenance tag at world.rs:13324 and the helpers at 35201/35220 correctly cite
  `Player::RegenerateAll/Regenerate/RegenerateHealth` and `Unit::OCTRegen{HP,MP}PerSpirit`; class
  coefficients verified against the cited symbols. No wrong-file/wrong-symbol tags found.
- All numeric constants opened in-source and value-matched: REGEN_TIME_FULL=2000 (Unit.h:1005) vs
  REGEN_EVERY_TICKS=4 × 500 ms; SetLastManaUse=5000 (Unit.h:2255) vs 5 s; energy /100, rage /200×2.5,
  and every per-class HP/MP coefficient match their upstream lines.
- KNOWN claim "health/mana/spirit live" is accurate for the common path but overstates completeness:
  the sitting bonus (F1) and FSR-interrupt partial regen (F2) are absent. Suggest a doc note that the
  health sitting multiplier and MOD_MANA_REGEN_INTERRUPT partial regen are not yet modeled.

# Out of scope
None encountered (no Eluna/PlayerBot/AHBot/SOAP symbols in this slice).

# Coverage
- C++ symbols in slice: 5 (RegenerateAll, Regenerate, RegenerateHealth, OCTRegenHPPerSpirit,
  OCTRegenMPPerSpirit) + the REGEN_TIME_FULL cadence and the UpdateManaRegen rate it depends on.
  Mapped via tags: all 5 (regenerate_players + health_per_spirit + mana_per_spirit). Missing: none
  structurally; 4 behavioural sub-rules diverge (F1-F4).
- Delegated (wow_srp/gtker): none — regen is hand-written engine logic, no wire layout in this slice.
- Tests run: `cargo nextest run -p world-core` — 298 passed, 8 skipped. No regen-specific golden test
  exists; the formulas are exercised indirectly only.
