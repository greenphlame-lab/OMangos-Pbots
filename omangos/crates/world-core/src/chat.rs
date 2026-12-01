//! Player chat: say/yell/emote fan-out ranges, the 1.12 language rules, and the notice packets
//! the typed crate does not carry.
//!
//! upstream: classic/src/game/Chat/ChatHandler.cpp (`HandleMessagechatOpcode`),
//! classic/src/game/Entities/Player.cpp (`Player::Say`/`Yell`/`TextEmote`/`Whisper`)

/// What a player said and how far it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatKind {
    /// `/say` — [`LISTEN_RANGE_SAY`].
    Say,
    /// `/yell` — [`LISTEN_RANGE_YELL`].
    Yell,
    /// `/e <text>` — [`LISTEN_RANGE_TEXT_EMOTE`], always universal language.
    Emote,
}

/// `LANG_ADDON` — the hidden language the client surfaces to addons as `CHAT_MSG_ADDON` rather than
/// printing. A line on this language is an addon protocol frame, not human speech.
///
/// upstream: SharedDefines.h `LANG_ADDON`.
pub const LANG_ADDON: u32 = 0xFFFF_FFFF;

/// The skill a spoken language requires; `Some(0)` needs none, `None` is not a language.
///
/// upstream: ObjectMgr.cpp `lang_description` + SharedDefines.h `SKILL_LANG_*`.
#[must_use]
pub fn language_skill(language: u32) -> Option<u32> {
    Some(match language {
        0 | LANG_ADDON => 0, // universal / addon: no skill gate
        1 => 109,            // orcish
        2 => 113,            // darnassian
        3 => 115,            // taurahe
        6 => 111,            // dwarvish
        7 => 98,             // common
        8 => 139,            // demon tongue
        9 => 140,            // titan
        10 => 137,           // thalassian
        11 => 138,           // draconic
        12 => 141,           // kalimag
        13 => 313,           // gnomish
        14 => 315,           // troll
        33 => 673,           // gutterspeak
        _ => return None,
    })
}

pub use wire::server::chat_notices::{chat_player_not_found, chat_wrong_faction, notification};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn racial_languages_map_to_their_skills() {
        // Arrange / Act / Assert: the reference's lang_description rows.
        assert_eq!(language_skill(7), Some(98), "common");
        assert_eq!(language_skill(1), Some(109), "orcish");
        assert_eq!(language_skill(33), Some(673), "gutterspeak");
        assert_eq!(language_skill(5), None, "5 is not a language id");
    }
}
