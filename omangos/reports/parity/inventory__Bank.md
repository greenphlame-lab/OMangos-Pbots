---
area: inventory
slice: inventory__Bank — CMSG_BANKER_ACTIVATE/SMSG_SHOW_BANK, CanBankItem/BankItem, core slots 39–62, bank bags 63–68 + CMSG_BUY_BANK_SLOT, CMSG_AUTOBANK_ITEM/CMSG_AUTOSTORE_BANK_ITEM
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
---

# Summary
The bank subsystem is a faithful, well-tagged port of the CMaNGOS handlers. Banker
activation (npcflag gate → SMSG_SHOW_BANK), the slot constants (core 39..63, bank bags
63..69, INVENTORY_SLOT_BAG_0 = 255), the 1-based BankBagSlotPrices.dbc lookup, the
TOO_MANY/INSUFFICIENT_FUNDS/OK result chain, PLAYER_BYTES_2 byte-2 storage of the slot
count, coinage+persist side effects, the MUST_PURCHASE gate on unpurchased bag slots, and
the AUTOBANK/AUTOSTORE deposit↔withdraw split all match the C++ byte-for-byte. The one
behavioral gap is the placement *order* for BagFamily (specialized) items: C++
`CanBankItem` with NULL_BAG prefers a free slot in a family-matching bank bag *before* a
free core-bank slot, while `bank_space` always fills the core bank first. This is the same
documented simplification the rest of the move machinery (`inventory_space`,
`first_free_slot`, `give_item_at`) already carries, so it is a single minor, systemic
divergence rather than a bank-specific defect. No constant, opcode, flag, or DBC-index
mismatch was found.

# Findings

## F1: BagFamily items prefer a core-bank slot instead of a matching bank bag [severity: minor]
- C++: src/game/Entities/Player.cpp:9651–9831 (`Player::CanBankItem`, NULL_BAG/NULL_SLOT
  path). Walk order: (1) stack-merge core bank slots; (2) stack-merge family-matching bank
  bags; (3) stack-merge any bank bag; (4) **free slot in a family-matching bank bag**
  (`if (pProto->BagFamily) for i in BANK_SLOT_BAG_START..END _CanStoreItem_InBag`,
  lines 9799–9811); (5) free core-bank slot (lines 9813–9819); (6) free slot in any bank bag.
- Rust: crates/world-core/src/world.rs:24965–25009 (`bank_space`). Order: same-entry stack
  in bank (core or bag) → first free core-bank slot (24993) → first free bank-bag slot
  (24997). Step (4) — preferring a free family-matching bag slot before a free core slot —
  is absent; BagFamily is never consulted for free-slot selection.
- Difference: a player whose bank holds, e.g., a 24-slot Soul Bag (a bank bag) with free
  room, and whose 24 core bank slots are full, depositing a Soul Shard (BagFamily = soul):
  C++ places it in the soul bag (step 4 reached because core is full, but step 4 runs
  before step 5 regardless); with a *non-full* core bank C++ still routes a BagFamily item
  to the matching bag at step 4 before ever testing the free core slot at step 5. Rust
  always lands it in the first free core slot. Observable only when the player owns a
  specialized bank bag whose family matches the deposited item; ordinary items and
  ordinary (non-family) bank bags are unaffected because step 4 is gated on
  `pProto->BagFamily`. Withdrawal mirrors the same simplification
  (`first_free_slot`, world.rs:29211 — backpack before special bags).
- Suggested fix: in `bank_space`, before the free-core-slot scan, when the item has a
  non-zero BagFamily, scan purchased bank bags whose family accepts it (reuse
  `inventory::item_can_go_into_bag`) for a free slot first; symmetrically gate
  `first_free_slot`/`inventory_space` on BagFamily for the withdrawal side. Do NOT apply.
