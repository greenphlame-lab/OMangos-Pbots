//! Guild petitions (charters): buying, showing, signing, offering, renaming, declining and
//! turning one in.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_PETITION_SHOWLIST` `0x1BB` | in | `u64` npc guid |
//! | `SMSG_PETITION_SHOWLIST` `0x1BC` | out | `u64` npc guid + `u8` count + `count` × 6 `u32` |
//! | `CMSG_PETITION_BUY` `0x1BD` | in | `u64` npc guid + reserved fields + cstring name + more reserved fields |
//! | `CMSG_PETITION_SHOW_SIGNATURES` `0x1BE` | in | `u64` petition guid |
//! | `SMSG_PETITION_SHOW_SIGNATURES` `0x1BF` | out | `u64` petition guid + `u64` owner guid + `u32` guild guid + `u8` count + `count` × (`u64` guid + `u32`) |
//! | `CMSG_PETITION_SIGN` `0x1C0` | in | `u64` petition guid + a discarded `u8` |
//! | `SMSG_PETITION_SIGN_RESULTS` `0x1C1` | out | `u64` petition guid + `u64` signer guid + `u32` result |
//! | `MSG_PETITION_DECLINE` `0x1C2` | in/out | in: `u64` petition guid; out: `u64` decliner guid — **not an echo** |
//! | `CMSG_OFFER_PETITION` `0x1C3` | in | `u64` petition guid + `u64` target guid |
//! | `CMSG_TURN_IN_PETITION` `0x1C4` | in | `u64` petition guid |
//! | `SMSG_TURN_IN_PETITION_RESULTS` `0x1C5` | out | `u32` result |
//! | `CMSG_PETITION_QUERY` `0x1C6` | in | a discarded `u32` guild guid + `u64` petition guid |
//! | `SMSG_PETITION_QUERY_RESPONSE` `0x1C7` | out | see [`query_response`] |
//! | `MSG_PETITION_RENAME` `0x2C1` | in/out | `u64` petition guid + cstring name — an echo of what the server just validated |
//!
//! ## `MSG_PETITION_DECLINE` is bidirectional but not an echo
//!
//! The client sends the petition guid it is declining; the server tells the charter's *owner*
//! the guid of whoever just declined. Same opcode, same one-guid shape, unrelated content — unlike
//! `MSG_PETITION_RENAME`, which really does echo back what it was sent.
//!
//! upstream: classic/src/game/Entities/PetitionsHandler.cpp, all handlers (:44-678).

use std::io;

use crate::opcodes::{
    MSG_PETITION_DECLINE, MSG_PETITION_RENAME, SMSG_PETITION_QUERY_RESPONSE,
    SMSG_PETITION_SHOW_SIGNATURES, SMSG_PETITION_SHOWLIST, SMSG_PETITION_SIGN_RESULTS,
    SMSG_TURN_IN_PETITION_RESULTS, ServerOpcode,
};
use crate::primitives::{read_cstring, read_u8, read_u16_le, read_u32_le, read_u64_le};

/// Parses `CMSG_PETITION_SHOWLIST`, `CMSG_PETITION_SHOW_SIGNATURES`, `CMSG_TURN_IN_PETITION`, and
/// `MSG_PETITION_DECLINE`'s client half: a bare guid, and nothing else.
///
/// upstream: `WorldSession::HandlePetitionShowListOpcode` — `recv_data >> guid;`;
/// `HandlePetitionShowSignOpcode` — `recv_data >> petitionguid;`;
/// `HandleTurnInPetitionOpcode` — `recv_data >> petitionGuid;`;
/// `HandlePetitionDeclineOpcode` — `recv_data >> petitionGuid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_petition_guid(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A parsed `CMSG_PETITION_BUY`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PetitionBuy {
    /// The petitioner (tabard designer) NPC's guid.
    pub npc: u64,
    /// The charter's requested guild name.
    pub name: String,
}

