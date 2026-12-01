---
area: content scripts — mob_aquementas / event_wildhammer_message + spell_gammerita_turtle_camera / scourge_invasion camp-internals
slice: 3 new content scripts (commits 6c82e5ea / d523262d / c4297a9b)
cpp_root: ../mangos-classic
baseline: cmangos-classic (ScriptDevAI)
checked: 2026-06-25
status: PARTIAL (F4 RE-OPENED 2026-08-03 — the restored Hendel clamp is dead code: HENDEL_SURRENDER_PCT is on a 0-100 scale while health_pct() returns 0.0-1.0, so the guard collapses and he surrenders at full health. Every other finding resolved.)
  the drafted M4I_AUDIT entry is withdrawn; F3/F4/F5 opened and resolved with it. 2026-08-01 later:
  F8 FIXED — Calvin/Bartleby/Slim converted to the real clamp, the two Barrens NPCs found already
  ported and faithful; F9 opened, OPEN, needs a world.rs verb)
---

# Summary
All three scripts are faithful ports. Every constant, spell id, faction, timer,
broadcast-text id, and item id in the slice was opened in the upstream source and/or
the vanilla DB and matches. The two documented architecture adaptations (Wildhammer's
continent-storage lookup → nearest-creature; the Mouth's zone-event lifecycle split
between the script and the orchestrator) preserve the observable behavior, and the
Mouth's stop sequence — which the script comment defers to the orchestrator — is in
fact implemented there with the correct closing-yell texts. Every claimed data-block
was confirmed honest against the live DB (the three spawner NPCs have zero spawns; the
three trap GOs and the −27 yell string genuinely do not exist). One genuine but trivial
behavioral divergence in the scourge minion wave (the "≤1 rare per camp" guard is
dropped), plus a cluster of deliberate, documented shard adaptations worth a human nod.

# Findings

## F1: scourge minion wave drops the "≤1 rare per camp" guard [severity: minor]
- C++: world/scourge_invasion.cpp:239-259 (`UncommonMinionspawner`) — before rolling the
  1-in-217 rare chance it scans 100 yd for an existing rare (`NPC_LUMBERING_HORROR`,
  `NPC_BONE_WITCH`, `NPC_SPIRIT_OF_THE_DAMNED`, dead or alive) and returns `false` if one
  is found, so a camp can hold at most one rare at a time.
- Rust: crates/content/src/world_scripts/scourge_invasion.rs:316-330 (`CampType::next_minion`)
  — applies the `random_range(1..=217) == 1` roll unconditionally, with no "rare already
  present" check.
- Difference: a camp that rolls two rares in quick succession will display two
  simultaneous rare scourge minions; upstream guarantees only one. Practical impact is
  small (1/217 odds, capped at `MAX_CAMP_MINIONS = 5`), purely the rare-spawn variety.
  No effect on runes/ritual/clear.
- Suggested fix: in `next_minion`, when the rare branch is taken, first check
  `ctx.creatures_near` for the three rare entries within ~100 yd and fall through to the
  common pair if any is already present. Do NOT apply.
- Resolution: FIXED — `CampType::next_minion` now takes the guard as
  `rare_present: bool` and skips the roll outright when it is set
  (crates/content/src/world_scripts/scourge_invasion.rs:316-330), and the caller does the
  upstream scan: `RARE_MINIONS` × `RARE_SCAN_RANGE = 100.0`, counting a rare that is
  **dead or alive** — `!ctx.creatures_near(entry, 100.0).is_empty() ||
  ctx.nearest_dead_creature(entry, 100.0).is_some()`
  (scourge_invasion.rs:527-531). The two-verb form is required because
  `ScriptCtx::creatures_near` filters `health > 0` (world.rs:5762) while upstream's
  `GetCreatureListWithEntryInGrid` does not — `UncommonMinionspawner`'s own comment
  ("Already a rare found (dead or alive)") is the load-bearing detail.
- Constants re-verified BY NUMBER against the oracle header and the live DB: 14697
  Lumbering Horror / 16380 Bone Witch / 16379 Spirit of the Damned, scan radius `100.0f`,
  roll `urand(1, 217) == 1`.
- Fail-first (RED, before the fix, unguarded `next_minion()`), 20 000 draws per camp:

  ```
  test world_scripts::scourge_invasion::tests::a_camp_that_already_holds_a_rare_never_rolls_a_second_one ... FAILED
  thread '...' panicked at crates/content/src/world_scripts/scourge_invasion.rs:461:17:
  UncommonMinionspawner returns false once a rare is in the camp
  Summary [0.003s] 1 test run: 0 passed, 1 failed, 518 skipped
  ```

- GREEN: `a_camp_that_already_holds_a_rare_never_rolls_a_second_one` +
  `an_empty_camp_still_rolls_its_rares` (the guard must not have killed the upgrade
  outright) both pass — see F2's transcript for the combined run.

## F2: deliberate shard adaptations forced by the data-block [severity: minor]
- C++: world/scourge_invasion.cpp:849-929 + the `NecroticShard::DamageTaken` faction-gate;
  `MinionspawnerAI` ctor (the finder→trap→spawner-NPC chain); the
  `EVENT_SHARD_MINION_SPAWNER_BUTTRESS` hour timer that introduces the Cultist Engineer.
- Rust: crates/content/src/world_scripts/scourge_invasion.rs:353-435 (`NecroticShardAi`).
  Three documented deviations: (a) the wave loop is run directly on the shard with an
  invented `MAX_CAMP_MINIONS = 5` cap (upstream throttles via finder count, which has no
  analogue here); (b) the `DamageTaken` same-faction immunity is intentionally omitted so
  the player-immune crystal cannot deadlock the clear — the shard is directly killable;
  (c) the Cultist Engineer is placed immediately on the crack instead of on the damaged
  shard's hour-long buttress timer.
- Difference: observable but reasoned. Players can break the necrotic shard directly
  rather than only via the eight-rune ritual; at most 5 (not finder-bounded) minions
  stand at once. The script comment (lines 358-377) explains each as a consequence of the
  never-spawned finder/trap chain. Flagged only because (a)/(b) change player-facing
  behavior; the adaptation is faithful in spirit given the data-block.
