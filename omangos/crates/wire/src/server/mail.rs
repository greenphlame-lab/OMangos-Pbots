//! The mailbox: composing, listing, and taking from mail.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_SEND_MAIL` `0x238` | in | mailbox guid, receiver, subject, body, `u32`×2, item guid, `u32` money, `u32` COD, `u64`, `u8` |
//! | `SMSG_SEND_MAIL_RESULT` `0x239` | out | `u32` mail id + `u32` action + `u32` error + a conditional tail |
//! | `CMSG_GET_MAIL_LIST` `0x23A` | in | mailbox guid |
//! | `SMSG_MAIL_LIST_RESULT` `0x23B` | out | `u8` count + that many mail records |
//! | `CMSG_ITEM_TEXT_QUERY` `0x243` | in | `u32` text id + `u32` mail id + `u32` unknown |
//! | `SMSG_ITEM_TEXT_QUERY_RESPONSE` `0x244` | out | `u32` text id + the body text |
//! | `CMSG_MAIL_TAKE_MONEY` `0x245` | in | mailbox guid + `u32` mail id |
//! | `CMSG_MAIL_TAKE_ITEM` `0x246` | in | mailbox guid + `u32` mail id |
//! | `CMSG_MAIL_MARK_AS_READ` `0x247` | in | mailbox guid + `u32` mail id |
//! | `CMSG_MAIL_RETURN_TO_SENDER` `0x248` | in | mailbox guid + `u32` mail id |
//! | `CMSG_MAIL_DELETE` `0x249` | in | mailbox guid + `u32` mail id |
//! | `CMSG_MAIL_CREATE_TEXT_ITEM` `0x24A` | in | mailbox guid + `u32` mail id + a skipped `u32` |
//! | `MSG_QUERY_NEXT_MAIL_TIME` `0x284` | in / out | empty in; one `f32` out |
//! | `SMSG_RECEIVED_MAIL` `0x285` | out | `u32`, always zero |
//!
//! ## The mail record's sender is a discriminated union
//!
//! Its width depends on the message type immediately before it, and one arm writes **nothing**:
//!
//! ```text
//! case MAIL_NORMAL:                       data << ObjectGuid(HIGHGUID_PLAYER, sender);  // 8
//! case MAIL_CREATURE:
//! case MAIL_GAMEOBJECT:
//! case MAIL_AUCTION:                      data << (uint32)sender;                       // 4
//! case MAIL_ITEM:                         break;                                        // 0
//! ```
//!
//! Get that wrong and every field after it in *every remaining mail* is shifted — the whole
//! mailbox, not one row. Auction-house mail is `MAIL_AUCTION`, so the 4-byte arm is the common one
//! on a live realm, not an edge case.
//!
//! `MAIL_ITEM` (5) is the arm worth noting. The typed crate's `Mail_MailType` has only `Normal`,
//! `Auction`, `Creature` and `Gameobject` — there is no `Item` variant, so a mail carrying type 5
//! cannot be represented and the *entire* list fails to serialize. Upstream marks it
//! `// item entry (?) sender = "Unknown", NYI` and never creates one, so this is a latent gap
//! rather than an observed bug; it would bite on a mail row that arrived some other way, such as a
//! migration from another server's database. Here the type is the `u8` the reference writes and
//! the sender arm is chosen by value, so an unknown type simply writes no sender — which is what
//! the reference's `default`-less switch does.
//!
//! ## The count is patched, not counted
//!
//! `data << uint8(0)` goes out first and `data.put<uint8>(0, mailsCount)` overwrites it after the
//! loop, because mails are skipped mid-iteration (deleted, or not yet delivered) and the total is
//! not known up front. [`mail_list_result`] takes the already-filtered slice, so the count and the
//! records cannot disagree.
//!
//! upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::HandleGetMailList` (:540-621),
//! classic/src/game/Entities/Player.cpp `Player::SendMailResult` (:3055-3068) and
//! `Player::SendNewMail` (:3071-3076).

use std::io;

