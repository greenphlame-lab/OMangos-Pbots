//! The logout handshake, and a handful of small stand-alone broadcasts that share no larger
//! family — the ledger's own "unassigned" bucket: nothing here needed a dedicated `world-core`
//! module, so each is built inline wherever its one or two call sites live.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_LOGOUT_REQUEST` `0x4B` | in | empty |
//! | `SMSG_LOGOUT_RESPONSE` `0x4C` | out | `u32` result + `u8` speed |
//! | `SMSG_LOGOUT_COMPLETE` `0x4D` | out | empty |
//! | `CMSG_LOGOUT_CANCEL` `0x4E` | in | empty |
//! | `SMSG_CANCEL_COMBAT` `0x14E` | out | empty |
//! | `SMSG_AUTH_CHALLENGE` `0x1EC` | out | `u32` server seed, UNENCRYPTED |
//! | `SMSG_WHOIS` `0x065` | out | one C-string |
//! | `SMSG_INSPECT` `0x115` | out | `u64` FULL guid |
//! | `SMSG_CANCEL_AUTO_REPEAT` `0x29C` | out | empty |
//! | `SMSG_STANDSTATE_UPDATE` `0x29D` | out | `u8` state |
//! | `SMSG_SET_PROFICIENCY` `0x127` | out | `u8` item class + `u32` subclass mask |
//! | `SMSG_PLAYER_SKINNED` `0x2BC` | out | `u8` `spirit_released` |
//! | `SMSG_QUERY_TIME_RESPONSE` `0x1CF` | out | `u32` unix timestamp |
//! | `SMSG_PONG` `0x1DD` | out | `u32` echoed sequence number |
//! | `SMSG_UPDATE_ACCOUNT_DATA` `0x20C` | out | `u32` type + `u32` decompressed size + deflated blob |
//! | `SMSG_AUTH_RESPONSE` `0x1EE` | out | `u8` result (+ a billing block and/or a queue position) |
//!
//! ## `SMSG_AUTH_RESPONSE` has three shapes and the typed crate models one of them wrong
//!
//! The FIRST reply a queued session gets carries the full billing block AND the queue position;
//! the one that ADMITS it is a bare result byte; the one that RENUMBERS it is the byte plus a
//! position with no billing block. `wow_world_messages`' `AuthWaitQueue` writes only
//! `[result][position]` and its own doc dismisses the billing block as something that "does not
//! seem to be actually be a real thing" — but cmangos, vmangos and mangoszero all send it, and a
//! client that skipped it would read `BillingTimeRemaining` (always `0`) as its place in line.
//!
//! upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendAuthQueued` (:1272-1283)
//! and `WorldSession::SendAuthWaitQue` (:995-1006).
//!
//! `CMSG_QUERY_TIME`'s inbound half is empty-bodied and answered in the early wire-native loop
//! (see [`crate::ClientPacket::QueryTime`]) — only its reply is built here. `CMSG_PING`'s inbound
//! half stays on the typed path: it is intercepted at the socket layer, not the normal opcode
//! table, and carries the over-speed kick guard (`WorldSocket::HandlePing`) — only [`pong`], the
//! reply this port already builds once that guard passes, moved.
//! ## `SMSG_PLAYER_SKINNED`'s body outlives its own reserve hint
//!
//! `WorldPacket data(SMSG_PLAYER_SKINNED, 0)` reserves zero bytes, which reads like an empty
//! packet at a glance — but the very next line is `data << uint8(repop)`. The `0` is only a
//! capacity hint (`WorldPacket`'s constructor never treats it as a fixed size), so the packet
//! really does carry one byte. `SMSG_CANCEL_COMBAT`, `SMSG_CANCEL_AUTO_REPEAT`, `SMSG_LOGOUT_COMPLETE`
//! and `CMSG_LOGOUT_REQUEST`/`CMSG_LOGOUT_CANCEL` are genuinely empty (their own reserve hints of
//! `0` are never followed by a `<<`).
//!
//! upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`,
//! classic/src/game/Entities/Unit.cpp `Unit::SetStandState`, classic/src/game/Entities/Player.cpp
//! `Player::SendAttackSwingCancelAttack` / `Player::SendAutoRepeatCancel` /
//! `Player::SendProficiency` / `Player::RemovedInsignia`.

