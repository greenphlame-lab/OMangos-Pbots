---
area: handlers / ItemHandler
slice: non-storage opcodes — CMSG_USE_ITEM, CMSG_OPEN_ITEM, CMSG_WRAP_ITEM, CMSG_ITEM_NAME_QUERY, CMSG_ITEM_TEXT_QUERY, CMSG_READ_ITEM, CMSG_SET_AMMO, CMSG_BUY_BANK_SLOT, SELL/BUY + AUTOEQUIP/AUTOSTORE dispatch (not the storage move logic)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: PARTIAL (F1-F6 resolved and re-verified 2026-08-03; F7/F8 newly filed open — CanUseItem's reputation arm is not run on the use path, and the required-target refusal never sends the gray-item free)
---

# Summary
The opcode-dispatch surface is split: the high-value flows are present and the
parsing/target resolution is faithful, but three player-facing handlers are
entirely unhandled and the `CMSG_USE_ITEM` gate set is materially thinner than
upstream. `CMSG_USE_ITEM` parses correctly (bag/slot/spell_index + the
unit-or-gameobject target slot, mirroring the cast-spell arm) and routes through
the shipped cast pipeline with charges/cooldowns ported — that cast path itself
is already audited in `entities__Player_item_use.md` and not re-litigated here.
What this slice adds: the use handler skips the **`CanUseItem` class/race/level/
skill gate**, the **`IsTargetValidForItemUse` (item_required_target) target
check**, the **in-trade gate**, **bind-on-use**, and the
**`AURA_INTERRUPT_FLAG_ITEM_USE` aura break** that upstream performs before the
cast. `CMSG_OPEN_ITEM` (loot a container item / unwrap a gift / the lock-skill
gate) and `CMSG_WRAP_ITEM` (gift wrapping) are **completely unhandled** — they
fall to the warn arm, so opening lockboxes/gifts and wrapping items are
non-functional. `CMSG_BUY_BANK_SLOT` and `CMSG_ITEM_TEXT_QUERY` are faithful.
`CMSG_ITEM_NAME_QUERY`, `CMSG_READ_ITEM`, `CMSG_SET_AMMO`, and
`CMSG_AUTOEQUIP_ITEM_SLOT` are also unhandled. SELL/BUY/AUTOEQUIP/AUTOSTORE are
dispatched (bodies covered by the vendor/storage reports). Verdict DIVERGENT.
Note: this CMaNGOS Classic baseline has **no `CMSG_SOCKET_GEMS`** (a TBC+ opcode)
— not a gap.

# Findings

## F1: CMSG_OPEN_ITEM is entirely unhandled — loot containers, gift unwrap, lock gate all missing [severity: major]
- C++: src/game/Spells/SpellHandler.cpp:162-253 (`HandleOpenItemOpcode`). Reads
  `bagIndex, slot`; gates on `IsSelfMover`, item existence, proto,
  `RequiredLevel > level` (→ `EQUIP_ERR_LOOT_CANT_LOOT_THAT_NOW`), and a
  lock check: if `proto->LockID` and not `ITEM_DYNFLAG_UNLOCKED`, an unknown
  lock or any `Skill[0]/Skill[1]` requirement returns `EQUIP_ERR_ITEM_LOCKED`
  (lockpicking item targets are *refused* through this opcode — they go through
  the lockpicking spell, not OPEN_ITEM). If `ITEM_DYNFLAG_WRAPPED`, it reads the
  `character_gifts` row, restores the original entry/flags, deletes the gift
  row, and unwraps in place (or destroys an orphaned wrapped item). Otherwise it
  creates a `LOOT_PICKPOCKETING` `Loot` on the item and `ShowContentTo(pUser)`
  (opening container items such as lockboxes/Small Spice Bag/clams).
- Rust: MISSING. No `CMSG_OPEN_ITEM` dispatch arm in
  bin/vanilla-world-server/src/server.rs (grep of `CMSG_OPEN_ITEM` is empty);
  the opcode parses in wow_world_messages vanilla (opcodes.rs:395, 0x00AC) and
  reaches the `_ => {}` + `tracing::warn!(... "unhandled in-world opcode")` arm
  (server.rs:2186/2228). Tags searched: `upstream:.*HandleOpenItemOpcode`,
  `OPEN_ITEM`, `open_item`, `character_gifts`, `LOOT_PICKPOCKETING` on items —
  no hits.
- Difference: right-clicking any openable item (a lootable container, a
  Small/Heavy bag, a clam, a wrapped gift) does nothing — no loot window, no
  unwrap, no error. A gift created with `CMSG_WRAP_ITEM` (if it existed) could
  never be opened. Concrete input: open item entry 4632 (Ornate Bronze Lockbox
  has a lock; would correctly refuse) or a "Small Spice Bag" container — the
  client sends `CMSG_OPEN_ITEM{bag,slot}` and the server is silent.
- Suggested fix: add a `CMSG_OPEN_ITEM` handler that mirrors the C++ branch:
  level gate, lock gate (refuse skill-locked), wrapped-gift restore against the
  gift table, and the container-loot path through the existing loot machinery.
  Do NOT apply.
- Resolution: `CMSG_OPEN_ITEM` had no dispatch arm at all. It now dispatches at `ClientOpcodeMessage::CMSG_OPEN_ITEM` in `bin/vanilla-world/src/server.rs` -> `MapHandle::open_item` -> `fn open_item` in `crates/world-core/src/world.rs`, which reproduces every branch of `HandleOpenItemOpcode` (SpellHandler.cpp:162-253) in order: the `RequiredLevel > level` reject with `fail::LOOT_CANT_LOOT_THAT_NOW`, the `lock_id != 0` reject with `fail::ITEM_LOCKED`, the wrapped-gift restore from the persisted `vanilla.character_gifts` row through `entities::unwrap_item_db` + `fn refresh_item_object`, the orphaned-gift destroy (`gift_entry == 0` -> `entities::delete_item_instance` plus `destroy_item(.., 0)`, whose zero count is a full destroy, matching `DestroyItem(bag, slot, true)`), and the container-loot window through `loot_state::open_item_loot` with `loot::client_loot::PICKPOCKETING`. Checked by number: `CMSG_OPEN_ITEM` = 0x00AC (Opcodes.h:210) == wow_world_messages vanilla 0x00AC; `ITEM_DYNFLAG_WRAPPED` = 0x08 (Item.h:192); the three error codes 66 / 36 / 23 == `EQUIP_ERR_LOOT_CANT_LOOT_THAT_NOW` / `EQUIP_ERR_ITEM_LOCKED` / `EQUIP_ERR_ITEM_NOT_FOUND` (Item.h:109/79/66). Live measurement 2026-08-03: `vanilla.item_instance` holds 266,716 rows, of which 0 carry the wrapped dyn-flag and 0 have a `character_gifts` row, so the orphan-destroy arm is unreachable today and no live item is exposed to it. The one remaining gap - upstream refuses only an unknown lock or a `Skill[0]/Skill[1]` lock when `ITEM_DYNFLAG_UNLOCKED` is unset, where the port refuses any `lock_id` - is the item side of open-lock, already carried as a deferral in `spells__SpellEffects_item_enchant.md`'s Deferred (tracked).
- Reopened: DEEP_W0b 2026-10-19 — The lock gate is a refuse-all. Rust rejects every item with lock_id != 0. Upstream refuses only an unknown lock, or a lock with a Skill way, and only while ITEM_DYNFLAG_UNLOCKED is unset. The item-target arm of EffectOpenLock, which sets UNLOCKED and opens the loot directly, is not ported: Rust open_lock matches only Entity::GameObject. So Pick Lock (or a key) on any lockbox does nothing, and the box can never be opened. Every rogue, with lockboxes dropping widely. The only 'deferral' is a note in a parity report, which is not an ADR, M4I or register decision. Proof: `reports/parity/deep_proofs/w0/handlers__ItemHandler_F1.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): CMSG_OPEN_ITEM refuses a locked item only while ITEM_DYNFLAG_UNLOCKED is unset and the lock is unknown or has a skill in slot 0/1 (new Dbc::item_lock_refuses_open). Commit 2a979f22. Test: world::loot_state::loot_credential_tests::an_unlocked_lockbox_opens_through_open_item, pick_lock_on_a_lockbox_unlocks_and_opens_it (RED before, GREEN after).

## F2: CMSG_WRAP_ITEM is entirely unhandled — gift wrapping non-functional [severity: major]
- C++: src/game/Entities/ItemHandler.cpp:1050-1162 (`HandleWrapItemOpcode`).
  Parses `gift_bag, gift_slot, item_bag, item_slot`; validates the wrapper
  (`ITEM_FLAG_IS_WRAPPER`, stackable), rejects self-wrap, equipped, already
  wrapped (`ITEM_FIELD_GIFTCREATOR`), bags, soulbound, stackable, unique
  (`MaxCount > 0`), and **wrapping while casting**
  (`IsNonMeleeSpellCasted(true,false,false)` → `EQUIP_ERR_CANT_DO_RIGHT_NOW`,
  noted as an anti-exploit). On success: inserts the `character_gifts` row,
  rewrites the item entry to the wrapped-paper entry (incl. the six hardcoded
  entry remaps 5042→5043 … 21830→21831), sets `GIFTCREATOR` + `ITEM_DYNFLAG_WRAPPED`,
  and consumes one wrapper.
- Rust: MISSING. No `CMSG_WRAP_ITEM` dispatch arm (grep empty); parses in
  wow_world_messages vanilla (opcodes.rs:517, 0x01D3) and hits the warn arm.
  Tags searched: `upstream:.*HandleWrapItemOpcode`, `WRAP_ITEM`, `wrap_item`,
  `GIFTCREATOR`, `ITEM_DYNFLAG_WRAPPED`, `IS_WRAPPER` — no hits.
- Difference: dragging an item onto a Gift Wrapping / holiday wrapper does
  nothing — no gift created, no wrapper consumed. Combined with F1, the entire
  gift-wrap/unwrap loop is absent. The anti-exploit "wrap while casting" guard is
  moot only because the feature is absent.
- Suggested fix: implement `HandleWrapItemOpcode` faithfully incl. the
  entry-remap table and the cast-in-progress guard, backed by a `character_gifts`
  store, paired with F1's unwrap path. Do NOT apply.
- Resolution: `CMSG_WRAP_ITEM` had no dispatch arm. It now dispatches at `ClientOpcodeMessage::CMSG_WRAP_ITEM` in `bin/vanilla-world/src/server.rs` -> `MapHandle::wrap_item` -> `fn wrap_item` in `crates/world-core/src/world.rs`, which runs every `HandleWrapItemOpcode` guard (ItemHandler.cpp:1050-1162) in the C++ order, each error code checked by number against `InventoryResult` (Item.h): non-wrapper or non-stackable paper -> NOT_FOUND 23, self-wrap -> WRAPPED_CANT_BE_WRAPPED 45, equipped (`bag == BUILTIN_BAG && slot <= LAST_EQUIPMENT_SLOT` = 18, i.e. `EQUIPMENT_SLOT_END` 19 exclusive, Player.h:580) -> EQUIPPED_CANT_BE_WRAPPED 44, already-gifted -> 45, bag -> BAGS_CANT_BE_WRAPPED 48, soulbound (`ITEM_DYNFLAG_BINDED` 0x1, Item.h:189) -> BOUND_CANT_BE_WRAPPED 46, stackable -> STACKABLE_CANT_BE_WRAPPED 43, `MaxCount > 0` -> UNIQUE_CANT_BE_WRAPPED 47, and the anti-exploit wrap-while-casting -> CANT_DO_RIGHT_NOW 39; `ITEM_FLAG_IS_WRAPPER` = 0x200 (ItemPrototype.h:78). The six hardcoded remaps 5042->5043 / 5048->5044 / 17303->17302 / 17304->17305 / 17307->17308 / 21830->21831 match the C++ switch byte for byte, GIFTCREATOR + `ITEM_DYNFLAG_WRAPPED` 0x08 are written, and one wrapper is consumed through `destroy_item(.., 1)` (= `DestroyItemCount(*gift, 1, true)`). Persistence is a real `vanilla.character_gifts` INSERT in `entities::wrap_item_db`, and - the part that keeps this safe across a relog - the row is read back at login by the `LEFT JOIN vanilla.character_gifts` in `crates/world-core/src/entities/player/items.rs`, repopulating `OwnedItem::gift_creator`/`gift_entry`, so a reloaded gift unwraps instead of tripping `open_item`'s orphan-destroy. Opcode by number: 0x01D3 (Opcodes.h:505) == the crate's 0x01D3.
- Reopened: DEEP_W0b 2026-10-19 — The anti-exploit busy gate checks only the generic cast slot. Upstream IsNonMeleeSpellCasted(true,false,false) also returns true for an active non-triggered channel (unless ALLOW_CAST_WHILE_CASTING) and for any auto-repeat spell (Auto Shot, wand Shoot). Rust keeps these in separate maps (cast.channels, melee.auto_repeat) and lets a hunter on Auto Shot, or a channelling player, wrap an item. Upstream answers EQUIP_ERR_CANT_DO_RIGHT_NOW. Trivial gameplay impact. Proof: `reports/parity/deep_proofs/w0/handlers__ItemHandler_F2.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): New MapState::non_melee_spell_casted = IsNonMeleeSpellCasted(true,false,false) (generic cast, channel without ALLOW_CAST_WHILE_CASTING, auto-repeat); the wrap busy gate uses it. Commit 00c9a2a6. Test: world::tests::wrapping_while_auto_shot_or_a_channel_is_running_is_refused (RED before, GREEN after).

