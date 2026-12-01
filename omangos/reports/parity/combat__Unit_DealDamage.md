---
area: combat (damage application + death)
slice: Unit.cpp DealDamage / DealDamageMods / DealMeleeDamage (application half) / EnvironmentalDamage / Kill / durability-on-death / damage-driven combat+threat entry
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (deep-check minors batch 2, 2026-10-21)
checked: 2026-06-14
---

# Summary
The damage-application core (`Unit::apply_damage`) is a faithful, idiomatic port of `DealDamage` →
`Kill`/`HandleDamageDealt`: absorb-before-everything, duel killing-blow pinning at 1 HP, death-prevention
clamp, 1:1 threat with aura modifiers, creature pursuit-window refresh, tap recording, and the
creature/player kill split all match. Combat entry (`SetInCombatWith`) is correctly relocated to the
cast/swing call sites via `begin_attack` (an accepted idiom). However several behaviors that live inside
this slice in C++ are missing or wrong: (1) durability loss on death is applied unconditionally instead of
only on non-PvP, non-BG deaths, so PvP deaths wrongly damage gear; (2) `EnvironmentalDamage` (fall/drown/
lava/fatigue) is entirely unported — players cannot drown, take fall damage, or fatigue; (3) per-hit random
durability degradation is missing; (4) rage generation from damage dealt/received is missing; (5) the
absorb walk ignores the SCHOOL_ABSORB school mask, so Fire/Frost Ward soak any damage school; (6) the
direct-damage aura interrupt mask drops the `NON_PERIODIC_DAMAGE` bit; (7) victims are not stood up on hit.
None of (1)–(7) appear on the KNOWN "Missing — owners" list, so they are untracked gaps, not deferrals.

# Findings

## F1: Durability-on-death applied to PvP kills [severity: major]
- C++: `src/game/Entities/Unit.cpp:1151` (`Unit::Kill`) — the 10% `DurabilityLossAll(0.10f,false)` +
  `SMSG_DURABILITY_DAMAGE_DEATH` is gated by `durabilityLoss && !responsiblePlayer && !InBattleGround()`
  and skipped when the killing spell has `SPELL_ATTR_EX3_NO_DURABILITY_LOSS`. `responsiblePlayer` is the
  killer resolved to its beneficiary player; if a player (or player-controlled pet) lands the killing blow
  the victim loses NO durability.
- Rust: `crates/world-core/src/world.rs:18746` (`kill_player`) calls `self.durability_loss_all(player,0.10)`
  and sends `SMSG_DURABILITY_DAMAGE_DEATH` unconditionally for every player death. `kill_player` is reached
  from `apply_damage` (`world.rs:18729`) regardless of attacker type.
- Difference: a player killed in a duel-to-death by another player, or ganked in the open world, loses 10%
  durability on every item in the Rust port; C++ leaves PvP-killed gear untouched. Concrete: player A
  (creature-free environment) is killed by player B's swing → Rust strips 10% off all 19 equip slots; C++
  strips 0. The NO_DURABILITY_LOSS-attribute exemption is also absent.
- Suggested fix: thread the "killer resolved to a responsible player?" flag (and a BG check, once BGs exist)
  into `kill_player` and skip `durability_loss_all` when a responsible player exists; also honor the
  spell-attr exemption when a spell killed the victim.
- Resolution: the flag half done as suggested (2026-06-14), re-verified 2026-08-02; the spell-attr
  exemption deliberately not. `kill_player` now takes `killed_by_player: bool`
  (`crates/world-core/src/world.rs:39046`) and the 10% wear is gated
  `if !killed_by_player { self.durability_loss_all(player, 0.10, false);
  self.send_raw(player, SMSG_DURABILITY_DAMAGE_DEATH, Vec::new()); }`
  (`world.rs:39152-39155`), porting `Unit::Kill`'s `durabilityLoss && !responsiblePlayer`. The flag
  is computed at the call site as `controlling_player(attacker).is_player()`, so a player, a
  player-controlled pet/guardian, and a self-inflicted death all count as responsible — the same
  resolution `responsiblePlayer` performs.
  STILL NOT MODELLED, stated in the code comment at `world.rs:39148-39151`: the
  `SPELL_ATTR_EX3_NO_DURABILITY_LOSS` exemption (`apply_damage` carries no killing-spell reference)
  and the `!InBattleGround()` arm. BGs DO exist now, so that second arm is a live residual: a BG
  death to a creature or to the environment still costs 10% durability where upstream exempts it.
  Filed separately as F8 rather than held inside this bullet.