use crate::ServerOpcode;
use crate::opcodes::{SMSG_AUTH_CHALLENGE, SMSG_INSPECT, SMSG_WHOIS};
use crate::opcodes::{
    SMSG_AUTH_RESPONSE, SMSG_CANCEL_AUTO_REPEAT, SMSG_CANCEL_COMBAT, SMSG_LOGOUT_COMPLETE,
    SMSG_LOGOUT_RESPONSE, SMSG_PLAYER_SKINNED, SMSG_PONG, SMSG_QUERY_TIME_RESPONSE,
    SMSG_SET_PROFICIENCY, SMSG_STANDSTATE_UPDATE, SMSG_UPDATE_ACCOUNT_DATA,
};

/// Builds `SMSG_LOGOUT_RESPONSE`. `cant_logout` is `IsInCombat() || duel || jumping/falling`;
/// `instant` is the resting/taxi/gm-tier instant-logout gate — the wire fields are
/// `result = cantLogout ? 1 : 0` and `speed = (instLogout && !cantLogout) ? 1 : 0`.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`.
#[must_use]
pub fn logout_response(cant_logout: bool, instant: bool) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(5);
    body.extend_from_slice(&u32::from(cant_logout).to_le_bytes());
    body.push(u8::from(instant && !cant_logout));
    (SMSG_LOGOUT_RESPONSE, body)
}

/// `SMSG_AUTH_CHALLENGE` — the per-connection seed, sent before the cipher is keyed.
///
/// This is the FIRST packet of every session and the only one written in clear, so its four bytes
/// are the whole handshake's foundation: the client mixes the seed into its auth proof, which is
/// what defeats a replay.
///
/// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthChallenge`
/// (:157-160).
#[must_use]
pub fn auth_challenge(server_seed: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_AUTH_CHALLENGE, server_seed.to_le_bytes().to_vec())
}

/// `SMSG_WHOIS` — the admin-only account line for one character. One C-string.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoisOpcode`
/// (:1076-1078).
#[must_use]
pub fn whois(message: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(message.len() + 1);
    body.extend_from_slice(message.as_bytes());
    body.push(0);
    (SMSG_WHOIS, body)
}

/// `SMSG_INSPECT` — "here is the player you asked to inspect". FULL guid, and nothing else: the
/// gear the client then shows comes from the target's own update fields.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleInspectOpcode`
/// (:936-939).
#[must_use]
pub fn inspect(target: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_INSPECT, target.to_le_bytes().to_vec())
}

/// `SMSG_LOGOUT_COMPLETE` — empty body. upstream: `WorldSession::LogoutPlayer`.
#[must_use]
pub fn logout_complete() -> (ServerOpcode, Vec<u8>) {
    (SMSG_LOGOUT_COMPLETE, Vec::new())
}

/// `SMSG_CANCEL_COMBAT` — empty body. upstream: `Player::SendAttackSwingCancelAttack`.
#[must_use]
pub fn cancel_combat() -> (ServerOpcode, Vec<u8>) {
    (SMSG_CANCEL_COMBAT, Vec::new())
}

/// `SMSG_CANCEL_AUTO_REPEAT` — empty body; names no unit; its only meaning is "*your* auto-repeat
/// stopped". upstream: `Player::SendAutoRepeatCancel`.
#[must_use]
pub fn cancel_auto_repeat() -> (ServerOpcode, Vec<u8>) {
    (SMSG_CANCEL_AUTO_REPEAT, Vec::new())
}

/// `SMSG_STANDSTATE_UPDATE` — `{ u8 state }`. upstream: `Unit::SetStandState`.
#[must_use]
pub fn standstate_update(state: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_STANDSTATE_UPDATE, vec![state])
}