/// Parses a `CMSG_PETITION_BUY` body. Every field after the guid and the name is read and
/// discarded — none of them are referenced again in the reference handler, which itself only
/// logs the name and the NPC guid.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionBuyOpcode`
/// (:47-67) — `recv_data >> guidNPC; recv_data.read_skip<uint32>(); recv_data.read_skip<uint64>();
/// recv_data >> name;` then ten `read_skip<uint32>()`, one `read_skip<uint16>()`, one
/// `read_skip<uint8>()`, `recv_data >> unk2;`, one more `read_skip<uint32>()`.
///
/// # Errors
/// Returns the underlying I/O error if the body ends before a declared field.
pub fn read_petition_buy(body: &[u8]) -> io::Result<PetitionBuy> {
    let mut cursor = body;
    let npc = read_u64_le(&mut cursor)?;
    let _reserved_u32 = read_u32_le(&mut cursor)?;
    let _reserved_u64 = read_u64_le(&mut cursor)?;
    let name = read_cstring(&mut cursor)?;
    for _ in 0..10 {
        let _reserved = read_u32_le(&mut cursor)?;
    }
    let _reserved_u16 = read_u16_le(&mut cursor)?;
    let _reserved_u8 = read_u8(&mut cursor)?;
    let _index = read_u32_le(&mut cursor)?;
    let _reserved_tail = read_u32_le(&mut cursor)?;
    Ok(PetitionBuy { npc, name })
}

/// A parsed `CMSG_PETITION_SIGN`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PetitionSign {
    /// The charter's guid.
    pub petition: u64,
}

/// Parses a `CMSG_PETITION_SIGN` body. The trailing `u8` is read and never referenced again.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionSignOpcode`
/// (:322-325) — `recv_data >> petitionGuid; recv_data >> unk;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 9 bytes it must carry.
pub fn read_petition_sign(body: &[u8]) -> io::Result<PetitionSign> {
    let mut cursor = body;
    let petition = read_u64_le(&mut cursor)?;
    let _unk = read_u8(&mut cursor)?;
    Ok(PetitionSign { petition })
}

/// A parsed `CMSG_OFFER_PETITION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfferPetition {
    /// The charter's guid.
    pub petition: u64,
    /// The player being offered the charter to sign.
    pub target: u64,
}

/// Parses a `CMSG_OFFER_PETITION` body.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandleOfferPetitionOpcode`
/// (:452-456) — `recv_data >> petitionGuid; recv_data >> playerGuid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 16 bytes it must carry.
pub fn read_offer_petition(body: &[u8]) -> io::Result<OfferPetition> {
    let mut cursor = body;
    Ok(OfferPetition {
        petition: read_u64_le(&mut cursor)?,
        target: read_u64_le(&mut cursor)?,
    })
}

/// Parses a `CMSG_PETITION_QUERY` body: a discarded guild guid, then the petition guid. The
/// guild guid is only ever used for a debug log upstream.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionQueryOpcode`
/// (:218-224) — `recv_data >> guildguid; recv_data >> petitionguid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 12 bytes it must carry.
pub fn read_petition_query(body: &[u8]) -> io::Result<u64> {
    let mut cursor = body;
    let _guild_guid = read_u32_le(&mut cursor)?;
    read_u64_le(&mut cursor)
}

/// A parsed `MSG_PETITION_RENAME` (client half).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PetitionRename {
    /// The charter's guid.
    pub petition: u64,
    /// The requested new name.
    pub new_name: String,
}

/// Parses a `MSG_PETITION_RENAME` body.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionRenameOpcode`
/// (:284-290) — `recv_data >> petitionGuid; recv_data >> newname;`
///
/// # Errors
/// Returns the underlying I/O error if the body ends before a declared field.
pub fn read_petition_rename(body: &[u8]) -> io::Result<PetitionRename> {
    let mut cursor = body;
    Ok(PetitionRename {
        petition: read_u64_le(&mut cursor)?,
        new_name: read_cstring(&mut cursor)?,
    })
}

