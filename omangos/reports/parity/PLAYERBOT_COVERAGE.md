---
title: Playerbot capability-parity coverage — C++ PlayerBots vs the Rust port
date: 2026-06-26
oracle: <upstream>/src/modules/PlayerBots (C++ CMaNGOS playerbots "PlayerBots"; origin cmangos/playerbots, merged cmangos:master)
port: crates/playerbot (~98k LOC), crates/playerbot-world (~10k), crates/playerbot-host (~9k)
method: 6 read-only capability-parity agents (movement / combat / non-combat / quest+travel /
        group+social / factory+mgmt), each mapping C++ BEHAVIOURS to the Rust BDI+GOAP+BT+strategy
        equivalents (NOT by symbol name — the port is a deliberate re-architecture). Dispatcher
        spot-verified the headline claims in code.
per_slice_reports: PLAYERBOT_COVERAGE_{movement,combat,noncombat,quest_travel,group_social,factory_mgmt}.md
---

# Playerbot parity coverage — synthesis

This is a **capability/behaviour** parity check ("faithful = functional, not literal"): the Rust port
re-architects PlayerBots' strategy/trigger/value/action class tree into a behaviour-tree engine (`engine/bt.rs`,
a single ~319-variant `Bt<W>` enum assembled per FSM state) + BDI desires/intentions + a GOAP planner +
`strategies/` + per-class rotation modules. So coverage is judged by whether the BEHAVIOUR exists, not
whether a C++ class name has a twin.

## Headline verdict

**The port is broad and behaviourally faithful.** Across ~220 enumerated behaviours the six slices
returned **~190 COVERED, ~40 PARTIAL, ~27 GAP, ~18 DIFFERENT-BY-DESIGN**. Movement (the priority) and
combat are the strongest slices; the `encounters/` boss-mechanic FSMs and the chat-command surface both
*exceed* the C++ oracle. No slice is structurally absent.

### The dominant gap shape: **"capability built but never wired"**

The single most common — and most actionable — finding across every slice is a capability that **exists
in code and passes its unit tests, but no active behaviour tree / consumer ever reaches it.** These are
*wiring* fixes, not new features. Confirmed instances (each verified in code by the dispatcher):

| Capability | Built at | Why it's dark | Slice |
|---|---|---|---|
| In-combat **racials** (Blood Fury, Berserking, War Stomp, WotF, Stoneform…) | `strategies/racials.rs::build()` | no active tree calls `build()`; `UseRacial` leaf only in defs+tests | combat |
| On-use **trinkets** | `Bt::UseTrinket(slot)` + `use_trinket` FFI | no tree references `UseTrinket` outside defs+tests | combat |
| Generic **ReturnStrategy** (walk back to anchor after being chased off) | `StrategyFlags::RETURN` (bit 14, default-on, parses) | no consumer node; only Guard/Pull returns exist | movement |
| Autonomous **travel-to-quest/gather** | `travel/planner.rs` + `travel/destination.rs` | `const QUESTING_BEHAVIOR_IMPLEMENTED = false` gates the whole quest/gather/explore/trainer/AH/mail purpose set off | quest/travel |
| Player-driven **guild management** (promote/demote/kick/invite on command) | `commands/parser.rs` → `BotCommand::GuildCommand` | `commands.rs` arm silently no-ops them ("Silently accept") | group |

Root cause partly identified by the combat + movement agents: the `strategies/<name>.rs::build()`
functions (pull/ranged/cc/close/behind/racials/stay…) are largely **uncalled duplicates** of the live
`combat/reactive.rs` subtrees — harmless where reactive.rs covers the same ground, but the cause of the
racials / ReturnStrategy darkness where it doesn't.

## Per-slice results (priority order)

### 1. Movement & locomotion — STRONG (priority #1)  [report: PLAYERBOT_COVERAGE_movement.md]
19 COVERED / 5 PARTIAL / 2 GAP. All 11 PlayerBots formations are a faithful, unit-tested port
(`bot/formation.rs`, incl. the DPS-center/healer-center/tank-alternating roster ordering); the flee chain
(`ShouldFlee→FleeToSafe→move_to_safe`), kite, runaway, ranged-distance, behind/flank, AoE-spread,
hazard-egress, corpse-run, facing, and avoid-mobs are all genuinely implemented.
- **GAP** generic `ReturnStrategy` unwired (above).
- **PARTIAL** the flee solver (`world-core::bot_flee_position`) is a 12-sample nav scorer (max summed
  distance to LoS-filtered hostiles) — behaviourally adequate, but drops PlayerBots `FleeManager`'s keep-target-
  in-LoS constraint + explicit enemy-arc rejection.
- By design (not regressions): unstuck "teleport-home" tier replaced by a 12 s anti-deadlock watchdog;
  `JumpAction` terrain-shortcut replaced by nav routing; dead-follow / flee-with-pet are minor nuances.

### 2. Combat engine & class rotations — STRONG (priority)  [report: PLAYERBOT_COVERAGE_combat.md]
33 COVERED / 3 PARTIAL / 2 GAP. Targeting (current/dps/cc/least-hp/tank/healer/snare/RTI), threat
shedding, pull, melee/ranged, per-class interrupt/dispel/CC tables, defensive CDs, AoE gates, and
stance/seal/aspect/totem/form upkeep are all real (verified `tick_*`, not just enum names). **Per-class:
Warrior/Paladin/Rogue/Priest/Shaman/Warlock(Aff,Destro)/Druid/Mage(Frost,Fire) complete.** Thin: Mage
Arcane delegates to Frost; Warlock Demonology lacks a pet-burst identity; Hunter sting *selection*
(`prefs.sting`) is never read (rotations hardcode Serpent).
- **GAP** in-combat racials + on-use trinkets unwired (above).
- DeathKnight is `#[cfg(wotlk)]`-gated → correctly no-op in the 1.12.1 target.

