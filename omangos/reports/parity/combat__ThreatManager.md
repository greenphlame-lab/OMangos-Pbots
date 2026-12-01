---
area: threat (ThreatManager)
slice: ThreatManager.cpp + HostileRefManager.cpp — accumulation, 1.1x/1.3x tank-swap, heal/cast assist threat, getHostileTarget, taunt, list ordering
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-14
---

# Summary
The implemented threat surface (the partial-port note's claim: per-creature lists, 1:1
damage threat, 0.5x heal assist, the 110%/130% victim-switch rule, taunt) is present and
broadly faithful: `add_threat` (world.rs:19927), `apply_spell_threat` (:19956),
`threat_assist` (:19985), `select_threat_targets` (:20012), and the EFFECT_ATTACK_ME taunt
arm (:13586). The 1.1x melee / 1.3x ranged exceed rule and the dead-player victim filter
match `ThreatContainer::selectNextVictim`. The model is a deliberate, much-reduced
translation: a flat `HashMap<creature, HashMap<unit, f32>>` instead of the dual
online/offline `ThreatContainer`s with `HostileReference` status machinery. Within what the
note claims, two behavioral divergences stand out: (1) ALL threat is player-only — both the
producer (`add_threat` requires `attacker.is_player()`) and the consumer
(`select_threat_targets` only considers `Entity::Player` candidates) drop pets, guardians,
totems, and charmed creatures that the C++ tracks as haters; (2) the heal-assist split omits
the spell threat multiplier and the crowd-control / CanAttack foe filter. There are no
threat-specific unit tests. Nothing here is a wire/constant mismatch.

# Findings

## F1: Threat is player-only on both the producer and consumer sides [severity: major]
- C++: ThreatManager.cpp:446-490 (`ThreatManager::addThreat`/`addThreatDirectly`) and
  ThreatContainer::selectNextVictim:331-424 — any `Unit` (creature pet, guardian, totem,
  charmed mob, another creature) can be added to a creature's list and selected as victim;
  `addThreatDirectly` even auto-adds the pet's *owner* (`victim->GetMaster()`) to the list.
- Rust: world.rs:19932 `add_threat` early-returns unless `attacker.is_player()`;
  world.rs:20036-20039 `select_threat_targets` only treats `Entity::Player` candidates as
  alive victims. `clear_threat_for` and `threat_list_size` operate on whatever is stored,
  but nothing non-player is ever stored.
- Difference: a creature attacked solely by a player's pet, a guardian (e.g. the felwood
  kitten companion the memory note ships), a totem, or another (charmed/hostile) creature
  accrues zero threat and will never select it as a victim. Concrete case: hunter pet or
  warlock guardian tanking — the mob ignores the pet entirely. Also the pet-owner aggro
  propagation (`victim->GetMaster()` add) is absent, so attacking a hostile pet does not put
  its owner on the mob's list.
- Suggested fix: store threat for any hostile `Unit` and consider creatures as victim
  candidates in `select_threat_targets` (mirroring the alive/attackable check), and add the
  master-aggro propagation from `addThreatDirectly`.
- Resolution: done for every case this finding's `- Difference:` paragraph names, and for the
  master-aggro sub-part (`f659a79` + the 2026-06-14 follow-up); re-verified 2026-08-02.
  PRODUCER: `add_threat` (`crates/world-core/src/world/threat_state.rs:65-118`) no longer tests
  `attacker.is_player()`; the gate is now
  `if creature == attacker || !world.controlling_player(attacker).is_player() { return; }`
  (`threat_state.rs:76`), so a hunter pet, a warlock guardian, a totem and a charmed creature all
  generate threat under their own guid.
  CONSUMER: the candidate filter in `select_threat_targets`
  (`threat_state.rs:481-490`) accepts `Some(Entity::Creature(c)) => c.health > 0 &&
  world.controlling_player(candidate).is_player()`, so those same units are victim-selectable, and
  the melee window uses `combined_melee_reach` rather than a flat 5 yd.
  MASTER AGGRO: `add_threat` detects a first-time reference (`was_new`) and, when
  `controlling_player(attacker) != attacker` and the owner is a living player, inserts the owner at
  0.0 threat on the same creature (`threat_state.rs:99-116`) — the port of `addThreatDirectly`'s
  `addThreat(victim_owner, 0.0f)`.
  RESIDUAL, deliberately narrower than the suggested fix and documented in the code at
  `threat_state.rs:74-75` ("any owned `Unit` enters the list; arbitrary creatures do not"): an
  NPC-vs-NPC attacker still generates no threat, where upstream's `ThreatManager` takes any `Unit`.
  That arm is not part of this finding's concrete case, so it is filed separately as F4 rather than
  held inside this bullet.