/// `SMSG_PETITION_SHOWLIST` — the guild charter for sale at a petitioner NPC. This server only
/// ever offers the one, fixed charter (`GUILD_CHARTER`), so `count` is always 1.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::SendPetitionShowList`
/// (:630-654).
#[must_use]
pub fn showlist(
    npc: u64,
    charter_entry: u32,
    display_id: u32,
    cost: u32,
    required_signs: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(33);
    body.extend_from_slice(&npc.to_le_bytes());
    body.push(1); // count — always one charter on offer
    body.extend_from_slice(&1_u32.to_le_bytes()); // index
    body.extend_from_slice(&charter_entry.to_le_bytes());
    body.extend_from_slice(&display_id.to_le_bytes());
    body.extend_from_slice(&cost.to_le_bytes());
    body.extend_from_slice(&1_u32.to_le_bytes()); // unknown, always 1
    body.extend_from_slice(&required_signs.to_le_bytes());
    (SMSG_PETITION_SHOWLIST, body)
}

/// `SMSG_PETITION_SHOW_SIGNATURES` — a charter's current signers. Shared by
/// `CMSG_PETITION_SHOW_SIGNATURES` and `CMSG_OFFER_PETITION`'s reply.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionShowSignOpcode`
/// (:176-215) and `WorldSession::HandleOfferPetitionOpcode` (:487-513).
#[must_use]
pub fn show_signatures(petition: u64, owner: u64, signers: &[u64]) -> (ServerOpcode, Vec<u8>) {
    let count = u8::try_from(signers.len()).unwrap_or(u8::MAX);
    let mut body = Vec::with_capacity(21 + signers.len() * 12);
    body.extend_from_slice(&petition.to_le_bytes());
    body.extend_from_slice(&owner.to_le_bytes());
    // upstream: "guild guid (in mangos always same as GUID_LOPART(petitionguid))".
    let petition_low = u32::try_from(petition & 0xFFFF_FFFF).unwrap_or(0);
    body.extend_from_slice(&petition_low.to_le_bytes());
    body.push(count);
    for &signer in signers.iter().take(usize::from(count)) {
        body.extend_from_slice(&signer.to_le_bytes());
        body.extend_from_slice(&0_u32.to_le_bytes()); // "there 0 ..."
    }
    (SMSG_PETITION_SHOW_SIGNATURES, body)
}

/// `SMSG_PETITION_SIGN_RESULTS`. `signer` is always the *signing* player's own guid, sent
/// identically both to them and (if online) to the charter's owner — the reference never
/// addresses this packet's second field at the recipient.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionSignOpcode`
/// (:363-368, :391-396) — `data << ObjectGuid(petitionGuid); data <<
/// ObjectGuid(_player->GetObjectGuid()); data << uint32(result);`
#[must_use]
pub fn sign_results(petition: u64, signer: u64, result: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(20);
    body.extend_from_slice(&petition.to_le_bytes());
    body.extend_from_slice(&signer.to_le_bytes());
    body.extend_from_slice(&result.to_le_bytes());
    (SMSG_PETITION_SIGN_RESULTS, body)
}

/// `MSG_PETITION_DECLINE` (server half) — tells the charter's owner who just declined. See the
/// module doc: this is not an echo of the client's request.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionDeclineOpcode`
/// (:424-441) — `data << _player->GetObjectGuid();`
#[must_use]
pub fn petition_decline(decliner: u64) -> (ServerOpcode, Vec<u8>) {
    (MSG_PETITION_DECLINE, decliner.to_le_bytes().to_vec())
}

/// `CMSG_TURN_IN_PETITION`'s reply: a bare result code.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandleTurnInPetitionOpcode`
/// (:544-548, :557-562, :640-643) — `data << uint32(result);`
#[must_use]
pub fn turn_in_results(result: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_TURN_IN_PETITION_RESULTS, result.to_le_bytes().to_vec())
}

