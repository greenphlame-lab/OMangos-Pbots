---
area: channels
slice: channels__Channel (Channel.{h,cpp}, ChannelMgr.{cpp,h}, ChannelHandler.cpp)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-15
fixed: 2026-08-01
---

# Summary
The chat-channel subsystem is a faithful, idiomatic port. Every `ChatNotify` byte,
`ChannelMemberFlags` bit, `ChannelFlags` bit, the `CHANNEL_DBC_FLAG_*` mapping, and the
`SMSG_CHANNEL_NOTIFY` (0x099) wire layout were checked value-for-value against the upstream
headers and match. Join/leave/say/list, password, owner succession (moderators first), the
moderator/mute mode-change protocol (including the owner-protection rule), kick/ban/unban,
announcement/moderation toggles, faction-checked invite, and the per-notice hand-serialized
payloads all reproduce the reference's observable behavior, including the subtle
announce-then-insert / erase-then-announce orderings that decide whether the actor hears its own
join/leave/kick notice. The findings are all minor: one outright behavioral divergence in the
channel-name DBC pattern match, two small input-validation differences in the join path, the
absent guild-recruitment join gate, the absent ignore-list filtering on Say/Invite, and one
deliberate "fix" of an upstream owner-inquiry bug. None of the four DEFERRED items (GM bypass,
defense honor-rank gates, restricted-language, throttling) are findings.

# Findings

## F1: built-in channel name matching uses prefix/suffix anchoring, not substring-find [severity: minor]
- C++: DBCStores.cpp:734-774 (`GetChatChannelsEntryFor`) — for a `%s` pattern it strips the
  `%s` and matches with `wname.find(wpattern) != npos` (substring-anywhere of the
  prefix+suffix concatenation); for a no-`%s` pattern it does a full compare.
- Rust: crates/dbc/src/lib.rs:731-771 (`chat_channel_flags`) — splits on `%s` and requires
  `wanted.starts_with(prefix.trim()) && wanted.ends_with(suffix.trim())`, additionally trimming
  the prefix/suffix (so `"General - "` is matched as `"General -"`).
- Difference: for the standard vanilla patterns (`"General - %s"`, `"Trade - %s"`,
  `"LocalDefense - %s"`, `"GuildRecruitment - %s"`, plus the bare `"WorldDefense"` /
  `"LookingForGroup"`), `%s` is always terminal with an empty suffix, so a real client name like
  `"General - Elwynn Forest"` matches both. The two diverge only on (a) a name with leading
  garbage before the prefix (C++ still matches via `find`, Rust rejects on `starts_with`), and
  (b) the trimmed-vs-untrimmed prefix space. A normal 1.12 client cannot produce these, so the
  impact is the flag byte / never-announce status of a maliciously crafted name. Low risk.
- Suggested fix: match C++ by stripping `%s` to a single needle and using `wanted.contains(&needle)`
  for `%s` patterns (no trim), equality otherwise.
- Resolution: the matcher is now the free `chat_channel_pattern_matches` (crates/dbc/src/lib.rs:1952)
  — `%s` stripped to one needle and matched with `contains`, no trim, no length floor; a
  placeholder-less pattern is a full compare. `Dbc::chat_channel_flags` (crates/dbc/src/lib.rs:1246)
  calls it per row. Covered by `a_built_in_channel_pattern_matches_anywhere_in_the_name`, and the
  resulting flag bytes are pinned against the shipped `data/dbc` by the `#[ignore]`d
  `the_real_chat_channels_dbc_gives_guild_recruitment_the_guilded_join_gate_flags`
  (General 0x18, Trade 0x3C, LookingForGroup 0x18, GuildRecruitment 0x38, custom `None`).
- Fail-first transcript (before the fix):
  ```
  thread 'tests::a_built_in_channel_pattern_matches_anywhere_in_the_name' panicked at crates/dbc/src/lib.rs:1961:9:
  assertion failed: chat_channel_pattern_matches("general - %s", "general - ")
  Summary [0.003s] 1 test run: 0 passed, 1 failed, 16 skipped
  ```
  After: `PASS [0.002s] dbc tests::a_built_in_channel_pattern_matches_anywhere_in_the_name`.

