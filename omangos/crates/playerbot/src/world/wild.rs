//! Safe fights for wild bots (design D23): which mobs an ungrouped free bot may pull, when it may
//! start a fight, and when it backs off one.
//!
//! A random bot alone in the world must look like a careful player levelling there, not a
//! suicidal one. So, on top of the ordinary grind filter (`super::grind::is_grindable_mob`), a
//! **wild solo** bot — in no group, with no master — only pulls a mob that is
//!
//! * at or below its own level and not grey to it: a green or yellow con by the 1.12 rules
//!   ([`is_safe_con`]);
//! * a normal mob — never an elite, rare-elite, boss or rare (`CreatureInfo::Rank`);
//! * not already fighting someone else (no stealing a tapped mob);
//! * alone: nothing linked to it (`creature_linking` / a spawn group that aggroes together) and no
//!   other mob within `[playerbots.wild].pack_radius` of it that would join ([`comes_alone`]).
//!
//! It starts a fight only when rested ([`ready_to_pull`]) and backs off a fight that is going badly
//! ([`should_back_off`]). A bot in a group — a human's or a bot party — keeps the ordinary rules.

use playerbot_world::{UnitHandle, World};

/// `CREATURE_TYPE_CRITTER`: never part of a pack.
const CREATURE_TYPE_CRITTER: u8 = 8;
/// `unit_kind` for a player.
const UNIT_KIND_PLAYER: u8 = 1;

/// The highest level that is grey (no XP) to a player of `player_level`; a mob at or below it is
/// trivial. upstream: `MaNGOS::XP::GetGrayLevel`.
#[must_use]
pub fn gray_level(player_level: u8) -> u8 {
    let lvl = u32::from(player_level);
    let gray = match lvl {
        0..=5 => 0,
        6..=39 => lvl - 5 - lvl / 10,
        40..=59 => lvl - 1 - lvl / 5,
        _ => lvl - 9,
    };
    u8::try_from(gray).unwrap_or(0)
}

/// Whether a mob of `mob_level` is a green or yellow con at or below `my_level`: no higher than the
/// bot, and above its grey level. upstream: the con colours of `MaNGOS::XP::GetGrayLevel`.
#[must_use]
pub fn is_safe_con(mob_level: u8, my_level: u8) -> bool {
    mob_level <= my_level && mob_level > gray_level(my_level)
}

/// Whether this bot is a wild solo bot: in no group and serving no master. Only these get the
/// D23 safety rules.
#[must_use]
pub fn is_wild_solo<W: World + ?Sized>(
    world: &W,
    master: Option<UnitHandle>,
    me: UnitHandle,
) -> bool {
    world.bot_group_size() <= 1 && master.is_none_or(|m| m == 0 || m == me)
}

/// Whether `unit` would come alone: no linked or spawn-group pack mate alive, and no other live,
/// attackable, non-critter creature within `radius` yards of it among `nearby`.
#[must_use]
pub fn comes_alone<W: World + ?Sized>(
    world: &W,
    unit: UnitHandle,
    nearby: &[UnitHandle],
    radius: f32,
) -> bool {
    if world
        .unit_pack_mates(unit)
        .iter()
        .any(|&mate| world.unit_is_alive(mate))
    {
        return false;
    }
    let at = world.unit_position(unit);
    let r_sq = radius * radius;
    !nearby.iter().any(|&other| {
        other != unit
            && other != 0
            && world.unit_is_alive(other)
            && world.can_attack(other)
            && world.unit_kind(other) != UNIT_KIND_PLAYER
            && world.unit_creature_type(other) != CREATURE_TYPE_CRITTER
            && {
                let p = world.unit_position(other);
                (p.x - at.x).powi(2) + (p.y - at.y).powi(2) <= r_sq
            }
    })
}

