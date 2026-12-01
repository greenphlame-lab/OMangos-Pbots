---
area: npc — Player-side gossip + trainer logic
slice: PrepareGossipMenu / SendPreparedGossip / OnGossipSelect; SendTrainerList / GetTrainerSpellState / HandleTrainerBuySpellOpcode (incl. IsTrainerOf, IsSpellFitByClassAndRace, GetReputationPriceDiscount)
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: FIXED (F1-F3 all verified resolved 2026-08-03 against the oracle; REP_HONORED=5 and visualRank>=3 checked by number)
---

# Summary
The gossip menu builder and the trainer state machine are a faithful, idiomatic port of
the upstream logic. Gossip option ids (1–17, 99, DEFAULT_GOSSIP_MESSAGE 0xffffff),
npcflag gating, condition filtering, menu-0 fallback, submenu open/close/stay navigation,
condition-aware window-text selection ("highest fitting conditionId wins"), the
green/red/gray trainer bands, the SkillLineAbility + SkillRaceClassInfo race/class fit
(with NOT_TRAINABLE and reqLevel), the spell_chain prev/req rank gates, the floor(cost*disc)
trainer cost, and the SMSG_SUPERCEDED_SPELL rank-upgrade (opcode 0x12C, old-then-new u16,
golden-tested) all match upstream. Three genuine but low-severity behavioral divergences
were found: (F1) the reputation price discount omits the Sergeant+/friendly-faction second
10% tier; (F2) the freshly-discovered-flight-master window is not suppressed; (F3) the GM
condition-bypass ("(GM ON)") path is not modeled. Plus two data-edge notes. All 360
world-core tests pass.

# Findings

## F1: Trainer/vendor reputation discount missing the PvP-rank tier [severity: minor]
- C++: src/game/Entities/Player.cpp `Player::GetReputationPriceDiscount` — the discount is
  `100 - 10*(rank>=HONORED) - 10*(GetHonorRankInfo().visualRank>=3 && player_faction
  IsFriendlyTo vendor_faction)`, i.e. a player who is Sergeant+ in PvP rank AND on a faction
  friendly to the trainer gets an extra 10% off (max 20% total, factor 0.8).
- Rust: crates/world-core/src/world.rs:28172 `reputation_price_discount` — returns only
  `0.9` (honored) or `1.0`; the second (visualRank>=3 + friendly-faction) 10% is not applied.
- Difference: a Sergeant+ player honored with the trainer's faction pays 0.9*cost where
  upstream charges 0.8*cost — concrete: a 1000-copper spell costs 900 here, 800 upstream.
  The honor subsystem exists (crates/world-core honor.rs, visualRank computable), so the
  input is available. Affects both `SendTrainerList` display cost and `HandleTrainerBuySpell`
  charge (both route through this one helper) and vendor prices.
- Suggested fix: fold the `visualRank>=3 && faction IsFriendlyTo` second 10% into
  `reputation_price_discount` using the honor rank already tracked.
- Resolution: the second discount tier is live. `reputation_price_discount` (`crates/world-core/src/world.rs:50479`; the report cited `:28172`) keeps the `faction == 0 -> 1.0` short-circuit and the `REP_HONORED` tier — the constant is `5`, checked BY NUMBER against `classic/src/game/Globals/SharedDefines.h:111` — and then adds `let visual_rank = match self.sim.map.get(player_guid) { Some(Entity::Player(player)) => player.honor.rank().visual_rank, _ => 0 };` with `if visual_rank >= 3 && self.sim.dbc.is_friendly(self.player_faction(player_guid), faction_template) { discount -= 10; }`, yielding 100/90/80 exactly as `Player::GetReputationPriceDiscount` (`classic/src/game/Entities/Player.cpp:18555-18574`) computes it. `visual_rank` is a real computed value (`crates/world-core/src/honor.rs:33`, assigned at `:79`), which makes `npc__vendor`'s "Acknowledged divergences" note that it "is modeled as 0" stale. Both `SendTrainerList` display costs and `HandleTrainerBuySpell` charges route through this one helper.

## F2: First-discovery flight-master gossip window not suppressed [severity: minor]
- C++: src/game/Entities/Player.cpp:11838 `SendPreparedGossip` — returns early with NO window
  when `gossipMenu.IsJustDiscoveredNode() && questMenu.Empty()` (the TAXIVENDOR option in
  PrepareGossipMenu calls SendLearnNewTaxiNode + SetDiscoveredNode).
- Rust: crates/world-core/src/world.rs:27797 `gossip_hello` calls `taxi_learn_node` (which
  returns whether a fresh node was learned) but discards the bool, then unconditionally runs
  `npc_hello` → builds and sends the gossip window. `build_gossip` has no
  just-discovered-node suppression.
- Difference: on the very first click of a flight master (with no quests to turn in), the
  player learns the node AND gets an extra gossip window pop; upstream learns the node
  silently with no window. Cosmetic, one-time per node.
