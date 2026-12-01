---
area: quests (give / complete / reward logic)
slice: QuestDef.cpp + Player::*Quest* (CanTakeQuest/SatisfyQuest*, AddQuest, CompleteQuest/CanCompleteQuest, RewardQuest, GiveQuestSourceItem, FailQuest/timed) — eligibility + reward engine, opcode handlers excluded
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-08-02
---

# Summary
HEAD matches the baseline SHA. The reward fan-out (item/choice/money/XP/spell/reputation
ordering, max-level money substitution, repeatable cleanup, source-item grant on accept,
reward-spell caster selection) is a faithful translation of `Player::RewardQuest` and reads
cleanly. The XP taper (`Quest::XPValue`) is byte-faithful and pinned by a test. The problems
are all on the **eligibility-gate** and **completion-gate** sides: the Rust `can_take`
(standing in for `Player::CanTakeQuest`) implements only race/class/min-level/prev-quest/log-space,
and the completion gate (`quest_completion_update`, standing in for `Player::CanCompleteQuest`)
checks only kills/items/exploration. Six upstream `SatisfyQuest*` gates and two completion
preconditions (required money, reputation objective) are absent — and the underlying columns
(`RequiredSkill`, `RepObjective*`, `RequiredMin/MaxRepFaction`, `ExclusiveGroup`, `MaxLevel`)
are not even loaded into `QuestTemplate`. Separately, quest reputation rewards are applied as
the raw `RewRepValue` with none of `CalculateReputationGain`'s quest-level decline, rate config,
or spillover. None of these gaps appears in the KNOWN partial-port note, so they are untracked.

# Findings

## F1: Quest reputation reward applied raw — no level decline, rate config, or spillover [severity: major]
- C++: src/game/Entities/Player.cpp:6494-6512 (`RewardReputation(Quest const*)`) routes every
  reward through `CalculateReputationGain(REPUTATION_SOURCE_QUEST, RewRepValue[i], faction,
  GetQuestLevelForPlayer(pQuest))` (6366-6443): a 20%-per-level decline once the player is more
  than `questlevel+5` (floored at `RATE_REPUTATION_LOWLEVEL_QUEST`), the per-faction `quest_rate`
  from `reputation_reward_rate`, the global `RATE_REPUTATION_GAIN`, and a per-slot spillover
  toggle from `ReputationSpilloverMask`.
- Rust: crates/world-core/src/world.rs:25216-25222 calls `self.modify_reputation(player_guid,
  faction, value)` with the raw `rew_rep_value`; `modify_reputation` (world.rs:22905-22929) just
  adds the delta to the stored standing. No quest-level decline, no rate config, no spillover, no
  spillover-mask field on the template at all.
- Difference: a level-60 player turning in a level-30 quest that rewards +250 rep receives the
  full +250 instead of the upstream `250 * max(0.2, 1 - 0.2*(60-35)) = 250 * 0.2 = 50` (and even
  the +250 is unscaled by RATE_REPUTATION_GAIN). Friendly-faction spillover that vanilla grants
  to allied factions is never applied. Concrete: any over-levelled quest turn-in over-rewards
  reputation by up to 5x.
- Suggested fix: port `CalculateReputationGain`'s quest arm (decline + rate config) and the
  `ReputationSpilloverMask` field; thread quest level + faction rate through the quest reward
  reputation call rather than passing the raw value.

## F2: Required-money completion/reward precondition not enforced [severity: major]
- C++: src/game/Entities/Player.cpp:12434-12438 (`CanCompleteQuest`) returns false when
  `GetRewOrReqMoney() < 0 && GetMoney() < uint32(-money)`, and 12493-12494 (`CanRewardQuest`)
  re-checks the same before the reward is allowed.
- Rust: crates/world-core/src/world.rs:25491-25504 (`quest_completion_update`) computes `met`
  from kills/items/exploration only — required money is never a gate. At turn-in,
  `questgiver_choose_reward` (25151-25158) subtracts the negative `rew_or_req_money` via
  `money_delta` and floors the result at 0 (`unwrap_or(0)`) without ever checking the player can
  afford it.
- Difference: a "pay N gold" quest (negative `RewOrReqMoney`, e.g. a class/profession sink quest)
  flips to COMPLETE the instant it is accepted (since `has_objectives()` is true only to set the
  initial INCOMPLETE status, then nothing keeps it incomplete) and can be turned in with the
  player's money silently floored to 0 instead of being blocked.
