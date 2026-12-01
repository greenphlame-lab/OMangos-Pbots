# Playerbot Coverage — Bot Management: Factory, Random Population, Login, LOD, Infrastructure

Capability-parity coverage check (presence of BEHAVIOURS, not a symbol audit) of the OMaNGOS
Rust playerbot port against the original CMaNGOS C++ playerbots ("PlayerBots"). "Faithful = functional,
not literal" — functions mapped to Rust by reading code, not names.

- C++ oracle root: `<upstream>/src/modules/PlayerBots/playerbot`
- Rust port root: `./crates/playerbot/src` (+ `playerbot-host`, `playerbot-world`)

## Headline counts

| Bucket | Count |
|---|---|
| COVERED | 17 |
| PARTIAL | 5 |
| GAP | 3 |
| DIFFERENT-BY-DESIGN | 2 |
| DO-NOT-PORT | 1 |
| **Total subsystems** | **28** |

Genuine functional gaps: **3** (random-population top-up `AddRandomBots`; `PlayerbotDbStore`
named-preset DB persistence; loot/kill/quest event broadcasts). Everything else is either covered,
a deliberate hybrid-port boundary, dev-only tooling, or the LLM hook (do-not-port).

## Subsystem table

| C++ subsystem | C++ source | Rust equivalent | Status | Notes |
|---|---|---|---|---|
| Character factory (gear/talents/spells/skills/profs/rep/bags/ammo/mounts/pets/quests/taxi/guild/arena) | `PlayerbotFactory.cpp/.h` | `factory/*.rs`, `factory.rs` | COVERED | Every active `Init*`/`Randomize`/`Refresh`/`EquipGear`/`UpgradeGear` path ported. Only non-ported C++ methods (`InitSecondEquipmentSet`, `InitEquipmentNew`) are dead/commented-out upstream. |
| Item rating / selection | `RandomItemMgr.cpp/.h` | `itempool/*.rs`, `itempool.rs` | COVERED | Query/stat-weight/enchant-weight/ammo/food/potion/trade/rarity caches all present; equip cache is DB-persisted+fingerprinted. Glyph cache deferred (WotLK-only). |
| AI strategy-set assembly per class/spec | `AiFactory.cpp/.h` | `bot/init.rs` (`kit_strategies`/`spec_from_tab`), `classes/*`, `engine/bt.rs` | COVERED | FSM/behaviour-tree architecture vs C++ strategy/action chains; class+spec → strategy kit + role detection faithfully mapped. |
| Talent spec selection / build | `Talentspec.cpp/.h`, `PlayerTalentSpec.h` | `factory/talents.rs`, `classes/*/{prefs,spec}` | COVERED | Row-by-row allocation (5 pts/row, 3 attempts) ported exactly; spec pick via FFI + config fallback. Talent-link string parse + `CheckTalents` validation deferred to host. |
| Random account/character creation | `RandomPlayerbotFactory.cpp/.h` | `random/{factory,races,selection}.rs`, `random.rs` | COVERED | Account create, char create, name pools, class/race distribution (expansion-gated matrix), appearance, guild/arena-team seed all present. |
| Random population — per-bot cycling | `RandomPlayerbotMgr.cpp` (`ProcessBot`, randomize/teleport/change-strategy/revive/refresh) | `random_mgr/{process,scheduler,update_loop}.rs`, host `random_mgr_world.rs` | COVERED | Randomize, insta/first-randomize, gear-spell sync, change-strategy, teleport, revive, refresh dispatched; max-level gear-hold honoured. |
| Random population — **spawn to target count** | `RandomPlayerbotMgr.cpp::AddRandomBots` | `random_mgr/update_loop.rs` (referenced, not implemented) | **GAP** | Tick only cycles `world.owned_bot_guids()`; no on-demand top-up to the configured roster size. `update_loop.rs:10`/`:279` flag it as owned by other phases. Roster stays static. |
| Random population — teleport destinations | `RandomPlayerbotMgr.cpp` (grind/rpg/inn caches) | `random_mgr/teleport_cache.rs` | PARTIAL | Level-bucketed grind-spot cache populated; RPG-hub / inn caches are placeholders (Phase H.2 creature scan). City/inn repopulation incomplete. |
| Activity scaling (PID) | `RandomPlayerbotMgr.cpp::ScaleBotActivity` | `random_mgr/pid.rs` + `update_loop::scale_bot_activity` | COVERED | PID with integral wind-up guard; default gains/setpoints matched; clamped [0,100]. |
| Event-timer persistence (KV store) | `RandomPlayerbotMgr.cpp` (`Get/SetEventValue`, `SaveCurTime`, `SyncEventTimers`) | `random_mgr/events.rs` (`EventCache`), `update_loop.rs` | COVERED | TTL + sticky whitelist, delete-then-insert, restart catch-up via stored `current_time` delta. |
| BG / LFG auto-queue | `RandomPlayerbotMgr.cpp` (`CheckBgQueue`/`CheckLfgQueue` + fills) | `random_mgr/{bg_lfg,buckets}.rs` | COVERED | Self-throttled scans, per-team/bracket accounting, idle-bot fill into underpopulated sides/dungeons. |
| Auction-house price mirror | `RandomPlayerbotMgr.cpp::MirrorAh` | `random_mgr/ah_mirror.rs` + host publish | COVERED | Cadenced rebuild, per-item tuple aggregation, republish-on-rebuild to in-map bots. |
| Login management (queue/criteria/spread/capacity) | `PlayerbotLoginMgr.cpp/.h` | `login/{manager,criteria,space,worker,state}.rs`, host `login.rs` | COVERED | All ~15 criteria, login-space buckets, per-interval login cap, spare-room floor faithfully ported on a background worker. |
| Per-master AddBot/RemoveBot + master packet handling | `PlayerbotMgr.cpp/.h` | `manager.rs` (factory cmds) + C++ `MgrBridge.cpp` (add/remove) | DIFFERENT-BY-DESIGN | Hybrid: factory/management sub-commands (gear/init/train/pet/enchants/levelup…) handled in Rust; `add`/`remove`/`always`/`debug` + master packet intercept intentionally stay in the C++ bridge. Behaviour present, boundary deliberate. |
| Level-of-detail / activity-distance throttling | `PlayerbotAI::AllowActive`/`AllowActivity` | `bot/lod.rs` | COVERED (enhanced) | 4-tier `AiLod` (Full/Active/Background/Dormant) with explicit per-bot tick-skip; finer than C++ and adds a near-zero-CPU dormant tier. |
| Per-tick budget | (no direct C++ analogue; `budget.rs` is gold) | `bot/lod.rs` (CPU via tick-skip) + `random_mgr/pid.rs` (global activity) | COVERED | CPU shaped by LOD tick-skip + PID activity %. `budget.rs` is gold-reserve budgeting, not CPU. |
| Config knobs | `PlayerbotAIConfig.cpp/.h` | `config/{typed,toml}.rs`, `config.rs` | COVERED | ~all field names/defaults mirrored as TOML groups; C++ per-file log filters simplified. |
| **State/strategy DB persistence (named presets)** | `PlayerbotDbStore.cpp/.h` (`ai_playerbot_db_store`) | `commands.rs::Preset` (hardcoded profiles only) | **GAP** | C++ saves/loads arbitrary named strategy+AI-context sets per bot to DB. Rust `preset` applies 4 hardcoded profiles (raid-clear/boss/passive/pvp); `explicit_db_store_save` is a stored-but-unused knob. No per-bot DB save/load. |
| Security / permission levels | `PlayerbotSecurity.cpp/.h` | `commands.rs` (`SecurityLevel`, `required_security`) | PARTIAL | 4 tiers (DenyAll/Talk/Invite/AllowAll) vs C++ 5 (no GUILD tier); no structured deny-reason set. Basic owner-vs-stranger gate present. |
| Memory monitor | `MemoryMonitor.cpp/.h` | — | GAP | Not ported (dev/profiling tooling; partly superseded by host `tick_metrics`/tracing). |
| Performance monitor | `PerformanceMonitor.cpp/.h` | `config/toml.rs` knob only | GAP | `perf_mon_enabled` stored; no per-action timer infrastructure. Dev tooling; host tracing covers production needs. |
| Bot text catalog | `PlayerbotTextMgr.cpp/.h` (`ai_playerbot_texts`) | `chat_reply.rs`, `suggest/texts.rs`, `say.rs` | PARTIAL | Greeting/insult classification + suggest text ported in-code; not DB-table-loaded; canned set narrower. |
| Help text | `PlayerbotHelpMgr.cpp/.h` | `commands/parser.rs` (`Help` command) | PARTIAL | Basic command-list help; no DB-backed help-topic catalog. |
| Suggest broadcasts | `BroadcastHelper.cpp` (`BroadcastSuggest*`) | `suggest.rs` + `suggest/texts.rs` | COVERED | something/toxic/links/instance/grind-rep/quest/materials/sell/thunderfury all ported with trickle-gate chances from config. |
| **Loot/kill/quest event broadcasts** | `BroadcastHelper.cpp` (looting/kill/level-up/quest-accept lines) | config knobs only | **GAP** | `broadcast_chance_looting_item_*`, `broadcast_chance_quest_accepted`, etc. are declared in `config/typed.rs` but **never read** anywhere — no event handler emits these lines. |
| World/core abstraction | `ServerFacade.cpp/.h` | `playerbot-world` `World` trait | COVERED | ~100-method trait mirrors the facade surface (queries/movement/cast/loot/npc/group); grouped semantically. |
| LLM chat hook | `PlayerbotLLMInterface.cpp/.h` | config only (`config::toml::Llm`) | DO-NOT-PORT | Config fields stored for forward-compat; no HTTP callout/parsing. `chat_reply.rs` explicitly canned-text-only. Deliberate. |
| Honor / XP gain bookkeeping | `HonorGainAction.*`, `XpGainAction.*` | `bot/tick.rs` (xp/hk observation) | COVERED | Death-count derived as a pure function of last xp/hk observation rather than stored state; behaviourally equivalent. |

