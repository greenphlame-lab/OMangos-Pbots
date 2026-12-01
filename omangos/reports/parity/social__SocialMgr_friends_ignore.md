---
area: social
slice: social__SocialMgr_friends_ignore (SocialMgr.cpp/.h + MiscHandler friend/ignore opcodes)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-08-03
status: PARTIAL (F1/F2/F4 verified resolved 2026-08-03; F5 RE-OPENED — the hand-serialized
  SMSG_FRIEND_STATUS writes DND as 3, upstream FRIEND_STATUS_DND is 4; F3 RE-OPENED — the add-path
  cap is exact but LoadFromDB's load-path truncation is still unported)
---

# Summary
The add/remove/already/self/enemy result-code logic and the persistence model
(migration 0021) are a faithful translation, and `FriendResult` matches the C++
`FriendsResult` enum value-for-value. But four observable behaviours diverge from
1.12 CMaNGOS: (1) `SMSG_IGNORE_LIST` is never sent — the client's ignore list is
never populated, so client-side ignore filtering of whispers/say is dead; (2) you
cannot friend or ignore an **offline** character (name resolution only scans the
online directory, so it always returns NotFound where C++ returns ADDED_OFFLINE);
(3) the 50-friend / 25-ignore caps are not enforced (the `ListFull`/`IgnoreFull`
codes are dead arms); (4) `friend_status` never reports AFK/DND in the friend list.
A wire concern also applies: the gtker `SMSG_FRIEND_STATUS` is a fixed 9-byte
result+guid message and omits the trailing online status block that C++ appends
for `FRIEND_ONLINE`/`FRIEND_ADDED_ONLINE`. Separately, the ledger's claim of "5
unit tests" for the friends/ignore model is false — there are none.

# Findings

## F1: SMSG_IGNORE_LIST is never sent [severity: major]
- C++: src/game/Entities/Player.cpp:18242-18243 (`SendInitialPacketsAfterAddToMap`)
  sends both `SendFriendList()` and `SendIgnoreList()` on enter-world;
  src/game/Social/SocialMgr.cpp:141-162 (`PlayerSocial::SendIgnoreList`) emits
  `SMSG_IGNORE_LIST` = u8 count + one guid per ignored contact.
- Rust: crates/world-core/src/world.rs:8449-8475 (`handle_social_request`) — there
  is no `IgnoreList` request variant and no `SMSG_IGNORE_LIST` send anywhere in the
  port (grep across crates/ and bin/ returns zero call sites; the gtker
  `smsg_ignore_list.rs` model exists but is unused). `SocialRequest` has no
  ignore-list arm; enter-world (world.rs:5380-5404) sends no ignore list.
- Difference: the client never receives its ignore set, so client-side ignore
  filtering (whispers, /say, /yell from ignored players) does not work. In 1.12
  whisper-ignore is enforced client-side off this packet; the server does not
  filter whispers for ignore (matching C++), so the only mechanism is this packet
  and it is missing. Concrete repro: A ignores B (persisted), relogs; B whispers A;
  A's client shows the whisper because it was never told B is ignored.
- Suggested fix: add an `IgnoreList` `SocialRequest` and send `SMSG_IGNORE_LIST`
  (and `SMSG_FRIEND_LIST`) at enter-world, mirroring `SendInitialPacketsAfterAddToMap`.
- Resolution: `SMSG_IGNORE_LIST` is sent at enter-world. `send_initial_social` (`crates/world-core/src/world/social_state.rs:676`), called from the enter-world arm at `crates/world-core/src/world.rs:12725`, sends `SMSG_FRIEND_LIST { friends }` and then `SMSG_IGNORE_LIST { ignored }` -- doc-tagged to `Player::SendInitialPacketsAfterAddToMap` -> `SendFriendList()` + `SendIgnoreList()` (Player.cpp:18242-18243) -- so the previously-unused gtker model now has its single caller. The delegated layout matches `PlayerSocial::SendIgnoreList`'s `u8 count` + one 8-byte guid per ignored contact (SocialMgr.cpp:141-161); `SMSG_IGNORE_LIST = 0x06B` (Opcodes.h:145).

## F2: Offline friend/ignore add always fails [severity: major]
- C++: src/game/Entities/MiscHandler.cpp:449 / 532 — `HandleAddFriendOpcode` /
  `HandleAddIgnoreOpcode` resolve the name via an async
  `SELECT guid[, race] FROM characters WHERE name = '%s'`, which finds **offline**
  characters; the callback (MiscHandler.cpp:452-499 / 535-573) yields
  `FRIEND_ADDED_OFFLINE` (0x07) for an offline friend.
- Rust: crates/world-core/src/world.rs:8491-8509 (`social_add`) resolves the name by
  scanning the online directory only (`online.iter().find(|(_, p)| p.name.eq...)`);
  the comment at 8495 admits "Resolving an offline character needs a name→guid
  lookup; not yet wired." An offline (or different-shard-but-offline) name returns
  `NotFound` / `IgnoreNotFound`.
- Difference: `/friend <offline char>` and `/ignore <offline char>` are impossible.
  C++ returns ADDED_OFFLINE and persists the row; Rust returns NotFound and persists
  nothing. This is not on the KNOWN deferral list.
- Suggested fix: resolve the name against `vanilla.characters` (a name→guid+race DB
  lookup) before falling back to NotFound, returning AddedOffline when found offline.
- Resolution: name resolution no longer stops at the online directory. `social_add` (`crates/world-core/src/world/social_state.rs:470`) resolves an online name immediately and otherwise spawns `SELECT guid, race FROM vanilla.character WHERE lower(name) = lower($1) LIMIT 1` off-task, re-entering through `WorldCommand::SocialAddResolved` -> `social_add_known` -- the same shape as the C++ async `characters` query and its callback (MiscHandler.cpp:449-499 / 532-573, which also selects `race`). The team is derived with `matches!(row.race, 1 | 3 | 4 | 7)` tagged `Player::TeamForRace`, and an offline hit yields `FriendResult::AddedOffline`, the `FRIEND_ADDED_OFFLINE` (0x07) the finding asked for; a miss still yields NotFound.

## F3: 50-friend / 25-ignore caps not enforced [severity: minor]
- C++: src/game/Social/SocialMgr.cpp:52-64 (`AddToSocialList`) returns false once
  `GetNumberOfSocialsWithFlag(SOCIAL_FLAG_FRIEND) >= SOCIALMGR_FRIEND_LIMIT` (50) or
  `>= SOCIALMGR_IGNORE_LIMIT` (25); MiscHandler.cpp:488-492 / 565-566 maps that to
  `FRIEND_LIST_FULL` (0x01) / `FRIEND_IGNORE_FULL` (0x0B). LoadFromDB
  (SocialMgr.cpp:312-315) also drops rows past the cap on load.
- Rust: crates/world-core/src/world.rs:8523-8548 (`social_add`) pushes onto
  `me.friends`/`me.ignores` with no length check; `FriendResult::ListFull` /
  `IgnoreFull` are never produced (the only other arm is name-not-found).
  `load_social` (world.rs:4276-4302) also applies no cap.
- Difference: a player can exceed 50 friends / 25 ignores; the client display
  truncates but the server state and DB grow unbounded, and the FULL result codes
  are unreachable. Concrete: 51st `/friend` succeeds (AddedOnline) instead of
  returning ListFull.
- Suggested fix: gate the push on the per-kind count and return
  `ListFull`/`IgnoreFull`; also cap on load to match LoadFromDB.
- Status 2026-08-03: PARTIAL, NOT resolved -- the add-path cap holds exactly, the load-path cap the finding also named is still absent, so no Resolution bullet is written. Verified: `social_add_known` (`crates/world-core/src/world/social_state.rs:527`) carries `const FRIEND_LIMIT: usize = 50; const IGNORE_LIMIT: usize = 25;` -- checked BY NUMBER against `#define SOCIALMGR_FRIEND_LIMIT 50` / `#define SOCIALMGR_IGNORE_LIMIT 25` (SocialMgr.h:107-108) -- selects `let limit = if ignore { IGNORE_LIMIT } else { FRIEND_LIMIT };` and, at the cap, returns `FriendResult::IgnoreFull` / `FriendResult::ListFull` without pushing and without persisting, matching `AddToSocialList`'s false return mapped at MiscHandler.cpp:488-492 / 565-566, so the dead result arms are live. STILL MISSING: the second half of this finding's own suggested fix -- `PlayerSocial::LoadFromDB` also drops rows past the cap on load (`if ((flags & SOCIAL_FLAG_IGNORED) && ignoreCounter >= SOCIALMGR_IGNORE_LIMIT) continue;` and the friend twin, SocialMgr.cpp:312-315), and `load_social` (`crates/world-core/src/world/social_state.rs:165`) pushes every `vanilla.character_social` row unconditionally, so an over-cap row set written out of band (or before the add cap landed) loads whole and ships whole in `SMSG_FRIEND_LIST`. Reachability measured against the live DB 2026-08-03: `vanilla.character_social` holds 0 rows, so the maximum friend count and the maximum ignore count are both 0 of 21,813 characters -- this is the lowest-priority arm in the batch, but reachability orders work and does not close it.
- Resolution: FIXED — `load_social` now routes through a new pure `partition_social_capped`, which
  drops rows past `FRIEND_LIMIT` 50 / `IGNORE_LIMIT` 25 exactly as `SocialMgr::LoadFromDB`'s counter
  walk does (`SocialMgr.cpp:305-322`), keeping the FIRST rows the query yields.
  The two caps were function-local `const`s inside `social_add_known`; they are now module-scope and
  shared by both paths. Two literal `50`s in one file is the "two paths compute the same quantity"
  shape that produced two separate defects earlier this session.
  **The add path and the load path are deliberately NOT unified.** Upstream's differ on purpose: the
  load path `continue`s silently, while `AddToSocialList` returns false and the handler turns it into
  `FRIEND_LIST_FULL`. Folding them into one helper would have to invent a shared answer.
  Reachability, confirmed rather than inherited: `vanilla.character_social` holds **0 rows**, and the
  maximum friend and ignore counts across all 21,813 characters are both 0. With the add cap already
  in place, only an out-of-band write could produce an over-cap set — so this is pure fidelity with no
  live consequence today, and it was scheduled last of its group for that reason.
  Pinned by `the_social_caps_apply_on_load_and_keep_the_first_rows`, which also asserts an under-cap
  list is left untouched so the cap cannot truncate a normal one. Mutation-checked — removing the caps
  from the load path fails exactly one of world-core's 1,640 tests. No `sqlx` query text changed, so
  `.sqlx` is untouched and the banned prepare step was not needed.
- Recorded rather than fixed: upstream's load query carries `LIMIT 255`
  (`CharacterHandler.cpp:204`) and this port's does not. With the per-kind caps in place the result is
  identical (50 + 25 <= 255), and adding it would be new query text demanding a `.sqlx` regeneration —
  take it in Rust with `.take(255)` if it is ever wanted. Also noted: upstream's `flags` is a bitmask
  so one contact can be friend AND ignored (`0x03`), which its load counts against both caps but
  increments only the ignore counter; this port's `PRIMARY KEY (char_guid, contact_guid, is_ignore)`
  makes that two rows instead. Zero live rows means zero live impact — recorded so the boolean-vs-
  bitmask choice stays a considered one.

## F4: friend_status never reports AFK/DND [severity: minor]
- C++: src/game/Social/SocialMgr.cpp:208-215 (`GetFriendInfo`) sets
  `FRIEND_STATUS_AFK` / `FRIEND_STATUS_DND` from `pFriend->isAFK()/isDND()` so the
  friend list shows the away tag.
- Rust: crates/world-core/src/world.rs:8601-8610 (`friend_status`) returns only
  `Friend_FriendStatus::Online { area, class, level }` or `Offline` — never `Afk`
  or `Dnd`, despite the gtker enum supporting them and `OnlinePlayer.away`
  (world.rs:5752-5769) holding the AFK/DND state.
- Difference: on a `CMSG_FRIEND_LIST` refresh, an AFK/DND friend is reported as
  plain Online; the `<AFK>`/`<DND>` tag in the friend frame is missing.
- Suggested fix: read `OnlinePlayer.away` in `friend_status` and emit the `Afk`/`Dnd`
  variant accordingly.
- Resolution: `friend_status` (`crates/world-core/src/world/social_state.rs:643`) now reads the `OnlinePlayer.away` state the finding pointed at: `match &p.away { Some(away) if away.dnd => Friend_FriendStatus::Dnd { area, class, level }, Some(_) => Friend_FriendStatus::Afk { .. }, None => Friend_FriendStatus::Online { .. } }`, with `None` contact still `Offline` -- the AFK-then-DND overwrite of `SocialMgr::GetFriendInfo` (SocialMgr.cpp:208-215). On this path the status byte is the gtker `Friend_FriendStatus::as_int()`, which encodes Offline 0 / Online 1 / Afk 2 / Dnd 4, matching `enum FriendStatus` (SocialMgr.h:31-37) BY NUMBER. (The separate hand-serialized `SMSG_FRIEND_STATUS` writer does NOT -- see #F5.)

## F5: SMSG_FRIEND_STATUS omits the online status block [severity: minor]
- C++: src/game/Social/SocialMgr.cpp:234-261 (`SendFriendStatus`) — for
  `FRIEND_ADDED_ONLINE` (0x06) and `FRIEND_ONLINE` (0x02) it appends
  `uint8 Status, uint32 Area, uint32 Level, uint32 Class` after the result+guid.
- Rust: gtker `SMSG_FRIEND_STATUS`
  (wow_world_messages-0.3.0/.../smsg_friend_status_vanilla_tbc.rs:8-17,81-93) is a
  fixed 9-byte result+guid message with no trailing block; the port routes all
  status updates through it (world.rs:8553-8560, 8585-8596, 8621-8628).
- Difference: when a friend comes online or is added while online, the area/level/
  class block the 1.12 client expects is not present, so the friend frame shows no
  zone/level/class until the next full `SMSG_FRIEND_LIST`. This is a gtker-model
  shortfall (same family as the documented broken-model cases), not a hand-written
  bug. No golden test pins the on-wire `FRIEND_ONLINE` payload.
- Suggested fix: verify against a 1.12 client capture whether the trailing block is
  required; if so, hand-serialize the ONLINE/ADDED_ONLINE variants (raw lane) with a
  golden byte test, as done for other known-broken gtker models.
- Status 2026-08-03: NOT resolved -- the hand-serialization landed but it writes the WRONG STATUS BYTE for DND, so no Resolution bullet is written. Verified correct: `friend_status_packet` (`crates/world-core/src/world/social_state.rs:712`) bypasses the fixed-9-byte gtker model, emits `const SMSG_FRIEND_STATUS_OPCODE: u16 = 0x0068` (checked BY NUMBER against `SMSG_FRIEND_STATUS = 0x068`, Opcodes.h:142) as `u8 result | u64 guid`, and appends `u8 status | u32 area | u32 level | u32 class` gated by `matches!(result, FriendResult::Online | FriendResult::AddedOnline)` -- the same field order and the same two-result switch as `SocialMgr::SendFriendStatus` (SocialMgr.cpp:234-255). DEFECT: the status byte is `match &p.away { Some(away) if away.dnd => 3, Some(_) => 2, None => 1 }`, and its doc comment states "FRIEND_STATUS_ONLINE 1 / _AFK 2 / _DND 3". Checked BY NUMBER against `enum FriendStatus` (SocialMgr.h:31-37): `FRIEND_STATUS_OFFLINE = 0, ONLINE = 1, AFK = 2, UNK3 = 3, DND = 4`. **DND is 4, not 3** -- the hand-written packet reports `FRIEND_STATUS_UNK3` for every DND contact. The port contradicts itself on this byte: the sibling `SMSG_FRIEND_LIST` path builds the same status through the gtker `Friend_FriendStatus`, whose `as_int()` is Offline 0 / Online 1 / Afk 2 / Unknown3 3 / Dnd 4 (wow_world_messages-0.3.0 `world/vanilla/friend.rs:227-233`) -- i.e. correct -- so a DND friend is reported as 4 in the friend list and as 3 in the status update. Reachable today: `FriendResult::AddedOnline` is produced by `social_add_known` whenever the target resolves online, and that target may be DND at that instant (`/friend <a DND player>`); `FriendResult::Online` is fanned only at login (`world.rs:12722`), where `away` is `None`, which is why the bug survives the login path. Fix: write `4` for the DND arm and correct the doc comment. ONLINE (1) and AFK (2) are right; only DND is wrong.
- Resolution: FIXED — the DND arm of `friend_status_packet`
  (`crates/world-core/src/world/social_state.rs`) writes `4`, and its doc comment now names the whole
  enum rather than restating the bug. Verified by number against `enum FriendStatus`
  (`SocialMgr.h:31-37`): `OFFLINE 0 / ONLINE 1 / AFK 2 / UNK3 3 / DND 4` — the unused `UNK3` sits
  between AFK and DND, which is exactly the trap that made `3` look right.
  The self-contradiction the status note identified is what settles it: the sibling
  `SMSG_FRIEND_LIST` path builds the same byte through gtker's `Friend_FriendStatus`
  (`Dnd = 4`) and was always correct, so one DND friend read 4 in the list and 3 in the status
  update. Only the hand-serialized path was wrong.
  RED against the pre-fix code: `left: Some(3) / right: Some(4)`. The test decodes the status byte at
  offset 9 of the raw body (after `u8 result` + `u64 guid`), pins the `0x0068` opcode, and asserts all
  three arms so the two that were already right (ONLINE 1, AFK 2) cannot drift while fixing the third.
  Mutation-checked — putting `3` back fails exactly one of world-core's 1,632 tests.
  `cargo clippy -p world-core --all-targets -D warnings` clean.

# Acknowledged divergences
- Singleton `sSocialMgr` / per-`PlayerSocial` maps -> social state owned inline on
  `OnlinePlayer` (friends/ignores `Vec<ObjectGuid>`) on the world task. Idiom-clean
  per MAPPING.md (manager singleton -> owned service).
- `character_social.flags` bitmask -> `is_ignore boolean` with PK
  (char_guid, contact_guid, is_ignore) (migration 0021). A contact that is both
  friend and ignore becomes two rows instead of flags=0x03; observable state is
  equivalent. Acceptable model translation.
- `ObjectGuid` 64-bit -> `shared::ObjectGuid` and `Guid::new(raw())`; AddFriend
  same-faction `Enemy` gate present (world.rs:8520-8521); HasIgnore reused for duel
  refusal (entities.rs:269-271), guild chat (world.rs:7675-7679) and guild invite
  (world.rs:7863-7866) — matches C++ `!HasIgnore` checks.
- Friend status fan-out on login/logout (world.rs:5404, 5516 calling
  `fan_friend_status` with Online/Offline) reproduces the
  `BroadcastToFriendListers` online/offline broadcast the KNOWN note claims.

# Deferred (tracked)
None. KNOWN names no "Missing — owners" items for this slice; all gaps above are
untracked.

# Ledger & tag discrepancies
- KNOWN states "The friends/ignore model has 5 unit tests." There are zero — no test
  in crates/world-core references the social functions (`social_add`/`social_remove`/
  `friend_status`/`fan_friend_status`/`SocialRequest`); `cargo nextest run -p
  world-core` runs 298 tests, none social. Ledger overstates coverage.
- KNOWN: "friend status broadcasts online/offline" — true (F-fan-out), but it omits
  that AFK/DND status (F4) and the ignore list (F1) are not implemented; the
  partial-port note reads as more complete than the code is.
- Provenance tags are accurate where present (world.rs:4275 -> LoadFromDB,
  4304 -> AddToSocialList/RemoveFromSocialList, 8442/8480/8565 -> the opcode
  handlers, 8613 -> SendFriendStatus fan-out). No mis-pointed tags found.
- C++ Classic has no `CMSG_SET_FRIEND_NOTE` handler and `PlayerSocial::SetFriendNote`
  is dead in this branch (no caller); the Rust port correctly omits it. The slice's
  mention of SET_FRIEND_NOTE is moot for 1.12.1.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/Anticheat/extractor symbols in slice).

# Coverage
- C++ symbols in slice: AddToSocialList, RemoveFromSocialList, SendFriendList,
  SendIgnoreList, HasFriend, HasIgnore, GetNumberOfSocialsWithFlag, GetFriendInfo,
  MakeFriendStatusPacket, SendFriendStatus, BroadcastToFriendListers, LoadFromDB,
  Handle{FriendList,AddFriend,DelFriend,AddIgnore,DelIgnore}Opcode (+callbacks) =
  ~18. Mapped via tags: ~14. Not faithfully reproduced: SendIgnoreList (F1),
  AddToSocialList offline-resolve + limit (F2/F3), GetFriendInfo AFK/DND + cross-
  faction visibility gate (F4; cross-faction-show-offline is unreachable since
  cross-faction add is blocked, so not separately filed).
- Delegated (gtker): SMSG_FRIEND_LIST (faithful: u8 count + Friend[]),
  SMSG_FRIEND_STATUS (shortfall — F5, no online block, no golden test),
  SMSG_IGNORE_LIST (model exists, unused — F1). FriendResult enum verified
  value-for-value against C++ FriendsResult (DB_ERROR..UNKNOWN20, 0x00..0x1A).
- Tests run: `cargo nextest run -p world-core` -> 298 passed, 8 skipped; none social.
