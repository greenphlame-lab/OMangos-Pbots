---
area: combat
slice: combat-driven item durability loss (equipped gear wearing down from hits / being hit)
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: FIXED (sole finding F1 resolved and re-verified 2026-08-03 — the rolls moved to the `apply_damage` chokepoint)
---

# Summary
Combat-attrition durability loss is **present**, not absent — the KNOWN/npc_vendor
note that records "combat-attrition durability loss (only death loss)" is stale.
`crates/world-core/src/world.rs` rolls a `DurabilityLossChance.Damage` (0.5%) per-hit
chance for both the attacking player (weapon/random slot) and a struck player victim
(armor/random slot), picking one random equipment slot in `0..=18` and knocking a
single point off it if that slot holds a destructible, non-broken item
(`durability_point_loss`, world.rs:6949). The roll math, slot range, point amount, and
clamp all match `Player::DurabilityPointLossForEquipSlot` / `DurabilityPointsLoss`
faithfully. The one real divergence: upstream applies these rolls inside
`Unit::DealDamage`, the chokepoint for **all** damage types (melee, spell, ranged,
DoT), whereas the Rust port only fires them in the melee swing handler — so a player
casting damaging spells never wears their weapon, and a player taking spell/ranged/DoT
damage never wears their armor. Verdict DIVERGENT (one major finding). The
parry/absorb/block durability configs are declared-but-dead in classic and correctly
omitted. Implementable now: the loss path is fully built; the fix is to relocate /
duplicate the two rolls into the general `apply_damage` chokepoint.

# Findings
## F1: per-hit durability rolls are melee-only; upstream rolls on every damage type [severity: major]
- C++: src/game/Entities/Unit.cpp:1235-1258 (`Unit::DealDamage`) — at the top level of
  `DealDamage`, with **no** `damagetype` guard: if `dealer` is a Player, roll
  `roll_chance_f(CONFIG_FLOAT_RATE_DURABILITY_LOSS_DAMAGE)` and on success call
  `DurabilityPointLossForEquipSlot(urand(0, EQUIPMENT_SLOT_END-1))` on the attacker
  (HIT DONE); independently, if `victim` is a Player, the same roll on the victim
  (HIT TAKEN). `DealDamage` is reached by direct melee, `SPELL_DIRECT_DAMAGE`, `DOT`,
  ranged, `SPELL_DAMAGE_SHIELD`, etc. The `durabilityLoss` bool parameter does **not**
  gate this block (it only gates the 10% death loss at Unit.cpp:1153-1156).
- Rust: crates/world-core/src/world.rs:23209-23218 — the two rolls live inside the melee
  auto-attack handler only, right after `apply_damage(...DamageKind::Direct...)` for the
  swing. The general damage chokepoint `apply_damage` (world.rs:23604) — which serves
  spell lands, DoT ticks, ranged, and damage shields — contains no durability roll.
  Call sites of `durability_point_loss`: only world.rs:23214 (attacker) and 23217
  (target), both in the melee path.
- Difference: a player who only deals damage via spells (e.g. a mage casting Fireball)
  never loses weapon/equipment durability, and a player who only takes spell/ranged/DoT
  damage (caster mob, hunter, warlock DoT) never loses armor durability. Concrete case:
  player stands in a Fireball / takes an Immolate DoT — upstream rolls a 0.5% armor wear
  per tick/hit; the Rust port rolls nothing. Conversely a mage tagging a target with
  Frostbolt should roll 0.5% weapon wear per cast (upstream HIT DONE) — Rust rolls
  nothing. Over a long caster fight this is a visible economic difference (repair bills
  shifted, broken-gear stat loss never triggered).
- Suggested fix: move the two rolls out of the melee handler and into `apply_damage`,
  gated on `is_player()` for dealer (HIT DONE) and target (HIT TAKEN), matching the
  upstream placement in `DealDamage`. Mind that upstream rolls for `dealer` even when
  the damage is periodic/DoT (no damagetype exclusion). Do NOT apply.
- Resolution: the two per-hit rolls sat inside the melee auto-attack handler, so spell, DoT, ranged and damage-shield hits never wore gear. They moved to the single damage chokepoint: `roll_combat_durability` (`crates/world-core/src/world.rs`), called from `apply_damage_with` after the script-veto / zero-damage guard, doing the HIT DONE roll on `attacker.is_player()` and the mirrored HIT TAKEN roll on `target.is_player()`. Constants checked by number against the oracle 2026-08-03: the 0.5 % chance is `setConfigPos(CONFIG_FLOAT_RATE_DURABILITY_LOSS_DAMAGE, "DurabilityLossChance.Damage", 0.5f)` (World.cpp:465), and `durability_point_loss`'s `random_range(0..=inventory::LAST_EQUIPMENT_SLOT)` with `LAST_EQUIPMENT_SLOT = 18` is `urand(0, EQUIPMENT_SLOT_END - 1)` with `EQUIPMENT_SLOT_END = 19` / `EQUIPMENT_SLOT_TABARD = 18` (Player.h:579-580) = `DurabilityPointLossForEquipSlot`. Upstream's placement in `Unit::HandleDamageDealt` (Unit.cpp:1235-1258) carries no `damagetype` guard, matching the chokepoint placement. Pinned by `durability_pct_loss_floors_at_one_point`, `a_negative_durability_hit_repairs_the_item_to_full`, `a_battleground_death_to_a_creature_costs_no_durability`, `a_leech_tick_kill_costs_no_durability_but_a_dot_tick_kill_does`, `an_instakill_costs_no_durability` (`cargo nextest run -p world-core --run-ignored all -E 'test(/durability/)'` green 2026-08-03).

