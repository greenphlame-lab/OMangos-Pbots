---
area: inventory (item storage / equip)
slice: CanStoreItem(s)/CanEquipItem/CanUseItem/SwapItem/StoreItem/EquipItem/CanUnequipItem/DestroyItem/bag-slot validation/CanTakeMoreSimilarItems
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (deep-check minors batch 2, 2026-10-21)
checked: 2026-06-14
---

# Summary

The implemented surface — slot-fit mapping, class/race/level/proficiency gates, the two-hander/off-hand pairing, equipped-bag storage, bank placement, merge-on-swap, and destroy — is mostly faithful, and the constants spot-checked against the upstream headers (armor skill ids 293/413/414/415/433, weapon skill ids, INVTYPE slot mapping, slot range constants 19-22/39-62/63-68) are correct. However there are two real behavioral divergences against the C++ rule engine (the two-hander auto-unequip path and the EQUIP_ERR_CANT_EQUIP_LEVEL_I wire layout), plus a cluster of equip/limit gates that are simply absent from the data model (MaxCount/unique-equipped, BagFamily, RequiredSkillRank/Spell/Reputation, dual-wield) and are NOT listed in the ledger's deferred set, so they are untracked gaps. The single explicitly-deferred item (`CMSG_SPLIT_ITEM`) is acknowledged, and the ledger's "equipped bags cannot store items yet" line is now stale.

# Findings

## F1: EQUIP_ERR_CANT_EQUIP_LEVEL_I sent with the wrong wire length [severity: major]
- C++: src/game/Entities/Player.cpp `Player::SendEquipError` — for `EQUIP_ERR_CANT_EQUIP_LEVEL_I` (=1) the packet is 22 bytes: `u8 msg`, then a `u32 RequiredLevel`, then guid1(8), guid2(8), `u8` bag-subclass. For every other error it is 18 bytes (no level word).
- Rust: crates/world-core/src/inventory.rs:199 `failure_body` always emits 18 bytes (msg + 2 zero guids + 1 byte) with no level word; `usable_by` (inventory.rs:140) returns `fail::LEVEL` (=1) which `inventory_fail` (world.rs:21700) feeds straight into `failure_body`.
- Difference: when a too-low-level player attempts to equip an item, the client receives an 18-byte body for opcode 0x0112 with `result=1`, but the 1.12 client parses a `u32` level field for result 1 first, so it consumes the two item-guid bytes as the level and misaligns the rest of the parse. Concrete input: a level-1 character right-clicking any `requiredlevel>1` item.
- Suggested fix: give `failure_body` a `LEVEL` form that prepends the item's `required_level` as a `u32` (and ideally fill the offending item guid), matching `SendEquipError`'s 22-byte branch.

## F2: Equipping a 2H with an occupied off-hand is rejected instead of auto-unequipping [severity: major]
- C++: src/game/Entities/Player.cpp:9590-9602 (`CanEquipItem`) + `SwapItem`:10917/10953 `AutoUnequipOffhandIfNeed()` — equipping an `INVTYPE_2HWEAPON` into main-hand with an item in the off-hand SUCCEEDS as long as the off-hand `CanUnequipItem` and `CanStoreItem(NULL_BAG…)` both pass; the off-hand is then moved to a free bag slot. Only when there is no room is `EQUIP_ERR_INVENTORY_FULL`/`ITEMS_CANT_BE_SWAPPED` returned.
- Rust: crates/world-core/src/inventory.rs:181-191 `two_hand_rule` returns `EQUIP_ERR_CANT_EQUIP_WITH_TWOHANDED` whenever a 2H is going to main-hand and the off-hand is occupied (and symmetrically blocks the off-hand while a 2H is wielded). There is no auto-unequip; the move is refused outright.
- Difference: a player wielding a shield/off-hand with free bag space cannot equip a two-handed weapon at all. C++ would silently relocate the off-hand and equip the 2H.
- Suggested fix: when a 2H is equipped to main-hand, attempt to relocate the off-hand to the first free inventory slot (mirroring `AutoUnequipOffhandIfNeed`); only fail with `INVENTORY_FULL` when no slot exists.

