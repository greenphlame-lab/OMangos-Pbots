//! Our own 1.12.1 wire layer, replacing `wow_world_messages` piece by piece.
//!
//! The typed crate's vanilla models have diverged from the reference wire in ways its
//! sealed traits make unfixable from outside (the transport block reads a packed guid plus
//! a phantom timestamp where 1.12 sends a raw u64 and nothing more; `SMSG_SUPERCEDED_SPELL`
//! and `SMSG_CAST_RESULT` have swapped models). This crate is the replacement seam:
//!
//! - [`read_client_message`] reads every inbound frame itself (header decryption, opcode,
//!   body) and parses the migrated opcodes with layouts verified line-by-line against the
//!   C++ reference; opcodes not yet migrated fall back to the dependency's public
//!   unencrypted parser. The fallback shrinks as opcodes migrate; when it reaches zero the
//!   dependency's reader is gone.
//! - The corrected writers ([`movement_relay_body`], [`write_movement_info`]) serialize
//!   outbound packets whose typed forms are wrong on the wire.
//! - [`opcodes`] is the single table of opcode NUMBERS. A number is a pure `u16` and so belongs
//!   below the game layer; every one of them is re-exported at the crate root, so `wire::SMSG_X`
//!   keeps working. Body builders live beside it here only when they take scalars and guids — one
//!   that needs a `Player` or a `Creature` stays in `world-core` or the dependency edge inverts.
//! - [`messages`] and [`primitives`] are the **vendored benilla message layer** — a
//!   independently written replacement for the same dependency, forked in whole (see
//!   `crates/wire/FORK.md`). benilla is a *client*, so what it brings is the mirror of what a
//!   server needs: it parses SMSG ([`messages::parse_server`], a 191-variant
//!   [`messages::ServerPacket`]) and builds CMSG bodies. The server halves — SMSG builders and
//!   CMSG parsers — are added on top of it, inverting layouts that are already verified rather
//!   than deriving each one afresh.
//!
//! That split is also the test strategy: `bin/vanilla-world`'s e2e harness *is* a client, so it
//! decodes what this server writes with benilla's parsers and writes what this server reads with
//! benilla's builders. Encode and decode are then independently written code from one spec — a
//! round trip, not the tautology of checking our own output with our own encoder.
//!
//! Every migrated layout carries a golden byte test pinned to the reference's packet
//! construction — the C++ is the spec, not the dependency, and not benilla either: where benilla
//! (verified against vmangos) and CMaNGOS disagree, the C++ wins and the divergence is recorded
//! in `FORK.md`.

pub mod auth_session;
pub mod item_class;
pub mod login;
/// The vendored benilla message layer: the `ServerPacket` vocabulary, `parse_server`, the CMSG
/// body builders, the `MovementInfo`/`update_object` models, and the 421-entry opcode table.
///
/// Forked from benilla (`github.com/samwhosung/benilla`, rev `d88aa932`, MIT OR Apache-2.0) —
/// see `crates/wire/FORK.md` for what was taken, what was dropped, and why. The `allow`s below
/// are the imported code's lint debt against this workspace's `pedantic` + `indexing_slicing`
/// set; they are cleared module-by-module as each opcode family is migrated, and must never be
/// widened to the workspace.
#[expect(
    clippy::indexing_slicing,
    clippy::pedantic,
    reason = "vendored third-party code; lint debt burnt down per opcode family (see FORK.md)"
)]
pub mod messages;
pub mod opcodes;
/// Little-endian read/write primitives and `Vector3d`, vendored alongside [`messages`].
#[expect(
    clippy::indexing_slicing,
    clippy::pedantic,
    reason = "vendored third-party code; lint debt burnt down per opcode family (see FORK.md)"
)]
pub mod primitives;
pub mod raid_reset;
/// The server half of the message layer: `SMSG_*` builders and `CMSG_*` parsers, added family by
/// family as each leaves `wow_world_messages`. The mirror of the vendored [`messages`].
pub mod server;

pub use opcodes::*;

use std::io::Read;

use tokio::io::AsyncReadExt;
use wow_srp::vanilla_header::DecrypterHalf;

pub use messages::movement::{
    MOVEMENT_FLAG_JUMPING, MOVEMENT_FLAG_ON_TRANSPORT, MOVEMENT_FLAG_SPLINE_ELEVATION,
    MOVEMENT_FLAG_SPLINE_ENABLED, MOVEMENT_FLAG_SWIMMING, read_movement_info,
};
/// The movement vocabulary, re-exported from the message layer so there is ONE `MovementInfo` in
/// this crate. It used to have two: this half transcribed the layout separately from the client
/// half in [`messages::movement`], and typed `fallTime` the way the dependency does (an `f32`
/// carrying an integer bit pattern) rather than the `u32` the reference writes.
pub use messages::{JumpInfo, MovementInfo, TransportPose};
pub use primitives::Vector3d;

/// `MOVEFLAG_ONTRANSPORT` — the REAL 1.12 bit is `0x0200_0000`. The typed crate (and the
/// TBC+ protocols) put it at `0x200`; a reader checking that bit never sees a vanilla
/// client's transport block (field-debugged: every boarding packet carried `0x0200_0000`).
/// upstream: classic/src/game/Entities/Object.h `MovementFlags`.
pub const MOVEFLAG_ONTRANSPORT: u32 = 0x0200_0000;

fn read_u8(r: &mut impl Read) -> std::io::Result<u8> {
    let mut buf = [0_u8; 1];
    r.read_exact(&mut buf)?;
    Ok(buf[0])
}

fn read_u32(r: &mut impl Read) -> std::io::Result<u32> {
    let mut buf = [0_u8; 4];
    r.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u64(r: &mut impl Read) -> std::io::Result<u64> {
    let mut buf = [0_u8; 8];
    r.read_exact(&mut buf)?;
    Ok(u64::from_le_bytes(buf))
}

/// Reads a NUL-terminated string, lossily decoding the bytes as UTF-8 (the client sends the
/// session locale's encoding; the auction name filter only ever does a case-insensitive substring
/// match, so a lossy decode is harmless). The terminator is consumed.
fn read_cstring(r: &mut impl Read) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    loop {
        let b = read_u8(r)?;
        if b == 0 {
            break;
        }
        bytes.push(b);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_f32(r: &mut impl Read) -> std::io::Result<f32> {
    let mut buf = [0_u8; 4];
    r.read_exact(&mut buf)?;
    Ok(f32::from_le_bytes(buf))
}

/// The leading `moveFlags` word of a `MovementInfo` body, `0` for a body too short to hold one.
///
/// A caller holding only the raw bytes of a movement frame — a relay, or a stored
/// `Unit::m_movementInfo` blob — reads the word off the front here rather than parsing the whole
/// body just to see the flags.
///
/// upstream: classic/src/game/Entities/Unit.cpp `MovementInfo::Read` (`data >> moveFlags`)
#[must_use]
pub fn raw_movement_flags(movement_bytes: &[u8]) -> u32 {
    movement_bytes
        .get(..4)
        .and_then(|head| <[u8; 4]>::try_from(head).ok())
        .map_or(0, u32::from_le_bytes)
}

/// Appends a packed guid (mask byte + the non-zero bytes). upstream: `ObjectGuid::WriteAsPacked`.
pub fn write_packed_guid(guid: u64, out: &mut Vec<u8>) {
    let bytes = guid.to_le_bytes();
    let mut mask = 0_u8;
    let mut tail = Vec::with_capacity(8);
    for (i, &byte) in bytes.iter().enumerate() {
        if byte != 0 {
            mask |= 1 << i;
            tail.push(byte);
        }
    }
    out.push(mask);
    out.extend_from_slice(&tail);
}

/// `MOVEFLAG_SPLINE_ENABLED` — set in a LIVING create's movement flags to signal that an in-flight
/// spline block follows the speeds. upstream: Object.h `MovementFlags` (`MOVEFLAG_SPLINE_ENABLED`).
pub const MOVEFLAG_SPLINE_ENABLED: u32 = 0x0040_0000;
/// `MOVEFLAG_FORWARD` — a moving unit's create carries it alongside `SPLINE_ENABLED`, exactly as
/// `MoveSplineInit::Launch` force-ORs both. upstream: Object.h `MovementFlags`.
pub const MOVEFLAG_FORWARD: u32 = 0x0000_0001;
/// `MOVEFLAG_WALK_MODE` — the unit is walking rather than running; the client animates and
/// dead-reckons at the walk speed. upstream: Object.h `MovementFlags` (:712).
pub const MOVEFLAG_WALK_MODE: u32 = 0x0000_0100;
/// `MOVEFLAG_LEVITATING` — gravity does not act on the unit: it holds its height in the air. Carried
/// on a create so a creature spawned with gravity disabled is seen floating where it stands.
/// upstream: classic/src/game/Entities/Object.h `MovementFlags` (`MOVEFLAG_LEVITATING = 0x00000400`),
/// set by `Unit::SetLevitate`.
pub const MOVEFLAG_LEVITATING: u32 = 0x0000_0400;
/// `MOVEFLAG_HOVER` — the unit floats above the ground. Carried on a create so it spawns hovering
/// rather than snapping down and rising. upstream: Object.h `MovementFlags` (:728).
pub const MOVEFLAG_HOVER: u32 = 0x4000_0000;

/// `MOVEFLAG_MASK_MOVING_FORWARD` — the bits `Unit::IsMovingForward()` tests: `MOVEFLAG_FORWARD`
/// (`0x1`), the two strafes (`0x4`/`0x8`) and `MOVEFLAG_JUMPING` (`0x2000`).
///
/// Deliberately NARROWER than the [`IsMoving()` mask](MOVEFLAG_MASK_IS_MOVING): running BACKWARD is
/// not moving forward, and neither is turning on the spot, pitching, or a long fall. The two masks
/// answer different questions and the leeway rules that read them are not interchangeable.
///
/// upstream: classic/src/game/Entities/Object.h `MOVEFLAG_MASK_MOVING_FORWARD` (:734)
pub const MOVEFLAG_MASK_MOVING_FORWARD: u32 = 0x0000_0001 | 0x0000_0004 | 0x0000_0008 | 0x0000_2000;

/// `movementFlagsMask` — the bits `Unit::IsMoving()` tests, which is the predicate the melee
/// leeway, the spell-cast movement checks and the follow generator all read.
///
/// **Not `MOVEFLAG_MASK_MOVING`, and not `movementOrTurningFlagsMask`.** The enum in `Object.h`
/// defines three overlapping masks and only this one is what `IsMoving()` uses: it is
/// `MOVEFLAG_MASK_MOVING` **plus `MOVEFLAG_JUMPING`**, and it does **not** carry the two turn bits.
/// `movementOrTurningFlagsMask` (this plus `MOVEFLAG_TURN_LEFT`/`_RIGHT`) is a different mask
/// answering a different question — whether a movement packet stands a seated player up — and
/// feeding it to `IsMoving()` hands a unit turning on the spot an allowance neither oracle gives.
///
/// vmangos's `IsMoving()` reads its `MOVEFLAG_MASK_MOVING` (`Objects/Object.h:655`), which agrees
/// on the turn bits and differs on `MOVEFLAG_JUMPING`; cmangos is this port's reference, so the
/// jump bit is in.
///
/// upstream: classic/src/game/Entities/Object.h `movementFlagsMask` (:740), read by
/// classic/src/game/Entities/Unit.h `Unit::IsMoving` (:1785)
pub const MOVEFLAG_MASK_IS_MOVING: u32 = 0x0000_0001 // MOVEFLAG_FORWARD
    | 0x0000_0002 // MOVEFLAG_BACKWARD
    | 0x0000_0004 // MOVEFLAG_STRAFE_LEFT
    | 0x0000_0008 // MOVEFLAG_STRAFE_RIGHT
    | 0x0000_0040 // MOVEFLAG_PITCH_UP
    | 0x0000_0080 // MOVEFLAG_PITCH_DOWN
    | 0x0000_2000 // MOVEFLAG_JUMPING
    | 0x0000_4000 // MOVEFLAG_FALLINGFAR
    | 0x0400_0000; // MOVEFLAG_SPLINE_ELEVATION

/// The process-wide monotonic clock origin, read by [`server_ms_time`].
///
/// upstream: classic/src/shared/Util/Timer.h `GetApplicationStartTime` (a function-local
/// `static const steady_clock::time_point`, initialised on first use exactly like this).
static APPLICATION_START: std::sync::LazyLock<std::time::Instant> =
    std::sync::LazyLock::new(std::time::Instant::now);

/// Pins the server clock's epoch. Optional — [`server_ms_time`] initialises it on first use —
/// but calling it once at process start keeps the epoch at startup rather than at whatever
/// moment the first movement packet arrives.
///
/// upstream: classic/src/shared/Util/Timer.h `GetApplicationStartTime`
pub fn start_application_clock() {
    std::sync::LazyLock::force(&APPLICATION_START);
}

/// Milliseconds since the server started, wrapping at ~49 days — the domain every
/// server-stamped movement timestamp lives in.
///
/// upstream: classic/src/shared/Util/Timer.h `WorldTimer::getMSTime` (via
/// `World::GetCurrentMSTime`, which caches it once per world tick).
#[must_use]
pub fn server_ms_time() -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the reference's uint32 ms clock wraps the same way"
    )]
    {
        APPLICATION_START.elapsed().as_millis() as u32
    }
}

/// `MOVEMENT_PACKET_TIME_DELAY` — the extra milliseconds the reference adds to every synchronised
/// movement time. upstream: classic/src/game/Server/WorldSession.h (:790)
const MOVEMENT_PACKET_TIME_DELAY: u32 = 0;

/// One session's client-to-server movement clock offset — the reference's `m_clientTimeDelay`.
///
/// The first movement a session processes latches `delay = server clock - client time`; from then
/// on every movement's server time is `client time + delay`, so the CLIENT's own spacing between
/// its packets survives the relay instead of being replaced by the jitter of when each one arrived.
/// A `CMSG_PING` clears the latch, and the next movement re-latches against the then-current clock.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SynchronizeMovement`
/// (:1233-1238), `WorldSession::ResetClientTimeDelay` (WorldSession.h:406, called from
/// classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandlePing` :620)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClientTimeSync {
    /// `m_clientTimeDelay`; `0` means "not latched".
    delay: u32,
}

impl ClientTimeSync {
    /// The server time for a movement the client stamped `client_ms`, latching the offset against
    /// `server_ms` when none is held. upstream: `WorldSession::SynchronizeMovement`.
    pub fn synchronize(&mut self, client_ms: u32, server_ms: u32) -> u32 {
        if self.delay == 0 {
            self.delay = server_ms.wrapping_sub(client_ms);
        }
        client_ms
            .wrapping_add(self.delay)
            .wrapping_add(MOVEMENT_PACKET_TIME_DELAY)
    }

    /// Clears the latch, as a `CMSG_PING` does. upstream: `WorldSession::ResetClientTimeDelay`.
    pub fn reset(&mut self) {
        self.delay = 0;
    }
}

/// The shortest possible `MovementInfo` body: `moveFlags` + time + position + facing + `fallTime`.
/// upstream: classic/src/game/Entities/Unit.cpp `MovementInfo::Read` unconditional fields.
const MIN_MOVEMENT_INFO_LEN: usize = 4 + 4 + 12 + 4 + 4;

/// The body of a server-authored `MSG_MOVE_*` relay — a movement with no client clock behind it
/// (a bot's jump): the mover's packed guid, then the movement bytes with the time slot stamped
/// with the live [`server_ms_time`] clock — see [`movement_relay_body_at`]. A CLIENT's movement is
/// relayed by [`server::movement_relay::relay`] instead, with the session-synchronised time it
/// already carries ([`MovementPacket::synchronize_time`]).
///
/// upstream: `WorldSession::HandleMovementOpcodes` — `data << GetPackGUID(); movementInfo.Write(data);`.
#[must_use]
pub fn movement_relay_body(mover: u64, movement_bytes: &[u8]) -> Vec<u8> {
    movement_relay_body_at(mover, movement_bytes, server_ms_time())
}

/// [`movement_relay_body`] against an explicit server timestamp — the pure, byte-testable form.
///
/// `MovementInfo::Write` emits `stime`, the server-clock time, in the 4-byte time word (offset 4,
/// right after `moveFlags`); every other byte is the mover's. A sender whose movement time IS the
/// server clock synchronises to exactly that clock (`SynchronizeMovement` with a zero offset).
///
/// Bodies shorter than a `MovementInfo` are passed through untouched: the same builder assembles
/// the packed-guid-only spline toggles (`SMSG_SPLINE_MOVE_SET_HOVER`) and the packed-guid + move
/// counter forms (`SMSG_MOVE_WATER_WALK`), which carry no movement block to re-stamp.
///
/// upstream: classic/src/game/Entities/Unit.cpp `MovementInfo::Write` (the `stime` slot),
/// classic/src/game/Server/WorldSession.cpp `WorldSession::SynchronizeMovement`.
#[must_use]
pub fn movement_relay_body_at(mover: u64, movement_bytes: &[u8], server_ms: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(9 + movement_bytes.len());
    write_packed_guid(mover, &mut out);
    out.extend_from_slice(movement_bytes);
    if movement_bytes.len() >= MIN_MOVEMENT_INFO_LEN {
        let stamp = out.len() - movement_bytes.len() + 4;
        if let Some(slot) = out.get_mut(stamp..stamp + 4) {
            slot.copy_from_slice(&server_ms.to_le_bytes());
        }
    }
    out
}

/// The client movement opcodes parsed by this crate (the dependency's transport-block
/// model is wrong, so every packet that can carry one comes through here).
const fn is_movement_opcode(opcode: u32) -> bool {
    matches!(
        opcode,
        0x00B5..=0x00C3 // start fwd/back … set walk mode
        | 0x00C9..=0x00CB // fall land, start/stop swim
        | 0x00DA // set facing
        | 0x00DB // set pitch
        | 0x00EE // heartbeat
        | 0x02CA // fall reset (jump clipped on the way up) — read, never relayed
    )
}

/// The MovementInfo-bearing ACK opcodes. The dependency's typed parser decodes the embedded
/// `MovementInfo` with a pre-1.12 `ONTRANSPORT` block layout, so every one of these is parsed here
/// with our corrected [`read_movement_info`] instead — see [`read_movement_ack`]. All share a
/// `guid (raw u64) + counter (u32) + MovementInfo` prefix; the `*_SPEED_CHANGE_ACK` family appends a
/// trailing `f32` new-speed, the root/unroot/knock-back ACKs do not. upstream:
/// `WorldSession::HandleForceSpeedChangeAckOpcodes` / `HandleMoveRootAck` / `HandleMoveKnockBackAck`.
const FORCE_RUN_SPEED_CHANGE_ACK: u32 = 0x00E3;
const FORCE_RUN_BACK_SPEED_CHANGE_ACK: u32 = 0x00E5;
const FORCE_SWIM_SPEED_CHANGE_ACK: u32 = 0x00E7;
const FORCE_MOVE_ROOT_ACK: u32 = 0x00E9;
const FORCE_MOVE_UNROOT_ACK: u32 = 0x00EB;
const MOVE_KNOCK_BACK_ACK: u32 = 0x00F0;
const FORCE_WALK_SPEED_CHANGE_ACK: u32 = 0x02DB;
const FORCE_SWIM_BACK_SPEED_CHANGE_ACK: u32 = 0x02DD;
const FORCE_TURN_RATE_CHANGE_ACK: u32 = 0x02DF;
/// The three `HandleMoveFlagChangeOpcode` ACKs — hover, slow fall, water walk. Their body is the
/// shared `guid + counter + MovementInfo` prefix plus a trailing `u32 isApplied`, which the
/// reference reads and never inspects again (only the `MovementInfo` and the relay matter).
/// upstream: `WorldSession::HandleMoveFlagChangeOpcode`; `Opcodes.h` :284, :757, :758.
const MOVE_HOVER_ACK: u32 = 0x00F6;
const MOVE_FEATHER_FALL_ACK: u32 = 0x02CF;
const MOVE_WATER_WALK_ACK: u32 = 0x02D0;
/// `CMSG_MOVE_NOT_ACTIVE_MOVER` — the mover hand-back at the end of a possess. Its body is a PLAIN
/// 8-byte guid (not packed) followed by a `MovementInfo`, with no counter, so it shares this
/// function's guid-prefixed shape without the `speed_ack!`/`plain_ack!` counter.
/// upstream: `WorldSession::HandleMoveNotActiveMoverOpcode`; `Opcodes.h:759`.
const MOVE_NOT_ACTIVE_MOVER: u32 = 0x02D1;
/// `CMSG_SET_FACTION_ATWAR` — wire layout `u32 repListID` + `u8 flag`. The typed crate models
/// the first field as a `u16` `Faction` enum (a `Faction.dbc` id), which is the wrong size *and*
/// the wrong value space — the real field is a 4-byte reputation **list index** — so it is parsed
/// here instead. upstream: `WorldSession::HandleSetFactionAtWarOpcode`.
const SET_FACTION_ATWAR: u32 = 0x0125;
/// `CMSG_SET_FACTION_INACTIVE` — wire layout `u32 repListID` + `u8 inactive`; same typed-crate
/// mismodelling as [`SET_FACTION_ATWAR`]. upstream: `WorldSession::HandleSetFactionInactiveOpcode`.
const SET_FACTION_INACTIVE: u32 = 0x0317;
/// `CMSG_SET_WATCHED_FACTION` — wire layout is a single `int32 repListID` (`-1` clears the bar);
/// the typed crate asserts a 2-byte body and reads a `u16` `Faction` enum, so every real send
/// failed `InvalidSize`. Same typed-crate mismodelling as [`SET_FACTION_ATWAR`], plus the loss of
/// the signed `-1` sentinel. upstream: `WorldSession::HandleSetWatchedFactionOpcode`.
const SET_WATCHED_FACTION: u32 = 0x0318;
/// `CMSG_TOGGLE_PVP` — the reference reads the body as `if (recv_data.size() == 1) { bool
/// newPvPStatus; recv_data >> newPvPStatus; ... } else { ToggleFlag(...) }`, i.e. a lone flag byte
/// sets the state explicitly and *any other size* is the no-argument toggle. The typed crate
/// rejects `body_size > 1` outright and decodes the byte with the panicking `read_bool_u8`
/// described on [`PET_SPELL_AUTOCAST`]. upstream: `WorldSession::HandleTogglePvP`.
const TOGGLE_PVP: u32 = 0x0253;
/// `CMSG_PET_SPELL_AUTOCAST` — wire layout `ObjectGuid guid` + `u32 spellid` + `u8 state`, applied
/// as `state != 0`. The typed crate decodes the trailing byte with `read_bool_u8`, whose body is
/// `match v { 0 => false, 1 => true, v => panic!("invalid integer for bool: {v}") }` — a value the
/// reference accepts unwinds the connection's task straight off the network instead of parsing.
/// Read here with the reference's `!= 0` test, as is its remaining sibling [`TOGGLE_PVP`].
/// `CMSG_GROUP_ASSISTANT_LEADER` and `CMSG_BATTLEMASTER_JOIN` have left this list entirely, for
/// [`server::group::read_assistant_leader`] and [`server::bg::read_battlemaster_join`].
/// upstream: `WorldSession::HandlePetSpellAutocastOpcode`.
const PET_SPELL_AUTOCAST: u32 = 0x02F3;
/// `CMSG_UPDATE_ACCOUNT_DATA` — wire layout `u32 type` + `u32 decompressed_size` + a raw
/// zlib-compressed blob. The typed crate inflates the blob *during parsing* with a
/// `read_to_end(...).unwrap()`, which panics (a denial of service) on a malformed blob from the
/// network, so the frame is captured here as raw bytes and decompressed downstream with error handling.
/// upstream: `WorldSession::HandleUpdateAccountData`.
const UPDATE_ACCOUNT_DATA: u32 = 0x020B;
/// `CMSG_AUCTION_LIST_ITEMS` — the auction-house search. The typed crate models `auction_quality` as
/// an `ItemQuality` enum and parses it with `(u32 as u8).try_into()?`, which **fails the whole
/// packet** for the client's "any quality" sentinel (`0xFFFFFFFF` → `0xFF`, not a valid quality) —
/// i.e. the default, unfiltered search. The category/inventory-type fields use the same `0xFFFFFFFF`
/// "any" sentinel the enum can't carry either. Parsed here from the reference layout so every search
/// (including the unfiltered one) is honoured. upstream: `WorldSession::HandleAuctionListItems`.
const AUCTION_LIST_ITEMS: u32 = 0x0258;
/// `CMSG_PAGE_TEXT_QUERY` — the page-text lookup behind every readable item (quest notes, letters,
/// books, scrolls) and every page-bearing gameobject. The body is a `u32 pageID` **optionally
/// followed by the source object's 8-byte guid**, so the real client sends either 4 or 12 bytes;
/// vmangos reads it that way with a citation to the 1.12.1 binary itself (`src/game/Server/Packets/
/// Query.cpp:21` — `if (recv_data.rpos() < recv_data.size()) { read_skip<uint64>(); // optional,
/// see 5875 at 0x0056485D }`), and the reference tolerates the tail by simply never looking at it.
/// The typed crate asserts `body_size == 4` and fails `InvalidSize` on the 12-byte form, which is
/// the one the client sends when reading an *item* — so every note silently never opened
/// (support #11, #111). Parsed here with the reference's read-what-you-need semantics.
/// upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandlePageTextQueryOpcode`.
const PAGE_TEXT_QUERY: u32 = 0x005A;

/// A captured `CMSG_UPDATE_ACCOUNT_DATA` frame: the data-type index, the client-reported decompressed
/// size, and the raw zlib-compressed blob (decompressed by the caller). `decompressed_size == 0` is the
/// client's "erase this block" signal. upstream: `WorldSession::HandleUpdateAccountData`.
#[derive(Debug, Clone)]
pub struct AccountDataUpdate {
    /// The `AccountDataType` index (`0..NUM_ACCOUNT_DATA_TYPES`).
    pub data_type: u32,
    /// The client-reported decompressed length (`0` erases the block).
    pub decompressed_size: u32,
    /// The raw zlib-compressed payload, exactly as it arrived.
    pub compressed: Vec<u8>,
}

/// Parses a `CMSG_UPDATE_ACCOUNT_DATA` body: `u32 type`, `u32 decompressed_size`, then the remaining
/// bytes are the zlib blob. upstream: `WorldSession::HandleUpdateAccountData`.
fn read_account_data_update(body: &[u8]) -> std::io::Result<AccountDataUpdate> {
    let mut cursor = body;
    let data_type = read_u32(&mut cursor)?;
    let decompressed_size = read_u32(&mut cursor)?;
    Ok(AccountDataUpdate {
        data_type,
        decompressed_size,
        compressed: cursor.to_vec(),
    })
}

/// A client command the dependency's typed parser models with the wrong wire layout, so it is
/// parsed here from the reference layout and surfaced as a wire-native command instead of a
/// [`ClientOpcodeMessage`]. upstream: the `CMSG_SET_FACTION_*` handlers.
#[derive(Debug, Clone, Copy)]
pub enum FactionToggle {
    /// `CMSG_SET_FACTION_ATWAR`: declare or revoke war on the faction at this reputation list index.
    AtWar { list_index: u32, at_war: bool },
    /// `CMSG_SET_FACTION_INACTIVE`: collapse or restore the faction at this reputation list index.
    Inactive { list_index: u32, inactive: bool },
    /// `CMSG_SET_WATCHED_FACTION`: pin this reputation list index to the experience bar; `-1`
    /// clears it. upstream: `WorldSession::HandleSetWatchedFactionOpcode`.
    Watched { list_index: i32 },
}

/// Parses a `CMSG_SET_FACTION_{ATWAR,INACTIVE}` body (a `u32` reputation list index followed by a
/// `u8` flag, `!= 0` is on) or a `CMSG_SET_WATCHED_FACTION` body (a lone `int32` list index, `-1`
/// = watch nothing). The typed crate reads a `u16` `Faction` enum for all three, both the wrong
/// size and the wrong value space; this is the reference layout. upstream:
/// `WorldSession::HandleSetFactionAtWarOpcode` / `HandleSetFactionInactiveOpcode` /
/// `HandleSetWatchedFactionOpcode`.
fn read_faction_toggle(opcode: u32, body: &[u8]) -> std::io::Result<FactionToggle> {
    let mut cursor = body;
    let list_index = read_u32(&mut cursor)?;
    if opcode == SET_WATCHED_FACTION {
        return Ok(FactionToggle::Watched {
            list_index: list_index.cast_signed(),
        });
    }
    let on = read_u8(&mut cursor)? != 0;
    Ok(if opcode == SET_FACTION_ATWAR {
        FactionToggle::AtWar {
            list_index,
            at_war: on,
        }
    } else {
        FactionToggle::Inactive {
            list_index,
            inactive: on,
        }
    })
}