/// `SMSG_PETITION_QUERY_RESPONSE` — a charter's details. Every field past the name is a fixed
/// placeholder upstream never varies (this server never models petition types other than the
/// guild charter, choice text, or level/class/race/gender restrictions). `allowed_genders` is the
/// one `u16` in a run of `u32`s — the field this family's transcription is most likely to slip on.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::SendPetitionQueryOpcode`
/// (:226-260).
#[must_use]
pub fn query_response(
    petition: u32,
    owner: u64,
    name: &str,
    minimum_signatures: u32,
    maximum_signatures: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12 + name.len() + 1 + 13 * 4 + 2);
    body.extend_from_slice(&petition.to_le_bytes());
    body.extend_from_slice(&owner.to_le_bytes());
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    body.push(0); // body_text: a bare zero byte, byte-identical to an empty cstring's terminator
    body.extend_from_slice(&1_u32.to_le_bytes()); // flags, always 1
    body.extend_from_slice(&minimum_signatures.to_le_bytes());
    body.extend_from_slice(&maximum_signatures.to_le_bytes());
    for _ in 0..5 {
        // deadline, issue_date, allowed_guild_id, allowed_class, allowed_race — all always 0
        body.extend_from_slice(&0_u32.to_le_bytes());
    }
    body.extend_from_slice(&0_u16.to_le_bytes()); // allowed_genders — the one u16 here
    for _ in 0..4 {
        // allowed_minimum_level, allowed_maximum_level, the m_choicetext placeholder, num_choices
        body.extend_from_slice(&0_u32.to_le_bytes());
    }
    (SMSG_PETITION_QUERY_RESPONSE, body)
}

