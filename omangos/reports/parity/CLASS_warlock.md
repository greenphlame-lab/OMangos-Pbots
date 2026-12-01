---
area: game/Spells — Warlock class (ClassScripts/Warlock.cpp + SPELLFAMILY_WARLOCK branches)
slice: whole area (primary: Warlock.cpp vs crates/content/src/spells/warlock.rs; secondary: SpellAuras/SpellEffects/Spell/SpellMgr/SpellStacking/UnitAuraProcHandler warlock branches)
cpp_root: ../mangos-classic
status: PARITY
resolution: F1 Life Tap all six ranks; F2 INSTAKILL-only spells dispatch their bound script before the kill (Demonic Sacrifice grants its buff); F3 Improved Life Tap scales only the mana; F4 Nightfall and F5 Pyroclasm as AuraScript procs riding the scripted walk (required periodic proc-flag dispatch from the damage and leech ticks); F6 sacrifice buff stripped on pet summon; F7 Life Tap check-cast fizzle + 28830 fold + SpellDamageBonusTaken; F8 Fire Shield self-cast guard. Expansion: exact upstream failure codes (CastDenied grew TargetAurastate/BadImplicitTargets/TooManyOfItem), Life Tap grants mana via a real 31818 energize, Inferno 22703/22764 non-triggered, Devour Magic mirrors upstream self-target semantics, and migration 0008 ports the missing scriptdev2 spell_scripts rows (42010 verified absent upstream — faithful no-op)
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
rust: f6d39eaf23e486aa3a660a6431e82b43849abbfc
classic_db: 250a705a462c1acb457d3002359c7e0052c4dafe
dbc_manifest_sha256: 213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb
---

# Summary
Full gameplay scope is PARITY: `Warlock.cpp`, every reachable warlock family/pet/periodic/proc branch, shared stats/regen and equipment gates, trainers, and Nefarian's warlock call including its periodic Infernal summon. The historical findings below preserve the pre-fix evidence; every one is resolved or explicitly accepted.