## F3: No item-limit / unique-equipped enforcement (CanTakeMoreSimilarItems + CanEquipUniqueItem absent) [severity: minor]
- C++: src/game/Entities/Player.cpp:8640 `_CanTakeMoreSimilarItems` (rejects when `GetItemCount + count > MaxCount` → `EQUIP_ERR_CANT_CARRY_MORE_OF_THIS`, called from `CanEquipItem`/`CanStoreItem`/`CanBankItem`) and :19724 `CanEquipUniqueItem` (rejects a 2nd `ITEM_FLAG_UNIQUE_EQUIPPABLE` copy → `EQUIP_ERR_ITEM_CANT_BE_EQUIPPED`).
- Rust: MISSING. `OwnedItem` (crates/world-core/src/entities.rs:83-147) carries no `MaxCount`, `Flags`, or item-limit-category field; `placement_allowed`/`usable_by` never check either rule. (tag searched: `upstream:.*CanTakeMoreSimilarItems`, `upstream:.*CanEquipUniqueItem` — none.)
- Difference: a player can equip two of the same unique-equipped trinket/ring, or carry more than `MaxCount` of a limited item (e.g. quest items / mark tokens), where C++ refuses. Reachability is real for unique trinkets/quest tokens but the engine has no UI-visible economy depending on it yet.
- Suggested fix: load `MaxCount`/`Flags` onto `OwnedItem` and add the count/uniqueness gates to `placement_allowed` for equipment and store destinations.

## F4: Bag-family / specialized-container restriction not enforced (any item into any bag) [severity: minor]
- C++: src/game/Entities/Item.cpp:137 `ItemCanGoIntoBag` — a soul bag accepts only `BAG_FAMILY_SOUL_SHARDS`, herb/enchanting/engineering bags only their family, quivers only arrows, ammo pouches only bullets; `_CanStoreItem_InSpecificSlot`/`_InBag` gate on it (`EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG`). `CanEquipItem`:9551-9569 also enforces "only one quiver / ammo pouch".
- Rust: crates/world-core/src/world.rs:21812-21825 `placement_allowed` accepts any non-container item into any equipped bag whose slot index is in range; there is no `BagFamily` field on `OwnedItem` and no "one quiver" check.
- Difference: a regular item can be placed into a soul shard bag / quiver, and a hunter can equip two quivers. Reachability is low (profession bags/quivers are niche), but it is an untracked gap.
- Suggested fix: add `BagFamily` (item) and bag class/subclass to the model and port `ItemCanGoIntoBag` into the equipped-bag arm; add the quiver/ammo-pouch uniqueness check to the equip path.
- Reopened: DEEP_W0b 2026-10-19 — The one-quiver / one-ammo-pouch rule is absent. Rust treats bag slots 19-22 as non-'equipping' (dst_slot <= 18), so neither can_use_item nor any ITEM_CLASS_QUIVER check runs when a quiver moves into a bag slot. A hunter can equip two quivers, or a quiver plus an ammo pouch. Upstream refuses with EQUIP_ERR_CAN_EQUIP_ONLY1_QUIVER/AMMOPOUCH. Each quiver's equip-spell ranged-haste aura would then apply, a gameplay advantage, not cosmetic. The bag-family half is fixed. Proof: `reports/parity/deep_proofs/w0/inventory__Player_storage_F4.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-upstream @ee478725, merged to main): c2ad4b5a: inventory: only one quiver or ammo pouch may be equipped (inventory__Player_storage#F4) Test: see commit c2ad4b5a.

## F5: CanUseItem omits RequiredSkillRank, RequiredSpell, and RequiredReputation [severity: minor]
- C++: src/game/Entities/Player.cpp:9873 `CanUseItem(ItemPrototype*)` — checks `RequiredSkill`/`RequiredSkillRank` (`EQUIP_ERR_CANT_EQUIP_SKILL`), `RequiredSpell` (`EQUIP_ERR_NO_REQUIRED_PROFICIENCY`), and (in `CanUseItem(Item*)`:9864) `RequiredReputationFaction`/`Rank` (`EQUIP_ERR_CANT_EQUIP_REPUTATION`).
- Rust: crates/world-core/src/inventory.rs:134 `usable_by` checks only proficiency presence (does the player have the armor/weapon skill line at all), level, and class/race. No skill-rank, required-spell, or reputation gate; those fields are not on `OwnedItem`.
- Difference: an item with a `RequiredSkillRank` (e.g. an armor piece needing a higher armor-skill value) or a faction-gated item can be equipped by an ineligible player. Reachability is low at the level band currently exercised.
- Suggested fix: carry the required-skill-rank / required-spell / required-reputation fields and add the gates to `usable_by`.

