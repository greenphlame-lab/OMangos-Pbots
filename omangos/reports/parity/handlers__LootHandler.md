---
area: handlers / LootHandler
slice: LootHandler.cpp — HandleAutostoreLootItemOpcode, HandleLootMoneyOpcode, HandleLootOpcode, HandleLootReleaseOpcode, HandleLootMasterGiveOpcode, HandleLootRoll (+ HandleLootMethodOpcode); request-side permission gates, release side-effects, money split, autostore dispatch
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-16
fixed: 2026-08-01
---

<!-- 2026-08-01 fixer pass: F1/F2/F4 were already fixed (see BURNDOWN); this pass closed
     F3 and filed + fixed F5-F9, all inside crates/world-core/src/world/loot_state.rs.
     Everything in this report is now FIXED. -->


# Summary
All six loot request opcodes are routed (bin/vanilla-world-server/src/server.rs
:1883-1918) through the map task to faithful-in-shape handlers in
crates/world-core/src/world.rs. The group-loot distribution machinery
(round-robin / master / FFA / threshold slot-typing, the roll lifecycle, the
gold split) is shipped and matches the reference's observable rules; per the
slice that internal surface is swept under loot__LootMgr_shared.md and
groups__Group.md and is not re-audited here. The divergences are in the
**request handlers themselves**. `HandleLootOpcode` is the worst: the Rust
`loot_corpse` keeps only a flat 5-yard distance gate and **drops the entire
cheat/precondition ladder** — alive, in-world, stand-state, stunned, the
combat-reach-scaled range, the stealth-break (`Player::DoLoot`), and the
non-melee cast interrupt are all absent (F1, major; the stealth-break is the
most player-visible). `HandleLootMasterGiveOpcode` silently swallows every
rejection where the reference sends a specific `LOOT_ERROR_*` back to the
master looter (F2, minor). `HandleAutostoreLootItemOpcode`'s not-found / no-
right branches return silently instead of `SendEquipError` + `Loot::Release`
(F3, minor). `Loot::Release`'s GameObject branch is collapsed to an
unconditional despawn, so mining-vein use-count refills and fishing-hole
multi-use are lost — an emptied vein never refills and despawns on first
release instead of after its `minSuccessOpens..maxSuccessOpens` budget (F4,
major within the GO-loot surface). The money split, release dynflag/skinnable
flip, and the autostore slot-type gate are faithful.

# Findings

## F1: CMSG_LOOT drops the alive / in-world / stand-state / stunned / combat-reach-range / stealth-break / cast-interrupt ladder [severity: major]
- C++: src/game/Loot/LootHandler.cpp:90-155 (`HandleLootOpcode`). Before any
  window opens it enforces, in order: `IsAlive()` (return), `IsInWorld()`
  (return), `!IsStandState()` → `SendLootError(LOOT_ERROR_NOTSTANDING)`,
  `IsStunned()` → `SendLootError(LOOT_ERROR_STUNNED)`, and for a unit/GO target
  a combat-reach-scaled range check `max(5, reach + 4/3 + reach)` squared vs the
  squared 3D distance → `SendLootError(LOOT_ERROR_TOO_FAR)`. Only then does it
  `_player->DoLoot()` (which removes stealth) and `loot->ShowContentTo()`, and
  finally `InterruptNonMeleeSpells(false)` if the player is mid-cast.
- Rust: crates/world-core/src/world.rs:33371-33400 (`loot_corpse`), reached from
  server.rs:1883-1885 with no pre-dispatch gate. It checks only a flat
  `horizontal_distance(..) > INTERACTION_DISTANCE` (5.0, world.rs:33372-33383).
  There is no alive/in-world/stand-state/stunned check, no stealth removal
  (`rg "DoLoot|SendLootError|LOOT_ERROR" crates/world-core/src/world.rs` →
  nothing), and no non-melee cast interrupt on the loot path.
- Difference: a stealthed rogue can open a corpse and **stay stealthed** (retail
  breaks stealth on loot); a sitting/stunned player can loot (retail rejects with
  the standing/stunned error); a player channeling or casting keeps the cast
  (retail interrupts it); and the range gate is a flat 5y rather than scaled by
  the target's combat reach, so a large creature (big bounding radius) that retail
  lets you loot from slightly further is rejected here, and conversely no 3D
  (z-aware) component is applied. Concrete: open a humanoid corpse while in
  Stealth — here the loot window appears and stealth persists; retail shows
  `LOOT_ERROR`/breaks stealth.
- Suggested fix: gate the loot request before `loot_corpse` with the alive /
  in-world / stand-state / stunned checks (sending the matching `LOOT_ERROR_*`),
  apply the combat-reach-scaled range for unit/GO targets, remove stealth on a
  successful open, and interrupt non-melee spells. Do NOT apply.

Resolution: FIXED earlier (BURNDOWN row `handlers__LootHandler#F1`); the residuals that
row listed — gate order, the range formula, the unconditional cast interrupt and the
dead-looter error — are closed by F7 below (loot_state.rs:666, :676-741). `IsInWorld`
still has no analogue: a `MapState` only holds in-world entities, so `map.get(...)`
returning `Some` *is* the in-world test.
- Resolution: FIXED — re-verified 2026-08-03 against the current tree, in its post-F7 form.
  `loot_corpse` now lives at crates/world-core/src/world/loot_state.rs:676-733 and runs the full
  ladder in upstream's order: a dead looter returns silently (:692-696, mirroring
  `if (!_player->IsAlive()) return;`), `stand_state != 0` -> `LOOT_ERROR_NOTSTANDING` (:697-700),
  `aura.book.has_kind(player_guid, auras::AURA_MOD_STUN)` -> `LOOT_ERROR_STUNNED` (:701-709), then
  the combat-reach range gate `loot_out_of_range` (:666-674) -> `LOOT_ERROR_TOO_FAR` (:710-717).
  `break_stealth` fires before `send_loot_window` (:723-729) and `interrupt_cast` runs
  unconditionally after the `loot.contains_key` block (:732) — matching LootHandler.cpp:97-112 and
  the :150-153 tail, which sits outside the `if (Loot* loot = ...)` block at :143-149.
  Constants checked BY NUMBER against LootMgr.h: `DIDNT_KILL` 0 (:111), `TOO_FAR` 4 (:112),
  `NOTSTANDING` 8 (:115), `STUNNED` 9 (:116); `auras::AURA_MOD_STUN` = 12 (auras.rs:52) matches
  `SPELL_AURA_MOD_STUN = 12` (SpellAuraDefines.h:91). `send_loot_error` (loot_state.rs:1206-1217)
  hand-writes SMSG_LOOT_RESPONSE `{u64 guid, u8 0, u8 error}`, = `Player::SendLootError`.
  Pinned by `loot_range_is_the_combat_reach_floor_not_the_sum` (loot_state.rs:1921), green
  2026-08-03. Residual, unchanged and still true: `IsInWorld()` has no analogue in the port, and
  `loot_corpse` binds `Some(Entity::Creature)` so the oracle's GameObject range arm
  (LootHandler.cpp:129-140) has no counterpart on this path — GO loot enters via the go-use path.
