---
area: game/Spells — Druid class spells (ClassScripts/Druid.cpp + SPELLFAMILY_DRUID branches)
slice: Druid.cpp (all 3 scripts + registrations); SPELLFAMILY_DRUID branches in SpellEffects.cpp, SpellAuras.cpp, Spell.cpp, UnitAuraProcHandler.cpp, SpellStacking.cpp; shapeshift core (HandleAuraModShapeshift / HandleShapeshiftBoosts)
cpp_root: ../mangos-classic
rust: .
status: PARITY
resolution: F1 Rip AP-per-combo tick bonus (one predicate also serving Rogue Rupture); F2 Frenzied Regeneration rage→health tick; F3 stance-gated passives toggled at form change; F4 Leader of the Pack; F5 Heart of the Wild feral halves; F6 Furor energy/rage on shift; F7 the behind-the-target gate (Shred + Backstab via SPELL_ATTR_SS_FACING_BACK); F8 verified covered by the shaman branch's override-script gate; F9 Cat Form Track Humanoids; F10 the two item-proc dummy arms. Both flagged items fixed: Swiftmend now sends the exact TARGET_AURASTATE byte, and the ONLY_OUTDOORS/ONLY_INDOORS cast refusal was genuinely missing and is ported. Frenzied Regeneration additionally skips its empty heal on a rageless tick (upstream defect U34)
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
rust: f6d39eaf23e486aa3a660a6431e82b43849abbfc
classic_db: 250a705a462c1acb457d3002359c7e0052c4dafe
dbc_manifest_sha256: 213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb
---

# Summary
Full gameplay scope is PARITY: `Druid.cpp`, every reachable druid family branch, shapeshift/passive/power handling, effective stats and regeneration, equipment/set/relic gates, trainers, and Nefarian's druid call. The historical findings below preserve the pre-fix evidence; every one is resolved or explicitly accepted, not an active backlog.

