//! Client packet **body builders** — the outbound half of the message layer (the inbound parse +
//! the `ServerPacket` vocabulary stay in [`super`]; spell/attack builders live with their family
//! in [`super::spells`]). Framing/encryption is `world.rs`'s job; these produce plain body bytes.

use super::{CharCreateReq, MovementInfo};

/// `CMSG_AUTH_SESSION` body: build, server id, account name, client seed, proof, and an empty
/// zlib-wrapped addon block (`decompressed_size = 0` + zlib of no bytes — what the client sends and
/// vmangos accepts).
pub fn auth_session(
    build: u32,
    username: &str,
    client_seed: u32,
    client_proof: &[u8; 20],
) -> Vec<u8> {
    let mut body = Vec::with_capacity(40 + username.len());
    body.extend_from_slice(&build.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes()); // server_id
    body.extend_from_slice(username.as_bytes());
    body.push(0);
    body.extend_from_slice(&client_seed.to_le_bytes());
    body.extend_from_slice(client_proof);
    body.extend_from_slice(&0u32.to_le_bytes()); // addon decompressed_size
    let encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let empty_addon_zlib = encoder.finish().expect("zlib finish on empty input");
    body.extend_from_slice(&empty_addon_zlib);
    body
}

/// `CMSG_CHAR_CREATE` body: name (CString), then race/class/gender + the 5 appearance bytes
/// (skin/face/hair_style/hair_color/facial_hair) + `outfit_id`. Matches vmangos's read exactly
/// (`Packets/Character.cpp:4-19`): name + 9 bytes. `outfit_id` is always 0 — the server reads and
/// ignores it (`CharacterHandler.cpp:310`) and recomputes start gear (decision 0423).
pub fn char_create(req: &CharCreateReq) -> Vec<u8> {
    let mut body = Vec::with_capacity(req.name.len() + 10);
    body.extend_from_slice(req.name.as_bytes());
    body.push(0);
    // race, class, gender, skin, face, hair_style, hair_color, facial_hair, outfit_id(0).
    body.extend_from_slice(&[
        req.race,
        req.class,
        req.gender,
        req.skin,
        req.face,
        req.hair_style,
        req.hair_color,
        req.facial_hair,
        0,
    ]);
    body
}

/// `CMSG_MESSAGECHAT` body for every sendable `ChatMsg` type (VERIFIED vmangos
/// `WorldPackets::Chat::ChatMessage::ReadFromWorldPacket`, `Server/Packets/Chat.cpp:3-12`):
/// `recv_data >> type >> lang`, then `>> whisperTargetOrChannel` **only** for
/// `CHAT_MSG_WHISPER`/`CHAT_MSG_CHANNEL` (the target name or channel name rides *before* the
/// message, not after — vmangos's own union of the two), then `>> message`. `target` is `None` for
/// every other sendable type. The general form [`messagechat`]/[`messagechat_whisper`]/
/// [`messagechat_channel`] build on.
pub fn messagechat_kind(
    chat_type: u32,
    language: u32,
    target: Option<&str>,
    message: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(message.len() + target.map_or(0, str::len) + 10);
    body.extend_from_slice(&chat_type.to_le_bytes());
    body.extend_from_slice(&language.to_le_bytes());
    if let Some(target) = target {
        body.extend_from_slice(target.as_bytes());
        body.push(0);
    }
    body.extend_from_slice(message.as_bytes());
    body.push(0);
    body
}

/// `CMSG_MESSAGECHAT` body (chat type + language as `u32`, then the message) — the shape shared by
/// every type that carries no target/channel name (SAY, YELL, EMOTE, PARTY, RAID, GUILD, OFFICER,
/// RAID_LEADER, RAID_WARNING, BATTLEGROUND(+LEADER), AFK, DND). Thin wrapper over
/// [`messagechat_kind`] with `target: None`.
pub fn messagechat(chat_type: u32, language: u32, message: &str) -> Vec<u8> {
    messagechat_kind(chat_type, language, None, message)
}

/// `CMSG_MESSAGECHAT` body for `CHAT_MSG_WHISPER` (`0x6`): chat type + language, then the whisper
/// **target's player name**, then the message. Thin wrapper over [`messagechat_kind`].
pub fn messagechat_whisper(language: u32, target: &str, message: &str) -> Vec<u8> {
    messagechat_kind(super::CHAT_TYPE_WHISPER, language, Some(target), message)
}

/// `CMSG_MESSAGECHAT` body for `CHAT_MSG_CHANNEL` (`0xE`): chat type + language, then the
/// **channel name**, then the message — the same wire shape as [`messagechat_whisper`], vmangos's
/// `whisperTargetOrChannel` field doing double duty. Thin wrapper over [`messagechat_kind`].
pub fn messagechat_channel(language: u32, channel: &str, message: &str) -> Vec<u8> {
    messagechat_kind(super::CHAT_TYPE_CHANNEL, language, Some(channel), message)
}

/// Concatenate `strings` as back-to-back NUL-terminated C-strings — the shape shared by the whole
/// `CMSG_CHANNEL_*` family (VERIFIED vmangos `Server/Packets/Channel.cpp`, every `ReadFromWorldPacket`
/// there: a channel name alone, or a channel name + a second field — a password or a target player
/// name).
fn cstrings_body(strings: &[&str]) -> Vec<u8> {
    let mut body = Vec::with_capacity(strings.iter().map(|s| s.len() + 1).sum());
    for s in strings {
        body.extend_from_slice(s.as_bytes());
        body.push(0);
    }
    body
}

/// `CMSG_JOIN_CHANNEL` body (VERIFIED vmangos `WorldPackets::Channel::JoinChannel::
/// ReadFromWorldPacket`, `Server/Packets/Channel.cpp:3-7`): cstring channel name + cstring password
/// (empty string for none) — **no channel id** on the 1.12 wire (a TBC+ addition).
pub fn join_channel(name: &str, password: &str) -> Vec<u8> {
    cstrings_body(&[name, password])
}

