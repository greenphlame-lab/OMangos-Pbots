---
area: game/Entities/ItemHandler.cpp (vendor arm) + Player vendor paths
slice: HandleListInventoryOpcode/SendListInventory, HandleBuyItemOpcode(+InSlot), HandleSellItemOpcode, HandleBuybackItem, HandleRepairItemOpcode; Player::BuyItemFromVendor, GetReputationPriceDiscount, DurabilityRepair(All); VendorItemData limited stock + restock; SMSG_LIST_INVENTORY / SMSG_BUY_ITEM / SMSG_SELL_ITEM / SMSG_BUY_FAILED
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (deep-check minors batch 3, 2026-10-21)
checked: 2026-08-07
---

# Summary
The core vendor economics are faithful: price math (floor(BuyPrice*discount)), the
Honored + PvP-Sergeant discount tiers, limited-stock depletion/restock arithmetic
(including the timestamp-remainder discard and entry-erase-on-full semantics), the
money cap clamp, the buyback field triple/expiry stamp, and all four wire layouts +
error-enum values check out against the upstream lines byte-for-byte. All prior
BURNDOWN fixes spot-checked and still in place. What diverges is the *shell* around
the economics: the port gates vendor interaction on `Unit::CanInteract` only and
never ported the `GetNPCIfCanInteractWith`/`CanInteractNow` layers (distance, dead
or fighting vendor, lost-control player), the repair and buyback paths validate even
less, and a handful of secondary behaviors (repair-all scope, partial-sell quest
check, GM bypass, empty-list trailing byte, sell-time spell interrupt, buyback stack
merge, interaction pause) are missing. **8 CONFIRMED (1 major, 7 minor), 6 FLAGGED.**

# Findings (CONFIRMED-DIVERGENCE — passed all four gates)

## F1: Vendor/repair/buyback interaction gates reduced to `CanInteract` (no distance, no CanInteractNow, buyback ungated) [severity: major]
- C++: Player.cpp:2414-2453 (`GetNPCIfCanInteractWith`) — requires `!IsTaxiFlying()`,
  `!hasUnitState(UNIT_STAT_CAN_NOT_REACT_OR_LOST_CONTROL)`, the npc-flag mask,
  `CanInteractNow(unit)` (Relations.cpp:617-661: charmer checks both sides, dead
  player unless ghost, dead vendor unless INTERACT_WHILE_DEAD, shapeshift gate,
  **vendor in combat** `UNIT_FLAG_PET_IN_COMBAT || GetVictim()`), and
  `IsWithinDistInMap(this, INTERACTION_DISTANCE /*5.0f, ObjectDefines.h:25*/)`.
  Every handler in the slice routes through it; `BuyItemFromVendor` additionally
  gates `IsAlive()` (Player.cpp:17540) and answers `BUY_ERR_DISTANCE_TOO_FAR` (=5,
  Item.h:119) when it fails (Player.cpp:17554). `HandleBuybackItem` requires it too
  (ItemHandler.cpp:608-613), `HandleRepairItemOpcode` with `UNIT_NPC_FLAG_REPAIR`
  (NPCHandler.cpp:996).
- Rust: world.rs:59196-59222 `can_interact` is a faithful `Unit::CanInteract` only
  (uninteractible flag 0x0200_0000 ✓, npc flags, ghost, mutual reaction). No caller
  adds distance or the CanInteractNow layer: `send_vendor_list` (17582), `buy_item`
  (17717), `sell_item` (17886-17888) use it bare; `repair_items` (18390-18394)
  checks ONLY the REPAIR npc flag (no hostility/uninteractible/distance at all);
  `buyback_item` (18527+) validates NOTHING about the vendor guid. Dispatch
  (server.rs:2099-2133, 2392-2406) adds no gate. Buy's vendor-fail error is
  `CantFindItem` (=0) instead of upstream's `DistanceTooFar`; list's vendor-fail is
  silent instead of upstream's `SELL_ERR_CANT_FIND_VENDOR`.
- Difference: any packet naming a vendor guid on the same map transacts from any
  range, while dead (unreleased), stunned/feared, on taxi, or with the vendor mid-
  fight or dead. Concrete stock-client input: vendor window open, vendor gets pulled
  into combat (city raid) → upstream refuses the purchase, omangos sells. Modified
  client/bot: sell trash + full repair from anywhere in the zone. Could not refute:
  greps for INTERACTION_DISTANCE show it applied to tabard/gossip paths
  (world.rs:72443, 77121) but never to the vendor slice.