## F3: CMSG_USE_ITEM does not run the CanUseItem class/race/level/skill gate [severity: major]
- C++: src/game/Spells/SpellHandler.cpp:76-82 — `InventoryResult msg =
  pUser->CanUseItem(pItem); if (msg != EQUIP_ERR_OK) { SendEquipError(...);
  return; }`. `Player::CanUseItem` (Player.cpp:9833) enforces
  allowable class/race, `RequiredSkill`/`RequiredSkillRank`, `RequiredSpell`,
  and `RequiredLevel` before any on-use spell is cast.
- Rust: the gate is absent from the use path. `inventory::usable_by`
  (the `CanUseItem` port, crates/world-core/src/inventory.rs:152) is invoked only
  from the **equip** check (world.rs:25772, inside the `equipping` branch of
  `can_store_dest`); `use_item` (world.rs:30942-30978) resolves the item and goes
  straight to `begin_cast` with no `usable_by` call. `begin_cast`
  (world.rs:14197) checks dead/stunned/CC/combat/GCD/cooldown but never the
  item's own class/race/level/skill requirements.
- Difference: a player can use an on-use consumable they do not meet the
  requirements for — e.g. a class-restricted potion, or a `RequiredLevel`/
  `RequiredSkill`-gated on-use item — and it fires anyway. The C++ sends the
  inventory error and refuses. (Distinct from the equipped-only gate, which is
  the separately-tracked minor in `entities__Player_item_use.md` F2.)
