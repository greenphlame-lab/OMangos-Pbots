/// Spell ID constants for Classic (Vanilla) `WoW`.
///
/// IDs are for the highest rank available at level 60 cap unless noted.
///
/// Every id here is checked against the live `vanilla.spell_template` by
/// `tests/spell_ids_live_schema.rs`
/// (`the_class_tree_spell_id_table_decodes_against_the_live_schema`, run by `just check-db`).
/// Three failure modes that shipped silently before that guard existed, and that a new id must
/// avoid:
///
/// * **A TBC id.** `vanilla.spell_template` is generated from the 1.12.1 DBC, so a Burning Crusade
///   rank simply is not there and every cast of it fails `knows_spell`.
/// * **The trainer's teaching half.** Every trainable rank has a *second* row whose `effect1` is
///   `SPELL_EFFECT_LEARN_SPELL` (36) and whose `effecttriggerspell1` is the castable rank; the
///   trainer teaches the former, the player casts the latter. `npc_trainer.spell` is therefore
///   never the id a rotation wants (Maul rank 7 is 9881, not the trainer's 9883).
/// * **The shapeshift-locked half.** A few abilities split into a castable spell and an effect
///   spell gated behind a form (`stances`): Vanish is cast as 1856/1857 and *applies* 11327/11329,
///   which carry the stealth-form mask and can never be cast from the open.
///
/// Down-ranking is handled at cast time by `engine::bt::cast` via `highest_known_rank`, so naming
/// the level-60 rank here costs a low-level bot nothing — as long as the id really is a rank of
/// the intended chain. That includes the top ranks patch 1.10 added (Heroic Strike 9 = 25286,
/// Battle Shout 7 = 25289, Revenge 6 = 25288, Eviscerate 9 = 31016, Backstab 9 = 25300, Ferocious
/// Bite 5 = 31018): `vanilla.npc_trainer` carries no row for them, so no bot ever *learns* them,
/// but `SkillLineAbility.dbc` does carry the `SupercededBySpell` link from the rank below, which
/// `SpellStore::augment_chains` folds in — so `highest_known_rank` resolves them down to the rank
/// the bot trained.
use playerbot_world::SpellId;

// ── Ranged weapon (any class) ────────────────────────────────────────────

/// The ranged-slot attacks every class with the matching weapon skill fires: the non-hunter shoot
/// spells and the wand. upstream: `PullStrategy::GetSpellName`'s `"shoot"` family.
pub mod ranged {
    use super::SpellId;

    pub const SHOOT_BOW: SpellId = SpellId(2480);
    pub const SHOOT_GUN: SpellId = SpellId(7918);
    pub const SHOOT_CROSSBOW: SpellId = SpellId(7919);
    pub const THROW: SpellId = SpellId(2764);
    pub const SHOOT: SpellId = SpellId(5019); // the wand
}

// ── Warrior ──────────────────────────────────────────────────────────────

pub mod warrior {
    use super::SpellId;

    // Stances (spell IDs)
    pub const BATTLE_STANCE: SpellId = SpellId(2457);
    pub const BERSERKER_STANCE: SpellId = SpellId(2458);
    pub const DEFENSIVE_STANCE: SpellId = SpellId(71);

    // Shapeshift form IDs (MockUnit.shapeshift_form, not spell IDs)
    pub const FORM_BATTLE_STANCE: u8 = 17;
    pub const FORM_DEFENSIVE_STANCE: u8 = 18;
    pub const FORM_BERSERKER_STANCE: u8 = 19;

    // Shouts
    pub const BATTLE_SHOUT: SpellId = SpellId(25289); // rank 7
    pub const DEMORALIZING_SHOUT: SpellId = SpellId(11556); // rank 5
    pub const INTIMIDATING_SHOUT: SpellId = SpellId(5246);

    // Arms — general
    pub const HEROIC_STRIKE: SpellId = SpellId(25286); // rank 9
    pub const REND: SpellId = SpellId(11574); // rank 7
    pub const THUNDER_CLAP: SpellId = SpellId(11581); // rank 6
    pub const HAMSTRING: SpellId = SpellId(7373); // rank 3
    pub const OVERPOWER: SpellId = SpellId(11585); // rank 4
    pub const MOCKING_BLOW: SpellId = SpellId(20560); // rank 5

