---
area: dbc
slice: dbc__DBCStores — crates/dbc vs game/Server/DBCStores.{h,cpp} + DBCStructure.h + DBCfmt.h
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-08-01
---

# Summary
The loaded-table set and every derived accessor in `crates/dbc/src/lib.rs` are
faithful to the 1.12.1 reference. I verified each constant, flag bit, and column
index against `DBCfmt.h` (the authoritative format strings) and the `wow_dbc`
0.3.0 read order, not just the field names. The documented `SkillLineAbility`
crate misalignment is correctly compensated by the four shifted accessors
(`ability_acquire_method`/`ability_gray`/`ability_min_skill_rank`/`ability_yellow`),
each landing on the true vanilla column. Talent, FactionTemplate, Faction,
ChrRaces (`unknown2` == startingTaxiMask col 14), TaxiNodes mount ordering,
AreaTable flags/area_bit, AreaTrigger box rotation, Lock Type/Index/Skill,
SpellItemEnchantment triples, SpellDuration, and the repair-cost math all match.
The `GetTalentSpellCost`/`GetTalentSpellPos` helpers are not named functions but
are faithfully inlined (rank+1 spent-point accounting in `free_talent_points`/
`learn_talent`, position folded into `talent_info`). The SQL substitution for
Spell.dbc is lossless for the accessors in scope. No divergent findings; two
low-severity observations and ledger notes below.

# Findings
None of behavioral significance. Two observations recorded as minor for the
record; neither changes an observable outcome.

## F1: `spell_duration_ms` collapses the C++ -1 "infinite" sentinel to 0 [severity: minor]
- C++: src/game/Spells/SpellMgr.cpp:56-64 (`GetSpellDuration`) — returns
  `(Duration[0] == -1) ? -1 : abs(Duration[0])`; -1 is the never-expires sentinel,
  0 is the missing-index default.
- Rust: crates/dbc/src/lib.rs:1052-1060 (`spell_duration_ms`) — returns `u32`,
  mapping the -1 row to `0`.
- Difference: **the original "NOT observable / no construction diverges / suggested fix: none
  required" conclusion recorded here was wrong and is retracted.** It rested on the premise that a
  `DurationIndex = 0` aura is permanent upstream. It is not. `SpellAuraHolder`'s constructor
  (`SpellAuras.cpp:5179-5182`) sets `m_permanent` only on
  `m_maxDuration == -1 || (m_isPassive && spellproto->DurationIndex == 0)` — the missing-row arm is
  gated on **passive**. `Unit::_UpdateSpells` (`Unit.cpp:4131-4141`) then removes any holder for
  which `!(IsPermanent() || IsPassive()) && GetAuraDuration() == 0`, i.e. a non-passive aura with no
  duration row is dropped on the very next unit update. The port maps both `-1` and missing-row to
  `0` (`crates/dbc/src/lib.rs:1624-1631`) and then treats `0` as permanent
  (`crates/world-core/src/auras.rs:575-576`, `expires_at: (duration_ms > 0).then(...)`), reached
  live from `crates/world-core/src/world/aura_state.rs:500,517-524` — so such an aura **never
  expires** here.
- Measured, not estimated (the original entry guessed). `data/dbc/SpellDuration.dbc` parses to 82
  rows; **exactly one** carries `Duration[0] == -1` — row id **21** — and exactly one carries a
  real `Duration[0] == 0` with a non-zero max: row id **187** (`0 / 0 / 5000`), used by spell 408
  Kidney Shot, whose entire duration therefore comes from the combo-point scale. `SpellDuration`
  ids run 1..553 with gaps, so index **0** has no row at all. Against the live DB
  (`vanilla.spell_template`): `durationindex = 21` → 6,145 spells (permanent on both sides, **zero**
  divergence — which is exactly why the collapse looked harmless), `durationindex = 187` → 1 spell,
  `durationindex = 0` → 11,007 spells, and index 0 is the only index used with no backing row. The
  genuinely divergent subset — non-passive (`attributes & 64 = 0`), carrying an aura effect, no
  duration row — is **8 spells**: 739 `Debuff Fire Resist (TEST)`, 10451 `Implosion`, 12332
  `Lathoric the Black`, 19770 `Gizelton Caravan`, 20939 `Undying Soul`, 24402 `Deafened`, 29127
  `Maypole Buff`, 29154 `Dummy Stoneskin`. Kidney Shot is a ninth case of the same class whenever
  its combo-scaled duration lands on 0.
