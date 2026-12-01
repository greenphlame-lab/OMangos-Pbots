---
area: entities
slice: entities__Player_item_use (CastItemUseSpell, ApplyItemEquipSpell, spelltrigger types, item charges, item cooldown / SMSG_ITEM_COOLDOWN)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1 verified and resolved 2026-08-03; F2/F4 recorded FIXED; F3 FIXED 2026-08-06 — migration 0082 adds `vanilla.item_instance.spell_charges`, `ItemInstanceData.spell_charges: Option<i32>` threads it and `build_owned_item` prefers it over the template)
checked: 2026-06-15
---

# Summary
The on-use cast path is faithful. `CMSG_USE_ITEM` → `use_item` resolves the
item's on-use spell from `item_template` (`spelltrigger` 0/5), routes it through
the regular cast pipeline with the item attached, applies the item's cooldown
overrides, and decrements charges / destroys the item exactly as
`Spell::TakeCastItem` does (expendable = negative template charges; multi-charge
items decrement toward zero; stackables shrink the stack; `SpellCharges == 0`
items are never destroyed). `SMSG_ITEM_COOLDOWN` is sent on the item path with
the correct guid/spell. The trigger-type constants and override-precedence rules
match the headers byte-for-byte. Two real divergences: (1) **equip-triggered
spell auras (`ITEM_SPELLTRIGGER_ON_EQUIP`) are never applied** — `ApplyItemEquipSpell`
has no Rust counterpart and the loader deliberately drops ON_EQUIP slots, so a
trinket/ring that grants a passive *spell* while worn confers nothing (stat-block
bonuses still work; spell-delivered ones do not). This is an untracked in-scope
gap. (2) the equipped-only-use gate is missing (an on-use *equippable* item can
be triggered from the bags). Plus minor robustness/persistence gaps below.

# Findings

## F1: Equip-triggered spell auras (ITEM_SPELLTRIGGER_ON_EQUIP) are never applied [severity: major]
- C++: src/game/Entities/Player.cpp:7334 (`Player::ApplyItemEquipSpell`) /
  :7373 (`ApplyEquipSpell`) — on equip, every item spell whose
  `SpellTrigger == ITEM_SPELLTRIGGER_ON_EQUIP` (1) is cast on the wearer as a
  triggered, item-linked aura (`CastSpell(nullptr, spellInfo, TRIGGERED_OLD_TRIGGERED, item)`);
  on unequip the matching auras are removed (`RemoveAurasDueToItemSpell`).
  Called from the equip path (Player.cpp:7133) and re-evaluated on form change
  (`UpdateEquipSpellsAtFormChange`, :7423).
- Rust: MISSING. The equip/move path
  (crates/world-core/src/world.rs:24807 `move_item` → :24989 `refresh_after_move`
  → :25433 `refresh_gear`) recomputes stat-block bonuses (`equipped_stats`) and
  `refresh_aura_modifiers` (which only re-totals *already-applied* auras) but
  never casts the item's ON_EQUIP spell. The on-use loader
  (crates/world-core/src/items.rs:121-123) filters slots to
  `TRIGGER_ON_USE | TRIGGER_ON_NO_DELAY_USE`, intentionally discarding ON_EQUIP.
  Tag searched: `upstream:.*ApplyItemEquipSpell` — no hits anywhere in crates/ or bin/.
- Difference: any item that delivers a worn benefit through an equip *spell*
  rather than the stat columns grants nothing. Concrete case in the level-≤12
  range: equipping such an item applies no aura; unequipping removes nothing.
  (Pure stat-block gear is unaffected — that path is shipped.)
- Suggested fix: add an equip-spell apply/remove step in `refresh_gear` (and a
  form-change re-eval) that, for each equipment slot whose occupant has a
  `spelltrigger == 1` slot, applies/removes the item-linked aura through the
  existing aura machinery. Track it as a named owner in UPSTREAM_SYNC.md until done.
