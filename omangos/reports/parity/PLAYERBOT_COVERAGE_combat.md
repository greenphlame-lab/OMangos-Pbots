# Playerbot Capability-Parity — Combat Engine, Targeting & Class Rotations

Coverage check of the OMaNGOS Rust playerbot port (`crates/playerbot/src`) against the
C++ CMaNGOS playerbots ("PlayerBots", `<upstream>/src/modules/PlayerBots/playerbot`). Behaviour presence
analysis, not a symbol audit. The Rust port is a BT (behaviour-tree) + BDI + GOAP
re-architecture: PlayerBots *strategies/triggers/actions/values* are folded into a single
`Bt<W>` enum (319 leaf/combinator variants in `engine/bt.rs`) assembled per-FSM-state
in `bot/init.rs`. Class rotations live in `classes/<class>/<spec>.rs`; reactive combat
wrappers in `combat/reactive.rs`; boss tactics in `encounters/`.

## Headline counts

| Status | Count |
| --- | --- |
| COVERED | 33 |
| PARTIAL | 3 |
| GAP | 2 |
| DIFFERENT-BY-DESIGN | 4 |

**Genuine gaps:** in-combat **racials** unwired; in-combat **on-use trinket** unwired.
**Partials:** hunter sting *selection* (configurable but rotations hardcode Serpent);
conserve-mana only gates self-buffs (not offensive mana-floor); warlock Demonology
rotation has no pet-burst identity. Everything else — target selection, threat, pull,
melee/ranged engagement, interrupt/kick, CC, dispel, defensive CDs, AoE, stance/
seal/aspect/totem/form upkeep, pet management, boss-mechanic reaction — is present and
faithful. Boss tactics far *exceed* the oracle.

## Behaviour table

