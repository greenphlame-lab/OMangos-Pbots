---
area: XP / leveling formulas
slice: MaNGOS::XP (GetGrayLevel, GetZeroDifference, BaseGain, Gain, xp_in_group_rate) + Player::GiveXP / RewardSinglePlayerAtKill + Group::RewardGroupAtKill split
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-14
---

# Summary
The headline formulas are faithful: `gray_level` reproduces `GetGrayLevel`
bracket-for-bracket, the `GetZeroDifference` taper table is exact, `BaseGain`
(base = lvl*5+45, +5%/level capped at 4, the ZD taper below level) is exact,
and `group_xp_rate` matches `xp_in_group_rate` constant-for-constant (1.166 /
1.3 / 1.4 / max(1-0.05n, 0.01)). The group level-weighted split
(rate = group_rate * level/sum_level; full vs half-and-one on the top member
being non-gray; std::round) is a faithful port of `RewardGroupAtKill_helper`.
However the row is `ported`, so its completeness is under audit, and several
behaviors of the C++ `Gain`/`BaseGain` path are not reproduced: (F1) the
zero-XP gate uses `gray_level` instead of `IsTrivialLevelDifference`, which
diverges at level 60 (a 60 killing a 48-51 mob earns ~101-162 XP upstream, 0
here); (F2) the per-creature `ExperienceMultiplier` and the
damage-done-by-others scaling are dropped; (F3) elites get a flat 2.0x, but a
5-man instance elite should be 2.5x; (F4) base XP truncates where `Gain` does
`nearbyint`, under-awarding ~1 XP on every fractional kill; (F5)
totem/pet/critter/no-XP creatures are not excluded. None of these are listed
as deferred in the `ported` ledger row, so all are findings.

# Findings

## F1: zero-XP gate uses gray_level, not IsTrivialLevelDifference — wrong at level 60 [severity: major]
- C++: src/game/Tools/Formulas.h:346-364 (`BaseGain`) gates below-level XP on
  `!IsTrivialLevelDifference(unit_level, mob_level)` (lines 240-272). The
  trivial cutoff for a level-60 unit is `diff > 12`, i.e. mobs below level 48.
- Rust: crates/world-core/src/combat.rs:552 (`xp_gain`) returns 0 when
  `mob_level <= gray_level(player_level)`. `gray_level(60)` = 60-9 = 51.
- Difference: `IsTrivialLevelDifference` and `mob <= gray_level` agree on every
  bracket except level 60. There, upstream awards XP for mobs 48/49/50/51
  (BaseGain ~= 101.5 / 121.8 / 142.1 / 162.4) while the Rust port returns 0. A
  level-60 player grinding level 48-51 mobs (a routine endgame scenario) gets
  no XP in the Rust port. The same substitution appears in the group path
  (world.rs:19661 `mob_level > gray_level(p.level)` for `max_non_gray`), so a
  level-60 group member is wrongly treated as "all gray" against a 48-51 kill.
- Suggested fix: port `IsTrivialLevelDifference` and use it as the zero-XP gate
  in `xp_gain` and as the non-gray test in `award_group_kill_xp`, instead of
  `gray_level`. (Keep `gray_level` for the Soul-Shard / color-code paths where
  the C++ genuinely uses `GetGrayLevel`.)
- Resolution: done as suggested, both halves, re-verified 2026-08-02.
  `combat::is_trivial_level` (`crates/world-core/src/combat.rs:966-985`) ports
  `MaNGOS::XP::IsTrivialLevelDifference`: it returns false when `player_level <= mob_level`, then
  compares `player_level - mob_level` against a cutoff selected by `player_level / 5` (4/4/5/5/6/6/
  7/7/8/9/10/11, else 12) — the brackets by number, and 12 for level 60, so mobs 48-51 pay again.
  Its doc comment names the level-60 divergence from `gray_level` explicitly. It is the zero-XP gate
  in `xp_gain` (`combat.rs:1035-1037`) and the non-gray test in the group path —
  `if !combat::is_trivial_level(p.level, mob_level) { max_non_gray = max_non_gray.max(p.level); }`
  (`crates/world-core/src/world.rs:41233-41235`). `gray_level` (`combat.rs:950-963`) survives for
  the paths where the reference really calls `GetGrayLevel`.

