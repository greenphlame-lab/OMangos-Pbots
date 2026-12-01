---
area: handlers / GuildHandler
slice: all CMSG/MSG guild opcode handlers in GuildHandler.cpp (Query, Create, Invite, Accept, Decline, Info, Roster, Promote, Demote, Leave, Remove, Disband, Leader, MOTD, SetPublicNote, SetOfficerNote, Rank, AddRank, DelRank, InfoText, SaveGuildEmblem) — handler fidelity: parse, rank-permission gates, cross-faction gate, unhandled opcodes
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-08-03
status: PARTIAL (F1 still open — the rank-admin not-in-guild toast sends 0x0A instead of ERR_GUILD_PLAYER_NOT_IN_GUILD 0x09)
---

# Summary
All 20 vanilla guild opcode handlers in `GuildHandler.cpp` are dispatched and
routed (server.rs:1452-1614) to a single `handle_guild_request` arm-per-opcode
(world.rs:8104-8548), plus the map-side `save_guild_emblem` for the
vendor-interaction half (world.rs:12507-12568). The rank-permission gates are
faithful and the rights bit-constants match the C++ header **byte-for-byte**,
including the subtle `(rights & right) != GR_RIGHT_EMPTY` (0x40) masking
(guilds.rs:36-66, :154-155 vs Guild.h:48-63, :272), the GM-rank → `GR_RIGHT_ALL`
override on SetRank (guilds.rs:543 vs GuildHandler.cpp:640-641), the
add-rank max-count cap (guilds.rs:516 vs GuildHandler.cpp:669), and the
promote/demote rank-ordering math (`rank + 1 >= slot->RankId`, etc.). The
PERMISSIONS/LEADER_LEAVE both-0x08 fold is preserved via the typed
`GuildCommandResult::GuildPermissionsOrLeader`. Two real divergences exist, both
minor: (F1) the three leader-only rank-administration opcodes (CMSG_GUILD_RANK /
ADD_RANK / DEL_RANK) **silently drop** the not-in-guild and not-leader cases
instead of sending the `SMSG_GUILD_COMMAND_RESULT` toast the C++ sends; and (F2)
the cross-faction gate on **Accept** derives the guild's team from any online
member rather than the leader's race, so it is skipped entirely if no guild
member is online at accept time (a narrow edge). The event-log opcodes are
correctly vanilla-absent. The two-side-interaction config knob is unmodeled but
the port hardcodes the default-config behavior, which is identical on a stock
server.

# Findings

## F1: CMSG_GUILD_RANK / ADD_RANK / DEL_RANK silently drop the not-in-guild and not-leader cases (no command-result toast) [severity: minor]
- C++: src/game/Guilds/GuildHandler.cpp:610-647 (`HandleGuildRankOpcode`),
  :649-676 (`HandleGuildAddRankOpcode`), :678-699 (`HandleGuildDelRankOpcode`).
  Each sends a visible result on both rejection paths: not-in-guild →
  `SendGuildCommandResult(GUILD_CREATE_S, "", ERR_GUILD_PLAYER_NOT_IN_GUILD)`
  (Rank :622, AddRank :659, DelRank :685); not-leader →
  `SendGuildCommandResult(GUILD_INVITE_S, "", ERR_GUILD_PERMISSIONS)`
  (Rank :629, AddRank :665, DelRank :691).
- Rust: crates/world-core/src/world.rs:8485-8521. All three arms guard with
  bare `let Some(guild_id) = registry.guild_id_of(player) else { return; };`
  (SetRank :8490-8492, AddRank :8501-8503, DelRank :8512-8514) and
  `if registry.guild(guild_id).map(|g| g.leader) != Some(player) { return; }`
  (:8493-8495, :8504-8506, :8515-8517) — every rejection is a silent `return`
  with no `send_guild_result(...)` / `err(...)`. Contrast the sibling
  leader-only opcodes Disband (:8410-8416) and SetLeader (:8424-8430), which
  DO send `GuildCommandResult::GuildPermissionsOrLeader` on the non-leader path.
