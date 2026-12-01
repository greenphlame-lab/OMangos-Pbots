//! realmd library: the realm (authentication) server's configuration and TCP server, exposed so the
//! binary and the end-to-end tests can share them. The login wire protocol is provided by the
//! `wow_login_messages` crate and the SRP6 cryptography by the `auth` crate.

pub mod admin;
pub mod config;
#[cfg(feature = "metrics")]
pub mod metrics;
pub mod server;

#[cfg(test)]
mod e2e;
