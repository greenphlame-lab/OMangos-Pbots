---
area: chat
slice: ChatHandler message dispatch (HandleMessagechatOpcode + per-type routing, language gate, range fan-out, GM/AFK/DND, Player::Say/Yell/TextEmote/Whisper, HandleTextEmoteOpcode)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-15
---

# Summary
The core spoken-chat surface is a faithful port: say (25yd) / yell (300yd) / emote
(25yd, forced universal) fan out by horizontal distance with the sender included; the
language-skill gate rejects unknown ids (`SMSG_NOTIFICATION` "Unknown language") and
unlearned tongues ("You don't know that language"); whispers route by name across maps
with the player-not-found / wrong-faction notices and the whisper-inform echo plus the
away auto-reply tail. Party/raid and guild/officer chat — listed "Missing" in KNOWN —
are now implemented (delegated to the groups/guilds registries) and route correctly.
Six divergences remain in the implemented surface, none touching wire layout: the
text-emote animation is driven by the wrong field and never resolves the DBC animation;
the AFK/DND "update message while staying flagged" branch is collapsed into a toggle;
chat tags (GM/AFK/DND) are never stamped on chat lines though the state now exists;
dot-commands are only intercepted on /say (not /yell or /emote); emote ignores the
default own-team-only restriction; and the GM-mode / mod-language universal overrides are
absent. Mute/flood control remains deferred per KNOWN.

# Findings

## F1: Text-emote animation uses the client emoteNum, not the DBC textid [severity: major]
- C++: src/game/Chat/ChatHandler.cpp:866-885 (`HandleTextEmoteOpcode`) — resolves
  `em = sEmotesTextStore.LookupEntry(textEmote)`, takes `emoteId = em->textid` (the
  EmotesText.dbc animation id), filters out `EMOTE_STATE_SLEEP/SIT/KNEEL/ONESHOT_NONE`
  (no animation for those), and otherwise plays `HandleEmote(emoteId)`. The client's
  `emoteNum` is only echoed in `SMSG_TEXT_EMOTE` for sound/text variant selection — it is
  never the animation.
- Rust: crates/world-core/src/world.rs:21437-21476 (`player_text_emote`) — feeds the
  packet's `emote` (= `emoteNum`) straight into `SMSG_EMOTE { emote: Emote::try_from(emote) }`.
  EmotesText.dbc is not loaded anywhere (`rg EmotesText crates/ bin/` → no hits), so the
  textid is never consulted.
- Difference: for `/dance` (text_emote 34) the client sends an `emoteNum` that is not a
  valid `Emote` discriminant, so `Emote::try_from` fails and NO animation plays at all;
  for emoteNum values that happen to be valid `Emote` ids, an arbitrary wrong animation
  plays. C++ always plays the correct EmotesText.dbc animation and suppresses the four
  state emotes. The chat line itself (`SMSG_TEXT_EMOTE`) is correct in both.
- Suggested fix: load EmotesText.dbc, resolve `textid` from the `text_emote` id, apply the
  SLEEP/SIT/KNEEL/ONESHOT_NONE suppression, and play that as the `SMSG_EMOTE` animation.
- Resolution: `player_text_emote` now resolves the animation via
  `self.dbc.emote_text_anim(raw_text_emote)` (the DBC `textid`) instead of the packet's
  `emoteNum`, suppresses textids 0/12/13/68 (`ONESHOT_NONE`/`STATE_SLEEP`/`STATE_SIT`/
  `STATE_KNEEL`), and feeds that into `SMSG_EMOTE`. The `SMSG_TEXT_EMOTE` line still echoes
  `emoteNum`. crates/world-core/src/world.rs (`player_text_emote`).

## F2: AFK/DND "update message, keep flag" branch collapses into a toggle [severity: major]
- C++: src/game/Chat/ChatHandler.cpp:722-772 — if the player is ALREADY flagged and the
  message is non-empty, the flag stays set and only `autoReplyMsg` is updated; the flag is
  cleared only when the message is empty. A fresh flag always sets (default text if empty)
  and clears the opposite flag.
- Rust: crates/world-core/src/world.rs:19275-19312 (`set_away`, map flag) and
  world.rs:5314-5327 (`SetAway`, registry auto-reply) — both toggle purely on prior state
  vs requested `dnd`, ignoring whether the message is empty. world.rs:5322
  (`Some(state) if state.dnd == dnd => None`) clears the away message; the map flips the
  flag bit unconditionally.
