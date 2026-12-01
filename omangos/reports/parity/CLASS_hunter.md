---
area: game/Spells — Hunter class spells (ClassScripts/Hunter.cpp + SPELLFAMILY_HUNTER branches)
slice: TameBeastChannel, TameBeastDummy, ImprovedMendPet, TamingPetRodAura + SPELLFAMILY_HUNTER branches in Spell.cpp / SpellEffects.cpp / SpellAuras.cpp / SpellMgr.cpp / UnitAuraProcHandler.cpp
cpp_root: ../mangos-classic
status: PARITY
resolution: F1 tame refusal moved into `tame_creature` where upstream's triggered-13481 CheckCast runs it (the effect-55 constant was already correct at baseline via 4e872784 — the report's "keyed on 30" was stale); F2 TameBeastChannel ported whole (check_cast HIGHLEVEL/BAD_IMPLICIT_TARGETS + periodic trigger casting through the hunter at his channel object) — Tame Beast works end to end; F3 Improved Mend Pet as an AuraScript on_proc, which required the proc-event rank-chain fill (first-rank fallback + Talent.dbc rank ladders, upstream FillHigherRanks) and periodic proc-flag dispatch; F4 Bestial Wrath boost spells 24395/24396/24397/26592; F5 Entrapment at trap activation. Wyvern Sting stunned-skip no longer mirrored (U105). No DB migration needed (rows verified present)
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
rust: f6d39eaf23e486aa3a660a6431e82b43849abbfc
classic_db: 250a705a462c1acb457d3002359c7e0052c4dafe
dbc_manifest_sha256: 213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb
---

# Summary
Full gameplay scope is PARITY: `Hunter.cpp`, every reachable hunter family branch, tame/pet/trap handling, effective stats and ranged combat, equipment/set gates, trainers, and Nefarian's hunter call. The historical findings below preserve the pre-fix evidence; every one is resolved or explicitly accepted, not an active backlog.