## F2: over-length channel name is rejected instead of truncated [severity: minor]
- C++: ChannelHandler.cpp:22-56 (`CheckChatChannelNameAndPassword`) — a name > 128 is
  `utf8limit`-truncated to 128 and the join proceeds; a password > 128 is refused with a
  `CHAT_WRONG_PASSWORD_NOTICE`.
- Rust: crates/world-core/src/world.rs:6863-6866 (`handle_channel_request`, Join arm) —
  `if name.is_empty() || name.len() > 128 { return; }` drops the request entirely; there is no
  password-length check.
- Difference: a client sending a 130-byte channel name silently joins nothing in Rust, whereas
  upstream joins the 128-byte prefix. Practically only reachable by a non-stock client. Note also
  `name.len()` counts bytes against the C++ `utf8limit` which counts code points.
- Suggested fix: truncate to 128 (by UTF-8 boundary) rather than returning; optionally add the
  password-length refusal.
- Resolution: `CheckChatChannelNameAndPassword` is ported whole as
  `check_chat_channel_name_and_password` (crates/world-core/src/world/chat_state.rs:188): the name
  is truncated to 128 *bytes* and then walked back to the nearest `is_char_boundary`, so a
  multi-byte character straddling the limit is dropped rather than split (upstream's `utf8limit`
  does the same by `utf8::find_invalid`); invisible characters are collapsed; a >128-byte password
  returns the `CHAT_WRONG_PASSWORD_NOTICE` body. The `Join` arm
  (crates/world-core/src/world/chat_state.rs:258) keeps the empty-name silent drop and sends the
  `Err` body as a notice. Covered by
  `an_over_long_channel_name_is_truncated_on_a_character_boundary` (50×"あ" = 150 bytes → 126
  bytes / 42 chars) and `an_over_long_password_refuses_the_join`.
- Fail-first transcript (before the fix, helper carrying the old "drop it" body):
  ```
  FAIL world::chat_state::tests::an_over_long_channel_name_is_truncated_on_a_character_boundary
       panicked at crates/world-core/src/world/chat_state.rs:572:9
  FAIL world::chat_state::tests::an_over_long_password_refuses_the_join
       panicked at crates/world-core/src/world/chat_state.rs:585:14
  FAIL world::chat_state::tests::a_channel_name_with_escape_sequences_is_refused_for_plain_players_only
  FAIL world::chat_state::tests::a_channel_name_collapses_its_invisible_characters
  Summary 4 tests run: 0 passed, 4 failed, 1173 skipped
  ```
  After: `4 tests run: 4 passed, 1175 skipped`.

## F3: guild-recruitment join gate is absent [severity: minor]
- C++: Channel.cpp:94-95 (`Channel::Join`) — `if (player->GetGuildId() && (GetFlags() == 0x38)) return;`
  silently blocks a player who is already in a guild from joining the GuildRecruitment channel
  (flags 0x38 = GENERAL|NOT_LFG|CITY).
- Rust: crates/world-core/src/channels.rs:270-337 (`Channels::join`) — no guild-membership check;
  the join always proceeds. The dbc mapping does produce 0x38 for GuildRecruitment, so the gate
  would be reachable.
- Difference: a guilded player can join "GuildRecruitment - <city>" in the Rust port; upstream
  silently no-ops. Requires the join path to know the player's guild id, which the world task has
  (it owns the guild registry).