use crate::opcodes::{
    MSG_QUERY_NEXT_MAIL_TIME, SMSG_ITEM_TEXT_QUERY_RESPONSE, SMSG_MAIL_LIST_RESULT,
    SMSG_RECEIVED_MAIL, SMSG_SEND_MAIL_RESULT, ServerOpcode,
};
use crate::primitives::{read_cstring, read_u8, read_u32_le, read_u64_le};

/// `MAIL_NORMAL` — from a player; the sender rides as a full player guid.
/// upstream: classic/src/game/Mails/Mail.h:56.
pub const MAIL_NORMAL: u8 = 0;
/// `MAIL_AUCTION` — the auction house; the sender is an auction id.
/// upstream: classic/src/game/Mails/Mail.h:57.
pub const MAIL_AUCTION: u8 = 2;
/// `MAIL_CREATURE` — the sender is a creature entry (the client answers with `CMSG_CREATURE_QUERY`).
/// upstream: classic/src/game/Mails/Mail.h:58.
pub const MAIL_CREATURE: u8 = 3;
/// `MAIL_GAMEOBJECT` — the sender is a gameobject entry.
/// upstream: classic/src/game/Mails/Mail.h:59.
pub const MAIL_GAMEOBJECT: u8 = 4;
/// `MAIL_ITEM` — the sender is an item entry. Upstream never creates one (`NYI`), and writes **no**
/// sender field for it at all. upstream: classic/src/game/Mails/Mail.h:60.
pub const MAIL_ITEM: u8 = 5;

/// `MailResponseType` — which mailbox action is being answered. The first field after the mail id
/// in [`send_mail_result`], and [`MAIL_ITEM_TAKEN`] selects that packet's item tail.
///
/// upstream: classic/src/game/Globals/SharedDefines.h:1861-1869.
pub mod action {
    /// `MAIL_SEND` — a compose attempt.
    pub const SEND: u32 = 0;
    /// `MAIL_MONEY_TAKEN`.
    pub const MONEY_TAKEN: u32 = 1;
    /// `MAIL_ITEM_TAKEN` — the only action with a tail.
    pub const ITEM_TAKEN: u32 = 2;
    /// `MAIL_RETURNED_TO_SENDER`.
    pub const RETURNED_TO_SENDER: u32 = 3;
    /// `MAIL_DELETED`.
    pub const DELETED: u32 = 4;
    /// `MAIL_MADE_PERMANENT` — the body was turned into a readable item.
    pub const MADE_PERMANENT: u32 = 5;
}

/// `MailResponseResult` — the outcome code. Note the gap: 7..=13 are not 1.12 values, and the
/// range resumes at 14. A closed enum over this field would have to invent names for the hole.
///
/// upstream: classic/src/game/Globals/SharedDefines.h:1871-1886.
pub mod result {
    /// `MAIL_OK`.
    pub const OK: u32 = 0;
    /// `MAIL_ERR_EQUIP_ERROR` — the only code that selects the equip-error tail.
    pub const ERR_EQUIP_ERROR: u32 = 1;
    /// `MAIL_ERR_CANNOT_SEND_TO_SELF`.
    pub const ERR_CANNOT_SEND_TO_SELF: u32 = 2;
    /// `MAIL_ERR_NOT_ENOUGH_MONEY`.
    pub const ERR_NOT_ENOUGH_MONEY: u32 = 3;
    /// `MAIL_ERR_RECIPIENT_NOT_FOUND`.
    pub const ERR_RECIPIENT_NOT_FOUND: u32 = 4;
    /// `MAIL_ERR_NOT_YOUR_TEAM`.
    pub const ERR_NOT_YOUR_TEAM: u32 = 5;
    /// `MAIL_ERR_INTERNAL_ERROR` — the generic failure, and the honest answer when the real reason
    /// cannot be named: every other code asserts something specific.
    pub const ERR_INTERNAL_ERROR: u32 = 6;
    /// `MAIL_ERR_DISABLED_FOR_TRIAL_ACC`.
    pub const ERR_DISABLED_FOR_TRIAL_ACC: u32 = 14;
    /// `MAIL_ERR_RECIPIENT_CAP_REACHED`.
    pub const ERR_RECIPIENT_CAP_REACHED: u32 = 15;
    /// `MAIL_ERR_CANT_SEND_WRAPPED_COD`.
    pub const ERR_CANT_SEND_WRAPPED_COD: u32 = 16;
    /// `MAIL_ERR_MAIL_AND_CHAT_SUSPENDED`.
    pub const ERR_MAIL_AND_CHAT_SUSPENDED: u32 = 17;
    /// `MAIL_ERR_TOO_MANY_ATTACHMENTS`.
    pub const ERR_TOO_MANY_ATTACHMENTS: u32 = 18;
    /// `MAIL_ERR_MAIL_ATTACHMENT_INVALID`.
    pub const ERR_MAIL_ATTACHMENT_INVALID: u32 = 19;
}