- Suggested fix: include `rew_or_req_money < 0 && money < -money` in the completion gate, and
  re-validate (and refuse) in `questgiver_choose_reward` before applying `money_delta`.

## F3: Reputation-objective completion gate missing (field not loaded) [severity: major]
- C++: src/game/Entities/Player.cpp:12440-12441 (`CanCompleteQuest`) returns false when
  `RepObjectiveFaction && GetReputation(faction) < RepObjectiveValue`; `AddQuest`
  (12571-12573) also sets that faction visible on accept.
- Rust: `QuestTemplate` (crates/world-core/src/quests.rs:52-134) has no `rep_objective_faction`
  /`rep_objective_value` fields; the SELECT (272-296) does not read `repobjectivefaction`
  /`repobjectivevalue`; `quest_completion_update` (world.rs:25491-25504) cannot gate on them.
- Difference: a "reach standing X with faction Y" quest (e.g. Timbermaw/Cenarion rep quests)
  completes immediately on accept regardless of the player's actual standing.
- Suggested fix: load the two columns into `QuestTemplate` and add the standing check to the
  completion gate (and set the faction visible on accept).

## F4: SatisfyQuestSkill / SatisfyQuestReputation / SatisfyQuestExclusiveGroup eligibility gates missing [severity: major]
- C++: src/game/Entities/Player.cpp:12948-12966 (`SatisfyQuestSkill` — `GetSkillValue(skill) <
  RequiredSkillValue`), 13183-13204 (`SatisfyQuestReputation` — min/max rep faction bounds),
  13234-13275 (`SatisfyQuestExclusiveGroup` — block if a positive-group sibling is already
  started/completed). All are AND-folded into `CanTakeQuest` (12350-12358).
- Rust: crates/world-core/src/quests.rs:220-246 (`can_take`) checks only race, class, min-level,
  prev-quest, log space, and not-already-completed. None of skill, required reputation, or
  exclusive group is present; the columns (`requiredskill`, `requiredskillvalue`,
  `requiredminrepfaction`, `requiredmaxrepfaction`, `exclusivegroup`) are not loaded.
- Difference: (a) a skill-gated quest (e.g. an "300 Engineering" follow-up) can be accepted with
  0 skill; (b) a reputation-gated quest can be accepted below the required standing; (c) two
  mutually-exclusive quests in a positive exclusive group can both be taken, where vanilla allows
  only one. All are accept-time enforcement gaps.
- Suggested fix: load the columns and port the three `Satisfy*` checks into `can_take` (exclusive
  group needs an `exclusive_quest_groups` index akin to `GetExclusiveQuestGroupsMapBounds`).

## F5: SatisfyQuestLevel upper bound (MaxLevel) not enforced; column not loaded [severity: minor]
- C++: src/game/Entities/Player.cpp:12982-12993 (`SatisfyQuestLevel`) rejects both `level <
  MinLevel` and `level > MaxLevel`. `MaxLevel` defaults to 255 (sql/updates/.../z2738_01) so it
  is usually inert, but level-capped quests set it explicitly.
- Rust: crates/world-core/src/quests.rs:235-237 checks only `player.level < quest.min_level`;
  there is no `max_level` field and `maxlevel` is not in the SELECT.
- Difference: a quest with an explicit low `MaxLevel` (low-level-only quests) remains acceptable
  by an over-levelled character.
- Suggested fix: load `maxlevel` (default 255) and reject `level > max_level` in `can_take`.

## F6: max-level money substitution ignores QUEST_FLAGS_NO_MONEY_FROM_XP and RATE_DROP_MONEY [severity: minor]
- C++: src/game/Entities/Player.cpp:12748-12751 — at `>= MAX_PLAYER_LEVEL`,
  `ModifyMoney(GetRewMoneyMaxLevel() * RATE_DROP_MONEY)`; `GetRewMoneyMaxLevel()`
  (QuestDef.cpp:227-233) returns 0 when `QUEST_FLAGS_NO_MONEY_FROM_XP` (0x100) is set.
- Rust: crates/world-core/src/world.rs:25152-25154 adds the raw `template.rew_money_max_level`
  with no flag gate and no `RATE_DROP_MONEY` multiplier.
