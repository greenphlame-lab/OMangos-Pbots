---
area: quests
slice: QuestHandler.cpp (accept/complete/choose-reward/status-query) + Player.cpp quest methods (CanTakeQuest, CanCompleteQuest, RewardQuest, AddQuest, GiveQuestSourceItem, kill/item credit) + QuestDef
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-08-02
---

# Summary
The solo quest loop is a faithful, idiomatic port: accept/complete/request-reward/choose-reward,
kill+GO-use+item credit with the correct quest-log wire layout (base 198 = 188 UNIT_END + 0x0A,
6-bit packed counters, state byte at bit 24), the XP taper, repeatable/timed/exploration/reputation,
and the reward-spell caster selection all match the C++ oracle. All wire/field constants verified
against the upstream headers (DIALOG_STATUS_*, PLAYER_QUEST_LOG_1_1, the offsets) — none mismatched.
The findings are one genuine objective-credit bug (cast objectives, `ReqSpellCast`, are not modelled,
so a kill wrongly satisfies a cast objective sharing the same creature entry), one XP edge case
(quest_level == 0), and a handful of cosmetic dialog-icon differences. Money-gating, red-quest CHAT
status, and quest chains beyond PrevQuestId remain DEFERRED per KNOWN.

# Findings

## F1: Cast objectives (`ReqSpellCast`) not modelled — kills wrongly credit them [severity: major]
- C++: Player.cpp:13676 `KilledMonsterCredit` skips any objective where `qInfo->ReqSpell[j] != 0`
  (line 13702: "skip Cast at creature objective"); the cast path is `Player::CastedCreatureOrGO`
  (Player.cpp:13729), and `ReqSpell` is loaded from the DB column `ReqSpellCast1..4`
  (QuestDef.cpp:83 `ReqSpell[i] = questRecord[62+i]`, ObjectMgr.cpp:4251).
- Rust: `crates/world-core/src/quests.rs` `QuestTemplate` has no `req_spell`/`reqspellcast` field
  (the load query at quests.rs:259 never selects `reqspellcast1..4`, though the columns exist in
  `crates/db/migrations/vanilla/0001_initial_schema.sql`), and `world.rs:24858 quest_credit`
  matches objectives purely on `req_creature_or_go == entry` with no `ReqSpell != 0` skip.
  There is no `CastedCreatureOrGO` equivalent.
- Difference: for any quest with a "cast spell X on creature Y" objective (Y has
  `ReqCreatureOrGOId > 0` AND `ReqSpellCast != 0`), simply killing Y advances/completes the
  objective in the Rust port, whereas upstream a kill is ignored and only the spell cast credits it.
  Concrete class: quests using effect SPELL_EFFECT_QUEST_COMPLETE / use-item-on-mob objectives.
- Resolution: done as suggested (2026-06-14), re-verified 2026-08-02; the fuller write-up is the
  `## Resolution (F1)` section below. `QuestTemplate::req_spell: [u32; QUEST_OBJECTIVES_COUNT]`
  (`crates/world-core/src/quests.rs:158`) is loaded from `reqspellcast1..4` (`quests.rs:527`), and
  the credit loop matches on it: `let req_spell = template.req_spell.get(objective).copied()
  .unwrap_or(0); ... if required_entry == entry && req_spell == cast_spell && ...`
  (`crates/world-core/src/world.rs:53550-53556`). Because `cast_spell` is `0` for a kill, one
  comparison covers both reference rules at once — `KilledMonsterCredit` skipping objectives with a
  non-zero `ReqSpell`, and `CastedCreatureOrGO` crediting only the matching one — so a kill can no
  longer advance a cast objective. The cast side is fed from the spell-strike path
  (`world.rs:26393`).
- Suggested fix: load `reqspellcast1..4` into `QuestTemplate.req_spell`, skip those objectives in
  `quest_credit` (kill path), and add a cast-credit path mirroring `CastedCreatureOrGO`.

## F2: `xp_value` grants XP for quest_level == 0 where C++ grants 0 [severity: minor]
- C++: QuestDef.cpp:171 `Quest::XPValue` only sets `fullxp` when `qLevel` falls in a band
  (`>=65`, `==64`..`==61`, or `qLevel > 0 && qLevel <= 60`); for `qLevel == 0` `fullxp` stays 0 and
  the function returns `ceilf(0) == 0`.