/// `CMSG_LEAVE_CHANNEL` body: cstring channel name (VERIFIED vmangos
/// `WorldPackets::Channel::LeaveChannel::ReadFromWorldPacket`, `Channel.cpp:9-12`).
pub fn leave_channel(name: &str) -> Vec<u8> {
    cstrings_body(&[name])
}

/// `CMSG_CHANNEL_LIST` body — asks for the member roster (VERIFIED vmangos
/// `WorldPackets::Channel::ChannelList::ReadFromWorldPacket`, `Channel.cpp:14-17`): cstring channel
/// name. Answered by `SMSG_CHANNEL_LIST` ([`super::channel::read_channel_list`]).
pub fn channel_list(name: &str) -> Vec<u8> {
    cstrings_body(&[name])
}

/// `CMSG_CHANNEL_PASSWORD` body (VERIFIED vmangos `ChannelPassword::ReadFromWorldPacket`,
/// `Channel.cpp:19-23`): cstring channel name + cstring new password.
pub fn channel_password(name: &str, password: &str) -> Vec<u8> {
    cstrings_body(&[name, password])
}

/// `CMSG_CHANNEL_SET_OWNER` body (VERIFIED vmangos `ChannelSetOwner::ReadFromWorldPacket`,
/// `Channel.cpp:25-29`): cstring channel name + cstring new owner's player name.
pub fn channel_set_owner(name: &str, player: &str) -> Vec<u8> {
    cstrings_body(&[name, player])
}

/// `CMSG_CHANNEL_OWNER` body — asks who owns the channel (VERIFIED vmangos
/// `ChannelOwner::ReadFromWorldPacket`, `Channel.cpp:31-34`): cstring channel name only (the answer
/// rides `SMSG_CHANNEL_NOTIFY`'s [`super::channel::channel_notice::CHANNEL_OWNER`] notice).
pub fn channel_owner(name: &str) -> Vec<u8> {
    cstrings_body(&[name])
}

/// `CMSG_CHANNEL_MODERATOR` body (VERIFIED vmangos `ChannelModerator::ReadFromWorldPacket`,
/// `Channel.cpp:36-40`): cstring channel name + cstring target player name.
pub fn channel_moderator(name: &str, player: &str) -> Vec<u8> {
    cstrings_body(&[name, player])
}

/// `CMSG_CHANNEL_UNMODERATOR` body (VERIFIED vmangos `ChannelUnmoderator::ReadFromWorldPacket`,
/// `Channel.cpp:42-46`): cstring channel name + cstring target player name.
pub fn channel_unmoderator(name: &str, player: &str) -> Vec<u8> {
    cstrings_body(&[name, player])
}

/// `CMSG_CHANNEL_MUTE` body (VERIFIED vmangos `ChannelMute::ReadFromWorldPacket`,
/// `Channel.cpp:48-52`): cstring channel name + cstring target player name.
pub fn channel_mute(name: &str, player: &str) -> Vec<u8> {
    cstrings_body(&[name, player])
}

/// `CMSG_CHANNEL_UNMUTE` body (VERIFIED vmangos `ChannelUnmute::ReadFromWorldPacket`,
/// `Channel.cpp:54-58`): cstring channel name + cstring target player name.
pub fn channel_unmute(name: &str, player: &str) -> Vec<u8> {
    cstrings_body(&[name, player])
}

/// `CMSG_CHANNEL_INVITE` body (VERIFIED vmangos `ChannelInvite::ReadFromWorldPacket`,
/// `Channel.cpp:60-64`): cstring channel name + cstring invitee player name.
pub fn channel_invite(name: &str, player: &str) -> Vec<u8> {
    cstrings_body(&[name, player])
}

/// `CMSG_CHANNEL_KICK` body (VERIFIED vmangos `ChannelKick::ReadFromWorldPacket`,
/// `Channel.cpp:66-70`): cstring channel name + cstring target player name.
pub fn channel_kick(name: &str, player: &str) -> Vec<u8> {
    cstrings_body(&[name, player])
}

/// `CMSG_CHANNEL_BAN` body (VERIFIED vmangos `ChannelBan::ReadFromWorldPacket`,
/// `Channel.cpp:72-76`): cstring channel name + cstring target player name.
pub fn channel_ban(name: &str, player: &str) -> Vec<u8> {
    cstrings_body(&[name, player])
}

/// `CMSG_CHANNEL_UNBAN` body (VERIFIED vmangos `ChannelUnban::ReadFromWorldPacket`,
/// `Channel.cpp:78-82`): cstring channel name + cstring target player name.
pub fn channel_unban(name: &str, player: &str) -> Vec<u8> {
    cstrings_body(&[name, player])
}

/// `CMSG_CHANNEL_ANNOUNCEMENTS` body — toggles the channel's join/leave announcements (VERIFIED
/// vmangos `ChannelAnnouncements::ReadFromWorldPacket`, `Channel.cpp:84-87`): cstring channel name
/// only.
pub fn channel_announcements(name: &str) -> Vec<u8> {
    cstrings_body(&[name])
}

/// `CMSG_CHANNEL_MODERATE` body — toggles channel moderation (VERIFIED vmangos
/// `ChannelModerate::ReadFromWorldPacket`, `Channel.cpp:89-92`): cstring channel name only.
pub fn channel_moderate(name: &str) -> Vec<u8> {
    cstrings_body(&[name])
}

/// `CMSG_PLAYED_TIME` body — empty (VERIFIED vmangos: the handler takes a `NullClientPacket`,
/// `Handlers/MiscHandler.cpp:935`). The `/played` request.
pub fn played_time() -> Vec<u8> {
    Vec::new()
}

/// `CMSG_QUERY_TIME` body — empty (VERIFIED vmangos: `HandleQueryTimeOpcode` takes a
/// `NullClientPacket`, `Handlers/QueryHandler.cpp:107`). Asks for the server's wall clock; the
/// answer is `SMSG_QUERY_TIME_RESPONSE`, one `u32` of unix-epoch seconds. Decision 1150 — a timed
/// quest's deadline is an absolute stamp in *that* epoch, so the countdown is only as right as our
/// sample of the server's clock.
pub fn query_time() -> Vec<u8> {
    Vec::new()
}

