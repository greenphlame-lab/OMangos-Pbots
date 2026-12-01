//! The packets `Player::SendInitialPacketsBeforeAddToMap` sends, plus the account-data digests
//! `HandlePlayerLogin` sends just before it.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_CHARACTER_LOGIN_FAILED` `0x41` | `u8` `CharLoginFailReasons` |
//! | `SMSG_SET_REST_START` `0x21E` | `u32` |
//! | `SMSG_TUTORIAL_FLAGS` `0xFD` | eight `u32`s |
//! | `SMSG_LOGIN_SETTIMESPEED` `0x42` | `u32` packed date + `f32` timescale |
//! | `SMSG_ACCOUNT_DATA_TIMES` `0x209` | eight 16-byte MD5 digests |
//! | `SMSG_INITIAL_SPELLS` `0x12A` | `u8` + `u16` count + pairs + `u16` count + cooldown records |
//! | `SMSG_ACTION_BUTTONS` `0x129` | EXACTLY 120 `u32`s |
//! | `SMSG_INITIALIZE_FACTIONS` `0x122` | `u32` 0x40 + EXACTLY 64 × (`u8` + `i32`) |
//!
//! ## Three of these are FIXED-length, and the count is not a count
//!
//! `SMSG_ACTION_BUTTONS` writes `MAX_ACTION_BUTTONS` words unconditionally, `0` for every empty
//! slot — it is not a list. `SMSG_INITIALIZE_FACTIONS` opens with a literal `uint32(0x00000040)`
//! and then writes exactly 64 rows, padding absent reputation-list slots with `(0, 0)`: the
//! leading word is a constant the client expects, not the length of what follows. And
//! `SMSG_ACCOUNT_DATA_TIMES` has no header at all, just the eight digests back to back.
//!
//! Sending a shorter list where the client expects a fixed run does not truncate one field — it
//! ends the frame early and the client reads whatever follows it in the stream.
//!
//! ## `SMSG_INITIAL_SPELLS` writes its cooldown count as a `u16`
//!
//! `cdCount` is a `uint32` variable, but the placeholder is `data << uint16(0)` and the patch is
//! `data.put<uint16>(cdCountPos, cdCount)`. Writing the count as the variable's own width would
//! push every cooldown record two bytes late.
//!
//! The spell run's second field is not a slot: the reference's own comment on `uint16(0)` is
//! "it's not slot id".
//!
//! ## The date is a bitfield, not a timestamp
//!
//! `secsToTimeBitFields` packs local time into one word:
//!
//! ```text
//! (tm_year - 100) << 24 | tm_mon << 20 | (tm_mday - 1) << 14 | tm_wday << 11 | tm_hour << 6 | tm_min
//! ```
//!
//! So the year is years-since-2000, the month is 0-based, the day-of-month is 0-based, and the
//! minute occupies the low six bits with no seconds field at all. A client handed a unix timestamp
//! here would read a date centuries out.
//!
//! `tm_wday` is Sunday-based (`0 = Sunday`), which is NOT the same convention as most Rust date
//! libraries — that conversion belongs to the caller, and [`pack_date_time`] takes the number the
//! reference's `tm` struct would have held.
//!
//! ## The timescale is a hard-coded literal
//!
//! `data << (float)0.01666667f` — one in-game minute per real second, written as a literal rather
//! than read from any config. [`REALTIME_TIMESCALE`] is that exact literal.
//!
//! ## Eight tutorial flags, always
//!
//! `for (unsigned int m_Tutorial : m_Tutorials) data << m_Tutorial;` over a fixed
//! `uint32 m_Tutorials[8]`. The reserve `4 * 8` is, unusually, the real body size.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::SendInitialPacketsBeforeAddToMap`
//! (:18060-18088); classic/src/game/Server/WorldSession.cpp `WorldSession::SendTutorialsData`
//! (:1142-1149); classic/src/shared/Util/Util.h `secsToTimeBitFields` (:42-46).

