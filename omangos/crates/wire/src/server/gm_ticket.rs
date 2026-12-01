//! The GM help-ticket family: the player-facing create / view / update / abandon of one ticket,
//! plus the post-resolution survey.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_GMTICKET_CREATE` `0x205` | in  | see [`GmTicketCreate`] |
//! | `SMSG_GMTICKET_CREATE` `0x206` | out | `u32` response |
//! | `CMSG_GMTICKET_UPDATETEXT` `0x207` | in  | a lone C-string |
//! | `SMSG_GMTICKET_UPDATETEXT` `0x208` | out | `u32` response |
//! | `CMSG_GMTICKET_GETTICKET` `0x211` | in  | empty |
//! | `SMSG_GMTICKET_GETTICKET` `0x212` | out | see [`ticket`] / [`ticket_status`] |
//! | `CMSG_GMTICKET_DELETETICKET` `0x217` | in  | empty |
//! | `SMSG_GMTICKET_DELETETICKET` `0x218` | out | `u32` response |
//! | `CMSG_GMTICKET_SYSTEMSTATUS` `0x21A` | in  | empty |
//! | `SMSG_GMTICKET_SYSTEMSTATUS` `0x21B` | out | `u32` queue status |
//! | `CMSG_GMSURVEY_SUBMIT` `0x32A` | in  | see [`GmSurveySubmit`] |
//!
//! ## Every reply but one is a bare `u32`
//!
//! `SendGMTicketResult` is `data << result` under whichever opcode it was handed, so five of the
//! six outbound packets share one module-private `result` helper and differ only in the opcode
//! and in which enum the number comes from — `GMTicketSystemStatus` for the status poll, `GMTicketStatus` for the
//! ticket-less get, `GMTicketResponse` for create / update / delete. The numbers are read from
//! `GMTicketMgr.h` and asserted against their lines in this module's tests.
//!
//! ## `SMSG_GMTICKET_GETTICKET` is two packets under one opcode
//!
//! With a ticket to show it is `SendGMTicket`: a status word, the text, the category, three age
//! floats and two flag bytes. With none — or a closed queue — it is `SendGMTicketResult` with
//! `GMTICKET_STATUS_DEFAULT`, four bytes total. The `WorldPacket data(SMSG_GMTICKET_GETTICKET, 4)`
//! reserve in `SendGMTicket` is the usual lie: the body it writes is never four bytes.
//!
//! ## `CMSG_GMTICKET_UPDATETEXT` — where this port follows CMaNGOS against the typed model
//!
//! `HandleGMTicketUpdateTextOpcode` reads **one C-string and nothing else**. The
//! `wow_world_messages` model reads a leading `GmTicketType` byte first, and says so in its own
//! field comment: *"cmangos does not have this field, vmangos does."* Two servers disagree about
//! whether the 1.12 client puts a category byte in front of the text, and the field is the last
//! one either way, so nothing downstream can tell them apart by desynchronising.
//!
//! This port's spec is CMaNGOS (`AGENTS.md`), so the reader below takes the whole body as the
//! message. **That is a default, not a finding.** "CMaNGOS wins" answers what this server should
//! *write*; an inbound layout asks what the client *sends*, and vmangos is the better oracle for
//! that question. See `crates/wire/FORK.md` for the open record and the one-packet resolution:
//! watch this opcode's body length against the text typed — `len + 1` means CMaNGOS is right,
//! `len + 2` means vmangos is.
//!
//! ## `CMSG_GMSURVEY_SUBMIT`'s question run is zero-terminated, not a fixed ten
//!
//! `HandleGMSurveySubmitOpcode` loops at most `MAX_GMSURVEY_QUESTIONS` (10) times and **breaks on
//! the first `questionId == 0`**, reading the trailing comment straight after that zero word. A
//! reader that always consumes ten `{u32, u8, CString}` records — as the typed model does — walks
//! off the end of a short survey and mis-reads the comment.

use std::io;

use crate::opcodes::{
    SMSG_GMTICKET_CREATE, SMSG_GMTICKET_DELETETICKET, SMSG_GMTICKET_GETTICKET,
    SMSG_GMTICKET_SYSTEMSTATUS, SMSG_GMTICKET_UPDATETEXT, ServerOpcode,
};
use crate::primitives::{read_cstring, read_f32_le, read_u8, read_u32_le};