- Difference: a CMSG_GUILD_RANK/ADD_RANK/DEL_RANK from a member who is not the
  guild master (or not in a guild) produces no `SMSG_GUILD_COMMAND_RESULT`, so
  the client shows no "You don't have permission" / "You are not in a guild"
  error. The retail client gates the rank-editing UI to the guild master, so a
  legitimate client never hits this; it surfaces only for a modified/out-of-band
  client. The security gate itself (the rank change is refused) holds — only the
  user-facing error feedback is missing.
- Suggested fix: mirror Disband/SetLeader — on the not-in-guild branch send
  `(GuildCommand::Create, "", GuildPlayerNotInGuild)` and on the not-leader
  branch `(GuildCommand::Invite, "", GuildPermissionsOrLeader)` for all three
  arms before returning. Do NOT apply.
- Status 2026-08-03: NOT resolved — the toast now fires but carries the WRONG result code on the not-in-guild branch of all three arms. Checked: the three opcodes are dispatched at HEAD (`ClientOpcodeMessage::CMSG_GUILD_RANK` / `CMSG_GUILD_ADD_RANK` / `CMSG_GUILD_DEL_RANK` in `bin/vanilla-world/src/server.rs` → `GuildRequest::SetRank` / `AddRank` / `DelRank`), and their arms in `handle_guild_request` (`crates/world-core/src/world/guild_state.rs`) do now `return err(...)` on both rejection paths instead of the bare `return` this finding reported — so the not-leader branch is right: `GuildCommand::Invite` = `GUILD_INVITE_S` = 0x01 (`Guild.h:69`) and `GuildCommandResult::GuildPermissionsOrLeader` = 0x08 = `ERR_GUILD_PERMISSIONS` (`Guild.h:88`), matching `GuildHandler.cpp:629/665/691`. The not-in-guild branch does not: all three arms send `GuildCommandResult::GuildPlayerNotInGuildS`, whose wire value is **0x0A** (`wow_world_base-0.3.0/src/inner/vanilla/guild_command_result.rs`, `Self::GuildPlayerNotInGuildS => 0xa`), where `HandleGuildRankOpcode:622`, `HandleGuildAddRankOpcode:659` and `HandleGuildDelRankOpcode:685` all send `ERR_GUILD_PLAYER_NOT_IN_GUILD` = **0x09** (`Guild.h:90`; the `_S` name-substituting variant at 0x0A is `Guild.h:91`, and upstream only ever pairs it with `GUILD_INVITE_S` and a real player name — e.g. `GuildHandler.cpp:181/313/369/497/562/599`). The port itself already gets this right elsewhere: the non-`S` `GuildCommandResult::GuildPlayerNotInGuild` is what the Info / Roster / MOTD / InfoText arms use in the same file, and it exists in the typed crate (`Self::GuildPlayerNotInGuild => 0x9`). Net effect: with the empty name string these three arms hand the client the `%s is not in your guild` string id instead of `You are not in a guild`. Missing: change `GuildCommandResult::GuildPlayerNotInGuildS` to `GuildCommandResult::GuildPlayerNotInGuild` in the SetRank, AddRank and DelRank arms of `handle_guild_request`. No test is cited by the ledger row and none exists for these arms.
- Resolution: FIXED — `GuildCommandResult::GuildPlayerNotInGuildS` → `GuildPlayerNotInGuild` in the
  `SetRank`, `AddRank` and `DelRank` arms of `handle_guild_request`
  (`crates/world-core/src/world/guild_state.rs`), three lines. Verified by number against the oracle
  header: `Guild.h:89` `ERR_GUILD_PLAYER_NOT_IN_GUILD = 0x09`, `:90` `..._S = 0x0A`, and
  `HandleGuildRankOpcode:622` / `HandleGuildAddRankOpcode:659` / `HandleGuildDelRankOpcode:685` all
  send the plain 0x09.
  **The four remaining `_S` sites in the file were checked and deliberately left alone** — `Remove`
  (`:1401`), `SetLeader` (`:1470`) and two more all pass a REAL `name` alongside
  `GuildCommand::Invite`, which is exactly the pairing upstream reserves `_S` for
  (`GuildHandler.cpp:181/313/369/497/562/599`). The three that were wrong are precisely the three
  passing `String::new()`, so `_S` handed the client the `%s is not in your guild` string with nothing
  to substitute.
  **A test now exists where the ledger row said none did**, and it drives the real
  `handle_guild_request` rather than a stub: it builds one online guildless player over a live
  `session_channel`, runs all three requests, and asserts both the result code and the empty string
  off the actual `SMSG_GUILD_COMMAND_RESULT`. RED against the pre-fix code:
  `left: GuildPlayerNotInGuildS / right: GuildPlayerNotInGuild`.
  Proved to cover all three arms, not just the first it reaches: reverting **only** the `DelRank` line
  still fails it, exactly one of world-core's 1,631 tests.
  `cargo clippy -p world-core --all-targets -D warnings` clean.