use crate::ServerOpcode;
use crate::opcodes::SMSG_CHARACTER_LOGIN_FAILED;
use crate::opcodes::{
    SMSG_ACCOUNT_DATA_TIMES, SMSG_ACTION_BUTTONS, SMSG_INITIAL_SPELLS, SMSG_INITIALIZE_FACTIONS,
};
use crate::opcodes::{SMSG_LOGIN_SETTIMESPEED, SMSG_SET_REST_START, SMSG_TUTORIAL_FLAGS};

/// `CHAR_LOGIN_DUPLICATE_CHARACTER`: a login for a second character on a session already in the
/// world. upstream: classic/src/game/Globals/SharedDefines.h `CharLoginFailReasons` (:1734)
pub const CHAR_LOGIN_DUPLICATE_CHARACTER: u8 = 0x02;
/// `CHAR_LOGIN_NO_CHARACTER`: the character could not be loaded for this account.
/// upstream: classic/src/game/Globals/SharedDefines.h `CharLoginFailReasons` (:1737)
pub const CHAR_LOGIN_NO_CHARACTER: u8 = 0x05;
/// `CHAR_LOGIN_FAILED`: a login for a character that is already in the world.
/// upstream: classic/src/game/Globals/SharedDefines.h `CharLoginFailReasons` (:1740)
pub const CHAR_LOGIN_FAILED: u8 = 0x08;

/// `SMSG_CHARACTER_LOGIN_FAILED` — the character select's refusal of a `CMSG_PLAYER_LOGIN`: one
/// `CharLoginFailReasons` byte.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp
/// `WorldSession::HandlePlayerLoginOpcode` (:588-638) and `WorldSession::HandlePlayerLogin`
/// (:719-721) — `WorldPacket data(SMSG_CHARACTER_LOGIN_FAILED, 1); data << (uint8)reason;`
#[must_use]
pub fn character_login_failed(reason: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_CHARACTER_LOGIN_FAILED, vec![reason])
}

/// The refusal a `CMSG_PLAYER_LOGIN` earns from a session that is ALREADY in the world: the
/// character asked for is in the world (its own, or anyone's) — `CHAR_LOGIN_FAILED` — or it is
/// not, which upstream reads as a second character on this session — `CHAR_LOGIN_DUPLICATE_CHARACTER`.
/// The reconnect arm (`isLogingOut()`) never applies here: this port's session stays in its
/// in-world loop until the logout completes.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandlePlayerLoginOpcode`
/// (the `if (_player)` block: `!pCurrChar` → `CHAR_LOGIN_DUPLICATE_CHARACTER`, `!isLogingOut()` →
/// `CHAR_LOGIN_FAILED`)
#[must_use]
pub fn in_world_login_refusal(requested_is_in_world: bool) -> u8 {
    if requested_is_in_world {
        CHAR_LOGIN_FAILED
    } else {
        CHAR_LOGIN_DUPLICATE_CHARACTER
    }
}

/// The number of tutorial flag words the client expects.
/// upstream: classic/src/game/Server/WorldSession.h `uint32 m_Tutorials[8]`.
pub const TUTORIAL_FLAG_WORDS: usize = 8;

/// `(float)0.01666667f` — one in-game minute per real second, the literal the reference writes.
/// upstream: classic/src/game/Entities/Player.cpp:18087.
pub const REALTIME_TIMESCALE: f32 = 0.016_666_67;

/// Packs a local wall-clock time into the word `SMSG_LOGIN_SETTIMESPEED` carries.
///
/// The arguments are the fields of the reference's `tm` struct, in its conventions:
/// `years_since_2000` is `tm_year - 100`, `month` is 0-based (`0` = January), `month_day` is
/// 0-based (`0` = the 1st), and `weekday` is Sunday-based (`0` = Sunday). There is no seconds
/// field — the minute is the finest resolution the packet carries.
///
/// upstream: classic/src/shared/Util/Util.h `secsToTimeBitFields` (:42-46).
#[must_use]
pub const fn pack_date_time(
    years_since_2000: u32,
    month: u32,
    month_day: u32,
    weekday: u32,
    hour: u32,
    minute: u32,
) -> u32 {
    (years_since_2000 << 24)
        | (month << 20)
        | (month_day << 14)
        | (weekday << 11)
        | (hour << 6)
        | minute
}

