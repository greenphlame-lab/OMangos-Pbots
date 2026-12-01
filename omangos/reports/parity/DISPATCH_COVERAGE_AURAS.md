---
area: auras — dispatch coverage
slice: SpellAuras.cpp AuraHandler table (aura-type dispatch coverage)
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (frontmatter added 2026-08-03 — this report declared findings with no frontmatter, so neither status check could ever fire on it; the status is derived from its own findings, re-derive if you touch them)
checked: 2026-08-03
---

# Aura dispatch coverage — `AuraHandler[TOTAL_AURAS]` vs the Rust port

Status: **PARTIAL** — F54 fixed earlier; **F17 + F45 fixed 2026-08-01** (Batch C of
`TRIAGE_auras_p0_remainder.md`, the water-breathing pair); **F18 + F30 + F42 fixed 2026-08-01**
(the `aura_side_effects` side-effect cluster: MOD_STALKED's per-observer `UNIT_DYNFLAG_TRACK_UNIT`,
WATER_WALK, and GHOST — landed as one pass because the ghost handler's water-walk toggle is gated
on the water-walk aura). New gaps found while fixing them: **F61 / F62 / F63**.
**Batch W6, 2026-08-02** landed eight more: **F7** (PROC_TRIGGER_DAMAGE), **F21** (MANA_SHIELD, both
halves), **F31** (SAFE_FALL), **F35** (MOD_UNATTACKABLE — note its dispatch line names the WRONG
flag; see the verdict), **F43** (AURAS_VISIBLE), **F44** (UNTRACKABLE), **F46** (SPELL_MAGNET),
**F47** (TRACK_STEALTHED), **F48** (MOD_RESISTANCE_OF_STAT_PERCENT) and **F49**
(MOD_BASE_RESISTANCE). Per-finding verdicts are written under each heading; one shared-file
follow-up is owed under F47 (`update/player_create.rs`'s login byte-0 word). The remaining
findings stay `open`.
**Evidence audit 2026-08-03** re-verified 37 `FIXED` ledger rows against today's code, the oracle
`AuraHandler[TOTAL_AURAS]` table and the live `vanilla` schema. Every aura id in this report maps to
the handler symbol the row claims, and 35 of the 37 hold — each now carries a `- Resolution:` bullet.
**Two do NOT and are re-opened: F14** (aura 115 reaches direct heals only; the periodic-heal fold
never takes the flat term) **and F32** (aura 35 is folded for `POWER_MANA` only, so Vigor 14983 —
this report's own example, held by 30 characters — still does nothing). Both carry a dated
`- Status 2026-08-03:` bullet instead of a resolution; their `FIXED` ledger rows overstate.

Scope: every row of `pAuraHandler AuraHandler[TOTAL_AURAS]` in
`classic/src/game/Spells/SpellAuras.cpp:59-253` (192 rows, ids 0..191), minus the 17 rows that
carry no behaviour upstream (`HandleNULL` on id 0 and the 16 `HandleUnused` rows: 46, 48, 50, 63,
70, 90, 111, 119, 145, 146, 157, 163, 164, 173, 181, 189). That leaves **175 real handlers** —
128 direct `Handle*` handlers plus 47 `HandleNoImmediateEffect` rows, which are *not* unhandled:
upstream implements them at a consumption site and the trailing comment usually names it.

## Headline

| | count |
|---|---|
| real handlers (rows that carry behaviour) | 175 |
| handled | 118 |
| partial | 6 |
| absent | 51 |
| absent **and** player/creature-reachable | 42 of 51 |
| partial **and** reachable | 6 of 6 |

Three of the 51 absent rows are absent because the port defines the aura constant with the
**wrong numeric id** — the lookup compiles, runs, and silently reads a different aura. Those are
called out in their own section below, because they are two bugs each: the intended aura does
nothing, and an unrelated aura is read in its place.

## Absent and partial, ranked by reachable spell count

`n` = spells in `vanilla.spell_template` carrying the id in `effectapplyauraname1/2/3`.
`reach` = of those, how many are reachable by a player or a creature (see "How I verified").

| reach | n | id | name | C++ handler | example spell | what upstream does / what is missing |
|---:|---:|---:|---|---|---|---|
| 82 | 119 | 77 | `SPELL_AURA_MECHANIC_IMMUNITY` | `HandleModMechanicImmunity` | 768 Cat Form | **partial** — ported: crates/world-core/src/world/spell_math.rs:338/368 `MECHANIC_IMMUNITY => misc == cc.mechanic \|\| misc == cc_effect_mechanic`. Missing: same: caster-side purge only. Blessing of Freedom / Cat Form's snare immunity does not stop an incoming root/snare from landing |
| 43 | 48 | 142 | `SPELL_AURA_MOD_BASE_RESISTANCE_PCT` | `HandleAuraModBaseResistancePercent` | 1178 Bear Form (Passive) | BASE_PCT resistance (bear/dire-bear form armor); the resistance chain folds no BASE_PCT term |
| 36 | 48 | 41 | `SPELL_AURA_DISPEL_IMMUNITY` | `HandleAuraModDispelImmunity` | 550 Nullify Poison | **partial** — ported: crates/world-core/src/world/spell_math.rs:367 `DISPEL_IMMUNITY => misc == cc.dispel`. Missing: same: caster-side purge only; the holder gains no dispel-type immunity against incoming spells or against Dispel Magic |
| 34 | 77 | 51 | `SPELL_AURA_MOD_BLOCK_PERCENT` | `HandleAuraModBlockPercent` | 2565 Shield Block | +block% never reaches the melee roll; block_chance (world.rs:58210) is a flat 5% from shield+passive |
| 27 | 67 | 47 | `SPELL_AURA_MOD_PARRY_PERCENT` | `HandleAuraModParryPercent` | 3238 Nimble Reflexes | +parry% never reaches the melee roll; MeleeSides has no parry-aura field (crates/world-core/src/combat.rs:60-100) |
| 23 | 42 | 131 | `SPELL_AURA_MOD_RANGED_ATTACK_POWER_VERSUS` | `HandleNoImmediateEffect (Unit::MeleeDamageBonusDone)` | 14097 Demon Slaying 45 | ranged AP vs a creature type; only named in a doc comment (world.rs:59292) disambiguating aura 140 |
| 19 | 47 | 43 | `SPELL_AURA_PROC_TRIGGER_DAMAGE` | `HandleNoImmediateEffect (Unit::ProcDamageAndSpellFor)` | 8788 Lightning Shield | a proc that deals flat damage back on a combat event; no proc arm reads aura 43 (Lightning Shield's damage is only its 15 shield sibling where present) |
| 19 | 19 | 132 | `SPELL_AURA_MOD_INCREASE_ENERGY_PERCENT` | `HandleAuraModIncreaseEnergyPercent` | 11232 Arcane Mind | percent +max-power (Arcane Mind); unreferenced |
| 16 | 46 | 34 | `SPELL_AURA_MOD_INCREASE_HEALTH` | `HandleAuraModIncreaseHealth` | 1178 Bear Form (Passive) | flat +max-health aura; recompute_max_vitals (world.rs:25509) folds only stamina, gear and aura 133 |
| 13 | 17 | 158 | `SPELL_AURA_MOD_SHIELD_BLOCKVALUE` | `HandleShieldBlockValue` | 22852 Block Value 23 | flat +shield block value (block-value enchants/trinkets); block_value reads no aura |
| 12 | 20 | 11 | `SPELL_AURA_MOD_TAUNT` | `HandleModTaunt` | 355 Taunt | **partial** — ported: crates/world-core/src/world.rs:24879 `apply_taunt` is reached only from `SPELL_EFFECT_ATTACK_ME` (114); crates/world-core/src/spells.rs:2407 uses aura 11 only to classify threat rows. Missing: aura 11 alone never taunts: 16 of the 20 aura-11 spells carry no ATTACK_ME effect (Challenging Shout 1161, Mocking Blow 694, Growl ranks) |
| 11 | 20 | 17 | `SPELL_AURA_MOD_STEALTH_DETECT` | `HandleModStealthDetect` | 2836 Detect Traps | MIS-NUMBERED: crates/world-core/src/auras.rs:36 `pub const AURA_MOD_STEALTH_DETECT: u32 = 44;` — 44 is TRACK_CREATURES. The detection sum at auras.rs:1234 therefore reads tracking auras (whose amount is 0) and never sees a real aura-17 modifier. |
| 10 | 11 | 122 | `SPELL_AURA_MOD_OFFHAND_DAMAGE_PCT` | `HandleModOffhandDamagePercent` | 13715 Dual Wield Specialization | off-hand damage percent (Dual Wield Specialization); the off-hand swing halves damage with no aura fold |
| 9 | 14 | 115 | `SPELL_AURA_MOD_HEALING` | `HandleNoImmediateEffect (Unit::SpellBaseHealingBonusTaken)` | 604 Dampen Magic | +healing TAKEN; healing_taken_mult (aura_state.rs:191) folds only the percent aura 118, never the flat 115 |
| 8 | 10 | 150 | `SPELL_AURA_MOD_SHIELD_BLOCKVALUE_PCT` | `HandleShieldBlockValue` | 16253 Shield Specialization | percent shield-block-value; block_value (world.rs:58641) is shield block + strength/20 only |
| 8 | 8 | 113 | `SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN` | `HandleNoImmediateEffect (Unit::MeleeDamageBonusTaken)` | 2651 Elune's Grace | flat ranged-damage-taken modifier (Elune's Grace, Windwall); the taken chain (world.rs:58428) folds 14/125/87/126 only |
| 7 | 14 | 82 | `SPELL_AURA_WATER_BREATHING` | `HandleWaterBreathing` | 131 Water Breathing | unlimited breath; environment.rs's breath timer has a `breathing_multiplier` but nothing sets it from an aura |
| 7 | 7 | 68 | `SPELL_AURA_MOD_STALKED` | `HandleAuraModStalked` | 1130 Hunter's Mark | **partial** — ported: crates/world-core/src/spells.rs:2789 `has_aura_kind(spell, SPELL_AURA_MOD_STALKED)` (single-target tracking predicate). Missing: the aura's own effect is missing: upstream `HandleAuraModStalked` sets `UNIT_DYNFLAG_TRACK_UNIT` so the caster sees the marked target on the minimap; nothing writes that flag |
| 6 | 15 | 58 | `SPELL_AURA_MOD_INCREASE_SWIM_SPEED` | `HandleAuraModIncreaseSwimSpeed` | 3363 Summon Riding Gryphon | swim speed is never derived from auras; run_speed_rate (world.rs:56585) handles only 31/32/33 |
| 6 | 12 | 141 | `SPELL_AURA_MOD_RANGED_AMMO_HASTE` | `HandleRangedAmmoHaste` | 14824 Haste | ammo-driven ranged haste (Quick Shots/Haste ranks); ranged_swing_interval (world.rs:59288) folds only 140 |
| 6 | 10 | 97 | `SPELL_AURA_MANA_SHIELD` | `HandleManaShield` | 1463 Mana Shield | mana-fuelled absorb; AuraBook::absorb (auras.rs:815) consumes only aura 69 |
| 6 | 9 | 180 | `SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS` | `HandleNoImmediateEffect (Unit::SpellDamageBonusDone)` | 22849 Increase Spell Dam Undead 35 | flat spell damage vs a creature type (Rune of the Dawn, +spell dmg vs undead); spell_damage_benefit (world.rs:28433) folds no versus term |
| 6 | 8 | 75 | `SPELL_AURA_MOD_LANGUAGE` | `HandleNoImmediateEffect (WorldSession::HandleMessagechatOpcode)` | 1714 Curse of Tongues | forced chat language (Curse of Tongues); crates/world-core/src/world.rs:42854 states it explicitly: "SPELL_AURA_MOD_LANGUAGE overrides are not yet modelled" |
| 6 | 6 | 169 | `SPELL_AURA_MOD_CRIT_PERCENT_VERSUS` | `HandleNoImmediateEffect (Unit::SpellCriticalBonus)` | 19151 Humanoid Slaying | +crit% vs a creature type (Humanoid Slaying etc.); unreferenced |
| 5 | 26 | 38 | `SPELL_AURA_STATE_IMMUNITY` | `HandleAuraModStateImmunity` | 13847 Recklessness | **partial** — ported: crates/world-core/src/world/spell_math.rs:363 `STATE_IMMUNITY => misc == cc_aura_type` (SpellCancelsAuraEffect). Missing: only the caster-side CC-purge role is ported; a holder of a STATE_IMMUNITY aura is not immune to incoming auras of that type (no `m_spellImmune[IMMUNITY_STATE]` equivalent — crates/world-core/src/world.rs:58018 reads only the `creature_immunities` DB table) |
| 4 | 13 | 60 | `SPELL_AURA_MOD_PACIFY_SILENCE` | `HandleAuraModPacifyAndSilence` | 851 Polymorph: Sheep | the combined pacify+silence aura; the CC gates check only 25 and 27 separately |
| 4 | 5 | 127 | `SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS` | `HandleNoImmediateEffect (Unit::MeleeDamageBonusDone)` | 1130 Hunter's Mark | MIS-NUMBERED: crates/world-core/src/world.rs:58930 `const RANGED_ATTACK_POWER_ATTACKER_BONUS: u32 = 163;` — 163 is MOD_CRIT_DAMAGE_BONUS (a HandleUnused row). roll_ranged_hand therefore never sees Hunter's Mark's ranged-AP bonus. |
| 3 | 17 | 40 | `SPELL_AURA_DAMAGE_IMMUNITY` | `HandleAuraModDmgImmunity` | 16621 Self Invulnerability | the holder takes no damage of the school in misc; `school_immune` (world.rs:57993) reads only aura 39 |
| 3 | 13 | 37 | `SPELL_AURA_EFFECT_IMMUNITY` | `HandleAuraModEffectImmunity` | 24937 Using Control Console | the holder gains no immunity to a spell effect type (`m_spellImmune[IMMUNITY_EFFECT]` has no equivalent) |
| 3 | 6 | 104 | `SPELL_AURA_WATER_WALK` | `HandleAuraWaterWalk` | 546 Water Walking | the aura is only named in the shapeshift purge list (world.rs:55656); no apply path sends the water-walk move flag to a player (the only water-walk setters are the GM command and a summon script) |
| 3 | 5 | 144 | `SPELL_AURA_SAFE_FALL` | `HandleAuraSafeFall` | 1860 Safe Fall | reduced fall distance; world.rs:59061 says so in-line: "Safe Fall (144) height reduction is not modeled" |
| 2 | 22 | 35 | `SPELL_AURA_MOD_INCREASE_ENERGY` | `HandleAuraModIncreaseEnergy` | 14983 Vigor | flat +max-power aura; the max-power computation reads no aura |
| 2 | 20 | 73 | `SPELL_AURA_MOD_POWER_COST_SCHOOL` | `HandleModPowerCost` | 15646 Burst of Knowledge | flat per-school spell-cost reduction; same site |
| 2 | 5 | 129 | `SPELL_AURA_MOD_SPEED_ALWAYS` | `HandleAuraModIncreaseSpeed` | 1557 Full Speed | the always-applies speed boost (ignores the mounted/unmounted split); run_speed_rate reads only 31 |
| 2 | 3 | 93 | `SPELL_AURA_MOD_UNATTACKABLE` | `HandleModUnattackable` | 4511 Phase Shift | `UNIT_FLAG_NON_ATTACKABLE`/target drop (Divine Intervention, Phase Shift); no reference anywhere |
| 2 | 3 | 172 | `SPELL_AURA_MOD_MOUNTED_SPEED_NOT_STACK` | `HandleAuraModIncreaseMountedSpeed` | 26022 Pursuit of Justice | non-stacking mounted boost (Pursuit of Justice); run_speed_rate reads only 32 |
| 2 | 3 | 185 | `SPELL_AURA_MOD_ATTACKER_RANGED_HIT_CHANCE` | `HandleNoImmediateEffect (Unit::CalculateEffectiveMissChance)` | 30894 Heightened Senses | attacker's ranged hit chance against the holder; unreferenced |
| 2 | 2 | 187 | `SPELL_AURA_MOD_ATTACKER_MELEE_CRIT_CHANCE` | `HandleNoImmediateEffect (Unit::CalculateEffectiveCritChance)` | 30892 Sleight of Hand | attacker's melee crit chance against the holder; unreferenced |
| 2 | 2 | 188 | `SPELL_AURA_MOD_ATTACKER_RANGED_CRIT_CHANCE` | `HandleNoImmediateEffect (Unit::CalculateEffectiveCritChance)` | 30892 Sleight of Hand | attacker's ranged crit chance against the holder; unreferenced |
| 1 | 5 | 72 | `SPELL_AURA_MOD_POWER_COST_SCHOOL_PCT` | `HandleModPowerCostPCT` | 23734 Nature Aligned | percent spell-cost reduction; spells::power_cost (spells.rs:2136) applies no aura |
| 1 | 4 | 130 | `SPELL_AURA_MOD_MOUNTED_SPEED_ALWAYS` | `HandleAuraModIncreaseMountedSpeed` | 13587 Mount Speed | always-applies mounted boost; run_speed_rate reads only 32 |
| 1 | 3 | 95 | `SPELL_AURA_GHOST` | `HandleAuraGhost` | 9036 Ghost | **partial** — ported: crates/world-core/src/world/resurrect_ops.rs:127 `player.player_flags \|= PLAYER_FLAGS_GHOST` (repop) and :222/:368/:609/:659 clear it. Missing: the ghost state is set/cleared by the repop & resurrect paths directly, never derived from the aura; the port applies spell 8326 (world.rs:872) but no code reads aura 95, so an aura-95 application/removal from any other source is a no-op |
| 1 | 2 | 100 | `SPELL_AURA_AURAS_VISIBLE` | `HandleAurasVisible` | 2855 Detect Magic | `UNIT_DYNFLAG_TRACK_UNIT`-style aura visibility to the caster (Detect Magic); unreferenced |
| 1 | 2 | 120 | `SPELL_AURA_UNTRACKABLE` | `HandleAuraUntrackable` | 13161 Aspect of the Beast | hides the holder from Track Humanoids/Beasts; unreferenced |
| 1 | 2 | 155 | `SPELL_AURA_MOD_WATER_BREATHING` | `HandleModWaterBreathing` | 5227 Underwater Breathing | breath-timer multiplier (Underwater Breathing racial); environment.rs's `breathing_multiplier` is never set from an aura |
| 1 | 1 | 96 | `SPELL_AURA_SPELL_MAGNET` | `HandleNoImmediateEffect (Unit::SelectMagnetTarget)` | 8178 Grounding Totem Effect | Grounding Totem: the aura redirects a single-target spell onto the magnet; no magnet selection exists |
| 1 | 1 | 151 | `SPELL_AURA_TRACK_STEALTHED` | `HandleAuraTrackStealthed` | 19885 Track Hidden | Track Hidden: see stealthed units on the minimap; unreferenced |
| 1 | 1 | 182 | `SPELL_AURA_MOD_RESISTANCE_OF_STAT_PERCENT` | `HandleAuraModResistenceOfStatPercent` | 28574 Arcane Resilience | resistance derived from a stat percent (Arcane Resilience); unreferenced |
| 0 | 12 | 83 | `SPELL_AURA_MOD_BASE_RESISTANCE` | `HandleModBaseResistance` | 819 Toughness | flat BASE_VALUE resistance; refresh_aura_modifiers (aura_state.rs:716) folds only 22, 101 and 143 |
| 0 | 3 | 191 | `SPELL_AURA_USE_NORMAL_MOVEMENT_SPEED` | `HandleAuraModUseNormalSpeed` | 29894 Sillithus Flag, Alliance, and speed limit (DND) | forces base movement speed (Silithus flag carriers, "I can't drive 55"); unreferenced |
| 0 | 2 | 183 | `SPELL_AURA_MOD_CRITICAL_THREAT` | `HandleNoImmediateEffect (ThreatCalcHelper::CalcThreat)` | 28746 Plagueheart | crit-threat multiplier. crates/world-core/src/auras.rs:67-82 declares it deliberately inert with a written argument (both carriers unreachable in 1.12); no porting-doc row records the divergence, so it is listed here |
| 0 | 1 | 147 | `SPELL_AURA_MECHANIC_IMMUNITY_MASK` | `HandleModMechanicImmunityMask` | 18747 Blue Dragon Immunity (PT) | mask-form mechanic immunity consulted by IsImmuneToSpell/IsImmuneToSpellEffect; unreferenced |
| 0 | 0 | 114 | `SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN_PCT` | `HandleNoImmediateEffect (Unit::MeleeDamageBonusTaken)` | — | percent ranged-damage-taken modifier; same site |
| 0 | 0 | 152 | `SPELL_AURA_MOD_DETECTED_RANGE` | `HandleNoImmediateEffect (Creature::GetAttackDistance)` | — | MIS-NUMBERED: crates/world-core/src/auras.rs:117 `pub const AURA_MOD_DETECTED_RANGE: u32 = 135;` — 135 is MOD_HEALING_DONE. The aggro scan (world.rs:21383) therefore adds the player's +healing total to the creature aggro radius. |
| 0 | 0 | 167 | `SPELL_AURA_MOD_RANGED_ATTACK_POWER_PCT` | `HandleAuraModRangedAttackPowerPercent` | — | percent ranged AP; total_ranged_attack_power (world.rs:58355) folds only the flat 124 |
| 0 | 0 | 171 | `SPELL_AURA_MOD_SPEED_NOT_STACK` | `HandleAuraModIncreaseSpeed` | — | non-stacking speed boost; run_speed_rate reads only 31 |
| 0 | 0 | 184 | `SPELL_AURA_MOD_ATTACKER_MELEE_HIT_CHANCE` | `HandleNoImmediateEffect (Unit::CalculateEffectiveMissChance)` | — | attacker's melee hit chance against the holder; unreferenced |

## The three mis-numbered constants (silent wrong-aura reads)

These do not appear as gaps to any name-based search — the constant is named after the right
aura, documented with the right upstream symbol, and used at the right consumption site. Only the
number is wrong, so the read succeeds against a different aura type.

| declared | value | actual aura at that value | consumption site | consequence |
|---|---:|---|---|---|
| `AURA_MOD_STEALTH_DETECT` (`crates/world-core/src/auras.rs:36`) | `44` | `SPELL_AURA_TRACK_CREATURES` | `crates/world-core/src/auras.rs:1234` `.filter(\|&&(kind, _, _)\| kind == AURA_MOD_STEALTH_DETECT)` in `stealth_detection_strength_of` | aura 17 (`MOD_STEALTH_DETECT`, 20 spells / 11 reachable — Detect Traps 2836, Stealth Detection 8279/12418) contributes nothing to detection. The false read is benign in practice: every aura-44 row has `effectbasepoints1 = 0`. Aura 44's own tracking behaviour is separately correct at `world.rs:55240`. |
| `AURA_MOD_DETECTED_RANGE` (`crates/world-core/src/auras.rs:117`) | `135` | `SPELL_AURA_MOD_HEALING_DONE` | `crates/world-core/src/world.rs:21383` `modifier_total(player, auras::AURA_MOD_DETECTED_RANGE, 0)` inside the creature aggro scan | **live behavioural bug**: a player's summed +healing-done (aura 135 — 156 spells, 111 reachable; every +healing item, Blessing of Light, Holy Specialization, every healing-power enchant) is added, **in yards**, to the radius at which creatures aggro that player. `aggro_radius_with` (world.rs:480) has only a 5-yard floor, no ceiling, so a healer carrying +150 healing is seen by every creature in the visibility neighbourhood — in practice everything `entities_near` returns. The real aura 152 has 0 carriers in 1.12, so nothing is lost on that side; the damage is entirely the false read. |
| `RANGED_ATTACK_POWER_ATTACKER_BONUS` (`crates/world-core/src/world.rs:58930`) | `163` | `SPELL_AURA_MOD_CRIT_DAMAGE_BONUS` (a `HandleUnused` row) | `crates/world-core/src/world.rs:58962` `modifier_total(target, RANGED_ATTACK_POWER_ATTACKER_BONUS, 0)` in `roll_ranged_hand` | aura 127 (5 spells / 4 reachable — **Hunter's Mark** 1130 and its ranks) never adds its ranged-AP bonus to a shot at the marked target. Hunter's Mark is a level-6 hunter ability with a talent (Improved Hunter's Mark) that scales exactly this number. The false read finds nothing (aura 163 has 1 unreachable carrier). |

## `HandleNoImmediateEffect` rows whose named implementation site I could not find

Upstream's comment names where the behaviour actually lives. For these 16 rows (of 47) I found no
Rust equivalent at the named site or anywhere else. These are the quietest gaps: nothing in the
port even mentions the aura, so an `AuraHandler`-shaped review finds only a `HandleNoImmediateEffect`
row and moves on.

| reach | n | id | name | upstream site named in the C++ comment |
|---:|---:|---:|---|---|
| 23 | 42 | 131 | `SPELL_AURA_MOD_RANGED_ATTACK_POWER_VERSUS` | Unit::MeleeDamageBonusDone |
| 19 | 47 | 43 | `SPELL_AURA_PROC_TRIGGER_DAMAGE` | Unit::ProcDamageAndSpellFor |
| 9 | 14 | 115 | `SPELL_AURA_MOD_HEALING` | Unit::SpellBaseHealingBonusTaken |
| 8 | 8 | 113 | `SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN` | Unit::MeleeDamageBonusTaken |
| 6 | 9 | 180 | `SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS` | Unit::SpellDamageBonusDone |
| 6 | 8 | 75 | `SPELL_AURA_MOD_LANGUAGE` | WorldSession::HandleMessagechatOpcode |
| 6 | 6 | 169 | `SPELL_AURA_MOD_CRIT_PERCENT_VERSUS` | Unit::DealDamageBySchool, Unit::DoAttackDamage, Unit::SpellCriticalBonus |
| 4 | 5 | 127 | `SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS` | Unit::MeleeDamageBonusDone |
| 2 | 3 | 185 | `SPELL_AURA_MOD_ATTACKER_RANGED_HIT_CHANCE` | Unit::CalculateEffectiveMissChance |
| 2 | 2 | 187 | `SPELL_AURA_MOD_ATTACKER_MELEE_CRIT_CHANCE` | Unit::CalculateEffectiveCritChance |
| 2 | 2 | 188 | `SPELL_AURA_MOD_ATTACKER_RANGED_CRIT_CHANCE` | Unit::CalculateEffectiveCritChance |
| 1 | 1 | 96 | `SPELL_AURA_SPELL_MAGNET` | Unit::SelectMagnetTarget |
| 0 | 2 | 183 | `SPELL_AURA_MOD_CRITICAL_THREAT` | ThreatCalcHelper::CalcThreat |
| 0 | 0 | 114 | `SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN_PCT` | Unit::MeleeDamageBonusTaken |
| 0 | 0 | 152 | `SPELL_AURA_MOD_DETECTED_RANGE` | Creature::GetAttackDistance |
| 0 | 0 | 184 | `SPELL_AURA_MOD_ATTACKER_MELEE_HIT_CHANCE` | Unit::CalculateEffectiveMissChance |

## Handled (118) — each claim checkable at the cited line

| id | name | n / reach | where in the Rust port |
|---:|---|---:|---|
| 1 | `SPELL_AURA_BIND_SIGHT` | 4 / 2 | crates/world-core/src/world.rs:55195 `auras::AURA_BIND_SIGHT \| auras::AURA_FAR_SIGHT =>` set_view/detach_viewpoint |
| 2 | `SPELL_AURA_MOD_POSSESS` | 13 / 8 | crates/world-core/src/world.rs:55155 `AURA_MOD_POSSESS` -> handle_charm(possess=true) |
| 3 | `SPELL_AURA_PERIODIC_DAMAGE` | 722 / 555 | crates/world-core/src/world/aura_state.rs:868 `const PERIODIC_DAMAGE: u32 = 3` -> tick_periodic_damage |
| 4 | `SPELL_AURA_DUMMY` | 524 / 210 | crates/world-core/src/world.rs:23165 `.filter(\|&(_, &kind)\| kind == auras::AURA_DUMMY)` (spellmod) + world.rs:36371 dummy proc |
| 5 | `SPELL_AURA_MOD_CONFUSE` | 44 / 26 | crates/world-core/src/world/aura_state.rs:72 `has_kind(unit, auras::AURA_MOD_CONFUSE)` + world.rs:55000 CC arm |
| 6 | `SPELL_AURA_MOD_CHARM` | 49 / 25 | crates/world-core/src/world.rs:55153 `auras::AURA_MOD_CHARM` -> handle_charm |
| 7 | `SPELL_AURA_MOD_FEAR` | 74 / 54 | crates/world-core/src/world/aura_state.rs:65 `has_kind(unit, auras::AURA_MOD_FEAR)` + world.rs:55001 |
| 8 | `SPELL_AURA_PERIODIC_HEAL` | 161 / 131 | crates/world-core/src/world/aura_state.rs:869 `PERIODIC_HEAL` arm of process_auras |
| 9 | `SPELL_AURA_MOD_ATTACKSPEED` | 29 / 13 | crates/world-core/src/world.rs:59252 `const MOD_ATTACKSPEED: u32 = 9` -> attack_haste_mult in swing_interval |
| 10 | `SPELL_AURA_MOD_THREAT` | 49 / 37 | crates/world-core/src/world/threat_state.rs:72 `const MOD_THREAT: u32 = 10` -> modifier_total_masked in add_threat |
| 12 | `SPELL_AURA_MOD_STUN` | 411 / 250 | crates/world-core/src/world/aura_state.rs:71 `has_kind(unit, auras::AURA_MOD_STUN)` + world.rs:54996 CC arm |
| 13 | `SPELL_AURA_MOD_DAMAGE_DONE` | 950 / 271 | crates/world-core/src/auras.rs:899 `const MOD_DAMAGE_DONE: u32 = 13` -> spell_damage_benefit_masked |
| 14 | `SPELL_AURA_MOD_DAMAGE_TAKEN` | 106 / 70 | crates/world-core/src/world.rs:27672 / :58434 `const MOD_DAMAGE_TAKEN: u32 = 14` -> modifier_total_masked |
| 15 | `SPELL_AURA_DAMAGE_SHIELD` | 80 / 57 | crates/world-core/src/world.rs:36003 `const DAMAGE_SHIELD: u32 = 15` -> reflect_damage_shields |
| 16 | `SPELL_AURA_MOD_STEALTH` | 39 / 22 | crates/world-core/src/world.rs:55155 `auras::AURA_MOD_STEALTH` + spell_math.rs:476 stealth state |
| 18 | `SPELL_AURA_MOD_INVISIBILITY` | 39 / 18 | crates/world-core/src/auras.rs:1170 `AURA_MOD_INVISIBILITY =>` in Invisibility::from_auras |
| 19 | `SPELL_AURA_MOD_INVISIBILITY_DETECTION` | 25 / 16 | crates/world-core/src/auras.rs:1175 `AURA_MOD_INVISIBILITY_DETECTION =>` |
| 20 | `SPELL_AURA_OBS_MOD_HEALTH` | 15 / 11 | crates/world-core/src/world/aura_state.rs:879 `OBS_MOD_HEALTH` periodic arm |
| 21 | `SPELL_AURA_OBS_MOD_MANA` | 7 / 5 | crates/world-core/src/world/aura_state.rs:880 `OBS_MOD_MANA` periodic arm |
| 22 | `SPELL_AURA_MOD_RESISTANCE` | 759 / 268 | crates/world-core/src/world/aura_state.rs:717 `const MOD_RESISTANCE: u32 = 22` + world.rs:27942 victim_resistance |
| 23 | `SPELL_AURA_PERIODIC_TRIGGER_SPELL` | 485 / 219 | crates/world-core/src/world/aura_state.rs:872 `PERIODIC_TRIGGER` -> execute_cast per tick |
| 24 | `SPELL_AURA_PERIODIC_ENERGIZE` | 59 / 38 | crates/world-core/src/world/aura_state.rs:873 `PERIODIC_ENERGIZE` -> tick_periodic_energize |
| 25 | `SPELL_AURA_MOD_PACIFY` | 23 / 14 | crates/world-core/src/world.rs:55818 `has_kind(unit, auras::AURA_MOD_PACIFY)` + :21850 attack gate |
| 26 | `SPELL_AURA_MOD_ROOT` | 148 / 89 | crates/world-core/src/world.rs:20893 `has_kind(unit, auras::AURA_MOD_ROOT)` + world.rs:54997 |
| 27 | `SPELL_AURA_MOD_SILENCE` | 50 / 36 | crates/world-core/src/world.rs:55815 `has_kind(unit, auras::AURA_MOD_SILENCE)` + cast_state.rs:610 |
| 28 | `SPELL_AURA_REFLECT_SPELLS` | 25 / 10 | crates/world-core/src/auras.rs:960 `k == AURA_REFLECT_SPELLS` in reflect_chance/reflect_aura_spell |
| 29 | `SPELL_AURA_MOD_STAT` | 765 / 275 | crates/world-core/src/world/aura_state.rs:167 `const MOD_STAT: u32 = 29` -> effective_stat (TOTAL_VALUE) |
| 30 | `SPELL_AURA_MOD_SKILL` | 279 / 76 | crates/world-core/src/world.rs:55129 `auras::AURA_MOD_SKILL \| auras::AURA_MOD_SKILL_TALENT` -> modify_skill_bonus |
| 31 | `SPELL_AURA_MOD_INCREASE_SPEED` | 127 / 79 | crates/world-core/src/world.rs:56602 `kind == auras::AURA_MOD_INCREASE_SPEED` in run_speed_rate |
| 32 | `SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED` | 121 / 111 | crates/world-core/src/world.rs:56605 `kind == auras::AURA_MOD_INCREASE_MOUNTED_SPEED` in run_speed_rate |
| 33 | `SPELL_AURA_MOD_DECREASE_SPEED` | 275 / 211 | crates/world-core/src/world.rs:56600 `kind == auras::AURA_MOD_DECREASE_SPEED` in run_speed_rate |
| 36 | `SPELL_AURA_MOD_SHAPESHIFT` | 37 / 25 | crates/world-core/src/world.rs:54961 `auras::AURA_MOD_SHAPESHIFT =>` -> handle_shapeshift |
| 39 | `SPELL_AURA_SCHOOL_IMMUNITY` | 86 / 49 | crates/world-core/src/world.rs:55192 `AURA_SCHOOL_IMMUNITY =>` + aura_state.rs:89 school_immune_mask |
| 42 | `SPELL_AURA_PROC_TRIGGER_SPELL` | 713 / 428 | crates/world-core/src/auras.rs:747 `kind == AURA_PROC_TRIGGER_SPELL` (proc_trigger_auras) + world.rs:36139 |
| 44 | `SPELL_AURA_TRACK_CREATURES` | 26 / 13 | crates/world-core/src/world.rs:55240 `AURA_TRACK_CREATURES => TRACK_CREATURES` field write |
| 45 | `SPELL_AURA_TRACK_RESOURCES` | 7 / 7 | crates/world-core/src/world.rs:55241 `AURA_TRACK_RESOURCES => TRACK_CREATURES + 1` |
| 49 | `SPELL_AURA_MOD_DODGE_PERCENT` | 50 / 32 | crates/world-core/src/world.rs:57972 `modifier_total(victim, 49, 0)` -> bonus_dodge |
| 52 | `SPELL_AURA_MOD_CRIT_PERCENT` | 138 / 74 | crates/world-core/src/world.rs:57606 `auras::AURA_MOD_CRIT_PERCENT` in crit_amount |
| 53 | `SPELL_AURA_PERIODIC_LEECH` | 38 / 36 | crates/world-core/src/world/aura_state.rs:877 `PERIODIC_LEECH` -> tick_periodic_leech |
| 54 | `SPELL_AURA_MOD_HIT_CHANCE` | 73 / 47 | crates/world-core/src/world/combat_math.rs:45 weapon-fit-filtered `SPELL_AURA_MOD_HIT_CHANCE` sum |
| 55 | `SPELL_AURA_MOD_SPELL_HIT_CHANCE` | 9 / 6 | crates/world-core/src/world.rs:28143 `const MOD_SPELL_HIT_CHANCE: u32 = 55` -> modifier_total |
| 56 | `SPELL_AURA_TRANSFORM` | 219 / 68 | crates/world-core/src/world.rs:55076 `auras::AURA_TRANSFORM =>` -> transform_unit/set_unit_display |
| 57 | `SPELL_AURA_MOD_SPELL_CRIT_CHANCE` | 22 / 8 | crates/world-core/src/world/aura_state.rs:223 `modifier_total(caster, auras::AURA_MOD_SPELL_CRIT_CHANCE, 0)` |
| 59 | `SPELL_AURA_MOD_DAMAGE_DONE_CREATURE` | 59 / 0 | crates/world-core/src/world.rs:58430 / :63011 `const MOD_DAMAGE_DONE_CREATURE: u32 = 59` |
| 61 | `SPELL_AURA_MOD_SCALE` | 111 / 61 | crates/world-core/src/world.rs:55114 `auras::AURA_MOD_SCALE =>` -> refresh_object_scale |
| 62 | `SPELL_AURA_PERIODIC_HEALTH_FUNNEL` | 2 / 1 | crates/world-core/src/world/aura_state.rs:878 `HEALTH_FUNNEL` -> tick_periodic_leech |
| 64 | `SPELL_AURA_PERIODIC_MANA_LEECH` | 26 / 22 | crates/world-core/src/world/aura_state.rs:876 `PERIODIC_MANA_LEECH` -> mana_leech_tick |
| 65 | `SPELL_AURA_MOD_CASTING_SPEED_NOT_STACK` | 50 / 32 | crates/world-core/src/world.rs:54867 `modifier_total(caster, MOD_CASTING_SPEED_NOT_STACK, 0)` |
| 66 | `SPELL_AURA_FEIGN_DEATH` | 6 / 1 | crates/world-core/src/world.rs:55122 `auras::AURA_FEIGN_DEATH => self.handle_feign_death(...)` |
| 67 | `SPELL_AURA_MOD_DISARM` | 22 / 12 | crates/world-core/src/world.rs:55128 `auras::AURA_MOD_DISARM => self.handle_disarm_side_effects(...)` |
| 69 | `SPELL_AURA_SCHOOL_ABSORB` | 125 / 80 | crates/world-core/src/auras.rs:815 `const SCHOOL_ABSORB: u32 = 69` in AuraBook::absorb |
| 71 | `SPELL_AURA_MOD_SPELL_CRIT_CHANCE_SCHOOL` | 34 / 11 | crates/world-core/src/world/aura_state.rs:226 `auras::AURA_MOD_SPELL_CRIT_CHANCE_SCHOOL` masked |
| 74 | `SPELL_AURA_REFLECT_SPELLS_SCHOOL` | 38 / 13 | crates/world-core/src/auras.rs:961 `k == AURA_REFLECT_SPELLS_SCHOOL && mask` in reflect_chance |
| 76 | `SPELL_AURA_FAR_SIGHT` | 3 / 2 | crates/world-core/src/world.rs:55195 `auras::AURA_FAR_SIGHT` -> set_view |
| 78 | `SPELL_AURA_MOUNTED` | 126 / 112 | crates/world-core/src/world.rs:54990 `auras::AURA_MOUNTED =>` mount display + refresh_run_speed |
| 79 | `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE` | 183 / 136 | crates/world-core/src/world/aura_state.rs:104 + world.rs:28435 `MOD_DAMAGE_PERCENT_DONE: u32 = 79` |
| 80 | `SPELL_AURA_MOD_PERCENT_STAT` | 18 / 1 | crates/world-core/src/world/aura_state.rs:168 `const MOD_PERCENT_STAT: u32 = 80` (BASE_PCT) |
| 81 | `SPELL_AURA_SPLIT_DAMAGE_PCT` | 6 / 2 | crates/world-core/src/world.rs:36707 `const SPLIT_DAMAGE_PCT: u32 = 81` |
| 84 | `SPELL_AURA_MOD_REGEN` | 55 / 41 | crates/world-core/src/world/aura_state.rs:874 `MOD_REGEN` periodic arm |
| 85 | `SPELL_AURA_MOD_POWER_REGEN` | 85 / 56 | crates/world-core/src/world.rs:20364 `const MOD_POWER_REGEN: u32 = 85` + aura_state.rs:875 tick |
| 86 | `SPELL_AURA_CHANNEL_DEATH_ITEM` | 14 / 13 | crates/world-core/src/world.rs:39199 `const AURA_CHANNEL_DEATH_ITEM: u32 = 86` -> mints the soul shard |
| 87 | `SPELL_AURA_MOD_DAMAGE_PERCENT_TAKEN` | 85 / 52 | crates/world-core/src/world/aura_state.rs:202 `const MOD_DAMAGE_PERCENT_TAKEN: u32 = 87` |
| 88 | `SPELL_AURA_MOD_HEALTH_REGEN_PERCENT` | 17 / 12 | crates/world-core/src/world.rs:20243 `const HEALTH_REGEN_PCT: u32 = 88` |
| 89 | `SPELL_AURA_PERIODIC_DAMAGE_PERCENT` | 6 / 3 | crates/world-core/src/world/aura_state.rs:881 `PERIODIC_DAMAGE_PERCENT` arm |
| 91 | `SPELL_AURA_MOD_DETECT_RANGE` | 6 / 6 | crates/world-core/src/world.rs:571 `modifier_total(creature, auras::AURA_MOD_DETECT_RANGE, 0)` |
| 92 | `SPELL_AURA_PREVENTS_FLEEING` | 7 / 6 | crates/world-core/src/world/aura_state.rs:66 `!has_kind(unit, auras::AURA_PREVENTS_FLEEING)` |
| 94 | `SPELL_AURA_INTERRUPT_REGEN` | 4 / 2 | crates/world-core/src/world.rs:20140 `const INTERRUPT_REGEN: u32 = 94` -> has_kind gate on rage decay |
| 98 | `SPELL_AURA_MOD_SKILL_TALENT` | 93 / 26 | crates/world-core/src/world.rs:55129 `auras::AURA_MOD_SKILL_TALENT` (permanent half) |
| 99 | `SPELL_AURA_MOD_ATTACK_POWER` | 195 / 136 | crates/world-core/src/world.rs:58323 `const MOD_ATTACK_POWER: u32 = 99` in total_melee_attack_power |
| 101 | `SPELL_AURA_MOD_RESISTANCE_PCT` | 42 / 25 | crates/world-core/src/world/aura_state.rs:718 `const MOD_RESISTANCE_PCT: u32 = 101` -> total_pct_product |
| 102 | `SPELL_AURA_MOD_MELEE_ATTACK_POWER_VERSUS` | 52 / 30 | crates/world-core/src/world.rs:58811 `const MOD_MELEE_ATTACK_POWER_VERSUS: u32 = 102` |
| 103 | `SPELL_AURA_MOD_TOTAL_THREAT` | 10 / 7 | crates/world-core/src/world.rs:55145 + threat_state.rs:137 `AURA_MOD_TOTAL_THREAT` -> threat_temporary_fade |
| 105 | `SPELL_AURA_FEATHER_FALL` | 14 / 7 | crates/world-core/src/world.rs:59053 `const AURA_FEATHER_FALL: u32 = 105` -> handle_fall exemption |
| 106 | `SPELL_AURA_HOVER` | 4 / 1 | crates/world-core/src/world.rs:59054 `const AURA_HOVER: u32 = 106` -> handle_fall exemption |
| 107 | `SPELL_AURA_ADD_FLAT_MODIFIER` | 634 / 447 | crates/world-core/src/world.rs:28385 `kind == auras::AURA_ADD_FLAT_MODIFIER` -> modded_value |
| 108 | `SPELL_AURA_ADD_PCT_MODIFIER` | 675 / 514 | crates/world-core/src/world.rs:28369 `auras::AURA_ADD_PCT_MODIFIER` -> modded_value |
| 109 | `SPELL_AURA_ADD_TARGET_TRIGGER` | 51 / 26 | crates/world-core/src/world.rs:25186 `kind == auras::AURA_ADD_TARGET_TRIGGER` |
| 110 | `SPELL_AURA_MOD_POWER_REGEN_PERCENT` | 12 / 5 | crates/world-core/src/world.rs:20135 / :20366 `const MOD_POWER_REGEN_PERCENT: u32 = 110` |
| 112 | `SPELL_AURA_OVERRIDE_CLASS_SCRIPTS` | 66 / 40 | crates/world-core/src/world.rs:5135 `const AURA_OVERRIDE_CLASS_SCRIPTS: u32 = 112` -> misc-id lookup |
| 116 | `SPELL_AURA_MOD_REGEN_DURING_COMBAT` | 5 / 1 | crates/world-core/src/world.rs:20245 `const REGEN_DURING_COMBAT: u32 = 116` |
| 117 | `SPELL_AURA_MOD_MECHANIC_RESISTANCE` | 63 / 46 | crates/world-core/src/world.rs:28084 `const MOD_MECHANIC_RESISTANCE: u32 = 117` -> magic hit result |
| 118 | `SPELL_AURA_MOD_HEALING_PCT` | 35 / 28 | crates/world-core/src/world/aura_state.rs:192 `const MOD_HEALING_PCT: u32 = 118` -> healing_taken_mult |
| 121 | `SPELL_AURA_EMPATHY` | 1 / 1 | crates/world-core/src/world.rs:55127 `auras::AURA_EMPATHY => self.handle_empathy(...)` |
| 123 | `SPELL_AURA_MOD_TARGET_RESISTANCE` | 22 / 17 | crates/world-core/src/world.rs:27943 `const MOD_TARGET_RESISTANCE: u32 = 123` |
| 124 | `SPELL_AURA_MOD_RANGED_ATTACK_POWER` | 119 / 65 | crates/world-core/src/world.rs:58362 `const MOD_RANGED_ATTACK_POWER: u32 = 124` |
| 125 | `SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN` | 6 / 6 | crates/world-core/src/world.rs:58436 `const MOD_MELEE_DAMAGE_TAKEN: u32 = 125` |
| 126 | `SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN_PCT` | 3 / 2 | crates/world-core/src/world.rs:58440 `const MOD_MELEE_DAMAGE_TAKEN_PCT: u32 = 126` |
| 128 | `SPELL_AURA_MOD_POSSESS_PET` | 1 / 1 | crates/world-core/src/world.rs:55156 `auras::AURA_MOD_POSSESS_PET` -> handle_charm(possess=true) |
| 133 | `SPELL_AURA_MOD_INCREASE_HEALTH_PERCENT` | 47 / 35 | crates/world-core/src/world.rs:25511 `const MOD_INCREASE_HEALTH_PCT: u32 = 133` -> recompute_max_vitals |
| 134 | `SPELL_AURA_MOD_MANA_REGEN_INTERRUPT` | 29 / 17 | crates/world-core/src/world.rs:20143 `const MOD_MANA_REGEN_INTERRUPT: u32 = 134` -> FSR keep-% |
| 135 | `SPELL_AURA_MOD_HEALING_DONE` | 156 / 111 | crates/world-core/src/world.rs:24457 + aura_state.rs:376 `const MOD_HEALING_DONE: u32 = 135` |
| 136 | `SPELL_AURA_MOD_HEALING_DONE_PERCENT` | 4 / 2 | crates/world-core/src/world/aura_state.rs:183 `const MOD_HEALING_DONE_PERCENT: u32 = 136` |
| 137 | `SPELL_AURA_MOD_TOTAL_STAT_PERCENTAGE` | 69 / 54 | crates/world-core/src/world/aura_state.rs:169 `const MOD_TOTAL_PCT_STAT: u32 = 137` (TOTAL_PCT) |
| 138 | `SPELL_AURA_MOD_MELEE_HASTE` | 254 / 183 | crates/world-core/src/world.rs:59253 `const MOD_MELEE_HASTE: u32 = 138` -> swing_interval |
| 139 | `SPELL_AURA_FORCE_REACTION` | 16 / 6 | crates/world-core/src/world.rs:54986 `auras::AURA_FORCE_REACTION =>` -> apply_force_reaction |
| 140 | `SPELL_AURA_MOD_RANGED_HASTE` | 13 / 7 | crates/world-core/src/world.rs:59293 `const MOD_RANGED_HASTE: u32 = 140` -> ranged_swing_interval |
| 143 | `SPELL_AURA_MOD_RESISTANCE_EXCLUSIVE` | 40 / 33 | crates/world-core/src/auras.rs:933 `const MOD_RESISTANCE_EXCLUSIVE: u32 = 143` -> resistance_exclusive_masked |
| 148 | `SPELL_AURA_RETAIN_COMBO_POINTS` | 1 / 1 | crates/world-core/src/world/aura_state.rs:850 `kind == auras::AURA_RETAIN_COMBO_POINTS` -> repay on expiry |
| 149 | `SPELL_AURA_RESIST_PUSHBACK` | 2 / 2 | crates/world-core/src/world.rs:28325 `auras::AURA_RESIST_PUSHBACK` -> pushback resist |
| 153 | `SPELL_AURA_SPLIT_DAMAGE_FLAT` | 2 / 2 | crates/world-core/src/world.rs:36706 `const SPLIT_DAMAGE_FLAT: u32 = 153` |
| 154 | `SPELL_AURA_MOD_STEALTH_LEVEL` | 16 / 13 | crates/world-core/src/world/spell_math.rs:466 `AURA_MOD_STEALTH_LEVEL: u32 = 154` -> stealth strength |
| 156 | `SPELL_AURA_MOD_REPUTATION_GAIN` | 1 / 1 | crates/world-core/src/world/aura_state.rs:247 `modifier_total(player, auras::AURA_MOD_REPUTATION_GAIN, 0)` |
| 159 | `SPELL_AURA_NO_PVP_CREDIT` | 1 / 1 | crates/world-core/src/world.rs:49611 `has_kind(victim, auras::AURA_NO_PVP_CREDIT)` -> no honor |
| 160 | `SPELL_AURA_MOD_AOE_AVOIDANCE` | 1 / 0 | crates/world-core/src/world.rs:28118 `modifier_total(target, auras::AURA_MOD_AOE_AVOIDANCE, 0)` |
| 161 | `SPELL_AURA_MOD_HEALTH_REGEN_IN_COMBAT` | 54 / 25 | crates/world-core/src/world.rs:20244 `const HEALTH_REGEN_IN_COMBAT: u32 = 161` |
| 162 | `SPELL_AURA_POWER_BURN_MANA` | 3 / 2 | crates/world-core/src/world.rs:25753 `const POWER_BURN_MANA: u32 = 162` -> tick_power_burn |
| 165 | `SPELL_AURA_MELEE_ATTACK_POWER_ATTACKER_BONUS` | 0 / 0 | crates/world-core/src/world.rs:58809 `const MELEE_ATTACK_POWER_ATTACKER_BONUS: u32 = 165` |
| 166 | `SPELL_AURA_MOD_ATTACK_POWER_PCT` | 11 / 5 | crates/world-core/src/world.rs:58325 `const MOD_ATTACK_POWER_PCT: u32 = 166` |
| 168 | `SPELL_AURA_MOD_DAMAGE_DONE_VERSUS` | 19 / 9 | crates/world-core/src/world.rs:58432 `const MOD_DAMAGE_DONE_VERSUS: u32 = 168` |
| 170 | `SPELL_AURA_DETECT_AMORE` | 1 / 0 | crates/world-core/src/world.rs:55186 `auras::AURA_DETECT_AMORE =>` -> refresh_player_bytes2 |
| 174 | `SPELL_AURA_MOD_SPELL_DAMAGE_OF_STAT_PERCENT` | 5 / 5 | crates/world-core/src/world.rs:28477 `const MOD_SPELL_DAMAGE_OF_STAT_PERCENT: u32 = 174` |
| 175 | `SPELL_AURA_MOD_SPELL_HEALING_OF_STAT_PERCENT` | 5 / 5 | crates/world-core/src/world.rs:28488 `const MOD_SPELL_HEALING_OF_STAT_PERCENT: u32 = 175` |
| 176 | `SPELL_AURA_SPIRIT_OF_REDEMPTION` | 1 / 0 | crates/world-core/src/world.rs:55165 `auras::AURA_SPIRIT_OF_REDEMPTION => handle_spirit_of_redemption` |
| 177 | `SPELL_AURA_AOE_CHARM` | 3 / 0 | crates/world-core/src/world.rs:55154 `auras::AURA_AOE_CHARM` -> handle_charm |
| 178 | `SPELL_AURA_MOD_DEBUFF_RESISTANCE` | 0 / 0 | crates/world-core/src/world.rs:28085 `const MOD_DEBUFF_RESISTANCE: u32 = 178` |
| 179 | `SPELL_AURA_MOD_ATTACKER_SPELL_CRIT_CHANCE` | 4 / 1 | crates/world-core/src/world.rs:57581 `auras::AURA_MOD_ATTACKER_SPELL_CRIT_CHANCE` |
| 186 | `SPELL_AURA_MOD_ATTACKER_SPELL_HIT_CHANCE` | 3 / 2 | crates/world-core/src/world.rs:28144 `const MOD_ATTACKER_SPELL_HIT_CHANCE: u32 = 186` |
| 190 | `SPELL_AURA_MOD_FACTION_REPUTATION_GAIN` | 1 / 0 | crates/world-core/src/world/aura_state.rs:251 `auras::AURA_MOD_FACTION_REPUTATION_GAIN` |
## How I verified

**The C++ side.** `sed`-extracted all 192 rows of `pAuraHandler AuraHandler[TOTAL_AURAS]`
(`classic/src/game/Spells/SpellAuras.cpp:59-253`) into `id / handler / trailing-comment`, joined
against the `SPELL_AURA_*` names in `SpellAuraDefines.h`. `HandleNULL` (1 row) and `HandleUnused`
(16 rows) were excluded; `HandleNoImmediateEffect` (47 rows) was **not** — those are implemented
elsewhere upstream and the trailing comment names the site, which I then hunted for in the port.

**The Rust side.** This port dispatches almost nothing on aura type at apply time. The only
apply-time `match` is `MapState::aura_side_effects` (`crates/world-core/src/world.rs:54940-55270`,
~20 arms) plus `refresh_aura_modifiers` (`aura_state.rs:716`) and the periodic-tick dispatch in
`process_auras` (`aura_state.rs:835-1050`). Everything else is read at the consumption site through
`AuraBook::{modifier_total, modifier_total_masked, has_kind, aura_modifier_amount,
spell_damage_benefit_masked, resistance_exclusive_masked, reflect_chance}` and the free helpers
`masked_amounts` / `all_amounts` / `stat_amounts`. So for each id I searched three ways and recorded
which one hit:

1. the `SPELL_AURA_*` symbol name in comments and doc-comments (the port tags provenance well);
2. the numeric id in a `const NAME: u32 = <id>;` declaration, then that name's use sites;
3. the raw number as a literal argument at a lookup call site. A regex over every
   `modifier_total\|has_kind\|all_amounts\|masked_amounts\|stat_amounts` call showed that only **four**
   sites pass a magic number rather than a named constant (13, 14, 29 and 49), so enumerating the
   constants is close to exhaustive.

Match-arm counting alone is wrong in both directions here, which is why a fourth pass was needed:
for every candidate gap I read the behaviour the handler is supposed to produce and checked the
function that would produce it (`run_speed_rate`, `block_value`, `block_chance`, `power_cost`,
`recompute_max_vitals`, `handle_fall`, `AuraBook::absorb`, `creature_immune_to_spell`,
`total_ranged_attack_power`, the melee/spell damage taken chains, …). That pass is what caught the
three mis-numbered constants, which every name-based search reports as *handled*.

**Reachability.** Measured, not estimated. `psql -X postgres://mangos:mangos@127.0.0.1:5432/mangos`,
schema `vanilla`. `n` counts spells with the id in any of `effectapplyauraname1/2/3` over
`vanilla.spell_template` (22,374 rows — a superset of `data/dbc/Spell.dbc`'s 22,357, so the counts
are complete). `reach` is the subset reachable from a seed set unioned over `npc_trainer`,
`npc_trainer_template`, `playercreateinfo_spell`, `petcreateinfo_spell`, `spell_learn_spell`,
`item_template.spellid_1..5`, `creature_template_spells.spell1..10`, `creature_spell_list`,
`npc_spellclick_spells`, `creature_ai_scripts` action type 11, `dbscripts_on_spell` command 15, plus
`SkillLineAbility.dbc` and `Talent.dbc` (read directly — class/profession spell lists and talent
ranks are not in the world DB), then closed transitively over `effecttriggerspell1..3` (4 hops).

That model was calibrated against the two known-bad estimates in the brief: it reports aura 101 at
42 spells / 25 reachable (Resurrection Sickness included) and aura 103 at 10 spells / **7**
reachable — exactly the 7 player ranks of Fade. The naive trainer-table-only model reported aura 103
as 1, which is how the "reachability: low, n=1" mistake happened.

**Reachable is a floor, not a ceiling.** Auras carried only by area-aura effects, by spells cast
from C++/Rust script code, or by enchantments (`SpellItemEnchantment.dbc`) can show `reach = 0` and
still fire in play. `reach = 0` therefore sets priority; it never means "does not exist".

## What I could not determine

- **Aura 43 (`PROC_TRIGGER_DAMAGE`)** — classified absent because no proc arm reads aura 43, but the
  spells that carry it (Lightning Shield 8788 and friends) mostly also carry aura 15
  (`DAMAGE_SHIELD`), which *is* implemented. Whether any 43-only carrier is live in practice would
  need a per-spell diff of the two effect sets; I did not do that.
- **Aura 95 (`GHOST`)** — the visible ghost behaviour exists but is driven by the repop/resurrect
  code paths writing `PLAYER_FLAGS_GHOST` directly, not by the aura. I marked it partial. Whether
  any content path relies on aura 95 alone (a script applying 8326 outside the death flow) I did not
  trace.
- **Auras 38 / 41 / 77** are marked partial on the strength of `SpellCancelsAuraEffect` being ported
  while the `m_spellImmune[]` registration is not. I did not exhaustively confirm that *no* other
  path grants an aura-driven immunity; the creature-side `creature_immunities` DB table is a
  separate, working mechanism that covers many of the same cases for NPCs, so the practical gap is
  player-held immunity auras (Divine Shield's mechanic clause, Blessing of Freedom, Cat Form).
- **Aura 183 (`MOD_CRITICAL_THREAT`)** carries a written argument in the port
  (`crates/world-core/src/auras.rs:67-82`) that it is deliberately inert because both 1.12 carriers
  are unreachable. I verified the claim (2 spells, 0 reachable — `zzOLDArcane Subtlety` 12593 and the
  TBC set bonus `Plagueheart` 28746) and agree with it, but it is **not** recorded in
  `docs/porting/M4I_AUDIT.md` or as an `UPSTREAM_SYNC.md` "Missing — owners" row, so per the audit
  rule it is listed as `absent` rather than `not-applicable`.
- **No `not-applicable` verdicts were issued.** Neither `docs/porting/M4I_AUDIT.md` (a level-≤12
  ability coverage table, not a divergence ledger) nor the `Spells / auras` row of
  `docs/porting/UPSTREAM_SYNC.md` (which reads, in full: `| Spells / auras |
  crates/world-core::{spells,auras} | game/Spells/* | 2137d99 | partial |`) records a divergence for
  any aura id. There is therefore no porting-doc line to quote for any row.

# Findings

## F1: aura 77 `SPELL_AURA_MECHANIC_IMMUNITY` only partially implemented [severity: major]
- C++: src/game/Spells/SpellAuras.cpp (`HandleModMechanicImmunity`).
- Rust: **partial** — ported: crates/world-core/src/world/spell_math.rs:338/368 `MECHANIC_IMMUNITY => misc == cc.mechanic \|\|misc == cc_effect_mechanic`. Missing: same: caster-side purge only. Blessing of Freedom / Cat Form's snare immunity does not stop an incoming root/snare from landing
- Difference: the aura applies but its effect is incomplete; example spell 768 Cat Form.
- Reachability: 82 reachable of 119 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleModMechanicImmunity`'s holder-side behaviour.
- **Resolution: FIXED (the immunity half).** The `m_spellImmune[IMMUNITY_MECHANIC]` registry is
  derived from the holder's own aura-77 modifiers rather than cached:
  `aura_mechanic_immune` / `spell_mechanic_immune` / `effect_mechanic_immune_mask` in
  `crates/world-core/src/world/spell_math.rs:378-441`. Consulted at the two upstream sites:
  the spell-wide `Mechanic` arm in `MapState::spell_hit_result`
  (`crates/world-core/src/world.rs:28470-28490`, returning an IMMUNE miss, which is where
  `Unit::SpellHitResult` checks it) and the per-effect `EffectMechanic` arm in
  `MapState::spell_effect_immunity_mask` (`crates/world-core/src/world.rs:58449-58470`).
  The spell-wide check is deliberately **not** in `land_spell`: the port applies the
  `AddPrecastSpell` debuffs from `SpellScript::on_cast`, which runs *before* the landings, so a
  check there would let Weakened Soul immune its own Power Word: Shield and Forbearance its own
  Divine Shield. Upstream avoids that by ordering (`CastPreCastSpells` sits inside
  `DoSpellHitOnUnit`, after `SpellHitResult`); putting the gate on the hit result restores the same
  ordering. The per-effect arm is left in `land_spell` — no 1.12 spell carries `EffectMechanic`
  16/19/25, so no script-applied precast can collide there.
  Aura-granted immunity binds on a player target and on a self-cast, unlike the creature template's
  static mask: upstream's `!castOnSelf` guard is in `Creature::IsImmuneToSpellEffect` only.
  Tests: `spell_math.rs` `an_aura_granted_mechanic_immunity_rejects_the_whole_spell`,
  `per_effect_mechanic_immunity_strips_only_the_immune_slot`.
- **Still missing (not attempted, needs a file outside this dispatch):**
  `HandleModMechanicImmunity`'s purge half — `RemoveAurasAtMechanicImmunity(1 << (misc - 1), GetId())`
  on apply when the spell carries `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT`, i.e. Blessing of Freedom
  *stripping* a root already on the target rather than only blocking the next one. The port's
  `spell_cancels_aura_effect` is the caster-side `CheckSpellCancelsAuraEffect` gate, a different
  role. ~~Also unported: `SPELL_AURA_MECHANIC_IMMUNITY_MASK` (147), the mask sibling
  `Unit::IsImmuneToSpell` reads two lines below (0 reachable carriers in 1.12).~~ — aura 147 is
  now folded into `aura_mechanic_immune`, see **F52** below.
- **Correction to this finding's text:** Cat Form's aura 77 misc value is `17`
  (`MECHANIC_POLYMORPH`), not a snare — the forms grant polymorph immunity, and their snare *removal*
  is the shapeshift purge, which the port already does. The reachable player-visible cases are
  Blessing of Freedom (1044, mechanics 7 root + 11 snare), Will of the Forsaken (7744: charm/fear/
  sleep), Berserker Rage (18499: fear/knockout), Stoneform (20612: bleed), Bestial Wrath (19574:
  stun) and the re-cast blockers Weakened Soul (6788, mechanic 19 — Power Word: Shield could be
  spammed before this), Forbearance (25771, mechanic 25 — Divine Shield/Protection/Blessing of
  Protection could be chained) and Recently Bandaged (11196, mechanic 16).

## F2: aura 142 `SPELL_AURA_MOD_BASE_RESISTANCE_PCT` is not implemented [severity: major]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModBaseResistancePercent`).
- Rust: BASE_PCT resistance (bear/dire-bear form armor); the resistance chain folds no BASE_PCT term
- Difference: the aura applies but its effect never happens; example spell 1178 Bear Form (Passive).
- Reachability: 43 reachable of 48 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModBaseResistancePercent`'s holder-side behaviour.
- Resolution: the resistance chain had no BASE_PCT slot at all, so Bear Form's armor multiplier did nothing. Aura 142 is now folded by `base_resistance_pct` (`const MOD_BASE_RESISTANCE_PCT: u32 = 142`, matching `AuraHandler[142] = &Aura::HandleAuraModBaseResistancePercent`) in `crates/world-core/src/world/spell_math.rs`, consumed by `resistance_chain` (`((base x base_pct) + total_value) x total_pct`, upstream `Unit::GetTotalResistanceValue`) at all three live sites: `MapState::victim_resistance` (`crates/world-core/src/world.rs:31741`), `MapState::victim_armor` (`world.rs:66278`) and `AuraState::refresh_aura_modifiers` (`crates/world-core/src/world/aura_state.rs:1217`). Only the BASE_VALUE slot scales, so the form multiplies item armor and leaves the agility-derived and flat contributions alone. Pinned by `base_resistance_percent_scales_only_the_base_slot` and `creature_armor_folds_the_flat_resistance_pool_like_a_player` (`cargo nextest run -p world-core` green 2026-08-03). Re-measured 2026-08-03: 48 carriers of aura 142 in `vanilla.spell_template`, matching the finding's `n`.

## F3: aura 41 `SPELL_AURA_DISPEL_IMMUNITY` only partially implemented [severity: major]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModDispelImmunity`).
- Rust: **partial** — ported: crates/world-core/src/world/spell_math.rs:367 `DISPEL_IMMUNITY => misc == cc.dispel`. Missing: same: caster-side purge only; the holder gains no dispel-type immunity against incoming spells or against Dispel Magic
- Difference: the aura applies but its effect is incomplete; example spell 550 Nullify Poison.
- Reachability: 36 reachable of 48 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModDispelImmunity`'s holder-side behaviour.
- Resolution: only the caster-side purge arm existed; the holder gained no dispel-type immunity against incoming spells. `spell_dispel_immune` (`const DISPEL_IMMUNITY: u32 = 41`, matching `AuraHandler[41] = &Aura::HandleAuraModDispelImmunity`) in `crates/world-core/src/world/spell_math.rs:963` now compares the holder's aura-41 misc values against the incoming `spell.dispel`, and is consulted from `spell_immunity_verdict` (`spell_math.rs:1370`), which `MapState::spell_hit_result` calls at `crates/world-core/src/world.rs:31892` -- upstream's `Unit::IsImmuneToSpell` first arm (`m_spellImmune[IMMUNITY_DISPEL]`, `itr.type == spellInfo->Dispel`, Unit.cpp:7620-7625) as reached from `Unit::SpellHitResult`. `SPELL_ATTR_NO_IMMUNITIES` exempts only the offensive branch, as upstream. Pinned by `an_aura_granted_dispel_immunity_refuses_every_spell_of_that_dispel_type` and `dispel_and_mechanic_immunity_reject_before_any_roll` (green 2026-08-03). Re-measured 2026-08-03: 48 carriers in `vanilla.spell_template`, matching the finding's `n`.

## F4: aura 51 `SPELL_AURA_MOD_BLOCK_PERCENT` is not implemented [severity: major]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModBlockPercent`).
- Rust: +block% never reaches the melee roll; block_chance (world.rs:58210) is a flat 5% from shield+passive
- Difference: the aura applies but its effect never happens; example spell 2565 Shield Block.
- Reachability: 34 reachable of 77 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModBlockPercent`'s holder-side behaviour.
- Resolution: block chance was a flat 5% from shield plus passive and no aura reached the melee roll. `block_chance_of` (`const MOD_BLOCK_PERCENT: u32 = 51`, matching `AuraHandler[51] = &Aura::HandleAuraModBlockPercent`) in `crates/world-core/src/world/spell_math.rs:936` adds every aura-51 amount to the base, wired live at `MapState::block_chance` (`crates/world-core/src/world.rs:65976`) -- upstream `Unit::GetBlockChance` plus `Player::UpdateBlockPercentage` (`5 + GetTotalAuraModifier(SPELL_AURA_MOD_BLOCK_PERCENT)`), both leaving the skill term and the clamp to `CalculateEffectiveBlockChance`. Shield Block 2565 is `+75`, Decimate 13459 the one negative at `-70`. Pinned by `block_percent_auras_add_to_the_base_block_chance` (green 2026-08-03). Re-measured 2026-08-03: 77 carriers in `vanilla.spell_template`, matching the finding's `n`.

## F5: aura 47 `SPELL_AURA_MOD_PARRY_PERCENT` is not implemented [severity: major]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModParryPercent`).
- Rust: +parry% never reaches the melee roll; MeleeSides has no parry-aura field (crates/world-core/src/combat.rs:60-100)
- Difference: the aura applies but its effect never happens; example spell 3238 Nimble Reflexes.
- Reachability: 27 reachable of 67 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModParryPercent`'s holder-side behaviour.
- Resolution: `MeleeSide` had no parry-aura field, so +parry% never reached the roll -- the `c368f5d1` batch recorded this finding as BLOCKED for exactly that reason and it landed afterwards. `pub bonus_parry: f32` on `MeleeSide` (`crates/world-core/src/combat.rs:107`) is consumed in `avoidance` at `combat.rs:480`/`:483` (`(5.0 + side.bonus_parry + diff * parry_factor).max(0.0)`, with the `5.0 + bonus_parry < CHANCE_EPSILON` bail above it) and filled live in `MapState::melee_side` at `crates/world-core/src/world.rs:65613` (`bonus_parry: to_f32_mod(self.sim.aura.book.modifier_total(victim, 47, 0))` -- 47 is `AuraHandler[47] = &Aura::HandleAuraModParryPercent`). Upstream: `Unit::GetParryChance` / `Unit::CalculateEffectiveParryChance` plus `Player::UpdateParryPercentage` (`5 + GetTotalAuraModifier(47)`). Pinned by `parry_auras_raise_the_parry_band` (green 2026-08-03). Re-measured 2026-08-03: 67 carriers in `vanilla.spell_template`, matching the finding's `n`.

## F6: aura 131 `SPELL_AURA_MOD_RANGED_ATTACK_POWER_VERSUS` is not implemented [severity: major]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::MeleeDamageBonusDone)`).
- Rust: ranged AP vs a creature type; only named in a doc comment (world.rs:59292) disambiguating aura 140
- Difference: the aura applies but its effect never happens; example spell 14097 Demon Slaying 45.
- Reachability: 23 reachable of 42 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::MeleeDamageBonusDone)`'s holder-side behaviour.
- Resolution: aura 131 was named only in a doc comment disambiguating aura 140. `ranged_ap_versus` (`const MOD_RANGED_ATTACK_POWER_VERSUS: u32 = 131`, matching `AuraHandler[131]`'s `HandleNoImmediateEffect ... implemented in Unit::MeleeDamageBonusDone`) in `crates/world-core/src/world/spell_math.rs:911` sums the attacker's aura-131 amounts by the victim's creature-type mask, wired live in `MapState::roll_ranged_hand` (`crates/world-core/src/world.rs:66802`) into the ranged attack-power total, so it rides the usual `AP/14 x weapon speed` conversion -- upstream's `attType == RANGED_ATTACK` arm (`APbonus += GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_RANGED_ATTACK_POWER_VERSUS, creatureTypeMask)`). Pinned by `ranged_attack_power_versus_only_counts_the_matching_creature_type` (green 2026-08-03).

## F7: aura 43 `SPELL_AURA_PROC_TRIGGER_DAMAGE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::ProcDamageAndSpellFor)`).
- Rust: a proc that deals flat damage back on a combat event; no proc arm reads aura 43 (Lightning Shield's damage is only its 15 shield sibling where present)
- Difference: the aura applies but its effect never happens; example spell 8788 Lightning Shield.
- Reachability: 19 reachable of 47 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::ProcDamageAndSpellFor)`'s holder-side behaviour.

