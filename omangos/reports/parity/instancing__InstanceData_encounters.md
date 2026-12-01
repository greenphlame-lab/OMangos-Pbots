---
unit: InstanceData door/encounter hook + completed-encounters mask
area: instancing
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F3 RE-OPENED 2026-08-03 — the REFUTED evidence measured condition type 32 CONDITION_UNUSED_6; type 31 COMPLETED_ENCOUNTER has 2 live rows, and Condition::IsValid for type 31 is unported. Every other finding resolved.)
generated: 2026-06-18
---

# Summary

The InstanceData hook and encounter machinery are a faithful port of CMaNGOS classic
@2137d99. The `SetData`/`GetData` contract, the `instance.data` serialize/restore round-trip
(space-separated decimal, `IN_PROGRESS → NOT_STARTED` clamp on load), the load-before-spawn
ordering (so doors derive their state via `on_object_create`), the kill-creature encounter
credit, the `instance_encounters ⋈ instance_dungeon_encounters` join, and the
`CONDITION_COMPLETED_ENCOUNTER` reader all match the C++ byte-for-byte in the observable
behaviours that matter. The deliberately-omitted cast-spell credit is verified truly inert for
classic — no classic-era row exists at all. No major or critical findings. Three minor latent
divergences (all inert on shipping vanilla data) and two ledger wording nits are noted below.

# Findings

## F1: cast-spell credit omission is inert — but for a stronger reason than the ledger states [severity: minor]
- C++: `src/game/Spells/Spell.cpp:3721` fires `UpdateEncounterState(ENCOUNTER_CREDIT_CAST_SPELL, m_spellInfo->Id)` on every spell finish in a dungeon; loaded in `ObjectMgr.cpp:5329` (`ENCOUNTER_CREDIT_CAST_SPELL` arm).
- Rust: omitted; only `CREDIT_KILL_CREATURE` is ever passed to `update_encounter_state` (`crates/world-core/src/world.rs:29579`). The constant `CREDIT_CAST_SPELL` exists (`crates/world-core/src/encounters.rs:20`) and the loader stores cast rows, but nothing emits a cast credit.
- Difference: none observable. I enumerated all `creditType=1` rows in `sql/base/mangos.sql:2244-2516`: 32 rows, **every** one has a spell id ≥ 58630 (58630, 59046, 61863, 64899…72959) and an encounter id ≥ 296 — pure WotLK/Cataclysm content shipped in the multi-expansion table. There are **zero** classic-era cast-spell rows, and `LoadInstanceEncounters` (`ObjectMgr.cpp:5331`) skips any whose spell isn't in the classic `SpellTemplate`. So the omission cannot affect any classic map's mask. The KNOWN ledger note's "two Naxx encounters" framing understates this: the omission is inert because *no* classic cast row survives loading, not because the two it names go unread.
- Suggested fix: none required. Optionally correct the ledger wording (see Ledger section).
- Resolution: NEVER A DIVERGENCE — and the argument is an equivalence one, not a reachability
  excuse. Re-measured and re-read 2026-08-03.
  The oracle SKIPS these rows itself. `ObjectMgr::LoadInstanceEncounters` (ObjectMgr.cpp:5284) has,
  at :5329-5336: `case ENCOUNTER_CREDIT_CAST_SPELL: if
  (!sSpellTemplate.LookupEntry<SpellEntry>(creditEntry)) { // skip spells that aren't in dbc for now
  continue; }` — and that `continue` sits at the top of the row loop, BEFORE both
  `m_DungeonEncounters.emplace` and `m_DungeonEncountersByMap.emplace`, so a skipped row enters
  neither container.
  The load-bearing link was checked rather than assumed: `sSpellTemplate` is NOT a DBC. SQLStorages.cpp:55
  declares `SQLStorage sSpellTemplate(SpellEntryfmt, "id", "spell_template");` — it is backed by the
  same `spell_template` table the port reads. Measured on the live DB 2026-08-03:
  `select count(*) from vanilla.instance_encounters where credittype=1` -> **32**;
  `select count(*) from vanilla.instance_encounters ie where ie.credittype=1 and exists (select 1
  from vanilla.spell_template st where st.id=ie.creditentry)` -> **0**. (The ledger's version of this
  query joined on `st.entry`, a column that does not exist; corrected to `st.id` the answer is
  unchanged. It is not an artifact of the typo either — the 15 distinct cast creditEntries are
  58630..72959 while `max(id)` in spell_template is 33392.)
  So upstream loads 0 of 32 cast-credit rows on this dataset, and the port emits no cast credit at
  all (`CREDIT_CAST_SPELL` appears in crates/world-core/src/encounters.rs:20 as a constant and in
  one unit-test assertion, with no emitter). Behaviourally identical here, and identical for any
  dataset whose credit spell is absent from `spell_template`.
  RESIDUAL, recorded rather than folded in: the Rust loader does not replicate the skip, so those 32
  rows DO land in `EncounterStore::credits` under key `(1, spellid)`. Inert only because nothing
  emits credit type 1 — if a cast emitter is ever ported, the loader-side spell-existence filter
  must be ported with it or the two diverge immediately.

