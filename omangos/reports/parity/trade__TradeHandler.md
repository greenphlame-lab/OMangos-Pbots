---
area: trade
slice: whole-file — TradeHandler.cpp (init/accept/cancel, slot set/clear, gold, two-phase accept + atomic swap, trade-enchant, distance/state validation)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-15
---

# Summary
The trade pipeline is ported with good structural fidelity: the pure model in
`crates/world-core/src/trade.rs` and the handshake/swap driver in `world.rs`
(`initiate_trade`..`apply_trade_money`). The two-phase accept gate, the
both-accepted-before-swap rule, the accept-flag clearing on any offer change,
the money re-validation, the remove-all-then-store ordering for an atomic
simultaneous swap, the gold swap, and the trade-enchant capture/apply are all
present and faithful. SMSG_TRADE_STATUS / SMSG_TRADE_STATUS_EXTENDED wire codes
delegate correctly to wow_world_messages and the enum values match the C++
`TradeStatus` 1:1. However, the port **drops the item-tradeability gate
entirely** (`Item::CanBeTraded` is never consulted in `set_trade_item` nor
re-checked in `accept_trade`), so a soulbound / bound / loot-generating /
non-empty-bag item can be placed and swapped — a real exploit-grade behavioral
divergence. Three smaller gaps: the `initiate_trade` state guards
(stunned / taxi-flying / logging-out, both self and target) are missing; the
SMSG_TRADE_STATUS_EXTENDED frame zeroes the enchant/random-property/wrapped/
creator display fields the C++ sends; and the caster's own trade window is not
refreshed when they apply an enchant. No golden/integration test exists for the
handshake or the swap — only three pure-model unit tests.

# Findings

## F1: Item tradeability (`CanBeTraded`) is never checked [severity: major]
- C++: `TradeHandler.cpp:719` (`HandleSetTradeItemOpcode`) rejects placing an
  item with `TRADE_STATUS_TRADE_CANCELED` when
  `tradeSlot != TRADE_SLOT_NONTRADED && !item->CanBeTraded()`; and
  `TradeHandler.cpp:291-313` (`HandleAcceptTradeOpcode`) re-checks
  `item->CanBeTraded()` for **every** traded item on **both** sides at accept
  time, cancelling the trade if any now fails (anti-cheat re-validation).
  `Item::CanBeTraded` (`Entities/Item.cpp:797`) rejects soulbound items,
  non-empty / bag-position bags, items that cannot currently be unequipped,
  the item currently being looted, items with generated loot, and items bound
  by a soulbound enchant.
- Rust: `crates/world-core/src/world.rs:11341-11382` (`set_trade_item`) finds
  the item by `(bag, slot)` and places it with no tradeability test;
  `world.rs:11459-11508` (`accept_trade`) re-validates only range and money,
  never `CanBeTraded`. `OwnedItem` (`entities.rs:83`) carries no soulbound /
  bound runtime flag and no `bonding`, so the check is not merely omitted —
  the state it needs is not modelled. (The mail and auction paths *do* gate on
  `bonding` at `world.rs:27985` and `world.rs:28565`, so the omission is
  trade-specific, not a project-wide stance.)
- Difference: a soulbound item (e.g. an equipped epic, `bonding==1` once bound)
  can be dropped into a trade slot and will change hands on accept. Concrete
  repro: player A equips a BoP weapon, `CMSG_SET_TRADE_ITEM` slot 0 → C++
  answers `TRADE_STATUS_TRADE_CANCELED`; the Rust port accepts the placement
  and, once both accept, transfers the bound item to player B. Same for an
  item with generated (unlooted) loot or a non-empty bag.
- Suggested fix: model item bound/soulbound state on `OwnedItem` (at minimum
  template `bonding` plus a runtime "is-bound" bit) and reject in
  `set_trade_item` for `trade_slot != TRADE_SLOT_NONTRADED`, plus a both-sides
  re-check in `accept_trade` mirroring `TradeHandler.cpp:291-313`.
