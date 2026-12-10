/// Aura rank helpers — check if a unit has any rank of a multi-rank spell.
///
/// Many `WoW` spells have multiple ranks (e.g. Rend rank 1-6).  When checking
/// if a DoT/buff is already on a target, we need to check all ranks.
/// This module provides `has_any_rank()` and spell rank tables.
use playerbot_world::{SpellId, UnitHandle, World};

/// Check if `unit` has any of the given spell IDs as an aura.
#[inline]
pub fn has_any_rank(iface: &dyn World, unit: UnitHandle, ranks: &[SpellId]) -> bool {
    ranks.iter().any(|&id| iface.has_aura(unit, id))
}

// ── Spell rank tables ────────────────────────────────────────────────────
// Each array lists all ranks of a spell, lowest to highest.
// Only spells that are actually checked in multi-rank patterns need entries.

/// Rend (Warrior): ranks 1-7
pub const REND_RANKS: &[SpellId] = &[
    SpellId(772),
    SpellId(6546),
    SpellId(6547),
    SpellId(6548),
    SpellId(11572),
    SpellId(11573),
    SpellId(11574),
];

/// Battle Shout (Warrior): ranks 1-7
pub const BATTLE_SHOUT_RANKS: &[SpellId] = &[
    SpellId(6673),
    SpellId(5242),
    SpellId(6192),
    SpellId(11549),
    SpellId(11550),
    SpellId(11551),
    SpellId(25289),
];

/// Demoralizing Shout (Warrior): ranks 1-6
pub const DEMORALIZING_SHOUT_RANKS: &[SpellId] = &[
    SpellId(1160),
    SpellId(6190),
    SpellId(11554),
    SpellId(11555),
    SpellId(11556),
];

/// Faerie Fire (Druid, all forms): the caster chain (770..9907) plus the whole feral chain.
/// Both apply the same armor debuff, so either counts as "already applied".
pub const FAERIE_FIRE_RANKS: &[SpellId] = &[
    SpellId(770),
    SpellId(778),
    SpellId(9749),
    SpellId(9907),
    SpellId(16857), // Faerie Fire (Feral) rank 1
    SpellId(17390), // rank 2
    SpellId(17391), // rank 3
    SpellId(17392), // rank 4
];

/// Serpent Sting (Hunter): ranks 1-9
pub const SERPENT_STING_RANKS: &[SpellId] = &[
    SpellId(1978),
    SpellId(13549),
    SpellId(13550),
    SpellId(13551),
    SpellId(13552),
    SpellId(13553),
    SpellId(13554),
    SpellId(13555),
    SpellId(25295),
];

/// Hunter's Mark: ranks 1-4
pub const HUNTERS_MARK_RANKS: &[SpellId] = &[
    SpellId(1130),
    SpellId(14323),
    SpellId(14324),
    SpellId(14325),
];

/// Moonfire (Druid): ranks 1-10
pub const MOONFIRE_RANKS: &[SpellId] = &[
    SpellId(8921),
    SpellId(8924),
    SpellId(8925),
    SpellId(8926),
    SpellId(8927),
    SpellId(8928),
    SpellId(8929),
    SpellId(9833),
    SpellId(9834),
    SpellId(9835),
];

/// Insect Swarm (Druid): ranks 1-5
pub const INSECT_SWARM_RANKS: &[SpellId] = &[
    SpellId(5570),
    SpellId(24974),
    SpellId(24975),
    SpellId(24976),
    SpellId(24977),
];

/// Rupture (Rogue): ranks 1-6
pub const RUPTURE_RANKS: &[SpellId] = &[
    SpellId(1943),
    SpellId(8639),
    SpellId(8640),
    SpellId(11273),
    SpellId(11274),
    SpellId(11275),
];

/// Slice and Dice (Rogue): ranks 1-2
pub const SLICE_AND_DICE_RANKS: &[SpellId] = &[SpellId(5171), SpellId(6774)];

/// Stealth (Rogue): ranks 1-4.
///
/// Vanish is deliberately absent: 11327/11329 are a different chain ("Vanish"), and the rogue tree
/// checks Stealth to decide whether to *open* stealthed, which Vanish's own aura does not answer.
pub const STEALTH_RANKS: &[SpellId] = &[SpellId(1784), SpellId(1785), SpellId(1786), SpellId(1787)];

