---
area: entities (Player skill subsystem)
slice: SetSkill / UpdateSkill / UpdateSkillsForLevel / UpdateSkillsToMaxSkillsForLevel / UpdateWeaponSkill / UpdateCraftSkill / UpdateGatherSkill / UpdateFishingSkill / GetSkillValue / GetSkillMaxForLevel / GetSkillStep / UpdateSkillPro / UpdateCombatSkills / GetSkillInfo (race/class gate)
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: PARTIAL (F3 resolved 2026-08-03; F1 and F2 STAY OPEN — each landed only half: F1 fixed the
  skill-up table but dropped upstream's CanUseItem fist->SKILL_FIST_WEAPONS override, F2 fixed the
  level cap but not the SKILL_FLAG_MAXIMIZED value-push)
---

# Summary
The packed-triplet field layout (id+step / value+max / temp+perm), the SkillRaceClassInfo
race/class fit gate (`mask_bit = 1 << (id-1)`), `GetSkillMaxForLevel = level*5`, the
UpdateSkillPro orange/yellow/green/gray bands (1000/750/250/0 per-mille on a `1..=1000`
inclusive roll, success = roll <= chance), the craft and gather chance ladders (incl. the
`red==1 -> 5` clamp and the mining/skinning `>> value/75` decay), and the UpdateCombatSkills
weapon/defense on-hit chance (`max(1,room/5)/(cap/5)*100`, +2%*int for weapons) all match the
C++ faithfully. Three real divergences: (F1) the fist- and spear-weapon skill-line constants in
the weapon-skill table are wrong (fist -> 473 instead of UNARMED 162; spear -> 297 instead of
ASSASSINATION 253), which corrupts both melee skill-up and item-proficiency lookups; (F2)
`Player::UpdateSkillsForLevel` is not called on level-up, so weapon/defense caps are not raised
to the new `level*5` (and ALWAYS_MAX / SKILL_FLAG_MAXIMIZED maximization never happens); (F3)
fishing skill-up is routed through `gather_skill_up` (gray/green/yellow band every reel-in)
instead of the C++ `SPELL_ATTR_EX_SPECIAL_SKILLUP` step counter with a fixed 100% chance.

# Findings

## F1: Fist- and spear-weapon skill-line constants are wrong [severity: major]
- C++: src/game/Entities/Item.cpp:577-584 (`Item::GetSkill`, `item_weapon_skills[]`) with
  enum values in src/game/Globals/SharedDefines.h:1287-1392 and subclasses in
  src/game/Entities/ItemPrototype.h:208/212. Subclass 13 (FIST) maps to `SKILL_UNARMED` = 162;
  subclass 17 (SPEAR) maps to `SKILL_ASSASSINATION` = 253.
- Rust: crates/world-core/src/combat.rs:518-536 (`weapon_skill_id`). `13 => 473` (the modern
  `SKILL_FIST_WEAPONS` id, which does NOT exist as a player skill line in 1.12.1) and
  `17 => 297` (not a skill id at all in SharedDefines). Tag: `upstream: Item.cpp Item::GetSkill`.
- Difference: Equip a fist weapon (subclass 13 — common in vanilla) and melee a creature:
  `try_skill_up` (world.rs:38396) looks up skill 473, which the player does not have, so
  `position(...)` returns None and the unarmed/fist skill never rises. A spear (subclass 17)
  looks up 297, also absent. The same table backs `inventory::required_skill`
  (inventory.rs:153), so `CanUseItem` proficiency gating reads the wrong (non-existent) line
  for fist/spear items. This is a constant-value miss exactly of the kind the audit guards
  against: the names look plausible but the 1.12.1 values are 162 and 253.
- Suggested fix: map subclass 13 -> 162 and subclass 17 -> 253 to match the vanilla table; add
  table tests for `weapon_skill_id(2,13)` and `(2,17)`.
