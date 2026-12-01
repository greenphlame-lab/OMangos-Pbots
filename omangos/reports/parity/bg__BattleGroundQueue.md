---
unit: bg__BattleGroundQueue
area: bg
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1-F6 resolved; F7 open — ESCALATED, needs crates/world-core/src/world.rs)
generated: 2026-06-18
---
# Summary
The Rust `bg::BgQueue` is a faithful but deliberately simplified port of the *grouping* and *pop* core of `BattleGroundQueue.cpp`: it brackets by level, splits by faction, enforces the per-team minimum, caps at the per-team maximum, drains balanced rosters, and sends `SMSG_BATTLEFIELD_STATUS` queued→invited→cleared. Two real behavioral divergences exist: (F1) the level→bracket function uses absolute `level/10` instead of the BG-relative `(level - bgMinLevel)/10`, which splits level-60 Alterac Valley players into a different bracket from level-51-59 players and prevents them ever matching; and (F2) there is no invite-expiry/timeout path at all (C++ drops a non-accepting invitee after `INVITE_ACCEPT_WAIT_TIME = 80 s` and re-queues; the Rust port keeps such players parked in `pending_bg` forever, and they have already been drained from the queue). The remaining minors are the wrong invite-wait constant (120 s vs 80 s), the always-balanced/never-refill match simplification, a `pending_bg` logout leak, and the absence of a golden byte test pinning the migrated `SMSG_BATTLEFIELD_STATUS`.

# Findings

## F1: Bracket computed as `level/10` instead of `(level - bgMinLevel)/10` — splits AV level 60 from 51-59 [severity: major]
- C++: `src/game/BattleGround/BattleGroundMgr.cpp:874-886` (`GetBattleGroundBracketIdFromLevel`): `bracket_id = (playerLevel - bg->GetMinLevel()) / 10`, returning `BG_BRACKET_ID_FIRST (0)` when `playerLevel < minLevel` and clamping to `BG_BRACKET_ID_LAST (5)` (`BattleGround.h:160-165`, `MAX_BATTLEGROUND_BRACKETS = 6`). BG min levels (`sql/base/mangos.sql:326-328`): AV(1)=51, WSG(2)=10, AB(3)=20.
- Rust: `crates/world-core/src/bg.rs:166-169` `bracket_of(level) = (level / 10).min(6)`; tagged `upstream: GetBattleGroundBracketIdFromLevel (level / 10)`. Used as the HashMap matching key in `add_player` (bg.rs:328-331) and as the wire bracket via `bracket_wire` (bg.rs:173-182).
- Difference: For WSG (min 10) and AB (min 20) the partition boundaries coincide (both fall on multiples of 10), so grouping is unchanged — only the bracket *label* differs. For **Alterac Valley (min 51)** the boundaries diverge: C++ puts the entire 51-60 range in bracket 0; Rust puts 51-59 in bracket 5 but **level 60 in bracket 6** (`60/10=6`). Concrete divergence: a level-60 and a level-59 player both queue AV → C++ bracket 0 for both (they match); Rust → brackets 6 and 5 respectively (they NEVER match). With AV `MinPlayersPerTeam = 20`, an all-60 raid will sit in bracket 6 while 51-59 players pile into bracket 5, and neither bracket reaches 20-per-side as readily as the single C++ bracket would. Also the Rust `.min(6)` admits bracket index 6, which is out of the C++ valid range (`BG_BRACKET_ID_LAST = 5`).
- Suggested fix: compute the bracket relative to the BG template's `min_level` and clamp to 5: `((level.saturating_sub(template.min_level)) / 10).min(5)`; thread the template (or its min level) into `bracket_of`/`add_player`/`status_message`. Do NOT apply.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). `bracket_of(level, min_level)` is now `(level.saturating_sub(min_level) / 10).min(BRACKET_ID_LAST)` with `BRACKET_ID_LAST = 5` read by number from `BattleGround.h` (crates/world-core/src/bg.rs:177-189), and the battleground's own `min_level` is threaded in from the template at every call site (`add_player`, the join gate, `fill_players_to_bg`). The mistagged `upstream: … (level / 10)` provenance line is gone with it. Pinned by `bg::tests::brackets_split_by_ten_level_bands_relative_to_bg_min_level` and `bg::tests::alterac_valley_keeps_the_whole_top_band_in_one_bracket` — the latter is exactly the reported break: a level-60 and a level-51 Alterac Valley queuer land in bracket 0 together.