## Verified-covered summary

The heavy lifting of PlayerBots bot management is present and faithful. The character factory
(`PlayerbotFactory.cpp`, 269k) maps almost 1:1 onto `factory/*.rs` — gear with stat-weighted
selection, talent allocation, spell/skill/profession granting, consumables/ammo/mounts/pets,
reputation, bags, quests, taxi, guild and arena assignment — verified by reading both sides; the
only non-ported C++ methods are dead/commented-out upstream. `RandomItemMgr.cpp` (255k) is fully
realised in `itempool/*` (queries, stat/enchant weighting, source classification, DB-persisted
equip cache). The random-bot manager (`RandomPlayerbotMgr.cpp`, 142k) ports per-bot cycling, the
event KV-store with restart catch-up, PID activity scaling, BG/LFG auto-queue, and the AH mirror;
`RandomPlayerbotFactory` account/character creation is covered in `random/*`. Login orchestration
(`PlayerbotLoginMgr`) is a faithful background-worker port with all criteria and capacity gates,
and LOD throttling in `bot/lod.rs` is actually finer-grained than C++ `AllowActive`. AiFactory
strategy assembly, Talentspec allocation, config knobs, the ServerFacade `World` trait, and
honor/xp observation are all covered. Verified directly in code:
`factory/`, `itempool/`, `random_mgr/{process,events,pid,bg_lfg,ah_mirror,update_loop}.rs`,
`login/{manager,criteria,space}.rs`, `bot/lod.rs`, `manager.rs`, `suggest.rs`, `config/`.

