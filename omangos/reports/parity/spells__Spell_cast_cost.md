---
area: spells
slice: Spell.cpp cost+cooldown+reagent — TakePower, CheckPower, CalculatePowerCost, TakeReagents, TakeCastItem, TakeAmmo, HandleThreatSpells, SendSpellCooldown / Player::AddCooldown / Player::AddGCD (cooldown + category application). Excludes Spell_lifecycle (already swept) and CheckCast.
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (deep-check majors batch 1, 2026-10-20)
checked: 2026-06-15
---

# Summary
The cost/reagent/cast-item/cooldown core is faithful for the level-≤12 ability surface
M4.i targets: the percent-cost (additive-vs-exclusive aside), the additive `manaCost`
base, the SPELLMOD_COST application and ordering, the five-second mana rule, reagent
pre-check + consumption, the cast-item charge decrement (multi-charge → stack → destroy),
and the per-spell + category cooldown insertion with item overrides all match. Five
genuine gaps remain on the slice the lifecycle sweep did NOT cover: (F1) cooldown
application ignores SPELLMOD_COOLDOWN; (F2) the GCD ignores SPELLMOD_GLOBAL_COOLDOWN and
the 1500ms-haste scaling; (F3) `HandleThreatSpells`' flat/ap_bonus cast-threat is collapsed
into the per-damage path and `ap_bonus` is never loaded; (F4) the additive flat `manaCost +
ManaCostPercentage` case is treated as mutually-exclusive; (F5) `SPELL_ATTR_EX_USE_ALL_MANA`
(Lay on Hands) and the POWER_HEALTH cost/drain branch are unmodeled. The
percent-off-max-mana, TakeAmmo, manaCostPerlevel, and the TakePower/TakeReagents order swap
are already filed in `spells__Spell_lifecycle.md` and are NOT re-reported here.

# Findings

## F1: Cooldown application ignores SPELLMOD_COOLDOWN [severity: minor]
- C++: src/game/Entities/Player.cpp:20414-20418 (`Player::AddCooldown`) — after picking
  recTime/categoryRecTime, `ApplySpellMod(spellEntry.Id, SPELLMOD_COOLDOWN, recTime)` (or
  categoryRecTime when recTime==0) trims the recovery time by cooldown-reducing talents /
  buff auras (SPELLMOD op 11).
- Rust: crates/world-core/src/world.rs:27922-27955 (`start_cast_cooldowns`) — inserts
  `recovery_ms`/`category_recovery_ms` verbatim. `SPELLMOD_COOLDOWN` (op 11) is not even
  defined in crates/world-core/src/spells.rs (only ops 0,1,2,8,9,10,14,16,22 exist).
- Difference: a talent/aura that reduces a spell's cooldown via `spell_affect` with
  SPELLMOD_COOLDOWN has no effect — the full base RecoveryTime is enforced. Concrete input:
  any spell whose cooldown is modded by a learned talent (the data carries SPELLMOD_COOLDOWN
  rows); the button stays greyed for the full base duration. Within the ≤12 set this is
  effectively unreachable, but M4.q (talents/spellmods) is shipped and ledgered as such, so
  the op being absent is an untracked gap on the cooldown surface.
- Suggested fix: define SPELLMOD_COOLDOWN=11, and in `start_cast_cooldowns` thread
  `recovery_ms`/`category_recovery_ms` through `modded_value(caster, spell, SPELLMOD_COOLDOWN, …)`
  with the recTime-else-categoryRecTime selection the reference uses.
- Resolution: defined `SPELLMOD_COOLDOWN = 11` (spells.rs:437, value verified vs
  SpellDefines.h:407). Added the pure `cooldown_mod_target` selector + `CooldownModTarget`
  enum (world.rs:34003-34033) mirroring AddCooldown's recTime-else-(category && categoryRec)
  branch, and `start_cast_cooldowns` now trims the chosen recovery via
  `modded_value(caster, spell, SPELLMOD_COOLDOWN, …)` (world.rs:28334-28349). Test:
  `spellmod_cooldown_targets_recovery_when_set` /
  `spellmod_cooldown_falls_back_to_category_without_a_spell_cooldown` (world.rs).