    // Arms talents
    pub const CHARGE: SpellId = SpellId(11578); // rank 3 (8-25 yd range, Battle Stance)
    pub const MORTAL_STRIKE: SpellId = SpellId(21553); // rank 4
    pub const SWEEPING_STRIKES: SpellId = SpellId(12292);
    pub const DEATH_WISH: SpellId = SpellId(12328);
    pub const RETALIATION: SpellId = SpellId(20230);
    pub const RECKLESSNESS: SpellId = SpellId(1719);

    // Fury — general
    pub const BLOODTHIRST: SpellId = SpellId(23894); // rank 4 (talent, level 40+)
    pub const WHIRLWIND: SpellId = SpellId(1680);
    pub const CLEAVE: SpellId = SpellId(20569); // rank 5
    pub const EXECUTE: SpellId = SpellId(20662); // rank 5  (target < 20% HP)
    pub const INTERCEPT: SpellId = SpellId(20617); // rank 3 (Berserker Stance)
    pub const SLAM: SpellId = SpellId(11605); // rank 4
    pub const BERSERKER_RAGE: SpellId = SpellId(18499);

    // Protection
    pub const SHIELD_WALL: SpellId = SpellId(871); // 30% damage reduction, 30s (talent)
    pub const LAST_STAND: SpellId = SpellId(12975); // +30% max HP for 20s (talent)
    pub const SHIELD_BASH: SpellId = SpellId(1672); // rank 3
    pub const SHIELD_BLOCK: SpellId = SpellId(2565);
    pub const SUNDER_ARMOR: SpellId = SpellId(11597); // rank 5
    pub const REVENGE: SpellId = SpellId(25288); // rank 6
    pub const SHIELD_SLAM: SpellId = SpellId(23925); // rank 4 (talent)
    pub const TAUNT: SpellId = SpellId(355);
    pub const BLOODRAGE: SpellId = SpellId(2687);
    pub const DISARM: SpellId = SpellId(676);
    pub const CONCUSSION_BLOW: SpellId = SpellId(12809); // Protection talent

    // Interrupts / utility
    pub const PUMMEL: SpellId = SpellId(6554); // rank 2 (Berserker Stance)
}

// ── Paladin ───────────────────────────────────────────────────────────────

pub mod paladin {
    use super::SpellId;

    pub const HOLY_SHOCK: SpellId = SpellId(20930); // rank 3
    pub const FLASH_OF_LIGHT: SpellId = SpellId(19943); // rank 6
    pub const HOLY_LIGHT: SpellId = SpellId(25292); // rank 9
    pub const DIVINE_SHIELD: SpellId = SpellId(1020); // rank 2
    pub const LAY_ON_HANDS: SpellId = SpellId(10310); // rank 3
    pub const HAMMER_OF_JUSTICE: SpellId = SpellId(10308); // rank 4
    pub const HAMMER_OF_WRATH: SpellId = SpellId(24239); // rank 3 (target < 20% HP)
    pub const SEAL_OF_RIGHTEOUSNESS: SpellId = SpellId(20293); // rank 8
    pub const SEAL_OF_COMMAND: SpellId = SpellId(20920); // rank 5
    pub const JUDGEMENT: SpellId = SpellId(20271);
    pub const CONSECRATION: SpellId = SpellId(20924); // rank 5
    pub const HOLY_WRATH: SpellId = SpellId(10318); // rank 2
    pub const BLESSING_OF_MIGHT: SpellId = SpellId(25291); // rank 7
    pub const BLESSING_OF_WISDOM: SpellId = SpellId(25290); // rank 6
    pub const BLESSING_OF_KINGS: SpellId = SpellId(20217);
    pub const BLESSING_OF_FREEDOM: SpellId = SpellId(1044); // removes movement-impairing effects
    pub const BLESSING_OF_PROTECTION: SpellId = SpellId(10278); // rank 3
    pub const FORBEARANCE: SpellId = SpellId(25771); // blocks re-casting BoP/Divine Shield/Protection
    pub const DIVINE_FAVOR: SpellId = SpellId(20216);
    pub const EXORCISM: SpellId = SpellId(10314); // rank 6
    pub const RETRIBUTION_AURA: SpellId = SpellId(10301); // rank 5
    pub const DEVOTION_AURA: SpellId = SpellId(10293); // rank 7
}