- Suggested fix: pass the caller's guild id into `join` and replicate the `flags == 0x38` gate.
- Resolution: `Channels::join` takes a `guild_id: u32` (crates/world-core/src/channels.rs:316) and,
  in upstream's position (after the already-member/banned/password checks, before the join
  announcement), returns with no notice at all when `guild_id != 0 && channel.flags == 0x38`
  (crates/world-core/src/channels.rs:377). The world task passes `me.guild_id` from the online
  directory (crates/world-core/src/world/chat_state.rs:273), which the owning map keeps fresh via
  `WorldCommand::PartyStats` — this is the first non-`playerbots` reader of that field.
  Constant checked, not assumed: dumping the shipped `data/dbc/ChatChannels.dbc` gives
  GuildRecruitment `flags = 0x20032` → `GENERAL|CITY|NOT_LFG` = 0x38 and General `0x3` → 0x18,
  Trade 0x3C, so GuildRecruitment is the only channel the gate can bite.
  Reachability (live DB, schema `vanilla`): 1,377 of 21,811 characters are guild members (6.3%).
  Covered by `a_guilded_player_is_silently_kept_out_of_guild_recruitment`.
- Fail-first transcript (before the gate, `guild_id` threaded but unused):
  ```
  thread 'channels::tests::a_guilded_player_is_silently_kept_out_of_guild_recruitment' panicked at
  crates/world-core/src/channels.rs:945:9: the gate is silent, not a refusal
  Summary 1 test run: 0 passed, 1 failed, 1155 skipped
  ```
  After: `PASS world-core channels::tests::a_guilded_player_is_silently_kept_out_of_guild_recruitment`.

## F4: ignore-list filtering on Say and Invite is not applied [severity: minor]
- C++: Channel.cpp:740-746 (`SendMessage`) drops recipients whose social list ignores the sender
  (moderators broadcast with an empty sender, bypassing the filter); Channel.cpp:717 suppresses
  the invite notice to a target that ignores the inviter.
- Rust: crates/world-core/src/channels.rs:403-432 (`say`) returns every member as a recipient with
  no ignore filter and no moderator-bypass distinction; `invite` (813-867) always emits the target
  notice.
- Difference: a player who has ignored the speaker still receives that speaker's channel lines and
  invites. This depends on the social/ignore subsystem; it is a cross-cutting gap rather than a
  channel-internal one, but it is an observable behavioral difference for the player and is not on
  the DEFERRED list.
- Suggested fix: have the world task filter `line.recipients` and the invite target through the
  online players' ignore lists, passing the moderator flag so moderators bypass.
- Correction to the report: the Say-side ignore filter *was* already present
  (crates/world-core/src/world/chat_state.rs, `ChannelRequest::Say` arm); what was missing is the
  moderator bypass and the whole invite side.
- Resolution (say): `ChannelLine` gained `ignore_source: Option<ObjectGuid>`
  (crates/world-core/src/channels.rs:252), set to `None` for a moderator — upstream's
  `SendMessage(data, moderator ? ObjectGuid() : guid)` with `if (!sender || !HasIgnore(sender))`
  treating the empty guid as "deliver to everyone". The Say arm now filters on that option
  (crates/world-core/src/world/chat_state.rs:319).
- Resolution (invite): `Channels::invite` takes an `InviteTarget { guid, alliance, ignores_inviter }`
  (crates/world-core/src/channels.rs:258) and withholds the `CHAT_INVITE_NOTICE` when the target
  ignores the inviter, while the inviter's `CHAT_PLAYER_INVITED_NOTICE` still goes out
  (crates/world-core/src/channels.rs:940). The world task fills `ignores_inviter` from the online
  directory's `ignores` list (crates/world-core/src/world/chat_state.rs:371).
  Reachability: `vanilla.character_social` currently holds 0 rows, so no live character has anyone
  ignored — the filter is correct-but-dormant on this realm and bites the first time a player
  uses `/ignore`.
  Covered by `a_moderators_line_is_broadcast_past_every_ignore_list` and
  `an_invite_notice_is_withheld_from_a_target_who_ignores_the_inviter`.