## F2: Heal-assist threat drops the spell threat multiplier and the foe-eligibility filter [severity: minor]
- C++: Unit.cpp:7240 / Spell.cpp:1253 etc. pass `float(gain) * 0.5f *
  GetSpellThreatMultiplier(spellInfo)`; HostileRefManager.cpp:39-67 `threatAssist` builds
  `validRefs` excluding crowd-controlled foes, the victim itself, and foes that cannot
  `CanAttack(victim)`, then divides by that count (or by 1 for `singleTarget`).
- Rust: world.rs:20002 `share = heal * 0.5 / foes.len()`, where `foes` is every creature in
  `combat` whose `target == healed`. No `GetSpellThreatMultiplier`, no CC/CanAttack filter,
  no single-target path.
- Difference: heal threat from spells with a non-1.0 `spell_threat` multiplier is wrong, and
  the per-foe share is computed over a possibly-larger denominator (CC'd mobs counted),
  diluting threat below the C++ value. Magnitude is small for ordinary heals (multiplier 1.0,
  CC rare in the ported content).
- Suggested fix: multiply by `spell_store.threat_mod(spell).multiplier` and exclude
  crowd-controlled / un-attackable foes from the split denominator.
- Resolution: done as suggested (2026-06-14), re-verified 2026-08-02. `threat_assist`
  (`crates/world-core/src/world/threat_state.rs:265-302`) gained a `spell_id` argument and now
  computes `let share = heal * 0.5 * multiplier / to_f32_count(foes.len());`
  (`threat_state.rs:298`), where `multiplier` is
  `world.sim.spell_store.threat_mod(spell_id).map_or(1.0, |modifier| modifier.multiplier)`
  (`threat_state.rs:293-297`) — the `spell_threat` row, defaulting to 1.0, i.e.
  `GetSpellThreatMultiplier`. The crowd-controlled exclusion is applied to the SAME `foes` vector
  that forms the denominator (`.filter(|attacker| !world.sim.aura.crowd_controlled(*attacker))`,
  `threat_state.rs:287`), so a sheeped mob neither takes a share nor dilutes the others'. The
  "un-attackable foes" half of the suggested fix is satisfied by construction rather than by a
  second test: `foes` is built from units whose `melee.state.target == healed`, and a unit currently
  meleeing the healed target is by definition one that can attack it — which also excludes the
  victim itself. STILL UNMODELLED, stated for the next reader: the `NO_THREAT` /
  `NO_HELPFUL_THREAT` spell-attribute skips and `threatAssist`'s `singleTarget` path (no ported heal
  carries those attributes).

## F3: Invented clamp on the additive threat modifier [severity: minor]
- C++: ThreatCalcHelper::CalcThreat:55 → Unit::ApplyTotalThreatModifier (Unit.cpp:8962) is a
  pure multiplicative `threat * m_threatModifier[school]` with no clamp.
- Rust: world.rs:19941 clamps the summed percent to `[-100, 400]` before applying.
- Difference: behavior-preserving for every stance/talent in the ported set (Defensive
  Stance +30%, Feint/Subtlety reductions all fall inside the window), but a >400% or <-100%
  aggregate would be silently bounded where the C++ would not. No current spell reaches it.
- Suggested fix: drop the clamp (or document it as a defensive bound) once threat-mod auras
  beyond the current set are ported.