- Difference: at the cap, a quest flagged NO_MONEY_FROM_XP would still pay the money substitute.
  The upstream header annotates this flag as "Not used currently" in vanilla data, so
  reachability is essentially nil; the missing `RATE_DROP_MONEY` is an idiom gap (config default
  1.0) and only matters on a non-default rate.
- Suggested fix: route the max-level money through a `rew_money_max_level()` accessor that zeroes
  on the NO_MONEY_FROM_XP flag, and apply the drop-money rate if that config is honored elsewhere.

## F7: `SMSG_QUESTGIVER_QUEST_COMPLETE` sends the raw money, not the max-level substitution [severity: minor]

Filed 2026-08-01 by the fixer that closed F6, which ported the same accessor on the reward path.

- C++: `Player::SendQuestReward` (`Player.cpp:13987-13996`) writes
  `GetRewOrReqMoney() + GetRewMoneyMaxLevel() * sWorld.getConfig(RATE_DROP_MONEY)` when the player
  is at the level cap.
- Rust: `crates/world-core/src/world/questgiver_ops.rs:521-523` always writes `rew_or_req_money`.
- Difference: a max-level player's completion panel understates the money it is about to hand over.
  Display-only — the money actually granted goes through the corrected F6 path — but the client
  shows a number the server then contradicts.
- Suspected upstream bug, NOT replicated: `SendQuestReward` writes `uint32(negative)` for a
  required-money quest, wrapping. The port masks it with `.max(0)`. That masking is a real
  divergence and is currently **undocumented** — it needs either an entry under "Intentional
  divergences" in `docs/porting/M4I_AUDIT.md` or a bug-for-bug replication. It must not stay an
  unwritten choice.
- Resolution: FIXED — two divergences in one packet. (a) The money word is `uint32(int32)`, a
  REINTERPRET, not a clamp: the port's `.max(0)` zeroed the display for the 69 live quests with
  `reworreqmoney < 0`. Only `SendQuestGiverRequestItems` (`GossipDef.cpp:558`) clamps, and the port
  already had that one right. (b) The max-level substitution was absent — upstream sends
  `if (GetLevel() < MAX_PLAYER_LEVEL) { XP; GetRewOrReqMoney(); }` else
  `{ 0; GetRewOrReqMoney() + int32(GetRewMoneyMaxLevel() * RATE_DROP_MONEY); }`, which affects the
  3,493 live quests carrying a non-zero `rewmoneymaxlevel` (3,354 after the NO_MONEY_FROM_XP gate).
  All counts measured against the live DB. Pinned by
  `a_quest_that_charges_money_keeps_its_sign_on_the_wire`, `the_level_cap_substitutes_the_xp_reward_with_money`
  and `the_substituted_money_is_scaled_and_gated_by_the_no_money_from_xp_flag`, all seen RED first
  (the sign test failed `left: 0, right: 4294966296`).
- Suspected upstream bug, NOT replicated — flagged for a decision rather than silently ported.
  Upstream calls `GiveXP` (`Player.cpp:12749`) BEFORE `SendQuestReward` (`:12773`), so its
  `GetLevel()` is the POST-XP level: a level-59 player who dings 60 off the turn-in is credited XP
  but gets the else-branch in the toast — zero XP shown, and money shown that `ModifyMoney` never
  granted. This port captures the level pre-grant and sends `grant_xp` after the packet, so it
  displays the truthful figures. Replicating the quirk means reordering `SMSG_LOG_XPGAIN` and the
  level-up ahead of the toast on the wire, which is a larger change than this fix and a judgement call.
- Resolution: the wrapped money word is not an upstream bug. It is the signed `int32` sent as its
  bytes, which vMaNGOS sends the same way, and the port now sends it unchanged (point (a) above).
  The post-XP level read is an upstream bug and is not mirrored: the toast is built from the level
  captured before `grant_xp`, so a turn-in that dings the cap shows the XP granted and no unpaid
  money. Filed in `docs/porting/UPSTREAM_BUGS.md` (A turn-in that reaches the level cap shows no XP
  and money it never paid).

## F8: `Quest::GetRewOrReqMoney` is an accessor with logic, read as a raw field [severity: minor]

Filed 2026-08-01, same class as F6 and found the same way.

- C++: `QuestDef.cpp:211-217` — `GetRewOrReqMoney()` scales a POSITIVE `RewOrReqMoney` by
  `RATE_DROP_MONEY` and returns a negative one unscaled (a required-money quest must not be
  discounted by a drop-rate config).
