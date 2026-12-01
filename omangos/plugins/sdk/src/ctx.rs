//! Event-scoped contexts — capabilities as types.
//!
//! Each event family gets a context that exposes exactly what that event has: [`EventCtx`] for
//! plain player events (`.player()`), [`GossipCtx`] for gossip (adds `.source()`). Accessors are
//! total — no `Option` on something the event always carries. Handles returned by a context
//! borrow the context's lifetime, so they cannot escape the callback at compile time.
//!
//! The contexts are pure SDK sugar: the WIT exports still receive `borrow<player>` plus params;
//! the generated event shim assembles the context.

use crate::mangos::scripting::game_types::{self, GossipSource};
use crate::player::Player;

/// Context for plain player events (`on_login`, `on_profession_learned`, commands).
pub struct EventCtx<'e> {
    player: &'e game_types::Player,
}

impl<'e> EventCtx<'e> {
    /// Builds the context from an event's borrow handle. Called by the generated shim.
    #[doc(hidden)]
    #[must_use]
    pub fn new(player: &'e game_types::Player) -> Self {
        Self { player }
    }

    /// The player this event is about.
    #[must_use]
    pub fn player(&self) -> Player<'e> {
        Player::new(self.player)
    }
}

/// Context for gossip events (`on_gossip_hello`, `on_gossip_select`): the player plus the menu
/// source (the NPC, or the player's own self-menu).
pub struct GossipCtx<'e> {
    player: &'e game_types::Player,
    source: GossipSource,
}

impl<'e> GossipCtx<'e> {
    /// Builds the context from an event's borrow handle and the gossip source. Called by the
    /// generated shim.
    #[doc(hidden)]
    #[must_use]
    pub fn new(player: &'e game_types::Player, source: GossipSource) -> Self {
        Self { player, source }
    }

    /// The player interacting with the menu.
    #[must_use]
    pub fn player(&self) -> Player<'e> {
        Player::new(self.player)
    }

    /// Where the menu was opened — a creature (by guid) or the player's own self-menu.
    #[must_use]
    pub fn source(&self) -> GossipSource {
        self.source
    }
}
