# Triage — quest surface

Triaged 2026-08-01 at `ae9ccf1a`. Oracle `../mangos-classic`
@ `2137d9922` (verified). Reachability measured against the live `vanilla` schema
(`PGPASSWORD=mangos psql -X -q -h 127.0.0.1 -U mangos -d mangos`), 4245 `quest_template` rows.

Scope: `reports/parity/quests__QuestHandler.md`, `quests__Player_quest.md`,
`quests__Quest_reward_math.md` — 13 findings.

---

## 1. Why `e2e::deathknell_turn_in_quest_completes` went green

**Two commits, both test-side. No server-side change closed it.**

### `a27ae5c2` — 2026-08-01 11:25 — `fix(quests): stop clamping negative quest reward money away`

Touches `bin/vanilla-world/src/e2e.rs` and `crates/world-core/src/world.rs`. The part that made the
test green is the **e2e edit**: it deletes the `CMSG_QUESTGIVER_QUERY_QUEST { guid: sarvis, quest_id:
FOLLOW_UP }` that the test sent after choosing its reward.

Turning in 363 auto-opens 364 (`quest_template.nextquestinchain = 364`, and `creature_questrelation`
carries `(1569, 364)`), faithful to `HandleQuestgiverChooseRewardOpcode` -> `GetNextQuest` ->
`SendQuestGiverQuestDetails`. The server had therefore already pushed the details frame; the extra
query queued a **second identical frame** that `recv_raw_until` matched-and-left, and the next typed
`recv_until` swallowed it.

The panic was in the **reader, not our bytes**. Confirmed at
`~/.cargo/registry/.../wow_world_messages-0.3.0/src/util/functions/base.rs:4-17`:

```rust
const CSTRING_LARGEST_ALLOWED: usize = 256;
...
while byte != 0 && count != CSTRING_LARGEST_ALLOWED { v.push(byte); byte = read_u8_le(r)?; count += 1; }
```