## F2: UpdateEncounterState ORs all matching encounters; C++ returns after the first [severity: minor]
- C++: `MapPersistentStateMgr.cpp:303-334` iterates the `creditEntry` bounds and `return`s on the first row whose `creditType` and `mapId` match — at most one encounter bit set per credit event.
- Rust: `crates/world-core/src/encounters.rs:94-102` `completed_bits` folds **all** matching encounters' bits (`fold(0, |mask, enc| mask | (1 << enc.index))`).
- Difference: only observable if one `(creditType, creditEntry)` mapped to two encounters on the same map. Vanilla creditEntries are distinct boss creatures (one encounter each), so the sets are singletons and the results are identical. Latent divergence on hypothetical duplicate rows only.
- Suggested fix: none required for vanilla; if defensiveness is wanted, the fold could stop at the first hit to mirror C++ exactly.
- Resolution: NEVER A DIVERGENCE — the fold is equivalent to the C++ early return. Re-measured
  2026-08-03, and the finding's own stated REASON is wrong even though its conclusion is right.
  Upstream really does stop at the first match: `DungeonPersistentState::UpdateEncounterState`
  (MapPersistentStateMgr.cpp:303-333) ORs `1 << dbcEntry->encounterIndex` inside
  `if (iter->second.creditType == type && dbcEntry->mapId == GetMapId())` and ends that block with a
  bare `return;` at :331, so at most one row is ever processed. The port folds instead —
  crates/world-core/src/encounters.rs:94-102 `completed_bits`, consumed by
  crates/world-core/src/world/instance.rs:42-52.
  THE FINDING'S PREMISE IS FALSE: it asserts "vanilla creditEntries are distinct boss creatures (one
  encounter each), so the sets are singletons". They are not. The duplicate query returns **15**
  same-map pairs — 10184 on map 249 (Onyxia) and 15928/15931/15932/15936/15952/15953/15954/15956/
  15989/15990/16011/16028/16060/16061 on map 533 (Naxxramas), both shipping classic content — so the
  fold-vs-return difference is exercised on every boss kill in those two instances, not left
  unexercised.
  It is still equivalent, and ALL 15 pairs were checked, not a sample:
  `group by ie.creditentry, de.mapid having count(distinct de.encounterindex) > 1` returns **zero
  rows**, and grouping by creditEntry alone gives maps=1 and idxs=1 for every one of the 30 rows.
  Every duplicate is a pure difficulty 0/1 pair sharing one `encounterindex` (e.g. 15931 -> de.id 696
  difficulty 0 and 697 difficulty 1, both encounterindex 10), so `mask | (1 << idx)` folded over both
  yields exactly the single bit C++ returns after its first match. Key shapes line up too: a C++
  multimap on `creditEntry` with creditType/mapId filtered inside the loop, a Rust
  `HashMap<(u8,u32), Vec<Encounter>>` with `map_id` filtered in the fold. No code change.
  RESIDUAL found while reading the oracle, NOT part of this finding and not closed by it: the same
  C++ loop body also does `map->GetVariableManager().SetVariable(dbcEntry->CompleteWorldStateID,
  true)` else `SetEncounterVariable(dbcEntry->Id, true)` (MapPersistentStateMgr.cpp:316-320).
  `grep -rn SetEncounterVariable crates/` returns nothing — the port sets and persists the mask but
  never touches the variable manager. Flagged for a maintainer as a separate unported side effect.