/// `MSG_RANDOM_ROLL` client→server request body (VERIFIED vmangos
/// `WorldPackets::Group::RandomRoll::ReadFromWorldPacket`, `Server/Packets/Group.cpp:39-43`): `u32
/// minimum + u32 maximum`. The server validates `minimum <= maximum <= 10000` and broadcasts the
/// roll (layout in [`super::chat::read_random_roll`]); an out-of-range request is silently dropped.
pub fn random_roll(min: u32, max: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&min.to_le_bytes());
    body.extend_from_slice(&max.to_le_bytes());
    body
}

/// `CMSG_TEXT_EMOTE` body: `u32 textEmote (EmotesText.dbc id), u32 emoteNum, u64 target guid`
/// (0 = no target) — VERIFIED vmangos `TextEmote::ReadFromWorldPacket` (`Misc.cpp:60-65`), three
/// fields. `emoteNum` is only relayed to observers inside `SMSG_TEXT_EMOTE` (the emote-text
/// variation index; we send 0 = the first variation). The 12-byte two-field body this originally
/// sent made the server's guid read run off the packet's end — the emote was silently discarded,
/// on every send, which read as "/wave does nothing" (director-caught against the ref client).
/// The server echoes `SMSG_TEXT_EMOTE` to everyone in range **including us**, so our own emote
/// sound/anim plays through the same receive path as everyone else's.
pub fn text_emote(text_id: u32, target: u64) -> Vec<u8> {
    let mut b = Vec::with_capacity(16);
    b.extend_from_slice(&text_id.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes()); // emoteNum: text-variation 0
    b.extend_from_slice(&target.to_le_bytes());
    b
}

pub fn full_guid(guid: u64) -> Vec<u8> {
    guid.to_le_bytes().to_vec()
}

/// Body of a `CMSG_CREATURE_QUERY`: the template `entry` + the asking guid (VERIFIED vmangos
/// `QueryCreature::ReadFromWorldPacket` — `entry` then a full 8-byte guid).
pub fn creature_query(entry: u32, guid: u64) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&entry.to_le_bytes());
    body.extend_from_slice(&guid.to_le_bytes());
    body
}

/// Body of a `CMSG_PET_NAME_QUERY`: the pet's **number** then its full guid (VERIFIED vmangos
/// `QueryPetName::ReadFromWorldPacket`, `Server/Packets/Pet.cpp:3-7`). Both values come out of the
/// pet's own guid (`shared::ObjectGuid::counter`); the server answers only when the number agrees with
/// the live pet's `CharmInfo` (`PetHandler.cpp:190-192`), and stays silent otherwise.
pub fn pet_name_query(pet_number: u32, guid: u64) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&pet_number.to_le_bytes());
    body.extend_from_slice(&guid.to_le_bytes());
    body
}

/// Body of a movement message (`MSG_MOVE_*`) — a `MovementInfo`.
pub fn movement(info: &MovementInfo) -> Vec<u8> {
    let mut body = Vec::with_capacity(28);
    info.write(&mut body);
    body
}

/// Body of `CMSG_MOVE_SPLINE_DONE` (client): the `MovementInfo` at the ride's endpoint, the
/// `spline_id` being acknowledged (matched against the server's newest spline for our mover), and a
/// trailing float the server reads-and-discards (`MoveSplineDone::ReadFromWorldPacket` does an
/// unconditional `read_skip<float>()`, so the four bytes MUST be present or the server's parse
/// under-runs). The real client writes its **completion fraction** `clamp(elapsed/duration, 0, 1)`
/// there (byte-verified — `0x600b10`, decision 0496 §claim-6); we only ever send at ride
/// completion, so the faithful value is `1.0`. Emitted once when a server spline that drove our own
/// player (Charge/knockback/taxi) finishes; the server then relocates us and re-broadcasts a
/// stop/heartbeat to observers.
pub fn move_spline_done(info: &MovementInfo, spline_id: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(36);
    info.write(&mut body);
    body.extend_from_slice(&spline_id.to_le_bytes());
    body.extend_from_slice(&1.0f32.to_le_bytes()); // completion fraction (server-skipped)
    body
}

/// Body of `MSG_MOVE_TELEPORT_ACK` (client): a **full** 8-byte GUID (not packed — vmangos requires
/// it for this opcode), the movement counter, and the client time.
pub fn teleport_ack(guid: u64, counter: u32, time_ms: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&guid.to_le_bytes());
    body.extend_from_slice(&counter.to_le_bytes());
    body.extend_from_slice(&time_ms.to_le_bytes());
    body
}

/// Body of a `CMSG_FORCE_*_SPEED_CHANGE_ACK` (all six kinds share it): a **full** 8-byte guid (the
/// mover the SMSG named — vmangos `MoveSpeedAck::ReadFromWorldPacket` extracts a plain `ObjectGuid`,
/// which reads a raw `uint64`, `ObjectGuid.cpp:180` — NOT packed, unlike the SMSG's guid), the
/// echoed movement counter, our live `MovementInfo`, and the echoed new speed. The server accepts
/// only an exact counter match and a speed within ±0.01 of what it sent
/// (`Unit::FindPendingMovementSpeedChange`), then relocates us to the carried pose — so the info
/// must be the mover's honest live state, same as any `MSG_MOVE_*`.
pub fn force_speed_ack(guid: u64, counter: u32, info: &MovementInfo, speed: f32) -> Vec<u8> {
    let mut body = Vec::with_capacity(44);
    body.extend_from_slice(&guid.to_le_bytes());
    body.extend_from_slice(&counter.to_le_bytes());
    info.write(&mut body);
    body.extend_from_slice(&speed.to_le_bytes());
    body
}