## F2: EnvironmentalDamage unported (fall / drown / lava / fatigue) [severity: major]
- C++: `src/game/Entities/Player.cpp:1010` (`Player::EnvironmentalDamage`) plus its drivers — drowning/
  exhaustion mirror timers (`Player.cpp:1308`/`1314`/`1318`), fall-damage on landing (`Player.cpp:19772`),
  and `Unit::FallSuicide` (`Unit.cpp:894`). Routes through absorb/resist (fire/nature), the env-damage log,
  `DealDamage(SELF_DAMAGE)`, and an extra 10% durability loss on fall-to-death.
- Rust: MISSING. No `environmental`, `fall`, `drown`, `lava`, `breath`/mirror-timer, or
  `SMSG_ENVIRONMENTAL_DAMAGE_LOG` symbol exists in `crates/world-core` or `crates/wire`
  (tag searched: `upstream:.*EnvironmentalDamage`, `upstream:.*FallSuicide` — none).
- Difference: a Rust player can stand in lava, stay underwater indefinitely, or fall from any height with no
  damage; fall-to-death durability loss never fires. This is a core survival mechanic absent from the port.
- Suggested fix: port `EnvironmentalDamage` plus the breath/fatigue mirror-timer tick and the fall-landing
  damage hook; reuse the existing absorb path and `durability_loss_all` for the fall-death case.
- Resolution: fully done as suggested, in two passes, re-verified 2026-08-02. The 2026-06-14 note
  below correctly recorded it as PARTIAL at the time (fall + fall-to-void only); the breath/liquid
  slice landed afterwards and closes the remainder — see `combat__Player_environmental.md` F1/F2 for
  that slice's own evidence. Live today: `MapState::tick_mirror_timers`
  (`crates/world-core/src/world.rs:61921-61929`) runs every 500 ms world tick over every present
  player, calling `update_terrain_environment_flags` (`world.rs:61928`, the port of
  `UpdateTerainEnvironmentFlags`, feeding `HeightMap::liquid_status` into
  `PlayerEnvironment::apply_liquid_status`) and `update_mirror_timers` (`world.rs:61946-62015`, the
  port of `UpdateMirrorTimers` + `OnMirrorTimerExpirationPulse`). Each pulse routes through
  `MapState::environmental_damage` (`world.rs:62021`): `TimerType::Breath` deals
  `max_health / 5 + rng.random_range(0..=level-1)` as `DROWNING`, `TimerType::Fatigue` the same bite
  as `EXHAUSTED`, and `TimerType::Environmental` under `IN_MAGMA` deals
  `rng.random_range(env_min..=env_max)` as `LAVA` — the `EnvironmentalDamage.Min/Max` band read from
  config, not hardcoded. `SMSG_ENVIRONMENTALDAMAGELOG` is sent from
  `environment::environmental_damage_body` (`world.rs:62060-62064`). Slime damage stays absent
  because upstream disables it.

## F3: Per-hit random durability degradation missing [severity: minor]
- C++: `src/game/Entities/Unit.cpp:1235-1259` (`Unit::HandleDamageDealt`) — on every applied hit, both the
  attacker (HIT DONE) and player victim (HIT TAKEN) roll `CONFIG_FLOAT_RATE_DURABILITY_LOSS_DAMAGE` and, on
  success, lose 1 durability point on a random equipment slot (`DurabilityPointLossForEquipSlot`).
- Rust: MISSING (tag searched: `upstream:.*DurabilityPointLoss`, `DURABILITY_LOSS_DAMAGE` — none). Only the
  10% on-death loss (`durability_loss_all`) and repair exist.
- Difference: worn gear never degrades from ordinary combat in the Rust port; players never need to repair
  outside of deaths. Observable over a play session, not per-swing.
- Suggested fix: in the damage-applied path, roll the configured rate for attacker and player-victim and
  call a 1-point loss on a random equip slot.
- Resolution: done (2026-06-14), re-verified 2026-08-02, with the rate hardcoded rather than read
  from config. `roll_combat_durability` (`crates/world-core/src/world.rs:38444-38451`) rolls
  `rand::rng().random_range(0.0..100.0) < 0.5` separately for a player attacker and a player target,
  and is called from `apply_damage` once the hit is known to land (`world.rs:38615`) — the
  HIT DONE / HIT TAKEN pair of `Unit::HandleDamageDealt`. On success `durability_point_loss`
  (`world.rs:14335-14338`) picks `random_range(0..=inventory::LAST_EQUIPMENT_SLOT)` and
  `durability_point_loss_for_slot` (`world.rs:14343-14360`) knocks one point off whatever is worn
  there, no-opping on an empty/indestructible/already-broken slot — matching
  `urand(0, EQUIPMENT_SLOT_END - 1)` + `DurabilityPointLossForEquipSlot`, including the fact that a
  roll landing on an empty slot wastes itself.
  CONSTANT CHECKED, NOT ASSUMED: the literal `0.5` is `DurabilityLossChance.Damage`'s default
  (World.cpp:465 `setConfigPos(CONFIG_FLOAT_RATE_DURABILITY_LOSS_DAMAGE, "DurabilityLossChance.Damage",
  0.5f)`) — a 0.5 PERCENT chance, since upstream uses `roll_chance_f`. Behaviour therefore matches at
  stock settings, but the value is NOT configurable here, unlike the "rolls
  `DurabilityLossChance.Damage`" wording in the 2026-06-14 note below.