## F2: Guild::Accept cross-faction gate uses any online member's team, not the leader's race — skipped when no member is online [severity: minor]
- C++: src/game/Guilds/GuildHandler.cpp:221-223 (`HandleGuildAcceptOpcode`) —
  `if (!sWorld.getConfig(CONFIG_BOOL_ALLOW_TWO_SIDE_INTERACTION_GUILD) &&
  player->GetTeam() != sObjectMgr.GetPlayerTeamByGUID(guild->GetLeaderGuid()))
  return;`. `GetPlayerTeamByGUID` derives the team from the **leader's stored
  race**, so the comparison is always well-defined regardless of who is online.
- Rust: crates/world-core/src/world.rs:8234-8238 gates on
  `guild_team(registry, online, guild_id)`, and `guild_team`
  (world.rs:7997-8007) resolves the team from `online.get(&guild.leader)` or
  else the first online member; if neither the leader nor any member is online
  it returns `None`, and the `if let Some(leader_alliance) = ... && ...` short-
  circuits — the cross-faction check is skipped and the accept proceeds.
- Difference: on a stock server the inviter (a guild member) just sent the
  invite, so a member is virtually always online and the result matches. The
  narrow divergence: if every guild member logs off in the invite window, a
  cross-faction accept that retail would reject (team derived from the offline
  leader's race) is allowed here. Also conceptual: the Rust team is "any member's
  faction" rather than specifically the leader's; identical in practice because
  the invite gate keeps a guild single-faction.
- Suggested fix: derive the guild team from the leader's stored race (the same
  race→team mapping used elsewhere) so the gate is independent of online state,
  matching `GetPlayerTeamByGUID(leader)`. (The report's own "Do NOT apply" was the
  author declining their own finding, not an M4I_AUDIT entry — it is not a decision,
  so the finding was fixed.)