- Resolution: `ITEM_SPELLTRIGGER_ON_EQUIP` (1) was discarded by the item loader and no equip path ever cast it. The loader now keeps it: `TRIGGER_ON_EQUIP: i16 = 1` (`crates/world-core/src/items.rs:18`, == ItemPrototype.h:40) collected into `ItemUse::equip_spells` (`items.rs:58`, filled at `:185-195`). `reconcile_equip_auras` (`crates/world-core/src/world.rs:49432`) builds the desired `(item, spell)` set from `store.get(item.entry)`'s `equip_spells` over `player.equipped_items()`, plus the `ITEM_ENCHANTMENT_TYPE_EQUIP_SPELL` (3) arm over the perm/temp/random-property enchant slots, diffs it against the `self.sim.aura.equip` ledger and drives `aura_state::remove_item_aura` for the removals and `cast_state::execute_cast(.., ItemCast { consumes: false, .. }, triggered = true)` for the additions — `Player::_ApplyItemMods` → `ApplyItemEquipSpell`/`ApplyEnchantment`, removed via `RemoveAurasDueToItemSpell`. The broken-item guard (`max_durability > 0 && durability == 0`) precedes both arms, matching `_ApplyItemMods`' `Item::IsBroken` bail. Wired at `refresh_gear` when any equipment slot changed (`world.rs:49582`) and at map `enter` (`world.rs:67899`). Live: 2,643 `vanilla.item_template` rows carry an ON_EQUIP spell; a DBC scan of `data/dbc/SpellItemEnchantment.dbc` (1,460 records, 24 fields, 96-byte rows) re-run 2026-08-03 gives the type histogram `{0: 2858, 1: 67, 2: 33, 3: 1391, 4: 31}` — 1,391 EQUIP_SPELL slots and zero type-5 STAT slots, i.e. the enchant arm is how every 1.12 stat enchant delivers. RESIDUAL: `UpdateEquipSpellsAtFormChange` (Player.cpp:7423) still has no counterpart — `reconcile_equip_auras` is not re-run on shapeshift.

## F2: On-use gate does not reject using an unequipped equippable item [severity: minor] — FIXED 2026-08-01
- C++: src/game/Spells/SpellHandler.cpp:69 — `if (proto->InventoryType != INVTYPE_NON_EQUIP && !pItem->IsEquipped())`
  rejects `CMSG_USE_ITEM` with `EQUIP_ERR_ITEM_NOT_FOUND` for an equippable item
  that is not currently equipped (an on-use trinket must be worn to fire).
- Rust: crates/world-core/src/world.rs:29945 (`use_item`) — finds the item by
  bag/slot and casts its on-use spell with no equipped-state check.
- Difference: an on-use equippable item (e.g. an on-use trinket sitting in the
  bags) can be triggered without being equipped. Not reachable by the in-scope
  consumables (all `INVTYPE_NON_EQUIP`), so player-observable impact is limited
  to on-use gear.
- Suggested fix: in `use_item`, after resolving the item, reject when the item's
  `inventory_type != 0` (NON_EQUIP) and the item is not in an equipment slot,
  sending the inventory `NOT_FOUND` error as upstream does.
- RE-DERIVED 2026-08-01 against cpp_root `../mangos-classic`
  @2137d9922. `WorldSession::HandleUseItemOpcode` is `src/game/Spells/SpellHandler.cpp:33-110`;
  the gate is at **:67-73**, comment "some item classes can be used only in equipped state", and
  it sits *between* the null-proto check and `Player::CanUseItem` — i.e. **before** both
  `CanUseItem` and the `IsInTrade` refusal. `Item::IsEquipped()` is
  `!IsInBag() && m_slot < EQUIPMENT_SLOT_END` (`src/game/Entities/Item.h`), EQUIPMENT_SLOT_END = 19.
