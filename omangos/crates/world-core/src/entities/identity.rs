//! The three bytes a character's identity is made of: race, class and gender.
//!
//! Named constants over the reference's own numbers rather than Rust enums. These are DBC keys as
//! much as wire fields — `ChrRaces`, `ChrClasses` — and the table is what decides whether a value
//! is real, not a list compiled into the server: `Classes` has holes at 6, 10 and 12 that later
//! expansions filled, and content can and does carry ids outside the nine playable races.
//!
//! The gate a value has to pass is therefore the DBC lookup that follows it, which is what
//! `Dbc::race_display_and_faction` already is.
//!
//! upstream: classic/src/game/Globals/SharedDefines.h `Races` (:35-46), `Classes` (:72-86),
//! `Gender` (:25-30)

/// `Races` — the playable race ids, `ChrRaces.dbc` keys.
///
/// upstream: classic/src/game/Globals/SharedDefines.h `Races`
pub mod race {
    /// `RACE_HUMAN`.
    pub const HUMAN: u8 = 1;
    /// `RACE_ORC`.
    pub const ORC: u8 = 2;
    /// `RACE_DWARF`.
    pub const DWARF: u8 = 3;
    /// `RACE_NIGHTELF`.
    pub const NIGHTELF: u8 = 4;
    /// `RACE_UNDEAD`.
    pub const UNDEAD: u8 = 5;
    /// `RACE_TAUREN`.
    pub const TAUREN: u8 = 6;
    /// `RACE_GNOME`.
    pub const GNOME: u8 = 7;
    /// `RACE_TROLL`.
    pub const TROLL: u8 = 8;
    /// `RACE_GOBLIN` — in the table, not playable in 1.12.
    pub const GOBLIN: u8 = 9;
}

/// `Classes` — the playable class ids, `ChrClasses.dbc` keys.
///
/// The gaps are real: `6` (Death Knight), `10` (Monk) and `12` (Demon Hunter) are commented out in
/// the reference because they are not in the 1.12 DBC.
///
/// upstream: classic/src/game/Globals/SharedDefines.h `Classes`
pub mod class {
    /// `CLASS_WARRIOR`.
    pub const WARRIOR: u8 = 1;
    /// `CLASS_PALADIN`.
    pub const PALADIN: u8 = 2;
    /// `CLASS_HUNTER`.
    pub const HUNTER: u8 = 3;
    /// `CLASS_ROGUE`.
    pub const ROGUE: u8 = 4;
    /// `CLASS_PRIEST`.
    pub const PRIEST: u8 = 5;
    /// `CLASS_SHAMAN`.
    pub const SHAMAN: u8 = 7;
    /// `CLASS_MAGE`.
    pub const MAGE: u8 = 8;
    /// `CLASS_WARLOCK`.
    pub const WARLOCK: u8 = 9;
    /// `CLASS_DRUID`.
    pub const DRUID: u8 = 11;
}

/// `Gender`.
///
/// upstream: classic/src/game/Globals/SharedDefines.h `Gender`
pub mod gender {
    /// `GENDER_MALE`.
    pub const MALE: u8 = 0;
    /// `GENDER_FEMALE`.
    pub const FEMALE: u8 = 1;
    /// `GENDER_NONE` — creatures and objects.
    pub const NONE: u8 = 2;
}