- Resolution: the "blocked on a characters pool" premise was **false** —
  `vanilla.character` is read through the same `sim.pool` at
  `crates/world-core/src/entities/misc_db.rs:212`. The roster now carries each member's
  race in memory (`MemberSlot::race` / `NewMember::race`,
  `crates/world-core/src/guilds.rs:116-121,320-321`, filled at
  `guilds.rs:417,478`), resolved once at load by `member_races`
  (`crates/world-core/src/world/guild_state.rs:234-254`, one
  `SELECT guid, race FROM vanilla.character WHERE guid = ANY($1)`) and from the live
  `OnlinePlayer::race` in `new_guild_member` / `stored_race` for a member who joins
  while offline (`guild_state.rs:760-786`). `guild_team` is now
  `guild_team(registry, guild_id) -> Option<bool>` reading the **leader's** slot race
  (`guild_state.rs:749-762`), which answers with nobody online — exactly
  `ObjectMgr::GetPlayerTeamByGUID` (`ObjectMgr.cpp:2410-2427`), whose online branch
  reads the live race and whose offline branch reads the `characters` row.
  `None` models `TEAM_NONE` (leader with no character row), so the Accept gate is now
  written `if guild_team(registry, guild_id) != Some(entry.alliance) { return; }`
  (`guild_state.rs:1215-1222`) — `TEAM_NONE` matches neither team upstream, so a `None`
  must **refuse**, not skip. `vanilla.guild_member` has no race column and none was
  added: the value is derived at load, so there is no schema change and no migration.
  - RED (before, `guild_team` still reading the online directory):
    ```
    FAIL (16/22) world-core world::guild_state::tests::an_offline_alliance_leader_still_reports_the_guild_team
      assertion `left == right` failed: a human leader's guild is Alliance even with nobody online
        left: None
       right: Some(true)
    FAIL (19/22) world-core world::guild_state::tests::an_offline_horde_leader_still_reports_the_guild_team
      assertion `left == right` failed: an orc leader's guild is Horde even with nobody online
        left: None
       right: Some(false)
    Summary [   0.011s] 22 tests run: 20 passed, 2 failed, 1192 skipped
    ```
  - GREEN (after, reading the leader's stored race):
    ```
    PASS world-core world::guild_state::tests::a_leader_with_no_character_row_reports_no_team
    PASS world-core world::guild_state::tests::an_offline_alliance_leader_still_reports_the_guild_team
    PASS world-core world::guild_state::tests::an_offline_horde_leader_still_reports_the_guild_team
    PASS world-core world::guild_state::tests::an_unknown_guild_reports_no_team
    Summary [   0.011s] 22 tests run: 22 passed, 1192 skipped
    ```
  - Reachability, measured against the live DB, and what the new gate makes live:
    `vanilla.guild` holds 92 rows; **0** guild leaders and **0** guild members lack a
    `vanilla.character` row, so the `TEAM_NONE` refusal path is unreachable on live data
    and cannot lock anyone out of an existing guild. But **18 of those 92 guilds are
    already mixed-faction** (grouping `guild_member` by guild and counting distinct
    `race IN (1,3,4,7)` yields two teams for 18 ids), so the change is not inert for
    them: the old `guild_team` answered with *whichever* member happened to be online,
    making the Accept gate nondeterministic for a mixed guild — an Alliance applicant to
    a mixed guild was admitted or refused depending on who was logged in. It is now
    always the leader's team, which is what `GetPlayerTeamByGUID(leader)` returns. Both
    directions of that change move toward upstream. The gate runs only on Accept, never
    on login or roster reads, so no existing cross-faction member is evicted.
  - Suspected cause of those 18, offered as a hypothesis and not proven here: the Invite
    gate already refuses cross-faction (`GuildHandler.cpp:114-119` → `world.rs:8169-8180`),
    so they cannot have formed through the player path. The bot guild factory, which reads
    the leader's team from `WorldCommand::FactoryGuildSummary`, gets team `1` (Horde) for
    **every** offline leader because of the decode bug filed below as F3 — a plausible
    route for Alliance bots to be seeded into guilds led by Horde characters. Worth
    confirming when F3 is fixed.

## F3: the offline-leader team lookup in `FactoryGuildSummary` asks sqlx for `i32` from a `smallint` column, so every offline guild leader reads as race 0 (Horde) [severity: minor]
- C++: `src/game/Globals/ObjectMgr.cpp:2410-2427` (`ObjectMgr::GetPlayerTeamByGUID`) — online
  players answer from the live race, everyone else from
  `SELECT race FROM characters WHERE guid = '%u'`, and only a **missing row** yields `TEAM_NONE`.
- Rust: `crates/world-core/src/world.rs:12214-12238`, the `WorldCommand::FactoryGuildSummary` arm,
  tagged in-source `upstream: GetPlayerTeamByGUID(guild->GetLeaderGuid())`. Its offline branch is
  `sqlx::query_scalar::<_, i32>("SELECT race FROM vanilla.character WHERE guid = $1")`, but
  `vanilla.character.race` is `smallint`. sqlx's default `Type::compatible` is an exact type-OID
  match, so this is a hard decode error, which the surrounding
  `.await.ok().flatten().and_then(...).unwrap_or(0)` silently swallows.
- Difference: for **every** guild whose leader is offline, `leader_race` is `0`, and
  `u8::from(!is_alliance_race(0))` is `1` — the summary reports the guild as **Horde**
  unconditionally. Upstream reports the leader's real team. Verified empirically against the live
  DB rather than by inspection:
  ```
  race as i32 -> Err(ColumnDecode { index: "0", source: "mismatched types; Rust type `i32`
                     (as SQL type `INT4`) is not compatible with SQL type `INT2`" })
  race as i16 -> Ok(Some(3))
  ```
  The rest of the repo already reads these `smallint` columns as `i16` —
  `crates/playerbot-host/src/random_mgr_world.rs:598` (`race`), `:583` (`level`),
  `crates/playerbot-host/src/item_world.rs:1644` (`class`) — so `world.rs:12224` is the outlier.
- Reachability, measured: `vanilla.guild` holds 92 rows and every leader has a character row, so
  the bug fires whenever the leader is simply logged off — the common case for the random-bot
  population that consumes this summary.
- Suggested fix: change the decode type to `i16` (one word), matching the repo's other reads of
  that column. Not applied here: `crates/world-core/src/world.rs` was outside this dispatch's
  allowed files.
- Resolution: decode type changed to `i16`, matching `vanilla.character.race`'s `smallint` and the
  repo's other reads of it. `crates/world-core/src/world.rs:12223` (the `WorldCommand::FactoryGuildSummary`
  arm), with an in-source note on why `i32` was a hard decode error rather than a widening.
  Reproduced independently before the change with a standalone sqlx 0.9 probe against the live DB
  (same crate features as the workspace), not by inspection:
  ```
  guid=264
  race as i32 -> Err(ColumnDecode { index: "0", source: "mismatched types; Rust type `i32`
                     (as SQL type `INT4`) is not compatible with SQL type `INT2`" })
  race as i16 -> Ok(Some(3))
  ```
  No unit test: the arm lives in the world-registry task and needs a live `PgPool`, so there is no
  harness for it — the transcript above is the evidence, and the fix is a decode-type change with
  no branch of its own.
