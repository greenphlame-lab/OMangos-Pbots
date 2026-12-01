---
area: loot (load-time validation and diagnostics)
slice: LootStore::Verify, LootTemplate::Verify, LootTemplate::LootGroup::Verify, LootStore::CheckLootRefs, LootTemplate::CheckLootRefs, LootTemplate::LootGroup::CheckLootRefs, IsValidReference, LootStore::ReportUnusedIds, LootStore::ReportNotExistedId, LootStore::IsValidItemTemplate, LootStore::LoadAndCheckReferenceNames, LoadLootTemplates_*, CheckLootTemplates_Reference, LootMgr::ExistsRefLootTemplate, Loot::PrintLootList, LootMgr::CheckDropStats
cpp_root: ../mangos-classic
status: FIXED
checked: 2026-08-06
fixed: 2026-08-06
---

# The decision: the runtime ref-depth fuse does NOT supersede the validation family

The question this report was opened to settle is whether `MAX_LOOT_REF_DEPTH`
(`crates/world-core/src/loot.rs`) — the port's runtime bail on a too-deep
`reference_loot_template` chain — makes upstream's load-time loot diagnostics redundant, on the
theory that they are log-only.

**It does not, and the premise is false.** Two members of the family are not log-only: they change
**what ends up in the store**, and no runtime bail can substitute for that.

| Upstream symbol | LootMgr.cpp | Effect |
| --- | --- | --- |
| `LootStore::IsValidItemTemplate` | :310 | **drops the row** — the caller `continue`s (:176-181) |
| `IsValidReference` | :73 | **mutates** — a detected cycle sets `lsi.mincountOrRef = 0` |
| `LootStore::CheckLootRefs` / `LootTemplate(::LootGroup)::CheckLootRefs` | :271 / :2752 / :2573 | non-const; drive the above |
| `LootStore::Verify` / `LootTemplate::Verify` / `LootGroup::Verify` | :65 / :2742 / :2559 | log-only |
| `LootStore::ReportUnusedIds` / `ReportNotExistedId` | :289 / :300 | log-only |
| `LootStore::LoadAndCheckReferenceNames` | :232 | log-only |
| `LootMgr::ExistsRefLootTemplate` | :3342 | read-only predicate, used by `BattleGroundMgr.cpp:512` |
| `Loot::PrintLootList` / `LootMgr::CheckDropStats` | :2304 / :3072 | read-only chat |

A refutation of the dispatching brief, worth recording: the port's `MAX_LOOT_REF_DEPTH` comment
claimed "upstream rejects cycles at load (`LootTemplate::Verify`)". `LootTemplate::Verify` checks
group chances and carries a literal `// TODO: References validity checks` — it has never checked a
reference. Upstream's cycle prevention is `CheckLootRefs` → `IsValidReference`. The comment is
fixed and now carries this decision.

The fuse is **kept** as defence in depth (test seams and any future reload path fill the stores
without the load-time pass, and a map-tick stack overflow is not an acceptable failure mode for a
bad DB row). Removing it would be a divergence from this decision, not a cleanup.

# What was ported

All in `crates/world-core/src/loot.rs` unless noted.

* `is_valid_item_template` — every arm, plus the `maxcount > 255` gate that opens
  `LootStore::LoadLootTable` (:152). Rejected rows never reach the store.
* `verify_templates` + `raw_total_chance` — `LootTemplate::Verify` / `LootGroup::Verify`, run at
  the end of every table load, exactly where `LootStore::LoadLootTable` calls `Verify()`.
* `ReferenceWalk` (`check_store` / `enter_reference` / `walk_from`) + `disarm_rows` —
  `LootStore::CheckLootRefs`, `LootTemplate::CheckLootRefs`, `LootGroup::CheckLootRefs` and
  `IsValidReference`, including the ascending-id "Pathway:" string, the "count a looping ref as
  used anyway" `refSet->erase`, and the abandon-this-template-at-the-first-bad-ref early return.
  The walk holds the reference store immutably and defers the prunes; it consults the deferred set
  exactly where upstream would read the already-zeroed field, so a row disarmed while checking one
  store is no longer a reference when the next store's walk reaches it.
* `report_not_existed_id` / `report_unused_ids` / `sweep_ids` / `partition_ids` —
  `ReportNotExistedId`, `ReportUnusedIds`, and the shape every `LoadLootTemplates_X` shares.
* `LootStore::report_unused_loot_ids` — `LoadLootTables` (LootMgr.h:473): the Creature,
  Pickpocketing, Skinning, Gameobject, Disenchant, Fishing, Mail and Item sweeps, plus
  `LoadAndCheckReferenceNames`. Wired into `run_world` right after `LootStore::load`, mirroring
  World.cpp:1198.