/// Body of `CMSG_PING` (the ~30 s keepalive): `{u32 sequence, u32 lastRtt}` — VERIFIED twice, wow-re
/// net W1 (`SendPing 0x537e10`: seq = ++counter, then the last measured round-trip ms) and vmangos
/// `WorldSocket::_HandlePing` (`recvPacket >> ping >> latency`). The server echoes `sequence` back
/// as `SMSG_PONG` and stores `lastRtt` as the session's reported latency.
pub fn ping(sequence: u32, last_rtt_ms: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&sequence.to_le_bytes());
    body.extend_from_slice(&last_rtt_ms.to_le_bytes());
    body
}

/// Body of a **movement-mode ack** — the whole ack'd family (root / water-walk / feather-fall /
/// hover; decisions 0308, 0866): a **full** `u64` guid, the echoed `u32` movement counter, our
/// current `MovementInfo`, and — for every mode *except root* — a trailing `u32 apply` (VERIFIED
/// vmangos `Server/Packets/Movement.cpp:38-59`: `MoveFlagChangeAck` reads the apply dword,
/// `MoveRootAck` does not; [`MoveMode::ack_carries_apply`](super::MoveMode::ack_carries_apply) is
/// that rule). The counter MUST be the one the server sent — a zero/greater counter trips its cheat
/// log (`HandleMoveRootAck`).
///
/// **`info.flags` must carry the applied mode bit.** vmangos hard-requires it for root
/// (`HandleMoveRootAck:715` KICKS an apply-ack whose `MovementInfo` lacks `MOVEFLAG_ROOT`) and takes
/// the word as the mover's new flags for the rest — so an ack that drops the bit un-grants the very
/// mode it is accepting.
pub fn move_flag_ack(guid: u64, counter: u32, info: &MovementInfo, apply: Option<bool>) -> Vec<u8> {
    let mut body = Vec::with_capacity(48);
    body.extend_from_slice(&guid.to_le_bytes());
    body.extend_from_slice(&counter.to_le_bytes());
    info.write(&mut body);
    if let Some(apply) = apply {
        body.extend_from_slice(&u32::from(apply).to_le_bytes());
    }
    body
}

// -- the e2e client half ---------------------------------------------------------------------
//
// Every builder below is the body a 1.12 client puts on the wire for one opcode, read off the
// reference's own `recv_data >>` sequence in the handler named on each. They exist so the e2e
// suites can drive a client without `wow_world_messages`; nothing on the server path calls them.
//
// The shapes repeat, so the two commonest have shared helpers: an EMPTY body (a handler whose
// `WorldPacket&` parameter is commented out) and a bare FULL eight-byte `ObjectGuid` (never
// `ReadPackedGuid` — that distinction is per-packet and never inferable from a neighbour).

/// A body with nothing in it — the shape of every handler whose `WorldPacket&` is commented out.
#[must_use]
fn empty() -> Vec<u8> {
    Vec::new()
}

/// A body that is one FULL eight-byte guid, the shape of `recv_data >> guid` on an `ObjectGuid`.
#[must_use]
fn one_guid(guid: u64) -> Vec<u8> {
    guid.to_le_bytes().to_vec()
}

/// `CMSG_CHAR_ENUM` — no body. upstream: `HandleCharEnumOpcode` (`WorldPacket& /*recv_data*/`).
#[must_use]
pub fn char_enum() -> Vec<u8> {
    empty()
}

/// `CMSG_CHAR_DELETE` — the character's full guid.
/// upstream: `HandleCharDeleteOpcode` — `recv_data >> guid`.
#[must_use]
pub fn char_delete(character: u64) -> Vec<u8> {
    one_guid(character)
}

/// `CMSG_PLAYER_LOGIN` — the character's full guid.
/// upstream: `HandlePlayerLoginOpcode` — `recv_data >> playerGuid`.
#[must_use]
pub fn player_login(character: u64) -> Vec<u8> {
    one_guid(character)
}

/// `CMSG_LOGOUT_REQUEST` — no body.
/// upstream: `HandleLogoutRequestOpcode` (`WorldPacket& /*recv_data*/`).
#[must_use]
pub fn logout_request() -> Vec<u8> {
    empty()
}

/// `CMSG_NAME_QUERY` — the queried player's full guid.
/// upstream: `HandleNameQueryOpcode` — `recv_data >> guid`.
#[must_use]
pub fn name_query(who: u64) -> Vec<u8> {
    one_guid(who)
}

/// `CMSG_SET_SELECTION` — the newly selected unit's full guid (`0` clears).
/// upstream: `HandleSetSelectionOpcode` — `recv_data >> guid`.
#[must_use]
pub fn set_selection(target: u64) -> Vec<u8> {
    one_guid(target)
}

/// `CMSG_ZONEUPDATE` — the zone the client just entered.
/// upstream: `HandleZoneUpdateOpcode` — `uint32 newZone; recv_data >> newZone`.
#[must_use]
pub fn zone_update(zone: u32) -> Vec<u8> {
    zone.to_le_bytes().to_vec()
}

/// `CMSG_ATTACKSWING` — the unit to start swinging at.
/// upstream: `HandleAttackSwingOpcode` — `recv_data >> guid`.
#[must_use]
pub fn attack_swing(victim: u64) -> Vec<u8> {
    one_guid(victim)
}

/// `CMSG_ATTACKSTOP` — no body.
/// upstream: `HandleAttackStopOpcode` (`WorldPacket& /*recv_data*/`).
#[must_use]
pub fn attack_stop() -> Vec<u8> {
    empty()
}

/// `CMSG_CANCEL_AUTO_REPEAT_SPELL` — no body.
/// upstream: `HandleCancelAutoRepeatSpellOpcode` (`WorldPacket& /*recvPacket*/`).
#[must_use]
pub fn cancel_auto_repeat_spell() -> Vec<u8> {
    empty()
}

/// `MSG_MOVE_WORLDPORT_ACK` — no body.
/// upstream: `HandleMoveWorldportAckOpcode` (`WorldPacket& /*recv_data*/`).
#[must_use]
pub fn move_worldport_ack() -> Vec<u8> {
    empty()
}

/// `CMSG_GROUP_INVITE` — the invited player's name as a CString.
/// upstream: `HandleGroupInviteOpcode` — `std::string membername; recv_data >> membername`.
#[must_use]
pub fn group_invite(member: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(member.len() + 1);
    body.extend_from_slice(member.as_bytes());
    body.push(0);
    body
}