- Rust: quests.rs:181 `match q_level { 1..=60 => base/0.6, 61.., _ => base/6.0 }` routes
  `q_level == 0` into the `_` arm (`base / 6.0`), returning nonzero XP.
- Difference: a quest with `questlevel == 0` and `rewmoneymaxlevel > 0` pays XP in Rust but none
  upstream. `questlevel == 0` is uncommon but present in the data.
- Suggested fix: add an explicit `0 => return 0` arm (or guard `q_level == 0 => 0.0`).
- Resolution: done exactly as suggested, the first spelling (2026-06-14), re-verified 2026-08-02.
  `QuestTemplate::xp_value`'s band match opens with
  `// upstream: Quest::XPValue leaves fullxp 0 for questlevel 0 (no band matched).`
  `0 => return 0,` (`crates/world-core/src/quests.rs:277-279`), ahead of the `1..=60 => base / 0.6`
  arm — so a scaled (questlevel 0) quest pays no XP, matching the reference leaving `fullxp` at 0
  when no band matches.

## F3: dialog icon for repeatable turn-ins is REWARD2 instead of REWARD_REP [severity: minor]
- C++: QuestHandler.cpp:677-681 — for a completed-but-unrewarded turn-in, the icon is
  `IsRepeatable() && GetQuestMethod() != 2 ? DIALOG_STATUS_REWARD_REP (4) : DIALOG_STATUS_REWARD2 (7)`;
  auto-complete available quests on the involved branch get `REWARD_REP`/`AVAILABLE`.
- Rust: world.rs:21994 maps `COMPLETE -> dialog::REWARD2` unconditionally and the involved-branch
  auto-complete arm only yields `AVAILABLE`, never `REWARD_REP`.
- Difference: repeatable turn-ins show a yellow `?` instead of the blue repeatable `?`. Purely the
  floating minimap/over-head icon; the turn-in itself works.
- Suggested fix: when `quest.is_repeatable() && quest.method != 2`, emit `dialog::REWARD_REP`.
- Resolution: done exactly as suggested, predicate included (2026-06-14), re-verified 2026-08-02.
  The dialog-status loop's COMPLETE arm is now
  `if quest.is_repeatable() && quest.method != 2 { quests::dialog::REWARD_REP } else {
  quests::dialog::REWARD2 }` (`crates/world-core/src/world.rs:46468-46474`), porting the
  `IsRepeatable() && method != 2` ternary. `dialog::REWARD_REP` is `4`
  (`crates/world-core/src/quests.rs:56`) — the number, not a name.

## F4: kill credit ignores the raid-group restriction [severity: minor]
- C++: Player.cpp:13691 gates kill credit with `(!GetGroup() || !GetGroup()->IsRaidGroup() ||
  qInfo->IsAllowedInRaid())` — non-raid-allowed quests get no credit while in a raid group.
- Rust: world.rs:24858 `quest_credit` applies no raid gate; `quest_kill_credit` shares to all near
  groupmates regardless of raid status.
- Difference: a player in a raid group earns credit for a non-`IsAllowedInRaid` quest where upstream
  would deny it. Edge case (raid + a normal quest in the log).
- Suggested fix: thread the raid-group flag + `qInfo` IsAllowedInRaid bit into the credit gate.
- Resolution: done, wrong the first time, and right now — re-verified 2026-08-02. The 2026-06-14
  pass threaded the plumbing but read the WRONG COLUMN (`questflags & 0x40`); that is the
  `## F4 (reopened)` section below, and the re-fix is the `### Resolution: FIXED 2026-08-01` note
  under it. Live code: `QuestTemplate::is_allowed_in_raid_cfg(ignore_raid)`
  (`crates/world-core/src/quests.rs:211-216`) is
  `if self.quest_type == QUEST_TYPE_RAID { return true; } ignore_raid` — the `quest_template.type`
  column, with its doc comment stating outright that `questflags & 0x40` (`QUEST_FLAGS_RAID`) is
  deliberately NOT consulted because "it is a different column that the reference never reads".
  The gate has exactly one spelling, `quest_raid_credit_admitted(in_raid, template, ignore_raid)`
  (`crates/world-core/src/world.rs:65246-65252`) = `!in_raid || template
  .is_allowed_in_raid_cfg(ignore_raid)`, called at `world.rs:53534`, with the config read into a
  local at `world.rs:53519` above the map borrow. Pinned by
  `world::tests::the_raid_credit_gate_reads_the_ignore_raid_config` (`world.rs:65644`) and
  `quests::tests` at `quests.rs:1011-1027`.

