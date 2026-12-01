//! The vanilla SRP6 *reconnect* handshake.
//!
//! upstream: classic/src/realmd/AuthSocket.cpp (`_HandleReconnectChallenge`, `_HandleReconnectProof`)
//!
//! When a client already holds a session key `K` (for example after a bounce from the world server),
//! it skips the full password exchange and proves possession of `K` instead. The server sends 16 random
//! bytes (`R1` server challenge), the client replies with its own 16 random bytes (`R2` client proof
//! data) and `SHA1(login | clientData | serverData | K)`. The server recomputes the same digest and
//! compares.
//!
//! `wow_srp` implements this digest internally (`calculate_reconnect_proof`) but only exposes it through
//! [`wow_srp::server::SrpServer`], which can only be obtained by completing a *fresh* logon — it has no
//! constructor from a stored session key. Reconnect, by definition, has only the username and the stored
//! `K`, so we recompute the one SHA1 here directly. The hash construction (field order, little-endian
//! widths, the SHA1 algorithm) is identical to `wow_srp`'s; only the surrounding plumbing differs.

use rand::TryRngCore;
use rand::rngs::OsRng;
use sha1::{Digest, Sha1};
use wow_srp::error::NormalizedStringError;
use wow_srp::normalized_string::NormalizedString;

use crate::srp::{PROOF_LEN, SESSION_KEY_LEN};

/// Byte length of the random reconnect challenge/proof data (`R1`/`R2`).
pub const RECONNECT_DATA_LEN: usize = wow_srp::RECONNECT_CHALLENGE_DATA_LENGTH as usize;

/// An in-progress reconnect: the normalized login, the stored session key, and the 16 random bytes the
/// server sent as its challenge. Kept on the connection between the reconnect-challenge and
/// reconnect-proof steps.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleReconnectChallenge` (`_reconnectProof`)
pub struct ReconnectChallenge {
    login: NormalizedString,
    session_key: [u8; SESSION_KEY_LEN],
    server_data: [u8; RECONNECT_DATA_LEN],
}

impl ReconnectChallenge {
    /// Begins a reconnect for `username` whose stored session key is `session_key`, generating fresh
    /// cryptographically random server-challenge bytes (`_reconnectProof.SetRand(16 * 8)`).
    ///
    /// # Errors
    /// Returns [`NormalizedStringError`] if the username cannot be normalized.
    ///
    /// # Panics
    /// Panics if the OS CSPRNG (`getrandom`) cannot provide entropy, which does not occur on a
    /// functioning system.
    pub fn generate(
        username: &str,
        session_key: [u8; SESSION_KEY_LEN],
    ) -> Result<Self, NormalizedStringError> {
        let mut server_data = [0u8; RECONNECT_DATA_LEN];
        OsRng
            .try_fill_bytes(&mut server_data)
            .expect("OS CSPRNG must provide reconnect challenge bytes");
        Self::with_server_data(username, session_key, server_data)
    }

    /// Begins a reconnect with caller-provided `server_data` (the 16 random bytes sent to the client).
    /// Prefer [`generate`](Self::generate) outside tests, which sources `server_data` from the OS CSPRNG.
    ///
    /// # Errors
    /// Returns [`NormalizedStringError`] if the username cannot be normalized.
    pub fn with_server_data(
        username: &str,
        session_key: [u8; SESSION_KEY_LEN],
        server_data: [u8; RECONNECT_DATA_LEN],
    ) -> Result<Self, NormalizedStringError> {
        Ok(Self {
            login: NormalizedString::new(username)?,
            session_key,
            server_data,
        })
    }

    /// The 16 random server-challenge bytes (`R1`) to send in the reconnect-challenge response.
    #[must_use]
    pub fn server_data(&self) -> [u8; RECONNECT_DATA_LEN] {
        self.server_data
    }

    /// Verifies the client's reconnect proof.
    ///
    /// Recomputes `SHA1(login | client_data | server_data | K)` and compares it to `client_proof`,
    /// matching the oracle's `_HandleReconnectProof` (AuthSocket.cpp:809-815). Returns `true` on a match.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `_HandleReconnectProof`
    #[must_use]
    pub fn verify(
        &self,
        client_data: [u8; RECONNECT_DATA_LEN],
        client_proof: [u8; PROOF_LEN],
    ) -> bool {
        let digest: [u8; PROOF_LEN] = Sha1::new()
            .chain_update(self.login.as_ref().as_bytes())
            .chain_update(client_data)
            .chain_update(self.server_data)
            .chain_update(self.session_key)
            .finalize()
            .into();
        // The oracle compares with `memcmp` (AuthSocket.cpp:815); the proof the client just sent is an
        // ephemeral digest, not a stored secret, so a plain equality matches the reference behavior.
        digest == client_proof
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reference digest, computed the same way the client does, must verify.
    #[test]
    fn accepts_a_matching_reconnect_proof() {
        // Arrange: a known login, session key, and server/client random data.
        let login = "ALICE";
        let session_key = [0x11u8; SESSION_KEY_LEN];
        let server_data = [0x22u8; RECONNECT_DATA_LEN];
        let client_data = [0x33u8; RECONNECT_DATA_LEN];
        let expected: [u8; PROOF_LEN] = Sha1::new()
            .chain_update(login.as_bytes())
            .chain_update(client_data)
            .chain_update(server_data)
            .chain_update(session_key)
            .finalize()
            .into();
        let challenge =
            ReconnectChallenge::with_server_data(login, session_key, server_data).expect("login");

        // Act
        let ok = challenge.verify(client_data, expected);

        // Assert
        assert!(ok, "the client's own digest should verify");
    }

    #[test]
    fn rejects_a_wrong_reconnect_proof() {
        let challenge = ReconnectChallenge::with_server_data(
            "BOB",
            [0u8; SESSION_KEY_LEN],
            [1u8; RECONNECT_DATA_LEN],
        )
        .expect("login");

        let ok = challenge.verify([2u8; RECONNECT_DATA_LEN], [0xAAu8; PROOF_LEN]);

        assert!(!ok, "a garbage proof must be rejected");
    }

    #[test]
    fn normalizes_the_login_like_the_client() {
        // The client upper-cases the account name before hashing; lower-case input must match.
        let session_key = [0x44u8; SESSION_KEY_LEN];
        let server_data = [0x55u8; RECONNECT_DATA_LEN];
        let client_data = [0x66u8; RECONNECT_DATA_LEN];
        let expected: [u8; PROOF_LEN] = Sha1::new()
            .chain_update(b"CAROL")
            .chain_update(client_data)
            .chain_update(server_data)
            .chain_update(session_key)
            .finalize()
            .into();

        let challenge =
            ReconnectChallenge::with_server_data("carol", session_key, server_data).expect("login");

        assert!(challenge.verify(client_data, expected));
    }
}
