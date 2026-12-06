//! Persistent player pets: the domain model, the hunter loyalty/happiness/feeding rules, and the
//! `character_pet` persistence layer.
//!
//! upstream: classic/src/game/Entities/Pet.{h,cpp} (`Pet::SavePetToDB` / `LoadPetFromDB`, the
//! loyalty/happiness ticks, `GetCurrentFoodBenefitLevel`, `HaveInDiet`) and the `character_pet` table.
//!
//! This module is deliberately self-contained: the pure rules are unit-tested here and the async DB
//! functions mirror [`crate::mail`]. The map task owns the live pet entity and calls into here to
//! persist it; nothing here touches in-world state.

use std::collections::{HashMap, HashSet};

use db::PgPool;
use shared::ObjectGuid;
use tokio::time::Instant;

use crate::entities::LoadError;

/// `PetType` — what kind of companion a pet is. upstream: Pet.h `enum PetType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PetType {
    /// A warlock minion or other resummonable summon. upstream: `SUMMON_PET`.
    Summon = 0,
    /// A tamed hunter beast — the only type with loyalty, happiness, and training. upstream:
    /// `HUNTER_PET`.
    Hunter = 1,
    /// A temporary guardian (mage water elemental, totems' elementals). upstream: `GUARDIAN_PET`.
    Guardian = 2,
    /// A vanity/cosmetic companion. upstream: `MINI_PET`.
    Mini = 3,
}

impl PetType {
    /// The stored `smallint` discriminant.
    #[must_use]
    pub fn as_i16(self) -> i16 {
        self as i16
    }

    /// Reconstructs a [`PetType`] from its stored discriminant, defaulting to [`PetType::Summon`]
    /// for an unknown value (a corrupt row never panics the load).
    #[must_use]
    pub fn from_i16(value: i16) -> Self {
        match value {
            1 => Self::Hunter,
            2 => Self::Guardian,
            3 => Self::Mini,
            _ => Self::Summon,
        }
    }
}

/// `character_pet.slot` values — the `PetSaveMode` that placed the pet. upstream: Pet.h
/// `enum PetSaveMode`.
pub mod slot {
    /// The active pet, resummoned on login. upstream: `PET_SAVE_AS_CURRENT`.
    pub const CURRENT: i16 = 0;
    /// First stable slot. upstream: `PET_SAVE_FIRST_STABLE_SLOT`.
    pub const FIRST_STABLE: i16 = 1;
    /// Last stable slot (`MAX_PET_STABLES`). upstream: `PET_SAVE_LAST_STABLE_SLOT`.
    pub const LAST_STABLE: i16 = 2;
    /// Stored but not auto-resummoned (a dismissed warlock minion). upstream: `PET_SAVE_NOT_IN_SLOT`.
    pub const NOT_IN_SLOT: i16 = 100;
}

/// The number of stable slots one owner has. upstream: `MAX_PET_STABLES`.
pub const MAX_STABLE_SLOTS: i16 = 2;

/// `PET_TALK_SPECIAL_SPELL` — the pet-talk id sent when a summon casts its special.
/// upstream: classic/src/game/Entities/Pet.h:115 (`enum PetTalk`).
pub const PET_TALK_SPECIAL_SPELL: u32 = 0;
/// `PET_TALK_ATTACK` — the pet-talk id sent when a summon is ordered onto a target.
/// upstream: classic/src/game/Entities/Pet.h:116 (`enum PetTalk`).
pub const PET_TALK_ATTACK: u32 = 1;

/// `PetModeFlags` — the word `SMSG_PET_MODE` carries, telling the client what stance the pet is in
/// and whether its action bar is usable at all. upstream: classic/src/game/Entities/Pet.h
/// `enum PetModeFlags` (:51-64).
///
/// # The enum's names and the value upstream actually builds disagree
///
/// `Pet::SetModeFlags` is only ever handed `PetModeFlags(AI()->GetReactState() |
/// charmInfo->GetCommandState() * 0x100)` (Pet.cpp:810/819, Player.cpp:1844) — the **react** state in
/// the low bits and the **command** state in the `0x100` bits. The enum labels the other way round:
/// `STAY/FOLLOW/ATTACK` (0/1/2) are the *command* triple and `PASSIVE/DEFENSIVE/AGGRESSIVE`
/// (0/0x100/0x200) the *react* triple. The two agree only because the default of each is `1`
/// (`PET_MODE_DEFAULT` = `0x101`, and `mode_flags(REACT_DEFENSIVE, COMMAND_FOLLOW)` = `0x101` too);
/// they part company the moment a pet is set aggressive or told to stay.
///
/// This port sends the word upstream builds, byte for byte — the reference server is what any claim
/// about the 1.12 client's reading of this packet would be measured against, and swapping the halves
/// here would be a divergence nobody asked for. The suspected defect is written up in
/// `docs/porting/UPSTREAM_BUGS.md` instead.
pub mod mode {
    /// upstream: `PET_MODE_STAY`.
    pub const STAY: u32 = 0x000_0000;
    /// upstream: `PET_MODE_FOLLOW`.
    pub const FOLLOW: u32 = 0x000_0001;
    /// upstream: `PET_MODE_ATTACK`.
    pub const ATTACK: u32 = 0x000_0002;
    /// upstream: `PET_MODE_PASSIVE`.
    pub const PASSIVE: u32 = 0x000_0000;
    /// upstream: `PET_MODE_DEFENSIVE`.
    pub const DEFENSIVE: u32 = 0x000_0100;
    /// upstream: `PET_MODE_AGGRESSIVE`.
    pub const AGGRESSIVE: u32 = 0x000_0200;
    /// The pet's action bar is greyed out and every command it carries is refused — set while the
    /// owner rides a mount that kept the pet out. upstream: `PET_MODE_DISABLE_ACTIONS`.
    pub const DISABLE_ACTIONS: u32 = 0x800_0000;
    /// What the client assumes at summon time, so nothing has to be sent for a fresh pet.
    /// upstream: `PET_MODE_DEFAULT`.
    pub const DEFAULT: u32 = FOLLOW | DEFENSIVE;
}

/// `CREATURE_TYPE_BEAST`. upstream: classic/src/game/Globals/SharedDefines.h `CreatureType`.
pub const CREATURE_TYPE_BEAST: u8 = 1;

/// `CreatureTypeFlags::TAMEABLE`. NOTE this is `0x1` of `creature_template.creaturetypeflags`, not
/// the `0x10` that `CreatureStaticFlags` spells `TAMEABLE` in the same header.
/// upstream: classic/src/game/Entities/CreatureDefines.h `CreatureTypeFlags::TAMEABLE` (:284)
pub const TYPE_FLAG_TAMEABLE: u32 = 0x1;

/// Whether a `creature_template` may be tamed: a BEAST, with a non-zero family, carrying the
/// tameable type flag. The family clause is not redundant — "Mega Rabbit" (1757) is a flagged beast
/// with family 0, and taming it would produce a pet with no diet and no `CreatureFamily.dbc` row.
///
/// upstream: classic/src/game/Entities/Creature.h `CreatureInfo::isTameable` (:201)
#[must_use]
pub const fn is_tameable(creature_type: u8, family: u32, type_flags: u32) -> bool {
    creature_type == CREATURE_TYPE_BEAST && family != 0 && type_flags & TYPE_FLAG_TAMEABLE != 0
}

/// The mode word for a pet standing in `react`/`command`, as upstream composes it.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::Unmount` (:1844) —
/// `PetModeFlags(pet->AI()->GetReactState() | charmInfo->GetCommandState() * 0x100)`
#[must_use]
pub const fn mode_flags(react: u8, command: u8) -> u32 {
    react as u32 | ((command as u32) * 0x100)
}

/// Longest pet name the client allows. upstream: `ObjectMgr.h` `MAX_PET_NAME`.
pub const MAX_PET_NAME: usize = 12;

/// One happiness band is `HAPPINESS_LEVEL_SIZE` points wide; happiness runs `0..=3×` this.
/// upstream: Pet.h `HAPPINESS_LEVEL_SIZE`.
pub const HAPPINESS_LEVEL_SIZE: u32 = 333_000;

/// A freshly tamed pet starts in the middle of the UNHAPPY band. upstream: the
/// `SetPower(POWER_HAPPINESS, 166500)` at tame time.
pub const START_HAPPINESS: u32 = 166_500;

/// The maximum happiness a pet can hold. upstream: the `POWER_HAPPINESS` cap.
pub const MAX_HAPPINESS: u32 = HAPPINESS_LEVEL_SIZE * 3;

/// How often a hunter pet loses happiness. upstream: `m_happinessTimer` (7.5 s).
pub const HAPPINESS_TICK_MS: u32 = 7_500;

/// How often a hunter pet's loyalty is re-evaluated. upstream: `m_loyaltyTimer` (12 s).
pub const LOYALTY_TICK_MS: u32 = 12_000;

/// Loyalty points needed to advance to the next level (1-indexed by current level). upstream:
/// `LevelUpLoyalty[6]`.
const LEVEL_UP_LOYALTY: [u32; 6] = [5_500, 11_500, 17_000, 23_500, 31_000, 39_500];

/// Loyalty points a pet starts a level with. upstream: `LevelStartLoyalty[6]`.
const LEVEL_START_LOYALTY: [u32; 6] = [2_000, 4_500, 7_000, 10_000, 13_500, 17_500];

/// The lowest loyalty level. upstream: `REBELLIOUS`.
pub const LOYALTY_MIN: u8 = 1;
/// The highest loyalty level. upstream: `BEST_FRIEND`.
pub const LOYALTY_MAX: u8 = 6;
/// Loyalty points a freshly tamed pet starts with (at REBELLIOUS, before any drift). upstream:
/// `Pet::CreateBaseAtCreature` (`m_loyaltyPoints = 1000`).
pub const TAME_LOYALTY_POINTS: i32 = 1000;

/// A pet's happiness band, which drives its damage and its loyalty drift. upstream: Pet.h
/// `enum HappinessState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Happiness {
    /// Below one band: the pet deals reduced damage and loses loyalty. upstream: `UNHAPPY`.
    Unhappy,
    /// The middle band: normal damage, slow loyalty gain. upstream: `CONTENT`.
    Content,
    /// The top band: bonus damage, fast loyalty gain. upstream: `HAPPY`.
    Happy,
}

impl Happiness {
    /// The melee-damage multiplier this band applies. upstream: `Pet::GetHappinessState` feeding the
    /// `±25%` damage modifier (UNHAPPY ×0.75, CONTENT ×1.0, HAPPY ×1.25).
    #[must_use]
    pub fn damage_factor(self) -> f32 {
        match self {
            Self::Unhappy => 0.75,
            Self::Content => 1.0,
            Self::Happy => 1.25,
        }
    }
}

/// The happiness band a `happiness` power value falls in. upstream: `Pet::GetHappinessState`.
#[must_use]
pub fn happiness_state(happiness: u32) -> Happiness {
    if happiness < HAPPINESS_LEVEL_SIZE {
        Happiness::Unhappy
    } else if happiness >= HAPPINESS_LEVEL_SIZE * 2 {
        Happiness::Happy
    } else {
        Happiness::Content
    }
}

/// The happiness a hunter pet loses on one 7.5 s beat at `loyalty_level`, `1.5×` while in combat.
/// upstream: `Pet::LooseHappiness` — `(140 >> loyaltyLevel) * 125`.
#[must_use]
pub fn happiness_loss(loyalty_level: u8, in_combat: bool) -> u32 {
    let level = loyalty_level.clamp(LOYALTY_MIN, LOYALTY_MAX);
    let base = (140u32 >> level) * 125;
    if in_combat {
        // upstream multiplies by 1.5 in int math (truncating).
        base * 3 / 2
    } else {
        base
    }
}

/// The loyalty-point delta applied on one 12 s loyalty beat for a given happiness band.
/// upstream: `Pet::TickLoyaltyChange` (HAPPY +20, CONTENT +10, UNHAPPY −20).
#[must_use]
pub fn loyalty_tick_delta(state: Happiness) -> i32 {
    match state {
        Happiness::Happy => 20,
        Happiness::Content => 10,
        Happiness::Unhappy => -20,
    }
}

/// Loyalty points required to advance past `loyalty_level`. upstream: `Pet::GetMaxLoyaltyPoints`.
#[must_use]
pub fn max_loyalty_points(loyalty_level: u8) -> u32 {
    // The clamp keeps `idx` in `0..6`; the `unwrap_or` is unreachable.
    let idx = usize::from(loyalty_level.clamp(LOYALTY_MIN, LOYALTY_MAX) - 1);
    LEVEL_UP_LOYALTY.get(idx).copied().unwrap_or(0)
}

/// Loyalty points a pet holds on entering `loyalty_level`. upstream: `Pet::GetStartLoyaltyPoints`.
#[must_use]
pub fn start_loyalty_points(loyalty_level: u8) -> u32 {
    // The clamp keeps `idx` in `0..6`; the `unwrap_or` is unreachable.
    let idx = usize::from(loyalty_level.clamp(LOYALTY_MIN, LOYALTY_MAX) - 1);
    LEVEL_START_LOYALTY.get(idx).copied().unwrap_or(0)
}

/// The `UNIT_TRAINING_POINTS` word a pet of `pet_type` holding `training_points` shows the client.
///
/// The client reads this field as the *unspent* budget and displays it negated, so the server
/// stores the negation: a pet in credit (`training_points >= 0`) sends `-(training_points + 1)` —
/// the extra `-1` is the client's off-by-one — and a pet in debt sends the plain negation, a
/// positive word. Only a tamed beast has a budget at all; every other pet type sends `0`.
///
/// The word goes on the wire as `(uint32)` — the reference's own cast — so the common in-credit
/// case is a very large unsigned value, which is exactly what the 1.12 client expects.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::GetDispTP` (:982-990), written by
/// `Pet::SetTP` (:976-980)
#[must_use]
pub const fn disp_training_points(pet_type: PetType, training_points: i32) -> i32 {
    if !matches!(pet_type, PetType::Hunter) {
        return 0;
    }
    if training_points < 0 {
        // `-m_TP`. `wrapping_neg` only differs from `-` at `i32::MIN`, which no training-point
        // budget reaches (upstream's `-m_TP` is undefined there; this is defined and never taken).
        training_points.wrapping_neg()
    } else {
        // `-(m_TP + 1)`.
        training_points.wrapping_add(1).wrapping_neg()
    }
}

/// How many times "Feed Pet Effect" (spell 1539) banks the food benefit. `Spell::EffectFeedPet`
/// casts it with `GetCurrentFoodBenefitLevel` as its *per-tick* base points; the spell is a
/// `SPELL_AURA_PERIODIC_ENERGIZE` on `POWER_HAPPINESS` with `EffectAmplitude[0] = 2000` ms and
/// `DurationIndex = 18`, and `SpellDuration.dbc` row 18 is 20000 ms — ten ticks (`Aura::Update`
/// ticks "also at `m_periodicTimer` == 0 to prevent lost last tick").
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectFeedPet` + Spell.dbc entry 1539.
pub const FEED_PET_TICKS: u32 = 10;

/// The total happiness one feed of `item_level` food grants a pet of `pet_level` — the per-tick
/// [`food_benefit_level`] banked once per "Feed Pet Effect" tick.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectFeedPet` (the
/// `CastCustomSpell(EffectTriggerSpell, &benefit)` whose aura energizes `benefit` per tick).
#[must_use]
pub fn feed_pet_happiness(pet_level: u32, item_level: u32) -> u32 {
    food_benefit_level(pet_level, item_level).saturating_mul(FEED_PET_TICKS)
}

/// The happiness a feed of `item_level` food grants a pet of `pet_level` **per tick** of the Feed
/// Pet Effect aura: full benefit while the food is within 5 levels below the pet, decaying in steps,
/// nothing past 14 levels under. See [`feed_pet_happiness`] for the total one feed banks.
/// upstream: `Pet::GetCurrentFoodBenefitLevel`.
#[must_use]
pub fn food_benefit_level(pet_level: u32, item_level: u32) -> u32 {
    if pet_level <= item_level + 5 {
        35_000
    } else if pet_level <= item_level + 10 {
        17_000
    } else if pet_level <= item_level + 14 {
        8_000
    } else {
        0
    }
}

/// Whether a pet whose family diet is `food_mask` (`CreatureFamily.petFoodMask`) eats food of
/// `food_type` (`ItemPrototype.FoodType`, 1-indexed; `0` = not food). upstream: `Pet::HaveInDiet`.
#[must_use]
pub fn have_in_diet(food_mask: u32, food_type: u32) -> bool {
    if food_type == 0 {
        return false;
    }
    food_mask & (1 << (food_type - 1)) != 0
}

/// The number of pet action-bar slots, serialized into `character_pet.action_bar`. upstream:
/// classic/src/game/Entities/Unit.h `MAX_UNIT_ACTION_BAR_INDEX` (:872)
pub const ACTION_BAR_SLOTS: usize = 10;

/// `ActiveStates`: the high byte of a packed pet action-bar button.
/// upstream: classic/src/game/Entities/Unit.h `ActiveStates` (:808-816)
pub mod act {
    /// A spell that is not cast by hand from the bar, or cannot autocast.
    pub const PASSIVE: u32 = 0x01;
    /// A reaction-state button (aggressive / defensive / passive).
    pub const REACTION: u32 = 0x06;
    /// A command button (attack / follow / stay).
    pub const COMMAND: u32 = 0x07;
    /// A castable spell with its autocast off.
    pub const DISABLED: u32 = 0x81;
    /// A castable spell with its autocast on.
    pub const ENABLED: u32 = 0xC1;
}

/// The spell slots of a pet bar; the three before hold the commands and the three after the
/// reactions. upstream: classic/src/game/Entities/Unit.h `ActionBarIndex` (:864-870,
/// `ACTION_BAR_INDEX_PET_SPELL_START` / `ACTION_BAR_INDEX_PET_SPELL_END`)
const PET_SPELL_SLOTS: std::ops::Range<usize> = 3..7;

/// `MAKE_UNIT_ACTION_BUTTON(action, type)`. upstream: classic/src/game/Entities/Unit.h (:829)
#[must_use]
pub const fn action_button(action: u32, kind: u32) -> u32 {
    (action & 0x00FF_FFFF) | (kind << 24)
}

/// `UNIT_ACTION_BUTTON_TYPE`: a packed button's [`act`] state. upstream: Unit.h (:827)
#[must_use]
pub const fn button_type(packed: u32) -> u32 {
    packed >> 24
}

/// `UNIT_ACTION_BUTTON_ACTION`: a packed button's spell or command id. upstream: Unit.h (:826)
#[must_use]
pub const fn button_action(packed: u32) -> u32 {
    packed & 0x00FF_FFFF
}

/// `UnitActionBarEntry::IsActionBarForSpell`: a disabled, enabled or passive button addresses a
/// spell. upstream: classic/src/game/Entities/Unit.h (:840-844)
const fn is_for_spell(packed: u32) -> bool {
    matches!(
        button_type(packed),
        act::DISABLED | act::ENABLED | act::PASSIVE
    )
}

/// A controlled unit's action bar: ten packed `(type << 24) | action` buttons — what the owner's
/// client shows, button for button, and what it edits with `CMSG_PET_SET_ACTION`.
///
/// upstream: classic/src/game/Entities/Unit.h `CharmInfo::PetActionBar` (:952) and its
/// `UnitActionBarEntry` (:831-860)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PetActionBar {
    /// Each slot's packed button.
    pub slots: [u32; ACTION_BAR_SLOTS],
}

