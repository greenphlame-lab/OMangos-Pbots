//! The character-select screen's four answers: the roster, and the create / delete / rename
//! results.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_CHAR_CREATE` `0x3A` | `u8` result |
//! | `SMSG_CHAR_ENUM` `0x3B` | `u8` count + one block per character |
//! | `SMSG_CHAR_DELETE` `0x3C` | `u8` result |
//! | `SMSG_CHAR_RENAME` `0x2C8` | `u8` result (+ `u64` guid + the new name, on success only) |
//!
//! ## Three of the four are a single byte, and one of those three sometimes is not
//!
//! `SMSG_CHAR_CREATE` and `SMSG_CHAR_DELETE` are always `WorldPacket data(OP, 1); data <<
//! uint8(result);`. `SMSG_CHAR_RENAME` is too — on all four of its failure paths — but its
//! SUCCESS path is `1 + 8 + (newname.size() + 1)`: the result byte, the renamed character's FULL
//! guid, and the new name. A caller that answered success with the bare byte would leave the
//! client showing the old name, so the two shapes are separate builders here.
//!
//! ## The roster's count is a `u8`, and the blocks are opaque to this layer
//!
//! `Player::BuildEnumData` fills one block per character from validated database rows — race,
//! class, area, map, twenty equipment slots, and a pet block for a live Hunter or Warlock. That is
//! a gameplay read, not a wire decision, so the blocks arrive here already serialized and this
//! builder only writes the count and concatenates them.
//!
//! Note the 20th equipment block: `Player::BuildEnumData` emits `slot < BAG_START + 1` blocks, so
//! the last one carries the first equipped BAG's display id and inventory type. The
//! `wow_world_messages` `Character` model fixes the array at 19 and hard-codes the 20th to zero,
//! which is why the block is built outside that model.
//!
//! upstream: classic/src/game/Entities/CharacterHandler.cpp
//! `WorldSession::HandleCharCreateOpcode` (:347), `HandleCharDeleteOpcode` (:543, :575),
//! `WorldSession::HandleChangePlayerNameOpcodeCallBack` (:1160-1229),
//! `WorldSession::HandleCharEnumOpcode`; the blocks are `Player::BuildEnumData`.

use crate::ServerOpcode;
use crate::opcodes::{SMSG_CHAR_CREATE, SMSG_CHAR_DELETE, SMSG_CHAR_ENUM, SMSG_CHAR_RENAME};

/// `RESPONSE_SUCCESS` — the rename result byte that turns the short body into the long one.
/// upstream: classic/src/game/Globals/SharedDefines.h `ResponseCodes`.
pub const RESPONSE_SUCCESS: u8 = 0x00;

/// The `ResponseCodes` values `SMSG_CHAR_CREATE` and `SMSG_CHAR_DELETE` answer with.
///
/// Written out here as the 0x2D..0x3A run rather than only the ones this server sends, because the
/// run is the evidence. `SharedDefines.h` gives `CHAR_CREATE_DISABLED = 0x3A`, which is the ONE
/// value in that whole span it disagrees with `wow_world_base`'s independent transcription on —
/// and `0x3A` is already `CHAR_DELETE_FAILED`, while `0x32` (the sequential slot the reference
/// leaves empty) is exactly where the other table puts it. The reference's own table carries
/// `/// UNSURE` markers three lines below, gives `CHAR_CREATE_SERVER_QUEUE` and
/// `CHAR_CREATE_ONLY_EXISTING` the same placeholder `0x30`, and has the entire `CHAR_LOGIN_*`
/// block commented out. So `0x32` is what this server sends and has always sent, and the
/// disagreement is on the record in `docs/porting/WIRE_MIGRATION.md` pending a client capture.
///
/// A byte newtype, not an enum: the reference's table has genuine ALIASES —
/// `CHAR_DELETE_FAILED`, `CHAR_DELETE_FAILED_LOCKED_FOR_TRANSFER` and
/// `CHAR_DELETE_FAILED_GUILD_LEADER` are all `0x3A` — which no Rust enum can hold.
///
/// upstream: classic/src/game/Globals/SharedDefines.h `enum ResponseCodes` (:1797-1814)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResponseCode(u8);

