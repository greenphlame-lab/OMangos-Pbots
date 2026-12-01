---
area: conditions
slice: ConditionEntry::Meets + each CONDITION_* evaluation + CONDITION_FLAG_REVERSE_RESULT
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-14
---

# Summary
The shared `conditions` evaluator (`ConditionStore::satisfied` + `meets`) faithfully ports the
combinators (NOT/OR/AND), REVERSE_RESULT, and the player-driven condition kinds the
gossip/vendor/trainer/quest data exercises. Enum values, the REVERSE_RESULT flag bit (0x1), the
reputation rank thresholds, the team race split, race/class masks, level/skill/spell tri-state
operands, and the QUEST_NONE / QUESTAVAILABLE / SKILL_BELOW logic all match the C++ line-for-line.
No constant or flag-bit mismatch was found. The findings are: (1) `CONDITION_AURA` ignores the
effect-index operand (`value2`), so it can match on a different effect than the C++; (2) the ledger
is stale — reputation ranks (kinds 5/30) are claimed "Missing/deferred" but are in fact fully
implemented and wired; (3) `CONDITION_QUESTTAKEN` value2==2 / value2==0 drop the C++ `!rewarded`
distinction (benign under the Rust quest-log data model); (4) skill compares a single stored value
where C++ uses skill+permanent-bonus; (5) the evaluator always requires a player where C++
`CanBeUsedWithoutPlayer` permits some kinds without one. The KNOWN "Missing" kinds (holidays,
instance encounters, waypoint, world script, learnable ability, pvp/area-flag/combat) correctly
fail closed and log once.

# Findings

## F1: CONDITION_AURA ignores the effect-index operand [severity: minor]
- C++: Conditions.cpp:182-185 (`CONDITION_AURA`) — `target->HasAura(m_value1, SpellEffectIndex(m_value2))`
  checks the aura is present AND applied at effect index `value2`.
- Rust: crates/world-core/src/conditions.rs:127 — `ctx.auras.contains(&value1.unsigned_abs())`
  checks only that the spell id is among the player's auras; `value2` (effect index) is discarded.
- Difference: a row `(type=1, value1=spellX, value2=2)` requiring effect index 2 will pass in Rust
  whenever spellX is on the player by ANY effect, including a spell whose effect 2 is not an aura.
  The `ConditionContext.auras` slice carries only spell ids (no per-effect index), so the operand
  cannot be honoured without enriching the context. Low real impact: vanilla aura conditions almost
  always use effindex 0 and a single-aura spell.
- Suggested fix: carry `(spell, effect_index)` pairs in `ConditionContext::auras` and match both,
  or document the effindex relaxation in the module note.
