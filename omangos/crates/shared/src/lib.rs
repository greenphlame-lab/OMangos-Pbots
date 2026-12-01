//! Expansion-agnostic primitives shared across the OMaNGOS workspace.
//!
//! This crate holds the small, dependency-light value types that nearly every other crate needs and
//! that carry no gameplay or protocol behaviour of their own — starting with [`ObjectGuid`], the
//! 64-bit handle the client and server use to identify every object in the world.
//!
//! Serialization of these types (packed-GUID encoding, `ByteBuffer` integration) lives in the
//! `protocol` crate, keeping this crate free of any wire-format concerns.
//!
//! It also carries [`build_info`], the revision this binary was built from. That lives here for the
//! same reason [`ObjectGuid`] does: it is needed at both ends of the workspace (the world server's
//! `realm.uptime` row and `world-core`'s bug-report snapshot) and depends on nothing.

#![warn(missing_docs)]

pub mod build_info;
pub mod first_build;
mod guid;
pub mod lfg_roles;

pub use guid::{HighGuid, ObjectGuid, TypeId};
