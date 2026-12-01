---
area: entities
slice: entities__Item — Item::Create, SetState/ITEM_CHANGED, enchantment slots (Set/Get/Clear, PERM/TEMP/PROP layout), SetBinding/IsSoulBound, CanBeTraded, IsBoundByEnchant, spell charges, ITEM_FIELD_* create block (excl. UpdateDuration)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
rechecked: 2026-08-06 (fourth pass: F5 FIXED — `item_object` deleted, `item_block` is the only item-create builder and the three mid-session create senders emit a raw body via the new `wire::values_block`, so fields 25/26/27 and 31/34/37 ride every create; F1 PROP slots FIXED, F2 FIXED; F4 PARTIAL)
status: PARTIAL
---

> **2026-08-01 re-check note.** The Rust line references below are stale: `item_mask`,
> `item_block`, `item_raw_fields` and `item_object` were moved out of `crates/world-core/src/update.rs`
> into `crates/world-core/src/update/player_create.rs`; `visible_item_update` / `new_item_update` /
> `unplaced_item_update` live in `crates/world-core/src/update/field_updates.rs`. `update.rs` is now
> the module root (re-exports + `mod tests`). Every claim below was re-verified against the oracle
> and against the code as it stands today; see the per-finding `Resolution:` lines.

# Summary
The implemented item surface is largely faithful: the create-block field set and indices
(OWNER, CONTAINED, STACK_COUNT, SPELL_CHARGES, DURABILITY/MAXDURABILITY, DURATION,
RANDOM_PROPERTIES_ID) match the C++ `Item::Create` values and the 1.12 `UpdateFields.h`
offsets (OBJECT_END=0x06; ITEM_FIELD_ENCHANTMENT=0x16=22 confirmed against the perm-enchant
write at world.rs:20159). Soulbound / binding / `CanBeTraded` / `IsBoundByEnchant` / per-instance
charges-remaining are absent but explicitly DEFERRED (schema-blocked) in KNOWN, so not findings.
The one real divergence is that `ITEM_FIELD_ENCHANTMENT` is never written into the item *object*
create-block: a permanent or temporary enchant, and the random-property PROP enchant slots, are
all absent from the create the client receives at login / first-sight. The enchant is only pushed
when freshly applied in-world (a transient `values_update`), so it is lost across re-login on the
item object. This is the C++↔Rust gap in the slice. No golden byte test pins the item create block.

