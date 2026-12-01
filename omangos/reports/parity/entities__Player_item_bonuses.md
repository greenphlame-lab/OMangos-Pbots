---
area: entities (Player gear stat + enchantment application)
slice: _ApplyItemMods / _ApplyItemBonuses / _ApplyWeaponDependentAuraMods / ApplyEnchantment / equipped_stats / equipped_resistances / resolve_enchant_bonus / item_extra_bonus
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (one finding re-opened 2026-08-03 by the ledger audit — see its `- Status:` bullet)
checked: 2026-06-16
---

# Summary
The core of the gear/enchant application is faithful. Every primary-stat
mapping (ITEM_MOD_AGILITY=3 … STAMINA=7), the six resistances (holy…arcane),
armor, shield block, weapon min/max damage + the AP/delay rider, the flat
weapon-damage enchant rider (ITEM_ENCHANTMENT_TYPE_DAMAGE), and the
permanent/random-property STAT+RESISTANCE enchant bonuses all map to the right
targets with the correct constant values (verified field-by-field against
ItemPrototype.h, Unit.h UnitMods, DBCEnums.h enchant types, and the
SpellItemEnchantmentEntry DBC layout where cmangos `spellid` == wow_dbc
`effect_arg` == DBC columns 10-12 / m_effectArg). Removal on unequip is
symmetric by full recomputation from the worn set rather than apply/remove,
which is behavior-preserving. Three real divergences exist, all on the flat
health/mana and shaman-totem edges of the enchant/stat surface; none is tracked
in the ledger's "Missing — owners", so they are untracked gaps. All 356
world-core tests pass.

# Findings

## F1: Flat item +Health / +Mana stats are dropped (never reach the vital pools) [severity: minor]
- C++: src/game/Entities/Player.cpp:7153-7158 (`_ApplyItemBonuses`) — `ITEM_MOD_MANA`(0)
  → `HandleStatModifier(UNIT_MOD_MANA, BASE_VALUE, val, apply)` and `ITEM_MOD_HEALTH`(1)
  → `HandleStatModifier(UNIT_MOD_HEALTH, BASE_VALUE, val, apply)`. These raise the
  max-mana / max-health pools directly (not via stamina/intellect).
- Rust: crates/world-core/src/entities.rs:201-221 (`fold_item_stats`) only matches
  AGILITY/STRENGTH/INTELLECT/SPIRIT/STAMINA (3-7); types 0 (mana) and 1 (health)
  fall through the `_ => {}` arm. The test at :item_stats_fold_onto_the_five_attributes
  asserts mana is "ignored". `recompute_max_vitals` (world.rs:17127) re-derives max
  health/mana solely from effective stamina/intellect, so a dropped flat bonus is
  never re-added downstream.
- Difference: an item carrying `stat_type = 1, stat_value = N` (flat +N health) or
  `stat_type = 0` (flat +N mana) grants nothing. Concrete: a trinket/ring with
  "+N Health" leaves the health bar unchanged where the client (and C++) show
  base_health + N.
