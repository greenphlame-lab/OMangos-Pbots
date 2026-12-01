---
area: spells — effect dispatch coverage
slice: SpellEffects.cpp SpellEffectHandler table (effect dispatch coverage)
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (frontmatter added 2026-08-03 — this report declared findings with no frontmatter, so neither status check could ever fire on it; the status is derived from its own findings, re-derive if you touch them)
checked: 2026-08-03
---

# Dispatch coverage — `SPELL_EFFECT_*` (closed-table audit)

2026-08-01. Every row of upstream's closed dispatch table `pEffect SpellEffects[MAX_SPELL_EFFECTS]`
(`classic/src/game/Spells/SpellEffects.cpp:59-191`) checked against this port. An unhandled effect id
does not error here — it falls to `log_unported_effect` and silently does nothing, so this is the one
class of divergence that cannot be found by reading the Rust alone.

Oracle: `../mangos-classic`.
Live DB: `postgres://mangos@127.0.0.1:5432/mangos`, schema `vanilla` (`spell_template`, 22 374 rows).

## Headline

| | count |
|---|---|
| Table rows (`MAX_SPELL_EFFECTS`) | 130 |
| `EffectNULL` / `EffectUnused` (not real handlers) | 22 |
| **Real handlers** | **108** |
| handled | 92 |
| partial | 6 |
| absent | 10 |
| absent **with a live reachability path** | 6 |
| absent with zero reachable rows | 4 |

`not-applicable`: **zero**. Nothing here is excused on rarity — the six documented `◌` rows from
`docs/porting/M4I_AUDIT.md` are counted as *handled via an equivalent path*, with the doc line quoted
in the handled table, not as "not applicable".

## Absent and partial, ranked by reachable spell count

"reachable" = the spell id appears in `npc_trainer` / `npc_trainer_template`, `playercreateinfo_spell`,
`pet_spell`, `petcreateinfo_spell`, `creature_spell_list`, `creature_template_spells`,
`item_template.spellid_1..5`, `npc_spellclick_spells`, `spell_area`, `spell_learn_spell`, or another
spell's `effecttriggerspell1..3`. `chars` = rows in the live `vanilla.character_spell` (spells real
characters on this realm actually know).