## F2: No invite-expiry/timeout — non-accepting invitees are parked forever and already removed from the queue [severity: major]
- C++: `BattleGroundQueue.cpp:440` sets `removeInviteTime = getMSTime() + INVITE_ACCEPT_WAIT_TIME`; `:455-460` schedules `BgQueueInviteEvent` (remind at `INVITATION_REMIND_TIME`) and `BgQueueRemoveEvent` (fire at `INVITE_ACCEPT_WAIT_TIME`). `BgQueueRemoveEvent::Execute` (`:1024-1043`) calls `bgQueue.RemovePlayer(... true)` (decrementing the BG's invited count via `DecreaseInvitedCount`) and re-schedules the queue update, then sends `STATUS_NONE`. `INVITE_ACCEPT_WAIT_TIME = 80000 ms` (`BattleGround.h:93`).
- Rust: `crates/world-core/src/world.rs:6873` `pending_bg`, mutated only by `handle_battleground_request` (world.rs:10416-10469) and `form_and_invite_battlegrounds` (world.rs:10475-10504). No interval/sweep ever times out a `BgMatch`. `bg_queue.form_matches` (bg.rs:356-382) `drain`s the chosen players out of `bg_queue` at invite time, so an invitee is no longer in the queue.
- Difference: A player who is invited (`STATUS_WAIT_JOIN`) but never presses "enter battle" is, in C++, dropped after 80 s, the invited counts are decremented, and the bracket is re-evaluated so others can be invited. In Rust the player stays in `pending_bg` indefinitely and — because `form_matches` already drained them from `bg_queue` — cannot be re-matched into any later BG. The match's reserved roster slots are never reclaimed. (The code comment at world.rs:6870-6872 hedges this as "the port + match lifecycle is the next slice," but the ledger marks the queue as ported with "nothing material" missing.)
- Suggested fix: stamp each `BgMatch`/invitee with an invite deadline, add a sweep on the BG interval that, past 80 s, drops un-ported invitees, sends `BgStatusKind::Cleared`, and (if a re-queue is desired) returns them to the queue; reclaim the per-side count. Do NOT apply.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). `BgMatch` now carries `invited_at` and `reminded` (crates/world-core/src/bg.rs:546-551), and `expire_battleground_invites` (crates/world-core/src/world/battlegrounds.rs:4031-4083) runs on the world loop's battleground tick (crates/world-core/src/world.rs:11402): at `INVITE_REMIND_SECS` it re-sends the invitation once with the time left — upstream's `BgQueueInviteEvent` at `INVITATION_REMIND_TIME` — and at `INVITE_WAIT_SECS` it clears the un-answered invitees' client slot with `BgStatusKind::Cleared` (`STATUS_NONE`) and drops the match, which is `BgQueueRemoveEvent::Execute`. A player who accepted is already off the roster, so only the non-accepting ones are swept.