Verdict (W6, 2026-08-02): premise CONFIRMED, **LANDED.** The handler is
`Unit::HandleProcTriggerDamageAuraProc` (UnitAuraProcHandler.cpp:1560-1587), row 43 of the SAME
`AuraProcHandler` table as `HandleProcTriggerSpellAuraProc` (42) — so it rides the identical gate
(`procflags` / `spell_proc_event` override / school+family mask / proc-ex / chance / cooldown /
procs-from-procs / charge drop) and only the ACTION differs: no trigger spell is cast, the aura's own
`m_amount` is dealt as flat damage of the aura spell's school.

Implemented by teaching `AuraBook::proc_trigger_auras` to return a `ProcAction`
(`Cast(u32)` / `Damage(i32)`) instead of a bare trigger id, so both rows walk the one gate in
`MapState::trigger_procs` rather than the gate being duplicated. The damage branch sits AFTER the
native `OnCheckProc` veto, where upstream's dispatch does, and spends a charge exactly like the cast
branch (the `DropAuraCharge` lives in the generic walk, not in either handler).
`MapState::proc_trigger_damage` runs `SpellHitResult` first and a resist swallows the whole proc,
reported as `SMSG_PROCRESIST` (`0x0260`, Opcodes.h:646) — hand-assembled, since the typed model
carries no such message.