- Suggested fix: none — judgment call; the deadlock rationale is sound. Do NOT apply.
- Resolution: FIXED (all 3 ported back — (a) and (c) on 2026-08-01 earlier in the day, (b) once
  the engine damage-veto hook landed the same day; see F3). The report's own
  "FLAGGED-NEEDS-JUDGMENT" prose was never a decision on the record, and reading the oracle again
  showed **the rationale for all three was factually wrong**:

  **(a) `MAX_CAMP_MINIONS = 5` — PORTED BACK.** The claim "upstream throttles via finder
  count, which has no analogue here" is false: the finder NPC **16356 has 1129 live DB
  spawns**, 18–28 of them within 60 yd of each of the 42 `gameobject` 181136 summon circles
  (avg 26.67, measured on `vanilla`). The invented cap is replaced by the upstream
  expression — `wave_is_throttled(finders, minions) = finders < minions`
  (scourge_invasion.rs:333-341) == `NecroticShard::SpellHit`'s
  `if (m_finders < HasMinion(m_creature, 60.0f)) return;` — with `finders` counted once on
  spawn inside `FINDER_SCAN_RANGE = 60.0` (`GetFindersAmount`) and the minions counted in
  `MINION_CAMP_RANGE = 5.0`. That 5.0 is `ATTACK_DISTANCE`, not the 60 the call site
  passes: see "Suspected upstream bug" below.

  **(c) Cultist Engineer placed immediately — PORTED BACK.** The claim "the damaged shard's
  hour-long buttress timer" misreads the oracle: `AddCustomAction(
  EVENT_SHARD_MINION_SPAWNER_BUTTRESS, **5000u**, …)` fires the FIRST pulse five seconds
  after the Damaged Necrotic Shard lands, and only the `ResetTimer(…, IN_MILLISECONDS *
  HOUR)` tail is hourly. So the cultists were never an hour away, and the whole reason for
  short-circuiting them evaporates. Ported as `NecroticShardAi::buttress`
  (scourge_invasion.rs:461-484), armed only on `NPC_DAMAGED_NECROTIC_SHARD`
  (`BUTTRESS_FIRST_MS = 5_000` → `BUTTRESS_REPEAT_MS = 3_600_000`), doing the upstream three
  in the upstream order: `SetHealthPercent(100)`, `DespawnShadowsOfDoom` (200 yd, only the
  ones not in combat), `SummonCultists` — four Cultist Engineers ringed on the summon circle
  at `i·π/2` from its facing, offsets 6.95 x / 6.75 y, each turned back inward (`angle - π`),
  each on the 1-hour `TEMPSPAWN_TIMED_OR_DEAD_DESPAWN`. Gated on the circle being within
  `CONTACT_DISTANCE` exactly as upstream (`GetClosestGameObjectWithEntry(shard,
  GO_SUMMON_CIRCLE, CONTACT_DISTANCE)`) — no circle, no cultists. `DespawnCultists` (the
  `INSPECT_DISTANCE = 28.0` sweep on the damaged shard's death) came along with it
  (scourge_invasion.rs:566-568). The immediate `summon_at(NPC_CULTIST_ENGINEER, …)` in
  `just_died` is deleted. Residual, documented in code: upstream lifts the ring `z + 5.0f`
  and snaps it back with `UpdateGroundPositionZ`; `ScriptCtx` has no ground-snap verb, so
  the ring keeps the circle's own z (same flat pad). The `GO_SUMMONER_SHIELD` despawn inside
  `SummonCultists` is moot — that GO is only ever created by the unported
  `SPELL_CREATE_SUMMONER_SHIELD` arm of `npc_cultist_engineer::ReceiveAIEvent`.

  **(b) `DamageTaken` same-faction immunity — PORTED (2026-08-01).** The engine veto landed (see
  **F3**), so the gate is now the one-liner upstream is:
  `NecroticShardAi::damage_taken` calls `shard_admits_damage(ctx.unit_faction(dealer),
  ctx.faction())` and sets `*amount = 0` when it fails
  (crates/content/src/world_scripts/scourge_invasion.rs:372-379 + :549-557) ==
  `if (dealer->GetFactionTemplateEntry() != m_creature->GetFactionTemplateEntry()) damage = 0;`.
  The dealer read had to widen from `ScriptCtx::creature_faction` (creature-only, `0` for a
  player) to `ScriptCtx::unit_faction` (world.rs:5805, delegating to `MapData::unit_faction`),
  or every player would have compared equal-to-nothing by accident rather than by rule; the old
  spelling is deleted and its single caller (stormwind_city.rs:1022) moved over.
  The `HealedBy` twin is deliberately NOT ported — it is inert at this oracle; see **F5**.
  The drafted `docs/porting/M4I_AUDIT.md` "Intentional divergences" entry that stood here is
  **withdrawn**: the divergence no longer exists, and two of its three claims were wrong
  (the port already refuses player attacks on a 0x100 `UNIT_FLAG_IMMUNE_TO_PLAYER` target, so
  "a player can break a Necrotic Shard directly" was never true here; and the cultist's
  `SPELL_DAMAGE_CRYSTAL` is a *shard self-cast*, not a foreign hit). What survives of it is
  filed properly as **F6**.
- Suspected upstream bug (replicated): `HasMinion(Creature* summoner, float /*range*/)`
  (scourge_invasion.cpp:224-236) ignores its `range` parameter and always scans
  `ATTACK_DISTANCE` (5.0f, `ObjectDefines.h:26`), so the `60.0f` its only call site passes
  never applies. The port replicates the 5.0 (`MINION_CAMP_RANGE`) and records the intent
  here rather than "fixing" it to 60.
- Fail-first (RED, before the fix — (a) at runtime, (c) at compile time because the
  buttress/ring did not exist):

  ```
  test world_scripts::scourge_invasion::tests::a_camps_minion_budget_is_its_finder_count ... FAILED
  thread '...' panicked at crates/content/src/world_scripts/scourge_invasion.rs:458:9:
  a camp's minion budget is its finder count, not an invented cap
  Summary [0.004s] 1 test run: 0 passed, 1 failed, 520 skipped

  error[E0425]: cannot find function `cultist_ring` in module `super`
     --> crates/content/src/world_scripts/scourge_invasion.rs:468:27
      |
  468 |         let ring = super::cultist_ring((10.0, 20.0, 30.0), 0.0);
      |                           ^^^^^^^^^^^^ not found in `super`
  ```

- GREEN (after the fix):

  ```
  Starting 4 tests across 1 binary (518 tests skipped)
      PASS content world_scripts::scourge_invasion::tests::a_camps_minion_budget_is_its_finder_count
      PASS content world_scripts::scourge_invasion::tests::the_buttress_pulse_rings_four_cultists_around_the_circle
      PASS content world_scripts::scourge_invasion::tests::a_camp_that_already_holds_a_rare_never_rolls_a_second_one
      PASS content world_scripts::scourge_invasion::tests::an_empty_camp_still_rolls_its_rares
  Summary [0.006s] 4 tests run: 4 passed, 518 skipped
  ```

  Whole crate: `Summary [0.118s] 522 tests run: 522 passed, 0 skipped`.
- Reachability measured on the live DB (`vanilla`), not estimated: creature 16356 = 1129
  spawns; gameobject 181136 = 42 spawns; creature 16136/16172/16230 = 0 direct spawns (all
  summoned); gameobject_template 181111/181155/181156 = 0 rows (the trap chain really is a
  data-block); spell 28344 `Create Crystal` effect 41 misc 16136 (it IS the intact shard the
  circle conjures, so the crack path is the only way to a Damaged shard).
- Resolution: the `HasMinion` range bug above is no longer replicated. `MINION_CAMP_RANGE` is now
  the 60 yd the call site names, so the camp's minion budget counts the whole camp, not only the
  minions touching the crystal. Upstream bug filed as U130 in `docs/porting/UPSTREAM_BUGS.md`;
  fixed in 3d23d8e0.

## F3: `CreatureScript::damage_taken` was informational, so no script could change a hit [severity: broken-obvious]
- Category: engine (the blocker F2(b) was parked on). Pattern: wrong hook shape.
- C++: `Unit::DealDamageMods` (Entities/Unit.cpp:863-885) is the chokepoint every damage source
  calls between `CalculateAbsorbResistBlock` and `Unit::DealDamage`. It runs
  `dealer->AI()->DamageDeal(...)` then `victim->AI()->DamageTaken(dealer, damage, damagetype,
  spellInfo)` with **`uint32& damage`**, and the next two lines read the modified value back:
  `if (absorb && originalDamage > damage) *absorb += (originalDamage - damage);`. `UnitAI::DamageTaken`
  is declared `virtual void DamageTaken(Unit*, uint32& /*damage*/, …)` (AI/BaseAI/UnitAI.h:186).
  A hit a script zeroes then hits `Unit::DealDamage`'s `if (!damage) { …; return 0; }`
  (Unit.cpp:955-963) — no threat, no loot recipient, no `m_damageByOthers`, no `Kill`.
- Rust: `crates/world-core/src/scripts.rs:111` (pre-fix) took `_amount: u32` **by value**, and its single
  dispatch sat at `world.rs:38270` — *after* `entity.set_health(remaining)` and
  `broadcast_health`. Two consequences: (a) a script could not change a hit at all, and (b) every
  implementor's `ctx.health()`/`ctx.health_pct()` read the POST-hit pool where upstream's reads the
  pre-hit one.
- Difference: three scripts were carrying explicit workarounds for the missing veto (Vincent's and
  Hendel's `set_death_prevention`; the Necrotic Shard's gate not ported at all), and the AQ20
  Anubisath Guardian's `< 10%` enrage/explode threshold tripped one swing early.
- **Resolution: FIXED.**
  - `CreatureScript::damage_taken(&mut self, ctx, dealer, amount: &mut u32)`
    (crates/world-core/src/scripts.rs:105-120). `&mut u32` rather than a returned override because
    that is already this trait family's spelling for an out-param hook —
    `AuraScript::calc_crit_chance(_chance: &mut f32)` and
    `AuraScript::calc_damage(_advertised_benefit: &mut i32, _total_mod: &mut f64)` (scripts.rs:512, 536) mirror `OnCritChanceCalculate` / `OnDamageCalculate` the same way — and it keeps the
    "script may read the value it is adjusting" shape upstream has.
  - The dispatch moved to the `apply_damage` chokepoint at exactly upstream's position: after the
    absorb pass and the split-damage redirect (upstream's `CalculateAbsorbAndResist`), and
    **before** `if damage == 0 { return absorbed; }` (upstream's `if (!damage) return 0;`), the
    threat/tap/durability/pushback bookkeeping and the health write
    (crates/world-core/src/world.rs:38174-38192). The old post-write dispatch is deleted (one
    spelling only).
  - The shaved-off portion is folded into the reported absorb by `veto_absorb`
    (world.rs:64045) == `if (absorb && originalDamage > damage) *absorb += (originalDamage -
    damage);`, so `apply_damage`'s return still drives the callers' `damage - absorbed` damage logs
    without touching any of them.
  - Implementors (all five re-read against their upstream twin):
    - `NecroticShardAi` — the F2(b) gate, newly possible.
    - `VincentAi` (shadowfang_keep.rs:343-361) — upstream's real clamp
      `damage = std::min(damage, GetHealth() - 1)` + friendly faction + evade + `SAY_VINCENT_DIE`,
      all inside `damage_taken`. The `set_death_prevention(true)` stand-in and the
      `just_prevented_death` half it fed are **deleted** — upstream's `npc_deathstalker_vincentAI`
      has no death prevention at all.
    - `PrivateHendelAi` (dustwallow_marsh.rs:541-570) — upstream's `damage = 0` surrender, and
      `set_death_prevention` dropped for the same reason (upstream `Reset() {}`). See **F4** for
      the `>` vs `>=` edge that came with it.
    - `AnubisathGuardianAi` (ruins_of_ahnqiraj.rs:1670) — unchanged behaviour, but its `< 10%`
      test now reads the pre-hit pool like upstream's.
    - `VeklorAi`/`VeknilashAi` (temple_of_ahnqiraj.rs:1424, :1570) — unchanged mirror, but see the
      recursion note below.
  - **Dead code that came alive (rule 3), caught and handled:** the Twin Emperors' `mirror_damage`
    lethal branch was `ctx.deal_damage(twin, twin_health)`, and its comment named the recursion
    breaker outright — "his own mirror back finds me at 0 / handled, so it stops here". With the
    hook moved ahead of the health write that breaker is gone: the brother's own `damage_taken`
    would mirror back onto a twin whose killing blow had not landed, and the outer `apply_damage`
    would then run `handle_lethal_blow` a **second** time (double death, double loot). Upstream has
    no such bounce because its lethal branch is `SPELL_TWIN_SUICIDE` = **26627 `Suicide`,
    `effect1 = 1` (`SPELL_EFFECT_INSTAKILL`)** (checked by number in `vanilla.spell_template`), and
    `Spell::EffectInstaKill` calls `Unit::DealDamage(…, INSTAKILL, …)` directly, never
    `DealDamageMods` — so no `DamageTaken` fires. Ported as `ScriptCtx::instakill`
    (world.rs:4585) over a new `WorldTask::instakill` (world.rs:38356): health to 0,
    motion halt, health broadcast, `handle_lethal_blow`, and a no-op on an already-dead target so
    the death tail cannot run twice. `mirror_damage` now calls it (temple_of_ahnqiraj.rs:1288-1294).
    The non-lethal branch keeps `set_creature_health` (upstream's `SPELL_TWIN_EMPATHY` self-cast is
    guarded from bouncing by `spellInfo->Id == SPELL_TWIN_EMPATHY`, which our hook has no `spellInfo`
    to express; a direct health write is the standing, documented adaptation and does not re-enter).
- Fail-first (RED) — the natural one: a content script that tries to zero a hit, against the
  unfixed engine.

  ```
  error[E0053]: method `damage_taken` has an incompatible type for trait
     --> crates/content/src/world_scripts/scourge_invasion.rs:550:85
      |
  550 |     fn damage_taken(&mut self, ctx: &mut ScriptCtx<'_>, dealer: ObjectGuid, amount: &mut u32) {
      |                                                                                     ^^^^^^^^ expected `u32`, found `&mut u32`
      |
      = note: expected signature `fn(&mut NecroticShardAi, &mut ScriptCtx<'_>, ObjectGuid, _)`
                 found signature `fn(&mut NecroticShardAi, &mut ScriptCtx<'_>, ObjectGuid, &mut _)`

  error[E0599]: no method named `unit_faction` found for mutable reference `&mut ScriptCtx<'_>` in the current scope
      --> crates/content/src/world_scripts/scourge_invasion.rs:555:37
       |
   555 |         if !shard_admits_damage(ctx.unit_faction(dealer), ctx.faction()) {
       |                                     ^^^^^^^^^^^^

  error[E0599]: no method named `aura_apply_position` found for mutable reference `&mut ScriptCtx<'_>` in the current scope
      --> crates/content/src/eastern_kingdoms/blackrock_depths.rs:1049:38

  error: could not compile `content` (lib) due to 3 previous errors
  error: could not compile `content` (lib test) due to 3 previous errors
  ```

- GREEN (after the fix):

  ```
      PASS [   0.002s] (1/1) world-core world::tests::a_vetoed_hit_is_reported_as_absorbed
       Summary [   0.003s] 1 test run: 1 passed, 1201 skipped

      PASS [   0.002s] (1/2) content world_scripts::scourge_invasion::tests::the_shard_admits_only_its_own_faction
      PASS [   0.003s] (2/2) content eastern_kingdoms::blackrock_depths::tests::the_exploding_heart_bursts_at_five_stacks_and_the_squared_five_yard_leash
       Summary [   0.003s] 2 tests run: 2 passed, 522 skipped

       Summary [   0.329s] 1187 tests run: 1187 passed, 15 skipped     (world-core)
       Summary [   0.133s]  524 tests run:  524 passed,  0 skipped     (content)
  ```
- Resolution: FIXED — re-verified 2026-08-03 (the report's world.rs line numbers are stale by
  ~2,700 lines; real ones below). `CreatureScript::damage_taken` now takes the amount by mutable
  reference — `fn damage_taken(&mut self, _ctx: &mut ScriptCtx<'_>, _dealer: ObjectGuid, _amount:
  &mut u32)` at crates/world-core/src/scripts.rs:120 (doc block :105-119) — so a script can change
  a hit.
  THE POSITION IS THE BEHAVIOUR and it was checked by reading the enclosing function rather than
  trusting the citation: the dispatch sits at crates/world-core/src/world.rs:40845-40853 inside
  `apply_damage_with` (fn opens :40687), i.e. AFTER the absorb pass and split-damage redirect end
  at :40831, BEFORE the `if damage == 0 { return absorbed; }` bail at :40854, and BEFORE the health
  read at :40910 / write at :40968. That is exactly `Unit::DealDamageMods`' slot — upstream calls
  `victim->AI()->DamageTaken(...)` then `if (absorb && originalDamage > damage) *absorb +=
  (originalDamage - damage);` (Unit.cpp:863-886), with the `if (!damage)` bail at :955-963.
  The veto folds into absorb through `veto_absorb` (world.rs:69135-69137,
  `absorbed.saturating_add(before_veto.saturating_sub(after_veto))`), pinned by
  `a_vetoed_hit_is_reported_as_absorbed` (world.rs:69547) — green 2026-08-03.
  The recursion hazard the move exposed is real and handled: `ScriptCtx::instakill` (world.rs:5100)
  over `WorldTask::instakill` (:41018), used by the Twin Emperors' lethal mirror
  (crates/content/src/kalimdor/temple_of_ahnqiraj.rs:1301). The justification was checked BY NUMBER
  against the live DB rather than asserted: `select effect1 from vanilla.spell_template where
  id=26627` returns **1**, and `SPELL_EFFECT_INSTAKILL = 1` (SpellEffectDefines.h:27) — so
  SPELL_TWIN_SUICIDE routes through `Spell::EffectInstaKill` (SpellEffects.cpp:208-224), which calls
  `Unit::DealDamage` directly and never `DealDamageMods`, so upstream never bounces. Caveat worth
  keeping: the test pins the `veto_absorb` identity, not the dispatch position; the position is
  pinned only by reading.

## F4: Hendel's and Vincent's death-prevention stand-ins hid two upstream edges [severity: minor]
- Category: content (fallout of F3). Pattern: workaround replaced by the real mechanism.
- C++: `npc_private_hendelAI::DamageTaken` (kalimdor/dustwallow_marsh.cpp:546-575) surrenders on
  `damage > m_creature->GetHealth() || m_creature->GetHealthPercent() < 20.0f` — a **strict** `>`.
  `npc_deathstalker_vincentAI::DamageTaken`
  (eastern_kingdoms/shadowfang_keep/shadowfang_keep.cpp:590-602) clamps on `damage >= GetHealth()`.
  Neither AI sets any death prevention; `npc_private_hendelAI::Reset()` is empty.
- Rust: both used `ctx.set_death_prevention(true)` (pre-fix dustwallow_marsh.rs:539, shadowfang_keep.rs:334)
  with the comment naming it as a stand-in for the `damage = 0` / `min(damage, health-1)` clamp, and
  Hendel's lethality test had drifted to `amount >= ctx.health()` (a `<` in the inverted guard).
- Difference: (a) death prevention clamps EVERY damage path to 1 HP, not just the scripted one, so
  Vincent and Hendel were unkillable by mechanisms upstream leaves lethal; (b) Hendel's `>=` was
  more forgiving than the oracle by exactly one point of damage.
- **Resolution: FIXED** — both stand-ins deleted, both clamps ported verbatim, and Hendel's test
  restored to the oracle's strict `>` (`*amount <= ctx.health()` in the inverted guard,
  dustwallow_marsh.rs:548-549). Vincent's now-orphaned `just_prevented_death` is deleted with it
  (rule: one spelling).
- **Suspected upstream bug (replicated):** with `damage > GetHealth()` and no death prevention, a
  blow landing on Hendel for *exactly* his remaining health at ≥20% health slips past the surrender
  test and kills him — breaking quest 1324 for that spawn until it respawns. Upstream does this;
  the port now does too, recorded here rather than silently "fixed" to `>=`.
- Status 2026-08-03: **ESCALATED — NOT resolved; do not close.** The ledger row claims both
  stand-ins were replaced by upstream's real clamps and that "Hendel's strict `>` is restored, so an
  exactly-lethal hit kills him". Half of that holds and half does not.
  VINCENT HOLDS. `crates/content/src/eastern_kingdoms/shadowfang_keep.rs:343-361` is
  `if *amount >= health { *amount = (*amount).min(health.saturating_sub(1)); ... }`, matching
  `npc_deathstalker_vincentAI::DamageTaken` (shadowfang_keep.cpp:590-601) — same `>=`, same clamp.
  The `set_death_prevention` / `just_prevented_death` stand-ins are genuinely gone from both files.
  HENDEL DOES NOT HOLD — the restored predicate is DEAD CODE because of a unit mismatch.
  `crates/content/src/kalimdor/dustwallow_marsh.rs:554` reads
  `if self.surrendered || (ctx.health_pct() >= HENDEL_SURRENDER_PCT && *amount <= ctx.health())
  { return; }`, and the inversion is algebraically correct against
  `if (damage > m_creature->GetHealth() || m_creature->GetHealthPercent() < 20.0f)`
  (dustwallow_marsh.cpp:546-548) — strict `>` and all. BUT `HENDEL_SURRENDER_PCT: f32 = 20.0`
  (dustwallow_marsh.rs:484) is in PERCENT while `ScriptCtx::health_pct` returns a FRACTION 0.0–1.0
  (crates/world-core/src/world.rs:5119-5126, doc: "upstream: `Unit::GetHealthPercent` / 100").
  `ctx.health_pct() >= 20.0` is therefore ALWAYS FALSE, the `&&` short-circuits, `*amount <=
  ctx.health()` is never evaluated, and the guard collapses to `if self.surrendered { return; }`.
  Net effect in the current tree: **Hendel surrenders to the first point of damage at 100% health**,
  with `*amount = 0` — neither the 20% arm nor the exactly-lethal-kill arm can ever run.
  The unit slip is local, not a convention: the same file uses `MOROKK_YIELD_PCT: f32 = 0.30`
  (:33) against the same helper at :77, and the sibling ports use fractions too
  (`SLIM_YIELD_PCT = 0.20`, wetlands.rs:36). The fix is `20.0` -> `0.20`.
  Nothing guards it: `crates/content/src/kalimdor/dustwallow_marsh.rs` has no `mod tests` at all.
  Adjacent, same class, outside this finding: `crates/content/src/eastern_kingdoms/uldaman.rs:516`
  and `:530` compare `ctx.health_pct()` against 0-100 values as well.
- Resolution: fixed, and the finding turned out to name only one instance of a whole class. Hendel's
  `HENDEL_SURRENDER_PCT` was `20.0` while `ScriptCtx::health_pct()` returns a **0.0-1.0 fraction**
  (`world.rs:5126`, "upstream: `Unit::GetHealthPercent` / 100"), so `health_pct() >= 20.0` was always
  false, the `&&` short-circuited, and the guard collapsed to `if self.surrendered { return; }` —
  **he surrendered to the first point of damage at full health**, and the strict-`>` lethality arm this
  finding restored (the replicated upstream bug) could never run. Now `0.20`.
- A sweep of every `health_pct` comparison in `crates/content/**` found **12 broken sites across 8
  files** — four confirmed by hand before dispatch, eight found by the sweep:
  Hendel surrender `20.0`→`0.20`; Theramore spar bout-end `30.0`→`0.30`; Maws of the Void enrage
  `20.0`→`0.20`; Gandling Shadow Portal `3.0`→`0.03`; Felstrom resurrection `10.0`→`0.10`; Lorik
  Divine Shield `15.0`→`0.15` and Holy Light `60.0`→`0.60`; Demetria Psychic Scream `30.0`→`0.30`;
  Archaedas mass-awaken `(100.0 - 33.4*p)`→`/100.0` and rouse-wardens `33.0`→`0.33`; the Necrotic
  Shard buttress `set_health_pct(100.0)`→`1.0` (behaviour-neutral — the engine clamps — fixed for
  convention only, and stated as having no red test).
- **A near-miss worth recording: `EventCtx::health_pct(guid)` (`world.rs:2269`) IS 0-100**, unscaled.
  So `EMBERSTRIFE_ENSLAVE_PCT = 10.0` in `item_scripts.rs` is CORRECT and was left alone — its doc now
  says so explicitly, so the next sweep does not "fix" it into a bug.
- Every other site in `crates/content/**` was checked against the oracle line by line and is already a
  fraction — the AQ40/AQ20 sets, Zul'Gurub, Molten Core, Blackwing Lair, Naxxramas, BRD/LBRS/UBRS,
  Scarlet Monastery, Deadmines, Stratholme, Gnomeregan, the emerald dragons' `special_due`, Eranikus
  (which converts to a 0-100 `u8` first, correctly), and the `set_health_pct` callers.
- RED, each obtained by extracting the gate into a testable predicate while KEEPING the broken
  constant, then fixing it: *"the first point of damage must not make him yield"*, *"a blow landing
  exactly on his pool is not caught by the strict `>`"*, *"two guards at full health must not end the
  bout on the first HP check"*, *"a freshly summoned Maws must not open the fight enraged"*, *"a
  full-health headmaster must still portal"*, *"an untouched commander must not resurrect on his first
  tick"*, *"an untouched Lorik must not open with Divine Shield"*, *"a full-health Lorik must not cast
  Holy Light on himself"*, *"a full-health Demetria must not scream on the pull"*, *"the guardians must
  not rise the instant he is pulled"*, *"a full-health Archaedas must still rouse wardens"*.
  Re-verified independently of the fixer by mutation: restoring `GANDLING_PORTAL_MIN_HP` to `3.0` fails
  `gandling_opens_portals_until_the_last_three_percent` alone. 12 new tests, boundaries taken from real
  `creature_template.minlevelhealth` pools. content 535 → 547 tests.
- **Dead code woken — the reason this was worth a sweep rather than a patch.**
  (1) **Gandling's entire Shadow Portal subsystem had never executed**: the target pick, the
  `modify_threat_pct(-100)`, the `ShadowPortal` `SpellScript`, all six room spells
  (17863/17939/17943/17944/17946/17948), all six `event_spell_gandling_shadow_portal` handlers, and the
  instance's per-room gate sealing and Risen Guardian binding. Now live on a 20-35 s cadence. This is
  the highest-risk item in the batch — the instance-side gate test passes, but the teleport path has
  never run in anger.
  (2) **The Theramore blue team could never win**: the bout ended on the first 1 s check with both
  fighters at full health, so `red_pct < blue_pct` was always false. The whole blue branch of
  `handle_win` and the re-poll loop had never run.
  (3) **Hendel could not be killed** — every blow surrendered, so the lethality arm was dead.
  (4) **Maws' non-enraged timers were dead** — he was permanently enraged from the pull, so frenzy and
  rampage never ran and Dark Water was always up.
- Structural guard added: `rules/health-fraction.yml` (three ast-grep rules — call sites, named
  constants, and `*_pct` locals; all three are needed, as rule 1 alone misses the spar site and rule 2
  alone misses inline literals). Verified in both directions: replayed against the pre-fix sources it
  flags every one of the 12 sites, and it is silent on the whole repo afterwards. `1.0` is deliberately
  allowed (`< 1.0` = "below full health" is legitimate and appears three times), and
  `item_scripts.rs` is a file-level exemption because `EventCtx` really is 0-100. Covered by
  `rule-tests/health-fraction-test.yml`. **Known blind spot, stated rather than papered over:** a
  fractional-but-wrong threshold (`0.02` where upstream says `0.20`) is invisible to any regex — only
  the oracle catches that.
- Two adjacent things found and deliberately NOT fixed, because they are a different class (boundary
  operator, not scale) and are filed as `#F9`: four `<=` gates where upstream writes `<`
  (`temple_of_ahnqiraj.rs:3703`/`:3504`, `naxxramas.rs:3864`, `stratholme.rs:483`), and Eranikus'
  `EnterEvadeMode` redemption arm (`moonglade.cpp:579`) which has no port at all.
- Resolution: the exactly-lethal edge recorded above as a replicated upstream bug is no longer
  mirrored. `hendel_surrenders` uses `>=`, so a blow for exactly Hendel's remaining health makes him
  surrender instead of killing him (`DealDamage` kills on `health <= damage`). Upstream bug filed as
  U124 in `docs/porting/UPSTREAM_BUGS.md`; fixed in 0ff699e9.

## F5: upstream's `HealedBy` is declared as a veto but is spent before it is called [severity: minor]
- Category: engine/oracle. Pattern: NEW (found while porting F3's twin).
- C++: `UnitAI::HealedBy(Unit* /*healer*/, uint32& /*healedAmount*/)` (AI/BaseAI/UnitAI.h:170) takes
  the amount **by reference**, and `NecroticShard::HealedBy` (world/scourge_invasion.cpp:810-813)
  writes `uiHealedAmount = 0` under the comment `// No healing possible.` But its only caller is
  `Unit::DealHeal` (Entities/Unit.cpp:7154-7171), which runs
  `int32 gain = pVictim->ModifyHealth(int32(addhealth));` **first**, then `SendHealSpellLog(…,
  addhealth, …)`, then `pVictim->AI()->HealedBy(this, addhealth)` — and never reads `addhealth`
  again (it returns `gain`; `addhealth` is `DealHeal`'s own by-value parameter, so the caller's
  variable is not touched either). The write is therefore **inert**: the Necrotic Shard is healable
  upstream, its "no healing possible" notwithstanding. The other two overrides
  (`boss_twinemperors.cpp:113`, `CreatureEventAI::HealedBy`) only read the value, so nothing else
  in the tree depends on it either.
- Rust: `CreatureScript::healed(&mut self, ctx, healer, amount: u32)` — by value, post-application.
  Behaviourally already correct; the divergences were in *what* it was handed and *when*.
- Difference (the two real ones, now fixed): the port passed `gain` (the overheal-capped delta) where
  upstream passes `addhealth` (the requested amount) — the Twin Emperors mirror a percentage of it
  onto the brother, so a heal into a nearly-full pool under-propagated; and the port gated the hook
  on `gain > 0`, so a fully-overhealed heal never fired at all where upstream's fires unconditionally.
- **Resolution: FIXED, and deliberately NOT made a veto.** `world.rs:25795-25802` now passes
  `outcome.heal` (the requested amount, overheal included — the same number the port already puts in
  the heal log, matching `SendHealSpellLog`'s `addhealth`) and fires for any dealt heal. The
  signature stays by-value: a `&mut u32` here would be a lever that provably does nothing at this
  oracle, which is worse than no lever. `scripts.rs:121-136` records the reason with the line
  numbers so the next reader does not "fix" it back. Bug-for-bug: the Necrotic Shard is healable,
  here as upstream — and it does not matter, because with F2(b)'s gate on, nothing hostile can
  damage it in the first place.
- Resolution: the inert `uiHealedAmount = 0` is an upstream slip with nothing to fix in behaviour:
  no player can heal a hostile shard, and no creature of its faction (1630) carries a heal in its
  `creature_spell_list` (the eleven spells across 14697, 16141, 16298, 16299, 16379, 16380, 16438
  are all attacks or debuffs), so the shard is never healed on either core. No code change.
- Resolution: NEVER A DIVERGENCE — the finding's premise is dead at this oracle, and that was
  confirmed by reading `Unit::DealHeal` rather than inferring it. Unit.cpp:7154-7171 is
  `int32 gain = pVictim->ModifyHealth(int32(addhealth)); ... if (pVictim->AI())
  pVictim->AI()->HealedBy(this, addhealth); return gain;` — `ModifyHealth` runs FIRST, the hook
  fires LAST, `addhealth` is never re-read afterwards, and `addhealth` is `DealHeal`'s own by-value
  parameter so writing it cannot reach the caller either. `HealedBy` is declared `uint32&` in
  AI/BaseAI/UnitAI.h:170, but the Necrotic Shard's `uiHealedAmount = 0;`
  (world/scourge_invasion.cpp:810-813, under `// No healing possible.`) is provably inert upstream,
  and the only other two overrides (boss_twinemperors.cpp:113, `CreatureEventAI::HealedBy`) read
  without writing. Offering a by-reference lever in the port would have invented a capability the
  reference does not have, so `healed` stays by-value — recorded with the Unit.cpp:7154-7171
  citation at crates/world-core/src/scripts.rs:121-136.
  The two REAL divergences on that hook were fixed instead, and both are present at
  crates/world-core/src/world.rs:27369-27379 (report cites :25795-25802, stale): the hook is passed
  `let requested = outcome.heal;` — the REQUESTED amount, not the applied `gain` — and the enclosing
  gate at :27344 is `if outcome.heal > 0`, also on the requested amount, so a fully-overhealed heal
  still fires the script. Both now match upstream.

## F6: with the faction gate on, nothing at this oracle can crack an INTACT Necrotic Shard [severity: minor]
- Category: content/data (the surviving half of the withdrawn M4I draft). Pattern: upstream dead end.
- C++ + DB, every id checked by number in `vanilla`:
  - `GO_SUMMON_CIRCLE` 181136 is `gameobject_template.type = 6` (trap) with `data3 = 28344`;
    spell **28344** `Create Crystal` is `effect1 = 41` (summon) `effectmiscvalue1 = 16136` — the
    **intact** Necrotic Shard. 42 live `gameobject` spawns.
  - `NecroticShard::JustDied`'s `NPC_NECROTIC_SHARD` arm is the only producer of the **Damaged**
    shard 16172.
  - The two things that damage a shard both target 16172 only: spell **28056** `Zap Crystal Corpse`
    (the Shadow of Doom's `JustDied` cast) uses implicit target **38** =
    `TARGET_UNIT_SCRIPT_NEAR_CASTER`, and `vanilla.spell_script_target` has exactly one row for it —
    `targetentry = 16172`; and `npc_cultist_engineer::JustDied` does
    `GetClosestCreatureWithEntry(m_creature, NPC_DAMAGED_NECROTIC_SHARD, 15.0f)` →
    `shard->CastSpell(shard, SPELL_DAMAGE_CRYSTAL)` (**28041**, `effect1 = 2`,
    `effectbasepoints1 = 99` → 100 damage on a 42-HP shard), a **self**-cast, so the shard's own
    faction admits it.
  - Both shards carry `creature_template.unitflags = 256` = `UNIT_FLAG_IMMUNE_TO_PLAYER`
    (Entities/Unit.h:476), which the port already enforces in `can_player_attack`
    (world.rs:27235-27264) — so no player could attack either one even before the gate.
- Difference: therefore an intact 16136 sitting on its circle can be damaged by nothing at all, and
  the camp → relay → proxy → necropolis-health chain has no entry point. This is upstream's state,
  not the port's: the port reproduces it exactly.
- Suggested fix: none — **do NOT invent a crack path**. If a live camp is observed stuck, the
  question to answer first is which upstream data row (a missing `spell_script_target` for 28056 on
  16136, or a `gameobject_template` trap the 1.12 data-block is missing) closes the loop, not which
  Rust line to soften.
- Resolution: RECORDED, replicated. This is the only substantive claim of the withdrawn M4I draft
  that survived checking; the other two ("a player can break a Necrotic Shard directly" and "the
  Cultist Engineer's death bolt is a foreign hit") did not.
- Resolution: the premise does not hold, so there is no upstream bug to fix and no code changed.
  The intact shard does have a crack path: every camp minion (14697, 16141, 16298, 16299, 16379,
  16380) has a `creature_ai_scripts` death row (event 6, action 11) casting **28032** Zap Crystal,
  15 damage at `TARGET_UNIT_SCRIPT_NEAR_CASTER`, and `vanilla.spell_script_target` names **16136**
  for it. The minions share the shard's faction, so F2(b)'s gate admits the hit; killing the camp
  wears the intact shard down to its `JustDied`, which raises the damaged 16172.

## F7: `Unit::DealDamageMods`'s dead/taxi/evading victim guard is unported [severity: minor]
- Category: engine (read while porting the rest of `DealDamageMods` for F3). Pattern: missing arm.
- C++: `Unit::DealDamageMods` (Entities/Unit.cpp:863-871) opens with
  `if (!victim->IsAlive() || victim->IsTaxiFlying() || victim->GetCombatManager().IsInEvadeMode())
  { if (absorb) *absorb += damage; damage = 0; return; }` — a victim that is already dead, on a
  taxi, or evading swallows the whole hit as absorb, and its `DamageTaken` is never called.
- Rust: `apply_damage` (crates/world-core/src/world.rs:38095) has no such arm. A hit on an
  already-dead unit runs the full path and re-enters `handle_lethal_blow` with `remaining == 0`, so
  a corpse can be "killed" a second time (a second `kill_creature`/`killed_unit`/loot pass).
- Difference: reachable through simultaneous AoE landing on a unit killed earlier in the same tick,
  and through any DoT tick queued behind a killing blow.
- Suggested fix: an early arm in `apply_damage` mirroring the three conditions. **Not applied here**
  and deliberately: the `IsAlive` and taxi arms are mechanical, but
  `CombatManager::IsInEvadeMode()` has no port analogue (`sim.melee.evading` is a transient
  re-entrancy set held only for the duration of one `evade` call, not a persistent state), so
  porting two of three would be a silent behaviour change on a live server with no way to pin the
  third. Needs its own dispatch with a fail-first per arm.
- Note: this is NOT a hazard introduced by F3. The one path where F3's move could have produced a
  double death — the Twin Emperors' mirror — is closed at source by `ScriptCtx::instakill`; see F3.

- Resolution: two of the three arms ported; the third has no port analogue and is scoped honestly
  rather than approximated. `apply_damage` (`crates/world-core/src/world.rs:38098`) now opens with
  ```
  if self.unit_is_dead(target) || self.sim.transport.taxi_flights.contains_key(&target) {
      return damage;   // `if (absorb) *absorb += damage; damage = 0;`
  }
  ```
  ahead of every other gate, mirroring `Unit::DealDamageMods` (Unit.cpp:863-871). Returning `damage`
  is the port's spelling of `*absorb += damage` — `apply_damage` returns the absorbed amount, so the
  whole hit is reported absorbed and none of it is dealt. The finding's stated Difference is closed:
  simultaneous AoE landing on a unit killed earlier in the same tick, and a DoT tick queued behind a
  killing blow, can no longer re-enter `handle_lethal_blow` on a corpse for a second
  `kill_creature`/`killed_unit`/loot pass.
  * `IsAlive()` is expressed through the existing `MapState::unit_is_dead` (`world.rs:27247`), which
    already carries the ghost case (a released player has health 1 but is dead) — rule 4, not a
    second spelling of the predicate.
  * `IsTaxiFlying()` is `sim.transport.taxi_flights`, the same read `object::update_movement`'s
    persistent-area skip uses (`world.rs:28933`).
  * `CombatManager::IsInEvadeMode()` is **NOT ported and not approximated**, exactly as the finding
    warned. Re-verified at HEAD: `sim.melee.evading` is inserted and removed inside a single `evade`
    call (`world.rs:40202-40206`), so it is a re-entrancy guard, not a state; and the home run is an
    ordinary `GeneratorKind::Point` (`crates/world-core/src/motion/motion_master.rs:42-61` has no
    Home/Evade variant), indistinguishable from any other point move. There is nothing to read.
    An evading creature in the port therefore still takes damage where upstream would swallow it —
    the honest residual of this finding, not a silent behaviour change.
- No unit test: `apply_damage` is a `MapState` method and `MapState` needs a live `PgPool` — there
  is **no harness** for it, so there is no fail-first transcript for this arm and none is implied.
  The whole `world-core` suite is green (1223 passed) as a regression check.

## F8: four more upstream `DamageTaken` overrides are translated through other mechanisms [severity: minor]
- Category: content inventory (unblocked by F3). Pattern: adaptation, now avoidable.
- C++, all five overrides that exist outside F3's five:
  `npc_calvin_montagueAI::DamageTaken` (eastern_kingdoms/tirisfal_glades.cpp:109-124),
  `npc_bartlebyAI::DamageTaken` (eastern_kingdoms/stormwind_city.cpp:58-70),
  the Slim's-friend escort (eastern_kingdoms/wetlands.cpp:136-158), and the two Barrens
  stealth-alert NPCs (kalimdor/the_barrens.cpp:692, :713).
- Rust: the first three are translated as `set_death_prevention` + a poll/`just_prevented_death`
  (tirisfal_glades.rs:96, stormwind_city.rs:58 + its `update` yield poll, wetlands.rs:91). The two
  Barrens ones have no counterpart at all.
- Difference, per script: (a) death prevention clamps EVERY damage path, not just the scripted one;
  (b) upstream's threshold is `(GetHealth() - damage) * 100 / GetMaxHealth() < 15`, i.e. the
  POST-hit pool evaluated inside the hook, where the port's poll notices on the next `update` tick;
  (c) upstream credits quest 1640 to the *dealer* of the blow, the port to the quest-accepting
  player; (d) the two Barrens reactions gate on
  `spellInfo->SpellFamilyName == SPELLFAMILY_ROGUE && IsFitToFamilyMask(…)` (Ambush → `SPELL_DECIMATE`,
  Eviscerate → `SPELL_SLUSH`), which the port's hook cannot express — it carries no `spellInfo`
  (nor `DamageEffectType`), and threading one through `apply_damage`'s dozen call sites is a
  separate piece of work.
- Suggested fix: a follow-up dispatch. (a)–(c) are now expressible verbatim with F3's veto and
  should be ported the way Vincent and Hendel were (F4). (d) additionally needs the hook widened to
  `damage_taken(ctx, dealer, amount: &mut u32, kind: DamageKind, spell: Option<u32>)` and
  `apply_damage` to carry the spell id — do NOT bolt on a partial spelling. Not applied here: out of
  this dispatch's scope, and each script needs its own fail-first.
- **Resolution: FIXED (2026-08-01)** — (a)–(c) ported to the real clamp on all three scripts, and
  (d)'s premise checked and found **wrong**: the two Barrens NPCs are not missing, and they do not
  need `spellInfo`. Per script:

  **Calvin Montague (`npc_calvin_montagueAI`, tirisfal_glades.cpp:109-124) — CONVERTED.**
  `CalvinMontagueAi::damage_taken` (crates/content/src/eastern_kingdoms/tirisfal_glades.rs:115-134)
  is now upstream verbatim: the clamp `*amount = (*amount).min(health - 1)` ==
  `damage = std::min(damage, m_creature->GetHealth() - 1)`, then `CombatStop(true)` →
  `ctx.stop_combat()`, `SetReactState(REACT_PASSIVE)`, `m_uiPhase = 1`, and the dealer stored as the
  quest creditee. The threshold is the extracted `calvin_yields`
  (tirisfal_glades.rs:83-85) == `damage > GetHealth() || ((GetHealth() - damage) * 100 /
  GetMaxHealth() < 15)`, **integer** division on the PRE-hit pool — the old `health_pct() <= 0.15`
  poll was a float on the POST-hit pool a tick late. `set_death_prevention` is gone from both
  `on_quest_accept` and the (deleted) poll; upstream's `Reset` has no prevention. Two more upstream
  details restored with it: `m_uiPhaseTimer = 5000` belongs to `Reset`, not to the yield (a second
  hit mid-outro must not re-arm it — `CALVIN_PHASE_FIRST_MS`, tirisfal_glades.rs:73 + :102), and the
  creditee is the **dealer** (`m_playerGuid` is only ever written in `DamageTaken`), not the
  quest-accepting player the port had latched at `on_quest_accept`.

  **Bartleby (`npc_bartlebyAI`, stormwind_city.cpp:58-70) — CONVERTED.**
  `BartlebyAi::damage_taken` (crates/content/src/eastern_kingdoms/stormwind_city.rs:59-77) is the
  same clamp + `AreaExploredOrEventHappens(QUEST_BEAT)` on the dealer + `EnterEvadeMode()`, gated by
  `bartleby_yields` (stormwind_city.rs:40-42), the identical integer expression. The `brawling`
  latch and the `player` field are **deleted**: upstream has neither, its `DamageTaken` fires
  unconditionally, and its `Reset()` is empty — the one surviving line of the port's `reset` is the
  faction restore standing in for `TEMPFACTION_RESTORE_COMBAT_STOP | _RESPAWN`. `BartlebyAi` is now
  a unit struct (lib.rs:244 spells it bare, matching `MikhailAi` and the other fieldless AIs).

  **Tapoke "Slim" Jahn (`npc_tapoke_slim_jahnAI`, wetlands.cpp:136-158) — CONVERTED.**
  `TapokeSlimJahnAi::damage_taken` (crates/content/src/eastern_kingdoms/wetlands.rs:121-148): the
  escort gate first (`if (!HasEscortState(STATE_ESCORT_ESCORTING)) return;`), then `slim_yields`
  (wetlands.rs:53-55) == `GetHealthPercent() < 20.0f || damage > GetHealth()`, then the friend's
  send-off, then the clamp, `SetEscortPaused(true)` and `EnterEvadeMode()`. **His test is not
  Calvin's**: the first arm reads the *current* pool (upstream does not subtract the pending damage)
  and is a strict `<`, and the second is a strict `>` — both replicated, not normalised to the other
  two. The send-off is now the upstream one: `SAY_FRIEND_DEFEAT` is spoken **by the thug**
  (`ctx.creature_text(friend, …)` == `DoScriptText(SAY_FRIEND_DEFEAT, pFriend)`) and the thug gets
  `ForcedDespawn(1000)`, replacing the port's blanket `despawn_summons()` plus a line Slim said
  about himself a second later; the confession dialogue accordingly starts at `SAY_SLIM_DEFEAT`
  (→ 4000 → `SAY_SLIM_NOTES` → 7000 → quest + despawn), which is `aDiplomatDialogue` exactly.

  **Grand Foreman Puzik Gallywix (7288) + Venture Co. Lookout (7307)
  (`the_barrens.cpp:692`, `:713`) — ALREADY PORTED; NO `spellInfo` THREAD NEEDED.**
  F8's "(the two Barrens ones) have no counterpart at all" is false: `GallywixAi::spell_hit` /
  `VentureCoLookoutAi::spell_hit` (crates/content/src/kalimdor/the_barrens.rs:368-374, :395-401)
  have carried the reaction all along, via `ctx.spell_in_family(spell, SPELLFAMILY_ROGUE, mask)`
  (world.rs:2849-2857 == `SpellFamilyName == SPELLFAMILY_ROGUE && IsFitToFamilyMask(mask)`,
  `!!(Flags & familyFlags)`, DBCStructure.h:698). The masks are upstream's literals
  `0x0000000000800200` / `0x0000000000820000` (the_barrens.rs:353-354) and family 8. Checked by
  number in `vanilla.spell_template`: every Ambush rank (8676/8724/8725/11267/11268/11269/24337)
  carries `spellfamilyname = 8, spellfamilyflags = 0x800200`, every Eviscerate rank
  (2098/6760/6761/6762/8623/8624/11299/11300/15691/15692/27611/31016) `0x820000`. The reaction hook
  differs from upstream's but **fires at the same point in the pipeline**: `script.spell_hit` is
  dispatched inside `land_spell` (world.rs:25257-25261) *before* the spell's damage is applied,
  which is where `Unit::DealDamageMods` → `DamageTaken` sits — so even a lethal Ambush gets the
  Decimate off, exactly as upstream. Converting them to `damage_taken` would need
  `apply_damage` to carry the spell id (`crates/world-core/src/world.rs`), and would buy **no**
  behaviour: for these two single-effect direct-damage spells the two hooks fire once each, at the
  same moment, on the same successful-hit condition. Left as-is deliberately, with the reasoning
  recorded here rather than a world.rs escalation spent on a no-op.
- **Suspected upstream bug (replicated, ×2):**
  - `npc_tapoke_slim_jahnAI::DamageTaken`'s lethality arm is `damage > m_creature->GetHealth()`, a
    strict `>` with no death prevention, so a blow landing on Slim for *exactly* his remaining
    health while he is still at ≥20% slips past the surrender test and kills him — failing quest
    1249 for that spawn. Identical in shape to Hendel's (F4) and replicated the same way;
    `slim_yields`'s test pins it (`assert!(!slim_yields(1279, 1279, 1.0))`).
  - `IsFitToFamilyMask` is an any-bit test and the two Barrens masks **overlap** in bit `0x800000`
    (Ambush `0x800200`, Eviscerate `0x820000`), so upstream's Gallywix Decimates on an *Eviscerate*
    too, and the Lookout Slushes on an *Ambush*. The port inherits it by using the same masks and
    the same `& != 0`; recorded rather than "fixed" to an exact-mask compare.
- Reachability measured on the live DB (`vanilla`), by number: Calvin Montague **6784** (level 5,
  pool 101, `unitflags = 33536` — includes the `0x100 UNIT_FLAG_IMMUNE_TO_PLAYER` `Reset` sets),
  Bartleby **6090** (level 10, pool 198, faction 84 == `BARTLEBY_FACTION`), Slim **4962** (level 34,
  pool 1279), Slim's Friend **4971** (pool 1015), Mikhail **4963** — one `creature` spawn each
  except the Lookout's three; Gallywix **7288** / Foreman Silixiz **7287** / Venture Co. Lookout
  **7307** all spawned, `scriptname` matching the registry. Quests **590** / **1640** / **1249** all
  present. `script_texts` −1000356 / −1000977 / −1000978 / −1000979 / −1000980 / −1010005 …
  −1010008 all present (rule 5). Spell **2639** is named `Food`, not `Drink` — upstream's own
  `SPELL_DRINK_SD` comment admits it ("possibly not correct spell"), so the number is kept and the
  port's `SPELL_DRINK` name is upstream's.
- **Constant caught misnaming its value (rule 2):** `QUEST_HAUNTED_MILLS = 590` — quest 590's
  `quest_template.title` is **"A Rogue's Deal"**; "The Haunted Mills" is a different quest. Renamed
  `QUEST_ROGUES_DEAL` (tirisfal_glades.rs:62) and the module header corrected; the id was right
  throughout, only the name lied.
- Sweep for the rest of the hack class (the second half of the dispatch): **nothing else to
  convert.** The oracle has exactly **10** script-level `DamageTaken` overrides
  (`grep -rn "void DamageTaken" scripts/`): ruins_of_ahnqiraj:105, boss_twinemperors:96,
  stormwind_city:58, tirisfal_glades:109, wetlands:136, shadowfang_keep:590, scourge_invasion:802,
  the_barrens:692, the_barrens:713, dustwallow_marsh:546 — F3's five plus F8's five, with no
  eleventh, so no other port can be a `DamageTaken` stand-in. Every remaining
  `ctx.set_death_prevention` in `crates/content` (43 hits over molten_core Core Rager + Majordomo,
  stormwind_city Dashel, burning_steppes Grark, scarlet_monastery Mograine/Whitemane, blackwing_lair
  Razorgore, naxxramas Thaddius/Sapphiron, temple_of_ahnqiraj Viscidus + Kri/Vem/Yauj, zulgurub
  Thekal + zealots) maps 1:1 to a real upstream `SetDeathPrevention` call — checked against
  `grep -rn "SetDeathPrevention" src/`, which lists exactly those twelve scripts plus `boss_gyth`.
  Gyth's port (blackrock_spire.rs:77-133) carries the prevention **and** polls health in `update`,
  which is what `boss_gythAI::UpdateAI` itself does — faithful, not a stand-in. Morokk
  (dustwallow_marsh.rs:38-49) polls `<= 30%` in `update` because
  `npc_morokkAI::UpdateEscortAI` polls `GetHealthPercent() <= 30.0f` — also faithful. The
  `ctx.set_damage_immune` users (C'Thun's Carapace, Sapphiron/Kel'Thuzad, the Nefarius barrier) are
  immunity-**aura** stand-ins, a different class, untouched.
- Fail-first (RED, before each fix — the predicate the test pins did not exist, so the crate did not
  compile; same shape as F2(c)'s):

  ```
  error[E0425]: cannot find function `calvin_yields` in module `super`
     --> crates/content/src/eastern_kingdoms/tirisfal_glades.rs:156:25
      |
  156 |         assert!(!super::calvin_yields(70, 100, 200));
      |                         ^^^^^^^^^^^^^ not found in `super`
  error: could not compile `content` (lib test) due to 5 previous errors

  error[E0425]: cannot find function `bartleby_yields` in module `super`
      --> crates/content/src/eastern_kingdoms/stormwind_city.rs:1415:25
       |
  1415 |         assert!(!super::bartleby_yields(0, BARTLEBY_HEALTH, BARTLEBY_HEALTH));
       |                         ^^^^^^^^^^^^^^^ not found in `super`
  error: could not compile `content` (lib test) due to 5 previous errors

  error[E0425]: cannot find function `slim_yields` in module `super`
     --> crates/content/src/eastern_kingdoms/wetlands.rs:208:24
      |
  208 |         assert!(super::slim_yields(1, 255, pct(255)));
      |                        ^^^^^^^^^^^ not found in `super`
  error: could not compile `content` (lib test) due to 5 previous errors
  ```

- GREEN (after the fixes):

  ```
      Starting 3 tests across 1 binary (524 tests skipped)
          PASS [   0.002s] (1/3) content eastern_kingdoms::tirisfal_glades::tests::calvin_yields_on_the_upstream_integer_threshold
          PASS [   0.002s] (2/3) content eastern_kingdoms::wetlands::tests::slim_surrenders_below_a_fifth_or_on_an_overshooting_blow
          PASS [   0.002s] (3/3) content eastern_kingdoms::stormwind_city::tests::bartleby_yields_on_the_upstream_integer_threshold
       Summary [   0.003s] 3 tests run: 3 passed, 524 skipped
  ```

  Whole crate: `Summary [0.112s] 527 tests run: 527 passed, 0 skipped`;
  `cargo clippy -p content --all-targets` clean; `typos` clean.
- Resolution: FIXED — re-verified 2026-08-03, including the strong closure claim, which is the
  part worth checking. The three stand-ins are replaced by upstream's own clamp inside
  `damage_taken`: Calvin at crates/content/src/eastern_kingdoms/tirisfal_glades.rs:90-92/:129,
  Bartleby at stormwind_city.rs:41-43, Slim at wetlands.rs:53-55/:143.
  Thresholds checked BY NUMBER against the oracle, including the integer truncation:
  Calvin/Bartleby are `damage > GetHealth() || ((GetHealth() - damage) * 100 / GetMaxHealth() < 15)`
  (tirisfal_glades.cpp:111-113, stormwind_city.cpp:60-62) and the port keeps the same integer
  division and the same `< 15` — `damage > health || u64::from(health - damage) * 100 /
  u64::from(max_health.max(1)) < 15`. Slim is `GetHealthPercent() < 20.0f || damage > GetHealth()`
  (wetlands.cpp:141) with `SLIM_YIELD_PCT: f32 = 0.20` (wetlands.rs:36) — note the arm ORDER
  matters and is right: Slim's percent arm reads the current pool WITHOUT subtracting the pending
  damage, unlike Calvin's and Bartleby's, and the port replicates that asymmetry.
  Resolution: the asymmetry is kept on purpose (each NPC's own upstream threshold, not a defect);
  the strict `>` lethality arm it sits beside is fixed (U124, see the Slim resolution of this
  finding).
  Tests `calvin_yields_on_the_upstream_integer_threshold` (tirisfal_glades.rs:182),
  `bartleby_yields_on_the_upstream_integer_threshold` (stormwind_city.rs:1409) and
  `slim_surrenders_below_a_fifth_or_on_an_overshooting_blow` (wetlands.rs:212) — all three probe the
  exact boundary (30/200 = 15, 30*100/198 = 15 vs 29*100/198 = 14, 255 vs 256 of 1279) and all three
  green 2026-08-03.
  THE CLASS IS PROVABLY CLOSED, and the count was re-derived rather than taken on trust:
  `grep -rn "void DamageTaken"` over the oracle `src/` gives 18 hits; removing the 5 base-AI/engine
  declarations (AI/BaseAI/CreatureAI.h:39, AI/BaseAI/UnitAI.h:186, AI/EventAI/CreatureEventAI.h:883,
  the commented ScriptDevAI/include/sc_creature.h:82) and the 3 Eluna shims
  (LuaEngine/ElunaCreatureAI.h:96,98,100) leaves EXACTLY TEN script-level overrides:
  npc_calvin_montagueAI (tirisfal_glades.cpp:109), npc_bartlebyAI (stormwind_city.cpp:58),
  npc_tapoke_slim_jahnAI (wetlands.cpp:136), npc_deathstalker_vincentAI (shadowfang_keep.cpp:590),
  npc_private_hendelAI (dustwallow_marsh.cpp:546), mob_anubisath_guardianAI
  (ruins_of_ahnqirajScripts.cpp:105), boss_twin_emperorsAI (boss_twinemperors.cpp:96),
  npc_gallywixAI (the_barrens.cpp:692), npc_venture_co_lookoutAI (the_barrens.cpp:713), NecroticShard
  (world/scourge_invasion.cpp:802). Eight have a Rust `damage_taken` counterpart
  (tirisfal_glades.rs:121, stormwind_city.rs:63, wetlands.rs:121, shadowfang_keep.rs:343,
  dustwallow_marsh.rs:547, ruins_of_ahnqiraj.rs:1670, temple_of_ahnqiraj.rs:1431 and :1577,
  scourge_invasion.rs:561); the two Barrens NPCs deliberately do not, because they react via
  `spell_hit`, which dispatches in `land_spell` BEFORE damage — i.e. at `DealDamageMods`' own
  position — so no spellInfo threading was needed.
  NOTE: the Hendel entry in that table is ported but currently inert — see the Status bullet on F4.
- Resolution: Slim's half of the replicated pair above is no longer mirrored. `slim_yields` uses
  `>=`, so an exactly-lethal blow makes him surrender instead of failing quest 1249. Upstream bug
  U124 in `docs/porting/UPSTREAM_BUGS.md` (extended to wetlands.cpp:141); fixed in f9290099 and
  70388297. The Barrens family-mask overlap is unchanged.
- Resolution: the Barrens family-mask overlap is no longer inherited. Bit `0x800000` is on every
  1.12 rogue melee ability (Ambush, Backstab, Eviscerate, Hemorrhage, Sinister Strike), so the
  whole-value masks made Gallywix Decimate and the Lookout Slush on any of them. They now test the
  bit only their own spell carries (`0x200` Ambush, `0x20000` Eviscerate), pinned by
  `the_venture_co_counters_answer_only_their_own_rogue_ability`. Upstream bug filed in
  `docs/porting/UPSTREAM_BUGS.md` (The Venture Co. counters answer every rogue strike).

## F9: the two brawl scripts credit the whole group where upstream credits one player [severity: minor]
- Category: content/engine surface. Pattern: missing verb (found while porting F8's Bartleby and
  Calvin).
- C++: `npc_bartlebyAI::DamageTaken` calls `((Player*)dealer)->AreaExploredOrEventHappens(QUEST_BEAT)`
  and `npc_calvin_montagueAI::UpdateAI` case 2 calls
  `pPlayer->AreaExploredOrEventHappens(QUEST_590)` — `Player::AreaExploredOrEventHappens` is a
  **single-player** credit; neither script goes near
  `Player::RewardPlayerAndGroupAtEventExplored`. (Slim's does: `npc_tapoke_slim_jahnAI`'s
  `JustDidDialogueStep` calls `RewardPlayerAndGroupAtEventExplored`, so wetlands.rs is correct.)
- Rust: both use `ScriptCtx::complete_quest_event` (crates/world-core/src/world.rs:5751-5769), which
  is documented as `RewardPlayerAndGroupAtEventExplored` and fans the credit out to every party
  member in reward range who holds the quest. `ScriptCtx` exposes no solo-credit verb; the private
  `WorldTask::quest_explored` (world.rs:52243, tagged `Player::AreaExploredOrEventHappens`) is the
  right primitive but is not on the script surface.
- Difference: two grouped players who both hold "Beat Bartleby" / "A Rogue's Deal" both get credit
  when one of them lands the yielding blow; upstream credits only the one who landed it. Solo play
  is identical, so this is invisible to most of the traffic these two NPCs see.
- Suggested fix: expose `ScriptCtx::quest_explored(player, quest)` over the existing
  `WorldTask::quest_explored` and move stormwind_city.rs's and tirisfal_glades.rs's calls onto it.
  **Not applied**: `crates/world-core/src/world.rs` is not this dispatch's to edit, and a
  content-side approximation (crediting the dealer only by filtering) cannot express it — the fan-out
  happens inside the verb. Needs its own fail-first once the verb exists.
- Note: pre-existing, not introduced by F8's conversion — F8 only changed *which* player is passed
  (the dealer, per upstream), not how the credit propagates.
- Status 2026-08-02: **CONFIRMED and WIDENED — the report names two scripts; there are FOUR.** Grepping
  the oracle for `AreaExploredOrEventHappens` in the same two files:
  `stormwind_city.cpp:65` (quest 1640 Beat Bartleby) -> `stormwind_city.rs:76`;
  `stormwind_city.cpp:317` (1447 Missing Diplomat pt8) -> `stormwind_city.rs:178` — **not in the report**;
  `stormwind_city.cpp:493` (4185 The True Masters) -> `stormwind_city.rs:1393` — **not in the report**;
  `tirisfal_glades.cpp:145` (590 A Rogue's Deal) -> `tirisfal_glades.rs:156`.
  Note `stormwind_city.cpp:1177` genuinely IS `RewardPlayerAndGroupAtEventExplored` (6403 The Great
  Masquerade), so `stormwind_city.rs:1093` is CORRECT and must not be moved — the distinction is real
  and a blanket sweep would break it.
- Blocked: `ScriptCtx::complete_quest_event` (`world.rs:6134`) is the group fan-out, and the solo
  primitive `WorldTask::quest_explored` (`world.rs:55209`, already tagged
  `Player::AreaExploredOrEventHappens`) is private. Needs a `ScriptCtx::quest_explored` wrapper; the
  four call sites then move content-side.
- Scoping note for the eventual sweep: **66** `complete_quest_event` call sites exist crate-wide, so a
  full solo-vs-group audit is its own dispatch.
- Resolution: FIXED — `ScriptCtx::quest_explored` (`world.rs:6140`) wraps the private
  `WorldTask::quest_explored`, and **four** call sites moved off the group fan-out. The report named
  two; the other two were found by grepping the oracle for `AreaExploredOrEventHappens` in the same
  files. `stormwind_city.rs:1093` (quest 6403) was deliberately LEFT ALONE — `stormwind_city.cpp:1177`
  genuinely is `RewardPlayerAndGroupAtEventExplored`, so a blanket sweep would have broken it.
  RED: mutation-checked pin, `left: None / right: Some(true)`.
  The 66-site crate-wide audit was deliberately not widened — it is its own dispatch.

## F10: four health gates use `<=` where upstream writes `<`, and Eranikus' redemption evade is unported [severity: minor]
Filed 2026-08-03 by the `health_pct` scale sweep (`#F4`), which found these while checking every
comparison against the oracle. Deliberately NOT folded into that fix — it is a different class
(boundary operator, not scale), and mixing them would have made the sweep's red set unreadable.
- C++ / Rust, boundary mismatches — each differs only at the exact threshold, so a boss sitting on
  precisely 30%/10%/50% behaves differently from the reference:
  - `temple_of_ahnqiraj.rs:3703` `<= 0.30` vs `mob_anubisath_sentinel.cpp:213` `< 30.0f`
  - `temple_of_ahnqiraj.rs:3504` `<= 0.10` vs `mob_anubisath_sentinel.cpp:314` `< 10.0f`
  - `naxxramas.rs:3864` `<= 0.30` vs `naxxramas.cpp:1048` `< 30.0f`
  - `stratholme.rs:483` `hp * 2 <= max` vs `boss_baroness_anastari.cpp:203` `< 50.f`
- Missing behaviour: `moonglade.cpp:579` — Eranikus' `EnterEvadeMode` carries a
  `GetHealthPercent() < 20.0f` redemption arm with no port. The port's `health_check == 20` ladder step
  covers the yells, not the evade, so the encounter cannot resolve the way upstream's does.
- Reachability: AQ40 Anubisath Sentinels, Naxxramas, Stratholme, and the Eranikus world encounter.
- Owner slice: `crates/content/**`.
- Resolution: four of the five fixed; the fifth is **REFUTED** — this finding was wrong about it, and
  the correction matters more than the fix would have.
- **REFUTED: Stratholme's Baroness Anastari is already correct and was NOT changed.** This finding
  cited `boss_baroness_anastari.cpp:203`, which is `AnastariPossess::OnPeriodicTickEnd` — an
  `AuraScript` that removes only `SPELL_POSSESS`. Upstream has a SECOND, overlapping release check in
  `boss_baroness_anastariAI::UpdateAI` at `:108`:
  `if (pPlayer->GetHealth() <= pPlayer->GetMaxHealth() * .5f)` — `<=`, on the same 1000 ms cadence the
  port polls at, and it is the arm that removes all three auras, which is exactly what
  `release_possess` does. The union of upstream's two arms releases on exactly half, and the port's
  `hp * 2 <= max` is exactly equivalent (an integer below 2^24 times 0.5 is exact in f32; for odd
  `max` both reduce to `hp <= (max-1)/2`). Citing one of two overlapping arms is how this finding went
  wrong.
- Fixed, each confirmed against the oracle by reading both sides: Anubisath Sentinel enrage
  (`mob_anubisath_sentinel.cpp:213` `< 30.0f`), Anubisath Defender HP check (`:314` `< 10.0f`), and
  the Naxxramas Stoneskin Gargoyle (`naxxramas.cpp:1048` `< 30.0f`) — all three were `<=` in the port.
  `Unit.h:1339` is `(GetHealth() * 100.0f) / GetMaxHealth()` with no rounding, so the boundary is
  observable rather than academic.
- **This finding was also wrong about Eranikus, in the port's favour and then against it.** The
  redemption arm IS ported — inlined into the health ladder's 20% step, which is faithful because
  upstream reaches that arm only via `EnterEvadeMode()` from `case 20:`. So "covers the yells, not the
  evade" is incorrect. What was genuinely absent is the **entire `else` arm**: there was no `on_evade`
  at all.
- **And that absence was a live-server artifact, not a subtlety.** With no `on_evade`, a raid wiping on
  Eranikus above 20% fell through to the engine's default evade → `reset()`, which re-applies
  `UNIT_FLAG_IMMUNE_TO_PLAYER | _TO_NPC` and re-casts Dragon Hover (18430) — leaving a **permanently
  invulnerable hovering dragon over Nighthaven**, with seven Priestesses and Tyrande standing until
  corpse despawn. Upstream's `else` arm exists precisely to prevent this and says so in its own comment
  ("there may be a core issue related to the reached home function for summoned creatures"). Now ported
  as the force-despawn upstream specifies.
- Dead code woken, and load-bearing: `EranikusAi::reset` now early-returns while `event != 0`, because
  `evade_inner` (`world.rs:43118`) dispatches `on_evade` and then unconditionally fires
  `AiTrigger::Reset`, whereas upstream's override never chains to `CreatureAI::EnterEvadeMode` and so
  runs no `Reset()` on that arm. Without the guard the new redemption-from-evade arm would be wiped
  immediately. Same shape as Remulos' own escort-state guard. The three boundary flips woke nothing —
  they narrow a gate by one point.
- RED, at the threshold rather than around it: each test asserts 100% / T+1 / **exactly T** / T-1, so
  it pins the operator and not merely the direction — *"on exactly 30% upstream's `< 30.0f` is false —
  the sentinel fights on"*. Re-verified independently by mutation: flipping the sentinel gate back to
  `<=` fails that test alone. content 547 → 551 tests.
- Reachability, measured: 8 Anubisath Sentinel spawns, 5 Defender, 8 Stoneskin Gargoyle, 1 Anastari;
  Eranikus is summon-only (quest 8736 via Keeper Remulos, 1 spawn).
- Deliberately NOT done, named: three lines of upstream's redemption arm have no port because
  `ScriptCtx` lacks the verbs and `crates/world-core` was not in scope — `RemoveAllAurasOnEvade()`
  (his only relevant aura is already removed at fly-up), `LoadCreatureAddon(true)`, and
  `SetLootRecipient(nullptr)`. Remulos gets `stop_creature_combat` rather than a full evade, because
  `ScriptCtx` has no `evade_creature_home` and sending him home would drag him off the grove and break
  the outro he is about to speak. Both documented at the call site; filed as `#F11`.

## F11: three `ScriptCtx` verbs are missing, so Eranikus' redemption evade is incomplete [severity: minor]
Filed 2026-08-03 while porting `#F10`'s Eranikus arm. Named rather than half-built — each needs a
shared `crates/world-core` addition that was outside that batch's file set.
- C++: `boss_eranikusAI::EnterEvadeMode` (`moonglade.cpp:581-585`) calls `RemoveAllAurasOnEvade()`,
  `LoadCreatureAddon(true)` and `SetLootRecipient(nullptr)` on the redemption arm, and
  `remulos->AI()->EnterEvadeMode()` at `:592`.
- Rust: `ScriptCtx` has no `remove_all_auras`, no `clear_loot_recipient`, no creature-addon reload, and
  no `evade_creature_home` (that verb exists only on `GoSpawnCtx`, `world.rs:2661`). The port does
  what it can: Remulos gets `stop_creature_combat` instead of a full evade — deliberately, since
  sending him home would drag him off the grove and break the outro he is about to speak.
- Difference: a redeemed Eranikus keeps his loot recipient (so he can drop loot where upstream clears
  it) and skips the addon reload. The aura call is inert today — his only relevant aura, Dragon Hover
  18430, is already removed at fly-up — but the verb's absence is the reason it cannot be ported
  faithfully.
- Suggested fix: add `ScriptCtx::remove_all_auras`, `ScriptCtx::clear_loot_recipient` and
  `ScriptCtx::evade_creature_home` in `crates/world-core/src/world.rs`, then complete the arm.
- Owner slice: `crates/world-core/src/world.rs` + `crates/content/src/kalimdor/moonglade.rs`.
- Resolution: fixed — and **one of this finding's premises was mine and was wrong.**
  `ScriptCtx::evade_creature_home` landed and Remulos is sent home properly. The claim that doing so
  "would drag him off the grove and break the outro" rested on reading
  `HomeMovementGenerator::_setTargetLocation` as using `GetRespawnCoord`. It uses
  `owner.GetCombatStartPosition(pos)` — **where the creature engaged** — and only falls back to the
  respawn point when that is empty. The port models the same thing (`melee.state[..].leash.home` is
  documented as "where the creature engaged"), so although Remulos' `vanilla.creature` spawn is 350
  yards from the Nighthaven fight, he returns to the grove either way.
- That change exposed a real second bug: `RemulosAi::reset` was unguarded where upstream wraps the
  whole of `npc_keeper_remulosAI::Reset()` in `if (!HasEscortState(STATE_ESCORT_ESCORTING))`. Evading
  mid-event would have dropped the Eranikus guid and the outro ladder. Guarded with `ctx.is_escorting()`
  — without it, "add the verb properly" would have shipped a broken outro.
- **`LoadCreatureAddon(true)` is provably inert here, measured rather than assumed:** neither 15491 nor
  15628 has a `creature_template_addon` row and he is a temp summon with no `creature_addon` row, so
  `GetCreatureAddon()` returns null and the call returns `false`. No verb added; recorded in the code.
- **`SetLootRecipient(nullptr)` was refused, but the stated reason was WRONG — corrected 2026-08-03.**
  The refusal claimed `grep loot_recipient|tapped` returns nothing and the port has no loot-tagging
  subsystem. **It has one**: `Creature.tapper: Option<ObjectGuid>` (`entities.rs:1108`), tagged
  `upstream: m_lootRecipient`, set on first damage (`world.rs:45521`), cleared on respawn (`:23817`),
  and gating loot, XP, reputation and quest credit in `grant_kill_rewards` (`:44790`). The grep missed
  it because this port names it `tapper`. So the verb was implementable — it is `creature.tapper = None`
  — and "it would have had an empty body" does not hold.
  **The honest reason to skip it here is narrower and still stands:** the clear is unreachable on this
  arm, because Eranikus morphs to 15628 and never dies.
  Checking the claim surfaced a real gap, now filed as `#F12`: upstream's `SetLootRecipient` also calls
  `ForceValuesUpdateAtIndex(UNIT_DYNAMIC_FLAGS)` — *"needed to be sure tapping status is updated"* — and
  this port publishes a creature's `dynamic_flags` only from the static `creature_template` value, with
  no tapper assignment touching it.
- **The engine-wide half landed and it is the load-bearing part.** `evade_inner` never removed auras at
  all; it now runs the `IsSpellRemovedOnEvade` predicate sweep. **Every creature evade in the game now
  sheds auras.** Measured: 262 distinct spell ids appear across `creature_addon` +
  `creature_template_addon`, 94 are on the reference's hand-kept list, and **160 would be stripped**.
  That is why the sweep is paired with `apply_addon_auras` at `fire_reached_home` — upstream does the
  same (`HomeMovementGenerator<Creature>::Finalize` calls `LoadCreatureAddon(true)` before
  `TriggerHomeEvents()`). **Without that pairing the 160 addon auras would be lost permanently on the
  first evade** — a regression this finding did not mention and its suggested fix would have shipped.
- Pets are exempt and guardians are not, verified against `CreatureAISelector.cpp:52-60`: a controlled
  pet or a charmed non-tempspawn gets `PetAI`, whose `EnterEvadeMode` only `CombatStop`s
  (`CanHandleCharm()` is never overridden anywhere in classic, so its `CreatureAI` arm is dead code
  upstream). Guardians get `GuardianAI` and totems `TotemAI`, both of which chain through. Named
  narrowing: a *possessed temporary summon* is swept upstream via the selector's `!IsTemporarySummon()`,
  and `sim.controlled` does not record that distinction, so it stays exempt here — documented at the
  call site rather than guessed at.

## F12: tapping never reaches the client — `UNIT_DYNAMIC_FLAGS` is published from the template only [severity: minor]
Filed 2026-08-03 while correcting `#F11`'s refusal reason. The port HAS loot tagging; what it does not
have is the client-side publication of it.
- C++: `Creature::SetLootRecipient` (`Creature.cpp:1195`) sets `m_lootRecipientGuid` /
  `m_lootGroupRecipientId` and calls `ForceValuesUpdateAtIndex(UNIT_DYNAMIC_FLAGS)` on both the set and
  the clear, with the comment *"needed to be sure tapping status is updated"*. The dynamic-flag word
  carries the tapped and lootable bits the client renders.
- Rust: the tapper itself is ported and correct — `Creature.tapper` (`entities.rs:1108`), assigned at
  `world.rs:45521`, cleared at `:23817`, consumed by `grant_kill_rewards` (`:44790`). But
  `dynamic_flags` (`entities.rs:990`) is only ever the static `creature_template.dynamicflags`, emitted
  at `update/object_create.rs:382` and `update/field_updates.rs:294`. **No tapper assignment updates
  it**, verified by grep.
- Difference: server-side loot rights are correct, but a client is never told. A mob another player
  tapped does not show as tapped, and a corpse the viewer may loot is not marked lootable — so the
  visual cue for both is absent while the underlying rights work.
- Suggested fix: recompute the creature's dynamic-flag word when `tapper` changes and on death, and
  push it as a field update — the same shape `refresh_cc_state` uses for `unit_flags`.
- Reachability: every tapped creature, i.e. essentially all combat.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/entities.rs`.
- Resolution: fixed — **and three of this finding's claims were wrong, all of them mine, and the first
  is the same mistake that produced the finding in the first place.**
  (1) *"`dynamic_flags` is only ever the static `creature_template.dynamicflags` … verified by grep"* —
  FALSE. `stored_dynamic_flags` (`world.rs:65760` at the parent commit) already layered
  `UNIT_DYNFLAG_LOOTABLE` from live loot and `UNIT_DYNFLAG_DEAD` from Feign Death, and
  `observed_dynamic_flags` already masked `UNIT_DYNFLAG_TRACK_UNIT` **per observer** through a full
  broadcast loop. My grep covered `update.rs` and `update/*.rs` and never looked in `world.rs`.
  Genuinely absent were only `UNIT_DYNFLAG_TAPPED` (0x0004, never set anywhere) and the alive/dead
  lootable derivation.
  (2) *"a corpse the viewer may loot is not marked lootable"* — **backwards.** The port marked every
  corpse holding loot as lootable for EVERY nearby viewer, and — because `pickpocket()` inserts into
  `loot_state.loot` on a live creature — for pickpocketed LIVE mobs too. Upstream's alive arm clears
  `LOOTABLE` unconditionally and its dead arm gates on `m_loot->CanLoot(target)`.
  (3) The suggested fix, *"push it as a field update — the same shape `refresh_cc_state` uses"*, would
  have been wrong: `refresh_cc_state` builds ONE body and broadcasts identical bytes to every observer,
  so it would have greyed the mob for **the tapper too**. `UNIT_DYNAMIC_FLAGS` is derived per target
  inside `BuildValuesUpdate`; the correct shape was the existing per-observer `broadcast_dynamic_flags`
  loop. And *"and on death"* is not upstream — it forces at `SetLootRecipient` (set and clear) and at
  `Loot::ForceLootAnimationClientUpdate`, which is exactly where the two new forces went.
- Ported: `TapView` + `observed_dynamic_flags`, `tap_view` / `is_tapped_by` /
  `observed_dynamic_flags_for`, and `loot_state::can_loot` as a faithful `Loot::CanLoot` +
  `GetLootStatusFor`. The respawn clear moved out of the `if loot.remove(..).is_some()` arm to match
  `SetDeathState(JUST_ALIVED)`'s unconditional `SetLootRecipient(nullptr)`.
- **Dead code woken, and it is broad:** for **10,383 of 10,384 templates and 66,435 of 66,436 spawns**
  the dynamic-flags field has only ever carried the constant `0` — exactly one template
  (10668 "Beaten Corpse", one spawn) has a non-zero `dynamicflags`. It now carries live per-observer
  content on every creature in the game. Two consequences to watch: a pickpocketed LIVE mob no longer
  sparkles (correct — upstream clears it on the alive arm), and the sight-gain path emits one extra
  `SMSG_UPDATE_OBJECT` per newly-visible creature whose per-observer word differs from the stored one.
  49,879 of 66,436 spawns (75.1%) carry loot; 19,001 are pickpocketable.
- A first RED here passed under the deleted arm because it asserted on
  `sent_opcodes(..).contains(&SMSG_UPDATE_OBJECT)` and the same damage pushes a health update. Rewritten
  to decode `UpdateUnit::unit_dynamic_flags()` off the packets — worth recording, because that is a
  vacuous-assertion shape no fixture default causes.
- Four upstream bugs replicated and documented at the code, including `Creature::IsTappedBy`'s
  `return false` tail — an in-combat creature with no loot recipient reads untapped for everyone, so
  the tint goes out set to the whole zone.
- Resolution: the `Creature::IsTappedBy` tail is no longer mirrored. The `TapView` field is now
  `tapped_by_other` (`HasLootRecipient && !IsTappedBy`), so an untapped creature in combat is grey
  to no one. Upstream bug filed as U142 in `docs/porting/UPSTREAM_BUGS.md`; fixed in 497e445a.

# Acknowledged divergences
- Wildhammer Falstad lookup: upstream pulls Falstad from `world_eastern_kingdoms`
  single-creature storage; the port uses `nearest_creature(5635, 200yd)`. Falstad is a
  fixed Wildhammer Keep spawn and the reader is at the keep — equivalent. Documented at
  hinterlands.rs:308-318.
- Mouth zone-start runs on spawn (reset) rather than on an `EVENT_..._ZONE_START`
  AI event; the zone-event toggle + stop sequence live in the orchestrator. Verified: the
  stop sequence is implemented at crates/world-core/src/world.rs:4418-4437 with the
  correct closing texts [13165, 13164, 13163] (= upstream `..._ATTACK_ENDS_{1,2,3}`),
  storm→rain clear, and despawn.
- Aquementas reward is item-count-only (Book of Aquor x1 / Silvery Claws x11 / Irontree
  Heart x1 / not-already-holding Silver Totem). Upstream `SendItem` has NO quest-2954
  state check — the brief's "quest 2954 state" gate does not exist in the oracle, so its
  absence in the port is correct, not a miss.


# Deferred (tracked)
None in slice.

# Ledger & tag discrepancies
- Brief vs reality: quest 2954's title is "The Stone Watcher" (DB-confirmed), not "The
  Eastern Pillar" as the dispatch brief stated; immaterial since neither the oracle nor
  the port reads quest state.
- The Wildhammer port's doc note already corrects an earlier brief's bogus "11992"
  Falstad entry to the real 5635 (DB-confirmed) — good provenance hygiene, noted here for
  completeness.

# Out of scope
None.

# Coverage
- C++ symbols in slice: `mob_aquementasAI` (Reset/SendItem/Aggro/UpdateAI),
  `ProcessEventId_WildhammerMessage`, `GammeritaTurtleCamera::OnCheckCast`, `MouthAI`,
  `MinionspawnerAI` + `UncommonMinionspawner`, `NecroticShard` wave/JustDied. All mapped
  via `upstream:` tags + name search; all read against source.
- Constants opened in CPP_ROOT and matched by VALUE: spells 13586/15089 (aquementas),
  28234 SPELL_MINION_SPAWN_IN, factions 35/91, item 11522/11169/11172/11173, yell
  -1000168; AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS = 0x00800000 (SpellDefines.h:385);
  NPC 5635/7977; Mouth BCT 13121/13125/13126/13124/13122/13123 + stop 13165/13164/13163;
  NPC 16136/16172/16230/16141/16298/16299/14697/16380/16379; spawner 16306/16336/16338;
  trap GO 181111/181155/181156. All matched.
- DB checks (vanilla schema): creature_template 9453 faction=91 (confirmed; Reset
  overrides to 35); quest_template 2954 present; creature_template 16995 present with 6
  live `creature` spawns; spawner NPCs 16306/16336/16338 present in template but ZERO
  `creature` spawns (data-block confirmed); trap GOs 181111/181155/181156 absent from
  gameobject_template (data-block confirmed); script_texts AND dbscript_string row −27
  absent (Wildhammer yell data-block confirmed honest); broadcast_text 13121-13126 all
  present (Mouth yells will display); Falstad 5635 + Gammerita 7977 templates present.
- Delegated (wow_srp/gtker): none.
- Tests run: none in scope (content AI, no wire layout); golden tests n/a.
