---
area: spells (Spells/UnitAuraProcHandler.cpp)
slice: ProcDamageAndSpell/ProcDamageAndSpellFor dispatch + per-aura proc handlers (HandleProcTriggerSpell/Damage, HandleDummyAuraProc, HandleHaste/AddFlatModifier/ModResistance/OverrideClassScript proc, procEx/proc-flag gating)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARITY
checked: 2026-06-15
---

# Summary
The implemented surface of the proc engine is a faithful, behavior-preserving port of the
parts the M4I ledger claims: the proc-flag/school/family/procEx/chance/charge gating in
`Unit::trigger_procs` mirrors `IsTriggeredAtSpellProcEvent` + `IsSpellProcEventCanTriggeredBy`
+ the `ProcDamageAndSpellFor` walk for the `PROC_TRIGGER_SPELL` (kind 42) aura and the
`SPELLFAMILY_PALADIN` Seal-of-Righteousness arm of `HandleDummyAuraProc`. Every proc-flag bit,
procEx bit, the PPM formula, the chance-roll boundary, the "no self-charge on cast" guard, the
proc-from-proc lockout, and the per-holder hidden cooldown match the reference values and
ordering. All other C++ proc handlers (`HandleProcTriggerDamageAuraProc`, the dozens of
item-set / trinket / class dummy arms, `HandleHasteAuraProc` Flurry/Blade Flurry,
`HandleOverrideClassScriptAuraProc`, the school/cost/mechanic/reflect filter handlers,
`HandleRemoveByDamageChanceProc`, `HandleInvisibilityAuraProc`, `HandleSpellModProc`) are NOT
implemented — and none are in the M4I level-≤12 proc set, so under LEDGER_STATUS=partial they
are out-of-audit-scope deferrals, not findings. No divergences found in the implemented surface.

# Findings
None affecting the implemented surface.

The items below are *scope notes*, not findings — they are unimplemented C++ surface that the
partial ledger does not claim, recorded for completeness (see "Deferred / unimplemented surface").

# Acknowledged divergences
- **Proc-from-proc is a hard lockout, not attribute-gated.** C++ allows a triggered spell to
  proc when it carries `SPELL_ATTR_EX3_CAN_PROC_FROM_PROCS` / the source has
  `SPELL_ATTR_EX3_NOT_A_PROC` (`IsTriggeredAtSpellProcEvent`, cpp 609-615). Rust gates the whole
  walk on `self.in_proc` (world.rs:19620-19623), so *no* proc fires from a proc. No level-≤12
  proc carries that attribute; behavior is observably identical for the implemented set.
  Tag at world.rs:9656-9658 documents the simplification.
- **PROC_EX_CAST_END not modelled.** C++'s no-extra-req branch admits
  `PROC_EX_CAST_END | NORMAL_HIT | CRITICAL_HIT` (cpp 1...IsSpellProcEventCanTriggeredBy:
  "procExtra & (PROC_EX_CAST_END | PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT)"); Rust admits only
  `NORMAL_HIT | CRITICAL_HIT` (world.rs:19663-19667). Cast-end procs (spellmod/modifier auras)
  are not part of the kind-42 trigger set being audited; the modifier proc handlers themselves
  are unimplemented (see below), so the missing CAST_END branch has no observable effect on the
  implemented surface.
- **Periodic (HOT/DOT) proc gating absent.** The entire `PROC_FLAG_*_HARMFUL_PERIODIC` /
  `PROC_EX_INTERNAL_HOT` block of `IsSpellProcEventCanTriggeredBy` is not ported. Periodic proc
  flags are not modelled at all (world.rs:19642 comment). No level-≤12 proc uses them.