**2026-08-01 re-check.** F1 is now two-thirds landed by intervening work: the perm slot (field 22)
rides `item_mask`, and the temp slot (25/26/27) rides the login create's raw patch. Only the three
PROP slots (31/34/37) remain missing, and they are blocked on `OwnedItem` carrying the resolved
random-property enchant ids (F1's blocked-change request, shared with F2). F3 is fixed — a
field-level pin now guards the item create-block layout. Two new findings were opened by the
re-check: F4 (`visible_item_update` zeroes the perm enchant and the suffix on every equip) and F5
(the typed `item_object` create path drops the temp enchant the login path carries). The old F1 claim
that the create block hardcodes the perm-enchant glow to 0 in `PLAYER_VISIBLE_ITEM` is **overtaken**
— the create passes `item.perm_enchant` (`update/player_create.rs:647`); it is the *partial* update
that zeroes it, which is F4.

**2026-08-01, second pass (F4/F5 fixer).** Both red transcripts re-derived from scratch against the
tree rather than trusted. F4 is now PARTIAL: the `SetVisibleItemSlot` field mapping exists once
(`visible_item_fields`, `update/field_updates.rs:470`), is faithful to both of the reference's arms,
is pinned by three tests including a `UpdateFields.h` layout pin, and the *create* path is wired to
it (which also removed the last `creator = 0` hardcode). The *partial-update* arm — the actually
observable bug — remains open because all three call sites are in `world.rs`; the exact patch is
spelled out under F4. F5 remains open and its blockage is now proven at the crate level (every
generic update-mask setter is `pub(crate)`; `Object` has no raw variant), with the assembly change
spelled out under F5.

**2026-08-01, third pass (PROP-slot fixer).** F1's last third and F2 are **FIXED**: the login create
block now carries `PROP_ENCHANTMENT_SLOT_0..2` (fields 31/34/37), resolved from
`ItemRandomProperties.dbc` where the `&Dbc` already is — inside `create_player` — rather than by
adding a field to `OwnedItem`. That collapses the "three-file blocked change" recorded by the second
pass into one file (`update/player_create.rs`) and leaves `OwnedItem`, `world.rs` and
`field_updates.rs` untouched: upstream itself re-reads the ids from `sItemRandomPropertiesStore`
every time it sets them, so re-deriving them at create is the faithful shape, not a shortcut. The
red transcript was re-derived from scratch against the tree before the fix. The remaining item gaps
in this slice are unchanged: F4's partial-update arm and F5's typed `item_object` path (which is the
one path the PROP ids still do not reach).

# Findings

## F1: ITEM_FIELD_ENCHANTMENT omitted from the item create-block (perm + temp + random-property slots) [severity: major]
- C++: `Item.cpp:209` (`Item::Create`) leaves enchant fields zero, BUT a loaded item is populated
  by `Item::LoadFromDB` → `_LoadIntoDataField` before the create block is built, so
  `Object::BuildCreateUpdateBlockForPlayer` emits the live `ITEM_FIELD_ENCHANTMENT` slots. Perm
  enchant is slot 0 (`PERM_ENCHANTMENT_SLOT`, field 22), temp is slot 1 (field 25), and
  `Item::SetItemRandomProperties` (`Item.cpp:678`, called from `CreateItem`) writes the three
  `PROP_ENCHANTMENT_SLOT_0..2` slots (fields 31/34/37) from `ItemRandomPropertiesEntry::enchant_id`.
- Rust: `crates/world-core/src/update.rs:552` (`item_mask`) — the builder sets owner, contained,
  stack_count, random_properties_id, spell_charges, durability/maxdurability, duration only. No
  `set_item_*_enchant`; the typed `UpdateItem` builder is not asked for any `ITEM_FIELD_ENCHANTMENT`
  slot. `item_block`/`item_object` (the login + new-item paths, update.rs:485/1495/1517) inherit
  this. The perm-enchant field (index 22) is written ONLY by the live enchant action
  (`set_permanent_enchant`, world.rs:20157-20184 via `raw::values_update`), never at create.
- Difference: a player logging in with an enchanted weapon (e.g. Crusader, or a "+Strength" perm
  enchant) gets an item object whose `ITEM_FIELD_ENCHANTMENT` is all-zero — the inventory/bag
  tooltip's green enchant line is missing, and a random-property item's "of the Bear" suffix
  enchant slots (PROP_*) are absent on the object even though the server-side stat bonus is applied
  (`item_extra_bonus`/`enchant_stats`). Concrete repro: enchant a weapon in-world (tooltip shows the
  line via the transient values_update at world.rs:20182), then relog → the create block omits the
  enchant and the tooltip line is gone until another values_update happens. The worn-glow for temp
  enchants survives because it rides `PLAYER_VISIBLE_ITEM` (update.rs:380), but the *perm* glow does
  not (that array hardcodes slot 0 = perm = 0, line 380), and the item-tooltip enchant for both
  perm and temp is on `ITEM_FIELD_ENCHANTMENT`, which is never sent at create.
- Suggested fix: have `item_mask` populate the `ITEM_FIELD_ENCHANTMENT` perm slot from
  `item.perm_enchant`, the temp slot (id + remaining duration) from `item.temp_enchant`, and the
  three PROP slots from the resolved random-property enchant ids — mirroring
  `_LoadIntoDataField` + `SetItemRandomProperties`. Do NOT apply.
- **Oracle re-verification (2026-08-01).** All field indices in this finding confirmed against
  `classic/src/game/Entities/UpdateFields.h` (`ITEM_FIELD_ENCHANTMENT = OBJECT_END + 0x10`, and
  `OBJECT_END = 0x06`, so 22; `count=21` = `MAX_ENCHANTMENT_SLOT`(7) × `MAX_ENCHANTMENT_OFFSET`(3))
  and `classic/src/game/Entities/Item.h:139-159` (`PERM_ENCHANTMENT_SLOT=0`, `TEMP_ENCHANTMENT_SLOT=1`,
  `PROP_ENCHANTMENT_SLOT_0..2 = 3..5`) → perm id = 22, temp id = 25, PROP ids = 31/34/37. The typed
  builder's own index was checked, not its name: `wow_world_messages-0.3.0`
  `helper/vanilla/update_mask/impls.rs:68` has `set_item_enchantment → set_int(22, v)`,
  `set_item_random_properties_id → set_int(44, v)`, `set_item_spell_charges → set_int(16, v)`,
  `set_item_flags → set_int(21, v)` — all correct. `Item::SetItemRandomProperties`
  (`Item.cpp:678-695`) and `Item::LoadFromDB`'s
  `_LoadIntoDataField(fields[7], ITEM_FIELD_ENCHANTMENT, MAX_ENCHANTMENT_SLOT * MAX_ENCHANTMENT_OFFSET)`
  (`Item.cpp:469`) both re-read as described.
- **Resolution: PARTIAL — two of three slots already landed, the third is blocked.**
  - Perm slot (field 22): **already fixed** by later work, `crates/world-core/src/update/player_create.rs:896-902`
    (`item_mask` → `set_item_enchantment(item.perm_enchant)`). Now pinned by a regression test —
    `crates/world-core/src/update.rs:1608` `item_create_block_carries_the_enchant_and_property_fields`.
  - Temp slot (fields 25/26/27): **already fixed** for the login create only, via the raw patch
    `item_raw_fields` at `crates/world-core/src/update/player_create.rs:838-859`, applied by
    `item_block` (`player_create.rs:824`), which is the path `create_player` uses
    (`player_create.rs:778`). It is *not* applied on the typed `item_object` path — see the new
    finding F5 below.
  - PROP slots (fields 31/34/37): **FIXED (2026-08-01, third pass).** Resolution below.

**Resolution (PROP slots): FIXED — the login create block now carries
`PROP_ENCHANTMENT_SLOT_0..2`.** The blocker recorded below ("`item_mask` has no `&Dbc`") dissolved
once the resolution was moved to the *create* rather than to the item entity: `create_player`
already holds a `&Dbc` (it passes one to `free_profession_points`), and the PROP slots can only ride
the raw patch anyway, so nothing outside `update/player_create.rs` had to move.
- `crates/world-core/src/update/player_create.rs:892` — new `prop_enchants(dbc, random_prop)`
  destructures `Dbc::random_property_enchants`'s `[u32; 5]` and returns only the **first three**
  columns, replicating `for i = PROP_ENCHANTMENT_SLOT_0; i < PROP_ENCHANTMENT_SLOT_0 + 3` exactly
  (`PROP_ENCHANTMENT_SLOT_3` stays unwritten, as in classic). A zero/unknown property resolves to
  `[0; 3]`, which is the same no-op as upstream's `if (!randomPropId) return;`.
- `crates/world-core/src/update/player_create.rs:853` — `item_raw_fields(item, prop_enchants)`
  emits `(31, id)` / `(34, id)` / `(37, id)` for each **non-zero** id, ahead of the temp-enchant
  triple it already carried. Only the ids are emitted: `SetItemRandomProperties` passes duration 0
  and charges 0, and a zero-valued set is a no-op on a fresh object upstream, so fields 32/33 stay
  out of the mask.
- `crates/world-core/src/update/player_create.rs:815` — `item_block` takes the resolved `[u32; 3]`;
  `crates/world-core/src/update/player_create.rs:775` — `create_player` resolves it per item.
- Test (wire-level, no DBC needed): `crates/world-core/src/update/player_create.rs:1081`
  `item_create_block_carries_the_random_property_enchant_slots` strips the create block's header
  (kind byte + packed guid + object-type byte + the 5-byte `UPDATEFLAG_ALL` movement block), decodes
  the values block field by field, and pins 44 = the property id, 31/34 = the two resolved enchant
  ids, and 37/32/33 = absent. Red/green transcripts below.
- Field indices re-derived from the oracle for this pass, by number: `UpdateFields.h:31`
  `OBJECT_END = 0x06`, `UpdateFields.h:48` `ITEM_FIELD_ENCHANTMENT = OBJECT_END + 0x10` → 22;
  `Item.h:143-145` `PROP_ENCHANTMENT_SLOT_0..2 = 3..5`; `Item.h:159` `MAX_ENCHANTMENT_OFFSET 3` →
  22 + 3×3 = 31, 22 + 4×3 = 34, 22 + 5×3 = 37.
- Still **not** on the typed `item_object` path (an in-world create: trade receipt, mail take,
  buyback clone) — that is F5's blockage, and F5 already records that fixing it lands the PROP slots
  on both paths at once. `wow_world_messages`' `UpdateItem` builder was re-checked by index this
  pass: `set_item_enchantment → set_int(22)` is its only enchant setter and every generic
  `set_int`/`from_inners` is `pub(crate)`, so fields 31/34/37 are unreachable from the typed mask.
#### F1 blocked-change request — SUPERSEDED by the resolution above (kept for the record)
`item_mask` has no `&Dbc` in scope and no caller can supply one without changing
`update/field_updates.rs` (`new_item_update`, `new_bag_item_update`, `unplaced_item_update`) and
their three `world.rs` call sites. The clean shape is to resolve the ids once at load, as
`enchant_stats` already is:
1. `crates/world-core/src/entities/item.rs`: add to `OwnedItem` (and to `ItemInstanceData`, which
   `build_owned_item` at `entities/item.rs:345-390` copies from) a
   ```rust
   /// The rolled random property's per-slot enchant ids, resolved from `ItemRandomProperties.dbc`
   /// at load; `[0; 3]` for a plain item.
   /// upstream: classic/src/game/Entities/Item.cpp `Item::SetItemRandomProperties`
   pub prop_enchants: [u32; 3],
   ```
   plus `prop_enchants: [0; 3]` in `OwnedItem::test_dummy` (`entities/item.rs:456`).
2. `crates/world-core/src/world.rs`: fill it wherever `enchant_stats` is computed — the same place
   that already calls `self.sim.dbc.random_property_enchants(random_prop)` (`world.rs:35880`, inside
   `item_extra_bonus`; the loader that builds `ItemInstanceData` is the natural owner). Take the
   first three entries of the returned `[u32; 5]` (upstream writes exactly
   `PROP_ENCHANTMENT_SLOT_0 .. PROP_ENCHANTMENT_SLOT_0 + 3`, i.e. three slots — the 4th
   `PROP_ENCHANTMENT_SLOT_3` is never written by `SetItemRandomProperties` in classic; replicate
   that, do not widen it).
3. `crates/world-core/src/update/player_create.rs`: extend `item_raw_fields` (the raw patch is the
   only seam — `wow_world_messages`' `set_int` is `pub(crate)`, so the typed `UpdateItem` builder
   cannot name fields 31/34/37) with
   ```rust
   /// upstream: classic/src/game/Entities/Item.cpp `Item::SetItemRandomProperties`
   const PROP_ENCHANT_IDS: [u16; 3] = [31, 34, 37];
   ```
   emitting `(field, id)` for each non-zero id. Note this only reaches the login/`item_block` path;
   the typed `item_object` path needs F5 fixed first to carry raw fields at all.
Test to add once applied: extend `item_create_block_carries_the_enchant_and_property_fields`
(`crates/world-core/src/update.rs:1608`) with `assert_eq!(word(31), …)` / `word(34)` / `word(37)` —
that assertion is exactly the red transcript recorded below.

#### Red transcript (PROP slots, against the tree as it stands)
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(item_create_block_carries_the_enchant_and_property_fields)'
        FAIL [   0.002s] (1/1) world-core update::tests::item_create_block_carries_the_enchant_and_property_fields
    thread 'update::tests::item_create_block_carries_the_enchant_and_property_fields' (3160270) panicked at crates/world-core/src/update.rs:1649:9:
    assertion `left == right` failed: PROP_ENCHANTMENT_SLOT_0 id
      left: None
     right: Some(1)
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1057 skipped
```
(The same run passes every other assertion — owner 6, contained 8, stack 14, durability 46/47,
random-properties-id 44 and perm-enchant 22 — which is what establishes that the perm slot half of
F1 is genuinely landed and that the harness reads the real create block.)

#### Red transcript (PROP slots, re-derived 2026-08-01 third pass, against the login create path)
The probe is the committed test in its pre-fix form: `item_block(&item, owner, owner)` for an item
with `random_prop = 863`, decoded field by field.
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(item_create_block_carries_the_random_property_enchant_slots)'
        FAIL [   0.002s] (1/1) world-core update::player_create::tests::item_create_block_carries_the_random_property_enchant_slots
    thread 'update::player_create::tests::item_create_block_carries_the_random_property_enchant_slots' (2219090) panicked at crates/world-core/src/update/player_create.rs:1065:9:
    assertion `left == right` failed: PROP_ENCHANTMENT_SLOT_0 id
      left: None
     right: Some(1503)
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1142 skipped
```
(`ITEM_FIELD_RANDOM_PROPERTIES_ID` = 44 asserts green in the same run, which is what proves the
decoder reads the real create block and that the gap is the PROP slots alone.)

#### Green transcript (PROP slots, after the fix)
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(item_create_block)'
        PASS [   0.002s] (1/2) world-core update::tests::item_create_block_carries_the_enchant_and_property_fields
        PASS [   0.002s] (2/2) world-core update::player_create::tests::item_create_block_carries_the_random_property_enchant_slots
     Summary [   0.003s] 2 tests run: 2 passed, 1141 skipped
```

## F2: random-property create writes RANDOM_PROPERTIES_ID but not the PROP enchant slots [severity: minor]
- C++: `Item.cpp:678` (`SetItemRandomProperties`) writes `ITEM_FIELD_RANDOM_PROPERTIES_ID` AND the
  three `PROP_ENCHANTMENT_SLOT_0..2` enchant ids (`SetEnchantment(EnchantmentSlot(i), enchant_id[..])`).
- Rust: `crates/world-core/src/update.rs:586-588` sets only `set_item_random_properties_id`. (This is
  the create-block facet of F1; called out separately because it is also missing from the
  in-memory random-property model — `OwnedItem` keeps `random_prop` but never the resolved per-slot
  enchant ids, so there is nothing to emit even if F1's builder were added.)
- Difference: the suffix's enchant slots are not on the wire; the client renders the suffix from
  RANDOM_PROPERTIES_ID's DBC lookup so the displayed name is correct, but the per-slot enchant
  visual/state the PROP slots carry is absent. Server-side stats are correct (folded via
  `item_extra_bonus`).
- Suggested fix: resolve the random-property enchant ids when loading the item (as
  `item_extra_bonus` already iterates `dbc.random_property_enchants`) and emit them in the PROP
  enchant slots alongside F1's fix. Do NOT apply.
- Resolution: **OPEN — same blocker as F1** (this finding is the in-memory-model half of it). The
  change is spelled out under "F1 blocked-change request" above; both are resolved by the same
  three-file edit. Re-verified 2026-08-01: `update/player_create.rs:903-907` still sets only
  `set_item_random_properties_id`; `OwnedItem` (`entities/item.rs:77-202`) still has `random_prop`
  and no per-slot enchant ids. The *server-side* effect of the PROP slots is already complete and
  faithful — `world.rs:35880` folds their stats into `item_extra_bonus`, and `world.rs:44859` casts
  their `ITEM_ENCHANTMENT_TYPE_EQUIP_SPELL` arms — so the gap is wire-only.
- **Resolution (2026-08-01, third pass): FIXED — same change as F1's PROP half, one seam.**
  `crates/world-core/src/update/player_create.rs:892` `prop_enchants` +
  `crates/world-core/src/update/player_create.rs:853` `item_raw_fields` now put the resolved
  `PROP_ENCHANTMENT_SLOT_0..2` ids (fields 31/34/37) on the wire next to
  `ITEM_FIELD_RANDOM_PROPERTIES_ID`. The "in-memory model" half of this finding turned out **not**
  to need a new `OwnedItem` field: upstream itself re-reads the ids from
  `sItemRandomPropertiesStore` (`Item::SetItemRandomProperties`), and the create block is the only
  consumer, so resolving them from `item.random_prop` where the `&Dbc` already is (`create_player`)
  is the faithful and smaller shape. `OwnedItem` is unchanged. Pinned by
  `item_create_block_carries_the_random_property_enchant_slots`
  (`crates/world-core/src/update/player_create.rs:1081`); transcripts under F1.
  Unchanged caveat: the typed `item_object` path still cannot carry them (F5).

## F3: no golden byte test pins the item create-block layout [severity: minor]
- C++: n/a (the wire layout is the contract).
- Rust: `crates/world-core/src/update.rs` `item_object`/`item_mask` have no byte-level test;
  `mod tests` (update.rs:2233+) covers creature/virtual-item indices but not item create. The slice
  delegates the field layout to the typed `wow_world_messages` `UpdateItem` builder, but the field
  *selection* (which fields enter the mask, and — once F1 is fixed — the enchant slot offsets) is
  hand-chosen here and unverified by a golden test.
- Difference: a future change to the enchant-slot offsets (the documented MOVEFLAG_ONTRANSPORT-class
  risk for hand-indexed fields) would not be caught. The enchant fields are not movement/auth, so
  minor.
- Suggested fix: add a golden test asserting the item create-block bytes for a plain item and an
  enchanted/random-property item once F1/F2 land. Do NOT apply.
- Resolution: **FIXED** — `crates/world-core/src/update.rs:1568` adds a `values_block_fields`
  decoder (block-count byte → mask words → one word per set bit) and
  `crates/world-core/src/update.rs:1608`
  `item_create_block_carries_the_enchant_and_property_fields` pins the item create block field by
  field against `UpdateFields.h`: OWNER=6, CONTAINED=8, `STACK_COUNT`=14, DURATION=15,
  `SPELL_CHARGES`=16 (`-1` → `0xFFFF_FFFF`), `ENCHANTMENT`+`PERM_ENCHANTMENT_SLOT`=22,
  `PROPERTY_SEED`=43 (asserted *absent*, matching `Item::Create`), `RANDOM_PROPERTIES_ID`=44,
  DURABILITY=46, MAXDURABILITY=47. A hand-indexed offset change now fails the test. The `TEMP_*`
  and `PROP_*` slot assertions are deliberately omitted from the committed test (they would be
  permanently red until F1/F5 land); their red transcripts are recorded under F1 and F5.

## F4: `visible_item_update` drops the perm enchant and the random property [severity: major] (new, 2026-08-01)
- C++: `Player::SetVisibleItemSlot` (`classic/src/game/Entities/Player.cpp:10265-10294`) writes, per
  equipment slot: the item's `ITEM_FIELD_CREATOR` guid, its entry, **both** inspected enchant slots
  (`for i < MAX_INSPECTED_ENCHANTMENT_SLOT: SetUInt32Value(VisibleBase + 1 + i,
  pItem->GetEnchantmentId(EnchantmentSlot(i)))` — i.e. perm **and** temp), the random property id
  and the suffix factor. It is called from `Player::EquipItem` / `SetVisibleItemSlot` on every
  equip, unequip and enchant change, so the public gear words always mirror the item.
- Rust: `crates/world-core/src/update/field_updates.rs:462-491` (`visible_item_update`) takes only
  `(owner, slot, entry, temp_enchant)` and hardcodes `enchants: [0, temp_enchant]`,
  `random_property_id: 0`, `creator: Guid::new(0)`. The *create* block is correct
  (`update/player_create.rs:640-657` passes `item.perm_enchant` and `item.random_prop`) — so this is
  a create-vs-partial-update mismatch, not the create-block bug the old F1 text described at
  "update.rs:380" (that claim is **overtaken**: the create no longer hardcodes slot 0 to 0).
- Difference: equipping (or unequipping and re-equipping, or letting a temp enchant expire on) a
  permanently-enchanted or randomly-suffixed weapon sends observers a `PLAYER_VISIBLE_ITEM_x`
  partial that **zeroes** the perm-enchant word and the suffix word the create had set. The perm
  enchant glow disappears for everyone nearby, and an inspecting player stops seeing "of the …" on
  that slot, until the wearer's next full create. The three call sites are `world.rs:36030` (temp
  enchant applied), `world.rs:36114` (temp enchant expired → clears everything, including the perm
  word) and `world.rs:44960` (gear refresh after equip/unequip).
- Suggested fix: widen `visible_item_update` to take the `&OwnedItem` (or a
  `(entry, perm_enchant, temp_enchant, random_prop, creator)` tuple) and fill all four words as
  `SetVisibleItemSlot` does, including `creator`. `world.rs:36114`'s clear path must pass the item's
  *live* perm enchant and random property, not zeros — upstream's clear-to-zero arm only runs when
  the slot has **no item** (`pItem == nullptr`), never when a temp enchant merely expired.
- **Resolution: PARTIAL (2026-08-01, second pass).** The `SetVisibleItemSlot` field mapping now
  exists once, is faithful to both of the reference's arms, and the *create* path is wired to it;
  the three *partial-update* call sites still cannot reach it because they live in `world.rs`.
  - `crates/world-core/src/update/field_updates.rs:470` — new
    `visible_item_fields(item: Option<&OwnedItem>) -> VisibleItem`: creator guid, entry, **both**
    `MAX_INSPECTED_ENCHANTMENT_SLOT` slots (perm then temp), the random property id and the suffix
    factor; `None` is the reference's `pItem == nullptr` arm and is the *only* thing that zeroes the
    words. Tagged `upstream: classic/src/game/Entities/Player.cpp \`Player::SetVisibleItemSlot\``.
  - `crates/world-core/src/update/player_create.rs:632-644` — the create block's
    `PLAYER_VISIBLE_ITEM_x` loop now goes through that one mapping instead of open-coding the
    struct, which also drops the last `creator: Guid::new(0)` hardcode (the old
    "creator is 0 — not loaded yet" comment is stale: `OwnedItem::creator` has existed since the
    mail-letter work, `player_create.rs:934`).
  - Tests: `field_updates.rs:694` `visible_item_fields_mirror_the_worn_item`,
    `field_updates.rs:730` `visible_item_fields_zero_an_empty_slot` (the null arm), and
    `field_updates.rs:768` `visible_item_partial_matches_the_reference_field_layout`, which pins the
    wire layout against `UpdateFields.h`: `PLAYER_VISIBLE_ITEM_1_CREATOR` = `0x46 + UNIT_END`(188) =
    258, `MAX_VISIBLE_ITEM_OFFSET` = 12 (slot 15 → base 438), entry at +2, the two inspected enchant
    slots at +3/+4 (`VisibleBase + 1 + i`), `..._PROPERTIES` at +10 and `..._PAD` (where
    `SetVisibleItemSlot` writes the suffix factor) at +11.
- Resolution: FIXED (2026-08-02). The blocked-change request below was applied in full — all
  five items, exactly as written.
  - `crates/world-core/src/update.rs:72` — `visible_item_fields` is exported from `crate::update`.
  - `crates/world-core/src/update/field_updates.rs:503` — `visible_item_update(owner, slot, gear:
    VisibleItem)`; the four hardcoded words are gone and every caller goes through
    `visible_item_fields`, the one `SetVisibleItemSlot` mapping the create block already used.
  - `crates/world-core/src/world.rs:37323` (`enchant_item_temporary`) builds the words from the
    item it just enchanted; `crates/world-core/src/world.rs:37402` (`tick_temp_enchants`) drops
    `item.entry` from the collected tuple and re-reads the slot from the *live* item after clearing
    the enchant — an expiry rewrites the words, it no longer zeroes them;
    `crates/world-core/src/world.rs:46364` (`refresh_gear`) passes `occupant(slot)` straight in, so
    an empty slot still takes the reference's `pItem == nullptr` clear and nothing else does.
  - Test: the two halves of `visible_item_partial_matches_the_reference_field_layout`
    (`field_updates.rs:762`) are folded into one — the partial is now driven from
    `visible_item_fields(Some(&item))` and all seven words are asserted on it (creator low/high at
    `base`/`+1`, entry `+2`, perm `+3` = 1900, temp `+4` = 2504, properties `+10` = 863, PAD `+11`).
  - Red transcript re-derived before the change, identical to the one recorded on 2026-08-01:
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(red_f4_partial_keeps_the_perm_enchant)'
        thread 'update::field_updates::tests::red_f4_partial_keeps_the_perm_enchant'
        panicked at crates/world-core/src/update/field_updates.rs:766:9:
        assertion `left == right` failed: (PERM_ENCHANTMENT_SLOT, TEMP_ENCHANTMENT_SLOT, random property id)
          left: (0, 2504, 0)
         right: (1900, 2504, 863)
         Summary 1 test run: 0 passed, 1 failed, 1275 skipped
    ```
    The probe was deleted once the assertion moved into the layout test; green after the change,
    `1260 tests run: 1260 passed` for the crate.
- **~~STILL OPEN~~ — the blocked-change request, applied 2026-08-02.** Three files that were
  outside the earlier dispatch's ALLOWED_FILES; kept below for the record.
  1. `crates/world-core/src/update.rs:66-73` — add `visible_item_fields` to the
     `pub use field_updates::{…}` list (it is otherwise only reachable inside `crate::update`).
  2. `crates/world-core/src/update/field_updates.rs:499` — take the gear words instead of two
     scalars:
     ```rust
     pub fn visible_item_update(
         owner: ObjectGuid,
         slot: u8,
         gear: VisibleItem,
     ) -> Result<SMSG_UPDATE_OBJECT, BuildError> {
         let index = VisibleItemIndex::try_from(slot).map_err(|_invalid| BuildError::InvalidEnum {
             field: "visible item slot",
             value: slot,
         })?;
         let values = UpdatePlayer::builder()
             .set_player_visible_item(gear, index)
             .finalize();
         Ok(SMSG_UPDATE_OBJECT {
             has_transport: 0,
             objects: vec![Object::Values {
                 guid1: Guid::new(owner.raw()),
                 mask1: UpdateMask::Player(values),
             }],
         })
     }
     ```
     and fold the two halves of `visible_item_partial_matches_the_reference_field_layout`
     (`field_updates.rs:768`) into one: drive the partial from `visible_item_fields(Some(&item))`
     and assert `word(base)`/`word(base + 1)` = the creator guid, `word(base + 3)` = 1900,
     `word(base + 10)` = 863. That assertion is exactly the red transcript below.
  3. `crates/world-core/src/world.rs:36024-36030` (`enchant_item_temporary`) — build the words from
     the item that was just enchanted, inside the borrow (`VisibleItem` is `Copy`, so it lifts out):
     ```rust
     let visible = (item.bag == inventory::BUILTIN_BAG
         && item.slot <= inventory::LAST_EQUIPMENT_SLOT)
         .then(|| (item.slot, update::visible_item_fields(Some(&*item))));
     self.send_item_enchant(caster, item_guid, enchant_id, duration_s);
     if let Some((slot, gear)) = visible {
         match update::visible_item_update(caster, slot, gear) {
     ```
  4. `crates/world-core/src/world.rs:36082-36120` (`tick_temp_enchants`) — this is the arm the
     finding is really about: the expiry must rewrite the slot from the *live* item, not zero it.
     Drop `item.entry` from the collected tuple (`Vec<(ObjectGuid, ObjectGuid, bool, u8)>`) and
     compute the words *after* clearing the enchant:
     ```rust
     for (owner, item_guid, worn, slot) in expired {
         let mut gear = None;
         if let Some(Entity::Player(player)) = self.sim.map.get_mut(owner)
             && let Some(item) = player.items.iter_mut().find(|item| item.guid == item_guid)
         {
             item.temp_enchant = None;
             gear = Some(update::visible_item_fields(Some(&*item)));
         }
         self.send_item_enchant(owner, item_guid, 0, 0);
         if worn
             && let Some(gear) = gear
         {
             match update::visible_item_update(owner, slot, gear) {
     ```
  5. `crates/world-core/src/world.rs:44934-44960` (`refresh_gear_slots`) — `occupant(slot)` already
     returns exactly the `Option<&OwnedItem>` the mapping takes, so the whole tuple collapses:
     ```rust
     let visible: Vec<(u8, VisibleItem)> = slots
         .iter()
         .filter(|&&slot| slot <= inventory::LAST_EQUIPMENT_SLOT)
         .map(|&slot| (slot, update::visible_item_fields(occupant(slot))))
         .collect();
     …
     for (slot, gear) in visible {
         match update::visible_item_update(player_guid, slot, gear) {
     ```
     (an empty slot takes the `None` arm — the reference's `pItem == nullptr` clear — so unequip
     still zeroes the words, which is the one case that legitimately does.)

#### Red transcript (the partial-update arm, against the tree as it stands)
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(red_f4_partial_keeps_the_perm_enchant)'
        FAIL [   0.003s] (1/1) world-core update::field_updates::tests::red_f4_partial_keeps_the_perm_enchant
    thread 'update::field_updates::tests::red_f4_partial_keeps_the_perm_enchant' (3449116) panicked at crates/world-core/src/update/field_updates.rs:676:9:
    assertion `left == right` failed: (PERM_ENCHANTMENT_SLOT, TEMP_ENCHANTMENT_SLOT, random property id)
      left: (0, 2504, 0)
     right: (1900, 2504, 863)
     Summary [   0.005s] 1 test run: 0 passed, 1 failed, 1062 skipped
```
(The probe built `visible_item_update(owner, 15, 2488, 2504)` for an item with `perm_enchant = 1900`
and `random_prop = 863` and read the slot back with the crate's own
`UpdatePlayer::player_visible_item`. It is not committed — it cannot go green until items 1–5 above
land — but the same assertion lives on, green, against `visible_item_fields` in
`visible_item_fields_mirror_the_worn_item`.)

#### Green transcript (the mapping + the create path)
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(visible_item)'
        PASS [   0.002s] (1/3) world-core update::field_updates::tests::visible_item_fields_mirror_the_worn_item
        PASS [   0.003s] (2/3) world-core update::field_updates::tests::visible_item_fields_zero_an_empty_slot
        PASS [   0.003s] (3/3) world-core update::field_updates::tests::visible_item_partial_matches_the_reference_field_layout
     Summary [   0.004s] 3 tests run: 3 passed, 1062 skipped
```

## F5: the typed `item_object` create path drops the temp enchant the login path carries [severity: minor] (new, 2026-08-01)
- Resolution: FIXED: the typed `item_object` create path is DELETED and `item_block` (crates/world-core/src/update/player_create.rs) is now the ONLY item-create builder, so the login path and every mid-session create emit the same block. new_item_update / new_bag_item_update / unplaced_item_update (update/field_updates.rs) return a raw SMSG_UPDATE_OBJECT body assembled from wire::update_object_body plus the new wire::values_block (crates/wire/src/lib.rs; UPDATETYPE_VALUES=0, ported from Object.cpp:236 Object::BuildValuesUpdateBlockForPlayer) and take &Dbc so the PROP_ENCHANTMENT_SLOT ids resolve; the four sender sites (world.rs finish_buyback_clone / send_new_item / refresh_item_object, world/loot_state.rs finish_loot_store) send through send_raw_update. Fields 25/26/27 (TEMP_ENCHANTMENT_SLOT id/duration/charges) and 31/34/37 (PROP_ENCHANTMENT_SLOT_0..2) now ride every item create. Pinned by a_mid_session_item_create_carries_the_temp_enchant + the_bag_and_unplaced_creates_carry_the_temp_enchant (field_updates.rs) and by item_create_block_carries_the_enchant_and_property_fields (update.rs), which now asserts the TEMP_* and PROP_* slots it used to skip.
- C++: `Object::BuildCreateUpdateBlockForPlayer` → `BuildValuesUpdate` serialises **every** non-zero
  descriptor of the item, whichever code path built the create. There is no per-path field subset.
- Rust: two create paths exist and they disagree. `item_block`
  (`crates/world-core/src/update/player_create.rs:813-832`, the raw path `create_player` uses) patches
  the temp-enchant slot in via `item_raw_fields` (fields 25/26/27, `player_create.rs:838-859`).
  `item_object` (`player_create.rs:950-970`, the typed path used by `new_item_update`,
  `new_bag_item_update` and `unplaced_item_update` in `update/field_updates.rs:342/364/399`) calls
  `item_mask` alone and never applies `item_raw_fields` — the typed `UpdateItem` mask cannot express
  fields 25/26/27, and `wow_world_messages`' generic `set_int` is `pub(crate)`.
- Difference: an item that already carries a live temporary enchant and is created *in-world* rather
  than at login — traded away and back, restored from a buyback slot, taken out of mail, or moved
  into a bag whose create is re-sent — arrives with an empty `TEMP_ENCHANTMENT_SLOT`, so its tooltip
  loses the temp enchant line until the next `send_item_enchant`. Minor because the common producer
  of temp enchants (self-cast sharpening stone / oil / imbue) is followed immediately by an explicit
  enchant packet.
- Red transcript (adding `item.temp_enchant = Some(TempEnchant { id: 2504, .. })` to the fixture and
  asserting field 25 on the `item_object` path):
  ```
  thread 'update::tests::item_create_block_carries_the_enchant_and_property_fields' (3173106) panicked at crates/world-core/src/update.rs:1650:9:
  assertion `left == right` failed: TEMP_ENCHANTMENT_SLOT id
    left: None
   right: Some(2504)
  ```
- Red transcript re-derived 2026-08-01 (second pass) against `item_object` directly, decoding the
  values block field by field:
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(red_f5_typed_create_carries_the_temp_enchant)'
          FAIL [   0.002s] (1/1) world-core update::player_create::tests::red_f5_typed_create_carries_the_temp_enchant
      thread 'update::player_create::tests::red_f5_typed_create_carries_the_temp_enchant' (3458715) panicked at crates/world-core/src/update/player_create.rs:1023:9:
      assertion `left == right` failed: TEMP_ENCHANTMENT_SLOT id
        left: None
       right: Some(2504)
       Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1063 skipped
  ```
  (Not committed — it cannot go green until the change below lands. Reachability re-confirmed: the
  typed path is `world.rs:13398` `send_new_item` — the generic "an item just landed in your bags"
  create used by trade receipt, mail take and bag stores — plus `world.rs:20051`
  `finish_buyback_clone` and `world/loot_state.rs:1312`.)
- Suggested fix: give the three `field_updates.rs` item-create helpers the same raw assembly
  `item_block` uses (return a `wire`-assembled body instead of a typed `Object::CreateObject`), or
  hoist `item_raw_fields` into a shared patch applied by both paths. Once done, the PROP-slot fix
  from F1 lands on both paths at once.
- **Scope widened by the third pass (2026-08-01):** `item_raw_fields` now also carries the three
  `PROP_ENCHANTMENT_SLOT_0..2` ids (F1/F2), so the typed path drops the random-property enchant slots
  as well as the temp enchant. The helpers would additionally need a resolved `[u32; 3]` (or a
  `&Dbc`) threaded in from their `world.rs` callers, exactly as `create_player` does at
  `update/player_create.rs:775`.
- **STILL OPEN — BLOCKED, and the blockage is now pinned down.** The typed mask genuinely *cannot*
  express fields 25/26/27: `wow_world_messages-0.3.0`'s `UpdateItem` builder exposes exactly one
  enchant setter (`set_item_enchantment → set_int(22, v)`,
  `helper/vanilla/update_mask/impls.rs:68`), and every generic accessor
  (`set_int`/`header_set`/`from_inners`) is `pub(crate)`
  (`helper/update_mask_common/mod.rs:26-58,135-158`). `Object` has no raw-bytes variant
  (`world/vanilla/object.rs:36-63`). So the item create must be assembled in `crates/wire`, exactly
  as the login path already does — which changes the three helpers' return type and therefore their
  senders. Blocked-change request:
  1. `crates/world-core/src/update/player_create.rs` — make `item_block` `pub(crate)` (it is already
     the correct raw assembly: `values_block_bytes` → `wire::patch_values_block` with
     `item_raw_fields` → `wire::create_object_block`).
  2. `crates/world-core/src/update/field_updates.rs` — `new_bag_item_update` and
     `unplaced_item_update` become
     `Ok(wire::update_object_body(false, &[item_block(item, owner, contained)?]))` returning
     `Result<Vec<u8>, BuildError>`; no new wire helper is needed for those two (single block).
  3. `new_item_update` also carries the owner's `PLAYER_FIELD_INV_SLOT_*` guid, so it needs a second
     *values* block in the same body. `crates/wire/src/lib.rs` has `create_object_block` and
     `update_object_body` but no values-block builder — `crate::raw::values_update`
     (`world-core/src/raw.rs:46`) builds a whole one-object *body*, not a block. Split it: add
     `wire::values_block(guid: u64, pairs: &[(u16, u32)], type_mask: u32) -> Vec<u8>` (the
     `packed_guid` + mask + words half of `raw::values_update`), have `raw::values_update` call it,
     and compose `wire::update_object_body(false, &[item_block(…)?, wire::values_block(…)])` with
     the inv-slot pair `(486 + slot * 2, guid_low)`, `(487 + slot * 2, guid_high)`
     (`PLAYER_FIELD_INV_SLOT_HEAD` = `0x12a + UNIT_END`(188) = 486, two words per slot — verified
     against the crate's own `set_player_field_inv`, `impls.rs:1274`).
  4. The five senders then switch from `self.send(guid, message)` to
     `self.send_raw(guid, raw::SMSG_UPDATE_OBJECT, body)`: `world.rs:13395`
     (`unplaced_item_update`), `world.rs:20056-20057`, `world.rs:55277-55278`, and
     `world/loot_state.rs:1312-1313`.
  5. Test to add once applied: the red probe above, kept green — plus the F1 PROP-slot assertions,
     which land on both paths at once because `item_raw_fields` is then the single seam.

# Acknowledged divergences
- ITEM_FIELD_* create-block field set and indices verified against UpdateFields.h: OBJECT_END=0x06,
  ITEM_FIELD_OWNER=0x06, CONTAINED=0x08, STACK_COUNT=0x0E, DURATION=0x0F, SPELL_CHARGES=0x10,
  FLAGS=0x15, ENCHANTMENT=0x16(=22, confirmed via the perm-enchant write), PROPERTY_SEED=0x2B,
  RANDOM_PROPERTIES_ID=0x2C, DURABILITY=0x2E, MAXDURABILITY=0x2F. The Rust create block sends the
  populated-on-Create subset and matches C++ `Item::Create`'s values (stack=1, durability=max=proto
  MaxDurability, duration=proto Duration). PROPERTY_SEED is correctly not sent (C++ never sets it in
  Create either).
- Durability default on load: `item_instance.durability` NULL → maxdurability (entities.rs:2112,
  2893) matches C++ `Item::Create` setting DURABILITY=MAXDURABILITY for a new item; persistence
  carries the worn value. Faithful.
- Spell-charges create: C++ `Item::Create` sets all 5 proto charge slots; Rust sets only the first
  charge field (`set_item_spell_charges`, update.rs:593) gated on non-zero. For vanilla consumables
  the usable spell sits in proto slot 0/charge slot 0, and the client's "Use" gate reads
  ITEM_FIELD_SPELL_CHARGES (the first field), so observable parity holds for the common case; the
  comment at update.rs:590-592 documents this. Not raised as a finding (no concrete vanilla item in
  the slice whose usable charge lives in a later slot was found), but noted for completeness.
- `set_permanent_enchant`'s field index 22 (world.rs:20159) is the correct ITEM_FIELD_ENCHANTMENT
  perm-slot id field — tag/constant verified against the header.
- `SetVisibleItemSlot` writes the random property with `SetInt16Value(…, 0, id)` — the *low* half
  only, deliberately ("prevent set high part to FFFF for negative value"), while the port writes the
  whole 32-bit word (`VisibleItem::random_property_id`, a `u32`). Identical on the wire for every
  classic id: `ItemRandomProperties.dbc` ids are positive (negative ids are the TBC+ random-*suffix*
  scheme, which classic's `Item::SetItemRandomProperties` has no arm for) and fit 16 bits, so the
  high half is zero either way. Recorded rather than "fixed": narrowing the field would need the
  port to model negative property ids, which it does not.
- Idiom translations: `ItemUpdateState`/`uState` dirty tracking and `SetState(ITEM_CHANGED)` map to
  the dirty-set + async persistence pattern (perm enchant via `save_perm_enchant`, durability/temp
  enchant via their own savers); the observable "changed field is persisted" behavior is preserved.

# Deferred (tracked)
KNOWN: "Per-instance soulbound / charges-remaining persistence needs item_instance schema columns
(schema-blocked — DEFERRED)." The following slice symbols are therefore tracked, not findings:
- `Item::SetBinding` / `Item::IsSoulBound` (ITEM_DYNFLAG_BINDED on ITEM_FIELD_FLAGS) — no per-instance
  flags column on `item_instance`; `OwnedItem` carries no soulbound/flags field.
- `Item::CanBeTraded` — depends on `IsSoulBound` + `IsBoundByEnchant`; trade has no soulbound gate
  (trade.rs gates only the non-traded slot). Consistent: no item is ever marked bound, so no bound
  item can leak through trade today.
- `Item::IsBoundByEnchant` — depends on per-slot enchant + DBC `ENCHANTMENT_SOULBOUND` flag; not
  modeled.
- Per-instance spell-charges-remaining persistence (only slot 0 is loaded from the template;
  consumed-charge state is not stored).

# Ledger & tag discrepancies
- The KNOWN partial-port note claims "permanent item enchant (effect 53) + enchant-through-trade …
  temp weapon enchants (slot fields …, persisted) … random property suffix + enchant stats" are
  shipped. This is true for the server-side STAT effect and the in-world enchant action, but the
  enchant slots are NOT carried in the item *create-block* (F1/F2): on re-login the item object's
  enchant fields are empty. The note's "(slot fields …)" wording implies the wire item-enchant
  fields are present; they are present only via a transient post-enchant update, not at create.
  Recommend the note distinguish "enchant applied + persisted + stats" (true) from "enchant present
  on the item create-block" (not yet).
- No provenance-tag value mismatches found in the slice. Field index 22 and the enchant
  slot/offset constants (PERM=0, TEMP=1, MAX_ENCHANTMENT_OFFSET=3) align with the header.

# Out of scope
- Eluna `OnExpire` hook in `Item::UpdateDuration` (UpdateDuration itself is reported separately as
  entities__Item_durability_dynamic; the Eluna hook is Do-NOT-port).
- `AddItemsSetItem`/`RemoveItemsSetItem` (item-set effects) — outside the listed slice symbols.

# Coverage
- C++ symbols in slice: Item::Create, SetState (+AddToUpdateQueueOf/RemoveFromUpdateQueueOf),
  SetEnchantment/SetEnchantmentDuration/SetEnchantmentCharges/ClearEnchantment,
  GetEnchantmentId/Duration/Charges, SetBinding/IsSoulBound, CanBeTraded, IsBoundByEnchant,
  GetSpellCharges/SetSpellCharges, SetItemRandomProperties, CreateItem/CloneItem,
  ITEM_FIELD_* create block. ~16 symbols.
  - Mapped via tags/behavior: create-block fields (update.rs item_mask), spell charges, durability,
    duration, random_properties_id, perm/temp enchant model (entities.rs OwnedItem) + live enchant
    application (world.rs set_permanent_enchant/enchant_item_temporary). Dirty tracking → async
    persistence idiom.
  - Deferred (KNOWN schema-block): SetBinding, IsSoulBound, CanBeTraded, IsBoundByEnchant,
    per-instance charges persistence.
- Delegated (wow_world_messages UpdateItem/UpdateContainer builder): field encoding delegated;
  field SELECTION is hand-chosen in item_mask and is the source of F1/F2. No golden byte test for
  the item create block (F3).
- Tests run: `cargo nextest run -p world-core` → 298 passed, 8 skipped (0 failures). No test
  exercises the enchant create-block gap.
- Tests run (2026-08-01 re-check): `SQLX_OFFLINE=true cargo nextest run -p world-core` →
  **1047 passed, 11 skipped, 0 failed**, including the new
  `update::tests::item_create_block_carries_the_enchant_and_property_fields`.
  `SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings` → clean.

- Tests run (2026-08-01, second pass): `SQLX_OFFLINE=true cargo nextest run -p world-core` →
  **1054 passed, 11 skipped, 0 failed**, including the three new visible-item tests.
  `SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings` → clean.

# Green transcript (2026-08-01, second pass)
```
$ cargo fmt && SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(visible_item)'
        PASS [   0.002s] (1/3) world-core update::field_updates::tests::visible_item_fields_mirror_the_worn_item
        PASS [   0.003s] (2/3) world-core update::field_updates::tests::visible_item_fields_zero_an_empty_slot
        PASS [   0.003s] (3/3) world-core update::field_updates::tests::visible_item_partial_matches_the_reference_field_layout
     Summary [   0.004s] 3 tests run: 3 passed, 1062 skipped

$ SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 13.16s

$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [   0.295s] 1054 tests run: 1054 passed, 11 skipped
```

# Green transcript (2026-08-01)
```
$ cargo fmt && SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(item_create_block_carries_the_enchant_and_property_fields)'
        PASS [   0.002s] (1/1) world-core update::tests::item_create_block_carries_the_enchant_and_property_fields
     Summary [   0.003s] 1 test run: 1 passed, 1057 skipped

$ SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings
    Checking world-core v0.0.1 (./crates/world-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 21.93s

$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [   0.306s] 1047 tests run: 1047 passed, 11 skipped
```

# Suspected upstream bug
None confirmed in this slice on re-check. One asymmetry noted for the record, deliberately
replicated rather than "corrected": `Item::SetItemRandomProperties` (`Item.cpp:691-692`) loops
`for i = PROP_ENCHANTMENT_SLOT_0; i < PROP_ENCHANTMENT_SLOT_0 + 3` — three slots — even though the
enum declares a fourth (`PROP_ENCHANTMENT_SLOT_3 = 6`, `MAX_ENCHANTMENT_SLOT = 7`),
`ITEM_FIELD_ENCHANTMENT` is `count=21` (= 7 × 3) so the fourth slot has wire fields, and
`ItemRandomPropertiesEntry::enchant_id` is five wide (mirrored by
`dbc::Dbc::random_property_enchants → [u32; 5]`, `crates/dbc/src/lib.rs:774`). Whether the 4th/5th
entries are ever non-zero in the 1.12 DBC was not verified. Bug-for-bug: write exactly three.

Resolution: not a bug, no code change. Measured `data/dbc/ItemRandomProperties.dbc` (2012 records,
16 fields): the fourth and fifth enchant columns (fields 5 and 6) are 0 in every record, and
upstream's own loader reads only three (`ItemRandomPropertiesfmt` `"nxiiixx…"`, DBCfmt.h:59), so
writing three slots loses nothing.
