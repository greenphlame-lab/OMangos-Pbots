//! vanilla-world library: the world server's configuration, character model, and TCP server,
//! exposed so the binary and the end-to-end tests can share them. The world wire protocol itself is
//! provided by the `wow_world_messages` crate and the header cipher by `wow_srp`.
//!
//! Start at [`server`] — every `CMSG_*` the client sends is dispatched there, and its module doc is
//! the map. Gameplay itself is in the `world_core` crate; this binary is the socket, the session and
//! the handful of subsystems the client talks to before it belongs to a map:
//!
//! - [`server`] — listener, world handshake, and all three opcode dispatch points.
//! - [`query`] — the `CMSG_*_QUERY` responses (creature, item, quest, page text, ...).
//! - [`addons`] — the `SMSG_ADDON_INFO` block built during the handshake.
//! - [`accountdata`] — per-account UI blobs the client stores server-side.
//! - [`gmticket`] — player-facing GM ticket create/read/update.
//! - [`census`] — the online-population sampler behind the portal and metrics.
//! - [`admin`] — the loopback gRPC control plane `mangos-admin` drives.
//! - [`config`] — the `WORLD_`-prefixed config; `docs/config/world.example.toml` is generated from it.

pub mod accountdata;
pub mod addons;
pub mod admin;
pub mod census;
pub mod config;
pub mod gmticket;
#[cfg(feature = "playerbots")]
pub mod playerbots;
pub mod query;
pub mod server;

#[cfg(test)]
mod e2e;
