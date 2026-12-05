//! Chat orchestration free functions relocated verbatim from [`super`](super).
//!
//! The `WorldHandle`/`run_world`-layer chat helpers: custom-channel requests, whisper routing,
//! chat tags, system/monster chat lines, MOTD delivery, and the play-sound audience resolver.
//! Byte-identical moves — bodies, doc comments, and `upstream:` provenance tags are carried
//! unchanged.

use std::collections::HashMap;

use dbc::Dbc;
use shared::ObjectGuid;

use super::{MapHandle, OnlinePlayer, Outgoing, SessionSender, chat_wire};
use crate::channels;
use crate::chat;
use crate::config::ServerConfig;
use crate::entities::Player;

/// One chat-channel client request. The world registry resolves names and factions before
/// driving the [`channels::Channels`] state machine.
pub enum ChannelRequest {
    /// `CMSG_JOIN_CHANNEL`.
    Join {
        /// The channel name as the client sent it.
        name: String,
        /// The supplied password (empty = none).
        password: String,
    },
    /// `CMSG_LEAVE_CHANNEL`.
    Leave {
        /// The channel name as the client sent it.
        name: String,
    },
    /// `CMSG_CHANNEL_LIST`.
    List {
        /// The channel name as the client sent it.
        name: String,
    },
    /// A spoken line (`CMSG_MESSAGECHAT` channel type).
    Say {
        /// The channel name as the client sent it.
        name: String,
        /// The spoken language id.
        language: u32,
        /// The chat line.
        message: String,
        /// The speaker's current honor rank, read on its map: the defense channels gate on its
        /// visual rank, and every line carries its internal rank. upstream: `Channel::Say`'s
        /// `player->GetHonorRankInfo()`.
        speaker_rank: crate::honor::HonorRankInfo,
    },
    /// `CMSG_CHANNEL_PASSWORD`.
    Password {
        /// The channel name as the client sent it.
        name: String,
        /// The new password (empty clears it).
        password: String,
    },
    /// `CMSG_CHANNEL_SET_OWNER`.
    SetOwner {
        /// The channel name as the client sent it.
        name: String,
        /// The named new owner.
        target: String,
    },
    /// `CMSG_CHANNEL_OWNER`.
    OwnerInquiry {
        /// The channel name as the client sent it.
        name: String,
    },
    /// `CMSG_CHANNEL_MODERATOR`/`UNMODERATOR`/`MUTE`/`UNMUTE`: one member-flag change.
    MemberFlag {
        /// The channel name as the client sent it.
        name: String,
        /// The named target player.
        target: String,
        /// The [`channels::member`] flag bit to change.
        flag: u8,
        /// Grant (`true`) or revoke.
        set: bool,
    },
    /// `CMSG_CHANNEL_INVITE`.
    Invite {
        /// The channel name as the client sent it.
        name: String,
        /// The named invitee.
        target: String,
    },
    /// `CMSG_CHANNEL_KICK` / `CMSG_CHANNEL_BAN`.
    KickOrBan {
        /// The channel name as the client sent it.
        name: String,
        /// The named target player.
        target: String,
        /// Ban (`true`) or plain kick.
        ban: bool,
    },
    /// `CMSG_CHANNEL_UNBAN`.
    Unban {
        /// The channel name as the client sent it.
        name: String,
        /// The named target player.
        target: String,
    },
    /// `CMSG_CHANNEL_ANNOUNCEMENTS`.
    Announcements {
        /// The channel name as the client sent it.
        name: String,
    },
    /// `CMSG_CHANNEL_MODERATE`.
    Moderate {
        /// The channel name as the client sent it.
        name: String,
    },
    /// `.channel list [max] [static]` — a GM readout, not a client opcode. upstream:
    /// `ChatHandler::HandleChannelListCommand`.
    GmList {
        /// Row cap.
        max: u32,
        /// List STATIC channels instead of ordinary custom ones.
        statics: bool,
    },
    /// `.channel static <name> <on|off>` — a GM conversion, not a client opcode. upstream:
    /// `ChatHandler::HandleChannelStaticCommand`.
    GmStatic {
        /// The channel name.
        name: String,
        /// `on` converts to static, `off` back.
        state: bool,
    },
}

/// The message-of-the-day lines: each non-empty `@`-separated segment (the client has no
/// `SMSG_MOTD`, so a blank MOTD, or an empty segment from a doubled, leading or trailing `@`, must
/// send no chat line at all). upstream: `WorldSession::SendMotd`'s `@`-split, whose `nextpos != pos`
/// and `pos < length` guards skip every empty segment.
pub(crate) fn motd_lines(motd: &str) -> impl Iterator<Item = &str> {
    motd.split('@').filter(|segment| !segment.is_empty())
}

/// Sends the message of the day to a just-logged-in player's session as system chat lines. The
/// 1.12.1 client has no `SMSG_MOTD`, so the MOTD is delivered as `CHAT_MSG_SYSTEM` messages, one per
/// `@`-separated segment. An empty MOTD sends nothing. upstream: `WorldSession::SendMotd`.
pub(crate) fn send_motd(session: &SessionSender, motd: &str) {
    for line in motd_lines(motd) {
        let (opcode, body) = chat_wire::system_line(line);
        let _ = session.send(Outgoing::Packet { opcode, body });
    }
}

/// One `CHAT_MSG_SYSTEM` line to a session — the world-router equivalent of the map's `gm_reply`,
/// used by the `.channel` readouts that answer from the channel registry.
/// upstream: `ChatHandler::PSendSysMessage`.
fn send_system_line(session: &SessionSender, text: &str) {
    let (opcode, body) = chat_wire::system_line(text);
    let _ = session.send(Outgoing::Packet { opcode, body });
}

/// Collapses every run of invisible characters (space, tab, BEL, newline) into a single space.
///
/// upstream: classic/src/shared/Util/Util.cpp `stripLineInvisibleChars`
fn strip_line_invisible_chars(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\u{7}' | '\n') {
            if !space {
                out.push(' ');
                space = true;
            }
        } else {
            out.push(ch);
            space = false;
        }
    }
    out
}

/// Whether the text carries a client escape sequence: a `|` that is not itself escaped by a
/// second `|` starts a colour/link/texture command.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::HasEscapeSequences`
fn has_escape_sequences(text: &str) -> bool {
    let mut rest = text;
    while let Some(pipe) = rest.find('|') {
        // Past the pipe; `|` is one byte, so this is always a character boundary.
        let after = rest.get(pipe + 1..).unwrap_or_default();
        if after.starts_with('|') {
            rest = after.get(1..).unwrap_or_default();
        } else {
            return true;
        }
    }
    false
}

/// What a chat line must do before it is delivered.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::CheckChatMessage`
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChatLineVerdict {
    /// Deliver this text — possibly rewritten (invisible characters collapsed).
    Send(String),
    /// Drop the line silently.
    Drop,
    /// Drop the line and disconnect the sender.
    Kick,
}