* `LootStore::check_reference_templates` — `CheckLootTemplates_Reference` (:2967), wired into
  `run_world` **after** the battleground templates load, mirroring World.cpp:1395.
* `LootStore::exists_ref_loot_template` — `LootMgr::ExistsRefLootTemplate`; `bg.rs`'s
  `load_battleground_templates` now validates `battleground_template.PlayerSkinReflootId` through
  it and `bg::used_ref_loot_ids` supplies `BattleGroundMgr::GetUsedRefLootIds`.
* `crates/dbc`: `MailTemplate.dbc` is now loaded (`Dbc::mail_templates`) — it is what owns a
  `mail_loot_template` id, so `LoadLootTemplates_Mail`'s sweep needs it.
* `.npc showloot` (`world.rs`) — the `PrintLootList` gaps: the money line, the
  `LANG_ITEM_LIST_CHAT` item link with the item's name, skipping an item with no `item_template`
  row, and no arbitrary 30-item cap.

# What was deliberately not ported, and why

1. **The two `condition_id` gates in `LootStore::LoadLootTable` (:161-172).** Upstream drops a row
   whose `condition_id` is absent from `conditions`, and drops a *reference* row whose condition
   `ConditionEntry::CanBeUsedWithoutPlayer` refuses. The second needs upstream's static
   `ConditionTargets[]` requirement table (Conditions.cpp:54-106); this port's `conditions` module
   has only `satisfied_without_player`, which *evaluates* rather than answering the structural
   question. Porting one of the pair and not the other would be a half-gate, so neither is here.
   Neither would drop a live row: 0 unknown `condition_id`s across the nine tables, and the six
   condition-bearing reference rows (all `gameobject_loot_template` entry 16577) resolve through
   `CONDITION_OR` to `CONDITION_REQ_MAP_OR_WORLDOBJECT`, which `CanBeUsedWithoutPlayer` admits.
   **Open item**: port `ConditionTargets[]` + `can_be_used_without_player`, then both gates.
2. **`.loot fullstats`** — already a documented decision at `gm_readouts.rs`; unchanged. `.loot
   stats` (`gm_loot_stats`) is the whole of upstream's `stats` form and needed nothing.
3. **`LoadLootTemplates_Item`'s missing-id report** is suppressed, as upstream suppresses it: the
   `LogFilter_DbStrictedCheck` filter that gates it ships **enabled** in `mangosd.conf.dist:429`
   ("wdb have wrong data cases, so skip by default"). It would fire on 181 live items. The port has
   no log-filter switch, so the shipped default stands.

# Live-DB measurement — the validation pass drops ZERO rows

Measured 2026-08-06 against `postgres://…/mangos`, schema `vanilla`. Every count below is the
number of rows the named check would remove from that table.

| table | rows | maxcount>255 | bad condition | group≥128 | min==0 | item not in `item_template` | zero-chance ungrouped | low chance | max<min | negative chance on ref | zero chance on ref | dangling ref |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| creature | 151784 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| reference | 32972 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| gameobject | 12547 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| pickpocketing | 6994 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| item | 3966 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| skinning | 2802 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| fishing | 155 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| disenchant | 80 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| mail | 75 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |

**No live loot changes.** Column ranges confirm the same: `groupid` 0–9, `maxcount` 1–200, no
negative `entry`/`item`/`condition_id`, `chanceorquestchance` within ±100.

Reference graph: **0 cycles** (recursive-CTE walk over `reference_loot_template`), and the deepest
`reference → reference` hop is **1**, so `MAX_LOOT_REF_DEPTH = 10` has ~9 levels of headroom.

Sweep results (all log-only):

| sweep | ids the owning table names but no template defines | templates nothing names |
| --- | --- | --- |
| creature | 0 | 0 |
| pickpocketing | 0 | 0 |
| skinning | 0 | 0 |
| gameobject | 0 | 0 |
| disenchant | 0 | 0 |
| item | 181 (suppressed by default, see above) | 0 |
| reference | 0 | **1 — id 1, claimed only by `battleground_template`** |
| `reference_loot_template_names` | 0 empty names, 0 names without an entry, 0 entries without a name | — |

That last row is why `CheckLootTemplates_Reference` must run after the battleground manager, and
why `bg::used_ref_loot_ids` is not decoration: without it the port would report reference id 1 as
useless on every single startup.

# Tests

`crates/world-core/src/loot.rs`:

