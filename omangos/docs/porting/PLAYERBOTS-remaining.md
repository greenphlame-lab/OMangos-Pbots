# Playerbots port — VERIFIED remaining work (supersedes PLAYERBOTS-backlog.md status)

The 2026-06-22 `PLAYERBOTS-backlog.md` was never updated as items were completed, so it lists
done + partial + missing with no marker. This file is the reconciled truth as of 2026-06-23,
produced by sweeping every backlog item against the CURRENT code (symbol presence in
`crates/playerbot{,-host,-world}/src` + `crates/world-core/src`). The backlog's build patterns,
crate layout, and gate discipline are still accurate — only its per-item *status* was stale.

DISCIPLINE (this is the fix for "small → days"): a "DONE" mark below means a wired Rust symbol was
found, NOT that it was line-checked — confirm it before skipping. A remaining item gets NO size until
it is SPIKED (C++ traced to its trigger/action/multiplier REGISTRATION **and** the Rust seam path
confirmed). "Small" is a claim you show, never assert. Vanilla 1.12.1 only — skip anything behind
`#ifndef MANGOSBOT_ZERO` / `MANGOSBOT_ONE` / `MANGOSBOT_TWO`.

## DONE (verified — wired symbol present; do NOT re-port)
Sections #1, #2 entirely, and most of #3/#4/#6/#7/#8:
- #1 class/spec wiring — `resync_class_spec`/`rebuild_for_class_spec`/`spec_from_tab` run on first tick.
- #2 inert seams — ALL now live: `cross_continent_travel`, `find_dispellable_target`,
  `is_quest_objective_creature`, `bank_deposit/withdraw`, `teleport_to`, `resurrect_self`,
  `factory_kv`, factory guild cluster, `bot_cheat_mask`.
- #3 — LeastHpTarget, EnemyHealerTarget, AttackerWithoutAura, Aoe-density (FindMaxDensity),
  IsFacing/InsideTarget.
- #4 — Cannibalize(20577), Soulstone(20707), Mana Gem, PartyMemberToProtect.
- #6 — AreaTrigger/ReachAreaTrigger (a9e0de4b), GuildMeeting (c370bab7), TellTarget (452e0fbe),
  Say (cab72051), MountAnim (3d8dfd89), Magmadar lava-bomb (a253700b), RevealGathering, AtWar/NoWar,
  Collision, ChaseJump/Jump, FreeMove.
- #7 — MoveStyle-wait (90a5efa0), RpgHeal (24c70883), PetTarget/CanHealPet.
- #8 — near-player-login (36d6f514), MirrorAh, check_bg_queue/BG-fill wiring, strategy-swap
  relocation (5c1d778d).
- Plus this session's WSG flag-carrier (8a4ead91), ThreatStrategy hold (5501f45a), LeaveFarAway
  (f9654f49), conserve-mana (0f027978).

## REMAINING — the real worklist (~25 items; spike each before sizing)

### A. Maintenance autonomy (#5) — the largest genuine gap
- [x] SecurityCheckAction — VERIFIED N/A. It refuses master/FFA loot under an untrusted *human*
      master not in the bot's guild. `factory_has_real_player_master` is always false in the autonomous
      native model (random bots have no human master), so there is never an untrusted master to refuse
      — the bot sets its own loot policy. Inapplicable, like the `bot_cheat_mask = 0` non-bug.
- [x] ShouldHomeBind + SetHomeAction — ALREADY DONE (verified). The live home-bind path
      (`RpgHomeBindTrigger` → `SetHomeAction`/`RpgHomeBindAction`) is implemented:
      `bot_rebind_home_at_inn` + the RPG leaf rebind the hearth at a nearby innkeeper when home is far.
      `ShouldHomeBindValue` (>1000y) is a DEAD upstream value — registered in ValueContext but read by
      no trigger/action. The Rust uses a 500y/cross-zone threshold (deliberate, commented) vs the
      upstream RPG trigger's ~`INTERACTION_DISTANCE*2` bind-change threshold; the eager upstream
      rebind-at-every-inn would regress the autonomous model, so the conservative threshold is kept.