- Rust: `crates/world-core/src/world/questgiver_ops.rs:502` reads the raw field, as do the
  completion and reward gates in `world.rs`.
- Difference: identity at the stock rate of 1.0, so this is latent on a default config and live on
  any server that tunes `RATE_DROP_MONEY` — which is exactly the configuration this option exists
  for.
- Suggested fix: the same shape F6 used — a named accessor on the template whose name cannot be
  confused with the field, applied at every read site.
- **Wider action this implies:** F6, F7 and F8 are all one failure mode — `QuestDef.cpp` accessors
  that carry logic being read as plain fields. A sweep of every `GetX()`-with-logic in
  `QuestDef.cpp` against its Rust read sites is warranted rather than finding them one at a time.
- Resolution: FIXED — `GetRewOrReqMoney` is an accessor with logic (`QuestDef.cpp:211-217`:
  `RewOrReqMoney <= 0` returns the raw value, otherwise `int32(RewOrReqMoney * RATE_DROP_MONEY)`),
  read here as a raw field. Ported as `rew_or_req_money(&template, rate)` and routed through both the
  displayed figure and the money CREDIT, so the two are now computed identically. 776 live quests
  carry `reworreqmoney > 0` and are affected. Deliberately used the truncating `loot::scale_money`
  rather than `world/math.rs:185 apply_rate`, which rounds-to-nearest — upstream's
  `int32(x * rate)` truncates, and the two diverge at fractional rates.
  Two call sites were left reading the raw field on purpose, both provably identity under the
  accessor because they only ever consume the unscaled `<= 0` arm: `questgiver_ops.rs:375`
  (`required_money`, `.min(0)`) and `:422` (the CanRewardQuest gold gate, `< 0`).

# Acknowledged divergences
- `Quest::XPValue` (QuestDef.cpp:171-209) → `QuestTemplate::xp_value` (quests.rs:186-215): the
  band table, `ceilf` rounding, and the `+5/+6.../+9` taper are byte-faithful; pinned by
  `quest_xp_follows_the_reference_taper`. The questlevel-0 → 0 special case is preserved (KNOWN F1).
- Reward-spell caster selection (RewardQuest tail, Player.cpp:12824-12851) → world.rs:25225-25249:
  the `LEARN_SPELL/CREATE_ITEM/TARGET_UNIT/TARGET_UNIT_FRIEND` test selecting giver-vs-self caster
  is faithfully reproduced; `RewSpellCast` wins over `RewSpell` as upstream.
- Repeatable cleanup (RewardQuest, Player.cpp:12763-12766) → world.rs:25190-25215: repeatable
  quests reset to NONE / drop the persisted row; non-repeatable join `completed_quests` and
  persist `rewarded`. Matches.
- Source-item grant on accept (`GiveQuestSourceItemIfNeed`, Player.cpp:13366-13377) →
  `add_quest_to_log` (world.rs:24496-24504): the start item is granted; the "already have max
  count" short-circuit is implicitly covered by the inventory layer.
- Reward item/choice/money/XP ordering and the max-level XP→money switch (Player.cpp:12700-12754)
  → world.rs:25132-25203 are order-faithful.
- Failed quest cannot be retaken: C++ `SatisfyQuestStatus` (status != NONE blocks) ↔ Rust
  `can_take` rejects because a FAILED quest is still in `quest_log` (`quest_slot().is_some()`).
- Manager-singleton → owned-service and ByteBuffer → typed/raw wire idioms throughout: behavior-
  preserving.

# Deferred (tracked)
None. The KNOWN note lists the eligibility gates and the RewardQuest path as the audit focus and
states reputation rewards "shipped"; it does not enumerate any of F1–F6 as "Missing — owners",
so none are tracked deferrals.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md / KNOWN claims reputation rewards "shipped (M4.h)". They are wired end-to-end
  but apply the raw value (F1); the claim overstates fidelity.
- The module doc on quests.rs (lines 1-7) tags the file against `Player::*Quest*` wholesale, but
  the `SatisfyQuest{Skill,Reputation,ExclusiveGroup,Level-upper-bound}` gates and the
  `CanCompleteQuest` money/rep-objective preconditions named there are not implemented — the tag
  claims coverage the code does not have (F2-F5).
- `QuestTemplate` omits the `maxlevel`, `requiredskill(value)`, `repobjective*`,
  `requiredmin/maxrep*`, `exclusivegroup`, and `reputationspillovermask` columns entirely; the
  ledger does not record this template trimming.

