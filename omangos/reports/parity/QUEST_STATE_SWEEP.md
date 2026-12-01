---
area: game/Quests + Player::*Quest* (quest state machine)
slice: GetQuestStatus, CanCompleteQuest, CanRewardQuest, SatisfyQuest*, AddQuest, RewardQuest, FailQuest, KilledMonsterCredit, CastedCreatureOrGO, ItemAddedQuestCheck, AreaExploredOrEventHappens, getDialogStatus, quest_template loading
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-21
---

# Summary
The quest runtime in `crates/world-core/src/{quests.rs,world.rs}` is a faithful port of
the common path: status transitions (NONE/INCOMPLETE/COMPLETE/FAILED), kill/cast/item/explore
crediting with the disjoint kill-vs-cast `ReqSpell` gate, the raid-flag credit gate, timed-quest
expiry, the reward fan-out (items/money/XP/reputation/spell), the auto-complete and "bring me"
dialog branches, and the XP taper formula all match the oracle. The divergences are concentrated
in the *prerequisite-availability* (`SatisfyQuest*`) layer and group-credit distance: the Rust
`can_take` models only a single positive `PrevQuestId` and ignores (1) the `NextQuestId`→prereq
linkage that gates ~223 successor quests, (2) negative `PrevQuestId` "predecessor-active" gates
(45 quests), and (3) `RequiredCondition` (118 quests). It also omits the dungeon override that
makes group kill/cast credit distance-independent inside instances, and cast-credit is not shared
to the group at all. None corrupt an in-progress quest; the player-visible effect is quests being
*offerable when the oracle would hide them* and group members occasionally missing shared credit.

# Findings

## F1: `NextQuestId` prerequisite linkage is never loaded — ~223 successor quests skip their gate [severity: major]
- C++: `ObjectMgr.cpp:4813-4825` (quest load) builds `prevQuests` for a quest B from *every other
  quest A whose `NextQuestId == B`* (pushing `±A`), and `Player.cpp:13011 SatisfyQuestPreviousQuest`
  requires one of those prevQuests rewarded (positive) / active (negative). This is the primary
  vanilla chain-gating mechanism: most chains set only `NextQuestId` on the predecessor, leaving the
  successor's own `PrevQuestId = 0`.
- Rust: `quests.rs:298-304` `can_take` checks only `quest.prev_quest > 0` (the quest's own
  `PrevQuestId` column). The `nextquestid` column exists in the schema
  (`0001_initial_schema.sql:2297`) but is never SELECTed in `QuestStore::load` (`quests.rs:332-364`)
  and never consulted. Tag searched: `upstream:.*SatisfyQuestPreviousQuest` — absent.
- Difference: a quest whose only prerequisite is a predecessor's `NextQuestId` is takeable
  immediately in Rust. Count: 223 quests have `nextquestid > 0` pointing at a successor that does
  not itself set `prevquestid` (DB query against `vanilla.quest_template`, 4245 rows). Concrete: any
  standard "part 1 → part 2" chain where part 2 has `prevquestid = 0`.
- Suggested fix: SELECT `nextquestid`, and at load build a reverse `prev_quests: Vec<i32>` per quest
  (push `±predecessor` per `NextQuestId`, abs-keyed), then port `SatisfyQuestPreviousQuest`'s
  rewarded/active test over that list.
