---
area: world
slice: World.cpp in-game broadcast + session lifecycle (SendGlobalMessage / SendServerMessage / SendWorldText(+AboveSecurity) / SendZoneUnderAttackMessage / SendDefenseMessage(+BroadcastText) / AddSession / RemoveSession / UpdateSessions / queued-session path / KickAll / KickAllLess)
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: PARTIAL (F1/F2 verified resolved 2026-08-03; F3 informational stays open — the !Instanceable() filter on ZoneUnderAttack/DefenseMessage is still absent, now implementable since OnlinePlayer carries map_id)
---

# Summary
The broadcast helpers in the slice are faithfully ported where gameplay-facing. Wire layouts and
opcode numbers are correct: `SMSG_ZONE_UNDER_ATTACK`=0x254, `SMSG_SERVER_MESSAGE`=0x291,
`SMSG_DEFENSE_MESSAGE`=0x33B all match `Opcodes.h`, and the `SMSG_DEFENSE_MESSAGE` body
(zoneId u32, messageLength=strlen+1 u32, string, trailing NUL) is byte-for-byte the C++
construction. The session add/remove path is the headless actor-loop translation (per-connection
sequential flow, registry `online` map keyed by guid), acknowledged architecture. Two real
behavioral differences: (F1) no duplicate concurrent-login kick for the same account, and (F2)
`SendDefenseMessage` is narrowed from world-wide to same-continent. Admin paths
(`SendServerMessage`/`KickAll`/`KickAllLess`/queue) are correctly absent under the headless /
admin-API-deferred and player-cap-only carve-outs.

# Findings

## F1: No duplicate-account session kick on concurrent login [severity: minor]
- C++: `src/game/World/World.cpp:222-242` (`World::AddSession_`) — a new session calls
  `FindSession(accountId)` + `RemoveSession(accountId)`, kicking any already-loaded session for the
  same account before adding the new one. `RemoveSession` (`:200-213`) refuses (`return false`)
  while the existing player is still loading, in which case the new session is itself kicked.
- Rust: `crates/world-core/src/world.rs:5744-5823` (`WorldCommand::Login`) inserts into `online`
  keyed by `player.guid` with no lookup of an existing session for the same `account_id`;
  `bin/vanilla-world-server/src/server.rs:256-298` does nothing to evict a different concurrent
  connection on the same account. No `account_id`-keyed dedup exists on the login path.
- Difference: two concurrent connections authenticated for the same account (both carry the same
  valid realmd session key) can each enter world, leaving two `OnlinePlayer` entries for one
  account. C++ guarantees one in-world session per account.
- Suggested fix: in `Login`, look up any existing `online` entry by `account_id` and signal its
  session to disconnect (or refuse the new login while the prior one is still loading), mirroring
  `AddSession_`/`RemoveSession`.
- Resolution: the Login arm had no account-keyed dedup, so two connections on one account could both hold an `OnlinePlayer` entry. It does now — `crates/world-core/src/world.rs:12631-12646`, inside the `WorldCommand::Login` arm and tagged `World::AddSession_ -> RemoveSession`: `let stale: Vec<ObjectGuid> = online.iter().filter_map(|(&other, entry)| (entry.account_id == account_id && other != guid).then_some(other)).collect();` followed by `entry.session.send(Outgoing::Disconnect)` for each, executed before the `online.insert(player.guid, ...)` that follows at `:12648`. The finding's stated Difference can no longer occur. Residual outside it, a fair follow-up rather than a re-open: `World::RemoveSession` (`classic/src/game/World/World.cpp:200-213`) returns false while the incumbent is still `PlayerLoading()`, in which case `AddSession_` (`:236-241`) kicks the NEWCOMER instead; the port always evicts the incumbent, and its `online` map is only populated after the character has finished loading, so that race window is shaped differently here.

## F2: SendDefenseMessage narrowed from world-wide to same-continent [severity: minor]
- C++: `src/game/World/World.cpp:2009-2052` (`SendDefenseMessage`/`SendDefenseMessageBroadcastText`)
  iterates the global `m_sessions` and sends `SMSG_DEFENSE_MESSAGE` to every in-world player on a
  non-instanceable map, regardless of continent.
- Rust: `crates/world-core/src/world.rs:31831-31846` (`send_defense_message`) iterates
  `self.sessions` — only the players on the one map handle that raised it. The doc comment at
  `:31819-31820` acknowledges this.
- Difference: a player in Stormwind (map 0) does not receive a defense line raised on Kalimdor
  (map 1); in C++ they do. Cosmetic chat-frame alert. Same applies to the EP towers line
  (`:31562`) and SI Silithus capture line.
- Suggested fix: route the defense broadcast through the world registry (like `ZoneUnderAttack` at
  `:6114`) so it reaches all online sessions.