- Resolution: dropped (2026-06-14), re-verified 2026-08-02. `add_threat` now computes
  `let scaled = amount * to_f32_mod((100 + percent).max(0)) / 100.0;`
  (`crates/world-core/src/world/threat_state.rs:91`) — the invented `[-100, 400]` window is gone and
  there is NO upper bound. The remaining `.max(0)` floor is not the old clamp and is explained at
  `threat_state.rs:88-90`: upstream multiplies a product of non-negative `(1 + pct/100)` factors,
  while this port sums percents additively, so the floor is what stops stacked reductions from
  INVERTING threat — a shape difference, not a magnitude cap. `percent` itself comes from
  `modifier_total_masked(attacker, MOD_THREAT, ALL_SCHOOLS)` where `MOD_THREAT = 10` and
  `ALL_SCHOOLS = 0x7F` (`threat_state.rs:71-73`), both by number.

## F4: threat is player-CONTROLLED-only; an NPC-vs-NPC attacker still generates none [severity: minor]
Split out of F1 on 2026-08-02: F1's producer/consumer widening landed for owned units, but the
"another (charmed/hostile) creature" clause of its `- Difference:` paragraph did not, and the code
records that as a deliberate narrowing rather than an oversight.
- C++: ThreatManager.cpp:446-490 (`addThreat` / `addThreatDirectly`) takes any `Unit` as the hater;
  nothing there restricts the attacker to a player or a player-owned unit. `selectNextVictim`
  (:331-424) likewise selects among all references.
- Rust: `add_threat` (`crates/world-core/src/world/threat_state.rs:76`) returns early unless
  `world.controlling_player(attacker).is_player()`, and the victim-candidate filter
  (`threat_state.rs:483-486`) admits a creature candidate only under the same test. The comment at
  `threat_state.rs:74-75` states the scope out loud: "any owned `Unit` enters the list; arbitrary
  creatures do not."
- Difference: a creature attacked by another NPC accrues no threat and will never switch victim by
  threat — it holds whatever target `begin_attack` gave it. Content scripts do drive NPC-vs-NPC
  combat through `ScriptCtx::start_attack` (`crates/world-core/src/world.rs:1595` and `:4124`), so
  the path is live; what is NOT measured here is how many 1.12 encounters depend on an NPC
  RE-TARGETING by threat rather than holding its scripted target, which is the only observable this
  arm changes.
- Suggested fix: either drop the `controlling_player` test on both sides and let any living unit
  hold a reference (matching upstream), or promote the current scope to a logged intentional
  divergence in M4I_AUDIT.md — it is presently only a code comment.
- Resolution: FIXED — and the naive fix would have shipped a regression, so the shape matters.
  `ThreatManager::addThreat` (`ThreatManager.cpp:446-468`) refuses only on self-threat, a GM hater,
  and either party being dead; there is no player-control gate under any name. `CalcThreat`
  (`:34-57`) gates on the HOLDER being a player, and the holder-side restriction lives one level up in
  `Unit::AddThreat` (`Unit.cpp:8977-8985`) as `CanHaveThreatList()`. The damage producer confirms it:
  `Unit.cpp:1226` fires for any dealer, and `SpawnGroup.cpp:537` / `CreatureLinkingMgr.cpp:487,567`
  explicitly cross-threat two NPCs.
  So the hater gate was deleted from the producer (`threat_state.rs:84-98`) and from the
  victim-candidate filter (`:495-505`) — but upstream's holder gate was moved IN at the same time.
  Deleting the hater gate alone opens a hole that never existed: today an NPC hitting a player's pet
  is blocked by the hater gate, so pets hold no threat list; without the holder gate every mob beating
  on a hunter or warlock pet would give that pet a threat list and `select_threat_targets` would start
  re-picking its victim out from under its owner. `Unit::CanHaveThreatList` (`Unit.cpp:8944-8951`)
  forbids exactly that.
  Corroboration that the gate was already a live problem: `world.rs:3556-3566` seeds a summon's threat
  by writing the table directly, commented "not the player-gated generation path" — a workaround
  someone had already written around this bug. The creature-linking and spawn-group aggro
  propagation ports (`world.rs:18670`, `:30880`, `:30993`) were silently dropping their entire effect
  whenever the enemy was an NPC.