- Partially addressed here: the API contract at `crates/dbc/src/lib.rs:1618-1636` was itself wrong —
  it described `-1` as "the *no duration* sentinel", conflating it with the missing-row `0`. It now
  states the three-way collapse explicitly and names `spell_duration_is_infinite` (already present
  at `crates/dbc/src/lib.rs:1663-1676`, correctly `is_some_and(|row| row.duration == -1)`) as the
  *only* permanence predicate. No behaviour changed, so this does not close the finding.
- Re-measured 2026-08-01 before fixing, all four numbers confirmed: `data/dbc/SpellDuration.dbc`
  parses to 82 rows (`WDBC`, 4 fields, 16-byte records); the ONLY row with `Duration[0] == -1` is
  id 21 (`21, -1, 0, -1`), the only row with a real `0` base is id 187 (`187, 0, 0, 5000`), ids run
  1..553 and **no** row has id 0. Every `durationindex` used by `vanilla.spell_template` has a
  backing row **except** 0. Counts: 0 → 11,007 spells, 21 → 6,145, 187 → 1. The divergent subset
  (non-passive `attributes & 64 = 0`, carries an aura effect, `durationindex = 0`) is exactly the
  eight named above — re-queried, same eight. None of the eight appears in
  `creature_template_addon.auras`, `creature_addon.auras`, `creature_ai_scripts.action*_param1` or
  `dbscripts_on_creature_death.datalong`, and none is referenced from `crates/content`, so the
  blast radius of making them expire is nil.
- Resolution: permanence is now the duration ROW's `-1`, taken from the existing
  `Dbc::spell_duration_is_infinite` (no second spelling was added; the predicate at
  `crates/dbc/src/lib.rs:1663-1676` is the only one and is now the only permanence source).
  `AuraBook::apply` split into `AuraBook::apply_holder(&Application, permanent, now)`
  (`crates/world-core/src/auras.rs:489-511`), which sets
  `expires_at = (!permanent).then(|| now + duration_ms)` at both the refresh
  (`auras.rs:562`) and first-apply (`auras.rs:600`) arms — so a non-permanent holder with a `0`
  duration gets an already-elapsed deadline and the next `expire` sweep reaps it, matching
  `Unit.cpp:4135` after the apply handlers have run. The cast path computes it once,
  `let permanent = dbc.spell_duration_is_infinite(spell.duration_index)`
  (`crates/world-core/src/world/aura_state.rs:525-536`, reused by the pre-existing
  SPELLMOD_DURATION `-1` guard) and calls `apply_holder`
  (`crates/world-core/src/world/aura_state.rs:658-663`).
  `AuraBook::apply` is kept as the thin `permanent = duration_ms == 0` wrapper for the two call
  sites outside this dispatch's allowed files — the login restore
  (`world.rs:41355`, whose persisted `character_aura.remaining_ms` is 0 for a holder that had no
  deadline) and `resurrect_ops.rs:506` — so the 6,145 permanent auras keep round-tripping
  untouched. `send_aura_duration` (`aura_state.rs:291-315`) now reads permanence off the stored
  deadline instead of `duration_ms == 0`, so a zero-length holder reports `0` on the wire rather
  than `-1`, and it gained upstream's `GetAuraSlot() >= MAX_AURAS` early-out (filed as F5 in
  `auras__SpellAuraHolder.md`).
- Fail-first transcript (RED, against unfixed code — `auras.rs`
  `a_non_permanent_zero_duration_holder_is_reaped`, then written against the old `apply` API):
  ```
  FAIL [ 0.002s] world-core auras::tests::a_non_permanent_zero_duration_holder_is_reaped
  panicked at crates/world-core/src/auras.rs:1788:9:
  assertion `left == right` failed: the zero-duration holder was reaped
    left: 0
   right: 1
  Summary [0.004s] 1 test run: 0 passed, 1 failed
  ```