- [x] Mount economy — SUBSUMED-by-factory (verified). The whole point of CanBuy/CanTrainMount/
      AvailableMountVendors/MountList/MaxMountSpeed is to get the bot the fastest level-appropriate
      mount. `factory/mounts.rs` (ports `InitMounts`) `learnSpell`s exactly that — slow ground at 40,
      fast ground at 60 (MaxMountSpeed) — directly into the spellbook (vanilla mounts ARE spells), no
      vendor/money. So the OUTCOME (bot is correctly mounted) is achieved on the randomize cadence; the
      upstream vendor/money-spend is process-flavor that doesn't change the result. Only difference is
      timing (next randomize vs the instant the bot can afford one) — not worth a vendor-economy sim.
- [x] ResetInstancesAction / ResetRaidsAction. `ResetInstancesAction` = N/A (registered only behind a
      commented-out trigger in GroupStrategy.cpp; chat-command only). `ResetRaidsAction` DONE: folded
      into `bot_group_accept_invite` — `entities::clear_raid_binds_except_map` deletes the bot's
      permanent `character_instance` raid binds whose instance map ≠ the bot's current map, so it drops
      a conflicting lock and adopts the new group's. (Saved raids live in `character_instance`, not the
      soft-dungeon `instance_bindings` map, so a plain DB delete suffices — no registry round-trip.)
- [x] RememberTaxiAction — VERIFIED N/A / SUBSUMED. It is a `CMSG_ACTIVATETAXI` packet-hook that
      records the route into the "last taxi" value so `TaxiAction` can re-take it — the master-driven
      taxi-follow flow. Native bots never send `CMSG_ACTIVATETAXI` (server-side travel) and have no
      human master to drive `TaxiAction`; autonomous travel uses the flight subsystem, which computes
      routes fresh. No packet to hook, no autonomous re-take consumer.
- [x] SkipSpellsListValue + the spell-usefulness skip filter — VERIFIED N/A / SUBSUMED. The skip list
      is a `std::set<uint32>` populated ONLY by the `SkipSpellsListAction` chat command (a master tells
      the bot which spells to skip); it defaults empty and has no autonomous populator, so in the
      native model nothing is ever skipped (like the `save_mana` knob). The "spell-usefulness skip
      filter" is `SpellCastUsefulValue`, already recorded SUBSUMED (E section).
- [x] CraftValues / EnchantSpellsValue + CraftData reagent accumulator. DONE (autonomous half) + the
      accumulator is VERIFIED N/A (player-trade service, no autonomous populator). The autonomous
      `RpgCraftStrategy` decision is now PORTED: `Bt::RpgCraft` (tick_rpg_craft) crafts one item on self
      when a tradeskiller bot has bag space + a castable recipe (known CREATE_ITEM spell, reagents held
      or item cheat, `should_craft_spell`), reusing the already-ported bot_craft_spells/has_reagents_for/
      should_craft_spell. Gated `StrategyFlags::RPG_CRAFT`, OFF by default exactly as upstream (AiFactory
      removes "rpg craft" from random bots; "rpg" never adds it), wired into rpg_subtree at upstream
      weight 1.010. Focus-required crafts (anvil/forge) are skipped via the new
      `BotSpellEntryInfo.requires_spell_focus` (the server rejects focus casts away from a station).
      The `CraftData` reagent accumulator is N/A in the autonomous model: it is set ONLY by
      `SetCraftAction` (a `ChatCommandAction` requiring a master/`requester`) and consumed ONLY by
      `TradeStatusAction` (player trades the bot reagents → bot crafts when `IsFulfilled` → trades the
      product back). No autonomous trigger populates or reads it; the prompt's "source missing reagents
      by gather/buy" is not an upstream behaviour (building it would invent non-1.12.1 logic). Same
      master/player-trade category as the other ChatCommandActions (SecurityCheck/Hire/bank).
      EnchantSpellsValue: see #5 (subsumed by factory bot_enchant_all_equipment + the EnchantEquipment
      runtime re-enchant leaf, 116fea2a). [commit 18146de1]