- Evidence: TWO red transcripts. `an_npc_attacker_lands_on_another_npcs_threat_list` and
  `a_creature_switches_to_a_higher_threat_npc_victim` failed against the unfixed code; then
  `a_totem_never_holds_a_threat_list` and `a_dead_attacker_adds_no_threat` were captured red against
  the NAIVE fix specifically, because a regression guard with no red is not a guard.
- Reachability: the report itself recorded the observable as UNMEASURED, and that stands — the
  behaviour is real but no symptom was demonstrated. NPC-vs-NPC combat reaches this through content
  scripts (`ScriptCtx::start_attack`) and the three aggro-propagation sites above. The observable is
  that an escort NPC or guard now holds the mob it is tanking instead of losing it the moment a
  player connects.
- Bot hazard, checked before landing rather than after: the exposure is narrower than it looks
  because the holder gate closes the only path touching bot-owned units. Of the five consumers of the
  threat table, only `engine/bt/threat.rs:16-23` reads the whole list, and an NPC topping it makes the
  bot correctly skip its threat dump — failing safe. The other four key on a specific tank or self
  handle, so NPC entries are invisible to them, and `crates/playerbot/src/encounters/` does not read
  the table at all. One surface is on the record: `ScriptCtx::random_attacker` and friends walk the
  table keys, so a "random unit on my threat list" ability can now land on a friendly NPC — upstream's
  `SelectAttackingTarget(ATTACKING_TARGET_RANDOM)` walks the same unfiltered list, and calls that must
  exclude NPCs already use the separate `player_attackers_of` port. Bug-for-bug, not new breakage.
- Resolution: not an upstream bug, so no code changed. An NPC on a creature's threat list is an enemy
  that creature is fighting (an escort or a guard tanking it), so a random pick over the list may
  rightly land on it; "friendly" means friendly to players, not to the caster. Abilities that must
  hit players already select through `player_attackers_of`, as upstream's do through their own
  player filters.

## F5: `can_have_threat_list` diverges from `Unit::CanHaveThreatList` on guardians and critters [severity: minor]
Filed 2026-08-02 while fixing `#F4`, which MOVED this predicate onto the producer path and so made
its accuracy load-bearing. It was previously masked: the player-control gate `#F4` removed was
blocking the paths where the difference shows.
- C++: `Entities/Unit.cpp:8944-8951` `Unit::CanHaveThreatList` returns **true** for a
  `GUARDIAN_PET`, and says nothing about critters.
- Rust: `crates/world-core/src/world/threat_state.rs:52-62` excludes every guardian via
  `sim.guardian_owner`, and additionally excludes critters.
- Difference: a guardian (a totem's or a scripted summon's, as distinct from a player-controlled pet)
  cannot hold a threat list here where upstream lets it. The delta is confined to a PvP corner today
  — a player attacking another player's guardian — and is unchanged from pre-`#F4` behaviour in PvE,
  because the hater gate was blocking those paths anyway. It becomes reachable as more NPC-vs-NPC
  combat routes through the producer.
- Reachability: NOT measured.
- Suggested fix: align the predicate with `CanHaveThreatList` arm for arm, checking the pet-type
  constants BY NUMBER. Deliberately not done alongside `#F4`: growing a second divergent copy of the
  predicate, or widening it in the same commit as the gate move, would have made the `#F4` regression
  guards ambiguous about what they were pinning.
