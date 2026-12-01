---
area: entities (Player talents + spellmods)
slice: LearnTalent, resetTalents/resetTalentsCost, CalculateTalentsPoints/InitTalentForLevel/UpdateFreeTalentPoints, AddSpellMod/ApplySpellMod/GetSpellMod/IsAffectedBySpellmod, GetSpellAffectMask
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: PARTIAL (F1/F2 resolved 2026-08-03; F3 STAYS OPEN — the branch landed but fires off an
  over-counted spend and free-wipes talents at login for 664 live characters; new F4 filed for the
  `used_talent_count` over-count behind it)
---

# Summary
The talent learning/reset path and the spellmod (107/108 add-flat/add-pct) application are faithful
in their core arithmetic and gates. `next_talent_reset_cost`, the `LearnTalent` rank/budget/
prerequisite/row gates, the `(base + flat) * max(0,pct) / 100` spellmod fold, and the
`spell_affect`-override mask matching (`GetSpellAffectMask` -> `IsFitToFamilyMask`) all match upstream
line-for-line. Two real behavioral gaps exist: (F1) `apply_spell_mods` does not honor
`SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS`, which upstream uses as the very first early-out in
`Player::ApplySpellMod` (so such spells should receive NO cost/cast-time/duration/damage spellmods);
and (F2) the SPELLMOD_DURATION path mods infinite-duration (-1) auras because `spell_duration_ms`
collapses -1 to 0 before the mod runs, whereas upstream skips the mod entirely when `duration == -1`.
Both are minor in practice for the classic talent surface but are genuine divergences. The
free-talent-point overspend-triggers-reset branch and the `CONFIG_FLOAT_RATE_TALENT` multiplier are
absent but behavior-equivalent under the faithful default config and normal level progression.

# Findings

## F1: apply_spell_mods ignores SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS [severity: minor]
- C++: src/game/Entities/Player.h:2631-2686 (`Player::ApplySpellMod`) — the function returns
  immediately if `spellInfo->HasAttribute(SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS)` (bit 29,
  0x20000000). No flat/pct mod of any op (DAMAGE, COST, CASTING_TIME, DURATION, ...) is applied to a
  spell carrying that attribute.
- Rust: crates/world-core/src/world.rs:18494-18539 (`apply_spell_mods`). The only early-out is
  `spell.family_name == 0 || !caster.is_player()` (18501). The `attributes_ex3` /
  `SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS` constant exists (crates/world-core/src/spells.rs:63) and is
  honored on the crit/damage-bonus path (world.rs:16449) but NOT inside `apply_spell_mods`.
- Difference: a player casting a spell that has bit 29 set, while holding a matching same-family
  flat/pct mod aura, would have the mod applied in the Rust port (cost shaved, duration scaled,
  damage boosted) where upstream applies nothing. The attribute is rare in 1.12 talent-affected
  spells, so no concrete classic talent+spell pair is constructed here, but the gate is missing.
- Suggested fix: add `if spell.attributes_ex3 & spells::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS != 0
  { return base; }` to the early-out in `apply_spell_mods`.
- Resolution: `apply_spell_mods` early-outed only on `family_name == 0 || !caster.is_player()`. It now also returns `base` when `spell.attributes_ex3 & spells::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS != 0` - `apply_spell_mods` in `crates/world-core/src/world.rs`, tagged to `Player::ApplySpellMod`, whose first line is `if (!spellInfo || spellInfo->SpellFamilyName != GetSpellClass() || spellInfo->HasAttribute(SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS)) return;` (Player.h:2634). Constant re-checked BY NUMBER: `SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS = 0x20000000` (SpellDefines.h:167) == `spells::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS = 0x2000_0000`.

## F2: SPELLMOD_DURATION applies to infinite-duration auras [severity: minor]
- C++: src/game/Spells/SpellMgr.cpp:76-97 (`CalculateSpellDuration`) gates the entire mod block on
  `duration != -1` (and on `!IGNORE_CASTER_MODIFIERS`): an infinite-duration aura (`Duration == -1`)
  is never passed through `ApplySpellMod(SPELLMOD_DURATION)`.