- Resolution: added `World::item_can_be_traded` (`world.rs` near
  `trade_slot_info`) mirroring `Item::CanBeTraded` — rejects soulbound items
  (template `bonding==1` BoP / `bonding==4` quest, the same gate mail/auction
  already apply via `loot_store.item_info`) and bags that sit in a bag slot or
  still hold items (`container_slots>0` + nested/non-empty). `set_trade_item`
  (`world.rs`, the `(bag,slot)` lookup) now rejects with
  `SMSG_TRADE_STATUS::TradeCanceled` when `trade_slot != TRADE_SLOT_NONTRADED`
  and the item fails the gate; `accept_trade` re-checks both sides via the new
  `traded_items_still_tradeable` helper before completing. State NOT modeled
  (documented in `item_can_be_traded`): no per-instance runtime "is-bound",
  "being looted", or "has generated loot" bit exists on `OwnedItem` — those C++
  sub-conditions key off instance state the port lacks, and `CanUnequipItem`
  only fails here for the already-covered bind cases. Modeling the runtime
  is-bound bit would need a `character`/`item_instance` schema column +
  migration (shared files, out of scope for this dispatch).

## F2: `initiate_trade` omits the stunned / taxi-flying / logout guards [severity: minor]
- C++: `TradeHandler.cpp:576-639` rejects initiation when the initiator
  `IsStunned()` (`TRADE_STATUS_YOU_STUNNED`), `isLogingOut()`
  (`TRADE_STATUS_YOU_LOGOUT`), or `IsTaxiFlying()` (`TRADE_STATUS_TARGET_TO_FAR`),
  and symmetrically for the target: `IsTaxiFlying`
  (`TRADE_STATUS_TARGET_TO_FAR`), `IsStunned` (`TRADE_STATUS_TARGET_STUNNED`),
  `GetSession()->isLogingOut()` (`TRADE_STATUS_TARGET_LOGOUT`).
- Rust: `crates/world-core/src/world.rs:11151-11199` (`initiate_trade`) checks
  only: already-trading, alive (self/target), self-target, target-busy,
  hostile faction, and distance. No stun, taxi, or logout guard for either
  party. The state is available — stun via `auras.has_kind(unit,
  AURA_MOD_STUN)` (used at `world.rs:26673`), taxi via
  `!player.taxi_path.is_empty()` (used at `world.rs:29752`).
- Difference: in C++ you cannot open a trade while stunned or while either
  party is on a taxi / logging out; the Rust port lets such a trade open
  (subsequent accept still re-validates range, but not stun/logout). Player-
  observable: a stunned player can initiate and complete a trade. The matching
  status codes (`YouStunned`=15, `TargetStunned`=16, `YouLogout`=19,
  `TargetLogout`=20) exist in the wire enum but are never emitted from this
  path.
- Suggested fix: add the three self and three target guards to
  `initiate_trade`, emitting the corresponding `SMSG_TRADE_STATUS` codes.
- Resolution: `initiate_trade` (`world.rs`) now guards self `AURA_MOD_STUN`
  (`YouStunned`), self taxi (`!me.taxi_path.is_empty()` → `TargetToFar`),
  target taxi (`TargetToFar`) and target stun (`TargetStunned`), in the C++
  order. The two logout guards (`YouLogout`/`TargetLogout`) have no state to
  test — this port logs out immediately and holds no "logging out" session flag
  — so they are documented as not-modeled in the function rather than emitted.

## F3: SMSG_TRADE_STATUS_EXTENDED zeroes the item display detail fields [severity: minor]
- C++: `TradeHandler.cpp:94-107` (`SendUpdateTrade`) fills, per placed item,
  the wrapped flag, gift-creator guid, `PERM_ENCHANTMENT_SLOT` enchant id,
  item-creator guid, spell charges, suffix factor, random-property id, and
  lock id (alongside entry/display/count/durability).
- Rust: `crates/world-core/src/trade.rs:98-124` (`extended_update`) +
  `TradeSlotInfo` (`trade.rs:78-92`) only populate entry, display_id,
  stack_count, spell_charges, max_durability, durability. `wrapped`,
  `gift_wrapper`, `enchantment`, `item_creator`, `item_suffix_factor`,
  `item_random_properties_id`, and `lock_id` stay at their `TradeSlot::default()`
  (0). The vanilla `TradeSlot` wire struct does carry all these fields, so the
  frame is well-formed but understated.