- Fail-first transcript (before the fix, plumbing present but behaviour unchanged):
  ```
  thread 'channels::tests::a_moderators_line_is_broadcast_past_every_ignore_list' panicked at
  crates/world-core/src/channels.rs:1090:9: assertion `left == right` failed
    left: Some(ObjectGuid(1))   right: None
  thread 'channels::tests::an_invite_notice_is_withheld_from_a_target_who_ignores_the_inviter' panicked at
  crates/world-core/src/channels.rs:1108:9: assertion `left == right` failed
    left: 2   right: 1
  Summary 2 tests run: 0 passed, 2 failed, 1161 skipped
  ```
  After: both `PASS`.
- Resolution: FIXED — re-verified 2026-08-03, and the wiring was chased past the struct fields to
  the actual fan-out, because a carried-but-unread flag would look identical in a diff.
  Port: `ChannelLine.ignore_source: Option<ObjectGuid>` at crates/world-core/src/channels.rs:252
  (struct at :242), `InviteTarget` at :258 with `ignores_inviter: bool` at :266, the MODERATOR BYPASS
  at :491 (`ignore_source: (!moderator).then_some(who),`) and the invite suppression at :940
  (`if !ignores_inviter { ... }`). Both fields are genuinely read: the say-side fan-out skips a
  recipient when `line.ignore_source.is_some_and(|sender| target.ignores.contains(&sender))`
  (crates/world-core/src/world/chat_state.rs:319), and `ignores_inviter` is computed from the
  resolved target's live `ignores` set before `registry.invite` is called (chat_state.rs:371).
  Oracle agreement checked line by line (Chat/Channel.cpp): :663
  `SendMessage(data, (moderator ? ObjectGuid() : guid));` and :744
  `if (!sender || !plr->GetSocial()->HasIgnore(sender))` — the empty guid really does mean "deliver
  to everyone", so a moderator's line does bypass every ignore list. For invites, :717 is
  `if (!target->GetSocial()->HasIgnore(guid) && ...)` wrapping ONLY `MakeInvite` /
  `SendToOne(data, targetGuid)`, while `MakePlayerInvited` at :724 sits OUTSIDE the guard — so the
  port's asymmetry (notice suppressed, inviter's confirmation still sent) is upstream's own.
  Tests `a_moderators_line_is_broadcast_past_every_ignore_list` (channels.rs:1121, asserting
  `plain_line.ignore_source == Some(guid(2))` and `moderator_line.ignore_source == None`) and
  `an_invite_notice_is_withheld_from_a_target_who_ignores_the_inviter` (channels.rs:1138) — both
  green 2026-08-03.
  Reachability note carried from the ledger and re-stated as PRIORITY, not existence:
  `vanilla.character_social` has 0 rows today, so this is fidelity rather than a live break. The
  table and its loader do exist (crates/db/migrations/characters/0021_character_social.sql,
  world/social_state.rs:171), so the path is wired, just unpopulated.
  One upstream detail deliberately not ported and worth recording: upstream also gates both Say and
  Invite on `GetAnticheat()->IsSilenced()`. That is the null anticheat module in a stock build, so it
  is not a behavioural divergence here.

## F5: owner-inquiry reports the real owner, not the requester (upstream bug "fixed") [severity: minor]
- C++: Channel.cpp:446-477 (`SendChannelOwnerResponse`) computes `ownerGuid` with a visibility
  check but then calls `MakeChannelOwner(data, m_name, guid)` passing the *requesting player's*
  guid (line 475); `MakeChannelOwner` (817-828) resolves the name from that guid. The computed
  `ownerGuid` is dead — upstream effectively answers "Channel owner is <you>".
- Rust: crates/world-core/src/channels.rs:498-526 (`owner_inquiry`) resolves the name of
  `channel.owner` (or "Nobody"/"PLAYER_NOT_FOUND"), i.e. the actual owner.
- Difference: against an empty channel both say "Nobody"; on a populated custom channel C++ echoes
  the inquirer's own name while Rust echoes the true owner. The Rust behavior is more correct but
  is not bug-for-bug faithful to the reference. Flagging per the verifier's "match the C++
  reference exactly" rule; a maintainer may legitimately keep the corrected behavior.
- Suggested fix: none recommended (Rust is the better behavior); record as an intentional
  deviation in MAPPING/UPSTREAM_SYNC if kept.