/// `CMSG_GROUP_ACCEPT` — no body.
/// upstream: `HandleGroupAcceptOpcode` (`WorldPacket& /*recv_data*/`).
#[must_use]
pub fn group_accept() -> Vec<u8> {
    empty()
}

/// `CMSG_GROUP_DISBAND` — no body.
/// upstream: `HandleGroupDisbandOpcode` (`WorldPacket& /*recv_data*/`).
#[must_use]
pub fn group_disband() -> Vec<u8> {
    empty()
}

/// `CMSG_GROUP_SET_LEADER` — the new leader's full guid.
/// upstream: `HandleGroupSetLeaderOpcode` — `recv_data >> guid`.
#[must_use]
pub fn group_set_leader(leader: u64) -> Vec<u8> {
    one_guid(leader)
}

/// `CMSG_GUILD_DECLINE` — no body.
/// upstream: `HandleGuildDeclineOpcode` (`WorldPacket& /*recvPacket*/`).
#[must_use]
pub fn guild_decline() -> Vec<u8> {
    empty()
}

/// `CMSG_GOSSIP_HELLO` — the questgiver/vendor's full guid.
/// upstream: `HandleGossipHelloOpcode` — `recv_data >> guid`.
#[must_use]
pub fn gossip_hello(npc: u64) -> Vec<u8> {
    one_guid(npc)
}

/// `CMSG_GOSSIP_SELECT_OPTION` — the npc, the row the client clicked, and (only for a coded
/// option) the typed text.
///
/// The trailing string is CONDITIONAL, and the condition is SERVER-side: the reference reads it
/// only `if (GossipOptionCoded(gossipListId))` — it asks its own menu whether that row was built
/// coded, not the packet. So an ordinary option sends nothing after the row id, and a coded one
/// must send the string or the server reads past the end.
/// upstream: `HandleGossipSelectOptionOpcode` (:351-365) — `recv_data >> guid >> gossipListId`,
/// then `recv_data >> code` inside the coded check.
#[must_use]
pub fn gossip_select_option(npc: u64, gossip_list_id: u32, code: Option<&str>) -> Vec<u8> {
    let mut body = Vec::with_capacity(12 + code.map_or(0, |text| text.len() + 1));
    body.extend_from_slice(&npc.to_le_bytes());
    body.extend_from_slice(&gossip_list_id.to_le_bytes());
    if let Some(code) = code {
        body.extend_from_slice(code.as_bytes());
        body.push(0);
    }
    body
}

/// `CMSG_NPC_TEXT_QUERY` — the text id FIRST, then the npc's guid.
///
/// The order is the reference's and it is the opposite of every neighbouring query: `recv_data >>
/// textID` precedes `recv_data >> guid`.
/// upstream: `HandleNpcTextQueryOpcode`.
#[must_use]
pub fn npc_text_query(text_id: u32, npc: u64) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&text_id.to_le_bytes());
    body.extend_from_slice(&npc.to_le_bytes());
    body
}

/// `CMSG_QUESTGIVER_HELLO` — the questgiver's full guid.
/// upstream: `HandleQuestgiverHelloOpcode` — `recv_data >> guid`.
#[must_use]
pub fn questgiver_hello(npc: u64) -> Vec<u8> {
    one_guid(npc)
}

/// `CMSG_QUESTGIVER_STATUS_QUERY` — the questgiver's full guid.
/// upstream: `HandleQuestgiverStatusQueryOpcode` — `recv_data >> guid`.
#[must_use]
pub fn questgiver_status_query(npc: u64) -> Vec<u8> {
    one_guid(npc)
}

/// `CMSG_QUESTGIVER_ACCEPT_QUEST` — the questgiver and the quest.
/// upstream: `HandleQuestgiverAcceptQuestOpcode` — `recv_data >> guid >> quest`.
#[must_use]
pub fn questgiver_accept_quest(npc: u64, quest: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&npc.to_le_bytes());
    body.extend_from_slice(&quest.to_le_bytes());
    body
}

/// `CMSG_QUESTGIVER_COMPLETE_QUEST` — the questgiver and the quest.
/// upstream: `HandleQuestgiverCompleteQuest` — `recv_data >> guid >> quest`.
#[must_use]
pub fn questgiver_complete_quest(npc: u64, quest: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&npc.to_le_bytes());
    body.extend_from_slice(&quest.to_le_bytes());
    body
}

/// `CMSG_QUESTGIVER_CHOOSE_REWARD` — the questgiver, the quest, and the reward index chosen.
/// upstream: `HandleQuestgiverChooseRewardOpcode` — `uint32 quest, reward; recv_data >> guid >>
/// quest >> reward`.
#[must_use]
pub fn questgiver_choose_reward(npc: u64, quest: u32, reward: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&npc.to_le_bytes());
    body.extend_from_slice(&quest.to_le_bytes());
    body.extend_from_slice(&reward.to_le_bytes());
    body
}

/// `CMSG_PUSHQUESTTOPARTY` — the quest to share.
/// upstream: `HandlePushQuestToParty` — `uint32 questId; recvPacket >> questId`.
#[must_use]
pub fn push_quest_to_party(quest: u32) -> Vec<u8> {
    quest.to_le_bytes().to_vec()
}

/// `CMSG_LIST_INVENTORY` — the vendor's full guid.
/// upstream: `HandleListInventoryOpcode` — `recv_data >> guid`.
#[must_use]
pub fn list_inventory(vendor: u64) -> Vec<u8> {
    one_guid(vendor)
}

/// `CMSG_SELL_ITEM` — the vendor, the item, and how many (`0` means the whole stack).
/// upstream: `HandleSellItemOpcode` — `recv_data >> vendorGuid; >> itemGuid; uint8 _count;
/// >> _count`.
#[must_use]
pub fn sell_item(vendor: u64, item: u64, count: u8) -> Vec<u8> {
    let mut body = Vec::with_capacity(17);
    body.extend_from_slice(&vendor.to_le_bytes());
    body.extend_from_slice(&item.to_le_bytes());
    body.push(count);
    body
}