- Owner slice: `crates/world-core/src/world/threat_state.rs`.
- Resolution: FIXED — **and the fix as filed would have been a bug.** The finding said to drop the
  `guardian_owner` term. Verification found that `sim.guardian_owner` is NOT upstream's `GUARDIAN_PET`
  set: `MapState::summon_critter` (`world.rs:33327`, the port of `EffectSummonCritter` -> upstream's
  `new Pet(MINI_PET)`) files vanity companions in the SAME map, so dropping the term also promotes
  every `MINI_PET`, which upstream refuses.
  The obvious discriminator was measured and REFUTED: of the 92 creature entries summoned by effect
  97, 79 are `CREATURE_TYPE_BEAST` (1), 8 humanoid, 3 unspecified, 1 dragonkin — **zero are critters
  (type 8)**. The single critter-typed summon in the whole DB is `Distract Test` (9658), summoned by
  effect 42, i.e. an actual guardian. An `is_critter()` test would therefore exclude a real guardian
  and catch no companion at all — strictly worse than including them.
  The wide arm was landed and both model limits recorded in the doc comment rather than a
  discriminator invented. `threat_state.rs:69-80` now follows upstream's arms in order (dead -> false;
  totem -> false; `player_controller_of(unit).is_none()`, which is exactly `IsPet() && PLAYER_CONTROLLED`
  plus `GetCharmerGuid().IsPlayer()`, and contains no guardian arm), matching `Unit.cpp:8933-8957`.
  `PetType` checked by number (`Entities/Pet.h:28-35`): SUMMON_PET 0, HUNTER_PET 1, GUARDIAN_PET 2,
  MINI_PET 3. There is no critter arm anywhere in the upstream function — both halves of the finding hold.
- Evidence: RED on `a_guardian_holds_a_threat_list` (`left: None, right: Some(50.0)`) and
  `a_wild_critter_holds_a_threat_list`. Then a SECOND red captured against the NAIVE fix (dropping the
  whole player-control term) on `a_player_controlled_pet_never_holds_a_threat_list` — the same
  discipline `#F4`'s guards used, because a regression guard with no red is not a guard. Note the
  pre-existing `a_totem_never_holds_a_threat_list` passes before AND after and even under the naive
  fix, which is precisely why the pet guard was added as the real canary.
- Reachability, MEASURED (this finding was filed with it explicitly unmeasured): 194 distinct creature
  entries are summoned by effects 42/28/112, and 187 carry no immune/unselectable flag, so they are
  attackable — Infernal (89), Doomguard (11859), Corrupted Infernal (14668), Earth Elemental (329),
  Fire Elemental (575), Treant Ally (5806). 54 creature templates cast a guardian summon across 318
  world spawns, so this is NPC-side reachable and not merely a PvP corner. 1,487 of 21,812 characters
  know a guardian-summoning spell (1,407 via the engineering dragonlings and Battle Chicken; 95
  warlocks know Inferno). Critters: 99 templates, 3,627 world spawns.
- Bot hazard, checked before landing: `tick_pulling_aggro` (`engine/bt/threat.rs:16-25`) previously got
  `None` for a guardian, so the whole `IsTank.not() -> InCombat -> PullingAggro -> ThreatDump` chain was
  DEAD against guardians. A non-tank bot fighting an enemy Infernal or elemental can now fire its
  threat dump — Fade / Feign Death / Vanish / Soulshatter — upstream-faithful in direction, but a live
  path that was previously unreachable and which burns a real cooldown. `aoe_threat_pct` and
  `tick_high_threat` also now read non-zero where they read a flat 0. `tick_tank_pickup` is unaffected
  (keys on `unit_current_target`), and `crates/playerbot/src/encounters/` does not read the table.

## F6: `add_threat` has no Game Master check [severity: minor]
Filed 2026-08-02 alongside `#F5`. Orthogonal to `#F4` — GM players passed the old player-control gate
too, so this is pre-existing rather than introduced.
- C++: `Combat/ThreatManager.cpp:458` — `addThreat` returns early when the hater is a player with
  `IsGameMaster()` set, so a GM cannot accrue threat on anything.
- Rust: the threat path never consults GM state. `MapState::is_gamemaster` already exists
  (`crates/world-core/src/world.rs:2745`), so the data is available.
- Difference: a GM who damages a creature lands on its threat list and can be retargeted, where
  upstream keeps them off it entirely.
- Reachability: GM sessions only — low by definition, but trivially reachable by any GM testing on a
  live server, which is exactly when it is most annoying.