impl ResponseCode {
    /// `CHAR_CREATE_IN_PROGRESS`.
    pub const CHAR_CREATE_IN_PROGRESS: Self = Self(0x2D);
    /// `CHAR_CREATE_SUCCESS`.
    pub const CHAR_CREATE_SUCCESS: Self = Self(0x2E);
    /// `CHAR_CREATE_ERROR`.
    pub const CHAR_CREATE_ERROR: Self = Self(0x2F);
    /// `CHAR_CREATE_FAILED`.
    pub const CHAR_CREATE_FAILED: Self = Self(0x30);
    /// `CHAR_CREATE_NAME_IN_USE`.
    pub const CHAR_CREATE_NAME_IN_USE: Self = Self(0x31);
    /// `CHAR_CREATE_DISABLED` — the sequential slot. `SharedDefines.h` says `0x3A`; see the type's
    /// own note for why that is the reference's slip and not this one's.
    pub const CHAR_CREATE_DISABLED: Self = Self(0x32);
    /// `CHAR_CREATE_PVP_TEAMS_VIOLATION`.
    pub const CHAR_CREATE_PVP_TEAMS_VIOLATION: Self = Self(0x33);
    /// `CHAR_CREATE_SERVER_LIMIT`.
    pub const CHAR_CREATE_SERVER_LIMIT: Self = Self(0x34);
    /// `CHAR_CREATE_ACCOUNT_LIMIT`.
    pub const CHAR_CREATE_ACCOUNT_LIMIT: Self = Self(0x35);
    /// `CHAR_CREATE_SERVER_QUEUE`.
    pub const CHAR_CREATE_SERVER_QUEUE: Self = Self(0x36);
    /// `CHAR_CREATE_ONLY_EXISTING`.
    pub const CHAR_CREATE_ONLY_EXISTING: Self = Self(0x37);
    /// `CHAR_DELETE_IN_PROGRESS`.
    pub const CHAR_DELETE_IN_PROGRESS: Self = Self(0x38);
    /// `CHAR_DELETE_SUCCESS`.
    pub const CHAR_DELETE_SUCCESS: Self = Self(0x39);
    /// `CHAR_DELETE_FAILED` — and, in the reference, its `LOCKED_FOR_TRANSFER` and `GUILD_LEADER`
    /// aliases.
    pub const CHAR_DELETE_FAILED: Self = Self(0x3A);

    /// The raw byte, for the packet builder.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// A code this table does not name.
    #[must_use]
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }
}

/// `SMSG_CHAR_CREATE` — the one-byte result of a creation attempt.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp
/// `WorldSession::HandleCharCreateOpcode` (:347) — `WorldPacket data(SMSG_CHAR_CREATE, 1);`,
/// with the comment "returned with diff.values in all cases".
#[must_use]
pub fn char_create(result: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_CHAR_CREATE, vec![result])
}

/// `SMSG_CHAR_DELETE` — the one-byte result of a deletion attempt.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `HandleCharDeleteOpcode` (:543, :575).
#[must_use]
pub fn char_delete(result: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_CHAR_DELETE, vec![result])
}

/// `SMSG_CHAR_RENAME` refusing a rename: the result byte alone.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp (:1160, :1169, :1178, :1207) —
/// `WorldPacket data(SMSG_CHAR_RENAME, 1); data << uint8(res);`
#[must_use]
pub fn char_rename_failed(result: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_CHAR_RENAME, vec![result])
}

/// `SMSG_CHAR_RENAME` confirming a rename: the success byte, the character's FULL guid, and the
/// new name.
///
/// The long body is what actually updates the client's character list — a success answered with
/// the bare byte leaves the old name on screen.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp
/// `HandleChangePlayerNameOpcodeCallBack` (:1225-1229) —
/// `WorldPacket data(SMSG_CHAR_RENAME, 1 + 8 + (newname.size() + 1));
/// data << uint8(RESPONSE_SUCCESS); data << guid; data << newname;`
#[must_use]
pub fn char_renamed(character: u64, new_name: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(1 + 8 + new_name.len() + 1);
    body.push(RESPONSE_SUCCESS);
    body.extend_from_slice(&character.to_le_bytes());
    body.extend_from_slice(new_name.as_bytes());
    body.push(0);
    (SMSG_CHAR_RENAME, body)
}

/// `SMSG_CHAR_ENUM` — the account's character list: a `u8` count, then the blocks verbatim.
///
/// The blocks are built from validated database rows by the character layer; see the module doc
/// for why they do not come from the typed `Character` model.
///
/// An account with more characters than a `u8` can count is not representable — the reference has
/// the same ceiling, and a realm's per-account cap is far below it.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandleCharEnumOpcode`.
#[must_use]
pub fn char_enum(blocks: &[&[u8]]) -> (ServerOpcode, Vec<u8>) {
    let total: usize = blocks.iter().map(|b| b.len()).sum();
    let mut body = Vec::with_capacity(1 + total);
    body.push(u8::try_from(blocks.len()).unwrap_or(u8::MAX));
    for block in blocks {
        body.extend_from_slice(block);
    }
    (SMSG_CHAR_ENUM, body)
}

#[cfg(test)]
mod tests {

