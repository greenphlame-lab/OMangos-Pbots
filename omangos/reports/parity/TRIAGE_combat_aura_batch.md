---
area: combat / auras — reconstruction of the unreported fixer batch `eb1d8379`
slice: crates/world-core/src/{combat.rs, world.rs, world/aura_state.rs, world/combat_math.rs, world/spell_math.rs}
cpp_root: ../mangos-classic (HEAD 2137d9922, verified)
baseline: repo HEAD 725c1684 (working tree), batch commit eb1d8379
checked: 2026-08-01
status: TRIAGE — 12 FIXED, 3 PARTIAL (stay OPEN), 0 REFUTED, 5 untouched, 1 unattributed change
---

# What this is

`eb1d8379` landed "wip(combat): checkpoint the in-flight combat/aura batch — UNVERIFIED" with no
report and no ledger rows. This document reconstructs, from the diff and from the code as it stands
at HEAD `725c1684`, which `BURNDOWN.tsv` findings that batch actually resolved, verified against the
pinned C++ oracle. It is read-only triage: no source file was edited.

Oracle revision confirmed: `git -C ../mangos-classic rev-parse
--short HEAD` = `2137d9922`.

Reachability numbers below are measured against the live dev Postgres
(`postgres://mangos:mangos@127.0.0.1:5432/mangos`, schema `vanilla`, `spell_template`, up at the
time of triage), not estimated.

# The behaviour set the diff actually changes

Derived from `git show eb1d8379`, not from the commit message:

1. `victim_armor` — a creature now folds the flat `MOD_RESISTANCE` (22) pool and the
   `MOD_RESISTANCE_EXCLUSIVE` (143) contribution into its armor, both unit kinds gain the
   `MOD_RESISTANCE_PCT` (101) `TOTAL_PCT` slot, and a player's arg-0 resistance enchant armor moved
   from the `BASE_VALUE` slot to `TOTAL_VALUE`.
2. `victim_resistance` — a player victim's worn resistance gear now feeds the `BASE_VALUE` slot, and
   the `MOD_RESISTANCE_PCT` (101) `TOTAL_PCT` product is applied.
3. aura 47 `MOD_PARRY_PERCENT` — new `MeleeSide::bonus_parry`, folded into the parry band.
4. auras 184/185/187/188 — new `attacker_chance_riders`, folded into the attacker's crit and hit.
5. aura 141 `MOD_RANGED_AMMO_HASTE` — new `ranged_ammo_haste`, folded into `ranged_swing_interval`.
6. aura 180 `MOD_FLAT_SPELL_DAMAGE_VERSUS` — new `flat_spell_damage_versus`, on three damage paths.
7. aura 169 `MOD_CRIT_PERCENT_VERSUS` — new `crit_percent_versus`, on the spell-crit and melee-crit
   multipliers.
8. aura 75 `MOD_LANGUAGE` — new `forced_language`, on the say/yell/emote chat path only.
9. aura 38 `STATE_IMMUNITY` — new `aura_state_immune`; `effect_mechanic_immune_mask` renamed to
   `effect_immune_mask` and extended to the `EffectApplyAuraName` arm.
10. aura 40 `DAMAGE_IMMUNITY` — new `damage_school_immune` / `AuraState::damage_immune_mask`, on the
    three damage-immunity gates.

Aura 37 `EFFECT_IMMUNITY` is named in the commit-message-adjacent handoff prose but is **not** in
the diff. See F29.

---

# Findings

## DELTA_resistance_auras#N1 — Combat path ignores player gear/base resistance

**Verdict: FIXED**

- Rust: `crates/world-core/src/world.rs:28464` `fn victim_resistance`, player arm at
  `world.rs:28473-28479`:
  `Some(Entity::Player(player)) => (0, usize::from(school).checked_sub(1).and_then(|index| player.equipped_resistances().get(index).copied()).unwrap_or(0))`,
  consumed as the `BASE_VALUE` half of `crates/world-core/src/world/spell_math.rs:385`
  `school_resistance_value` (`let base = template.saturating_add(gear)`).
  `equipped_resistances` is `crates/world-core/src/entities.rs:575`.
- Upstream: `classic/src/game/Entities/Player.cpp:7188-7204` `_ApplyItemBonuses` puts item
  `HolyRes/FireRes/…/ArcaneRes` in `HandleStatModifier(UNIT_MOD_RESISTANCE_*, BASE_VALUE, …)`;
  `classic/src/game/Entities/StatSystem.cpp:125` `Player::UpdateResistances` writes
  `Unit::GetTotalResistanceValue` (`classic/src/game/Entities/Unit.cpp:9403`) into the field
  `GetResistance` returns. Index mapping confirmed: school 1 = Holy → array index 0.
- **Test: `worn_resistance_gear_counts_against_a_spell`** (`spell_math.rs:1951`).
- Note for the fixer: `equipped_resistances` (`entities.rs:575-586`) sums
  `item.resistances + item.enchant_resistances` into the one `BASE_VALUE` slot, whereas upstream
  puts *enchant* resistance in `TOTAL_VALUE` (`Player.cpp:11463`). The two differ only under a
  `MOD_BASE_RESISTANCE_PCT` (142) aura on that school — the five 25177-family raid Weakness
  debuffs. The batch made exactly this split correctly for **armor** (see the unattributed section)
  and not for magic resistance. Small, separate, worth filing.

## DELTA_resistance_auras#N2 — Combat path omits MOD_RESISTANCE_PCT (aura 101)

**Verdict: FIXED**

- Rust: `world.rs:28505-28509`
  `let total_pct = total_pct_product(masked_amounts(self.sim.aura.book.of(target), MOD_RESISTANCE_PCT, 1 << school));`
  with `const MOD_RESISTANCE_PCT: u32 = 101;` at `world.rs:28466`, passed as the `total_pct`
  argument of `school_resistance_value` (`spell_math.rs:385`), which multiplies it in through
  `resistance_chain` (`spell_math.rs:323`, including the `total_pct <= 0.0 → 0` early return).
- Upstream: `classic/src/game/Spells/SpellAuras.cpp` `Aura::HandleModResistancePercent`
  (`HandleStatModifier(UNIT_MOD_RESISTANCE_START + i, TOTAL_PCT, …)`) →
  `Unit::GetTotalResistanceValue` `Unit.cpp:9407` (`if (TOTAL_PCT <= 0.0f) return 0.0f;`) and
  `Unit.cpp:9418` (`value *= TOTAL_PCT`).
- **Test: `worn_resistance_gear_counts_against_a_spell`** (`spell_math.rs:1951`) — the Soul Flame
  `+99%` and Fire Weakness `BASE_PCT −100 → −200 hack-fix` cases.
- Reachability (measured): 42 `vanilla.spell_template` rows carry aura 101. The report's original
  "essentially unused in vanilla classic" was already refuted in the ledger and is refuted again
  here: **Resurrection Sickness (15007) carries aura 101 amount `−75`, misc `127`** — every player
  who dies runs this multiplier. Also Death Wish (12328, `−20`, misc 127), priest Inspiration
  (15357/15359), Stoneform (20594), Recklessness (13847), Soul Flame (23272, `+100`).

## DISPATCH_COVERAGE_AURAS#F5 — aura 47 `SPELL_AURA_MOD_PARRY_PERCENT` is not implemented

**Verdict: FIXED** (previous ledger state was `BLOCKED`, on the missing `MeleeSide` field)

- Rust: field `crates/world-core/src/combat.rs:93` `pub bonus_parry: f32`; consumed at
  `combat.rs:333` `(5.0 + side.bonus_parry + diff * parry_factor).max(0.0)` inside `fn avoidance`;
  wired live at `world.rs:58548`
  `bonus_parry: to_f32_mod(self.sim.aura.book.modifier_total(victim, 47, 0)),` inside
  `fn melee_side` (`world.rs:58470`), which feeds `roll_melee`/`roll_ability_hit`.
- Upstream: `classic/src/game/Entities/Unit.cpp:3433` `Unit::GetParryChance`
  (`chance = (TYPEID_UNIT ? 5 : 0) + m_modParryChance`), `Unit.cpp:3274`
  `CalculateEffectiveParryChance`'s `chance += GetParryChance();`, and
  `classic/src/game/Entities/StatSystem.cpp:466-482` `Player::UpdateParryPercentage`
  (`value = 5.0f; value += GetTotalAuraModifier(SPELL_AURA_MOD_PARRY_PERCENT); m_modParryChance = real;`).
  Player and creature both end at `5 + Σaura47`; the Rust literal `5.0 + bonus_parry` matches both.
  Aura id confirmed `SPELL_AURA_MOD_PARRY_PERCENT = 47` (`SpellAuraDefines.h:182`).
- **Test: `parry_auras_raise_the_parry_band`** (`combat.rs:999`) — Deflection `+5`, Deterrence `+25`
  against a `+15` skill attacker, ranged/behind/stunned zeroing, and a negative amount flooring.