- Reachability: every vendor row in the DB; the exploit needs only a cached guid.
- Suggested fix: port `GetNPCIfCanInteractWith` as one shared helper (flag mask +
  CanInteractNow layer + 5yd check) and route all five handlers plus buyback
  through it; return the upstream error codes on failure.
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): Vendor list/buy/sell/buyback/repair all route through npc_if_can_interact with upstream's answers: list and buyback -> null-creature SELL_ERR_CANT_FIND_VENDOR, sell -> CANT_FIND_VENDOR naming the item, buy -> IsAlive then unknown-item CANT_FIND_ITEM then BUY_ERR_DISTANCE_TOO_FAR, repair silent. Updated every_npc_service_handler_refuses... (hostile vendor now answers CANT_FIND_VENDOR; player is a hunter) and the buyback tests (real vendor in reach). Added Dbc::push_repair_cost seam. Commit 012b8bbd. Test: world::tests::vendor_handlers_refuse_a_vendor_out_of_reach_or_fighting (RED before, GREEN after).

## F2: Repair-all scope wrong — skips items inside equipped bags, repairs (and charges for) bank items [severity: minor]
- C++: Player.cpp:4626-4639 (`DurabilityRepairAll`) — builtin slots
  EQUIPMENT_SLOT_START..INVENTORY_SLOT_ITEM_END (0-38) **plus** contents of
  equipped bags (j=19..22, i=0..MAX_BAG_SIZE); comment "bank, buyback and keys not
  repaired".
- Rust: world.rs:18407-18414 — all-items filter is `item.bag == BUILTIN_BAG`, which
  excludes bag contents (their `bag` is 19-22) and *includes* bank slots 39-62 and
  bank-bag containers 63-68 (the load query entities/player/items.rs:157-166 loads
  every `character_inventory` row into `player.items`).
- Difference: "Repair All" leaves the spare weapon in your bag broken and silently
  bills you for damaged gear parked in the bank. Input: damaged item at bag 19 slot
  0 → upstream repaired, omangos not; damaged item at builtin slot 40 → upstream
  untouched, omangos repaired + charged.
- Reachability: every player carrying damaged gear in bags — everyday path.
- Suggested fix: filter to `(bag == BUILTIN && slot < 39) || (19..=22).contains(bag)`,
  iterating equipment first to keep the run-out-of-money order close to upstream.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): Repair All scope/order = built-in slots 0-38 then equipped-bag contents; bank excluded. Commit 0b6e8a52. Test: world::tests::repair_all_mends_the_bags_but_not_the_bank.

## F3: Partial-stack sell skips the quest-objective recheck [severity: minor]
- C++: ItemHandler.cpp:567-587 — the split arm calls
  `_player->ItemRemovedQuestCheck(pItem->GetEntry(), count)` (line 579) exactly like
  the full-stack arm (591).
- Rust: world.rs:17946-17987 (partial arm) — shrinks the stack, persists, clones for
  buyback; no `quest_item_removed` call. The full arm calls it (18017).
- Difference: sell 3 of 10 quest-required items → upstream flips the log slot back
  to incomplete; omangos leaves it "complete" until some other inventory event
  triggers `quest_completion_update`.
- Reachability: 679 sellable stackable quest-required items (item_template ⋈
  quest_template reqitemid, sellprice>0, stackable>1).
- Suggested fix: call `self.quest_item_removed(player_guid, item.entry)` at the end
  of the partial arm too.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): Partial-stack sale calls quest_item_removed. Commit 0b6e8a52. Test: world::tests::a_partial_sale_rechecks_the_quest_and_interrupts_the_cast.

## F4: Empty-after-filtering vendor list drops the trailing "no inventory" byte [severity: minor]
- Resolution: DEEP_W0 triage 2026-10-19: crates/wire/src/server/vendor.rs:136-140 `if count == 0 { body.push(0); }` in list_inventory, used by send_vendor_list world.rs:19149; matches C++ ItemHandler.cpp:798-803
- C++: ItemHandler.cpp:798-803 — when the visibility filters leave `count == 0` the
  packet still appends `uint8(0)` ("Vendor has no inventory") after the count byte.
- Rust: world.rs:17668-17674 sends typed `SMSG_LIST_INVENTORY` unconditionally; the
  crate (wow_world_messages vanilla smsg_list_inventory) writes guid + count(0) and
  no tail, so the filtered-to-zero case emits a 9-byte body where upstream emits 10.
  (The no-vendor-data case at 17596-17601 hand-appends `[0,0]` correctly.)