* `a_well_formed_loot_row_survives_the_load_time_gate` — the positive control (a plain row, a quest
  drop, a reference, and a legal zero-chance grouped row all survive).
* `the_load_time_gate_drops_every_kind_of_bad_loot_row` — all nine rejection arms.
* `a_self_referential_reference_row_is_removed_from_the_store`
* `a_two_step_reference_loop_is_broken_at_the_row_that_closes_it`
* `an_unreferenced_reference_template_is_reported_but_kept`
* `the_reference_a_battleground_claims_is_visible_to_the_battleground_loader`
* `the_loot_id_sweep_splits_missing_ids_from_unused_ones`
* `the_loot_id_sweep_queries_decodes_against_the_live_schema` (`#[ignore]`, collected by
  `just check-db`) — pins the three new runtime queries against the real schema
  (`reference_loot_template_names.entry` is a **`bigint`**), and pins the zero-drop claim by
  comparing each store's loaded row count against `SELECT COUNT(*)` on its table.

# Upstream defects found

Filed in `docs/porting/UPSTREAM_BUGS.md`:

* **U21** — `IsValidReference` "disarms" a looping row with `mincountOrRef = 0`, but `Process`
  then takes its plain-item branch and `LootItem`'s constructor rolls `urand(0, maxcount)`. The row
  becomes a phantom drop of its `item` column instead of being ignored. The port removes the row
  instead, which is what upstream's own comment describes.
* **U22** — `BattleGroundMgr::CreateInitialBattleGrounds` zeroes `playerSkinReflootId` before
  logging it, so the "nonexistent refloot id" message always names id 0.

# Findings

The five findings this report was dispatched on, restored as headings so the ledger rows anchor here.
Each resolution is the ledger's evidence, copied back verbatim.

## F1: No load-time loot-row validation — `IsValidItemTemplate` unported, so a malformed row reaches the roller [severity: major]
- Resolution: `is_valid_item_template` + the `maxcount > 255` gate now run inside `group_rows`; `LootStore::load` reads `item_template` FIRST so the item-existence arm can work. All nine arms tested by `the_load_time_gate_drops_every_kind_of_bad_loot_row`, with `a_well_formed_loot_row_survives_the_load_time_gate` as the positive control.

## F2: Reference cycles are only fused at runtime, never pruned at load — `CheckLootRefs`/`IsValidReference` unported [severity: major]
- Resolution: `ReferenceWalk` (`check_store`/`enter_reference`/`walk_from`) + `disarm_rows`, driven by `LootStore::check_reference_templates`, wired into `run_world` AFTER the battleground templates (upstream World.cpp:1395). Ascending-id Pathway string, the count-a-loop-as-used `refSet->erase`, and the abandon-template-at-first-bad-ref early return all reproduced. Tests: `a_self_referential_reference_row_is_removed_from_the_store`, `a_two_step_reference_loop_is_broken_at_the_row_that_closes_it`, `an_unreferenced_reference_template_is_reported_but_kept`.

## F3: No unused/missing loot-id sweeps — dead loot templates and dangling loot ids are invisible [severity: minor]
- Resolution: `LootStore::report_unused_loot_ids` ports `LoadLootTables`' eight `LoadLootTemplates_X` sweeps plus `LoadAndCheckReferenceNames`, over `partition_ids`/`sweep_ids`/`report_unused_ids`/`report_not_existed_id`; `verify_templates` ports `LootTemplate::Verify`/`LootGroup::Verify`. `MailTemplate.dbc` added to `crates/dbc` because it owns the `mail_loot_template` ids. Tests: `the_loot_id_sweep_splits_missing_ids_from_unused_ones` + the live-schema guard.

## F4: `ExistsRefLootTemplate` and the battleground `PlayerSkinReflootId` validation are absent [severity: minor]
- Resolution: `LootStore::exists_ref_loot_template` added; `bg::load_battleground_templates` now takes the loot store, resets a nonexistent `playerskinreflootid` to 0 with an error line, and `bg::used_ref_loot_ids` feeds `check_reference_templates`. Test: `the_reference_a_battleground_claims_is_visible_to_the_battleground_loader`.

## F5: `.npc showloot` drops the money line, the item names and the no-prototype skip of `PrintLootList` [severity: minor]
- Resolution: The ShowLoot arm now emits `Loot have no money` / `Loot have (N)coppers`, `Loot have no item.`, and one `LANG_ITEM_LIST_CHAT`-shaped line (`%d - |cffffffff|Hitem:%d:0:0:0:0:0:0:0|h[%s]|h|r %s`, mangos_string 512) per item, skipping any entry with no `item_template` row. The port-invented 30-item cap is gone.