- Suggested fix: thread the `taxi_learn_node` return into `gossip_hello`; if a node was just
  discovered and the prepared quest list is empty, skip `npc_hello`.
- Resolution: `gossip_hello` moved out of `world.rs` into `crates/world-core/src/world/gossip_state.rs` and no longer discards the discovery flag: `let just_discovered = taxi_state::taxi_learn_node(world, player_guid, giver);` (`gossip_state.rs:526`) and, at `:536-547`, `if just_discovered { let no_quests = ...world.quest_menu_items(player, giver).is_empty(); if no_quests { return; } }` — skipping `npc_hello` entirely. That is `Player::SendPreparedGossip`'s `if (gossipMenu.IsJustDiscoveredNode() && questMenu.Empty()) return;` (`classic/src/game/Entities/Player.cpp:11838-11839`): the first click on a flight master with nothing to turn in learns the node silently and sends no window.

## F3: GM condition-bypass ("(GM ON)") not modeled [severity: minor]
- C++: src/game/Entities/Player.cpp:11626 `PrepareGossipMenu` — when a gossip option's
  condition fails but the player IsGameMaster(), the option is still shown with " (GM ON)"
  appended to its text (`isGMSkipConditionCheck`).
- Rust: crates/world-core/src/world.rs:27883 `build_gossip` — a failing condition always
  `continue`s; `gm_mode` (which exists, world.rs:11159) is not consulted here.
- Difference: a GM in GM-mode sees condition-gated gossip options hidden rather than shown
  with the GM tag. GM-only, never player-facing.
- Suggested fix: if the option's condition fails and the player is in `gm_mode`, keep the row
  and append the localized GM-ON marker.
- Resolution: the GM condition-bypass is modelled. In `build_gossip`'s row loop (`crates/world-core/src/world/gossip_state.rs:616-651`) a failing condition only skips the option for a non-GM — `let condition_failed = row.condition_id != 0 && !world.condition_satisfied_from(row.condition_id, player, Some(giver)); if condition_failed && !world.sim.gm.mode.contains(&player_guid) { continue; }` — and the surviving GM row is rendered `format!("{} (GM ON)", row.text)` at `:647-651`. That is `Player::PrepareGossipMenu`'s `isGMSkipConditionCheck` (`classic/src/game/Entities/Player.cpp:11622-11634`) and its `strOptionText.append(" (" + LANG_GM_ON + ")")` tail at `:11792-11797`, with the gossip giver as the condition source. The same pair is applied on the gameobject-gossip path at `gossip_state.rs:749-762`.

# Acknowledged divergences
- Manager singletons → owned services, ByteBuffer/opcodes → typed crate, GUID u64 →
  ObjectGuid, log-and-continue → early return: all behavior-preserving idiom translations,
  checked and fine.
- SMSG_SUPERCEDED_SPELL routed through the hand-written `wire::superceded_spell_body`
  (old-then-new u16, opcode 0x12C) per the KNOWN known-broken-typed-model rule — verified
  byte-for-byte against Player.cpp `SendSupercededSpell` and pinned by the golden test
  `superceded_spell_writes_old_then_new` (crates/wire/src/lib.rs:795).
- GetTrainerSpellState ordering: upstream checks race/class RED inline; the Rust filters
  non-fitting rows out earlier via `spell_fit_by_class_and_race(...)?` in
  `resolve_trainer_spell` — same observable result, because `SendTrainerList` also `continue`s
  on `!IsSpellFitByClassAndRace`, so non-fitting rows are never shown (neither red nor at all).
- GREEN_DISABLED (primary-profession first rank with 0 free points): upstream maps it to
  GREEN on the wire and rejects the buy when state != GREEN. The Rust returns Green from
  `trainer_spell_state` and rejects the buy via a separate `primary_profession_first_rank &&
  free_profession_points==0` gate in `trainer_buy_spell` (world.rs:28612) — same observable
  outcome (shown green, not buyable). The wire `first_rank` flag is still set independently.
- Level gate boundary: upstream `if (GetLevel() < reqLevel) RED`, Rust
  `player.level < req_level => Red` — identical `<` boundary. The prof/skill GM-ignore config
  branches (CONFIG_UINT32_TRADE_SKILL_GMIGNORE_*) collapse to the normal path for a
  security-0 player; not modeled, no player-facing effect.
- IsTrainerOf canned mismatch texts: CLASS per-class (4985/1635/10090/4797/4436/5003/328/
  5836/4913) and PETS (3620) match `trainer_mismatch_text` (world.rs:7126) exactly.
- Reputation discount: 0.9 factor and the faction==0 → 1.0 short-circuit match upstream's
  honored tier; floor(cost*discount) via `floor_discount` matches `floor(spellCost*fDiscountMod)`.

