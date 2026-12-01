//! The vanilla SRP6 server-side handshake, backed by the `wow_srp` crate.
//!
//! upstream: classic/src/realmd/AuthSocket.cpp (`_HandleLogonChallenge`, `_HandleLogonProof`)
//!
//! The retail 1.12 client speaks a non-standard SRP6 variant (256-bit modulus `N`, generator `7`,
//! WoW-specific SHA1 hashing). `wow_srp` implements exactly that variant and — crucially — generates a
//! server public key `B` the retail client accepts (the previous general-purpose crate occasionally
//! produced keys the client rejected). This module is a thin adapter: it converts between the crate's
//! types and the fixed-width little-endian fields the wire protocol uses, and drives the two-step
//! server flow (challenge → proof).
//!
//! All large numbers are exchanged on the wire as fixed-width **little-endian** byte arrays, which is
//! exactly the representation `wow_srp` exposes.

use wow_srp::client::SrpClientChallenge;
use wow_srp::error::NormalizedStringError;
use wow_srp::normalized_string::NormalizedString;
use wow_srp::server::{SrpProof, SrpVerifier};
use wow_srp::{GENERATOR, LARGE_SAFE_PRIME_LITTLE_ENDIAN, PublicKey};

/// Byte length of the SRP6 large numbers on the wire: `N`, `B`, `A`, salt, verifier (256-bit).
pub const KEY_LEN: usize = wow_srp::PUBLIC_KEY_LENGTH as usize;
/// Byte length of an SRP6 proof (`M1`/`M2`) — a SHA1 digest.
pub const PROOF_LEN: usize = wow_srp::PROOF_LENGTH as usize;
/// Byte length of the derived session key `K` (interleaved SHA1 output).
pub const SESSION_KEY_LEN: usize = wow_srp::SESSION_KEY_LENGTH as usize;

/// An account's stored SRP6 secrets (what lives in the account database).
///
/// The byte arrays are **little-endian**, matching the wire and `wow_srp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Credentials {
    /// Per-account random salt `s` (little-endian).
    pub salt: [u8; KEY_LEN],
    /// Password verifier `v = g^x mod N` (little-endian).
    pub verifier: [u8; KEY_LEN],
}

/// Error normalizing an account name or password (non-ASCII, control characters, or empty/too long).
///
/// upstream-equivalent: the client only allows names/passwords the SRP6 normalization accepts.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("account name or password is not valid for SRP6 (must be non-empty printable ASCII)")]
pub struct InvalidCredentialString;

impl From<NormalizedStringError> for InvalidCredentialString {
    fn from(_: NormalizedStringError) -> Self {
        Self
    }
}

/// Error from verifying a client's SRP6 proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Srp6Error {
    /// The client's proof `M1` did not match (wrong password or tampering), or its public key `A` was
    /// invalid (zero or equal to the modulus).
    #[error("client SRP6 proof rejected")]
    ProofRejected,
}

/// Generates fresh SRP6 secrets for a new account, to be stored in the account database.
///
/// The username and password are normalized (upper-cased, validated) by `wow_srp`, matching the
/// reference server, so the verifier is compatible with logins from the retail client.
///
/// # Errors
/// Returns [`InvalidCredentialString`] if the username or password is empty or contains characters the
/// SRP6 normalization rejects.
pub fn make_credentials(
    username: &str,
    password: &str,
) -> Result<Credentials, InvalidCredentialString> {
    let username = NormalizedString::new(username)?;
    let password = NormalizedString::new(password)?;
    let verifier = SrpVerifier::from_username_and_password(username, password);
    Ok(Credentials {
        salt: *verifier.salt(),
        verifier: *verifier.password_verifier(),
    })
}

/// Verifies a plaintext password against an account's stored [`Credentials`] by running a full
/// SRP6 handshake locally, acting as both server and client.
///
/// This exists for the web portal, which receives the plaintext password over HTTPS and must check
/// it without a game client in the loop. The realm protocol never does this: there the client proves
/// knowledge of the password over the network via [`LogonChallenge`], and the server never sees the
/// plaintext. Because the verifier is reconstructed from the stored salt and verifier, the freshly
/// generated server and client ephemerals still produce matching proofs iff the password is correct.
///
/// Returns `false` for a wrong password, or for a username/password that fails SRP6 normalization
/// (non-empty printable ASCII).
#[must_use]
pub fn verify_password(username: &str, password: &str, credentials: &Credentials) -> bool {
    let Ok((challenge, pending)) = LogonChallenge::start(username, credentials) else {
        return false;
    };
    let (Ok(name), Ok(password)) = (
        NormalizedString::new(username),
        NormalizedString::new(password),
    ) else {
        return false;
    };
    let Ok(server_public) = PublicKey::from_le_bytes(challenge.server_public) else {
        return false;
    };
    let client = SrpClientChallenge::new(
        name,
        password,
        challenge.generator,
        challenge.prime,
        server_public,
        challenge.salt,
    );
    pending
        .verify(*client.client_public_key(), *client.client_proof())
        .is_ok()
}

