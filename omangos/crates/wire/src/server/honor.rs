//! The two PvP honor packets: the kill credit toast and the inspect sheet.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `SMSG_PVP_CREDIT` `0x28C` | out | `u32` honor + `u64` victim + `u32` victim rank |
//! | `MSG_INSPECT_HONOR_STATS` `0x2D6` | out | `u64` guid + `u8` bar + ten `u32` + `u8` rank |
//!
//! ## The honor award is written as a `uint32` and read as signed
//!
//! `data << uint32(type == DISHONORABLE ? -honor : honor)` — the reference negates first and then
//! casts the negative through an unsigned write, so a dishonorable award reaches the wire as a
//! two's-complement pattern the client reads back as a negative number. This builder takes an
//! `i32` and writes its little-endian bytes, which is the same four bytes; taking a `u32` would
//! push the negation onto every caller.
//!
//! ## The inspect sheet is exactly fifty bytes, and its reserve says so
//!
//! `(8 + 1 + 4 + 4 + 4 + 4 + 4 + 4 + 4 + 4 + 4 + 4 + 1)` — the one packet in this migration whose
//! reserve is an honest byte count, written out term by term. Ten `u32` counters sit between two
//! single bytes, so a width mistake anywhere in the middle keeps the packet well-formed and shifts
//! every later counter by four.
//!
//! Two of those counters are not what their names suggest:
//!
//! * `PLAYER_FIELD_SESSION_KILLS` is **two `u16`s in one word** — today's honorable kills in the
//!   low half, dishonorable in the high half. The reference writes the packed field verbatim.
//! * The three contribution fields are `u32` descriptor slots holding what this port keeps as
//!   floats. The narrowing belongs to the caller; this builder takes the words.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::AddHonorCP` (:6703-6720);
//! classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleInspectHonorStatsOpcode`
//! (:942-988).

use crate::ServerOpcode;
use crate::opcodes::{MSG_INSPECT_HONOR_STATS, SMSG_PVP_CREDIT};

/// One inspected player's honor sheet, in the descriptor words the reference writes.
///
/// Every field is the raw `u32` from a `PLAYER_FIELD_*` slot — no interpretation, per the wire
/// rule. `world-core` owns the floats, the rank tables and the packing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HonorSheet {
    /// `PLAYER_FIELD_BYTES2` byte 0 — the rank-progress bar.
    pub rank_bar: u8,
    /// `PLAYER_FIELD_SESSION_KILLS`: today's honorable kills in the low `u16`, dishonorable in the
    /// high one. Already packed by the caller, exactly as the descriptor holds it.
    pub session_kills: u32,
    /// `PLAYER_FIELD_YESTERDAY_KILLS`.
    pub yesterday_kills: u32,
    /// `PLAYER_FIELD_LAST_WEEK_KILLS`.
    pub last_week_kills: u32,
    /// `PLAYER_FIELD_THIS_WEEK_KILLS`.
    pub this_week_kills: u32,
    /// `PLAYER_FIELD_LIFETIME_HONORABLE_KILLS`.
    pub lifetime_honorable_kills: u32,
    /// `PLAYER_FIELD_LIFETIME_DISHONORABLE_KILLS`.
    pub lifetime_dishonorable_kills: u32,
    /// `PLAYER_FIELD_YESTERDAY_CONTRIBUTION`.
    pub yesterday_contribution: u32,
    /// `PLAYER_FIELD_LAST_WEEK_CONTRIBUTION`.
    pub last_week_contribution: u32,
    /// `PLAYER_FIELD_THIS_WEEK_CONTRIBUTION`.
    pub this_week_contribution: u32,
    /// `PLAYER_FIELD_LAST_WEEK_RANK` — the previous week's standing position.
    pub last_week_standing: u32,
    /// `GetHonorHighestRankInfo().visualRank`, written as a trailing `uint8`.
    pub highest_visual_rank: u8,
}

/// `SMSG_PVP_CREDIT` — the honor toast after a kill.
///
/// A dishonorable award passes a negative `honor`; see the module doc for why the reference's
/// `uint32` write and this `i32` produce the same four bytes.
///
/// The victim guid is `0` when the victim is the player itself (`if (victim == this) data <<
/// uint64(0);`), which is the caller's decision, not this builder's.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::AddHonorCP` (:6703-6710).
#[must_use]
pub fn pvp_credit(honor: i32, victim: u64, victim_rank: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&honor.to_le_bytes());
    body.extend_from_slice(&victim.to_le_bytes());
    body.extend_from_slice(&victim_rank.to_le_bytes());
    (SMSG_PVP_CREDIT, body)
}

