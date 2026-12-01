---
area: combat split-damage auras (SPELL_AURA_SPLIT_DAMAGE_PCT 81 / SPLIT_DAMAGE_FLAT 153) + re-entrancy guard
slice: Unit::CalculateDamageAbsorbAndResist split branch + apply_damage redirect/guard
cpp_root: ../mangos-classic/src
baseline: commit 9688a328
checked: 2026-06-25
status: FIXED (F1 resolved and re-verified 2026-08-03 — the split gate now carries `attacker != target`; F2 resolved; its bug-for-bug port later reverted, U111)
---

# Summary
The split-damage redirect (Blessing of Sacrifice flat 153, Soul Link 30% pct 81) is a
close, faithful port: flat-before-pct ordering, post-absorb position, the alive/in-world/
distinct-caster guard, the school-mask test, and the re-entrancy guard that makes the
redirected hit bypass the caster's own absorb and re-split are all correct and match the
C++ byte-for-byte in the common case. Two real divergences exist, both low-frequency:
(F1, CONFIRMED) the Rust redirect lacks the C++ outer guard "only split if the original
damage has a non-null caster distinct from the victim", so self-inflicted and environmental
damage (Hellfire, fall, lava, slime) is redirected to a Blessing-of-Sacrifice / Soul-Link
caster in Rust but never in C++; (F2, FLAGGED) when a split aura's caster is immune to the
hit's school the two implementations diverge on victim-damage accounting and loop abort.
Aura values are read generically from Spell.dbc EffectBasePoints, so the 30%/flat amounts
are correct by construction; enum ids 81/153 verified against SpellAuraDefines.h.

# Findings

## F1: Rust splits self-inflicted and environmental damage; C++ never does [VERDICT: CONFIRMED-DIVERGENCE] [severity: minor]
- C++: `game/Entities/Unit.cpp:2526-2527` (`Unit::CalculateDamageAbsorbAndResist`) — the entire
  flat+pct split block is wrapped in `if (caster && caster != this)`, i.e. it only ever runs when
  the *original* damage has a non-null caster that is not the victim. Reinforced upstream:
  `game/Entities/Player.cpp:1010-1040` (`Player::EnvironmentalDamage`) calls
  `CalculateDamageAbsorbAndResist(this, ...)` (caster == the victim) for LAVA/SLIME, and for
  FALL/DROWNING/FATIGUE/FIRE skips `CalculateDamageAbsorbAndResist` entirely — so environmental
  damage is NEVER split. Self-cast periodic damage (e.g. Hellfire) ticks with caster == victim
  and is likewise excluded by line 2527.
- Rust: `crates/world-core/src/world.rs:49819-49826` (`apply_damage`) and
  `world.rs:49704-49748` (`split_damage_redirects`) — the split block is gated only by
  `!is_redirect && damage > 0`; it never inspects the inbound `attacker`. The only caster check
  is the per-aura `caster == target` exclusion (`world.rs:49720`). Environmental damage routes
  through `world.rs:76725` `apply_damage(guid, damage, guid, ...)` (attacker == target == victim)
  and self-damage call sites (`world.rs:76590`, `76725`, periodic ticks at `38438`/`38512`/`38864`
  with caster == holder) all reach the split block. A distinct, alive split-aura caster is still
  redirected to.
- Difference: Paladin casts Blessing of Sacrifice (aura 153, flat) on a warrior; warrior takes
  fall damage or stands in lava. C++: paladin takes nothing (environmental never splits).
  Rust: the flat chunk is redirected to the paladin. Same for a Hellfire-channeling warlock who
  also carries a split aura — C++ skips the split on the self-tick, Rust does not. State is not
  corrupted; it is an over-redirect in a corner case.
- Suggested fix: thread the inbound `attacker` into the split gate and skip
  `split_damage_redirects` when `attacker == target` (mirroring `caster && caster != this`);
  for environmental damage the attacker is already `guid`, so this guard alone covers it.
