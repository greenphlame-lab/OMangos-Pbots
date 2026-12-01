# Playerbots port — remaining-work backlog

This is the autonomous-loop driver for finishing the OMaNGOS playerbots port. It captures the
verified gaps found in the 2026-06-22 completeness audit (code-checked, not memory-recited) plus the
build patterns and the loop/gate/commit discipline. Hand this whole file to a fresh context.

Work **autonomously in a loop**: pick the next backlog item, build it as ONE reviewable slice, run
the full gate, commit with a heredoc message, update the memory tail, then continue. Do NOT stop for
approval except for a genuine data-block (missing DB rows/DBC) or a true cross-task design fork that
can't be resolved from the code — and even then, prefer to BUILD the infrastructure.

**EVERYTHING here is in scope.** There is no "polish", "minor", "niche", or "good-enough
approximation" — an item is either ported faithfully or it is a verified non-bug / genuine data-block
(record the exact missing data). Do not triage upstream behaviour into a "skip" bucket, and do not
call a shortcut "complete".

## Read these memories FIRST (full port state + rules)
- `playerbots-port-location-and-design` — the WHOLE port history; the tail has slices f1–f5g (done
  2026-06-22) — read the tail carefully.
- `playerbots-no-stubs` — zero functional stubs; sentinels only for runtime not-found.
- `no-polish-label-to-dodge-porting` — never call missing behaviour "polish".
- `full-port-no-deferrals-nothing-niche` — full port; AND the caveat: the ledger + sub-agents
  OVER- and UNDER-claim "missing" — ALWAYS verify in code before porting and before declaring done.
- `build-infra-dont-stall` — missing engine infra → BUILD it, never detour to easier work.
- `work-on-main-no-branches`.
- `postgres-dev-connection` — DB always up at 127.0.0.1:5432 mangos/mangos/mangos.

Upstream C++ reference (the oracle — match exactly, 1.12.1 wire protocol):
`../mangos-classic/src/modules/PlayerBots/playerbot/`
The AI is in `strategy/{actions,triggers,values,generic}/` and `strategy/<class>/`. **VANILLA ONLY:**
anything behind `#ifndef MANGOSBOT_ZERO` / `#ifdef MANGOSBOT_ONE` / `MANGOSBOT_TWO` is TBC/WotLK and
OUT OF SCOPE (arena teams, guild banks, dual-spec, death knights, flying, LFG, runes, glyphs, …).

## Crate layout
- `crates/playerbot` — the ~78k-LOC behaviour-tree AI (`Bt` leaves, `query_*`/`tick_*`, `strategies/`,
  `bot/`, `engine/`, `factory/`, `travel/`, `itempool/`, `encounters/`, `random/`, `random_mgr/`,
  `login/`, `guild_values.rs`, `bot/population.rs`). Depends ONLY on `playerbot-world`. Tests:
  `cargo nextest -p playerbot`.
- `crates/playerbot-world` — the `World` trait seam + POD types (`pod.rs`) + `OwnedList` + `MockWorld`.
- `crates/playerbot-host` — native impls: `NativeWorld` (`native_world.rs`), `travel.rs`,
  `item_world.rs`, `fishing.rs`, `vendor_set.rs`, `random_mgr_world.rs`, `random_factory_world.rs`,
  `login.rs`, `event_store.rs`, `lib.rs` (`MapBotHost`).
- `crates/world-core` — the server. `bot_host.rs` (`MapAccess` trait, always-compiled), `world.rs`
  (`MapState` impls `MapAccess`; `WorldHandle`; `GuildRegistry` in `guilds.rs`; petition in
  `petition.rs`; `entities.rs`).
- `bin/vanilla-world` — `main.rs` + `playerbots.rs` (the population-manager bring-up).

## Established build patterns (study a recent slice — `git show` f5b/f5e/f5f — to copy these)
- **Read/action seam** (per-bot, map-backed): declare `fn bot_x(&self/&mut self, guid: u64, …)` in
  `world-core/src/bot_host.rs` (`MapAccess`) → impl in `world.rs` (`impl MapAccess for MapState`) →
  add `fn bot_x(&self/&mut self, …)` to the `World` trait in `playerbot-world/src/world.rs` with a
  DEFAULT sentinel body → delegate in `playerbot-host/src/native_world.rs`
  (`self.access().bot_x(self.bot)` / `self.access_mut()…`).
- **Cross-task read** (registry/online state not on the map): add `WorldCommand::X { …, reply:
  oneshot::Sender<T> }` + a world-loop handler + a `pub(crate) async fn` on `WorldHandle` (mirror
  `guild_invite_info` / `petition_player_info`); the seam calls it via `block_on_in_place`. PREFER a
  reply-channel query over a push+clear cache unless the value is read every tick.
