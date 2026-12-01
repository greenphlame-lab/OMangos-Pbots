---
area: game/Conditions (UnitCondition / WorldStateExpression / CombatCondition) + per-map VariableManager
slice: R5 evaluators (286 unit_condition / 9642 worldstate_expression / 411 combat_condition rows) + spawn_group worldstate gating
cpp_root: ../mangos-classic/src
baseline: 99e87904 (ADR-0009 slice-3, conditions now evaluate instead of failing closed)
checked: 2026-06-25
status: PARTIAL (F1/F2 resolved; F3 REOPENED 2026-08-03 — its premise is false, the `true` in `GetDistance(target, true, DIST_CALC_NONE)` is `is3D` not a size factor, and the fix applied for it introduced the new F4)
---

# Summary
The three condition evaluators in `crates/world-core/src/conditions.rs` are a careful, mostly
byte-faithful port. Every enum value I checked against the upstream headers matches exactly
(ConditionOperation 0-6, ConditionLogic 0-3, WorldStateExpressionValueType 1/2/3,
WorldStateExpressionOperatorType 0-5, the WSE function-id table). The RPN expression decoder
(`eval_single_value`/`eval_value`/`eval_rel_op`/`WorldStateExpressionEntry::meets`) reproduces the
upstream `EvalSingleValue`/`EvalValue`/`EvalRelOp`/`WorldStateExpressionMgr::Meets` logic including
the unusual "break once bytes remain after combining" loop; I hand-decoded DB rows 44 and 82 through
both and they agree. CombatCondition's gate chain, the `id==0 => pass` self/target short-circuits,
and the friend/enemy population-clause logic (NONE/AND/OR/XOR) all match `CombatConditionMgr::Meets`.
Spawn-group gating is wired correctly (worldstate_condition -> player-independent `conditions`,
worldstate_expression -> the RPN evaluator). The findings are in the live `MapUnitView` adapter, not
the pure evaluator: several `getConditionValue` variables that upstream computes a real value for are
served by the trait's default-0 / a 0-or-100 boolean, and the code comments mislabel these as faithful
upstream `break;`/"no data references" arms when the DB actually exercises them. The most material is
creature MANA_PERCENT (26 rows), which the model has the data to compute but reduces to a 0/100
boolean.

# Findings

## F1: creature MANA_PERCENT returns a 0/100 boolean, not the real percentage [severity: major]
- C++: game/Globals/UnitCondition.cpp:132 (`UnitCondition::MANA_PERCENT`) ->
  `source->GetPowerPercent(POWER_MANA)` = `GetPower(MANA)*100.0/GetMaxPower(MANA)` truncated to int32.
- Rust: crates/world-core/src/world.rs:80230 (`MapUnitView::mana_percent`) ->
  `Some(Entity::Creature(c)) => i32::from(c.mana > 0) * 100`. The creature carries both `mana` and
  `max_mana` (entities.rs:2704+, set on spawn, and `creature.mana` IS decremented on cast at
  world.rs:35458), so the true percentage is available but discarded.
- Difference: a creature caster with max_mana=1000 and current mana=100 (10%) evaluating a self
  unit_condition `MANA_PERCENT GREATER_THAN_OR_EQUAL 50` reads 100 in Rust (passes, casts the
  expensive spell) where C++ reads 10 (fails). Symmetrically a low-mana fallback gate
  `MANA_PERCENT LESS_THAN_OR_EQUAL 20` never fires in Rust until mana hits exactly 0. MANA_PERCENT
  (variable 13) appears in 26 of the 286 unit_condition rows; this gates the core caster-AI decision
  this slice exists to drive.
- Suggested fix: mirror the player arm —
  `Some(Entity::Creature(c)) if c.max_mana > 0 => i32::try_from(u64::from(c.mana)*100/u64::from(c.max_mana)).unwrap_or(100)`.