### 3. Non-combat core — DECISION-BRAINS STRONG, TRIGGERS THIN  [report: PLAYERBOT_COVERAGE_noncombat.md]
30 COVERED / 14 PARTIAL / 9 GAP. The decision brains are high fidelity: `item_usage.rs` (the
`ItemUsageValue` port), the loot-roll classifier, the spirit-healer matrix, and buff maintenance. Gaps
cluster in **un-ported use-item actions** (confirmed by spot-check): no **healthstone** quaff, no
**bandage/first-aid** use, no **sharpening-stone/weapon-oil** imbue, no **skinning** of a skinnable
corpse, no **self-resurrect** node (soulstone/ankh/reincarnation — the `self res` setting exists, no BT
node consumes it). AH **post+bid** are fully implemented but unreached.
- ⚠ **CONFIDENCE NOTE:** this slice's *force-item-usage / per-bot loot-policy "not wired"* claims did
  **not** survive dispatcher spot-check — `classify_force` *is* consulted in `Calculate` (a deliberate
  no-op only for masterless bots), and the claimed `tick_loot`/`LootStrategy::all()` site wasn't located.
  Treat this slice's wiring claims as **needs targeted re-verification**; the use-item gaps above hold.
- Correctly absent: guild bank (TBC+ `#ifndef MANGOSBOT_ZERO`).

### 4. Questing / travel / RPG — CORE LOOP FAITHFUL, AUTONOMOUS ROUTING GATED  [report: PLAYERBOT_COVERAGE_quest_travel.md]
33 COVERED / 6 PARTIAL / 7 GAP. The quest/grind/gather/RPG *core loop* is faithful and complete; bots
quest and gather **opportunistically where they already are**.
- **GAP (headline)** the autonomous travel planner is gated off (`QUESTING_BEHAVIOR_IMPLEMENTED=false`),
  so bots do **not** route across a zone to a quest hub / quest-mob / ore-herb field — GRIND is the
  discretionary fallback. The full purpose set (quest giver/objective/taker, trainer, gather, explore,
  boss, AH, mail) is defined in `destination.rs` but undriven.
- **GAP/by-design** the ~3500-line `TravelNode` A* cross-zone graph is unported — `travel/graph.rs` is a
  same-map distance check; cross-continent travel + taxi/boat work via the World seam, but there's no
  multi-hop node routing.
- Smaller GAPs: quest **sharing** (placeholder id `share_quest(0)`, wired into no subtree), explore-travel,
  initiate-duel, set-home-bind at innkeeper, autonomous check/send mail.

### 5. Group / social / chat / commands — STRONG  [report: PLAYERBOT_COVERAGE_group_social.md]
31 COVERED / 6 PARTIAL / 4 GAP. Everything structural is present; the command surface *exceeds* PlayerBots (a
`PB:v1:` addon protocol + `@`-selector targeting with no oracle twin). Petition/tabard/guild-share
lifecycle, duel-accept gating, and BG/LFG queue-fill are deep and faithful.
- **GAP** player-driven guild management commands no-op (above; bots *auto*-invite, but a master can't
  command promote/demote/kick); `who`-query of other players absent; bot-*initiated* duels not ported;
  no cast-failed report.
- By design: the TCP `PlayerbotCommandServer` is re-homed as the gRPC admin plane.

### 6. Factory / random population / login / infra — STRONG  [report: PLAYERBOT_COVERAGE_factory_mgmt.md]
17 COVERED / 5 PARTIAL / 3 GAP / 1 DO-NOT-PORT. Character factory (gear/talents/spells/skills/profs/
reputation/ammo/mounts/pets), item rating (`itempool/`), AiFactory strategy assembly, Talentspec, random
account/char creation, login criteria/capacity gates, LOD throttling, PID activity scaling, BG/LFG
auto-queue, and AH mirror are all covered.
- **GAP** `AddRandomBots` population **top-up** — the tick cycles existing owned bots but (the agent
  reports) never spawns up to the configured roster size, so the roster stays static. *[Dispatcher note:
  an `ensure_bot_count`/min-max-roster path exists in `update_loop.rs`; confirm whether it actually
  spawns before treating as a hard gap.]*
- **GAP** `PlayerbotDbStore` named-preset persistence (only 4 hardcoded profiles); event-triggered
  loot/kill broadcast lines (the suggest-line broadcasts *are* ported).
- DO-NOT-PORT: `PlayerbotLLMInterface` (LLM chat).

## Honesty / confidence

- **High confidence** (dispatcher-verified in code): the five "built-but-not-wired" rows; the
  movement, combat, quest/travel-planner, and group/guild findings.
- **Needs re-verification** before any action: the **non-combat force/loot-policy wiring** claims (spot-
  check contradicted them) and the **AddRandomBots** hard-gap (an `ensure_bot_count` path exists).
- This is a *coverage* (presence) pass, not a behavioural-correctness pass — none of it is live-bot
  validated. Some "gaps" are **Phase-gated by design** (the port's roadmap explicitly stages questing-
  travel, login top-up, AH, inn caches), so a gap here is "not yet wired," not necessarily "wrong."

## Oracle status

The C++ oracle is `cmangos/playerbots` at `<upstream>/src/modules/PlayerBots`; the Rust port is
in-tree under `crates/playerbot*`. Re-baseline this historical coverage report before using its
counts as current PlayerBots parity evidence.