## F6: No player-side dual-wield gate [severity: minor]
- C++: src/game/Entities/Player.cpp:8082/9577 — a one-hand/`WEAPONOFFHAND` weapon is only viable in the off-hand when `CanDualWield()` (set by the Dual Wield spell); otherwise `EQUIP_ERR_CANT_DUAL_WIELD`.
- Rust: crates/world-core/src/inventory.rs:100 maps INVTYPE 13 (and 21) to `[15,16]` unconditionally; there is no player dual-wield flag (`rg dual.?wield` finds only the creature-side `dual_wields`/combat penalty). Any player may equip a one-hander in the off-hand.
- Difference: a warrior/rogue without Dual Wield (or any class that never gets it) can wear two one-handers. Off-hand auto-attack damage still flows through combat's `dual_wield_penalty`, so it is functionally exploitable.
- Suggested fix: track the Dual Wield spell on the player and gate the off-hand candidate (and the off-hand placement) on it.

## F7: INVTYPE_WEAPONMAINHAND mapped to both hand slots [severity: minor]
- C++: src/game/Entities/Player.cpp:8111-8114 `INVTYPE_WEAPONMAINHAND` (=21) → main-hand only.
- Rust: crates/world-core/src/inventory.rs:100 `13 | 21 => SlotKind::Equip(&[15, 16])` puts INVTYPE 21 into both main-hand and off-hand candidates.
- Difference: a main-hand-only weapon (INVTYPE 21) can be auto-equipped to / swapped into the off-hand. These items are rare in 1.12, so reachability is low, but the mapping disagrees with `ViableEquipSlots`.
- Suggested fix: split INVTYPE 21 out of the `13` arm and map it to `[15]`.

# Acknowledged divergences

- `CMSG_SPLIT_ITEM` unhandled — explicitly noted in the ledger (UPSTREAM_SYNC.md:91). It falls through to the in-world `unhandled in-world opcode` warn (bin/vanilla-world-server/src/server.rs:2158), so it is logged, not silently swallowed. Treated as deferred (see below).
- Manager→service/channel, GUID u64→`ObjectGuid`, `SendEquipError`→hand-serialized body, `InventoryResult`→`Result<(),u8>` are the prescribed idioms and are fine.
- "bag into itself" is rejected as `BAG_IN_BAG` rather than C++'s `NONEMPTY_BAG_OVER_OTHER_BAG` — different code, same observable outcome (rejection). Not raised as a finding.
- Class-2 subclasses 9/11/12/14 returning `Some(SKILL_UNARMED)` from `required_skill` instead of "no skill", and fishing pole (subclass 20) returning UNARMED instead of FISHING: every player has Unarmed so the proficiency check still passes; observationally harmless. Noted, not a finding.

# Deferred (tracked)

- `CMSG_SPLIT_ITEM` (split a stack into an empty slot) — listed in UPSTREAM_SYNC.md:91 ("`CMSG_SPLIT_ITEM` unhandled"). Only merge-on-swap (`merge_stacks`, world.rs:21863) and destroy-partial exist; split-to-empty is not implemented but is acknowledged in the ledger.

# Ledger & tag discrepancies

- UPSTREAM_SYNC.md:90-91 states "Equipped bags render as Containers but cannot store items yet (no container placements)." This is stale: `placement_allowed`/`valid_container`/`first_free_in_container` (world.rs:21794-22013) now fully support storing into equipped bags, and the gear-enchant work (2026-06-14, line 620) lifted the backpack-only limit. The "cannot store items yet" clause should be removed.
- The ledger's inventory note lists CanUseItem as checking "class/race/level/proficiency" — accurate for what exists, but it does not flag the absence of RequiredSkillRank/RequiredSpell/RequiredReputation/unique-equipped/MaxCount/BagFamily/dual-wield gates (findings F3-F6), so these are untracked rather than deferred.
- No provenance-tag value mismatches found in this slice; the constants that carry tags (skill ids, slot ranges, INVTYPE values) match the upstream headers.

# Out of scope