- Rust: crates/world-core/src/world.rs:16056-16061 calls `modded_value(.., SPELLMOD_DURATION,
  self.dbc.spell_duration_ms(spell.duration_index))`. `spell_duration_ms`
  (crates/dbc/src/lib.rs:1107-1114) maps `-1` to `0` before the mod runs, so an infinite aura enters
  the spellmod fold as duration `0`. A matching flat-duration mod would yield `(0 + flat) * pct / 100`
  — turning an infinite aura finite — instead of being skipped.
- Difference: requires a same-family SPELLMOD_DURATION flat mod whose affect mask covers an
  infinite-duration aura spell; uncommon in classic, but the -1 guard is absent. (Separately note:
  `spell_duration_ms` reading a single `duration` field where C++ distinguishes `Duration[0]` base vs
  `Duration[2]` max is a DBC-model concern outside this slice.)
- Suggested fix: have the duration path detect the -1 (infinite) sentinel before modding and skip the
  SPELLMOD_DURATION application (mirroring the `duration != -1` guard).
- Resolution: the duration path collapsed the `-1` sentinel to `0` before modding, so a flat SPELLMOD_DURATION could make a permanent aura finite. The aura-apply path in `crates/world-core/src/world/aura_state.rs` now asks `world.sim.dbc.spell_duration_is_infinite(spell.duration_index)` (`crates/dbc/src/lib.rs`, `row.duration == -1`) and, when permanent, takes `base_duration` unmodded - which also skips the combo-point scale, exactly as `SpellMgr::CalculateSpellDuration` (SpellMgr.cpp:76-97) skips its whole block on `duration != -1`.

## F3: UpdateFreeTalentPoints overspend-resets-talents branch not ported [severity: minor]
- C++: src/game/Entities/Player.cpp:2824-2854 (`UpdateFreeTalentPoints`). When
  `m_usedTalentCount > talentPointsForLevel` (player has more talents spent than their level allows,
  e.g. after a de-level), upstream calls `resetTalents(true)` (free wipe) unless the session is
  SEC_ADMINISTRATOR, else forces free points to 0.
- Rust: crates/world-core/src/world.rs:18794-18811 (`free_talent_points`) computes
  `total.saturating_sub(spent)` and returns the spendable count; the overspend case clamps to 0 but
  never triggers a talent wipe. `update_free_talent_points` (18816) only writes the field.
- Difference: a player dropped below the level that supports their spent talents keeps the
  over-spent talents in Rust (free points just floor at 0) instead of being auto-reset. Only reachable
  via level reduction (GM `.character level` down, `.reset level`), so no normal-play input diverges.
- Suggested fix: when spent exceeds the level allowance, perform a free `reset_talents` (matching the
  non-admin branch) rather than silently clamping.