impl Default for PetActionBar {
    /// A fresh `CharmInfo`'s bar: every slot an empty `ACT_DISABLED` button.
    /// upstream: classic/src/game/Entities/Unit.h `UnitActionBarEntry::UnitActionBarEntry` (:833)
    fn default() -> Self {
        Self {
            slots: [action_button(0, act::DISABLED); ACTION_BAR_SLOTS],
        }
    }
}

impl PetActionBar {
    /// The pet bar's starting layout: attack, follow and stay; four empty spell slots; then
    /// aggressive, defensive and passive.
    /// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::InitPetActionBar` (:9520-9533)
    #[must_use]
    pub fn new_pet() -> Self {
        let mut bar = Self::default();
        // "the first 3 SpellOrActions are attack, follow and stay" / "last 3 SpellOrActions are
        // reactions": both count down from `COMMAND_ATTACK` (2).
        for (i, action) in (0..3).rev().enumerate() {
            bar.set(i, action, act::COMMAND);
            bar.set(PET_SPELL_SLOTS.end + i, action, act::REACTION);
        }
        for slot in PET_SPELL_SLOTS {
            bar.set(slot, 0, act::DISABLED);
        }
        bar
    }

    /// A possess (charm) bar before its spells go on: a fresh `CharmInfo`'s bar with every slot
    /// but the first made an empty `ACT_PASSIVE` button — the loop starts at
    /// `ACTION_BAR_INDEX_START + 1`, so slot 0 keeps the constructor's `(0, ACT_DISABLED)`.
    /// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::InitEmptyActionBar` (:9535-9539)
    #[must_use]
    pub fn new_empty() -> Self {
        let mut bar = Self::default();
        for slot in 1..ACTION_BAR_SLOTS {
            bar.set(slot, 0, act::PASSIVE);
        }
        bar
    }

    /// `CharmInfo::AddSpellToActionBar` with a forced slot: the slot takes `spell` as `kind` only
    /// while it is an empty spell button. `false` when it is filled, not a spell button, or past
    /// the bar. upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::AddSpellToActionBar`
    /// (:9655-9662)
    pub fn add_spell_at(&mut self, index: usize, spell: u32, kind: u32) -> bool {
        match self.slots.get_mut(index) {
            Some(slot) if button_action(*slot) == 0 && is_for_spell(*slot) => {
                *slot = action_button(spell, kind);
                true
            }
            _ => false,
        }
    }

    /// `CharmInfo::SetActionBar`: writes one slot. An index past the bar is ignored (upstream's
    /// callers check it first).
    /// upstream: classic/src/game/Entities/Unit.h `CharmInfo::SetActionBar` (:904-907)
    pub fn set(&mut self, index: usize, action: u32, kind: u32) {
        if let Some(slot) = self.slots.get_mut(index) {
            *slot = action_button(action, kind);
        }
    }

    /// `CharmInfo::GetActionBarEntry`: one slot's packed button, `None` past the bar.
    /// upstream: classic/src/game/Entities/Unit.h `CharmInfo::GetActionBarEntry` (:908)
    #[must_use]
    pub fn entry(&self, index: usize) -> Option<u32> {
        self.slots.get(index).copied()
    }

    /// `CharmInfo::AddSpellToActionBar` without a forced slot: a slot already holding another rank
    /// of `spell` (same `first_in_chain`) takes the new rank in place, keeping its state; else the
    /// first empty spell slot takes it as `kind`. `false` when the bar has no room.
    /// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::AddSpellToActionBar` (:9653-9690)
    pub fn add_spell(
        &mut self,
        spell: u32,
        kind: u32,
        first_in_chain: impl Fn(u32) -> u32,
    ) -> bool {
        let first = first_in_chain(spell);
        // "new spellInfo rank can be already listed"
        for slot in &mut self.slots {
            let action = button_action(*slot);
            if action != 0 && is_for_spell(*slot) && first_in_chain(action) == first {
                *slot = action_button(spell, button_type(*slot));
                return true;
            }
        }
        // "or use empty slot in other case"
        for slot in &mut self.slots {
            if button_action(*slot) == 0 && is_for_spell(*slot) {
                *slot = action_button(spell, kind);
                return true;
            }
        }
        false
    }

    /// `CharmInfo::SetSpellAutocast`: the first spell slot holding `spell` shows its autocast on or
    /// off. upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::SetSpellAutocast` (:9790-9800)
    pub fn set_spell_autocast(&mut self, spell: u32, enabled: bool) {
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|slot| button_action(**slot) == spell && is_for_spell(**slot))
        {
            let kind = if enabled { act::ENABLED } else { act::DISABLED };
            *slot = action_button(spell, kind);
        }
    }

    /// Empties every spell slot holding a spell `known` refuses — one the pet no longer knows.
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::CleanupActionBar` (:1941-1948)
    pub fn cleanup(&mut self, known: impl Fn(u32) -> bool) {
        for slot in &mut self.slots {
            let action = button_action(*slot);
            if action != 0 && is_for_spell(*slot) && !known(action) {
                *slot = action_button(0, act::DISABLED);
            }
        }
    }

    /// Serializes the bar to the upstream `abdata` blob: `"type action "` per slot, trailing space.
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::SavePetToDB` (:499-503)
    #[must_use]
    pub fn serialize(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::with_capacity(ACTION_BAR_SLOTS * 8);
        for slot in self.slots {
            // Writing into a String is infallible.
            let _ = write!(out, "{} {} ", button_type(slot), button_action(slot));
        }
        out
    }

    /// `CharmInfo::LoadPetActionBar`: the pet layout, overwritten slot by slot from an `abdata`
    /// blob of exactly twenty tokens; any other blob keeps the layout ("non critical, will reset to
    /// default"). A loaded spell button whose spell `autocastable` does not know (`None`) is
    /// emptied, and one that cannot autocast (`Some(false)`) is made `ACT_PASSIVE`.
    ///
    /// A token that is not a number also keeps the layout: upstream's `std::stoul` throws there
    /// and takes the whole server down over one corrupt row, which is not mirrored.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::LoadPetActionBar` (:9752-9782)
    #[must_use]
    pub fn load(blob: &str, autocastable: impl Fn(u32) -> Option<bool>) -> Self {
        let layout = Self::new_pet();
        let tokens: Option<Vec<u64>> = blob
            .split(' ')
            .filter(|token| !token.is_empty())
            .map(|token| token.parse().ok())
            .collect();
        let Some(tokens) = tokens.filter(|tokens| tokens.len() == ACTION_BAR_SLOTS * 2) else {
            return layout;
        };
        let mut bar = layout;
        for (index, &[kind, action]) in tokens.as_chunks::<2>().0.iter().enumerate() {
            // "use unsigned cast to avoid sign negative format use at long-> ActiveStates (int)
            // conversion": `(uint8)std::stoul(..)` keeps the low byte of the type, and the action
            // is `uint32`.
            let (kind, action) = (kind & 0xFF, action & 0xFFFF_FFFF);
            bar.set(
                index,
                u32::try_from(action).unwrap_or(0),
                u32::try_from(kind).unwrap_or(0),
            );
            // "check correctness"
            let packed = bar.entry(index).unwrap_or(0);
            if is_for_spell(packed) {
                let spell = button_action(packed);
                match autocastable(spell) {
                    None => bar.set(index, 0, act::DISABLED),
                    Some(false) => bar.set(index, spell, act::PASSIVE),
                    Some(true) => {}
                }
            }
        }
        bar
    }
}

/// A persisted pet, mirroring one `character_pet` row. The map task fills this from the live pet to
/// save, and rebuilds the pet from it on load. upstream: the `character_pet` column set.
#[derive(Debug, Clone)]
pub struct PetRow {
    /// Globally-unique pet id (upstream `Pet::GetPetNumber`).
    pub pet_number: u32,
    /// Owning player's low guid.
    pub owner: u32,
    /// `creature_template` entry.
    pub entry: u32,
    /// Display model id.
    pub model_id: u32,
    /// The spell that created the pet (a tame or summon spell).
    pub created_by_spell: u32,
    /// What kind of pet this is.
    pub pet_type: PetType,
    /// Pet level.
    pub level: u32,
    /// Accumulated XP toward the next level.
    pub experience: u32,
    /// Saved reaction stance (`REACT_*`).
    pub react_state: u8,
    /// Saved command stance (`COMMAND_STAY` / `COMMAND_FOLLOW`) — restored so a pet told to stay
    /// does not revert to heeling after a relog. upstream: the `abdata` command slot.
    pub command_state: u8,
    /// Loyalty points within the current loyalty level (may be negative). Hunter pets only.
    pub loyalty_points: i32,
    /// Loyalty level (`REBELLIOUS`..`BEST_FRIEND`). Hunter pets only; `1` otherwise.
    pub loyalty_level: u8,
    /// Owner XP remaining before the next loyalty level may be reached.
    pub xp_for_next_loyalty: u32,
    /// Available (or, when negative, owed) training points.
    pub training_points: i32,
    /// The pet's name.
    pub name: String,
    /// Whether the owner has renamed the pet (the rename UI is then suppressed).
    pub renamed: bool,
    /// The `PetSaveMode` slot (see [`slot`]).
    pub slot: i16,
    /// Health at save time.
    pub cur_health: u32,
    /// Power (mana/focus) at save time.
    pub cur_mana: u32,
    /// Happiness power at save time (hunter pets only).
    pub cur_happiness: u32,
    /// Unix second of the last save.
    pub save_time: i64,
    /// Cost of the next talent reset.
    pub reset_talents_cost: u32,
    /// Unix second of the last talent reset.
    pub reset_talents_time: i64,
    /// Serialized action bar (`abdata`).
    pub action_bar: String,
    /// Serialized teach-spells (`TeachSpelldata`).
    pub teach_spells: String,
    /// The pet's spell book (`pet_spell` rows), each with its autocast state.
    pub spells: Vec<PetSpell>,
}

/// One `pet_spell` row: a spell the pet knows and its `ActiveStates` — [`act::ENABLED`] (autocast
/// on), [`act::DISABLED`] (autocast off), [`act::PASSIVE`] (cannot autocast), or [`ACT_DECIDE`]
/// (a row saved before the state was kept: autocast on when the spell can autocast).
/// upstream: classic/src/game/Entities/Pet.h `PetSpell` (`active`), saved by `Pet::_SaveSpells`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PetSpell {
    /// The spell.
    pub spell: u32,
    /// Its `ActiveStates`.
    pub active: u32,
}

/// `ActiveStates::ACT_DECIDE`: a state still to be decided from the spell itself.
/// upstream: classic/src/game/Entities/Unit.h `ActiveStates` (:815)
pub const ACT_DECIDE: u32 = 0x00;

impl PetSpell {
    /// Whether this saved spell comes back on autocast: `addSpell` turns autocast on for
    /// `ACT_ENABLED`, and for `ACT_DECIDE` when the spell can autocast (`autocastable`).
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::addSpell` (:1828-1834, :1873-1874)
    #[must_use]
    pub fn restores_autocast(self, autocastable: bool) -> bool {
        autocastable && matches!(self.active, act::ENABLED | ACT_DECIDE)
    }
}

#[cfg(test)]
impl PetRow {
    /// A saved level-10 hunter beast (a Plainstrider, entry 1109) of `owner` numbered
    /// `pet_number`, sitting in `slot` with `cur_health` — the row shape the stable tests seed.
    pub(crate) fn test_hunter(owner: u32, pet_number: u32, slot: i16, cur_health: u32) -> Self {
        Self {
            pet_number,
            owner,
            entry: 1_109,
            model_id: 1_220,
            created_by_spell: 0,
            pet_type: PetType::Hunter,
            level: 10,
            experience: 0,
            react_state: REACT_DEFENSIVE,
            command_state: COMMAND_FOLLOW,
            loyalty_points: 0,
            loyalty_level: LOYALTY_MIN,
            xp_for_next_loyalty: 0,
            training_points: 0,
            name: format!("Stable{pet_number}"),
            renamed: false,
            slot,
            cur_health,
            cur_mana: 0,
            cur_happiness: START_HAPPINESS,
            save_time: 0,
            reset_talents_cost: 0,
            reset_talents_time: 0,
            action_bar: String::new(),
            teach_spells: String::new(),
            spells: Vec::new(),
        }
    }
}

// Pet numbers are now allocated in memory by `db::pet_ids` (seeded from `MAX(pet_number)` at
// startup), so a pet's number is known synchronously on first save instead of via a `pet_number_seq`
// `nextval` round-trip. The `pet_number_seq` sequence is left in place but unused.

/// Loads `owner`'s current (login-resummoned) pet, if any. upstream: the `LoadPetFromDB` query for
/// `slot = PET_SAVE_AS_CURRENT`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_current_pet(pool: &PgPool, owner: u32) -> Result<Option<PetRow>, LoadError> {
    load_pet_in_slot(pool, owner, slot::CURRENT).await
}

/// Loads `owner`'s pet in a specific `slot`, if any.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_pet_in_slot(
    pool: &PgPool,
    owner: u32,
    slot: i16,
) -> Result<Option<PetRow>, LoadError> {
    let row = sqlx::query!(
        r#"SELECT pet_number, owner_guid, entry, model_id, created_by_spell, pet_type, level,
                  experience, react_state, command_state, loyalty_points, loyalty_level,
                  xp_for_next_loyalty, training_points, name, renamed, slot, cur_health, cur_mana,
                  cur_happiness, save_time, reset_talents_cost, reset_talents_time, action_bar,
                  teach_spells
           FROM vanilla.character_pet
           WHERE owner_guid = $1 AND slot = $2
           LIMIT 1"#,
        i64::from(owner),
        slot,
    )
    .fetch_optional(pool)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let pet_number = u32::try_from(r.pet_number).unwrap_or(0);
    let spells = load_pet_spells(pool, pet_number).await?;
    Ok(Some(PetRow {
        pet_number,
        owner: u32::try_from(r.owner_guid).unwrap_or(0),
        entry: u32::try_from(r.entry).unwrap_or(0),
        model_id: u32::try_from(r.model_id).unwrap_or(0),
        created_by_spell: u32::try_from(r.created_by_spell).unwrap_or(0),
        pet_type: PetType::from_i16(r.pet_type),
        spells,
        level: u32::try_from(r.level).unwrap_or(1),
        experience: u32::try_from(r.experience).unwrap_or(0),
        react_state: u8::try_from(r.react_state).unwrap_or(1),
        command_state: u8::try_from(r.command_state).unwrap_or(COMMAND_FOLLOW),
        loyalty_points: r.loyalty_points,
        loyalty_level: u8::try_from(r.loyalty_level).unwrap_or(1),
        xp_for_next_loyalty: u32::try_from(r.xp_for_next_loyalty).unwrap_or(0),
        training_points: r.training_points,
        name: r.name,
        renamed: r.renamed,
        slot: r.slot,
        cur_health: u32::try_from(r.cur_health).unwrap_or(0),
        cur_mana: u32::try_from(r.cur_mana).unwrap_or(0),
        cur_happiness: u32::try_from(r.cur_happiness).unwrap_or(0),
        save_time: r.save_time,
        reset_talents_cost: u32::try_from(r.reset_talents_cost).unwrap_or(0),
        reset_talents_time: r.reset_talents_time,
        action_bar: r.action_bar,
        teach_spells: r.teach_spells,
    }))
}

/// `owner`'s stored pet among the rows a resummon may draw on — the current one and the unstabled
/// ones — optionally narrowed to a single `entry`. This is the row `Pet::LoadPetFromDB` picks for
/// both arms of `Spell::EffectSummonPet`: the hunter's Call Pet passes no entry
/// (`LoadPetFromDB(_player, spawnPos)`), a warlock's Summon Imp passes the summon's misc entry
/// (`LoadPetFromDB(_player, spawnPos, petentry)`).
///
/// Upstream's two `WHERE` clauses are one statement here, with `entry = 0` standing for "any";
/// upstream writes no `ORDER BY`, and this port takes the lowest `pet_number` (see
/// [`SavedPets::find`], which resolves the same question on the map thread).
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::LoadPetFromDB` (:161-180) +
/// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonPet` (:3241/3259)
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_unstabled_pet(
    pool: &PgPool,
    owner: u32,
    entry: u32,
) -> Result<Option<PetRow>, LoadError> {
    use sqlx::Row as _;
    // Runtime query, not the checked macro: `.sqlx` is frozen. Every column is decoded below, and
    // `the_unstabled_pet_row_decodes_against_the_live_schema` runs it against the real table.
    let row = sqlx::query(
        "SELECT pet_number, owner_guid, entry, model_id, created_by_spell, pet_type, level, \
                experience, react_state, command_state, loyalty_points, loyalty_level, \
                xp_for_next_loyalty, training_points, name, renamed, slot, cur_health, cur_mana, \
                cur_happiness, save_time, reset_talents_cost, reset_talents_time, action_bar, \
                teach_spells \
         FROM vanilla.character_pet \
         WHERE owner_guid = $1 AND ($2 = 0 OR entry = $2) AND (slot = $3 OR slot > $4) \
         ORDER BY pet_number LIMIT 1",
    )
    .bind(i64::from(owner))
    .bind(i32::try_from(entry).unwrap_or(0))
    .bind(slot::CURRENT)
    .bind(slot::LAST_STABLE)
    .fetch_optional(pool)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let pet_number = u32::try_from(r.try_get::<i32, _>("pet_number")?).unwrap_or(0);
    let spells = load_pet_spells(pool, pet_number).await?;
    Ok(Some(PetRow {
        pet_number,
        owner: u32::try_from(r.try_get::<i64, _>("owner_guid")?).unwrap_or(0),
        entry: u32::try_from(r.try_get::<i32, _>("entry")?).unwrap_or(0),
        model_id: u32::try_from(r.try_get::<i32, _>("model_id")?).unwrap_or(0),
        created_by_spell: u32::try_from(r.try_get::<i32, _>("created_by_spell")?).unwrap_or(0),
        pet_type: PetType::from_i16(r.try_get::<i16, _>("pet_type")?),
        spells,
        level: u32::try_from(r.try_get::<i32, _>("level")?).unwrap_or(1),
        experience: u32::try_from(r.try_get::<i32, _>("experience")?).unwrap_or(0),
        react_state: u8::try_from(r.try_get::<i16, _>("react_state")?).unwrap_or(REACT_DEFENSIVE),
        command_state: u8::try_from(r.try_get::<i16, _>("command_state")?)
            .unwrap_or(COMMAND_FOLLOW),
        loyalty_points: r.try_get("loyalty_points")?,
        loyalty_level: u8::try_from(r.try_get::<i16, _>("loyalty_level")?).unwrap_or(LOYALTY_MIN),
        xp_for_next_loyalty: u32::try_from(r.try_get::<i32, _>("xp_for_next_loyalty")?)
            .unwrap_or(0),
        training_points: r.try_get("training_points")?,
        name: r.try_get("name")?,
        renamed: r.try_get("renamed")?,
        slot: r.try_get("slot")?,
        cur_health: u32::try_from(r.try_get::<i32, _>("cur_health")?).unwrap_or(0),
        cur_mana: u32::try_from(r.try_get::<i32, _>("cur_mana")?).unwrap_or(0),
        cur_happiness: u32::try_from(r.try_get::<i32, _>("cur_happiness")?).unwrap_or(0),
        save_time: r.try_get("save_time")?,
        reset_talents_cost: u32::try_from(r.try_get::<i32, _>("reset_talents_cost")?).unwrap_or(0),
        reset_talents_time: r.try_get("reset_talents_time")?,
        action_bar: r.try_get("action_bar")?,
        teach_spells: r.try_get("teach_spells")?,
    }))
}

/// The slot bookkeeping a save performs on the owner's *other* `character_pet` rows before its own
/// row goes in. upstream: the "prevent duplicate using slot" UPDATE and the "prevent existence
/// another hunter pet" DELETE in `Pet::SavePetToDB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotEviction {
    /// The slot whose current occupant is demoted to [`slot::NOT_IN_SLOT`], if any. upstream:
    /// `if (mode <= PET_SAVE_LAST_STABLE_SLOT) UPDATE character_pet SET slot = PET_SAVE_NOT_IN_SLOT
    /// WHERE owner = ? AND slot = ?`.
    pub vacate: Option<i16>,
    /// Whether every other row of this owner in [`slot::CURRENT`] or past [`slot::LAST_STABLE`] is
    /// deleted — an owner may hold exactly one live hunter pet. upstream:
    /// `if (getPetType() == HUNTER_PET && (mode == PET_SAVE_AS_CURRENT || mode >
    /// PET_SAVE_LAST_STABLE_SLOT)) DELETE FROM character_pet WHERE owner = ? AND (slot = ? OR slot > ?)`.
    pub purge_hunter_rows: bool,
}