- Resolution: the same-continent narrowing is gone. `send_defense_message` (`crates/world-core/src/world.rs:56142`) delegates to `script_services.world.defense_message` (`world.rs:10986-10990` -> `WorldCommand::DefenseMessage`, declared `world.rs:10218`), and the world registry handles it at `world.rs:13949-13966`, building `SMSG_DEFENSE_MESSAGE` 0x033B as u32 zone + u32 `message.len()+1` + bytes + NUL and looping `for player in online.values()` — every in-world player on every map, matching `World::SendDefenseMessage` (`classic/src/game/World/World.cpp:2009-2029`) field for field. Residual belongs to F3, not here: upstream also gates on `!player->GetMap()->Instanceable()` (`World.cpp:2016`) and `online.values()` has no such filter; `OnlinePlayer` now carries `map_id`, so F3 is implementable whenever it is picked up.

## F3 (informational caveat): `!Instanceable()` filter absent on ZoneUnderAttack [severity: informational]
- C++: `SendZoneUnderAttackMessage` (`:1992`) and `SendDefenseMessage` (`:2016`) gate on
  `!player->GetMap()->Instanceable()` — instance players do not receive these alerts.
- Rust: `world.rs:6114` (`ZoneUnderAttack`) broadcasts to all `online` of the defending team with
  no map/instance filter; `OnlinePlayer` (`:7197`) carries no map id.
- Difference: none observable today (no instanced maps exist — ledger). Becomes a real gap when
  instancing lands (BG-gated). Recorded so it is not lost.

# Acknowledged divergences
- Manager singleton → owned registry/channels: `m_sessions` + the `AddSession`/`UpdateSessions`
  mutex-queue become the per-connection async flow + the `online` registry map. Behavior-preserving
  for the single-session case.
- `SendGlobalMessage`/`SendWorldText` → the registry `Announce` path (`:6097`, tagged
  `World::SendWorldText` LANG_SYSTEMMESSAGE) iterating `online.values()` — matches the C++
  `IsInWorld()` fan-out. GM `.announce` is wired; the only other non-admin caller
  (`GameEventMgr.cpp:747`, LANG_EVENTMESSAGE) is gated behind a config defaulting off.
- `SMSG_ZONE_UNDER_ATTACK` shipped (`world.rs:6114`, body = bare u32 zone id), opcode 0x254
  verified; defending-team filter matches `GetTeam() == team`.
- `SMSG_DEFENSE_MESSAGE` wire layout byte-for-byte correct; opcode 0x33B verified.
- `SendWorldTextToAboveSecurity` has no non-admin caller in the reachable set — admin-API-deferred.

# Deferred (tracked)
- `AddQueuedSession`/`RemoveQueuedSession`/`GetQueuedSessionPos`/`SendAuthWaitQue` — the login
  queue is only needed under a player cap (KNOWN); none configured, so intentionally absent.
- `KickAll`/`KickAllLess` — only callers are `ShutdownServ` / security-tier shutdown (admin/console)
  — admin-API-deferred.
- `SendServerMessage` — non-admin callers are all Eluna (out of scope); the remaining caller is the
  shutdown notice (admin). `SMSG_SERVER_MESSAGE` (0x291) has no gameplay-facing producer here.

# Ledger & tag discrepancies
- `crates/world-core/src/world.rs:608` tags `zone_under_attack` as
  `upstream: Creature::SendZoneUnderAttackMessage` (the caller), while the broadcast itself
  (`:6118`) is tagged `World::SendZoneUnderAttackMessage` (the implementation). Both accurate; the
  pair is split across two sites.
- The F1 "single-session-per-account" semantics from `AddSession_` are not represented anywhere —
  worth a ledger note.

# Out of scope
- `World::WarnAccount`, `BanAccount` (both overloads) — anticheat/admin ban plumbing (Do-NOT-port).
- Eluna `SendServerMessage` call sites.

# Coverage
- C++ symbols in slice: 11. Mapped via tags/translation: SendWorldText→`Announce` (6097),
  SendZoneUnderAttackMessage→`ZoneUnderAttack` (6114) + `wire::zone_under_attack_body`,
  SendDefenseMessage(+BroadcastText)→`send_defense_message` (31831), AddSession/UpdateSessions→
  per-connection flow (server.rs) + `Login`/`Logout` registry (5744/5908). Intentionally absent:
  SendServerMessage (admin/Eluna), KickAll/KickAllLess (admin), queue path (no player cap),
  SendWorldTextToAboveSecurity (GM-only).
- Opcodes verified vs `Opcodes.h`: SMSG_ZONE_UNDER_ATTACK 0x254, SMSG_SERVER_MESSAGE 0x291,
  SMSG_DEFENSE_MESSAGE 0x33B.
- Tests run: none. No golden byte test pins `SMSG_DEFENSE_MESSAGE`'s body; `zone_under_attack_body`
  has a unit test (`wire/src/lib.rs:855`). A golden test for the defense-message layout is a minor
  improvement.