- Suggested fix: have `_ApplyItemBonuses`-equivalent surface flat health/mana from
  item stats (and F2's enchant path), and add them as additive terms in
  `recompute_max_vitals` alongside the stamina/intellect derivation.
- Resolution: `fold_item_stats` dropped `ITEM_MOD_MANA`(0) and `ITEM_MOD_HEALTH`(1) through its `_ => {}` arm and there was nowhere to put them. `fold_item_stats` (`crates/world-core/src/entities/item.rs:447`) now declares `const MANA: i32 = 0; const HEALTH: i32 = 1;` and folds them with `MANA => bonus.mana += value, HEALTH => bonus.health += value` alongside the five attributes (indices 0/1/3-7 checked against ItemPrototype.h:26-32); `GearBonus` carries the `health`/`mana` fields (`entities/item.rs:18-27`). They reach the pools through `Player::equipped_flat_vitals` (`crates/world-core/src/entities.rs:636`), which sums `item.bonus_stats.health + item.enchant_stats.health` (and the mana pair) over worn items, and `recompute_max_vitals` (`crates/world-core/src/world.rs:28632`), which adds them as `player.base_health + entities::stat_bonus(stamina, 10) + flat_health` and the matching mana term — the `UNIT_MOD_HEALTH`/`UNIT_MOD_MANA` `BASE_VALUE` adds of `_ApplyItemBonuses` (Player.cpp:7153-7158). The `item_stats_fold_onto_the_five_attributes` test that pinned the drop is gone. Reachability (measured 2026-08-03, the dev Postgres the row could not reach): exactly 2 of 17,718 `vanilla.item_template` rows carry a non-zero stat of type 0 or 1 — entries 6673 `Test HP Ring` and 6674 `Test MP Ring`. So the arm is faithful but effectively dead in 1.12 data; reachability sets priority, not existence.

## F2: Enchant ITEM_MOD_HEALTH / ITEM_MOD_MANA stat effects are dropped [severity: minor]
- C++: src/game/Entities/Player.cpp:11470-11477 (`ApplyEnchantment`, `ITEM_ENCHANTMENT_TYPE_STAT`)
  — the `enchant_spell_id` switch includes `ITEM_MOD_MANA`(0) → `UNIT_MOD_MANA` and
  `ITEM_MOD_HEALTH`(1) → `UNIT_MOD_HEALTH`, both BASE_VALUE, in addition to the five
  primary stats.
- Rust: crates/world-core/src/world.rs:22174-22184 (`resolve_enchant_bonus`,
  `TYPE_STAT` arm) only handles arg 3..7 (the five attributes). arg 0 (mana) and
  arg 1 (health) hit the inner `_ => {}` and are discarded; the resolved
  `enchant_stats` has no health/mana field to hold them anyway.
- Difference: "Enchant Chest - Greater Health" / "Enchant Chest - Mana" (a STAT
  enchant with arg = ITEM_MOD_HEALTH/MANA) apply zero. Concrete: a chest enchanted
  with +health gives no health.
- Suggested fix: same as F1 — carry flat health/mana out of the enchant resolution
  and into the max-vitals recompute.
- Resolution: `resolve_enchant_bonus`'s `TYPE_STAT` arm handled only args 3..7. It now matches `0 => bonus.mana += v, 1 => bonus.health += v` ahead of the five attributes (`resolve_enchant_bonus`, `crates/world-core/src/world.rs:39586`, the `TYPE_STAT = 5` arm at `:39595-39609`), tagged to `ApplyEnchantment`'s `ITEM_ENCHANTMENT_TYPE_STAT` (Player.cpp:11470-11477); the per-slot results are summed across the random-property enchants in `item_extra_bonus` (`world.rs:39652-39653`, `bonus.health += s.health; bonus.mana += s.mana;`) and reach the pools through the same `equipped_flat_vitals` -> `recompute_max_vitals` path as F1. Unreachable in 1.12 regardless, re-measured 2026-08-03 by decoding `data/dbc/SpellItemEnchantment.dbc` directly (WDBC, 1,460 records, 24 fields, 96-byte rows; type columns 1..3): the histogram over all 4,380 type slots is `{0: 2858, 1: 67, 2: 33, 3: 1391, 4: 31}` — ZERO `ITEM_ENCHANTMENT_TYPE_STAT`(5) slots exist. Code is faithful anyway; DUP-adjacent to F1 (same fold, same recompute).

## F3: ITEM_ENCHANTMENT_TYPE_TOTEM (Rockbiter, shaman) weapon bonus is unmodeled [severity: minor]
- C++: src/game/Entities/Player.cpp:11508-11525 (`ApplyEnchantment`, `ITEM_ENCHANTMENT_TYPE_TOTEM`=6)
  — shaman-only; adds `enchant_amount * proto->Delay / 1000` to `UNIT_MOD_DAMAGE_MAINHAND`/
  `_OFFHAND` (TOTAL_VALUE), i.e. a speed-scaled flat weapon-damage bump.
- Rust: the weapon-damage enchant rider (crates/world-core/src/world.rs:38494-38503)
  reads only `dbc.enchant_damage(id)`, which (crates/dbc/src/lib.rs:516-533) filters
  exclusively on `TYPE_DAMAGE`(2). No code path consumes enchant type 6. The Rust
  comment at world.rs:38491-38493 treats Rockbiter as a TYPE_DAMAGE(2) enchant.
- Difference: if any 1.12 SpellItemEnchantment row drives Rockbiter (or another
  weapon imbue) via type 6 rather than type 2, its weapon-damage contribution is
  silently zero on a shaman. (If 1.12 data encodes Rockbiter as type 2, this is
  latent only — but the dedicated C++ type-6 arm exists and is unhandled, so the
  branch is a real coverage gap.)
- Suggested fix: confirm the 1.12 Rockbiter enchant type from the live DBC; if 6,
  add a TOTEM-type accessor that returns `amount * delay / 1000` scaled to the
  weapon's delay, gated to class shaman, into the same weapon-damage rider.

## F4: ITEM_ENCHANTMENT_TYPE_RESISTANCE with arg 0 (armor) is dropped [severity: minor]
- C++: src/game/Entities/Player.cpp:11462-11463 — `HandleStatModifier(UnitMods(
  UNIT_MOD_RESISTANCE_START + enchant_spell_id), TOTAL_VALUE, amount, apply)`. With
  `enchant_spell_id == 0` this targets `UNIT_MOD_ARMOR` (UNIT_MOD_RESISTANCE_START ==
  UNIT_MOD_ARMOR, Unit.h:281/297) — i.e. a resistance enchant of arg 0 grants armor.
- Rust: crates/world-core/src/world.rs:22186-22194 (`resolve_enchant_bonus`,
  `TYPE_RESISTANCE`) computes `arg - 1` and keeps only schools 0..6; arg 0 underflows
  the `arg - 1` `usize::try_from` and is skipped. The comment claims armor is "folded
  elsewhere", but no enchant-armor fold exists (grep for enchant armor finds none;
  `victim_armor` sums only `item.armor`, not `enchant_resistances`/an enchant-armor field).