- Resolution: FIXED — the creature arm returned `i32::from(c.mana > 0) * 100`, a 0/100 boolean. `MapUnitView::mana_percent` in `crates/world-core/src/world.rs` now answers `Some(Entity::Creature(c)) if c.max_mana > 0 => i32::try_from(u64::from(c.mana) * 100 / u64::from(c.max_mana)).unwrap_or(100)`, the real percentage, matching `UnitCondition::MANA_PERCENT: return source->GetPowerPercent(POWER_MANA)` (UnitCondition.cpp:132) whose body is `(GetMaxPower(power) == 0) ? 0.0f : (GetPower(power) * 100.0f) / GetMaxPower(power)` (Unit.h:1357) — the `max == 0` case falls to the same `_ => 0` arm. The player arm is unchanged and symmetric. Report cited world.rs:80230, stale; located by symbol 2026-08-03. MANA_PERCENT (variable 13) is used by 26 of the 286 `unit_condition` rows. No named test pins it.

## F2: RAGE_PERCENT / COMBO_POINTS / IS_CASTING / IS_CHANNELING_SPELL / IS_INTERRUPTIBLE / IS_IMMUNE_TO_AREA_OF_EFFECT fall to default-0 though upstream computes them and the DB uses them [severity: minor]
- C++: UnitCondition.cpp:133 RAGE_PERCENT (`GetPowerPercent(POWER_RAGE)`), :135 COMBO_POINTS
  (`GetComboPoints()`), :180-183 IS_CASTING/IS_CASTING_SPELL/IS_CHANNELING/IS_CHANNELING_SPELL
  (`GetCurrentSpell(CURRENT_GENERIC_SPELL) != nullptr`), :204 IS_INTERRUPTIBLE
  (`source->IsInterruptible()`), :220 IS_IMMUNE_TO_AREA_OF_EFFECT (`source->IsAOEImmune()`). None of
  these are `break;` arms — they all return live state.
- Rust: `MapUnitView` (world.rs:80134-80378) does NOT override `rage_percent`, `combo_points`,
  `is_casting`, `is_channeling`, or `is_aoe_immune`, so they take the trait defaults (conditions.rs:
  615-642, all return 0/false); `is_interruptible` (world.rs:80373) hard-returns false with the
  comment "No data references this in vanilla."
- Difference / concrete inputs: that comment is factually wrong — the DB uses variable 53
  IS_INTERRUPTIBLE in 6 rows, 14 RAGE_PERCENT in 7, 33 IS_CASTING in 2, 36 IS_CHANNELING_SPELL in 1,
  16 COMBO_POINTS in 1, 62 IS_IMMUNE_TO_AREA_OF_EFFECT in 1. A kick/counterspell-style spell-list
  entry gated on the target's IS_INTERRUPTIBLE (==1) can never fire in Rust; a rage-gated creature
  ability reads 0% rage always. Impact is bounded (rage/combo creatures and creature mid-cast state
  are uncommon in vanilla), but each is a behavioral gap, not a faithful no-op.
