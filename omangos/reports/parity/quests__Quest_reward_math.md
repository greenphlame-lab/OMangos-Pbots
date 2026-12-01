---
area: quests (reward math)
slice: Quest::XPValue, Player::RewardQuest reward calc, Quest::GetRewMoneyMaxLevel/GetRewOrReqMoney; CalculateRewardHonor (n/a classic)
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (F1-F4 all resolved 2026-08-03; F3/F4 completed the `_CanStoreItem` port — keyring, BagFamily precedence, MaxCount on grants and `.additem`'s partial add)
checked: 2026-06-16
---

# Summary
The quest reward math is a faithful port. `Quest::XPValue` (the `RewMoneyMaxLevel`-derived,
level-banded, over-level-tapered XP formula) is reproduced exactly in
`quests::QuestTemplate::xp_value`, including the questLevel==0 / questLevel==0-band early returns,
the 0.6/1.2/2.4/3.6/4.8/6.0 divisors, the `<= qLevel+5` full-value band, the +6..+9 tapers and the
0.1 floor, and the `ceilf` rounding. `Player::RewardQuest` (item + choice-item granting with a
bag-space gate, fixed/required money via `GetRewOrReqMoney`, the at-cap XP->money substitution via
`GetRewMoneyMaxLevel` with its `QUEST_FLAGS_NO_MONEY_FROM_XP` (0x100) suppression, reputation
rewards, and `RewSpellCast`-over-`RewSpell` caster selection) is mirrored in
`world::questgiver_choose_reward`. The required-money charge is gated (status only reaches COMPLETE
when the player has the gold). `Quest::CalculateRewardHonor` does not exist in CMaNGOS classic, so
there is nothing to port for that symbol. No reward type is miscomputed or unapplied. Two minor,
behavior-edge gaps and one config-feature absence are noted below.

# Findings
## F1: At-cap reward re-checks COMPLETE status but not current money on hand [severity: minor]
- C++: Player.cpp:12492-12494 (`CanRewardQuest`) — re-verifies `GetRewOrReqMoney() < 0 && GetMoney()
  < -money` at the moment of reward, rejecting if the player spent the required gold after completing.
- Rust: world.rs:32196-32201 (`questgiver_choose_reward`) — only checks `status == COMPLETE`
  (or auto-complete). The pay-money gate is enforced earlier at completion-check
  (world.rs:32664-32665, `money_met`), not re-checked at turn-in.
- Difference: a player who completes a "pay N gold" quest, then spends the gold, then clicks turn-in
  would have `modify_money` clamp at 0 (entities.rs:1884) instead of the turn-in being rejected.
  Observable only for a deliberately-timed spend between complete and reward; the player still gets
  the rewards but is not charged the full amount.
- Suggested fix: re-assert `rew_or_req_money >= 0 || player.money >= |rew_or_req_money|` at the top of
  `questgiver_choose_reward` before applying rewards.
- Resolution: FIXED — re-verified 2026-08-03. The oracle gate is real and sits where the ledger
  says: Player.cpp:12492-12494,
  `// prevent receive reward with low money and GetRewOrReqMoney() < 0`
  `if (pQuest->GetRewOrReqMoney() < 0 && GetMoney() < uint32(-pQuest->GetRewOrReqMoney())) return
  false;` — the last gate in `Player::CanRewardQuest(Quest const*, bool)` (:12463), which
  `CanRewardQuest(pQuest, reward, msg)` (:12499) calls first at :12502, i.e. after the status check
  (:12466) and before the item-capacity checks.
  The port matches, and the function DID move as the ledger notes — the report's cited
  `world.rs:32196` is dead and even the ledger's `questgiver_ops.rs:318` has drifted.
  `questgiver_choose_reward` is now crates/world-core/src/world/questgiver_ops.rs:395 and the check
  is at :422-426:
  `if template.rew_or_req_money < 0 && player.money <
  u32::try_from(-i64::from(template.rew_or_req_money)).unwrap_or(0) { return; }`
  Placement re-checked by reading the enclosing function rather than trusting the citation: the
  status / auto-complete gate is at :415-419, this money gate at :422, and the first reward mutation
  (`take_item`) not until :541 — so it runs after the status check and before anything is applied,
  matching the oracle's ordering.

## F2: Bag-space gate counts free slots rather than CanStoreNewItem stacking [severity: minor]
- C++: Player.cpp:12505-12533 (`CanRewardQuest(reward, msg)`) — uses `CanStoreNewItem`, which will
  merge reward stacks into existing partial stacks of the same item, so a reward can fit even with no
  empty slot.
- Rust: world.rs:32218-32237 — counts empty backpack slots and requires
  `free_slots >= fixed.len() + chosen`, with no stacking into partial stacks.
- Difference: a stackable reward (e.g. a quest that returns 5 of an item the player already holds a
  partial stack of) can be rejected as INVENTORY_FULL when C++ would accept it by stacking. Rare in
  practice (most quest rewards are unique/equippable, one per slot) but observable for stackable
  consumable/material rewards with a near-full backpack.
- Suggested fix: mirror `CanStoreNewItem` (count remaining stack capacity for matching items before
  charging a fresh slot) in the capacity pre-check.
- Status 2026-08-03: **ESCALATED — NOT resolved; do not close.** The claimed fix is present and does
  what the ledger says, but it introduces a NEW and worse failure in the very case it was written to
  prevent, so closing this would retire a live defect.
  WHAT HOLDS. The oracle side is as described: `Player::CanRewardQuest` (Player.cpp:12505-12533)
  calls `CanStoreNewItem(NULL_BAG, NULL_SLOT, dest, ...)` once per reward item against a SHARED
  `dest` accumulator (choice item :12510, fixed items :12525), and `_CanStoreItem` (Player.cpp:8877)
  with `NULL_BAG` merges into keyring (:9089), backpack (:9107), then EVERY equipped bag
  (:9143-9148) before looking for empty slots. So "counts free slots rather than CanStoreNewItem
  stacking" was a real divergence. The port's new pre-check is the right shape:
  crates/world-core/src/world/questgiver_ops.rs — `in_carry` :460-463 (backpack plus bag ids
  19..=22, excluding equipped/banked), free slots across the backpack :464-466 and every equipped
  bag :467-480, stacking capacity and `slots_needed` :482-497, failure :498-500.
  WHY IT IS STILL OPEN. The comment at :450-456 asserts the pre-check "must match where
  `give_item_at` actually places the reward". IT DOES NOT. `give_item_at`'s merge branch
  (crates/world-core/src/world.rs, the `.filter(|item| item.bag == BUILTIN_BAG && (BACKPACK_START..
  BACKPACK_END).contains(&item.slot))` arm) merges ONLY into the backpack. So a partial stack living
  inside an EQUIPPED BAG counts toward `existing_capacity` at :490-495 but is never stacked onto at
  grant time. With an otherwise full inventory the pre-check therefore passes (`slots_needed == 0`),
  the required turn-in items are taken at :541-545, `give_item_at` then returns
  `Err(INVENTORY_FULL)`, and the reward loop at :550-553 only calls `world.inventory_fail(...)` —
  no rollback, no mail. THE PLAYER LOSES THE TURN-IN ITEMS AND GETS NO REWARD. Upstream cannot do
  this: `_CanStoreItem` and `StoreNewItem` share one `dest`, so the check and the placement are the
  same code. Before this fix the gate counted free slots only and would have refused the turn-in, so
  this is a regression introduced by the fix, not a pre-existing hole.
  Three smaller residuals found in the same read, recorded so they are not lost:
  (1) the merge branch's `.find(|item| item.count + count <= stack_size)` is all-or-nothing, where
  upstream tops a partial stack up and carries the remainder — 15/20 Silk Cloth + 10 gives `20 + 5`
  upstream and `15 + 10` here (same slot count, different layout, cosmetic);
  (2) the keyring, upstream's FIRST merge target (Player.cpp:9089), is not modelled in the port at
  all — no KEYRING constants exist under crates/;
  (3) `existing_capacity` is computed independently per reward item, so a template listing the same
  entry twice double-counts one partial stack, which upstream's shared `dest` cannot; and upstream's
  `_CanTakeMoreSimilarItems` unique-count limit (Player.cpp:8909) has no counterpart in the
  pre-check.
- Resolution: fixed properly this time, by porting upstream's decomposition instead of patching the
  gate. `store_new_item_plan` (`world.rs:59597`) is `_CanStoreItem`: it resolves the template first
  (upstream's opening `if (!pProto) return EQUIP_ERR_ITEM_NOT_FOUND`), honours the preferred slot,
  then merges into partial stacks across the backpack **and every equipped bag**, then takes free
  slots — returning a `StorePlan` or a refusal code. `apply_new_item_plan` (`:59717`) is
  `StoreItem`/`_StoreItem` and is **infallible by construction**. `give_item_at` is now plan-then-apply
  and nothing else, and the quest pre-check (`questgiver_ops.rs:458`) runs the same walk against one
  accumulator BEFORE `take_item`. The reservation and the placement are now one decision, which is
  the property upstream gets from sharing a single `dest`.
- **The previous "fix" was a regression and the ledger had it closed.** It is what re-opened this
  finding: the pre-check counted partial stacks in equipped bags while `give_item_at` merged only into
  the backpack, so a passing gate could still fail placement — after `take_item` had already run, with
  no rollback and no mail.
- **My own reproduction recipe was wrong, and the fixer corrected it.** "Full inventory + a quest with
  required items" does NOT reproduce when the required item is a lone stack: `take_item` deletes it and
  frees a backpack slot, and the reward lands there. The real trigger needs the payment to free NO
  slot — the required item must be part of a LARGER stack (hold 5, quest wants 1). Recorded because the
  first fixture built to my recipe passed against unfixed code.
- **And the correct post-fix outcome is completion, not refusal.** Upstream's `_CanStoreItem_InBag`
  merges into equipped bags, so that turn-in must SUCCEED with the reward topping up the bag stack.
  "Make the gate refuse" would have been a second wrong fix. Both halves are tested.
- **A second, unreported loss path in the same function**, found while fixing this one: a reward entry
  with no `item_template` row passed the old pre-check (`item_info` → `None` → stack size 1, one free
  slot suffices), the required items were destroyed, and only then did `make_new_item` fail. Upstream
  refuses before anything is destroyed.
- Reachability, measured against the live DB and **re-counted independently**: **2,699 of 21,812
  characters currently have zero free inventory slots**, and **2,033 of them (9.3% of all characters)**
  also hold a partial stack inside an equipped bag of an item that appears in
  `quest_template.rewitemid1-4`/`rewchoiceitemid1-6` — one qualifying turn-in away from losing their
  quest items.
- RED (from a throwaway worktree at pristine HEAD; this checkout was never reverted):
  `a_reward_that_only_fits_a_bag_stack_reaches_the_player_who_paid_for_it` — the required-item
  assertion passes FIRST (the player paid) and the reward assertion then fails `left: 19, right: 20`
  (they got nothing); `a_reward_with_no_item_template_refuses_the_turn_in_before_taking_anything` —
  `left: 0, right: 1`; `a_grant_too_big_for_the_free_slots_creates_nothing_at_all` — `left: 20,
  right: 0`. Re-verified independently by mutation: restricting the merge walk back to the backpack
  fails the bag-stack test alone. 3931 tests.
- **Two latent bugs in other callers fell out of the same seam**, neither previously filed:
  `buy_item` (`world.rs:14732`) returns on `Err` BEFORE `take_player_money`, so buying 45 cloth into
  one free slot created 20 cloth and charged nothing; and the guild share path
  (`bot_ops.rs:4933`), whose own comment promises "add to the receiver first … only on success remove
  from the giver", duplicated items when the add partially committed. **No caller depended on partial
  commits — two were silently broken by them.**
- Dead code woken, named: `inventory::fail::NOT_FOUND` (23) is now reachable from every grant path
  (verified `failure_body` serialises it as the plain 18-byte body, so it is safe on the wire);
  merging into a stack INSIDE an equipped bag had never executed, and the push packet hardcoded
  `BUILTIN_BAG` as `bag_slot` where upstream writes `GetBagSlot()`, so a bag merge would have told the
  client the wrong container; and multi-destination grants that mix a merge with a fresh stack were
  previously impossible, which closes this finding's residual (1).
- Residuals (2) and (3) stay open and are filed as `#F3`/`#F4`: the keyring arms of `_CanStoreItem`,
  `BagFamily` free-slot precedence, `_CanTakeMoreSimilarItems`/`MaxCount` on the grant path, and
  `.additem`'s faithful `noSpaceForCount` partial add.

## F3: `_CanStoreItem`'s keyring and BagFamily placement arms are unported [severity: minor]
Filed 2026-08-03 while porting `_CanStoreItem` for `#F2`. Named rather than half-built — both are
placement rules the new `store_new_item_plan` does not yet implement.
- C++: `Player::_CanStoreItem` merges into `KEYRING_SLOT_START..KEYRING_SLOT_END` **first**, and
  free-places an item whose `BagFamily` is `BAG_FAMILY_KEYS` there rather than in the backpack. It
  also prefers a free slot in a **matching specialized bag** (a herb into a herb bag) ahead of the
  backpack.
- Rust: `store_new_item_plan` (`world.rs:59597`) walks backpack-then-equipped-bags for both the merge
  and the free-slot phase, with no keyring arm and no family precedence. The port has keyring
  constants and a `fits_slot` predicate, but no auto-placement, no client field range, and no
  bag-contents wiring for the keyring.
- Difference: keys land in the backpack and consume general inventory; a profession bag is filled only
  after the backpack is full, where upstream fills it first.
- Note: merge ORDER is unaffected by the family gap — a same-entry stack can only live in a bag that
  accepts it, so both upstream loops find the same stack. Only free-slot placement differs.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/inventory.rs`.
- Resolution: fixed — keyring merge-first, `BAG_FAMILY_KEYS` free-placement onto the keyring, and
  specialized-bag precedence all ported into `store_new_item_attempt` (`world.rs:60455`).
- **Two of this finding's premises were wrong, and a third defect it never mentioned was worse than
  either.**
  (1) "no client field range for the keyring" — FALSE. `wow_world_base`'s vanilla `ItemSlot` covers
  `KEYRING_1 = 81..`, and `set_player_field_inv` computes `486 + slot*2` = 648 for slot 81, which is
  `PLAYER_FIELD_KEYRING_SLOT_1` in 1.12. `player_create.rs:688` already emits every `BUILTIN_BAG` slot
  guid, and 4 live rows already sit in slots 81-96. "No bag-contents wiring" is a non-issue too —
  keyring items live in `BUILTIN_BAG`, so there is no container to wire.
  (2) "merge ORDER is unaffected by the family gap — a same-entry stack can only live in a bag that
  accepts it, so both upstream loops find the same stack" — FALSE, and I wrote that claim into the
  finding myself. With two partial same-entry stacks, upstream's `if (pProto->BagFamily)` specialized
  merge loop (`Player.cpp:9125-9143`) runs BEFORE the general one, so a herb pouch in bag slot 20 wins
  over a plain bag in slot 19; the port's slot-ordered walk took 19. Now pinned by test.
  (3) **The finding missed the real defect: the grant path had no `ItemCanGoIntoBag` gate at all**, so
  once the backpack filled, a family-less item was free-placed into a herb pouch, quiver or ammo pouch.
  **2,388 live characters have a specialized bag equipped.** Fixed with the same
  `accepts(bag, specialized)` split `bank_plan` already used.
- RED: `a_grant_prefers_the_keyring_and_a_matching_bag_over_the_backpack` — *"a BAG_FAMILY_KEYS item
  goes onto the keyring"*, `left: Ok([(255, 23, 1)]), right: Ok([(255, 81, 1)])`.
- Dead code woken: keyring slots 81-96 are now a PLACEMENT target rather than only a manual-move
  target, so `persist_new_item` -> `new_item_update` -> `ItemSlot::Keyring1..` runs on a grant for the
  first time; and `item_can_go_into_bag` now runs on the grant path, so quivers and profession bags
  stop accepting arbitrary items.
- One existing test needed a FIXTURE fix, not an assertion change:
  `a_reward_that_only_fits_a_bag_stack_reaches_the_player_who_paid_for_it` used a zeroed template as an
  equipped bag. Under the new gate a bag must actually be `ITEM_CLASS_CONTAINER` — and all 13,184 live
  equipped bags are — so the fixture was the thing that was wrong. It asserts exactly as before.

## F4: `MaxCount` is not enforced on the grant path, and `.additem` no longer partial-adds [severity: minor]
Filed 2026-08-03 while porting `_CanStoreItem` for `#F2`.
- C++: `_CanStoreItem` calls `_CanTakeMoreSimilarItems`, so a grant that would exceed an item's
  `MaxCount` is refused with `EQUIP_ERR_CANT_CARRY_MORE_OF_THIS`. And
  `ChatHandler::HandleAddItemCommand` **deliberately** partial-adds: it subtracts `noSpaceForCount`
  from the requested count and stores the remainder, reporting the shortfall.
- Rust: `inventory::carry_limits` implements the unique/max-count rules for **moves and equips only**,
  not for grants — so quest rewards, loot and vendor purchases can exceed `MaxCount`. And `.additem`
  used to partial-add by accident (via the old non-atomic split loop); now that grants are atomic it
  cleanly adds nothing and reports the error, which is a behaviour change away from upstream.
- Difference: unique-count items can be over-granted; a GM's `.additem 5` of something with room for 3
  now adds 0 where upstream adds 3.
- Suggested fix: call the carry-limit check from `store_new_item_plan`, and expose the partial plan to
  `.additem` — `StorePlan::remaining` **is** upstream's `noSpaceForCount`, so the data is already
  there; it needs a signature that returns the plan alongside the error.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/inventory.rs`.
- Resolution: fixed. `_CanTakeMoreSimilarItems` now gates the grant path (`similar_item_overflow`,
  `inventory.rs:262`), and `.additem` partial-adds again the way upstream deliberately does. The seam
  is a new `StoreAttempt` triple (`world.rs:1283`) rather than `StorePlan::remaining` alone, because
  upstream's `noSpaceForCount` is `remaining + no_similar_count` — the finding named the right data
  but not the whole of it.
- Suspected upstream bug found and replicated by its observable, not reproduced: `_CanStoreItem` guards
  with `if (count == no_similar_count)`, not `>=`. When a player already holds MORE than `MaxCount`,
  `count -= no_similar_count` underflows its `uint32` and the walk falls out at
  `EQUIP_ERR_INVENTORY_FULL`. The port refuses with `INVENTORY_FULL` in that case and documents why
  inline; the wrap itself is not reproduced.
- Resolution: no longer replicated by its observable either. A player already past `MaxCount` is now
  refused with `CANT_CARRY_MORE_OF_THIS`, not `INVENTORY_FULL`. Upstream bug filed as U138 in
  `docs/porting/UPSTREAM_BUGS.md`.
- Reachability, measured live — and the two measurements taken disagreed, so both are recorded rather
  than one being picked. **3,143 `item_template` rows have a non-zero `maxcount`** (3,105 of them
  `maxcount = 1`); that number was reproduced exactly by an independent query. The over-cap population
  did not reproduce exactly: the fixer measured 3,256 (character, entry) pairs already over their cap,
  an independent re-count summing `stack_count` per (owner, entry) across `character_inventory` gave
  **2,641 pairs across 1,874 characters**. The scopes differ (stack sums vs instance rows, and whether
  bank/buyback slots are included). The direction and magnitude agree and the fix is faithful either
  way; the exact figure should not be quoted without re-deriving it. Bot gear randomisation is the
  source — worst case 24 copies of a `maxcount = 1` Assault Band.
- RED: `a_grant_past_max_count_is_refused_like_a_move` (`left: Ok(()), right: Err(17)`) and
  `additem_stores_what_fits_and_reports_the_shortfall` — *"`.additem 5` with room for three adds
  three, the way upstream's `count -= noSpaceForCount` does"*, `left: 0, right: 3`.
- Dead code woken: `inventory::fail::TOO_MANY` (17) is now reachable from **every** grant path — quest
  rewards, loot, vendor purchases, `.additem`, plugin `add_item` — where it was move/equip-only; and
  `INVENTORY_FULL` gained a second producer in the already-over-cap arm.
- Deliberately NOT changed, and preserved rather than quietly fixed under a different finding:
  `similar_item_overflow` counts buyback slots 73-80, which upstream's `GetItemCount(inBankAlso)` does
  not. Pre-existing in `carry_limits`.
- Resolution: a player already over `MaxCount` is no longer told `INVENTORY_FULL`: the store refuses
  with `TOO_MANY` (CANT_CARRY_MORE) whenever the shortfall is at least the request. Upstream bug
  filed as U138 in `docs/porting/UPSTREAM_BUGS.md`; fixed in 497e445a.

# Acknowledged divergences
- Reputation reward amount (`world::quest_reputation_gain`, world.rs:41144) matches the
  `REPUTATION_SOURCE_QUEST` arm of `Player::CalculateReputationGain` (Player.cpp:6405-6412): threshold
  `questLevel+5`, 20%-per-level decline above it, 0.2 floor (= default
  `RATE_REPUTATION_LOWLEVEL_QUEST`), truncating `as i32`. questLevel==0 yields `rep` unchanged in both
  (C++ substitutes player level via `GetQuestLevelForPlayer`, never exceeding threshold; Rust returns
  early). This is the Player_quest rep sweep and is faithful for the core math.
- `RewSpellCast` preferred over `RewSpell`, and giver-casts-when-LEARN_SPELL(36)/CREATE_ITEM(24)/
  TARGET_UNIT(6)/TARGET_UNIT_FRIEND(21) else self-cast (world.rs:32344-32367) matches
  Player.cpp:12824-12849 exactly, including the effect/target constants.
- `QUEST_FLAGS_NO_MONEY_FROM_XP = 0x00000100` verified against QuestDef.h:141; Rust `flags & 0x100`
  (world.rs:32270) is correct; `flags` is u32 (quests.rs:154), wide enough.
- Max-level cap hardcoded to 60 (vanilla `CONFIG_UINT32_MAX_PLAYER_LEVEL`) consistently
  (world.rs:32185, and elsewhere). XP->money substitution and `GetRewMoneyMaxLevel` suppression
  applied only at `level >= 60`, matching Player.cpp:12748-12751.
- Money model: `money_delta = rew_or_req_money (+ rew_money_max_level at cap)` with positive add /
  negative charge, clamped [0, MAX_MONEY] in `entities::modify_money` — structurally equal to the two
  `ModifyMoney` calls in Player.cpp:12751,12754. `SMSG_QUESTGIVER_QUEST_COMPLETE.money_reward` echoes
  only the positive `rew_or_req_money` (display), matching `SendQuestReward`.
- `CalculateRewardHonor`: not present in CMaNGOS classic (grep over src/game returns nothing); the
  symbol is WotLK+. Nothing to port. No honor is granted on quest turn-in in classic, and the Rust
  port grants none — correct.

# Deferred (tracked)
None for this slice. KNOWN states the solo reward loop (items/money/XP/rep/spells) is ported; this
audit confirms the math.

# Ledger & tag discrepancies
- The dispatch slice lists `Quest::CalculateRewardHonor` and a "QuestXP.dbc-style lookup / RewXPId
  scaling" as things to verify. Neither exists in CMaNGOS *classic*: there is no `RewXPId` column and
  no QuestXP.dbc path — classic derives quest XP purely from `RewMoneyMaxLevel` via the banded
  formula in `Quest::XPValue`, and there is no honor reward. The Rust port correctly implements only
  the classic formula. (These slice items appear to be carried over from a later-expansion mental
  model; not a code defect.)
- Server rate configs `CONFIG_FLOAT_RATE_XP_QUEST` (Player.cpp:12746) and
  `CONFIG_FLOAT_RATE_DROP_MONEY` (Player.cpp:12751, and inside `GetRewOrReqMoney`) are not modeled
  anywhere in world-core. At their default 1.0 the math is identical, so this is a missing config
  surface, not a math divergence — but a server run with non-default rates would diverge. Worth a
  ledger note that quest XP/money rate multipliers are unimplemented.

# Out of scope
- Eluna `OnQuestReward` hooks and PlayerBot `this != questGiver` guards in Player::RewardQuest
  (Do-NOT-port).

# Coverage
- C++ symbols in slice: Quest::XPValue, Quest::GetRewOrReqMoney, Quest::GetRewMoneyMaxLevel,
  Player::RewardQuest, Player::CanRewardQuest (x2), Player::RewardReputation/CalculateReputationGain
  (rep amount), Quest::CalculateRewardHonor (n/a). Mapped: all via xp_value/questgiver_choose_reward/
  quest_reputation_gain. Missing: none (CalculateRewardHonor does not exist upstream).
- Delegated (wow_srp/gtker): none; reward math is hand-written. SMSG_QUESTGIVER_QUEST_COMPLETE /
  _OFFER_REWARD field population is via typed wow_world_messages, not in this math slice.
- Tests run: `cargo test -p world-core quest` -> 6 passed, 0 failed (incl.
  quest_xp_follows_the_reference_taper pinning 250/0.6=417 full + tapers, and
  quest_reputation_declines_for_overlevel_turnins).