Data checked by number: Blessing of Sanctuary 20911-20914 / 25899 carry aura 14 in effect 1 and aura
43 in effect 2 (`effectbasepoints2` 13/20/27/34 + dice 1); Holy Shield 20925/20927/20928 carry aura
51 + aura 43 with `proccharges 4`; Lightning Shield 8788 and the shield-spike / Flameblade lines are
the other player carriers.

RED before the change: both `world::tests::blessing_of_sanctuary_hits_back_without_casting_anything`
and `world::tests::a_charged_damage_proc_aura_burns_a_charge_per_hit` failed (`left: 1000` — the
attacker took nothing), and the same red was reproduced afterwards by deleting the `ProcAction::Damage`
arm.
- Resolution: FIXED. Aura rows 42 and 43 share ONE `AuraProcHandler` gate upstream, so
  `proc_trigger_auras` now returns a `ProcAction` enum rather than duplicating ~100 lines of gating.
  The resist path emits a hand-assembled `SMSG_PROCRESIST` (0x0260).
  Measured 58 direct carriers plus 48 via trigger, and a real NPC side — 14 creature templates, 12
  `creature_template_addon` aura rows, 7 spell-list rows; Blessing of Sanctuary (56), Holy Shield (42),
  Greater BoS (27), plus Zealot Lor'Khan, Smolderthorn Seer and the AV Battleguards.
  RED: `left: 1000, right: 870`, reproduced by deleting the `ProcAction::Damage` arm.

## F8: aura 132 `SPELL_AURA_MOD_INCREASE_ENERGY_PERCENT` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModIncreaseEnergyPercent`).
- Rust: percent +max-power (Arcane Mind); unreferenced
- Difference: the aura applies but its effect never happens; example spell 11232 Arcane Mind.
- Reachability: 19 reachable of 19 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModIncreaseEnergyPercent`'s holder-side behaviour.
- Resolution: nothing in the port read aura 132. `max_power_pct` (`const MOD_INCREASE_ENERGY_PERCENT: u32 = 132`, matching `AuraHandler[132] = &Aura::HandleAuraModIncreaseEnergyPercent`) in `crates/world-core/src/world/spell_math.rs:875` returns the `TOTAL_PCT` product over the amounts keyed to a `Powers` index, wired live in `MapState::recompute_max_vitals` (`crates/world-core/src/world.rs:28649`, `POWER_MANA`) -- upstream `Aura::HandleAuraModIncreaseEnergyPercent` (`UNIT_MOD_POWER_START + powerType`, `TOTAL_PCT`) as read by `Unit::UpdateMaxPower`. The mana-only wiring is complete for this dataset: measured 2026-08-03, all 19 aura-132 carriers in `vanilla.spell_template` carry `effectmiscvalue1 = 0` (Arcane Mind, Ancestral Knowledge, Mental Strength, the tamed-pet passives), matching the finding's `n = 19`. Pinned by `max_health_and_power_auras_fill_their_stat_slots` (green 2026-08-03).

## F9: aura 34 `SPELL_AURA_MOD_INCREASE_HEALTH` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModIncreaseHealth`).
- Rust: flat +max-health aura; recompute_max_vitals (world.rs:25509) folds only stamina, gear and aura 133
- Difference: the aura applies but its effect never happens; example spell 1178 Bear Form (Passive).
- Reachability: 16 reachable of 46 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModIncreaseHealth`'s holder-side behaviour.
- Resolution: `recompute_max_vitals` folded only stamina, gear and aura 133. `max_health_flat` (`const MOD_INCREASE_HEALTH: u32 = 34`, matching `AuraHandler[34] = &Aura::HandleAuraModIncreaseHealth`) in `crates/world-core/src/world/spell_math.rs:842` sums the holder's aura-34 amounts into the `UNIT_MOD_HEALTH` `TOTAL_VALUE` slot, wired at `MapState::recompute_max_vitals` (`crates/world-core/src/world.rs:28647`) inside the `add_mod(...)` that the aura-133 percent then scales -- upstream `Aura::HandleAuraModIncreaseHealth` as read by `Unit::UpdateMaxHealth`. Dire Bear Form 9635's `+600` and Bear Form 1178's `+20` now land. Pinned by `max_health_and_power_auras_fill_their_stat_slots` (green 2026-08-03).

## F10: aura 158 `SPELL_AURA_MOD_SHIELD_BLOCKVALUE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleShieldBlockValue`).
- Rust: flat +shield block value (block-value enchants/trinkets); block_value reads no aura
- Difference: the aura applies but its effect never happens; example spell 22852 Block Value 23.
- Reachability: 13 reachable of 17 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleShieldBlockValue`'s holder-side behaviour.
- Resolution: `block_value` read no aura. `shield_block_value` (`const MOD_SHIELD_BLOCKVALUE: u32 = 158`, matching `AuraHandler[158] = &Aura::HandleShieldBlockValue`) in `crates/world-core/src/world/spell_math.rs:810` adds every aura-158 amount to the caller's shield-plus-strength flat term before the percent slot, wired live at `MapState::block_value` (`crates/world-core/src/world.rs:66488`) -- upstream `Player::GetShieldBlockValue`'s `m_auraBaseMod[SHIELD_BLOCK_VALUE][FLAT_MOD]`, fed by `Aura::HandleShieldBlockValue`. The ~21 "Block Value N" shield equip spells and Presence of Might are the carriers. Pinned by `shield_block_value_folds_the_flat_and_percent_slots` (green 2026-08-03).

