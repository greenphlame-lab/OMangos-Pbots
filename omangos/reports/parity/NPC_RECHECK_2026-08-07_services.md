---
area: game/Entities/NPCHandler.cpp (non-trainer, non-gossip arms) + hello opcodes (banker, stable, innkeeper, spirit healer, tabard, auction hello, petition vendor, battlemaster hello)
slice: HandleBankerActivate/SendShowBank/HandleBuyBankSlot; MSG_LIST_STABLED_PETS/SendStablePet/HandleStablePet/HandleUnstablePet/HandleBuyStableSlot/HandleStableRevivePet/HandleStableSwapPet; CMSG_BINDER_ACTIVATE/SendBindPoint; HandleSpiritHealerActivate; MSG_TABARDVENDOR_ACTIVATE; HandleAuctionHello/SendAuctionHello; HandlePetitionShowList/HandlePetitionBuy (vendor arm); HandleBattlemasterHello; per-arm GetNPCIfCanInteractWith guards
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (deep-check minors batch 2, 2026-10-21)
checked: 2026-08-07
---

# Summary
The implemented misc-NPC-service surface is structurally faithful — wire layouts, result
codes, prices and the DBC/constant values all check out against the C++ and the 1.12 data
(StableSlotPrices {500, 50000}, BankBagSlotPrices, StableResult 0x01/0x06/0x08/0x09/0x0A,
ERR_BANKSLOT 0/1/3, charter 5863/16161/1000c/9 signs, npcflags vs Unit.h:509-525). Seven
CONFIRMED divergences (3 major, 4 minor) and 2 FLAGGED. The two biggest: the stable-swap
handler reads the wire u32 as a client *slot* where the C++ reads a *pet number* (the
gtker field-name trap again — swap fails or hits the wrong pet for every real client),
and the stable suite is missing upstream's dismissed/temporarily-unsummoned pet arms
(`Pet::TryLoadFromDB` + direct DB slot moves), whose absence can end in a purged
(lost) pet at default config. The per-arm interaction guards are inconsistently ported:
petitioner/tabard/auctioneer/spirit-healer carry the 5-yd gate, banker/innkeeper/stable/
battlemaster do not (banker has no distance, alive, or reaction check at all).

# Findings (CONFIRMED-DIVERGENCE — passed all four gates)

## F1: CMSG_STABLE_SWAP_PET u32 read as a client slot; upstream reads a pet number [severity: major]
- C++: NPCHandler.cpp:877-941 (`HandleStableSwapPet`) — `recv_data >> npcGUID >> pet_number;`
  then `SELECT slot, entry FROM character_pet WHERE owner = '%u' AND id = '%u'` — the second
  wire field is the **pet number** and the row is found **by id**.
- Rust: crates/world-core/src/world/pet_stable.rs:153-180 (`stable_swap_pet`) — doc-comments
  "Client slot N maps to DB stable slot N − 1", computes
  `db_slot = i16::try_from(pet_slot).unwrap_or(0) - 1` and matches `r.slot == db_slot`.
  Dispatch (bin/vanilla-world/src/server.rs:3804-3810) forwards gtker's `swap.pet_slot`
  verbatim — the field name is the crate's claim (cmsg_stable_swap_pet.wowm), not the C++'s.
- Difference: port pet numbers come from the global `db::pet_ids::allocate()` counter
  (world.rs:41738), so a stabled pet's number is essentially never `slot + 1`. Concrete: a
  hunter with an active pet and pet number 1057 in stable slot 1 clicks it in the stable UI
  → the client sends 1057 → Rust computes db_slot 1056 → no row → `ErrStable`; the C++
  swaps. With small early pet numbers it can even swap the *wrong* pet (number 2 in slot 2:
  request 2 → db_slot 1 → swaps slot 1's occupant). Could not refute: every C++ core
  (this reference at :930, same shape in vmangos) queries by id, and swap works on those
  servers — so the 1.12 client sends the pet number. The port's own `unstable_pet`
  correctly treats its u32 as `pet_number`, which the client sources from the same
  MSG_LIST_STABLED_PETS rows.
- Reachability: any hunter with an active pet + ≥1 stabled pet using the stable UI's swap.
- Suggested fix: treat the u32 as the pet number and look the row up by `pet_number`
  (mirror `unstable_pet`); drop the slot−1 mapping.
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): CMSG_STABLE_SWAP_PET's u32 is a pet number: MapCommand field renamed, row found by number in any slot (new pets::pet_slot_by_number), slot-1 mapping dropped. Commit 772a0980. Test: world::pet_stable::tests::swapping_names_the_pet_number_and_stables_the_dismissed_pet (#[ignore] live DB) (RED before, GREEN after).