- Resolution: FIXED — `bank_space` rewritten to `CanBankItem`'s six-step order
  (`Player.cpp:9760-9825`), INCLUDING the nuance the report missed: the core stack-merge runs before any
  bag stack-merge, where the port scanned `player.items` in storage order and could top up a bag stack
  first. New `item_can_go_into_bag` mirroring `Item.cpp:137-183` — matching the BAG's class/subclass
  against the ITEM's `BagFamily`, never family-to-family, which is the easy inversion here.
  RED: `a herb goes into the herb pouch, not a free core bank slot /
  left: Some((255, 39)) / right: Some((63, 0))`.
  Seams added: `LootStore::push_item`, `ItemTemplate::test_zeroed`.
  Reachability confirmed ZERO — 0 of 21,812 characters have bought a bank bag slot. Fixed anyway.

## F2: Multi-slot partial deposit fills only one destination per opcode [severity: minor]
- C++: src/game/Entities/ItemHandler.cpp:923–953 / Player.cpp:9651–9831. `CanBankItem`
  accumulates an `ItemPosCountVec dest` and can split one over-large stack across several
  destinations (stack-merge remainder → free slot) in a single AUTOBANK action; `BankItem`
  then applies every entry.
- Rust: crates/world-core/src/world.rs:25043–25060 (`auto_bank_item`) → `bank_space`
  returns a single `(bag, slot)` and `move_item`/`merge_stacks` (24717) move/merge onto
  exactly one destination, capping the merge at `stack_size - dst.count` and leaving any
  remainder in the source slot.
- Difference: deposit a stack of 40 Runecloth when the only same-entry bank stack has room
  for 15 and a free core slot also exists. C++ tops the existing stack to full and moves
  the remaining 25 into the free slot in one click; Rust tops the stack to full and leaves
  25 in the backpack, requiring a second click for the rest. No items lost; outcome differs
  only in clicks/intermediate state. This is the pre-existing single-destination idiom of
  the whole move pipeline (inventory side behaves identically), not bank-specific.
- Suggested fix: none recommended in isolation — fix belongs to the shared `move_item`
  partial-fill behavior if/when that idiom is revisited, not to the bank slice. Do NOT apply.
- Resolution: FIXED across the whole move pipeline, not just the bank. New `StorePlan { destinations,
  remaining }` is upstream's `ItemPosCountVec`: `bank_space` -> `bank_plan` and `inventory_space` ->
  `inventory_plan` both accumulate destinations and decrement a running count through the same arms in
  the same order, and both are **all-or-nothing** — `EQUIP_ERR_OK` only once `count == 0`, else
  `EQUIP_ERR_BANK_FULL` (`Player.cpp:9830`) and nothing moves. A shared `apply_store_plan` walks the
  plan through `move_item`.
  RED, two ways: restoring the single-destination shape fails
  `one_deposit_tops_up_a_bank_stack_and_the_remainder_lands_in_a_free_slot_in_the_same_click`
  (`left: None / right: Some(10)`) and its withdrawal twin; and replacing the all-or-nothing refusal
  with a partial plan fails `a_deposit_that_does_not_fit_whole_banks_nothing`
  (`left: Some(20) / right: Some(15)`).
- Reachability measured: across 21,812 characters, **0** items sit in bank slots 39..63 at all, and
  exactly **one** (character, entry) pair anywhere holds two partial stacks of one stackable item — so
  the split is unreachable on today's snapshot and becomes reachable the first time anyone banks a
  partial stack.
- Suspected upstream behaviour worth a maintainer's eye, replicated not corrected: because `CanBankItem`
  is all-or-nothing, a stack that fits PARTLY is now refused outright where the port used to deposit the
  part that fit. That is a regression in convenience and a fix in parity; pinned deliberately.
- Resolution: not an upstream bug. vMaNGOS `HandleAutoBankItemOpcode` runs the same all-or-nothing
  `CanBankItem` and refuses a stack that does not fit whole; an auto-bank moves one item and never
  splits it. No code changed, no UPSTREAM_BUGS entry.

# Acknowledged divergences
- Manager/singleton → owned map task + `MapCommand` channel (banker_activate / buy_bank_slot
  / auto_bank_item / auto_store_bank_item dispatched through `MapCommand`,
  world.rs:9310–9318): behavior-preserving idiom per MAPPING.md.