- Reachability (measured, `vanilla` @127.0.0.1): `SELECT count(*) FROM vanilla.item_template WHERE
  inventorytype<>0 AND ((spelltrigger_1=0 AND spellid_1>0) OR (spelltrigger_2=0 AND spellid_2>0) OR
  (spelltrigger_3=0 AND spellid_3>0))` → **269** rows. The 1.12 client never offers the action, so
  this is a crafted-packet exploit, not an accident.
- Resolution: **FIXED** — `use_item` now refuses an equippable item that is not in an equipment
  slot, before `usable_by`/trade/bonding, matching upstream's ordering. New pure helper
  `item_use_needs_equipping(inventory_type, bag, slot)`
  (`crates/world-core/src/world.rs:563`; `IsEquipped` is `bag == BUILTIN_BAG && slot <=
  inventory::LAST_EQUIPMENT_SLOT`, i.e. 0..=18 of the built-in container), consumed at
  `crates/world-core/src/world.rs:55466-55475` → `inventory_fail(player, inventory::fail::NOT_FOUND)`
  (= `SendEquipError(EQUIP_ERR_ITEM_NOT_FOUND)`). Regression test:
  `an_equippable_item_may_only_be_used_from_its_equipment_slot` (world.rs tests).
  - Fail-first transcript:
    ```
    $ cargo nextest run -p world-core an_equippable_item
    error[E0425]: cannot find function `item_use_needs_equipping` in this scope   (x6)
    error: could not compile `world-core` (lib test)
    ```
  - Green transcript:
    ```
    $ cargo nextest run -p world-core an_equippable_item
        PASS [   0.002s] (1/1) world-core
          world::tests::an_equippable_item_may_only_be_used_from_its_equipment_slot
         Summary [   0.003s] 1 test run: 1 passed, 1111 skipped
    ```
- Newly-reachable path check (post-fix): `use_item` is also the bots' item route
  (`crates/world-core/src/world/bot_ops.rs:4794`, reached from `bot_use_item` /
  `bot_use_equipped_trinket`), so the new refusal could have broken bot consumables. Checked every
  bot caller against the DB: mana gems (5232/5513/5514/8007/8008), soulstones
  (16892/16893/16895/16896), food/drink/bandages and potions are all `inventorytype = 0` and are
  never gated; `bot_use_equipped_trinket` resolves the item from `SLOT_TRINKET_1 + slot`, i.e. an
  equipment slot, and passes. **Latent bot bug found while checking (pre-existing, not opened by
  this fix, and in a file this dispatch does not own):** `bot_use_item`
  (`crates/world-core/src/world/bot_ops.rs:4776-4782`) locates the item by *template entry* with
  `.find(|item| item.entry == item_id)`, so a bot holding a spare copy of its equipped trinket in
  a bag can resolve the bagged one — which upstream (and now this port) refuses. The lookup should
  prefer an equipped copy: `.find(|i| i.entry == item_id && i.bag == inventory::BUILTIN_BAG && i.slot
  <= inventory::LAST_EQUIPMENT_SLOT).or_else(|| ...the existing find...)`.

## F3: Per-instance item charges are not persisted (reset to template on load) [severity: minor]
- Resolution: FIXED: migration crates/db/migrations/characters/0082_item_spell_charges.sql adds vanilla.item_instance.spell_charges integer, NULL meaning the template's base - which is upstream's own rule (Item.cpp:224 Item::Create seeds every slot from itemProto->Spells[i].SpellCharges; Item.cpp:440 Item::LoadFromDB overrides only when the stored `charges` column parses). ItemInstanceData.spell_charges: Option<i32> threads it and build_owned_item (entities/item.rs) resolves instance.spell_charges.unwrap_or(template.spell_charges). LOAD: entities/player/items.rs load_items and entities/item_db.rs attach_mail_item, both via the new load_spell_charges. SAVE: world.rs consume_item persists each spent charge through save_spell_charges on the persist queue keyed by the item. Both queries are RUNTIME sqlx::query (widening the checked macro would need a .sqlx regeneration, which this workspace forbids) and are covered by the_spell_charges_queries_decode_against_the_live_schema, which round-trips save->load on a real row inside a rolled-back transaction.
- C++: a charged item carries its current per-instance charges in
  `ITEM_FIELD_SPELL_CHARGES` and `Spell::TakeCastItem` (Spell.cpp:4258-4266)
  writes the decremented value back via `SetSpellCharges`; it survives relog.