/// Runs upstream's pre-delivery gauntlet over one chat line.
///
/// Three checks, in upstream's order. A line over 255 bytes disconnects the sender outright (the
/// 1.12 client cannot produce one, so it is a crafted packet). Addon traffic and any account above
/// `SEC_PLAYER` skip everything after that. Then `ChatFakeMessagePreventing` collapses the invisible
/// characters used to fake a second speaker's name into the line, and
/// `ChatStrictLinkChecking.Severity` refuses a line carrying a client escape sequence — a hand-built
/// `|c…|Hitem:…|h` link, which is how a fabricated item link is passed off as real — with
/// `ChatStrictLinkChecking.Kick` deciding whether that also disconnects.
///
/// Severity is treated as on/off here: upstream's three levels only differ in how deeply
/// `CheckEscapeSequences` parses the link, and this port has the outer check (`HasEscapeSequences`)
/// but not the per-level link validators, so any non-zero severity refuses every escape sequence.
/// That is stricter than levels 1–2 upstream, never laxer.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::CheckChatMessage` (:45-82)
pub(crate) fn check_chat_message(
    text: &str,
    addon: bool,
    gm: bool,
    config: &crate::config::Chat,
) -> ChatLineVerdict {
    /// upstream: "check max length: as of pre-2.3.x disconnects the player".
    const MAX_CHAT_BYTES: usize = 255;
    if text.len() > MAX_CHAT_BYTES {
        return ChatLineVerdict::Kick;
    }
    if addon || gm {
        return ChatLineVerdict::Send(text.to_owned());
    }
    let text = if config.fake_message_preventing {
        strip_line_invisible_chars(text)
    } else {
        text.to_owned()
    };
    if config.strict_link_checking_severity > 0 && has_escape_sequences(&text) {
        return if config.strict_link_checking_kick {
            ChatLineVerdict::Kick
        } else {
            ChatLineVerdict::Drop
        };
    }
    ChatLineVerdict::Send(text)
}

/// Validates a `CMSG_JOIN_CHANNEL` name/password pair before the registry sees them, rewriting
/// `name` in place: an over-long name is truncated to 128 bytes at a UTF-8 character boundary
/// (never split mid-character) and has its invisible characters collapsed; an over-long password
/// refuses the join, as does a name carrying escape sequences unless the joiner is a GM.
/// The `Err` payload is the built `SMSG_CHANNEL_NOTIFY` to send back.
///
/// upstream: classic/src/game/Chat/ChannelHandler.cpp `WorldSession::CheckChatChannelNameAndPassword`
fn check_chat_channel_name_and_password(
    name: &mut String,
    password: &str,
    gm: bool,
) -> Result<(), (wire::ServerOpcode, Vec<u8>)> {
    // `utf8limit` caps the name at 128 *bytes* and then backs off to the last whole character,
    // so a multi-byte character straddling the limit is dropped rather than cut in half.
    const MAX: usize = 128;
    if name.len() > MAX {
        let mut end = MAX;
        while end > 0 && !name.is_char_boundary(end) {
            end -= 1;
        }
        name.truncate(end);
    }
    *name = strip_line_invisible_chars(name);
    if password.len() > MAX {
        return Err(wire::server::channel::plain(
            channels::notify::WRONG_PASSWORD,
            name,
        ));
    }
    // Higher-security accounts skip the remaining checks.
    if gm {
        return Ok(());
    }
    if has_escape_sequences(name) {
        tracing::warn!(
            channel = %name,
            "player attempted to join a chat channel whose name contains an escape sequence"
        );
        return Err(wire::server::channel::plain(
            channels::notify::INVALID_NAME,
            name,
        ));
    }
    Ok(())
}

/// Delivers channel notices to whoever is still online.
pub(crate) fn deliver_channel_notices(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    sends: Vec<channels::Send>,
) {
    for send in sends {
        if let Some(target) = online.get(&send.to) {
            let (opcode, body) = send.packet;
            let _ = target.session.send(Outgoing::Packet { opcode, body });
        }
    }
}

/// The `GM.Channel*Level` bypasses `player` carries, from their account security tier.
///
/// upstream: the `sWorld.getConfig(CONFIG_UINT32_GM_LEVEL_CHANNEL_MODERATION)` /
/// `..._CHANNEL_SILENT_JOIN` reads at the head of `Channel`'s handlers, against
/// `player->GetSession()->GetSecurity()`.
fn channel_bypass(player: &OnlinePlayer, config: &ServerConfig) -> channels::Bypass {
    channels::Bypass::resolve(
        u32::from(player.gm_level),
        config.gm.channel_moderation_level,
        config.gm.channel_silent_join_level,
    )
}

/// Whether `member` shows up in the channel member list `asker` requested.
///
/// Upstream runs the whole filter only for a `SEC_PLAYER` asker (`visibilityCheck`) — a GM of any
/// tier sees the full roster. For a plain player it hides members whose own security exceeds
/// `GM.InWhoList.Level`, and members who are not globally visible.
///
/// The `IsVisibleGloballyFor` half reduces, in this branch, to "hidden if GM-invisible": the asker
/// is `SEC_PLAYER`, so the `u->GetSession()->GetSecurity() > SEC_PLAYER` arm cannot fire and only
/// the `VISIBILITY_ON` / `VISIBILITY_OFF` arms remain. This port's registry does not mirror the
/// `.gm visible` state (only `.gm on`), so that half is not modelled and the security-tier half is
/// what runs — the same subset the `/who` listing already ports.
///
/// upstream: classic/src/game/Chat/Channel.cpp `Channel::SendChannelListResponse` +
/// classic/src/game/Entities/Player.cpp `Player::IsVisibleGloballyFor` (:17901)
fn channel_member_visible(
    asker: &OnlinePlayer,
    member: Option<&OnlinePlayer>,
    hide_above: u32,
) -> bool {
    if asker.is_gm() {
        return true;
    }
    // A member the registry no longer knows has logged out from under the channel; upstream's
    // `sObjectMgr.GetPlayer(i->first)` returns null for them and the row is skipped entirely.
    member.is_some_and(|member| u32::from(member.gm_level) <= hide_above)
}

