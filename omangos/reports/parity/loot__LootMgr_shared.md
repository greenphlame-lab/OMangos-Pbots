---
area: loot (shared/group loot distribution + deposit/cut/roll)
slice: LootItem::GetSlotTypeForSharedLoot, Loot::Loot group/owner/current-looter setup (SetGroupLootRight), Loot::SendGold, GroupLootRoll (Need/Greed/Pass winner), LootTemplate::Process (drop roll + 16-item cap + reference expansion)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e (verified == HEAD)
status: FIXED
checked: 2026-06-14
fixed: 2026-08-01
---

# Summary
The drop roll (`LootTemplate::Process`), 16-item cap, reference expansion, money split,
round-robin/master/group slot-type policy, and the Need>Greed>Pass winner rule are all faithful
to CMaNGOS classic for the common cases, and the 11 loot unit tests pass. Three real behavioral
divergences exist: (F1, major) `SMSG_LOOT_START_ROLL` is emitted through the gtker model which —
for the vanilla build — omits the trailing per-player vote-mask byte that 1.12 `GroupLootRoll::
SendStartRoll` writes, and the Need-disable for unusable items under Need-Before-Greed is not
computed at all; (F2, major) an above-threshold item that everyone passes on (or whose roll winner
has a full bag) is left takeable only by the round-robin current looter instead of being opened
free-for-all as the C++ per-item `isReleased = true` does — directly contradicting the ledger's own
"leaving the item free-for-all" claim; (F3, minor) per-item free-for-all (`ITEM_FLAG_MULTI_DROP`)
items are not modeled, so they go through round-robin/threshold gating instead of being NORMAL for
every owner. Several configurable drop-rate multipliers and the equal-chanced "already in loot 50%
re-roll" are not ported but are config/edge-case and behavior-preserving under defaults.

# Findings

## F1: SMSG_LOOT_START_ROLL omits the 1.12 vote-mask byte; NBG need-gate unimplemented [severity: major]
- C++: src/game/Loot/LootMgr.cpp:611-641 (`GroupLootRoll::SendStartRoll`) — packet is sized
  `8+4+4+4+4+4+1` and writes a trailing per-player `uint8` vote mask via `data.put<uint8>(voteMaskPos,...)`;
  under `NEED_BEFORE_GREED` the mask clears `ROLL_VOTE_MASK_NEED` when `plr->CanUseItem(itemProto) != EQUIP_ERR_OK`.
  29-byte body.
- Rust: crates/world-core/src/world.rs:26887-26897 routes through
  `wow_world_messages::vanilla::SMSG_LOOT_START_ROLL`, whose vanilla/TBC model
  (~/.cargo/.../wow_world_messages-0.3.0/src/world/shared/smsg_loot_start_roll_vanilla_tbc.rs:8-26)
  has no vote-mask field — fixed 28-byte body (`if body_size != 28 { InvalidSize }`). No `CanUseItem`
  gate exists anywhere in the loot path (grep for CanUseItem/RollVoteMask finds only inventory.rs).
- Difference: the wire body is 28 bytes where the 1.12 client/CMaNGOS use 29; the client never
  receives the vote mask. Concretely, opening a Need-Before-Greed roll on an item a class cannot use
  (e.g. a plate chest rolled by a mage) still presents the Need button, and the trailing-byte
  mismatch risks client misparse of the roll-start packet. KNOWN does not list SMSG_LOOT_START_ROLL
  as a known-broken model, so the delegation is unverified, not exempted.
