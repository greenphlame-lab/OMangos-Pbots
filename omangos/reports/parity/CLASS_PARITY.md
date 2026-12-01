---
area: core playable-class parity
status: PARITY
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
rust: f6d39eaf23e486aa3a660a6431e82b43849abbfc
classic_db: 250a705a462c1acb457d3002359c7e0052c4dafe
dbc_manifest_sha256: 213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb
---

# Core class parity matrix

This is the live entry point for the completed full gameplay audit of all nine
1.12 playable classes. It is a behavioural audit, not a name match: every
reachable class script, class-family branch, shared stat/combat/regen seam,
equipment/set gate, trainer route, and class-owned encounter effect requires an
upstream owner, a Rust dispatch path, and evidence.

The pinned inputs are Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`,
CMaNGOS `ca0775fe352fb67a0e82dc6051f0563187d569a5`, classic-db
`250a705a462c1acb457d3002359c7e0052c4dafe`, and DBC-manifest SHA-256
`213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`
(`sha256sum data/dbc/*.dbc | sha256sum`, shell-glob filename order). PlayerBot
AI is deliberately excluded because it has its own oracle and tracker.

| Class | Primary script owner | Secondary owner | Verdict | Evidence |
| --- | --- | --- | --- | --- |
| Druid | `ClassScripts/Druid.cpp` | shapeshift, periodic, dummy-proc, cast-gate branches | PARITY | [CLASS_druid.md](CLASS_druid.md) |
| Hunter | `ClassScripts/Hunter.cpp` | tame, pet, trap, override-script branches | PARITY | [CLASS_hunter.md](CLASS_hunter.md) |
| Mage | `ClassScripts/Mage.cpp` | ward, polymorph, dummy-proc, cast-end branches | PARITY | [CLASS_mage.md](CLASS_mage.md) |
| Paladin | `ClassScripts/Paladin.cpp` | heal, judgement, proc, dummy/script-effect branches | PARITY | [CLASS_paladin.md](CLASS_paladin.md); U36 is intentional |
| Priest | `ClassScripts/Priest.cpp` | proc, shield, kill and encounter-lock branches | PARITY | [CLASS_priest.md](CLASS_priest.md) |
| Rogue | `ClassScripts/Rogue.cpp` | cooldown, finisher, stealth and proc branches | PARITY | [CLASS_rogue.md](CLASS_rogue.md) |
| Shaman | `ClassScripts/Shaman.cpp` | totem, enchant, proc and cast-end branches | PARITY | [CLASS_shaman.md](CLASS_shaman.md) |
| Warlock | `ClassScripts/Warlock.cpp` | Life Tap, pet, periodic and dummy-proc branches | PARITY | [CLASS_warlock.md](CLASS_warlock.md) |
| Warrior | `ClassScripts/Warrior.cpp` | rage, weapon, dispel and dummy-proc branches | PARITY | [CLASS_warrior.md](CLASS_warrior.md); U31 is intentional |

## Resolved in the full-scope campaign

- Shared base spell/heal crit now uses the class/level intellect table and effective intellect.
- Effective gear/aura stats feed AP, armor, crit, health and mana regeneration; Innervate scales
  spirit mana regeneration inside the five-second rule; health regeneration applies the CMaNGOS
  normal/sitting/flat order.
- Combat skill gains immediately refresh owner combat percentages.
- Cat Form adds agility to melee AP and zeros ranged AP; ranged AP uses the per-class formulas.
- `ItemSet.dbc` thresholds reconcile on login/equip/unequip/break/form changes, and relic subclasses
  enforce their paladin/druid/shaman/warlock class gates.
- Nefarian's nine class-call spells filter to the matching class. The Shaman call summons its four
  corrupted-totem effects and the Warlock call periodically summons Infernals.
- All nine class registration functions remain reachable from `crates/content/src/spells.rs`; the
  historical F/OPEN text in the class reports is retained under Verified-faithful/Resolved headings.

## Evidence

- Focused tests pin `spell_and_heal_crit_use_the_class_level_intellect_table`,
  `innervate_multiplies_spirit_mana_and_keeps_it_inside_the_five_second_rule`,
  `combat_health_regen_orders_normal_sitting_and_flat_terms_like_cmangos`,
  `ranged_attack_power_scales_agility_per_class`,
  `cat_form_adds_agility_to_melee_ap_and_zeroes_ranged_ap`, item-set threshold/skill/broken-piece
  reconciliation, relic class gates, and all nine Nefarian target filters.
- Source/DBC/classic-db reachability was re-read at the pins above; per-class reports retain the
  spell-id, formula, SQL/DBC row, registration, and historical fix evidence.

## Accepted deviation

The only accepted class-adjacent deviation is packet timing after trainer purchase:
`SMSG_TRAINER_LIST` is re-sent so the 1.12 client recolors wrapper spell rows immediately. CMaNGOS
does not send that refresh. Learned spells, costs, eligibility, and trainer-list contents are
faithful; see `NPC_RECHECK_2026-08-07_trainers.md`.

# Verified-faithful (resolved shared seams)

## F1: `dummy_aura_procs` honors `spell_proc_event.procEx` gates

- Resolution: FIXED. `spells::proc_event_admits_outcome` gates both data-driven and native dummy procs, including the Blackout/Ignite rank-chain case and creature Sweeping Strikes 18765 (`CLASS_priest#OPEN1`).

Historical evidence: the rank-chain fill supplied the rows while the native
dummy-proc path did not yet evaluate their `procEx` mask. That could make class
talent/item procs fire on an invalid event; the resolution preserves creature
Sweeping Strikes `18765`, whose required mask is `116`.

- Rust owner: `world-core` proc dispatch / `dummy_aura_procs`.
- Proof: table-driven `procEx` acceptance and rejection tests,
  including Blackout and creature Sweeping Strikes.

## F2: Rogue helpful finishers dispatch Ruthlessness once

- Resolution: FIXED. The deferred-combo trigger rejects the finisher's self-landing, matching CMaNGOS's `pVictim != self` guard (`CLASS_rogue#OPEN1`).

Historical evidence: helpful flags are not constrained by `NEGATIVE_TRIGGER_MASK`,
so Slice and Dice could reach the generic landed-cast proc lane twice. Upstream
dispatches the finisher event once.

- Rust owner: landed-cast proc-mask construction.
- Proof: one Ruthlessness opportunity for Slice and Dice, and no
  regression for hostile finishers.

## F3: Rogue finish-avoider classification uses the shared mask builder

- Resolution: FIXED. `finish_avoiders` calls `prepare_masks_for_proc_system`, including correct hand and ranged classification (`CLASS_rogue#OPEN2`).

Historical evidence: the old shortcut did not fully reproduce the upstream
`Spell::finish` avoider classification. It was replaced by the shared mask
builder and pinned with class-family/target outcomes.

- Rust owner: spell finish / avoider dispatch.
- Proof: target outcome matrix covering rogue finishers and a
  non-rogue control spell.

## F4: Rogue full-immunity proc handling was refuted

- Resolution: REFUTED. Full immunity follows the `IMMUNE2` spell-go miss path, where `finish_avoiders` already dispatches the matching event (`CLASS_rogue#OPEN3`).

Historical hypothesis: the landed school-damage arm appeared to skip proc
dispatch when damage was fully immune. Tracing the `IMMUNE2` miss path refuted
the hypothesis because the matching event is already emitted there.

- Rust owner: `world-core` spell landing/proc dispatch.
- Proof: immune target still receives the correct deal/take proc
  event without applying damage.

## F5: Elemental Focus receives `PROC_EX_CAST_END`

- Resolution: FIXED. Cast-end proc dispatch is present, making Elemental Focus `16164` reachable.

Historical evidence: the shaman talent's gate existed before the cast-end event
was emitted, leaving spell `16164` unreachable. Cast completion now emits it.

- Rust owner: cast completion → proc dispatch.
- Proof: eligible spell completion procs Elemental Focus once;
  interrupted, failed, and ineligible casts do not.

## Maintenance rule

When upstream changes a class-relevant source file, update the affected row,
its source SHA, and either its per-class report or an explicit new finding here.
`PARITY` means every reachable audited branch has a Rust dispatch path and a
behavioural test; data-less upstream branches are recorded as
`NOT-REACHABLE`, never silently treated as implemented.