## F2: Dismissed / temporarily-unsummoned pet arms of the stable handlers are missing [severity: major]
- C++: NPCHandler.cpp:662-676 (`HandleStablePet` else-arm), :792-822 (`HandleUnstablePet`
  else-arm), :913-927/:959-967 (`HandleStableSwapPet` else-arm), :533-558 (`SendStablePet`'s
  `firstSlot = PET_SAVE_AS_CURRENT` / dismissed-pet query): when no pet is summoned the C++
  runs `Pet::TryLoadFromDB` and moves the NOT_IN_SLOT / AS_CURRENT row directly in the DB,
  so a dismissed (or mount-temp-unsummoned) pet can be stabled, is auto-stabled into the
  freed slot on unstable/swap, and shows in the list (slot 0x03, or slot 1 when temp-unsummoned).
- Rust: crates/world-core/src/world/pet_stable.rs:107-128 (`stable_pet` requires
  `has_live_hunter_pet`, world.rs:41829-41839 = a *summoned* live hunter pet only),
  :252-292 (`bring_stabled_pet_to_current` only stables the *active* pet; a dismissed row
  at slot 100 is left in place).
- Difference (default config, `pet_unsummon_at_mount = false` both sides): (a) a hunter who
  dismissed their pet cannot stable it — CMSG_STABLE_PET answers `ErrStable` where C++
  succeeds; (b) unstabling pet B while pet A is dismissed leaves A at slot 100 instead of
  moving it into B's freed stable slot — B's next save as CURRENT/NOT_IN_SLOT runs
  `slot_eviction::purge_hunter_rows` (pets.rs:597-603, faithful to `SavePetToDB`) and
  **deletes A's row: the pet is lost**. In C++ A is safe in the stable. (c) the C++
  `SendPetTameFailure(PETTAME_DEAD/INVALIDCREATURE)` companion packets are never sent
  (only the bare `ErrStable`). With `pet_unsummon_at_mount = true` the same gaps also hit
  every mounted hunter, and the temp-unsummoned current pet vanishes from the stable list
  (`load_stabled` selects slots 1, 2, 100 only — never CURRENT).
- Reachability: dismiss-then-stable and dismiss-then-unstable are ordinary stable-UI
  sequences; the purge chain needs only a later save of the new current pet.
- Suggested fix: port the `TryLoadFromDB`-shaped arms — when no live pet, operate on the
  saved NOT_IN_SLOT/AS_CURRENT row via `move_pet_to_slot` (stable: into the free slot;
  unstable/swap: into the freed slot before promoting the target), and add the
  PET_TAME_FAILURE sends.
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): Stable/unstable/swap split on GetPet() like upstream: summoned dead -> PETTAME_DEAD, non-beast -> INVALIDCREATURE/ANOTHERSUMMONACTIVE; none summoned -> TryLoadFromDB over the SavedPets mirror (temp-unsummoned aware) with the same packets, then direct slot UPDATE of the NOT_IN_SLOT/AS_CURRENT rows (new pets::move_slot_rows + mirror). Stable needs a living player and clears temp-unsummon; list shows the mounted hunter's put-away pet at slot 1 and dismissed pets only when no live beast; swapped-in template must be tameable. Commit 772a0980. Test: world::pet_stable::tests::stabling_a_dead_dismissed_pet_answers_pettame_dead (offline) + a_dismissed_pet_can_be_stabled, unstabling_stables_the_dismissed_pet_into_the_freed_slot (#[ignore] live DB) (RED before, GREEN after).