## F4: Rage generation from damage is missing [severity: major]
- C++: `Unit::DealDamage` (`Unit.cpp:913` rage from weapon damage dealt; `Unit.cpp:958` rage from 0-damage
  physical received) and `Unit::HandleDamageDealt` (`Unit.cpp:1249` rage from damage received) call
  `Player::RewardRage`, excluding dodge/parry outcomes.
- Rust: MISSING. Rage exists as a power pool (caps at 1000, decays OOC at `world.rs:10973`) but no
  `RewardRage`/rage-on-damage path exists (searched `rage`, `reward_rage` across `crates/world-core`).
- Difference: warriors and bear-form druids generate no rage from dealing or taking melee damage; their
  entire resource economy is non-functional in combat. Concrete: a warrior auto-attacking a target stays at
  0 rage and cannot fund any ability.
- Suggested fix: port `RewardRage` (dealt: weapon direct damage, non-ranged; received: cleanDamage on
  RAGE-power victims, excluding dodge/parry) into the damage-applied path.
- Resolution: done as suggested (2026-06-14), re-verified 2026-08-02. The conversion is the pure
  `combat_math::rage_from_damage(level, damage, dealt, berserker)`
  (`crates/world-core/src/world/combat_math.rs:372`), and `MapState::reward_rage`
  (`crates/world-core/src/world.rs:62067-62100`) wraps it: it returns early on zero damage, on a
  non-player, and on a class whose `entities::power_kind` is not `PowerKind::Rage`, then applies the
  `Rate.Rage.Income` config multiplier. The Berserker Rage bonus is keyed on holding spell **18499**
  and only on the damage-TAKEN side (`let berserker = !dealt && ...`), matching
  `Player::RewardRage`. Both calls live in the melee `swing` path, where the damage is known to be
  physical and non-ranged and where a dodged/parried swing deals 0 — so the outcome exclusions fall
  out rather than being re-tested. Pinned by
  `world::combat_math::tests::rage_from_damage_scales_with_role_and_level`
  (`combat_math.rs:819`).
- Note: borders the slice edge (resource economy), but the call sites are inside DealDamage/HandleDamageDealt,
  and KNOWN does not list it.

## F5: Absorb walk ignores the SCHOOL_ABSORB school mask [severity: major]
- C++: `src/game/Entities/Unit.cpp:2419-2424` (`Unit::CalculateDamageAbsorbAndResist`) — each
  `SPELL_AURA_SCHOOL_ABSORB` aura is skipped unless `mod->m_miscvalue & schoolMask`, so a fire-only or
  frost-only shield only soaks its own school.
- Rust: `crates/world-core/src/auras.rs:426` (`Auras::absorb`) consumes every SCHOOL_ABSORB pool regardless
  of school; the modifier's misc field (which carries the school mask) is destructured but ignored
  (`auras.rs:439`). `apply_damage` (`world.rs:18657`) calls it with no school argument at all.
- Difference: Fire Ward (543, present at `spells.rs:929`) and Frost Ward (6143, `spells.rs:930`) absorb
  physical melee and off-school spell damage in the Rust port; C++ restricts them to fire/frost. Concrete: a
  mage with Fire Ward up takes a physical melee swing → Rust soaks it into the ward pool; C++ takes it in
  full and the ward stays intact.
- Suggested fix: pass the incoming damage's school mask to `Auras::absorb` and gate each pool on
  `misc & school_mask` (PW:Shield-type all-school shields keep an all-bits misc and are unaffected).
- Resolution: done exactly as suggested (2026-06-14), re-verified 2026-08-02. `AuraBook::absorb`
  now takes a `school_mask: u32` (`crates/world-core/src/auras.rs:918`) and each pool is skipped by
  `if kind != SCHOOL_ABSORB || amount <= 0 || misc.unsigned_abs() & school_mask == 0 { continue; }`
  (`auras.rs:935`) — `SCHOOL_ABSORB` declared as `69` by number at `auras.rs:919`, matching
  `Unit::CalculateDamageAbsorbAndResist`'s `mod->m_miscvalue & schoolMask` gate. `apply_damage`
  threads its own `school_mask` parameter into the call (`crates/world-core/src/world.rs:38556`).
  Pinned by `auras::tests::absorb_only_soaks_its_own_school` (`auras.rs:1742-1749`), which builds a
  Fire Ward with `misc_value = [4, 0, 0]` — `SPELL_SCHOOL_MASK_FIRE`, the number — and asserts it
  does not soak off-school damage.