// ── Priest ────────────────────────────────────────────────────────────────

pub mod priest {
    use super::SpellId;

    pub const FLASH_HEAL: SpellId = SpellId(10917); // rank 7
    pub const GREATER_HEAL: SpellId = SpellId(25314); // rank 5
    pub const HEAL: SpellId = SpellId(6064); // rank 4
    pub const LESSER_HEAL: SpellId = SpellId(2053); // rank 3
    pub const SMITE: SpellId = SpellId(10934); // rank 8
    pub const HOLY_FIRE: SpellId = SpellId(15261); // rank 8
    pub const RENEW: SpellId = SpellId(25315); // rank 10
    pub const PRAYER_OF_HEALING: SpellId = SpellId(25316); // rank 5
    pub const POWER_WORD_SHIELD: SpellId = SpellId(10901); // rank 10
    pub const INNER_FIRE: SpellId = SpellId(10952); // rank 6
    pub const DIVINE_SPIRIT: SpellId = SpellId(27841); // rank 4
    pub const POWER_WORD_FORTITUDE: SpellId = SpellId(10938); // rank 6
    pub const SHADOW_WORD_PAIN: SpellId = SpellId(10894); // rank 8
    pub const MIND_BLAST: SpellId = SpellId(10947); // rank 9
    pub const MIND_FLAY: SpellId = SpellId(18807); // rank 6
    pub const VAMPIRIC_EMBRACE: SpellId = SpellId(15286);
    pub const DEVOURING_PLAGUE: SpellId = SpellId(19280); // rank 6 (undead only in vanilla)
    pub const DISPEL_MAGIC: SpellId = SpellId(988);
    pub const FADE: SpellId = SpellId(10942); // rank 6
    pub const PSYCHIC_SCREAM: SpellId = SpellId(10890); // rank 4
    pub const HOLY_NOVA: SpellId = SpellId(27801); // rank 6
    pub const SHADOWFORM: SpellId = SpellId(15473);
    pub const RESURRECTION: SpellId = SpellId(20770); // rank 5
    pub const INNER_FOCUS: SpellId = SpellId(14751);
    pub const FEAR_WARD: SpellId = SpellId(6346); // dwarf-priest racial (single rank), anti-fear
}

// ── Druid ─────────────────────────────────────────────────────────────────

pub mod druid {
    use super::SpellId;

