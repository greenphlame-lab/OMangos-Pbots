---
area: spells
slice: spells__SpellMgr_chains_groups (SpellChainNode, GetFirstSpellInChain, GetPrevSpellInChain, GetSpellRank, IsHighRankOfSpell, spell groups/stacking, spell_learn_spell, IsPositiveSpell/Effect, GetSpellMaxTargets, GetSpellRadius, no-stack)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F5 all resolved; F1/F2 re-verified against HEAD and the live DB 2026-08-03)
checked: 2026-06-15
---

# Summary
The chain/rank surface that the shipped content actually exercises (trainer rank
gates and SMSG_SUPERCEDED_SPELL upgrades) is faithful: `vanilla.spell_chain` is
loaded and `first_spell_in_chain`/`chain_node` reproduce `GetFirstSpellInChain`/
`GetPrevSpellInChain` correctly by walking `prev`. Several slice symbols
(`IsNoStackSpellDueToSpell`, `IsRankSpellDueToSpell`, `IsSpellHaveSingleAura`,
`GetSpellGroupId`, `GetSpellMaxTargetsWithCustom`, `IsHighRankOfSpell`) do **not
exist** in this classic CMaNGOS source — they are TBC+/later-MaNGOS symbols; the
classic equivalents (`IsSingleTargetSpells`, `MaxAffectedTargets`) are present and
mapped. The real divergences: (1) positivity is approximated by `!is_offensive`
rather than `IsPositiveSpell`, which mis-slots non-damaging debuffs as buffs
[major]; (2) the `spell_learn_spell` table is never loaded [minor]; (3) `addSpell`
does not recursively learn previous ranks [minor]; (4) `SpellChainNode.first`/
`rank` are dropped from the Rust `ChainNode` (no live consumer, but a structural
note) and supersede keys off `chain.prev` rather than `GetSpellBookSuccessorSpellId`
[minor].

# Findings

## F1: Aura positivity uses `!is_offensive` instead of `IsPositiveSpell`/`IsPositiveEffect` [severity: major]
- C++: src/game/Spells/SpellMgr.h:1158-1288 (`IsPositiveEffect`, `IsPositiveSpell`)
  + 1111-1157 (`IsPositiveEffectTargetMode`). Positivity is per-effect: it inspects
  the effect's implicit target mode (positive/negative/neutral target), the aura
  name, the `SPELL_ATTR_AURA_IS_DEBUFF` attribute, `APPLY_AREA_AURA_ENEMY`, and a
  handful of dummy/spell-id special cases. A spell is negative if *any* effect is
  negative.
- Rust: crates/world-core/src/world.rs:14461 and :22189
  (`positive = !spells::is_offensive(spell)`), feeding `auras::Application.positive`
  → aura slot range in crates/world-core/src/auras.rs:271-275 and `is_positive()`
  at :124. `is_offensive` (crates/world-core/src/spells.rs:1215) is true only when an
  effect is a direct *damage* effect (SCHOOL_DAMAGE / WEAPON_DAMAGE family).
- Difference: any aura-only debuff with no direct-damage effect is classified
  positive and placed in the positive (buff) slot range (slots 0..31, click-
  cancelable), and is treated as a buff by the `is_positive()` filters in the
  damage-aura iteration (world.rs:14352) and the dispel/aura scan (world.rs:30063).
  Concrete inputs that diverge: Curse of Weakness (702), Demoralizing Shout (1160),
  Faerie Fire (770), Mind-Numbing Poison (5760), Hunter's Mark (1130) — all
  aura-only, `is_offensive == false` → wrongly slotted as positive/cancelable.
  In C++ these are negative (debuff slots, not cancelable, counted as hostile).
- Suggested fix: port `IsPositiveSpell`/`IsPositiveEffect` (per-effect target-mode
  classification + the `AURA_IS_DEBUFF` attribute + `APPLY_AREA_AURA_ENEMY` and the
  small spell-id special-case list) and drive `Application.positive` from it instead
  of `!is_offensive`. Keep `is_offensive` for "needs a hostile target" gating.