/// The number of MD5 digests `SMSG_ACCOUNT_DATA_TIMES` carries — one per account-data block.
/// upstream: `NUM_ACCOUNT_DATA_TYPES`.
pub const ACCOUNT_DATA_BLOCKS: usize = 8;

/// The length of one such digest.
pub const ACCOUNT_DATA_DIGEST: usize = 16;

/// The number of action-bar slots `SMSG_ACTION_BUTTONS` always writes.
/// upstream: classic/src/game/Entities/Player.h:183 `MAX_ACTION_BUTTONS`.
pub const MAX_ACTION_BUTTONS: usize = 120;

/// The number of reputation-list rows `SMSG_INITIALIZE_FACTIONS` always writes, and the value of
/// its leading word. upstream: classic/src/game/Reputation/ReputationMgr.cpp (:199-227).
pub const REPUTATION_LIST_ROWS: usize = 64;

/// One persisted cooldown, as `SMSG_INITIAL_SPELLS` reports it at login.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendInitialSpells` (:3012-3016).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CooldownRecord {
    /// The spell on cooldown.
    pub spell: u16,
    /// The item that cast it, or `0`.
    pub item: u16,
    /// The spell's category, or `0`.
    pub category: u16,
    /// Milliseconds left on the spell's own cooldown.
    pub spell_ms: u32,
    /// Milliseconds left on the category cooldown. A permanent (item) cooldown sets the
    /// `0x8000_0000` bit here and writes `1` in `spell_ms`.
    pub category_ms: u32,
}

/// `SMSG_ACCOUNT_DATA_TIMES` — the per-block MD5 digests the client compares against its own
/// cached UI config to decide which blocks to re-upload.
///
/// No header, no count: eight 16-byte digests back to back, in type order, with sixteen zero bytes
/// where the block is empty.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendAccountDataTimes`
/// (:1096-1115).
#[must_use]
pub fn account_data_times(
    digests: &[[u8; ACCOUNT_DATA_DIGEST]; ACCOUNT_DATA_BLOCKS],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(ACCOUNT_DATA_BLOCKS * ACCOUNT_DATA_DIGEST);
    for digest in digests {
        body.extend_from_slice(digest);
    }
    (SMSG_ACCOUNT_DATA_TIMES, body)
}

/// `SMSG_ACTION_BUTTONS` — the whole bar, always 120 words. See the module doc.
///
/// Each word is the packed form `CMSG_SET_ACTION_BUTTON` sends: action in the low 24 bits, type in
/// the high 8.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendInitialActionButtons` (:5900-5915).
#[must_use]
pub fn action_buttons(buttons: &[u32; MAX_ACTION_BUTTONS]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(MAX_ACTION_BUTTONS * 4);
    for button in buttons {
        body.extend_from_slice(&button.to_le_bytes());
    }
    (SMSG_ACTION_BUTTONS, body)
}

/// `SMSG_INITIALIZE_FACTIONS` — the reputation pane, always 64 rows. See the module doc.
///
/// `standing` is the EARNED standing; the client adds the `Faction.dbc` base itself.
///
/// upstream: classic/src/game/Reputation/ReputationMgr.cpp `ReputationMgr::SendInitialReputations`
/// (:197-230).
#[must_use]
pub fn initialize_factions(rows: &[(u8, i32); REPUTATION_LIST_ROWS]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + REPUTATION_LIST_ROWS * 5);
    // A literal, not a count: the reference writes `uint32(0x00000040)` and then always 64 rows.
    let leading = u32::try_from(REPUTATION_LIST_ROWS).unwrap_or(0);
    body.extend_from_slice(&leading.to_le_bytes());
    for &(flags, standing) in rows {
        body.push(flags);
        body.extend_from_slice(&standing.to_le_bytes());
    }
    (SMSG_INITIALIZE_FACTIONS, body)
}