- Status 2026-08-03: LANDED BUT LIVE-DESTRUCTIVE — DO NOT CLOSE, and treat as a production incident.
  The branch exists: `update_free_talent_points` (`crates/world-core/src/world.rs`) now runs
  `if spent > total { self.reset_talents(player_guid, true); return; }` off
  `sim.talent_point_budget` (`crates/world-core/src/world/map_data_reads.rs`,
  `total = 0` below level 10 else `apply_rate(level - 9, rate.talent)`, `rate.talent` default 1.0).
  The problem is the OTHER operand. Upstream's `m_usedTalentCount` counts only ACTIVE ranks —
  `Player::addSpell` returns early on `if (newspell.disabled) return false;` BEFORE the
  `if (talentPos) { m_usedTalentCount += GetTalentSpellCost(talentPos); }` block (Player.cpp:3420-3433),
  and learning rank N supersedes rank N-1. The port instead recomputes
  `player.used_talent_count = player.spells.iter().filter_map(|s| dbc.talent_rank_weight(s)).sum()` in
  the `WorldCommand::Login` arm (`crates/world-core/src/world.rs`), summing `rank_index + 1` over EVERY
  talent-rank spell in the book, superseded and disabled ranks included. `MapState::enter` then calls
  `update_free_talent_points`, so the wipe fires at LOGIN, and `reset_talents` -> `unlearn_spell`
  -> `entities::delete_spell` removes the rows from `vanilla.character_spell` permanently.
  Measured against the live DB 2026-08-03 (Talent.dbc rank map joined to `character_spell`):
  2346 characters know at least one talent rank; 7850 (character, talent) pairs hold more than one rank
  of the same talent; and **664 characters have `sum(rank+1) > max(level - 9, 0)`** — i.e. they are
  wiped at their next login. Counting only `active` rows still yields 277. Example: guid 1999 "Renrus",
  level 60 hunter — 40 talent-rank rows, 36 active, all five ranks of talents 1304 / 1311 / 1348 held
  simultaneously, port-computed spend 102 against a budget of 51. Before this fix the same over-count
  merely clamped the free-point display to 0; it now deletes talents. Missing (either fix closes the
  bleed): count only the highest/active rank per talent (upstream's `disabled` early return), or gate
  the wipe off the login recompute path. The `SEC_ADMINISTRATOR` carve-out of the C++ branch is also
  not modelled, but that is secondary. Filed as F4 below.
- Resolution: FIXED — `update_free_talent_points` now takes `reset_if_need` and ports
  `Player::UpdateFreeTalentPoints` (`Player.cpp:2824-2854`) branch for branch, including the two
  asymmetries that read like tidy-ups waiting to happen:
  **(a) the administrator exemption is on the `level >= 10` arm only.** Upstream is
  `if (resetIfNeed && GetSession()->GetSecurity() < SEC_ADMINISTRATOR) resetTalents(true); else
  SetFreeTalentPoints(0);` at `:2845-2848`, while the `level < 10` arm at `:2831-2836` is a bare
  `if (resetIfNeed) resetTalents(true);` with no security test at all. Hoisting the carve-out in front
  of both arms is the obvious refactor and it is wrong.
  **(b) the `level < 10` arm writes nothing when no points are spent**, rather than writing 0.
  **The latent underflow is closed by construction, not by a clamp.** `total - spent` now lives only
  in the `spent <= total` arm; the over-budget arm that declines to wipe writes a literal `0`, exactly
  as upstream's `SetFreeTalentPoints(0)` does. Before this, the guard `if spent > total { wipe;
  return; }` made the subtraction unreachable — so adding the carve-out WITHOUT restructuring would
  have let an over-budget administrator fall through to `total - spent` and panic on the `u32`.
  **`reset_if_need` is load-bearing beyond fidelity:** `reset_talents` calls back into this function,
  so the wipe paths must pass `false` or the two recurse. Every caller was mapped to its upstream
  counterpart rather than guessed: `reset_talents` → `false` (`resetTalents`, `:3848`), `learn_talent`
  → `false` (`addSpell`, `:3433`), `apply_level_up` → `true` and `enter` → `true` (`InitTalentForLevel`,
  `:2858`, the two moments a de-level can strand spent points), `apply_reset_leaf`'s `Stats` arm →
  `true` (it IS `InitTalentForLevel`, which `HandleResetStatsCommand` runs), and
  `bot_ops.rs::bot_update_free_talent_points` → **`false`**, which is the one the ledger flagged:
  upstream's own factory passes `false` (`PlayerbotFactory.cpp:4492`) precisely so the wipe cannot
  fire mid-build, and this port was calling the wipe-capable form.
  Live measurement: **28 accounts at `security_level >= 3` own 3 characters**, at levels 1, 60 and 60
  — so one of the three admin characters sits under level 10, which is exactly the case the over-broad
  refactor would have got wrong. **19,455 of 21,813 characters are below level 10**, so that arm is the
  heavily-trafficked one.
  Pinned by `the_over_budget_talent_wipe_exempts_an_administrator_but_not_below_level_ten`, which
  asserts all four combinations. Mutation-checked in BOTH directions — extending the exemption to the
  `level < 10` arm fails exactly one test, and removing it from the `>= 10` arm fails exactly one test
  — so the pin cannot be satisfied by either over- or under-applying the carve-out. 4117 workspace
  tests, clippy clean.

## F4: `used_talent_count` counts superseded talent ranks, so the spent-point total is roughly double [severity: critical] [NEW, filed 2026-08-03]
- C++: `Player::addSpell` (src/game/Entities/Player.cpp:3420-3433) stores the new spell, then
  `if (newspell.disabled) return false;` — a superseded/disabled rank returns BEFORE the
  `if (talentPos) { m_usedTalentCount += GetTalentSpellCost(talentPos); UpdateFreeTalentPoints(false); }`
  block. `removeSpell` (:3595-3607) symmetrically subtracts. `GetTalentSpellCost` is `rank + 1`, so a
  talent at rank 5 contributes exactly 5, never 1+2+3+4+5.
- Rust: the login recompute in the `WorldCommand::Login` arm of `crates/world-core/src/world.rs` is
  `player.used_talent_count = player.spells.iter().filter_map(|spell| dbc.talent_rank_weight(spell)).sum()`,
  with `Dbc::talent_rank_weight` (`crates/dbc/src/lib.rs`) returning `rank_index + 1` per rank spell.
  `player.spells` holds every learned rank — `player.disabled_spells` is a separate list and is NOT
  subtracted — so a talent held at all five ranks contributes 15. `MapState::learn_talent` does unlearn
  the previous rank, but the bot factory and any other grant path do not, and the DB proves the books
  are full of lower ranks.
- Difference: `talent_point_budget` reports a spend up to ~2x the real one. Two consequences: the
  `PLAYER_CHARACTER_POINTS1` free-point counter under-reports (a correctly-talented character can be
  told it has 0 points left), and — since F3 landed — `update_free_talent_points` sees `spent > total`
  and free-wipes the talents through `reset_talents` -> `unlearn_spell` -> `entities::delete_spell`,
  on the login path. Live measurement 2026-08-03: 664 of 2346 talented characters trip it (277 counting
  only `active` rows); 7850 (character, talent) pairs hold multiple ranks; guid 1999 (level 60) computes
  102 spent against a 51 budget.
- Suggested fix: sum the weight of only the highest known rank per talent (or skip spells present in
  `disabled_spells`), mirroring `addSpell`'s disabled early return, and add a test that a book holding
  ranks 1..5 of one talent counts 5.
- Resolution: fixed, and this was the most serious defect of the campaign — **it deleted rows from
  `vanilla.character_spell` on login.** `update_free_talent_points` wipes when `spent > total`, which
  is faithful (`UpdateFreeTalentPoints` → `resetTalents(true)`). The **operand** was wrong: the login
  rebuild (`world.rs:12413`) summed `talent_rank_weight` over the whole persisted spellbook, so a
  5-rank talent whose ranks 1..5 were all still stored contributed 1+2+3+4+5 = 15 instead of 5.
  `reset_talents(.., true)` → `unlearn_spell` → `entities::delete_spell` then removed them
  permanently.
- Upstream cannot reach this because `Player::addSpell` **removes the superseded rank** when the
  higher one is learned (`Player.cpp:3307` `if (!disabled_case)` → `:3323
  removeSpell(rankSpellId, false, false)`), skips disabled spells outright (`:3424`), and maintains
  the counter incrementally (`+= GetTalentSpellCost` at `:3432`, `-=` at `:3602`). One rank per talent,
  always.
- Fixed at the single source: `spent_talent_points` (`crates/world-core/src/world/talent.rs:32`)
  groups rank spells by owning talent and charges each talent **once, at the highest rank held**.
  `Dbc.talent_rank_weights` became `talent_rank_positions: HashMap<u32,(talent_id, weight)>`. The
  three writers of `used_talent_count` — the login rebuild, `learn_spell` and `unlearn_spell` — now
  recompute rather than `+=`/`-=`; under upstream's one-rank invariant that is bit-identical to
  `GetTalentSpellCost`, and on a legacy ladder it is the only form that is right. Without it
  `learn_talent` (which unlearns rank-1 before learning rank) drifts the counter DOWN and hands out
  free points.
- Live measurement, taken two ways. The fixer parsed `data/dbc/Talent.dbc` directly (432 rows) and
  joined all 1,529,823 `character_spell` rows: **2,346 characters hold a talent rank, 2,171 hold more
  than one rank of the SAME talent, 38,816 points of talent-only over-count — and 664 would have been
  wiped on their next login.** After the fix, 102. I independently measured the broader shape against
  `vanilla.spell_chain`: **1,909 characters hold superseded ranks of some chain** (224,536 rank-weight
  points across all chains, talents and abilities together). Worst single case: guid 1999, level 60,
  budget 51, counted 102, real cost 44.
- **The residual 102 are correct.** They are genuinely over budget — 51 at level 1 (budget 0) and 51
  spread over levels 10-45, i.e. characters de-levelled below their spend. That is the case the branch
  exists for, and upstream wipes them too. The wipe was kept.
- RED, and it asserts the SPELLBOOK rather than a number, which is the whole point:
  `a_stored_rank_ladder_does_not_trigger_the_over_budget_talent_wipe` — *"the character keeps every
  spell they had"*, `left: [5000]`, `right: [101, 102, 103, 104, 105, 5000]`. Re-verified independently
  by mutation: restoring `*held += weight` in place of `.max(weight)` fails it exactly that way. Second
  RED on the incremental path: `unlearning_a_lower_rank_of_a_held_ladder_costs_nothing`, `left: 3,
  right: 5`.
- One existing test was rewritten rather than adjusted:
  `talent_rank_positions_are_cumulative_points_capped_at_five_ranks` — its old body **explicitly pinned
  the summing semantics that caused this bug**, so it was green on arrival and green while the defect
  shipped.
- Deliberately NOT done, and filed as `#F5`: load-time pruning of superseded ranks. Learn-time pruning
  IS already ported (`learn_spell` → `talent_lower_ranks` → unlearn, `world.rs:51392`), and the bot
  factory reaches it, so **no new ladders are being created** — the 2,171 are historical. Pruning at
  load would be a second irreversible change to 2,171 live characters shipped in the same patch as the
  fix for an irreversible deletion. Declined on purpose.

