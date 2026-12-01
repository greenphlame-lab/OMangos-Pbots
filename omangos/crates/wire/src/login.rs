//! The realm (login) protocol — the six messages realmd speaks before a client ever reaches a
//! world server.
//!
//! A separate protocol from the world one: no encryption, no size-prefixed frame header, and a
//! one-byte command instead of a `u16` opcode. Every server message is `[cmd u8][…]`, and the
//! layouts differ between the vanilla family (builds 5875/6005/6141) and 2.4.3+ — the reference
//! switches on `_build` for exactly two of them, the logon proof and the realm list.
//!
//! The rule is the world protocol's rule: a field is the integer the reference reads. The typed
//! login crate this replaces models a realm's `realm_type` as a closed enum and the port fell back
//! to `try_from(..).unwrap_or(PlayerVsEnvironment)` — silently rewriting an operator's realm type
//! rather than sending the byte the row holds.
//!
//! upstream: `classic/src/realmd/AuthSocket.cpp` (`_HandleLogonChallenge`, `SendProof`,
//! `_HandleReconnectChallenge`, `_HandleReconnectProof`, `LoadRealmlist`);
//! `classic/src/realmd/AuthCodes.h` (`eAuthCmd`, `AuthResult`).

use std::io::{self, Read};

use crate::primitives::{read_u8, read_u16_le, read_u32_le};

pub mod client;

/// `CMD_AUTH_LOGON_CHALLENGE`. upstream: AuthCodes.h:30.
pub const CMD_AUTH_LOGON_CHALLENGE: u8 = 0x00;
/// `CMD_AUTH_LOGON_PROOF`. upstream: AuthCodes.h:31.
pub const CMD_AUTH_LOGON_PROOF: u8 = 0x01;
/// `CMD_AUTH_RECONNECT_CHALLENGE`. upstream: AuthCodes.h:32.
pub const CMD_AUTH_RECONNECT_CHALLENGE: u8 = 0x02;
/// `CMD_AUTH_RECONNECT_PROOF`. upstream: AuthCodes.h:33.
pub const CMD_AUTH_RECONNECT_PROOF: u8 = 0x03;
/// `CMD_REALM_LIST`. upstream: AuthCodes.h:34.
pub const CMD_REALM_LIST: u8 = 0x10;

/// `AUTH_LOGON_SUCCESS` — the only non-error result.
/// upstream: classic/src/realmd/AuthCodes.h `AuthResult`.
pub const AUTH_LOGON_SUCCESS: u8 = 0x00;

/// `AUTH_LOGON_FAILED_BANNED` — the account is permanently closed.
/// upstream: classic/src/realmd/AuthCodes.h:64.
pub const AUTH_LOGON_FAILED_BANNED: u8 = 0x03;
/// `AUTH_LOGON_FAILED_UNKNOWN_ACCOUNT` — also used for a WRONG PASSWORD. The reference deliberately
/// reuses it: the code for a bad password (0x05) makes the client refuse further attempts, and
/// reporting the two differently would leak whether an account exists.
/// upstream: classic/src/realmd/AuthCodes.h:65-67.
pub const AUTH_LOGON_FAILED_UNKNOWN_ACCOUNT: u8 = 0x04;
/// `AUTH_LOGON_FAILED_VERSION_INVALID` — the build or EXE hash did not check out.
/// upstream: classic/src/realmd/AuthCodes.h:71.
pub const AUTH_LOGON_FAILED_VERSION_INVALID: u8 = 0x09;
/// `AUTH_LOGON_FAILED_SUSPENDED` — a temporary ban, or an IP-lock mismatch.
/// upstream: classic/src/realmd/AuthCodes.h:74.
pub const AUTH_LOGON_FAILED_SUSPENDED: u8 = 0x0C;
/// `AUTH_LOGON_FAILED_FAIL_NOACCESS` — a banned source IP.
/// upstream: classic/src/realmd/AuthCodes.h:75.
pub const AUTH_LOGON_FAILED_FAIL_NOACCESS: u8 = 0x0D;

/// The 16-byte version-challenge seed every challenge response ends with. Constant for all
/// clients; the client folds it into the `crc_hash` it returns.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `VersionChallenge`
pub const VERSION_CHALLENGE: [u8; 16] = [
    0xBA, 0xA3, 0x1E, 0x99, 0xA0, 0x0B, 0x21, 0x57, 0xFC, 0x37, 0x3F, 0xB3, 0x69, 0xCD, 0xD2, 0xF1,
];

/// The protocol generation a build speaks. The reference switches on `_build` in `SendProof` and
/// `LoadRealmlist` and nowhere else, so those are the only two messages that differ.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `SendProof` / `LoadRealmlist` (the `case 5875:`
/// arms cover 1.12.1/1.12.2/1.12.3, everything else takes the default)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generation {
    /// Builds 5875, 6005, 6141 — the vanilla family.
    Vanilla,
    /// 2.4.3 and later.
    Modern,
}

impl Generation {
    /// The generation `build` belongs to.
    #[must_use]
    pub const fn for_build(build: u16) -> Self {
        match build {
            5875 | 6005 | 6141 => Self::Vanilla,
            _ => Self::Modern,
        }
    }
}

/// A client's `CMD_AUTH_LOGON_CHALLENGE` / `CMD_AUTH_RECONNECT_CHALLENGE` body — the two share a
/// layout (`typedef sAuthLogonChallenge_C sAuthReconnectChallenge_C`).
///
/// upstream: classic/src/realmd/AuthSocket.cpp `sAuthLogonChallengeBody` (:68-83)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChallengeRequest {
    /// `gamename` — four bytes, `WoW\0` reversed on the wire.
    pub game_name: [u8; 4],
    /// The client's major/minor/bugfix version triple.
    pub version: [u8; 3],
    /// The build number, which decides the [`Generation`].
    pub build: u16,
    /// `platform` — four bytes (`68x\0` for x86).
    pub platform: [u8; 4],
    /// `os` — four bytes (`niW\0` / `XSO\0`).
    pub os: [u8; 4],
    /// `country` — four bytes (`SUne` for enUS), reversed like the rest.
    pub country: [u8; 4],
    /// Minutes the client's clock is offset from UTC.
    pub timezone_bias: u32,
    /// The client's own IPv4 address, as it sees it.
    pub ip: u32,
    /// The account name, upper-cased by the client. At most 16 bytes.
    pub account: String,
}

