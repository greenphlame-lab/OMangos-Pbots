---
area: Mage class spells (ClassScripts/Mage.cpp + SPELLFAMILY_MAGE branches)
slice: whole area (primary: Mage.cpp vs mage.rs; secondary: SpellAuras/SpellEffects/SpellMgr/UnitAuraProcHandler mage branches)
cpp_root: ../mangos-classic (HEAD ead2f062b, 2026-08-04)
status: PARITY
resolution: F1 Polymorph's 12939 regeneration (via the shared `spell_specific_boosts`, family-gated as upstream gates it, so costumes do not regenerate); F2 Master of Elements and F3 Magic Absorption ported with their gates enforced in-arm at every rank (upstream defect U37 — the higher ranks' all-zero `spell_proc_event` rows shadow rank 1's real gate); F4 Persistent Shield riding the paladin branch's helpful-proc lane; Arcane Concentration realigned to upstream's own deletion (script removed, migration 0009 drops the 5 stale `spell_arcane_concentration` rows and adds the 9 missing ward rows, dry-run against the live DB); Adaptive Warding 28764; and `PROC_EX_CAST_END` dispatch, which makes Elemental Focus 16164 reachable at last.
CORRECTION to this report's flagged channel-interrupt entry: its premise was wrong. Upstream does NOT interrupt only the Arcane Missiles family — `Spell::IsAliveUnitPresentInTargetList` ends any channel whose aura slots name a dead target, and narrowing to family flag 0x800 would have broken Drain Life, Drain Soul, Mind Flay and Health Funnel. The general rule is what was ported; the over-breadth (channels that merely shoot a unit target) is gone.
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
rust: f6d39eaf23e486aa3a660a6431e82b43849abbfc
classic_db: 250a705a462c1acb457d3002359c7e0052c4dafe
dbc_manifest_sha256: 213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb
---

# Summary
Full gameplay scope is PARITY: `Mage.cpp`, every reachable mage family branch, wards/control/procs, effective stats and regeneration, equipment/set gates, trainers, and Nefarian's mage call. The historical findings below preserve the pre-fix evidence; every one is resolved or explicitly accepted, not an active backlog.

