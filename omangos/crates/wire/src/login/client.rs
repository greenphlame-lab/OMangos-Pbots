//! The CLIENT half of the realm protocol: the three requests a client sends, and the three
//! responses it reads back.
//!
//! [`super`] is the server half — it reads what these write and writes what these read. This side
//! exists so `bin/realmd`'s e2e suite can drive a logon without `wow_login_messages`; nothing on
//! the server path calls it.
//!
//! The realm protocol has no encryption and no per-packet size header on the client's side: each
//! request is a command byte and a fixed body, and the SERVER's replies are the ones that carry
//! sizes. Every layout below is the reference's own read/write sequence.
//!
//! upstream: classic/src/realmd/AuthSocket.cpp

use std::io::{self, Read};

use crate::primitives::{read_cstring, read_u8, read_u16_le, read_u32_le};

use super::{CMD_AUTH_LOGON_CHALLENGE, CMD_AUTH_LOGON_PROOF, CMD_REALM_LIST, Generation};

/// `CMD_AUTH_LOGON_CHALLENGE` as the client sends it: the command byte, an error byte the server
/// ignores, the body size, then the body [`super::read_challenge`] parses.
///
/// `protocol_version` rides in the `error` slot — the reference reads it there and uses it to pick
/// the message generation (3 for vanilla, 8 for 2.4.3+), which is why the same body serves both.
///
/// The four-byte tags are REVERSED on the wire: `WoW\0` goes out as `\0WoW`, `x86\0` as `\0`+`68x`,
/// and `enUS` as `SUne`. The reference compares them after its own reversal.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (:324-405) — the
/// `sAuthLogonChallenge_C` struct it reads into.
#[must_use]
pub fn logon_challenge(protocol_version: u8, build: u16, account: &str) -> Vec<u8> {
    let name = account.as_bytes();
    let body_len = 4 + 3 + 2 + 4 + 4 + 4 + 4 + 4 + 1 + name.len();
    let mut out = Vec::with_capacity(4 + body_len);
    out.push(CMD_AUTH_LOGON_CHALLENGE);
    out.push(protocol_version);
    out.extend_from_slice(&u16::try_from(body_len).unwrap_or(u16::MAX).to_le_bytes());
    out.extend_from_slice(b"\0WoW"); // gamename, reversed
    out.extend_from_slice(&[1, 12, 1]); // version 1.12.1
    out.extend_from_slice(&build.to_le_bytes());
    out.extend_from_slice(b"68x\0"); // platform "x86", reversed
    out.extend_from_slice(b"niW\0"); // os "Win", reversed
    out.extend_from_slice(b"SUne"); // country "enUS", reversed
    out.extend_from_slice(&0_u32.to_le_bytes()); // timezone bias
    out.extend_from_slice(&[127, 0, 0, 1]); // client ip, octets in order — NOT little-endian
    out.push(u8::try_from(name.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(name);
    out
}

/// `CMD_AUTH_LOGON_PROOF` as the client sends it: `A` (32), `M1` (20), a CRC hash the server
/// ignores (20), the telemetry-key count, and the security flag.
///
/// No size header — the body is fixed-length, which is how [`super::read_logon_proof`] can read it
/// straight off the socket.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonProof` (:411-436) — the
/// `sAuthLogonProof_C` struct.
#[must_use]
pub fn logon_proof(client_public_key: &[u8; 32], client_proof: &[u8; 20]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + 32 + 20 + 20 + 1 + 1);
    out.push(CMD_AUTH_LOGON_PROOF);
    out.extend_from_slice(client_public_key);
    out.extend_from_slice(client_proof);
    out.extend_from_slice(&[0_u8; 20]); // crc_hash — read and never checked
    out.push(0); // number_of_keys
    out.push(0); // security_flag
    out
}

/// `CMD_REALM_LIST` as the client sends it: the command byte and a four-byte padding word the
/// reference reads and discards.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleRealmList` (:797) — `recv_data.resize(5)`.
#[must_use]
pub fn realm_list() -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    out.push(CMD_REALM_LIST);
    out.extend_from_slice(&0_u32.to_le_bytes());
    out
}

/// The server's answer to a logon challenge, as a client reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChallengeResponse {
    /// `AUTH_LOGON_SUCCESS` or one of the `AUTH_LOGON_FAILED_*` codes.
    pub result: u8,
    /// `B`, the server's SRP6 public key — absent on a refusal.
    pub server_public_key: Option<[u8; 32]>,
    /// The SRP6 generator `g`.
    pub generator: Vec<u8>,
    /// The SRP6 modulus `N`.
    pub large_safe_prime: Vec<u8>,
    /// The account's salt.
    pub salt: Option<[u8; 32]>,
}