## F3: Interaction guards missing on the banker / innkeeper / stable / battlemaster arms [severity: major]
- C++: Player.cpp:2414-2453 (`GetNPCIfCanInteractWith`): npcflag mask + `CanInteractNow`
  (Relations.cpp:617-661: alive, not charmed, target not fighting, reaction > unfriendly
  both ways) + `IsWithinDistInMap(INTERACTION_DISTANCE)` + (STABLEMASTER only)
  `getClass() == CLASS_HUNTER`. Every arm in this slice goes through it (CheckBanker at
  ItemHandler.cpp:862-885 logs "attempt open bank in cheating way").
- Rust, per arm:
  - banker (`banker_ok`, world.rs:57745-57749): npcflag only — **no distance, no alive,
    no reaction** check for CMSG_BANKER_ACTIVATE / CMSG_BUY_BANK_SLOT.
  - innkeeper (`binder_activate`, world.rs:66712-66730): flag + alive + Instanceable —
    **no distance**.
  - stable (`is_stable_master`, pet_stable.rs:27-38): alive + flag + `can_interact`
    (reaction/ghost) — **no distance, no hunter-class gate** (a non-hunter can list and
    buy stable slots; C++ refuses).
  - battlemaster (`send_battlemaster_hello`, world.rs:67017-67029): creature-exists +
    battlemaster_entry — **no distance** (C++ uses `GetMap()->GetCreature` too, but the
    port also skips the isBattleMaster npcflag; the entry-table gate covers that).
  - (petitioner, tabard, auctioneer, spirit healer all carry the 5-yd gate — verified.)
- Difference: a crafted CMSG_BANKER_ACTIVATE naming any banker on the map opens the bank
  (and CMSG_BUY_BANK_SLOT buys) from anywhere, including while dead or hostile-flagged;
  same shape for bind/stable/battlemaster. The C++ guard exists precisely against
  non-UI-originated packets. Could not refute: the dispatch chain (server.rs:2068 →
  world.rs:20046 → banker_activate) has no other distance check.