/// Resolves and executes one channel request against the registry.
///
/// upstream: the `WorldSession::HandleChannel*` family + `ChannelMgr`.
#[expect(clippy::too_many_lines, reason = "one arm per channel opcode")]
pub(crate) fn handle_channel_request(
    registry: &mut channels::Channels,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    dbc: &Dbc,
    config: &ServerConfig,
    player: ObjectGuid,
    request: ChannelRequest,
) {
    let Some(me) = online.get(&player) else {
        return;
    };
    let alliance = me.alliance;
    let bypass = channel_bypass(me, config);
    let find = |name: &str| {
        online
            .iter()
            .find(|(_, other)| other.name.eq_ignore_ascii_case(name))
            .map(|(&guid, other)| (guid, other.alliance))
    };
    let sends = match request {
        ChannelRequest::Join { mut name, password } => {
            // An empty name is dropped without a word; anything else is normalised (and possibly
            // refused) first. upstream: `WorldSession::HandleJoinChannelOpcode`.
            if name.is_empty() {
                return;
            }
            match check_chat_channel_name_and_password(&mut name, &password, me.is_gm()) {
                // Built-in channels take their flags from ChatChannels.dbc; the world registry
                // resolved them at startup through the shared Dbc (passed via the closure below).
                Ok(()) => {
                    let mut sends = registry.join(
                        alliance,
                        &name,
                        &password,
                        player,
                        dbc.chat_channel_flags(&name),
                        me.guild_id,
                        bypass,
                    );
                    // A custom channel that has grown past `Channel.StaticAutoTreshold` becomes
                    // static — owner-less and unmoderated — on the join that crosses it.
                    // upstream: the trailing `SetStatic(true)` of `Channel::Join`.
                    sends.extend(registry.auto_static_on_join(
                        alliance,
                        &name,
                        config.chat.channel_static_auto_threshold,
                    ));
                    sends
                }
                Err(packet) => vec![channels::Send { to: player, packet }],
            }
        }
        ChannelRequest::Leave { name } => registry.leave(alliance, &name, player, true, bypass),
        ChannelRequest::List { name } => match registry.list(alliance, &name, player, |member| {
            channel_member_visible(me, online.get(&member), config.gm.in_who_list_level)
        }) {
            Ok((channel_name, flags, members)) => {
                let roster: Vec<(u64, u8)> = members
                    .into_iter()
                    .map(|row| (row.guid.raw(), row.flags))
                    .collect();
                let (opcode, body) =
                    wire::server::channel::channel_list(&channel_name, flags, &roster);
                let _ = me.session.send(Outgoing::Packet { opcode, body });
                Vec::new()
            }
            Err(send) => vec![send],
        },
        ChannelRequest::Say {
            name,
            language,
            message,
            speaker_rank,
        } => match registry.say(
            alliance,
            &name,
            player,
            bypass,
            // The defense channels speak only for an honor rank. upstream: `Channel::Say`'s
            // `GetChannelId()` checks against `player->GetHonorRankInfo().visualRank`.
            channels::defense_rank_muted(dbc.chat_channel_id(&name), speaker_rank.visual_rank),
            |reach| {
                // `Channel.RestrictedLanguageMode`: 1 restricts the client's built-in channels, 2 also
                // any owner-less (static) channel, 3 every channel. `0` restricts nothing.
                // upstream: the `switch (restriction)` of `Channel::Say`.
                let restricted = match config.chat.channel_restricted_language_mode {
                    1 => reach == channels::ChannelReach::Constant,
                    2 => matches!(
                        reach,
                        channels::ChannelReach::Constant | channels::ChannelReach::Public
                    ),
                    3 => true,
                    _ => false,
                };
                !restricted
                    || crate::names::check_public_message_language(
                        &message,
                        config.server.realm_zone,
                    )
            },
        ) {
            Ok(line) => {
                // The language rides out as the `uint32` the reference writes. It was
                // `Language::try_from(..).unwrap_or(Universal)`, and `LANG_ADDON` is
                // `0xFFFF_FFFF` — so an addon channel line would have gone out as a VISIBLE
                // universal one, printed into the player's chat window.
                // upstream: `ChatHandler::BuildChatPacket` writes `uint32(language)`.
                // upstream: the channel line carries the speaker's GetChatTag().
                let tag = online
                    .get(&player)
                    .map_or(chat_wire::CHAT_TAG_NONE, online_chat_tag);
                for recipient in line.recipients {
                    if let Some(target) = online.get(&recipient) {
                        // A member who has the speaker ignored never receives the line — unless
                        // the speaker is a moderator, whose line carries no sender to filter on.
                        // upstream: Channel::SendMessage drops recipients whose social list
                        // ignores the sender, and `Channel::Say` passes an empty sender for a
                        // moderator.
                        if line
                            .ignore_source
                            .is_some_and(|sender| target.ignores.contains(&sender))
                        {
                            continue;
                        }
                        // The line carries the speaker's internal honor rank.
                        // upstream: `BuildChatPacket(.., player->GetHonorRankInfo().rank)`.
                        let speaker = chat_wire::ChatSpeaker::channel(
                            line.channel.clone(),
                            player,
                            u32::from(speaker_rank.rank),
                        );
                        let (opcode, body) = speaker.line(language, &message, tag);
                        let _ = target.session.send(Outgoing::Packet { opcode, body });
                    }
                }
                Vec::new()
            }
            Err(send) => vec![send],
        },
        ChannelRequest::Password { name, password } => {
            registry.set_password(alliance, &name, player, &password, bypass)
        }
        ChannelRequest::SetOwner { name, target } => {
            let resolved = find(&target).map(|(guid, _)| (guid, target.as_str()));
            registry.set_owner(alliance, &name, player, resolved, &target, bypass)
        }
        ChannelRequest::OwnerInquiry { name } => {
            let send = registry.owner_inquiry(
                alliance,
                &name,
                player,
                // Only an owner the registry finds can be hidden. upstream:
                // `if (Player* owner = sObjectMgr.GetPlayer(ownerGuid))` around the same
                // security / global-visibility test the member list runs.
                |owner| {
                    online.get(&owner).is_none_or(|owner| {
                        channel_member_visible(me, Some(owner), config.gm.in_who_list_level)
                    })
                },
                |guid| online.get(&guid).map(|other| other.name.clone()),
            );
            vec![send]
        }
        ChannelRequest::MemberFlag {
            name,
            target,
            flag,
            set,
        } => {
            let resolved = find(&target).map(|(guid, _)| guid);
            registry.set_member_flag(
                alliance, &name, player, resolved, &target, flag, set, bypass,
            )
        }
        ChannelRequest::Invite { name, target } => {
            // The invitee's own ignore list decides whether the invite notice reaches them.
            // upstream: `Channel::Invite`'s `!target->GetSocial()->HasIgnore(guid)` guard.
            let resolved = find(&target).map(|(guid, target_alliance)| channels::InviteTarget {
                guid,
                alliance: target_alliance,
                ignores_inviter: online
                    .get(&guid)
                    .is_some_and(|other| other.ignores.contains(&player)),
            });
            registry.invite(alliance, &name, player, resolved, &target)
        }
        ChannelRequest::KickOrBan { name, target, ban } => {
            let resolved = find(&target).map(|(guid, _)| guid);
            registry.kick_or_ban(alliance, &name, player, resolved, &target, ban, bypass)
        }
        ChannelRequest::Unban { name, target } => {
            let resolved = find(&target).map(|(guid, _)| guid);
            registry.unban(alliance, &name, player, resolved, &target, bypass)
        }
        ChannelRequest::Announcements { name } => {
            registry.toggle_announcements(alliance, &name, player, bypass)
        }
        ChannelRequest::Moderate { name } => {
            registry.toggle_moderation(alliance, &name, player, bypass)
        }
        // The custom-channel readout: busiest first, capped, with the two badges. Constant
        // channels are excluded by the registry. upstream: `HandleChannelListCommand`.
        ChannelRequest::GmList { max, statics } => {
            let rows = registry.custom_channels(alliance, statics, max);
            if rows.is_empty() {
                // upstream: LANG_COMMAND_CHANNELS_NO_CHANNELS.
                send_system_line(
                    &me.session,
                    "There are no matching custom channels at the moment",
                );
            } else {
                // upstream: LANG_COMMAND_CHANNELS_LIST_HEADER — it reports the CAP, not the count.
                send_system_line(
                    &me.session,
                    &format!("Listing up to {max} custom channels matching criterea:"),
                );
                for row in rows {
                    let mut line = format!("* \"{}\" - {}", row.name, row.members);
                    if row.is_static {
                        // upstream: LANG_CHANNEL_CUSTOM_DETAILS_STATIC.
                        line.push_str(" (Static)");
                    }
                    if row.has_password {
                        // upstream: LANG_CHANNEL_CUSTOM_DETAILS_PASSWORD.
                        line.push_str(" (Password)");
                    }
                    send_system_line(&me.session, &line);
                }
            }
            Vec::new()
        }
        ChannelRequest::GmStatic { name, state } => {
            match registry.set_static(alliance, &name, state) {
                Ok((display, sends)) => {
                    // Upstream prints the confirmation only when the state actually moved: its
                    // caller guards the whole `SetStatic` call on `IsStatic() != state`.
                    if !sends.is_empty() || state {
                        // upstream: LANG_COMMAND_CHANNEL_STATIC_SUCCESS with LANG_ON/LANG_OFF.
                        send_system_line(
                            &me.session,
                            &format!(
                                "Conversion succeeded: channel '{display}' static status is now {}",
                                if state { "on" } else { "off" }
                            ),
                        );
                    }
                    Vec::new()
                }
                // upstream: `ChannelMgr::GetChannel` sends the refusal as a packet, not a line.
                Err(channels::StaticError::NoChannel) => {
                    vec![channels::Send {
                        to: player,
                        packet: wire::server::channel::plain(channels::notify::NOT_MEMBER, &name),
                    }]
                }
                Err(channels::StaticError::Password) => {
                    // upstream: LANG_COMMAND_CHANNEL_STATIC_PASSWORD.
                    send_system_line(
                        &me.session,
                        &format!("Conversion failed: channel '{name}' has password set"),
                    );
                    Vec::new()
                }
                Err(channels::StaticError::NotEligible) => {
                    // upstream: LANG_COMMAND_CHANNEL_STATIC_GLOBAL.
                    send_system_line(
                        &me.session,
                        &format!("Conversion failed: channel '{name}' is not eligible"),
                    );
                    Vec::new()
                }
            }
        }
    };
    deliver_channel_notices(online, sends);
}