## F3: COMPLETED_ENCOUNTER map-guards value2; C++ only map-guards value1 [severity: minor]
- C++: `Conditions.cpp:406-411` checks `dbcEntry1->mapId == map->GetId()` for value1 only, then returns `mask & ((1<<idx1) | (1<<idx2))`; value2's encounter is **not** map-checked.
- Rust: `crates/world-core/src/world.rs:41400-41408` (`completed_encounter`) runs **both** ids through `bit_for_id`, which filters by `self.map_id` (`encounters.rs:108-113`), so a value2 on another map contributes 0.
- Difference: only observable if a condition row paired a value2 encounter that lives on a different map than value1 (an authoring error). C++ would OR its bit in (potential false-positive); Rust drops it. Inert for correct vanilla data where both ids share the map. Rust is also strictly safer here — C++ dereferences `dbcEntry1->mapId` without a null check (`Conditions.cpp:406`) and would crash on an invalid value1, whereas `bit_for_id` returns `None`.
- Suggested fix: none; the Rust behaviour is the safer superset.
- Status 2026-08-03: **ESCALATED — NOT resolved; do not close.** The ledger row's evidence measures
  the WRONG CONSTANT, so the refutation as written is invalid, and the correct argument is a
  different one that the report never makes.
  The cited measurement is `select count(*) from vanilla.conditions where type=32` -> 0. But
  Conditions.h:69-70 is `CONDITION_COMPLETED_ENCOUNTER = 31,` / `CONDITION_UNUSED_6 = 32,` — type 32
  is CONDITION_UNUSED_6. The port agrees the type is 31
  (crates/world-core/src/conditions.rs:366, `31 => (ctx.completed_encounter)(value1, value2)`).
  Re-measured on the live DB 2026-08-03, the real reachability is the OPPOSITE of what the report
  says: `select * from vanilla.conditions where type=31` returns **2 rows** — 717 (value1 715) and
  718 (value1 716), both AQ40 (map 531, encounter indices 6 and 7, kill-credit creatures 15275 and
  15517) — and they are live: `gossip_menu.condition_id in (717,718)` -> 1 and
  `gossip_menu_option.condition_id in (717,718)` -> 2.
  The conclusion may well be salvageable, but via evidence nobody has written down yet: upstream
  REJECTS the row at load time. Conditions.cpp:926-930 — `if (dbcEntry2 && dbcEntry1->mapId !=
  dbcEntry2->mapId) { sLog.outErrorDb("... has different mapIds for both encounters, skipping.");
  return false; }` — so the cross-map value2 the finding worries about can never be evaluated at
  runtime upstream. For any row upstream does accept (mapId1 == mapId2) both branches agree: on
  mapId1 the C++ ORs both bits and the port's `bit_for_id` passes both; off mapId1 the C++ returns
  false at Conditions.cpp:406-411 and the port yields 0 for both. The `value2 = 0` edge is equivalent
  too (`LookupEntry(0)` -> nullptr vs the port's `.filter(|&id| id != 0)`), and
  `select count(*) from vanilla.instance_dungeon_encounters where id=0` -> 0.
  WHY THIS IS STILL OPEN RATHER THAN CLOSED: (1) the recorded evidence is invalid and must be
  replaced before anything is retired on it; (2) the report's characterisation of the C++ ("C++ would
  OR its bit in (potential false-positive); the Rust behaviour is the safer superset") is factually
  wrong — upstream never reaches that point; (3) the actual latent divergence is the OPPOSITE one and
  is unrecorded: there is no port of `Condition::IsValid` for type 31 at all (no `fn is_valid` /
  `fn validate` in crates/world-core/src/conditions.rs). For a mis-authored row upstream drops the
  whole condition at load, so the referencing gossip entry behaves as if the condition were absent,
  whereas the port loads it and evaluates value1 alone. That is a different failure mode, not a
  superset. Unexercised today (both live rows have value2 = 0), so latent — but it belongs in the
  ledger in place of what is currently written there.
  One further cross-check while verifying: `bit_for_id` is built from the JOIN rather than the full
  encounter table, and 340 of 612 `instance_dungeon_encounters` rows have no `instance_encounters`
  row, so they are absent from the port's `by_id` while upstream's `sDungeonEncounterStore`
  (SQLStorages.cpp:57, also backed by `instance_dungeon_encounters`) has all 612. Filtering those 340
  orphans to the classic map list returns zero rows, so no classic encounter id is missing today.
- Resolution: fixed — and both halves of the earlier confusion are now settled with evidence.
- The REFUTED verdict this finding carried was reached by measuring `conditions type = 32`, which is
  `CONDITION_UNUSED_6`. Re-measured: type 32 → **0 rows**; type **31** `CONDITION_COMPLETED_ENCOUNTER`
  → exactly 2, `(717, 715, 0, 0)` and `(718, 716, 0, 0)`, both AQ40
  (`instance_dungeon_encounters` 715 → map 531 idx 6, 716 → 531 idx 7), referenced by 1 `gossip_menu`
  and 2 `gossip_menu_option` rows.
- The salvage argument recorded during the audit is **verified true**: `Conditions.cpp:926-930` rejects
  a cross-map pair at load, so the runtime case the original text worried about is unreachable
  upstream. And the real divergence is **confirmed**: there was no `Condition::IsValid` in the port at
  all, so a mis-authored row is dropped entirely upstream but loaded and half-evaluated here.
- Ported the type-31 validation into `ConditionStore::load` — all three rejections (unknown `value1`,
  non-zero unknown `value2`, differing map ids) over a runtime `sqlx::query_as` against
  `instance_dungeon_encounters` (612 rows; `sDungeonEncounterStore` is the whole table, not
  `EncounterStore`'s credit join). A rejected row is dropped so `satisfied()` fails closed, identical
  to upstream's `EraseEntry` plus `IsConditionSatisfied`'s `return false`. No `.sqlx` entry needed.
- Inert today — both live rows validate, verified. RED (the arm deleted):
  `completed_encounter_rows_upstream_rejects_are_dropped` and
  `only_completed_encounter_rows_are_validated`.

# Ledger & tag discrepancies

- KNOWN note says the cast-spell credit's "only vanilla rows are two Naxx encounters no
  condition reads." Per F1 this is inaccurate: there are **no** classic cast-spell rows that
  survive loading (all 32 `creditType=1` rows are WotLK+ spell ids). The conclusion (omission
  is inert) is correct and in fact stronger. Recommend rewording the ledger to "no classic
  `instance_encounters` row uses cast-spell credit."
- KNOWN/migration 0046 comment lists Onyxia among the "saved raids" that persist their slot.
  Upstream `instance_onyxias_lair.cpp` (the whole file, no `Save()`/`Load()` override; SetData
  ends with the comment "Currently no reason to save anything") does **not** persist Onyxia's
  single encounter slot. If the Rust Onyxia script returns `Some(..)` from `persisted_state`
  it persists state the C++ does not — harmless (a downed Onyxia staying downed across a
  restart is arguably more correct), but a deviation from the named upstream. Verify the Rust
  Onyxia `persisted_state` against the intent; if intentional, note the deliberate divergence
  in the ledger. (Not re-audited here — outside the base-class slice; flagged for follow-up.)
- Provenance tags checked: `encounters.rs` header tags point at the right symbols
  (`LoadInstanceEncounters`, `UpdateEncounterState`); `scripts.rs:269-278` `EncounterState`
  enum values NOT_STARTED=0/IN_PROGRESS=1/FAIL=2/DONE=3/SPECIAL=4 match the ScriptDevAI
  `sc_instance.h` enum order used by `instance_blackwing_lair.cpp` (DONE compared as the
  "open door" state). `CREDIT_KILL_CREATURE=0`/`CREDIT_CAST_SPELL=1` match
  `SharedDefines.h:1911-1912`. All constants opened and value-verified.

# Constants verified (opened upstream, compared values)

- `EncounterCreditType`: KILL=0, CAST_SPELL=1 — `SharedDefines.h:1909-1912` ✓ (`encounters.rs:18,20`).
- `EncounterState`: NOT_STARTED/IN_PROGRESS/FAIL/DONE/SPECIAL = 0/1/2/3/4 — ScriptDevAI enum ✓ (`scripts.rs:270-278`).
- Mask bit = `1 << encounterIndex` (C++ `MapPersistentStateMgr.cpp:313`, `Conditions.cpp:411`) ✓ (`encounters.rs:100,112`).
- Save format: istringstream `>>` whitespace tokens (C++ `blackwing_lair.cpp` Load) ✓ vs `split_whitespace` (`scripts.rs:662`); encode is space-joined decimal (`scripts.rs:645-653`).
- IN_PROGRESS→NOT_STARTED load clamp (C++ `blackwing_lair.cpp` Load loop) ✓ (`scripts.rs:663-666`).
- DB columns: `instance.data` (`InstanceData::SaveToDB`, `InstanceData.cpp:36`) ✓ migration 0046; `instance.encountersMask` (`UpdateEncounterState`, `MapPersistentStateMgr.cpp:323`) ✓ migration 0047.
- Join key: `instance_encounters.entry → DungeonEncounter.dbc.Id` (`ObjectMgr.cpp:5307`) ✓ Rust `ide.id = ie.entry` (`encounters.rs:59`); reads `mapId`/`encounterIndex` (`DBCStructure.h:300-309`) ✓ `mapid`/`encounterindex`.
- Kill credit on any dungeon creature death, by entry (C++ `Unit.cpp:1423-1434`) ✓ Rust on creature death (`world.rs:29579`); `completed_bits` returning 0 off-table makes the unconditional open-world call inert.
- Save-on-SetData timing (`InstanceData::SaveToDB` after SetData) ✓ `map_script_set_data` → `persist_instance_data` (`world.rs:41349`).
- Load-before-spawn timing (`InstanceData::Load` at map create, ahead of grid) ✓ `restore_state` at `world.rs:12313` precedes `load_creatures`/`load_gameobjects` (`world.rs:12324-12325`).
- Door derives from restored slot via `on_object_create` (C++ `blackwing_lair.cpp:114-127` `== DONE → GO_STATE_ACTIVE`) ✓ Rust `on_object_create` `slot(TYPE_X) == ENCOUNTER_DONE` (`crates/content/src/eastern_kingdoms/blackwing_lair.rs:1686`).
- restore_state slice-safe on a short DB string (`.zip(slots)`, `blackwing_lair.rs:1806-1810`) mirrors istringstream leaving unread slots at Initialize default ✓.

# Acknowledged divergences (idiom, behaviour-preserving)

- Manager singleton `DungeonPersistentState`/`InstanceData` → owned `MapTask` state + `MapScript`
  trait with queued `MapEffect`s instead of inline `DoUseDoorOrButton` (MAPPING idiom). The door
  is still derived from the slot; behaviour preserved.
- DBC `DungeonEncounter.dbc` → server-side `vanilla.instance_dungeon_encounters` table, a 1:1
  column transpile of `DungeonEncounterEntry` (schema `0001_initial_schema.sql:1274-1300`).
  Documented architecture translation; join keys and read fields verified equal.
- Mask stored as `i32` via `from_ne_bytes`/`unsigned_abs` (`entities.rs:1000`,`984`) — round-trips
  for all vanilla indices (max well under 31); GUID/ObjectGuid and Result-propagation idioms applied.
- The C++ `LoadInstanceEncounters` validity checks (creature/spell exists) are not replicated in
  the Rust loader; on the controlled server dataset an unvalidated credit row simply never fires
  (no actor of that entry). No observable difference.

# Untestable

- No golden/byte test applies (no wire layout in this slice). The unit tests in
  `encounters.rs:116-158` pin `completed_bits` and `bit_for_id` map-gating and bit math; the
  `instance.data` encode/decode + IN_PROGRESS clamp is exercised through the per-raid script
  restore paths. End-to-end "boss death persists across restart" is harness-verified per the
  Instancing ledger, not re-run here.
- Onyxia's `persisted_state` claim (ledger lists it as saved; upstream does not persist its
  slot) was not re-audited — it lives in the per-raid script, outside this base-class slice.
