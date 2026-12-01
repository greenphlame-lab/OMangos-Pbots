---
area: Shaman class spells (ClassScripts/Shaman.cpp + SPELLFAMILY_SHAMAN engine branches)
slice: whole area (primary: Shaman.cpp vs crates/content/src/spells/shaman.rs; secondary: SpellEffects/UnitAuraProcHandler/Spell/SpellStacking/Totem shaman branches)
cpp_root: ../mangos-classic
status: PARITY
resolution: F1 Lightning Shield rank→damage remap (26363..26370); F2 Flametongue Weapon arm re-keyed to the proc-dummy ids 8026/8028/8029/10445/16343/16344; F3 Flametongue Totem dummies → 16368; F4 charged haste auras (Flurry) spend charges; F5 Improved Weapon Totems enchantment modifier threaded through the temp enchant; F6 Sentry Totem radius 2.0; F7 item-set procs (Ten Storms / Earthfury / Earthshatterer / Flowing Water); F9 override-script cast locks 4327/3655/3654 (serves the druid and priest reports too); F10 totem effect immunities with the 0x4006000 carve-out. F8 Rockbiter: 1.12.1 data has no TOTEM-type enchants and the rank enchants are EQUIP_SPELL, so the generic equip-aura path is the live mechanism and Rockbiter works; the vmangos TOTEM rider is ported for pre-1.11-shaped data, the cmangos 36xxx rework is dataless upstream (U30) and its selector stays dormant. `PROC_EX_CAST_END` is now dispatched, making Elemental Focus 16164 reachable.
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
rust: f6d39eaf23e486aa3a660a6431e82b43849abbfc
classic_db: 250a705a462c1acb457d3002359c7e0052c4dafe
dbc_manifest_sha256: 213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb
---

# Summary
Full gameplay scope is PARITY: `Shaman.cpp`, every reachable shaman/totem/enchant/proc branch, shared stats/regen and equipment gates, trainers, and Nefarian's shaman call including the four corrupted-totem effects. The historical findings below preserve the pre-fix evidence; every one is resolved or an explicit unreachable-data decision.

