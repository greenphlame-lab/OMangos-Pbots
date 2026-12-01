//! Multi-tick tests for a healing-spec bot alone in the world: it heals itself when it needs to and
//! otherwise kills its mob (the healer specs' `offdps`), running the REAL per-bot [`tick`] against a
//! [`MockWorld`] whose mob takes damage from the bot's damage casts and hits back.
//!
//! The live capture this pins: a level-12 holy priest's tree held no damage spell at all and no
//! heal it knew (Flash Heal is learned at 20, Greater Heal at 40), so it left a Mine Spider at 98%
//! and a wolf at 85% and died at full mana without casting once.

use playerbot_world::{BotAuraInfo, MockEvent, MockUnit, MockWorld, SpellId, UnitHandle, World};

use super::movement_tests::{STEP_MS, at};
use super::tick;
use crate::bot::init::create_bot;
use crate::bot::state::{BotState, PlayerClass, PlayerSpec};
use crate::data::spells::vanilla::{druid, paladin, priest, shaman};

const SELF: UnitHandle = 1;
const MOB: UnitHandle = 800;
/// Damage one of the bot's damage casts does to the mob.
const SPELL_DAMAGE: u32 = 45;
/// The mob's hit on the bot, once a second.
const MOB_HIT: u32 = 12;
/// Health one of the bot's heals restores.
const HEAL: u32 = 90;
/// The real cooldowns of the spells these trees cast that have one (the mock has no spell data).
const COOLDOWNS: &[(SpellId, u32)] = &[
    (priest::FADE, 30_000),
    (priest::POWER_WORD_SHIELD, 15_000),
    (priest::HOLY_FIRE, 10_000),
    (shaman::EARTH_SHOCK, 6_000),
    (shaman::FLAME_SHOCK, 6_000),
    (paladin::JUDGEMENT, 10_000),
    (paladin::DIVINE_SHIELD, 300_000),
    (paladin::LAY_ON_HANDS, 3_600_000),
    (druid::BARKSKIN, 60_000),
];

fn unit(level: u8, health: u32, mana: u32) -> MockUnit {
    MockUnit {
        health,
        max_health: health,
        mana,
        max_mana: mana,
        level,
        is_alive: true,
        ..MockUnit::default()
    }
}

/// A level-12 bot of `class`/`spec` alone in the wild (no group, no master, no human near), with a
/// level-11 mob 20 yards off already fighting it. `unknown` are the spells it has not learned yet.
fn solo_healer(
    class: PlayerClass,
    spec: PlayerSpec,
    unknown: &[SpellId],
) -> Box<BotState<MockWorld>> {
    let mut world = MockWorld::default();
    world.with_state(|s| {
        let mut me = unit(12, 207, 400);
        me.pos = at(0.0, 0.0);
        me.in_combat = true;
        me.current_target = MOB;
        s.world_snap.self_ = me;
        s.world_snap.server_time_ms = 10_000;
        s.world_snap.durability_pct = 100;
        s.empty_bag_slots = 16;
        s.has_los_default = true;
        s.can_cast_default = true;
        s.uncastable = unknown.iter().map(|s| s.raw()).collect();
        let mut mob = unit(11, 400, 0);
        mob.pos = at(20.0, 0.0);
        mob.in_combat = true;
        mob.current_target = SELF;
        s.units.insert(MOB, mob);
        s.unit_distance.insert(MOB, 20.0);
        s.default_unit_distance = 200.0;
        s.nearby_hostile = vec![MOB];
        s.attackable.insert(MOB);
        s.attackers = vec![MOB];
    });
    let mut bot = create_bot(SELF, world, class, spec);
    bot.purpose = crate::bot::purpose::Purpose::QuestHub;
    bot.purpose_since_ms = 10_000;
    bot
}

/// What the fight looked like.
#[derive(Default)]
struct Fight {
    killed_at_tick: Option<usize>,
    damage_casts: usize,
    self_heals: Vec<SpellId>,
    swung: bool,
}