- Crate-wide sweep for the same mistake (asked for alongside the fix): every
  `query_scalar::<_, i32>` and every `query_as` tuple across `crates/` and `bin/` was cross-checked
  against `information_schema.columns` for the live `vanilla`/`realm` schemas. **`world.rs:12223`
  was the only one.** Checked and correct: `map_data_reads.rs:1905/2938` + `bot_ops.rs:3525` +
  `playerbots.rs:549` + `random_factory_world.rs:125/143/217/476/494` (all `integer`);
  `random_mgr_world.rs:618` (`SELECT 1`, an INT4 literal); every `smallint` read already uses `i16`
  (`map_data_reads.rs:2677/2885`, `bot_ops.rs:4496`, `item_world.rs:1644`,
  `random_mgr_world.rs:583/598/465`, `guild_state.rs:246/800`, `loot_state.rs:196/325`,
  `item_helpers.rs:165`, `playerbots.rs:596`, `random_factory_world.rs:292/516`); every `bigint`
  read already uses `i64` (`spell_template.id`, `ai_playerbot_random_bots.value`,
  `character_social.contact_guid`, `item_template.sellprice`, `auction.owner_guid`).

# Acknowledged divergences
- **Cross-faction Invite gate** (GuildHandler.cpp:114-119, ERR_GUILD_NOT_ALLIED)
  is faithfully reproduced at world.rs:8169-8180 by comparing the inviter's and
  target's `alliance` flag from the online directory. The
  `CONFIG_BOOL_ALLOW_TWO_SIDE_INTERACTION_GUILD` knob is unmodeled (rg found no
  two-side config anywhere); the port hardcodes the *default* (knob off =
  refuse), which is observably identical on a stock server. Noted, not a finding.
- **Ignore short-circuit on Invite** (GuildHandler.cpp:110-112 — `HasIgnore` →
  OK-but-no-invite) reproduced at world.rs:8161-8168.
- **Invite rights gate** `HasRankRight(GR_RIGHT_INVITE)` (GuildHandler.cpp:135) →
  world.rs:8197; Remove `GR_RIGHT_REMOVE` (:172) → world.rs:8356; Promote
  `GR_RIGHT_PROMOTE` (:304) → world.rs:8585 (via handle_guild_rank_change);
  Demote `GR_RIGHT_DEMOTE` (:359) → world.rs:8585; MOTD `GR_RIGHT_SETMOTD`
  (:524) → world.rs:8458; SetPublicNote `GR_RIGHT_EPNOTE` (:553) →
  world.rs:8685-8689; SetOfficerNote `GR_RIGHT_EOFFNOTE` (:590) →
  world.rs:8685-8689; InfoText `GR_RIGHT_MODIFY_GUILD_INFO` (:726) →
  world.rs:8472. All map to the correct rights bit and all (except the F1 trio)
  send the permission result.
- **InfoText permission denial reports under GUILD_CREATE_S** (not GUILD_INVITE_S
  like the others) — GuildHandler.cpp:726-730; faithfully reproduced and
  commented at world.rs:8475-8482.