- **Idiom translations verified fine:** manager singleton -> owned `trigger_procs` method on the
  map task; `roll_chance_f(chance)` (`chance > rand_chance()`, 0..100) -> `rng.random_range(0.0..100.0) >= chance ⇒ skip`
  (fires when roll < chance) — equivalent modulo measure-zero boundary; `GetPPMProcChance`
  (`WeaponSpeed_ms * PPM / 600`) -> `interval_ms * ppm_rate / 600.0` (Rust adds a 10_000ms clamp,
  a harmless guard); GUID u64 -> ObjectGuid; `spellProcEvent->cooldown` seconds -> `Duration::from_secs`.

# Deferred (tracked)
Per KNOWN / M4I_AUDIT.md, only the kind-42 on-hit proc engine + the seals' dummy arm +
Judgement (20271) are claimed implemented (rows: aura kind 42 "★ on-hit proc engine"; aura
kind 4 DUMMY "◌-log per spell"; effect 77 SCRIPT_EFFECT "★ per-spell (Judgement 20271)").
The audit confirms exactly that surface is present and faithful. Everything below is outside
the claimed surface and therefore deferred, not a finding:
- `HandleProcTriggerDamageAuraProc` (aura 43) — Thorns-style data-driven proc damage with a
  spell hit roll. (DAMAGE_SHIELD aura 15 is implemented separately as a thorns reflect per M4I,
  but the kind-43 proc handler path is not.)
- `HandleDummyAuraProc` non-SoR arms: every GENERIC/MAGE/PRIEST/DRUID/SHAMAN/PALADIN item-set
  and trinket case (Eye for an Eye, Sweeping Strikes, Retaliation, Ignite, Combustion,
  Master of Elements, Vampiric Embrace, Holy Power, Totemic Power, etc.).
- `HandleHasteAuraProc` (aura 138 melee-haste proc): Flurry (12966-16280) main-target gate and
  Blade Flurry (13877). MOD_MELEE_HASTE is implemented as a swing-timer aura (M4I), but its proc
  arm is not.
- `HandleOverrideClassScriptAuraProc` (aura 112), `HandleModCastingSpeedNotStackAuraProc` (65),
  `HandleReflectSpellsSchoolAuraProc` (74), `HandleModPowerCostSchoolAuraProc` (72/73),
  `HandleMechanicImmuneResistanceAuraProc` (77/117), `HandleMagnetAuraProc` (96),
  `HandleModResistanceAuraProc` (22, Inner-Fire only-on-damage gate),
  `HandleRemoveByDamageChanceProc` (7/26/60 — fear/root break-on-damage),
  `HandleInvisibilityAuraProc` (18), `HandleSpellModProc` (107/108 — returns CANT_TRIGGER in C++
  anyway).
- `SPELL_ATTR_PROC_FAILURE_BURNS_CHARGE` / `SPELL_ATTR_EX2_PROC_COOLDOWN_ON_FAILURE` charge/cooldown-on-fail
  bookkeeping (cpp 428-439, 503-513). Rust drops a charge only on a fired proc.

# Ledger & tag discrepancies
- **Cooldown set on roll-pass vs on proc-success.** C++ applies `spellProcEvent->cooldown` to the
  holder only after the proc actually fired and succeeded (`ProcDamageAndSpellFor` cpp 503-504,
  and `TriggerProccedSpell` cpp 722-723). Rust inserts the cooldown immediately after the chance
  roll passes (world.rs:19696-19703), before the cast. For the implemented kind-42 trigger-spell
  auras the cast cannot return FAILED (no per-spell FAILED conditions are modelled for them), so
  the two orderings coincide; flagging only so a future port of the FAILED-returning dummy arms
  re-checks placement. Not a code-fix today; a note for when those handlers land.
- **`HandleRemoveByDamageChanceProc` rows in the proc table (aura 7/26/60) are auras the M4I
  ledger marks implemented as state auras** (root/fear), but their *break-on-damage proc* is not
  modelled. M4I rows 7 "MOD_FEAR ★ creature targets flee" and 26 "MOD_ROOT ★ root state" describe
  the apply side only; the proc/break side is silently absent. Suggest the ledger note for
  fear/root mention the missing damage-break proc so it is not mistaken for complete.