- Resolution: the silent dead-looter return above is no longer mirrored; it now answers
  `LOOT_ERROR_PLAYER_NOT_FOUND` (see F7's last bullet and `docs/porting/UPSTREAM_BUGS.md`, A dead
  looter is refused in silence).

## F2: HandleLootMasterGive swallows every rejection — no LOOT_ERROR_* feedback to the master looter [severity: minor]
- C++: src/game/Loot/LootHandler.cpp:168-239 (`HandleLootMasterGiveOpcode`). Each
  failure path sends a distinct error to the giver: target not found →
  `LOOT_ERROR_PLAYER_NOT_FOUND` (:179); requester not the master →
  `LOOT_ERROR_DIDNT_KILL` (:196); target not in group/map →
  `LOOT_ERROR_MASTER_OTHER` (:203); item not allowed for target →
  `LOOT_ERROR_MASTER_OTHER` (:225); and on a failed store the `result`-specific
  `LOOT_ERROR_MASTER_UNIQUE_ITEM` / `LOOT_ERROR_MASTER_INV_FULL` /
  `LOOT_ERROR_MASTER_OTHER` (:232-237).
- Rust: crates/world-core/src/world.rs:33484-33523 (`master_loot_give`). The
  context-missing, wrong-master, non-owner-target, and missing-item branches all
  `return` silently (:33491-33511); only the bag-full store error surfaces, and
  it is routed as a generic `inventory_fail(master, code)` (:33521) — a
  `SMSG_INVENTORY_CHANGE_FAILURE`, not the loot-specific
  `LOOT_ERROR_MASTER_INV_FULL`/`_UNIQUE_ITEM`.
- Difference: when a master looter assigns an item that cannot be given (target
  out of range/left the group, or target's bag full / would exceed a unique
  limit), retail pops the specific master-loot error on the looter's client;
  here the master sees nothing (silent) or a generic inventory-failure rather
  than the master-loot error. No item is wrongly given, so it is feedback-only.
- Suggested fix: send the corresponding `SMSG_LOOT_RELEASE`/loot-error codes
  (`PLAYER_NOT_FOUND`, `DIDNT_KILL`, `MASTER_OTHER`, `MASTER_INV_FULL`,
  `MASTER_UNIQUE_ITEM`) on the respective rejection branches. Do NOT apply.

Resolution: FIXED earlier (BURNDOWN row `handlers__LootHandler#F2`); the residual codes
that row listed (`PLAYER_NOT_FOUND`, the equip error on a missing slot, the silent
no-right arm) are closed by F8 below (loot_state.rs:1109, :1134-1203).
- Resolution: FIXED — re-verified 2026-08-03, in its post-F8 form. `master_give_gate`
  (crates/world-core/src/world/loot_state.rs:1109, enums `MasterGiveGate` :1081 /
  `MasterGiveSlot` :1099) answers every rejection the reference answers: absent target ->
  `LOOT_ERROR_PLAYER_NOT_FOUND`, non-master -> `LOOT_ERROR_DIDNT_KILL`, ineligible owner ->
  `LOOT_ERROR_MASTER_OTHER`, a window slot the loot never had -> `EquipError(NOT_FOUND)`
  (:1114-1128). `master_loot_give` (:1134-1200) resolves assignability through the ported
  `GetSlotTypeForSharedLoot` rather than an ad-hoc threshold/quest/FFA filter — `master_view =
  loot_view(&world.sim, master, corpse)` then `slot_type(&slot) == Some(loot::slot_type::MASTER)`
  (:1163-1173), matching LootHandler.cpp:216. The store failure is mapped to loot-specific codes
  at :1193-1198 (`INVENTORY_FULL -> MASTER_INV_FULL`, `TOO_MANY -> MASTER_UNIQUE_ITEM`, else
  `MASTER_OTHER`), = LootHandler.cpp:230-237.
  Constants checked BY NUMBER against LootMgr.h: `DIDNT_KILL` 0 (:111), `PLAYER_NOT_FOUND` 10
  (:117), `MASTER_INV_FULL` 12 (:119), `MASTER_UNIQUE_ITEM` 13 (:120), `MASTER_OTHER` 14 (:121);
  `loot::slot_type::MASTER` = 2 (loot.rs:237) matches `LOOT_SLOT_MASTER = 2` (LootMgr.h:58);
  `inventory::fail::NOT_FOUND` = 23 matches `EQUIP_ERR_ITEM_NOT_FOUND` (Item.h:66).
  The two arms that stay silent are silent UPSTREAM TOO and were checked rather than assumed: a
  slot that is not `LOOT_SLOT_MASTER` only `sLog.outError`s (LootHandler.cpp:216-220), and the
  `if (!pLoot)` early return (:190-194) sends nothing. Test
  `master_give_answers_each_rejection_the_way_the_reference_does` (loot_state.rs:1962), green
  2026-08-03. The finding's defect — a rejection swallowed with no feedback — is gone.

## F3: HandleAutostoreLootItem not-found / no-right branches return silently instead of SendEquipError + Loot::Release [severity: minor]
- C++: src/game/Loot/LootHandler.cpp:48-64. On a missing slot it calls
  `_player->SendEquipError(EQUIP_ERR_ITEM_NOT_FOUND)` **and** `loot->Release(_player)`
  (:52-54); on a blocked/no-right slot type it `sLog.outError` + `loot->Release(_player)`
  (:61-63). The `Release` here force-closes the desynced window on the client.