/// `MAIL_ERR_EQUIP_ERROR` — the error code that selects the equip-error tail of
/// [`send_mail_result`]. Re-exported at the module root because the tail selection reads better
/// without the path. upstream: classic/src/game/Globals/SharedDefines.h:1874.
pub const MAIL_ERR_EQUIP_ERROR: u32 = result::ERR_EQUIP_ERROR;
/// `MAIL_ITEM_TAKEN` — the action that selects the item tail of [`send_mail_result`].
/// upstream: classic/src/game/Globals/SharedDefines.h:1865.
pub const MAIL_ITEM_TAKEN: u32 = action::ITEM_TAKEN;

/// The attached item's fields, all zero when a mail carries no attachment.
///
/// 1.12 allows at most one attachment per mail (`// 1.12.1 can have only single item`), so this is
/// one block, not a list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MailItem {
    /// `item->GetEntry()`.
    pub entry: u32,
    /// The permanent enchantment id (`PERM_ENCHANTMENT_SLOT`).
    pub enchant_id: u32,
    /// `GetItemRandomPropertyId()` — the reference's comment says "can be negative", and it is cast
    /// to `uint32`, so the sign rides as a bit pattern.
    pub random_property_id: u32,
    /// `GetItemSuffixFactor()`.
    pub suffix_factor: u32,
    /// Stack size — a `u8`, unlike every other field here.
    pub stack_count: u8,
    /// `GetSpellCharges()` — a signed count cast to `uint32`, so again a bit pattern.
    pub spell_charges: u32,
    /// `ITEM_FIELD_MAXDURABILITY`.
    pub max_durability: u32,
    /// `ITEM_FIELD_DURABILITY`.
    pub durability: u32,
}

/// One row of the mailbox.
///
/// Not `Eq`: `expires_in_days` is an `f32`, because the reference writes a float there.
#[derive(Debug, Clone, PartialEq)]
pub struct MailRecord {
    /// `messageID`.
    pub id: u32,
    /// One of the `MAIL_*` constants. A plain `u8`: it selects the sender arm below by value, and
    /// the reference validates it nowhere.
    pub message_type: u8,
    /// The sender, whose **width depends on `message_type`** — see the module doc. For
    /// [`MAIL_NORMAL`] this is a full player guid; for auction / creature / gameobject it is an id
    /// that will be written as a `u32`; for [`MAIL_ITEM`] no sender is written at all and this is
    /// ignored.
    pub sender: u64,
    /// The subject line.
    pub subject: String,
    /// `itemTextId` — the body text, fetched separately with `CMSG_ITEM_TEXT_QUERY`.
    pub item_text_id: u32,
    /// `Stationery.dbc` id.
    pub stationery: u32,
    /// The single attachment, or all-zero for none.
    pub item: MailItem,
    /// Attached copper.
    pub money: u32,
    /// Cash on delivery.
    pub cash_on_delivery: u32,
    /// The `checked` flag word.
    pub checked: u32,
    /// Days until expiry — `float(expire_time - now) / DAY`, so a fraction, and negative once past.
    pub expires_in_days: f32,
    /// `MailTemplate.dbc` id.
    pub template_id: u32,
}