- Resolution: positivity was `!spells::is_offensive` (a direct-damage-effect test), so every aura-only debuff was slotted as a buff. The classic decision tree is now ported in `crates/world-core/src/spells.rs`: `TARGET_FILTER` (the 64-row `SpellTargetInfoTable` filter column, re-checked row-by-row against `SpellTargets.cpp`), `target_filter`, `is_positive_spell`, `is_positive_effect`, `is_positive_effect_target_mode`, `is_positive_aura_holder` and `is_positive_effect_index`, with `SPELL_ATTR_AURA_IS_DEBUFF = 0x0400_0000` and `SPELL_ATTR_PASSIVE = 0x40` confirmed by number against `SpellDefines.h:56,36`. Holder polarity now comes from `is_positive_aura_holder` (`crates/world-core/src/world/aura_state.rs`, the `let positive =` in the holder builder, plus the persisted-aura path in `crates/world-core/src/world.rs`); `is_offensive` survives only as the hostile-target gate. All five named inputs re-measured against live `vanilla.spell_template` 2026-08-03: 702/770/5760 carry implicit target A = 6 (`TARGET_UNIT_ENEMY` -> `FILTER_HARMFUL`), 1130 carries `attributes & 0x04000000`, 1160 carries implicit target B = 15 — every one classifies negative. Pinned by `aura_only_debuffs_are_classified_negative`, `an_enemy_targeted_aura_holder_is_a_debuff`, `the_debuff_attribute_still_forces_a_negative_holder`, `a_damage_spell_with_an_enemy_dot_keeps_a_negative_holder` (`cargo nextest run -p world-core` green 2026-08-03).

## F2: `spell_learn_spell` table is never loaded [severity: minor]
- C++: src/game/Spells/SpellMgr.cpp:1662-1760 (`LoadSpellLearnSpells`) builds the
  `mSpellLearnSpells` multimap from the `spell_learn_spell` DB table **and** the DBC
  `SPELL_EFFECT_LEARN_SPELL` effects.
- Rust: `learned_spell` (crates/world-core/src/spells.rs:1053) scans only the spell
  template's `SPELL_EFFECT_LEARN_SPELL` effects (the DBC half) and the cast-time
  handler (world.rs:13953) learns each LEARN_SPELL trigger; the `vanilla.spell_learn_spell`
  table (schema present, crates/db/migrations/vanilla/0001_initial_schema.sql:2685)
  is never SELECTed anywhere (`rg spell_learn_spell crates/ bin/` → only the schema).
- Difference: the 7 classic `spell_learn_spell` rows (sql/base/mangos.sql:13599) are
  not honored — e.g. 2842→8681 (rogue Poisons → instant Poison teach), 24866→24864,
  17002→24867 (Furious Howl). Most others (33388/33391 riding) are TBC IDs absent in
  1.12. Narrow but real: learning the parent does not auto-grant the dependent.
- Suggested fix: add a `spell_learn_spell` loader (entry → set of taught spells) and
  fold it into `learn_spell`'s teach cascade alongside the DBC LEARN_SPELL effects.
- Resolution: `vanilla.spell_learn_spell` had no loader. `SpellStore` now SELECTs `entry, spellid, active` into `learn_spells`, exposed by `learned_spells()` (`crates/world-core/src/spells.rs`, upstream `SpellMgr::GetSpellLearnSpellMapBounds`) and consumed in `learn_spell` (`crates/world-core/src/world.rs`) — `active` rows through `learn_spell`, inactive ones through `learn_spell_disabled` — with the symmetric removal at the head of `unlearn_spell`. Measured on the live DB 2026-08-03 rather than assumed: the table holds 9 rows (2842->8681, 5149->1853/14922, 5784/13819->33388, 17002->24867 with `active = 0`, 23161/23214->33391, 24866->24864 with `active = 0`), so both the active and the disabled arm are reachable; the report's "7 classic rows" was the sql/base count.

## F3: `learn_spell` does not recursively learn previous ranks [severity: minor]
- C++: src/game/Entities/Player.cpp:3328-3362 (`Player::addSpell`) — learning a
  non-talent spell with a `GetPrevSpellInChain` recursively learns the previous rank
  (unless that rank is owned by an unknown talent).
