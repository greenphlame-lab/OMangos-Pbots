---
area: combat — Spell crit math
slice: Unit spell-crit chance + damage bonus (this fork: CanCrit / GetCritChance / GetCritMultiplier / CalculateCritAmount / CalculateSpellCritChance / RollSpellCritOutcome / IsSpellAbleToCrit) and the MOD_SPELL_CRIT_CHANCE / MOD_CRIT_PERCENT / MOD_CRIT_DAMAGE_BONUS aura kinds
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: FIXED (deep-check majors batch 1, 2026-10-20)
---

# Summary
Spell crit is entirely unmodeled in the Rust port. The C++ spell-cast damage
path rolls a per-school spell-crit chance (`Unit::RollSpellCritOutcome` →
`CalculateSpellCritChance` → `GetCritChance(entry, school)`), and on a crit
multiplies the computed damage by `GetCritMultiplier` (×1.5 for magic spells,
×2 for melee/ranged abilities) in `CalculateCritAmount`, tagging the log with
`SPELL_HIT_TYPE_CRIT` and the proc with `PROC_EX_CRITICAL_HIT`. The Rust
`land_spell` path (`crates/world-core/src/world.rs`) applies `school_damage`,
`weapon_damage`, and `heal` at their base computed value with **no crit roll,
no ×1.5/×2 multiplier, no `SPELL_HIT_TYPE_CRIT` flag, and a hardcoded
`PROC_EX_NORMAL_HIT`** on every proc trigger. None of the crit-chance / crit-
damage aura kinds (52, 57, 71, 163, 179) are handled in `auras.rs`. The named
slice symbols (`SpellCriticalDamageBonus`, `SpellCriticalHealingBonus`,
`IsSpellCrit`, `GetUnitSpellCriticalChance`) do not exist verbatim in this fork
— it refactored crit into the `Get*Crit*` family above; the audit was performed
against the real symbols.

Because the dispatch asked specifically whether the implemented spell-crit math
is faithful, and there is **no implemented spell-crit surface to be faithful or
unfaithful**, the verdict is MISSING rather than DIVERGENT. This gap is *not*
listed under "Missing — owners" in either the Spells/auras or Combat ledger note
(see Ledger discrepancies); the melee-side crit it shares constants with is fully
modeled, so this is a real, untracked hole, not a documented deferral.

# Findings

## F1: Spell casts never roll or apply a critical hit [severity: major]
- C++: `src/game/Entities/Unit.cpp:1814-1845` (`Unit::DealDamageBySchool` /
  spell damage block) rolls `crit = RollSpellCritOutcome(...)`
  (`Unit.cpp:3906-3916`); on a crit it sets `HitInfo |= SPELL_HIT_TYPE_CRIT`
  and `damage = CalculateCritAmount(pVictim, damage, spellInfo)`
  (`Unit.cpp:3614-3628`). `Spell.cpp:1656` performs the same roll for
  per-effect direct casts and `Spell.cpp:1273` tags the log.
- Rust: `crates/world-core/src/world.rs:14485-14726` (`World::land_spell`).
  The `school_damage`/`weapon_damage`/`heal` branches apply the base value
  straight to `apply_damage` / health, build the damage log via
  `update::spell_damage_log(...)` / `spell_heal_log(...)` with no crit field,
  and call `trigger_procs(..., spells::PROC_EX_NORMAL_HIT, ...)` at every site
  (world.rs:14598-14613, 14645-14660). No call to anything resembling
  `RollSpellCritOutcome` / `CalculateCritAmount` exists; the spell executor
  `spells::execute` (`crates/world-core/src/spells.rs:1112`) returns a
  `CastOutcome` (`spells.rs:818`) with no crit/`is_crit` field.
  Tag searched: `upstream:.*SpellCritical|SpellCrit|RollSpellCrit|CalculateCritAmount|GetCritChance` → no match in `crates/`.