/// `SMSG_INITIAL_SPELLS` — the spellbook, and the cooldowns still running on it.
///
/// The trailing `u16` after each spell id is not a slot; see the module doc. The cooldown count is
/// a `u16` even though the reference counts into a `uint32`.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendInitialSpells` (:2955-3022).
#[must_use]
pub fn initial_spells(spells: &[u16], cooldowns: &[CooldownRecord]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(1 + 2 + spells.len() * 4 + 2 + cooldowns.len() * 14);
    body.push(0);
    body.extend_from_slice(
        &u16::try_from(spells.len())
            .unwrap_or(u16::MAX)
            .to_le_bytes(),
    );
    for &spell in spells {
        body.extend_from_slice(&spell.to_le_bytes());
        // "it's not slot id" — the reference's own comment on this word.
        body.extend_from_slice(&0_u16.to_le_bytes());
    }
    body.extend_from_slice(
        &u16::try_from(cooldowns.len())
            .unwrap_or(u16::MAX)
            .to_le_bytes(),
    );
    for cooldown in cooldowns {
        body.extend_from_slice(&cooldown.spell.to_le_bytes());
        body.extend_from_slice(&cooldown.item.to_le_bytes());
        body.extend_from_slice(&cooldown.category.to_le_bytes());
        body.extend_from_slice(&cooldown.spell_ms.to_le_bytes());
        body.extend_from_slice(&cooldown.category_ms.to_le_bytes());
    }
    (SMSG_INITIAL_SPELLS, body)
}

/// `SMSG_SET_REST_START` — the first packet of the before-add block.
///
/// The reference writes a literal `uint32(0)` under the comment *"unknown, may be rest state time
/// or experience"*, so the field is taken rather than baked in: it is a word whose meaning the
/// reference itself does not claim to know.
///
/// upstream: classic/src/game/Entities/Player.cpp (:18060-18062).
#[must_use]
pub fn set_rest_start(rest_state: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SET_REST_START, rest_state.to_le_bytes().to_vec())
}

/// `SMSG_TUTORIAL_FLAGS` — the eight words of tutorial-completion bits.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendTutorialsData`
/// (:1144-1148).
#[must_use]
pub fn tutorial_flags(flags: &[u32; TUTORIAL_FLAG_WORDS]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 * TUTORIAL_FLAG_WORDS);
    for word in flags {
        body.extend_from_slice(&word.to_le_bytes());
    }
    (SMSG_TUTORIAL_FLAGS, body)
}

/// `SMSG_LOGIN_SETTIMESPEED` — the packed date and the clock rate, closing the before-add block.
///
/// `packed_date` comes from [`pack_date_time`]; see the module doc for why it is not a timestamp.
///
/// upstream: classic/src/game/Entities/Player.cpp (:18085-18088).
#[must_use]
pub fn login_set_time_speed(packed_date: u32, timescale: f32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&packed_date.to_le_bytes());
    body.extend_from_slice(&timescale.to_le_bytes());
    (SMSG_LOGIN_SETTIMESPEED, body)
}

