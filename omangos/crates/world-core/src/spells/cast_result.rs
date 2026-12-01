//! `SpellCastResult` — the one-byte reason a cast was refused, as `SMSG_CAST_RESULT` carries it.
//!
//! A newtype over the byte rather than a Rust `enum`, for the reason the whole `crates/wire`
//! migration exists: the wire field is an integer with an open value space, and a closed enum over
//! it can only express the values it happens to name. The reference's own table ends with
//! `SPELL_FAILED_UNKNOWN` — "Generic out of bounds response" — which is the client admitting the
//! same thing.
//!
//! The constants are generated from the reference header by `docs/porting/gen_cast_result.py`,
//! not transcribed: 147 hand-copied numbers is how a wrong one ships past a green suite. Each
//! carries the client-side string the reference's comment names, because that string is the
//! observable behaviour — picking the wrong constant shows the player the wrong sentence, and
//! nothing else fails.
//!
//! `SPELL_CAST_OK` (`0xFF`) has no constant here: it is the reference's own custom sentinel for
//! "no failure", explicitly *"don't must be send to client"*, and the absence of a failure is
//! `Option::None` in this port.
//!
//! The hand-written goldens live next door in `cast_result_tests.rs`, NOT here: this file is
//! overwritten by every generator run, and a golden the generator emits cannot disagree with it.
//!
//! upstream: classic/src/game/Spells/SpellDefines.h `SpellCastResult`

/// The reason a cast was refused, as the byte `SMSG_CAST_RESULT` carries.
///
/// upstream: classic/src/game/Spells/SpellDefines.h `SpellCastResult`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CastFailure(u8);

impl CastFailure {
    /// The raw byte, for the packet builder.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// A reason the reference's table does not name — an out-of-range value from content or a
    /// script. The client answers it with `SPELL_FAILED_UNKNOWN`'s "Unknown reason".
    #[must_use]
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }
}