## Full-scope campaign evidence
- Pins: Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`; upstream `ca0775fe352fb67a0e82dc6051f0563187d569a5`; classic-db `250a705a462c1acb457d3002359c7e0052c4dafe`; DBC manifest `213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`.
- Resolved shared seams: base spell/heal crit from effective intellect; effective stat regen; Innervate and health-regen ordering; skill-percentage refresh; Cat/ranged AP formulas; item-set thresholds; relic class gates; all nine Nefarian filters and the Shaman/Warlock effects.
- Tests pin the class/level intellect crit table and the remaining shared seams named above. The only accepted class-adjacent deviation is the post-purchase `SMSG_TRAINER_LIST` refresh documented in `NPC_RECHECK_2026-08-07_trainers.md`.

# Verified-faithful (historical findings resolved)

## F1: Polymorph heal effect (12939) never applied [severity: major]
- C++: `SpellAuras.cpp:5621-5622` (`HandleSpellSpecificBoosts`) — `if (Mechanic == MECHANIC_POLYMORPH) boostSpells.push_back(12939);` cast on apply, removed on unapply; `SpellAuras.cpp:3155` — `case 12939: m_modifier.m_amount = target->GetMaxHealth() / 10;` (periodic heal, 1000 ms); `Unit.cpp:10194-10197` `IsPolymorphed()` = `HasAura(12939)`.
- Rust: MISSING — only DR-bucket and single-target-eviction code exists (`auras.rs:3369`, `spells.rs:6837` test).
- Difference: a polymorphed unit upstream heals 10% max health per second; in the port it does not heal at all. 36 spells with `mechanic = 17` (all Polymorph ranks, Pig/Turtle, NPC polys e.g. Arcanist Doan's 13323).
- Fix: on applying any aura whose spell has mechanic 17, cast 12939 on the target (amount = max_health/10 per 1 s tick) and remove it with the poly aura.

## F2: Master of Elements refund proc missing [severity: major]
- C++: `UnitAuraProcHandler.cpp:949-965` (`HandleDummyAuraProc`, SpellIconID 1920) — `basepoints[0] = (manaCost + ManaCostPercentage*CreateMana/100) * triggerAmount / 100`, trigger 29077 on self, fail on ≤0.
- Rust: MISSING — `handle_dummy_aura_proc` ports only Ignite, Combustion, Reckoning.
- Reachability: Talent.dbc 1639 (29074/29075/29076); `spell_proc_event` rows exist (29074: schoolmask 20, procEx 2 = crit).
- Fix: add the icon-1920 arm: on fire/frost crit, energize self via 29077 with `cost * rank% / 100`.

## F3: Magic Absorption mana-on-resist proc missing [severity: minor]
- C++: `UnitAuraProcHandler.cpp:937-948` (SpellIconID 459) — power must be mana; `basepoints[0] = triggerAmount * GetMaxPower(MANA) / 100`, trigger 29442 on self.
- Rust: MISSING. The talent's resistance half (effect 0, generic aura) still works — half-functional.
- Reachability: Talent.dbc 1650 (29441/29444-29447); proc rows present (29441 procEx 8 = RESIST, cooldown 1000).
- Fix: add the icon-459 arm with the maxmana% energize via 29442.

## F4: Persistent Shield (Scarab Brooch, 26467) inert [severity: minor]
- C++: `UnitAuraProcHandler.cpp:1306-1314` — replaces the DBC trigger 13567 with 26470, `basepoints[0] = damage * 15 / 100`, target = the healed unit.
- Rust: MISSING; the generic aura-42 path would cast 13567 (a dummy) → nothing.
- Reachability: item 21625 "Scarab Brooch" (AQ40).
- NOTE: the Rust proc engine reports `is_heal: false` always — this arm needs a heal-side proc event to fire at all (flagged engine seam in the Priest report). If that lane doesn't exist yet, implement what is implementable and report the dependency.

# Historical flagged checks (resolved)
- **Arcane Concentration: rank asymmetry + a veto upstream deleted.** `mage.rs:204` binds the channeled-spell veto to 11213 only; ranks 12574-12577 get no script. The veto itself was deleted upstream (`20cbeb408` "Mage: Remove now redundant arcane concentration impl"). No concrete divergent input constructible in current Rust (veto appears dormant). Judgment: bind all five ranks or delete the script; keeping rank 1 alone is defensible under neither.
- **Channel interrupt on target death is broader than upstream.** Rust cancels every channel aimed at a dying victim (`settle_channels_on_death`, world.rs:52345-52380); upstream interrupts only the Arcane Missiles family (SpellAuras.cpp:1442-1451, flag 0x800). Mage-slice PARITY; over-breadth affects other classes — surface, don't fix here.
- **Adaptive Warding (28764, Frostfire Regalia 3-set)** — generic-family dummy arm (UnitAuraProcHandler.cpp:869-908) requiring a mage-armor aura; no Rust counterpart. Item-set bonus outside the class slice — untracked gap (minor).

# Verified-faithful (do not touch)
- Shatter (misc 849/910/911/912/913, ranks 11170/12982-12985, AURA_STATE_FROZEN).
- Fire/Frost Ward (id lists match spell.sql:373-381; Molten Shields / Frost Warding semantics).
- Blizzard/Improved Blizzard (override ladder 836/988/989 → 12484/12485/12486 highest-wins, test-pinned).
- Cold Snap (predicate parity; the self-reset question is moot — 12472's school is 0).
- Ignite (ranks/percentages → 12654; crit-only gate; float math brute-forced equal).
- Combustion (charge/crit ladder; proccharges 3 data-driven).
- Mana Shield (+50% school spell power, level-penalised, with pinning test).
- Generic surfaces present: Evocation, conjured items, Blink, PoM/Arcane Power spellmods, Frostbite/Impact/Winter's Chill data-driven.
- Registration wiring matches LoadMageScripts minus the upstream-deleted AC name.

# Historical ledger observations

These observations describe the initial audit snapshot and are superseded by the full-scope class
ownership/sync rows and campaign resolution above.
- `mage.rs:30` provenance points at `ArcaneConcentration::OnCheckProc` — deleted upstream in 20cbeb408; tag stale.
- Live `vanilla.spell_scripts` still carries the 5 deleted `spell_arcane_concentration` rows and is missing all 9 fire/frost ward rows (Rust's hardcoded binds mask this).
- Coordination: the Ignite hand-patch (world.rs:48439-48447) becomes unnecessary once the Priest fixer ports `FillHigherRanks` — do not remove it yourself unless that fill exists in your tree.
