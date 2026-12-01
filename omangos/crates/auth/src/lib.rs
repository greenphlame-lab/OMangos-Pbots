//! Realm-server authentication for the 1.12.1 logon protocol.
//!
//! This crate provides the cryptographic and command core the servers build on:
//!
//! - [`LogonChallenge`] / [`make_credentials`] — the vanilla SRP6 server handshake (challenge → proof)
//!   over the `wow_srp` crate, exchanging fixed-width little-endian fields with the client.
//!
//! The realm-protocol command bytes and result codes are provided by `wow_login_messages` (realmd) and
//! the world `SMSG_AUTH_RESPONSE` by `wow_world_messages` (the world server), so this crate no longer
//! models them. The world-session re-authentication digest and the world packet-header cipher are
//! provided directly by `wow_srp::vanilla_header` and used in the world server. The wire packet layouts
//! (logon challenge/proof, realm list) are assembled in the binaries, where they are exercised against
//! the client and the C++ golden captures.

#![warn(missing_docs)]

mod account;
mod reconnect;
pub mod second_factor;
mod srp;

pub use account::{AccountKind, CreateAccountError, create_account};
pub use reconnect::{RECONNECT_DATA_LEN, ReconnectChallenge};
pub use srp::{
    Challenge, Credentials, InvalidCredentialString, KEY_LEN, LogonChallenge, SESSION_KEY_LEN,
    Srp6Error, VerifiedProof, make_credentials, verify_password,
};