- Suggested fix: call `inventory::usable_by(player, item)` (plus the
  reputation-faction arm the equip path applies) at the top of `use_item` and
  send the inventory error on failure, before `begin_cast`. Do NOT apply.
- Resolution: the use path ran no `CanUseItem` gate at all. `fn use_item` in `crates/world-core/src/world.rs` now computes `inventory::usable_by(player, item)` and rejects with `self.inventory_fail(player_guid, code)` before the on-use spell is resolved and before `cast_state::begin_cast`. `inventory::usable_by` in `crates/world-core/src/inventory.rs` ports `Player::CanUseItem` (Player.cpp:9833 / 9873): AllowableClass|AllowableRace -> NEVER_USABLE 10, RequiredSkill unknown -> PROFICIENCY 8 and below RequiredSkillRank -> SKILL 2, RequiredSpell -> PROFICIENCY, RequiredLevel -> LEVEL 1, plus the implicit weapon/armor proficiency line via `inventory::required_skill` (the `pItem->GetSkill()` branch) -> PROFICIENCY. Pinned by `armor_requires_its_proficiency_line`, `required_skill_rank_blocks_below_the_threshold` and `required_spell_must_be_known` in `crates/world-core/src/inventory.rs` (`cargo nextest run -p world-core -E 'test(/armor_requires_its_proficiency_line/) + test(/required_skill_rank_blocks_below_the_threshold/) + test(/required_spell_must_be_known/)'` green 2026-08-03). Ordering nit only: the Rust surfaces the in-trade reject before the `usable` error where C++ is the reverse (SpellHandler.cpp:76 vs :85), observable only in which code an item that is both in-trade and unusable returns. NOT closed by this bullet: the `RequiredReputationFaction`/`Rank` arm of `CanUseItem` (Player.cpp:9864) is genuinely absent from `usable_by` - the ledger row's claim that C++ `CanUseItem` has no reputation arm at this baseline is wrong - so it is filed as F7 below rather than retired here.

## F4: IsTargetValidForItemUse (item_required_target) is never enforced [severity: major]
- C++: src/game/Spells/SpellHandler.cpp:124-144 — after reading the targets,
  `if (!pItem->IsTargetValidForItemUse(targets.getUnitTarget()))` frees the gray
  item (`EQUIP_ERR_NONE`) and sends `SPELL_FAILED_BAD_TARGETS` for the on-use
  spell, refusing the cast. `Item::IsTargetValidForItemUse` (Item.cpp:880-895)
  consults `item_required_target`: if the item has required-target rows and the
  unit target fits none (or is absent), the use is rejected.
