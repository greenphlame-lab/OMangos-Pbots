//! Headless "fake humans" for OMaNGOS bot work (design D33: live proof is driven, not hoped for).
//!
//! A [`Human`] is a real 1.12.1 client session over benilla-protocol (SRP6 logon, the world
//! handshake, the `MSG_MOVE_*` stream and the acks the server demands), with a small
//! [`Mirror`] of what that client sees. Scenarios script humans with the async API and assert on
//! the bots both on the wire (what the human sees) and in their brains, through the world's
//! read-only inspect gRPC ([`Inspect`]).
//!
//! ```no_run
//! # async fn demo() -> anyhow::Result<()> {
//! use fakehuman::{Human, ServerConfig};
//! let human = Human::login(&ServerConfig::default(), "gm", "gm", "Fakehuman").await?;
//! human.gm(".go xyz -8949.95 -132.493 83.5312 0").await?;
//! human.walk_forward(40.0).await?;
//! human.logout().await?;
//! # Ok(())
//! # }
//! ```

pub mod character;
pub mod error;
#[cfg(test)]
mod fake_world;
pub mod human;
pub mod inspect;
pub mod mirror;
pub mod path;
pub mod scenario;
pub mod session;
pub mod texts;

pub use character::{CharSpec, Class, Faction, Race};
pub use error::HumanError;
pub use human::Human;
pub use inspect::{Inspect, InspectError};
pub use mirror::Mirror;
pub use session::{CharacterChoice, Created, ServerConfig};