## F3: Invite-wait constant is 120 s, upstream is 80 s [severity: minor]
- C++: `BattleGround.h:93` `INVITE_ACCEPT_WAIT_TIME = 80000` (ms); written into the `STATUS_WAIT_JOIN` packet at `BattleGroundQueue.cpp:469`.
- Rust: `crates/world-core/src/world.rs:10482-10483` `const INVITE_WAIT_SECS: u32 = 120;` (comment claims "INVITE_ACCEPT_WAIT_TIME (2 min)"), serialized into `time_to_remove_in_queue_in_ms` via `status_message` (bg.rs:234-236, `seconds * 1000`).
- Difference: the client's "enter battle" countdown shows 120 s instead of the upstream 80 s. Cosmetic until F2 is implemented; once a real timeout exists it must be 80 s to match.
- Suggested fix: set the constant to 80 s and fix the comment. Do NOT apply.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). `crates/world-core/src/world.rs:1276` is now `const INVITE_WAIT_SECS: u32 = 80;`, matching `BattleGround.h:93`'s `INVITE_ACCEPT_WAIT_TIME = 80000` ms, and `INVITE_REMIND_SECS = 60` (`:1279`) matches `INVITATION_REMIND_TIME`. Both are read by the invite send, the reminder, and the expiry sweep, so the number the client counts down and the number the server enforces are the same one. The 80 000 ms body is pinned byte-for-byte by `bg::tests::battlefield_status_invited_matches_the_cpp_byte_layout`.

## F4: Matcher always forms perfectly-balanced teams and never refills a running BG [severity: minor]
- C++: `BattleGroundQueue.cpp:494-569` `FillPlayersToBg` plus `CheckNormalMatch` (`:648-692`) allow up to a 2-player team imbalance (`abs(ali-horde) > 2 → reject`, `:682`) and, in `Update` (`:790-827`), first try to top up *existing* BGs that still have free slots (`GetFreeSlotsForTeam`, status `STATUS_WAIT_JOIN`/`STATUS_IN_PROGRESS`) before creating a new instance.
- Rust: `crates/world-core/src/bg.rs:356-382` `form_matches` takes `take = min(alliance.len(), horde.len(), max)` per side — always exactly equal teams — and only ever creates fresh matches; `form_and_invite_battlegrounds` (world.rs:10475-10504) always `instances.allocate()`s a new instance.
- Difference: Rust never starts a BG with uneven teams (e.g. 20v18 in AV) and never funnels late-queuers into an in-progress instance with open slots; they wait for a full fresh pop instead. Produces valid balanced matches but is not faithful to the fill/balance algorithm. Acceptable as a documented simplification, recorded as a minor.
- Suggested fix: if faithfulness is required, port `FillPlayersToBg`'s selection-pool balancing and the free-slot refill loop. Do NOT apply.
- **Correction, verified against the oracle**: the "2-player imbalance" and the whole selection-pool kick/rebalance are *dead by default*. Both live inside `if (sWorld.getConfig(CONFIG_UINT32_BATTLEGROUND_INVITATION_TYPE) != 0 …)` — `CheckNormalMatch:669-682` and the `FillPlayersToBg:516` early `return` — and `World.cpp:719` sets `Battleground.InvitationType` to **0**. With the default config there is no cross-team balancing anywhere: each side's pool fills to `minPlayers` at creation (`AddGroup` loop breaks on `GetPlayerCount() >= minPlayers`, `:653-661`) and each side is then topped up **independently** to its own `GetFreeSlotsForTeam` (`maxPlayersPerTeam - GetInvitedCount(team)`, `BattleGround.cpp:1385-1392`). So the real divergence is not "teams are too balanced" — it is the missing free-slot top-up, plus a pop that drags in the whole queue instead of stopping at the minimum.
- Resolution: PARTIAL — the pop and the top-up are ported. `BgQueue::form_matches` now stops each selection pool at `min_per_team` (crates/world-core/src/bg.rs:713-725) and the new `BgQueue::fill_players_to_bg` (crates/world-core/src/bg.rs:650-676) fills a running match's two sides independently, longest wait first. `top_up_running_battlegrounds` (crates/world-core/src/world/battlegrounds.rs:4021-4128) runs *before* new matches are formed, exactly as `BattleGroundQueueItem::Update` walks `BgFreeSlotQueue` first; per-team free slots are `max_per_team` less the players of that team already on the instance (from the online registry) and those still holding an un-answered invitation to it — the same quantity as upstream's `GetInvitedCount`. `BgMatch::formed_at` (crates/world-core/src/bg.rs:556-562) keeps every wave on one match age, and an expired invitation record is kept, roster cleared, as the marker that the instance is still taking players (crates/world-core/src/world/battlegrounds.rs:4004-4014). The residual — backfilling *mid-match* leavers — needs a signal the world loop does not have and is filed as F7 below. Pinned by `bg::tests::a_match_pops_at_the_minimum_per_team_not_at_the_whole_queue` and `bg::tests::a_running_match_is_topped_up_from_its_own_bracket_queue`.