- Difference: a player already `<AFK>` who re-issues `/afk Reading the auction house`
  (intending to update their reply text) instead has their AFK flag and away message
  cleared. C++ keeps them AFK with the new text. Concrete: send CMSG_MESSAGECHAT Afk with
  empty msg (now AFK), then Afk with "brb" — Rust ends NOT AFK; C++ ends AFK with reply
  "brb".
- Suggested fix: branch on `flagged` first; non-empty message while flagged updates the
  stored reply without toggling, empty message while flagged clears, unflagged always sets.
- Resolution: the message is now threaded into the map task (`MapCommand::SetAway` gains
  `message`, `map.set_away` gains it, server.rs passes it). The map flag transition moved to a
  pure `next_away_flags(flags, dnd, message_empty)` (already-flagged + non-empty = no-op;
  already-flagged + empty = clear; unflagged = set + clear opposite). The registry `SetAway`
  mirror branches on `flagged` first, supplying `default_away_message(dnd)` (709/710) when a
  fresh set has an empty message. The invented combat gate (absent from this baseline's
  `ToggleAFK`/`HandleMessagechatOpcode`) was dropped for faithful parity — see Suspected
  upstream divergences. crates/world-core/src/world.rs (`set_away`, `next_away_flags`,
  `WorldCommand::SetAway`, `default_away_message`), bin/vanilla-world-server/src/server.rs.

## F3: Chat tags (GM / AFK / DND) never stamped on chat lines [severity: minor]
- C++: src/game/Entities/Player.cpp:1887-1897 (`GetChatTag` → GM > AFK > DND) and
  Player.cpp:16720/16730/16740/16758 — Say/Yell/TextEmote/Whisper all pass `GetChatTag()`
  into the chat packet, so a GM's lines carry `CHAT_TAG_GM` and an AFK/DND player's lines
  carry the matching tag (the client renders `<AFK>`/`<DND>`/GM coloring).
- Rust: every `SMSG_MESSAGECHAT` build hardcodes `tag: PlayerChatTag::None`
  (world.rs:8027, 8038, 8055, 21424, plus 6297/6604/7098 for channel/group/guild). The
  player carries `gm_level` (entities.rs:301) and AFK/DND bits in `player_flags`
  (world.rs:19276-19277), so the tag is derivable but unused.
- Difference: a GM or AFK/DND player's say/yell/whisper/party/guild lines show no tag.
  Observable but cosmetic. (KNOWN lists "GM tags" as Missing; AFK/DND state is now tracked,
  so the AFK/DND tag has become an untracked sub-gap of an otherwise-known omission.)
- Suggested fix: derive `PlayerChatTag` from `gm_level`/`player_flags` (GM > AFK > DND) at
  each send site instead of `None`.
- Resolution: added `chat_tag(gm, afk, dnd)` (GM > AFK > DND) with two adapters —
  `player_chat_tag(&Player)` (map task, reads `gm_level` + AFK/DND `player_flags`) and
  `online_chat_tag(&OnlinePlayer)` (registry, reads a new `gm` field + the `away` mode).
  Stamped at say/yell/emote (`player_chat`), whisper (`route_whisper`, WHISPER only — the
  inform echo and afk/dnd reply stay `None` per `Player::Whisper`), party/raid
  (`fan_group_chat`), guild/officer (`fan_guild_chat`), and channel (`handle_channel_request`
  Say). `OnlinePlayer.gm` is populated at login from `player.gm_level > 0`.
  crates/world-core/src/world.rs.

## F4: Dot-commands only intercepted on /say, not /yell or /emote [severity: minor]
- C++: src/game/Chat/ChatHandler.cpp:175-186 — the combined `CHAT_MSG_SAY/EMOTE/YELL`
  case runs `ChatHandler(this).ParseCommands(msg)` for ALL THREE before speaking, so a GM
  typing `.<cmd>` in yell or emote has it consumed as a command.
- Rust: crates/world-core/src/world.rs:21358 — the dot-command gate is `if kind ==
  ChatKind::Say && ...`; Yell and Emote skip it. Inbound dispatch (server.rs:1613-1654)
  also only special-cases world dot-commands for `Say`.
- Difference: a GM typing `.tele ...` as a /yell or /e in Rust broadcasts the literal text
  as speech instead of running the command. Edge case (commands are conventionally /say).
- Suggested fix: run the dot-command gate for Yell and Emote as well, matching the combined
  C++ case.
- Resolution: the map-task gate in `player_chat` no longer requires `kind == ChatKind::Say`
  (runs for all three). server.rs collapses the Say/Yell/Emote arms into one combined arm that
  runs the world-wide dot intercept (`.announce`/`.scourge`) before dispatching with the right
  `ChatKind`, mirroring the combined `CHAT_MSG_SAY/EMOTE/YELL` case.
  crates/world-core/src/world.rs (`player_chat`), bin/vanilla-world-server/src/server.rs.