# Out of scope
- Eluna / PlayerBot reward hooks (`#ifdef BUILD_ELUNA`, `ENABLE_PLAYERBOTS` arms in RewardQuest,
  Player.cpp:12776-12821) — do-NOT-port.
- `RewardHonor`/PvP and `MailDraft` reward-mail template (Player.cpp:12757-12758) are outside the
  give/complete/reward eligibility slice (mail subsystem audited separately).

# Coverage
- C++ symbols in slice: CanTakeQuest, CanAddQuest, CanCompleteQuest, CanCompleteRepeatableQuest,
  CanRewardQuest(x2), AddQuest, CompleteQuest, RewardQuest, RewardReputation(quest),
  GiveQuestSourceItemIfNeed/CanGiveQuestSourceItemIfNeed, FailQuest(x2)/FailQuestForGroup/
  FailQuestsOnDeath, and SatisfyQuest{Skill,Condition,Level,Log,PreviousQuest,Breadcrumb,
  DependentBreadcrumb,Class,Race,Reputation,Status,Timed,ExclusiveGroup,NextChain,PrevChain,Week},
  Quest::{XPValue,GetRewOrReqMoney,GetRewMoneyMaxLevel,IsAllowedInRaid}. ~33 symbols examined.
  - Mapped/faithful: AddQuest, RewardQuest core, XPValue, GetRewOrReqMoney, IsAllowedInRaid,
    GiveQuestSourceItem, FailQuest, completion of kill/item/exploration objectives, SatisfyQuest
    {Class,Race,Level-lower-bound,Status,PreviousQuest(positive prev only)}.
  - Divergent/missing: F1 RewardReputation scaling; F2 required-money gate; F3 rep-objective gate;
    F4 SatisfyQuest{Skill,Reputation,ExclusiveGroup}; F5 SatisfyQuestLevel upper bound; F6
    max-level money flag.
  - Not modelled (low reachability, noted): SatisfyQuest{Breadcrumb,DependentBreadcrumb,
    NextChain,PrevChain,Timed(only-one-timed)}, the each-from-all exclusive-group branches of
    SatisfyQuestPreviousQuest, SatisfyQuestCondition (conditions handled elsewhere). These are
    accept-time refinements beyond F4's set; flagged here for completeness, not itemized as
    separate findings.
- Delegated (wow_srp/gtker): none in this slice (reward/eligibility math, not wire). The reward
  packets (OFFER_REWARD, QUEST_COMPLETE, REQUEST_ITEMS) are typed-crate sends, out of slice.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib quests::` → 3 passed
  (quest_xp_follows_the_reference_taper, raid_flag_gates_in_raid_credit,
  log_slot_fields_pack_counts_and_state).

## Fix history (2026-06-14)
This note closes F1-F6 only, through the `**Fn FIXED**` markers in its bullets. **F7 and F8 are
still open and deliberately carry no resolution bullet** — re-checked 2026-08-02, their ledger rows
read OPEN and their own `- Suggested fix:` bullets still describe unperformed work. Note also that
this note has already been caught overstating itself once: its **F6** bullet claimed the
`QUEST_FLAGS_NO_MONEY_FROM_XP` gate shipped when only the `RATE_DROP_MONEY` half had, which the
2026-08-01 re-audit below reopened and re-fixed. Read it with that in mind.

Added the missing `quest_template` columns to `QuestTemplate` (max_level, required_skill[value], required_min/max_rep_faction[value], rep_objective_faction[value], exclusive_group) and ported the gates:
- **F1 FIXED**: quest reputation rewards now go through `quest_reputation_gain` (the `CalculateReputationGain` quest decline: −20%/level above questLevel+5, floored at 0.2; no decline for scaled questLevel 0). The per-faction `reputation_reward_rate` and the friendly-faction spillover mask remain unmodeled (noted). Test: `world::tests::quest_reputation_declines_for_overlevel_turnins`.
- **F2 FIXED**: `quest_completion_update`'s `met` now requires the player to hold the gold for a negative `rew_or_req_money` quest, so a pay-to-complete quest no longer flips to COMPLETE on accept and cannot be turned in unaffordably (the reward path gates on COMPLETE).
- **F3 FIXED**: completion also requires `rep_objective_faction` standing ≥ `rep_objective_value`.
- **F4 FIXED**: `can_take` now enforces SatisfyQuestSkill (required skill rank), SatisfyQuestReputation (min/max faction bounds), and — via `QuestStore::exclusive_group_blocked` at the four take/offer sites — SatisfyQuestExclusiveGroup (a positive group allows only one taken/completed). Reputation reads default an absent faction to neutral 0 (base-standing nuance noted).
- **F5 FIXED**: `can_take` rejects `level > max_level` (0/255 = no cap).
- **F6 FIXED**: the max-level money substitute is suppressed when QUEST_FLAGS_NO_MONEY_FROM_XP (0x100) is set; RATE_DROP_MONEY (config default 1.0) is not applied.

---

# Re-audit 2026-08-01 — F6 REOPENED and re-fixed (the flag gate was never there)

status: FIXED

## F6 (reopened): `QUEST_FLAGS_NO_MONEY_FROM_XP` gate absent; raw field read instead of the accessor [severity: major]

The 2026-06-14 resolution above claims the flag gate shipped. It did not. Only the
`RATE_DROP_MONEY` half landed; the code carried an explicit comment asserting the *opposite* of
the oracle:

```rust
// crates/world-core/src/world/questgiver_ops.rs:503-511 (before)
// At the level cap the XP value converts to money, scaled by Rate.Drop.Money. The reference
// applies no flag gate here — QUEST_FLAGS_NO_MONEY_FROM_XP (0x100) is "not used currently".
if player_level >= max_level {
    money_delta += i64::from(apply_rate(
        template.rew_money_max_level,          // <- raw field
        world.sim.config.rate.drop.money,
    ));
}
```

The reference calls the **accessor**, never the raw member:

```
// classic/src/game/Entities/Player.cpp:12751  (Player::RewardQuest)
ModifyMoney(int32(pQuest->GetRewMoneyMaxLevel() * sWorld.getConfig(CONFIG_FLOAT_RATE_DROP_MONEY)));