- Suggested fix: add the GM arm to `add_threat` beside the existing self/dead refusals.
- Owner slice: `crates/world-core/src/world/threat_state.rs`.
- Resolution: FIXED — `threat_state.rs:108-113`, placed in upstream's order (after the self/holder
  checks, before the alive check) per `ThreatManager.cpp:456-458`, where the arm carries the comment
  `// not to GM` and `victim` is the HATER.
  **Correction to this finding's own text, which I wrote and got wrong**: `MapState::is_gamemaster`
  does NOT exist. `world.rs:2745` is `ScriptCtx::is_gamemaster` (the `impl ScriptCtx` opens at
  `world.rs:2448`) and `world.rs:1944` is `EventCtx`'s; both read `self.task.sim.gm.mode`. From
  `MapState` the established idiom is the direct crate-internal field read (`world.rs:27744`, `:29387`,
  `:38766`, `:55373`), which is what was used — so no duplication and no `world.rs` edit was needed.
- Evidence: RED on `a_gamemaster_generates_no_threat` (`left: Some(50.0), right: None`). The test also
  pins a non-GM player still building threat, so the arm cannot silently widen.
- Reachability, MEASURED: 27 of 2,628 accounts carry `security_level = 3`, and 3 of 21,812 characters
  belong to a GM account. GM mode is the runtime `.gm on` toggle, so at most 3 characters can ever
  reach the arm. Fixed regardless — reachability sets priority, never existence.

## F7: an NPC-summoned totem cannot hold a threat list, where upstream lets it [severity: minor]
Filed 2026-08-02 while fixing `#F5`. The THIRD divergence in the same predicate, deliberately not
folded in — narrowing the totem arm would change what `#F4`'s `a_totem_never_holds_a_threat_list`
guard covers, and that guard is load-bearing.
- C++: `Entities/Unit.cpp:8945` refuses a totem ONLY when it carries `UNIT_FLAG_PLAYER_CONTROLLED`.
  `EffectSummonTotem` (`SpellEffects.cpp:4555`) copies that flag from the caster — so a totem summoned
  by an NPC does NOT carry it and DOES keep a threat list upstream.
- Rust: `crates/world-core/src/world/threat_state.rs` refuses every totem unconditionally, via a
  totem-slot occupancy test that has no player-controlled term.
- Difference: an NPC-summoned totem is invisible to threat where upstream tracks it.
- Reachability, measured 2026-08-02: **32 creature templates summon a totem, across 227 world spawns.**
  Behaviourally near-inert today — `TotemAI::UpdateAI` picks the nearest attackable unit and never
  reads a threat reference — so the observable is close to nil, but the predicate is wrong.
- Suggested fix: gate the totem arm on the player-controlled flag rather than on totem-ness, and
  re-express `a_totem_never_holds_a_threat_list` as a PLAYER-totem guard so it still pins `#F4`'s
  regression.
- Owner slice: `crates/world-core/src/world/threat_state.rs`.
- Resolution: FIXED — the totem arm is now `is_totem && UNIT_FLAG_PLAYER_CONTROLLED` (`Unit.cpp:8941`),
  and `finish_temp_summon` copies that flag from the owner exactly as `EffectSummonTotem` does
  (`SpellEffects.cpp:4555`). **Without the copy the new predicate would have let EVERY totem hold a
  list** — the fix needed both halves or it was worse than the bug.
  The `#F4` regression guard is re-expressed as `only_a_player_controlled_totem_is_refused_a_threat_list`,
  so it still pins the player half it was written for.
  RED: dropping the flag term fails the NPC-totem assertion.

## F8: `MINI_PET` has no identity in the model, so companions are indistinguishable from guardians [severity: minor]
Filed 2026-08-02 while fixing `#F5`, which had to land a deliberately wide predicate because of this.
- C++: `EffectSummonCritter` constructs `new Pet(MINI_PET)` (`Entities/Pet.h:28-35`, MINI_PET = 3), a
  distinct pet type. `Unit::CanHaveThreatList` refuses it; `Player::GetMiniPet` finds it by type.
