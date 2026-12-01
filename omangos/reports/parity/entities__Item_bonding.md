---
area: entities
slice: item soulbinding — BoP/BoE/BoU/quest-bind and the trade/sell/mail/AH gates
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (F1-F3 resolved 2026-08-03; F4 filed the same day — a bind-on-equip BAG is still never bound, the equipped-bag and bank-bag slots sit above F1's `<= LAST_EQUIPMENT_SLOT` gate)
checked: 2026-06-16
---

# Summary
The port models the per-instance soulbound bit faithfully where it bothers to: the
bind-on-use path (`CMSG_USE_ITEM`) sets `ITEM_DYNFLAG_BINDED` (0x1) in memory and
persists it to `item_instance.dyn_flags`, with the right enum values (bonding 1/3/4,
flag 0x1). But that is the *only* code that ever reads or writes the bound bit. Every
other bind trigger is missing — **bind-on-pickup is never applied at loot/receive time,
bind-on-equip is never applied on equip, and quest items are not bound on pickup** — and,
compensating for that, the trade / mail / auction gates do **not** consult the
per-instance bound bit at all. They instead refuse any item whose *template* `bonding`
is 1 (BoP) or 4 (quest), regardless of whether that particular instance is actually
bound. The net effect is two opposite divergences that partly mask each other: BoE items
(bonding 2) can be traded/mailed/auctioned even after being equipped (an exploit), while
unbound BoP/quest items that have never been picked up by the trader are over-rejected in
edge cases (a soulbound item that *should* still be tradable inside the loot/trade window,
e.g. master-loot hand-off, is refused). The bound state IS persisted per instance, so the
schema is not the blocker; the gates simply read the wrong field. Verdict DIVERGENT.

# Findings

## F1: BoE (BIND_WHEN_EQUIPPED) items are never bound on equip — tradable after wear [severity: major]
- C++: `Player.cpp:10301-10304` (`Player::VisualizeItem`, called from `EquipItem`) sets
  `SetBinding(true)` when `Bonding == BIND_WHEN_EQUIPPED || BIND_WHEN_PICKED_UP ||
  BIND_QUEST_ITEM`. `Item::CanBeTraded` (`Item.cpp:797-800`) then refuses it via
  `IsSoulBound()`.
- Rust: `crates/world-core/src/world.rs:27633-27732` (`move_item`) and
  `:27904-27945` (`auto_equip_item`) move the item into an equipment slot but never set
  `ITEM_DYNFLAG_BINDED`. The trade gate `item_can_be_traded` (`:13819-13844`) only checks
  the template `bonding` for values `1 | 4`, so BoE (`bonding == 2`) is *never* treated as
  bound.
- Difference: equip a green/blue BoE weapon (any item with `bonding == 2`), then unequip
  and trade/mail/auction it. C++ bound it on first equip and refuses; the port lets it
  change hands freely. Concrete: item 14555 (Alcor's Sunrazor, BoE) equipped then traded
  is accepted by the port, rejected by C++.
- Suggested fix: on a move whose destination is an equipment slot
  (`dst_slot <= LAST_EQUIPMENT_SLOT`), set `dyn_flags |= 0x1` and persist (mirror the
  bind-on-use block at `:34419-34433`) when `bonding` is 2, 1, or 4; then change the gates
  to read the bound bit (F3).
- Resolution: no equip path set the per-instance bound bit. `move_item` (`crates/world-core/src/world.rs:48434`) now binds after applying the move: `if dst.0 == BUILTIN_BAG && dst.1 <= inventory::LAST_EQUIPMENT_SLOT && matches!(src_item.bonding, 1 | 2 | 4) { self.bind_item(player_guid, src_item.guid); }` (`world.rs:48523-48530`) — and that is the single equip funnel, since `auto_equip_item` (`world.rs:48950`) and `auto_equip_item_slot` (`world.rs:21597`) both end in `move_item`. `bind_item` (`world.rs:22045`) ORs in `ITEM_DYNFLAG_BINDED` (`world.rs:1782`, `0x0000_0001` == Item.h:189), refreshes the item object and persists through `entities::set_item_dyn_flags`; it is idempotent. The bonding triple matches `Player::VisualizeItem` (Player.cpp:10300-10304, `BIND_WHEN_EQUIPPED || BIND_WHEN_PICKED_UP || BIND_QUEST_ITEM`), and `LAST_EQUIPMENT_SLOT = 18` matches `EQUIPMENT_SLOT_END = 19`. Live: `vanilla.item_instance` holds 2,028 soulbound instances of 266,716, 11 of them on a `bonding = 2` template — i.e. the equip-bind is firing in production. Residual (NOT covered here, filed as F4): the equipped-bag slots 19-22 and the bank-bag slots are outside the `<= LAST_EQUIPMENT_SLOT` gate, so a BoE *bag* is still never bound.

## F2: BoP / quest items are not bound at loot/receive time [severity: major]
- C++: `Player.cpp:10047-10050` and `:10089-10092` (`Player::_StoreItem`) set
  `SetBinding(true)` at store time when `Bonding == BIND_WHEN_PICKED_UP ||
  BIND_QUEST_ITEM || (BIND_WHEN_EQUIPPED && IsBagPos(pos))`. So a looted/received BoP item
  is soulbound the instant it lands in a bag, before any equip or use.
- Rust: the fresh-item constructor `crates/world-core/src/entities.rs:3426-3503`
  (and the sibling at `:2566`) hard-codes `dyn_flags: 0` with the comment "A freshly
  created item (loot/vendor/reward) is never a wrapped gift." No loot/quest-reward/store
  path sets `ITEM_DYNFLAG_BINDED`. `give_item`/`give_item_at` (`:34125`, `:34160`) and the
  loot autostore path likewise never bind.
- Difference: the instance bound bit is wrong for every BoP/quest item until it is
  *used* (only bonding 1/3/4 via `CMSG_USE_ITEM` ever binds). Equipment-type BoP items
  (e.g. tier set pieces, bonding 1) that are equipped but never "used" stay unbound at the
  instance level. This is currently masked for the trade/mail/AH gates by F3's template
  check, but it means the `OwnedItem.dyn_flags` instance state is incorrect and any future
  consumer of the real bound bit (gift-wrap gate, `IsSoulBound`-based logic) sees stale
  state. Concrete: loot item 16797 (Animist's Caress, BoP) — `dyn_flags` stays 0; in C++
  it is 0x1 from the moment it enters the bag.
- Suggested fix: at the store/loot/reward sink, set `dyn_flags |= 0x1` when `bonding` is
  1 or 4 (and the BoE-in-bag-slot case), persisting it the same way as bind-on-use.
- Resolution: freshly created items were never bound at store time. `finish_loot_store` (`crates/world-core/src/world/loot_state.rs:1460`) — the port's single new-item sink — now ends with `if matches!(item.bonding, 1 | 4) { world.bind_item(player_guid, item.guid); }` (`loot_state.rs:1520-1525`), matching both `Player::_StoreItem` `SetBinding(true)` blocks (Player.cpp:10047-10050 and :10089-10092). Every producer funnels through it, verified by call graph: loot (`loot_state.rs:917` → `give_item` → `give_item_at` → `persist_new_item`, `world.rs:60807`), quest reward / vendor buy / loot roll / GM `.additem` (same `give_item_at` funnel, `world.rs:60350`), stack split (`world.rs:48700`), `SPELL_EFFECT_SUMMON_CHANGE_ITEM` conversion (`world.rs:60916`), mail take (`world/mail_ops.rs:451` and `:564`) and guild/arena charter (`world/petition_ops.rs:94`). The `dyn_flags: 0` fresh-item constructor the report cited is unchanged and correct — the bind is applied by the sink one step later, exactly as upstream. The `BIND_WHEN_EQUIPPED && IsBagPos(pos)` third arm of the C++ condition is still uncovered; it is now filed as F4 rather than left as a residual.

## F3: trade / mail / AH gates key off the template bonding, not the per-instance bound bit [severity: major]
- C++: `Item::CanBeTraded` (`Item.cpp:797-818`) gates on `IsSoulBound()` — the
  per-instance `ITEM_DYNFLAG_BINDED` flag. Call sites: `TradeHandler.cpp:296,306,719`,
  `MailHandler.cpp:196`, `AuctionHouseHandler.cpp:294`. An item is refused **iff that
  instance is actually bound**, independent of its template bonding type.
- Rust: all three gates read the template `bonding`:
  - trade: `world.rs:13819-13827` (`item_can_be_traded`) returns false when
    `bonding == 1 || bonding == 4` (used at set-trade `:13872` and accept-trade `:14129`).
  - mail: `world.rs:37513-37520` refuses when `bonding == 1 || bonding == 4`.
  - auction: `world.rs:38092-38096` refuses when `bonding` matches `1 | 4`.
  None of them inspect `item.dyn_flags & 0x1`.
- Difference: two-way divergence. (a) A BoP/quest item is rejected *even when it is not
  yet bound* — in C++ a freshly looted BoP item is bound immediately so this rarely
  differs, but the port's gate is structurally wrong and will mis-handle any unbound
  bonding-1/4 instance (e.g. the GM `.additem` case, or an item whose bound bit was meant
  to be cleared). (b) Conversely, a now-bound BoE item (F1) is *accepted* because its
  template bonding is 2. The combined observable exploit is F1's "equip a BoE then sell it
  on the AH." The structural bug is that the gate cannot distinguish bound from unbound
  instances at all.
- Suggested fix: change the three gates to `item.dyn_flags & 0x1 != 0` (true soulbound),
  once F1/F2 set that bit at the right moments. Keep the bag-emptiness arm in
  `item_can_be_traded`. The stale comment at `world.rs:34527` ("the port models no
  per-instance binding, so... that gate is a no-op") is now false — the instance bit
  exists and is persisted; update it.
- Resolution: all three gates keyed off the template `bonding` alone and could not see a bound instance. Each now tests the per-instance bit first: trade `item_can_be_traded` (`crates/world-core/src/world/trade_ops.rs:207`, the check at `:215`), mail (`crates/world-core/src/world/mail_ops.rs:74`) and auction (`crates/world-core/src/world/auction_state.rs:333`) all read `item.dyn_flags & ITEM_DYNFLAG_BINDED != 0 || bonding == 1 || bonding == 4`, with `ITEM_DYNFLAG_BINDED = 0x0000_0001` at `world.rs:1782` (== Item.h:189). Direction (b) of the report — equip a BoE then auction it — is closed by F1 setting the bit at `world.rs:48529` and these three reading it. The stale comment the report asked to fix is gone (`rg 'no per-instance binding' crates/` → 0 hits). Not byte-identical to `Item::CanBeTraded` (Item.cpp:797-800), which gates on `IsSoulBound()` alone: the port keeps the `|| bonding == 1 || bonding == 4` arm as belt-and-braces, but with F2 binding every bonding-1/4 instance at its store sink there is no producible unbound bonding-1/4 instance, so direction (a) is unreachable and the extra arm has no observable divergence. The other `CanBeTraded` arms (`CanUnequipItem`, `GetLootGuid`, `HasGeneratedLoot`, `IsBoundByEnchant`) remain unmodelled and are documented at `trade_ops.rs:200-206`.

## F4: a BoE **bag** equipped into a bag slot is still never bound (filed 2026-08-03) [severity: major]
- C++: two independent arms bind it. `Player::_StoreItem` (`Player.cpp:10047-10050` and
  `:10089-10092`) binds on `(itemProto->Bonding == BIND_WHEN_EQUIPPED && IsBagPos(pos))`, and
  `Player::IsBagPos` (`Player.cpp:8464-8472`) is true for `INVENTORY_SLOT_BAG_START..
  INVENTORY_SLOT_BAG_END` **and** `BANK_SLOT_BAG_START..BANK_SLOT_BAG_END`. Separately
  `Player::EquipItem` (`Player.cpp:10133-10145`) calls `VisualizeItem`, whose bind
  (`Player.cpp:10300-10304`) is unconditional on the slot — and `Player::ViableEquipSlots`
  routes `INVTYPE_BAG` to `INVENTORY_SLOT_BAG_START + 0..3` (`Player.cpp:8131-8137`), so
  equipping a bag goes through `EquipItem` exactly like a weapon does.
- Rust: the F1 bind in `move_item` (`crates/world-core/src/world.rs:48523-48530`) is gated on
  `dst.1 <= inventory::LAST_EQUIPMENT_SLOT` (= 18, `inventory.rs:75`). The equipped-bag slots
  are `FIRST_BAG_SLOT..=LAST_BAG_SLOT` = 19..=22 (`inventory.rs:85/87`) and the bank-bag slots
  are `BANK_BAG_START..BANK_BAG_END` = 63..69 (`inventory.rs:97/99`), all above the gate, so a
  bag never reaches `bind_item`. The other two `bind_item` call sites do not cover it either:
  `finish_loot_store` (`world/loot_state.rs:1522`) binds only `bonding` 1 or 4, and the
  bind-on-use path (`world.rs:61353`) requires `CMSG_USE_ITEM`, which a bag never receives.
  Nothing else in `crates/` writes `ITEM_DYNFLAG_BINDED`.
- Difference: the exact exploit F1 was filed to close, surviving for containers. Equip a
  bind-on-equip bag, fill it, empty it, unequip it, and it is still tradable / mailable /
  auctionable, because `item_can_be_traded` (`world/trade_ops.rs:215`) sees `dyn_flags == 0`
  and template `bonding == 2`. Reachable and economically material: 15 `vanilla.item_template`
  rows are `bonding = 2 AND containerslots > 0` — including Core Felcloth Bag (28 slots),
  Felcloth Bag (24), Satchel of Cenarius (24), Big Bag of Enchantment (24), Bottomless Bag
  (18) and the Soul/Herb pouches — and `vanilla.item_instance` currently holds 148 live
  instances of them (measured 2026-08-03).
- Suggested fix: widen the F1 gate from `dst.1 <= LAST_EQUIPMENT_SLOT` to also cover
  `FIRST_BAG_SLOT..=LAST_BAG_SLOT` and `BANK_BAG_START..BANK_BAG_END` — i.e. bind whenever the
  destination is an equipment slot **or** an `IsBagPos` slot. Note the existing bag-emptiness
  arm of `item_can_be_traded` (`trade_ops.rs:218-226`) already refuses a bag that is in a bag
  position or non-empty, so the observable change is confined to a bag that has been unequipped
  and emptied — which is precisely the case upstream still refuses and the port allows.
- Resolution: fixed. A `BIND_WHEN_EQUIPPED` bag now binds in every bag position. `move_item` bound on
  `dst.1 <= LAST_EQUIPMENT_SLOT` (18), but equipped-bag slots are 19..=22 and bank-bag slots 63..=68,
  so a bag never reached `bind_item`. Premises confirmed by number: `IsBagPos` covers both ranges
  (`INVENTORY_SLOT_BAG_START = 19`/`END = 23`, `BANK_SLOT_BAG_START = 63`/`END = 69`, both exclusive),
  and `VisualizeItem`'s bind is unconditional on slot and binds bonding 1/2/4 — so the bonding triple
  is identical across all three ranges.
- Reach re-derived: **15** `item_template` rows are `bonding = 2 AND containerslots > 0`, with **148**
  live `item_instance` rows — **and 0 of the 148 are bound**. The exploit `#F1` was filed to close was
  live on every single one.
- **One claim attached to this finding is REFUTED.** It was reported that the `#F2` ledger row
  over-claims by saying the arm is "tracked under `#F1`'s residual rather than duplicated here". No
  such text exists. `#F2`'s resolution ends *"The `BIND_WHEN_EQUIPPED && IsBagPos(pos)` third arm of
  the C++ condition is still uncovered; it is now filed as F4 rather than left as a residual"*, and
  `#F1`'s says the same. Both name the gap correctly; neither claims coverage.
- RED: `a_bind_on_equip_bag_binds_in_every_bag_position` — *"an equipped bag binds"*. Stability
  checked after a cross-agent flake report: 12/12 green in isolation and green in two full-workspace
  runs. It hardcodes its own item guids and looks them up by guid, so it takes nothing from the harness
  counter; the observed flake was another agent's half-applied edit state.

# Acknowledged divergences
- Bind-on-use (`world.rs:34412-34434`) is faithful: sets `ITEM_DYNFLAG_BINDED` for
  bonding 1/3/4 before the cast (matching upstream's bind-before-cast ordering), updates
  the in-memory `OwnedItem.dyn_flags`, refreshes the item object, and persists via
  `set_item_dyn_flags` → `item_instance.dyn_flags`. Constant 0x1 verified against
  `Item.h:189`.
- Vendor sell correctly does NOT block soulbound items. C++ `HandleSellItemOpcode`
  (`ItemHandler.cpp:464-545`) has no `IsSoulBound`/`CanBeTraded` check (soulbound gear is
  sellable in vanilla); the Rust `sell_item` (`world.rs:6642+`) likewise does not gate on
  bound state. The `IsSoulBound` check at `ItemHandler.cpp:1108` is the *gift-wrap* gate
  (`EQUIP_ERR_BOUND_CANT_BE_WRAPPED`), not sell.
- The dropped `CanBeTraded` sub-checks (`CanUnequipItem`, loot-in-progress,
  `HasGeneratedLoot`, `IsBoundByEnchant`) are documented at `world.rs:13815-13818` as
  keying off per-instance state the port does not model; out of scope for this slice and
  not exploit-bearing for soulbinding.

# Deferred (tracked)
None in this slice. KNOWN flagged "per-instance soulbound/charges noted as an
item_instance follow-up", but the item_instance `dyn_flags` column and `set_item_dyn_flags`
already shipped (used by bind-on-use), so F1/F2/F3 are **implementable now** — they are not
blocked on schema. They are untracked gaps, not deferred work.

# Ledger & tag discrepancies
- KNOWN says "Bind-on-pickup is checked in some equip paths." Not found: no equip path
  (`move_item`, `auto_equip_item`) sets or checks the bound bit. The only bind enforcement
  is bind-on-use. The ledger overstates BoP coverage.
- Comment at `world.rs:34527` ("the port models no per-instance binding, so no item is
  ever soulbound and that gate is a no-op") contradicts the bind-on-use code 100 lines
  above it, which does model and persist per-instance binding. Stale comment — feeds a doc
  fix, and the trade/mail/AH gates should be re-pointed at the bit it claims doesn't exist.
- Provenance tags checked: `world.rs:13811` cites `Item::CanBeTraded` (Item.cpp:797) —
  correct symbol, but the implementation diverges (template vs instance). `world.rs:34416`
  cites `HandleUseItemOpcode`'s bonding block — correct (SpellHandler.cpp:108-116). Enum
  values 0-4 (`ItemPrototype.h:56-60`) and flag 0x1 (`Item.h:189`) match the C++ exactly.

# Out of scope
- Eluna `IsSoulBound`/`CanBeTraded` Lua bindings (LuaEngine/methods/*) — do-NOT-port.
- PlayerBot `CanBeTraded` call sites (PlayerBot/Base/PlayerbotAI.cpp) — do-NOT-port.

# Coverage
- C++ symbols in slice: 6 (`Item::SetBinding`, `Item::IsSoulBound`, `Item::CanBeTraded`,
  `Player::_StoreItem` bind block, `Player::VisualizeItem`/EquipItem bind block,
  `HandleUseItemOpcode` bind block) plus the 5 gate call sites
  (Trade x3, Mail, Auction) and the vendor-sell non-gate. Mapped via behavior to Rust:
  bind-on-use (1, faithful), trade/mail/AH gates (3, divergent F3), loot/equip binds
  (2, missing F1/F2), vendor sell (faithful). Missing enforcement: BoP-at-loot,
  BoE-at-equip, quest-at-pickup.
- Delegated (wow_srp/gtker): none — soulbinding is pure server-side state, no wire layout
  in this slice (the bit rides ITEM_FIELD_FLAGS in the item update block, hand-built).
- Tests run: none available (no TEST_CMD provided). Reviewed code only.