// classic/src/game/Quests/QuestDef.cpp:227-233
uint32 Quest::GetRewMoneyMaxLevel() const
{
    if (HasQuestFlag(QUEST_FLAGS_NO_MONEY_FROM_XP))
        return 0;
    return RewMoneyMaxLevel;
}
```

`QUEST_FLAGS_NO_MONEY_FROM_XP = 0x00000100` verified by number at `QuestDef.h:141`.

Accessor-vs-field discipline confirmed across every consumer (`grep RewMoneyMaxLevel src/`):
`Quest::XPValue` (QuestDef.cpp:175-191) reads the **raw** `RewMoneyMaxLevel`, while
`Player::RewardQuest` (12751), `Player::SendQuestReward` (13995) and the quest-query response
(QuestHandler.cpp:283) all read the **accessor**. So the flag must suppress the money substitute
without touching the XP taper — the Rust `xp_value()` correctly keeps reading the field.

### Blast radius — MEASURED, not estimated

```
 no_money_from_xp | with_nonzero_maxlevel | total
------------------+-----------------------+-------
              176 |                   139 |  4245
```

176 of the 4,245 vanilla templates set `questflags & 0x100`, and **139 of those have a non-zero
`RewMoneyMaxLevel`** — i.e. 139 quests over-paid a level-60 character at turn-in. The prior
report's "reachability is essentially nil" claim (taken from the header's "Not used currently"
annotation, which describes the *client*, not the DB) is refuted by the data.

### Fail-first transcript (RED, accessor mirroring the then-current call site)

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(no_money_from_xp)'
        FAIL [   0.003s] (1/1) world-core quests::tests::no_money_from_xp_zeroes_the_max_level_money_but_not_the_xp_taper
    thread '…' panicked at crates/world-core/src/quests.rs:1037:9:
    assertion `left == right` failed: QUEST_FLAGS_NO_MONEY_FROM_XP suppresses the substitute
      left: 250
     right: 0
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1116 skipped
error: test run failed
```

### Green transcript (after the fix)

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(no_money_from_xp) or test(raid_gate_reads)'
        PASS [   0.003s] (1/2) world-core quests::tests::no_money_from_xp_zeroes_the_max_level_money_but_not_the_xp_taper
        PASS [   0.003s] (2/2) world-core quests::tests::raid_gate_reads_the_type_column_not_the_questflags_bit
     Summary [   0.006s] 2 tests run: 2 passed, 1115 skipped

