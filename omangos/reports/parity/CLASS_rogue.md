---
area: Rogue class spells and class-family engine branches
status: PARITY
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
rust: f6d39eaf23e486aa3a660a6431e82b43849abbfc
classic_db: 250a705a462c1acb457d3002359c7e0052c4dafe
dbc_manifest_sha256: 213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb
resolution: Historical F1-F4 were fixed in the recorded 2026-08-07 pass; the explicit residuals remain active in CLASS_PARITY.md.
---

# Rogue class-spell parity audit — CMaNGOS Classic → OMaNGOS

Full gameplay scope is PARITY: `Rogue.cpp`, every reachable rogue family/finisher/stealth/proc branch, shared crit/stats/regen and skill percentages, equipment/set gates, trainers, and Nefarian's rogue call. Pins: Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`; upstream `ca0775fe352fb67a0e82dc6051f0563187d569a5`; classic-db `250a705a462c1acb457d3002359c7e0052c4dafe`; DBC manifest `213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`.

The campaign confirmed resolved shared base spell/heal crit, effective stats/regen, Innervate, health-regen order, skill-percentage refresh, Cat/ranged AP, item-set thresholds, relic gates, and all nine Nefarian filters plus Shaman/Warlock effects. Focused tests pin each seam. The only accepted class-adjacent deviation is the post-purchase `SMSG_TRAINER_LIST` refresh in `NPC_RECHECK_2026-08-07_trainers.md`; historical findings below are retained as evidence.