| C++ behaviour | C++ source | Rust equivalent | Status | Notes |
| --- | --- | --- | --- | --- |
| Current target tracking | `CurrentTargetValue` | `current_target()`, `EngageTarget`, `StickToTarget` | COVERED | snapshot-backed |
| DPS assist / focus-fire | `DpsAssistStrategy`, `DpsTargetValue` | `targeting_subtree` → `AttackLeastHp` (`tick_attack_least_hp`) | COVERED | DPS_ASSIST flag picks lowest-HP attacker |
| Tank assist | `TankAssistStrategy`, `TankTargetValue` | `HasTankFocusTarget`, `AttackRtiPriority` tank arm, `TankPickupAdds` | COVERED | tank co-op/taunt in `tick_tank_pickup` |
| Assist leader | `FollowMasterStrategy` assist | `AssistLeader` (`tick_assist_leader`) | COVERED | mirrors leader target |
| Least-HP target | `LeastHpTargetValue` | `AttackLeastHp` | COVERED | |
| Enemy-healer interrupt target | `EnemyHealerTargetValue` | `InterruptEnemyHealer` (`tick_interrupt_enemy_healer`) | COVERED | runs above plain kick |
| CC target / current-CC target | `CcTargetValue`, `CurrentCcTargetValue` | `AutoCc`, `CcCastOnRti`, `CcCastOnNearest`, `RtiCcTargetSelect` | COVERED | gated AttackerCount ≥2 |
| Snare target | `SnareTargetValue` | `SnareFleeingTarget` (`tick_snare_fleeing_target`) | COVERED | per-class snare spell |
| RTI / focus / protect target | `FocusTargetStrategy`, `MarkRtiStrategy` | `FocusAttack`, `AttackRtiPriority`, `Mark*Rti*`, `ProtectAttacker` | COVERED | canonical kill order |
| Attackers / attacker-count | `AttackersValue`, `AttackerCountValues` | `HasAttackers`, `Resource::AttackerCount`/`NearbyCount` | COVERED | |
| Threat / pulling-aggro shed | `ThreatStrategy`, `ThreatValues` | `PullingAggro`, `ThreatDump`, `HighThreat`, `threat_subtree` | COVERED | `tick_threat_dump`, `engine/threat_log.rs` |
| Pull | `PullStrategy`, `PullActions` | `combat::pull`, `pull_phase_subtree`, `Bt::Pull`, `commands::begin_pull` | COVERED | class pull actions, `pull back` return, `PullMultiplier` suppression |
| Melee combat / close | `MeleeCombatStrategy` | `close_subtree`/`CloseToTarget`, `behind_subtree`/`MoveBehind` | COVERED | |
| Ranged combat / maintain range | `RangedCombatStrategy`, `RangeAction` | `ranged_subtree`, `MaintainRange`/`MaintainRangeBand`, `KiteFromTarget` | COVERED | deliberately no cast-cancelling kite |
| Reaction / aggressive-defensive | `ReactionStrategy` | `ReactivityIs`, `ShouldEngage`, `Reactivity` setting | COVERED | |
| Interrupt / kick | `triggers` interrupt, generic spell | `interrupt_subtree`, `class_interrupt_spells` (Kick/Bash+Pummel/Counterspell/HoJ/Bash/WindShear/Mind Freeze/Silencing Shot) | COVERED | per-class table |
| Dispel / cure / cleanse | `CureTriggers`, RemoveAura | `dispel_subtree`/`DispelParty` (`tick_dispel`, per-type masks) | COVERED | Priest/Pala/Druid/Mage/Shaman |
| Resurrect | generic | `resurrect_subtree`/`ResurrectParty` | COVERED | |
| Defensive emergency CDs | `HealthTriggers`, class actions | per-spec: Ice Block, Divine Shield, Shield Wall/Last Stand, Vanish/Evasion, Frenzied Regen, Barkskin, Feign Death, `UseEmergencyPotion` | COVERED | |
| Flee | `FleeStrategy`, `RunawayStrategy` | `flee_subtree`/`ShouldFlee`/`FleeToSafe` | COVERED | only thing allowed to break own cast |
| Wait-for-attack | `WaitForAttackAction` | `wait_for_attack_subtree`/`WaitForAttack` | COVERED | |
| Pre-heal on pull | heal triggers | `preheal_subtree`/`PreHeal`, `HealLowest`/`HealInjuredParty` | COVERED | overheal interrupt via `HealInterrupt` |
| Heal target selection | `PartyMemberToHeal`, AoE heal values | `combat/targeting.rs` `find_heal_target` (tank-prio, claim-table, pet) | COVERED | multi-healer de-dup |
| AoE rotation | per-class aoe strategies | `CastAoEOnTarget` + `AoeClusterCount`/`NearbyCount` gates (Blizzard, Volley, Rain of Fire, Hurricane, Consecration, Cleave, Thunder Clap, Chain Lightning, Blade Flurry) | COVERED | |
| Stance / seal / aspect / form / totem upkeep | class strategies | stance swaps in rotations; `prefs.rs` ticks (paladin aura/blessing, hunter aspect, shaman totems/imbues, warlock curse, warrior forced stance) | COVERED | config-driven |
| Pet management | hunter/warlock pet actions | `world/pet.rs`: `SummonPet`/`RevivePet`/`MendPet`/`FeedPet`/`PetUnhappy`; `PetAttack` in init B.1b | COVERED | summon/revive/happiness all wired |
| Boost burst cooldowns | `boost` strategies | `super::boost()` per class (Recklessness/Death Wish, Adrenaline Rush/Blade Flurry/Cold Blood, Bestial Wrath, etc.) | COVERED | BOOST flag, off-GCD |
| Boss-mechanic reaction | `*DungeonStrategies`, `BattleGroundTactics` | `encounters/` per-boss FSMs (MC, BWL, AQ20, AQ40, Naxx, ZG, BG) + `EncounterOverride` | COVERED | **exceeds oracle** (oracle has only Kara/MC/Naxx/Onyxia dungeon multipliers) |
| Stealth opener | rogue stealthed strategy | `rogue.rs` `stealth_approach` (Stealth → Garrote) | COVERED | Garrote opener; no Sap/Cheap-Shot CC opener |
| Conserve mana | `ConserveManaStrategy` | `conserve_mana_suppresses_self_buff` (CONSERVE_MANA flag) | PARTIAL | gates self-buffs only; offensive mana-floor handled ad-hoc by rotation gates (Life Tap/Evocation/Mana Gem) |
| Hunter sting selection | sting triggers (Viper on mana-users) | `HunterSting` pref (Serpent/Viper/Scorpid) settable via `co` cmd | PARTIAL | rotations hardcode `SERPENT_STING`; `prefs.sting` is never read — no auto Viper-on-mana |
| Warlock pet/demon burst | DemonologyStrategy | `warlock/demonology.rs` | PARTIAL | rotation ≈ affliction; no demon-specific burst identity (pet still summoned/controlled via `world/pet.rs`) |
| In-combat racials | `RacialsStrategy`, `UseRacial` | `strategies/racials.rs::build` (Blood Fury/Berserking/War Stomp/WotF/Stoneform…) | **GAP** | leaf exists but `build()` has **no caller**; not wired into any active tree. RACIALS is default-on but inert in combat. (Forsaken `Cannibalize` is wired separately, OOC.) |
| On-use trinket in combat | `UseTrinketAction` | `Bt::UseTrinket(slot)` + `use_trinket` FFI | **GAP** | leaf + FFI exist, exercised only in tests; **no caller** in any tree — on-use trinkets never fire |
| DeathKnight rotations | `deathknight/` (Blood/Frost/Unholy) | `classes/deathknight/*.rs` | DIFFERENT-BY-DESIGN | feature-gated `#[cfg(wotlk)]`; correctly NO-OP in the vanilla 1.12.1 target |
| WotLK/TBC-only abilities | Mutilate, Riptide, Devastate, Lava Lash, Wind Shear, Silencing Shot, Powershift | absent / cfg-gated in vanilla data | DIFFERENT-BY-DESIGN | out of scope for 1.12.1; interrupt table lists WotLK spells but `can_cast`-gated |
| Strategy/trigger/value/action class hierarchy | `strategy/{generic,values,triggers,actions}` | single `Bt<W>` enum + `TickContext` snapshot | DIFFERENT-BY-DESIGN | re-architecture, not a gap |
| GOAP/BDI target acquisition | n/a (PlayerBots is reactive strategies only) | `GoapHasPlan`/`GoapPermits` gating in `targeting_subtree` | DIFFERENT-BY-DESIGN | Rust adds a planner layer above reactive fallback |

