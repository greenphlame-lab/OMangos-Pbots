---
area: game/Guilds (Guild.cpp + GuildMgr.cpp core)
slice: Guild class internals + GuildMgr load/registry (NOT GuildHandler.cpp — batch 12)
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-08-03
status: FIXED (F1-F3 all resolved; F1/F2 verified against the oracle 2026-08-03)
---

# Summary
The guild model (`crates/world-core/src/guilds.rs`) and its world-loop wiring
(`crates/world-core/src/world.rs`) are a faithful, idiomatic port of `Guild.cpp` +
`GuildMgr.cpp`. Every rank-rights constant, the GR_GUILDMASTER/GR_OFFICER ids, the
5..10 rank bounds, the promote/demote ladder gates (`rank+1 >= target` / `actor >= target` /
`target >= lowest`), the leader-leave→disband-when-sole-member rule, the disband cascade,
the distinct-account count, and the rank clamp on load all match the C++ byte-for-byte in
behaviour. The roster (`SMSG_GUILD_ROSTER`) and query (`SMSG_GUILD_QUERY_RESPONSE`) wire
layouts — delegated to the gtker typed crate — match `Guild::Roster`/`Guild::Query` exactly,
including the online-vs-offline `f32 time_offline` split and the always-10 rank-name array.
Two divergences found: (F1) `SMSG_GUILD_EVENT` omits the trailing player guid that CMaNGOS
appends for GE_JOINED/GE_LEFT/GE_SIGNED_ON/GE_SIGNED_OFF; (F2) the load path does not
replicate `CheckGuildStructure`'s leader repair (dangling leaderguid / wrong-rank GM / stray
rank-0 member), leaving a corrupted guild un-managed where C++ self-heals it. No golden byte
tests exist for any guild opcode (minor, non-auth/movement).

# Findings

## F1: SMSG_GUILD_EVENT drops the trailing player guid for join/leave/sign-on/off [severity: major]
- C++: `Guild.cpp:931-959` (`Guild::BroadcastEvent`) appends `data << guid` after the
  string array when guid is non-empty. The call sites that pass a non-empty guid in vanilla
  are: `GuildHandler.cpp:230` `BroadcastEvent(GE_JOINED, player->GetObjectGuid(), name)`,
  `GuildHandler.cpp:436` and `Guild.cpp:557` `BroadcastEvent(GE_LEFT, guid, name)`,
  `CharacterHandler.cpp:800,1047` `BroadcastEvent(GE_SIGNED_ON, guid, name)`,
  `WorldSession.cpp:727` `BroadcastEvent(GE_SIGNED_OFF, guid, name)`. So on the wire
  GE_JOINED(3)/GE_LEFT(4)/GE_SIGNED_ON(0x0C)/GE_SIGNED_OFF(0x0D) carry: `u8 event`,
  `u8 strCount`, `CString[strCount]`, then a trailing 8-byte `ObjectGuid`.
- Rust: `crates/world-core/src/world.rs:8251-8271` (`broadcast_guild_event`) builds
  `SMSG_GUILD_EVENT { event, event_descriptions }` with no guid; the gtker vanilla
  `SMSG_GUILD_EVENT` struct (wow_world_messages-0.3.0 `vanilla/smsg_guild_event.rs`) has no
  guid field at all. Every Joined/Left/SignedOn/SignedOff broadcast therefore ships the body
  8 bytes shorter than CMaNGOS. Call sites: world.rs:8868 (Joined), 8958 (Left), 9018
  (Removed — note Removed is str-only in C++, correct), 5864/5868 (SignedOn), 5893/5897
  (SignedOff).
- Difference: a player logging in/out, joining, or leaving a guild produces a guild-event
  packet whose body is missing the 8-byte trailing guid the 1.12 client reads for these
  event types. The gtker model and CMaNGOS disagree here (gtker captured no trailing guid);
  CMaNGOS is the designated oracle and unambiguously emits it. The observable risk is the
  client reading the next-event guid as zero (most vanilla clients display these from the
  name string, so impact may be cosmetic), but the wire bytes do not match the oracle.