/// Reads a challenge body — the part after `[cmd u8][error u8][size u16]`.
///
/// The account name is a LENGTH-PREFIXED byte run, not a C-string: the reference reads
/// `userName_len` and then that many bytes, and the 1.12 client sends no terminator.
///
/// # Errors
/// Returns the underlying I/O error if the body ends inside a field, or `InvalidData` if the name
/// is not UTF-8 or longer than the reference's `AUTH_LOGON_MAX_NAME + 1`.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (:324-405)
pub fn read_challenge(r: &mut impl Read) -> io::Result<ChallengeRequest> {
    /// `AUTH_LOGON_MAX_NAME` + the terminator slot the struct reserves.
    const MAX_ACCOUNT: usize = 17;

    let mut four = [0_u8; 4];
    r.read_exact(&mut four)?;
    let game_name = four;
    let mut version = [0_u8; 3];
    r.read_exact(&mut version)?;
    let build = read_u16_le(r)?;
    r.read_exact(&mut four)?;
    let platform = four;
    r.read_exact(&mut four)?;
    let os = four;
    r.read_exact(&mut four)?;
    let country = four;
    let timezone_bias = read_u32_le(r)?;
    let ip = read_u32_le(r)?;
    let name_len = usize::from(read_u8(r)?);
    if name_len > MAX_ACCOUNT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("account name of {name_len} bytes exceeds AUTH_LOGON_MAX_NAME"),
        ));
    }
    let mut name = vec![0_u8; name_len];
    r.read_exact(&mut name)?;
    let account =
        String::from_utf8(name).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    Ok(ChallengeRequest {
        game_name,
        version,
        build,
        platform,
        os,
        country,
        timezone_bias,
        ip,
        account,
    })
}

/// The first message of a connection: a logon challenge or a reconnect challenge. They share a
/// body layout, so only the command byte tells them apart.
///
/// upstream: classic/src/realmd/AuthSocket.cpp — the `CMD_AUTH_LOGON_CHALLENGE` /
/// `CMD_AUTH_RECONNECT_CHALLENGE` rows of the handler table (:222-225)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitialMessage {
    /// `CMD_AUTH_LOGON_CHALLENGE` — a fresh logon.
    Logon {
        /// The message generation the client speaks — 3 for vanilla, 8 for 2.4.3+.
        ///
        /// The reference reads this byte into a field it calls `error` and never looks at it
        /// again; the name is a misnomer inherited from the struct. It is what a server has to
        /// branch on to answer in a shape the client can parse.
        ///
        /// upstream: classic/src/realmd/AuthSocket.cpp `sAuthLogonChallengeHeader::error` (:87)
        protocol_version: u8,
        /// The challenge body.
        request: ChallengeRequest,
    },
    /// `CMD_AUTH_RECONNECT_CHALLENGE` — a session resumed with a stored session key.
    Reconnect {
        /// As [`Self::Logon::protocol_version`].
        protocol_version: u8,
        /// The challenge body.
        request: ChallengeRequest,
    },
}

/// Reads a connection's first message: `[cmd u8][error u8][size u16][body]`.
///
/// The `size` is the client's own count of the body bytes that follow. It is read and stepped over
/// rather than trusted as a length to allocate: the body's own fields say how long it is, and the
/// account name inside carries its own length prefix.
///
/// Returns `Ok(None)` for any command other than the two challenges — the reference's handler
/// table has no row for anything else at this stage and drops the connection.
///
/// # Errors
/// Returns the underlying I/O error if the stream ends inside a field, or `InvalidData` for a body
/// the challenge reader refuses.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (:324-340) /
/// `_HandleReconnectChallenge` (:702-745); `sAuthLogonChallengeHeader` (:85-89)
pub fn read_initial_message(r: &mut impl Read) -> io::Result<Option<InitialMessage>> {
    let command = read_u8(r)?;
    // The reference calls this byte `error` and discards it; it is the client's message
    // generation. See `InitialMessage::Logon::protocol_version`.
    let protocol_version = read_u8(r)?;
    let _size = read_u16_le(r)?;
    Ok(match command {
        CMD_AUTH_LOGON_CHALLENGE => Some(InitialMessage::Logon {
            protocol_version,
            request: read_challenge(r)?,
        }),
        CMD_AUTH_RECONNECT_CHALLENGE => Some(InitialMessage::Reconnect {
            protocol_version,
            request: read_challenge(r)?,
        }),
        _ => None,
    })
}

/// The SRP6 material a successful logon challenge answers with.
#[derive(Debug, Clone, Copy)]
pub struct ChallengeProof<'a> {
    /// `B` — the host's public ephemeral, forced to 32 bytes.
    pub server_public_key: &'a [u8; 32],
    /// `g` — the generator, one byte in practice.
    pub generator: &'a [u8],
    /// `N` — the large safe prime, 32 bytes.
    pub prime: &'a [u8; 32],
    /// `s` — the account's salt, 32 bytes.
    pub salt: &'a [u8; 32],
    /// The second factor the account must prove, which sets the security-flags byte and its tail.
    pub security: SecurityChallenge,
}

/// The second-factor tail of a successful logon challenge.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (:494-526)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecurityChallenge {
    /// Flags `0x00`: password only.
    None,
    /// `SECURITY_FLAG_PIN` (0x01), then the grid seed (u32) and the 16-byte server salt.
    Pin {
        /// The seed that shuffles the client's number grid.
        grid_seed: u32,
        /// The server security salt.
        salt: [u8; 16],
    },
    /// `SECURITY_FLAG_AUTHENTICATOR` (0x04), then a `1` byte.
    Authenticator,
}