- Resolution: **ported bug-for-bug** — `Channels::owner_inquiry`
  (crates/world-core/src/channels.rs:567) now resolves the name of the *requester*, exactly like
  `MakeChannelOwner(data, m_name, guid)`. Reasoning: this project's rule is bug-for-bug first, and
  an intentional divergence is only legitimate when it is written into `docs/porting/M4I_AUDIT.md`
  under "Intentional divergences" — a shared file this dispatch may not edit, so the corrected
  behaviour could not be legitimised here. Recorded below under "Suspected upstream bug"; a
  maintainer who prefers the corrected behaviour has the exact audit entry text there and need only
  revert this one function.
  Also fixed the tag drift flagged under "Ledger & tag discrepancies": the doc-comment now names
  `Channel::SendChannelOwnerResponse` (+ `Channel::MakeChannelOwner`), not the non-existent
  `Channel::SendWhoOwner`.
  Covered by `the_owner_inquiry_answers_with_the_askers_own_name`.
- Fail-first transcript (before the fix):
  ```
  thread 'channels::tests::the_owner_inquiry_answers_with_the_askers_own_name' panicked at
  crates/world-core/src/channels.rs:1106:9: assertion `left == right` failed
    left: Some([67, 108, 117, 98, 0, 79, 110, 101, 0])    // "Club\0One\0"  (the real owner)
   right: Some([67, 108, 117, 98, 0, 84, 119, 111, 0])    // "Club\0Two\0"  (the asker)
  Summary 1 test run: 0 passed, 1 failed, 1179 skipped
  ```
  After: `PASS world-core channels::tests::the_owner_inquiry_answers_with_the_askers_own_name`.
- Resolution: the bug-for-bug port above is reverted. `owner_inquiry` names the real owner (or
  "Nobody" when the GM visibility check hides him), as vMaNGOS does, and the test that pinned the
  asker's name was replaced. Upstream bug filed as U120 in `docs/porting/UPSTREAM_BUGS.md`; fixed in
  f94ad5b5.

## F6: the dbc channel-name match was case-insensitive and English-only [severity: minor]
- C++: DBCStores.cpp `GetChatChannelsEntryFor` — `Utf8toWStr(name, wname)` with **no** case
  folding, compared against `entry->pattern[i]` for every `i < MAX_LOCALE`.
- Rust (before): crates/dbc/src/lib.rs `chat_channel_flags` lowercased both sides and read only
  `row.name.en_gb`.
- Difference: (a) a lowercase `/join general - elwynn forest` matched the built-in in Rust but is a
  *custom* channel upstream (`ChannelMgr` keys lowercase, so both spellings still collapse onto one
  registry entry either way — only the flag byte and the announce default differ, and only for
  whoever creates the entry first); (b) a non-English client's channel name never matched any
  built-in. Found while fixing F1; the same C++ function is the source for both.
- Resolution: the lookup is case-sensitive and walks all eight `LocalizedString` columns
  (crates/dbc/src/lib.rs:1246). Safe for our traffic: the 1.12 client sends the name spelled the way
  its own `ChatChannels.dbc` spells it (this is why upstream's case-sensitive `find` works on real
  realms), and the server-side bots build `"General - {area_name}"` from `AreaTable.dbc`, the same
  string the client uses. Covered by the case assertion inside
  `a_built_in_channel_pattern_matches_anywhere_in_the_name` and by the real-dbc pin test.

## F7: the invite refusals were tested in the wrong order [severity: minor]
- C++: Channel.cpp:666-726 (`Channel::Invite`) checks, in order: not-on-channel → target not found
  → **target already a member** → **target banned** → wrong faction → deliver.
- Rust (before): crates/world-core/src/channels.rs `invite` checked wrong faction → banned →
  already-member, i.e. exactly reversed for the last three.