/// A parsed `CMSG_AUCTION_LIST_ITEMS` search request. The category / inventory-type / quality fields
/// each use the client's `0xFFFFFFFF` "any" sentinel, surfaced here as `None`; `usable` is the
/// client's "only items I can use" checkbox. upstream: `WorldSession::HandleAuctionListItems` /
/// `AuctionHouseObject::BuildListAuctionItems`.
#[derive(Debug, Clone)]
pub struct AuctionListSearch {
    /// The auctioneer NPC the search was issued at (raw guid).
    pub auctioneer: u64,
    /// The page offset, in listings (`MAX_AUCTION_ITEMS_CLIENT_UI_PAGE` per page).
    pub list_from: u32,
    /// The name substring filter (already the client-typed text; matched case-insensitively).
    pub search_name: String,
    /// The minimum required level (`0` = no floor). upstream: `levelmin`.
    pub min_level: u8,
    /// The maximum required level (`0` = no ceiling). upstream: `levelmax`.
    pub max_level: u8,
    /// `proto->InventoryType` filter, with the chest⇄robe equivalence applied downstream
    /// (`auctionSlotID`). `None` for the `0xFFFFFFFF` "any" sentinel.
    pub inventory_type: Option<u32>,
    /// `proto->Class` filter (`auctionMainCategory`). `None` for "any".
    pub item_class: Option<u32>,
    /// `proto->SubClass` filter (`auctionSubCategory`). `None` for "any".
    pub item_subclass: Option<u32>,
    /// `proto->Quality` floor (the search returns quality ≥ this). `None` for "any".
    pub quality: Option<u32>,
    /// The "usable" checkbox: only items the searcher can use (and unknown recipes).
    pub usable: bool,
}

/// Parses a `CMSG_AUCTION_LIST_ITEMS` body in the reference layout. upstream:
/// `WorldSession::HandleAuctionListItems` (the `recv_data >>` sequence).
fn read_auction_list_search(body: &[u8]) -> std::io::Result<AuctionListSearch> {
    /// The client's "any value" sentinel for the category / inventory-type / quality words.
    const ANY: u32 = 0xFFFF_FFFF;
    let any = |word: u32| (word != ANY).then_some(word);
    let mut cursor = body;
    let auctioneer = read_u64(&mut cursor)?;
    let list_from = read_u32(&mut cursor)?;
    let search_name = read_cstring(&mut cursor)?;
    let min_level = read_u8(&mut cursor)?;
    let max_level = read_u8(&mut cursor)?;
    let inventory_type = any(read_u32(&mut cursor)?);
    let item_class = any(read_u32(&mut cursor)?);
    let item_subclass = any(read_u32(&mut cursor)?);
    let quality = any(read_u32(&mut cursor)?);
    let usable = read_u8(&mut cursor)? != 0;
    Ok(AuctionListSearch {
        auctioneer,
        list_from,
        search_name,
        min_level,
        max_level,
        inventory_type,
        item_class,
        item_subclass,
        quality,
        usable,
    })
}

/// Parses a `CMSG_PAGE_TEXT_QUERY` body: a `u32 pageID`, and nothing else that matters. The client
/// appends the source object's guid when the page came from an item or gameobject, and the
/// reference reads past it by never reading it at all — `recv_data >> pageID` leaves the tail in
/// the buffer. Both the 4-byte and the 12-byte form are the real client's, so both are accepted.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandlePageTextQueryOpcode`
fn read_page_text_query(body: &[u8]) -> std::io::Result<u32> {
    let mut cursor = body;
    read_u32(&mut cursor)
}

/// The [`ClientPacket`] for an opcode whose body the reference never reads, or `None`.
///
/// Each pairing below was checked against its handler's signature: a `WorldPacket&
/// /*recv_data*/` — parameter name commented out — is the reference's own statement that the body
/// is unread. Nothing here parses, so nothing here can mis-parse; the only failure mode is
/// pairing an opcode with the wrong variant, which the test beside it pins.
fn empty_body_packet(opcode: u32) -> Option<ClientPacket> {
    /// One row's constructor. A `fn` rather than the value itself: [`ClientPacket`] is neither
    /// `Copy` nor `Clone`, so a table of values could not be a `const`.
    type EmptyBodied = fn() -> ClientPacket;
    /// The table, so the pairing is one list to read rather than fifteen scattered `if`s.
    const EMPTY_BODIED: &[(ClientOpcode, EmptyBodied)] = &[
        (CMSG_CANCEL_AUTO_REPEAT_SPELL, || {
            ClientPacket::CancelAutoRepeatSpell
        }),
        (CMSG_CANCEL_GROWTH_AURA, || ClientPacket::CancelGrowthAura),
        (CMSG_SELF_RES, || ClientPacket::SelfRes),
        (CMSG_TUTORIAL_CLEAR, || ClientPacket::TutorialClear),
        (CMSG_TUTORIAL_RESET, || ClientPacket::TutorialReset),
        (CMSG_TOGGLE_HELM, || ClientPacket::ToggleHelm),
        (CMSG_TOGGLE_CLOAK, || ClientPacket::ToggleCloak),
        (CMSG_NEXT_CINEMATIC_CAMERA, || {
            ClientPacket::NextCinematicCamera
        }),
        (CMSG_COMPLETE_CINEMATIC, || ClientPacket::CompleteCinematic),
        (CMSG_PLAYED_TIME, || ClientPacket::PlayedTime),
        (CMSG_RESET_INSTANCES, || ClientPacket::ResetInstances),
        (CMSG_REQUEST_PET_INFO, || ClientPacket::RequestPetInfo),
        (CMSG_REQUEST_RAID_INFO, || ClientPacket::RequestRaidInfo),
        (CMSG_MOUNTSPECIAL_ANIM, || ClientPacket::MountSpecialAnim),
        (MSG_MOVE_WORLDPORT_ACK, || ClientPacket::MoveWorldportAck),
        (CMSG_MEETINGSTONE_LEAVE, || ClientPacket::MeetingStoneLeave),
        (CMSG_MEETINGSTONE_INFO, || ClientPacket::MeetingStoneInfo),
        (CMSG_PLAYER_LOGOUT, || ClientPacket::PlayerLogout),
        (CMSG_REPOP_REQUEST, || ClientPacket::RepopRequest),
        (CMSG_CHAR_ENUM, || ClientPacket::CharEnum),
    ];
    EMPTY_BODIED
        .iter()
        .find(|&&(candidate, _)| opcode == u32::from(candidate))
        .map(|&(_, build)| build())
}

/// The [`ClientPacket`] for an opcode whose whole body is one `u32`, or `None`.
///
/// Grouped by WIDTH on purpose. The defect this migration exists to prevent is a field read at
/// the wrong size, and it is silent — a `u16` read of a `u32` field yields a plausible small
/// number and leaves two bytes for the next field to swallow. One table per width puts every
/// member's width in one place.
fn single_u32_packet(opcode: u32, body: &[u8]) -> Option<std::io::Result<ClientPacket>> {
    /// One row's constructor.
    type FromU32 = fn(u32) -> ClientPacket;
    const SINGLE_U32: &[(ClientOpcode, FromU32)] = &[
        (CMSG_AREATRIGGER, |trigger_id| ClientPacket::AreaTrigger {
            trigger_id,
        }),
        (CMSG_TUTORIAL_FLAG, |flag| ClientPacket::TutorialFlag {
            flag,
        }),
        (CMSG_STANDSTATECHANGE, |animation_state| {
            ClientPacket::StandStateChange { animation_state }
        }),
        (CMSG_EMOTE, |emote| ClientPacket::Emote { emote }),
        (CMSG_CANCEL_CAST, |spell| ClientPacket::CancelCast { spell }),
        (CMSG_SETSHEATHED, |sheathed| ClientPacket::SetSheathed {
            sheathed,
        }),
        (CMSG_ZONEUPDATE, |zone| ClientPacket::ZoneUpdate { zone }),
        (CMSG_UNLEARN_SKILL, |skill| ClientPacket::UnlearnSkill {
            skill,
        }),
        (CMSG_REQUEST_ACCOUNT_DATA, |data_type| {
            ClientPacket::RequestAccountData { data_type }
        }),
    ];
    let build = SINGLE_U32
        .iter()
        .find(|&&(candidate, _)| opcode == u32::from(candidate))
        .map(|&(_, build)| build)?;
    let mut cursor = body;
    Some(read_u32(&mut cursor).map(build))
}

/// The [`ClientPacket`] for an opcode whose whole body is one FULL eight-byte guid, or `None`.
///
/// Every member here is `recv_data >> guid` on an `ObjectGuid`, which is the eight-byte form —
/// NOT `ReadPackedGuid`. The distinction is per-packet and never inferable from a neighbour, so
/// each was read individually before joining this table.
fn single_guid_packet(opcode: u32, body: &[u8]) -> Option<std::io::Result<ClientPacket>> {
    /// One row's constructor.
    type FromGuid = fn(u64) -> ClientPacket;
    const SINGLE_GUID: &[(ClientOpcode, FromGuid)] = &[
        (CMSG_INSPECT, |target| ClientPacket::Inspect { target }),
        // upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode`
        // (`recv_data >> lguid`).
        (CMSG_LOOT, |target| ClientPacket::Loot { target }),
        (CMSG_SET_SELECTION, |target| ClientPacket::SetSelection {
            target,
        }),
        (CMSG_CHAT_IGNORED, |whisperer| ClientPacket::ChatIgnored {
            whisperer,
        }),
        (CMSG_MEETINGSTONE_JOIN, |stone| {
            ClientPacket::MeetingStoneJoin { stone }
        }),
        (CMSG_SET_ACTIVE_MOVER, |mover| {
            ClientPacket::SetActiveMover { mover }
        }),
        (CMSG_SUMMON_RESPONSE, |summoner| {
            ClientPacket::SummonResponse { summoner }
        }),
        (CMSG_CHAR_DELETE, |character| ClientPacket::CharDelete {
            character,
        }),
        (CMSG_PLAYER_LOGIN, |character| ClientPacket::PlayerLogin {
            character,
        }),
    ];
    let build = SINGLE_GUID
        .iter()
        .find(|&&(candidate, _)| opcode == u32::from(candidate))
        .map(|&(_, build)| build)?;
    let mut cursor = body;
    Some(read_u64(&mut cursor).map(build))
}

/// The [`ClientPacket`] for an opcode whose whole body is one byte, or `None`.
fn single_u8_packet(opcode: u32, body: &[u8]) -> Option<std::io::Result<ClientPacket>> {
    /// One row's constructor.
    type FromU8 = fn(u8) -> ClientPacket;
    const SINGLE_U8: &[(ClientOpcode, FromU8)] = &[
        (CMSG_FAR_SIGHT, |operation| ClientPacket::FarSight {
            operation,
        }),
        (CMSG_SET_ACTIONBAR_TOGGLES, |action_bar| {
            ClientPacket::SetActionBarToggles { action_bar }
        }),
    ];
    let build = SINGLE_U8
        .iter()
        .find(|&&(candidate, _)| opcode == u32::from(candidate))
        .map(|&(_, build)| build)?;
    let mut cursor = body;
    Some(read_u8(&mut cursor).map(build))
}

/// A `CMSG_CHAR_CREATE` body: the name, then nine bytes.
///
/// Every one is the plain `uint8` the reference reads. Race, class and gender in particular are
/// NOT enums here: `HandleCharCreateOpcode` reads them raw and answers `CHAR_CREATE_FAILED` for an
/// unknown race or class (`sChrClassesStore` / `sChrRacesStore` lookups) and `CHAR_CREATE_ERROR`
/// for a gender that is neither 0 nor 1 (`Player::Create`, Player.cpp:770-774) — two different
/// codes, which a parse failure cannot tell apart.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandleCharCreateOpcode`
/// (:334-345)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharCreateRequest {
    /// The requested character name, unnormalized.
    pub name: String,
    /// `ChrRaces.dbc` id.
    pub race: u8,
    /// `ChrClasses.dbc` id.
    pub class: u8,
    /// 0 male, 1 female. Anything else is `CHAR_CREATE_ERROR`, not a parse failure.
    pub gender: u8,
    /// Appearance: skin colour.
    pub skin: u8,
    /// Appearance: face.
    pub face: u8,
    /// Appearance: hair style.
    pub hair_style: u8,
    /// Appearance: hair colour.
    pub hair_color: u8,
    /// Appearance: facial hair.
    pub facial_hair: u8,
    /// The starting-outfit id. Read by the reference and then explicitly unused — `Player::Create`
    /// takes it as `uint8 /*outfitId */` under the comment "FIXME: outfitId not used in player
    /// creating".
    pub outfit_id: u8,
}

/// Parses a `CMSG_CHAR_CREATE` body.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp (:337-345).
fn read_char_create(body: &[u8]) -> std::io::Result<CharCreateRequest> {
    let mut cursor = body;
    Ok(CharCreateRequest {
        name: read_cstring(&mut cursor)?,
        race: read_u8(&mut cursor)?,
        class: read_u8(&mut cursor)?,
        gender: read_u8(&mut cursor)?,
        skin: read_u8(&mut cursor)?,
        face: read_u8(&mut cursor)?,
        hair_style: read_u8(&mut cursor)?,
        hair_color: read_u8(&mut cursor)?,
        facial_hair: read_u8(&mut cursor)?,
        outfit_id: read_u8(&mut cursor)?,
    })
}