## F2: per-creature ExperienceMultiplier and damage-by-others scaling dropped [severity: major]
- C++: src/game/Tools/Formulas.h:383-385 (`Gain`) multiplies by
  `GetCreatureInfo()->ExperienceMultiplier` (creature_template field) and then
  by `GetModifierXpBasedOnDamageReceived` (Unit.cpp:12416-12428: XP scales down
  by the fraction of the mob's max HP that non-tappers dealt; >=100% -> 0 XP).
- Rust: crates/world-core/src/combat.rs:546 `xp_gain` applies neither; the
  creature model carries no `experience_multiplier` and `award_kill_xp`
  (world.rs:19614) tracks no "damage done by others".
- Difference: creatures with a non-1.0 ExperienceMultiplier pay the wrong XP;
  any kill where a guard / another player / a pet dealt a share of the damage
  pays full XP in Rust instead of the reduced amount (or zero when the helper
  did >= the mob's full HP). Concrete: a mob with ExperienceMultiplier 0.5
  pays double the intended XP.
- Suggested fix: thread `experience_multiplier` from creature_template into the
  creature model and into `xp_gain`; track non-tapper damage on the creature
  and apply the `GetModifierXpBasedOnDamageReceived` fraction before rounding.
- Resolution: both halves done as suggested, re-verified 2026-08-02.
  MULTIPLIER: `Creature::experience_multiplier` (`crates/world-core/src/entities.rs`, beside
  `creature_type` at `:974` and `grants_no_xp` at `:980`) is read by `award_kill_xp` as
  `creature.experience_multiplier * self.sim.config.rate.xp.kill`
  (`crates/world-core/src/world.rs:41166`) — the configured kill rate is folded into the same
  scalar, so the solo and group paths cannot disagree — and `xp_gain` applies it as
  `let xp = xp * experience_multiplier;` (`crates/world-core/src/combat.rs:1058`).
  DAMAGE BY OTHERS: `Creature` carries runtime `tapper: Option<ObjectGuid>` and
  `damage_by_others: u32` (`entities.rs:991`, reset on respawn at `world.rs:22414`);
  `record_tap_damage` (`world.rs:41763-41792`, called from `apply_damage` at `world.rs:38630`)
  makes the first player-controlled dealer the tapper and otherwise accrues damage from anyone
  outside the tapper's group — resolving a pet/guardian to its owner via `controlling_player`, which
  is what `SetLootRecipient` plus the `!IsInGroup(player)` branch of `Unit::DealDamage` do.
  `xp_gain` then takes `damage_done_fraction` and, BEFORE the single rounding step, does
  `if damage_done_fraction >= 1.0 { return 0; }` and `let xp = xp * (1.0 -
  damage_done_fraction.max(0.0));` (`combat.rs:1061-1064`), porting
  `GetModifierXpBasedOnDamageReceived`. Pinned by `combat::tests::damage_by_others_scales_the_award_down`
  (`combat.rs:2168`) and `::experience_multiplier_scales_the_award` (`combat.rs:2162`).

## F3: elite multiplier is a flat 2.0x; 5-man instance elites should be 2.5x [severity: minor]
- C++: src/game/Tools/Formulas.h:375-381 (`Gain`): elite in a non-raid dungeon
  (`Map::IsNoRaid()` == `IsNonRaidDungeon()` == map_type MAP_INSTANCE, i.e. a
  5-man instance) -> `*= 2.5f`; elite anywhere else (open world or raid map)
  -> `*= 2.0f`.
- Rust: crates/world-core/src/combat.rs:571 `if elite { xp * 2.0 }` always; the
  function takes only `elite: bool` and no map context. Test
  combat.rs:960-963 pins the 2.0x behavior.
- Difference: every elite killed inside a 5-man instance awards 2.0x instead of
  2.5x — a 20% XP shortfall on all dungeon elite kills. Open-world and raid
  elites are correct.
- Suggested fix: pass the map kind (or an `is_non_raid_dungeon` bool) into
  `xp_gain` and use 2.5x in that case; update the test.
- Resolution: done exactly as suggested, test included, re-verified 2026-08-02. `xp_gain` takes
  `in_5man_dungeon: bool` (`crates/world-core/src/combat.rs:1025`) and applies
  `xp * if in_5man_dungeon { 2.5 } else { 2.0 }` (`combat.rs:1053-1057`); the caller fills it from
  `self.sim.dbc.is_non_raid_dungeon(self.sim.map_id)` (`crates/world-core/src/world.rs:41167`),
  which is `Map.dbc InstanceType == GROUP_INSTANCE` — upstream's `Map::IsNoRaid()`. The test this
  finding named as pinning the WRONG value was renamed rather than deleted:
  `combat::tests::elite_kills_pay_double_in_the_open_world` (`combat.rs:2151`) now says which case
  it pins, and `::five_man_dungeon_elites_pay_two_and_a_half` (`combat.rs:2156`) covers the other.

## F4: base XP truncates where Gain uses nearbyint — off-by-one low on fractional kills [severity: minor]
- C++: src/game/Tools/Formulas.h:387 (`Gain`):
  `(uint32)(std::nearbyint(xp_gain * RATE_XP_KILL))` — round to nearest.
- Rust: crates/world-core/src/combat.rs:572 `xp.max(0.0) as u32` — truncates
  toward zero. (The group path computes `base` from this truncated `xp_gain`
  before its own `round`, world.rs:19669/19688.)
- Difference: with the default RATE_XP_KILL = 1.0 (World.cpp:428), the only
  remaining difference is round-vs-truncate of the base. 216 of the 60x70
  level pairs differ by 1 XP (e.g. pl5/mob6 = 73.5 -> upstream 74, Rust 73;
  pl5/mob1 = 14.0(-eps) -> 14 vs 13). The Rust port systematically awards ~1
  XP less than upstream on every fractional kill — pervasive though small.
- Suggested fix: round the final XP (`(xp).round() as u32`) in `xp_gain`, and
  feed the group split from a rounded base, to match `nearbyint`.
- Resolution: done, with the suggestion's own rounding mode corrected, re-verified 2026-08-02.
  `xp_gain` ends `xp.max(0.0).round_ties_even() as u32` (`crates/world-core/src/combat.rs:1067`),
  NOT the `.round()` this bullet suggested: `nearbyint` under the default FP rounding mode is
  round-half-to-even, while Rust's `f32::round` breaks ties away from zero, which is off by one at
  an exact `.5` over an even integer. The comment at `combat.rs:1065-1066` records that. The group
  split is fed from the rounded value — `let base = f64::from(combat::xp_gain(max_non_gray, ...))`
  (`crates/world-core/src/world.rs:41241-41248`) — so the truncated-base problem this finding
  described is gone as well.

## F5: totem / pet / critter / no-XP creatures are not excluded [severity: minor]
- C++: src/game/Tools/Formulas.h:368-369 (`Gain`): returns 0 for
  `IsTotem() || IsPet() || IsNoXp() || IsCritter()`.
- Rust: crates/world-core/src/world.rs:19614-19634 (`award_kill_xp`) and
  combat.rs:546 (`xp_gain`) apply no such exclusion; the creature model carries
  no critter/totem/no-XP marker (grep found none).
- Difference: killing a type-CRITTER mob (rabbit, etc.), a totem, or a creature
  flagged CREATURE_FLAG_EXTRA_NO_XP awards normal XP in the Rust port; upstream
  awards 0. Temp-summon kills also route through `award_kill_xp`
  (world.rs:19492) with no totem/pet guard.
- Suggested fix: model creature type (critter) and the no-XP extra flag, and
  short-circuit `xp_gain`/`award_kill_xp` to 0 for those + totems/pets, as
  `Gain` does.
- Resolution: done as suggested, on the `award_kill_xp` side (which is where every kill funnels,
  temp summons included), re-verified 2026-08-02. `Creature` gained `creature_type`
  (`crates/world-core/src/entities.rs:974`, from `creature_template.creaturetype`) with
  `is_critter()` = `self.creature_type == 8` (`entities.rs:1031`), and `grants_no_xp`
  (`entities.rs:980`, from `staticflags1 & 0x2` = `CreatureStaticFlags::NO_XP`). The guard is
  `if is_critter || no_xp || self.controlling_player(victim).is_player() { return; }`
  (`crates/world-core/src/world.rs:41170-41175`), which covers the totem and pet arms of
  `Gain`'s `IsTotem() || IsPet() || IsNoXp() || IsCritter()` by asking whether a player controls the
  victim — one test instead of two markers. It sits ahead of both the solo and group award paths,
  so the temp-summon route this finding called out is covered by construction. CONSTANTS CHECKED BY
  NUMBER: creature type 8 is CRITTER and the NO_XP static flag is bit 0x2.

# Acknowledged divergences
- Manager singleton -> map-owned service (`Group::RewardGroupAtKill` ->
  `World::award_group_kill_xp`): PARITY idiom.
- RATE_XP_KILL config knob omitted: default is 1.0 (World.cpp:428), so the
  default-config behavior matches; treated as a YAGNI config gap, not a finding
  (folded into F4 since it interacts with the rounding).
- `GetGrayLevel` (combat.rs:525) and `GetZeroDifference` table (combat.rs:555):
  verified value-for-value against Formulas.h:306-344 — exact.
- `xp_in_group_rate` -> `group_xp_rate` (world.rs:6779): constants and the
  `max(1-0.05n, 0.01)` tail verified exact against Formulas.h:390-408.
- Group split full-vs-half logic and `std::round` (world.rs:19672-19688):
  faithful to `RewardGroupAtKill_helper` (Group.cpp:1540-1545).
- `IsElite` rank mapping `!matches!(rank, 0|4)` (world.rs:19621) matches
  Creature.h:658-665 (rank != NORMAL && != RARE).
- `GiveXP` max-level guard / rested draw / level-up loop (world.rs:19697)
  mirror Player.cpp:2700-2741.

# Deferred (tracked)
None. The `ported` XP/leveling ledger row (UPSTREAM_SYNC.md:51) carries no
"Missing — owners" caveat for the kill-XP formula, so none of F1-F5 are
tracked deferrals — all are findings against a completeness claim.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:51 marks XP/leveling `ported` with no caveats, but the
  `Gain` wrapper is only partially reproduced (F1-F5: trivial-difference gate,
  ExperienceMultiplier, damage-by-others, 2.5x dungeon elite, nearbyint,
  totem/pet/critter/no-XP exclusions). The row overstates completeness; it
  should either land these or downgrade to `partial` with a Missing-owners
  list.
- combat.rs:538 tags `xp_gain` as `MaNGOS::XP::BaseGain`/`Gain`, but the
  function reproduces `BaseGain` plus only the elite branch of `Gain`; the
  remaining `Gain` steps (exclusions, ExperienceMultiplier, damage modifier,
  rate, nearbyint) are absent. The tag claims more than the code does.
- combat.rs:552 implements the below-level zero gate via `gray_level`, but the
  upstream `BaseGain` uses `IsTrivialLevelDifference`; the two are not
  interchangeable at level 60 (F1). No `IsTrivialLevelDifference` port exists
  in the slice.

# Out of scope
None encountered (the Honor namespace in Formulas.h is outside this slice and
was not audited).

# Coverage
- C++ symbols in slice: 8 (`GetGrayLevel`, `GetZeroDifference`, `BaseGain`,
  `Gain`, `xp_in_group_rate`, `IsTrivialLevelDifference`, `Player::GiveXP`,
  `RewardSinglePlayerAtKill` + `Group::RewardGroupAtKill`/`_helper`/
  `GetDataForXPAtKill`). Mapped via tags: `GetGrayLevel`->gray_level,
  BaseGain/Gain->xp_gain, xp_in_group_rate->group_xp_rate, GiveXP->grant_xp,
  RewardGroupAtKill->award_group_kill_xp, RewardSinglePlayerAtKill->
  award_kill_xp. Not ported: `IsTrivialLevelDifference` (no Rust counterpart;
  root cause of F1).
- Constants verified by opening the upstream lines: gray-level brackets
  (Formulas.h:306-315), ZD table (330-344), base = lvl*5+45 and +5% cap-4
  (346-364), group-rate constants (390-408), elite 2.0/2.5 + RATE_XP_KILL
  (375-388 + World.cpp:428), IsElite ranks (Creature.h:658-665). All match
  except the gate (F1) and the 2.5x case (F3).
- Delegated (wow_srp/gtker): none in this slice.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib combat::` ->
  21 passed, 0 failed. Note combat.rs:960 `elite_kills_pay_double` pins the
  divergent 2.0x (F3), and there is no test covering the level-60 boundary
  (F1) or the nearbyint rounding (F4).

## Fix history (2026-06-14, first pass)
HISTORICAL — this note's "DEFERRED" list was worked off by the two passes below it; every claim in
all three notes was re-verified against today's tree on 2026-08-02 and moved into the matching
finding's own `- Resolution:` bullet with current `file:line`.

FIXED in commit (this) 2026-06-14: F1 — zero-XP gate now uses is_trivial_level (IsTrivialLevelDifference) so a level-60 earns from 48-51 mobs; F4 — final XP rounds (nearbyint) instead of truncating. DEFERRED: F2 (ExperienceMultiplier + damage-by-others — needs creature model + damage tracking), F3 (5-man elite 2.5x — instance-blocked), F5 (totem/pet/critter/no-XP exclusion — needs creature_type field).

## Fix history (F2-mult + F3 + F5)
FIXED 2026-06-14: the `Creature` model gained `creature_type` (`creaturetype`), `experience_multiplier` (`experiencemultiplier`), and `grants_no_xp` (`staticflags1 & 0x2` = `CreatureStaticFlags::NO_XP`), loaded by all three creature loaders. `xp_gain` now takes `in_5man_dungeon` and `experience_multiplier`: **F3** — elites pay ×2.5 in a 5-man dungeon (`Dbc::is_non_raid_dungeon`, `Map.dbc InstanceType == GROUP_INSTANCE`) and ×2.0 elsewhere; **F2 (multiplier)** — the per-template `ExperienceMultiplier` scales the award. **F5** — `award_kill_xp` returns 0 for a critter (`creature_type == 8`), a NO_XP creature, or any player-controlled pet/guardian/totem (`controlling_player(victim).is_player()`); the guard is centralized so temp-summon kills route through it too. Tests: `five_man_dungeon_elites_pay_two_and_a_half`, `experience_multiplier_scales_the_award`.

## Fix history (F2 damage-by-others)
FIXED 2026-06-14: tap-damage tracking added. `Creature` gained runtime `tapper: Option<ObjectGuid>` and `damage_by_others: u32` (reset on respawn). `apply_damage` → `record_tap_damage`: the first player(-controlled) dealer becomes the tapper; later damage from outside the tapper's group accrues to `damage_by_others` (mirrors `SetLootRecipient` + the `!IsInGroup(player)` branch of `Unit::DealDamage`). `xp_gain` gained `damage_done_fraction`; the award scales by `(1 − fraction)` and zeroes at ≥1.0 (`GetModifierXpBasedOnDamageReceived`), applied in float space before the single round. The rounding was also corrected to `round_ties_even` to match `nearbyint`'s default FP mode (plain `round` was off-by-one at exact `.5` over even integers). Tests: `damage_by_others_scales_the_award_down`. **All `Gain()` terms now ported; the xp row is faithful (F1–F5 closed; F3-instance is a no-op until instances run but correct when they do).**