- Difference: a target who trips more than one gate got the wrong notice — inviting a banned
  opposite-faction player answered `CHAT_INVITE_WRONG_FACTION_NOTICE` (0x19) where upstream answers
  `CHAT_PLAYER_INVITE_BANNED_NOTICE` (0x1E), and an existing member of the other side answered 0x19
  where upstream answers `CHAT_PLAYER_ALREADY_MEMBER_NOTICE` (0x17). Found while fixing F4.
- Resolution: reordered to upstream's sequence (crates/world-core/src/channels.rs:917). Covered by
  `an_invite_reports_the_ban_before_the_wrong_faction` and
  `an_invite_to_an_existing_member_outranks_every_other_refusal`.
- Fail-first transcript (before the reorder):
  ```
  thread 'channels::tests::an_invite_reports_the_ban_before_the_wrong_faction' panicked at
  crates/world-core/src/channels.rs:1155:9: left: Some(25) right: Some(30)   // 0x19 vs 0x1E
  thread 'channels::tests::an_invite_to_an_existing_member_outranks_every_other_refusal' panicked at
  crates/world-core/src/channels.rs:1181:9: left: Some(25) right: Some(23)   // 0x19 vs 0x17
  ```
  After: both `PASS`.

## F8: the join path skipped `stripLineInvisibleChars` and the escape-sequence refusal [severity: minor]
- C++: ChannelHandler.cpp:22-56 (`WorldSession::CheckChatChannelNameAndPassword`) — after the
  truncation it calls `stripLineInvisibleChars(name)`, and for non-`SEC_PLAYER`-exempt accounts
  refuses a name containing escape sequences with `CHAT_INVALID_NAME_NOTICE` (0x1B), logging the
  attempt.
- Rust (before): neither existed; the raw client string went straight into the registry.
- Difference: a crafted `CMSG_JOIN_CHANNEL` could create a channel whose *name* carries `|c`/`|H`
  colour and hyperlink escapes. That name is echoed back inside every `SMSG_CHANNEL_NOTIFY` and
  `SMSG_CHANNEL_LIST` the channel produces, so every other member's client renders the attacker's
  markup — a chat-injection surface upstream deliberately closes. Also, `"General -  Elwynn"` (two
  spaces) stayed a distinct custom channel instead of collapsing onto the built-in.
