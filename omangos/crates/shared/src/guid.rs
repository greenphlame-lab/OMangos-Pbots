//! The 64-bit object handle ([`ObjectGuid`]) and its classifying enums.
//!
//! upstream: classic/src/game/Entities/ObjectGuid.{h,cpp}
//!
//! A GUID packs three fields into a `u64`:
//!
//! ```text
//!  bits 48..64  high-guid  (object class, e.g. Unit/Player/GameObject)
//!  bits 24..48  entry      (template id — only for high-guids that "have an entry")
//!  bits  0..24  counter    (per-class spawn counter)
//! ```
//!
//! For high-guids without an entry (Player, Item, Corpse, …) the counter occupies the full low
//! 32 bits and there is no entry field. A raw value of `0` is the empty/null GUID.

use std::fmt;

/// The object class encoded in the top 16 bits of an [`ObjectGuid`].
///
/// Values match the constants the retail 1.12 client uses, so a GUID built here is wire-identical
/// to one built by the reference server. `HIGHGUID_CONTAINER` is omitted because the client gives it
/// the same value as [`HighGuid::Item`] (`0x4000`); items and containers share the encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum HighGuid {
    /// Item or container instance.
    Item = 0x4000,
    /// Player character.
    Player = 0x0000,
    /// World object (chest, door, sign, …).
    GameObject = 0xF110,
    /// `GAMEOBJECT_TYPE_TRANSPORT` (elevators, local transports).
    Transport = 0xF120,
    /// Creature (NPC).
    Unit = 0xF130,
    /// Pet / guardian creature.
    Pet = 0xF140,
    /// Dynamic object (transient spell visuals, persistent area auras).
    DynamicObject = 0xF100,
    /// Player corpse.
    Corpse = 0xF101,
    /// `GAMEOBJECT_TYPE_MO_TRANSPORT` (cross-map ships/zeppelins).
    MoTransport = 0x1FC0,
}

impl HighGuid {
    /// Returns the [`HighGuid`] for a raw 16-bit value, or `None` if it is not a known class.
    #[must_use]
    pub const fn from_bits(bits: u16) -> Option<Self> {
        match bits {
            0x4000 => Some(Self::Item),
            0x0000 => Some(Self::Player),
            0xF110 => Some(Self::GameObject),
            0xF120 => Some(Self::Transport),
            0xF130 => Some(Self::Unit),
            0xF140 => Some(Self::Pet),
            0xF100 => Some(Self::DynamicObject),
            0xF101 => Some(Self::Corpse),
            0x1FC0 => Some(Self::MoTransport),
            _ => None,
        }
    }

    /// Whether GUIDs of this class carry a template `entry` (vs. using the full low 32 bits as the
    /// counter). Mirrors `ObjectGuid::HasEntry`; unknown classes are treated as having an entry.
    #[must_use]
    const fn bits_have_entry(bits: u16) -> bool {
        // The entry-less classes; everything else (including unknown values) has an entry.
        !matches!(bits, 0x4000 | 0x0000 | 0xF100 | 0xF101 | 0x1FC0)
    }

    /// The largest counter a class can hold: 24 bits when it has an entry, else the full 32 bits.
    #[must_use]
    const fn bits_max_counter(bits: u16) -> u32 {
        if Self::bits_have_entry(bits) {
            0x00FF_FFFF
        } else {
            0xFFFF_FFFF
        }
    }

    /// The [`TypeId`] this object class maps to. Mirrors `ObjectGuid::GetTypeId`.
    #[must_use]
    const fn bits_type_id(bits: u16) -> TypeId {
        match bits {
            0x4000 => TypeId::Item,
            0xF130 | 0xF140 => TypeId::Unit, // Unit and Pet are both units
            0x0000 => TypeId::Player,
            0xF110 | 0x1FC0 => TypeId::GameObject, // GameObject and MoTransport
            0xF100 => TypeId::DynamicObject,
            0xF101 => TypeId::Corpse,
            _ => TypeId::Object,
        }
    }

    /// The debug name of this class (matches `ObjectGuid::GetTypeName`).
    #[must_use]
    const fn bits_type_name(bits: u16) -> &'static str {
        match bits {
            0x4000 => "Item",
            0x0000 => "Player",
            0xF110 => "Gameobject",
            0xF120 => "Transport",
            0xF130 => "Creature",
            0xF140 => "Pet",
            0xF100 => "DynObject",
            0xF101 => "Corpse",
            0x1FC0 => "MoTransport",
            _ => "<unknown>",
        }
    }
}

/// The runtime object category exposed to gameplay code (mirrors the client `TypeID` enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TypeId {
    /// Base object (also the fallback for unknown high-guids).
    Object = 0,
    /// Item.
    Item = 1,
    /// Container (a specialization of item; not produced by [`HighGuid`] mapping).
    Container = 2,
    /// Creature/pet.
    Unit = 3,
    /// Player.
    Player = 4,
    /// World object.
    GameObject = 5,
    /// Dynamic object.
    DynamicObject = 6,
    /// Corpse.
    Corpse = 7,
}