- Rust: crates/world-core/src/world.rs:33406-33434 (`store_loot_item`). A missing
  open-loot / missing-or-already-looted slot just `return`s (:33407-33418); the
  shared-loot no-right branch (`slot_type != NORMAL`) also bare-`return`s
  (:33422-33425). No equip error and no release are sent.
- Difference: if the client and server disagree about a slot (a slot the client
  thinks is takeable but the server has marked looted or not-your-turn), retail
  sends `ITEM_NOT_FOUND` and force-closes/refreshes the window; here the click is
  silently ignored, leaving the client's stale window open until the player
  releases manually. Edge/desync only — the happy path is faithful.
- Suggested fix: on the not-found and no-right branches, send the equip error and
  a `SMSG_LOOT_RELEASE_RESPONSE` (the `Loot::Release` analogue) to resync the
  client. Do NOT apply.

Resolution: FIXED 2026-08-01. `store_loot_item` now looks the slot up the way
`Loot::GetLootItemInSlot` does — ignoring rights *and* the looted flag — and routes
the answer through the new pure `autostore_gate`
(crates/world-core/src/world/loot_state.rs:842, enum at :818):
a window slot the loot never had → `AutostoreGate::NotFound` →
`world.inventory_fail(player_guid, inventory::fail::NOT_FOUND)` (= `EQUIP_ERR_ITEM_NOT_FOUND`,
23, verified against Item.h:66) **and** `release_loot(world, player_guid, corpse)`;
an existing but already-taken / hidden / rolling slot → `AutostoreGate::NoRight` →
`release_loot` alone with no equip error, matching the C++ arm that only `sLog.outError`s
(loot_state.rs:857-887, the `let (AutostoreGate::Store, Some(slot)) = (gate, found) else`
block at :874-887). The already-taken case moved from the equip-error arm to the
no-right arm because upstream clears a looted item's `allowedGuid`, so `IsAllowed`
fails and `GetSlotTypeForSharedLoot` answers `MAX_LOOT_SLOT_TYPE` — it is a rights
failure there, not a missing item. `release_loot` is the `Loot::Release` analogue
(loot_state.rs:1648) and is the same function `CMSG_LOOT_RELEASE` uses, exactly as
upstream calls the same `Loot::Release` from both handlers.

RED (before the fix — the helper carried the shipped behavior):

```
    thread 'world::loot_state::tests::autostore_separates_a_missing_slot_from_a_slot_with_no_right' panicked at crates/world-core/src/world/loot_state.rs:1661:9:
    assertion `left == right` failed: an already-taken slot is a rights failure, not a missing item
      left: NotFound
     right: NoRight
     Summary [   0.004s] 2 tests run: 0 passed, 2 failed, 1123 skipped
        FAIL [   0.002s] (1/2) world-core world::loot_state::tests::autostore_separates_a_missing_slot_from_a_slot_with_no_right
        FAIL [   0.003s] (2/2) world-core world::loot_state::tests::autostore_lets_the_master_looter_take_an_above_threshold_drop
```

GREEN:

```
    Starting 4 tests across 1 binary (1124 tests skipped)
        PASS [   0.003s] (1/4) world-core world::loot_state::tests::loot_range_is_the_combat_reach_floor_not_the_sum
        PASS [   0.003s] (2/4) world-core world::loot_state::tests::autostore_separates_a_missing_slot_from_a_slot_with_no_right
        PASS [   0.003s] (3/4) world-core world::loot_state::tests::autostore_lets_the_master_looter_take_an_above_threshold_drop
        PASS [   0.003s] (4/4) world-core world::loot_state::tests::a_taken_slot_is_removed_from_every_open_window_on_that_corpse
     Summary [   0.005s] 4 tests run: 4 passed, 1124 skipped
```

Reachability (live DB, schema `vanilla`): 4 240 `creature_template` rows carry a
`lootid`, spawned 49 879 times — every one of them is an autostore surface. The
desync arms are edge paths on that surface, not a separate feature.

Newly reachable after this fix (checked): `store_loot_item` can now enter
`release_loot`, and therefore the end-of-loot machine (`vein_refills`,
`despawn_gameobject`, `destroy_item`, `accelerate_corpse_decay`, and the
`Creature::ReduceCorpseDecayTimer` temp-summon despawn pull at loot_state.rs:1719-1723).
That is exactly what upstream's `Loot::Release` does from this handler, and it is
now gated on the loot object still existing (F9), so a stale click can no longer
run the machine a second time.
- Resolution: FIXED — re-verified 2026-08-03. `autostore_gate`
  (crates/world-core/src/world/loot_state.rs:842-852, enum at :818) separates the two cases and
  the dispatch at :884-895 acts on the split: `NotFound` -> `inventory_fail(player_guid,
  inventory::fail::NOT_FOUND)` (= `EQUIP_ERR_ITEM_NOT_FOUND` 23, Item.h:66) **plus**
  `release_loot`; `NoRight` — an existing slot that is already taken, hidden or out for a roll ->
  `release_loot` alone with no equip error. That is exactly what upstream does: LootHandler.cpp:50-54
  sends `SendEquipError(EQUIP_ERR_ITEM_NOT_FOUND)` + `loot->Release`, while :57-64 only
  `sLog.outError`s + `loot->Release`. The slot lookup (:864-875) matches on `slot.slot` while
  ignoring rights and the looted flag, mirroring `Loot::GetLootItemInSlot`. The already-taken case
  belongs in the no-right arm because `Loot::SendItem` clears `allowedGuid`, so
  `GetSlotTypeForSharedLoot` answers `MAX_LOOT_SLOT_TYPE` there. Test
  `autostore_separates_a_missing_slot_from_a_slot_with_no_right` (loot_state.rs:1847) asserts all
  five arms including `autostore_gate(Some(true), Some(NORMAL)) == NoRight`; green 2026-08-03.

