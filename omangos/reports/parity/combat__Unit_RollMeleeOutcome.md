---
area: combat (melee hit table)
slice: Unit::RollMeleeOutcomeAgainst + CalculateEffective{Miss,Dodge,Parry,Block,Crit}Chance + Get{Dodge,Parry,Block}Chance + Can*InCombat gates
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1-F3, F6-F14 FIXED — F12 landed 2026-08-01 once the DB load path was in scope;
  F4/F5 remain open)
checked: 2026-08-01
rechecked: 2026-08-01 (combat.rs + world.rs pass: F10/F11 landed, F12 re-escalated with the real
  blocker identified, F13/F14 newly found and fixed)
rechecked: 2026-08-01 (damageschool dispatch: F12 FIXED end-to-end — creature_template.damageschool
  now loads onto `Creature`, feeds `MeleeSide`, and the white-swing miss arm honours the reference's
  INTEGER division)
---

# Summary
The melee hit-table port (`crates/world-core/src/combat.rs` `roll_melee`/`avoidance`/`roll_ability_hit`,
fed by `world.rs::melee_side`) reproduces the band ordering, the sitting-crit short-circuit, the
behind-arc/stunned gates, the dual-wield +19% miss, the per-class agility→crit and agility→dodge
curves, and the base-dodge table faithfully. Three real divergences in the skill-difference math:
(1) the miss formula beyond a 10-point deficit uses a 0.2/point factor instead of the reference's
0.6/point (1% vs 3% per level) — a large under-statement of miss against high-level creatures;
(2) the crushing-blow band is not gated on the >=15-skill-deficit threshold, so it leaks 1-13%
crush at deficits 8-14 where the reference yields zero; (3) the glancing band omits the
victim-level>10 gate. Two lower-severity gaps: `roll_ability_hit` is reused verbatim for
RANGED-class abilities (dodge/parry should not apply, and DEFLECT is never produced), and the
flat-5 parry/block base (documented as intentional in the ledger) omits the
parry/block-percent aura contribution. The agility coefficient constants were verified
line-by-line against Player.cpp / StatSystem.cpp and are all correct.

# Findings

## F1: Miss beyond 10-point skill deficit uses 0.2/point, reference uses 0.6/point [severity: major]
- C++: src/game/Entities/Unit.cpp:3806-3820 (`CalculateEffectiveMissChance`). For a non-player
  victim with `difference > 10`: `chance += 10*0.1` (=1.0), `difference -= 10`, then
  `chance += difference*0.2` (line 3815) AND `chance += difference*factor` with `factor = 0.4`
  (line 3820). Net beyond-10 term = `1.0 + (diff-10)*0.2 + (diff-10)*0.4 = 1.0 + (diff-10)*0.6`.
  The inline comment confirms "final @ 3% per level" (0.6/skill-point x 5 skill/level = 3%/level).
- Rust: crates/world-core/src/combat.rs:174-178 (`avoidance`). The beyond-10 arm is
  `miss += 1.0 + (diff - 10.0) * 0.2;` — only the single 0.2 term, missing the second 0.4 term.
  This yields 1%/level instead of 3%/level.
- Difference: a level-1 player (weapon skill 5) auto-attacking a level-10 creature (defense 50)
  has diff = 45. C++ miss = 5 + 1.0 + (45-10)*0.6 = 5 + 1.0 + 21.0 = 27.0%. Rust miss =
  5 + 1.0 + (45-10)*0.2 = 5 + 1.0 + 7.0 = 13.0%. The Rust player connects roughly 14 percentage
  points more often than vanilla against a much-higher-level mob. (The accompanying `difference > 10`
  -> 1% floor at Unit.cpp:3838 is also absent, but it is moot because miss is already large positive
  in that regime.)
- Suggested fix: in the beyond-10 arm, add the second factor — `miss += 1.0 + (diff - 10.0) * 0.6;`
  (equivalently keep the 0.2 line and apply a 0.4 factor to `diff-10` as the reference does).
- Resolution: done as suggested (2026-06-14), re-verified 2026-08-02. `avoidance` now reads
  `if diff > 10.0 { miss += 1.0 + (diff - 10.0) * 0.6; miss_difference = diff - 10.0; }`
  (`crates/world-core/src/combat.rs:403-406`), the first of the two spellings the suggestion offered.
  The doc comment at `combat.rs:396-398` records the arithmetic: 0.6 per skill point is the sum of
  the reference's `difference * 0.2` (Unit.cpp:3815) and `difference * factor` with `factor = 0.4`
  (Unit.cpp:3820), i.e. 3% per level at 5 skill/level. The parenthetical this finding dismissed as
  "moot" — the `difference > 10` 1% floor — was later found NOT to be moot and is filed and fixed as
  F8; `miss_difference` above is the in-place `difference -= 10` that F8's floor reads.

## F2: Crushing-blow band not gated on >=15-point deficit [severity: major]
- C++: src/game/Entities/Unit.cpp:3323-3335 (`CalculateEffectiveCrushChance`). `deficit =
  weaponskill - min(defense, cap)`; crush is added ONLY `if (deficit >= 15)`, as
  `(2*deficit) - 15`.
- Rust: crates/world-core/src/combat.rs:248-252 (`roll_melee`). Crush =
  `((-diff) * 2.0 - 15.0).max(0.0)` with no `deficit >= 15` gate; `-diff` is the deficit.
- Difference: at deficit = 10 (e.g. a level-12 creature, weapon skill 60, vs a level-10 player,
  defense 50), C++ crush = 0% (gate not met); Rust crush = `20 - 15 = 5%`. At deficit = 14 Rust
  gives 13% where C++ gives 0%. The `.max(0.0)` only zeroes the band below deficit 7.5, so the
  entire 8-14 deficit window leaks crush the reference withholds. At deficit >= 15 the two agree.
- Suggested fix: compute `deficit = attacker_skill - victim_defense` and only set a nonzero crush
  when `deficit >= 15`, then `crush = 2*deficit - 15`.
- Resolution: done exactly as suggested (2026-06-14), re-verified 2026-08-02. `roll_melee` now reads
  `let deficit = -diff; let crush = if !side.attacker_is_player && side.victim_is_player && deficit
  >= 15.0 { deficit * 2.0 - 15.0 } else { 0.0 };`
  (`crates/world-core/src/combat.rs:619-624`) — the `.max(0.0)` that used to stand in for the gate is
  gone, so the whole 8-14 deficit window this finding measured now yields 0, matching
  `CalculateEffectiveCrushChance`'s `if (deficit >= 15) chance += ((2 * deficit) - 15);`
  (Unit.cpp:3331-3333).

## F3: Glancing band omits the victim-level > 10 gate [severity: minor]
- C++: src/game/Entities/Unit.cpp:3147-3150 (`CanGlanceInCombat`): requires
  `victim->GetLevelForTarget(this) > 10` in addition to the player-vs-creature check.
- Rust: crates/world-core/src/combat.rs:239-243 (`roll_melee`). Glance is enabled solely on
  `attacker_is_player && !victim_is_player`; no victim-level check (`MeleeSide` carries no level).
- Difference: a player attacking a level <= 10 creature receives glancing blows (10% + skill term)
  that vanilla suppresses entirely. Damage-output skew on low-level mobs only.
- Suggested fix: thread the victim's effective level into `MeleeSide` and gate the glance band on
  `victim_level > 10`.