## F11: aura 11 `SPELL_AURA_MOD_TAUNT` only partially implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleModTaunt`).
- Rust: **partial** — ported: crates/world-core/src/world.rs:24879 `apply_taunt` is reached only from `SPELL_EFFECT_ATTACK_ME` (114); crates/world-core/src/spells.rs:2407 uses aura 11 only to classify threat rows. Missing: aura 11 alone never taunts: 16 of the 20 aura-11 spells carry no ATTACK_ME effect (Challenging Shout 1161, Mocking Blow 694, Growl ranks)
- Difference: the aura applies but its effect is incomplete; example spell 355 Taunt.
- Reachability: 12 reachable of 20 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleModTaunt`'s holder-side behaviour.
- **Resolution: FIXED.** Taunt state is now derived from the holder's aura-11 auras and consulted
  by victim selection: `taunt_states` + `ThreatCandidate.taunt` + the taunt arm of `select_victim`
  in `crates/world-core/src/world/threat_state.rs:307-420`, wired at
  `threat_state.rs:441-500` (`select_threat_targets`). Casters are numbered `STATE_TAUNTED + n` in
  aura order so the latest taunt wins, a taunted reference outranks the player-priority and
  110%/130% branches outright, and an untaunted candidate can never displace a taunted victim —
  matching the `GetTauntState()` sort key `ThreatContainer::update` applies and the
  `currentRef->GetTauntState() > currentVictim->GetTauntState()` break in `selectNextVictim`.
  Rather than caching the states on the threat rows (upstream's `HandleModTaunt` → `TauntUpdate`
  → `setDirty`), they are re-derived at selection time from the same aura list, which is where
  upstream's dirty flag takes effect anyway and needs no removal hook.
  Tests: `threat_state.rs` `a_taunt_outranks_threat`, `a_taunted_victim_cannot_be_displaced`,
  `the_latest_taunt_wins`, `taunt_states_number_the_taunters_in_aura_order`.
- **Correction to this finding's text:** the Growl example is wrong. Only Growl rank 1 (6795)
  carries aura 11 at all and it *does* carry `ATTACK_ME`; ranks 2+ use `SPELL_EFFECT_THREAT` (63).
  The 7 player-learnable spells that genuinely did not taunt are Mocking Blow 694 / 7400 / 7402 /
  20559 / 20560, Challenging Shout 1161 and Challenging Roar 5209 (9 of the 20 are learnable per
  `SkillLineAbility.dbc`; 355 Taunt and 6795 Growl were the only two already working).

## F12: aura 17 `SPELL_AURA_MOD_STEALTH_DETECT` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleModStealthDetect`).
- Rust: MIS-NUMBERED: crates/world-core/src/auras.rs:36 `pub const AURA_MOD_STEALTH_DETECT: u32 = 44;` — 44 is TRACK_CREATURES. The detection sum at auras.rs:1234 therefore reads tracking auras (whose amount is 0) and never sees a real aura-17 modifier.
- Difference: the aura applies but its effect never happens; example spell 2836 Detect Traps.
- Reachability: 11 reachable of 20 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleModStealthDetect`'s holder-side behaviour.
- **Resolution: BLOCKED — and the constant fix (57f1f049) left a live bug behind.** The constant is
  now correctly `17` (`crates/world-core/src/auras.rs:36`), so aura-17 modifiers reach the sum for
  the first time. But upstream's handler is
  `AddStealthDetectionStrength(StealthType(m_modifier.m_miscvalue), amount)` — the misc value
  *selects the bucket* (`STEALTH_UNIT = 0`, `STEALTH_TRAP = 1`) and
  `VisibilityData::GetStealthVisibilityDistance` adds only
  `GetStealthDetectionStrength(STEALTH_UNIT)`. `stealth_detection_strength_of`
  (`crates/world-core/src/auras.rs:1230`) ignores the misc value and sums every aura-17 modifier.
  Measured against the live DB: 19 of the 20 aura-17 spells are `STEALTH_UNIT`; the one exception is
  **Detect Traps (2836), misc `1`, amount 69** — a rogue Subtlety ability
  (`SkillLineAbility.dbc` skill 39, no trainer row, so every rogue has it). Since 57f1f049 every
  such rogue silently gains +69 detection points ≈ +20.7 yards of anti-stealth range (capped at the
  45 yd player cap) that upstream keeps in the trap bucket.
- **Exact change needed (outside this dispatch's `ALLOWED_FILES`):** in
  `crates/world-core/src/auras.rs`, `stealth_detection_strength_of` must filter on the bucket —
  `.filter(|&&(kind, misc, _)| kind == AURA_MOD_STEALTH_DETECT && misc == 0)` — with a
  `STEALTH_UNIT` const and the `VisibilityData::AddStealthDetectionStrength` provenance tag; the
  existing test at `auras.rs:2244` should gain a `STEALTH_TRAP` row that must not count. The two
  consumption sites (`crates/world-core/src/world/aura_state.rs:116`
  `AuraState::stealth_detect_strength`, whose doc still says "(44)", and
  `crates/world-core/src/world.rs:588`) then need no change. Fixing only the `world.rs` site would
  half-wire it, so nothing was changed. The stale `(44)` reference in
  `spell_math.rs::stealth_visibility_distance`'s doc was corrected to `(17)` and the
  `STEALTH_UNIT`-only rule written down there.
- Checked and **not** affected: the stealth *strength* side (auras 16 / 154,
  `spell_math.rs::stealth_strength_of`) — all 55 carriers use misc `0`.
- Status 2026-08-03: for the record, the "BLOCKED" verdict above is **superseded** — the exact change it scoped has since landed, and the `- Resolution:` bullet above records it. `stealth_detection_strength_of` (`crates/world-core/src/auras.rs:1542`) now filters on the bucket, `kind == AURA_MOD_STEALTH_DETECT && misc == STEALTH_UNIT`, with `const STEALTH_UNIT: i32 = 0` (`auras.rs:1528`) carrying the `VisibilityData::GetStealthDetectionStrength(STEALTH_UNIT)` provenance tag -- so Detect Traps 2836 (misc `1`, amount 69/70, the trap bucket) no longer leaks ~20.7 yards of anti-stealth range into unit detection for every rogue. The constant itself is `pub const AURA_MOD_STEALTH_DETECT: u32 = 17` (`auras.rs:36`), matching `AuraHandler[17] = &Aura::HandleModStealthDetect` (`AddStealthDetectionStrength(StealthType(m_modifier.m_miscvalue), amount)`). Both consumption sites are unchanged and now correct: `AuraState::stealth_detect_strength` (`crates/world-core/src/world/aura_state.rs:142`) and `crates/world-core/src/world.rs:1455`. Pinned by `stealth_detection_strength_sums_the_aura_amounts` (`auras.rs:2745`), which carries the required `STEALTH_TRAP` row that must not count (20 + 30, the 70 rejected = 50), plus `stealth_detect_auras_extend_the_range` (green 2026-08-03). Re-measured 2026-08-03: 20 aura-17 carriers in `vanilla.spell_template`, matching the finding's `n`.

## F13: aura 122 `SPELL_AURA_MOD_OFFHAND_DAMAGE_PCT` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleModOffhandDamagePercent`).
- Rust: off-hand damage percent (Dual Wield Specialization); the off-hand swing halves damage with no aura fold
- Difference: the aura applies but its effect never happens; example spell 13715 Dual Wield Specialization.
- Reachability: 10 reachable of 11 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleModOffhandDamagePercent`'s holder-side behaviour.
- Resolution: the off-hand swing halved damage with a hardcoded `0.5` and no aura fold. `offhand_damage_mult` (`const MOD_OFFHAND_DAMAGE_PCT: u32 = 122`, matching `AuraHandler[122] = &Aura::HandleModOffhandDamagePercent`) in `crates/world-core/src/world/spell_math.rs:788` returns `0.5 * total_pct_product(aura-122 amounts)` -- upstream's `UNIT_MOD_DAMAGE_OFFHAND` `TOTAL_PCT` slot, initialised to `0.5f` in `Unit::Unit` and modified by the handler, as read by `Player::CalculateMinMaxDamage` -- and is wired live at `crates/world-core/src/world.rs:39955` in the off-hand damage roll. Rank 5 Dual Wield Specialization now swings at `0.5 x 1.5 = 0.75`. Pinned by `dual_wield_specialization_raises_the_offhand_slot_above_half` (green 2026-08-03).

## F14: aura 115 `SPELL_AURA_MOD_HEALING` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::SpellBaseHealingBonusTaken)`).
- Rust: +healing TAKEN; healing_taken_mult (aura_state.rs:191) folds only the percent aura 118, never the flat 115
- Difference: the aura applies but its effect never happens; example spell 604 Dampen Magic.
- Reachability: 9 reachable of 14 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::SpellBaseHealingBonusTaken)`'s holder-side behaviour.
- Status 2026-08-03: **PARTIAL, not fixed -- escalating.** The aura number and the handler row are correct (`AuraHandler[115] = &Aura::HandleNoImmediateEffect ... implemented in Unit::SpellBaseHealingBonusTaken`), and the DIRECT-heal half is genuinely ported: `healing_taken_benefit` (`const MOD_HEALING: u32 = 115`, `crates/world-core/src/world/spell_math.rs:728`). But it has exactly ONE call site -- `MapState::land_spell` at `crates/world-core/src/world.rs:27575`. The PERIODIC-heal amount fold (`crates/world-core/src/world/aura_state.rs:478-485`) still folds only `MOD_HEALING_DONE` (135), `healing_spirit_benefit`, `healing_done_mult` and `healing_taken_mult` (118) -- never `healing_taken_benefit`. Upstream applies aura 115 to HoT ticks too: `Aura::PeriodicTick`'s `PERIODIC_HEAL` arm calls `target->SpellHealingBonusTaken(...)` at `classic/src/game/Spells/SpellAuras.cpp:4720`, and `Unit::SpellHealingBonusTaken` (`Unit.cpp:7518`) takes `TakenAdvertisedBenefit = SpellBaseHealingBonusTaken(...)` at `Unit.cpp:7543`, which is the aura-115 sum (`Unit.cpp:7590-7597`). So Renew / Rejuvenation / Healing Stream on a target under Amplify or Dampen Magic (or Wound Poison) still ignore the flat term. The port bakes DoT/HoT amounts at apply and already folds the aura-118 multiplier there, so the missing term has a natural home. The closing commit `c368f5d1` states the limit in its own body -- "MOD_HEALING is direct-heal only" -- and a stated partial is not one of the two entries under "Intentional divergences" in `docs/porting/M4I_AUDIT.md`, so the `FIXED` ledger row overstates. `amplify_and_dampen_magic_change_the_healing_the_target_takes` passes (green 2026-08-03) but exercises only the direct-heal helper.
- Resolution: FIXED — the periodic bake in `apply_spell_auras`'s `PERIODIC_HEAL` arm now adds
  `healing_taken_benefit(book.of(target), school_bit)` to the advertised-benefit pool alongside the
  caster's `MOD_HEALING_DONE` (135) and spirit, which is `Aura::PeriodicTick` running the amount
  through `SpellHealingBonusTaken` (`SpellAuras.cpp:4720` → `Unit.cpp:7543`, aura-115 sum at
  `:7590-7599`). The direct-heal arm already did this; only the periodic one did not.
  **A second defect was fixed in the same arm, and part (a) alone would have made it worse.** The
  periodic path had no `SPELL_DAMAGE_CLASS_NONE` gate, where upstream returns before the whole
  spell-power fold (`Unit.cpp:7475-7476` and `:7532-7536`) and the port's own direct-heal arm already
  did. Without it, adding the target-side term would have handed a Lightwell Renew tick a benefit
  upstream never gives it. Both halves landed together.
  Reach re-measured at HEAD: **1,187 `character_spell` rows across 225 characters** carry an aura-115
  spell — and the report's own text undercounts it, because those are the Amplify/Dampen Magic ranks
  only. The applied Wound Poison debuffs (13218/13222/13223/13224) carry aura 115 at -55/-75/-105/-135
  with `misc = 127`, i.e. ALL schools including physical, so every rogue applying Wound Poison should
  have been cutting the victim's heal-over-time ticks and was not.
  **The pin's accessor was wrong in the spec I worked from, and the fixture caught it.** A periodic
  aura's baked amount lives in `ActiveAura::periodic` as `(kind, value, misc, interval)`, not in
  `modifiers` — `parse_aura_effects` routes the periodic kinds into a separate list, so
  `aura_modifier_amount` never sees them and would have returned `None` forever. The test asserts
  against the periodic list and its second slot.
  Four fixture fields are load-bearing and each is documented at the test: `school` (0 would miss the
  `misc = 126` magic mask), `dmg_class` (0 now skips the fold entirely after this commit's gate),
  `bonus_coefficient` (0 makes `spell_power_delta` return 0 whatever the benefit), and a non-zero
  rolled amount (a 0 is dropped before the bake). Mutation-checked — removing the taken term fails
  exactly one of world-core's 1,642 tests. 4119 workspace tests, clippy clean.

## F15: aura 150 `SPELL_AURA_MOD_SHIELD_BLOCKVALUE_PCT` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleShieldBlockValue`).
- Rust: percent shield-block-value; block_value (world.rs:58641) is shield block + strength/20 only
- Difference: the aura applies but its effect never happens; example spell 16253 Shield Specialization.
- Reachability: 8 reachable of 10 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleShieldBlockValue`'s holder-side behaviour.
- Resolution: `block_value` was shield block plus strength/20 only. `shield_block_value` in `crates/world-core/src/world/spell_math.rs:810` multiplies that flat term by `total_pct_product` over the holder's aura-150 amounts (`const MOD_SHIELD_BLOCKVALUE_PCT: u32 = 150`, matching `AuraHandler[150] = &Aura::HandleShieldBlockValue` -- the same handler symbol as row 158, split flat/percent by aura id), wired live at `MapState::block_value` (`crates/world-core/src/world.rs:66488`) -- upstream `Player::GetShieldBlockValue`'s `m_auraBaseMod[SHIELD_BLOCK_VALUE][PCT_MOD]`. The paladin and warrior Shield Specialization lines (`+5 ... +30`) are the carriers. Pinned by `shield_block_value_folds_the_flat_and_percent_slots` (green 2026-08-03).

## F16: aura 113 `SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::MeleeDamageBonusTaken)`).
- Rust: flat ranged-damage-taken modifier (Elune's Grace, Windwall); the taken chain (world.rs:58428) folds 14/125/87/126 only
- Difference: the aura applies but its effect never happens; example spell 2651 Elune's Grace.
- Reachability: 8 reachable of 8 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::MeleeDamageBonusTaken)`'s holder-side behaviour.
- Resolution: the damage-taken chain folded 14/125/87/126 only. `weapon_damage_taken_flat` (`const MOD_RANGED_DAMAGE_TAKEN: u32 = 113`, matching `AuraHandler[113]`'s `HandleNoImmediateEffect ... implemented in Unit::MeleeDamageBonusTaken`) in `crates/world-core/src/world/spell_math.rs:744` picks aura 113 for a ranged swing and aura 125 for a melee one -- never both, matching upstream's `attType == RANGED_ATTACK ? SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN : SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN` ternary -- and is wired live at `crates/world-core/src/world.rs:66228`, leaving the school-masked aura-14 term to the caller. Elune's Grace 2651's `-21 ... -95` now applies to shots and not to melee. Pinned by `the_ranged_and_melee_damage_taken_arms_do_not_cross` (green 2026-08-03).

## F17: aura 82 `SPELL_AURA_WATER_BREATHING` is not implemented [severity: minor] — **FIXED**
- C++: src/game/Spells/SpellAuras.cpp (`HandleWaterBreathing`).
- Rust: unlimited breath; environment.rs's breath timer has a `breathing_multiplier` but nothing sets it from an aura
- Difference: the aura applies but its effect never happens; example spell 131 Water Breathing.
- Reachability: 7 reachable of 14 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
  Re-measured 2026-08-01 against `vanilla` (16 carriers for 82+155 together): Unending Breath 5697
  held by **224** characters, Water Breathing 131 by **135**; the other twelve carriers are held by 0
  (item/NPC/form spells).
- Suggested fix: port `HandleWaterBreathing`'s holder-side behaviour.
- Resolution: the breath multiplier now has a writer and aura 82 drives it to `0` (unlimited breath),
  which zeroes `GetWaterBreathingInterval` and flips the bar to the regenerating scale —
  `crates/world-core/src/world/aura_state.rs:859` (`AURA_WATER_BREATHING = 82`),
  `crates/world-core/src/world/aura_state.rs:870` (`water_breathing_multiplier`, the 82-wins-over-155
  rule), `crates/world-core/src/world/aura_state.rs:895` (`refresh_water_breathing`, the player-only
  write), hooked at `crates/world-core/src/world/aura_state.rs:854` (tail of
  `refresh_aura_modifiers`), landing in
  `crates/world-core/src/environment.rs:355` (`PlayerEnvironment::set_breathing_multiplier`, upstream
  `Player::SetWaterBreathingIntervalMultiplier`) via the newly ported
  `crates/world-core/src/environment.rs:209` (`MirrorTimer::set_duration`). The removal arm falls back
  to the aura-155 total, per upstream. Tests: `environment.rs`
  `unlimited_breathing_stops_the_draining_breath_bar`,
  `losing_unlimited_breathing_underwater_drains_again`; `aura_state.rs`
  `an_unlimited_breathing_aura_zeroes_the_interval`,
  `the_water_breathing_aura_ids_match_the_upstream_enum`. Evidence: see "F17 + F45 evidence" below.

## F18: aura 68 `SPELL_AURA_MOD_STALKED` only partially implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModStalked`).
- Rust: **partial** — ported: crates/world-core/src/spells.rs:2789 `has_aura_kind(spell, SPELL_AURA_MOD_STALKED)` (single-target tracking predicate). Missing: the aura's own effect is missing: upstream `HandleAuraModStalked` sets `UNIT_DYNFLAG_TRACK_UNIT` so the caster sees the marked target on the minimap; nothing writes that flag
- Difference: the aura applies but its effect is incomplete; example spell 1130 Hunter's Mark.
- Reachability: 7 reachable of 7 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModStalked`'s holder-side behaviour.
- **Resolution: FIXED — with the per-observer mask, which is the whole difficulty.** Live-DB
  reachability re-measured 2026-08-01 (`vanilla` schema, 21,811 characters): Hunter's Mark 1130 is
  known by **335** characters, 14323 by **260**, 14324 by **148**, 14325 by **69**, Mind Vision
  2096 by **241** and 10909 by **140**; 21391 Syndicate Tracker (MURP) DND is creature-side. The
  bit was verified BY NUMBER against `SharedDefines.h:1478` (`UNIT_DYNFLAG_TRACK_UNIT = 0x0002`)
  and the field index from `UpdateFields.h:131` (`UNIT_DYNAMIC_FLAGS = 0x89 + OBJECT_END(6)` =
  **143**) — `rg TRACK_UNIT crates/` had returned nothing before this change.
  - The bit is **derived per observer, never stored**: `observed_dynamic_flags`
    (`crates/world-core/src/world.rs:584`) ORs it in for the marker and masks it out for everyone
    else, exactly as `Object::BuildValuesUpdate` (`Object.cpp:606-611`) does. Storing it on the
    entity would have leaked the mark into the shared create block and painted it for the whole
    zone, which is the failure mode the dispatch warned about.
  - `MapState::marked_by` (`world.rs:58253`) is the port's `HasAuraTypeWithCaster(
    SPELL_AURA_MOD_STALKED, guid)`; `stored_dynamic_flags` (`world.rs:58234`) is the unmasked base
    word (creature flags + the loot sparkle, `0` for a player);
    `send_marked_dynamic_flags` (`world.rs:58275`) pushes one observer's view.
  - Three write sites, matching upstream's three: the apply arm
    (`AURA_MOD_STALKED if apply` in `aura_side_effects`, `world.rs:56370`) reads the caster back
    off the freshly-applied aura; the removal hook (`on_aura_removed`,
    `crates/world-core/src/world/aura_state.rs:1498-1516`) sits **ahead of** that function's
    `if !holder.is_player() { return; }` gate, because the usual mark target is a creature and the
    removal would otherwise never run; and `broadcast_dynamic_flags` (`world.rs:58199`) now loops
    observers and masks per observer instead of broadcasting one shared word.
  - The create path is covered too: `refresh` (`world.rs:62645`) pushes the masked-in word right
    after a create block whenever the sighting observer already holds the mark — the create carries
    only the stored word, which never holds the private bit.
  - Second consumer ported: `Unit.cpp:8556-8559`'s stealth/invisibility reveal.
    `MapState::hidden_from` (`world.rs:57703-57726`) now computes `invisible` and `stealthed`
    separately and returns "visible" when `(invisible || stealthed) && marked_by(target, observer)
    && can_player_attack(observer, target)` — ahead of the invisibility rejection, where the
    reference places it, and gated on `CanAttack` so marking a friend does not strip their Stealth.
  - Test: `world.rs` `a_hunters_mark_is_visible_only_to_the_hunter_who_placed_it`.
  - RED (before the fix):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core hunters_mark_is_visible
    error[E0425]: cannot find function `observed_dynamic_flags` in this scope
         --> crates/world-core/src/world.rs:64757:20
      569 | const fn morphed_dynamic_flags(live: u32, template_flags: u32) -> u32 {
          | --------------------------------------------------------------------- similarly named function `morphed_dynamic_flags` defined here
    error: could not compile `world-core` (lib test) due to 3 previous errors
    ```
  - GREEN (after):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core hunters_mark_is_visible
        PASS [   0.002s] (1/1) world-core world::tests::a_hunters_mark_is_visible_only_to_the_hunter_who_placed_it
         Summary [   0.004s] 1 test run: 1 passed, 1140 skipped
    ```

## F19: aura 58 `SPELL_AURA_MOD_INCREASE_SWIM_SPEED` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModIncreaseSwimSpeed`).
- Rust: swim speed is never derived from auras; run_speed_rate (world.rs:56585) handles only 31/32/33
- Difference: the aura applies but its effect never happens; example spell 3363 Summon Riding Gryphon.
- Reachability: 6 reachable of 15 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModIncreaseSwimSpeed`'s holder-side behaviour.

Verdict (W5, 2026-08-02): premise CONFIRMED and reachability corrected UPWARD — "6 of 15" understates
it by the whole player base. Spell **8326 `Ghost`** carries aura 58 (live `vanilla.spell_template`:
`effectapplyauraname1..3` = 95/31/58, `effectbasepoints` -21/24/24, `effectbasedice` 1/1/1, i.e. +25%
run AND +25% swim), and 20584 `Ghost` (the night-elf wisp) carries 31/58/56 at +50. Live
`vanilla.character_aura` holds **113 rows of 8326 and 15 of 20584** right now, so this is every dead
player's corpse run, not a rare gryphon.

Implemented in `crates/world-core/src/world.rs`: the whole of `Unit::UpdateSpeed` was ported as
`MapState::move_speed_rate(holder, MoveType)` with `run_speed_rate` / `swim_speed_rate` as its two
entry points, a new `refresh_swim_speed` (`SMSG_FORCE_SWIM_SPEED_CHANGE` 0x00E6 to the owner +
`SMSG_SPLINE_SET_SWIM_SPEED` to observers, mirroring `refresh_run_speed`), and `live_speeds` now
carries the live swim speed into the create block as well as the run speed. `aura_side_effects`
refreshes the swim slot for auras 33/58/191 — exactly `HandleAuraModDecreaseSpeed` /
`HandleAuraModIncreaseSwimSpeed` / `HandleAuraModUseNormalSpeed`'s `UpdateSpeed(MOVE_SWIM)` calls.
Pinned by `world::tests::the_ghost_aura_speeds_up_swimming_as_well_as_running`.
- Resolution: FIXED, and **the finding's reachability was wrong in the worst direction.** It reads
  "0 reachable of 15". Aura 58 rides spell **8326 `Ghost`** — the death aura — whose
  `effectapplyauraname` is 95/31/58 with basepoints -21/24/24, i.e. +25% run AND +25% swim. Live DB:
  **113 rows of 8326 plus 15 of 20584 = 128 `character_aura` rows right now**, and every player death
  applies it. Reachability is universal, not zero; it was near the bottom of the queue on a false number.
  `run_speed_rate` became `move_speed_rate(holder, MoveType)`, a faithful port of `Unit::UpdateSpeed`
  (`Unit.cpp:8661-8752`), plus `swim_speed_rate`, `refresh_swim_speed`, a widened `aura_side_effects`
  refresh set, and `live_speeds` carrying the swim slot. Seven findings, one function cluster, one edit.
  Constants asserted as literals: `speed_aura_kinds(Run,false) == (31, Some(129), Some(171))`,
  `(Run,true) == (32, Some(130), Some(172))`, `(Swim,_) == (58, None, None)`; `MoveType::Run.base_speed()
  == 7.0 == update::PLAYER_SPEEDS.run` and `Swim == 4.722_222`, cross-checked against the create block
  so the two copies cannot drift. `UnitMoveType` indices documented on the enum.
  `IsMounted()` moved to upstream's `!!GetMountID()` (`active_mount_display(holder) != 0`), which fixes
  the 9 aura-78 spells carrying no aura 32. Regression risk measured first: all 126 aura-78 spells
  resolve to a `creature_template` with `displayid1 != 0`, so no mount can lose its boost.
  Evidence is mutation-checked rather than asserted — each arm was deleted from green code, the crate
  re-run, and the arm restored; every mutation left exactly its own tests failing.
- RED (mutation M1, dropping the swim arm): `the_ghost_aura_speeds_up_swimming_as_well_as_running` and
  `the_movement_speed_aura_ids_and_base_speeds_match_the_upstream_tables` both fail —
  `assertion failed: (fixture.map().swim_speed_rate(player) - 1.25).abs() < 1e-6`.
- Bot hazard, checked because this is the corpse-run path with prior production history: aura 31 was
  ALREADY folded, so a ghost's RUN rate does not change by one bit — the graveyard-loop path is
  untouched. Only the swim rate moves 1.0 -> 1.25, and only through the create block and
  `SMSG_FORCE_SWIM_SPEED_CHANGE`. The motion generators already drive swim splines off
  `RUN_SPEED * ctx.owner_speed_rate`, so bot swim MOVEMENT is unchanged; only what the client is told
  changed, which closes a desync rather than opening one.

## F20: aura 141 `SPELL_AURA_MOD_RANGED_AMMO_HASTE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleRangedAmmoHaste`).
- Rust: ammo-driven ranged haste (Quick Shots/Haste ranks); ranged_swing_interval (world.rs:59288) folds only 140
- Difference: the aura applies but its effect never happens; example spell 14824 Haste.
- Reachability: 6 reachable of 12 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleRangedAmmoHaste`'s holder-side behaviour.
- Resolution: `ranged_swing_interval` folded only aura 140. `ranged_ammo_haste` (`const MOD_RANGED_AMMO_HASTE: u32 = 141`, matching `AuraHandler[141] = &Aura::HandleRangedAmmoHaste`) in `crates/world-core/src/world/combat_math.rs:215` returns the single HIGHEST fitting amount (`.max()`, upstream's `GetHighestAmmoMod` "only take highest") behind the `equipped_item_class == -1 || item_fits_spell_requirements` gate, consumed player-only in `MapState::ranged_swing_interval` (`crates/world-core/src/world.rs:67202`) through `attack_haste_mult` -- upstream `Aura::HandleRangedAmmoHaste`'s `IsPlayer` guard, `GetHighestAmmoMod` early-return and `Item::IsFitToSpellRequirements` check feeding `Unit::ApplyAttackTimePercentMod(RANGED_ATTACK)`. Pinned by `quiver_ammo_haste_takes_the_highest_fitting_amount` (green 2026-08-03).

## F21: aura 97 `SPELL_AURA_MANA_SHIELD` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleManaShield`).
- Rust: mana-fuelled absorb; AuraBook::absorb (auras.rs:815) consumes only aura 69
- Difference: the aura applies but its effect never happens; example spell 1463 Mana Shield.
- Reachability: 6 reachable of 10 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleManaShield`'s holder-side behaviour.

Verdict (W6, 2026-08-02): premise CONFIRMED, **LANDED — both halves.**

*Consumption.* `AuraBook::mana_shield_absorb` (`crates/world-core/src/auras.rs`) walks the aura-97
pools after `AuraBook::absorb`'s flat aura-69 walk, mirroring upstream's ordering (school absorb →
reflect → mana shield → split). Each pool pays `EffectMultipleValue` mana per point absorbed, capped
by `int32(GetPower(POWER_MANA) / manaMultiplier)` — truncated toward zero, so the last partial point
is never sold on credit. `MapState::absorb_by_mana` (`crates/world-core/src/world.rs`) resolves the
multiplier per spell and spends the mana through `subtract_unit_power`; it reads `unit_power`'s power
TYPE first, so a rage/energy class can never fund a shield out of the wrong bar (upstream's
`GetPower(POWER_MANA)` is simply 0 there, but the port stores one `power` field per player).

*Apply.* `Aura::HandleManaShield`'s only apply-side behaviour is the `+50%` spell-power rider, and it
was missing too. `apply_spell_auras` (`crates/world-core/src/world/aura_state.rs`) now adds
`SpellBaseDamageBonusDone(school) * 0.5 * CalculateLevelPenalty` to the rolled pool, gated on
`SPELLFAMILY_MAGE + 0x8000` via `is_mage_mana_shield`. `SpellBaseDamageBonusDone` is the port's
established pair `spell_damage_benefit_masked + spell_damage_spirit_benefit`, which is exactly the
two loops of Unit.cpp:7408-7442.

Data checked BY NUMBER against the live schema: all ten aura-97 rows carry `effectmiscvalue1 = 1`
(`SPELL_SCHOOL_MASK_NORMAL`) and `effectmultiplevalue1 = 2` (1.5 for 8373 "Mana Shield (PT)"), and
1463/8494/10193 carry `spellfamilyname 3` + `spellfamilyflags 32768`; 27759 "Shield Generator" and
8373 are family 0, so they take the bare pool.

**Suspected upstream bug, replicated bug-for-bug:** the misc value of every Mana Shield rank is `1`,
and `Unit::CalculateAbsorbAndResist` gates the pool on `(m_miscvalue & schoolMask) == 0 -> continue`
exactly as it does the flat shields. Mana Shield therefore soaks PHYSICAL damage only — a fire hit
walks straight past it — even though the tooltip promises unqualified absorption. Pinned as such by
`world::tests::mana_shield_only_soaks_the_schools_its_misc_mask_covers`, which is labelled a
bug-for-bug pin and was mutation-checked (dropping the school gate makes exactly that test fail).

RED before the change: `world::tests::mana_shield_soaks_damage_by_burning_two_mana_per_point` failed
`left: 0, right: 50` (nothing absorbed at all). The apply-side test
`world::aura_state::tests::mana_shield_pools_grow_by_half_the_casters_spell_power` was driven RED by
disabling the arm (`left: Some(120), right: Some(170)`) and restored.
- Resolution: FIXED, both halves. Consumption in `AuraBook::mana_shield_absorb`, wired after the flat
  pool via `MapState::absorb_by_mana`. The apply-side `+50%` spell-power rider — `HandleManaShield`'s
  ONLY apply behaviour — was also absent and is now added, gated on `SPELLFAMILY_MAGE + 0x8000`.
  Measured 203 characters, all six ranks held.
  RED: `left: 0, right: 50`; apply-side RED with the arm disabled: `left: Some(120), right: Some(170)`.
- Suspected upstream bug, replicated bug-for-bug and pinned as a labelled test: every Mana Shield rank
  carries `effectmiscvalue1 = 1`, so cmangos's `(m_miscvalue & schoolMask)` gate makes the shield soak
  PHYSICAL damage only.
- Bot hazard: none. Nothing in `crates/playerbot*` references Mana Shield (0 grep hits for the aura or
  any of the six rank ids), so no bot mana budget changes. The generic drink/potion gates read
  `self_mana_pct` live, so a future player-driven mage bot would react correctly rather than
  mis-predict.
- Resolution: not an upstream bug. The physical-only soak comes from the 1.12 client data (misc mask
  1 on every Mana Shield rank), and upstream and vMaNGOS both gate on the misc mask as for every
  absorb; the code comment no longer calls it mirrored (f4e1d817). No UPSTREAM_BUGS entry.

## F22: aura 180 `SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::SpellDamageBonusDone)`).
- Rust: flat spell damage vs a creature type (Rune of the Dawn, +spell dmg vs undead); spell_damage_benefit (world.rs:28433) folds no versus term
- Difference: the aura applies but its effect never happens; example spell 22849 Increase Spell Dam Undead 35.
- Reachability: 6 reachable of 9 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::SpellDamageBonusDone)`'s holder-side behaviour.
- Resolution: the spell-damage benefit folded no versus term. `flat_spell_damage_versus` (`const MOD_FLAT_SPELL_DAMAGE_VERSUS: u32 = 180`, matching `AuraHandler[180]`'s `HandleNoImmediateEffect ... implemented in Unit::SpellDamageBonusDone`) in `crates/world-core/src/world/spell_math.rs:460` sums the caster's aura-180 amounts by the victim's creature-type mask, and reaches all three spell sites through the shared `creature_type_done_terms` (`crates/world-core/src/world.rs:70488`): direct spell damage (`world.rs:27516`), `persistent_tick_damage` (`world.rs:31451`) and the DoT-apply fold (`crates/world-core/src/world/aura_state.rs:448`). Added raw into upstream's `DoneTotal`, so it takes neither the spell's power coefficient nor its level penalty. Pinned by `flat_spell_damage_versus_counts_only_the_matching_creature_type` and `the_by_creature_type_done_terms_add_the_flat_pair_and_multiply_the_percent` (green 2026-08-03).

## F23: aura 75 `SPELL_AURA_MOD_LANGUAGE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (WorldSession::HandleMessagechatOpcode)`).
- Rust: forced chat language (Curse of Tongues); crates/world-core/src/world.rs:42854 states it explicitly: "SPELL_AURA_MOD_LANGUAGE overrides are not yet modelled"
- Difference: the aura applies but its effect never happens; example spell 1714 Curse of Tongues.
- Reachability: 6 reachable of 8 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (WorldSession::HandleMessagechatOpcode)`'s holder-side behaviour.
- Resolution: the chat handler stated in-line that language overrides were not modelled. `forced_language` (`const MOD_LANGUAGE: u32 = 75`, matching `AuraHandler[75]`'s `HandleNoImmediateEffect ... implemented in WorldSession::HandleMessagechatOpcode`) in `crates/world-core/src/world/spell_math.rs:528` returns the misc value of the FIRST aura-75 modifier on the speaker -- upstream reads `ModLangAuras.front()`, "only single case used" -- and is consulted at `crates/world-core/src/world.rs:47933` (`let spoken = forced_language(self.sim.aura.book.of(player_guid)).unwrap_or(language)`) in the chat handler. Curse of Tongues (1714 and ranks) now forces Demonic; Fury of Forgewright 15494 and Speak Draconic 23758 are the other carriers. Pinned by `a_mod_language_aura_overrides_the_spoken_language` (green 2026-08-03).

## F24: aura 169 `SPELL_AURA_MOD_CRIT_PERCENT_VERSUS` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::SpellCriticalBonus)`).
- Rust: +crit% vs a creature type (Humanoid Slaying etc.); unreferenced
- Difference: the aura applies but its effect never happens; example spell 19151 Humanoid Slaying.
- Reachability: 6 reachable of 6 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::SpellCriticalBonus)`'s holder-side behaviour.
- Resolution: aura 169 was unreferenced -- and this finding's own wording was corrected in passing: upstream sums it into `Unit::GetCritMultiplier`'s bonus percent, so it scales the crit DAMAGE multiplier, not the crit chance. `crit_percent_versus` (`const MOD_CRIT_PERCENT_VERSUS: u32 = 169`, matching `AuraHandler[169]`'s `HandleNoImmediateEffect ... implemented in ... Unit::SpellCriticalBonus`) in `crates/world-core/src/world/spell_math.rs:515` masks by the victim's creature type and feeds two live paths: `AuraState::crit_amount` (`crates/world-core/src/world/aura_state.rs:176`, the spell side, folded into the school-masked crit-damage total) and the melee crit arm at `crates/world-core/src/world.rs:39981`. Humanoid Slaying 19151-19153 and Monster Slaying 24293-24295 are the carriers. Pinned by `crit_percent_versus_counts_only_the_matching_creature_type` (green 2026-08-03), including the x2 -> x2.03 melee assertion.

## F25: aura 38 `SPELL_AURA_STATE_IMMUNITY` only partially implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModStateImmunity`).
- Rust: **partial** — ported: crates/world-core/src/world/spell_math.rs:363 `STATE_IMMUNITY => misc == cc_aura_type` (SpellCancelsAuraEffect). Missing: only the caster-side CC-purge role is ported; a holder of a STATE_IMMUNITY aura is not immune to incoming auras of that type (no `m_spellImmune[IMMUNITY_STATE]` equivalent — crates/world-core/src/world.rs:58018 reads only the `creature_immunities` DB table)
- Difference: the aura applies but its effect is incomplete; example spell 13847 Recklessness.
- Reachability: 5 reachable of 26 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModStateImmunity`'s holder-side behaviour.
- Resolution: only the caster-side CC-purge role was ported; there was no `m_spellImmune[IMMUNITY_STATE]` equivalent, so a Recklessness'd warrior was not immune to an incoming fear. `aura_state_immune` (`const STATE_IMMUNITY: u32 = 38`, matching `AuraHandler[38] = &Aura::HandleAuraModStateImmunity`) in `crates/world-core/src/world/spell_math.rs:1026` matches the holder's aura-38 misc values against an incoming effect's `EffectApplyAuraName` (aura type `0` never immune), is consumed by `effect_immune_mask` (`spell_math.rs:989`, beside the effect-id and mechanic arms in upstream's order) and is live at `MapState::spell_effect_immunity_mask` (`crates/world-core/src/world.rs:65821`), which binds on PLAYER targets as well as creatures. Upstream: `Unit::IsImmuneToSpellEffect`'s `EffectApplyAuraName` / `m_spellImmune[IMMUNITY_STATE]` arm. The pre-existing `SpellCancelsAuraEffect` half survives at `spell_math.rs:612` (`STATE_IMMUNITY => misc == cc_aura_type`). Pinned by `a_state_immunity_aura_drops_the_effect_that_applies_that_aura` and `immunity_cast_purges_matching_crowd_control` (green 2026-08-03).

## F26: aura 60 `SPELL_AURA_MOD_PACIFY_SILENCE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModPacifyAndSilence`).
- Rust: the combined pacify+silence aura; the CC gates check only 25 and 27 separately
- Difference: the aura applies but its effect never happens; example spell 851 Polymorph: Sheep.
- Reachability: 4 reachable of 13 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModPacifyAndSilence`'s holder-side behaviour.
- Resolution: FIXED. Aura 60's handler is literally `HandleAuraModPacify` + `HandleAuraModSilence`
  (`SpellAuras.cpp:4390`), so `AURA_MOD_PACIFY_SILENCE` plus `AuraBook::{is_pacified,is_silenced}` were
  added and all five gates swapped — the cast silence and pacify checks, the melee pacify gate, and
  `refresh_cc_state` — along with the CC-refresh, interrupt and channel-break arms.
  RED: dropping the `|| has_kind(60)` terms fails.
  Reachability is 0 player carriers; the live content is Naxxramas (Web Wrap 28618-28621, Maexxna).

