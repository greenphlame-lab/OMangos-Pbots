//! What can go wrong while driving a headless player.

use std::time::Duration;

/// A failure of one [`crate::Human`] operation.
#[derive(Debug, thiserror::Error)]
pub enum HumanError {
    /// Logging in or entering the world failed.
    #[error("login failed: {0}")]
    Login(String),
    /// A wait ran out before its condition held.
    #[error("timed out after {after:?} waiting for {what}")]
    Timeout { what: String, after: Duration },
    /// The world session is gone (the server closed the socket or we logged out).
    #[error("the world session ended: {0}")]
    SessionEnded(String),
    /// A walk stopped before its end (teleport, root, knockback, halt or a newer walk).
    #[error("walk interrupted: {0}")]
    WalkInterrupted(String),
    /// The server refused what we asked (a logout in combat, a GM command's error reply).
    #[error("refused by the server: {0}")]
    Refused(String),
    /// A socket or protocol error from benilla-protocol.
    #[error(transparent)]
    Wire(#[from] anyhow::Error),
}