- Suggested fix: override the wired ones (`is_casting`/`is_channeling`/`is_interruptible` from the
  engine's current-spell/channel tracking; `rage_percent` from creature power) and, for the genuinely
  unmodelled ones, change the trait/comment wording to "unmodelled approximation" rather than
  claiming upstream parity.
- Resolution: FIXED — all four remaining arms, and **the prior BLOCKED judgment on `is_interruptible`
  is REFUTED.** `Spell::IsInterruptible` (`Spell.cpp:7484`) is
  `InterruptFlags & SPELL_INTERRUPT_FLAG_COMBAT (0x08) && PreventionType == SILENCE (1) &&
  CanBeInterrupted()` — both operands are spell-template columns the port already stores, and
  `cast.pending`/`cast.channels` are exactly the states `CanBeInterrupted` admits. The two slots
  omitted cannot contribute by data: Auto Shot (75) and wand Shoot (5019) are `PreventionType` PACIFY.
  `is_aoe_immune`'s old comment was wrong in a second way: `m_aoeImmune` IS set, in exactly one place
  in the tree — `Totem::Create` (`Totem.cpp:77`) — so the condition is "is a totem", wired to
  `sim.is_totem`. Plus `rage_percent` (gated on `power_kind == Rage`) and `combo_points`.
  `energy_percent` deliberately left alone: zero `unit_condition` rows use variable 15.
  All four seen RED first.
- Reachability CORRECTED, and the figure I supplied was wrong by ~60x in the safe direction: the 1,808
  `creature_spell_list` rows with a non-zero `combatcondition` are the whole table, and 1,778 of those
  are the `-1` "none" sentinel — only **30** carry a real id. Tracing all 14 `unit_condition` rows
  using variables 14/16/53/62 through `combat_condition` into `creature_spell_list` and
  `creature_spell_targeting` gives **zero** live references. The arms are correct now; the shipped data
  does not exercise them.

## F3: RANGE omits the bounding-radius adjustment [severity: minor]
- C++: UnitCondition.cpp:190 (`UnitCondition::RANGE`) ->
  `sqrt(source->GetDistance(target, true, DIST_CALC_NONE))` — the `true` includes the combined object
  bounding radii (centre-to-centre minus the two reach radii, clamped at 0).
- Rust: world.rs:80156 (`distance_to_anchor`) -> `distance_3d(a, b) as i32`, pure centre-to-centre.
- Difference: Rust's RANGE is larger than C++ by the sum of the two units' bounding radii (often
  1-3 yards for large creatures). A `RANGE LESS_THAN 5` gate can disagree near the boundary. RANGE
  (variable 39) appears in 28 rows. The float->int truncation itself matches (both truncate toward
  zero); only the radius term differs.
- Suggested fix: subtract the combined bounding radii (clamped at 0) before truncating, matching
  `GetDistance(..., true, ...)`.
- Status 2026-08-03: **ESCALATED — the premise is FALSE and the fix that was applied is a regression.** `UnitCondition::RANGE` is `sqrt(source->GetDistance(target, true, DIST_CALC_NONE))` (UnitCondition.cpp:190). The `true` is the `bool is3D` parameter, NOT a size factor — the signature is `float GetDistance(const WorldObject* obj, bool is3D = true, DistanceCalculation distcalc = DIST_CALC_BOUNDING_RADIUS) const` (Object.h:1017) — and the explicitly-passed `DIST_CALC_NONE` hits the `default: return distsq;` arm of `WorldObject::GetDistance` (Object.cpp), which subtracts NO bounding radius and returns the SQUARED distance. That is precisely why the call site wraps it in `sqrt`; only the `DIST_CALC_BOUNDING_RADIUS` and `DIST_CALC_COMBAT_REACH*` arms apply a `sizefactor`. Upstream RANGE is therefore plain 3D centre-to-centre distance truncated to int32 — i.e. the port's ORIGINAL `distance_3d(a, b) as i32` was faithful. Commit `aef62dad` replaced it with `let gap = centre - self.task.unit_bounding_radius(self.candidate) - self.task.unit_bounding_radius(self.anchor); gap.max(0.0) as i32` in `MapUnitView::distance_to_anchor` (`crates/world-core/src/world.rs`), so the port now reports a SMALLER range than upstream by the two combined model radii on all 28 `unit_condition` RANGE rows — a `RANGE GREATER_THAN` gate now opens too late and a `LESS_THAN` gate too early, for large creatures by 1-3 yards. No test pins either behaviour, in either direction. The new divergence is filed below as F4; this finding stays OPEN and must NOT be closed by re-asserting the original premise.

## F4: `MapUnitView::distance_to_anchor` subtracts bounding radii that upstream's RANGE never subtracts [severity: minor]
Filed 2026-08-03 while auditing F3. This is the code F3's "fix" introduced, so it is recorded separately from F3's own (false) premise.
- C++: `UnitCondition.cpp:190` — `case UnitCondition::RANGE: return sqrt(source->GetDistance(target, true, DIST_CALC_NONE));`. `WorldObject::GetDistance(const WorldObject*, bool is3D, DistanceCalculation distcalc)` (`Entities/Object.h:1017`, body in `Entities/Object.cpp`) accumulates `dx²+dy²`, adds `dz²` when `is3D`, then switches on `distcalc`: `DIST_CALC_BOUNDING_RADIUS` subtracts `GetObjectBoundingRadius() + obj->GetObjectBoundingRadius()`, `DIST_CALC_COMBAT_REACH*` subtracts `GetCombinedCombatReach(...)`, and `default:` — which is `DIST_CALC_NONE` — `return distsq;` unmodified. So RANGE is `sqrt(centre-to-centre squared)` = plain 3D distance, no radius term, truncated to `int32` by the `getConditionValue` return type.
- Rust: `MapUnitView::distance_to_anchor` in `crates/world-core/src/world.rs` computes `let centre = distance_3d(&a.position(), &b.position()); let gap = centre - self.task.unit_bounding_radius(self.candidate) - self.task.unit_bounding_radius(self.anchor); gap.max(0.0) as i32`.
- Difference: every RANGE evaluation reads lower than upstream by the sum of the two units' bounding radii. Against a large creature (bounding radius 3-4 yards each) a condition `RANGE GREATER_THAN 8` stays false out to ~15 yards where upstream flips at 8; `RANGE LESS_THAN 5` fires from ~12 yards. The float→int truncation itself is fine in both.
- Reachability: variable 39 RANGE appears in 28 of the 286 `unit_condition` rows.
- Suggested fix: restore `distance_3d(&a.position(), &b.position()) as i32` and keep the `sqrt(… DIST_CALC_NONE)` derivation in the doc comment so the `true`/`is3D` trap is not re-tripped. Note that the SIBLING condition `IN_MELEE_RANGE` maps to `CanReachWithMeleeAttack`, which DOES use combat reach — that is where the size factor legitimately lives.
- Owner slice: `crates/world-core/src/world.rs`.
- Resolution: fixed. `distance_to_anchor` no longer subtracts bounding radii. Direction confirmed by
  reading the history first, as this finding was itself filed as a correction to an earlier fix that
  was a regression: `UnitCondition.cpp:190` passes `DIST_CALC_NONE`, which is the `default:` arm of
  `WorldObject::GetDistance` (`Object.cpp:1304`, `return distsq;`) — untouched. The `true` in that
  call is `is3D`, not a size factor.
- RED: `left: 3, right: 10`. `MapState::unit_bounding_radius` is still used at five other sites, so
  nothing went dead.

# Acknowledged divergences
- MERSENNE_RANDOM (WSE function 33): Rust folds the upstream deterministic `mt19937(seed=arg2) %
  arg1 + 1` onto a fresh `random(1, arg1)` (conditions.rs:1035). This drops the per-seed determinism,
  but the vanilla worldstate_expression data uses function 33 ZERO times (verified), so there is no
  observable impact. The arg1<=1 guard also makes Rust safer than C++'s `mt() % 0` UB for arg1==0.
- RANDOM (WSE function 1, 139 rows): both impls draw a fresh non-deterministic value; faithful in
  distribution. Sampled rows (e.g. expr 61 = `RANDOM(50,75) != 0`) are constant-true either way.
- DAY (function 3): Rust replicates upstream's `tm_mday + 1` off-by-one (world.rs:80424-80426) for
  value parity. MONTH: jiff's 1-based month reconciles with C++'s `tm_mon + 1`; both yield 1-12.
  CLOCK_HOUR/TIME_OF_DAY/REGION(0x1)/HOLIDAY_ACTIVE/WEEK_NUMBER/TIMER_CURRENT_TIME match the C++
  formulas.
  Resolution: kept, no code change. The `+ 1` is not shown to be a bug: the function table is a
  transcription of the client's expression functions (CLOCK_HOUR carries the same `tm_hour + 1`),
  and nothing in the oracle or vMaNGOS (which has no worldstate expressions) says which base the
  client data assumes. It is also unobservable on 1.12 data: the only two expressions that call DAY
  are 2990 (`DAY() != 0`) and 2991 (`DAY() - ws1973 != 0 AND ...`), and nothing ever writes
  worldstate 1973, so both are true for every day under either base.
- The 9 NYI-in-vanilla unit_condition variables present in the DB (24-30 DAMAGE_*, 41 PURSUIT_TIME,
  64 DAMAGE_MAGIC) are `break;` (return 0) arms in C++ and `UnitCondition::UnsupportedOrNyi` (return
  0) in Rust; both then apply the same CheckOp to 0, so they are consistent.
- IS_MOVING (variable 32, 1 row) returns false (movement state not retained) — a documented
  approximation; low impact.
- CombatCondition enemy population uses the threat list unconditionally (world.rs:54266); C++ uses
  the hostile-ref manager instead when `!self->CanHaveThreatList()`. Only relevant for totem/pet-like
  casters with an active enemy clause (3 such rows total); edge case.

# Deferred (tracked)
None specific to this slice beyond the ADR-0009 framing. The slice's stated goal (tables now evaluate
instead of failing closed) is met; the evaluators and decoders are faithful.