/// What a save of `pet_type` into `save_slot` evicts from the owner's other rows.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::SavePetToDB` (the two statements between the
/// by-id DELETE and the INSERT).
#[must_use]
pub fn slot_eviction(pet_type: PetType, save_slot: i16) -> SlotEviction {
    SlotEviction {
        vacate: (save_slot <= slot::LAST_STABLE).then_some(save_slot),
        purge_hunter_rows: matches!(pet_type, PetType::Hunter)
            && (save_slot == slot::CURRENT || save_slot > slot::LAST_STABLE),
    }
}

/// The advisory-lock namespace [`save_pet`] takes its per-owner lock in. Advisory locks live in one
/// flat 64-bit space shared by the whole database, so the key is `(class << 32) | owner_guid`: the
/// class keeps pet saves from ever colliding with another subsystem's lock over the same guid.
const PET_SAVE_LOCK_CLASS: i64 = 1;

/// The advisory-lock key [`save_pet`] serialises `owner`'s pet writes on.
fn pet_save_lock_key(owner: u32) -> i64 {
    (PET_SAVE_LOCK_CLASS << 32) | i64::from(owner)
}

/// Persists a pet, replacing any existing row with the same `pet_number` and evicting whatever else
/// held the target slot (see [`slot_eviction`]) — upstream saves with a `DELETE`, the slot
/// bookkeeping, then an `INSERT`, keeping at most one current pet per owner.
///
/// # Concurrency
///
/// The transaction's write set is not one row but **all** of `owner`'s `character_pet` rows: the
/// by-number `DELETE`, the slot-vacating `UPDATE` and the hunter purge each touch a different
/// subset of them, and each picks its rows up in whatever order the scan yields. Two such
/// transactions running at once therefore take the same rows in opposite orders and deadlock —
/// Postgres `40P01`, observed five times in one mass bot-creation burst.
///
/// Upstream never meets this: MaNGOS funnels every character write through one serialised
/// asynchronous queue, so two `SavePetToDB` transactions cannot overlap in the first place. The port
/// writes concurrently by design (see [`crate::persist`]), so the mutual exclusion has to be made
/// explicit — a transaction-scoped advisory lock on the owner, taken **first**, before any row is
/// touched. It is released by the commit or the rollback, needs no schema, and — unlike a
/// `SELECT … FOR UPDATE` over the owner's rows — also covers the case that has no rows to lock yet,
/// where two concurrent first-saves would otherwise each insert their own row and leave a duplicate.
///
/// That is why there is no retry here: a bounded retry would paper over a lock cycle that this
/// ordering makes impossible. Every writer of an owner's pet rows either goes through the
/// [`crate::persist`] shard keyed on that owner (strictly serial already) or through this lock; the
/// remaining single-statement writers ([`move_pet_to_slot`], [`delete_pet`]) hold one row lock and
/// wait on nothing, so they can block but never close a cycle.
///
/// # Errors
/// Returns [`LoadError`] if the write fails.
pub async fn save_pet(pool: &PgPool, pet: &PetRow) -> Result<(), LoadError> {
    let mut tx = pool.begin().await?;
    // Runtime query, not the checked macro: `.sqlx` is frozen. It binds one `bigint` and returns
    // nothing that is decoded, and `the_pet_save_owner_lock_decodes_against_the_live_schema` runs it
    // for real.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(pet_save_lock_key(pet.owner))
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "DELETE FROM vanilla.character_pet WHERE pet_number = $1",
        i32::try_from(pet.pet_number).unwrap_or(0),
    )
    .execute(&mut *tx)
    .await?;
    // Slot bookkeeping, in upstream's order: demote whoever holds the target slot, then (for a
    // hunter beast becoming current or being dismissed) drop the owner's other live pets.
    let eviction = slot_eviction(pet.pet_type, pet.slot);
    if let Some(vacate) = eviction.vacate {
        sqlx::query!(
            "UPDATE vanilla.character_pet SET slot = $1 WHERE owner_guid = $2 AND slot = $3",
            slot::NOT_IN_SLOT,
            i64::from(pet.owner),
            vacate,
        )
        .execute(&mut *tx)
        .await?;
    }
    if eviction.purge_hunter_rows {
        sqlx::query!(
            "DELETE FROM vanilla.character_pet \
             WHERE owner_guid = $1 AND (slot = $2 OR slot > $3)",
            i64::from(pet.owner),
            slot::CURRENT,
            slot::LAST_STABLE,
        )
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query!(
        "INSERT INTO vanilla.character_pet \
             (pet_number, owner_guid, entry, model_id, created_by_spell, pet_type, level, \
              experience, react_state, loyalty_points, loyalty_level, xp_for_next_loyalty, \
              training_points, name, renamed, slot, cur_health, cur_mana, cur_happiness, \
              save_time, reset_talents_cost, reset_talents_time, action_bar, teach_spells, \
              command_state) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, \
                 $19, $20, $21, $22, $23, $24, $25)",
        i32::try_from(pet.pet_number).unwrap_or(0),
        i64::from(pet.owner),
        i32::try_from(pet.entry).unwrap_or(0),
        i32::try_from(pet.model_id).unwrap_or(0),
        i32::try_from(pet.created_by_spell).unwrap_or(0),
        pet.pet_type.as_i16(),
        i32::try_from(pet.level).unwrap_or(1),
        i32::try_from(pet.experience).unwrap_or(0),
        i16::from(pet.react_state),
        pet.loyalty_points,
        i16::from(pet.loyalty_level),
        i32::try_from(pet.xp_for_next_loyalty).unwrap_or(0),
        pet.training_points,
        pet.name,
        pet.renamed,
        pet.slot,
        i32::try_from(pet.cur_health).unwrap_or(0),
        i32::try_from(pet.cur_mana).unwrap_or(0),
        i32::try_from(pet.cur_happiness).unwrap_or(0),
        pet.save_time,
        i32::try_from(pet.reset_talents_cost).unwrap_or(0),
        pet.reset_talents_time,
        pet.action_bar,
        pet.teach_spells,
        i16::from(pet.command_state),
    )
    .execute(&mut *tx)
    .await?;
    // Replace the spell book wholesale so spells the pet has unlearned don't linger. The character_pet
    // DELETE above already cascades these rows away, but the explicit replace keeps spell persistence
    // correct independently of that foreign key — and matches upstream's explicit `Pet::_SaveSpells`.
    // Runs on this transaction, so the replace commits atomically with the row write above.
    save_pet_spells(&mut tx, pet.pet_number, &pet.spells).await?;
    tx.commit().await?;
    Ok(())
}

/// The copper cost of each purchasable stable slot, indexed by `slots_owned` (slot 1 then slot 2).
/// upstream: `StableSlotPrices.dbc` (rows `{1, 500}`, `{2, 50000}`).
pub const STABLE_SLOT_PRICES: [u32; MAX_STABLE_SLOTS as usize] = [500, 50_000];

/// One pet shown in a stable-master's list (current pet, a stabled pet, or the dismissed one).
/// upstream: the per-row fields of `SendStablePet`.
#[derive(Debug, Clone)]
pub struct StabledRow {
    /// The pet's unique number.
    pub pet_number: u32,
    /// Creature template entry.
    pub entry: u32,
    /// Pet level.
    pub level: u8,
    /// The pet's name.
    pub name: String,
    /// Loyalty level.
    pub loyalty: u8,
    /// The `character_pet.slot` the pet sits in.
    pub slot: i16,
}

/// `owner`'s purchased stable-slot count (`0` when no row exists). upstream: `Player::m_stableSlots`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn stable_slot_count(pool: &PgPool, owner: u32) -> Result<u8, LoadError> {
    let row = sqlx::query!(
        "SELECT slots FROM vanilla.character_stable WHERE owner_guid = $1",
        i64::from(owner),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map_or(0, |r| u8::try_from(r.slots).unwrap_or(0)))
}

/// Sets `owner`'s purchased stable-slot count. upstream: the `m_stableSlots` increment in
/// `HandleBuyStableSlot` (persisted with the character).
///
/// # Errors
/// Returns [`LoadError`] if the write fails.
pub async fn set_stable_slot_count(pool: &PgPool, owner: u32, slots: u8) -> Result<(), LoadError> {
    sqlx::query!(
        "INSERT INTO vanilla.character_stable (owner_guid, slots) VALUES ($1, $2) \
         ON CONFLICT (owner_guid) DO UPDATE SET slots = EXCLUDED.slots",
        i64::from(owner),
        i16::from(slots),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Every pet of `owner` sitting in a stable slot (1..2) or dismissed-not-in-slot (100), ordered by
/// slot — what the stable list shows besides the live current pet. upstream: the `SendStablePet`
/// queries over `character_pet`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_stabled(pool: &PgPool, owner: u32) -> Result<Vec<StabledRow>, LoadError> {
    let rows = sqlx::query!(
        "SELECT pet_number, entry, level, name, loyalty_level, slot \
         FROM vanilla.character_pet \
         WHERE owner_guid = $1 AND slot IN ($2, $3, $4) \
         ORDER BY slot",
        i64::from(owner),
        slot::FIRST_STABLE,
        slot::LAST_STABLE,
        slot::NOT_IN_SLOT,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| StabledRow {
            pet_number: u32::try_from(r.pet_number).unwrap_or(0),
            entry: u32::try_from(r.entry).unwrap_or(0),
            level: u8::try_from(r.level).unwrap_or(1),
            name: r.name,
            loyalty: u8::try_from(r.loyalty_level).unwrap_or(1),
            slot: r.slot,
        })
        .collect())
}

/// The `(slot, entry)` of `owner`'s stabled pet `pet_number` (slots 1..2 only), or `None`.
/// upstream: the `SELECT entry, slot` in `HandleUnstablePet`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn stabled_pet_slot(
    pool: &PgPool,
    owner: u32,
    pet_number: u32,
) -> Result<Option<(i16, u32)>, LoadError> {
    let row = sqlx::query!(
        "SELECT slot, entry FROM vanilla.character_pet \
         WHERE owner_guid = $1 AND pet_number = $2 AND slot BETWEEN $3 AND $4",
        i64::from(owner),
        i32::try_from(pet_number).unwrap_or(0),
        slot::FIRST_STABLE,
        slot::LAST_STABLE,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.slot, u32::try_from(r.entry).unwrap_or(0))))
}

/// The lowest free stable slot in `1..=max_slots` for `owner`, or `None` when all are taken.
/// upstream: the `free_slot` scan in `HandleStablePet`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn first_free_stable_slot(
    pool: &PgPool,
    owner: u32,
    max_slots: u8,
) -> Result<Option<i16>, LoadError> {
    let rows = sqlx::query!(
        "SELECT slot FROM vanilla.character_pet \
         WHERE owner_guid = $1 AND slot BETWEEN $2 AND $3 ORDER BY slot",
        i64::from(owner),
        slot::FIRST_STABLE,
        slot::LAST_STABLE,
    )
    .fetch_all(pool)
    .await?;
    let taken: Vec<i16> = rows.into_iter().map(|r| r.slot).collect();
    for candidate in 1..=i16::from(max_slots) {
        if !taken.contains(&candidate) {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// Moves `owner`'s pet `pet_number` to `new_slot`. upstream: the `UPDATE character_pet SET slot`
/// in the stable handlers.
///
/// # Errors
/// Returns [`LoadError`] if the write fails.
pub async fn move_pet_to_slot(
    pool: &PgPool,
    owner: u32,
    pet_number: u32,
    new_slot: i16,
) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.character_pet SET slot = $1 WHERE owner_guid = $2 AND pet_number = $3",
        new_slot,
        i64::from(owner),
        i32::try_from(pet_number).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Moves every `owner` row sitting in `from_slot` to `to_slot` — the stable handlers' "change pet
/// slot directly in database" for a pet that is not summoned (a dismissed one at
/// `PET_SAVE_NOT_IN_SLOT`, or a temporarily unsummoned one still at `PET_SAVE_AS_CURRENT`).
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `HandleStablePet` (:709) /
/// `HandleUnstablePet` (:818) / `HandleStableSwapPet` (:964) —
/// `UPDATE character_pet SET slot = ? WHERE owner = ? AND slot = ?`
///
/// # Errors
/// Returns [`LoadError`] if the write fails.
pub async fn move_slot_rows(
    pool: &PgPool,
    owner: u32,
    from_slot: i16,
    to_slot: i16,
) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.character_pet SET slot = $1 WHERE owner_guid = $2 AND slot = $3",
        to_slot,
        i64::from(owner),
        from_slot,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The `(slot, entry)` of `owner`'s pet `pet_number` in whatever slot it sits, or `None`.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `HandleStableSwapPet` (:930) —
/// `SELECT slot,entry FROM character_pet WHERE owner = '%u' AND id = '%u'`
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn pet_slot_by_number(
    pool: &PgPool,
    owner: u32,
    pet_number: u32,
) -> Result<Option<(i16, u32)>, LoadError> {
    let row = sqlx::query!(
        "SELECT slot, entry FROM vanilla.character_pet WHERE owner_guid = $1 AND pet_number = $2",
        i64::from(owner),
        i32::try_from(pet_number).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.slot, u32::try_from(r.entry).unwrap_or(0))))
}

/// The spells of pet `pet_number` (`pet_spell`), each with its saved `active` state.
/// upstream: `Pet::_LoadSpells` (`SELECT spell,active FROM pet_spell`)
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_pet_spells(pool: &PgPool, pet_number: u32) -> Result<Vec<PetSpell>, LoadError> {
    let rows = sqlx::query!(
        "SELECT spell, active FROM vanilla.pet_spell WHERE pet_number = $1 ORDER BY spell",
        i32::try_from(pet_number).unwrap_or(0),
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| PetSpell {
            spell: u32::try_from(r.spell).unwrap_or(0),
            // `ActiveStates(fields[1].GetUInt8())`: the low byte.
            active: u32::try_from(r.active).unwrap_or(0) & 0xFF,
        })
        .filter(|s| s.spell != 0)
        .collect())
}

