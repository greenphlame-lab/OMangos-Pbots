//! The `Item` proxy — an owned, event-scoped handle to an item.
//!
//! Unlike [`Player`](crate::player::Player), an item can be deleted mid-callback (by the plugin's
//! own `remove_item`, or another effect), so **every accessor is fallible** — a stale handle is an
//! `Err(Stale)`, handled, never a trap. The handle is owned by the guest and released when
//! dropped; the `'e` lifetime keeps it from escaping the event.

use core::marker::PhantomData;

use crate::mangos::scripting::game_types::{self, Stale};

/// An item, valid only within the event callback. Owned (released on drop), fallible on every
/// access (the item may be gone).
pub struct Item<'e> {
    inner: game_types::Item,
    _event: PhantomData<&'e ()>,
}

impl<'e> Item<'e> {
    /// Wraps an owned host item handle, scoping it to the event. Called by the `Player` proxy.
    pub(crate) fn new(inner: game_types::Item) -> Self {
        Self {
            inner,
            _event: PhantomData,
        }
    }

    /// Borrows the raw host handle, for the `Player` methods that take `borrow<item>`.
    pub(crate) fn handle(&self) -> &game_types::Item {
        &self.inner
    }

    /// The item's template entry id, or `Err` if the item is gone.
    ///
    /// # Errors
    /// Returns [`Stale`] if the item was deleted before this call.
    pub fn entry(&self) -> Result<u32, Stale> {
        self.inner.entry()
    }

    /// The stack count, or `Err` if the item is gone.
    ///
    /// # Errors
    /// Returns [`Stale`] if the item was deleted before this call.
    pub fn count(&self) -> Result<u32, Stale> {
        self.inner.count()
    }

    /// The item's item-level, or `Err` if the item is gone.
    ///
    /// # Errors
    /// Returns [`Stale`] if the item was deleted before this call.
    pub fn item_level(&self) -> Result<u32, Stale> {
        self.inner.item_level()
    }

    /// The item's template subclass — e.g. the weapon type (sword, mace, bow, …), for a
    /// weapon-class-specific check before enchanting.
    ///
    /// # Errors
    /// Returns [`Stale`] if the item was deleted before this call.
    pub fn sub_class(&self) -> Result<u32, Stale> {
        self.inner.sub_class()
    }

    /// Applies permanent enchant `enchant_id` (a `SpellItemEnchantment.dbc` id) to the item,
    /// replacing any existing one; `0` clears it. Bonuses apply immediately and persist. Like
    /// `Item:SetEnchantment(id, 0)` / `Item:ClearEnchantment(0)`.
    ///
    /// # Errors
    /// Returns [`Stale`] if the item was deleted before this call.
    pub fn set_permanent_enchant(&self, enchant_id: u32) -> Result<(), Stale> {
        self.inner.set_permanent_enchant(enchant_id)
    }
}