/// Reads a `CMD_AUTH_LOGON_CHALLENGE` response.
///
/// A refusal is three bytes — command, a zero, the result — and stops there; only a success
/// carries the SRP6 block. The generator and modulus are each LENGTH-PREFIXED, which is why they
/// come back as `Vec` rather than fixed arrays.
///
/// # Errors
/// Returns the underlying I/O error if the body ends inside a field, or `InvalidData` if the
/// command byte is not `CMD_AUTH_LOGON_CHALLENGE`.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge`'s success/refusal writes
pub fn read_challenge_response(r: &mut impl Read) -> io::Result<ChallengeResponse> {
    let command = read_u8(r)?;
    if command != CMD_AUTH_LOGON_CHALLENGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected CMD_AUTH_LOGON_CHALLENGE, got {command:#04X}"),
        ));
    }
    let _unused = read_u8(r)?;
    let result = read_u8(r)?;
    if result != super::AUTH_LOGON_SUCCESS {
        return Ok(ChallengeResponse {
            result,
            server_public_key: None,
            generator: Vec::new(),
            large_safe_prime: Vec::new(),
            salt: None,
        });
    }
    let mut server_public_key = [0_u8; 32];
    r.read_exact(&mut server_public_key)?;
    let generator_len = usize::from(read_u8(r)?);
    let mut generator = vec![0_u8; generator_len];
    r.read_exact(&mut generator)?;
    let prime_len = usize::from(read_u8(r)?);
    let mut large_safe_prime = vec![0_u8; prime_len];
    r.read_exact(&mut large_safe_prime)?;
    let mut salt = [0_u8; 32];
    r.read_exact(&mut salt)?;
    let mut version_challenge = [0_u8; 16];
    r.read_exact(&mut version_challenge)?;
    let _security_flag = read_u8(r)?;
    Ok(ChallengeResponse {
        result,
        server_public_key: Some(server_public_key),
        generator,
        large_safe_prime,
        salt: Some(salt),
    })
}

/// Reads a `CMD_AUTH_LOGON_PROOF` response, returning `M2` on success.
///
/// The tail after `M2` differs by generation — vanilla writes a `u32` account flag, 2.4.3+ writes
/// `u32 account_flag`, `u32 hardware_survey_id`, `u16 unknown` — but a client that only needs
/// `M2` can stop reading there, which is what this does.
///
/// # Errors
/// Returns the underlying I/O error, `InvalidData` for the wrong command byte, or `Other` when the
/// server refused the proof (the result byte is in the message).
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonProof`'s success write
pub fn read_logon_proof_response(r: &mut impl Read) -> io::Result<[u8; 20]> {
    let command = read_u8(r)?;
    if command != CMD_AUTH_LOGON_PROOF {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected CMD_AUTH_LOGON_PROOF, got {command:#04X}"),
        ));
    }
    let result = read_u8(r)?;
    if result != super::AUTH_LOGON_SUCCESS {
        return Err(io::Error::other(format!(
            "logon proof refused with {result:#04X}"
        )));
    }
    let mut server_proof = [0_u8; 20];
    r.read_exact(&mut server_proof)?;
    Ok(server_proof)
}

/// Reads a `CMD_REALM_LIST` response and returns the advertised realm names.
///
/// Everything about this message that differs between generations differs here: the vanilla family
/// counts realms in a `u8` and opens each row with a `u32` realm type; 2.4.3+ counts in a `u16`
/// and opens each row with a `u8` realm type plus a `u8` lock byte.
///
/// # Errors
/// Returns the underlying I/O error, or `InvalidData` for the wrong command byte or a non-UTF-8
/// name.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:888-1024)
pub fn read_realm_list_response(
    r: &mut impl Read,
    generation: Generation,
) -> io::Result<Vec<String>> {
    let command = read_u8(r)?;
    if command != CMD_REALM_LIST {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected CMD_REALM_LIST, got {command:#04X}"),
        ));
    }
    let _size = read_u16_le(r)?;
    let _unused = read_u32_le(r)?;
    let count = match generation {
        Generation::Vanilla => u16::from(read_u8(r)?),
        Generation::Modern => read_u16_le(r)?,
    };
    let mut names = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        match generation {
            Generation::Vanilla => {
                let _realm_type = read_u32_le(r)?;
            }
            Generation::Modern => {
                let _realm_type = read_u8(r)?;
                let _locked = read_u8(r)?;
            }
        }
        let flags = read_u8(r)?;
        names.push(read_cstring(r)?);
        let _address = read_cstring(r)?;
        let mut population = [0_u8; 4];
        r.read_exact(&mut population)?;
        let _character_count = read_u8(r)?;
        let _category = read_u8(r)?;
        let _realm_id = read_u8(r)?;
        // A 2.4.3+ `REALM_FLAG_SPECIFYBUILD` row trails `major`, `minor`, `bugfix` and the `u16`
        // build (a vanilla one carries the version in its name instead).
        // upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:1012-1018)
        if generation == Generation::Modern && flags & super::REALM_FLAG_SPECIFYBUILD != 0 {
            let mut build = [0_u8; 5];
            r.read_exact(&mut build)?;
        }
    }
    Ok(names)
}