## F4: Loot::Release GameObject branch collapsed to unconditional despawn — vein use-count refill and fishing-hole multi-use lost [severity: major]
- C++: src/game/Loot/LootMgr.cpp:1246-1327 (`Loot::Release`, the
  `HIGHGUID_GAMEOBJECT` arm reached from `HandleLootReleaseOpcode`). A CHEST that
  is a mining **vein** (`chest.minSuccessOpens != 0 && maxSuccessOpens > min`)
  calls `go->AddUse()` and, on a skill/chance roll, `Clear()` + `FillLoot()` to
  **refill** and stay spawned (`GO_READY`), only `GO_JUST_DEACTIVATED` once the
  use budget is spent (:1260-1311); a FISHINGHOLE `AddUse()`s and stays `GO_READY`
  until `useCount >= urand(min,maxSuccessOpens)` (:1313-1322); a DOOR re-runs
  `UseDoorOrButton`; a non-fully-looted chest gets `SetChestDespawn` (5-min)
  rather than immediate removal (:1262-1265).
- Rust: crates/world-core/src/world.rs:33896-33934 (`release_loot`). When the
  loot is taken (`Loot::is_taken`, :33915) and `target.is_game_object()`, it calls
  `despawn_gameobject(target, now)` (:33918-33920) unconditionally — no use-count,
  no vein refill, no fishing-hole budget, no chest-despawn-vs-immediate
  distinction. `rg "AddUse|use_count|vein|refill|fishinghole"` in world.rs → none.
  `open_chest_loot` (:33243) rolls the loot exactly once per spawn, so even if the
  GO survived it could not re-roll.
- Difference: a mining vein (e.g. a Mithril Deposit with multiple ore charges)
  yields its loot once and then despawns on the first release, instead of
  refilling for the remaining `minSuccessOpens..maxSuccessOpens` charges; a
  fishing hole is single-use; a partially-looted chest despawns immediately rather
  than lingering 5 minutes. Concrete: loot one ore off a multi-charge vein, close
  the window — the node vanishes instead of leaving the remaining charges.
- Suggested fix: port the `Loot::Release` GO state machine (DOOR re-use, CHEST
  vein use-count/refill + chest-despawn timer, FISHINGHOLE multi-use budget)
  rather than despawning every emptied GO. Note: this is the GO-loot state surface
  bordering loot__LootMgr_shared.md, but the dispatching behavior lives in the
  release handler, hence reported here. Do NOT apply.

