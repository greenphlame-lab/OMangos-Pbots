//! The gossip-menu family: opening a menu, picking an option, the NPC greeting text, the vendor
//! window request, and a handful of menu-adjacent follow-ups (tabard vendor, guild emblem, point
//! of interest, talent reset). `CMSG_PET_UNLEARN` is also reached through a gossip option but its
//! reader lives in [`super::pet`], alongside the rest of the pet family.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_GOSSIP_HELLO` `0x17B` | in | `u64` npc guid |
//! | `CMSG_GOSSIP_SELECT_OPTION` `0x17C` | in | `u64` guid + `u32` option id + optional cstring code |
//! | `SMSG_GOSSIP_MESSAGE` `0x17D` | out | `u64` guid + `u32` text id + option list + quest list |
//! | `SMSG_GOSSIP_COMPLETE` `0x17E` | out | **empty** |
//! | `CMSG_NPC_TEXT_QUERY` `0x17F` | in | `u32` text id + `u64` guid |
//! | `SMSG_NPC_TEXT_UPDATE` `0x180` | out | `u32` text id + 8 greeting blocks |
//! | `CMSG_LIST_INVENTORY` `0x19E` | in | `u64` vendor guid |
//! | `MSG_SAVE_GUILD_EMBLEM` `0x1F1` | in | `u64` vendor guid + 5 x `u32` emblem fields |
//! | `MSG_SAVE_GUILD_EMBLEM` `0x1F1` | out | `u32` result code |
//! | `MSG_TABARDVENDOR_ACTIVATE` `0x1F2` | in/out | `u64` guid |
//! | `SMSG_GOSSIP_POI` `0x224` | out | `u32` flags + `f32` x + `f32` y + `u32` icon + `u32` data + cstring name |
//! | `MSG_TALENT_WIPE_CONFIRM` `0x2AA` | in | `u64` trainer guid |
//! | `MSG_TALENT_WIPE_CONFIRM` `0x2AA` | out | `u64` guid (`0` if nothing to reset) + `u32` cost |
//!
//! ## The gossip option list, transcribed field by field
//!
//! `PlayerMenu::SendGossipMenu` writes the guid, the greeting text id, then `u32` counts around
//! **two** variable-length lists — the gossip options and the quest-giver rows riding the same
//! packet:
//!
//! ```text
//! u64 objectGuid, u32 titleTextId, u32 gossipOptionCount
//! gossipOptionCount x { u32 index, u8 icon, u8 coded, cstr message }
//! u32 questOptionCount
//! questOptionCount x { u32 questId, u32 icon, i32 questLevel, cstr title }
//! ```
//!
//! Every count here is a `u32`, and every text field is a plain null-terminated cstring — neither
//! is the sized-string / u8-count shape a TBC+ client would expect.
//!
//! ## The NPC greeting text: 8 fixed blocks, one reversed field
//!
//! `HandleNpcTextQueryOpcode` always writes exactly `MAX_GOSSIP_TEXT_OPTIONS` (8) blocks, whether
//! or not the requested text id resolved to anything (an unresolved id still gets 8 blocks of
//! `"Greetings $N"` / probability 0). Each block is `f32 probability, cstr text0, cstr text1, u32
//! language`, then **three** emotes — and the emote pair is written **delay first, id second**,
//! which is the reverse of `QEmote`'s own field declaration order (`{ uint32 _Emote; uint32
//! _Delay; }`) — transcribing the struct instead of the write would silently swap them.
//!
//! upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendGossipMenu` (:164-201);
//! classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandleNpcTextQueryOpcode`
//! (:292-371); classic/src/game/Entities/NPCHandler.h `struct QEmote` (:59-62).

use std::io;

use crate::opcodes::{
    MSG_SAVE_GUILD_EMBLEM, MSG_TABARDVENDOR_ACTIVATE, MSG_TALENT_WIPE_CONFIRM,
    SMSG_GOSSIP_COMPLETE, SMSG_GOSSIP_MESSAGE, SMSG_GOSSIP_POI, SMSG_NPC_TEXT_UPDATE, ServerOpcode,
};
use crate::primitives::{read_cstring, read_u32_le, read_u64_le};