/// `SMSG_MAIL_LIST_RESULT` — the mailbox contents.
///
/// `mails` must already be filtered (the reference skips deleted and not-yet-delivered mail inside
/// the loop and patches the count afterwards); the count here is `mails.len()`, so the two can
/// never disagree.
///
/// upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::HandleGetMailList` (:550-617).
#[must_use]
pub fn mail_list_result(mails: &[MailRecord]) -> (ServerOpcode, Vec<u8>) {
    let count = u8::try_from(mails.len()).unwrap_or(u8::MAX);
    let mut body = Vec::with_capacity(1 + mails.len() * 80);
    body.push(count);
    for mail in mails.iter().take(usize::from(count)) {
        body.extend_from_slice(&mail.id.to_le_bytes());
        body.push(mail.message_type);
        // The discriminated sender. An unrecognised type writes nothing, exactly as the
        // reference's switch falls through `MAIL_ITEM` and has no `default`.
        match mail.message_type {
            MAIL_NORMAL => body.extend_from_slice(&mail.sender.to_le_bytes()),
            MAIL_AUCTION | MAIL_CREATURE | MAIL_GAMEOBJECT => {
                let id = u32::try_from(mail.sender & 0xFFFF_FFFF).unwrap_or(0);
                body.extend_from_slice(&id.to_le_bytes());
            }
            _ => {}
        }
        body.extend_from_slice(mail.subject.as_bytes());
        body.push(0);
        body.extend_from_slice(&mail.item_text_id.to_le_bytes());
        body.extend_from_slice(&0_u32.to_le_bytes()); // package (Package.dbc), always 0
        body.extend_from_slice(&mail.stationery.to_le_bytes());
        for field in [
            mail.item.entry,
            mail.item.enchant_id,
            mail.item.random_property_id,
            mail.item.suffix_factor,
        ] {
            body.extend_from_slice(&field.to_le_bytes());
        }
        body.push(mail.item.stack_count);
        for field in [
            mail.item.spell_charges,
            mail.item.max_durability,
            mail.item.durability,
            mail.money,
            mail.cash_on_delivery,
            mail.checked,
        ] {
            body.extend_from_slice(&field.to_le_bytes());
        }
        body.extend_from_slice(&mail.expires_in_days.to_le_bytes());
        body.extend_from_slice(&mail.template_id.to_le_bytes());
    }
    (SMSG_MAIL_LIST_RESULT, body)
}

/// `SMSG_SEND_MAIL_RESULT` — the answer to any mailbox action.
///
/// The signature mirrors `Player::SendMailResult` exactly, including its three defaulted trailing
/// arguments, because the tail is not a caller's choice: it is an if / else-if on `(error, action)`
/// in that order. An equip error wins over an item-taken pair, and everything else sends no tail.
/// Deriving it here means a caller cannot ask for a shape the reference never produces — pass `0`
/// for whichever trailing values do not apply, as upstream's defaults do.
///
/// Note that `item` is the item **entry**, despite the reference naming the parameter `item_guid`
/// (and hedging in its own comment, `// item guid low?`): the one success call site passes
/// `itemId` (`MailHandler.cpp:495`).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendMailResult` (:3055-3068).
#[must_use]
pub fn send_mail_result(
    mail_id: u32,
    action: u32,
    error: u32,
    equip_error: u32,
    item: u32,
    item_count: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(20);
    body.extend_from_slice(&mail_id.to_le_bytes());
    body.extend_from_slice(&action.to_le_bytes());
    body.extend_from_slice(&error.to_le_bytes());
    // The reference's if / else-if, in its order: an equip error wins, and only then does an
    // item-taken action get its pair. Every other combination sends no tail at all.
    if error == result::ERR_EQUIP_ERROR {
        body.extend_from_slice(&equip_error.to_le_bytes());
    } else if action == action::ITEM_TAKEN {
        body.extend_from_slice(&item.to_le_bytes());
        body.extend_from_slice(&item_count.to_le_bytes());
    }
    (SMSG_SEND_MAIL_RESULT, body)
}

