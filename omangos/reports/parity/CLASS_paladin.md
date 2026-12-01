---
area: Paladin class spells and class-family engine branches
status: PARITY
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
rust: f6d39eaf23e486aa3a660a6431e82b43849abbfc
classic_db: 250a705a462c1acb457d3002359c7e0052c4dafe
dbc_manifest_sha256: 213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb
resolution: Historical F1-F9 were fixed in the recorded 2026-08-07 pass; U36 remains an explicit upstream-bug decision.
---

# Paladin class-spell parity audit — OMaNGOS vs CMaNGOS Classic

**Scope:** `src/game/Spells/Scripts/Scripting/ClassScripts/Paladin.cpp` vs `crates/content/src/spells/paladin.rs` (primary); SPELLFAMILY_PALADIN branches in `SpellAuras.cpp`, `SpellEffects.cpp`, `SpellMgr.cpp/h`, `Spell.cpp`, `UnitAuraProcHandler.cpp` (secondary).
Full gameplay scope is PARITY, including shared crit/stats/regen, combat-skill percentage refresh, Cat/ranged AP formulas, item-set thresholds, relic class gates, trainers, and all nine Nefarian target filters plus the Shaman/Warlock class-call effects. Pins: Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`; upstream `ca0775fe352fb67a0e82dc6051f0563187d569a5`; classic-db `250a705a462c1acb457d3002359c7e0052c4dafe`; DBC manifest `213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`.

Focused tests pin the shared base spell/heal crit calculation, effective stats and regen, Innervate, health-regen order, skill refresh path, ranged/Cat AP, set thresholds, relic gates, and Nefarian filters. The only accepted class-adjacent deviation is the post-purchase `SMSG_TRAINER_LIST` refresh in `NPC_RECHECK_2026-08-07_trainers.md`. The detailed F1-F9 text below is retained as pre-fix evidence, not an active backlog.

**Verdict: FIXED 2026-08-07** (fixer commit `5e889e9e`, merged to main). F1 Holy Light / Flash of Light heal again (the icon-70/242 script-effect arm plus the missing custom-base-point read on a HEAL effect); F2 Judgement of Seal of Command deals damage again (icon-561 dummy hop), which also makes the already-ported halving script reachable; F3 verified covered by the hunter branch's rank-chain fill, with a test pinning all four talent ladders; F4 Illumination live, including the heal/helpful proc lane it needed (`PrepareMasksForProcSystem` ported, `ProcInfo.is_heal` made real); F5 Eye for an Eye; F6 Seal of the Crusader's float curve applied ONCE — upstream's legacy arm double-dips and is deliberately not ported (defect U36); F7 SoR level penalty plus a real crit-capable proc cast; F8 Holy Shock damages neutrals; F9 exact DI failure codes. Ranged proc flags fell out of the new mask function. Blessing of Light verified inert on 1.12 data on both sides — no change.
Checked: 2026-08-07 (baseline HEAD b89f06ab). CPP root: ../mangos-classic

# Verified-faithful (historical findings resolved)

### F1. Holy Light and Flash of Light heal nothing [critical]
- C++: `SpellEffects.cpp:4151-4171` (`Spell::EffectScriptEffect`, `SPELLFAMILY_PALADIN`) — icon 70 (Holy Light) → `CastCustomSpell(unitTarget, 19968, &heal, &spellid, …)`, icon 242 (Flash of Light) → `19993`. All 14 HL/FoL ranks (635…10329, 19750…19943) are `SPELL_EFFECT_SCRIPT_EFFECT` (77) carriers — the triggered 19968/19993 IS the heal.
- Rust: MISSING. `world.rs:31699` `script_effect` has arms only for 20271 and the Knock-Away family; HL/FoL fall to the `other` arm (:31764) → `tracing::warn!("script effect not scripted")` and **zero heal** (mana still spent).
- Proof: `local.log` contains 60× `script effect not scripted spell=19940` (Flash of Light r3). Migration `0002_spell_template_bonus_coefficients.sql:144` already provisions 19968's 0.714 coefficient — the arm was planned, never ported.
- Fix: port the two-line `EffectScriptEffect` arm (icon 70 → cast 19968 with bp0 = rolled value, icon 242 → 19993), mirroring the C++'s triggered flags and the `SpellMgr.cpp:166-169` cast-time-0 workaround for 19968.

### F2. Judging Seal of Command deals zero damage (icon-561 dummy hop missing) [critical]
- C++: `SpellEffects.cpp:1455-1463` (`Spell::EffectDummy`, icon 561) — the Judgement-of-Command intermediates (20425, 20961, 20967, …) are DUMMY spells whose `m_currentBasePoints[eff_idx]` names the real damage spell (20425 → bp 20466+1 = **20467**), which upstream then casts. Chain: Judgement 20271 → seal eff-2 value (SoC 20375 → 20425) → icon-561 dummy → 20467.
- Rust: MISSING. `world.rs:31384` `dummy_effect` has no arm for these ids. `paladin.rs:290` correctly binds the halving script to 20467/20963-20966 — but those spells are **unreachable**; a ret paladin's Judgement of Seal of Command does nothing.
- Fix: add the icon-561 arm to `dummy_effect`: resolve `base_points[slot]+base_dice[slot]` to a spell id and `execute_cast` it at the target.

### F3. `spell_proc_event` rank propagation missing — Reckoning/Holy Shield/Vengeance lose their proc gates at rank ≥ 2 [major]
- C++: `SpellMgr.cpp:513-560` (`SpellRankHelper::FillHigherRanks`) — a first-rank `spell_proc_event` row is copied to every higher rank.
- Rust: `spells.rs:2893-2924, 3331-3333` — `proc_events` is exact-id lookup, no first-in-chain fallback (contrast `item_enchant_proc_chance` at :3336-3352, which DOES resolve the chain).
- Data: rows only for 20177 (Reckoning r1, crit-only), 20925 (Holy Shield r1, block-only), 20049 (Vengeance r1, crit-only), 9799 (EfaE r1). Ranks 20179-20182, 20927/20928, 20056-20059, 25988 have none → Reckoning r2-5 proc on any taken hit, Holy Shield r2-3 burn charges on any swing, Vengeance r2-5 apply on every landed hit.
- Fix: resolve `proc_event()` through the first spell in the rank chain when the exact id has no row. NOTE: this is the SAME fix as Priest report F3 (`FillHigherRanks`) — the PRIEST fixer owns it; verify it exists in your tree before implementing, skip+report if present.

### F4. Illumination does nothing [major]
- C++: `UnitAuraProcHandler.cpp:1410-1444` (icon 241) — on a crit heal, override the talent's inert trigger (18350) with **20272** energize, basepoints = the original HL/FoL/Holy Shock rank's `manaCost`.
- Rust: MISSING. Root cause wider: heal events never dispatch procs — `spells.rs:473-489` models no helpful-spell proc flags; `world.rs:48472` "No heal-proc path is dispatched".
- Reachability: Illumination 20210-20215, procflags 17408 (heal-crit). Holy paladin mana economy materially wrong.
- Fix: dispatch a proc event on spell crits of heals (new PROC_FLAG pair) and port the icon-241 override (20272 with the original spell's manacost). The PALADIN fixer owns the heal-crit proc dispatch lane (the Priest report flags the same seam; Mage F4/Persistent Shield also wants it).

### F5. Eye for an Eye never procs [major]
- C++: `UnitAuraProcHandler.cpp:794-809` (`HandleDummyAuraProc`, `case 9799/25988`) — on taking a *spell* crit, reflect `triggerAmount%` of `damage+absorb`, capped at 50% of own max health, via 25997.
- Rust: `world.rs:48745-48841` has no 9799/25988 arm. procflags 0x20000 (TAKE_HARMFUL_SPELL) IS dispatched by the Rust pipeline — only the arm is missing.
- Fix: add the 9799/25988 arm (magic-crit-taken gate + 30%-of-damage capped at half max health → cast 25997 at the attacker); rank-2's crit gate additionally needs F3.

### F6. Seal of the Crusader reduction truncated to integer [minor]
- C++: `Paladin.cpp:32-33` — `float reduction = (-100.0f * amount) / (amount + 100.0f)` = **−28.5714%** for amount 40.
- Rust: `paladin.rs:176-183` — integer math = **−28**; `apply_mainhand_damage_pct` takes `i32`.
- Fix: compute and store the modifier as f32/f64.

### F7. Seal of Righteousness proc drops the level penalty on the spell-power term [minor]
- C++: `UnitAuraProcHandler.cpp:1144` — `damagePoint += bonusDamage * coeff * CalculateLevelPenalty(dummySpell)`; SoR r1 (20154, spellLevel 1) ⇒ ×0.2875.
- Rust: `world.rs:48920-48934` — `damage += bonus * coeff`, explicit "deliberately NO level penalty" comment — but that justifies omitting it from the *percent chain*, while upstream's SP term itself carries the penalty. Low-level paladins get up to ~3.5× the upstream SP contribution on ranks 1-2. Everything else in the formula matches line-for-line.
- Fix: multiply the SP term by the ported level penalty.

### F8. Holy Shock heals neutral targets that upstream damages [minor]
- C++: `SpellEffects.cpp:1448-1451` — `CanAssistSpell(unitTarget)` (reaction ≥ FRIENDLY) picks heal, else hurt. Neutral → **hurt**.
- Rust: `paladin.rs:222-238` — `if ctx.is_enemy(caster) { hurt } else { heal }`; neutral → not enemy → **heal**.
- Fix: use a `can_assist`/`is_friend` test (`world.rs:58899`) instead of `!is_enemy`.

### F9. Divine Intervention returns the wrong failure codes [minor]
- C++: `Paladin.cpp:144-152` — `SPELL_FAILED_BAD_IMPLICIT_TARGETS` / `SPELL_FAILED_TARGET_AURASTATE`.
- Rust: `paladin.rs:24-36` — `CastDenied::BadTargets` / `CastDenied::CasterAuraState`. Client shows a different error string. Blocker ids match (23333/23335/34976).
- Fix: extend `CastDenied` with the two exact codes or map these variants for this script.

## Historical flagged decisions (resolved or accepted)
- **SotC second reduction (upstream double-dip):** upstream HEAD applies BOTH the hardcoded `/= 1.4` arm (SpellAuras.cpp:1561-1573) AND the script's −28.57% TOTAL_PCT. The Rust port applies only the script half. Mirroring = porting a probable upstream bug (~−49% combined); not mirroring = deliberate deviation. Surface, don't silently pick.
- **SoR proc cannot crit / manual percent chain:** upstream lands the proc as a real `CastCustomSpell(25742…)` (crit-capable, own SMSG_SPELL_GO); Rust reimplements the percent chain inline and skips the crit roll (documented at world.rs:48934-48944).
- **Ranged proc flags unmodeled (engine infra):** no TAKE/DEAL_RANGED proc flags → Judgement of Wisdom never restores mana to ranged attackers; Holy Shield's ranged-taken bits dead.
- **Blessing of Light benefit vs the trigger heals:** the DB affect masks match the script-effect carriers, not the landing heals 19968/19993 — upstream's `isAffectedOnSpell(19968)` also fails on this data. After F1, verify against a live cmangos before assuming BoL must add to the landed heal.

## Verified-faithful (do not touch)
- Registration parity: all 7 upstream `LoadPaladinScripts` entries covered by id and name.
- Judgement intermediates: rank tables byte-identical; trigger routing lands on the attacker who self-casts, matching upstream.
- Base Judgement 20271 (world.rs:31709-31727): seal search, CalculateSimpleValue, remove-seal-then-cast order all match; missing `IsSealSpell` filter refuted as a no-op (only 24224 zzOLD).
- Judgement of Command halving (`!stunned → /2` before SP/percent chain); vanilla rank set 20467/20963-20966.
- Forbearance: carrier set exact; lands on the spell's target; mechanic-25 immunity blocks re-cast.
- Holy Shock rank table; `is_seal` mask 0x0A000200; AURA_STATE_JUDGEMENT set/remove semantics.
- SoR proc-spell rank table identical; Improved SoR 43743 TBC-only no-op both sides.
- Seal of Command PPM (ppm 7, cd 1000, same fallback ladder).
- Blessing exclusivity data-driven via spell group 7 on both sides.

## Historical ledger observations

These observations describe the initial audit snapshot and are superseded by the full-scope class
ownership/sync rows and campaign resolution above.
- `paladin.rs:14-17` doc comment mislabels the DI blockers — 23333/23335/34976 are the battleground flag-carrier auras, not Hand of Sacrifice/Divine Shield/Divine Protection.
- `paladin.rs:116-119` comment calls `ctx.me()` "the judged victim" — it is the proc's counterparty (the attacker).
- `world.rs:48771` `const RECKONING: u32 = 20178` arm in `handle_dummy_aura_proc` is dead code (20178 is the triggered extra-attack spell, never a dummy aura).
- At the initial audit, the generic Spells/auras row was a bare `partial` and did not name F1-F5;
  the dedicated playable-class row now records the completed audit.

## Coverage
- Primary 7/7 scripts + the two extra Rust ports traced. Secondary: all 11 SPELLFAMILY_PALADIN grep hits read. Spell.cpp:4776 (Corrupted Mind fizzle) noted — owned by the shaman fixer's override-script gate. Redoubt (20128) shares F3's risk family, not individually traced.
- Tests: none run (read-only audit); existing paladin.rs tests pin tables/constants, none exercise the broken chains (F1/F2 invisible to them).