/// `GMTICKET_QUEUE_STATUS_DISABLED` — the queue is closed and takes no tickets.
/// upstream: classic/src/game/GMTickets/GMTicketMgr.h:33.
pub const QUEUE_STATUS_DISABLED: u32 = 0;
/// `GMTICKET_QUEUE_STATUS_ENABLED` — the queue is open.
/// upstream: classic/src/game/GMTickets/GMTicketMgr.h:34.
pub const QUEUE_STATUS_ENABLED: u32 = 1;

/// `GMTICKET_STATUS_DBERROR`. upstream: classic/src/game/GMTickets/GMTicketMgr.h:39.
pub const STATUS_DBERROR: u32 = 0x00;
/// `GMTICKET_STATUS_HASTEXT` — the get-ticket reply carries a ticket.
/// upstream: classic/src/game/GMTickets/GMTicketMgr.h:40.
pub const STATUS_HASTEXT: u32 = 0x06;
/// `GMTICKET_STATUS_DEFAULT` — the get-ticket reply for a player with no ticket.
/// upstream: classic/src/game/GMTickets/GMTicketMgr.h:41.
pub const STATUS_DEFAULT: u32 = 0x0A;

/// `GMTICKET_RESPONSE_NOT_EXIST`. upstream: classic/src/game/GMTickets/GMTicketMgr.h:46.
pub const RESPONSE_NOT_EXIST: u32 = 0;
/// `GMTICKET_RESPONSE_ALREADY_EXIST`. upstream: classic/src/game/GMTickets/GMTicketMgr.h:47.
pub const RESPONSE_ALREADY_EXIST: u32 = 1;
/// `GMTICKET_RESPONSE_CREATE_SUCCESS`. upstream: classic/src/game/GMTickets/GMTicketMgr.h:48.
pub const RESPONSE_CREATE_SUCCESS: u32 = 2;
/// `GMTICKET_RESPONSE_CREATE_ERROR`. upstream: classic/src/game/GMTickets/GMTicketMgr.h:49.
pub const RESPONSE_CREATE_ERROR: u32 = 3;
/// `GMTICKET_RESPONSE_UPDATE_SUCCESS`. upstream: classic/src/game/GMTickets/GMTicketMgr.h:50.
pub const RESPONSE_UPDATE_SUCCESS: u32 = 4;
/// `GMTICKET_RESPONSE_UPDATE_ERROR`. upstream: classic/src/game/GMTickets/GMTicketMgr.h:51.
pub const RESPONSE_UPDATE_ERROR: u32 = 5;
/// `GMTICKET_RESPONSE_TICKET_DELETED` — the abandon took. Note the gap: there is no 6, 7 or 8.
/// upstream: classic/src/game/GMTickets/GMTicketMgr.h:52.
pub const RESPONSE_TICKET_DELETED: u32 = 9;

/// `MAX_GMSURVEY_QUESTIONS` — the hardcoded ceiling on question/answer pairs in one survey.
/// upstream: classic/src/game/Server/DBCStructure.h:473.
pub const MAX_SURVEY_QUESTIONS: usize = 10;

/// The `SendGMTicketResult` body: one `u32` and nothing else, under whichever opcode the caller
/// names.
///
/// Module-private: every caller goes through the opcode-specific wrapper below, so the opcode and
/// its body can never be paired by hand at a call site.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp `WorldSession::SendGMTicketResult`
/// (:28-33) — `WorldPacket data(Opcodes(opcode), 4); data << result;`
#[must_use]
fn result(opcode: ServerOpcode, code: u32) -> (ServerOpcode, Vec<u8>) {
    (opcode, code.to_le_bytes().to_vec())
}

/// `SMSG_GMTICKET_SYSTEMSTATUS` — whether the queue is taking tickets.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMTicketSystemStatusOpcode` (:53-56).
#[must_use]
pub fn system_status(open: bool) -> (ServerOpcode, Vec<u8>) {
    result(
        SMSG_GMTICKET_SYSTEMSTATUS,
        if open {
            QUEUE_STATUS_ENABLED
        } else {
            QUEUE_STATUS_DISABLED
        },
    )
}