/// Tick the fight for up to `ticks` ticks: every damage cast at the mob hurts it, every heal on the
/// bot restores it, the mob hits the bot once a second until it dies.
fn fight(bot: &mut BotState<MockWorld>, ticks: usize, heals: &[SpellId]) -> Fight {
    let mut out = Fight::default();
    for i in 0..ticks {
        bot.interface.tick(STEP_MS);
        bot.interface.clear_events();
        tick(bot, STEP_MS, false);
        let events = bot.interface.events();
        let mut mob_damage = 0;
        let mut healed = 0;
        for event in &events {
            match event {
                MockEvent::CastSpell { target, .. } if *target == MOB => {
                    out.damage_casts += 1;
                    mob_damage += SPELL_DAMAGE;
                }
                MockEvent::CastSpell { spell, target }
                    if *target == SELF && heals.contains(spell) =>
                {
                    out.self_heals.push(*spell);
                    // A HoT or a shield buys little per cast; a direct heal restores a chunk.
                    healed += if *spell == priest::RENEW || *spell == priest::POWER_WORD_SHIELD {
                        HEAL / 9
                    } else {
                        HEAL
                    };
                }
                MockEvent::Attack(t) if *t == MOB => out.swung = true,
                _ => {}
            }
        }
        // The server's half of each cast: its cooldown, the buff / DoT it leaves, and a judgement
        // consuming the seal it judged.
        bot.interface.with_state(|s| {
            for event in &events {
                if let MockEvent::CastSpell { spell, target } = event {
                    if let Some(&(_, ms)) = COOLDOWNS.iter().find(|(c, _)| c == spell) {
                        s.spell_cooldown_ms.insert(spell.raw(), ms);
                    }
                    if *spell == paladin::JUDGEMENT {
                        s.auras.remove(&SELF);
                    } else {
                        s.auras.entry(*target).or_default().push(BotAuraInfo {
                            spell_id: spell.raw(),
                            duration_ms: 30_000,
                            max_duration_ms: 30_000,
                            stacks: 1,
                            is_mine: true,
                            ..BotAuraInfo::default()
                        });
                    }
                }
            }
        });
        let mut dead = false;
        bot.interface.with_state(|s| {
            let swinging = s.world_snap.self_.current_target == MOB && out.swung;
            if let Some(mob) = s.units.get_mut(&MOB) {
                let melee = if swinging && i % 20 == 0 {
                    SPELL_DAMAGE
                } else {
                    0
                };
                mob.health = mob.health.saturating_sub(mob_damage + melee);
                if mob.health == 0 {
                    mob.is_alive = false;
                    mob.in_combat = false;
                    dead = true;
                }
            }
            let me = &mut s.world_snap.self_;
            me.health = (me.health + healed).min(me.max_health);
            if !dead && i % 10 == 0 {
                me.health = me.health.saturating_sub(MOB_HIT);
            }
            if dead {
                s.attackers.clear();
                s.nearby_hostile.clear();
                me.in_combat = false;
                me.current_target = 0;
            }
        });
        if dead {
            out.killed_at_tick = Some(i);
            break;
        }
        assert!(
            bot.interface.unit_health(SELF) > 0,
            "the healer died at tick {i}"
        );
    }
    out
}

/// The live death, healed: a level-12 holy priest, alone, kills its mob with Shadow Word: Pain and
/// Smite and heals itself with the heal it knows (Lesser Heal) when it gets low.
#[test]
fn a_solo_holy_priest_kills_its_mob_and_heals_itself() {
    let unknown = [
        priest::FLASH_HEAL,
        priest::GREATER_HEAL,
        priest::HEAL,
        priest::HOLY_FIRE,
        priest::INNER_FOCUS,
    ];
    let mut bot = solo_healer(PlayerClass::Priest, PlayerSpec::PriestHoly, &unknown);
    let heals = [
        priest::LESSER_HEAL,
        priest::RENEW,
        priest::POWER_WORD_SHIELD,
    ];
    let fight = fight(&mut bot, 1_200, &heals);
    assert!(
        fight.killed_at_tick.is_some(),
        "the priest must kill its mob ({} damage casts)",
        fight.damage_casts
    );
    assert!(
        fight.self_heals.contains(&priest::LESSER_HEAL),
        "it heals itself with the heal it knows (Lesser Heal) when it gets low: {:?}",
        fight.self_heals
    );
}

#[test]
fn a_solo_discipline_priest_kills_its_mob() {
    let unknown = [
        priest::FLASH_HEAL,
        priest::GREATER_HEAL,
        priest::HEAL,
        priest::HOLY_FIRE,
        priest::INNER_FOCUS,
    ];
    let mut bot = solo_healer(PlayerClass::Priest, PlayerSpec::PriestDiscipline, &unknown);
    let heals = [
        priest::LESSER_HEAL,
        priest::RENEW,
        priest::POWER_WORD_SHIELD,
    ];
    let fight = fight(&mut bot, 1_200, &heals);
    assert!(
        fight.killed_at_tick.is_some(),
        "the priest must kill its mob"
    );
}

#[test]
fn a_solo_restoration_shaman_kills_its_mob() {
    let mut bot = solo_healer(
        PlayerClass::Shaman,
        PlayerSpec::ShamanRestoration,
        &[
            shaman::NATURE_SWIFTNESS,
            shaman::CHAIN_HEAL,
            shaman::LESSER_HEALING_WAVE,
        ],
    );
    let fight = fight(&mut bot, 1_200, &[shaman::HEALING_WAVE]);
    assert!(
        fight.killed_at_tick.is_some(),
        "the shaman must kill its mob"
    );
}

#[test]
fn a_solo_restoration_druid_kills_its_mob() {
    let mut bot = solo_healer(
        PlayerClass::Druid,
        PlayerSpec::DruidRestoration,
        &[druid::INSECT_SWARM, druid::TRANQUILITY, druid::INNERVATE],
    );
    let heals = [druid::HEALING_TOUCH, druid::REGROWTH, druid::REJUVENATION];
    let fight = fight(&mut bot, 1_200, &heals);
    assert!(
        fight.killed_at_tick.is_some(),
        "the druid must kill its mob"
    );
}

/// A holy paladin alone swings at its mob (its only real damage) and judges its seal.
#[test]
fn a_solo_holy_paladin_swings_and_judges() {
    let mut bot = solo_healer(
        PlayerClass::Paladin,
        PlayerSpec::PaladinHoly,
        &[paladin::HOLY_SHOCK, paladin::DIVINE_FAVOR],
    );
    let fight = fight(
        &mut bot,
        1_200,
        &[paladin::HOLY_LIGHT, paladin::FLASH_OF_LIGHT],
    );
    assert!(fight.swung, "a lone holy paladin melees");
    assert!(
        fight.killed_at_tick.is_some(),
        "the paladin must kill its mob"
    );
}