    pub const REJUVENATION: SpellId = SpellId(25299); // rank 11
    pub const REGROWTH: SpellId = SpellId(9858); // rank 9
    pub const HEALING_TOUCH: SpellId = SpellId(25297); // rank 11
    pub const NOURISH: SpellId = SpellId(50464); // (wotlk only)
    pub const WILD_GROWTH: SpellId = SpellId(48438); // (wotlk only)
    pub const LIFEBLOOM: SpellId = SpellId(33763); // (tbc only)
    pub const TRANQUILITY: SpellId = SpellId(9863); // rank 4
    pub const INNERVATE: SpellId = SpellId(29166);
    pub const BARKSKIN: SpellId = SpellId(22812);
    pub const MOONFIRE: SpellId = SpellId(9835); // rank 10
    pub const STARFIRE: SpellId = SpellId(25298); // rank 7
    pub const WRATH: SpellId = SpellId(9912); // rank 8
    pub const INSECT_SWARM: SpellId = SpellId(24977); // rank 5
    pub const SHRED: SpellId = SpellId(9830); // rank 5 (Cat)
    pub const MANGLE_CAT: SpellId = SpellId(33876); // (tbc)
    pub const RAKE: SpellId = SpellId(9904); // rank 4 (Cat)
    pub const RIP: SpellId = SpellId(9896); // rank 6 (Cat finisher)
    pub const FEROCIOUS_BITE: SpellId = SpellId(31018); // rank 5 (Cat finisher)
    pub const MAUL: SpellId = SpellId(9881); // rank 7 (Bear/Dire Bear — `stances` 144)
    pub const SWIPE_BEAR: SpellId = SpellId(9908); // rank 5 (Bear/Dire Bear — `stances` 144)
    pub const DEMORALIZING_ROAR: SpellId = SpellId(9898); // rank 5 (Bear/Dire Bear — `stances` 144)
    pub const FAERIE_FIRE: SpellId = SpellId(9907); // rank 4
    pub const FAERIE_FIRE_FERAL: SpellId = SpellId(17392); // rank 4 (Bear/Cat form)
    pub const CLAW: SpellId = SpellId(9850); // rank 5 (Cat)
    pub const CAT_FORM: SpellId = SpellId(768);
    pub const BEAR_FORM: SpellId = SpellId(5487);
    pub const DIRE_BEAR_FORM: SpellId = SpellId(9634);
    pub const TRAVEL_FORM: SpellId = SpellId(783);
    pub const AQUATIC_FORM: SpellId = SpellId(1066);
    pub const NATURE_SWIFTNESS: SpellId = SpellId(17116);
    pub const TIGERS_FURY: SpellId = SpellId(9846); // rank 4
    pub const HURRICANE: SpellId = SpellId(17402); // rank 3
}

// ── Hunter ────────────────────────────────────────────────────────────────

pub mod hunter {
    use super::SpellId;

    pub const AUTO_SHOT: SpellId = SpellId(75);
    pub const ARCANE_SHOT: SpellId = SpellId(14287); // rank 8
    pub const SERPENT_STING: SpellId = SpellId(25295); // rank 9
    pub const AIMED_SHOT: SpellId = SpellId(20904); // rank 6
    pub const MULTI_SHOT: SpellId = SpellId(25294); // rank 5
    pub const VOLLEY: SpellId = SpellId(14295); // rank 3
    pub const HUNTERS_MARK: SpellId = SpellId(14325); // rank 4
    pub const RAPTOR_STRIKE: SpellId = SpellId(14266); // rank 8
    pub const DISENGAGE: SpellId = SpellId(14273); // rank 3
    pub const FEIGN_DEATH: SpellId = SpellId(5384);
    pub const ASPECT_OF_THE_HAWK: SpellId = SpellId(25296); // rank 7
    pub const ASPECT_OF_THE_MONKEY: SpellId = SpellId(13163);
    pub const ASPECT_OF_THE_CHEETAH: SpellId = SpellId(5118);
    pub const EXPLOSIVE_TRAP: SpellId = SpellId(14317); // rank 3
    pub const FREEZING_TRAP: SpellId = SpellId(14311); // rank 3
    pub const IMMOLATION_TRAP: SpellId = SpellId(14305); // rank 5
    pub const WING_CLIP: SpellId = SpellId(14268); // rank 3
    pub const SCATTER_SHOT: SpellId = SpellId(19503);
    pub const BESTIAL_WRATH: SpellId = SpellId(19574);
    pub const RAPID_FIRE: SpellId = SpellId(3045);
    pub const MEND_PET: SpellId = SpellId(13544); // rank 7 (channeled HoT on pet)
}

// ── Mage ─────────────────────────────────────────────────────────────────

pub mod mage {
    use super::SpellId;

