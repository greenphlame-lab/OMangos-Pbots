//! `SMSG_RAID_INSTANCE_MESSAGE` — the raid **global reset** notice.
//!
//! Every raid map in 1.12 resets on a shared wall-clock schedule: not per copy, but per *map*, so
//! Molten Core's every instance falls at the same instant. This is the packet that tells a raider
//! about it, and the client renders it as one of four sentences chosen by the `type` word:
//!
//! | `type` | client text |
//! |---|---|
//! | [`RAID_INSTANCE_WARNING_HOURS`] | `WARNING! %s is scheduled to reset in %d hour(s).` |
//! | [`RAID_INSTANCE_WARNING_MIN`] | `WARNING! %s is scheduled to reset in %d minute(s)!` |
//! | [`RAID_INSTANCE_WARNING_MIN_SOON`] | `WARNING! %s is scheduled to reset in %d minute(s). Please exit the zone or you will be returned to your bind location!` |
//! | [`RAID_INSTANCE_WELCOME`] | `Welcome to %s. This raid instance is scheduled to reset in %s.` |
//!
//! The wire shape, transcribed from the reference's `<<` sequence:
//!
//! ```text
//! u32 type       // one of the four constants below
//! u32 map        // the raid map the notice is about
//! u32 time_left  // SECONDS until the global reset — not milliseconds
//! ```
//!
//! The server never picks the `type` freely: it is a pure function of `time_left`, which is why
//! [`raid_instance_message_type`] exists and every caller goes through it.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::SendInstanceResetWarning` (:18215-18232)
//! + classic/src/game/Entities/Player.h:637-641 (the type enum)

/// `WARNING! %s is scheduled to reset in %d hour(s).` — more than 15 minutes left, up to an hour.
/// upstream: classic/src/game/Entities/Player.h:638 `RAID_INSTANCE_WARNING_HOURS`.
pub const RAID_INSTANCE_WARNING_HOURS: u32 = 1;

/// `WARNING! %s is scheduled to reset in %d minute(s)!` — between 5 and 15 minutes left.
/// upstream: classic/src/game/Entities/Player.h:639 `RAID_INSTANCE_WARNING_MIN`.
pub const RAID_INSTANCE_WARNING_MIN: u32 = 2;

/// `WARNING! %s is scheduled to reset in %d minute(s). Please exit the zone or you will be returned
/// to your bind location!` — five minutes or less. The only one of the four that warns about the
/// eviction itself.
/// upstream: classic/src/game/Entities/Player.h:640 `RAID_INSTANCE_WARNING_MIN_SOON`.
pub const RAID_INSTANCE_WARNING_MIN_SOON: u32 = 3;

/// `Welcome to %s. This raid instance is scheduled to reset in %s.` — more than an hour left.
///
/// **Unreachable from the reset warning ladder**, and deliberately so: the earliest rung of that
/// ladder fires at exactly one hour before the reset, and by the time it is processed `time_left`
/// has already fallen *below* 3600, so the `> 3600` test never passes there. The only path that
/// reaches this arm is the zone-in notice — `HandleMoveWorldportAckOpcode` sending the whole
/// remaining lockout to a raider who just walked through the portal — which is exactly the sentence
/// the client renders for it.
///
/// upstream: classic/src/game/Entities/Player.h:641 `RAID_INSTANCE_WELCOME`.
pub const RAID_INSTANCE_WELCOME: u32 = 4;

/// Which of the four sentences `time_left` seconds selects.
///
/// Every boundary in the reference is a strict `>` on the *upper* arm, so each round number falls to
/// the arm below it: exactly 3600 seconds reads `WARNING_HOURS`, not `WELCOME`, and exactly 900
/// reads `WARNING_MIN`, not `WARNING_HOURS`. Transcribed as written rather than tidied — each
/// boundary decides which sentence a raider sees, and the ladder fires on exactly these numbers.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendInstanceResetWarning` (:18215-18227)
#[must_use]
pub fn raid_instance_message_type(time_left_secs: u32) -> u32 {
    if time_left_secs > 3600 {
        RAID_INSTANCE_WELCOME
    } else if time_left_secs > 900 {
        // `time > 900 && time <= 3600` — the `<= 3600` half is already established by the arm above.
        RAID_INSTANCE_WARNING_HOURS
    } else if time_left_secs > 300 {
        // `time > 300 && time <= 900`.
        RAID_INSTANCE_WARNING_MIN
    } else {
        RAID_INSTANCE_WARNING_MIN_SOON
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ladder's four boundaries, each pinned on both sides. These decide which sentence a raider
    /// reads, and every one of them is a `>` in the reference that a `>=` would silently shift.
    #[test]
    fn the_notice_type_follows_the_seconds_remaining() {
        // Arrange / Act / Assert: above an hour is the welcome, exactly an hour is already "hours".
        assert_eq!(raid_instance_message_type(3601), RAID_INSTANCE_WELCOME);
        assert_eq!(
            raid_instance_message_type(3600),
            RAID_INSTANCE_WARNING_HOURS
        );
        // Exactly fifteen minutes is still "hours"; a second under is "minutes".
        assert_eq!(raid_instance_message_type(901), RAID_INSTANCE_WARNING_HOURS);
        assert_eq!(raid_instance_message_type(900), RAID_INSTANCE_WARNING_MIN);
        // Exactly five minutes is still "minutes"; a second under is the eviction warning.
        assert_eq!(raid_instance_message_type(301), RAID_INSTANCE_WARNING_MIN);
        assert_eq!(
            raid_instance_message_type(300),
            RAID_INSTANCE_WARNING_MIN_SOON
        );
        // The last rung fires one minute out, and zero is still a real notice, not a silence.
        assert_eq!(
            raid_instance_message_type(60),
            RAID_INSTANCE_WARNING_MIN_SOON
        );
        assert_eq!(
            raid_instance_message_type(0),
            RAID_INSTANCE_WARNING_MIN_SOON
        );
    }
}