## F27: aura 127 `SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::MeleeDamageBonusDone)`).
- Rust: MIS-NUMBERED: crates/world-core/src/world.rs:58930 `const RANGED_ATTACK_POWER_ATTACKER_BONUS: u32 = 163;` — 163 is MOD_CRIT_DAMAGE_BONUS (a HandleUnused row). roll_ranged_hand therefore never sees Hunter's Mark's ranged-AP bonus.
- Difference: the aura applies but its effect never happens; example spell 1130 Hunter's Mark.
- Reachability: 4 reachable of 5 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::MeleeDamageBonusDone)`'s holder-side behaviour.
- Resolution: the constant was declared `163` -- `SPELL_AURA_MOD_CRIT_DAMAGE_BONUS`, a `HandleUnused` row with one unreachable 1.12 carrier -- so `roll_ranged_hand` never saw Hunter's Mark's ranged-AP bonus. It is now `const RANGED_ATTACK_POWER_ATTACKER_BONUS: u32 = 127` inside `ranged_ap_attacker_bonus` (`crates/world-core/src/world/spell_math.rs:894`), matching `AuraHandler[127]`'s `HandleNoImmediateEffect ... implemented in Unit::MeleeDamageBonusDone`, and is read off the TARGET in `MapState::roll_ranged_hand` (`crates/world-core/src/world.rs:66801`) -- upstream's `APbonus += victim->GetTotalAuraModifier(SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS)`. Re-measured 2026-08-03: 5 carriers in `vanilla.spell_template`, matching the finding's `n` (Hunter's Mark 1130/14323/14324/14325 and Expose Weakness 23577). Pinned by `hunters_mark_hands_the_ranged_attacker_its_attack_power` (green 2026-08-03).

## F28: aura 40 `SPELL_AURA_DAMAGE_IMMUNITY` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModDmgImmunity`).
- Rust: the holder takes no damage of the school in misc; `school_immune` (world.rs:57993) reads only aura 39
- Difference: the aura applies but its effect never happens; example spell 16621 Self Invulnerability.
- Reachability: 3 reachable of 17 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModDmgImmunity`'s holder-side behaviour.
- **Resolution (the remainder): FIXED 2026-08-01.** The damage gate had landed; the threat half had
  not. Upstream's handler is exactly two statements
  (`classic/src/game/Spells/SpellAuras.cpp:3046-3051`):
  ```cpp
  void Aura::HandleAuraModDmgImmunity(bool apply, bool /*Real*/)
  {
      GetTarget()->ApplySpellImmune(this, IMMUNITY_DAMAGE, m_modifier.m_miscvalue, apply);
      GetTarget()->getHostileRefManager().HandleSuppressed(apply, true);
  }
  ```
  — no unit flag, no purge, just the immunity and the suppression. The port had no aura-40 arm in
  `MapState::aura_side_effects` at all, so a Sanctuary or Self Invulnerability holder kept every
  attacker's threat reference and stayed the current target while untouchable.
  Fixed with a new `AURA_DAMAGE_IMMUNITY` arm (`crates/world-core/src/world.rs:56411`) reusing the
  machinery the aura-39 arm already had: `sim.threat_state.suppressed` insert on apply, remove on
  unapply guarded by `unit_suppresses_threat`. That guard was **extended to consider aura 40 itself**
  (`world.rs:56538`) — without it, a holder of two overlapping damage immunities would be
  un-suppressed when the first one fell off, which is the same overlap bug the school-immunity arm
  already guards against. Id checked by number: `SPELL_AURA_DAMAGE_IMMUNITY = 40`
  (SpellAuraDefines.h:175).
  Reachability re-measured 2026-08-01 (`vanilla.spell_template`, `40 IN
  (effectapplyauraname1..3)`): **16 carriers**, not 17 — 109 zzOLDBlur, 409/410/411 Shadowskin,
  503 zzOLDBlur II, 863 Blur III, 1302 Damage Immunity Test, 2351/2353/2354 Sanctuary,
  4932 Ward of Myzrael, 7383 Water Bubble, 16621 Self Invulnerability, 25698 Explode,
  28782 Stun Self + Immune, 28995 Stoneskin.
  Suspected upstream bug: `HandleSuppressed(apply, true)` is called unconditionally, with no
  "another suppressor still holds it" check — so on a creature holding two immunities, the first to
  expire un-suppresses it. The port keeps its `unit_suppresses_threat` guard here (as it already did
  for aura 39), a deliberate, pre-existing divergence that fixes that; recorded rather than
  replicated because reverting it would regress the aura-39 arm.
- Resolution: not an upstream bug, and the port is not divergent. `HostileRefManager::HandleSuppressed`
  (`HostileRefManager.cpp:231-245`) re-tests `source->IsSuppressedTarget(target)` for every reference
  on the removal pass, so a holder still under a second immunity stays suppressed upstream too;
  `unit_suppresses_threat` is the port's `IsSuppressedTarget`. No code change.

## F29: aura 37 `SPELL_AURA_EFFECT_IMMUNITY` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModEffectImmunity`).
- Rust: the holder gains no immunity to a spell effect type (`m_spellImmune[IMMUNITY_EFFECT]` has no equivalent)
- Difference: the aura applies but its effect never happens; example spell 24937 Using Control Console.
- Reachability: 3 reachable of 13 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModEffectImmunity`'s holder-side behaviour.
- **Reachability re-measured 2026-08-01** against the live `vanilla` schema —
  `SELECT count(*) FROM vanilla.spell_template WHERE 37 IN (effectapplyauraname1, effectapplyauraname2, effectapplyauraname3)`
  → **11**, not 13. The 11 carriers and their misc values (all `SpellEffects` ids, verified against
  `src/game/Spells/SpellEffectDefines.h` at the pinned oracle revision, *not* by name):

  | spell | name | aura-37 misc → effect |
  |---|---|---|
  | 8597 | zzOLDPlayer Immunities | 63 `THREAT`, 91 `THREAT_ALL` |
  | 20027 | Immune Effect: Taunt | 63 `THREAT` |
  | 21546 | Ryson's All Seeing Eye | 85 `SUMMON_PLAYER` |
  | 21561 | Healer Champion | 68 `INTERRUPT_CAST` |
  | 21737 | Periodic Knock Away | 114 `ATTACK_ME` |
  | 23333 | Warsong Flag | 85 `SUMMON_PLAYER` |
  | 23335 | Silverwing Flag | 85 `SUMMON_PLAYER` |
  | 24937 | Using Control Console | 85 `SUMMON_PLAYER` |
  | 26602 | Immune Effect: Taunt & AttackMe | 114 `ATTACK_ME` |
  | 28350 | Veil of Darkness | 10 `HEAL`, 67 `HEAL_MAX_HEALTH` |
  | 29519 | Silithyst | 85 `SUMMON_PLAYER` |

  **0 held** by any character (`character_spell`) — these are flag/objective auras and boss
  taunt-immunity. Low reach sets priority, never existence.
- **Resolution: FIXED (the immunity half; the purge half is scoped below and needs files outside
  this dispatch).** `m_spellImmune[IMMUNITY_EFFECT]` is derived from the holder's own aura-37
  modifiers rather than cached, exactly like the aura-77 and aura-38 siblings beside it:
  `aura_effect_immune` at `crates/world-core/src/world/spell_math.rs:611`, OR'd into
  `effect_immune_mask` at `crates/world-core/src/world/spell_math.rs:922` — which is the port's
  `Unit::IsImmuneToSpellEffect`, reached from `MapState::spell_effect_immunity_mask`
  (`crates/world-core/src/world.rs:58729`). The comparison is against `spell.effect[index]`, the
  raw `SpellEffects` id, matching upstream's `itr.type == spellInfo->Effect[index]`.
  The `SPELL_ATTR_NO_IMMUNITIES` early-out that guards the whole function upstream is already
  implemented one level up, in `spell_effect_immunity_mask`.
  Upstream applies **no** "id 0 is never immune" guard on this arm (unlike the mechanic and state
  arms, whose `if (uint32 x = ...)` guards are explicit); the port matches that, and it is safe
  because the caller's live-effect mask only offers slots whose `Effect` is non-zero.
  Test: `spell_math.rs:2472 an_effect_immunity_aura_drops_the_slot_carrying_that_effect`.

  Fail-first transcript (before the fix):
  ```
  FAIL [ 0.003s] world-core world::spell_math::tests::an_effect_immunity_aura_drops_the_slot_carrying_that_effect
  panicked at crates/world-core/src/world/spell_math.rs:2427:9:
  assertion `left == right` failed: aura 37 misc 85 must drop the SUMMON_PLAYER slot and leave the rest
    left: 3
   right: 2
  ```
  After the fix:
  ```
  PASS [ 0.003s] (2/2) world-core world::spell_math::tests::an_effect_immunity_aura_drops_the_slot_carrying_that_effect
  Summary [ 0.279s] 1056 tests run: 1056 passed, 11 skipped   (cargo nextest run -p world-core)
  ```
- **Resolution (the purge half): FIXED 2026-08-01**, with `world.rs` in hand. Three pieces:
  1. `AuraBook::interrupted_except` (`crates/world-core/src/auras.rs:723`) — the `except` overload of
     `Unit::RemoveAurasWithInterruptFlags`; `interrupted` is now `interrupted_except(unit, mask, 0)`
     (spell id `0` names no live aura, so every existing caller is unchanged).
  2. `aura_state::interrupt_auras_except` (`crates/world-core/src/world/aura_state.rs:1382`) — the
     same split at the full-cleanup layer; `interrupt_auras` delegates with `except = 0`.
  3. A new `AURA_EFFECT_IMMUNITY` arm in `MapState::aura_side_effects`
     (`crates/world-core/src/world.rs:56425`), beside the `AURA_SCHOOL_IMMUNITY` one, gated
     `apply && spells::is_positive_effect_index(spell, slot)` and passing `spell.id` as the
     exception — `Aura::IsPositive()` is the PER-EFFECT `IsPositiveAuraEffect`, not the holder-level
     AND, so the per-slot helper is the right one.

  Constants checked by number, not name: `SPELL_AURA_EFFECT_IMMUNITY = 37`
  (SpellAuraDefines.h:172), `AURA_INTERRUPT_FLAG_INVULNERABILITY_BUFF_CANCELS = 0x00200000`
  (SpellDefines.h:383). The four carriers' `aurainterruptflags = 3801088` decomposes as
  `0x200000 | 0x100000 | 0x080000 | 0x020000` = INVULNERABILITY_BUFF_CANCELS | STEALTH_INVIS_CANCELS
  | LEAVE_WORLD | MOUNTING — the LEAVE_WORLD bit is why `is_save_to_db_holder` never persists them,
  which is why the login-restore aura path (`world.rs:40891`, also a call site of
  `aura_side_effects`) needs nothing extra for them.

  Fail-first transcript — `interrupted_except` written with the exception IGNORED
  (`aura.interrupt_flags & mask != 0 && except == except`), which is what `interrupted` did:
  ```
  thread 'auras::tests::an_interrupt_purge_can_spare_the_aura_that_triggered_it'
  panicked at crates/world-core/src/auras.rs:1518:9:
  assertion `left == right` failed
    left: [23333, 23335]
   right: [23335]
       Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1127 skipped
  ```
  (the Warsong flag purging itself the instant it applied — exactly the failure the `except`
  argument exists to prevent). After restoring `aura.spell != except`:
  ```
          PASS [   0.002s] (1/1) world-core auras::tests::an_interrupt_purge_can_spare_the_aura_that_triggered_it
  ```
  Test: `auras.rs:1494 an_interrupt_purge_can_spare_the_aura_that_triggered_it`.

- **Superseded — the original "still missing" note, kept for the record.**
  Upstream's handler has a second statement:
  ```cpp
  void Aura::HandleAuraModEffectImmunity(bool apply, bool /*Real*/)
  {
      Unit* target = GetTarget();
      target->ApplySpellImmune(this, IMMUNITY_EFFECT, m_modifier.m_miscvalue, apply);
      if (apply && IsPositive())
          target->RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_INVULNERABILITY_BUFF_CANCELS, GetHolder());
  }
  ```
  (`classic/src/game/Spells/SpellAuras.cpp:2962-2970`; the flag is `0x00200000`,
  `classic/src/game/Spells/SpellDefines.h:383`.) Measured: exactly four 1.12 spells carry that
  interrupt flag — 21546 Ryson's All Seeing Eye, 23333 Warsong Flag, 23335 Silverwing Flag,
  29519 Silithyst (`aurainterruptflags = 3801088`), i.e. picking up one flag drops the other.
  Note the `except = GetHolder()` argument is load-bearing: all four are themselves aura-37
  carriers, so without the exclusion the aura would purge itself the instant it applied.

  This cannot land in `spell_math.rs` — it is an apply-time side effect. Exact patch required, for
  the orchestrator to apply serially:

  1. `crates/world-core/src/auras.rs` — `AuraBook::interrupted` (`:716`) currently has no
     exclusion. Add the sibling upstream has (`Unit::RemoveAurasWithInterruptFlags(uint32,
     SpellAuraHolder* except)`, `classic/src/game/Entities/Unit.cpp:5239`):
     ```rust
     /// Like [`AuraBook::interrupted`], but never removes the aura applied by `except` — the
     /// caller is *inside* that aura's apply, and upstream passes `GetHolder()` so a flag aura
     /// whose own `AuraInterruptFlags` carry the purged bit does not purge itself.
     ///
     /// upstream: classic/src/game/Entities/Unit.cpp
     /// `Unit::RemoveAurasWithInterruptFlags(uint32 flags, SpellAuraHolder* except)`
     pub fn interrupted_except(
         &mut self,
         unit: ObjectGuid,
         mask: u32,
         except: u32,
     ) -> Vec<ActiveAura> { /* body of `interrupted`, with the predicate
         `aura.interrupt_flags & mask != 0 && aura.spell != except` */ }
     ```
     (`interrupted` becomes `self.interrupted_except(unit, mask, 0)`; spell id `0` is never a
     live aura, so the existing callers are unchanged in behaviour.)
  2. `crates/world-core/src/world/aura_state.rs` — beside `interrupt_auras` (`:1186`):
     ```rust
     /// Drops the auras on `unit` that `mask` interrupts, except the one `except` applied.
     /// upstream: `Unit::RemoveAurasWithInterruptFlags(flags, except)`.
     pub(crate) fn interrupt_auras_except(
         world: &mut MapState,
         unit: ObjectGuid,
         mask: u32,
         except: u32,
     ) { /* body of `interrupt_auras`, calling `interrupted_except(unit, mask, except)` */ }
     ```
     and `interrupt_auras` delegates with `except = 0`.
  3. `crates/world-core/src/world.rs` — a new arm in `MapState::aura_side_effects`
     (`:55596`'s `match kind`), beside the existing `AURA_SCHOOL_IMMUNITY => …` arm (`:55897`):
     ```rust
     AURA_EFFECT_IMMUNITY => {
         // A positive effect-immunity buff cancels the "invulnerability cancels" auras —
         // in 1.12 the WSG/Silithyst flag auras, so a flag carrier drops the other flag.
         // The applying aura itself is excluded: all four carriers carry the flag.
         // upstream: classic/src/game/Spells/SpellAuras.cpp
         // `Aura::HandleAuraModEffectImmunity` (the `if (apply && IsPositive())` half).
         if apply && spells::is_positive_effect_index(spell, slot) {
             aura_state::interrupt_auras_except(
                 self,
                 holder,
                 INVULNERABILITY_BUFF_CANCELS,
                 spell.id,
             );
         }
     }
     ```
     with two file-local consts beside `AURA_SCHOOL_IMMUNITY` (`:55588`):
     ```rust
     /// `SPELL_AURA_EFFECT_IMMUNITY`. upstream: SpellAuraDefines.h.
     const AURA_EFFECT_IMMUNITY: u32 = 37;
     /// `AURA_INTERRUPT_FLAG_INVULNERABILITY_BUFF_CANCELS`. upstream: SpellDefines.h:383.
     const INVULNERABILITY_BUFF_CANCELS: u32 = 0x0020_0000;
     ```
  Note while doing so — now filed as **F60** below and FIXED: the **same purge is also missing on
  aura 39**
  (`Aura::HandleAuraModSchoolImmunity`, `SpellAuras.cpp:2997-2999` — unconditional on
  `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT`, no `except`), which is the far more reachable half
  ("you drop the flag when you bubble"). `handle_school_immunity_side_effects`
  (`crates/world-core/src/world.rs:55929`) does not do it. That belongs to the aura-39 finding,
  not to F29, but it wants the same helper.

## F30: aura 104 `SPELL_AURA_WATER_WALK` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraWaterWalk`).
- Rust: the aura is only named in the shapeshift purge list (world.rs:55656); no apply path sends the water-walk move flag to a player (the only water-walk setters are the GM command and a summon script)
- Difference: the aura applies but its effect never happens; example spell 546 Water Walking.
- Reachability: 3 reachable of 6 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraWaterWalk`'s holder-side behaviour.
- **Resolution: FIXED** (landed as one pass with F42 — see that finding's Resolution for the
  shared transcript, since splitting them produces a wrong intermediate). The `AURA_WATER_WALK`
  arm of `aura_side_effects` (`crates/world-core/src/world.rs:56361-56369`) is upstream's
  one-liner `GetTarget()->SetWaterWalk(apply)`, over the new `MapState::set_water_walk`
  (`world.rs:34483-34512`).
  Aura id checked BY NUMBER against the handler table (`SpellAuras.cpp:165`, row **104**), not by
  name. Live-DB reachability 2026-08-01: the six carriers are 546 Water Walking (**115**
  characters know it), 1706 Levitate (**190**), 10665 Water Walk, 11319 Water Walking, 24927
  Hallow's End Candy and 27986 Levitate.
- **Suspected upstream bug (replicated).** `HandleAuraWaterWalk` calls `SetWaterWalk(apply)`
  unconditionally, while `HandleAuraGhost` guards its own toggle with
  `!HasAuraType(SPELL_AURA_WATER_WALK)`. So a ghost who is also under Water Walking **sinks the
  moment the Water Walking buff expires** — aura 104's removal clears a state aura 95 still wants.
  The port reproduces this bug-for-bug (the comment at `world.rs:56362-56367` says so). Not fixed
  here; intentional divergence is a human decision.
- Resolution: no longer reproduced. When Water Walking fades, the unit lands only if no other
  water-walk aura and no ghost aura is left, so a ghost no longer sinks. Upstream bug filed as U139
  in `docs/porting/UPSTREAM_BUGS.md`; fixed in 497e445a.

## F31: aura 144 `SPELL_AURA_SAFE_FALL` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraSafeFall`).
- Rust: reduced fall distance; world.rs:59061 says so in-line: "Safe Fall (144) height reduction is not modeled"
- Difference: the aura applies but its effect never happens; example spell 1860 Safe Fall.
- Reachability: 3 reachable of 5 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraSafeFall`'s holder-side behaviour.

Verdict (W5, 2026-08-02): premise CONFIRMED, reachability corrected UPWARD, **NOT LANDED — blocked on
file ownership.** Live `vanilla.character_spell` holds **226 rows of 1860 `Safe Fall`** and **62 of
20719 `Feline Grace`**, both aura 144 with `effectbasepoints` 16 / `effectbasedice` 1 = 17 yd. The
fold is `GetTotalAuraModifier` (a SUM), not a maximum, so a rogue with both would get 34.

The fix cannot be written inside the owning file set. `Player::HandleFall`
(`classic/src/game/Entities/Player.cpp:19737-19777`) gates on the RAW `z_diff >= 14.57f` and then
computes `damageperc = 0.018f * (z_diff - safe_fall) - 0.2426f`, so the 14.57 entry gate and the
curve take DIFFERENT arguments. The port's `fall_damage`
(`crates/world-core/src/world/combat_math.rs:390-401`) conflates the two: it applies
`if z_diff < 14.57 { return 0 }` to the same value it feeds the curve. Passing `z_diff - safe_fall`
from `handle_fall` (`world.rs`) would therefore be wrong in the band where the reduced height lands
in `[13.4778, 14.57)` — upstream deals up to ~2% of max health there (78 damage on a 4000 HP rogue at
a raw 31.5 yd drop with Safe Fall), the port would deal 0. **`crates/world-core/src/world/combat_math.rs`
is needed**: either `fall_damage` gains a `safe_fall: i32` parameter, or its floor check moves out to
`handle_fall` so the helper becomes the pure curve. Nothing was half-applied — `handle_fall` is
untouched.

Verdict (W6, 2026-08-02): **LANDED.** `fall_damage` gained the `safe_fall: i32` parameter
(`crates/world-core/src/world/combat_math.rs`), keeping the `14.57` gate on the RAW `z_diff` and
feeding the curve `z_diff - safe_fall`, exactly as `Player::HandleFall` (:19745 vs :19752) does with
its two different arguments. `handle_fall` (`crates/world-core/src/world.rs`) folds the reduction
with `AuraBook::modifier_total(guid, AURA_SAFE_FALL, 0)` — a SUM, matching `GetTotalAuraModifier`;
the `misc == 0` filter is safe because all five aura-144 rows in `vanilla.spell_template`
(1860, 18443, 20719, 23409, 24350) carry `effectmiscvalue1 = 0`, verified against the live schema.
The in-line "Safe Fall (144) height reduction is not modeled" comment is gone.

RED before the change: `world::tests::safe_fall_reduces_only_the_damage_curves_height_not_the_entry_gate`
failed `left: 1297, right: 73` — the unbuffed number where the reduced one belongs. Also pinned by
`world::combat_math::tests::safe_fall_shortens_the_curve_without_lowering_the_entry_gate`, which
covers the band the naive fix would have broken (31.5 yd raw, 17 yd reduction: the curve runs on
14.5, which is BELOW the 14.57 gate, and still yields 73 on 4000 HP) plus the negative-reduction case
proving the gate never moved.
- Resolution: FIXED — `fall_damage` (`world/combat_math.rs`) gained `safe_fall: i32`, keeping the RAW
  `z_diff` on upstream's `14.57` entry gate while the `0.018 * z_diff - 0.2426` curve takes
  `z_diff - safe_fall`, exactly as `Player::HandleFall` feeds them (`Player.cpp:19745`, `:19752`).
  Passing a pre-subtracted value to both would have dealt 0 where upstream deals ~2% of max health.
  The fold is `GetTotalAuraModifier` — a SUM, not a max. The `misc == 0` filter was verified safe
  against the live schema: all five aura-144 rows (1860, 18443, 20719, 23409, 24350) carry
  `effectmiscvalue1 = 0`. Measured 288 characters.
  RED: `the curve sees 31.5-17 while the 14.57 gate still sees the raw 31.5 / left: 1297 / right: 73`.

## F32: aura 35 `SPELL_AURA_MOD_INCREASE_ENERGY` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModIncreaseEnergy`).
- Rust: flat +max-power aura; the max-power computation reads no aura
- Difference: the aura applies but its effect never happens; example spell 14983 Vigor.
- Reachability: 2 reachable of 22 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModIncreaseEnergy`'s holder-side behaviour.
- Status 2026-08-03: **PARTIAL, not fixed -- escalating; the finding's own example spell still does nothing.** The aura number and handler row are correct (`AuraHandler[35] = &Aura::HandleAuraModIncreaseEnergy`) and `max_power_flat` (`const MOD_INCREASE_ENERGY: u32 = 35`, `crates/world-core/src/world/spell_math.rs:856`) reads the aura's misc value as the `Powers` index correctly. But it has exactly ONE call site -- `MapState::recompute_max_vitals` at `crates/world-core/src/world.rs:28648` -- and it is passed `POWER_MANA` (0) only; that function's `new_max_power` returns `player.max_power` unchanged for every non-mana class (`world.rs:28673-28675`), and energy max is a hardcoded `100` set at load (`crates/world-core/src/entities/player/load.rs:124`). Measured 2026-08-03 against the live `vanilla` schema: of the 22 aura-35 carriers, two key `effectmiscvalue1 = 3` (`POWER_ENERGY`) -- **Vigor 14983**, this finding's own example, `+10` max energy, held by **30** characters in `vanilla.character_spell`, and its twin 21975 -- and neither reaches any pool. The mana carriers (Mental Acuity 4263-4270, the Minor/Lesser/Greater/Superior Mana enchant line, Distilled Wisdom 17627) are correct. The closing commit `c368f5d1` states the limit in its own body -- "aura 35 is folded for POWER_MANA only, because `recompute_max_vitals` never recomputes energy or rage max -- Vigor still does nothing for 30 characters" -- so the `FIXED` ledger row overstates. `max_health_and_power_auras_fill_their_stat_slots` passes (green 2026-08-03) but asserts only the helper's arithmetic (`max_power_flat(&vigor, ENERGY) == 10`), never that a rogue's max energy moves.
- Resolution: FIXED — `recompute_max_vitals` keys the aura reads on the unit's OWN pool
  (`power_type_id(power_kind(class))`) instead of a hardcoded `POWER_MANA`, and computes the pool
  from upstream's `create_power` base per kind rather than returning `player.max_power` unchanged for
  every non-mana class.
  Settled by number, and it is the whole finding: `Unit::GetCreatePowers` gives every PLAYER a
  non-zero rage and energy pool regardless of class — `IsPlayer() ? POWER_RAGE_DEFAULT : 0` and
  `... POWER_ENERGY_DEFAULT` (`Unit.cpp:9704`/`:9706`), with **no class test** — and
  `Player::UpdateAllStats` loops every power (`StatSystem.cpp:657`). Only mana takes the intellect
  derivation and the gear flat, which is upstream's `power == POWER_MANA && create_power > 0` gate.
  **The fix belongs at the caller, not in `max_power_flat`.** That helper reads
  `effectmiscvalue` as the `Powers` index and is already correct; changing it would break the mana
  path. Left untouched, as was `max_power_pct` — measured: all 19 aura-132 carriers have
  `effectmiscvalue = 0`, so re-keying it is a no-op for mana and yields 1.0 elsewhere.
  **A second defect the finding never mentions was fixed with it, and without it the first is
  invisible.** `max_vitals_update` hardcoded `unit_maxpower1`/`unit_power1`, so a rage or energy
  change was computed server-side and then written to the MANA word, where no client reads it — while
  `power_update` and `level_up_update` sixty lines away already select the slot by `power_kind`. That
  is the "two paths compute the same quantity" shape again; `max_vitals_update` now selects the slot
  the same way, and `broadcast_player_max_vitals` carries the kind. `clamp_vitals_to_max` broadcast
  for mana classes only despite clamping every class, and is fixed for free by the same change.
  Reach re-measured: Vigor (14983) is held by **30 characters** against **3,727 rogues** on a
  hardcoded 100 energy, and 4,510 warriors sit on a hardcoded 1000 rage — those two see no change
  today (no aura-35 carrier targets rage) but are now derived rather than frozen.
  Pinned by `a_max_energy_aura_reaches_a_rogues_energy_pool`. `Player::test_dummy` is a class-1
  warrior with `max_power: 0`, so both `class` and `max_power` must be set or the test either probes
  the wrong pool or cannot distinguish "energy base applied" from "the field was already 0" — both
  are set and documented at the fixture. Mutation-checked: hardcoding the index back to `POWER_MANA`
  fails exactly one of world-core's 1,643 tests. 4120 workspace tests, clippy clean.

## F33: aura 73 `SPELL_AURA_MOD_POWER_COST_SCHOOL` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleModPowerCost`).
- Rust: flat per-school spell-cost reduction; same site
- Difference: the aura applies but its effect never happens; example spell 15646 Burst of Knowledge.
- Reachability: 2 reachable of 20 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleModPowerCost`'s holder-side behaviour.
- Resolution: FIXED, atomically with `#F40` — the two compose and cannot be split, because upstream
  applies the flat aura-73 modifier and the aura-72 multiplier on either side of `SPELLMOD_COST`.
  Aura ids checked by number against the handler table rather than by name: `SpellAuras.cpp:133` is 72
  `HandleModPowerCostPCT`, `:134` is 73 `HandleModPowerCost`.
  `power_cost` now takes the caster's aura book and adds `modifier_total_masked(guid, 73, 1 << school)`,
  kept in i64 and clamped once at the return so the sign survives the flat term.
  Reachability re-measured: 20 carrier spells, 0 in `character_spell` — they arrive via items
  (`item_template` 940 Robes of Insight -> 18820, 11832 Burst of Knowledge -> 15646).
  Pinned by `a_flat_school_cost_aura_moves_the_base_price`,
  `a_flat_cost_aura_for_another_school_leaves_the_price_alone` and
  `the_power_cost_aura_ids_match_the_upstream_handler_table`, all seen RED first.

## F34: aura 129 `SPELL_AURA_MOD_SPEED_ALWAYS` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModIncreaseSpeed`).
- Rust: the always-applies speed boost (ignores the mounted/unmounted split); run_speed_rate reads only 31
- Difference: the aura applies but its effect never happens; example spell 1557 Full Speed.
- Reachability: 2 reachable of 5 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModIncreaseSpeed`'s holder-side behaviour.

Verdict (W5, 2026-08-02): premise CONFIRMED, with live ported-raid consumers. **1557 `Full Speed`**
(aura 129, `effectbasepoints` 299 + dice 1 = **+300**) is cast by Buru the Gorger at
`crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:485` and `:512` and removed at `:431`; **1906
`Debilitating Charge`** carries aura 129 at **-60** in effect slot 3. Zero player carriers, so the
whole reachable surface is creature-side.

Implemented as the `stack` arm of `move_speed_rate`, and it is a `GetTotalAuraMultiplier` —
a MULTIPLICATIVE product of `(100 + amount) / 100` — unlike every other arm in the function, which
take a maximum. Buru therefore runs at 4.0x, and a Buru also carrying 1906 at 4.0 x 0.4. Pinned by
`world::tests::full_speed_multiplies_the_run_rate_and_a_negative_one_divides_it`.
- Resolution: FIXED. 0 player carriers but live ported raid content: Buru the Gorger 15370 casts
  `Full Speed` 1557 at +300% (`crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:485,512`), and Vekniss
  Soldier 15229 casts `Debilitating Charge` 1906 at -60% in slot 3.
  `run_speed_rate` became `move_speed_rate(holder, MoveType)`, a faithful port of `Unit::UpdateSpeed`
  (`Unit.cpp:8661-8752`), plus `swim_speed_rate`, `refresh_swim_speed`, a widened `aura_side_effects`
  refresh set, and `live_speeds` carrying the swim slot. Seven findings, one function cluster, one edit.
  Constants asserted as literals: `speed_aura_kinds(Run,false) == (31, Some(129), Some(171))`,
  `(Run,true) == (32, Some(130), Some(172))`, `(Swim,_) == (58, None, None)`; `MoveType::Run.base_speed()
  == 7.0 == update::PLAYER_SPEEDS.run` and `Swim == 4.722_222`, cross-checked against the create block
  so the two copies cannot drift. `UnitMoveType` indices documented on the enum.
  `IsMounted()` moved to upstream's `!!GetMountID()` (`active_mount_display(holder) != 0`), which fixes
  the 9 aura-78 spells carrying no aura 32. Regression risk measured first: all 126 aura-78 spells
  resolve to a `creature_template` with `displayid1 != 0`, so no mount can lose its boost.
  Evidence is mutation-checked rather than asserted — each arm was deleted from green code, the crate
  re-run, and the arm restored; every mutation left exactly its own tests failing.
- RED (mutation M2, dropping aura 129): `full_speed_multiplies_the_run_rate_and_a_negative_one_divides_it`
  fails — "Full Speed is +300%, i.e. a 4x rate".

## F35: aura 93 `SPELL_AURA_MOD_UNATTACKABLE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleModUnattackable`).
- Rust: `UNIT_FLAG_NON_ATTACKABLE`/target drop (Divine Intervention, Phase Shift); no reference anywhere
- Difference: the aura applies but its effect never happens; example spell 4511 Phase Shift.
- Reachability: 2 reachable of 3 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleModUnattackable`'s holder-side behaviour.

Verdict (W6, 2026-08-02): premise CONFIRMED but its **detail REFUTED — and the fix-as-filed would
have been a bug.** The dispatch line above says "sets `UNIT_FLAG_NON_ATTACKABLE`". It does not.
`Aura::HandleModUnattackable` (SpellAuras.cpp:4454-4460) writes **`UNIT_FLAG_UNTARGETABLE`**
(`0x0001_0000`, Unit.h:482) and, on a REAL apply only, calls `CombatStop()`. `UNIT_FLAG_NON_ATTACKABLE`
is a different bit and is never touched by this handler. Checked by number against Unit.h.

**LANDED** as an `aura_side_effects` arm (`crates/world-core/src/world.rs`) using the existing
`set_unit_flag_bit` read-modify-write (so a player's `UNIT_FLAG_PLAYER_CONTROLLED` / `IN_COMBAT`
survive the publish) plus `combat_stop(holder)` on apply. No removal-side combat change: upstream's
`CombatStop` is inside `if (Real && Apply)`.

The flag needed no new consumer: `MapState::can_attack`'s `NO_ATTACK_MASK` already rejects
`0x0001_0000`, so a Divine-Intervened paladin becomes unattackable through the one gate every attack
and harmful cast passes.

RED before the change: `world::tests::divine_intervention_makes_the_holder_untargetable_and_ends_its_combat`
failed `left: 0, right: 65536`.
- Resolution: FIXED — **and the finding's stated detail was REFUTED; implementing it as filed would
  have been a bug.** The report says it "sets `UNIT_FLAG_NON_ATTACKABLE`". It does not:
  `Aura::HandleModUnattackable` is `if (Real && Apply) CombatStop();` then
  `ApplyModFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_UNTARGETABLE, Apply)` — and `UNIT_FLAG_UNTARGETABLE` is
  `0x0001_0000` (`Unit.h:482`), a different bit. `can_attack`'s `NO_ATTACK_MASK` already rejects it, so
  no new consumer was needed. Measured 66 characters (Divine Intervention 19752 -> 19753).
  RED: `left: 0, right: 65536`.
- Bot hazard, REAL and not closable from this batch's files: `bot_can_attack`
  (`world/map_data_reads.rs:1807`) tests alive + `!is_friendly` only and never reads `unit_flags`, so
  `threat.rs:202`'s `if !ctx.interface.can_attack(focus)` will NOT clear focus on a Divine-Intervened
  target and a bot can keep re-selecting it while every server-side attack and cast is refused.
  Two mitigations: the `combat_stop(holder)` on apply ends every attacker's swing, and creature
  templates can already carry `0x0001_0000`, so this gap PRE-EXISTS — this change widens it rather than
  creating it. The fix belongs in `bot_can_attack`; filed separately.

## F36: aura 172 `SPELL_AURA_MOD_MOUNTED_SPEED_NOT_STACK` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModIncreaseMountedSpeed`).
- Rust: non-stacking mounted boost (Pursuit of Justice); run_speed_rate reads only 32
- Difference: the aura applies but its effect never happens; example spell 26022 Pursuit of Justice.
- Reachability: 2 reachable of 3 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModIncreaseMountedSpeed`'s holder-side behaviour.

Verdict (W5, 2026-08-02): premise CONFIRMED. Live `vanilla.character_spell` holds **11 rows of 26022
and 9 of 26023** (Pursuit of Justice ranks 1/2 = 20 paladins). Both carry aura 31 AND aura 172 with
the same amount (`effectbasepoints` 3/7 + dice 1 = +4 / +8), so the talent gives the boost on foot
through 31 and mounted through 172.

Implemented as the `non_stack` arm of `move_speed_rate`. It is a `GetMaxPositiveAuraModifier` folded
as `(100 + amount) / 100`, and it is weighed against the 130 stacking arm by **MAX, not by product or
sum** — a paladin wearing Mithril Spurs (130 +4) gets 1.08, not 1.1232 and not 1.12. Pinned by
`world::tests::pursuit_of_justice_multiplies_the_mount_speed_and_never_implies_a_mount` and
`world::tests::mithril_spurs_and_pursuit_of_justice_do_not_add_up`.

One correction to the plan this was dispatched with, and one deliberate improvement:
- The old `run_speed_rate` derived `IsMounted()` from "holds an aura-32", which was ALREADY correct
  for an unmounted Pursuit of Justice paladin (he holds 172, not 32) — the feared "172 implies
  mounted" bug did not exist. Mutation-checked: restoring the old rule breaks no test.
- `IsMounted()` is now upstream's own `!!GetMountID()`, i.e. `active_mount_display(holder) != 0`,
  which additionally handles the **9** aura-78 spells that carry no aura 32. Regression risk
  measured: all **126** aura-78 spells resolve to a `creature_template` row with `displayid1 != 0`,
  so no mount can lose its boost to an unresolved display. This seam is NOT covered by a harness
  test — `NpcStore::creature_displays` is private to `crates/world-core/src/npc.rs` with no test
  setter, so the harness cannot make `IsMounted()` true; the mounted arithmetic is pinned through the
  pure `aura_speed_rate` / `speed_aura_kinds` seams instead.
- Resolution: FIXED. Measured 20 characters (Pursuit of Justice 26022 = 11, 26023 = 9); both carry
  aura 31 AND 172 at the same amount.
  `run_speed_rate` became `move_speed_rate(holder, MoveType)`, a faithful port of `Unit::UpdateSpeed`
  (`Unit.cpp:8661-8752`), plus `swim_speed_rate`, `refresh_swim_speed`, a widened `aura_side_effects`
  refresh set, and `live_speeds` carrying the swim slot. Seven findings, one function cluster, one edit.
  Constants asserted as literals: `speed_aura_kinds(Run,false) == (31, Some(129), Some(171))`,
  `(Run,true) == (32, Some(130), Some(172))`, `(Swim,_) == (58, None, None)`; `MoveType::Run.base_speed()
  == 7.0 == update::PLAYER_SPEEDS.run` and `Swim == 4.722_222`, cross-checked against the create block
  so the two copies cannot drift. `UnitMoveType` indices documented on the enum.
  `IsMounted()` moved to upstream's `!!GetMountID()` (`active_mount_display(holder) != 0`), which fixes
  the 9 aura-78 spells carrying no aura 32. Regression risk measured first: all 126 aura-78 spells
  resolve to a `creature_template` with `displayid1 != 0`, so no mount can lose its boost.
  Evidence is mutation-checked rather than asserted — each arm was deleted from green code, the crate
  re-run, and the arm restored; every mutation left exactly its own tests failing.
- RED (mutation M5, replacing the non-stacking `max` with a product):
  `mithril_spurs_and_pursuit_of_justice_do_not_add_up` and
  `the_on_foot_non_stacking_boost_takes_the_maximum_of_its_carriers` both fail — "the stacking and
  non-stacking mounted bonuses take a maximum, never a sum". That MAX-not-sum rule is the whole point
  of the NOT_STACK aura family.
- A premise of the dispatch was REFUTED and is recorded rather than buried: the old "mounted = holds an
  aura-32" rule was expected to misfire on Pursuit of Justice. It does not — PoJ carries 172, not 32.
  Mutation-checked: restoring the old rule breaks no test.

## F37: aura 185 `SPELL_AURA_MOD_ATTACKER_RANGED_HIT_CHANCE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::CalculateEffectiveMissChance)`).
- Rust: attacker's ranged hit chance against the holder; unreferenced
- Difference: the aura applies but its effect never happens; example spell 30894 Heightened Senses.
- Reachability: 2 reachable of 3 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::CalculateEffectiveMissChance)`'s holder-side behaviour.
- Resolution: aura 185 was unreferenced. `attacker_chance_riders` (`crates/world-core/src/world/combat_math.rs:178`) declares `const ATTACKER_RANGED_HIT: u32 = 185` -- `AuraHandler[185]`'s `HandleNoImmediateEffect ... implemented in Unit::CalculateEffectiveMissChance` -- and returns it as the `hit` half when `ranged`; it is filled live in `MapState::melee_side` (`crates/world-core/src/world.rs:65579`) into `MeleeSide::attacker_hit` and consumed at `crates/world-core/src/combat.rs:433` (`miss -= side.attacker_hit`), matching upstream's `chance -= victim->GetTotalAuraModifier(ranged ? SPELL_AURA_MOD_ATTACKER_RANGED_HIT_CHANCE : SPELL_AURA_MOD_ATTACKER_MELEE_HIT_CHANCE)`. The ranged branch is reachable: `melee_side(caster, target, spells::is_ranged(spell))` serves Auto Shot / Aimed Shot / wand Shoot. Heightened Senses 30894/30895 are the carriers. Pinned by `victim_auras_shift_the_attackers_crit_and_hit` (`crates/world-core/src/world/combat_math.rs`, green 2026-08-03).

## F38: aura 187 `SPELL_AURA_MOD_ATTACKER_MELEE_CRIT_CHANCE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::CalculateEffectiveCritChance)`).
- Rust: attacker's melee crit chance against the holder; unreferenced
- Difference: the aura applies but its effect never happens; example spell 30892 Sleight of Hand.
- Reachability: 2 reachable of 2 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::CalculateEffectiveCritChance)`'s holder-side behaviour.
- Resolution: aura 187 was unreferenced. `attacker_chance_riders` (`crates/world-core/src/world/combat_math.rs:178`) declares `const ATTACKER_MELEE_CRIT: u32 = 187` -- `AuraHandler[187]`'s `HandleNoImmediateEffect ... implemented in Unit::CalculateEffectiveCritChance` -- and returns it as the `crit` half when NOT `ranged`; it is filled live in `MapState::melee_side` (`crates/world-core/src/world.rs:65579`) into `MeleeSide::crit_taken` and added at `crates/world-core/src/combat.rs:548` (`chance += side.crit_taken`), which sits AFTER the attacker's own-chance bail -- exactly where upstream's `Unit::GetCritTakenChance` is folded by `CalculateEffectiveCritChance`, and why it rides a separate field from `crit_chance`. Sleight of Hand 30892/30893 are the carriers. Pinned by `victim_auras_shift_the_attackers_crit_and_hit` (green 2026-08-03).

## F39: aura 188 `SPELL_AURA_MOD_ATTACKER_RANGED_CRIT_CHANCE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::CalculateEffectiveCritChance)`).
- Rust: attacker's ranged crit chance against the holder; unreferenced
- Difference: the aura applies but its effect never happens; example spell 30892 Sleight of Hand.
- Reachability: 2 reachable of 2 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::CalculateEffectiveCritChance)`'s holder-side behaviour.
- Resolution: aura 188 was unreferenced. `attacker_chance_riders` (`crates/world-core/src/world/combat_math.rs:178`) declares `const ATTACKER_RANGED_CRIT: u32 = 188` -- `AuraHandler[188]`'s `HandleNoImmediateEffect ... implemented in Unit::CalculateEffectiveCritChance` -- and returns it as the `crit` half when `ranged`, so the melee (187) and ranged (188) sets never mix; it is wired through `MapState::melee_side` (`crates/world-core/src/world.rs:65579`) into `MeleeSide::crit_taken` and added at `crates/world-core/src/combat.rs:548`, matching upstream's `dmgClass` switch inside `Unit::GetCritTakenChance`. Pinned by `victim_auras_shift_the_attackers_crit_and_hit` (green 2026-08-03), which asserts the ranged/melee split by aura id.