/// `SMSG_SET_PROFICIENCY` — `{ u8 item_class, u32 subclass_mask }`. upstream:
/// `Player::SendProficiency`.
#[must_use]
pub fn set_proficiency(item_class: u8, subclass_mask: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(5);
    body.push(item_class);
    body.extend_from_slice(&subclass_mask.to_le_bytes());
    (SMSG_SET_PROFICIENCY, body)
}

/// `SMSG_PLAYER_SKINNED` — `{ u8 spirit_released }`. See the module doc on why this is not
/// actually an empty packet. upstream: `Player::RemovedInsignia`.
#[must_use]
pub fn player_skinned(spirit_released: bool) -> (ServerOpcode, Vec<u8>) {
    (SMSG_PLAYER_SKINNED, vec![u8::from(spirit_released)])
}

/// `SMSG_QUERY_TIME_RESPONSE` — `{ u32 time }`, the server's unix timestamp.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::SendQueryTimeResponse`
/// (:419-424) — `WorldPacket data(SMSG_QUERY_TIME_RESPONSE, 4); data << uint32(time(nullptr));`
#[must_use]
pub fn query_time_response(time: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_QUERY_TIME_RESPONSE, time.to_le_bytes().to_vec())
}

/// `SMSG_PONG` — `{ u32 sequence }`, echoing the client's own `CMSG_PING` sequence number back
/// unchanged.
///
/// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandlePing` (:577-637) —
/// `WorldPacket packet(SMSG_PONG, 4); packet << ping;`
#[must_use]
pub fn pong(sequence: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_PONG, sequence.to_le_bytes().to_vec())
}

/// `AUTH_OK`. upstream: classic/src/game/Globals/SharedDefines.h:1759 (`0x0C`).
pub const AUTH_OK: u8 = 0x0C;
/// `AUTH_WAIT_QUEUE`. upstream: classic/src/game/Globals/SharedDefines.h:1774 (`0x1B`).
pub const AUTH_WAIT_QUEUE: u8 = 0x1B;

/// The FIRST `SMSG_AUTH_RESPONSE` a queued session receives: the full billing block the ordinary
/// `AUTH_OK` carries, **plus** the trailing queue position.
///
/// Built here rather than through the typed crate because the typed crate does not model this shape at all. Its
/// `SMSG_AUTH_RESPONSE::AuthWaitQueue` writes only `[result][position]`, and its own doc comment
/// dismisses the billing block as something that "does not seem to be actually be a real thing" —
/// but cmangos, vmangos and mangoszero all send it, and it is the reference this port follows. The
/// bytes below are `WorldSession::SendAuthQueued`'s, in its order: the billing fields are written
/// before the position, so a client that skips them would read `BillingTimeRemaining` (always 0) as
/// its place in line.
///
/// All three billing values are upstream's hard-coded zeroes — this build has no billing system, and
/// inventing values would change what the client displays.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendAuthQueued` (:1272-1283)
#[must_use]
pub fn auth_queued(position: u32) -> (ServerOpcode, Vec<u8>) {
    let mut out = Vec::with_capacity(1 + 4 + 1 + 4 + 4);
    out.push(AUTH_WAIT_QUEUE);
    out.extend_from_slice(&0u32.to_le_bytes()); // BillingTimeRemaining
    out.push(0); // BillingPlanFlags
    out.extend_from_slice(&0u32.to_le_bytes()); // BillingTimeRested
    out.extend_from_slice(&position.to_le_bytes());
    (SMSG_AUTH_RESPONSE, out)
}

/// The one-byte `SMSG_AUTH_RESPONSE` that admits a session out of the login queue.
///
/// Built here rather than through the typed crate because it is deliberately SHORTER than a first `AUTH_OK`: upstream repeats the
/// billing block only in the opening response, and the admitting one is a bare result byte. The
/// typed crate's `AuthOk` variant always writes the billing block, which would put nine extra bytes
/// on the wire here.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendAuthWaitQue` — the
/// `position == 0` arm (:995-999)
#[must_use]
pub fn auth_ok_short() -> (ServerOpcode, Vec<u8>) {
    (SMSG_AUTH_RESPONSE, vec![AUTH_OK])
}

