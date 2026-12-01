//! `SpellMissInfo` — the one-byte avoidance result `SMSG_SPELLLOGMISS` and `SMSG_SPELL_GO` carry
//! for a target that was not hit.
//!
//! A newtype over the byte for the same reason as [`super::CastFailure`]: the wire field is an
//! integer, and a closed enum over it can only carry the values it happens to name.
//!
//! Twelve values, small enough to write out — each line cites the reference's own, and
//! `spell_miss_tests.rs` pins every one by number. `SPELL_MISS_REFLECT` in particular shipped
//! here as 5 instead of 11 once, past seven passing goldens, because the number came from a
//! neighbouring table rather than this one.
//!
//! upstream: classic/src/game/Globals/SharedDefines.h `enum SpellMissInfo` (:483-497)

/// How a target avoided a spell, as the byte the combat log carries.
///
/// upstream: classic/src/game/Globals/SharedDefines.h `enum SpellMissInfo`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpellMiss(u8);

impl SpellMiss {
    /// `SPELL_MISS_NONE` — the spell landed.
    pub const NONE: Self = Self(0);
    /// `SPELL_MISS_MISS`.
    pub const MISS: Self = Self(1);
    /// `SPELL_MISS_RESIST`.
    pub const RESIST: Self = Self(2);
    /// `SPELL_MISS_DODGE`.
    pub const DODGE: Self = Self(3);
    /// `SPELL_MISS_PARRY`.
    pub const PARRY: Self = Self(4);
    /// `SPELL_MISS_BLOCK`.
    pub const BLOCK: Self = Self(5);
    /// `SPELL_MISS_EVADE` — the target is evading (leashing home), not defending.
    pub const EVADE: Self = Self(6);
    /// `SPELL_MISS_IMMUNE`.
    pub const IMMUNE: Self = Self(7);
    /// `SPELL_MISS_IMMUNE2` — `Spell::WriteSpellGoTargets`' rewrite of a target whose per-effect
    /// immunities left no effect to land (`effectHitMask == 0`), and every target of a
    /// `SPELL_ATTR_EX_REQUIRE_ALL_TARGETS` spell whose explicit target was missed. `SpellHitResult`
    /// itself never answers it: an immunity to the spell as a whole is [`IMMUNE`](Self::IMMUNE).
    pub const IMMUNE2: Self = Self(8);
    /// `SPELL_MISS_DEFLECT`.
    pub const DEFLECT: Self = Self(9);
    /// `SPELL_MISS_ABSORB`.
    pub const ABSORB: Self = Self(10);
    /// `SPELL_MISS_REFLECT` — the last row, 11, NOT 5.
    pub const REFLECT: Self = Self(11);

    /// The raw byte, for the packet builder.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// A result the reference's table does not name.
    #[must_use]
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }
}