/// The chat tag a line carries for its sender: GM outranks AFK outranks DND.
///
/// upstream: `Player::GetChatTag` — `isGMChat()` then `isAFK()` then `isDND()`.
pub(crate) fn chat_tag(gm: bool, afk: bool, dnd: bool) -> u8 {
    if gm {
        chat_wire::CHAT_TAG_GM
    } else if afk {
        chat_wire::CHAT_TAG_AFK
    } else if dnd {
        chat_wire::CHAT_TAG_DND
    } else {
        chat_wire::CHAT_TAG_NONE
    }
}

/// The chat tag a map-routed line (say/yell/emote) carries for its speaker, read from the
/// `<GM>` badge bit and the `AFK`/`DND` `player_flags` bits.
///
/// The badge is the toggleable `PLAYER_EXTRA_GM_CHAT` bit (`.gm chat on|off`), gated by
/// `level > SEC_PLAYER` — never derived from the tier alone, or a GM could not speak untagged.
/// `isGMChat`'s second gate, `level >= GM.ChatLevel`, is applied where the bit is written (the
/// login seed): `.gm chat` is itself `SEC_ADMINISTRATOR`, so no other writer can outrun it.
/// upstream: `Player::GetChatTag` → `Player::isGMChat`.
pub(crate) fn player_chat_tag(player: &Player) -> u8 {
    use crate::entities::{PLAYER_FLAGS_AFK, PLAYER_FLAGS_DND};
    chat_tag(
        player.gm_level > 0 && player.gm_chat,
        player.player_flags & PLAYER_FLAGS_AFK != 0,
        player.player_flags & PLAYER_FLAGS_DND != 0,
    )
}

/// The chat tag a registry-routed line (whisper/party/guild) carries for its sender. The `AFK`/
/// `DND` state is the `away` auto-reply's mode; the `<GM>` badge is the mirrored
/// `PLAYER_EXTRA_GM_CHAT` bit, so `.gm chat off` suppresses it here exactly as on the map.
/// upstream: `Player::GetChatTag` → `Player::isGMChat`.
pub(crate) fn online_chat_tag(player: &OnlinePlayer) -> u8 {
    let afk = matches!(&player.away, Some(away) if !away.dnd);
    let dnd = matches!(&player.away, Some(away) if away.dnd);
    chat_tag(player.is_gm() && player.gm_chat, afk, dnd)
}

/// Builds a `SMSG_MESSAGECHAT` system line, for world-router replies (`.gm ingame`/`.gm list`).
/// upstream: `ChatHandler::SendSysMessage`.
pub(crate) fn system_chat_line(text: &str) -> (wire::ServerOpcode, Vec<u8>) {
    chat_wire::system_line(text)
}

/// What the registry knows of a whisperer who may be on another map, for the receiving bot's trust
/// check. upstream: the `Player*` `PlayerbotSecurity::LevelFor(from)` reads.
#[cfg(feature = "playerbots")]
pub(super) fn bot_chat_facts(sender: &OnlinePlayer) -> crate::bot_host::ChatSenderFacts {
    crate::bot_host::ChatSenderFacts {
        account_id: sender.account_id,
        alliance: sender.alliance,
        level: u32::from(sender.party_stats.level),
        guild_id: sender.guild_id,
        is_bot: sender.is_bot,
    }
}