- Difference: an enchant whose RESISTANCE effect uses arg 0 (a flat-armor enchant) grants
  no armor. Vanilla flat-armor enchants are rare relative to school-resist ones, so the
  practical impact is small.
- Suggested fix: capture arg-0 resistance enchant amount as an armor term on the item and
  add it to the gear-armor sum in `victim_armor`/`refresh_aura_modifiers`, or correct the
  "folded elsewhere" comment if the intent is to leave it deferred (then ledger it).
- Resolution: an arg-0 `ITEM_ENCHANTMENT_TYPE_RESISTANCE` enchant underflowed the `arg - 1` school index and was silently skipped, and the comment claiming armor was 'folded elsewhere' was false. `resolve_enchant_bonus`'s `TYPE_RESISTANCE = 4` arm (`crates/world-core/src/world.rs:39612-39622`) now branches `if arg == 0 { bonus.armor += u32::from(value); } else if let Some(slot) = usize::try_from(arg - 1)…`, matching `HandleStatModifier(UnitMods(UNIT_MOD_RESISTANCE_START + enchant_spell_id), TOTAL_VALUE, …)` with `UNIT_MOD_RESISTANCE_START == UNIT_MOD_ARMOR` (Player.cpp:11462-11463, Unit.h:281/297). `GearBonus::armor` (`crates/world-core/src/entities/item.rs:26`) holds it, the random-property slots are summed at `world.rs:39654`, the fold the report said did not exist is `Player::equipped_enchant_armor` (`crates/world-core/src/entities.rs:650`), and `victim_armor` (`crates/world-core/src/world.rs:66273`) adds it to the mitigation total as a `TOTAL_VALUE` term that a form's BASE_PCT does not scale (`world.rs:66325-66328`). Reachable, contrary to the report's 'rare' hedge — re-measured 2026-08-03 by decoding `data/dbc/SpellItemEnchantment.dbc` (1,460 records): ALL 31 `ITEM_ENCHANTMENT_TYPE_RESISTANCE`(4) slots in 1.12 carry `effect_arg == 0`, i.e. every resistance enchant in the game is an armor enchant and there are zero school-resist ones.