### B. Combat target-selection (#3) — verify not subsumed by BDI/GOAP first
- [x] SnareTarget — snare a fleeing/chasing enemy. DONE: `Bt::SnareFleeingTarget` (class-dispatched
      Concussive Shot / Entangling Roots / Hammer of Justice / Curse of Exhaustion) picks an in-range
      fleeing-or-chasing attacker lacking the snare; wired into the reactive layer via `snare_subtree`.
- [x] AttackersTargetingMe / HasAggro — SUBSUMED (verified in code). HasAggro feeds the opt-in
      `KiteStrategy` (has-aggro → runaway); the Rust `kite_subtree` (RANGED proximity kite) is the
      rewrite. AttackersTargetingMe feeds priest `power word: shield`-on-self / Fade-when-attacked —
      the Rust priest (holy.rs/discipline.rs) proactively self-shields and Fades. No re-port.
- [x] HasAreaDebuff — INFRA-BLOCK. Needs a server `DynamicObject` subsystem: persistent-area-aura
      spells (Blizzard/Rain of Fire/boss void zones) are only flagged on the SMSG_SPELL_GO visual
      (`has_persistent_area_aura` → `set_unknown5`, world.rs ~31515); they are NOT modelled as ticking
      area entities with position/radius/membership, so there is no "nearest dynamic objects" data to
      read. The upstream `HasAreaDebuffValue` reads exactly that. Building dynobjects (spawn on cast,
      area-membership periodic tick, despawn) is a cross-cutting spell-engine feature, not a bot seam.