- Reachability (measured): 67 `spell_template` rows carry aura 47 and **all 67 have misc value 0**,
  so `modifier_total(victim, 47, 0)` catches every one — no silent misc mismatch. Carriers include
  the Deflection talent (13713/13853-13856, 16462-16466, 19295-19301, 20060-20064), Deterrence
  (19263, `+25`), the Sword/Axe/Mace Finesse and Specialization passives, Nimble Reflexes (3238),
  and the Increased Parry enchants (13665/13667/13668/18063).
- Micro-divergence noted, not blocking: upstream returns 0 early when `GetParryChance() < 0.005`
  **before** the skill-difference term (`Unit.cpp:3276-3277`); the Rust adds the skill term first
  and clamps at 0. This can only differ for a victim whose aura-47 total is below `−5`; the only
  negative carriers in 1.12 are Decreased Parry 1 (21352, `−2`) and Increased Parry 5 (18063), so it
  is unreachable on this data. Record it, do not churn it.

## combat__Unit_RollMeleeOutcome#F5 — Parry/block base omits *_PERCENT aura contributions

**Verdict: FIXED** (all three sub-claims)

- (a) parry aura 47: `combat.rs:333` + `world.rs:58548`, as above — this batch.
- (b) block aura 51: `crates/world-core/src/world/spell_math.rs:799` `block_chance_of`
  (`base + to_f32_mod(all_amounts(holder, MOD_BLOCK_PERCENT).sum::<i32>())`, `MOD_BLOCK_PERCENT = 51`)
  called at `world.rs:58824` from `fn block_chance` (`world.rs:58803`). This half landed **before**
  the batch, in `c368f5d1` ("fix(auras): port fourteen auras that applied and then did nothing"),
  which is an ancestor of `eb1d8379`. The ledger's evidence string ("block comes from `block_chance`
  … which returns a flat 5.0") was already stale.
- (c) creature `m_modDodgeChance`: `world.rs:58547`
  `bonus_dodge: to_f32_mod(self.sim.aura.book.modifier_total(victim, 49, 0))` applies to a creature
  victim as much as a player one — `modifier_total` is entity-kind agnostic.