The loop exits at 256 bytes **without having consumed the terminator**, so a longer CString desyncs
the reader by `len - 256`. Quest 364's `details` is 401 bytes, walking the reader 145 bytes into
`objectives` ("Shadow Priest Sarvis...") where `read_bool_u32` saw `"Shad"` and panicked with
`invalid integer for bool: 1684105299`. (`1684105299` = `0x64616853` = `"Shad"`. F5's report writes
it as `0x64617453` / `"Stad"`; that transcription is wrong and chasing it was a dead end — no such
string exists in the world DB. a27ae5c2's message records the same correction.)

The commit's *server-side* half is a genuine, separate parity fix that the byte-verify turned up:
`send_offer_reward` was clamping with `.max(0).unsigned_abs()` where `GossipDef.cpp:502` writes
`data << uint32(pQuest->GetRewOrReqMoney())` — the signed value reinterpreted, sign bit intact. Now
correct at `crates/world-core/src/world.rs:17468`:
`money_reward: Gold::new(template.rew_or_req_money.cast_unsigned())`. 69 classic quests carry a
negative `reworreqmoney`. This fixed a real bug but was **not** what unblocked the test.

### `fc3ea7d2` — 2026-08-01 12:36 — `test(e2e): drain the whole creature burst before moving on`

The second, flaky failure mode (`"the warrior trainer should appear behind the church"`, which the
BURNDOWN note correctly flagged when reopening F5 on 2026-08-01). `MapState::refresh` latches a
create into `sim.visible` exactly once and emits out of a randomly-ordered `HashSet`; Sarvis, Joshua
Kien and Dannal Stern all sit inside the same 100 yd bubble, so returning the moment Sarvis appeared
left the other two creates on the socket for an unrelated `recv_until` to discard. The test now
drains all three (`bin/vanilla-world/src/e2e.rs:4312-4344`) and never waits for the trainer create
again.

Both commits are ancestors of the sweep commit `91785a51` (`git merge-base --is-ancestor` = YES for
both), which is why the 2026-08-01 baseline saw it green.

### Is F5's claim closed?

**Its stated cause is refuted; the finding is not closed.**

- The stated cause — *"the typed model's field order or widths do not match the frame"* — is wrong.
  `DISPATCH_COVERAGE_OPCODES#F20` already showed the `SMSG_QUESTGIVER_OFFER_REWARD` layout is
  identical to `GossipDef.cpp:432-505`, and a27ae5c2's byte-verify against the oracle confirmed it
  (the only delta found was the money sign, now fixed). The decode failure was a third-party
  **reader** bug on a *different* opcode (`SMSG_QUESTGIVER_QUEST_DETAILS`), and the server's bytes
  were correct throughout.
- But F5's suggested fix was *"byte-verify the emitted frame against the C++ oracle"* for **both**
  frames it named. Only `SendQuestGiverOfferReward` was verified. Byte-verifying the second one
  (`SendQuestGiverQuestComplete`, actually emitted by `Player::SendQuestReward`, Player.cpp:13979 —
  F5's `GossipDef.cpp` cite for that symbol is itself wrong) turns up three live divergences today.
  See the F5 section below.

**The E2E_BASELINE attribution was the thing that was wrong**: the test was never blocked by a
server defect, and neither of the two commits that fixed it touched the emit path the finding named.
`reports/parity/E2E_BASELINE.md:27-31` can now say so.

Residual scope from the same investigation that belongs to *other* ids and is **still open**, not
verdicted here:

- `DISPATCH_COVERAGE_OPCODES#F20` — `offer_reward_message` still hardcodes `emotes: Vec::new()`
  (`crates/world-core/src/world.rs:17462-17465`); `QuestTemplate` has no `offerrewardemote*` columns.
- `DISPATCH_COVERAGE_OPCODES#F19` — no `crates/wire` reader and no golden byte test for either quest
  frame; the harness still decodes with the model whose CString reader caps at 256.

---

## 2. Findings

### `quests__QuestHandler#F1` — cast objectives (`ReqSpellCast`) not modelled — **FIXED**

- C++: `Player.cpp:13702` `if (qInfo->ReqSpell[j] != 0) continue;` inside `KilledMonsterCredit`;
  the cast path is `Player::CastedCreatureOrGO` (Player.cpp:13729).
- Rust: `crates/world-core/src/quests.rs:145` `pub req_spell: [u32; QUEST_OBJECTIVES_COUNT]`, loaded
  from `reqspellcast1..4` at `quests.rs:392` (SELECT) and `quests.rs:485-490` (mapping). The gate is
  a single symmetric predicate at `crates/world-core/src/world.rs:52129`:
  `if required_entry == entry && req_spell == cast_spell && u32::from(have) < required_count` —
  a kill passes `cast_spell = 0` so it credits only plain objectives, a cast credits only the
  objective whose `ReqSpellCast` matches. `group_cast_credit` (`world.rs:52028`) is live, called
  from `world.rs:25698`, and carries the `!original_caster && !SHARABLE` skip at `world.rs:52110`.
- Reachability: 13 `quest_template` rows carry a non-zero `reqspellcast1..4`.

### `quests__QuestHandler#F2` — `xp_value` at `quest_level == 0` — **FIXED**

- C++: `QuestDef.cpp:171-207` `Quest::XPValue` — `qLevel == 0` matches no band, `fullxp` stays 0,
  `ceilf(0) == 0`.
- Rust: `crates/world-core/src/quests.rs:246` `0 => return 0,` as the first arm of the band match.
  Bands 61/62/63/64 are also split into explicit arms (`quests.rs:247-252`), so only `>= 65` takes
  `base / 6.0` — matching the C++ `qLevel >= 65` band, which the original `_` arm got wrong too.

### `quests__QuestHandler#F3` — repeatable auto-complete dialog icon — **OPEN (partial)**

Half fixed. The COMPLETE arm is correct at `crates/world-core/src/world.rs:45474-45478`:
`if quest.is_repeatable() && quest.method != 2 { REWARD_REP } else { REWARD2 }`.

The involved-relation auto-complete arm is **untouched**, `world.rs:45481-45483`:

```rust
_ if quest.is_auto_complete() && self.quest_offer_available(player, quest) => {
    quests::dialog::AVAILABLE
}
```

`QuestHandler.cpp:680-681` reads
`dialogStatusNew = pQuest->IsRepeatable() ? DIALOG_STATUS_REWARD_REP : DIALOG_STATUS_AVAILABLE;`.

Constants re-verified against `QuestDef.h:103-111`: NONE 0, UNAVAILABLE 1, CHAT 2, INCOMPLETE 3,
REWARD_REP 4, AVAILABLE 5, REWARD2 7 — all match `quests.rs:37-49` exactly. `is_repeatable`
(`quests.rs:187`, `special_flags & 0x1`) matches `QuestDef.h:150` `QUEST_SPECIAL_FLAG_REPEATABLE =
0x001`; `is_auto_complete` (`quests.rs:218`, `method == 0`) matches `QuestDef.h:248`
`IsAutoComplete() { return !QuestMethod; }`.

Observable because AVAILABLE (5) > REWARD_REP (4) and the fold is `status.max(new)`: the wrong
involved-branch value wins even though the giver branch (`world.rs:45505`) already emits REWARD_REP,
so a repeatable auto-complete shows the bright `!` instead of the blue `?`.

Reachability (measured): 319 quests across 159 NPCs —
`select count(distinct q.entry), count(distinct r.id) from vanilla.quest_template q join
vanilla.creature_involvedrelation r on r.quest=q.entry where q.method=0 and (q.specialflags & 1)<>0`
= `319 | 159`. Includes "Give Gerard a Drink" (16), "Stranglethorn Fever" (349), the mount-exchange
quests (7673-7678).

Fix lands in **`crates/world-core/src/world.rs`** — CONTENDED file, one line.

### `quests__QuestHandler#F4` — kill credit raid restriction — **OPEN (partial: the gate reads the wrong column)**

The gate exists — `crates/world-core/src/world.rs:52106-52108`:
`if in_raid && !template.is_allowed_in_raid() { continue; }`, matching Player.cpp:13690's
`(!GetGroup() || !GetGroup()->IsRaidGroup() || qInfo->IsAllowedInRaid())`.

But the predicate reads the **wrong source**. `crates/world-core/src/quests.rs:194-196`:

```rust
pub fn is_allowed_in_raid(&self) -> bool {
    self.flags & 0x40 != 0
}
```

with a doc comment naming `QUEST_FLAGS_RAID = 0x40`. Upstream `QuestDef.cpp:219-225` is:

```cpp
bool Quest::IsAllowedInRaid() const
{
    if (Type == QUEST_TYPE_RAID)   // QuestDef.h:121 — QUEST_TYPE_RAID = 62
        return true;
    return sWorld.getConfig(CONFIG_BOOL_QUEST_IGNORE_RAID);
}
```

It reads the `type` column, not a flag. `QuestDef.h:137` annotates `QUEST_FLAGS_RAID = 0x00000040`
as **"Not used currently"** — nothing in `src/game` reads it. Both pieces the correct predicate
needs are already present and dead: `QuestTemplate::quest_type` is loaded
(`quests.rs:179` decl, `quests.rs:544` `quest_type: row.r#type.unsigned_abs()`) and is read
**nowhere** (`rg quest_type crates/` returns only those two lines); `config.quests.ignore_raid`
exists at `crates/world-core/src/config.rs:769` (default `false`, `config.rs:777`, matching
`World.cpp:679` `setConfig(CONFIG_BOOL_QUEST_IGNORE_RAID, "Quests.IgnoreRaid", false)`) and is also
read nowhere.

Reachability (measured): the two sets genuinely differ — 304 rows have `type = 62`, 389 have
`questflags & 64`, only 182 have both. Restricted to the 378 quests with a kill/cast objective
(the only place the gate fires): **0 wrongly denied, 26 wrongly granted**. All 26 are battleground
quests where players *are* in a raid group — Alterac Valley (7081/7082 Graveyards, 7101/7102 Towers
and Bunkers, 7122/7124 Capture a Mine, 7281/7282 Brotherly Love, 7301/7302 Fallen Sky Lords,
7367/7368 Defusing the Threat) and Arathi Basin (8105-8171 "The Battle for Arathi Basin!"), plus
8606 Decoy!, 9165 Writ of Safe Passage, 9419/9422/9664/9665. Upstream denies credit for all of
these in a raid; the port grants it. (Upstream's behaviour here looks like a design wart, but
bug-for-bug fidelity is the rule — match it.)

Resolution: the type-only gate was ported, then found to be an upstream bug and fixed: the gate now
admits the type OR `QUEST_FLAGS_RAID`, as vMaNGOS does, so the 26 quests above get credit in their
battleground raid again. Filed in `docs/porting/UPSTREAM_BUGS.md` (Battleground quests carrying
`QUEST_FLAGS_RAID` get no credit in a raid).

Fix lands in **`crates/world-core/src/quests.rs`** — uncontended, ~3 lines
(`self.quest_type == 62 || ignore_raid`, threading the config through the one call site).

### `quests__QuestHandler#F5` — quest turn-in frame — **OPEN (stated cause refuted; re-aimed at `SendQuestReward`)**

See section 1 for the decode half: refuted, and the e2e is green for reasons unrelated to the
server. The negative-money clamp that the byte-verify found on `SendQuestGiverOfferReward` is fixed
at `world.rs:17468`.

The second frame F5 named was never byte-verified. `Player::SendQuestReward` (Player.cpp:13979-14006)
against `crates/world-core/src/world/questgiver_ops.rs:516-533` — **three live divergences**:

1. **`unknown` is the wrong constant.** Player.cpp:13985 `data << uint32(0x03);`. Rust
   `questgiver_ops.rs:518` `unknown: 0,`. The gtker model's own doc comment
   (`smsg_questgiver_quest_complete.rs:20`) reads *"cmangos/vmangos/mangoszero: set to 0x03"*.
   Reachability: **every** turn-in, 4245 quests.
2. **The money field clamps negatives away.** Player.cpp:13990
   `data << uint32(pQuest->GetRewOrReqMoney());` — signed, reinterpreted. Rust
   `questgiver_ops.rs:521` `money_reward: Gold::new(template.rew_or_req_money.max(0).unsigned_abs())`.
   This is exactly the bug a27ae5c2 fixed on the *offer* frame (`.cast_unsigned()`, world.rs:17468)
   and left in place on the *complete* frame. Reachability: 69 quests with `reworreqmoney < 0`.
3. **The at-cap money substitution never reaches the frame.** Player.cpp:13993-13996: at
   `GetLevel() >= MAX_PLAYER_LEVEL` upstream writes XP `0` and money
   `GetRewOrReqMoney() + int32(GetRewMoneyMaxLevel() * RATE_DROP_MONEY)`. Rust computes exactly that
   into `money_delta` and *credits* it (`questgiver_ops.rs:502-513`) but the packet always carries
   the plain `rew_or_req_money.max(0)`, so a level-60 player is paid gold the completion frame
   reports as 0. Reachability: 3493 quests with `rewmoneymaxlevel > 0`.

Not a defect (checked): the item list. C++ loops `GetRewItemsCount()` over `RewItemId[]`, which
would emit `(0,0)` pairs for a sparse array; the Rust filters. `select count(*) from
vanilla.quest_template where rewitemid1=0 and (rewitemid2<>0 or rewitemid3<>0 or rewitemid4<>0)`
= **0**, so no row can distinguish them.

Fix lands in **`crates/world-core/src/world/questgiver_ops.rs`** — uncontended.

### `quests__Player_quest#F1` — quest reputation reward — **FIXED**

- C++: `Player.cpp:6366-6443` `CalculateReputationGain` (`REPUTATION_SOURCE_QUEST` arm) +
  `Player.cpp:6494-6512` `RewardReputation(Quest const*)`.
- Rust: `crates/world-core/src/world/reputation_state.rs:295-324` `quest_reputation_gain` carries
  every term — the `quest_level + 5` threshold with 20 %/level decline floored at
  `low_level_rate` (`reputation_state.rs:313-317`), the per-faction `quest_rate` with its
  `if source_rate <= 0.0 { return 0; }` disable (`reputation_state.rs:308-310`), the global
  `Rate.Reputation.Gain` and the `SPELL_AURA_MOD_REPUTATION_GAIN` bonus
  (`reputation_state.rs:324`). Call site `crates/world-core/src/world/questgiver_ops.rs:586-597`
  feeds `reputation.reward_rate.get(faction).quest_rate`, and the spillover mask is honoured at
  `questgiver_ops.rs:601-604`:
  `if template.reputation_spillover_mask & (1 << index) != 0 { set_one_faction_reputation } else { modify_reputation }`,
  matching `noSpillover = (GetReputationSpilloverMask() & (1 << i)) != 0`.
  Column loaded at `quests.rs:378`/`quests.rs:427`.
- The `quest_level == 0` case is equivalent, not divergent: upstream substitutes the player's level
  via `GetQuestLevelForPlayer`, so `threshold = playerLevel + 5` never trips; Rust skips the decline.

### `quests__Player_quest#F2` — required-money precondition — **FIXED (both halves)**

- Completion gate: `crates/world-core/src/world.rs:52296-52297`
  `let money_met = template.rew_or_req_money >= 0 || u64::from(player.money) >= u64::from(template.rew_or_req_money.unsigned_abs());`
  folded into `let met = kills_met && items_met && explored_met && money_met && rep_met;`
  (`world.rs:52310`) — matching `Player.cpp:12434-12438`.
- Reward re-check: `crates/world-core/src/world/questgiver_ops.rs:358-362`
  `if template.rew_or_req_money < 0 && player.money < u32::try_from(-i64::from(template.rew_or_req_money)).unwrap_or(0) { return; }`
  — matching `Player.cpp:12493-12494`. This also closes `quests__Quest_reward_math#F1`.
- Reachability: 69 quests with `reworreqmoney < 0`.

### `quests__Player_quest#F3` — reputation-objective completion gate — **FIXED**

- C++: `Player.cpp:12441-12442`
  `return !(repFacId && GetReputationMgr().GetReputation(repFacId) < qInfo->GetRepObjectiveValue());`
- Rust: fields at `quests.rs:82-84`, loaded at `quests.rs:424-425`; the gate is
  `crates/world-core/src/world.rs:52301-52309` `rep_met`, and it correctly compares the **total**
  standing — `faction_base_standing(faction, race, class) + earned >= rep_objective_value` — not the
  earned remainder. The re-evaluation hook `reputation_changed` (`world.rs:52206-52226`) re-runs
  `quest_completion_update` for every log slot whose objective names the changed faction, so the
  quest flips to COMPLETE the moment the standing is reached.
- Reachability: 144 quests with `repobjectivefaction <> 0`.

### `quests__Player_quest#F4` — SatisfyQuestSkill / Reputation / ExclusiveGroup — **FIXED (all three)**

- Skill: `quests.rs:302-311` — looks up `player.skills` for `quest.required_skill` and rejects
  `value < quest.required_skill_value`, matching `Player.cpp:12948-12966`. 142 quests carry
  `requiredskill <> 0`.
- Reputation bounds: `quests.rs:315-326` — min and max, again against base + earned standing,
  matching `Player.cpp:13183-13204`.
- Exclusive group: `quests.rs:698-713` `exclusive_group_blocked` — `if quest.exclusive_group <= 0
  { return false }` then any sibling in `completed_quests` or in the log blocks, matching
  `Player.cpp:13234-13275` (positive groups only, started-or-completed). The reverse index is built
  at `quests.rs:627-635`. 308 quests carry `exclusivegroup > 0`.
- All three are on the **accept** path, not just the offer listing:
  `questgiver_accept_quest` gates on `world.quest_offer_available(player, &template)`
  (`questgiver_ops.rs:161`), which is `MapData::quest_offer_available`
  (`crates/world-core/src/world/map_data_reads.rs:3836-3848`) = `can_take` AND `quest_condition_ok`
  AND `!previous_quest_blocked` AND `!exclusive_group_blocked` AND `!chain_blocked` AND
  `quest_event_open`.

### `quests__Player_quest#F5` — `SatisfyQuestLevel` upper bound — **FIXED**

- C++: `Player.cpp:12982-12993` rejects `level < MinLevel || level > MaxLevel`.
- Rust: `crates/world-core/src/quests.rs:298-300`
  `if quest.max_level > 0 && player.level > quest.max_level { return false; }`; field at
  `quests.rs:64`, loaded at `quests.rs:417`.
- The `max_level > 0 &&` guard is inert rather than divergent: `select count(*) from
  vanilla.quest_template where maxlevel = 0` = **0**. 4163 rows carry the 255 default and
  **82 rows carry a real cap** (29/39/49/59/69/34/44/19/60), which is where this now bites.

### `quests__Player_quest#F6` — at-cap money substitution — **OPEN (partial: `RATE_DROP_MONEY` fixed, the flag gate is not, and the comment mis-states the oracle)**

`RATE_DROP_MONEY` is now applied — `crates/world-core/src/world/questgiver_ops.rs:506-511`:
`money_delta += i64::from(apply_rate(template.rew_money_max_level, world.sim.config.rate.drop.money));`

The `QUEST_FLAGS_NO_MONEY_FROM_XP` gate is **not**, and the code comment immediately above it
(`questgiver_ops.rs:503-505`) asserts the opposite of the oracle:

> `// The reference applies no flag gate here — QUEST_FLAGS_NO_MONEY_FROM_XP (0x100) is "not used currently".`

The reference does apply it, inside the accessor. `QuestDef.cpp:227-233`:

```cpp
uint32 Quest::GetRewMoneyMaxLevel() const
{
    if (HasQuestFlag(QUEST_FLAGS_NO_MONEY_FROM_XP))
        return 0;
    return RewMoneyMaxLevel;
}
```

and `Player.cpp:12751` calls the accessor:
`ModifyMoney(int32(pQuest->GetRewMoneyMaxLevel() * sWorld.getConfig(CONFIG_FLOAT_RATE_DROP_MONEY)));`.
The Rust reads the raw `template.rew_money_max_level`. `QUEST_FLAGS_NO_MONEY_FROM_XP = 0x00000100`
verified at `QuestDef.h:141`.

The header's "Not used currently" annotation — which the original finding leaned on to call
reachability "essentially nil" — is about the *client*, not the data. Measured: **176 rows carry
`questflags & 256`, 139 of them with `rewmoneymaxlevel > 0`** — including Corrupted Windblossom
(996/998/1514, 330 each), Corrupted Songflower (2523), Chen's Empty Keg (822, 585),
Kum'isha's Endeavors (2522, 3390), Bailor's Ore Shipment (1655), Azure Templar (8737). These are
repeatable level-60 turn-ins: exactly the quests where the at-cap substitution fires. A capped
player is paid gold upstream pays zero for.

Note that `Quest::XPValue` (`QuestDef.cpp:174`) reads the raw member `RewMoneyMaxLevel`, **not** the
accessor — so `quests.rs:240-243` using the raw field for XP is correct. Only the max-level money
substitution must go through the gated accessor.

Adjacent, untracked, same accessor family and same file — worth doing in the same pass:
`Quest::GetRewOrReqMoney()` (`QuestDef.cpp:211-217`) scales **positive** money by
`RATE_DROP_MONEY`; no Rust path does (`questgiver_ops.rs:502` credit, `questgiver_ops.rs:521` and
`world.rs:17468` packets, `quests.rs:895` details body). Inert at the default rate of 1.0, so it is
a config-fidelity gap rather than a live break.

Fix lands in **`crates/world-core/src/world/questgiver_ops.rs`** (optionally with a
`rew_money_max_level()` accessor in `crates/world-core/src/quests.rs`) — uncontended.

### `quests__Quest_reward_math#F1` — at-cap reward money re-check — **FIXED**

Same code as `quests__Player_quest#F2`'s second half:
`crates/world-core/src/world/questgiver_ops.rs:358-362`, placed after the COMPLETE/auto-complete
status check at `questgiver_ops.rs:350-355` and before any reward is applied — matching
`Player.cpp:12492-12494`. (The report's cited location `world.rs:32196` is stale;
`questgiver_choose_reward` now lives in `crates/world-core/src/world/questgiver_ops.rs`.)

### `quests__Quest_reward_math#F2` — bag-space gate stacking — **FIXED**

- C++: `Player.cpp:12505-12533` `CanRewardQuest(reward, msg)` via `CanStoreNewItem`.
- Rust: `crates/world-core/src/world/questgiver_ops.rs:418-436` — per reward item,
  `let existing_capacity: u32 = player.items.iter().filter(|i| i.entry == item && in_carry(i))
  .map(|i| stack_size.saturating_sub(i.count)).sum();` then
  `slots_needed += count.saturating_sub(existing_capacity).div_ceil(stack_size) as usize;` and
  `if free_slots < slots_needed { return world.inventory_fail(player_guid, inventory::fail::INVENTORY_FULL); }`.
  Partial stacks no longer charge a fresh slot.
- Goes beyond the finding: free slots are counted across the backpack **and every equipped bag**
  (`backpack_free + bag_free`, `questgiver_ops.rs:400-416`), and `in_carry`
  (`questgiver_ops.rs:396-399`) excludes equipped and banked copies from stack capacity.

---

## 3. Batches

Ordered cheapest-and-most-reachable first. Two of the three batches avoid `world.rs` entirely.

### Batch 1 — `crates/world-core/src/world/questgiver_ops.rs` (does NOT need `world.rs`)

Highest reachability in the set; one file, one dispatch.

| finding | change | reach |
|---|---|---|
| `quests__QuestHandler#F5` | `:518` `unknown: 0` -> `unknown: 3` (Player.cpp:13985) | 4245 quests |
| `quests__QuestHandler#F5` | `:521` `money_reward` — drop `.max(0)`, use `.cast_unsigned()` as `world.rs:17468` already does; at `player_level >= max_level` write `rew_or_req_money + apply_rate(rew_money_max_level, rate.drop.money)` per Player.cpp:13993-13996 | 69 + 3493 quests |
| `quests__Player_quest#F6` | `:503-511` gate `rew_money_max_level` on `flags & 0x100` (QuestDef.cpp:229) and correct the comment | 139 quests |

Optional in the same pass: a `QuestTemplate::rew_money_max_level()` accessor in `quests.rs`, and
`RATE_DROP_MONEY` on positive `GetRewOrReqMoney()` (inert at default config).

### Batch 2 — `crates/world-core/src/quests.rs` (does NOT need `world.rs`)

| finding | change | reach |
|---|---|---|
| `quests__QuestHandler#F4` | `:194-196` `is_allowed_in_raid` -> `self.quest_type == 62` (QuestDef.cpp:219-225), with the `config.quests.ignore_raid` fallback (`config.rs:769`, currently dead) threaded through the single call site `world.rs:52107`. `quest_type` is already loaded at `quests.rs:544`. | 26 quests, all AV/AB, raid groups only |

Touching the `world.rs:52107` call site is unavoidable if the config is threaded; keeping
`is_allowed_in_raid()` argument-free (ignoring the config, which defaults `false`) makes this a
**pure `quests.rs`** edit and still fixes all 26 rows. Prefer that if `world.rs` is locked.

### Batch 3 — `crates/world-core/src/world.rs` — **CONTENDED, serialize with other agents**

| finding | change | reach |
|---|---|---|
| `quests__QuestHandler#F3` | `:45481-45483` -> `if quest.is_repeatable() { REWARD_REP } else { AVAILABLE }` (QuestHandler.cpp:680-681) | 319 quests / 159 NPCs |

One line. Everything else in this triage stays out of `world.rs`.

### Not in these batches

`DISPATCH_COVERAGE_OPCODES#F19` (no `crates/wire` reader or golden byte test for the quest frames;
gtker's 256-byte CString cap still desyncs any harness read of a long quest text) and
`DISPATCH_COVERAGE_OPCODES#F20` (offer-reward emotes never sent; `QuestTemplate` lacks the
`offerrewardemote*` columns) carry the remaining scope from the deathknell investigation. Both are
outside this triage's three reports and are left at their current state.

---

```
quests__QuestHandler#F1	fixed	quests.rs:145 `req_spell: [u32; QUEST_OBJECTIVES_COUNT]` loaded from reqspellcast1..4 (quests.rs:392 SELECT, :485-490 map); world.rs:52129 `required_entry == entry && req_spell == cast_spell && u32::from(have) < required_count` — kill passes cast_spell 0 so it credits only plain objectives, matching Player.cpp:13702 `if (qInfo->ReqSpell[j] != 0) continue;`; cast path group_cast_credit at world.rs:52028 called from world.rs:25698, with the !original_caster && !SHARABLE skip at world.rs:52110	13 quest_template rows carry a non-zero reqspellcast1..4 (live vanilla DB). Report's cited world.rs:24858 is stale.
quests__QuestHandler#F2	fixed	quests.rs:246 `0 => return 0,` as the first band arm of xp_value, matching QuestDef.cpp:171-207 where qLevel==0 matches no band and ceilf(0)==0; bands 61/62/63/64 also split into explicit arms at quests.rs:247-252 so only >=65 takes base/6.0	The band split fixed a second, unfiled error in the same match (the old `_` arm swallowed 61..64).
quests__QuestHandler#F3	open	PARTIAL. COMPLETE arm fixed at world.rs:45474-45478 `if quest.is_repeatable() && quest.method != 2 { REWARD_REP } else { REWARD2 }`. REMAINING: the involved-relation auto-complete arm, world.rs:45481-45483 `_ if quest.is_auto_complete() && self.quest_offer_available(player, quest) => quests::dialog::AVAILABLE`, where QuestHandler.cpp:680-681 is `pQuest->IsRepeatable() ? DIALOG_STATUS_REWARD_REP : DIALOG_STATUS_AVAILABLE`. AVAILABLE(5) > REWARD_REP(4) so the wrong value wins the status.max(new) fold. Reach: 319 quests / 159 NPCs — `select count(distinct q.entry), count(distinct r.id) from vanilla.quest_template q join vanilla.creature_involvedrelation r on r.quest=q.entry where q.method=0 and (q.specialflags & 1)<>0`	Constants re-verified: dialog 0..7 vs QuestDef.h:103-111 exact; is_repeatable special_flags&0x1 vs QuestDef.h:150 exact; is_auto_complete method==0 vs QuestDef.h:248 exact. NEEDS crates/world-core/src/world.rs — CONTENDED. One line.
quests__QuestHandler#F4	open	PARTIAL — the gate exists but reads the WRONG COLUMN. world.rs:52106-52108 `if in_raid && !template.is_allowed_in_raid() { continue; }` correctly ports Player.cpp:13690, but quests.rs:194-196 `is_allowed_in_raid` returns `self.flags & 0x40 != 0` where QuestDef.cpp:219-225 `Quest::IsAllowedInRaid` returns `Type == QUEST_TYPE_RAID` (=62, QuestDef.h:121) else config Quests.IgnoreRaid. QuestDef.h:137 annotates QUEST_FLAGS_RAID 0x40 "Not used currently" and nothing in src/game reads it. Both needed pieces are loaded and DEAD: quest_type at quests.rs:179/:544 (rg finds no reader), config.quests.ignore_raid at config.rs:769 default false (matching World.cpp:679, also no reader). Reach: of 378 kill/cast-objective quests, 0 wrongly denied and 26 wrongly granted credit in a raid — 7081/7082/7101/7102/7122/7124/7281/7282/7301/7302/7367/7368 (Alterac Valley), 8105-8171 (Arathi Basin), 8606, 9165, 9419, 9422, 9664, 9665	Fix lands in crates/world-core/src/quests.rs — does NOT need world.rs if is_allowed_in_raid stays argument-free (Quests.IgnoreRaid defaults false, so ignoring it fixes all 26 rows). Set sizes: type=62 -> 304, questflags&64 -> 389, both -> 182.
quests__QuestHandler#F5	open	STATED CAUSE REFUTED, RE-AIMED. The e2e went green on two TEST-side commits, not a server fix: a27ae5c2 removed a redundant CMSG_QUESTGIVER_QUERY_QUEST (turn-in of 363 auto-opens 364 via GetNextQuest->SendQuestGiverQuestDetails, so the query queued a duplicate frame) and fc3ea7d2 drained the whole church create burst. The panic was gtker's reader: base.rs:4-17 read_c_string_to_vec stops at CSTRING_LARGEST_ALLOWED=256 WITHOUT consuming the terminator, desyncing by len-256 on quest 364's 401-byte details; 1684105299 = 0x64616853 = "Shad" (the report's 0x64617453/"Stad" is a wrong transcription). Layout refuted for OFFER_REWARD by DISPATCH_COVERAGE_OPCODES#F20 and by a27ae5c2's byte-verify; the one real emit bug it found is FIXED at world.rs:17468 `Gold::new(template.rew_or_req_money.cast_unsigned())` vs GossipDef.cpp:502. REMAINING: F5's other named symbol was never byte-verified. questgiver_ops.rs:516-533 vs Player::SendQuestReward (Player.cpp:13979-14006) diverges three ways — (1) :518 `unknown: 0` where Player.cpp:13985 writes uint32(0x03), every one of 4245 quests; (2) :521 `money_reward: Gold::new(template.rew_or_req_money.max(0).unsigned_abs())` clamps negatives away where Player.cpp:13990 writes the signed value reinterpreted, 69 quests with reworreqmoney<0 — the identical bug a27ae5c2 fixed on the offer frame and left here; (3) at player_level >= max_level Player.cpp:13993-13996 writes XP 0 and money `GetRewOrReqMoney() + GetRewMoneyMaxLevel()*RATE_DROP_MONEY`, but the Rust frame always carries plain rew_or_req_money.max(0) though money_delta credits the substitution (questgiver_ops.rs:502-513), 3493 quests with rewmoneymaxlevel>0	Fix lands in crates/world-core/src/world/questgiver_ops.rs — does NOT need world.rs. E2E_BASELINE.md:27-31's attribution is what was wrong; the test was never blocked by a server defect. Item-list packing checked and NOT a defect: 0 rows have a sparse rewitemid array. Residual harness scope (crates/wire reader, golden byte test, offer-reward emotes) belongs to DISPATCH_COVERAGE_OPCODES#F19/#F20, left at their current state.
quests__Player_quest#F1	fixed	reputation_state.rs:295-324 quest_reputation_gain carries every term of Player.cpp:6366-6443's REPUTATION_SOURCE_QUEST arm — threshold quest_level+5 with 20%/level decline floored at low_level_rate (:313-317), per-faction quest_rate with `if source_rate <= 0.0 { return 0; }` (:308-310), global Rate.Reputation.Gain and the MOD_REPUTATION_GAIN aura (:324). Call site questgiver_ops.rs:586-597 passes reputation.reward_rate.get(faction).quest_rate; spillover mask at questgiver_ops.rs:601-604 `if template.reputation_spillover_mask & (1 << index) != 0 { set_one_faction_reputation } else { modify_reputation }` vs Player.cpp:6505 noSpillover; column loaded quests.rs:378/:427	quest_level==0 is equivalent not divergent: upstream GetQuestLevelForPlayer substitutes player level so threshold never trips.
quests__Player_quest#F2	fixed	both halves. Completion gate world.rs:52296-52297 `let money_met = template.rew_or_req_money >= 0 || u64::from(player.money) >= u64::from(template.rew_or_req_money.unsigned_abs());` folded at world.rs:52310 `let met = kills_met && items_met && explored_met && money_met && rep_met;` vs Player.cpp:12434-12438. Reward re-check questgiver_ops.rs:358-362 `if template.rew_or_req_money < 0 && player.money < u32::try_from(-i64::from(template.rew_or_req_money)).unwrap_or(0) { return; }` vs Player.cpp:12493-12494	69 quests with reworreqmoney<0. This also closes quests__Quest_reward_math#F1.
quests__Player_quest#F3	fixed	quests.rs:82-84 rep_objective_faction/value, loaded quests.rs:424-425; gate world.rs:52301-52309 rep_met compares TOTAL standing `faction_base_standing(faction, race, class) + earned >= rep_objective_value`, not the earned remainder, vs Player.cpp:12441-12442. Re-evaluation hook reputation_changed (world.rs:52206-52226) re-runs quest_completion_update for every log slot naming the changed faction	144 quests with repobjectivefaction<>0.
quests__Player_quest#F4	fixed	all three gates. Skill quests.rs:302-311 vs Player.cpp:12948-12966 (142 quests). Rep min/max quests.rs:315-326 vs Player.cpp:13183-13204, again on base+earned standing. Exclusive group quests.rs:698-713 exclusive_group_blocked — `if quest.exclusive_group <= 0 { return false }` then any sibling in completed_quests or in the log blocks — vs Player.cpp:13234-13275 (308 quests, reverse index built quests.rs:627-635). All three reach the ACCEPT path: questgiver_ops.rs:161 gates on quest_offer_available = map_data_reads.rs:3836-3848 (can_take AND quest_condition_ok AND !previous_quest_blocked AND !exclusive_group_blocked AND !chain_blocked AND quest_event_open)	
quests__Player_quest#F5	fixed	quests.rs:298-300 `if quest.max_level > 0 && player.level > quest.max_level { return false; }` vs Player.cpp:12984 `level < GetMinLevel() || level > GetMaxLevel()`; field quests.rs:64, loaded quests.rs:417	The `max_level > 0 &&` guard is inert not divergent: `select count(*) from vanilla.quest_template where maxlevel=0` = 0. 4163 rows carry the 255 default, 82 carry a real cap (19/29/34/39/44/49/59/60/69).
quests__Player_quest#F6	open	PARTIAL. RATE_DROP_MONEY is fixed — questgiver_ops.rs:506-511 `money_delta += i64::from(apply_rate(template.rew_money_max_level, world.sim.config.rate.drop.money));`. REMAINING: the QUEST_FLAGS_NO_MONEY_FROM_XP gate. QuestDef.cpp:227-233 `GetRewMoneyMaxLevel() { if (HasQuestFlag(QUEST_FLAGS_NO_MONEY_FROM_XP)) return 0; return RewMoneyMaxLevel; }` and Player.cpp:12751 calls the ACCESSOR; the Rust reads the raw template.rew_money_max_level. The comment at questgiver_ops.rs:503-505 asserts the opposite of the oracle ("The reference applies no flag gate here"). Flag 0x100 verified at QuestDef.h:141. Reach: 176 rows have questflags&256, 139 of them with rewmoneymaxlevel>0 — Corrupted Windblossom 996/998/1514 (330), Corrupted Songflower 2523, Chen's Empty Keg 822 (585), Kum'isha's Endeavors 2522 (3390), Bailor's Ore Shipment 1655, Azure Templar 8737 — repeatable level-60 turn-ins, exactly where the at-cap substitution fires	Fix lands in crates/world-core/src/world/questgiver_ops.rs (optionally a rew_money_max_level() accessor in quests.rs) — does NOT need world.rs. Quest::XPValue (QuestDef.cpp:174) reads the RAW member, so quests.rs:240-243 using the raw field for XP is correct — only the money substitution needs the accessor. Adjacent untracked gap for the same pass: GetRewOrReqMoney (QuestDef.cpp:211-217) scales POSITIVE money by RATE_DROP_MONEY and no Rust path does (questgiver_ops.rs:502/:521, world.rs:17468, quests.rs:895); inert at the default rate 1.0.
quests__Quest_reward_math#F1	fixed	questgiver_ops.rs:358-362 `if template.rew_or_req_money < 0 && player.money < u32::try_from(-i64::from(template.rew_or_req_money)).unwrap_or(0) { return; }`, placed after the COMPLETE/auto-complete status check at questgiver_ops.rs:350-355 and before any reward is applied, matching Player.cpp:12492-12494	Report's cited world.rs:32196 is stale; questgiver_choose_reward now lives in crates/world-core/src/world/questgiver_ops.rs:318. Same code as quests__Player_quest#F2's second half.
quests__Quest_reward_math#F2	fixed	questgiver_ops.rs:418-436 — per reward item `let existing_capacity: u32 = player.items.iter().filter(|i| i.entry == item && in_carry(i)).map(|i| stack_size.saturating_sub(i.count)).sum();` then `slots_needed += count.saturating_sub(existing_capacity).div_ceil(stack_size) as usize;` and `if free_slots < slots_needed { return world.inventory_fail(player_guid, inventory::fail::INVENTORY_FULL); }`, matching CanStoreNewItem (Player.cpp:12505-12533)	Goes beyond the finding: free slots counted across the backpack AND every equipped bag (questgiver_ops.rs:400-416), and in_carry (questgiver_ops.rs:396-399) excludes equipped/banked copies from stack capacity.
```