/// Replaces pet `pet_number`'s saved spell book (`pet_spell`) with `spells` — its whole book: the
/// create spells, everything it trained, its passives. Family passives never reach it: they are
/// not in the book (they are re-cast from the DBC on every arrival), as upstream's `_SaveSpells`
/// skips `PETSPELL_FAMILY`. Every prior row is deleted and the current set re-inserted, so spells
/// the pet has unlearned are removed. upstream: classic/src/game/Entities/Pet.cpp
/// `Pet::_SaveSpells` (:1554-1593).
///
/// Runs on the caller's `conn` (the transaction from [`save_pet`]) rather than opening its own, so the
/// spell replace commits atomically with the `character_pet` row write and never races a second
/// connection against the uncommitted parent row.
///
/// # Errors
/// Returns [`LoadError`] if a write fails.
async fn save_pet_spells(
    conn: &mut sqlx::PgConnection,
    pet_number: u32,
    spells: &[PetSpell],
) -> Result<(), LoadError> {
    let number = i32::try_from(pet_number).unwrap_or(0);
    sqlx::query!(
        "DELETE FROM vanilla.pet_spell WHERE pet_number = $1",
        number
    )
    .execute(&mut *conn)
    .await?;
    for spell in spells {
        sqlx::query!(
            "INSERT INTO vanilla.pet_spell (pet_number, spell, active) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING",
            number,
            i32::try_from(spell.spell).unwrap_or(0),
            i32::try_from(spell.active).unwrap_or(0),
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Deletes a pet by number (a hunter abandon, or a stable overwrite). upstream: the
/// `DELETE FROM character_pet` in `Pet::Unsummon(PET_SAVE_AS_DELETED)`.
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_pet(pool: &PgPool, pet_number: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "DELETE FROM vanilla.character_pet WHERE pet_number = $1",
        i32::try_from(pet_number).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The four columns `Pet::TryLoadFromDB` selects from one `character_pet` row, plus the two facts
/// that query answers with a join it does not write: which slot the row sits in (the `WHERE` clause
/// picks on it) and whether the row's `creature_template` still exists and is tameable (upstream
/// reaches that through `ObjectMgr::GetCreatureTemplate` on an in-memory store this port does not
/// keep).
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::TryLoadFromDB` (:89) —
/// `SELECT entry, curhealth, CreatedBySpell, PetType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedPet {
    /// The row's `pet_number` (upstream's `id`).
    pub pet_number: u32,
    /// `creature_template` entry.
    pub entry: u32,
    /// Health at the last save. `0` is what makes Call Pet answer `PETTAME_DEAD`.
    pub cur_health: u32,
    /// The spell that created the pet — a positive `SpellDuration` on it marks a temporary summon.
    pub created_by_spell: u32,
    /// What kind of pet the row holds.
    pub pet_type: PetType,
    /// The `character_pet.slot` the row sits in.
    pub slot: i16,
    /// Whether `entry` resolves to a `creature_template` row at all. A missing template is
    /// upstream's error-logged `SPELL_FAILED_NO_PET`.
    pub template_exists: bool,
    /// `CreatureInfo::isTameable()` for `entry` — a BEAST, with a non-zero family, carrying the
    /// tameable type flag. upstream: classic/src/game/Entities/Creature.h `CreatureInfo::isTameable`
    /// (:201)
    pub tameable: bool,
}

/// How `Pet::TryLoadFromDB` answered. Upstream returns a `SpellCastResult`; only three of its values
/// are reachable from that function, and each call site branches on exactly those.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::TryLoadFromDB` (:89-150)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedPetLookup {
    /// `SPELL_CAST_OK` — a usable stored pet, whose row this is.
    Ok(SavedPet),
    /// `SPELL_FAILED_NO_PET` — no row, no template, a temporary summon asked for as `current`, or an
    /// untameable saved beast.
    NoPet,
    /// `SPELL_FAILED_TARGETS_DEAD` — the row is there but its `curhealth` is `0`.
    TargetsDead,
    /// `SPELL_FAILED_BAD_TARGETS` — the row is of the wrong `PetType` for a caller that demanded one.
    BadTargets,
    /// This owner's `character_pet` rows have not been mirrored onto this map yet — a state upstream
    /// cannot be in, since it queries the database on the spot. It lasts one DB round-trip after the
    /// player enters a map (see [`SavedPets`]), and every caller answers it the way the port behaved
    /// before the mirror existed: no refusal.
    Unknown,
}

/// Every owner's *saved* `character_pet` rows, as [`SavedPet`] summaries, so the questions
/// `Pet::TryLoadFromDB` answers with a synchronous `SELECT` can be answered on the map thread.
///
/// # Why a cache exists at all
///
/// `Spell::CheckCast` calls `Pet::TryLoadFromDB` twice — once in the `SPELL_EFFECT_SUMMON_PET` arm
/// (a hunter's Call Pet) and once behind `SPELL_ATTR_EX2_NO_ACTIVE_PETS` (Tame Beast). MaNGOS runs
/// that `SELECT` inline because its character database calls are blocking. This port's
/// [`begin_cast`](crate::world::cast_state::begin_cast) runs on the map task with no `.await` — a
/// Postgres round-trip there would stall every entity on the map — so the four columns that query
/// reads are mirrored in memory instead, seeded when a player enters a map and kept in step with
/// every `character_pet` write the map performs.
///
/// # Staying in step
///
/// The three writers each have a counterpart here, applying the same statement to the mirror at the
/// moment the write is submitted (not when it lands, so the very next cast on the same tick already
/// sees it): [`save_pet`] → [`SavedPets::apply_save`] (which replays [`slot_eviction`] exactly),
/// [`move_pet_to_slot`] → [`SavedPets::apply_move_to_slot`], and [`delete_pet`] →
/// [`SavedPets::apply_delete`].
///
/// Keyed by the owner's **low guid**, the same `u32` [`PetRow::owner`] carries; only players own
/// persistent pets, so the key space is the character-guid space.
#[derive(Debug, Default)]
pub struct SavedPets {
    /// An owner's rows, ordered by `pet_number`. Absent = never loaded for this owner on this map.
    by_owner: HashMap<u32, Vec<SavedPet>>,
}

impl SavedPets {
    /// Installs `owner`'s rows, replacing whatever was there. Called once with the result of
    /// [`load_saved_pets`] when the player enters a map.
    pub fn seed(&mut self, owner: u32, mut rows: Vec<SavedPet>) {
        rows.sort_unstable_by_key(|row| row.pet_number);
        self.by_owner.insert(owner, rows);
    }

    /// Drops `owner`'s rows — the player has left this map, and the next entry re-seeds them.
    pub fn forget(&mut self, owner: u32) {
        self.by_owner.remove(&owner);
    }

    /// `owner`'s rows, or `None` when they were never loaded on this map.
    #[must_use]
    pub fn rows(&self, owner: u32) -> Option<&[SavedPet]> {
        self.by_owner.get(&owner).map(Vec::as_slice)
    }

    /// Mirrors [`save_pet`]: the by-number `DELETE`, then [`slot_eviction`]'s slot-vacating `UPDATE`
    /// and hunter purge, then the `INSERT` — in upstream's order, over the same rows.
    ///
    /// `template_exists` / `tameable` come from the live pet being saved, which is the only place
    /// this port holds a creature template synchronously.
    pub fn apply_save(&mut self, row: &PetRow, template_exists: bool, tameable: bool) {
        let Some(rows) = self.by_owner.get_mut(&row.owner) else {
            return;
        };
        rows.retain(|saved| saved.pet_number != row.pet_number);
        let eviction = slot_eviction(row.pet_type, row.slot);
        if let Some(vacate) = eviction.vacate {
            for saved in rows.iter_mut() {
                if saved.slot == vacate {
                    saved.slot = slot::NOT_IN_SLOT;
                }
            }
        }
        if eviction.purge_hunter_rows {
            rows.retain(|saved| saved.slot != slot::CURRENT && saved.slot <= slot::LAST_STABLE);
        }
        rows.push(SavedPet {
            pet_number: row.pet_number,
            entry: row.entry,
            cur_health: row.cur_health,
            created_by_spell: row.created_by_spell,
            pet_type: row.pet_type,
            slot: row.slot,
            template_exists,
            tameable,
        });
        rows.sort_unstable_by_key(|saved| saved.pet_number);
    }

    /// Mirrors [`move_pet_to_slot`]'s `UPDATE character_pet SET slot`.
    pub fn apply_move_to_slot(&mut self, owner: u32, pet_number: u32, new_slot: i16) {
        let Some(rows) = self.by_owner.get_mut(&owner) else {
            return;
        };
        for saved in rows.iter_mut() {
            if saved.pet_number == pet_number {
                saved.slot = new_slot;
            }
        }
    }

    /// Mirrors [`move_slot_rows`]' `UPDATE character_pet SET slot = ? WHERE owner = ? AND slot = ?`.
    pub fn apply_move_slot_rows(&mut self, owner: u32, from_slot: i16, to_slot: i16) {
        let Some(rows) = self.by_owner.get_mut(&owner) else {
            return;
        };
        for saved in rows.iter_mut() {
            if saved.slot == from_slot {
                saved.slot = to_slot;
            }
        }
    }

    /// Mirrors [`delete_pet`]'s `DELETE FROM character_pet WHERE pet_number = ?`.
    pub fn apply_delete(&mut self, owner: u32, pet_number: u32) {
        if let Some(rows) = self.by_owner.get_mut(&owner) {
            rows.retain(|saved| saved.pet_number != pet_number);
        }
    }

    /// `Pet::TryLoadFromDB`'s four `WHERE` shapes, in its own `if`/`else if` order: a known pet
    /// number (any slot), else the current pet (slot 0), else a known entry among the current and
    /// unstabled rows, else any current-or-unstabled row.
    ///
    /// Upstream takes the first row `MySQL` hands back and its queries carry no `ORDER BY`, so which
    /// row a multi-row match yields is unspecified. This port answers with the lowest `pet_number`,
    /// which is the insertion order a heap scan of untouched rows produces anyway. It only ever
    /// matters for the last shape and only for a warlock, whose dismissed minions all sit at
    /// `PET_SAVE_NOT_IN_SLOT`; neither `CheckCast` call site reaches that shape for a warlock.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::TryLoadFromDB` (:92-108)
    #[must_use]
    pub fn find(
        &self,
        owner: u32,
        pet_entry: u32,
        pet_number: u32,
        current: bool,
    ) -> Option<&SavedPet> {
        let rows = self.by_owner.get(&owner)?;
        let unstabled = |row: &SavedPet| row.slot == slot::CURRENT || row.slot > slot::LAST_STABLE;
        if pet_number != 0 {
            rows.iter().find(|row| row.pet_number == pet_number)
        } else if current {
            rows.iter().find(|row| row.slot == slot::CURRENT)
        } else if pet_entry != 0 {
            rows.iter()
                .find(|row| row.entry == pet_entry && unstabled(row))
        } else {
            rows.iter().find(|row| unstabled(row))
        }
    }
}

/// `Pet::TryLoadFromDB`, whole, over the [`SavedPets`] mirror instead of a live `SELECT`.
///
/// `summon_spell_has_duration` answers `GetSpellDuration(spellInfo) > 0` for the row's
/// `CreatedBySpell` — the mage's water elemental and friends, which may never be resummoned as an
/// owner's *current* pet. `mandatory_pet_type` is upstream's `MAX_PET_TYPE` default expressed as
/// `None`.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::TryLoadFromDB` (:89-150)
#[must_use]
pub fn try_load_from_db(
    saved: &SavedPets,
    owner: u32,
    pet_entry: u32,
    pet_number: u32,
    current: bool,
    mandatory_pet_type: Option<PetType>,
    summon_spell_has_duration: &dyn Fn(u32) -> bool,
) -> SavedPetLookup {
    if saved.rows(owner).is_none() {
        return SavedPetLookup::Unknown;
    }
    // `if (!queryResult) return SPELL_FAILED_NO_PET;`
    let Some(row) = saved.find(owner, pet_entry, pet_number, current) else {
        return SavedPetLookup::NoPet;
    };
    // `if (!petentry) return SPELL_FAILED_NO_PET;` — the row's own entry column, not the argument.
    if row.entry == 0 {
        return SavedPetLookup::NoPet;
    }
    // `CreatureInfo const* creatureInfo = ObjectMgr::GetCreatureTemplate(petentry); if (!creatureInfo)`
    if !row.template_exists {
        tracing::error!(
            entry = row.entry,
            owner,
            "pet entry does not exist but used at pet load"
        );
        return SavedPetLookup::NoPet;
    }
    // `if (current && isTemporarySummoned) return SPELL_FAILED_NO_PET;`
    if current && summon_spell_has_duration(row.created_by_spell) {
        return SavedPetLookup::NoPet;
    }
    // `if (petType == HUNTER_PET && !creatureInfo->isTameable()) return SPELL_FAILED_NO_PET;`
    if matches!(row.pet_type, PetType::Hunter) && !row.tameable {
        return SavedPetLookup::NoPet;
    }
    // `if (!savedHealth) return SPELL_FAILED_TARGETS_DEAD;`
    if row.cur_health == 0 {
        return SavedPetLookup::TargetsDead;
    }
    // `if (mandatoryPetType != MAX_PET_TYPE && petType != mandatoryPetType) return
    //  SPELL_FAILED_BAD_TARGETS;`
    if mandatory_pet_type.is_some_and(|wanted| wanted != row.pet_type) {
        return SavedPetLookup::BadTargets;
    }
    SavedPetLookup::Ok(*row)
}

/// Every `character_pet` row of `owner`, summarised for [`SavedPets`]. The `creature_template` join
/// supplies the two facts upstream reads from its in-memory template store: whether the entry exists
/// and whether it is tameable.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::TryLoadFromDB`'s `SELECT` +
/// classic/src/game/Entities/Creature.h `CreatureInfo::isTameable`
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_saved_pets(pool: &PgPool, owner: u32) -> Result<Vec<SavedPet>, LoadError> {
    // Runtime query, not the checked macro: `.sqlx` is frozen. Every column is decoded here, so the
    // guard test `the_saved_pet_summary_columns_decodes_against_the_live_schema` runs it for real.
    /// One joined row: `(pet_number, entry, cur_health, created_by_spell, pet_type, slot)` from
    /// `character_pet`, then `(creaturetype, family, creaturetypeflags)` from the outer-joined
    /// `creature_template` — `None` in all three when the entry has no template row.
    type SummaryRow = (
        i32,
        i32,
        i32,
        i32,
        i16,
        i16,
        Option<i16>,
        Option<i16>,
        Option<i64>,
    );
    let rows: Vec<SummaryRow> = sqlx::query_as(
        // Vanilla-only on purpose: a pet is tamed or summoned from vanilla content, and the plugin
        // installer has no API that could put a template behind a `character_pet` row.
        // ast-grep-ignore: creature-template-reads-the-union-view
        "SELECT p.pet_number, p.entry, p.cur_health, p.created_by_spell, p.pet_type, p.slot, \
                    t.creaturetype, t.family, t.creaturetypeflags \
             FROM vanilla.character_pet p \
             LEFT JOIN vanilla.creature_template t ON t.entry = p.entry \
             WHERE p.owner_guid = $1 \
             ORDER BY p.pet_number",
    )
    .bind(i64::from(owner))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                pet_number,
                entry,
                cur_health,
                created_by_spell,
                pet_type,
                slot,
                ty,
                family,
                flags,
            )| {
                SavedPet {
                    pet_number: u32::try_from(pet_number).unwrap_or(0),
                    entry: u32::try_from(entry).unwrap_or(0),
                    cur_health: u32::try_from(cur_health).unwrap_or(0),
                    created_by_spell: u32::try_from(created_by_spell).unwrap_or(0),
                    pet_type: PetType::from_i16(pet_type),
                    slot,
                    template_exists: ty.is_some(),
                    tameable: is_tameable(
                        ty.and_then(|t| u8::try_from(t).ok()).unwrap_or(0),
                        family.and_then(|f| u32::try_from(f).ok()).unwrap_or(0),
                        flags.and_then(|f| u32::try_from(f).ok()).unwrap_or(0),
                    ),
                }
            },
        )
        .collect())
}

/// `COMMAND_STAY` — hold position, attack only on command. upstream: `CommandStates`.
pub const COMMAND_STAY: u8 = 0;
/// `COMMAND_FOLLOW` — heel to the owner. upstream: `CommandStates`.
pub const COMMAND_FOLLOW: u8 = 1;
/// `REACT_PASSIVE` — never engage unbidden. upstream: `ReactStates`.
pub const REACT_PASSIVE: u8 = 0;
/// `REACT_DEFENSIVE` — answer attacks on the owner or self. upstream: `ReactStates`.
pub const REACT_DEFENSIVE: u8 = 1;
/// `REACT_AGGRESSIVE` — engage any hostile on sight. upstream: `ReactStates`.
pub const REACT_AGGRESSIVE: u8 = 2;

/// What a [`HunterPet::modify_loyalty`] adjustment did to the pet. The caller applies the
/// side effects a level change implies (recomputing the XP requirement, refreshing the client, or —
/// for [`Self::Rebels`] — rolling the abandon/aggressive/passive outcome).
/// upstream: the branches of `Pet::ModifyLoyalty`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoyaltyChange {
    /// Points moved within the current level; nothing structural changed.
    Unchanged,
    /// The pet gained a loyalty level.
    LeveledUp,
    /// The pet lost a loyalty level.
    LeveledDown,
    /// Loyalty fell below zero at `REBELLIOUS`: the beast rebels (abandon / turn aggressive / stay
    /// passive — the caller rolls which). upstream: the `urand(0, 2)` switch.
    Rebels,
}

/// A tamed hunter beast: the only pet with loyalty, happiness, and training. upstream: the
/// `HUNTER_PET` branch of `Pet` + the loyalty/happiness members.
#[derive(Debug, Clone)]
pub struct HunterPet {
    /// Globally-unique pet id (persists the pet across sessions / the stable).
    pub pet_number: u32,
    /// The pet's (renameable) name.
    pub name: String,
    /// Pet level.
    pub level: u8,
    /// XP toward the next level.
    pub experience: u32,
    /// Loyalty level (`REBELLIOUS`..`BEST_FRIEND`).
    pub loyalty_level: u8,
    /// Loyalty points within the current level (may be negative as it drifts down).
    pub loyalty_points: i32,
    /// Owner XP still required before the next loyalty level can be reached.
    pub xp_for_next_loyalty: u32,
    /// Available (negative = owed) training points.
    pub training_points: i32,
    /// Happiness power (`0..=`[`MAX_HAPPINESS`]); decays over time and scales melee damage ±25%.
    pub happiness: u32,
    /// The tame/summon spell that created the pet.
    pub created_by_spell: u32,
    /// Whether the owner has renamed the pet (suppresses the rename prompt).
    pub renamed: bool,
    /// Current focus power (`0..=`[`POWER_FOCUS_DEFAULT`]): spent on the pet's focus abilities and
    /// regenerated over time (scaled by `Rate.Focus`). Full on a fresh tame; persisted in the row's
    /// `curmana`, so a recalled or reloaded pet comes back with what it had.
    /// upstream: the pet's `POWER_FOCUS`.
    pub focus: u32,
}

/// A hunter pet's maximum focus. upstream: `POWER_FOCUS_DEFAULT`.
pub const POWER_FOCUS_DEFAULT: u32 = 100;

/// Focus regenerated per regen beat, before the `Rate.Focus` scale. upstream:
/// classic/src/game/Entities/Creature.cpp `Creature::RegeneratePower` (`addValue = 24 ×
/// Rate.Focus` for `POWER_FOCUS`, with no `timerMultiplier`).
pub const FOCUS_REGEN_PER_BEAT: u32 = 24;