    /// The 0x2D..0x3A run, by number.
    ///
    /// The point of pinning the WHOLE run rather than the codes in use is that the run is what
    /// makes `CHAR_CREATE_DISABLED = 0x32` right: it is the only free slot, and the reference's
    /// `0x3A` is already taken by `CHAR_DELETE_FAILED` two rows down.
    ///
    /// upstream: classic/src/game/Globals/SharedDefines.h `enum ResponseCodes` (:1797-1814)
    #[test]
    fn the_response_code_run_is_unbroken() {
        let run = [
            (
                "CHAR_CREATE_IN_PROGRESS",
                ResponseCode::CHAR_CREATE_IN_PROGRESS,
            ),
            ("CHAR_CREATE_SUCCESS", ResponseCode::CHAR_CREATE_SUCCESS),
            ("CHAR_CREATE_ERROR", ResponseCode::CHAR_CREATE_ERROR),
            ("CHAR_CREATE_FAILED", ResponseCode::CHAR_CREATE_FAILED),
            (
                "CHAR_CREATE_NAME_IN_USE",
                ResponseCode::CHAR_CREATE_NAME_IN_USE,
            ),
            ("CHAR_CREATE_DISABLED", ResponseCode::CHAR_CREATE_DISABLED),
            (
                "CHAR_CREATE_PVP_TEAMS_VIOLATION",
                ResponseCode::CHAR_CREATE_PVP_TEAMS_VIOLATION,
            ),
            (
                "CHAR_CREATE_SERVER_LIMIT",
                ResponseCode::CHAR_CREATE_SERVER_LIMIT,
            ),
            (
                "CHAR_CREATE_ACCOUNT_LIMIT",
                ResponseCode::CHAR_CREATE_ACCOUNT_LIMIT,
            ),
            (
                "CHAR_CREATE_SERVER_QUEUE",
                ResponseCode::CHAR_CREATE_SERVER_QUEUE,
            ),
            (
                "CHAR_CREATE_ONLY_EXISTING",
                ResponseCode::CHAR_CREATE_ONLY_EXISTING,
            ),
            (
                "CHAR_DELETE_IN_PROGRESS",
                ResponseCode::CHAR_DELETE_IN_PROGRESS,
            ),
            ("CHAR_DELETE_SUCCESS", ResponseCode::CHAR_DELETE_SUCCESS),
            ("CHAR_DELETE_FAILED", ResponseCode::CHAR_DELETE_FAILED),
        ];
        for (step, (name, code)) in run.iter().enumerate() {
            let want = 0x2D + u8::try_from(step).expect("fourteen steps fit a byte");
            assert_eq!(code.get(), want, "{name} is {want:#04X}");
        }
        assert_eq!(
            ResponseCode::CHAR_CREATE_DISABLED.get(),
            0x32,
            "NOT the reference's 0x3A, which is CHAR_DELETE_FAILED"
        );
    }
    use super::*;

    /// The three one-byte results, each against its own oracle number.
    ///
    /// They are three DIFFERENT opcodes carrying the same shape, which is exactly where a
    /// copy-paste hides — so the numbers are transcribed from `Opcodes.h` rather than compared to
    /// each other.
    #[test]
    fn the_one_byte_results_keep_their_own_opcodes() {
        for (built, want) in [
            (char_create(0x2E), 0x003A_u16),
            (char_delete(0x39), 0x003C),
            (char_rename_failed(0x33), 0x02C8),
        ] {
            let (opcode, body) = built;
            assert_eq!(u16::from(opcode), want);
            assert_eq!(body.len(), 1, "the reference reserves and writes exactly 1");
        }
        assert_eq!(char_create(0x2E).1, vec![0x2E], "the result rides verbatim");
    }

    /// A successful rename is nine bytes longer than a refused one, and the guid is FULL.
    ///
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:1225-1228).
    #[test]
    fn a_successful_rename_carries_the_guid_and_the_new_name() {
        let (opcode, body) = char_renamed(0x0000_0000_0032_5F71, "Thrall");

        assert_eq!(u16::from(opcode), 0x02C8);
        let mut want = vec![RESPONSE_SUCCESS];
        want.extend_from_slice(&0x0000_0000_0032_5F71_u64.to_le_bytes());
        want.extend_from_slice(b"Thrall\0");
        assert_eq!(body, want);
        assert_eq!(body.len(), 1 + 8 + 6 + 1, "the reference's own reserve");

        // The refusal is the byte alone — the shape a success must NOT take.
        assert_eq!(char_rename_failed(RESPONSE_SUCCESS).1.len(), 1);
    }

    /// The roster is a count byte then the blocks, concatenated with nothing between them.
    ///
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp
    /// `WorldSession::HandleCharEnumOpcode`.
    #[test]
    fn the_roster_is_a_count_then_the_blocks_verbatim() {
        let first: &[u8] = &[1, 2, 3];
        let second: &[u8] = &[4, 5];
        let (opcode, body) = char_enum(&[first, second]);

        assert_eq!(u16::from(opcode), 0x003B);
        assert_eq!(body, vec![2, 1, 2, 3, 4, 5]);

        // An account with no characters is a lone zero — an answer, not an empty frame.
        assert_eq!(char_enum(&[]).1, vec![0]);
    }
}