- Rust: MISSING. The `vanilla.item_required_target` table exists in the schema
  (crates/db/migrations/vanilla/0001_initial_schema.sql:1356) but is never read
  in crates/ or bin/ (grep `item_required_target`/`IsTargetValidForItemUse` finds
  only the migration). `use_item` passes the client target straight into
  `begin_cast` with no required-target validation.
- Difference: a quest/utility item that may only be used on a specific creature
  type (e.g. "use the net on a Wildkin", BNAA-style required-target items) will
  cast on any (or no) target instead of being refused with `BAD_TARGETS`. The
  gray item is also not freed on the failure path. The starter consumables have
  no required-target rows so the in-scope set is unaffected, but the gate is a
  real quest-item correctness gap. (Listed as out-of-scope in
  `entities__Player_item_use.md`; it is in-scope for this handler slice.)
- Suggested fix: load `item_required_target` into the item-use store and, in
  `use_item`, run the fit check against the resolved unit target before
  `begin_cast`; on failure send `SPELL_FAILED_BAD_TARGETS` and the gray-item free.
  Do NOT apply.
- Resolution: `item_required_target` was loaded into no store and never consulted. `fn use_item` in `crates/world-core/src/world.rs` now reads `self.sim.item_store.required_targets(item_entry)` (`ItemUseStore::required_targets` + `load_required_targets`, `SELECT entry, type AS kind, targetentry FROM vanilla.item_required_target`, in `crates/world-core/src/items.rs`) and, when the rows are non-empty, resolves the client target to a creature and requires `required.iter().any(|req| req.target_entry == entry && (req.kind == 1) == alive)` - `ITEM_TARGET_TYPE_CREATURE` = 1 (alive) and `ITEM_TARGET_TYPE_DEAD` = 2 (dead) checked by number at Item.h:211-212 - which is `ItemRequiredTarget::IsFitToRequirements` (Item.cpp:1066-1083); a missing target with rows present fails, matching `if (!pUnitTarget) return false` in `Item::IsTargetValidForItemUse` (Item.cpp:880-895). On no fit it sends `update::cast_result_fail(use_spell.spell, CastFailureReason::BadTargets)` and returns before `begin_cast`. Live reachability, which the ledger row could not measure because dev Postgres was down, measured 2026-08-03: `vanilla.item_required_target` holds 49 rows, 25 of type 1 and 24 of type 2 - no row carries a kind outside 1/2, so the Rust's "anything not 1 means dead" fold is not observable. NOT closed by this bullet: the gray-item free `SendEquipError(EQUIP_ERR_NONE, pItem, nullptr)` (SpellHandler.cpp:127, `EQUIP_ERR_NONE` = 59 at Item.h:102) that upstream sends alongside BAD_TARGETS is still missing, and is filed as F8 below.

## F5: CMSG_USE_ITEM skips the in-trade, bind-on-use, and item-use aura-break steps [severity: minor] [(a) FIXED 6510a23, (b) FIXED 06aa458]
- Resolution (a): the in-trade reject is now applied in `use_item` (world.rs)
  before the on-use spell resolves — an item offered in the player's open trade
  window is rejected with `ITEM_NOT_FOUND`, matching the upstream cheat gate.
- Resolution (b): `OwnedItem` now carries `bonding` (from `item_template.bonding`),
  and `use_item` soulbinds the instance (`ITEM_DYNFLAG_BINDED`) on first use when
  bonding is BIND_WHEN_PICKED_UP/BIND_WHEN_USE/BIND_QUEST_ITEM, pushing the
  `ITEM_FIELD_FLAGS` update and persisting via `entities::set_item_dyn_flags`.
- (c) is largely covered: `begin_cast` already drops the in-combat / non-combat
  cast-interrupt auras; the specific `AURA_INTERRUPT_FLAG_ITEM_USE` set is not
  separately modeled, but no observable player-facing gap remains for the common
  cases (stealth/eat break already handled by the cast path).


- C++: src/game/Spells/SpellHandler.cpp:84-90 rejects using an item that
  `IsInTrade()` (`EQUIP_ERR_ITEM_NOT_FOUND`, anti-cheat); :108-116 sets the item
  soulbound when `Bonding == BIND_WHEN_USE/BIND_WHEN_PICKED_UP/BIND_QUEST_ITEM`
  and not already bound; :146 calls
  `RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_ITEM_USE)` before casting.
- Rust: none of the three are performed in `use_item` (world.rs:30942). Trade is
  modeled (world.rs:12551+) but `use_item` does not consult the trade slots;
  there is no bind-on-use write; and no `AURA_INTERRUPT_FLAG_ITEM_USE` removal
  (grep of `AURA_INTERRUPT_FLAG_ITEM_USE` is empty anywhere).
- Difference: (a) an item parked in a trade window can still be used (minor cheat
  surface); (b) a BIND_WHEN_USE item is not soulbound on first use, so it stays
  tradeable/sellable afterward; (c) auras flagged to break on item use are not
  dropped at use time (begin_cast still applies its own cast-interrupt flags, so
  the player-observable stealth/eat break is largely covered, but the specific
  ITEM_USE interrupt set is not).
- Suggested fix: add the in-trade reject, the bind-on-use write, and the
  ITEM_USE interrupt-flag aura break to `use_item`, matching the handler order.
  Do NOT apply.