- Rust: `MapState::summon_critter` (`world.rs:33327`) files companions in `sim.guardian_owner`, the
  same map as real guardians, and `player_mini_pet_entry` (`world.rs:34859`) identifies a companion as
  "an owner's guardian whose creature `is_critter()`".
- Difference: measured against the live DB, **no classic companion entry is creature type 8** — of the
  92 entries summoned by effect 97, 79 are BEAST, 8 humanoid, 3 unspecified, 1 dragonkin, 0 critter.
  So `is_critter()` never matches a companion: `GetMiniPet` always returns 0, the companion re-cast
  toggle can never find the existing companion to dismiss it, and `can_have_threat_list` has no way to
  refuse a `MINI_PET` — which is why `#F5` landed the wide arm and recorded the limit instead of
  inventing a discriminator that would have excluded real guardians.
- Reachability: 92 companion entries exist; **0 characters currently know one** on this DB, so the
  threat-list half is presently unreachable. The `GetMiniPet` half is reachable the moment any
  character learns a companion spell.
- Suggested fix: mark the companion at the `EffectSummonCritter` site — a distinct set, or a pet-type
  field — rather than inferring it from creature type.
- Owner slice: `crates/world-core/src/world.rs` (`summon_critter`, `player_mini_pet_entry`).
- Resolution: FIXED — new `sim.summons.companions: HashMap<owner, companion>` gives `MINI_PET` the
  identity it lacked, set at `EffectSummonCritter` and cleared in `forget_guardian`.
  `player_mini_pet_entry` reads it instead of `is_critter()`, which matched **zero of 92** companion
  entries — so `GetMiniPet` always answered 0 and the client's unsummon toggle could never fire — and
  `can_have_threat_list` now refuses it.
  Test `a_companion_is_a_mini_pet_and_holds_no_threat_list` also asserts a guardian stablemate still
  passes, so the fix cannot over-reach into the guardian case `#F5` deliberately widened.

# Acknowledged divergences
- Architecture translation (intentional, matches the "Threat" partial-port note): the dual
  `ThreatContainer`/`ThreatOfflineContainer` + `HostileReference` status machine
  (online/offline, suppressed, fadeout, accessible, taunt-state ordering, dirty-flag sort,
  `processThreatEvent`) is collapsed to a flat `HashMap` with no per-ref status. The note
  scopes the implemented surface to lists + 1:1 damage + 0.5x assist + 110/130 switch +
  taunt + spell_threat + call-for-help; the omitted ordering/suppression/offline machinery
  is out of the claimed surface.
- The 1.1x/1.3x exceed rule (world.rs:20046-20047, strict `>`) matches
  selectNextVictim:398-411 including the in-melee vs ranged threshold split and strict
  comparison; keeping the current victim when no candidate beats threshold matches the C++
  `currentRef == currentVictim` keep path.
- Dead/ghost/absent players excluded as victims (world.rs:20036) matches the C++
  alive-target intent (`MANGOS_ASSERT(target)` online refs).
- 1:1 damage→threat (world.rs:18483) matches `DealDamage`→`addThreat`.
- Taunt (effect 103, world.rs:13586) is modelled as top-threat + forced victim. The C++ uses
  an ordered `TauntState` (`TauntUpdate`/`SetTauntState`) rather than threat injection; the
  observable result (taunter becomes victim) is preserved for a single taunt, which is what
  the note claims. Multi-taunt ordering (STATE_TAUNTED++ stacking) and FixateTarget are not
  modelled — outside the claimed surface.

# Deferred (tracked)
None in scope. The threat row is `partial`; the note does not carry a "Missing — owners"
list specifically for threat, so the gaps in F1/F2 are untracked (see below).