- Difference: exact bytes: upstream `guid|00|00`, omangos `guid|00`. The 1.12 client
  reads the error byte when count==0.
- Reachability: vendors 14753/14754 (73 rows each, ALL condition-gated) and 6929/
  7731/9356/12196; plus fully race-gated vendors (384, 1261, 1460, …) opened by the
  wrong race — DB-verified `bool_and(condition_id<>0)` / `bool_and(allowablerace…)`.
- Suggested fix: when the filtered list is empty, send the same raw
  `guid + [0,0]` body used by the no-vendor-data branch.

## F5: No GM bypass on vendor list filters / buy condition [severity: minor]
- C++: ItemHandler.cpp:760-777 wraps the class/race/rep-rank/condition row filters
  in `if (!_player->IsGameMaster())`; Player.cpp:17615 skips the buy condition for
  GMs (`crItem->conditionId && !IsGameMaster() && !IsConditionSatisfied…`).
- Rust: world.rs:17615-17635 filters unconditionally; buy condition at 17732-17735
  likewise — `self.sim.gm.mode` exists (is_gamemaster, world.rs:2551/3442) but is
  not consulted.
- Difference: a `.gm on` operator cannot see or buy condition/race/class-hidden
  vendor rows.
- Reachability: any GM at e.g. vendor 14753.
- Suggested fix: skip the four row-filters and the buy condition when
  `self.sim.gm.mode.contains(&player_guid)`.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): GM bypass for vendor list filters and buy condition; vendor is condition source. Commit 0b6e8a52. Test: world::tests::a_game_master_sees_and_buys_condition_gated_vendor_rows.

## F6: Selling does not interrupt the player's cast [severity: minor]
- C++: ItemHandler.cpp:577 and 590 — both sell arms call
  `_player->InterruptNonMeleeSpells(false)` before moving the item.
- Rust: world.rs:17866-18020 `sell_item` — no interrupt anywhere on the path.
- Difference: selling mid-cast (e.g. during a 10s Hearthstone channel-cast) lets
  the cast finish; upstream cancels it.
- Reachability: any right-click sell while casting; bots do this freely.
- Suggested fix: invoke the existing non-melee interrupt helper at the top of both
  sell arms.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): Both sell arms interrupt the seller's non-melee cast (mutation-checked). Commit 0b6e8a52. Test: world::tests::a_partial_sale_rechecks_the_quest_and_interrupts_the_cast.

## F7: Buyback restore never merges into existing stacks [severity: minor]
- C++: ItemHandler.cpp:626-637 — `CanStoreItem(NULL_BAG, NULL_SLOT, dest, pItem…)`
  runs the full `_CanStoreItem` walk (partial stacks topped up first), and failure
  reports the specific `InventoryResult` via `SendEquipError(msg, pItem, …)`.
- Rust: world.rs:18570-18574 — `first_free_slot` (item_helpers.rs:95-114) only finds
  an empty backpack/bag slot; failure is always `INVENTORY_FULL`.
- Difference: buy back 5× Heavy Runecloth with a 15/20 stack in bag and zero empty
  slots → upstream merges and succeeds; omangos refuses with "Inventory is full".
  When slots exist, upstream merges anyway (one stack) vs omangos (new slot).
- Reachability: every partial-stack sell + buyback; everyday.
- Suggested fix: route the restore through the `store_new_item_plan`-style walk
  (an item-preserving variant), or at minimum try stack-merge before first-free.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): Buyback stores along inventory_plan (merge into stacks first, free slot for remainder, fully merged object destroyed); refusal names the item. Commit 0b6e8a52. Test: world::buyback_state::tests::a_bought_back_stack_merges_into_a_partial_stack_in_full_bags.

## F8: Opening a vendor does not pause a moving vendor [severity: minor]
- C++: ItemHandler.cpp:720-722 — `if (uint32 t = pCreature->GetInteractionPauseTimer())
  pCreature->GetMotionMaster()->PauseWaypoints(t);` (Creature.h:821).
- Rust: world.rs:17568+ `send_vendor_list` — no pause; `interaction_pause_timer`
  exists in config.rs:785/799 (default 180000) but has zero consumers.
- Difference: a patrolling vendor keeps walking (out of the — currently unenforced —
  interaction range) while the window is open.
- Reachability: 3 waypoint-movement vendors + 1 wanderer in the spawn DB (the
  traveling salesmen).