## Full-scope campaign evidence
- Pins: Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`; upstream `ca0775fe352fb67a0e82dc6051f0563187d569a5`; classic-db `250a705a462c1acb457d3002359c7e0052c4dafe`; DBC manifest `213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`.
- Confirmed resolved: shared base spell/heal crit, effective stats/regen, Innervate, health-regen order, skill-percentage refresh, Cat/ranged AP, item-set thresholds, relic class gates, all nine Nefarian filters, Shaman corrupted totems, and Warlock Infernals.
- Focused tests pin each shared seam and every Nefarian filter. The only accepted class-adjacent deviation is the post-purchase `SMSG_TRAINER_LIST` refresh in `NPC_RECHECK_2026-08-07_trainers.md`.

# Verified-faithful (historical findings resolved)

## F1: Life Tap ranks 2–6 do nothing [severity: critical]
- C++: `Warlock.cpp:52-104` (`LifeTap`) registered as `spell_life_tap`; the DB (`vanilla.spell_scripts`) binds that name to **1454, 1455, 1456, 11687, 11688, 11689**.
- Rust: `crates/world-core/src/world.rs:31328-31331` — `dummy_effect` matches **only `1454 => self.life_tap(...)`**. No script bound to the other ids or the name (module doc `warlock.rs:10-12` says "handled natively", but only rank 1 is).
- Difference: all six ranks are `Effect1 = 3` (DUMMY) with `powertype = -2`, `manacost = 0`, no `dbscripts_on_spell` row. Ranks 1455–11689 fall through `dummy_effect`'s `other` arm: cast completes, nothing happens. A level-16+ warlock pressing Life Tap gets no health loss and no mana.
- Fix: route all six rank ids (or the `spell_life_tap` DB name binding) into `MapState::life_tap`.

## F2: Demonic Sacrifice kills the pet but never grants the buff [severity: major]
- C++: `Warlock.cpp:214-234` (`DemonicSacrifice::OnEffectExecute`) — 18788's effect executes the entry→spell switch (416→18789 imp, 417→18792 succubus... actually 417→18792, 1860→18790, 1863→18791) alongside the instakill.
- Rust: script exists and is bound (`warlock.rs:155-171`, `:379`) — but 18788's only effect is `Effect1 = 1` (INSTAKILL), and `land_spell` (`world.rs:32809`) returns from `try_instakill` (`world.rs:65098-65151`, dispatches **no** spell script) before any effect arm runs. `dispatch_spell_effect`/`on_effect` fires only from the DUMMY arm (`world.rs:31366`) and SCRIPT_EFFECT arm (`world.rs:31766`). The registered script is dead code.
- Fix: dispatch bound spell scripts in `try_instakill` (or before the early return in `land_spell`) so INSTAKILL-only scripted spells fire their `on_effect`.

## F3: Improved Life Tap inflates the health cost, not just the mana [severity: major]
- C++: `Warlock.cpp:67-79` — the **power cost** is `SetPowerCost(dmg)` where `dmg` = base + spell power (plus the 28830 fold only); `Warlock.cpp:82-103` — only the **mana granted** (via 31818) is scaled by the Improved Life Tap dummy (`(amount + 100) * mana / 100`).
- Rust: `world.rs:31155-31165` — `mana` is scaled by `life_tap_improved_amount` at 31158-31160 **before** `player.health -= mana` at 31164, so the health spent equals the ILT-boosted mana.
- Difference: 2/2 ILT (18183, +20%) pays 20% more health per tap than upstream. Rank 1: base+SP fold = 100 → upstream 100 hp / 120 mana; Rust 120 hp / 120 mana.
- Fix: compute the unscaled cost, deduct that from health, then grant the ILT-scaled mana.

## F4: Nightfall (Shadow Trance) proc missing [severity: major]
- C++: `UnitAuraProcHandler.cpp:1595-1650` (`HandleOverrideClassScriptAuraProc`, `case 4309: triggered_spell_id = 17941`) — talents 18094/18095 are aura 112 misc 4309, proc chance 2%/4%, firing Shadow Trance 17941.
- Rust: MISSING. `proc_trigger_auras` (`auras.rs:1135-1150`) fires only aura kinds 42/43; no reference to 4309 or 17941 anywhere.
- Fix: a proc path for aura-112 holders keyed on misc script id (or a scripted proc bound to 18094/18095) casting 17941 at the talent's proc chance. Prefer binding an AuraScript on_proc via the existing scripted-proc loop over inventing a new engine lane.

## F5: Pyroclasm proc missing [severity: major]
- C++: `UnitAuraProcHandler.cpp:1345-1376` — icon-1137 warlock arm: on Rain of Fire (family 0x20, chance/4) or Hellfire (0x40, chance/15) ticks, 13%/26% base chance (18096/18073) to trigger stun 18093 on the victim.
- Rust: MISSING.
- Fix: same mechanism as F4 with the tick-count-divided chance and the RoF/Hellfire family gate.

## F6: Demonic Sacrifice buff not removed when a pet is summoned [severity: major]
- C++: `SpellEffects.cpp:3248-3253` (`Spell::EffectSummonPet`, `case CLASS_WARLOCK`) — `if (Aura* aura = m_caster->GetOverrideScript(2228)) RemoveAurasDueToSpell(aura->GetId())`. 18789-18792 each carry aura 112 misc 2228.
- Rust: `world.rs:41237-41276` (`summon_pet_effect`) and the `pet_ops.rs` summon path have no such removal.
- Difference: once F2 is fixed, a warlock could keep e.g. Touch of Shadow while a fresh pet is out — the exact exploit the upstream branch prevents. The two must land together.
- Fix: in `summon_pet_effect`'s warlock/default arm, strip any aura carrying modifier (112, misc 2228) from the caster.

## F7: Life Tap has no check-cast fizzle (and drops the secondary folds) [severity: minor]
- C++: `Warlock.cpp:67-79` — `OnCheckCast` returns `SPELL_FAILED_FIZZLE` when the computed cost exceeds current health, and folds Plagueheart (28830) into the power cost; `OnInit` also runs `SpellDamageBonusTaken` on the value.
- Rust: `world.rs:31161-31163` — no cast refusal; when `health <= mana` the cast completes silently with zero effect (GCD consumed). 28830 read but folded in the wrong direction (into mana, not cost); `SpellDamageBonusTaken` not applied.
- Fix: add a `check_cast` fizzle against the unscaled cost; apply the 28830 percent to the health cost.

## F8: Fire Shield self-cast guard missing [severity: minor]
- C++: `Spell.cpp:4895-4900` — `m_caster == target` + `SPELLFAMILY_WARLOCK && SpellIconID == 16` → `SPELL_FAILED_BAD_TARGETS` (the imp may not Fire Shield itself).
- Rust: MISSING (ranks 2947/8316/8317/11770/11771).
- Fix: a check-cast guard on the five Fire Shield ranks rejecting `target == caster`.

# Historical flagged decisions (resolved or accepted)
- **Devour Magic self-target semantics**: Rust behavior matches retail vanilla better than CMaNGOS's quirk — mirror or keep, decide explicitly.
- **Error-code fidelity limited by `CastDenied`** (4 variants, `scripts.rs:477-491`): Conflagrate returns BadTargets vs upstream `SPELL_FAILED_TARGET_AURASTATE`; Create Healthstone returns CasterAuraState vs `TOO_MANY_OF_ITEM`.
- **Life Tap grants mana directly** instead of casting energize 31818 — no `SMSG_SPELLENERGIZELOG` line for observers.
- **Inferno cast chain trigger flags**: upstream casts 22703/22764 `TRIGGERED_NONE`; Rust casts everything triggered.
- **Doomguard self-buff 42010 absent from this DB generation** — data-sync question, not code.

# Verified-faithful (do not touch)
- Curse of Agony ramp; Curse of Doom (death-only roll 5/101, 18662 summon 1h); Inferno cast order 22707/20882/22703/19483/22764; Soul Link skip justified by data; Create Healthstone (15 items, talent ranks, already-have refusal); Devour Magic heal map + filters; Conflagrate consume-own-Immolate; Soul Shard mint rules (world.rs:52054-52108); DR mapping WarlockFear/LimitOnly; curse exclusivity via spell_group 12 UniquePerCaster; AP-debuff stacking arm; drains/funnel generic; Improved Shadow Bolt data-driven; Ritual of Summoning; registration wiring (id binds compensate for missing DB rows).

# Historical deferral (closed or outside class ownership)
- Soul Shard tap-rights gate (`IsTappedBy`) — UPSTREAM_SYNC.md M4.o, waits on group tap tracking (M7).

# Historical ledger observations

These observations describe the initial audit snapshot and are superseded by the full-scope class
ownership/sync rows and campaign resolution above.
- `warlock.rs:326` claims "upstream: SPELL_FAILED_BAD_TARGETS" for Conflagrate — upstream returns `SPELL_FAILED_TARGET_AURASTATE` (`Spell.cpp:5311`).
- `warlock.rs:10-12` module doc claims Life Tap "handled natively in world.rs" — true for rank 1 only.
- `vanilla.spell_scripts` lacks rows for inferno/healthstone/demonic-sacrifice names; `spell_template` lacks 42010.