/// Builds `SMSG_GOSSIP_COMPLETE` — the "close the window" notice, with **no body at all**.
///
/// The opcode is the whole message. `PlayerMenu::CloseGossip` writes nothing after the header, and
/// it is the only construction site in the reference, so any payload here is a byte the client
/// reads as the start of something else.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::CloseGossip` (:205-211) —
/// `WorldPacket data(SMSG_GOSSIP_COMPLETE, 0); GetMenuSession()->SendPacket(data);`
#[must_use]
pub fn gossip_complete() -> (ServerOpcode, Vec<u8>) {
    (SMSG_GOSSIP_COMPLETE, Vec::new())
}

/// The fixed number of greeting blocks `SMSG_NPC_TEXT_UPDATE` always carries.
/// upstream: classic/src/game/Entities/NPCHandler.h `MAX_GOSSIP_TEXT_OPTIONS` (:67).
pub const MAX_GOSSIP_TEXT_OPTIONS: usize = 8;
/// The fixed number of emotes per greeting block.
/// upstream: classic/src/game/Entities/NPCHandler.h `struct GossipTextOption` (:69, `Emotes[3]`).
pub const GOSSIP_TEXT_EMOTES: usize = 3;

/// One gossip menu row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GossipOption {
    /// The value the client echoes back as `gossipListId` on select.
    pub index: u32,
    /// `GOSSIP_ICON_*`.
    pub icon: u8,
    /// A password/coded-box option (petition signing, …).
    pub coded: bool,
    /// The row's display text.
    pub message: String,
}

/// One quest-giver row riding the same packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestOption {
    pub quest_id: u32,
    pub icon: u32,
    /// `int32(pQuest->GetQuestLevel())` — signed; some quests report `-1` ("match my level").
    pub level: i32,
    pub title: String,
}