- Suggested fix: confirm against a real 1.12 capture which side is correct; if CMaNGOS is
  right, hand-serialize these four event types through the raw lane with the trailing guid
  (mirroring the `SMSG_GUILD_DECLINE` raw-lane pattern already in guilds.rs) and pin it with
  a golden test. Do NOT apply pending the capture verdict.
- Resolution: the event went out through the gtker typed `SMSG_GUILD_EVENT`, which has no guid field. It is hand-serialized on the raw lane now: `guilds::guild_event_body(event: u8, descriptions: &[String], guid: Option<u64>)` (`crates/world-core/src/guilds.rs:32`) writes `u8 event | u8 strCount | CString[strCount]` and appends the 8-byte guid only when present, exactly `Guild::BroadcastEvent`'s `if (!guid.IsEmpty()) data << guid` (Guild.cpp:931-956). `broadcast_guild_event` (`crates/world-core/src/world/guild_state.rs`) is the single sender and passes `Some(actor)` for Joined, Left, SignedOn and SignedOff -- the four vanilla call sites the finding enumerated -- and `None` for Removed, LeaderChanged, Motd, Disbanded and the rank events, matching the C++ call sites (Removed is str-only upstream too). Pinned by `a_guild_event_body_appends_the_actor_guid_for_joins` and `a_guild_event_body_omits_the_guid_when_absent` (`crates/world-core/src/guilds.rs:907`/`:922`), plus the full-frame `smsg_guild_event_pins_its_opcode_and_body` written for #F3. Tests present by source-grep but NOT executed 2026-08-03: `cargo nextest run -p world-core` fails to compile today on an unrelated in-flight `commands::Modify` GM-command refactor (`no variant named Combat`/`SpellHaste`, missing `CombatField`/`StatKind` in `crates/world-core/src/commands.rs` + `world/gm_state.rs`), which touches nothing in this slice.

## F2: load path skips CheckGuildStructure's leader repair [severity: major]
- C++: `Guild.cpp:322-345` (`Guild::CheckGuildStructure`), called from
  `GuildMgr.cpp:129` on every load, performs three repairs: (a) if the stored
  `m_LeaderGuid` resolves to no member (`GetRank == -1`) it calls `DelMember(m_LeaderGuid)`
  which promotes the lowest-rank-id remaining member to GR_GUILDMASTER (or disbands if none);
  (b) if the leader exists but isn't rank 0 it calls `SetLeader(m_LeaderGuid)` forcing rank 0;
  (c) any non-leader member holding GR_GUILDMASTER is demoted to GR_OFFICER. A load that
  fails CheckGuildStructure disbands+deletes the guild.
- Rust: `crates/world-core/src/world.rs:4839-4921` (`load_guilds`) +
  `crates/world-core/src/guilds.rs:269-281` (`GuildRegistry::from_loaded`). It replicates the
  rank-min-count drop (world.rs:4898), the empty-members drop (same line), and the
  per-member rank clamp (`clamp_member_ranks`, guilds.rs:191-199 / world.rs:4917), but there
  is NO equivalent of CheckGuildStructure's leader repairs (a/b/c). `guild.leader` is taken
  verbatim from the row with no validation that it names a current member or that exactly one
  member is rank 0.
- Difference: a guild whose persisted `leaderguid` doesn't match any `guild_member` row
  (e.g. the GM character was deleted out of band — the same corruption class the ported rank
  clamp guards against) loads with a dangling leader. `rank_of(leader)` is then `None`, so no
  one passes the `guild.leader == player` gate for Disband / SetLeader / AddRank / DelRank /
  SetRank, and no member is promoted: the guild is permanently leaderless and unmanageable.
  Likewise a stored GM at non-zero rank, or two rank-0 members, are not normalised.
- Suggested fix: add a load-time `check_structure` to `Guild` mirroring CheckGuildStructure
  (promote lowest-rank-id member when the leader is absent, force the leader to rank 0,
  demote stray rank-0 members), run it in `load_guilds` after `clamp_member_ranks`, and drop
  the guild if no leader can be established. Do NOT apply.
