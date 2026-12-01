---
area: Classic battlegrounds
status: PARITY
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
scope: WSG, AB, AV, shared battleground lifecycle, queue, manager, and handlers
---

# Battleground parity report

This report replaces the old finding-count matrix. It records the current, reproducible result of
the battleground parity campaign against CMaNGOS Classic commit
`ca0775fe352fb67a0e82dc6051f0563187d569a5`.

The scoped result is verified for the three Classic battlegrounds and their shared queue, protocol,
group, lifecycle, score, and persistence paths. It is not a claim about rated arenas. There is one
accepted, behavior-improving deviation: Alterac Valley quest turn-ins call the otherwise unreachable
upstream `BattleGroundAV::HandleQuestComplete`; see [Accepted Deviation](#accepted-deviation).

## Verification snapshot

- Oracle checkout: `../mangos-classic` at exactly
  `ca0775fe352fb67a0e82dc6051f0563187d569a5` (2026-08-17).
- Oracle surface: `src/game/BattleGround/`, the battleground paths in `Group.cpp`, `Player.cpp`,
  `BattleGroundHandler.cpp`, and the reference character schema.
- OMaNGOS implementation: the 2026-08-19 working tree based on `f6d39eaf`. The implementation
  changes are not committed, so this is an honest working-tree snapshot rather than an immutable
  OMaNGOS revision.
- Detailed historical evidence remains in `bg__BattleGround_base.md`, `bg__BattleGroundQueue.md`,
  `bg__BattleGroundMgr.md`, `bg__BattleGroundHandler.md`, `bg__BattleGroundWS.md`,
  `bg__BattleGroundAB.md`, and `bg__BattleGroundAV.md`. Their old front-matter statuses are not the
  current verdict; the resolved entries within them are campaign history.

To pin the oracle before repeating the comparison:

```sh
git -C ../mangos-classic checkout --detach ca0775fe352fb67a0e82dc6051f0563187d569a5
git -C ../mangos-classic rev-parse HEAD
```

The second command must print the full SHA above.

## Resolved Findings

All findings below were resolved in the current implementation. They are recorded as closed facts,
not as a new findings queue.

| Campaign surface | Resolved result | Primary evidence |
| --- | --- | --- |
| Three queue slots and type lookup | Each player has three stable, type-specific queue slots across queued, invited, and in-progress states. Duplicate joins are rejected per type; clearing one type preserves the others; the lowest free slot is reused. | `crates/world-core/src/bg.rs` (`BgQueue::queue_slot`, `add_player`, `remove_player_from`) |
| Active leave | `CMSG_LEAVE_BATTLEFIELD` routes to the active map, validates the packet map, refuses an in-combat leave while the match is live, and allows leave during the post-match phase. It no longer aliases queue removal. | `bin/vanilla-world/src/server.rs`; `MapCommand::LeaveBattleground` in `crates/world-core/src/world.rs` |
| Atomic groups and all-member Deserter | A queued party is selected as one unit. Group admission validates the complete roster before mutation and queries every online member's owning map for Deserter, so one affected member rejects the whole join without partially queueing the party. The three-slot exhaustion refusal is also implemented. | `take_atomic`, `join_battleground_as_group`, `battleground_group_deserters` |
| Transient faction battleground raids | Every live instance owns separate Alliance and Horde raid groups. Enter/relog attaches the participant without overwriting the persisted original party or raid; final leave restores normal group context. Battleground chat, raid warnings, roster, and leader-sensitive requests resolve through the transient raid where upstream does. | `BattlegroundGroups` in `world/group_state.rs`; entry/leave routing in `world.rs` |
| Draw lifecycle | Premature equal-team completion reaches the same shared end funnel as a win: intake stops first, the final PvP log and status are sent, the winner-only fanfare/reward path has no recipient, draw state is retained through the two-minute linger, and roster teardown still completes. | `BgShared::tick_premature_finish`, `end_premature`, `bg_end_battleground` |
| Winner encoding | The one canonical encoding is Horde `0`, Alliance `1`, draw/no winner `2`. It is shared by `MSG_PVP_LOG_DATA`, plugin events, and PvP statistics. | `bg_winner_code`; `winner_encoding_matches_the_classic_wire_and_statistics_enum` |
| Offline roster | A logout from a running match holds the participant's roster and faction-raid slot for `MAX_OFFLINE_TIME = 300s`; top-up cannot hand it away. Relog reattaches to the same match. Expiry removes the participant and sets `AT_LOGIN_ADD_BG_DESERTER`; match end/unload bounds and clears holds according to roster lifetime. | `BgOfflinePlayer`, `drain_expired_offline_holds`, `offline_hold_on_logout`, `top_up_running_battlegrounds` |
| Running-instance selection and ID reuse | The battlefield list exposes live client IDs for the player's type/bracket. A nonzero requested ID may fill only that live instance; `0` means first available. Client IDs are the lowest unused per `(type, bracket)` and become reusable after instance unload, while server instance IDs remain internal. | `BgQueuedPlayer::client_instance_id`, `take_atomic`, `form_and_invite_battlegrounds`, unload cleanup in `world.rs` |
| Status and queue clocks | Queue status reports the faction/bracket ten-sample rolling average and the player's elapsed wait. Invite polls report remaining time, port acceptance and live polls report elapsed time from the match's `formed_at`, and the final status reports the two-minute auto-leave clock. All status forms use the pinned Classic `u32` wire layout. | `WaitTimeHistory`, `BgQueue::queued_status`, `poll_battleground_status`, `handle_battleground_port`, `bg_end_battleground` |
| Entry-point return | The pre-port position is persisted in `vanilla.character_battleground_data`, loaded after relog, consumed on battleground leave, and used before the home-bind fallback. | migration `0079_character_battleground_data.sql`; `save_bg_entry_point`, `load_bg_entry_point` |
| AFK clear | Entering a battleground clears `PLAYER_FLAGS_AFK` and the world-registry away state before the create burst, matching `BattleGround::AddPlayer`. | `MapState::enter` in `world.rs` |
| `pvpstats_players` | With `Battleground.ScoreStatistics` enabled, the shared end funnel writes one durable `pvpstats_battlegrounds` row and one `pvpstats_players` row for each online roster participant, in one transaction. Common score fields and WSG/AB/AV objective attributes use the upstream ordering. | `record_battleground_result`; migrations `0089_pvpstats_battlegrounds.sql` and `0090_pvpstats_players.sql` |

## Verified Objective Surfaces

| Battleground | Verified surface |
| --- | --- |
| Warsong Gulch | Warmup gates; base and dropped flag interaction; faction-correct carrier aura/HUD state; pickup, death/drop, return, timeout, logout/leave return, capture, 23-second post-capture respawn, score-to-three end, world states, sounds/messages, honor/reputation including Call to Arms, player-position carrier data, exit portals, objective score fields, and final rewards. |
| Arathi Basin | Warmup gates; all five node transitions and banner delay; assault/defend/capture state; ownership world states; graveyard selection; resource cadence and 2000-point end; near-victory warning; honor/reputation and 4/5-base quest credit; Call to Arms intervals; exit portals; objective score fields; and final rewards. |
| Alterac Valley | Warmup gates; 15-node ownership and timers; graveyards/towers/bunkers; reinforcements, player deaths, captain/general outcomes, near-loss, mines and mine HUD/timers; objective credit; herald/mine yells; honor/reputation and all Call to Arms magnitudes; end tallies; exit portals; seven objective score fields; and final rewards. |

The shared lifecycle was also rechecked across all three types: start-position return, door opening,
start sound and countdown strings; invite reminder/expiry; running top-up; spirit-healer queue;
scoreboard requests; end freeze/resurrection/combat stop/movement block; marks, status, two-minute
linger, and port-out.

## Accepted Deviation

CMaNGOS defines `BattleGroundAV::HandleQuestComplete` but never calls it: no quest-reward path in
`ca0775fe` reaches the function. OMaNGOS deliberately calls the ported behavior from the committed
quest turn-in path. AV armor-scrap and related turn-ins therefore pay the intended team reputation,
and armor scraps advance the 25/50/75 defender-upgrade thresholds for held graveyards.

This is an accepted upstream-bug deviation, not parity by omission. It is documented as U14 in
`docs/porting/UPSTREAM_BUGS.md` and pinned by the focused tests
`armour_scrap_turn_ins_upgrade_only_the_handing_in_teams_graveyard_guards` and
`a_turn_in_outside_a_running_match_books_nothing`.

## Scope Boundaries

- In scope: unrated Classic WSG, AB, AV, their battlemaster/queue/status/port handlers, shared
  lifecycle, transient battleground raids, scores, rewards, and relevant character persistence.
- Out of scope: rated arenas, arena-team/rating/matchmaking persistence, later-expansion
  battlegrounds, and TBC+ PvP-AFK report/kick mechanics.
- Classic has no PvP-AFK report/removal system. Only the chat-AFK clear on battleground entry is a
  Classic requirement, and it is verified above.

## Tests And Migrations

Focused verification run on 2026-08-19:

```sh
SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(bg) | test(battlegrounds)'
```

Result: **100 passed, 0 failed, 2610 skipped**. This includes the pure WSG/AB/AV state machines and
direct pins for the three queue slots,
atomic group selection, every-member Deserter lookup, offline holds, selected running instances,
queue clocks, all battlefield-status wire forms, WSG/AB/AV score field order, draw/winner encoding,
and the verified objective/lifecycle helpers.

Relevant character migrations:

| Migration | Purpose | Verification status |
| --- | --- | --- |
| `0079_character_battleground_data.sql` | Persist the battleground return point across relog. | Additive migration present. An ignored Postgres round-trip test exists: `the_battleground_entry_point_round_trips_through_the_character_load`. |
| `0089_pvpstats_battlegrounds.sql` | Finished-match header with durable statistics id, winner, bracket, type, and date. | Additive migration present; checked SQL compiles under `SQLX_OFFLINE=true`. |
| `0090_pvpstats_players.sql` | Per-participant common score and five objective attributes. | Additive migration present; checked SQL compiles under `SQLX_OFFLINE=true`. |

No DB-backed ignored test or live migration run was executed for this report. The focused suite proves
the offline SQL metadata compiles and the pure/wire behavior, but it does not prove a particular live
database has applied migrations 0079/0089/0090. Reproduce that part with the development Postgres
running:

```sh
SQLX_OFFLINE=true cargo nextest run -p world-core \
  -E 'test(the_battleground_entry_point_round_trips_through_the_character_load)' --run-ignored all
DATABASE_URL=postgres://mangos:mangos@127.0.0.1:5432/mangos \
  cargo sqlx prepare --workspace --check -- --all-targets
```

There is currently no dedicated DB integration test that inserts and reads back a complete
`pvpstats_battlegrounds` plus `pvpstats_players` result. That is a test-coverage statement, not an open
behavioral finding; the transactional writer and both schemas were inspected in this campaign.

## Report Change

The previous document was a six-row matrix that inferred `PARITY` from historical ledger counts and
claimed stale `PARTIAL` prose could be ignored. This report removes those unsupported counts, pins the
oracle SHA, identifies the exact OMaNGOS working-tree snapshot, records the resolved campaign surfaces,
separates verified battleground objectives from rated-arena scope, names the accepted AV deviation,
and records both executed and unexecuted verification steps.