/// `SMSG_GMTICKET_GETTICKET` in its short form: a lone status word, with no ticket behind it.
/// `GMTICKET_STATUS_DEFAULT` is what both a closed queue and a player with nothing filed get.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMTicketGetTicketOpcode` (:58-67).
#[must_use]
pub fn ticket_status(status: u32) -> (ServerOpcode, Vec<u8>) {
    result(SMSG_GMTICKET_GETTICKET, status)
}

/// `SMSG_GMTICKET_CREATE` — the outcome of filing a ticket.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMTicketCreateOpcode` (:69-149).
#[must_use]
pub fn create_result(code: u32) -> (ServerOpcode, Vec<u8>) {
    result(SMSG_GMTICKET_CREATE, code)
}

/// `SMSG_GMTICKET_UPDATETEXT` — the outcome of editing a ticket.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMTicketUpdateTextOpcode` (:151-176).
#[must_use]
pub fn update_result(code: u32) -> (ServerOpcode, Vec<u8>) {
    result(SMSG_GMTICKET_UPDATETEXT, code)
}

/// `SMSG_GMTICKET_DELETETICKET` — the outcome of abandoning a ticket.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMTicketDeleteTicketOpcode` (:178-190).
#[must_use]
pub fn delete_result(code: u32) -> (ServerOpcode, Vec<u8>) {
    result(SMSG_GMTICKET_DELETETICKET, code)
}

/// The ticket the client is shown, as `SendGMTicket` writes it.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp `WorldSession::SendGMTicket`
/// (:35-51).
#[derive(Debug, Clone, PartialEq)]
pub struct TicketView<'a> {
    /// The ticket body. The reference's own comment caps it at 1999 bytes; nothing on this path
    /// enforces that, and neither does the reference's `<<`.
    pub text: &'a str,
    /// The category the ticket was filed under, as a raw byte.
    pub category: u8,
    /// Days since this ticket entered the queue.
    pub days_since_created: f32,
    /// Days since the OLDEST queued ticket entered. A manager-wide statistic, not this ticket's.
    pub days_oldest_ticket: f32,
    /// Days since that oldest-ticket statistic was last recomputed.
    pub days_last_updated: f32,
    /// `GMTicketEscalationStatus`: 0 unassigned, 1 assigned, 2 escalated.
    pub escalation: u8,
    /// Whether a GM has opened the ticket.
    pub seen_by_gm: u8,
}

/// `SMSG_GMTICKET_GETTICKET` in its long form: the player's open ticket.
///
/// The leading word is `GMTICKET_STATUS_HASTEXT` and not a length — the text that follows is a
/// C-string. The three floats are days, and only the first is about *this* ticket.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp `WorldSession::SendGMTicket`
/// (:41-49) — `data << uint32(GMTICKET_STATUS_HASTEXT); data << ticket.GetText(); data <<
/// uint8(ticket.GetCategory()); data << float(daysTicketAge); data << float(daysOldestTicketAge);
/// data << float(daysLastUpdated); data << uint8(ticket.GetStatus()); data << uint8(ticket.IsSeen());`
#[must_use]
pub fn ticket(view: &TicketView<'_>) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + view.text.len() + 1 + 1 + 12 + 2);
    body.extend_from_slice(&STATUS_HASTEXT.to_le_bytes());
    body.extend_from_slice(view.text.as_bytes());
    body.push(0);
    body.push(view.category);
    body.extend_from_slice(&view.days_since_created.to_le_bytes());
    body.extend_from_slice(&view.days_oldest_ticket.to_le_bytes());
    body.extend_from_slice(&view.days_last_updated.to_le_bytes());
    body.push(view.escalation);
    body.push(view.seen_by_gm);
    (SMSG_GMTICKET_GETTICKET, body)
}