- Resolution: done exactly as suggested (`275d5661`), re-verified 2026-08-02.
  `QuestStore` builds the reverse index at load — `crates/world-core/src/quests.rs:685-699` pushes
  the predecessor's own entry, signed by `if tmpl.next_quest_id < 0 { -entry } else { entry }`, into
  `next_quest_predecessors[tmpl.next_quest_id.unsigned_abs()]` (the map is declared at
  `quests.rs:400` and cleared per load at `:671`). `QuestStore::previous_quest_blocked`
  (`quests.rs:785-819`) then ports `SatisfyQuestPreviousQuest`: `satisfied(prev)` is
  `rewarded(|prev|)` for a positive link and `active(|prev|)` for a negative one, `consider` is
  applied to the quest's OWN `prev_quest` and to every reverse link, and the verdict is
  `any_prereq && !any_met` — i.e. any one satisfied prerequisite unlocks, matching upstream's
  loop. Applied at the offer sites: `crates/world-core/src/world.rs:46463`,
  `world.rs:51171` and `crates/world-core/src/world/map_data_reads.rs:3844`. SCOPE CORRECTION,
  measured: the exposure was ~51 quests (gated only via a predecessor's `nextquestid`, with no
  `prevquestid` of their own and no `nextquestinchain` back-link), not the 223 this finding's
  `- Difference:` bullet estimated.

## F2: Group kill/cast/event credit ignores the dungeon distance override [severity: major]
- C++: `Player.cpp:19020 IsAtGroupRewardDistance` returns true unconditionally when
  `GetMap()->IsDungeon()`; only outdoors is the `MaxGroupXPDistance` (74.0) test applied.
  `RewardPlayerAndGroupAtEventCredit` (18985) and the kill-reward group helper use it.
- Rust: `world.rs:45665-45675 quest_kill_credit`, `45696-45706 group_event_credit`,
  `41539` (group XP) all gate on `distance_3d(...) <= GROUP_REWARD_DISTANCE` (`world.rs:10937 = 74.0`)
  with no instance short-circuit.
- Difference: in a 5-man/raid instance, a grouped player outside 74 yd of the victim gets no kill or
  event credit in Rust, but does in CMaNGOS. Concrete: a healer at a boss-room door (>74 yd from the
  boss) loses kill credit for a quest mob the party kills deep in the room.
- Suggested fix: in the credit-distance predicate, treat the map being an instance/dungeon as
  always-in-range (the task already knows its instance identity).
- Resolution: done as suggested (`4a0c47bf`), re-verified 2026-08-02. `MapState::map_is_dungeon`
  (`crates/world-core/src/world.rs:52289-52294`) is
  `matches!(self.sim.dbc.map_instance_type(self.sim.map_id), Some(INSTANCE_TYPE_NON_RAID_DUNGEON |
  INSTANCE_TYPE_RAID))` — read off the DBC instance type by number, not off a map-id list — and
  every credit-distance predicate now reads `in_dungeon || distance_3d(...) <=
  GROUP_REWARD_DISTANCE`: group XP (`world.rs:41219`, `:41228`), quest kill credit
  (`world.rs:53294-53302`), group event credit (`world.rs:53332`), group cast credit
  (`world.rs:53370-53378`), plus `world.rs:47471` and `world.rs:51698`. Ports
  `Player::IsAtGroupRewardDistance`'s unconditional true under `GetMap()->IsDungeon()`.

## F3: `RequiredCondition` is not loaded or checked in quest availability [severity: major]
- C++: `Player.cpp:12968 SatisfyQuestCondition` calls `IsConditionSatisfied(GetRequiredCondition(),
  ...)`; it is part of `CanTakeQuest` (12354) and the auto-complete arm of `CanCompleteQuest`
  (12394). `ObjectMgr.cpp:4269,5547` load/validate the column.
- Rust: `quests.rs:253 can_take` has no condition gate; `QuestStore::load` does not SELECT
  `requiredcondition` (column present at `0001_initial_schema.sql:2285`). The condition engine
  exists (`crates/world-core/src/conditions.rs`) but is not invoked for quest-take.
- Difference: 118 vanilla quests carry a non-zero `requiredcondition` (DB query). Those become
  offerable/acceptable in Rust regardless of the condition (faction/event/item/aura gates), whereas
  CMaNGOS hides or refuses them.
- Suggested fix: SELECT `requiredcondition`, store it, and call the existing condition evaluator
  (CONDITION_FROM_QUEST source) in `can_take` and the dialog-status start loop.