- ByteBuffer/opcodes → wow_world_messages typed messages (CMSG_BANKER_ACTIVATE,
  SMSG_SHOW_BANK, CMSG_BUY_BANK_SLOT, SMSG_BUY_BANK_SLOT_RESULT, CMSG_AUTOBANK_ITEM,
  CMSG_AUTOSTORE_BANK_ITEM): delegation verified at call sites; SMSG_SHOW_BANK is the
  bare 8-byte guid in both.
- GUID u64 → shared::ObjectGuid: idiom, fine.
- sLog + return → silent early-return on a bad banker (`banker_ok`, world.rs:24878): C++
  also DEBUG_LOGs and returns; same observable outcome (nothing sent to a cheating client).
- KNOWN claims confirmed present: npcflag 0x100 BANKER gate; SMSG_SHOW_BANK on activate;
  core slots 39–62 as built-in-bag placements; AUTOBANK/AUTOSTORE deposit walk (same-entry
  stack, then first free core slot) and backpack-mirrored withdrawal riding move_item;
  bag slots 63–68 purchasable via BankBagSlotPrices.dbc with SMSG_BUY_BANK_SLOT_RESULT,
  count persisted in character.bank_bag_slots and shown in PLAYER_BYTES_2 byte 2;
  unpurchased slots refused (`MUST_PURCHASE`, world.rs:24666); bank-bag contents displayed
  and used as auto-deposit fallback. All verified against the C++.

# Deferred (tracked)
None. KNOWN names no "Missing — owners" items for this slice.

# Ledger & tag discrepancies
- Tag at crates/world-core/src/world.rs:24878 reads `WorldSession::CheckBanker`; the Rust
  `banker_ok` omits the C++ GM-self-bank branch (`guid == GetPlayer()->GetObjectGuid()` +
  `FindCommand("bank")`, ItemHandler.cpp:856–865). In-world that branch is only reachable
  via the `.bank` GM chat command (Level3.cpp:4096 calls `SendShowBank` directly, not via
  CheckBanker through this opcode), so no player-reachable behavior is lost; the tag is
  slightly over-scoped but not wrong. Doc-only note, not a code finding.
- No other disagreement: provenance tags point at the correct C++ symbols and the
  constants/DBC indexing match.

# Out of scope
- Eluna `SendShowBank` bindings (PlayerMethods.h, all cores) — "Do NOT port".

# Coverage
- C++ symbols in slice: HandleBankerActivateOpcode, SendShowBank, CheckBanker,
  HandleBuyBankSlotOpcode, HandleAutoBankItemOpcode, HandleAutoStoreBankItemOpcode,
  CanBankItem, IsBankPos, BankBagSlotPricesEntry (9). Mapped via tags: 9. Missing: none.
  (BankItem/StoreItem/RemoveItem subsumed by the shared move_item/merge_stacks machinery,
  intentionally — verified.)
- Constants verified by opening upstream: BANK_SLOT_ITEM_START=39 / _END=63,
  BANK_SLOT_BAG_START=63 / _END=69 (Player.h:597–604), INVENTORY_SLOT_BAG_0=255
  (Player.h:556), PLAYER_BYTES_2 byte 2 = bank bag slot count (Player.h:1088–1089),
  BankBagSlotPrices keyed by 1-based slot id (DBCStructure.h, LookupEntry(count+1)). All
  match the Rust values.
- Delegated (wow_world_messages): the six bank opcodes; SMSG_SHOW_BANK 8-byte guid layout
  is structurally trivial. No hand-written wire in this slice; no dedicated golden byte
  test required beyond the typed-crate guarantee.
- Tests run: `cargo nextest run -p world-core` → 298 passed, 8 skipped. The end-to-end
  bank flow (activate → deposit to slot 39 → withdraw → buy slot broke/funded) is covered
  by `bank_deposits_withdraws_and_sells_slots` in bin/vanilla-world-server/src/e2e.rs:968,
  gated `#[ignore]` (needs Postgres + MANGOS_DATA_DIR), not exercised by the world-core run.