/// A 64-bit handle uniquely identifying an object instance in the world.
///
/// upstream: classic/src/game/Entities/ObjectGuid.h `ObjectGuid`
///
/// `ObjectGuid` is a transparent newtype over the raw `u64`; the empty value (`0`) is the null
/// handle. Construct via [`ObjectGuid::from_high_entry_counter`] / [`ObjectGuid::from_high_counter`]
/// for new objects, or [`ObjectGuid::from_raw`] when decoding from the wire or database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ObjectGuid(u64);

impl ObjectGuid {
    /// The empty (null) GUID.
    pub const EMPTY: Self = Self(0);

    /// Builds a GUID from its raw 64-bit value (e.g. decoded from a packet or database column).
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Builds a GUID for an entry-bearing class (creatures, game objects, …).
    ///
    /// A `counter` of `0` yields the empty GUID, matching the reference server's constructor.
    #[must_use]
    pub const fn from_high_entry_counter(high: HighGuid, entry: u32, counter: u32) -> Self {
        if counter == 0 {
            Self(0)
        } else {
            Self((counter as u64) | ((entry as u64) << 24) | ((high as u64) << 48))
        }
    }

    /// Builds a GUID for an entry-less class (players, items, corpses, …).
    ///
    /// A `counter` of `0` yields the empty GUID, matching the reference server's constructor.
    #[must_use]
    pub const fn from_high_counter(high: HighGuid, counter: u32) -> Self {
        if counter == 0 {
            Self(0)
        } else {
            Self((counter as u64) | ((high as u64) << 48))
        }
    }

    /// The raw 64-bit value, as transmitted on the wire and stored in the database.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// The raw 16-bit high-guid bits (valid even for unknown classes).
    #[must_use]
    const fn high_bits(self) -> u16 {
        ((self.0 >> 48) & 0xFFFF) as u16
    }

    /// The object class, or `None` if the high bits are not a recognized class.
    #[must_use]
    pub const fn high(self) -> Option<HighGuid> {
        HighGuid::from_bits(self.high_bits())
    }

    /// Whether this GUID's class carries a template entry.
    #[must_use]
    pub const fn has_entry(self) -> bool {
        HighGuid::bits_have_entry(self.high_bits())
    }

    /// The template entry id, or `0` for entry-less classes.
    #[must_use]
    pub const fn entry(self) -> u32 {
        if self.has_entry() {
            ((self.0 >> 24) & 0x00FF_FFFF) as u32
        } else {
            0
        }
    }

    /// The per-class spawn counter (24 bits for entry-bearing classes, else the full low 32 bits).
    #[must_use]
    pub const fn counter(self) -> u32 {
        if self.has_entry() {
            (self.0 & 0x00FF_FFFF) as u32
        } else {
            (self.0 & 0xFFFF_FFFF) as u32
        }
    }

    /// The largest counter this GUID's class can represent.
    #[must_use]
    pub const fn max_counter(self) -> u32 {
        HighGuid::bits_max_counter(self.high_bits())
    }

    /// The [`TypeId`] of this GUID's class.
    #[must_use]
    pub const fn type_id(self) -> TypeId {
        HighGuid::bits_type_id(self.high_bits())
    }

    /// Whether this is the empty (null) GUID.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether this GUID identifies a creature (NPC).
    #[must_use]
    pub const fn is_creature(self) -> bool {
        self.high_bits() == HighGuid::Unit as u16
    }

    /// Whether this GUID identifies a pet/guardian.
    #[must_use]
    pub const fn is_pet(self) -> bool {
        self.high_bits() == HighGuid::Pet as u16
    }

    /// Whether this GUID identifies any creature class (creature or pet).
    #[must_use]
    pub const fn is_any_creature(self) -> bool {
        self.is_creature() || self.is_pet()
    }

    /// Whether this GUID identifies a player. The empty GUID is never a player.
    #[must_use]
    pub const fn is_player(self) -> bool {
        !self.is_empty() && self.high_bits() == HighGuid::Player as u16
    }

    /// Whether this GUID identifies a unit (creature, pet, or player).
    #[must_use]
    pub const fn is_unit(self) -> bool {
        self.is_any_creature() || self.is_player()
    }

    /// Whether this GUID identifies an item or container.
    #[must_use]
    pub const fn is_item(self) -> bool {
        self.high_bits() == HighGuid::Item as u16
    }

    /// Whether this GUID identifies a game object.
    #[must_use]
    pub const fn is_game_object(self) -> bool {
        self.high_bits() == HighGuid::GameObject as u16
    }

    /// Whether this GUID identifies a dynamic object.
    #[must_use]
    pub const fn is_dynamic_object(self) -> bool {
        self.high_bits() == HighGuid::DynamicObject as u16
    }

    /// Whether this GUID identifies a corpse.
    #[must_use]
    pub const fn is_corpse(self) -> bool {
        self.high_bits() == HighGuid::Corpse as u16
    }

    /// Whether this GUID identifies a local transport.
    #[must_use]
    pub const fn is_transport(self) -> bool {
        self.high_bits() == HighGuid::Transport as u16
    }