/// How often a pet's focus regenerates: `Pet` overrides the creature's 5 s
/// `REGEN_TIME_FULL_UNIT` beat with its own 4000 ms one.
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::RegenerateAll` (:701-708)
pub const FOCUS_REGEN_MS: u32 = 4_000;

/// Tops up `current` focus by `regen`, capped at [`POWER_FOCUS_DEFAULT`]. upstream:
/// `Unit::ModifyPower(POWER_FOCUS, …)` clamped to the max.
#[must_use]
pub fn regen_focus(current: u32, regen: u32) -> u32 {
    current.saturating_add(regen).min(POWER_FOCUS_DEFAULT)
}

impl HunterPet {
    /// Applies a loyalty change (`addvalue` points), handling level up/down and the training-point
    /// adjustment each implies, and returns what happened. A level up is gated on the owner having
    /// earned enough XP since the last one ([`xp_for_next_loyalty`](Self::xp_for_next_loyalty) at 0);
    /// a drop below zero at the lowest level makes the beast rebel. `pet_level` is the pet's level
    /// (training points shift by it on a level change). `loyalty_rate` is `Rate.Loyalty`, applied to a
    /// *gain* only (losses are never scaled). upstream: `Pet::ModifyLoyalty`.
    pub fn modify_loyalty(
        &mut self,
        addvalue: i32,
        pet_level: u8,
        loyalty_rate: f32,
    ) -> LoyaltyChange {
        // Only a positive gain is scaled, and the `int32` cast truncates it.
        // upstream: classic/src/game/Entities/Pet.cpp `Pet::ModifyLoyalty` (:770-771 —
        // `if (addvalue > 0) addvalue = int32((float)addvalue * Rate.Loyalty);`)
        let addvalue = if addvalue > 0 {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_precision_loss,
                reason = "upstream's `int32(float)` truncation of a small scaled loyalty delta"
            )]
            let scaled = (addvalue as f32 * loyalty_rate) as i32;
            scaled
        } else {
            addvalue
        };
        let max = max_loyalty_points(self.loyalty_level);
        // At max loyalty, don't overflow past the cap.
        if self.loyalty_level >= LOYALTY_MAX
            && addvalue.saturating_add(self.loyalty_points) > i64_to_i32(i64::from(max))
        {
            return LoyaltyChange::Unchanged;
        }
        self.loyalty_points += addvalue;
        if self.loyalty_points < 0 {
            if self.loyalty_level > LOYALTY_MIN {
                self.loyalty_level -= 1;
                self.loyalty_points =
                    i64_to_i32(i64::from(start_loyalty_points(self.loyalty_level)));
                self.training_points -= i32::from(pet_level);
                LoyaltyChange::LeveledDown
            } else {
                LoyaltyChange::Rebels
            }
        } else if self.loyalty_points > i64_to_i32(i64::from(max)) && self.xp_for_next_loyalty == 0
        {
            self.loyalty_level += 1;
            self.loyalty_points = i64_to_i32(i64::from(start_loyalty_points(self.loyalty_level)));
            self.training_points += i32::from(pet_level);
            LoyaltyChange::LeveledUp
        } else {
            LoyaltyChange::Unchanged
        }
    }

    /// Spends owner kill XP toward the next loyalty level (it unlocks at zero). upstream:
    /// `Pet::UpdateRequireXpForNextLoyaltyLevel`.
    pub fn spend_owner_xp(&mut self, xp: u32) {
        self.xp_for_next_loyalty = self.xp_for_next_loyalty.saturating_sub(xp);
    }
}

/// Clamps an `i64` into `i32` range (the loyalty tables fit comfortably; this only guards arithmetic).
fn i64_to_i32(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// A warlock minion (or other resummonable summon): persistent, but with no loyalty or happiness.
/// upstream: the `SUMMON_PET` branch of `Pet`.
#[derive(Debug, Clone)]
pub struct SummonPet {
    /// Globally-unique pet id.
    pub pet_number: u32,
    /// The minion's name (e.g. the generated demon name).
    pub name: String,
    /// Pet level (tracks the owner).
    pub level: u8,
    /// The summon spell that created the minion.
    pub created_by_spell: u32,
}

/// A unit under a charm/possess aura: control is *borrowed* from its real allegiance and handed back
/// when the aura ends. Never persisted. upstream: the temporary `CharmInfo` + faction swap.
#[derive(Debug, Clone, Copy)]
pub struct Charmed {
    /// The charmed unit's faction template before the charm (restored on uncharm).
    pub original_faction: u32,
    /// Possess (`MOD_POSSESS`) hands the master's client direct control; plain charm
    /// (`MOD_CHARM`) drives the unit as a pet under the master's commands.
    pub possess: bool,
    /// Whether the charm is ADVERTISED in the master's `UNIT_FIELD_CHARM` (every charm and possess
    /// but an `AoE` charm): an advertised charm put the master's pet away, and its end brings the pet
    /// back. upstream: `Unit::TakeCharmOf`'s `advertised` / `Unit::Uncharm`'s `HasCharm(guid)`.
    pub advertised: bool,
    /// Where the charm began: the charmed creature's combat start position if it was fighting,
    /// else where it stood. The freed creature fights on from here (its evade returns here).
    /// `None` only for a record with no unit in the world behind it.
    /// upstream: classic/src/game/Entities/Unit.h `CharmInfo::m_charmStartPosition`, set by
    /// `Unit::TakeCharmOf` (:11451) / `Unit::TakePossessOf` (:11315)
    pub start_position: Option<crate::entities::Position>,
}

/// What a charm found on the unit and gives back when it ends.
/// upstream: classic/src/game/Entities/Unit.h `CharmInfo::m_unitFieldFlags` / `m_walk`, filled by
/// `CharmInfo::SetCharmState`
#[derive(Debug, Clone, Copy)]
pub struct CharmSavedState {
    /// The unit's `UNIT_FIELD_FLAGS` before the charm touched them.
    pub unit_flags: u32,
    /// The creature's default gait before the charm: walking, or running.
    pub walk: bool,
}

/// What a [`Controlled`] unit *is* — the kind-specific state. Holding it in one enum keeps a hunter
/// pet's loyalty, a charm's borrowed faction, and so on each confined to the variant they belong to,
/// so no "valid only when this is a hunter pet" field can leak onto a charmed unit.
/// upstream: the `Pet` subclass behaviour vs the bare `CharmInfo` on a charmed unit.
#[derive(Debug, Clone)]
pub enum Aspect {
    /// A tamed hunter beast.
    HunterPet(HunterPet),
    /// A warlock-style resummonable minion.
    SummonPet(SummonPet),
    /// A charmed/possessed unit (no persistent pet identity).
    Charmed(Charmed),
}

impl Aspect {
    /// Whether this aspect is a real pet (persists, occupies the owner's pet slot) rather than a
    /// borrowed charm.
    #[must_use]
    pub fn is_pet(&self) -> bool {
        matches!(self, Self::HunterPet(_) | Self::SummonPet(_))
    }

    /// The number `UNIT_FIELD_PETNUMBER` carries for this unit: the pet's own number, or `0` for a
    /// charm, which has no pet identity.
    /// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::GetPetNumber`
    #[must_use]
    pub fn pet_number(&self) -> u32 {
        match self {
            Self::HunterPet(pet) => pet.pet_number,
            Self::SummonPet(pet) => pet.pet_number,
            Self::Charmed(_) => 0,
        }
    }

    /// The pet's happiness, if it is a hunter beast (the only kind that has any).
    #[must_use]
    pub fn happiness(&self) -> Option<u32> {
        match self {
            Self::HunterPet(pet) => Some(pet.happiness),
            Self::SummonPet(_) | Self::Charmed(_) => None,
        }
    }

    /// The `UNIT_TRAINING_POINTS` word this pet shows its owner's client — see
    /// [`disp_training_points`]. Every aspect but a tamed beast reports `0`.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::GetDispTP`
    #[must_use]
    pub const fn disp_training_points(&self) -> i32 {
        match self {
            Self::HunterPet(pet) => disp_training_points(PetType::Hunter, pet.training_points),
            Self::SummonPet(_) | Self::Charmed(_) => 0,
        }
    }

    /// Rebuilds the aspect of a restored pet from its persisted row. A guardian/mini row (which the
    /// port never persists) degrades to a summon. upstream: `Pet::LoadPetFromDB`.
    #[must_use]
    pub fn from_row(row: &PetRow) -> Self {
        let level = u8::try_from(row.level).unwrap_or(1);
        match row.pet_type {
            PetType::Hunter => Self::HunterPet(HunterPet {
                pet_number: row.pet_number,
                name: row.name.clone(),
                level,
                experience: row.experience,
                loyalty_level: row.loyalty_level,
                loyalty_points: row.loyalty_points,
                xp_for_next_loyalty: row.xp_for_next_loyalty,
                training_points: row.training_points,
                happiness: row.cur_happiness,
                created_by_spell: row.created_by_spell,
                renamed: row.renamed,
                // The saved focus, clamped to the pool ("failsafe check"). upstream:
                // classic/src/game/Entities/Pet.cpp `Pet::LoadPetFromDB` (:351-366)
                focus: row.cur_mana.min(POWER_FOCUS_DEFAULT),
            }),
            PetType::Summon | PetType::Guardian | PetType::Mini => Self::SummonPet(SummonPet {
                pet_number: row.pet_number,
                name: row.name.clone(),
                level,
                created_by_spell: row.created_by_spell,
            }),
        }
    }
}

/// The live control record for any unit a player or creature commands — a hunter pet, a warlock
/// minion, or a charmed/possessed unit. This is the engine's [`CharmInfo`] analog: the command and
/// reaction stance, the autocast/pulse beat, and the heel timer are common to every controlled unit,
/// while [`Aspect`] carries what is specific to the kind. upstream: `CharmInfo` (+ `Pet` for the
/// pet aspects). Keyed in the [`Registry`] by the *controlled* unit, since a unit has at most one
/// controller (one charmer can, however, control several units — e.g. an `AoE` charm).
#[derive(Debug, Clone)]
pub struct Controlled {
    /// The commanding unit (the pet's owner, or the charmer).
    pub owner: ObjectGuid,
    /// Command stance ([`COMMAND_STAY`] / [`COMMAND_FOLLOW`]; attack rides the combat state).
    pub command: u8,
    /// Reaction stance ([`REACT_PASSIVE`] / [`REACT_DEFENSIVE`] / [`REACT_AGGRESSIVE`]).
    pub react: u8,
    /// The pet's spell book, in action-bar order: a fresh pet's `petcreateinfo_spell` set, a
    /// restored pet's saved `pet_spell` rows, plus whatever it trains. Never its family passives.
    pub spells: Vec<u32>,
    /// The subset of [`spells`](Self::spells) whose autocast is on (toggled by the player); the pet
    /// AI picks one eligible entry per beat to fire. upstream: `CharmInfo`'s autocast flags.
    pub autocast: Vec<u32>,
    /// A pet's teach map: casting one of these spells may teach its owner the paired spell.
    /// upstream: `Pet::m_teachspells` (built from `SPELL_EFFECT_LEARN_SPELL` create spells).
    pub teach: Vec<(u32, u32)>,
    /// A charmed *player*'s post-volley silence: `PlayerAI::ExecuteSpells` falls silent for 6–12 s
    /// after a landed volley. Idle for a creature pet, whose autocast is paced by its cast bar and
    /// GCD rather than by a beat timer. upstream: `PlayerAI::m_spellsDisabled`.
    pub spells_disabled_until: Instant,
    /// Next heel re-path.
    pub next_follow_at: Instant,
    /// Next happiness-decay beat (hunter pets).
    pub next_happiness_at: Instant,
    /// Next loyalty re-evaluation beat (hunter pets).
    pub next_loyalty_at: Instant,
    /// Next focus-regeneration beat (hunter pets). upstream: the creature `m_regenTimer`.
    pub next_focus_at: Instant,
    /// When the owner last ordered this pet onto a *new* target. It is the cutoff the "don't break
    /// crowd control" guard filters by: only CC applied at or after the order stops the pet, so an
    /// owner who deliberately sends the pet onto an already-sapped mob is obeyed, while a sap landed
    /// afterwards holds the pet off. `None` = never commanded, which is upstream's `0` (no cutoff —
    /// every breakable CC counts).
    ///
    /// upstream: `CharmInfo::m_petLastAttackCommandTime`
    /// (`SetPetLastAttackCommandTime`/`GetPetLastAttackCommandTime`, Unit.h:885-886)
    pub last_attack_command_at: Option<Instant>,
    /// Where a `COMMAND_STAY` pet holds position, and the way it faced there — reset by the STAY
    /// command and established by the pet AI's next idle beat where the pet then stands; the pet's
    /// stay generator runs it back here after it stops fighting, instead of lingering wherever
    /// combat ended. `None` while following, and between the order and that beat.
    /// upstream: `CharmInfo`'s stay position (`m_stayPosX/Y/Z/O`, `m_stayPosSet`) +
    /// `CharmInfo::UpdateStayPosition` + `PetAI`'s `MoveStay`.
    pub stay_pos: Option<(f32, f32, f32, f32)>,
    /// The [`mode`] word last pushed to the owner's client — the stance the pet bar shows, plus the
    /// [`mode::DISABLE_ACTIONS`] bit that greys the whole bar out while the owner rides. Starts at
    /// [`mode::DEFAULT`], which is what the client assumes at summon, so nothing is sent for a fresh
    /// pet. upstream: classic/src/game/Entities/Pet.h `Pet::m_petModeFlags` (:318)
    pub mode_flags: u32,
    /// The unix second stamped into `UNIT_FIELD_PET_NAME_TIMESTAMP` when this pet arrived, bumped
    /// again on a rename. The 1.12 client caches pet names in `WDB/petname.wdb` keyed by pet
    /// *number*, and re-queries only when the field it sees is newer than what it cached — so this
    /// is the whole invalidation mechanism behind `SMSG_PET_NAME_QUERY_RESPONSE`. `0` for a charm,
    /// which has no pet identity.
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::LoadPetFromDB` (:303) +
    /// classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetRename` (:623)
    pub name_timestamp: u32,
    /// What this controlled unit is.
    pub aspect: Aspect,
}

impl Controlled {
    /// Whether this is a real pet (vs a borrowed charm).
    #[must_use]
    pub fn is_pet(&self) -> bool {
        self.aspect.is_pet()
    }

    /// Whether this is a charmed/possessed unit.
    #[must_use]
    pub fn is_charmed(&self) -> bool {
        matches!(self.aspect, Aspect::Charmed(_))
    }

    /// Whether this pet's action bar is greyed out — every pet-bar command and every scrap of its
    /// own AI is refused while the bit is set. upstream: classic/src/game/Entities/Pet.h
    /// `Pet::HasActionsDisabled` (:168)
    #[must_use]
    pub const fn has_actions_disabled(&self) -> bool {
        self.mode_flags & mode::DISABLE_ACTIONS != 0
    }

    /// Whether this is a *plain* charm (not possess) — one the server AI drives, rather than the
    /// possessor's client.
    #[must_use]
    pub fn is_driven_charm(&self) -> bool {
        matches!(self.aspect, Aspect::Charmed(charm) if !charm.possess)
    }

    /// The spell that summoned/created this minion (`688` = imp, …); `0` for a charm, which has no
    /// pet identity. upstream: `UNIT_CREATED_BY_SPELL`.
    #[must_use]
    pub fn created_by_spell(&self) -> u32 {
        match &self.aspect {
            Aspect::HunterPet(hp) => hp.created_by_spell,
            Aspect::SummonPet(sp) => sp.created_by_spell,
            Aspect::Charmed(_) => 0,
        }
    }

    /// The pet's happiness, if it is a hunter beast.
    #[must_use]
    pub fn happiness(&self) -> Option<u32> {
        self.aspect.happiness()
    }

    /// Whether the pet knows `spell` (and may be commanded to cast it).
    #[must_use]
    pub fn knows(&self, spell: u32) -> bool {
        self.spells.contains(&spell)
    }

    /// Builds the persistent row for this controlled unit, given the live entity fields the record
    /// itself does not hold (`entry`, `model_id`, current health/power). Returns `None` for a charm —
    /// charms never persist. `autocastable` answers `IsAutocastable` for each known spell, which
    /// picks its saved state. upstream: `Pet::SavePetToDB`.
    #[must_use]
    #[expect(
        clippy::too_many_arguments,
        reason = "the live entity fields the record does not hold, one per argument"
    )]
    pub fn to_row(
        &self,
        entry: u32,
        model_id: u32,
        cur_health: u32,
        cur_mana: u32,
        slot: i16,
        save_time: i64,
        autocastable: impl Fn(u32) -> bool,
    ) -> Option<PetRow> {
        let mut row = PetRow {
            pet_number: 0,
            owner: self.owner.counter(),
            entry,
            model_id,
            created_by_spell: 0,
            pet_type: PetType::Summon,
            level: 1,
            experience: 0,
            react_state: self.react,
            command_state: self.command,
            loyalty_points: 0,
            loyalty_level: LOYALTY_MIN,
            xp_for_next_loyalty: 0,
            training_points: 0,
            name: String::new(),
            renamed: false,
            slot,
            cur_health,
            cur_mana,
            cur_happiness: 0,
            save_time,
            reset_talents_cost: 0,
            reset_talents_time: 0,
            action_bar: String::new(),
            teach_spells: String::new(),
            // Each spell's `active`: a spell that cannot autocast is `ACT_PASSIVE` (what
            // `addSpell`'s `ACT_DECIDE` made it), else on or off as `ToggleAutocast` left it.
            // upstream: classic/src/game/Entities/Pet.cpp `Pet::_SaveSpells` (:1581-1588) over
            // `Pet::addSpell` (:1828-1834) / `Pet::ToggleAutocast` (:2061-2104)
            spells: self
                .spells
                .iter()
                .map(|&spell| PetSpell {
                    spell,
                    active: if !autocastable(spell) {
                        act::PASSIVE
                    } else if self.autocast.contains(&spell) {
                        act::ENABLED
                    } else {
                        act::DISABLED
                    },
                })
                .collect(),
        };
        match &self.aspect {
            Aspect::HunterPet(pet) => {
                row.pet_type = PetType::Hunter;
                row.pet_number = pet.pet_number;
                row.created_by_spell = pet.created_by_spell;
                row.level = u32::from(pet.level);
                row.experience = pet.experience;
                row.loyalty_points = pet.loyalty_points;
                row.loyalty_level = pet.loyalty_level;
                row.xp_for_next_loyalty = pet.xp_for_next_loyalty;
                row.training_points = pet.training_points;
                row.name.clone_from(&pet.name);
                row.renamed = pet.renamed;
                row.cur_happiness = pet.happiness;
                // The pet's power is focus, which the aspect carries; the creature's mana is not it.
                // upstream: classic/src/game/Entities/Pet.cpp `Pet::SavePetToDB`
                // (`GetPower(GetPowerType())`, :425)
                row.cur_mana = pet.focus;
            }
            Aspect::SummonPet(pet) => {
                row.pet_type = PetType::Summon;
                row.pet_number = pet.pet_number;
                row.created_by_spell = pet.created_by_spell;
                row.level = u32::from(pet.level);
                row.name.clone_from(&pet.name);
            }
            Aspect::Charmed(_) => return None,
        }
        Some(row)
    }

    /// Drops a hunter pet's happiness by `loss` (saturating), returning the new value; a no-op
    /// returning `None` for any other kind. upstream: `Pet::ModifyPower(POWER_HAPPINESS, -loss)`.
    pub fn lose_happiness(&mut self, loss: u32) -> Option<u32> {
        match &mut self.aspect {
            Aspect::HunterPet(pet) => {
                pet.happiness = pet.happiness.saturating_sub(loss);
                Some(pet.happiness)
            }
            Aspect::SummonPet(_) | Aspect::Charmed(_) => None,
        }
    }
}