- Rust: crates/world-core/src/entities.rs:2156 / :2820 / :2951 initialize an
  item instance's `spell_charges` from the **item_template** slot-1 value
  (`row.spellcharges_1`), the same for every instance; the live decrement
  (world.rs:30001-30008) updates only the in-memory value and is not written to
  the character item row.
- Difference: a partially-used multi-charge item (a wand, or any item with
  template charges < -1) resets to full charges on relog. Single-charge
  consumables (potions/food/scrolls — template charges -1, consumed in one use)
  are unaffected, so the in-scope starter set does not regress.
- Suggested fix: persist the decremented charge count on the character item row
  and load it per instance instead of from the template.

## F4: No used-in-spell guard during a timed item cast [severity: minor]
- C++: src/game/Entities/Player.cpp:7585 sets `item->SetUsedInSpell(true)` for the
  duration of the cast so the item cannot be consumed/moved out from under the
  in-flight spell; cleared in `Spell::TakeCastItem`/cancel.
- Rust: no `used_in_spell` flag. The cast carries the item by guid (`ItemCast.item`)
  and `consume_item` re-resolves it at completion, so a stale-pointer crash is
  impossible (the Rust idiom is safe), but a player can move/destroy/sell the item
  during a long item cast (e.g. a bandage cast bar) and the completion silently
  finds nothing to consume — the spell still lands.
- Difference: edge-case duplication/no-consume on a timed item cast if the item is
  moved mid-cast. No memory-safety risk; behavior-only.
- Suggested fix: mark the item in-use for the cast's lifetime and refuse to
  move/destroy it until the cast finishes or is interrupted.
- Resolution: FIXED — **but the finding's suggested fix was wrong and was not implemented.**
  `Item::m_usedInSpell` has exactly ONE reader in the entire upstream tree: `Item::UpdateDuration`
  (`Item.cpp:249`). It is NOT a move/destroy/sell lock. The filed suggestion — "refuse to move or
  destroy the item until the cast finishes" — has no upstream basis at all.
  What upstream actually does is pin the item's DURATION while it is the current cast item. So
  `tick_item_durations` now skips the destroy while the item is the cast bar's `ItemCast`, and the
  next tick after the cast ends destroys it — the same observable, since upstream pins duration at 1
  meanwhile.
  RED: `an expired item that is a cast item outlives its duration`.
- Bot hazard: NONE, and this is worth recording because the dispatch flagged one. No move restriction
  was implemented, so nothing in `crates/playerbot/src/itempool/` or `item_usage.rs` can start being
  refused. The hazard existed only in the finding's proposed fix, which the oracle refutes.

# Acknowledged divergences
- Trigger-type constants verified against ItemPrototype.h:39-49 — ON_USE=0,
  ON_EQUIP=1, CHANCE_ON_HIT=2, SOULSTONE=4, ON_NO_DELAY_USE=5. Rust
  items.rs:16/18 (`TRIGGER_ON_USE=0`, `TRIGGER_ON_NO_DELAY_USE=5`) match.
- Charge/destroy semantics (`Spell::TakeCastItem`, Spell.cpp:4222-4285) faithfully
  ported: expendable = template charges < 0; only `SpellCharges != 0` items are
  ever destroyed; decrement toward zero with destroy at zero; stackable shrinks
  the stack one per use (world.rs:29986 `consume_item`).
