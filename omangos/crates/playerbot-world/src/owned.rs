//! Owned list returned from the list-yielding `World` methods.
//!
//! A plain `Box<[T]>` wrapper — the production `World` impl builds these in
//! native Rust, so there are no raw pointers, no `unsafe`, and no free
//! callbacks. The public surface (`len`, `is_empty`, `as_slice`, `Deref`,
//! `IntoIterator`, `empty`, `from_boxed_slice`) is what the AI consumes.
//!
//! The returned lists own their storage and carry no lifetime parameter, so a
//! caller can iterate one while issuing `&mut self` `World` commands — the
//! list does not borrow the `World`. This is what keeps the `&mut self`
//! `World` trait tractable (`docs/porting/PLAYERBOTS.md` D2/D9).

use core::ops::Deref;

use crate::pod::{
    BotAuraInfo, BotInventoryItem, BotQuestInfo, BotReputationEntry, BotSkillEntry, BotTalentEntry,
    BotTaxiNode, BotThreatEntry, BotTravelDest, UnitHandle,
};

/// An owned, immutable list of POD elements handed back from a `World` query.
pub struct OwnedList<T> {
    items: Box<[T]>,
}

impl<T> OwnedList<T> {
    /// An empty list.
    #[inline]
    #[must_use]
    pub fn empty() -> Self {
        Self {
            items: Box::from([]),
        }
    }

    /// Wrap an already-allocated boxed slice.
    #[inline]
    #[must_use]
    pub fn from_boxed_slice(items: Box<[T]>) -> Self {
        Self { items }
    }

    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[inline]
    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.items
    }
}

impl<T> Default for OwnedList<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T> Deref for OwnedList<T> {
    type Target = [T];
    #[inline]
    fn deref(&self) -> &[T] {
        &self.items
    }
}

impl<'b, T> IntoIterator for &'b OwnedList<T> {
    type Item = &'b T;
    type IntoIter = core::slice::Iter<'b, T>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl<T: core::fmt::Debug> core::fmt::Debug for OwnedList<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.as_slice()).finish()
    }
}

impl<T> From<Vec<T>> for OwnedList<T> {
    #[inline]
    fn from(v: Vec<T>) -> Self {
        Self::from_boxed_slice(v.into_boxed_slice())
    }
}

// ── Type aliases ─────────────────────────────────────────────────────────────

pub type AuraList = OwnedList<BotAuraInfo>;
pub type ThreatList = OwnedList<BotThreatEntry>;
pub type UnitList = OwnedList<UnitHandle>;
pub type QuestLog = OwnedList<BotQuestInfo>;
pub type GatherableList = OwnedList<u64>;
pub type BotSpellList = OwnedList<u32>;
pub type TaxiNodeList = OwnedList<BotTaxiNode>;
pub type TalentList = OwnedList<BotTalentEntry>;
pub type ReputationList = OwnedList<BotReputationEntry>;
pub type SkillList = OwnedList<BotSkillEntry>;
pub type TravelDestList = OwnedList<BotTravelDest>;
pub type InventoryList = OwnedList<BotInventoryItem>;
pub type OwnedCString = OwnedList<core::ffi::c_char>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_list_is_empty() {
        let l: OwnedList<u32> = OwnedList::empty();
        assert_eq!(l.len(), 0);
        assert!(l.is_empty());
        assert_eq!(l.as_slice(), &[] as &[u32]);
    }

    #[test]
    fn boxed_list_exposes_its_elements() {
        let l = OwnedList::from_boxed_slice(vec![1u32, 2, 3].into_boxed_slice());
        assert_eq!(l.len(), 3);
        assert_eq!(&*l, &[1, 2, 3]);
    }

    #[test]
    fn iter_via_ref() {
        let l: OwnedList<u32> = vec![1u32, 2, 3].into();
        let sum: u32 = (&l).into_iter().sum();
        assert_eq!(sum, 6);
    }
}