/// Whether a wild solo bot of `my_level` may pull `unit`: a safe con, a normal mob, not fighting
/// someone else, and alone (see the module docs).
#[must_use]
pub fn is_safe_pull<W: World + ?Sized>(
    world: &W,
    me: UnitHandle,
    unit: UnitHandle,
    my_level: u8,
    nearby: &[UnitHandle],
) -> bool {
    if !is_safe_con(world.get_unit_level(unit), my_level) || world.unit_creature_rank(unit) != 0 {
        return false;
    }
    // Already in a fight with somebody else: not ours to take.
    if world.unit_in_combat(unit) {
        let victim = world.unit_current_target(unit);
        if victim != 0 && victim != me {
            return false;
        }
    }
    comes_alone(world, unit, nearby, crate::config::get().wild.pack_radius)
}

/// `SPELL_ID_PASSIVE_RESURRECTION_SICKNESS` (15007): the spirit healer's price from level 10, every
/// stat cut by three quarters for up to ten minutes. upstream: classic/src/game/Entities/Player.cpp
/// `Player::ResurrectPlayer`'s sickness tail; the playerbots' `ShouldSpiritHealerValue` reads it.
pub const RESURRECTION_SICKNESS: playerbot_world::SpellId = playerbot_world::SpellId(15_007);

/// Whether `me` carries Resurrection Sickness. A bot that does is a fraction of itself — the live
/// capture: a level-15 paladin at 141 of its 461 health lost to a level-5 Mangy Wolf — so it starts
/// no fight until the aura is gone (see [`fit_to_pull`]).
#[must_use]
pub fn is_resurrection_sick<W: World + ?Sized>(world: &W, me: UnitHandle) -> bool {
    world.has_aura(me, RESURRECTION_SICKNESS)
}

/// Whether a wild solo bot may start a fight at all: not resurrection-sick ([`is_resurrection_sick`])
/// and rested ([`ready_to_pull`]).
#[must_use]
pub fn fit_to_pull<W: World + ?Sized>(
    world: &W,
    me: UnitHandle,
    hp_pct: f32,
    mana_pct: f32,
    uses_mana: bool,
) -> bool {
    !is_resurrection_sick(world, me) && ready_to_pull(hp_pct, mana_pct, uses_mana)
}

/// Whether a wild solo bot is rested enough to start a fight: health at or above
/// `min_pull_health_pct`, and mana at or above `min_pull_mana_pct` for a mana user.
#[must_use]
pub fn ready_to_pull(hp_pct: f32, mana_pct: f32, uses_mana: bool) -> bool {
    let cfg = &crate::config::get().wild;
    let min_hp = crate::num::f32_from_u32(cfg.min_pull_health_pct) / 100.0;
    let min_mana = crate::num::f32_from_u32(cfg.min_pull_mana_pct) / 100.0;
    hp_pct >= min_hp && (!uses_mana || mana_pct >= min_mana)
}

/// Whether a wild solo bot should back off its fight: its health is below `back_off_health_pct`,
/// its mob still has more health left than it does (a fight it is losing), AND it has nothing left
/// to turn the fight with — no mana, or less than `low_mana` (`out_of_mana`).
///
/// The mana gate is upstream's `PanicTrigger`: a bot panics on health only once it is also out of
/// mana. A caster that can still cast heals itself or kills the mob; turning its back on a melee mob
/// that runs as fast as it does only hands the mob free hits (the live capture: a holy priest at 25%
/// with a full mana bar fled in 3-yard steps until it died, never casting). A manaless class
/// (warrior, rogue) is always `out_of_mana` and keeps the plain losing-the-race rule.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `PanicTrigger::IsActive` (`health < criticalHealth && (!has mana || mana < lowMana)`).
#[must_use]
pub fn should_back_off(my_hp_pct: f32, target_hp_pct: f32, out_of_mana: bool) -> bool {
    let line = crate::num::f32_from_u32(crate::config::get().wild.back_off_health_pct) / 100.0;
    out_of_mana && my_hp_pct < line && target_hp_pct > my_hp_pct
}

/// How far (yards) past a hostile mob's aggro reach a wild solo bot keeps while it waits, rests or
/// revives: mobs patrol and wander, so standing on the very edge of the ring is standing in it a
/// moment later.
pub const AGGRO_MARGIN: f32 = 5.0;