Fail-first transcript (RED, before the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(bg::tests)'
error[E0599]: no method named `fill_players_to_bg` found for struct `BgQueue` in the current scope
   --> crates/world-core/src/bg.rs:823:19

  ... and, once that method existed, against the unchanged `form_matches`:
    test bg::tests::a_match_pops_at_the_minimum_per_team_not_at_the_whole_queue ... FAILED
    thread '…' panicked at crates/world-core/src/bg.rs:828:9:
    assertion `left == right` failed
      left: 3
     right: 2
     Summary [   0.007s] 12 tests run: 11 passed, 1 failed, 1219 skipped
```

Green (after the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(bg::tests)'
        PASS [   0.005s] world-core bg::tests::a_match_pops_at_the_minimum_per_team_not_at_the_whole_queue
        PASS [   0.005s] world-core bg::tests::a_running_match_is_topped_up_from_its_own_bracket_queue
     Summary [   0.007s] 12 tests run: 12 passed, 1219 skipped
```

## F5: Logout does not remove a player from `pending_bg` (invitee leak) [severity: minor]
- C++: on logout the player's BG queue slot / invite is cleared (`Player::LeaveBattleground` + the queue-removal path; `BgQueueRemoveEvent` also guards via `IsPlayerInvited`).
- Rust: `crates/world-core/src/world.rs:7246` logout calls `bg_queue.remove_player(player)` but does not touch `pending_bg`. An already-invited player (drained from `bg_queue` into `pending_bg`) who logs out stays referenced in `pending_bg`.
- Difference: a stale GUID lingers in a pending match; combined with F2 it is never cleaned up. Low impact (the GUID is just a roster entry), but it is an unbounded leak across the server lifetime.
- Suggested fix: in the logout arm, also strip `player` from every `pending_bg` match (same retain logic as the `Leave` arm). Do NOT apply.
- Resolution: FIXED (verified 2026-08-02, closing the book-keeping). The logout arm (crates/world-core/src/world.rs:11933-11940) now runs the same retain as the `Leave` arm right after `bg_queue.remove_player(player)` — strip the guid from both rosters of every pending match, then drop any match left with two empty rosters — with the comment naming the leak it closes. No stale guid survives a logout, so the leak is bounded even before the 80 s expiry sweep of F2 reaches it.

## F6: No golden byte test pins the migrated `SMSG_BATTLEFIELD_STATUS` [severity: minor]
- C++: `BattleGroundMgr.cpp:88` `BuildBattleGroundStatusPacket` hand-writes: `u32 queueSlot, u32 mapId, u8 0, u32 clientInstanceId, u32 statusId`, then per-status `u32` times (`STATUS_NONE` short form = `u32 queueSlot, u32 0`).
- Rust: `crates/world-core/src/bg.rs:222-258` builds the gtker typed `SMSG_BATTLEFIELD_STATUS`. The gtker model (delegated wire authority per MAPPING.md) encodes `map` as a `Map` enum whose AV/WSG/AB discriminants are the real map ids 30/489/529 (matching C++ `mapId`), then a `BattlegroundBracket` byte (the C++ `u8(0)` "unknown"/min-level-offset slot), `client_instance_id`, then `status_id` as a **u8** (C++ writes `u32(statusId)`).
- Difference: the gtker layout writes `status_id` as one byte where CMaNGOS-classic writes four, and writes a non-zero `BattlegroundBracket` byte where CMaNGOS-classic writes `0`. gtker is generated from client reverse-engineering and is the prescribed authority, so this is delegated/intentional — but there is no golden byte test in-repo pinning these bytes for the BG opcodes in this slice. Per the delegation rule a missing golden test for a migrated opcode is a (minor) finding here (not movement/auth).
- Suggested fix: add a golden test asserting `status_message(WarsongGulch, …, WaitJoin{…}).write_into_vec()` against a captured/known-good 1.12 client byte sequence. Do NOT apply.
- The premise moved twice since the finding was written. The gtker typed message is **no longer used**: `bg::status_body` (crates/world-core/src/bg.rs:259-300) hand-serializes the packet exactly as `BuildBattleGroundStatusPacket` does, so the two defects this finding worried about (`status_id` as a `u8`, the cleared form carrying the real map) are gone — see `bg__BattleGroundMgr#F1`/`#F2`. Two of the four forms were already pinned (`battlefield_status_invited_matches_the_cpp_byte_layout`, `battlefield_status_cleared_matches_the_cpp_byte_layout`); `STATUS_WAIT_QUEUE` and `STATUS_IN_PROGRESS` were not, and they are the two that differ from `WAIT_JOIN` by carrying a *second* trailing `u32`, which is precisely where a `u8`/`u32` slip hides.
- Resolution: FIXED — `bg::tests::battlefield_status_queued_and_in_progress_match_the_cpp_byte_layout` (crates/world-core/src/bg.rs:977-1023) pins the remaining two bodies byte-for-byte, and `bg::tests::battlefield_list_pins_its_wire_layout` (:1024-1039) pins `SMSG_BATTLEFIELD_LIST` (`u64` guid, `u32` map, `u8` min-level offset, `u32` count), which had no test at all. Constants re-read by number before writing the expectations: `STATUS_WAIT_QUEUE` 1 / `STATUS_WAIT_JOIN` 2 / `STATUS_IN_PROGRESS` 3 from `BattleGround.h:126-130`, map ids 30/489/529, and the `time1`/`time2` meanings from `BattleGroundMgr.cpp:107-118` ("time to bg auto leave, 0 at bg start" then "time from bg start"). No fourth spelling was added — the two existing narrower pins are left alone and this test deliberately covers only what they do not.

Fail-first transcript (RED) — a missing test has no failing predecessor, so instead of implying one, the new pin was proved to bite by mutating `status_body` back to the exact defect `bg__BattleGroundMgr#F1` describes (`status_id` as a `u8`, and the second time field dropped) in a scratch tree:

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(bg::tests)'
        FAIL [   0.003s] world-core bg::tests::battlefield_status_queued_and_in_progress_match_the_cpp_byte_layout
    assertion `left == right` failed
      left:  [0, 0, 0, 0, 233, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0]
     right: [0, 0, 0, 0, 233, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        FAIL [   0.003s] world-core bg::tests::battlefield_status_invited_matches_the_cpp_byte_layout
     Summary [   0.013s] 14 tests run: 12 passed, 2 failed, 1226 skipped
```

Green (unmutated):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(bg::tests)'
        PASS [   0.013s] world-core bg::tests::battlefield_status_queued_and_in_progress_match_the_cpp_byte_layout
        PASS [   0.017s] world-core bg::tests::battlefield_list_pins_its_wire_layout
     Summary [   0.018s] 14 tests run: 14 passed, 1226 skipped
```

## F7: the free-slot top-up stops at the end of the warmup, not at `STATUS_WAIT_LEAVE` [severity: minor]
- C++: a battleground stays in `BgFreeSlotQueue` for as long as `queueInfo.GetStatus() > STATUS_WAIT_QUEUE && < STATUS_WAIT_LEAVE` (`BattleGroundQueue.cpp:797-799`), so `FillPlayersToBg` keeps replacing players who leave for the whole match, and the battleground is pulled out of that queue the moment `EndBattleGround` runs `RemovedFromBgFreeSlotQueue(true)` (`BattleGround.cpp:712`).
- Rust: `top_up_running_battlegrounds` (crates/world-core/src/world/battlegrounds.rs:4021-4128) stops `BG_WARMUP` (2 minutes) after the match formed. The battleground queue lives on the world loop, which holds only `bg_queue`, `pending_bg`, `instances`, `bg_client_ids` and the online registry — it has no view of a match's status, because the match state (`BgState`) belongs to the map task.
- Difference: a player who leaves a running battleground is not replaced, so a match that starts 10v10 stays 10v9 after a leaver. The window that *is* covered is the one in which battlegrounds provably fill (the start-delay warmup), so a pop no longer strands the surplus of a bracket in the queue.
- Deliberately not extended past that window: without an end-of-match signal, a top-up could invite a player into a battleground that has already been decided and has already run its one-shot port-out sweep, stranding them on a finished map — strictly worse than the gap it closes.
- Suggested fix (needs `crates/world-core/src/world.rs`, a shared file): have the map task tell the world loop when a battleground goes to `STATUS_WAIT_LEAVE` — e.g. a `WorldCommand::BattlegroundEnded { instance_id }` sent from `BgShared::end_premature` / the three `Won` arms — and key `top_up_running_battlegrounds` on that instead of on the warmup deadline. Roughly: one enum variant, one send from `bg_reward_end_of_match`, one arm in the world-loop match, and swapping the `formed_at` window test for a set membership test.
- Escalation (2026-08-02, still OPEN — no code change): re-read against the oracle and the spec above holds, with one correction and one refinement.
  * **Correction to the trigger list.** The signal must come from `bg_reward_end_of_match` (`crates/world-core/src/world/battlegrounds.rs:1117`) and *only* there. That single funnel is already reached by all four end paths — the WSG/AB/AV `Won` arms and `BgShared::end_premature` — so hanging the send off `end_premature` *as well* would double-send. Upstream matches that shape exactly: `RemovedFromBgFreeSlotQueue(true)` is the **first statement of `BattleGround::EndBattleGround`** (`BattleGround.cpp:712`), which is the one funnel every win path goes through, and it fires before the marks, before the freeze, before anything.
  * **Refinement to the window.** Upstream's membership test is `queueInfo.GetStatus() > STATUS_WAIT_QUEUE && < STATUS_WAIT_LEAVE` (`BattleGroundQueue.cpp:797-799`), i.e. the battleground is topped up from the moment it is created — through the whole warmup *and* the whole match — and leaves the free-slot queue only at `EndBattleGround`. So the replacement is not "warmup window ∪ something": it is "every pending match, minus the set the world loop has been told ended". `BgMatch::formed_at` then has no consumer left and should be deleted with the window it backs (rule 6).
  * **Still not approximated, for the reason already recorded.** Widening the `formed_at` window without the end signal would invite players into a battleground that has already run its one-shot `port_out_if_ended` sweep (`crates/world-core/src/world/battlegrounds.rs:311-335`, which fires once and clears `end_at`), stranding them alone on a finished map with no second sweep to rescue them. That is strictly worse than a 10v9.
  * Files needed: `crates/world-core/src/world.rs` (the `WorldCommand` variant + the world-loop arm + the `MapHandle` sender). The two edits inside `crates/world-core/src/world/battlegrounds.rs` — the send from `bg_reward_end_of_match` and the membership test in `top_up_running_battlegrounds` (`:4021`) — are ready to make the moment the variant exists.
- Resolution: FIXED — **and a third defect was found without which this fix would have been a no-op.**
  The top-up iterated `pending_bg`, but `handle_battleground_port`'s accept arm runs
  `pending.retain(|m| !m.alliance.is_empty() || !m.horde.is_empty())` — so a match whose invitees all
  accept loses its record immediately and there is nothing left to top up. Swapping the `formed_at`
  window alone would have changed nothing in the common case.
  Fixed to upstream's actual shape: `BgFreeSlotQueue` is a list of RUNNING BATTLEGROUNDS, separate from
  the invitations outstanding to them. New `bg::RunningBattleground` plus a registry-owned
  `bg_free_slots`, joined at creation (`AddToBgFreeSlotQueue` out of `CreateNewBattleGround`), left on
  `WorldCommand::BattlegroundEnded` sent from `bg_reward_end_of_match` ONLY — the single funnel all four
  end paths reach — as its FIRST statement, matching `RemovedFromBgFreeSlotQueue(true)` being the first
  statement of `EndBattleGround` (`BattleGround.cpp:712`); and left again on BG map unload, the second
  such call in `~BattleGround` (`:282`), without which a warmup-abandoned battleground would take
  invitations forever.
  The `formed_at` correction held: it is still read at the `STATUS_IN_PROGRESS` port packet, so deleting
  it as an earlier note suggested would have broken the build.
- The stranding race is CLOSED rather than tolerated: `handle_battleground_port` now refuses an accept
  whose battleground has left the free-slot queue — upstream's
  `GetFreeSlotInstance(bgTypeId, isInvitedToBgInstanceGuid)` at the same point. Where upstream
  `MANGOS_ASSERT`s, this refuses and lands the player on the decline path, per MAPPING.md's Result-not-
  asserts idiom.
  RED: `one wave of invitations went out / left: 0 / right: 1` with the pre-fix warmup window restored.
  Constants re-read by number: `INVITE_ACCEPT_WAIT_TIME 80000`, `INVITATION_REMIND_TIME 60000`,
  `MAX_OFFLINE_TIME 300`, and the four `STATUS_*` values.
- Bot hazard, answered: safe and bounded. Bots enter a BG queue only when a REAL player is waiting in
  that bracket (`need_bots` is set only by non-bot rows), and invitations are capped by the free-slot
  arithmetic, so over-invitation cannot run away even though the bot manager's snapshot cannot see
  already-invited players. A bot can no longer be landed on a finished map either. Net effect is the
  intended one — faster pops for the real player who asked.

# Ledger & tag discrepancies
- `crates/world-core/src/bg.rs:165` provenance tag `upstream: GetBattleGroundBracketIdFromLevel (level / 10)` is **wrong about the value**: upstream is `(playerLevel - bg->GetMinLevel()) / 10` clamped to 5, not `level / 10` clamped to 6 (see F1). The tag should be corrected and the implementation made BG-relative.
- UPSTREAM_SYNC.md BattleGrounds note ("cross-map queue … min/max-per-team pop → SMSG_BATTLEFIELD_STATUS queued/invited", "Missing — owners: nothing material") overstates completeness: the invite-expiry/timeout (`BgQueueRemoveEvent`, 80 s) and the fill/balance + free-slot-refill algorithm are not ported, and the bracket function diverges for AV. Recommend the note acknowledge: BG-relative bracketing, the 80 s invite timeout, and the team-fill balancing as known gaps (or fix them).
- bg.rs:9-10 module tag and world.rs:6871-6872 comment honestly call the lifecycle "the next slice"; that hedge contradicts the ledger's "nothing material" — reconcile the two docs.

# Untestable / subsystem-blocked
None. All findings are statically verifiable against the C++ source, the `battleground_template` data (`sql/base/mangos.sql:326-328`), and the in-repo Rust code; no live-server or client capture was required. The only test-coverage gap (F6) is a missing golden test, not an untestable surface.