/// Bear Form (Druid): Bear Form plus Dire Bear Form.
///
/// `SkillLineAbility.SupercededBySpell` links 5487 -> 9634, so Dire Bear Form is a *rank* of Bear
/// Form as far as `SpellStore::augment_chains` and `highest_known_rank` are concerned — a talented
/// feral asked for Bear Form actually casts Dire Bear Form. Checking only 5487 therefore never sees
/// the form the druid is standing in, and the bear tree re-shifts every GCD. (`vanilla.spell_chain`
/// carries no row for either, which is why only the DBC reveals the link.)
pub const BEAR_FORM_RANKS: &[SpellId] = &[SpellId(5487), SpellId(9634)];

/// Tiger's Fury (Druid): ranks 1-4.
///
/// The four castable ids only; 5218/6794/9847/9848 share the name but are the
/// `SPELL_EFFECT_APPLY_AREA_AURA`-style trigger rows that re-cast them, never learned or seen as an
/// aura. A leveling druid holds a lower rank than the rotation asks for (`highest_known_rank`
/// down-ranks the cast), so the boost gate has to accept any of the four or it re-shifts every
/// tick — Tiger's Fury's cooldown is a single second, so nothing else would stop it.
pub const TIGERS_FURY_RANKS: &[SpellId] =
    &[SpellId(5217), SpellId(6793), SpellId(9845), SpellId(9846)];

/// Rake (Druid): ranks 1-4
pub const RAKE_RANKS: &[SpellId] = &[SpellId(1822), SpellId(1823), SpellId(1824), SpellId(9904)];

/// Rip (Druid): ranks 1-7
pub const RIP_RANKS: &[SpellId] = &[
    SpellId(1079),
    SpellId(9492),
    SpellId(9493),
    SpellId(9752),
    SpellId(9894),
    SpellId(9896),
];

/// Demoralizing Roar (Druid): ranks 1-5
pub const DEMO_ROAR_RANKS: &[SpellId] = &[
    SpellId(99),
    SpellId(1735),
    SpellId(9490),
    SpellId(9747),
    SpellId(9898),
];

/// Immolate (Warlock): ranks 1-8
pub const IMMOLATE_RANKS: &[SpellId] = &[
    SpellId(348),
    SpellId(707),
    SpellId(1094),
    SpellId(2941),
    SpellId(11665),
    SpellId(11667),
    SpellId(11668),
    SpellId(25309),
];

/// Corruption (Warlock): ranks 1-7
pub const CORRUPTION_RANKS: &[SpellId] = &[
    SpellId(172),
    SpellId(6222),
    SpellId(6223),
    SpellId(7648),
    SpellId(11671),
    SpellId(11672),
    SpellId(25311),
];

/// Curse of Agony (Warlock): ranks 1-6
pub const CURSE_OF_AGONY_RANKS: &[SpellId] = &[
    SpellId(980),
    SpellId(1014),
    SpellId(6217),
    SpellId(11711),
    SpellId(11712),
    SpellId(11713),
];

/// Curse of the Elements (Warlock): ranks 1-3
pub const CURSE_OF_ELEMENTS_RANKS: &[SpellId] = &[SpellId(1490), SpellId(11721), SpellId(11722)];

/// Flame Shock (Shaman): ranks 1-6
pub const FLAME_SHOCK_RANKS: &[SpellId] = &[
    SpellId(8050),
    SpellId(8052),
    SpellId(8053),
    SpellId(10447),
    SpellId(10448),
    SpellId(29228),
];

// ── Group buff rank tables ──────────────────────────────────────────────
// Used by the maintenance buff system so that any rank of a buff counts
// as "already present" and prevents infinite rebuffing.

/// Mark of the Wild (Druid): ranks 1-7
/// Thorns, ranks 1–6.
pub const THORNS_RANKS: &[SpellId] = &[
    SpellId(467),
    SpellId(782),
    SpellId(1075),
    SpellId(8914),
    SpellId(9756),
    SpellId(9910),
];

pub const MARK_OF_THE_WILD_RANKS: &[SpellId] = &[
    SpellId(1126),
    SpellId(5232),
    SpellId(6756),
    SpellId(5234),
    SpellId(8907),
    SpellId(9884),
    SpellId(9885),
];

/// Power Word: Fortitude (Priest): ranks 1-6, plus both ranks of Prayer of Fortitude — the group
/// version applies the same buff, so either counts as "already buffed".
pub const PW_FORTITUDE_RANKS: &[SpellId] = &[
    SpellId(1243),
    SpellId(1244),
    SpellId(1245),
    SpellId(2791),
    SpellId(10937),
    SpellId(10938),
    SpellId(21562), // Prayer of Fortitude rank 1
    SpellId(21564), // Prayer of Fortitude rank 2
];

