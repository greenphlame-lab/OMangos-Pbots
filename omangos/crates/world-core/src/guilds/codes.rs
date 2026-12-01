//! The three guild wire codes: what a guild command was, why it failed, and what the roster event
//! log is being told.
//!
//! Newtypes over the wire word rather than closed enums, for the reason the `crates/wire` migration
//! exists — and here the reference itself makes the point twice: `ERR_GUILD_LEADER_LEAVE` and
//! `ERR_GUILD_PERMISSIONS` are the SAME number (`0x08`), and `Typecommand` has gaps at 0x02 and
//! 0x04-0x0D that the client still renders.
//!
//! Generated from `Guild.h` by `docs/porting/gen_guild_codes.py`, which cross-checks the shared
//! names against `wow_world_base`'s own transcription before writing. The hand-written goldens live
//! next door in `codes_tests.rs`, NOT here: this file is overwritten by every generator run.
//!
//! upstream: classic/src/game/Guilds/Guild.h `Typecommand` (:65-74), `CommandErrors` (:76-98),
//! `GuildEvents` (:100-116)

/// Which guild command a `SMSG_GUILD_COMMAND_RESULT` is answering.
///
/// upstream: classic/src/game/Guilds/Guild.h
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GuildCommand(u8);

impl GuildCommand {
    /// The raw wire byte. The two command fields are `u32` on the wire; the caller widens.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// A code the reference's table does not name.
    #[must_use]
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }
}

impl GuildCommand {
    /// `GUILD_CREATE_S`
    pub const CREATE_S: Self = Self(0x00);
    /// `GUILD_INVITE_S`
    pub const INVITE_S: Self = Self(0x01);
    /// `GUILD_QUIT_S`
    pub const QUIT_S: Self = Self(0x03);
    /// `GUILD_FOUNDER_S`
    pub const FOUNDER_S: Self = Self(0x0E);
    /// `GUILD_UNK1` — triggers UI event `EVENT_GUILD_ROSTER_UPDATE`
    pub const UNK1: Self = Self(0x13);
    /// `GUILD_UNK2` — triggers UI event `EVENT_GUILD_ROSTER_UPDATE`
    pub const UNK2: Self = Self(0x14);
}

/// Why a guild command was refused (or `PLAYER_NO_MORE_IN_GUILD`, which is the success arm \
/// the client renders as a departure).
///
/// upstream: classic/src/game/Guilds/Guild.h
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GuildCommandResult(u8);

impl GuildCommandResult {
    /// The raw wire byte. The two command fields are `u32` on the wire; the caller widens.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// A code the reference's table does not name.
    #[must_use]
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }
}

impl GuildCommandResult {
    /// `ERR_PLAYER_NO_MORE_IN_GUILD`
    pub const PLAYER_NO_MORE_IN_GUILD: Self = Self(0x00);
    /// `ERR_GUILD_INTERNAL`
    pub const GUILD_INTERNAL: Self = Self(0x01);
    /// `ERR_ALREADY_IN_GUILD`
    pub const ALREADY_IN_GUILD: Self = Self(0x02);
    /// `ERR_ALREADY_IN_GUILD_S`
    pub const ALREADY_IN_GUILD_S: Self = Self(0x03);
    /// `ERR_INVITED_TO_GUILD`
    pub const INVITED_TO_GUILD: Self = Self(0x04);
    /// `ERR_ALREADY_INVITED_TO_GUILD_S`
    pub const ALREADY_INVITED_TO_GUILD_S: Self = Self(0x05);
    /// `ERR_GUILD_NAME_INVALID`
    pub const GUILD_NAME_INVALID: Self = Self(0x06);
    /// `ERR_GUILD_NAME_EXISTS_S`
    pub const GUILD_NAME_EXISTS_S: Self = Self(0x07);
    /// `ERR_GUILD_PERMISSIONS`
    pub const GUILD_PERMISSIONS: Self = Self(0x08);
    /// `ERR_GUILD_PLAYER_NOT_IN_GUILD`
    pub const GUILD_PLAYER_NOT_IN_GUILD: Self = Self(0x09);
    /// `ERR_GUILD_PLAYER_NOT_IN_GUILD_S`
    pub const GUILD_PLAYER_NOT_IN_GUILD_S: Self = Self(0x0A);
    /// `ERR_GUILD_PLAYER_NOT_FOUND_S`
    pub const GUILD_PLAYER_NOT_FOUND_S: Self = Self(0x0B);
    /// `ERR_GUILD_NOT_ALLIED`
    pub const GUILD_NOT_ALLIED: Self = Self(0x0C);
    /// `ERR_GUILD_RANK_TOO_HIGH_S`
    pub const GUILD_RANK_TOO_HIGH_S: Self = Self(0x0D);
    /// `ERR_GUILD_RANK_TOO_LOW_S`
    pub const GUILD_RANK_TOO_LOW_S: Self = Self(0x0E);
    /// `ERR_GUILD_RANKS_LOCKED`
    pub const GUILD_RANKS_LOCKED: Self = Self(0x11);
    /// `ERR_GUILD_RANK_IN_USE`
    pub const GUILD_RANK_IN_USE: Self = Self(0x12);
    /// `ERR_GUILD_IGNORING_YOU_S`
    pub const GUILD_IGNORING_YOU_S: Self = Self(0x13);
}

/// What the guild roster's event feed is being told.
///
/// upstream: classic/src/game/Guilds/Guild.h
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GuildEvent(u8);

impl GuildEvent {
    /// The raw wire byte. The two command fields are `u32` on the wire; the caller widens.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// A code the reference's table does not name.
    #[must_use]
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }
}

impl GuildEvent {
    /// `GE_PROMOTION`
    pub const PROMOTION: Self = Self(0x00);
    /// `GE_DEMOTION`
    pub const DEMOTION: Self = Self(0x01);
    /// `GE_MOTD`
    pub const MOTD: Self = Self(0x02);
    /// `GE_JOINED`
    pub const JOINED: Self = Self(0x03);
    /// `GE_LEFT`
    pub const LEFT: Self = Self(0x04);
    /// `GE_REMOVED`
    pub const REMOVED: Self = Self(0x05);
    /// `GE_LEADER_IS`
    pub const LEADER_IS: Self = Self(0x06);
    /// `GE_LEADER_CHANGED`
    pub const LEADER_CHANGED: Self = Self(0x07);
    /// `GE_DISBANDED`
    pub const DISBANDED: Self = Self(0x08);
    /// `GE_TABARDCHANGE`
    pub const TABARDCHANGE: Self = Self(0x09);
    /// `GE_UNK1` — string, string `EVENT_GUILD_ROSTER_UPDATE` tab content change?
    pub const UNK1: Self = Self(0x0A);
    /// `GE_UNK2` — `EVENT_GUILD_ROSTER_UPDATE`
    pub const UNK2: Self = Self(0x0B);
    /// `GE_SIGNED_ON` — `ERR_FRIEND_ONLINE_SS`
    pub const SIGNED_ON: Self = Self(0x0C);
    /// `GE_SIGNED_OFF` — `ERR_FRIEND_OFFLINE_S`
    pub const SIGNED_OFF: Self = Self(0x0D);
}