- Status 2026-08-03: HALF FIXED, DO NOT CLOSE. The table half holds — `weapon_skill_id` in
  `crates/world-core/src/combat.rs` maps subclass 17 -> 253 explicitly and subclass 13 -> `SKILL_UNARMED`
  162 through the `_` default, matching `item_weapon_skills[]` in `Item::GetSkill` (Item.cpp:575-584),
  and `fist_and_spear_map_to_their_vanilla_skill_lines` + `dagger_subclass_maps_to_the_dagger_skill`
  pass (`cargo nextest run -p world-core -E 'test(/weapon_skill/)'` green 2026-08-03). But the other
  consumer this finding names, `inventory::required_skill` feeding `inventory::usable_by`
  (`crates/world-core/src/inventory.rs`), is now wrong in the opposite direction: upstream's
  `Player::CanUseItem(Item*)` (Player.cpp:9855-9861) overrides the fist case before the presence test —
  `if (pProto->SubClass == ITEM_SUBCLASS_WEAPON_FIST) skill = SKILL_FIST_WEAPONS;` then
  `if (!GetSkillValue(skill)) return EQUIP_ERR_NO_REQUIRED_PROFICIENCY` — so the equip gate reads 473
  where the skill-up table reads 162. The port has no such override, so the fist-weapon proficiency gate
  is gone. Measured on the live DB 2026-08-03: all 40 `class=2 subclass=13` `item_template` rows have
  `requiredskill = 0` and 38 have `allowableclass = -1`, so `required_skill` is the only gate;
  21812/21813 characters know skill 162, while 846 level-10+ paladins/priests/mages/warlocks
  (classes 2/5/8/9, 108+287+227+224) know skill 473 not at all — every one of them can now equip any
  fist weapon, which upstream refuses. Missing: the `ITEM_SUBCLASS_WEAPON_FIST -> SKILL_FIST_WEAPONS`
  override on the CanUseItem path only (the skill-up/melee path must keep 162).