    pub const FIREBALL: SpellId = SpellId(25306); // rank 12
    pub const FIRE_BLAST: SpellId = SpellId(10199); // rank 7
    pub const SCORCH: SpellId = SpellId(10207); // rank 7
    pub const FLAMESTRIKE: SpellId = SpellId(10216); // rank 6
    pub const BLAST_WAVE: SpellId = SpellId(13021); // rank 5
    pub const PYROBLAST: SpellId = SpellId(18809); // rank 8
    pub const FROSTBOLT: SpellId = SpellId(25304); // rank 11
    pub const FROST_NOVA: SpellId = SpellId(10230); // rank 4
    pub const ICE_BLOCK: SpellId = SpellId(11958);
    pub const COLD_SNAP: SpellId = SpellId(12472);
    pub const ARCANE_MISSILES: SpellId = SpellId(25345); // rank 8
    pub const ARCANE_EXPLOSION: SpellId = SpellId(10202); // rank 6
    pub const BLIZZARD: SpellId = SpellId(10187); // rank 6
    pub const CONE_OF_COLD: SpellId = SpellId(10161); // rank 5
    pub const COUNTERSPELL: SpellId = SpellId(2139);
    pub const POLYMORPH: SpellId = SpellId(12826); // rank 4
    pub const BLINK: SpellId = SpellId(1953);
    pub const EVOCATION: SpellId = SpellId(12051);
    pub const ARCANE_INTELLECT: SpellId = SpellId(10157); // rank 5
    pub const ARCANE_BRILLIANCE: SpellId = SpellId(23028);
    pub const FROST_ARMOR: SpellId = SpellId(7301); // rank 3 (downranks to 168)
    pub const ICE_ARMOR: SpellId = SpellId(10220); // rank 4 (downranks to 7302, learned at 30)
    // Burst cooldowns (BOOST combat order)
    pub const COMBUSTION: SpellId = SpellId(11129);
    pub const ARCANE_POWER: SpellId = SpellId(12042);
    pub const PRESENCE_OF_MIND: SpellId = SpellId(12043);

    // Conjure spells (highest rank first — knows_spell checks exact rank).
    // Conjure Food ranks: 587, 597, 990, 6129, 10144, 10145, 28612
    pub const CONJURE_FOOD: &[SpellId] = &[
        SpellId(28612),
        SpellId(10145),
        SpellId(10144),
        SpellId(6129),
        SpellId(990),
        SpellId(597),
        SpellId(587),
    ];
    // Conjure Water ranks: 5504, 5505, 5506, 6127, 10138, 10139, 10140
    pub const CONJURE_WATER: &[SpellId] = &[
        SpellId(10140),
        SpellId(10139),
        SpellId(10138),
        SpellId(6127),
        SpellId(5506),
        SpellId(5505),
        SpellId(5504),
    ];

    // Conjure Mana <Gem> ranks (Agate 759 / Jade 3552 / Citrine 10053 / Ruby 10054), highest first.
    pub const CONJURE_MANA_GEM: &[SpellId] =
        &[SpellId(10054), SpellId(10053), SpellId(3552), SpellId(759)];
    // The conjured mana-gem item ids (Ruby 8008 / Citrine 8007 / Jade 5513 / Agate 5514), highest
    // first — used to detect whether the mage already carries a gem and to consume the best one.
    pub const MANA_GEM_ITEMS: &[u32] = &[8008, 8007, 5513, 5514];

    // Conjured food / water item ids (all ranks) — what `Conjure Food`/`Conjure Water` create and
    // what the mage shares with hungry/thirsty party members.
    pub const CONJURED_FOOD_ITEMS: &[u32] = &[8076, 8075, 1487, 1114, 1113, 5349];
    pub const CONJURED_WATER_ITEMS: &[u32] = &[8079, 8078, 8077, 3772, 2136, 2288, 5350];
}

// ── Rogue ─────────────────────────────────────────────────────────────────

pub mod rogue {
    use super::SpellId;