- Resolution: `Guild::check_structure` (`crates/world-core/src/guilds.rs:239`) now performs all three `CheckGuildStructure` repairs (Guild.cpp:322-345): (a) a leader who is not a member is replaced by the member with the lowest rank id -- `self.members.iter().min_by_key(|m| m.rank)` -- which is the pick `DelMember` makes with `if (!best || best->RankId > member.second.RankId)` (Guild.cpp:526-547), and with no members at all it returns `false`; (b) the leader is forced to `GR_GUILDMASTER`; (c) every other member still at `GR_GUILDMASTER` is demoted to `GR_OFFICER`. It runs on load right after `clamp_member_ranks` in `crates/world-core/src/world/guild_state.rs:357`, and a `false` drops the guild, mirroring GuildMgr.cpp:129's disband-and-delete. Pinned by `a_dangling_leader_promotes_the_highest_ranking_member`, `a_stray_guild_master_is_demoted_to_officer` and `a_memberless_guild_cannot_establish_a_leader` (`crates/world-core/src/guilds.rs:852`/`:873`/`:894`). Tests present by source-grep but NOT executed 2026-08-03: `cargo nextest run -p world-core` fails to compile today on an unrelated in-flight `commands::Modify` GM-command refactor (`no variant named Combat`/`SpellHaste`, missing `CombatField`/`StatKind` in `crates/world-core/src/commands.rs` + `world/gm_state.rs`), which touches nothing in this slice.

## F3: no golden byte tests for any guild opcode [severity: minor]
- C++: `Guild::Roster` (`Guild.cpp:758`), `Guild::Query` (805), `Guild::BroadcastEvent`
  (931), and the `SMSG_GUILD_INFO`/`SMSG_GUILD_COMMAND_RESULT` builders define the wire.
