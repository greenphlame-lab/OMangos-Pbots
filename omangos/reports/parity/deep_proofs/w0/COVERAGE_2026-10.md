---
baseline: 547c55eb9cd6b7795d2951f844d679d3d7f18957  generated: 2026-10-19
omangos_head: 193e0a0c
cpp_root: /home/cg/Code/gitea/CarlG/mangos-classic (HEAD verified == UPSTREAM_SYNC.md "Audit oracle" SHA, UPSTREAM_SYNC.md:94)
scope: upstream src/ (.cpp/.h/.hpp) — classification only; behaviour is /parity-sweep's job
method: scratchpad/classify.py (path globs from MAPPING.md Do-NOT-port, UPSTREAM_SYNC.md ledger rows 141-198, MAPPING.md subsystem table), then rg of `upstream:` tags per file/symbol
---

# Headline numbers

Upstream `src/` total: **618,390 loc** (`.cpp`/`.h`/`.hpp`). The oracle no longer carries `game/LuaEngine`
(the 2026-06 report's 103k Eluna lines are gone), so percentages are not comparable with COVERAGE.md.

| Bucket | Loc | % | Notes |
|---|---:|---:|---|
| EXCLUDED (Do-NOT-port / deferred-named) | 278,592 | 45.1% | `modules/PlayerBots` 242,995 (own ledger row, separate oracle, out of scope for core coverage), `game/PlayerBot` 18,709, `game/Anticheat` 7,238, SOAP/RA/CLI, `PlayerDump`+`CharacterDatabaseCleaner` (933), `PacketLog` (206), `Chat/debugcmds.cpp` (1,876, partly ported) |
| Ledger — partial | 226,478 | 36.6% | |
| Ledger — ported | 26,454 | 4.3% | |
| MAPPED-UNTRACKED (MAPPING row, no ledger source path) | 64,065 | 10.4% | `Chat/*` command files, `Entities/*` beyond Player/Unit/Creature/Item/GO, `Globals/ObjectMgr` etc., `MotionGenerators/*` non-PathFinder |
| UNTRACKED (in no doc) | 22,801 | 3.7% | almost entirely `shared/`, `framework/`, `realmd/Main.cpp`, `game/Server/WorldSession.*`, `World/WorldStateExpression*`, `Tools/Language.h`, `AuctionHouseBot` |
| Not started | 0 | 0% | no ledger row is `not started`; the only non-n/a unported row is "Maintenance tooling" = deferred |

## `cargo run -q -p parity -- coverage --cpp-root ../mangos-classic` (SQLX_OFFLINE=true, exit 0)

```
constants (crates/world-core/src)
  199 declared with a literal value, 175 verified against the C++ enum, 0 mismatched
  24 with no enum counterpart (AURA_STATE_* / AURA_INTERRUPT_* families are different enums)
effects — 130 rows (= MAX_SPELL_EFFECTS): 108 owed, 22 n/a; 84 mentioned in crates/, 24 "absent"
auras   — 192 rows (= TOTAL_AURAS): 175 owed (47 implemented elsewhere upstream), 17 n/a; 172 mentioned, 3 "absent"
opcodes — 828 rows (= NUM_MSG_TYPES): 298 owed, 530 n/a; 298 mentioned, 0 absent
```

The tool's "absent" lists are by `SPELL_EFFECT_*`/`SPELL_AURA_*` **name**. Checked by handler name instead,
16 are dispatched under their handler name, 6 are `EffectEmpty` upstream (nothing to port), and 2 are no-op/equivalent:
- `EffectPickPocket` world/loot_state.rs, `EffectInebriate`/`EffectSendEvent`/`EffectEnchantItemTmp`/`EffectStuck`/
  `EffectPull`/`EffectPullTowards`/`EffectSummonObject` world.rs, `EffectSpiritHeal` world/gossip_state.rs,
  `EffectDualWield` inventory.rs, `EffectSummonTotem` world/caster_relative_dest.rs.
- `EffectTradeSkill` is a commented-out body upstream (SpellEffects.cpp:3045-3052) — nothing to port.
- `EffectBlock` = `SetCanBlock(true)` (SpellEffects.cpp:4889-4892); the port derives `can_block` from the
  learned `SPELL_BLOCK` (update/player_create.rs:204, combat.rs:311-332). Equivalent.
- Aura 161 `MOD_HEALTH_REGEN_IN_COMBAT` is read numerically (world.rs:30543-30549); 116 and 178 named in world.rs.

# UNTRACKED / MAPPED-UNTRACKED units > 200 loc — gameplay observability

Rust tag count = `rg -c "upstream:.*<file>"` over crates/bin/tools.

| Upstream unit | Loc | Bucket | Rust tags | 1.12-player-observable behaviour? | Verdict |
|---|---:|---|---:|---|---|
| `Chat/Level0.cpp` | 306 | MAPPED-UNTR | 4 | **Yes** — player commands | `.help/.commands/.start/.save/.dismount/.server info/motd/.wr/.gm ingame` ported; **`.account`, `.account password`, `.account lock` (SEC_PLAYER, Chat.cpp:85,87,88; Level0.cpp:54, 187-245, 247-277) absent** — `commands.rs:3241` `parse` has no `account` arm. ADR 0010:15-21 justifies moving `.account` to gRPC on the premise that the entries are SEC_CONSOLE/ADMINISTRATOR; three of them are not. **GAP (~100 loc)** |
| `Chat/Chat.cpp`+`.h`, `Level1-3.cpp`, `TicketCommands.cpp` | 20,251 | MAPPED-UNTR | 413 | No (GM-only) | Ported broadly (docs/gm-commands.md). Unported families: `.reload *` (~80 leaves), `.ban/.unban/.baninfo/.banlist` (ADR 0010 gRPC), `.ticket *` (MAPPING: GM side via admin API), `.mmap *`, `.pdump`, `.ahbot`, `.server shutdown/restart/plimit/...` (gRPC). Not player-visible. |
| `Chat/Channel*`, `ChannelHandler`, `ChannelMgr` | 1,795 | MAPPED-UNTR | 109 | Yes (chat channels) | Ported. |
| `Entities/Object.*` | 4,351 | MAPPED-UNTR | 202 | Yes | Ported (typed update blocks). |
| `Entities/Pet.*`, `PetHandler.cpp` | 3,456 | MAPPED-UNTR | 102 | Yes | Ported. |
| `Entities/Relations.cpp` | 1,464 | MAPPED-UNTR | 18 | Yes (CanAttack/IsFriendly) | Ported, lightly tagged. |
| `Entities/MiscHandler.cpp` | 1,127 | MAPPED-UNTR | 82 | Yes | Ported. |
| `Entities/StatSystem.cpp` | 957 | MAPPED-UNTR | 15 | Yes | Ported (spell_math.rs, weapon_skill.rs, math.rs). |
| `Entities/UpdateFields.*`, `UpdateData.*`, `UpdateMask.h` | 1,187 | MAPPED-UNTR | 101 | Wire | Idiom-replaced (typed `UpdateMask`). |
| `Entities/Transports.*` | 747 | MAPPED-UNTR | 3 | Yes (boats/zeppelins/elevators) | Ported in `transports.rs`, `world/transport_state.rs`, elevator branch entities.rs:1763 / world.rs:29188 — **tags cite `TransportMgr`/`MapManager::LoadTransports`, not `Transports.cpp`; doc/tag gap only**. |
| `Entities/Taxi.*` | 609 | MAPPED-UNTR | 118 | Yes | Ported. |
| `Entities/ItemPrototype.h`, `CreatureDefines.h` | 872 | MAPPED-UNTR | 81+ | Defs | Ported. |
| `Entities/QueryHandler.cpp` | 425 | MAPPED-UNTR | 36 | Yes | Ported. |
| `Entities/Totem.*`, `TemporarySpawn.*`, `DynamicObject.*` | 1,058 | MAPPED-UNTR | 95 | Yes | Ported. |
| `Entities/Bag.*` | 305 | MAPPED-UNTR | 0 | Yes (bags) | Container behaviour present (`CONTAINER_FIELD` sites in world/item_helpers.rs, entities/player.rs); untagged. |
| `Entities/Camera.*`, `ObjectVisibility.*`, `CreatureSettings.*` | 798 | MAPPED-UNTR | 60 | Yes | Ported. |
| `Globals/ObjectMgr.*` | 11,489 | MAPPED-UNTR | 212 | Yes (loaders) | Ported. |
| `Globals/SharedDefines.h` | 2,063 | MAPPED-UNTR | 386 | Defs | Ported. |
| `Globals/GraveyardManager.*`, `UnitCondition.*`, `CombatCondition.*`, `ObjectAccessor.*` | 1,490 | MAPPED-UNTR | 51 | Yes | Ported. |
| `MotionGenerators/*` (non-PathFinder: MotionMaster, MovementHandler, Targeted/Path/Point/Random/Waypoint/Wrapper/Home, WaypointManager) | 7,996 | MAPPED-UNTR | 212 | Yes | Ported (`motion/`, Chase/Follow/Fleeing/Confused/Random/Point/Distract tagged). |
| `Mails/MassMailMgr.*`, `Cinematics/M2*` | 697 | MAPPED-UNTR | 24 | Mass mail yes / M2 no | Ported (MAPPING rows). |
| `Server/WorldSession.*` | 2,200 | UNTRACKED | 562 | Yes | Ported (heaviest-tagged file); needs a ledger row only. |
| `World/WorldStateExpression.*`, `WorldStateVariableManager.*`, `WorldStateDefines.h` | 960 | UNTRACKED | 16 | Yes (conditions) | Ported (conditions.rs:1151-1504). |
| `Tools/Language.h` | 1,120 | UNTRACKED | 2 | Text only | Idiom-replaced (English literals at call sites); localisation table absent by decision. |
| `AuctionHouseBot/*` | 752 | UNTRACKED | 0 | Only if built | `BUILD_AHBOT` defaults **OFF** (cmake/options.cmake:10, "mod"). Substituted by playerbots AHBot (MAPPING "AHBot" row). Not stock gameplay. |
| `realmd/Main.cpp` | 407 | UNTRACKED | — | No | `bin/realmd`. |
| `shared/Database/*` | 5,286 | UNTRACKED | — | No | `sqlx`/`crates/db`. |
| `shared/Log`, `Metric`, `Platform/*` (WheatyExceptionReport, ServiceWin32, PosixDaemon) | 3,846 | UNTRACKED | — | No | `tracing`/`crates/telemetry`. |
| `shared/Util/*` (Util, UniqueTrackablePtr, Timer…) | 2,184 | UNTRACKED | 21 | Indirect (`urand`, string utils) | Idiom-replaced. |
| `shared/Auth/*` | 1,050 | UNTRACKED | 1 | No | `wow_srp`. |
| `framework/*` (Grid, TypeContainer, Policies, LinkedList) | 2,430 | UNTRACKED | — | No | Idiom-replaced (owned map state). |

**Only one gameplay-observable gap surfaced: the three SEC_PLAYER `.account` leaves.** Everything else > 200 loc is
ported (often under different file names in tags), idiom-replaced, build-off-by-default, or GM/infra-only.

# Partial rows: untracked surface

Mechanical: every `Class::method(` definition in the row's `.cpp` files, checked for `Class::method` anywhere in
crates/bin (qual), else the bare method name in an `upstream:` tag (bare), else NEITHER. **NEITHER is an upper
bound and is noisy** — spot checks found guild promote/demote (bin/vanilla-world/src/server.rs),
`CreatureEventAI::ProcessAction` (ACTION_T_* in world-core), `MeetsSelectAttackingRequirement`
(spell_list.rs/ai.rs), `HandleSpawnGuard` (content dungeon scripts), `EffectTransmitted` (world/fishing_state.rs)
all implemented under other names. No "Missing — owners" deferral lists were cross-checked line by line.

| Subsystem | defs | qual | bare | NEITHER | NEITHER loc |
|---|---:|---:|---:|---:|---:|
| Player.cpp | 601 | 406 | 36 | 159 | 3,121 |
| Unit.cpp | 484 | 294 | 44 | 146 | 2,495 |
| Spells/* | 516 | 307 | 36 | 173 | 4,251 (largest: SpellMgr loaders/validators) |
| Maps/* | 406 | 140 | 68 | 198 | 2,969 (GridMap/TerrainInfo = `crates/terrain`) |
| Creature.cpp | 130 | 71 | 15 | 44 | 551 |
| EventAI | 41 | 14 | 14 | 13 | 1,126 (ProcessAction — implemented, untagged) |
| GMTickets | 60 | 11 | 12 | 37 | 944 (GM-side ticket mgmt; MAPPING: gated on admin API) |
| AI BaseAI | 115 | 52 | 29 | 34 | 870 |
| PathFinder/MoveMap | 25 | 4 | 2 | 19 | 870 (replaced by nav-query, ADR 0013/0014) |
| mangosd | 13 | 1 | 5 | 7 | 693 (Master::Run, SOAP/RA) |
| Guilds | 66 | 32 | 7 | 27 | 657 |
| DBScripts | 24 | 7 | 1 | 16 | 496 (loaders/validators) |
| World.cpp | 69 | 32 | 10 | 27 | 471 (ban → gRPC) |
| Groups | 71 | 43 | 4 | 24 | 466 |
| Combat | 63 | 25 | 4 | 34 | 431 (HostileRef plumbing, idiom-replaced) |
| vmap | 21 | 7 | 6 | 8 | 307 (BIH build — parry3d) |
| GameObject.cpp | 77 | 42 | 13 | 22 | 282 |
| CreatureLinking | 20 | 6 | 1 | 13 | 245 |
| Item.cpp | 38 | 20 | 3 | 15 | 223 |
| Loot | 89 | 66 | 13 | 10 | 211 |
| others (Grids, Quests, Corpse, GameEvents, Cinematics, Social, ChatHandler, NPC/Gossip, Conditions, Accounts, PlayerAI) | — | — | — | ≤ 10 each | ≤ 135 each |

# Not-started / deferred rows, sized

| Subsystem | Files | Lines | Owed upstream commits 4d42ae0b..547c55eb |
|---|---:|---:|---:|
| Maintenance tooling (`PlayerDump`, `CharacterDatabaseCleaner`) — deferred | 4 | 933 | 0 |
| `PacketLog` — deferred (MAPPING) | 2 | 206 | 0 |
| `AuctionHouseBot` (core, build-off mod) | 2 | 752 | 2 (`0166c81d6`, `cfadfaf3a` — cppcheck/refactor) |
| Whole oracle range | — | — | 156 commits since baseline (20 since `ead2f062`) |

# Proposed doc edits (for human review — not applied)

1. **ADR 0010 / Chat**: correct the premise at ADR 0010:15-21 — `.account` (show own account level), `.account password`
   and `.account lock` are SEC_PLAYER (Chat.cpp:85,87,88). Either port them as player commands (world-core
   `commands.rs` + a realmd write via the admin plane) or record the divergence in DIVERGENCE_REGISTER.md.
2. **UPSTREAM_SYNC ledger**: add source paths so MAPPED-UNTRACKED becomes tracked — `game/Server/WorldSession.*`
   (World tick/runtime or Protocol row), `game/Chat/{Chat,Level0-3,Channel*,TicketCommands}.*` (Chat row),
   `game/Entities/{Object,Pet,PetHandler,Relations,StatSystem,MiscHandler,QueryHandler,Taxi,Transports,Totem,
   TemporarySpawn,DynamicObject,Bag,Camera,UpdateFields,UpdateData}.*` (Entities row),
   `game/MotionGenerators/*` (Movement row), `game/Globals/{ObjectMgr,GraveyardManager,UnitCondition,
   CombatCondition,ObjectAccessor}.*`, `game/World/WorldState{Expression,VariableManager}.*` (Conditions / World events rows).
3. **MAPPING Do-NOT-port**: add `game/AuctionHouseBot/*` (BUILD_AHBOT=OFF mod; substituted by playerbots AHBot),
   and an idiom-replaced row for `shared/{Database,Log,Metric,Platform,Auth,Multithreading,Network}`, `framework/*`,
   `game/Tools/Language.h`.
4. **Tags**: `Transports.cpp` (`Transport`, `GenericTransport`, `ElevatorTransport`) behaviour carries tags naming
   `TransportMgr`/`MapManager`; `Bag.cpp` has zero tags. Tag gaps, not port gaps.
5. **parity tool**: the effects/auras "absent" check matches enum names only; it should also accept the handler name
   (`EffectPickPocket` etc.) and treat `EffectEmpty` as n/a — of 24 "absent" effects, 16 are dispatched under the handler name, 6 are `EffectEmpty` (DODGE, EVADE, WEAPON, DEFENSE, SPELL_DEFENSE, LANGUAGE), 2 are upstream no-op/equivalent (TradeSkill, Block).
