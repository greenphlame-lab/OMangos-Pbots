//! Client addon handshake: build the `SMSG_ADDON_INFO` reply the client expects right after the auth
//! response, from the addon list it sent in `CMSG_AUTH_SESSION`.
//!
//! The layout lives in [`wire::server::addons`] — the typed `wow_world_messages`
//! `SMSG_ADDON_INFO` omitted the 256-byte public key the 1.12 wire appends for a modified addon.
//! What stays here is the CRC question below: which value counts as a stock addon. (The client's
//! compressed addon blob is decompressed and parsed into [`AddonInfo`] by
//! [`wire::auth_session`], which reads the record tail in the order the CLIENT sends it.)
//!
//! upstream: classic/src/game/Addons/AddonHandler.cpp (`AddonHandler::BuildAddonPacket`).

use wire::auth_session::AddonInfo;

/// The CRC of a stock (unmodified) built-in addon. An addon whose CRC matches needs no public key;
pub use wire::opcodes::SMSG_ADDON_INFO;
/// anything else is treated as modified and gets the key.
///
/// upstream: the legacy `BuildAddonPacket` compares its `crc` field against `0x1c776d01`, but that
/// reader consumes the wire tail in the wrong order (`crc(u32) >> unk7(u32) >> unk6(u8)`), so its
/// `crc` actually folds the `has_signature` byte (0x01) onto the low three bytes of the real CRC —
/// `0x1c776d01` is the misaligned reading of `has_signature=01` + `0x4C1C776D`.
/// [`wire::auth_session`] reads the tail in the order the client sends it (`u8 has_signature,
/// u32 crc, u32 extra`), so `AddonInfo::addon_crc` holds the properly aligned `0x4C1C776D` for a
/// stock addon and must be compared against that value, not the legacy artifact.
const STANDARD_ADDON_CRC: u32 = 0x4C1C_776D;

/// The `SMSG_ADDON_INFO` packet acknowledging each addon the client sent, or `None` when it sent
/// none — the reference sends no packet at all in that case.
///
/// The only per-addon decision is whether its CRC marks it modified; see [`STANDARD_ADDON_CRC`]
/// for why the comparison is against `0x4C1C776D` rather than the reference's own constant. The
/// record layout is [`wire::server::addons::addon_info`].
///
/// upstream: `AddonHandler::BuildAddonPacket`.
#[must_use]
pub fn build_addon_info(addons: &[AddonInfo]) -> Option<(wire::ServerOpcode, Vec<u8>)> {
    let needs_key: Vec<bool> = addons
        .iter()
        .map(|addon| addon.addon_crc != STANDARD_ADDON_CRC)
        .collect();
    wire::server::addons::addon_info(&needs_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addon(name: &str, crc: u32) -> AddonInfo {
        AddonInfo {
            addon_name: name.to_owned(),
            addon_has_signature: 0,
            addon_crc: crc,
            addon_extra_crc: 0,
        }
    }

    #[test]
    fn no_addons_yields_no_packet() {
        assert!(build_addon_info(&[]).is_none());
    }

    #[test]
    fn a_standard_addon_needs_no_public_key() {
        // Arrange: one addon with the stock CRC.
        let (_, body) = build_addon_info(&[addon("Blizzard_AuctionUI", STANDARD_ADDON_CRC)])
            .expect("one addon makes a packet");

        // Assert: 2, 1, 0 (standard), u32(0), 0 — 8 bytes, no key.
        assert_eq!(body, vec![2, 1, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn the_real_client_stock_crc_is_treated_as_standard() {
        // Golden: a real 1.12 client sends a stock built-in addon with the correctly-aligned
        // CRC 0x4C1C776D (all 24 stock-addon vectors in wow_world_messages carry this value).
        // It must produce the no-key 8-byte block, not a spurious 256-byte key.
        let (_, body) = build_addon_info(&[addon("Blizzard_AuctionUI", 0x4C1C_776D)])
            .expect("one addon makes a packet");

        assert_eq!(body, vec![2, 1, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn a_modified_addon_gets_the_public_key() {
        // Arrange: one addon with a non-stock CRC.
        let (_, body) = build_addon_info(&[addon("MyCustomAddon", 0xDEAD_BEEF)])
            .expect("one addon makes a packet");

        // Assert: 2, 1, 1, <256-byte key>, u32(0), 0 = 3 + 256 + 5.
        assert_eq!(body.len(), 3 + 256 + 5);
        assert_eq!(body.get(0..3), Some(&[2, 1, 1][..]), "loaded, crc, custom");
        assert_eq!(
            body.get(3..3 + 256),
            Some(&wire::server::addons::PUBLIC_KEY[..]),
            "public key"
        );
    }

    #[test]
    fn each_addon_emits_one_block() {
        // Two standard addons → two 8-byte blocks.
        let (_, body) = build_addon_info(&[
            addon("A", STANDARD_ADDON_CRC),
            addon("B", STANDARD_ADDON_CRC),
        ])
        .expect("two addons make a packet");
        assert_eq!(body.len(), 16);
    }
}