- Resolution: done as suggested (`275d5661`), re-verified 2026-08-02. `quest_condition_ok`
  (`crates/world-core/src/world/map_data_reads.rs:3897-3903`) is
  `quest.required_condition == 0 || self.condition_satisfied(quest.required_condition, player)`,
  routing into the existing engine via `condition_satisfied` → `condition_satisfied_from` →
  `condition_eval` (`map_data_reads.rs:3905-3926`). It is applied beside `can_take` at each offer
  site — `crates/world-core/src/world.rs:46462`, `world.rs:51167`,
  `map_data_reads.rs:3843` — and re-exported on `MapState` at `world.rs:46601-46603`. NOTE, a live
  limitation stated in the code: off a bare `&MapData` (the bot-decide path) a
  `CONDITION_INSTANCE_INFO` criterion degrades to `false`, and is re-validated against the live map
  on apply.

## F4: Negative `PrevQuestId` ("predecessor must be active") gate is missing [severity: minor]
- C++: `SatisfyQuestPreviousQuest` (Player.cpp:13064-13099) treats a *negative* prev id as
  "the predecessor must be currently active (`IsCurrentQuest`)", not rewarded.
- Rust: `can_take` (`quests.rs:298`) only handles `prev_quest > 0`; a negative `prev_quest` is
  silently ignored, so the gate never applies.
- Difference: 45 quests have `prevquestid < 0`. They are takeable in Rust without holding the
  predecessor in-log.
- Suggested fix: fold into F1's ported `SatisfyQuestPreviousQuest` (the negative branch checks
  in-log status rather than `completed_quests`).
- Resolution: done as suggested (`275d5661`), folded into F1's port and re-verified 2026-08-02.
  `previous_quest_blocked`'s `satisfied` closure (`crates/world-core/src/quests.rs:792-799`) is
  `if prev > 0 { rewarded(prev.unsigned_abs()) } else { active(prev.unsigned_abs()) }`, where
  `active` is `player.quest_slot(id).is_some()` (in-log) and `rewarded` is
  `player.completed_quests.contains(&id)` — so a negative `prev_quest` now gates on the predecessor
  being CURRENTLY HELD, not rewarded. The sign is carried through the reverse `nextquestid` index
  as well (`quests.rs:689-694`), so both directions of the negative link work.

## F5: Cast-on-target quest credit is not shared to the group [severity: minor]
- C++: `Player.cpp:18997 RewardPlayerAndGroupAtCast` runs `CastedCreatureOrGO` for every near group
  member (alive or unreleased), passing `original_caster = (member == caster)`; `CastedCreatureOrGO`
  (13729) credits a non-caster only if the quest is `QUEST_FLAGS_SHARABLE` (13744).
- Rust: `world.rs:22813-22823` credits only the caster — `self.quest_credit(caster, entry, struck,
  spell.id, false)` with no group fan-out and no sharable check.
- Difference: a group "cast spell X on creature Y" objective advances only for the actual caster in
  Rust; groupmates near the target who would be credited in CMaNGOS are not. Mostly individual
  quests in vanilla, so DORMANT for the bulk of content.
- Suggested fix: route player cast-credit through a group helper mirroring `RewardPlayerAndGroupAtCast`,
  applying the sharable gate for non-casters.
- Resolution: done as suggested (`b8f2059c`), re-verified 2026-08-02. `group_cast_credit`
  (`crates/world-core/src/world.rs:53350-53389`, called from `world.rs:26331`) falls back to the
  lone caster when the roster is empty, otherwise collects every non-ghost player who is
  `in_dungeon || distance_3d(...) <= GROUP_REWARD_DISTANCE` from the struck target and calls
  `quest_credit_inner(recipient, entry, struck, spell, in_raid, recipient != caster)`. That last
  argument is the sharable gate: `quest_credit_inner` (`world.rs:53407`) is documented as porting
  `Player::CastedCreatureOrGO`'s `!original_caster && !QUEST_FLAGS_SHARABLE` skip, and
  `QuestTemplate::is_sharable` reads `flags & 0x8` (`crates/world-core/src/quests.rs:236-238`) —
  the number, matching `QUEST_FLAGS_SHARABLE`.

