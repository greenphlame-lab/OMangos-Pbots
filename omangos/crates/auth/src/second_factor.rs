//! The per-account second logon factor: an account whose `token` holds a base32 TOTP secret must
//! also prove the current six-digit code. A 1.12 client (build `<= 6141`) is asked for it as a PIN
//! on the client's shuffled number grid; a 2.4.3+ client (build `>= 8606`) types it into the
//! authenticator box.
//!
//! upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (:495-526),
//! `_HandleLogonProof` (:592-640), `AuthSocket::VerifyPinData` (:1068-1135) and
//! `AuthSocket::generateToken` (:1172-1196); classic/src/shared/Auth/base32.cpp `base32_decode`

use rand::TryRngCore;
use rand::rngs::OsRng;
use sha1::{Digest, Sha1};

/// `SECURITY_FLAG_PIN`: the challenge asks for a PIN on the number grid.
/// upstream: classic/src/realmd/AuthSocket.cpp `SecurityFlags`
pub const SECURITY_FLAG_PIN: u8 = 0x01;

/// `SECURITY_FLAG_AUTHENTICATOR`: the challenge asks for an authenticator code.
/// upstream: classic/src/realmd/AuthSocket.cpp `SecurityFlags`
pub const SECURITY_FLAG_AUTHENTICATOR: u8 = 0x04;

/// The most authenticator key bytes a client may send.
/// upstream: `_HandleLogonProof`'s `*pinCount > 16` guard
pub const MAX_AUTHENTICATOR_KEYS: u8 = 16;

/// The security flags the logon challenge advertises for an account: none without a token, the
/// authenticator for a 2.4.3+ client, the PIN grid for a 1.12 client. (A build between the two
/// gets nothing.)
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (:495-501)
#[must_use]
pub fn security_flags(token: &str, build: u16) -> u8 {
    if token.is_empty() {
        0
    } else if build <= 6141 {
        SECURITY_FLAG_PIN
    } else if build >= 8606 {
        SECURITY_FLAG_AUTHENTICATOR
    } else {
        0
    }
}

/// Decodes a base32 secret into `out`, the way upstream's `base32_decode` does: whitespace and
/// `-` are skipped, `0`/`1`/`8` read as `O`/`L`/`B`, either case is accepted, and an invalid
/// character stops the decode (what was decoded so far stays, the rest of `out` stays zero).
///
/// upstream: classic/src/shared/Auth/base32.cpp `base32_decode`
fn base32_decode(encoded: &str, out: &mut [u8]) {
    let mut buffer: u32 = 0;
    let mut bits_left = 0_u32;
    let mut count = 0_usize;
    for byte in encoded.bytes() {
        if count >= out.len() {
            break;
        }
        if matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | b'-') {
            continue;
        }
        let byte = match byte {
            b'0' => b'O',
            b'1' => b'L',
            b'8' => b'B',
            other => other,
        };
        let digit = if byte.is_ascii_alphabetic() {
            (byte & 0x1F) - 1
        } else if (b'2'..=b'7').contains(&byte) {
            byte - b'2' + 26
        } else {
            return;
        };
        buffer = (buffer << 5) | u32::from(digit);
        bits_left += 5;
        if bits_left >= 8 {
            if let Some(slot) = out.get_mut(count) {
                *slot = u8::try_from((buffer >> (bits_left - 8)) & 0xFF).unwrap_or(0);
            }
            count += 1;
            bits_left -= 8;
        }
    }
}

/// HMAC-SHA1 (RFC 2104) of `message` under `key`.
fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    const BLOCK: usize = 64;
    let mut block = [0_u8; BLOCK];
    let digest: [u8; 20];
    let key = if key.len() > BLOCK {
        digest = Sha1::digest(key).into();
        &digest[..]
    } else {
        key
    };
    for (slot, byte) in block.iter_mut().zip(key) {
        *slot = *byte;
    }
    let inner_pad: Vec<u8> = block.iter().map(|byte| byte ^ 0x36).collect();
    let outer_pad: Vec<u8> = block.iter().map(|byte| byte ^ 0x5C).collect();
    let inner: [u8; 20] = Sha1::new()
        .chain_update(&inner_pad)
        .chain_update(message)
        .finalize()
        .into();
    Sha1::new()
        .chain_update(&outer_pad)
        .chain_update(inner)
        .finalize()
        .into()
}