impl CastFailure {
    /// `SPELL_FAILED_AFFECTING_COMBAT` — You are in combat
    pub const AFFECTING_COMBAT: Self = Self(0x00);
    /// `SPELL_FAILED_ALREADY_AT_FULL_HEALTH` — You are already at full Health.
    pub const ALREADY_AT_FULL_HEALTH: Self = Self(0x01);
    /// `SPELL_FAILED_ALREADY_AT_FULL_POWER` — You are already at full %s.
    pub const ALREADY_AT_FULL_POWER: Self = Self(0x02);
    /// `SPELL_FAILED_ALREADY_BEING_TAMED` — That creature is already being tamed
    pub const ALREADY_BEING_TAMED: Self = Self(0x03);
    /// `SPELL_FAILED_ALREADY_HAVE_CHARM` — You already control a charmed creature
    pub const ALREADY_HAVE_CHARM: Self = Self(0x04);
    /// `SPELL_FAILED_ALREADY_HAVE_SUMMON` — You already control a summoned creature
    pub const ALREADY_HAVE_SUMMON: Self = Self(0x05);
    /// `SPELL_FAILED_ALREADY_OPEN` — Already open
    pub const ALREADY_OPEN: Self = Self(0x06);
    /// `SPELL_FAILED_AURA_BOUNCED` — A more powerful spell is already active
    pub const AURA_BOUNCED: Self = Self(0x07);
    /// `SPELL_FAILED_BAD_IMPLICIT_TARGETS` — You have no target.
    pub const BAD_IMPLICIT_TARGETS: Self = Self(0x09);
    /// `SPELL_FAILED_BAD_TARGETS` — Invalid target
    pub const BAD_TARGETS: Self = Self(0x0A);
    /// `SPELL_FAILED_CANT_BE_CHARMED` — Target can't be charmed
    pub const CANT_BE_CHARMED: Self = Self(0x0B);
    /// `SPELL_FAILED_CANT_BE_DISENCHANTED` — Item cannot be disenchanted
    pub const CANT_BE_DISENCHANTED: Self = Self(0x0C);
    /// `SPELL_FAILED_CANT_BE_PROSPECTED` — There are no gems in this
    pub const CANT_BE_PROSPECTED: Self = Self(0x0D);
    /// `SPELL_FAILED_CANT_CAST_ON_TAPPED` — Target is tapped
    pub const CANT_CAST_ON_TAPPED: Self = Self(0x0E);
    /// `SPELL_FAILED_CANT_DUEL_WHILE_INVISIBLE` — You can't start a duel while invisible
    pub const CANT_DUEL_WHILE_INVISIBLE: Self = Self(0x0F);
    /// `SPELL_FAILED_CANT_DUEL_WHILE_STEALTHED` — You can't start a duel while stealthed
    pub const CANT_DUEL_WHILE_STEALTHED: Self = Self(0x10);
    /// `SPELL_FAILED_CANT_STEALTH` — You are too close to enemies
    pub const CANT_STEALTH: Self = Self(0x11);
    /// `SPELL_FAILED_CASTER_AURASTATE` — You can't do that yet
    pub const CASTER_AURASTATE: Self = Self(0x12);
    /// `SPELL_FAILED_CASTER_DEAD` — You are dead
    pub const CASTER_DEAD: Self = Self(0x13);
    /// `SPELL_FAILED_CHARMED` — Can't do that while charmed
    pub const CHARMED: Self = Self(0x14);
    /// `SPELL_FAILED_CHEST_IN_USE` — That is already being used
    pub const CHEST_IN_USE: Self = Self(0x15);
    /// `SPELL_FAILED_CONFUSED` — Can't do that while confused
    pub const CONFUSED: Self = Self(0x16);
    /// `SPELL_FAILED_DONT_REPORT` — Message is hidden/unused
    pub const DONT_REPORT: Self = Self(0x17);
    /// `SPELL_FAILED_EQUIPPED_ITEM` — Must have the proper item equipped
    pub const EQUIPPED_ITEM: Self = Self(0x18);
    /// `SPELL_FAILED_EQUIPPED_ITEM_CLASS` — Must have a %s equipped
    pub const EQUIPPED_ITEM_CLASS: Self = Self(0x19);
    /// `SPELL_FAILED_EQUIPPED_ITEM_CLASS_MAINHAND` — Must have a %s equipped in the main hand
    pub const EQUIPPED_ITEM_CLASS_MAINHAND: Self = Self(0x1A);
    /// `SPELL_FAILED_EQUIPPED_ITEM_CLASS_OFFHAND` — Must have a %s equipped in the offhand
    pub const EQUIPPED_ITEM_CLASS_OFFHAND: Self = Self(0x1B);
    /// `SPELL_FAILED_ERROR` — Internal error
    pub const ERROR: Self = Self(0x1C);
    /// `SPELL_FAILED_FIZZLE` — Fizzled
    pub const FIZZLE: Self = Self(0x1D);
    /// `SPELL_FAILED_FLEEING` — Can't do that while fleeing
    pub const FLEEING: Self = Self(0x1E);
    /// `SPELL_FAILED_FOOD_LOWLEVEL` — That food's level is not high enough for your pet
    pub const FOOD_LOWLEVEL: Self = Self(0x1F);
    /// `SPELL_FAILED_HIGHLEVEL` — Target is too high level
    pub const HIGHLEVEL: Self = Self(0x20);
    /// `SPELL_FAILED_HUNGER_SATIATED` — Message is hidden/unused
    pub const HUNGER_SATIATED: Self = Self(0x21);
    /// `SPELL_FAILED_IMMUNE` — Immune
    pub const IMMUNE: Self = Self(0x22);
    /// `SPELL_FAILED_INTERRUPTED` — Interrupted
    pub const INTERRUPTED: Self = Self(0x23);
    /// `SPELL_FAILED_INTERRUPTED_COMBAT` — Interrupted
    pub const INTERRUPTED_COMBAT: Self = Self(0x24);
    /// `SPELL_FAILED_ITEM_ALREADY_ENCHANTED` — Item is already enchanted
    pub const ITEM_ALREADY_ENCHANTED: Self = Self(0x25);
    /// `SPELL_FAILED_ITEM_GONE` — Item is gone
    pub const ITEM_GONE: Self = Self(0x26);
    /// `SPELL_FAILED_ITEM_NOT_FOUND` — Tried to enchant an item that didn't exist
    pub const ITEM_NOT_FOUND: Self = Self(0x27);
    /// `SPELL_FAILED_ITEM_NOT_READY` — Item is not ready yet.
    pub const ITEM_NOT_READY: Self = Self(0x28);
    /// `SPELL_FAILED_LEVEL_REQUIREMENT` — You are not high enough level
    pub const LEVEL_REQUIREMENT: Self = Self(0x29);
    /// `SPELL_FAILED_LINE_OF_SIGHT` — Target not in line of sight
    pub const LINE_OF_SIGHT: Self = Self(0x2A);
    /// `SPELL_FAILED_LOWLEVEL` — Target is too low level
    pub const LOWLEVEL: Self = Self(0x2B);
    /// `SPELL_FAILED_LOW_CASTLEVEL` — Skill not high enough
    pub const LOW_CASTLEVEL: Self = Self(0x2C);
    /// `SPELL_FAILED_MAINHAND_EMPTY` — Your weapon hand is empty
    pub const MAINHAND_EMPTY: Self = Self(0x2D);
    /// `SPELL_FAILED_MOVING` — Can't do that while moving
    pub const MOVING: Self = Self(0x2E);
    /// `SPELL_FAILED_NEED_AMMO` — Ammo needs to be in the paper doll ammo slot before it can be fired
    pub const NEED_AMMO: Self = Self(0x2F);
    /// `SPELL_FAILED_NEED_AMMO_POUCH` — Requires: %s
    pub const NEED_AMMO_POUCH: Self = Self(0x30);
    /// `SPELL_FAILED_NEED_EXOTIC_AMMO` — Requires exotic ammo: %s
    pub const NEED_EXOTIC_AMMO: Self = Self(0x31);
    /// `SPELL_FAILED_NOPATH` — No path available
    pub const NOPATH: Self = Self(0x32);
    /// `SPELL_FAILED_NOT_BEHIND` — You must be behind your target
    pub const NOT_BEHIND: Self = Self(0x33);
    /// `SPELL_FAILED_NOT_FISHABLE` — Your cast didn't land in fishable water
    pub const NOT_FISHABLE: Self = Self(0x34);
    /// `SPELL_FAILED_NOT_HERE` — You can't use that here
    pub const NOT_HERE: Self = Self(0x35);
    /// `SPELL_FAILED_NOT_INFRONT` — You must be in front of your target
    pub const NOT_INFRONT: Self = Self(0x36);
    /// `SPELL_FAILED_NOT_IN_CONTROL` — You are not in control of your actions
    pub const NOT_IN_CONTROL: Self = Self(0x37);
    /// `SPELL_FAILED_NOT_KNOWN` — Spell not learned
    pub const NOT_KNOWN: Self = Self(0x38);
    /// `SPELL_FAILED_NOT_MOUNTED` — You are mounted
    pub const NOT_MOUNTED: Self = Self(0x39);
    /// `SPELL_FAILED_NOT_ON_TAXI` — You are in flight
    pub const NOT_ON_TAXI: Self = Self(0x3A);
    /// `SPELL_FAILED_NOT_ON_TRANSPORT` — You are on a transport
    pub const NOT_ON_TRANSPORT: Self = Self(0x3B);
    /// `SPELL_FAILED_NOT_READY` — Spell is not ready yet.
    pub const NOT_READY: Self = Self(0x3C);
    /// `SPELL_FAILED_NOT_SHAPESHIFT` — You are in shapeshift form
    pub const NOT_SHAPESHIFT: Self = Self(0x3D);
    /// `SPELL_FAILED_NOT_STANDING` — You must be standing to do that
    pub const NOT_STANDING: Self = Self(0x3E);
    /// `SPELL_FAILED_NOT_TRADEABLE` — You can only use this on an object you own
    pub const NOT_TRADEABLE: Self = Self(0x3F);
    /// `SPELL_FAILED_NOT_TRADING` — Tried to enchant a trade item, but not trading
    pub const NOT_TRADING: Self = Self(0x40);
    /// `SPELL_FAILED_NOT_UNSHEATHED` — You have to be unsheathed to do that!
    pub const NOT_UNSHEATHED: Self = Self(0x41);
    /// `SPELL_FAILED_NOT_WHILE_GHOST` — Can't cast as ghost
    pub const NOT_WHILE_GHOST: Self = Self(0x42);
    /// `SPELL_FAILED_NO_AMMO` — Out of ammo
    pub const NO_AMMO: Self = Self(0x43);
    /// `SPELL_FAILED_NO_CHARGES_REMAIN` — No charges remain
    pub const NO_CHARGES_REMAIN: Self = Self(0x44);
    /// `SPELL_FAILED_NO_CHAMPION` — You haven't selected a champion
    pub const NO_CHAMPION: Self = Self(0x45);
    /// `SPELL_FAILED_NO_COMBO_POINTS` — That ability requires combo points
    pub const NO_COMBO_POINTS: Self = Self(0x46);
    /// `SPELL_FAILED_NO_DUELING` — Dueling isn't allowed here
    pub const NO_DUELING: Self = Self(0x47);
    /// `SPELL_FAILED_NO_ENDURANCE` — Not enough endurance
    pub const NO_ENDURANCE: Self = Self(0x48);
    /// `SPELL_FAILED_NO_FISH` — There aren't any fish here
    pub const NO_FISH: Self = Self(0x49);
    /// `SPELL_FAILED_NO_ITEMS_WHILE_SHAPESHIFTED` — Can't use items while shapeshifted
    pub const NO_ITEMS_WHILE_SHAPESHIFTED: Self = Self(0x4A);
    /// `SPELL_FAILED_NO_MOUNTS_ALLOWED` — You can't mount here
    pub const NO_MOUNTS_ALLOWED: Self = Self(0x4B);
    /// `SPELL_FAILED_NO_PET` — You do not have a pet
    pub const NO_PET: Self = Self(0x4C);
    /// `SPELL_FAILED_NO_POWER` — Dynamic pre-defined messages, no args: Not enough mana, Not enough rage, etc
    pub const NO_POWER: Self = Self(0x4D);
    /// `SPELL_FAILED_NOTHING_TO_DISPEL` — Nothing to dispel
    pub const NOTHING_TO_DISPEL: Self = Self(0x4E);
    /// `SPELL_FAILED_NOTHING_TO_STEAL` — Nothing to steal
    pub const NOTHING_TO_STEAL: Self = Self(0x4F);
    /// `SPELL_FAILED_ONLY_ABOVEWATER` — Cannot use while swimming
    pub const ONLY_ABOVEWATER: Self = Self(0x50);
    /// `SPELL_FAILED_ONLY_DAYTIME` — Can only use during the day
    pub const ONLY_DAYTIME: Self = Self(0x51);
    /// `SPELL_FAILED_ONLY_INDOORS` — Can only use indoors
    pub const ONLY_INDOORS: Self = Self(0x52);
    /// `SPELL_FAILED_ONLY_MOUNTED` — Can only use while mounted
    pub const ONLY_MOUNTED: Self = Self(0x53);
    /// `SPELL_FAILED_ONLY_NIGHTTIME` — Can only use during the night
    pub const ONLY_NIGHTTIME: Self = Self(0x54);
    /// `SPELL_FAILED_ONLY_OUTDOORS` — Can only use outside
    pub const ONLY_OUTDOORS: Self = Self(0x55);
    /// `SPELL_FAILED_ONLY_SHAPESHIFT` — Must be in %s
    pub const ONLY_SHAPESHIFT: Self = Self(0x56);
    /// `SPELL_FAILED_ONLY_STEALTHED` — You must be in stealth mode
    pub const ONLY_STEALTHED: Self = Self(0x57);
    /// `SPELL_FAILED_ONLY_UNDERWATER` — Can only use while swimming
    pub const ONLY_UNDERWATER: Self = Self(0x58);
    /// `SPELL_FAILED_OUT_OF_RANGE` — Out of range.
    pub const OUT_OF_RANGE: Self = Self(0x59);
    /// `SPELL_FAILED_PACIFIED` — Can't use that ability while pacified
    pub const PACIFIED: Self = Self(0x5A);
    /// `SPELL_FAILED_POSSESSED` — You are possessed
    pub const POSSESSED: Self = Self(0x5B);
    /// `SPELL_FAILED_REAGENTS`
    pub const REAGENTS: Self = Self(0x5C);
    /// `SPELL_FAILED_REQUIRES_AREA` — You need to be in %s
    pub const REQUIRES_AREA: Self = Self(0x5D);
    /// `SPELL_FAILED_REQUIRES_SPELL_FOCUS` — Requires %s
    pub const REQUIRES_SPELL_FOCUS: Self = Self(0x5E);
    /// `SPELL_FAILED_ROOTED` — You are unable to move
    pub const ROOTED: Self = Self(0x5F);
    /// `SPELL_FAILED_SILENCED` — Can't do that while silenced
    pub const SILENCED: Self = Self(0x60);
    /// `SPELL_FAILED_SPELL_IN_PROGRESS` — Another action is in progress
    pub const SPELL_IN_PROGRESS: Self = Self(0x61);
    /// `SPELL_FAILED_SPELL_LEARNED` — You have already learned the spell
    pub const SPELL_LEARNED: Self = Self(0x62);
    /// `SPELL_FAILED_SPELL_UNAVAILABLE` — The spell is not available to you
    pub const SPELL_UNAVAILABLE: Self = Self(0x63);
    /// `SPELL_FAILED_STUNNED` — Can't do that while stunned
    pub const STUNNED: Self = Self(0x64);
    /// `SPELL_FAILED_TARGETS_DEAD` — Your target is dead
    pub const TARGETS_DEAD: Self = Self(0x65);
    /// `SPELL_FAILED_TARGET_AFFECTING_COMBAT` — Target is in combat
    pub const TARGET_AFFECTING_COMBAT: Self = Self(0x66);
    /// `SPELL_FAILED_TARGET_AURASTATE` — You can't do that yet
    pub const TARGET_AURASTATE: Self = Self(0x67);
    /// `SPELL_FAILED_TARGET_DUELING` — Target is currently dueling
    pub const TARGET_DUELING: Self = Self(0x68);
    /// `SPELL_FAILED_TARGET_ENEMY` — Target is hostile
    pub const TARGET_ENEMY: Self = Self(0x69);
    /// `SPELL_FAILED_TARGET_ENRAGED` — Target is too enraged to be charmed
    pub const TARGET_ENRAGED: Self = Self(0x6A);
    /// `SPELL_FAILED_TARGET_FRIENDLY` — Target is friendly
    pub const TARGET_FRIENDLY: Self = Self(0x6B);
    /// `SPELL_FAILED_TARGET_IN_COMBAT` — The target can't be in combat
    pub const TARGET_IN_COMBAT: Self = Self(0x6C);
    /// `SPELL_FAILED_TARGET_IS_PLAYER` — Can't target players
    pub const TARGET_IS_PLAYER: Self = Self(0x6D);
    /// `SPELL_FAILED_TARGET_NOT_DEAD` — Target is alive
    pub const TARGET_NOT_DEAD: Self = Self(0x6E);
    /// `SPELL_FAILED_TARGET_NOT_IN_PARTY` — Target is not in your party
    pub const TARGET_NOT_IN_PARTY: Self = Self(0x6F);
    /// `SPELL_FAILED_TARGET_NOT_LOOTED` — Creature must be looted first
    pub const TARGET_NOT_LOOTED: Self = Self(0x70);
    /// `SPELL_FAILED_TARGET_NOT_PLAYER` — Target is not a player
    pub const TARGET_NOT_PLAYER: Self = Self(0x71);
    /// `SPELL_FAILED_TARGET_NO_POCKETS` — No pockets to pick
    pub const TARGET_NO_POCKETS: Self = Self(0x72);
    /// `SPELL_FAILED_TARGET_NO_WEAPONS` — Target has no weapons equipped
    pub const TARGET_NO_WEAPONS: Self = Self(0x73);
    /// `SPELL_FAILED_TARGET_UNSKINNABLE` — Creature is not skinnable
    pub const TARGET_UNSKINNABLE: Self = Self(0x74);
    /// `SPELL_FAILED_THIRST_SATIATED` — Message is hidden/unused
    pub const THIRST_SATIATED: Self = Self(0x75);
    /// `SPELL_FAILED_TOO_CLOSE` — Target too close
    pub const TOO_CLOSE: Self = Self(0x76);
    /// `SPELL_FAILED_TOO_MANY_OF_ITEM` — You have too many of that item already
    pub const TOO_MANY_OF_ITEM: Self = Self(0x77);
    /// `SPELL_FAILED_TOTEMS`
    pub const TOTEMS: Self = Self(0x78);
    /// `SPELL_FAILED_TRAINING_POINTS` — Not enough training points
    pub const TRAINING_POINTS: Self = Self(0x79);
    /// `SPELL_FAILED_TRY_AGAIN` — Failed attempt
    pub const TRY_AGAIN: Self = Self(0x7A);
    /// `SPELL_FAILED_UNIT_NOT_BEHIND` — Target needs to be behind you
    pub const UNIT_NOT_BEHIND: Self = Self(0x7B);
    /// `SPELL_FAILED_UNIT_NOT_INFRONT` — Target needs to be in front of you
    pub const UNIT_NOT_INFRONT: Self = Self(0x7C);
    /// `SPELL_FAILED_WRONG_PET_FOOD` — Your pet doesn't like that food
    pub const WRONG_PET_FOOD: Self = Self(0x7D);
    /// `SPELL_FAILED_NOT_WHILE_FATIGUED` — Can't cast while fatigued
    pub const NOT_WHILE_FATIGUED: Self = Self(0x7E);
    /// `SPELL_FAILED_TARGET_NOT_IN_INSTANCE` — Target must be in this instance
    pub const TARGET_NOT_IN_INSTANCE: Self = Self(0x7F);
    /// `SPELL_FAILED_NOT_WHILE_TRADING` — Can't cast while trading
    pub const NOT_WHILE_TRADING: Self = Self(0x80);
    /// `SPELL_FAILED_TARGET_NOT_IN_RAID` — Target is not in your party or raid group
    pub const TARGET_NOT_IN_RAID: Self = Self(0x81);
    /// `SPELL_FAILED_DISENCHANT_WHILE_LOOTING` — Cannot disenchant while looting
    pub const DISENCHANT_WHILE_LOOTING: Self = Self(0x82);
    /// `SPELL_FAILED_PROSPECT_WHILE_LOOTING` — Cannot prospect while looting
    pub const PROSPECT_WHILE_LOOTING: Self = Self(0x83);
    /// `SPELL_FAILED_NEED_MORE_ITEMS`
    pub const NEED_MORE_ITEMS: Self = Self(0x84);
    /// `SPELL_FAILED_TARGET_FREEFORALL` — Target is currently in free-for-all PvP combat
    pub const TARGET_FREEFORALL: Self = Self(0x85);
    /// `SPELL_FAILED_NO_EDIBLE_CORPSES` — There are no nearby corpses to eat
    pub const NO_EDIBLE_CORPSES: Self = Self(0x86);
    /// `SPELL_FAILED_ONLY_BATTLEGROUNDS` — Can only use in battlegrounds
    pub const ONLY_BATTLEGROUNDS: Self = Self(0x87);
    /// `SPELL_FAILED_TARGET_NOT_GHOST` — Target is not a ghost
    pub const TARGET_NOT_GHOST: Self = Self(0x88);
    /// `SPELL_FAILED_TOO_MANY_SKILLS` — Your pet can't learn any more skills
    pub const TOO_MANY_SKILLS: Self = Self(0x89);
    /// `SPELL_FAILED_TRANSFORM_UNUSABLE` — You can't use the new item
    pub const TRANSFORM_UNUSABLE: Self = Self(0x8A);
    /// `SPELL_FAILED_WRONG_WEATHER` — The weather isn't right for that
    pub const WRONG_WEATHER: Self = Self(0x8B);
    /// `SPELL_FAILED_DAMAGE_IMMUNE` — You can't do that while you are immune
    pub const DAMAGE_IMMUNE: Self = Self(0x8C);
    /// `SPELL_FAILED_PREVENTED_BY_MECHANIC` — Can't do that while %s
    pub const PREVENTED_BY_MECHANIC: Self = Self(0x8D);
    /// `SPELL_FAILED_PLAY_TIME` — Maximum play time exceeded
    pub const PLAY_TIME: Self = Self(0x8E);
    /// `SPELL_FAILED_REPUTATION` — Your reputation isn't high enough
    pub const REPUTATION: Self = Self(0x8F);
    /// `SPELL_FAILED_MIN_SKILL` — Your skill is not high enough.  Requires %s (%d).
    pub const MIN_SKILL: Self = Self(0x90);
    /// `SPELL_FAILED_UNKNOWN` — Generic out of bounds response:  Unknown reason
    pub const UNKNOWN: Self = Self(0x91);
    /// `SPELL_FAILED_CLIENT_MAX`
    pub const CLIENT_MAX: Self = Self(0x92);
    /// `SPELL_NOT_FOUND`
    pub const NOT_FOUND: Self = Self(0xFE);
}