- GREEN transcript (after the fix; the second and third tests are the other-direction pins the
  dispatch asked for — `a_permanent_holder_never_expires` stands for the 6,145 spells on index 21,
  `a_restored_holder_reads_zero_remaining_as_permanent` pins the DB round-trip):
  ```
  PASS [ 0.002s] world-core auras::tests::a_non_permanent_zero_duration_holder_is_reaped
  PASS [ 0.002s] world-core auras::tests::a_permanent_holder_never_expires
  PASS [ 0.002s] world-core auras::tests::a_restored_holder_reads_zero_remaining_as_permanent
  Summary [0.003s] 3 tests run: 3 passed, 1232 skipped
  ...
  Summary [0.311s] 1221 tests run: 1221 passed, 15 skipped   (cargo nextest run -p world-core)
  ```
  The data claim itself is pinned by the new ignored test
  `dbc::tests::permanence_is_the_minus_one_row_not_a_zero_duration`
  (`crates/dbc/src/lib.rs:2138-2176`), which asserts all three indices report duration `0`, that
  only 21 is infinite, that 187's max is 5000, and that 21 is the ONLY infinite row in 0..=553:
  ```
  MANGOS_DATA_DIR=<repo>/data cargo nextest run -p dbc --run-ignored all -E 'test(permanence_...)'
  PASS [ 0.021s] dbc tests::permanence_is_the_minus_one_row_not_a_zero_duration
  ```
- What this makes newly reachable (rule 3): three previously-impossible removals now happen.
  (a) the eight spells above are reaped on the next `process_auras` sweep instead of lasting
  forever — nothing references them, so this only frees slots; (b) Kidney Shot (408, index 187) cast
  with 0 combo points, or by a non-player caster (upstream's combo scale is `caster->IsPlayer()`
  only), now expires instead of sticking permanently; (c) an aura a `SPELLMOD_DURATION` drives to
  0 now expires rather than becoming permanent, which is upstream's post-mod `if (duration < 0)
  duration = 0` behaviour. All three land in the existing `process_auras` expiry path (field
  clear, modifier refresh, `forget_saved_aura`, retained-combo repayment, `on_aura_removed`,
  `AuraScript::on_remove`), no new code path.

## F2: `GetTalentSpellCost`/`GetTalentSpellPos` exist only as inlined logic [severity: minor]
- C++: src/game/Server/DBCStores.cpp:614-634 — `GetTalentSpellPos` maps a rank
  spell to `(talentId, rankIndex)`; `GetTalentSpellCost` returns `rank + 1`.
- Rust: crates/world-core/src/world.rs:16726-16733 (`free_talent_points`) and
  16800-16811 (`learn_talent`) inline the `index + 1` cost; the position is
  folded into crates/dbc/src/lib.rs:447 (`talent_info`) + 469 (`talents`).
- Difference: behavior-preserving idiom translation (manager singleton ->
  owned service methods), not a gap. The spent-point sweep counts each learned
  rank as `index + 1`, identical to `GetTalentSpellCost`. Verified the row-gate
  (`talent.row * 5`) and prereq logic match `Player::LearnTalent`.
- Suggested fix: none.
- Resolution: none required — verified again 2026-08-01, no behavioural divergence exists;
  recorded closed so the slice status is not held open by an idiom note.

# Acknowledged divergences
- KNOWN: wow_dbc 0.3.0 vanilla `Spell.dbc` is unusable; spell data comes from
  `vanilla.spell_template` (world-core::spells::SpellStore). Confirmed: the dbc
  crate never loads Spell.dbc; cast time / range / duration / radius indices are
  taken from the SQL spell row and resolved through the loaded
  SpellCastTimes/SpellRange/SpellDuration/SpellRadius dbc accessors — lossless
  for the index-based lookups in scope.
- KNOWN: `SkillLineAbility` crate struct is one column short (drops the vanilla
  `req_skill_value`/MinSkillLineRank at physical col 7). Verified against
  `SkillLineAbilityfmt = "niiiixxiiiiixxi"` and the crate's sequential reader:
  the four accessors read the TRUE columns through the shifted crate names
  (`superseded_by`=col7=req_skill_value; `acquire_method`=col8=forward_spellid;
  `trivial_skill_line_rank_high`=col9=learnOnGetSkill; `trivial_skill_line_rank_low`
  =col10=max_value/gray; `character_points[0]`=col11=min_value/yellow). All correct.
- KNOWN: `ChrRaces.startingTaxiMask` is labeled `unknown2` by the crate — it is
  physical column 14, confirmed via `ChrRacesEntryfmt`. `starting_taxi_mask`
  reads it correctly.
- KNOWN: TaxiNodes.MountCreatureID used for flight; ordering horde[0]/alliance[1]
  matches `usize::from(alliance)`.
- KNOWN: SpellRadius.dbc for AoE — `spell_radius` reads col 1 (`Radius`),
  matching `SpellRadiusfmt = "nfxx"`.
- Idiom translations checked and fine: `LookupEntry` -> `Indexable::get`,
  manager singletons -> `Dbc` methods, GUID/key newtypes, `Result` propagation
  on load errors instead of `MANGOS_ASSERT`/`exit(1)`.

# Deferred (tracked)
KNOWN: "Remaining DBC tables load when their consumers arrive." The C++ loads 52
files; the Rust loads 29. The absent tables have no current consumer (YAGNI per
the ledger): AuctionHouse, CharacterFacialHairStyles, CharSections, CinematicCamera,
CinematicSequences, CreatureDisplayInfo(+Extra), CreatureFamily, CreatureModelData,
CreatureSpellData, CreatureType, Emotes, GameObjectArtKit, GameObjectDisplayInfo,
GMSurvey*, GMTicketCategory, ItemBagFamily, ItemClass, ItemSet, LiquidType,
MailTemplate, QuestSort, SoundEntries, SpellFocusObject, SpellShapeshiftForm,
StableSlotPrices, TransportAnimation, WMOAreaTable, WorldMapArea. None are read by
a shipped feature through a dbc accessor (shapeshift/spell-focus/world-safe-locs
come from SQL spell_template / vanilla.world_safe_locs; WorldSafeLocs.dbc is even
commented out in the C++ loader, line 562). Not findings.

# Ledger & tag discrepancies
- The crate doc tag at lib.rs:3 (`upstream: ... DBCStores.cpp (DBCStores,
  LoadDBCStores)`) is accurate.
- Provenance tags spot-checked and correct: `starting_taxi_mask` (col 14),
  `is_hostile` (FactionTemplateEntry::IsHostileTo), `spell_duration_ms`
  (GetSpellDuration), `point_in_area_trigger` (IsPointInAreaTriggerZone),
  `repair_cost` (DurabilityRepair), `auto_granted_skills`/`skill_trained_spells`
  (Player::Update*TrainedSkills/Spells). No wrong-file/wrong-symbol tags found.
- The KNOWN note's claim that the loaded set is "Map, ChrRaces, ChrClasses,
  Faction, FactionTemplate, CharStartOutfit, SkillLine, SkillRaceClassInfo,
  SpellCastTimes, SpellRange, SpellDuration" undercounts reality: the struct also
  resident-loads SkillLineAbility, DurabilityCosts/Quality, AreaTrigger, AreaTable,
  ChatChannels, EmotesText, SpellRadius, SpellItemEnchantment, ItemRandomProperties,
  SkillTiers, Lock, Talent, TalentTab, BankBagSlotPrices, TaxiPathNode, TaxiNodes,
  TaxiPath (29 total). This is the ledger lagging the code, not a code fault — a
  doc-update candidate.

# Out of scope
- Eluna / PlayerBot: the `#ifdef ENABLE_PLAYERBOTS` `EmotesTextSound.dbc` block
  in DBCStores.cpp (lines 86-90, 309-318, 930-935) is a do-NOT-port area.