- Upstream: `StatSystem.cpp:418` (`UpdateBlockPercentage`, `SPELL_AURA_MOD_BLOCK_PERCENT`),
  `StatSystem.cpp:475` (`UpdateParryPercentage`, `SPELL_AURA_MOD_PARRY_PERCENT`), `Unit.cpp:3429`
  (`GetDodgeChance`'s `chance += m_modDodgeChance`).
- **Tests: `parry_auras_raise_the_parry_band`** (`combat.rs:999`) and the pre-existing
  **`block_percent_auras_add_to_the_base_block_chance`** (`spell_math.rs:1786`).
- The flat-5 parry/block base itself stays as `UPSTREAM_SYNC.md`'s recorded acceptance; only the
  aura term was the gap, and it is closed.

## DISPATCH_COVERAGE_AURAS#F20 — aura 141 `SPELL_AURA_MOD_RANGED_AMMO_HASTE`

**Verdict: FIXED**

- Rust: `crates/world-core/src/world/combat_math.rs:215` `pub(crate) fn ranged_ammo_haste`
  (`const MOD_RANGED_AMMO_HASTE: u32 = 141;`, per-aura sum, `equipped_item_class == -1 ||
  item_fits_spell_requirements(weapon, spell)` gate, then `.max()` — the single highest fitting
  amount, never the sum). Live at `world.rs:59971-59979` inside `fn ranged_swing_interval`
  (`world.rs:59952`): player-only match arm, then `let mult = mult * attack_haste_mult([ammo]);`.
- Upstream: `classic/src/game/Spells/SpellAuras.cpp:3945` `Aura::HandleRangedAmmoHaste` —
  `if (!GetTarget()->IsPlayer()) return;`, `if (player->GetHighestAmmoMod() >= m_modifier.m_amount) return;`
  (only-highest), `if (EquippedItemClass != -1 && (!weapon || !weapon->IsFitToSpellRequirements(...))) return;`,
  ending in `Unit::ApplyAttackTimePercentMod(RANGED_ATTACK, highest, apply)`
  (`Unit.cpp:10798`). `attack_haste_mult` (`combat_math.rs:250`) reproduces
  `ApplyPercentModFloatVar`'s `100/(100+v)` exactly, and applying it as a separate factor mirrors
  upstream's separate percent-mod slot.
- **Test: `quiver_ammo_haste_takes_the_highest_fitting_amount`** (`world.rs:62752`) — highest-wins,
  wrong-weapon-class, no-weapon, wrong-aura-kind.
- Reachability (measured): 12 rows, all `equippeditemclass = 2` (weapon), amounts `+10…+15`.
  Doc-comment/test-narrative error worth correcting when someone next touches it: the DB says
  **14824-14829 carry `equippeditemsubclassmask = 8` (`1<<3`, GUN — the ammo pouches)** and
  **29413-29418 carry `262148` (`1<<2 | 1<<18`, BOW|CROSSBOW — the quivers)**; the batch's doc
  comment and the test's `for_bows` helper have those two groups swapped. The implementation is
  data-driven so behaviour is unaffected — only the prose is wrong.
- **Caveat carried forward, unresolved:** `HANDOFF.md:61-80` records that
  `hunter_auto_shot_repeats_then_cancels` went bimodal (2 passes ~9.5 s, 1 failure at 44.5 s) on
  this commit, with aura 141 the named suspect because it feeds `ranged_swing_interval`. That
  measurement is still owed. Nothing in the code review supports the suspicion (every carrier is
  positive haste, i.e. a *shorter* interval), but it has not been settled.

## DISPATCH_COVERAGE_AURAS#F22 — aura 180 `SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS`

**Verdict: FIXED**

- Rust: `spell_math.rs:410` `pub(crate) fn flat_spell_damage_versus`
  (`const MOD_FLAT_SPELL_DAMAGE_VERSUS: u32 = 180;`,
  `masked_amounts(auras, 180, creature_type_mask).sum()`). Three live call sites, all adding it raw
  into the pre-multiplier `delta`, never through the coefficient or level penalty:
  - `world.rs:24767` — direct spell school damage (`outcome.school_damage` arm only, so a
    weapon-based spell's `weapon_damage` correctly does not get it);
  - `world.rs:28216` — `fn persistent_tick_damage` (Blizzard / Rain of Fire ground ticks);
  - `crates/world-core/src/world/aura_state.rs:445` — the `PERIODIC_DAMAGE` amount computed in
    `apply_spell_auras`.
- Upstream: `classic/src/game/Entities/Unit.cpp:7334`
  `DoneTotal += GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS, creatureTypeMask);`
  inside `Unit::SpellDamageBonusDone` (`Unit.cpp:7296`); `DoneTotal` is added flat outside
  `SpellBonusWithCoeffs`. The DoT arm is correct in shape: upstream also bakes the done bonus in
  **once at aura apply**, at `SpellAuras.cpp:3220` / `:3264` / `:3302`
  (`m_modifier.m_amount = caster->SpellDamageBonusDone(..., DOT, ...)`), not per tick — the batch's
  doc comment says "run per `Aura::PeriodicTick`", which is the wrong wording for the right code.
  `creature_type_mask` (`world.rs:59074`) matches `Unit.h:1447` `GetCreatureTypeMask`.
- **Test: `flat_spell_damage_versus_counts_only_the_matching_creature_type`** (`spell_math.rs:1978`).
  Note: no test covers any of the three *wirings* — the helper is tested, the call sites are not.
- Reachability (measured): 9 rows — Rune of the Dawn (24198), Champion of the Dawn (29113), Holy
  Mightstone (24833), and the Increase Spell Dam Undead/Demons ranks (21010, 21011, 22849, 24197,
  28876, 28890).
- Pre-existing, not introduced here: the Rust `PERIODIC_DAMAGE` arm applies the whole spell-damage
  chain regardless of `DmgClass`, where upstream splits `SpellDamageBonusDone` (NONE/MAGIC) from
  `MeleeDamageBonusDone` (weapon-based) at `SpellAuras.cpp:3216-3226`. Out of scope for this batch.

## DISPATCH_COVERAGE_AURAS#F23 — aura 75 `SPELL_AURA_MOD_LANGUAGE`

**Verdict: PARTIAL — stays OPEN**

What landed:
- `spell_math.rs:445` `pub(crate) fn forced_language` (`const MOD_LANGUAGE: u32 = 75;`, takes the
  **first** matching modifier's misc, matching `ModLangAuras.front()`), live at `world.rs:43453`
  inside `fn player_chat` (`world.rs:43402`):
  `let spoken = forced_language(self.sim.aura.book.of(player_guid)).unwrap_or(language);`
  correctly placed *after* the GM/emote universal branch.
- **Test: `a_mod_language_aura_overrides_the_spoken_language`** (`spell_math.rs:2061`).

What is still missing, and why this is not FIXED:
- `fn player_chat` only serves **say / yell / emote**. Upstream applies the override once in
  `WorldSession::HandleMessagechatOpcode` (`classic/src/game/Chat/ChatHandler.cpp:154-157`), which
  covers **every** chat type in that opcode — party, raid, raid-leader, raid-warning, guild,
  officer, whisper, channel. The Rust's other chat sinks still send the typed language:
  `crates/world-core/src/world/group_state.rs:776`, `crates/world-core/src/world/guild_state.rs:673`,
  `crates/world-core/src/world/chat_state.rs:221`, and `world.rs:43673` (whisper). `rg
  "forced_language" crates/` returns exactly one call site.
- The `LANG_ADDON` guard is not ported. Upstream skips the whole override block when
  `lang == LANG_ADDON` (`ChatHandler.cpp:115-122`); the Rust would rewrite an addon message's
  language if one ever arrived on the say path (`chat::language_skill` accepts `0xFFFF_FFFF`).
  A stock 1.12 client cannot `SendAddonMessage` on SAY, so this is latent rather than live — but
  the bot/addon stack in this repo drives chat directly, so it is worth the two-line guard.
- Reachability (measured): 8 rows — Curse of Tongues (1714, 11719, 12889, 13338, 15470, 25195),
  Fury of Forgewright (15494), Speak Draconic (23758). Curse of Tongues is a warlock ability a
  levelling player presses; the party/raid gap is the case that actually shows.

## DISPATCH_COVERAGE_AURAS#F24 — aura 169 `SPELL_AURA_MOD_CRIT_PERCENT_VERSUS`

**Verdict: FIXED**

- Rust: `spell_math.rs:432` `pub(crate) fn crit_percent_versus`
  (`const MOD_CRIT_PERCENT_VERSUS: u32 = 169;`). Two live paths:
  - spell/heal crits: `aura_state.rs:159`, inside `AuraState::crit_amount` (`aura_state.rs:143`),
    added to the school-masked `MOD_CRIT_DAMAGE_BONUS` total that feeds `spell_crit_amount`. The
    batch changed `crit_amount`'s signature from an unused `_victim: ObjectGuid` to
    `victim_creature_type_mask: u32`, and all three call sites (`world.rs:24828`, `:24837`,
    `:24847`) now pass `self.creature_type_mask(target)`.
  - melee crits: `world.rs:36205-36216` — a new `else if outcome == MeleeOutcome::Crit` arm,
    `outcome.damage_factor() * (1.0 + to_f32_mod(versus) * 0.01)`.
- Upstream: `classic/src/game/Entities/Unit.cpp:3589`
  `bonus += GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_CRIT_PERCENT_VERSUS, creatureTypeMask);`
  inside `Unit::GetCritMultiplier` (`Unit.cpp:3566`), reached from both
  `Unit::CalculateCritAmount(const Unit*, …)` (`Unit.cpp:3614`) and
  `Unit::CalculateCritAmount(CalcDamageInfo*)` (`Unit.cpp:3630`, melee, `spell = nullptr` → the
  ×2 base). The batch's claim that this aura scales the crit *multiplier* rather than the crit
  *chance* is correct and is upstream's behaviour, ported bug-for-bug as the project requires.
  The melee arm's omission of `MOD_CRIT_DAMAGE_BONUS` (163) is not a gap: **0** `spell_template`
  rows carry aura 163 in 1.12, and upstream marks it `HandleUnused`.
- Resolution: not an upstream bug. Every carrier's tooltip reads "critical strike damage"
  (Humanoid Slaying: "Increases all Critical Strike Damage caused against Humanoid targets by 1%"),
  so scaling the multiplier is the right behaviour; nothing is mirrored. No UPSTREAM_BUGS entry.
- **Test: `crit_percent_versus_counts_only_the_matching_creature_type`** (`spell_math.rs:2017`),
  including the `spell_crit_amount(DAMAGE_CLASS_MELEE, +5, 1000, false) == 2100` assertion.
  No test covers the `world.rs:36205` melee wiring itself.
- Reachability (measured): 6 rows — Humanoid Slaying 19151/19152/19153 (misc 64) and Monster
  Slaying 24293/24294/24295 (misc 19 = beast|dragonkin|giant). All six are weapon enchants a
  levelling player can apply.

## DISPATCH_COVERAGE_AURAS#F25 — aura 38 `SPELL_AURA_STATE_IMMUNITY` only partially implemented

**Verdict: FIXED**

The finding's stated gap was precisely "a holder of a STATE_IMMUNITY aura is not immune to incoming
auras of that type (no `m_spellImmune[IMMUNITY_STATE]` equivalent)". That is now closed.

- Rust: `spell_math.rs:882` `pub(crate) fn aura_state_immune`
  (`const STATE_IMMUNITY: u32 = 38;`, `aura_type != 0 && …misc == aura_type`), consumed by
  `spell_math.rs:849` `effect_immune_mask` (renamed from `effect_mechanic_immune_mask`) at
  `if aura_mechanic_immune(holder, mechanic) || aura_state_immune(holder, applied_aura)`.
  Live at `world.rs:58669` inside `fn spell_effect_immunity_mask` (`world.rs:58647`), which is
  reached both from `fn creature_immune_to_spell` (`world.rs:58636`) and, importantly, from
  `world.rs:24563` `let effect_mask = effect_mask & self.spell_effect_immunity_mask(...)` — so the
  mask applies to **player** targets too (the `target.is_player()` branch returns `by_aura`, not
  `live`).
- Upstream: `classic/src/game/Entities/Unit.cpp:7685-7691` `Unit::IsImmuneToSpellEffect`'s
  `if (uint32 aura = spellInfo->EffectApplyAuraName[index]) { … m_spellImmune[IMMUNITY_STATE] … }`,
  fed by `SpellAuras.cpp:2972` `Aura::HandleAuraModStateImmunity`
  (`ApplySpellImmune(this, IMMUNITY_STATE, m_modifier.m_miscvalue, apply)`). The
  `SPELL_ATTR_NO_IMMUNITIES` pre-check (`Unit.cpp:7662`) is honoured at `world.rs:58661`.
  Reading the aura book at the point of use instead of maintaining a second list is a legitimate
  idiom translation — the steady state is identical.
- **Test: `a_state_immunity_aura_drops_the_effect_that_applies_that_aura`** (`spell_math.rs:2090`).
- Reachability (measured): 20 live rows carry aura 38 — Recklessness (13847, misc 7 = MOD_FEAR),
  Thickskull (829, misc 12 = MOD_STUN), Attract Rager (20544) / Periodic Knock Away (21737) /
  Crystal Prison (23015) / Immune Effect: Taunt & AttackMe (26602), all misc 11 = MOD_TAUNT — the
  taunt immunity raid bosses rely on. Blood Siphon (24322/24323), Axe Flurry (24018), Healer
  Champion (21561).

## DISPATCH_COVERAGE_AURAS#F28 — aura 40 `SPELL_AURA_DAMAGE_IMMUNITY`

**Verdict: PARTIAL — stays OPEN**

What landed (the damage gate — the larger half):
- `spell_math.rs:1024` `pub(crate) fn damage_school_immune`
  (`const DAMAGE_IMMUNITY: u32 = 40;`, `school_mask_immune(auras, mask) || …kind == 40 && misc & mask != 0`),
  exposed as `aura_state.rs:98` `AuraState::damage_immune_mask`. Three live gates now read it
  instead of the aura-39-only `school_immune`:
  `world.rs:25049` (the spell damage-log gate), `world.rs:37239` (the direct-damage gate),
  `world.rs:37371` (the `apply_damage` chokepoint).
  Correctly **not** folded into the spell-level immunity check — `school_mask_immune` remains the
  one `fn school_immune` (`world.rs:58569`) uses.
- Upstream: `classic/src/game/Entities/Unit.cpp:7601-7616` `Unit::IsImmuneToDamage` checks
  `m_spellImmune[IMMUNITY_SCHOOL]` then `[IMMUNITY_DAMAGE]`, in that order — exactly the Rust's
  `school_mask_immune(...) || …`.
- **Test: `a_damage_immunity_aura_zeroes_damage_of_its_schools`** (`spell_math.rs:2132`), including
  the `!school_mask_immune(&invuln, PHYSICAL)` assertion that the spell-level gate is untouched.

Why it is not FIXED — `Aura::HandleAuraModDmgImmunity` has two lines and only one is ported:
- `classic/src/game/Spells/SpellAuras.cpp:3046-3051`:
  ```
  GetTarget()->ApplySpellImmune(this, IMMUNITY_DAMAGE, m_modifier.m_miscvalue, apply);
  GetTarget()->getHostileRefManager().HandleSuppressed(apply, true);
  ```
  The second line — threat suppression — is not wired. The port already has that machinery for
  aura 39: `world.rs:55869` `fn handle_school_immunity_side_effects` inserts into
  `self.sim.threat_state.suppressed` and `world.rs:55862` `fn unit_suppresses_threat` guards
  removal. But the aura side-effect dispatch (`world.rs:55758`) has an `AURA_SCHOOL_IMMUNITY` arm
  and **no aura-40 arm** — `rg "handle_school_immunity_side_effects" crates/` = 2 hits, definition
  and the one aura-39 call. Consequence: a mob keeps swinging at a Sanctuary / Self Invulnerability
  holder instead of dropping it and re-targeting.
- Fixer shape: add a `40` arm to the same dispatch that calls the suppression half of
  `handle_school_immunity_side_effects` (the `UNIT_FLAG_IMMUNE` half belongs to aura 39 only), and
  extend `unit_suppresses_threat` to consider aura 40 so an overlapping holder is not un-suppressed
  early. Cheap; one arm plus one predicate.
- Reachability (measured): 16 live rows — Self Invulnerability (16621), Sanctuary (2351/2353/2354),
  Shadowskin (409/410/411), Blur III (863), Water Bubble (7383), Ward of Myzrael (4932), Stoneskin
  (28995, mask 127), Stun Self + Immune (28782, mask 127), Explode (25698).

## DISPATCH_COVERAGE_AURAS#F29 — aura 37 `SPELL_AURA_EFFECT_IMMUNITY`

**Verdict: OPEN — untouched by the batch**

Named in the handoff prose, absent from the diff. `effect_immune_mask` (`spell_math.rs:849`) checks
`EffectMechanic` and `EffectApplyAuraName`; it does **not** check `Effect[index]` itself.
Upstream's third list is `classic/src/game/Entities/Unit.cpp:7665-7670`:
`SpellImmuneList const& effectList = m_spellImmune[IMMUNITY_EFFECT]; for (auto itr : effectList) if (itr.type == effect) return true;`
fed by `SpellAuras.cpp:2962` `Aura::HandleAuraModEffectImmunity`. `rg "EFFECT_IMMUNITY" crates/` = 0
hits for an aura-37 constant. 13 `spell_template` rows carry it.

The shape is a one-line addition to `effect_immune_mask` mirroring `aura_state_immune` — a sibling
helper reading `kind == 37 && misc == spell.effect[index]`. Note that unlike aura 38, upstream also
runs `RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_INVULNERABILITY_BUFF_CANCELS, …)` on a
positive apply, so this one is not purely a gate.

## DISPATCH_COVERAGE_AURAS#F37 / #F38 / #F39 / #F57 — auras 185 / 187 / 188 / 184

**Verdict: FIXED (all four)**

One helper covers the set:
- Rust: `crates/world-core/src/world/combat_math.rs:178` `pub(crate) fn attacker_chance_riders`,
  with all four constants declared and each checked against `SpellAuraDefines.h:319-323`:
  `ATTACKER_MELEE_HIT = 184`, `ATTACKER_RANGED_HIT = 185`, `ATTACKER_MELEE_CRIT = 187`,
  `ATTACKER_RANGED_CRIT = 188`. The `ranged` argument picks `(188, 185)` over `(187, 184)`; the two
  sets never mix.
- Live at `world.rs:58529-58530`
  `let (crit_taken, hit_taken) = combat_math::attacker_chance_riders(self.sim.aura.book.of(victim), ranged);`
  in `fn melee_side`, consumed at `world.rs:58535` `crit_chance: crit_chance + to_f32_mod(crit_taken)`
  and `world.rs:58553` `attacker_hit: self.attacker_weapon_hit(attacker, ranged) + to_f32_mod(hit_taken)`.
  Signs verified against upstream: crit is **added** to the attacker's crit
  (`Unit.cpp:3774` `chance += victim->GetCritTakenChance(...)`, which at `Unit.cpp:3544-3557`
  switches MELEE→187 / RANGED→188), and hit is **subtracted from miss**
  (`Unit.cpp:3822` `chance -= victim->GetTotalAuraModifier(ranged ? …RANGED_HIT_CHANCE : …MELEE_HIT_CHANCE);`)
  — the Rust folds it into `attacker_hit`, and `combat.rs:303` does `miss -= side.attacker_hit`.
  The ranged branch is genuinely reachable: `world.rs:28697`
  `let mut side = self.melee_side(caster, target, spells::is_ranged(spell));` serves Auto Shot,
  Aimed Shot and wand Shoot.
- **Test: `victim_auras_shift_the_attackers_crit_and_hit`** (`combat_math.rs:582`) — covers all
  four ids, the melee/ranged non-mixing, and the empty case.
- Reachability (measured): aura 185 = 3 rows, 187 = 2, 188 = 2, **184 = 0 rows** (F57 is
  parity-only, no 1.12 carrier — port it anyway per the faithful-port rule, which the batch did).

---

# Untouched by this batch (checked, still OPEN)

| id | why it is still open |
|---|---|
| `DISPATCH_COVERAGE_AURAS#F29` | aura 37 absent from the diff — see above |
| `DISPATCH_COVERAGE_AURAS#F52` | aura 147 `MECHANIC_IMMUNITY_MASK` (`Unit.cpp:7679-7682`) has no counterpart; `effect_immune_mask` gained the 38 arm only |
| `combat__Unit_RollMeleeOutcome#F4` | ranged abilities still share the melee die; `combat.rs:321-334` zeroes parry for `ranged` but dodge still applies and there is no Deflect outcome (`rg "deflect" crates/world-core/src/combat.rs` = doc-comment hits only) |
| `combat__Unit_RollMeleeOutcome#F6` | `combat.rs:358-365` sitting-crit branch is byte-identical to pre-batch; no `CanCrit(attType)` guard |
| `DELTA_split_damage#F2` | `split_damage_redirects` untouched by the diff |

# Partial progress on a finding the batch did not own

`spells__Spell_cast_pipeline#F1` — its remaining claim is "aura-based mechanic/state/effect immunity
is never consulted for a player target … give players an aura-sourced immunity mask (MECHANIC 77 /
STATE 38 / SCHOOL 39)". One of the three, **STATE 38**, now lands for players via
`effect_immune_mask` → `spell_effect_immunity_mask` (`world.rs:58669`), whose `target.is_player()`
branch returns `by_aura` rather than the full `live` mask (the ledger's evidence saying otherwise is
stale). EFFECT 37 is still absent, and a fully-immune player still is not reported as
`SPELL_MISS_IMMUNE` because `creature_immune_to_spell` (`world.rs:58601`) returns `false` for
players outright. Stays **OPEN**; evidence refreshed.

---

# Unattributed behaviour change (no ledger row exists)

**Creature armor now honours the flat `MOD_RESISTANCE` (22) pool, both unit kinds gain the
`MOD_RESISTANCE_PCT` (101) `TOTAL_PCT` slot on armor, and player enchant armor moved from the
`BASE_VALUE` slot to `TOTAL_VALUE`.**

- Rust: `world.rs:59101` `fn victim_armor` — `pool` at `world.rs:59119-59128`
  (`modifier_total_masked(victim, 22, ARMOR_SCHOOL_BIT) + resistance_exclusive_masked(victim, ARMOR_SCHOOL_BIT)`,
  computed **outside** the creature/player match so it now applies to both), `total_pct` at
  `world.rs:59110-59114`, and the assembly at `world.rs:59161`
  `armor_value(base, base_pct, agility, pool + enchant_armor, total_pct)`
  (`spell_math.rs:359`). Pre-batch the creature arm returned `(template_armor, 0)` with the comment
  "Creature armor carries no aura pool here".
- Upstream: `classic/src/game/Entities/StatSystem.cpp:676` `Creature::UpdateArmor` and `:136`
  `Player::UpdateArmor` **both** end in `Unit::GetTotalResistanceValue(SPELL_SCHOOL_NORMAL)`
  (`Unit.cpp:9403`), whose `TOTAL_VALUE` slot is where `Aura::HandleAuraModResistance`
  (`SpellAuras.cpp`, `HandleStatModifier(UNIT_MOD_RESISTANCE_START + i, TOTAL_VALUE, …)`) puts every
  armor debuff. The enchant move is confirmed by `Player.cpp:11463`
  (`ITEM_ENCHANTMENT_TYPE_RESISTANCE` → `TOTAL_VALUE`) against `Player.cpp:7183`
  (item `Armor` → `BASE_VALUE`).
- **Test: `creature_armor_folds_the_flat_resistance_pool_like_a_player`** (`spell_math.rs:1924`).
- Reachability (measured): 260 `spell_template` effect rows carry aura 22 with the armor bit set,
  76 of them negative. Sunder Armor ranks 1-5 (7386/7405/8380/11596/11597, `−90`…`−450`), Faerie
  Fire (770/778/9749/9907/20656, up to `−505`, plus 21670 at `−2000`), Curse of Recklessness
  (704/7658/7659/11717/16231). This is the single largest live-behaviour change in the batch: before
  it, **five Sunder Armor stacks reduced a mob's armor by nothing at all.**
- Action: this needs a `BURNDOWN.tsv` row of its own. It is tracked only as `HANDOFF.md:84-85`
  ("`victim_armor` ignores aura 22 on CREATURES … (May be done — check the combat batch.)"), which
  is prose, not a ledger row. Filing it retroactively as FIXED-with-test is the honest record.

# Half-done, worth filing separately

1. **Magic-resistance enchants sit in the wrong slot.** `entities.rs:575` `equipped_resistances`
   folds `item.enchant_resistances` into the same total as `item.resistances`, and
   `world.rs:28473-28479` feeds the lot into `school_resistance_value`'s `BASE_VALUE` half.
   Upstream splits them (`Player.cpp:7188-7204` BASE vs `Player.cpp:11463` TOTAL). Differs only
   under an aura-142 `BASE_PCT` on that school. The batch got the equivalent split *right* for
   armor in the same commit, which is what makes this look like an oversight rather than a choice.
2. **No integration test for any of the wirings.** Every test the batch added is a pure-function
   unit test on the new helper. Nothing pins `victim_armor`, `victim_resistance`,
   `ranged_swing_interval`, the melee-crit arm at `world.rs:36205`, the chat override at
   `world.rs:43453`, or the three `damage_immune_mask` gates at the `MapState` level. A future
   refactor can silently unwire any of them and the suite stays green.
3. **No FAIL-first transcripts are on disk** for any of these. `HANDOFF.md:63-64` asserts the agent
   produced them; they are not in the repo. Anyone re-running the fixer gate should regenerate them
   rather than trust the assertion.

---

# Ledger rows

Note on format: the task asked for rows in `BURNDOWN.tsv` column order *and* "ready for
`just parity apply`". Those are two different shapes, so both are below. `run_apply`
(`tools/parity/src/main.rs:329-386`) reads **exactly** `id<TAB>verdict<TAB>evidence<TAB>note` and
rejects the whole file if field 1 is not a state — an 11-column row would fail on `report` being
parsed as a verdict. Use the first block with `just parity apply`; the second is the same verdicts
in `BURNDOWN.tsv` order for a manual splice, and is the only one that carries the `commit` column
(`run_apply` never writes `commit`, so `eb1d8379` must be set by the splice or by hand).

## Block A — apply-ready (`id`, `verdict`, `evidence`, `note`)

```
DELTA_resistance_auras#N1	FIXED	crates/world-core/src/world.rs:28473-28479 `victim_resistance` player arm reads `player.equipped_resistances()` at index `school-1` and feeds it as the BASE_VALUE half of `school_resistance_value` (crates/world-core/src/world/spell_math.rs:385); helper at crates/world-core/src/entities.rs:575. Upstream: Player.cpp:7188-7204 `_ApplyItemBonuses` UNIT_MOD_RESISTANCE_* BASE_VALUE + StatSystem.cpp:125 `Player::UpdateResistances` -> Unit.cpp:9403 `GetTotalResistanceValue`. Test `worn_resistance_gear_counts_against_a_spell` (spell_math.rs:1951).	Fixed by eb1d8379. Residual, file separately: `equipped_resistances` (entities.rs:575) folds enchant resistance into BASE_VALUE where upstream puts it in TOTAL_VALUE (Player.cpp:11463); differs only under an aura-142 BASE_PCT (the 25177-family Weakness debuffs). No integration test pins the wiring, only the helper.
DELTA_resistance_auras#N2	FIXED	crates/world-core/src/world.rs:28505-28509 `let total_pct = total_pct_product(masked_amounts(book.of(target), MOD_RESISTANCE_PCT, 1 << school))` with `const MOD_RESISTANCE_PCT: u32 = 101` (world.rs:28466), consumed by `school_resistance_value` (spell_math.rs:385) -> `resistance_chain` (spell_math.rs:323, incl. the `total_pct <= 0.0 -> 0` early return). Upstream: `Aura::HandleModResistancePercent` TOTAL_PCT slot -> Unit.cpp:9407/9418. Test `worn_resistance_gear_counts_against_a_spell` (spell_math.rs:1951).	Fixed by eb1d8379. Reachability measured on live vanilla.spell_template: 42 rows carry aura 101, incl. Resurrection Sickness 15007 (-75, misc 127 -> armor and every school) which every death applies, Death Wish 12328 (-20), Inspiration 15357/15359, Stoneform 20594, Soul Flame 23272 (+100).
DISPATCH_COVERAGE_AURAS#F5	FIXED	crates/world-core/src/combat.rs:93 `pub bonus_parry: f32`, consumed at combat.rs:333 `(5.0 + side.bonus_parry + diff * parry_factor).max(0.0)` in `fn avoidance`; wired live at crates/world-core/src/world.rs:58548 `bonus_parry: to_f32_mod(self.sim.aura.book.modifier_total(victim, 47, 0))` in `fn melee_side`. Upstream: Unit.cpp:3433 `GetParryChance` = (creature ? 5 : 0) + m_modParryChance, Unit.cpp:3274 `CalculateEffectiveParryChance`, StatSystem.cpp:466-482 `Player::UpdateParryPercentage` (5 + GetTotalAuraModifier(47)). Test `parry_auras_raise_the_parry_band` (combat.rs:999).	Was BLOCKED on the missing MeleeSide field; eb1d8379 added it. Reachability measured: 67 spell_template rows carry aura 47 and ALL 67 have misc 0, so `modifier_total(victim,47,0)` catches every one - Deflection (13713/13853-13856/16462-16466/19295-19301/20060-20064), Deterrence 19263, the Finesse/Specialization passives, Nimble Reflexes 3238, Increased Parry 13665/13667/13668/18063. Micro-divergence recorded, unreachable on 1.12 data: upstream returns 0 when GetParryChance() < 0.005 BEFORE the skill term (Unit.cpp:3276), the Rust clamps after it.
combat__Unit_RollMeleeOutcome#F5	FIXED	All three sub-claims closed. (a) parry aura 47: combat.rs:333 + world.rs:58548 (eb1d8379). (b) block aura 51: `block_chance_of` crates/world-core/src/world/spell_math.rs:799 (`base + all_amounts(holder, 51).sum()`) called at world.rs:58824 from `fn block_chance` - landed earlier in c368f5d1, an ancestor of eb1d8379. (c) creature dodge: world.rs:58547 `bonus_dodge: to_f32_mod(modifier_total(victim, 49, 0))` is entity-kind agnostic. Upstream StatSystem.cpp:418/475 + Unit.cpp:3429. Tests `parry_auras_raise_the_parry_band` (combat.rs:999) and `block_percent_auras_add_to_the_base_block_chance` (spell_math.rs:1786).	The ledger evidence claiming block was a flat 5.0 with no aura term was stale before this batch. The flat-5 parry/block base itself stays as the recorded UPSTREAM_SYNC acceptance; only the aura term was the gap.
DISPATCH_COVERAGE_AURAS#F20	FIXED	crates/world-core/src/world/combat_math.rs:215 `ranged_ammo_haste` (`const MOD_RANGED_AMMO_HASTE: u32 = 141`, per-aura sum, `equipped_item_class == -1 || item_fits_spell_requirements` gate, `.max()` for highest-only); live at crates/world-core/src/world.rs:59971-59979 in `fn ranged_swing_interval` (player-only arm, then `let mult = mult * attack_haste_mult([ammo])`). Upstream: SpellAuras.cpp:3945 `Aura::HandleRangedAmmoHaste` (IsPlayer guard, GetHighestAmmoMod only-highest, IsFitToSpellRequirements) -> Unit.cpp:10798 `ApplyAttackTimePercentMod(RANGED_ATTACK)`. Test `quiver_ammo_haste_takes_the_highest_fitting_amount` (world.rs:62752).	UNRESOLVED CAVEAT from HANDOFF.md:61-80: `hunter_auto_shot_repeats_then_cancels` went bimodal on this commit (2 passes ~9.5s, 1 failure at 44.5s) with aura 141 the named suspect; that 10x-on-eb1d8379 vs 10x-on-eb1d8379~1 measurement is still owed. Code review does not support the suspicion (all 12 carriers are positive haste = shorter interval). Doc/test prose error: the DB says 14824-14829 are subclassmask 8 (GUN, ammo pouches) and 29413-29418 are 262148 (BOW|CROSSBOW, quivers); the batch has the two groups swapped in comments and in the test's `for_bows` helper. Behaviour is data-driven so it is unaffected.
DISPATCH_COVERAGE_AURAS#F22	FIXED	crates/world-core/src/world/spell_math.rs:410 `flat_spell_damage_versus` (`const MOD_FLAT_SPELL_DAMAGE_VERSUS: u32 = 180`, masked by creature-type mask). Three live sites adding it raw into the pre-multiplier delta, outside the coefficient and level penalty: world.rs:24767 (direct school damage, school_damage arm only), world.rs:28216 (`persistent_tick_damage`), crates/world-core/src/world/aura_state.rs:445 (PERIODIC_DAMAGE amount in `apply_spell_auras`). Upstream: Unit.cpp:7334 `DoneTotal += GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS, creatureTypeMask)` in `SpellDamageBonusDone`; the DoT is baked once at apply per SpellAuras.cpp:3220/3264/3302. Test `flat_spell_damage_versus_counts_only_the_matching_creature_type` (spell_math.rs:1978).	Reachability measured: 9 rows - Rune of the Dawn 24198, Champion of the Dawn 29113, Holy Mightstone 24833, Increase Spell Dam Undead/Demons 21010/21011/22849/24197/28876/28890. Helper is tested; none of the three wirings is. Batch doc comment says the bonus is applied "per Aura::PeriodicTick" - wrong wording, right code (upstream also bakes it in once at apply).
DISPATCH_COVERAGE_AURAS#F23	OPEN	PARTIAL. Landed: crates/world-core/src/world/spell_math.rs:445 `forced_language` (`const MOD_LANGUAGE: u32 = 75`, first-match misc, matching `ModLangAuras.front()`), live at crates/world-core/src/world.rs:43453 in `fn player_chat`, correctly after the GM/emote universal branch; test `a_mod_language_aura_overrides_the_spoken_language` (spell_math.rs:2061). STILL MISSING: `player_chat` serves only say/yell/emote, while upstream applies the override once in HandleMessagechatOpcode (ChatHandler.cpp:154-157) for EVERY chat type in that opcode - party/raid/guild/officer/whisper/channel still send the typed language at world/group_state.rs:776, world/guild_state.rs:673, world/chat_state.rs:221 and world.rs:43673 (`rg forced_language crates/` = 1 call site). Also missing upstream's LANG_ADDON guard (ChatHandler.cpp:115-122).	Fixed by eb1d8379 for say/yell/emote only. Reachability measured: 8 rows - Curse of Tongues 1714/11719/12889/13338/15470/25195 (a warlock ability a levelling player presses), Fury of Forgewright 15494, Speak Draconic 23758. The party/raid gap is the case that actually shows in play. The addon gap is latent on a stock client (1.12 SendAddonMessage has no SAY channel) but this repo drives chat directly from the bot stack.
DISPATCH_COVERAGE_AURAS#F24	FIXED	crates/world-core/src/world/spell_math.rs:432 `crit_percent_versus` (`const MOD_CRIT_PERCENT_VERSUS: u32 = 169`). Two live paths: crates/world-core/src/world/aura_state.rs:159 inside `AuraState::crit_amount`, added to the school-masked MOD_CRIT_DAMAGE_BONUS total feeding `spell_crit_amount` (the batch changed the signature from an unused `_victim` to `victim_creature_type_mask`; all three callers world.rs:24828/24837/24847 now pass `self.creature_type_mask(target)`); and crates/world-core/src/world.rs:36205-36216, a new `else if outcome == MeleeOutcome::Crit` arm doing `outcome.damage_factor() * (1.0 + to_f32_mod(versus) * 0.01)`. Upstream: Unit.cpp:3589 in `GetCritMultiplier` (Unit.cpp:3566), reached from both CalculateCritAmount overloads (Unit.cpp:3614 and Unit.cpp:3630 melee, spell=nullptr -> x2 base). Test `crit_percent_versus_counts_only_the_matching_creature_type` (spell_math.rs:2017) incl. the x2 -> x2.1 melee assertion.	Reachability measured: 6 rows, all weapon enchants a levelling player applies - Humanoid Slaying 19151/19152/19153 (misc 64), Monster Slaying 24293/24294/24295 (misc 19). Upstream really does scale the crit MULTIPLIER, not the crit CHANCE, despite the aura name; ported bug-for-bug as required. The melee arm's omission of MOD_CRIT_DAMAGE_BONUS (163) is not a gap: 0 spell_template rows carry aura 163 and upstream marks it HandleUnused. No test covers the world.rs:36205 melee wiring itself.
DISPATCH_COVERAGE_AURAS#F25	FIXED	crates/world-core/src/world/spell_math.rs:882 `aura_state_immune` (`const STATE_IMMUNITY: u32 = 38`, `aura_type != 0 && misc == aura_type`), consumed by spell_math.rs:849 `effect_immune_mask` (renamed from `effect_mechanic_immune_mask`) at `if aura_mechanic_immune(holder, mechanic) || aura_state_immune(holder, applied_aura)`. Live at crates/world-core/src/world.rs:58669 in `fn spell_effect_immunity_mask`, reached from `creature_immune_to_spell` (world.rs:58636) and from world.rs:24563 `effect_mask & self.spell_effect_immunity_mask(...)`, so it binds on PLAYER targets too (the `target.is_player()` branch returns `by_aura`, not `live`). SPELL_ATTR_NO_IMMUNITIES honoured at world.rs:58661. Upstream: Unit.cpp:7685-7691 `IsImmuneToSpellEffect`'s EffectApplyAuraName arm over m_spellImmune[IMMUNITY_STATE], fed by SpellAuras.cpp:2972 `HandleAuraModStateImmunity`. Test `a_state_immunity_aura_drops_the_effect_that_applies_that_aura` (spell_math.rs:2090).	The finding's stated gap (holder-side immunity, no m_spellImmune[IMMUNITY_STATE] equivalent) is exactly what landed; the caster-side CC-purge half was already ported. Reading the aura book at point of use instead of a second list is a sound idiom translation - identical steady state. Reachability measured: 20 live rows - Recklessness 13847 (misc 7 MOD_FEAR), Thickskull 829 (misc 12 MOD_STUN), and the taunt-immunity set Attract Rager 20544 / Periodic Knock Away 21737 / Crystal Prison 23015 / Immune Effect: Taunt & AttackMe 26602 (misc 11 MOD_TAUNT).
DISPATCH_COVERAGE_AURAS#F28	OPEN	PARTIAL. Landed (the damage gate): crates/world-core/src/world/spell_math.rs:1024 `damage_school_immune` (`const DAMAGE_IMMUNITY: u32 = 40`, `school_mask_immune(auras, mask) || kind == 40 && misc & mask != 0`), exposed as crates/world-core/src/world/aura_state.rs:98 `AuraState::damage_immune_mask`, now read by all three damage gates - world.rs:25049, world.rs:37239, world.rs:37371 (`apply_damage` chokepoint) - while the spell-level gate `fn school_immune` (world.rs:58569) correctly still uses `school_mask_immune`. Matches Unit.cpp:7601-7616 `IsImmuneToDamage` (IMMUNITY_SCHOOL then IMMUNITY_DAMAGE). Test `a_damage_immunity_aura_zeroes_damage_of_its_schools` (spell_math.rs:2132). STILL MISSING: `Aura::HandleAuraModDmgImmunity` (SpellAuras.cpp:3046-3051) has two lines and only the ApplySpellImmune one is ported - `getHostileRefManager().HandleSuppressed(apply, true)` is not wired. The machinery exists for aura 39 (world.rs:55869 `handle_school_immunity_side_effects` -> `sim.threat_state.suppressed`, guard `unit_suppresses_threat` world.rs:55862) but the aura side-effect dispatch at world.rs:55758 has an AURA_SCHOOL_IMMUNITY arm and no aura-40 arm.	Consequence of the remainder: a mob keeps swinging at a Sanctuary / Self Invulnerability holder instead of dropping it and re-targeting. Fixer shape: add a 40 arm to the world.rs:55758 dispatch calling only the suppression half (UNIT_FLAG_IMMUNE belongs to aura 39), and extend `unit_suppresses_threat` to consider aura 40 so an overlapping holder is not un-suppressed early. Reachability measured: 16 live rows - Self Invulnerability 16621, Sanctuary 2351/2353/2354, Shadowskin 409/410/411, Blur III 863, Water Bubble 7383, Ward of Myzrael 4932, Stoneskin 28995 (mask 127), Stun Self + Immune 28782 (mask 127), Explode 25698.
DISPATCH_COVERAGE_AURAS#F29	OPEN	Untouched by eb1d8379 despite being named in the handoff prose. `effect_immune_mask` (crates/world-core/src/world/spell_math.rs:849) checks EffectMechanic and EffectApplyAuraName only; it never checks `Effect[index]` itself. Upstream's third list is Unit.cpp:7665-7670 `SpellImmuneList const& effectList = m_spellImmune[IMMUNITY_EFFECT]; for (auto itr : effectList) if (itr.type == effect) return true;`, fed by SpellAuras.cpp:2962 `Aura::HandleAuraModEffectImmunity`. `rg "EFFECT_IMMUNITY" crates/` = 0 hits for an aura-37 constant.	Shape: a sibling of `aura_state_immune` reading `kind == 37 && misc == spell.effect[index]`, added to the same `effect_immune_mask` loop. Unlike aura 38 this one is not purely a gate - upstream also runs RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_INVULNERABILITY_BUFF_CANCELS) on a positive apply. Reachability measured: 13 spell_template rows.
DISPATCH_COVERAGE_AURAS#F37	FIXED	crates/world-core/src/world/combat_math.rs:178 `attacker_chance_riders` declares `ATTACKER_RANGED_HIT: u32 = 185` (checked against SpellAuraDefines.h:320) and returns it as the `hit` half when `ranged`. Live at crates/world-core/src/world.rs:58529-58530, consumed at world.rs:58553 `attacker_hit: self.attacker_weapon_hit(attacker, ranged) + to_f32_mod(hit_taken)`; combat.rs:303 does `miss -= side.attacker_hit`, matching upstream's Unit.cpp:3822 `chance -= victim->GetTotalAuraModifier(ranged ? SPELL_AURA_MOD_ATTACKER_RANGED_HIT_CHANCE : ...)`. The ranged branch is reachable: world.rs:28697 `self.melee_side(caster, target, spells::is_ranged(spell))` serves Auto Shot / Aimed Shot / wand Shoot. Test `victim_auras_shift_the_attackers_crit_and_hit` (combat_math.rs:582).	Reachability measured: 3 spell_template rows carry aura 185 (Heightened Senses). Sign verified: a negative amount makes the attacker miss MORE, as upstream subtracts it from the miss chance.
DISPATCH_COVERAGE_AURAS#F38	FIXED	crates/world-core/src/world/combat_math.rs:178 `attacker_chance_riders` declares `ATTACKER_MELEE_CRIT: u32 = 187` (checked against SpellAuraDefines.h:322) and returns it as the `crit` half when not `ranged`. Live at crates/world-core/src/world.rs:58529-58530, consumed at world.rs:58535 `crit_chance: crit_chance + to_f32_mod(crit_taken)`. Upstream: Unit.cpp:3774 `chance += victim->GetCritTakenChance(...)` whose MELEE arm is Unit.cpp:3553 `GetTotalAuraModifier(SPELL_AURA_MOD_ATTACKER_MELEE_CRIT_CHANCE)`. Test `victim_auras_shift_the_attackers_crit_and_hit` (combat_math.rs:582).	Reachability measured: 2 spell_template rows (Sleight of Hand). The melee and ranged sets are kept disjoint by the `ranged` selector, and the test pins that a ranged-only aura does not touch a melee swing.
DISPATCH_COVERAGE_AURAS#F39	FIXED	crates/world-core/src/world/combat_math.rs:178 `attacker_chance_riders` declares `ATTACKER_RANGED_CRIT: u32 = 188` (checked against SpellAuraDefines.h:323) and returns it as the `crit` half when `ranged`. Live at crates/world-core/src/world.rs:58529-58530 -> world.rs:58535. Upstream: Unit.cpp:3556 `GetTotalAuraModifier(SPELL_AURA_MOD_ATTACKER_RANGED_CRIT_CHANCE)` in `GetCritTakenChance`, added at Unit.cpp:3774. Test `victim_auras_shift_the_attackers_crit_and_hit` (combat_math.rs:582).	Reachability measured: 2 spell_template rows (Sleight of Hand). Reached through world.rs:28697's `melee_side(caster, target, spells::is_ranged(spell))`.
DISPATCH_COVERAGE_AURAS#F57	FIXED	crates/world-core/src/world/combat_math.rs:178 `attacker_chance_riders` declares `ATTACKER_MELEE_HIT: u32 = 184` (checked against SpellAuraDefines.h:319) and returns it as the `hit` half when not `ranged`. Live at crates/world-core/src/world.rs:58529-58530 -> world.rs:58553 -> combat.rs:303 `miss -= side.attacker_hit`. Upstream: Unit.cpp:3822's `SPELL_AURA_MOD_ATTACKER_MELEE_HIT_CHANCE` branch. Test `victim_auras_shift_the_attackers_crit_and_hit` (combat_math.rs:582) covers the melee-hit id explicitly.	Reachability measured: 0 spell_template rows carry aura 184 in 1.12 - this is parity-only, no live carrier. Ported anyway, which is the right call under the faithful-port rule.
spells__Spell_cast_pipeline#F1	OPEN	Three of four claims now closed; one and a half remain. CLOSED EARLIER: (a) school immunity is classified in the hit roll (`spell_hit_result` returns SpellMissInfo::Immune2, routed into the SPELL_GO miss list); (b) the phantom damage log is gone - the SMSG_SPELLNONMELEEDAMAGELOG build sits inside `if !immune`, and as of eb1d8379 that gate is `self.sim.aura.damage_immune_mask(target, 1 << spell.school)` at crates/world-core/src/world.rs:25049. CLOSED BY eb1d8379: (c) STATE_IMMUNITY (38) now binds on a PLAYER target - `effect_immune_mask` (crates/world-core/src/world/spell_math.rs:849) is called from `spell_effect_immunity_mask` (world.rs:58669) whose `target.is_player()` branch returns `by_aura`, not the full `live` mask; the ledger's prior evidence saying it early-returns `live` is stale. STILL OPEN: EFFECT_IMMUNITY (37) has no counterpart at all (see DISPATCH_COVERAGE_AURAS#F29), and a fully aura-immune PLAYER is still not reported as SPELL_MISS_IMMUNE because `creature_immune_to_spell` (world.rs:58601) returns false for players outright.	Remaining scope is now narrow: route the player case through the same immunity classification `school_immune` already gets in `spell_hit_result`, and add the aura-37 arm. Partial fix, so OPEN per the evidence bar.
```

## Block B — same verdicts in `BURNDOWN.tsv` column order

`id`, `report`, `title`, `sev`, `tier`, `subsystem`, `target`, `state`, `evidence`, `commit`, `note`
— evidence and note are abbreviated here; take the authoritative long forms from Block A.

```
DELTA_resistance_auras#N1	DELTA_resistance_auras	Combat path ignores player gear/base resistance	minor	P0	delta		FIXED	world.rs:28473-28479 `victim_resistance` player arm reads `equipped_resistances()[school-1]` into `school_resistance_value`'s BASE_VALUE (spell_math.rs:385); upstream Player.cpp:7188-7204 + Unit.cpp:9403. Test `worn_resistance_gear_counts_against_a_spell` (spell_math.rs:1951).	eb1d8379	Residual: enchant resistance sits in BASE_VALUE where upstream uses TOTAL_VALUE (Player.cpp:11463) - file separately. No integration test.
DELTA_resistance_auras#N2	DELTA_resistance_auras	Combat path omits MOD_RESISTANCE_PCT (aura 101)	minor	P0	delta		FIXED	world.rs:28505-28509 total_pct_product(masked_amounts(target, 101, 1<<school)) -> school_resistance_value (spell_math.rs:385) -> resistance_chain (spell_math.rs:323); upstream HandleModResistancePercent + Unit.cpp:9407/9418. Test `worn_resistance_gear_counts_against_a_spell` (spell_math.rs:1951).	eb1d8379	42 spell_template rows; Resurrection Sickness 15007 (-75, misc 127) applies on every death.
DISPATCH_COVERAGE_AURAS#F5	DISPATCH_COVERAGE_AURAS	aura 47 `SPELL_AURA_MOD_PARRY_PERCENT` is not implemented	major	P0	dispatch	crates/world-core/src/combat.rs	FIXED	combat.rs:93 `bonus_parry` -> combat.rs:333 `(5.0 + side.bonus_parry + diff * parry_factor)`; wired world.rs:58548 `modifier_total(victim, 47, 0)`. Upstream Unit.cpp:3433/3274 + StatSystem.cpp:466-482. Test `parry_auras_raise_the_parry_band` (combat.rs:999).	eb1d8379	Was BLOCKED on the missing field. 67 rows, all misc 0. Micro-divergence: upstream's `< 0.005` early return precedes the skill term; unreachable on 1.12 data.
combat__Unit_RollMeleeOutcome#F5	combat__Unit_RollMeleeOutcome	Parry/block base omits *_PERCENT aura contributions	minor	P0	combat	crates/world-core/src/combat.rs	FIXED	parry combat.rs:333 + world.rs:58548 (eb1d8379); block `block_chance_of` spell_math.rs:799 called at world.rs:58824 (landed in ancestor c368f5d1); creature dodge world.rs:58547. Tests `parry_auras_raise_the_parry_band` (combat.rs:999), `block_percent_auras_add_to_the_base_block_chance` (spell_math.rs:1786).	eb1d8379	Ledger evidence about block being a flat 5.0 was stale pre-batch. Flat-5 base itself stays ACK'd.
DISPATCH_COVERAGE_AURAS#F20	DISPATCH_COVERAGE_AURAS	aura 141 `SPELL_AURA_MOD_RANGED_AMMO_HASTE` is not implemented	minor	P0	dispatch		FIXED	combat_math.rs:215 `ranged_ammo_haste` (highest-fitting only) live at world.rs:59971-59979 in `ranged_swing_interval`; upstream SpellAuras.cpp:3945 + Unit.cpp:10798. Test `quiver_ammo_haste_takes_the_highest_fitting_amount` (world.rs:62752).	eb1d8379	UNRESOLVED: HANDOFF.md:61-80 bimodal `hunter_auto_shot_repeats_then_cancels` measurement still owed. Doc/test swap bow vs gun rank groups (cosmetic).
DISPATCH_COVERAGE_AURAS#F22	DISPATCH_COVERAGE_AURAS	aura 180 `SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS` is not implemented	minor	P0	dispatch		FIXED	spell_math.rs:410 `flat_spell_damage_versus` live at world.rs:24767, world.rs:28216, aura_state.rs:445; upstream Unit.cpp:7334 + SpellAuras.cpp:3220/3264/3302. Test `flat_spell_damage_versus_counts_only_the_matching_creature_type` (spell_math.rs:1978).	eb1d8379	9 rows (Rune of the Dawn 24198, Champion of the Dawn 29113, the Increase Spell Dam ranks). Helper tested; no wiring test.
DISPATCH_COVERAGE_AURAS#F23	DISPATCH_COVERAGE_AURAS	aura 75 `SPELL_AURA_MOD_LANGUAGE` is not implemented	minor	P0	dispatch	crates/world-core/src/world.rs	OPEN	PARTIAL: spell_math.rs:445 `forced_language` live only at world.rs:43453 (say/yell/emote). Party/raid group_state.rs:776, guild guild_state.rs:673, channels chat_state.rs:221, whisper world.rs:43673 still send the typed language; upstream overrides all of them at ChatHandler.cpp:154-157. LANG_ADDON guard (ChatHandler.cpp:115-122) not ported. Test `a_mod_language_aura_overrides_the_spoken_language` (spell_math.rs:2061).	eb1d8379	8 rows; Curse of Tongues is the live carrier and the party/raid gap is the visible case.
DISPATCH_COVERAGE_AURAS#F24	DISPATCH_COVERAGE_AURAS	aura 169 `SPELL_AURA_MOD_CRIT_PERCENT_VERSUS` is not implemented	minor	P0	dispatch		FIXED	spell_math.rs:432 `crit_percent_versus` live at aura_state.rs:159 (spell crit) and world.rs:36205-36216 (melee crit); upstream Unit.cpp:3589 in `GetCritMultiplier`, both CalculateCritAmount overloads. Test `crit_percent_versus_counts_only_the_matching_creature_type` (spell_math.rs:2017).	eb1d8379	6 rows (Humanoid/Monster Slaying enchants). Aura 163 omission is not a gap: 0 rows, HandleUnused upstream. No test for the melee wiring.
DISPATCH_COVERAGE_AURAS#F25	DISPATCH_COVERAGE_AURAS	aura 38 `SPELL_AURA_STATE_IMMUNITY` only partially implemented	minor	P0	dispatch	crates/world-core/src/world/spell_math.rs	FIXED	spell_math.rs:882 `aura_state_immune` -> spell_math.rs:849 `effect_immune_mask` -> world.rs:58669 `spell_effect_immunity_mask` (binds on players via world.rs:24563); upstream Unit.cpp:7685-7691 + SpellAuras.cpp:2972. Test `a_state_immunity_aura_drops_the_effect_that_applies_that_aura` (spell_math.rs:2090).	eb1d8379	20 live rows incl. the misc-11 taunt-immunity set (20544/21737/23015/26602) and Recklessness 13847.
DISPATCH_COVERAGE_AURAS#F28	DISPATCH_COVERAGE_AURAS	aura 40 `SPELL_AURA_DAMAGE_IMMUNITY` is not implemented	minor	P0	dispatch		OPEN	PARTIAL: damage gate done - spell_math.rs:1024 `damage_school_immune` / aura_state.rs:98 `damage_immune_mask` at world.rs:25049, 37239, 37371; matches Unit.cpp:7601-7616. Test `a_damage_immunity_aura_zeroes_damage_of_its_schools` (spell_math.rs:2132). MISSING: `HandleAuraModDmgImmunity`'s second line `getHostileRefManager().HandleSuppressed(apply, true)` (SpellAuras.cpp:3046-3051); world.rs:55758 dispatch has an aura-39 arm only.	eb1d8379	A Sanctuary / Self Invulnerability holder still holds aggro. 16 live rows.
DISPATCH_COVERAGE_AURAS#F29	DISPATCH_COVERAGE_AURAS	aura 37 `SPELL_AURA_EFFECT_IMMUNITY` is not implemented	minor	P0	dispatch		OPEN	Untouched by eb1d8379. `effect_immune_mask` (spell_math.rs:849) checks EffectMechanic and EffectApplyAuraName, never `Effect[index]`; upstream's third list is Unit.cpp:7665-7670 fed by SpellAuras.cpp:2962. `rg "EFFECT_IMMUNITY" crates/` = 0 hits.		13 rows. Not purely a gate: upstream also purges INVULNERABILITY_BUFF_CANCELS auras on a positive apply.
DISPATCH_COVERAGE_AURAS#F37	DISPATCH_COVERAGE_AURAS	aura 185 `SPELL_AURA_MOD_ATTACKER_RANGED_HIT_CHANCE` is not implemented	minor	P0	dispatch		FIXED	combat_math.rs:178 `attacker_chance_riders` (185 checked vs SpellAuraDefines.h:320) live at world.rs:58529-58530 -> world.rs:58553 -> combat.rs:303 `miss -= attacker_hit`; upstream Unit.cpp:3822. Ranged path reachable via world.rs:28697. Test `victim_auras_shift_the_attackers_crit_and_hit` (combat_math.rs:582).	eb1d8379	3 rows (Heightened Senses). Sign verified against upstream's subtraction from miss.
DISPATCH_COVERAGE_AURAS#F38	DISPATCH_COVERAGE_AURAS	aura 187 `SPELL_AURA_MOD_ATTACKER_MELEE_CRIT_CHANCE` is not implemented	minor	P0	dispatch		FIXED	combat_math.rs:178 (187 vs SpellAuraDefines.h:322) live at world.rs:58529-58530 -> world.rs:58535 `crit_chance + to_f32_mod(crit_taken)`; upstream Unit.cpp:3553 + 3774. Test `victim_auras_shift_the_attackers_crit_and_hit` (combat_math.rs:582).	eb1d8379	2 rows (Sleight of Hand). Melee/ranged sets kept disjoint and pinned by the test.
DISPATCH_COVERAGE_AURAS#F39	DISPATCH_COVERAGE_AURAS	aura 188 `SPELL_AURA_MOD_ATTACKER_RANGED_CRIT_CHANCE` is not implemented	minor	P0	dispatch		FIXED	combat_math.rs:178 (188 vs SpellAuraDefines.h:323) live at world.rs:58529-58530 -> world.rs:58535; upstream Unit.cpp:3556 + 3774. Test `victim_auras_shift_the_attackers_crit_and_hit` (combat_math.rs:582).	eb1d8379	2 rows (Sleight of Hand).
DISPATCH_COVERAGE_AURAS#F57	DISPATCH_COVERAGE_AURAS	aura 184 `SPELL_AURA_MOD_ATTACKER_MELEE_HIT_CHANCE` is not implemented	minor	P0	dispatch		FIXED	combat_math.rs:178 (184 vs SpellAuraDefines.h:319) live at world.rs:58529-58530 -> world.rs:58553 -> combat.rs:303; upstream Unit.cpp:3822. Test `victim_auras_shift_the_attackers_crit_and_hit` (combat_math.rs:582).	eb1d8379	0 spell_template rows in 1.12 - parity-only, ported anyway per the faithful-port rule.
spells__Spell_cast_pipeline#F1	spells__Spell_cast_pipeline	immune target reported as a hit (no SPELL_MISS_IMMUNE), damage log shows phantom damage	major	P0	spells	crates/world-core/src/world.rs	OPEN	Three of four claims closed. New in eb1d8379: STATE_IMMUNITY (38) binds on player targets - `effect_immune_mask` (spell_math.rs:849) via `spell_effect_immunity_mask` (world.rs:58669), whose `is_player()` branch returns `by_aura` not `live` (prior evidence stale); damage-log gate now `damage_immune_mask` (world.rs:25049). STILL OPEN: aura 37 absent, and a fully aura-immune player is not reported SPELL_MISS_IMMUNE (`creature_immune_to_spell` world.rs:58601 returns false for players).	eb1d8379	Partial fix, so OPEN. Remaining scope narrow: player case through the same classification `school_immune` gets in `spell_hit_result`, plus the aura-37 arm.
```

## Not emitted, needs a human decision

- **A new row for the creature-armor / aura-101-on-armor / enchant-slot change.** There is no
  `BURNDOWN.tsv` id for it, and this triage is read-only, so no id is invented here. Suggested:
  file under `combat__Unit_MeleeDamageBonus` or `DELTA_resistance_auras` as a new `#N3`, state
  `FIXED`, commit `eb1d8379`, evidence `world.rs:59101 fn victim_armor` /
  `spell_math.rs:359 armor_value`, test
  `creature_armor_folds_the_flat_resistance_pool_like_a_player` (`spell_math.rs:1924`).
- **A new row for the magic-resistance enchant slot** (item 1 under "Half-done").