/// `MSG_INSPECT_HONOR_STATS` — the inspected player's PvP sheet, fifty bytes exactly.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp
/// `WorldSession::HandleInspectHonorStatsOpcode` (:961-985).
#[must_use]
pub fn inspect_honor_stats(guid: u64, sheet: &HonorSheet) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(50);
    body.extend_from_slice(&guid.to_le_bytes());
    body.push(sheet.rank_bar);
    for word in [
        sheet.session_kills,
        sheet.yesterday_kills,
        sheet.last_week_kills,
        sheet.this_week_kills,
        sheet.lifetime_honorable_kills,
        sheet.lifetime_dishonorable_kills,
        sheet.yesterday_contribution,
        sheet.last_week_contribution,
        sheet.this_week_contribution,
        sheet.last_week_standing,
    ] {
        body.extend_from_slice(&word.to_le_bytes());
    }
    body.push(sheet.highest_visual_rank);
    (MSG_INSPECT_HONOR_STATS, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dishonorable award is negative on the wire, and the guid follows it whole.
    ///
    /// Expected bytes written from `Player::AddHonorCP` (:6703-6710), not from this builder.
    ///
    /// The signedness is the risk: `-100` through a `u32` is `4_294_967_196`, which is a
    /// well-formed word the client renders as an enormous honor gain.
    #[test]
    fn a_dishonorable_credit_is_negative_on_the_wire() {
        let (opcode, body) = pvp_credit(-100, 0x1122_3344_5566_7788, 7);

        assert_eq!(u16::from(opcode), 0x028C);
        assert_eq!(
            body,
            vec![
                0x9C, 0xFF, 0xFF, 0xFF, // i32 -100
                0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, // u64 victim guid
                0x07, 0x00, 0x00, 0x00, // u32 victim rank
            ]
        );
        assert_eq!(body.len(), 4 + 8 + 4, "the reference's own reserve");
    }

    /// The sheet is fifty bytes: a guid, a byte, ten words, a byte.
    ///
    /// Ten same-width counters in a row is the shape where a dropped or duplicated field stays
    /// well-formed and shifts everything after it, so each one is checked at its own offset —
    /// computed from the reference's field order, not from this builder.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:961-985).
    #[test]
    fn the_inspect_sheet_is_fifty_bytes_in_the_reference_field_order() {
        // Arrange: every counter distinct, so a transposition cannot pass.
        let sheet = HonorSheet {
            rank_bar: 0x5A,
            session_kills: 3 | (1 << 16), // 3 honorable, 1 dishonorable today
            yesterday_kills: 7,
            last_week_kills: 11,
            this_week_kills: 5,
            lifetime_honorable_kills: 123,
            lifetime_dishonorable_kills: 4,
            yesterday_contribution: 250,
            last_week_contribution: 999,
            this_week_contribution: 60,
            last_week_standing: 42,
            highest_visual_rank: 9,
        };

        // Act
        let (opcode, body) = inspect_honor_stats(0x1122_3344_5566_7788, &sheet);

        // Assert
        assert_eq!(u16::from(opcode), 0x02D6);
        assert_eq!(body.len(), 50, "8 + 1 + 10*4 + 1");
        assert_eq!(
            body.get(..8),
            Some(&0x1122_3344_5566_7788_u64.to_le_bytes()[..])
        );
        assert_eq!(
            body.get(8),
            Some(&0x5A),
            "the rank bar sits between the guid and the words"
        );

        let words = [3 | (1 << 16), 7_u32, 11, 5, 123, 4, 250, 999, 60, 42];
        for (i, want) in words.into_iter().enumerate() {
            let at = 9 + i * 4;
            assert_eq!(
                body.get(at..at + 4),
                Some(&want.to_le_bytes()[..]),
                "word {i} at offset {at}",
            );
        }
        assert_eq!(body.last(), Some(&9), "the highest visual rank closes it");
    }

    /// Today's kills are two `u16`s sharing one word — honorable low, dishonorable high.
    ///
    /// upstream: `PLAYER_FIELD_SESSION_KILLS`, written verbatim by the handler.
    #[test]
    fn todays_kills_ride_packed_two_per_word() {
        let sheet = HonorSheet {
            session_kills: 3 | (1 << 16),
            ..HonorSheet::default()
        };
        let (_, body) = inspect_honor_stats(0, &sheet);
        assert_eq!(body.get(9..11), Some(&3_u16.to_le_bytes()[..]), "honorable");
        assert_eq!(
            body.get(11..13),
            Some(&1_u16.to_le_bytes()[..]),
            "dishonorable"
        );
    }
}