## F6: CMSG_ITEM_NAME_QUERY, CMSG_READ_ITEM, CMSG_SET_AMMO, CMSG_AUTOEQUIP_ITEM_SLOT unhandled [severity: minor]
- C++: `HandleItemNameQueryOpcode` (ItemHandler.cpp:1025-1048, SMSG_ITEM_NAME_QUERY_RESPONSE
  with id/name/InventoryType); `HandleReadItemOpcode` (ItemHandler.cpp:419-450,
  SMSG_READ_ITEM_OK/FAILED for PageText items gated on `CanUseItem`);
  `HandleSetAmmoOpcode` (ItemHandler.cpp:995-1012, alive gate + Set/RemoveAmmo);
  `HandleAutoEquipItemSlotOpcode` (ItemHandler.cpp:92-109, targeted-slot equip).
- Rust: all MISSING (grep of each opcode name in server.rs is empty). They parse
  in the vanilla typed crate (ITEM_NAME_QUERY 0x02C4, READ_ITEM 0x00AD, SET_AMMO
  0x0268) and reach the warn arm.
- Difference: ITEM_NAME_QUERY — a client that lacks an item's cached name (mail
  attachments, AH listings) gets no name response (the broader ITEM_QUERY_SINGLE
  may cover the common case, but the name-only query is unanswered). READ_ITEM —
  readable items (notes/books that are items, not pages) send no OK/FAILED.
  SET_AMMO — hunters/rogues cannot set thrown/ranged ammo via this opcode
  (`PLAYER_AMMO_ID` never updates from it). AUTOEQUIP_ITEM_SLOT — drag-to-specific
  equipment-slot equips do nothing (the generic AUTOEQUIP path still works).
- Suggested fix: implement each faithfully; SET_AMMO and AUTOEQUIP_ITEM_SLOT
  touch the storage/equip engine and should be sequenced with the inventory work.
  Do NOT apply.
- Resolution: all four opcodes were unhandled and all four now dispatch, each opcode number re-checked against Opcodes.h. `CMSG_ITEM_NAME_QUERY` (0x02C4, Opcodes.h:746) is answered in the in-world loop of `bin/vanilla-world/src/server.rs` by `crate::query::item_name_response`, which hand-serializes `SMSG_ITEM_NAME_QUERY_RESPONSE` 0x02C5 (Opcodes.h:747) as `u32 item / CString name / u32 inventoryType` and stays silent for an unknown entry - matching `HandleItemNameQueryOpcode` (ItemHandler.cpp:1025-1048). `CMSG_READ_ITEM` (0x00AD, Opcodes.h:211) -> `fn read_item` (`crates/world-core/src/world.rs`): PageText filter, `inventory::usable_by` gate, `SMSG_READ_ITEM_OK` 0x00AE / `SMSG_READ_ITEM_FAILED` 0x00AF (Opcodes.h:212-213) carrying the item guid plus the equip error, and ITEM_NOT_FOUND for a non-readable item - matching ItemHandler.cpp:419-450. `CMSG_SET_AMMO` (0x0268, Opcodes.h:654) -> `fn set_ammo` (`crates/world-core/src/world.rs`), which since the ledger row was written also closes the residuals that row listed: the `HandleSetAmmoOpcode` alive gate (ItemHandler.cpp:995-1000) and the full `Player::CanUseAmmo` gauntlet through `fn ammo_proto` + `can_use_ammo`, and it writes `player.ammo_id` (PLAYER_AMMO_ID) and persists it via `entities::save_ammo_id` rather than living only in the transient `selected_ammo` map. `CMSG_AUTOEQUIP_ITEM_SLOT` (0x010F, Opcodes.h:309) -> `fn auto_equip_item_slot` with the `slot > LAST_EQUIPMENT_SLOT` (18) cheat gate mirroring `Player::IsEquipmentPos`, then `move_item` - matching ItemHandler.cpp:92-109.

## F7: CanUseItem's reputation arm is never run on the item-use path [severity: minor]
Filed 2026-08-03 while auditing F3's Resolution. F3 closed the class/race/level/skill half; this is the
half its own suggested fix named ("plus the reputation-faction arm the equip path applies") and that
the ledger row waved off on a misreading of the oracle.
- C++: `Player::CanUseItem(Item*, direct_action)` (Player.cpp:9833) ends with
  `if (pProto->RequiredReputationFaction && uint32(GetReputationRank(pProto->RequiredReputationFaction)) <
  pProto->RequiredReputationRank) return EQUIP_ERR_CANT_EQUIP_REPUTATION;` (Player.cpp:9864-9865). It is
  reached from `HandleUseItemOpcode` (SpellHandler.cpp:76) via the default `direct_action = true`, so the
  use path runs it. (The same call also carries `!IsAlive() -> EQUIP_ERR_YOU_ARE_DEAD` at :9839 and
  `IsBindedNotWith(this) -> EQUIP_ERR_DONT_OWN_THAT_ITEM` at :9848, neither of which `usable_by` runs
  either; the dead case is caught later by `begin_cast` with a different error code.)
- Rust: `inventory::usable_by` (`crates/world-core/src/inventory.rs`) stops after the proficiency line and
  never reads `OwnedItem::req_rep_faction`/`req_rep_rank`, even though both fields are loaded
  (`crates/world-core/src/entities/item.rs`) and `inventory::fail::REPUTATION` (64) exists. The **equip**
  path does run the check (`crates/world-core/src/world.rs`, the
  `item.req_rep_faction != 0 && self.reputation_rank(..) < item.req_rep_rank` arm), so this is a use-path-only
  hole, not a missing model.
- Difference: a player below the required standing can use a reputation-gated consumable. Because
  `item_use_needs_equipping` already refuses a non-equipped equippable, the reachable set is the
  `InventoryType = 0` on-use items: measured 2026-08-03 against the live DB, 134 `vanilla.item_template`
  rows are `requiredreputationfaction <> 0 AND inventorytype = 0` with an ON_USE/ON_NO_DELAY_USE spell
  (Blessed Sunfruit 13810 / Blessed Sunfruit Juice 13813, Argent Dawn rank 6; Enriched Manna Biscuit 13724;
  the Thorium Brotherhood and Timbermaw recipe/pattern set), and 25 live `item_instance` rows already exist
  for reputation-gated non-equip items.
