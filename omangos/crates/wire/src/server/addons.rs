//! `SMSG_ADDON_INFO` — the per-addon acknowledgement the client expects immediately after the auth
//! response.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_ADDON_INFO` `0x2EF` | one record per addon: `u8` 2 + `u8` 1 + `u8` key flag (+ 256-byte key) + `u32` 0 + `u8` 0 |
//!
//! ## Four of the record's five fields are constants the reference still writes out
//!
//! `AddonHandler::BuildAddonPacket` writes `uint8(2)`, then `uint8(unk1)` with `unk1` hard-coded to
//! `1`, then — inside `if (unk1)`, which is therefore always taken — the key flag, the key itself
//! when set, and `uint32(0)`. It closes with `uint8(unk3)` where `unk3` is hard-coded `0`, guarding
//! a 256-byte string branch that can never run. Only the key flag varies.
//!
//! Those constants are reproduced rather than collapsed: they are five fields on the wire, and a
//! record that dropped one would shift every later addon in the run.
//!
//! ## No addons means NO PACKET, not an empty one
//!
//! `BuildAddonPacket` returns `false` on an empty or unreadable addon blob and the caller sends
//! nothing. So the builder returns `Option` — an empty body here would be a packet the reference
//! never puts on the wire.
//!
//! ## The 256-byte key, and the CRC comparison that does not live here
//!
//! The key (`tdata`) is appended for any addon whose CRC marks it modified. WHICH CRC counts as
//! stock is a decision about the client's own data, not about the wire — and the reference's
//! `crc != uint64(0x1c776d01)` compares against a value produced by its own misaligned tail read
//! — so the comparison stays with the caller and this builder takes the answer.
//!
//! upstream: classic/src/game/Addons/AddonHandler.cpp `AddonHandler::BuildAddonPacket` (:37-129).

use crate::ServerOpcode;
use crate::opcodes::SMSG_ADDON_INFO;

/// The 256-byte public key appended for a modified addon, so the client trusts it.
/// upstream: the `tdata` blob in `AddonHandler::BuildAddonPacket` (:44-62).
pub const PUBLIC_KEY: [u8; 256] = [
    0xC3, 0x5B, 0x50, 0x84, 0xB9, 0x3E, 0x32, 0x42, 0x8C, 0xD0, 0xC7, 0x48, 0xFA, 0x0E, 0x5D, 0x54,
    0x5A, 0xA3, 0x0E, 0x14, 0xBA, 0x9E, 0x0D, 0xB9, 0x5D, 0x8B, 0xEE, 0xB6, 0x84, 0x93, 0x45, 0x75,
    0xFF, 0x31, 0xFE, 0x2F, 0x64, 0x3F, 0x3D, 0x6D, 0x07, 0xD9, 0x44, 0x9B, 0x40, 0x85, 0x59, 0x34,
    0x4E, 0x10, 0xE1, 0xE7, 0x43, 0x69, 0xEF, 0x7C, 0x16, 0xFC, 0xB4, 0xED, 0x1B, 0x95, 0x28, 0xA8,
    0x23, 0x76, 0x51, 0x31, 0x57, 0x30, 0x2B, 0x79, 0x08, 0x50, 0x10, 0x1C, 0x4A, 0x1A, 0x2C, 0xC8,
    0x8B, 0x8F, 0x05, 0x2D, 0x22, 0x3D, 0xDB, 0x5A, 0x24, 0x7A, 0x0F, 0x13, 0x50, 0x37, 0x8F, 0x5A,
    0xCC, 0x9E, 0x04, 0x44, 0x0E, 0x87, 0x01, 0xD4, 0xA3, 0x15, 0x94, 0x16, 0x34, 0xC6, 0xC2, 0xC3,
    0xFB, 0x49, 0xFE, 0xE1, 0xF9, 0xDA, 0x8C, 0x50, 0x3C, 0xBE, 0x2C, 0xBB, 0x57, 0xED, 0x46, 0xB9,
    0xAD, 0x8B, 0xC6, 0xDF, 0x0E, 0xD6, 0x0F, 0xBE, 0x80, 0xB3, 0x8B, 0x1E, 0x77, 0xCF, 0xAD, 0x22,
    0xCF, 0xB7, 0x4B, 0xCF, 0xFB, 0xF0, 0x6B, 0x11, 0x45, 0x2D, 0x7A, 0x81, 0x18, 0xF2, 0x92, 0x7E,
    0x98, 0x56, 0x5D, 0x5E, 0x69, 0x72, 0x0A, 0x0D, 0x03, 0x0A, 0x85, 0xA2, 0x85, 0x9C, 0xCB, 0xFB,
    0x56, 0x6E, 0x8F, 0x44, 0xBB, 0x8F, 0x02, 0x22, 0x68, 0x63, 0x97, 0xBC, 0x85, 0xBA, 0xA8, 0xF7,
    0xB5, 0x40, 0x68, 0x3C, 0x77, 0x86, 0x6F, 0x4B, 0xD7, 0x88, 0xCA, 0x8A, 0xD7, 0xCE, 0x36, 0xF0,
    0x45, 0x6E, 0xD5, 0x64, 0x79, 0x0F, 0x17, 0xFC, 0x64, 0xDD, 0x10, 0x6F, 0xF3, 0xF5, 0xE0, 0xA6,
    0xC3, 0xFB, 0x1B, 0x8C, 0x29, 0xEF, 0x8E, 0xE5, 0x34, 0xCB, 0xD1, 0x2A, 0xCE, 0x79, 0xC3, 0x9A,
    0x0D, 0x36, 0xEA, 0x01, 0xE0, 0xAA, 0x91, 0x20, 0x54, 0xF0, 0x72, 0xD8, 0x1E, 0xC7, 0x89, 0xD2,
];