#[cfg(test)]
mod tests {
    /// `SMSG_CHARACTER_LOGIN_FAILED` is the one reason byte, and a session already in the world is
    /// refused `CHAR_LOGIN_FAILED` (8) for a character in the world, `CHAR_LOGIN_DUPLICATE_CHARACTER`
    /// (2) otherwise.
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandlePlayerLoginOpcode`
    #[test]
    fn a_refused_login_names_its_reason() {
        let (opcode, body) = super::character_login_failed(super::CHAR_LOGIN_NO_CHARACTER);
        assert_eq!(opcode, 0x0041);
        assert_eq!(body, vec![5]);
        assert_eq!(super::in_world_login_refusal(true), 8);
        assert_eq!(super::in_world_login_refusal(false), 2);
    }

    /// The three FIXED-length bodies are fixed regardless of how much the caller supplies.
    ///
    /// This is the trap the module doc names: a short list where the client expects a fixed run
    /// does not truncate one field, it ends the frame early and the client reads whatever follows
    /// in the stream. So the sizes are asserted against numbers derived from `Opcodes.h`'s
    /// neighbours rather than from these builders' own constants.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `SendInitialActionButtons` (:5904-5912),
    /// classic/src/game/Reputation/ReputationMgr.cpp `SendInitialReputations` (:199-227),
    /// classic/src/game/Server/WorldSession.cpp `SendAccountDataTimes` (:1098-1114)
    #[test]
    fn the_fixed_length_bodies_do_not_shrink() {
        // Arrange: one non-zero entry each, everything else default.
        let mut buttons = [0_u32; MAX_ACTION_BUTTONS];
        if let Some(slot) = buttons.get_mut(3) {
            *slot = 0x8100_02BB; // type 0x81, action 0x0002BB
        }
        let mut rows = [(0_u8, 0_i32); REPUTATION_LIST_ROWS];
        if let Some(slot) = rows.get_mut(1) {
            *slot = (0x08, -42);
        }
        let mut digests = [[0_u8; ACCOUNT_DATA_DIGEST]; ACCOUNT_DATA_BLOCKS];
        if let Some(slot) = digests.get_mut(2) {
            *slot = [0xAB; ACCOUNT_DATA_DIGEST];
        }

        // Act
        let (buttons_opcode, buttons_body) = action_buttons(&buttons);
        let (factions_opcode, factions_body) = initialize_factions(&rows);
        let (digest_opcode, digest_body) = account_data_times(&digests);

        // Assert: 120 words, 4 + 64 * 5 bytes, and 8 * 16 bytes — every time.
        assert_eq!(u16::from(buttons_opcode), 0x0129, "Opcodes.h:335");
        assert_eq!(buttons_body.len(), 480, "120 buttons x 4 bytes, always");
        assert_eq!(
            buttons_body.get(12..16),
            Some(&0x8100_02BB_u32.to_le_bytes()[..])
        );
        assert_eq!(
            buttons_body.get(16..20),
            Some(&[0, 0, 0, 0][..]),
            "and zeros after"
        );

        assert_eq!(u16::from(factions_opcode), 0x0122, "Opcodes.h:328");
        assert_eq!(
            factions_body.len(),
            4 + 64 * 5,
            "the leading word plus 64 rows"
        );
        assert_eq!(
            factions_body.get(..4),
            Some(&64_u32.to_le_bytes()[..]),
            "a literal 0x40, not a count of what follows",
        );
        // Row 1 begins at 4 + 5: one flag byte then a SIGNED standing.
        assert_eq!(factions_body.get(9), Some(&0x08));
        assert_eq!(
            factions_body.get(10..14),
            Some(&(-42_i32).to_le_bytes()[..])
        );

        assert_eq!(u16::from(digest_opcode), 0x0209, "Opcodes.h:559");
        assert_eq!(digest_body.len(), 128, "eight digests, no header");
        assert_eq!(
            digest_body.get(32..48),
            Some(&[0xAB; 16][..]),
            "block 2 in place"
        );
        assert_eq!(
            digest_body.get(48..64),
            Some(&[0; 16][..]),
            "and zeros around it"
        );
    }

    /// `SMSG_INITIAL_SPELLS` — the two counts, and the `u16` one that a `uint32` variable hides.
    ///
    /// `cdCount` is a `uint32` in the reference but its placeholder is `data << uint16(0)` and the
    /// patch is `put<uint16>`; writing it as four bytes would push every cooldown record two bytes
    /// late. The spell run's trailing word is not a slot — the reference's own comment on it is
    /// "it's not slot id".
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendInitialSpells` (:2955-3022).
    #[test]
    fn the_spellbook_counts_are_both_u16() {
        // Arrange / Act
        let (opcode, body) = initial_spells(
            &[133, 168],
            &[CooldownRecord {
                spell: 8690,
                item: 6948,
                category: 0,
                spell_ms: 3_600_000,
                category_ms: 0,
            }],
        );

        // Assert: byte for byte.
        let mut want = vec![0_u8];
        want.extend_from_slice(&2_u16.to_le_bytes()); // spell count
        want.extend_from_slice(&133_u16.to_le_bytes());
        want.extend_from_slice(&0_u16.to_le_bytes()); // "it's not slot id"
        want.extend_from_slice(&168_u16.to_le_bytes());
        want.extend_from_slice(&0_u16.to_le_bytes());
        want.extend_from_slice(&1_u16.to_le_bytes()); // cooldown count, a u16
        want.extend_from_slice(&8690_u16.to_le_bytes());
        want.extend_from_slice(&6948_u16.to_le_bytes());
        want.extend_from_slice(&0_u16.to_le_bytes());
        want.extend_from_slice(&3_600_000_u32.to_le_bytes());
        want.extend_from_slice(&0_u32.to_le_bytes());
        assert_eq!(u16::from(opcode), 0x012A, "Opcodes.h:336");
        assert_eq!(body, want);
        assert_eq!(body.len(), 1 + 2 + 2 * 4 + 2 + 14);

        // An empty book is a leading zero byte and two zero counts, not an empty body.
        assert_eq!(initial_spells(&[], &[]).1, vec![0, 0, 0, 0, 0]);
    }