## F5: superseded talent ranks are never pruned at load; 2,171 characters carry ladders [severity: minor]
Filed 2026-08-03 while fixing `#F4`. Deliberately separated from it: `#F4` fixed an irreversible
deletion, and this would be a second irreversible change to the same 2,171 characters in the same
patch.
- C++: `Player::_LoadSpells` → `addSpell` prunes a superseded rank when the higher one is present
  (`Player.cpp:3307` → `:3323 removeSpell(rankSpellId, false, false)`), so a loaded spellbook never
  holds two ranks of one talent.
- Rust: learn-time pruning IS ported (`learn_spell` → `talent_lower_ranks` → unlearn,
  `world.rs:51392-51395`), and the bot factory reaches it (`factory/talents.rs` → `bot_learn_spell` →
  `bot_ops.rs:3988`), so **no new ladders are being created**. There is no load-time pass, so the
  historical ones persist.
- Difference: a book-shape divergence only. Measured: **2,171 characters hold more than one rank of
  the same talent**, 32,477 talent-rank rows stored of which 3,282 are `active = false`. Inert for the
  point counter now that `#F4` charges each talent once at its highest rank.
- Suggested fix: prune at load the way `addSpell` does — but treat it as a data migration over live
  characters, not a code tweak, and land it on its own.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/entities/player/load.rs`.
- Resolution: fixed by pruning at load — **and this finding's premise was wrong in a way that made it
  look optional.** It called the ladders *"a book-shape divergence only… inert for the point counter"*.
  They are not inert. `apply_known_passives` (`world.rs:32694`) walks the whole spellbook into
  `AuraBook::apply_passive`, which dedups on `aura.spell == spell.id && aura.cast_item == cast_item`
  (`auras.rs:733`) — **different ranks are different ids, so every rung of every ladder applies as its
  own holder and the modifiers SUM.**
- Measured against the live DB, with `Talent.dbc` parsed directly (432 rows, 1,357 rank spells) against
  all 1,529,823 `character_spell` rows: **2,171 characters hold a ladder**, 7,850 (character, talent)
  pairs hold more than one rank, and **18,641 rows would be deleted — 18,632 of them (99.95%)
  `SPELL_ATTR_PASSIVE` + `APPLY_AURA`, i.e. stacking today.** Independently confirmed on one chain:
  **21 characters hold all five Deflection ranks (19295/19297/19298/19300/19301)**, giving **+15% parry
  where the talent grants +5%**. Improved Serpent Sting reads +25% against a granted +9%; Survivalist
  +25% health against +9%.
- This is parity, not a policy choice: upstream prunes at load and is equally destructive —
  `_LoadSpells` → `addSpell` → `removeSpell(rankSpellId, false, false)` (`Player.cpp:3307-3327`), and
  `_SaveSpells` then DELETEs the `PLAYERSPELL_REMOVED` rows.
- Migration story, since this deletes live rows: it writes nothing, deletes 18,641
  `vanilla.character_spell` rows at each affected character's next login, spread over 2,171 logins.
  **Idempotent** — after the first login the book is in upstream's shape and the function returns empty
  (asserted). **Safe to re-run** — it only removes a rank strictly dominated by a higher rank the
  character still holds, so no capability is lost. `spent_talent_points` is provably unmoved (asserted),
  so it cannot interact with the over-budget wipe.
- **Only TALENT ranks are touched.** Upstream keeps superseded ABILITY chain ranks and only flips their
  `active` flag; 1,909 live characters hold those and they are untouched.
- RED: *"only the ranks a higher rank of the SAME talent supersedes are pruned"*, `left: []`,
  `right: [101]`.
- Adjacent divergence found and NOT acted on, named: `apply_known_passives` also applies passives for
  spells in `disabled_spells` (superseded ABILITY ranks), where upstream's `addSpell` returns at
  `if (newspell.disabled) return false;` (`Player.cpp:3423`) before the passive cast. Different slice.

# Acknowledged divergences
- LearnTalent prev-rank unlearn: upstream relies on `learnSpell(spellid, false, /*superceded*/true)`
  to drop lower ranks via the spell chain; the Rust explicitly `unlearn_spell(previous)` then
  `learn_spell(new)` (world.rs:18997-19003). End state (only the new rank in the spellbook, so the
  spent-point sweep counts each talent once) is identical. Idiom translation, fine.
- AddSpellMod -> apply_passive + send_spell_mod_updates: the C++ `Player::AddSpellMod`
  (Player.cpp:16987-17021) stores a precomputed `SpellModifier` and emits per-eff
  SMSG_SET_FLAT/PCT_SPELL_MODIFIER packets. The Rust keeps the passive aura in the hidden slot
  (auras.rs:319 `apply_passive`) and recomputes the summed mod on demand in `apply_spell_mods`, with
  `send_spell_mod_updates` (world.rs:18701-18757) reproducing the per-eff packet emission (same op
  byte, same eff loop 0..64, same summed value). Manager-list -> recompute idiom; observable wire and
  math match.
- isAffectedOnSpell / IsFitToFamilyMask: `spell.family_flags & mask != 0`
  (world.rs:18522) == `Flags & familyFlags` (DBCStructure.h:698). The implicit
  `spellInfo->SpellFamilyName == GetSpellClass()` client guard in `ApplySpellMod` is satisfied
  transitively in Rust by `aura_spell.family_name == spell.family_name` for class-passive talent
  auras (the aura is always the player's class family), so the cast spell's family must equal it.
- GetSpellAffectMask: spell_affect override first, else EffectItemType column
  (spells.rs:958-970) == SpellMgr.h:1951-1959. Match.
- next_talent_reset_cost: 1g/5g/10g floors, +5g step to a 50g cap, -5g/month decay to a 10g floor
  (world.rs:9278-9302) == resetTalentsCost (Player.cpp:3771-3796). The extra `last_time > 0` guard is
  defensive (the months branch is only reachable after a real reset that also sets the time) and
  behavior-equivalent. Covered by the one passing test.
- ApplySpellMod fold `(base + flat) * max(0,pct) / 100` (world.rs:18538) == Player.h:2685. Truncating
  integer division and the `max(0,pct)` clamp match.
- modded_coeff hundredths dance (world.rs:18557-18569) mirrors `coeff *= 100;
  ApplySpellMod(SPELL_BONUS_DAMAGE); coeff /= 100` in Unit::SpellBonusWithCoeffs, including the
  zero-coeff skip.

# Deferred (tracked)
None in scope. KNOWN (M4.q note) describes the implemented surface (LearnTalent validation, hidden-slot
passives, spellmod ops via spell_affect, rage x10) as done; it lists no "Missing - owners" items for
this slice, so the gaps above are untracked-gap findings against a partial ledger, not deferrals.

# Ledger & tag discrepancies
- KNOWN claims "rage x10 scale trap" handled. That concerns the rage power-storage scale in
  power_cost / TakePower (spells.rs:1157-1224), not the talents/spellmod arithmetic in this slice;
  the SPELLMOD_COST application itself (world.rs:15216) is correct. Not re-audited here (out of slice).
- M4.q note says "5301 finally procs" via the hidden 0xFF slot; confirmed: passive talent auras apply
  through `apply_passive` (auras.rs:319) at learn time (world.rs:28639-28655) and at login
  (apply_known_passives, world.rs:18763), and feed `apply_spell_mods`. Ledger claim accurate.
- PLAYER_CHARACTER_POINTS1 = 1102 (world.rs:18818) — value not cross-checked against a 1.12
  UpdateFields header in this pass (no 1.12 UpdateFields.h in CPP_ROOT under that name); the M4.q note
  asserts 1102 and the talent pane reads it. Flagged for a constants pass, not a confirmed finding.

# Out of scope
- Eluna hooks in LearnTalent/resetTalents/SetFreeTalentPoints (`#ifdef BUILD_ELUNA`,
  Player.cpp:19896, 3800, 2815) — Do-NOT-port.