- Reachability: protocol-reachable (modified client); normal clients pre-gate via UI range.
- Suggested fix: one shared `npc_if_can_interact(player, npc, flag_mask)` helper doing
  flag + 5 yd + alive + `can_interact`, used by all four arms (keep the bot-host and GM
  `.stable`/`.bank` self-guid bypasses on their existing seams), + the hunter-class gate.
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): banker_ok = CheckBanker (GM .bank self-guid arm gated on the command's level, else gate with BANKER mask); binder_activate = IsAlive + gate with INNKEEPER mask; is_stable_master = CheckStableMaster (GM .stable arm, else gate with STABLEMASTER mask incl. CLASS_HUNTER). Battlemaster hello: upstream has NO reach gate there (bare GetMap()->GetCreature), so only the missing isBattleMaster npcflag check was added. Commit 012b8bbd. Test: world::tests::banker_innkeeper_and_stable_master_refuse_out_of_reach_and_non_hunters (RED before, GREEN after).

## F4: Bank-slot purchase missing the `slot > 6` cap — DBC rows 7-12 are buyable [severity: minor]
- C++: ItemHandler.cpp:897-904 — `if (slot > (BANK_SLOT_BAG_END - BANK_SLOT_BAG_START))
  return;` (69−63 = 6, Player.h:603-604): the 7th purchase is silently refused *before*
  the DBC lookup.
- Rust: world.rs:57770-57795 (`buy_bank_slot`) — no cap; relies on
  `dbc.bank_bag_slot_price(next)` returning `None` for `FailedTooMany`. But the shipped
  1.12 BankBagSlotPrices.dbc has 12 rows: slots 7-12 cost 999,999,999c — below the
  2,147,483,647c money cap, so `Some(price)` is returned and the sale proceeds.
- Difference: a max-wealth client sending a 7th CMSG_BUY_BANK_SLOT loses 999,999,999
  copper and gets `bank_bag_slots = 7` (byte 2 of PLAYER_BYTES_2 = 7; no usable slot —
  placement still capped at BANK_BAG_END). C++: silent no-op, money kept.
- Reachability: crafted packet only (the client UI draws exactly 6 bank bag slots).
- Suggested fix: early-return when `next > 6` before the price lookup, mirroring the C++.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 033e7368: buy_bank_slot silently drops next > BANK_BAG_END-BANK_BAG_START (6) before the price lookup. Adds Dbc::push_bank_bag_slot_price seam and the npc_service_tests module. Test: world-core world::npc_service_tests::a_seventh_bank_bag_slot_is_not_for_sale.

## F5: Bind-point packets carry the parent zone id where C++ sends the area id [severity: minor]
- C++: SpellEffects.cpp:5544-5578 (`Spell::EffectBind`) — `area_id = player->GetAreaId()`
  (the sub-area, e.g. Goldshire 87) goes into both SMSG_BINDPOINTUPDATE's 5th field and
  SMSG_PLAYERBOUND's area field.
- Rust: world.rs:66739-66759 (`binder_activate`) and world.rs:60064-60082 (`effect_bind`)
  — `Area::try_from(home.zone)`, where `Position::zone` is only ever the client-reported
  parent zone (`zone_update`, world.rs:65636-65641; the resurrect-ops comment at
  world/resurrect_ops.rs documents the same).
- Difference: binding at the Goldshire inn sends area 12 (Elwynn Forest) instead of 87
  (Goldshire); every inn that sits in a sub-area is affected. Client-visible in the
  "home" area name (bind confirmation / hearthstone location).
- Reachability: every innkeeper bind.
- Suggested fix: resolve the sub-area under the player via `area_at(x, y, z)` (already
  used by resurrect_ops for exactly this reason) and send that.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 3b3a9e55: bind_home_here (shared by innkeeper binder_activate and effect_bind) stores/sends the area under the player (area_at) in SMSG_BINDPOINTUPDATE, SMSG_PLAYERBOUND and the homebind. Test: world-core world::lifecycle_tests::a_bind_names_the_area_not_the_zone.

## F6: Battlemaster hello skips the GetBGAccessByLevel refusal [severity: minor]
- C++: BattleGroundHandler.cpp:60-65 — `if (!_player->GetBGAccessByLevel(bgTypeId)) {
  SendNotification(LANG_YOUR_BG_LEVEL_REQ_ERROR); return; }` — an under-level player gets
  the red notification and no list.
- Rust: world.rs:67017-67029 (`send_battlemaster_hello`) — resolves the BG and always
  sends SMSG_BATTLEFIELD_LIST. The min-level gate exists only at join
  (world/battlegrounds.rs:4464-4472), which refuses *silently*.
- Difference: a level-9 player clicking the WSG battlemaster gets the join window (and
  then dead-air on join) instead of "You do not meet the level requirement". No exploit —
  the join gate holds — but the player-visible flow differs.
- Reachability: any under-level player at a battlemaster (WSG <10, AB <20, AV <51).
- Suggested fix: check the template's min_level (battlemaster_bgs already resolves the
  type) and send the SMSG_NOTIFICATION arm instead of the list.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 18a0dbfc: BgRequest::List carries battlemaster_hello; the registry answers an out-of-range level at a battlemaster with SMSG_NOTIFICATION mangos_string 715 and no list (PvP-frame list ungated, as upstream). Test: world-core world::battlegrounds::tests::a_battlemaster_turns_away_an_under_level_player.

## F7: Petition buy-arm rejections are silent where C++ answers with packets [severity: minor]
- C++: PetitionsHandler.cpp:94-134 (`HandlePetitionBuyOpcode`) — name already a guild →
  `SendGuildCommandResult(GUILD_CREATE_S, name, ERR_GUILD_NAME_EXISTS_S)` at *buy* time;
  not enough money → `SendBuyError(BUY_ERR_NOT_ENOUGHT_MONEY, …)`; no room →
  `SendEquipError(msg, …)`; reserved/invalid name → `ERR_GUILD_NAME_INVALID`.