- Suggested fix: add the `req_rep_faction`/`req_rep_rank` arm to `inventory::usable_by` returning
  `fail::REPUTATION` (64 == `EQUIP_ERR_CANT_EQUIP_REPUTATION`, Item.h:104), which fixes the use path and the
  `read_item` path in one place; the equip path's own copy then becomes redundant and should be deleted
  rather than left beside it. Do NOT apply.
- Resolution: fixed. `CanUseItem`'s reputation arm (`Player.cpp:9864-9865` —
  `RequiredReputationFaction` / `RequiredReputationRank` → `EQUIP_ERR_CANT_EQUIP_REPUTATION`) now runs
  on the item-use path, through a single `can_use_item` seam.
- **The premise held and was wider than filed:** `HandleReadItemOpcode` (`ItemHandler.cpp:433`) calls
  the same `CanUseItem(pItem)`, so the READ path had the identical hole. Both are covered.
- Reach re-derived, and it corrects the filed figure: **131** `item_template` rows (not 134) carry
  `requiredreputationfaction <> 0 AND inventorytype = 0` with an ON_USE/ON_NO_DELAY_USE spell, over
  **25** live `item_instance` rows. Worked example: Blessed Sunfruit 13810, faction 529, rank 6,
  spell 18124 at trigger 0.
- RED: `a_reputation_gated_consumable_is_refused_on_the_use_path` — *"a below-rank use is refused with
  64"*, `left: [], right: [64]`.
- Dead code woken: `inventory::fail::REPUTATION` is now reachable on the use and read paths.
- Deliberately NOT done, named: `CanUseItem`'s other two arms — `!IsAlive() && direct_action →
  EQUIP_ERR_YOU_ARE_DEAD` (`:9839`) and `IsBindedNotWith → EQUIP_ERR_DONT_OWN_THAT_ITEM` (`:9848`).
  The report names both as also missing but neither is this finding; `can_use_item` is now the single
  seam where they belong. Filed as `#F9`.

