//! `CMSG_AUTH_SESSION` — the client's first world packet, sent in PLAINTEXT before the header
//! cipher is keyed.
//!
//! It is read here rather than in the in-world dispatch because it arrives on a different footing:
//! there is no `DecrypterHalf` yet, the frame header is unencrypted, and the reply that follows it
//! (`SMSG_AUTH_RESPONSE`) is the last packet written in clear. `read_client_message` starts at the
//! frame after this one.
//!
//! upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession` (:298-320);
//! classic/src/game/Addons/AddonHandler.cpp `AddonHandler::BuildAddonPacket` (the addon tail)

use std::io::{self, Read};

use tokio::io::AsyncReadExt;

use crate::primitives::{read_cstring, read_u8, read_u32_le};

/// The client's identity claim, as `CMSG_AUTH_SESSION` carries it.
///
/// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSession {
    /// The client build (`ClientBuild`). 1.12.1 is 5875, 1.12.2 is 6005, 1.12.3 is 6141.
    pub build: u32,
    /// `unk2` — a server id the reference reads and never uses.
    pub server_id: u32,
    /// The account name, uppercased by the client.
    pub username: String,
    /// The client's half of the SRP6 session proof seed.
    pub client_seed: u32,
    /// The 20-byte SHA1 the server re-computes to authenticate the session.
    pub client_proof: [u8; 20],
    /// The addons the client has loaded, from the deflated tail. Empty when the tail is absent or
    /// will not inflate — the reference logs and refuses the session there, but an addon list is
    /// cosmetic (it decides which addons get a public key), so a bad tail costs the addon reply
    /// rather than the login.
    pub addon_info: Vec<AddonInfo>,
}

/// One addon record out of `CMSG_AUTH_SESSION`'s deflated tail.
///
/// **Field order is `name, u8 has_signature, u32 crc, u32 extra_crc`, NOT the reference's own
/// `name, u32 crc, u32 unk7, u8 unk6`.** `AddonHandler::BuildAddonPacket` reads its own tail
/// misaligned by one byte, which is why its "standard addon" constant is the artifact `0x1c776d01`
/// — that is `has_signature = 0x01` folded onto the low three bytes of the real CRC `0x4C1C776D`.
/// The order here is what the client actually sends; see `bin/vanilla-world/src/addons.rs`'s
/// `STANDARD_ADDON_CRC` for the whole derivation.
///
/// upstream: classic/src/game/Addons/AddonHandler.cpp `AddonHandler::BuildAddonPacket` (:90-98),
/// read against what the 1.12 client puts on the wire
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddonInfo {
    /// The addon's folder name.
    pub addon_name: String,
    /// Whether the addon claims a signature.
    pub addon_has_signature: u8,
    /// The addon's CRC. `0x4C1C776D` is a stock, unmodified addon.
    pub addon_crc: u32,
    /// A second CRC the reference reads and never uses.
    pub addon_extra_crc: u32,
}

/// The largest addon blob the reference will inflate.
///
/// upstream: `AddonHandler::BuildAddonPacket` — `if (TempValue > 0xFFFFF)`.
const MAX_ADDON_BLOB: u32 = 0x000F_FFFF;

/// Reads the plaintext `CMSG_AUTH_SESSION` frame off a freshly accepted connection.
///
/// The frame is `[size: u16 BE][opcode: u32 LE][body]`, unencrypted — the cipher is keyed from the
/// session key this packet's account name resolves to, so nothing before the reply can be
/// encrypted.
///
/// # Errors
/// Returns the socket's error, or [`io::ErrorKind::InvalidData`] when the frame is not
/// `CMSG_AUTH_SESSION` or its body is short.
pub async fn read_auth_session<R: AsyncReadExt + Unpin + Send>(
    r: &mut R,
) -> io::Result<AuthSession> {
    let mut header = [0_u8; 6];
    r.read_exact(&mut header).await?;
    let size = u16::from_be_bytes([header[0], header[1]]);
    let opcode = u32::from_le_bytes([header[2], header[3], header[4], header[5]]);
    if opcode != u32::from(crate::opcodes::CMSG_AUTH_SESSION) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected CMSG_AUTH_SESSION, got opcode {opcode:#06X}"),
        ));
    }
    // The size covers the 4-byte opcode as well as the body.
    let mut body = vec![0_u8; usize::from(size.saturating_sub(4))];
    r.read_exact(&mut body).await?;
    parse_auth_session(&body)
}

/// The body half of [`read_auth_session`], split out so the layout can be tested without a socket.
///
/// # Errors
/// Returns [`io::ErrorKind::UnexpectedEof`] when the body is shorter than the layout.
pub fn parse_auth_session(body: &[u8]) -> io::Result<AuthSession> {
    let mut cursor = body;
    let build = read_u32_le(&mut cursor)?;
    let server_id = read_u32_le(&mut cursor)?;
    let username = read_cstring(&mut cursor)?;
    let client_seed = read_u32_le(&mut cursor)?;
    let mut client_proof = [0_u8; 20];
    Read::read_exact(&mut cursor, &mut client_proof)?;
    Ok(AuthSession {
        build,
        server_id,
        username,
        client_seed,
        client_proof,
        addon_info: read_addons(cursor),
    })
}

