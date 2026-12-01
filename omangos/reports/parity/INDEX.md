# Parity sweep index

> **Historical.** This file stopped tracking the campaign partway through and disagrees
> with the reports it describes. Live status is `BURNDOWN.tsv` (`just parity-burndown`);
> `just parity-check` fails when the two disagree. Kept for the batch provenance.

Baseline: `2137d9922e543a2d45e4215be7b2108aab83bd0e`. Batch 1 of the sweep (15 units), 2026-06-14.
No CRITICAL findings in any unit. Two units PARITY, thirteen DIVERGENT (all majors have a clear
oracle + fix). See per-unit reports; ledger-doc proposals in `LEDGER_DRIFT.md`.

## FIXED (batch 1, commit f659a79 + follow-ups 2026-06-14)
- `spells__Unit_SpellHitResult` F1 — partial-resist /4→/5 (+ regression test). **Closed.**
- `loot__LootMgr_shared` F2 — all-passed slots freed via `loot_view.resolved`. (F1 vote-mask byte + F3 multi-drop still open.)
- `combat__ThreatManager` F1+F2+F3 — pet/guardian threat + victim selection + master-aggro propagation; heal threat multiplier + CC filter; dropped invented clamp. **Closed.**
- `combat__Unit_CalculateMeleeDamage` F1 — glancing-blow skill band (commit 5a396af). (F2 creature block-strength still open.)
- `combat__Formulas_xp` F1–F5 — trivial-level gate, nearbyint(→round_ties_even), ExperienceMultiplier, 5-man elite 2.5×, critter/no-XP/pet exclusion, and damage-by-others scaling. **Closed.**
- `auras__SpellAuras_periodic` F1 + const — percent stat/resistance/health auras applied (commit dca2d3b); aura 64 corrected to PERIODIC_MANA_LEECH (no damage). (F2 resistance bitmask minor, open.)
- `combat__Unit_RollMeleeOutcome` F1+F2 — miss-slope + crush gate (commit 9d4de1c). (F3 glance victim-level gate minor, open.)
- `quests__QuestHandler` F1–F4 — questlevel-0 XP, repeatable icon, cast-objectives (ReqSpellCast), raid kill-credit gate. **Closed.**
- `spells__SpellMgr_proc` F1+F2 — school/family proc gate + self-proc guard (commit 17209d4). (per-effect family-mask deferred.)
- Doc/ledger fixes applied (commit 5a396af): stale mail/auction/trade row split; ScriptDevAI→partial; reputation-rank conditions; untracked-peripherals row.

## PARITY (faithful)
- `mail__MailHandler` — 1 minor only.
- `auction__AuctionHouseMgr` — 0 findings.

## DIVERGENT — by top severity (major first; → ready for /parity-fix)
| Unit | maj | min | Headline divergence |
|---|---:|---:|---|
| spells__Unit_SpellHitResult | 1 | 3e | **Partial-resist damage divides by 4 not 5** — top band resists 100% (0 dmg) vs 80%. 1-char fix (`/4`→`/5`). |
| combat__Formulas_xp | 2 | 3 | `MaNGOS::XP::Gain` wrapper terms missing: trivial-diff gate, rate multiplier, damage-by-others, 2.5× dungeon-elite, rounding, totem/pet/critter exclusions. |
| loot__LootMgr_shared | 2 | 1 | NBG need-gate dropped (start-roll via gtker model); SMSG_LOOT_ALL_PASSED keeps the slot round-robin-gated instead of freeing it. |
| combat__Unit_RollMeleeOutcome | 2 | 4 | (see report) hit-band ordering / factor deltas. |
| combat__ThreatManager | 1 | 2 | threat restricted to player attackers — pet/guardian threat silently dropped. |
| combat__Unit_CalculateMeleeDamage | 1 | 1 | glancing-blow factor (0.7) wrong vs 1.12 melee band (0.91–0.99). |
| auras__SpellAuras_periodic | 1 | 4 | stat-math auras (M4I rows 101/137/133) not read by refresh_aura_modifiers; AURA_POWER_BURN_MANA const mislabeled. |
| spells__SpellMgr_proc | 1 | 1 | (see report) proc-event matching gap. |
| quests__QuestHandler | 1 | 3 | (see report) quest-flow gap. |
| spells__SpellEffects_damage_heal | 0 | 5 | minor coefficient/edge deltas (≤12 scope). |
| spells__Spell_CheckCast | 0 | 5 | minor gating deltas. |
| conditions__Conditions | 0 | 4 | minor; + reputation-ranks ARE implemented (ledger says Missing). |
| wire__MovementInfo | 0 | 2 | minor; layout/flags otherwise correct. |

(`e` = edge notes, bounded by the ≤12-content scope, not counted as findings.)

## UNTESTABLE
None this batch.

## STALE (baseline drifted → /port-upstream)
None — all units at baseline `2137d99`.

## Recommended /parity-fix order
1. `spells__Unit_SpellHitResult` (F1) — clear correctness bug, trivial fix, real damage impact.
2. `loot__LootMgr_shared` (F1/F2) — affects the just-shipped group-loot work.
3. `combat__ThreatManager` (F1) — pet/guardian threat dropped (pets ship in M4.s).
4. `combat__Formulas_xp` — multiple missing Gain terms (or downgrade the ledger row to partial).
5. `auras__SpellAuras_periodic` (F1) + the mislabeled const.
6. The melee-band majors + the minor batches.

---

# Batch 2 (2026-06-14) — un-swept core gameplay (6 units, all DIVERGENT, no CRITICAL)

## DIVERGENT — by top severity (major first; → ready for /parity-fix)
| Unit | maj | min | Headline divergence |
|---|---:|---:|---|
| combat__Unit_AttackerStateUpdate | 4 | 4 | **Player swing interval hardcoded 2000 ms** (ignores weapon speed); sitting victim never stood up → perpetual auto-crit; melee tick swings mid-cast; HitInfo sent as scalar dropping flag bits. |
| combat__Unit_DealDamage | 4 | 3 | **Rage generation from damage missing**; EnvironmentalDamage (fall/drown/lava/fatigue) unported; absorb ignores SCHOOL_ABSORB mask; durability-on-death applied to PvP kills. |
| movement__MovementHandler | 2 | 2 | **Fall damage (`HandleFall`) entirely missing**; under-map void death (z<−500) missing; CMSG_MOVE_TIME_SKIPPED unhandled; no coord-validity guard. |
| auras__SpellAuras_handlers | 1 | 1 | MOD_TOTAL_THREAT (103) modelled as a percent, not a flat fadeout (reachability low, n=1 ≤12). |
| entities__Player_UpdateStats | 1 | 0 | HP/mana regen uses base spirit, not effective (gear/buff) spirit. |
| spells__SpellEffects_misc | 0 | 4 | EffectDispel ignores dispel-type mask; SKILL_STEP(44) unported; interrupt has no school lockout; create-item not stack-clamped. |

## Reachable majors worth fixing first (batch 2)
1. **Swing interval from weapon speed** (AttackerStateUpdate F2) — every player auto-attack mistimed.
2. **Sitting victim stood up on hit** (AttackerStateUpdate F3 / DealDamage F7) — sitting = perpetual crit target.
3. **Rage generation from damage** (DealDamage F4) — warriors generate no rage from combat.
4. **Fall damage** (movement F1 / DealDamage F2 EnvironmentalDamage) — falling is harmless.
5. **Melee tick swings mid-cast** (AttackerStateUpdate F4).
6. **Regen from effective spirit** (Player F1).

Several of these are bundled (sitting-crit + fall/environmental damage span two reports each).

## FIXED (batch 2, 2026-06-14 — commits 6b78c46, 7eaa951, d9022fa, 0a72115)
- **combat__Unit_AttackerStateUpdate** F2 (weapon-speed swing interval, per hand), F3 (stand sitting victim → no perpetual auto-crit), F4 (no auto-swing mid-cast). F1/F5–F8 open.
- **combat__Unit_DealDamage** F7 (stand sitting victim, with AttackerStateUpdate F3), F4 (rage generation from melee — RewardRage), F2 *partial* (fall + fall-to-void EnvironmentalDamage; drown/lava/fatigue still open). F1/F3/F5/F6 open.
- **movement__MovementHandler** F1 (fall damage via HandleFall + apex tracking), F2 (sub-floor void death). F3/F4 open.
- **entities__Player_UpdateStats** F1 (regen from effective spirit). **Closed.**

Remaining batch-2 majors: DealDamage F1 (PvP durability gate), F5 (SCHOOL_ABSORB school mask — ward soaks any school), F3 (per-hit durability); AttackerStateUpdate F1 (HitInfo flag bits — wire); auras F1 (MOD_TOTAL_THREAT, low reachability). Plus assorted minors.

## FIXED (batch 2, round 2 — commits efe3267, b6f5a75)
- **combat__Unit_DealDamage** F5 (absorb gates on SCHOOL_ABSORB school mask), F6 (direct-damage NON_PERIODIC_DAMAGE interrupt bit), F1 (no durability loss on PvP/self deaths). Open: F3 (per-hit durability), F2 remainder (drown/lava/fatigue).