- Resolution: `strip_line_invisible_chars` and `has_escape_sequences` are ported
  (crates/world-core/src/world/chat_state.rs:146 and :167) and run from
  `check_chat_channel_name_and_password` in upstream's order — strip, then the password length,
  then the GM exemption (`me.is_gm()`, upstream's `GetSecurity() > SEC_PLAYER`), then the escape
  check. `channels::notify::INVALID_NAME = 0x1B` added from Channel.h. Covered by
  `a_channel_name_with_escape_sequences_is_refused_for_plain_players_only` and
  `a_channel_name_collapses_its_invisible_characters`; fail-first transcript is the one under F2.

# Suspected upstream bug

- **`Channel::SendChannelOwnerResponse` answers the inquirer with its own name** (Channel.cpp:446-477).
  The function computes `ObjectGuid ownerGuid = m_ownerGuid`, runs the GM-visibility check that can
  blank it, and then calls `MakeChannelOwner(data, m_name, guid)` — `guid` is the *requesting*
  player. `ownerGuid` is dead. Because the requester is necessarily a member, the "Nobody" branch of
  `MakeChannelOwner` is unreachable too, so `/chan owner` on any populated channel prints
  "Channel owner is <your own name>". Replicated bug-for-bug in `Channels::owner_inquiry`; the
  clearly-intended `MakeChannelOwner(data, m_name, ownerGuid)` is a one-word upstream fix.
  If a maintainer instead wants the corrected behaviour kept, that is an intentional divergence and
  needs this entry pasted into `docs/porting/M4I_AUDIT.md` under "Intentional divergences" (this
  dispatch could not edit that file):

  > **Channel owner inquiry reports the real owner.** `Channel::SendChannelOwnerResponse`
  > (classic/src/game/Chat/Channel.cpp) computes the owner guid and then serialises the requester's
  > guid instead, so upstream answers `CMSG_CHANNEL_OWNER` with the asking player's own name. We
  > answer with `channel.owner` (crates/world-core/src/channels.rs `Channels::owner_inquiry`).
  > Rationale: the upstream line is an unambiguous typo with no gameplay or wire-layout dependency;
  > mirroring it would make `/chan owner` useless. Re-check on every upstream sync — if CMaNGOS
  > fixes the typo, this divergence disappears.

Resolution: no longer replicated. `owner_inquiry` names the real owner (F5's second resolution);
upstream bug U120 in `docs/porting/UPSTREAM_BUGS.md` (`/chan owner` names the asker, not the owner),
fixed in f94ad5b5.

# Acknowledged divergences
- Manager singletons (`AllianceChannelMgr`/`HordeChannelMgr`) -> a single faction-keyed
  `Channels` registry owned by the world task: the documented idiom; faction separation preserved
  via the `(alliance, lowercased-name)` key, verified by
  `the_last_leaver_evaporates_the_channel_and_factions_do_not_mix`.
- `WorldPacket`/`MakeNotifyPacket` -> hand-written `base`/`with_guid`/`with_two_guids`/`with_name`/
  `you_joined`/`mode_change` in channels.rs; the typed crate's `SMSG_CHANNEL_NOTIFY` drops every
  per-notice payload, so hand-serialization is the parity-bearing artifact (KNOWN). Verified
  byte-for-byte: `uint8(type)`, null-terminated channel string, then the type-specific tail; the
  two-guid notices write target-then-source matching `MakePlayerKicked/Banned/Unbanned`; YOU_JOINED
  writes `u32(flags)` then `u32(0)` split index.
- Empty-channel cleanup (`ChannelMgr::LeftChannel`) folded into `leave`/`kick_or_ban` removing the
  map entry when `members.is_empty()` (custom channels only — built-ins persist because the client
  re-joins). Matches `IsConstant()` guard.
- Owner succession: `select_new_owner` prioritises a moderator then falls back to first member,
  matching `SelectNewOwner`; the owner gains OWNER|MODERATOR and the old owner is demoted with the
  same mode-change broadcasts as `Channel::SetOwner`. Verified by `kicked_owner_hands_the_channel_over`.
- All ChatNotify (0x00-0x1F), ChannelMemberFlags (OWNER 0x01 / MODERATOR 0x02 / MUTED 0x08),
  ChannelFlags (CUSTOM 0x01 / TRADE 0x04 / NOT_LFG 0x08 / GENERAL 0x10 / CITY 0x20 / LFG 0x40),
  and CHANNEL_DBC_FLAG (TRADE 0x08 / CITY_ONLY2 0x20 / LFG 0x40000) values opened in Channel.h and
  confirmed identical to the Rust constants and the dbc mapping. SMSG_CHANNEL_NOTIFY = 0x099
  confirmed against Opcodes.h.

# Deferred (tracked)
KNOWN's "Missing (DEFERRED)" list, all confirmed absent and correctly not implemented:
- GM bypass levels (`CONFIG_UINT32_GM_LEVEL_CHANNEL_MODERATION` / `..._SILENT_JOIN`) — the `gm`
  branches throughout Channel.cpp.
- Defense-channel honor-rank speak gates (Channel.cpp:609-610, LocalDefense/WorldDefense rank).
- Restricted-language config (`CONFIG_UINT32_CHANNEL_RESTRICTED_LANGUAGE_MODE`, Channel.cpp:631-649).
- Join throttling (`CHAT_THROTTLED_NOTICE`, Anticheat channel-invite recording).
Also legitimately out of the implemented surface and consistent with the in-memory design:
`SetStatic` auto-conversion / `CONFIG_UINT32_CHANNEL_STATIC_AUTO_TRESHOLD` (Channel.cpp:1019-1073)
and the two-side-interaction cross-faction config — these belong to the GM/config surface KNOWN
scopes out.

# Ledger & tag discrepancies
- All `upstream:` tags in channels.rs and the dbc helper point at the correct files/symbols
  (Channel.{h,cpp}, ChannelMgr, `GetChatChannelsEntryFor`). No mistagged constants found.
- F5 (owner inquiry) is no longer a divergence: it is ported bug-for-bug and the bug is written up
  under "Suspected upstream bug", which is also where the audit text lives should a maintainer
  choose to revert it.
  Resolution: superseded — the bug-for-bug port was reverted; see U120 and F5's second resolution.
- The `owner_inquiry` doc-comment tagged it `upstream: Channel::SendWhoOwner`; the actual upstream
  symbol is `Channel::SendChannelOwnerResponse` (no `SendWhoOwner` exists in this branch). Fixed —
  the tag now names `Channel::SendChannelOwnerResponse` (+ `Channel::MakeChannelOwner`).

# Out of scope
- Anticheat channel-invite/silence hooks (`GetAnticheat()->ChannelInvite` / `IsSilenced`,
  Channel.cpp:655-663, 697, 717) — Anticheat is on MAPPING.md's Do-NOT-port list; their omission
  is not a finding.

# Coverage
- C++ symbols in slice: Channel ctor + Join/Leave/KickOrBan/UnBan/SetPassword/SetModeFlags(x2)/
  SetOwner(x2)/SendChannelOwnerResponse/SendChannelListResponse/ToggleAnnouncements/
  ToggleModeration/Say/Invite/SelectNewOwner/SetStatic + 30 Make* serializers + ChannelMgr
  (GetJoinChannel/GetChannel/LeftChannel/channelMgr) + 16 ChannelHandler opcode handlers.
  Mapped via tags: all member/notify/flag enums, every handler, the registry, and the dbc flag
  mapping located in channels.rs + world.rs (`handle_channel_request`) + server.rs dispatch +
  dbc/lib.rs. Missing (genuine, untracked): F3 guild-recruitment gate, F4 ignore filtering — both
  now implemented, along with F8's `stripLineInvisibleChars` / `HasEscapeSequences`;
  intentionally absent per KNOWN: GM/honor/language/throttle/SetStatic.
- Delegated (wow_srp/gtker): SMSG_CHANNEL_LIST routed through
  `wow_world_messages::vanilla::SMSG_CHANNEL_LIST` with `ChannelFlags`/`ChannelMember`/
  `ChannelMemberFlags` newtypes (world.rs:6880-6893) — used as MAPPING prescribes; the
  parity-sensitive NOTIFY lane is hand-written by design (KNOWN). No golden byte test pins the
  hand-serialized NOTIFY bodies; the in-crate unit tests assert leading notice bytes only.
- Tests run: `cargo nextest run -p world-core` -> 298 passed, 8 skipped (the 5 channels unit
  tests pass: ownership, wrong-password, faction isolation, owner succession on leave, mute/unmute).
- 2026-08-01 re-run after the fixes: `cargo nextest run -p world-core` -> 1174 passed, 14 skipped;
  `cargo nextest run -p dbc` -> 4 passed, 14 skipped (+ the `#[ignore]`d real-dbc pin, run
  explicitly: 1 passed). `cargo clippy -p world-core --all-targets -- -D warnings` and
  `cargo clippy -p dbc --all-targets -- -D warnings` both clean. Nine new tests:
  `a_built_in_channel_pattern_matches_anywhere_in_the_name`,
  `the_real_chat_channels_dbc_gives_guild_recruitment_the_guilded_join_gate_flags`,
  `a_guilded_player_is_silently_kept_out_of_guild_recruitment`,
  `a_moderators_line_is_broadcast_past_every_ignore_list`,
  `an_invite_notice_is_withheld_from_a_target_who_ignores_the_inviter`,
  `an_invite_reports_the_ban_before_the_wrong_faction`,
  `an_invite_to_an_existing_member_outranks_every_other_refusal`,
  `the_owner_inquiry_answers_with_the_askers_own_name`, plus the four
  `check_chat_channel_name_and_password` cases in `world::chat_state::tests`.