/// The deflated addon tail: a `u32` uncompressed size then a zlib blob of `name, u8, u32, u32`
/// records.
///
/// A tail that is absent, oversized or will not inflate yields no addons rather than an error. The
/// reference refuses the whole session there; this port does not, because the list only decides
/// which addons are handed a public key in `SMSG_ADDON_INFO`, and refusing a login over a cosmetic
/// reply is worse than sending none.
///
/// upstream: classic/src/game/Addons/AddonHandler.cpp `AddonHandler::BuildAddonPacket`
fn read_addons(mut tail: &[u8]) -> Vec<AddonInfo> {
    let Ok(uncompressed_size) = read_u32_le(&mut tail) else {
        return Vec::new();
    };
    if uncompressed_size == 0 || uncompressed_size > MAX_ADDON_BLOB {
        return Vec::new();
    }
    let mut inflated = Vec::with_capacity(uncompressed_size as usize);
    if flate2::read::ZlibDecoder::new(tail)
        .read_to_end(&mut inflated)
        .is_err()
    {
        return Vec::new();
    }
    let mut records = inflated.as_slice();
    let mut addons = Vec::new();
    // The blob carries no record count: the reference loops until the buffer runs out.
    while !records.is_empty() {
        let Ok(addon_name) = read_cstring(&mut records) else {
            break;
        };
        let (Ok(addon_has_signature), Ok(addon_crc), Ok(addon_extra_crc)) = (
            read_u8(&mut records),
            read_u32_le(&mut records),
            read_u32_le(&mut records),
        ) else {
            break;
        };
        addons.push(AddonInfo {
            addon_name,
            addon_has_signature,
            addon_crc,
            addon_extra_crc,
        });
    }
    addons
}

#[cfg(test)]
mod tests {
    use super::{AddonInfo, MAX_ADDON_BLOB, parse_auth_session};

    /// A stock addon's CRC. `AddonHandler::BuildAddonPacket` compares against `0x1c776d01`, which
    /// is this value with `has_signature = 0x01` folded onto its low three bytes by the
    /// reference's own misaligned read.
    const STANDARD_ADDON_CRC: u32 = 0x4C1C_776D;