## F6: dbscript SCRIPT_COMMAND_KILL_CREDIT (non-group) bypasses the raid-flag gate [severity: minor]
- C++: `ScriptMgr.cpp:1975-1976` non-group `KILL_CREDIT` calls `KilledMonsterCredit`, which applies
  `!GetGroup() || !IsRaidGroup() || IsAllowedInRaid()` (Player.cpp:13691).
- Rust: `world.rs:26150` calls `quest_credit(player, entry, ..., 0, /*in_raid=*/false)`, hardcoding
  no raid gate even when the player is in a raid group.
- Difference: a player in a raid group receiving dbscript kill-credit for a non-raid quest is
  credited in Rust where CMaNGOS would skip it. Rare combination → DORMANT.
- Suggested fix: pass `self.group_is_raid(player)` instead of the literal `false` on the non-group
  arm (the group arm at `45704` already recomputes it per recipient correctly).
- Resolution: done exactly as suggested (`a57c37d1`), re-verified 2026-08-02. The dbscript
  `KILL_CREDIT` command (opcode 8) non-group arm now reads
  `let in_raid = self.group_is_raid(player); self.quest_credit(player, entry,
  reward_source.unwrap_or(source), 0, in_raid);`
  (`crates/world-core/src/world.rs:31350-31359`) — the literal `false` is gone. The group arm
  (`datalong[1] != 0`) still goes through `group_event_credit`, which recomputes `in_raid` per
  recipient.

## F7: Max-level quest money applies an unsanctioned 0x100 flag gate and skips RATE_DROP_MONEY [severity: minor]
- C++: `Player.cpp:12751 RewardQuest` at max level adds `int32(GetRewMoneyMaxLevel() *
  RATE_DROP_MONEY)` — unconditionally, no flag gate.
- Rust: `world.rs:45487-45489` adds `rew_money_max_level` only when `flags & 0x100 == 0`, and omits
  the `RATE_DROP_MONEY` multiplier. `QUEST_FLAGS_NO_MONEY_FROM_XP` (0x100) is documented "Not used
  currently" in `QuestDef.h:141`.
- Difference: behaviorally identical at default config (`RATE_DROP_MONEY = 1.0`, and no quest sets
  0x100) → DORMANT. Only diverges if an operator raises `Rate.Drop.Money` (Rust under-pays max-level
  quest money) or a custom quest sets 0x100.
- Suggested fix: drop the 0x100 gate and multiply by `self.config.rate.drop.money`.
- Resolution: half of the suggested fix was applied and the other half was REFUTED at the source —
  which is the outcome, not a shortfall (`d79ca6aa`, re-verified 2026-08-02). The rate is now
  applied: `money_delta += i64::from(apply_rate(template.max_level_money(),
  world.sim.config.rate.drop.money));`
  (`crates/world-core/src/world/questgiver_ops.rs:573-578`), matching `Player::RewardQuest`'s
  `ModifyMoney(GetRewMoneyMaxLevel() * RATE_DROP_MONEY)`. The 0x100 gate was NOT dropped, because
  this finding's premise that it is "unsanctioned" is wrong: `Quest::GetRewMoneyMaxLevel`
  (QuestDef.cpp:227-233) is itself `if (HasQuestFlag(QUEST_FLAGS_NO_MONEY_FROM_XP)) return 0;`, so
  the gate is upstream's own. It now lives in the matching accessor
  `QuestTemplate::max_level_money` (`crates/world-core/src/quests.rs:226-231`), whose doc tells
  reward paths never to read the raw `rew_money_max_level` field — which `xp_value`
  (`quests.rs:275-278`) deliberately still does, because `Quest::XPValue` reads it ungated.
  MEASURED: 139 of the 4,245 vanilla templates carry the flag with a non-zero column
  (`questgiver_ops.rs:569-571`), so dropping the gate as suggested would have been a live
  overpayment, not a no-op.