- Rust: crates/world-core/src/world.rs:25561 (`learn_spell`) only reads `chain.prev`
  to decide the SMSG_SUPERCEDED_SPELL flag; it never learns the prev rank.
- Difference: granting a high rank directly (a quest/level reward or a `.learn`
  that skips lower ranks) leaves the lower ranks unlearned, whereas C++ back-fills
  them. Trainers are unaffected (ranks are bought in order), so this is dormant for
  the trainer path the ledger names; it bites only direct high-rank grants.
- Suggested fix: in `learn_spell`, if `chain.prev != 0` and the prev rank is not a
  known/unknown-talent rank, recurse to learn it before adding `spell`.
- Resolution: ALREADY IMPLEMENTED — verified 2026-08-02 at `70f6014f`, no code change needed.
  `learn_spell` (`crates/world-core/src/world.rs`) back-fills `chain.prev` recursively and carries the
  `Player::addSpell` provenance comment. The finding predates that work.

## F4: `ChainNode` drops `first`/`rank`; supersede keys off `chain.prev` not `forward_spellid` [severity: minor]
- C++: src/game/Spells/SpellMgr.h:1886 (`SpellChainNode{prev, first, req, rank}`);
  `SpellMgr::GetSpellRank` returns `node.rank`; supersede in Player.cpp:3386 uses
  `GetSpellBookSuccessorSpellId` (SkillLineAbility `forward_spellid`).
- Rust: crates/world-core/src/spells.rs:616 (`ChainNode{prev, req}` — no `first`,
  no `rank`); the loader (spells.rs:858) SELECTs only `spell_id, prev_spell, req_spell`
  although the table has `first_spell` and `rank` columns (schema :2645). Supersede
  (world.rs:25573-25586) keys off `chain_node(spell).prev`.
- Difference: `first` is recomputed by walking `prev` (equivalent — correct), and
  `SpellMgr::GetSpellRank`'s only classic consumers are the unported `IsSpellHigherRankOfSpell`
  and logging, so there is **no live behavioral break** today. The supersede simplification
  is equivalent for linear rank chains (the classic norm). Flagged as a fidelity/structural
  note: the dropped columns mean the Rust port silently trusts `prev` and cannot detect a
  `first`/`rank` mismatch the C++ loader validates.
- Suggested fix (optional): carry `first`/`rank` on `ChainNode` to keep the table 1:1
  and enable a faithful `GetSpellRank`; not required for current behavior.
- Resolution: FIXED — and the finding was LARGER than reported in a way that would have caused a bot
  regression if taken literally.
  Upstream keys the supersede sweep purely on `GetSpellBookSuccessorSpellId`
  (`SkillLineAbility.forward_spellid`, `SpellMgr.h:2285`), not on `chain.prev`. But `LoadSpellChains`
  (`SpellMgr.cpp:1289-1319`) builds `mSpellChains` from **Talent.dbc first** and only then from
  `forward_spellid` — so `chain.prev` is a strict SUPERSET that additionally contains every talent
  rank, and upstream handles talents on a separate branch entirely:
  `if (talentPos) { removeSpell(each lower rank) } else if (prev_spell) { learnSpell(prev_spell) }`.
  A bare key swap would therefore have left talent rank 1 ACTIVE alongside rank 2 in every bot's
  spellbook, because `crates/playerbot/src/factory/talents.rs:78-86` learns talent ranks through
  `bot_learn_spell` for every rank in order rather than through `learn_talent`. Upstream's full split
  was implemented instead: new `talent_lower_ranks` helper (`world.rs:47875`, `GetTalentSpellPos` plus
  the `RankID` walk), the talent/non-talent branch at `world.rs:47913-47928`, and the supersede sweep
  keyed on `dbc.spellbook_successor` alone at `world.rs:47932-47948`.
  Pinned by `a_talent_rank_up_unlearns_the_lower_ranks_instead_of_superseding_them`, seen RED
  (`left: [101, 102, 103], right: [103]`). The 1,460 playerbot and playerbot-host tests stay green.