# Coverage
- C++ derived helpers/accessors in slice: ~20 (GetTalentSpellCost/Pos,
  GetAreaFlagBy*, GetAreaEntryBy*, GetChatChannelsEntryFor, IsPointInAreaTriggerZone,
  GetFactionTeamList, ReputationMgr base/init, repair, skill ranges/tiers/trained,
  spell cast/range/duration/radius, taxi node/path/mount, starting outfit,
  race display/faction, is_hostile, lock ways, enchant effects). All present and
  column-verified, or accounted for under Deferred (no-consumer C++-only helpers
  like GetCreatureModelRace, Map2ZoneCoordinates, WMOAreaTable triple lookup).
- Delegated (wow_dbc): table binary layouts. Verified the read order of
  SkillLineAbility, Talent, ChrRaces, FactionTemplate, Faction, AreaTable,
  AreaTrigger, SpellDuration, SpellItemEnchantment, Lock against DBCfmt.h column
  positions byte-for-byte (no golden-byte test crate involved; the crate is the
  reader and the accessors are the parity-bearing layer, all checked manually).
- Tests run: `cargo nextest run -p dbc --no-run` — compiles clean (0.76s). The
  data-dependent tests are `#[ignore]` (require MANGOS_DATA_DIR with extracted
  .dbc); not run here. world-core --no-run not executed (large; accessors are the
  in-scope artifact and were verified at the call sites by reading).