## Full-scope campaign evidence
- Pins: Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`; upstream `ca0775fe352fb67a0e82dc6051f0563187d569a5`; classic-db `250a705a462c1acb457d3002359c7e0052c4dafe`; DBC manifest `213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`.
- Confirmed resolved: shared base spell/heal crit, effective stats/regen, Innervate, health-regen order, skill-percentage refresh, Cat/ranged AP, item-set thresholds, relic class gates, all nine Nefarian filters, corrupted totems, and Warlock Infernals.
- Focused tests pin each shared seam and every Nefarian filter. The only accepted class-adjacent deviation is the post-purchase `SMSG_TRAINER_LIST` refresh in `NPC_RECHECK_2026-08-07_trainers.md`.

# Verified-faithful (historical findings resolved)

## F1: Lightning Shield deals zero damage [severity: critical]
- C++: `UnitAuraProcHandler.cpp:1447-1472` (`HandleProcTriggerSpellAuraProc`) — "Lightning Shield (overwrite non existing triggered spell call in spell.dbc)": remaps 324/325/905/945/8134/10431/10432 → damage spells 26364/26365/26366/26367/26369/26370/26363.
- Rust: MISSING — `world.rs:48517-48566` (`trigger_procs`) casts the template's `effect_trigger_spell` verbatim; no `26364|26545` anywhere.
- Difference: all seven ranks carry trigger **26545**, a bare DUMMY with no handler. The proc still runs `consume_charge` (world.rs:48564), so the shield's 3 orbs visibly deplete while dealing 0 damage. Every shaman from level 8.
- Fix: port the rank→26363..26370 remap (a by-id table at the trigger-cast site, or a content script bound to 26545 reading `triggered_by_aura` like Touch of Weakness 28598 at world.rs:31369-31385).

## F2: Flametongue Weapon proc matches the wrong spell ids — never fires [severity: major]
- C++: `SpellEffects.cpp:1470-1490` (`Spell::EffectDummy`, `SpellFamilyFlags & 0x200000`) — the enchant's proc dummy computes `damage*0.01*weaponSpeed + bonus` and casts 10444.
- Rust: `world.rs:31295` — arm `8024 | 8027 | 8030 | 16339 | 16341 | 16342` → `flametongue_weapon_proc` (31394-31437).
- Difference: those six ids are the **imbue** spells (effect 54). The enchants' actual combat-proc spells — verified in `SpellItemEnchantment.dbc` — are **8026/8028/8029/10445/16343/16344** (the family-0x200000 dummies). `cast_weapon_enchant_procs` (world.rs:48162-48186) casts the enchant's spell (8026…), which hits no arm → warn, zero damage. The Rust arm is dead code.
- Fix: change the arm to the proc-dummy ids 8026/8028/8029/10445/16343/16344 (or match by `family_name==11 && family_flags & 0x200000` as upstream does).

## F3: Flametongue Totem proc dummies unhandled — totem imbue deals nothing [severity: major]
- C++: `SpellEffects.cpp:1494-1506` — family flag `0x400000000` dummies → `CastCustomSpell(16368, damage*0.01*speed*(enchantMod+100)/100)`.
- Rust: MISSING — dummies **8248/8253/10523/16389** and 16368 appear nowhere.
- Fix: add the four ids to the dummy dispatch with the totem formula (no spell-power term, enchant-modifier fold — see F5).

## F4: Charged modifier auras (Flurry) never lose charges [severity: major]
- C++: proc walk fires `HandleHasteAuraProc` for the Flurry buff (16257/16277-16280: aura 138, `proccharges 3`, `procflags 4`), dropping one charge per landed swing dealt.
- Rust: `auras.rs:1135-1145` — `proc_trigger_auras` collects only kinds 42/43; a haste aura with charges is never in the walk. All six `consume_charge` call sites are trigger/reflect/dbscript/Combustion paths.
- Difference: Flurry persists its full duration instead of 3 swings — materially higher haste uptime for shaman (and warrior) melee.
- Fix: extend the proc walk (or the swing path) to spend a charge on charged auras whose `procflags` match the dealt-swing event, mirroring `HandleHasteAuraProc`. NOTE: distinct from the Warrior report's F5 (charge spend in the native AuraScript proc loop) — coordinate, don't duplicate.

## F5: Improved Weapon Totems talent is inert [severity: minor]
- C++: `SpellEffects.cpp:4623-4632` — `EffectEnchantHeldItem` reads holder 29192/29193 and calls `item->SetEnchantmentModifier(amount)`; consumed by `WindfuryTotemAura::OnAuraValueCalculate` (Shaman.cpp:92-100) and the Flametongue Totem formula.
- Rust: `world.rs:6918-6926` — `item_enchantment_modifier` hard-returns `0`. The doc-comment's justification ("removed in WotLK … matching vanilla") is factually wrong: Talent.dbc row 1647 carries 29192/29193 in the 1.12 client.
- Fix: model the enchantment modifier on the temp enchant (set at held-item-enchant time from the owner's 29192/29193 dummy amount) and thread the cast item into the aura-calc hook.

## F6: Sentry Totem placed at radius 100 instead of 2 [severity: minor]
- C++: `Shaman.cpp:27-31` (`SentryTotem::OnRadiusCalculate`) — forces `radius = 2.f` for effect 0.
- Rust: `shaman.rs:132-154` implements no radius hook; 6495's `effectradiusindex1 = 12` → **100 yd**.
- Fix: implement `on_radius_calculate` on the Rust `SentryTotem` returning 2.0 for effect 0.

## F7: Shaman item-set procs dead (Ten Storms / Earthfury / Earthshatterer / Flowing Water) [severity: minor]
- C++: `UnitAuraProcHandler.cpp:1474-1492` (23551→23552 on victim, 23552→27635, 23572→`35% manaCost` 23571) and `:1186-1229` (28823 Totemic Power class-buff switch, 28849→28850); plus `SpellEffects.cpp:~700` (28821's remove-28820 dummy).
- Rust: MISSING — none of 23551/23552/23572/23571/27635/28823/28849/28821 handled.
- Fix: port the trigger remaps + the two dummy-proc handlers.

## Historical Rockbiter data-provenance decision
- C++: `Shaman.cpp:103-232` fires from a dummy at `EFFECT_INDEX_1` and casts server-side spells 36494..36777.
- Rust: `shaman.rs:87-120,190-200` — a correct transcription, **but** the DB rows 8017..16316 have only `effect1 = 54` (no dummy effect2) and no 36xxx rows exist. The script never fires; Rockbiter falls back to client-DBC equip-spell enchants (which work generically), but the Elemental Weapons talent's Rockbiter arm does nothing.
- Fix options: import cmangos classic-db's custom Rockbiter rows, or drop the dead script — a data-provenance decision for the maintainer.

## F9: Corrupted Mind heal/dispel fizzle gate missing (override-script cast locks) [severity: major]
- C++: `Spell.cpp:4764-4798` — Priest/Shaman/Paladin/Druid caster with `HasOverrideScript(4327)` gets `SPELL_FAILED_FIZZLE` on any heal/periodic-heal/dispel cast; druid shapeshift blocked on override 3655; warrior stance-lock 3654.
- Rust: MISSING — `has_override_script` exists (world.rs:6763) but no cast-gate consults it. Loatheb and the CorruptedMind class-lockout casts ARE ported (naxxramas.rs:473-553), so the aura lands and blocks nothing.
- Fix: port the `SpellFamilyName` switch into the cast-check path (fizzle when caster carries override 4327 and the spell has heal/periodic-heal/dispel effects; also the 3654/3655 warrior/druid shapeshift arms). NOTE: this same gate is Druid report F8 and Priest report F6 — ONE implementation serves all; the shaman fixer owns it.

## F10: Totem spell-effect immunities missing [severity: minor]
- C++: `Totem.cpp:260-296` (`Totem::IsImmuneToSpellEffect`) — totems immune to ATTACK_ME, all heal/energize effects, negative aura applies and periodic-regen auras, EXCEPT shaman family mask `0x00004006000` (Mana Spring / Healing Stream / Mana Tide).
- Rust: only the AoE immunity is ported (`m_aoeImmune`, world.rs:105847).
- Fix: add the totem arm to the spell-effect immunity check with the family-mask carve-out.

# Historical flagged decisions (resolved or accepted)
- **Flametongue Weapon spell-power routing** (once F2 is fixed): Rust passes only the weapon-scaled portion and lets 10444's own DB coefficient (0.1) add spell power; upstream pre-adds bonuses through the dummy's coeffs. Needs a worked example per rank before calling parity or divergence.
- **`spell_proc_event.procex` internal flags** (Flurry 16257 procex 65536, Elemental Focus 16164 procex 524288): whether Rust's `event_ex & proc_ex` gate (world.rs:48389-48399) interprets these as upstream does was not resolved.
- **Rockbiter data pipeline** (F8's root) — data-provenance decision.
- **Windfury Totem name-binding** omission — fine today, silent if a DB row appears.

# Verified-faithful (do not touch)
- Healing Way (29203) full chain; Rockbiter table values (incl. rank-7/9 quirks); Sentry Totem lifecycle (camera bind, aura strip on totem death); Windfury Totem registrations 8516/10608/10610; Windfury weapon/attack machinery (aura 99 + effect 19 extra attacks with recursion guard); totem summon (slot displacement, owner level, health override, position); Grounding Totem magnet redirect + stacking whitelist; Reincarnation self-res priority ladder; Mana Tide generic periodic energize (upstream arm unreachable with shipped data); chain falloff (CL 0.7 / CH 0.5); party totem auras (M4.r shipped 2026-08-06).

# Historical ledger observations

These observations describe the initial audit snapshot and are superseded by the full-scope class
ownership/sync rows and campaign resolution above.
- `shaman.rs:48-53` + `world.rs:6918-6926`: claim that `m_enchantmentModifier` is WotLK-removed is false (F5).
- `shaman.rs:17-19`: constant named "SPELL_AURA_MOD_HEALING" — 4 is `SPELL_AURA_DUMMY`.
- `shaman.rs:37-38`: "up to five stacks" — 29203's stackamount is 3.
- `world.rs:31979/31293` area comments mislabel the imbue ids as proc dummies (F2 defect propagated into prose).

# Findings

## F8: Rockbiter's dataless CMaNGOS rework is tracked explicitly [severity: minor]

- Resolution: BLOCKED upstream-data decision, not a reachable 1.12 behavior gap. Live Rockbiter uses the equip-spell enchant path; the selector remains dormant until CMaNGOS ships the 36xxx rows. See `BURNDOWN.tsv` `CLASS_shaman#F8`.
