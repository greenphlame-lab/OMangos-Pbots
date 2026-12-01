//! The hand-written goldens for [`super::codes`].
//!
//! Only the codes this port actually sends, each read off `Guild.h` a second time. A wrong number
//! here is silent: the client renders a different sentence in the guild chat frame and nothing
//! else changes.
//!
//! upstream: classic/src/game/Guilds/Guild.h `Typecommand` (:65-74), `CommandErrors` (:76-98),
//! `GuildEvents` (:100-116)

use super::{GuildCommand, GuildCommandResult, GuildEvent};

/// `Typecommand` — which command a `SMSG_GUILD_COMMAND_RESULT` answers. Note the gaps: `0x02` and
/// `0x04`-`0x0D` are unassigned, which is why this is a numbered table and not a dense enum.
#[test]
fn the_command_values() {
    for (name, command, want) in [
        ("GUILD_CREATE_S", GuildCommand::CREATE_S, 0x00),
        ("GUILD_INVITE_S", GuildCommand::INVITE_S, 0x01),
        ("GUILD_QUIT_S", GuildCommand::QUIT_S, 0x03),
        ("GUILD_FOUNDER_S", GuildCommand::FOUNDER_S, 0x0E),
    ] {
        assert_eq!(command.get(), want, "{name} is {want:#04X}");
    }
}

/// `CommandErrors`. `ERR_GUILD_PERMISSIONS` and `ERR_GUILD_LEADER_LEAVE` are the SAME number in
/// the reference — `0x08` — which is exactly the shape a closed enum cannot hold, and the reason
/// this is a newtype.
#[test]
fn the_result_values() {
    for (name, result, want) in [
        (
            "ERR_PLAYER_NO_MORE_IN_GUILD",
            GuildCommandResult::PLAYER_NO_MORE_IN_GUILD,
            0x00,
        ),
        (
            "ERR_ALREADY_IN_GUILD",
            GuildCommandResult::ALREADY_IN_GUILD,
            0x02,
        ),
        (
            "ERR_ALREADY_IN_GUILD_S",
            GuildCommandResult::ALREADY_IN_GUILD_S,
            0x03,
        ),
        (
            "ERR_ALREADY_INVITED_TO_GUILD_S",
            GuildCommandResult::ALREADY_INVITED_TO_GUILD_S,
            0x05,
        ),
        (
            "ERR_GUILD_NAME_INVALID",
            GuildCommandResult::GUILD_NAME_INVALID,
            0x06,
        ),
        (
            "ERR_GUILD_NAME_EXISTS_S",
            GuildCommandResult::GUILD_NAME_EXISTS_S,
            0x07,
        ),
        (
            "ERR_GUILD_PERMISSIONS",
            GuildCommandResult::GUILD_PERMISSIONS,
            0x08,
        ),
        (
            "ERR_GUILD_PLAYER_NOT_IN_GUILD",
            GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD,
            0x09,
        ),
        (
            "ERR_GUILD_PLAYER_NOT_IN_GUILD_S",
            GuildCommandResult::GUILD_PLAYER_NOT_IN_GUILD_S,
            0x0A,
        ),
        (
            "ERR_GUILD_PLAYER_NOT_FOUND_S",
            GuildCommandResult::GUILD_PLAYER_NOT_FOUND_S,
            0x0B,
        ),
        (
            "ERR_GUILD_NOT_ALLIED",
            GuildCommandResult::GUILD_NOT_ALLIED,
            0x0C,
        ),
        (
            "ERR_GUILD_RANK_TOO_HIGH_S",
            GuildCommandResult::GUILD_RANK_TOO_HIGH_S,
            0x0D,
        ),
        (
            "ERR_GUILD_RANK_TOO_LOW_S",
            GuildCommandResult::GUILD_RANK_TOO_LOW_S,
            0x0E,
        ),
    ] {
        assert_eq!(result.get(), want, "{name} is {want:#04X}");
    }
}

/// `GuildEvents` — the roster feed, 0x00 through 0x0D with no gaps.
#[test]
fn the_event_values() {
    for (name, event, want) in [
        ("GE_PROMOTION", GuildEvent::PROMOTION, 0x00),
        ("GE_DEMOTION", GuildEvent::DEMOTION, 0x01),
        ("GE_MOTD", GuildEvent::MOTD, 0x02),
        ("GE_JOINED", GuildEvent::JOINED, 0x03),
        ("GE_LEFT", GuildEvent::LEFT, 0x04),
        ("GE_REMOVED", GuildEvent::REMOVED, 0x05),
        ("GE_LEADER_IS", GuildEvent::LEADER_IS, 0x06),
        ("GE_LEADER_CHANGED", GuildEvent::LEADER_CHANGED, 0x07),
        ("GE_DISBANDED", GuildEvent::DISBANDED, 0x08),
        ("GE_SIGNED_ON", GuildEvent::SIGNED_ON, 0x0C),
        ("GE_SIGNED_OFF", GuildEvent::SIGNED_OFF, 0x0D),
    ] {
        assert_eq!(event.get(), want, "{name} is {want:#04X}");
    }
}