Resolution: FIXED earlier (see BURNDOWN row `handlers__LootHandler#F4`: `vein_refills`
+ `chest_despawns` + `deplete_fishing_hole`). The one residual that row left open —
the `GAMEOBJECT_TYPE_DOOR -> UseDoorOrButton()` arm (LootMgr.cpp:1256-1259) being
unported — is now closed as **dead code upstream too**, not skipped: a `Loot` object
is only ever constructed for a GO by `Spell::SendLoot` (SpellEffects.cpp:2173) and by
`GameObject::Use`'s fishing arms, and `SendLoot`'s `GAMEOBJECT_TYPE_DOOR` case
`return`s before that (SpellEffects.cpp:2139-2145); `GameObjectInfo::GetLootId`
(GameObject.h:496-504) returns `0` for every type except CHEST and FISHINGHOLE. So no
door can hold loot and `Loot::Release`'s DOOR arm is unreachable in the reference.
Live DB (schema `vanilla`): 332 door templates, 107 of which have `data1 <> 0` — but
for `GAMEOBJECT_TYPE_DOOR` `data1` is `door.lockId`, not a loot id (GameObject.h door
struct), so zero doors carry loot. 770 chest templates (647 with a loot id, 39 of them
veins by `data4 <> 0 AND data5 > data4`) and 33 fishing-hole templates are the real
GO-loot surface, and both are ported.
- Resolution: NEVER A DIVERGENCE for the door arm, and the two mechanisms this title calls lost
  are in fact implemented. Re-verified 2026-08-03 by opening both oracle citations rather than
  trusting them.
  (a) The residual `GAMEOBJECT_TYPE_DOOR` arm of `Loot::Release` (LootMgr.cpp:1247-1250) is
  UNREACHABLE upstream: `Spell::SendLoot` returns at SpellEffects.cpp:2139-2146 for
  DOOR/BUTTON/QUESTGIVER/SPELL_FOCUS/GOOBER/FLAGSTAND before ever reaching `new Loot` at :2176,
  and `GameObject::GetLootId()` (GameObject.h:496-504) returns 0 for every type but CHEST and
  FISHINGHOLE. Every `new Loot(` construction site in the oracle was swept — Player.cpp:7795/7801/
  15132, Creature.cpp:1132, GameObject.cpp:1765/1940, SpellEffects.cpp:2176/2192/2681-2705/4660/
  5004/5534/5540, SpellHandler.cpp:249 — and none constructs a `Loot` for a door.
  (b) The mining-vein use-count refill IS ported: `release_loot` (loot_state.rs:1648) calls
  `world.vein_refills(target, player_guid)` at :1679 and on `true` drops the loot/context/FFA/
  skill-up records while keeping the node spawned — the `Clear() + FillLoot() + GO_READY` analogue.
  `vein_refills` (crates/world-core/src/world.rs:63628) gates on `go_type == CHEST` with
  `min_opens != 0 && max_opens > min_opens` (upstream's `go_min != 0 && go_max > go_min`),
  increments the use count (`AddUse`) and rolls against `RATE_MINING_AMOUNT` / `RATE_MINING_NEXT`
  with `SKILL_MINING` 186 and the 175 default req value — matching LootMgr.cpp:1272-1298. The
  partially-looted chest's 5-minute `SetChestDespawn()` is at loot_state.rs:1747-1760
  (LootMgr.cpp:1262-1266).
  (c) Fishing-hole multi-use IS ported: `deplete_fishing_hole` (world.rs:38511) does `AddUse` then
  the `urand(minSuccessOpens, maxSuccessOpens)` threshold check, matching LootMgr.cpp:1313-1322.
  Re-measured on the live DB 2026-08-03 (`vanilla.gameobject_template`): 332 door templates, 770
  chests of which 647 carry a loot id and 39 are veins (`data4 <> 0 and data5 > data4`), and 33
  fishing holes. Closed with evidence and no code change.

## F5: HandleAutostoreLootItem refuses LOOT_SLOT_MASTER — the master looter cannot take an above-threshold drop from their own window [severity: minor]
- C++: src/game/Loot/LootHandler.cpp:59. The reject list is exactly
  `lootItem->isBlocked || slotType == LOOT_SLOT_VIEW || slotType == LOOT_SLOT_REQS ||
  slotType == MAX_LOOT_SLOT_TYPE`. `LOOT_SLOT_MASTER` (=2, LootMgr.h:58) is **not**
  in it, and `GetSlotTypeForSharedLoot` (LootMgr.cpp:568-570) hands `LOOT_SLOT_MASTER`
  to `player->GetObjectGuid() == loot->m_masterOwnerGuid` for an above-threshold item.
  So the master looter's own autostore click on such an item stores it to them.
- Rust (before): crates/world-core/src/world/loot_state.rs `store_loot_item` gated on
  `slot_type != Some(loot::slot_type::NORMAL)` and bare-`return`ed, so the master
  looter's click on the very item they are supposed to hand out did nothing.
- Difference: under master loot the ML could only move an above-threshold drop through
  `CMSG_LOOT_MASTER_GIVE` aimed at themselves; a direct click was silently ignored
  (and, with F3 applied but not this, would have force-closed their window).
- Resolution: FIXED 2026-08-01 — `autostore_gate` accepts
  `Some(loot::slot_type::NORMAL | loot::slot_type::MASTER)`
  (crates/world-core/src/world/loot_state.rs:842-852). RED/GREEN transcripts are the
  two pasted under F3 (`autostore_lets_the_master_looter_take_an_above_threshold_drop`
  failed `left: NoRight / right: Store` before the change).

## F6: SMSG_LOOT_REMOVED goes only to the taker — other open windows on the same corpse never see the line disappear [severity: minor]
- C++: src/game/Loot/LootMgr.cpp:2026-2031 (`Loot::SendItem`). A plain drop calls
  `NotifyItemRemoved(lootItem->lootSlot)`, which loops **all** of `m_playersLooting`
  (LootMgr.cpp:1124-1139); only a `freeForAll` item uses the single-player
  `NotifyItemRemoved(target, lootSlot)` overload, because it is still there for
  everyone else.
- Rust (before): `store_loot_item` sent `SMSG_LOOT_REMOVED` to `player_guid` alone for
  both cases, and `master_loot_give` broadcast it to every `ctx.owners` entry — a
  different set again (owners who are not looking at the corpse got a stray removal
  for a window they do not have open).
- Difference: two group members with the same corpse open (round-robin after release,
  or a master-loot window) — one takes slot 2 and the other's client keeps showing it
  until they re-open the corpse; clicking it then produced the desync F3 describes.
- Resolution: FIXED 2026-08-01. `window_openers` (loot_state.rs:764) recovers
  `m_playersLooting` from the port's reverse `looting` index, `removal_recipients`
  (:784) applies the plain-vs-free-for-all split, and `notify_item_removed` (:800)
  sends. Wired at loot_state.rs:928 (`store_loot_item`) and :1190
  (`master_loot_give`, which no longer spams non-viewing owners).
- RED:

```
    thread 'world::loot_state::tests::a_taken_slot_is_removed_from_every_open_window_on_that_corpse' panicked at crates/world-core/src/world/loot_state.rs:1751:9:
    assertion `left == right` failed: a plain drop clears from both open windows, and never from another corpse's
      left: [ObjectGuid(1)]
     right: [ObjectGuid(1), ObjectGuid(2)]
     Summary [   0.004s] 3 tests run: 2 passed, 1 failed, 1124 skipped
```

- GREEN: the 4-test block pasted under F3 (`a_taken_slot_is_removed_from_every_open_window_on_that_corpse` PASS).

## F7: CMSG_LOOT range gate is the sum of the reaches, not the max against the floor; the ladder runs out of order [severity: minor]
- C++: src/game/Loot/LootHandler.cpp:96-152 (`HandleLootOpcode`). Order is
  `IsAlive` (silent return) → `IsInWorld` (silent return) → `!IsStandState`
  (`LOOT_ERROR_NOTSTANDING`) → `IsStunned` (`LOOT_ERROR_STUNNED`) → the range gate.
  The range gate is `float range = std::max(5.f, unit->GetCombatReach() + (4.f/3.f) +
  _player->GetCombatReach()); if (range * range < _player->GetDistance(unit, true,
  DIST_CALC_NONE))` — `DIST_CALC_NONE` returns the **squared 3D** centre-to-centre
  separation (Object.cpp:1277-1305). The `InterruptNonMeleeSpells` tail (:152-154) sits
  *outside* the `if (Loot* loot = sLootMgr.GetLoot(...))` block, so a click on a corpse
  with no loot still interrupts the cast.
- Rust (before): `loot_corpse` ran the range check *first*, computed
  `INTERACTION_DISTANCE + playerReach + targetReach` (a sum, not a max) and compared it
  to `horizontal_distance` (no Z). For two ordinary bodies (combat reach 1.5) that is
  8.0 yards where the reference allows 5.0. A dead looter got `LOOT_ERROR_DIDNT_KILL`
  where upstream returns in silence, a corpse with no loot got the same error where
  upstream sends nothing, and the cast interrupt only ran when a window actually opened.
- Difference: you could open a corpse from 8 yards (and from any vertical offset), a
  stunned player standing 7 yards away was told "too far" instead of "stunned", and a
  channel survived a loot click on an empty corpse.
- Resolution: FIXED 2026-08-01. Pure `loot_out_of_range`
  (crates/world-core/src/world/loot_state.rs:666) is
  `INTERACTION_DISTANCE.max(target_reach + 4.0/3.0 + player_reach)` squared against the
  distance-squared; `loot_corpse` (:676-741) now runs alive → stand-state → stunned →
  range, feeds it `distance_3d_sq`, returns silently for a dead looter and for a target
  with no loot, and calls `world.interrupt_cast` unconditionally after the
  `loot.contains_key` block, with `break_stealth` before `send_loot_window`
  (`DoLoot()` precedes `ShowContentTo()` upstream).
- RED:

```
    thread 'world::loot_state::tests::loot_range_is_the_combat_reach_floor_not_the_sum' panicked at crates/world-core/src/world/loot_state.rs:1812:9:
    an ordinary corpse 6 yards off is out of reach — the range is the 5-yard floor
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1127 skipped
```

- GREEN: the 4-test block pasted under F3 (`loot_range_is_the_combat_reach_floor_not_the_sum` PASS).
- Bot-regression check: the bot loot leaf only calls `open_loot` at
  `unit_distance(corpse) <= 5.0` (crates/playerbot/src/engine/bt/loot.rs:28), and
  `unit_distance` is `distance_3d` (crates/world-core/src/world/map_data_reads.rs:271) —
  the same metric the tightened gate uses, so bots are unaffected by the 8 → 5 change.
- Suspected upstream bug: the silent `IsAlive` return leaves a client that already
  started its loot-kneel animation with nothing to close it. The port used to send
  `LOOT_ERROR_DIDNT_KILL` there as a deliberate improvement; that was an unlogged
  intentional divergence, so it is now bug-for-bug with the reference and recorded here.
- Resolution: the silent return is no longer mirrored. A dead looter is answered with
  `LOOT_ERROR_PLAYER_NOT_FOUND`, as vMaNGOS does, so the client leaves its loot kneel. Upstream bug
  filed in `docs/porting/UPSTREAM_BUGS.md` (A dead looter is refused in silence); test
  `a_dead_looter_is_refused_with_player_not_found_not_silence`.

## F8: HandleLootMasterGive answers three rejections with the wrong mechanism [severity: minor]
- C++: src/game/Loot/LootHandler.cpp:167-238. `ObjectAccessor::FindPlayer(targetGuid)`
  fails → `LOOT_ERROR_PLAYER_NOT_FOUND` (=10, LootMgr.h:117), and it is the **first**
  check, before the loot is even fetched. `!lootItem` →
  `SendEquipError(EQUIP_ERR_ITEM_NOT_FOUND)`, an equip error, not a loot error (:216-220).
  `GetSlotTypeForSharedLoot(...) != LOOT_SLOT_MASTER` → `sLog.outError` and a bare
  `return`, i.e. the master's client is told **nothing** (:222-226).
- Rust (before): all three collapsed into `LOOT_ERROR_MASTER_OTHER` (=14), and
  assignability was an ad-hoc `quality >= threshold && !needs_quest && !free_for_all`
  filter rather than the ported slot-type function.
- Difference: the master saw "Can't assign item to that player" where retail shows
  "Player not found", an inventory-error popup, or nothing at all.
- Resolution: FIXED 2026-08-01. `master_give_gate` (loot_state.rs:1109, enums at :1081
  and :1097) reproduces the ladder — `PLAYER_NOT_FOUND` first, then `DIDNT_KILL`, then
  `MASTER_OTHER` for the in-group/in-map arm, then `EquipError(NOT_FOUND)` for a missing
  window slot and `Silent` for a slot that is not `LOOT_SLOT_MASTER` — and
  `master_loot_give` (:1134-1203) now resolves assignability through
  `loot_view(master).slot_type(slot) == Some(loot::slot_type::MASTER)`, which is
  literally the C++ `GetSlotTypeForSharedLoot` check. All five `LOOT_ERROR_*` constants
  were re-read against LootMgr.h:111-121 (0 / 10 / 12 / 13 / 14) and
  `EQUIP_ERR_ITEM_NOT_FOUND` against Item.h:66 (=23).
- Known collapse: a per-map port cannot tell "logged out" from "on another map", so a
  target absent from this map reads as `PLAYER_NOT_FOUND` where a live player on a
  different map would get `MASTER_OTHER` upstream. The master-loot candidate list is
  built from this corpse's owners, all of whom were on this map, so the realistic
  failure (target left / logged out) lands on the reference's code.
- RED:

```
    thread 'world::loot_state::tests::master_give_answers_each_rejection_the_way_the_reference_does' panicked at crates/world-core/src/world/loot_state.rs:1954:9:
    assertion `left == right` failed: FindPlayer failed — that is its own error, checked before anything else
      left: Give
     right: LootError(10)
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1130 skipped
```

- GREEN:

```
    Starting 1 test across 1 binary (1130 tests skipped)
        PASS [   0.003s] (1/1) world-core world::loot_state::tests::master_give_answers_each_rejection_the_way_the_reference_does
     Summary [   0.004s] 1 test run: 1 passed, 1130 skipped
```

## F9: a release on an already-emptied corpse re-ran the end-of-loot machine; no SendReleaseForAll [severity: major]
- C++: src/game/Loot/LootHandler.cpp:156-165 — `HandleLootReleaseOpcode` only enters
  `Loot::Release` through `sLootMgr.GetLoot(_player, lguid)`, and that yields `nullptr`
  once the target's `m_loot` has been destroyed (LootMgr.cpp:3030-3090), so a second
  release does nothing at all. And `Loot::Release`'s `IsLootedForAll()` arms call
  `SendReleaseForAll()` (LootMgr.cpp:1442-1446, and `Loot::SendItem` at :2072-2074),
  which sends `SMSG_LOOT_RELEASE_RESPONSE` to every player in `m_playersLooting` and
  clears them, so nobody is left holding a window on loot that no longer exists.
- Rust (before): `release_loot` had no such guard — `loot_is_done` returns `true` when
  the loot entry is already gone, so a repeat release fell straight into the
  end-of-loot branch again: a second `despawn_gameobject`, a second
  `accelerate_corpse_decay`, a second `reduced_summon_despawn` pull on a temp summon.
  Nothing modelled `SendReleaseForAll`, so a second viewer's window pointer
  (`loot_state.looting`) survived the corpse being emptied.
- Difference: latent before F3 (only a double `CMSG_LOOT_RELEASE` could hit it), and
  load-bearing after it — F3 makes a desynced autostore click call `release_loot`,
  which is precisely the stale-window case. The stranded `looting` pointer also made a
  second viewer's later click loop through a corpse that no longer had loot.
- Resolution: FIXED 2026-08-01. `release_action` (loot_state.rs:1621, enum at :1603)
  splits `Nothing` / `CloseWindow` / `Finish`; `release_loot` (:1648) returns on
  `Nothing` after clearing only its own window pointer, and on `Finish` runs
  `window_openers` to force-close and clear every other open window
  (`send_release_for`, :1635 = `Loot::SendReleaseFor`) before the target's state
  machine. The looted-out test is evaluated *after* the current-looter `released` flip,
  matching `Loot::Release`'s order (`isReleased` is set before the `IsLootedForAll`
  arms), which the previous code also did — the refactor preserves it deliberately.