/// `AUTH_FAILED`. upstream: classic/src/game/Globals/SharedDefines.h:1760 (`0x0D`).
pub const AUTH_FAILED: u8 = 0x0D;
/// `AUTH_VERSION_MISMATCH`. upstream: classic/src/game/Globals/SharedDefines.h:1767 (`0x14`).
pub const AUTH_VERSION_MISMATCH: u8 = 0x14;
/// `AUTH_UNKNOWN_ACCOUNT`. upstream: classic/src/game/Globals/SharedDefines.h:1768 (`0x15`).
pub const AUTH_UNKNOWN_ACCOUNT: u8 = 0x15;
/// `AUTH_UNAVAILABLE`. upstream: classic/src/game/Globals/SharedDefines.h:1763 (`0x10`).
pub const AUTH_UNAVAILABLE: u8 = 0x10;
/// `AUTH_BANNED`. upstream: classic/src/game/Globals/SharedDefines.h:1775 (`0x1C`).
pub const AUTH_BANNED: u8 = 0x1C;

/// The OPENING `SMSG_AUTH_RESPONSE` for a session admitted with no queue: `AUTH_OK` plus the
/// billing block.
///
/// The billing values are upstream's hard-coded zeroes — this build has no billing system, and
/// inventing values would change what the client displays. The block rides only the FIRST response;
/// [`auth_ok_short`] is the one that admits a session already sitting in the queue.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendAuthOk` (:1262-1270)
#[must_use]
pub fn auth_ok() -> (ServerOpcode, Vec<u8>) {
    let mut out = Vec::with_capacity(1 + 4 + 1 + 4);
    out.push(AUTH_OK);
    out.extend_from_slice(&0u32.to_le_bytes()); // BillingTimeRemaining
    out.push(0); // BillingPlanFlags
    out.extend_from_slice(&0u32.to_le_bytes()); // BillingTimeRested
    (SMSG_AUTH_RESPONSE, out)
}

/// A refusing `SMSG_AUTH_RESPONSE`: the result byte alone, no billing block.
///
/// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession` — every
/// `WorldPacket packet(SMSG_AUTH_RESPONSE, 1); packet << uint8(...)` refusal (:325-331 and below)
#[must_use]
pub fn auth_refused(result: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_AUTH_RESPONSE, vec![result])
}

/// The `SMSG_AUTH_RESPONSE` that renumbers a session already waiting in the login queue: the result
/// byte and its new position, with no billing block. Hand-serialized alongside its two siblings so
/// all three queue shapes are read off one place in the reference.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendAuthWaitQue` — the
/// `position != 0` arm (:1001-1006)
#[must_use]
pub fn auth_wait_queue(position: u32) -> (ServerOpcode, Vec<u8>) {
    let mut out = Vec::with_capacity(1 + 4);
    out.push(AUTH_WAIT_QUEUE);
    out.extend_from_slice(&position.to_le_bytes());
    (SMSG_AUTH_RESPONSE, out)
}

/// `SMSG_UPDATE_ACCOUNT_DATA` — one stored UI-config block, returned deflated.
///
/// The size field is the DECOMPRESSED length, which is what the client allocates before
/// inflating; the blob that follows is the deflated bytes and carries no length of its own. An
/// empty block sends a size of `0` and no blob.
///
/// The reference's reserve is `4 + 4 + destSize + 1` — the trailing `+ 1` is never written.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp (:837-841) —
/// `data << uint32(type); data << uint32(size); data.append(dest);`
#[must_use]
pub fn update_account_data(
    data_type: u32,
    decompressed_size: u32,
    deflated: &[u8],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + deflated.len());
    body.extend_from_slice(&data_type.to_le_bytes());
    body.extend_from_slice(&decompressed_size.to_le_bytes());
    body.extend_from_slice(deflated);
    (SMSG_UPDATE_ACCOUNT_DATA, body)
}