/// `CMD_AUTH_LOGON_CHALLENGE` (server) — the SRP6 challenge, or a bare failure.
///
/// The success body is `[cmd][0x00][result][B 32][g_len][g][N_len][N 32][s 32][version challenge
/// 16][security flags]` and the flags' tail (see [`SecurityChallenge`]). The `0x00` after the
/// command is a fixed byte the reference writes before it knows the result; a failure is that same
/// pair followed by the result code and NOTHING else.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (:405-540)
#[must_use]
pub fn logon_challenge_response(result: u8, proof: Option<ChallengeProof<'_>>) -> Vec<u8> {
    let mut out = Vec::with_capacity(120);
    out.push(CMD_AUTH_LOGON_CHALLENGE);
    out.push(0x00);
    out.push(result);
    let Some(proof) = proof else {
        return out;
    };
    out.extend_from_slice(proof.server_public_key);
    out.push(u8::try_from(proof.generator.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(proof.generator);
    out.push(u8::try_from(proof.prime.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(proof.prime);
    out.extend_from_slice(proof.salt);
    out.extend_from_slice(&VERSION_CHALLENGE);
    match proof.security {
        SecurityChallenge::None => out.push(0),
        SecurityChallenge::Pin { grid_seed, salt } => {
            out.push(0x01);
            out.extend_from_slice(&grid_seed.to_le_bytes());
            out.extend_from_slice(&salt);
        }
        SecurityChallenge::Authenticator => {
            out.push(0x04);
            out.push(1);
        }
    }
    out
}

/// A client's `CMD_AUTH_LOGON_PROOF` body.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `sAuthLogonProof_C` (:113-126)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogonProofRequest {
    /// `A` — the client's public ephemeral.
    pub client_public_key: [u8; 32],
    /// `M1` — the client's proof.
    pub client_proof: [u8; 20],
    /// `crc_hash` — the EXE checksum, folded with the version challenge.
    pub crc_hash: [u8; 20],
    /// `number_of_keys`.
    pub key_count: u8,
    /// `securityFlags` — 0x00..0x04: which second factor the client answered.
    pub security_flags: u8,
}

/// The PIN tail of a 1.12 `CMD_AUTH_LOGON_PROOF`, sent when the challenge asked for a PIN: the
/// client's salt and its `SHA1(client_salt | SHA1(server_salt | grid keys))`.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `sAuthLogonPinData_C` (:90-94)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogonProofPin {
    /// The client's 16-byte salt.
    pub salt: [u8; 16],
    /// The client's 20-byte PIN hash.
    pub hash: [u8; 20],
}

/// Reads the PIN tail that follows the fixed logon proof when a PIN was asked for.
///
/// # Errors
/// Returns the underlying I/O error if the body ends inside a field.
///
/// upstream: `sAuthLogonProof_C::getSize(m_promptPin)` (:121-124)
pub fn read_logon_proof_pin(r: &mut impl Read) -> io::Result<LogonProofPin> {
    let mut salt = [0_u8; 16];
    r.read_exact(&mut salt)?;
    let mut hash = [0_u8; 20];
    r.read_exact(&mut hash)?;
    Ok(LogonProofPin { salt, hash })
}

/// `CMD_AUTH_LOGON_PROOF` (server) — the refusal of a malformed authenticator answer (more than 16
/// key bytes, or a short read): the long form with a `3` in its first trailing byte.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `logonProofUnknownAccountPinInvalid` (:191)
#[must_use]
pub fn logon_proof_pin_invalid() -> Vec<u8> {
    vec![
        CMD_AUTH_LOGON_PROOF,
        AUTH_LOGON_FAILED_UNKNOWN_ACCOUNT,
        3,
        0,
    ]
}

/// Reads a `CMD_AUTH_LOGON_PROOF` body (after the command byte).
///
/// # Errors
/// Returns the underlying I/O error if the body ends inside a field.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonProof` (:553-560)
pub fn read_logon_proof(r: &mut impl Read) -> io::Result<LogonProofRequest> {
    let mut client_public_key = [0_u8; 32];
    r.read_exact(&mut client_public_key)?;
    let mut client_proof = [0_u8; 20];
    r.read_exact(&mut client_proof)?;
    let mut crc_hash = [0_u8; 20];
    r.read_exact(&mut crc_hash)?;
    Ok(LogonProofRequest {
        client_public_key,
        client_proof,
        crc_hash,
        key_count: read_u8(r)?,
        security_flags: read_u8(r)?,
    })
}

/// `CMD_AUTH_LOGON_PROOF` (server) — the server's `M2` proof, in whichever shape the build takes.
///
/// This is one of the two messages the reference switches `_build` on. The vanilla family gets
/// `[cmd][error][M2 20][LoginFlags u32]`; 2.4.3+ gets `[cmd][error][M2 20][accountFlags u32]
/// [surveyId u32][unkFlags u16]`. Sending the wrong one leaves the client reading four bytes it
/// does not have, or six it does not expect.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `SendProof` (:284-321);
/// `sAuthLogonProof_S` / `sAuthLogonProof_S_BUILD_6005` (:131-149)
#[must_use]
pub fn logon_proof_response(generation: Generation, server_proof: &[u8; 20]) -> Vec<u8> {
    /// `ACCOUNT_FLAG_PROPASS`, the only account flag the reference sets.
    /// upstream: classic/src/realmd/AuthCodes.h `AccountFlags`.
    const ACCOUNT_FLAG_PROPASS: u32 = 0x0080_0000;

    let mut out = Vec::with_capacity(32);
    out.push(CMD_AUTH_LOGON_PROOF);
    out.push(AUTH_LOGON_SUCCESS);
    out.extend_from_slice(server_proof);
    match generation {
        Generation::Vanilla => out.extend_from_slice(&0_u32.to_le_bytes()), // LoginFlags
        Generation::Modern => {
            out.extend_from_slice(&ACCOUNT_FLAG_PROPASS.to_le_bytes());
            out.extend_from_slice(&0_u32.to_le_bytes()); // surveyId
            out.extend_from_slice(&0_u16.to_le_bytes()); // unkFlags
        }
    }
    out
}

/// `CMD_AUTH_LOGON_PROOF` (server) — a refusal, in whichever shape the BUILD takes.
///
/// The boundary is NOT [`Generation`]'s. `SendProof` puts 5875, 6005 and 6141 on the vanilla arm;
/// this one asks `_build > 6005`, so **1.12.3 (6141) takes the vanilla success shape and the
/// modern failure shape**. The reference explains the split in its own comment on the short form:
/// "1.x not react incorrectly at 4-byte message use 3 as real error".
///
/// The long form is the result followed by two zero bytes; the short form is the result alone.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `logonProofUnknownAccount` /
/// `logonProofUnknownAccountVanilla` (:188-189) and the `_build > 6005` branch that picks between
/// them (:644-652)
#[must_use]
pub fn logon_proof_failure(build: u16, result: u8) -> Vec<u8> {
    /// The build at or below which the client mishandles a four-byte refusal.
    const SHORT_FAILURE_MAX_BUILD: u16 = 6005;
    let mut out = vec![CMD_AUTH_LOGON_PROOF, result];
    if build > SHORT_FAILURE_MAX_BUILD {
        out.extend_from_slice(&0_u16.to_le_bytes());
    }
    out
}

/// `CMD_AUTH_LOGON_PROOF` (server) — the version refusal, which is the SHORT form for every build.
///
/// `verifyVersionAndFinalizeAuthentication` writes a fixed two-byte constant without consulting
/// `_build`, unlike the wrong-password refusal beside it.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `logonProofVersionInvalid` (:190), written at :1144
#[must_use]
pub fn logon_proof_version_invalid(result: u8) -> Vec<u8> {
    vec![CMD_AUTH_LOGON_PROOF, result]
}

/// `CMD_AUTH_RECONNECT_CHALLENGE` (server) — the 16 random bytes the client proves against, then
/// the version challenge.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleReconnectChallenge` (:771-776)
#[must_use]
pub fn reconnect_challenge_response(reconnect_proof: &[u8; 16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + 16 + 16);
    out.push(CMD_AUTH_RECONNECT_CHALLENGE);
    out.push(AUTH_LOGON_SUCCESS);
    out.extend_from_slice(reconnect_proof);
    out.extend_from_slice(&VERSION_CHALLENGE);
    out
}

/// A client's `CMD_AUTH_RECONNECT_PROOF` body (after the command byte).
///
/// upstream: classic/src/realmd/AuthSocket.cpp `sAuthReconnectProof_C` (:155-162)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectProofRequest {
    /// `R1` — the client's random.
    pub proof_data: [u8; 16],
    /// `R2` — the client's proof digest.
    pub client_proof: [u8; 20],
    /// `R3` — the EXE checksum.
    pub crc_hash: [u8; 20],
    /// `number_of_keys`.
    pub key_count: u8,
}

/// Reads a `CMD_AUTH_RECONNECT_PROOF` body.
///
/// # Errors
/// Returns the underlying I/O error if the body ends inside a field.
pub fn read_reconnect_proof(r: &mut impl Read) -> io::Result<ReconnectProofRequest> {
    let mut proof_data = [0_u8; 16];
    r.read_exact(&mut proof_data)?;
    let mut client_proof = [0_u8; 20];
    r.read_exact(&mut client_proof)?;
    let mut crc_hash = [0_u8; 20];
    r.read_exact(&mut crc_hash)?;
    Ok(ReconnectProofRequest {
        proof_data,
        client_proof,
        crc_hash,
        key_count: read_u8(r)?,
    })
}

/// `CMD_AUTH_RECONNECT_PROOF` (server) — the reconnect verdict.
///
/// Success carries two zero bytes after the result; a failure is the result alone.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleReconnectProof` (:851-860)
#[must_use]
pub fn reconnect_proof_response(result: u8) -> Vec<u8> {
    let mut out = vec![CMD_AUTH_RECONNECT_PROOF, result];
    if result == AUTH_LOGON_SUCCESS {
        out.extend_from_slice(&0_u16.to_le_bytes());
    }
    out
}

/// `REALM_FLAG_SPECIFYBUILD` — the realm shows its version beside its name: a 2.4.3+ row gains a
/// trailing build descriptor, and a vanilla client, which has no slot for one, gets it written into
/// the name. upstream: classic/src/shared/Common.h `RealmFlags` (:137).
pub const REALM_FLAG_SPECIFYBUILD: u8 = 0x04;

/// The version a `REALM_FLAG_SPECIFYBUILD` realm shows.
///
/// upstream: classic/src/realmd/RealmList.h `RealmBuildInfo` (`major_version`, `minor_version`,
/// `bugfix_version`) and the client `_build` `LoadRealmlist` writes after them
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RealmBuild {
    /// `major_version` — 1 classic, 2 TBC, 3 `WotLK`.
    pub major: u8,
    /// `minor_version`.
    pub minor: u8,
    /// `bugfix_version`.
    pub bugfix: u8,
    /// The client build (2.4.3+ trailer only).
    pub build: u16,
}

/// One row of the realm list, as the wire carries it — every field the integer the row holds.
#[derive(Debug, Clone, Copy)]
pub struct Realm<'a> {
    /// `icon` — the realm type (PvE, PvP, RP…), a `u32` the client renders from its own table.
    /// A raw integer: a closed enum here rewrites an operator's realm type to whatever the
    /// fallback arm names.
    pub realm_type: u32,
    /// `realmflags` — offline, recommended, specify-build.
    pub flags: u8,
    /// `lock` — set when the realm's required security level is above this account's.
    ///
    /// 2.4.3+ ONLY: it is a byte of its own in that row, and the vanilla row has no slot for it —
    /// the reference folds the same condition into `REALM_FLAG_OFFLINE` there instead, "1.x
    /// clients not support locked state show".
    pub locked: u8,
    /// The realm's display name.
    pub name: &'a str,
    /// `host:port`.
    pub address: &'a str,
    /// The population level the client draws its Low/Medium/High bar from.
    pub population: f32,
    /// How many characters this account has on this realm.
    pub character_count: u8,
    /// The realm category (a timezone grouping).
    pub category: u8,
    /// The trailing byte the reference always writes as `0x00`.
    pub realm_id: u8,
    /// The version shown when `flags` carries [`REALM_FLAG_SPECIFYBUILD`]; unread otherwise.
    pub build: RealmBuild,
}