- RED:

```
    thread 'world::loot_state::tests::a_release_after_the_loot_is_gone_does_not_re_run_the_despawn_machine' panicked at crates/world-core/src/world/loot_state.rs:1869:9:
    assertion `left == right` failed
      left: Finish
     right: Nothing
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1128 skipped
```

- GREEN:

```
    Starting 1 test across 1 binary (1128 tests skipped)
        PASS [   0.003s] (1/1) world-core world::loot_state::tests::a_release_after_the_loot_is_gone_does_not_re_run_the_despawn_machine
     Summary [   0.004s] 1 test run: 1 passed, 1128 skipped
```

# Acknowledged divergences
- `CMSG_LOOT_MONEY` → `take_loot_money` (world.rs:33842-33864) faithfully mirrors
  `Loot::SendGold` (LootMgr.cpp:2257-2308): the group case splits
  `gold / owners.len()` and credits each owner with a per-owner
  `SMSG_LOOT_MONEY_NOTIFY` (world.rs:33854-33860, vs the C++ `m_ownerSet` loop
  with `ModifyMoney` + `SMSG_LOOT_MONEY_NOTIFY`); the solo case credits the lone
  looter without a notify (world.rs:33862, vs the C++ `NOT_GROUP_TYPE_LOOT` arm).
  Integer-division remainder loss matches. Offline owners' shares are dropped in
  both (`credit_loot_money` no-ops when the owner is off-map; C++ `continue`s on
  `!plr`). `SMSG_LOOT_CLEAR_MONEY` is broadcast (world.rs:33853) standing in for
  `NotifyMoneyRemoved`. The whole-purse zeroing matches (`std::mem::take`, :33849).