- Resolution: FIXED — `ConditionContext::auras` is now `&[(spell, effect index)]`, one entry per
  applied aura effect (upstream's `SpellAuraHolder::m_auras[]`), built in `map_data_reads.rs:3932`, and
  the arm matches both halves instead of discarding `value2`.
  Labelled PIN, mutation-checked: green-on-arrival was structurally impossible here because the type
  change makes the old behaviour unwritable.
- Reachability measured: exactly one `conditions` row uses a non-zero effect index — 1399, spell 30238
  Lordaeron's Blessing, index 1 — and that spell's only aura effect IS at index 1, so no live answer
  changes today.

## F2: CONDITION_QUESTTAKEN drops the `!rewarded` distinction [severity: minor]
- C++: Player.cpp:12276-12293 (`IsCurrentQuest`) — value2==0 is
  `INCOMPLETE || (COMPLETE && !rewarded)`; value2==2 is `COMPLETE && !rewarded`.
- Rust: crates/world-core/src/conditions.rs:155-163 — value2==2 is `status == COMPLETE`
  (no `!rewarded` check); value2==0 ("any") returns true for any slot present in the quest log
  regardless of status.
- Difference: behaviorally equivalent under the current Rust data model — rewarded quests are moved
  to `completed_quests` and removed from `quest_log`, so only INCOMPLETE/COMPLETE statuses live in
  the log. If a rewarded-but-not-removed quest ever lingered in `quest_log`, Rust would report it as
  taken where C++ would not. No reachable divergence today.
- Suggested fix: none required; add a comment tying the relaxation to the "rewarded leaves the log"
  invariant so a future log-retention change doesn't silently regress this.
- Resolution: done as suggested (2026-06-14), re-verified 2026-08-02 — no behaviour change, because
  the finding itself found none. `crates/world-core/src/conditions.rs:254-257` now carries the guard
  comment above the `CONDITION_QUESTTAKEN` arm: "Upstream gates value2 0/2 on `!rewarded`; we omit it
  because a rewarded quest is moved out of `quest_log` into `completed_quests`, so only
  INCOMPLETE/COMPLETE ever live here. If quest-log retention ever changes, restore the `!rewarded`
  check." The arm below it (`conditions.rs:258-266`) is unchanged: `1 => INCOMPLETE`,
  `2 => COMPLETE`, `_ => true`. The invariant it leans on is still true — `CONDITION_QUESTREWARDED`
  (`conditions.rs:253`) reads `completed_quests`, not the log.

## F3: CONDITION_SKILL/SKILL_BELOW compare stored value, not skill+perm-bonus [severity: minor]
- C++: Conditions.cpp:215-219 / 377-385 use `GetSkillValueBase` = `GetSkill(id, true, false)`
  (skill value + permanent bonus, excluding temporary bonus) — Player.h:1727.
- Rust: crates/world-core/src/conditions.rs:148-151 / 193-202 compare `rank.value` directly.
- Difference: if `SkillRank.value` stores only the raw skill rank (no permanent enchant/spell
  bonus), a player whose effective base value is boosted by a permanent bonus over the threshold
  would fail the Rust check. Permanent skill bonuses are rare in 1.12 and the gossip/trainer data
  rarely gates on them, so impact is low — but the semantics differ from `GetSkillValueBase`.
- Suggested fix: confirm whether `SkillRank.value` already folds in permanent bonuses; if not,
  compute base = value + permanent bonus before the comparison.
- Resolution: FIXED — new `skill_value_base()` helper (`conditions.rs:1596`) wired into
  `CONDITION_SKILL` (`:249`) and `CONDITION_SKILL_BELOW` (`:308`). Checked BY SYMBOL, not by name:
  `Player.h:1725-1728` defines `GetSkillValue = GetSkill(id, true, true)` (perm + temp) and
  `GetSkillValueBase = GetSkill(id, true, false)` (perm ONLY); `Conditions.cpp:218` and `:384` both
  call `GetSkillValueBase`, so the permanent bonus counts and the temporary one must not. The
  `std::max(0, value)` clamp (`Player.cpp:5492-5521`) is reproduced. `HasSkill` (`Player.cpp:5380`)
  is line-presence only regardless of value, which the existing `.find()` already matched.
  The June resolution retiring this as "non-reachable" rested on `SkillRank::perm_bonus` not
  existing; it does (`entities/item.rs:60`) and is live via `AURA_MOD_SKILL_TALENT`
  (`world.rs:57848` -> `world.rs:48109`). Pinned by
  `skill_conditions_count_the_permanent_bonus_but_not_the_temporary_one`, which asserts a temp bonus
  of the SAME size does not open the gate — seen red before the fix.
- Reachability, re-measured 2026-08-02 and CORRECTING an earlier estimate of 16,430: the true figure
  is **82 of 21,811 characters (0.38%)**. Method: 60 condition rows of type 7/29 exist, all on
  professions {129,164,165,171,182,185,186,197,202,333,356}; only 2,699 characters hold any of those
  skills. `perm_bonus` has no `character_skill` column — it comes solely from
  `SPELL_AURA_MOD_SKILL_TALENT` (aura 98; aura 30 is the *temporary* MOD_SKILL). Parsing
  `data/dbc/Spell.dbc` gives exactly two aura-98 spells touching a gated skill — 20552 Cultivation
  (+15 Herbalism, tauren) and 20593 Engineering Specialization (+15 Engineering, gnome) — known by
  4,268 characters, of whom 546 carry the bonus on a skill a condition row reads and 104 flip at
  least one row. Restricted to condition entries actually referenced by content (38, 202, 247, 391,
  392, 393): 82 characters.

## F4: evaluator always requires a player; C++ allows some player-less kinds [severity: minor]
- C++: Conditions.cpp:1003-1021 (`CanBeUsedWithoutPlayer`) plus per-kind `CheckParamRequirements`
  (lines 516-597) — kinds like ACTIVE_GAME_EVENT(12), AREA_FLAG(13), SPAWN_COUNT(39),
  WORLD_SCRIPT(40), WORLDSTATE(42) require no player target and evaluate against map/source.
- Rust: crates/world-core/src/world.rs:15661-15668, 22424-22442 — `condition_satisfied` takes a
  `&Player`; the dbscript TERMINATE_COND path fails closed (`None => false`) when there is no player.
- Difference: a player-less dbscript condition that the C++ would evaluate (e.g. an active-event or
  spawn-count gate during a no-actor script step) fails closed in Rust. Of the implemented kinds,
  only ACTIVE_GAME_EVENT (12) is reachable player-lessly and would be wrongly denied. The
  gossip/vendor/trainer/quest call sites always supply a player, so this is confined to dbscripts.
- Suggested fix: when the dbscript condition is one of the player-independent kinds, evaluate with a
  map/event context instead of bailing; or document the player-required narrowing.
- Resolution: FIXED — a two-line reroute, as filed. `ConditionStore::satisfied_without_player` already
  existed and was already wired for the spawn-group worldstate gate; the dbscript `TERMINATE_COND` arm
  still read `None => false` and called the player-taking `condition_satisfied`.
  RED: `a player-less condition must be evaluated against the map, not failed closed / left: 0 / right: 1`.
- Reachability measured: 51 `TERMINATE_COND` rows exist, of kinds 1, 6, 9, 36, 39, 42 and -2, and
  exactly one — a `dbscripts_on_event` row naming a `CONDITION_WORLDSTATE` entry — is
  player-independent and reachable without an actor.

## F5: `TERMINATE_COND`'s polarity is inverted [severity: minor]
Filed 2026-08-02 while fixing `#F4`, which rerouted the same six lines. Deliberately not folded in: a
polarity flip across the quest scripts is a decision, not a repair.
- C++: `ScriptMgr.cpp:2713-2717` — `terminateResult = IsConditionSatisfied(...)`, with the ADDITIONAL
  flag negating it; and `HandleScriptStep`'s documented contract (`:1689`) is "return true iff further
  parts of this script shall be skipped". So by default the script terminates when the condition
  **holds**.
- Rust: `crates/world-core/src/world.rs:32277` terminates when the condition **fails**.
- Difference: every `TERMINATE_COND` step runs inverted — scripts continue where upstream stops and
  stop where upstream continues.
- What makes this look deliberate rather than a typo, and therefore a decision: command 31's polarity
  in this port IS correct by contrast (`ScriptMgr.cpp:2653-2667`), so someone appears to have chosen
  34's reading. It should either be flipped or written into `docs/porting/M4I_AUDIT.md` as an
  intentional divergence — a self-authored code comment is not a decision.
- Reachability: 51 rows, concentrated in `dbscripts_on_quest_start` (40). Measure what those 40 scripts
  actually do before flipping — an inverted terminate that has been live for a while may have content
  built around it.
- Owner slice: `crates/world-core/src/world.rs`.
- Resolution: FIXED — the polarity is flipped, `satisfied == invert` becomes `satisfied != invert`.
  Premise confirmed against the oracle before touching it. `HandleScriptStep` (`ScriptMgr.cpp:1688-1689`)
  is documented "Return true if and only if further parts of this script shall be skipped"; command 34
  ends `return terminateResult;` where `terminateResult = IsConditionSatisfied(...)`, negated only under
  `SCRIPT_FLAG_COMMAND_ADDITIONAL` = **0x008** (`ScriptMgr.h:154`, checked by number — 0x004 is
  `SOURCE_TARGETS_SELF`). `ScriptMgr.h:96` states it in words.
  Command 31 IS genuinely the other way round (`ScriptMgr.h:88-89`), which is what made 34 look like a
  deliberate choice — but 31 asks a DIFFERENT question, whether a searched npc exists, so it is not a
  competing convention. That resolves the doubt that had this parked as a maintainer decision.
- The live sanity check is what settles it. Of the 40 `dbscripts_on_quest_start` rows, the conditions
  are `CONDITION_DEAD_OR_AWAY` (player dead or >60 yd; creature dead) and `CONDITION_SPAWN_COUNT`.
  Flipped, they read: terminate the escort and fail the quest when the player dies or wanders off, or
  when the escortee dies — textbook escort-abort. **Under the old polarity they terminated when the
  player was ALIVE AND NEARBY**, aborting every healthy escort a second in, and ran to completion when
  he was dead. The flip is unambiguously the repair.
  "Content may have been built around it" was a reachability argument dressed as a decision;
  reachability sets priority, never existence.
- Evidence: RED (`no ADDITIONAL: terminateResult = IsConditionSatisfied -> a held condition ends the
  run`), with all four arms pinned — with and without ADDITIONAL, satisfied and not. One pre-existing
  test (the `#F4` player-less fix) had encoded the inverted observable; its assertion was flipped while
  preserving what it actually distinguishes, evaluated-vs-failed-closed.
- Survey: 51 rows use command 34 across all ten dbscript tables; only 3 use ADDITIONAL; 38 carry
  `failQuest`. That last number matters — see `#F6`.

## F6: command 34 ignores `datalong2` (`failQuest`) [severity: minor]
Filed 2026-08-02 while fixing `#F5`. Pre-existing and unchanged by that edit — but it only becomes
REACHABLE now that the polarity is right, which is why it is filed now rather than earlier.
- C++: `ScriptMgr.cpp`'s `SCRIPT_COMMAND_TERMINATE_CONDITION` arm reads `datalong2` and, when
  `terminateResult` is true, fails that quest **for the player's whole group**, not just the actor.
- Rust: the port's command-34 arm ignores `datalong2` entirely.
- Difference: an escort that aborts does not fail the quest, so the player is left holding a quest whose
  script has stopped. Before `#F5` this was masked — the terminate fired on the wrong condition anyway,
  so the missing fail was the lesser of two problems.
- Reachability: **38 of the 51 command-34 rows set `datalong2`**, concentrated in
  `dbscripts_on_quest_start` — i.e. the large majority of escort aborts.
- Suggested fix: read `datalong2` and fail the quest for the group when `terminateResult` holds. Note
  the GROUP scope — failing only the actor would be a second divergence.
- Owner slice: `crates/world-core/src/world.rs`.
- Resolution: FIXED — and the filed description was INCOMPLETE in a way that mattered.
  `ScriptMgr.cpp:2719-2735` is `if (terminateResult && failQuest && player)`: with a group, it loops
  every member and fails only those at **`QUEST_STATUS_INCOMPLETE`**; without one, the actor alone.
  That `INCOMPLETE` gate was not in the finding text, and it is load-bearing — a `COMPLETE` log entry
  is spared. The port's `fail_player_quest` only guards against `FAILED`, so the gate had to go at the
  call site rather than being assumed.
  The command-34 arm now reads `step.datalong[1]`, builds `[actor] + group_rosters[actor]`, and fails
  each member whose slot is INCOMPLETE.
  RED: `the actor's quest is failed when a TERMINATE_COND with datalong2 fires / left: Some(3) / right: Some(5)`.
- Port narrowing recorded at the call site: `group_rosters` is fanned per map, so a member on another
  map is out of reach, where upstream fails them regardless of location.

# Acknowledged divergences
- CONDITION_FLAG_REVERSE_RESULT (0x1): conditions.rs:69 reads `flags & 0x1`; applied as
  `meets(..) != reversed` (conditions.rs:102) — matches Conditions.cpp:126-127 (`result = !result`).
  Verified the flag bit value against Conditions.h:87 (`= 0x1`). CONDITION_FLAG_SWAP_TARGETS (0x2)
  is target-swapping for source/target and is n/a to the player-only port.
- Enum values: every Rust match arm (-3..=43) matches Conditions.h:30-82 exactly (NOT=-3, OR=-2,
  AND=-1, NONE=0, AURA=1 … IS_IN_COMBAT=43); UNUSED/RESERVED slots (16,20,21,24,25,27,32,34,41)
  are correctly absent.
- Reputation rank conversion: conditions.rs:220-229 `THRESHOLDS=[-6000,-3000,0,3000,9000,21000,42000]`
  reproduces `ReputationToRank` (ReputationMgr.cpp:30-40) with PointsInRank
  {36000,3000,3000,3000,6000,12000,21000,1000}, Reputation_Cap=42999 — boundaries verified
  identical for ranks 0..7.
- CONDITION_TEAM (6): conditions.rs:143-146 `(value1 == 469) == alliance`, alliance races
  `1|3|4|7` — matches `GetTeam()` / TeamForRace (Human/Dwarf/NightElf/Gnome alliance).
- RACE_CLASS(14), LEVEL(15), SPELL(17), QUESTAVAILABLE(19), QUEST_NONE(22), SKILL_BELOW(29),
  GENDER(35), ITEM(2)/ITEM_WITH_BANK(23 -> bag scan), ITEM_EQUIPPED(3), AREAID(4 zone-level):
  all checked against Conditions.cpp arms and found faithful (AREAID zone-only is the documented
  KNOWN limitation).
- Unported kinds fail closed + log once: conditions.rs:209-240 (`log_unported`, atomic bitmask) —
  matches the KNOWN "fails closed like an unsatisfied condition" claim.

# Deferred (tracked)
KNOWN ("Conditions" note, UPSTREAM_SYNC.md ~line 226) lists as Missing — all confirmed fail-closed:
- AD_COMMISSION_AURA (10), PVP_RANK (11), AREA_FLAG (13), INSTANCE_SCRIPT (18),
  ACTIVE_HOLIDAY (26), LEARNABLE_ABILITY (28), COMPLETED_ENCOUNTER (31), LAST_WAYPOINT (33),
  DEAD_OR_AWAY (36), CREATURE_IN_RANGE (37), PVP_SCRIPT (38), SPAWN_COUNT (39),
  WORLD_SCRIPT (40), WORLDSTATE (42), IS_IN_COMBAT (43). Owner: the Conditions partial-port note
  ("each fails closed and logs once per kind").

# Ledger & tag discrepancies
- **Reputation ranks claimed Missing but are implemented.** UPSTREAM_SYNC.md (~line 226) lists
  "reputation ranks" under **Missing**, but CONDITION_REPUTATION_RANK_MIN (5, conditions.rs:140) and
  _MAX (30, conditions.rs:141) are fully implemented, backed by `ConditionContext::reputation_rank`,
  `conditions::reputation_rank`, and `World::reputation_rank` (world.rs:22439, 22446-22455). The
  ledger should move reputation ranks from Missing to implemented.
- **Stale test comment / module note.** conditions.rs:337-339 `unported_kind_fails_closed` uses
  kind 5 and comments "reputation rank min is not ported" — kind 5 IS ported; the test now passes
  because `3 >= 4` is false, not because the kind is unported. The module doc (conditions.rs:1-6)
  and the in-code comment list (conditions.rs:206-208) also omit reputation from the implemented set.
- **Stale comment "26 holidays, 28 learnable..."** at conditions.rs:206-208 is accurate but does not
  mention that 5/30 are handled above; harmless but worth aligning with F-ledger note.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat symbols in this slice).

