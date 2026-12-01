---
area: spells (SpellEffects.cpp item/enchant family)
slice: EffectEnchantItemPerm, EffectEnchantItemTmp, EffectEnchantHeldItem, EffectCreateItem (DoCreateItem), EffectAddHonor, EffectFeedPet, EffectDisEnchant, EffectProspecting, EffectDuel, EffectOpenLock (item/skill side), EffectSummonChangeItem
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: PARITY
---

# Summary
The handlers KNOWN claims shipped — permanent item enchant (53), temporary
enchant (54), enchant-through-trade, create-item (24/DoCreateItem), open-lock
on game-objects with gather/skinning skill-ups (33/59), and duel (83) — are
faithful to the 1.12 reference. Constants verified against the headers
(ITEM_FIELD_ENCHANTMENT=22, temp slot field=25, AREA_FLAG_DUEL=0x40,
SMSG_ITEM_ENCHANT_TIME_UPDATE=0x1EB), the temp-enchant duration math and the
enchant-time packet are byte-correct, and the duel request packet matches the
(mislabeled) upstream field order. No divergence in the implemented surface.
The non-implemented effects in this slice (EnchantHeldItem 92, DisEnchant 99,
FeedPet 101, SummonChangeItem 34, AddHonor 45, and Prospecting — which does
not exist in Classic) all fall to `log_unported_effect`; none is claimed
shipped, and they are out of the partial-port's audited surface. Two low-stakes
notes are recorded below: a zone-vs-area granularity shortcut in the duel gate,
and create-item not clamping/splitting a rolled count above an item's max
stack. Neither affects the level-≤12 content the port actually exercises.

# Findings
## F1: duel area gate keys on zone id, not area id [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp:4243-4255 (`EffectDuel`) — looks up
  `GetAreaEntryByAreaID(caster->GetAreaId())` / `target->GetAreaId()` and bars
  the duel when `!(flags & AREA_FLAG_DUEL)`. `GetAreaId()` is the fine-grained
  sub-area, not the zone.
- Rust: crates/world-core/src/world.rs:12701-12705 (`request_duel`) gates on
  `self.dbc.area_allows_dueling(me.position.zone)`, where `position.zone` is the
  value reported by `CMSG_ZONEUPDATE` (a zone id, set at world.rs:25951), not
  the sub-area id. `area_allows_dueling` (crates/dbc/src/lib.rs:822) and the
  0x40 flag value are correct.
- Difference: a no-duel *sub-area* (e.g. an inn/arena volume carrying
  AREA_FLAG_DUEL) embedded inside a zone whose row lacks the flag would not bar
  dueling in the port. Major cities are themselves flagged zone rows, so the
  common case is preserved; the gap is the inner sub-areas. No level-≤12 or
  currently-shipped content depends on this.
- Suggested fix: track and pass the player's current AreaId (the finer
  AreaTable id) to the duel gate rather than the zone id.
- Resolution: FIXED — the gate now reads each player's fine-grained AreaTable id (the terrain area
  under their feet) rather than the coarse zone id the client last sent in `CMSG_ZONEUPDATE`.
  Unambiguous in the oracle: `SpellEffects.cpp:4243`/`:4250` call
  `GetAreaEntryByAreaID(caster->GetAreaId())`, and `Object.cpp:1257-1260` shows `GetAreaId()` is
  `GetTerrain()->GetAreaId(x, y, z)` while `GetZoneId()` is a separate function. `AREA_FLAG_DUEL`
  checked by number as `0x00000040` (`DBCEnums.h:67`). An inner sub-area — an inn, a barracks, a
  flight-master platform — carries its own AreaTable row whose duel flag is independent of the zone
  row it hangs off.
  The premise caveat resolved without needing a shared file: `world.sim.height` and `world.sim.map`
  are disjoint fields, so `area_at` borrows cleanly beside the existing reads.
  Pinned by `the_no_duel_gate_reads_the_area_id_not_the_zone_id`, seen RED with the production gate
  reverted to the zone id; both fixture guards pass in the RED run, so the test is not vacuous.
- Deployment note, bug-for-bug and flagged rather than worked around: with no extracted `.map` tiles
  the area resolves to 0 and dueling is permitted everywhere, where the zone gate previously worked
  map-less. Upstream has the identical dependency.
- Resolution: not an upstream bug. Area resolution needs the extracted `.map` tiles in both; with
  them the gate reads the area flag as upstream does. A deployment requirement, no code change and
  no UPSTREAM_BUGS entry.

## F2: create-item does not clamp/split a rolled count above max stack [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp:1975-2017 (`DoCreateItem`) clamps
  `num_to_add` to `pProto->Stackable`, then `CanStoreNewItem` spreads the
  remainder across additional slots and reduces by `no_space` on a full bag.
- Rust: crates/world-core/src/world.rs:13863-13883 (CREATE_ITEM arm) →
  `give_item` → `give_item_at` (world.rs:27589-27667). The stack-onto branch
  honors `stack_size` (count + existing <= stack), but the new-slot branch
  (27636-27667) stores the full rolled `count` into a single fresh slot with no
  clamp to the item's max stack and no multi-slot split.