/// One inbound client packet, in the shape this crate could parse it.
///
/// The variants are a migration ledger as much as a data type. [`Self::Legacy`] is the only arm
/// whose **body was decoded by `wow_world_messages`**; every other arm was read here, from the
/// reference layout. Migrating an opcode family means moving its arm out of `Legacy` and deleting
/// the fallback that fed it — when `Legacy` is gone, so is the dependency.
///
/// The predecessor of this type was a struct of six `Option` side-channels, one added per migrated
/// opcode, which every arm of [`read_client_message`] had to construct in full. It was 176 bytes;
/// this enum is less than half that, and adding a packet is a variant instead of a field on
/// everything.
#[derive(Debug)]
pub enum ClientPacket {
    /// A movement opcode, or one of the `MovementInfo`-bearing ACKs. Carries the typed message
    /// **and** the exact `MovementInfo` byte slice, because a relay forwards those bytes verbatim
    /// rather than re-serializing (which is what the reference does — it re-emits the identical
    /// layout).
    /// Boxed: the packet now carries the whole `MovementInfo` inline, which is far larger than
    /// any other variant's payload, and `ClientPacket` rides the per-session read loop once per
    /// inbound frame.
    Movement(Box<MovementPacket>),
    /// `CMSG_SET_FACTION_ATWAR` / `CMSG_SET_FACTION_INACTIVE` / `CMSG_SET_WATCHED_FACTION`.
    /// The typed crate reads a `u16` `Faction` enum for all three — both the wrong size and the
    /// wrong value space.
    FactionToggle(FactionToggle),
    /// `CMSG_UPDATE_ACCOUNT_DATA`, captured compressed. Kept off the typed crate to keep its
    /// panicking inline zlib inflate off the network path.
    AccountDataUpdate(AccountDataUpdate),
    /// `CMSG_AUCTION_LIST_ITEMS`. The typed crate's `ItemQuality` cannot carry the client's
    /// `0xFFFFFFFF` "any" sentinel, so the default unfiltered search failed outright.
    AuctionListItems(AuctionListSearch),
    /// `MSG_QUEST_PUSH_RESULT`. The typed crate's `QuestPartyMessage` models `0..=8` and drops the
    /// frame for anything else; the reference reads a plain `uint8` and relays it unvalidated.
    /// See [`server::quest_log`].
    QuestPushResult(server::quest_log::QuestPushResult),
    /// `CMSG_GAMEOBJ_USE` — right-clicked a gameobject. See [`server::gameobject`].
    GameObjectUse {
        /// The object's guid, resolved server-side before anything happens.
        object: u64,
    },
    /// `CMSG_GAMEOBJECT_QUERY` — the client wants a gameobject template it has not cached.
    GameObjectQuery {
        /// The template entry.
        entry: u32,
        /// The object instance the client asked from. The reference reads it and never uses it.
        object: u64,
    },
    /// `CMSG_QUEST_QUERY` — the client wants a quest template it has not cached.
    /// See [`server::quest_log`].
    QuestQuery {
        /// The quest id, unvalidated on the wire.
        quest_id: u32,
    },
    /// `CMSG_QUESTLOG_SWAP_QUEST` — dragged one log entry onto another.
    QuestLogSwapQuest {
        /// The first slot, a raw byte. The range check is gameplay.
        first: u8,
        /// The second slot.
        second: u8,
    },
    /// `CMSG_QUESTLOG_REMOVE_QUEST` — abandoned a quest from the log.
    QuestLogRemoveQuest {
        /// The slot, a raw byte.
        slot: u8,
    },
    /// `CMSG_QUEST_CONFIRM_ACCEPT` — took a groupmate's shared quest from the confirmation box.
    QuestConfirmAccept {
        /// The quest the box was raised for.
        quest_id: u32,
    },
    /// `CMSG_PUSHQUESTTOPARTY` — shared a quest with the party.
    PushQuestToParty {
        /// The quest being shared.
        quest_id: u32,
    },
    /// `CMSG_QUESTGIVER_CANCEL` — escaped out of a quest dialog. Empty body; the reference's whole
    /// handler is `_player->GetPlayerMenu()->CloseGossip()`.
    QuestGiverCancel,
    /// `CMSG_ATTACKSWING` — start swinging at this unit. See [`server::attack`].
    AttackSwing {
        /// The victim's FULL guid. The reference then rejects a guid that is not a live unit on
        /// the player's own map; that is a lookup on the value, not a parse, so it stays in
        /// `world-core`.
        victim: u64,
    },
    /// `CMSG_ATTACKSTOP` — stop swinging. Empty body: the reference's handler signature is
    /// `WorldPacket& /*recv_data*/`.
    AttackStop,
    /// `CMSG_GMTICKET_SYSTEMSTATUS` — is the help queue taking tickets? Empty body.
    /// See [`server::gm_ticket`].
    GmTicketSystemStatus,
    /// `CMSG_GMTICKET_GETTICKET` — show me my open ticket. Empty body.
    GmTicketGetTicket,
    /// `CMSG_GMTICKET_DELETETICKET` — abandon my open ticket. Empty body.
    GmTicketDeleteTicket,
    /// `CMSG_GMTICKET_CREATE` — file a ticket. See [`server::gm_ticket`].
    GmTicketCreate(Box<server::gm_ticket::GmTicketCreate>),
    /// `CMSG_GMTICKET_UPDATETEXT` — the ticket's new text, and nothing else in front of it.
    /// See [`server::gm_ticket`] for why this port reads no leading category byte.
    GmTicketUpdateText {
        /// The whole body, as one C-string.
        message: String,
    },
    /// `CMSG_GMSURVEY_SUBMIT` — the post-resolution satisfaction survey.
    /// See [`server::gm_ticket`].
    GmSurveySubmit(Box<server::gm_ticket::GmSurveySubmit>),
    /// `CMSG_BATTLEMASTER_HELLO` — talked to a battlemaster. See [`server::bg`].
    BattlemasterHello {
        /// The battlemaster's guid, which the reference resolves to a live `isBattleMaster()`
        /// creature on the player's own map and drops the request otherwise.
        battlemaster: u64,
    },
    /// `CMSG_BATTLEMASTER_JOIN` — queued for a battleground. See [`server::bg`].
    BattlemasterJoin(server::bg::BattlemasterJoin),
    /// `CMSG_BATTLEFIELD_LIST` — the PvP frame asking which instances are joinable.
    BattlefieldList {
        /// The battleground's map id, unvalidated on the wire.
        map_id: u32,
    },
    /// `CMSG_BATTLEFIELD_STATUS` — an empty-bodied poll for every queue slot the player holds.
    /// The reference's handler takes `WorldPacket& /*recv_data*/` and reads nothing.
    BattlefieldStatusRequest,
    /// `CMSG_BATTLEFIELD_PORT` — the answer to the "Enter Battle" prompt. See [`server::bg`].
    BattlefieldPort {
        /// The battleground's map id. **Read before the action**, despite being declared after it.
        map_id: u32,
        /// `1` enters, `0` drops the invitation. A raw `u8`: the reference reads it unvalidated
        /// and refuses anything else in the handler, so the check is gameplay, not parsing.
        action: u8,
    },
    /// `CMSG_LEAVE_BATTLEFIELD` — left the match from inside it.
    LeaveBattlefield {
        /// The map the client thinks it is on; the reference drops the request when it disagrees.
        map_id: u32,
    },
    /// `MSG_PVP_LOG_DATA` — the client opened the scoreboard. Empty body.
    PvpLogDataRequest,
    /// `MSG_BATTLEGROUND_PLAYER_POSITIONS` — the minimap wants the team dots. Empty body.
    BattlegroundPlayerPositionsRequest,
    /// `CMSG_AREA_SPIRIT_HEALER_QUERY` — how long until the healer's next resurrection pulse.
    AreaSpiritHealerQuery {
        /// The healer's guid, re-checked against `isSpiritService()` before the reply.
        healer: u64,
    },
    /// `CMSG_AREA_SPIRIT_HEALER_QUEUE` — join that healer's resurrection queue. Same body as
    /// [`Self::AreaSpiritHealerQuery`], different opcode.
    AreaSpiritHealerQueue {
        /// The healer's guid, re-checked against `isSpiritService()` before queueing.
        healer: u64,
    },
    /// `CMSG_BINDER_ACTIVATE` — the client's answer to the innkeeper's bind question.
    /// See [`server::binder`].
    BinderActivate {
        /// The innkeeper guid the client was asked about. Load-bearing: the reference resolves it
        /// to a live `UNIT_NPC_FLAG_INNKEEPER` in interact range and drops the request otherwise.
        binder: u64,
    },
    /// `CMSG_DUEL_ACCEPTED` — the challenged player accepted. The reference reads an arbiter guid
    /// here and never looks at it again (the duel is resolved entirely from `GetPlayer()->duel`),
    /// so nothing carries forward past parsing. See [`server::duel`].
    DuelAccepted,
    /// `CMSG_DUEL_CANCELLED` — declined the popup, cancelled the countdown, or `/forfeit` mid-fight
    /// (disambiguated server-side by duel state). Same unused-guid shape as
    /// [`Self::DuelAccepted`]. See [`server::duel`].
    DuelCancelled,
    /// `CMSG_BANKER_ACTIVATE` — right-clicked a banker to open the bank window. See
    /// [`server::bank`].
    BankerActivate {
        /// The banker guid, resolved server-side against `CheckBanker` before the window opens.
        banker: u64,
    },
    /// `CMSG_BUY_BANK_SLOT` — bought the next bank bag slot. The slot INDEX is never on the wire;
    /// the handler buys `GetBankBagSlotCount() + 1` itself. See [`server::bank`].
    BuyBankSlot {
        /// The banker guid, re-checked against `CheckBanker` before the purchase.
        banker: u64,
    },
    /// `CMSG_AUTOBANK_ITEM` — right-click deposit into the bank. See [`server::bank`].
    AutoBankItem {
        /// Source bag.
        bag: u8,
        /// Source slot.
        slot: u8,
    },
    /// `CMSG_AUTOSTORE_BANK_ITEM` — right-click move between bank and bags, direction decided by
    /// whether `bag`/`slot` name a bank position. See [`server::bank`].
    AutoStoreBankItem {
        /// Source bag.
        bag: u8,
        /// Source slot.
        slot: u8,
    },
    /// `CMSG_INITIATE_TRADE` — proposed a trade to another player. See [`server::trade`].
    InitiateTrade {
        /// The invited player's guid.
        target: u64,
    },
    /// `CMSG_BEGIN_TRADE` — the invited player confirmed; both windows open.
    BeginTrade,
    /// `CMSG_BUSY_TRADE` — declined: busy.
    BusyTrade,
    /// `CMSG_IGNORE_TRADE` — declined: ignoring the inviter.
    IgnoreTrade,
    /// `CMSG_ACCEPT_TRADE` — accepted the trade. The reference reads a `u32` it never looks at
    /// again, so nothing carries forward past parsing. See [`server::trade`].
    AcceptTrade,
    /// `CMSG_UNACCEPT_TRADE` — retracted trade acceptance.
    UnacceptTrade,
    /// `CMSG_CANCEL_TRADE` — cancelled the trade.
    CancelTrade,
    /// `CMSG_SET_TRADE_ITEM` — placed an item into a trade slot. See [`server::trade`].
    SetTradeItem {
        /// The trade-window slot receiving the item.
        trade_slot: u8,
        /// Source bag.
        bag: u8,
        /// Source slot.
        slot: u8,
    },
    /// `CMSG_CLEAR_TRADE_ITEM` — cleared a trade slot.
    ClearTradeItem {
        /// The trade-window slot to clear.
        trade_slot: u8,
    },
    /// `CMSG_SET_TRADE_GOLD` — set the gold offered in a trade.
    SetTradeGold {
        /// Copper offered.
        gold: u32,
    },
    /// `CMSG_CANCEL_AURA` — cancelled a buff/debuff on the player. See [`server::pet`].
    CancelAura {
        /// The spell id to cancel.
        spell_id: u32,
    },
    /// `CMSG_PET_SET_ACTION` — set or swapped a pet action-bar slot. See [`server::pet`].
    PetSetAction(server::pet::PetSetAction),
    /// `CMSG_PET_ACTION` — ordered the pet: command, spell, or attack. See [`server::pet`].
    PetAction(server::pet::PetAction),
    /// `CMSG_PET_ABANDON` — abandoned or dismissed the pet.
    PetAbandon {
        /// The pet's guid.
        pet: u64,
    },
    /// `CMSG_PET_RENAME` — renamed the pet. See [`server::pet`].
    PetRename {
        /// The pet's guid.
        pet: u64,
        /// The requested new name.
        name: String,
    },
    /// `CMSG_PET_CANCEL_AURA` — cancelled a buff/debuff on the pet. See [`server::pet`].
    PetCancelAura(server::pet::PetCancelAura),
    /// `CMSG_PET_STOP_ATTACK` — ordered the pet to stop attacking.
    PetStopAttack {
        /// The pet's guid.
        pet: u64,
    },
    /// `CMSG_PET_UNLEARN` — reset the pet's learned spells for a fee.
    PetUnlearn {
        /// The pet's guid.
        pet: u64,
    },
    /// `CMSG_GOSSIP_HELLO` — right-clicked an NPC to open its gossip menu. See [`server::gossip`].
    GossipHello {
        /// The NPC's guid.
        npc: u64,
    },
    /// `CMSG_GOSSIP_SELECT_OPTION` — clicked a gossip menu option. See [`server::gossip`].
    GossipSelectOption(server::gossip::GossipSelectOption),
    /// `CMSG_NPC_TEXT_QUERY` — asked for an NPC's gossip greeting text. See [`server::gossip`].
    NpcTextQuery {
        /// The greeting text id.
        text_id: u32,
        /// The NPC's guid.
        guid: u64,
    },
    /// `CMSG_LIST_INVENTORY` — right-clicked a vendor to open its stock list.
    ListInventory {
        /// The vendor's guid.
        vendor: u64,
    },
    /// `CMSG_SELL_ITEM` — sells a stack (or part of one) to a vendor. See [`server::vendor`].
    SellItem(server::vendor::SellItem),
    /// `CMSG_BUY_ITEM` — buys from a vendor's stock, no drag destination. See [`server::vendor`].
    BuyItem(server::vendor::BuyItem),
    /// `CMSG_BUY_ITEM_IN_SLOT` — buys from a vendor, dragged to a bag/slot. See
    /// [`server::vendor`].
    BuyItemInSlot(server::vendor::BuyItemInSlot),
    /// `CMSG_BUYBACK_ITEM` — buys a sold item back from the buyback ring.
    BuybackItem {
        /// The vendor's guid.
        vendor: u64,
        /// The raw buyback window slot (69-80), unvalidated.
        slot: u32,
    },
    /// `CMSG_REPAIR_ITEM` — pays an NPC to repair one item, or everything (empty item guid).
    RepairItem {
        /// The repairing npc's guid.
        npc: u64,
        /// The item to repair, or an all-zero guid for "repair everything".
        item: u64,
    },
    /// `CMSG_NAME_QUERY` — asks for a character's name/race/gender/class. See [`server::social`].
    NameQuery {
        /// The character's guid.
        guid: u64,
    },
    /// `CMSG_FRIEND_LIST` — asks for the caller's own friend list. See [`server::social`].
    FriendList,
    /// `CMSG_ADD_FRIEND` — befriends the named character. See [`server::social`].
    AddFriend {
        /// The target character's name.
        name: String,
    },
    /// `CMSG_DEL_FRIEND` — removes the friend with this guid. See [`server::social`].
    DelFriend {
        /// The friend's guid.
        guid: u64,
    },
    /// `CMSG_ADD_IGNORE` — ignores the named character. See [`server::social`].
    AddIgnore {
        /// The target character's name.
        name: String,
    },
    /// `CMSG_DEL_IGNORE` — stops ignoring the contact with this guid. See [`server::social`].
    DelIgnore {
        /// The contact's guid.
        guid: u64,
    },
    /// `CMSG_WHO` — a `/who` query. See [`server::social`].
    Who(Box<server::social::WhoRequest>),
    /// `CMSG_PETITION_SHOWLIST` — right-clicked a petitioner NPC. See [`server::petition`].
    PetitionShowlist {
        /// The petitioner NPC's guid.
        npc: u64,
    },
    /// `CMSG_PETITION_BUY` — buys a guild charter. See [`server::petition`].
    PetitionBuy(server::petition::PetitionBuy),
    /// `CMSG_PETITION_SHOW_SIGNATURES` — asks for a charter's current signers. See
    /// [`server::petition`].
    PetitionShowSignatures {
        /// The charter's guid.
        petition: u64,
    },
    /// `CMSG_PETITION_SIGN` — signs a charter. See [`server::petition`].
    PetitionSign(server::petition::PetitionSign),
    /// `MSG_PETITION_DECLINE` (client half) — declined to sign a charter. See
    /// [`server::petition`].
    PetitionDecline {
        /// The charter's guid.
        petition: u64,
    },
    /// `CMSG_OFFER_PETITION` — presents a charter to another player to sign. See
    /// [`server::petition`].
    OfferPetition(server::petition::OfferPetition),
    /// `CMSG_TURN_IN_PETITION` — founds the guild from a fully-signed charter. See
    /// [`server::petition`].
    TurnInPetition {
        /// The charter's guid.
        petition: u64,
    },
    /// `CMSG_PETITION_QUERY` — asks for a charter's details. See [`server::petition`].
    PetitionQuery {
        /// The charter's guid (the leading guild guid the reference also reads is discarded).
        petition: u64,
    },
    /// `MSG_PETITION_RENAME` (client half) — renames a charter still in the owner's bags. See
    /// [`server::petition`].
    PetitionRename(server::petition::PetitionRename),
    /// `CMSG_GUILD_QUERY` — a bare guild id. See [`server::guild`].
    GuildQuery {
        /// The queried guild's id.
        guild_id: u32,
    },
    /// `CMSG_GUILD_CREATE` — cstring guild name. See [`server::guild`].
    GuildCreate {
        /// The new guild's name.
        name: String,
    },
    /// `CMSG_GUILD_INVITE` — cstring target character name. See [`server::guild`].
    GuildInvite {
        /// The invited character's name.
        target_name: String,
    },
    /// `CMSG_GUILD_ACCEPT` — empty body; accepts the pending invite.
    GuildAccept,
    /// `CMSG_GUILD_DECLINE` — empty body; refuses the pending invite.
    GuildDecline,
    /// `CMSG_GUILD_INFO` — empty body; asks for the founding date and member/account counts.
    GuildInfo,
    /// `CMSG_GUILD_ROSTER` — empty body; asks for the full member list. See
    /// [`server::guild`].
    GuildRoster,
    /// `CMSG_GUILD_PROMOTE` — cstring target character name.
    GuildPromote {
        /// The promoted member's name.
        name: String,
    },
    /// `CMSG_GUILD_DEMOTE` — cstring target character name.
    GuildDemote {
        /// The demoted member's name.
        name: String,
    },
    /// `CMSG_GUILD_LEAVE` — empty body.
    GuildLeave,
    /// `CMSG_GUILD_REMOVE` — cstring target character name.
    GuildRemove {
        /// The kicked member's name.
        name: String,
    },
    /// `CMSG_GUILD_DISBAND` — empty body.
    GuildDisband,
    /// `CMSG_GUILD_LEADER` — cstring new leader name.
    GuildLeader {
        /// The new leader's name.
        name: String,
    },
    /// `CMSG_GUILD_MOTD` — cstring MOTD, or an empty body clearing it. See [`server::guild`].
    GuildMotd {
        /// The new MOTD (empty clears it).
        motd: String,
    },
    /// `CMSG_GUILD_INFO_TEXT` — cstring guild info text.
    GuildInfoText {
        /// The new info text.
        info: String,
    },
    /// `CMSG_GUILD_RANK` — rank id, rights mask, and the rank's new name (leader only).
    GuildRank {
        /// The rank id.
        rank_id: u32,
        /// The new rights mask.
        rights: u32,
        /// The new rank name.
        name: String,
    },
    /// `CMSG_GUILD_ADD_RANK` — cstring new rank name (leader only).
    GuildAddRank {
        /// The new rank's name.
        name: String,
    },
    /// `CMSG_GUILD_DEL_RANK` — empty body; drops the lowest rank (leader only).
    GuildDelRank,
    /// `CMSG_GUILD_SET_PUBLIC_NOTE` — target name, then the new public note. See
    /// [`server::guild`].
    GuildSetPublicNote {
        /// The member's name.
        name: String,
        /// The new public note.
        note: String,
    },
    /// `CMSG_GUILD_SET_OFFICER_NOTE` — target name, then the new officer note. See
    /// [`server::guild`].
    GuildSetOfficerNote {
        /// The member's name.
        name: String,
        /// The new officer note.
        note: String,
    },
    /// `CMSG_JOIN_CHANNEL` — channel name + password. See [`server::channel`].
    ChannelJoin {
        /// The channel name.
        name: String,
        /// The supplied password (empty = none).
        password: String,
    },
    /// `CMSG_LEAVE_CHANNEL` — a bare channel name.
    ChannelLeave {
        /// The channel name.
        name: String,
    },
    /// `CMSG_CHANNEL_LIST` — a bare channel name.
    ChannelList {
        /// The channel name.
        name: String,
    },
    /// `CMSG_CHANNEL_PASSWORD` — channel name + new password.
    ChannelPassword {
        /// The channel name.
        name: String,
        /// The new password (empty clears it).
        password: String,
    },
    /// `CMSG_CHANNEL_SET_OWNER` — channel name + the named new owner.
    ChannelSetOwner {
        /// The channel name.
        name: String,
        /// The new owner's character name.
        target: String,
    },
    /// `CMSG_CHANNEL_OWNER` — a bare channel name.
    ChannelOwner {
        /// The channel name.
        name: String,
    },
    /// `CMSG_CHANNEL_MODERATOR` — channel name + the named target.
    ChannelModerator {
        /// The channel name.
        name: String,
        /// The target character name.
        target: String,
    },
    /// `CMSG_CHANNEL_UNMODERATOR` — channel name + the named target.
    ChannelUnmoderator {
        /// The channel name.
        name: String,
        /// The target character name.
        target: String,
    },
    /// `CMSG_CHANNEL_MUTE` — channel name + the named target.
    ChannelMute {
        /// The channel name.
        name: String,
        /// The target character name.
        target: String,
    },
    /// `CMSG_CHANNEL_UNMUTE` — channel name + the named target.
    ChannelUnmute {
        /// The channel name.
        name: String,
        /// The target character name.
        target: String,
    },
    /// `CMSG_CHANNEL_INVITE` — channel name + the named target.
    ChannelInvite {
        /// The channel name.
        name: String,
        /// The invited character's name.
        target: String,
    },
    /// `CMSG_CHANNEL_KICK` — channel name + the named target.
    ChannelKick {
        /// The channel name.
        name: String,
        /// The target character name.
        target: String,
    },
    /// `CMSG_CHANNEL_BAN` — channel name + the named target.
    ChannelBan {
        /// The channel name.
        name: String,
        /// The target character name.
        target: String,
    },
    /// `CMSG_CHANNEL_UNBAN` — channel name + the named target.
    ChannelUnban {
        /// The channel name.
        name: String,
        /// The target character name.
        target: String,
    },
    /// `CMSG_CHANNEL_ANNOUNCEMENTS` — a bare channel name.
    ChannelAnnouncements {
        /// The channel name.
        name: String,
    },
    /// `CMSG_CHANNEL_MODERATE` — a bare channel name.
    ChannelModerate {
        /// The channel name.
        name: String,
    },
    /// `CMSG_QUERY_TIME` — empty body; the client wants the server's clock. See
    /// [`server::session::query_time_response`].
    QueryTime,
    /// `CMSG_MOVE_SPLINE_DONE` — the client's end-of-spline ack. The reference reads and discards
    /// it (landing is server-clocked), so this port never needs its fields either.
    MoveSplineDone,
    /// `CMSG_PET_NAME_QUERY` — asks a pet's name. See [`server::pet::pet_name_query_response`].
    PetNameQuery {
        /// The pet number the client caches its answer under.
        pet_number: u32,
        /// The pet's guid.
        pet: u64,
    },
    /// `CMSG_GROUP_INVITE` — "invite the character named this". See [`server::group`].
    GroupInvite {
        /// The invited character's name, as typed.
        name: String,
    },
    /// `CMSG_GROUP_ACCEPT` — empty body; joins the offered group. See [`server::group`].
    GroupAccept,
    /// `CMSG_GROUP_DECLINE` — empty body; refuses the offer. See [`server::group`].
    GroupDecline,
    /// `CMSG_GROUP_UNINVITE` — kick by name (the `/kick` command). See [`server::group`].
    GroupUninvite {
        /// The kicked character's name.
        name: String,
    },
    /// `CMSG_GROUP_UNINVITE_GUID` — kick by guid (the raid-frame right-click). See
    /// [`server::group`].
    GroupUninviteGuid {
        /// The kicked member's guid.
        target: u64,
    },
    /// `CMSG_GROUP_SET_LEADER` — hand leadership to this member. See [`server::group`].
    GroupSetLeader {
        /// The new leader's guid.
        target: u64,
    },
    /// `CMSG_GROUP_DISBAND` — empty body; leave the group. See [`server::group`].
    GroupDisband,
    /// `CMSG_GROUP_RAID_CONVERT` — empty body; turn the party into a raid. See
    /// [`server::group`].
    GroupRaidConvert,
    /// `CMSG_LOOT_METHOD` — the leader changed how loot is split. See [`server::group`].
    LootMethod(server::group::LootMethodChange),
    /// `CMSG_GROUP_CHANGE_SUB_GROUP` — move a raid member into another subgroup. See
    /// [`server::group`].
    GroupChangeSubGroup {
        /// The member to move.
        name: String,
        /// The destination subgroup. Raw: the reference's `>= MAX_RAID_SUBGROUPS` refusal is a
        /// handler decision made after the read.
        subgroup: u8,
    },
    /// `CMSG_GROUP_SWAP_SUB_GROUP` — swap two raid members' subgroups. See [`server::group`].
    GroupSwapSubGroup {
        /// The first member.
        first: String,
        /// The second member.
        second: String,
    },
    /// `CMSG_GROUP_ASSISTANT_LEADER` — set or clear a member's raid-assistant bit. See
    /// [`server::group`].
    GroupAssistantLeader {
        /// The member whose bit changes.
        target: u64,
        /// The reference's `(flag != 0)` test, not a two-value bool.
        assistant: bool,
    },
    /// `CMSG_REQUEST_PARTY_MEMBER_STATS` — asks for one member's full party-frame snapshot,
    /// answered with `SMSG_PARTY_MEMBER_STATS_FULL`. See [`server::group`].
    RequestPartyMemberStats {
        /// The member being asked about.
        target: u64,
    },
    /// `MSG_MINIMAP_PING` (client half) — where on the minimap the player clicked. The guid is
    /// stamped on by the server on the way back out. See [`server::group`].
    MinimapPing {
        /// Minimap x.
        x: f32,
        /// Minimap y.
        y: f32,
    },
    /// `CMSG_LOOT` — right-clicking a corpse or chest to open its loot window. One FULL guid.
    ///
    /// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode` (:90)
    Loot {
        /// The corpse, chest or object being looted.
        target: u64,
    },
    /// `CMSG_TOGGLE_PVP` — the `/pvp` toggle. `enable` is `Some` only for the one-byte explicit
    /// form; the stock client sends an EMPTY body, which means "flip it".
    ///
    /// The body SIZE is the discriminant, which is why this cannot be a plain optional field in a
    /// generated model: the dependency rejects `body_size > 1` and decodes the byte with a
    /// `read_bool_u8` that panics on anything but 0/1.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleTogglePvP` (:323)
    TogglePvp {
        /// `Some(state)` for the explicit one-byte form, `None` to toggle.
        enable: Option<bool>,
    },
    /// `CMSG_PET_SPELL_AUTOCAST` — the pet-bar autocast toggle: full guid, spell id, and a state
    /// byte the reference tests with `!= 0`.
    ///
    /// upstream: classic/src/game/Entities/PetHandler.cpp
    /// `WorldSession::HandlePetSpellAutocastOpcode` (:718)
    PetSpellAutocast {
        /// The pet (a FULL `u64` guid, not packed).
        pet: u64,
        /// The spell whose autocast is being toggled.
        spell: u32,
        /// Whether autocast is on.
        enable: bool,
    },
    /// `MSG_RANDOM_ROLL` (client half) — the `/roll` bounds, unvalidated. See [`server::group`].
    RandomRoll {
        /// The low bound.
        minimum: u32,
        /// The high bound.
        maximum: u32,
    },
    /// `MSG_RAID_TARGET_UPDATE` (client half) — set/clear one marker, or ask for the whole set.
    /// See [`server::group`].
    RaidTargetUpdate {
        /// The icon slot, as the raw `u8`. [`server::group::RAID_TARGET_REQUEST_ICONS`] (`0xFF`)
        /// is the "send me the list" query; the reference range-checks everything else one field
        /// deep, inside `Group::SetTargetIcon`.
        index: u8,
        /// The marked unit — `None` for the query, which carries no guid at all.
        target: Option<u64>,
    },
    /// `MSG_RAID_READY_CHECK` (client half) — `None` starts a check, `Some(state)` answers one.
    /// The **emptiness of the body** is the reference's own discriminant. See [`server::group`].
    RaidReadyCheck {
        /// The answer, or `None` when this is the leader starting a check.
        answer: Option<u8>,
    },
    /// `CMSG_AUTOSTORE_LOOT_ITEM` — clicked one line of the open loot window. See
    /// [`server::loot`].
    AutostoreLootItem {
        /// The loot slot, unvalidated.
        slot: u8,
    },
    /// `CMSG_LOOT_MONEY` — empty body; take the coin. See [`server::loot`].
    LootMoney,
    /// `CMSG_LOOT_RELEASE` — closed the loot window. See [`server::loot`].
    LootRelease {
        /// The loot object being released.
        loot: u64,
    },
    /// `CMSG_LOOT_MASTER_GIVE` — the master looter assigned an item. See [`server::loot`].
    LootMasterGive(server::loot::LootMasterGive),
    /// `CMSG_USE_ITEM` — used an item, possibly at a target. See [`server::items`].
    ///
    /// **Boxed.** A `SpellCastTargets` is ~128 bytes (four optional guids, two optional positions
    /// and an optional `String`), and `ClientPacket` rides the per-session read loop once per
    /// inbound frame — the size assertion below is what keeps that cost from being paid on every
    /// heartbeat.
    UseItem(Box<server::items::UseItem>),
    /// `CMSG_OPEN_ITEM` — opened a container item (a lockbox, a clam). See [`server::items`].
    OpenItem {
        /// The bag the item is in.
        bag: u8,
        /// The slot within that bag.
        slot: u8,
    },
    /// `CMSG_AUTOEQUIP_ITEM` — right-clicked a wearable item in a bag. See [`server::items`].
    AutoEquipItem {
        /// The bag the item is in.
        bag: u8,
        /// The slot within that bag.
        slot: u8,
    },
    /// `CMSG_AUTOSTORE_BAG_ITEM` — shift-clicked an item into a particular bag. See
    /// [`server::items`].
    AutoStoreBagItem {
        /// The bag the item is in now.
        source_bag: u8,
        /// The slot it is in now.
        source_slot: u8,
        /// The bag it should end up in.
        dest_bag: u8,
    },
    /// `CMSG_SWAP_ITEM` — dragged an item between two bag slots. **The wire puts the destination
    /// first**; the parsed struct does not. See [`server::items`].
    SwapItem(server::items::SwapItem),
    /// `CMSG_SWAP_INV_ITEM` — dragged between two player-array slots (paper doll, backpack). See
    /// [`server::items`].
    SwapInvItem {
        /// The slot being moved out of.
        source_slot: u8,
        /// The slot being moved into.
        dest_slot: u8,
    },
    /// `CMSG_SPLIT_ITEM` — split a stack. See [`server::items`].
    SplitItem(server::items::SplitItem),
    /// `CMSG_DESTROYITEM` — deleted an item. The reference reads three trailing bytes it never
    /// uses; they are consumed and dropped. See [`server::items`].
    DestroyItem(server::items::DestroyItem),
    /// `CMSG_CAST_SPELL` — a spell cast with its target block. See [`server::items`] and
    /// [`server::spell_targets`].
    CastSpell {
        /// The spell id, unvalidated — the reference looks it up after the read.
        spell_id: u32,
        /// The targets the client bound. Boxed for the same reason [`Self::UseItem`] is.
        targets: Box<server::spell_targets::SpellCastTargets>,
    },
    /// `CMSG_SET_AMMO` — picked the ammo stack the ranged weapon fires. See [`server::items`].
    SetAmmo {
        /// The ammo item's ENTRY, not a guid.
        item: u32,
    },
    /// `MSG_AUCTION_HELLO` (client half) — right-clicked an auctioneer. See [`server::auction`].
    AuctionHello {
        /// The auctioneer's guid.
        auctioneer: u64,
    },
    /// `CMSG_AUCTION_SELL_ITEM` — list an inventory item. See [`server::auction`].
    AuctionSellItem(server::auction::SellItem),
    /// `CMSG_AUCTION_REMOVE_ITEM` — the owner cancels a listing. See [`server::auction`].
    AuctionRemoveItem {
        /// The auctioneer's guid.
        auctioneer: u64,
        /// The auction to cancel.
        auction_id: u32,
    },
    /// `CMSG_AUCTION_LIST_OWNER_ITEMS` — the caller's own listings. See [`server::auction`].
    AuctionListOwnerItems {
        /// The auctioneer's guid.
        auctioneer: u64,
        /// The page offset the client is scrolled to.
        list_from: u32,
    },
    /// `CMSG_AUCTION_PLACE_BID` — a bid or a buyout. See [`server::auction`].
    AuctionPlaceBid {
        /// The auctioneer's guid.
        auctioneer: u64,
        /// The auction being bid on.
        auction_id: u32,
        /// The amount offered.
        price: u32,
    },
    /// `CMSG_AUCTION_LIST_BIDDER_ITEMS` — the auctions the caller is bidding on, plus the ids the
    /// client believes it has been outbid on. See [`server::auction`].
    AuctionListBidderItems(server::auction::ListBidderItems),
    /// `CMSG_QUESTGIVER_STATUS_QUERY` — what icon should float over this giver? See
    /// [`server::quest_giver`].
    QuestGiverStatusQuery {
        /// The questgiver's guid.
        giver: u64,
    },
    /// `CMSG_QUESTGIVER_HELLO` — opened a questgiver's greeting frame. See
    /// [`server::quest_giver`].
    QuestGiverHello {
        /// The questgiver's guid.
        giver: u64,
    },
    /// `CMSG_QUESTGIVER_QUERY_QUEST` — show me this quest's accept dialog. See
    /// [`server::quest_giver`].
    QuestGiverQueryQuest {
        /// The questgiver's guid.
        giver: u64,
        /// The quest id, unvalidated — the reference checks it against the giver's own relations
        /// after the read.
        quest: u32,
    },
    /// `CMSG_QUESTGIVER_ACCEPT_QUEST` — took the quest. See [`server::quest_giver`].
    QuestGiverAcceptQuest {
        /// The questgiver's guid.
        giver: u64,
        /// The quest id.
        quest: u32,
    },
    /// `CMSG_QUESTGIVER_COMPLETE_QUEST` — clicked the `?` to hand in. See
    /// [`server::quest_giver`].
    QuestGiverCompleteQuest {
        /// The questgiver's guid.
        giver: u64,
        /// The quest id.
        quest: u32,
    },
    /// `CMSG_QUESTGIVER_REQUEST_REWARD` — asked to see the reward panel. See
    /// [`server::quest_giver`].
    QuestGiverRequestReward {
        /// The questgiver's guid.
        giver: u64,
        /// The quest id.
        quest: u32,
    },
    /// `CMSG_QUESTGIVER_CHOOSE_REWARD` — picked a reward and turned the quest in. See
    /// [`server::quest_giver`].
    QuestGiverChooseReward {
        /// The questgiver's guid.
        giver: u64,
        /// The quest id.
        quest: u32,
        /// Which reward slot was clicked. Unvalidated here: the reference range-checks it in the
        /// handler and logs "probably packet hacking", which drops the request rather than the
        /// frame.
        reward: u32,
    },
    /// `CMSG_TRAINER_LIST` — right-clicked a trainer to open its offered-spell list. See
    /// [`server::trainer`].
    TrainerList {
        /// The trainer's guid.
        trainer: u64,
    },
    /// `CMSG_TRAINER_BUY_SPELL` — pays for and learns a trainer-offered spell. See
    /// [`server::trainer`].
    TrainerBuySpell(server::trainer::TrainerBuySpell),
    /// `CMSG_TAXINODE_STATUS_QUERY` — does the player know the node this flight master serves?
    /// See [`server::taxi`].
    TaxiNodeStatusQuery {
        /// The flight master's guid.
        guid: u64,
    },
    /// `CMSG_TAXIQUERYAVAILABLENODES` — first contact with a flight master. See
    /// [`server::taxi`].
    TaxiQueryAvailableNodes {
        /// The flight master's guid.
        guid: u64,
    },
    /// `CMSG_ACTIVATETAXI` — a fixed two-node hop. See [`server::taxi`].
    ActivateTaxi(server::taxi::ActivateTaxi),
    /// `CMSG_ACTIVATETAXIEXPRESS` — a multi-node chain. See [`server::taxi`].
    ActivateTaxiExpress(server::taxi::ActivateTaxiExpress),
    /// `CMSG_RESURRECT_RESPONSE` — a dead player accepts or declines a rez offer. See
    /// [`server::death`].
    ResurrectResponse(server::death::ResurrectResponse),
    /// `CMSG_RECLAIM_CORPSE` — a ghost reclaims their corpse. See [`server::death`].
    ReclaimCorpse {
        /// The guid the reference reads and never uses.
        guid: u64,
    },
    /// `MSG_CORPSE_QUERY` (client half) — an empty request; answered with
    /// [`server::death::corpse_query_result`].
    CorpseQuery,
    /// `CMSG_SPIRIT_HEALER_ACTIVATE` — a ghost asks a spirit healer for resurrection. See
    /// [`server::death`].
    SpiritHealerActivate {
        /// The spirit healer's guid.
        guid: u64,
    },
    /// `MSG_SAVE_GUILD_EMBLEM` — buys a tabard from the vendor. See [`server::gossip`].
    SaveGuildEmblem(server::gossip::SaveGuildEmblem),
    /// `MSG_TABARDVENDOR_ACTIVATE` — asked the NPC to open the tabard designer directly.
    TabardVendorActivate {
        /// The tabard designer's guid.
        guid: u64,
    },
    /// `MSG_TALENT_WIPE_CONFIRM` — confirmed a talent reset at a trainer.
    TalentWipeConfirm {
        /// The trainer's guid.
        guid: u64,
    },
    /// `MSG_LIST_STABLED_PETS` — a hunter opened a stable master's list. See
    /// [`server::pet_stable`].
    ListStabledPets {
        /// The stable master's guid.
        npc: u64,
    },
    /// `CMSG_STABLE_PET` — stables the active pet. See [`server::pet_stable`].
    StablePet {
        /// The stable master's guid.
        npc: u64,
    },
    /// `CMSG_UNSTABLE_PET` — withdraws a stabled pet. See [`server::pet_stable`].
    UnstablePet {
        /// The stable master's guid.
        npc: u64,
        /// The stabled pet's persistent number.
        pet_number: u32,
    },
    /// `CMSG_BUY_STABLE_SLOT` — buys the next stable slot. See [`server::pet_stable`].
    BuyStableSlot {
        /// The stable master's guid.
        npc: u64,
    },
    /// `CMSG_TEXT_EMOTE` — a `/`-emote the player typed. See [`server::emote`].
    TextEmote(server::emote::TextEmoteRequest),
    /// `CMSG_LOOT_ROLL` — Need / Greed / Pass on a group-loot roll. See [`server::loot`].
    LootRoll(server::loot::LootRollVote),
    /// `CMSG_SEND_MAIL` — a compose attempt from a mailbox. See [`server::mail`].
    SendMail(server::mail::SendMail),
    /// `CMSG_GET_MAIL_LIST` — asks a mailbox for its contents. See [`server::mail`].
    GetMailList {
        /// The mailbox's guid.
        mailbox: u64,
    },
    /// `CMSG_ITEM_TEXT_QUERY` — asks for a mail's body text. See [`server::mail`].
    ItemTextQuery(server::mail::ItemTextQuery),
    /// `CMSG_MAIL_TAKE_MONEY` — takes the attached money off a mail. See [`server::mail`].
    MailTakeMoney(server::mail::MailAction),
    /// `CMSG_MAIL_TAKE_ITEM` — takes the attached item off a mail. See [`server::mail`].
    MailTakeItem(server::mail::MailAction),
    /// `CMSG_MAIL_MARK_AS_READ` — flips a mail's READ bit. See [`server::mail`].
    MailMarkAsRead(server::mail::MailAction),
    /// `CMSG_MAIL_RETURN_TO_SENDER` — sends a mail back where it came from. See [`server::mail`].
    MailReturnToSender(server::mail::MailAction),
    /// `CMSG_MAIL_DELETE` — deletes a mail outright. See [`server::mail`].
    MailDelete(server::mail::MailAction),
    /// `CMSG_MAIL_CREATE_TEXT_ITEM` — turns a mail's body into a permanent readable item. See
    /// [`server::mail`].
    MailCreateTextItem(server::mail::MailAction),
    /// `MSG_QUERY_NEXT_MAIL_TIME` (client half) — an empty request; answered with
    /// [`server::mail::query_next_mail_time`].
    QueryNextMailTime,
    /// `CMSG_LOGOUT_REQUEST` — empty body. See [`server::session`].
    LogoutRequest,
    /// `CMSG_LOGOUT_CANCEL` — empty body. See [`server::session`].
    LogoutCancel,
    /// `CMSG_PAGE_TEXT_QUERY`. The typed crate asserts a 4-byte body; the client sends 12 when the
    /// page came from an item or gameobject, and the reference reads the `u32` and ignores the
    /// tail.
    PageTextQuery {
        /// The `pageID` the client asked for.
        page_id: u32,
    },
    /// `CMSG_CANCEL_CHANNELLING`. The `u32` spell id is read and DISCARDED — the reference's own
    /// comment is "spellid, not used" — so it is not carried here. Only the interrupt matters.
    CancelChannelling,
    /// `CMSG_CANCEL_AUTO_REPEAT_SPELL` — empty body. Interrupts `CURRENT_AUTOREPEAT_SPELL` and
    /// answers NOTHING: the reference's own comment says sending `SMSG_CANCEL_AUTO_REPEAT` back
    /// makes the client send this opcode again, forever.
    /// upstream: classic/src/game/Spells/SpellHandler.cpp (:524-529).
    CancelAutoRepeatSpell,
    /// `CMSG_CANCEL_GROWTH_AURA` — empty body.
    /// upstream: classic/src/game/Spells/SpellHandler.cpp (:519).
    CancelGrowthAura,
    /// `CMSG_SELF_RES` — empty body. Accept on the Soulstone / Reincarnation release popup; the
    /// spell to cast is the `PLAYER_SELF_RES_SPELL` the server armed at death.
    /// upstream: classic/src/game/Spells/SpellHandler.cpp (:543).
    SelfRes,
    /// `CMSG_TUTORIAL_CLEAR` — empty body. Every tutorial flag word becomes `0xFFFFFFFF`.
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:1107-1111).
    TutorialClear,
    /// `CMSG_TUTORIAL_RESET` — empty body. Every tutorial flag word becomes `0`.
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:1113-1117).
    TutorialReset,
    /// `CMSG_TOGGLE_HELM` — empty body. The reference TOGGLES `PLAYER_FLAGS_HIDE_HELM` rather
    /// than being told a new value, so this is not idempotent.
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:1137-1141).
    ToggleHelm,
    /// `CMSG_TOGGLE_CLOAK` — empty body, and a toggle; see [`Self::ToggleHelm`].
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:1143-1147).
    ToggleCloak,
    /// `CMSG_NEXT_CINEMATIC_CAMERA` — empty body. Sent when the cinematic actually BEGAN, despite
    /// the name; the reference calls `StartCinematic`.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:889-894).
    NextCinematicCamera,
    /// `CMSG_COMPLETE_CINEMATIC` — empty body. The cinematic ended or was skipped.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:882-887).
    CompleteCinematic,
    /// `CMSG_PLAYED_TIME` — empty body, the `/played` command. Answered with
    /// [`server::session::played_time`].
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:912-918).
    PlayedTime,
    /// `CMSG_RESET_INSTANCES` — empty body. Resets the group's instances if the sender leads it,
    /// and only its own otherwise.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:1108-1119).
    ResetInstances,
    /// `CMSG_REQUEST_PET_INFO` — empty body. Re-sends the pet's action bar, or the charm's.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:1121-1127).
    RequestPetInfo,
    /// `CMSG_REQUEST_RAID_INFO` — empty body. The character screen's saved-instance list; the
    /// client asks every time that screen opens.
    /// upstream: classic/src/game/Groups/GroupHandler.cpp (:895-899).
    RequestRaidInfo,
    /// `CMSG_MOUNTSPECIAL_ANIM` — empty body. Broadcasts `SMSG_MOUNTSPECIAL_ANIM` to everyone
    /// nearby INCLUDING the sender (`SendMessageToSet(data, false)` — the `false` is
    /// `self` == send-to-self, not skip-self).
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp (:518-526).
    MountSpecialAnim,
    /// `MSG_MOVE_WORLDPORT_ACK` — empty body. The client finished a far teleport's loading
    /// screen. An ack the server was not expecting is IGNORED, not an error.
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp (:35-48).
    MoveWorldportAck,
    /// `CMSG_MEETINGSTONE_LEAVE` — empty body.
    /// upstream: classic/src/game/LFG/LFGHandler.cpp (:86-99).
    MeetingStoneLeave,
    /// `CMSG_MEETINGSTONE_INFO` — empty body.
    /// upstream: classic/src/game/LFG/LFGHandler.cpp (:112-125).
    MeetingStoneInfo,
    /// `CMSG_AREATRIGGER` — the player walked into an area trigger.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:660-667).
    AreaTrigger {
        /// The trigger's id. Validated server-side against `AreaTrigger.dbc` and the player's
        /// distance from it; the client's word is only a hint.
        trigger_id: u32,
    },
    /// `CMSG_TUTORIAL_FLAG` — dismiss one tutorial.
    ///
    /// The `u32` is a BIT INDEX, not a mask: the reference computes `iFlag / 32` and `iFlag % 32`
    /// and returns without touching anything when the word index reaches 8. Carried raw so that
    /// out-of-range handling stays where the reference put it.
    ///
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:1087-1099).
    TutorialFlag {
        /// The bit index the client is setting.
        flag: u32,
    },
    /// `CMSG_STANDSTATECHANGE` — sit, stand, sleep or kneel.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:394-407).
    StandStateChange {
        /// A `UNIT_STAND_STATE_*` value. An open field: the reference switches on four known
        /// values and RETURNS on anything else, which a closed enum cannot express.
        animation_state: u32,
    },
    /// `CMSG_EMOTE` — the client's own hardcoded wave/none animation.
    ///
    /// A different opcode from `CMSG_TEXT_EMOTE` (`0x104`), and the only emote path that fires
    /// `AURA_INTERRUPT_FLAG_ANIM_CANCELS`.
    ///
    /// upstream: classic/src/game/Chat/ChatHandler.cpp (:701-713).
    Emote {
        /// The emote id. The reference accepts only `EMOTE_ONESHOT_NONE`/`_WAVE` and drops the
        /// rest, so the field is open on the wire and narrowed by the handler.
        emote: u32,
    },
    /// `CMSG_INSPECT` — inspect another player's gear. FULL guid, not packed.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:920-931).
    Inspect {
        /// The player being inspected.
        target: u64,
    },
    /// `CMSG_CANCEL_CAST` — stop the named cast.
    ///
    /// The interrupt is SCOPED to this id: `InterruptNonMeleeSpells(false, spellId)` tears down
    /// the generic cast, the auto-repeat shot and the channel only where the running spell
    /// matches, so a stale cancel naming an already-replaced spell stops nothing.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp (:394-398).
    CancelCast {
        /// The spell the client believes is casting.
        spell: u32,
    },
    /// `CMSG_SET_SELECTION` — the player clicked a unit. FULL guid; `0` clears the selection.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:374-386).
    SetSelection {
        /// The newly selected unit, or `0`.
        target: u64,
    },
    /// `CMSG_SETSHEATHED` — weapon drawn or put away.
    /// upstream: classic/src/game/Combat/CombatHandler.cpp (:64-75).
    SetSheathed {
        /// A `SheathState`. Read as a plain `u32`: the reference range-checks it against
        /// `MAX_SHEATH_STATE` and logs an error, rather than refusing the frame.
        sheathed: u32,
    },
    /// `CMSG_ZONEUPDATE` — the client believes it entered a new zone.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:341-348).
    ZoneUpdate {
        /// The zone the client reports. The reference stores it as a DELAYED update rather than
        /// trusting it immediately.
        zone: u32,
    },
    /// `CMSG_UNLEARN_SKILL` — abandon a profession.
    /// upstream: classic/src/game/Entities/SkillHandler.cpp (:69-81).
    UnlearnSkill {
        /// The skill id. A `u32` on the wire, narrowed to `uint16` by the handler's own casts.
        skill: u32,
    },
    /// `CMSG_REQUEST_ACCOUNT_DATA` — send one stored blob back.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:808-820).
    RequestAccountData {
        /// The `AccountDataType`. Open: the reference compares it against
        /// `NUM_ACCOUNT_DATA_TYPES` and returns, rather than failing to parse.
        data_type: u32,
    },
    /// `CMSG_CHAT_IGNORED` — a whisper was refused.
    ///
    /// The guid in the body is the WHISPERER — the session that receives the notice — and the
    /// notice names this session's player, the one doing the ignoring.
    ///
    /// upstream: classic/src/game/Chat/ChatHandler.cpp (:801-813).
    ChatIgnored {
        /// The whisperer's FULL guid.
        whisperer: u64,
    },
    /// `CMSG_LEARN_TALENT` — spend a talent point.
    /// upstream: classic/src/game/Entities/SkillHandler.cpp (:26-31).
    LearnTalent {
        /// The talent's `Talent.dbc` id.
        talent: u32,
        /// Which rank the client is asking for.
        requested_rank: u32,
    },
    /// `CMSG_FAR_SIGHT` — bind or release the far-sight camera.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:1083-1095).
    FarSight {
        /// The operation byte. `0` releases, `1` binds; the reference switches on it and ignores
        /// anything else, so it is carried raw.
        operation: u8,
    },
    /// `CMSG_MEETINGSTONE_JOIN` — queue at a meeting stone. FULL guid of the stone.
    /// upstream: classic/src/game/LFG/LFGHandler.cpp (:34-46).
    MeetingStoneJoin {
        /// The stone gameobject.
        stone: u64,
    },
    /// `CMSG_SET_ACTIONBAR_TOGGLES` — which extra action bars are shown.
    ///
    /// `STATUS_AUTHED`, not `STATUS_LOGGEDIN`: the reference's handler explicitly copes with
    /// arriving before a player exists.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:896-907).
    SetActionBarToggles {
        /// The mask byte.
        action_bar: u8,
    },
    /// `MSG_INSPECT_HONOR_STATS` (client half) — the honor pane of another player's inspect.
    /// FULL guid.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:942-953).
    InspectHonorStats {
        /// The player being inspected.
        target: u64,
    },
    /// `CMSG_MESSAGECHAT` — one line of chat. The tail after the type and language words is
    /// chosen by the TYPE: a whisper carries a recipient name first, a channel line a channel
    /// name, everything else the message alone. See [`server::chat`].
    ///
    /// Boxed: the request owns three `String`s, which would make this the largest variant by a
    /// wide margin and grow every `ClientPacket` on the stack.
    MessageChat(Box<server::chat::ChatRequest>),
    /// `CMSG_PLAYER_LOGOUT` — empty body, and the reference's whole handler is a `DEBUG_LOG`.
    /// The logout is driven by `CMSG_LOGOUT_REQUEST`; this is only a notice.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:303-306).
    PlayerLogout,
    /// `CMSG_REPOP_REQUEST` — release the corpse.
    ///
    /// EMPTY as far as the reference reads it: its `read_skip<uint8>()` is commented out with the
    /// note `client crash`. The client may still put a byte on the wire; nothing reads it.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:45-52).
    RepopRequest,
    /// `CMSG_SET_ACTIVE_MOVER` — the client's half of the mover handshake. FULL guid.
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp (:477-486).
    SetActiveMover {
        /// The unit the client believes it is driving.
        mover: u64,
    },
    /// `CMSG_SUMMON_RESPONSE` — accepted a summon. FULL guid of the summoner.
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp (:675-683).
    SummonResponse {
        /// The player who offered the summon.
        summoner: u64,
    },
    /// `MSG_MOVE_TELEPORT_ACK` (client half) — the client finished a same-map teleport.
    ///
    /// All three fields are parsed and none is acted on, exactly as upstream logs them and moves
    /// on. Parsing rather than skipping is what makes the frame validate as the shape it claims.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp (:262-273).
    MoveTeleportAck {
        /// The unit that teleported.
        mover: u64,
        /// The client's move counter for the order it is acknowledging.
        counter: u32,
        /// The client's clock, in milliseconds.
        time: u32,
    },
    /// `CMSG_READ_ITEM` — open a readable item.
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:423-431).
    ReadItem {
        /// The container the item sits in.
        bag: u8,
        /// The slot within that container.
        slot: u8,
    },
    /// `CMSG_WRAP_ITEM` — wrap an item in gift paper. Four bytes, PAPER first.
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:1063-1075).
    WrapItem {
        /// The gift paper's container.
        gift_bag: u8,
        /// The gift paper's slot.
        gift_slot: u8,
        /// The wrapped item's container.
        item_bag: u8,
        /// The wrapped item's slot.
        item_slot: u8,
    },
    /// `CMSG_AUTOEQUIP_ITEM_SLOT` — drag an item onto a named equipment slot.
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:92-103).
    AutoEquipItemSlot {
        /// The item being equipped.
        item: u64,
        /// The equipment slot it was dropped on. Range-checked server-side: the reference calls
        /// this "cheating attempt, client should never send opcode in that case".
        destination_slot: u8,
    },
    /// `CMSG_SET_ACTION_BUTTON` — an action-bar button was set or cleared.
    ///
    /// The second field is ONE packed `u32`; see the module-level note on this variant's
    /// `packed_data`.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:844-856).
    SetActionButton {
        /// Which button, 0-based.
        button: u8,
        /// Action in the low 24 bits, type in the high 8 — `ACTION_BUTTON_ACTION(X)` is
        /// `X & 0x00FFFFFF` and `ACTION_BUTTON_TYPE(X)` is `(X & 0xFF000000) >> 24`.
        /// A `packed_data` of `0` is the CLEAR case, which the reference tests before splitting.
        /// upstream: classic/src/game/Entities/Player.h:157-158.
        packed_data: u32,
    },
    /// `CMSG_STABLE_SWAP_PET` — swap the active pet for a stabled one.
    /// upstream: classic/src/game/Entities/NPCHandler.cpp (:877-883).
    StableSwapPet {
        /// The stable master. Validated by `CheckStableMaster` before anything happens.
        stable_master: u64,
        /// The stabled pet's `pet_number`.
        pet_number: u32,
    },
    /// `CMSG_MOVE_TIME_SKIPPED` — the client's clock jumped.
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp (:778-786).
    MoveTimeSkipped {
        /// The mover the report is about. A plain eight-byte guid, NOT packed.
        mover: u64,
        /// How many milliseconds the client skipped.
        skipped_ms: u32,
    },
    /// `CMSG_ITEM_QUERY_SINGLE` — the client wants an item template it has not cached.
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:284-289).
    ItemQuerySingle {
        /// The item entry.
        entry: u32,
    },
    /// `CMSG_ITEM_NAME_QUERY` — the name lookup for an uncached item (mail, auction house).
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:1038-1042).
    ItemNameQuery {
        /// The item entry.
        entry: u32,
    },
    /// `CMSG_CREATURE_QUERY` — the client wants a creature template it has not cached.
    /// upstream: classic/src/game/Entities/QueryHandler.cpp (:143-149).
    CreatureQuery {
        /// The creature entry.
        entry: u32,
        /// The instance the client asked from. The reference reads it and its own comment says
        /// it is useless: "when adding quest, guid is sent as 0 so its useless anyway".
        object: u64,
    },
    /// `CMSG_WHOIS` — the admin-only account lookup. One C-string.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:1028-1032).
    Whois {
        /// The character name asked about.
        character: String,
    },
    /// `CMSG_PING` — the keep-alive. Answered with `SMSG_PONG` carrying the same sequence id.
    ///
    /// Read by `WorldSocket` itself rather than by a session handler, which is why it is the one
    /// opcode served in BOTH the character-select and in-world loops.
    ///
    /// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandlePing` (:577-584).
    Ping {
        /// The sequence id to echo back.
        sequence_id: u32,
        /// The client's own latency estimate, in milliseconds. Logged upstream, nothing more.
        latency: u32,
    },
    /// `CMSG_CHAR_ENUM` — the character list request. EMPTY body.
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:316).
    CharEnum,
    /// `CMSG_CHAR_CREATE` — see [`CharCreateRequest`] for why none of its bytes is an enum.
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:332-345).
    CharCreate(Box<CharCreateRequest>),
    /// `CMSG_CHAR_DELETE` — FULL guid.
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:528-531).
    CharDelete {
        /// The character to delete.
        character: u64,
    },
    /// `CMSG_CHAR_RENAME` — FULL guid, then the new name.
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:1149-1155).
    CharRename {
        /// The character to rename.
        character: u64,
        /// The requested name, unnormalized.
        new_name: String,
    },
    /// `CMSG_PLAYER_LOGIN` — FULL guid of the character entering the world.
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:580-583).
    PlayerLogin {
        /// The character logging in.
        character: u64,
    },
    /// `CMSG_BUG` — the in-client bug/suggestion form.
    ///
    /// Two length-prefixed C-strings, CONTENT first and type second — the opposite of the order
    /// the two fields are usually named in. Each length is read and then the string is read as a
    /// C-string independently (`ByteBuffer`'s `>> std::string` runs to the NUL), so the counts do
    /// not drive the parse and a wrong one desynchronises nothing.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleBugOpcode`
    /// (:581-593).
    Bug {
        /// `0` is a bug report, anything else a suggestion — the reference only tests it against
        /// zero, so it is carried as the word it is.
        suggestion: u32,
        /// What the player typed.
        content: String,
        /// The category string the client puts after it.
        bug_type: String,
    },
    /// `CMSG_PET_CAST_SPELL` — the pet's action bar.
    /// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetCastSpellOpcode`
    /// (:755-762).
    PetCastSpell {
        /// The pet or charmed unit. FULL guid; validated against `GetPetGuid()`/`HasCharm`.
        pet: u64,
        /// The spell id, unvalidated — the reference looks it up after the read.
        spell_id: u32,
        /// The targets the client bound. Boxed for the same reason [`Self::CastSpell`]'s are.
        targets: Box<server::spell_targets::SpellCastTargets>,
    },
    /// `CMSG_WORLD_TELEPORT` — the client console's `worldport` command.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp (:990-1010).
    WorldTeleport {
        /// The map to land on.
        map: u32,
        /// Destination x.
        x: f32,
        /// Destination y.
        y: f32,
        /// Destination z.
        z: f32,
        /// Destination facing, in radians.
        orientation: f32,
    },
    /// `CMSG_SET_TARGET_OBSOLETE` — the player's TARGET field, which is not the selection.
    SetTarget {
        /// The targeted unit's guid, or zero for "no target".
        guid: u64,
    },
    /// Read and dropped, which IS the reference behaviour — its handler for this opcode is a lone
    /// `DEBUG_LOG` that reads nothing, changes no state and sends no reply. Carried as a variant
    /// rather than silently swallowed so the dispatch can log it under a name.
    Ignored {
        /// The opcode that was consumed.
        opcode: ClientOpcode,
    },
    /// An opcode this crate does not model. The frame was read off the socket whole — so the
    /// stream stays aligned — and its body discarded; the caller logs the number.
    ///
    /// This replaced the arm that rebuilt an unencrypted frame and handed it to
    /// `wow_world_messages`. Nothing reached that arm once the inbound half of the ledger was
    /// entirely `wire`, and keeping it was not neutral: an unknown or malformed body would still
    /// be fed to a parser whose closed enums reject (or panic on) values the reference reads
    /// leniently.
    Unhandled {
        /// The opcode off the frame header.
        opcode: u32,
    },
}