## F6: Direct-damage aura interrupt mask omits NON_PERIODIC_DAMAGE [severity: minor]
- C++: `src/game/Entities/Unit.cpp:921-923` — for non-DOT damage the interrupt mask is
  `AURA_INTERRUPT_FLAG_DAMAGE (0x02) | AURA_INTERRUPT_FLAG_NON_PERIODIC_DAMAGE (0x01000000)`; DOTs use only
  0x02. (Values verified: `SpellDefines.h:363` = 0x02, `:386` = 0x01000000.)
- Rust: `crates/world-core/src/world.rs:18665` calls `interrupt_auras(target, 0x2)` with a hardcoded mask
  for both Direct and Dot damage; the `0x01000000` bit is never set despite `apply_damage` knowing `kind`.
- Difference: auras whose `AuraInterruptFlags` carry only the "removed by any direct damage" bit (0x01000000)
  persist through a melee/direct-spell hit in the Rust port when C++ would drop them.
- Suggested fix: OR in `0x0100_0000` when `kind` is Direct before calling `interrupt_auras`.
- Resolution: done exactly as suggested (2026-06-14), re-verified 2026-08-02. `apply_damage` now
  builds the mask per damage kind:
  `let interrupt_mask = match kind { DamageKind::Direct => DAMAGE_INTERRUPT_MASK |
  NON_PERIODIC_DAMAGE, DamageKind::Dot => DAMAGE_INTERRUPT_MASK };`
  (`crates/world-core/src/world.rs:38583-38586`). CONSTANTS CHECKED BY NUMBER against SpellDefines.h:
  `DAMAGE_INTERRUPT_MASK = 0x2` (`world.rs:38522`) and
  `NON_PERIODIC_DAMAGE = 0x0100_0000` (`world.rs:38524`), the two values this finding's `- C++:`
  bullet quotes. The mask is applied on the PRE-absorb amount (`if landed > 0`), which is the
  separate F2 fix in `SPELL_CAST_SWEEP`.

## F7: Victim not stood up on hit [severity: minor]
- C++: `src/game/Entities/Unit.cpp:905-907` (`Unit::DealDamage`) — on any non-DOT/non-INSTAKILL damage the
  victim stands up (`SetStandState(STAND)`) unless a non-player stunned unit (since patch 1.5.0 sitting
  units always stand on attack).
- Rust: not reproduced in `apply_damage` or the melee/spell apply paths (no `set_stand_state` on the victim;
  the recent seated-cast work gates the caster, not the victim).
- Difference: a seated player/creature stays seated after being hit in the Rust port until they act. Note the
  audited "sitting players eat critical hits" rule means a still-seated victim keeps eating guaranteed crits
  for subsequent swings within the same exchange, where C++ would have stood them after the first hit.
- Suggested fix: in the damage-applied path, for non-DOT damage clear the victim's sit state (respecting the
  stunned-non-player exception) and broadcast `SMSG_STANDSTATE_UPDATE`.
- Resolution: done (2026-06-14, with `combat__Unit_AttackerStateUpdate` F3), re-verified 2026-08-02.
  `apply_damage` ends its landed-hit block with
  `if matches!(kind, DamageKind::Direct) { self.set_stand_state(target, 0, false); }`
  (`crates/world-core/src/world.rs:38617-38620`), which no-ops for an already-standing unit and
  broadcasts otherwise. The comment there records why it matters: it is what stops the audited
  "sitting players eat critical hits" rule from applying to every swing of an exchange instead of
  just the first. NOT MODELLED: the `|| !victim->IsStunned()` half of upstream's non-player
  exception — this port stands a stunned creature up where upstream leaves it seated. Unreachable in
  practice (a seated creature that is also stunned has no 1.12 source).