/// The account's current six-digit TOTP code (RFC 6238, SHA-1, 30-second steps) for the base32
/// secret `token` at `unix_time`. The decoded key is the full `(len + 7) / 8 * 5`-byte buffer
/// upstream allocates, zero-padded.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `AuthSocket::generateToken` (:1172-1196)
#[must_use]
pub fn totp(token: &str, unix_time: u64) -> u32 {
    let mut key = vec![0_u8; token.len().div_ceil(8) * 5];
    base32_decode(token, &mut key);
    let challenge = (unix_time / 30).to_be_bytes();
    let mac = hmac_sha1(&key, &challenge);
    let [.., last] = mac;
    let offset = usize::from(last & 0x0F);
    let mut word = [0_u8; 4];
    for (slot, byte) in word.iter_mut().zip(mac.iter().skip(offset)) {
        *slot = *byte;
    }
    let truncated = u32::from_be_bytes(word) & 0x7FFF_FFFF;
    truncated % 1_000_000
}

/// The integer at the front of an authenticator key string, as C's `atoi` reads it: leading
/// whitespace, an optional sign, then decimal digits up to the first non-digit (`0` when there
/// are none).
///
/// upstream: `_HandleLogonProof`'s `atoi((const char*)keys->data())`
#[must_use]
pub fn atoi(keys: &[u8]) -> i64 {
    let mut rest = keys
        .iter()
        .copied()
        .skip_while(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C))
        .peekable();
    let negative = match rest.peek() {
        Some(b'-') => {
            rest.next();
            true
        }
        Some(b'+') => {
            rest.next();
            false
        }
        _ => false,
    };
    let mut value: i64 = 0;
    for byte in rest.take_while(u8::is_ascii_digit) {
        value = value
            .saturating_mul(10)
            .saturating_add(i64::from(byte - b'0'));
    }
    if negative { -value } else { value }
}

/// The PIN challenge sent with a 1.12 logon challenge: the grid seed that shuffles the client's
/// number pad (always `0` upstream, which leaves it in order) and 16 random server salt bytes.
///
/// upstream: `_HandleLogonChallenge` (:505-514) — `m_gridSeed = 0`,
/// `m_serverSecuritySalt.SetRand(16 * 8)`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinChallenge {
    /// The grid seed.
    pub grid_seed: u32,
    /// The server security salt.
    pub server_salt: [u8; 16],
}

impl PinChallenge {
    /// A PIN challenge with upstream's zero grid seed and a fresh random salt.
    ///
    /// # Panics
    /// Panics if the OS CSPRNG (`getrandom`) cannot provide entropy, which does not occur on a
    /// functioning system.
    #[must_use]
    pub fn generate() -> Self {
        let mut server_salt = [0_u8; 16];
        OsRng
            .try_fill_bytes(&mut server_salt)
            .expect("OS CSPRNG must provide the PIN salt");
        Self {
            grid_seed: 0,
            server_salt,
        }
    }

    /// The order the client lays the digits 0-9 out in for this grid seed.
    ///
    /// upstream: the "remap the grid" loop of `AuthSocket::VerifyPinData` (:1070-1093)
    #[must_use]
    pub fn remapped_grid(&self) -> [u8; 10] {
        let mut grid: Vec<u8> = (0..10).collect();
        let mut remapped = [0_u8; 10];
        let mut seed = self.grid_seed;
        for (slot, remaining) in remapped.iter_mut().zip((1..=10_u32).rev()) {
            let remainder = usize::try_from(seed % remaining).unwrap_or(0);
            seed /= remaining;
            *slot = grid.remove(remainder);
        }
        remapped
    }

    /// Whether the client's PIN proof — `SHA1(client_salt | SHA1(server_salt | grid keys))`, where
    /// the grid keys are the ASCII positions of the PIN's digits on the shuffled grid — matches
    /// `pin`. A PIN of fewer than 4 or more than 10 digits (after its leading zeros fall away, as
    /// upstream reads it as a number) never matches.
    ///
    /// Upstream hashes `BigNumber::AsByteArray()` of the salt and of the inner digest, which drops
    /// their high zero bytes, so a salt or digest ending in `0x00` (1 in 256 logons each) makes a
    /// correct PIN fail. This hashes the full 16 and 20 bytes the client hashes. See
    /// `UPSTREAM_BUGS.md` (the 1.12 PIN check drops zero bytes from its hashes and answers in the
    /// four-byte form).
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `AuthSocket::VerifyPinData` (:1068-1135)
    #[must_use]
    pub fn verify(&self, pin: u32, client_salt: &[u8; 16], client_hash: &[u8; 20]) -> bool {
        let digits: Vec<u8> = pin.to_string().bytes().map(|digit| digit - b'0').collect();
        if pin == 0 || !(4..=10).contains(&digits.len()) {
            return false;
        }
        let grid = self.remapped_grid();
        let keys: Vec<u8> = digits
            .iter()
            .map(|digit| {
                let position = grid.iter().position(|cell| cell == digit).unwrap_or(0);
                b'0' + u8::try_from(position).unwrap_or(0)
            })
            .collect();
        let inner: [u8; 20] = Sha1::new()
            .chain_update(self.server_salt)
            .chain_update(&keys)
            .finalize()
            .into();
        let outer: [u8; 20] = Sha1::new()
            .chain_update(client_salt)
            .chain_update(inner)
            .finalize()
            .into();
        &outer == client_hash
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PinChallenge, SECURITY_FLAG_AUTHENTICATOR, SECURITY_FLAG_PIN, atoi, security_flags, totp,
    };
    use sha1::{Digest, Sha1};

