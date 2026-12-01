---
area: sweep
slice: "two paths compute the same quantity differently" — round 2
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARITY (F1-F4 resolved 2026-08-05; two candidates refuted)
generated: 2026-08-04
---

# Summary

A second pass of the audit pattern that has produced this campaign's highest-reach findings: **where
two code paths in this port compute the same quantity differently, one of them is a defect.** Round
one produced the `MELEE_LEEWAY` predicate, the creature speed multiplier, the energize power byte and
the raid-bind duplication. Round two produced six live candidates and two refutations.

The top candidate — `CallAssistance` recruiting by creature family where upstream recruits by
faction, 47,724 spawns rallying nobody — was verified and fixed the same day; it lives at
`entities__Creature_movement#F3`, not here. What follows is the remainder.

**These are sweep-filed hypotheses.** Each carries its own file:line evidence and a measured
reachability, but only the numbers marked MEASURED below were re-run by hand; the code claims have
not been independently re-verified against the oracle the way a fix demands. Treat each premise as a
hypothesis, exactly as this campaign's rules require — the sweep that produced them was itself
corrected on one baseline (it described the `detection` default as 20; it is 18, though its derived
counts were right).

# Findings

## F1: visibility distance is computed twice and the precise gate throws the widening away [severity: major]
- C++: `Map::GetVisibilityDistance` is per-map — instances and battlegrounds widen it past the
  continent's `BASE_VISIBILITY_DISTANCE`, and both the grid broad phase and the per-pair
  `IsVisibleForOrDetect` gate read the SAME value.
- Rust: `world.rs:17266` picks 100/170/533 from config for the broad-phase cell window, but the
  precise per-pair gate `visibility_distance_for` (`world.rs:73676`) hardcodes
  `BASE_VISIBILITY_DISTANCE = 100.0`. The widening is computed and then discarded.
- Difference: inside a dungeon, raid or battleground the broad phase admits a unit the precise gate
  then rejects, so the effective visibility is the continent's 100 yd whatever the map says.
- Reachability: **12,242 spawns on instanceable maps**, plus every player who zones into one.
- Suggested fix: `visibility_distance_for` must read the same per-map value the cell window does.
  Check which of the two is authoritative before moving either.
- Owner slice: `crates/world-core/src/world.rs`.
- Resolution (2026-08-04): **CONFIRMED and fixed.** The hypothesis held under verification, and the
  decisive evidence is that upstream has exactly ONE storage location — `Map::m_VisibleDistance`,
  set per map subclass at `Map.cpp:248` / `:1929` / `:2257` from `ObjectDefines.h:38-40`
  (100 / 170 / 533) — read by BOTH consumers: the broad phase at `Map.cpp:782`
  (`Cell::CalculateCellArea(..., GetVisibilityDistance())`) and the precise gate at `Unit.cpp:8497`
  → `ObjectVisibility.cpp:53-59`. They are the same quantity; the cell window is a quantisation of
  it, not an independently wider one. So the "a broad phase is allowed to be wider" defence does not
  apply.
  `run_map` computed the per-map value, handed it to the cell radius and then dropped it — it was
  never stored — while `visibility_distance_for` returned the continent constant on every map. Its
  own doc claimed "else the map-wide", which the code did not do. The value is now a
  `MapData::visibility_distance` field, one storage location as upstream has, and
  `BASE_VISIBILITY_DISTANCE` is deleted rather than left beside its replacement.
  Reach: **12,242 creature spawns on instanceable maps**, plus every player who zones into one.
  Pinned by `the_precise_visibility_gate_uses_this_maps_distance_not_the_continent_constant`. **The
  fixture must set the distance explicitly** — `TestMap::new()` leaves it at 100.0, which is also
  what the bug returned, so a test that did not change it would pass against unfixed code. That is
  the named dead-code hazard, and it is why the test sets 170 before asserting. Mutation-checked.
  Workspace 4,147 passing. NOT LIVE-VERIFIED.

## F2: the aggro base radius is hardcoded twice, and inconsistently [severity: major]
- C++: `Unit::GetAttackDistance` (`Entities/Unit.cpp:12099`) starts from
  `GetDetectionRange()` = `cinfo->Detection`, a per-template column.
- Rust: two different hardcoded bases — `AGGRO_RADIUS = 18.0` (`world.rs:1430`) and
  `detection_range() → 20.0` (`world.rs:6779`) — and neither reads the column.