/// Every unit currently controlled by a player or creature on this map — pets and charmed units
/// alike — keyed by the controlled unit's guid. Replaces the former loose `pets` / `pet_owner` /
/// `tamed_entry` / `charmed` maps with one structure that keeps the controlled→owner and
/// owner→active-pet directions consistent. upstream: the per-`Unit` `m_charmInfo` + the owner's
/// `m_petGuid`.
#[derive(Debug, Default)]
pub struct Registry {
    /// The control record of each controlled unit, keyed by that unit's guid.
    by_unit: HashMap<ObjectGuid, Controlled>,
    /// An owner's current *active pet* unit (its summoned pet, not any charmed units it holds).
    /// upstream: `Player::m_petGuid`.
    active_pet: HashMap<ObjectGuid, ObjectGuid>,
    /// The pet record of an owner's own pet while that owner possesses it (Eyes of the Beast): the
    /// pet's charm record stands in `by_unit` for the possess, and this one is put back when it
    /// ends. upstream keeps the `Pet` object (and its own `CharmInfo`, which `Uncharm`'s `IsPet()`
    /// arm restores) through the possess.
    possessed_pets: HashMap<ObjectGuid, Controlled>,
    /// What each charm found on its unit, for the uncharm to give back. Beside the charm's record
    /// and not in [`Charmed`], which is built by every fixture that stands a charm up by hand.
    /// upstream: classic/src/game/Entities/Unit.h `CharmInfo::m_unitFieldFlags` / `m_walk`
    charm_saved_states: HashMap<ObjectGuid, CharmSavedState>,
    /// The spell each controlled unit was ordered to open with while out of its range: the pet
    /// chases its victim and casts it once the victim is inside the band. Absent is upstream's
    /// cleared opener (`m_opener == 0`).
    /// upstream: classic/src/game/Entities/Unit.h `CharmInfo::m_opener` / `m_openerMinRange` /
    /// `m_openerMaxRange` (:926-935)
    spell_openers: HashMap<ObjectGuid, SpellOpener>,
    /// The controlled units heading back to their master: a retreating unit picks no fight — it
    /// neither answers an attacker nor charges a hostile on sight — until it is back within
    /// `2 × PET_FOLLOW_DIST` of its owner. Absent is upstream's `m_retreating == false`.
    /// upstream: classic/src/game/Entities/Unit.h `CharmInfo::m_retreating` (:914-915, :962)
    retreating: HashSet<ObjectGuid>,
    /// The retreat flag of an owner's own pet while that owner possesses it: the possess runs on a
    /// fresh `CharmInfo` and the pet's own comes back, flag and all, when it ends.
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::InitCharmInfo` / `Pet::DeleteCharmInfo`
    /// (`m_originalCharminfo`, :2041-2059)
    possessed_pets_retreating: HashSet<ObjectGuid>,
    /// Each controlled unit's action bar, once something has set it: its layout loaded from the
    /// saved row, the owner's button moves, a possess bar. A unit with none shows the layout its
    /// spell book gives (`MapState::pet_action_bar`).
    /// upstream: classic/src/game/Entities/Unit.h `CharmInfo::PetActionBar` (:952)
    action_bars: HashMap<ObjectGuid, PetActionBar>,
    /// The action bar of an owner's own pet while that owner possesses it, kept with the rest of
    /// the pet's own `CharmInfo` until the possess ends.
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::InitCharmInfo` / `Pet::DeleteCharmInfo`
    /// (`m_originalCharminfo`, :2041-2059)
    possessed_pets_bars: HashMap<ObjectGuid, PetActionBar>,
}

/// A pet's stored spell opener: the spell and the range band it was ordered from. The bounds are
/// whole yards — upstream keeps them in `uint32`s and assigns the `SpellRange.dbc` floats into them.
///
/// upstream: classic/src/game/Entities/Unit.h `CharmInfo::SetSpellOpener` (:930-935)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpellOpener {
    /// The spell to open with.
    pub spell: u32,
    /// `m_openerMinRange`: a victim this close clears the opener instead of taking it.
    pub min_range: u32,
    /// `m_openerMaxRange`: the victim must be within this, and in sight, for the opener to fire.
    pub max_range: u32,
}

impl Registry {
    /// Registers a controlled unit. A pet ([`Aspect::is_pet`]) also becomes its owner's active pet;
    /// a charm does not (an owner can hold a pet and several charms at once).
    pub fn insert(&mut self, unit: ObjectGuid, controlled: Controlled) {
        if controlled.is_pet() {
            self.active_pet.insert(controlled.owner, unit);
        }
        // A fresh control record is a fresh `CharmInfo`, whose opener starts cleared and which is
        // not retreating.
        self.spell_openers.remove(&unit);
        self.retreating.remove(&unit);
        self.action_bars.remove(&unit);
        self.by_unit.insert(unit, controlled);
    }

    /// Registers a controlled unit that occupies its owner's pet slot regardless of aspect — used
    /// for a player-charmed creature, which is driven like a pet (it follows and assists) even though
    /// its aspect is [`Aspect::Charmed`]. upstream: the charmed creature running `PetAI` for a player.
    pub fn insert_active_pet(&mut self, unit: ObjectGuid, controlled: Controlled) {
        self.active_pet.insert(controlled.owner, unit);
        self.spell_openers.remove(&unit);
        self.retreating.remove(&unit);
        self.action_bars.remove(&unit);
        self.by_unit.insert(unit, controlled);
    }

    /// Keeps what a charm found on `unit` until the uncharm.
    /// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::SetCharmState` (:9479-9484)
    pub fn save_charm_state(&mut self, unit: ObjectGuid, state: CharmSavedState) {
        self.charm_saved_states.insert(unit, state);
    }

    /// What a charm found on `unit`, for its end to give back.
    /// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::ResetCharmState` (:9487-9517)
    pub fn take_charm_state(&mut self, unit: ObjectGuid) -> Option<CharmSavedState> {
        self.charm_saved_states.remove(&unit)
    }

    /// Whether `unit` is heading back to its master. upstream: classic/src/game/Entities/Unit.h
    /// `CharmInfo::GetIsRetreating` (:915)
    #[must_use]
    pub fn is_retreating(&self, unit: ObjectGuid) -> bool {
        self.retreating.contains(&unit)
    }

    /// Sets or clears `unit`'s retreat flag. Ignored for a unit that is not controlled — it has no
    /// `CharmInfo` to hold one.
    /// upstream: classic/src/game/Entities/Unit.h `CharmInfo::SetIsRetreating` (:914)
    pub fn set_retreating(&mut self, unit: ObjectGuid, retreating: bool) {
        if retreating && self.by_unit.contains_key(&unit) {
            self.retreating.insert(unit);
        } else {
            self.retreating.remove(&unit);
        }
    }

    /// `unit`'s stored spell opener, if one is set.
    /// upstream: `CharmInfo::GetSpellOpener` / `GetSpellOpenerMinRange` / `GetSpellOpenerMaxRange`
    #[must_use]
    pub fn spell_opener(&self, unit: ObjectGuid) -> Option<SpellOpener> {
        self.spell_openers.get(&unit).copied()
    }

    /// Stores `unit`'s spell opener, or clears it with `None` (`SetSpellOpener()` with no
    /// arguments). Ignored for a unit that is not controlled — it has no `CharmInfo` to hold one.
    /// upstream: classic/src/game/Entities/Unit.h `CharmInfo::SetSpellOpener` (:930-935)
    pub fn set_spell_opener(&mut self, unit: ObjectGuid, opener: Option<SpellOpener>) {
        match opener {
            Some(opener) if self.by_unit.contains_key(&unit) => {
                self.spell_openers.insert(unit, opener);
            }
            _ => {
                self.spell_openers.remove(&unit);
            }
        }
    }

    /// `unit`'s stored action bar, if one has been set. upstream: `CharmInfo::PetActionBar`
    #[must_use]
    pub fn action_bar(&self, unit: ObjectGuid) -> Option<&PetActionBar> {
        self.action_bars.get(&unit)
    }

    /// Stores `unit`'s action bar. Ignored for a unit that is not controlled — it has no
    /// `CharmInfo` to hold one.
    /// upstream: classic/src/game/Entities/Unit.h `CharmInfo::SetActionBar` (:904-907)
    pub fn set_action_bar(&mut self, unit: ObjectGuid, bar: PetActionBar) {
        if self.by_unit.contains_key(&unit) {
            self.action_bars.insert(unit, bar);
        }
    }

    /// Puts `charm` in place of the pet record of `unit` — an owner's own pet it now possesses —
    /// keeping the pet record aside for [`end_pet_possess`](Self::end_pet_possess). The owner's
    /// active-pet link is untouched: the possessed pet still fills the slot.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::TakePossessOf` over `GetPetGuid()`
    pub fn begin_pet_possess(&mut self, unit: ObjectGuid, charm: Controlled) {
        if let Some(pet) = self.by_unit.insert(unit, charm) {
            self.possessed_pets.insert(unit, pet);
            if self.retreating.remove(&unit) {
                self.possessed_pets_retreating.insert(unit);
            }
            if let Some(bar) = self.action_bars.remove(&unit) {
                self.possessed_pets_bars.insert(unit, bar);
            }
        }
    }

    /// Ends the possess of an owner's own pet begun by
    /// [`begin_pet_possess`](Self::begin_pet_possess): the charm record goes and the kept pet
    /// record (with the owner's active-pet link) comes back. `false` when `unit` is not a
    /// possessed pet.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::Uncharm`'s `IsPet()` arm
    pub fn end_pet_possess(&mut self, unit: ObjectGuid) -> bool {
        let Some(pet) = self.possessed_pets.remove(&unit) else {
            return false;
        };
        self.by_unit.remove(&unit);
        self.insert(unit, pet);
        if self.possessed_pets_retreating.remove(&unit) {
            self.retreating.insert(unit);
        }
        if let Some(bar) = self.possessed_pets_bars.remove(&unit) {
            self.action_bars.insert(unit, bar);
        }
        true
    }

    /// Whether `unit` is an owner's own pet that owner is possessing (Eyes of the Beast): still a
    /// `Pet`, though a charm record stands in for it.
    #[must_use]
    pub fn is_possessed_pet(&self, unit: ObjectGuid) -> bool {
        self.possessed_pets.contains_key(&unit)
    }

    /// The kept `Pet` record of an owner's own pet while that owner possesses it — what the unit
    /// still is underneath the charm record standing in for it. `None` when `unit` is not a
    /// possessed pet.
    #[must_use]
    pub fn possessed_pet_record(&self, unit: ObjectGuid) -> Option<&Controlled> {
        self.possessed_pets.get(&unit)
    }

    /// The control record of `unit`, if it is controlled.
    #[must_use]
    pub fn get(&self, unit: ObjectGuid) -> Option<&Controlled> {
        self.by_unit.get(&unit)
    }

    /// The mutable control record of `unit`, if it is controlled.
    pub fn get_mut(&mut self, unit: ObjectGuid) -> Option<&mut Controlled> {
        self.by_unit.get_mut(&unit)
    }

    /// Removes `unit`'s control record (a dismiss, an uncharm, a death), clearing the owner's
    /// active-pet link if this unit held it. Returns the record.
    pub fn remove(&mut self, unit: ObjectGuid) -> Option<Controlled> {
        self.possessed_pets.remove(&unit);
        self.charm_saved_states.remove(&unit);
        self.spell_openers.remove(&unit);
        self.retreating.remove(&unit);
        self.possessed_pets_retreating.remove(&unit);
        self.action_bars.remove(&unit);
        self.possessed_pets_bars.remove(&unit);
        let controlled = self.by_unit.remove(&unit)?;
        if self.active_pet.get(&controlled.owner) == Some(&unit) {
            self.active_pet.remove(&controlled.owner);
        }
        Some(controlled)
    }

    /// The commanding unit of `unit`, if controlled.
    #[must_use]
    pub fn owner_of(&self, unit: ObjectGuid) -> Option<ObjectGuid> {
        self.by_unit.get(&unit).map(|c| c.owner)
    }

    /// The owner of `unit` *only if* `unit` is that owner's active pet (a real pet or a charmed
    /// creature acting as one) — not a charmed player or a possessed unit. This is the precise
    /// "is this my pet, and whose" query used for kill credit and pet-or-not checks.
    #[must_use]
    pub fn pet_owner_of(&self, unit: ObjectGuid) -> Option<ObjectGuid> {
        let owner = self.by_unit.get(&unit)?.owner;
        (self.active_pet.get(&owner) == Some(&unit)).then_some(owner)
    }

    /// `owner`'s active pet unit, if any.
    #[must_use]
    pub fn active_pet_of(&self, owner: ObjectGuid) -> Option<ObjectGuid> {
        self.active_pet.get(&owner).copied()
    }

    /// Whether `owner` currently has an active pet.
    #[must_use]
    pub fn has_active_pet(&self, owner: ObjectGuid) -> bool {
        self.active_pet.contains_key(&owner)
    }

    /// Whether `owner` is charming or possessing anything.
    ///
    /// The counterpart of [`has_active_pet`](Self::has_active_pet), and deliberately NOT the same
    /// question: a charmed unit is not an active pet, so a warlock holding a Mind-Controlled beast
    /// answers `false` there and `true` here. Upstream asks both — `GetPetGuid() || HasCharm()` —
    /// wherever "is this unit's minion slot already spoken for" is the real question.
    ///
    /// upstream: classic/src/game/Entities/Unit.h `Unit::HasCharm`
    #[must_use]
    pub fn has_charm(&self, owner: ObjectGuid) -> bool {
        self.by_unit
            .values()
            .any(|c| c.owner == owner && c.is_charmed())
    }

    /// The unit in `owner`'s `UNIT_FIELD_CHARM`: its advertised charm or possess (every charm but
    /// an `AoE` charm, which lives in the private set). upstream: classic/src/game/Entities/Unit.h
    /// `Unit::GetCharm` / `GetCharmGuid`
    #[must_use]
    pub fn advertised_charm_of(&self, owner: ObjectGuid) -> Option<ObjectGuid> {
        self.by_unit.iter().find_map(|(&unit, controlled)| {
            (controlled.owner == owner
                && matches!(controlled.aspect, Aspect::Charmed(charm) if charm.advertised))
            .then_some(unit)
        })
    }

    /// `owner`'s active pet record, if any.
    #[must_use]
    pub fn pet_of(&self, owner: ObjectGuid) -> Option<&Controlled> {
        self.by_unit.get(self.active_pet.get(&owner)?)
    }

    /// `owner`'s active pet record, mutably.
    pub fn pet_of_mut(&mut self, owner: ObjectGuid) -> Option<&mut Controlled> {
        let unit = *self.active_pet.get(&owner)?;
        self.by_unit.get_mut(&unit)
    }

    /// A snapshot of every controlled unit's guid (for iterating a tick without holding the borrow).
    #[must_use]
    pub fn unit_guids(&self) -> Vec<ObjectGuid> {
        self.by_unit.keys().copied().collect()
    }

    /// A snapshot of every `(owner, pet)` pair (for iterating the pet tick without holding the
    /// borrow). Charmed units are excluded — they are not active pets.
    #[must_use]
    pub fn active_pets(&self) -> Vec<(ObjectGuid, ObjectGuid)> {
        self.active_pet.iter().map(|(&o, &u)| (o, u)).collect()
    }

    /// A snapshot of every controlled unit's guid — pets and charmed units alike.
    #[must_use]
    pub fn units(&self) -> Vec<ObjectGuid> {
        self.by_unit.keys().copied().collect()
    }