- [x] LineTarget — SUBSUMED (verified). Upstream `LineTargetValue` only feeds the `line` formation's
      anchor (follow the previous group member, a conga chain). The Rust `FollowFormation::Line` is a
      position-based rewrite (single line perpendicular to the leader's facing, slot per member) that
      forms a line a different way. No re-port.

### C. Class staples (#4)
- [x] Fear Ward (6346) — dwarf priest + TargetOfFearCastTrigger. CORRECTION: the proactive half
      (`FearWardParty`) was ALREADY done+wired (worklist under-claimed). DONE this run: the reactive
      `TargetOfFearCastTrigger` → `Bt::FearWardIncoming` (pre-ward an ally the instant an enemy starts
      a fear cast), via a data-driven `spell_applies_fear` seam (checks `apply_aura` for AURA_MOD_FEAR).
- [x] conjure food/water FOR THE PARTY — give_food/give_water + PartyMemberWithoutFood/Water.
      CORRECTION: `GiveConjured` (hand a spare stack to a foodless member) was ALREADY done+wired.
      DONE this run: `Bt::ConjureForParty(food)` — a well-fed mage now conjures a stack when a nearby
      member lacks food/water and it carries no spare (the `PartyMemberWithoutFood/Water` half).
- [x] PartyMemberToRemoveRoots — free a rooted ally. DONE: `bot_rooted_party_member` seam (a group
      member, self included, with AURA_MOD_ROOT or AURA_MOD_DECREASE_SPEED, not stealthed) +
      `Bt::FreeRootedAlly` (paladin Blessing of Freedom, 1044) wired into the paladin reactive.

### D. Misc behaviours (#6)
- [x] AvoidMobs (set avoid area) — nav area-cost. **CORE DONE** (FFI d5a6bfc1 + integration 5e50a688);
      only the multi-hazard set is a bounded follow-up. The bot now routes around hostile mob packs
      while travelling: `bot_move_avoiding_mobs` gathers nearby hostiles (SetAvoidAreaAction's filter:
      hostile creatures, not service NPCs, not trivially low-level), builds avoid circles, calls
      `nav.find_path_avoiding`, and steps toward the route's next waypoint (straight-move fallback like
      GeneratePathAvoidingHazards). `World::move_to_avoiding_mobs` + native delegate; `tick_travel`
      routes the travel leg through it when `StrategyFlags::AVOID_MOBS` (bit 17, default-on in the kit,
      previously inert) is set. Bounded: a fixed wide-berth radius (vs GetAttackDistance×2.5) + single
      avoid area/cost (vs 12/13 two-tier); applied to the travel move (the Rust bots move via
      straight-line splines, not nav-pathed routes, so there's no automatic path-gen to bias). The
      multi-hazard set is now DONE too (commit 47294bd7): AvoidGroundHazard upgraded from single-nearest
      to the full MoveAwayFromHazard search — gathers EVERY live hazard GO of the entry, finds the
      closest the bot is inside, and runs the 10-angle search for a point clear of ALL hazards
      (IsHazardNearby) + reachable (can_reach), via the new gameobject_positions_by_entry seam; Magmadar
      lava bombs now handle multiple simultaneous bombs. Bounded: hazards are the live GOs (no
      StoredHazardsValue expiration/guid memory — ground hazards are visible GOs, so a live scan is the
      set; memory only matters for invisible lingering hazards, not modelled). **AvoidMobs FULLY DONE.**
      The FFI design: the full C++ FFI
      `find_path_avoiding` exactly per the g13 design — `pathfind::Map::FindPathAvoiding` marks the
      navmesh polys within the avoid circles to a fresh high-cost area, raises that area's query-filter
      cost so the planner routes around them, runs the path query, then restores every touched poly's
      area + the filter cost within the one call (no persistent cross-bot leak; cleaner than upstream's
      persistent marking). Threaded through all FFI levels: pathfind_c_bindings → namigator-sys extern →
      namigator PathfindMap::find_path_avoiding → crates/nav NavMap::find_path_avoiding (no zones = plain
      find_path). Builds + links clean; nav clippy/tests green. **NEWLY-FOUND DESIGN CHOICE for the
      AI-side slice (SetAvoidAreaAction + the avoid-mobs gate):** the Rust bots do NOT nav-path their
      movement — `creature_move_point` sends a STRAIGHT-LINE spline to the target (nav is used only for
      reachability/LoS/height checks + the travel index), so upstream's "mark navmesh → the path
      generator automatically routes around" has NO automatic consumer here. The integration must
      instead compute an avoidance route per move and step the bot along it: a `bot_path_avoiding_mobs`
      seam that gathers nearby hostiles (avoid circles at ~2.5×/1× attack-dist per the SetAvoidArea
      radii), calls `nav.find_path_avoiding`, and returns the next waypoint; then gate the bot's
      travel/grind move leaves on `StrategyFlags::AVOID_MOBS` (bit 17, already in the kit combat/noncombat
      base but inert) to move toward that waypoint instead of straight to the goal. Plus fold in the
      deferred multi-hazard set (StoredHazardsValue/AddHazardValue + MoveAwayFromHazard's 10-angle
      search). This is a bounded movement-integration slice — the hard FFI is done.
      (execution pending — warrants a fresh focused context for the C++ FFI build cycles):
      * FFI mechanism CONFIRMED FEASIBLE. `pathfind::Map::FindPath` (Map.cpp:571) uses the Map's
        `m_queryFilter`, so `m_queryFilter.setAreaCost(area,cost)` DOES bias pathfinding. namigator
        zeroes every walkable poly's AREA and stores its semantics (Ground/Liquid/Steep/Wmo) in poly
        FLAGS instead (MeshBuilder.cpp:397-411). So all polys start at area 0 (cost 1.0) → marking
        avoid polys to a fresh area 12/13 + setAreaCost(12/13, high) routes paths around them. The
        upstream `curArea != 8 && curArea < area` upgrade-guard collapses to `curArea < area` (no area
        8 in namigator). Map.hpp already has `GetNavMesh()/GetNavMeshQuery()` (const) — add non-const
        `SetArea(x,y,z,area,range)` (findNearestPoly → findPolysAroundCircle(range) → setPolyArea per
        poly, upgrade-only) + `SetAreaCost(area,cost)` ON the Map (touch m_navMesh/m_queryFilter
        directly), then C bindings (pathfind_c_bindings.{hpp,cpp}: pathfind_set_area/_set_area_cost) →
        -sys lib.rs extern decls → crates/nav wrapper (each unsafe block a // SAFETY:).
      * ARCHITECTURAL SUBTLETY TO SOLVE FIRST: namigator's `Map` is SHARED by every bot on a map
        (`crates/nav` hands one Map per map), and setPolyArea mutates that shared navmesh persistently.
        Marking avoid-zones for bot A would corrupt bot B's paths and ACCUMULATE across ticks. MaNGOS
        tolerates this because its setArea is overwritten every pathfind, but here it needs an explicit
        design: e.g. clear/reset the avoid-marked polys after the path is computed (track the marked
        poly refs and reset their area to 0), OR keep a per-bot scratch query+filter. Resolve this
        before writing the C++ — a wrong version silently breaks ALL pathfinding.
      * Then port `SetAvoidAreaAction` (area 12 @ 2.5×attack-dist, area 13 @ attack-dist over nearby
        hostiles) + the `avoid mobs` strategy gate, and fold in the deferred multi-hazard set
        (StoredHazardsValue/AddHazardValue/HazardsValue + MoveAwayFromHazard's 10-angle search).
- [x] WorldBuffTravelStepValue — DM tribute step machine. VERIFIED CONTENT+INFRA BLOCK (not built —
      a step machine would fly bots across continents to buffs that don't exist on this server). The
      `wbuff travel` strategy is opt-in/default-off upstream (AiFactory adds only `wbuff`, the simple
      ApplyWorldBuffs which is already ported as `strategies::wbuff` + `Bt::ApplyWorldBuffs`). The big
      travel sequence farms world buffs whose GRANTING MECHANISMS are NOT ported into OMaNGOS,
      verified by grep across crates/content + world_state + data: **Rallying Cry of the Dragonslayer
      (22888)** + **Spirit of Zandalar (24425)** + **Warchief's Blessing (16609)** = the
      Onyxia/Nefarian/Zandalar head-turn-in WORLD EVENTS are unported (no script/world_state applies
      them); **Songflower Serenade (15366)** = the Cleansed Songflower GOs (entries 164886, 171939,
      174594…) are not spawned/modeled; **DM tribute (22817/22818/22820)** = `dire_maul.rs` models
      only the Gordok tribute CHEST loot tier, NOT the player tribute-buff application. So every step's
      destination grants nothing. PLUS infra: (a) the DM tribute step needs a solo/group bot to ENTER
      Dire Maul North = the recorded bot-instancing block (a bot can't be hosted in an instance it
      enters without a master; `bot_instance_entry_portal` requires a master on the dest map; solo
      auto-teleport into dungeons is deliberately disabled); (b) the STEP_DM_PORTAL/STEP_PORTAL_HOME
      mage-portal cast→spawn-GO→group-click→teleport pipeline is unmodeled. `bot_take_taxi_toward`
      (the flight half) IS built. Building the step machine is inert scaffolding for a blocked feature
      (no-stub rule) — recorded, not coded. Unblocks when the world-buff events + Songflower GOs +
      solo-bot instancing land.
- [x] Trade give/enchant — ItemsUsefulToGive / ToEnchant. ENCHANT half PORTED; GIVE half is a
      named cross-bot architecture-block. The whole item is upstream's RpgPlayerStrategy bot-to-bot
      trade flow. **RpgEnchant DONE** (commit f33da8e9): `Bt::RpgEnchant` (tick_rpg_enchant) — an
      enchanter bot upgrades a nearby friendly bot's already-enchanted gear when a known enchant
      outweighs the current one (weighted by the *enchanter's* class/spec, a faithful upstream quirk).
      Wired into rpg_subtree (weight 1.029). New seams bot_enchant_trade_candidates (scan nearby
      same-faction bots' worn items fitting an enchant spell via the server spell store's
      EquippedItemClass/InventoryTypeMask + an existing perm enchant) + bot_apply_trade_enchant
      (consume reagents → apply via the existing apply_trade_enchant path); pod
      BotEnchantTradeCandidate. Bounded: upstream runs a two-sided trade window; we apply the enchant
      directly to the worn item (its outcome), only upgrading already-enchanted items (upstream skips
      bare items). **GIVE half (ItemsUsefulToGiveValue) = NAMED cross-bot architecture-block:** the
      faithful criterion gives an item that is junk to ME (my item_usage ∈ {None,Vendor,Ah,BrokenAh,
      Disenchant}) AND useful to the OTHER bot (its item_usage ∉ that set). The receiver's item_usage
      is a per-bot AI-layer classification (equip weights, etc.) that is NOT reachable from the giver's
      independent in-map tick — bots tick sequentially each with its own NativeWorld, there is no
      cross-BotState query, and re-deriving item_usage map-side would duplicate the deliberately
      AI-layer item brain. A faithful build needs a two-sided receiver-evaluated trade-offer protocol
      (each bot runs its own item_usage on its own tick) — a subsystem, not a leaf. NOT approximated
      with a CanUseItem proxy (would not be faithful). **GIVE HALF NOW DONE (75426f5a):** built exactly
      that receiver-evaluated protocol — a map-side offer store (HashMap<receiver,Vec<(giver,item)>>) +
      Bt::RpgTradeGive (giver records its junk items as offers to a nearby friendly same-faction bot
      via the isFriend gate) + Bt::RpgAcceptGive (receiver runs ITS query_item_usage on each offer,
      accepts a useful one, pulls via the existing bot_give_shared_item). Wired into rpg_subtree above
      RpgEnchant (weight 1.030).
- [x] PassLeadershipToMasterAction — VERIFIED N/A. Passes group leadership to the human master
      (the "leader" world-packet action). With no real-player master (factory_has_real_player_master
      always false), there is no master to pass leadership to.
- [x] InventoryChangeFailureAction — VERIFIED N/A. `requester = event.getOwner() ? : GetMaster()`;
      `if (!requester) return false`. It whispers an EQUIP_ERR explanation to the human master/owner.
      No master/owner in the autonomous model → it returns false (no-op). Nothing to surface to.

### E. Uncertain → verify then port (#7)
- [x] ManaSaveLevelValue — ARCHITECTURE-MISMATCH (verified). The `save_mana` knob is stored +
      set/queried via chat commands (settings.rs), but its two upstream reads both need mechanisms the
      BT/BDI rewrite intentionally lacks: `SpellIdValue` downranks spells by `round(save level)` (the
      Rust port casts max-rank constants — no dynamic rank selection), and `SaveManaMultiplier` zeroes
      an action's relevance to delay a mana-spell recast by `10*save level`s (no per-action relevance
      multiplier in the BT). The conserve-mana strategy (`StrategyFlags::CONSERVE_MANA`) covers the
      mana-conservation intent. No clean faithful read exists without re-architecting the cast model.
- [x] RpgSpellClickTrigger — INFRA-BLOCK. Vanilla path = `CanSpellClick(target)` → send a spell-click.
      Data exists (`vanilla.npc_spellclick_spells`, 99 rows) but the SERVER has NO spell-click
      subsystem: no table loader, no `CanSpellClick` predicate, no `CMSG_SPELLCLICK` handler / click→
      cast resolution. That's a cross-cutting server feature (affects real players too), not a bot
      seam — and this is a flavour RPG idle behaviour. Build the subsystem before this RPG sub-action.
- [x] SpellCastUsefulValue — SUBSUMED (verified). Its anti-redundant-cast checks are already covered:
      mid-cast/channel re-cast → the `self_is_casting()`/`self_is_channeling()` guards in every cast
      handler; auto-repeat re-trigger → the ranged auto-shot subsystem's own loop; weapon re-imbue →
      the shaman imbue's `bot_weapon_enchanted` skip (imbues.rs). No re-port.
- [x] HireAction — DONE (8dd72af4 + ef8c6abc), the whole subsystem built (the prior block was lifted).
      (a) trade-reaction: `Bt::AcceptTradeRequest` rewired to the faithful TradeStatusAction money
      branch — `bot_pending_trade_offer` polls `self.trades` for a real player's accepted trade, the
      leaf accepts a fair gold gift (delta = trader_money − bot_money ≥ 0), and
      `bot_accept_trade_add_discount` completes the trade + folds delta into
      `trade_discount_<traderLow>` in the random-bot KV (AddTradeDiscount); wired into the non-combat
      maintenance upkeep so the discount actually accumulates. (b) hire trigger: `bin/portal`
      `hire_bot` server fn + /hire page — reads the discount KV + char-count + bot/requester level,
      applies HireAction's gates (cap<10, bot.level≤requester.level, discount≥(1+level/10)·5000·level),
      sets the bot's money and moves its character row to the player's account (which removes it from
      the pool, since the login scan only takes kind='bot' accounts). parser.rs "hire"→Trainer alias
      dropped (upstream "hire" is HireAction). Below is the original block analysis, retained for
      context.
  NAMED ARCHITECTURE-BLOCK (superseded): the whole player↔bot direct-interaction
      layer it sits on is absent in the autonomous native model (verified in code, not just "no master"):
      (1) the bot does NOT react to a player-initiated trade — `Bt::AcceptTradeRequest` exists but is
      WIRED INTO NO strategy/subtree (only tests reference it), and there is no incoming-trade poll/
      trigger, so the trade-discount familiarity can never accumulate; (2) there is NO AddTradeDiscount
      hook on trade completion; (3) the player→bot chat-command channel is unwired — `playerbot_chat_command`
      is referenced only in doc comments, no caller routes a real player's whisper to a bot's command
      parser (and parser.rs maps "hire"→Trainer wrongly); (4) `factory_has_real_player_master` is always
      false. HireAction (`HireAction.cpp`: master char-count<10, bot.level≤master.level,
      GetTradeDiscount≥5000·level·(1+level/10), UPDATE characters SET account) is the apex of that absent
      layer. Faithful build = a real multi-part subsystem, ALL inert on an autonomous-only server (it only
      matters when a real player trades gold to bots then hires one): (a) a poll-based trade-reaction on
      the bot tick (read the bot's incoming `self.trades` state → TradeStatusAction accept/reject over
      money+item valuation → accept) + AddTradeDiscount writing `trade_discount_<playerGuid>` to the bot
      KV (bot_kv_set exists); (b) GetTradeDiscount read (bot_kv_get); (c) the hire trigger — a `bin/portal`
      "hire bot" action (the prompt's "via the portal") reading the discount + char-count + level, OR the
      unwired in-game command channel; (d) the cross-account transfer (UPDATE characters SET account +
      remove from the random pool). Building only the read/transfer without (a) the accumulation source
      would be scaffolding for a blocked feature (no-stub rule). Pieces enumerated for a future session;
      not built this run — prioritised the higher-value, fully-designed, autonomous-relevant AvoidMobs.

### F. Partials (done except a named branch)
- [x] ThreatStrategy AoE-50% branch — needs per-action threat-type metadata (ActionThreatType
      NONE/SINGLE/AOE, Action.h:52); suppress AoE-typed actions when threat::aoe >= 50% in a group.
      DONE: `aoe_threat_pct`/`aoe_threat_suppressed` in bt.rs gate the `CastAoEOnTarget` handler (the
      Rust AoE-typed action) — grouped + `threat` strategy + ≥50% max relative threat across attackers
      → Failure, so the Sel falls through to single-target. Reuses `relative_threat_pct`.
- [x] LeaveFarAway InBattlegroundQueue gap — per-bot BG-queue-membership read for the isUseful gate.
      DONE: ungated `WorldCommand::BotInBgQueue` → registry-owned `BgQueue::is_queued_any` →
      `WorldHandle::bot_in_bg_queue` → `MapAccess::bot_in_battleground_queue` (block_on_in_place) →
      `World::bot_in_battleground_queue` seam; `leave_far_away_useful` now returns false when queued.
- [x] world_diff_sample (#8) — consumer/PID loop + sampler symbols exist but the native source
      (`random_mgr_world.rs:248`) returns `WorldDiffSample::default()`; wire the real tick-diff.
      DONE: `WorldDiffMeter` (lock-free EWMA + high-water max) in `tick_metrics.rs`, fed by every map
      task's world tick via `WorldHandle::record_tick_diff`, read non-destructively by the PID + `_diff`.
- [~] FlagCarrier / broader BG tactics — the core node-rotation + flag-carrier play is DONE; only
      minor/heavy refinements remain. DONE: WSG carry-home (8a4ead91); **AB node-rotation** (89dcbf7e —
      role-based defender/attacker × node ownership, `bot_select_bg_node` + `Bt::BgMoveToNode`, tested
      `ab_node_role_target`); **WSG escort/hunt flag carrier** (0886dd18 — supporters escort our FC /
      hunt the enemy FC via `bot_wsg_flag_carrier_target` + `Bt::BgEscortFlagCarrier`); **AV
      node-rotation** (9fec4e66 — `av_node_role_target`, same seam/leaf, coarser since AV tracks only a
      node owner with no contested state). (a) **AV endgame DONE (5eea5940):** boss-rush
      (enemy_general_vulnerable when none of the enemy's 5 defensive towers/keep is still
      enemy-controlled → target the boss creature — verified all four bosses/captains ARE spawned on
      map 30: Drek'Thar 11946, Vanndar 11948, Galvangar 11947, Balinda 11949), Snowfall proximity
      (supporters), and captain rally+attack (non-supporters, getDefendersCount ported as the rally
      tally). AV_* named locations loaded map-side (load_av_named_locations). Seam bot_av_endgame_target
      + Bt::BgMoveToAvObjective wired above BgMoveToNode. (b) **WSG hide DONE (8983df68):** a carrier
      whose own flag is also taken (can't cap) retreats to a WS_FLAG_HIDE_<team> spot until ours
      returns, by extending bot_wsg_carry_home (pure wsg_hide_spot, guid%5 sticky pick). The "patrol"
      branch is VERIFIED-DEAD upstream (gated `role > 9` but bg role = urand(0,9), commented "test
      patrol") — not ported. All BG tactics now in. **ENTIRE WORKLIST COMPLETE.**

## Sequencing (by correctness impact, not ease)
1. **F** partials (smallest, finish what's started): world_diff_sample, ThreatStrategy AoE-50%,
   LeaveFarAway BG-queue gap.
2. **B** combat target-selection (verify-subsumed first).
3. **C** class staples + **E** small uncertain (ManaSave/RpgSpellClick/SpellCastUseful).
4. **A** maintenance autonomy (the bulk; do SecurityCheck/HomeBind/Reset/RememberTaxi/SkipSpells
   before the L-sized Mount economy + Craft accumulator).
5. **D** misc (PassLeadership/InventoryChangeFailure/Trade/WorldBuffTravel small; AvoidMobs last).
6. **XL/decisions**: AvoidMobs (per decision) + HireAction (per decision) + the broader BG tactics.