# Ledger & tag discrepancies
- Untracked gap: the player-only threat restriction (F1) is not noted anywhere in the
  "Threat" partial-port text, which reads as if creature/pet haters are tracked ("per-creature
  lists, who hurt them"). Given the felwood-kitten guardian and pet subsystem (M4.s) already
  ship, pet/guardian threat being silently dropped should be recorded in UPSTREAM_SYNC.md as
  a known limitation or tasked.
- The heal-assist note ("heal-assist 0.5× split") is accurate as written but omits that the
  `spell_threat` multiplier is not applied on the assist path (it IS applied on the harmful
  path via `apply_spell_threat`); worth a half-line so the asymmetry is on record.
- Provenance tags are accurate: every threat fn cites the correct `ThreatManager` /
  `ThreatCalcHelper` / `HostileRefManager::threatAssist` symbol. No mis-tagged constants
  (the slice has no wire constants; MELEE_RANGE=5.0 is a gameplay heuristic for
  `CanReachWithMeleeAttack`, not a wire value).

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat symbols in this slice).

# Coverage
- C++ symbols in slice: ThreatCalcHelper::CalcThreat, HostileReference (addThreat/
  status/taunt/fadeout), ThreatContainer (getReferenceByTarget/addThreat/modify*/update/
  selectNextVictim), ThreatManager (addThreat/addThreatDirectly/modify*/UpdateContainers/
  getHostileTarget/getThreat/GetHighestThreat/HasThreat/TauntUpdate/FixateTarget/
  setCurrentVictim*/processThreatEvent/ClearSuppressed/DeleteOutOfRangeReferences/
  SetTargetSuppressed), HostileRefManager (threatAssist/addThreatPercent/threatTemporaryFade/
  online-offline/updateThreatTables/delete*/HandleSuppressed).
  Mapped via tags: CalcThreat, addThreat (damage 1:1), selectNextVictim (110/130),
  threatAssist (heal), getThreatList size, taunt apply. Verified present and compared.
  Not ported (outside claimed surface, no tags): the online/offline containers,
  HostileReference status FSM (suppressed/fadeout/accessible), processThreatEvent,
  modifyThreatPercent/modifyAllThreatPercent, GetHighestThreat, threatTemporaryFade
  (vanish/feign threat dump), DeleteOutOfRangeReferences (60yd prune),
  HandleSuppressed/SetTargetSuppressed, FixateTarget, multi-taunt TauntState ordering,
  deleteReferencesForFaction, master-aggro propagation.
- Delegated (wow_srp/gtker): none — threat is pure gameplay logic, no wire layout.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib` → 152 passed, 0 failed,
  6 ignored. No threat-specific unit tests exist (the 110/130 rule, the heal split, and the
  player-only gate are unverified by automated tests).

## Fix history (first pass)
HISTORICAL — both notes below were re-verified against today's tree on 2026-08-02 and their evidence
moved into each finding's own `- Resolution:` bullet with current `file:line`. The threat code has
since moved out of `world.rs` into `world/threat_state.rs`. One correction: the second note's "All
ThreatManager findings now resolved" overstates F1, whose NPC-vs-NPC arm is still open and is now
filed as F4.

FIXED in commit f659a79 (2026-06-14): F1 — pet/guardian attackers now generate threat and are victim-selectable; master-aggro propagation (F1 sub-part) + F2/F3 remain open.

## Fix history (F1 master-aggro + F2 + F3)
FIXED 2026-06-14: **F1 sub-part** — `add_threat` now detects a freshly-listed attacker and, when it is a pet/guardian (`controlling_player != attacker`), adds the living owner to the same mob's threat list at 0.0 threat, mirroring `addThreatDirectly`'s `addThreat(victim_owner, 0.0f)`. **F2** — `threat_assist` gained a `spell_id` arg: heal threat is now `heal × 0.5 × GetSpellThreatMultiplier` (the `spell_threat` row's multiplier, else 1.0), and crowd-controlled foes are excluded from both the recipient set and the split denominator (`!crowd_controlled`). The NO_THREAT/NO_HELPFUL_THREAT spell-attribute skips remain unmodeled (no ported heal carries them). **F3** — dropped the invented `[-100, 400]` clamp on the additive threat modifier; the result is floored at 0 only (the additive model must not invert threat where cmangos's multiplicative product of `(1+pct/100)` factors stays non-negative), with no upper bound. **All ThreatManager findings now resolved.**