/// A movement opcode's parsed message plus the exact bytes it arrived as.
#[derive(Debug)]
pub struct MovementPacket {
    /// The opcode the packet arrived as. A relay sends the same number back out (`MSG_` travels
    /// both ways); the three flag-change ACKs relay a DIFFERENT one, which is the caller's to map.
    pub opcode: u32,
    /// The movement state the client reported.
    pub info: MovementInfo,
    /// The body's `MovementInfo` bytes in the reference layout, for verbatim relay.
    pub movement_bytes: Vec<u8>,
    /// The `f32` a `*_SPEED_CHANGE_ACK` carries after the movement block; `None` for every other
    /// movement opcode. upstream: `WorldSession::HandleForceSpeedChangeAckOpcodes`.
    pub new_speed: Option<f32>,
    /// The mover `CMSG_MOVE_NOT_ACTIVE_MOVER` is handing back; `None` for every other opcode.
    /// upstream: `WorldSession::HandleMoveNotActiveMoverOpcode`.
    pub old_mover: Option<u64>,
    /// The guid a `CMSG_FORCE_MOVE_ROOT_ACK` / `CMSG_FORCE_MOVE_UNROOT_ACK` names, which must be the
    /// session's mover; `None` for every other opcode.
    /// upstream: `WorldSession::HandleMoveRootAck` (`if (mover->GetObjectGuid() != guid) return;`).
    pub acked_mover: Option<u64>,
}

impl MovementPacket {
    /// Replaces the client's time with the session-synchronised server time — in the parsed
    /// [`MovementInfo`] and in the 4-byte time word of the relayed bytes (offset 4, right after
    /// `moveFlags`) alike — so what is stored and what observers are sent is the reference's
    /// `stime`. upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoverRelocation` (:717-719) → `WorldSession::SynchronizeMovement`.
    pub fn synchronize_time(&mut self, sync: &mut ClientTimeSync, server_ms: u32) {
        let stime = sync.synchronize(self.info.timestamp, server_ms);
        self.info.timestamp = stime;
        if let Some(slot) = self.movement_bytes.get_mut(4..8) {
            slot.copy_from_slice(&stime.to_le_bytes());
        }
    }

    /// A movement packet carrying only the shared fields — the shape all but three opcodes take.
    fn plain(opcode: u32, info: MovementInfo, movement_bytes: Vec<u8>) -> Self {
        Self {
            opcode,
            info,
            movement_bytes,
            new_speed: None,
            old_mover: None,
            acked_mover: None,
        }
    }
}

impl ClientPacket {
    /// The verbatim `MovementInfo` bytes, for the relay path.
    #[must_use]
    pub fn movement_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Movement(movement) => Some(&movement.movement_bytes),
            _ => None,
        }
    }
}

/// `ClientPacket` rides the per-session read loop once per inbound frame, so its size is a real
/// cost. The struct of `Option`s it replaced was 176 bytes; hold the win, and catch a variant
/// that grows by accident (or a `Box` someone removes from a genuinely large payload).
const _: () = assert!(size_of::<ClientPacket>() <= 96);

/// Why an inbound frame could not be turned into a [`ClientPacket`].
///
/// The two shapes are the ones a session loop has to tell apart: the socket failed (which for
/// `UnexpectedEof`/`ConnectionReset`/`BrokenPipe` is a client hanging up, not an error), or the
/// frame arrived intact but its body does not match the layout its opcode promises. A parse
/// failure leaves the stream aligned — the whole frame is read before anything is decoded — so the
/// session can log it and read the next one, which is what `Network.KickOnBadPacket` off means.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The socket read failed.
    #[error("reading a client frame: {0}")]
    Io(#[from] std::io::Error),
    /// The body does not match the layout its opcode promises.
    #[error("opcode {opcode:#06X} ({body_size} body bytes) does not match its layout: {source}")]
    Parse {
        /// The opcode off the frame header.
        opcode: u32,
        /// How many body bytes arrived, after the 4-byte opcode.
        body_size: usize,
        /// What ran out (or would not decode).
        source: std::io::Error,
    },
}

fn parse_error(opcode: u32, body_size: usize, source: std::io::Error) -> ReadError {
    ReadError::Parse {
        opcode,
        body_size,
        source,
    }
}

/// The [`MovementPacket`] for a `MovementInfo`-bearing ACK, or `None` for any other opcode.
///
/// The whole family shares a prefix — `guid`, a movement counter, then the `MovementInfo` — and
/// differs only in what follows: a `f32` new speed for the speed changes, a `u32 isApplied` for
/// the three flag changes, nothing for root/unroot/knock-back. `CMSG_MOVE_NOT_ACTIVE_MOVER` is the
/// odd one out: a bare guid then the info, no counter.
///
/// The guid, the counter and `isApplied` are read to advance the cursor and dropped. So does the
/// reference: it hands them to `m_anticheat->OrderAck`, which is a no-op in the stock build's
/// `NullSessionAnticheat`, and never looks at them again.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::HandleForceSpeedChangeAckOpcodes` / `HandleMoveRootAck` /
/// `HandleMoveKnockBackAck` / `HandleMoveFlagChangeOpcode` / `HandleMoveNotActiveMoverOpcode`
fn read_movement_ack(opcode: u32, body: &[u8]) -> std::io::Result<Option<MovementPacket>> {
    /// The shared `guid + counter + MovementInfo` prefix, capturing the exact `MovementInfo` bytes
    /// for verbatim relay.
    fn prefix(body: &[u8], skip_counter: bool) -> std::io::Result<(MovementInfo, Vec<u8>, usize)> {
        let mut cursor = body;
        let _guid = read_u64(&mut cursor)?;
        if skip_counter {
            let _counter = read_u32(&mut cursor)?;
        }
        let movement_start = body.len() - cursor.len();
        let info = read_movement_info(&mut cursor)?;
        let consumed = body.len() - cursor.len();
        let movement_bytes = body
            .get(movement_start..consumed)
            .unwrap_or_default()
            .to_vec();
        Ok((info, movement_bytes, consumed))
    }

    let speed_ack = |body: &[u8]| -> std::io::Result<MovementPacket> {
        let (info, movement_bytes, consumed) = prefix(body, true)?;
        let mut tail = body.get(consumed..).unwrap_or_default();
        Ok(MovementPacket {
            new_speed: Some(read_f32(&mut tail)?),
            ..MovementPacket::plain(opcode, info, movement_bytes)
        })
    };

    let parsed = match opcode {
        FORCE_RUN_SPEED_CHANGE_ACK
        | FORCE_RUN_BACK_SPEED_CHANGE_ACK
        | FORCE_SWIM_SPEED_CHANGE_ACK
        | FORCE_WALK_SPEED_CHANGE_ACK
        | FORCE_SWIM_BACK_SPEED_CHANGE_ACK
        | FORCE_TURN_RATE_CHANGE_ACK => Some(speed_ack(body)?),
        // Root / unroot: the prefix and nothing after it, the leading guid kept — the handler
        // refuses an ACK that names any unit but the mover. upstream: `HandleMoveRootAck`.
        FORCE_MOVE_ROOT_ACK | FORCE_MOVE_UNROOT_ACK => {
            let acked_mover = read_u64(&mut body.get(..8).unwrap_or_default())?;
            let (info, movement_bytes, _) = prefix(body, true)?;
            Some(MovementPacket {
                acked_mover: Some(acked_mover),
                ..MovementPacket::plain(opcode, info, movement_bytes)
            })
        }
        // Knock-back: the prefix and nothing after it. The three flag-change ACKs carry a trailing
        // `u32 isApplied` the reference never inspects again, so they read the same way — the tail
        // is simply left unread.
        MOVE_KNOCK_BACK_ACK | MOVE_HOVER_ACK | MOVE_FEATHER_FALL_ACK | MOVE_WATER_WALK_ACK => {
            let (info, movement_bytes, _) = prefix(body, true)?;
            Some(MovementPacket::plain(opcode, info, movement_bytes))
        }
        MOVE_NOT_ACTIVE_MOVER => {
            // `recv_data >> old_mover_guid; recv_data >> mi;` — a plain guid, then the info; no
            // counter and no trailing field. upstream: `HandleMoveNotActiveMoverOpcode`.
            let old_mover = read_u64(&mut body.get(..8).unwrap_or_default())?;
            let (info, movement_bytes, _) = prefix(body, false)?;
            Some(MovementPacket {
                old_mover: Some(old_mover),
                ..MovementPacket::plain(opcode, info, movement_bytes)
            })
        }
        _ => None,
    };
    Ok(parsed)
}