    pub const SINISTER_STRIKE: SpellId = SpellId(11294); // rank 8
    pub const BACKSTAB: SpellId = SpellId(25300); // rank 9
    pub const HEMORRHAGE: SpellId = SpellId(17348); // rank 3
    pub const EVISCERATE: SpellId = SpellId(31016); // rank 9
    pub const SLICE_AND_DICE: SpellId = SpellId(6774); // rank 2
    pub const RUPTURE: SpellId = SpellId(11275); // rank 6
    pub const EXPOSE_ARMOR: SpellId = SpellId(11198); // rank 5
    pub const GARROTE: SpellId = SpellId(11290); // rank 6
    pub const AMBUSH: SpellId = SpellId(11269); // rank 6
    pub const STEALTH: SpellId = SpellId(1787);
    pub const SPRINT: SpellId = SpellId(11305); // rank 3
    pub const EVASION: SpellId = SpellId(5277);
    pub const BLIND: SpellId = SpellId(2094);
    pub const KIDNEY_SHOT: SpellId = SpellId(8643); // rank 2
    pub const GOUGE: SpellId = SpellId(11286); // rank 5
    /// Rank 2. The castable half: 1856/1857 are what the rogue presses, and they *apply*
    /// 11327/11329, which carry the stealth-form `stances` mask and cannot be cast from the open.
    pub const VANISH: SpellId = SpellId(1857);
    pub const KICK: SpellId = SpellId(1769); // rank 4
    pub const COLD_BLOOD: SpellId = SpellId(14177);
    pub const ADRENALINE_RUSH: SpellId = SpellId(13750);
    pub const BLADE_FLURRY: SpellId = SpellId(13877);
}

// ── Shaman ────────────────────────────────────────────────────────────────

pub mod shaman {
    use super::SpellId;

    pub const LIGHTNING_BOLT: SpellId = SpellId(15208); // rank 10
    pub const CHAIN_LIGHTNING: SpellId = SpellId(10605); // rank 4
    pub const LIGHTNING_SHIELD: SpellId = SpellId(10432); // rank 7
    pub const FLAME_SHOCK: SpellId = SpellId(29228); // rank 6
    pub const EARTH_SHOCK: SpellId = SpellId(10414); // rank 7
    pub const FROST_SHOCK: SpellId = SpellId(10473); // rank 4
    pub const HEALING_WAVE: SpellId = SpellId(25357); // rank 10
    pub const LESSER_HEALING_WAVE: SpellId = SpellId(10468); // rank 6
    pub const CHAIN_HEAL: SpellId = SpellId(10623); // rank 3
    pub const NATURE_SWIFTNESS: SpellId = SpellId(16188);
    pub const GRACE_OF_AIR_TOTEM: SpellId = SpellId(25359); // rank 3
    pub const STRENGTH_OF_EARTH_TOTEM: SpellId = SpellId(25361); // rank 5
    pub const WINDFURY_TOTEM: SpellId = SpellId(10614); // rank 3
    pub const MANA_SPRING_TOTEM: SpellId = SpellId(10497); // rank 4
    pub const FIRE_RESISTANCE_TOTEM: SpellId = SpellId(10538); // rank 3
    pub const STONESKIN_TOTEM: SpellId = SpellId(10408); // rank 6
    pub const EARTHBIND_TOTEM: SpellId = SpellId(2484);
    pub const FLAMETONGUE_TOTEM: SpellId = SpellId(16387); // rank 4
    pub const STORMSTRIKE: SpellId = SpellId(17364);
    pub const PURGE: SpellId = SpellId(8012); // rank 2
    pub const ELEMENTAL_MASTERY: SpellId = SpellId(16166);
}

// ── Warlock ───────────────────────────────────────────────────────────────

pub mod warlock {
    use super::SpellId;