- Difference: the two constants disagree with each other, and both ignore the data. **MEASURED
  2026-08-04**: the live default is **18** (10,224 of 10,384 templates), so the `18.0` site is
  accidentally right for the common case and the `20.0` site is wrong for every creature; **160
  templates differ from the default, over 2,381 spawns**, ranging 10 to 95. One template carries
  `detection = 0` and should never aggro on sight at all.
- Suggested fix: load `detection` as an entry-keyed side map (the `inhabit_types` /
  `creature_speeds` / `call_for_help_radii` pattern now used three times) and have both sites read
  it. Establish first which of the two constants is the real base — they cannot both be.
- Owner slice: `crates/world-core/src/world.rs`.
- Resolution (2026-08-04): **CONFIRMED and fixed**, with the framing corrected. **Neither constant
  was arbitrary, which is what made them look defensible**: `18` is `Unit::GetDetectionRange`'s
  virtual base (`Unit.h:2431`) and `20` is `Creature::m_detectionRange`'s constructor seed
  (`Creature.cpp:145`) that `LoadFromDB` always overwrites (`:480`). The real base is neither — it is
  `cinfo->Detection`, and `creature_template.detection` is declared in this port's own schema
  (`0001_initial_schema.sql`, `DEFAULT 18`) and read by nothing.
  Three things the verification established that the sweep had not: there is **no
  `MAX_CREATURE_ATTACK_RADIUS` clamp** in the formula (45 appears only as a grid-notify floor);
  **stealth is not a term** in it (stealth consumes `GetAttackDistance`, not the reverse); and
  **`detection = 0` means NEVER AGGRO** — `Unit.cpp:12099-12101` returns `0.0f` before the level term
  and before the 5-yard floor, so it can never be rescued into 5. A naive `unwrap_or(default)` would
  have done exactly that, and it is the sharpest trap in the change.
  `Rate.Creature.Aggro` was also unapplied though the config field existed; it multiplies AFTER the
  floor, so it scales the floor too.
  `AGGRO_RADIUS` is NOT deleted: four unrelated call sites (charm-victim search, pet target pick, a
  distance check, the bot scan multiplier) legitimately want an approximate aggro-sized radius, and
  deleting it broke them. It is re-documented as that, with an explicit note that it is no longer the
  formula's base. The bot avoid-ring now sizes on the mob's own detection too.
  Reach: **2,381 spawns over 160 templates**, the largest slice being `detection = 10` on 55
  templates / 1,418 spawns that were aggroing at 18.
  Pinned by `the_aggro_base_is_the_templates_detection_and_zero_means_never`. Mutation-checked twice:
  removing the zero short-circuit and ignoring the `base` argument each fail it. Workspace 4,148
  passing. **NOT LIVE-VERIFIED** — this changes pull ranges across the world in both directions.

## F3: `creature_template.schoolimmunemask` is never loaded, though its sibling is [severity: minor]
- C++: `CreatureInfo::SchoolImmuneMask` gives a creature blanket immunity to whole spell schools,
  independent of any aura.
- Rust: school immunity is aura-only (`aura_state.rs:107`, `world.rs:70079`). The sibling
  `mechanicimmunemask` IS loaded (`ai.rs:478`) — so exactly half of the upstream pair was ported,
  which is what makes this a two-paths finding rather than a plain gap.
- Reachability, **MEASURED**: **1,263 spawns over 237 templates** carry a non-zero mask.
- Suggested fix: load it beside `mechanicimmunemask` and fold it into the same immunity predicate.
- Owner slice: `crates/world-core/src/ai.rs`, `crates/world-core/src/world.rs`.
- Resolution (2026-08-05): **CONFIRMED and fixed.** Zero `.rs` hits for the column; it existed only
  in the DDL. Three things the verification settled that the sweep had not:
  **It is a MASK on both sides, never an index** — `Creature::IsImmuneToSpell` tests
  `SchoolImmuneMask & (1 << spellInfo->School)`, shifting the INDEX into the mask's space, and the
  live data carries 124 and 126, illegal as indices. Getting that backwards is the recurring
  by-number defect class here.
  **The two sources OR with the TEMPLATE arm first**, and because that arm sits ahead of
  `Unit::IsImmuneToSpell` it carries **no positive-spell carve-out** — a beneficial spell of an
  immune school is refused too. Its enclosing `if (!castOnSelf)` is ported as `caster != target`.
  **The template arm must sit ABOVE the `creature_immunities` empty-set early-out.** Measured
  independently: **141 of the 237 templates carrying a school mask have no `creature_immunities`
  row at all**, so gating on a non-empty set would have skipped them — 590 spawns of silent no-op
  that would have compiled clean and passed every existing test. That ordering is pinned.
  The suggested reuse of `load_mechanic_immune_masks` does NOT work: it is a `sqlx::query!` macro, so
  widening it needs the banned `cargo sqlx prepare`. A sibling runtime `query_as` side map is used
  instead — the fifth use of that idiom.
  Reach: **1,263 spawns over 237 templates**. Pinned by
  `a_templates_school_immunity_applies_without_any_creature_immunities_row`, mutation-checked twice
  (moving the check below the early-out, and dropping the template arm from `school_immune`).
  Workspace 4,150 passing. NOT LIVE-VERIFIED.