#[cfg(test)]
mod tests {
    /// The three stand-alone replies added with the batch-9 outbound set.
    ///
    /// `SMSG_AUTH_CHALLENGE` is the one packet in the whole protocol written in CLEAR, and it is
    /// four bytes: a seed the client mixes into its auth proof. `SMSG_WHOIS` is one C-string with
    /// NO length prefix, unlike `SMSG_AREA_TRIGGER_MESSAGE` two families away. `SMSG_INSPECT` is a
    /// FULL guid and nothing else — the gear the client then shows comes from the target's own
    /// update fields, not from this packet.
    ///
    /// upstream: classic/src/game/Server/WorldSocket.cpp (:157-158),
    /// classic/src/game/Entities/MiscHandler.cpp (:936-937, :1076-1077)
    #[test]
    fn the_standalone_replies_carry_their_own_shapes() {
        let (opcode, body) = auth_challenge(0xDEAD_BEEF);
        assert_eq!(u16::from(opcode), 0x01EC, "Opcodes.h:530");
        assert_eq!(body, vec![0xEF, 0xBE, 0xAD, 0xDE]);

        let (opcode, body) = whois("Thrall account: admin");
        assert_eq!(u16::from(opcode), 0x0065, "Opcodes.h:139");
        assert_eq!(body.last(), Some(&0), "a C-string, terminator included");
        assert_eq!(
            body.len(),
            22,
            "no length prefix: 21 characters plus the NUL"
        );

        let (opcode, body) = inspect(0xF130_0004_5C00_1A2B);
        assert_eq!(u16::from(opcode), 0x0115, "Opcodes.h:315");
        assert_eq!(body, vec![0x2B, 0x1A, 0x00, 0x5C, 0x04, 0x00, 0x30, 0xF1]);
    }

    use super::*;

    /// The account-data reply is the type, the DECOMPRESSED size, then the deflated blob.
    ///
    /// The size is the inflated length the client allocates against, not the blob's own — so a
    /// builder that wrote `deflated.len()` there would under-allocate the client's buffer on every
    /// block that actually compressed.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:838-840).
    #[test]
    fn the_account_data_reply_carries_the_decompressed_size() {
        let (opcode, body) = update_account_data(2, 4096, &[0x78, 0x9C, 0x01]);

        assert_eq!(u16::from(opcode), 0x020C);
        let mut want = 2_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&4096_u32.to_le_bytes());
        want.extend_from_slice(&[0x78, 0x9C, 0x01]);
        assert_eq!(body, want);