/// Inner Fire (Priest): ranks 1-6
pub const INNER_FIRE_RANKS: &[SpellId] = &[
    SpellId(588),
    SpellId(7128),
    SpellId(602),
    SpellId(1006),
    SpellId(10951),
    SpellId(10952),
];

/// Power Word: Shield (Priest): ranks 1-10
pub const POWER_WORD_SHIELD_RANKS: &[SpellId] = &[
    SpellId(17),
    SpellId(592),
    SpellId(600),
    SpellId(3747),
    SpellId(6065),
    SpellId(6066),
    SpellId(10898),
    SpellId(10899),
    SpellId(10900),
    SpellId(10901),
];

/// Aspect of the Hawk (Hunter): ranks 1-7
pub const ASPECT_OF_THE_HAWK_RANKS: &[SpellId] = &[
    SpellId(13165),
    SpellId(14318),
    SpellId(14319),
    SpellId(14320),
    SpellId(14321),
    SpellId(14322),
    SpellId(25296),
];

/// Arcane Intellect (Mage): ranks 1-5 + Arcane Brilliance rank 1
pub const ARCANE_INTELLECT_RANKS: &[SpellId] = &[
    SpellId(1459),
    SpellId(1460),
    SpellId(1461),
    SpellId(10156),
    SpellId(10157),
    SpellId(23028), // Arcane Brilliance
];

/// Demon Armor (Warlock): ranks 1-5 + Demon Skin ranks 1-2
pub const DEMON_ARMOR_RANKS: &[SpellId] = &[
    SpellId(687),   // Demon Skin rank 1
    SpellId(696),   // Demon Skin rank 2
    SpellId(706),   // Demon Armor rank 1
    SpellId(1086),  // rank 2
    SpellId(11733), // rank 3
    SpellId(11734), // rank 4
    SpellId(11735), // rank 5
];

/// Ice Armor ranks (Mage, learned from 30) plus Mage Armor ranks. Ice Armor is its own spell
/// chain, so the Frost Armor entry never upgrades to it: the buff list casts it first and, when the
/// mage knows it, it replaces Frost Armor. It stands down while Ice or Mage Armor is up, so it
/// never overwrites a Mage Armor the mage (or its owner) chose.
pub const ICE_OR_MAGE_ARMOR_RANKS: &[SpellId] = &[
    SpellId(7302),
    SpellId(7320),
    SpellId(10219),
    SpellId(10220),
    SpellId(6117),
    SpellId(22782),
    SpellId(22783),
];

/// Mage armor self-buffs — Frost Armor + Ice Armor + Mage Armor ranks. Used to
/// check whether the mage already has ANY armor up before recasting Frost Armor.
pub const MAGE_ARMOR_RANKS: &[SpellId] = &[
    // Frost Armor
    SpellId(168),
    SpellId(7300),
    SpellId(7301),
    // Ice Armor (replaces Frost Armor at higher level)
    SpellId(7302),
    SpellId(7320),
    SpellId(10219),
    SpellId(10220),
    // Mage Armor
    SpellId(6117),
    SpellId(22782),
    SpellId(22783),
];

/// Frost Nova (Mage): the root aura, ranks 1-4.
///
/// Vanilla Frost Nova applies its root under the *rank's own* spell id, so "is the target frozen"
/// has to test all four. Checking only rank 1 (122) leaves a mage who has trained rank 2+ unable to
/// see its own root — it never blinks out, never kites, and never fires Cone of Cold off the nova.
pub const FROST_NOVA_RANKS: &[SpellId] =
    &[SpellId(122), SpellId(865), SpellId(6131), SpellId(10230)];

/// Lightning Shield (Shaman): ranks 1-7
pub const LIGHTNING_SHIELD_RANKS: &[SpellId] = &[
    SpellId(324),
    SpellId(325),
    SpellId(905),
    SpellId(945),
    SpellId(8134),
    SpellId(10431),
    SpellId(10432),
];

/// Blessing of Might (Paladin): ranks 1-7
pub const BLESSING_OF_MIGHT_RANKS: &[SpellId] = &[
    SpellId(19740),
    SpellId(19834),
    SpellId(19835),
    SpellId(19836),
    SpellId(19837),
    SpellId(19838),
    SpellId(25291),
];