## F5: Emote ignores the default own-team-only restriction [severity: minor]
- C++: src/game/Entities/Player.cpp:16737-16744 (`Player::TextEmote`) —
  `SendMessageToSetInRange(data, range, true, !CONFIG_BOOL_ALLOW_TWO_SIDE_INTERACTION_CHAT)`;
  the config defaults to false (World.cpp:527) so the 4th arg `ownTeamOnly` is true —
  custom emotes reach only same-faction players in range. Say/Yell pass no such arg (reach
  both factions), which the Rust port matches.
- Rust: crates/world-core/src/world.rs:21426-21428 / `players_within` (21488-21498) — no
  faction filter for any kind, so a Horde `/e` emote reaches Alliance players in range.
- Difference: cross-faction players see each other's custom emotes when by default they
  should not. (HandleTextEmoteOpcode's standard emotes, F1's path, are NOT team-filtered in
  C++, so only the /e custom-emote line is affected.)
- Suggested fix: restrict the `ChatKind::Emote` fan-out to same-faction listeners (default),
  leaving Say/Yell cross-faction.
- Resolution: `player_chat`'s fan-out loop now skips listeners whose
  `is_alliance_race(race)` differs from the speaker's when `kind == ChatKind::Emote`; say/yell
  reach both factions unchanged. crates/world-core/src/world.rs (`player_chat`).

## F6: GM-mode and SPELL_AURA_MOD_LANGUAGE universal overrides absent [severity: minor]
- C++: src/game/Chat/ChatHandler.cpp:126-127 — a GameMaster's spoken language is forced to
  `LANG_UNIVERSAL` (everyone reads it); ChatHandler.cpp:154-157 — a
  `SPELL_AURA_MOD_LANGUAGE` aura overrides the spoken language to its misc value.
- Rust: crates/world-core/src/world.rs:21395-21399 — only Emote forces universal; Say/Yell
  convert the requested `language` verbatim with no GM or aura override.
- Difference: a GM speaking a racial tongue is heard only by listeners who know it (C++:
  everyone). A player under a language-mod aura (e.g. the Naaru/“Universal Language” items)
  speaks their real language instead of the aura's. Rare in Classic.
- Suggested fix: when the speaker is a GM force `Language::Universal` for Say/Yell; honor a
  language-mod aura if/when that aura type is modelled.
- Resolution: `player_chat` forces `Language::Universal` when the speaker's derived tag is
  `PlayerChatTag::Gm` (in addition to the existing Emote case). The
  `SPELL_AURA_MOD_LANGUAGE` override is NOT YET MODELLED — no such aura exists in the Rust
  aura set; documented inline. crates/world-core/src/world.rs (`player_chat`).

# Acknowledged divergences
- Singleton -> service/channel: `sObjectMgr.GetPlayer(name)` becomes a lookup over the world
  registry's online directory (`route_whisper`, world.rs:7993). Behavior preserved
  (case-insensitive name match, cross-map).
- ByteBuffer/opcodes -> typed crate: `BuildChatPacket`/`SMSG_*` migrated to
  wow_world_messages `SMSG_MESSAGECHAT` / `SMSG_TEXT_EMOTE` / `SMSG_EMOTE`; the three
  notice packets that the typed crate does not carry (`SMSG_NOTIFICATION`,
  `SMSG_CHAT_PLAYER_NOT_FOUND`, `SMSG_CHAT_WRONG_FACTION`) are hand-built via `chat::*`
  consts + `cstring_body` (chat.rs:49-63) — opcode values 0x01CB / 0x02A9 / 0x0219 verified.
- LANG_* mangos strings -> English literals: 805 "Unknown language" / 806 "You don't know
  that language" rendered as literal strings (chat.rs `player_chat`), matching the canonical
  English mangos_string rows.
- language_skill table (chat.rs:29-47) verified row-by-row against the racial language skill
  ids (orcish 109, common 98, gutterspeak 673, …); universal/addon (0 / 0xFFFFFFFF) gate-free.
- Party/raid/guild/officer chat: KNOWN listed these "Missing"; they are now implemented
  (`fan_group_chat` world.rs:6576, `fan_guild_chat` world.rs:7053) and route a chat line to
  every online member / officer with the speaker echoed. Leadership/raid-warning gating
  belongs to the groups subsystem and is out of this slice.
- Whisper away auto-reply tail (world.rs:8043-8060) mirrors Player::Whisper's isAFK/isDND
  branch.