- Side effect worth watching, NOT live-verified: this also fixes talent-point over-spend for bots.
  `talent_rank_weight` is `rank_index + 1` added per learn with no matching unlearn, so a bot buying
  ranks 1 -> 2 -> 3 was billing 1+2+3 = 6 points for a 3-point talent, where upstream's `removeSpell`
  decrements the lower rank and nets 3 (`Player.cpp:3432`, `:3602-3605`). Bots should now get
  materially deeper talent builds.
- New divergence found and NOT implemented — needs a decision: upstream additionally SKIPS the
  prev-rank back-fill when the previous rank is owned by a talent the player does not know
  (`Player.cpp:3327-3352`, the `IsSpellLearnToSpell` parent scan). The port back-fills unconditionally.

## F5: the prev-rank back-fill is unconditional; upstream skips ranks owned by an unknown talent [severity: minor]
Filed 2026-08-02 while fixing `#F4`. `#F4` fixed WHICH key drives the supersede sweep and split the
talent branch out; this is a separate condition on the non-talent back-fill arm, and was deliberately
not folded in.
- C++: `Entities/Player.cpp:3327-3352` — before `learnSpell(prev_spell)`, upstream runs the
  `IsSpellLearnToSpell` parent scan and SKIPS the back-fill when the previous rank is owned by a
  talent the player does not know. The intent is that you cannot acquire a talent rank as a
  side effect of learning a trainer rank.
- Rust: `learn_spell` (`crates/world-core/src/world.rs`) back-fills `chain.prev` recursively and
  unconditionally, with no parent scan.
- Difference: learning a spell whose previous rank happens to be a talent rank the player never
  spent a point on silently grants that talent rank. Wrong direction (granting something unearned),
  and it interacts with the talent-point accounting `#F4` just corrected.
- Reachability: NOT measured. Needs the set of chains where a trainer-learnable rank has a
  talent-owned predecessor — a join over `spell_chain` against Talent.dbc. Note the port's
  `Dbc::talent_rank_weights` is private and is not rebuilt by the test harness's `with_dbc`, so this
  is currently hard to pin from a unit test; see the harness gaps in `HANDOFF.md`.
- Suggested fix: port the `IsSpellLearnToSpell` parent scan and gate the back-fill on it.
- Owner slice: `crates/world-core/src/world.rs` (`learn_spell`).
- Resolution: FIXED — **and the finding's stated blocker was REFUTED.** `Dbc::talent_rank_weights` is
  not what the scan needs: `talent_lower_ranks` already goes through the public `Dbc::talents()`, and
  the scan needs only `talents()` plus `talent_tab_class_mask()`, both public.
  `prev_rank_owned_by_an_unknown_talent(player, prev)` now gates the back-fill, reproducing
  `Player.cpp:3327-3352`'s scan shape exactly — class-mask filter, first rank spell that
  `spell_learn_spell`-teaches `prev`, break on the first talent that yields one, verdict `!HasSpell(parent)`.
  RED: `the talent-owned rank must NOT be granted as a side effect`.
- Harness seams added, both proven load-bearing: `Dbc::push_talent_tab(tab, class_mask)` — removing the
  call from the test makes it fail, because an empty store answers class mask 0 and the scan skips every
  talent — and `SpellStore::insert_learn_spell`. `crates/dbc`'s `Cargo.toml` was deliberately NOT
  touched; the two `wow_world_base` types both derive `Default`, so the seams use `Default::default()`
  with a `reason`-carrying allow explaining why.

# Acknowledged divergences
- `vanilla.spell_chain` as the chain source-of-truth (instead of deriving from
  Talent.dbc + SkillLineAbility `forward_spellid` and merging the DB override) is the
  documented architecture translation (KNOWN: "trainers use `spell_chain` rank gates").
  In classic the DB `spell_chain` table is comprehensive, so the chain *set* is
  equivalent; verified `first_spell_in_chain` reproduces `GetFirstSpellInChain`.
- `GetSpellRadius` (SpellMgr.h:55) is delegated to SpellRadius.dbc via crates/dbc and
  consumed at world.rs:14595/17950/18003 — faithful per the M4.r radius work.