/// `CMSG_BUYBACK_ITEM` — the vendor and the buyback window slot.
/// upstream: `HandleBuybackItem` — `recv_data >> vendorGuid >> slot` with `uint32 slot`.
#[must_use]
pub fn buyback_item(vendor: u64, slot: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&vendor.to_le_bytes());
    body.extend_from_slice(&slot.to_le_bytes());
    body
}

/// `CMSG_BANKER_ACTIVATE` — the banker's full guid.
/// upstream: `HandleBankerActivateOpcode` — `recv_data >> guid`.
#[must_use]
pub fn banker_activate(banker: u64) -> Vec<u8> {
    one_guid(banker)
}

/// `CMSG_BUY_BANK_SLOT` — the banker's full guid. The slot itself is NOT on the wire: the server
/// derives it from `GetBankBagSlotCount() + 1`.
/// upstream: `HandleBuyBankSlotOpcode` — `ObjectGuid guid; recvPacket >> guid`.
#[must_use]
pub fn buy_bank_slot(banker: u64) -> Vec<u8> {
    one_guid(banker)
}

/// `CMSG_AUTOBANK_ITEM` — the source `(bag, slot)` pair, both bytes.
/// upstream: `HandleAutoBankItemOpcode` — `uint8 srcbag, srcslot; recvPacket >> srcbag >> srcslot`.
#[must_use]
pub fn autobank_item(src_bag: u8, src_slot: u8) -> Vec<u8> {
    vec![src_bag, src_slot]
}

/// `CMSG_AUTOSTORE_BANK_ITEM` — the source `(bag, slot)` pair, both bytes.
/// upstream: `HandleAutoStoreBankItemOpcode` — `uint8 srcbag, srcslot; recvPacket >> srcbag >>
/// srcslot`.
#[must_use]
pub fn autostore_bank_item(src_bag: u8, src_slot: u8) -> Vec<u8> {
    vec![src_bag, src_slot]
}

/// `CMSG_AUTOEQUIP_ITEM` — the source `(bag, slot)` pair, both bytes.
/// upstream: `HandleAutoEquipItemOpcode` — `uint8 srcbag, srcslot; recv_data >> srcbag >> srcslot`.
#[must_use]
pub fn autoequip_item(src_bag: u8, src_slot: u8) -> Vec<u8> {
    vec![src_bag, src_slot]
}

/// `CMSG_SPLIT_ITEM` — source `(bag, slot)`, destination `(bag, slot)`, and the count to move.
/// All five are BYTES.
/// upstream: `HandleSplitItemOpcode` — `uint8 srcbag, srcslot, dstbag, dstslot, count; recv_data
/// >> srcbag >> srcslot >> dstbag >> dstslot >> count`.
#[must_use]
pub fn split_item(src_bag: u8, src_slot: u8, dst_bag: u8, dst_slot: u8, count: u8) -> Vec<u8> {
    vec![src_bag, src_slot, dst_bag, dst_slot, count]
}

/// `CMSG_SET_AMMO` — the ammo item's ENTRY (`0` unloads).
/// upstream: `HandleSetAmmoOpcode` — `uint32 item; recv_data >> item`.
#[must_use]
pub fn set_ammo(item_entry: u32) -> Vec<u8> {
    item_entry.to_le_bytes().to_vec()
}

/// `CMSG_GAMEOBJ_USE` — the object's full guid.
/// upstream: `HandleGameObjectUseOpcode` — `recv_data >> guid`.
#[must_use]
pub fn gameobject_use(object: u64) -> Vec<u8> {
    one_guid(object)
}

/// `CMSG_TRAINER_LIST` — the trainer's full guid.
/// upstream: `HandleTrainerListOpcode` — `recv_data >> guid`.
#[must_use]
pub fn trainer_list(trainer: u64) -> Vec<u8> {
    one_guid(trainer)
}

/// `CMSG_TRAINER_BUY_SPELL` — the trainer and the spell being bought.
/// upstream: `HandleTrainerBuySpellOpcode` — `recv_data >> guid >> spellId`.
#[must_use]
pub fn trainer_buy_spell(trainer: u64, spell: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&trainer.to_le_bytes());
    body.extend_from_slice(&spell.to_le_bytes());
    body
}

/// `CMSG_LEARN_TALENT` — the talent and the rank being requested. Both `u32`.
/// upstream: `HandleLearnTalentOpcode` — `uint32 talent_id, requested_rank; recv_data >>
/// talent_id >> requested_rank`.
#[must_use]
pub fn learn_talent(talent: u32, requested_rank: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&talent.to_le_bytes());
    body.extend_from_slice(&requested_rank.to_le_bytes());
    body
}

/// `TARGET_FLAG_SELF` — the cast-targets mask for a spell aimed at the caster, whose whole
/// `SpellCastTargets` block is the mask alone (the reference `return`s straight after reading it).
/// upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::read` (:241).
pub const TARGET_FLAG_SELF: u16 = 0x0000;
/// `TARGET_FLAG_UNIT` — a unit target follows, as a PACKED guid.
/// upstream: classic/src/game/Spells/SpellDefines.h `SpellCastTargetFlags`.
pub const TARGET_FLAG_UNIT: u16 = 0x0002;

/// `CMSG_CAST_SPELL` — the spell id, then a `SpellCastTargets` block.
///
/// `SpellCastTargets::read` opens with a `uint16` mask and then reads only what the mask promises,
/// so the two shapes this covers are the whole of what a test client needs: `TARGET_FLAG_SELF`
/// (mask alone — the reference returns immediately) and `TARGET_FLAG_UNIT` (mask + one PACKED
/// guid; packed, not the eight-byte form the query opcodes use).
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `HandleCastSpellOpcode` — `uint32 spellId;
/// recvPacket >> spellId` then `targets.read`; classic/src/game/Spells/Spell.cpp
/// `SpellCastTargets::read` (:239-277).
#[must_use]
pub fn cast_spell(spell: u32, unit_target: Option<u64>) -> Vec<u8> {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&spell.to_le_bytes());
    match unit_target {
        Some(target) => {
            body.extend_from_slice(&TARGET_FLAG_UNIT.to_le_bytes());
            crate::write_packed_guid(target, &mut body);
        }
        None => body.extend_from_slice(&TARGET_FLAG_SELF.to_le_bytes()),
    }
    body
}