- **Cross-map push** (state the map should hold continuously): add a field to `GuildMembership`
  (`world.rs` ~3528) set in `set_guild_on_maps` (broadcasts to all maps) + a `MapState` cache + a read
  seam — the member-count/rank-rights pattern.
- **Sync DB in-tick**: `block_on_in_place(<async>)` for petition/registry/DB calls inside the in-map
  bot tick. Runtime sqlx only (`sqlx::query_scalar`/`query_as`, NOT `query!` unless reusing a cached
  one — must build without a live DB).
- **`Bt` leaf**: add `Bt::X` variant (doc comment) + `Bt::X => tick_x(ctx)` dispatch + `fn tick_x<W:
  World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult` in `engine/bt.rs`; wire into the
  relevant strategy in `strategies/*.rs`. Gate `query_*` helpers live in `guild_values.rs` / the
  matching values module. `ok(bool)` → Success/Failure.
- **NO `BotEvent`s in the native model**: the event queue (`bot.events`) is drained but NEVER fed.
  Every upstream EVENT-driven action (sign/accept/honor/death/xp) MUST be ported as a POLL or a
  per-tick DELTA, never by hooking the event queue (see f4a death-count, f5d offer/sign, f5e accept).
  This is the recurring design fork — resolve it the same way.
- **Config flags**: most already exist in `crates/playerbot/src/config/typed.rs` (`BotConfig`); expose
  to the AI via a `factory_config_*` `World` seam backed by `playerbot::config::get().<field>` in
  native_world.
- **Per-bot deterministic preferences**: `crates/playerbot/src/bot/population.rs` (`GuilderType`/
  `GrouperType`/`max_prefered_guild_size` via a bit-exact mt19937). Reuse `fixed_bot_number` for any
  `GetFixedBotNumber`.
- **Pure logic gets unit tests** (AAA, behaviour-named). Leaves get ≥ a Failure-path test like the
  existing guild leaf tests in `bt.rs`.

---

## THE BACKLOG

Do these roughly in order, but **VERIFY each in the C++ + Rust before building** — the audit agents
both over- and under-claim, and some "missing" items may be subsumed by the BDI/GOAP rewrite. If
subsumed → record the verification in the memory, don't re-port. If genuinely missing → port it fully.

### 1. CRITICAL — wire each bot's REAL class/spec (everything else is gated behind this)
`crates/playerbot-host/src/lib.rs:131-139` `MapBotHost::bot_entered` HARDCODES every bot to
`PlayerClass::Warrior` / `PlayerSpec::WarriorArms` ("the bot's real class/spec … is wired in a later
phase"). `create_bot` (the only behaviour-tree builder) is called nowhere else, so EVERY bot — Mage,
Priest, Rogue, … — runs the Warrior/Arms tree. The entire per-class AI (rotations, spec trees,
talents, class buffs) in the playerbot crate is ported but NEVER SELECTED.

**Fix (buildable):** the real class is available at the first in-map tick (`MapAccess::unit_class` /
the loaded character). `bot_entered` has only the guid (no map), so rebuild the AI with the real
class/spec on the first `tick_bots` pass where `MapAccess` is available (the factory already runs
there). Class from `unit_class` → `PlayerClass`; spec from the bot's talents (`factory_get_spec_tab`
is currently INERT — wire it from the character's talent investment) or the class default
(`bot/init.rs` `spec_from_flags` / `default_strategies`). Rebuild `BotState.{class,spec,role,trees}`
(or re-create the `BotState` preserving handle + `NativeWorld`). Verify: how `create_bot` builds
trees, how class/spec/role flow, and where the first-tick factory runs (`playerbot-host/src/lib.rs`
`tick_bots` + `run_factory` + `factory::randomize`). **Do this first.**

### 2. Inert `World` seams (NativeWorld leaves the trait default = does nothing live)
Port each (skip the TBC/WotLK ones: `bot_runes_ready_mask`, `lfg_join`, `lfg_accept`,
`battleground_type`):
- ~~`cross_continent_travel`~~ — wired (`NativeWorld::cross_continent_travel`); a follower's
  cross-map journey is the core travel executor's job anyway (`world-core` `bot_travel` /
  `bot_travel_exec`: chained boat / zeppelin / area-trigger / hearthstone hops, instance exits,
  lock refusals reported and abandoned).
- `find_dispellable_target` — a group member with a debuff this bot can dispel (returns `None`).
- `is_quest_objective_creature` — is `entry` still needed for an incomplete kill objective (returns
  `false`).