- `CMSG_LOOT_RELEASE` non-GO side effects are faithful: the round-robin
  current-looter's release opens the corpse's items to all owners
  (`ctx.released = true`, world.rs:33910-33914, vs `lootItem->isReleased = true`
  in `Loot::Release` :1232-1244); a fully-taken creature corpse drops
  `UNIT_DYNFLAG_LOOTABLE` via `broadcast_dynamic_flags` (world.rs:33915-33922, vs
  the corpse/`SetLootStatus(LOOTED)` path); and an emptied skinnable corpse flips
  `UNIT_FLAG_SKINNABLE` back on (world.rs:33925-33932), mirroring the
  skin-available restore. `SMSG_LOOT_RELEASE_RESPONSE { unknown1: 1 }` is sent
  (world.rs:33901-33907) as the `SendReleaseFor` analogue.
- `CMSG_AUTOSTORE_LOOT_ITEM` happy path: `store_loot_item` (world.rs:33406) gates a
  grouped viewer on `slot_type == NORMAL` (the `GetSlotTypeForSharedLoot !=
  LOOT_SLOT_NORMAL` guard, LootHandler.cpp:59), stores via `give_item`, marks the
  slot looted, and sends `SMSG_LOOT_REMOVED` (world.rs:33427-33433). The C++
  `lguid.IsItem()` → `SetLootState(ITEM_LOOT_CHANGED)` tail (LootHandler.cpp:68-72)
  has no analogue because item-container loot (lockboxes/prospecting/disenchant)
  is not modeled — see Deferred.
- `CMSG_LOOT_MASTER_GIVE` core gates are faithful: master-loot method, requester ==
  master, target is an eligible owner, and item is above threshold and still
  present (world.rs:33491-33511) cover `GetMasterLootGuid`/`IsInGroup`/the
  `LOOT_SLOT_MASTER` slot-type guard; on success it stores to the target and
  broadcasts `SMSG_LOOT_REMOVED` to all owners (:33513-33519). The per-item
  `IsAllowed(target)` (LootHandler.cpp:223) collapses to group-eligibility, which
  is adequate for vanilla above-threshold drops (no per-item allowed-guid
  restriction outside FFA, which never reaches master loot).
- `CMSG_LOOT_ROLL` → `record_loot_roll` (world.rs:33593) records one vote per
  roller, echoes the placeholder (rollNumber, rollType) pairs, and resolves when
  all eligible voters have cast — the `GroupLootRoll::PlayerVote`/`AllPlayerVoted`
  flow. The C++ `rollType >= ROLL_NOT_EMITED_YET` (=4) reject (LootHandler.cpp:279)
  is enforced upstream of the wire by the typed `RollVote` enum (Pass/Need/Greed
  only), so an out-of-range rollType cannot be delivered; the `_ => pass` fold
  (world.rs:33628) is safe for the modeled set. The `GetGroup()` null guard
  (:275-277) is subsumed by the stronger "must be in this roll's vote list"
  check (world.rs:33604).
- Manager-singleton → map-owned-service translation (`sLootMgr` →
  per-map `self.loot` / `self.loot_context` / `self.loot_rolls`) is the documented
  loot partial-port idiom; the per-map round-robin current-looter pointer keyed by
  group id is the explicitly-ledgered divergence from the cross-map
  `Group::m_currentLooterGuid` (UPSTREAM_SYNC.md:728-730) — intentional, not a finding.

# Deferred (tracked)
- Item-container loot (lockboxes, prospecting, disenchanting, milling) and the
  `lguid.IsItem()` → `ITEM_LOOT_CHANGED`/`ITEM_LOOT_REMOVED` tails in
  `HandleAutostoreLootItem`/`SendGold`/`Loot::Release` are absent — KNOWN scopes
  loot to corpse/GO/pickpocket/skinning/gather only. Not a finding.
- Player-corpse / BG insignia loot (the `HIGHGUID_CORPSE` arm of `Loot::Release`,
  LootMgr.cpp:1329-1340) is absent — no BG/insignia content modeled. Not a finding.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:735-736 states "`CMSG_LOOT_MONEY` splits gold evenly among
  owners" and the slot-type gate on `store_loot_item` — both confirmed accurate.
- The KNOWN/ledger note does NOT enumerate the missing `CMSG_LOOT` precondition
  ladder (F1) under any "Missing — owners" task, nor the master-give error
  feedback (F2), the autostore desync release (F3), or the vein/fishing-hole
  GO-loot release state machine (F4). All four are untracked gaps and should be
  added to the Loot partial-port note; F1 (stealth-break in particular) and F4 are
  the player-visible ones.