| id | name | C++ handler | spells | reachable | chars | verdict | example | what upstream does |
|---|---|---|---|---|---|---|---|---|
| 3 | DUMMY | `EffectDummy` | 883 | 290 | — | partial | 1454 Life Tap | Giant per-spell-id switch. Port dispatches (`world.rs:22556` → `dummy_effect` `world.rs:23180`) but only ports named ids; the rest skip-log. Gap is inner-switch coverage, not dispatch. |
| 77 | SCRIPT_EFFECT | `EffectScriptEffect` | 322 | 117 | — | partial | 20271 Judgement | Same shape: dispatched at `world.rs:22643` → `script_effect` `world.rs:23546`, per-spell arms only. |
| 35 | APPLY_AREA_AURA_PARTY | `EffectApplyAreaAura` | 161 | 124 | — | partial | 465 Devotion Aura (and every paladin aura / hunter aspect-share) | Upstream keeps a persistent `AreaAura` re-collected every tick. Port (`world.rs:22277`) applies once at cast to party+pets in radius; mid-duration range/group changes are never re-evaluated (self-declared "faithful-lite" in the arm's own comment). |
| 9 | HEALTH_LEECH | `EffectHealthLeech` | 49 | 31 | **283** | **absent** | **6789 / 17925 / 17926 Death Coil** | Instant leech: `SpellNonMeleeDamageLog` for `damage`, clamp to target health, then heal the caster `damage × EffectMultipleValue` through `SpellHealingBonusTaken`+`DealHeal`. Port has only *aura* 53 (`tick_periodic_leech`, `world.rs:25599`) — a different thing. **Death Coil is `effect1=9` + `effect2=6` (horror), so in this port Death Coil deals no damage and heals nothing; only the 3 s horror lands.** 17 creature spells too (Blood Leech, Fatal Bite, Touch of Death, Soul Drain, Draining Blow, 28412 Naxx Death Coil). |
| 16 | QUEST_COMPLETE | `EffectQuestComplete` | 51 | 21 | 0 | **absent** | 17045 Dawn's Gambit (item 12368) | `Player::AreaExploredOrEventHappens(EffectMiscValue)` — credits the quest outright. 20 of these are `item_template.spellid_*` quest items (5099 Flawed Power Stone, 7211 Devilsaur Barb, 16989 Scourge Banner, 19719 Shrine Bauble, 10459 Sathrah's Sacrifice, 11547 Nimboya's Laden Pike, 16028 Eggscilloscope Prototype, …). The port only credits `ReqSpellCast`/cast-on-GO objectives, so an item whose objective is the *effect* never completes. |
| 57 | LEARN_PET_SPELL | `EffectLearnPetSpell` | 73 | 0 | 0 | absent | 7832 Firebolt (teach) | Spends the pet's training points and `pet->learnSpell(EffectTriggerSpell)`, then `PetSpellInitialize`. Zero reachable rows on this realm (the warlock demon-training "teach" wrappers are pre-1.2 leftovers here) — priority low, existence still a gap. Port's `LEARN_SPELL` arm (`world.rs:22420`) is player-only. |
| 74 | SUMMON_TOTEM | `EffectSummonTotem` | 12 | 12 | 0 | **absent** | 8832 Ward of Zanzil, 11086 Ward of Zum'rah, 12506 Atal'ai Skeleton Totem | Same handler as 87–90 but with `slot = TOTEM_SLOT_NONE`: no old-totem unsummon, angle 0. The port's arm is `kind @ TOTEM_SLOT_FIRST..=TOTEM_SLOT_LAST` = **87..=90** (`world.rs:22708`), so 74 falls straight through. All 12 are reachable (4 on items, 5 creature-cast, 3 triggered) — these dungeon wards/totems never spawn. |
| 7 | ENVIRONMENTAL_DAMAGE | `EffectEnvironmentalDMG` | 8 | 0 (8 GO-linked) | 0 | **absent** | 23485 Big Bonfire Damage, 20533/20676 Intense Heat, 21650 Building Fire | Recomputes `damage` from `CalculateSimpleValue`, runs absorb/resist, sends `SendSpellNonMeleeDamageLog`, then `Player::EnvironmentalDamage(DAMAGE_FIRE)`. All 8 ids appear in `gameobject_template` data fields (bonfires / fire traps), so they are world-reachable even though no unit table casts them. `crates/world-core/src/environment.rs` is the *terrain* lava/drown path and is unrelated. |
| 123 | SEND_TAXI | `EffectSendTaxi` | 6 | 2 | 0 | **absent** | 27998 / 28001 Flight Path | `Player::ActivateTaxiPathTo(EffectMiscValue, spellId)`. `taxi_state.rs:275 activate_taxi` exists but has no spell-effect caller; id 123 appears only as positivity + default-target metadata (`spells.rs:2349`, `spells.rs:863`). |
| 11 | BIND | `EffectBind` | 3 | 0 | 0 | partial | 3286 Bind | Sets the home bind + `SMSG_BINDPOINTUPDATE`/`SMSG_PLAYERBOUND`. Port implements the behaviour only on the innkeeper gossip path (`world.rs:50063 binder_activate`, reached from the gossip opcode at `world.rs:15116`); a cast of 3286 by any other route binds nothing. |
| 69 | DISTRACT | `EffectDistract` | 3 | 1 | **350** | **absent** | **1725 Distract** (rogue, `damage=9` s) | Clears `UNIT_STAT_MOVING`, `MoveDistract(damage × 1000)`, faces the unit at the cast destination, logs `SPELL_EFFECT_DISTRACT`. The rogue ability is known by 350 characters on this realm and currently does nothing. (`assist_distracted` in `world.rs:16772` is the creature flee-assist hold — unrelated.) |
| 117 | SPIRIT_HEAL | `EffectSpiritHeal` | 1 | 1 | 0 | partial | 22012 Spirit Heal | Resurrects a dead player holding aura 2584, spawns corpse bones, reloads a hunter pet. The port covers the *behaviour* through two other paths — `resurrect_ops::spirit_healer_activate` (gossip) and the BG `spirit_healer_queue` pulse (`battlegrounds.rs:977`) — and `gossip_state.rs:924` explicitly documents skipping "the spell-visual indirection". The effect id itself is never dispatched. |
| 102 | DISMISS_PET | `EffectDismissPet` | 1 | 1 | 0 | partial | 2641 Dismiss Pet | Unsummons a live pet. Port routes exactly one hardcoded id through the **dummy** arm (`world.rs:23195` `2641 => self.dismiss_pet(caster)`), not through effect 102; any other 102 spell would no-op. Pet-bar dismiss (`pet_ops.rs:69`) is a separate opcode path. |
| 120 | TELEPORT_GRAVEYARD | `EffectTeleportGraveyard` | 2 | 0 | 0 | absent | 24237 Graveyard Teleport | `Player::RepopAtGraveyard()`, battleground maps only. Port's graveyard teleport is opcode-driven (`resurrect_ops::spirit_healer_activate`, `graveyard_db.rs:24`). |
| 70 | PULL | `EffectPull` | 1 | 0 | 0 | absent (no-op parity) | 15051 Distract Move | **Upstream's handler is itself a stub** — `// TODO: create a proper pull towards distract spell center` + `DEBUG_LOG("WORLD: Spell Effect DUMMY")`. Porting it means porting nothing; listed for completeness only. |
| 125 | MODIFY_THREAT_PERCENT | `EffectModifyThreatPercent` | 0 | 0 | 0 | absent | *(no `spell_template` row carries effect 125)* | `getThreatManager().modifyThreatPercent(m_caster, damage)`. Port has `world.rs:2842 modify_threat_pct` but it is a content-script `ctx` helper only (Onyxia, BWL, MC, Scholo, AQ40, Dustwallow, spell_scripts) — the generic effect is not dispatched. Zero rows in 1.12 data; priority is bookkeeping, not behaviour. |

### The three that matter most

1. **9 HEALTH_LEECH** — Death Coil (3 ranks, 283 character rows) deals **zero damage and zero
   self-heal**; only its horror aura lands. Plus 17 creature abilities.
2. **16 QUEST_COMPLETE** — 20 quest items whose objective is the effect itself can never be
   completed.
3. **74 SUMMON_TOTEM** — all 12 rows reachable; slot-less dungeon totems/wards never spawn because
   the port's range is `87..=90`.

## Handled — where the Rust is

Primary dispatch: `apply_world_effects`, `crates/world-core/src/world.rs:22070-22893`
(`match effect` at `:22275`, fallthrough `log_unported_effect` at `:22871`, warn at `:23897`).
It is the *only* generic effect dispatch in the tree; the sites below are the pre/post-dispatch
pipeline stages that consume the remaining ids.

| id | name | Rust |
|---|---|---|
| 1 | INSTAKILL | `world.rs:49146` `try_instakill` (called from `land_spell` `world.rs:24285`) |
| 2 | SCHOOL_DAMAGE | `spells.rs:2478` `EFFECT_SCHOOL_DAMAGE => outcome.school_damage += …` |
| 5 | TELEPORT_UNITS | `world.rs:37999` `teleport_units` (cast-success path; no-op arm at `world.rs:22276`) |
| 6 | APPLY_AURA | `world/aura_state.rs:318` `apply_spell_auras` (called `world.rs:24870`) |
| 8 | POWER_DRAIN | `world.rs:22757` `effect_power_drain` |
| 10 | HEAL | `spells.rs:2479` |
| 17 | WEAPON_DAMAGE_NOSCHOOL | `spells.rs:2480` |
| 18 | RESURRECT | `world/resurrect_ops.rs:488` `try_resurrect_offer` |
| 19 | ADD_EXTRA_ATTACKS | `world.rs:22617` |
| 20 | DODGE | `world.rs:22220` `SILENT` — upstream `EffectEmpty`; M4I: "◌ the combat table reads the known-spell set" |
| 21 | EVADE | not in `SILENT`, so it warns once and does nothing — behaviourally identical to upstream `EffectEmpty`. Cosmetic only: add `21` to the `SILENT` array at `world.rs:22220` |
| 22 | PARRY | `update/player_create.rs:170` `can_parry` (class + main-hand derived); M4I `◌` row |
| 23 | BLOCK | `update/player_create.rs:173` `can_block` (spell 107 + shield); M4I `◌` row |
| 24 | CREATE_ITEM | `world.rs:22425` |
| 25 | WEAPON | `SILENT`; M4I: "◌ marker effect on proficiency spells" |
| 26 | DEFENSE | `SILENT`; M4I `◌` row |
| 27 | PERSISTENT_AREA_AURA | `world.rs:22759` |
| 28 | SUMMON | `world.rs:22581` `summon_guardian` |
| 29 | LEAP | `world.rs:22587` `leap_forward` |
| 30 | ENERGIZE | `spells.rs:2496` |
| 31 | WEAPON_PERCENT_DAMAGE | `spells.rs:2487` |
| 32 | TRIGGER_MISSILE | `world.rs:22447` (shares the `TRIGGER_SPELL` arm; the missile travel delay is not modelled — 2 rows, 0 reachable) |
| 33 | OPEN_LOCK | `world.rs:22662` `open_lock` |
| 34 | SUMMON_CHANGE_ITEM | `world/cast_state.rs:1131` `try_summon_change_item` (cast-item scoped, hence `SILENT` in the per-target loop) |
| 36 | LEARN_SPELL | `world.rs:22420` |
| 37 | SPELL_DEFENSE | `SILENT`; upstream `EffectEmpty` |
| 38 | DISPEL | `world.rs:22490` |
| 39 | LANGUAGE | `SILENT`; M4I: "◌ languages ride the skill rows" |
| 40 | DUAL_WIELD | `inventory.rs:223` `can_dual_wield` (reads spell 674); M4I: "◌ combat already reads spell 674" |
| 41 | SUMMON_WILD | `world.rs:22583` |
| 42 | SUMMON_GUARDIAN | `world.rs:22581` |
| 43 | TELEPORT_UNITS_FACE_CASTER | `world.rs:22813` |
| 44 | SKILL_STEP | `world.rs:22743` |
| 45 | ADD_HONOR | `world.rs:22812` `effect_add_honor` |
| 46 | SPAWN | `SILENT` — upstream only clears `UNIT_FLAG_SPAWNING` for 15750/26262; creatures here spawn ready |
| 47 | TRADE_SKILL | `SILENT` — upstream body is entirely commented out; M4I: "47 is a no-op in the reference too" |
| 50 | TRANS_DOOR | `world.rs:22688` |
| 53 | ENCHANT_ITEM | `world.rs:22736` |
| 54 | ENCHANT_ITEM_TEMPORARY | `world.rs:22728` |
| 55 | TAMECREATURE | `world.rs:22593` `tame_creature` |
| 56 | SUMMON_PET | `world.rs:22575` |
| 58 | WEAPON_DAMAGE | `spells.rs:2480` |
| 59 | OPEN_LOCK_ITEM | `world.rs:22662` (shares the `OPEN_LOCK` arm, as upstream shares the handler) |
| 60 | PROFICIENCY | `inventory.rs:189-207` (equip gate via the known-skill line); M4I: "◌ proficiency lives in the known-spell set" |
| 61 | SEND_EVENT | `world.rs:22666` |
| 62 | POWER_BURN | `world.rs:22758` `effect_power_burn` |
| 63 | THREAT | `world.rs:22505` |
| 64 | TRIGGER_SPELL | `world.rs:22447` |
| 67 | HEAL_MAX_HEALTH | `world.rs:24805` (folded into `outcome.heal` so it rides the shared heal pipeline) |
| 68 | INTERRUPT_CAST | `world.rs:22474` |
| 71 | PICKPOCKET | `world.rs:22661` |
| 72 | ADD_FARSIGHT | `world.rs:22707` `effect_add_farsight` |
| 73 | SUMMON_POSSESSED | `world.rs:22864` |
| 75 | HEAL_MECHANICAL | `spells.rs:2479` (shares the heal arm) |
| 76 | SUMMON_OBJECT_WILD | `world.rs:22702` |
| 78 | ATTACK | `SILENT`; upstream `EffectUnused` (M4I: "◌ auto-attack toggle is opcode-driven") |
| 79 | SANCTUARY | `world.rs:22816` `effect_sanctuary` |
| 80 | ADD_COMBO_POINTS | `spells.rs:2500` |
| 83 | DUEL | `world.rs:22553` |
| 84 | STUCK | `world.rs:22533` |
| 85 | SUMMON_PLAYER | `world.rs:22384` `offer_summon` |
| 86 | ACTIVATE_OBJECT | `world.rs:22408` |
| 87–90 | SUMMON_TOTEM_SLOT1..4 | `world.rs:22708` `kind @ TOTEM_SLOT_FIRST..=TOTEM_SLOT_LAST` → `summon_totem` (`world.rs:34411`) |
| 92 | ENCHANT_HELD_ITEM | `world.rs:22862` |
| 94 | SELF_RESURRECT | `world.rs:22385` |
| 95 | SKINNING | `world.rs:22663` |
| 96 | CHARGE | `world.rs:22660` `charge_to` |
| 97 | SUMMON_CRITTER | `world.rs:22863` |
| 98 | KNOCK_BACK | `world.rs:22589` |
| 99 | DISENCHANT | `world.rs:22665` |
| 100 | INEBRIATE | `world.rs:22595` |
| 101 | FEED_PET | `world.rs:22383` |
| 103 | REPUTATION | `world.rs:22772` |
| 104–107 | SUMMON_OBJECT_SLOT1..4 | `world.rs:22865` `kind @ SUMMON_OBJECT_SLOT_FIRST..=SUMMON_OBJECT_SLOT_LAST` |
| 108 | DISPEL_MECHANIC | `world.rs:22817` |
| 109 | SUMMON_DEAD_PET | `world.rs:22395` |
| 110 | DESTROY_ALL_TOTEMS | `world.rs:22727` |
| 111 | DURABILITY_DAMAGE | `world.rs:22836` |
| 112 | SUMMON_DEMON | `world.rs:22585` |
| 113 | RESURRECT_NEW | `world/resurrect_ops.rs:488` (`EFFECT_RESURRECT_NEW = 113`, flat health/mana branch at `:511`) |
| 114 | ATTACK_ME | `world.rs:24878` `apply_taunt` (in `land_spell`, not the per-effect loop) |
| 115 | DURABILITY_DAMAGE_PCT | `world.rs:22849` |
| 116 | SKIN_PLAYER_CORPSE | `world.rs:22664` `removed_insignia` |
| 118 | SKILL | `SILENT` — upstream body is a bare `DEBUG_LOG`; skill arrives at learn time via `grant_spell_skills` (`world.rs:46304`); M4I `✔` row |
| 119 | APPLY_AREA_AURA_PET | `world.rs:22342` |
| 121 | NORMALIZED_WEAPON_DMG | `spells.rs:2480` |
| 124 | PLAYER_PULL | `world.rs:22591` `pull_towards` |

`SILENT` array (`world.rs:22220`): `60, 25, 39, 40, 78, 37, 20, 22, 23, 26, 49, 47, 118, 46, 34, 0`.
No-op arm (`world.rs:22276`): `2 | 5 | 6 | 10 | 17 | 30 | 31 | 58 | 121 | HEAL_MAX_HEALTH | HEAL_MECHANICAL`.
(`49 DETECT` and `78 ATTACK` are `EffectUnused` upstream, so they are not counted among the 108.)

## How I verified

1. **Table extraction** — `sed -n '61,190p' src/game/Spells/SpellEffects.cpp` parsed into
   `id|SPELL_EFFECT_*|handler|comment`; 130 rows, 108 with a handler that is neither `EffectNULL`
   nor `EffectUnused` (6 of the 108 are `EffectEmpty`, upstream's own explicit no-op).
2. **Handler bodies read** for every id classified absent/partial plus the six `EffectEmpty`/marker
   ids, so the "what upstream does" column is quoted behaviour, not inferred from the name.
3. **Rust located by id and by symbol** — the port has no shared `SPELL_EFFECT_*` enum; ids appear as
   local `const … : i32 = N` with an `upstream:` tag. Both a numeric sweep of the `match effect` arms
   in `apply_world_effects` and a symbol sweep for the upstream handler names
   (`EffectDistract`, `EffectSendTaxi`, `EffectSpiritHeal`, `EffectQuestComplete`,
   `EffectLearnPetSpell`, `EffectModifyThreatPercent`, `EffectTeleportGraveyard`, `EffectHealthLeech`,
   `EffectEnvironmentalDMG`, `EffectDismissPet`, `EffectPull`, `EffectSummonTotem`, `EffectBind`)
   across `crates/world-core/src` + `crates/content/src` were run; the second sweep confirms none of
   the absent ids has a provenance tag anywhere.
4. **Reachability measured, not estimated** — `psql -X postgres://mangos:mangos@127.0.0.1:5432/mangos`,
   schema `vanilla`. A `reach` view unions `npc_trainer`, `npc_trainer_template`,
   `playercreateinfo_spell`, `pet_spell`, `petcreateinfo_spell.spell1..4`,
   `creature_spell_list.spellid`, `creature_template_spells.spell1..10`,
   `item_template.spellid_1..5`, `npc_spellclick_spells.spell_id`, `spell_area.spell`,
   `spell_learn_spell.{entry,spellid}` and `spell_template.effecttriggerspell1..3`; an `eff` view
   unpivots `effect1/2/3`. Counts are `count(DISTINCT id)` per effect id. `chars` is a separate count
   against the live `vanilla.character_spell` — spells characters on this realm actually know.
   `gameobject_template.data0..23` was scanned separately for GO-cast reachability (this is how
   effect 7 was found reachable despite 0 rows in the unit tables).
5. **Porting docs checked** for recorded divergences: `docs/porting/M4I_AUDIT.md` (the `◌` rows quoted
   above) and `docs/porting/UPSTREAM_SYNC.md` (no `SpellEffects.cpp` row, no "Missing — owners"
   entry covering any effect id). No id was excused on rarity.

## Could not determine

- **Inner coverage of 3 DUMMY and 77 SCRIPT_EFFECT.** Both dispatch correctly; upstream's bodies are
  hundred-arm switches on spell id. Enumerating which of the 883 / 322 spell ids have a matching arm
  in `dummy_effect` / `script_effect` is a separate audit and was not attempted — the "reachable"
  numbers for those two rows are therefore an upper bound on the gap, not a measurement of it.
- **Family sub-arms of 2 SCHOOL_DAMAGE.** `EffectSchoolDMG` carries per-family damage rewrites
  (Bloodthirst AP scaling, Shield Slam block value, Conflagrate consuming Immolate, Meteor split,
  Thundercrash). The port's `spells.rs:2478` arm computes the base value; whether each of those
  rewrites exists elsewhere was not checked here.
- **Effect 125 in `Spell.dbc`.** `vanilla.spell_template` (22 374 rows, the DBC dump this server
  reads) has no row with effect 125 in any slot. `data/dbc/Spell.dbc` was not parsed independently to
  confirm, so "0 spells" reflects the live DB, not a byte-level DBC read.
- **GO-cast reachability precision.** `gameobject_template.data0..23` are untyped ints, so matching a
  spell id against them can collide with non-spell values. The 8 effect-7 hits are all plausible
  bonfire/fire-trap spells; the lone effect-57 hit is almost certainly a coincidence and was not
  counted as reachable.

# Findings

## F1: effect 9 `SPELL_EFFECT_HEALTH_LEECH` is not dispatched [severity: major]
- C++: src/game/Spells/SpellEffects.cpp (`EffectHealthLeech`) — Instant leech: SpellNonMeleeDamageLog for `damage`, clamp to target health, then heal the caster `damage x EffectMultipleValue` through SpellHealingBonusTaken + DealHeal. The port has only AURA 53 (`tick_periodic_leech`), which is a different mechanic.
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: Death Coil (6789/17925/17926) is `effect1=9` + `effect2=6`, so in this port it deals NO damage and heals the caster NOTHING — only the 3s horror lands. 17 creature spells too (Blood Leech, Fatal Bite, Touch of Death, Soul Drain, Naxx Death Coil 28412).
- Reachability: 49 spells / 31 reachable / 283 character_spell rows (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectHealthLeech` into the effect dispatch.
- Resolution: FIXED — effect 9 is dispatched today. `EFFECT_HEALTH_LEECH = 9` in `crates/world-core/src/spells.rs` (checked by number: `&Spell::EffectHealthLeech` is row 9 of `pEffect SpellEffects[]`), folded into direct damage by the `EFFECT_SCHOOL_DAMAGE | EFFECT_HEALTH_LEECH => outcome.school_damage += value.max(0).cast_unsigned()` arm so it rides the full bonus/crit/resist/absorb/threat/proc/log pipeline that `SpellNonMeleeDamageLog` is; `MapState::apply_health_leech` in `crates/world-core/src/world.rs` then pays the caster `dealt × EffectMultipleValue` through `healing_taken_mult`, after the damage log and gated on `IsAlive()`, with `dealt` capped by `leech_cap` — the victim's health read BEFORE the hit, exactly `EffectHealthLeech`'s `curHealth` clamp (SpellEffects.cpp:1918-1921). `spells::health_leech_slot` finds the effect slot. Pinned by `health_leech_effect_deals_its_rolled_damage`, `health_leech_heal_uses_the_raw_multiple_value`, `health_leech_slot_finds_the_effect` (`cargo nextest run -p world-core` green 2026-08-03). Reachability as filed: 49 spells / 31 reachable / 283 `character_spell` rows — Death Coil 6789/17925/17926 plus 17 creature abilities.

## F2: effect 69 `SPELL_EFFECT_DISTRACT` is not dispatched [severity: major]
- C++: src/game/Spells/SpellEffects.cpp (`EffectDistract`) — Clears UNIT_STAT_MOVING, MoveDistract(damage x 1000), faces the unit at the cast destination, logs SPELL_EFFECT_DISTRACT. (`assist_distracted` in world.rs is the creature flee-assist hold — unrelated.)
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: Rogue Distract (1725, damage=9s) is known by 350 characters on this realm and does nothing at all.
- Reachability: 3 spells / 1 reachable / 350 character_spell rows (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectDistract` into the effect dispatch.
- Resolution: FIXED — effect 69 is dispatched today. `const DISTRACT: i32 = 69;` (checked by number against `&Spell::EffectDistract`, row 69 of `SpellEffects[]`) has its own arm in `MapState::apply_world_effects` in `crates/world-core/src/world.rs`, which rolls the effect magnitude as SECONDS (`MoveDistract(damage * IN_MILLISECONDS)`) and calls `MapState::effect_distract`. `distract_outcome` reproduces every gate of `EffectDistract` (SpellEffects.cpp:2643-2663): `unitTarget->IsInCombat()` and `hasUnitState(UNIT_STAT_CAN_NOT_REACT)` both abort outright, the movement hold is creature-only (`TYPEID_UNIT`), and a player target is still turned to face the cast destination. The hold pushes an `IdleGenerator` over the active mode so the patrol beneath is suspended not forgotten, and `tick_distracts` pops it on expiry. Pinned by `distract_holds_an_idle_creature_and_is_ignored_in_combat` (`cargo nextest run -p world-core` green 2026-08-03). Reachability as filed: 3 spells / 1 reachable / 350 `character_spell` rows for Distract 1725.

## F3: effect 16 `SPELL_EFFECT_QUEST_COMPLETE` is not dispatched [severity: major]
- C++: src/game/Spells/SpellEffects.cpp (`EffectQuestComplete`) — `Player::AreaExploredOrEventHappens(EffectMiscValue)` — credits the quest outright. The port only credits ReqSpellCast / cast-on-GO objectives.
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: 20 of these are `item_template.spellid_*` quest items (Flawed Power Stone 5099, Devilsaur Barb 7211, Scourge Banner 16989, Shrine Bauble 19719, Sathrah's Sacrifice 10459, Nimboya's Laden Pike 11547, Eggscilloscope Prototype 16028, ...). An item whose objective IS the effect can never complete its quest.
- Reachability: 51 spells / 21 reachable (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectQuestComplete` into the effect dispatch.
- Resolution: FIXED — effect 16 is dispatched today. `const QUEST_COMPLETE: i32 = 16;` (checked by number against `&Spell::EffectQuestComplete`, row 16 of `SpellEffects[]`) has an arm in `MapState::apply_world_effects` in `crates/world-core/src/world.rs` calling `quest_complete_credit(target.is_player(), misc)` and then `MapState::quest_explored` — reusing the existing `AreaExploredOrEventHappens` credit path rather than adding a second one, and reproducing upstream's `if (!unitTarget || !unitTarget->IsPlayer()) return;` player gate plus the zero-misc-value no-op (SpellEffects.cpp:4937-4944). Pinned by `quest_complete_effect_credits_the_misc_value_quest_to_a_player`, which asserts Dawn's Gambit's quest 4771 credits on a player and nothing on a creature / blank / negative misc value (`cargo nextest run -p world-core` green 2026-08-03). Reachability as filed: 51 spells / 21 reachable, 20 of them `item_template.spellid_*` quest items.

## F4: effect 74 `SPELL_EFFECT_SUMMON_TOTEM` is not dispatched [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp (`EffectSummonTotem`) — Same handler as effects 87-90 but with `slot = TOTEM_SLOT_NONE`: no old-totem unsummon, angle 0. The port's arm is `kind @ TOTEM_SLOT_FIRST..=TOTEM_SLOT_LAST` = 87..=90, so 74 falls straight through.
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: Ward of Zanzil (8832), Ward of Zum'rah (11086) and Atal'ai Skeleton Totem (12506) never spawn. All 12 are reachable — 4 on items, 5 creature-cast, 3 triggered.
- Reachability: 12 spells / 12 reachable (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectSummonTotem` into the effect dispatch.
- Resolution: FIXED — effect 74 is dispatched today. The arm in `MapState::apply_world_effects` (`crates/world-core/src/world.rs`) is now `kind @ (SUMMON_TOTEM_NO_SLOT | TOTEM_SLOT_FIRST..=TOTEM_SLOT_LAST)` — 74 alongside 87..=90 — and `totem_effect_slot` maps `74 => TotemSummon::NoSlot`, `87..=90 => Slot(0..=3)`, checked by number against `&Spell::EffectSummonTotem` occupying rows 74 and 87-90 of `SpellEffects[]` and against the handler's own `case SPELL_EFFECT_SUMMON_TOTEM: slot = TOTEM_SLOT_NONE;` switch. `MapState::summon_totem` reproduces the `TOTEM_SLOT_NONE` semantics: angle 0 (upstream's `slot < MAX_TOTEM_SLOT ? … : 0` ternary), no old-totem `UnSummon()` and no `_AddTotem` registration (so Totemic Recall does not reach it), plus `SetLevel(caster level)` and the `if (damage) { SetMaxHealth(damage); SetHealth(damage); }` health override. Pinned by `slotless_summon_totem_effect_is_a_totem_summon_with_no_slot` (`cargo nextest run -p world-core` green 2026-08-03). Reachability as filed: 12 spells / 12 reachable — Ward of Zanzil 8832, Ward of Zum'rah 11086, Atal'ai Skeleton Totem 12506.

## F5: effect 7 `SPELL_EFFECT_ENVIRONMENTAL_DAMAGE` is not dispatched [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp (`EffectEnvironmentalDMG`) — Recomputes damage from CalculateSimpleValue, runs absorb/resist, sends SendSpellNonMeleeDamageLog, then Player::EnvironmentalDamage(DAMAGE_FIRE). `environment.rs` is the terrain lava/drown path and is unrelated.
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: Big Bonfire Damage (23485), Intense Heat (20533/20676), Building Fire (21650). All 8 ids appear in `gameobject_template` data fields, so they are world-reachable even though no unit table casts them.
- Reachability: 8 spells, all GO-linked (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectEnvironmentalDMG` into the effect dispatch.
- Resolution: FIXED — effect 7 is dispatched today. `const ENVIRONMENTAL_DAMAGE: i32 = 7;` (checked by number against `&Spell::EffectEnvironmentalDMG`, row 7 of `SpellEffects[]`) has an arm in `MapState::apply_world_effects` calling `MapState::effect_environmental_damage(caster, …)` on the CASTER rather than a separate unit target, exactly as upstream's handler works entirely on `m_caster` (SpellEffects.cpp:226-241). The magnitude comes from `spells::simple_effect_value` (`m_spellInfo->CalculateSimpleValue(eff_idx)`, never rolled), the spell damage log is broadcast, then `environmental_damage(unit, DAMAGE_FIRE = 5, damage, now)` runs the absorb pass and the environmental log. Pinned by `simple_effect_value_never_rolls_the_die` and `the_environmental_damage_log_carries_the_victim_and_type` (`cargo nextest run -p world-core` green 2026-08-03). Reachability as filed: 8 spells, all GO-linked (23485 Big Bonfire Damage, 20533/20676 Intense Heat, 21650 Building Fire). Two narrowings documented in-code rather than hidden: absorb is reported as `0` on the spell log because `environmental_damage` owns the shield pass and reports the real figure on its own line (splitting it across two lines would double-count it to the client), and a non-player caster returns early where upstream still emits the cosmetic damage log — upstream deals no damage in that case either, since only `Player::EnvironmentalDamage` applies any.

## F6: effect 123 `SPELL_EFFECT_SEND_TAXI` is not dispatched [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp (`EffectSendTaxi`) — `Player::ActivateTaxiPathTo(EffectMiscValue, spellId)`. `taxi_state.rs activate_taxi` exists but has no spell-effect caller; id 123 appears only as positivity/default-target metadata.
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: Flight Path (27998/28001) does nothing when cast.
- Reachability: 6 spells / 2 reachable (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectSendTaxi` into the effect dispatch.
- Resolution: FIXED — effect 123 `SPELL_EFFECT_SEND_TAXI` dispatched, routed through
  `MapCommand::ActivateTaxi`, the identical lane `CMSG_ACTIVATETAXI` uses, rather than
  `block_on_in_place` — so it cannot block the map thread on the mount-display DB read.
  Pinned by `the_send_taxi_effect_activates_the_misc_value_taxi_path`, seen RED.
- Reachability measured for all six effect-123 spells (27998, 28001, 28129, 29931, 29934, 29994):
  0 in `character_spell`, 0 in `item_template.spellid_*`, 0 in `npc_trainer`, 0 in
  `creature_template_spells`, 0 cast by `dbscripts_on_quest_end`; only 2 are reachable as another
  spell's `effecttriggerspell`. No bot can cast one. Even if one did, the failure mode is bounded and
  self-healing: `bot_travel_exec.rs:245` refuses to re-plan while `transport.taxi_flights` holds the
  bot, so the executor freezes its plan mid-flight and re-plans once on landing. The corridor is never
  driven from a stale cursor.
- Divergence flagged rather than hidden: the port's `activate_taxi` refuses unknown nodes with
  `ERR_TAXINOTVISITED`, where upstream's `ActivateTaxiPathTo` does NOT taximask-check (that gate lives
  in the opcode handler). A spell-driven flight over an unvisited node is a no-op here where upstream
  would fly. Removing the check needs `taxi_state.rs` surgery affecting the client path too, so it was
  left and reported.

## F7: effect 102 `SPELL_EFFECT_DISMISS_PET` is not dispatched [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp (`EffectDismissPet`) — Unsummons a live pet. Should dispatch on effect 102 rather than a per-id dummy hack.
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: Dismiss Pet (2641) works only because it is hardcoded through the DUMMY arm; any other effect-102 spell would no-op.
- Reachability: 1 spell / 1 reachable (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectDismissPet` into the effect dispatch.
- Resolution: FIXED — and the finding UNDERSTATES it. The report says Dismiss Pet works only because
  it is hardcoded through the DUMMY arm. Measured against the live DB, `spell_template` 2641 is
  `effect1=8 (POWER_DRAIN), effect2=102, effect3=0` — it has **no DUMMY effect at all**, and
  `dummy_effect` is only ever called from the `DUMMY =>` arm. So the `2641 => dismiss_pet(caster)`
  hardcode was UNREACHABLE DEAD CODE, and Dismiss Pet did nothing but drain power.
  The dead arm was removed (upstream's `EffectDummy` has no `case 2641` either) and effect 102 is now
  dispatched properly. Pinned by `the_dismiss_pet_effect_unsummons_a_live_pet`, seen RED.
- Mitigating, and worth recording: `character_spell` has 0 rows for 2641 — it is a pet-bar action, and
  that path (`pet_ops.rs:69`) was always correct. So the dead code was masking a gap nobody could hit.

## F8: effect 11 `SPELL_EFFECT_BIND` is not dispatched [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp (`EffectBind`) — Sets the home bind + SMSG_BINDPOINTUPDATE / SMSG_PLAYERBOUND. The port implements the behaviour only in `binder_activate`, reached from the gossip opcode.
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: A cast of Bind (3286) by any route other than the innkeeper gossip path binds nothing.
- Reachability: 3 spells (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectBind` into the effect dispatch.
- Resolution: FIXED — new `effect_bind(caster, target)` implementing `EffectBind` alone: home point,
  `SMSG_BINDPOINTUPDATE`, and `SMSG_PLAYERBOUND` carrying the CASTER's guid.
  Deliberately NOT the innkeeper path: `binder_activate` keeps its own gates (innkeeper npcflag,
  `Instanceable()`, `SMSG_TRAINER_BUY_SUCCEEDED`, close-gossip), which upstream also keeps OUTSIDE
  `EffectBind`. Pinned by `the_bind_effect_moves_the_home_bind_from_a_cast`, seen RED.
- Reachability: `character_spell` rows for spells 26 / 3286 / 24098 are 0. `binder_activate` is
  untouched, so the innkeeper flow is byte-identical and carries no bot risk.

## F9: effect 57 `SPELL_EFFECT_LEARN_PET_SPELL` is not dispatched [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp (`EffectLearnPetSpell`) — Spends the pet's training points and `pet->learnSpell(EffectTriggerSpell)`, then PetSpellInitialize. The port's LEARN_SPELL arm is player-only.
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: Zero reachable rows here (the warlock demon-training wrappers are pre-1.2 leftovers), so priority is low — but the handler is absent, and no porting doc records dropping it.
- Reachability: 73 spells / 0 reachable on this realm (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectLearnPetSpell` into the effect dispatch.
- Resolution: FIXED, together with `spells__SpellEffects_learn_skill_pet#F3` — the two finding ids are
  one code arm (effect 57 and the `LEARN_SPELL` -> pet fallthrough). The old `training_points` blocker
  is dead (`pets.rs:793`).
  `GetTPForSpell` ported in full as `pet_training_point_cost`: `SkillLineAbility.reqtrainpoints` minus
  the highest already-paid cost in the same spell chain. **The DBC column was read BY NUMBER** — it is
  field 14 of the record per CMaNGOS's format string `"niiiixxiiiiixxi"` (`DBCfmt.h:70`), which
  `wow_dbc` names `unknown_padding`. The name mismatch is documented on both the helper and the test
  fixture so nobody "corrects" it later.
  Upstream deliberately does NOT check affordability in `EffectLearnPetSpell` — the balance may go
  negative — and that is replicated rather than improved.
  Pinned by `the_learn_pet_spell_effect_spends_training_points_and_teaches_the_pet`, seen RED
  (`left: Some([]), right: Some([3110])`).
- Resolution: the unchecked spend replicated above is not an upstream bug. Affordability is checked
  before the cast, in `Spell::CheckCast`'s `SPELL_EFFECT_LEARN_PET_SPELL` arm
  (`HasTPForSpell` → `SPELL_FAILED_TRAINING_POINTS`, Spell.cpp:5435-5436), which the port has
  (`cast_state.rs`, `has_tp_for_spell`); the effect itself only spends. No code change.

## F10: effect 120 `SPELL_EFFECT_TELEPORT_GRAVEYARD` is not dispatched [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp (`EffectTeleportGraveyard`) — `Player::RepopAtGraveyard()`, battleground maps only.
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: Graveyard Teleport (24237). Zero reachable rows; the port's graveyard teleport is opcode-driven.
- Reachability: 2 spells / 0 reachable (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectTeleportGraveyard` into the effect dispatch.
- Resolution: FIXED — effect 120 `SPELL_EFFECT_TELEPORT_GRAVEYARD` dispatched. Pinned by
  `the_graveyard_teleport_effect_only_repops_inside_a_battleground`, seen RED, which also pins the
  battleground gate rather than just the happy path.

## F11: effect 125 `SPELL_EFFECT_MODIFY_THREAT_PERCENT` is not dispatched [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp (`EffectModifyThreatPercent`) — `getThreatManager().modifyThreatPercent(m_caster, damage)`. The port has `modify_threat_pct` as a content-script ctx helper only.
- Rust: absent from the effect dispatch in crates/world-core/src/world.rs; the id falls to `log_unported_effect` and silently does nothing.
- Difference: No 1.12 spell carries effect 125, so this is bookkeeping rather than behaviour — but the generic effect is not dispatched.
- Reachability: 0 spell_template rows (measured against the live `vanilla` schema, 2026-08-01).
- Suggested fix: port `EffectModifyThreatPercent` into the effect dispatch.
- Resolution: FIXED — effect 125 `SPELL_EFFECT_MODIFY_THREAT_PERCENT` dispatched, including the
  `< -100 => removeReference` arm that the existing script-ctx `modify_threat_pct` clamps to zero.
  No `world/threat_state.rs` edit was needed — the table is reachable from `MapState` — so this did not
  collide with the concurrent threat batch.
  0 `spell_template` rows carry the effect; ported as dispatch-table completeness, per "reachability
  sets priority, never existence". Pinned by
  `the_modify_threat_percent_effect_scales_the_casters_own_threat`, seen RED. No live-impact claimed.