/// Every self-castable paladin blessing a bot keeps up (Might, Wisdom, Kings ranks). A paladin
/// target holds one blessing per caster, so a fallback blessing entry checks this whole list:
/// it only fires when the target carries none of them, and never overwrites the preferred one.
pub const ANY_BLESSING_RANKS: &[SpellId] = &[
    SpellId(19740),
    SpellId(19834),
    SpellId(19835),
    SpellId(19836),
    SpellId(19837),
    SpellId(19838),
    SpellId(25291),
    SpellId(19742),
    SpellId(19850),
    SpellId(19852),
    SpellId(19853),
    SpellId(19854),
    SpellId(25290),
    SpellId(20217),
];

/// Blessing of Wisdom (Paladin): ranks 1-6
pub const BLESSING_OF_WISDOM_RANKS: &[SpellId] = &[
    SpellId(19742),
    SpellId(19850),
    SpellId(19852),
    SpellId(19853),
    SpellId(19854),
    SpellId(25290),
];

/// Blessing of Kings (Paladin): rank 1
pub const BLESSING_OF_KINGS_RANKS: &[SpellId] = &[SpellId(20217)];

/// Devotion Aura (Paladin): ranks 1-7
pub const DEVOTION_AURA_RANKS: &[SpellId] = &[
    SpellId(465),
    SpellId(10290),
    SpellId(643),
    SpellId(10291),
    SpellId(1032),
    SpellId(10292),
    SpellId(10293),
];

/// Retribution Aura (Paladin): ranks 1-5
pub const RETRIBUTION_AURA_RANKS: &[SpellId] = &[
    SpellId(7294),
    SpellId(10298),
    SpellId(10299),
    SpellId(10300),
    SpellId(10301),
];

// ── Snare spells (the `snare target` value's class triggers) ──────────────
// Player ranks only (creature/item copies excluded); used to detect an existing snare so the bot
// doesn't waste a GCD re-applying it. The highest id in each array is the spell the bot casts.

/// Concussive Shot (Hunter): single vanilla rank.
pub const CONCUSSIVE_SHOT_RANKS: &[SpellId] = &[SpellId(5116)];

/// Entangling Roots (Druid): ranks 1-6.
pub const ENTANGLING_ROOTS_RANKS: &[SpellId] = &[
    SpellId(339),
    SpellId(1062),
    SpellId(5195),
    SpellId(5196),
    SpellId(9852),
    SpellId(9853),
];

/// Hammer of Justice (Paladin): ranks 1-4 (a stun, used as the paladin snare trigger).
pub const HAMMER_OF_JUSTICE_RANKS: &[SpellId] =
    &[SpellId(853), SpellId(5588), SpellId(5589), SpellId(10308)];

/// Curse of Exhaustion (Warlock): single vanilla rank (an Affliction talent).
pub const CURSE_OF_EXHAUSTION_RANKS: &[SpellId] = &[SpellId(18223)];

/// Frost Shock (Shaman): ranks 1-4. upstream: `FrostShockSnareTrigger` (ShamanTriggers.h).
pub const FROST_SHOCK_RANKS: &[SpellId] =
    &[SpellId(8056), SpellId(8058), SpellId(10472), SpellId(10473)];

// The fleeing-mob snares upstream has no trigger for (design §16 D40): each the class's own way to
// keep a runner from fetching the room behind it.

/// Hamstring (Warrior): ranks 1-3.
pub const HAMSTRING_RANKS: &[SpellId] = &[SpellId(1715), SpellId(7372), SpellId(7373)];

/// Frostbolt (Mage): ranks 1-11 — its chill slows the runner.
pub const FROSTBOLT_RANKS: &[SpellId] = &[
    SpellId(116),
    SpellId(205),
    SpellId(837),
    SpellId(7322),
    SpellId(8406),
    SpellId(8407),
    SpellId(8408),
    SpellId(10179),
    SpellId(10180),
    SpellId(10181),
    SpellId(25304),
];

/// Gouge (Rogue): ranks 1-5 — an incapacitate that stops the run.
pub const GOUGE_RANKS: &[SpellId] = &[
    SpellId(1776),
    SpellId(1777),
    SpellId(8629),
    SpellId(11285),
    SpellId(11286),
];

/// Mind Flay (Priest): ranks 1-6 — the channel slows the runner.
pub const MIND_FLAY_RANKS: &[SpellId] = &[
    SpellId(15407),
    SpellId(17311),
    SpellId(17312),
    SpellId(17313),
    SpellId(17314),
    SpellId(18807),
];

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::MockWorld;

    #[test]
    fn has_any_rank_returns_false_when_no_aura() {
        let iface = MockWorld::default();
        assert!(!has_any_rank(&iface, 1, REND_RANKS));
    }
}