/// `SMSG_GOSSIP_MESSAGE` — the gossip window's option and quest lists.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendGossipMenu` (:164-201).
#[must_use]
pub fn gossip_message(
    npc: u64,
    title_text_id: u32,
    options: &[GossipOption],
    quests: &[QuestOption],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(16 + options.len() * 10 + quests.len() * 16);
    body.extend_from_slice(&npc.to_le_bytes());
    body.extend_from_slice(&title_text_id.to_le_bytes());
    body.extend_from_slice(
        &u32::try_from(options.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for option in options {
        body.extend_from_slice(&option.index.to_le_bytes());
        body.push(option.icon);
        body.push(u8::from(option.coded));
        body.extend_from_slice(option.message.as_bytes());
        body.push(0);
    }
    body.extend_from_slice(
        &u32::try_from(quests.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for quest in quests {
        body.extend_from_slice(&quest.quest_id.to_le_bytes());
        body.extend_from_slice(&quest.icon.to_le_bytes());
        body.extend_from_slice(&quest.level.to_le_bytes());
        body.extend_from_slice(quest.title.as_bytes());
        body.push(0);
    }
    (SMSG_GOSSIP_MESSAGE, body)
}

/// One of the 8 fixed greeting blocks in `SMSG_NPC_TEXT_UPDATE`.
#[derive(Debug, Clone, PartialEq)]
pub struct NpcTextBlock {
    pub probability: f32,
    /// `text0` — the block's male/genderless line.
    pub text0: String,
    /// `text1` — the block's female line.
    pub text1: String,
    pub language: u32,
    /// Three `(delay, emote_id)` pairs, in wire order (delay first).
    pub emotes: [(u32, u32); GOSSIP_TEXT_EMOTES],
}

/// `SMSG_NPC_TEXT_UPDATE` — the eight greeting-text option blocks for one text id.
///
/// A block whose `text0` is empty sends `text1` in both string slots, and vice versa — the
/// reference's own fallback (`if (Text_0[i].empty()) data << Text_1[i]; else data << Text_0[i];`,
/// symmetrically for `Text_1`), so `blocks` must already carry that substitution; this builder
/// writes exactly the two strings it is given, in order.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp
/// `WorldSession::HandleNpcTextQueryOpcode` (:304-370).
#[must_use]
pub fn npc_text_update(
    text_id: u32,
    blocks: &[NpcTextBlock; MAX_GOSSIP_TEXT_OPTIONS],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + MAX_GOSSIP_TEXT_OPTIONS * 32);
    body.extend_from_slice(&text_id.to_le_bytes());
    for block in blocks {
        body.extend_from_slice(&block.probability.to_le_bytes());
        body.extend_from_slice(block.text0.as_bytes());
        body.push(0);
        body.extend_from_slice(block.text1.as_bytes());
        body.push(0);
        body.extend_from_slice(&block.language.to_le_bytes());
        for &(delay, emote_id) in &block.emotes {
            body.extend_from_slice(&delay.to_le_bytes());
            body.extend_from_slice(&emote_id.to_le_bytes());
        }
    }
    (SMSG_NPC_TEXT_UPDATE, body)
}

/// `MSG_SAVE_GUILD_EMBLEM`'s outbound `u32` result. upstream:
/// classic/src/game/Guilds/GuildHandler.cpp (the `ERR_GUILDEMBLEM_*` constants near :716-764).
pub mod guild_emblem_result {
    pub const SUCCESS: u32 = 0;
    pub const INVALID_TABARD_COLORS: u32 = 1;
    pub const NOGUILD: u32 = 2;
    pub const NOTGUILDMASTER: u32 = 3;
    pub const NOTENOUGHMONEY: u32 = 4;
    pub const INVALIDVENDOR: u32 = 5;
}

/// `MSG_SAVE_GUILD_EMBLEM` — whether the tabard emblem was saved, and why not if it wasn't.
///
/// upstream: classic/src/game/Guilds/GuildHandler.cpp `WorldSession::SendSaveGuildEmblem`
/// (:766-771) — `WorldPacket data(MSG_SAVE_GUILD_EMBLEM, 4); data << uint32(msg);`
#[must_use]
pub fn save_guild_emblem_result(result: u32) -> (ServerOpcode, Vec<u8>) {
    (MSG_SAVE_GUILD_EMBLEM, result.to_le_bytes().to_vec())
}

/// `MSG_TABARDVENDOR_ACTIVATE` — opens the tabard designer window at `guid`. The same opcode
/// carries both the client's request and the server's answer; the wire shape is identical.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::SendTabardVendorActivate`
/// (:60-65) — `WorldPacket data(MSG_TABARDVENDOR_ACTIVATE, 8); data << ObjectGuid(guid);`
#[must_use]
pub fn tabard_vendor_activate(guid: u64) -> (ServerOpcode, Vec<u8>) {
    (MSG_TABARDVENDOR_ACTIVATE, guid.to_le_bytes().to_vec())
}

/// `SMSG_GOSSIP_POI` — a point-of-interest marker for the minimap.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendPointOfInterest(uint32)`
/// (:227-251) — `data << uint32(flags); data << float(x); data << float(y); data <<
/// uint32(icon); data << uint32(data); data << icon_name;`
#[must_use]
pub fn gossip_poi(
    flags: u32,
    x: f32,
    y: f32,
    icon: u32,
    poi_data: u32,
    name: &str,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(20 + name.len() + 1);
    body.extend_from_slice(&flags.to_le_bytes());
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&y.to_le_bytes());
    body.extend_from_slice(&icon.to_le_bytes());
    body.extend_from_slice(&poi_data.to_le_bytes());
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    (SMSG_GOSSIP_POI, body)
}

/// `MSG_TALENT_WIPE_CONFIRM` — the reset outcome: `guid` is the trainer on success, `0` when the
/// player had nothing to reset; `cost` is `0` in that failure case.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendTalentWipeConfirm` (:7785-7791) —
/// `data << ObjectGuid(guid); data << uint32(resetTalentsCost());`; the no-talent arm in
/// classic/src/game/Entities/SkillHandler.cpp `WorldSession::HandleTalentWipeConfirmOpcode`
/// (:56-59) sends the same shape with both fields zero.
#[must_use]
pub fn talent_wipe_confirm(guid: u64, cost: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&guid.to_le_bytes());
    body.extend_from_slice(&cost.to_le_bytes());
    (MSG_TALENT_WIPE_CONFIRM, body)
}

/// Parses `CMSG_GOSSIP_HELLO`'s body: the NPC guid.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleGossipHelloOpcode`
/// (:323-329) — `ObjectGuid guid; recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_gossip_hello(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A parsed `CMSG_GOSSIP_SELECT_OPTION`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GossipSelectOption {
    /// The NPC or gameobject the player is talking to.
    pub guid: u64,
    /// The chosen [`GossipOption::index`].
    pub gossip_list_id: u32,
    /// The coded box's text, present only when the client's body carries trailing bytes past the
    /// guid + option id — never signalled by a flag, only by the frame's own length.
    pub code: Option<String>,
}