## F40: aura 72 `SPELL_AURA_MOD_POWER_COST_SCHOOL_PCT` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleModPowerCostPCT`).
- Rust: percent spell-cost reduction; spells::power_cost (spells.rs:2136) applies no aura
- Difference: the aura applies but its effect never happens; example spell 23734 Nature Aligned.
- Reachability: 1 reachable of 5 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleModPowerCostPCT`'s holder-side behaviour.
- Resolution: FIXED, atomically with `#F33` — see that resolution for the shared reasoning.
  New `power_cost_multiplied(cost, player, spell, auras)` applies `cost * (1 + sum(amount)/100)`,
  truncated and floored at 0. The amounts are SUMMED, not multiplied pairwise, because upstream
  accumulates them into one float field via `ApplyModSignedFloatValue` and then reads
  `UNIT_FIELD_POWER_COST_MULTIPLIER + school` once (`Spell.cpp:6325-6383`).
  The three terms are deliberately kept as separate functions rather than folded into one, because
  `SPELLMOD_COST` sits BETWEEN them upstream and vanilla has ~40 flat cost mods (aura 107 misc 14 —
  Improved Sinister Strike -5, Improved Thunder Clap -4, Improved Execute -50). Folding would compute
  `(base + flat) * pct - spellmod` instead of `(base + flat - spellmod) * pct`, charging a cursed
  rogue 85 energy instead of 80. `the_flat_cost_aura_and_the_spellmod_both_land_before_the_percent_one`
  pins that ordering.
  Reachability: 5 carriers, and 19703 Lucifron's Curse is live Molten Core content already dispatched
  at `crates/content/src/lib.rs:351` — school 5, misc 127 (all schools), amount +100. Pinned by
  `lucifrons_curse_doubles_the_power_cost`, seen RED first.

## F41: aura 130 `SPELL_AURA_MOD_MOUNTED_SPEED_ALWAYS` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModIncreaseMountedSpeed`).
- Rust: always-applies mounted boost; run_speed_rate reads only 32
- Difference: the aura applies but its effect never happens; example spell 13587 Mount Speed.
- Reachability: 1 reachable of 4 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModIncreaseMountedSpeed`'s holder-side behaviour.

Verdict (W5, 2026-08-02): premise CONFIRMED. **7215 `Mithril Spurs`** (the enchant) carries aura 130
with `effectbasepoints` 3 + dice 1 = **+4**; 0 player carriers in `character_aura` today, so this is
item-reachable only. Implemented as the mounted `stack` arm of `move_speed_rate` — a
`GetTotalAuraMultiplier` product, weighed against the 172 non-stacking arm by MAX. Pinned by
`world::tests::mithril_spurs_and_pursuit_of_justice_do_not_add_up`, which also pins the reverse
direction (a stacking bonus larger than the non-stacking one wins outright).
- Resolution: FIXED. 0 player carriers; Carrot on a Stick 11122 and the Mithril Spurs enchant 7215 at
  +4.
  `run_speed_rate` became `move_speed_rate(holder, MoveType)`, a faithful port of `Unit::UpdateSpeed`
  (`Unit.cpp:8661-8752`), plus `swim_speed_rate`, `refresh_swim_speed`, a widened `aura_side_effects`
  refresh set, and `live_speeds` carrying the swim slot. Seven findings, one function cluster, one edit.
  Constants asserted as literals: `speed_aura_kinds(Run,false) == (31, Some(129), Some(171))`,
  `(Run,true) == (32, Some(130), Some(172))`, `(Swim,_) == (58, None, None)`; `MoveType::Run.base_speed()
  == 7.0 == update::PLAYER_SPEEDS.run` and `Swim == 4.722_222`, cross-checked against the create block
  so the two copies cannot drift. `UnitMoveType` indices documented on the enum.
  `IsMounted()` moved to upstream's `!!GetMountID()` (`active_mount_display(holder) != 0`), which fixes
  the 9 aura-78 spells carrying no aura 32. Regression risk measured first: all 126 aura-78 spells
  resolve to a `creature_template` with `displayid1 != 0`, so no mount can lose its boost.
  Evidence is mutation-checked rather than asserted — each arm was deleted from green code, the crate
  re-run, and the arm restored; every mutation left exactly its own tests failing.
- RED: mutation M5, shared with `#F36` — `mithril_spurs_and_pursuit_of_justice_do_not_add_up`.

## F42: aura 95 `SPELL_AURA_GHOST` only partially implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraGhost`).
- Rust: **partial** — ported: crates/world-core/src/world/resurrect_ops.rs:127 `player.player_flags \|= PLAYER_FLAGS_GHOST` (repop) and :222/:368/:609/:659 clear it. Missing: the ghost state is set/cleared by the repop & resurrect paths directly, never derived from the aura; the port applies spell 8326 (world.rs:872) but no code reads aura 95, so an aura-95 application/removal from any other source is a no-op
- Difference: the aura applies but its effect is incomplete; example spell 9036 Ghost.
- Reachability: 1 reachable of 3 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraGhost`'s holder-side behaviour.
- **Resolution: FIXED — landed together with F30 and `entities__Player_repop_graveyard#F2`.**
  The `AURA_GHOST` arm of `aura_side_effects` (`crates/world-core/src/world.rs:56313-56360`) is
  now the single point the ghost state is derived from the aura, which is upstream's own contract
  (`Player.cpp:14591`: *"add ghost flag (must be after aura load: PLAYER_FLAGS_GHOST set in
  aura)"*). It sets/clears `UNIT_VIS_FLAG_GHOST` (**0x01**, `Unit.h:123` — checked by number, and
  distinct from `UNIT_VIS_FLAG_CREEP` **0x02** which the stealth arm uses) in
  `player.vis_flags` (`UNIT_FIELD_BYTES_1` byte 3, pushed by the shared `bytes_changed` tail),
  sets/clears `PLAYER_FLAGS_GHOST` and rebroadcasts the flag word, and toggles water walking —
  **gated on `!HasAuraType(SPELL_AURA_WATER_WALK)`**, the coupling that made this one pass with
  F30. That gate is the pure `ghost_water_walk` (`world.rs:598-610`).
  - Aura id verified by number: handler table row **95** (`SpellAuras.cpp:156`).
  - Reachability re-measured on the live DB 2026-08-01: aura-95 spell **8326** is cast on every
    one of the **21,811** characters at every corpse release (via `become_ghost`), so the
    "1 reachable of 3" is the whole player base rather than a rare spell. 9036 and 10454 are
    `TARGET_SELF` (`effectimplicittargeta1 = 1`) and no character knows either (0 rows in
    `character_spell`), so the creature-side half below is unreachable in classic.
  - **Data-model gap, recorded not skipped:** upstream's `target->SetVisFlags(UNIT_VIS_FLAG_GHOST)`
    runs on any `Unit*`, but the port's `Creature` carries no `UNIT_FIELD_BYTES_1` word at all
    (`crates/world-core/src/entities.rs:252` puts `vis_flags` on `Player` only, and
    `update::creature_extra_fields` never emits the field). Fixing it needs `entities.rs` +
    `update/`, which this dispatch does not own. Zero live reachability as measured above. Filed
    as **F61** below.
  - The party-frame half (`SetGroupUpdateFlag(GROUP_UPDATE_FLAG_STATUS)`) needs no new code: the
    port's `push_party_stats` change-poll already derives the party `GHOST` status bit from
    `player.is_ghost()` (`crates/world-core/src/world/group_state.rs:328`), a coarsening already
    recorded at `world.rs:20637-20641`.
  - The pre-existing direct `player_flags |= PLAYER_FLAGS_GHOST` writes in `repop` /
    the resurrect paths are deliberately **kept**: they agree with the handler bit-for-bit (so
    they are not a diverging second predicate), and they keep a ghost working on a DB missing
    spell 8326. Upstream has no such belt-and-braces; the difference is unobservable.
  - Test: `world.rs` `the_ghost_aura_only_drives_water_walk_when_no_water_walk_aura_holds_it`.
  - RED (before the fix):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core ghost_aura_only_drives
    error[E0425]: cannot find function `ghost_water_walk` in this scope
         --> crates/world-core/src/world.rs:64646:20
    64646 |         assert_eq!(ghost_water_walk(false, false), Some(false));
          |                    ^^^^^^^^^^^^^^^^ not found in this scope
    error: could not compile `world-core` (lib test) due to 5 previous errors
    ```
  - GREEN (after):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core ghost_aura_only_drives
        PASS [   0.003s] (1/1) world-core world::tests::the_ghost_aura_only_drives_water_walk_when_no_water_walk_aura_holds_it
         Summary [   0.004s] 1 test run: 1 passed, 1138 skipped
    ```

## F43: aura 100 `SPELL_AURA_AURAS_VISIBLE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAurasVisible`).
- Rust: `UNIT_DYNFLAG_TRACK_UNIT`-style aura visibility to the caster (Detect Magic); unreferenced
- Difference: the aura applies but its effect never happens; example spell 2855 Detect Magic.
- Reachability: 1 reachable of 2 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAurasVisible`'s holder-side behaviour.

Verdict (W6, 2026-08-02): premise CONFIRMED, **LANDED.** `Aura::HandleAurasVisible`
(SpellAuras.cpp:3383) is one line — `ApplyModFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_AURAS_VISIBLE, apply)`
— with **no server-side consumer anywhere in the tree** (the only two references to the constant are
its `enum` row at Unit.h:492 and this handler). Ported as an `aura_side_effects` arm through
`set_unit_flag_bit`, so the rest of the word survives the publish. Pinned by
`world::tests::detect_magic_makes_the_targets_auras_visible` (RED before: the bit stayed 0).
- Resolution: FIXED — a pure client field write. Verified to have ZERO server-side consumers: greps for
  the field constants return only the enum row and the handler, so — contrary to the dispatch's own
  caution — this does not touch `hidden_from` or the stealth arm rewritten earlier today. Measured 215 characters (Detect Magic 2855).
  RED: the visibility bit stayed 0.

## F44: aura 120 `SPELL_AURA_UNTRACKABLE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraUntrackable`).
- Rust: hides the holder from Track Humanoids/Beasts; unreferenced
- Difference: the aura applies but its effect never happens; example spell 13161 Aspect of the Beast.
- Reachability: 1 reachable of 2 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraUntrackable`'s holder-side behaviour.

Verdict (W6, 2026-08-02): premise CONFIRMED, **LANDED.** `Aura::HandleAuraUntrackable`
(SpellAuras.cpp:4374) sets/clears `UNIT_VIS_FLAG_UNTRACKABLE` (`0x04`, Unit.h:125) in
`UNIT_FIELD_BYTES_1` byte 3 — the same byte the port already drives for the ghost (`0x01`) and
stealth creep (`0x02`) bits, so it slots into the existing `bytes_changed` publish in
`aura_side_effects` and only ever touches its own bit. Like the other two vis flags it has **no
server-side consumer**: the grep for `UNIT_VIS_FLAG_UNTRACKABLE` across `src/game` returns the enum
row and this handler, nothing else — so it does NOT interact with `hidden_from` or any stealth arm.

One documented narrowing, identical to the ghost arm's: a creature holder gets no write, because the
port's creature model carries no `UNIT_FIELD_BYTES_1` word. The classic aura-120 carriers are player
self-buffs. Pinned by `world::tests::aspect_of_the_beast_makes_the_hunter_untrackable`, which also
checks a co-held creep bit is left alone (RED before: `left: 2, right: 6`).
- Resolution: FIXED — a pure client field write. Verified to have ZERO server-side consumers: greps for
  the field constants return only the enum row and the handler, so — contrary to the dispatch's own
  caution — this does not touch `hidden_from` or the stealth arm rewritten earlier today. Measured 221 characters (Aspect of the Beast
  13161). RED: `left: 2, right: 6`.

## F45: aura 155 `SPELL_AURA_MOD_WATER_BREATHING` is not implemented [severity: minor] — **FIXED**
- C++: src/game/Spells/SpellAuras.cpp (`HandleModWaterBreathing`).
- Rust: breath-timer multiplier (Underwater Breathing racial); environment.rs's `breathing_multiplier` is never set from an aura
- Difference: the aura applies but its effect never happens; example spell 5227 Underwater Breathing.
- Reachability: 1 reachable of 2 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
  **The "1 of 2" badly undersells this**: the one reachable carrier is the night elf racial
  Underwater Breathing (5227), held by **2724 characters** on this realm — the single most-held
  spell in the whole backlog (re-measured below).
- Suggested fix: port `HandleModWaterBreathing`'s holder-side behaviour.
- Resolution: aura 155 now folds through upstream's `GetTotalAuraMultiplier` — the product of
  `(100 + amount) / 100` over every holder's aura-155 amount — and writes the breath-bar interval:
  `crates/world-core/src/world/aura_state.rs:862` (`AURA_MOD_WATER_BREATHING = 155`),
  `crates/world-core/src/world/aura_state.rs:870` (`water_breathing_multiplier`),
  `crates/world-core/src/world/aura_state.rs:895` (`refresh_water_breathing`), hooked at
  `crates/world-core/src/world/aura_state.rs:854`, landing in
  `crates/world-core/src/environment.rs:355`. 5227 carries `effectbasepoints1 = 299` ⇒ amount 300 ⇒
  multiplier 4.0, so a night elf's 60s bar becomes 240s. Tests: `environment.rs`
  `the_breathing_multiplier_scales_the_breath_bar` (pins the 240 000 ms `SMSG_START_MIRROR_TIMER`
  duration word); `aura_state.rs` `the_night_elf_racial_quadruples_the_breath_interval`,
  `stacked_breathing_multipliers_multiply`,
  `a_player_with_no_breathing_aura_breathes_for_the_configured_time`.

## F17 + F45 evidence (Batch C, 2026-08-01)

### Reachability, re-measured (not inherited)

`PGPASSWORD=mangos psql -X -q -h 127.0.0.1 -U mangos -d mangos`, schema `vanilla`, joined against
`character_spell`:

```
  id   |           spellname           | a1  | a2 | a3 | b1  | held
-------+-------------------------------+-----+----+----+-----+------
  5227 | Underwater Breathing          | 155 |  0 |  0 | 299 | 2724
  5697 | Unending Breath               |  82 |  0 |  0 |  -1 |  224
   131 | Water Breathing               |  82 |  0 |  0 |  -1 |  135
 11789 | Water Breathing               |  82 |  0 |  0 |  -1 |    0
 16591 | Noggenfogger Elixir           |  56 | 82 |  0 |   0 |    0
 16881 | Water Breathing               |  82 |  0 |  0 |  -1 |    0
 17443 | Air Bubbles                   |  82 |  0 |  0 |  -1 |    0
 17775 | Air Bubbles                   |  82 |  0 |  0 |  -1 |    0
 18733 | Air Bubbles                   |  82 |  0 |  0 |  -1 |    0
 22807 | Greater Water Breathing       |  82 |  0 |  0 |  -1 |    0
 24925 | Hallow's End Candy            |  56 | 82 |  0 |   0 |    0
 27827 | Spirit of Redemption          |   0 | 82 | 36 |   0 |    0
 24347 | Master Angler                 |  56 | 82 | 58 |   0 |    0
 20624 | Test Mod Water Breathing (PT) | 155 |  0 |  0 | 199 |    0
  5421 | Aquatic Form (Passive)        |  58 | 82 |  0 |  49 |    0
  7178 | Water Breathing               |  82 |  0 |  0 |  -1 |    0
```

Confirms the dispatch brief: 5227 = 2724 held, 5697 = 224, 131 = 135. `5227` and `5421` also carry
`attributes & 0x40` (passive) — which decides where the fix has to hook, see below.

### Constants checked against the oracle (rule 3)

`src/game/Spells/SpellAuraDefines.h` @ `2137d9922`:
`:217 SPELL_AURA_WATER_BREATHING = 82`, `:290 SPELL_AURA_MOD_WATER_BREATHING = 155`. Both are pinned
by a regression test (`aura_state.rs` `the_water_breathing_aura_ids_match_the_upstream_enum`); no
mis-numbered constant existed here (neither id appeared anywhere in the workspace before this fix).

### The C++, read before writing

```cpp
// SpellAuras.cpp:1688
void Aura::HandleWaterBreathing(bool apply, bool /*Real*/)
{
    Unit* target = GetTarget();
    if (target->GetTypeId() == TYPEID_PLAYER)
    {
        if (apply || target->HasAuraType(SPELL_AURA_WATER_BREATHING))
            static_cast<Player*>(target)->SetWaterBreathingIntervalMultiplier(0);
        else
            static_cast<Player*>(target)->SetWaterBreathingIntervalMultiplier(
                target->GetTotalAuraMultiplier(SPELL_AURA_MOD_WATER_BREATHING));
    }
}
// SpellAuras.cpp:1701
void Aura::HandleModWaterBreathing(bool /*apply*/, bool /*Real*/)
{ ... SetWaterBreathingIntervalMultiplier(GetTotalAuraMultiplier(SPELL_AURA_MOD_WATER_BREATHING)); }
```

`Unit::GetTotalAuraMultiplier` (Unit.cpp:4520) is a plain product of `(100 + m_amount) / 100` — note
it is **not** `HandleStatModifier`'s percent slot, so the port's existing `total_pct_product` (with
its `-100 ⇒ -200` hack-fix) is the wrong helper and was deliberately not reused.

Ordering checked, because both handlers read the live aura list: `Unit::RemoveAura` (Unit.cpp:5418)
unlinks the aura from `m_modAuras` **before** `ApplyModifier(false, true)`, and
`Unit::AddSpellAuraHolder` (Unit.cpp:4867) links it **before** `ApplyAuraModifiers(true, true)`. So
both handlers see the post-change list — which is exactly the state the port's recompute sees.

`Player::SetWaterBreathingIntervalMultiplier` (Player.cpp:1103) is the writer that was missing:
it stores the multiplier, then `SetDuration(interval)` + `SetScale(IsUnderwater() ? -1 : 10)` when
the interval is non-zero, and `SetScale(10)` when it is zero. `MirrorTimer::SetDuration`
(Player.cpp:212) had no Rust counterpart either and is ported alongside.

### Fail-first transcript (RED, before the fix)

The whole point of the finding is that **nothing in the workspace writes `breathing_multiplier`**
(`rg breathing_multiplier crates/` → 5 hits, all reads/init inside `environment.rs`), so the tests
were written against the absent writer and the absent fold first:

```
   Compiling world-core v0.0.1 (./crates/world-core)
error[E0432]: unresolved imports `super::AURA_MOD_WATER_BREATHING`, `super::AURA_WATER_BREATHING`, `super::water_breathing_multiplier`
    --> crates/world-core/src/world/aura_state.rs:1446:17
     |
1446 |     use super::{AURA_MOD_WATER_BREATHING, AURA_WATER_BREATHING, water_breathing_multiplier};
     |                 ^^^^^^^^^^^^^^^^^^^^^^^^  ^^^^^^^^^^^^^^^^^^^^  ^^^^^^^^^^^^^^^^^^^^^^^^^^ no `water_breathing_multiplier` in `world::aura_state`

error[E0599]: no method named `set_breathing_multiplier` found for struct `environment::PlayerEnvironment` in the current scope
   --> crates/world-core/src/environment.rs:675:13
    |
290 | pub struct PlayerEnvironment {
    | ---------------------------- method `set_breathing_multiplier` not found for this struct
...
675 |         env.set_breathing_multiplier(0.0, ctx.breath_max_secs);
    |             ^^^^^^^^^^^^^^^^^^^^^^^^ method not found in `environment::PlayerEnvironment`
  [3 more identical E0599 at environment.rs:712, :741, :749]
error: could not compile `world-core` (lib test) due to 5 previous errors
```

### Green transcript (after the fix)

```
    Starting 10 tests across 1 binary (1081 tests skipped)
        PASS [   0.003s] ( 1/10) world-core environment::tests::the_breath_timer_drains_then_pulses_drowning
        PASS [   0.003s] ( 2/10) world-core environment::tests::unlimited_breathing_stops_the_draining_breath_bar
        PASS [   0.003s] ( 3/10) world-core environment::tests::losing_unlimited_breathing_underwater_drains_again
        PASS [   0.003s] ( 4/10) world-core world::aura_state::tests::the_water_breathing_aura_ids_match_the_upstream_enum
        PASS [   0.003s] ( 5/10) world-core world::aura_state::tests::a_player_with_no_breathing_aura_breathes_for_the_configured_time
        PASS [   0.003s] ( 6/10) world-core environment::tests::the_breathing_multiplier_scales_the_breath_bar
        PASS [   0.003s] ( 7/10) world-core world::aura_state::tests::stacked_breathing_multipliers_multiply
        PASS [   0.004s] ( 8/10) world-core world::aura_state::tests::the_night_elf_racial_quadruples_the_breath_interval
        PASS [   0.004s] ( 9/10) world-core environment::tests::full_submersion_sets_the_breath_and_high_sea_flags
        PASS [   0.004s] (10/10) world-core world::aura_state::tests::an_unlimited_breathing_aura_zeroes_the_interval
     Summary [   0.005s] 10 tests run: 10 passed, 1081 skipped
```

Whole crate: `SQLX_OFFLINE=true cargo nextest run -p world-core` → `1068 tests run: 1068 passed,
11 skipped`. `cargo clippy -p world-core --all-targets -- -D warnings` clean; both edited files
`rustfmt --check` clean. (`world.rs` and `cast_state.rs` were repeatedly mid-edit by another agent
during this dispatch; the runs above are from windows where the tree compiled.)

### Why the hook is a recompute, not a per-effect apply/remove handler

The obvious shape — an arm in `MapState::aura_side_effects` (`world.rs`), which already
iterates `spell.apply_aura` with the apply flag — **cannot reach the case that matters**. The only
aura-155 carrier that any character holds, Underwater Breathing 5227, is a **passive**
(`attributes & 0x40`), and the port applies passives through `MapState::apply_known_passives`,
`MapState::learn_spell` and `MapState::learn_spell_disabled` (all in `world.rs`), none of which call
`aura_side_effects` — they call `aura_state::refresh_aura_modifiers` instead. The same is true of the
login/teleport aura-restore loop (`MapState::reapply_stored_auras`) and both `RemoveAllAurasOnDeath`
mirrors (`MapState::kill_player`, `MapState::enter_spirit_of_redemption`), which re-apply passives
after clearing. (`world.rs` line numbers are omitted deliberately: another agent was renumbering the
file throughout this dispatch.) `refresh_aura_modifiers` is therefore the port's real recompute chokepoint, and it is the
shape this file already documents ("the `Aura::HandleAuraMod*` handlers recompute on apply/remove;
we recompute the whole set, which is equivalent and simpler"). Hooking there also keeps the fix
inside the two allowed files — no `world.rs` edit is required.

Coverage audit of that choice: every path that adds or drops a player aura ends in
`refresh_aura_modifiers` — apply (`aura_state.rs:482`, `:640`), expiry (`:915`), interrupt (`:1258`),
`remove_aura` (`:1283`), `remove_item_aura` (`:1298`), stack drop (`:1304`), and — in `world.rs` —
the login/teleport restore, the three passive-apply sites, the gear-change refresh and the pet one
(11 `aura_state::refresh_aura_modifiers` call sites in total at the time of writing). Aura kinds 82 and 155 both land in `ActiveAura::modifiers` (`auras.rs:408`, the
generic arm), so the removal paths' `if !aura.modifiers.is_empty()` guard always fires for them.

### Suspected upstream bug (recorded, not replicated)

`Aura::HandleModWaterBreathing` writes the aura-155 total **unconditionally** — it never checks for
an active `SPELL_AURA_WATER_BREATHING`. So upstream, applying or removing *any* aura-155 while an
aura-82 buff is up clobbers the unlimited breath back to a finite bar until the aura-82 holder next
changes. The port's recompute keeps 82 winning while it is held (which is what the 82 handler's own
`apply || HasAuraType(82)` arm plainly intends), so it does not reproduce that transient.

This is unobservable on the shipped 1.12 data: the only two aura-155 carriers are the permanent
night-elf racial passive 5227 and the unused test spell 20624, and the racial is applied once at
learn/login — upstream's own login order (`_LoadSpells` casts passives before `_LoadAuras` restores
saved holders) already avoids the clobber. Recorded here rather than silently "fixed": if a future
dispatch wants the transient bug-for-bug, it needs the per-effect handler shape, which in turn needs
`aura_side_effects` (i.e. a `world.rs` edit) *and* a second hook on the three passive-apply sites.

Resolution: not replicated, and now filed. The port's recompute keeps aura 82's unlimited breath
while any aura 82 is held, pinned by `an_unlimited_breathing_aura_zeroes_the_interval`. Upstream bug
filed in `docs/porting/UPSTREAM_BUGS.md` (A change to a breath-length aura ends Water Breathing). No
code change.

### Stale exemption in `docs/porting/M4I_AUDIT.md`

The M4.i coverage table marks aura 155 `◌` with the reason "no drowning yet". That reason is
**stale** — `crates/world-core/src/environment.rs` has modelled `MirrorTimer::Breath`, the drowning
pulse and `EnvironmentalDamage(DAMAGE_DROWNING)` since well before this dispatch, which is precisely
what made the missing writer observable. It is not an intentional divergence either: M4I_AUDIT's
"Intentional divergences" section holds exactly one entry (environmental fire damage) and its
preamble states that anything not listed there is a bug. **Owed shared-file edit (not applied — the
file is outside ALLOWED_FILES): drop the `◌`/"no drowning yet" row for aura 155 (and the aura-82
line if present) from the M4.i coverage table in `docs/porting/M4I_AUDIT.md`, or restate it as
"ported 2026-08-01, see DISPATCH_COVERAGE_AURAS F17/F45".**

### Dead code that came alive (rule 4)

`breathing_multiplier` and its two readers had never had a live writer. Behaviour checked, all three
pinned by tests:
- `0.0` — `breathing_interval` returns 0, `check_activation` (`environment.rs:453`) refuses to arm
  the bar, and the setter's `set_scale(10)` arm makes an already-draining bar regenerate and
  `stop()` itself, so a player mid-drown who gets Water Breathing refills instead of dying. Upstream
  does the same thing through `MirrorTimer::Update`'s regenerating branch.
- `> 1` — the bar simply lengthens (240 000 ms for the racial) and the client is re-sent a full
  `SMSG_START_MIRROR_TIMER`, because `SetDuration` raises `FULL_UPDATE` on a live bar.
- removal underwater — the setter re-asserts `scale = -1` from the live `UNDERWATER` flag, so the
  bar re-arms and drains; without that the timer would have been left regenerating forever.
Idempotence checked too: on an unrelated aura change the setter recomputes the same interval and
scale, and neither `set_duration` nor `set_scale` raises a status, so there is no packet spam on the
hot recompute path.

### Burndown lines

```
F17	fixed	aura_state.rs:854,859,870,895 + environment.rs:209,355; tests environment.rs::unlimited_breathing_stops_the_draining_breath_bar, aura_state.rs::an_unlimited_breathing_aura_zeroes_the_interval	aura 82 writes multiplier 0 (unlimited breath); remove arm falls back to the 155 total
F45	fixed	aura_state.rs:862,870,895 + environment.rs:355; tests environment.rs::the_breathing_multiplier_scales_the_breath_bar, aura_state.rs::the_night_elf_racial_quadruples_the_breath_interval	aura 155 GetTotalAuraMultiplier fold; 5227 (2724 holders) now gives a 240s bar
```

Follow-ups owed outside ALLOWED_FILES (orchestrator, serial): the `docs/porting/M4I_AUDIT.md` M4.i
row above. No `world.rs` change is required for F17/F45.