## F4: `Dbc::is_friendly` drops the second arm of `IsFriendlyTo` [severity: minor]
- C++: `FactionTemplateEntry::IsFriendlyTo` (`DBCStructure.h:425`) is
  `(friendGroupMask & entry.factionGroupMask) || (factionGroupMask & entry.friendGroupMask)` — a
  symmetric OR of two mask tests.
- Rust: `Dbc::is_friendly` has only the first arm. Callers hand-symmetrise `is_hostile` everywhere
  but never `is_friendly`, so the asymmetry is invisible at every call site.
- Reachability: not measurable from SQL — the relation is DBC-resident. The check to run is a walk
  of `FactionTemplate.dbc` counting pairs where the two arms disagree.
- Suggested fix: add the second arm. Measure the disagreeing pair count first; if it is zero on 1.12
  data this is a REFUTE.
- Owner slice: `crates/dbc/src/lib.rs`.
- Resolution (2026-08-05): **CONFIRMED — emphatically not the refute this could have been.** A
  byte-exact walk of `data/dbc/FactionTemplate.dbc` (314 records, self-validating: 2,205 non-zero +
  15,400 zero = 17,605 fields, record 0 decoding to the real Human row) found **2,422 of 98,596
  ordered pairs disagreeing** between the two arms after netting list precedence — 247 attacker
  templates, 126 target templates, **670 pairs spawn-backed on both sides**.
  The dominant archetype names the bug: **faction template 35, the classic *Friendly* template
  (`factionGroup = 0`, `friendGroup = 1`), on 2,273 live spawns.** It names everyone a friend but
  claims no group of its own, so the first arm alone answered "not friendly" to every player.
  The asymmetry with `is_hostile` is deliberate upstream and is now documented at the function, so it
  does not get "tidied" back: `IsFriendlyTo` ends in a symmetric OR, `IsHostileTo` in a single
  one-sided mask test.
  **A prior report's claim is struck**: `entities__Unit_relations.md` called `is_friendly` faithful.
  It was not, and that line should not be trusted by the next reader.
  One line at the fold, plus `is_friendly_tests_both_group_directions`, mutation-checked in both
  directions (dropping either arm fails a different assert). NOT LIVE-VERIFIED.

# Refuted (recorded so the next reader does not re-walk them)

- **`UnitCondition::IS_MOVING` hardcodes `false`** (`world.rs:74385`) with a stale comment, while
  `unit_moving_not_walking` (`world.rs:25190`) computes it properly. Traced
  `unit_condition 977 → combat_condition 1247 → 0 creature_spell_list rows`: **0 of 62,234 reach**.
  The comment is wrong and worth fixing; the code is not.
- **`item_template.rangedmodrange` is unread**, but all 234 player-equippable ranged weapons carry
  100 (×1.00); the only 18 non-100 rows are `Monster - ...` display items. **Player reach 0.** Do
  not port.

# Checked and consistent

`is_player_controlled` / `player_controlled` / `controlling_player`; `unit_bounding_radius`;
`combat_reach` / `BASE_MELEERANGE_OFFSET`; the 11 duplicated `INTERACTION_DISTANCE` sites (all 5.0,
matching `ObjectDefines.h` by number); `power_kind` vs `creature_power_kind`.

# Method note for the next sweep

`rg` output in the auditing environment was observed to elide the searched token from a printed line
(a line reading `SELECT entry, mechanicimmunemask FROM ...` came back as `SELECT entry, n FROM ...`).
**Absence in an `rg` result is not evidence** — re-check with `grep`. F3 above was nearly missed
because of it, which is a sharper version of the standing "grep three ways" rule.