- `bank_deposit` / `bank_withdraw` — bulk auto deposit-excess / withdraw-useful (by-id variants ARE
  wired).
- `teleport_to` / `resurrect_self` — low-level primitives (summon works via `summon_to_player`; wire
  these for their other callers).
- `factory_get_spec_tab` — dominant talent tab by point investment (needed by #1).
- `factory_kv_get_u32` / `factory_kv_set_u32` — per-bot persisted scalar (verify vs the existing
  `bot_kv`; may just need delegating).
- **factory guild cluster** — `factory_bot_guild_id` / `factory_query_guild_summary` /
  `factory_guild_add_member` / `factory_get_guild_rank_name`. The Phase-G cross-map `GuildRegistry`
  path (random bots joining existing guilds at factory time). Route through a `WorldCommand` to the
  registry loop (mirror the f5 invite/turn-in bridges). Genuine cross-task work — build it.
- `bot_cheat_mask` — verify: default `0` = cheats off is likely CORRECT (record as non-bug if so).

### 3. Missing vanilla COMBAT target-selection (verify each isn't already handled by BDI/GOAP)
`LeastHpTargetValue` (finish-off the lowest-current-HP enemy attacker), `EnemyHealerTargetValue`
(interrupt an enemy casting a positive spell), `SnareTargetValue` (snare a fleeing/chasing enemy),
`AttackerWithoutAuraTargetValue` (apply Hunter's Mark/sting/DoT to an attacker lacking it),
`AttackersTargetingMeValue`/`HasAggroValue`, `IncomingDamageValue`/`BalancePercentValue` (flee/engage
math), `AoeCountValue`/`AoePositionValue` (`FindMaxDensity` — densest cluster centre+count) +
`HasAreaDebuffValue` (stand-out-of-void-zone), `IsFacingValue`/`InsideTargetValue`, `LineTargetValue`
(conga-follow ordering).

### 4. Missing vanilla CLASS staples
Forsaken **Cannibalize** (20577); dwarf-priest **Fear Ward** (6346) + `TargetOfFearCastTrigger`;
warlock **Soulstone-res on an ally** (20707, `PartyMemberToSoulstone` — only comments exist today);
mage **conjure food/water FOR THE PARTY** (`give_food`/`give_water` + `PartyMemberWithoutFood/Water` —
bots only conjure for themselves now); mage **Mana Gem** (conjure + use — verify);
`PartyMemberToProtect` (BoP/Intervene a focused ally <10/30% HP); `PartyMemberToRemoveRoots`.

### 5. Missing vanilla MAINTENANCE / lifecycle autonomy
`SecurityCheckAction` (refuse master/FFA loot under an untrusted master → go passive+stay);
`MaintenanceValues` content-difficulty gates (`CanFightEqual/Elite/Boss` — durability/ress-sickness/
group size before engaging); `ShouldHomeBind` + `SetHomeAction` (recall when >1000y from home; bind
hearthstone at an inn); `MountValues` economy (`CanBuy/CanTrainMount`, `AvailableMountVendors`,
`MountList`, `MaxMountSpeed` — runtime train/buy, not just factory-init mounts); `ResetInstancesAction`/
`ResetRaidsAction`; `RememberTaxiAction` (last-route memory); `SkipSpellsListValue` + the
spell-usefulness skip filter; `CraftValues` `EnchantSpellsValue` + the `CraftData` reagent accumulator.

### 6. Missing vanilla MISC behaviours / triggers / strategies
`AreaTriggerAction`/`ReachAreaTriggerAction` (`CMSG_AREATRIGGER` + move-to-trigger; instance portals/
explore); `RevealGatheringItemAction` (`REVEAL` flag bit 92, unwired); `GuildMeetingTrigger` (parse
guild MOTD `Meeting: <loc> <time>` → travel); `AtWarTrigger`/`NoWarStrategy`; `TellTargetStrategy`
(`TELL_TARGET` bit 89, unwired); `SayStrategy` combat callouts (critical/low-HP/low-mana/AoE —
distinct from idle `RandomSay`); `AvoidMobsStrategy` ("set avoid area"); `CollisionStrategy`/
`CollisionValue` (`COLLISION` bit 93, unwired — nudge overlapping bots); `ChaseJumpStrategy`/
`RtscJumpTrigger` (no Jump leaf in `Bt` at all); `GroupStrategy` auto party mgmt + `LeaderIsAfkTrigger`
(`GROUP` flag defined, never gated into a subtree; invite-nearby/invite-guild/leave-far/afk-leader);
`FreeMoveValues` (master leash that grows while the master stands still — `max_free_move`/
`free_move_delay` config exist with ZERO usages); `MagmadarMoveAwayFromLavaBombAction`
(`SPELL_LAVA_BOMB` 19411 const unused); `WorldBuffTravelStepValue` (DM tribute step machine:
travel→cast portal→take→buffed→exit — `world_buff.rs` is location-lookup only); `TradeValues`
`ItemsUsefulToGive`/`ToEnchant`; `PassLeadershipToMasterAction` (base "leader" → master + auto-pass
reactive); `InventoryChangeFailureAction` (surface `EQUIP_ERR` to chat); `MountAnimAction`.

### 7. UNCERTAIN — VERIFY first (may be intentional rewrites or genuinely inert)
`MoveStyleValue` handler is a near no-op (`WaitForEnemy`/`CheckForEdges`); `ManaSaveLevelValue` stored
but read nowhere; `DeadValues` graveyard SELECTION (port goes to corpse pos, not a chosen graveyard;
spirit-healer decision lacks durability/ress-sickness/death-count/enemies-near gating — note: f4a now
tracks death count, so wire it here too); `PetTargetValue`/`CanHealPet` (pet not exposed as a
targetable `UnitHandle` → can't be healed/buffed); `HireAction` (recruit semantics vs the trainer
alias); `RpgHealTrigger`/`RpgSpellClickTrigger`; `SpellCastUsefulValue` mid-cast suppression /
no-re-imbue; `EnemyPlayerValue` / WSG `FlagCarrierValue` (`encounters/bg/warsong.rs` is an ~11-line
stub); the `ThreatValue` family (exact % outputs vs the heuristic rewrite). For each: confirm in code,
then port faithfully or record the verified reason it's not needed.

### 8. Population-manager G-tails (the manager RUNS; these edges are inert)
Near-real-player logins (login snapshot is empty — `playerbots.rs:158` `send_tick(Vec::new())` +
`random_mgr_world.rs:26`); `world_diff_sample` dynamic setpoint (`random_mgr_world.rs:256`
placeholder); AI strategy-swap on randomize (`random_mgr_world.rs:447` — needs a real AI
strategy-rotation API, build it); `MirrorAh` (deferred to "Phase H.3" — wire `mirror_ah` into
`update_loop::tick` + the AH-bot post/buy); `check_bg_queue` / BG-fill (ported but UNWIRED — wire it +
a bot-BG-join dispatch via the existing `WorldHandle::battleground` seam).

---

## Standing rules (NON-NEGOTIABLE)
- Faithful CMaNGOS port. No deferrals, no stubs, no `todo!()`/`unimplemented!()`, no "polish" skips.
  Two valid outcomes per item: (a) port it fully (build whatever engine/seam infra it needs), or
  (b) a genuine data-block / verified non-bug — record the EXACT missing data or the verification.
- Pure functions + thin ctx-shells/seams. No `Arc<Mutex>`, no interior-mutability cop-outs, no
  `unsafe` outside the sanctioned `NativeWorld` bind. `[lints] workspace = true` in all crates.
- `clippy.toml` bans `.unwrap()`/`println!`/`eprintln!` → use `.expect("reason")`/`tracing`. Pedantic
  denies `indexing_slicing`/`too_many_arguments` → use `.get()`/`.first()`/accessors, or
  `#[allow(..., reason = "…")]` on flat 1:1 ports / canonical numeric algorithms.
- One reviewable slice per iteration. Commit each with a heredoc message ending exactly:
  `Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>`
- After each slice, update the `playerbots-port-location-and-design` memory tail with what was done +
  what remains.

## Gate before EVERY commit (never pipe `cargo fmt --check` through `tail`)
```
cargo clippy -p world-core --features playerbots -p playerbot-host -p playerbot -p playerbot-world -p dbc --all-targets -- -D warnings
cargo clippy -p world-core -p playerbot-host --no-default-features --all-targets -- -D warnings
cargo nextest run -p world-core -p playerbot-host -p playerbot -p playerbot-world -p dbc
cargo fmt --check && cargo check -p vanilla-world
```

## Live check (optional, when a slice is field-verifiable; DB up at 127.0.0.1:5432 mangos/mangos)
`just world` (release) boots clean; run via `run_in_background` (nohup silently dies). Manager off by
default (`[playerbots].enabled=false`). Boot logs the travel index size (~78979) — a regression there
flags a loader break. Known non-fatal gap: dev DB lacks `vanilla.ai_playerbot_weightscales` /
`ai_playerbot_weightscale_data` (gear scoring falls back).

**START with item #1 (real class/spec wiring) — it gates whether any per-class behaviour runs at all.**