/// `SMSG_ADDON_INFO` — one record per addon the client announced, in the order it announced them.
///
/// `needs_public_key[i]` is whether addon `i`'s CRC marks it modified; see the module doc for why
/// that decision belongs to the caller.
///
/// Returns `None` when the client sent no addons — the reference sends no packet at all in that
/// case, and an empty body would be a frame it never puts on the wire.
///
/// upstream: classic/src/game/Addons/AddonHandler.cpp `AddonHandler::BuildAddonPacket` (:102-121).
#[must_use]
pub fn addon_info(needs_public_key: &[bool]) -> Option<(ServerOpcode, Vec<u8>)> {
    if needs_public_key.is_empty() {
        return None;
    }
    let mut body = Vec::with_capacity(needs_public_key.len() * 8);
    for &uses_key in needs_public_key {
        body.push(2); // "loaded"
        body.push(1); // `unk1`, hard-coded — the branch below is therefore always taken
        body.push(u8::from(uses_key));
        if uses_key {
            body.extend_from_slice(&PUBLIC_KEY);
        }
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.push(0); // `unk3`, hard-coded — guards a banned-list URL branch that never runs
    }
    Some((SMSG_ADDON_INFO, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stock addon's record is EIGHT bytes; a modified one carries the key and is 264.
    ///
    /// Expected bytes written from `BuildAddonPacket` (:102-121), not from this builder. The four
    /// constant fields are asserted alongside the one that varies — dropping any of them shifts
    /// every later addon in the run, and with one addon in the list nothing would look wrong.
    #[test]
    fn a_record_is_eight_bytes_unless_it_carries_the_key() {
        let (opcode, stock) = addon_info(&[false]).expect("one addon makes a packet");
        assert_eq!(u16::from(opcode), 0x02EF);
        assert_eq!(
            stock,
            vec![2, 1, 0, 0, 0, 0, 0, 0],
            "2, unk1, flag, then the u32 0 and unk3 — five fields, eight bytes",
        );

        let (_, modified) = addon_info(&[true]).expect("one addon makes a packet");
        assert_eq!(modified.len(), stock.len() + PUBLIC_KEY.len());
        assert_eq!(modified.get(..3), Some(&[2, 1, 1][..]));
        assert_eq!(modified.get(3..3 + 256), Some(&PUBLIC_KEY[..]));
        assert_eq!(
            modified.get(3 + 256..),
            Some(&[0, 0, 0, 0, 0][..]),
            "the u32 and unk3 still follow the key",
        );
        assert_eq!(modified.len(), 8 + 256);
    }

    /// The records concatenate in order, and a mixed list keeps each addon's own key flag.
    #[test]
    fn the_records_concatenate_in_the_order_given() {
        let (_, body) = addon_info(&[false, true, false]).expect("three addons make a packet");
        assert_eq!(body.len(), 8 + (8 + 256) + 8);
        assert_eq!(body.get(2), Some(&0), "first is stock");
        assert_eq!(body.get(8 + 2), Some(&1), "second is modified");
        assert_eq!(body.get(8 + 264 + 2), Some(&0), "third is stock");
    }

    /// No addons means NO packet — the reference's `return false`, not an empty body.
    ///
    /// upstream: classic/src/game/Addons/AddonHandler.cpp (:65-78).
    #[test]
    fn no_addons_yields_no_packet_at_all() {
        assert!(addon_info(&[]).is_none());
    }
}