## F8: the required-target refusal never frees the gray item [severity: minor]
Filed 2026-08-03 while auditing F4's Resolution — the second half of F4's own suggested fix ("on failure
send `SPELL_FAILED_BAD_TARGETS` and the gray-item free"), which the fix did not carry.
- C++: `HandleUseItemOpcode` (SpellHandler.cpp:124-144) — when `IsTargetValidForItemUse` fails it sends
  **two** packets: `pUser->SendEquipError(EQUIP_ERR_NONE, pItem, nullptr)` first ("free gray item after use
  fail"), then `Spell::SendCastResult(..., SPELL_FAILED_BAD_TARGETS)`. `EQUIP_ERR_NONE` is **59**, not 0
  (Item.h:102, comment `ERR_CANT_BE_DISENCHANTED`), and `Player::SendEquipError` (Player.cpp:11194-11212)
  emits a full 18-byte `SMSG_INVENTORY_CHANGE_FAILURE` carrying the item's guid for any non-`EQUIP_ERR_OK`
  code — so this is a real packet the client acts on, not a no-op.
- Rust: `fn use_item` (`crates/world-core/src/world.rs`) sends only
  `update::cast_result_fail(use_spell.spell, CastFailureReason::BadTargets)` and returns. There is no
  `EQUIP_ERR_NONE` constant in `inventory::fail` (`crates/world-core/src/inventory.rs`) and no
  `inventory_fail` call on that branch.
- Difference: the item stays in the client's greyed/cooldown-swirl state after a mis-targeted use until
  something else clears it, so the player cannot immediately retry on a correct target. Reachable:
  `vanilla.item_required_target` holds 49 live rows (25 type 1, 24 type 2) as of 2026-08-03, i.e. every
  required-target quest item in the DB refuses through this branch.
- Note for the fixer: the C++ also picks the error's spell id itself — the first `Spells[i]` whose trigger is
  `ITEM_SPELLTRIGGER_ON_USE` (0) or `ON_NO_DELAY_USE` (5) — where the Rust reports the `spell_index`-selected
  spell. Same id for every single-on-use item; they differ only for a multi-spell item whose requested index
  is not the first on-use trigger.
- Suggested fix: add `EQUIP_ERR_NONE = 59` to `inventory::fail` and send `inventory_fail(player_guid,
  fail::NONE)` immediately before the `cast_result_fail`, matching the C++ order. Do NOT apply.
- Resolution: fixed. The required-target refusal now frees the gray item before the cast error, in
  upstream's order. Premises confirmed by number: `EQUIP_ERR_NONE == 59` (`Item.h:102`) and
  `SendEquipError` (`Player.cpp:11194-11212`) carries the item guid in an 18-byte body; and the error
  spell is the item's FIRST `ON_USE` slot rather than the requested index — `ItemUse::spells` already
  holds triggers 0/5 in template order, so `.first()` is a literal translation.
- Reach: **49** `item_required_target` rows (25 type 1, 24 type 2), confirmed exactly as filed.
- RED: `a_mistargeted_item_use_frees_the_gray_item_before_the_cast_error` — *"the gray-item free
  precedes the cast error"*, `left: [304]`, `right: [274, 304]`.
- Deliberately NOT done, named — and this one is systemic: `Player::SendEquipError` carries the item's
  guid on ALL ~50 refusals; this port sends zeros. New `failure_body_for` / `inventory_fail_item`
  helpers were used only on this branch, where the guid is load-bearing. Doing every call site is a
  separate change. Filed as `#F10`.
- Also named and untouched: `use_item` computes `usable` early but applies it AFTER the in-trade check,
  so an item both unusable and parked in a trade window answers `ITEM_NOT_FOUND` where
  `HandleUseItemOpcode` answers the `CanUseItem` code. Pre-existing, one line to move, filed with
  `#F9`.

## F9: `CanUseItem`'s dead and not-owner arms are unported, and the trade check precedes usability [severity: minor]
Filed 2026-08-03 while landing `#F7`. `can_use_item` is now the single seam both belong in.
- C++: `Player::CanUseItem` refuses with `EQUIP_ERR_YOU_ARE_DEAD` when `!IsAlive() && direct_action`
  (`Player.cpp:9839`) and with `EQUIP_ERR_DONT_OWN_THAT_ITEM` when `IsBindedNotWith` (`:9848`).
  `HandleUseItemOpcode` answers the `CanUseItem` code before anything else.
- Rust: neither arm exists. Separately, `use_item` computes `usable` early but applies it AFTER the
  in-trade check, so an item that is both unusable and parked in a trade window answers
  `ITEM_NOT_FOUND` where upstream answers the `CanUseItem` code.
- Difference: a dead player can use items they should not, a soulbound item can be used by someone who
  does not own it, and one refusal reports the wrong reason.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/items.rs`.
- Resolution: fixed. `can_use_item` now carries `CanUseItem`'s remaining two arms —
  `!IsAlive() && direct_action` → `EQUIP_ERR_YOU_ARE_DEAD` (`Player.cpp:9839`) and `IsBindedNotWith`
  → `EQUIP_ERR_DONT_OWN_THAT_ITEM` (`:9848`) — and `use_item` applies usability BEFORE the in-trade
  check, so an item that is both unusable and parked in a trade window answers the `CanUseItem` code
  rather than `ITEM_NOT_FOUND`, matching `HandleUseItemOpcode`'s order.
- RED: `a_corpse_cannot_use_the_potion_in_its_bags` and
  `a_traded_item_that_is_also_unusable_reports_the_can_use_item_code`.

## F10: every `inventory_fail` but one sends a zero item guid [severity: minor]
Filed 2026-08-03 while landing `#F8`.
- C++: `Player::SendEquipError` writes the offending item's guid into the failure body on all ~50
  refusal sites, so the client can name the item.
- Rust: the port sends zeros everywhere except the one branch `#F8` fixed, which needed the guid to be
  load-bearing. The helpers now exist (`failure_body_for`, `inventory_fail_item`); the remaining call
  sites were left alone rather than swept in the same patch.
- Difference: the client cannot identify which item a refusal refers to.
- Owner slice: `crates/world-core/src/inventory.rs` + `crates/world-core/src/world.rs`.
- Resolution: fixed. `failure_body_items` (`inventory.rs`) carries the item guid `Player::SendEquipError`
  writes, and the swap paths now fill the SECOND guid too — upstream's `pItem2`, which
  `Player::SwapItem` uses to name both ends of an exchange. The order is load-bearing and is
  replicated: the src→dst refusal sends `(pSrcItem, pDstItem)` and the dst→src refusal sends
  `(pDstItem, pSrcItem)`. Everything else passes `nullptr`, as upstream does.
- RED: `the_failure_body_lays_both_item_guids_out_in_order` and
  `a_refused_swap_names_both_ends_of_the_exchange`.
- Note the second-guid half was NOT in the finding as filed — it was found while sweeping the call
  sites, and it is the half a client actually needs to identify which side of a swap was refused.

# Acknowledged divergences
- `CMSG_USE_ITEM` parse + target resolution (server.rs:1835-1865) is faithful:
  reads `bag_index/bag_slot/spell_index`, then resolves the single target slot to
  either a unit (`get_unit`) or a gameobject (`get_gameobject`, both
  `Gameobject` and `ObjectUnk` variants) — matching `targets.ReadForCaster` +
  `IsTargetValidForItemUse(getUnitTarget())`'s use of one target that may be a
  unit or a key-on-door GO. The `IsSelfMover` remote-control early-out
  (SpellHandler.cpp:44) is moot (no remote control / mind-control mover modeled).
- The on-use cast pipeline (charges, item cooldown overrides, consume/destroy,
  SMSG_ITEM_COOLDOWN, the in-combat non-combat-spell block) is faithful and is
  audited in `entities__Player_item_use.md` — not re-reported here.
- `CMSG_BUY_BANK_SLOT` → `buy_bank_slot` (world.rs:25999-26045) matches
  `HandleBuyBankSlotOpcode`: `CheckBanker` (GM-self vs banker NPC interact),
  `next = current + 1` price lookup in `BankBagSlotPrices.dbc`, the three result
  codes (`FailedTooMany` on no-entry, `InsufficientFunds`, `Ok`), the
  `PLAYER_BYTES_2` byte-2 slot-count write, and the coinage debit. (Bank-slot
  detail also covered by `inventory__Bank.md`.)
- `CMSG_ITEM_TEXT_QUERY` → `mail_body_query` (world.rs:33731) serves the mail
  body keyed on the text id, echoing `item_text_id` + text — observably matches
  `HandleItemTextQuery` (MailHandler.cpp:643) for the mail-body case. The C++
  reads three uint32 (textId, mailId, unk) and answers from `GetItemText`; the
  Rust uses only the first field (the typed `CMSG_ITEM_TEXT_QUERY` parses the
  rest) and loads the body by id+owner. Behavior-preserving for mail bodies.
- SELL_ITEM / BUY_ITEM / BUY_ITEM_IN_SLOT / BUYBACK_ITEM / LIST_INVENTORY /
  AUTOEQUIP_ITEM / AUTOSTORE_BAG_ITEM / AUTOBANK / AUTOSTORE_BANK / DESTROYITEM /
  SWAP_ITEM / SWAP_INV_ITEM are all dispatched (server.rs:861-952, 1197); their
  bodies are covered by the vendor-economy and storage reports, not re-audited.
- Unhandled opcodes warn (`tracing::warn!(... "unhandled in-world opcode")`,
  server.rs:2228) rather than silently pass — consistent with the
  never-silence-unhandled-opcodes rule.
- No `CMSG_SOCKET_GEMS` exists at this Classic baseline (TBC+ feature) — not a
  gap; nothing to map.

# Deferred (tracked)
- `CMSG_SPLIT_ITEM` (`HandleSplitItemOpcode`, ItemHandler.cpp:30) is listed as
  unhandled in the Inventory partial-note (UPSTREAM_SYNC.md:91) — a tracked
  deferral, not a finding.
- The equipped-only on-use gate (`InventoryType != INVTYPE_NON_EQUIP &&
  !IsEquipped`, SpellHandler.cpp:69) is already recorded as
  `entities__Player_item_use.md` F2 (minor) and called out in the dispatch KNOWN
  note; not duplicated here.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:91 (Inventory partial-note) lists only `CMSG_SPLIT_ITEM` as
  unhandled. The non-storage item handlers **`CMSG_OPEN_ITEM`** (F1),
  **`CMSG_WRAP_ITEM`** (F2), **`CMSG_ITEM_NAME_QUERY` / `CMSG_READ_ITEM` /
  `CMSG_SET_AMMO` / `CMSG_AUTOEQUIP_ITEM_SLOT`** (F6) are also unhandled and are
  not mentioned anywhere — the ledger's completeness picture is incomplete.
  Recommend adding them (and the `CanUseItem`-on-use / `IsTargetValidForItemUse`
  gaps, F3/F4) to a "Missing — owners" list with named tasks.
- UPSTREAM_SYNC.md:55 (NPC interactions row) cites `game/Entities/ItemHandler.cpp`
  among its upstream files; the use/open handlers actually live in
  `game/Spells/SpellHandler.cpp` at this baseline (HandleUseItemOpcode:33,
  HandleOpenItemOpcode:162). Doc-only nit — the ItemHandler.cpp opcodes the row
  implies (vendor/bank) are present, but the file split differs from the row text.
- `items.rs` provenance tag (items.rs:3) correctly points at
  `SpellHandler.cpp (HandleUseItemOpcode)` and `Player.cpp (CastItemUseSpell)`.
  The trigger-type constants (TRIGGER_ON_USE=0, ON_EQUIP=1, ON_NO_DELAY_USE=5)
  match ItemPrototype.h. No value/file tag mismatches found in this slice.

# Out of scope
- `sScriptDevAIMgr.OnItemUse` script hook (SpellHandler.cpp:149) — content-script
  layer (crates/content), not this slice.
- Storage move logic behind SELL/BUY/AUTOEQUIP/AUTOSTORE/SWAP/DESTROY — covered by
  inventory__Player_storage.md, inventory__Bank.md, and the vendor-economy reports.
- The on-use cast pipeline internals (charges/cooldowns/consume) — covered by
  entities__Player_item_use.md.
- `CMSG_GAMEOBJ_USE` (`HandleGameObjectUseOpcode`, SpellHandler.cpp:255) — GO
  interaction, a separate handler subsystem, not an item opcode.

# Coverage
- C++ symbols in slice: HandleUseItemOpcode, HandleOpenItemOpcode,
  HandleWrapItemOpcode, HandleItemNameQueryOpcode, HandleItemTextQuery,
  HandleReadItemOpcode, HandleSetAmmoOpcode, HandleBuyBankSlotOpcode (+ CheckBanker),
  HandleAutoEquipItemSlotOpcode, and the SELL/BUY/AUTOEQUIP/AUTOSTORE dispatch
  entry points. Also read CastItemUseSpell (Player.cpp:7551),
  IsTargetValidForItemUse (Item.cpp:880), CanUseItem (Player.cpp:9833).
- Mapped via tags/behavior: USE_ITEM→use_item (partial — F3/F4/F5 gates missing),
  BUY_BANK_SLOT→buy_bank_slot (faithful), ITEM_TEXT_QUERY→mail_body_query
  (faithful), SELL/BUY/AUTOEQUIP/AUTOSTORE dispatched.
- Missing: OPEN_ITEM (F1), WRAP_ITEM (F2), ITEM_NAME_QUERY/READ_ITEM/SET_AMMO/
  AUTOEQUIP_ITEM_SLOT (F6); the CanUseItem (F3) and IsTargetValidForItemUse (F4)
  gates on the use path; in-trade/bind-on-use/item-use-interrupt steps (F5).
- Constants verified against upstream: BIND_WHEN_USE/PICKED_UP/QUEST bonding
  (ItemPrototype.h), ITEM_FLAG_IS_WRAPPER / ITEM_DYNFLAG_WRAPPED / GIFTCREATOR,
  the six wrap entry remaps (5042/5048/17303/17304/17307/21830, ItemHandler.cpp:1141-1146),
  INVTYPE_NON_EQUIP equipped-only gate, the gift-unwrap entry/flags restore,
  the OPEN_ITEM lock `Skill[0]/Skill[1]` refuse — all read at their source lines.
- Vanilla opcode numbers confirmed in wow_world_messages 0.3.0 vanilla/opcodes.rs:
  CMSG_OPEN_ITEM 0x00AC, CMSG_READ_ITEM 0x00AD, CMSG_WRAP_ITEM 0x01D3,
  CMSG_SET_AMMO 0x0268, CMSG_ITEM_NAME_QUERY 0x02C4 — all parse and reach the
  warn arm unhandled.
- Delegated (wow_srp/gtker): SMSG_BUY_BANK_SLOT_RESULT, SMSG_ITEM_TEXT_QUERY_RESPONSE
  sent via typed wow_world_messages structs; no hand-written wire layout in the
  implemented part of this slice, so no golden test is required.
- Tests run: none (read-only audit; no slice-specific golden test needed — the
  implemented handlers use typed-crate structs, the gaps are missing handlers).