- Item cooldown override precedence (`Player::AddCooldown`, Player.cpp:20359-20371:
  non-negative `SpellCooldown`/`SpellCategoryCooldown` override the spell's, and a
  non-zero `SpellCategory` overrides the spell category) matches
  world.rs:30144-30153 `start_cast_cooldowns`. Category cooldowns key on
  `(caster, category)` so the shared potion cooldown works.
- `SMSG_ITEM_COOLDOWN` sent on the item path with `{guid: item, id: spell}`
  (world.rs:30187-30194) vs the spell path's `SMSG_SPELL_COOLDOWN` — mirrors the
  reference's two cooldown-event forms.
- In-combat block on non-combat item spells: C++ `IsNonCombatSpell`
  (SpellMgr.h:454, `SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL`) is enforced in
  `begin_cast` via the same attribute bit 0x1000_0000 (world.rs:14037/14125),
  returning `AffectingCombat`. Idiom shift (per-item-spell scan in the handler vs
  the single cast spell in the pipeline) is behavior-preserving for single-on-use
  consumables.
- Item casts bypass the spellbook `HasActiveSpell` gate (world.rs:14060-14063),
  matching `CastItemUseSpell` having no such gate while direct casts do.

# Deferred (tracked)
None applicable to this slice. The UPSTREAM_SYNC.md "Missing — owners" list for
Spells/Inventory (channeled casts, hit/resist, talents, area auras, equipped-bag
container placements, CMSG_SPLIT_ITEM) does not cover item→spell casting or
equip-spell auras.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:88-91 (Inventory) and :92-104 (Spells/auras) describe the cast
  pipeline with item cooldown overrides as shipped (accurate) but neither lists
  **equip-triggered spell auras (ITEM_SPELLTRIGGER_ON_EQUIP)** as implemented or
  deferred. F1 is therefore an *untracked gap*, not a tracked deferral. Recommend
  adding it to the Inventory/Spells "Missing — owners" list with a named task.
- No provenance-tag value/file mismatches found in this slice; items.rs tags
  (ItemPrototype.h, Spell::TakeCastItem, Player::AddCooldown) point at the correct
  symbols and the constant values match the headers.

# Out of scope
- `Item::IsTargetValidForItemUse` / `item_required_target` gating
  (SpellHandler.cpp:124, Item.cpp:880) is not modeled. The table is empty for the
  in-scope starter consumables (returns true), so no behavioral impact here; it is
  a quest-item targeting concern outside this slice.
- `sScriptDevAIMgr.OnItemUse` script hook (SpellHandler.cpp:149) — content-script
  layer, audited under crates/content, not this slice.
- Enchant effects (effect 53 / temp enchant) and storage/swap rules — covered by
  reports/parity/spells__SpellEffects_item_enchant.md and
  reports/parity/inventory__Player_storage.md; not re-audited.

# Coverage
- C++ symbols in slice: HandleUseItemOpcode, CastItemUseSpell, ApplyItemEquipSpell,
  ApplyEquipSpell, UpdateEquipSpellsAtFormChange, Spell::TakeCastItem,
  Player::AddCooldown (item arm), ItemSpelltriggerType enum, SMSG_ITEM_COOLDOWN.
  Mapped via tags/behavior: HandleUseItemOpcode→use_item, CastItemUseSpell→use_item,
  TakeCastItem→consume_item, AddCooldown→start_cast_cooldowns, enum→items.rs
  constants. Missing: ApplyItemEquipSpell / ApplyEquipSpell / UpdateEquipSpellsAtFormChange
  (F1). CastItemCombatSpell (CHANCE_ON_HIT weapon procs) is outside the slice
  (on-use + on-equip focus).
- Delegated (wow_srp/gtker): none — SMSG_ITEM_COOLDOWN is sent via the typed
  wow_world_messages struct (`SMSG_ITEM_COOLDOWN { guid, id }`); no hand-wire
  layout in this slice, no golden test required.
- Tests run: none (read-only audit; TEST_CMD not invoked — no Rust-side changes
  to validate and the divergences are by code inspection against the C++).