    pub const SHADOW_BOLT: SpellId = SpellId(25307); // rank 10
    pub const IMMOLATE: SpellId = SpellId(25309); // rank 8
    pub const CORRUPTION: SpellId = SpellId(25311); // rank 7
    pub const CURSE_OF_AGONY: SpellId = SpellId(11713); // rank 6
    pub const CURSE_OF_ELEMENTS: SpellId = SpellId(11722); // rank 3 (the vanilla cap)
    pub const CURSE_OF_WEAKNESS: SpellId = SpellId(11708); // rank 6
    pub const CURSE_OF_TONGUES: SpellId = SpellId(11719); // rank 2
    pub const DRAIN_LIFE: SpellId = SpellId(11700); // rank 6
    pub const DRAIN_SOUL: SpellId = SpellId(11675); // rank 4
    pub const LIFE_TAP: SpellId = SpellId(11689); // rank 6
    pub const DARK_PACT: SpellId = SpellId(18938); // rank 3
    pub const FEAR: SpellId = SpellId(6215); // rank 3
    pub const HOWL_OF_TERROR: SpellId = SpellId(17928); // rank 2
    pub const DEATH_COIL: SpellId = SpellId(17926); // rank 3
    pub const CONFLAGRATE: SpellId = SpellId(18932); // rank 4 (talent)
    pub const SHADOWBURN: SpellId = SpellId(18871); // rank 6 (talent)
    pub const UNSTABLE_AFFLICTION: SpellId = SpellId(31117); // (tbc talent)
    pub const RAIN_OF_FIRE: SpellId = SpellId(11678); // rank 4
    pub const HELLFIRE: SpellId = SpellId(11684); // rank 3
    pub const SOUL_FIRE: SpellId = SpellId(17924); // rank 2
    pub const BANISH: SpellId = SpellId(18647); // rank 2
    pub const HEALTH_FUNNEL: SpellId = SpellId(11695); // rank 7
    pub const SUMMON_IMP: SpellId = SpellId(688);
    pub const SUMMON_VOIDWALKER: SpellId = SpellId(697);
    pub const SUMMON_SUCCUBUS: SpellId = SpellId(712);
    pub const SUMMON_FELHUNTER: SpellId = SpellId(691);
    pub const DEMON_ARMOR: SpellId = SpellId(11735); // rank 5

    // Create Soulstone ranks (Minor 693 / Lesser 20752 / 20755 / Greater 20756 / Major 20757),
    // highest first — the learnable spell that makes the soulstone item.
    pub const CREATE_SOULSTONE: &[SpellId] = &[
        SpellId(20757),
        SpellId(20756),
        SpellId(20755),
        SpellId(20752),
        SpellId(693),
    ];
    // The conjured soulstone item ids (Major 16896 / Greater 16895 / 16893 / Lesser 16892 /
    // Minor 5232), highest first — detect whether one is carried, and use the best on an ally.
    pub const SOULSTONE_ITEMS: &[u32] = &[16896, 16895, 16893, 16892, 5232];
    // The "Soulstone Resurrection" buff auras (all ranks) — an ally already carrying one is skipped.
    pub const SOULSTONE_RES_AURAS: &[SpellId] = &[
        SpellId(20707),
        SpellId(20762),
        SpellId(20763),
        SpellId(20764),
        SpellId(20765),
    ];
}

// ── Death Knight (WotLK only) ─────────────────────────────────────────────

#[cfg(feature = "wotlk")]
pub mod deathknight {
    use super::SpellId;

    pub const DEATH_STRIKE: SpellId = SpellId(49924); // rank 4
    pub const DEATH_COIL: SpellId = SpellId(49895); // rank 4
    pub const ICY_TOUCH: SpellId = SpellId(49909); // rank 4
    pub const PLAGUE_STRIKE: SpellId = SpellId(49921); // rank 4
    pub const OBLITERATE: SpellId = SpellId(51425); // rank 4
    pub const HOWLING_BLAST: SpellId = SpellId(51411); // rank 3
    pub const FROST_STRIKE: SpellId = SpellId(55268); // rank 5
    pub const BLOOD_STRIKE: SpellId = SpellId(49930); // rank 5
    pub const HEART_STRIKE: SpellId = SpellId(55262); // rank 5
    pub const RUNE_STRIKE: SpellId = SpellId(56815);
    pub const DARK_COMMAND: SpellId = SpellId(56222); // taunt
    pub const DEATH_GRIP: SpellId = SpellId(49576);
    pub const CHAINS_OF_ICE: SpellId = SpellId(45524);
    pub const BLOOD_BOIL: SpellId = SpellId(48721); // rank 3
    pub const DEATH_AND_DECAY: SpellId = SpellId(49938); // rank 4
    pub const ANTI_MAGIC_SHELL: SpellId = SpellId(48707);
    pub const DANCING_RUNE_WEAPON: SpellId = SpellId(49028);
    pub const BONE_SHIELD: SpellId = SpellId(49222);
}