- Difference: a "… of the Bear" suffix item or an enchanted/wrapped item shows
  in the partner's trade window without its random-property suffix, enchant
  glow, gift-creator, or charges-from-suffix. Items still transfer with their
  real instance data; this is a window-display fidelity gap, not a data-loss
  one.
- Suggested fix: extend `TradeSlotInfo` (and `trade_slot_info` at
  `world.rs:11318`) to resolve perm-enchant id, random-property id, suffix
  factor, wrapped flag and the creator/gift-creator guids, and set the
  corresponding `TradeSlot` fields in `extended_update`.
- Resolution: added `enchantment` + `random_properties_id` to `TradeSlotInfo`
  (`trade.rs`), filled from `OwnedItem::perm_enchant`/`random_prop` in
  `trade_slot_info` (`world.rs`), and set `TradeSlot.enchantment` /
  `.item_random_properties_id` in `extended_update`. State NOT modeled
  (documented inline in `extended_update`): `wrapped`, `gift_wrapper`,
  `item_creator`, `item_suffix_factor`, `lock_id` — the port models neither
  gift-wrapping, an item's creator guid, the suffix factor, nor the prototype
  lock id on `OwnedItem`; those fields stay zeroed. New unit test
  `extended_update_carries_enchant_and_random_property`.