/// `SMSG_ITEM_TEXT_QUERY_RESPONSE` — a mail's body text.
///
/// upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::HandleItemTextQuery`
/// (:642-645) — `data << itemTextId; data << sObjectMgr.GetItemText(itemTextId);`
#[must_use]
pub fn item_text_query_response(item_text_id: u32, text: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(5 + text.len());
    body.extend_from_slice(&item_text_id.to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    (SMSG_ITEM_TEXT_QUERY_RESPONSE, body)
}

/// `SMSG_RECEIVED_MAIL` — new mail has arrived. The body is a `uint32` the reference always writes
/// as zero.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendNewMail` (:3071-3076).
#[must_use]
pub fn received_mail() -> (ServerOpcode, Vec<u8>) {
    (SMSG_RECEIVED_MAIL, 0_u32.to_le_bytes().to_vec())
}

/// The "no unread mail" sentinel for [`query_next_mail_time`]: `float(-86400.0f)`, one day in the
/// past. upstream: `WorldSession::HandleQueryNextMailTime`.
pub const NO_UNREAD_MAIL: f32 = -86400.0;

/// `MSG_QUERY_NEXT_MAIL_TIME` (server half) — a single `f32`: `0` when unread mail is waiting,
/// [`NO_UNREAD_MAIL`] when none is.
///
/// The reference reserves 8 bytes and writes 4; the reserve is a hint, not the body size.
///
/// upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::HandleQueryNextMailTime`
/// (:712-720).
#[must_use]
pub fn query_next_mail_time(has_unread: bool) -> (ServerOpcode, Vec<u8>) {
    let seconds: f32 = if has_unread { 0.0 } else { NO_UNREAD_MAIL };
    (MSG_QUERY_NEXT_MAIL_TIME, seconds.to_le_bytes().to_vec())
}

/// A parsed `CMSG_SEND_MAIL` — a compose attempt from a mailbox.
///
/// `stationery` and `package` are read and then ignored server-side (the reference always stores
/// player mail as `MAIL_STATIONERY_DEFAULT`), and the trailing `u64` + `u8` are read as `unk3`/
/// `unk4`, both documented `// const 0` — consumed to keep the reader aligned, never interpreted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendMail {
    /// The mailbox the client is standing at.
    pub mailbox: u64,
    /// The addressee's character name.
    pub receiver: String,
    /// The subject line.
    pub subject: String,
    /// The letter body.
    pub body: String,
    /// The attached item's guid, or `0` for none.
    pub item: u64,
    /// Attached copper.
    pub money: u32,
    /// Cash on delivery.
    pub cash_on_delivery: u32,
}

/// Parses a `CMSG_SEND_MAIL` body.
///
/// upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::HandleSendMail` (:72-94) —
/// `recv_data >> mailboxGuid >> receiver; recv_data >> subject; recv_data >> body; recv_data >>
/// unk1 >> unk2; recv_data >> itemGuid; recv_data >> money >> COD; recv_data >> unk3; recv_data >>
/// unk4;` — `unk1`/`unk2` are the stationery/package choice the reference discards, and `unk3`/
/// `unk4` are its own `// const 0` comments.
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the fixed-width fields require.
pub fn read_send_mail(body: &[u8]) -> io::Result<SendMail> {
    let mut cursor = body;
    let mailbox = read_u64_le(&mut cursor)?;
    let receiver = read_cstring(&mut cursor)?;
    let subject = read_cstring(&mut cursor)?;
    let body_text = read_cstring(&mut cursor)?;
    let _stationery = read_u32_le(&mut cursor)?;
    let _package = read_u32_le(&mut cursor)?;
    let item = read_u64_le(&mut cursor)?;
    let money = read_u32_le(&mut cursor)?;
    let cash_on_delivery = read_u32_le(&mut cursor)?;
    let _unk3 = read_u64_le(&mut cursor)?;
    let _unk4 = read_u8(&mut cursor)?;
    Ok(SendMail {
        mailbox,
        receiver,
        subject,
        body: body_text,
        item,
        money,
        cash_on_delivery,
    })
}

/// A mailbox action naming one mail — the shape shared by `CMSG_MAIL_TAKE_MONEY`,
/// `CMSG_MAIL_TAKE_ITEM`, `CMSG_MAIL_MARK_AS_READ`, `CMSG_MAIL_RETURN_TO_SENDER`,
/// `CMSG_MAIL_DELETE` and `CMSG_MAIL_CREATE_TEXT_ITEM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailAction {
    /// The mailbox the client is standing at; the reference validates it with `CheckMailBox`.
    pub mailbox: u64,
    /// The mail being acted on.
    pub mail_id: u32,
}