## F2: GCD ignores SPELLMOD_GLOBAL_COOLDOWN and the 1500ms haste scaling [severity: minor]
- C++: src/game/Entities/Player.cpp:20305-20338 (`Player::AddGCD`) — applies
  `ApplySpellMod(SPELLMOD_GLOBAL_COOLDOWN)` (op 21), then for the standard category-133 /
  1500ms non-physical-ability GCD scales by `UNIT_MOD_CAST_SPEED` clamped to [1000,1500], then
  subtracts client latency and a diff fudge.
- Rust: crates/world-core/src/world.rs:13758-13760 inserts `plan.gcd_ms` =
  `spell.start_recovery_time` (spells.rs:885) raw. `start_recovery_category` is not loaded
  (spells.rs has no such field), SPELLMOD_GLOBAL_COOLDOWN (op 21) is undefined, and there is
  no UNIT_MOD_CAST_SPEED scaling on the GCD.
- Difference: casting-haste effects (rare in 1.12 — a few trinkets/buffs) do not shorten the
  GCD, and no talent reduces it. Latency/diff compensation is also absent, so the server GCD
  is ~latency-ms stricter than the reference (the reference shortens the server GCD to avoid
  rejecting a client that fires on its own slightly-early estimate). Observable as occasional
  "not ready yet" rejection of a correctly-timed follow-up cast under latency.
- Suggested fix: load `StartRecoveryCategory`, define SPELLMOD_GLOBAL_COOLDOWN=21, and port
  the category-133/1500 haste clamp; the latency subtraction needs the session RTT, which can
  follow when available.
- Resolution: added `SpellTemplate::start_recovery_category` loaded from
  `vanilla.spell_template.startrecoverycategory` (spells.rs:250-253, query + map updated;
  .sqlx regenerated). Defined `SPELLMOD_GLOBAL_COOLDOWN = 21` (spells.rs:443, value verified
  vs SpellDefines.h:417). `global_cooldown_ms` (world.rs:28268-28298) applies the spellmod
  then the haste clamp; the eligibility guard `is_standard_haste_gcd` and clamp `gcd_haste_clamp`
  are pure helpers (world.rs:34035-34063) ported 1:1 from AddGCD (category 133 + 1500ms +
  !MELEE/!RANGED + !USES_RANGED_SLOT + !IS_ABILITY → ×UNIT_MOD_CAST_SPEED clamped [1000,1500]).
  The cast-speed multiplier reads `MOD_CASTING_SPEED_NOT_STACK` (aura 65) amounts via
  `cast_speed_mult` (world.rs:28300-28307); that aura's apply handler is not yet modeled so the
  multiplier is 1.0 in practice, documented inline. RTT/map-diff subtraction omitted with an
  explicit comment (session RTT not plumbed into world-core). Tests:
  `gcd_haste_clamp_shortens_within_bounds_and_floors_at_1000` /
  `only_the_standard_1500_category_133_gcd_is_haste_scaled` (world.rs).

## F3: HandleThreatSpells flat/ap_bonus cast-threat collapsed into the damage path [severity: major]
- C++: src/game/Spells/Spell.cpp:4395-4460 (`Spell::HandleThreatSpells`), called once per cast
  at Spell.cpp:3368 — for any spell with a `spell_threat` row carrying `threat` or `ap_bonus`,
  computes `threat = entry.threat + ap_bonus * GetTotalAttackPowerValue(weaponType)`,
  determines positive/negative from the effect masks, divides positive threat across targets,
  and applies it INDEPENDENT of damage (negative → AddThreat per target; positive →
  threatAssist). This is the on-cast flat threat for abilities whose threat is not a function
  of damage dealt.
- Rust: crates/world-core/src/world.rs:21460-21484 (`apply_spell_threat`) folds the flat term
  into the per-damage path (called only from damage handlers at 14596/14644/19866), and
  crates/world-core/src/spells.rs:630 loads only `entry, threat, multiplier` from
  `vanilla.spell_threat` — `ap_bonus` is never read; `ThreatMod` (spells.rs:393-400) has no
  ap_bonus field.