- `GetSpellMaxTargetsWithCustom` does not exist in classic; the field is
  `MaxAffectedTargets` (Spell.cpp:483), imported via the `maxaffectedtargets` column
  (spells.rs SpellTemplate). No divergence.
- `IsSingleTargetSpells` (SpellMgr.h:2245) → `is_single_target_spells`
  (spells.rs:1025): verified equivalent (mechanic table + `IsSpellAnotherRankOfSpell`
  via shared first-in-chain + same-family flag overlap).
- The provenance constants opened and value-checked in this slice: LEARN_SPELL = 36
  (spells.rs:1056, world.rs:13898 — matches SPELL_EFFECT_LEARN_SPELL), SPELLFAMILY_GENERIC
  used in family-overlap (matches). No mis-tagged constant found in the chain/learn path.

# Deferred (tracked)
None of these gaps appear in the KNOWN partial-port note. KNOWN scopes the slice to
"trainers use spell_chain rank gates + SMSG_SUPERCEDED_SPELL rank upgrades", which is
faithful; the positivity model, `spell_learn_spell`, and recursive prev-rank learning
are not enumerated as deferred, so F1-F3 are untracked gaps (audit of the ledger's
completeness), not deferrals.

# Ledger & tag discrepancies
- KNOWN claims the slice surface is `spell_chain` rank gates + SUPERCEDED upgrades;
  that surface IS faithful. But the slice dispatch lists six symbols
  (`IsNoStackSpellDueToSpell`, `IsRankSpellDueToSpell`, `IsSpellHaveSingleAura`,
  `GetSpellGroupId`, `GetSpellMaxTargetsWithCustom`, `IsHighRankOfSpell`) that do not
  exist in classic CMaNGOS (confirmed: `grep -rln` over src/game returns nothing).
  The slice definition is over-broad relative to the 1.12 oracle — these are TBC+
  symbols. No action on code; note for the dispatcher.
- `vanilla.spell_chain` schema carries `first_spell` and `rank` columns
  (0001_initial_schema.sql:2645) that the loader (spells.rs:858) never reads — dead
  columns relative to the live `ChainNode`. Doc/schema note, not a code fix.
- `vanilla.spell_learn_spell` schema exists (0001:2685) with no loader — F2.
- Tag `upstream: SpellChainNode` on `ChainNode` (spells.rs:615) is accurate for the
  fields kept but understates the C++ struct (omits `first`/`rank`); the comment is
  fair given the deliberate recompute-`first` choice.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/Anticheat/extractor symbols in the
chain/learn/positive path).

# Coverage
- C++ symbols in slice that exist in classic: GetSpellChainNode, GetFirstSpellInChain,
  GetPrevSpellInChain, GetNextSpellInChain, GetSpellRank (chain), IsSpellHigherRankOfSpell,
  IsSpellAnotherRankOfSpell, IsSingleTargetSpell(s), GetSpellBookSuccessorSpellId,
  IsSpellLearnSpell/LoadSpellLearnSpells, IsPositiveEffect/IsPositiveSpell,
  GetSpellRadius, MaxAffectedTargets, LoadSpellChains — N=15 examined.
  Mapped via tags/equivalents: 11 (chain accessors, first-in-chain, single-target,
  radius, max-targets, learn-at-cast). Diverging/partial: 4 (F1-F4).
  Non-existent in classic (slice over-broad): IsNoStackSpellDueToSpell,
  IsRankSpellDueToSpell, IsSpellHaveSingleAura, GetSpellGroupId,
  GetSpellMaxTargetsWithCustom, IsHighRankOfSpell.
- Delegated (wow_srp/gtker): none in this slice; GetSpellRadius delegates to
  crates/dbc (SpellRadius.dbc), not a gtker message crate. No golden wire test
  applies (no packet layout in this slice except SMSG_SUPERCEDED_SPELL, which is
  owned by crates/wire and out of this slice's chain/learn focus).
- Tests run: `cargo nextest run -p world-core --no-run` → compiled clean
  (Finished test profile, 0 errors).