- Resolution: FIXED — `inventory::required_skill` now answers `(2, 13) => Some(473)` ahead of its
  `(2, _) => weapon_skill_id(..)` arm, porting `Player::CanUseItem(Item*)`'s
  `if (pProto->SubClass == ITEM_SUBCLASS_WEAPON_FIST) skill = SKILL_FIST_WEAPONS;`
  (`Player.cpp:9856-9859`). Constants checked by number: `ITEM_SUBCLASS_WEAPON_FIST` 13
  (`ItemPrototype.h:208`), `SKILL_FIST_WEAPONS` 473 (`SharedDefines.h:1383`), `SKILL_UNARMED` 162
  (`:1323`).
  **Deliberately NOT pushed into `weapon_skill_id`**, which is the whole point of the divergence
  upstream comments on ("Fist weapons use unarmed skill calculations, but we must query fist weapon
  skill presence to use this item"): that function is shared by the skill-up path, the melee path and
  `update/player_create.rs`, all of which must keep answering 162. The test asserts both halves in one
  place so a future edit cannot collapse them.
  **Both callers of `required_skill` were checked before choosing the site**, because the obvious
  location is not always the right one — `usable_by` (the equip gate) and `auction.rs:560` (the
  auction house's usable-items filter) are each modelling `CanUseItem`'s `GetSkill()` branch, and
  the auction call site says so in its own comment. So the override belongs in the shared helper, not
  at one call site.
  Re-measured live at HEAD, all three figures confirming the 2026-08-03 note: all **40**
  `class = 2 subclass = 13` `item_template` rows carry `requiredskill = 0`, so `required_skill` is the
  only gate; **21,812 of 21,813** characters know skill 162; and **846** level-10+ paladins, priests,
  mages and warlocks know 473 not at all — every one of them could equip any fist weapon, which
  upstream refuses.
  RED first: `left: Some(162)` against `right: Some(473)`. Mutation-checked — deleting the `(2, 13)`
  arm fails exactly one of world-core's 1,629 tests. `cargo clippy -p world-core --all-targets
  -D warnings` clean.

## F2: UpdateSkillsForLevel not invoked on level-up [severity: major]
- C++: src/game/Entities/Player.cpp:2781 (`Player::GiveLevel` -> `UpdateSkillsForLevel()`) and
  5621-5666. For every SKILL_RANGE_LEVEL / SKILL_RANGE_MONO line it raises `max` to
  `min(level*5, GetConfigMaxSkillValue())`; under CONFIG_BOOL_ALWAYS_MAX_SKILL_FOR_LEVEL or a
  `SKILL_FLAG_MAXIMIZED` line it also pushes `value` up to the new cap, and emits the field
  update.
- Rust: crates/world-core/src/world.rs:24878-24964 (`apply_level_up`). No equivalent call; no
  `update_skills_for_level` exists anywhere (grep for it finds only inline `level*5` at the
  combat/skill-grant sites).
- Difference: A level-9 player at weapon cap (value 45 / max 45) dings to 10. C++ immediately
  shows 45/50 in the skills pane and resumes skill-ups. Rust leaves the rank at max=45 until
  the next combat skill-up roll: `try_skill_up` recomputes `cap = level*5 = 50`, finds value 45
  < 50, and only on a successful roll writes `rank.max = 50` and sends the update — so the
  displayed cap is stale until the next gain, and the ALWAYS_MAX / MAXIMIZED maximization path
  is absent entirely (a maximized line that should jump to the new cap on ding never does).
  Combat math is unaffected because StatSystem/Unit already use `GetSkillMaxForLevel` (level*5)
  directly rather than the stored max.
- Suggested fix: call an `update_skills_for_level` from `apply_level_up` that raises every
  level/mono skill's max to `min(level*5, config_max)` (and the value too for maximized lines),
  emitting the skill field update; mirror Player.cpp:5621.
- Status 2026-08-03: HALF FIXED, DO NOT CLOSE. The cap-raise half holds — `update_skills_for_level`
  (`crates/world-core/src/world.rs`) is called from `apply_level_up` (and from the GM `.setlevel` path
  in `world/gm_state.rs` and the bot seam `bot_update_skills_for_level`), sets
  `new_max = (level * 5).min(300)`, skips `rank.max == 1` proficiency placeholders exactly like
  upstream's `if (max != 1)`, emits `update::skill_value_update` and persists per character. The
  maximization arm this finding also names is still absent, and the ledger's justification for skipping
  it ("config-gated off by default") only covers `CONFIG_BOOL_ALWAYS_MAX_SKILL_FOR_LEVEL`:
  `Player::UpdateSkillsForLevel` (Player.cpp:5621-5666) ALSO sets `maxed` from
  `entry->flags & SKILL_FLAG_MAXIMIZED` — data-driven, never config-gated — and then pushes `value` up
  to the new cap for those lines. Measured 2026-08-03: `data/dbc/SkillRaceClassInfo.dbc` carries
  `SKILL_FLAG_MAXIMIZED` (0x10) on 67 distinct skill ids, and the port already models the flag
  elsewhere (`Dbc::skill_is_maximized`, `crates/dbc/src/lib.rs`), so the arm is portable, not blocked.
  The swept SET is also narrower than upstream's: `combat::is_level_capped_skill` is the weapon lines
  plus Defense/Poisons/Lockpicking, while `GetSkillRangeType` (ObjectMgr.cpp:8624-8651) feeds
  UpdateSkillsForLevel every `SKILL_RANGE_LEVEL` **and** `SKILL_RANGE_MONO` line — which includes the
  CLASS-category lines (SkillLine.dbc category 7), e.g. Arms 26. Live consequence on the DB today:
  4509 characters hold skill 26 at value 5 / max 5, 97 of them at level 60, where upstream would show
  300/300 after the level-10..60 dings. Missing: the `SKILL_FLAG_MAXIMIZED` value-push, and the MONO
  class/armor lines in the swept set.

- Resolution (2026-08-04): the two arms the escalation named are ported, and `#F4` had to land first
  for the second of them to be safe.
  **The swept SET was too narrow.** `combat::is_level_capped_skill` was a hardcoded list — the weapon
  lines plus Defense/Poisons/Lockpicking — while `UpdateSkillsForLevel` sweeps every
  `GetSkillRangeType` `SKILL_RANGE_LEVEL` **and** `SKILL_RANGE_MONO` line. MONO pulls in the
  CLASS-category lines and the armor proficiencies, which the list named nowhere. The filter is now
  `Dbc::skill_range`, and the hardcoded list is deleted rather than left beside its replacement — it
  had exactly one caller and one test.
  **`SKILL_FLAG_MAXIMIZED` is data-driven, never config-gated**, which is the half the ledger's old
  justification ("config-gated off by default") did not cover: the config only supplies the *other*
  way `maxed` becomes true. A maximized line has its VALUE pushed to the new cap, not just its max.
  Upstream's change test is `maxNew != max || valNew != val`, and the port's was only `max !=
  new_max` — so even once the line was swept, a maximized line whose cap was already right still owed
  a value push and would not have got one. Both halves are now the reference's.
  **Why `#F4` was a hard prerequisite.** Upstream's `if (max != 1)` guard is what protects the mono
  lines from having `max` raised while `value` stays put, and it is written on the assumption that
  `_LoadSkills` has already forced every mono line to `max == 1`. On this port's data that assumption
  was false: 1,731 of 1,734 Fist Weapons rows and all 4,509 Arms 26 rows carry `max != 1`, so
  widening the sweep first would have written `max = level × 5` onto them while leaving `value` at 5
  — value above max, persisted. `#F4`'s normalisation establishes the invariant the guard needs.
  Reach: 4,509 characters hold Arms 26 at 5/5 today, 97 of them at level 60 where upstream shows
  300/300. Worth knowing for the next reader: after `#F4` those characters get 300/300 at LOGIN, from
  `_LoadSkills` step 4's `MAXIMIZED | DISPLAY_AS_MONO` arm — this finding's sweep is what keeps them
  correct across each subsequent ding.
  The `max == 0` skip added by `#F4` is load-bearing here specifically, and only here: this loop
  writes the rank DIRECTLY rather than through `set_skill`, so the Remove arm cannot catch a removed
  line on its behalf.
  Pinned by `a_maximized_class_line_gains_its_value_on_ding_not_just_its_cap`, which asserts both
  arms in one fixture (a MONO maximized line rides its cap up; a LEVEL line gains the cap only).
  Mutation-checked: narrowing the range filter back to `Level` fails exactly that test, and dropping
  the maximized value push fails exactly that test. Workspace 4,135 passing.
  **NOT LIVE-VERIFIED.** The observable is that a level-60 warrior's Arms reads 300/300 in the skills
  pane rather than 5/5.

## F3: Fishing skill-up uses the gather band, not the special-skillup step counter [severity: minor]
- C++: src/game/Entities/Player.cpp:5197-5230 (`GetFishingStepsNeededToLevelUp` +
  `Player::UpdateFishingSkill`). Fishing implements SPELL_ATTR_EX_SPECIAL_SKILLUP: a per-cast
  `m_fishingSteps` counter increments each reel-in and only when it reaches
  `stepsNeededToLevelUp` (1 below 75, then SkillValue/44 up to 300, then /31) does it call
  `UpdateSkillPro(SKILL_FISHING, 100*10, 1)` — a fixed 100% chance. UpdateGatherSkill's switch
  has no SKILL_FISHING case (would return false).
- Rust: crates/world-core/src/world.rs:21876 routes fishing through
  `gather_skill_up(player_guid, FISHING_SKILL, red=required, 1)` (world.rs:35547), applying the
  gray/green/yellow per-mille band (`red+100/+50/+25`) on every reel-in. There is no fishing
  step counter on the player.
- Difference: skill-up cadence is wrong in both directions — Rust can level fishing on the very
  first reel-in (band roll succeeds at e.g. orange 1000/1000) where C++ requires N reel-ins but
  then guarantees the point; and at high skill C++ slows via the step divisor while Rust slows
  via the band. Same set of skill points eventually, different rate; not packet- or
  combat-bearing.
- Suggested fix: add a per-session fishing-step counter and replicate
  `GetFishingStepsNeededToLevelUp`, granting a guaranteed point (UpdateSkillPro at 1000) only
  when the counter trips; stop calling `gather_skill_up` for fishing.
- Resolution: fishing rolled the gather gray/green/yellow band on every reel-in instead of the SPECIAL_SKILLUP step counter. `update_fishing_skill` in `crates/world-core/src/world.rs` replaced the `gather_skill_up` call: it gates on `value >= max`, computes `fishing_steps_needed(value)`, increments the per-player `sim.fishing.fishing_steps` counter and, only when it trips, resets it and grants a guaranteed `+1` via `set_skill` - matching `Player::UpdateFishingSkill`'s `++m_fishingSteps` / `UpdateSkillPro(SKILL_FISHING, 100*10, 1)` (Player.cpp:5209-5228). The curve `fishing_steps_needed` in `crates/world-core/src/world/fishing_state.rs` is `<75 -> 1`, `<=300 -> value/44`, else `value/31`, identical to the oracle's `GetFishingStepsNeededToLevelUp`. One reel-in call site; `gather_skill_up` is no longer reached for fishing. Pinned by `fishing_steps_rise_with_skill` (`cargo nextest run -p world-core -E 'test(/fishing_steps/)'` green 2026-08-03).

## F4: `Player::_LoadSkills` is unported — 20,201 stored skill rows sit at value 0 [severity: major]
Filed 2026-08-04 while specifying `#F2`; it is `#F2`'s missing prerequisite, not a variant of it.
- C++: `Player::_LoadSkills` (`Player.cpp:19608-19690`) does four things to every stored row, **in this
  order**, and the order is the whole finding:
  1. unknown `SkillLineEntry` → log and `continue`;
  2. **normalise by range type** — `SKILL_RANGE_LANGUAGE` forces `value = max = 300`,
     `SKILL_RANGE_MONO` forces `value = max = 1`, `SKILL_RANGE_LEVEL` sets `max =
     GetSkillMaxForLevel()`;
  3. **then** `if (value == 0)` → log and `DELETE FROM character_skills WHERE guid AND skill`;
  4. then the `SkillRaceClassInfo` walk, where `SKILL_FLAG_MAXIMIZED` sets `value = max` and, when
     `SKILL_FLAG_DISPLAY_AS_MONO` is also set, first raises `max` to `GetSkillMaxForLevel()`.
- Rust: no counterpart. The login path loads `character_skill` rows verbatim.
- Difference, and why step 2-before-3 matters: **a language or mono skill stored at 0 is RESCUED, not
  deleted.** Only rows still 0 after normalisation are deleted. A port that checks for 0 first — the
  obvious reading — would delete rows upstream keeps.
- Reachability, measured: **20,201 rows at `value = 0` across 2,697 of 21,813 characters**, of 300,850
  rows total. The split matters: the bulk are professions, which upstream deletes — Tailoring 197
  (2,566), Enchanting 333 (2,551), Alchemy 171 (2,394), Mining 186 (2,313), Blacksmithing 164 (1,937),
  Herbalism 182 (1,850), Skinning 393 (1,711), Leatherworking 165 (1,475), Engineering 202 (1,230).
  But Plate Mail 293 (367) and Mail 413 (317) are armor proficiencies on the mono range, which
  upstream normalises to 1 and keeps, and Riding 762 (1,490) wants its range type checked before
  either verdict is applied to it.
- **Investigate the WRITER before porting the reader.** Upstream logs every one of these as an error;
  20,201 of them means something in this port is writing skill rows at 0 that upstream never would.
  Deleting them on load without finding that writer converts a visible data defect into a silent one.
- Suggested fix: port `_LoadSkills` with the four steps in upstream's order. Do NOT fold it into
  `#F2`'s level-up half — see that finding's own note that doing the level-up work alone makes Fist
  Weapons *more* wrong.
- Owner slice: `crates/world-core/src/entities/player/skills.rs`, `crates/world-core/src/entities.rs`.

- Resolution (2026-08-04): ported, and **the writer half is the headline**. The finding's own
  instruction — "investigate the WRITER before porting the reader" — was right, and the answer is one
  missing branch: `MapState::set_skill` had no counterpart to upstream `Player::SetSkill`'s
  `if (value) … else /* Remove */` split (`Player.cpp:5391-5490`), so `set_skill(id, 0, 0)` upserted a
  `0/0` row where upstream clears the wire words, marks the row `SKILL_DELETED` and lets `_SaveSkills`
  DELETE it. Fifteen writers were catalogued; **three reach it with 0 in production**, and all three
  are faithful ports of upstream code that is only safe because of the Remove arm: `apply_riding` and
  `apply_armor` (`factory/skills.rs`) grant 0 below level 40, and `progression::update_trade_skills`
  zeroes a trade skill still at value 1. Each is corroborated by the shape of the live data — every
  one of Riding 762's 1,490 zero rows is a sub-40 character while every non-zero is level 40+ at
  exactly 75 or 150; 293's 367 zeros are classes 1/2 only and 413's 317 are classes 3/7 only.
  Without that arm, porting the reader alone would have converted a visible defect (a row you can
  `SELECT`) into a silent per-login churn of DELETEs and re-INSERTs — the exact failure the finding
  warned about.
  `unlearn_skill` is split into the `SKILL_FLAG_CAN_UNLEARN` gate (which belongs to the client
  BUTTON, not the operation — upstream's `SetSkill(id, 0, 0)` removes any line) and a
  `remove_skill_line` that both paths share. The zeroed Vec slot is deliberately **kept**, because
  slot position is the wire index; that is upstream's own shape, which retains the `mSkillStatus`
  entry as `SKILL_DELETED` and skips it everywhere after. Three all-ranks walks therefore learned to
  skip a zeroed rank. **Only one of the three is load-bearing** and it is worth naming:
  `update_skills_for_level` wrote `rank.max = level * 5` DIRECTLY onto the rank, bypassing
  `set_skill` entirely, so the Remove arm could not save it and a removed line came back as a value-0
  row with a 300 cap. The guards on `advance_skills_to_max` and `gm_max_skills` route through
  `set_skill` and so are noise suppression, not correctness — stated rather than overclaimed.
  The reader is `normalize_loaded_skills`, upstream's four steps in upstream's order, called from the
  login handler beside the talent-point reconstruction (both need the map thread's `Dbc`). Two new
  `Dbc` accessors back it: `skill_line_exists` (`skill_range` cannot answer this, because it reports
  `None` for both an unknown line and a real generic one) and `skill_login_bounds` (the
  `SkillRaceClassInfo` walk, whose `!step` loop condition is a `break`-on-resolve, not a `find` — a
  maximizing row that resolves no step is still applied).
  **The split, re-measured and matching the finding exactly** (20,201 rows / 2,697 of 21,813
  characters / 300,850 total): **DELETE 19,517 (96.6%)** — nine professions on category 11 plus Riding
  762, which resolves to RANK through `IsProfessionOrRidingSkill` despite sitting in category 9 — and
  **RESCUE 684 (3.4%)**: Plate Mail 293 and Mail 413, category 8 ARMOR → MONO → `1/1`. The rescue
  value is corroborated, not invented: every already-trained row for those two skills on the live DB
  is already exactly `1/1` (313 and 5,838 rows, no other pair present). Riding is the sharpest test of
  the ordering, because it carries `SKILL_FLAG_MAXIMIZED` and is deleted anyway — step 3 runs before
  step 4.
  Two new `Dbc` test seams, `push_skill_line` and `push_skill_race_class_info`, both documented with
  the trap they exist to avoid: a `SkillRaceClassInfo` fixture left at `Default` has `race_mask` and
  `class_mask` of **0**, which every one of these walks treats as *wildcard, matches everybody*, so a
  maximization test would pass with the mask filter deleted. `the_race_class_mask_gates_the_maximize_walk`
  exists to prove that filter live.
  Seven pins on the reader plus one on the writer. **The writer pin was VACUOUS on first attempt and
  had to be rewritten** — the in-memory rank reads `0/0` whether the line was removed or a zero was
  stored, so both mutations passed. It now asserts on the WIRE, where the two genuinely differ:
  removal sends the hand-built three-word slot clear (`Outgoing::Raw`) and storing a zero sends a
  typed `SkillInfo` that still names the skill, leaving the client showing the line. Nine mutations
  checked in all; each is caught. Workspace 4,135 passing.
  **NOT LIVE-VERIFIED**, and the checks are cheap: after deploy, `SELECT count(*) FROM
  vanilla.character_skill WHERE value = 0` must fall toward 0 as characters log in **and stay there
  across a bot randomize cycle** — if it climbs back, the Remove arm did not take — while
  `WHERE skill IN (293,413) AND value = 1` should rise by ~684.
  `#F2` is now unblocked; see its own note for why it could not land first.

## F6: ranged and wand weapon skills can never rise [severity: major]
Filed 2026-08-05 while specifying the upstream skill-up carry (`89f227e8d`), which turned out not to
be the finding. Reading for it exposed this.

- C++: `Player::UpdateCombatSkills` is reached from the RANGED attack path as well as the melee one
  — upstream raises the bow/gun/crossbow/thrown/wand line on ranged swings exactly as it raises the
  melee line on melee swings.
- Rust: `try_skill_up` (`crates/world-core/src/world.rs:71289`) has exactly **two call sites**, both
  inside `MapState::swing` (`:42370`, `:42371`) — the MELEE swing. And its non-defense arm reads
  `player.main_hand()` (`:71315`), so even if a ranged path reached it, it would raise the
  main-hand melee skill instead. `gather_skill_up` (`:69222`) is a separate path for
  gathering/crafting and does not cover weapons.
- Difference: **a ranged weapon skill never increases.** A hunter's Bows/Guns line, a mage's or
  warlock's Wands line, and every Thrown line sit at whatever value they were created or trained
  with, forever. Because weapon skill feeds the hit table, this also permanently inflates ranged
  miss chance against higher-level targets.
- Reachability, measured 2026-08-05:
  ```sql
  SELECT count(*) AS rows_, count(DISTINCT character_guid) AS chars
    FROM vanilla.character_skill WHERE skill IN (45,46,54,136,160,226,228,229);   -- 32989 | 17109
  SELECT count(*) FROM vanilla.character_skill
   WHERE skill IN (45,46,54,136,160,226,228,229) AND value < max;                 -- 28669
  ```
  **32,989 ranged/wand skill rows across 17,109 of 21,813 characters; 28,669 of those rows are below
  their cap** and therefore actively wrong rather than merely unexercised.
- Suggested fix — a hypothesis, verify before implementing: give the ranged attack path its own
  `try_skill_up` call and make the skill-id selection take the attack type, reading the ranged slot
  for a ranged swing rather than `main_hand()`. Do **not** simply call the existing function from
  the ranged path: it would raise the melee skill.
- Note this interacts with the upstream carry: `89f227e8d` rewrites the skill-up *curve*. Landing
  the curve without this leaves 17,109 characters unable to use it on ranged lines. Sequence them
  together or land this first.
- Owner slice: `crates/world-core/src/world.rs`.
- Resolution (2026-08-05, `903d6266`): fixed, and the finding's scope was wider than filed. The
  premise held — `try_skill_up` had two call sites, both in `MapState::swing`, and its non-defense
  arm read `main_hand()` unconditionally. The suggested fix was right in shape and incomplete in
  three ways found while implementing it:
  1. **Off-hand swings were wrong too**, not just ranged: `swing` already carried an `offhand` flag
     and threw it away at the skill-up call, so an off-hand blow credited the main hand's line.
  2. **Ranged auto-attack does not have "its own path" to hook.** Auto Shot resolves as a triggered
     ranged cast through `cast_state`, so the hook belongs on the ability funnel — which is where
     upstream puts it (`ProcSkillsAndReactives`, driven by `MELEE_BASED_TRIGGER_MASK`) and which
     also fixes melee abilities, where no skill-up fired either.
  3. **Placement inside the funnel matters.** Hooking it in the per-target hit-roll loop made the
     magnet-targeting test flaky: the skill roll draws from the same thread RNG, so training a
     skill mid-loop shifts the die for every later target. It runs after the effects, with the
     procs upstream fires it alongside.
  `try_skill_up` now takes a `WeaponAttackType` and resolves the weapon through
  `weapon_in_slot` (`GetWeaponForAttack`, class-filtered so an off-hand shield trains nothing) and
  the `GetWeaponSkillIdForAttack` rule that only the main hand falls back to Unarmed. Four
  post-roll vetoes upstream applies were missing or misordered (player-controlled victim,
  `NO_SKILL_GAINS` creature — tested *before* the roll, a different draw from the same stream —
  `SpellShapeshiftForm.dbc`'s `DONT_USE_WEAPON` form, fishing pole), the caller's critter gate was
  absent, `SkillGain.* = 0` was clamped to 1, and the cap was a recomputed `level x 5` rather than
  the skill's stored `GetSkillMaxPure`. The two owed upstream commits landed with it (see
  `UPSTREAM_SYNC.md`). Pinned by `a_swing_trains_the_line_for_the_slot_it_was_made_with`,
  `only_the_line_belonging_to_the_swinging_slot_rises`,
  `a_zero_skill_gain_rate_grants_nothing_rather_than_one`,
  `a_fishing_pole_and_a_weaponless_form_train_nothing` and
  `the_combat_skill_up_curve_follows_the_reference_piecewise`; 15 mutations, each caught by exactly
  one test.
- **Verified live, 2026-08-05, and reproduced.** A 20-bot dev server was run over two observation
  windows with `character_skill` snapshotted at each end. One level-42 bot's Bows climbed
  **176 -> 178** in the first window, **178 -> 180** across the restart between them, and
  **180 -> 181** in the second — every step with its level UNCHANGED, which is the whole of the
  evidence: it rules out `UpdateSkillsForLevel`'s cap raise and leaves a ranged swing as the only
  cause. That is exactly the motion this finding said was impossible; before the fix `try_skill_up`
  had two call sites, both inside the melee swing, both reading `main_hand()`.

  The second window ran on a *rebuilt binary after a full restart*, so this is not one lucky sample
  of one process — it is a continuous progression across two builds.

  What it does NOT prove, stated so nobody reads more into it: one line moved because a random
  20-bot population is mostly melee and few of them were shooting. The claim established is that the
  path is REACHABLE. The rate belongs to the curve, which is pinned separately by
  `the_combat_skill_up_curve_follows_the_reference_piecewise`, and off-hand training and the
  ability funnel were not exercised at all — they remain test-verified only.

## F5: `creature_model_info.speedwalk` / `speedrun` have no Rust reader [severity: minor]
Filed 2026-08-04, surfaced while specifying `world__ObjectMgr_gameplay_helpers#F1`.
- C++: `Unit::UpdateModelData` (`Unit.cpp:10596-10598`) sets a creature's BASE walk and run speed from
  its resolved `creature_model_info` row, alongside the bounding radius and combat reach it already
  reads from there.
- Rust: `CreatureModelInfo` (`crates/world-core/src/entities/creature_stats.rs`) carries
  `other_gender`, `bounding_radius` and `combat_reach` only; `speedwalk`/`speedrun` are in the schema
  and are read by nothing. Creature base movement speed comes from elsewhere.
- Difference: every creature whose model specifies a non-default walk or run speed moves at the
  generic default instead.
- Reachability: not yet measured — count `creature_model_info` rows whose `speedwalk`/`speedrun`
  differ from the default before scheduling this.
- Owner slice: `crates/world-core/src/entities/creature_stats.rs`.

- Resolution (2026-08-04): **REFUTED, and the measurement that refutes it found a much larger bug
  next door.**
  The two columns are a provable no-op: all **10,534 `creature_model_info` rows carry exactly
  `speedwalk = 1, speedrun = 1.14286`** — `min` equals `max` on both — so a reader for them could not
  change any creature's speed by any amount. Porting it would be dead code.
  It is dead for a structural reason, not by luck. `Creature::SetBaseRunSpeed`
  (`Creature.cpp:2925-2935`) has a strict precedence — mount, then **`creature_template.SpeedRun`**,
  then the model speed — and it only falls through to the model when the template value is zero.
  Measured: **0 of 10,384 `creature_template` rows have `speedrun = 0`**. So the model column can
  never win, on this data, for any creature.
  **What that precedence walk exposed is a real defect and is filed as
  `entities__Creature_movement#F1`**: the port reads neither `creature_template.speedrun` nor
  `speedwalk`, and its `m_baseSpeedRun` equivalent exists but is seeded only by scripts and GM
  commands. Every creature in the world moves at the wrong speed. Refuting `#F5` is what made that
  visible, which is the argument for measuring a "minor" finding rather than deferring it.

# Acknowledged divergences
- wow_dbc 0.3.0 vanilla SkillLineAbility column drift is handled with corrected accessors
  (crates/dbc/src/lib.rs:55-87: acquire_method/gray/yellow/min_skill_rank read the true 1.12.1
  columns through the shifted field names). Verified the band inputs land correctly
  (craft yellow/gray = TrivialSkillLineRankLow/High). Matches KNOWN.
- Packed triplet layout delegated to the typed crate's `SkillInfo`
  (update.rs:2073-2085: skill / skill_step / minimum=value / maximum=max / perm / temp),
  faithful to PLAYER_SKILL_INDEX(+0 id|step / +1 value|max / +2 temp|perm) and the
  MAKE_PAIR32 low=value high=max packing (Common.h:105-107).
- SkillRaceClassInfo race/class gate: `mask_bit(id) = 1 << (id-1)` == getRaceMask/getClassMask;
  zero-mask rows treated as wildcard (dbc.rs:593-594 etc.) matching the `!(mask & x)` continue.
- Craft/gather chance ladders, the `red==1 -> 5` clamp, the mining/skinning `>> value/75`
  decay (config default 75 confirmed World.cpp:638-639), the green = midpoint(gray,yellow)
  boundary, and the `1..=1000` inclusive roll with success = roll<=chance all match.
- ~~UpdateCombatSkills chance `max(1,room/5)/(cap/5)*100` is reproduced by
  `room.max(5)/5 / (cap/5.0) * 100` (algebraically identical for integer division), +2%*int
  for weapons.~~ **Stale as of 2026-08-05 (`903d6266`)** — that ack blessed the pre-`89f227e8d`
  multiplier form, which upstream has since replaced wholesale. The port now carries the piecewise
  log/quadratic curve and the additive, 10-point-capped intellect bonus; see `combat::skill_up_chance`
  and F6's resolution. What survives from the ack is only the roll itself:
  `random_range(0.0..100.0) < chance` == `roll_chance_f` (chance > rand[0,100)).
- set_skill / set_skill_step / unlearn_skill / grant_spell_skills faithfully reproduce the
  SetSkill add/update/remove flow, the SkillTiers step bounds with the start.max(1) sanitize and
  the MAXIMIZED start=max override, and the UpdateSkillTrainedSpells learn/unlearn-by-threshold
  tail.

# Deferred (tracked)
None in this slice. (UPSTREAM_SYNC.md fishing "Missing — owners" lists WMO liquid, fishing
holes, and liquid-derived swim state — none of which is the skill-up math of F3.)

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:1580 states fishing "practices on every reel-in" as the implemented
  behavior but does not flag that this departs from C++ UpdateFishingSkill's
  SPECIAL_SKILLUP step counter + fixed 100% chance (F3). The note presents the simplified
  rule as the port; it should be recorded as an intentional/known divergence or fixed.
- combat.rs:512 weapon_skill_id is tagged `upstream: Item.cpp Item::GetSkill` but two of its
  values (subclass 13, 17) do not match that source (F1) — tag points at the right symbol, the
  values are wrong.

# Out of scope
- Eluna OnSkillChange hook in UpdateSkillPro (Player.cpp:5274-5277) — Do-NOT-port (Eluna).

# Coverage
- C++ symbols in slice: 16 (SetSkill x2, UpdateSkill, UpdateSkillPro, UpdateCraftSkill,
  UpdateGatherSkill, UpdateFishingSkill, UpdateWeaponSkill, UpdateCombatSkills, UpdateDefense,
  GetSkill/GetSkillValue/Pure/Max, GetSkillMaxForLevel, GetSkillStep, SetSkillStep,
  UpdateSkillsForLevel, UpdateSkillsToMaxSkillsForLevel, GetSkillInfo). Mapped via tags/hint: 15.
  Missing: UpdateSkillsForLevel (F2 — no Rust counterpart). UpdateSkillsToMaxSkillsForLevel
  (.maxskill-style GM path) also has no counterpart but is not separately exercised in-slice;
  noted for completeness, not a player-facing finding.
- Constants opened and verified in CPP_ROOT: SKILL_* enum values (SharedDefines.h:1287-1392),
  weapon subclasses (ItemPrototype.h:204-215), MAKE_PAIR32/PAIR32_* (Common.h:105-107),
  PLAYER_SKILL_* index macros (Player.cpp:83-93), skill config defaults (World.cpp:633-644),
  GetSkillMaxForLevel = level*5 (Unit.h:1470). Armor skill ids (415/414/413/293/433) verified
  correct in inventory.rs:155-159.
- Delegated (typed crate SkillInfo packing): verified field mapping; no separate golden byte
  test for the skill triplet found, but the layout is exercised by the create-block path and is
  not movement/auth — not raised as a finding.
- Tests run: `cargo test -p world-core skill` — 9 passed, 0 failed (none cover subclass 13/17
  weapon-skill mapping or level-up cap raise, the two F1/F2 gaps).