## F8: `SatisfyQuestTimed` (one timed quest at a time) is not enforced [severity: minor]
- C++: `Player.cpp:13221 SatisfyQuestTimed` refuses a new timed quest while any timed quest is
  active (`INVALIDREASON_QUEST_ONLY_ONE_TIMED`).
- Rust: `can_take` (`quests.rs:253`) has no such gate; two timed quests can run concurrently.
- Difference: 29 quests are timed; a player could accept a second escort/timed quest the client
  would normally block. DORMANT (rarely two givers in range at once).
- Suggested fix: in `can_take`, reject `quest.is_timed()` if the log already holds an incomplete
  timed quest.
- Resolution: done exactly as suggested (`7964a1f6`), re-verified 2026-08-02. `can_take` now carries
  `if quest.is_timed() && player.quest_log.iter().any(|slot| slot.fail_at != 0) { return false; }`
  (`crates/world-core/src/quests.rs:367-371`), porting `SatisfyQuestTimed`'s "`m_timedquests`
  non-empty" refusal. `is_timed()` is `self.limit_time > 0` (`quests.rs:243-245`), matching
  upstream's derivation of `QUEST_SPECIAL_FLAG_TIMED` from a non-zero `LimitTime`, and a log slot's
  deadline is `fail_at`, set only for a timed template (`crates/world-core/src/world.rs:51486`).

# Acknowledged divergences
- Manager singleton → owned `QuestStore` (read-only, shared across map tasks): idiom, fine.
- Item-objective progress tracked via live bag count (`player.count_item`) instead of a per-objective
  `m_itemcount` counter: matches the wire — the client reads item counts from the bag, and CMaNGOS
  only packs `m_creatureOrGOcount` into quest-log slot counters (`Player.cpp:15327`, not
  `m_itemcount`). `SMSG_QUESTUPDATE_ADD_ITEM` carries the delta in both (`Player.cpp:14070`).
- Shared timed-quest deadline inheritance (`world.rs:41239`) faithfully mirrors `AddQuest`'s
  `questGiver->GetTypeId() == TYPEID_PLAYER` branch (Player.cpp:12581).
- Reward spell caster selection (LEARN/CREATE_ITEM/TARGET_UNIT(_FRIEND) → giver casts) matches
  `RewardQuest` tail (Player.cpp:12834-12849); the Rust uses TARGET_UNIT=25/FRIEND=21, correct.
- Reward-order differences (Rust applies reputation/spell after slot-clear vs C++ before) are between
  independent rewards and not player-observable.
- XP taper formula (`quests.rs:218 xp_value`) matches `Quest::XPValue` band-by-band incl. the
  quest-level-0 → 0 case; pinned by `quest_xp_follows_the_reference_taper`.

# Deferred (tracked)
None. The Quests ledger row (UPSTREAM_SYNC.md:46, status `partial`) documents only the quest-sharing
addition and lists no "Missing — owners" items, so F1–F8 are untracked gaps, not deferrals.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:46 marks Quests `partial` but the note describes only quest sharing; the
  prerequisite-chain gaps (F1, F4), `RequiredCondition` (F3), the dungeon credit override (F2), and
  group cast credit (F5) are implemented surface gaps the ledger does not enumerate. The partial
  status is defensible, but the note should list these as the concrete missing pieces so they read
  as tracked rather than untracked.
- `quests.rs:18` tags `QUEST_LOG_BASE = 198` as `PLAYER_QUEST_LOG_1_1`; not re-verified against the
  1.12 `UpdateFields.h` in this sweep (out of slice — wire-field audit owns it).