# Coverage
- C++ condition kinds in slice: 41 active (-3..43 minus 9 unused/reserved). Mapped via the Rust
  match: combinators (-3/-2/-1), NONE(0), AURA(1), ITEM(2), ITEM_EQUIPPED(3), AREAID(4),
  REP_MIN(5), TEAM(6), SKILL(7), QUESTREWARDED(8), QUESTTAKEN(9), ACTIVE_GAME_EVENT(12),
  RACE_CLASS(14), LEVEL(15), SPELL(17), QUESTAVAILABLE(19), QUEST_NONE(22), ITEM_WITH_BANK(23),
  SKILL_BELOW(29), REP_MAX(30), GENDER(35) = 21 implemented.
  Fail-closed/deferred: 10,11,13,18,26,28,31,33,36,37,38,39,40,42,43 = 15.
- Provenance tags verified: conditions.rs header tag -> Conditions.h [ConditionType] /
  Conditions.cpp [ConditionEntry::Meets] (correct); flag bit tag -> CONDITION_FLAG_REVERSE_RESULT
  (value 0x1, correct vs Conditions.h:87); reputation_rank tag -> ReputationMgr::ReputationToRank
  (correct vs ReputationMgr.cpp:30).
- Delegated (wow_srp/gtker): none — pure gameplay logic, no wire layout.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib conditions::` -> 4 passed, 0 failed.

## Assessment (2026-06-14)
**This note does NOT close F1, F3 or F4, and they carry no resolution bullet.** Re-read 2026-08-02:
what it records for those three is an ACK — a documented narrowing that was judged non-reachable and
left in place — not a fix. Their ledger rows correctly read OPEN, and F1's and F4's own
`- Suggested fix:` bullets still describe unperformed work (a `(spell, effect_index)`
`ConditionContext`, and `Option<&Player>` + a `CanBeUsedWithoutPlayer` tree-walk). F3 is the same
shape: the port compares `rank.value` where upstream compares `GetSkillValueBase`, and the argument
that the two coincide holds only while no permanent skill bonus is modelled. Only **F2** is closed,
and its evidence is now a `- Resolution:` bullet in its own body.

All four findings assessed as intentional, non-reachable narrowings under the current model:
- **F2** — confirmed non-reachable (a rewarded quest leaves `quest_log` for `completed_quests`); added a guard comment in `conditions.rs` tying the omitted `!rewarded` check to that invariant so a future log-retention change restores it.
- **F3** — non-reachable: no permanent skill bonus is modeled anywhere, so `GetSkillValueBase` (value + permanent bonus) reduces to `value`. Faithful as written; revisit if permanent skill bonuses are ever added.
- **F1** (AURA effect-index) and **F4** (player-less kinds in dbscripts) — documented narrowings: the `ConditionContext` carries spell ids without per-effect index, and player-less dbscript conditions fail closed (only `ACTIVE_GAME_EVENT` is reachable player-lessly). Both need a context redesign (`(spell, effect_index)` pairs; `Option<&Player>` + `CanBeUsedWithoutPlayer` tree-walk) for zero current behavioral gain — tracked, not churned. The reputation-rank ledger staleness was already corrected (doc commit 5a396af).