- Playerbots learnClassLevelSpells (Player.cpp:19448 `#ifdef ENABLE_PLAYERBOTS`) — Do-NOT-port.

# Coverage
- C++ symbols in slice: 9 (LearnTalent, resetTalents, resetTalentsCost, CalculateTalentsPoints,
  InitTalentForLevel/UpdateFreeTalentPoints, AddSpellMod, ApplySpellMod, GetSpellMod /
  IsAffectedBySpellmod / isAffectedOnSpell, GetSpellAffectMask). Mapped via behavior + provenance
  tags: all 9. GetSpellMod (single-mod-by-spellId lookup) has no direct Rust analogue because the
  Rust recompute model has no per-spell SpellModifier objects to look up — subsumed by the aura
  iteration; not a gap. Missing: none (all gaps are behavioral, see F1-F3).
- Constants verified against CPP_ROOT: SpellModOp enum 0..32 (SpellDefines.h:394-426) vs spells.rs
  519-543 - match; SPELLMOD_FLAT/PCT = 107/108 (PlayerDefines.h:33) - the Rust keys on
  AURA_ADD_FLAT/PCT_MODIFIER aura-kind, equivalent; SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS = 0x20000000
  (SpellDefines.h:167) vs spells.rs:63 - match; GOLD = 10000 copper (SharedDefines.h:125 SILVER*100)
  vs world.rs:9280 - match; MONTH = 30*24*3600 (shared/Common.h:117) vs world.rs:9282 - match;
  MAX_TALENT_RANK = 5 (ranks:[u32;5], dbc/src/lib.rs:187) - match.
- Delegated (wow_srp/gtker): SMSG_SET_FLAT/PCT_SPELL_MODIFIER routed through
  wow_world_messages::vanilla (world.rs:18739, 18748) — eff:u8, op:u8, value:u32 layout matches the
  C++ `data << uint8(eff) << uint8(op) << int32(val)` (Player.cpp:17003-17007). No golden byte test
  exists for these two opcodes (finding-adjacent: minor; not movement/auth). MSG_TALENT_WIPE_CONFIRM
  used for the unaffordable-reset echo (world.rs:18848) — layout not golden-tested.
- Tests run: `cargo test -p world-core talent` -> 1 passed
  (talent_reset_cost_climbs_then_caps_then_decays), 0 failed. No test covers LearnTalent's
  rank/budget/prerequisite/row gates or the apply_spell_mods flat/pct fold and mask matching — these
  were verified by reading only.