    /// A snapshot of every charmed/possessed unit's guid (for the charm-driver tick).
    #[must_use]
    pub fn charmed_units(&self) -> Vec<ObjectGuid> {
        self.by_unit
            .iter()
            .filter(|(_, c)| c.is_charmed())
            .map(|(&unit, _)| unit)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happiness_bands_split_at_the_band_size() {
        assert_eq!(happiness_state(0), Happiness::Unhappy);
        assert_eq!(
            happiness_state(HAPPINESS_LEVEL_SIZE - 1),
            Happiness::Unhappy
        );
        assert_eq!(happiness_state(HAPPINESS_LEVEL_SIZE), Happiness::Content);
        assert_eq!(
            happiness_state(HAPPINESS_LEVEL_SIZE * 2 - 1),
            Happiness::Content
        );
        assert_eq!(happiness_state(HAPPINESS_LEVEL_SIZE * 2), Happiness::Happy);
        assert_eq!(happiness_state(MAX_HAPPINESS), Happiness::Happy);
    }

    #[test]
    fn a_fresh_tame_starts_unhappy() {
        assert_eq!(happiness_state(START_HAPPINESS), Happiness::Unhappy);
    }

    #[test]
    fn happiness_loss_halves_each_loyalty_level_and_rises_in_combat() {
        // upstream: (140 >> level) * 125 — level 1 loses 8750 a beat, 13125 in combat.
        assert_eq!(happiness_loss(1, false), 8_750);
        assert_eq!(happiness_loss(1, true), 13_125);
        assert_eq!(happiness_loss(2, false), 4_375);
        assert_eq!(happiness_loss(6, false), (140 >> 6) * 125);
        // Out-of-range levels clamp rather than shift out of bounds.
        assert_eq!(happiness_loss(0, false), happiness_loss(1, false));
        assert_eq!(happiness_loss(9, false), happiness_loss(6, false));
    }

    #[test]
    fn loyalty_drifts_up_when_happy_and_down_when_unhappy() {
        assert_eq!(loyalty_tick_delta(Happiness::Happy), 20);
        assert_eq!(loyalty_tick_delta(Happiness::Content), 10);
        assert_eq!(loyalty_tick_delta(Happiness::Unhappy), -20);
    }

    #[test]
    fn loyalty_point_tables_match_upstream() {
        assert_eq!(max_loyalty_points(1), 5_500);
        assert_eq!(max_loyalty_points(6), 39_500);
        assert_eq!(start_loyalty_points(1), 2_000);
        assert_eq!(start_loyalty_points(6), 17_500);
        // Clamped at the ends.
        assert_eq!(max_loyalty_points(0), max_loyalty_points(1));
        assert_eq!(start_loyalty_points(7), start_loyalty_points(6));
    }

    #[test]
    fn food_benefit_decays_in_steps_with_the_level_gap() {
        // A level-60 pet fed level-55+ food gets the full benefit; lower food decays then dies off.
        assert_eq!(food_benefit_level(60, 55), 35_000);
        assert_eq!(food_benefit_level(60, 60), 35_000);
        assert_eq!(food_benefit_level(60, 50), 17_000);
        assert_eq!(food_benefit_level(60, 46), 8_000);
        assert_eq!(food_benefit_level(60, 45), 0);
    }

    #[test]
    fn one_feed_banks_the_benefit_once_per_aura_tick() {
        // upstream: EffectFeedPet passes the benefit as the PER-TICK base points of "Feed Pet
        // Effect" (1539): amplitude 2000 ms over SpellDuration.dbc row 18 = 20000 ms → ten ticks.
        assert_eq!(feed_pet_happiness(60, 55), 350_000);
        assert_eq!(FEED_PET_TICKS, 10);
        assert_eq!(feed_pet_happiness(60, 50), 170_000);
        assert_eq!(feed_pet_happiness(60, 46), 80_000);
        // Food more than 14 levels under the pet is worth nothing, ticks or not.
        assert_eq!(feed_pet_happiness(60, 45), 0);
        // A full feed is worth about one happiness band (333000), not a tenth of one.
        assert!(feed_pet_happiness(60, 60) > HAPPINESS_LEVEL_SIZE);
    }

    #[test]
    fn diet_matches_the_family_food_mask() {
        // FoodType 1 → bit 0; a mask with bit 0 set accepts it, one without does not.
        assert!(have_in_diet(0b1, 1));
        assert!(!have_in_diet(0b10, 1));
        assert!(have_in_diet(0b10, 2));
        // FoodType 0 is "not food".
        assert!(!have_in_diet(0xFFFF_FFFF, 0));
    }

    /// The `abdata` blob is `"type action "` ten times over, and `LoadPetActionBar` takes back
    /// exactly that — a moved button stays where it was put — while a blob of any other length
    /// (or a corrupt one) falls back to the `InitPetActionBar` layout, a spell button whose spell
    /// is gone is emptied, and one that cannot autocast is loaded `ACT_PASSIVE`.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::SavePetToDB` (:499-503) +
    /// classic/src/game/Entities/Unit.cpp `CharmInfo::LoadPetActionBar` (:9752-9782)
    #[test]
    fn action_bar_round_trips_through_the_abdata_blob() {
        let layout = PetActionBar::new_pet();
        assert_eq!(
            layout.serialize(),
            "7 2 7 1 7 0 129 0 129 0 129 0 129 0 6 2 6 1 6 0 ",
            "attack/follow/stay, four empty spell slots, aggressive/defensive/passive"
        );
        let mut bar = layout;
        // Stay dragged to the front, Attack where Stay was; Bite autocasting in slot 5, a manual
        // Growl in slot 3.
        bar.set(0, 0, act::COMMAND);
        bar.set(2, 2, act::COMMAND);
        bar.set(5, 17_253, act::ENABLED);
        bar.set(3, 2649, act::DISABLED);
        let known = |spell: u32| (spell != 0).then_some(true);
        assert_eq!(PetActionBar::load(&bar.serialize(), known), bar);

        assert_eq!(PetActionBar::load("", known), layout);
        assert_eq!(PetActionBar::load("7 0 7 1", known), layout);
        let corrupt = bar.serialize().replacen("129", "x", 1);
        assert_eq!(PetActionBar::load(&corrupt, known), layout);

        // A spell that is gone is emptied; one that cannot autocast loads passive.
        let gone = PetActionBar::load(&bar.serialize(), |spell| {
            (spell != 0 && spell != 17_253).then_some(spell != 2649)
        });
        assert_eq!(gone.entry(5), Some(action_button(0, act::DISABLED)));
        assert_eq!(gone.entry(3), Some(action_button(2649, act::PASSIVE)));
    }

    /// `AddSpellToActionBar` puts a higher rank where the lower one sat, keeping that button's
    /// state, and a new spell in the first empty spell slot; `CleanupActionBar` empties a button
    /// whose spell is no longer known.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `CharmInfo::AddSpellToActionBar`
    /// (:9653-9690) + classic/src/game/Entities/Pet.cpp `Pet::CleanupActionBar` (:1941-1948)
    #[test]
    fn a_new_rank_takes_the_old_ranks_button() {
        // Bite rank 1 and rank 2 share a chain; Growl is its own.
        let chain = |spell: u32| if spell == 17_254 { 17_253 } else { spell };
        let mut bar = PetActionBar::new_pet();
        bar.set(5, 17_253, act::DISABLED);
        assert!(bar.add_spell(2649, act::ENABLED, chain));
        assert_eq!(bar.entry(3), Some(action_button(2649, act::ENABLED)));
        assert!(bar.add_spell(17_254, act::ENABLED, chain));
        assert_eq!(
            bar.entry(5),
            Some(action_button(17_254, act::DISABLED)),
            "the new rank keeps the old button's autocast-off"
        );
        bar.cleanup(|spell| spell != 2649);
        assert_eq!(bar.entry(3), Some(action_button(0, act::DISABLED)));
        assert_eq!(bar.entry(5), Some(action_button(17_254, act::DISABLED)));
    }

    fn hunter_controlled(aspect: Aspect) -> Controlled {
        let now = Instant::now();
        Controlled {
            owner: ObjectGuid::from_raw(1),
            command: COMMAND_FOLLOW,
            react: REACT_AGGRESSIVE,
            spells: Vec::new(),
            autocast: Vec::new(),
            teach: Vec::new(),
            spells_disabled_until: now,
            next_follow_at: now,
            next_happiness_at: now,
            next_loyalty_at: now,
            next_focus_at: now,
            last_attack_command_at: None,
            stay_pos: None,
            mode_flags: mode::DEFAULT,
            name_timestamp: 0,
            aspect,
        }
    }

    #[test]
    fn a_hunter_pet_round_trips_through_to_row_and_from_row() {
        let mut controlled = hunter_controlled(Aspect::HunterPet(HunterPet {
            pet_number: 42,
            name: "Snarl".to_owned(),
            level: 30,
            experience: 1_500,
            loyalty_level: 4,
            loyalty_points: 1_200,
            xp_for_next_loyalty: 900,
            training_points: 7,
            happiness: 700_000,
            created_by_spell: 883,
            renamed: true,
            focus: 10,
        }));
        // A pet told to STAY must persist that stance, not revert to FOLLOW.
        controlled.command = COMMAND_STAY;

        let row = controlled
            .to_row(1_234, 99, 800, 0, slot::CURRENT, 1_000, |_| true)
            .expect("a hunter pet persists");

        assert_eq!(row.entry, 1_234);
        assert_eq!(row.pet_type, PetType::Hunter);
        assert_eq!(row.react_state, REACT_AGGRESSIVE);
        assert_eq!(row.command_state, COMMAND_STAY, "the stay stance persists");
        assert_eq!(row.cur_health, 800);
        // A hunter pet's power is focus: `curmana` carries it, whatever the creature's mana reads.
        // upstream: classic/src/game/Entities/Pet.cpp `Pet::SavePetToDB` (`GetPower(GetPowerType())`,
        // :425)
        assert_eq!(row.cur_mana, 10, "the focus is saved");

        match Aspect::from_row(&row) {
            Aspect::HunterPet(pet) => {
                assert_eq!(pet.pet_number, 42);
                assert_eq!(pet.name, "Snarl");
                assert_eq!(pet.level, 30);
                assert_eq!(pet.happiness, 700_000);
                assert_eq!(pet.loyalty_points, 1_200);
                assert!(pet.renamed);
                // upstream: `Pet::LoadPetFromDB` (`SetPower(powerType, savedpower)`, :355-366)
                assert_eq!(pet.focus, 10, "the saved focus comes back");
            }
            other => panic!("expected a hunter pet, got {other:?}"),
        }
    }

    #[test]
    fn a_save_evicts_whatever_else_holds_the_slot() {
        // upstream: Pet::SavePetToDB (Pet.cpp:459-473). A hunter pet saved as the current pet
        // vacates slot 0 *and* purges every other current/not-in-slot row of that owner, so
        // `character_pet` holds exactly one current pet per owner.
        let current_hunter = slot_eviction(PetType::Hunter, slot::CURRENT);
        assert_eq!(current_hunter.vacate, Some(slot::CURRENT));
        assert!(current_hunter.purge_hunter_rows);

        // Stabling a hunter pet only vacates the target stable slot (`mode <= LAST_STABLE`), it
        // does not purge — the pet being unstabled is still parked in a row.
        let stabled = slot_eviction(PetType::Hunter, slot::FIRST_STABLE);
        assert_eq!(stabled.vacate, Some(slot::FIRST_STABLE));
        assert!(!stabled.purge_hunter_rows);
        let last_stable = slot_eviction(PetType::Hunter, slot::LAST_STABLE);
        assert_eq!(last_stable.vacate, Some(slot::LAST_STABLE));
        assert!(!last_stable.purge_hunter_rows);

        // A dismissed hunter pet (`mode > LAST_STABLE`) skips the UPDATE but still purges.
        let dismissed = slot_eviction(PetType::Hunter, slot::NOT_IN_SLOT);
        assert_eq!(dismissed.vacate, None);
        assert!(dismissed.purge_hunter_rows);

        // A warlock minion never purges — upstream's DELETE is `getPetType() == HUNTER_PET` only —
        // its predecessor in the slot is merely demoted to NOT_IN_SLOT.
        let summon = slot_eviction(PetType::Summon, slot::CURRENT);
        assert_eq!(summon.vacate, Some(slot::CURRENT));
        assert!(!summon.purge_hunter_rows);
        let dismissed_summon = slot_eviction(PetType::Summon, slot::NOT_IN_SLOT);
        assert_eq!(dismissed_summon.vacate, None);
        assert!(!dismissed_summon.purge_hunter_rows);
    }

    #[test]
    fn focus_regen_tops_up_to_the_cap() {
        // Below the cap, regen adds the full beat.
        assert_eq!(regen_focus(40, FOCUS_REGEN_PER_BEAT), 64);
        // It never exceeds the maximum.
        assert_eq!(regen_focus(90, FOCUS_REGEN_PER_BEAT), POWER_FOCUS_DEFAULT);
        assert_eq!(
            regen_focus(POWER_FOCUS_DEFAULT, FOCUS_REGEN_PER_BEAT),
            POWER_FOCUS_DEFAULT
        );
    }

    fn test_hunter(loyalty_level: u8, loyalty_points: i32, xp_for_next: u32) -> HunterPet {
        HunterPet {
            pet_number: 1,
            name: "Beast".to_owned(),
            level: 20,
            experience: 0,
            loyalty_level,
            loyalty_points,
            xp_for_next_loyalty: xp_for_next,
            training_points: 50,
            happiness: START_HAPPINESS,
            created_by_spell: 0,
            renamed: false,
            focus: POWER_FOCUS_DEFAULT,
        }
    }

    #[test]
    fn loyalty_levels_up_when_points_pass_the_cap_and_xp_is_paid() {
        // Just under the level-1 cap, owner XP fully paid: a happy beat tips it over.
        let mut pet = test_hunter(1, i32::try_from(max_loyalty_points(1)).expect("fits"), 0);
        let change = pet.modify_loyalty(loyalty_tick_delta(Happiness::Happy), 20, 1.0);
        assert_eq!(change, LoyaltyChange::LeveledUp);
        assert_eq!(pet.loyalty_level, 2);
        assert_eq!(
            pet.loyalty_points,
            i32::try_from(start_loyalty_points(2)).expect("fits")
        );
        assert_eq!(
            pet.training_points, 70,
            "a level-up grants pet-level training points"
        );
    }

    #[test]
    fn loyalty_level_up_is_gated_on_owner_xp() {
        // Over the cap but the owner has not earned enough XP yet: no level-up.
        let mut pet = test_hunter(
            1,
            i32::try_from(max_loyalty_points(1)).expect("fits") + 50,
            1,
        );
        assert_eq!(pet.modify_loyalty(20, 20, 1.0), LoyaltyChange::Unchanged);
        assert_eq!(pet.loyalty_level, 1);
    }

    /// `Rate.Loyalty` scales a gain through an `int32` cast, which truncates: 15 at 1.5 is 22.5,
    /// banked as 22, not 23.
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::ModifyLoyalty` (:770-771 —
    /// `addvalue = int32((float)addvalue * sWorld.getConfig(CONFIG_FLOAT_RATE_LOYALTY));`)
    #[test]
    fn a_rated_loyalty_gain_is_truncated() {
        let mut pet = test_hunter(1, 100, 1);
        assert_eq!(pet.modify_loyalty(15, 20, 1.5), LoyaltyChange::Unchanged);
        assert_eq!(pet.loyalty_points, 122, "100 + int32(15 × 1.5)");
    }

    #[test]
    fn loyalty_drops_a_level_then_rebels_at_the_bottom() {
        let mut pet = test_hunter(2, 10, 0);
        assert_eq!(pet.modify_loyalty(-20, 20, 1.0), LoyaltyChange::LeveledDown);
        assert_eq!(pet.loyalty_level, 1);
        assert_eq!(
            pet.training_points, 30,
            "a level-down withdraws training points"
        );
        // Now at the lowest level: dropping below zero makes it rebel.
        let mut bottom = test_hunter(1, 5, 0);
        assert_eq!(bottom.modify_loyalty(-20, 20, 1.0), LoyaltyChange::Rebels);
    }

    /// The client's training-point word is a NEGATION, and the in-credit case carries an extra
    /// `-1`: a pet with 50 points spare sends `-(50 + 1)`, which on the wire is the unsigned
    /// `0xFFFF_FFCD`. Sending the plain count instead (which is what "server state only" degrades
    /// to when the field is never written) would show the spellbook a nonsense figure — and a pet
    /// in *debt* flips sign entirely, so a single-sign test cannot catch a mixed-up encoding.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::GetDispTP` (:982-990)
    #[test]
    fn the_training_point_word_is_negated_with_the_client_off_by_one() {
        // In credit: `-(m_TP + 1)`.
        assert_eq!(disp_training_points(PetType::Hunter, 50), -51);
        assert_eq!(
            disp_training_points(PetType::Hunter, 50).cast_unsigned(),
            0xFFFF_FFCD,
            "the wire word is the (uint32) cast of the negated value"
        );
        // A pet that has spent everything still sends -1, never 0 — 0 is what a NON-hunter sends.
        assert_eq!(disp_training_points(PetType::Hunter, 0), -1);
        assert_eq!(
            disp_training_points(PetType::Hunter, 0).cast_unsigned(),
            0xFFFF_FFFF
        );
        // In debt: the plain negation, a POSITIVE word — the branch the off-by-one skips.
        assert_eq!(disp_training_points(PetType::Hunter, -20), 20);
        assert_eq!(
            disp_training_points(PetType::Hunter, -20).cast_unsigned(),
            0x0000_0014
        );
        // Only a tamed beast has a budget at all.
        for pet_type in [PetType::Summon, PetType::Guardian, PetType::Mini] {
            assert_eq!(
                disp_training_points(pet_type, 50),
                0,
                "{pet_type:?} has no training points"
            );
        }
    }

    /// …and the aspect helper the wire path actually calls agrees with the pure function, so a
    /// warlock minion never reports a hunter's encoding.
    #[test]
    fn the_aspect_reports_the_same_training_point_word() {
        let mut beast = test_hunter(1, 0, 0);
        beast.training_points = -20;
        assert_eq!(Aspect::HunterPet(beast).disp_training_points(), 20);
        let minion = Aspect::SummonPet(SummonPet {
            pet_number: 1,
            name: "Imp".to_owned(),
            level: 10,
            created_by_spell: 688,
        });
        assert_eq!(minion.disp_training_points(), 0);
    }

    #[test]
    fn best_friend_loyalty_is_capped() {
        let mut pet = test_hunter(
            LOYALTY_MAX,
            i32::try_from(max_loyalty_points(LOYALTY_MAX)).expect("fits"),
            0,
        );
        assert_eq!(pet.modify_loyalty(20, 20, 1.0), LoyaltyChange::Unchanged);
        assert_eq!(pet.loyalty_level, LOYALTY_MAX);
    }

    /// The advisory-lock key is namespaced, so a pet save can never collide with another
    /// subsystem's lock over the same guid, and two owners never share a key.
    #[test]
    fn the_pet_save_lock_key_is_namespaced_and_per_owner() {
        assert_ne!(pet_save_lock_key(7), pet_save_lock_key(8));
        // The owner guid alone is never the key — that flat value is what an unnamespaced lock
        // would take, and it is the one another subsystem keying on a character guid would pick.
        assert_ne!(pet_save_lock_key(7), 7);
        assert_eq!(pet_save_lock_key(7) >> 32, PET_SAVE_LOCK_CLASS);
        // Every 32-bit guid stays inside its namespace: no owner can reach the next class.
        assert_eq!(pet_save_lock_key(u32::MAX) >> 32, PET_SAVE_LOCK_CLASS);
    }

    /// A `PetRow` for `owner`, distinguished only by its number and name.
    fn deadlock_probe_row(owner: u32, pet_number: u32) -> PetRow {
        PetRow {
            pet_number,
            owner,
            entry: 416,
            model_id: 4_449,
            created_by_spell: 0,
            pet_type: PetType::Hunter,
            level: 10,
            experience: 0,
            react_state: REACT_DEFENSIVE,
            command_state: COMMAND_FOLLOW,
            loyalty_points: 0,
            loyalty_level: LOYALTY_MIN,
            xp_for_next_loyalty: 0,
            training_points: 0,
            name: format!("Probe{pet_number}"),
            renamed: false,
            slot: slot::CURRENT,
            cur_health: 100,
            cur_mana: 0,
            cur_happiness: START_HAPPINESS,
            save_time: 0,
            reset_talents_cost: 0,
            reset_talents_time: 0,
            action_bar: String::new(),
            teach_spells: String::new(),
            spells: vec![PetSpell {
                spell: 2_649,
                active: act::ENABLED,
            }],
        }
    }

    /// [`super::save_pet`] under the concurrency that actually broke it: several saves of one
    /// owner's pets in flight at once.
    ///
    /// Nothing offline can prove this. `pg_advisory_xact_lock` is a runtime `sqlx::query` (the
    /// `.sqlx` cache is frozen), so neither the statement nor its `bigint` bind is compile-checked,
    /// and the property it buys — that two overlapping `save_pet` transactions can no longer take
    /// the owner's `character_pet` rows in opposite orders — only exists inside a real Postgres.
    ///
    /// Without the lock this fails with `40P01 deadlock detected`, which is exactly what a 59-bot
    /// creation burst logged five times: each save allocated a *new* pet number, so the saves of one
    /// live pet sharded apart and ran concurrently over that owner's rows.
    ///
    /// Also pins the invariant the deadlock was destroying: however the saves interleave, the owner
    /// is left holding exactly **one** current hunter pet, never the six rows the purge statement
    /// was seen deleting in one go.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_pet_save_owner_lock_decodes_against_the_live_schema() -> anyhow::Result<()> {
        /// An owner guid no character on the realm can hold, so the probe never touches real pets.
        const PROBE_OWNER: u32 = 0x7FF0_0000;
        /// Pet numbers in the same reserved range.
        const FIRST_PROBE_PET: u32 = 0x7FF0_0000;
        /// Concurrent savers. Four is what reproduced the live cycle (the logged report named four
        /// waiting backends); more only makes it likelier.
        const SAVERS: u32 = 4;
        /// Rounds. A deadlock needs a particular interleaving, so one round is not evidence.
        const ROUNDS: u32 = 20;

        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        sqlx::query("DELETE FROM vanilla.character_pet WHERE owner_guid = $1")
            .bind(i64::from(PROBE_OWNER))
            .execute(&pool)
            .await?;

        for _ in 0..ROUNDS {
            let mut saves = Vec::with_capacity(SAVERS as usize);
            for saver in 0..SAVERS {
                let pool = pool.clone();
                saves.push(tokio::spawn(async move {
                    save_pet(
                        &pool,
                        &deadlock_probe_row(PROBE_OWNER, FIRST_PROBE_PET + saver),
                    )
                    .await
                }));
            }
            for save in saves {
                // A `40P01` surfaces here as `Err`; the join itself only fails if a saver panicked.
                save.await.expect("a saver task must not panic")?;
            }
        }

        // The purge means one owner keeps one live hunter pet, whichever save won the race.
        let rows: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM vanilla.character_pet WHERE owner_guid = $1")
                .bind(i64::from(PROBE_OWNER))
                .fetch_one(&pool)
                .await?;
        assert_eq!(rows, 1, "an owner may hold exactly one live hunter pet");

        sqlx::query("DELETE FROM vanilla.character_pet WHERE owner_guid = $1")
            .bind(i64::from(PROBE_OWNER))
            .execute(&pool)
            .await?;
        Ok(())
    }