# Deferred (tracked)
- Per-option `action_script_id` and `action_poi_id` (POI/dbscripts) on gossip clicks — KNOWN:
  "gossip action_poi_id/action_script_id (POI/dbscripts)". POI is in fact wired
  (world.rs:27976 SendPointOfInterest) and option-level dbscript start is wired
  (world.rs:27992 start_dbscript); the menu-text-level `gossip_menu.script_id` is NOT loaded
  (npc.rs:186 selects only entry/text_id/condition_id) so the menu-text script from
  `GetGossipTextId(menuId,...)`'s `ScriptsStart` is not fired — this falls under the same
  deferred dbscripts umbrella.
- Unported services (taxi activate is partially present; innkeeper bind, banker, petitioner,
  tabard, battlefield, auctioneer, stable): KNOWN "services without subsystems … their gossip
  rows show like the reference but the click closes the window with a debug log." Confirmed:
  rows are listed (build_gossip `_ => true`), and `gossip_select`'s `other =>` arm closes the
  window + warns. Innkeeper/taxivendor/spirithealer are in fact serviced beyond a bare close.

# Ledger & tag discrepancies
- TRAINER_TYPE_TRADESKILLS fit gate not modeled: upstream `Creature::IsTrainerOf`
  (Creature.cpp:1060) refuses a tradeskill trainer with `TrainerSpell &&
  !pPlayer->HasSpell(TrainerSpell)` and sends gossip 11031; `trainer_fits` (world.rs:30222)
  returns `true` for trainer_type 4 unconditionally, and `trainer_mismatch_text` has no
  11031 arm. Tradeskill trainers in vanilla rarely set the gating `TrainerSpell`, so this is
  near-dormant, but the ledger's "wrong-class canned texts" claim is incomplete for the
  tradeskill and mounts cases (mounts race-mismatch texts 5865/4881/… and the exalted-rep
  exemption are likewise not modeled; `trainer_fits` arm 1 already notes the exemption waits
  on reputations).
- `learned_spell(wrapper)` (spells.rs:1100) falls back to the wrapper id when the wrapper has
  no LEARN_SPELL effect, where upstream `GetTrainerSpellState` returns RED on
  `!trainer_spell->learnedSpell == 0`. Only reachable with malformed trainer data; no
  real-content divergence.

# Out of scope
- GOSSIP_OPTION_BOT (99) PlayerBot path — Do-NOT-port (PlayerBot); the Rust correctly hides
  row 99 in build_gossip. GOSSIP_OPTION_SD2_* (100–104) ScriptDevAI comms — handled by the
  native script dispatch (`script_gossips`), not this opcode path. Eluna gossip hooks —
  Do-NOT-port.

# Coverage
- C++ symbols in slice: PrepareGossipMenu, SendPreparedGossip, OnGossipSelect,
  GetGossipTextId(x2), GetDefaultGossipMenuForSource, SendTrainerList,
  SendTrainerSpellHelper, HandleTrainerBuySpellOpcode, GetTrainerSpellState, IsTrainerOf,
  IsSpellFitByClassAndRace, GetReputationPriceDiscount, SendSupercededSpell. All 14 mapped
  via tags/provenance comments to crates/world-core/src/world.rs (gossip_hello/npc_hello/
  prepare_gossip/build_gossip/gossip_select/send_trainer_list/resolve_trainer_spell/
  trainer_spell_state/trainer_buy_spell/learn_spell/trainer_fits/reputation_price_discount),
  crates/world-core/src/npc.rs (menu_text/spawn_text + option constants),
  crates/dbc/src/lib.rs (spell_fit_by_class_and_race), crates/world-core/src/spells.rs
  (learned_spell). Missing: none in-scope.
- Constants verified against upstream values: GOSSIP_OPTION_* 1–17/99 and SD2 100–104 vs
  GossipDef.h (match); DEFAULT_GOSSIP_MESSAGE 0xffffff (match); SMSG_SUPERCEDED_SPELL 0x12C
  vs Opcodes.h (match); SKILL_FLAG_NOT_TRAINABLE 0x100 (match); REP_HONORED=5; discount
  factors 0.9 (and the missing 0.8 tier — F1). TrainerSpellState→wire (GREEN_DISABLED→GREEN)
  mapping verified.
- Delegated (gtker): SMSG_TRAINER_LIST / SMSG_GOSSIP_MESSAGE / SMSG_GOSSIP_POI /
  SMSG_BINDER_CONFIRM / SMSG_PLAY_SPELL_VISUAL / SMSG_PLAY_SPELL_IMPACT /
  SMSG_TRAINER_BUY_SUCCEEDED / SMSG_LEARNED_SPELL via wow_world_messages typed models —
  call-site field mapping verified correct; layout owned by the crate per MAPPING delegation.
  SMSG_SUPERCEDED_SPELL is the hand-written exception (golden-tested, passes).
- Tests run: `cargo test -p world-core` — 360 passed, 0 failed, 8 ignored; doc-tests 0.
  `superceded_spell_writes_old_then_new` (crates/wire) passes.
