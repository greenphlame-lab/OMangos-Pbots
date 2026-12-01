//! The two wire codes a duel's end and a quest share carry.
//!
//! Newtypes over the byte, like every other code this port sends — see
//! [`crate::spells::CastFailure`] for why.
//!
//! upstream: classic/src/game/Entities/Player.h `DuelCompleteType` (:652-656);
//! classic/src/game/Quests/QuestDef.h `QuestShareMessages` (:58-69)

/// How a duel ended, as `SMSG_DUEL_WINNER`'s `reason` byte.
///
/// upstream: classic/src/game/Entities/Player.h `DuelCompleteType`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DuelEnd(u8);

impl DuelEnd {
    /// `DUEL_INTERRUPTED` — neither side won (the duel was cancelled).
    pub const INTERRUPTED: Self = Self(0);
    /// `DUEL_WON` — the loser yielded or was beaten down.
    pub const WON: Self = Self(1);
    /// `DUEL_FLED` — the loser left the duel area.
    pub const FLED: Self = Self(2);

    /// The raw byte, for the packet builder.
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

/// What a `MSG_QUEST_PUSH_RESULT` tells the sharer about one recipient.
///
/// upstream: classic/src/game/Quests/QuestDef.h `QuestShareMessages`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QuestPushResult(u8);

impl QuestPushResult {
    /// `QUEST_PARTY_MSG_SHARING_QUEST` — `ERR_QUEST_PUSH_SUCCESS_S`.
    pub const SHARING_QUEST: Self = Self(0);
    /// `QUEST_PARTY_MSG_CANT_TAKE_QUEST` — `ERR_QUEST_PUSH_INVALID_S`.
    pub const CANT_TAKE_QUEST: Self = Self(1);
    /// `QUEST_PARTY_MSG_ACCEPT_QUEST` — `ERR_QUEST_PUSH_ACCEPTED_S`.
    pub const ACCEPT_QUEST: Self = Self(2);
    /// `QUEST_PARTY_MSG_DECLINE_QUEST` — `ERR_QUEST_PUSH_DECLINED_S`.
    pub const DECLINE_QUEST: Self = Self(3);
    /// `QUEST_PARTY_MSG_TOO_FAR` — removed in 3.x, live in 1.12.
    pub const TOO_FAR: Self = Self(4);
    /// `QUEST_PARTY_MSG_BUSY` — `ERR_QUEST_PUSH_BUSY_S`.
    pub const BUSY: Self = Self(5);
    /// `QUEST_PARTY_MSG_LOG_FULL` — `ERR_QUEST_PUSH_LOG_FULL_S`.
    pub const LOG_FULL: Self = Self(6);
    /// `QUEST_PARTY_MSG_HAVE_QUEST` — `ERR_QUEST_PUSH_ONQUEST_S`.
    pub const HAVE_QUEST: Self = Self(7);
    /// `QUEST_PARTY_MSG_FINISH_QUEST` — `ERR_QUEST_PUSH_ALREADY_DONE_S`.
    pub const FINISH_QUEST: Self = Self(8);

    /// The raw byte, for the packet builder.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// A code the reference's table does not name. The reference reads this field back with a
    /// plain `uint8` and relays it unvalidated, so the client can and does send others.
    #[must_use]
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }
}