/// One `CMSG_GMTICKET_CREATE` body.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMTicketCreateOpcode` (:83-100).
#[derive(Debug, Clone, PartialEq)]
pub struct GmTicketCreate {
    /// The ticket category, as a raw `uint8`. **Not** an enum: the reference reads it unvalidated
    /// and only tests it for `== 2` (Behaviour/Harassment) to decide whether a chat-log tail
    /// follows. The typed model's `GmTicketType` accepts `1..=10` and refuses the whole frame for
    /// anything else, `0` included.
    pub category: u8,
    /// The map the player filed from, a plain `uint32`.
    pub map_id: u32,
    /// Where they stood.
    pub position: (f32, f32, f32),
    /// The ticket text.
    pub message: String,
    /// The reference's "Reserved for future use" string. Read and never looked at again, but it
    /// is on the wire, so skipping it would shift the Behaviour/Harassment tail.
    pub reserved: String,
    /// The chat-log tail's `(line count, inflated size)`, present only for category 2. The
    /// compressed payload after it is skipped whole — the reference never inflates it
    /// (`recv_data.read_skip(chatDataSizeDeflated)`), where the typed model runs a zlib decoder
    /// with an `.unwrap()` on the result.
    pub chat_data: Option<(u32, u32)>,
}

/// The category whose packet carries a trailing compressed chat log.
/// upstream: `HandleGMTicketCreateOpcode`'s `if (category == 2) // Pre-TBC: "Behavior/Harassment"`.
pub const CATEGORY_BEHAVIOR_HARASSMENT: u8 = 2;

/// Parses a `CMSG_GMTICKET_CREATE` body.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMTicketCreateOpcode` (:83-100) — `recv_data >> category; recv_data >>
/// map >> x >> y >> z; recv_data >> message; recv_data >> reserved;` then, for category 2,
/// `recv_data >> chatDataLineCount; recv_data >> chatDataSizeInflated;` and a `read_skip` of the
/// rest.
///
/// # Errors
/// Returns the underlying I/O error if the body runs out before a field is complete.
pub fn read_create(body: &[u8]) -> io::Result<GmTicketCreate> {
    let mut cursor = body;
    let category = read_u8(&mut cursor)?;
    let map_id = read_u32_le(&mut cursor)?;
    let x = read_f32_le(&mut cursor)?;
    let y = read_f32_le(&mut cursor)?;
    let z = read_f32_le(&mut cursor)?;
    let message = read_cstring(&mut cursor)?;
    let reserved = read_cstring(&mut cursor)?;
    let chat_data = if category == CATEGORY_BEHAVIOR_HARASSMENT {
        let line_count = read_u32_le(&mut cursor)?;
        let inflated_size = read_u32_le(&mut cursor)?;
        Some((line_count, inflated_size))
    } else {
        None
    };
    Ok(GmTicketCreate {
        category,
        map_id,
        position: (x, y, z),
        message,
        reserved,
        chat_data,
    })
}

/// Parses a `CMSG_GMTICKET_UPDATETEXT` body: the whole body is the new ticket text.
///
/// There is **no leading category byte**, which is where CMaNGOS and the typed model part company
/// — see the module doc and `crates/wire/FORK.md`.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMTicketUpdateTextOpcode` (:160-161) — `std::string message; recv_data >>
/// message;`
///
/// # Errors
/// Returns the underlying I/O error if the body carries no NUL terminator.
pub fn read_update_text(body: &[u8]) -> io::Result<String> {
    read_cstring(&mut &body[..])
}

/// One answered question of a `CMSG_GMSURVEY_SUBMIT`.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMSurveySubmitOpcode` (:210-228).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurveyAnswer {
    /// The `GMSurveyQuestions.dbc` id. A `0` here **terminates the run** rather than naming a
    /// question, so it never appears in a parsed answer.
    pub question_id: u32,
    /// The rating, a raw byte (`0..=5` in pre-Wrath, unvalidated on the wire).
    pub answer: u8,
    /// The per-answer comment. Unreachable from the stock UI — only a Lua call sets it — but it
    /// is always on the wire, as an empty C-string if nothing else.
    pub comment: String,
}

/// One `CMSG_GMSURVEY_SUBMIT` body.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMSurveySubmitOpcode` (:205-231).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GmSurveySubmit {
    /// The `GMSurveySurveys.dbc` id.
    pub survey_id: u32,
    /// The answered questions, in wire order — at most [`MAX_SURVEY_QUESTIONS`], and short when
    /// the client terminated the run early with a zero id.
    pub answers: Vec<SurveyAnswer>,
    /// The free-text comment closing the survey.
    pub comment: String,
}