    /// One addon record, deflated the way the client sends the tail.
    fn addon_blob(records: &[(&str, u8, u32, u32)]) -> (u32, Vec<u8>) {
        use std::io::Write;
        let mut plain = Vec::new();
        for &(name, signature, crc, extra) in records {
            plain.extend_from_slice(name.as_bytes());
            plain.push(0);
            plain.push(signature);
            plain.extend_from_slice(&crc.to_le_bytes());
            plain.extend_from_slice(&extra.to_le_bytes());
        }
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&plain).expect("deflate into a Vec");
        (
            u32::try_from(plain.len()).expect("a test blob is small"),
            encoder.finish().expect("deflate finishes"),
        )
    }

    /// The whole body, field by field, built from the reference's read order:
    /// `u32 ClientBuild, u32 unk2, CString account, u32 clientSeed, u8[20] digest`, then the
    /// addon tail.
    ///
    /// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession` (:311-315)
    #[test]
    fn the_reference_body_layout() {
        // Arrange
        let (size, blob) = addon_blob(&[("Blizzard_AuctionUI", 1, STANDARD_ADDON_CRC, 0)]);
        let mut body = Vec::new();
        body.extend_from_slice(&5875_u32.to_le_bytes()); // ClientBuild
        body.extend_from_slice(&0x1234_5678_u32.to_le_bytes()); // unk2
        body.extend_from_slice(b"TESTACCOUNT\0");
        body.extend_from_slice(&0xDEAD_BEEF_u32.to_le_bytes()); // clientSeed
        body.extend_from_slice(&[0xAB; 20]); // digest
        body.extend_from_slice(&size.to_le_bytes());
        body.extend_from_slice(&blob);

        // Act
        let session = parse_auth_session(&body).expect("the reference layout parses");

        // Assert
        assert_eq!(session.build, 5875);
        assert_eq!(session.server_id, 0x1234_5678);
        assert_eq!(session.username, "TESTACCOUNT");
        assert_eq!(session.client_seed, 0xDEAD_BEEF);
        assert_eq!(session.client_proof, [0xAB; 20]);
        assert_eq!(
            session.addon_info,
            vec![AddonInfo {
                addon_name: "Blizzard_AuctionUI".to_owned(),
                addon_has_signature: 1,
                addon_crc: STANDARD_ADDON_CRC,
                addon_extra_crc: 0,
            }],
            "the record tail is `u8 has_signature, u32 crc, u32 extra` — the order the CLIENT \
             sends, not the reference's own one-byte-misaligned read"
        );
    }

    /// A body that stops before the digest is an error, not a half-read session: the proof is what
    /// authenticates the connection.
    #[test]
    fn a_truncated_body_is_refused() {
        let mut body = Vec::new();
        body.extend_from_slice(&5875_u32.to_le_bytes());
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(b"A\0");
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&[0xAB; 19]); // one byte short of the digest
        assert!(parse_auth_session(&body).is_err());
    }

    /// A missing, empty, oversized or corrupt addon tail costs the addon list, not the login. The
    /// reference refuses the session; this port does not, because the list only decides which
    /// addons are handed a public key.
    #[test]
    fn a_bad_addon_tail_costs_the_addons_not_the_session() {
        let head = |tail: &[u8]| {
            let mut body = Vec::new();
            body.extend_from_slice(&5875_u32.to_le_bytes());
            body.extend_from_slice(&0_u32.to_le_bytes());
            body.extend_from_slice(b"A\0");
            body.extend_from_slice(&0_u32.to_le_bytes());
            body.extend_from_slice(&[0; 20]);
            body.extend_from_slice(tail);
            body
        };
        for (name, tail) in [
            ("absent", Vec::new()),
            ("zero-sized", 0_u32.to_le_bytes().to_vec()),
            ("oversized", (MAX_ADDON_BLOB + 1).to_le_bytes().to_vec()),
            ("not deflate", {
                let mut tail = 16_u32.to_le_bytes().to_vec();
                tail.extend_from_slice(b"not a zlib blob");
                tail
            }),
        ] {
            let session = parse_auth_session(&head(&tail)).expect("the session still parses");
            assert!(
                session.addon_info.is_empty(),
                "a {name} addon tail yields no addons and no error"
            );
        }
    }

    /// The reader against an INDEPENDENT encoder: bytes captured from `wow_world_messages`'
    /// own `CMSG_AUTH_SESSION` client writer, addon tail and all.
    ///
    /// This is the property the fork is for — they encode, we decode — and it is the only check
    /// available without a live client. It matters more here than anywhere else in the migration:
    /// this frame is the first one a connection sends, so a wrong offset means nobody logs in, and
    /// the e2e suite that would catch it needs a database.
    ///
    /// The bytes are PINNED rather than re-generated, so the check outlives the crate that
    /// produced them. They are the body of a session for account `TESTACCOUNT`, build 5875, server
    /// id `0x12345678`, seed `0xDEADBEEF`, proof `AB×20`, and two addons — `Blizzard_AuctionUI`
    /// signed with the stock CRC, and `MyAddon` unsigned with CRCs of its own.
    #[test]
    fn the_dependency_client_writer_round_trips() {
        // Arrange
        #[rustfmt::skip]
        const THEIR_BODY: [u8; 100] = [
            0xF3, 0x16, 0x00, 0x00, 0x78, 0x56, 0x34, 0x12, 0x54, 0x45, 0x53, 0x54,
            0x41, 0x43, 0x43, 0x4F, 0x55, 0x4E, 0x54, 0x00, 0xEF, 0xBE, 0xAD, 0xDE,
            0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB,
            0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0xAB, 0x2D, 0x00, 0x00, 0x00,
            0x78, 0x9C, 0x73, 0xCA, 0xC9, 0xAC, 0xAA, 0x4A, 0x2C, 0x4A, 0x89, 0x77,
            0x2C, 0x4D, 0x2E, 0xC9, 0xCC, 0xCF, 0x0B, 0xF5, 0x64, 0x60, 0xCC, 0x2D,
            0x97, 0xF1, 0x61, 0x00, 0x02, 0xDF, 0x4A, 0xC7, 0x94, 0x94, 0xFC, 0x3C,
            0x06, 0x86, 0x8A, 0x30, 0x13, 0xA1, 0x0F, 0xF7, 0xF6, 0xCC, 0x02, 0x00,
            0x57, 0x00, 0x0F, 0x44,
        ];

        // Act
        let ours = parse_auth_session(&THEIR_BODY).expect("the dependency's own bytes parse");

        // Assert
        assert_eq!(ours.build, 5875);
        assert_eq!(ours.server_id, 0x1234_5678);
        assert_eq!(ours.username, "TESTACCOUNT");
        assert_eq!(ours.client_seed, 0xDEAD_BEEF);
        assert_eq!(ours.client_proof, [0xAB; 20]);
        assert_eq!(
            ours.addon_info,
            vec![
                AddonInfo {
                    addon_name: "Blizzard_AuctionUI".to_owned(),
                    addon_has_signature: 1,
                    addon_crc: STANDARD_ADDON_CRC,
                    addon_extra_crc: 0,
                },
                AddonInfo {
                    addon_name: "MyAddon".to_owned(),
                    addon_has_signature: 0,
                    addon_crc: 0x1234_5678,
                    addon_extra_crc: 0x9ABC_DEF0,
                },
            ],
            "every addon field survives, in the order the client writes them"
        );
    }
}