    use super::*;

    /// The date bitfield, packed by hand from the reference's shift expression.
    ///
    /// Wednesday 10 June 2026, 12:00 — `tm_year - 100` is 126, `tm_mon` is 5 (June, 0-based),
    /// `tm_mday - 1` is 9, `tm_wday` is 3 (Wednesday, Sunday-based).
    ///
    /// Each field is checked at its own shift as well as in the assembled word: the shifts are
    /// 24/20/14/11/6/0 and are NOT evenly spaced, so an off-by-one on any of them still yields a
    /// plausible-looking date.
    ///
    /// upstream: classic/src/shared/Util/Util.h (:45).
    #[test]
    fn the_date_word_matches_the_reference_shifts() {
        let packed = pack_date_time(126, 5, 9, 3, 12, 0);

        assert_eq!(packed >> 24, 126, "years since 2000");
        assert_eq!((packed >> 20) & 0xF, 5, "month, 0-based");
        assert_eq!((packed >> 14) & 0x3F, 9, "day of month, 0-based");
        assert_eq!((packed >> 11) & 0x7, 3, "weekday, Sunday-based");
        assert_eq!((packed >> 6) & 0x1F, 12, "hour");
        assert_eq!(packed & 0x3F, 0, "minute — the low six bits, no seconds");
        assert_eq!(
            packed,
            (126 << 24) | (5 << 20) | (9 << 14) | (3 << 11) | (12 << 6)
        );
    }

    /// The clock packet is the word then the rate — eight bytes, the reference's own reserve.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp (:18085-18087).
    #[test]
    fn the_clock_packet_is_the_date_then_the_rate() {
        let packed = pack_date_time(126, 5, 9, 3, 12, 0);
        let (opcode, body) = login_set_time_speed(packed, REALTIME_TIMESCALE);

        assert_eq!(u16::from(opcode), 0x0042);
        let mut want = packed.to_le_bytes().to_vec();
        want.extend_from_slice(&REALTIME_TIMESCALE.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 4 + 4);
    }

    /// Eight tutorial words, and the reserve is for once the body size.
    ///
    /// upstream: classic/src/game/Server/WorldSession.cpp (:1144).
    #[test]
    fn the_tutorial_flags_are_eight_words() {
        let flags = [1_u32, 2, 3, 4, 5, 6, 7, 8];
        let (opcode, body) = tutorial_flags(&flags);

        assert_eq!(u16::from(opcode), 0x00FD);
        assert_eq!(body.len(), 4 * 8, "the reserve IS the size here");
        assert_eq!(body.get(..4), Some(&1_u32.to_le_bytes()[..]));
        assert_eq!(body.get(28..), Some(&8_u32.to_le_bytes()[..]));
    }

    /// The rest-state opener is one word, and its value is the caller's.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp (:18060-18061).
    #[test]
    fn the_rest_start_is_one_word() {
        let (opcode, body) = set_rest_start(0);
        assert_eq!(u16::from(opcode), 0x021E);
        assert_eq!(body, 0_u32.to_le_bytes().to_vec());
    }
}