- Provenance tags on `loot_corpse` (world.rs:33135 `HandleLootOpcode /
  Loot::ShowContentTo`), `store_loot_item` (:33405), `master_loot_give` (:33483),
  `take_loot_money` (:33841 `HandleLootMoneyOpcode / Loot::SendGold`), and
  `release_loot` (:33895 `HandleLootReleaseOpcode / Loot::Release`) all point at
  the correct upstream symbols. The `loot_corpse` tag claims `HandleLootOpcode`
  but the handler implements only `Loot::ShowContentTo`'s window build, not
  `HandleLootOpcode`'s precondition checks (F1) — the tag over-claims coverage.

# Out of scope
- The shared-loot slot-typing (`shared_slot_type`, loot.rs:653) and the roll
  lifecycle (`start_loot_roll`/`finish_loot_roll`/`loot_roll_winner`) — swept under
  loot__LootMgr_shared.md and groups__Group.md per the slice; not re-audited.
- `HandleLootMethodOpcode` (LootHandler.cpp:241-262) → `groups.rs:664`
  (`GroupRequest::SetLootMethod`, leader-only) — group-state surface; noted only.
- Loot generation / RNG (`roll_creature`/`roll_gameobject`/`roll_skinning`/
  reference rolls, the money roll, quest-need filtering) — LootMgr_shared.

# Coverage
- C++ symbols in slice: 6 request handlers (HandleAutostoreLootItemOpcode,
  HandleLootMoneyOpcode, HandleLootOpcode, HandleLootReleaseOpcode,
  HandleLootMasterGiveOpcode, HandleLootRoll) + HandleLootMethodOpcode (noted) +
  their delegated helpers (`Loot::Release`, `Loot::SendGold`, `Loot::ShowContentTo`,
  `Loot::CanLoot`, `Loot::SendItem`, `GetSlotTypeForSharedLoot`). Mapped via
  provenance tags + dispatch: CMSG_LOOT→loot_corpse, CMSG_AUTOSTORE_LOOT_ITEM→
  store_loot_item, CMSG_LOOT_MONEY→take_loot_money, CMSG_LOOT_RELEASE→release_loot,
  CMSG_LOOT_MASTER_GIVE→master_loot_give, CMSG_LOOT_ROLL→record_loot_roll,
  CMSG_LOOT_METHOD→groups SetLootMethod. No handler is MISSING; divergences F1-F4.
- Constants verified against upstream: ROLL_PASS=0/ROLL_NEED=1/ROLL_GREED=2/
  ROLL_NOT_EMITED_YET=4 (LootMgr.h:65-69) vs the Rust vote mapping
  (world.rs:33625-33628) — consistent (the gap value 3 is unreachable via the
  typed enum). INTERACTION_DISTANCE=5.0 (world.rs:33373) matches ObjectDefines.h.
  UNIT_FLAG_SKINNABLE=0x0400_0000 + UNIT_FIELD_FLAGS=46 (world.rs:33898-33899) —
  match the vanilla layout. UNIT_DYNFLAG_LOOTABLE used in broadcast_dynamic_flags
  (world.rs:33125) — value not re-checked here (out of the request-handler slice).
- Delegated (wow_srp/gtker): the inbound CMSG_LOOT* decode is taken from the
  gtker typed models (server.rs:1883-1918 reads `.guid`, `.item_slot`, `.vote`,
  `.loot`/`.player`/`.slot_id` directly); `SMSG_LOOT_RESPONSE` is the KNOWN
  hand-serialized body (loot.rs:209 `response_body_for`) because the typed item
  record is wrong on the wire — verified the hand-written layout (guid, client
  type, gold u32, count u8, then per item: slot u8, item u32, count u32,
  display u32, suffix u32, property u32, slot-type u8) matches
  `Loot::GetLootContentFor` (LootMgr.cpp:2356-2366+). Golden test status: not
  located for this body (no TEST_CMD supplied) — a golden pin for
  SMSG_LOOT_RESPONSE would be worth adding given the KNOWN typed-crate breakage.
- Tests run (2026-08-01 fixer pass): `SQLX_OFFLINE=true cargo nextest run -p world-core`
  → 1117 passed, 14 skipped, 0 failed. Five new pinning tests in
  crates/world-core/src/world/loot_state.rs:
  `autostore_separates_a_missing_slot_from_a_slot_with_no_right`,
  `autostore_lets_the_master_looter_take_an_above_threshold_drop`,
  `a_taken_slot_is_removed_from_every_open_window_on_that_corpse`,
  `loot_range_is_the_combat_reach_floor_not_the_sum`,
  `master_give_answers_each_rejection_the_way_the_reference_does`,
  `a_release_after_the_loot_is_gone_does_not_re_run_the_despawn_machine`.
  `SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings` reports
  nothing in loot_state.rs (two unrelated errors from another agent's in-flight
  world.rs / aura_state.rs edits were present in the same tree).
- Constants re-verified by number this pass: `LOOT_ERROR_DIDNT_KILL` 0 /
  `LOOT_ERROR_TOO_FAR` 4 / `LOOT_ERROR_NOTSTANDING` 8 / `LOOT_ERROR_STUNNED` 9 /
  `LOOT_ERROR_PLAYER_NOT_FOUND` 10 / `LOOT_ERROR_MASTER_INV_FULL` 12 /
  `LOOT_ERROR_MASTER_UNIQUE_ITEM` 13 / `LOOT_ERROR_MASTER_OTHER` 14 (LootMgr.h:111-121);
  `EQUIP_ERR_ITEM_NOT_FOUND` 23 / `EQUIP_ERR_CANT_CARRY_MORE_OF_THIS` 17 /
  `EQUIP_ERR_INVENTORY_FULL` 50 (Item.h:43-97); `LOOT_SLOT_NORMAL` 0 / `LOOT_SLOT_VIEW` 1 /
  `LOOT_SLOT_MASTER` 2 / `LOOT_SLOT_REQS` 3 (LootMgr.h:54-61); `BASE_MELEERANGE_OFFSET`
  1.33f (Unit.h:65) — deliberately *not* used by the loot range, which writes `4.f/3.f`
  inline. All match the Rust side.