- Suggested fix: on vendor open (and gossip), insert the escort/waypoint pause for
  the configured timer.

# Flagged (needs judgment)
- **Buyback eviction: upstream's dead-store bug.** Player.cpp:11013-11032: the
  "found empty → `slot = i; break;`" result is unconditionally overwritten by
  `slot = oldest_slot;` after the loop — when the cursor slot is occupied upstream
  ALWAYS lands on the oldest-timestamp slot of the scanned prefix, destroying a
  parked item even while a later slot sits empty (reachable: full ring → buy back
  slots 5 and 8 → two sells → third sell evicts the oldest despite slot 8 free).
  Rust (world.rs:18044-18068) does first-empty-else-oldest, i.e. what the upstream
  code *comments* but does not do. Preserves player items vs byte-faithful bug
  mirroring — dispatcher's call. (Also see ledger note: the npc__NPCHandler F6
  resolution text describes upstream incorrectly.)
- **Charged-item sell proration rounding**: upstream multiplies the uint32 price by
  a float32 ratio and truncates (ItemHandler.cpp:561-562); Rust does exact i64
  `money * charges / base` (world.rs:17940-17944). f32 artifacts (e.g. 1000×(3/5)f
  = 599.99994 → 599) make upstream 1 copper lower on some ratios. Sub-copper;
  mirroring would mean deliberately reintroducing float error.
- **Limited-stock lifetime**: upstream `m_vendorItemCounts` lives on the Creature —
  a grid unload/despawn instantly refills limited stock; Rust `sim.vendor_stock` is
  keyed (guid,item) and survives for the map's life, so the restock clock keeps
  running across unloads. Rust is arguably the intended behavior; exact parity
  would need despawn-time cleanup.
- **Buy-gate error precedence**: Rust checks the vendor-row condition before
  stock/rep/honor (world.rs:17732) where upstream checks it last (Player.cpp:17615)
  — a multi-fail row answers a different SMSG_BUY_FAILED code. DB shows 0 rows with
  both `maxcount>0` and `condition_id<>0`, so the stock-vs-condition case is
  unreachable; only rep/honor+condition combos could ever show it. Cosmetic.
- **Broken-item (0 durability) stat toggle**: upstream re-applies item mods when
  repairing a fully-broken equipped item (Player.cpp:4700-4701) because the loss
  path disabled them; the port appears to have no durability-0 stat disable at all
  (no such filter in inventory.rs/equipped_items), so the repair side is internally
  consistent. The gap belongs to the durability/stats subsystem, not the vendor
  slice — needs its own audit there.
- **Zero item-guid sell**: upstream returns silently before the vendor lookup
  (ItemHandler.cpp:485); Rust answers CantFindVendor/CantFindItem. Crafted packets
  only; harmless either way.

# Verified-faithful (checked, holds)
- Rep discount: 10% at Honored + 10% at PvP visualRank>=3 vs friendly faction,
  faction-0 templates never discount (world.rs:59312-59343 ≙ Player.cpp:18404-18428).
- Price math: `floor(BuyPrice * discount)` per unit on the list, `floor(BuyPrice *
  clicks * discount)` on buy; floor_discount (math.rs:84-98) matches the reference's
  float promotion + truncation.
- Money clamp: `entities::modify_money` clamps 0..=0x7FFF_FFFE == upstream
  `ModifyMoney`/`MAX_MONEY_AMOUNT` (Player.h:733, 1389-1395); sell proceeds route
  through it.
- Overflow headroom: max(buyprice)×255 = 2.55e9 < u32::MAX, max(sellprice×stackable)
  = 2.0e6 — no reachable wrap on either side (DB-verified).
- Limited stock: gate `total > current`, restock `diff = elapsed/incrtime` steps ×
  BuyCount, clamp/erase at maxcount, timer reset on purchase and on partial accrual
  (remainder discarded both sides) — world.rs:17806-17856 ≙ Creature.cpp:2562-2632.
  The `.max(1)` BuyCount guard and the `incr_time != 0` division guard are both
  unreachable (0 DB rows each) — faithful no-ops.
- Spell-charges sell multiplier: slot-1-only is safe — 0 items in the DB have their
  first negative-charge spell in slots 2-5 with a sell price; charges are stored
  negative in the port (world.rs:73046-73048), matching the ratio's sign contract.
- Buy gates: BuyCount×clicks total, count<1→1, ItemAlreadySold on stock shortfall,
  rep-faction fallback to the vendor faction when only a rank is set, honor gate on
  highest-ever rank OR level — world.rs:17740-17775 ≙ Player.cpp:17586-17613.