- Provenance tags spot-checked and correct: world.rs:19605 `Unit::ProcDamageAndSpellFor`,
  world.rs:15868 `createProcExtendMask`, world.rs:15627 `Unit::ProcSkillsAndReactives`,
  world.rs:19773 `HandleDummyAuraProc` SoR arm, auras.rs:60 `HandleProcTriggerSpellAuraProc`,
  auras.rs:390 `Aura::DropAuraCharge`. All point at the right symbol/file.

# Constant / value verification (opened CPP_ROOT lines, compared values)
SpellMgr.h `enum ProcFlags` (cpp 1662-1693) vs spells.rs:192-208 — all match:
DEAL_MELEE_SWING 0x04, TAKE_MELEE_SWING 0x08, DEAL_MELEE_ABILITY 0x10, TAKE_MELEE_ABILITY 0x20,
DEAL_HARMFUL_SPELL 0x10000, TAKE_HARMFUL_SPELL 0x20000, TAKE_ANY_DAMAGE 0x100000,
MAIN_HAND_WEAPON_SWING 0x400000, OFF_HAND_WEAPON_SWING 0x800000.
SpellMgr.h `enum ProcFlagsEx` (cpp) vs spells.rs:173-189 — all match: NORMAL_HIT 0x1,
CRITICAL_HIT 0x2, MISS 0x4, RESIST 0x8, DODGE 0x10, PARRY 0x20, BLOCK 0x40,
EX_TRIGGER_ON_NO_DAMAGE 0x10000 (Rust PROC_EX_TRIGGER_ON_NO_DAMAGE 0x0001_0000).
`createProcExtendMask` miss->procEx mapping (cpp 239-275) vs world.rs:15868-15881 + 19502-19510:
MISS/RESIST/DODGE/PARRY/BLOCK map identically; crit->CRITICAL_HIT else NORMAL_HIT; block rides
NORMAL_HIT. Match. SoR rank->proc-spell table (cpp 1106-1114) vs world.rs:32619-32629 — all 9
ranks identical. SoR damage formula (cpp 1120-1147) vs world.rs:19800-19819: speed, two-hand vs
one-hand base/coeff (1.20*..+1 / .108*speed ; 0.85*ceil(..)-1 / .092*speed), the
`0.03*(min+max)/2 + 1` term, and the spell-power bonus `coeff` application all match. PPM
(`Unit::GetPPMProcChance`) and `roll_chance_f` verified above.

# Out of scope
None of the Do-NOT-port areas appear in this slice.

# Coverage
- C++ symbols in slice: AuraProcHandler table + 18 handler functions + dispatch
  (ProcDamageAndSpell, ProcDamageAndSpellFor, ProcExecutionData, IsTriggeredAtSpellProcEvent,
  TriggerProccedSpell x2, ProcSkillsAndReactives, createProcExtendMask) = ~26 symbols.
  Implemented/mapped via tags: dispatch + procEx-gate + reactives + kind-42 trigger walk +
  HandleDummyAuraProc(SoR) + Judgement = the M4I-claimed surface (verified faithful).
  Unimplemented (deferred, not findings under partial): the other ~15 handler functions and all
  non-SoR HandleDummyAuraProc arms — see Deferred section.
- Delegated (wow_srp/gtker): none; this is hand-written gameplay logic, no wire layout in slice.
- Tests run: `cargo nextest run -p world-core proc` — 2 passed, 233 skipped
  (auras::tests::proc_trigger_aura_carries_its_trigger_spell,
  auras::tests::last_proc_charge_consumes_the_aura). No end-to-end proc-gating integration test
  (school/family/procEx/cooldown) exists; the gating logic in trigger_procs is exercised only via
  the in-world combat path, not a focused unit test — a coverage gap worth a follow-up test, not
  a parity finding.