/// The live hostile mob among `nearby` (other than those in `except`) whose aggro reach plus
/// `margin` covers the point `(x, y)` — the nearest such, by how deep inside its ring the point
/// lies. `None` when the point is clear. upstream: `WorldPosition::getUnitsAggro` (a unit counts
/// when the point is within its `GetAttackDistance`).
#[must_use]
pub fn aggro_threat_at<W: World + ?Sized>(
    world: &W,
    nearby: &[UnitHandle],
    x: f32,
    y: f32,
    margin: f32,
    except: &[UnitHandle],
) -> Option<UnitHandle> {
    nearby
        .iter()
        .copied()
        .filter(|u| *u != 0 && !except.contains(u))
        .filter_map(|unit| {
            let reach = world.unit_aggro_reach(unit);
            if reach <= 0.0 {
                return None;
            }
            let p = world.unit_position(unit);
            let d = (p.x - x).hypot(p.y - y);
            (d <= reach + margin).then_some((unit, d - reach))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(unit, _)| unit)
}

/// How far (yards) a wild solo bot looks for dry ground when it finds itself under water.
pub const DRY_GROUND_RADIUS: f32 = 60.0;

/// Why a wild solo bot must step somewhere else before it waits, rests or eats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepReason {
    /// It stands inside this mob's aggro ring.
    Aggro(UnitHandle),
    /// It stands under water: it would drown there (a bot never surfaces on its own).
    UnderWater,
}

/// Where a wild solo bot standing inside some hostile mob's aggro ring — or under water — should
/// step to: the nearest clear, dry point within `radius` of `anchor` ([`World::safe_spot_near`],
/// keeping [`AGGRO_MARGIN`]; [`DRY_GROUND_RADIUS`] at least for the water). `None` when the bot
/// already stands clear and dry — or when no such point was found, and then the caller carries on
/// as before.
///
/// The water arm is the live deaths: a mage and a priest waited and rested on the bed of Crystal
/// Lake, out of every murloc's reach, and drowned (one tick of `GetMaxHealth() / 5` every two
/// seconds) without ever being in combat.
#[must_use]
pub fn step_clear_of_aggro<W: World + ?Sized>(
    world: &W,
    nearby: &[UnitHandle],
    me: playerbot_world::BotPosition,
    anchor: playerbot_world::BotPosition,
    radius: f32,
    except: &[UnitHandle],
) -> Option<(StepReason, playerbot_world::BotPosition)> {
    let (reason, radius) = match aggro_threat_at(world, nearby, me.x, me.y, AGGRO_MARGIN, except) {
        Some(threat) => (StepReason::Aggro(threat), radius),
        None if world.self_under_water() => (StepReason::UnderWater, radius.max(DRY_GROUND_RADIUS)),
        None => return None,
    };
    let spot = world.safe_spot_near(anchor.x, anchor.y, anchor.z, radius, AGGRO_MARGIN)?;
    // The search hands back the bot's own spot when that is clear and dry; it is not, so anything
    // it returns is somewhere else — but a point under a yard away is not worth a step.
    ((spot.x - me.x).hypot(spot.y - me.y) > 1.0).then_some((reason, spot))
}

impl StepReason {
    /// "out of <mob>'s reach" / "out of the water", for the why line.
    #[must_use]
    pub fn phrase<W: World + ?Sized>(self, world: &W) -> String {
        match self {
            StepReason::Aggro(threat) => format!("out of {}'s reach", world.unit_name(threat)),
            StepReason::UnderWater => "out of the water".to_owned(),
        }
    }
}