- List row filters: BoP-class hide, race hide, rankless-rep hide vs vendor faction
  (vendor_rep_rank_hidden, world.rs:82545) ≙ ItemHandler.cpp:762-776; MAX_VENDOR_ITEMS
  = 128 both sides (Creature.h:524); unlimited rows send 0xFFFFFFFF.
- Wire: SMSG_LIST_INVENTORY item record order (index,item,display,count,price,
  maxdur,buycount), SMSG_BUY_ITEM (guid,slot+1,new-count-or-FFFFFFFF,clicks),
  SMSG_BUY_FAILED (guid,item,u8), SMSG_SELL_ITEM (guid,item,u8) all match upstream
  construction; BuyResult/SellItemResult crate values == Item.h:115-134.
- SMSG_BUY_ITEM vendor_slot is the raw merged-list index +1 (mirrors upstream's
  FindItemSlot vs the list's visible numbering, including the inconsistency).
- Sell guards: non-empty-bag (contents keyed by the bag's 19-22 slot — no false
  positives from other slot ranges), currently-looted item, count>stack refusal,
  count==0→whole stack, SellPrice==0 refusal; success is silent (errors only).
- Buyback: slots 69-80 window math, price from the sale, cursor advance-and-stick,
  cursor pull-to-freed-slot on restore (world.rs:18504-18522 ≙ Player.cpp:11080-11081),
  expiry stamp `now - logintime + 30h`, eviction destroys the old item
  (SMSG_DESTROY_OBJECT + DB delete), field triple 624/1226/1238.
- Buy flow ordering: all-or-nothing store plan before money is taken — same net
  outcome as upstream's check→ModifyMoney→StoreNewItem.
- `UNIT_FLAG_UNINTERACTIBLE` = 0x0200_0000 verified against Unit.h:490 (tag correct).
- BURNDOWN spot-checks: rep discount (F1), rep-rank on list+buy (F2), 128-truncate
  (F4), buyback cursor (F6), charge proration (F1-vendor) all present and matching.

# Acknowledged divergences
- npc__vendor#F2 ACK unchanged: CMSG_BUY_ITEM_IN_SLOT honors only backpack-slot
  destinations (server.rs:2113-2124 falls back to normal placement for equipped-bag
  guids and garbage bag guids; no equip-new-item arm). Code matches the ACK's
  described state — not re-reported.
- Manager-singleton → map-service, typed-message, and Result-propagation idioms
  throughout the slice: behavior-preserving.

# Deferred (tracked)
- Equipped-bag buy destinations + equip-on-buy: owner = container-storage work
  (UPSTREAM_SYNC M4.l note). Nothing else in this slice is on a Missing-owners list.

# Ledger & tag discrepancies
- reports/parity/npc__NPCHandler.md F6 "Resolution" describes upstream
  AddItemToBuyBackSlot as "first empty slot, else the oldest" — the actual code's
  empty-slot assignment is a dead store (Player.cpp:11018 overwritten at 11032);
  upstream always takes oldest. The Rust code and its comment (world.rs:18042-18043)
  inherit the misreading. See Flagged.
- `config::Intervals::interaction_pause_timer` (config.rs:785) documents
  `InteractionPauseTimer` but nothing consumes it — either wire it (F8) or note it
  as unimplemented in the config docs.

# Out of scope
- None encountered (no Eluna/PlayerBot/SOAP/AHBot symbols in this slice).

# Coverage
- C++ symbols in slice: 14 (6 handlers + SendListInventory + BuyItemFromVendor +
  GetReputationPriceDiscount ×2 + DurabilityRepair/All + Get/UpdateVendorItemCurrentCount);
  all located in Rust via tags/search; none missing outright (gaps are behavioral,
  listed above).
- Delegated (gtker): SMSG_LIST_INVENTORY / SMSG_BUY_ITEM / SMSG_BUY_FAILED /
  SMSG_SELL_ITEM typed models verified field-by-field against upstream construction
  (this session); no golden byte tests found for these four vendor opcodes — noted,
  minor (non-movement/auth).
- Tests run: none available for this slice (TEST_CMD not provided); prior report's
  `cargo test -p world-core vendor` covers only the rep-rank filter.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): send_vendor_list pauses the vendor's waypoints via new shared MapState::pause_for_interaction. Commit 0b6e8a52. Test: world::tests::opening_a_vendor_pauses_its_walk.