/// Whispers are always readable (forced universal language).
///
/// `in_group` answers `isAllowedWhisperFrom`'s group arm: whether the second guid (the whisperer) is
/// a member of the first's (the receiver's) current group — the battleground raid while they are in
/// one, else their party/raid. The registry record carries no group, so the world loop supplies it.
///
/// There is no ignore check: classic delivers a whisper to a player who ignores the sender, and the
/// ignoring client answers `CMSG_CHAT_IGNORED`, which is what tells the whisperer.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleMessagechatOpcode`
/// (`CHAT_MSG_WHISPER`) + classic/src/game/Entities/Player.cpp `Player::Whisper` (:16601) and
/// `Player::isAllowedWhisperFrom` (:2595)
#[cfg_attr(
    not(feature = "playerbots"),
    expect(
        clippy::needless_pass_by_value,
        reason = "`message` is moved only into the bot-whisper delivery"
    )
)]
pub(crate) fn route_whisper(
    online: &mut HashMap<ObjectGuid, OnlinePlayer>,
    // Used (under `playerbots`) to route a whisper addressed to a bot onto the bot's map task.
    #[cfg_attr(not(feature = "playerbots"), expect(unused_variables))] maps: &HashMap<
        (u32, u32),
        MapHandle,
    >,
    from: ObjectGuid,
    target: &str,
    message: String,
    config: &ServerConfig,
    in_group: impl Fn(ObjectGuid, ObjectGuid) -> bool,
) {
    let Some(sender) = online.get(&from) else {
        return;
    };
    let not_found = || {
        let (opcode, body) = chat::chat_player_not_found(target);
        let _ = sender.session.send(Outgoing::Packet { opcode, body });
    };
    let Some((receiver_guid, receiver)) = online
        .iter()
        .find(|(_, player)| player.name.eq_ignore_ascii_case(target))
    else {
        return not_found();
    };
    let receiver_guid = *receiver_guid;
    // "tSecurity == SEC_PLAYER && pSecurity > SEC_PLAYER && !player->isAcceptWhispers()": only a
    // plain player whispering a staff account that has `.whispers off` is told it is not there.
    if !sender.is_gm() && receiver.is_gm() && !receiver.accept_whispers {
        return not_found();
    }
    // Cross-faction whisper is blocked unless `AllowTwoSide.Interaction.Chat` is set or either party
    // is a GM — the wrong-faction notice fires only when both are `SEC_PLAYER` and the config is off.
    let cross_faction_blocked =
        !config.allow_two_side.interaction_chat && !sender.is_gm() && !receiver.is_gm();
    if cross_faction_blocked && receiver.alliance != sender.alliance {
        let (opcode, body) = chat::chat_wrong_faction();
        let _ = sender.session.send(Outgoing::Packet { opcode, body });
        return;
    }
    // `.wr on` restricts whispers to the receiver's friends, group and guild; a whisperer in GM
    // mode (`IsGameMaster`, not the account tier) bypasses it, and anyone else is told so by name.
    if receiver.whisper_restriction && !sender.gm_mode {
        let allowed = receiver.friends.contains(&from)
            || in_group(receiver_guid, from)
            || (receiver.guild_id != 0 && receiver.guild_id == sender.guild_id);
        if !allowed {
            let (opcode, body) = system_chat_line(&format!(
                "{} did not receive your message because they are currently restricting whispers \
                 to their friends, guild, and group.",
                receiver.name
            ));
            let _ = sender.session.send(Outgoing::Packet { opcode, body });
            return;
        }
    }
    // A whisper addressed to a server-side bot is a command, not chat: the sender still sees their
    // own outgoing line (the inform echo), but the text is routed to the bot's map task to be parsed
    // and enqueued for its AI — there is no client to deliver a chat window to, and no away reply.
    // upstream: a whisper to a bot is consumed by `PlayerbotAI::HandleCommand`, not displayed.
    #[cfg(feature = "playerbots")]
    if receiver.is_bot {
        let inform = chat_wire::ChatSpeaker::from_unit(
            wire::server::chat::CHAT_MSG_WHISPER_INFORM,
            receiver_guid,
        )
        .plain(&message);
        let _ = sender.session.send(Outgoing::Packet {
            opcode: inform.0,
            body: inform.1,
        });
        if let Some(handle) = maps.get(&(receiver.map_id, receiver.instance_id)) {
            // `0x06` = `CHAT_MSG_WHISPER`, the channel the bot replies back on. A whisper always
            // carries a spoken language (1.12 has no WHISPER addon channel — Mangosbot spoofs it with
            // a `BOT\t`-prefixed real whisper), so `lang` is `0` (`LANG_UNIVERSAL`), never `LANG_ADDON`.
            handle.deliver_bot_chat(
                receiver_guid,
                from,
                sender.is_gm(),
                (0x06, 0),
                message,
                Some(bot_chat_facts(sender)),
            );
        }
        reenable_whispers(online, from);
        return;
    }
    // The whisper carries the sender's chat tag; the inform echo and away-reply do not.
    // upstream: Player::Whisper passes GetChatTag() to the WHISPER packet, CHAT_TAG_NONE to
    // WHISPER_INFORM and the afk/dnd reply.
    let to_receiver = chat_wire::ChatSpeaker::from_unit(wire::server::chat::CHAT_MSG_WHISPER, from)
        .line(
            wire::server::chat::LANG_UNIVERSAL,
            &message,
            online_chat_tag(sender),
        );
    let _ = receiver.session.send(Outgoing::Packet {
        opcode: to_receiver.0,
        body: to_receiver.1,
    });
    let inform = chat_wire::ChatSpeaker::from_unit(
        wire::server::chat::CHAT_MSG_WHISPER_INFORM,
        receiver_guid,
    )
    .plain(&message);
    let _ = sender.session.send(Outgoing::Packet {
        opcode: inform.0,
        body: inform.1,
    });
    // The away auto-reply rides back to the whisperer (the whisper still delivers), after the
    // whisper-acceptance re-enable. upstream: Player::Whisper's isAFK/isDND tail.
    let away_reply = receiver.away.as_ref().map(|away| {
        let chat_type = if away.dnd {
            wire::server::chat::CHAT_MSG_DND
        } else {
            wire::server::chat::CHAT_MSG_AFK
        };
        chat_wire::ChatSpeaker::from_unit(chat_type, receiver_guid).plain(&away.message)
    });
    reenable_whispers(online, from);
    if let (Some((opcode, body)), Some(sender)) = (away_reply, online.get(&from)) {
        let _ = sender.session.send(Outgoing::Packet { opcode, body });
    }
}

/// Whispering someone turns the whisperer's own whisper acceptance back on, with the
/// `LANG_COMMAND_WHISPERON` line.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::Whisper`
/// (`if (!isAcceptWhispers()) { SetAcceptWhispers(true); SendSysMessage(LANG_COMMAND_WHISPERON); }`)
fn reenable_whispers(online: &mut HashMap<ObjectGuid, OnlinePlayer>, from: ObjectGuid) {
    /// upstream: `mangos_string` 285 `LANG_COMMAND_WHISPERON`.
    const LANG_COMMAND_WHISPERON: &str = "Accepting Whisper: ON";
    if let Some(sender) = online.get_mut(&from)
        && !sender.accept_whispers
    {
        sender.accept_whispers = true;
        let (opcode, body) = system_chat_line(LANG_COMMAND_WHISPERON);
        let _ = sender.session.send(Outgoing::Packet { opcode, body });
    }
}

/// Whether a monster chat type (`CHAT_TYPE_*`) reaches the speaker's whole zone rather than just
/// the players near it: only the zone-wide yell (6) and zone-wide emote (7). Drives the observer set
/// in [`MapState::monster_text_typed`]. upstream: `WorldObject::MonsterText`'s `IsZoneType` branch.
pub(crate) fn monster_chat_reaches_zone(chat_type: u8) -> bool {
    matches!(chat_type, 6 | 7)
}

/// The reach of a map-wide broadcast (a yell or sound that is not range-limited to the speaker's
/// neighbourhood). upstream: `Map::MonsterYellToMap` / `Map::PlayDirectSoundToMap` (whole map) and
/// the `ZONE`/`AREA` cases of `WorldObject::MonsterText` / `PlayPacketParameters`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MapAudience {
    /// Every player on the map.
    Map,
    /// Only players whose zone id matches.
    Zone(u32),
    /// Only players whose area id matches.
    Area(u32),
}

/// The resolved audience of a `SCRIPT_COMMAND_PLAY_SOUND` step, before the packet-kind choice
/// (music / distance / map / direct). A zero id in `Zone`/`Area` means "fall back to the source's".
/// upstream: the `PlayPacketParameters` built in the `SCRIPT_COMMAND_PLAY_SOUND` handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SoundParamAudience {
    /// Players near the source (the `PLAY_SET` default).
    Near,
    /// A single player (datalong2 bit 1).
    Target(ObjectGuid),
    /// Every player in a zone — datalong3, or the source's zone when 0 (datalong2 bit 8).
    Zone(u32),
    /// Every player in an area — datalong3, or the source's area when 0 (datalong2 bit 16).
    Area(u32),
}