/// Parses `CMSG_GOSSIP_SELECT_OPTION`'s body: `u64 guid, u32 gossipListId`, then an **optional**
/// trailing cstring. The reference decides whether to read it from menu STATE
/// (`GossipOptionCoded(gossipListId)`), which this crate has no access to — but the real client
/// mirrors that same state and simply omits the bytes when there is no code, so testing "is there
/// anything left in the body" reaches the identical answer without needing the menu.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp
/// `WorldSession::HandleGossipSelectOptionOpcode` (:351-360) — `recv_data >> guid >>
/// gossipListId; if (coded) recv_data >> code;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid + option id it must
/// carry, or ends before a present code's terminator.
pub fn read_gossip_select_option(body: &[u8]) -> io::Result<GossipSelectOption> {
    let mut cursor = body;
    let guid = read_u64_le(&mut cursor)?;
    let gossip_list_id = read_u32_le(&mut cursor)?;
    let code = if cursor.is_empty() {
        None
    } else {
        Some(read_cstring(&mut cursor)?)
    };
    Ok(GossipSelectOption {
        guid,
        gossip_list_id,
        code,
    })
}

/// Parses `CMSG_NPC_TEXT_QUERY`'s body: `u32 textId, u64 guid` — the id comes **first**.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp
/// `WorldSession::HandleNpcTextQueryOpcode` (:292-298) — `recv_data >> textID; recv_data >>
/// guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the twelve bytes it must carry.
pub fn read_npc_text_query(body: &[u8]) -> io::Result<(u32, u64)> {
    let mut cursor = body;
    let text_id = read_u32_le(&mut cursor)?;
    let guid = read_u64_le(&mut cursor)?;
    Ok((text_id, guid))
}

/// Parses `CMSG_LIST_INVENTORY`'s body: the vendor guid.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleListInventoryOpcode`
/// (:693-705) — `ObjectGuid guid; recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_list_inventory(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A parsed inbound `MSG_SAVE_GUILD_EMBLEM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveGuildEmblem {
    pub vendor: u64,
    pub emblem_style: u32,
    pub emblem_color: u32,
    pub border_style: u32,
    pub border_color: u32,
    pub background_color: u32,
}

/// Parses `MSG_SAVE_GUILD_EMBLEM`'s inbound body: the vendor guid, then five `u32` emblem fields.
///
/// upstream: classic/src/game/Guilds/GuildHandler.cpp
/// `WorldSession::HandleSaveGuildEmblemOpcode` (:716-724) — `recvPacket >> vendorGuid;
/// recvPacket >> EmblemStyle >> EmblemColor >> BorderStyle >> BorderColor >> BackgroundColor;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the twenty-eight bytes it must
/// carry.
pub fn read_save_guild_emblem(body: &[u8]) -> io::Result<SaveGuildEmblem> {
    let mut cursor = body;
    Ok(SaveGuildEmblem {
        vendor: read_u64_le(&mut cursor)?,
        emblem_style: read_u32_le(&mut cursor)?,
        emblem_color: read_u32_le(&mut cursor)?,
        border_style: read_u32_le(&mut cursor)?,
        border_color: read_u32_le(&mut cursor)?,
        background_color: read_u32_le(&mut cursor)?,
    })
}

