---
area: src/game/Spells/Scripts/Scripting/ClassScripts/Priest.cpp + SPELLFAMILY_PRIEST branches in src/game/Spells/*.cpp / UnitAuraProcHandler.cpp
cpp_root: ../mangos-classic
rust: . (crates/content, crates/world-core)
status: PARITY
resolution: F1 Vampiric Embrace party heal; F2 Blessed Recovery icon-1875 remap; F3 verified fixed by the hunter branch's rank-chain fill (the Ignite hand-patch is NOT redundant — `dummy_aura_procs` still ignores the procEx gate, see the open item below); F4 PWS refused pre-commit via the positive-spell target-immunity denial; F5 Spirit Tap live on a new generic PROC_FLAG_KILL lane; F6 cast gate verified to cover the priest family (the 29185 proc half rides paladin's helpful lane, landed since); F7 Inner Fire charges spend on damaging hits taken; F8 27607 + 27779 added to the PWS precast list. Flagged items resolved: the Oracle/T3 set-bonus arms are ported, and Lordaeron's Blessing's immediate cast was genuinely missing and is now ported.
resolution_open1: `dummy_aura_procs` now applies the `spell_proc_event.procEx` gate; the shared proof also covers creature Sweeping Strikes 18765.
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
rust: f6d39eaf23e486aa3a660a6431e82b43849abbfc
classic_db: 250a705a462c1acb457d3002359c7e0052c4dafe
dbc_manifest_sha256: 213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb
---

# Summary
Full gameplay scope is PARITY: `Priest.cpp`, every reachable priest family/proc/shield branch, shared crit/stats/regen, equipment/set gates, trainers, and Nefarian's priest call. The historical findings below preserve the pre-fix evidence; every one is resolved, refuted, or explicitly accepted.

## Full-scope campaign evidence
- Pins: Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`; upstream `ca0775fe352fb67a0e82dc6051f0563187d569a5`; classic-db `250a705a462c1acb457d3002359c7e0052c4dafe`; DBC manifest `213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`.
- Confirmed resolved: shared base spell/heal crit, effective stats/regen, Innervate, health-regen order, skill-percentage refresh, Cat/ranged AP, item-set thresholds, relic class gates, and Nefarian's nine filters with Shaman/Warlock effects.
- Focused tests pin each shared seam. The only accepted class-adjacent deviation is the post-purchase `SMSG_TRAINER_LIST` refresh in `NPC_RECHECK_2026-08-07_trainers.md`.

# Verified-faithful (historical findings resolved)

## F1: Vampiric Embrace heals nothing [severity: major]
- C++: `UnitAuraProcHandler.cpp:1011-1029` (`HandleDummyAuraProc`, `case 15286`) — when the aura's caster damages the VE'd victim: `basepoints[0] = triggerAmount * damage / 100;` then `pVictim->CastCustomSpell(nullptr, 15290, …)` (party heal = 20% of shadow damage dealt).
- Rust: MISSING. `world.rs:48413-48503` (`handle_dummy_aura_proc`) ports only Ignite, Combustion, Reckoning.
- Fix: add a `case 15286` arm (guard: victim alive, aura caster == damage dealer; heal = amount×damage/100 via custom-basepoint cast of 15290).

## F2: Blessed Recovery heals 0 (talent inert) [severity: major]
- C++: `UnitAuraProcHandler.cpp:1387-1404` (icon 1875) — remaps 27811→27813, 27815→27817, 27816→27818 with `basepoints[0] = damage * triggerAmount / 100 / 3` (per-tick heal of 25% of the crit taken, over 6 s).
- Rust: MISSING. The generic trigger walk casts the DBC trigger 18350 ("Dummy Trigger", effect 3) — a no-op. The crit-only gate (`spell_proc_event` 27811 `procex=2`) also doesn't propagate to ranks 2–3 (F3's root cause).
- Fix: special-case the icon-1875 remap+basepoints in the trigger walk (or an aura script).

## F3: Blackout ranks 2–5 proc off any attack, not just shadow spells [severity: major]
- C++: `SpellMgr.cpp:690-738` (`LoadSpellProcEvents` → `SpellRankHelper` + `rankHelper.FillHigherRanks()`) — the single `spell_proc_event` row for rank 1 (15268: family 6, familymask0 = 42508288) is copied to all higher ranks.
- Rust: `spells.rs:2892-2924` — `proc_events` is keyed by exact `entry` with **no rank-chain fill**; `world.rs:48009-48054` then falls back to `template.proc_flags` (0x15550 for 15323-15326) with no family gate. The Blackout script veto (`priest.rs:108-129`) only blocks heals/no-damage hits.
- Fix: port `FillHigherRanks` into the `proc_events` loader (walk the rank chain) — this also fixes the Blessed Recovery crit gate and removes the need for the Ignite hand-patch (world.rs:48439-48447 documents that hand-patch).

## F4: Re-casting PWS onto Weakened Soul commits, spends mana, and refreshes Weakened Soul [severity: major]
- C++: `Spell.cpp:4925-4927` (`CheckCast`): a positive spell whose target `IsImmuneToSpell` fails with `SPELL_FAILED_TARGET_AURASTATE` — no commit, no mana, no GCD. And `Spell.cpp:1413`: the 6788 precast lands only on a target actually **hit**.
- Rust: `cast_state.rs:1927` — `dispatch_spell_on_cast` runs after commit regardless of per-target outcome; `PowerWordShield::on_cast` (`priest.rs:165-175`) then unconditionally casts 6788. The Weakened Soul block itself is a hit-result (`spell_math.rs:1410-1431` → `SpellMissInfo::Immune2`), not a cast denial.
- Difference: re-shielding a Weakened Soul target: upstream = instant error, nothing happens; Rust = mana+GCD spent, shield bounces, and 6788 is **refreshed to a fresh 15 s** — repeated attempts lock the target out of shields indefinitely.
- Fix: add the positive-spell target-immunity check to `begin_cast`'s deny path (upstream's TARGET_AURASTATE) — that matches upstream exactly; or gate the 6788 cast on the shield target actually being hit.

## F5: Spirit Tap never procs (no kill-proc dispatch) [severity: major]
- C++: `Unit.cpp:1084-1086` (`Unit::Kill`) — `ProcDamageAndSpell(… PROC_FLAG_KILL …)`; Spirit Tap ranks (15270/15335-15338, `procflags = 2`, trigger 15271) proc there.
- Rust: MISSING. `spells.rs:473-489` models no `0x2` proc flag; no `trigger_procs` call on the kill path.
- Fix: dispatch `trigger_procs(killer, victim, PROC_FLAG_KILL, …)` from the kill path (also unblocks other kill-procs, e.g. rogue Remorseless Attacks).

## F6: Loatheb's Corrupted Mind healing lockout is inert [severity: major]
- C++: `Spell.cpp:4774-4786` — heal/periodic-heal/dispel casts fail `SPELL_FAILED_FIZZLE` while the caster `HasOverrideScript(4327)`.
- Rust: the lockout aura is applied (naxxramas.rs:539-553) but no cast path consults script 4327; also the 29185→29184 proc can't fire (no helpful-cast proc lane — see flagged).
- NOTE: the cast-gate half of this finding is the SAME gate as Shaman report F9 and Druid report F8 — the SHAMAN fixer owns implementing it. Verify it exists (or is in flight) before touching; if absent from your tree, do NOT re-implement — report it.

## F7: Inner Fire charges never deplete [severity: minor]
- C++: `UnitAuraProcHandler.cpp:1693-1707` (`HandleModResistanceAuraProc`) — Inner Fire (family flag 0x2) returns PROC_OK on real damage taken; the generic walk then drops one of its 20 charges.
- Rust: MISSING — no path consumes charges of a MOD_RESISTANCE (aura 22) proc aura on hits taken.
- Fix: on damaging hits taken, walk the holder's charged non-trigger proc auras whose procflags match and consume a charge (gated on damage != 0 for the resistance kind).

## F8: PWS precast rank list misses the NPC rank 27607 [severity: minor]
- C++: `Spell.cpp:3224-3228` — the Weakened Soul precast keys on family + flag 0x1, covering the 10 player ranks plus 27607 (NPC copy) and 27779.
- Rust: `priest.rs:197-201` binds the explicit 10-rank player list only.
- Difference: Naxx's Va'jashni (casts 27607) shields without ever applying Weakened Soul.
- Fix: add 27607 to the bind list (27779 optional — upstream quirk with no vanilla caster).

# Historical flagged checks (resolved)
- **No helpful-cast / heal proc lane at all** (`world.rs:48137-48138`, `ProcInfo.is_heal` hardwired false): root of F6's proc half and of unported heal-proc set bonuses (Oracle 26169→26170, T3 28809→28810). Engine-wide addition — flagged, not filed.
- **Lordaeron's Blessing** (30238 → 31906): Rust relies on `spell_area` rows; equivalence untraced. Scourge Invasion content, low stakes.

# Verified-faithful (do not touch)
- PowerInfusion (10060 via DB row; Arcane Power 12042 check on unit target; AuraBounced).
- SpiritOfRedemptionHeal (27827 calc_amount = caster max health; 20711→27827→27795/27792 chain).
- Shadowguard (rank table 18137/19308-19312 → 28377-28382, triggered_by_aura plumbing).
- Blackout script logic itself (the veto matches for all upstream-reachable inputs; divergence filed only against the rank-row gate, F3).
- DispelMagicPriest (helpful_threat_coefficient(527|988) = 0.5).
- Holy Nova (rank table 15237→23455 … 25331→25329; heal cast once from caster).
- Weakened Soul blocks re-shield (mechanic-19 immunity honored — the blocking half is faithful; F4 is the commit/refresh half).
- Touch of Weakness chain (28598 dummy → rank map, spell_math.rs:195-206, world.rs:31411-31432).
- Mana Burn (effect 62 with min(rolled, current) + multiplier).
- Shadowform / SW:P / Devouring Plague / Psychic Scream / Mind Flay / Prayer of Healing — no priest-specific C++ branches; data-driven.
- Registration wiring: live `spell_scripts` rows pair 8/8 to registered names.

# Historical ledger observations

These observations describe the initial audit snapshot and are superseded by the full-scope class
ownership/sync rows and campaign resolution above.
- None of F1–F8 tracked anywhere — the proc-handler subsystem note should record the missing dummy-proc arms, FillHigherRanks, kill-proc and helpful-proc lanes.
- `priest.rs:206` comment accurate; in-code `bind_aura(15_326, …)` redundant with the DB row — harmless.

# Findings

## OPEN1: Dummy proc events honor `spell_proc_event.procEx` [severity: major]

- Resolution: FIXED. `spells::proc_event_admits_outcome` now gates the trigger loop and `dummy_aura_procs`, with Blackout/Ignite and creature Sweeping Strikes 18765 coverage. See `BURNDOWN.tsv` `CLASS_priest#OPEN1`.