/// The SRP6 values sent to the client in a logon-challenge response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Challenge {
    /// Server public ephemeral `B` (little-endian).
    pub server_public: [u8; KEY_LEN],
    /// Generator `g` (always 7 for the vanilla parameters).
    pub generator: u8,
    /// Safe prime modulus `N` (little-endian).
    pub prime: [u8; KEY_LEN],
    /// Per-account salt `s` (little-endian).
    pub salt: [u8; KEY_LEN],
}

/// An in-progress logon: holds the server's ephemeral key pair between the challenge and proof steps.
///
/// Created by [`LogonChallenge::start`] and consumed by [`LogonChallenge::verify`]; it must survive on
/// the connection until the client's logon-proof arrives.
pub struct LogonChallenge {
    proof: SrpProof,
}

impl LogonChallenge {
    /// Begins a logon handshake for an account, producing the [`Challenge`] to send and the
    /// [`LogonChallenge`] to keep for the proof step.
    ///
    /// # Errors
    /// Returns [`InvalidCredentialString`] if the username cannot be normalized.
    ///
    /// # Panics
    /// Panics only if the cryptographic RNG yields an invalid server key (all-zero or equal to the
    /// modulus) — a 2-in-2^256 event that indicates a compromised RNG, per `wow_srp`.
    pub fn start(
        username: &str,
        credentials: &Credentials,
    ) -> Result<(Challenge, Self), InvalidCredentialString> {
        let username = NormalizedString::new(username)?;
        let verifier =
            SrpVerifier::from_database_values(username, credentials.verifier, credentials.salt);
        let proof = verifier.into_proof();
        let challenge = Challenge {
            server_public: *proof.server_public_key(),
            generator: GENERATOR,
            prime: LARGE_SAFE_PRIME_LITTLE_ENDIAN,
            salt: *proof.salt(),
        };
        Ok((challenge, Self { proof }))
    }

    /// Verifies the client's public key `A` and proof `M1`, returning the server proof `M2` and the
    /// negotiated session key on success.
    ///
    /// # Errors
    /// Returns [`Srp6Error::ProofRejected`] if `A` is invalid or `M1` does not match (wrong password).
    pub fn verify(
        self,
        client_public: [u8; KEY_LEN],
        client_proof: [u8; PROOF_LEN],
    ) -> Result<VerifiedProof, Srp6Error> {
        let Ok(public_key) = PublicKey::from_le_bytes(client_public) else {
            return Err(Srp6Error::ProofRejected);
        };
        let Ok((server, server_proof)) = self.proof.into_server(public_key, client_proof) else {
            return Err(Srp6Error::ProofRejected);
        };
        Ok(VerifiedProof {
            server_proof,
            session_key: *server.session_key(),
        })
    }
}

/// The result of a successful logon proof: the server proof `M2` and the session key `K`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedProof {
    /// Server proof `M2` to send back to the client (a SHA1 digest).
    pub server_proof: [u8; PROOF_LEN],
    /// Negotiated session key `K` (little-endian), persisted for the world handshake.
    pub session_key: [u8; SESSION_KEY_LEN],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_verifies_a_valid_client_proof() {
        // Arrange: register an account, then drive the wow_srp client through the handshake.
        let credentials = make_credentials("alice", "secret").expect("valid credentials");
        let (challenge, pending) = LogonChallenge::start("alice", &credentials).expect("challenge");

        let client = SrpClientChallenge::new(
            NormalizedString::new("alice").expect("name"),
            NormalizedString::new("secret").expect("password"),
            challenge.generator,
            challenge.prime,
            PublicKey::from_le_bytes(challenge.server_public).expect("valid B"),
            challenge.salt,
        );

        // Act
        let verified = pending
            .verify(*client.client_public_key(), *client.client_proof())
            .expect("proof should verify");

        // Assert: the client accepts the server proof M2 (mutual authentication).
        assert!(client.verify_server_proof(verified.server_proof).is_ok());
    }

    #[test]
    fn server_rejects_a_garbage_proof() {
        let credentials = make_credentials("bob", "hunter2").expect("valid credentials");
        let (_challenge, pending) = LogonChallenge::start("bob", &credentials).expect("challenge");

        let result = pending.verify([0x11; KEY_LEN], [0x22; PROOF_LEN]);

        assert_eq!(result, Err(Srp6Error::ProofRejected));
    }

    #[test]
    fn make_credentials_produces_non_trivial_secrets() {
        let credentials = make_credentials("alice", "secret").expect("valid credentials");
        assert_ne!(credentials.salt, [0u8; KEY_LEN]);
        assert_ne!(credentials.verifier, [0u8; KEY_LEN]);
    }

    #[test]
    fn rejects_an_empty_account_name() {
        assert_eq!(make_credentials("", "secret"), Err(InvalidCredentialString));
    }

    #[test]
    fn verify_password_accepts_the_correct_password() {
        let credentials = make_credentials("alice", "secret").expect("valid credentials");

        assert!(verify_password("alice", "secret", &credentials));
    }

    #[test]
    fn verify_password_rejects_a_wrong_password() {
        let credentials = make_credentials("alice", "secret").expect("valid credentials");

        assert!(!verify_password("alice", "wrong", &credentials));
    }
}