- Resolution: done exactly as suggested (2026-06-14), re-verified 2026-08-02. `MeleeSide` carries
  `victim_level: u8` (`crates/world-core/src/combat.rs:128-130`, documented against
  `CanGlanceInCombat`'s `GetLevelForTarget(this) > 10`), filled by `MapState::melee_side` off the
  victim entity, and the glance band is
  `if side.attacker_is_player && !side.victim_is_player && side.victim_level > 10 {
  effective_glance_chance(side) } else { 0.0 }` (`combat.rs:608-612`). Pinned by
  `combat::tests::glancing_is_suppressed_against_level_ten_and_below`. (This bullet replaces the
  detached `## Resolution (F3)` section, which is now folded into the fix-history note at the foot
  of the report.)

## F4: roll_ability_hit reused for RANGED abilities applies dodge/parry and never deflects [severity: major — raised from minor 2026-08-01] [reachability: 237 live RANGED-class spells] [OPEN — needs world.rs]
- C++: src/game/Entities/Unit.cpp:2844-2882 (`MeleeSpellHitResult`) with the
  `CanDodgeAbility`/`CanParryAbility`/`CanDeflectAbility` gates (3162-3241): a
  `SPELL_DAMAGE_CLASS_RANGED` ability can be neither dodged nor parried (both require
  `DmgClass == SPELL_DAMAGE_CLASS_MELEE`); it instead rolls a DEFLECT band
  (`CalculateAbilityDeflectChance`). Parry is also forced to 0 for `RANGED_ATTACK`
  (`CalculateEffectiveParryChance`:3271-3272).
- Rust: crates/world-core/src/world.rs:14618-14631 routes both `DAMAGE_CLASS_MELEE` and
  `DAMAGE_CLASS_RANGED` through `combat::roll_ability_hit` (combat.rs:309-333), which always rolls
  the shared `avoidance` dodge+parry+block bands and has no DEFLECT variant in `SpellAvoid`.
- Difference: a ranged-class creature ability is dodgeable/parriable in the port but not in vanilla,
  and can never report a deflect. No ranged-ability content is in scope today (KNOWN: "ranged
  auto-shot (no hunters yet)"), so observably dormant, but the code path is wrong for any future
  ranged ability.
- Suggested fix: branch the ability die by damage class — zero dodge/parry for RANGED and add a
  DEFLECT band — or restrict `roll_ability_hit` to MELEE and handle RANGED separately.
- **F4 re-assessment — 2026-08-01: the "dormant" verdict is WITHDRAWN, severity raised to major.**
The 2026-06-14 note deferred F4 as "fully dormant … speculative infrastructure for non-existent
content". That was wrong on both halves, measured against the oracle and the live DB today. It is
**OPEN and escalated**, not deferred; the remaining edits land in `crates/world-core/src/world.rs`
(a `MeleeSide` field + the `SpellAvoid` match arm), which this pass does not own.

1. **`SPELL_DAMAGE_CLASS_RANGED` ability content is not "non-existent": there are 237 such rows in
   `vanilla.spell_template`,** including every hunter shot. `CanDodgeAbility` (`Unit.cpp:3162-3170`)
   bails on `ability->DmgClass != SPELL_DAMAGE_CLASS_MELEE`, so **none** of them can be dodged
   upstream; the port routes all of them through `combat::roll_ability_hit`
   (`world.rs:28998`, the `DAMAGE_CLASS_MELEE | DAMAGE_CLASS_RANGED` arm) which always opens the
   shared dodge band. Every Aimed Shot / Multi-Shot / Arcane Shot in the port is dodgeable and
   should not be.
2. **The port's ranged predicate is the wrong one.** `MeleeSide::ranged` is filled from
   `spells::is_ranged(spell)` = `SPELL_ATTR_USES_RANGED_SLOT` (attribute bit 1), not from
   `DmgClass == SPELL_DAMAGE_CLASS_RANGED`. Measured: **57 of the 237 RANGED-class spells do not
   carry the ranged-slot attribute** — Blind (**2094**), Pulverize (2676), Throw Rock (4164/4165),
   Sling Dirt (6530), Net (6533), Southsea Cannon Fire (6252)… For those 57 the port also opens a
   **parry** band, where `CanParryAbility` (`Unit.cpp:3173-3188`) refuses on the same
   `DmgClass != MELEE` test. (The converse set is empty: 0 MELEE-class spells carry the ranged-slot
   attribute, so the predicate is only ever wrong in one direction.)
3. **The missing DEFLECT band is much smaller than the 2026-06-14 note assumed, and is
   gameplay-neutral where it exists.** `CalculateAbilityDeflectChance` (`Unit.cpp:3406-3415`) is
   `CalculateEffectiveParryChance(attacker, GetWeaponAttackType(ability), ability)` for MELEE/RANGED
   and `…(attacker, RANGED_ATTACK, ability)` for MAGIC — and `CalculateEffectiveParryChance` returns
   `0.0f` outright for `attType == RANGED_ATTACK` (`Unit.cpp:3270-3271`). Since
   `GetWeaponAttackType` maps `DmgClass == RANGED` to `RANGED_ATTACK`, **deflect is identically zero
   for every RANGED-class and every MAGIC-class ability in 1.12.** The only non-zero deflect is the
   `CanDeflectAbility` MELEE arm: melee damage class, a magic school, and a `rangeIndex` outside
   `{SPELL_RANGE_IDX_SELF_ONLY = 1, SPELL_RANGE_IDX_COMBAT = 2}` — **22 rows**, and they are live
   player content: Judgement of Command (20467 / 20963-20966), Blind (**21060** — a *different* row
   from the 2094 above), Seal of Righteousness (25713, 25735-25740), Zulian Slice (24251), Dark
   Strike (19777 / 22574). For those 22 the port rolls `SpellAvoid::Parry` where upstream rolls
   `UNIT_COMBAT_DIE_DEFLECT` **of exactly the same width** (deflect chance == the parry chance), so
   the spell fails to land either way — the divergence is the `SpellMissInfo` byte on the wire
   (`SPELL_MISS_PARRY` vs `SPELL_MISS_DEFLECT`), not the outcome. Correct, but cosmetic; item 1 and
   item 2 are the ones that change fights.
- Suggested fix, in the order that matters: (a) carry the ability's damage class into `MeleeSide`
  (or pass it to `roll_ability_hit`) and zero **dodge and parry** for a RANGED-class ability —
  note the asymmetry to preserve, `CanDodgeInCombat` on the *white-swing* path has no such
  exclusion, so a ranged **auto-shot** stays dodgeable while a ranged **ability** does not;
  (b) add `SpellAvoid::Deflect` + the `SpellMissInfo::Deflect` arm and drive it from the MELEE +
  magic-school + long-range predicate. Both touch `crates/world-core/src/world.rs`
  (`MeleeSide` construction in `melee_side`, and the exhaustive `match` at `world.rs:29008`).
  **Blocked on world.rs — escalated.**
- Resolution: FIXED (2026-08-02), entirely inside `crates/world-core/src/world.rs` — no
  `combat.rs` change was needed after all.**
  - `crates/world-core/src/world.rs:616` `AbilityAvoidBands` + `:647 ability_avoid_bands(spell)`:
    one predicate answering `CanReactOnAbility` / `CanDodgeAbility` / `CanParryAbility` /
    `CanDeflectAbility` / `CanBlockAbility` from the ability's damage class, school, range index and
    attributes. The `spells::is_ranged` (ranged-SLOT attribute) predicate is gone from this path.
  - `crates/world-core/src/world.rs:29926` (the `DAMAGE_CLASS_MELEE | DAMAGE_CLASS_RANGED` arm)
    drives `melee_side(.., bands.ranged_attack)` — so a RANGED-class ability now also draws the
    RANGED weapon skill and the ranged crit/hit-taken riders, matching
    `GetWeaponAttackType(ability)` — and zeroes the bands the victim may not open.
  - **(b) needed no new `SpellAvoid` variant.** Parry and deflect are exact complements within the
    melee/ranged classes AND of identical width (`CalculateAbilityDeflectChance` *is*
    `CalculateEffectiveParryChance`), so the port rolls the one band and names it
    `SpellMissInfo::Deflect` on the wire when `bands.deflect` (`world.rs:29953`). Verified byte
    value: `SpellMissInfo::Deflect = 0x9`, matching `SPELL_MISS_DEFLECT`.
  - Dead code made live (rule 3): `miss_proc_ex` (`world.rs:30017`) gained the `PROC_EX_DEFLECT`
    (`0x0000_0200`, SpellMgr.h:1723) arm it was silently returning `0` for, and
    `discount_power_on_miss_refund`'s existing `SpellMissInfo::Deflect` refund arm
    (`world/spell_math.rs:1340`) is now reachable.
  - **The report's own row counts were re-measured against the live DB and one was wrong.** The
    "22 deflect rows" figure did not apply `CanReactOnAbility`: 14 of those 22 carry
    `SPELL_ATTR_NO_ACTIVE_DEFENSE`, Judgement of Command (20467, `attributes = 0x0020_0000`) among
    them, so they open NO side at all and can never deflect. The live figures:
    ```
    ranged_class | ranged_class_no_slot_attr | melee_class_with_slot_attr | deflect_rows | deflect_rows_ignoring_no_active_defense
              237|                         57|                           0|             8|                                      22
    ```
    The 8 real deflect rows are Shadow Port (7136/7586/7587), Antu'sul Blast (11891), Dark Strike
    (19777/22574), Blind (21060) and Zulian Slice (24251). 51 rows carry `NO_ACTIVE_DEFENSE`.
  - Test: `world.rs:65902`
    `the_ability_hit_die_opens_bands_by_damage_class_not_by_the_ranged_slot_attribute`, every row
    keyed by spell id out of `vanilla.spell_template`.
  - Red transcript (against the tree as it stood — the ranged-slot predicate, dodge/parry always
    open, no deflect):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(the_ability_hit_die_opens_bands_by_damage_class)'
        thread 'world::tests::the_ability_hit_die_opens_bands_by_damage_class_not_by_the_ranged_slot_attribute'
        panicked at crates/world-core/src/world.rs:65882:9:
        assertion `left == right` failed
          left: AbilityAvoidBands { ranged_attack: false, dodge: true, parry: true, deflect: false, block: true }
         right: AbilityAvoidBands { ranged_attack: true, dodge: false, parry: false, deflect: true, block: true }
         Summary 1 test run: 0 passed, 1 failed, 1275 skipped
    ```
    (the Blind-2094 row). Green after the fix; `1261 tests run: 1261 passed` for the crate.
  - No harness note: the roll site itself is on `MapState` (live `PgPool`); the transcript covers
    the pure band predicate, and the band→`MeleeSide` wiring is verified by construction.

## F15: `SPELL_ATTR_NO_ACTIVE_DEFENSE` was not modelled — 51 spells could be dodged, parried and blocked [severity: major] [reachability: 51 live `spell_template` rows]
- C++: `Unit::CanReactOnAbility` (`Unit.cpp:3157`) is
  `ability && !ability->HasAttribute(SPELL_ATTR_NO_ACTIVE_DEFENSE)` — `Attributes` bit 21,
  `0x0020_0000` (`SpellDefines.h:51`, "Cannot be dodged/parried/blocked"). It wraps ALL FOUR
  `die.set` calls in `MeleeSpellHitResult` (`Unit.cpp:2849-2860`), so an ability carrying it opens
  no dodge, parry, deflect or block side; only miss and resist remain.
- Rust: the attribute appeared nowhere in the tree — `rg 'NO_ACTIVE_DEFENSE|0x0020_0000'` over
  `combat.rs`/`spells.rs`/`world/spell_math.rs` found only an unrelated `UNIT_FLAG_DISARMED` and a
  neighbouring-bit assertion in a `cancels_auto_attack` test. Every ability opened the victim's full
  dodge/parry/block set regardless.
- Difference: 51 rows in `vanilla.spell_template` carry the bit, Judgement of Command (20467) and
  its ranks among them; in the port they can be dodged, parried and blocked, in 1.12 they cannot be
  avoided at all short of a miss or a resist. This also mis-sized F4's deflect set by 14 rows.
- Resolution: FIXED (2026-08-02), `crates/world-core/src/world.rs:647` `ability_avoid_bands` —
  the attribute closes every side at once, exactly as the reference's enclosing `if` does.** Covered
  by the Judgement-of-Command row of
  `the_ability_hit_die_opens_bands_by_damage_class_not_by_the_ranged_slot_attribute`
  (`world.rs:65902`); found while re-deriving F4's numbers against the live DB.

## F5: Parry/block base omits *_PERCENT aura contributions [severity: minor]
- C++: parry base is `5.0 + GetTotalAuraModifier(SPELL_AURA_MOD_PARRY_PERCENT)`
  (StatSystem.cpp `UpdateParryPercentage`) feeding `m_modParryChance`; block similarly carries
  `SPELL_AURA_MOD_BLOCK_PERCENT`. `GetDodgeChance` for creatures also adds `m_modDodgeChance`.
- Rust: crates/world-core/src/combat.rs:206 hard-codes the parry base as `5.0`; block uses the
  `block_chance` field which world.rs:28641-28662 sets to a flat 5.0 (shield+passive) with no aura
  term. Only dodge receives an aura term (`bonus_dodge`, SPELL_AURA_MOD_DODGE_PERCENT, world.rs:28613).
- Difference: defensive-stance / parry- or block-rating effects do not raise the victim's parry or
  block band. The flat-5 parry/block base itself is ledger-documented as intentional
  (UPSTREAM_SYNC.md:593, "Parry/block bases keep the flat 5"); the missing aura term is the gap.
- Suggested fix: add `SPELL_AURA_MOD_PARRY_PERCENT` / `SPELL_AURA_MOD_BLOCK_PERCENT` aura sums to
  the parry/block bases the way `bonus_dodge` already feeds dodge.
- **Status 2026-08-01: HALF FIXED, block half still OPEN and escalated.** The parry half ships —
  `MeleeSide::bonus_parry` carries the `SPELL_AURA_MOD_PARRY_PERCENT` (**47**, id verified against
  `SpellAuraDefines.h:182`) sum and `avoidance` folds it into the band (`combat.rs:386`), with the
  Deflection / Deterrence / Nimble Reflexes cases pinned by
  `parry_auras_raise_the_parry_band`. The block half does not: `MeleeSide::block_chance` is still a
  flat 5.0-or-0.0 from `MapState::block_chance`, with no `SPELL_AURA_MOD_BLOCK_PERCENT` (**51**,
  `SpellAuraDefines.h:186`) term. Live carriers of aura 51 exist — e.g. **Decimate (13459, −70)** —
  so this is not academic. The fix is in `melee_side` / `block_chance` in
  `crates/world-core/src/world.rs`; `combat.rs` needs no change (the band already reads whatever
  `block_chance` it is handed, and now short-circuits it correctly per **F9**).
  **Escalated, not deferred.**
- **2026-08-01 (world.rs pass): OVERTAKEN — the block half is already landed and correct.**
  Verified rather than assumed: `MapState::block_chance` (crates/world-core/src/world.rs:60023)
  computes the flat base (shield + Block passive 107 for a player, 5.0 for a creature, 0 otherwise)
  and then hands it to `block_chance_of` (crates/world-core/src/world/spell_math.rs:888), which is
  `base + sum(all_amounts(holder, 51))`. `SPELL_AURA_MOD_BLOCK_PERCENT = 51` re-checked by number.
  Decimate (13459, -70) and Shield Block (2565, +75) are pinned by
  `block_percent_auras_add_to_the_base_block_chance` (spell_math.rs). No further world.rs change is
  needed and none was made.
- Resolution: FIXED (parry half earlier, block half via `block_chance_of`).

## F6: Sitting-crit branch skips the attacker CanCrit(attType) guard [severity: minor]
- C++: src/game/Entities/Unit.cpp:2730 — the sitting-player auto-crit fires only when
  `CanCrit(attType)` is true (Unit.h:1558: attacker's `GetCritChance(attType) >= 0.005`).
- Rust: crates/world-core/src/combat.rs:230-237 forces the crit on any
  `victim_is_player && victim_sitting`, regardless of attacker crit capability.
- Difference: an attacker whose crit chance is debuffed to ~0 still auto-crits a sitting player in
  the port. In practice creatures carry a 5% base and players an agility-derived base, so
  `CanCrit` is effectively always true; observably negligible absent a crit-zeroing aura.
- Suggested fix: gate the sitting-crit branch on a non-zero attacker `crit_chance` to mirror
  `CanCrit(attType)`.
- Resolution: FIXED 2026-08-01. Re-verified 2026-08-02, where the gate now sits at
  `crates/world-core/src/combat.rs:597` and `CHANCE_EPSILON` at `:332` (the `:420`/`:295` cited
  when this was written have moved; the code is unchanged).
  Re-derived from the oracle first: `RollMeleeOutcomeAgainst` (`Unit.cpp:2730`) takes the two-sided
  die only on `pVictim->GetTypeId() == TYPEID_PLAYER && !pVictim->IsStandState() && CanCrit(attType)`,
  and `Unit::CanCrit(WeaponAttackType)` (`Unit.h:1558`) is `GetCritChance(attType) >= 0.005f`. The
  gate is now `side.crit_chance >= CHANCE_EPSILON` with `CHANCE_EPSILON = 0.005` shared with the
  avoidance short-circuits (F9), because upstream uses one literal for both.
  - **The fall-through is to the ORDINARY die, not to a crit-less two-sided die.** An attacker that
    cannot crit does not merely lose the crit band against a sitting player: dodge, parry, block,
    glancing and crushing all come back, because the `else` arm of `RollMeleeOutcomeAgainst` builds
    the full die. The test asserts exactly that (it counts the restored dodge/parry outcomes), which
    is what a naive "set crit to 0" fix would have got wrong.
  - Reachability of a genuinely zero `crit_chance`: creatures carry a flat 5 and players an
    agility-derived base, so the *reachable* case today is the degenerate
    `Some(Entity::GameObject(_)) | None` attacker arm of `MapState::melee_side`
    (`world.rs:59219`, crit `0.0`) plus any future crit-zeroing aura. Filed anyway — see **F11** for
    the one way this gate can now read the wrong number.

### Transcripts (F6)

RED — test written first, against the ungated branch:
```
thread 'combat::tests::a_crit_incapable_attacker_does_not_auto_crit_a_sitting_player'
panicked at crates/world-core/src/combat.rs:1564:9:
assertion `left == right` failed: an attacker that cannot crit never auto-crits
  left: 1902
 right: 0
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1135 skipped
```
GREEN — after `&& side.crit_chance >= CHANCE_EPSILON` (the pre-existing sitting-crit test still passes,
so the capable-attacker path is unchanged):
```
        PASS [   0.002s] (1/2) world-core combat::tests::sitting_players_eat_critical_hits
        PASS [   0.002s] (2/2) world-core combat::tests::a_crit_incapable_attacker_does_not_auto_crit_a_sitting_player
     Summary [   0.003s] 2 tests run: 2 passed, 1135 skipped
```

## F8: miss chance has no 1% floor beyond a 10-point skill difference [severity: major] [reachability: 2,568 of 21,811 live characters]
- C++: `classic/src/game/Entities/Unit.cpp:3838-3839` (`Unit::CalculateEffectiveMissChance`) closes
  with `float minimum = (ability && ability->DmgClass == SPELL_DAMAGE_CLASS_MAGIC) || difference > 10
  ? 1.f : 0;` and `return std::max(minimum, std::min(chance, 100.0f));` — a swing whose skill
  difference is beyond 10 carries an unavoidable 1% miss chance that no amount of `+hit%` can buy off.
  The subtlety is **which** `difference` that reads: the NPC beyond-10 arm (`Unit.cpp:3809-3813`)
  does `difference -= 10` *in place* before the closing test, so against a creature the floor needs a
  raw difference above **20**, while against a player-controlled victim (no decrement) a raw
  difference above **10** is enough.
- Rust: `crates/world-core/src/combat.rs` `avoidance` computed `miss` and returned `miss.max(0.0)` —
  no floor and no `min(…, 100)`. The earlier F1 note dismissed the floor as "moot because miss is
  already large positive in that regime", which was true when it was written; it stopped being true
  once `attacker_hit` (`SPELL_AURA_MOD_HIT_CHANCE`, 54) started being subtracted, because gear/talent
  `+hit%` can now drive the band straight through zero.
- Difference: a level-60 attacker swinging an under-trained weapon (skill 11+ below the victim's
  defense) with ~9% hit gear reaches `5 + 11×0.04 − 9 = −3.56` → the port reports **0% miss, i.e. an
  unmissable swing**, where upstream floors at 1%. Measured against the live DB (2026-08-01):
  **2,568 of 21,811 characters** hold at least one level-capped weapon skill 11+ points below their
  `level × 5` cap — the exact regime the floor governs.
- Resolution: FIXED 2026-08-01. Re-verified 2026-08-02: `miss_difference` is set at
  `crates/world-core/src/combat.rs:400` and decremented at `:405`, the floor is computed at
  `:426-427` (`let miss_floor = if miss_difference > 10.0 { 1.0 } else { 0.0 };`) and applied by
  the closing `miss: miss.min(100.0).max(miss_floor)` at `:495` (the `:319`/`:344`/`:399` cited
  when this was written have moved; the code is unchanged).
  `avoidance` now carries `miss_difference`, decremented by the same 10 points inside the NPC
  beyond-10 arm that upstream consumes, and closes with `miss.min(100.0).max(miss_floor)` where
  `miss_floor` is `1.0` iff `miss_difference > 10.0`. Bug-for-bug on the in-place decrement: the test
  pins raw difference 15 vs a creature (post-decrement 5 → *no* floor) against raw 25 (post-decrement
  15 → floored), which is the trap a "just floor it at 1%" fix would have flattened.
  - Not modelled, unchanged: the `(ability && DmgClass == MAGIC)` half of the `minimum` expression —
    `roll_ability_hit` only ever handles the MELEE/RANGED arm (`world.rs:28998`), and the magic arm
    lives in `spell_miss_chance`, which already clamps to `1.0..=100.0`.
  - Also unchanged: the opening `if (chance < 0.005f) return 0.0f;` on the victim's own miss chance.
    `Unit::GetMissChance(WeaponAttackType)` returns a flat 5 for everything except a **totem**
    victim, which returns 0; `MeleeSide` carries no totem predicate, so a totem is still missable in
    the port. Recorded as a reduction, not fixed here (it needs a `melee_side` field → world.rs).

### Transcripts (F8)

RED:
```
thread 'combat::tests::a_wide_skill_deficit_keeps_an_unavoidable_one_percent_miss'
panicked at crates/world-core/src/combat.rs:1320:9:
difference 11 floors the miss band at 1%, got 0
     Summary [   0.005s] 1 test run: 0 passed, 1 failed, 1137 skipped
```
GREEN:
```
        PASS [   0.002s] (1/2) world-core combat::tests::a_wide_skill_deficit_keeps_an_unavoidable_one_percent_miss
     Summary [   0.004s] 2 tests run: 1 passed, 1 failed, 1138 skipped   ← the remaining failure is F9, still unfixed at this point
```
- Resolution: the in-place `difference -= 10` kept bug-for-bug above is not an upstream bug, so no
  code changed. Against a creature it moves the 1% floor to a raw deficit above 20 (four levels),
  which is what leaves the classic 9% hit cap against a +3-level boss (raw deficit 15: 5 + 1 + 1 + 2
  = 9% miss) able to reach 0%; a floor on the raw deficit would make that cap 8% + an unreachable 1%.

## F9: the avoidance bands are not short-circuited at 0.005 — a skill difference resurrects a debuffed-away band [severity: minor] [reachability: 1 live carrier spell, 0 static spawns]
- C++: `classic/src/game/Entities/Unit.cpp:3243-3320` — `CalculateEffectiveDodgeChance`,
  `CalculateEffectiveParryChance` and `CalculateEffectiveBlockChance` all open with
  `chance += Get{Dodge,Parry,Block}Chance(); if (chance < 0.005f) return 0.0f;` and only *then* add
  `difference * factor`. The comment is explicit: "Own chance appears to be zero / below zero /
  unmeaningful for some reason (debuffs?): skip calculation, unit is incapable." This is the same
  shape as the learned-parry gate of **F7** — the skill term modifies a chance, it never creates one.
- Rust: `avoidance` added the skill term unconditionally and only clamped the *sum* with `.max(0.0)`,
  so a victim debuffed below zero could be lifted back into a real band by a large positive skill
  difference. Block used a `> 0.0` gate — a second, near-miss spelling of the same predicate.
- Difference: a level-40 player (skill 200) swinging at a level-60 creature (defense 300) under Black
  Rot: difference 100 × the NPC dodge factor 0.1 = +10, so the port's band is `5 − 10 + 10 = 5%`
  where upstream returns 0 before the skill term ever runs. Measured against
  `vanilla.spell_template` (2026-08-01): the only negative `SPELL_AURA_MOD_DODGE_PERCENT` (49)
  carriers are **Black Rot (16448, −10)** and zzOLDImproved Feint (31007, −5); Black Rot is cast by
  Plagued Rat (**10441**) via one `creature_ai_scripts` row, and that creature has **0 static
  spawns** (summon-only), so this is low-reachability but not zero. The parry twin is closed by
  arithmetic rather than by luck — the only negative aura-47 row is Decreased Parry 1 (**21352**,
  −1), which cannot pull the 5% base below the cutoff — and the block twin is closed because
  `melee_side` does not yet feed aura 51 into `block_chance` at all (that is **F5**).
- Resolution: FIXED 2026-08-01. Re-verified 2026-08-02: the three short-circuits are at
  `crates/world-core/src/combat.rs:440-446` (`own_dodge < CHANCE_EPSILON`), `:465`
  (`5.0 + side.bonus_parry < CHANCE_EPSILON`) and `:471` (`side.block_chance < CHANCE_EPSILON`),
  with the constant at `:332` (the `:361`/`:386`/`:391`/`:295` cited when this was written have
  moved; the code is unchanged). Each band now folds its own chance first (`own_dodge = base_dodge +
  bonus_dodge`; `5.0 + bonus_parry`; `block_chance`) and returns 0 when that is below
  `CHANCE_EPSILON`, before the skill-difference term. Per rule 7 the block band's `> 0.0` spelling
  was **deleted** in favour of the single `< CHANCE_EPSILON` predicate, so there is now exactly one
  way to express "this victim has no band".

### Transcripts (F9)

RED:
```
thread 'combat::tests::a_band_debuffed_below_the_epsilon_is_not_resurrected_by_skill_difference'
panicked at crates/world-core/src/combat.rs:1339:9:
a dodge-debuffed victim opens no band, got 5
     Summary [   0.004s] 2 tests run: 1 passed, 1 failed, 1138 skipped
```
GREEN (all three of this session's tests together):
```
        PASS [   0.002s] (1/3) world-core combat::tests::a_wide_skill_deficit_keeps_an_unavoidable_one_percent_miss
        PASS [   0.002s] (2/3) world-core combat::tests::a_band_debuffed_below_the_epsilon_is_not_resurrected_by_skill_difference
        PASS [   0.003s] (3/3) world-core combat::tests::a_crit_incapable_attacker_does_not_auto_crit_a_sitting_player
     Summary [   0.004s] 3 tests run: 3 passed, 1138 skipped
```
Whole crate: `SQLX_OFFLINE=true cargo nextest run -p world-core` → `1127 tests run: 1127 passed,
14 skipped`. `combat::tests` alone: `39 tests run: 39 passed`.

## F10: the glancing-blow CHANCE ignores the wand-user (priest/mage/warlock) formula [severity: major] [reachability: 7,047 of 21,811 live characters] [OPEN — needs world.rs]
- C++: `classic/src/game/Entities/Unit.cpp:3341-3352` (`Unit::CalculateEffectiveGlanceChance`):
  ```
  if (GetTypeId() == TYPEID_PLAYER && (getClassMask() & CLASSMASK_WAND_USERS))
      chance += (level < 30) ? (level + (int32(defense - skill) * 2)) : (30 + (int32(defense - skill) * 2));
  else
      chance += (10 + (int32(defense - skill) * 2));
  ```
  `CLASSMASK_WAND_USERS` is priest | mage | warlock (`SharedDefines.h:96`), and `level` is the
  attacker's `GetLevelForTarget(victim)`. So a wand-user's glancing *chance* is `attacker_level` (or
  a flat 30 from level 30 up), not the martial classes' flat 10.
- Rust: `crates/world-core/src/combat.rs` `roll_melee` uses `10.0 + diff * 2.0` for every player
  attacker; `MeleeSide` carries neither the attacker's class mask nor the attacker's level.
  (Note the *amount* is already correct — `glance_amount` takes a `caster_class` flag and
  `world.rs` passes it — so the port knows this predicate; it is simply not threaded into the
  chance.)
- Difference: **7,047 of 21,811 live characters** are wand users (priest 2,679 / mage 2,167 /
  warlock 2,201; 504 of them level 30+). A level-40 mage meleeing a same-level mob glances 30% + skill
  term upstream and 10% + skill term in the port — a 20-point band error on every swing. Below
  level 30 it runs the other way for the low levels (a level-5 priest: 5% upstream vs 10% port).
- Resolution: done exactly as suggested, both fields included, re-verified 2026-08-02.
  `MeleeSide::attacker_level` and `MeleeSide::attacker_is_wand_user`
  (`crates/world-core/src/combat.rs:132-144`) are filled by `MapState::melee_side`, and
  `effective_glance_chance` (`crates/world-core/src/combat.rs:513-527`) is
  `let base = if side.attacker_is_player && side.attacker_is_wand_user { if side.attacker_level < 30
  { f32::from(side.attacker_level) } else { 30.0 } } else { 10.0 };` then `(base + diff * 2.0)`.
  Two things worth keeping straight, both stated in the code: the wand arm additionally requires
  `attacker_is_player`, because upstream gates the CHANCE on `TYPEID_PLAYER` while
  `CalculateGlanceAmount` tests the class mask alone — so a wand user's player-controlled PET takes
  the martial flat 10; and `diff` here is against `skill_capped_for_level(side)`, which is F14.
  CONSTANTS CHECKED BY NUMBER: `CLASSMASK_WAND_USERS` is priest 5 / mage 8 / warlock 9
  (SharedDefines.h), recorded on the field's doc comment. MEASURED: 7,047 of 21,811 live characters
  are wand users, 504 of them at level 30+.
- Suggested fix: add `attacker_is_wand_user: bool` and `attacker_level: u8` to `MeleeSide`, fill them
  in `MapState::melee_side` from `matches!(player.class, 5 | 8 | 9)` and `player.level` (reusing the
  same predicate `world.rs` already passes to `glance_amount`, so the two cannot drift), and branch
  the glance chance. **Blocked on `crates/world-core/src/world.rs` — escalated, not deferred.**
- **2026-08-01 (world.rs pass): STILL BLOCKED — on `crates/world-core/src/combat.rs`, not on
  `world.rs`.** Re-checked with world.rs in hand: `MeleeSide` is declared at
  `crates/world-core/src/combat.rs:57` and the glance/crit/miss arithmetic is `roll_melee` /
  `avoidance` in the same file, so this finding needs a NEW `MeleeSide` field AND the branch that
  reads it — both in `combat.rs`, which another agent holds this dispatch. The `world.rs` half alone
  (filling a field that does not exist) does not compile, so nothing was landed rather than leaving
  the live-server checkout half-applied. **Escalated for `crates/world-core/src/combat.rs`; the
  exact diff above is unchanged and ready.**

**Resolution: FIXED 2026-08-01** (`crates/world-core/src/combat.rs:441` `effective_glance_chance`,
new `MeleeSide::attacker_level` / `MeleeSide::attacker_is_wand_user` at combat.rs:120-133,
`MapState::melee_side` at `crates/world-core/src/world.rs:59813`).

The oracle was re-read before editing. `CLASSMASK_WAND_USERS` is
`(1<<(CLASS_PRIEST-1))|(1<<(CLASS_MAGE-1))|(1<<(CLASS_WARLOCK-1))`
(`Globals/SharedDefines.h:96`) and the class ids are checked **by number**, not by name:
`CLASS_PRIEST = 5`, `CLASS_MAGE = 8`, `CLASS_WARLOCK = 9` (`SharedDefines.h:71/74/75`) — so the
predicate is `matches!(class, 5 | 8 | 9)`. The two halves of the glancing blow use the mask
DIFFERENTLY and both were checked: `CalculateEffectiveGlanceChance` (Unit.cpp:3348) gates it on
`GetTypeId() == TYPEID_PLAYER && (getClassMask() & CLASSMASK_WAND_USERS)`, whereas
`CalculateGlanceAmount` (Unit.cpp:3384) tests `(getClassMask() & CLASSMASK_WAND_USERS) != 0` with
**no** TYPEID gate. The port now carries one field, `attacker_is_wand_user`, filled from
`Player::class` *and* `creature_template.unitclass`; the CHANCE arm pairs it with
`attacker_is_player`, the AMOUNT arm does not. That also removed the duplicate spelling: the
inline `matches!(p.class, 5 | 8 | 9)` that used to sit at the `glance_amount` call site
(world.rs:36969) is gone, so the two halves cannot drift.

Reachability re-measured (not estimated) against the live DB, 2026-08-01:
```
$ PGPASSWORD=… psql -X -q -h 127.0.0.1 -U mangos -d mangos
  set search_path=vanilla; select count(*) total,
    count(*) filter (where class in (5,8,9)) wand_users,
    count(*) filter (where class in (5,8,9) and level >= 30) wand30,
    count(*) filter (where class=5) priest, count(*) filter (where class=8) mage,
    count(*) filter (where class=9) warlock from "character";
 total | wand_users | wand30 | priest | mage | warlock
 21811 |       7047 |    504 |   2679 | 2167 |    2201
```

Fail-first (RED, `let base = 10.0;` — the pre-fix arm — with the fix's test in place):
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(a_wand_user_glances)'
FAIL [0.002s] world-core combat::tests::a_wand_user_glances_on_its_own_level_not_the_martial_flat_ten
  panicked at crates/world-core/src/combat.rs:1180:9:
  a level-40 wand user glances at 30%, got 10
```
GREEN:
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(a_wand_user_glances)'
    PASS [0.002s] world-core combat::tests::a_wand_user_glances_on_its_own_level_not_the_martial_flat_ten
```
The test covers all four arms: level 40 → 30, level 5 → 5, martial → 10, and the skill-difference
term on top of the wand base (30 + 15 × 2 = 60), plus the `TYPEID_PLAYER` gate (a non-player
attacker of a wand-user class keeps the flat 10).

**What became reachable.** Threading `attacker_level` for the wand arm made the level cap of the
same function's `skill` term expressible for the first time; that gap is filed and fixed as **F14**
below, and the same field is what let **F13**'s `GetSkillMaxForLevel(victim)` substitution land.

## F11: `MeleeSide::crit_chance` conflates the attacker's own crit with the victim's crit-taken auras [severity: minor] [reachability: 129 live characters carry the only carrier] [OPEN — needs world.rs]
- C++: `Unit::CanCrit(attType)` (`Unit.h:1558`) tests `GetCritChance(attType)` — the attacker's own
  chance ONLY. The victim's `GetCritTakenChance` is folded in by
  `CalculateEffectiveCritChance` (`Unit.cpp:3773`) **after** its own `if (chance < 0.005f) return
  0.0f;` bail, so the crit-taken term can never close either gate.
- Rust: `MapState::melee_side` (`world.rs:59383`) sets
  `crit_chance: crit_chance + to_f32_mod(crit_taken)`, folding the victim's
  `SPELL_AURA_MOD_ATTACKER_MELEE/RANGED_CRIT_CHANCE` (187/188) into the field that F6's new
  `CanCrit` gate reads.
- Difference: a low-crit attacker (own chance < ~2%) swinging at a sitting victim who carries the
  crit-taken debuff would fail the port's gate and take the ordinary die where upstream auto-crits.
  Measured against the live DB (2026-08-01): the only negative 187/188 rows in
  `vanilla.spell_template` are **Sleight of Hand 30892 (−1) and 30893 (−2)**, held by **129
  characters**, and no `creature_template_spells` row carries either; the attacker must additionally
  have an own crit below ~2%, which for the agility curves means a level-1–2 caster. Contrived, but
  it is a divergence this session's F6 gate introduced by riding a conflated field, so it is on
  record rather than silently accepted.
- Resolution: done exactly as suggested, re-verified 2026-08-02. `MeleeSide::crit_chance` is now
  documented and used as the attacker's OWN chance only, with the victim's contribution split onto a
  separate `MeleeSide::crit_taken` (`crates/world-core/src/combat.rs:65-81`).
  `effective_crit_chance` (`combat.rs:539-551`) applies them in the load-bearing order: bail on
  `chance < CHANCE_EPSILON` reading the OWN chance alone, THEN the skill-difference term
  (`crit_skill`, F13), THEN `chance += side.crit_taken`, THEN `clamp(0.0, 100.0)` — so a crit-taken
  debuff can neither open a band the attacker does not have nor close one it does. The same split
  drives F6's sitting-crit gate, which reads `side.crit_chance` (`combat.rs:597`) and therefore also
  ignores crit-taken, matching `Unit::CanCrit`.
- Suggested fix: keep `MeleeSide::crit_chance` as the attacker's OWN chance and carry
  `crit_taken: f32` beside it, folding it in inside `roll_melee` after the `CanCrit` gate and after
  the `< 0.005` bail — which also gives the crit band the `CalculateEffectiveCritChance` prologue it
  is currently missing. **Blocked on `crates/world-core/src/world.rs` — escalated, not deferred.**
- **2026-08-01 (world.rs pass): STILL BLOCKED — on `crates/world-core/src/combat.rs`, not on
  `world.rs`.** Re-checked with world.rs in hand: `MeleeSide` is declared at
  `crates/world-core/src/combat.rs:57` and the glance/crit/miss arithmetic is `roll_melee` /
  `avoidance` in the same file, so this finding needs a NEW `MeleeSide` field AND the branch that
  reads it — both in `combat.rs`, which another agent holds this dispatch. The `world.rs` half alone
  (filling a field that does not exist) does not compile, so nothing was landed rather than leaving
  the live-server checkout half-applied. **Escalated for `crates/world-core/src/combat.rs`; the
  exact diff above is unchanged and ready.**

**Resolution: FIXED 2026-08-01** (`MeleeSide::crit_taken` at `crates/world-core/src/combat.rs:67`,
`effective_crit_chance` at combat.rs:465, `MapState::melee_side` at
`crates/world-core/src/world.rs:59818`, `MapState::spell_crit_chance_weapon` at world.rs:59463).

Re-derived from the oracle before editing. `Unit::CanCrit(WeaponAttackType)` is
`GetCritChance(attType) >= 0.005f` (`Entities/Unit.h:1558`) — the attacker's own chance, with no
victim term. `Unit::CalculateEffectiveCritChance` (Unit.cpp:3747-3782) runs, in order:
`chance += GetCritChance(attType)`, `if (chance < 0.005f) return 0.0f;`, the positive-ability early
return, the skill-difference term, and only THEN
`chance += victim->GetCritTakenChance(SPELL_SCHOOL_MASK_NORMAL, dmgClass)` (:3774). The port now
mirrors that order exactly:
- `MeleeSide::crit_chance` is the attacker's OWN chance again (world.rs no longer adds
  `to_f32_mod(crit_taken)` into it);
- `MeleeSide::crit_taken` carries the victim's 187/188 sum;
- `effective_crit_chance` bails on the own chance, applies the difference term, then adds
  `crit_taken` and clamps to `0..=100` (upstream's `max(0, min(chance, 100))`, which the old
  `.max(0.0)` was missing);
- `roll_melee`'s sitting-victim auto-crit gate reads `side.crit_chance` — now unambiguously the
  `CanCrit` value;
- the melee/ranged-ABILITY band (`MapState::spell_crit_chance_weapon`) adds `side.crit_taken` after
  its own `< 0.005` bail, so the term was not silently lost when the field split.

Carrier ids re-checked BY NUMBER, not by name: `SPELL_AURA_MOD_ATTACKER_MELEE_CRIT_CHANCE = 187` /
`..._RANGED_CRIT_CHANCE = 188`. Live DB, 2026-08-01:
```
$ PGPASSWORD=… psql -X -q -h 127.0.0.1 -U mangos -d mangos
  set search_path=vanilla; select count(*) from spell_template where
    (effectapplyauraname1 in (187,188) and effectbasepoints1 < 0) or
    (effectapplyauraname2 in (187,188) and effectbasepoints2 < 0) or
    (effectapplyauraname3 in (187,188) and effectbasepoints3 < 0);
 2      -- Sleight of Hand 30892 (−1) and 30893 (−2), the only negative carriers
```

Fail-first (RED, with `crit_taken` folded in before the bail — the pre-fix shape):
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(crit_taken_is_folded_in_after_the_can_crit_gate)'
FAIL [0.003s] world-core combat::tests::crit_taken_is_folded_in_after_the_can_crit_gate
  panicked at crates/world-core/src/combat.rs:1209:9:
  an attacker that cannot crit stays at 0, got 10
```
GREEN:
```
    PASS world-core combat::tests::crit_taken_is_folded_in_after_the_can_crit_gate
```

**What became reachable.** With `crit_chance` now meaning only the own chance, the
`GetSkillMaxForLevel(victim)` substitution that the same function applies to the difference term
became visible and testable — filed and fixed as **F13** below.

## F12: elemental-melee full-resist→miss conversion absent from the white swing [severity: minor] [reachability: 566 live creature spawns] [FIXED]
- C++: `classic/src/game/Entities/Unit.cpp:3823-3835` (`Unit::CalculateEffectiveMissChance`) — for a
  white swing only (`!ranged && !ability`), the victim's
  `CalculateEffectiveMagicResistancePercent(this, GetMeleeDamageSchoolMask(...))` is looked up in
  `SPELL_PARTIAL_RESIST_DISTRIBUTION` and the **100%-resist column** of that row is added to the
  miss chance: an elemental-school melee attacker literally misses more against a resistant victim.
- Rust: `crates/world-core/src/combat.rs` `avoidance` has no such arm; `MeleeSide` carries no melee
  school and no victim resistance. Note this is *not* a missing-helper problem — `combat.rs` already
  owns both halves of the computation (`magic_resistance_percent`, `partial_resist_chances`); only
  the input is unplumbed.
- Difference: measured against `vanilla.creature_template` (2026-08-01), **100 templates** carry a
  non-physical `damageschool` (fire 41, nature 14, frost 25, shadow 13, arcane 7) and they account
  for **566 live spawns**. Every one of their white swings lands more often in the port than in
  vanilla against a resistant target.
- This was previously filed under "Acknowledged divergences" rather than as a numbered finding, on
  the grounds that it "depend[s] on subsystems the combat note does not claim for white swings" —
  which is a deferral in all but name. Reopened as a finding.
- Suggested fix: add `victim_melee_resist_percent: f32` to `MeleeSide`, filled in
  `MapState::melee_side` from `combat::magic_resistance_percent(victim_resistance_for_school,…)`
  using the attacker's melee school (creature `damageschool`, physical for players), and in
  `avoidance` add `partial_resist_chances(percent)[4] / 100.0` to `miss` on the white-swing path
  only (`roll_ability_hit` must NOT get it — upstream gates on `!ability`).
  **Blocked on `crates/world-core/src/world.rs` — escalated.**
- **2026-08-01 (world.rs pass): STILL BLOCKED — on `crates/world-core/src/combat.rs`, not on
  `world.rs`.** Re-checked with world.rs in hand: `MeleeSide` is declared at
  `crates/world-core/src/combat.rs:57` and the glance/crit/miss arithmetic is `roll_melee` /
  `avoidance` in the same file, so every one of these three findings needs a NEW `MeleeSide` field
  AND the branch that reads it — both in `combat.rs`, which another agent holds this dispatch. The
  `world.rs` half alone (filling a field that does not exist) does not compile, so nothing was
  landed rather than leaving the live-server checkout half-applied. **Escalated for
  `crates/world-core/src/combat.rs`; the exact diff in each finding above is unchanged and ready.**
- **2026-08-01 (combat.rs + world.rs pass): STILL BLOCKED — and NOT on either of those. The blocker
  is the DB LOAD PATH, which the previous two escalations both mis-identified.** With `combat.rs`,
  `world.rs` and `MeleeSide` all in hand this dispatch, the finding still cannot land, and the
  reason is concrete rather than procedural: **the port never loads `creature_template.damageschool`
  at all.** Verified, not assumed:
  - `grep -rn "damageschool\|dmgschool\|damage_school" crates/` returns **only** the two
    `crates/db/migrations/vanilla/0001_initial_schema.sql` column definitions (lines 498 and 593) —
    no Rust identifier anywhere reads the column.
  - `crate::entities::Creature` (`crates/world-core/src/entities.rs:840-975`) has `unit_class`,
    `resistances`, `armor`, `static_flags` … and **no** melee damage school.
  - The two loaders that build a `Creature` from `creature_template` are
    `crates/world-core/src/entities/world_load.rs:543/602/685` and
    `crates/world-core/src/entities/creature_stats.rs:765`, both `sqlx::query!` literals; adding a
    column changes the query hash and so also needs the `.sqlx` offline cache regenerated.
  - `MapState::melee_side` therefore has nothing to compute the attacker's
    `GetMeleeDamageSchoolMask(attType == BASE_ATTACK, true)` from. For a PLAYER attacker the melee
    school is always `SPELL_SCHOOL_NORMAL`, which
    `CalculateEffectiveMagicResistancePercent`'s first line (`schoolMask & SPELL_SCHOOL_MASK_NORMAL`
    → `return 0.0f`) makes a no-op — so a "fix" that only handles the player side would be a
    guaranteed zero and not a fix at all. The whole of this finding's reachability is the creature
    side.
  **Escalated for `crates/world-core/src/entities.rs` (a `damage_school: u8` field on `Creature`),
  `crates/world-core/src/entities/world_load.rs` and
  `crates/world-core/src/entities/creature_stats.rs` (the two `creature_template` SELECTs + their
  row mappings), plus a `cargo sqlx prepare` for the offline cache.** None of the four is in this
  dispatch's ALLOWED_FILES.

  Two things were nailed down here so the next dispatch does not have to re-derive them, and one of
  them contradicts the suggested fix recorded above:
  1. **The added miss chance is an INTEGER percent, not a fraction.** Upstream is
     `chance += float(chances.at(SPELL_PARTIAL_RESIST_PCT_100) / 100);` (Unit.cpp:3832). The table
     entries are premultiplied by 100 (`10000` = 100.00%, Unit.cpp:82) and they are `uint32`
     (`typedef std::array<uint32, NUM_SPELL_PARTIAL_RESISTS> SpellPartialResistChanceEntry`,
     Unit.cpp:77), so `/ 100` is **integer division inside the float cast** and truncates: a table
     value of `137` adds `1.0`, not `1.37`. The suggested fix above says
     `partial_resist_chances(percent)[4] / 100.0` — float division — which would be wrong by up to
     0.99 percentage points on every interpolated row. Bug-for-bug, it must be
     `to_f32(chances.get(4).copied().unwrap_or(0) / 100)`. (Contrast Unit.cpp:4036, the *other*
     use of the same column, which really is `float(...) * 0.01f`.)
  2. **The gate is `percent > 0` and then a non-zero `uint32(percent * 100)` index.** At index 0 the
     100%-resist column is `0`, so gating is equivalent to not gating — but the `binary` argument is
     defaulted `false` (`Entities/Unit.h:1591`), which the port's
     `combat::magic_resistance_percent(..., binary)` must be passed explicitly.

  Reachability re-measured this dispatch (unchanged, independently re-run):
  ```
  $ PGPASSWORD=… psql -X -q -h 127.0.0.1 -U mangos -d mangos
    set search_path=vanilla; select count(*) templates, sum(spawns) spawns from
      (select t.entry, (select count(*) from creature c where c.id=t.entry) spawns
       from creature_template t where t.damageschool <> 0) x;
   templates | spawns
         100 |    566

    select damageschool, count(*) from creature_template where damageschool<>0 group by 1;
   2 (fire) 41 · 3 (nature) 14 · 4 (frost) 25 · 5 (shadow) 13 · 6 (arcane) 7
  ```
  School ids checked by number against `enum SpellSchools` (`Globals/SharedDefines.h:159-168`):
  `NORMAL 0, HOLY 1, FIRE 2, NATURE 3, FROST 4, SHADOW 5, ARCANE 6` — the histogram is fire-heavy,
  as expected for elementals, and no row carries school 1 (holy), which
  `CalculateEffectiveMagicResistancePercent` strips anyway (`schools & ~SPELL_SCHOOL_MASK_HOLY`).

- Resolution: FIXED 2026-08-01 (damageschool dispatch). Re-verified 2026-08-02:
  `Creature::damage_school` is at `crates/world-core/src/entities.rs:972` and
  `melee_damage_school` at `crates/world-core/src/entities/creature_stats.rs:946`;
  `MapState::melee_school_resist_percent` at `crates/world-core/src/world.rs:60705-60729` strips
  Holy (`if school == 1 { 0 }`) and passes `binary = false`; `elemental_miss_conversion` is at
  `crates/world-core/src/combat.rs:369-397`, folded into the miss band at `:421`, and
  `ability_avoidance` (`combat.rs:348-353`) zeroes `melee_school_resist_percent` for the ability
  die. The whole chain is in place, in five parts:
  1. **The column is loaded.** `Creature::damage_school: u8`
     (`crates/world-core/src/entities.rs:955`), filled by
     `creature_stats::melee_damage_school(raw)` (`crates/world-core/src/entities/creature_stats.rs:944`)
     from the `creature_template.damageschool` column added to all four `creature_template` SELECTs:
     the vanilla spawn loader (`entities/world_load.rs:548`), the plugin spawn loader
     (`world_load.rs:608`), the game-event entry-swap variant loader (`world_load.rs:692`) and the
     summon loader (`entities/creature_stats.rs:767`). The sanitizer replicates
     `ObjectMgr`'s `if (cInfo->DamageSchool >= MAX_SPELL_SCHOOL) … = SPELL_SCHOOL_NORMAL` rather
     than failing the load (`ObjectMgr.cpp:505-508`), and also folds the negative values the
     `smallint` column admits into physical.
  2. **The value reaches the hit table.** `MeleeSide::melee_school_resist_percent`
     (`crates/world-core/src/combat.rs:147`), filled by the new
     `MapState::melee_school_resist_percent` (`crates/world-core/src/world.rs:59805`), which walks
     the same `victim_resistance` → `combat::magic_resistance_percent` pair the spell path uses,
     with `binary = false` (the parameter's default at `Entities/Unit.h:1591`).
  3. **The arm.** `combat::elemental_miss_conversion` (`crates/world-core/src/combat.rs:334`) added
     to `miss` inside `avoidance` (combat.rs:381), before the `min(100)` / `max(minimum)` clamp
     exactly as upstream orders it.
  4. **The `!ability` gate.** `combat::ability_avoidance` (`crates/world-core/src/combat.rs:319`)
     zeroes the field before delegating, and `roll_ability_hit` (combat.rs:664) calls it — so a
     Sinister Strike or Aimed Shot never picks the term up. The `!ranged` half is inside
     `elemental_miss_conversion` itself.
  5. **The integer division is honoured.** `to_f32(chances.get(4).copied().unwrap_or(0) / 100)` —
     `u32 / 100` BEFORE the float cast, per the correction recorded above. The suggested-fix line
     `partial_resist_chances(percent)[4] / 100.0` in this finding's original text is WRONG and was
     not used.
- The three earlier escalations were all mis-diagnosed; the actual blocker (the unloaded column) is
  the one fixed here. Nothing else reads `Creature::damage_school` yet — in particular the melee
  DAMAGE school (`Unit::DealDamage`'s `GetMeleeDamageSchoolMask()`, Unit.cpp:1936, and the
  damage-immunity check at Unit.cpp:9253) is still physical-only in the port; that is a separate
  slice and is NOT claimed fixed here.
- Fail-first (RED, with the `MeleeSide` field plumbed but `avoidance` not yet reading it):
  ```
  $ cargo nextest run -p world-core -E 'test(elemental)'
      PASS [   0.002s] (1/2) world-core combat::tests::the_elemental_miss_conversion_skips_ranged_swings_and_abilities
      FAIL [   0.002s] (2/2) world-core combat::tests::an_elemental_white_swing_converts_full_resists_into_extra_misses
    thread '…an_elemental_white_swing_converts_full_resists_into_extra_misses' panicked at
      crates/world-core/src/combat.rs:1656:9:
    expected +5.0pp of miss (550/100 truncated), got 0
       Summary [   0.003s] 2 tests run: 1 passed, 1 failed, 1192 skipped
  ```
  GREEN after the arm landed:
  ```
  $ cargo nextest run -p world-core -E 'test(elemental)'
      PASS [   0.002s] (1/2) world-core combat::tests::the_elemental_miss_conversion_skips_ranged_swings_and_abilities
      PASS [   0.002s] (2/2) world-core combat::tests::an_elemental_white_swing_converts_full_resists_into_extra_misses
       Summary [   0.003s] 2 tests run: 2 passed, 1192 skipped
  ```
  The 52.5% case is the one that pins the truncation: the table interpolates column 4 between row
  52 (`500`) and row 53 (`600`) to exactly `550`, so integer division yields `5.0` where float
  division would yield `5.5`. `combat::tests::damage_school_sanitizes_out_of_range_columns_to_physical`
  (in `entities/creature_stats.rs`) covers the loader's sanitizer.
- **Untestable seam (stated, not implied):** `MapState::melee_school_resist_percent` and the four
  `creature_template` SELECTs cannot be exercised in `world-core`'s test suite — `MapState` needs a
  live `PgPool` and there is no `MapState` harness in the crate. Their correctness rests on the
  reading above plus `SQLX_OFFLINE=true cargo check -p world-core`, not on a transcript.
- **Out-of-ALLOWED_FILES edit required (one line, flagged for the orchestrator):**
  `crates/world-core/src/update.rs:863` — the `#[cfg(test)] fn sample_creature()` fixture is an
  exhaustive `Creature { … }` literal, so the new field had to be added there
  (`damage_school: 0`) or the crate's test target would not compile. No non-test code in that file
  was touched.
- Resolution: the integer division kept "bug-for-bug" above is no longer replicated. The 100%-resist
  column is divided by 100 as a float, as upstream's other reader of the same column
  (`CalculateSpellResistChance`, Unit.cpp:4022) does, so 52.5% mitigation adds 5.5 points of miss,
  not 5.0; `an_elemental_white_swing_converts_full_resists_into_extra_misses` was pinning the
  truncation and now pins 5.5. Upstream bug filed in `docs/porting/UPSTREAM_BUGS.md` (An elemental
  swing's resist-to-miss conversion drops the fraction). The loader sanitizer that "replicates"
  `ObjectMgr`'s out-of-range `DamageSchool` fallback is correct behaviour, not a bug; unchanged.

## F13: the crit band's skill term uses the weapon skill even against a player victim [severity: major] [reachability: 21,802 of 21,811 live characters]
- C++: `classic/src/game/Entities/Unit.cpp:3764` (`Unit::CalculateEffectiveCritChance`):
  ```cpp
  // weapon skill does not benefit crit% vs NPCs
  const uint32 skill = (weapon && !vsPlayerOrPet ? GetWeaponSkillValue(attType, victim) : GetSkillMaxForLevel(victim));
  const int32 difference = int32(skill - victim->GetDefenseSkillValue(this));
  ```
  `vsPlayerOrPet` is `victim->HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_PLAYER_CONTROLLED)` (:3761) and
  `GetSkillMaxForLevel(victim)` is the ATTACKER's `GetLevelForTarget(victim) × 5`. So against a
  player — or a player's pet — the attacker's actual weapon skill is discarded and its level cap is
  substituted, and an untrained weapon costs no crit in PvP.
- Rust: `crates/world-core/src/combat.rs` `roll_melee` measured the crit difference with
  `side.attacker_skill` unconditionally, and `MapState::spell_crit_chance_weapon`
  (`crates/world-core/src/world.rs:59446`) did the same for melee/ranged abilities.
- Difference: a player whose weapon skill trails its level cap loses `0.04 %` of crit per missing
  point in every duel, battleground and world-PvP swing — and a fresh weapon can trail by 50+ points
  (a level-60 rogue picking up a mace sits at skill 1). Measured against the live DB, 2026-08-01:
  ```
  $ PGPASSWORD=… psql -X -q -h 127.0.0.1 -U mangos -d mangos
    set search_path=vanilla; select count(*) filter (where s.value > c.level*5) over_cap,
      count(*) filter (where s.value < c.level*5) under_cap, count(*) total
      from character_skill s join "character" c on c.guid = s.character_guid
      where s.skill in (44,172,45,46,54,160,229,43,55,136,162,173,176,253,226,228);
   over_cap | under_cap | total
         73 |     76763 | 88167

    select count(distinct s.character_guid) …  and s.value < c.level*5;
   21802     -- of 21,811 characters
  ```
  76,763 of 88,167 stored weapon-skill rows sit below their owner's `level × 5`, across **21,802 of
  21,811 characters**. Found while porting F11's `effective_crit_chance`: the skill selection sits
  two lines above the crit-taken line F11 moved.
- Resolution: FIXED 2026-08-01. Re-verified 2026-08-02: `combat::crit_skill` is at
  `crates/world-core/src/combat.rs:574-580` (`if side.victim_is_player {
  skill_max_for_level(side.attacker_level) } else { side.attacker_skill }`), read by
  `effective_crit_chance` at `combat.rs:548` and by `MapState::spell_crit_chance_weapon` in
  `crates/world-core/src/world.rs` (the `:487`/`:472`/`world.rs:59452` cited when this was
  written have moved; the code is unchanged). The `weapon` half of upstream's condition
  (`!ability || IsSpellUseWeaponSkill(ability)`) is deliberately NOT modelled: it only decides
  between the two arms when `!vsPlayerOrPet`, and in that case both the port and upstream use the
  weapon skill, so the arm it would select is unchanged. `IsSpellUseWeaponSkill` remains unported —
  recorded here rather than left silent.
- Fail-first (RED, with `side.attacker_skill` in place of `crit_skill(side)`):
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(the_crit_skill_term_ignores_weapon_skill_against_a_player_victim)'
  FAIL world-core combat::tests::the_crit_skill_term_ignores_weapon_skill_against_a_player_victim
    panicked at crates/world-core/src/combat.rs:1257:9:
    an untrained weapon must cost no crit in PvP, got 3
  ```
  GREEN:
  ```
      PASS world-core combat::tests::the_crit_skill_term_ignores_weapon_skill_against_a_player_victim
  ```

## F14: the glancing CHANCE does not cap the attacker's weapon skill at its level maximum [severity: minor] [reachability: 73 live weapon-skill rows across 11 characters]
- C++: `classic/src/game/Entities/Unit.cpp:3343-3344` (`Unit::CalculateEffectiveGlanceChance`):
  ```cpp
  const uint32 cap = GetSkillMaxForLevel();
  const uint32 skill = std::min(GetWeaponSkillValue(attType, victim), cap);
  ```
  The attacker's weapon skill is clamped to its own `level × 5` before the difference term, so
  +weapon-skill gear cannot buy glancing blows away past the cap. The DAMAGE half is deliberately
  different: `Unit::CalculateGlanceAmount` (:3377) is commented "Pre-2.0.1: uncapped skill value"
  and applies no cap.
- Rust: `crates/world-core/src/combat.rs` `effective_glance_chance` measured the raw
  `side.attacker_skill`.
- Difference: with skill above the cap the port computes a NEGATIVE difference and clamps the whole
  band to 0 — no glancing blows at all — where upstream keeps the flat base. Measured against the
  live DB, 2026-08-01: **73 weapon-skill rows across 11 characters** already sit above their
  owner's `level × 5` (same query as F13). Found while threading F10's `attacker_level`, which is
  what made the cap expressible.
- Resolution: FIXED 2026-08-01. Re-verified 2026-08-02: `combat::skill_capped_for_level` is at
  `crates/world-core/src/combat.rs:566-570`
  (`side.attacker_skill.min(skill_max_for_level(side.attacker_level))`), read by
  `effective_glance_chance` at `combat.rs:514` (the `:480`/`:442` cited when this was written
  have moved; the code is unchanged). The
  cap is applied to the CHANCE only; `glance_amount` is left uncapped, matching the oracle's split.
- Fail-first (RED, with the raw `side.attacker_skill`):
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(the_glance_chance_caps_weapon_skill_at_the_level_maximum)'
  FAIL world-core combat::tests::the_glance_chance_caps_weapon_skill_at_the_level_maximum
    panicked at crates/world-core/src/combat.rs:1283:9:
    skill past the level cap must not reduce the glancing band, got 0
  ```
  GREEN:
  ```
      PASS world-core combat::tests::the_glance_chance_caps_weapon_skill_at_the_level_maximum
  ```

## F7: Every player victim gets a 5% parry band; nothing ports the SPELL_EFFECT_PARRY gate [severity: major] [reachability: 20424 of 21811 live characters]
- C++: parry is a learned capability, not a universal one. `Spell::EffectParry`
  (src/game/Spells/SpellEffects.cpp:4894) does `m_caster->SetCanParry(true)`; `Unit::SetCanParry`
  (Entities/Unit.cpp:3043) re-runs `Player::UpdateParryPercentage`, which (Entities/StatSystem.cpp:465)
  starts `real = 0.0f` and only assigns `5.0f + GetTotalAuraModifier(SPELL_AURA_MOD_PARRY_PERCENT)`
  *inside* `if (CanParry())`, then stores `m_modParryChance = real`. `Unit::GetParryChance`
  (Unit.cpp:3433) is `(TYPEID_UNIT ? 5.0f : 0.0f) + m_modParryChance`, so an untrained player is 0.
  `Unit::CalculateEffectiveParryChance` (Unit.cpp:3267) then short-circuits at `chance < 0.005f`, and
  `Unit::RollMeleeOutcomeAgainst` (Unit.cpp:2742) only sets the die side
  `if (pVictim->CanParryInCombat(this))` — `CanParryInCombat` (Unit.cpp:3085) additionally requires
  not-disarmed, not-casting, and a usable BASE_ATTACK or OFF_ATTACK weapon.
- Rust: crates/world-core/src/combat.rs:321-334 opens the parry band unconditionally —
  `(5.0 + side.bonus_parry + diff * parry_factor).max(0.0)` — gated only on `side.behind`,
  `side.victim_stunned` and `side.ranged`. `MeleeSide` (combat.rs:57-119) carries no can-parry
  predicate and `MapState::melee_side` (crates/world-core/src/world.rs:59167-59200) supplies none,
  unlike `block_chance` (world.rs:59454) which returns 0.0 early for a non-blocker. The only
  `can_parry` expression in the tree, crates/world-core/src/update/player_create.rs:171
  (`matches!(player.class, 1 | 2 | 3 | 4 | 7) && main.is_some()`), reaches only the paperdoll
  (`combat::paperdoll_percentages`), never `roll_melee`/`roll_ability_hit`.
- Difference: every mage, priest, warlock, druid and shaman — and every martial-class character who
  has not trained Parry — mitigates 5% of incoming melee swings and weapon abilities that upstream
  would let land. Measured: spell 3127 is taught by wrapper 3128 from 87 trainer rows
  (warrior@6 / paladin@8 / hunter@8 / rogue@12, no shaman) and is held by 1387 of 21811 characters,
  so **20424 characters carry a parry band upstream gives them 0%**. Secondary, display-only:
  player_create.rs:171 lists class 7 (shaman) among parry classes, but zero shamans hold 3127 and no
  shaman trainer teaches 3128. Also missing from the gate: the disarm, in-cast, and
  has-a-usable-weapon conditions of `CanParryInCombat`. Creature side is correct (upstream's flat +5
  for TYPEID_UNIT), and no creature_template row in the live DB sets CREATURE_EXTRA_FLAG_NO_PARRY.
- Suggested fix: add a `can_parry: bool` to `MeleeSide` alongside the existing `block_chance`
  convention and zero the band when false; fill it in `melee_side` from
  `player.spells.contains(&3127)` plus `CanParryInCombat`'s weapon/disarm/casting conditions
  (creatures stay `true`, since no live template carries NO_PARRY). Re-point
  player_create.rs:171 at the same predicate so the paperdoll and the hit table cannot disagree, which
  also drops the incorrect shaman arm.
- Resolution: FIXED 2026-08-01. Re-verified 2026-08-02: `MeleeSide::can_parry` gates the band at
  `crates/world-core/src/combat.rs:464-466` (`if side.ranged || !side.can_parry || 5.0 +
  side.bonus_parry < CHANCE_EPSILON { 0.0 }`), and `MapState::can_parry` is at
  `crates/world-core/src/world.rs:60747-60766` — `PARRY_SPELLS: [u32; 3] = [3124, 3127, 18848]`
  (the three `SPELL_EFFECT_PARRY` rows, BY NUMBER) plus a wielded main- or off-hand weapon for a
  player, `true` for a creature, `false` otherwise. The `world.rs:59283` cited when this was
  written has moved; the code is unchanged.
  Re-derived from the oracle before touching anything, because getting the creature/player split
  backwards would be worse than the bug: `Unit::Unit` (`Unit.cpp:407`) sets `m_canParry = true`,
  **`Player::Player` (`Player.cpp:583`) sets it back to `false`**, and the only writer afterwards is
  `Spell::EffectParry` → `SetCanParry(true)`. So the creature default and the player default are
  opposites, and the port's unconditional 5% band was the player half of that being wrong.
  - `MeleeSide::can_parry` (combat.rs:120) — new field, documented with the split above.
  - `avoidance` (combat.rs:333) zeroes the band on `side.ranged || !side.can_parry`, so neither the
    5% base NOR the `SPELL_AURA_MOD_PARRY_PERCENT` bonus survives — matching
    `CalculateEffectiveParryChance`, which bails at `chance < 0.005f` *before* the skill-difference
    term, and `CanParryInCombat`, which refuses the die slot outright.
  - `MapState::can_parry` (world.rs:59283), filled in `melee_side`: a creature is `true`; a player
    needs a learned `SPELL_EFFECT_PARRY` row AND a usable weapon in either hand
    (`GetWeaponForAttack(BASE_ATTACK) || GetWeaponForAttack(OFF_ATTACK)`; the off-hand test requires
    `max_damage > 0`, so a shield does not count).
  - **Constant widened after checking by number, not name:** the finding named spell 3127, but
    `vanilla.spell_template` has **three** rows carrying `SPELL_EFFECT_PARRY` (effect id 22, verified
    against `SpellEffects.cpp:83`'s dispatch table): **3124, 3127 and 18848**, all passive
    (`attributes & 64`). Gating on 3127 alone would have left holders of the other two parryless. The
    port checks all three.
  - `player_create.rs` re-pointed at the same three ids, dropping the `matches!(class, 1|2|3|4|7)`
    approximation and with it the shaman arm — confirmed against the live DB below.
  - Not modeled, and unchanged from before: `CanParryInCombat`'s not-disarmed and not-casting
    conditions (`MeleeSide` carries neither), and `CREATURE_EXTRA_FLAG_NO_PARRY` / the Totem
    exclusion on the creature side (the port has no `ExtraFlags` column). Recorded as reductions, not
    fixed here.
- **Reachability re-measured 2026-08-01** (live `vanilla.character` + `character_spell`, all three
  parry rows): **1,387 of 21,811 characters** hold one, so **20,424 were parrying with a band
  upstream gives them 0%**. Per class: warrior 538/4508, paladin 113/1101, hunter 324/2739,
  rogue 412/3727, and **shaman 0/1607** — confirming the paperdoll's class-7 arm was pure
  over-grant. Priest, mage, warlock and druid hold none, as expected.
- **Suspected upstream bug:** none. The player/creature asymmetry looks like an oversight but is
  deliberate — `Unit::GetParryChance`'s `TYPEID_UNIT` arm carries a FIXME asking for the creature
  side to be data-driven, which only makes sense if the player side is intentionally spell-driven.
- Resolution: no upstream bug is claimed, so there is nothing to fix.

### Transcripts (F7)

RED — test written first, with `avoidance` still ungated:
```
thread 'combat::tests::a_victim_that_cannot_parry_opens_no_parry_band'
panicked at crates/world-core/src/combat.rs:1049:9:
a victim that cannot parry must open no band, got 10
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1133 skipped
```
GREEN — after adding `|| !side.can_parry`:
```
        PASS [   0.002s] (1/2) world-core combat::tests::a_victim_that_cannot_parry_opens_no_parry_band
        PASS [   0.002s] (2/2) world-core combat::tests::parry_auras_raise_the_parry_band
     Summary [   0.004s] 2 tests run: 2 passed, 1132 skipped
```
Whole crate: `SQLX_OFFLINE=true cargo nextest run -p world-core` → `1120 tests run: 1120 passed,
14 skipped`; `SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings` clean.

<!-- 2026-08-01: a stray unmatched ``` fence used to sit here (and a `​```markdown` one at EOF).
     Both opened a code block that swallowed every heading after them, which is exactly how
     findings go missing from the seeder. Removed. -->

# Acknowledged divergences
- Flat-5 parry/block base (no agility derivation) — explicitly intentional, UPSTREAM_SYNC.md:593.
- Glance damage factor fixed at 0.7 midpoint (combat.rs:41) instead of the per-roll 0.6-0.9
  multiplier — documented in the doc comment; damage-amount detail, outside this slice's roll-table
  scope (CalculateGlanceAmount is a separate function).
- Singleton -> owned `World`/`Map` service translation and ObjectGuid newtype: idiomatic, behavior
  preserved.
- ~~Elemental-melee resist->miss conversion (Unit.cpp:3824-3835) and the
  MOD_ATTACKER_MELEE_HIT_CHANCE / GetHitChance subtraction (3822, 3837) are not in `avoidance`~~ —
  **stale as of 2026-08-01.** The `GetHitChance` subtraction and the victim's
  `MOD_ATTACKER_MELEE/RANGED_HIT_CHANCE` term both ship: `MeleeSide::attacker_hit` is
  `attacker_weapon_hit(...) + hit_taken` (`world.rs:59523`, fed by
  `combat_math::attacker_chance_riders`). The elemental resist→miss conversion is still absent and
  has been promoted out of this list into **F12**.

# Deferred (tracked)
- ~~Ranged auto-shot / hunter ranged attacks — KNOWN combat note "Missing: ranged auto-shot
  (no hunters yet)". F4's dormant RANGED-ability path is adjacent to this.~~ **WITHDRAWN
  2026-08-01:** ranged auto-shot ships (`roll_ranged_hand`, `MeleeSide::ranged`), and F4's path is
  not dormant — 237 live RANGED-class spells run through it. See the F4 re-assessment.
- Weapon-skill crit/cap refinements — KNOWN "Missing: weapon-skill crit/cap refinements".
  (Glance/crush use raw rather than level-capped skill; the cap refinement is the deferred owner.)
  Confirmed still open 2026-08-01: `CalculateEffectiveCrushChance` caps the victim's defense at
  `GetSkillMaxForLevel()` and `CalculateEffectiveGlanceChance` caps the attacker's weapon skill the
  same way; `MeleeSide` carries neither cap.

# Ledger & tag discrepancies
- The agility coefficient note (UPSTREAM_SYNC.md:586-594) is accurate: `crit_from_agility`,
  `dodge_from_agility`, and `base_dodge_percent` match Player.cpp:4952-5026 and
  StatSystem.cpp:486-500 exactly (warrior 3.9/20, paladin/shaman/druid 4.6/20, hunter crit
  3.5/53 + dodge 1.8/26.5, rogue crit 2.2/29 + dodge 1.1/14.5, priest 11/20, mage 12.9/20,
  warlock 8.4/20; base-dodge 0/0.75/0.64/0/3.0/0/1.75/3.25/2.0/0/0.75).
- combat.rs module doc (lines 6-9) claims "Chances are evaluated in the reference's order on a
  single roll: miss, dodge, parry, block, glancing, crit, crushing, then a normal hit." The band
  ORDER is correct vs the UnitCombatDieSide enum (Unit.h:597-609, RESIST/DEFLECT unused in the
  white-swing path), but the miss and crush VALUES diverge (F1, F2). No tag points at a wrong file.

# Out of scope
- None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat symbols in this slice).

# Coverage
- C++ symbols in slice: RollMeleeOutcomeAgainst, CalculateEffective{Miss,Dodge,Parry,Block,Crit,
  Crush,Glance}Chance, Get{Dodge,Parry,Block}Chance, GetCritChance(3 overloads), GetMissChance,
  CanCrit, Can{Dodge,Parry,Block,Crush,Glance}InCombat (+ attacker overloads), the UnitCombatDieSide
  enum/Die ordering, and (cross-checked) MeleeSpellHitResult + the Can*Ability gates. All located
  via the `upstream:` tags in combat.rs and the StatSystem agility helpers.
- mapped via tags: all of the above; missing: none (DEFLECT band intentionally not modeled — F4).
- Delegated (wow_srp/gtker): none — this is hand-written combat math, no wire layout in slice.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib combat::` -> 21 passed, 0 failed.
  Note: no existing test exercises the diff>10 miss regime (F1) or the deficit 8-14 crush window
  (F2), which is why both divergences pass CI today.

## Fix history (first pass, 2026-06-14)
HISTORICAL — all three notes below were re-verified against today's tree on 2026-08-02 and their
claims now live in each finding's own `- Resolution:` bullet with current `file:line`. Many of the
`combat.rs` line numbers quoted in them have moved; none of the behaviour has. F4 is NOT closed by
any of these three notes — its own dated `- Resolution:` bullet (2026-08-02, the
`ability_avoid_bands` pass) is what closes it, and F15 was filed out of the same work.

FIXED in commit (pending) 2026-06-14: F1 — beyond-10 miss slope corrected to 0.6/point (3%/level); F2 — crush gated on deficit >= 15. Tests added. F3 (glance victim-level>10 gate) minor, open.

## Fix history (F3)
FIXED 2026-06-14: `MeleeSide` gained `victim_level`; the glance band is now gated on `victim_level > 10` (port of `CanGlanceInCombat`'s level check) alongside the player-vs-creature predicate. `melee_side` populates it from the victim entity's level. Test: `glancing_is_suppressed_against_level_ten_and_below`. ~~F4 (ranged-ability deflect) remains the only open item.~~ **F1–F3 closed.**

## Fix history (F6, F8, F9) — 2026-08-01
FIXED in `crates/world-core/src/combat.rs` only (the pass owned `combat.rs` + `world/combat_math.rs`):
**F6** the sitting-player auto-crit is gated on the attacker's `CanCrit` and falls through to the
ordinary die (`:420`); **F8** (new) the miss band regained the pre-WotLK 1% floor, with upstream's
in-place `difference -= 10` decrement replicated so the floor triggers at the right threshold on
each side (`:319`/`:344`/`:399`); **F9** (new) every avoidance band now short-circuits on the
victim's own chance at `< 0.005` before the skill-difference term, and the block band's duplicate
`> 0.0` spelling was deleted (`:295`/`:361`/`:386`/`:391`). Tests:
`a_crit_incapable_attacker_does_not_auto_crit_a_sitting_player`,
`a_wide_skill_deficit_keeps_an_unavoidable_one_percent_miss`,
`a_band_debuffed_below_the_epsilon_is_not_resurrected_by_skill_difference` — each written RED first
(transcripts under the respective finding).
Resolution: the replicated decrement is not an upstream bug (see F8's last resolution); unchanged.

**Still open on this report, all blocked on `crates/world-core/src/world.rs` and escalated, none
deferred:** F4 (RANGED-ability dodge/parry + the DEFLECT band), F5-block (aura 51 into
`block_chance`), F10 (wand-user glance chance), F11 (`crit_chance` / `crit_taken` split),
F12 (elemental resist→miss). Verification for this pass:
`SQLX_OFFLINE=true cargo nextest run -p world-core` → **1129 passed, 14 skipped**;
`SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings` → clean;
`rustfmt --check` on both owned files → clean.