### Note on duplicate strategy modules
`strategies/{pull,ranged,cc,close,behind,racials,kite,stay,guard}.rs` each expose a
`build()` that has **no callers** — the live equivalents are the `*_subtree` helpers in
`combat/reactive.rs` plus the inline init pipeline (`AutoCc`, `CloseToTarget`,
`ranged_subtree`, `behind_subtree`, `pull_phase_subtree`). For pull/ranged/cc/close/
behind this is harmless duplication (behaviour is COVERED via reactive.rs). For
**racials** it is load-bearing: `strategies/racials.rs` is the *only* racial assembly,
and since it is uncalled, the racials GAP above results.

## Per-class one-line coverage

- **Warrior** (Arms/Fury/Prot): **complete** — stances, Charge/Intercept, Execute/Overpower/MS/BT, Sunder, Cleave/Thunder Clap AoE, taunt, Shield Block/Wall/Last Stand, Bash+Pummel interrupt, boost.
- **Paladin** (Holy/Prot/Ret): **complete** — seals+Judgement, blessings/auras (prefs), Consecration/Holy Wrath AoE, HoW/Exorcism/Holy Shield, Divine Shield/LoH, HoJ interrupt, BoP/Freedom emergencies, cleanse.
- **Hunter** (BM/MM/Survival): **near-complete** — marks, aspects (prefs), pet summon/revive/mend/feed wired, Feign Death, Explosive Trap, Scatter/Counterattack, Volley AoE, Wing Clip. *Thin:* sting selection inert (Serpent only).
- **Rogue** (Combat/Assn/Sub): **complete** — Stealth→Garrote opener, Kick interrupt, SnD, Eviscerate/Rupture finishers, Backstab positioning + Riposte, Blade Flurry AoE, Vanish/Evasion/Gouge, poisons (prefs), boost. *Minor:* no Sap/Cheap-Shot CC opener.
- **Priest** (Shadow/Holy/Disc): **complete** — Shadowform DoTs + Mind Blast/Flay/VE, tiered heals + PW:S/Renew/PoH, Fade threat-drop, Psychic Scream CC, dispel.
- **Mage** (Frost/Fire/Arcane): **complete** (Frost/Fire); Counterspell, Frost Nova+Blink/kite, Cone of Cold, Blizzard/Flamestrike AoE, Scorch debuff stacking, Ice Block, Evocation/Mana Gem. *Thin:* Arcane delegates to Frost tree.
- **Shaman** (Ele/Enh/Resto): **complete** — totems + imbues (prefs), shocks, Chain Lightning AoE, Stormstrike, Lightning Shield, Nature's Swiftness, Chain Heal/Purge, Earth Shock(/Wind Shear) interrupt.
- **Warlock** (Aff/Demo/Destro): **complete** (Aff/Destro) — curses (rotation + configured pref), DoTs, Life Tap, Drain Life, Rain of Fire AoE, Conflagrate/Shadowburn, Demon Armor, pet wired. *Thin:* Demonology lacks pet-burst identity.
- **Druid** (Balance/Feral/Resto): **complete** — forms, Moonfire/Insect Swarm/Faerie Fire/Starfire/Wrath + Hurricane AoE, cat (Shred/Rip/Rake/FB) & bear (Maul/Swipe/Growl/Demo Roar/Frenzied Regen), Innervate/Barkskin/Tranquility, heals, ResurrectParty. *Minor:* no Powershift / Entangling-Roots kite.
- **DeathKnight** (Blood/Frost/Unholy): present but `#[cfg(wotlk)]`-gated — **out of vanilla scope** (correctly NO-OP).

## Files cited
- `crates/playerbot/src/engine/bt.rs` (leaf enum + all `tick_*` impls: `class_interrupt_spells` 4889, `tick_dispel` 5078, `tick_interrupt_enemy_healer` 4964, `tick_snare_fleeing_target` 5052, `tick_threat_dump` 5324, `tick_tank_pickup` 5424, `tick_assist_leader` 5488, `tick_attack_least_hp` 6344, `tick_attack_rti_priority` 9202, `tick_consumables` 3858, `conserve_mana_suppresses_self_buff` 4567, `UseTrinket` 2926)
- `crates/playerbot/src/combat/{reactive.rs,targeting.rs}`
- `crates/playerbot/src/bot/init.rs` (combat tree assembly ~440-600)
- `crates/playerbot/src/classes/<class>/<spec>.rs` (per-spec rotations) and `classes/<class>/prefs.rs`
- `crates/playerbot/src/world/pet.rs` (pet lifecycle)
- `crates/playerbot/src/strategies/racials.rs` (uncalled — racials GAP)
- `crates/playerbot/src/encounters/` (boss FSMs, `coordinator.rs`)
- Oracle: `<upstream>/src/modules/PlayerBots/playerbot/strategy/{generic,values,triggers,actions,<class>}/`
</content>
</invoke>
