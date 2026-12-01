---
area: Warrior class spells and class-family engine branches
status: PARITY
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
rust: f6d39eaf23e486aa3a660a6431e82b43849abbfc
classic_db: 250a705a462c1acb457d3002359c7e0052c4dafe
dbc_manifest_sha256: 213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb
resolution: Historical F1-F6 were fixed in the recorded 2026-08-07 pass; U31 is an explicit upstream-bug decision.
---

# Warrior class-spell parity audit (CMaNGOS classic → OMaNGOS)

Full gameplay scope is PARITY: `Warrior.cpp`, every reachable warrior rage/weapon/stance/proc branch, shared crit/stats/regen and combat-skill percentages, equipment/set gates, trainers, and Nefarian's warrior call. Pins: Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`; upstream `ca0775fe352fb67a0e82dc6051f0563187d569a5`; classic-db `250a705a462c1acb457d3002359c7e0052c4dafe`; DBC manifest `213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`.

The campaign confirmed resolved shared base spell/heal crit, effective stats/regen, Innervate, health-regen order, immediate skill-percentage refresh, Cat/ranged AP, item-set thresholds, relic gates, and all nine Nefarian filters plus Shaman/Warlock effects. Focused tests pin each seam. The only accepted class-adjacent deviation is the post-purchase `SMSG_TRAINER_LIST` refresh in `NPC_RECHECK_2026-08-07_trainers.md`. The primary walkthrough and summary table below preserve the pre-fix audit snapshot; their historical `MISSING`/`DIVERGENCE` labels are not current status.

- **Area:** `src/game/Spells/Scripts/Scripting/ClassScripts/Warrior.cpp` + `SPELLFAMILY_WARRIOR` branches in `game/Spells/*.cpp`
- **CPP root:** `../mangos-classic`
- **Rust root:** `.`
- **Status: FIXED 2026-08-07** — all 6 CONFIRMED findings resolved plus the flagged Retaliation item, merged to main (fixer commit `a4b6355b`).
  F1 Deep Wounds → 12721 bleed with hand-selected weapon damage; F2 Sweeping Strikes 12292/18765 duplicate strike; F3 Shield Slam 50% dispel roll + 29448 skip; F4 Bloodrage `on_remove` unpins forced combat; F5 scripted-proc charge consumption (`AuraScript::on_proc` now returns bool = OK/FAILED); F6 Bloodthirst BTAura self-cast per rank. Retaliation now mirrors upstream bug-for-bug (frontal = 20240 + 22858, rear = 20240 only, no charge) — recorded as U31 in `docs/porting/UPSTREAM_BUGS.md`.
- Checked: 2026-08-07 (verifier: class-parity session). Baseline HEAD b89f06ab.

## PRIMARY: Warrior.cpp scripts, one by one