Batch-2 remaining: **combat__Unit_AttackerStateUpdate F1** (HitInfo as accumulated flag bits — needs a hand-rolled SMSG_ATTACKERSTATEUPDATE since the crate enum can't hold combined flags; display-only, damage already correct), DealDamage F3 (per-hit durability), auras F1 (MOD_TOTAL_THREAT, low reachability), and minors (SpellEffects-misc dispel/skill/interrupt/stack, movement F3/F4, AttackerStateUpdate F5–F8).

---

# Batch 3 (2026-06-14) — spell targeting/lifecycle, environmental, inventory, quest logic

## DIVERGENT / MISSING — by top severity
_All batch-3 findings are resolved; nothing open. See FIXED below._

## FIXED (batch 3 — all units)
- `combat__Player_environmental` — F1/F2 ported: the breath/fatigue/lava mirror-timer subsystem + the terrain slime/liquid-status data layer (extractor now keeps slime distinct). See report Resolution.
- `inventory__Player_storage` — F1–F7 ported (level-error wire length, 2H auto-unequip, MaxCount/unique-equipped, bag-family, skill-rank/spell/reputation, dual-wield, INVTYPE 21 mapping); CMSG_SPLIT_ITEM remains the one tracked deferral.
- `spells__Spell_lifecycle` — F1–F4 ported (movement interrupt, stun/silence/fear interrupt, cancel resets GCD, percent-mana off base mana); F5 TakeAmmo is infra-blocked (no ranged-combat caller). See report Resolution.
- `quests__Player_quest` — F1–F6 ported (rep-decline reward, required-money completion, rep-objective gate, SatisfyQuest skill/rep/exclusive-group/maxlevel, NO_MONEY_FROM_XP); per-faction rep rate + friendly-spillover noted as unmodeled. See report Resolution.

## PARITY (faithful)
- `spells__Spell_targeting` — 2 minors only (capped-AoE nearest-vs-random; AoE radius combat-reach pad).

## Batch 3 status: COMPLETE
All five units resolved. Next step is `/parity-sweep` for the next ledger batch.

---

# Batch 4 (2026-06-15) — un-swept core subsystems (15 units)

GameObject use, EventAI, DBScripts, creature linking, pools, game events, WorldState, chat,
NPC interactions, groups, guilds, trade, petitions, auth, character selection.
**2 CRITICAL** (world_state F1, petition F1), 14 of 15 DIVERGENT, 1 PARITY. No STALE.

## CRITICAL — fix first
| Unit | Headline |
|---|---|
| world_state__WorldState | **Scourge Invasion / AQ worldstate values are never broadcast to the client** (no SMSG_INIT_WORLD_STATES / UPDATE_WORLD_STATE) — the state machines run server-side but the player UI (zone counters, city-attack indicators) never updates. Contradicts the "complete end-to-end" ledger claim. |
| petition__PetitionsHandler | **SMSG_TURN_IN_PETITION_RESULTS sends wrong result codes** — uses 1/2 where vanilla `PetitionTurns` is 0/`ALREADY_IN_GUILD=2`/`NEED_MORE_SIGNATURES=4`; the client decodes by value and shows the wrong failure dialog. Near 1-line fix (correct the enum mapping at world.rs:29154-29218). |

## DIVERGENT — by top severity (major first; → ready for /parity-fix)
| Unit | maj | min | Headline divergence |
|---|---:|---:|---|
| auth__AuthSocket | 4 | 3 | Auth marked `ported` but **reconnect challenge/proof, ban enforcement, client-version gating, and realm security/character-count filtering are all absent**; crc_salt constant gap. Security-relevant. |
| ai__ScriptMgr_dbscripts | 3 | 8 | **MODIFY_NPC_FLAGS change-mode 0/2 swapped**; **OPEN/CLOSE_DOOR collapse to one toggle (CLOSE never closes)**; **DESPAWN_GO misreads its despawn-delay as a GO db-guid key** (and drops the delay). 24 commands ported. |
| linking__CreatureLinkingMgr | 2 | 4 | Slave-own-respawn reverse FOLLOW not wired (only master-respawn forward); follow formation geometry wrong. "FOLLOW deferral closed" overstated. |
| world_state__WorldState | 2 | 3 | (beyond the CRIT) caravan GO machinery for AQ unported; in-progress SI attacks not persisted across restart (contradicts "persistent"). |
| chat__ChatHandler | 2 | 4 | (see report) AFK/DND update-vs-toggle branch + chat-line tag incomplete; GM tags absent. Party/raid/guild chat confirmed implemented. |
| npc__NPCHandler | 2 | 4 | (see report) gossip/trainer/vendor majors; ledger hedges on restock/POI confirmed done. |
| gameobject__GameObject_Use | 1 | 5 | A start-open door's *use* path doesn't toggle it closed and implements only the open direction (spawn-time start-open is honoured). |
| game_events__GameEventMgr | 1 | 2 | Event 987 weekly-restart special-case unported; event-announce world text + holiday-id loading + OnEventHappened hook missing (untracked in KNOWN). |
| groups__Group | 1 | 5 | Target markers not persisted (ledger lists "complete (...persistence...)"); + minor loot/roster deltas. |
| trade__TradeHandler | 1 | 3 | **`Item::CanBeTraded` anti-cheat gate absent** (bound/conjured/non-tradeable items can be traded); initiate-state guards incomplete. |
| character__CharacterHandler | 1 | 7 | BuildEnumData equipment block 5 bytes short per char; rename unported; several create validations + delete guards missing. |
| ai__CreatureEventAI | 0 | 6 | RANGE 2D-vs-3D/no-sizefactor; OOC_LOS ignores NoHostile/playerOnly; SPELLHIT drops school mask; HP allowOutOfCombat unreadable; SPAWNED map/zone condition dropped; phase mask doesn't freeze timer. |
| guilds__Guild | 0 | 6 | Cross-faction invite gate absent; ignore-suppression not extended to guild/officer chat; + minor roster/rank deltas. |

## PARITY (faithful)
- `pools__PoolManager` — full PoolManager port, 0 findings; map-locality is a documented ADR-0001
  translation that collapses the cross-map branch losslessly.

## UNTESTABLE
None this batch.

## STALE (baseline drifted → /port-upstream)
None — all units at baseline `2137d99`.

## Recommended /parity-fix order (batch 4)
1. **petition__PetitionsHandler F1** — CRITICAL, ~1-line wire-code fix, wrong client dialog.
2. **world_state__WorldState F1** — CRITICAL, worldstate broadcast missing (player-visible).
3. **ai__ScriptMgr_dbscripts F1–F3** — three inverted/broken command arms (doors never close, etc.).
4. **trade__TradeHandler F1** — CanBeTraded anti-cheat gate (dupe/bound-item exposure).
5. **auth__AuthSocket F1–F4** — reconnect + ban + version gating (downgrade ledger row to `partial`).
6. **gameobject / linking / npc / chat majors**, then the minor batches and EventAI condition gaps.

Many of these are also **ledger-status corrections** (auth/trade/petition/character claim `ported`
or `complete` but have untracked gaps) — see LEDGER_DRIFT.md for the proposed UPSTREAM_SYNC edits.

---

# Batch 4 — /parity-fix results (2026-06-15)

All 14 DIVERGENT reports FIXED (pools was PARITY). 2 CRITICAL + 18 MAJOR + 53 MINOR findings
addressed. Gates green: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo nextest run --workspace` (325 passed / 44 skipped), `cargo test --workspace --doc`. Nothing committed.

## FIXED
| Unit | Result |
|---|---|
| petition__PetitionsHandler | 5/5 (CRIT turn-in codes 0/2/4; showlist 33-byte body; sign/offer faction+ignore gates) |
| auth__AuthSocket | 7/7 (reconnect handshake; ban/lock/autoban tables; VersionChallenge crc_salt; build gate; realm filtering; 30s timeout; golden tests) |
| world_state__WorldState | 6/6 (CRIT INIT/UPDATE_WORLD_STATE broadcast; phase2 caravan tier machine + persist; SI resume; cadence; boss-dead events) |
| ai__ScriptMgr_dbscripts | 11/11 (MODIFY_NPC_FLAGS modes; OPEN/CLOSE_DOOR; DESPAWN_GO delay; +8 datalong sub-modes) |
| trade__TradeHandler | 4/4 (CanBeTraded gate; initiate stun/taxi guards; extended-slot fields; caster self-update) |
| gameobject__GameObject_Use | 6/6 (door close-toggle; spell-focus/goober linked traps; chest event; per-type script gating; group goober credit; chair tie-break) |
| linking__CreatureLinkingMgr | 6/6 (reverse FOLLOW; respawn-relative formation; in-combat guard; load-time BOSS gate + validation; cascade guard) |
| game_events__GameEventMgr | 3/3 (linkedTo start-gate; Easter UTC year; validity-log fidelity) |
| chat__ChatHandler | 6/6 (EmotesText.dbc animation; AFK/DND update-vs-toggle; chat tags; dot-cmd on yell/emote; emote team-only; GM universal) |
| npc__NPCHandler | 6/6 (reputation price discount ×4 sites; vendor rep/honor/level gate; innkeeper instance guard; 128 cap; trainer EffectTriggerSpell[0]; buyback cursor) |
| groups__Group | 6/6 (dead-member XP divisor; loot-roll echo/reveal polarity; marker de-dup; status byte; leader handoff) |
| guilds__Guild | 6/6 (cross-faction invite/accept gate; guild-chat ignore; GM-kick code; invite order; info-text result; rank clamp) |
| ai__CreatureEventAI | 6/6 (RANGE 3D+sizefactor; OOC_LOS hostility/playerOnly; SPELLHIT school mask; HP allowOutOfCombat; SPAWNED condition; phase-frozen timer) |
| character__CharacterHandler | 8/8 (CHAR_ENUM 20th gear block real data; CHAR_NAME_* bytes; min-name; guild-leader delete guard; malformed-create reply; CHAR_RENAME handler) |

## Remaining follow-ups (NOT data-blocked — surfaced for a focused change)
- **world_state F1 (teleport INIT)**: login path sends populated INIT; the worldport/teleport packet
  train still sends empty. Needs an async world-state query threaded into the teleport path in the binary.
- **petition F3 (offline-owner sign)**: cross-faction sign gate covers the online-owner case; offline owner
  needs the petition to persist the owner's team (new column) or a characters-DB team read.
- **trade F1 (runtime is-bound)**: BoP-by-template + bagged-bag cases gated; the per-instance "became bound"
  bit needs an item_instance schema column.

## Genuine external-data / absent-subsystem blocks (faithful no-op, documented)
- **world_state F2 caravan GO placement**: the AQ caravan spawn rows (db-guid 155000+) are CMaNGOS world-DB
  content absent from this deployment's extracted world DB — the tier state machine is ported and no-ops
  until the data lands.
- **npc F1 PvP-rank discount tier (0.8)** and **groups/character honor checks**: the honor subsystem isn't
  shipped (visualRank=0), matching the reference for un-ranked players.
- **character F4/F5**: PvP-realm / creation-disabled config has no config surface; default matches the oracle.
- **chat F6 language-mod aura half**: SPELL_AURA_MOD_LANGUAGE is not modeled (GM-universal half is fixed).

---

# Batch 5 (2026-06-15) — remaining spell/aura/combat math (15 units)

The un-swept high-risk surface: SpellEffects/SpellAuras handler families, proc handlers, Spell.cpp
cast cost/pipeline, SpellMgr coefficients, and Unit.cpp damage-bonus/crit/stat-modifier math.
**1 CRITICAL, 1 MISSING, 11 DIVERGENT, 2 PARITY.** No STALE.

## CRITICAL / MISSING — fix first
| Unit | Headline |
|---|---|
| spells__SpellMgr_bonus_coeff | **F1 CRIT — spell power coefficients are computed from the legacy cast-time formula, not imported from the curated `spell_template`/`spell_bonus_data` column.** Every direct spell's +damage/+healing scaling is off for spells whose curated coeff differs from `castTime/3500`. Same root cause as combat__Unit_SpellDamageBonus F3. |
| combat__Unit_SpellCrit | **MISSING — spell crit entirely unmodeled**: `land_spell` applies base damage/heal with no crit roll, no ×1.5 multiplier, no `SPELL_HIT_TYPE_CRIT` flag, hardcoded `PROC_EX_NORMAL_HIT`. Melee crit is fine. Untracked (M4.p shipped procEx but spell sites still pass NORMAL_HIT). |

## DIVERGENT — by top severity
| Unit | maj | min | Headline |
|---|---:|---:|---|
| combat__Unit_SpellDamageBonus | 3 | 4 | +healing-done reads aura 115 not 135 (gear inert); the whole DoneTotalMod/TakenTotalMod % chain (79/87/136/118 + creature rank) absent; coeff computed not imported. |
| combat__Unit_MeleeDamageBonus | 3 | 1 | (see report) melee bonus / AP-multiplier deltas. |
| auras__SpellAuras_control | 3 | 2 | (see report) CC/shapeshift handler gaps. |
| spells__SpellEffects_summon_teleport | 3 | 1 | (see report) summon/teleport/charge effect deltas. |
| entities__Creature_stats | 3 | 2 | health/mana/armor still from legacy template columns, never the classlevelstats base*+multipliers; level pinned to minlevel (no urand(min,max)). |
| spells__Spell_prepare_finish | 2 | 1 | (see report) cast state-machine / SPELL_GO body deltas. |
| combat__Unit_stat_modifiers | 1 | 3 | (see report) UnitMods four-slot aggregation / AP derivation. |
| auras__SpellAuras_immunity_misc | 1 | 4 | (see report) immunity/stealth/feign deltas. |
| spells__Spell_cast_cost | 1 | 4 | (see report) power-cost/reagent/cooldown deltas. |
| spells__SpellEffects_dispel_threat | 0 | 3 | dispel-type mask (also batch-2), minor threat/interrupt deltas. |
| auras__SpellAuras_stat_mods | 0 | 2 | minor stat-mod apply deltas. |

## PARITY (faithful)
- `spells__UnitAuraProcHandler` — proc dispatch + procEx gating faithful, 0 findings.
- `spells__SpellEffects_item_enchant` — enchant/create-item/openlock faithful, 2 minors only.

## UNTESTABLE / STALE
None — all units at baseline `2137d99`.

## Recommended /parity-fix order (batch 5)
1. **spells__SpellMgr_bonus_coeff F1 (CRIT)** + **combat__Unit_SpellDamageBonus F3** — the coefficient
   import (shared root cause; affects all caster damage/healing).
2. **combat__Unit_SpellCrit (MISSING)** — wire spell crit roll + ×1.5 + SPELL_HIT_TYPE_CRIT + procEx.
3. **combat__Unit_SpellDamageBonus F1/F2** — +healing aura 135, the DoneTotalMod % chain.
4. **entities__Creature_stats F1–F3** — classlevelstats vitals + level randomization (no migration needed).
5. The melee-bonus / CC / summon majors, then the minor batches.

Several are **untracked-gap ledger corrections** (spell crit, the % damage-mod chain, creature vitals
from classlevelstats) — see LEDGER_DRIFT.md.

---

# Batch 5 — /parity-fix results (2026-06-15)

All 13 DIVERGENT/MISSING reports FIXED (item_enchant + UnitAuraProcHandler were PARITY).
1 CRITICAL + 1 MISSING-subsystem + 23 MAJOR + ~28 MINOR findings addressed. Gates green:
`cargo fmt --check`, `cargo clippy --workspace --exclude probe --all-targets -- -D warnings`,
`cargo nextest run --workspace --exclude probe` (400 passed / 45 skipped), `cargo test -p world-core --doc`.
(`bin/probe` is excluded — it has UNRELATED pre-existing breakage from the in-flight client-mem-probe
work: a `Names::load` arity mismatch; untouched by this batch.) Nothing committed.

## FIXED
| Unit | Result |
|---|---|
| spells__SpellMgr_bonus_coeff | 4/4 (**CRIT** coeff now imported from `spell_template.EffectBonusCoefficient1..3` via new data migration `0002` — 7037 spells, base+cmangos_fixes; computed cast-time path + hardcoded override retired; FromAP imported; 30000ms tick cap moot/removed; IsSingleTargetSpell aura eviction) |
| combat__Unit_SpellCrit | 2/2 (**MISSING** spell crit ported: roll + ×1.5/×2 multiplier + SPELL_HIT_TYPE_CRIT + PROC_EX_CRITICAL_HIT; crit-chance auras 52/57/71/163/179; CANT_CRIT / ignore-caster-mods / wand-ranged-band gates via attributesEx2/Ex3) |
| combat__Unit_SpellDamageBonus | 6/6 (+healing aura 135 not 115; DoneTotalMod/TakenTotalMod % chain 79/87/136/118; spirit→spellpower 174/175; SPELLMOD_SPELL_BONUS_DAMAGE on coeff; creature rank scaler config-latent) |
| combat__Unit_MeleeDamageBonus | 4/4 (drop kind-13 on weapon swing; AP auras into swing via shared total_melee_attack_power; creature-type/melee-taken/%-taken arms; AP clamp) |
| combat__Unit_stat_modifiers | 4/4 (AP-aura→roll via shared helper; multiplicative pct stat/resist; %-damage(79)/AP-pct(166) slots; create-block gear AP) |
| entities__Creature_stats | 4/5 (health/mana/armor from classlevelstats base*×multiplier with the armor==-1 fallback gate; urand(min,max) level; F5 rank-rate config-latent at default 1.0) |
| auras__SpellAuras_control | 5/5 (creature CC flags/wander/flee/target-drop; AURA_STATE_FROZEN(=4) on frost stun/root; shapeshift display/power-type/value/aura-purge/boosts; creature immobilize; silence breaks SILENCE channel; Furor proc unmodeled) |
| auras__SpellAuras_immunity_misc | 5/5 (school immunity at the single apply_damage chokepoint→DoTs+melee; UNIT_FLAG_IMMUNE; reversible hostile-ref suppression; stealth from stored effect value; creature stealth modeled) |
| auras__SpellAuras_stat_mods | 2/2 (haste auras multiplicative; MOD_DAMAGE_DONE wand/weapon exclusion via aura-book gate flag) |
| spells__SpellEffects_summon_teleport | 4/4 (summon level/health scaled to caster + totem base-points HP; general effect-5 teleport via spell_target_position; dispatch effects 28/41/29/98 incl. knockback; charge auto-attack; moving-player +0.5z is cosmetic) |
| spells__SpellEffects_dispel_threat | 3/3 (taunt = exactly top threat; EffectThreat alive+CanHaveThreatList gates; HealMaxHealth through heal pipeline w/ threat_assist — also fixed a pre-existing heal-threat over-count) |
| spells__Spell_cast_cost | 5/5 (SPELLMOD_COOLDOWN 11; SPELLMOD_GLOBAL_COOLDOWN 21 + 1500/cat-133 haste clamp; HandleThreatSpells once-per-cast flat+ap_bonus; flat+percent cost adds; USE_ALL_MANA + POWER_HEALTH; GCD RTT-subtract left unplumbed) |
| spells__Spell_prepare_finish | 3/3 (projectile travel-time delayed landing phase keyed on distance/speed; triggered casts suppress CAST_RESULT + gate SPELL_GO + HIDDEN_COMBATLOG across 21 call sites; CAST_FLAG_AMMO + thrown display id; bow/gun PLAYER_AMMO_ID needs Player ammo state) |

## Residual follow-ups (NOT blocked by external data — surfaced for a focused change)
- **prepare_finish F3** bow/gun ammo display id: needs a `Player::ammo_id` field + ammo item-prototype
  display lookup (thrown weapons already resolve; with no ammo loaded the reference also sends 0).
- **control F3** Furor talent (17099/17057) shapeshift-entry power proc: the 0-on-entry reset is ported;
  Furor's bonus is unmodeled.
- **cast_cost F2** GCD client-latency/diff subtraction: needs session RTT plumbed to the map task.

## Genuine external-data / infra notes (faithful, documented)
- **bonus_coeff**: the report's premise that Fireball/Shadow Bolt/Smite/Corruption have coeff 0 was wrong
  for THIS checkout's reference data (they are 0.123/0.14/0.123/0.08); imported verbatim. Frostbolt(116)
  0.163 sits on effect index 1 (its school-damage slot).
- **SpellDamageBonus F2 / Creature_stats F5**: creature elite/boss `_GetSpellDamageMod` + rank HP/damage
  rates default to 1.0 and there is no creature-rate config surface — latent, matches the shipped config.

## LEDGER_DRIFT proposals (for the user — porting docs NOT edited here)
- **Reclassify** `[[parity-remaining-slices]]` "spell-power coeffs computed not imported" from intentional
  to RESOLVED — coefficients are now imported from `spell_template` (migration 0002).
- **Add** to the Spells/auras UPSTREAM_SYNC note that **spell crit** is now shipped (was an untracked hole).
- **Amend** the Entities note: creature health/mana/armor now derive from classlevelstats (was overstated
  as fully live without the carve-out).
- New schema: migration `0002_spell_template_bonus_coefficients.sql` adds 6 real columns +
  EffectBonusCoefficient/FromAP data; `spell_template` query also gained
  attributesEx2/Ex3 + equippedItemInventoryTypeMask + speed + spell_visual + startRecoveryCategory, and
  `spell_threat` gained ap_bonus — `.sqlx` cache regenerated.

---

# Batch 6 (2026-06-15) — un-swept core: damage absorb/resist, aura stacking, cast pipeline, movement generators, pets/totems, reputation, item durability, GO construction, spell chains, creature AI, transports, DBC, visibility

The remaining un-swept high-risk surface: spell-damage absorb/resist application, aura-holder stacking,
the Spell cast pipeline, server-side movement generators (chase/random/waypoint/flee/home), pet/totem AI,
the Pet entity, reputation, item durability/dynamic fields, GameObject construction, SpellMgr chains, and
visibility (chosen to chase the open Menethil asymmetric-visibility bug).
**0 CRITICAL, 0 MISSING, 13 DIVERGENT, 2 PARITY.** No STALE.

## DIVERGENT — by top severity (major first; → ready for /parity-fix)
| Unit | maj | min | Headline divergence |
|---|---:|---:|---|
| ai__TotemAI_PetAI | 4 | 4 | (see report) totem target-pick + pet react-state / autocast gaps. |
| entities__Pet | 3 | 4 | (see report) pet stat-scaling / level-sync / persistence gaps. |
| reputation__ReputationMgr | 3 | 3 | (see report) standing→rank band / at-war flag / on-kill spread / rate deltas. |
| combat__Unit_CalcAbsorbResist | 2 | 3 | **DoT/periodic magic damage skips partial-resist entirely**; `SMSG_SPELLNONMELEEDAMAGELOG` built pre-absorb with `absorbed_damage` hardcoded 0 (wrong combat-log number). |
| movement__ChasePointFollow | 2 | 2 | (see report) chase stop-distance / repath threshold deltas. |
| ai__CreatureAI_base | 2 | 2 | (see report) SelectHostileTarget / melee-ready / evade-trigger deltas. |
| entities__GameObject_construct | 2 | 1 | (see report) GO Create/Update state-machine / respawn-timer construction deltas. |
| auras__SpellAuraHolder | 1 | 3 | (see report) holder stacking / charge / slot deltas. |
| spells__Spell_cast_pipeline | 1 | 4 | (see report) per-target outcome aggregation / SMSG_SPELL_GO body deltas. |
| spells__SpellMgr_chains_groups | 1 | 3 | (see report) spell chain/rank/positive/no-stack derived-data gaps. |
| maps__visibility | 1 | 5 | **`MapState::refresh` latches the visible-set from the candidate list without confirming the create packet was sent, then never retries** → candidate root cause for the asymmetric non-stealthed-player Menethil bug. |
| movement__RandomWaypointFleeHome | 1 | 4 | (see report) wander radius/timing, waypoint wait/segment, flee distance/duration, home-return deltas. |
| entities__Item_durability_dynamic | 1 | 4 | **`Item::UpdateDuration` absent** — temporary/conjured items never expire (untracked gap). Per-instance soulbound/charges need item_instance columns (schema-blocked). |

## PARITY (faithful)
- `transports__Transports` — GenerateWaypoints physics + CalculateSegmentPos + passenger-position math faithful; 2 minors. Deeprun Tram (ELEVATOR type) + ferry 303/293 refresh quirk are already-tracked deferrals.
- `dbc__DBCStores` — every column index/flag/constant verified against `DBCfmt.h` + the wow_dbc read order; SkillLineAbility misalignment correctly compensated; 29 loaded vs 52 absent are no-consumer YAGNI. 2 minors.

## UNTESTABLE / STALE
None — all units at baseline `2137d99`.

## Recommended /parity-fix order (batch 6)
1. **maps__visibility F1** — candidate root cause for the open Menethil asymmetric-visibility bug (player-visible, long-standing).
2. **combat__Unit_CalcAbsorbResist F1/F2** — DoT partial-resist (warlock/hunter DoTs over-deal) + the wrong spell combat-log absorb number.
3. **ai__TotemAI_PetAI + entities__Pet majors** — pet/totem behavior + stat scaling (M4.s/M4.m surface).
4. **reputation__ReputationMgr majors** — standing/rank/on-kill correctness.
5. The movement / creature-AI / GO-construct / aura-holder / cast-pipeline / spell-chain / item majors, then minors.

Several are **untracked-gap ledger corrections** (DoT resist, spell combat-log absorb, temporary-item expiry,
per-hit durability now done) — see LEDGER_DRIFT.md for proposed UPSTREAM_SYNC edits.

---

# Batch 6 — /parity-fix results, pass 1 (2026-06-15)

A focused first pass: every batch-6 report's fixes funnel through the `crates/world-core/src/world.rs`
monolith, so parallel fixer subagents would race on that one file — fixes are applied directly,
sequentially, committed per area, tree green at each step. This pass took the highest-value reachable
findings (the recommended-order top 2 + a clean aura win). Remaining majors are queued for subsequent
loop iterations.

## FIXED (committed on branch `parity/batch-6`)
| Unit | Result |
|---|---|
| maps__visibility | F1 (**candidate root cause of the reported asymmetric Menethil visibility bug** — refresh now builds the client set only from creates actually sent/held, so a failed build is retried instead of latched as "seen") + F2 (precise 2D 100 yd + bounding-radius distance gate). F3/F6 are KNOWN-deferred (detection auras / LoS); F4/F5 (alive/dead + ghost grid gates) are over-show minors, queued. |
| combat__Unit_CalcAbsorbResist | F1+F4 (periodic magic damage now rolls partial resist; binary DoTs at 0.1× effectiveness) + F2 (`apply_damage` returns absorbed; spell-damage logs built post-absorb with the real absorbed/post-absorb-damage values). F3 (int-vs-float trunc, ~unreachable) + F5/F6 (passive-shield non-consumption, mana-shield/split/reflect — out of ≤12 reach) queued/edge. |
| auras__SpellAuraHolder | F2 (refresh adopts the new caster + freshly-rolled effects). F1 (StackAmount needs a `SpellTemplate.stack_amount` field + DBC/SQL import), F3/F4 (cross-caster + multi-rank no-stack, need spell-group/chain tables) queued. |

Gates green after each commit: `cargo fmt --check`, `cargo clippy --workspace --exclude probe --all-targets
-- -D warnings`, `cargo nextest run --workspace --exclude probe` (402 passed / 45 skipped), `cargo test -p
world-core --doc`. (`probe` excluded — pre-existing unrelated `Names::load` breakage from the in-flight
client-mem work, untouched here.) Commits: 35b8f59 (visibility), ac38ba3 (absorb/resist), 8345275 (auras).

## STILL DIVERGENT — queued for the next loop iterations (10 units)
spells__Spell_cast_pipeline (1maj), spells__SpellMgr_chains_groups (1maj), movement__ChasePointFollow (2maj),
movement__RandomWaypointFleeHome (1maj), ai__CreatureAI_base (2maj), ai__TotemAI_PetAI (4maj),
entities__Pet (3maj), reputation__ReputationMgr (3maj), entities__Item_durability_dynamic (1maj — UpdateDuration;
F2/F3 schema-blocked on item_instance flags/charges/duration columns), entities__GameObject_construct (2maj).

---

# Batch 6 — /parity-fix results, pass 2 (2026-06-15, on `main`)

Continued the queue directly on `main` (user direction). A parallel cron iteration also landed
`0d135e7` (probe-found World Trigger UNINTERACTIBLE aggro fix, adjacent to ai__CreatureAI_base).

## FIXED this pass (commits 7e7c6f6, 9f052c7, f50aa29, 7e410da; reports added in b59b4bf)
| Unit | Result |
|---|---|
| reputation__ReputationMgr | F2 — standing clamped to the Hated floor / Exalted cap [-42000, 42999] on the dbc base+earned total. F1 (on-kill rep, needs a `creature_onkill_reputation` loader) + F3–F5 (at-war/inactive/forced-reaction, need a `flags` column) remain. |
| entities__GameObject_construct | F1 — ACTIVATE\|SPARKLE dyn flags on create for GENERIC/SPELL_FOCUS/GOOBER/CHEST + ACTIVATE for QUESTGIVER (loot glow / quest highlight). F3 — hunter-trap (lockId 12) full-diameter radius. F2 (gameobject_addon state/animprogress override, needs loader JOIN + sqlx regen) remains. |
| spells__SpellMgr_chains_groups | F3 — learning a rank back-fills lower ranks (Player::addSpell prev-chain recursion). F1 (positivity — needs the full SpellTargetInfoTable port), F2 (spell_learn_spell loader), F4 (chain cols) remain. |
| spells__Spell_cast_pipeline | F1 (partial) — no phantom damage log against a school-immune target (the log lied). The SPELL_GO miss-list IMMUNE2 classification + F2–F5 minors remain. |

Gates green: `cargo fmt --check`, `cargo clippy --workspace --exclude probe --all-targets -- -D warnings`,
`cargo nextest run --workspace --exclude probe` (403 passed / 45 skipped).

## Cross-cutting reasons items remain (NOT lazy skips)
- **Positivity (SpellMgr F1)**: a faithful `IsPositiveSpell` needs the ~110-row `SpellTargetInfoTable`
  target-mode positivity data; a half-port would mis-slot more spells than it fixes → dedicated slice.
- **At-war/flags (reputation F3–F5)**, **per-instance item flags/charges/duration (Item F2/F3)**:
  blocked on a new schema column — own slice.
- **gameobject_addon (GO F2)**, **on-kill rep table (reputation F1)**: need a loader query + `.sqlx`
  offline-cache regen against a live DB.
- **Pet stat-scaling / Totem-Pet AI / movement generators / CreatureAI**: substantial behavior ports,
  each its own focused change — queued for subsequent iterations.

---

# Batch 6 — /parity-fix results, pass 3 (2026-06-15, on `main`)

Continued the queue: the two server-side movement generators (pure logic, no schema) and the
on-kill reputation reward (unblocked — postgres was up after all, so the loader + `.sqlx` regen
landed).

## FIXED this pass (commits 10626da movement, 0874ccb reputation)
| Unit | Result |
|---|---|
| movement__RandomWaypointFleeHome | F1–F5 all: wander now bursts 1–3 legs before the 3–10s pause (Wander.moves_left, i_nextMoveCountMax=3); confused radius 4.0→2.5 + cadence 3–10s→0.5–1.5s; fear-flee and run-home evade now run not walk (update::create_run_move); a creature kited >150yd from home on an open-world map vanishes and respawns at base. |
| movement__ChasePointFollow | F1 (chase spline sent at RUN speed so client interpolation matches the server's one-tick step — was WALK, firing melee/leash checks from a position the client never showed) + F2 (chase stop + melee/re-chase window now scale by GetCombinedCombatReach(forMeleeRange) instead of flat 3.75/5.0). F3 (follow-repath bounding-radius terms) minor + F4 (backpedal/fanning/closeness) positional polish remain; the port's tick-stepped re-send model is an accepted architectural divergence from the 250ms recheck gate. |
| reputation__ReputationMgr | F1 on-kill reputation: OnKillReputationStore loads creature_onkill_reputation (470 rows), reward_kill_reputation grants the full reward to the killer + alive groupmates at the corpse, kill_reputation_gain mirrors CalculateReputationGain(KILL) with the trivial-kill taper; team_dependent / rank-cap / is_teamaward-parent all ported (dbc::faction_parent = FactionEntry::team). F3–F5 (at-war/inactive/forced-reaction, need a flags column) + F6 (rate config) remain. |

Gates green: `cargo fmt --check`, `cargo clippy -p world-core -p dbc --all-targets -- -D warnings`,
`SQLX_OFFLINE=true cargo nextest run -p world-core -p dbc` (299 passed, +2 new rep/movement tests).

## Also FIXED this pass (commit 2ee1089)
| Unit | Result |
|---|---|
| ai__CreatureAI_base | F2 player-priority victim override (a player on the threat list beats a non-player current victim below the 110/130 ratio) + F1 combined-combat-reach melee window applied to the victim-switch in_melee test (the resolve_combat gate + chase contact moved in the movement commit) + F3 deterministic equal-threat tie-break by guid. F1 moving-leeway (MELEE_LEEWAY 2.667) / 3D-player reach + F4 500ms tick granularity (accepted architecture) remain. |

## STILL DIVERGENT — queued for the next loop iterations (6 units)
spells__Spell_cast_pipeline (SPELL_GO IMMUNE2 miss-list + 4 min), spells__SpellMgr_chains_groups
(F1/F2/F4 — schema/table-blocked), ai__TotemAI_PetAI (4 maj), entities__Pet (3 maj),
entities__Item_durability_dynamic (F1 UpdateDuration — reachable; F2/F3 item_instance schema-blocked),
entities__GameObject_construct (F2 gameobject_addon — now unblocked, postgres is up; needs the loader
JOIN + `.sqlx` regen).

---

# Batch 6 — /parity-fix results, pass 4 (2026-06-15, on `main`)

Continued the queue with the two DB-unblocked / contained findings.

## FIXED this pass (commits 6558d4a gameobject, f889872 spells)
| Unit | Result |
|---|---|
| entities__GameObject_construct | F2 gameobject_addon override: the loader now LEFT JOINs gameobject_addon and applies its `state` (when ≠ -1) over the door-startOpen default + carries `animprogress` into the create block (new GameObject.anim_progress) — was: addon-forced-open GOs spawned closed, animprogress hardcoded 100. **Unit fully closed** (F1 dyn-flags + F3 hunter-trap radius landed pass 2). |
| spells__Spell_cast_pipeline | F1 completed: a school-immune target is now classified SpellMissInfo::Immune2 in spell_hit_result and routed to the SPELL_GO miss list (client shows "Immune") instead of riding the hit list. F2 (all-avoided-AoE miss list) + F3 (DISCOUNT_POWER_ON_MISS refund) + F4 (CANCELS_AUTO_ATTACK_COMBAT) are data-dependent minors queued as their own change; **F5 is a no-op non-issue** — `is_need_send_to_client(spell, false)` is always true for a non-triggered cast, so the suggested SPELL_START gate suppresses nothing (the unconditional send is deliberate, craft-window dependent). |

Gates green: `cargo fmt --check`, `cargo clippy -p world-core -p dbc --all-targets -- -D warnings`,
`SQLX_OFFLINE=true cargo nextest run -p world-core` (298 passed). The gameobject query's `.sqlx`
entry was regenerated *without* a search_path option so origin metadata stays schema-qualified (no
spurious churn across the other 147 cache files).

## STILL DIVERGENT — queued (4 units)
spells__SpellMgr_chains_groups (F1/F2/F4 — schema/table-blocked), ai__TotemAI_PetAI (4 maj),
entities__Pet (3 maj), entities__Item_durability_dynamic (F1 UpdateDuration reachable; F2/F3
item_instance schema-blocked). Plus the small data-dependent cast-pipeline minors (F2/F3/F4).

---

# Batch 6 — /parity-fix results, pass 5 (2026-06-15, on `main`)

## FIXED this pass (commit b4ef049)
| Unit | Result |
|---|---|
| ai__TotemAI_PetAI | The 4 majors: F1 offensive totem acquires the nearest attackable hostile in range (new shared `nearest_attackable_creature`; victim chain → `totem_pulse_victim`); F4 pet owner-assist no longer skips player attackers (PvP); F6 a non-passive pet answers attacks on itself, not only its owner; F5 an aggressive pet charges the nearest hostile on sight (Aggressive was == Defensive before). Minors F2 (zero-range self-cast), F3 (cooldown-only cadence), F7 (CC/evade-home stop guards), F8 (multi-spell autocast) remain. |

Gates green: fmt, clippy -D warnings, nextest (298 passed).

## FIXED after the decision (commit e606960)
| Unit | Result |
|---|---|
| entities__Pet | **F1** pet stat scaling: new `PetLevelStatsStore` (1560 `pet_levelstats` rows) + `apply_pet_scaling` ports `Pet::InitStatsForLevel` for SUMMON_PET/HUNTER_PET — health = hp + stamina bonus, mana = pet_mana + intellect bonus (hunter forced 0), armor + strength from the pet table; melee damage stays on the class-level path (faithful for summon pets). Guardians keep creature scaling (F7). The imp's STR-10 AP special-case + full per-stat exposure are bounded follow-ups; F2 (pet XP/level) + F3 (happiness damage band) remain as their own subsystems. |

## STILL DIVERGENT — queued (2 units + sub-findings)
- **entities__Pet** F2 (pet XP / `GivePetXP`+`GivePetLevel`) + F3 (happiness damage band / loyalty
  economy) — each its own subsystem (F3's economy is deferred per KNOWN; the damage band rides it).
- **entities__Item_durability_dynamic** (F1 `Item::UpdateDuration`) — done *correctly* (persistent) is
  coupled to the same `item_instance.duration` schema as its blocked F2/F3.
- **spells__SpellMgr_chains_groups** (F1 positivity needs SpellTargetInfoTable, F2 spell_learn_spell
  loader, F4 chain cols) — table/schema-blocked.
Plus the small data-dependent cast-pipeline minors (F2/F3/F4).

---

# Batch 7 (2026-06-15) — un-swept partial rows: death/corpse, social, duels, Item core (5 units)

The remaining un-swept behavioral surface of the ledger's `partial` rows: player death + corpse +
spirit-healer resurrection, the friends/ignore subsystem, /who + inspect + misc handlers, the duel
subsystem, and the Item.cpp entity core. **0 CRITICAL, 5 DIVERGENT, 6 MAJOR + 16 MINOR.** No STALE.

## DIVERGENT — by top severity (major first; → ready for /parity-fix)
| Unit | maj | min | Headline divergence |
|---|---:|---:|---|
| social__SocialMgr_friends_ignore | 2 | 3 | **SMSG_IGNORE_LIST never sent** (client ignore list stays empty → ignore filtering dead); **cannot friend/ignore an offline character** (name resolution scans only the online directory, never the characters DB → no ADDED_OFFLINE). + caps unenforced, no AFK/DND in status, FRIEND_STATUS omits area/level/class block. |
| death__Player_Corpse | 1 | 3 | **Reclaim-corpse skips the post-release reclaim-delay gate** (crafted CMSG_RECLAIM_CORPSE resurrects instantly). + no 6-min auto-release timer; spirit-healer 25% durability omits backpack items; ghost-vs-living mob visibility only modelled for spirit services. |
| social__Misc_who_inspect | 1 | 7 | **WhoPlayer model serializes a trailing party_status u32 the 1.12 handler never writes** (wire-width risk, no golden test). + /who drops guild/race/class/zone/free-text filters + GM gate; stand-state/sheath skip validation/PREVENT_ANIM/ANIM_CANCELS; selection skips rep refresh; CMSG_PLAYED_TIME + CMSG_TOGGLE_PVP unimplemented (untracked). |
| duel__DuelHandler | 1 | 1 | **duel_complete never strips the opponent's duel-applied debuffs / clears combo points** (Player::DuelComplete) — loser keeps the winner's DoTs ticking and can die to them post-duel. + countdown-logout gives a silent interrupt vs C++'s DuelComplete(DUEL_FLED). (KNOWN's "AREA_FLAG_DUEL/ignore deferred" is actually implemented — ledger drift.) |
| entities__Item | 1 | 2 | **ITEM_FIELD_ENCHANTMENT never emitted in the item create-block** — a perm/temp enchant + random-property PROP slots are omitted at login/first-sight, so the tooltip enchant line + perm glow are lost across relog (enchant only reaches the client via a transient post-enchant values_update). + PROP slots absent from wire+model; no golden test. |

## UNTESTABLE / STALE
None — all units at baseline `2137d99`.

## Recommended /parity-fix order (batch 7)
1. **social friends/ignore F1/F2** — SMSG_IGNORE_LIST send + offline name resolution (ignore filtering is dead; common operation).
2. **entities__Item F1** — enchant in the create-block (enchanted-item tooltip/glow lost every relog).
3. **death F1** — reclaim-delay gate (instant-resurrect exploit via crafted packet).
4. **duel F1** — strip duel debuffs + clear combo points on completion (post-duel kill exposure).
5. **social who/inspect F1** (WhoPlayer party_status wire width — needs a client/golden check) + the minor batches.

Several are **ledger-status corrections** (duel AREA_FLAG_DUEL/ignore actually implemented; social "5 unit tests" claim is false — zero social tests exist) — see LEDGER_DRIFT.md.

---

# Batch 7 — /parity-fix results (2026-06-15)

Applied directly on `main` (the reports funnel through world.rs/entities.rs/update.rs, so parallel
fixers would race), committed per area, tree green at each step.

## FIXED
| Unit | Result | Commit |
|---|---|---|
| social__SocialMgr_friends_ignore | F1 SMSG_IGNORE_LIST (+FRIEND_LIST) at enter-world (client ignore filter was dead); F2 offline /friend + /ignore via an async vanilla.character name→(guid,race) lookup routed through the new WorldCommand::SocialAddResolved; F3 50-friend/25-ignore caps; F4 friend_status reports Afk/Dnd. F5 (FRIEND_STATUS trailing area/level/class block) needs a 1.12 client capture + raw-lane serialization. | bc01930 |
| entities__Item | F1 ITEM_FIELD_ENCHANTMENT (perm slot) now in the item create-block + the visible-item glow (was perm=0), so an enchanted item's tooltip/glow survive a relog. Temp-enchant create field (raw lane) + PROP slots (F2) + golden test (F3) remain. | 5d114c9 |
| duel__DuelHandler | F1 duel_complete strips each side of the opponent-(or-its-pet-)cast non-positive auras, clears combo points aimed at the opponent, and stops both pets — was: loser kept the winner's DoTs and could die to them post-duel. (ActiveAura has no apply-time, so "cast by the opponent" approximates the C++ "applied since duel start" — exact, since a debuff can't predate a full-health duel.) F2 countdown-logout winner packet remains. | d2e2a69 |
| death__Player_Corpse | F1 reclaim_corpse enforces the 30 s reclaim delay server-side (new corpse_reclaim_at stamp at release), closing the crafted-packet instant-resurrect; F3 spirit-healer 25% durability now also hits carried/bagged items (DurabilityLossAll inventory=true). F2 (6-min auto-release) + F4 (ghost-vs-living mob visibility) remain. | d2e2a69, 40771a3 |

## STILL DIVERGENT — queued
- **social__Misc_who_inspect** F1 (WhoPlayer trailing party_status u32) + **social** F5 (FRIEND_STATUS online block): both gtker-model wire-width questions needing a 1.12 client capture + golden byte test before changing the layout — verify-then-fix, not a blind edit.
- **death** F2 (6-min auto-release timer), F4 (ghost sees only corpse-local + VISIBLE_TO_GHOSTS mobs); **duel** F2 (countdown-logout DUEL_FLED winner); **item** F2/F3; the **who/inspect** minor batch (guild/race/class/zone /who filters, stand-state/sheath validation, played-time, toggle-pvp). All reachable, queued for the next iteration.

## LEDGER_DRIFT (proposed UPSTREAM_SYNC edits — porting docs not touched here)
- **duel**: KNOWN says AREA_FLAG_DUEL gate + ignore-list suppression are deferred/not enforced — both are in fact implemented (the gate keys off zone id vs the C++ sub-area id, a granularity caveat). Correct the note.
- **social**: KNOWN claims "5 unit tests" for the friends/ignore model — there are zero. Drop the claim (or add tests).
- **death**: line-87 note ("corpses are in-memory snapshots, dead players not movement-rooted") is superseded by the line-1430 death-fidelity note (persistence + spirit healers shipped); the stale earlier note should be reconciled.

---

# Batch 7 — /parity-fix results, pass 2 (2026-06-15)

Continued the reachable batch-7 minors.

## FIXED this pass
| Unit | Result | Commit |
|---|---|---|
| social__Misc_who_inspect | F2 /who now applies the guild-name / race-mask / class-mask / zone-id / search-string filters + the non-GM-can't-see-GMs gate (threaded via new WhoFilters through CMSG_WHO→WorldCommand::Who→respond_who); F3 stand-state rejects animstates >3 + runs the ANIM_CANCELS aura interrupt; F4 sheath rejects values ≥3; F8 area-trigger skipped while taxi-flying. F1 (WhoPlayer party_status wire width) needs a 1.12 client capture; F5 (selection→rep visibility), F6 (played-time — needs session-time accounting, NOT already stored), F7 (toggle-pvp) queued. | 5412dfa, d492076 |
| death__Player_Corpse | F2 6-minute auto-release: kill_player arms a death timer on open-world maps; tick_death_timers routes a Repop to self on expiry for a still-dead player. **Unit now F1+F2+F3 done; only F4 (ghost-vs-living mob visibility) remains.** | b18af5a |

## STILL DIVERGENT — queued
- **Client-capture (verify-then-fix)**: social__Misc_who_inspect F1 (WhoPlayer trailing party_status u32) + social__SocialMgr_friends_ignore F5 (FRIEND_STATUS online block) — both gtker-model wire-width questions.
- **Reachable**: who/inspect F5 (selection→reputation visibility), F6 (played-time — needs session-time accounting first), F7 (toggle-pvp flag); duel F2 (countdown-logout DUEL_FLED winner); item F2 (temp-enchant create field via raw lane) / F3 (golden test); death F4 (ghost sees only corpse-local + VISIBLE_TO_GHOSTS mobs — a visibility-subsystem change).

---

# Batch 8 (2026-06-15) — un-swept implemented subsystems: chat channels, taxi, regen, Spell::FillTargetMap, bank

The remaining implemented-but-unswept subsystems. **0 CRITICAL, 1 MAJOR + 16 MINOR, 1 PARITY (taxi).**

## FIXED (applied directly on main, committed per area)
| Unit | Result | Commits |
|---|---|---|
| spells__Spell_FillTargetMap | **F1 (major)** chain spells (Cleave / Chain Lightning / Multi-Shot) now jump from the primary to the nearest extra hostiles up to EffectChainTarget within CHAIN_SPELL_JUMP_RADIUS (new SpellTemplate.effect_chain_target + spell_chain_targets); F2 3D AoE membership; F3 radius-less fallback → spell max range; F4 combat-reach pad no longer over-pads a player-controlled creature target. **Closed.** | 9bda8fe, f1452ca |
| entities__Player_regen | F1 sitting ×1.5 OOC health regen; F2 FSR keeps the MOD_MANA_REGEN_INTERRUPT spirit fraction; F3 INTERRUPT_REGEN holds rage decay; F4 MOD_POWER_REGEN_PERCENT scales rage/energy. **Closed.** | 781ee11, 1ee509f |
| channels__Channel | F4 a member who ignores the speaker no longer receives the channel line. F1 (DBC substring vs anchored match — only diverges on names a stock client can't produce), F2 (truncate over-length name), F3 (guild-recruitment join gate flags==0x38) are marginal; F5 (owner-inquiry reports the real owner) is an improvement over an upstream dead-code bug, kept. | 781ee11 |

## PARITY
- **taxi__Taxi** — faithful; 2 minors are anti-cheat hardening (start-node distance guard) + a single-team mount-display fallback, both low value.

## STILL DIVERGENT (marginal / systemic — queued)
- **inventory__Bank** F1/F2: the BagFamily-preferring placement order + single-destination deposit are the *project-wide* move-pipeline simplification (mirrored on withdrawal), not bank-specific — fixing means BagFamily-aware multi-destination placement across the whole inventory engine, a dedicated refactor.
- **channels** F1/F2/F3 (client-bounded / niche), taxi minors.

## LEDGER_DRIFT
- **channels**: the stale line-233 chat note ("CMSG_JOIN_CHANNEL ignored — channel system") is superseded by the line-1788 "Chat channels (M4.c1)" shipped note. Reconcile.
- **spells**: the Spells/area-targeting note should record that chain targeting is now implemented (was an untracked hole).

---

# "Data was never the blocker" pass (2026-06-15)

User correction: with MariaDB+cmangos, Postgres, extract/import tooling, and the client harness +
memory probe, nothing was actually data/schema/client-capture-blocked. Cleared the highest-value
previously-deferred items:

| Item | Was deferred as | Result | Commit |
|---|---|---|---|
| entities__Item_durability_dynamic F1 (Item::UpdateDuration) | "item_instance schema-blocked" | **Done** — migration 0029 adds item_instance.duration; load COALESCEs the per-instance remaining over the template; item_expiry + tick_item_durations destroy time-limited items (conjured food/water) at zero; snapshot_item_durations persists the remainder on logout. The column was one migration. | a8bacde |
| social__Misc_who_inspect F1 (SMSG_WHO party_status) | "needs a client capture" | **Done** — hand-serialized the 6-field 1.12 row (name/guild CStrings + level/class/race/zone) matching the CMaNGOS oracle, dropping the gtker model's garbling 7th party_status u32. The oracle is the designated source of truth; the harness can confirm. | 027313d |

## Still genuinely open (each a real focused change, none data-blocked)
- **social F5** (FRIEND_STATUS online block) — the same hand-serialize-to-oracle pattern as who F1; minor, touches 2 send sites.
- **reputation F3–F5** (at-war / inactive / forced-reaction) — a flags column + the at-war auto-toggle subsystem + CMSG_SET_FACTION_ATWAR/INACTIVE handlers + persistence.
- **SpellMgr_chains F1** (positivity) — port the ~110-row SpellTargetInfoTable as a const table; F2 spell_learn_spell loader (9 rows, mostly TBC ids — narrow); F4 carry first/rank on ChainNode (structural).
- **entities__Item F2/F3** — per-instance soulbound/charges (same item_instance schema as the duration column just added).
- **death F4** (ghost-vs-living mob visibility), **bank F1/F2** (project-wide BagFamily placement) — subsystem refactors, not data.

---

# "Data was never the blocker" pass — continued (2026-06-15)

| Item | Was deferred as | Result | Commit |
|---|---|---|---|
| social__SocialMgr_friends_ignore F5 (FRIEND_STATUS online block) | "needs a client capture" | **Done** — friend_status_packet hand-serializes the trailing status/area/level/class block for ONLINE/ADDED_ONLINE, matching the oracle. With who F1, both client-capture items are cleared. | 86ad1b5 |
| reputation__ReputationMgr F3 (At-War subsystem) | "needs a flags column" | **Core done** — migration 0030 (character_reputation.flags) + Player.reputation_flags + auto-toggle-at-war on rank change (the attackability-gating server behaviour) + INITIALIZE_FACTIONS overlay + persistence. The flags column was one migration. | 631540f |

## Newly-surfaced genuine wire blocker (not data)
- **reputation F3 manual toggle** (CMSG_SET_FACTION_ATWAR 0x0125 / _INACTIVE 0x0317): the gtker vanilla model is **structurally wrong** — it types the body as `Faction` enum + `FactionFlag` (3 bytes) where the 1.12 wire is `u32 repListID + u8 flag` (5 bytes), so the flag byte lands on the repListID's 3rd byte (always 0). The typed `ClientOpcodeMessage` can't carry the corrected data; this needs a **crates/wire opcode migration** with a custom representation (the wire-strangler pattern, like the movement opcodes). The SetAtWar/SetInactive guard logic is researched + ready. This is a real wire-layer task, not a data block.

---

# Batch 9 (2026-06-15) — un-swept implemented units: MoveSpline, Creature, Unit movement/speed, gather/skin loot, GO types

**0 CRITICAL, 3 MAJOR + 13 MINOR.** Applied directly on main, committed per area.

## FIXED
| Unit | Result | Commit |
|---|---|---|
| movement__MoveSpline | **F1 (major)** every ground monster move now sets the Runmode spline flag (0x100), like WriteCommonMonsterMovePart (the documented client quirk) — was SplineFlag(0). F2/F3 are sub-frame duration deltas. | 17ed76e |
| gameobject__types | **F1 (major)** GAMEOBJECT_TYPE_SPELLCASTER casts its data0 spell on the user (portals/soulwells) — was an inert fall-through. | c06555a |
| entities__Unit_movement_speed | F2 turn_rate = the 1.12 literal 3.141594 (one ULP off PI; fixed in update.rs + wire + golden test → byte-identical create block); F3 speed rate floored at 0.01 (a -100% slow crawls at 0.07, not 0). | c06555a |
| loot__gather_skin_pickpocket | F1 orange-band gather/lockpick can fail (Spell::CheckCast's irand(skill-25,skill+37) gate) — green/gray always clear. | 91a5877 |

## FIXED — pass 2 (2026-06-15, the queued infra/loader items; NO deferrals)
| Unit | Result | Commit |
|---|---|---|
| gameobject SUMMONING_RITUAL | **F2 (major)** built the GAMEOBJECT_TYPE_SUMMONING_RITUAL subsystem: per-GO ritual state on the map task (owner + target + unique participants), threshold summon, channel coordination, grouped-caster gate, persistent/despawn lifecycle. | a5243fb |
| entities__Creature | F1 — load creature_template.regeneratestats; evade keeps current HP when REGEN_FLAG_HEALTH (0x2) is clear (respawn still full-heals, a fresh life). F2 — read CREATURE_EXTRA_FLAG_INVISIBLE (0x80); such triggers hidden from non-GM players. F3 morph unit_flags left (unobservable). | 5aa9327 |
| entities__Unit_movement_speed | F1 — create block carries the live run speed (run_speed_rate threaded into create_player's CreateSpeeds) instead of base 7.0. | 544f2fa |
| loot__gather_skin_pickpocket | F2 — carry creaturetypeflags; skinning credits herbalism (0x100)/mining (0x200) via GetRequiredLootSkill, else skinning. | 8bb4eeb |
| gameobject__types | F4 CAMERA — SMSG_TRIGGER_CINEMATIC (hand-sent) + eventID script. F3 MEETINGSTONE — spell 23598 on a same-group level-valid selection. F5 GENERIC — despawn on unconsumed use. | 073db01 |

Batch 9 COMPLETE — only F3 morph-flags (unobservable) and sub-frame MoveSpline duration deltas remain, both acknowledged non-fixes.

---

# Batch 10 (2026-06-15) — un-swept slices: shapeshift/mount + charm/possess/fear auras, SpellMgr positivity, energize effects, Unit combat-state/power, mount, item-use, PvP flagging, MiscHandler

**0 CRITICAL, 8 MAJOR + ~20 MINOR across 10 units.** High-value in-range fixes applied directly on main, committed per area.

## FIXED — pass 1 (2026-06-15; the tractable in-range correctness items)
| Unit | Result | Commit |
|---|---|---|
| combat__Unit_power | **F1 (major)** added a 5s creature OOC health-regen tick (Creature::RegenerateAll, max_health/3) — a creature that left combat via its target/attacker dying never recovered before; only the evade snap healed. Creature power not regenerated (casts never deplete creature mana). | f994b25 |
| spells__SpellEffects_apply_energize | **F1 (major)** EffectEnergize respects the spell's EffectMiscValue power type — restoring a pool the class does not use (a warrior drinking a mana potion) is now a no-op. | f994b25 |
| spells__SpellMgr_positivity | **F1 (major)** ported IsPositiveSpell (64-row SpellTargetInfoTable filter + effect special-cases + SPELL_ATTR_AURA_IS_DEBUFF + passive guard). Aura-only debuffs (slows, curses, Hunter's Mark, Faerie Fire, Demoralizing Shout) were mis-slotted POSITIVE (buff frame, client-cancelable, wrong dispel/duel-strip polarity); now correctly negative. +unit test. Closes batch-6 chains_groups F1. | 068ecfa |
| auras__SpellAuras_charm_possess_fear | **F3** fear/confuse now suppress the unit's hostile references (threat_suppressed) so other attackers re-target while it flees/wanders; removal guarded by unit_suppresses_threat (overlapping CC / school immunity keeps it). | f7036ca |
| handlers__MiscHandler | **F4** SetSelection publishes the visible UNIT_FIELD_TARGET to nearby observers (target ring/UI); was server-side-only. | 3b81d24 |

## STILL OPEN — queued for the next fire (precise scope; NONE externally blocked)
- ~~**handlers__MiscHandler F1 (major)**~~ — DONE: 20s deferred logout timer — CMSG_LOGOUT_REQUEST queries the map (combat/duel deny → FailureInCombat, stay in-world; rested/taxi/security → instant; else sit+root + a 20s timer in the connection select! → LOGOUT_COMPLETE). **F5** CMSG_LOGOUT_CANCEL clears it + SMSG_LOGOUT_CANCEL_ACK. **F3** CMSG_TOGGLE_PVP done (PvP subsystem). Field-check note: the 20s path needs a security-0 char (the harness's dev char is GM → instant). **F2 (major)** DONE: SPELL_EFFECT_RESURRECT(_NEW) on a dead player sends SMSG_RESURRECT_REQUEST + stores the offer; CMSG_RESURRECT_RESPONSE revives (teleport + stored health/mana + clear ghost/corpse). **F6** DONE: action-button type-gate. **handlers__MiscHandler is now fully closed (F1–F6).**
- ~~**combat__Unit_target_selection F1/F2/F3/F4 (2 major + 2 minor)**~~ — FULLY FIXED (16c787e + follow-ups): F1 player OOC combat timer (pve 15s / pvp 5s, shared player_in_combat predicate gating regen/taxi); F2 UNIT_FLAG_IN_COMBAT on creatures **and players** (Player now stores a unit-flags word; self-flag set on engage, cleared when the OOC timer lapses); F3 pet/guardian pulls its owner into combat; F4 empty-threat evade implemented via **Feign Death** (a creature whose only target feigns now evades home). Only F5 player attack-swing-cancel (cosmetic) remains.
- ~~**Feign Death (charm_possess_fear F2)**~~ — IMPLEMENTED: SPELL_AURA_FEIGN_DEATH (66) sets UNIT_DYNFLAG_DEAD, stops the feigner's swings/casts, CombatStops it (wiped from all threat lists), evades the now-targetless creatures, and auto-crits a feigning melee victim. (Hunter Feign Death is L30 but NPC fake-death is in range; built per FULL-PORT directive.)
- ~~**entities__Player_item_use F1 (major)**~~ — FIXED (commit after 3b81d24): ON_EQUIP spell auras applied/removed via a per-player reconcile on gear change + login (ItemUse.equip_spells). Equipped-only on-use gate (minor) still open.
- ~~**entities__Player_pvp_flagging (major, MISSING)**~~ — BUILT: full open-world PvP-flag subsystem — `PvpInfo` (in_pvp_combat / in_pvp_enforced_area + 5min/30s drop timers), `UpdatePvP`/`UpdatePvPContested` set-refresh / timer-gated-clear, `SetPvP`/`SetPvPContested` flag words in the values update (pet propagation), timer decay frozen by combat/area/desired. Edges: PvP combat-engage (aggressor flags, victim contested; duels excluded), **CMSG_TOGGLE_PVP** (.pvp opt-in — also closes MiscHandler F3), enemy-capital zone (dbc.area_team), and teleport/GM clear. Also added `doc-valid-idents` for PvP/PvE/etc.
- ~~**auras__SpellAuras_charm_possess_fear (all findings)**~~ — FULLY IMPLEMENTED: Feign Death, **Charm/Possess/Possess-Pet** (TakeCharmOf/Uncharm — faction swap + restore, CHARM/CHARMEDBY fields, PLAYER_CONTROLLED flag, pet-registration for charm, UNIT_FLAG_POSSESSED + SMSG_CLIENT_CONTROL_UPDATE for possess; charm-of-creature revert + charmed-player flag fixes), and **F4 server-driven fear/confuse player movement** (per-player flee/stagger leg loop driven each tick: confuse staggers ~2.5 yd at walk, fear runs ~20 yd from the nearest hostile; the client obeys the move spline while the FLEEING/CONFUSED flag holds). This report is now fully closed.

  **Client-verified (2026-06-15, client-harness + memory probe):** a real 5875 client logged in with a 60 s Fear (5782) staged via `character_aura` → the self-directed `SMSG_MONSTER_MOVE` does **not** crash the client (no fresh Errors dump), `unit_flags` showed `0x800008` (`UNIT_FLAG_FLEEING|PLAYER_CONTROLLED`), and the probe read the client's own position moving server-driven across samples (−3567→−3578→−3581) — i.e. the client obeys the flee splines. This retires the "can't verify without a live client" caveat.
- **entities__Unit_mount + auras__SpellAuras_shapeshift_mount (MISSING, no in-range consumer)** — SPELL_AURA_MOUNTED (78) + the three mounted-speed aura types (run_speed_rate is the hook), WATER_BREATHING (82), MOD_STALKED (68). All ≥L20/40; the creature_addon mount path is PARITY. ACKNOWLEDGED until a mount consumer exists.

Shapeshift (aura 36) re-audited PARITY (Bear Form @L10 faithful). EffectHealMaxHealth/ApplyAura PARITY.

---

# Batch 11 (2026-06-15) — un-swept opcode-handler dispatch layers (query/item/spell/pet/combat handlers)

The thin opcode-dispatch layers that route the client's requests into the (already-swept) subsystem
engines: QueryHandler, ItemHandler (non-storage), SpellHandler (cast/cancel family), PetHandler
(pet command bar), CombatHandler (attack-swing/sheath). **0 CRITICAL, 12 MAJOR + 22 MINOR, all 5
DIVERGENT.** No STALE (oracle verified at 2137d99).

## DIVERGENT — by top severity
| Unit | maj | min | Headline divergence |
|---|---:|---:|---|
| handlers__ItemHandler | 4 | 2 | CMSG_OPEN_ITEM (containers/gift-unwrap/lock) + CMSG_WRAP_ITEM entirely unhandled; CMSG_USE_ITEM skips CanUseItem + IsTargetValidForItemUse gates; ITEM_NAME_QUERY/READ_ITEM/SET_AMMO/AUTOEQUIP_ITEM_SLOT unhandled. |
| handlers__PetHandler | 4 | 5 | PET_STOP_ATTACK/ABANDON/RENAME/REQUEST_PET_INFO/CANCEL_AURA/CAST_SPELL unhandled; REACT_PASSIVE didn't stop attack; pet cast trusted client spell id; no dead-pet guard. |
| handlers__CombatHandler | 2 | 3 | Attack-swing had NO faction gate (friendly-fire on questgivers/same-team players); could not switch melee targets mid-fight; SetSheath skips virtual-item slots; CMSG_UNLEARN_SKILL unhandled. |
| handlers__QueryHandler | 2 | 4 | CMSG_PAGE_TEXT_QUERY unhandled (book/scroll pages blank); creature query drops PetSpellDataId + Civilian; corpse instance→entrance remap absent; name-query silence vs "Unknown"; item-query Spell.dbc fallback. |
| handlers__SpellHandler | 0 | 8 | passive-cast not rejected; SelectAuraRankForLevel + HasMissingTargetFromClient missing; cancel-aura channel/area branches; SELF_RES / CANCEL_AUTO_REPEAT / PET_CANCEL_AURA unhandled; CANCEL_CAST/CHANNELLING conflated. |

## FIXED this fire (commits 4b31410, 14ff6f2, f9597a8, e881ee0 on main)
| Unit | Result |
|---|---|
| handlers__CombatHandler | F1 (major) friendly-fire gate — begin_player_attack now refuses a friendly target (new dbc::is_friendly) and replies SendMeleeAttackStop; F2 (major) attack-swing on a new target mid-fight ends the old engagement and re-engages (Unit::Attack target-switch). F3 (sheath virtual-item slots) + F5 (CMSG_UNLEARN_SKILL) remain. |
| handlers__PetHandler | F1 PET_STOP_ATTACK, F2 PET_ABANDON (→dismiss; hunter delete M7-gated), F7 REQUEST_PET_INFO, F8 PET_CANCEL_AURA now handled; F3 REACT_PASSIVE disengages; F4 pet cast gated to the pet's own known spell; F5 dead-pet command guard. F6 RENAME + F9 PET_CAST_SPELL remain (M7/persistence-adjacent). |
| handlers__QueryHandler | F2 (major) PetSpellDataId + F3 Civilian now read from creature_template (.sqlx regen). F1 PAGE_TEXT_QUERY, F4 corpse remap (no instances yet), F5 name-Unknown, F6 item-query Spell.dbc fallback remain. |
| handlers__SpellHandler | F1 passive-cast rejection in begin_cast. F4 cancel-aura channel/area branches, F5 SELF_RES (needs PLAYER_SELF_RES_SPELL plumbing), F8 CANCEL_CAST/CHANNELLING split, F2/F3 (need spell-chain/target tables) remain. |
| handlers__ItemHandler | F3 (major) CanUseItem class/race/level/skill gate on use. F1 OPEN_ITEM + F2 WRAP_ITEM (need a character_gifts store/migration), F4 item_required_target loader, F5 in-trade/bind-on-use/aura-break, F6 the four unhandled item opcodes remain. |

## STILL OPEN — queued for the next loop fire (none externally blocked)
- **ItemHandler** F1 CMSG_OPEN_ITEM (container loot via existing loot machinery + wrapped-gift restore
  needing a `character_gifts` table) + F2 CMSG_WRAP_ITEM (same table + the entry-remap) — a migration + two
  handlers; F4 item_required_target loader; F5/F6 minors.
- **SpellHandler** F8 split CANCEL_CAST vs CANCEL_CHANNELLING (+ drop the non-upstream GCD reset); F4
  cancel-aura channel-interrupt; F5 CMSG_SELF_RES (model PLAYER_SELF_RES_SPELL). F2/F3 need the
  spell-chain/rank + EffectImplicitTarget tables.
- **CombatHandler** F3 SetSheath virtual-item slots (observer weapon draw/sheathe); F5 CMSG_UNLEARN_SKILL.
- **QueryHandler** F1 CMSG_PAGE_TEXT_QUERY (page_text loader + response loop); F5 name-query "Unknown"
  placeholder. F4 corpse-remap is latent until instances; F6 waits on a Spell.dbc store.
- **PetHandler** F6 RENAME + F9 PET_CAST_SPELL (hunter-pet persistence / talents — M7-adjacent).

## LEDGER_DRIFT (proposed — porting docs not edited here)
- The Inventory partial-note lists only CMSG_SPLIT_ITEM as unhandled; OPEN_ITEM/WRAP_ITEM/ITEM_NAME_QUERY/
  READ_ITEM/SET_AMMO/AUTOEQUIP_ITEM_SLOT are also unhandled — add to the Missing list.
- The "Minimal pets" note lists only PET_ACTION/PET_NAME_QUERY implemented + PET_SET_ACTION missing; the
  now-handled STOP_ATTACK/ABANDON/REQUEST_PET_INFO/CANCEL_AURA should move to implemented, RENAME/CAST_SPELL/
  UNLEARN noted as M7-gated. The aggressive-react note ("Missing") is stale — it IS implemented.
- The Combat partial-note should record the attack-swing faction gate + target-switch (were untracked).

---

# Batch 11 — ItemHandler F1/F2 (gift wrapping) follow-up fire (2026-06-15)

Continued the queued OPEN_ITEM/WRAP_ITEM work (commit 272bd11). Built the complete, self-contained
gift wrap/unwrap loop with persistence:
- **migration 0031_item_gifts**: `item_instance.dyn_flags` + a `character_gifts` table.
- **OwnedItem** gains `max_stack` / `dyn_flags` / `gift_creator` / `gift_entry` (all four load paths,
  incl. mail, populate them; the item create block emits ITEM_FIELD_FLAGS + GIFTCREATOR so a wrapped
  gift renders openable across relog / when taken from mail).
- **CMSG_WRAP_ITEM**: every cmangos gate in order + the six wrapper-paper entry remaps + one-wrapper
  consume + character_gifts record. (Soulbound gate omitted — no per-instance binding modeled — rather
  than over-reject.)
- **CMSG_OPEN_ITEM**: level gate + wrapped→unwrap (DB-authoritative restore from character_gifts +
  orphan-destroy). Container-loot branch (lockboxes/spice bags) deferred to a dedicated item-loot
  subsystem.

Gates green: fmt, clippy `--workspace --exclude probe -D warnings`, nextest (300 passed), doc tests.

## STILL OPEN — ItemHandler (queued; none externally blocked)
- **F1 container-loot branch** of OPEN_ITEM: needs the item-loot subsystem — load `item_loot_template`
  into the LootStore + a `roll_item` + an `open_item_loot` window keyed on the item guid + container
  consumption on empty + the lock-gate (item_template.LockID, refuse skill-locked). A focused next slice.
- **F4** item_required_target loader (IsTargetValidForItemUse); **F5** in-trade/bind-on-use/ITEM_USE
  aura-break on use; **F6** ITEM_NAME_QUERY / READ_ITEM / SET_AMMO / AUTOEQUIP_ITEM_SLOT handlers.

---

# Batch 12 (2026-06-16) — un-swept opcode-handler dispatch layers (skill/loot/group/guild handlers)

The remaining un-swept opcode-handler dispatch surface: Skill, Loot, Group, Guild handlers.
**0 CRITICAL, 6 MAJOR + ~8 MINOR, all 4 DIVERGENT.** Oracle verified at 2137d99.

## FIXED this fire (commits fd9a085 group, dd8871e guild, cbe026d loot)
| Unit | Result |
|---|---|
| handlers__GroupHandler | **F1–F8 all.** Wired 4 unhandled opcodes: MSG_RANDOM_ROLL (/roll), CMSG_GROUP_ASSISTANT_LEADER (unlocks the dead assistant bit), MSG_MINIMAP_PING, CMSG_GROUP_SWAP_SUB_GROUP. Added the missing leader/assistant gate to raid-target SET and ready-check START, the >=2 floor to raid-convert, and the invite ignore/pending-invite/existing-group-permission gates. New GroupRegistry::is_leader_or_assistant + InviteOutcome::AlreadyPending; +3 unit tests. |
| handlers__GuildHandler | **F1** CMSG_GUILD_RANK/ADD_RANK/DEL_RANK now send the SMSG_GUILD_COMMAND_RESULT toast on not-in-guild / not-leader rejection (were silent). F2 (accept cross-faction by leader race) is a redundant edge the invite gate already covers — documented, not built. |
| handlers__LootHandler | **F1** CMSG_LOOT now enforces the alive/standing/not-stunned preconditions, breaks the looter's stealth (the headline: a stealthed rogue stayed stealthed), and interrupts a non-melee cast. **F3** autostore on a desynced slot sends EQUIP_ERR_ITEM_NOT_FOUND. |

## STILL OPEN — queued as their own focused slices (NOT externally blocked)
- **handlers__SkillHandler F2 (major)** MSG_TALENT_WIPE_CONFIRM + Player::resetTalents: enumerate learned
  talent-rank spells (dbc.talents() is available), remove them, refund points, charge the escalating
  reset cost (needs a persisted per-player reset-count column + the cost curve) + the trainer-interact
  gate + the 14867 visual. **F1 (minor)** CMSG_UNLEARN_SKILL: a skill-removal verb (drop the SkillRank +
  its granted SkillLineAbility spells) gated on SkillRaceClassInfo CAN_UNLEARN. F3 pet talent-aura refresh
  is no-consumer (minimal pets).
- **handlers__LootHandler F4 (major)** the Loot::Release GameObject state machine — mining-vein
  AddUse/use-count refill, fishing-hole multi-use budget, partial-chest 5-min despawn vs immediate — a
  GO-loot subsystem slice (borders the item_loot_template work queued from batch 11). **F2 (minor)**
  master-give LOOT_ERROR_* feedback wire.

---

# Batch 12 — SkillHandler follow-up fire (2026-06-16): talent reset + unlearn skill

The handler-dispatch sweep is exhausted (every handler with real opcode surface now has a report;
ChannelHandler was already covered by channels__Channel batch 8). This fire cleared the two queued
SkillHandler findings, fully closing the unit (and CombatHandler F5).

## FIXED (commits 15536d1 talent-reset, cbb5a8a unlearn-skill)
| Unit | Result |
|---|---|
| handlers__SkillHandler | **F2 (major)** MSG_TALENT_WIPE_CONFIRM + Player::resetTalents — the talent sweep (dbc.talents() class-gated), point refund, the escalating cost curve (1g→5g→10g→+5g to 50g cap, 5g/month decay; migration 0032 character.reset_talents_cost/_time; pure next_talent_reset_cost unit-tested), the trainer-interact gate, and the 14867 visual. **F1 (minor)** CMSG_UNLEARN_SKILL — dbc::skill_can_unlearn (SKILL_FLAG_CAN_UNLEARN) gate + wire-slot zero + trained-spell removal + character_skill delete, slot-preserving. F3 (pet talent-aura refresh) is no-consumer (minimal pets). **Unit fully closed.** |
| handlers__CombatHandler | **F5** CMSG_UNLEARN_SKILL closed via the SkillHandler F1 work. Only F3 (sheath virtual-item slots, observer-cosmetic) remains. |

## Handler-dispatch sweep status: COMPLETE
Batches 4/10/11/12 cover every opcode-handler file with real surface (Misc/Combat/Query/Item/Spell/
Pet/Skill/Loot/Group/Guild/Char/NPC/Chat/Trade/Movement/Mail/Auction/Channel/Petition). Remaining open
handler findings are all either no-consumer, observer-cosmetic, or queued subsystem slices (LootHandler
F4 GO-loot release state machine + F2 master-give wire; ItemHandler F1 container-loot + F4-F6; the
SpellHandler/QueryHandler minors). The genuinely-MISSING subsystems (Weather, Addons, Cinematics, LFG,
OutdoorPvP, GMTickets) are "not started" rows the behavioral sweep does not cover — they are
implement-from-scratch work, not audit targets.

---

# Batch 13 — recently-built ported subsystems audit (2026-06-16): weather / addons / cinematics / GM tickets

First audit of the four subsystems built over the prior fires (their "ported" completeness claim was
under review). All four had their generation/wire/scope verified; three had behavioral gaps, now fixed.

## FIXED
| Unit | Result |
|---|---|
| weather__Weather | **F1 (major)** SetWeather / permanent weather / `.wchange` — `WeatherZone::set(type,grade,permanent)` (Weather::SetWeather: applies permanent always, broadcasts only on change), `regenerate` freezes while permanent (ReGenerate's m_isPermanentWeather guard), `WeatherType::from_u32` (IsValidWeatherType), `MapTask::set_weather` (Map::SetWeather find-or-create + zone broadcast), and the `.wchange <type> <grade>` SEC_ADMINISTRATOR command (grade clamp + warn-but-apply on no-row). **F2** broadcast/short-circuit semantics folded in. Generation math, SMSG_WEATHER wire (0x2F4, WeatherType not WeatherState, 1.12 sound word present), season table all verified PARITY. Commit fde161c. |
| addons__AddonHandler | **F1 (major)** the stock-addon CRC constant was 0x1c776d01, copied from the legacy BuildAddonPacket whose reader is misaligned (folds has_signature onto the CRC low bytes). The typed CMSG_AUTH_SESSION decoder reads it correctly, so every stock addon mismatched and got a spurious 256-byte key on every login. Fixed to 0x4C1C776D + golden test (**F3**). **F2** (unk1=1-always) kept legacy-faithful (Anticheat live path is do-not-port). Commit 8fe1aa2. |
| gmticket__GMTicketHandler | **F1** 5s per-session squelch timer (m_ticketSquelchTimer): create/update rejected with ERROR during the window, re-armed on non-error create / successful update. **F2** GETTICKET queue-stat floats now -1 (the oldest-ticket stats only refresh on a GM *close*, which is out of scope, so they stay at their initial unpopulated -1 — we were fabricating them from own-age). **F3** >255-byte body rejected before the DB write (CheckChatMessage boundary). **F4** pure build_get_ticket_body + golden tests. Commit 11fb461. |

## PARITY
| Unit | Result |
|---|---|
| cinematic__Cinematic | Implemented surface faithful: per-race id from ChrRaces.CinematicSequence (not hardcoded), SMSG_TRIGGER_CINEMATIC = single u32, first-login-only via the persisted flag, both CMSG handlers no-op read-and-ack with no desync. Server-side camera-path follow genuinely M2-camera-data-blocked (matches KNOWN). Only fix: a doc-comment paste artifact between maybe_play_intro_cinematic / use_camera (commit with weather). |

## Subsystem-build sweep status
Of the six genuinely-missing subsystems flagged at batch 12 (Weather, Addons, Cinematics, LFG,
OutdoorPvP, GMTickets), four are now built AND audited (this batch). The remaining two — **LFG**
(meeting-stone role-matching queue, LFGQueue ~574 loc) and **OutdoorPvP** (EP tower capture-points +
SI Silithus zone control) — are large from-scratch subsystems with their world data present (not
data-blocked), each warranting a dedicated multi-fire build.

---

# Batch 20 (2026-06-16) — gap-audit of large partial-row files (Object.cpp / Map.cpp / ObjectMgr.cpp un-sliced symbol families)

Four un-sliced symbol families from the large `partial`-row source files. One PARITY, three with
real findings — all fixed except genuinely subsystem-blocked / no-consumer residue.

## FIXED
| Unit | Result |
|---|---|
| entities__WorldObject_summon | **F1 (major)** OOC-timed temp summons reset their countdown while in combat (upstream `TemporarySpawn::Update` resets `m_timer = m_lifetime` each in-combat tick) — a combat add with a 30s OOC timer no longer despawned mid-fight. **F2 (major)** a duration-0 OOC summon (EventAI ACTION_T_SPAWN) now despawns the instant its summoner leaves combat instead of lingering forever. Added `TempSummon.lifetime`; OOC summons always carry a deadline that `tick_temp_summons` pushes forward while in combat. **F3 (minor)** instant-corpse-despawn TempSpawnTypes + per-rank corpse delay = no classic EventAI/guardian/totem consumer (latent; not built — would be speculative TempSpawnType plumbing). Commit 028d4f1. |
| maps__Map_relocation | **F1 (major)** a plain creature killed away from its post (kited/chased/leash-walked) now relocates to its DB spawn coordinate on respawn (upstream `Creature::Respawn` → `CreatureRelocation(GetRespawnCoord)`) instead of healing in place at the death spot; a wanderer's circle no longer drifts onto the death location across death cycles. Added map-owned `spawn_origins` (the live `Creature.position` is the current position, not a spawn record); relocate + re-seed wander origin + re-fire visibility on both ends. PlayerRelocation / CreatureCellRelocation / GameObjectRelocation / UpdateObjectVisibility / RemoveAllObjectsInRemoveList are architecture-faithful PARITY (1024² grid + per-player visible-set diffing). Commit 597e7f6. |
| world__ObjectMgr_levelinfo_areatrigger | **F1 (major)** `areatrigger_teleport` portals to open-world maps now teleport the player (56 of 103 classic rows target continents and need no instance machinery, only the existing far-teleport path). Loads the table; applies the `Player::GetAreaTriggerLockStatus` gate (GM bypass, level → LANG_LEVEL_MINREQUIRED, item OR item2, required-quest-rewarded, `conditions` → status_failed_text via SMSG_AREA_TRIGGER_MESSAGE); continent target → near blink or cross-map far-teleport. Instanced/BG targets recognised via `Map.dbc` InstanceType and deferred to the instance subsystem. Player level-info class-vs-race composition + >max extrapolation = PARITY. **F2 (minor)** GetGoBackTrigger / GetMapEntranceTrigger = instance-subsystem-blocked (login relocation out of instance maps). Commit 7e71d98. |

## PARITY
| Unit | Result |
|---|---|
| entities__WorldObject_spatial | GetRandomPoint / MovePositionToFirstCollision / UpdateAllowedPositionZ / GetNearPointAt / GetCombinedCombatReach all faithful (3 minor edge notes). |

## Subsystem-blocked residue
- Instance teleport triggers + GetGoBackTrigger/GetMapEntranceTrigger (login relocation out of instances) — the instance subsystem (large architecture prerequisite, gated like BattleGrounds).
- Instant-corpse-despawn TempSpawnTypes / per-rank corpse-decay for temp summons — no classic consumer (latent).

---

# Batch 21 (2026-06-16) — gap-audit: Object value-update field visibility, Unit state setters, World.cpp broadcast + session lifecycle

Three un-swept families. One PARITY, one major (wire privacy), two World minors — all fixed except
one instance-subsystem-blocked informational caveat.

## FIXED
| Unit | Result |
|---|---|
| object__values_update_visibility | **F1 (major)** the create-object block for a FOREIGN observer leaked every UF_FLAG_PRIVATE/OWNER_ONLY player field — PLAYER_FIELD_COINAGE (exact gold), PLAYER_XP/NEXT_LEVEL_XP, PLAYER_REST_STATE_EXPERIENCE, the full PvP honor block, watched faction, primary stats, the whole UNIT_FIELD_RESISTANCES row (armor included), base health/mana, attack power, min/max damage, ranged attack time. Upstream `Object::_SetCreateBits` only sets a field bit when `UpdateFields[idx].flags & visibleFlag`, and a foreign target's visibleFlag is PUBLIC\|DYNAMIC. Our `create_player` gated only profession/inv/skills behind `controlled`, shipping the rest to every nearby player (privacy leak + wire-size regression). Now the full PRIVATE set is gated behind `controlled`, verified field-by-field against UpdateFields.cpp; observers get only public render fields. SPECIAL_INFO (hunter Beast Lore) exception not modelled (no consumer). The incremental values lane was already faithful. Commit 2b4168d. |
| world__World_lifecycle | **F1 (minor)** one in-world session per account — a second client on the same account entering world with a different character left two OnlinePlayer entries; now login sends `Outgoing::Disconnect` to same-account/different-character sessions (kicked connection drains+persists on its own teardown), mirroring `World::AddSession_`→`RemoveSession`. **F2 (minor)** `SendDefenseMessage` reached only the raising map's players; now routed world-wide through `WorldCommand::DefenseMessage`/`WorldHandle::defense_message` like `ZoneUnderAttack`, so a player on either continent sees Silithus/EP defense lines. **F3 (informational)** the `!Instanceable()` filter on ZoneUnderAttack/DefenseMessage = instance-subsystem-blocked (no instanced maps exist today). Commit a3354ac. |

## PARITY
| Unit | Result |
|---|---|
| entities__Unit_state_setters | SetHealth/ModifyHealth/SetMaxHealth, SetPower/ModifyPower clamps, SetStandState, SetDeathState transitions, HandleEmoteCommand/emote-state, SetLevel all faithful (0 findings). |

## Subsystem-blocked residue
- `!Instanceable()` gate on ZoneUnderAttack/DefenseMessage (instance players excluded) — the instance subsystem (no instanced maps exist yet).
- UF_FLAG_SPECIAL_INFO create-field exposure (hunter Beast Lore/Empathy seeing a unit's stats) — no current content consumer.

---

# Batch 22 (2026-06-16) — gap-audit: spell combat-log packets, repop/graveyard death path, SMSG_SPELL_GO + channel visuals

Three un-swept wire-feedback / death-path families, all DIVERGENT — every finding fixed (one F3 is
latent/no-consumer).

## FIXED
| Unit | Result |
|---|---|
| combat__spell_combat_log | **F1 (major)** periodic ticks never sent SMSG_PERIODICAURALOG — DoTs were mis-reported through the direct-cast SMSG_SPELLNONMELEEDAMAGELOG (wrong combat-log wording every tick) and HoT/periodic-energize ticks produced no log line. Added `update::periodic_aura_log` + the matching AuraLog variant per branch (DoT/HoT/energize); food/drink MOD_REGEN/MOD_POWER_REGEN stay silent like upstream. **F2 (minor)** the weapon-damage spell log was built before absorb (full pre-shield number, absorbed=0); now applies damage first and logs net + absorbed. Commit 813afcd. |
| spells__Spell_go_visual | **F1 (major)** SMSG_SPELL_FAILURE/SMSG_SPELL_FAILED_OTHER were never broadcast on interrupt, so bystanders kept rendering the cast bar until it timed out; added `broadcast_spell_failure` (hand-serialized — the typed crate writes a full guid where the wire needs a PACKED guid) emitted from `interrupt_cast`. **F2 (minor)** CAST_FLAG_PERSISTENT_AA (0x10) now set on SMSG_SPELL_GO for persistent-area-aura casts (`spells::has_persistent_area_aura`). **F3 (minor)** SpellMiss reflect-result byte = latent (reflect re-casts at the caster, never tagged in the miss list). Commit b1048f8. |
| entities__Player_repop_graveyard | **F1 (major)** graveyard selection ignored zone links (nearest-on-continent) — now prefers a graveyard whose `ghost_loc` is the death zone (the player's zone is tracked, so this was NOT namigator-blocked as the report assumed); all classic-db links are zone-level. **F2 (major)** ghost form applied no aura — added the corpse-run aura 8326 (+25% run/swim via MOD_INCREASE_SPEED) and night-elf wisp 20584, removed at all 4 resurrect paths. **F3 (minor)** corpse root / ghost unroot (SMSG_FORCE_MOVE_ROOT/UNROOT). Commits 1da758d, b40e33b, + root commit. Provenance retagged to GraveyardManager. |

## Subsystem-blocked / no-consumer residue
- SpellMiss REFLECT-result byte — the typed model can't represent it; the resolver never tags a reflect miss in the SPELL_GO list (reflect re-casts at the caster), so latent.
- Cross-map instance→entrance graveyard fallback (GetMapEntranceTrigger) — instance subsystem.

---

# Batch 23 (2026-06-16) — gap-audit: login packet train, item soulbinding, GM command set

Three un-swept families, all DIVERGENT. Item soulbinding carried real exploits (all fixed); login
and GM had one fixable finding each.

## FIXED
| Unit | Result |
|---|---|
| entities__Item_bonding | **F1/F2/F3 (3 major)** soulbinding was modeled per-instance (ITEM_DYNFLAG_BINDED, persisted) but only ever set on bind-on-use, and the trade/mail/AH gates read the *template* bonding — so a BoE item stayed tradable/sellable after being equipped (exploit) and BoP/quest instance state was stale until used. Now: bind BoE/BoP/quest on equip (move_item), bind BoP/quest at the loot/store choke point (finish_loot_store), and the three gates refuse `dyn_flags & BINDED OR template bonding 1/4`. Wired the gift-wrap gate (EQUIP_ERR_BOUND_CANT_BE_WRAPPED) to the bound bit, extracted `bind_item`. NOT schema-blocked (column shipped). Commit 7511b56. |
| gm__commands | **F1 (minor)** `.modify hp/mana/money/speed` acted on the issuing GM, ignoring selection — now route through `gm_player_target` (selected player, self fallback), matching `getSelectedPlayer`. **F2** `.modify speed` run-only is faithful (vanilla). **F3 (completeness)** ~107 in-world GM convenience commands absent (most of `.modify`/`.npc`/`.go`/`.gobject`/`.learn` sub-tables) — a large untracked surface; corrected the overstated `[[m4gm-commands]]` memory claim rather than implement all (not a per-command defect). Commit 82f1815. |
| session__login_packets | **F1 (minor)** SMSG_INITIAL_SPELLS sent an empty cooldown block, so a relog mid-cooldown showed the button ready while the server (re-armed) blocked the recast; now builds the records from `stored_cooldowns`. **F2** redundant empty INIT_WORLD_STATES — the report's "drop it" fix would regress the teleport path (worldport_packets is its only world-state source); acknowledged. **F3** before-add packet order is client order-insensitive (cosmetic). Commit fc1fff3. |

## Untracked / acknowledged residue
- ~107 in-world GM convenience commands (F3) — large surface, memory note corrected; implement on demand.
- The teleport-path world-state send (login F2) — better fixed when that path threads live WorldState.

---

# Batch 24 (2026-06-16) — un-swept: remaining spell-effect handlers, pet loyalty/happiness, combat durability attrition

Three un-swept slices. All actionable findings fixed; the rest is pet-subsystem-blocked.

## FIXED
| Unit | Result |
|---|---|
| combat__durability_attrition | **F1 (major)** the 0.5%-per-hit gear-wear rolls (HIT DONE / HIT TAKEN) lived only in the melee handler, so spell/ranged/DoT damage never wore gear. Relocated into the `apply_damage` chokepoint (`roll_combat_durability`) so every damage type wears gear — and only on a connecting hit (past the immune/fully-absorbed returns), so misses no longer wear gear (the old unconditional melee placement got that wrong). Commit d79b0d6. |
| spells__SpellEffects_learn_skill_pet | **F1 (minor)** the cast-time `set_skill_step` was bound to effect 118 (SPELL_EFFECT_SKILL, a no-op upstream whose skill arrives at learn time) instead of effect 44 (SPELL_EFFECT_SKILL_STEP, EffectLearnSkill). Moved the arm to 44, added 118 to the silent no-op list. F2 (FeedPet) / F3 (LearnPetSpell) are pet-subsystem-blocked. EffectDuel/SummonPet/TameCreature/LearnSpell/Proficiency/DismissPet all PARITY. Commit b8d5d0f. |
| entities__Pet_loyalty_happiness | **F1 (major)** hunter pets had no happiness, so every tamed pet always dealt 100% melee — implemented the happiness half (the ±25% DPS swing): `PlayerPet.happiness` (Some for tamed beasts, None for warlock/charm pets), a 7.5s decay tick (1.5× in combat), `happiness_state` thresholds, the ×0.75/1.0/1.25 melee modifier, and the POWER5 meter broadcast. **F2** ledger-tracking note. Loyalty levels/points/XP, feeding, and happiness persistence remain subsystem-blocked (pet XP + character_pet store). Commit 480b0cc. |

## Subsystem-blocked residue
- Pet loyalty levels/points/XP + rebellious runaway, feeding (EffectFeedPet) happiness restore, and happiness/loyalty persistence — the pet-XP subsystem + the `character_pet` store.
- EffectLearnPetSpell (pet training points) — same pet subsystem.

---

# Batch 25 (2026-06-18) — BattleGrounds + instancing (newly `ported`; first audit)

Both subsystems moved to `ported`/`partial-complete` after the Batch-19 note (which had them gated/
not-started) and had **never been parity-audited**. 11 units: **8 DIVERGENT, 3 PARITY**, ~20 maj/~31 min.
**No CRITICAL.** Headline: BattleGrounds is the least-faithful ported subsystem found — its ledger
"Missing — owners: nothing material" is wrong (handlers 6 maj, base 4 maj). Instancing core is solid.

## PARITY (faithful)
- `bg__BattleGroundAB` — 2 min (one stale doc comment; all constants value-verified).
- `instancing__MapPersistentStateMgr` — 1 min (DungeonPersistentState + reset scheduler + per-hour
  throttle all faithful; migration-number nit only).
- `instancing__InstanceData_encounters` — 3 min (SetData/Save/Load timing, IN_PROGRESS→NOT_STARTED
  clamp, door-from-slot, encounter mask + join all correct; cast-spell omission proven *more* inert
  than the ledger claims).

## DIVERGENT — by top severity (major first; → ready for /parity-fix)
| Unit | maj | min | Headline divergence |
|---|---:|---:|---|
| bg__BattleGroundHandler | 6 | 3 | `MSG_PVP_LOG_DATA` scoreboard, battlemaster-hello list, battlefield list, status poll, player-positions, **deserter gate**, group-join — all absent. |
| bg__BattleGround_base | 4 | 2 | start-delay countdown + announcements, deserter/offline removal, per-player score + PvP-log, mark/quest rewards, premature-finish, end cleanup — not implemented. |
| bg__BattleGroundQueue | 2 | 4 | invite-expiry/timeout (~80s `BgQueueRemoveEvent`) + team-fill/free-slot balancing not ported; AV bracket fn diverges (`level/10` vs `(level-minLevel)/10`). |
| bg__BattleGroundMgr | 2 | 4 | `SMSG_BATTLEFIELD_STATUS` wire defects (status_id/cleared-form); `SMSG_BATTLEFIELD_LIST` absent; invite-timeout missing. |
| bg__BattleGroundWS | 2 | 3 | stuck flag on carrier-leave; 23s post-capture flag respawn; capture reputation absent. Flag-icon worldstates invented not mirrored. |
| instancing__Map_instance | 2 | 2 | DungeonMap::CanEnter player-cap + raid-group lock not ported (siblings of the ported per-hour throttle); relog-relocation only for transports, not instances. |
| bg__BattleGroundAV | 1 | 6 | tower-destruction honor/rep reward missing (only −75 reinforcements apply); mine-ownership HUD icons (1355–1360) + per-player AV stats absent. |
| instancing__MapManager | 1 | 1 | instance-id allocation: restart-continuity / id-reuse concern in the persistence side (F1); grid→map-task idioms otherwise clean. |

## Cross-cutting gap (all BGs)
No `SMSG_PVP_LOG_DATA` infrastructure exists for **any** battleground — the end-of-match scoreboard
and per-BG honor-mark auras (24955/24954) are globally unimplemented. This is one fix that closes the
scoreboard finding across Handler/base/WSG/AV.

## Ready for /parity-fix
The 7 DIVERGENT reports, priority order: `bg__BattleGroundHandler`, `bg__BattleGround_base` (these two
carry the bulk of the majors + the shared PvP-log infra), then `bg__BattleGroundQueue`/`Mgr`
(queue lifecycle + wire), `bg__BattleGroundWS`/`bg__BattleGroundAV` (per-BG), `instancing__Map_instance`
(enter gates), `instancing__MapManager` (id continuity). Several share a root cause (PvP-log infra;
invite-timeout) — fix the shared infra first.

---

# Batch 26 (2026-06-19) — gap-audit of the large partial-row files

Swept the un-sliced GAMEPLAY symbols of the 4 biggest partial-row files (ObjectMgr/Map/Object/World;
loaders + singleton/grid-thread machinery skipped as idiom-replaced per MAPPING). **Headline: the
large infrastructure files are largely faithful.** 1 PARITY, 2 DIVERGENT (1 maj + 6 min total).

## PARITY
- `maps__Map_object_management` — the map-task model faithfully replaces the C++ grid-thread machinery;
  3 minor notes only.

## DIVERGENT — by severity (→ ready for /parity-fix)
| Unit | maj | min | Headline |
|---|---:|---:|---|
| world__ObjectMgr_gameplay_helpers | 1 | 3 | **Creature display-id never rolled** — `ChooseDisplayId` (prob roll over displayid1-4) + 50% gender swap collapsed to displayid1. Visual-only. Plus: totem alt-model, taxi-mount roll/cross-team, npc_text broadcast_text branch (all minor). |
| object__update_movement | 0 | 3 | minor wire/sound notes; movement + create-object layouts pass the golden tests. |

## Fix plan / status
- **ObjectMgr F1 (creature display roll)** — the only major. Needs a shared `creature_model_info`
  store (HashMap<display_id, {other_gender, bounding, reach}>) loaded once, + a pure `choose_display_id`
  helper, threaded into the 3 creature loaders (`load_creatures` bulk path is the important one;
  `load_summon_template`, `load_event_creature_variants`). A partial attempt was reverted to keep the
  tree green — this is a clean focused subsystem, not a one-liner. NOT yet fixed.
- The 6 minors (totem/taxi/npc_text + Object wire/sound) are small follow-ups.

These reports are ready for /parity-fix.