- Resolution: the split block was gated only on `!is_redirect && damage > 0` and never inspected the inbound attacker, so environmental and self-inflicted damage bled onto a Blessing of Sacrifice / Soul Link caster. The gate in `apply_damage_with` (`crates/world-core/src/world.rs`) is now `if !is_redirect && damage > 0 && attacker != target`, mirroring `Unit::CalculateDamageAbsorbAndResist`'s `if (caster && caster != this)` (Unit.cpp:2526-2527): environmental damage passes `attacker == target`, so a falling or lava-standing player carrying a split aura no longer redirects, and a self-cast periodic (Hellfire) tick is excluded by the same test. The comment above the gate records the environmental case and the upstream cite. Pinned by `an_immune_split_caster_makes_the_victim_eat_the_whole_hit`, `split_damage_divides_evenly_across_targets`, `split_damage_leaves_a_single_target_whole` (`cargo nextest run -p world-core --run-ignored all -E 'test(/split_damage/) + test(/an_immune_split_caster/)'` green 2026-08-03).

## F2: Split-caster school-immunity — divergent loop abort and victim-damage accounting [VERDICT: FLAGGED-NEEDS-JUDGMENT] [severity: minor]
- C++: `game/Entities/Unit.cpp:2551-2555` (flat) and `2585-2589` (pct) — if the split aura's
  caster `IsImmuneToDamage(schoolMask)`, C++ sends `SPELL_MISS_IMMUNE` and `return`s out of the
  *entire* `CalculateDamageAbsorbAndResist`. That aborts any remaining split auras, the
  death-prevention step (line 2602), and the final `*absorb = damage - remainingDamage - *resist`
  writeback (line 2607) — so `*absorb` stays 0 and the victim ends up taking the full post-resist
  damage, with the already-subtracted split portion not credited.
- Rust: `crates/world-core/src/world.rs:49820-49825` — the outer loop subtracts the split from the
  victim (`damage = damage.saturating_sub(amount)`) *before* the nested `apply_damage(caster, ...)`,
  which returns 0 for the immune caster (school-immunity check at `world.rs:49783`). The loop then
  continues to the next redirect. Net: in Rust the victim's damage IS reduced by the split, the
  caster takes nothing, and later splits/death-prevention still run.
- Difference: only observable when a split aura's caster is immune to the hit's school (e.g. a
  Soul-Link warlock immune to shadow while the pet takes a shadow hit). Extremely rare; magnitude
  bounded by the split share. Judgment: faithfully reproducing the C++ "abort all mitigation and
  let the victim eat the full hit" quirk is arguably not worth the complexity, but it is a true
  behavioral difference, hence flagged rather than dismissed.
- (No fix sketch — flagged for judgment, not confirmed.)
- Resolution: FIXED bug-for-bug. The `[FLAGGED-NEEDS-JUDGMENT]` marker was not a decision — per
  `M4I_AUDIT.md` the only permitted skips are its "Intentional divergences" section, which has one
  entry about environmental fire damage.
  Upstream `Unit.cpp:2551-2555`/`2585-2589` sends `SendSpellMiss(SPELL_MISS_IMMUNE)` then a bare
  `return`, ABOVE `*absorb = damage - remainingDamage - *resist` at `:2607` — so the caller's `absorb`
  stays 0 and the victim eats the full post-resist hit while the shield pools already spent stay spent.
  `split_damage_redirects` now returns `(caster, spell, amount)`; an immune caster gets
  `SMSG_SPELLLOGMISS` with `SpellMissInfo::Immune` (7, by number) and then
  `damage = landed; absorbed = 0; break`. Splits already dealt to earlier casters stand, exactly as
  upstream's already-executed `DealDamage` calls do.
  RED: `the writeback upstream skips leaves *absorb at 0 / left: 40 / right: 0`; mutation-checked.
- Suspected upstream bug, replicated and recorded in the test doc: mitigation the victim paid for is
  silently discarded.