## F4: applying a trade enchant does not refresh the caster's own window [severity: minor]
- C++: `TradeData::SetSpell` (`Entities/Player.cpp:409-424`) calls
  `Update(true)` **and** `Update(false)` — `SendUpdateTrade` is sent to both
  the trader and the spell caster, the latter so the caster sees the
  spell-on-lowest-slot indicator in their own window (the comment at
  `TradeHandler.cpp:78` calls this "last need for proper show spell apply to
  non-trade slot").
- Rust: `crates/world-core/src/world.rs:11265-11293` (`try_trade_enchant`)
  calls `push_trade_update(caster)` once, which (`world.rs:11251-11259`) sends
  the extended frame only to `trade.trader` with `self_player=true`. The caster
  receives no self-window update for the applied enchant.
- Difference: after casting an enchant onto the partner's non-traded slot, the
  caster's own trade window does not refresh to show `spell_on_lowest_slot`.
  Cosmetic; the enchant is still captured and applied on completion.
- Suggested fix: also send `extended_update(false, …)` to the caster from
  `try_trade_enchant` (and consider the same self-update for
  `set_trade_item`/`set_trade_gold`, which currently only push to the partner).
- Resolution: added `World::push_self_trade_update` (`world.rs`, the
  `self_player=false` half of `TradeData::Update`) and call it from
  `try_trade_enchant` after `push_trade_update`, mirroring the C++
  `Update(true)` then `Update(false)` pair. Left `set_trade_item`/`set_trade_gold`
  as-is: C++ `SetItem`/`SetMoney` call only `Update()` (the trader half), so
  adding a self-update there would over-send relative to the reference.

# Acknowledged divergences
- KNOWN: "Trade: ported (atomic item/gold swap + enchant-through-trade)." The
  atomic swap (remove-all-both-sides then store, `world.rs:11554-11568`),
  the gold swap (`apply_trade_money`, `world.rs:11751`), and enchant-through-
  trade (`try_trade_enchant` capture + `apply_trade_enchant` on completion,
  effect 53 perm-enchant resolution) are present and faithful. Confirmed.
- Idiom: manager singleton / `m_trade` pointer → map-owned `trades:
  HashMap<ObjectGuid, TradeData>` with two entries per trade. Behavior-
  preserving.
- Idiom: `ModifyMoney(-my); ModifyMoney(+his)` → `saturating_sub(give)
  .saturating_add(take)`. Equivalent: both offers were validated `<= money`
  before the swap, so no clamp is reachable.
- The store path (`store_traded_item`, `world.rs:11645`) implements the
  merge-onto-partial-stack then first-free-slot behavior of
  `CanStoreItem`/`MoveItemToInventory` for the backpack; backpack-only
  destination is a documented narrowing (equipped bags not used as trade
  destinations), consistent with the rest of the inventory port.
- SMSG_TRADE_STATUS and its `CloseWindow` payload
  (`inventory_result`/`target_error`/`item_limit_category_id`) and `BeginTrade`
  guid are delegated to wow_world_messages; enum values verified against
  `SharedDefines.h:1881` `TradeStatus` (0..23) and the `CloseWindow` field
  order against `TradeHandler.cpp:45-49`. Match.

# Deferred (tracked)
None. KNOWN declares trade "ported" (not partial), so there is no
"Missing — owners" list; the completeness claim is itself under audit and the
gaps above are findings, not deferrals.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md marks trade `ported`, but `Item::CanBeTraded` enforcement
  (F1) — a core anti-cheat gate of the C++ handler — is absent, and the
  `initiate_trade` state guards (F2) are incomplete. The "ported" claim
  overstates completeness; the ledger note should at minimum carry a
  "Missing — item tradeability gate + initiate state guards" sub-note, or the
  findings should be closed before the claim stands.
- Provenance tags are accurate where present: `trade.rs` doc tags point at
  `game/Trade/TradeHandler.cpp` and `TradeData` in `Entities/Player.h`;
  `TRADE_DISTANCE = 11.11` matches `Entities/ObjectDefines.h:30` (11.11f);
  `TRADE_SLOT_COUNT/TRADED_COUNT/NONTRADED` (7/6/6) match
  `Entities/Player.h:631-633`; `REJECT_IGNORE=14`/`REJECT_BUSY=0` match
  `TRADE_STATUS_IGNORE_YOU`/`TRADE_STATUS_BUSY`. No mis-tagged constants found.

# Out of scope
- Eluna hooks `OnTradeAccept` (`TradeHandler.cpp:315-327`) and `OnTradeInit`
  (`TradeHandler.cpp:658-668`): "Do NOT port" (Eluna). Correctly absent.
- PlayerBot trade helpers (`PlayerbotAI.cpp:5771+`): out of scope.
- GM trade logging (`CONFIG_BOOL_GM_LOG_TRADE`, `sLog.outCommand` in
  `moveItems` and the money block): operator audit logging, not gameplay
  behavior; not a parity finding.

# Coverage
- C++ symbols in slice: 14 handlers/helpers — `SendTradeStatus`,
  `HandleIgnoreTradeOpcode`, `HandleBusyTradeOpcode`, `SendUpdateTrade`,
  `moveItems`, `setAcceptTradeMode`, `clearAcceptTradeMode`(x2),
  `HandleAcceptTradeOpcode`, `HandleUnacceptTradeOpcode`,
  `HandleBeginTradeOpcode`, `SendCancelTrade`, `HandleCancelTradeOpcode`,
  `HandleInitiateTradeOpcode`, `HandleSetTradeGoldOpcode`,
  `HandleSetTradeItemOpcode`, `HandleClearTradeItemOpcode`; plus `TradeData`
  mutators (`SetItem`/`SetMoney`/`SetSpell`/`SetAccepted`/`Update`) in
  `Player.cpp:387-469`. All mapped via tags/structure except the
  `CanBeTraded` gate (F1) and three initiate guards (F2), which are MISSING.
- Delegated (wow_world_messages): SMSG_TRADE_STATUS (+ CloseWindow/BeginTrade
  payloads), SMSG_TRADE_STATUS_EXTENDED, TradeSlot, InventoryResult, Gold.
  Enum values and CloseWindow field order verified against the C++ headers.
  Golden test status: **none** — no golden byte test for either trade opcode,
  and the per-item EXTENDED layout is partially populated (F3).
- Tests run: `cargo nextest run -p world-core trade` → 3 passed (all pure-model
  in `trade.rs`: `has_item`, `traded_items_excludes_the_non_traded_slot`,
  `extended_update_carries_money_and_item_display`). No coverage of the
  handshake, the both-accepted gate, the can-store check, the atomic swap, the
  gold swap, or the enchant application.

# Verdict
FIXED — 4/4 findings resolved (F1 major + F2/F3/F4 minor). `CanBeTraded`
enforcement is in place at both placement and accept (soulbound + non-empty/
bagged-bag arms; the looting / generated-loot / runtime-is-bound arms key off
instance state the port does not model and are documented as such). The
`initiate_trade` stun/taxi guards, the EXTENDED enchant/random-property display
fields, and the caster self-window refresh on trade-enchant are all in.
`cargo nextest run -p world-core trade` → 4 passed; `cargo clippy -p world-core
--all-targets -- -D warnings` and `cargo check -p vanilla-world-server` green.