## F5: a quest turn-in packet decodes misaligned in the typed model [severity: major]
- C++: `PlayerMenu::SendQuestGiverOfferReward` / `SendQuestGiverQuestComplete`
  (src/game/Entities/GossipDef.cpp) write the reward panel and completion frames.
- Rust: the server side sends via `MapState::send_offer_reward`
  (crates/world-core/src/world.rs, `SMSG_QUESTGIVER_OFFER_REWARD`). The defect shows on the READ
  side: `wow_world_messages-0.3.0/src/util/functions/base.rs:63` panics with
  `invalid integer for bool: 1684105299` — 0x64617453, ASCII "Stad" — a string body being read
  where a bool is expected, i.e. the typed model's field order or widths do not match the frame.
- Difference: the frame the server emits cannot be decoded by the gtker model. Either the server's
  layout is wrong or the model is; this project has a documented history of the latter, which is
  why `crates/wire` exists with hand-written encoders.
- Reachability: every quest turn-in that reaches the reward panel.
- Suggested fix: byte-verify the emitted frame against the C++ oracle, then hand-assemble whichever
  side is wrong in `crates/wire` with a golden byte test. Do NOT "fix" it by changing the server to
  suit the model without checking the oracle first.
- Provenance: found when the no-item turn-in fix (commit 7318ddbe) made the reward panel reachable
  for `e2e::deathknell_turn_in_quest_completes`. That test previously failed earlier, waiting for an
  offer that was never sent, so this decode never ran. It is the sole remaining in-scope e2e failure.
- Resolution: FIXED — but the STATED CAUSE was refuted, for the second independent time. There is no
  wire misalignment: `SMSG_QUESTGIVER_QUEST_COMPLETE`'s typed model declares
  `quest_id, unknown, experience_reward, money_reward, amount_of_item_rewards, QuestItemReward[]`,
  field-for-field with `Player.cpp:13984-14005`. The original decode panic was a third-party reader
  bug on a DIFFERENT opcode — gtker's `CSTRING_LARGEST_ALLOWED = 256` meeting quest 364's 401-byte
  `details` in `SMSG_QUESTGIVER_QUEST_DETAILS` — plus a duplicate frame the test itself queued; both
  were fixed test-side in `a27ae5c2` and `fc3ea7d2`. This finding's own C++ citation is also wrong:
  the symbol is `Player::SendQuestReward` (`Player.cpp:13979`), not anything in `GossipDef.cpp`.
  What WAS real, byte-verified against that symbol: the packet sent `unknown: 0` where upstream sends
  `uint32(0x03)` (checked by number at `Player.cpp:13985`) — affecting all 4,245 quests. Fixed in
  `quest_reward_message`, pinned by a golden-body test plus `the_toast_carries_the_reference_constant_word`.
  Both seen RED first.

# Acknowledged divergences
- Manager/singleton -> service idiom: `sObjectMgr.GetQuestTemplate` -> `QuestStore::get`; the four
  relation maps owned read-only by `QuestStore`. PARITY.
- Internal special flags (`QUEST_SPECIAL_FLAG_DELIVER/KILL_OR_CAST/SPEAKTO`) are computed at C++
  load and not DB-stored; the Rust port replaces them with `QuestTemplate::has_objectives()` and
  direct `req_*` inspection — behavior-preserving idiom. PARITY.
- Quest-log wire: 6-bit packed counters + state byte at bit 24, base 198, 3-field stride — verified
  against UpdateFields.h (UNIT_END 188) and Player.h SetQuestSlot*. PARITY.
- `xp_value` taper math (divisors per band, 0.8/0.6/0.4/0.2/0.1 factors, ceil): matches
  `Quest::XPValue` exactly apart from F2. PARITY.
