---
area: spells/auras (proc system)
slice: SpellMgr.cpp (LoadSpellProcEvents, IsSpellProcEventCanTriggeredBy) + UnitAuraProcHandler.cpp (ProcDamageAndSpell, ProcDamageAndSpellFor, IsTriggeredAtSpellProcEvent, HandleProcTriggerSpellAuraProc, HandleDummyAuraProc) + Unit.cpp (GetPPMProcChance)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F3 resolved 2026-08-05)
checked: 2026-06-14
---

# Summary
HEAD == baseline (verified). The implemented proc surface — proc-flag matching,
procEx outcome qualifiers, custom/flat chance, PPM-by-weapon-speed, hidden per-aura
cooldowns, charge consumption, and the seal/dummy + scripted-aura arms — is a faithful
translation of the M4.p-described slice, and the two load-bearing constant families
(`ProcFlags`, `ProcFlagsEx`) and the PPM and roll-boundary math match the upstream
values bit-for-bit. The audit is against the *implemented* surface (LEDGER_STATUS=partial),
and within that surface there is one genuine behavioral divergence that the M4.p note does
NOT cover and does NOT defer: the C++ `spell_proc_event` school / spell-family /
spell-family-mask filters (`IsSpellProcEventCanTriggeredBy` schoolMask+familyName branch and
`IsTriggeredAtSpellProcEvent`'s per-effect `spellFamilyMask` branch) are absent from the Rust
proc walk, so class-family-scoped procs over-fire. Two further omissions (the "aura cannot
proc from the spell that applied it" self-trigger guard, and `PROC_EX_CAST_END`) are noted;
the first is a real over-proc, the second is internally consistent with the port's qualifier
set. The new periodic-proc-flag branches in this baseline (DOT/HOT) are correctly DEFERRED.

# Findings

## F1: spell_proc_event school / spell-family / family-mask filters not applied [severity: major]
- C++: src/game/Spells/SpellMgr.cpp:893-914 (`IsSpellProcEventCanTriggeredBy`) gates a proc on
  `spellProcEvent->schoolMask` (must intersect the triggering spell's school mask, or
  SPELL_SCHOOL_MASK_NORMAL for melee) and on `spellProcEvent->spellFamilyName` (must equal the
  triggering spell's family). src/game/Spells/UnitAuraProcHandler.cpp:628-677
  (`IsTriggeredAtSpellProcEvent`) additionally requires, per effect, that the triggering spell's
  family flags fit `spellProcEvent->spellFamilyMask[i]` (else that effect's `canProc[i]=false`).
- Rust: crates/world-core/src/world.rs:18225-18296 (`trigger_procs`). The event's `school_mask`
  and `spell_family_name` are loaded (crates/world-core/src/spells.rs:611-612) but never read in
  the walk; `spellFamilyMask0/1/2` are not loaded at all (loader SELECT at spells.rs:599-601
  omits them, though the columns exist — migration 0001 lines 2714-2716). `trigger_procs`
  receives only `(mask, proc_ex)` — not the triggering spell's id/school/family — so it
  structurally cannot apply any of these three filters.
- Difference: any aura whose `spell_proc_event` row restricts it to a school or class family
  procs off *every* qualifying event regardless of the triggering spell. Concrete: an aura with
  a `spell_proc_event` row setting `SpellFamilyName=5` (priest) and a `spellFamilyMask` selecting
  only Shadow Word: Pain would, in the port, also proc off a Smite cast (or any other harmful
  spell on the same proc flag), because the family/mask gate is skipped. Frost-only "chill"-style
  procs likewise fire off non-Frost spells.
- Suggested fix: thread the triggering spell id into `trigger_procs`, then port the schoolMask
  intersection (SPELL_SCHOOL_MASK_NORMAL when no spell), the `spellFamilyName` equality, and the
  per-effect `spellFamilyMask` check; load `spellfamilymask0/1/2` into `SpellProcEvent`.
- Resolution: done in full, including the per-effect mask the 2026-06-14 note below deferred —
  re-verified 2026-08-02. LOADED: `SpellProcEvent::spell_family_mask: [u64; 3]`
  (`crates/world-core/src/spells.rs:1045-1046`), filled from
  `SELECT entry, schoolmask, spellfamilyname, spellfamilymask0, spellfamilymask1, spellfamilymask2,
  procflags, procex, ppmrate, customchance, cooldown` (`spells.rs:1687-1710`) — the three columns the
  loader used to omit. THREADED: `trigger_procs` now takes `trigger_spell: u32`
  (`crates/world-core/src/world.rs:37925`) and builds a
  `spells::ProcTriggerSpell { school_mask: 1u32 << t.school, family_name: t.family_name,
  family_flags: t.family_flags }` from it (`world.rs:37976-37985`). GATED: the single predicate
  `spells::proc_event_admits_trigger(&event, effect_index, trig)` (`world.rs:37996`, body at
  `spells.rs:1093-1112`) applies all three rules — a swing (no triggering spell) passes only
  `school_mask == 0 || school_mask & SPELL_SCHOOL_MASK_NORMAL != 0`; otherwise the school masks must
  intersect, `spell_family_name` must match when non-zero, and the per-effect mask must be zero or
  intersect `trigger.family_flags`. The effect index it reads is the slot carrying this aura's
  `AURA_PROC_TRIGGER_SPELL` (`world.rs:37988-37993`), i.e. the same slot the book took the trigger
  spell from. Pinned by `spells::tests` at `spells.rs:5441-5503`.

## F2: "aura cannot proc from the spell that applied it" self-trigger guard missing [severity: minor]
- C++: src/game/Spells/UnitAuraProcHandler.cpp:545-548 — if the triggering spell's id equals the
  proc aura's own spell id (and the event is not a periodic-taken flag), the proc is suppressed
  ("prevent drop charges/do triggers" — an aura must not consume its own charge on the cast that
  applied it).
- Rust: crates/world-core/src/world.rs:18225-18296 — no equivalent guard. `trigger_procs` does
  not know the triggering spell id, so it cannot compare it to `aura_spell`.
- Difference: a self-applied proc aura that shares its proc flag with the cast that placed it can
  burn a charge or re-trigger on application. Narrow in vanilla, but a real over-proc / premature
  charge loss for the affected auras.
- Suggested fix: with the triggering-spell-id plumbing from F1, skip the aura when
  `trigger_spell == aura_spell` and the flag is not a take-periodic flag.
- Resolution: done as suggested (2026-06-14), re-verified 2026-08-02.
  `if trigger_spell != 0 && trigger_spell == aura_spell { continue; }`
  (`crates/world-core/src/world.rs:37968-37970`) sits between the proc-flag test and the school /
  family gate, porting the `procSpell == this aura's spell` guard of `IsTriggeredAtSpellProcEvent`.
  DELIBERATE SIMPLIFICATION, stated in the code at `world.rs:37967`: the suggested "and the flag is
  not a take-periodic flag" half is dropped, because periodic proc flags are not modelled at all in
  this port, so the exception has nothing to except.

## F3: a proc-fired damage spell gets no percent-damage chain at all [severity: major]
Filed 2026-08-05 while triaging upstream `de8f72993` — which turned out **not** to be the finding.
The carry is inapplicable (see the Resolution note there); reading for it exposed this instead.

- C++: a proc that deals spell damage goes out as a real cast —
  `Unit::CastCustomSpell(pVictim, 25742, &damage, …)` for Seal of Righteousness — so it lands in the
  ordinary damage pipeline and picks up `MeleeDamageBonusDone`'s `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE`
  (79) loop, the versus-creature-type multiplier, the victim-side taken auras and the level penalty.
  Note this is true of upstream **both before and after** `de8f72993`: pre-fix it applied every
  all-schools (mask 127) aura-79 to SoR, post-fix it applies the holy ones. Either way, some.
- Rust: `seal_righteousness_proc` (`crates/world-core/src/world.rs:43436`) hand-computes the amount
  and calls `proc_school_damage` (`:43502`), which is **not** a cast. It sends `spell_go`, then goes
  straight to `apply_damage`. It applies **no percent chain whatsoever**: no aura 79, no 168
  (versus), no victim-side 87, no crit — its own comment concedes *"a proc-fired landing carries an
  explicit amount and rolls no crit of its own"* — and the flat amount omits
  `CalculateLevelPenalty`. `proc_school_damage` has exactly ONE caller, so the blast radius is
  precisely the seal.
- **The port contradicts itself, which is what makes this provable rather than a judgement call.**
  A melee-class spell with a `SPELL_EFFECT_SCHOOL_DAMAGE` effect cast *normally* — Judgement of
  Command — goes through `land_spell` (`:29159`), whose damage block has no `dmg_class` gate and
  calls `spell_damage_done_mult(caster, 1 << spell.school)` (`:29377`, `:29401`). So the SAME
  paladin gets his holy percent-done auras on Judgement and not on the Seal. One quantity, two
  paths, one of them a defect.
- Reachability, measured 2026-08-05 (independently re-run):
  ```sql
  SELECT count(*) FROM vanilla.spell_template WHERE dmgclass=2;                            -- 793
  SELECT count(*) FROM vanilla.spell_template WHERE dmgclass=2 AND school<>0;               --  55
  SELECT count(*) FROM vanilla.spell_template
   WHERE dmgclass=2 AND school<>0 AND (effect1=2 OR effect2=2 OR effect3=2);                --  16
  ```
  The 16 are **9 Seal of Righteousness ranks** (25713, 25735-25742 — `25742` being the exact id
  upstream's `CastCustomSpell` names), 5 Judgement of Command, Fatal Sting and Zulian Slice. On the
  aura side there are 183 aura-79 effects, 79 of them covering holy, and both **Sanctity Aura**
  (20218, misc 2, +10%) and **Vengeance** (20050-20055, two effects each at misc 1 and 2, up to
  +15%) exist in this data. **So a retribution paladin is losing roughly 26.5% on every Seal of
  Righteousness tick while correctly receiving it on Judgement of Command.**
- Suggested fix — verify before implementing, this is a hypothesis: fold
  `spell_damage_done_mult` × the versus-creature-type term × the victim-side taken multiplier in
  before `proc_school_damage` applies the damage, and add the missing `CalculateLevelPenalty`.
  Do **not** simply route the proc through `land_spell`: that would also add a crit roll and a
  second `spell_go`, which is a larger behaviour change than the defect.
- Two adjacent items, deliberately kept separate and NOT part of this finding: the absent crit roll
  (upstream's cast can crit; whether 1.12 seals could is unaudited here), and the Seal of the
  Crusader ×1.4 dummy arm.
- Owner slice: `crates/world-core/src/world.rs`.

- Resolution (2026-08-05): FIXED — the percent chain is folded in before
  `proc_school_damage`: `spell_damage_done_mult(holder, school_bit)` (aura 79 on the seal's OWN
  school), `damage_done_versus_mult` by the victim's creature-type mask, and the victim-side
  `spell_damage_taken_mult`. All three helpers already existed and are used by the spell path; the
  defect was that the seal called none of them.
  **Two things the finding suggested were checked against the oracle and deliberately NOT done.**
  The finding said the flat block "omits `CalculateLevelPenalty`" — `Unit::MeleeDamageBonusDone` has
  no level penalty at all (that lives in the spell-class path), so adding one would have been a
  divergence rather than a fix. And the proc is still not routed through `land_spell`: that would
  add a crit roll and a second `SMSG_SPELL_GO`, both larger changes than the defect.
  Confirmed from the oracle that the aura-79 loop genuinely applies here:
  `isWeaponDamageBasedSpell = !(spellInfo && (damagetype == DOT || IsSpellHaveEffect(spellInfo,
  SPELL_EFFECT_SCHOOL_DAMAGE)))`, and the proc spell carries a `SCHOOL_DAMAGE` effect, so it is
  false and the loop runs.
  **Not unit-pinned, stated rather than papered over.** `damage_done_versus_mult` has its own pin
  (`spell_math.rs:2673`) and the two aura multipliers are exercised through the spell path, so the
  components are covered; what is new is that `seal_righteousness_proc` now *calls* them. That call
  sits in a `MapState` method reachable only by driving a scripted proc off a melee swing, which the
  `TestMap` harness cannot construct — the same caveat `#F2`'s resolution recorded for registry-loop
  wiring. A regression here surfaces as "the seal is quiet again", i.e. today's behaviour, silently.
  It wants the live check: a paladin with Sanctity Aura, seal up, watch the tick.
  4,171 workspace tests pass unchanged.

# Acknowledged divergences
- procEx outcome-qualifier gate (world.rs:18253-18263) faithfully mirrors
  `IsSpellProcEventCanTriggeredBy` lines 917-933: `event_ex == 0` -> NORMAL_HIT|CRITICAL_HIT only;
  `event_ex != 0` -> `PROC_EX_TRIGGER_ON_NO_DAMAGE` always, else `event_ex & proc_ex`. (Note the
  `PROC_EX_CAST_END` arm of the C++ `== PROC_EX_NONE` branch is dropped — see Ledger notes; it is
  consistent with the port not modelling cast-end procs at all.)
- PPM math (world.rs:18278-18281) == `Unit::GetPPMProcChance` (Unit.cpp:8006-8012):
  `WeaponSpeed_ms * PPM / 600`. Matches.
- Roll boundary (world.rs:18284 `roll >= chance -> fail`) == `roll_chance_f`
  (shared/Util/Util.h:81-84 `chance > rand_chance()`): success iff `chance > roll`, identical tie
  behaviour. Matches.
- `ProcFlags` (spells.rs:189-206) and `ProcFlagsEx` (spells.rs:170-185) constant *values* checked
  against SpellMgr.h:1655-1734 — every bit verified by value, all correct (e.g.
  PROC_FLAG_DEAL_MELEE_SWING=0x4, PROC_FLAG_TAKE_ANY_DAMAGE=0x00100000,
  PROC_EX_TRIGGER_ON_NO_DAMAGE=0x00010000).
- chance precedence custom > ppm > flat, and the `procchance` 101->always cap via `.min(100)`,
  matches IsTriggeredAtSpellProcEvent:594-604.
- Hidden per-aura proc cooldown keyed `(holder, aura_spell)` (world.rs:18264-18294) mirrors
  `SpellAuraHolder::SetProcCooldown`/`IsProcReady`.
- Seal of Righteousness through the DUMMY aura (kind 4) with melee-swing procflags
  (world.rs:18318-18325, seal_righteousness_proc 18368-18419) — the M4I_AUDIT-noted dummy-aura
  proc path; the formula tracks the SPELLFAMILY_PALADIN SoR arm of HandleDummyAuraProc.
- Idiom translations confirmed fine: SpellMgr singleton -> owned `SpellStore`; the C++
  AuraProcHandler function-pointer table -> matched `proc_trigger_auras` + dummy/scripted arms for
  the implemented kinds; recursion guard `m_spellProcsHappening` -> `self.in_proc` boolean
  (world.rs:18234-18236, 18303/18337).

# Deferred (tracked)
KNOWN (M4.p "Missing — owners") explicitly defers and these are confirmed absent / correctly
not implemented:
- Periodic-tick proc flags `PROC_FLAG_DEAL/TAKE_HARMFUL_PERIODIC` and the DOT/HOT branches.
  This baseline ADDS those branches at SpellMgr.cpp:856-891 (incl. `PROC_EX_INTERNAL_HOT`); the
  port does not model them — matches the deferral ("when a consumer appears (no <=12 dot procs)").
- Spell-crit-vs-victim proc rolls (`RollSpellCritOutcome`) and `SPELLMOD_RESIST_MISS_CHANCE`/
  pushback spellmods ride #51 M4.q.
- Reflect/deflect/evade hit results (PROC_EX_EVADE/IMMUNE/DEFLECT/REFLECT/ABSORB/MAGNET) — gated
  on their subsystems.

# Ledger & tag discrepancies
- The M4.p note enumerates the proc gates as "flag overrides, PROC_EX_* outcome qualifiers ...
  custom chance, PPM by weapon speed, hidden per-aura cooldowns" but is silent on the
  school/spellFamilyName/spellFamilyMask filters of `IsSpellProcEventCanTriggeredBy`. Those
  filters are neither implemented nor listed under "Missing — owners" => F1 is an UNTRACKED GAP,
  not a deferral. Recommend either implementing (F1) or adding it to the M4.p Missing list.
- world.rs:18223-18224 tags `trigger_procs` `upstream: Unit::ProcDamageAndSpellFor (the
  HandleProcTriggerSpellAuraProc / HandleDummyAuraProc walk)`. In this baseline those symbols
  live in src/game/Spells/UnitAuraProcHandler.cpp, not Unit.cpp; ProcDamageAndSpellFor is the
  outer walk while the per-aura gate is `IsTriggeredAtSpellProcEvent`. The tag is directionally
  right but cites the wrong file and omits the gate function. Minor; doc/tag fix only.
- world.rs:18244 tags the event refinement `upstream: SpellMgr::IsSpellProcEventCanTriggeredBy`,
  but the Rust block only implements that function's flag+procEx arms, not its school/family arms
  (F1) — the tag over-claims coverage.
- `PROC_EX_CAST_END` (0x00080000, SpellMgr.h:1733) is not defined in Rust and the
  `event_ex == 0` arm (world.rs:18256) omits it relative to C++:921. Internally consistent (no
  call site emits a cast-end qualifier), so no observable divergence in the implemented surface;
  recorded for completeness.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: LoadSpellProcEvents, IsSpellProcEventCanTriggeredBy,
  ProcDamageAndSpell, ProcDamageAndSpellFor, IsTriggeredAtSpellProcEvent,
  HandleProcTriggerSpellAuraProc, HandleDummyAuraProc, GetPPMProcChance (8). Mapped via tags/
  search: 8 (loader -> SpellStore::load; gate -> trigger_procs; walk -> trigger_procs; PPM ->
  inline; dummy/SoR -> seal_righteousness_proc). The detailed per-spell script arms inside
  HandleProcTriggerSpellAuraProc/HandleDummyAuraProc (Blade Flurry, Flurry, Lightning Shield,
  Holy Shock, etc.) are content-specific and outside this gate-focused slice; only the SoR dummy
  arm was verified against its formula.
- Delegated (wow_srp/gtker): none — this is hand-written gameplay logic, not wire/SRP.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib` -> 152 passed, 0 failed, 6
  ignored. Proc-specific coverage is thin: auras.rs::proc_trigger_aura_carries_its_trigger_spell
  and ::last_proc_charge_consumes_the_aura only; no test exercises the school/family gate (F1) or
  the PPM/chance path.

## Fix history (2026-06-14)
HISTORICAL, and now understated: re-verified 2026-08-02, the "DEFERRED" per-effect
`spellfamilymask` refinement has since LANDED, so both findings are fully closed. Each finding's own
`- Resolution:` bullet carries the current `file:line`.

FIXED in commit (this) 2026-06-14: F1 — trigger_spell threaded into trigger_procs; spell_proc_event school_mask + spell_family_name now gate the proc against the triggering spell (melee = physical/no-family). F2 — an aura no longer procs off the spell that applied it. DEFERRED: the per-effect spellfamilymask refinement (needs loading spellfamilymask0/1/2 + comparing spell family_flags).