# Out of scope
- Eluna `on_quest_*` funnels (`#[cfg(feature = "plugins")]` events): MAPPING.md "Do NOT port".
- Reputation *spillover* mechanism behind `RewardReputation`'s `noSpillover` mask
  (`GetReputationSpilloverMask`, Player.cpp): the per-quest mask column is not loaded, but whether
  spillover happens at all belongs to the reputation subsystem audit, not this slice.

# Coverage
- C++ symbols in slice: CanTakeQuest, CanAddQuest, CanCompleteQuest, CanRewardQuest(x2),
  AddQuest, CompleteQuest, IncompleteQuest, RewardQuest, RewardReputation, FailQuest,
  SatisfyQuest{Skill,Condition,Level,Log,PreviousQuest,Class,Race,Reputation,Status,Timed,
  ExclusiveGroup,NextChain,PrevChain,Week}, AreaExploredOrEventHappens, GroupEventHappens,
  RewardPlayerAndGroupAtEventCredit, RewardPlayerAndGroupAtCast, IsAtGroupRewardDistance,
  ItemAddedQuestCheck, ItemRemovedQuestCheck, KilledMonster(Credit), CastedCreatureOrGO,
  getDialogStatus, quest_template load (ObjectMgr). Mapped via tags/structure: all.
  Gaps found: SatisfyQuestPreviousQuest (NextQuestId linkage + negative prev), SatisfyQuestCondition,
  SatisfyQuestTimed, dungeon-distance override, group cast-credit.
  Not separately re-derived (data-model parity assumed faithful): SatisfyQuestExclusiveGroup positive
  path (`quests.rs:597` matches), SatisfyQuestNextChain/PrevChain (`chain_blocked` matches the in-log
  variant), SatisfyQuestWeek (no vanilla weeklies).
- Delegated (wow_srp/gtker): none — quest wire is hand-serialized (quest_details_body,
  log_slot_fields) and matched against PlayerMenu/SetQuestSlot; no golden byte test located for
  these in-slice (noted for the wire-layout audit, not re-pinned here).
- Tests run: none (read-only audit). DB cross-checks run against `vanilla.quest_template`
  (4245 rows): nextquestid>0 w/ unlinked successor = 223; prevquestid<0 = 45; requiredcondition≠0 =
  118; limittime>0 = 29; exclusivegroup<0 = 102.

---

## Fix history (2026-06-21)

HISTORICAL. Every claim below was re-verified against today's tree on 2026-08-02 and moved into the
matching finding's own `- Resolution:` bullet with current `file:line`. One correction: F7's premise
was wrong, not just its fix — see that bullet.

- **F1 (nextquestid prereq)** — FIXED `275d5661`. Re-verified against the DB: the real exposure
  was ~51 quests (gated only via a predecessor's `nextquestid`, no own `prevquestid`, no
  `nextquestinchain` back-link), not the 223 first estimated. Added `QuestStore::previous_quest_blocked`.
- **F2 (group dungeon distance)** — FIXED `4a0c47bf`. `World::map_is_dungeon` short-circuits the
  74-yard test for XP, kill rep, honor, kill credit, and event/cast credit inside instances/raids.
- **F3 (requiredcondition)** — FIXED `275d5661`. `World::quest_condition_ok` routes the gate through
  the existing condition engine; applied at all five quest-offer sites.
- **F4 (negative PrevQuestId)** — FIXED `275d5661` (already covered: `previous_quest_blocked` checks
  the negative/active branch).
- **F5 (cast group credit)** — FIXED `b8f2059c`. `group_cast_credit` fans out with the sharable gate.
- **F6 (dbscript KILL_CREDIT raid gate)** — FIXED `a57c37d1`.
- **F7 (max-level money flag gate + rate)** — FIXED `d79ca6aa`.
- **F8 (one timed quest at a time)** — FIXED `7964a1f6`.