/// Resolves which players a `SCRIPT_COMMAND_PLAY_SOUND` step addresses, honouring the datalong2
/// override order: ZONE (8) beats AREA (16) beats TARGET (1), with `Near` when no reach bit is set.
/// `target` is the already-validated player endpoint for bit 1. This is the param selection only;
/// the map-wide bit (4) and the packet kind are decided by the caller.
/// upstream: the `PlayPacketParameters` chain in `ScriptAction::HandleScriptStep`'s `PLAY_SOUND` case.
pub(crate) fn play_sound_param_audience(
    flags: u32,
    play_parameter: u32,
    target: Option<ObjectGuid>,
) -> SoundParamAudience {
    if flags & 8 != 0 {
        SoundParamAudience::Zone(play_parameter)
    } else if flags & 16 != 0 {
        SoundParamAudience::Area(play_parameter)
    } else if let Some(guid) = target {
        SoundParamAudience::Target(guid)
    } else {
        SoundParamAudience::Near
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `<GM>` badge is a toggleable bit, not a security tier: `Player::GetChatTag` reads
    /// `isGMChat()`, which tests `PLAYER_EXTRA_GM_CHAT`. A GM with the bit clear speaks untagged.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetChatTag`/`Player::isGMChat`
    #[test]
    fn the_gm_chat_badge_follows_the_toggleable_bit_not_the_security_tier() {
        // Arrange: an administrator-tier character with the badge bit clear.
        let mut player = crate::entities::Player::test_dummy();
        player.gm_level = 3;
        player.gm_chat = false;

        // Act / Assert: no badge while the bit is clear…
        assert_eq!(player_chat_tag(&player), chat_wire::CHAT_TAG_NONE);

        // …and the badge once `.gm chat on` sets it.
        player.gm_chat = true;
        assert_eq!(player_chat_tag(&player), chat_wire::CHAT_TAG_GM);

        // A plain player can never carry it, whatever the bit says.
        player.gm_level = 0;
        assert_eq!(player_chat_tag(&player), chat_wire::CHAT_TAG_NONE);
    }

    #[test]
    fn an_over_long_channel_name_is_truncated_on_a_character_boundary() {
        // Arrange: 50 three-byte characters = 150 bytes, so the 128-byte limit falls inside a
        // character (128 is not a multiple of 3).
        let mut name = "あ".repeat(50);

        // Act
        let checked = check_chat_channel_name_and_password(&mut name, "", false);

        // Assert: the join proceeds on the longest whole-character prefix that fits, never a
        // split character.
        assert!(checked.is_ok());
        assert_eq!(name.len(), 126);
        assert_eq!(name.chars().count(), 42);
    }

    #[test]
    fn an_over_long_password_refuses_the_join() {
        // Arrange
        let mut name = "Club".to_owned();
        let password = "x".repeat(129);

        // Act
        let refusal = check_chat_channel_name_and_password(&mut name, &password, false)
            .expect_err("a 129-byte password is refused");

        // Assert: the refusal is the wrong-password notice naming the channel.
        assert_eq!(refusal.1.first(), Some(&channels::notify::WRONG_PASSWORD));
        assert_eq!(refusal.1.get(1..), Some(&b"Club\0"[..]));
        // A 128-byte password is still accepted.
        assert!(check_chat_channel_name_and_password(&mut name, &"x".repeat(128), false).is_ok());
    }

    /// The pre-delivery gauntlet, key by key. A GM and an addon line skip everything but the length
    /// cap; a plain player's line has its invisible characters collapsed and is refused outright if
    /// it carries a hand-built escape sequence, with the kick switch deciding how hard.
    ///
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::CheckChatMessage`
    #[test]
    fn the_chat_gauntlet_applies_each_switch_it_is_named_for() {
        // Arrange
        let off = crate::config::Chat {
            fake_message_preventing: false,
            strict_link_checking_severity: 0,
            strict_link_checking_kick: false,
            ..crate::config::Chat::default()
        };
        let strict = crate::config::Chat {
            fake_message_preventing: true,
            strict_link_checking_severity: 1,
            strict_link_checking_kick: false,
            ..crate::config::Chat::default()
        };
        let kicking = crate::config::Chat {
            strict_link_checking_kick: true,
            ..strict.clone()
        };
        let faked = "Player\u{7}\u{7}says";
        let linked = "look: |cff00ff00|Hitem:12345|h[Sword]|h|r";

        // Act + Assert: length first, and it applies to everyone.
        let long = "x".repeat(256);
        assert_eq!(
            check_chat_message(&long, true, true, &off),
            ChatLineVerdict::Kick,
            "over 255 bytes disconnects even a GM sending addon traffic"
        );
        // With every switch off the line is delivered untouched.
        assert_eq!(
            check_chat_message(faked, false, false, &off),
            ChatLineVerdict::Send(faked.to_owned())
        );
        // `ChatFakeMessagePreventing` collapses the invisible run into one space.
        assert_eq!(
            check_chat_message(faked, false, false, &strict),
            ChatLineVerdict::Send("Player says".to_owned())
        );
        // `ChatStrictLinkChecking.Severity` refuses a forged link; `.Kick` escalates.
        assert_eq!(
            check_chat_message(linked, false, false, &strict),
            ChatLineVerdict::Drop
        );
        assert_eq!(
            check_chat_message(linked, false, false, &kicking),
            ChatLineVerdict::Kick
        );
        // A GM and an addon line skip both checks.
        assert_eq!(
            check_chat_message(linked, false, true, &kicking),
            ChatLineVerdict::Send(linked.to_owned()),
            "a GM's links are not second-guessed"
        );
        assert_eq!(
            check_chat_message(linked, true, false, &kicking),
            ChatLineVerdict::Send(linked.to_owned()),
            "addon traffic is exempt"
        );
    }

    #[test]
    fn a_channel_name_with_escape_sequences_is_refused_for_plain_players_only() {
        // Arrange: a name carrying an item-link escape.
        let mut name = "|cffffffff|Hitem:1:0:0:0|h[Thing]|h|r".to_owned();

        // Act
        let refusal = check_chat_channel_name_and_password(&mut name, "", false)
            .expect_err("escape sequences are refused");

        // Assert
        assert_eq!(refusal.1.first(), Some(&channels::notify::INVALID_NAME));
        // A doubled pipe is an escaped pipe, not a command.
        let mut escaped = "a||b".to_owned();
        assert!(check_chat_channel_name_and_password(&mut escaped, "", false).is_ok());
        // A GM skips the check entirely.
        let mut gm_name = "|cffffffff|Hitem:1:0:0:0|h[Thing]|h|r".to_owned();
        assert!(check_chat_channel_name_and_password(&mut gm_name, "", true).is_ok());
    }

    #[test]
    fn a_channel_name_collapses_its_invisible_characters() {
        // Arrange / Act: runs of space/tab/BEL/newline collapse to a single space.
        let mut name = "General \t-\u{7}\u{7} Elwynn".to_owned();
        assert!(check_chat_channel_name_and_password(&mut name, "", false).is_ok());

        // Assert
        assert_eq!(name, "General - Elwynn");
    }

    #[test]
    fn only_zone_chat_types_reach_the_whole_zone() {
        // Arrange / Act / Assert: zone-yell (6) and zone-emote (7) are zone-wide; say/yell/emote
        // (0/1/2) stay range-limited.
        assert!(monster_chat_reaches_zone(6));
        assert!(monster_chat_reaches_zone(7));
        assert!(!monster_chat_reaches_zone(0));
        assert!(!monster_chat_reaches_zone(1));
        assert!(!monster_chat_reaches_zone(2));
    }

    #[test]
    fn play_sound_zone_and_area_bits_outrank_the_target_bit() {
        // Arrange: a player endpoint resolved for the target bit.
        let player = Some(ObjectGuid::from_raw(42));

        // Act / Assert: no reach bit falls back to nearby.
        assert_eq!(
            play_sound_param_audience(0, 0, player),
            SoundParamAudience::Target(ObjectGuid::from_raw(42)),
        );
        assert_eq!(
            play_sound_param_audience(0, 0, None),
            SoundParamAudience::Near,
        );

        // ZONE (8) wins even with the target bit set, carrying datalong3 (0 = source's zone).
        assert_eq!(
            play_sound_param_audience(1 | 8, 1519, player),
            SoundParamAudience::Zone(1519),
        );
        assert_eq!(
            play_sound_param_audience(8, 0, None),
            SoundParamAudience::Zone(0),
        );

        // AREA (16) wins over the target bit, and ZONE outranks AREA when both are set.
        assert_eq!(
            play_sound_param_audience(1 | 16, 9, player),
            SoundParamAudience::Area(9),
        );
        assert_eq!(
            play_sound_param_audience(8 | 16, 7, None),
            SoundParamAudience::Zone(7),
        );
    }

    #[test]
    fn an_empty_motd_produces_no_lines() {
        // Arrange / Act / Assert: a blank MOTD sends zero chat lines (not one empty line), matching
        // upstream's @-split whose loop produces nothing for an empty string.
        assert_eq!(motd_lines("").count(), 0);
    }

    #[test]
    fn a_motd_splits_into_one_line_per_at_segment() {
        // Arrange
        let motd = "Welcome!@Server resets at midnight.";
        // Act
        let lines: Vec<&str> = motd_lines(motd).collect();
        // Assert
        assert_eq!(lines, ["Welcome!", "Server resets at midnight."]);
    }

    #[test]
    fn empty_at_segments_of_a_motd_send_no_lines() {
        // Arrange: a doubled and a trailing '@', plus a leading one.
        let motd = "@Welcome!@@Raid tonight@";
        // Act
        let lines: Vec<&str> = motd_lines(motd).collect();
        // Assert: upstream's `nextpos != pos` / `pos < length` guards skip every empty segment.
        assert_eq!(lines, ["Welcome!", "Raid tonight"]);
    }

    #[test]
    fn a_motd_without_separators_is_a_single_line() {
        assert_eq!(motd_lines("One line").collect::<Vec<_>>(), ["One line"]);
    }

    #[test]
    fn chat_tag_ranks_gm_over_afk_over_dnd() {
        // GM outranks everything; AFK outranks DND; otherwise None.
        assert_eq!(chat_tag(true, true, true), chat_wire::CHAT_TAG_GM);
        assert_eq!(chat_tag(false, true, true), chat_wire::CHAT_TAG_AFK);
        assert_eq!(chat_tag(false, false, true), chat_wire::CHAT_TAG_DND);
        assert_eq!(chat_tag(false, false, false), chat_wire::CHAT_TAG_NONE);
    }

    /// An online alliance player named `name`, with the receiving end of its session.
    fn online(name: &str) -> (OnlinePlayer, crate::session_channel::SessionReceiver) {
        let (session, rx) = crate::session_channel::session_channel(0, "client");
        let player = OnlinePlayer {
            name: name.to_owned(),
            alliance: true,
            session,
            away: None,
            gm_level: 0,
            gm_mode: false,
            taxi_cheat: false,
            gm_invisible: false,
            unkillable: false,
            auction_access_mode: 0,
            recall_point: None,
            gm_chat: false,
            accept_whispers: true,
            accept_tickets: false,
            whisper_restriction: false,
            party_stats: crate::groups::PartyStats::default(),
            race: 1,
            class: 1,
            lfg_talent_tab: 0,
            account_id: 1,
            friends: Vec::new(),
            ignores: Vec::new(),
            map_id: 0,
            instance_id: 0,
            is_bot: false,
            pos_x: 0.0,
            pos_y: 0.0,
            pos_z: 0.0,
            guild_id: 0,
            locale: crate::locales::DEFAULT_LOCALE,
        };
        (player, rx)
    }

    /// The opcodes (and, for a channel notice, the notice byte) a session has been sent.
    fn received(rx: &mut crate::session_channel::SessionReceiver) -> Vec<(wire::ServerOpcode, u8)> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|out| match out {
                Outgoing::Packet { opcode, body } => {
                    Some((opcode, body.first().copied().unwrap_or(0)))
                }
                _ => None,
            })
            .collect()
    }

    /// The `SMSG_MESSAGECHAT` bodies a session has been sent, as lossy text (enough to find a
    /// message or a system line in).
    fn chat_texts(rx: &mut crate::session_channel::SessionReceiver) -> Vec<(u32, String)> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|out| match out {
                Outgoing::Packet { opcode, body } if opcode == wire::opcodes::SMSG_MESSAGECHAT => {
                    Some((
                        u32::from(body.first().copied().unwrap_or(0)),
                        String::from_utf8_lossy(&body).into_owned(),
                    ))
                }
                _ => None,
            })
            .collect()
    }

    /// Classic has no server-side ignore check on a whisper: the line is delivered and echoed,
    /// and it is the ignoring CLIENT that answers `CMSG_CHAT_IGNORED`.
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `HandleMessagechatOpcode`
    /// (`CHAT_MSG_WHISPER`) + classic/src/game/Entities/Player.cpp `Player::Whisper` (:16601)
    #[tokio::test]
    async fn a_whisper_to_an_ignorer_is_still_delivered_and_echoed() {
        let from = ObjectGuid::from_high_counter(shared::HighGuid::Player, 1);
        let to = ObjectGuid::from_high_counter(shared::HighGuid::Player, 2);
        let (sender, mut sender_rx) = online("Caller");
        let (mut receiver, mut receiver_rx) = online("Ignorer");
        receiver.ignores.push(from);
        let mut players = HashMap::from([(from, sender), (to, receiver)]);

        route_whisper(
            &mut players,
            &HashMap::new(),
            from,
            "Ignorer",
            "hi".to_owned(),
            &ServerConfig::default(),
            |_, _| false,
        );

        let delivered = chat_texts(&mut receiver_rx);
        assert!(
            delivered
                .iter()
                .any(|(kind, _)| *kind == wire::server::chat::CHAT_MSG_WHISPER),
            "the ignorer's client is sent the whisper"
        );
        assert!(
            chat_texts(&mut sender_rx)
                .iter()
                .any(|(kind, _)| *kind == wire::server::chat::CHAT_MSG_WHISPER_INFORM),
            "and the whisperer gets the inform echo"
        );
    }

    /// `.wr on` admits friends, guild AND group members, and refuses anyone else with upstream's
    /// own system line — not the player-not-found notice. A GM in GM mode bypasses it.
    /// upstream: classic/src/game/Chat/ChatHandler.cpp (`isEnabledWhisperRestriction`) +
    /// classic/src/game/Entities/Player.cpp `Player::isAllowedWhisperFrom` (:2595)
    #[tokio::test]
    async fn whisper_restriction_admits_group_members_and_names_the_refusal() {
        let from = ObjectGuid::from_high_counter(shared::HighGuid::Player, 1);
        let to = ObjectGuid::from_high_counter(shared::HighGuid::Player, 2);
        let (sender, mut sender_rx) = online("Groupie");
        let (mut receiver, mut receiver_rx) = online("Private");
        receiver.whisper_restriction = true;
        let mut players = HashMap::from([(from, sender), (to, receiver)]);
        let config = ServerConfig::default();

        // A groupmate gets through.
        route_whisper(
            &mut players,
            &HashMap::new(),
            from,
            "Private",
            "hi".to_owned(),
            &config,
            |receiver, sender| receiver == to && sender == from,
        );
        assert!(
            chat_texts(&mut receiver_rx)
                .iter()
                .any(|(kind, _)| *kind == wire::server::chat::CHAT_MSG_WHISPER),
            "a group member is an allowed whisperer"
        );
        let _ = received(&mut sender_rx);

        // A stranger is told why, by name.
        route_whisper(
            &mut players,
            &HashMap::new(),
            from,
            "Private",
            "hi".to_owned(),
            &config,
            |_, _| false,
        );
        assert!(
            received(&mut receiver_rx).is_empty(),
            "the stranger's line is not delivered"
        );
        let notices = chat_texts(&mut sender_rx);
        assert!(
            notices.iter().any(|(kind, text)| *kind == wire::server::chat::CHAT_MSG_SYSTEM
                && text.contains("Private did not receive your message because they are currently restricting whispers to their friends, guild, and group.")),
            "upstream's restriction notice, not CHAT_PLAYER_NOT_FOUND: {notices:?}"
        );
    }

    /// Whispering turns the whisperer's own whisper acceptance back on, with the
    /// `LANG_COMMAND_WHISPERON` line. upstream: classic/src/game/Entities/Player.cpp
    /// `Player::Whisper` (`if (!isAcceptWhispers()) { SetAcceptWhispers(true); ... }`)
    #[tokio::test]
    async fn whispering_turns_the_senders_whisper_acceptance_back_on() {
        let from = ObjectGuid::from_high_counter(shared::HighGuid::Player, 1);
        let to = ObjectGuid::from_high_counter(shared::HighGuid::Player, 2);
        let (mut sender, mut sender_rx) = online("Quiet");
        sender.gm_level = 1;
        sender.accept_whispers = false;
        let (receiver, _receiver_rx) = online("Friend");
        let mut players = HashMap::from([(from, sender), (to, receiver)]);

        route_whisper(
            &mut players,
            &HashMap::new(),
            from,
            "Friend",
            "hi".to_owned(),
            &ServerConfig::default(),
            |_, _| false,
        );

        assert!(
            players.get(&from).is_some_and(|p| p.accept_whispers),
            "SetAcceptWhispers(true)"
        );
        assert!(
            chat_texts(&mut sender_rx)
                .iter()
                .any(|(kind, text)| *kind == wire::server::chat::CHAT_MSG_SYSTEM
                    && text.contains("Accepting Whisper: ON")),
            "LANG_COMMAND_WHISPERON"
        );
    }

    /// The `player_rank` word of a `CHAT_MSG_CHANNEL` line: the `u32` that follows the
    /// NUL-terminated channel name.
    fn rank_of_channel_line(body: &[u8], channel: &str) -> Option<u32> {
        // u8 type + u32 language, then the NUL-terminated channel name, then the rank.
        let at = 1 + 4 + channel.len() + 1;
        Some(u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?))
    }

    /// `WorldDefense` speaks only for a visual honor rank of 11 or more; anyone below is answered
    /// with the "muted" notice and nobody hears them. A line that does go out carries the
    /// speaker's internal honor rank.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::Say` (:608-616 the
    /// `SPEAK_IN_WORLDDEFENSE_RANK` gate, :658 `BuildChatPacket(.., GetHonorRankInfo().rank)`);
    /// classic/src/game/Chat/Channel.h:31 `SPEAK_IN_WORLDDEFENSE_RANK 11`.
    #[tokio::test]
    async fn world_defense_mutes_a_speaker_below_visual_rank_eleven() {
        /// `CHANNEL_ID_WORLD_DEFENSE`.
        const WORLD_DEFENSE: u32 = 23;
        let speaker = ObjectGuid::from_high_counter(shared::HighGuid::Player, 1);
        let listener = ObjectGuid::from_high_counter(shared::HighGuid::Player, 2);
        let (speaker_entry, mut speaker_rx) = online("Speaker");
        let (listener_entry, mut listener_rx) = online("Listener");
        let online_players = HashMap::from([(speaker, speaker_entry), (listener, listener_entry)]);
        let mut dbc = Dbc::empty();
        dbc.push_chat_channel(WORLD_DEFENSE, "WorldDefense");
        let config = ServerConfig::default();
        let mut registry = channels::Channels::with_two_side(false);
        for who in [speaker, listener] {
            handle_channel_request(
                &mut registry,
                &online_players,
                &dbc,
                &config,
                who,
                ChannelRequest::Join {
                    name: "WorldDefense".to_owned(),
                    password: String::new(),
                },
            );
        }
        let _ = received(&mut speaker_rx);
        let _ = received(&mut listener_rx);
        let say = |rank: crate::honor::HonorRankInfo| ChannelRequest::Say {
            name: "WorldDefense".to_owned(),
            language: 7,
            message: "Incoming!".to_owned(),
            speaker_rank: rank,
        };

        // Act: an unranked speaker.
        handle_channel_request(
            &mut registry,
            &online_players,
            &dbc,
            &config,
            speaker,
            say(crate::honor::HonorRankInfo::default()),
        );

        // Assert: muted, and the line goes nowhere.
        assert_eq!(
            received(&mut speaker_rx),
            vec![(wire::opcodes::SMSG_CHANNEL_NOTIFY, channels::notify::MUTED)],
            "a speaker below rank 11 gets the muted notice"
        );
        assert!(
            received(&mut listener_rx).is_empty(),
            "and nobody hears the line"
        );

        // Act: a Knight-Champion (visual rank 11, internal 15).
        let champion = crate::honor::HonorRankInfo {
            rank: 15,
            visual_rank: 11,
            ..crate::honor::HonorRankInfo::default()
        };
        handle_channel_request(
            &mut registry,
            &online_players,
            &dbc,
            &config,
            speaker,
            say(champion),
        );

        // Assert: heard, carrying rank 15.
        let lines: Vec<Vec<u8>> = std::iter::from_fn(|| listener_rx.try_recv().ok())
            .filter_map(|out| match out {
                Outgoing::Packet { opcode, body } if opcode == wire::opcodes::SMSG_MESSAGECHAT => {
                    Some(body)
                }
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 1, "a rank-11 speaker is heard");
        assert_eq!(
            lines
                .first()
                .and_then(|body| rank_of_channel_line(body, "WorldDefense")),
            Some(15),
            "the line carries the speaker's internal honor rank"
        );
    }
}