    /// RFC 6238's SHA-1 seed `12345678901234567890`, base32-encoded.
    const RFC_SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    /// The RFC 6238 SHA-1 vectors, cut to six digits as upstream's `% 1000000` does.
    /// upstream: `AuthSocket::generateToken`
    #[test]
    fn totp_matches_the_rfc_6238_vectors() {
        assert_eq!(totp(RFC_SECRET, 59), 287_082);
        assert_eq!(totp(RFC_SECRET, 1_111_111_109), 81_804);
        assert_eq!(totp(RFC_SECRET, 1_234_567_890), 5_924);
        assert_eq!(totp(RFC_SECRET, 2_000_000_000), 279_037);
    }

    /// Lower case, separators and the misread `0`/`1`/`8` decode the same secret.
    /// upstream: classic/src/shared/Auth/base32.cpp `base32_decode`
    #[test]
    fn a_loosely_typed_secret_decodes_the_same() {
        assert_eq!(
            totp("gezd-gnbv gy3t-qojq gezd-gnbv gy3t-qojq", 59),
            totp(RFC_SECRET, 59)
        );
    }

    /// Only an account with a token is challenged: by PIN on a 1.12 client, by authenticator on
    /// 2.4.3+.
    /// upstream: `_HandleLogonChallenge` (:495-501)
    #[test]
    fn the_challenge_asks_for_the_factor_the_build_has() {
        assert_eq!(security_flags("", 5875), 0);
        assert_eq!(security_flags(RFC_SECRET, 5875), SECURITY_FLAG_PIN);
        assert_eq!(security_flags(RFC_SECRET, 6141), SECURITY_FLAG_PIN);
        assert_eq!(
            security_flags(RFC_SECRET, 8606),
            SECURITY_FLAG_AUTHENTICATOR
        );
        assert_eq!(
            security_flags(RFC_SECRET, 12340),
            SECURITY_FLAG_AUTHENTICATOR
        );
    }

    /// Seed 0 leaves the grid in order; seed 1 swaps the first two cells.
    /// upstream: `AuthSocket::VerifyPinData`'s remap loop
    #[test]
    fn the_grid_seed_shuffles_the_number_pad() {
        let challenge = |grid_seed| PinChallenge {
            grid_seed,
            server_salt: [0; 16],
        };
        assert_eq!(challenge(0).remapped_grid(), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(challenge(1).remapped_grid(), [1, 0, 2, 3, 4, 5, 6, 7, 8, 9]);
    }

    /// The client's proof for the right PIN verifies; a wrong PIN, a wrong client salt and a PIN
    /// of fewer than four digits do not.
    /// upstream: `AuthSocket::VerifyPinData`
    #[test]
    fn the_pin_proof_verifies_only_the_right_pin() {
        let challenge = PinChallenge {
            grid_seed: 1,
            server_salt: [7; 16],
        };
        let client_salt = [3_u8; 16];
        // PIN 1034 on the seed-1 grid [1, 0, 2, …] is typed at positions 0, 1, 3, 4.
        let inner: [u8; 20] = Sha1::new()
            .chain_update([7_u8; 16])
            .chain_update(b"0134")
            .finalize()
            .into();
        let hash: [u8; 20] = Sha1::new()
            .chain_update(client_salt)
            .chain_update(inner)
            .finalize()
            .into();

        assert!(challenge.verify(1034, &client_salt, &hash));
        assert!(!challenge.verify(1035, &client_salt, &hash));
        assert!(!challenge.verify(1034, &[4; 16], &hash));
        assert!(!challenge.verify(134, &client_salt, &hash), "three digits");
    }

    /// `atoi` reads the leading integer and stops at the first non-digit.
    #[test]
    fn atoi_reads_the_leading_integer() {
        assert_eq!(atoi(b"287082"), 287_082);
        assert_eq!(atoi(b"  042x9"), 42);
        assert_eq!(atoi(b"-12"), -12);
        assert_eq!(atoi(b"abc"), 0);
    }
}