- Difference: a create-item spell whose rolled `damage` exceeds the target
  item's max stack would yield one over-sized stack instead of a clamped/split
  result. The conjure spells in the shipped content roll counts at or below the
  conjured item's stack size, so this does not trigger today; it is an edge in
  the general handler.
- Suggested fix: clamp the create count to the prototype stack size and split
  the overflow into additional free slots (the C++ `CanStoreNewItem` behavior).
- Resolution: NOT A DIVERGENCE on the create-item path — but the ledger names the WRONG MECHANISM,
  so the correction is recorded here rather than the citation being copied forward.
  UPSTREAM CLAMPS, IT DOES NOT SPLIT. `Spell::DoCreateItem` (SpellEffects.cpp:1975-1980) is
  `uint32 num_to_add = damage; if (num_to_add < 1) num_to_add = 1; if (num_to_add >
  pProto->Stackable) num_to_add = pProto->Stackable;` — the surplus is never created at all, and only
  then does it call `CanStoreNewItem` (:1991) / `StoreNewItem` (:2017).
  THE PORT ALREADY CLAMPS, the same way and in the same place: `create_item_count`
  (crates/world-core/src/world.rs:69294) is `let at_least_one = rolled.max(1); match stack_size {
  Some(stack) => at_least_one.min(stack), None => at_least_one }`, carrying the provenance tag
  `upstream: ... Spell::DoCreateItem (:1975-1980)`, and it is applied at the `CREATE_ITEM` effect arm
  at world.rs:24718 (`let count = create_item_count(rolled, stack_size);`) before `give_item`. The
  `None` arm passes the rolled count through deliberately, because upstream refuses a prototype-less
  entry outright with `EQUIP_ERR_ITEM_NOT_FOUND` and here that becomes a downstream grant failure.
  Pinned by `a_create_item_effect_never_makes_more_than_one_full_stack` (world.rs:73746), which
  covers every boundary: `(5, Some(20)) -> 5`, `(30, Some(20)) -> 20`, `(4, Some(1)) -> 1`,
  `(0, Some(20)) -> 1`, `(0, Some(1)) -> 1`, `(30, None) -> 30`, `(0, None) -> 1`.
  LEDGER CORRECTION: the row cites the `give_item_at` new-slot split (`let max_stack =
  stack_size.max(1) ... let chunk = remaining.min(max_stack)`, now world.rs:59569-59582). That code
  does exist, but it is UNREACHABLE from `EffectCreateItem` because of the clamp at :24718; it serves
  the general store paths (quest rewards, loot), where splitting across slots is the correct
  `_CanStoreItem` behaviour. The finding's own defect is closed; the mechanism recorded against it
  was the wrong one.
- Note 2026-08-03 (NEW, not part of this finding, needs its own row): that same `give_item_at` split
  loop is NON-ATOMIC where upstream is atomic. Upstream computes the whole `dest` up front and, on
  failure, `DoCreateItem` returns having created nothing (SpellEffects.cpp:1992-2012). The port
  commits each chunk inside the loop via `persist_new_item` and only then bails with
  `Err(inventory::fail::INVENTORY_FULL)` (world.rs:59578-59580), so a multi-stack grant that runs out
  of room leaves the earlier stacks in the bag AND reports a full inventory. Flagged for a
  maintainer; NOT closed here.
- Note update 2026-08-03: **that atomicity gap is now fixed**, landed with
  `quests__Quest_reward_math#F2` because it is the same defect in the same function — placement was
  decided in one place and executed in another, and the executor could fail after side effects.
  `give_item_at` is now plan-then-apply: `store_new_item_plan` (`world.rs:59597`, the `_CanStoreItem`
  port) computes every destination up front and returns a refusal code if the whole grant cannot be
  placed, and `apply_new_item_plan` (`:59717`) is infallible by construction. Pinned by
  `a_grant_too_big_for_the_free_slots_creates_nothing_at_all`, whose RED against unfixed code was
  `left: 20, right: 0` — "upstream creates the item only after the whole destination is known".
  No separate ledger row was ever minted for this note, and none is needed now: it is closed under
  the finding that fixed it.

# Acknowledged divergences
- Permanent enchant (53): crates/world-core/src/world.rs:19162-19222 mirrors
  `EffectEnchantItemPerm` — resolves the enchant from `EffectMiscValue`, skips
  on 0/unknown, writes the PERM slot id field (22), recomputes worn stats
  (equivalent to the C++ ApplyEnchantment(false)+SetEnchantment+ApplyEnchantment(true)
  remove/re-apply), levels the craft skill, and persists. The trade-slot
  owner-differs case is split off into `try_trade_enchant`/`apply_trade_enchant`
  (world.rs:12071-12123), which correctly lays the enchant on the partner
  (item owner), matching the C++ `item_owner = itemTarget->GetOwner()` path.
  The GM trade-log (`sLog.outCommand`) is intentionally absent (sLog idiom).
