---
area: npc (vendor economy logic)
slice: SendListInventory, BuyItemFromVendor(+in-slot), HandleSellItemOpcode + buyback ring, HandleBuybackItem, spell-charges sell multiplier
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (F1 verified resolved 2026-08-03, with its multi-slot residual measured unreachable — 4 rows, all sellprice=0; F2 remains, deferred on container storage. The Acknowledged note claiming visualRank is modelled as 0 is stale — honor.rs computes a real visual_rank)
checked: 2026-06-16
---

# Summary
The vendor logic is a faithful, near line-for-line port. Faction discount (`floor(BuyPrice*discountMod)`), per-player class/race/rep-rank/condition filtering, the limited-stock decrement + `incrtime` restock clock, buy gates, the 12-slot buyback ring on the real `PLAYER_FIELD_VENDORBUYBACK`/`BUYBACK_PRICE`/`BUYBACK_TIMESTAMP` fields (all three update-field indices verified against `UpdateFields.h`: 624 / 1226 / 1238), login-relative buyback timestamps, and the buyback-restore price all match upstream. Of the four older "Missing" items in the M4.g ledger note, three are now CLOSED by M4.l (limited-stock depletion+restock, login-relative timestamps, in-slot backpack placement) and one — the **item spell-charges sell-price multiplier** — is still genuinely divergent and is NOT on any "Missing — owners" tracked list, making it an untracked gap. A second smaller gap (in-slot buy into an equipped bag / equipping a bought item directly) is documented in code and ledger.

# Findings