- Reward-spell caster selection (giver casts when effect is LEARN_SPELL/CREATE_ITEM or target is
  TARGET_UNIT/TARGET_UNIT_FRIEND, else self-cast; rewSpellCast wins over rewSpell): matches
  RewardQuest tail (Player.cpp:12823). PARITY.
- DIALOG_STATUS_* numeric values (NONE 0 .. REWARD2 7) match QuestDef.h. No constant mismatch.

# Deferred (tracked)
Per the KNOWN notes (UPSTREAM_SYNC.md "Quests (2026-06-10)" lines 142-149 + "XP/quest completeness
(M4.h, 2026-06-11)" lines 1757-1772):
- Required-money turn-ins charged but not gated at completion — `quest_completion_update`
  (world.rs:24996) omits the `GetRewOrReqMoney() < 0` money check from `CanCompleteQuest`
  (Player.cpp:12434). Listed Missing in KNOWN. DEFERRED.
- `SatisfyQuestLevel` red-quest CHAT status — the high-level `DIALOG_STATUS_CHAT` arm
  (QuestHandler.cpp:713) is absent (Rust giver-branch else -> NONE). Listed Missing. DEFERRED.
- Quest chains beyond `PrevQuestId`: `SatisfyQuestExclusiveGroup`, `SatisfyQuestNextChain`,
  `SatisfyQuestPrevChain`, `SatisfyQuestPreviousQuest`'s exclusive-group logic, breadcrumb quests —
  none ported (`quests::can_take` checks only `prev_quest > 0` in completed set). Listed Missing
  ("quest chains beyond PrevQuestId"). DEFERRED.
- Kill reputation, spillover, at-war flags — Missing in M4.h note. DEFERRED.

# Ledger & tag discrepancies
- The "Quests (2026-06-10)" note still lists reward spells / repeatable / timed / exploration /
  reputation as **Missing**, but the later "XP/quest completeness (M4.h, 2026-06-11)" note records
  them as implemented (and the code confirms it). The 06-10 Missing list is stale and should be
  reconciled with the M4.h note so a future porter does not re-port what exists.
- `ReqSpellCast` columns exist in the schema (0001_initial_schema.sql) but neither the M4.a/M4.h
  notes nor the load query mention them. F1 is therefore an **untracked gap**, not a KNOWN deferral.
- Talk-to (`SPEAKTO`/`TalkedToCreature`, Player.cpp:13802) has no generic gossip-driven credit path;
  it is reachable only via native scripts calling `kill_credit` (M5 talk-credit pattern). Generic
  data-only talk-to objectives would not credit. Not called out in KNOWN; minor untracked gap.

# Out of scope
- Eluna hooks (`OnQuestAccept`/`OnQuestReward`/`OnQuestAbandon`, guarded by BUILD_ELUNA) and the
  PlayerBot accept paths in QuestHandler.cpp — "Do NOT port" (LuaEngine reimagined as WASM; bots
  external). Not findings.
- Party quest push (`HandlePushQuestToParty`, `SendQuestConfirmAccept`, divider-guid sharing) is a
  groups-subsystem concern, outside this slice's solo-loop scope.

# Coverage
- C++ symbols in slice: HandleQuestgiverAcceptQuest, HandleQuestgiverChooseReward,
  HandleQuestgiverCompleteQuest, HandleQuestgiverRequestReward, HandleQuestgiverStatusQuery,
  HandleQuestgiverQueryQuest, HandleQuestQuery, getDialogStatus, CanTakeQuest, CanAddQuest,
  CanCompleteQuest, CanRewardQuest(x2), AddQuest, CompleteQuest, RewardQuest, AdjustQuestReqItemCount,
  AreaExploredOrEventHappens, ItemAddedQuestCheck, KilledMonster, KilledMonsterCredit,
  CastedCreatureOrGO, GiveQuestSourceItemIfNeed, the SatisfyQuest* family, Quest::XPValue (~26).
  Mapped via tags / verified: ~24. Missing/divergent: CastedCreatureOrGO (F1), exclusive-group +
  chain SatisfyQuest* (DEFERRED), TalkedToCreature (script-only).
- Delegated (wow_srp/gtker): SMSG_QUESTGIVER_QUEST_DETAILS, SMSG_QUESTGIVER_OFFER_REWARD,
  SMSG_QUESTGIVER_REQUEST_ITEMS, SMSG_QUESTGIVER_QUEST_COMPLETE, SMSG_QUESTUPDATE_* via
  wow_world_messages; quest-details + quest-log fields hand-serialized on the raw lane (the typed
  crate's reward record drops display_id — KNOWN/quests.rs:562). No golden test exists for the
  hand-serialized quest-details body or the log-slot packing; the two unit tests cover xp_value and
  log_slot_fields packing only.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib quests::` -> 2 passed, 0 failed.

## Fix history (first pass, 2026-06-14)
HISTORICAL — the three notes below were re-verified against today's tree on 2026-08-02 and moved
into each finding's own `- Resolution:` bullet with current `file:line`. **F5 is still open** and
deliberately carries no bullet: its ledger row reads OPEN and its `- Suggested fix:` (byte-verify
the turn-in frame against the oracle, then hand-assemble it in `crates/wire`) is unperformed. Note
too that the third note's "all QuestHandler findings resolved" was already falsified once — F4's
predicate read the wrong column, as the re-audit below records.

FIXED in commit (this) 2026-06-14: F2 — questlevel 0 now pays 0 XP; F3 — repeatable turn-ins show REWARD_REP. DEFERRED: F1 (ReqSpellCast objectives — needs req_spell load + skip-on-kill AND a cast-credit path, a coupled feature), F4 (raid-group kill-credit gate — needs is_raid threaded to the map task).

## Resolution (F1)
FIXED (this commit) 2026-06-14: QuestTemplate.req_spell loaded from reqspellcast1..4; quest_credit gained a cast_spell arg — a kill (0) credits only req_spell==0 objectives, a cast credits only the matching req_spell. execute_cast now credits cast objectives when a player's spell strikes a creature (CastedCreatureOrGO). F4 (raid gate) handled separately.

## Resolution (F4)
FIXED 2026-06-14: `Quest::is_allowed_in_raid()` added (`QUEST_FLAGS_RAID = 0x40`). The map task now mirrors the group's raid status via `GroupLootCfg::is_raid` (threaded through `MapCommand::SetGroupRoster` / `fan_group_rosters`, set from `group.kind == GroupKind::Raid`); `group_is_raid(player)` reads it. `quest_credit` gained an `in_raid` arg that skips any quest where `in_raid && !is_allowed_in_raid()`, matching `KilledMonsterCredit`'s `!IsRaidGroup() || IsAllowedInRaid()` gate. Kill credit (`quest_kill_credit`, script `kill_credit`) passes `group_is_raid`; cast/GO/dbscript credit pass `false` (upstream `CastedCreatureOrGO` has no raid gate). Test: `quests::tests::raid_flag_gates_in_raid_credit`. **F4 closed — all QuestHandler findings resolved.**

---

# Re-audit 2026-08-01 — F4 REOPENED and re-fixed (wrong column)

status: FIXED

## F4 (reopened): the raid gate read the WRONG COLUMN [severity: critical]

The 2026-06-14 "fix" wired the plumbing correctly but the predicate read the wrong
`quest_template` column. `is_allowed_in_raid()` returned `flags & 0x40 != 0`
(`questflags`, i.e. `QUEST_FLAGS_RAID`). The oracle reads the `type` column instead:

```
// classic/src/game/Quests/QuestDef.cpp:219-225
bool Quest::IsAllowedInRaid() const
{
    if (Type == QUEST_TYPE_RAID)          // QuestDef.h:121  QUEST_TYPE_RAID = 62
        return true;
    return sWorld.getConfig(CONFIG_BOOL_QUEST_IGNORE_RAID);   // "Quests.IgnoreRaid"
}
```

Both constants verified **by number** in the oracle:
- `QuestDef.h:121` — `QUEST_TYPE_RAID = 62` (a `QuestTypes` enumerator, compared against the
  `Type` member loaded from `quest_template.type`).
- `QuestDef.h:139` — `QUEST_FLAGS_RAID = 0x00000040`, annotated in the header itself as
  **"Not used currently"**. Grepping `src/` for `QUEST_FLAGS_RAID` finds the enumerator
  declaration and nothing else: the reference never reads that bit anywhere.
- `World.cpp:679` — `setConfig(CONFIG_BOOL_QUEST_IGNORE_RAID, "Quests.IgnoreRaid", false)`;
  `mangosd.conf.dist.in:852` ships `Quests.IgnoreRaid = 0`. So the fallback arm is `false`
  at stock settings, and `IsAllowedInRaid() == (Type == 62)` in practice.

### Blast radius — MEASURED, not estimated

`PGPASSWORD=… psql -X -q -h 127.0.0.1 -U mangos -d mangos`, `vanilla.quest_template`:

```
 type_raid_62 | flag_0x40 | both | type_only | flag_only | total
--------------+-----------+------+-----------+-----------+-------
          304 |       389 |  182 |       122 |       207 |  4245
```

The two columns are **not** interchangeable — 4,245 templates, 304 with `Type = 62`, 389 with
`questflags & 0x40`, and only 182 in common. The old predicate was therefore wrong for
**329 of the 4,245 quests (7.8%)**, in both directions:

- **122 real raid quests** (`Type = 62`, no `0x40` bit) had their kill/cast credit **silently
  refused** for anyone in a raid group — the exact group composition those quests exist for.
  `type` distribution for completeness: `0`→3116, `1`→259, `41`→184, `62`→304, `81`→379,
  `82`→1, `84`→2 (no negative values, so the `unsigned_abs()` load is safe).
- **207 non-raid quests** carrying the unused `0x40` bit wrongly kept advancing in a raid.

### Fail-first transcript (RED, against the unfixed predicate)

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(raid_gate_reads_the_type_column)'
    Starting 1 test across 1 binary (1114 tests skipped)
        FAIL [   0.002s] (1/1) world-core quests::tests::raid_gate_reads_the_type_column_not_the_questflags_bit
    thread '…' panicked at crates/world-core/src/quests.rs:980:9:
    Type == QUEST_TYPE_RAID
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1114 skipped
error: test run failed
```

### Green transcript (after the fix)

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(no_money_from_xp) or test(raid_gate_reads)'
    Starting 2 tests across 1 binary (1115 tests skipped)
        PASS [   0.003s] (1/2) world-core quests::tests::no_money_from_xp_zeroes_the_max_level_money_but_not_the_xp_taper
        PASS [   0.003s] (2/2) world-core quests::tests::raid_gate_reads_the_type_column_not_the_questflags_bit
     Summary [   0.006s] 2 tests run: 2 passed, 1115 skipped

$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [   0.291s] 1103 tests run: 1103 passed, 14 skipped
$ SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings
    Finished `dev` profile — no warnings
```

Resolution: `QuestTemplate::is_allowed_in_raid` now returns `quest_type == QUEST_TYPE_RAID ||
ignore_raid` instead of `flags & 0x40 != 0`; the `questflags` bit is no longer consulted.
`crates/world-core/src/quests.rs:200-224` (`is_allowed_in_raid_cfg` + the config-default
`is_allowed_in_raid` wrapper), new named constant `QUEST_TYPE_RAID = 62` at
`crates/world-core/src/quests.rs:21-27`. Test
`quests::tests::raid_gate_reads_the_type_column_not_the_questflags_bit`
(`crates/world-core/src/quests.rs:993-1021`) replaces the old
`raid_flag_gates_in_raid_credit`, which asserted the wrong behaviour
(`flags: 0x40` ⇒ allowed) and would have kept the bug pinned. The call site
(`world.rs:52176`, `if in_raid && !template.is_allowed_in_raid()`) was already faithful and is
untouched.

### Dead code made live

`QuestTemplate::quest_type` was loaded from `quest_template.type` at `quests.rs:544` and read by
**nothing** — a fully dead field. It is now the raid gate's only input. Its load path
(`row.r#type.unsigned_abs()`) was re-verified against the data: the column is `integer NOT NULL`
with no negative values in any of the 4,245 rows, so the `unsigned_abs()` cannot mis-map 62.

Newly-refused credit: the 207 flag-only quests listed above stop advancing for players in raid
groups. That is upstream's behaviour and is what the gate exists to do; it is reachable today
because `group_is_raid` is threaded to `quest_kill_credit` (the 2026-06-14 plumbing). Newly-granted
credit: the 122 `Type = 62` quests now advance in raid, which was the whole point of the gate and
had never worked.

## Shared-file change still required (NOT applied — `world.rs` is held by another agent)

`Quests.IgnoreRaid` exists as `config.quests.ignore_raid` (`crates/world-core/src/config.rs:769`,
default `false`) and is read by **nothing**. The faithful call site is a one-line change inside
`MapState::quest_credit_inner` (`crates/world-core/src/world.rs`):

```rust
// hoist above the `let Some(Entity::Player(player)) = self.sim.map.get(player_guid)` borrow:
let ignore_raid = self.sim.config.quests.ignore_raid;
…
if in_raid && !template.is_allowed_in_raid_cfg(ignore_raid) {
    continue;
}
```

Until that lands, `is_allowed_in_raid()` pins the config at its stock default (`false`), which is
behaviourally identical to upstream on a default config and wrong only for an operator who sets
`Quests.IgnoreRaid = 1`. `is_allowed_in_raid_cfg` is already public and tested.

### F4 re-fix: FIXED 2026-08-01 (world.rs handed over mid-pass)

`MapState::quest_credit_inner` reads `self.sim.config.quests.ignore_raid` into a local
(`crates/world-core/src/world.rs:52170`) **above** the `self.sim.map.get(player_guid)` borrow, which
lives across the whole quest-log loop, and threads it through. The gate itself is now a named
predicate, `quest_raid_credit_admitted(in_raid, template, ignore_raid)` (`world.rs:63312`) =
`!in_raid || template.is_allowed_in_raid_cfg(ignore_raid)`, called at `world.rs:52186` — one
spelling of the rule, so a second caller cannot silently pick the config-free one again. That kills
the dead `config.quests.ignore_raid` field: it now has exactly one reader.

Dead-code-becomes-live check: `ignore_raid` had no other reader, and nothing in the port branched on
its default value, so the only behaviour change is for an operator who sets it — for whom every
quest now advances in a raid group, which is what the option means.

**Not done, needs `crates/world-core/src/quests.rs` (not in this pass's ALLOWED_FILES):** deleting
the argument-free `QuestTemplate::is_allowed_in_raid()`. It now has **zero non-test callers** — the
only remaining uses are inside `quests.rs`'s own test module (`quests.rs:1020-1024`). Leaving two
spellings of the predicate is exactly how the wrong-column bug survived, so it should go: delete
`quests.rs:218-226` and re-point those three assertions at
`is_allowed_in_raid_cfg(false)`. Handing this to the orchestrator rather than reaching outside the
file set.

Fail-first transcript — `quest_raid_credit_admitted` written calling the argument-free spelling,
i.e. exactly what the call site did:
```
thread 'world::tests::the_raid_credit_gate_reads_the_ignore_raid_config'
panicked at crates/world-core/src/world.rs:63352:9:
Quests.IgnoreRaid = 1 must reach the gate
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1131 skipped
```
GREEN — after switching to `is_allowed_in_raid_cfg(ignore_raid)`:
```
        PASS [   0.002s] (1/1) world-core world::tests::the_raid_credit_gate_reads_the_ignore_raid_config
```
Test: `world.rs:63330 the_raid_credit_gate_reads_the_ignore_raid_config`. `QUEST_TYPE_RAID = 62`
re-checked by number against `classic/src/game/Quests/QuestDef.h`.

## Suspected upstream bug
None for F4. `QUEST_FLAGS_RAID = 0x40` being defined-but-never-read is upstream dead data, not a
bug — the 389 rows that set it are DB noise the core ignores, and the port now ignores it too.

Resolution: revised: ignoring `QUEST_FLAGS_RAID` is an upstream bug. vMaNGOS `IsAllowedInRaid`
reads the bit, and without it 26 quests, most of them Alterac Valley and Arathi Basin quests, give
no kill credit inside their own battleground raid. The port now admits a quest by the type
or the bit. Filed in `docs/porting/UPSTREAM_BUGS.md` (Battleground quests carrying `QUEST_FLAGS_RAID`
get no credit in a raid); test `raid_gate_admits_the_raid_type_or_the_questflags_bit`. This
reverses the re-audit's "207 non-raid quests wrongly kept advancing" premise above: those quests
carry the bit vMaNGOS reads as raid-allowed.
