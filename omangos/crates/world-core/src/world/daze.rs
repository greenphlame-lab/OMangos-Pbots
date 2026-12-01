//! The Dazed proc a landed melee blow can hang on its victim: `Unit::CanDaze` /
//! `Unit::CanDazeInCombat` and the roll `Unit::DealMeleeDamage` makes with
//! [`crate::combat::effective_daze_chance`].
//!
//! The debuff itself (spell 1604, a `MOD_DECREASE_SPEED −50%` aura) has always been in the spell
//! store and lands correctly when something casts it; what was missing was the *only* thing in the
//! game that ever does. This is the melee half: the eligibility gate and the roll, sitting on the
//! landed-damage arm of the swing.

use rand::Rng as _;
use shared::ObjectGuid;

use super::{Entity, MapState, cast_state};
use crate::combat::{self, MeleeSide};

/// The Dazed debuff a melee blow to the back applies: `−50%` movement speed for 4 seconds. Cast by
/// the ATTACKER on the victim, triggered — no cast time, no cost, no line of sight re-check.
/// upstream: the literal `1604` of classic/src/game/Entities/Unit.cpp `Unit::DealMeleeDamage`
/// (:2242) — `CastSpell(victim, 1604, TRIGGERED_OLD_TRIGGERED)`.
const SPELL_DAZED: u32 = 1604;

/// Whether `attacker` is one of the units that can daze at all: a CREATURE that no player controls.
///
/// A player never dazes with a weapon, and neither does a pet, a charmed creature, a guardian or a
/// totem — upstream reads `UNIT_FLAG_PLAYER_CONTROLLED` off the unit, which every player-owned
/// creature carries. That is the whole of the "only npcs are able to daze targets in melee" rule.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CanDaze` (:3013)
fn can_daze(world: &MapState, attacker: ObjectGuid) -> bool {
    matches!(world.sim.map.get(attacker), Some(Entity::Creature(_)))
        && !world.player_controlled(attacker)
}

/// The full eligibility gate for one blow: an NPC attacker, a PLAYER victim, and the attacker
/// standing in that player's back arc while facing them.
///
/// `IsFacingTargetsBack` is two half-circle tests, not one: the victim must not have the attacker
/// in its own front arc AND the attacker must have the victim in its front arc. A creature that has
/// been spun around by a knockback is behind its target's back without facing it, and dazes nothing.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CanDazeInCombat` (:3138) over
/// classic/src/game/Entities/Object.cpp `WorldObject::IsFacingTargetsBack` (:1530, arc π).
fn can_daze_in_combat(world: &MapState, attacker: ObjectGuid, victim: ObjectGuid) -> bool {
    can_daze(world, attacker)
        && victim.is_player()
        && world.is_facing_targets_back(attacker, victim)
}