- Difference: (a) a non-damaging spell with a flat `spell_threat.threat` generates no extra
  threat at all (apply_spell_threat is never reached without a damage instance); (b) the
  AP-scaled threat component is entirely missing for every spell; (c) for a multi-hit/AoE or
  periodic spell the flat term is applied per damage instance rather than once-split-across-
  targets, multiplying it. Concrete input: any tank ability whose `spell_threat.ap_bonus` is
  nonzero, or a flat-threat utility cast — its threat is under-applied (cases a/b) or
  over-applied (case c).
- Suggested fix: load `ap_bonus` into `ThreatMod`; restore a once-per-cast threat pass
  mirroring `HandleThreatSpells` (positive/negative effect-mask split, per-target division,
  AddThreat vs threatAssist), distinct from the per-damage multiplier path.
- Resolution: added `ThreatMod::ap_bonus`, loaded from `vanilla.spell_threat.ap_bonus`
  (spells.rs:398-400, query updated; .sqlx regenerated). `apply_spell_threat` now applies ONLY
  the damage-derived `multiplier` (world.rs, flat term removed). New once-per-cast pass
  `handle_threat_spells` (world.rs:21768-) computes `threat = flat + ap_bonus *
  total_melee_attack_power(caster)` via `ThreatMod::cast_threat` (reusing the shared AP helper),
  classifies harmful-vs-helpful with `spells::cast_threat_is_harmful` (damage / taunt aura 11 /
  attack-me effect 114 → harmful), divides harmful threat across struck targets + `AddThreat`,
  and assists helpful threat across each target's attackers (matching the C++ where only the
  negative branch is divided). Wired once per cast in `execute_cast` over `hit_targets`,
  independent of damage. Tests: `cast_threat_adds_flat_and_attack_power_components` /
  `damage_and_taunt_casts_are_harmful_buffs_are_not` (spells.rs).
- Note: the C++ `m_negativeEffectMask` uses the full `IsPositiveEffect` per-effect test, which
  is not modeled in world-core; `cast_threat_is_harmful` is a bounded port covering the effect
  kinds that actually appear on `spell_threat` rows. The helpful branch uses a generic
  attacker-split assist (no heal-specific ×0.5), distinct from the heal-on-landing
  `threat_assist`.