## Full-scope campaign evidence
- Pins: Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`; upstream `ca0775fe352fb67a0e82dc6051f0563187d569a5`; classic-db `250a705a462c1acb457d3002359c7e0052c4dafe`; DBC manifest `213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`.
- Resolved shared seams: base spell/heal crit from effective intellect; effective stat regen; Innervate's five-second-rule ordering; health-regen ordering; skill-percentage refresh; Cat melee AP and zero ranged AP; per-class ranged AP; item-set thresholds; relic class gates; all nine Nefarian filters plus Shaman corrupted totems and Warlock Infernals.
- Tests pin the crit/intellect table, Innervate, health-regen order, ranged/Cat AP, item-set thresholds, relic gates, and all nine Nefarian filters. The only accepted class-adjacent deviation is the post-purchase `SMSG_TRAINER_LIST` refresh documented in `NPC_RECHECK_2026-08-07_trainers.md`.

# Verified-faithful (historical findings resolved)

## F1: Rip's AP-per-combo-point tick bonus is missing [severity: major]
- C++: `src/game/Spells/SpellAuras.cpp:3187-3200` — on apply of a `SPELLFAMILY_DRUID` periodic-damage aura with family flag `0x800000` (Rip), a player caster adds `m_modifier.m_amount += AP * min(cp,4) / 100` per tick.
- Rust: `crates/world-core/src/world/aura_state.rs:521-527` (`apply_spell_auras` periodic chain) — the only AP term is `spell_ap_bonus` (world.rs:78573), which reads `EffectBonusCoefficientFromAP` from `spell_template`; the live DB has **0** for all six Rip ranks (1079/9492/9493/9752/9894/9896 — verified by query). No Rip-specific arm anywhere.
- Difference: at 60 with ~2000 AP and ≥4 cp, each Rip tick loses ~80 damage (rank 6 base is ~42/tick — Rust Rip does roughly a third of upstream damage). FromAP columns are genuinely zero for Rip, unlike Rake/Garrote (0.01/0.02/0.03) which do route through `spell_ap_bonus`.
- Fix: add the Rip (and sibling Rogue Rupture, SpellAuras.cpp:3203-3214, same gap) hardcoded AP arm to the periodic-damage apply path (combo-scaled, so a column can't express it — the code arm is faithful).

## F2: Frenzied Regeneration heals nothing [severity: major]
- C++: `SpellAuras.cpp:1106-1119` (`Aura::TriggerSpell` druid arm) — each tick of 22842/22895/22896 drains up to 10 rage and casts 22845 with `lRage * LifePerRage / 10` base points.
- Rust: MISSING. The DBC/DB `EffectTriggerSpell` for 22842/95/96 is **0** (verified in both `Spell.dbc` and `spell_template`), so the generic periodic-trigger path (`aura_state.rs:1685-1694`) skips on `value != 0`, and no aura script is bound (searched `22842|22845|22895|22896|frenzied` across all crates — only a playerbot const casting it).
- Difference: the bear defensive cooldown ticks 10 times doing literally nothing — no rage drain, no heal.
- Fix: bind an aura script to the three ranks implementing the tick (drain `min(rage,100 units)` → cast 22845 custom with `rage_units * amount / 10`).

## F3: Stance-gated passives are never toggled at form change [severity: major]
- C++: `SpellAuras.cpp:4298-4309` (`HandleShapeshiftBoosts` apply walks the whole spellbook and casts every spell passing `IsNeedCastSpellAtFormApply` — SpellMgr.h:1376-1385, including the hardcoded 24864 cat exemption) and `SpellAuras.cpp:4342-4352` + `5132-5148` (`IsRemovedOnShapeLost`: on unshift, every `Stances != 0` passive and the druid dodge-aura family is stripped).
- Rust: `world.rs:74412-74470` (`handle_shapeshift_boosts`) applies only the fixed pair per form; `world.rs:38734-38765` (`apply_known_passives`) applies **all** known passives with no `stances` test; no stance filter exists anywhere in the passive path.
- Difference: Feline Swiftness (17002 +15% / 24866 +30% move speed, aura 31), Sharpened Claws (16942-4, +2/4/6% crit), Feral Instinct, Blood Frenzy, Primal Fury, Feline Grace, the "Attack Power - Feral" item passives (24694/24697/24994, stances 145), and warrior Defiance are permanently active in *every* form — upstream activates them only in their stance. A druid with 5/5 Feline Swiftness runs +30% everywhere, always.
- Fix: gate passive application on `IsNeedCastSpellAtFormApply` semantics and add the form-apply cast / shape-lost removal sweep to `handle_shapeshift_boosts`.

## F4: Leader of the Pack does nothing [severity: major]
- C++: `SpellAuras.cpp:4311-4317` — on entering cat/bear/dire bear, `HasSpell(17007)` → cast 24932 (area aura 35, +3% crit) if usable in form.
- Rust: MISSING — no `17007`/`24932` anywhere. 17007's own effect is a dummy aura (4), so nothing lands.
- Fix: add the 17007 → 24932 arm (and shape-lost removal) to `handle_shapeshift_boosts`.

## F5: Heart of the Wild's bear/cat halves are missing [severity: major]
- C++: `SpellAuras.cpp:4319-4332` — on shift, the HotW talent (icon 240, `MOD_TOTAL_STAT_PERCENTAGE` misc 3) casts 24899 (bear, +stamina%) or 24900 (cat, +AP%) with the talent amount as custom base points.
- Rust: MISSING — no `24899`/`24900` hits.
- Difference: HotW gives its Int% (data-driven aura, fine) but ferals lose +20% stamina in bear and +20% AP in cat.
- Fix: same shift-hook: find the icon-240/misc-3 aura amount, cast the form child custom.

## F6: Furor grants no energy/rage on shift [severity: major]
- C++: `SpellAuras.cpp:1952-1975` (`HandleAuraModShapeshift`) — after zeroing the pool, roll `irand(1,100) <= furorChance` (icon 238 dummy amount) → cast 17099 (cat, 40 energy) / 17057 (bear, 10 rage).
- Rust: `world.rs:74357-74362` — the comment *documents* the omission ("that talent-proc grant is not modeled"). Not in UPSTREAM_SYNC's Missing-owners list → untracked gap, not deferred.
- Fix: after the pool reset in `handle_shapeshift`, read the icon-238 dummy amount and roll the grant.

## F7: Shred's behind-the-target requirement is unenforced [severity: major]
- C++: `Spell.cpp:4929-4939` — `SPELL_ATTR_EX2_INITIATE_COMBAT_POST_CAST` + `SPELL_ATTR_EX_INITIATES_COMBAT_ENABLES_AUTO_ATTACK` and not facing the target's back → `SPELL_FAILED_NOT_BEHIND`, with Pounce (`IsFitToFamily(DRUID, 0x20000)`) exempted; Backstab additionally via `SPELL_ATTR_SS_FACING_BACK` (serverside attr rows verified in DB: Backstab/Exploit Weakness only).
- Rust: `cast_state.rs:1308-1330` — only a *front*-arc check for `spell_facing` spells; no behind check anywhere in world-core.
- Difference: Shred (5221/6800/8992/9829/9830 — DB confirms they carry both attr bits) casts from any angle; upstream rejects from the front. Also affects Rogue Backstab (via SS_FACING_BACK), out of this slice but same mechanism.
- Fix: add the two-attribute behind gate with the Pounce family exemption, plus the SS_FACING_BACK arm.

## F8: Override-class-script cast locks (Loatheb / Nefarian) are unenforced [severity: major]
- C++: `Spell.cpp:4764-4798` — druid family: shapeshift casts blocked while `HasOverrideScript(3655)` (Nefarian class call 23398 = forced Cat Form + override 3655); druid/priest/shaman/paladin heal/periodic-heal/dispel casts → `SPELL_FAILED_FIZZLE` while `HasOverrideScript(4327)` (Loatheb Corrupted Mind lockout).
- Rust: MISSING — `has_override_script` exists only as a ScriptCtx helper (world.rs:6763, used by Regrowth/Improved Blizzard); nothing in `cast_state.rs` consults override scripts. Both encounters are shipped (`content/src/eastern_kingdoms/naxxramas.rs:473-481`, `blackwing_lair.rs:1119` casts 23398).
- Difference: druids shift straight out of Nefarian's class call; Loatheb's healing lockout blocks nothing for all four healer classes.
- Fix: in the cast gate, check the caster's aura-112 misc values per the upstream family switch. (NOTE: this same gate is Priest report F6 — one implementation serves both.)

## F9: Cat Form does not auto-cast Track Humanoids [severity: minor]
- C++: `SpellAuras.cpp:1945-1947` — entering cat form casts 5225 if known and no other tracking (2383/2580) is up.
- Rust: MISSING.
- Consequence: QoL only — the tracking dot must be clicked manually each shift.

## F10: Druid item-proc dummy arms (Dreamwalker T3 28719, Idol of Longevity 28847) [severity: minor]
- C++: `UnitAuraProcHandler.cpp:1063-1085` — 28719: 30% of the Healing Touch's mana cost back via 28742; 28847: HT refund 28848.
- Rust: MISSING; both are dummy-aura (kind 4) procs the generic aura-42 engine cannot serve; the items exist in the DB (Idol of Longevity 23004; Naxx T3 set).

# Historical flagged checks (resolved)
- **Swiftmend refusal byte**: upstream sends `SPELL_FAILED_TARGET_AURASTATE`; the port sends `CasterAurastate` because `CastDenied` deliberately has no target-aurastate variant (documented at druid.rs:40-43).
- **Travel/Aquatic form cast-location gating**: Rust removes `SPELL_ATTR_ONLY_OUTDOORS` auras when a player goes indoors (world.rs:80856) but no `SPELL_FAILED_ONLY_OUTDOORS` refusal was found in the cast gate — Travel Form may be castable indoors and then immediately stripped. Needs a deeper pass before confirming.

# Verified-faithful (do not touch)
- Swiftmend check_cast + consume (shortest-remaining selection, full-duration tick count, fold before healing-bonus chain, aura removed on hit).
- Regrowth script: all 9 SQL rank rows bound identically; override-script 4537 gate and caster-owned 28750 cast match.
- FormScalingAttackPowerAuras: rank order 16975→16974→16972, `level * amount / 100`, bound to 1178/3025/9635/24905.
- Ferocious Bite rider (`spells.rs:4554-4572`): flag 0x800000 + visual 6587 gate, energy × `DmgMultiplier[slot]`, energy zeroed, player-only `AP × 0.03 × cp` — matches SpellEffects.cpp:309-322.
- Enrage: dummy → 25503 custom −27/−16 with the `HasAura(9634)` Dire Bear check (world.rs:31443).
- Tranquility multirank stacking: `spells.rs:4946-4956` mirrors SpellStacking.cpp:171-189.
- Shapeshift core: prior-form removal, per-form model/power type, energy/rage zeroed on entry not exit, movement-aura purge, boost pairs identical.
- Form-gated casts: `error_at_shapeshifted_cast` (spells.rs:1718-1768) line-faithful.
- Rake/Garrote/Pounce-bleed AP: routed through DB `EffectBonusCoefficientFromAP` (upstream's own mechanism); Rip alone is hardcoded upstream (F1).
- Omen of Clarity / Nature's Grace / Blood Frenzy / Primal Fury: pure aura-42 data rows served by the generic proc engine.
- Innervate: aura kinds 110/134 modeled in the regen path (world.rs:26681-26693).

# Historical ledger observations

These observations describe the initial audit snapshot and are superseded by the full-scope class
ownership/sync rows and campaign resolution above.
- `docs/porting/M4I_AUDIT.md` row 83 marks `MOD_SHAPESHIFT` "✔ (M4.g)" — the shapeshift-boost half (spellbook loop, Furor, LotP, HotW, Track Humanoids, shape-lost sweep) is absent (F3-F6, F9).
- `UPSTREAM_SYNC.md`'s Spells note still lists "channeled casts + cast pushback (task #49)" as missing; `cast_state` has a full channel implementation — the note is stale.

# Historical deferrals (closed or outside class ownership)
- Spell hit/resist rolls + `spell_proc_event` procEx gates — task #50 M4.p.
- Talents/spellmods — task #51 M4.q (F3's mechanism is aura activation, not spellmods — F3 is NOT deferred).