/// Parses the `guid + u32 mailId` body six inbound mail opcodes share.
///
/// `CMSG_MAIL_CREATE_TEXT_ITEM` appends a `uint32` the reference reads and throws away
/// (`recv_data.read_skip<uint32>(); // mailTemplateId, non need`), so it parses with this too —
/// a trailing field nobody reads needs no representation.
///
/// upstream: classic/src/game/Mails/MailHandler.cpp `HandleMailMarkAsRead` (:282-287) and its five
/// siblings, all `recv_data >> mailboxGuid; recv_data >> mailId;`.
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 12 bytes it must carry.
pub fn read_mail_action(body: &[u8]) -> io::Result<MailAction> {
    let mut cursor = body;
    Ok(MailAction {
        mailbox: read_u64_le(&mut cursor)?,
        mail_id: read_u32_le(&mut cursor)?,
    })
}

/// Parses a `CMSG_GET_MAIL_LIST` body: the mailbox guid, and nothing else.
///
/// upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::HandleGetMailList` (:540-543).
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than a guid.
pub fn read_get_mail_list(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A parsed `CMSG_ITEM_TEXT_QUERY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemTextQuery {
    /// The text id being asked for.
    pub item_text_id: u32,
    /// The mail it belongs to. The reference's own comment admits this "can be item id in bag, but
    /// it is also mail id".
    pub mail_id: u32,
    /// Read and unused upstream — "maybe something like state - 0x70000000".
    pub unknown: u32,
}

/// Parses a `CMSG_ITEM_TEXT_QUERY` body.
///
/// upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::HandleItemTextQuery` (:630-636)
/// — `recv_data >> itemTextId >> mailId >> unk;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 12 bytes it must carry.
pub fn read_item_text_query(body: &[u8]) -> io::Result<ItemTextQuery> {
    let mut cursor = body;
    Ok(ItemTextQuery {
        item_text_id: read_u32_le(&mut cursor)?,
        mail_id: read_u32_le(&mut cursor)?,
        unknown: read_u32_le(&mut cursor)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(message_type: u8, sender: u64) -> MailRecord {
        MailRecord {
            id: 7,
            message_type,
            sender,
            subject: "Auction successful".to_owned(),
            item_text_id: 0,
            stationery: 41,
            item: MailItem::default(),
            money: 1234,
            cash_on_delivery: 0,
            checked: 1,
            expires_in_days: 30.0,
            template_id: 0,
        }
    }

    /// The sender's WIDTH depends on the message type, and one arm writes nothing at all. Getting
    /// this wrong shifts every following field in every following mail, so the whole mailbox
    /// breaks rather than one row.
    #[test]
    fn the_sender_width_follows_the_message_type() {
        // Arrange / Act
        let (_, normal) = mail_list_result(&[mail(MAIL_NORMAL, 0xF130_0000_0001_2345)]);
        let (_, auction) = mail_list_result(&[mail(MAIL_AUCTION, 99)]);
        let (_, item) = mail_list_result(&[mail(MAIL_ITEM, 5)]);

        // Assert: 8 bytes, 4 bytes, and none — so each body differs in length by exactly that.
        assert_eq!(
            normal.len() - auction.len(),
            4,
            "guid is 4 wider than an id"
        );
        assert_eq!(auction.len() - item.len(), 4, "MAIL_ITEM writes no sender");
        assert_eq!(
            normal.get(6..14),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..]),
            "the player guid follows id + type",
        );
        assert_eq!(
            auction.get(6..10),
            Some(&99_u32.to_le_bytes()[..]),
            "the auction id follows id + type",
        );
    }

    /// A message type outside the reference's five writes no sender, because upstream's switch has
    /// no `default` arm. The typed crate could not express this at all: its `Mail_MailType` has no
    /// `Item` variant, so a single type-5 row made the WHOLE list unserializable.
    #[test]
    fn an_unknown_message_type_writes_no_sender() {
        // Arrange / Act
        let (_, unknown) = mail_list_result(&[mail(99, 1234)]);
        let (_, item) = mail_list_result(&[mail(MAIL_ITEM, 1234)]);

        // Assert
        assert_eq!(unknown.len(), item.len());
        assert_eq!(unknown.get(1..5), Some(&7_u32.to_le_bytes()[..]), "id");
        assert_eq!(unknown.get(5), Some(&99), "the type rides as itself");
    }

    /// An empty mailbox is one zero byte — no trailing code, unlike the vendor list.
    #[test]
    fn an_empty_mailbox_is_a_single_zero_count() {
        // Arrange / Act
        let (opcode, body) = mail_list_result(&[]);

        // Assert
        assert_eq!(opcode, SMSG_MAIL_LIST_RESULT);
        assert_eq!(body, vec![0]);
    }

    /// The record's field order, pinned against the `<<` sequence. The stack count is the one `u8`
    /// among a run of `u32`s, which is exactly the sort of field a transcription slips on.
    #[test]
    fn the_record_layout_matches_the_reference_sequence() {
        // Arrange
        let mut m = mail(MAIL_AUCTION, 42);
        m.subject = "hi".to_owned();
        m.item = MailItem {
            entry: 4540,
            enchant_id: 7,
            random_property_id: 0xFFFF_FFFF,
            suffix_factor: 3,
            stack_count: 20,
            spell_charges: 0xFFFF_FFFB,
            max_durability: 100,
            durability: 55,
        };

        // Act
        let (_, body) = mail_list_result(&[m]);

        // Assert: count(1) + id(4) + type(1) + sender(4) + "hi\0"(3) = 13, then the fixed tail.
        assert_eq!(body.get(10..13), Some(&b"hi\0"[..]));
        let tail = body.get(13..).expect("the record has a tail");
        let u32_at = |n: usize| {
            tail.get(n * 4..n * 4 + 4)
                .and_then(|c| c.try_into().ok())
                .map(u32::from_le_bytes)
        };
        assert_eq!(u32_at(0), Some(0), "item_text_id");
        assert_eq!(u32_at(1), Some(0), "package, always 0");
        assert_eq!(u32_at(2), Some(41), "stationery");
        assert_eq!(u32_at(3), Some(4540), "item entry");
        assert_eq!(u32_at(4), Some(7), "enchant");
        assert_eq!(
            u32_at(5),
            Some(0xFFFF_FFFF),
            "random property, a bit pattern"
        );
        assert_eq!(u32_at(6), Some(3), "suffix factor");
        assert_eq!(tail.get(28), Some(&20), "stack count is a u8, not a u32");
    }

    /// The result tail is derived from `(error, action)` in the reference's order, and each shape
    /// is a different length.
    #[test]
    fn the_mail_result_tail_is_derived_from_the_action_and_error() {
        // The two selector codes, pinned to the header. I first wrote EQUIP_ERROR as 4
        // from memory; it is 1, and nothing but reading SharedDefines.h would have said so.
        assert_eq!(MAIL_ERR_EQUIP_ERROR, 1, "SharedDefines.h:1874");
        assert_eq!(MAIL_ITEM_TAKEN, 2, "SharedDefines.h:1865");

        // Arrange / Act
        let (opcode, plain) = send_mail_result(3, action::SEND, result::OK, 0, 0, 0);
        let (_, equip) =
            send_mail_result(3, action::ITEM_TAKEN, result::ERR_EQUIP_ERROR, 8, 77, 12);
        let (_, taken) = send_mail_result(3, action::ITEM_TAKEN, result::OK, 0, 77, 12);
        // An ITEM_TAKEN action whose error is neither OK nor an equip error still gets the pair:
        // upstream's `else if` tests the ACTION, not the error. `MailHandler.cpp:419` sends
        // exactly this shape.
        let (_, other_err) =
            send_mail_result(3, action::ITEM_TAKEN, result::ERR_INTERNAL_ERROR, 0, 0, 0);
        assert_eq!(
            other_err.len(),
            20,
            "the pair rides even on an unrelated error"
        );

        // Assert
        assert_eq!(opcode, SMSG_SEND_MAIL_RESULT);
        assert_eq!(plain.len(), 12, "id + action + error");
        assert_eq!(equip.len(), 16);
        assert_eq!(taken.len(), 20);
        assert_eq!(
            equip.get(12..16),
            Some(&8_u32.to_le_bytes()[..]),
            "the equip error wins over the item pair, even though ITEM_TAKEN was the action",
        );
        assert_eq!(
            taken.get(12..16),
            Some(&77_u32.to_le_bytes()[..]),
            "item entry"
        );
        assert_eq!(taken.get(16..20), Some(&12_u32.to_le_bytes()[..]), "count");
    }

    /// The next-mail-time sentinel is a whole day in the past, not zero — zero MEANS unread mail.
    #[test]
    fn the_next_mail_time_sentinel_is_a_day_in_the_past() {
        // Arrange / Act
        let (opcode, unread) = query_next_mail_time(true);
        let (_, none) = query_next_mail_time(false);

        // Assert
        assert_eq!(opcode, MSG_QUERY_NEXT_MAIL_TIME);
        assert_eq!(unread, 0.0_f32.to_le_bytes().to_vec());
        assert_eq!(none, (-86400.0_f32).to_le_bytes().to_vec());
        assert_eq!(unread.len(), 4, "the reference reserves 8 and writes 4");
    }

    /// The compose body against the reference's read sequence: guid, three cstrings, two
    /// discarded `u32`s, the item guid, money, COD, then the 9-byte `unk3`/`unk4` tail.
    #[test]
    fn a_send_mail_body_reads_in_the_reference_order() {
        // Arrange: benilla's client-side builder, written independently from the same reference.
        let body = crate::messages::send_mail(
            0xDEAD_BEEF,
            "Recipient",
            "Subject line",
            "Body text",
            41,
            0,
            0xF130_0000_0001_2345,
            1234,
            0,
        );

        // Act
        let mail = read_send_mail(&body).expect("a well-formed compose body parses");

        // Assert
        assert_eq!(mail.mailbox, 0xDEAD_BEEF);
        assert_eq!(mail.receiver, "Recipient");
        assert_eq!(mail.subject, "Subject line");
        assert_eq!(mail.body, "Body text");
        assert_eq!(mail.item, 0xF130_0000_0001_2345);
        assert_eq!(mail.money, 1234);
        assert_eq!(mail.cash_on_delivery, 0);
    }

    /// A body truncated inside the 9-byte discarded tail is still an error, not a silent partial
    /// parse — the reference reads those bytes too, even though it never interprets them.
    #[test]
    fn a_send_mail_body_missing_its_discarded_tail_is_refused() {
        // Arrange: everything but the trailing unk3/unk4.
        let mut body = crate::messages::send_mail(1, "R", "S", "B", 41, 0, 0, 0, 0);
        body.truncate(body.len() - 5);

        // Act / Assert
        assert!(read_send_mail(&body).is_err());
    }

    /// Six inbound opcodes share one body, and the guid comes first.
    #[test]
    fn a_mail_action_is_the_mailbox_then_the_mail_id() {
        // Arrange
        let mut body = 0xDEAD_BEEF_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&99_u32.to_le_bytes());

        // Act / Assert
        assert_eq!(
            read_mail_action(&body).expect("12 bytes is a complete action"),
            MailAction {
                mailbox: 0xDEAD_BEEF,
                mail_id: 99
            }
        );
        assert!(read_mail_action(&[0; 11]).is_err(), "11 bytes is one short");
    }

    /// `CMSG_MAIL_CREATE_TEXT_ITEM` appends a `uint32` the reference reads and discards, so the
    /// same parser handles it — a trailing field nobody reads needs no representation.
    #[test]
    fn the_create_text_item_tail_is_ignored_not_rejected() {
        // Arrange: the 16-byte form.
        let mut body = 1_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&2_u32.to_le_bytes());
        body.extend_from_slice(&3_u32.to_le_bytes());

        // Act / Assert
        assert_eq!(
            read_mail_action(&body).expect("the longer form parses"),
            MailAction {
                mailbox: 1,
                mail_id: 2
            }
        );
    }
}