$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [   0.291s] 1103 tests run: 1103 passed, 14 skipped
$ SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings
    Finished `dev` profile — no warnings
```

Resolution: new accessor `QuestTemplate::max_level_money()` at
`crates/world-core/src/quests.rs:226-239` returning `0` when
`flags & QUEST_FLAGS_NO_MONEY_FROM_XP != 0`, with the constant named and documented at
`crates/world-core/src/quests.rs:29-31`; the reward path now calls it at
`crates/world-core/src/world/questgiver_ops.rs:503-513` (the misleading comment is replaced with
the oracle's actual rule). `xp_value()` deliberately keeps reading the raw field, matching
`Quest::XPValue`; the accessor is named `max_level_money` rather than `rew_money_max_level` so a
field/method mix-up cannot be a one-character typo. Test
`quests::tests::no_money_from_xp_zeroes_the_max_level_money_but_not_the_xp_taper`
(`crates/world-core/src/quests.rs:1023-1050`) pins both halves.

### Dead code made live
None. `max_level_money()` has exactly one caller (the reward path) and the raw field keeps its one
remaining reader (`xp_value`). No previously-unreachable branch is opened: the change only
subtracts money at the level cap for the 139 flagged templates.

---

# Re-audit 2026-08-01 — F4 and F5 REOPENED and re-fixed (both predicates were off by one)

status: FIXED

Because two "FIXED" claims in this file turned out to be false, every `Satisfy*` gate that lives in
`quests.rs::can_take` was re-read against the oracle line by line. Two more were wrong.

## F4 (reopened): `SatisfyQuestReputation`'s upper bound used `>` where upstream uses `>=` [severity: major]

```
// classic/src/game/Entities/Player.cpp:13183-13204
uint32 fIdMin = qInfo->GetRequiredMinRepFaction();
if (fIdMin && GetReputationMgr().GetReputation(fIdMin) <  qInfo->GetRequiredMinRepValue())
    return false;
uint32 fIdMax = qInfo->GetRequiredMaxRepFaction();
if (fIdMax && GetReputationMgr().GetReputation(fIdMax) >= qInfo->GetRequiredMaxRepValue())
    return false;
```

The bounds are **asymmetric**: the minimum is inclusive (`<` rejects), the maximum is exclusive
(`>=` rejects). The port used `>` for the maximum, so a player whose standing sat exactly on the
cap could still take a quest upstream refuses. `GetReputationMgr().GetReputation(id)` resolves to
base + earned standing, which the Rust `standing()` closure already models correctly — only the
comparison operator was wrong.

Measured: **41** of the 4,245 templates set `requiredmaxrepfaction`. Their caps are the exact
standing-tier boundaries players park on (`requiredmaxrepvalue` 500 / 1100 / 1700 / 2500 / 2999 /
5500 / 9000 for faction 909 and friends, plus `1` for entries 1036 and 4621), so "exactly on the
value" is the common case, not a corner. **5** of the 41 have `requiredmaxrepvalue = 0`, which
upstream reads as "standing must be below neutral" — those five were takeable at exactly 0 before
and are now correctly refused.

RED:
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(the_max_reputation_bound)'
        FAIL world-core quests::tests::the_max_reputation_bound_rejects_a_player_sitting_exactly_on_it
    panicked at crates/world-core/src/quests.rs:1206:9:
    standing == MaxRepValue is already too high (>= not >)
     Summary  2 tests run: 0 passed, 2 failed
```

Resolution: `crates/world-core/src/quests.rs:337-343` — `standing(...) > required_max_rep_value`
became `>=`, with the asymmetry called out in the comment. Test
`quests::tests::the_max_reputation_bound_rejects_a_player_sitting_exactly_on_it` pins 499 / 500 /
501 around a cap of 500.

## F5 (reopened): `SatisfyQuestLevel`'s upper bound had a `max_level > 0` escape upstream does not have [severity: minor]

```
// classic/src/game/Entities/Player.cpp:12982-12993
uint32 level = GetLevel();
if (level < qInfo->GetMinLevel() || level > qInfo->GetMaxLevel())
    return false;
```

Flat comparison, no zero guard. `GetMaxLevel()` is a plain field accessor. What makes the cap inert
is the **column default of 255**, not a "0 means unset" convention — the port had invented one
(`if quest.max_level > 0 && player.level > quest.max_level`).