/// `TARGET_FLAG_DEST_LOCATION` — three floats, the clicked ground point.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellCastTargetFlags`.
pub const TARGET_FLAG_DEST_LOCATION: u16 = 0x0040;

/// `CMSG_CAST_SPELL` for a ground-targeted spell (Blizzard, Flamestrike, Rain of Fire): the spell
/// id, then a `SpellCastTargets` block whose mask is exactly `TARGET_FLAG_DEST_LOCATION` and whose
/// only field is the destination's three floats.
///
/// upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::read` (:259-264 —
/// `if (m_targetMask & TARGET_FLAG_DEST_LOCATION) data >> m_destPos.x >> m_destPos.y >>
/// m_destPos.z;`).
#[must_use]
pub fn cast_spell_at_dest(spell: u32, dest: (f32, f32, f32)) -> Vec<u8> {
    let mut body = Vec::with_capacity(20);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&TARGET_FLAG_DEST_LOCATION.to_le_bytes());
    for coord in [dest.0, dest.1, dest.2] {
        body.extend_from_slice(&coord.to_le_bytes());
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::Vector3d;

    /// `CMSG_MOVE_SPLINE_DONE` body, byte-exact: a `MovementInfo` (here with no swim/jump tail),
    /// then the acked `splineId`, then the trailing float the server `read_skip`s. The order and the
    /// mandatory-but-ignored trailing four bytes are what vmangos `MoveSplineDone::ReadFromWorldPacket`
    /// requires (`>> movementInfo; >> splineId; read_skip<float>()`); omitting the float under-runs
    /// its parse. A new wire body never lands without a golden (method).
    #[test]
    fn move_spline_done_body_golden() {
        let info = MovementInfo {
            flags: 0, // no SWIMMING / JUMPING ⇒ no conditional MovementInfo tails
            timestamp: 0x1122_3344,
            position: Vector3d {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            },
            orientation: 0.5,
            transport: None,
            pitch: 0.0,
            fall_time: 0x5566_7788,
            jump: None,
            spline_elevation: 0.0,
        };
        let body = move_spline_done(&info, 0xAABB_CCDD);
        #[rustfmt::skip]
        let want: &[u8] = &[
            0x00, 0x00, 0x00, 0x00, // flags
            0x44, 0x33, 0x22, 0x11, // timestamp
            0x00, 0x00, 0x80, 0x3F, // pos.x = 1.0
            0x00, 0x00, 0x00, 0x40, // pos.y = 2.0
            0x00, 0x00, 0x40, 0x40, // pos.z = 3.0
            0x00, 0x00, 0x00, 0x3F, // orientation = 0.5
            0x88, 0x77, 0x66, 0x55, // fall_time
            0xDD, 0xCC, 0xBB, 0xAA, // splineId
            0x00, 0x00, 0x80, 0x3F, // completion fraction 1.0 (server-skipped)
        ];
        assert_eq!(body, want, "CMSG_MOVE_SPLINE_DONE body");
        // The leading bytes are exactly a MovementInfo (the shape the server reads first).
        let mi = movement(&info);
        assert_eq!(
            &body[..mi.len()],
            &mi[..],
            "MovementInfo comes first, verbatim"
        );
        assert_eq!(
            body.len(),
            mi.len() + 8,
            "…then splineId + the skipped float"
        );
    }
}

#[cfg(test)]
mod e2e_client_tests {
    use super::*;

    /// Every handler whose `WorldPacket&` parameter is commented out reads NOTHING, so its body is
    /// empty — not a zero byte, not a padding word. A byte here would leave the server's next read
    /// misaligned on a frame it never inspects, which is silent.
    ///
    /// upstream: the `(WorldPacket& /*recv_data*/)` signatures named on each builder.
    #[test]
    fn the_bodyless_opcodes_are_actually_empty() {
        for (name, body) in [
            ("CMSG_CHAR_ENUM", char_enum()),
            ("CMSG_LOGOUT_REQUEST", logout_request()),
            ("CMSG_ATTACKSTOP", attack_stop()),
            ("CMSG_CANCEL_AUTO_REPEAT_SPELL", cancel_auto_repeat_spell()),
            ("MSG_MOVE_WORLDPORT_ACK", move_worldport_ack()),
            ("CMSG_GROUP_ACCEPT", group_accept()),
            ("CMSG_GROUP_DISBAND", group_disband()),
            ("CMSG_GUILD_DECLINE", guild_decline()),
        ] {
            assert!(body.is_empty(), "{name} carries no body");
        }
    }

    /// The single-guid opcodes send the FULL eight bytes, little-endian — never `ReadPackedGuid`.
    /// The expected bytes are written out rather than produced by `to_le_bytes`, so a packed-guid
    /// slip (which would be 3 bytes here, not 8) fails.
    ///
    /// upstream: each `recv_data >> guid` on an `ObjectGuid` named on the builders.
    #[test]
    fn the_single_guid_opcodes_send_eight_raw_bytes() {
        const GUID: u64 = 0x0123_4567_89AB_CDEF;
        const WANT: [u8; 8] = [0xEF, 0xCD, 0xAB, 0x89, 0x67, 0x45, 0x23, 0x01];
        for (name, body) in [
            ("CMSG_CHAR_DELETE", char_delete(GUID)),
            ("CMSG_PLAYER_LOGIN", player_login(GUID)),
            ("CMSG_NAME_QUERY", name_query(GUID)),
            ("CMSG_SET_SELECTION", set_selection(GUID)),
            ("CMSG_ATTACKSWING", attack_swing(GUID)),
            ("CMSG_GROUP_SET_LEADER", group_set_leader(GUID)),
            ("CMSG_GOSSIP_HELLO", gossip_hello(GUID)),
            ("CMSG_QUESTGIVER_HELLO", questgiver_hello(GUID)),
            (
                "CMSG_QUESTGIVER_STATUS_QUERY",
                questgiver_status_query(GUID),
            ),
            ("CMSG_LIST_INVENTORY", list_inventory(GUID)),
            ("CMSG_BANKER_ACTIVATE", banker_activate(GUID)),
            ("CMSG_BUY_BANK_SLOT", buy_bank_slot(GUID)),
            ("CMSG_GAMEOBJ_USE", gameobject_use(GUID)),
            ("CMSG_TRAINER_LIST", trainer_list(GUID)),
        ] {
            assert_eq!(body, WANT, "{name} is one full eight-byte guid");
        }
    }