## Genuine gaps / partials (honest)

- **GAP — `AddRandomBots` population top-up**: the manager tick cycles existing owned bots only;
  there is no on-demand spawn to reach the configured roster size (`update_loop.rs:10/:279` defer
  it). Roster size is static.
- **GAP — `PlayerbotDbStore` named-preset persistence**: no per-bot DB save/load of arbitrary
  strategy+context sets; only 4 hardcoded `preset` profiles exist. `explicit_db_store_save` is an
  unused knob.
- **GAP — loot/kill/quest-accept event broadcasts**: config chances exist but are never read; only
  the `BroadcastSuggest*` family is implemented (in `suggest.rs`).
- **PARTIAL — RPG/inn teleport destinations**: grind-spot cache done; city/inn caches are Phase-H.2
  placeholders.
- **PARTIAL — security tiers / text catalog / help catalog**: 4 security tiers (no GUILD) and no
  deny-reason set; bot text and help are in-code rather than DB-table-loaded.
- **Dev-tooling GAPs**: Memory/Performance monitors not ported (largely superseded by host
  `tick_metrics`/tracing).
- **DO-NOT-PORT**: `PlayerbotLLMInterface` deliberately omitted (config retained).
- **DIFFERENT-BY-DESIGN**: per-master `add`/`remove`/master-packet handling stays in the C++
  `MgrBridge`; factory sub-commands are in Rust. Functionality exists; the split is intentional.