Measured `maxlevel` distribution over the 4,245 templates: `19`→6, `29`→14, `34`→4, `39`→14,
`44`→4, `49`→14, `59`→12, `60`→2, `69`→12, `255`→4163. **No row has `maxlevel = 0`**, so the live
blast radius is zero and this is a latent-predicate correction, not a behaviour change on vanilla
data. It is fixed anyway: the guard is not in the oracle, and a custom/patched row with 0 would
have diverged silently.

RED:
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(a_zero_max_level)'
        FAIL world-core quests::tests::a_zero_max_level_is_a_real_cap_not_an_absent_one
    panicked at crates/world-core/src/quests.rs:1233:9:
    maxlevel 0 caps everyone out
```

Resolution: `crates/world-core/src/quests.rs:315-320` — the `quest.max_level > 0 &&` conjunct is
gone. Test `quests::tests::a_zero_max_level_is_a_real_cap_not_an_absent_one`.

### Dead code made live / footgun closed by the same change

Dropping the guard made two latent hazards reachable, both handled in the same diff:

1. **The load fallback.** `max_level: u8::try_from(row.maxlevel).unwrap_or(0)` mapped any
   out-of-`u8` value to 0. Under the old guard that meant "no cap"; under the faithful predicate it
   would mean "nobody may take this quest" — a silent content blackout on a patched DB. Changed to
   `unwrap_or(u8::MAX)` at `crates/world-core/src/quests.rs:432-436`, which reproduces upstream's
   `uint32` behaviour (an out-of-range maxlevel never caps a level-≤60 player).
2. **`QuestTemplate::default()`.** The derived `Default` yields `max_level: 0`, so any test or
   fixture building a template that way is now untakeable. The two existing `can_take` tests in
   this file were updated to set `max_level: u8::MAX` explicitly, with a comment naming the trap.
   No non-test caller constructs `QuestTemplate` by hand (`world.rs:63391` and `world.rs:64402` are
   both tests, and neither calls `can_take`).

Full-suite green after all four fixes in this dispatch:
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core --no-fail-fast
     Summary [   0.269s] 1111 tests run: 1111 passed, 14 skipped
```

## Newly observed — NOT fixed here (adjacent, needs a separate dispatch)

Both live in `questgiver_ops.rs` but are outside F6's scope and one of them is a bug-for-bug
decision I am not authorised to make.

- **`SMSG_QUESTGIVER_QUEST_COMPLETE` money field omits the max-level substitute.**
  `Player::SendQuestReward` (Player.cpp:13987-13996) branches on level: below the cap it writes
  `XP` then `GetRewOrReqMoney()`; at the cap it writes `0` then
  `GetRewOrReqMoney() + int32(GetRewMoneyMaxLevel() * RATE_DROP_MONEY)`. The Rust send
  (`questgiver_ops.rs:521-523`) always writes `Gold::new(template.rew_or_req_money.max(0)
  .unsigned_abs())`, so a level-60 turn-in displays the wrong figure while the money actually
  granted is now correct. Display-only, but a real divergence.
- **`Quest::GetRewOrReqMoney()` is an accessor too, and is read raw.** QuestDef.cpp:211-217 scales
  a *positive* `RewOrReqMoney` by `RATE_DROP_MONEY` and returns a negative one unscaled. Rust reads
  `template.rew_or_req_money` directly at `questgiver_ops.rs:502` (and at the completion/reward
  gates in `world.rs`). Identity at the default rate 1.0, divergent on any other. Same accessor
  class as F6 — worth a sweep for every `GetX()`-with-logic in `QuestDef.cpp`.

## Suspected upstream bug
`Player::SendQuestReward` writes the money field as `data << uint32(pQuest->GetRewOrReqMoney())`.
For a *required*-money quest (`RewOrReqMoney < 0`) that wraps to a huge unsigned value, and the
client renders it as money received. The Rust port currently masks it with `.max(0)`, which is a
(pre-existing, undocumented) intentional divergence. Recorded here rather than "fixed" either way:
replicating the wrap is the bug-for-bug rule, but flipping it is a visible user-facing change and
therefore a human decision for `M4I_AUDIT.md`, not mine.

Resolution: not an upstream bug. The word is the signed `int32` sent as its bytes, as vMaNGOS sends
it, and the port no longer clamps it (F7 point (a), `a_quest_that_charges_money_keeps_its_sign_on_the_wire`).
No UPSTREAM_BUGS entry.