    /// The `(bag, slot)` pairs are two BYTES, not two dwords — `uint8 srcbag, srcslot`.
    #[test]
    fn the_bag_slot_pairs_are_bytes() {
        assert_eq!(autobank_item(0xFF, 23), vec![0xFF, 23]);
        assert_eq!(autostore_bank_item(0xFF, 39), vec![0xFF, 39]);
        assert_eq!(autoequip_item(0xFF, 23), vec![0xFF, 23]);
        assert_eq!(
            split_item(0xFF, 23, 0xFF, 24, 5),
            vec![0xFF, 23, 0xFF, 24, 5],
            "src bag/slot, dst bag/slot, count — five bytes"
        );
    }

    /// `CMSG_NPC_TEXT_QUERY` puts the TEXT ID first and the guid second, which is the opposite of
    /// every other query opcode. Getting it the usual way round would send the guid's low dword as
    /// the text id.
    ///
    /// upstream: `HandleNpcTextQueryOpcode` — `recv_data >> textID` then `recv_data >> guid`.
    #[test]
    fn npc_text_query_puts_the_text_id_first() {
        assert_eq!(
            npc_text_query(0x0000_1234, 0x0000_0000_0000_0042),
            vec![0x34, 0x12, 0, 0, 0x42, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    /// The guid-then-dword pairs, and the three-field quest reward.
    #[test]
    fn the_guid_plus_dword_opcodes() {
        const NPC: u64 = 0x42;
        let guid = [0x42, 0, 0, 0, 0, 0, 0, 0];
        let mut want = guid.to_vec();
        want.extend_from_slice(&[0x0B, 0x00, 0x00, 0x00]); // quest 11
        assert_eq!(questgiver_accept_quest(NPC, 11), want);
        assert_eq!(questgiver_complete_quest(NPC, 11), want);
        assert_eq!(trainer_buy_spell(NPC, 11), want);

        let mut with_reward = want.clone();
        with_reward.extend_from_slice(&[0x02, 0x00, 0x00, 0x00]); // reward index 2
        assert_eq!(questgiver_choose_reward(NPC, 11, 2), with_reward);

        let mut buyback = guid.to_vec();
        buyback.extend_from_slice(&[0x03, 0x00, 0x00, 0x00]); // buyback slot 3, a u32
        assert_eq!(buyback_item(NPC, 3), buyback);
    }

    /// `CMSG_SELL_ITEM` is guid, guid, then a single COUNT BYTE — 17 bytes, not 20.
    /// upstream: `HandleSellItemOpcode` — `uint8 _count`.
    #[test]
    fn sell_item_ends_in_a_count_byte() {
        let body = sell_item(0x42, 0x99, 1);
        assert_eq!(body.len(), 8 + 8 + 1);
        assert_eq!(
            body,
            vec![0x42, 0, 0, 0, 0, 0, 0, 0, 0x99, 0, 0, 0, 0, 0, 0, 0, 1]
        );
    }

    /// The bare-dword opcodes.
    #[test]
    fn the_single_dword_opcodes() {
        assert_eq!(zone_update(0x0E), vec![0x0E, 0, 0, 0]);
        assert_eq!(push_quest_to_party(0x0B), vec![0x0B, 0, 0, 0]);
        assert_eq!(set_ammo(2512), vec![0xD0, 0x09, 0, 0]);
        assert_eq!(learn_talent(1, 0), vec![1, 0, 0, 0, 0, 0, 0, 0]);
    }

    /// `CMSG_GROUP_INVITE` is a CString — name bytes then a terminator.
    #[test]
    fn group_invite_is_a_terminated_name() {
        assert_eq!(group_invite("Thrall"), b"Thrall\0".to_vec());
    }

    /// `CMSG_GOSSIP_SELECT_OPTION`'s trailing string rides ONLY for a coded row, because the
    /// reference gates the read on its own menu (`GossipOptionCoded`), not on the packet's length.
    /// Sending it for an uncoded row leaves bytes the server never reads; omitting it for a coded
    /// one makes the server read past the end.
    #[test]
    fn gossip_select_option_sends_the_code_only_when_asked() {
        assert_eq!(
            gossip_select_option(0x42, 3, None),
            vec![0x42, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0],
            "an ordinary row stops after the row id"
        );
        let mut coded = vec![0x42, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0];
        coded.extend_from_slice(b"1234\0");
        assert_eq!(gossip_select_option(0x42, 3, Some("1234")), coded);
    }

    /// `CMSG_CAST_SPELL`'s target block: `TARGET_FLAG_SELF` is the `u16` mask ALONE — the
    /// reference returns from `SpellCastTargets::read` the moment it sees it — and a unit target
    /// is the mask plus a PACKED guid, which for `0x42` is a mask byte and one payload byte, not
    /// eight.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::read` (:239-251).
    #[test]
    fn cast_spell_target_block() {
        assert_eq!(
            cast_spell(133, None),
            vec![133, 0, 0, 0, 0x00, 0x00],
            "a self-cast is spell id then the bare TARGET_FLAG_SELF mask"
        );
        assert_eq!(
            cast_spell(133, Some(0x42)),
            vec![133, 0, 0, 0, 0x02, 0x00, 0b0000_0001, 0x42],
            "TARGET_FLAG_UNIT then the PACKED guid — two bytes for 0x42, not eight"
        );
    }
}
