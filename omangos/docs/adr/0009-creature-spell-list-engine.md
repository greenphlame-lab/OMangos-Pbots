# ADR 0009 — Creature spell-list engine

- Status: accepted
- Date: 2026-06-17

## Context

The overnight ScriptDevAI porting loop cleared every dungeon/raid boss whose abilities live in its
C++ `ExecuteAction` (~39 boss AIs: all of the clean Molten Core / Blackwing Lair drakes / BRD /
BRS / AQ20 / AQ40 / Scarlet Monastery / Scholomance / Stratholme / Maraudon set). The remaining
named bosses — **all of Zul'Gurub** (Venoxis, Jeklik, Mar'li, Thekal, Arlokk, Mandokir, Renataki,
Hakkar) and **all of Naxxramas** (Anub'Rekhan, Faerlina, Maexxna, Noth, Heigan, Loatheb,
Patchwerk, Grobbulus, Gluth, Thaddius/Stalagg/Feugen, Gothik, Razuvious, Sapphiron, Kel'Thuzad)
plus several AQ40 — moved their ability rotations **out of the script** and into the data-driven
`creature_spell_list` system in newer CMaNGOS. Their `boss_*.cpp` now contains only the special
mechanics (phase swaps, Heigan's dance, Thaddius polarity, …); the spells themselves come from the
list. Our `crates/content` ports of these would be empty shells without the list firing.

The data is **already present** in our transpiled `vanilla` schema (not a data-block):

- `creature_template.spelllist` / `charmedspelllist` — the list id a creature uses (0 = none).
  **235** creatures carry a non-zero `spelllist`.
- `creature_spell_list_entry` (704 rows) — list header: `id`, `name`, `chancesupportaction`,
  `chancerangedattack`.
- `creature_spell_list` (1802 rows) — one row per spell in a list: `id` (list), `position`,
  `spellid`, `flags`, `combatcondition`, `targetid`, `scriptid`, `availability`, `probability`,
  `initialmin`/`initialmax` (first cast delay), `repeatmin`/`repeatmax` (recast delay).
- `creature_spell_targeting` — `targetid` → `(type, param1, param2, param3, unitcondition)`.
  `type 0` = hardcoded (0 none, 1 current/victim, 2 self, 3–6 friendly dispel/missing-buff,
  7 current-not-alone); `type 1` = attack (100 random player, 101 random non-tank, …);
  `type 2` = support.

The engine does **not** load or fire any of this today (no `creature_spell_list` reference in
`crates/world-core`). It is therefore an **infra-block**, not a data-block, and `/loop` was directed
(user decision, 2026-06-17) to build the engine.

`SpellListFlags`: `SUPPORT_ACTION` (1), `RANGED_ACTION` (2), `CATEGORY_COOLDOWN` (4),
`NON_BLOCKING` (8). The list header's `ChanceSupportAction` / `ChanceRangedAttack` gate whether a
support/ranged action is rolled on a given turn.

## Decision

**Build a data-driven spell-list runner that fires from the existing creature AI tick, parallel to
EventAI — not a replacement for the hand-written `CreatureScript`s.** A boss's `CreatureScript`
(when present) keeps owning its *special mechanics* (phases, movement, `SetSpellList` swaps); the
runner owns the *ability rotation* read from the list. A creature with `spelllist != 0` and no
script still does its full rotation.

Shape (mirrors `game/AI/BaseAI/CombatAI`'s spell-list handling):

- **Load** the three tables at startup into shared, `Arc`-shared read-only structures owned by the
  script/AI services (like the existing `ai_store`): `HashMap<list_id, SpellList>` where
  `SpellList { support_chance, ranged_chance, spells: Vec<SpellListSpell> }`, and
  `HashMap<target_id, SpellListTargeting>`. `creature_template.spelllist` is read into the creature
  entity at spawn.
- **Per-creature runtime state**: a `SpellListRunner` (active list id + per-position next-cast
  `Instant`), created when a creature with a list enters combat, reset on evade. Lives in a
  `HashMap<ObjectGuid, SpellListRunner>` on the map task next to `creature_scripts`.
- **Fire** in `ai_tick` (the existing 500 ms creature-AI cadence): for each in-combat creature with
  a runner, walk its due positions; for each, roll `probability`, check `combatcondition`, resolve
  `targetid` → a target, and cast (respecting `CATEGORY_COOLDOWN` / `NON_BLOCKING` flags). Re-arm
  with `repeatmin/max`. The "one action per turn" support/ranged-chance rolling is honoured.
- **Target resolution** reuses existing `ScriptCtx`/task selectors: hardcoded current → victim,
  self → me, friendly-missing-buff → `lowest_hp_friendly` proxy + aura check, attack-random →
  `random_attacker`, non-tank → a skip-tank variant. Exotic `creature_spell_targeting` rows (AOE
  geometry, param-driven) start as nearest-equivalent approximations, noted per row.
- **`SetSpellList`** becomes a `ScriptCtx::set_spell_list(list_id)` verb so a phased boss's script
  swaps its active list (Venoxis/Thekal phase lists, etc.).
- **Compatibility**: `creature_template_spells` (the older per-entry totem/pet spell set the engine
  already understands) is untouched; a creature uses at most one of the two. The list header's
  `Disabled` flag (the C++ compat layer) is honoured.

## Consequences

- Unblocks ~16 named ZG/Naxx bosses' ability rotations at once, plus ~200 trash/elite spell users,
  from data already in the DB — no per-boss script needed for the rotation.
- The bosses' *special mechanics* still need their `boss_*.cpp` (phases, dances, polarity, the
  Razuvious understudy mind-control, Hakkar's blood siphon, …) ported on top; the runner is the
  floor, not the whole fight.
- Risk is concentrated in the firing tick (touches the hot creature-AI loop). Mitigated by gating
  all work behind "creature has a non-zero `spelllist`" (the 235-of-N minority) and shipping in
  green slices.

### Slicing plan

1. **Loader + data model** — load the three tables into `Arc`-shared maps; read `spelllist` onto
   the creature entity; a `set_spell_list` ScriptCtx verb. (No firing yet; wired so it is not dead
   code by storing the runner + exposing the verb, with the tick stub reading the list.)
2. **Firing tick** — the per-position timer loop in `ai_tick` with probability + the hardcoded
   (self/current) and attack-random target types; the support/ranged-chance turn roll.
3. **Full target resolution** — friendly dispel / missing-buff / non-tank / not-alone +
   `combatcondition` gates + the category-cooldown / non-blocking flags.
4. **Phased lists** — `set_spell_list` consumers (the ZG priest bosses) + their special-mechanic
   scripts layered on top.

Each slice is one self-contained, tree-green commit; bosses light up incrementally as slices land.