# Ledger & tag discrepancies
- conditions.rs:374 (`is_interruptible` comment) and the `UnitView` default-method doc block
  (conditions.rs:608-642) claim the defaulted variables "mirror the upstream `break;` arms" / "No data
  references this in vanilla." For RAGE_PERCENT, COMBO_POINTS, IS_CASTING, IS_CHANNELING_SPELL,
  IS_INTERRUPTIBLE, IS_IMMUNE_TO_AREA_OF_EFFECT, and creature MANA_PERCENT this is inaccurate: upstream
  computes a live value and the DB exercises each (counts in F1/F2). Doc-only fix.
- conditions.rs:924 `wse_function::MAX = 38`. Upstream `WSE_FUNCTION_MAX = 39` (39 entries indexed
  0..38 in WorldStateExpression.h / the lambda table). The off-by-one only changes behavior for raw
  function id == 38 (TIME_EVENT_PASSED), which is inert (returns 0) in C++ and returns 0 via the Rust
  guard — identical outcome, and id 38 is unused in the data. Cosmetic, but the constant value is
  wrong; correct to 39 so the comment "one past the highest function id" holds.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/extractor symbols in this slice).

# Coverage
- unit_condition: all 52 distinct variable opcodes present in the 286 DB rows traced; every
  implemented opcode maps 1:1 to the C++ switch; the 9 NYI ones are consistently 0. Operations 0-6
  all appear and match CheckOp. AND/OR flag logic matches `UnitConditionMgr::Meets`.
- worldstate_expression: value-type, operator, function-id, ConditionOperation, ConditionLogic enums
  all verified against headers. Decoder verified by hand on rows 44 (`ws63 < ws62`) and 82
  (`(ws63>ws62) AND (ws41<2)`). Function usage enumerated from the 9642 rows: RANDOM 139, REGION 14,
  WORLD_STATE_EXPRESSION 18, TIMER_CURRENT_TIME 16, WEEK_NUMBER 4, TIME_OF_DAY 3, HOLIDAY_ACTIVE 3,
  DAY 2, CLOCK_HOUR 1; MERSENNE_RANDOM and id 38 unused.
- combat_condition: 411 rows; logic values {0,1,2} and op values {0,1,3,4,5,6} all present and
  mapped; gate chain + population clauses verified against `CombatConditionMgr::Meets`. self=0 in 246
  rows / target=0 in 386 rows correctly pass via the `id==0 => true` guard.
- Delegated (wow_srp/gtker): none — these tables are hand-decoded; no golden wire test applies (not a
  packet layout). No TEST_CMD provided.
- Tests run: none executed (read-only audit); existing in-file unit tests cover the player-side
  `conditions` path, not the new R5 evaluators' live adapters.