- **Promote/Demote rank-ordering math**: `rank+1 >= slot->RankId` (promote,
  :326), `rank >= slot->RankId` (demote same/higher, :380), `slot->RankId >=
  GetLowestRank()` (demote lowest, :387), and the self-target `ERR_GUILD_NAME_INVALID`
  (:317/:373) all reproduced at world.rs:8605-8646 with matching codes.
- **Remove gates**: GM-not-kickable → leader-leave code (:185-189) at
  world.rs:8375-8381; `GetRank() >= slot->RankId` too-high (:192) at
  world.rs:8382-8388; last-member-removed → Disband (:202-206) at
  world.rs:8393-8394.
- **Leave**: leader-with-members → leader-leave (:413-417) at world.rs:8325-8332;
  leader-alone → Disband (:419-423) at world.rs:8324-8339; member leave sends
  `ERR_PLAYER_NO_MORE_IN_GUILD` (:425) at world.rs:8344-8348; last member →
  Disband (:427-431) at world.rs:8338-8339.
- **SetLeader**: leader-only gate (:481), old leader → GR_OFFICER, new → GM
  (:501-502) at world.rs:8424-8445 + guilds.rs:467-476.
- **SetRank GM→GR_RIGHT_ALL override** (:640-641) at guilds.rs:543-547;
  **AddRank cap at GUILD_RANKS_MAX_COUNT** (:669) at guilds.rs:516;
  AddRank default rights `GCHATLISTEN|GCHATSPEAK` (:672) at guilds.rs:520.
- **SaveGuildEmblem** (MSG_SAVE_GUILD_EMBLEM, :735-783): tabard-designer-flag +
  interaction-distance vendor check (world.rs:12524-12533), no-guild
  (:12534-12536), not-guild-master (:12537-12539), 10-gold cost / not-enough-money
  (:12540-12542), money debit + persist (:12543-12556), success reply
  (:12557) then Query re-send (:12558-12567). The `GuildEmblemResult` enum is the
  typed crate's (`NoMessage`=0x5 = ERR_GUILDEMBLEM_INVALIDVENDOR, commented at
  :12531). Constants verified: TABARD_DESIGNER 0x0400 (world.rs:12510 vs Unit.h
  NPCFlags), INTERACTION_DISTANCE 5.0 (:12512), 10*GOLD = 100000 copper (:12514).
- **Parse-order idiom**: C++ SetPublicNote/SetOfficerNote read `name` first, then
  read `PNOTE`/`OFFNOTE` only after the gates pass (:566, :603); the typed crate
  decodes both fields up-front. Behavior-preserving (no partial-read side effect
  on a server-rejected packet). Likewise `HandleGuildRank`'s
  `recvPacket.rpos(recvPacket.wpos())` warning-spam guards (:621, :628) are moot
  under typed decode.
- **Manager-singleton → map-owned-service** (`sGuildMgr` → `GuildRegistry`
  owned by the world task) and **GUID u64 → ObjectGuid**, **ByteBuffer →
  wow_world_messages** are the documented MAPPING idioms; not findings.
- **SMSG_GUILD_DECLINE hand-serialization** (world.rs:8262-8270): the typed
  crate has no vanilla SMSG_GUILD_DECLINE, so the cstring name is hand-written
  via `Outgoing::Raw { opcode: SMSG_GUILD_DECLINE, .. }` — matches
  GuildHandler.cpp:248-251 (`data << _player->GetName()`).

# Deferred (tracked)
- The guild **event log** (`LogGuildEvent` calls at GuildHandler.cpp:77, :145,
  :199, :228, :336, :397, :434 and the CMSG_GUILD_EVENT_LOG_QUERY family) is
  vanilla-absent (no such opcode in src/game/Server/Opcodes.cpp for 1.12) — the
  log is a TBC+ feature. The C++ calls are no-op-equivalent for the wire here
  (vanilla never queries the log), and the Rust port omits them. Matches the
  ledger's "[vanilla-absent] event log" note. Not a finding.