/// Parses the four opcodes whose trailing flag byte the dependency decodes with `read_bool_u8`, a
/// function that `panic!`s on any value outside `{0, 1}` — the reference reads a plain `uint8` and
/// tests it with `!= 0`, so a byte it accepts unwinds the connection's task instead of parsing.
/// `CMSG_TOGGLE_PVP` additionally uses the *body size* as the discriminant (exactly one byte sets
/// the state, anything else toggles), where the typed model rejects `body_size > 1`. Returns
/// `Ok(None)` for any other opcode. The typed structs are rebuilt so the dispatch downstream is
/// unchanged — only the decode moves here. upstream: `WorldSession::HandleTogglePvP` /
/// `HandleGroupAssistantLeaderOpcode` / `HandleBattlemasterJoinOpcode` /
/// `HandlePetSpellAutocastOpcode`.
fn read_bool_flag_message(opcode: u32, body: &[u8]) -> std::io::Result<Option<ClientPacket>> {
    let parsed = match opcode {
        TOGGLE_PVP => {
            // upstream: `recv_data.size() == 1` is the explicit-status form; every other size,
            // including the stock client's empty body, is the toggle.
            ClientPacket::TogglePvp {
                enable: match body {
                    [status] => Some(*status != 0),
                    _ => None,
                },
            }
        }
        PET_SPELL_AUTOCAST => {
            let mut cursor = body;
            ClientPacket::PetSpellAutocast {
                pet: read_u64(&mut cursor)?,
                spell: read_u32(&mut cursor)?,
                // The reference's own test: `uint8` then `!= 0`.
                enable: read_u8(&mut cursor)? != 0,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(parsed))
}

/// Reads one client message: the frame (header decryption, opcode, body) is always ours;
/// migrated opcodes parse here with reference-verified layouts, the rest fall back to the
/// dependency's public unencrypted parser on the already-read body.
///
/// # Errors
/// Returns [`ReadError::Io`] on connection errors and [`ReadError::Parse`] when a body does not
/// match its opcode's layout.
#[expect(
    clippy::too_many_lines,
    reason = "one arm per migrated opcode family, each returning its own ClientPacket variant"
)]
pub async fn read_client_message<R: AsyncReadExt + Unpin + Send>(
    r: &mut R,
    decrypter: &mut DecrypterHalf,
) -> Result<ClientPacket, ReadError> {
    let mut header = [0_u8; 6];
    r.read_exact(&mut header).await?;
    let header = decrypter.decrypt_client_header(header);
    let body_size = usize::from(header.size.saturating_sub(4));
    let mut body = vec![0_u8; body_size];
    r.read_exact(&mut body).await?;
    let opcode = header.opcode;

    if is_movement_opcode(opcode) {
        let mut cursor = body.as_slice();
        let info =
            read_movement_info(&mut cursor).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::Movement(Box::new(MovementPacket::plain(
            opcode, info, body,
        ))));
    }
    if opcode == SET_FACTION_ATWAR
        || opcode == SET_FACTION_INACTIVE
        || opcode == SET_WATCHED_FACTION
    {
        let faction_toggle =
            read_faction_toggle(opcode, &body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::FactionToggle(faction_toggle));
    }
    if opcode == UPDATE_ACCOUNT_DATA {
        let update =
            read_account_data_update(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AccountDataUpdate(update));
    }
    if opcode == AUCTION_LIST_ITEMS {
        let search =
            read_auction_list_search(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AuctionListItems(search));
    }
    // MSG_QUEST_PUSH_RESULT: the sharee's verdict on a pushed quest. The reference reads the
    // message as a plain uint8 and writes it straight back out to the divider, where the
    // dependency's `QuestPartyMessage` enum only models 0..=8 and drops the frame for any other
    // byte. upstream: HandleQuestPushResult.
    if opcode == u32::from(MSG_QUEST_PUSH_RESULT) {
        let result = server::quest_log::read_quest_push_result(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestPushResult(result));
    }
    // Gameobject use and its template query.
    // upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleGameObjectUseOpcode`
    // / classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandleGameObjectQueryOpcode`.
    if opcode == u32::from(CMSG_GAMEOBJ_USE) {
        let object = server::gameobject::read_gameobject_use(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GameObjectUse { object });
    }
    if opcode == u32::from(CMSG_GAMEOBJECT_QUERY) {
        let (entry, object) = server::gameobject::read_gameobject_query(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GameObjectQuery { entry, object });
    }
    // The quest log and quest sharing. `CMSG_QUESTGIVER_CANCEL` and
    // `CMSG_QUESTGIVER_QUEST_AUTOLAUNCH` read nothing at all upstream.
    // upstream: classic/src/game/Quests/QuestHandler.cpp.
    if opcode == u32::from(CMSG_QUEST_QUERY) {
        let quest_id = server::quest_log::read_quest_id(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestQuery { quest_id });
    }
    if opcode == u32::from(CMSG_QUEST_CONFIRM_ACCEPT) {
        let quest_id = server::quest_log::read_quest_id(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestConfirmAccept { quest_id });
    }
    if opcode == u32::from(CMSG_PUSHQUESTTOPARTY) {
        let quest_id = server::quest_log::read_quest_id(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PushQuestToParty { quest_id });
    }
    if opcode == u32::from(CMSG_QUESTLOG_SWAP_QUEST) {
        let (first, second) = server::quest_log::read_questlog_swap(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestLogSwapQuest { first, second });
    }
    if opcode == u32::from(CMSG_QUESTLOG_REMOVE_QUEST) {
        let slot = server::quest_log::read_questlog_remove(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestLogRemoveQuest { slot });
    }
    if opcode == u32::from(CMSG_QUESTGIVER_CANCEL) {
        return Ok(ClientPacket::QuestGiverCancel);
    }
    // `CMSG_QUESTGIVER_QUEST_AUTOLAUNCH`'s whole reference handler is a `DEBUG_LOG` — no body
    // read, no state changed, no reply — so consuming the frame here IS that behaviour.
    // upstream: `WorldSession::HandleQuestgiverQuestAutoLaunch` (:518-521).
    if opcode == u32::from(CMSG_QUESTGIVER_QUEST_AUTOLAUNCH) {
        return Ok(ClientPacket::Ignored {
            opcode: CMSG_QUESTGIVER_QUEST_AUTOLAUNCH,
        });
    }
    // CMSG_PAGE_TEXT_QUERY: the page-text lookup. The 12-byte form the client sends when reading an
    // item fails the typed crate's `body_size == 4` assertion, so it is parsed here — see
    // [`PAGE_TEXT_QUERY`]. The dispatch arm downstream takes the typed message unchanged.
    // upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandlePageTextQueryOpcode`
    // CMSG_CANCEL_CHANNELLING: the spell id is read and thrown away upstream, so nothing is
    // carried out of the body. A short body is still an error - the reference reads four bytes.
    // upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCancelChanneling`
    if opcode == u32::from(CMSG_CANCEL_CHANNELLING) {
        if body_size < 4 {
            return Err(parse_error(
                opcode,
                body_size,
                std::io::Error::from(std::io::ErrorKind::UnexpectedEof),
            ));
        }
        return Ok(ClientPacket::CancelChannelling);
    }
    // CMSG_SET_TARGET_OBSOLETE: a full eight-byte guid, read with `recv_data >> guid`.
    // upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleSetTargetOpcode`
    if opcode == u32::from(CMSG_SET_TARGET_OBSOLETE) {
        let raw: [u8; 8] = body
            .get(0..8)
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| {
                parse_error(
                    opcode,
                    body_size,
                    std::io::Error::from(std::io::ErrorKind::UnexpectedEof),
                )
            })?;
        return Ok(ClientPacket::SetTarget {
            guid: u64::from_le_bytes(raw),
        });
    }
    if opcode == PAGE_TEXT_QUERY {
        let page_id =
            read_page_text_query(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PageTextQuery { page_id });
    }
    // CMSG_TEXT_EMOTE: a typed `/`-emote. The id is NOT validated here - the reference looks it
    // up in `EmotesText.dbc` and ignores the packet if it is absent, which is a gameplay test.
    // upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleTextEmoteOpcode`
    if opcode == u32::from(CMSG_TEXT_EMOTE) {
        let request = server::emote::read_text_emote(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::TextEmote(request));
    }
    // CMSG_LOOT_ROLL: the player's Need/Greed/Pass. The vote byte comes back unjudged - the
    // handler's `rollType >= ROLL_NOT_EMITED_YET` test is gameplay, applied downstream.
    // upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootRoll`
    if opcode == u32::from(CMSG_LOOT_ROLL) {
        let vote =
            server::loot::read_loot_roll(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::LootRoll(vote));
    }
    // The melee handshake. The swing carries one FULL guid; the stop carries nothing.
    // upstream: classic/src/game/Combat/CombatHandler.cpp `WorldSession::HandleAttackSwingOpcode`
    // (:26-57), `WorldSession::HandleAttackStopOpcode` (:59-62).
    if opcode == u32::from(CMSG_ATTACKSWING) {
        let victim = server::attack::read_attack_swing(&body).ok_or_else(|| {
            parse_error(
                opcode,
                body_size,
                std::io::Error::from(std::io::ErrorKind::UnexpectedEof),
            )
        })?;
        return Ok(ClientPacket::AttackSwing { victim });
    }
    if opcode == u32::from(CMSG_ATTACKSTOP) {
        return Ok(ClientPacket::AttackStop);
    }
    // The GM help-ticket family. The three empty-bodied requests read nothing at all upstream
    // (`WorldPacket& /*recv_data*/`), so they are accepted on the opcode alone.
    // upstream: classic/src/game/GMTickets/GMTicketHandler.cpp.
    if opcode == u32::from(CMSG_GMTICKET_SYSTEMSTATUS) {
        return Ok(ClientPacket::GmTicketSystemStatus);
    }
    if opcode == u32::from(CMSG_GMTICKET_GETTICKET) {
        return Ok(ClientPacket::GmTicketGetTicket);
    }
    if opcode == u32::from(CMSG_GMTICKET_DELETETICKET) {
        return Ok(ClientPacket::GmTicketDeleteTicket);
    }
    if opcode == u32::from(CMSG_GMTICKET_CREATE) {
        let create = server::gm_ticket::read_create(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GmTicketCreate(Box::new(create)));
    }
    if opcode == u32::from(CMSG_GMTICKET_UPDATETEXT) {
        let message = server::gm_ticket::read_update_text(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GmTicketUpdateText { message });
    }
    if opcode == u32::from(CMSG_GMSURVEY_SUBMIT) {
        let survey = server::gm_ticket::read_survey_submit(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GmSurveySubmit(Box::new(survey)));
    }
    // The battleground family. Three of these read NOTHING — the reference's handlers take
    // `WorldPacket& /*recv_data*/` — so the frame is accepted on its opcode alone; demanding a
    // field for them would reject every one.
    // upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp.
    if opcode == u32::from(CMSG_BATTLEMASTER_HELLO) {
        let battlemaster = server::bg::read_battlemaster_hello(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BattlemasterHello { battlemaster });
    }
    if opcode == u32::from(CMSG_BATTLEMASTER_JOIN) {
        let join = server::bg::read_battlemaster_join(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BattlemasterJoin(join));
    }
    if opcode == u32::from(CMSG_BATTLEFIELD_LIST) {
        let map_id = server::bg::read_battlefield_list(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BattlefieldList { map_id });
    }
    if opcode == u32::from(CMSG_BATTLEFIELD_STATUS) {
        return Ok(ClientPacket::BattlefieldStatusRequest);
    }
    if opcode == u32::from(CMSG_BATTLEFIELD_PORT) {
        let (map_id, action) = server::bg::read_battlefield_port(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BattlefieldPort { map_id, action });
    }
    if opcode == u32::from(CMSG_LEAVE_BATTLEFIELD) {
        let map_id = server::bg::read_leave_battlefield(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::LeaveBattlefield { map_id });
    }
    // `MSG_PVP_LOG_DATA` and `MSG_BATTLEGROUND_PLAYER_POSITIONS` are bidirectional and share one
    // opcode number each; the client's half of both is an empty body.
    if opcode == u32::from(MSG_PVP_LOG_DATA) {
        return Ok(ClientPacket::PvpLogDataRequest);
    }
    if opcode == u32::from(MSG_BATTLEGROUND_PLAYER_POSITIONS) {
        return Ok(ClientPacket::BattlegroundPlayerPositionsRequest);
    }
    if opcode == u32::from(CMSG_AREA_SPIRIT_HEALER_QUERY) {
        let spirit_healer = server::bg::read_area_spirit_healer(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AreaSpiritHealerQuery {
            healer: spirit_healer,
        });
    }
    if opcode == u32::from(CMSG_AREA_SPIRIT_HEALER_QUEUE) {
        let spirit_healer = server::bg::read_area_spirit_healer(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AreaSpiritHealerQueue {
            healer: spirit_healer,
        });
    }
    // CMSG_BINDER_ACTIVATE: the answer to the innkeeper's bind question. Read here so the whole
    // binder family lives in one place beside the three packets it replies with.
    // upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleBinderActivateOpcode`
    if opcode == u32::from(CMSG_BINDER_ACTIVATE) {
        let binder = server::binder::read_binder_activate(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BinderActivate { binder });
    }
    // CMSG_DUEL_ACCEPTED / CMSG_DUEL_CANCELLED: both read a single arbiter guid the reference
    // never looks at again (the duel is resolved from `GetPlayer()->duel` alone), so it is parsed
    // to validate the frame and then dropped.
    // upstream: classic/src/game/Combat/DuelHandler.cpp `WorldSession::HandleDuelAcceptedOpcode` /
    // `WorldSession::HandleDuelCancelledOpcode`
    if opcode == u32::from(CMSG_DUEL_ACCEPTED) {
        server::duel::read_duel_accepted(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::DuelAccepted);
    }
    if opcode == u32::from(CMSG_DUEL_CANCELLED) {
        server::duel::read_duel_cancelled(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::DuelCancelled);
    }
    // CMSG_BANKER_ACTIVATE / CMSG_BUY_BANK_SLOT: both a bare banker guid.
    // upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleBankerActivateOpcode`
    // / classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleBuyBankSlotOpcode`
    if opcode == u32::from(CMSG_BANKER_ACTIVATE) {
        let banker = server::bank::read_banker_activate(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BankerActivate { banker });
    }
    if opcode == u32::from(CMSG_BUY_BANK_SLOT) {
        let banker = server::bank::read_buy_bank_slot(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BuyBankSlot { banker });
    }
    // CMSG_AUTOBANK_ITEM / CMSG_AUTOSTORE_BANK_ITEM: both `u8 srcbag, u8 srcslot`.
    // upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleAutoBankItemOpcode`
    // / `WorldSession::HandleAutoStoreBankItemOpcode`
    if opcode == u32::from(CMSG_AUTOBANK_ITEM) {
        let move_ = server::bank::read_autobank_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AutoBankItem {
            bag: move_.bag,
            slot: move_.slot,
        });
    }
    if opcode == u32::from(CMSG_AUTOSTORE_BANK_ITEM) {
        let move_ = server::bank::read_autostore_bank_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AutoStoreBankItem {
            bag: move_.bag,
            slot: move_.slot,
        });
    }
    // The ten trade opcodes. upstream: classic/src/game/Trade/TradeHandler.cpp.
    if opcode == u32::from(CMSG_INITIATE_TRADE) {
        let target = server::trade::read_initiate_trade(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::InitiateTrade { target });
    }
    if opcode == u32::from(CMSG_BEGIN_TRADE) {
        return Ok(ClientPacket::BeginTrade);
    }
    if opcode == u32::from(CMSG_BUSY_TRADE) {
        return Ok(ClientPacket::BusyTrade);
    }
    if opcode == u32::from(CMSG_IGNORE_TRADE) {
        return Ok(ClientPacket::IgnoreTrade);
    }
    if opcode == u32::from(CMSG_ACCEPT_TRADE) {
        server::trade::read_accept_trade(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AcceptTrade);
    }
    if opcode == u32::from(CMSG_UNACCEPT_TRADE) {
        return Ok(ClientPacket::UnacceptTrade);
    }
    if opcode == u32::from(CMSG_CANCEL_TRADE) {
        return Ok(ClientPacket::CancelTrade);
    }
    if opcode == u32::from(CMSG_SET_TRADE_ITEM) {
        let set = server::trade::read_set_trade_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::SetTradeItem {
            trade_slot: set.trade_slot,
            bag: set.bag,
            slot: set.slot,
        });
    }
    if opcode == u32::from(CMSG_CLEAR_TRADE_ITEM) {
        let trade_slot = server::trade::read_clear_trade_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ClearTradeItem { trade_slot });
    }
    if opcode == u32::from(CMSG_SET_TRADE_GOLD) {
        let gold = server::trade::read_set_trade_gold(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::SetTradeGold { gold });
    }
    // The pet family. upstream: classic/src/game/Entities/PetHandler.cpp,
    // classic/src/game/Spells/SpellHandler.cpp.
    if opcode == u32::from(CMSG_CANCEL_AURA) {
        let spell_id = server::pet::read_cancel_aura(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::CancelAura { spell_id });
    }
    if opcode == u32::from(CMSG_PET_SET_ACTION) {
        let set = server::pet::read_pet_set_action(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetSetAction(set));
    }
    if opcode == u32::from(CMSG_PET_ACTION) {
        let action =
            server::pet::read_pet_action(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetAction(action));
    }
    if opcode == u32::from(CMSG_PET_ABANDON) {
        let pet = server::pet::read_pet_abandon(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetAbandon { pet });
    }
    if opcode == u32::from(CMSG_PET_RENAME) {
        let (pet, name) =
            server::pet::read_pet_rename(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetRename { pet, name });
    }
    if opcode == u32::from(CMSG_PET_CANCEL_AURA) {
        let cancel = server::pet::read_pet_cancel_aura(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetCancelAura(cancel));
    }
    if opcode == u32::from(CMSG_PET_STOP_ATTACK) {
        let pet = server::pet::read_pet_stop_attack(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetStopAttack { pet });
    }
    if opcode == u32::from(CMSG_PET_UNLEARN) {
        let pet = server::pet::read_pet_unlearn(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetUnlearn { pet });
    }
    // The gossip family. upstream: classic/src/game/Entities/NPCHandler.cpp,
    // classic/src/game/Entities/QueryHandler.cpp, classic/src/game/Entities/ItemHandler.cpp,
    // classic/src/game/Guilds/GuildHandler.cpp, classic/src/game/Entities/SkillHandler.cpp.
    if opcode == u32::from(CMSG_GOSSIP_HELLO) {
        let npc = server::gossip::read_gossip_hello(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GossipHello { npc });
    }
    if opcode == u32::from(CMSG_GOSSIP_SELECT_OPTION) {
        let select = server::gossip::read_gossip_select_option(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GossipSelectOption(select));
    }
    if opcode == u32::from(CMSG_NPC_TEXT_QUERY) {
        let (text_id, guid) = server::gossip::read_npc_text_query(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::NpcTextQuery { text_id, guid });
    }
    if opcode == u32::from(CMSG_LIST_INVENTORY) {
        let vendor = server::gossip::read_list_inventory(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ListInventory { vendor });
    }
    // The vendor buy/sell/buyback/repair family. upstream:
    // classic/src/game/Entities/ItemHandler.cpp, classic/src/game/Entities/NPCHandler.cpp.
    if opcode == u32::from(CMSG_SELL_ITEM) {
        let sell = server::vendor::read_sell_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::SellItem(sell));
    }
    if opcode == u32::from(CMSG_BUY_ITEM) {
        let buy = server::vendor::read_buy_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BuyItem(buy));
    }
    if opcode == u32::from(CMSG_BUY_ITEM_IN_SLOT) {
        let buy = server::vendor::read_buy_item_in_slot(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BuyItemInSlot(buy));
    }
    if opcode == u32::from(CMSG_BUYBACK_ITEM) {
        let (vendor, slot) = server::vendor::read_buyback_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BuybackItem { vendor, slot });
    }
    if opcode == u32::from(CMSG_REPAIR_ITEM) {
        let (npc, item) = server::vendor::read_repair_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::RepairItem { npc, item });
    }
    // The name lookup and the friend/ignore family. upstream:
    // classic/src/game/Entities/QueryHandler.cpp, classic/src/game/Entities/MiscHandler.cpp.
    if opcode == u32::from(CMSG_NAME_QUERY) {
        let guid = server::social::read_name_query(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::NameQuery { guid });
    }
    if opcode == u32::from(CMSG_FRIEND_LIST) {
        return Ok(ClientPacket::FriendList);
    }
    if opcode == u32::from(CMSG_ADD_FRIEND) {
        let name = server::social::read_add_contact(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AddFriend { name });
    }
    if opcode == u32::from(CMSG_DEL_FRIEND) {
        let guid = server::social::read_del_contact(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::DelFriend { guid });
    }
    if opcode == u32::from(CMSG_ADD_IGNORE) {
        let name = server::social::read_add_contact(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AddIgnore { name });
    }
    if opcode == u32::from(CMSG_DEL_IGNORE) {
        let guid = server::social::read_del_contact(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::DelIgnore { guid });
    }
    // CMSG_WHO: an over-limit zone/string count is the reference's own silent "can't be received
    // from real client or broken packet" case — read_who reports that as `Ok(None)`, not a parse
    // error, so it is carried onward as `Ignored` rather than treated as a bad frame.
    // upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode`.
    if opcode == u32::from(CMSG_WHO) {
        return match server::social::read_who(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?
        {
            Some(who) => Ok(ClientPacket::Who(Box::new(who))),
            None => Ok(ClientPacket::Ignored { opcode: CMSG_WHO }),
        };
    }
    // The petition (guild charter) family. upstream: classic/src/game/Entities/PetitionsHandler.cpp.
    if opcode == u32::from(CMSG_PETITION_SHOWLIST) {
        let npc = server::petition::read_petition_guid(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetitionShowlist { npc });
    }
    if opcode == u32::from(CMSG_PETITION_BUY) {
        let buy = server::petition::read_petition_buy(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetitionBuy(buy));
    }
    if opcode == u32::from(CMSG_PETITION_SHOW_SIGNATURES) {
        let petition = server::petition::read_petition_guid(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetitionShowSignatures { petition });
    }
    if opcode == u32::from(CMSG_PETITION_SIGN) {
        let sign = server::petition::read_petition_sign(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetitionSign(sign));
    }
    if opcode == u32::from(MSG_PETITION_DECLINE) {
        let petition = server::petition::read_petition_guid(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetitionDecline { petition });
    }
    if opcode == u32::from(CMSG_OFFER_PETITION) {
        let offer = server::petition::read_offer_petition(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::OfferPetition(offer));
    }
    if opcode == u32::from(CMSG_TURN_IN_PETITION) {
        let petition = server::petition::read_petition_guid(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::TurnInPetition { petition });
    }
    if opcode == u32::from(CMSG_PETITION_QUERY) {
        let petition = server::petition::read_petition_query(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetitionQuery { petition });
    }
    if opcode == u32::from(MSG_PETITION_RENAME) {
        let rename = server::petition::read_petition_rename(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetitionRename(rename));
    }
    // The guild family. upstream: classic/src/game/Guilds/GuildHandler.cpp.
    if opcode == u32::from(CMSG_GUILD_QUERY) {
        let guild_id = server::guild::read_guild_query(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildQuery { guild_id });
    }
    if opcode == u32::from(CMSG_GUILD_CREATE) {
        let name = server::guild::read_guild_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildCreate { name });
    }
    if opcode == u32::from(CMSG_GUILD_INVITE) {
        let target_name = server::guild::read_guild_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildInvite { target_name });
    }
    if opcode == u32::from(CMSG_GUILD_ACCEPT) {
        return Ok(ClientPacket::GuildAccept);
    }
    if opcode == u32::from(CMSG_GUILD_DECLINE) {
        return Ok(ClientPacket::GuildDecline);
    }
    if opcode == u32::from(CMSG_GUILD_INFO) {
        return Ok(ClientPacket::GuildInfo);
    }
    if opcode == u32::from(CMSG_GUILD_ROSTER) {
        return Ok(ClientPacket::GuildRoster);
    }
    if opcode == u32::from(CMSG_GUILD_PROMOTE) {
        let name = server::guild::read_guild_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildPromote { name });
    }
    if opcode == u32::from(CMSG_GUILD_DEMOTE) {
        let name = server::guild::read_guild_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildDemote { name });
    }
    if opcode == u32::from(CMSG_GUILD_LEAVE) {
        return Ok(ClientPacket::GuildLeave);
    }
    if opcode == u32::from(CMSG_GUILD_REMOVE) {
        let name = server::guild::read_guild_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildRemove { name });
    }
    if opcode == u32::from(CMSG_GUILD_DISBAND) {
        return Ok(ClientPacket::GuildDisband);
    }
    if opcode == u32::from(CMSG_GUILD_LEADER) {
        let name = server::guild::read_guild_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildLeader { name });
    }
    // `CMSG_GUILD_MOTD` accepts an empty body (clears the MOTD) — see the module doc on
    // `server::guild::read_guild_motd`.
    if opcode == u32::from(CMSG_GUILD_MOTD) {
        let motd = server::guild::read_guild_motd(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildMotd { motd });
    }
    if opcode == u32::from(CMSG_GUILD_INFO_TEXT) {
        let info = server::guild::read_guild_info_text(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildInfoText { info });
    }
    if opcode == u32::from(CMSG_GUILD_RANK) {
        let (rank_id, rights, name) = server::guild::read_guild_rank(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildRank {
            rank_id,
            rights,
            name,
        });
    }
    if opcode == u32::from(CMSG_GUILD_ADD_RANK) {
        let name = server::guild::read_guild_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildAddRank { name });
    }
    if opcode == u32::from(CMSG_GUILD_DEL_RANK) {
        return Ok(ClientPacket::GuildDelRank);
    }
    if opcode == u32::from(CMSG_GUILD_SET_PUBLIC_NOTE) {
        let (name, note) = server::guild::read_guild_note(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildSetPublicNote { name, note });
    }
    if opcode == u32::from(CMSG_GUILD_SET_OFFICER_NOTE) {
        let (name, note) = server::guild::read_guild_note(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GuildSetOfficerNote { name, note });
    }
    // The chat-channel family. upstream: classic/src/game/Chat/ChannelHandler.cpp.
    if opcode == u32::from(CMSG_JOIN_CHANNEL) {
        let (name, password) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelJoin { name, password });
    }
    if opcode == u32::from(CMSG_LEAVE_CHANNEL) {
        let name = server::channel::read_channel_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelLeave { name });
    }
    if opcode == u32::from(CMSG_CHANNEL_LIST) {
        let name = server::channel::read_channel_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelList { name });
    }
    if opcode == u32::from(CMSG_CHANNEL_PASSWORD) {
        let (name, password) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelPassword { name, password });
    }
    if opcode == u32::from(CMSG_CHANNEL_SET_OWNER) {
        let (name, target) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelSetOwner { name, target });
    }
    if opcode == u32::from(CMSG_CHANNEL_OWNER) {
        let name = server::channel::read_channel_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelOwner { name });
    }
    if opcode == u32::from(CMSG_CHANNEL_MODERATOR) {
        let (name, target) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelModerator { name, target });
    }
    if opcode == u32::from(CMSG_CHANNEL_UNMODERATOR) {
        let (name, target) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelUnmoderator { name, target });
    }
    if opcode == u32::from(CMSG_CHANNEL_MUTE) {
        let (name, target) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelMute { name, target });
    }
    if opcode == u32::from(CMSG_CHANNEL_UNMUTE) {
        let (name, target) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelUnmute { name, target });
    }
    if opcode == u32::from(CMSG_CHANNEL_INVITE) {
        let (name, target) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelInvite { name, target });
    }
    if opcode == u32::from(CMSG_CHANNEL_KICK) {
        let (name, target) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelKick { name, target });
    }
    if opcode == u32::from(CMSG_CHANNEL_BAN) {
        let (name, target) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelBan { name, target });
    }
    if opcode == u32::from(CMSG_CHANNEL_UNBAN) {
        let (name, target) = server::channel::read_channel_name_and_second(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelUnban { name, target });
    }
    if opcode == u32::from(CMSG_CHANNEL_ANNOUNCEMENTS) {
        let name = server::channel::read_channel_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelAnnouncements { name });
    }
    if opcode == u32::from(CMSG_CHANNEL_MODERATE) {
        let name = server::channel::read_channel_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ChannelModerate { name });
    }
    // Empty-bodied; the reference reads nothing off either. upstream:
    // classic/src/game/Entities/QueryHandler.cpp `HandleQueryTimeOpcode`,
    // classic/src/game/Maps/TaxiHandler.cpp `HandleMoveSplineDoneOpcode`.
    if opcode == u32::from(CMSG_QUERY_TIME) {
        return Ok(ClientPacket::QueryTime);
    }
    if opcode == u32::from(CMSG_MOVE_SPLINE_DONE) {
        return Ok(ClientPacket::MoveSplineDone);
    }
    // upstream: classic/src/game/Entities/PetHandler.cpp `HandlePetNameQueryOpcode`.
    if opcode == u32::from(CMSG_PET_NAME_QUERY) {
        let (pet_number, pet) = server::pet::read_pet_name_query(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::PetNameQuery { pet_number, pet });
    }
    // The party/raid family. upstream: classic/src/game/Groups/GroupHandler.cpp,
    // classic/src/game/Groups/Group.cpp, classic/src/game/Loot/LootHandler.cpp.
    if opcode == u32::from(CMSG_GROUP_INVITE) {
        let name = server::group::read_group_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GroupInvite { name });
    }
    if opcode == u32::from(CMSG_GROUP_UNINVITE) {
        let name = server::group::read_group_name(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GroupUninvite { name });
    }
    if opcode == u32::from(CMSG_GROUP_UNINVITE_GUID) {
        let target = server::group::read_group_guid(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GroupUninviteGuid { target });
    }
    if opcode == u32::from(CMSG_GROUP_SET_LEADER) {
        let target = server::group::read_group_guid(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GroupSetLeader { target });
    }
    if opcode == u32::from(CMSG_REQUEST_PARTY_MEMBER_STATS) {
        let target = server::group::read_group_guid(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::RequestPartyMemberStats { target });
    }
    if opcode == u32::from(CMSG_LOOT_METHOD) {
        let change = server::group::read_loot_method(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::LootMethod(change));
    }
    if opcode == u32::from(CMSG_GROUP_CHANGE_SUB_GROUP) {
        let (name, subgroup) = server::group::read_change_sub_group(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GroupChangeSubGroup { name, subgroup });
    }
    if opcode == u32::from(CMSG_GROUP_SWAP_SUB_GROUP) {
        let (first, second) = server::group::read_swap_sub_group(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GroupSwapSubGroup { first, second });
    }
    if opcode == u32::from(CMSG_GROUP_ASSISTANT_LEADER) {
        let (target, assistant) = server::group::read_assistant_leader(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GroupAssistantLeader { target, assistant });
    }
    if opcode == u32::from(MSG_MINIMAP_PING) {
        let (x, y) = server::group::read_minimap_ping(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::MinimapPing { x, y });
    }
    if opcode == u32::from(MSG_RANDOM_ROLL) {
        let (minimum, maximum) = server::group::read_random_roll(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::RandomRoll { minimum, maximum });
    }
    if opcode == u32::from(MSG_RAID_TARGET_UPDATE) {
        let (index, target) = server::group::read_raid_target_update(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::RaidTargetUpdate { index, target });
    }
    if opcode == u32::from(MSG_RAID_READY_CHECK) {
        let answer = server::group::read_ready_check(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::RaidReadyCheck { answer });
    }
    // Empty-bodied; the reference reads nothing off any of the three. upstream:
    // `HandleGroupAcceptOpcode`, `HandleGroupDeclineOpcode`, `HandleGroupDisbandOpcode` and
    // `HandleGroupRaidConvertOpcode`, each of which names its parameter `/*recv_data*/`.
    if opcode == u32::from(CMSG_GROUP_ACCEPT) {
        return Ok(ClientPacket::GroupAccept);
    }
    if opcode == u32::from(CMSG_GROUP_DECLINE) {
        return Ok(ClientPacket::GroupDecline);
    }
    if opcode == u32::from(CMSG_GROUP_DISBAND) {
        return Ok(ClientPacket::GroupDisband);
    }
    if opcode == u32::from(CMSG_GROUP_RAID_CONVERT) {
        return Ok(ClientPacket::GroupRaidConvert);
    }
    // The loot window. `CMSG_LOOT` itself is read further up, on the gameobject lane.
    // upstream: classic/src/game/Loot/LootHandler.cpp.
    if opcode == u32::from(CMSG_AUTOSTORE_LOOT_ITEM) {
        let slot = server::loot::read_autostore_loot_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AutostoreLootItem { slot });
    }
    if opcode == u32::from(CMSG_LOOT_MONEY) {
        return Ok(ClientPacket::LootMoney);
    }
    if opcode == u32::from(CMSG_LOOT_RELEASE) {
        let loot = server::loot::read_loot_release(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::LootRelease { loot });
    }
    if opcode == u32::from(CMSG_LOOT_MASTER_GIVE) {
        let give = server::loot::read_loot_master_give(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::LootMasterGive(give));
    }
    // Inventory slot moves, item use, and the cast that shares their target block. upstream:
    // classic/src/game/Entities/ItemHandler.cpp, classic/src/game/Spells/SpellHandler.cpp.
    if opcode == u32::from(CMSG_USE_ITEM) {
        let use_item =
            server::items::read_use_item(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::UseItem(Box::new(use_item)));
    }
    if opcode == u32::from(CMSG_OPEN_ITEM) {
        let (bag, slot) = server::items::read_bag_and_slot(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::OpenItem { bag, slot });
    }
    if opcode == u32::from(CMSG_AUTOEQUIP_ITEM) {
        let (bag, slot) = server::items::read_bag_and_slot(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AutoEquipItem { bag, slot });
    }
    if opcode == u32::from(CMSG_AUTOSTORE_BAG_ITEM) {
        let (source_bag, source_slot, dest_bag) = server::items::read_autostore_bag_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AutoStoreBagItem {
            source_bag,
            source_slot,
            dest_bag,
        });
    }
    if opcode == u32::from(CMSG_SWAP_ITEM) {
        let swap = server::items::read_swap_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::SwapItem(swap));
    }
    if opcode == u32::from(CMSG_SWAP_INV_ITEM) {
        let (source_slot, dest_slot) = server::items::read_swap_inv_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::SwapInvItem {
            source_slot,
            dest_slot,
        });
    }
    if opcode == u32::from(CMSG_SPLIT_ITEM) {
        let split = server::items::read_split_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::SplitItem(split));
    }
    if opcode == u32::from(CMSG_DESTROYITEM) {
        let destroy = server::items::read_destroy_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::DestroyItem(destroy));
    }
    if opcode == u32::from(CMSG_CAST_SPELL) {
        let (spell_id, targets) = server::items::read_cast_spell(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::CastSpell {
            spell_id,
            targets: Box::new(targets),
        });
    }
    if opcode == u32::from(CMSG_SET_AMMO) {
        let item =
            server::items::read_set_ammo(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::SetAmmo { item });
    }
    // The auction house. upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp.
    // `CMSG_AUCTION_LIST_ITEMS` is read further up, on its own lane, because its search filters
    // arrived here long before the rest of the family.
    if opcode == u32::from(MSG_AUCTION_HELLO) {
        let auctioneer = server::auction::read_auctioneer(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AuctionHello { auctioneer });
    }
    if opcode == u32::from(CMSG_AUCTION_SELL_ITEM) {
        let sell = server::auction::read_sell_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AuctionSellItem(sell));
    }
    if opcode == u32::from(CMSG_AUCTION_REMOVE_ITEM) {
        let (auctioneer, auction_id) = server::auction::read_remove_item(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AuctionRemoveItem {
            auctioneer,
            auction_id,
        });
    }
    if opcode == u32::from(CMSG_AUCTION_LIST_OWNER_ITEMS) {
        let (auctioneer, list_from) = server::auction::read_list_owner_items(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AuctionListOwnerItems {
            auctioneer,
            list_from,
        });
    }
    if opcode == u32::from(CMSG_AUCTION_PLACE_BID) {
        let (auctioneer, auction_id, price) = server::auction::read_place_bid(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AuctionPlaceBid {
            auctioneer,
            auction_id,
            price,
        });
    }
    if opcode == u32::from(CMSG_AUCTION_LIST_BIDDER_ITEMS) {
        let list = server::auction::read_list_bidder_items(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::AuctionListBidderItems(list));
    }
    // The questgiver panels. upstream: classic/src/game/Quests/QuestHandler.cpp.
    if opcode == u32::from(CMSG_QUESTGIVER_STATUS_QUERY) {
        let giver = server::quest_giver::read_quest_giver(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestGiverStatusQuery { giver });
    }
    if opcode == u32::from(CMSG_QUESTGIVER_HELLO) {
        let giver = server::quest_giver::read_quest_giver(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestGiverHello { giver });
    }
    if opcode == u32::from(CMSG_QUESTGIVER_QUERY_QUEST) {
        let (giver, quest) = server::quest_giver::read_quest_giver_quest(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestGiverQueryQuest { giver, quest });
    }
    if opcode == u32::from(CMSG_QUESTGIVER_ACCEPT_QUEST) {
        let (giver, quest) = server::quest_giver::read_quest_giver_quest(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestGiverAcceptQuest { giver, quest });
    }
    if opcode == u32::from(CMSG_QUESTGIVER_COMPLETE_QUEST) {
        let (giver, quest) = server::quest_giver::read_quest_giver_quest(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestGiverCompleteQuest { giver, quest });
    }
    if opcode == u32::from(CMSG_QUESTGIVER_REQUEST_REWARD) {
        let (giver, quest) = server::quest_giver::read_quest_giver_quest(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestGiverRequestReward { giver, quest });
    }
    if opcode == u32::from(CMSG_QUESTGIVER_CHOOSE_REWARD) {
        let (giver, quest, reward) = server::quest_giver::read_choose_reward(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::QuestGiverChooseReward {
            giver,
            quest,
            reward,
        });
    }
    // The trainer window. upstream: classic/src/game/Entities/NPCHandler.cpp.
    if opcode == u32::from(CMSG_TRAINER_LIST) {
        let trainer = server::trainer::read_trainer_list(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::TrainerList { trainer });
    }
    if opcode == u32::from(CMSG_TRAINER_BUY_SPELL) {
        let buy = server::trainer::read_trainer_buy_spell(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::TrainerBuySpell(buy));
    }
    // The flight-master family. upstream: classic/src/game/Maps/TaxiHandler.cpp.
    if opcode == u32::from(CMSG_TAXINODE_STATUS_QUERY) {
        let guid =
            server::taxi::read_taxi_guid(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::TaxiNodeStatusQuery { guid });
    }
    if opcode == u32::from(CMSG_TAXIQUERYAVAILABLENODES) {
        let guid =
            server::taxi::read_taxi_guid(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::TaxiQueryAvailableNodes { guid });
    }
    if opcode == u32::from(CMSG_ACTIVATETAXI) {
        let activate = server::taxi::read_activate_taxi(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ActivateTaxi(activate));
    }
    if opcode == u32::from(CMSG_ACTIVATETAXIEXPRESS) {
        let activate = server::taxi::read_activate_taxi_express(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ActivateTaxiExpress(activate));
    }
    // Death and resurrection. upstream: classic/src/game/Entities/QueryHandler.cpp,
    // classic/src/game/Entities/MiscHandler.cpp, classic/src/game/Entities/NPCHandler.cpp.
    if opcode == u32::from(CMSG_RESURRECT_RESPONSE) {
        let response = server::death::read_resurrect_response(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ResurrectResponse(response));
    }
    if opcode == u32::from(CMSG_RECLAIM_CORPSE) {
        let guid = server::death::read_reclaim_corpse(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ReclaimCorpse { guid });
    }
    if opcode == u32::from(MSG_CORPSE_QUERY) {
        return Ok(ClientPacket::CorpseQuery);
    }
    if opcode == u32::from(CMSG_SPIRIT_HEALER_ACTIVATE) {
        let guid = server::death::read_spirit_healer_activate(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::SpiritHealerActivate { guid });
    }
    if opcode == u32::from(MSG_SAVE_GUILD_EMBLEM) {
        let save = server::gossip::read_save_guild_emblem(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::SaveGuildEmblem(save));
    }
    if opcode == u32::from(MSG_TABARDVENDOR_ACTIVATE) {
        let guid = server::gossip::read_tabard_vendor_activate(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::TabardVendorActivate { guid });
    }
    if opcode == u32::from(MSG_TALENT_WIPE_CONFIRM) {
        let guid = server::gossip::read_talent_wipe_confirm(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::TalentWipeConfirm { guid });
    }
    // The stable-master family. upstream: classic/src/game/Entities/NPCHandler.cpp.
    if opcode == u32::from(MSG_LIST_STABLED_PETS) {
        let npc = server::pet_stable::read_list_stabled_pets(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ListStabledPets { npc });
    }
    if opcode == u32::from(CMSG_STABLE_PET) {
        let npc = server::pet_stable::read_stable_pet(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::StablePet { npc });
    }
    if opcode == u32::from(CMSG_UNSTABLE_PET) {
        let (npc, pet_number) = server::pet_stable::read_unstable_pet(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::UnstablePet { npc, pet_number });
    }
    if opcode == u32::from(CMSG_BUY_STABLE_SLOT) {
        let npc = server::pet_stable::read_buy_stable_slot(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::BuyStableSlot { npc });
    }
    // The mail family. upstream: classic/src/game/Mails/MailHandler.cpp.
    if opcode == u32::from(CMSG_SEND_MAIL) {
        let mail =
            server::mail::read_send_mail(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::SendMail(mail));
    }
    if opcode == u32::from(CMSG_GET_MAIL_LIST) {
        let mailbox = server::mail::read_get_mail_list(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::GetMailList { mailbox });
    }
    if opcode == u32::from(CMSG_ITEM_TEXT_QUERY) {
        let query = server::mail::read_item_text_query(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ItemTextQuery(query));
    }
    if opcode == u32::from(CMSG_MAIL_TAKE_MONEY) {
        let action = server::mail::read_mail_action(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::MailTakeMoney(action));
    }
    if opcode == u32::from(CMSG_MAIL_TAKE_ITEM) {
        let action = server::mail::read_mail_action(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::MailTakeItem(action));
    }
    if opcode == u32::from(CMSG_MAIL_MARK_AS_READ) {
        let action = server::mail::read_mail_action(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::MailMarkAsRead(action));
    }
    if opcode == u32::from(CMSG_MAIL_RETURN_TO_SENDER) {
        let action = server::mail::read_mail_action(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::MailReturnToSender(action));
    }
    if opcode == u32::from(CMSG_MAIL_DELETE) {
        let action = server::mail::read_mail_action(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::MailDelete(action));
    }
    if opcode == u32::from(CMSG_MAIL_CREATE_TEXT_ITEM) {
        let action = server::mail::read_mail_action(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::MailCreateTextItem(action));
    }
    // `MSG_QUERY_NEXT_MAIL_TIME` is bidirectional and shares one opcode number; the client's half
    // is an empty body. upstream: `WorldSession::HandleQueryNextMailTime` (:712-720).
    if opcode == u32::from(MSG_QUERY_NEXT_MAIL_TIME) {
        return Ok(ClientPacket::QueryNextMailTime);
    }
    // The empty-bodied opcodes: every one of these reaches a reference handler whose
    // `WorldPacket&` parameter is commented out, so there is nothing to read and the frame is
    // fully described by its number. Grouped rather than written out one `if` each, because the
    // shape is identical and a wide copy-paste is where a wrong pairing hides.
    if let Some(packet) = empty_body_packet(opcode) {
        return Ok(packet);
    }
    // …and the ones whose whole body is a single scalar, grouped by WIDTH so that every member's
    // width is visible in one place.
    if let Some(packet) = single_u32_packet(opcode, &body)
        .or_else(|| single_guid_packet(opcode, &body))
        .or_else(|| single_u8_packet(opcode, &body))
    {
        return packet.map_err(|io| parse_error(opcode, body_size, io));
    }
    // `MSG_INSPECT_HONOR_STATS` is bidirectional and its constant is a `ServerOpcode` (the port
    // owns the reply half), so it cannot sit in the client-keyed guid table above. Same eight-byte
    // FULL guid, read the same way.
    // upstream: classic/src/game/Entities/MiscHandler.cpp `HandleInspectHonorStatsOpcode` (:942).
    if opcode == u32::from(MSG_INSPECT_HONOR_STATS) {
        let mut cursor = body.as_slice();
        let target = read_u64(&mut cursor).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::InspectHonorStats { target });
    }
    // `MSG_MOVE_TELEPORT_ACK` — guid, counter, time. The port acts on none of them; parsing
    // them anyway is what validates the frame as the shape it claims to be.
    // upstream: classic/src/game/MotionGenerators/MovementHandler.cpp (:262-271).
    if opcode == u32::from(MSG_MOVE_TELEPORT_ACK) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            Ok(ClientPacket::MoveTeleportAck {
                mover: read_u64(&mut cursor)?,
                counter: read_u32(&mut cursor)?,
                time: read_u32(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    // `CMSG_READ_ITEM` and `CMSG_WRAP_ITEM` — two and four bag/slot bytes.
    // upstream: classic/src/game/Entities/ItemHandler.cpp (:427-428, :1070-1071).
    if opcode == u32::from(CMSG_READ_ITEM) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            Ok(ClientPacket::ReadItem {
                bag: read_u8(&mut cursor)?,
                slot: read_u8(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    if opcode == u32::from(CMSG_WRAP_ITEM) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            // PAPER first, then the item being wrapped.
            Ok(ClientPacket::WrapItem {
                gift_bag: read_u8(&mut cursor)?,
                gift_slot: read_u8(&mut cursor)?,
                item_bag: read_u8(&mut cursor)?,
                item_slot: read_u8(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    // `CMSG_AUTOEQUIP_ITEM_SLOT` — a FULL guid then one slot byte.
    // upstream: classic/src/game/Entities/ItemHandler.cpp (:94-96).
    if opcode == u32::from(CMSG_AUTOEQUIP_ITEM_SLOT) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            Ok(ClientPacket::AutoEquipItemSlot {
                item: read_u64(&mut cursor)?,
                destination_slot: read_u8(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    // `CMSG_SET_ACTION_BUTTON` — a button byte and ONE packed word. Splitting the word into
    // narrower fields here would put a 24-bit action and an 8-bit type in the wrong places.
    // upstream: classic/src/game/Entities/MiscHandler.cpp (:847-852).
    if opcode == u32::from(CMSG_SET_ACTION_BUTTON) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            Ok(ClientPacket::SetActionButton {
                button: read_u8(&mut cursor)?,
                packed_data: read_u32(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    // `CMSG_STABLE_SWAP_PET` and `CMSG_MOVE_TIME_SKIPPED` — a FULL guid then a word, in that
    // order. Same shape, different meanings.
    // upstream: classic/src/game/Entities/NPCHandler.cpp (:880-883),
    // classic/src/game/MotionGenerators/MovementHandler.cpp (:783-786).
    if opcode == u32::from(CMSG_STABLE_SWAP_PET) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            Ok(ClientPacket::StableSwapPet {
                stable_master: read_u64(&mut cursor)?,
                pet_number: read_u32(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    if opcode == u32::from(CMSG_MOVE_TIME_SKIPPED) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            Ok(ClientPacket::MoveTimeSkipped {
                mover: read_u64(&mut cursor)?,
                skipped_ms: read_u32(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    // The two item queries: an entry, then a guid the reference `read_skip`s. Reading past the
    // entry is not required — nothing consumes it — so a short body still parses.
    // upstream: classic/src/game/Entities/ItemHandler.cpp (:287-289, :1040-1042).
    if opcode == u32::from(CMSG_ITEM_QUERY_SINGLE) {
        let mut cursor = body.as_slice();
        let entry = read_u32(&mut cursor).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ItemQuerySingle { entry });
    }
    if opcode == u32::from(CMSG_ITEM_NAME_QUERY) {
        let mut cursor = body.as_slice();
        let entry = read_u32(&mut cursor).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::ItemNameQuery { entry });
    }
    // `CMSG_CREATURE_QUERY` — the entry, then a guid the reference reads and its own comment
    // calls useless. Carried anyway, because it costs nothing and the field is real.
    // upstream: classic/src/game/Entities/QueryHandler.cpp (:145-149).
    if opcode == u32::from(CMSG_CREATURE_QUERY) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            Ok(ClientPacket::CreatureQuery {
                entry: read_u32(&mut cursor)?,
                object: read_u64(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    // `CMSG_WHOIS` — one C-string.
    // upstream: classic/src/game/Entities/MiscHandler.cpp (:1031-1032).
    if opcode == u32::from(CMSG_WHOIS) {
        let mut cursor = body.as_slice();
        let character =
            read_cstring(&mut cursor).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::Whois { character });
    }
    // `CMSG_WORLD_TELEPORT` — a leading time word the reference reads and never uses, then the
    // map and the four position floats.
    // upstream: classic/src/game/Entities/MiscHandler.cpp (:1004-1009).
    if opcode == u32::from(CMSG_WORLD_TELEPORT) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            let _time = read_u32(&mut cursor)?;
            Ok(ClientPacket::WorldTeleport {
                map: read_u32(&mut cursor)?,
                x: read_f32(&mut cursor)?,
                y: read_f32(&mut cursor)?,
                z: read_f32(&mut cursor)?,
                orientation: read_f32(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    // The character-select frames. `CMSG_CHAR_ENUM`, `_DELETE` and `CMSG_PLAYER_LOGIN` are in
    // the tables above; these three carry shapes of their own.
    // upstream: classic/src/game/Server/WorldSocket.cpp (:579-584),
    // classic/src/game/Entities/CharacterHandler.cpp (:334-345, :1151-1155).
    if opcode == u32::from(CMSG_PING) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            Ok(ClientPacket::Ping {
                sequence_id: read_u32(&mut cursor)?,
                latency: read_u32(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    if opcode == u32::from(CMSG_CHAR_CREATE) {
        let request = read_char_create(&body).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::CharCreate(Box::new(request)));
    }
    if opcode == u32::from(CMSG_CHAR_RENAME) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            Ok(ClientPacket::CharRename {
                character: read_u64(&mut cursor)?,
                new_name: read_cstring(&mut cursor)?,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    // `CMSG_MESSAGECHAT` — the type and language words, then a type-chosen tail.
    // upstream: classic/src/game/Chat/ChatHandler.cpp (:86-90 and the `switch (type)` reads).
    if opcode == u32::from(CMSG_MESSAGECHAT) {
        let request = server::chat::read_message_chat(&body)
            .map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::MessageChat(Box::new(request)));
    }
    // `CMSG_BUG` — a flag word, then two length-prefixed C-strings, CONTENT first.
    // upstream: classic/src/game/Entities/MiscHandler.cpp (:583-588).
    if opcode == u32::from(CMSG_BUG) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            let suggestion = read_u32(&mut cursor)?;
            // Each length is read and discarded: the string that follows is NUL-terminated and
            // read on its own terms, exactly as `ByteBuffer::operator>>(std::string&)` does.
            let _content_len = read_u32(&mut cursor)?;
            let content = read_cstring(&mut cursor)?;
            let _type_len = read_u32(&mut cursor)?;
            let bug_type = read_cstring(&mut cursor)?;
            Ok(ClientPacket::Bug {
                suggestion,
                content,
                bug_type,
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    // `CMSG_PET_CAST_SPELL` — pet guid, spell, then the same target block `CMSG_CAST_SPELL` uses.
    // upstream: classic/src/game/Entities/PetHandler.cpp (:759-762).
    if opcode == u32::from(CMSG_PET_CAST_SPELL) {
        let read = || -> std::io::Result<ClientPacket> {
            let mut cursor = body.as_slice();
            let pet = read_u64(&mut cursor)?;
            let spell_id = read_u32(&mut cursor)?;
            // `false`: the caster is the PET, so a set item bit consumes no bytes — the
            // distinction `read_spell_cast_targets` documents on its own parameter.
            let targets = server::spell_targets::read_spell_cast_targets(&mut cursor, false)?;
            Ok(ClientPacket::PetCastSpell {
                pet,
                spell_id,
                targets: Box::new(targets),
            })
        };
        return read().map_err(|io| parse_error(opcode, body_size, io));
    }
    // `CMSG_WARDEN_DATA` — an opaque body the stock build reads and drops
    // (`NullSessionAnticheat::WardenPacket` is `{}`), so consuming the frame IS the reference.
    // This port issues no challenge, so a stock client never sends one either.
    // upstream: classic/src/game/Server/WorldSession.cpp (:1311-1314).
    if opcode == u32::from(CMSG_WARDEN_DATA) {
        return Ok(ClientPacket::Ignored {
            opcode: CMSG_WARDEN_DATA,
        });
    }
    // `CMSG_LEARN_TALENT` — two `u32`s, in this order.
    // upstream: classic/src/game/Entities/SkillHandler.cpp `HandleLearnTalentOpcode` (:26-31).
    if opcode == u32::from(CMSG_LEARN_TALENT) {
        let mut cursor = body.as_slice();
        let talent = read_u32(&mut cursor).map_err(|io| parse_error(opcode, body_size, io))?;
        let requested_rank =
            read_u32(&mut cursor).map_err(|io| parse_error(opcode, body_size, io))?;
        return Ok(ClientPacket::LearnTalent {
            talent,
            requested_rank,
        });
    }
    // The logout handshake. upstream: classic/src/game/Entities/MiscHandler.cpp
    // `WorldSession::HandleLogoutRequestOpcode` / `HandleLogoutCancelOpcode`.
    if opcode == u32::from(CMSG_LOGOUT_REQUEST) {
        return Ok(ClientPacket::LogoutRequest);
    }
    if opcode == u32::from(CMSG_LOGOUT_CANCEL) {
        return Ok(ClientPacket::LogoutCancel);
    }
    // CMSG_STABLE_REVIVE_PET: the stable UI's "revive" button. The reference's handler reads nothing
    // off the packet, changes no state and sends no reply — its whole body is a `DEBUG_LOG` — so
    // consuming the frame here IS the reference behaviour, exactly as `CMSG_PLAYER_LOGOUT` (also a
    // pure `DEBUG_LOG` upstream) is consumed by its dispatch arm. It cannot be consumed there
    // because the dependency's vanilla `ClientOpcodeMessage` has no `0x0274` arm: the frame would
    // reach the typed parser, fail to decode, and be logged as an unparsable in-world packet on
    // every click. Every field stays `None`, so the in-world loop's `let Some(message) = message
    // else { continue }` drops it without reaching the unhandled-opcode fallthrough.
    // upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleStableRevivePet`
    if opcode == u32::from(CMSG_STABLE_REVIVE_PET) {
        return Ok(ClientPacket::Ignored {
            opcode: CMSG_STABLE_REVIVE_PET,
        });
    }
    // The MovementInfo-bearing ACK opcodes (force-speed-change family, root/unroot, knock-back) all
    // carry a MovementInfo the dependency's parser mis-reads, so parse them here with our corrected
    // layout. upstream: HandleForceSpeedChangeAckOpcodes / HandleMoveRootAck / HandleMoveKnockBackAck.
    if let Some(movement) =
        read_movement_ack(opcode, &body).map_err(|io| parse_error(opcode, body_size, io))?
    {
        return Ok(ClientPacket::Movement(Box::new(movement)));
    }

    // The opcodes carrying a trailing flag byte: the dependency decodes it with a `read_bool_u8`
    // that panics on anything but 0/1, where the reference reads a plain uint8 and tests `!= 0`.
    // upstream: HandleTogglePvP / HandleGroupAssistantLeaderOpcode / HandleBattlemasterJoinOpcode /
    // HandlePetSpellAutocastOpcode.
    if let Some(packet) =
        read_bool_flag_message(opcode, &body).map_err(|io| parse_error(opcode, body_size, io))?
    {
        return Ok(packet);
    }

    // An opcode this crate does not model. The whole frame is already off the socket, so the
    // stream stays aligned and the caller only has to name the number.
    Ok(ClientPacket::Unhandled { opcode })
}

#[cfg(test)]
mod tests {
    /// The three `MovementFlags` masks `Object.h` defines are pinned as BYTE VALUES, because the
    /// bug they cause is silent: swap one for another and the melee leeway simply starts (or stops)
    /// being handed out, with nothing failing to compile.
    ///
    /// `IsMoving()` reads `movementFlagsMask` (`:740`) = `MOVEFLAG_MASK_MOVING | MOVEFLAG_JUMPING`.
    /// `movementOrTurningFlagsMask` (`:746`) adds the two turn bits and is used only to stand a
    /// seated player up. `MOVEFLAG_MASK_MOVING_FORWARD` (`:734`) is a fourth, narrower shape.
    ///
    /// upstream: classic/src/game/Entities/Object.h `MovementFlags` (:701-737) + the two
    /// file-scope masks below it (:740, :746)
    #[test]
    fn the_is_moving_mask_omits_the_turn_bits_and_keeps_the_jump_bit() {
        // MOVEFLAG_MASK_MOVING = FORWARD|BACKWARD|STRAFE_LEFT|STRAFE_RIGHT|PITCH_UP|PITCH_DOWN|
        //                        FALLINGFAR|MOVEMENT_FLAG_SPLINE_ELEVATION
        const MASK_MOVING: u32 = 0x0400_40CF;
        const MOVEMENT_FLAG_JUMPING: u32 = 0x0000_2000;
        const TURN_LEFT: u32 = 0x0000_0010;
        const TURN_RIGHT: u32 = 0x0000_0020;

        assert_eq!(
            super::MOVEFLAG_MASK_IS_MOVING,
            0x0400_60CF,
            "movementFlagsMask is exactly these bits"
        );
        assert_eq!(
            super::MOVEFLAG_MASK_IS_MOVING,
            MASK_MOVING | MOVEMENT_FLAG_JUMPING,
            "…which is MOVEFLAG_MASK_MOVING plus the jump bit"
        );
        assert_eq!(
            super::MOVEFLAG_MASK_IS_MOVING & (TURN_LEFT | TURN_RIGHT),
            0,
            "turning on the spot is movementOrTurningFlagsMask, not IsMoving"
        );
        assert_eq!(
            super::MOVEFLAG_MASK_MOVING_FORWARD,
            0x0000_200D,
            "MOVEFLAG_MASK_MOVING_FORWARD = FORWARD|STRAFE_LEFT|STRAFE_RIGHT|MOVEMENT_FLAG_JUMPING"
        );
    }

    /// The update mask a full-snapshot body carries, read past the 2-byte packed guid for
    use super::*;

    /// Builds a `CMSG_AUCTION_LIST_ITEMS` body in the reference layout.
    #[expect(clippy::too_many_arguments)] // a test fixture mirroring the wire layout field-for-field
    fn auction_body(
        name: &str,
        min_level: u8,
        max_level: u8,
        slot: u32,
        main: u32,
        sub: u32,
        quality: u32,
        usable: u8,
    ) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&0x1234_u64.to_le_bytes()); // auctioneer guid
        body.extend_from_slice(&0_u32.to_le_bytes()); // list_from
        body.extend_from_slice(name.as_bytes());
        body.push(0); // CString terminator
        body.push(min_level);
        body.push(max_level);
        body.extend_from_slice(&slot.to_le_bytes());
        body.extend_from_slice(&main.to_le_bytes());
        body.extend_from_slice(&sub.to_le_bytes());
        body.extend_from_slice(&quality.to_le_bytes());
        body.push(usable);
        body
    }

    #[test]
    fn auction_search_decodes_the_any_sentinels_to_none() {
        // Arrange: the client's default unfiltered search — every category/quality word is 0xFFFFFFFF
        // ("any"). The typed crate would fail to parse this (quality 0xFF is not a valid ItemQuality).
        let body = auction_body(
            "",
            0,
            0,
            0xFFFF_FFFF,
            0xFFFF_FFFF,
            0xFFFF_FFFF,
            0xFFFF_FFFF,
            0,
        );

        // Act
        let search = read_auction_list_search(&body).expect("default search parses");

        // Assert: the sentinels become None and nothing is filtered.
        assert_eq!(search.inventory_type, None);
        assert_eq!(search.item_class, None);
        assert_eq!(search.item_subclass, None);
        assert_eq!(search.quality, None);
        assert!(!search.usable);
        assert_eq!(search.search_name, "");
    }

    #[test]
    fn auction_search_keeps_concrete_filter_values() {
        // Arrange: a usable search for blue (quality 2) weapons (class 2), level 30-40.
        let body = auction_body("sword", 30, 40, 0xFFFF_FFFF, 2, 7, 2, 1);

        // Act
        let search = read_auction_list_search(&body).expect("filtered search parses");

        // Assert
        assert_eq!(search.search_name, "sword");
        assert_eq!(search.min_level, 30);
        assert_eq!(search.max_level, 40);
        assert_eq!(search.item_class, Some(2));
        assert_eq!(search.item_subclass, Some(7));
        assert_eq!(search.quality, Some(2));
        assert!(search.usable);
    }

    /// The reference's boarding packet: flags with `ONTRANSPORT`, then the transport block
    /// as a RAW u64 guid + deck offset + facing — no timestamp.
    /// upstream: `MovementInfo::Read` (Unit.cpp).
    #[test]
    fn boarding_movement_parses_the_raw_transport_guid() {
        // Arrange: hand-built per the reference layout.
        let zeppelin: u64 = 0x1FC0_0000_0002_8407; // MO_TRANSPORT high + entry 164871
        let mut body = Vec::new();
        body.extend_from_slice(&MOVEMENT_FLAG_ON_TRANSPORT.to_le_bytes()); // flags
        body.extend_from_slice(&123_456_u32.to_le_bytes()); // client time
        for world in [2050.0_f32, 242.0, 99.0, 1.5] {
            body.extend_from_slice(&world.to_le_bytes()); // position + orientation
        }
        body.extend_from_slice(&zeppelin.to_le_bytes()); // RAW transport guid
        for deck in [1.0_f32, 2.0, 3.0, 0.5] {
            body.extend_from_slice(&deck.to_le_bytes()); // deck offset + facing
        }
        body.extend_from_slice(&0_f32.to_le_bytes()); // fall time

        // Act
        let info = read_movement_info(&mut body.as_slice()).expect("the reference layout parses");

        // Assert: the deck guid survives intact (the dependency's parser garbled it).
        let transport = info.transport.expect("aboard");
        assert_eq!(transport.guid, zeppelin);
        assert!((transport.pos.x - 1.0).abs() < f32::EPSILON);
        assert!((transport.orientation - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn movement_info_round_trips() {
        // Arrange
        let mut body = Vec::new();
        body.extend_from_slice(&(MOVEMENT_FLAG_ON_TRANSPORT | MOVEMENT_FLAG_JUMPING).to_le_bytes());
        body.extend_from_slice(&77_u32.to_le_bytes());
        for v in [1.0_f32, 2.0, 3.0, 0.25] {
            body.extend_from_slice(&v.to_le_bytes());
        }
        body.extend_from_slice(&42_u64.to_le_bytes());
        for v in [4.0_f32, 5.0, 6.0, 0.75] {
            body.extend_from_slice(&v.to_le_bytes());
        }
        body.extend_from_slice(&100_u32.to_le_bytes()); // fall time — a uint32 millisecond count
        for v in [7.0_f32, 0.6, 0.8, 9.0] {
            body.extend_from_slice(&v.to_le_bytes()); // jump block
        }

        // Act
        let info = read_movement_info(&mut body.as_slice()).expect("parses");
        let mut out = Vec::new();
        info.write(&mut out);

        // Assert
        assert_eq!(out, body, "write is the exact inverse of read");
    }

    /// `MovementInfo::fallTime` is a `uint32` millisecond counter — `data >> fallTime` /
    /// `data << fallTime` on a `uint32 fallTime;` member — not a float. The dependency types the
    /// slot `f32`, so this pins that the wire layer still reads the INTEGER out of those four
    /// bytes and writes the same integer back: a 3,000,000 ms fall reads as 3,000,000, and its
    /// four bytes are `c0 c6 2d 00`, which as an `f32` would be the denormal 4.2e-39.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `MovementInfo::Read` / `MovementInfo::Write`;
    /// classic/src/game/Entities/Object.h `MovementInfo::fallTime`
    #[test]
    fn fall_time_is_the_uint32_millisecond_counter_the_reference_sends() {
        // Arrange: a long fall — MOVEMENT_FLAG_SWIMMING is set so the slot is preceded by the pitch, proving the
        // reader lands on the right four bytes.
        const FELL_FOR_MS: u32 = 3_000_000;
        let mut body = Vec::new();
        body.extend_from_slice(&MOVEMENT_FLAG_SWIMMING.to_le_bytes());
        body.extend_from_slice(&7_u32.to_le_bytes()); // client time
        for v in [1.0_f32, 2.0, 3.0, 0.25] {
            body.extend_from_slice(&v.to_le_bytes()); // position + orientation
        }
        body.extend_from_slice(&(-0.5_f32).to_le_bytes()); // swim pitch
        body.extend_from_slice(&FELL_FOR_MS.to_le_bytes());

        // Act
        let info = read_movement_info(&mut body.as_slice()).expect("parses");
        let mut out = Vec::new();
        info.write(&mut out);

        // Assert
        assert_eq!(
            info.fall_time, FELL_FOR_MS,
            "the field is a millisecond count, read as the integer it is",
        );
        assert_eq!(
            body.get(body.len() - 4..),
            Some(&[0xC0_u8, 0xC6, 0x2D, 0x00][..]),
            "3,000,000 ms is `c0 c6 2d 00` little-endian",
        );
        assert_eq!(out, body, "and it goes back out byte-for-byte");
    }

    #[test]
    fn packed_guids_skip_zero_bytes() {
        // Arrange / Act
        let mut out = Vec::new();
        write_packed_guid(0x1FC0_0000_0002_8407, &mut out);

        // Assert: mask names bytes 0,1,2,6,7; the tail carries exactly those.
        assert_eq!(out, vec![0xC7, 0x07, 0x84, 0x02, 0xC0, 0x1F]);
    }

    #[test]
    fn set_faction_atwar_reads_a_u32_index_and_u8_flag() {
        // Arrange: the reference body is a 4-byte reputation list index, then a 1-byte flag —
        // not the typed crate's u16 Faction enum.
        let mut body = 63_u32.to_le_bytes().to_vec();
        body.push(0x01);

        // Act
        let toggle =
            read_faction_toggle(SET_FACTION_ATWAR, &body).expect("reference layout parses");

        // Assert
        assert!(matches!(
            toggle,
            FactionToggle::AtWar {
                list_index: 63,
                at_war: true
            }
        ));
    }

    #[test]
    fn set_watched_faction_reads_a_signed_i32_list_index() {
        // Arrange: the real client's 4-byte bodies — a pinned reputation list index, and the
        // `-1` sentinel that clears the bar. The typed crate asserts a 2-byte body here, so a
        // real send never reached the handler before this opcode was parsed in the wire layer.
        let pinned = 21_i32.to_le_bytes();
        let cleared = (-1_i32).to_le_bytes();

        // Act
        let pinned = read_faction_toggle(SET_WATCHED_FACTION, &pinned)
            .expect("reference layout parses a 4-byte body");
        let cleared = read_faction_toggle(SET_WATCHED_FACTION, &cleared)
            .expect("reference layout parses the clear sentinel");

        // Assert
        assert!(matches!(pinned, FactionToggle::Watched { list_index: 21 }));
        assert!(matches!(cleared, FactionToggle::Watched { list_index: -1 }));
    }

    /// `MSG_QUEST_PUSH_RESULT`'s message is a plain `uint8` upstream reads and never inspects
    /// (`recvPacket >> guid >> msg;` … `data << uint8(msg)`), so every byte survives the round
    /// trip — including the `DECLINE_QUEST` the real client sends and the out-of-range values
    /// `QuestShareMessages` does not name.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestPushResult`
    #[test]
    fn quest_push_result_relays_any_message_byte() {
        // Arrange: the reference body — 8-byte guid, then the message byte. 3 is the
        // `DECLINE_QUEST` the stock client sends; 9 is one past the last `QuestShareMessages`
        // value and 0xFF is the far end of the range, both of which upstream still relays.
        let mut declined = 0x2A_u64.to_le_bytes().to_vec();
        declined.push(3);
        let mut past_end = 0x2A_u64.to_le_bytes().to_vec();
        past_end.push(9);
        let mut saturated = 0x2A_u64.to_le_bytes().to_vec();
        saturated.push(0xFF);

        // Act
        let declined =
            server::quest_log::read_quest_push_result(&declined).expect("reference layout parses");
        let past_end =
            server::quest_log::read_quest_push_result(&past_end).expect("reference layout parses");
        let saturated =
            server::quest_log::read_quest_push_result(&saturated).expect("reference layout parses");

        // Assert
        assert_eq!(declined.subject, 0x2A);
        assert_eq!(declined.message, 3);
        assert_eq!(
            past_end.message, 9,
            "upstream never constrains the byte to QuestShareMessages",
        );
        assert_eq!(saturated.message, 0xFF);
    }

    /// The three notice opcodes this module still names, transcribed a second time from
    /// `Opcodes.h`.
    ///
    /// Their bodies moved to `wire::server::notices` with the builders; the NUMBERS stay pinned
    /// here as well because a builder cannot check its own opcode against the oracle.
    #[test]
    fn the_single_scalar_notice_opcodes_keep_their_oracle_numbers() {
        assert_eq!(SMSG_OPEN_CONTAINER, 0x0113, "Opcodes.h:313");
        assert_eq!(SMSG_UPDATE_INSTANCE_OWNERSHIP, 0x032B, "Opcodes.h:849");
        assert_eq!(SMSG_UPDATE_LAST_INSTANCE, 0x0320, "Opcodes.h:838");
    }

    #[test]
    fn pet_spell_autocast_reads_a_plain_flag_byte() {
        // Arrange: `guid + u32 spellid + u8 state`, with a flag byte the typed crate's
        // `read_bool_u8` panics on.
        let mut autocast = 0x2A_u64.to_le_bytes().to_vec();
        autocast.extend_from_slice(&1_243_u32.to_le_bytes());
        autocast.push(0xFF);

        // Act
        let autocast =
            read_bool_flag_message(PET_SPELL_AUTOCAST, &autocast).expect("reference layout parses");

        // Assert
        match autocast {
            Some(ClientPacket::PetSpellAutocast { pet, spell, enable }) => {
                assert_eq!(pet, 0x2A);
                assert_eq!(spell, 1_243);
                assert!(enable, "upstream applies `state != 0`");
            }
            other => panic!("expected a PetSpellAutocast, got {other:?}"),
        }
    }

    /// `CMSG_LOOT` is one FULL eight-byte guid — `recv_data >> lguid`, not a packed read.
    ///
    /// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode` (:94-95)
    #[test]
    fn cmsg_loot_reads_one_full_eight_byte_guid() {
        let body = 0xF130_0000_0000_0099_u64.to_le_bytes();

        let parsed = super::single_guid_packet(u32::from(CMSG_LOOT), &body)
            .expect("CMSG_LOOT is a single-guid opcode")
            .expect("the eight-byte body parses");

        assert!(
            matches!(
                parsed,
                ClientPacket::Loot {
                    target: 0xF130_0000_0000_0099
                }
            ),
            "expected a Loot for the whole guid, got {parsed:?}"
        );
        // A packed read would have stopped after the mask byte and one octet.
        assert!(
            super::single_guid_packet(u32::from(CMSG_LOOT), &body[..7]).is_some_and(|r| r.is_err()),
            "seven bytes is not a full guid"
        );
    }

    #[test]
    fn toggle_pvp_uses_the_body_size_as_its_discriminant() {
        // Arrange + Act: upstream sets the status explicitly only for a 1-byte body; the empty
        // body the stock client sends, and any longer one, are the toggle form. The typed model
        // returns `InvalidSize` for the last of these.
        let explicit = read_bool_flag_message(TOGGLE_PVP, &[0x02]).expect("the 1-byte form parses");
        let empty = read_bool_flag_message(TOGGLE_PVP, &[]).expect("the empty toggle form parses");
        let long =
            read_bool_flag_message(TOGGLE_PVP, &[0x00, 0x00]).expect("an oversized body toggles");

        // Assert
        let set = |parsed| match parsed {
            Some(ClientPacket::TogglePvp { enable }) => enable,
            other => panic!("expected a TogglePvp, got {other:?}"),
        };
        assert_eq!(
            set(explicit),
            Some(true),
            "upstream reads the lone byte as the new status, `!= 0`"
        );
        assert_eq!(set(empty), None, "no byte means toggle");
        assert_eq!(set(long), None, "any size but 1 means toggle");
    }

    /// A `MovementInfo` block in the reference layout, with the 1.12 `ONTRANSPORT` bit
    /// (`0x0200_0000`) set so the transport block is present — the exact shape the dependency's
    /// model mis-reads. upstream: classic/src/game/Entities/Unit.cpp `MovementInfo::Read`.
    fn boarding_movement_bytes() -> Vec<u8> {
        let mut movement = Vec::new();
        movement.extend_from_slice(&MOVEMENT_FLAG_ON_TRANSPORT.to_le_bytes());
        movement.extend_from_slice(&123_456_u32.to_le_bytes()); // client time
        for world in [2050.0_f32, 242.0, 99.0, 1.5] {
            movement.extend_from_slice(&world.to_le_bytes());
        }
        movement.extend_from_slice(&0x1FC0_0000_0002_8407_u64.to_le_bytes()); // RAW transport guid
        for deck in [1.0_f32, 2.0, 3.0, 0.5] {
            movement.extend_from_slice(&deck.to_le_bytes());
        }
        movement.extend_from_slice(&0_f32.to_le_bytes()); // fall time
        movement
    }

    /// The three `HandleMoveFlagChangeOpcode` ACKs share one body: `guid (raw u64) + u32 counter +
    /// MovementInfo + u32 isApplied`. The opcode numbers are read straight off `Opcodes.h`
    /// (`CMSG_MOVE_HOVER_ACK = 0x0F6` :284, `CMSG_MOVE_FEATHER_FALL_ACK = 0x2CF` :757,
    /// `CMSG_MOVE_WATER_WALK_ACK = 0x2D0` :758), so a wrong constant fails here.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoveFlagChangeOpcode`
    #[test]
    fn move_flag_change_acks_parse_the_reference_layout() {
        for opcode in [0x00F6_u32, 0x02CF, 0x02D0] {
            // Arrange
            let movement = boarding_movement_bytes();
            let mut body = 0x2A_u64.to_le_bytes().to_vec();
            body.extend_from_slice(&7_u32.to_le_bytes()); // counter
            body.extend_from_slice(&movement);
            body.extend_from_slice(&1_u32.to_le_bytes()); // isApplied

            // Act
            let parsed = read_movement_ack(opcode, &body).expect("the reference layout parses");

            // Assert: claimed by the wire layer, with the transport guid intact and the exact
            // MovementInfo slice captured for the verbatim relay.
            let packet = parsed
                .unwrap_or_else(|| panic!("opcode {opcode:#06X} must be parsed by the wire layer"));
            assert_eq!(
                packet.opcode, opcode,
                "the packet names the opcode it arrived as"
            );
            assert_eq!(
                packet.movement_bytes, movement,
                "the relay forwards these bytes"
            );
            // The guid, the counter and `isApplied` are read to advance the cursor and dropped —
            // what matters is that the `MovementInfo` behind them lands intact.
            let transport = packet.info.transport.expect("aboard");
            assert_eq!(transport.guid, 0x1FC0_0000_0002_8407);
            assert!(packet.new_speed.is_none(), "a flag ACK carries no speed");
        }
    }

    /// `CMSG_MOVE_FALL_RESET = 0x2CA` (`Opcodes.h:752`) is a bare `MovementInfo`, read by the same
    /// `HandleMovementOpcodes` as every other movement packet.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMovementOpcodes`
    #[test]
    fn fall_reset_is_a_wire_parsed_movement_opcode() {
        // Arrange
        let movement = boarding_movement_bytes();

        // Act
        let claimed = is_movement_opcode(0x02CA);
        let info = read_movement_info(&mut movement.as_slice()).expect("reference layout parses");

        // Assert
        assert!(
            claimed,
            "0x02CA must be parsed by this crate: its MovementInfo carries the ONTRANSPORT block \
             the dependency mis-reads",
        );
        // A bare `MovementInfo`, so the whole body is the movement block and its transport tail
        // survives the read.
        assert_eq!(info.transport.expect("aboard").guid, 0x1FC0_0000_0002_8407);
    }

    /// `CMSG_FORCE_MOVE_ROOT_ACK = 0xE9` / `_UNROOT_ACK = 0xEB` keep the guid they acknowledge for:
    /// the handler drops an ACK naming any unit but the mover. Every other ACK leaves it unset.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoveRootAck` (`recv_data >> guid; … if (mover->GetObjectGuid() !=
    /// guid) return;`)
    #[test]
    fn root_acks_keep_the_guid_they_acknowledge_for() {
        // Arrange: guid, counter, movement block.
        let movement = boarding_movement_bytes();
        let mut body = 0xF130_0000_0000_002A_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&7_u32.to_le_bytes());
        body.extend_from_slice(&movement);

        for opcode in [0x00E9, 0x00EB] {
            // Act
            let packet = read_movement_ack(opcode, &body)
                .expect("the reference layout parses")
                .expect("a root ACK is a wire-parsed movement opcode");

            // Assert
            assert_eq!(packet.acked_mover, Some(0xF130_0000_0000_002A));
            assert_eq!(packet.movement_bytes, movement);
        }
        let knock_back = read_movement_ack(0x00F0, &body)
            .expect("the reference layout parses")
            .expect("a knock-back ACK is a wire-parsed movement opcode");
        assert_eq!(
            knock_back.acked_mover, None,
            "only the root ACKs are guid-checked"
        );
    }

    /// `CMSG_MOVE_NOT_ACTIVE_MOVER = 0x2D1` (`Opcodes.h:759`) is a PLAIN 8-byte guid (not packed)
    /// followed by a `MovementInfo` — no counter.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoveNotActiveMoverOpcode`
    #[test]
    fn not_active_mover_parses_a_plain_guid_then_movement_info() {
        // Arrange
        let movement = boarding_movement_bytes();
        let mut body = 0xF130_0000_0000_002A_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&movement);

        // Act
        let parsed = read_movement_ack(0x02D1, &body).expect("the reference layout parses");

        // Assert
        let packet = parsed.expect("0x02D1 must be parsed by the wire layer, not the dependency");
        assert_eq!(packet.opcode, 0x02D1);
        assert_eq!(packet.movement_bytes, movement);
        assert_eq!(
            packet.old_mover,
            Some(0xF130_0000_0000_002A),
            "the mover being handed back is a PLAIN eight-byte guid, not packed"
        );
        assert_eq!(
            packet.info.transport.expect("aboard").guid,
            0x1FC0_0000_0002_8407
        );
    }

    /// The session's movement clock: the first movement latches `delay = server - client`, every
    /// later one is `client + delay`, and a ping clears the latch so the next movement re-latches.
    ///
    /// Derivation: `WorldSession::SynchronizeMovement` (WorldSession.cpp:1233-1238) —
    /// `if (m_clientTimeDelay == 0) m_clientTimeDelay = getMSTime() - ctime; stime = ctime +
    /// m_clientTimeDelay + MOVEMENT_PACKET_TIME_DELAY(0)`; `WorldSocket::HandlePing` (:620) calls
    /// `ResetClientTimeDelay()`. First heartbeat ctime 0x1000 arriving at server 0x50000 gives
    /// delay 0x4F000; a second, ctime 0x1064, arriving 30 ms late at 0x50082 still goes out as
    /// 0x50064. After a ping, ctime 0x2000 arriving at 0x60000 re-latches: 0x60000.
    #[test]
    fn movement_time_keeps_the_clients_spacing_until_a_ping() {
        let mut sync = ClientTimeSync::default();
        assert_eq!(sync.synchronize(0x1000, 0x0005_0000), 0x0005_0000);
        assert_eq!(sync.synchronize(0x1064, 0x0005_0082), 0x0005_0064);
        sync.reset();
        assert_eq!(sync.synchronize(0x2000, 0x0006_0000), 0x0006_0000);
        assert_eq!(sync.synchronize(0x2010, 0x0006_0500), 0x0006_0010);

        // The packet form writes the same value into the parsed info AND the relayed time word.
        let mut sync = ClientTimeSync::default();
        let mut bytes = vec![0_u8; MIN_MOVEMENT_INFO_LEN];
        bytes
            .get_mut(4..8)
            .expect("the time word is inside the minimum block")
            .copy_from_slice(&0x1000_u32.to_le_bytes());
        let mut packet = MovementPacket::plain(
            0x00EE,
            MovementInfo {
                timestamp: 0x1000,
                ..MovementInfo::default()
            },
            bytes,
        );
        packet.synchronize_time(&mut sync, 0x0005_0000);
        assert_eq!(packet.info.timestamp, 0x0005_0000);
        assert_eq!(
            packet.movement_bytes.get(4..8),
            Some(&0x0005_0000_u32.to_le_bytes()[..])
        );
    }

    /// The relay frame the three flag ACKs produce, byte-for-byte: `data << guid.WriteAsPacked();
    /// movementInfo.Write(data);` — the packet's guid packed, then the client's `MovementInfo`
    /// with the time slot carrying the SERVER's `stime`, not the sender's `ctime`.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoveFlagChangeOpcode`
    #[test]
    fn move_flag_change_relay_body_matches_the_reference_layout() {
        // Arrange
        let movement = boarding_movement_bytes();
        let mut body = 0x2A_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&7_u32.to_le_bytes());
        body.extend_from_slice(&movement);
        body.extend_from_slice(&0_u32.to_le_bytes());
        let movement_bytes = read_movement_ack(0x00F6, &body)
            .expect("parses")
            .expect("claimed by the wire layer")
            .movement_bytes;

        // Act
        let relay = movement_relay_body_at(0x2A, &movement_bytes, 0x00BC_614E);

        // Assert: packed guid 0x2A = mask 0x01 + one byte, then the MovementInfo with only the
        // 4-byte time word (offset 4 of the block) swapped for the server clock.
        let mut expected = vec![0x01, 0x2A];
        expected.extend_from_slice(&movement);
        expected.splice(2 + 4..2 + 8, 0x00BC_614E_u32.to_le_bytes());
        assert_eq!(relay, expected);
        let time_slot = relay
            .get(2 + 4..2 + 8)
            .expect("the relay carries a time word");
        assert_eq!(
            time_slot,
            0x00BC_614E_u32.to_le_bytes(),
            "the relayed time is the server's stime"
        );
        assert_ne!(
            time_slot,
            123_456_u32.to_le_bytes(),
            "never the sending client's ctime"
        );
    }

    /// `CMSG_BUG` writes CONTENT before type, and `CMSG_PET_CAST_SPELL` ends in a target block.
    ///
    /// The bug form's two strings are both length-prefixed and both NUL-terminated, so a swap
    /// parses cleanly and files every report under the wrong category — nothing downstream can
    /// tell. The lengths are read and discarded on purpose: `ByteBuffer`'s `>> std::string` runs
    /// to the terminator regardless, so a wrong count desynchronises nothing, and the test proves
    /// that by sending counts that do not match the strings.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `HandleBugOpcode` (:583-588),
    /// classic/src/game/Entities/PetHandler.cpp `HandlePetCastSpellOpcode` (:759-762)
    #[tokio::test]
    async fn the_bug_form_writes_content_first_and_the_pet_cast_ends_in_targets() {
        // Arrange: deliberately WRONG length words (99), to show they do not drive the parse.
        let mut body = 1_u32.to_le_bytes().to_vec(); // a suggestion, not a bug
        body.extend_from_slice(&99_u32.to_le_bytes());
        body.extend_from_slice(b"it broke\0");
        body.extend_from_slice(&99_u32.to_le_bytes());
        body.extend_from_slice(b"Quest\0");
        assert_eq!(
            format!("{:?}", read_frame(0x01CA, &body).await),
            "Bug { suggestion: 1, content: \"it broke\", bug_type: \"Quest\" }",
        );

        // CMSG_PET_CAST_SPELL: pet guid, spell, then a TARGET_FLAG_UNIT block (0x0002) whose
        // packed guid is one byte of mask plus the non-zero octets.
        let mut body = 0x0000_0000_0000_00C8_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&2_u32.to_le_bytes());
        body.extend_from_slice(&0x0002_u16.to_le_bytes());
        body.extend_from_slice(&[0x01, 0x2A]); // packed guid 0x2A
        let parsed = format!("{:?}", read_frame(0x01F0, &body).await);
        assert!(
            parsed.starts_with("PetCastSpell { pet: 200, spell_id: 2,"),
            "the pet guid and spell must precede the target block: {parsed}",
        );
        assert!(
            parsed.contains("unit: Some(42)"),
            "the target block must be read, not skipped: {parsed}",
        );
    }

    /// The character-select frames, and the bytes that used to fail the whole frame.
    ///
    /// `CMSG_CHAR_CREATE` is the reason the char-select loop was migrated at all: the typed model
    /// parses race, class and gender as CLOSED enums, so a byte outside them made the FRAME
    /// undecodable — which this port had to detect by string-matching the parse error's text and
    /// answer with a single hand-picked code. The reference reads nine plain `uint8`s and lets the
    /// handler judge them, with two DIFFERENT codes (`CHAR_CREATE_FAILED` for an unknown
    /// race/class, `CHAR_CREATE_ERROR` for a gender that is neither 0 nor 1) that a parse failure
    /// cannot tell apart. So the test feeds a race of 200 and a gender of 7 and requires them to
    /// arrive intact.
    ///
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp (:334-345, :528-531, :580-583,
    /// :1151-1155), classic/src/game/Server/WorldSocket.cpp (:579-584)
    #[tokio::test]
    async fn the_character_select_frames_carry_raw_bytes() {
        const GUID: [u8; 8] = [0x0A, 0, 0, 0, 0, 0, 0, 0];

        // CMSG_PING: sequence id, then the client's latency estimate. Distinct values, because
        // the two are trivially transposable and only the second feeds the over-speed filter.
        let mut body = 42_u32.to_le_bytes().to_vec();
        body.extend_from_slice(&123_u32.to_le_bytes());
        assert_eq!(
            format!("{:?}", read_frame(0x01DC, &body).await),
            "Ping { sequence_id: 42, latency: 123 }",
        );

        // CMSG_CHAR_ENUM: nothing at all.
        assert_eq!(format!("{:?}", read_frame(0x0037, &[]).await), "CharEnum");

        // CMSG_CHAR_DELETE and CMSG_PLAYER_LOGIN: a FULL guid each, and NOT the same variant.
        assert_eq!(
            format!("{:?}", read_frame(0x0038, &GUID).await),
            "CharDelete { character: 10 }",
        );
        assert_eq!(
            format!("{:?}", read_frame(0x003D, &GUID).await),
            "PlayerLogin { character: 10 }",
        );

        // CMSG_CHAR_RENAME: guid then the new name.
        let mut body = GUID.to_vec();
        body.extend_from_slice(b"Newname\0");
        assert_eq!(
            format!("{:?}", read_frame(0x02C7, &body).await),
            "CharRename { character: 10, new_name: \"Newname\" }",
        );

        // CMSG_CHAR_CREATE: the name, then NINE bytes in `>>` order. Race 200 and gender 7 are
        // values the typed model refuses; they must reach the handler.
        let mut body = b"Thrall\0".to_vec();
        body.extend_from_slice(&[200, 1, 7, 2, 3, 4, 5, 6, 9]);
        assert_eq!(
            format!("{:?}", read_frame(0x0036, &body).await),
            "CharCreate(CharCreateRequest { name: \"Thrall\", race: 200, class: 1, gender: 7, \
             skin: 2, face: 3, hair_style: 4, hair_color: 5, facial_hair: 6, outfit_id: 9 })",
        );

        // A body one byte short of the nine is an error, not a zero-filled character.
        let mut short = b"Thrall\0".to_vec();
        short.extend_from_slice(&[200, 1, 7, 2, 3, 4, 5, 6]);
        assert!(
            frame_is_refused(0x0036, &short).await,
            "eight appearance bytes is one short of the reference's nine",
        );
    }

    /// `CMSG_SET_ACTION_BUTTON` carries ONE packed word, not a `u16` plus two bytes.
    ///
    /// `ACTION_BUTTON_ACTION(X)` is `X & 0x00FFFFFF` and `ACTION_BUTTON_TYPE(X)` is
    /// `(X & 0xFF000000) >> 24`, so an action id above 65535 lives partly in the third byte. The
    /// typed crate splits the low word from the third byte and hands the caller two fields; this
    /// reader keeps the word whole and lets `world-core` do the reference's own split. The test
    /// value puts distinct bits in all four bytes, so a narrower read loses some of them.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `HandleSetActionButtonOpcode`
    /// (:847-852), classic/src/game/Entities/Player.h (:157-158)
    #[tokio::test]
    async fn an_action_button_is_a_byte_and_one_packed_word() {
        // Arrange: button 7, type 0x81, action 0x123456 — every byte distinct.
        let parsed = read_frame(0x0128, &[7, 0x56, 0x34, 0x12, 0x81]).await;

        // Assert
        assert_eq!(
            format!("{parsed:?}"),
            "SetActionButton { button: 7, packed_data: 2165453910 }",
        );
        // 0x81123456 is that number, and the reference's two macros split it here:
        assert_eq!(0x8112_3456_u32, 2_165_453_910);
        assert_eq!(0x8112_3456_u32 & 0x00FF_FFFF, 0x0012_3456, "the action");
        assert_eq!(0x8112_3456_u32 >> 24, 0x81, "the type");
    }

    /// The batch-5 readers, each against a hand-written frame.
    ///
    /// Every guid here is FULL eight bytes — `recv_data >> guid` on an `ObjectGuid`, never
    /// `ReadPackedGuid`. Field ORDER is what the assertions pin: `CMSG_WRAP_ITEM` writes the
    /// PAPER's bag and slot before the wrapped item's, and `CMSG_STABLE_SWAP_PET` /
    /// `CMSG_MOVE_TIME_SKIPPED` share a shape (guid then word) with unrelated meanings.
    ///
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:94-96, :427-428, :1040-1042,
    /// :1070-1071), classic/src/game/Entities/NPCHandler.cpp (:880-883),
    /// classic/src/game/Entities/QueryHandler.cpp (:145-149),
    /// classic/src/game/Entities/MiscHandler.cpp (:1004-1009, :1031-1032),
    /// classic/src/game/MotionGenerators/MovementHandler.cpp (:266-271, :783-786)
    #[tokio::test]
    async fn the_fixed_layout_readers_keep_their_field_order() {
        const GUID: [u8; 8] = [0x2B, 0x1A, 0x00, 0x5C, 0x04, 0x00, 0x30, 0xF1];
        const GUID_VALUE: u64 = 0xF130_0004_5C00_1A2B;

        // MSG_MOVE_TELEPORT_ACK: guid, counter, time.
        let mut body = GUID.to_vec();
        body.extend_from_slice(&9_u32.to_le_bytes());
        body.extend_from_slice(&1_234_u32.to_le_bytes());
        assert_eq!(
            format!("{:?}", read_frame(0x00C7, &body).await),
            format!("MoveTeleportAck {{ mover: {GUID_VALUE}, counter: 9, time: 1234 }}"),
        );

        // CMSG_READ_ITEM: bag, slot.
        assert_eq!(
            format!("{:?}", read_frame(0x00AD, &[255, 23]).await),
            "ReadItem { bag: 255, slot: 23 }",
        );

        // CMSG_WRAP_ITEM: the PAPER's position first.
        assert_eq!(
            format!("{:?}", read_frame(0x01D3, &[255, 30, 255, 31]).await),
            "WrapItem { gift_bag: 255, gift_slot: 30, item_bag: 255, item_slot: 31 }",
        );

        // CMSG_AUTOEQUIP_ITEM_SLOT: guid then ONE slot byte.
        let mut body = GUID.to_vec();
        body.push(4);
        assert_eq!(
            format!("{:?}", read_frame(0x010F, &body).await),
            format!("AutoEquipItemSlot {{ item: {GUID_VALUE}, destination_slot: 4 }}"),
        );

        // CMSG_STABLE_SWAP_PET and CMSG_MOVE_TIME_SKIPPED: the same shape, different meanings.
        let mut body = GUID.to_vec();
        body.extend_from_slice(&3_u32.to_le_bytes());
        assert_eq!(
            format!("{:?}", read_frame(0x0275, &body).await),
            format!("StableSwapPet {{ stable_master: {GUID_VALUE}, pet_number: 3 }}"),
        );
        assert_eq!(
            format!("{:?}", read_frame(0x02CE, &body).await),
            format!("MoveTimeSkipped {{ mover: {GUID_VALUE}, skipped_ms: 3 }}"),
        );

        // The two item queries take the entry and ignore the trailing guid the client appends.
        let mut body = 12_345_u32.to_le_bytes().to_vec();
        body.extend_from_slice(&GUID);
        assert_eq!(
            format!("{:?}", read_frame(0x0056, &body).await),
            "ItemQuerySingle { entry: 12345 }",
        );
        assert_eq!(
            format!("{:?}", read_frame(0x02C4, &body).await),
            "ItemNameQuery { entry: 12345 }",
        );
        // …and a body with no guid at all still parses, because nothing consumes it.
        assert_eq!(
            format!("{:?}", read_frame(0x0056, &12_345_u32.to_le_bytes()).await),
            "ItemQuerySingle { entry: 12345 }",
        );

        // CMSG_CREATURE_QUERY keeps the guid it is handed, useless though upstream calls it.
        assert_eq!(
            format!("{:?}", read_frame(0x0060, &body).await),
            format!("CreatureQuery {{ entry: 12345, object: {GUID_VALUE} }}"),
        );

        // CMSG_WHOIS: one C-string.
        assert_eq!(
            format!("{:?}", read_frame(0x0064, b"Thrall\0").await),
            "Whois { character: \"Thrall\" }",
        );

        // CMSG_WORLD_TELEPORT: a leading time word nothing uses, then map and four floats. The
        // values are the reference's own worked example, `worldport 469 452 6454 2536 180`.
        let mut body = 999_u32.to_le_bytes().to_vec();
        body.extend_from_slice(&469_u32.to_le_bytes());
        // The reference's own worked example ends in 180 degrees, i.e. pi radians.
        for value in [452.0_f32, 6454.0, 2536.0, std::f32::consts::PI] {
            body.extend_from_slice(&value.to_le_bytes());
        }
        let parsed = read_frame(0x0008, &body).await;
        assert!(
            format!("{parsed:?}").starts_with("WorldTeleport { map: 469, x: 452.0, y: 6454.0"),
            "the leading time word must be skipped, not read as the map: {parsed:?}",
        );
    }

    /// A body one byte short of its layout is an error, not a zero-filled packet.
    ///
    /// A silently zero-filled `MSG_MOVE_TELEPORT_ACK` names guid 0; a zero-filled
    /// `CMSG_AUTOEQUIP_ITEM_SLOT` equips into slot 0, the head.
    #[tokio::test]
    async fn a_truncated_fixed_layout_frame_is_refused() {
        for (opcode, len) in [
            (0x00C7_u32, 15_usize),
            (0x010F, 8),
            (0x0128, 4),
            (0x0275, 11),
        ] {
            assert!(
                frame_is_refused(opcode, &vec![0_u8; len]).await,
                "0x{opcode:04X} accepted a {len}-byte body",
            );
        }
    }

    /// Every single-scalar opcode reaches its own variant, reading its own WIDTH.
    ///
    /// The numbers are a second transcription of `Opcodes.h`, not a read-back of
    /// `crate::opcodes`. The body is `01 02 03 04 05 06 07 08`, so the value a variant carries
    /// says which table read it: `0x0403_0201` for the `u32` group, `0x0807_0605_0403_0201` for
    /// the guid group, `0x01` for the byte group.
    ///
    /// upstream: classic/src/game/Server/Opcodes.h (:218, :292, :295, :296, :314, :341, :355,
    /// :518, :538, :552, :560, :587, :631, :672, :696, :741) and
    /// classic/src/game/Entities/MiscHandler.cpp `HandleInspectHonorStatsOpcode` (:942)
    #[test]
    fn every_single_scalar_opcode_reads_its_own_width() {
        // Arrange
        const BODY: &[u8] = &[1, 2, 3, 4, 5, 6, 7, 8];
        const WORD: u32 = 0x0403_0201;
        const GUID: u64 = 0x0807_0605_0403_0201;
        let word: &[(u32, ClientPacket)] = &[
            (0x00B4, ClientPacket::AreaTrigger { trigger_id: WORD }),
            (0x00FE, ClientPacket::TutorialFlag { flag: WORD }),
            (
                0x0101,
                ClientPacket::StandStateChange {
                    animation_state: WORD,
                },
            ),
            (0x0102, ClientPacket::Emote { emote: WORD }),
            (0x012F, ClientPacket::CancelCast { spell: WORD }),
            (0x01E0, ClientPacket::SetSheathed { sheathed: WORD }),
            (0x01F4, ClientPacket::ZoneUpdate { zone: WORD }),
            (0x0202, ClientPacket::UnlearnSkill { skill: WORD }),
            (0x020A, ClientPacket::RequestAccountData { data_type: WORD }),
        ];
        let guid: &[(u32, ClientPacket)] = &[
            (0x0114, ClientPacket::Inspect { target: GUID }),
            (0x013D, ClientPacket::SetSelection { target: GUID }),
            (0x0225, ClientPacket::ChatIgnored { whisperer: GUID }),
            (0x0292, ClientPacket::MeetingStoneJoin { stone: GUID }),
        ];
        let byte: &[(u32, ClientPacket)] = &[
            (0x027A, ClientPacket::FarSight { operation: 1 }),
            (0x02BF, ClientPacket::SetActionBarToggles { action_bar: 1 }),
        ];

        // Act / Assert
        for (group, rows, read) in [
            (
                "u32",
                word,
                super::single_u32_packet as fn(u32, &[u8]) -> Option<std::io::Result<ClientPacket>>,
            ),
            ("guid", guid, super::single_guid_packet),
            ("u8", byte, super::single_u8_packet),
        ] {
            for (opcode, want) in rows {
                let got = read(*opcode, BODY)
                    .unwrap_or_else(|| panic!("0x{opcode:04X} is missing from the {group} table"))
                    .expect("the body is long enough for any of the three widths");
                assert_eq!(
                    format!("{got:?}"),
                    format!("{want:?}"),
                    "0x{opcode:04X} did not read as a {group}",
                );
            }
        }

        // MSG_INSPECT_HONOR_STATS is bidirectional, so its constant is a `ServerOpcode` and it
        // cannot sit in the client-keyed guid table; it must still not be picked up by any of
        // them, or it would be read twice.
        for read in [
            super::single_u32_packet as fn(u32, &[u8]) -> Option<std::io::Result<ClientPacket>>,
            super::single_guid_packet,
            super::single_u8_packet,
        ] {
            assert!(read(0x02D6, BODY).is_none());
        }

        // A body one byte short of the width is an error, not a truncated value.
        assert!(
            super::single_guid_packet(0x0114, BODY.get(..7).expect("BODY is eight bytes"))
                .expect("the opcode is in the guid table")
                .is_err(),
            "a seven-byte body must not read as a guid",
        );
    }

    /// The fifteen empty-bodied opcodes each reach their own variant, and nothing else does.
    ///
    /// The numbers are transcribed from `Opcodes.h` a second time rather than read back out of
    /// `crate::opcodes`, so a constant edited to the wrong value fails here instead of quietly
    /// routing `/played` into the raid-info handler. Both packets would be well-formed; only the
    /// player would notice.
    ///
    /// upstream: classic/src/game/Server/Opcodes.h (:258, :289, :290, :293, :294, :407, :498,
    /// :659, :671, :705, :729, :735, :736, :755, :835)
    #[test]
    fn every_empty_bodied_opcode_reaches_its_own_variant() {
        // Arrange
        let pairs: &[(u32, &str)] = &[
            (0x00DC, "MoveWorldportAck"),
            (0x00FB, "NextCinematicCamera"),
            (0x00FC, "CompleteCinematic"),
            (0x00FF, "TutorialClear"),
            (0x0100, "TutorialReset"),
            (0x0171, "MountSpecialAnim"),
            (0x01CC, "PlayedTime"),
            (0x026D, "CancelAutoRepeatSpell"),
            (0x0279, "RequestPetInfo"),
            (0x029B, "CancelGrowthAura"),
            (0x02B3, "SelfRes"),
            (0x02B9, "ToggleHelm"),
            (0x02BA, "ToggleCloak"),
            (0x02CD, "RequestRaidInfo"),
            (0x031D, "ResetInstances"),
        ];

        // Act / Assert
        for &(opcode, name) in pairs {
            let packet = super::empty_body_packet(opcode)
                .unwrap_or_else(|| panic!("0x{opcode:04X} should be the empty-bodied {name}"));
            assert_eq!(
                format!("{packet:?}"),
                name,
                "0x{opcode:04X} reached the wrong variant"
            );
        }

        // A number in the same neighbourhood that is NOT empty-bodied must fall through to the
        // ordinary parse path: `CMSG_TUTORIAL_FLAG` (0x0FE) sits between the two tutorial opcodes
        // and carries a `u32`.
        assert!(
            super::empty_body_packet(0x00FE).is_none(),
            "0x0FE has a body"
        );
        assert!(super::empty_body_packet(0x0000).is_none());
    }

    /// The same builder assembles the packed-guid-only spline toggles and the packed-guid + move
    /// counter forms; neither carries a `MovementInfo`, so neither gets a timestamp written into it.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetHover` / `Unit::SetWaterWalk`
    #[test]
    fn a_body_too_short_for_a_movement_block_is_relayed_untouched() {
        // Arrange / Act
        let hover = movement_relay_body_at(0x2A, &[], 0x00BC_614E);
        let counter = movement_relay_body_at(0x2A, &7_u32.to_le_bytes(), 0x00BC_614E);

        // Assert
        assert_eq!(hover, vec![0x01, 0x2A]);
        assert_eq!(counter, vec![0x01, 0x2A, 7, 0, 0, 0]);
    }

    /// The clock the relay stamps with is monotonic and shared process-wide — every observer of
    /// every mover reads one epoch, which is the whole point of the substitution.
    ///
    /// upstream: classic/src/shared/Util/Timer.h `WorldTimer::getMSTime`
    #[test]
    fn the_server_clock_is_monotonic() {
        // Arrange
        start_application_clock();

        // Act
        let first = server_ms_time();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = server_ms_time();

        // Assert
        assert!(second >= first, "{second} < {first}");
        assert!(
            second.saturating_sub(first) < 60_000,
            "the epoch is process start, not the unix epoch: {second}"
        );
    }

    /// A keyed client/server header-cipher pair over one shared session key, so a test can encrypt
    /// a client frame exactly as the real client does and hand it to [`read_client_message`]. Both
    /// halves are `HeaderCrypto::new(session_key)`, so the proofs only have to agree.
    /// Reads one client frame the way the server does: an encrypted 6-byte header, then the
    /// body, through a matched cipher pair.
    async fn read_frame(opcode: u32, body: &[u8]) -> ClientPacket {
        let (mut client, mut server) = keyed_header_ciphers();
        let size = u16::try_from(body.len() + 4).expect("a test frame fits a u16");
        let mut frame = client.encrypt_client_header(size, opcode).to_vec();
        frame.extend_from_slice(body);
        read_client_message(&mut frame.as_slice(), server.decrypter())
            .await
            .unwrap_or_else(|err| panic!("0x{opcode:04X} did not parse: {err}"))
    }

    /// Whether one client frame is REFUSED — the truncation half of [`read_frame`].
    async fn frame_is_refused(opcode: u32, body: &[u8]) -> bool {
        let (mut client, mut server) = keyed_header_ciphers();
        let size = u16::try_from(body.len() + 4).expect("a test frame fits a u16");
        let mut frame = client.encrypt_client_header(size, opcode).to_vec();
        frame.extend_from_slice(body);
        read_client_message(&mut frame.as_slice(), server.decrypter())
            .await
            .is_err()
    }

    fn keyed_header_ciphers() -> (
        wow_srp::vanilla_header::HeaderCrypto,
        wow_srp::vanilla_header::HeaderCrypto,
    ) {
        use wow_srp::normalized_string::NormalizedString;
        use wow_srp::vanilla_header::ProofSeed;

        let session_key = [0x5A_u8; 40];
        let username = NormalizedString::new("TESTER").expect("an ASCII name normalizes");
        let server_seed = ProofSeed::new();
        let server_seed_value = server_seed.seed();
        let client_seed = ProofSeed::new();
        let client_seed_value = client_seed.seed();
        let (client_proof, client) =
            client_seed.into_client_header_crypto(&username, session_key, server_seed_value);
        let server = server_seed
            .into_server_header_crypto(&username, session_key, client_proof, client_seed_value)
            .expect("both halves derive the same proof from one session key");
        (client, server)
    }

    /// `0x0274 CMSG_STABLE_REVIVE_PET` must be READ AND DROPPED, not left to the typed parser.
    ///
    /// The dependency's vanilla `ClientOpcodeMessage` has no `0x0274` arm, so before this the frame
    /// fell through to `tokio_read_unencrypted`, which cannot name the opcode and errors — the
    /// session logged `skipping unparsable in-world packet` on every click of the stable UI's
    /// revive button. The reference's handler is a stub whose entire body is
    /// `DEBUG_LOG("HandleStableRevivePet: Not implemented")`: it reads nothing off the packet,
    /// changes no state and sends no reply. So the faithful port consumes the frame and produces
    /// nothing — which is what [`ClientPacket::Ignored`] means to the in-world loop.
    ///
    /// This is the real path: a client-encrypted 6-byte header plus body, read back through the
    /// server's decrypter. Mutation-checked: delete the `CMSG_STABLE_REVIVE_PET` arm from
    /// `read_client_message` and this test fails (the read errors instead of returning).
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp:872
    /// `WorldSession::HandleStableRevivePet`; classic/src/game/Server/Opcodes.cpp:656 (`0x274`,
    /// `STATUS_LOGGEDIN`)
    #[tokio::test]
    async fn a_stable_revive_pet_frame_is_read_and_dropped() {
        // Arrange: the real client body — an 8-byte stable-master guid the reference never reads.
        let (mut client, mut server) = keyed_header_ciphers();
        let body = 0x0000_0000_DEAD_BEEF_u64.to_le_bytes();
        let size = u16::try_from(body.len() + 2).expect("a 10-byte frame fits a u16");
        let mut frame = client
            .encrypt_client_header(size, u32::from(CMSG_STABLE_REVIVE_PET))
            .to_vec();
        frame.extend_from_slice(&body);

        // Act
        let message = read_client_message(&mut frame.as_slice(), server.decrypter())
            .await
            .expect("the stable-revive frame is consumed, never handed to the typed parser");

        // Assert: consumed and named, with nothing for the dispatch to act on. Matching the
        // exact variant (rather than just "no typed message") is what keeps this honest — a
        // `Legacy` arm would also carry no wire-native payload, but it would mean the frame
        // reached the dependency's parser, which is the bug this test exists for.
        assert!(
            matches!(
                message,
                ClientPacket::Ignored {
                    opcode: CMSG_STABLE_REVIVE_PET
                }
            ),
            "the reference's handler reads nothing and replies nothing: {message:?}"
        );
        assert!(message.movement_bytes().is_none());
    }

    /// The number itself, transcribed a second time from the oracle. `0x0274` sits between
    /// `SMSG_STABLE_RESULT` (`0x273`) and `CMSG_STABLE_SWAP_PET` (`0x275`) — an off-by-one would
    /// silently swallow the swap, which is a real handler.
    ///
    /// upstream: classic/src/game/Server/Opcodes.h:666
    #[test]
    fn the_stable_revive_opcode_is_the_oracle_number() {
        assert_eq!(CMSG_STABLE_REVIVE_PET, 0x0274, "Opcodes.h:666");
    }

    /// `0x005A CMSG_PAGE_TEXT_QUERY` arrives in TWO sizes, and the 12-byte one is the size that
    /// matters: the client appends the source object's guid when the page came from an item, so
    /// every readable item — quest notes, letters, books, scrolls — sends 12 bytes, and every
    /// page-bearing gameobject does too.
    ///
    /// The dependency asserts `body_size == 4` (`cmsg_page_text_query.rs:21`) and fails
    /// `InvalidSize` on the long form, so the frame was dropped at
    /// `skipping unparsable in-world packet` and no page ever came back. That is support #11 and
    /// #111: `SMSG_READ_ITEM_OK` goes out, the client asks for the page, we say nothing, and the
    /// note simply never opens — no error, no disconnect, nothing.
    ///
    /// The reference tolerates the tail by never reading it (`recv_data >> pageID` and stop);
    /// vmangos reads it explicitly and cites the client binary for the layout
    /// (`src/game/Server/Packets/Query.cpp:21` — "optional, see 5875 at 0x0056485D").
    ///
    /// Both forms go through the real path here: a client-encrypted 6-byte header plus body, read
    /// back through the server's decrypter. Mutation-checked: delete the `PAGE_TEXT_QUERY` arm from
    /// `read_client_message` and the 12-byte case fails while the 4-byte case still passes on the
    /// typed fallback — which is exactly the asymmetry that hid this bug.
    ///
    /// upstream: classic/src/game/Entities/QueryHandler.cpp:375
    /// `WorldSession::HandlePageTextQueryOpcode`
    #[tokio::test]
    async fn a_page_text_query_parses_with_or_without_the_trailing_object_guid() {
        // Arrange: page 2458 is Verdant Note's letter (item 9581), the ticket's reproduction.
        let short = 2458_u32.to_le_bytes().to_vec();
        let mut long = short.clone();
        long.extend_from_slice(&0x0000_0000_0032_5F71_u64.to_le_bytes());
        assert_eq!(long.len(), 12, "pageID plus an 8-byte object guid");

        for body in [short, long] {
            let expected_len = body.len();

            // Act
            let (mut client, mut server) = keyed_header_ciphers();
            // The header size covers the 4-byte opcode plus the body.
            let size = u16::try_from(body.len() + 4).expect("the frame fits a u16");
            let mut frame = client.encrypt_client_header(size, PAGE_TEXT_QUERY).to_vec();
            frame.extend_from_slice(&body);
            let message = read_client_message(&mut frame.as_slice(), server.decrypter())
                .await
                .unwrap_or_else(|err| {
                    panic!("a {expected_len}-byte page query is a real client frame: {err}")
                });

            // Assert
            assert!(
                matches!(message, ClientPacket::PageTextQuery { page_id: 2458 }),
                "a {expected_len}-byte body yields page 2458, not {message:?}"
            );
        }
    }

    /// The melee handshake leaves the parser typed, not on the legacy fallback.
    ///
    /// Both halves go through the real framed path. Mutation-checked: delete either arm from
    /// `read_client_message` and the matching case fails, while every gameplay test stays green —
    /// the typed fallback reaches the same `map.attack` call, so nothing else would notice.
    ///
    /// upstream: classic/src/game/Combat/CombatHandler.cpp `WorldSession::HandleAttackSwingOpcode`
    /// (:26-29) — `ObjectGuid guid; recv_data >> guid;` — and `HandleAttackStopOpcode` (:59-62),
    /// whose whole signature is `WorldPacket& /*recv_data*/`.
    #[tokio::test]
    async fn the_melee_handshake_parses_as_a_wire_packet() {
        // Arrange: a creature guid whose high octets are set, so a packed read would mangle it.
        const ATTACK_SWING: u32 = 0x0141;
        const ATTACK_STOP: u32 = 0x0142;
        let victim: u64 = 0xF130_0004_5C00_1A2B;

        // Act / Assert: the swing carries the full eight bytes through untouched.
        let (mut client, mut server) = keyed_header_ciphers();
        let mut frame = client.encrypt_client_header(12, ATTACK_SWING).to_vec();
        frame.extend_from_slice(&victim.to_le_bytes());
        let swing = read_client_message(&mut frame.as_slice(), server.decrypter())
            .await
            .expect("a swing is a real client frame");
        assert!(
            matches!(swing, ClientPacket::AttackSwing { victim: v } if v == victim),
            "the swing must reach world-core as a wire packet, got {swing:?}"
        );

        // ...and the stop is accepted on its opcode alone.
        let (mut client, mut server) = keyed_header_ciphers();
        let frame = client.encrypt_client_header(4, ATTACK_STOP).to_vec();
        let stop = read_client_message(&mut frame.as_slice(), server.decrypter())
            .await
            .expect("an empty-bodied stop is a real client frame");
        assert!(
            matches!(stop, ClientPacket::AttackStop),
            "got {stop:?} for a bodiless CMSG_ATTACKSTOP"
        );
    }

    /// A swing body too short for a guid is refused rather than read as a partial one. The
    /// reference's `recv_data >> guid` on a short packet is a stream error, not a zero guid.
    #[tokio::test]
    async fn a_swing_shorter_than_a_guid_is_refused() {
        const ATTACK_SWING: u32 = 0x0141;
        let (mut client, mut server) = keyed_header_ciphers();
        let mut frame = client.encrypt_client_header(8, ATTACK_SWING).to_vec();
        frame.extend_from_slice(&[0x2B, 0x1A, 0x00, 0x5C]);

        let result = read_client_message(&mut frame.as_slice(), server.decrypter()).await;

        assert!(
            result.is_err(),
            "four bytes cannot carry a victim guid: {result:?}"
        );
    }

    /// A body too short to hold the id is still an error — the lenient arm ignores a TAIL, it does
    /// not invent a page. Without this, `read_page_text_query` could return `Ok(0)` on an empty
    /// body and every malformed frame would query page 0.
    #[tokio::test]
    async fn a_page_text_query_shorter_than_its_id_is_refused() {
        let (mut client, mut server) = keyed_header_ciphers();
        let body = [0x9A_u8, 0x09];
        let mut frame = client.encrypt_client_header(6, PAGE_TEXT_QUERY).to_vec();
        frame.extend_from_slice(&body);

        let result = read_client_message(&mut frame.as_slice(), server.decrypter()).await;

        assert!(
            result.is_err(),
            "two bytes cannot carry a u32 pageID: {result:?}"
        );
    }

    /// The number itself, transcribed a second time from the oracle. `0x005A` sits between
    /// `CMSG_ITEM_QUERY_SINGLE` (`0x056`) and `SMSG_PAGE_TEXT_QUERY_RESPONSE` (`0x05B`) — an
    /// off-by-one would hand this lenient parse to a different opcode's frames.
    ///
    /// upstream: classic/src/game/Server/Opcodes.h:128
    #[test]
    fn the_page_text_query_opcode_is_the_oracle_number() {
        assert_eq!(PAGE_TEXT_QUERY, 0x005A, "Opcodes.h:128");
        assert_eq!(
            SMSG_PAGE_TEXT_QUERY_RESPONSE, 0x005B,
            "the reply sits directly after it"
        );
    }

    #[test]
    fn set_faction_inactive_reads_the_clear_flag() {
        // Arrange
        let mut body = 5_u32.to_le_bytes().to_vec();
        body.push(0x00);

        // Act
        let toggle =
            read_faction_toggle(SET_FACTION_INACTIVE, &body).expect("reference layout parses");

        // Assert
        assert!(matches!(
            toggle,
            FactionToggle::Inactive {
                list_index: 5,
                inactive: false
            }
        ));
    }
}
