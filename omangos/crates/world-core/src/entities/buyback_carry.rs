//! The vendor-buyback ring a player carries with them across a far teleport.
//!
//! The live 12-slot ring is per-map state (`world::buyback_state::BuybackState`), but upstream keeps
//! it on the `Player` object itself — `m_items[BUYBACK_SLOT_START..BUYBACK_SLOT_END]` plus the
//! `PLAYER_FIELD_VENDORBUYBACK_SLOT_1` / `PLAYER_FIELD_BUYBACK_PRICE_1` /
//! `PLAYER_FIELD_BUYBACK_TIMESTAMP_1` field triples. `Player::TeleportTo`'s far arm moves that live
//! object between maps and never touches those slots, so a portal, boat or hearthstone leaves the
//! buyback tab exactly as it was. This type is how the port carries the same state over its own map
//! boundary: `leave` lifts the ring out of the departing map onto the player, and `enter` reinstalls
//! it into the destination map (and replays the item creates + field triples the fresh client-side
//! world needs).
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::AddItemToBuyBackSlot` — the ring and its
//! fields live on `Player`, so `Player::TeleportTo` carries them.

use super::OwnedItem;

/// One occupied buyback slot in transit between two maps.
#[derive(Debug, Clone)]
pub struct CarriedBuybackSlot {
    /// The slot's index in the 12-entry ring (`slot - BUYBACK_SLOT_START`).
    pub index: u8,
    /// The parked item object — still alive and still known to the client's item cache.
    pub item: OwnedItem,
    /// What buying it back costs (`PLAYER_FIELD_BUYBACK_PRICE_1 + index`).
    pub price: u32,
    /// The login-relative expiry stamp written at the sale
    /// (`PLAYER_FIELD_BUYBACK_TIMESTAMP_1 + index`). Carried verbatim rather than recomputed: the
    /// reference writes this field once, in `AddItemToBuyBackSlot`, and a teleport never rewrites it.
    pub stamp: u32,
    /// The monotonic overwrite age that decides which slot a full ring evicts.
    pub seq: u64,
}

/// A player's whole buyback ring in transit: the occupied slots plus the rotating write cursor.
/// Empty for a fresh login (nothing has been sold yet) and for a logout (the session's buyback dies
/// with it, exactly as `Player::_SaveInventory` deletes the parked instances).
#[derive(Debug, Clone, Default)]
pub struct CarriedBuyback {
    /// The occupied slots, in no particular order (each carries its own ring index).
    pub slots: Vec<CarriedBuybackSlot>,
    /// The rotating write cursor (`Player::m_currentBuybackSlot`, 0-based).
    pub cursor: u8,
}

impl CarriedBuyback {
    /// Whether there is nothing to carry — the common case, so callers can skip the whole restore.
    /// A parked cursor counts: a player who sold and then bought everything back still has
    /// `m_currentBuybackSlot` advanced, and that decides where the next sale lands.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.cursor == 0
    }
}