**1. IntimidatingShout (5246) — PARITY.**
C++ `Warrior.cpp:23-31`: veto when `eff != EFFECT_INDEX_0 && target == m_targets.getUnitTarget()`. Rust `crates/content/src/spells/warrior.rs:101-112` implements the identical predicate `!(eff_index != 0 && ctx.is_primary_target())`; `is_primary_target` (`crates/world-core/src/world.rs:7180`) is `current_explicit_target == me`, and the hook is dispatched per-effect from `cast_state.rs:2278-2280`. Bound to 5246 in code (`warrior.rs:144`), matching upstream `sql/scriptdev2/spell.sql (5246,'spell_intimidating_shout')`. (The Rust doc comment describes effect 0 as "the disorient" while 5246's effect 0 is actually the 20511 trigger per `spell_template` — doc nit only; the code is exact.)

**2. WarriorExecute (5308/20658/20660/20661/20662) — PARITY.**
C++ `Warrior.cpp:34-42`: `basePoints0 = CalculateSpellEffectValue(eff0) + rage × DmgMultiplier[0]`, then `CastCustomSpell(target, 20647, …)` from `OnCast` (fires even if the main spell misses). Rust `warrior.rs:24-40` computes `base + (rage as f32 × multiplier) as i32` and calls `cast_custom_triggered`. Verified the unit math end to end: rage is stored raw ×10 (`entities.rs:1988,2654` — cap 1000), `dmgmultiplier1 = 0.3` for 5308 (live DB), so 0.3 × raw = 3 dmg per displayed rage point = the 1.12 tooltip. `cast_custom_damage` (`world.rs:75586+`) seeds bp0 into the child's first SCHOOL_DAMAGE effect exactly like `CastCustomSpell` seeding `m_currentBasePoints`. `dispatch_spell_on_cast` (`cast_state.rs:1924-1927`) runs after cost is paid and independent of the main spell's per-target miss list — the "main spell can not hit and child still hits" quirk is preserved. Rank bindings (`warrior.rs:136-138`) match the DB's `spell_scripts` rows exactly (5 ranks + 20647).

**3. WarriorExecuteDamage (20647) — PARITY.**
C++ `Warrior.cpp:44-51`: `OnHit` zeroes rage only on `SPELL_MISS_NONE`. Rust `warrior.rs:46-51`; `dispatch_spell_on_hit` is reached only from `land_spell`, which misses branch away from (`world.rs:33543-33545`) — the miss guard is structural. `set_unit_power(caster, 0)` = `SetPower(POWER_RAGE, 0)`.

**4. Bloodrage (aura 29131) — CONFIRMED-DIVERGENCE (minor): F4 below.** Apply-side is faithful.

**5. RetaliationWarrior (aura 20230) — FLAGGED (upstream bug, deliberately not mirrored) + CONFIRMED minor (charges): F5/F6 below.**

**6. Registrations — PARITY.** `LoadWarriorScripts` (`Warrior.cpp:76-83`) ↔ `register` (`warrior.rs:134-158`); id bindings verified against `vanilla.spell_scripts` (query returned exactly 5308/20658/20660/20661/20662 → execute, 20647 → execute_damage, 29131 → bloodrage, 20230 → retaliation_warrior). WarriorsWrath 21977 is bound in code, matching `SpellEffects.cpp` `case 21977` (see below). Wired into the world via `crates/content/src/spells.rs:30`.

# Verified-faithful (historical findings resolved)

### F1: Deep Wounds proc does nothing — the warrior proc-handler arm is unported [severity: **major**]
- **C++:** `UnitAuraProcHandler.cpp:1315-1345` (`HandleProcTriggerSpellAuraProc`, `SPELLFAMILY_WARRIOR`): for icon-243 auras 12834/12849/12867 it **replaces** the data trigger with 12721 and computes `basepoints[0] = avg weapon damage × {0.2, 0.4, 0.6} / 6` (offhand chosen when `getAttackTimer(BASE) > getAttackTimer(OFF)`).
- **Rust:** MISSING. Searched `12721`, `12834`, `12162|12850|12868`, `Deep Wounds`, `deep_wounds` across all crates — zero hits outside playerbot item pools. The generic kind-42 engine (`world.rs:48330-48575`, `auras.rs:667-672`) would fire the template's own `effecttriggerspell1 = 12162` (live DB), and 12162 is `effect1 = 3` (DUMMY) with no bound script — a no-op.
- **Difference / concrete input:** a warrior with Deep Wounds crits: upstream applies the 12721 bleed (e.g. 2.4-speed MH avg 60 dmg, rank 3 → 36 over 6 ticks); Rust applies nothing. `spell_proc_event` row for 12834 (`procex = 2`, crit-only) exists in the live DB, so the crit gate fires the wrong (empty) payload.
- **Reachability:** Arms tier-3 talent, 3 ranks; talents are learnable in the port (M4.q shipped per `UPSTREAM_SYNC.md:2138`). Every warrior crit with the talent hits this path.
- **Fix sketch:** port the icon-243 arm — intercept the proc for 12834/12849/12867, cast 12721 with computed weapon-damage basepoints (the `cast_custom_damage` plumbing already exists for Execute).

### F2: Sweeping Strikes buff does nothing — the 12292 dummy-proc arm is unported [severity: **major**]
- **C++:** `UnitAuraProcHandler.cpp:810-843` (`HandleDummyAuraProc`, `case 12292/18765`): on a melee proc, pick `SelectRandomUnfriendlyTarget(pVictim)` and replicate the strike — 26654 for Whirlwind, 26654/12723 split on Execute (`TargetAuraState == HEALTHLESS_20_PERCENT`), else 12723 with `basepoints[0] = damage`; guarded against chaining off 26654/12723.
- **Rust:** MISSING. `12292|12723|26654|sweeping` appear nowhere in `world-core`/`content` (only playerbot spell-name data). The Rust dummy-proc dispatcher `dummy_aura_procs`/`handle_dummy_aura_proc` (`world.rs:48679-48840`) implements only Mage Ignite, Combustion, and Paladin Reckoning. 12292 is `EffectApplyAuraName1 = 4` (DUMMY), `proccharges = 5` (live DB), so its procs fall through every arm.
- **Difference / concrete input:** Arms warrior casts Sweeping Strikes (12292) and hits mob A with mob B in range — upstream lands a duplicated hit on B (5 charges); Rust: the buff applies, nothing ever procs, charges never spend.
- **Reachability:** 30-point Arms talent (the spell is the talent's own id); learnable in the port.
- **Fix sketch:** add a 12292 arm to `dummy_aura_procs` (or a native AuraScript `on_proc`): random other hostile near the victim, cast 12723 custom-basepoints = the triggering damage (26654 for the Whirlwind/Execute-above-20% cases), and consume a charge.

### F3: Shield Slam dispels 100% of the time instead of 50% [severity: minor]
- **C++:** `SpellEffects.cpp:2470-2472` (`Spell::EffectDispel`): `if (family == SPELLFAMILY_WARRIOR && (flags & 0x0000000100000000) && !roll_chance_i(50)) return;` (also skips holder 29448 unconditionally at :2485).
- **Rust:** `world.rs:31805-31890` (`fn dispel`) — no warrior pre-roll, no 29448 skip; the `DISPEL` effect arm (`world.rs:30487-30500`) calls it unconditionally.
- **Difference / concrete input:** Shield Slam r1 23922 (`effect1 = 38`, `spellfamilyflags = 4328521728` = contains 0x1_0000_0000 — live DB) vs any magic-buffed target: upstream strips a buff on ~half of casts; Rust strips one every cast.
- **Reachability:** Protection 31-point talent, 4 ranks (23922-23925 all carry effect 38).
- **Fix sketch:** in the `DISPEL` arm (or `fn dispel`), early-return on `family == WARRIOR && flags & 0x1_0000_0000 && !roll(50%)`; optionally add the 29448 holder skip.

### F4: Bloodrage cancelled early leaves the warrior combat-pinned [severity: minor]
- **C++:** `Warrior.cpp:53-61` (`Bloodrage::OnApply`): `SetForcedCombat(apply)` — forced combat is **cleared the moment the aura is removed**, including a right-click cancel.
- **Rust:** `warrior.rs:63-68` implements only `on_apply` → `force_combat_for_aura` (`world.rs:75558-75584`), which pins `player_combat_until` to the aura's **original expiry instant** and never revisits it. The `AuraScript::on_remove` hook exists (`scripts.rs:699`) but Bloodrage doesn't use it, and nothing else clears the pin.
- **Difference / concrete input:** cast Bloodrage (2687 → aura 29131, 10 s), cancel the buff at t=1 s: upstream drops forced combat immediately; Rust keeps the player combat-flagged for the remaining ~9 s.
- **Fix sketch:** implement `on_remove` for Bloodrage clearing/shortening the `player_combat_until` entry (or make `force_combat_for_aura` register a removal-keyed pin).

### F5: Scripted aura procs never consume proc charges (Retaliation's 30-charge cap) [severity: minor]
- **C++:** the proc walk drops a charge per successful proc for every charged holder (`UnitAuraProcHandler.cpp:481-500` + the holder `DropAuraCharge` tail); 20230 has `proccharges = 30` (live DB) — max 30 counterattacks per 15 s window.
- **Rust:** the data-driven trigger loop consumes charges (`world.rs:48562-48566` `consume_charge`), but the **native AuraScript proc loop** (`world.rs:48581-48597`) calls `check_proc`/`on_proc` with no `consume_charge` after; `scripted_proc_auras` (`world.rs:48842-48869`) doesn't touch charges either.
- **Difference / concrete input:** warrior with Retaliation swarmed by >30 melee swings in 15 s: upstream stops at 30 counterattacks; Rust counterattacks every swing.
- **Fix sketch:** after `script.on_proc(...)` in the scripted loop, mirror the trigger arm: `if consume_charge(holder, spell) { remove_aura }`.

### F6: Bloodthirst's next-5-hits heal buff (23885 → 23880) is never applied [severity: minor]
- **C++:** `Spell.cpp:1299-1315`: after Bloodthirst's damage lands, the caster self-casts the BTAura — 23881→23885, 23892→23886, 23893→23887, 23894→23888 (each a 5-charge `PROC_TRIGGER_SPELL` of the 23880 heal, per live DB).
- **Rust:** MISSING. `23885|23886|23887|23888|23880|BTAura` — zero hits in `world-core`/`content` (only playerbot item-id pools). The Bloodthirst **damage** rider is ported, the follow-up buff cast is not.
- **Difference / concrete input:** cast Bloodthirst 23881: upstream the warrior's next 5 melee hits each heal (23880); Rust no buff, no heals.
- **Fix sketch:** a `SpellScript::on_hit`/post-damage hook on 23881/23892/23893/23894 (the warrior.rs registry is the natural home) self-casting the mapped BTAura.

## Historical flagged decision (accepted)

- **Retaliation: Rust fires one strike with the vanilla-correct facing gate; upstream at this baseline fires TWO strikes with two contradictory gates.** Upstream dispatch (`UnitAuraProcHandler.cpp:481-484`) runs the AuraScript `OnProc` (`Warrior.cpp:63-74` — casts **20240**, gate `victim->IsFacingTargetsBack(attacker)`, which per `Object.cpp:1530-1544` returns false whenever the attacker faces the victim, i.e. it almost never vetoes and does **not** veto rear attacks), and because it returns `SPELL_AURA_PROC_OK` the legacy `HandleDummyAuraProc` `case 20230` (`UnitAuraProcHandler.cpp:844-853`) **also** runs, triggering **22858** with the real from-behind gate (`!HasInArc(pVictim)`). Net upstream: frontal swing → 2 counterattacks, rear swing → 1 (from the script). Rust (`warrior.rs:80-91` + `world.rs:78405` `attacker_behind`): frontal swing → 1 × 20240, rear swing → 0 — which is 1.12 retail behavior and clearly the upstream script author's intent. Mirroring the upstream double-fire would be mirroring a bug. Recommend recording it in `docs/porting/UPSTREAM_BUGS.md` rather than changing code.
  - Resolution: not mirrored, and recorded. One 20240 strike for a frontal swing, none for a rear
    one (`RetaliationWarrior`, `crates/content/src/spells/warrior.rs`), pinned by
    `retaliation_answers_a_frontal_swing_once_and_ignores_a_rear_swing`. Upstream bug U31 in
    `docs/porting/UPSTREAM_BUGS.md` (Retaliation answers a frontal swing twice, and its rear-attack
    gate never fires). No code change in this pass.

## Verified-faithful (checked, holds)

- **Bloodthirst AP formula** — `SpellEffects.cpp:~278` `damage × AP / 100` gated on icon 38 + flag 0x2000000 ↔ `spells.rs:4543-4548` identical gate and float-then-truncate order.
- **Shield Slam block-value rider** — `SpellEffects.cpp:~285` `damage += GetShieldBlockValue()` ↔ `spells.rs:4549-4552`; `shield_block_value` (`spell_math.rs:850`) folds flat + `MOD_SHIELD_BLOCKVALUE` slots, with tests.
- **Execute rage units** — raw ×10 storage (`entities.rs:2654`) × `dmgmultiplier1 = 0.3` (DB) = 3 dmg/displayed-rage.
- **Overpower dodge mark** — `UnitAuraProcHandler.cpp:331-338` ↔ `world.rs:37814-37829`; expiry clears the combo mark (`world.rs:37850-37858`), death clears it (`world.rs:52364`).
- **Overpower/Revenge cast gate** — `Spell.cpp:4735-4737` ↔ `cast_state.rs:1071-1090` exact, including combo-target equality.
- **Revenge aura-state arming** — `UnitAuraProcHandler.cpp:296-330` ↔ `world.rs:37770-37812` clause-for-clause; window 4000 ms both sides.
- **Stance gating** — pinned by tests (`cast_state.rs:2703-2714`, `map_data_reads.rs:5080-5089`).
- **Hamstring PvP duration cap** — `SpellMgr.cpp:2669-2675` ↔ `spells.rs:1079-1080` (`DiminishingGroup::LimitOnly`).
- **Rage formula** — `Player.cpp:2269-2291` ↔ `combat_math.rs:383-396` + `world.rs:79261-79291` term-for-term.
- **Warrior's Wrath** — `SpellEffects.cpp:1315-1324` (`case 21977` → 21887) ↔ `warrior.rs:121-131` + binding at :146.
- **Retaliation strike delivery** — 20240 effect 17 (WEAPON_DAMAGE_NOSCHOOL) implemented (`world.rs:77396-77413`).
- **Bloodrage apply-side combat force** — present; only the early-removal edge diverges (F4).

## Historical scope notes

- `Spell.cpp:3222` `case SPELLFAMILY_WARRIOR: break;` — nothing to port.
- Nefarian class-call surfaces were outside the original warrior-kit pass; the full-scope campaign
  subsequently verified all nine target filters, Corrupted Totems, the Warlock periodic effect, and
  the stance-lock override.
- None of F1-F6 appear on any Missing list, in `M4I_AUDIT.md`, or `UPSTREAM_BUGS.md` — all six are **untracked** gaps; the Retaliation flag belongs in `UPSTREAM_BUGS.md`.

## Historical pre-fix summary table

| # | Item | Verdict | Severity | Refs (C++ ↔ Rust) |
|---|------|---------|----------|--------------------|
| 1 | Intimidating Shout script (5246) | PARITY | — | Warrior.cpp:23-31 ↔ warrior.rs:101-112 |
| 2 | Execute script (5 ranks → 20647) | PARITY | — | Warrior.cpp:34-42 ↔ warrior.rs:24-40 |
| 3 | Execute-damage rage zero (20647) | PARITY | — | Warrior.cpp:44-51 ↔ warrior.rs:46-51 |
| 4 | Bloodrage forced combat — apply | PARITY | — | Warrior.cpp:53-61 ↔ warrior.rs:63-68 |
| 5 | Bloodrage early-removal unpin | **DIVERGENCE (F4)** | minor | Warrior.cpp:59 ↔ world.rs:75558-75584 |
| 6 | Retaliation single vs double strike | **FLAGGED** (upstream bug) | — | Warrior.cpp:63-74 ↔ warrior.rs:80-91 |
| 7 | Scripted-proc charge consumption | **DIVERGENCE (F5)** | minor | UnitAuraProcHandler.cpp:481-500 ↔ world.rs:48581-48597 |
| 8 | Script registrations / spell ids | PARITY | — | Warrior.cpp:76-83 ↔ warrior.rs:134-158 |
| 9 | Bloodthirst AP damage | PARITY | — | SpellEffects.cpp:~278 ↔ spells.rs:4543-4548 |
| 10 | Bloodthirst heal buff 23885/23880 | **MISSING (F6)** | minor | Spell.cpp:1299-1315 ↔ nowhere |
| 11 | Shield Slam +block value | PARITY | — | SpellEffects.cpp:~285 ↔ spells.rs:4549-4552 |
| 12 | Shield Slam 50% dispel roll | **MISSING (F3)** | minor | SpellEffects.cpp:2470-2472 ↔ world.rs:31805-31890 |
| 13 | Deep Wounds proc → 12721 DoT | **MISSING (F1)** | **major** | UnitAuraProcHandler.cpp:1315-1345 ↔ nowhere |
| 14 | Sweeping Strikes proc (12292) | **MISSING (F2)** | **major** | UnitAuraProcHandler.cpp:810-843 ↔ nowhere |
| 15 | Overpower dodge mark + expiry | PARITY | — | UnitAuraProcHandler.cpp:331-338 ↔ world.rs:37814-37858 |
| 16 | Overpower/warrior combo cast gate | PARITY | — | Spell.cpp:4735-4737 ↔ cast_state.rs:1071-1090 |
| 17 | Revenge AURA_STATE_DEFENSE window | PARITY | — | UnitAuraProcHandler.cpp:296-330 ↔ world.rs:37770-37812 |
| 18 | Hamstring DR LimitOnly | PARITY | — | SpellMgr.cpp:2669-2675 ↔ spells.rs:1079-1080 |
| 19 | Rage reward formula | PARITY | — | Player.cpp:2269-2291 ↔ combat_math.rs:383-396 |
| 20 | Warrior's Wrath 21977 → 21887 | PARITY | — | SpellEffects.cpp:1315-1324 ↔ warrior.rs:121-131 |
| 21 | Nefarian class calls | out of scope (BWL content gap) | — | — |