/// Parses `MSG_TABARDVENDOR_ACTIVATE`'s inbound body: the tabard designer's guid.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp
/// `WorldSession::HandleTabardVendorActivateOpcode` (:47-58) — `ObjectGuid guid; recv_data >>
/// guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_tabard_vendor_activate(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses `MSG_TALENT_WIPE_CONFIRM`'s inbound body: the trainer guid.
///
/// upstream: classic/src/game/Entities/SkillHandler.cpp
/// `WorldSession::HandleTalentWipeConfirmOpcode` (:38-43) — `ObjectGuid guid; recv_data >>
/// guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_talent_wipe_confirm(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The close notice is a bare header: zero body bytes, and the opcode is the message. A
    /// single stray byte here is read by the client as the start of a field this packet has none
    /// of.
    #[test]
    fn the_gossip_close_notice_has_no_body() {
        // Arrange / Act
        let (opcode, body) = gossip_complete();

        // Assert
        assert_eq!(opcode, SMSG_GOSSIP_COMPLETE);
        assert!(body.is_empty(), "PlayerMenu::CloseGossip writes nothing");
    }

    /// The gossip option list, byte for byte: guid, title, count, then per-row index/icon/coded/
    /// message — followed by the quest list's own count and rows.
    #[test]
    fn gossip_message_is_guid_title_options_then_quests() {
        // Arrange
        let options = [GossipOption {
            index: 0,
            icon: 0,
            coded: true,
            message: "Sign the petition".to_owned(),
        }];
        let quests = [QuestOption {
            quest_id: 100,
            icon: 4,
            level: -1,
            title: "A Quest".to_owned(),
        }];

        // Act
        let (opcode, body) = gossip_message(0xABCD, 999, &options, &quests);

        // Assert
        assert_eq!(opcode, SMSG_GOSSIP_MESSAGE);
        assert_eq!(body.get(0..8), Some(&0xABCD_u64.to_le_bytes()[..]));
        assert_eq!(body.get(8..12), Some(&999_u32.to_le_bytes()[..]));
        assert_eq!(
            body.get(12..16),
            Some(&1_u32.to_le_bytes()[..]),
            "one option"
        );
        assert_eq!(
            body.get(16..20),
            Some(&0_u32.to_le_bytes()[..]),
            "option index"
        );
        assert_eq!(body.get(20), Some(&0), "icon");
        assert_eq!(body.get(21), Some(&1), "coded");
        let msg_end = 22 + "Sign the petition".len();
        assert_eq!(body.get(22..msg_end), Some(b"Sign the petition".as_slice()));
        assert_eq!(body.get(msg_end), Some(&0), "message nul terminator");
        let quest_count_at = msg_end + 1;
        assert_eq!(
            body.get(quest_count_at..quest_count_at + 4),
            Some(&1_u32.to_le_bytes()[..]),
            "one quest"
        );
        let q = quest_count_at + 4;
        assert_eq!(body.get(q..q + 4), Some(&100_u32.to_le_bytes()[..]));
        assert_eq!(body.get(q + 4..q + 8), Some(&4_u32.to_le_bytes()[..]));
        assert_eq!(
            body.get(q + 8..q + 12),
            Some(&(-1_i32).to_le_bytes()[..]),
            "quest level is signed"
        );
        assert_eq!(body.get(q + 12..q + 20), Some(b"A Quest\0".as_slice()));
    }

    /// An empty menu is still guid + title + two zero counts — never omitted.
    #[test]
    fn an_empty_gossip_message_is_still_guid_title_and_two_zero_counts() {
        let (_, body) = gossip_message(1, 2, &[], &[]);
        assert_eq!(body.len(), 8 + 4 + 4 + 4);
        assert_eq!(body.get(12..16), Some(&0_u32.to_le_bytes()[..]));
        assert_eq!(body.get(16..20), Some(&0_u32.to_le_bytes()[..]));
    }

    /// `SMSG_NPC_TEXT_UPDATE`: text id, then eight blocks — each `f32` + two cstrings + `u32`
    /// language + three (delay, emote) pairs, delay written BEFORE the emote id.
    #[test]
    fn npc_text_update_writes_eight_blocks_with_delay_before_emote() {
        // Arrange
        let mut blocks: [NpcTextBlock; MAX_GOSSIP_TEXT_OPTIONS] =
            std::array::from_fn(|_| NpcTextBlock {
                probability: 0.0,
                text0: "Greetings $N".to_owned(),
                text1: "Greetings $N".to_owned(),
                language: 0,
                emotes: [(0, 0), (0, 0), (0, 0)],
            });
        blocks[0].emotes[0] = (500, 7);

        // Act
        let (opcode, body) = npc_text_update(42, &blocks);

        // Assert
        assert_eq!(opcode, SMSG_NPC_TEXT_UPDATE);
        assert_eq!(body.get(0..4), Some(&42_u32.to_le_bytes()[..]));
        // Block 0: f32(0), "Greetings $N\0" x2, u32 language(0), then (500, 7).
        let b0 = 4;
        assert_eq!(body.get(b0..b0 + 4), Some(&0.0_f32.to_le_bytes()[..]));
        let text0_end = b0 + 4 + "Greetings $N".len() + 1;
        let text1_end = text0_end + "Greetings $N".len() + 1;
        assert_eq!(
            body.get(text1_end..text1_end + 4),
            Some(&0_u32.to_le_bytes()[..])
        );
        let emotes_at = text1_end + 4;
        assert_eq!(
            body.get(emotes_at..emotes_at + 4),
            Some(&500_u32.to_le_bytes()[..]),
            "delay rides first"
        );
        assert_eq!(
            body.get(emotes_at + 4..emotes_at + 8),
            Some(&7_u32.to_le_bytes()[..]),
            "emote id rides second"
        );
    }

    #[test]
    fn save_guild_emblem_result_is_one_u32() {
        let (opcode, body) = save_guild_emblem_result(guild_emblem_result::NOTGUILDMASTER);
        assert_eq!(opcode, MSG_SAVE_GUILD_EMBLEM);
        assert_eq!(body, 3_u32.to_le_bytes());
    }

    #[test]
    fn tabard_vendor_activate_is_one_guid() {
        let (opcode, body) = tabard_vendor_activate(0xF00D);
        assert_eq!(opcode, MSG_TABARDVENDOR_ACTIVATE);
        assert_eq!(body, 0xF00D_u64.to_le_bytes());
    }

    #[test]
    fn gossip_poi_is_flags_x_y_icon_data_then_name() {
        let (opcode, body) = gossip_poi(1, 100.5, -50.25, 2, 3, "The Cave");
        assert_eq!(opcode, SMSG_GOSSIP_POI);
        assert_eq!(body.get(0..4), Some(&1_u32.to_le_bytes()[..]));
        assert_eq!(body.get(4..8), Some(&100.5_f32.to_le_bytes()[..]));
        assert_eq!(body.get(8..12), Some(&(-50.25_f32).to_le_bytes()[..]));
        assert_eq!(body.get(12..16), Some(&2_u32.to_le_bytes()[..]));
        assert_eq!(body.get(16..20), Some(&3_u32.to_le_bytes()[..]));
        assert_eq!(body.get(20..), Some(b"The Cave\0".as_slice()));
    }

    #[test]
    fn talent_wipe_confirm_is_guid_then_cost() {
        let (opcode, body) = talent_wipe_confirm(0xABCD, 5000);
        assert_eq!(opcode, MSG_TALENT_WIPE_CONFIRM);
        assert_eq!(body.get(0..8), Some(&0xABCD_u64.to_le_bytes()[..]));
        assert_eq!(body.get(8..12), Some(&5000_u32.to_le_bytes()[..]));

        // The no-talent-to-reset failure form: both fields zero.
        let (_, empty_body) = talent_wipe_confirm(0, 0);
        assert_eq!(empty_body, vec![0_u8; 12]);
    }

    #[test]
    fn gossip_hello_and_list_inventory_and_tabard_and_talent_read_one_guid() {
        let body = 0xF130_0000_0001_2345_u64.to_le_bytes();
        assert_eq!(
            read_gossip_hello(&body).expect("parses"),
            0xF130_0000_0001_2345
        );
        assert_eq!(
            read_list_inventory(&body).expect("parses"),
            0xF130_0000_0001_2345
        );
        assert_eq!(
            read_tabard_vendor_activate(&body).expect("parses"),
            0xF130_0000_0001_2345
        );
        assert_eq!(
            read_talent_wipe_confirm(&body).expect("parses"),
            0xF130_0000_0001_2345
        );
    }

    /// The trailing code cstring is present only when the body carries bytes past guid + option
    /// id — never signalled by a flag.
    #[test]
    fn gossip_select_option_code_presence_follows_body_length() {
        // Without a code.
        let mut plain = 0x1_u64.to_le_bytes().to_vec();
        plain.extend_from_slice(&2_u32.to_le_bytes());
        assert_eq!(
            read_gossip_select_option(&plain).expect("parses"),
            GossipSelectOption {
                guid: 1,
                gossip_list_id: 2,
                code: None
            }
        );

        // With a code.
        let mut coded = plain.clone();
        coded.extend_from_slice(b"1234\0");
        assert_eq!(
            read_gossip_select_option(&coded).expect("parses"),
            GossipSelectOption {
                guid: 1,
                gossip_list_id: 2,
                code: Some("1234".to_owned())
            }
        );
    }

    #[test]
    fn npc_text_query_reads_text_id_before_guid() {
        let mut body = 42_u32.to_le_bytes().to_vec();
        body.extend_from_slice(&0xABCD_u64.to_le_bytes());
        assert_eq!(read_npc_text_query(&body).expect("parses"), (42, 0xABCD));
    }

    #[test]
    fn save_guild_emblem_reads_guid_then_five_u32s_in_order() {
        let mut body = 0x1_u64.to_le_bytes().to_vec();
        for field in [10_u32, 20, 30, 40, 50] {
            body.extend_from_slice(&field.to_le_bytes());
        }
        assert_eq!(
            read_save_guild_emblem(&body).expect("parses"),
            SaveGuildEmblem {
                vendor: 1,
                emblem_style: 10,
                emblem_color: 20,
                border_style: 30,
                border_color: 40,
                background_color: 50,
            }
        );
    }

    #[test]
    fn truncated_bodies_are_refused() {
        assert!(read_gossip_hello(&[1, 2, 3]).is_err());
        assert!(read_gossip_select_option(&[1, 2, 3]).is_err());
        assert!(read_npc_text_query(&[1, 2, 3]).is_err());
        assert!(read_list_inventory(&[]).is_err());
        assert!(read_save_guild_emblem(&[0; 20]).is_err());
        assert!(read_tabard_vendor_activate(&[1]).is_err());
        assert!(read_talent_wipe_confirm(&[1]).is_err());
    }

    /// benilla reads our gossip message and greeting-text packets back — independently written
    /// parsers over the same reference.
    #[test]
    fn benilla_reads_our_gossip_message() {
        let options = [GossipOption {
            index: 0,
            icon: 1,
            coded: false,
            message: "Hello".to_owned(),
        }];
        let (opcode, body) = gossip_message(0xABCD, 5, &options, &[]);
        let parsed = crate::messages::parse_server(opcode.get(), &body).expect("parses");
        match parsed {
            crate::messages::ServerPacket::GossipMessage {
                npc,
                text_id,
                options,
                quests,
            } => {
                assert_eq!(npc, 0xABCD);
                assert_eq!(text_id, 5);
                assert_eq!(options.len(), 1);
                assert_eq!(options.first().expect("one option").message, "Hello");
                assert!(quests.is_empty());
            }
            other => panic!("expected GossipMessage, got {}", other.name()),
        }
    }

    #[test]
    fn benilla_reads_our_npc_text_update() {
        let blocks: [NpcTextBlock; MAX_GOSSIP_TEXT_OPTIONS] =
            std::array::from_fn(|i| NpcTextBlock {
                probability: u16::try_from(i).unwrap_or(0).into(),
                text0: "Hi".to_owned(),
                text1: "Hi".to_owned(),
                language: 0,
                emotes: [(0, 0); GOSSIP_TEXT_EMOTES],
            });
        let (opcode, body) = npc_text_update(7, &blocks);
        let parsed = crate::messages::parse_server(opcode.get(), &body).expect("parses");
        match parsed {
            crate::messages::ServerPacket::NpcText { text_id, blocks } => {
                assert_eq!(text_id, 7);
                assert_eq!(blocks.len(), MAX_GOSSIP_TEXT_OPTIONS);
            }
            other => panic!("expected NpcText, got {}", other.name()),
        }
    }

    /// Our readers parse the bodies benilla's client-side builders emit.
    #[test]
    fn our_readers_parse_what_a_client_writes() {
        assert_eq!(
            read_gossip_hello(&crate::messages::gossip_hello(0xABCD)).expect("parses"),
            0xABCD
        );
        assert_eq!(
            read_gossip_select_option(&crate::messages::gossip_select_option(1, 2, None))
                .expect("parses"),
            GossipSelectOption {
                guid: 1,
                gossip_list_id: 2,
                code: None
            }
        );
        assert_eq!(
            read_gossip_select_option(&crate::messages::gossip_select_option(1, 2, Some("secret")))
                .expect("parses"),
            GossipSelectOption {
                guid: 1,
                gossip_list_id: 2,
                code: Some("secret".to_owned())
            }
        );
        assert_eq!(
            read_npc_text_query(&crate::messages::npc_text_query(9, 0xABCD)).expect("parses"),
            (9, 0xABCD)
        );
    }
}