- Eluna `OnCanUseItem` hook (Player.cpp:9899-9906) — Do-NOT-port (MAPPING.md Eluna). Correctly absent.
- Vendor/loot/mail item flows, item-template stat folding (`fold_item_stats`/`_ApplyItemMods`) — excluded per the slice brief.

# Coverage

- C++ symbols in slice: FindEquipSlot/ViableEquipSlots, CanUseItem(Item*)/(Proto*), CanEquipItem, CanUnequipItem(s), CanTakeMoreSimilarItems, CanStoreItem family (_InSpecificSlot/_InBag/_InInventorySlots), CanBankItem, CanEquipUniqueItem, SwapItem, ItemCanGoIntoBag, SendEquipError, GetSkill — 14 symbols examined. Mapped via tags/structure: slot_kind/fits_slot/usable_by/two_hand_rule/placement_allowed/move_item/merge_stacks/auto_equip_item/autostore_bag_item/bank_space/inventory_space/destroy_item. Absent (findings): _CanTakeMoreSimilarItems, CanEquipUniqueItem, ItemCanGoIntoBag (bag-family), CanUseItem skill-rank/spell/reputation arms, AutoUnequipOffhandIfNeed, dual-wield gate, CMSG_SPLIT_ITEM (deferred).
- Delegated (wow_srp/gtker): none — `SMSG_INVENTORY_CHANGE_FAILURE` is hand-serialized (`failure_body`); no golden byte test exists for it (relevant to F1, which is unpinned).
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib inventory::` → 2 passed, 0 failed. No wire-layout golden test covers `failure_body`.

## Resolution (2026-06-14)
- **F1 FIXED**: see the EQUIP_ERR_CANT_EQUIP_LEVEL_I commit — `failure_body` is now length-correct (22 bytes for LEVEL with the required-level word, 18 otherwise) and the equip path supplies the item's real level.
- **F2 FIXED**: `two_hand_rule` no longer rejects a two-hander going to the main hand with an occupied off-hand; `move_item` (the shared drag + auto-equip path) relocates the off-hand to the first free inventory slot before equipping the 2H, failing with `INVENTORY_FULL` only when there is no room — matching `Player::SwapItem → AutoUnequipOffhandIfNeed`.
- **F3 FIXED**: `OwnedItem` now carries `max_count`/`flags`; `inventory::carry_limits` ports `_CanTakeMoreSimilarItems` (MaxCount, store+equip) and `CanEquipUniqueItem` (`ITEM_FLAG_UNIQUE_EQUIPPABLE` bit 19, equip-only), wired into `placement_allowed`.
- **F4 FIXED**: `OwnedItem.bag_family` added; `inventory::item_can_go_into_bag` ports `ItemCanGoIntoBag` (generic container takes anything; soul/herb/enchanting/engineering bags and quiver/ammo-pouch gate on their `BagFamily`), enforced in `placement_allowed`'s equipped-bag arm.
- **F5 FIXED**: `usable_by` now checks `RequiredSkill`/`RequiredSkillRank` (`EQUIP_ERR_CANT_EQUIP_SKILL`) and `RequiredSpell` (`NO_REQUIRED_PROFICIENCY`); the `RequiredReputationFaction`/`Rank` gate (`EQUIP_ERR_CANT_EQUIP_REPUTATION`) is applied in `placement_allowed` where the dbc base standing is available (`reputation_rank`).
- **F6 FIXED**: `inventory::can_dual_wield` (Dual Wield passive 674); the off-hand placement gate returns `EQUIP_ERR_CANT_DUAL_WIELD` for a one-hander/`WEAPONOFFHAND` into the off-hand without it, and `auto_equip_item` no longer offers the off-hand candidate to a non-dual-wielder (mirrors `ViableEquipSlots`).
- **F7 FIXED**: `slot_kind` splits INVTYPE 21 (`WEAPONMAINHAND`) into the `17 | 21 => [15]` arm — main-hand only.
- The model additions (`max_count`, `flags`, `bag_family`, `req_skill`, `req_skill_rank`, `req_spell`, `req_rep_faction`, `req_rep_rank`) were threaded through all three `OwnedItem` loaders and the sqlx offline cache regenerated. Eight new unit tests cover the skill-rank/spell/unique/max-count/bag-family/dual-wield gates.