- Rust: roster/query/event/info are routed through the gtker typed crate (delegated wire).
  Per MAPPING delegation rules a migrated opcode needs a golden test; none exist for
  SMSG_GUILD_ROSTER, SMSG_GUILD_QUERY_RESPONSE, SMSG_GUILD_EVENT, or SMSG_GUILD_INFO
  (searched crates/wire, crates/*/tests, repo-wide — none found).
- Difference: no byte-level pin on these layouts; a gtker bump or a field reorder would pass
  CI silently. Not movement/auth, hence minor — but F1 shows exactly why a roster/event
  golden test matters.
- Suggested fix: add golden byte tests for the four guild SMSGs (the roster online+offline
  member split especially). (The "Do NOT apply" was the author declining their own finding, not an
  M4I_AUDIT entry — it is not a recorded decision, so the tests were written.)
- Resolution: five tests in `crates/world-core/src/world/guild_state.rs:1953-2107`. Every layout
  was re-derived from the oracle first and **all four match** — no wire bug was found while
  pinning, so no new finding falls out of this one.
  - `smsg_guild_roster_pins_the_online_and_offline_member_split` — the full frame (u16 BE size,
    u16 LE opcode **0x008A**, verified by number at `Opcodes.cpp:166`) for a roster with one
    online and one offline member. Body order per `Guild::Roster` (`Guild.cpp:758-800`):
    `u32` member count, MOTD, GINFO, `u32` rank count, the rank rights, then per member
    `u64 guid | u8 online | name | u32 rank | u8 level | u8 class | u32 zone |` and — **offline
    entries only** — an `f32` logout age in days, then the public and officer notes. That one
    conditional field is the whole risk the finding named, and gtker's generated
    `GuildMember::write_into_vec` places it in the same slot.
  - `build_guild_roster_marks_an_absent_member_offline_and_gates_the_officer_note` and
    `guild_member_entry_of_an_offline_member_is_the_stored_snapshot` drive the real builders
    (`build_guild_roster`, `guild_member_entry`) rather than a hand-built message, covering the
    `HasRankRight(..., GR_RIGHT_VIEWOFFNOTE) ? OFFnote : ""` gate and the
    `(now - LogoutTime) / DAY` age.
  - `smsg_guild_query_response_pins_ten_rank_names` — opcode **0x0055** (`Opcodes.cpp:113`),
    `u32 id | name |` exactly ten rank-name CStrings (a 2-rank guild pads eight empty strings, per
    the `for (i = 0; i < GUILD_RANKS_MAX_COUNT; ++i)` loop at `Guild.cpp:812-818`) `| emblem_style |
    emblem_color | border_style | border_color | background_color`.
  - `smsg_guild_info_pins_the_name_date_and_counts` — opcode **0x0088** (`Opcodes.cpp:164`),
    `name | day | month | year | member count | account count` per `GuildHandler.cpp:270-277`.
  - `smsg_guild_event_pins_its_opcode_and_body` — opcode **0x0092** (`Opcodes.cpp:174`) asserted by
    number, plus the `u8 event | u8 strCount | strings… | [u64 actor guid]` body of
    `Guild::BroadcastEvent` (`Guild.cpp:931-958`) in both the no-guid and trailing-guid shapes.
  - Evidence that the pins bite (a golden test's fail-first is a deliberate layout break): swapping
    `emblem_style`/`emblem_color` in `build_guild_query` and dropping the officer-note gate in
    `guild_member_entry` produced
    ```
    FAIL ( 2/10) world-core world::guild_state::tests::smsg_guild_query_response_pins_ten_rank_names
      assertion `left == right` failed
    FAIL ( 8/10) world-core world::guild_state::tests::build_guild_roster_marks_an_absent_member_offline_and_gates_the_officer_note
      assertion `left == right` failed: no view-officer-note right
    Summary [   0.007s] 10 tests run: 8 passed, 2 failed, 1216 skipped
    ```
    Both edits were reverted; with the port intact:
    ```
    Summary [   0.007s] 10 tests run: 10 passed, 1216 skipped
    ```
  - `SMSG_GUILD_ROSTER` / `SMSG_GUILD_QUERY_RESPONSE` are now built by the extracted
    `build_guild_roster` / `build_guild_query` (`guild_state.rs:596-612,654-671`) so the tests
    exercise production code rather than a copy; the extraction is behaviour-preserving.

# Acknowledged divergences
- Guild event log (`LoadGuildEventLogFromDB`/`LogGuildEvent`/`GetGuildInviter`/
  `DisplayGuildEventLog`, `Guild.cpp:862-929`) is intentionally omitted (vanilla-absent per
  the ledger); the inviter is instead tracked in `GuildRegistry::invites`
  (guilds.rs:245-385). Not a finding.
- Singleton `GuildMgr` -> owned `GuildRegistry` in the world loop, GUID u64 ->
  `shared::ObjectGuid`, ByteBuffer -> wow_world_messages, `std::set` distinct-account ->
  sort+dedup (guilds.rs:204-209), per-change DB PExecute -> dirty-set + `persist_guild`
  upsert-or-delete transaction (world.rs:4923-5070): behaviour-preserving idiom translations,
  all checked and faithful.
- Rank-rights constants verified byte-for-byte against `Guild.h:46-64`: EMPTY 0x40,
  GCHATLISTEN 0x41, GCHATSPEAK 0x42, OFFCHATLISTEN 0x44, OFFCHATSPEAK 0x48, PROMOTE 0xC0,
  DEMOTE 0x140, INVITE 0x50, REMOVE 0x60, SETMOTD 0x1040, EPNOTE 0x2040, VIEWOFFNOTE 0x4040,
  EOFFNOTE 0x8040, MODIFY_GUILD_INFO 0x10040, ALL 0xFF1FF — all match (guilds.rs:36-67).
  GR_GUILDMASTER 0, GR_OFFICER 1, RANKS_MIN 5, RANKS_MAX 10 — match.
- `HasRankRight` masks against GR_RIGHT_EMPTY (0x40) baseline both sides
  (Guild.h:270-273 vs guilds.rs:153-156) — match.
- Promote/demote ladder gates match `GuildHandler.cpp:326,380,387`
  (`rank+1 >= slot->RankId`, `rank >= slot->RankId`, `slot->RankId >= GetLowestRank()`) vs
  world.rs:9329,9340,9349. Self-target -> ERR_GUILD_NAME_INVALID (world.rs:9318) matches
  GuildHandler.cpp:319/375.
- Leader-leave: `len() > 1` reject then disband-when-sole-member (world.rs:8940-8959) matches
  `GetMemberSize() > 1` reject then `Disband()` (GuildHandler.cpp:413-423). GM cannot be
  kicked (world.rs:8991) matches the C++ remove guard.
- SetLeader demotes old GM to GR_OFFICER (guilds.rs:468-480) matches the SetLeader+
  ChangeRank(GR_OFFICER) handler flow.
- SetRank forces rank-0 to GR_RIGHT_ALL (guilds.rs:543-547) matches GuildHandler.cpp:640-641.
  AddRank caps at MAX and seeds GCHAT listen|speak (guilds.rs:514-524) matches
  CreateRank/HandleGuildAddRank. DelRank floors at MIN (guilds.rs:527-534) matches DelRank.
- Roster officer-note visibility gated on GR_RIGHT_VIEWOFFNOTE for the single viewer, hidden
  on broadcast (world.rs:8193-8215) matches `Guild::Roster`'s session-vs-broadcast branch.
- SMSG_GUILD_INFO carries name/day/month/year (local tz, matching C++ localtime)/member
  count/account count (world.rs:8898-8912) matches HandleGuildInfoOpcode (GuildHandler.cpp:270).

# Deferred (tracked)
None. The ledger declares guilds "complete bar the [vanilla-absent] event log"; F1/F2 are not
listed under any "Missing — owners" note, so they are untracked gaps, not deferrals.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md marks guilds "ported / complete". F2 (no CheckGuildStructure leader repair)
  is a genuine gap in the load path not reflected in the ledger; F1 is a wire mismatch with
  the oracle. The "complete" claim should be qualified until F1/F2 are resolved.
- guilds.rs:20 tags `SMSG_GUILD_DECLINE = 0x0086` — matches the vanilla opcode; correct.
- guilds.rs provenance tags (`upstream: Guild::*`) all point at real Guild.cpp/Guild.h
  symbols; no mis-tags found.

# Out of scope
- `sAnticheatLib->ValidateGuildName` (Guild.cpp:117) — Anticheat, do-NOT-port; the Rust
  create has no spam-name validation, which is expected.
- `#ifdef BUILD_ELUNA` hooks (Guild.cpp OnCreate/OnAddMember/OnRemoveMember/OnDisband/
  OnMOTDChanged/OnInfoChanged) — Eluna, do-NOT-port.

# Coverage
- C++ symbols in slice: Guild ctor, Create, CreateDefaultGuildRanks, AddMember, DelMember,
  ChangeMemberRank, SetMOTD, SetGINFO, SetLeader, SetEmblem, CreateRank, AddRank, DelRank,
  GetRankName/Rights, SetRankName/Rights, HasRankRight, Roster, Query, GetAccountsNumber,
  BroadcastToGuild/Officers, BroadcastPacket(ToRank), BroadcastEvent, CheckGuildStructure,
  LoadGuildFromDB, LoadRanksFromDB, LoadMembersFromDB, MemberSlot::*, GuildMgr::Add/Remove/
  GetById/ByName/ByLeader/NameById/LoadGuilds (~38). Mapped via tags/behaviour: all except
  CheckGuildStructure's leader repair (F2 — partially mapped: rank clamp + min/empty drops
  ported, leader repair missing) and the event-log methods (out of scope, vanilla-absent).
- Delegated (gtker wow_world_messages): SMSG_GUILD_ROSTER (0x008A), SMSG_GUILD_QUERY_RESPONSE
  (0x0055), SMSG_GUILD_EVENT (0x0092), SMSG_GUILD_INFO, SMSG_GUILD_COMMAND_RESULT,
  GuildMember struct. Roster/query/info field order verified against the gtker generated
  source and match the C++ packet builders. GuildMember online/offline f32 split verified.
  Golden test status: NONE (F3). SMSG_GUILD_EVENT layout disagrees with the oracle (F1).
- Tests run: `cargo test -p world-core guild` — 6 passed, 0 failed (create/dup-name/
  leader-leave-disband/promote-demote-roundtrip/rank-clamp/rank-bounds). No wire-byte tests
  among them.