## Full-scope campaign evidence
- Pins: Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`; upstream `ca0775fe352fb67a0e82dc6051f0563187d569a5`; classic-db `250a705a462c1acb457d3002359c7e0052c4dafe`; DBC manifest `213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`.
- Resolved shared seams: base spell/heal crit from effective intellect; effective stat regen; Innervate and health-regen ordering; skill-percentage refresh; Cat/ranged AP formulas; item-set thresholds; relic class gates; all nine Nefarian filters and the Shaman/Warlock effects.
- Focused tests cover those shared seams and hunter ranged AP. The only accepted class-adjacent deviation is the post-purchase `SMSG_TRAINER_LIST` refresh documented in `NPC_RECHECK_2026-08-07_trainers.md`.

# Verified-faithful (historical findings resolved)

## F1: Tame gate keys on effect 30 (ENERGIZE) instead of 55 (TAMECREATURE) — breaks Charge, Bloodrage, Lay on Hands, and every energize consumable [severity: critical]
- C++: `src/game/Spells/SpellEffectDefines.h:81` — `SPELL_EFFECT_TAMECREATURE = 55` (`SPELL_EFFECT_ENERGIZE = 30`); the gate is `Spell::CheckCast`'s `case SPELL_EFFECT_TAMECREATURE` at `Spell.cpp:5338-5389`.
- Rust: `crates/world-core/src/world/cast_state.rs:659` — `const TAME_CREATURE: i32 = 30;` gated by `spell.effect.contains(&TAME_CREATURE)` (line 675), called from `begin_cast` at line 1374. The same repo knows the right value elsewhere: `world.rs:29911` has `const TAME_CREATURE: i32 = 55`.
- Difference: every **player** cast whose template carries effect 30 enters `tame_creature_refusal`. Live DB: **100/6178/11578 (Charge), 2687 (Bloodrage), 2800/10310 (Lay on Hands)**; plus 132 energize spells including every Restore Mana / rage / Thistle Tea consumable (route through `use_item` → `begin_cast`, `world.rs:72352`). Warrior casts Charge at a creature → non-hunter class gate → `SMSG_PET_TAME_FAILURE` byte 6 and the cast silently dies; Bloodrage / a mana potion self-cast → target resolves to the caster (a Player, not Creature, cast_state.rs:685) → `SPELL_FAILED_BAD_TARGETS`. Meanwhile the gate is **dead** for actual taming: 1515's template is `[63, 6, 6]` and 13481 (the only spell carrying 55) is never `begin_cast`. The unit tests pass only because the fixture fabricates a Tame Beast template with `effect = [30, 0, 0]` (cast_state.rs:2957).
- Introduced 2026-08-05 (commit 038a329f).
- Fix: change the constant to 55 — but that alone re-deadens the gate rather than fixing taming (see F2): the refusal must run where the tame actually executes (the 13535→`tame_creature` path, upstream's triggered-13481 `CheckCast`) and/or be special-cased at 1515 cast time. Fix the test fixture too.

## F2: Player Tame Beast (1515) never tames — TameBeastChannel::OnPeriodicTrigger's caster/target redirect is unported [severity: major]
- C++: `Hunter.cpp:35-39` — `OnPeriodicTrigger` sets `data.caster = data.target = aura->GetCaster()` (the hunter), so 13535 is cast by the hunter; `Hunter.cpp:45-52` (`TameBeastDummy`) then resolves the beast via `GetChannelObject()` and casts 13481 (effect 55) at it. Registered to 1515/13535 via `sql/scriptdev2/spell.sql:437-438`.
- Rust: no script is bound to 1515. The generic path: 1515's periodic-trigger aura (effect2, aura 23, trigger 13535, amplitude 20000, implicit target A=6) sits on the **beast**; 13535's own `EffectImplicitTargetA1 = 1` (TARGET_UNIT_CASTER) makes trigger caster/target both the **holder** (`aura_state.rs:1532-1541`, 1505-1514) → `execute_cast(beast, 13535, beast)` → `dummy_effect` 13535 arm (`world.rs:31287`) → `tame_creature(beast, beast)` → bails at `!hunter.is_player()` (`world.rs:42919-42922`). 20-second channel completes, no pet, no error. The GM `.npc tame` path (13481 direct, `world.rs:63222`) works, masking this for bot/factory pets. `TameBeastChannel::OnCheckCast`'s level gate (`SPELL_FAILED_HIGHLEVEL`, Hunter.cpp:25-33) also has no live counterpart.
- Fix: bind an aura script for 1515 that on periodic trigger calls `tame_creature(aura_caster, holder)`, and run `tame_creature_refusal` (with corrected 55) plus the HIGHLEVEL check at 1515 `check_cast`.
- Note: the ledger's M4.s note (UPSTREAM_SYNC.md:2040) claims this flow works — it does not (report to orchestrator; do not edit docs).

## F3: ImprovedMendPet (19572/19573 → 24406 dispel proc) — MISSING [severity: minor]
- C++: `Hunter.cpp:56-67` — `OnProc`: `roll_chance_i(m_amount)` (15%/50%) then trigger 24406 at the pet; bound via `spell.sql:451-452`.
- Rust: MISSING; no OVERRIDE_CLASS_SCRIPTS (aura 112) proc handling anywhere in world-core.
- Fix: an `AuraScript::on_proc` bound to 19572/19573, rolling off the aura amount and casting 24406 at the pet.

## F4: Bestial Wrath (19574) immunity boost spells — MISSING [severity: minor]
- C++: `SpellAuras.cpp:5599-5614` (SPELLFAMILY_HUNTER aura-boost arm) — while 19574 holds, cast 24395/24396/24397/26592 on the pet (CC-immunity package), removed with the aura.
- Rust: MISSING.
- Fix: on 19574 apply/remove (aura script or boost-spell table), cast/remove the four boost spells.

## F5: Entrapment never procs from Immolation/Explosive Trap [severity: minor]
- C++: `Spell.cpp:871` sets `PROC_FLAG_ON_TRAP_ACTIVATION` (0x200000) for hunter trap spells (family mask `0x000020000000001C`); Entrapment 19184/19387/19388 carry `procflags = 2097152`, aura 42 → 19185 root. Frost Trap goes through the separate 18350/13810 pulse path (`SpellEffects.cpp:677-699`).
- Rust: only the Frost Trap pulse path is ported (`world.rs:35008` `tick_frost_trap_entrapment` + `spell_math.rs:167` — that half faithful: rank order 19388/19387/19184, procChance roll, triggered 19185). `PROC_FLAG_ON_TRAP_ACTIVATION` appears nowhere in the proc-flag set (`spells.rs:470-489`).
- Fix: fire the entrapment roll (reusing `entrapment_proc_chance`) at immolation/explosive trap-activation time, or add the trap-activation proc source.

# Historical flagged check (resolved)
- **Wyvern Sting DoT while otherwise stunned**: upstream skips the sleep→DoT hand-over if the victim is still stunned by another aura on removal (SpellAuras.cpp:5590-5605 region); Rust (`aura_state.rs:2224-2228`) fires on every removal. Arguably an upstream code-placement artifact.
  - Resolution: not mirrored. The hand-over fires on every removal of the sleep, stunned or not
    (`aura_state.rs`, the Wyvern Sting tail of the removal path), pinned by
    `a_wyvern_sleep_hands_over_its_dot_even_on_an_otherwise_stunned_victim`. Upstream bug U105 in
    `docs/porting/UPSTREAM_BUGS.md`, fixed in 18ae1644; the code comments that cited it as U32 now
    carry U105.

# Verified-faithful (do not touch)
- TamingPetRodAura port (`taming_the_beast.rs:146-167`) + rod→quest-tame pair table (12 pairs incl. crossed 19687→19676 / 19693→19684).
- Freezing Trap DR group (`spells.rs:1062-1066`).
- Readiness (23989): `remove_player_family_cooldowns` (`world.rs:75629`).
- Mongoose Bite / Counterattack: aura-states 1/7, rank sets complete, `check_cast` wired.
- Tame refusal bytes/ordering (cast_state.rs:652-723) — only the trigger condition (F1) is wrong.
- Effect constants SUMMON_PET=56, FEED_PET=101, LEARN_SPELL=36, LEARN_PET_SPELL=57; SPELLFAMILY_HUNTER=9.
- Empty upstream arms confirmed empty; Steady Shot arm is TBC-dead code; Feign Death aura 66 exists (world.rs:51519).

# Historical ledger observations

These observations describe the initial audit snapshot and are superseded by the full-scope class
ownership/sync rows and campaign resolution above.
- UPSTREAM_SYNC.md:2040 (M4.s) claims the Tame Beast 13535 chain delivers a pet — contradicted by F2.
- `taming_the_beast.rs:22-30` module doc claims `remove_aura` never dispatches `on_remove` — stale.
- `hunter.rs:40-58` (Refocus 24531) provenance points at C++ that does not exist — behavior is an extension; tag should say so.
- `cast_state.rs:659` doc comment cites Spell.cpp:5338-5389 while the constant contradicts the cited code.

# Historical deferral (closed or outside class ownership)
- Pet persistence/feeding/loyalty/stable/Mend-Pet riders — UPSTREAM_SYNC.md "Minimal pets (M4.s)" / M7 pet system.