- Temporary enchant (54): world.rs:19224-19274. Duration math matches the
  reference exactly: `damage > 0 ? damage : 3600` seconds (effect base value
  via `effect_count`/`effect_value`), field write at temp slot (id field 25,
  duration field 26 = `duration*1000` ms, charges 27). The enchant-time packet
  `send_item_enchant` (world.rs:19279-19305) matches
  `SendItemEnchantTimeUpdate`: itemGuid(8), slot=1(4), duration in seconds(4),
  ownerGuid(8); opcode 0x1EB. Verified against ItemHandler.cpp:1014-1023 and
  Player.cpp:11386 (the `/1000` seconds conversion).
- Create-item (24): world.rs:13863-13883 — `EffectMiscValue`/`EffectItemType`
  resolution, count from `effect_count(...).max(1)` (matches `num_to_add < 1 ->
  1`), inventory-fail propagation, and the `UpdateCraftSkill` on success.
- Open-lock GO side (33/59): world.rs:28651-28708 — DOOR/BUTTON/QUESTGIVER/
  SPELL_FOCUS/GOOBER route to GameObject::Use (matching `Spell::SendLoot`),
  the lock-way skill requirement + one skill-up per spawn
  (`go_skillups`/IsInSkillupList), and the chest loot window.
- Duel (83): world.rs:12683-12758 — duel-in-progress guard, AREA_FLAG_DUEL
  gate (0x40), ignore-list refusal, arbiter midpoint, the duel-arbiter field
  update, the duel-info pair, and the flag GO spawn. `SMSG_DUEL_REQUESTED`
  carries arbiter-guid then caster-guid, matching the upstream send order
  (the typed-crate field names are mislabeled; the comment notes it).

# Deferred (tracked)
- Open-lock *item* side (lockboxes / Pick Lock): the C++ `EffectOpenLock`
  itemTarget branch (SpellEffects.cpp:2258-2268) is not handled; the dispatch
  passes `target` (a GO/creature guid) to `open_lock`, which only matches
  `Entity::GameObject`. KNOWN and the doc comment (world.rs:28651-28652)
  declare this deferred: "locked items wait on content that uses them — Pick
  Lock arrives at level 16." Not a finding.
- EffectAddHonor (45): M4I_AUDIT.md line 49 lists ADD_HONOR -> #M7 honor.
  Falls to `log_unported_effect`. Not a finding.

# Ledger & tag discrepancies
- EffectProspecting does not exist in the Classic reference (no symbol in
  SpellEffects.cpp). The slice listing it is spurious; nothing to port.
- EffectEnchantHeldItem (92), EffectDisEnchant (99), EffectFeedPet (101),
  EffectSummonChangeItem (34) are present in the C++ but unimplemented in the
  port and **not** claimed shipped by KNOWN. They are outside the partial
  port's audited surface (none is exercised by the level-≤12 spell set the
  M4.i audit scopes), so they are absences rather than divergences. Flag for
  the ledger only: these four item-side effects have no provenance tag and no
  named owner/task; if any future content needs them (e.g. disenchant/feed-pet
  professions, conjured-item refresh) they should be tracked explicitly rather
  than relying on the M4.i scope note.
- All provenance tags inspected in this slice point at the correct C++ symbol
  (EffectCreateItem, EffectEnchantItemPerm/Tmp, EffectDuel, EffectOpenLock,
  SendItemEnchantTimeUpdate). No mis-tagged constants found; every constant
  (22, 25, 0x40, 0x1EB, slot indices) was checked against the upstream header
  line and matches.

# Out of scope
- None encountered (no Eluna/PlayerBot/SOAP/AHBot/Anticheat/extractor symbols
  in this slice; the `#ifdef BUILD_ELUNA` OnDuelRequest hook at
  SpellEffects.cpp:4312 is correctly absent from the port).

# Coverage
- C++ symbols in slice: 11 named (one, EffectProspecting, does not exist).
  Mapped via tags/implementation: EffectCreateItem(DoCreateItem),
  EffectEnchantItemPerm, EffectEnchantItemTmp, EffectOpenLock(GO side),
  EffectDuel — 5 implemented and audited byte/behavior-for-behavior.
  Unimplemented (not claimed shipped, out of audited surface):
  EffectEnchantHeldItem(92), EffectDisEnchant(99), EffectFeedPet(101),
  EffectSummonChangeItem(34), EffectAddHonor(45). Deferred-tracked:
  EffectOpenLock item side, EffectAddHonor.
- Delegated (wow_srp/gtker): none; the enchant-time and update-object writes
  are hand-rolled raw lanes (raw::values_update + the SMSG_ITEM_ENCHANT_TIME_UPDATE
  body). No golden byte test pins the enchant field layout or the
  enchant-time packet directly; only trade::tests::extended_update_carries_
  enchant_and_random_property exercises an adjacent path. A golden test for the
  temp-enchant field triple (id/duration/charges at 25/26/27) and the 0x1EB
  body would be a worthwhile (minor) addition — not a divergence.
- Tests run: `cargo nextest run -p world-core enchant` -> 1 passed
  (trade extended-update). No create_item/open_lock/duel-named tests exist.
