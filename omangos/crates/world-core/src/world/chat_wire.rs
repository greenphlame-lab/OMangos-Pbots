//! Who is speaking, in the shape `SMSG_MESSAGECHAT` needs to know it.
//!
//! One line of chat is built once and sent to many receivers — sometimes with a different body per
//! receiver, when the line is localized — so the speaker half is separated from the message half.
//! That is the same split the typed model forced (a `chat_type` value built once and cloned), kept
//! deliberately: it is what the fan-out sites are shaped around.
//!
//! Which fields reach the wire is decided by [`wire::server::chat::message_chat`], from the
//! `CHAT_MSG_*` id — as `ChatHandler::BuildChatPacket`'s own `switch` decides it. Nothing here
//! needs to know that `CHAT_MSG_SAY` writes its sender twice.
//!
//! upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::BuildChatPacket`.

use shared::ObjectGuid;

/// `CHAT_TAG_NONE`. upstream: classic/src/game/Globals/SharedDefines.h `ChatTagFlags`.
pub(crate) const CHAT_TAG_NONE: u8 = 0x00;
/// `CHAT_TAG_AFK`.
pub(crate) const CHAT_TAG_AFK: u8 = 0x01;
/// `CHAT_TAG_DND`.
pub(crate) const CHAT_TAG_DND: u8 = 0x02;
/// `CHAT_TAG_GM`.
pub(crate) const CHAT_TAG_GM: u8 = 0x04;

/// The speaker half of one chat line: everything `BuildChatPacket` takes except the message,
/// language and tag, which vary per receiver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ChatSpeaker {
    /// A `CHAT_MSG_*` id.
    pub chat_type: u32,
    /// The speaker's guid. Ignored by the four types that carry no sender.
    pub sender: u64,
    /// The speaker's name. Used only by the monster and boss types.
    pub sender_name: String,
    /// Who the line is aimed at. Used only by the monster and boss types.
    pub target: u64,
    /// The channel name, for `CHAT_MSG_CHANNEL`.
    pub channel: String,
    /// The speaker's rank in that channel.
    pub player_rank: u32,
}

impl ChatSpeaker {
    /// A line from one unit, in whichever of the five shapes `chat_type` calls for.
    pub(crate) fn from_unit(chat_type: u32, sender: ObjectGuid) -> Self {
        Self {
            chat_type,
            sender: sender.raw(),
            ..Self::default()
        }
    }

    /// A `CHAT_MSG_SYSTEM` line: no speaker at all.
    pub(crate) fn system() -> Self {
        Self {
            chat_type: wire::server::chat::CHAT_MSG_SYSTEM,
            ..Self::default()
        }
    }

    /// A monster or boss line: the speaker, the name the client renders, and the target.
    ///
    /// The four `MONSTER_WHISPER` / `RAID_BOSS_*` / `MONSTER_EMOTE` types drop `speaker` on the
    /// floor — they carry no sender guid — which is why it is passed here rather than being the
    /// caller's problem to know.
    pub(crate) fn monster(
        chat_type: u32,
        speaker: ObjectGuid,
        name: String,
        target: Option<ObjectGuid>,
    ) -> Self {
        Self {
            chat_type,
            sender: speaker.raw(),
            sender_name: name,
            target: target.map_or(0, ObjectGuid::raw),
            ..Self::default()
        }
    }

    /// A `CHAT_MSG_CHANNEL` line.
    pub(crate) fn channel(channel: String, speaker: ObjectGuid, rank: u32) -> Self {
        Self {
            chat_type: wire::server::chat::CHAT_MSG_CHANNEL,
            sender: speaker.raw(),
            channel,
            player_rank: rank,
            ..Self::default()
        }
    }

    /// The finished packet for one receiver.
    pub(crate) fn line(
        &self,
        language: u32,
        message: &str,
        tag: u8,
    ) -> (wire::ServerOpcode, Vec<u8>) {
        wire::server::chat::message_chat(&wire::server::chat::ChatLine {
            chat_type: self.chat_type,
            language,
            message,
            tag,
            sender: self.sender,
            sender_name: &self.sender_name,
            target: self.target,
            channel: &self.channel,
            player_rank: self.player_rank,
        })
    }

    /// The common case: a universal-language line with no tag.
    pub(crate) fn plain(&self, message: &str) -> (wire::ServerOpcode, Vec<u8>) {
        self.line(wire::server::chat::LANG_UNIVERSAL, message, CHAT_TAG_NONE)
    }
}

/// One `CHAT_MSG_SYSTEM` line, ready to send.
pub(crate) fn system_line(message: &str) -> (wire::ServerOpcode, Vec<u8>) {
    ChatSpeaker::system().plain(message)
}

#[cfg(test)]
mod tests {
    use super::{CHAT_TAG_NONE, ChatSpeaker, system_line};
    use shared::ObjectGuid;

    /// The five shapes are chosen on the wire side, from the type — so `from_unit` produces a
    /// DIFFERENT body for a say than for a whisper without being told which is which.
    ///
    /// This is the property the split exists for: a `world-core` caller names the chat type and
    /// the speaker, and never has to know that `CHAT_MSG_SAY` writes its sender guid twice.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::BuildChatPacket` (:3605-3643).
    #[test]
    fn the_shape_follows_the_type_without_the_caller_choosing_it() {
        // Arrange
        let speaker = ObjectGuid::from_raw(0xC8);

        // Act
        let (_, say) = ChatSpeaker::from_unit(wire::server::chat::CHAT_MSG_SAY, speaker).plain("x");
        let (_, whisper) =
            ChatSpeaker::from_unit(wire::server::chat::CHAT_MSG_WHISPER, speaker).plain("x");

        // Assert
        assert_eq!(
            say.len(),
            whisper.len() + 8,
            "a say carries its sender twice"
        );
        assert_eq!(say.first(), Some(&0), "CHAT_MSG_SAY");
        assert_eq!(whisper.first(), Some(&6), "CHAT_MSG_WHISPER");

        // A system line names nobody, and is the whisper shape with a zero guid.
        let (_, system) = system_line("x");
        assert_eq!(system.len(), whisper.len());
        assert_eq!(system.first(), Some(&0x0A), "CHAT_MSG_SYSTEM");
        assert_eq!(system.get(5..13), Some(&0_u64.to_le_bytes()[..]));

        // …and the tag is the last byte, whatever the shape.
        let (_, tagged) = ChatSpeaker::from_unit(wire::server::chat::CHAT_MSG_SAY, speaker).line(
            wire::server::chat::LANG_UNIVERSAL,
            "x",
            super::CHAT_TAG_GM,
        );
        assert_eq!(tagged.last(), Some(&super::CHAT_TAG_GM));
        assert_eq!(say.last(), Some(&CHAT_TAG_NONE));
    }
}