/// `MSG_PETITION_RENAME` (server half) — echoes the petition guid and its now-applied new name.
///
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp `WorldSession::HandlePetitionRenameOpcode`
/// (:314-317) — `data << ObjectGuid(petitionGuid); data << newname;`
#[must_use]
pub fn petition_rename(petition: u64, new_name: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(9 + new_name.len());
    body.extend_from_slice(&petition.to_le_bytes());
    body.extend_from_slice(new_name.as_bytes());
    body.push(0);
    (MSG_PETITION_RENAME, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `CMSG_PETITION_SHOWLIST`/`CMSG_PETITION_SHOW_SIGNATURES`/`CMSG_TURN_IN_PETITION`/
    /// `MSG_PETITION_DECLINE` share the same bare-guid shape.
    #[test]
    fn a_petition_guid_body_is_one_guid() {
        assert_eq!(
            read_petition_guid(&9_u64.to_le_bytes()).expect("8 bytes parses"),
            9
        );
        assert!(read_petition_guid(&[0; 7]).is_err());
    }

    /// `CMSG_PETITION_BUY` reads the NPC guid and the name, and discards every reserved field
    /// around them without letting them corrupt either.
    #[test]
    fn a_petition_buy_body_reads_npc_and_name_around_the_reserved_fields() {
        // Arrange: guid + u32 + u64 + "Guild\0" + 10×u32 + u16 + u8 + u32 + u32.
        let mut body = 0xF130_0000_0001_2345_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&0xAAAA_AAAA_u32.to_le_bytes());
        body.extend_from_slice(&0xBBBB_BBBB_BBBB_BBBB_u64.to_le_bytes());
        body.extend_from_slice(b"Guild");
        body.push(0);
        for _ in 0..10 {
            body.extend_from_slice(&0xCCCC_CCCC_u32.to_le_bytes());
        }
        body.extend_from_slice(&0xDDDD_u16.to_le_bytes());
        body.push(0xEE);
        body.extend_from_slice(&1_u32.to_le_bytes());
        body.extend_from_slice(&0_u32.to_le_bytes());

        // Act
        let buy = read_petition_buy(&body).expect("a well-formed body parses");

        // Assert
        assert_eq!(buy.npc, 0xF130_0000_0001_2345);
        assert_eq!(buy.name, "Guild");
    }

    /// `CMSG_PETITION_BUY` carries TEN reserved `u32`s after the name, not nine.
    ///
    /// Derivation from mangos-classic `PetitionsHandler.cpp` `HandlePetitionBuyOpcode` (:53-71),
    /// identical in vmangos `Packets/Petition.cpp` `PetitionBuy::ReadFromWorldPacket`: guidNPC u64
    /// (8), skip u32 (4), skip u64 (8), name "G\0" (2), 10 x skip u32 (40), skip u16 (2), skip u8
    /// (1), unk2 index u32 (4), skip u32 (4) — 73 bytes, every one consumed by `read_skip`/`>>`.
    ///
    /// A frame that ends 4 bytes short (69 bytes, i.e. missing the trailing `read_skip<uint32>`)
    /// throws `ByteBufferException` in C++, so the reader must reject it.
    #[test]
    fn a_petition_buy_body_has_ten_reserved_words_and_a_short_frame_is_rejected() {
        let mut body = 0x0000_0000_0000_0042_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&0_u64.to_le_bytes());
        body.extend_from_slice(b"G\0");
        for _ in 0..10 {
            body.extend_from_slice(&0_u32.to_le_bytes());
        }
        body.extend_from_slice(&0_u16.to_le_bytes());
        body.push(0);
        body.extend_from_slice(&7_u32.to_le_bytes()); // index
        body.extend_from_slice(&0_u32.to_le_bytes()); // trailing reserved
        assert_eq!(body.len(), 73);

        let buy = read_petition_buy(&body).expect("the real 73-byte client frame parses");
        assert_eq!(buy.npc, 0x42);
        assert_eq!(buy.name, "G");

        let short = body.get(..body.len() - 4).expect("the frame is 73 bytes");
        assert_eq!(
            read_petition_buy(short)
                .expect_err("C++ rejects a frame missing the trailing u32")
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    /// `CMSG_PETITION_SIGN`'s trailing `u8` is read and discarded, not rejected.
    #[test]
    fn a_petition_sign_body_reads_the_guid_and_discards_the_trailing_byte() {
        let mut body = 7_u64.to_le_bytes().to_vec();
        body.push(1);
        assert_eq!(
            read_petition_sign(&body).expect("9 bytes parses"),
            PetitionSign { petition: 7 }
        );
    }

    /// `CMSG_OFFER_PETITION` is the petition guid then the target guid, in that order.
    #[test]
    fn an_offer_petition_body_reads_petition_then_target() {
        let mut body = 1_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&2_u64.to_le_bytes());
        assert_eq!(
            read_offer_petition(&body).expect("16 bytes parses"),
            OfferPetition {
                petition: 1,
                target: 2
            }
        );
    }

    /// `CMSG_PETITION_QUERY` discards the leading guild guid and returns only the petition guid.
    #[test]
    fn a_petition_query_body_discards_the_guild_guid() {
        let mut body = 0xFFFF_FFFF_u32.to_le_bytes().to_vec();
        body.extend_from_slice(&42_u64.to_le_bytes());
        assert_eq!(read_petition_query(&body).expect("12 bytes parses"), 42);
    }

    /// `MSG_PETITION_RENAME`'s client half is the petition guid then the new name.
    #[test]
    fn a_petition_rename_body_reads_guid_then_new_name() {
        let mut body = 5_u64.to_le_bytes().to_vec();
        body.extend_from_slice(b"Knights");
        body.push(0);
        assert_eq!(
            read_petition_rename(&body).expect("a well-formed body parses"),
            PetitionRename {
                petition: 5,
                new_name: "Knights".to_owned()
            }
        );
    }

    /// The showlist row is the reference's six-field layout, count always one.
    #[test]
    fn a_showlist_offers_exactly_one_charter() {
        let (opcode, body) = showlist(1, 5863, 16161, 1000, 9);
        assert_eq!(opcode, SMSG_PETITION_SHOWLIST);
        assert_eq!(body.len(), 33, "guid(8) + count(1) + 6*u32(24)");
        assert_eq!(body.get(8), Some(&1), "count is always 1");
        assert_eq!(body.get(13..17), Some(&5863_u32.to_le_bytes()[..]));
    }

    /// The signature list's trailing field is always a zero `u32`, and the row count matches the
    /// signer count.
    #[test]
    fn show_signatures_lists_every_signer_with_a_zero_tail() {
        let (opcode, body) =
            show_signatures(0xF130_0000_0001_0001, 0xF130_0000_0002_0002, &[11, 22]);
        assert_eq!(opcode, SMSG_PETITION_SHOW_SIGNATURES);
        // petition(8) + owner(8) + guild_guid(4) + count(1) + 2 * (guid(8) + u32(4))
        assert_eq!(body.len(), 21 + 24);
        assert_eq!(body.get(20), Some(&2), "count");
        assert_eq!(body.get(21..29), Some(&11_u64.to_le_bytes()[..]));
        assert_eq!(body.get(29..33), Some(&0_u32.to_le_bytes()[..]));
        assert_eq!(body.get(33..41), Some(&22_u64.to_le_bytes()[..]));
    }

    /// The sign-results packet is petition, then signer, then the result code — twenty bytes.
    #[test]
    fn sign_results_is_petition_then_signer_then_result() {
        let (opcode, body) = sign_results(1, 2, 4);
        assert_eq!(opcode, SMSG_PETITION_SIGN_RESULTS);
        assert_eq!(body.len(), 20);
        assert_eq!(body.get(0..8), Some(&1_u64.to_le_bytes()[..]));
        assert_eq!(body.get(8..16), Some(&2_u64.to_le_bytes()[..]));
        assert_eq!(body.get(16..20), Some(&4_u32.to_le_bytes()[..]));
    }

    /// `MSG_PETITION_DECLINE`'s outbound half is a bare guid — the decliner's, not the petition's.
    #[test]
    fn petition_decline_carries_the_decliners_guid() {
        let (opcode, body) = petition_decline(99);
        assert_eq!(opcode, MSG_PETITION_DECLINE);
        assert_eq!(body, 99_u64.to_le_bytes().to_vec());
    }

    /// `SMSG_TURN_IN_PETITION_RESULTS` is a bare four-byte result code.
    #[test]
    fn turn_in_results_is_a_bare_u32() {
        let (opcode, body) = turn_in_results(2);
        assert_eq!(opcode, SMSG_TURN_IN_PETITION_RESULTS);
        assert_eq!(body, 2_u32.to_le_bytes().to_vec());
    }

    /// The query response's `allowed_genders` field is the only `u16` amid a run of `u32`s —
    /// pinned by absolute offset so a width slip fails immediately.
    #[test]
    fn the_query_responses_one_u16_field_lands_at_its_offset() {
        let (opcode, body) = query_response(5, 0xF130_0000_0001_0007, "Knights", 9, 9);
        assert_eq!(opcode, SMSG_PETITION_QUERY_RESPONSE);
        // petition(4) + owner(8) + "Knights\0"(8) + body_text(1) + flags(4) + min(4) + max(4)
        // + 5*u32(20) = offset 53 for the u16.
        let u16_offset = 4 + 8 + 8 + 1 + 4 + 4 + 4 + 5 * 4;
        assert_eq!(
            body.get(u16_offset..u16_offset + 2),
            Some(&0_u16.to_le_bytes()[..]),
            "allowed_genders is a u16, not a u32"
        );
        // Body ends 4 bytes (num_choices) after 3 more trailing u32s.
        assert_eq!(body.len(), u16_offset + 2 + 4 * 4);
    }

    /// A gender-less/type-less charter still reports the configured signature bounds, not the
    /// reference's own hardcoded 9/9 — the caller decides those.
    #[test]
    fn the_query_response_reports_the_callers_signature_bounds() {
        let (_, body) = query_response(1, 1, "", 2, 9);
        // petition(4) + owner(8) + ""\0(1) + body_text(1) + flags(4) = offset 18 for min.
        let min_offset = 4 + 8 + 1 + 1 + 4;
        assert_eq!(
            body.get(min_offset..min_offset + 4),
            Some(&2_u32.to_le_bytes()[..])
        );
        assert_eq!(
            body.get(min_offset + 4..min_offset + 8),
            Some(&9_u32.to_le_bytes()[..])
        );
    }

    /// `MSG_PETITION_RENAME`'s server half echoes the same guid and name it validated.
    #[test]
    fn petition_rename_echoes_guid_and_name() {
        let (opcode, body) = petition_rename(5, "Knights");
        assert_eq!(opcode, MSG_PETITION_RENAME);
        assert_eq!(body.get(0..8), Some(&5_u64.to_le_bytes()[..]));
        assert_eq!(body.get(8..), Some(b"Knights\0".as_slice()));
    }
}