    #[test]
    fn a_charm_never_persists() {
        let controlled = hunter_controlled(Aspect::Charmed(Charmed {
            original_faction: 14,
            possess: false,
            advertised: true,
            start_position: None,
        }));
        assert!(
            controlled
                .to_row(1, 1, 1, 1, slot::CURRENT, 0, |_| true)
                .is_none()
        );
    }

    /// A `SavedPet` shaped for the mirror tests: a healthy, tameable hunter beast.
    fn saved(pet_number: u32, entry: u32, slot: i16) -> SavedPet {
        SavedPet {
            pet_number,
            entry,
            cur_health: 500,
            created_by_spell: 0,
            pet_type: PetType::Hunter,
            slot,
            template_exists: true,
            tameable: true,
        }
    }

    /// A `PetRow` that saves as `pet_number` into `slot`.
    fn row_for(owner: u32, pet_number: u32, entry: u32, slot: i16, pet_type: PetType) -> PetRow {
        let mut row = deadlock_probe_row(owner, pet_number);
        row.entry = entry;
        row.slot = slot;
        row.pet_type = pet_type;
        row
    }

    /// The four `WHERE` shapes of `Pet::TryLoadFromDB`, over a mirror holding one row in every
    /// interesting slot. The `else` shape — "any current or other non-stabled pet", the one both
    /// `Spell::CheckCast` call sites use — must skip the stabled rows and never the dismissed one.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::TryLoadFromDB` (:92-108)
    #[test]
    fn the_saved_pet_lookup_matches_each_of_the_four_where_shapes() {
        let mut mirror = SavedPets::default();
        mirror.seed(
            7,
            vec![
                saved(1, 100, slot::FIRST_STABLE),
                saved(2, 200, slot::CURRENT),
                saved(3, 300, slot::NOT_IN_SLOT),
            ],
        );

        // `petnumber` wins over everything and ignores the slot entirely.
        assert_eq!(mirror.find(7, 0, 1, false).map(|r| r.entry), Some(100));
        // `current` is slot 0 only.
        assert_eq!(mirror.find(7, 0, 0, true).map(|r| r.entry), Some(200));
        // `petentry` is narrowed to the current + unstabled rows: the stabled 100 is invisible.
        assert_eq!(mirror.find(7, 300, 0, false).map(|r| r.entry), Some(300));
        assert!(mirror.find(7, 100, 0, false).is_none());
        // The bare shape takes the lowest pet number among current-or-unstabled — the stabled row 1
        // is skipped even though it sorts first.
        assert_eq!(mirror.find(7, 0, 0, false).map(|r| r.entry), Some(200));
        // An owner who was never seeded is not "has no pet", it is "unknown".
        assert!(mirror.rows(9).is_none());
    }

    /// The mirror replays `save_pet`'s statements: the by-number replace, the slot-vacating demote,
    /// and the hunter purge of every other current-or-unstabled row.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::SavePetToDB`
    #[test]
    fn the_saved_pet_mirror_replays_the_save_statements() {
        // A hunter beast saved as CURRENT purges the owner's other live rows but leaves the stable
        // alone — the invariant `slot_eviction` encodes.
        let mut mirror = SavedPets::default();
        mirror.seed(
            7,
            vec![
                saved(1, 100, slot::FIRST_STABLE),
                saved(2, 200, slot::CURRENT),
                saved(3, 300, slot::NOT_IN_SLOT),
            ],
        );
        mirror.apply_save(
            &row_for(7, 4, 400, slot::CURRENT, PetType::Hunter),
            true,
            true,
        );
        let mut left: Vec<(u32, i16)> = mirror
            .rows(7)
            .expect("seeded")
            .iter()
            .map(|r| (r.pet_number, r.slot))
            .collect();
        left.sort_unstable();
        assert_eq!(
            left,
            vec![(1, slot::FIRST_STABLE), (4, slot::CURRENT)],
            "the hunter purge takes slot 0 and everything past the stable, and nothing else"
        );

        // A warlock minion saved into a stable slot only demotes that slot's occupant.
        let mut mirror = SavedPets::default();
        mirror.seed(
            7,
            vec![
                saved(1, 100, slot::FIRST_STABLE),
                saved(2, 200, slot::CURRENT),
            ],
        );
        mirror.apply_save(
            &row_for(7, 3, 300, slot::FIRST_STABLE, PetType::Summon),
            true,
            false,
        );
        let mut left: Vec<(u32, i16)> = mirror
            .rows(7)
            .expect("seeded")
            .iter()
            .map(|r| (r.pet_number, r.slot))
            .collect();
        left.sort_unstable();
        assert_eq!(
            left,
            vec![
                (1, slot::NOT_IN_SLOT),
                (2, slot::CURRENT),
                (3, slot::FIRST_STABLE)
            ],
            "only the target slot is vacated; no purge for a non-hunter"
        );

        // Re-saving the same number replaces its row rather than duplicating it.
        mirror.apply_save(
            &row_for(7, 3, 300, slot::NOT_IN_SLOT, PetType::Summon),
            true,
            false,
        );
        assert_eq!(
            mirror
                .rows(7)
                .expect("seeded")
                .iter()
                .filter(|r| r.pet_number == 3)
                .count(),
            1
        );

        // The move and delete mirrors.
        mirror.apply_move_to_slot(7, 1, slot::LAST_STABLE);
        assert_eq!(
            mirror
                .rows(7)
                .expect("seeded")
                .iter()
                .find(|r| r.pet_number == 1)
                .map(|r| r.slot),
            Some(slot::LAST_STABLE)
        );
        mirror.apply_delete(7, 1);
        assert!(
            mirror
                .rows(7)
                .expect("seeded")
                .iter()
                .all(|r| r.pet_number != 1)
        );
        // An owner the mirror never loaded is left alone rather than conjured into existence — a
        // write for a player on another map must not make this map think it knows their pets.
        mirror.apply_save(
            &row_for(9, 5, 500, slot::CURRENT, PetType::Hunter),
            true,
            true,
        );
        assert!(mirror.rows(9).is_none());
    }

    /// `Pet::TryLoadFromDB`'s verdict ladder, rung by rung, in its own order.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::TryLoadFromDB` (:110-150)
    #[test]
    fn try_load_from_db_walks_upstreams_verdict_ladder() {
        let never = |_spell: u32| false;
        let always = |_spell: u32| true;

        // Nothing seeded: the state upstream cannot be in.
        let empty = SavedPets::default();
        assert_eq!(
            try_load_from_db(&empty, 7, 0, 0, false, None, &never),
            SavedPetLookup::Unknown
        );

        // Seeded but empty: `if (!queryResult) return SPELL_FAILED_NO_PET;`
        let mut mirror = SavedPets::default();
        mirror.seed(7, Vec::new());
        assert_eq!(
            try_load_from_db(&mirror, 7, 0, 0, false, None, &never),
            SavedPetLookup::NoPet
        );

        // A healthy tameable beast: `SPELL_CAST_OK`.
        let mut mirror = SavedPets::default();
        mirror.seed(7, vec![saved(1, 100, slot::CURRENT)]);
        assert!(matches!(
            try_load_from_db(&mirror, 7, 0, 0, false, None, &never),
            SavedPetLookup::Ok(row) if row.pet_number == 1
        ));

        // `if (!savedHealth) return SPELL_FAILED_TARGETS_DEAD;`
        let mut dead = saved(1, 100, slot::CURRENT);
        dead.cur_health = 0;
        let mut mirror = SavedPets::default();
        mirror.seed(7, vec![dead]);
        assert_eq!(
            try_load_from_db(&mirror, 7, 0, 0, false, None, &never),
            SavedPetLookup::TargetsDead
        );

        // `if (petType == HUNTER_PET && !creatureInfo->isTameable()) return SPELL_FAILED_NO_PET;` —
        // and it outranks the health test, so an untameable dead beast is NO_PET, not TARGETS_DEAD.
        let mut untameable = saved(1, 100, slot::CURRENT);
        untameable.tameable = false;
        untameable.cur_health = 0;
        let mut mirror = SavedPets::default();
        mirror.seed(7, vec![untameable]);
        assert_eq!(
            try_load_from_db(&mirror, 7, 0, 0, false, None, &never),
            SavedPetLookup::NoPet
        );

        // A missing `creature_template` row.
        let mut orphan = saved(1, 100, slot::CURRENT);
        orphan.template_exists = false;
        let mut mirror = SavedPets::default();
        mirror.seed(7, vec![orphan]);
        assert_eq!(
            try_load_from_db(&mirror, 7, 0, 0, false, None, &never),
            SavedPetLookup::NoPet
        );

        // `if (current && isTemporarySummoned) return SPELL_FAILED_NO_PET;` — and only when
        // `current` is asked for, which neither `CheckCast` call site does.
        let mut mirror = SavedPets::default();
        mirror.seed(7, vec![saved(1, 100, slot::CURRENT)]);
        assert_eq!(
            try_load_from_db(&mirror, 7, 0, 0, true, None, &always),
            SavedPetLookup::NoPet
        );
        assert!(matches!(
            try_load_from_db(&mirror, 7, 0, 0, false, None, &always),
            SavedPetLookup::Ok(_)
        ));

        // `if (mandatoryPetType != MAX_PET_TYPE && petType != mandatoryPetType)`.
        assert_eq!(
            try_load_from_db(&mirror, 7, 0, 0, false, Some(PetType::Summon), &never),
            SavedPetLookup::BadTargets
        );
        assert!(matches!(
            try_load_from_db(&mirror, 7, 0, 0, false, Some(PetType::Hunter), &never),
            SavedPetLookup::Ok(_)
        ));
    }

    /// `isTameable()` needs all three clauses. "Mega Rabbit" (1757) is the live counter-example: a
    /// flagged beast with family 0.
    /// upstream: classic/src/game/Entities/Creature.h `CreatureInfo::isTameable` (:201)
    #[test]
    fn is_tameable_needs_beast_family_and_flag() {
        assert!(is_tameable(CREATURE_TYPE_BEAST, 1, TYPE_FLAG_TAMEABLE));
        assert!(!is_tameable(CREATURE_TYPE_BEAST, 0, TYPE_FLAG_TAMEABLE));
        assert!(!is_tameable(CREATURE_TYPE_BEAST, 1, 0));
        assert!(!is_tameable(0, 1, TYPE_FLAG_TAMEABLE));
    }

    /// The mode word upstream builds is `react | command * 0x100` — the react state in the LOW bits.
    /// The default of each is `1`, which is the only reason it coincides with `PET_MODE_DEFAULT`.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::Unmount` (:1844)
    #[test]
    fn the_pet_mode_word_is_react_low_and_command_high() {
        assert_eq!(mode_flags(REACT_DEFENSIVE, COMMAND_FOLLOW), mode::DEFAULT);
        assert_eq!(mode_flags(REACT_PASSIVE, COMMAND_STAY), 0);
        assert_eq!(mode_flags(REACT_AGGRESSIVE, COMMAND_FOLLOW), 0x102);
        assert_eq!(mode_flags(REACT_DEFENSIVE, COMMAND_STAY), 0x001);
    }

    /// The disable bit, and only that bit, greys the bar out.
    /// upstream: classic/src/game/Entities/Pet.h `Pet::HasActionsDisabled` (:168)
    #[test]
    fn only_the_disable_bit_disables_the_action_bar() {
        let mut controlled = hunter_controlled(Aspect::SummonPet(SummonPet {
            pet_number: 1,
            name: "Imp".to_owned(),
            level: 10,
            created_by_spell: 688,
        }));
        assert!(!controlled.has_actions_disabled());
        controlled.mode_flags = mode::AGGRESSIVE | mode::ATTACK;
        assert!(!controlled.has_actions_disabled());
        controlled.mode_flags = mode::DISABLE_ACTIONS;
        assert!(controlled.has_actions_disabled());
    }

    /// Both runtime pet queries — neither is compile-checked, because `.sqlx` is frozen — decode
    /// against the real table, including the `LEFT JOIN creature_template` the summary needs and the
    /// `bigint` `creaturetypeflags` that a naive `i32` would have truncated.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_saved_pet_queries_decode_against_the_live_schema() -> anyhow::Result<()> {
        /// An owner guid no character on the realm can hold.
        const PROBE_OWNER: u32 = 0x7FF1_0000;
        /// A pet number in the same reserved range.
        const PROBE_PET: u32 = 0x7FF1_0000;
        /// A real tameable beast entry, so the join's `isTameable` arm is exercised for real.
        const YOUNG_NIGHT_WEB_SPIDER: u32 = 1126;

        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        sqlx::query("DELETE FROM vanilla.character_pet WHERE owner_guid = $1")
            .bind(i64::from(PROBE_OWNER))
            .execute(&pool)
            .await?;

        // An owner with nothing stored decodes to an empty list, not an error.
        assert!(load_saved_pets(&pool, PROBE_OWNER).await?.is_empty());
        assert!(load_unstabled_pet(&pool, PROBE_OWNER, 0).await?.is_none());

        let mut row = row_for(
            PROBE_OWNER,
            PROBE_PET,
            YOUNG_NIGHT_WEB_SPIDER,
            slot::NOT_IN_SLOT,
            PetType::Hunter,
        );
        row.name = "Probe".to_owned();
        save_pet(&pool, &row).await?;

        let summaries = load_saved_pets(&pool, PROBE_OWNER).await?;
        assert_eq!(summaries.len(), 1);
        let summary = summaries.first().expect("one row");
        assert_eq!(summary.pet_number, PROBE_PET);
        assert_eq!(summary.entry, YOUNG_NIGHT_WEB_SPIDER);
        assert_eq!(summary.slot, slot::NOT_IN_SLOT);
        assert!(summary.template_exists, "the LEFT JOIN found the template");
        assert!(
            summary.tameable,
            "entry {YOUNG_NIGHT_WEB_SPIDER} is tameable"
        );

        // The unstabled read finds it with and without the entry filter, and not under a wrong one.
        let loaded = load_unstabled_pet(&pool, PROBE_OWNER, 0)
            .await?
            .expect("the dismissed pet is unstabled");
        assert_eq!(loaded.pet_number, PROBE_PET);
        assert_eq!(loaded.name, "Probe");
        assert_eq!(loaded.spells, row.spells, "pet_spell rows come along");
        assert!(
            load_unstabled_pet(&pool, PROBE_OWNER, YOUNG_NIGHT_WEB_SPIDER)
                .await?
                .is_some()
        );
        assert!(
            load_unstabled_pet(&pool, PROBE_OWNER, YOUNG_NIGHT_WEB_SPIDER + 1)
                .await?
                .is_none()
        );

        // A stabled row is invisible to the unstabled read, which is the whole point of its WHERE.
        move_pet_to_slot(&pool, PROBE_OWNER, PROBE_PET, slot::FIRST_STABLE).await?;
        assert!(load_unstabled_pet(&pool, PROBE_OWNER, 0).await?.is_none());

        sqlx::query("DELETE FROM vanilla.character_pet WHERE owner_guid = $1")
            .bind(i64::from(PROBE_OWNER))
            .execute(&pool)
            .await?;
        Ok(())
    }

    #[test]
    fn pet_type_discriminants_round_trip() {
        for ty in [
            PetType::Summon,
            PetType::Hunter,
            PetType::Guardian,
            PetType::Mini,
        ] {
            assert_eq!(PetType::from_i16(ty.as_i16()), ty);
        }
        // An unknown discriminant degrades to Summon, never panics.
        assert_eq!(PetType::from_i16(99), PetType::Summon);
    }
}