- Reopened: DEEP_W0b 2026-10-19 — Two gaps remain. (1) A seated creature is never stood up by a hit: set_stand_state returns early unless the entity is a Player, and no other path ports upstream's creature arm. The SetInCombatState addon stand-state clear (Unit.cpp:7969-7977) is missing as well, so a creature that spawns seated through creature_addon fights while seated. (2) A zero-damage hit (miss or full absorb) does not stand up anyone, because the damage==0 bail comes first (see AttackerStateUpdate#F3). The !IsStunned exception is part of (1). How many creature_addon rows carry a seated stand state is unmeasured, because Postgres is down. Proof: `reports/parity/deep_proofs/w0/combat__Unit_DealDamage_F7.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-upstream @ee478725, merged to main): 639b33d4: combat: entering combat clears a creature's addon stand state and emote (combat__Unit_DealDamage#F7) Test: see commit 639b33d4.

## F8: the death-durability gate omits `!InBattleGround()`; a BG death to a creature still costs 10% [severity: minor]
Split out of F1 on 2026-08-02: F1's `!responsiblePlayer` arm landed, but the sibling clause in the
same `if` did not, and the "BGs are unimplemented" reason F1's fix note gave for skipping it is now
dead — battlegrounds exist.
- C++: src/game/Entities/Unit.cpp:1151 — the whole block is
  `if (durabilityLoss && !responsiblePlayer && !playerVictim->InBattleGround())`, so a player killed
  inside a battleground loses NO durability whoever or whatever killed them. (The inner
  `SPELL_ATTR_EX3_NO_DURABILITY_LOSS` test at :1153 is a third, separate exemption, also unported —
  `apply_damage` carries no killing-spell reference.)
- Rust: `kill_player` (`crates/world-core/src/world.rs:39046`) gates only on the flag —
  `if !killed_by_player { self.durability_loss_all(player, 0.10, false); ... }`
  (`world.rs:39152-39155`). There is no battleground test, and the code comment there still says the
  BG gate is "not modeled" because BGs were unimplemented when F1 was fixed.
- Difference: dying to an AV creature, to a graveyard-camping NPC, or to fall/environmental damage
  inside a battleground strips 10% off all 19 equip slots and sends `SMSG_DURABILITY_DAMAGE_DEATH`,
  where upstream leaves the gear untouched. A PvP killing blow is already exempt via F1's flag, so
  the reachable cases are creature and environmental deaths in a BG — routine in Alterac Valley.
- Reachability: every AV run; also WSG/AB falls and environmental deaths.
- Suggested fix: thread the map's battleground identity into the gate. `MapState::current_bg_type`
  (`crates/world-core/src/world.rs:13705`) already answers it as
  `matches!(self.sim.kind, MapKind::Battleground(_))`, so the gate becomes
  `if !killed_by_player && self.current_bg_type().is_none()` — a one-line change in `world.rs`,
  which was held by another agent this dispatch.
- Resolution: FIXED — `Unit.cpp:1151` is
  `if (durabilityLoss && !responsiblePlayer && !playerVictim->InBattleGround())`; the port had a bare
  `if !killed_by_player`. `world.rs:39374` now also requires `self.current_bg_type().is_none()`.
  Pinned by `a_battleground_death_to_a_creature_costs_no_durability`, seen RED, with an open-world
  control arm that passed throughout — so the test discriminates rather than merely asserting.
- Observed and NOT fixed, worth its own finding: the inner `SPELL_ATTR_EX3_NO_DURABILITY_LOSS` gate
  (`Unit.cpp:1153`) is absent from the port entirely.

## F9: the death-durability gate omits the `SPELL_ATTR_EX3_NO_DURABILITY_LOSS` exemption [severity: minor]
Filed 2026-08-02 while fixing `#F8`, which fixed the OUTER arm of the same `if`. Recorded separately
because it is a different condition with a different source, and folding it in would have hidden it.
- C++: `Entities/Unit.cpp:1153` — inside the durability-loss branch, upstream additionally exempts a
  killing blow whose spell carries `SPELL_ATTR_EX3_NO_DURABILITY_LOSS`. The gate as a whole reads
  `if (durabilityLoss && !responsiblePlayer && !playerVictim->InBattleGround())` and then consults
  the attribute before billing.
- Rust: the port has no reference to that attribute anywhere — `grep` for it returns nothing. After
  `#F8` the gate is `if !killed_by_player && self.current_bg_type().is_none()`, with no attribute arm.
- Difference: a player killed by a spell upstream deliberately exempts still pays the 10% durability
  hit here. Wrong direction (over-charging), and silent — the player just loses money.
- Reachability: NOT measured. Needs a count of `spell_template` rows carrying the attribute that can
  actually deal a killing blow. Measure before prioritising; the bit is `attributesex3`, so check it
  BY NUMBER against `SpellDefines.h` rather than trusting the name.
- Suggested fix: thread the killing spell's attribute into the death path and add the third conjunct.
  Note the port may not carry the killing spell id at that point — establish that first, since it
  decides whether this is a one-line change or a plumbing job.
- Owner slice: `crates/world-core/src/world.rs` (`kill_player`).
- Resolution: REFUTED as a divergence in 1.12 — the arm is dead code upstream in this expansion, so
  there is nothing to fix and nothing to ACK.
  The question of whether the killing spell id is even in scope was answered first: it is not.
  `apply_damage` takes no spell, and neither do `handle_lethal_blow`/`kill_player`; threading it is
  ~20 call sites. So the cost was measured before being paid — and the measurement retired the work:
  `select id, spellname, effect1 from spell_template where attributesex3 & 32 <> 0` returns **exactly
  one row**, 20625 Ritual of Doom Sacrifice (0x20, bit 5, checked by number against
  `SpellDefines.h:143`). Its effect 1 is `SPELL_EFFECT_INSTAKILL`, and `Spell::EffectInstaKill`
  (`SpellEffects.cpp:223`) already passes `durabilityLoss = false` — the FIRST conjunct of the very
  same `if`. Its caster is also a player, which closes `!responsiblePlayer` independently.
  So no 1.12 spell can reach the attribute arm. Plumbing 20 call sites would buy zero observable
  difference.
- A genuinely reachable gap in the SAME gate was found while measuring this and is filed as `#F10`:
  the port models `durabilityLoss` as permanently true, where upstream passes false from every DOT
  tick. That one is cheap, not plumbing.

## F10: `durabilityLoss` is modelled as permanently true; upstream passes false for every DOT tick [severity: minor]
Filed 2026-08-02 while measuring `#F9`, which turned out to be dead code upstream. This is the
reachable gap in the same gate — and unlike `#F9` it is cheap, not plumbing.
- C++: `Unit::DealDamage`'s `durabilityLoss` parameter is passed **false** from two places that are
  live in 1.12: `SpellAuras.cpp:4662` — **every periodic (DOT) tick** — and `Player.cpp:1040`
  `EnvironmentalDamage`.
- Rust: the port has no `durabilityLoss` parameter at all; the gate behaves as if it were always true.
- Difference: dying to a creature's damage-over-time costs the player 10% durability here and nothing
  upstream. Wrong direction (over-charging), silent, and it is a normal way to die — a DOT tick landing
  the killing blow is routine in ordinary play. The environmental case already coincides by accident,
  because attacker == victim makes `killed_by_player` true.
- Reachability: not counted, but structurally every death whose final tick is periodic. Worth measuring
  as a fraction of deaths before prioritising, though the fix is cheap enough that measuring may cost
  more than fixing.
- Suggested fix: `DamageKind::Dot` is ALREADY a parameter of `apply_damage`, so this is a conjunct on
  the existing gate rather than new plumbing — the exact opposite of `#F9`.
- Owner slice: `crates/world-core/src/world.rs` (`kill_player` / `apply_damage`).
- Resolution: FIXED — **and the premise as I filed it was WRONG; implementing it as written would have
  been a bug.** I said upstream passes `durabilityLoss = false` from "every periodic tick". It does not.
  `Aura::PeriodicTick` has two damage arms: `SPELL_AURA_PERIODIC_DAMAGE`/`_PERCENT` (`SpellAuras.cpp:4584`)
  passes **true**, and only `SPELL_AURA_PERIODIC_LEECH`/`_HEALTH_FUNNEL` (`:4662`) passes false.
  Gating on `DamageKind::Dot` as filed would have exempted every Corruption, Rend and poison death.
  A full survey of `DealDamage` call sites found three more `false` sites the finding missed:
  `EffectInstaKill` (`SpellEffects.cpp:223`) and both SPLIT_DAMAGE redirects (`Unit.cpp:2564`, `:2597`).
  The environmental case does coincide as claimed — verified, since `responsiblePlayer =
  killer->GetBeneficiaryPlayer()` makes `attacker == victim` non-null upstream too.
  `DurabilityLoss::{Yes,No}` is threaded `apply_damage_with` -> `handle_lethal_blow` -> `kill_player`,
  with `apply_damage` a `Yes` wrapper so 17 call sites are untouched; three sites pass `No`.
  The DOT control case is pinned GREEN so a future "simplification" back to `DamageKind::Dot` breaks a test.
  RED: `PERIODIC_LEECH passes durabilityLoss = false` and `INSTAKILL passes durabilityLoss = false`.

# Acknowledged divergences
- Combat entry (`SetInCombatWith` / `TriggerCombatTimer` from `HandleDamageDealt`) is relocated to the
  cast/swing call sites via `begin_attack` (`world.rs:13563-13566`, `14189-14191`, melee
  `EngageInCombatWithAggressor` equivalent) — accepted manager→call-site idiom; observable combat entry and
  the no-combat-from-DOT rule are preserved (DOT path at `world.rs:14093` adds threat but no `begin_attack`).
- Duel killing blow: C++ pins the loser at `health-1` then `SetHealth(1)`; Rust pins `remaining=1` and routes
  `duel_complete` (`world.rs:18698-18722`). Observable outcome (loser at 1 HP, duel closes, combat stops)
  matches. The cosmetic `beg` emote (spell 7267) on the loser is omitted (immaterial).
- Death-prevention clamp (`IsPreventingDeath` → `health-1`) ported as `death_prevented` → `remaining=1`
  (`world.rs:18692`).
- 1:1 damage→threat with `MOD_THREAT`/`MOD_TOTAL_THREAT` scaling, master-aggro propagation, and spell extra
  threat all match `ThreatCalcHelper` (`world.rs:20168`, `20217`).
- Tap/`m_damageByOthers` non-group accumulation matches (`world.rs:20137`); group/non-group split confirmed.
- `DealDamageMods` AI `DamageDeal`/`DamageTaken` script hooks: the dead/evade/taxi zero-out is handled at the
  melee/spell entry guards; the script-driven damage adjustment hooks are an idiom translation (out of the
  death-application core) and not separately reportable here.
- Absorb-then-resist order matches: Rust does partial-resist at the cast site (`world.rs:13613`) before
  `apply_damage` runs absorb, mirroring C++'s resist-before-absorb on `remainingDamage`.

# Deferred (tracked)
None of the findings appear on the KNOWN "Missing — owners" list. KNOWN's "ranged auto-shot" and "full
death/spirit-release machinery is partial" are real deferrals but are outside this slice's symbols. KNOWN's
parenthetical "durability loss (may be unimplemented — verify and flag)" is answered by F1/F3 below: on-death
durability IS implemented but mis-gated (F1); per-hit durability is NOT implemented (F3).

# Ledger & tag discrepancies
- KNOWN says "Absorb pools shipped" — true, but the school-mask gate is missing (F5); the ledger should note
  absorb is school-agnostic.
- KNOWN's "durability loss (may be unimplemented — verify and flag)": on-death loss exists
  (`world.rs:18777`, `19027`, `5838`) but applies to PvP deaths (F1, divergence) and per-hit loss is absent
  (F3). Ledger should be updated to "on-death durability implemented (PvP gating TODO); per-hit + env-fall
  durability missing."
- EnvironmentalDamage is in-scope for this slice but wholly absent (F2) and not mentioned anywhere in KNOWN —
  recommend adding it to the Combat partial-port note as a tracked gap.
- No mis-tagged constants found in this slice; the interrupt-flag values used in C++ were verified against
  `SpellDefines.h` (0x02, 0x01000000) and the Rust 0x2 constant at `world.rs:18650` is correct as far as it
  goes (the bug is the missing second bit, F6, not a wrong value).

# Out of scope
- Eluna kill hooks (`OnPVPKill`, `OnPlayerKilledByCreature`, `OnPlayerKilledByEnvironment`) at
  `Unit.cpp:1191`/`1201`, `Player.cpp:1042` — Do-NOT-port (Eluna).
- PlayerbotAI durability branch (`Player.cpp:4601`) — Do-NOT-port (PlayerBot).
- BattleGround kill handling (`Unit.cpp:1183`) and OutdoorPvP (`Unit.cpp:1188`) — separate subsystems, not
  this slice (their absence does feed F1's BG gate, noted there).

# Coverage
- C++ symbols in slice: DealDamage, DealDamageMods, DealMeleeDamage (application half), EnvironmentalDamage,
  Kill, JustKilledCreature (reached), HandleDamageDealt, DurabilityLossAll/DurabilityLoss/
  DurabilityPointsLoss/DurabilityPointLossForEquipSlot, FallSuicide/Suicide. = 12 application-side symbols.
  Mapped via tags/structure: apply_damage, kill_player, kill_creature, durability_loss_all, record_tap_damage,
  add_threat, apply_spell_threat, reflect_damage_shields, interrupt_auras, duel_complete (10).
  Missing: EnvironmentalDamage (F2), per-hit DurabilityPointLoss (F3), RewardRage (F4), victim stand-up (F7).
- Delegated (wow_srp/gtker): none in this slice — damage logs use hand-written raw wire
  (`spell_damage_log`, `melee_swing_outcome`, `SMSG_SPELLDAMAGESHIELD`) which are out of this slice's
  application focus and were not byte-audited here (covered by the melee-roll/wire slices).
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib combat::` → 30 passed, 0 failed (these are
  roll-math tests; no dedicated death/durability/absorb-school application tests exist — a gap).
- Not covered: I did not deep-audit `JustKilledCreature` internals (loot/XP/reputation routing) beyond
  confirming `kill_creature` reaches roll_corpse_loot/award_kill_xp/quest_kill_credit; the XP/tap math is the
  separately-audited Combat XP slice.

## Fix history (2026-06-14, first pass)
HISTORICAL — the five notes below were re-verified against today's tree on 2026-08-02 and every
claim moved into the matching finding's own `- Resolution:` bullet with current `file:line`. Two
things in them are now out of date, and are corrected in those bullets: F2's "remainder" was closed
later by the breath/liquid slice, and F3 does not actually read the `DurabilityLossChance.Damage`
config — it hardcodes that config's default.

- **F7 FIXED** (with combat__Unit_AttackerStateUpdate F3): `apply_damage` now stands a seated victim up on any connecting non-DOT hit (`set_stand_state(target, 0, false)`), per `Unit::DealDamage`'s 1.5.0 rule.
- **F4 FIXED**: melee swings now fund rage on both sides via a `reward_rage` helper + the pure `rage_from_damage(level, damage, dealt, berserker)` conversion (`Player::RewardRage`: 7.5× dealing, 2.5× taking, ×1.3 under Berserker Rage 18499, stored ×10). Both calls live in the `swing` path (where damage is definitely physical/melee); a dodged/parried swing deals 0 → no rage, matching the outcome exclusions. Only rage-power players (warriors via `power_kind`) gain rage. Test: `world::tests::rage_from_damage_scales_with_role_and_level`.
- Open: F1 (PvP-durability gate), F2 (EnvironmentalDamage — next), F3 (per-hit durability), F5 (SCHOOL_ABSORB mask), F6 (NON_PERIODIC_DAMAGE interrupt bit).

## Fix history — environmental damage (2026-06-14)
- **F2 PARTIAL**: the two reachable environmental-damage types are now implemented in the movement path (see `movement__MovementHandler.md`): `DAMAGE_FALL` (fall damage via `Player::HandleFall`) and `DAMAGE_FALL_TO_VOID` (sub-floor death). Drown/lava/slime/fatigue (`DAMAGE_DROWNING`/`_LAVA`/`_SLIME`/`_EXHAUSTED`) remain unmodeled — they need the breath/liquid-tick timers (a separate slice). F1 (PvP-durability gate), F3 (per-hit durability), F5 (SCHOOL_ABSORB mask), F6 (interrupt bit) still open.

## Fix history — absorb school + interrupt bit (2026-06-14)
- **F5 FIXED**: `apply_damage` now takes a `school_mask` and threads it into `Auras::absorb`, which gates each SCHOOL_ABSORB pool on `misc & school_mask` — a Fire/Frost Ward only soaks its own school; all-school shields (PW:Shield) carry an all-bits misc and are unaffected. All 10 call sites pass the right mask (`1 << spell.school` for spell/dot/weapon/damage-shield, `1` = normal for melee/environmental/script/GM). Test: `auras::tests::absorb_only_soaks_its_own_school`.
- **F6 FIXED**: direct (non-DOT) damage's aura-interrupt mask is now `AURA_INTERRUPT_FLAG_DAMAGE (0x02) | AURA_INTERRUPT_FLAG_NON_PERIODIC_DAMAGE (0x01000000)`; DOTs keep only 0x02, matching `Unit::DealDamage`'s `actionInterruptFlags`.
- Open: F1 (PvP-durability gate), F3 (per-hit durability), F2 remainder (drown/lava/fatigue).

## Fix history — PvP durability gate (2026-06-14)
- **F1 FIXED**: `kill_player` takes a `killed_by_player` flag (computed at the call site as `controlling_player(attacker).is_player()` — a player, player-controlled pet/guardian, or the victim itself) and skips the 10% `durability_loss_all` + `SMSG_DURABILITY_DAMAGE_DEATH` when it is set; only a creature/world kill costs durability, matching `Unit::Kill`'s `!responsiblePlayer` gate. The `SPELL_ATTR_EX3_NO_DURABILITY_LOSS` exemption and the BattleGround gate are not modeled (apply_damage carries no killing-spell ref; BGs are unimplemented) — noted. F3 (per-hit durability) still open.

## Fix history — per-hit durability (2026-06-14)
- **F3 FIXED**: each landed melee swing rolls `DurabilityLossChance.Damage` (0.5%) for the striking player and a struck player victim; on success `durability_point_loss` knocks one point off a random worn equipment slot (Player::DurabilityPointLossForEquipSlot), with the update sent + persisted. **All DealDamage findings now resolved except F2's drown/lava/fatigue remainder (the breath/liquid-timer subsystem), which is its own slice.**