- Reopened: DEEP_W0b 2026-10-19 — Harmful spell_threat flat/AP threat is divided by the number of STRUCK targets, not by every target in the list. Upstream divides by m_UniqueTargetInfo.size(), which counts missed and resisted targets too, and only then skips the misses. A harmful AoE cast that misses some targets therefore gives each struck target more threat than upstream does. Projectile casts make it worse: they reach handle_threat_spells once per landing with a single target, so the divisor is always 1. Proof: `reports/parity/deep_proofs/w0/spells__Spell_cast_cost_F3.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-delta-combat @bfe4614a7, merged to main): HandleThreatSpells now runs once at cast time in execute_cast_inner, not per landing. It sees struck targets with their hit masks, and the harmful divisor counts every unique target including the avoiders. A mixed-sign spell aborts. Harmful vs helpful comes from the IsPositiveEffect mask (cast_threat_is_harmful and its test removed). ThreatMod gains inverse_effect_mask (runtime query) for CanCauseThreatOnMask. ap_bonus reads ranged AP for ranged-class and wand spells. Adjacent gap fixed: spell_threat rank fill (Faerie Fire and Feral ranks 2+) and the drop of custom ranks with no threat. Test: world-core world::threat_state::tests::{harmful_flat_spell_threat_is_divided_by_every_target_not_only_the_struck, cast_threat_aborts_on_mixed_signs_honours_the_inverse_mask_and_reads_ranged_ap}; spells::tests::threat_rows_fill_higher_ranks_from_the_first (RED before, GREEN after).

## F4: Flat manaCost + ManaCostPercentage treated as mutually exclusive [severity: minor]
- C++: src/game/Spells/Spell.cpp:6344-6368 (`Spell::CalculatePowerCost`) — base
  `powerCost = manaCost + manaCostPerlevel*…`, then `if (ManaCostPercentage) powerCost +=
  percent-of-pool`. The flat and percent components ADD.
- Rust: crates/world-core/src/spells.rs:858-867 (`plan`) — `if mana_cost_percent > 0 { percent
  of base } else { mana_cost }`: the percent branch DISCARDS the flat `mana_cost`.
- Difference: a spell carrying both a nonzero flat cost and a nonzero percent cost is
  undercharged by the flat amount. In 1.12 player data percent-cost spells almost universally
  carry `manaCost == 0` (the flat field is zero whenever ManaCostPercentage is set), so the
  reachable surface is essentially empty — but the formula shape diverges from the reference
  and would misprice any data row that sets both.
- Suggested fix: compute `cost = mana_cost + (mana_cost_percent>0 ? percent*base/100 : 0)` to
  match the additive reference, with `base` being create-mana for mana (see F5/lifecycle F4).
- Resolution: extracted the pure `power_cost(player, spell)` helper (spells.rs:944-973) used by
  `plan`. The flat `mana_cost` and the percent-of-pool component now ADD
  (`spell.mana_cost + percent`), matching CalculatePowerCost. Test:
  `flat_and_percent_mana_cost_add` (spells.rs).

## F5: USE_ALL_MANA drain and POWER_HEALTH cost branch unmodeled [severity: minor]
- C++: src/game/Spells/Spell.cpp:6331-6342 (`SPELL_ATTR_EX_USE_ALL_MANA` → return full
  GetHealth()/GetPower()) and 6352-6354 + 4293-4297 (`POWER_HEALTH` → cost charged against
  health via ModifyHealth, CheckPower compares against GetHealth()).
- Rust: crates/world-core/src/spells.rs:858-872 (`plan`) only knows power types 0/1/3
  (mana/rage/energy) and never special-cases POWER_HEALTH or USE_ALL_MANA;
  crates/world-core/src/world.rs:15950-15966 (`pay_cast_cost`) spends only `player.power`
  and never `player.health`.
- Difference: Lay on Hands (USE_ALL_MANA) and any health-cost spell (e.g. Life Tap pays in
  health) are mispriced — the cost is computed from the flat/percent fields against the wrong
  pool and deducted from mana instead of health. All such spells are level >12 (paladin/
  warlock), so unreachable in the current shipped surface, but the branch is absent.
- Suggested fix: add the POWER_HEALTH and USE_ALL_MANA arms to the cost calc and route a
  health-typed cost through ModifyHealth in `pay_cast_cost` when those spells become reachable.
- Resolution: defined `POWER_HEALTH = 0xFFFF_FFFE` (verified vs SharedDefines.h:146) and
  `SPELL_ATTR_EX_USE_ALL_MANA = 0x0000_0002` (verified vs SpellDefines.h:67) in spells.rs:407-413.
  `power_cost` early-returns the full health (POWER_HEALTH) or full power for USE_ALL_MANA, and
  prices percent costs against `base_health` for health-typed spells. `plan` checks the health
  pool (not power) for health costs and stamps `CastPlan::pays_health`. `pay_cast_cost` gained a
  `pays_health` arg (world.rs:16062-) routing the deduction through health + `health_update`
  (upstream TakePower's `ModifyHealth(-powerCost)`); both call sites pass
  `spell.power_type == POWER_HEALTH`. Tests: `use_all_mana_drains_the_whole_pool` /
  `health_cost_prices_against_health_pools` (spells.rs).

# Acknowledged divergences
- SPELL_ATTR_COOLDOWN_ON_EVENT value 0x02000000 (spells.rs:40) matches SpellDefines.h:55
  exactly; the cooldown-on-event arm parks a far-future block at cast and swaps in the real
  cooldown when the aura fades (world.rs:14877-14883 / start_cast_cooldowns on removal) —
  faithful to `SendSpellCooldown`'s `AddCooldown(permanent=true)` + the SMSG_COOLDOWN_EVENT
  handoff.
- Item cooldown overrides (recovery / category / category-recovery via item.Spells) are
  applied with the reference's "only override when present" semantics
  (world.rs:27933-27943 vs Player.cpp:20359-20375).
- Reagent pre-check (`SPELL_FAILED_REAGENTS`, world.rs:13545-13557) and consumption
  (world.rs:14781-14785) match `Spell::TakeReagents`; the `CanNoReagentCast` gate and the
  cast-item-is-also-reagent +1 edge (Spell.cpp:4354,4366-4385) are niche and behavior-
  equivalent for the shipped surface.
- Cast-item charge consumption (world.rs:27817-27875) matches `Spell::TakeCastItem`'s
  decrement-toward-zero / destroy-at-zero for multi-charge, stack, and single-item cases.
- SPELLMOD_COST application and ordering (world.rs:13564, after percent and before cast)
  matches CalculatePowerCost step 6.
- The five-second mana rule on spend (world.rs:15959-15961) matches TakePower:4310-4311
  (the SPELL_ATTR_EX2_DONT_BLOCK_MANA_REGEN exemption is the lifecycle report's note).

# Deferred (tracked)
- TakeAmmo (Spell.cpp:4314) — INFRA-blocked on ranged combat; already filed as
  spells__Spell_lifecycle.md F5. Not re-counted here.

# Ledger & tag discrepancies
- `vanilla.spell_threat` load (spells.rs:630) silently drops the `ap_bonus` column present in
  the upstream `SpellThreatEntry` (SpellMgr.h:1757-1762); the `ThreatMod` model has no
  ap_bonus field. Feeds F3 and a schema-vs-model doc note.
- M4.i ledger ("per-spell + category cooldowns with item overrides", UPSTREAM_SYNC.md:92-94)
  is accurate for the insertion mechanics but does not flag that SPELLMOD_COOLDOWN /
  SPELLMOD_GLOBAL_COOLDOWN are not applied to cooldowns/GCD even though M4.q ships
  talents/spellmods — F1/F2 are untracked gaps relative to that claim.
- The named cost symbols carry almost no provenance tags: only spells.rs:857 tags
  CalculatePowerCost. TakePower/CheckPower/TakeReagents/TakeCastItem/AddCooldown/AddGCD are
  mapped by inline `upstream:` comments at the call sites, not symbol tags — locating them
  required call-site search, not `rg "upstream:.*Symbol"`. Not a behavioral finding but worth
  a tagging pass.

# Shared-file edits (outside ALLOWED_FILES)
- crates/world-core/src/auras.rs: adding `SpellTemplate::start_recovery_category` (F2) requires
  the test-only `sample_spell` fixture (auras.rs:589) to set `start_recovery_category: 0`. While
  syncing that fixture, an unrelated in-progress (uncommitted) crit-chance feature in world.rs was
  found to reference five `auras::` constants that were missing from the working tree; they were
  (re)added so the crate compiles: `AURA_MOD_CRIT_PERCENT = 52`, `AURA_MOD_SPELL_CRIT_CHANCE = 57`,
  `AURA_MOD_SPELL_CRIT_CHANCE_SCHOOL = 71`, `AURA_MOD_CRIT_DAMAGE_BONUS = 163`,
  `AURA_MOD_ATTACKER_SPELL_CRIT_CHANCE = 179` (values verified vs SpellAuraDefines.h). These are
  the only auras.rs changes and are mechanical; they belong to the existing crit work, not this
  parity slice.

# Out of scope
- None encountered (no Eluna/PlayerBot/SOAP/AHBot paths in this slice).

# Coverage
- C++ symbols in slice: 8 named + Player::AddCooldown + Player::AddGCD = 10. Mapped:
  TakePower→pay_cast_cost; CheckPower→plan (NoPower); CalculatePowerCost→plan;
  TakeReagents→pre-check+take loop; TakeCastItem→consume_item; TakeAmmo→absent (deferred);
  HandleThreatSpells→apply_spell_threat (partial, F3); SendSpellCooldown/AddCooldown→
  start_cast_cooldowns; AddGCD→inline gcd_ready insert (partial, F2). All 10 located.
- Constants verified against upstream: SPELL_ATTR_COOLDOWN_ON_EVENT 0x02000000 (OK),
  SPELL_ATTR_EX_USE_ALL_MANA 0x00000002 (matched, branch absent — F5), SPELLMOD_COOLDOWN=11
  / SPELLMOD_GLOBAL_COOLDOWN=21 (absent in Rust — F1/F2).
- Delegated (wow_srp/gtker): none — cost/cooldown is hand-written world-core state.
- Tests run: `cargo nextest run -p world-core cooldown power reagent` → 1 test matched
  (spell_power_delta_folds_benefit_coeff_penalty), PASS; it is a spell-power test, not a
  cost/cooldown test. No unit test exercises percent-cost, cost-mod ordering, cooldown/category
  insertion, or item overrides — a minor test-coverage gap on a surface the ledger calls
  "ported".