/// Parses a `CMSG_GMSURVEY_SUBMIT` body.
///
/// The question run is **zero-terminated**, not a fixed ten: the reference `break`s on the first
/// `questionId == 0` and reads the closing comment straight after that word. Ten answers is the
/// ceiling, not the shape.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp
/// `WorldSession::HandleGMSurveySubmitOpcode` (:205-231).
///
/// # Errors
/// Returns the underlying I/O error if the body runs out before a field is complete.
pub fn read_survey_submit(body: &[u8]) -> io::Result<GmSurveySubmit> {
    let mut cursor = body;
    let survey_id = read_u32_le(&mut cursor)?;
    let mut answers = Vec::new();
    for _ in 0..MAX_SURVEY_QUESTIONS {
        let question_id = read_u32_le(&mut cursor)?;
        if question_id == 0 {
            break;
        }
        let answer = read_u8(&mut cursor)?;
        let comment = read_cstring(&mut cursor)?;
        answers.push(SurveyAnswer {
            question_id,
            answer,
            comment,
        });
    }
    let comment = read_cstring(&mut cursor)?;
    Ok(GmSurveySubmit {
        survey_id,
        answers,
        comment,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `GMTicketMgr.h` numbers, written from the header rather than from memory — a constant
    /// from memory has been wrong here before (`MAIL_ERR_EQUIP_ERROR` went in as 4; it is 1).
    /// Note the gap before `TICKET_DELETED`: the response enum jumps 5 -> 9.
    #[test]
    fn the_response_codes_match_the_header() {
        // Assert
        assert_eq!(QUEUE_STATUS_DISABLED, 0, "GMTicketMgr.h:33");
        assert_eq!(QUEUE_STATUS_ENABLED, 1, "GMTicketMgr.h:34");
        assert_eq!(STATUS_DBERROR, 0x00, "GMTicketMgr.h:39");
        assert_eq!(STATUS_HASTEXT, 0x06, "GMTicketMgr.h:40");
        assert_eq!(STATUS_DEFAULT, 0x0A, "GMTicketMgr.h:41");
        assert_eq!(RESPONSE_NOT_EXIST, 0, "GMTicketMgr.h:46");
        assert_eq!(RESPONSE_ALREADY_EXIST, 1, "GMTicketMgr.h:47");
        assert_eq!(RESPONSE_CREATE_SUCCESS, 2, "GMTicketMgr.h:48");
        assert_eq!(RESPONSE_CREATE_ERROR, 3, "GMTicketMgr.h:49");
        assert_eq!(RESPONSE_UPDATE_SUCCESS, 4, "GMTicketMgr.h:50");
        assert_eq!(RESPONSE_UPDATE_ERROR, 5, "GMTicketMgr.h:51");
        assert_eq!(RESPONSE_TICKET_DELETED, 9, "GMTicketMgr.h:52 — not 6");
        assert_eq!(MAX_SURVEY_QUESTIONS, 10, "DBCStructure.h:473");
    }

    /// Every result packet is four bytes, and the opcode is the only thing separating them. The
    /// codes ride as little-endian `u32`s, so `9` is `09 00 00 00` and not a lone byte.
    #[test]
    fn each_result_reply_is_one_little_endian_word_under_its_own_opcode() {
        // Arrange / Act
        let (status_opcode, status) = system_status(true);
        let (closed_opcode, closed) = system_status(false);
        let (create_opcode, create) = create_result(RESPONSE_ALREADY_EXIST);
        let (update_opcode, update) = update_result(RESPONSE_UPDATE_ERROR);
        let (delete_opcode, delete) = delete_result(RESPONSE_TICKET_DELETED);
        let (get_opcode, get) = ticket_status(STATUS_DEFAULT);

        // Assert
        assert_eq!(status, vec![1, 0, 0, 0]);
        assert_eq!(closed, vec![0, 0, 0, 0]);
        assert_eq!(create, vec![1, 0, 0, 0]);
        assert_eq!(update, vec![5, 0, 0, 0]);
        assert_eq!(delete, vec![9, 0, 0, 0]);
        assert_eq!(get, vec![0x0A, 0, 0, 0]);
        assert_eq!(status_opcode, SMSG_GMTICKET_SYSTEMSTATUS);
        assert_eq!(closed_opcode, SMSG_GMTICKET_SYSTEMSTATUS);
        assert_eq!(create_opcode, SMSG_GMTICKET_CREATE);
        assert_eq!(update_opcode, SMSG_GMTICKET_UPDATETEXT);
        assert_eq!(delete_opcode, SMSG_GMTICKET_DELETETICKET);
        assert_eq!(get_opcode, SMSG_GMTICKET_GETTICKET);
    }

    /// The long get-ticket reply, byte for byte. The category is a BYTE sitting between the
    /// C-string's NUL and the first float — reading it as a word would slide all three floats and
    /// both trailing flags.
    #[test]
    fn the_ticket_view_is_status_text_category_three_floats_then_two_flags() {
        // Arrange / Act
        let (opcode, body) = ticket(&TicketView {
            text: "hi",
            category: 6,
            days_since_created: 1.5,
            days_oldest_ticket: -1.0,
            days_last_updated: -1.0,
            escalation: 2,
            seen_by_gm: 1,
        });

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&6_u32.to_le_bytes()); // GMTICKET_STATUS_HASTEXT
        expected.extend_from_slice(b"hi\0");
        expected.push(6); // category, a BYTE
        expected.extend_from_slice(&1.5_f32.to_le_bytes());
        expected.extend_from_slice(&(-1.0_f32).to_le_bytes());
        expected.extend_from_slice(&(-1.0_f32).to_le_bytes());
        expected.push(2); // escalation
        expected.push(1); // seen by a gm
        assert_eq!(opcode, SMSG_GMTICKET_GETTICKET);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 4 + 3 + 1 + 12 + 2);
    }

    /// An empty ticket body still writes its NUL, so the shortest long-form reply is 20 bytes —
    /// sixteen more than the short form under the same opcode.
    #[test]
    fn an_empty_ticket_text_is_one_nul_not_an_omitted_field() {
        // Arrange / Act
        let (_, long) = ticket(&TicketView {
            text: "",
            category: 0,
            days_since_created: 0.0,
            days_oldest_ticket: 0.0,
            days_last_updated: 0.0,
            escalation: 0,
            seen_by_gm: 0,
        });
        let (_, short) = ticket_status(STATUS_DEFAULT);

        // Assert
        assert_eq!(long.len(), 4 + 1 + 1 + 12 + 2);
        assert_eq!(short.len(), 4);
        assert_eq!(long.get(4), Some(&0_u8), "the text's terminator");
    }

    /// A plain (non-harassment) create: category byte, map word, three floats, two C-strings, and
    /// NO chat-log tail. Built from the reference's `>>` order, and the two strings matter — a
    /// reader that drops `reserved` would find the harassment tail one string early.
    #[test]
    fn a_plain_create_reads_two_strings_and_no_chat_tail() {
        // Arrange
        let mut body = vec![1_u8]; // category: Stuck
        body.extend_from_slice(&0_u32.to_le_bytes()); // map: Eastern Kingdoms
        body.extend_from_slice(&(-8949.95_f32).to_le_bytes());
        body.extend_from_slice(&(-132.49_f32).to_le_bytes());
        body.extend_from_slice(&83.53_f32.to_le_bytes());
        body.extend_from_slice(b"stuck in a rock\0");
        body.extend_from_slice(b"\0"); // reserved, empty

        // Act
        let create = read_create(&body).expect("the reference layout parses");

        // Assert
        assert_eq!(create.category, 1);
        assert_eq!(create.map_id, 0);
        assert_eq!(create.position, (-8949.95, -132.49, 83.53));
        assert_eq!(create.message, "stuck in a rock");
        assert_eq!(create.reserved, "");
        assert_eq!(create.chat_data, None);
    }

    /// Category 2 — and ONLY category 2 — carries the two chat-log words. The compressed payload
    /// after them is not read at all: the reference `read_skip`s it rather than inflating it.
    #[test]
    fn only_category_two_carries_the_chat_log_words() {
        // Arrange
        let mut body = vec![CATEGORY_BEHAVIOR_HARASSMENT];
        body.extend_from_slice(&1_u32.to_le_bytes()); // map
        body.extend_from_slice(&0.0_f32.to_le_bytes());
        body.extend_from_slice(&0.0_f32.to_le_bytes());
        body.extend_from_slice(&0.0_f32.to_le_bytes());
        body.extend_from_slice(b"he said a bad word\0");
        body.extend_from_slice(b"\0");
        body.extend_from_slice(&3_u32.to_le_bytes()); // line count
        body.extend_from_slice(&512_u32.to_le_bytes()); // inflated size
        body.extend_from_slice(&[0x78, 0x9C, 0xDE, 0xAD]); // deflate stream, never inflated

        // Act
        let create = read_create(&body).expect("the reference layout parses");

        // Assert
        assert_eq!(create.chat_data, Some((3, 512)));
        assert_eq!(create.message, "he said a bad word");
    }

    /// A create truncated inside its position is an error, not three zeroed floats — a zeroed
    /// position would file the ticket at the map's origin.
    #[test]
    fn a_truncated_create_is_refused_rather_than_zero_filled() {
        // Arrange / Act
        let mut body = vec![1_u8];
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&0.0_f32.to_le_bytes());

        // Assert
        assert!(read_create(&body).is_err());
    }

    /// The update body is the WHOLE text, starting at byte zero. This is the CMaNGOS shape: a
    /// reader that consumed a leading category byte first would return "i" here, not "hi".
    #[test]
    fn the_update_body_starts_at_byte_zero_with_no_category_in_front() {
        // Arrange / Act
        let text = read_update_text(b"hi\0").expect("a terminated string parses");

        // Assert
        assert_eq!(text, "hi");
    }

    /// A survey that answers three questions and stops: the zero word ENDS the run, and the
    /// closing comment sits immediately after it. A fixed-ten reader would consume the comment as
    /// a fourth answer's fields and then run off the end.
    #[test]
    fn a_short_survey_ends_at_the_zero_question_and_the_comment_follows_it() {
        // Arrange
        let mut body = Vec::new();
        body.extend_from_slice(&9_u32.to_le_bytes()); // survey id
        for (id, rating) in [(11_u32, 5_u8), (12, 4), (13, 0)] {
            body.extend_from_slice(&id.to_le_bytes());
            body.push(rating);
            body.extend_from_slice(b"\0"); // per-answer comment, empty as the stock UI sends it
        }
        body.extend_from_slice(&0_u32.to_le_bytes()); // terminator
        body.extend_from_slice(b"thanks\0");

        // Act
        let survey = read_survey_submit(&body).expect("the reference layout parses");

        // Assert
        assert_eq!(survey.survey_id, 9);
        assert_eq!(survey.answers.len(), 3);
        // The third answer rates a question ZERO — a zero RATING is not a terminator, only a
        // zero question id is.
        assert_eq!(
            survey.answers.get(2),
            Some(&SurveyAnswer {
                question_id: 13,
                answer: 0,
                comment: String::new(),
            })
        );
        assert_eq!(survey.comment, "thanks");
    }

    /// A survey with nothing answered is a survey id, a zero word and a comment — thirteen bytes
    /// here, far under the 65-byte minimum the typed model demands.
    #[test]
    fn an_unanswered_survey_is_the_id_a_zero_and_the_comment() {
        // Arrange
        let mut body = Vec::new();
        body.extend_from_slice(&9_u32.to_le_bytes());
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(b"nothing\0");

        // Act
        let survey = read_survey_submit(&body).expect("the reference layout parses");

        // Assert
        assert_eq!(body.len(), 4 + 4 + 8);
        assert!(survey.answers.is_empty());
        assert_eq!(survey.comment, "nothing");
    }

    /// Ten answers is the CEILING, and the run stops there with no terminating zero to read: the
    /// reference's `for (uint8 i = 0; i < MAX_GMSURVEY_QUESTIONS; ++i)` simply ends, and the
    /// comment is read straight after the tenth answer.
    #[test]
    fn a_full_survey_stops_at_ten_without_reading_a_terminator() {
        // Arrange
        let mut body = Vec::new();
        body.extend_from_slice(&1_u32.to_le_bytes());
        for id in 1..=10_u32 {
            body.extend_from_slice(&id.to_le_bytes());
            body.push(3);
            body.extend_from_slice(b"\0");
        }
        body.extend_from_slice(b"full\0");

        // Act
        let survey = read_survey_submit(&body).expect("the reference layout parses");

        // Assert
        assert_eq!(survey.answers.len(), MAX_SURVEY_QUESTIONS);
        assert_eq!(survey.comment, "full", "no eleventh id is consumed");
    }
}