        // An empty block is a size of zero and no blob — eight bytes, and a real answer.
        assert_eq!(update_account_data(2, 0, &[]).1.len(), 8);
    }

    /// The three `SMSG_AUTH_RESPONSE` shapes the login queue puts on the wire, pinned byte for byte
    /// to `WorldSession`'s three `WorldPacket` constructions. Two of them are shapes the typed
    /// message crate cannot produce, which is the whole reason this crate builds them.
    ///
    /// upstream: classic/src/game/Server/WorldSession.cpp `SendAuthQueued` (:1272) and
    /// `SendAuthWaitQue` (:992)
    #[test]
    fn the_login_queue_auth_responses_match_the_reference_bytes() {
        // Arrange / Act: the opening queued response — `1 + 4 + 1 + 4 + 4`, billing block first.
        let (opcode, queued) = auth_queued(3);

        // Assert
        assert_eq!(
            queued,
            vec![0x1B, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0],
            "SendAuthQueued writes the billing block BEFORE the position"
        );
        assert_eq!(queued.len(), 1 + 4 + 1 + 4 + 4);
        assert_eq!(u16::from(opcode), 0x01EE);

        // A renumber carries the position alone.
        assert_eq!(auth_wait_queue(2).1, vec![0x1B, 2, 0, 0, 0]);

        // Admission is a single result byte — nine bytes shorter than a first `AUTH_OK`.
        assert_eq!(auth_ok_short().1, vec![0x0C]);
    }

    /// The unqueued opening response and the three refusals, byte for byte.
    ///
    /// `SendAuthOk` writes `uint8(AUTH_OK)` then the same billing block `SendAuthQueued` does —
    /// four zero bytes, a zero byte, four zero bytes — and NO position. A refusal is the result
    /// byte alone: `WorldPacket packet(SMSG_AUTH_RESPONSE, 1)`.
    ///
    /// The result bytes are written out here rather than named, so moving a constant fails this.
    ///
    /// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendAuthOk` (:1262-1270);
    /// classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession`'s refusals
    #[test]
    fn the_opening_auth_response_and_its_refusals_match_the_reference_bytes() {
        let (opcode, ok) = auth_ok();
        assert_eq!(u16::from(opcode), 0x01EE);
        assert_eq!(
            ok,
            vec![0x0C, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            "AUTH_OK then BillingTimeRemaining, BillingPlanFlags, BillingTimeRested — and no \
             position, which is what separates it from SendAuthQueued"
        );
        assert_eq!(ok.len(), 1 + 4 + 1 + 4);

        for (name, result, want) in [
            ("AUTH_FAILED", AUTH_FAILED, 0x0D),
            ("AUTH_VERSION_MISMATCH", AUTH_VERSION_MISMATCH, 0x14),
            ("AUTH_UNKNOWN_ACCOUNT", AUTH_UNKNOWN_ACCOUNT, 0x15),
        ] {
            assert_eq!(result, want, "{name} is {want:#04X}");
            assert_eq!(auth_refused(result).1, vec![want], "{name} rides alone");
        }
    }

    #[test]
    fn logout_response_packs_result_then_speed() {
        let (_, body) = logout_response(false, true);
        assert_eq!(body, vec![0, 0, 0, 0, 1], "not stuck: instant logout");

        let (_, body) = logout_response(true, true);
        assert_eq!(
            body,
            vec![1, 0, 0, 0, 0],
            "combat/duel/falling refuses even when instant would otherwise apply"
        );

        let (_, body) = logout_response(false, false);
        assert_eq!(body, vec![0, 0, 0, 0, 0], "the ordinary 20s-countdown case");
    }

    #[test]
    fn logout_complete_cancel_combat_and_cancel_auto_repeat_are_empty() {
        assert_eq!(logout_complete().1, Vec::<u8>::new());
        assert_eq!(cancel_combat().1, Vec::<u8>::new());
        assert_eq!(cancel_auto_repeat().1, Vec::<u8>::new());
    }

    #[test]
    fn standstate_update_is_one_byte() {
        let (_, body) = standstate_update(2); // UNIT_STAND_STATE_SIT_CHAIR
        assert_eq!(body, vec![2]);
    }

    #[test]
    fn set_proficiency_packs_class_then_mask() {
        let (_, body) = set_proficiency(2, 0xFF); // ITEM_CLASS_WEAPON
        let mut want = vec![2];
        want.extend_from_slice(&0xFFu32.to_le_bytes());
        assert_eq!(body, want);
    }

    #[test]
    fn player_skinned_is_one_byte_despite_the_zero_reserve_hint() {
        assert_eq!(player_skinned(false).1, vec![0]);
        assert_eq!(player_skinned(true).1, vec![1]);
    }

    #[test]
    fn query_time_response_is_a_bare_le_u32() {
        let (_, body) = query_time_response(0x6112_3456);
        assert_eq!(body, 0x6112_3456u32.to_le_bytes().to_vec());
    }

    #[test]
    fn pong_echoes_the_sequence_as_a_bare_le_u32() {
        let (_, body) = pong(42);
        assert_eq!(body, 42u32.to_le_bytes().to_vec());
    }
}