## F1: Spell-charges sell-price multiplier is missing (untracked gap) [severity: minor]
- C++: `src/game/Entities/ItemHandler.cpp:545-559` (`HandleSellItemOpcode`) — `money = SellPrice * count`, then it walks `pProto->Spells[0..MAX_ITEM_PROTO_SPELLS]`, and at the first slot with `SpellId != 0 && SpellCharges < 0` multiplies money by `float(pItem->GetSpellCharges(i)) / spell.SpellCharges` (current remaining charges over the proto's base, negative/negative → a fraction ≤ 1), then `break`s. This is the partial-refund for a part-used charged item (e.g. a wand sold with half its charges spent sells for ~half).
- Rust: `crates/world-core/src/world.rs:6619` (`sell_item`) — `let money = sell_price * count;` with no multiplier loop. The proto's per-slot `Spells[]` (SpellId + base SpellCharges) is not loaded into `ItemInfo` (`crates/world-core/src/loot.rs:101`, no spells field), and `OwnedItem.spell_charges` (`crates/world-core/src/entities.rs:132`) tracks only the *first slot's* current charges, so even a slot-0-only approximation has no base value to divide by.
- Difference: a charged item sold with charges consumed yields full base sell price in the port instead of the prorated amount; the buyback `PLAYER_FIELD_BUYBACK_PRICE` and the coin granted are both too high. Concrete: a wand `SellPrice` 100, proto `SpellCharges[0] = -10`, item with 5 charges left → upstream money = `100 * (−5/−10) = 50`; port = 100.
- Suggested fix: add the proto `Spells[]` (SpellId + SpellCharges per slot) to `ItemInfo`, and in `sell_item` apply `money = money * current_charges / base_charges` at the first slot where `SpellId != 0 && base_charges < 0`, mirroring the C++ `break`.
- Resolution: the prorated charged-item sell price is in. `sell_item` (`crates/world-core/src/world.rs:15077-15091`) computes `let mut money = sell_price * count;` and then `if let Some(info) = &info && info.spell_id_1 != 0 && info.spell_charges_base < 0 && item.spell_charges < 0 { money = u32::try_from(i64::from(money) * i64::from(item.spell_charges) / i64::from(info.spell_charges_base)).unwrap_or(money) }`, which is `HandleSellItemOpcode`'s `money *= float(pItem->GetSpellCharges(i)) / proto->Spells[i].SpellCharges` at the first slot with `SpellId != 0 && SpellCharges < 0` (`classic/src/game/Entities/ItemHandler.cpp:545-559`). `ItemInfo.spell_charges_base` was added for it (`crates/world-core/src/loot.rs:159`, loaded at `:362` from `spellcharges_1`). Multi-slot residual measured 2026-08-03 and proven unreachable: `select entry,name,sellprice from item_template where not (spellid_1<>0 and spellcharges_1<0) and (slots 2..5 charged)` returns exactly 4 rows — 5230/5231/5408/5409, all "Deprecated … Bloodstone", all `sellprice = 0`, and `sell_item` refuses `sell_price == 0` with `CantSellItem` before the multiplier is reached; 2891 `item_template` rows carry a charged slot 1, so the slot-1 path covers all live content.

## F2: In-slot buy ignores equipped-bag destinations and the equip-new-item path [severity: minor]
- C++: `ItemHandler.cpp:636-671` (`HandleBuyItemInSlotOpcode`) resolves the bag guid to any of `INVENTORY_SLOT_BAG_START..END` equipped bags, then `Player::BuyItemFromVendor` (`Player.cpp:17780-17816`) supports three destinations: inventory pos (`CanStoreNewItem`), equipment pos (`IsEquipmentPos` → `CanEquipNewItem`/`EquipNewItem` + `AutoUnequipOffhandIfNeed`), or backpack default.
- Rust: `bin/vanilla-world-server/src/server.rs:1085-1097` only forwards a destination when `bag.guid() == player_guid` (the backpack), and `give_item_at` (`crates/world-core/src/world.rs:33263-33270`) accepts `prefer` only for `bag == BUILTIN_BAG` backpack slots; equipped-bag targets and direct-equip buys fall back to first-free placement.
- Difference: buying into an equipped bag's specific slot, or buying-to-equip, lands in the first free backpack/bag slot instead. Observable only for those drag-to-slot purchases; ordinary buys are unaffected.
- Suggested fix: thread equipped-bag resolution through `CMSG_BUY_ITEM_IN_SLOT` once container storage exists; add the `IsEquipmentPos` equip path. This is explicitly deferred in code/ledger (see Deferred).

# Acknowledged divergences
- Reputation discount second tier (`GetReputationPriceDiscount`, `Player.cpp:18565-18572`): the PvP `visualRank >= 3` friendly-faction 10% is dormant because the honor `visualRank` is modeled as 0 — same outcome as any un-ranked player upstream. Documented at `world.rs:28167-28171`. The Honored 10% (0.9) tier is live and correct.
- Honor-rank buy gate (`Player.cpp:17755`): `PLAYER_HONOR_RANK` constant 0 makes any honor-ranked item always reject — faithful to an un-ranked player; documented at `world.rs:6451-6463`. The independent level gate is live.
- Manager singleton → owned service idiom: `m_vendorItemCounts` (per-creature) becomes the map-owned `vendor_stock: HashMap<(vendor, item), VendorStock>`. Behavior (seed-on-purchase only, restock accrual, drop-when-full) matches `Creature::Get/UpdateVendorItemCurrentCount` line-for-line.
- Wire idiom: hand-built "no inventory" `SMSG_LIST_INVENTORY` trailing error byte and the typed `SMSG_BUY_ITEM`/`SMSG_BUY_FAILED`/`SMSG_SELL_ITEM` are used as MAPPING prescribes.

# Deferred (tracked)
- In-slot buy into equipped bags / equip-on-buy (F2): the M4.l ledger note (UPSTREAM_SYNC.md:1731) states `CMSG_BUY_ITEM_IN_SLOT` "places into the requested backpack slot," and the server comment (`server.rs:1086-1087`) pins the equipped-bag fallback to "until container storage exists." Owner: container-storage work. Treated as a known, scoped limitation, not a fresh finding.

# Ledger & tag discrepancies
- The OLD M4.g NPC-interactions note (UPSTREAM_SYNC.md:265-269) still lists as "Missing": (a) vendor limited-stock depletion + `incrtime` restock, (b) in-slot purchases land in backpack, (c) item spell-charges sell multiplier, (d) buyback timestamps constant 30h. The NEWER M4.l note (line 1727-1732) supersedes (a) and (d) as CLOSED and (b) as partially closed — verified in code. The M4.g paragraph is stale and should be reconciled to avoid implying (a)/(d) are still open.
- The spell-charges sell multiplier (F1) is the one item that appears in the stale M4.g note but is NOT carried into any "Missing — owners" tracked list anywhere in the ledger → classified as an untracked gap.
- Provenance/constant spot-checks all PASSED: `MAX_VENDOR_ITEMS = 128` (Creature.h:523), `BUYBACK_SLOT_START/END = 69/81` → 12 slots, `PLAYER_FIELD_VENDORBUYBACK_SLOT_1 = 624`, `BUYBACK_PRICE_1 = 1226`, `BUYBACK_TIMESTAMP_1 = 1238` (recomputed from `UpdateFields.h`: OBJECT_END=6, UNIT_END=188). Buyback expiry `30*3600` and login-relative stamp match `Player.cpp:11140`.

# Out of scope
None encountered (no Eluna/PlayerBot/AHBot/SOAP symbols in this slice).

# Coverage
- C++ symbols in slice: 7 (`SendListInventory`, `BuyItemFromVendor`/in-slot dispatch, `HandleSellItemOpcode`, `HandleBuybackItem`, `AddItemToBuyBackSlot`, `RemoveItemFromBuyBackSlot`, `GetReputationPriceDiscount`, `Get/UpdateVendorItemCurrentCount`). Mapped via tags/structure: all. Missing: spell-charges multiplier sub-logic of `HandleSellItemOpcode` (F1).
- Delegated (wow_srp/gtker): none for this logic slice; the wire opcodes were excluded per the brief and were audited separately.
- Tests run: `cargo test -p world-core vendor` → 1 passed (`vendor_rep_rank_gate_hides_only_rankless_faction_items_below_standing`), 0 failed. Coverage is thin: no test exercises restock accrual, the buyback ring eviction/oldest-slot selection, or sell-price math.