- Rust: world/petition_ops.rs:54-106 (`petition_buy`) — guild-membership / money / free-
  slot failures all `return` silently; the name-taken check is deliberately deferred to
  turn-in (comment at :69-70); reserved-name/strict checks not modelled (length-only
  `name_in_bounds`, the prior petition report already scoped `IsReservedName` out).
- Difference: buying a charter named after an existing guild succeeds (10s spent, refusal
  only at turn-in, rename available); buying with full bags does nothing at all — no
  "Inventory is full" — where C++ answers immediately. The client cannot pre-check
  either case.
- Reachability: any petitioner purchase with a taken name or full bags.
- Suggested fix: query the guild registry for the name at buy and send
  `GuildNameExistsS`; send the buy/equip error packets on the money / free-slot arms.

# Flagged (needs judgment)
- SMSG_BATTLEFIELD_LIST always advertises **zero running instances**
  (bg::battlefield_list_body, bg.rs:308-315, hardcodes count 0; the C++ fills the
  bracket's `m_clientBattleGroundIds`, BattleGroundQueue.cpp:1183-1190) and
  CMSG_BATTLEMASTER_JOIN's `instanceId` is dropped (server.rs:2525-2536) — instance-pick
  joining doesn't exist; only First Available. The port *does* mint client instance ids
  (bg__BattleGroundMgr#F5), but surfacing them at hello needs a world-registry→map query
  seam, and the existing golden test pins the empty form. Tradeoff: plumbing cost vs a
  feature that only matters once multiple same-bracket instances run concurrently.
- `buy_stable_slot` (pet_stable.rs:184-221) charges the money *before* the
  `set_stable_slot_count` DB write; on write error the player has paid and gets
  `ErrStable` with no slot. The C++ has no failure path here (sync write). Consistent
  with the project's fire-and-forget crash-loss stance, but it is an
  observable money-loss error path the reference cannot produce — refund-on-error or
  charge-after-write would close it.

# Verified-faithful (checked, holds)
- MSG_LIST_STABLED_PETS wire: gtker layout (guid, u8 count, u8 slots, rows of
  pet_number/entry/level32/CString/loyalty/u8 slot) matches SendStablePet byte-for-byte;
  current pet slot 0x01, stabled `db_slot + 1`, dismissed 0x03 (NPCHandler.cpp:505-585).
- Dismissed-row + live-pet coexistence concern refuted: `slot_eviction.purge_hunter_rows`
  (pets.rs:597-603 = SavePetToDB's DELETE) guarantees no NOT_IN_SLOT row exists while a
  hunter pet is summoned, so the "always shows slot-3 rows" hypothesis is a no-op.
- StableResult codes 0x01/0x06/0x08/0x09/0x0A (typed crate) = NPCHandler.cpp:38-45 enum.
- STABLE_SLOT_PRICES [500, 50_000] = the shipped StableSlotPrices.dbc (2 rows, parsed);
  MAX_STABLE_SLOTS 2 = Pet.h:37 MAX_PET_STABLES; ErrMoney/ErrStable arms in upstream order.
- `first_free_stable_slot` (candidates 1..=max not in taken, ordered) ≡ the C++
  break-at-first-gap scan over ordered slots (NPCHandler.cpp:678-698).
- `unstable_pet` refusing an AS_CURRENT row: the `slot BETWEEN 1 AND 2` filter in
  `stabled_pet_slot` (pets.rs:818-834) reproduces the :753-758 refusal.
- CMSG_STABLE_REVIVE_PET: wire/src/lib.rs:2010 consumes 0x0274 silently = the upstream
  stub (`HandleStableRevivePet` is DEBUG_LOG-only, :872-875). BURNDOWN #F23 confirmed FIXED.
- Bank: SMSG_SHOW_BANK guid echo; ERR_BANKSLOT codes 0/1/3 (typed = Player.h:100-103);
  price from BankBagSlotPrices.dbc; slot count in PLAYER_BYTES_2 byte 2 (=
  SetBankBagSlotCount's SetByteValue(…, 2, …)); persisted (entities__Player_save_load#F6
  confirmed FIXED at HEAD: vanilla.character_stable read/write live).
- Tabard: MSG_TABARDVENDOR_ACTIVATE dispatched inbound (server.rs:3346 + the
  dispatch-coverage test at :5568) and echoes the 8-byte guid = SendTabardVendorActivate;
  TABARDDESIGNER 0x400 + 5-yd guard. DISPATCH_COVERAGE_OPCODES#F10 confirmed FIXED.
- Auction hello: AUCTIONEER 0x1000 flag + 5-yd (`valid_auctioneer`); the self-guid GM
  carve-out matches GetCheckedAuctionHouseForAuctioneer's
  `GetAuctionAccessMode()==0 && !FindCommand("auction")` refusal; MSG_AUCTION_HELLO =
  guid + u32 houseId; sending the *generic* faction house id (2/6) where upstream picks
  the racial one (1-6) is observably identical — all six faction houses share one
  DBC rate row; house 7 is the tracked neutral deferral.
- Petitioner: full guard (flag 0x200 + 5 yd + can_interact); the skipped
  `isTabardDesigner()` cross-check is a no-op — 0 rows in vanilla.creature_template have
  PETITIONER without TABARDDESIGNER (DB-verified). Showlist body carries the trailing
  required-signs u32 (33 bytes, prior F2 fix present); constants 5863/16161/1000/9 match.
- Spirit healer: SPIRITHEALER flag + 5 yd + dead gate (a living player is refused, ≡ the
  `isInvisibleForAlive` refusal); 50% health/power with rage zeroed (Player.cpp:4320-4326);
  25% durability including inventory (death__Player_Corpse#F3 fix in place at
  resurrect_ops.rs:400-ish); sickness 15007 gated on `Death.SicknessLevel` with the
  `(level − start + 1)` minute override under start+9 (Player.cpp:4344-4369, formula
  matches); corpse → bones; corpse-vs-ghost nearest-graveyard relocation with per-point
  area resolution (NPCHandler.cpp:416-451).
- Binder: INNKEEPER 0x80 (Unit.h:517), alive gate (= the handler's `IsAlive` check),
  Instanceable bail (npc__NPCHandler#F3 fix present, world.rs:66720-66724),
  SMSG_TRAINER_BUY_SUCCEEDED with spell 3286, gossip close.
- Battlemaster: entry → BG via vanilla.battlemaster_entry ≡ GetBattleMasterBG;
  SMSG_BATTLEFIELD_LIST byte layout (guid, u32 mapId, u8 0, u32 count) =
  BuildBattleGroundListPacket, pinned by `battlefield_list_pins_its_wire_layout`.
- npcflag module values verified against Unit.h:509-525 (all arms in this slice).

# Acknowledged divergences
- Innkeeper bind hand-rolls BINDPOINTUPDATE/PLAYERBOUND/TRAINER_BUY_SUCCEEDED instead of
  casting 3286 (no cast-visual) — acknowledged in the prior npc__NPCHandler report; packets
  match modulo F5.
- Manager singletons → map-task services, typed gtker messages for the layouts verified
  above, GUID → ObjectGuid, log-and-return → early-return: behavior-preserving idioms.
- GM `.bank` / `.stable` self-guid arms ride the command lane rather than
  `FindCommand`-gated self-guid opcodes — same access control, different seam.

# Deferred (tracked)
- Neutral goblin auction house (Gadgetzan 474 / Booty Bay 120 / Everlook 855 → house 7 +
  neutral pool/rates): UPSTREAM_SYNC.md:183 "neutral goblin house + quality/category
  search filters deferred". 33 auctioneer templates in the DB include the three neutral
  factions, so it is reachable — but it is the ledger's named deferral, not a finding.
- SMSG_SPIRIT_HEALER_CONFIRM: on COVERAGE_outbound_opcodes#F1's "genuinely still open" list.
- AreaSpiritHealer Query/Queue: bg__BattleGroundHandler#F9 (FIXED, out of this slice).

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md "NPC interactions" **Missing** note (":644 — services without
  subsystems — taxi, innkeeper bind, banker, petitions, tabards, battlegrounds, auctions,
  stables, spirit-healer resurrection … click closes the window with a debug log") is
  stale in the good direction: every one of those services is now implemented (this
  report audits them). The note should be rewritten to the *residual* gaps (F1-F7 here,
  neutral AH).
- pet_stable.rs:151-152/165 doc-comments assert "Client slot N maps to DB stable slot
  N − 1" for CMSG_STABLE_SWAP_PET — a wrong reading of the wire field inherited from the
  gtker `pet_slot` field name (see F1); the comment is the tag-trusted-over-header
  pattern the audit charter warns about.
- BURNDOWN rows re-verified at HEAD: DISPATCH_COVERAGE_OPCODES#F10 (tabard) FIXED —
  confirmed; #F23 (stable revive) FIXED — confirmed; entities__Player_save_load#F6
  (stable slots persisted) FIXED — confirmed; npc__NPCHandler#F3 (Instanceable) FIXED —
  confirmed.

# Out of scope
- Anticheat `ValidateGuildName` (PetitionsHandler.cpp:101-106) — Do-NOT-port.
- `sScriptDevAIMgr`/Eluna hooks in the gossip surface — Do-NOT-port / prior report.

# Coverage
- C++ symbols in slice: 16 (HandleTabardVendorActivate + SendTabardVendorActivate,
  HandleBankerActivate + SendShowBank + CheckBanker + HandleBuyBankSlot,
  HandleSpiritHealerActivate + SendSpiritResurrect, HandleBinderActivate + SendBindPoint,
  HandleListStabledPets + SendStablePet + SendStableResult + CheckStableMaster +
  HandleStablePet + HandleUnstablePet + HandleBuyStableSlot + HandleStableRevivePet +
  HandleStableSwapPet, HandleAuctionHello + SendAuctionHello, HandlePetitionShowList +
  SendPetitionShowList + HandlePetitionBuy, HandleBattlemasterHello + SendBattleGroundList,
  GetNPCIfCanInteractWith + CanInteractNow) — all located in the port via doc-comment
  provenance (`upstream: WorldSession::…`); none missing structurally.
- Delegated (gtker): MSG_LIST_STABLED_PETS_Server / StabledPet (layout verified vs C++),
  SMSG_STABLE_RESULT, SMSG_BUY_BANK_SLOT_RESULT, SMSG_SHOW_BANK,
  MSG_TABARDVENDOR_ACTIVATE, MSG_AUCTION_HELLO_Server, SMSG_BINDPOINTUPDATE,
  SMSG_PLAYERBOUND, SMSG_TRAINER_BUY_SUCCEEDED — enum/int values spot-checked against
  the C++ headers (StableResult, BuyBankSlotResult, AuctionHouse). Raw-lane artifacts:
  SMSG_PETITION_SHOWLIST (33-byte body incl. trailing u32 — present),
  SMSG_BATTLEFIELD_LIST (pinned by `battlefield_list_pins_its_wire_layout`).
  CMSG_STABLE_SWAP_PET's `pet_slot` field name is WRONG per the C++ (F1).
- Data oracles: BankBagSlotPrices.dbc (12 rows — F4), StableSlotPrices.dbc (2 rows),
  vanilla.creature_template npcflags queries (petitioner/tabard overlap, 33 auctioneers,
  neutral factions 120/474/855).
- Tests run: none (read-only audit); existing pins noted above.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): ea407fc0: petition_buy (async) asks the registry (WorldCommand::GuildNameTaken) then petition_buy_checked answers ERR_GUILD_NAME_EXISTS_S, ERR_GUILD_NAME_INVALID (new petition::is_valid_charter_name with StrictCharterNames, replacing length-only name_in_bounds whose tests were moved over), BUY_ERR_NOT_ENOUGHT_MONEY, CANT_CARRY_MORE / INVENTORY_FULL, in upstream order. Bot charter purchase uses the checked body directly. Red shown by mutation. Test: world-core world::petition_ops::charter_purchase_tests::a_refused_charter_sale_says_why (+ petition::tests::a_charter_name_is_one_script_with_digits_and_spaces_allowed).