- Suggested fix: hand-serialize SMSG_LOOT_START_ROLL per viewer with the trailing vote-mask byte
  (or extend the wire crate's vanilla model), computing the Need-disable from `inventory::can_use_item`
  for NBG; pin it with a golden byte test.
- Resolution: done as suggested, hand-serialized with a golden byte test (2026-06-14), re-verified
  2026-08-02. `loot::start_roll_body(corpse, slot, entry, vote_mask)`
  (`crates/world-core/src/loot.rs:50-62`) writes the 29-byte body: guid (8), slot as u32, item entry,
  a zero random-suffix and random-property pair, `LOOT_ROLL_TIMEOUT_MS = 60_000`, then the trailing
  `vote_mask` byte — the field the gtker vanilla model has no room for. It is sent per viewer from
  `crates/world-core/src/world/loot_state.rs:1271`. GOLDEN TEST:
  `loot::tests::start_roll_body_is_the_29_byte_layout_with_vote_mask` (`loot.rs:1945-1947`) pins the
  layout with `roll_vote_mask::ALL & !roll_vote_mask::NEED`. The need-gate is
  `can_need_roll` (`crates/world-core/src/world/loot_state.rs:1278-1288`), which clears the Need bit
  when `info.allowable_class & (1 << (class-1)) == 0 || info.allowable_race & (1 << (race-1)) == 0`.
  NARROWER THAN THE SUGGESTION, and worth knowing: that is the class/race half of `CanUseItem`, not
  all of it — a required-level or required-skill failure still leaves the Need button lit.

## F2: all-passed / winner-bag-full above-threshold item is not opened free-for-all [severity: major]
- C++: src/game/Loot/LootMgr.cpp:887-909 (`GroupLootRoll::Finish`) — on all-pass it sets
  `m_lootItem->isReleased = true`; on a present winner it `SendItem`s, and only when the winner is
  unavailable sets `isReleased = true`. `isReleased` makes `GetSlotTypeForSharedLoot` (line 549/583)
  return `LOOT_SLOT_NORMAL` for *every* eligible owner.
- Rust: crates/world-core/src/world.rs:26974-27042 (`finish_loot_roll`) removes the roll from
  `loot_rolls`, inserts into `loot_rolls_done`, sends SMSG_LOOT_ALL_PASSED, and returns. `loot_rolls_done`
  is never read by `loot_view`/`shared_slot_type` (grep: only written at 26979 and cleared at 27062).
  `LootContext.released` is only set by the *current looter* releasing the corpse
  (release_loot, world.rs:27203-27207).
- Difference: after a Group/Need-Before-Greed roll where everyone passes, the slot is no longer
  `blocked` but `released` is still false, so `loot::shared_slot_type` falls into the round-robin gate
  (loot.rs:606-618) and returns `None` for any owner who is not the current looter — the item is
  hidden and untakeable for them, when the reference makes it free-for-all. Same stuck state occurs
  when the winner's bag is full (give_item Err leaves the slot un-blocked, un-released). Repro: 3-man
  group, Group loot, a blue drops, all three pass — only the round-robin current looter can take it;
  the other two see nothing. The ledger note explicitly claims "SMSG_LOOT_ALL_PASSED leaving the item
  free-for-all", so this also contradicts the documented behavior.
- Suggested fix: have `finish_loot_roll` mark the specific slot released (a per-slot released set, or
  consult `loot_rolls_done` in `shared_slot_type` as a free-for-all override) on all-pass and on
  winner-unavailable/bag-full.
- Resolution: done (`f659a79`, 2026-06-14) by the second of the two options offered, re-verified
  2026-08-02 — `rolls_done` IS now read. The loot view builds
  `let resolved: HashSet<u8> = world.loot_state.rolls_done.iter().filter(|(c, _)| *c == corpse)
  .map(|(_, slot)| *slot).collect();` (`crates/world-core/src/world/loot_state.rs:998-1004`) onto
  `SharedLootView::resolved` (`crates/world-core/src/world.rs:17263`, documented as "like upstream's
  `LootItem::isReleased`"), and `LootView::slot_type` folds it straight into the `released` input:
  `shared.released || shared.resolved.contains(&slot.slot)` (`world.rs:17277`). That feeds
  `loot::viewer_slot_type`'s round-robin gate
  (`crates/world-core/src/loot.rs:1106-1108`: `(item.released || rules.viewer ==
  rules.current_looter).then_some(slot_type::NORMAL)`), so an all-passed or winner-unavailable slot
  is NORMAL for every owner — the reference's `isReleased = true`. The three-man repro in the
  `- Difference:` bullet no longer reproduces.

## F3: per-item free-for-all (ITEM_FLAG_MULTI_DROP) not modeled [severity: minor]
- C++: src/game/Loot/LootMgr.cpp:412 sets `LootItem::freeForAll` from `ITEM_FLAG_MULTI_DROP`;
  GetSlotTypeForSharedLoot:508-509 returns `LOOT_SLOT_NORMAL` for such items before the loot-method
  switch, so every eligible owner can take them regardless of method/threshold/round-robin.
- Rust: crates/world-core/src/loot.rs `LootSlot` (no FFA flag) and `SharedLootItem` (no `free_for_all`
  field); `shared_slot_type` (loot.rs:601-631) has no pre-switch FFA branch.
- Difference: a multi-drop item (e.g. some token/insignia-style drops) inside a group corpse is gated
  by round-robin/master/threshold instead of being NORMAL for all owners. Low impact on vanilla
  creature loot, which carries few such flagged items.
- Suggested fix: carry the item's `ITEM_FLAG_MULTI_DROP` into `LootSlot`/`SharedLootItem` and short-
  circuit to NORMAL in `shared_slot_type`.
- Resolution: done as suggested (2026-08-01), re-verified 2026-08-02; the fuller write-up is the
  `## Resolution (F3)` section below. `const ITEM_FLAG_MULTI_DROP: u32 = 0x0000_0800;`
  (`crates/world-core/src/loot.rs:1264-1266`) sets `LootSlot::free_for_all` from
  `template.flags & ITEM_FLAG_MULTI_DROP != 0` at roll time (`loot.rs:1276-1287`), and
  `viewer_slot_type` short-circuits BEFORE the loot-method switch:
  `if item.free_for_all { return (!item.viewer_took_ffa).then_some(slot_type::NORMAL); }`
  (`loot.rs:1098-1099`), matching LootMgr.cpp:508-509. The per-viewer "already took it" set — the
  analogue of the C++ `allowedGuid.erase(target)` — is `LootState::ffa_taken` /
  `take_ffa_slot` (`crates/world-core/src/world/loot_state.rs:62`, `:102-119`). Pinned by
  `loot::tests::viewer_slot_type_pays_a_free_for_all_item_once_per_viewer` (`loot.rs:1584`).

# Acknowledged divergences
- Per-map round-robin pointer keyed by group_id (world.rs:26459 `next_round_robin_looter`,
  round_robin map) instead of the cross-map `Group::m_currentLooterGuid` — KNOWN documents this and
  justifies it via same-map eligibility. Confirmed behavior-preserving for the in-map case.
- Master-loot with no eligible master present downgrades to Group loot (world.rs:26417-26425) —
  matches `Loot::SetGroupLootRight` lines 1631-1636.
- Money split `gold / owners.len()` truncating, remainder dropped (world.rs:27149) — matches
  `Loot::SendGold` `uint32(m_gold / m_ownerSet.size())` (LootMgr.cpp:2263); both divide by full owner
  count and lose the remainder.
- `roll_chance_f(chance)` == `chance > rand_chance()` (Util.h:81-84, uniform [0,100)); Rust keeps when
  `random_range(0.0..100.0) < chance` (loot.rs:397). Equivalent boundary.
- `roll_count` = `random_range(min..=max)` matches `urand(mincountOrRef, maxcount)` inclusive
  (LootMgr.cpp:428); Rust adds defensive `.max(1)`/`.max(min)` clamps on bad data.
- 16-item cap: C++ caps at add time in `Loot::AddItem` (LootMgr.cpp:928); Rust returns early at
  `drops.len() >= MAX_NR_LOOT_ITEMS` (loot.rs:386-388, 413-415). Observable item set identical at the
  cap; only RNG draw count differs, and loot RNG here is non-deterministic `rand::rng()`, so no sim
  dependence. Acceptable.
- Need>Greed>Pass winner, ties to earliest voter (world.rs:8808-8822 `loot_roll_winner`, strict `>`)
  matches `GroupLootRoll::AllPlayerVoted` (LootMgr.cpp:847-883). DISENCHANT-as-greed is absent but
  disenchant rolls do not exist in 1.12.
- Reference expansion `for _ in 0..max_count { process(referenced) }` (loot.rs:405-407, 420-423)
  matches `for (loop = 0; loop < maxcount; ++loop) Referenced->Process(...)` (LootMgr.cpp:2660-2661).

# Deferred (tracked)
- Quest/conditional loot fidelity: the ledger ("Loot" note) records quest/conditional entries as a
  gap of the original pass. The Rust port now supports `quest_needs`/`condition_ok` at drop time, but
  `shared_slot_type` has no quest/conditional branch (C++ LootMgr.cpp:511-535) and `roll_group`
  excludes conditional/quest entries from group rolls entirely (loot.rs:443 `usable`), where C++
  evaluates the condition (LootMgr.cpp:2432, 2473). Treated as the in-progress quest/condition surface
  rather than a regression.
- Fishing loot: KNOWN marks fishing deferred; `roll_fishing` exists but is out of this slice's scope.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md "Phase 2: group loot roll" claims SMSG_LOOT_ALL_PASSED leaves the item
  free-for-all. Reality (F2): the slot stays round-robin-gated to the current looter. Ledger should
  either be corrected or F2 fixed.
- The "group loot methods (2026-06-14)" note does not mention that SMSG_LOOT_START_ROLL routes through
  the gtker vanilla model and therefore drops the vote-mask byte / NBG need-gate (F1). Worth noting in
  the ledger's known-gaps.
- Stale test name: crates/world-core/src/loot.rs:758 `quest_entries_never_drop_without_a_quest_system`
  actually asserts that quest entries DO drop when needed (the quest_needs path works). Cosmetic;
  rename suggested.
- Config drop-rate multipliers not ported: `LootStoreItem::Roll` applies
  CONFIG_FLOAT_RATE_DROP_ITEM_REFERENCED / quality / quest rates (LootMgr.cpp:383-390); Rust `process`
  applies raw `entry.chance` (loot.rs:397). Behavior-identical under default config (all rates 1.0);
  flagged only as an un-ported config knob, not a finding.
- Equal-chanced "already-in-loot 50% re-roll" (LootMgr.cpp:2464-2471) not ported (roll_group,
  loot.rs:456-457). Edge case (matters only when the same equal-chanced item could be re-selected via
  reference re-entry); minor.

# Out of scope
- Eluna `OnLootMoney` hooks (LootMgr.cpp:2277-2280, 2292-2295) — Do-NOT-port (MAPPING.md).

# Coverage
- C++ symbols in slice: 5 named (GetSlotTypeForSharedLoot, Loot::Loot/SetGroupLootRight, SendGold,
  GroupLootRoll winner, LootTemplate::Process) + supporting (LootStoreItem::Roll, LootGroup::Roll,
  LootItem ctor, roll_chance_f/rand_chance). All mapped via `upstream:` tags in loot.rs/world.rs.
  Missing: none unmapped; gaps are behavioral (F1-F3) not absent symbols.
- Delegated (gtker): SMSG_LOOT_START_ROLL (F1 — model is wrong for vanilla, no golden test, finding),
  SMSG_LOOT_ROLL / SMSG_LOOT_ROLL_WON / SMSG_LOOT_ALL_PASSED / SMSG_LOOT_MONEY_NOTIFY /
  SMSG_LOOT_MASTER_LIST routed through gtker (field order not exhaustively byte-verified here; no
  golden tests observed for these opcodes — minor gap, not separately raised).
- Constants checked against upstream: MAX_NR_LOOT_ITEMS=16 (LootMgr.h:42 == loot.rs:26),
  LOOT_ROLL_TIMEOUT=60000ms (LootMgr.h:29 == world.rs:26862), client_loot CORPSE=1/PICKPOCKET=2/
  FISHING=3 (loot.rs:585-589) consistent with CLIENT_LOOT_* usage. All match.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib loot::` — 11 passed, 0 failed.

## Fix history (first pass, 2026-06-14)
HISTORICAL — the three notes below were re-verified against today's tree on 2026-08-02 and moved
into each finding's own `- Resolution:` bullet with current `file:line`.

FIXED in commit f659a79 (2026-06-14): F2 — resolved (all-passed/winner-unavailable) slots now free-for-all via loot_view.resolved. F1 (vote-mask byte) + F3 (multi-drop FFA) remain open.

## Fix history (F1)
FIXED (this commit) 2026-06-14: SMSG_LOOT_START_ROLL is now hand-serialized (loot::start_roll_body, opcode 0x2A1) with the trailing 1.12 vote-mask byte; under need-before-greed the Need bit is cleared for a player who can't use the item (can_need_roll, class/race). Golden byte test added. F3 (ITEM_FLAG_MULTI_DROP per-item FFA) still open.

## Resolution (F3)
FIXED — verified at HEAD 2026-08-01. `crates/world-core/src/loot.rs:1266`
`const ITEM_FLAG_MULTI_DROP: u32 = 0x0000_0800;` sets `LootSlot::free_for_all` from the
item template, and `viewer_slot_type` short-circuits *before* the loot-method switch
(`loot.rs:1098`: `if item.free_for_all { return (!item.viewer_took_ffa).then_some(NORMAL); }`),
matching LootMgr.cpp:508-509. The per-viewer "already took it" set is
`LootState::ffa_taken` / `take_ffa_slot`
(crates/world-core/src/world/loot_state.rs:62, :102-119), the analogue of the C++
`allowedGuid.erase(target)` for a free-for-all item. This report's three findings are all
resolved; status set to FIXED.

Related, filed elsewhere 2026-08-01: `Loot::SendItem`'s notification split
(`NotifyItemRemoved(lootSlot)` for a plain drop vs. `NotifyItemRemoved(target, lootSlot)`
for a free-for-all one) was **not** modelled — every take notified only the taker. That is
handler-side, so it is `handlers__LootHandler#F6`, fixed in the same pass.