- Resolution: the bug-for-bug port above is reverted. An immune split caster is announced with
  `SPELL_MISS_IMMUNE`, takes nothing, and the victim keeps its share off and its absorb credited;
  later split auras still run. Upstream bug U111 in `docs/porting/UPSTREAM_BUGS.md` (An immune
  split-damage caster discards the victim's whole mitigation); fixed in 2a4b147f, pinned by
  `an_immune_split_caster_takes_nothing_and_the_victim_keeps_its_mitigation`.
- Harness trap worth passing on: the first version of this test used a PLAYER victim and failed with
  health 0 — depleting an absorb pool calls `remove_aura` -> `refresh_aura_modifiers`, which recomputes
  a player's stat-derived max health and clamped the hand-set 2000 HP to 21. The test uses a creature
  victim.

# Verified-faithful
- Flat-before-pct order: Rust `for &kind in &[SPLIT_DAMAGE_FLAT, SPLIT_DAMAGE_PCT]`
  (`world.rs:49714`) matches C++ flat loop (2529) then pct loop (2567). VERIFIED-FAITHFUL.
- Post-absorb position: Rust splits `damage` after `damage = damage - absorbed`
  (`world.rs:49806`, split at `49819`); C++ splits `remainingDamage` after the mana-shield absorb
  loop and after resist. Resist is applied upstream of `apply_damage` in Rust. VERIFIED-FAITHFUL.
- Alive / in-world / distinct caster guard: Rust `caster == target || map.get(caster).is_none ||
  health()==0` (`world.rs:49720-49725`) maps to C++ `!caster || caster == this || !IsInWorld() ||
  !IsAlive()` (2540, 2578). map.get acting as IsInWorld is the documented map-local idiom.
  VERIFIED-FAITHFUL.
- School-mask test: Rust `misc.unsigned_abs() & school_mask == 0 && misc != -1` (`world.rs:49731`)
  matches C++ `(m_miscvalue & schoolMask) == 0` (2535, 2573); the `misc != -1` shortcut reproduces
  C++'s all-schools behavior (-1 raw bits & any mask != 0). VERIFIED-FAITHFUL.
- Re-entrancy guard: C++ deals the split via `DealDamage(..., SPLIT_DAMAGE, ...)` (2564, 2597);
  `DealDamageMods` for SPLIT_DAMAGE only fires AI hooks and applies no absorb (Unit.cpp:863-887),
  and `DealDamage` does not re-enter `CalculateDamageAbsorbAndResist` — so the caster's split
  portion bypasses the caster's shields and never re-splits. Rust models this with
  `damage_split_guard` (`world.rs:49788-49795`, `49822-49824`): the nested `apply_damage(caster)`
  sees `is_redirect == true` and skips both absorb and the split block. Chained splits
  (caster B itself carrying a split aura redirecting to C) are prevented in both. VERIFIED-FAITHFUL.
- Math: flat `remaining.min(amount)` (`world.rs:49736`) == C++ `min(remainingDamage, m_amount)`
  (2544-2547); pct `remaining*amount/100` (`world.rs:49738`) == C++ `uint32(remaining*amount/100.0f)`
  (2581) — float-vs-int truncation identical for realistic damage (< 2^24). VERIFIED-FAITHFUL.
- Values: amounts/misc sourced from Spell.dbc EffectBasePoints/EffectMiscValue via the generic
  arm of `parse_aura_effects` (`crates/world-core/src/auras.rs:385-387`); aura ids 81/153 confirmed
  against `game/Spells/SpellAuraDefines.h:216,288`. Soul Link (25228) and Blessing of Sacrifice
  present in Spell.dbc. Percentages correct by construction. VERIFIED-FAITHFUL.

# Coverage
- C++ symbols: `Unit::CalculateDamageAbsorbAndResist` split branch (Unit.cpp:2526-2599),
  `Unit::DealDamageMods` SPLIT_DAMAGE path (863-887), `Player::EnvironmentalDamage` (1010-1040),
  SpellAuraDefines.h enum — all read.
- Rust: `world.rs` split_damage_redirects (49704-49748), apply_damage redirect+guard
  (49754-49829), environmental_damage (76701-76726), auras.rs parse_aura_effects (327-390) — read.
- Tests: split_damage_share unit tests (world.rs:81140+) cover the *multi-target even-division*
  helper, NOT the 81/153 redirect/guard. No unit test pins the flat-before-pct order, the
  re-entrancy guard, or the self/environmental exclusion. Recommend a regression test for F1.
- Not re-flagged: no existing reports/parity/*.md covers the 81/153 redirect (combat__Unit_DealDamage
  and auras__* checked).