# Deferred (tracked)
KNOWN explicitly defers, and these remain absent (not findings):
- Chat channels join/say (CMSG_JOIN_CHANNEL) — note: channel SAY is in fact wired
  (`ChannelRequest::Say`, server.rs:1663); join belongs to the channels subsystem.
- Mute (`CanSpeak`/`m_muteTime`) and flood control (`UpdateSpeakTime`) — no Rust
  equivalent; AFK/DND correctly stay exempt from these in C++, so their absence is
  internally consistent.

# Ledger & tag discrepancies
- KNOWN (2026-06-10) lists party/raid/guild/officer chat under "Missing"; they are
  implemented. KNOWN already hedges "these may now be implemented; verify" — confirmed
  implemented. UPSTREAM_SYNC.md note should drop them from Missing.
- KNOWN lists "AFK/DND flags" as Missing; the flag toggle and auto-reply ARE implemented
  (set_away, world.rs:19275 / 5314). Only the chat-line tag (F3) and the update-vs-toggle
  branch (F2) are incomplete. Note should be updated to reflect partial implementation.
- KNOWN lists "GM tags" as Missing — confirmed (F3); no chat send stamps a tag.
- Provenance tags checked: chat.rs header tags point at the correct
  ChatHandler.cpp/Player.cpp symbols; world.rs:21343 / 7992 / 6575 / 7052 upstream tags
  resolve to the right C++ functions. No mis-pointed tags found. Opcode constants in
  chat.rs:50-54 verified against Opcodes.h values.

# Suspected upstream divergences (fixed toward parity)
- The Rust `set_away` carried an invented "AFK toggle swallowed in combat" gate with an
  `upstream:` tag, but no such gate exists in this baseline's `WorldSession::HandleMessagechatOpcode`
  (CHAT_MSG_AFK/DND) or `Player::ToggleAFK`. The F2 rewrite drops it for faithful parity. If a
  combat gate is desired it is an intentional divergence for M4I_AUDIT.md, not a port artifact.

# Out of scope
- Eluna `OnChat`/`OnEmote`/`OnTextEmote` hooks (ChatHandler.cpp BUILD_ELUNA blocks) — Do
  NOT port.
- PlayerBot `RandomPlayerbotMgr`/`GetPlayerbotAI` chat fan-out (ENABLE_PLAYERBOTS blocks) —
  Do NOT port.
- Anticheat `m_anticheat->Say/Whisper/Channel/AutoReply` and `IsSilenced()` gating — Do NOT
  port (the Rust port has no silenced-only self-send path; all sends go to range).
- GM ticket whisper hook (`sTicketMgr.HookGMTicketWhisper`) — GM-ticket subsystem, not this
  slice.
- Battleground chat (`CHAT_MSG_BATTLEGROUND[_LEADER]`) — battleground subsystem.

# Coverage
- C++ symbols in slice: HandleMessagechatOpcode, CheckChatMessage, HandleEmoteOpcode,
  HandleTextEmoteOpcode, HandleChatIgnoredOpcode, SendPlayerNotFoundNotice,
  SendWrongFactionNotice, SendChatRestrictedNotice, Player::Say/Yell/TextEmote/Whisper,
  GetChatTag (14). Mapped via tags: 11. Not ported: HandleEmoteOpcode (standard /wave /sit
  one-shot — CMSG_EMOTE; not found in Rust dispatch, distinct from text-emote), 
  HandleChatIgnoredOpcode (SMSG CHAT_MSG_IGNORED echo on CMSG_CHAT_IGNORED — not found),
  SendChatRestrictedNotice (`SMSG_CHAT_RESTRICTED` — unused; tied to whisper-restriction GM
  feature). These three are untracked gaps but low-impact (ignore-echo and the standalone
  emote opcode); flagged here for ledger follow-up rather than as graded findings.
- Delegated (wow_world_messages): SMSG_MESSAGECHAT / SMSG_TEXT_EMOTE / SMSG_EMOTE field
  order and the name-length prefix in SMSG_TEXT_EMOTE are owned by the gtker crate;
  call-site usage matches MAPPING.md. No chat-specific golden byte test found in
  bin/vanilla-world-server/src/e2e.rs (it asserts on decoded `SMSG_MESSAGECHAT_ChatType`
  variants, not raw bytes); a golden test for the hand-built notice packets
  (SMSG_NOTIFICATION/PLAYER_NOT_FOUND/WRONG_FACTION) would pin F-class regressions — minor.
- Tests run: `cargo nextest run -p world-core chat` -> 3 passed (language table +
  notice-body nul-termination + an additem chat-link parse). No failures.
