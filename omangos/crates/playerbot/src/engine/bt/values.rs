//! The value types the `Bt` vocabulary is parameterised by: compared resources, comparison operators,
//! weapon types, reputation ranks, dispel schools, aura predicates and boolean settings.

use playerbot_world::SpellId;

/// A numeric resource the BT can read for comparison. Covers self and target
/// health, all primary power types (mana / rage / energy / runic power),
/// and rogue/feral combo points. Used by [`Bt::Cmp`].
///
/// Values are always `u32`. Percentage variants are integer 0–100 (not
/// 0.0–1.0) — this keeps the whole comparison pipeline on one type and is
/// plenty precise for threshold gating.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
    /// Bot's current HP.
    SelfHealth,
    /// Bot's HP as integer percent (0..=100).
    SelfHealthPct,
    /// Bot's current mana (only meaningful when primary power is mana; reads
    /// as 0 otherwise so comparisons still behave consistently).
    SelfMana,
    /// Bot's mana as integer percent (0..=100). Reads 0 when the bot does
    /// not use mana as primary power.
    SelfManaPct,
    /// Bot's rage (0 unless primary power is rage).
    SelfRage,
    /// Bot's energy (0 unless primary power is energy).
    SelfEnergy,
    /// Bot's runic power (0 unless primary power is runic power, `WotLK` DK).
    SelfRunicPower,
    /// Rogue/feral combo points on the current target.
    SelfComboPoints,
    /// Current target's HP.
    TargetHealth,
    /// Current target's HP as integer percent (0..=100). Reads 0 when there
    /// is no target.
    TargetHealthPct,
    /// Distance in yards from the bot to its current target (truncated to
    /// `u32`). Reads `u32::MAX` when there is no target, so `Below(n)` safely
    /// fails and `Above(n)` safely succeeds.
    TargetDistance,
    /// Number of hostile units currently in the bot's nearby scan.
    NearbyCount,
    /// Number of attackers currently targeting the bot.
    AttackerCount,
    /// Size of the densest cluster of attackers — how many attackers are packed within
    /// `aoe_radius * 2` of one of them (the bot's own attackers, scanned `FindMaxDensity`-style).
    /// Gates ground/cone `AoE` so it fires only when enough enemies are actually clustered, not merely
    /// numerous-but-spread. upstream: `AoeCountValue` (`FindMaxDensity`).
    AoeClusterCount,
    /// Current group/raid size including self (0 when solo).
    GroupSize,
    /// Pet HP as integer percent (0..=100). Reads 0 when no pet or pet dead.
    PetHealthPct,
}

/// Comparison operator for [`Bt::Cmp`].
///
/// `Above` / `Below` are strict `>` / `<`; `AtLeast` / `AtMost` are inclusive
/// `>=` / `<=`; `Exactly` is `==`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Above(u32),
    Below(u32),
    Exactly(u32),
    AtLeast(u32),
    AtMost(u32),
}

/// Weapon categories matching `CMaNGOS` `ITEM_SUBCLASS_WEAPON_*`. Used by the
/// `MainHandIs` / `OffHandIs` / `RangedIs` BT nodes to gate class abilities
/// that require a specific weapon (e.g. rogue Backstab requires Dagger).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponType {
    Axe1H = 0,
    Axe2H = 1,
    Bow = 2,
    Gun = 3,
    Mace1H = 4,
    Mace2H = 5,
    Polearm = 6,
    Sword1H = 7,
    Sword2H = 8,
    Staff = 10,
    Fist = 13,
    Dagger = 15,
    Thrown = 16,
    Crossbow = 18,
    Wand = 19,
    FishingPole = 20,
}

impl WeaponType {
    #[inline]
    #[must_use]
    pub const fn subclass(self) -> u32 {
        self as u32
    }
}

/// `WoW` reputation rank (0..=7). Used by [`Bt::RepWithFactionBelow`]. The
/// discriminant values match the server's `ReputationRank` enum — `Neutral`
/// (3) is the fallback the C++ FFI returns for factions the bot has never
/// touched, which mirrors how the `WoW` client displays unfilled entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum ReputationRank {
    Hated = 0,
    Hostile = 1,
    Unfriendly = 2,
    Neutral = 3,
    Friendly = 4,
    Honored = 5,
    Revered = 6,
    Exalted = 7,
}

impl ReputationRank {
    /// Raw tier byte for comparison against `World::reputation_rank`.
    #[inline]
    #[must_use]
    pub const fn raw(self) -> u8 {
        self as u8
    }
}

/// Which dispel school the [`Bt::PartyMemberNeedsDispel`] condition should
/// match on. `Any` is `PlayerBots`' `DispelTrigger` default — the bot takes whatever
/// it can clean regardless of school. The individual variants map 1:1 to
/// server-side `DispelType` values and are encoded as a single-bit mask on
/// the C FFI side (bit positions match `1 << DispelType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispelSchool {
    /// Any school the bot can currently dispel.
    Any,
    /// Arcane / magic debuffs (Dispel Magic / Cleanse target set).
    Magic,
    /// Curses (Remove Curse).
    Curse,
    /// Diseases (Cure Disease / Cleanse / Abolish Disease).
    Disease,
    /// Poisons (Cure Poison / Cleanse / Abolish Poison).
    Poison,
}

impl DispelSchool {
    /// Encode as the `dispel_mask` byte expected by `World::
    /// find_dispellable_target`. `Any` collapses to `0`, which the C++
    /// side interprets as "no restriction". Other variants use
    /// `1 << DispelType` (magic=1, curse=2, disease=3, poison=4 on the
    /// server), giving bits 2/4/8/16.
    #[inline]
    #[must_use]
    pub const fn mask(self) -> u8 {
        match self {
            Self::Any => 0,
            Self::Magic => 1 << 1,
            Self::Curse => 1 << 2,
            Self::Disease => 1 << 3,
            Self::Poison => 1 << 4,
        }
    }
}

/// Which unit an [`Bt::Aura`] check applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuraUnit {
    /// The bot itself.
    Self_,
    /// The bot's current target.
    Target,
}

/// How an [`Bt::Aura`] check identifies the aura to look for.
#[derive(Debug, Clone, Copy)]
pub enum AuraKey {
    /// Single specific spell id.
    Spell(SpellId),
    /// Any rank from a static rank list — matches any entry in the slice.
    /// Used for multi-rank DoTs/buffs (Rend, Renew, Moonfire, etc.).
    AnyRank(&'static [SpellId]),
}

/// What to check about the aura's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuraPred {
    /// Aura is present on the unit.
    Present,
    /// Aura is missing from the unit.
    Missing,
    /// Aura has strictly fewer than `n` stacks (missing counts as 0 stacks).
    StacksBelow(u8),
}

/// Boolean settings that can be checked by `SettingEnabled`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    AutoMount,
    AutoLoot,
    AutoVendor,
    AutoRepair,
    AutoAcceptQuest,
    AutoResurrect,
    Verbose,
}