# Acknowledged divergences
- The parry/absorb/block durability configs (`CONFIG_FLOAT_RATE_DURABILITY_LOSS_PARRY`
  /`_ABSORB`/`_BLOCK`, World.cpp:466-468) are declared in World.h but never consumed
  anywhere in classic `src/game` — only `_DAMAGE` is read. The Rust port correctly
  models just the `_DAMAGE` (0.5%) roll and omits the dead ones. Not a finding.
- The 0.5% chance is hard-coded in Rust (`< 0.5`) rather than read from a config knob.
  Upstream's default for `DurabilityLossChance.Damage` is `0.5f` (World.cpp:465), so the
  observable behavior on a default config matches. This is the standard
  "config-default-as-constant" idiom seen elsewhere in the port; only a finding if an
  operator-tunable knob is required, which it is not for parity. Noted, not flagged.
- `roll_chance_f(0.5)` is `0.5 > rand_chance()` over [0,100); Rust uses
  `rand::rng().random_range(0.0..100.0) < 0.5`. The `>`/`<` mirror is equivalent for a
  uniform and the `==0.5` boundary is measure-zero. Equivalent distribution.
- Slot pick: C++ `urand(0, EQUIPMENT_SLOT_END-1)` = `urand(0,18)`; Rust
  `0..=LAST_EQUIPMENT_SLOT` with `LAST_EQUIPMENT_SLOT = 18` (inventory.rs:71). Same 19
  slots, same "lose a point only if that slot holds an item" semantics
  (`DurabilityPointLossForEquipSlot` → `DurabilityPointsLoss(item, 1)` vs the
  `find(... slot == slot && max_durability>0 && durability>0)` guard). Faithful.
- Point clamp: C++ clamps `pNewDurability` to `[0, maxDurability]` and re-applies item
  mods at the 0-boundary; Rust guards `durability > 0` then does `durability -= 1`, which
  cannot underflow. The Rust port does not run an `_ApplyItemMods` equivalent on the
  reach-zero edge, but that is an item-stat-removal concern outside this slice's scope
  (per-point loss) and the death/repair audits already cover stat application — not
  flagged here.

# Deferred (tracked)
None. KNOWN frames this as an untracked gap ("only death loss"), not a "Missing — owners"
deferral, so F1 is reported as a finding (see Ledger discrepancy below).

# Ledger & tag discrepancies
- The npc_vendor / NPC-interactions note recorded "combat-attrition durability loss
  (only death loss)" as a gap. This is **out of date**: combat-attrition durability loss
  IS implemented for the melee path (world.rs:6949 + 23209-23218). The accurate residual
  gap is narrower — F1: it does not yet cover spell/ranged/DoT damage. The ledger note
  should be updated to reflect "melee-only; missing the non-melee `DealDamage` coverage"
  rather than "only death loss".
- Provenance tags verified accurate: world.rs:6948 tags
  `Player::DurabilityPointLossForEquipSlot`, and world.rs:23211 tags
  `Unit::HandleDamageDealt (HIT DONE / HIT TAKEN durability rolls)`. The function in
  current classic HEAD is `Unit::DealDamage` (Unit.cpp:900), not `HandleDamageDealt`
  (likely the pre-refactor name in an earlier sync); the named symbol no longer exists.
  Minor: refresh the tag to `Unit::DealDamage` and note the rolls are not melee-gated.

# Out of scope
None encountered (no Eluna/PlayerBot/AHBot/SOAP paths in this slice).

# Coverage
- C++ symbols in slice: `Unit::DealDamage` durability block (Unit.cpp:1235-1258),
  `Player::DurabilityPointsLoss` (4652), `DurabilityPointLossForEquipSlot` (4679),
  `DurabilityLossAll` (4573), `DurabilityLoss` (4599), `DurabilityPointsLossAll` (4626),
  config `DurabilityLossChance.Damage`/`.Absorb`/`.Parry`/`.Block` (World.cpp:465-468).
  Mapped via Rust counterparts: `durability_point_loss` (world.rs:6949 ↔ PointsLoss +
  PointLossForEquipSlot), `durability_loss_all` (world.rs:6912 ↔ DurabilityLossAll, used
  by death 0.10 / spirit-healer 0.25), melee roll sites (23213-23217 ↔ DealDamage
  HIT DONE/TAKEN). Missing coverage in Rust: the non-melee invocation of the
  HIT DONE/HIT TAKEN rolls (F1). `_ABSORB`/`_PARRY`/`_BLOCK` configs are dead upstream,
  correctly absent in Rust.
- Delegated (wow_srp/gtker): none — durability is hand-modeled item state + a partial
  `durability_update` UPDATE_OBJECT, not a typed-crate wire layout.
- Tests run: none available (no TEST_CMD provided). Static read-only verification only.