# Ledger & tag discrepancies
- The ledger claims guilds "complete bar the [vanilla-absent] event log." That is
  accurate at the opcode-dispatch level: every vanilla CMSG/MSG guild opcode is
  wired. F1 (silent rank-admin rejections) and F2 (online-derived Accept team)
  are *behavioral* fidelity gaps inside otherwise-present handlers, not missing
  opcodes, and neither is enumerated under any "Missing — owners" task — both are
  untracked-gap findings (minor) that should be added to the guilds partial-port
  note rather than treated as completeness regressions.
- The guild LOGIC (create/roster/ranks/notes/persistence) is swept under
  `guilds__Guild.md` per the dispatch instruction and was NOT re-audited here;
  this report covers only handler parse + permission-gate + dispatch fidelity.
- Provenance tags spot-checked: `handle_guild_request` (world.rs:8102) tags "the
  `GuildHandler` opcode family"; rights constants (guilds.rs:36-66) each tag the
  matching `GR_RIGHT_*` symbol and the VALUES match Guild.h:48-63 exactly;
  `has_right` (guilds.rs:153) tags the `!= GR_RIGHT_EMPTY` predicate (Guild.h:272)
  and the EMPTY value 0x40 is correct. No tag mismatches found.

# Out of scope
- Guild chat fan-out (`GuildRequest::Chat`, world.rs:8522-8526 / `fan_guild_chat`)
  — driven by CMSG_MESSAGECHAT, audited under the chat slice, not a GuildHandler
  opcode.
- Eluna hooks (`#ifdef BUILD_ELUNA` at GuildHandler.cpp:29-31) — MAPPING "Do NOT
  port".
- Roster/Query packet body construction (`Guild::Roster`/`Guild::Query`) — swept
  under guilds__Guild.md.

# Coverage
- C++ handlers in slice: 21 (`HandleGuildQuery`, `HandleGuildCreate`,
  `SendGuildInvite`, `HandleGuildInvite`, `HandleGuildRemove`, `HandleGuildAccept`,
  `HandleGuildDecline`, `HandleGuildInfo`, `HandleGuildRoster`,
  `HandleGuildPromote`, `HandleGuildDemote`, `HandleGuildLeave`,
  `HandleGuildDisband`, `HandleGuildLeader`, `HandleGuildMOTD`,
  `HandleGuildSetPublicNote`, `HandleGuildSetOfficerNote`, `HandleGuildRank`,
  `HandleGuildAddRank`, `HandleGuildDelRank`, `HandleGuildChangeInfoText`,
  `HandleSaveGuildEmblem`) + helpers `SendGuildCommandResult`,
  `SendSaveGuildEmblem`. All 20 client opcodes dispatched (server.rs:1452-1614);
  request logic at world.rs:8118-8548 + rank/note helpers :8566-8721 + emblem
  map handler :12507-12568. Missing handlers: none.
- Constants verified against upstream Guild.h: GUILD_RANKS_MAX_COUNT=10,
  GR_GUILDMASTER=0, GR_OFFICER=1, all 13 GR_RIGHT_* values (0x40..0x10040),
  GR_RIGHT_ALL=0x000FF1FF, GR_RIGHT_EMPTY=0x40 — all match (guilds.rs:25-66).
  Command codes GUILD_CREATE_S=0, INVITE_S=1, QUIT_S=3 and error codes
  PERMISSIONS=LEADER_LEAVE=0x08, NAME_INVALID=0x06, NOT_ALLIED=0x0C,
  RANK_TOO_HIGH_S=0x0D, RANK_TOO_LOW_S=0x0E, PLAYER_NO_MORE_IN_GUILD=0x00 — match;
  folded into the typed `GuildCommand`/`GuildCommandResult` (delegated).
- Delegated (gtker wow_world_messages): SMSG_GUILD_COMMAND_RESULT,
  SMSG_GUILD_INVITE, SMSG_GUILD_INFO, MSG_SAVE_GUILD_EMBLEM_Server,
  GuildEmblemResult, GuildCommand, GuildCommandResult — call sites use the typed
  models per MAPPING. SMSG_GUILD_DECLINE is hand-serialized (no vanilla model);
  verified against GuildHandler.cpp:248-251. No golden byte test located for the
  hand-written SMSG_GUILD_DECLINE cstring (low risk: single trailing-null name).
- Tests run: none available (no TEST_CMD supplied). guilds.rs unit tests cover
  create/rank-cap/rights but not the handler permission-toast paths in F1.