/// `CMD_REALM_LIST` (server) — the realm list, in whichever shape the build takes.
///
/// The second message the reference switches `_build` on, and it switches THREE ways: the vanilla
/// family counts realms in a `u8`, opens each row with a `u32` realm type, and ends with the
/// constant `0x0002`; 2.4.3+ counts in a `u16`, opens each row with a `u8` realm type followed by
/// a `u8` lock byte, and ends with `0x0010`. Both open with the size the client uses to find the
/// end of the packet, which is why the body is assembled first and the header written around it.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:888-1000) and the
/// `_HandleRealmList` framing that wraps it
#[must_use]
pub fn realm_list_response(generation: Generation, realms: &[Realm<'_>]) -> Vec<u8> {
    let mut body = Vec::with_capacity(16 + realms.len() * 48);
    body.extend_from_slice(&0_u32.to_le_bytes()); // the reference's "unused value"
    match generation {
        Generation::Vanilla => body.push(u8::try_from(realms.len()).unwrap_or(u8::MAX)),
        Generation::Modern => {
            body.extend_from_slice(
                &u16::try_from(realms.len())
                    .unwrap_or(u16::MAX)
                    .to_le_bytes(),
            );
        }
    }
    for realm in realms {
        // The realm type is a DWORD in the vanilla row and a single BYTE in 2.4.3+, which also
        // gains the lock byte. Writing the vanilla shape to a 2.4.3+ client puts every field after
        // it three bytes out, and the client reads the realm NAME as its population and category.
        match generation {
            Generation::Vanilla => body.extend_from_slice(&realm.realm_type.to_le_bytes()),
            Generation::Modern => {
                body.push(u8::try_from(realm.realm_type).unwrap_or(u8::MAX));
                body.push(realm.locked);
            }
        }
        body.push(realm.flags);
        body.extend_from_slice(realm.name.as_bytes());
        // "1.x clients not support explicitly REALM_FLAG_SPECIFYBUILD, so manually form similar
        // name as show in more recent clients".
        // upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:923-930)
        if generation == Generation::Vanilla && realm.flags & REALM_FLAG_SPECIFYBUILD != 0 {
            let suffix = format!(
                " ({},{},{})",
                realm.build.major, realm.build.minor, realm.build.bugfix
            );
            body.extend_from_slice(suffix.as_bytes());
        }
        body.push(0);
        body.extend_from_slice(realm.address.as_bytes());
        body.push(0);
        body.extend_from_slice(&realm.population.to_le_bytes());
        body.push(realm.character_count);
        body.push(realm.category);
        body.push(realm.realm_id);
        // upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:1012-1018)
        if generation == Generation::Modern && realm.flags & REALM_FLAG_SPECIFYBUILD != 0 {
            body.extend_from_slice(&[realm.build.major, realm.build.minor, realm.build.bugfix]);
            body.extend_from_slice(&realm.build.build.to_le_bytes());
        }
    }
    // The trailing constant differs by generation — 2 for the vanilla family, 0x10 after.
    body.extend_from_slice(
        &match generation {
            Generation::Vanilla => 0x0002_u16,
            Generation::Modern => 0x0010_u16,
        }
        .to_le_bytes(),
    );

    let mut out = Vec::with_capacity(3 + body.len());
    out.push(CMD_REALM_LIST);
    out.extend_from_slice(&u16::try_from(body.len()).unwrap_or(u16::MAX).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 2.4.3+ realm row is `[u8 type][u8 lock][u8 flags]` where the vanilla row is
    /// `[u32 type][u8 flags]` — three bytes apart. Writing the vanilla shape to a 2.4.3+ client
    /// leaves every following field misaligned, and the client reads the realm NAME's bytes as its
    /// population and category. That is exactly how this was found: `bin/realmd`'s TBC e2e client
    /// rejected the frame on a category byte of `84`, the ASCII `'T'` in `ITESTTBC…`.
    ///
    /// The expected bytes are written out by hand rather than assembled from the builder's own
    /// pieces, so a row-shape regression cannot agree with itself.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:940-947 vanilla,
    /// :1002-1010 for 2.4.3+)
    #[test]
    fn the_realm_row_shape_follows_the_build_generation() {
        let realm = Realm {
            realm_type: 1,
            flags: 0x40,
            locked: 0,
            name: "A",
            address: "h:1",
            population: 0.0,
            character_count: 2,
            category: 3,
            realm_id: 0x2C,
            build: RealmBuild::default(),
        };

        // [cmd][size u16][unused u32][count][row…][footer u16]
        let mut vanilla_body = vec![0, 0, 0, 0, 1]; // unused dword, then a u8 count
        vanilla_body.extend_from_slice(&[1, 0, 0, 0]); // realm type, a DWORD
        vanilla_body.push(0x40); // flags
        vanilla_body.extend_from_slice(b"A\0h:1\0");
        vanilla_body.extend_from_slice(&[0, 0, 0, 0]); // population 0.0f
        vanilla_body.extend_from_slice(&[2, 3, 0x2C]);
        vanilla_body.extend_from_slice(&[0x02, 0x00]);
        let mut want = vec![CMD_REALM_LIST];
        want.extend_from_slice(
            &u16::try_from(vanilla_body.len())
                .expect("fits")
                .to_le_bytes(),
        );
        want.extend_from_slice(&vanilla_body);
        assert_eq!(realm_list_response(Generation::Vanilla, &[realm]), want);

        let mut modern_body = vec![0, 0, 0, 0, 1, 0]; // unused dword, then a u16 count
        modern_body.extend_from_slice(&[1, 0, 0x40]); // type BYTE, lock, flags
        modern_body.extend_from_slice(b"A\0h:1\0");
        modern_body.extend_from_slice(&[0, 0, 0, 0]);
        modern_body.extend_from_slice(&[2, 3, 0x2C]);
        modern_body.extend_from_slice(&[0x10, 0x00]);
        let mut want = vec![CMD_REALM_LIST];
        want.extend_from_slice(
            &u16::try_from(modern_body.len())
                .expect("fits")
                .to_le_bytes(),
        );
        want.extend_from_slice(&modern_body);
        assert_eq!(realm_list_response(Generation::Modern, &[realm]), want);
    }

    /// A `REALM_FLAG_SPECIFYBUILD` realm keeps the flag on the wire in both generations. A 1.x client
    /// cannot show it, so the version goes into the NAME as ` (major,minor,bugfix)`; 2.4.3+ instead
    /// appends `major`, `minor`, `bugfix` and the `u16` build after the row.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:923-930 vanilla,
    /// :1012-1018 for 2.4.3+)
    #[test]
    fn a_specify_build_realm_shows_its_version_in_either_generation() {
        let realm = Realm {
            realm_type: 1,
            flags: REALM_FLAG_SPECIFYBUILD | 0x40,
            locked: 0,
            name: "A",
            address: "h:1",
            population: 0.0,
            character_count: 2,
            category: 3,
            realm_id: 0x2C,
            build: RealmBuild {
                major: 1,
                minor: 12,
                bugfix: 1,
                build: 5875,
            },
        };

        let mut vanilla_body = vec![0, 0, 0, 0, 1];
        vanilla_body.extend_from_slice(&[1, 0, 0, 0]);
        vanilla_body.push(0x44); // SPECIFYBUILD kept
        vanilla_body.extend_from_slice(b"A (1,12,1)\0h:1\0");
        vanilla_body.extend_from_slice(&[0, 0, 0, 0]);
        vanilla_body.extend_from_slice(&[2, 3, 0x2C]);
        vanilla_body.extend_from_slice(&[0x02, 0x00]);
        let mut want = vec![CMD_REALM_LIST];
        want.extend_from_slice(
            &u16::try_from(vanilla_body.len())
                .expect("fits")
                .to_le_bytes(),
        );
        want.extend_from_slice(&vanilla_body);
        assert_eq!(realm_list_response(Generation::Vanilla, &[realm]), want);

        let mut modern_body = vec![0, 0, 0, 0, 1, 0];
        modern_body.extend_from_slice(&[1, 0, 0x44]);
        modern_body.extend_from_slice(b"A\0h:1\0");
        modern_body.extend_from_slice(&[0, 0, 0, 0]);
        modern_body.extend_from_slice(&[2, 3, 0x2C]);
        modern_body.extend_from_slice(&[1, 12, 1]); // major, minor, bugfix
        modern_body.extend_from_slice(&5875_u16.to_le_bytes());
        modern_body.extend_from_slice(&[0x10, 0x00]);
        let mut want = vec![CMD_REALM_LIST];
        want.extend_from_slice(
            &u16::try_from(modern_body.len())
                .expect("fits")
                .to_le_bytes(),
        );
        want.extend_from_slice(&modern_body);
        assert_eq!(realm_list_response(Generation::Modern, &[realm]), want);
    }

    /// The vanilla proof is `[cmd][error][M2 20][LoginFlags u32]` — 26 bytes. 2.4.3+ adds a survey
    /// id and a flags word for 32. Sending one where the other is expected leaves the client
    /// reading past the packet.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `SendProof` (:284-321)
    #[test]
    fn the_logon_proof_shape_follows_the_build_generation() {
        let m2 = [0x11_u8; 20];

        let vanilla = logon_proof_response(Generation::Vanilla, &m2);
        let mut want = vec![0x01_u8, 0x00];
        want.extend(m2);
        want.extend(0_u32.to_le_bytes());
        assert_eq!(vanilla, want, "1.12 gets LoginFlags and nothing else");
        assert_eq!(vanilla.len(), 26);

        let modern = logon_proof_response(Generation::Modern, &m2);
        let mut want = vec![0x01_u8, 0x00];
        want.extend(m2);
        want.extend(0x0080_0000_u32.to_le_bytes()); // ACCOUNT_FLAG_PROPASS
        want.extend(0_u32.to_le_bytes()); // surveyId
        want.extend(0_u16.to_le_bytes()); // unkFlags
        assert_eq!(modern, want);
        assert_eq!(modern.len(), 32);
    }

    /// 5875, 6005 and 6141 are the vanilla family; everything else takes the reference's `default:`
    /// arm.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `SendProof`'s `case` labels
    #[test]
    fn only_the_three_vanilla_builds_take_the_vanilla_arm() {
        for build in [5875, 6005, 6141] {
            assert_eq!(Generation::for_build(build), Generation::Vanilla, "{build}");
        }
        for build in [5874, 6142, 8606, 12340, 0] {
            assert_eq!(Generation::for_build(build), Generation::Modern, "{build}");
        }
    }

    /// The challenge response, written out from `_HandleLogonChallenge`: the command, the fixed
    /// `0x00`, the result, `B`, the length-prefixed `g` and `N`, the salt, the version challenge,
    /// and a zero security-flags byte.
    #[test]
    fn the_logon_challenge_carries_the_srp_material_in_reference_order() {
        let b = [0xAA_u8; 32];
        let n = [0xBB_u8; 32];
        let s = [0xCC_u8; 32];
        let body = logon_challenge_response(
            AUTH_LOGON_SUCCESS,
            Some(ChallengeProof {
                server_public_key: &b,
                generator: &[7],
                prime: &n,
                salt: &s,
                security: SecurityChallenge::None,
            }),
        );

        let mut want = vec![0x00_u8, 0x00, 0x00];
        want.extend(b);
        want.push(1); // g_len
        want.push(7); // g
        want.push(32); // N_len
        want.extend(n);
        want.extend(s);
        want.extend(VERSION_CHALLENGE);
        want.push(0); // security flags
        assert_eq!(body, want);
        assert_eq!(body.len(), 119);
    }

    /// An account with a token is asked for its second factor after the security-flags byte: a
    /// PIN carries the grid seed and the 16-byte salt, an authenticator a single `1`.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (:503-526)
    #[test]
    fn the_logon_challenge_carries_the_second_factor_tail() {
        let key = [0_u8; 32];
        let challenge = |security| {
            logon_challenge_response(
                AUTH_LOGON_SUCCESS,
                Some(ChallengeProof {
                    server_public_key: &key,
                    generator: &[7],
                    prime: &key,
                    salt: &key,
                    security,
                }),
            )
        };
        let plain = challenge(SecurityChallenge::None);
        let pin = challenge(SecurityChallenge::Pin {
            grid_seed: 0x0102_0304,
            salt: [9; 16],
        });
        let authenticator = challenge(SecurityChallenge::Authenticator);

        let mut want_pin = plain.clone();
        *want_pin.last_mut().expect("flags byte") = 0x01;
        want_pin.extend([4, 3, 2, 1]);
        want_pin.extend([9; 16]);
        assert_eq!(pin, want_pin);
        let mut want_authenticator = plain;
        *want_authenticator.last_mut().expect("flags byte") = 0x04;
        want_authenticator.push(1);
        assert_eq!(authenticator, want_authenticator);
    }

    /// A refused challenge is three bytes: the command, the fixed `0x00`, and the result. The
    /// reference writes the pair before it knows the outcome and appends nothing on failure.
    #[test]
    fn a_refused_challenge_is_three_bytes() {
        let refused = logon_challenge_response(0x03, None);
        assert_eq!(refused, vec![0x00, 0x00, 0x03]);
    }

    /// The connection's first message is told apart by its COMMAND byte alone — the two challenge
    /// bodies are identical (`typedef sAuthLogonChallenge_C sAuthReconnectChallenge_C`).
    #[test]
    fn the_first_message_is_told_apart_by_its_command_byte() {
        let mut body = Vec::new();
        body.extend(b"\0WoW");
        body.extend([1_u8, 12, 1]);
        body.extend(5875_u16.to_le_bytes());
        body.extend(b"68x\0");
        body.extend(b"niW\0");
        body.extend(b"SUne");
        body.extend(0_u32.to_le_bytes());
        body.extend(0_u32.to_le_bytes());
        body.push(3);
        body.extend(b"BOB");

        let framed = |command: u8| {
            // The second byte is the protocol version, not an error code.
            let mut out = vec![command, 3];
            out.extend(u16::try_from(body.len()).expect("fits").to_le_bytes());
            out.extend(&body);
            out
        };

        let logon = read_initial_message(&mut framed(CMD_AUTH_LOGON_CHALLENGE).as_slice())
            .expect("the logon framing parses");
        assert!(matches!(
            logon,
            Some(InitialMessage::Logon {
                protocol_version: 3,
                ref request
            }) if request.account == "BOB"
        ));

        let reconnect = read_initial_message(&mut framed(CMD_AUTH_RECONNECT_CHALLENGE).as_slice())
            .expect("the reconnect framing parses");
        assert!(matches!(
            reconnect,
            Some(InitialMessage::Reconnect {
                protocol_version: 3,
                ..
            })
        ));

        // Anything else has no row in the reference's handler table at this stage.
        let other = read_initial_message(&mut framed(CMD_REALM_LIST).as_slice())
            .expect("an unknown command is not an I/O error");
        assert!(other.is_none());
    }

    /// The refusal's shape follows the BUILD, on a different boundary from the success shape:
    /// `SendProof` treats 6141 as vanilla, this branch treats it as modern.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp — `SendProof`'s `case 6141:` (:290) against
    /// `_HandleLogonProof`'s `if (self->_build > 6005)` (:644)
    #[test]
    fn the_refusal_boundary_is_not_the_success_boundary() {
        // 1.12.3 takes the vanilla SUCCESS arm…
        assert_eq!(Generation::for_build(6141), Generation::Vanilla);
        // …and the modern FAILURE arm.
        assert_eq!(
            logon_proof_failure(6141, 0x04),
            vec![0x01, 0x04, 0x00, 0x00]
        );
        // 1.12.1 and 1.12.2 get the short form the reference's comment is about.
        assert_eq!(logon_proof_failure(5875, 0x04), vec![0x01, 0x04]);
        assert_eq!(logon_proof_failure(6005, 0x04), vec![0x01, 0x04]);
        // A version refusal is short for every build, including one that gets the long form above.
        assert_eq!(logon_proof_version_invalid(0x09), vec![0x01, 0x09]);
    }

    /// The realm list's count width and trailing constant both follow the generation, and each
    /// row's two strings are C-strings.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:896-951 vanilla, :959+ modern)
    #[test]
    fn the_realm_list_count_width_and_tail_follow_the_generation() {
        let realms = [Realm {
            realm_type: 1,
            flags: 0x40,
            locked: 0,
            name: "OMaNGOS",
            address: "127.0.0.1:8085",
            population: 0.5,
            character_count: 2,
            category: 1,
            realm_id: 0,
            build: RealmBuild::default(),
        }];

        // Everything from the name onward is common to both generations; the opening of the row
        // is not, so each generation's is written separately below.
        let mut tail = Vec::new();
        tail.extend(b"OMaNGOS\0");
        tail.extend(b"127.0.0.1:8085\0");
        tail.extend(0.5_f32.to_le_bytes());
        tail.push(2);
        tail.push(1);
        tail.push(0);

        let mut row = Vec::new();
        row.extend(1_u32.to_le_bytes()); // vanilla: the realm type is a DWORD
        row.push(0x40);
        row.extend(&tail);

        let mut vanilla_body = Vec::new();
        vanilla_body.extend(0_u32.to_le_bytes());
        vanilla_body.push(1); // a u8 count
        vanilla_body.extend(&row);
        vanilla_body.extend(0x0002_u16.to_le_bytes());
        let mut want = vec![0x10_u8];
        want.extend(
            u16::try_from(vanilla_body.len())
                .expect("fits")
                .to_le_bytes(),
        );
        want.extend(&vanilla_body);
        assert_eq!(realm_list_response(Generation::Vanilla, &realms), want);

        let mut modern_row = Vec::new();
        modern_row.push(1); // 2.4.3+: the realm type narrows to a BYTE…
        modern_row.push(0); // …and gains a lock byte the vanilla row has no slot for
        modern_row.push(0x40);
        modern_row.extend(&tail);

        let mut modern_body = Vec::new();
        modern_body.extend(0_u32.to_le_bytes());
        modern_body.extend(1_u16.to_le_bytes()); // a u16 count
        modern_body.extend(&modern_row);
        modern_body.extend(0x0010_u16.to_le_bytes());
        let mut want = vec![0x10_u8];
        want.extend(
            u16::try_from(modern_body.len())
                .expect("fits")
                .to_le_bytes(),
        );
        want.extend(&modern_body);
        assert_eq!(realm_list_response(Generation::Modern, &realms), want);
    }

    /// The challenge body's account name is length-prefixed, not NUL-terminated: the reference
    /// reads `userName_len` and then exactly that many bytes.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `sAuthLogonChallengeBody` (:80-82)
    #[test]
    fn the_challenge_reads_a_length_prefixed_account_name() {
        let mut body = Vec::new();
        body.extend(b"\0WoW"); // gamename, reversed
        body.extend([1_u8, 12, 1]); // 1.12.1
        body.extend(5875_u16.to_le_bytes());
        body.extend(b"68x\0");
        body.extend(b"niW\0");
        body.extend(b"SUne");
        body.extend(0_u32.to_le_bytes()); // timezone bias
        body.extend(0x0100_007F_u32.to_le_bytes()); // 127.0.0.1
        body.push(4);
        body.extend(b"TEST");
        // A trailing byte the reference never reads — proof the name is not scanned to a NUL.
        body.push(0xFF);

        let mut cursor = body.as_slice();
        let challenge = read_challenge(&mut cursor).expect("the reference layout parses");

        assert_eq!(challenge.account, "TEST");
        assert_eq!(challenge.build, 5875);
        assert_eq!(challenge.country, *b"SUne");
        assert_eq!(cursor, [0xFF], "the read stops after the name's own bytes");
    }

    /// An account-name length past `AUTH_LOGON_MAX_NAME + 1` is refused rather than trusted: the
    /// reference reads into a fixed 17-byte array.
    #[test]
    fn an_oversized_account_name_is_refused() {
        let mut body = Vec::new();
        body.extend(b"\0WoW");
        body.extend([1_u8, 12, 1]);
        body.extend(5875_u16.to_le_bytes());
        body.extend(b"68x\0");
        body.extend(b"niW\0");
        body.extend(b"SUne");
        body.extend(0_u32.to_le_bytes());
        body.extend(0_u32.to_le_bytes());
        body.push(18);
        body.extend([b'A'; 18]);

        assert!(read_challenge(&mut body.as_slice()).is_err());
    }

    /// A successful reconnect verdict carries two zero bytes; a refusal is the result alone.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `_HandleReconnectProof` (:851-860)
    #[test]
    fn the_reconnect_verdict_only_pads_on_success() {
        assert_eq!(
            reconnect_proof_response(AUTH_LOGON_SUCCESS),
            vec![0x03, 0x00, 0x00, 0x00]
        );
        assert_eq!(reconnect_proof_response(0x0A), vec![0x03, 0x0A]);
    }

    /// The reconnect challenge is the 16 random bytes then the version challenge — 34 bytes.
    #[test]
    fn the_reconnect_challenge_is_the_random_then_the_version_challenge() {
        let random = [0x5A_u8; 16];
        let body = reconnect_challenge_response(&random);

        let mut want = vec![0x02_u8, 0x00];
        want.extend(random);
        want.extend(VERSION_CHALLENGE);
        assert_eq!(body, want);
        assert_eq!(body.len(), 34);
    }

    /// The logon-proof body is `A`, `M1`, `crc_hash`, then two bytes — 74 in all.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `sAuthLogonProof_C` (:113-120)
    #[test]
    fn the_logon_proof_request_reads_seventy_four_bytes() {
        let mut body = Vec::new();
        body.extend([0x01_u8; 32]); // A
        body.extend([0x02_u8; 20]); // M1
        body.extend([0x03_u8; 20]); // crc_hash
        body.push(0); // number_of_keys
        body.push(0); // securityFlags
        assert_eq!(body.len(), 74);

        let mut cursor = body.as_slice();
        let proof = read_logon_proof(&mut cursor).expect("the reference layout parses");

        assert_eq!(proof.client_public_key, [0x01; 32]);
        assert_eq!(proof.client_proof, [0x02; 20]);
        assert_eq!(proof.crc_hash, [0x03; 20]);
        assert!(cursor.is_empty(), "the whole body is consumed");
    }
}