/// Whether a wild solo bot should run from a fight it cannot win: three or more living attackers,
/// two while under half health, or one four or more levels above it while under half health.
///
/// The two-attacker line was 35%: by then the run started too late to outlast the chase (S, Dec 6:
/// "if they do [rush into a pack], higher prio to disengage").
/// `top_level_over` is how many levels the highest attacker stands above the bot.
///
/// upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonDisengage]`
#[must_use]
pub fn disengage_due(attackers: usize, top_level_over: i16, my_hp_pct: f32) -> bool {
    attackers >= 3
        || (attackers >= 2 && my_hp_pct < 0.5)
        || (attackers >= 1 && top_level_over >= 4 && my_hp_pct < 0.5)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_bot_disengages_from_fights_it_cannot_win() {
        use super::disengage_due;
        assert!(disengage_due(3, 0, 1.0), "three attackers at full health");
        assert!(!disengage_due(2, 0, 0.6), "two attackers, still healthy");
        assert!(disengage_due(2, 0, 0.45), "two attackers under half health");
        assert!(!disengage_due(1, 3, 0.2), "one orange mob three levels up");
        assert!(disengage_due(1, 4, 0.45), "one red mob under half health");
        assert!(!disengage_due(1, 4, 0.6), "one red mob, still above half");
        assert!(!disengage_due(0, 9, 0.1), "nobody attacking");
    }

    use super::*;
    use playerbot_world::{BotPosition, MockUnit, MockWorld};

    const BOT: UnitHandle = 1;
    const MOB: UnitHandle = 100;
    const NEIGHBOUR: UnitHandle = 101;

    fn mob(level: u8, x: f32) -> MockUnit {
        MockUnit {
            is_alive: true,
            level,
            pos: BotPosition {
                x,
                ..BotPosition::default()
            },
            ..MockUnit::default()
        }
    }

    fn world_with(mob_level: u8) -> playerbot_world::MockWorldBuilder {
        MockWorld::builder()
            .unit(MOB, mob(mob_level, 0.0))
            .nearby_hostile(vec![MOB])
    }

    #[test]
    fn gray_level_follows_the_1_12_brackets() {
        assert_eq!(gray_level(5), 0);
        assert_eq!(gray_level(10), 4);
        assert_eq!(gray_level(40), 31);
        assert_eq!(gray_level(60), 51);
    }

    #[test]
    fn only_green_and_yellow_cons_at_or_below_the_bot_are_safe() {
        assert!(is_safe_con(10, 10), "an equal-level mob is yellow");
        assert!(is_safe_con(6, 10), "a few levels under is green");
        assert!(!is_safe_con(11, 10), "a level above is never pulled");
        assert!(!is_safe_con(4, 10), "a grey mob is not worth the pull");
        assert!(is_safe_con(1, 1), "a level-1 bot fights level-1 mobs");
    }

    #[test]
    fn a_lone_normal_mob_at_level_is_a_safe_pull() {
        let w = world_with(10).build();
        assert!(is_safe_pull(&w, BOT, MOB, 10, &[MOB]));
    }

    #[test]
    fn an_over_level_mob_is_not_a_safe_pull() {
        let w = world_with(11).build();
        assert!(!is_safe_pull(&w, BOT, MOB, 10, &[MOB]));
    }

    #[test]
    fn elites_and_rares_are_never_safe_pulls() {
        for rank in [1, 2, 3, 4] {
            let w = world_with(10).creature_rank(MOB, rank).build();
            assert!(!is_safe_pull(&w, BOT, MOB, 10, &[MOB]), "rank {rank}");
        }
    }

    #[test]
    fn a_mob_with_a_live_linked_mate_is_not_a_safe_pull() {
        let w = world_with(10)
            .unit(NEIGHBOUR, mob(10, 400.0))
            .pack_mates(MOB, vec![NEIGHBOUR])
            .build();
        assert!(
            !is_safe_pull(&w, BOT, MOB, 10, &[MOB]),
            "a linked mate comes along however far away it stands"
        );
    }

    #[test]
    fn a_dead_linked_mate_does_not_block_the_pull() {
        let mut dead = mob(10, 400.0);
        dead.is_alive = false;
        let w = world_with(10)
            .unit(NEIGHBOUR, dead)
            .pack_mates(MOB, vec![NEIGHBOUR])
            .build();
        assert!(is_safe_pull(&w, BOT, MOB, 10, &[MOB]));
    }

    #[test]
    fn a_mob_with_a_close_neighbour_is_not_a_safe_pull() {
        let w = MockWorld::builder()
            .unit(MOB, mob(10, 0.0))
            .unit(NEIGHBOUR, mob(9, 6.0))
            .nearby_hostile(vec![MOB, NEIGHBOUR])
            .build();
        assert!(!is_safe_pull(&w, BOT, MOB, 10, &[MOB, NEIGHBOUR]));
    }

    #[test]
    fn a_neighbour_beyond_the_pack_radius_does_not_block_the_pull() {
        let w = MockWorld::builder()
            .unit(MOB, mob(10, 0.0))
            .unit(NEIGHBOUR, mob(9, 30.0))
            .nearby_hostile(vec![MOB, NEIGHBOUR])
            .build();
        assert!(is_safe_pull(&w, BOT, MOB, 10, &[MOB, NEIGHBOUR]));
    }

    #[test]
    fn a_critter_next_to_the_mob_is_no_pack() {
        let mut critter = mob(1, 3.0);
        critter.creature_type = CREATURE_TYPE_CRITTER;
        let w = MockWorld::builder()
            .unit(MOB, mob(10, 0.0))
            .unit(NEIGHBOUR, critter)
            .nearby_hostile(vec![MOB, NEIGHBOUR])
            .build();
        assert!(is_safe_pull(&w, BOT, MOB, 10, &[MOB, NEIGHBOUR]));
    }

    #[test]
    fn a_mob_fighting_someone_else_is_not_taken() {
        let mut busy = mob(10, 0.0);
        busy.in_combat = true;
        busy.current_target = 555;
        let w = MockWorld::builder()
            .unit(MOB, busy)
            .nearby_hostile(vec![MOB])
            .build();
        assert!(!is_safe_pull(&w, BOT, MOB, 10, &[MOB]));
    }

    #[test]
    fn a_bot_rests_before_pulling_when_hurt_or_out_of_mana() {
        assert!(ready_to_pull(0.9, 0.9, true));
        assert!(!ready_to_pull(0.5, 0.9, true), "hurt: rest first");
        assert!(!ready_to_pull(0.9, 0.2, true), "out of mana: drink first");
        assert!(
            ready_to_pull(0.9, 0.0, false),
            "a rage user has no mana to wait for"
        );
    }

    #[test]
    fn a_bot_backs_off_only_a_fight_it_is_losing() {
        assert!(
            should_back_off(0.2, 0.6, true),
            "low and the mob is healthier"
        );
        assert!(
            !should_back_off(0.2, 0.1, true),
            "low but the mob is nearly dead: finish it"
        );
        assert!(!should_back_off(0.5, 0.9, true), "not low yet");
    }

    #[test]
    fn a_bot_with_mana_left_does_not_back_off() {
        assert!(
            !should_back_off(0.2, 0.6, false),
            "a caster with mana heals or nukes instead of running"
        );
    }

    #[test]
    fn only_an_ungrouped_masterless_bot_is_wild_solo() {
        let w = MockWorld::builder().build();
        assert!(is_wild_solo(&w, None, BOT));
        assert!(
            is_wild_solo(&w, Some(BOT), BOT),
            "a self-led bot is its own master"
        );
        assert!(
            !is_wild_solo(&w, Some(77), BOT),
            "a bot with a master is not"
        );
        let mut grouped = MockWorld::builder().build();
        grouped.set_group(&[BOT, 77]);
        assert!(!is_wild_solo(&grouped, None, BOT), "a grouped bot is not");
    }

    /// The grind leaves and the flee trigger, ticked on a wild solo bot (and a grouped one).
    mod in_the_tree {
        use crate::engine::bt::Bt;
        use crate::engine::bt_nodes::{BtNode, BtResult};
        use crate::engine::context::tests::TestCtxOwned;
        use playerbot_world::{BotPosition, MockEvent, MockUnit, UnitHandle};

        const SAFE: UnitHandle = 300;
        const OVER: UnitHandle = 301;

        fn mob(level: u8, x: f32) -> MockUnit {
            MockUnit {
                is_alive: true,
                level,
                health: 100,
                max_health: 100,
                pos: BotPosition {
                    x,
                    ..BotPosition::default()
                },
                ..MockUnit::default()
            }
        }

        /// A level-10 bot at full health with `mobs` around it (each 50 yards apart: no packs).
        fn owned(mobs: &[(UnitHandle, MockUnit, f32)]) -> TestCtxOwned {
            let mut owned = TestCtxOwned::new();
            owned.snap.self_.is_alive = true;
            owned.snap.self_.level = 10;
            owned.snap.self_.health = 100;
            owned.snap.self_.max_health = 100;
            owned.interface.with_state(|s| {
                for (h, unit, dist) in mobs {
                    s.units.insert(*h, *unit);
                    s.unit_distance.insert(*h, *dist);
                }
                s.nearby_hostile = mobs.iter().map(|m| m.0).collect();
            });
            owned.nearby = mobs.iter().map(|m| m.0).collect();
            owned
        }

        fn attacked(owned: &TestCtxOwned) -> Vec<UnitHandle> {
            owned
                .interface
                .events()
                .iter()
                .filter_map(|e| match e {
                    MockEvent::Attack(t) => Some(*t),
                    _ => None,
                })
                .collect()
        }

        #[test]
        fn a_wild_bot_grinds_the_safe_mob_not_the_closer_over_level_one() {
            let mut owned = owned(&[(OVER, mob(12, 50.0), 8.0), (SAFE, mob(9, 100.0), 14.0)]);
            let mut ctx = owned.ctx();
            assert_eq!(Bt::GrindTarget.tick(&mut ctx), BtResult::Running);
            assert_eq!(attacked(&owned), vec![SAFE]);
        }

        #[test]
        fn a_wild_bot_never_grinds_an_elite() {
            let mut owned = owned(&[(SAFE, mob(9, 100.0), 14.0)]);
            owned.interface.with_state(|s| {
                s.creature_ranks.insert(SAFE, 1);
            });
            let mut ctx = owned.ctx();
            assert_eq!(Bt::GrindTarget.tick(&mut ctx), BtResult::Failure);
            assert!(attacked(&owned).is_empty());
        }

        #[test]
        fn a_wild_bot_skips_a_mob_in_a_pack() {
            let mut owned = owned(&[(SAFE, mob(9, 100.0), 14.0), (OVER, mob(9, 104.0), 18.0)]);
            let mut ctx = owned.ctx();
            assert_eq!(Bt::GrindTarget.tick(&mut ctx), BtResult::Failure);
            assert!(
                attacked(&owned).is_empty(),
                "two mobs 4 yards apart come together"
            );
        }

        #[test]
        fn a_hurt_wild_bot_does_not_start_a_fight() {
            let mut owned = owned(&[(SAFE, mob(9, 100.0), 14.0)]);
            owned.snap.self_.health = 40;
            let mut ctx = owned.ctx();
            assert_eq!(Bt::GrindTarget.tick(&mut ctx), BtResult::Failure);
            assert!(attacked(&owned).is_empty());
        }

        /// A resurrection-sick bot at full health starts no fight: it is a quarter of itself.
        #[test]
        fn a_resurrection_sick_wild_bot_does_not_start_a_fight() {
            let mut owned = owned(&[(SAFE, mob(9, 100.0), 14.0)]);
            owned.interface.with_state(|s| {
                s.global_auras
                    .insert(crate::world::wild::RESURRECTION_SICKNESS.raw());
            });
            let mut ctx = owned.ctx();
            assert_eq!(Bt::GrindTarget.tick(&mut ctx), BtResult::Failure);
            assert!(attacked(&owned).is_empty());
            // Well again, the same mob is pulled.
            owned.interface.with_state(|s| s.global_auras.clear());
            let mut ctx = owned.ctx();
            assert_eq!(Bt::GrindTarget.tick(&mut ctx), BtResult::Running);
            assert_eq!(attacked(&owned), vec![SAFE]);
        }

        #[test]
        fn a_grouped_bot_keeps_the_ordinary_grind_band() {
            let mut owned = owned(&[(OVER, mob(12, 50.0), 8.0)]);
            owned.snap.group_size = 2;
            let mut ctx = owned.ctx();
            assert_eq!(Bt::GrindTarget.tick(&mut ctx), BtResult::Running);
            assert_eq!(
                attacked(&owned),
                vec![OVER],
                "+2 is inside the group grind band"
            );
        }

        #[test]
        fn a_wild_bot_losing_its_fight_backs_off_even_without_the_flee_strategy() {
            let mut target = mob(10, 3.0);
            target.health = 80;
            let mut owned = owned(&[(SAFE, target, 3.0)]);
            owned.snap.self_.health = 20;
            owned.snap.self_.current_target = SAFE;
            owned.snap.self_.in_combat = true;
            let mut ctx = owned.ctx();
            assert_eq!(Bt::ShouldFlee.tick(&mut ctx), BtResult::Success);
        }

        /// Silvermoon's disengage: three attackers send a wild solo bot running even at full health
        /// and without the flee strategy; two only once it is under half health.
        #[test]
        fn a_wild_bot_disengages_from_three_attackers() {
            const THIRD: UnitHandle = 302;
            let mut owned = owned(&[
                (SAFE, mob(10, 3.0), 3.0),
                (OVER, mob(10, 3.0), 3.0),
                (THIRD, mob(10, 3.0), 3.0),
            ]);
            owned.snap.self_.current_target = SAFE;
            owned.snap.self_.in_combat = true;
            owned.attackers = vec![SAFE, OVER];
            let mut ctx = owned.ctx();
            assert_eq!(
                Bt::ShouldFlee.tick(&mut ctx),
                BtResult::Failure,
                "two attackers at full health: fight on"
            );
            owned.attackers = vec![SAFE, OVER, THIRD];
            let mut ctx = owned.ctx();
            assert_eq!(Bt::ShouldFlee.tick(&mut ctx), BtResult::Success);
        }

        /// The live death: a holy priest at 25% health with most of its mana fled a wolf in 3-yard
        /// steps until it died, never casting. A bot with mana left heals or nukes; only an
        /// out-of-mana one backs off.
        #[test]
        fn a_wild_caster_with_mana_left_does_not_back_off() {
            let mut target = mob(10, 3.0);
            target.health = 80;
            let mut owned = owned(&[(SAFE, target, 3.0)]);
            owned.snap.self_.health = 20;
            owned.snap.self_.max_mana = 300;
            owned.snap.self_.mana = 240;
            owned.snap.self_.current_target = SAFE;
            owned.snap.self_.in_combat = true;
            owned.attackers = vec![SAFE];
            let mut ctx = owned.ctx();
            assert_eq!(Bt::ShouldFlee.tick(&mut ctx), BtResult::Failure);
        }

        #[test]
        fn a_wild_caster_out_of_mana_backs_off() {
            let mut target = mob(10, 3.0);
            target.health = 80;
            let mut owned = owned(&[(SAFE, target, 3.0)]);
            owned.snap.self_.health = 20;
            owned.snap.self_.max_mana = 300;
            owned.snap.self_.mana = 10;
            owned.snap.self_.current_target = SAFE;
            owned.snap.self_.in_combat = true;
            owned.attackers = vec![SAFE];
            let mut ctx = owned.ctx();
            assert_eq!(Bt::ShouldFlee.tick(&mut ctx), BtResult::Success);
        }

        /// The live capture: a level-9 bot at 88% health fled a full-health level-10 Defias Bandit
        /// (upstream's power formula: a +1 foe weighs 200 against the bot's 188) — eleven times in a
        /// fight it then won. One mob never "outnumbers" a wild solo bot.
        #[test]
        fn a_wild_bot_does_not_flee_one_mob_a_level_above_it() {
            let mut owned = owned(&[(OVER, mob(11, 3.0), 3.0)]);
            owned.snap.self_.health = 88;
            owned.snap.self_.current_target = OVER;
            owned.snap.self_.in_combat = true;
            owned.attackers = vec![OVER];
            owned.settings.strategies.set(
                crate::bot::settings::BotStateKind::Combat,
                crate::bot::settings::StrategyFlags::FLEE,
            );
            let mut ctx = owned.ctx();
            assert_eq!(Bt::ShouldFlee.tick(&mut ctx), BtResult::Failure);
        }

        /// An orange mob (three levels up) alone still runs upstream's check: a low-level bot does
        /// not stand and die to something well above it.
        #[test]
        fn a_wild_bot_still_flees_one_orange_mob() {
            let mut owned = owned(&[(OVER, mob(13, 3.0), 3.0)]);
            owned.snap.self_.health = 88;
            owned.snap.self_.current_target = OVER;
            owned.snap.self_.in_combat = true;
            owned.attackers = vec![OVER];
            owned.settings.strategies.set(
                crate::bot::settings::BotStateKind::Combat,
                crate::bot::settings::StrategyFlags::FLEE,
            );
            let mut ctx = owned.ctx();
            assert_eq!(Bt::ShouldFlee.tick(&mut ctx), BtResult::Success);
        }

        /// Two yellow-con mobs do not run a wild bot off: the live deaths were bots at 90-96%
        /// health fleeing two Murlocs or Forest Spiders on foot, never casting, until they died.
        #[test]
        fn a_wild_bot_stands_against_two_yellow_mobs() {
            let mut owned = owned(&[(OVER, mob(11, 3.0), 3.0), (SAFE, mob(10, 4.0), 4.0)]);
            owned.snap.self_.health = 88;
            owned.snap.self_.current_target = OVER;
            owned.snap.self_.in_combat = true;
            owned.attackers = vec![OVER, SAFE];
            owned.settings.strategies.set(
                crate::bot::settings::BotStateKind::Combat,
                crate::bot::settings::StrategyFlags::FLEE,
            );
            let mut ctx = owned.ctx();
            assert_eq!(Bt::ShouldFlee.tick(&mut ctx), BtResult::Failure);
        }

        /// An orange mob among the attackers still runs the upstream outnumbered check.
        #[test]
        fn a_wild_bot_still_flees_when_outnumbered_by_an_orange_mob() {
            let mut owned = owned(&[(OVER, mob(13, 3.0), 3.0), (SAFE, mob(10, 4.0), 4.0)]);
            owned.snap.self_.health = 88;
            owned.snap.self_.current_target = OVER;
            owned.snap.self_.in_combat = true;
            owned.attackers = vec![OVER, SAFE];
            owned.settings.strategies.set(
                crate::bot::settings::BotStateKind::Combat,
                crate::bot::settings::StrategyFlags::FLEE,
            );
            let mut ctx = owned.ctx();
            assert_eq!(Bt::ShouldFlee.tick(&mut ctx), BtResult::Success);
        }

        #[test]
        fn a_wild_bot_finishing_a_nearly_dead_mob_does_not_back_off() {
            let mut target = mob(10, 3.0);
            target.health = 10;
            let mut owned = owned(&[(SAFE, target, 3.0)]);
            owned.snap.self_.health = 20;
            owned.snap.self_.current_target = SAFE;
            owned.snap.self_.in_combat = true;
            let mut ctx = owned.ctx();
            assert_eq!(Bt::ShouldFlee.tick(&mut ctx), BtResult::Failure);
        }

        #[test]
        fn a_grouped_bot_does_not_back_off_on_the_wild_rule() {
            let mut target = mob(10, 3.0);
            target.health = 80;
            let mut owned = owned(&[(SAFE, target, 3.0)]);
            owned.snap.self_.health = 20;
            owned.snap.self_.current_target = SAFE;
            owned.snap.group_size = 2;
            let mut ctx = owned.ctx();
            assert_eq!(Bt::ShouldFlee.tick(&mut ctx), BtResult::Failure);
        }
    }
}