    /// Whether this GUID identifies a cross-map transport.
    #[must_use]
    pub const fn is_mo_transport(self) -> bool {
        self.high_bits() == HighGuid::MoTransport as u16
    }

    /// The debug type name (`"None"` for the empty GUID).
    #[must_use]
    pub const fn type_name(self) -> &'static str {
        if self.is_empty() {
            "None"
        } else {
            HighGuid::bits_type_name(self.high_bits())
        }
    }
}

impl fmt::Display for ObjectGuid {
    /// Formats as e.g. `Creature (Entry: 1234 Counter: 7)` or `Player (Counter: 5)`.
    ///
    /// Unlike the reference server's `GetString`, no player-name lookup is performed here — name
    /// resolution belongs to the world layer, not to this dependency-light primitive.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (", self.type_name())?;
        if self.has_entry() {
            let label = if self.is_pet() {
                "Petnumber: "
            } else {
                "Entry: "
            };
            write!(f, "{label}{} ", self.entry())?;
        }
        write!(f, "Counter: {})", self.counter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_guid_is_null() {
        // Arrange / Act
        let guid = ObjectGuid::EMPTY;

        // Assert
        assert!(guid.is_empty());
        assert!(!guid.is_player());
        assert_eq!(guid.raw(), 0);
        assert_eq!(guid.type_name(), "None");
    }

    #[test]
    fn default_guid_is_empty() {
        assert_eq!(ObjectGuid::default(), ObjectGuid::EMPTY);
    }

    #[test]
    fn player_guid_uses_full_low_word_as_counter() {
        // Arrange / Act
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 0x0123_4567);

        // Assert
        assert!(guid.is_player());
        assert!(guid.is_unit());
        assert_eq!(guid.high(), Some(HighGuid::Player));
        assert_eq!(guid.entry(), 0, "players are an entry-less class");
        assert_eq!(guid.counter(), 0x0123_4567);
        assert_eq!(guid.type_id(), TypeId::Player);
    }

    #[test]
    fn creature_guid_packs_entry_and_counter() {
        // Arrange / Act
        let guid = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 1234, 7);

        // Assert
        assert!(guid.is_creature());
        assert!(guid.has_entry());
        assert_eq!(guid.high(), Some(HighGuid::Unit));
        assert_eq!(guid.entry(), 1234);
        assert_eq!(guid.counter(), 7);
        assert_eq!(guid.type_id(), TypeId::Unit);
    }

    #[test]
    fn zero_counter_collapses_to_empty() {
        // A zero counter must produce the null GUID regardless of class/entry.
        assert!(ObjectGuid::from_high_counter(HighGuid::Unit, 0).is_empty());
        assert!(ObjectGuid::from_high_entry_counter(HighGuid::Unit, 1234, 0).is_empty());
    }

    #[test]
    fn pet_maps_to_unit_type_id() {
        // Arrange / Act
        let guid = ObjectGuid::from_high_entry_counter(HighGuid::Pet, 42, 9);

        // Assert
        assert!(guid.is_pet());
        assert!(guid.is_any_creature());
        assert_eq!(guid.type_id(), TypeId::Unit);
    }

    #[test]
    fn max_counter_differs_by_entry_presence() {
        let creature = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 1, 1);
        let player = ObjectGuid::from_high_counter(HighGuid::Player, 1);

        assert_eq!(creature.max_counter(), 0x00FF_FFFF);
        assert_eq!(player.max_counter(), 0xFFFF_FFFF);
    }

    #[test]
    fn raw_roundtrips_through_from_raw() {
        // Arrange
        let original = ObjectGuid::from_high_entry_counter(HighGuid::GameObject, 0x00AB_CDEF, 0x42);

        // Act
        let roundtripped = ObjectGuid::from_raw(original.raw());

        // Assert
        assert_eq!(original, roundtripped);
        assert_eq!(roundtripped.entry(), 0x00AB_CDEF);
        assert_eq!(roundtripped.counter(), 0x42);
    }

    #[test]
    fn unknown_high_bits_fall_back_to_object() {
        // Arrange: a high value not present in HighGuid.
        let guid = ObjectGuid::from_raw((0xABCD_u64 << 48) | 0x10);

        // Assert: unknown classes report no HighGuid, default to having an entry, and TypeId::Object.
        assert_eq!(guid.high(), None);
        assert!(guid.has_entry());
        assert_eq!(guid.type_id(), TypeId::Object);
        assert_eq!(guid.type_name(), "<unknown>");
    }

    #[test]
    fn display_creature_includes_entry_and_counter() {
        let guid = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 1234, 7);
        assert_eq!(guid.to_string(), "Creature (Entry: 1234 Counter: 7)");
    }

    #[test]
    fn display_player_omits_entry() {
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 5);
        assert_eq!(guid.to_string(), "Player (Counter: 5)");
    }

    #[test]
    fn display_pet_uses_petnumber_label() {
        let guid = ObjectGuid::from_high_entry_counter(HighGuid::Pet, 42, 9);
        assert_eq!(guid.to_string(), "Pet (Petnumber: 42 Counter: 9)");
    }
}