# Acknowledged divergences
- Apply/remove asymmetry idiom: C++ `_ApplyItemMods(..., false)` mirrors the apply path
  with HandleStatModifier(..., apply=false); the Rust port instead reconciles by full
  recomputation from the currently-worn set (`equipped_stats`/`equipped_resistances` summed
  over `equipped_items`, driven by `refresh_gear` → `refresh_aura_modifiers`,
  world.rs:27512-27520). Net observable result is identical; this is the documented
  "recompute the whole set, which is equivalent and simpler" idiom (world.rs:17055-17056).
- Enchant STAT uses TOTAL_VALUE while item-stat uses BASE_VALUE in C++; for the five
  primary attributes both feed the same total, so the cached additive `enchant_stats` +
  `bonus_stats` sum is faithful in net.
- DBC field identity: cmangos `SpellItemEnchantmentEntry::spellid[3]` is the discriminator
  for STAT/RESISTANCE args and is comment-labeled `m_effectArg[3]` (DBCStructure.h:933,
  columns 10-12); wow_dbc names the same columns `effect_arg`. The Rust use of `effect_arg`
  for the stat/school selector is correct, not a wrong-field bug.
- ITEM_ENCHANTMENT_TYPE_COMBAT_SPELL(1) / EQUIP_SPELL(3): cast-side proc/equip spells,
  outside this slice (the proc/equip-spell engine is audited separately); the application
  of *stats* is what this slice covers.

# Deferred (tracked)
None of F1-F4 appear under the Entities/inventory/gear "Missing — owners" notes in
UPSTREAM_SYNC.md, so none is a tracked deferral.

# Ledger & tag discrepancies
- The stat→vitals note (UPSTREAM_SYNC.md, "Engine: stat→vitals derivation") states +Stamina/
  +Intellect gear/enchants raise the bars but is silent on flat ITEM_MOD_HEALTH/MANA item +
  enchant stats (F1/F2) — the ledger reads as more complete than the code. Recommend adding
  these as a named "Missing — owner" so they convert from untracked-gap findings to tracked
  deferrals (or fix them).
- `resolve_enchant_bonus` comment "Resistance arg 0 is physical armor (folded elsewhere)"
  (world.rs:22185) is inaccurate — no fold exists (F4). The comment should either point at the
  real fold or be corrected to note the gap.
- Constant verification (all correct, no tag drift): ITEM_MOD_* 0/1/3/4/5/6/7
  (ItemPrototype.h:26-32), ITEM_ENCHANTMENT_TYPE_DAMAGE=2/RESISTANCE=4/STAT=5/TOTEM=6
  (DBCEnums.h:131-137), UNIT_MOD_RESISTANCE_START==UNIT_MOD_ARMOR with HOLY..ARCANE in order
  (Unit.h:281-297), resistance array order holy/fire/nature/frost/shadow/arcane
  (entities.rs:2355-2362) — all match.

# Out of scope
- Eluna/PlayerBot/etc.: none encountered.
- Item combat-spell procs (CastItemCombatSpell) and equip-spell auras: separate cast-side
  engine, not this slice.

# Coverage
- C++ symbols in slice: _ApplyItemMods, _ApplyItemBonuses, _ApplyWeaponDependentAuraMods
  (+Crit/+Damage helpers), ApplyEnchantment (both overloads). Mapped via tags/structure: all.
  The weapon-dependent AURA crit/damage mods (_ApplyWeaponDependentAuraCritMod/DamageMod,
  Player.cpp:7279-7332) are aura-side weapon-fit gating; the Rust port folds equivalent
  weapon-conditioned aura effects through the masked aura sums in `refresh_aura_modifiers`/
  the melee path (verified present, not byte-audited here as they belong to the spells/auras
  slice).
- Delegated (wow_srp/gtker): wow_dbc SpellItemEnchantment/ItemRandomProperties layout verified
  (column order type/min/max/arg). No golden wire test applies — this slice is stat math, not
  packet layout (the resulting SMSG stat/visible-item updates ride the audited `update::` lane).
- Tests run: `cargo test -p world-core` → 356 passed, 0 failed, 8 ignored. The
  `item_stats_fold_onto_the_five_attributes` test pins the F1 drop as intended behavior.