- Difference: a player Fireball (spell 133) that should crit for ×1.5 always
  lands for exactly its base+spellpower amount; the client never shows a yellow
  crit number (no `SPELL_HIT_TYPE_CRIT`), and crit-gated procs (Ignite-style,
  `spell_proc_event` rows keyed on `PROC_EX_CRITICAL_HIT`) can never fire from a
  spell. Concrete input: any direct-damage magic/melee-ability cast — the
  damage distribution is missing its entire upper crit tail.
- Suggested fix: port `RollSpellCritOutcome` + `CalculateSpellCritChance` +
  `CalculateCritAmount` into `land_spell`, gate on `IsSpellAbleToCrit` /
  `SPELL_ATTR_EX2_CANT_CRIT`, set the crit flag on `spell_damage_log`, and feed
  `PROC_EX_CRITICAL_HIT` to the proc calls on a crit. Do NOT apply.
- Resolution: ported the crit family into `MapTask` (world.rs):
  `roll_spell_crit` (RollSpellCritOutcome + CanCrit + the melee-ability
  auto-crit-on-not-standing branch), `spell_crit_chance_magic` /
  `spell_crit_chance_weapon` / `spell_crit_chance_done`
  (CalculateSpellCritChance + GetCritChance + GetCritTakenChance),
  `is_spell_able_to_crit` (IsSpellAbleToCrit's effect-based half),
  `player_controlled` (CanCrit's UNIT_FLAG_PLAYER_CONTROLLED gate),
  `crit_amount` → free fn `spell_crit_amount` (CalculateCritAmount +
  GetCritMultiplier). `land_spell` (world.rs ~14564) now rolls once per landing,
  multiplies the bonused school_damage/weapon_damage/heal values, sets the wire
  crit tag (`hit_info = HitInfo::AffectsVictim`, the 0x02 = SPELL_HIT_TYPE_CRIT
  byte) on both spell_damage_log sites + `critical = true` on the heal log, and
  feeds `proc_ex = PROC_EX_CRITICAL_HIT` to the four proc trigger calls
  (world.rs ~14625/14633/14672/14680). `IsSpellAbleToCrit`'s effect gate is
  ported; the `SPELL_ATTR_EX2_CANT_CRIT` / `SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS`
  / `SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK` halves need fields not on
  `SpellTemplate` — see "Shared-file edit needed" below.
- Reopened: DEEP_W0b 2026-10-19 — Rust auto-crits a melee-class ability against any victim holding a Feign Death aura, creatures included. Upstream auto-crits only a PLAYER victim that is not in a stand state, and SetFeignDeath never changes the stand state. A rogue's Sinister Strike on a feigning hunter therefore always crits in Rust, while upstream rolls normally. Two smaller sub-claims fail: ENERGIZE-only spells can never reach the roll upstream (Spell.cpp:1651 needs m_damage>0||m_healing>0), so that missing arm is unobservable. Counting stand states 7 and 9 as not standing is a niche case. Proof: `reports/parity/deep_proofs/w0/combat__Unit_SpellCrit_F1.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-delta-combat @bfe4614a7, merged to main): Melee auto-crit no longer keys on Feign Death. It applies only to a PLAYER victim with !IsStandState (new is_stand_state: states 7 and 9 count as standing), and the same predicate is shared by the white-swing victim_sitting. The ENERGIZE sub-claim is unobservable upstream (needs m_damage>0||m_healing>0), so nothing changed there. Test: world-core world::tests::a_standing_feigning_victim_is_not_auto_crit_by_a_melee_ability (RED before, GREEN after).

## F2: Crit-chance and crit-damage aura kinds are unhandled [severity: major]
- C++: `MOD_CRIT_PERCENT` (52), `MOD_SPELL_CRIT_CHANCE` (57),
  `MOD_SPELL_CRIT_CHANCE_SCHOOL` (71), `MOD_CRIT_DAMAGE_BONUS` (163),
  `MOD_ATTACKER_SPELL_CRIT_CHANCE` (179) feed `m_modSpellCritChance[]` /
  `m_modCritChance[]` (`Unit.cpp:3884`, `3904`; `SpellAuras.cpp:113/118/132`)
  and are read by `GetCritChance` (`Unit.cpp:3489-3542`) and `GetCritMultiplier`
  (`Unit.cpp:3566-3605`).
- Rust: `crates/world-core/src/auras.rs` — `rg -ni crit` returns **zero**
  matches; none of these aura ids are matched in the aura-apply dispatch.
- Difference: talents/items that grant spell crit (e.g. a Mage's points into
  crit, +crit gear) have no effect even once F1 is fixed, because the chance
  inputs are never accumulated. With F1 unfixed this is moot, but it is a
  second, independent gap on the same feature.
- Suggested fix: accumulate kinds 52/57/71/163/179 into a per-school crit-chance
  table on the unit and consume it from the (to-be-ported) spell-crit roll. Do
  NOT apply.
- Resolution: `auras.rs`'s generic aura-effect storage already records every
  un-specialized kind as `(kind, misc, amount)`, so these five are queryable via
  the existing `modifier_total` / `modifier_total_masked` helpers — no new storage
  was needed. Added named constants with provenance tags
  (`AURA_MOD_CRIT_PERCENT` 52, `AURA_MOD_SPELL_CRIT_CHANCE` 57,
  `AURA_MOD_SPELL_CRIT_CHANCE_SCHOOL` 71, `AURA_MOD_CRIT_DAMAGE_BONUS` 163,
  `AURA_MOD_ATTACKER_SPELL_CRIT_CHANCE` 179, auras.rs ~71) and wired them into the
  roll: 57 (all-school) + 71 (school-masked) feed the magic crit chance
  (`m_modSpellCritChance`), 52 feeds the melee-ability crit chance
  (`m_modCritChance`), 179 on the victim adds to the hostile-cast crit chance
  (GetCritTakenChance), 163 on the caster scales the damage crit multiplier
  (GetCritMultiplier). Heals correctly ignore 163 and 179 (heal path skips them).

# Acknowledged divergences
- Melee crit is fully and faithfully modeled and is **out of this slice's
  scope**: `combat::resolve_attack` (`combat.rs:235-288`) rolls the crit band on
  the hit die, `crit_from_agility` (`combat.rs:100`) derives the player base
  chance, sitting-player auto-crit (`combat.rs:235-241`, world.rs:19900) and the
  `MeleeOutcome::Crit → PROC_EX_CRITICAL_HIT` mapping (world.rs:19506) match
  `Unit.cpp:2730-2768` and `createProcExtendMask`. The melee `2.0` multiplier
  (`combat.rs:43`) matches the C++ default attack multiplier. This is the
  weapon-side crit the ledger documents as shipped; it is not a finding.
- Refactor idiom: the slice's named symbols (`SpellCriticalDamageBonus`,
  `IsSpellCrit`, `GetUnitSpellCriticalChance`) are this fork's older
  TBC/WotLK-era API. The 2137d99 fork replaced them with the
  `CanCrit`/`GetCritChance`/`GetCritMultiplier`/`CalculateCritAmount` family
  (Unit.cpp:3462-3656, 3842-3916). Audited against the real symbols — this is a
  naming change in the oracle, not a port divergence.

# Deferred (tracked)
None for spell crit. The Spells/auras "Missing — owners" list
(UPSTREAM_SYNC.md:101-104) names channeled casts (#49), spell hit/resist +
`spell_proc_event` procEx gates (#50 M4.p, shipped), talents/spellmods (#51),
and area auras (M7) — **spell crit is not among them**. M4I_AUDIT.md does not
mention crit at all, and none of the crit-chance aura kinds (52/57/71/163/179)
appear in its level-≤12 aura table, which is why M4.i never exercised this path.
That explains the omission but does not make it a tracked deferral.

# Ledger & tag discrepancies
- **Untracked gap (feeds doc update).** Neither the Spells/auras note
  (UPSTREAM_SYNC.md:95-104) nor the Combat note (lines 126-138) lists "spell
  crit roll / ×1.5 spell crit multiplier / crit-chance auras" under
  "Missing — owners". The Combat note's only crit-adjacent "Missing" entry is
  "weapon-skill crit/cap refinements" (line 138), which is melee. M4.p
  (UPSTREAM_SYNC.md:102, the hit/resist + procEx slice) is described as
  shipped, and the procEx machinery it added does drive
  `PROC_EX_CRITICAL_HIT` from melee — but the spell-cast proc sites still pass
  `PROC_EX_NORMAL_HIT` unconditionally, so the procEx gate can never observe a
  spell crit. Recommend adding an explicit "Missing — owner" entry for spell
  crit to the Spells/auras ledger note.
- No provenance tags point at the spell-crit C++ symbols (correctly — nothing
  is ported), so there are no mis-tagged constants to report for this slice.
  All five crit-aura ids and `SPELL_HIT_TYPE_CRIT = 0x02` were value-verified
  against `SpellAuraDefines.h:187/192/206/298/314` and
  `SharedDefines.h:464` per the constant-distrust rule.

# Shared-file edit needed (orchestrator, not in ALLOWED_FILES) — RESOLVED
RESOLUTION (2026-06-15): all three attribute gates are now landed.
- `SpellTemplate` (spells.rs) gained `attributes_ex2: u32`, `attributes_ex3: u32`,
  loaded via `clamp_u32(row.attributesex2)` / `clamp_u32(row.attributesex3)` from the
  live `vanilla.spell_template` (columns verified present, both `bigint`). The three flag
  consts are defined in spells.rs: `SPELL_ATTR_EX2_CANT_CRIT = 0x2000_0000`,
  `SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK = 0x0000_8000`,
  `SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS = 0x2000_0000` (SpellDefines.h:131/153/167 verified).
- `MapTask::is_spell_able_to_crit` (world.rs) now short-circuits on
  `SPELL_ATTR_EX2_CANT_CRIT` (SpellMgr.h:309/329).
- `roll_spell_crit` (world.rs) routes `SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK` (wand Shoot)
  through the weapon/ranged crit band regardless of DmgClass (Unit.cpp:3521).
- The crit-multiplier block (world.rs:~14790) skips the caster crit multiplier and the
  `SPELL_HIT_TYPE_CRIT` wire tag when `SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS` is set on
  the damage path (Unit.cpp:1841); the heal-crit path is unaffected, matching upstream.
- sqlx offline cache regenerated. Test `cant_crit_spell_is_never_able_to_crit` (world.rs)
  pins the CANT_CRIT gate. `cargo nextest run -p world-core` green.

# Out of scope
None encountered (no Eluna/PlayerBot/AHBot/etc. in this slice).

# Coverage
- C++ symbols in slice: 8 effective (`CanCrit`, `GetCritChance` ×3 overloads,
  `GetCritMultiplier`, `CalculateCritAmount`, `CalculateSpellCritChance`,
  `RollSpellCritOutcome`, `IsSpellAbleToCrit`). Mapped via tags: 0. Missing:
  all of them — spell crit is unimplemented. Verified by reading
  `land_spell`/`execute`/`auras.rs` directly, not just tag search.
- Delegated (wow_srp/gtker): none — this is gameplay math, not wire/auth.
- Tests run: `cargo nextest run -p world-core crit` → 2 passed
  (`combat::tests::crit_from_agility_interpolates_by_level`,
  `combat::tests::sitting_players_eat_critical_hits`), 233 skipped. Both are
  melee. No `spell_crit` test exists (`... spell_crit` would match nothing).