## F46: aura 96 `SPELL_AURA_SPELL_MAGNET` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::SelectMagnetTarget)`).
- Rust: Grounding Totem: the aura redirects a single-target spell onto the magnet; no magnet selection exists
- Difference: the aura applies but its effect never happens; example spell 8178 Grounding Totem Effect.
- Reachability: 1 reachable of 1 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::SelectMagnetTarget)`'s holder-side behaviour.

Verdict (W6, 2026-08-02): premise CONFIRMED and the reachability line above ("1 reachable of 1")
badly understates it — the aura sits on the TOTEM's party, so a spell-closure over
`character_spell` finds nothing while **113 shamans know Grounding Totem 8177** (95 know 8180).
**LANDED.**

`MapState::select_magnet_target` (`crates/world-core/src/world.rs`) is a one-for-one port of
`Unit::SelectMagnetTarget` (Unit.cpp:7173-7199): the magic case only
(`SPELL_DAMAGE_CLASS_NONE` / `_MAGIC`), refused for `SPELL_ATTR_IS_ABILITY` (`0x10`),
`SPELL_ATTR_NO_IMMUNITIES` (`0x2000_0000`, SpellDefines.h:59) and `SPELL_ATTR_EX_NO_REDIRECTION`
(`0x8`, SpellDefines.h:69), then the first aura-96 on the victim whose CASTER is alive and
`CanAttack`-able by the caster. All four attribute/damage-class constants checked by number against
`SpellDefines.h` / `SharedDefines.h`.

The enumerator gate lives at the call site exactly as upstream, in
`magnet_admits_target_mode` (`crates/world-core/src/world/cast_state.rs`): `TARGET_UNIT_ENEMY`
unconditionally, `TARGET_UNIT` only when `!CanAssistSpell(target)`. That is what keeps an AoE (which
uses different enumerators) from ever being swallowed by a totem, and what keeps a friendly heal out
of the path.

One behaviour worth spelling out: upstream `break`s out of the target case the moment a magnet is
found, so the chain fill NEVER runs — a grounded Chain Lightning hits the totem and nothing else.
`execute_cast_inner` reproduces that by short-circuiting both `spell_area_targets` and
`spell_chain_targets` to `vec![magnet]` and rebinding the cast's unit target (so `SendSpellGo` names
the totem, matching `m_targets.setUnitTarget(magnetTarget)`).

Not ported, and deliberately: `magnetAura->UseMagnet()` sets `m_magnetUsed`, a bit classic never
reads back (`IsMagnetUsed` has no caller). `PROC_EX_MAGNET` is likewise inert in 1.12 — the port's
proc-ex vocabulary has no consumer for it.

Pinned by `world::tests::a_grounding_totem_swallows_a_spell_aimed_at_its_party` (the selector, all
five refusal arms) and `world::tests::a_magnetised_cast_lands_on_the_totem_and_spares_the_party_mate`
(the wiring). Both mutation-checked: dropping the damage-class gate and stubbing the redirect each
fail exactly their own test.

Adjacent gap found while reading, NOT this finding: `vanilla.creature_template` row 5925 (Grounding
Totem) has `spelllist = 0` and no `creature_template_addon` row, so nothing in the current content
revision makes the summoned totem cast 8179/8178 — the aura-96 the redirect keys off never lands
from data. The redirect is correct and inert until the totem-spell path is filled; that belongs in a
totem/spell-list finding, not here.
- Resolution: FIXED — `select_magnet_target` + `magnet_admits_target_mode`. Upstream `break`s when a
  magnet is found, so the chain fill never runs; reproduced by short-circuiting both the area and chain
  paths to `vec![magnet]`. `UseMagnet()` / `PROC_EX_MAGNET` deliberately NOT ported — `IsMagnetUsed`
  has no caller in classic.
  The report's "1 reachable of 1" UNDERSTATED it: the aura sits on the totem NPC, so a spell closure
  over `character_spell` finds nothing, but **113 shamans know Grounding Totem 8177** (95 know 8180).
  Two tests, both mutation-checked.
- Adjacent gap, not this finding: `vanilla.creature_template` row 5925 has `spelllist = 0` and no addon
  row, so nothing in the current content revision makes the totem cast 8179/8178 — the redirect is
  correct but INERT until the totem-spell path is filled.
- Bot hazard: none, one wasted cast at worst. `bot_cast_spell` returns whether the cast STARTED and the
  redirect happens inside `execute_cast` afterwards; nothing in `combat/targeting.rs` or `reactive.rs`
  asserts the chosen target received it — they re-observe health next tick. Grounding Totem has 5 HP,
  so one single-target spell kills it and the next cast goes through. No loop. Verified the gate cannot
  misfire on friendly casts: `magnet_admits_target_mode` requires `TARGET_UNIT_ENEMY` (or `TARGET_UNIT`
  with `!spell_assist_admits`) and `select_magnet_target` additionally requires
  `can_attack(caster, magnet)`, so a heal or self-buff can never be magnetised.

## F47: aura 151 `SPELL_AURA_TRACK_STEALTHED` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraTrackStealthed`).
- Rust: Track Hidden: see stealthed units on the minimap; unreferenced
- Difference: the aura applies but its effect never happens; example spell 19885 Track Hidden.
- Reachability: 1 reachable of 1 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraTrackStealthed`'s holder-side behaviour.

Verdict (W6, 2026-08-02): premise CONFIRMED, **LANDED (with one shared-file follow-up owed).**
`Aura::HandleAuraTrackStealthed` (SpellAuras.cpp:2174) is player-only and flips
`PLAYER_FIELD_BYTE_TRACK_STEALTHED` (`0x02`, Player.h:393) in `PLAYER_FIELD_BYTES` byte 0 — the same
byte that already carries `PLAYER_FIELD_BYTE_RELEASE_TIMER` (`0x08`). No server-side consumer either.

Implemented by DERIVING the bit rather than storing it: `MapState::player_field_flags`
(`crates/world-core/src/world.rs`) now ORs it in when the holder carries an aura-151, so expiry,
dispel, cancel and login restore all agree without a second source of truth (the port has no spare
`Player` field and `crates/world-core/src/entities.rs` is outside this batch). The apply/remove arm
in `aura_side_effects` republishes the composed word through a new `send_player_field_bytes`, since
`PLAYER_FIELD_BYTES` is one descriptor slot the client overwrites wholesale.

Note that upstream uses `ApplyModByteFlag` for the release-timer bit too, so the two coexist; the
derived function reproduces that. Pinned by
`world::tests::track_hidden_lights_the_track_stealthed_player_byte`, which asserts the dead-tracker
case carries `0x02 | 0x08` and that dropping the aura clears only `0x02` (RED before: `left: 0,
right: 2`).

**Shared-file follow-up owed (orchestrator, serial):**
`crates/world-core/src/update/player_create.rs:556-566` builds `PLAYER_FIELD_BYTES` byte 0 inline
(`if player.health == 0 && !player.is_ghost() { 0x08 } else { 0 }`) and so omits the tracking bit
from the LOGIN create block. Upstream has no such gap because `_LoadAuras` applies the aura — and
with it the field write — before the create block is built. A rogue who relogs with Track Hidden up
therefore gets the bit only on the next `PLAYER_FIELD_BYTES` send. The one-line fix is to OR in
`0x02` when the player holds an aura-151, or to take the byte from `MapState::player_field_flags`.
- Resolution: FIXED — a pure client field write. Verified to have ZERO server-side consumers: greps for
  the field constants return only the enum row and the handler, so — contrary to the dispatch's own
  caution — this does not touch `hidden_from` or the stealth arm rewritten earlier today. Measured 253 characters (Track Hidden 19885).
  RED: `left: 0, right: 2`.
- Shared-file follow-up owed: `crates/world-core/src/update/player_create.rs:556-566` builds
  `PLAYER_FIELD_BYTES` byte 0 inline and omits the tracking bit from the LOGIN create block, so the bit
  is correct at runtime but absent on the first frame after login. One-line fix, outside this batch.

## F48: aura 182 `SPELL_AURA_MOD_RESISTANCE_OF_STAT_PERCENT` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModResistenceOfStatPercent`).
- Rust: resistance derived from a stat percent (Arcane Resilience); unreferenced
- Difference: the aura applies but its effect never happens; example spell 28574 Arcane Resilience.
- Reachability: 1 reachable of 1 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModResistenceOfStatPercent`'s holder-side behaviour.

Verdict (W6, 2026-08-02): premise CONFIRMED, reachability line REFUTED (it is not 0 — 14 characters
hold Arcane Resilience 28574). **LANDED.**

The apply handler (SpellAuras.cpp:3570) does nothing but `UpdateArmor()`, and refuses any misc mask
other than `SPELL_SCHOOL_MASK_NORMAL` with an error log; the behaviour lives in
`Player::UpdateArmor` (StatSystem.cpp:136-154), which adds
`GetStat(STAT_INTELLECT) * (amount * 0.01)` into `UNIT_MOD_ARMOR`'s **`TOTAL_VALUE`** slot beside the
`agility * 2` dynamic. `TOTAL_VALUE`, not `BASE_VALUE`, is the load-bearing detail: a form's
`BASE_PCT` never scales it.

Ported as `spell_math::armor_from_stat_percent` and folded into `MapState::victim_armor`
(`crates/world-core/src/world.rs`) alongside the enchant armor, which already sits in the same slot.
Player-only and armor-only, exactly as upstream. Live data: 28574 is the sole aura-182 row,
`effectmiscvalue1 = 1`, `effectbasepoints1 = 49` + dice 1 = **+50%**.

RED before the change: `world::tests::arcane_resilience_turns_intellect_into_armor` failed
`left: 2, right: 102`. The test also pins the refusal of a magic-school misc mask in both directions
(no armor, no resistance).
- Resolution: FIXED, and the report's "0 reachable" was REFUTED by measurement — it is 14 characters
  (Arcane Resilience 28574). The behaviour lives in `Player::UpdateArmor`, not the handler, and it lands
  in the `TOTAL_VALUE` slot, NOT `BASE_VALUE` — a shapeshift form's `BASE_PCT` must not scale it.
  RED: `left: 2, right: 102`.

## F49: aura 83 `SPELL_AURA_MOD_BASE_RESISTANCE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleModBaseResistance`).
- Rust: flat BASE_VALUE resistance; refresh_aura_modifiers (aura_state.rs:716) folds only 22, 101 and 143
- Difference: the aura applies but its effect never happens; example spell 819 Toughness.
- Reachability: 0 reachable of 12 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleModBaseResistance`'s holder-side behaviour.

Verdict (W6, 2026-08-02): premise CONFIRMED. The dispatch line's "folds only 22, 101 and 143" has a
typo: the chain already folds **142** (`base_resistance_pct`) as well as 22, 101 and 143 — checked by
number in `spell_math::base_resistance_pct` / `resistance_chain`. What was genuinely absent is the
`BASE_VALUE` slot contribution of aura **83**. **LANDED.**

`spell_math::base_resistance_flat` sums the masked aura-83 amounts, and it is added to the `base`
term at all three sites that assemble the chain, so the paperdoll and the combat path cannot
disagree: `MapState::victim_armor` and `MapState::victim_resistance`
(`crates/world-core/src/world.rs`) and the per-school loop in
`aura_state::refresh_aura_modifiers`. Being `BASE_VALUE` is the whole point — it sits INSIDE the
`BASE_PCT` multiply, so Bear Form scales Toughness's armor while it leaves a flat aura-22 buff alone.

Live data, all 18 rows checked: Toughness 819 / 4527-4533 carry `effectmiscvalue1 = 1` (armor);
Demonic Ally 21740/21921 and Nature's Ally 21925/21927 carry aura 29 + aura 83 with
`effectmiscvalue2 = 126` (every magic school).

**No behavioural-impact claim is made**: 0 characters hold any of the carriers, and the test's doc
comment says so in as many words ("Dispatch-table completeness only ... claims no behavioural
impact"). It is implemented because reachability sets priority, never existence.

RED before the change: `world::tests::base_resistance_auras_land_inside_the_base_percent_multiply`
failed `left: 2, right: 17`. The test contrasts the base slot against a flat aura-22 buff under the
same Bear Form multiply, and covers the magic-school half through `victim_resistance`.
- Resolution: FIXED, and this finding's own text is corrected. It says the chain folds "22, 101 and
  143". 143 was indeed a typo for 142 — but 142 was ALREADY folded; what was actually missing is the
  `BASE_VALUE` slot of aura **83** itself, now added at all three assembly sites.
  Measured 0 characters, verified per-spell across all 18 ids. Fixed regardless — reachability sets
  priority, never existence. No behavioural-impact claim is made anywhere; the test doc says
  "Dispatch-table completeness only". RED: `left: 2, right: 17`.

## F50: aura 191 `SPELL_AURA_USE_NORMAL_MOVEMENT_SPEED` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModUseNormalSpeed`).
- Rust: forces base movement speed (Silithus flag carriers, "I can't drive 55"); unreferenced
- Difference: the aura applies but its effect never happens; example spell 29894 Sillithus Flag, Alliance, and speed limit (DND).
- Reachability: 0 reachable of 3 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModUseNormalSpeed`'s holder-side behaviour.

Verdict (W5, 2026-08-02): premise CONFIRMED, 0 player carriers. **29894 / 29895** (the Silithus flag)
carry aura 139 + aura 191 with `effectbasepoints` 6 + dice 1 = **7**, and that 7 is the whole point:
it is not a percentage but an absolute **yd/s ceiling**, and `7 / baseMoveSpeed[MOVE_RUN] = 7 / 7.0`
caps the rate at exactly 1.0 — the "I can't drive 55" speed limit. Implemented in `aura_speed_rate`
as a `min` against `normalization / move_type.base_speed()`, applied to `MOVE_RUN` and `MOVE_SWIM`,
**players only** (upstream's `if (GetTypeId() == TYPEID_PLAYER)`), and BEFORE the aura-33 slow — so a
dazed flag carrier ends at 0.5, not at the cap. Pinned by
`world::tests::the_silithus_flag_caps_a_sprinting_carrier_at_normal_speed`.
- Resolution: FIXED. 0 player carriers; the Silithus PvP flag 29894/29895 at amount 7 — and 7 divided
  by `baseMoveSpeed[MOVE_RUN]` is exactly 1.0, which is what makes this a speed LIMIT rather than a
  modifier. Implemented as an absolute ceiling, not a multiplier.
  `run_speed_rate` became `move_speed_rate(holder, MoveType)`, a faithful port of `Unit::UpdateSpeed`
  (`Unit.cpp:8661-8752`), plus `swim_speed_rate`, `refresh_swim_speed`, a widened `aura_side_effects`
  refresh set, and `live_speeds` carrying the swim slot. Seven findings, one function cluster, one edit.
  Constants asserted as literals: `speed_aura_kinds(Run,false) == (31, Some(129), Some(171))`,
  `(Run,true) == (32, Some(130), Some(172))`, `(Swim,_) == (58, None, None)`; `MoveType::Run.base_speed()
  == 7.0 == update::PLAYER_SPEEDS.run` and `Swim == 4.722_222`, cross-checked against the create block
  so the two copies cannot drift. `UnitMoveType` indices documented on the enum.
  `IsMounted()` moved to upstream's `!!GetMountID()` (`active_mount_display(holder) != 0`), which fixes
  the 9 aura-78 spells carrying no aura 32. Regression risk measured first: all 126 aura-78 spells
  resolve to a `creature_template` with `displayid1 != 0`, so no mount can lose its boost.
  Evidence is mutation-checked rather than asserted — each arm was deleted from green code, the crate
  re-run, and the arm restored; every mutation left exactly its own tests failing.
- RED (mutation M4, deleting the 191 cap block):
  `the_silithus_flag_caps_a_sprinting_carrier_at_normal_speed` fails — "the speed limit is an absolute
  ceiling of 7 yd/s".

## F51: aura 183 `SPELL_AURA_MOD_CRITICAL_THREAT` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (ThreatCalcHelper::CalcThreat)`).
- Rust: crit-threat multiplier. crates/world-core/src/auras.rs:67-82 declares it deliberately inert with a written argument (both carriers unreachable in 1.12); no porting-doc row records the divergence, so it is listed here
- Difference: the aura applies but its effect never happens; example spell 28746 Plagueheart.
- Reachability: 0 reachable of 2 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (ThreatCalcHelper::CalcThreat)`'s holder-side behaviour.
- Resolution: FIXED — arithmetic only, no live impact claimed. Every constant by number: aura 183 is
  `SPELL_AURA_MOD_CRITICAL_THREAT` (`SpellAuraDefines.h:318`); `ThreatCalcHelper::CalcThreat`
  (`ThreatManager.cpp:46-53`) reads it off `hatedUnit` — the threat GENERATOR, not the mob — and does
  so INSIDE `if (threatSpell)`, so a white-swing crit takes no multiplier;
  `GetTotalAuraMultiplierByMiscMask` (`Unit.cpp:4572-4587`) is a MULTIPLICATIVE product of
  `(100 + amount) / 100`, short-circuiting to 1.0 when `misc_mask == 0` — not the additive-percent
  idiom used elsewhere in this port.
  New `critical_threat_multiplier` (`world/threat_state.rs:184-212`); `apply_spell_threat` gains a
  `crit: bool` and adds `damage * multiplier * (crit_factor - 1)`. Four call sites threaded:
  `world.rs:24350` and `:38642` pass `false`, `:26045` and `:26111` pass `damage_crit` — the same flag
  that drives the `SPELL_HIT_TYPE_CRIT` wire tag, matching upstream's `HitInfo & SPELL_HIT_TYPE_CRIT`
  in `DealSpellDamage`.
  One correction to the plan this was dispatched with: the crit arm is NOT gated on a `spell_threat`
  row existing — `GetSpellThreatMultiplier` returns 1.0 without one, so the crit factor still applies.
  The early return was removed and the test exercises exactly that case.
  Pinned by `a_critical_hit_multiplies_its_spell_threat_by_aura_183`, seen RED ("got 0").
- Reachability stands at 0 reachable carriers (12593 zzOLDArcane Subtlety is deprecated and absent
  from every caster table; 28746 Plagueheart is a TBC set bonus). Fixed anyway — reachability sets
  priority, never existence.
- Consequence to clean up: `crates/world-core/src/auras.rs:67-81` still declares aura 183
  "deliberately inert in 1.12 ... wiring a threat multiplier here would add dead code". That statement
  is now FALSE and the comment needs replacing.
- Observed and NOT changed: `apply_spell_threat` applies `SPELLMOD_THREAT` only to the multiplier
  DELTA where upstream applies it to the whole `damage * multiplier`. Identical whenever the spellmod
  is 100%, i.e. everywhere without an Arcane-Subtlety-style talent.

## F52: aura 147 `SPELL_AURA_MECHANIC_IMMUNITY_MASK` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleModMechanicImmunityMask`).
- Rust: mask-form mechanic immunity consulted by IsImmuneToSpell/IsImmuneToSpellEffect; unreferenced
- Difference: the aura applies but its effect never happens; example spell 18747 Blue Dragon Immunity (PT).
- Reachability: 0 reachable of 1 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleModMechanicImmunityMask`'s holder-side behaviour.
- **Reachability re-measured 2026-08-01**: **1** carrier, **0 held**. `18747` Blue Dragon
  Immunity (PT), `effectapplyauraname1 = 147`, `effectmiscvalue1 = 817`
  = bits 0/4/5/8/9 = mechanics 1 `CHARM`, 5 `FEAR`, 6 `GRIP`, 9 `SILENCE`, 10 `SLEEP`.
  `attributesex = 0`, so its `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT` purge branch is dead on this
  dataset — the handler's *only* other statement — which is why the whole finding collapses into
  the read side.
- **Resolution: FIXED.** The aura id `147` was checked against
  `src/game/Spells/SpellAuraDefines.h:282` at the pinned oracle revision, and the misc semantics
  read off the two consuming sites rather than the handler (which stores nothing and says so:
  *"check implemented in `Unit::IsImmuneToSpell` and `Unit::IsImmuneToSpellEffect`"*,
  `SpellAuras.cpp:2951-2960`). Both sites spell it
  `iter->GetModifier()->m_miscvalue & (1 << (mechanic - 1))`
  (`classic/src/game/Entities/Unit.cpp:7651-7654` and `:7679-7682`) — the shift is **1-based**:
  bit `N-1` names mechanic `N`, `MECHANIC_NONE` being `0`.
  Because upstream reads the mask beside the scalar `m_spellImmune[IMMUNITY_MECHANIC]` list at
  *both* of those sites, the port folds it into the one function both arms already funnel through:
  `aura_mechanic_immune` (`crates/world-core/src/world/spell_math.rs:565`, mask branch at `:569`
  and `:578-590`). That reaches the spell-wide arm via `spell_mechanic_immune` → `spell_hit_result`
  and the per-effect arm via `effect_immune_mask` → `spell_effect_immunity_mask` with no new call
  site. The `mechanic != 0` guard already present matches upstream's
  `if (uint32 mechanic = …)`, so the `1 << -1` case cannot arise; the shift itself is
  `checked_shl`, so a mechanic id past 32 (none exist — 1.12 stops at `MECHANIC_ENRAGED` 31)
  shifts out of the mask instead of panicking.
  Test: `spell_math.rs:2525 a_mechanic_immunity_mask_aura_covers_every_mechanic_in_its_bitmask`.

  Fail-first transcript (before the fix):
  ```
  FAIL [ 0.002s] world-core world::spell_math::tests::a_mechanic_immunity_mask_aura_covers_every_mechanic_in_its_bitmask
  panicked at crates/world-core/src/world/spell_math.rs:2471:9:
  bit 0 = charm
  ```
  After the fix:
  ```
  PASS [ 0.002s] (1/2) world-core world::spell_math::tests::a_mechanic_immunity_mask_aura_covers_every_mechanic_in_its_bitmask
  Summary [ 0.279s] 1056 tests run: 1056 passed, 11 skipped   (cargo nextest run -p world-core)
  ```
- **Suspected upstream bug (replicated):** `1 << (mechanic - 1)` is a signed-`int` shift whose
  result is implicitly widened for the `&` against a `uint32` misc; for `mechanic == 32` it is
  UB, and on x86 the shift count is masked to 5 bits so `mechanic == 33` would alias mechanic 1.
  No 1.12 mechanic exceeds 31, so the aliasing is unreachable; the port's `checked_shl` returns
  "not immune" there rather than aliasing. Recorded for the audit trail, not acted on.
- Resolution: not replicated; `checked_shl` answers "not immune" for an out-of-range mechanic
  instead of aliasing or undefined behaviour. Unreachable on 1.12 data (no mechanic above 31). Filed
  with the sibling `HasMechanicMask` shift in `docs/porting/UPSTREAM_BUGS.md` (Mechanic bit shifts
  have no range guard). No code change.

## F53: aura 114 `SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN_PCT` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::MeleeDamageBonusTaken)`).
- Rust: percent ranged-damage-taken modifier; same site
- Difference: the aura applies but its effect never happens; example spell —.
- Reachability: 0 reachable of 0 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::MeleeDamageBonusTaken)`'s holder-side behaviour.
- Resolution: the percent damage-taken chain had no ranged arm. `weapon_damage_taken_pct` (`const MOD_RANGED_DAMAGE_TAKEN_PCT: u32 = 114`, matching `AuraHandler[114]`'s `HandleNoImmediateEffect ... implemented in Unit::MeleeDamageBonusTaken`) in `crates/world-core/src/world/spell_math.rs:764` picks aura 114 for a ranged swing and aura 126 for a melee one, each stacking as `(100 + amount) / 100`, and is wired live at `crates/world-core/src/world.rs:66238`. Re-measured 2026-08-03 against `vanilla.spell_template`: **0** carriers of aura 114, confirming the finding's `n = 0` -- the arm is present for symmetry with upstream and is inert on this dataset, which sets priority, not existence. Pinned by `the_ranged_and_melee_damage_taken_arms_do_not_cross` (green 2026-08-03), whose ranged/melee assertions would fail if the two ids were swapped.

## F54: aura 152 `SPELL_AURA_MOD_DETECTED_RANGE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Creature::GetAttackDistance)`).
- Rust: MIS-NUMBERED: crates/world-core/src/auras.rs:117 `pub const AURA_MOD_DETECTED_RANGE: u32 = 135;` — 135 is MOD_HEALING_DONE. The aggro scan (world.rs:21383) therefore adds the player's +healing total to the creature aggro radius.
- Difference: the aura applies but its effect never happens; example spell —.
- Reachability: 0 reachable of 0 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Creature::GetAttackDistance)`'s holder-side behaviour.
- Resolution: the constant was declared `135` (`SPELL_AURA_MOD_HEALING_DONE`), so the creature aggro scan added a player's whole summed +healing-done total, in yards, to the radius at which creatures aggro them. It is now `pub const AURA_MOD_DETECTED_RANGE: u32 = 152` (`crates/world-core/src/auras.rs:124`), matching `AuraHandler[152]`'s `HandleNoImmediateEffect ... implemented in Creature::GetAttackDistance`, and is read at `crates/world-core/src/world.rs:23648` inside `MapState::acquire_targets`' hoisted `AggroScanFacts` (`modifier_total(player, auras::AURA_MOD_DETECTED_RANGE, 0)`) -- upstream's `+= GetTotalAuraModifier(SPELL_AURA_MOD_DETECTED_RANGE)`. Pinned by the regression test `aura_constants_match_the_upstream_enum_ids` (`crates/world-core/src/auras.rs:1588`), which asserts `== 152` AND `!= 135` (green 2026-08-03). Re-measured 2026-08-03: **0** carriers of aura 152 in `vanilla.spell_template`, so nothing is lost on the real aura's side -- the whole defect was the false read.