- **Area:** `src/game/Spells/Scripts/Scripting/ClassScripts/Rogue.cpp` (primary) + `SPELLFAMILY_ROGUE` branches in `src/game/Spells/*.cpp`, `UnitAuraProcHandler.cpp` (secondary)
- **CPP root:** `../mangos-classic`
- **Status: FIXED 2026-08-07** (fixer commit `34de7d9f`, merged to main). F1 Preparation now clears category cooldowns (and the same model fixed Cold Snap, the readiness filter, and Vanish's re-stealth); F2 Rupture was the druid fixer's and landed there; F3 landed damage-free casts now dispatch procs through a generic lane, reviving Ruthlessness on Slice and Dice / Expose Armor / Kidney Shot and Improved Sap; F4 Setup's gate un-inverted. All three flagged items resolved: Vanish's 1 s undetectable window ported (given its vmangos meaning, since cmangos leaves the field inert), Blade Flurry now picks around the ROGUE with line of sight, and the Improved Sap double-bind was removed in favour of upstream's single name binding. Upstream defect U35 (the duplicated ranged flag in `MELEE_BASED_TRIGGER_MASK`) fixed locally.
- **Shared-engine follow-ups:** the former Slice and Dice, `finish_avoiders`, and immunity-proc concerns were respectively fixed, fixed, and refuted; their evidence is retained below as resolved findings.
- Checked: 2026-08-07 (baseline HEAD b89f06ab)

# Verified-faithful (historical findings resolved)

## F1: Preparation clears nothing that matters — category cooldowns are never reset [major]
- C++: `Rogue.cpp:22-33` (`Preparation`) → `Player::RemoveSomeCooldown(cdCheck)` removes the whole cooldown-map entry (spell **and** category expiry) for every `SpellFamilyName == SPELLFAMILY_ROGUE && Id != 14185` spell.
- Rust: `rogue.rs:28-34` → `world.rs:75291-75312` (`remove_player_family_cooldowns`) filters **only** `cooldown_state.spell` keys; `cooldown_state.category` (`cooldown_state.rs:38-39`) is untouched, and the cast gate blocks on category (`cast_state.rs:984-993`).
- Difference: essentially every marquee rogue cooldown is category-only: Vanish 1856/1857 (cat 39, 300 s), Sprint 2983 (cat 44), Evasion 5277 (cat 66), Kidney Shot 408 (cat 270), Gouge 1776+ (cat 33), Kick 1766-1769 (cat 88), Stealth 1784+ (cat 38), Distract 1725 (cat 22). None reset by Preparation in the port — only plain-recovery spells (Blind 2094, Blade Flurry 13877, Cold Blood 14177, Premeditation 14183, Ghostly Strike 14278, Riposte 14251) are.
- Fix: have `remove_player_family_cooldowns` also drop `(player, spell.category)` from `cooldown_state.category` for each matching spell (and audit `reset_cooldowns_by_school` / Cold Snap for the same hole — Frost Nova is category-based too). NOTE: this function is also used by Hunter Readiness — the hunter fixer treats it as verified-faithful; your change benefits both.

## F2: Rupture's AP-per-combo-point tick bonus is missing [major]
- C++: `SpellAuras.cpp:3203-3215` — Rupture (family flag `0x100000`, player caster): `cp = min(cp,3); m_modifier.m_amount += int32(AP * cp / 100)` per tick.
- Rust: MISSING. Periodic amount takes only the data-driven `spell_ap_bonus`, and the DB has **0.0** for all Rupture ranks (1943/8639/8640/11273/11274/11275).
- NOTE: the DRUID fixer owns this code site — Druid report F1 (Rip, SpellAuras.cpp:3187-3200) explicitly includes "and sibling Rogue Rupture" at the same periodic-apply arm. Verify whether the Rupture arm already exists in your tree; if the druid fixer's change is not present, implement Rupture only (min(cp,3), truncating cast, combo captured before consumption) and keep it structured so the Rip arm can slot alongside.

## F3: Landed zero-damage casts fire no procs — Ruthlessness dead on SnD/Expose Armor/Kidney Shot; Improved Sap never fires [major]
- C++: `Spell::DoAllEffectOnTarget` runs `Unit::ProcDamageAndSpell` for every struck target even with `damage == 0` (`procEx = PROC_EX_NORMAL_HIT`), so Ruthlessness (14156/14160/14161) procs on **every** finisher, and Improved Sap (14076/14094/14095, aura 42 → 14093) procs on a landed Sap. Deferral for the granted point: `UnitAuraProcHandler.cpp:1509-1528`.
- Rust: `trigger_procs` is dispatched only from damage-gated paths — `world.rs:33305/33314` (weapon damage > 0), `33373/33382` (school damage > 0), `47964/47965` (swings), and `cast_state.rs:2193-2194` (avoided targets only). A **landed** SnD / Expose / Kidney / Sap calls no `trigger_procs`. The deferral machinery (`grants_combo_points`, spells.rs:1543-1551; `flush_deferred_combo_triggers`, world.rs:33985) exists but is only reachable from Eviscerate/Rupture. (Perversely, a *dodged* Kidney Shot does dispatch procs via the avoider path. Relentless Strikes is NOT affected — it rides `proc_spell_aura_triggers`, world.rs:33858.)
- Fix: dispatch `trigger_procs` (DEAL/TAKE ability/spell masks, PROC_EX_NORMAL_HIT, damage 0) for landed non-damaging casts in the landing tail, mirroring upstream's unconditional per-target proc; keep the existing deferral so the granted point survives the consume. Engine-wide root — benefits other classes too.

## F4: Setup's proc gate is inverted (attacker's target vs victim's target) [minor]
- C++: `Rogue.cpp:113-119` (`SetupRogue::OnCheckProc`) — `return data.victim->GetTarget() == data.attacker;` — the **rogue (victim)** must be targeting the attacker.
- Rust: `rogue.rs:102-108` — `ctx.unit_target(other) == Some(ctx.me())` — checks the **attacker's** target is the rogue. Own doc comment states the upstream semantics correctly; the code implements the mirror image.
- Fix: `ctx.unit_target(ctx.me()) == Some(other)`.

# Historical flagged checks (resolved)
- **Vanish lacks `SetCannotBeDetectedTimer(1000)`** (SpellEffects.cpp:4207) — whether to mirror a vanilla-core-only oddity into the port's detection model.
- **Blade Flurry cleave picks its extra target around the victim, not the rogue, and skips LoS** — upstream searches around the rogue LoS-filtered (Unit.cpp:10361); Rust `blade_flurry_cleave` (world.rs:53400-53452) searches around the victim; its comment asserts the opposite of upstream (comment fix is fair game).
- **Improved Sap extra in-code bind at 14076** — deliberate double-bind, harmless today; moot until F3 is fixed.

# Verified-faithful (do not touch)
- Registrations: all 6 scripts by name; 17 live `spell_scripts` rows covering every rank.
- Stealth Earthbind veto (symmetrically unreachable on this data generation); stealth-break via AuraInterruptFlags 0x3C07.
- Vanish script (highest-rank Stealth recast + Improved Vanish 23582→23583); Vanish sanctuary (combat/threat stop, root removal, combo retention).
- Sap on-hit stealth strip on SPELL_MISS_NONE only.
- Eviscerate AP rider (`damage += AP × combo × 0.03`, spells.rs:4574-4583).
- Ambush ×2.5 flat-bonus fold (spells.rs:4402-4444).
- Finisher durations (`combo_scaled_duration`, applied before SPELLMOD_DURATION).
- DR groups (Kidney Shot own group, Blind → Blind).
- Relentless Strikes (aura 109 path, fire-time chance recompute, 14181 25 energy — works for zero-damage finishers).
- Ruthlessness/Seal Fate deferral ordering (where reachable — see F3).
- Blade Flurry proc data; poison ppm/enchant-amount chance ladder; Pick Pocket / Pick Lock / Distract.
- Empty upstream arms confirmed empty; SPELLFAMILY_ROGUE = 8.

# Historical ledger observations

These observations describe the initial audit snapshot and are superseded by the full-scope class
ownership/sync rows and campaign resolution above.
- `blade_flurry_cleave` comment (world.rs:53426) claims "Upstream searches around the VICTIM" — upstream searches around the rogue.
- `SetupRogue` doc comment states the correct condition while the code inverts it (F4).
- At the initial audit, `UPSTREAM_SYNC.md` carried no note for F1-F4; the dedicated playable-class
  row now records the completed audit.

# Historical verifier follow-ups (resolved)
- No behind-the-target cast gate found for Backstab (`SPELL_ATTR_SS_FACING_BACK` declared but unconsumed, spells.rs:586-588) — the DRUID fixer owns the behind-gate implementation (Druid report F7 covers Shred + the SS_FACING_BACK arm). Verify, don't duplicate.
- Not deep-checked: Adrenaline Rush / Blade Flurry haste as generic aura-kind handlers; poison application; Remorseless Attacks (kill-proc path — depends on the Priest fixer's kill-proc lane).

# Findings

## OPEN1: Slice and Dice has one Ruthlessness opportunity [severity: minor]

- Resolution: FIXED. The deferred-combo trigger rejects the finisher's self-landing, as CMaNGOS's `pVictim != self` guard does. See `BURNDOWN.tsv` `CLASS_rogue#OPEN1`.

## OPEN2: Finish avoiders use the shared proc-mask builder [severity: minor]

- Resolution: FIXED. `finish_avoiders` calls `prepare_masks_for_proc_system`, preserving correct ranged/melee hand bits. See `BURNDOWN.tsv` `CLASS_rogue#OPEN2`.

## OPEN3: Full spell immunity retains the upstream proc event [severity: minor]

- Resolution: REFUTED. `IMMUNE2` enters the spell-go miss path, where `finish_avoiders` already emits the event. See `BURNDOWN.tsv` `CLASS_rogue#OPEN3`.