/// Rolls the daze on one landed melee blow and casts 1604 when it comes up.
///
/// `side` is the SAME hit-table input the blow was resolved with, so the skill difference the
/// chance reads is measured on the hand that actually swung — upstream passes
/// `calcDamageInfo->attackType` into `CalculateEffectiveDazeChance`, which forwards it to
/// `GetWeaponSkillValue`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::DealMeleeDamage` (:2241-2242) —
/// `if (CanDazeInCombat(victim) && roll_chance_f(CalculateEffectiveDazeChance(victim, attackType)))`
pub(crate) fn roll_melee_daze(
    world: &mut MapState,
    attacker: ObjectGuid,
    victim: ObjectGuid,
    side: &MeleeSide,
) {
    if !can_daze_in_combat(world, attacker, victim) {
        return;
    }
    let chance = combat::effective_daze_chance(side);
    // `roll_chance_f(chance)` is `rand_chance() < chance` over `[0, 100)`, so a zero chance never
    // fires. upstream: classic/src/shared/Util/Util.h `roll_chance_f` (:81).
    if rand::rng().random_range(0.0..100.0) >= chance {
        return;
    }
    cast_state::mark_next_cast_at_unit(world);
    cast_state::execute_cast(world, attacker, SPELL_DAZED, victim, 0, None, None, true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::{Player, Position, SkillRank};
    use crate::spells;
    use crate::world::harness::TestMap;

    /// How many swings each fixture throws. A landed blow from an even-level mob at a capped-defense
    /// victim dazes on 20% of hits, and at least four fifths of these swings land (5% miss, ~5%
    /// dodge, no parry or block from behind), so the positive test's chance of *never* seeing a daze
    /// is below `0.8^160 ≈ 4 × 10^-16`. The gate tests need no such argument: they assert an
    /// absence that a working gate makes impossible, not one that is merely improbable.
    const SWINGS: usize = 200;

    /// The Dazed debuff exactly as `vanilla.spell_template` carries it (measured 2026-08-06): school
    /// 0, no dmg class, effect 1 `SPELL_EFFECT_APPLY_AURA` with `SPELL_AURA_MOD_DECREASE_SPEED` at
    /// `−50` (`effectBasePoints = −51`), duration index 35, range index 2.
    fn dazed_template() -> spells::SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = SPELL_DAZED;
        spell.effect[0] = 6;
        spell.apply_aura[0] = 33;
        spell.base_points[0] = -51;
        spell.base_dice[0] = 1;
        spell.duration_index = 35;
        spell.range_index = 2;
        // `TARGET_CHAT_TARGET` (6) — the row's `EffectImplicitTargetA`. Without it the effect is
        // split onto the CASTER, and the mob dazes itself.
        spell.implicit_target_a[0] = 6;
        spell
    }

    /// `SpellDuration.dbc` row 35 — Dazed's four seconds. Without it the holder is built with a
    /// zero duration and is dropped again on the next unit update.
    fn with_dazed_duration(fixture: TestMap) -> TestMap {
        fixture.with_dbc(|dbc| {
            dbc.spell_durations.rows.push(
                wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                    id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(35),
                    duration: 4_000,
                    duration_per_level: 0,
                    max_duration: 4_000,
                },
            );
        })
    }

    /// A level-60 victim with its Defense line at the cap, so the daze chance is the bare 20% base.
    fn victim(fixture: &mut TestMap, orientation: f32) -> shared::ObjectGuid {
        fixture.spawn_player(|player: &mut Player| {
            player.level = 60;
            player.health = 50_000_000;
            player.max_health = 50_000_000;
            player.position = Position {
                map: player.position.map,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation,
            };
            player.skills = vec![SkillRank {
                skill: 95,
                value: 300,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            }];
        })
    }

    /// A level-60 mob standing at `x` and facing along `orientation`.
    fn mob(fixture: &mut TestMap, x: f32, orientation: f32) -> shared::ObjectGuid {
        fixture.spawn_creature(|creature| {
            creature.level = 60;
            creature.health = 50_000_000;
            creature.max_health = 50_000_000;
            creature.min_damage = 10.0;
            creature.max_damage = 20.0;
            creature.position.x = x;
            creature.position.orientation = orientation;
        })
    }

    /// Swings `attacker` at `target` [`SWINGS`] times and answers whether 1604 ever landed.
    fn dazed_within_the_swings(
        fixture: &mut TestMap,
        attacker: shared::ObjectGuid,
        target: shared::ObjectGuid,
    ) -> bool {
        let position = fixture
            .map()
            .sim
            .map
            .get(attacker)
            .map(crate::world::Entity::position)
            .expect("the attacker is on the map");
        for _ in 0..SWINGS {
            let now = tokio::time::Instant::now();
            fixture.map().swing(attacker, target, &position, now, false);
            if fixture
                .map()
                .sim
                .aura
                .book
                .of(target)
                .iter()
                .any(|aura| aura.spell == SPELL_DAZED)
            {
                return true;
            }
        }
        false
    }

    #[tokio::test]
    async fn a_mobs_blow_to_a_players_back_eventually_dazes_them() {
        // Arrange: a level-60 player facing +x, a level-60 mob standing behind them and turned
        // towards them.
        let mut fixture = with_dazed_duration(TestMap::new()).with_spells([dazed_template()]);
        let player = victim(&mut fixture, 0.0);
        let attacker = mob(&mut fixture, -3.0, 0.0);

        // Act + Assert
        assert!(
            dazed_within_the_swings(&mut fixture, attacker, player),
            "no daze in {SWINGS} blows to an unguarded back"
        );
    }

    #[tokio::test]
    async fn a_player_facing_the_mob_is_never_dazed() {
        // Arrange: the same fight with the mob in front of the player instead of behind.
        let mut fixture = with_dazed_duration(TestMap::new()).with_spells([dazed_template()]);
        let player = victim(&mut fixture, 0.0);
        let attacker = mob(&mut fixture, 3.0, std::f32::consts::PI);

        // Act + Assert: `IsFacingTargetsBack`'s first half — the victim has the attacker in its own
        // front arc, so the blow cannot daze however many land.
        assert!(
            !dazed_within_the_swings(&mut fixture, attacker, player),
            "a blow taken to the face dazed the victim"
        );
    }

    #[tokio::test]
    async fn a_mob_turned_away_from_the_back_it_is_hitting_never_dazes() {
        // Arrange: the mob is behind the player but faces away from them (spun by a knockback).
        let mut fixture = with_dazed_duration(TestMap::new()).with_spells([dazed_template()]);
        let player = victim(&mut fixture, 0.0);
        let attacker = mob(&mut fixture, -3.0, std::f32::consts::PI);

        // Act + Assert: `IsFacingTargetsBack`'s SECOND half — standing behind is not enough.
        assert!(
            !dazed_within_the_swings(&mut fixture, attacker, player),
            "a mob facing away dazed the back it was turned from"
        );
    }

    /// "Generally, only npcs are able to daze targets in melee": a PLAYER standing in the exact spot
    /// an NPC would daze from is refused, because `CanDaze` reads `UNIT_FLAG_PLAYER_CONTROLLED` off
    /// the attacker rather than asking anything about the blow.
    ///
    /// This is asserted on the gate directly, paired with an NPC control in the same arrangement.
    /// Swinging a player at another player and watching for no daze would pass whether the gate
    /// works or not: a bare-handed duellist's Unarmed line is 0 against 300 Defense, and even the
    /// blows that land are a friendly cast the spell path drops on its own.
    #[tokio::test]
    async fn a_player_standing_where_an_npc_would_daze_still_cannot() {
        // Arrange: one victim with two attackers at the same point behind them.
        let mut fixture = with_dazed_duration(TestMap::new()).with_spells([dazed_template()]);
        let target = victim(&mut fixture, 0.0);
        let npc = mob(&mut fixture, -3.0, 0.0);
        let rival = fixture.spawn_player(|player: &mut Player| {
            player.level = 60;
            player.position.x = -3.0;
            player.position.orientation = 0.0;
        });

        // Act
        let by_npc = can_daze_in_combat(fixture.map(), npc, target);
        let by_player = can_daze_in_combat(fixture.map(), rival, target);

        // Assert
        assert!(by_npc, "control: an NPC in that spot does daze");
        assert!(!by_player, "a player dazed with a melee swing");
    }

    #[tokio::test]
    async fn a_mob_never_dazes_another_mob() {
        // Arrange: mob on mob, back turned — `CanDazeInCombat` requires a PLAYER victim.
        let mut fixture = with_dazed_duration(TestMap::new()).with_spells([dazed_template()]);
        let target = mob(&mut fixture, 0.0, 0.0);
        let attacker = mob(&mut fixture, -3.0, 0.0);

        // Act + Assert
        assert!(
            !dazed_within_the_swings(&mut fixture, attacker, target),
            "a mob dazed another mob"
        );
    }
}