## F55: aura 167 `SPELL_AURA_MOD_RANGED_ATTACK_POWER_PCT` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModRangedAttackPowerPercent`).
- Rust: percent ranged AP; total_ranged_attack_power (world.rs:58355) folds only the flat 124
- Difference: the aura applies but its effect never happens; example spell —.
- Reachability: 0 reachable of 0 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModRangedAttackPowerPercent`'s holder-side behaviour.
- Resolution: FIXED — labelled dispatch-table completeness, no live impact claimed. Aura 167 appears on
  **zero rows of the whole 22,374-row spell store**. `total_ranged_attack_power` folds it as a
  `TOTAL_PCT` on the pool and refuses `CLASSMASK_WAND_USERS` (priest 5 / mage 8 / warlock 9,
  `SharedDefines.h:96`) first. Both arms independently mutation-checked RED.

## F56: aura 171 `SPELL_AURA_MOD_SPEED_NOT_STACK` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleAuraModIncreaseSpeed`).
- Rust: non-stacking speed boost; run_speed_rate reads only 31
- Difference: the aura applies but its effect never happens; example spell —.
- Reachability: 0 reachable of 0 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleAuraModIncreaseSpeed`'s holder-side behaviour.

Verdict (W5, 2026-08-02): premise CONFIRMED — **zero rows in the whole 22,374-spell store**, so this
is dispatch-table completeness only and **no live impact is claimed**. Implemented anyway (the
on-foot `non_stack` arm of `move_speed_rate`, the twin of 172) because reachability sets priority,
not existence. Pinned by `world::tests::the_on_foot_non_stacking_boost_takes_the_maximum_of_its_carriers`,
whose doc comment says in as many words that no live content can reach it.
- Resolution: FIXED — dispatch-table completeness only. Aura 171 appears on **zero rows of the entire
  22,374-row spell store**, which is stronger than "low reachability". Fixed regardless: reachability
  sets priority, never existence, and the only permitted skips are `M4I_AUDIT.md`'s "Intentional
  divergences", which has exactly one entry about environmental fire damage. The test's own doc comment
  states that it claims no live impact.
  `run_speed_rate` became `move_speed_rate(holder, MoveType)`, a faithful port of `Unit::UpdateSpeed`
  (`Unit.cpp:8661-8752`), plus `swim_speed_rate`, `refresh_swim_speed`, a widened `aura_side_effects`
  refresh set, and `live_speeds` carrying the swim slot. Seven findings, one function cluster, one edit.
  Constants asserted as literals: `speed_aura_kinds(Run,false) == (31, Some(129), Some(171))`,
  `(Run,true) == (32, Some(130), Some(172))`, `(Swim,_) == (58, None, None)`; `MoveType::Run.base_speed()
  == 7.0 == update::PLAYER_SPEEDS.run` and `Swim == 4.722_222`, cross-checked against the create block
  so the two copies cannot drift. `UnitMoveType` indices documented on the enum.
  `IsMounted()` moved to upstream's `!!GetMountID()` (`active_mount_display(holder) != 0`), which fixes
  the 9 aura-78 spells carrying no aura 32. Regression risk measured first: all 126 aura-78 spells
  resolve to a `creature_template` with `displayid1 != 0`, so no mount can lose its boost.
  Evidence is mutation-checked rather than asserted — each arm was deleted from green code, the crate
  re-run, and the arm restored; every mutation left exactly its own tests failing.
- RED (mutation M3, dropping aura 171):
  `the_on_foot_non_stacking_boost_takes_the_maximum_of_its_carriers` fails — "two non-stacking boosts
  take the larger, never the sum".

## F57: aura 184 `SPELL_AURA_MOD_ATTACKER_MELEE_HIT_CHANCE` is not implemented [severity: minor]
- C++: src/game/Spells/SpellAuras.cpp (`HandleNoImmediateEffect (Unit::CalculateEffectiveMissChance)`).
- Rust: attacker's melee hit chance against the holder; unreferenced
- Difference: the aura applies but its effect never happens; example spell —.
- Reachability: 0 reachable of 0 spells carrying the aura (measured against the live `vanilla` schema plus a reachability closure over SkillLineAbility.dbc / Talent.dbc / triggered spells, 2026-08-01).
- Suggested fix: port `HandleNoImmediateEffect (Unit::CalculateEffectiveMissChance)`'s holder-side behaviour.
- Resolution: aura 184 was unreferenced. `attacker_chance_riders` (`crates/world-core/src/world/combat_math.rs:178`) declares `const ATTACKER_MELEE_HIT: u32 = 184` -- `AuraHandler[184]`'s `HandleNoImmediateEffect ... implemented in Unit::CalculateEffectiveMissChance` -- and returns it as the `hit` half when NOT `ranged`; it is wired through `MapState::melee_side` (`crates/world-core/src/world.rs:65579`) into `MeleeSide::attacker_hit` and consumed at `crates/world-core/src/combat.rs:433` (`miss -= side.attacker_hit`), so a negative amount makes the attacker miss MORE, as upstream. Re-measured 2026-08-03: 0 carriers of aura 184 in 1.12, matching the finding's `n = 0` -- dispatch-table completeness, priority not existence. Pinned by `victim_auras_shift_the_attackers_crit_and_hit` (green 2026-08-03), which covers the melee-hit id explicitly.

## F58: aura 168 `SPELL_AURA_MOD_DAMAGE_DONE_VERSUS` was never folded into the spell-damage path [severity: major]
- C++: `src/game/Spells/SpellAuraDefines.h:303` pins the id by NUMBER —
  `SPELL_AURA_MOD_DAMAGE_DONE_VERSUS = 168` (sandwiched between 167
  `MOD_RANGED_ATTACK_POWER_PCT` and 169 `MOD_CRIT_PERCENT_VERSUS`). The handler table entry is
  `src/game/Spells/SpellAuras.cpp:229`: `&Aura::HandleNoImmediateEffect, // 168 … implemented in
  Unit::SpellDamageBonusDone, Unit::MeleeDamageBonusDone` — so the behaviour lives at the two
  damage-computation sites, not in a handler. Both sites are identical:
  `src/game/Entities/Unit.cpp:7337` (`SpellDamageBonusDone`, comment *"Add pct bonus from spellInfo
  damage versus"*) and `src/game/Entities/Unit.cpp:7792` (`MeleeDamageBonusDone`, comment *"..done
  pct (by creature type mask)"*), each
  `DoneTotalMod *= GetTotalAuraMultiplierByMiscMask(SPELL_AURA_MOD_DAMAGE_DONE_VERSUS, creatureTypeMask);`.
  It is therefore a **PERCENT** modifier, not a flat one — this is the single fact that separates it
  from its two siblings ported this week (180 and 169 are both summed flats). The fold is
  `Unit.cpp:4572-4587`:
  ```cpp
  float Unit::GetTotalAuraMultiplierByMiscMask(AuraType auratype, uint32 misc_mask) const
  {
      if (!misc_mask) return 1.0f;
      float multiplier = 1.0f;
      for (auto i : GetAurasByType(auratype))
          if (i->GetModifier()->m_miscvalue & misc_mask)
              multiplier *= (100.0f + i->GetModifier()->m_amount) / 100.0f;
      return multiplier;
  }
  ```
  Two matching sources stack **multiplicatively**, and a mask of `0` short-circuits to the identity
  *before* any aura is scanned. Mask semantics checked at the point of use, not the handler:
  `Unit.h:1447-1451` `GetCreatureTypeMask()` = `(creatureType >= 1) ? (1 << (creatureType - 1)) : 0`
  against the **1-based** `CreatureType` enum (`SharedDefines.h:1141-1152`, `BEAST = 1` …
  `TOTEM = 11`) — bit `N-1` names creature type `N`. Verified against the data: Echoes of Lordaeron
  carries `effectmiscvalue1 = 32` = `1 << 5` = type 6 `UNDEAD`, and Elemental Slayer carries `8` =
  `1 << 3` = type 4 `ELEMENTAL`. Upstream also recomputes the DoT amount through the same two
  functions when a periodic-damage aura is applied (`SpellAuras.cpp:3215-3226`), so the aura scales
  DoTs as well as direct hits.
- Rust: only the **melee** arm existed. `crates/world-core/src/world.rs` `melee_bonus_damage`
  applied 168 inline (`percent_mult_product(masked_amounts(…, 168, creature_type_mask))`), so a
  Troll's white swing on a bear already got its `+5%`. Nothing on the spell side did: the caster
  multiplier `spell_damage_done_mult` (`world.rs:29379`) folded **only** `MOD_DAMAGE_PERCENT_DONE`
  (79) and the creature-rank rate, and no call site multiplied a by-creature-type factor into it —
  even though its flat sibling `flat_spell_damage_versus` (180) was already folded three lines
  above it at `world.rs:25081` and `world.rs:28530`.
  `docs/porting/M4I_AUDIT.md:96` dismissed the aura as `◌-log: creature-type damage bonus`, which is
  not one of that document's "Intentional divergences" (that section holds exactly one entry,
  environmental fire damage), so it was unported behaviour rather than a decision.
- Difference: every spell cast by a holder of aura 168 dealt base damage against the creature types
  the aura names. A Troll shadow priest's Mind Blast on a beast was **5% light**; a rogue with
  2/2 Murder had Rupture ticking **2% light** on beasts, dragonkin, giants, humanoids and
  mechanicals; a character carrying Elemental Slayer (24991) was **40% light** with every spell
  against elementals. The melee path was correct throughout, which is why the gap was invisible to
  auto-attack testing.
- Reachability: **measured** against the live `vanilla` schema on 2026-08-01 (`vanilla.spell_template`,
  `168 IN (effectapplyauraname1..3)`): **19 carriers**. By name —
  `20557` Beast Slaying (misc `1` = beast, base points `4` → **+5%**; the Troll racial),
  `14158`/`14159` Murder (misc `211` = beast + dragonkin + giant + humanoid + mechanical, **+1%/+2%**;
  the rogue Assassination talent),
  `19151`/`19152`/`19153` Humanoid Slaying (misc `64`, **+1/+2/+3%**) and
  `24293`/`24294`/`24295` Monster Slaying (misc `19` = beast + dragonkin + giant) — the slaying
  weapon enchants, which carry 168 and 169 side by side on effects 1 and 2,
  `24991` Elemental Slayer (misc `8`, base points `39` → **+40%**),
  `1386`/`11413`/`11414`/`11415`/`29520`/`30682`/`30683`/`30880` Echoes of Lordaeron and
  `29068` Increased Damage 2 (misc `32` = undead).
  Held by live characters (`vanilla.character_spell`, 21811 characters on the realm):
  **3229** hold `20557` Beast Slaying (**14.8% of the roster** — every Troll),
  27 hold `14158` and 25 hold `14159` Murder, 22/22/21 hold the Humanoid Slaying ranks and
  30/29/27 the Monster Slaying ranks. `vanilla.character_aura` holds none of them (they are
  passives/talents, re-applied at login rather than persisted). This is the **most reachable**
  aura of the recent versus-family batch by two orders of magnitude.
- **Resolution: FIXED (one sub-item open, see below).**
  - Helper: `damage_done_versus_mult` — `crates/world-core/src/world/spell_math.rs:440`. Guards
    `creature_type_mask == 0 → 1.0` (upstream's `if (!misc_mask) return 1.0f;`, which also keeps the
    shared `masked_amounts` `m == -1` wildcard arm from matching a maskless victim), then
    `percent_mult_product(masked_amounts(auras, 168, creature_type_mask))`.
  - Spell path wired: `world.rs:25055` (direct spell damage, the `SpellDamageBonusDone` fold) and
    `world.rs:28538` (`persistent_tick_damage`, the ground-effect tick), both via the new
    `MapState::creature_type_damage_mult` (`world.rs:29407`). It is a separate `DoneTotalMod` factor
    rather than a new arm inside `spell_damage_done_mult` because that fold is keyed to the spell's
    school and takes no victim; folding it in would have required changing that function's signature
    and its third caller in `aura_state.rs`, which this dispatch does not hold.
  - Melee path de-duplicated: `world.rs:59705` now calls the same helper instead of the inline
    `percent_mult_product(masked_amounts(…))`. Behaviour-identical on this dataset (no 1.12 aura-168
    carrier has `effectmiscvalue = -1`), and it makes the mask-`0` short-circuit apply on the melee
    side too.
  - Test: `spell_math.rs:2440`
    `damage_done_versus_multiplies_only_the_matching_creature_type` — pins Beast Slaying `1.05` vs
    beasts / `1.0` vs humanoids, Murder's five-type mask, Elemental Slayer's `1.40`, the mask-`0`
    identity, and the load-bearing assertion that two matching sources give `1.05 × 1.02 = 1.071`
    and **not** the additive `1.07`.

  Fail-first transcript (test written before the helper existed):
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(damage_done_versus)'
  error[E0425]: cannot find function `damage_done_versus_mult` in this scope
      --> crates/world-core/src/world/spell_math.rs:2434:18
       |
  2434 |         assert!((damage_done_versus_mult(&both, BEAST) - 1.071).abs() < 1e-9);
       |                  ^^^^^^^^^^^^^^^^^^^^^^^ not found in this scope
  error: could not compile `world-core` (lib test) due to 8 previous errors
  ```
  After the fix:
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(damage_done_versus)'
  PASS [ 0.003s] (1/1) world-core world::spell_math::tests::damage_done_versus_multiplies_only_the_matching_creature_type
  Summary [ 0.004s] 1 test run: 1 passed, 1115 skipped

  $ SQLX_OFFLINE=true cargo nextest run -p world-core
  Summary [ 0.306s] 1103 tests run: 1103 passed, 14 skipped
  $ SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings
  Finished `dev` profile [unoptimized + debuginfo] target(s) in 27.44s
  ```
- **CLOSED 2026-08-01 (the open sub-item below): the DoT-apply fold is wired.** With
  `aura_state.rs` in hand, the periodic-damage apply path now takes both by-creature-type terms.
  They are folded through one shared helper, `creature_type_done_terms`
  (`crates/world-core/src/world.rs:63305`), which returns `(flat, mult)` = the `180 + 59` sum and the
  `168` product for a given caster aura slice and victim creature-type mask — precisely upstream's
  three consecutive `Unit.cpp:7332-7340` lines, kept together so the arms cannot drift again. It is
  consumed at all three damage sites: `world.rs:25058` (direct spell damage), `world.rs:28537`
  (`persistent_tick_damage`) and `aura_state.rs:404` (DoT apply, gated on `*kind == PERIODIC_DAMAGE`
  exactly as the flat fold already was). Operand order matches the direct arm verbatim
  (`spell_damage_done_mult * versus_mult * spell_damage_taken_mult`) so the two paths stay
  bit-identical. `MapState::creature_type_damage_mult` was deleted: it had no callers left, and two
  spellings of one predicate is how this class of bug survives.
  Murder scaling Rupture, and a Troll's Corruption on a beast, are now correct.
- **OPEN sub-item as originally filed (now closed above), kept for the record:** the third consumer
  is the periodic-damage apply fold in `crates/world-core/src/world/aura_state.rs:420`, which mirrors
  upstream `SpellAuras.cpp:3218` (`m_modifier.m_amount = caster->SpellDamageBonusDone(target, …)`
  computed once when the DoT lands). That file is outside this dispatch's ALLOWED_FILES, so the
  Murder-scales-Rupture case is still unported. Exact patch, `aura_state.rs:420-421`:
  ```rust
  // before
  let mult = world.spell_damage_done_mult(caster, school_bit)
      * world.sim.aura.spell_damage_taken_mult(target, school_bit);
  // after
  let mult = world.spell_damage_done_mult(caster, school_bit)
      * world.creature_type_damage_mult(caster, target)
      * world.sim.aura.spell_damage_taken_mult(target, school_bit);
  ```
  `creature_type_damage_mult` is a private method on `MapState` in the parent `world` module, so the
  child module `world::aura_state` can call it with no visibility change. It belongs inside the
  existing `*kind == PERIODIC_DAMAGE` shape — the sibling flat fold at `aura_state.rs:445` already
  gates on exactly that.
- **Suspected upstream bug:** none in aura 168 itself. Two adjacent observations recorded without
  action: (a) upstream's `SpellDamageBonusDone` also adds the flat `SPELL_AURA_MOD_DAMAGE_DONE_CREATURE`
  (59) by the same creature-type mask at `Unit.cpp:7340`, and the Rust spell path folds only 180 —
  a separate, unfiled gap for aura 59 on the spell side (the melee side has it at `world.rs:59698`);
  (b) `GetTotalAuraMultiplierByMiscMask` short-circuits on `!misc_mask` while its flat twin
  `GetTotalAuraModifierByMiscMask` returns `0` in the same case, so the two disagree in sign
  convention but agree in effect — the port matches both.
- Resolution: no upstream bug is claimed for aura 168; (a) was filed and fixed as F59, and (b) is
  agreed in effect. Nothing to change.

```
168	FIXED	spell_math.rs:440 damage_done_versus_mult + world.rs:63305 creature_type_done_terms; wired world.rs:25058, world.rs:28537, world.rs:59705, aura_state.rs:404; tests spell_math.rs:2440 + world.rs:63340	PERCENT (multiplicative) not flat; 19 carriers, 3229 live characters hold Troll Beast Slaying 20557; all four consumer sites wired 2026-08-01
```

## F59: aura 59 `SPELL_AURA_MOD_DAMAGE_DONE_CREATURE` was never folded into the spell-damage path [severity: minor]

Filed 2026-08-01 out of F58's "Suspected upstream bug" prose, where it would have been lost. Same
shape as F58 and the same root cause: the melee arm had it, the spell arm did not, so a name search
found the constant and reported the aura handled.

- **C++:** `src/game/Spells/SpellAuraDefines.h:194` pins the id by NUMBER —
  `SPELL_AURA_MOD_DAMAGE_DONE_CREATURE = 59` (between 58 `MOD_PERCENT_STAT` and 60
  `MOD_PACIFY`). The handler table entry is `HandleNoImmediateEffect`; the behaviour lives at the
  damage sites. `src/game/Entities/Unit.cpp:7340` (`SpellDamageBonusDone`, comment *"Add flat bonus
  from spellInfo damage creature"*):
  ```cpp
  DoneTotal += GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_DAMAGE_DONE_CREATURE, creatureTypeMask);
  ```
  and the melee twin at `Unit.cpp:7754`. It is a **FLAT** sum (`GetTotalAuraModifierByMiscMask`, not
  the `Multiplier` variant), landing in `DoneTotal`, which `SpellBonusWithCoeffs`
  (`Unit.cpp:7253-7290`) returns untouched — so it takes neither the spell's power coefficient nor
  its level penalty. Ordering inside that paragraph: `DoneTotal += 180`, then `DoneTotalMod *= 168`,
  then `DoneTotal += 59`; since 180 and 59 are both additive into the same accumulator and 168
  multiplies the whole, the order is immaterial and the port folds 180 and 59 into a single sum.
- **Rust:** only the melee arm. `MapState::melee_bonus_damage` (`world.rs:59696`) summed 59 by
  creature-type mask; the spell arms summed only 180 (`flat_spell_damage_versus`, aura 180) at
  `world.rs:25082`, `world.rs:28531` and `aura_state.rs:445`.
- **Difference:** a weapon carrying a Slayer enchant added its flat bonus to swings but not to
  spells or DoTs cast by the same character. A Lesser Beastslayer weapon was worth `+6` on a white
  hit and `0` on a Moonfire against the same beast.
- **Reachability (measured 2026-08-01, live `vanilla` schema + `data/dbc/SpellItemEnchantment.dbc`):**
  **59 carriers** — the whole Slayer line (Beast / Demon / Dragon / Elemental / Giant / Undead
  Slayer ranks 2635, 4631-4637, 4645-4652, 4661-4668, 4678-4688, 4697-4706, 4714-4723), the
  "Increased Damage - Beast" series 7590-7596, plus 7433, 7784, 13650, 13651. **None** is on
  `item_template.spellid_*` and none is in `character_spell`: every one arrives as a weapon
  ENCHANT. Decoding `SpellItemEnchantment.dbc` (layout `id, type[3], amount[3], amount2[3],
  spellid[3], …` per `DBCStructure.h:927`) gives **11 enchant ids** carrying an aura-59 spell —
  31, 188-194, 249, 853, 854 — of which **4 are player-craftable enchanting recipes**
  (7434 Imbue Weapon - Beastslayer, 7786 Enchant Weapon - Minor Beastslayer, 13653 Lesser
  Beastslayer, 13655 Lesser Elemental Slayer). Live holders on this realm: **0** of the 883
  permanently-enchanted `item_instance` rows carry one of the 11. So: reachable by any enchanter,
  currently unheld — priority low, existence not in question.
- **Resolution: FIXED 2026-08-01.** Folded into the shared `creature_type_done_terms`
  (`crates/world-core/src/world.rs:63305`) beside 180, and thereby wired at all three spell sites at
  once (`world.rs:25058`, `world.rs:28537`, `aura_state.rs:404`). The melee site keeps its own
  `modifier_total_masked` call — same numbers, and it is on the `MeleeDamageBonusDone` paragraph, not
  this one.
  Test: `world.rs:63340 the_by_creature_type_done_terms_add_the_flat_pair_and_multiply_the_percent`,
  which pins that 180 and 59 ADD (`48 + 30 = 78`) while 168 MULTIPLIES (`1.05`), and that a
  creature-type mask of `0` takes none of the three.

  Fail-first transcript — the helper written with only the 180 term, which is what the spell path
  did:
  ```
  thread 'world::tests::the_by_creature_type_done_terms_add_the_flat_pair_and_multiply_the_percent'
  panicked at crates/world-core/src/world.rs:63355:9:
  assertion `left == right` failed: 180 and 59 both add: 48 + 30
    left: 48
   right: 78
       Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1129 skipped
  ```
  After adding the aura-59 sum:
  ```
          PASS [   0.002s] (1/1) world-core world::tests::the_by_creature_type_done_terms_add_the_flat_pair_and_multiply_the_percent
  ```
- **Suspected upstream bug:** none.
- Resolution: none claimed, nothing to change.

```
59	FIXED	world.rs:63305 creature_type_done_terms (180 + 59 flat, 168 pct) + test world.rs:63340; wired world.rs:25058, world.rs:28537, aura_state.rs:404	FLAT by creature-type mask, outside the coefficient; 59 carriers, all weapon enchants via 11 SpellItemEnchantment ids, 4 craftable recipes, 0 live holders
```

## F60: aura 39 `SPELL_AURA_SCHOOL_IMMUNITY` never purged the invulnerability-cancelled buffs [severity: minor]

Filed 2026-08-01 out of F29's scoping prose, where it was recorded only as a note. This is the
"you drop the flag when you bubble" behaviour, and it is far more reachable than F29's own arm.

- **C++:** `Aura::HandleAuraModSchoolImmunity` (`classic/src/game/Spells/SpellAuras.cpp:2991-2998`):
  ```cpp
  target->ApplySpellImmune(this, IMMUNITY_SCHOOL, m_modifier.m_miscvalue, apply);
  // remove all flag auras (they are positive, but they must be removed when you are immune)
  if (GetSpellProto()->HasAttribute(SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT))
      target->RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_INVULNERABILITY_BUFF_CANCELS);
  ```
  Note three things, all checked by number: the attribute is `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT
  = 0x00008000` (`SpellDefines.h:81`), the flag is
  `AURA_INTERRUPT_FLAG_INVULNERABILITY_BUFF_CANCELS = 0x00200000` (`SpellDefines.h:383`), and this
  call takes **no `except`** and is **not gated on `apply`** — unlike the aura-37 sibling in F29,
  which has both.
- **Rust:** `MapState::handle_school_immunity_side_effects` (`world.rs:56545`) handled the
  `UNIT_FLAG_IMMUNE` bit and the threat suppression and nothing else. Grep confirms no other site
  purged interrupt flag `0x200000`.
- **Difference:** a WSG flag carrier who bubbled, Ice Blocked, took Blessing of Protection or
  Vanished kept the flag. In 1.12 that is a real exploit surface, not a cosmetic gap — it is the
  reason the flag carries the interrupt bit at all.
- **Reachability (measured 2026-08-01, live `vanilla.spell_template`):** **29 spells** carry aura 39
  together with `attributesex & 32768`, and they are the marquee defensive cooldowns:
  Divine Shield (642 / 1020 / 13874), Ice Block (11958 / 27619), Blessing of Protection
  (1022 / 5599 / 10278), Divine Protection (498 / 5573 / 13007), Divine Intervention (19753),
  **Vanish (24223)**, Anti-Magic Shield (24021), Seal of Protection (17177), Improved Blessing of
  Protection (23415), plus the creature/encounter rows (708, 4979, 6724, 8361, 12843, 12844, 13835,
  17624, 20544, 21859, 21892, 25282, 26787, 28995). The purged set is the same four flag auras as
  F29 — 21546, 23333, 23335, 29519, `aurainterruptflags = 3801088`.
- **Resolution: FIXED 2026-08-01.** `handle_school_immunity_side_effects` gained the `spell`
  argument and runs the purge at the top of the function — **before** the last-aura early-out, and on
  BOTH apply and remove, which is where and how upstream places it
  (`crates/world-core/src/world.rs:56575`, via `aura_state::interrupt_auras`, the no-exception form
  F29 added). No recursion: the flag auras carry aura 37, not 39, so removing them re-enters
  `aura_side_effects` on an arm that is gated on `apply`.
- **Suspected upstream bug:** the purge is unconditional on `apply`, so the flag is also dropped when
  the immunity ENDS — a player who picks up a flag while bubbled loses it the moment the bubble
  expires. Every sibling handler in the same file gates its purge on `apply` (aura 37 on
  `apply && IsPositive()`, aura 38 and 77 on `apply && Real && HasAttribute(...)`); only this one
  does not, which reads like an omission rather than intent. Replicated bug-for-bug and recorded
  here, not diverged from.
- Resolution: no longer replicated. The `INVULNERABILITY_BUFF_CANCELS` purge runs on apply only,
  matching vMaNGOS and the neighbouring purges. Upstream bug filed as U140 in
  `docs/porting/UPSTREAM_BUGS.md`; fixed in 497e445a.

```
39-purge	FIXED	world.rs:56575 handle_school_immunity_side_effects (spell arg + interrupt_auras before the early-out)	29 carriers incl. Divine Shield/Ice Block/BoP/Vanish; purges the 4 flag auras; upstream runs it on remove too (suspected bug, replicated)
```

## F61: the creature half of `HandleAuraGhost` has no field to write [severity: minor]
- C++: `src/game/Spells/SpellAuras.cpp:4396-4423` (`Aura::HandleAuraGhost`) —
  `target->SetVisFlags(UNIT_VIS_FLAG_GHOST)` / `RemoveVisFlags(...)` runs on ANY `Unit*`, before
  the `Player*` gate that owns the `PLAYER_FLAGS_GHOST` + water-walk half.
  `UNIT_VIS_FLAG_GHOST = 0x01` (`Unit.h:123`) lives in `UNIT_FIELD_BYTES_1` byte 3
  (`UpdateFields.h:126`, index `0x84 + OBJECT_END(6)` = 138).
- Rust: the F42 fix (`crates/world-core/src/world.rs:56313`) implements the player half in full.
  A creature holder gets nothing: `vis_flags` is a `Player`-only field
  (`crates/world-core/src/entities.rs:252`), `Creature` has no `UNIT_FIELD_BYTES_1` at all, and
  `update::creature_extra_fields` (`crates/world-core/src/update.rs`) never emits index 138.
- Difference: a creature under an aura-95 spell would not get the client's ghost shading. **Zero
  live reachability**: all three classic aura-95 carriers (8326, 9036, 10454) are
  `effectimplicittargeta1 = 1` (`TARGET_SELF`) player spells, and `character_spell` holds 0 rows
  for 9036 / 10454 (live `vanilla`, 2026-08-01). Nothing in the classic DB can reach it.
- Suggested fix: add `vis_flags: u8` to `Creature` and emit `UNIT_FIELD_BYTES_1` (index 138) from
  `creature_extra_fields` + the create block, then drop the player gate in the `AURA_GHOST` arm.
  Needs `crates/world-core/src/entities.rs` and `crates/world-core/src/update/`, which the aura
  dispatch does not own.
- Resolution: FIXED. Constants by number: `UNIT_FIELD_BYTES_1 = 0x84 + OBJECT_END(6) = 138`,
  `UNIT_BYTES_1_OFFSET_VIS_FLAGS = 3`, `UNIT_VIS_FLAG_GHOST = 0x01`; `SetVisFlags` is on `Unit`, above
  the `Player*` gate. `Creature` gained `vis_flags: u8`, the `AURA_GHOST` arm's
  `if let Some(Entity::Player(..))` became a `match` with a Creature arm, and the create block emits
  `set_unit_bytes_1(stand_state, 0, 0, vis_flags)` when EITHER is non-zero.
  Measured reachability is 0 (all three aura-95 carriers are TARGET_SELF player spells), so no live
  impact is claimed and the second test is a labelled green-on-arrival PIN, mutation-checked —
  reverting `object_create.rs` fails it with `left: None / right: Some(16777216)`.
  RED: `SetVisFlags(UNIT_VIS_FLAG_GHOST) runs before the Player* gate / left: 0 / right: 1`.
- The `UpdateMask::Player` trap was avoided WITHOUT adding a builder: the repo already had the right
  idiom, since `creature_stand_state` writes 138 through `raw::values_update` precisely because the
  typed `unit_bytes1_update` emits a Player mask ("it crashed reading a float as a pointer"). Factored
  into `broadcast_creature_bytes1`, which composes the whole word (`stand_state | vis_flags << 24`) —
  otherwise a stand-state change on a ghosted creature would have blanked byte 3, a bug the fix itself
  would have introduced. Note this is a WIRE-SHAPE change to `creature_stand_state`, not just a field
  addition; a no-op today because creature `vis_flags` is always 0.
- Trap avoided as instructed: `map_data_reads.rs:189`'s `is_ghost: false` untouched.

## F62: `.waterwalk` on a player sends BOTH the move opcode and the spline opcode [severity: minor]
- C++: `src/game/Entities/Unit.cpp:12830-12864` (`Unit::SetWaterWalk`). The client-controlled arm
  sends `SMSG_MOVE_WATER_WALK` / `SMSG_MOVE_LAND_WALK` to the controlling player's session **and
  `return`s**; only a non-client-controlled unit falls through to the
  `SMSG_SPLINE_MOVE_WATER_WALK` / `LAND_WALK` broadcast. Never both.
- Rust: `gm_set_water_walk` (`crates/world-core/src/world/gm_state.rs:47-67`) sends the move
  opcode to a player target and then *also* calls `creature_set_water_walk`, broadcasting the
  spline variant to every nearby client including the target's own.
- Difference: a `.waterwalk`'d player's client receives a spline-move packet the reference never
  sends it, and onlookers receive a spline toggle for a unit whose movement they learn from its
  own movement packets. Cosmetic today; a second, disagreeing spelling of "set water walking" is
  the real hazard.
- Fix: route it through `MapState::set_water_walk` (`crates/world-core/src/world.rs:34483`), which
  the F30/F42 fix added as the faithful port of `Unit::SetWaterWalk` — one call replaces the two.
  Blocked here: `crates/world-core/src/world/gm_state.rs` is not in this dispatch's file set.
- **FIXED (world.rs + gm_state.rs pass, 2026-08-01).** `Unit::SetWaterWalk` re-read at
  `Unit.cpp:12830-12864`: the client-controlled arm sends the MOVE pair and **`return`s** inside the
  `if (Player const* player = GetControllingPlayer())`, so the spline broadcast is reached only by a
  unit nobody is driving. All four opcodes re-checked BY NUMBER against `Opcodes.h`:
  `SMSG_MOVE_WATER_WALK = 0x0DE` (:260), `SMSG_MOVE_LAND_WALK = 0x0DF` (:261),
  `SMSG_SPLINE_MOVE_WATER_WALK = 0x309` (:815), `SMSG_SPLINE_MOVE_LAND_WALK = 0x30A` (:816).
- The fix is a DELETION (rule 4): `gm_set_water_walk` is gone from
  `crates/world-core/src/world/gm_state.rs`, and the `.waterwalk` arm
  (crates/world-core/src/world.rs:48711) calls `MapState::set_water_walk` — the single existing port
  of the whole client-controlled split.
- Fail-first transcript (RED, against unfixed code):
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(waterwalk_command_keeps_no_second)'
  FAIL world::gm_state::tests::the_waterwalk_command_keeps_no_second_spelling_of_set_water_walk
    panicked at crates/world-core/src/world/gm_state.rs:1097:9:
    the GM water-walk command re-spells the move opcode instead of calling
      MapState::set_water_walk, which already ports the whole client-controlled split
  ```
- GREEN:
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(waterwalk_command_keeps_no_second)'
      PASS world::gm_state::tests::the_waterwalk_command_keeps_no_second_spelling_of_set_water_walk
  ```
  The guard is a source scan of `gm_state.rs` with the needles assembled at runtime, so it cannot
  match its own assertions; it fails the build if a second spelling is ever reintroduced.
- Resolution: FIXED — `gm_set_water_walk` deleted (crates/world-core/src/world/gm_state.rs), the
  command routed through `MapState::set_water_walk` (crates/world-core/src/world.rs:48711), pinned
  by `the_waterwalk_command_keeps_no_second_spelling_of_set_water_walk`.

## F63: an aura mount can displace a taxi / GM mount — the `IsMounted()` guard is unrepresentable [severity: minor]
- C++: `src/game/Entities/Unit.cpp:8030-8045` (`Unit::Mount`) opens with
  `if (!displayid || (IsMounted() && aura && uint32(aura->GetAmount()) != GetMountID())) return
  false;` — commented *"Custom mount (non-aura such as taxi or command) overwrites aura mounts"*.
  A mount spell cast while a taxi/`.mount` model is up is refused outright.
- Rust: the `AURA_MOUNTED` arm (`crates/world-core/src/world.rs:56273`) ports the `!displayid`
  half but not the `IsMounted()` half, because `UNIT_FIELD_MOUNTDISPLAYID` is not stored: it is
  re-derived from the live aura book by `MapState::active_mount_display`
  (`world.rs:58088`), so a taxi/GM mount — which writes the field directly at `world.rs:34237`,
  `:47602`, `:48163`, `:49586` — is invisible to it.
- Difference: a mount spell landing during a taxi flight (or over a `.mount` model) replaces the
  model instead of being refused. Low reachability — `cast_state.rs:617` already rejects casting
  while a mount aura holds, and the client blocks mounting in flight — but a scripted/triggered
  cast is not gated.
- Suggested fix: store the mount display on the entity (a `mount_display: u32` on `Player` /
  `Creature`) so the taxi/GM writers and the aura writer share one source of truth, then port the
  guard. Needs `crates/world-core/src/entities.rs`, outside this dispatch's file set.
- Resolution: FIXED — premise verified at `Unit.cpp:8029-8033`, including `IsMounted() = !!GetMountID()`
  (`Unit.h:1463`). New `MapData.custom_mount_display: HashMap<ObjectGuid, u32>` supplies the
  `GetMountID()` the port's derived aura half cannot: written by `set_custom_mount` (the one
  `Unit::Mount(displayid, nullptr)` path — `.mount`, `.dismount`, `.modify mount`, `.gm mountup`,
  `creature_mount`) and by `begin_taxi_flight`; cleared by `land_taxi`, session teardown and
  `remove_temp_summon`. The `AURA_MOUNTED` apply arm now `continue`s when `current_mount_display(holder)`
  is non-zero and differs from the incoming model.
  RED: `a non-aura mount must be recorded, or IsMounted() has nothing to read / left: 0 / right: 2410`.
- Bug-for-bug and commented rather than "fixed": `Unit::Unmount` carries no "was this mine?" check, so
  an aura mount ENDING still zeroes a taxi or command model.
- Resolution: no longer replicated. `Unit::Unmount(const Aura* aura)` takes the aura and never reads
  it; the `AURA_MOUNTED` removal arm now leaves a taxi or command model that is not the aura's own in
  place, the counterpart of `Unit::Mount`'s guard. Upstream bug filed in
  `docs/porting/UPSTREAM_BUGS.md` (An ending mount aura dismounts a taxi or command mount); test
  `an_ending_mount_aura_leaves_a_command_mount_up`.
- This finding was blocked twice before on a missing test seam. `NpcStore::with_creature_displays` and
  `TestMap::with_creature_displays` now exist. The reusable lesson is recorded on them: a default
  `NpcStore` answers 0 for every entry, and 0 is indistinguishable from "row not found", so any branch
  that must first resolve a model was unreachable and a test written against it passed green whether the
  code was fixed or not — the same class of trap as `Dbc::empty()`.


## F64: aura 147 `MECHANIC_IMMUNITY_MASK`'s purge half is unported — only its check landed [severity: minor]

Filed 2026-08-03 by the evidence audit of `#F52`, whose scope was the *check* half and which holds.

- **C++:** `AuraHandler[147] = &Aura::HandleModMechanicImmunityMask`
  (`classic/src/game/Spells/SpellAuras.cpp:2951-2959`) is two statements, and the second is a comment
  saying where the first half of the behaviour lives:
  ```cpp
  void Aura::HandleModMechanicImmunityMask(bool apply, bool /*Real*/)
  {
      uint32 mechanic  = m_modifier.m_miscvalue;
      if (apply && GetSpellProto()->HasAttribute(SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT))
          GetTarget()->RemoveAurasAtMechanicImmunity(mechanic, GetId());
      // check implemented in Unit::IsImmuneToSpell and Unit::IsImmuneToSpellEffect
  }
  ```
  `Unit::RemoveAurasAtMechanicImmunity(mechMask, exceptSpellId)` (`Unit.cpp`) walks the holder's
  aura map and drops every holder whose `HasMechanicMask(mechMask)` matches, skipping the applying
  spell and any `SPELL_ATTR_NO_IMMUNITIES` carrier. The scalar sibling `Aura::HandleModMechanicImmunity`
  (row 77, `SpellAuras.cpp:2941-2948`) makes the same call with `1 << (misc - 1)`.
- **Rust:** the check half is ported and correct — `aura_mechanic_immune`
  (`crates/world-core/src/world/spell_math.rs:646`) folds both `MECHANIC_IMMUNITY` (77) and
  `MECHANIC_IMMUNITY_MASK` (147), consulted from `spell_mechanic_immune` and `effect_immune_mask`
  (see `#F1` and `#F52`). The purge half is not: `spell_cancels_aura_effect`
  (`crates/world-core/src/world/spell_math.rs:571-621`), which is the port's
  `RemoveAurasAtMechanicImmunity` equivalent, matches on `STATE_IMMUNITY` (38), `SCHOOL_IMMUNITY`
  (39), `DISPEL_IMMUNITY` (41) and `MECHANIC_IMMUNITY` (77) — there is **no `147` arm**, so a
  bitmask-form immunity applying strips nothing.
- **Difference:** casting an aura-147 spell leaves the crowd control it grants immunity to in place,
  where upstream cancels it on apply. The scalar row 77 is unaffected.
- **Reachability:** 1 carrier in 1.12 — Blue Dragon Immunity (PT) 18747, misc `817`
  (charm | fear | grip | silence | sleep) — a creature/encounter spell with `reach = 0` per this
  report's own measurement. Priority is therefore low; per the corpus rule, `reach = 0` orders the
  work and does not close it.
- **Suggested fix:** add a `MECHANIC_IMMUNITY_MASK => bit_of(cc.mechanic) & misc != 0 ||
  bit_of(cc_effect_mechanic) & misc != 0` arm to `spell_cancels_aura_effect`, reusing the same
  1-based `1 << (mechanic - 1)` shift `aura_mechanic_immune` already guards with `checked_shl`
  (confirmed at `Unit.cpp:7653` and `:7681`).
- Resolution: fixed — **but this finding's suggested remedy would have introduced a divergence, and
  its "the scalar row 77 is unaffected" claim is refuted.** It said to add a `147` arm to
  `spell_cancels_aura_effect` (`spell_math.rs:578`). That function is the port of
  `SpellCancelsAuraEffect` (`SpellMgr.h:401`), which I verified has exactly four arms —
  `STATE_IMMUNITY`, `SCHOOL_IMMUNITY`, `DISPEL_IMMUNITY`, `MECHANIC_IMMUNITY` — and **no 147**. It is a
  cast-permission check reached from `CheckCasterAuras`, not a purge.
  The real gap is `Unit::RemoveAurasAtMechanicImmunity` (`Unit.cpp:10898`), called on apply by **both**
  `HandleModMechanicImmunity` (77) and `HandleModMechanicImmunityMask` (147) — two callers, confirmed
  at `SpellAuras.cpp:2945` and `:2956`. Neither was ported, so 77 was equally affected.
- Measured, and it changes what is worth fixing: **56 of 73** aura-77/147 carriers set
  `IMMUNITY_PURGES_EFFECT` — Blessing of Freedom 1044 (misc 7 root + 11 snare), Blink 1953 (misc 12
  stun + 7 root), Will of the Forsaken 7744 (misc 1/5/10) — over **246 spells** carrying root or
  snare. The one **147** carrier, Blue Dragon Immunity 18747, has `attributesex = 0`, so **147's own
  half cannot fire on 1.12 data at all**: a 147-only arm would have been dead code, which is precisely
  what the finding asked for.
- RED: `left: [80101, 80102, 80103, 80104, 80105]`, `right: [80103, 80104, 80105]` — the spell-wide
  root and the per-effect snare both go.
- Upstream bug replicated and documented in-code: `SpellAuraHolder::HasMechanicMask` shifts
  `1 << (Mechanic - 1)` with no zero guard, so `Mechanic == 0` shifts by 31. Unobservable on 1.12
  (max mechanic 31 = bit 30); guarded with `checked_shl` rather than reproduced as UB.
- Resolution: not replicated (the "replicated" above means only "documented"): `checked_shl` makes a
  mechanic of 0 match nothing. Filed in `docs/porting/UPSTREAM_BUGS.md` (Mechanic bit shifts have no
  range guard). No code change.
