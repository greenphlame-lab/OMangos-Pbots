//! `MELEE_LEEWAY` — the 2⅔ yards two units in motion are forgiven, and the two DIFFERENT gates
//! that hand it out.
//!
//! The constant is one value used twice, and the temptation is to treat the two uses as one rule.
//! They are not. `Unit::CanReachWithMeleeAttack` widens a SWING's reach:
//!
//! ```text
//! if (IsMoving() && !IsWalking() && pVictim->IsMoving() && !pVictim->IsWalking())
//!     reach += MELEE_LEEWAY;
//! ```
//!
//! while `Spell::GetMinMaxRange` widens a CAST's `rangeMod`:
//!
//! ```text
//! if (target && caster && caster->IsMovingForward() && target->IsMovingForward() && !caster->IsWalking() && !target->IsWalking() &&
//!     ((spellRange->Flags & SPELL_RANGE_FLAG_MELEE) || target->GetTypeId() == TYPEID_PLAYER))
//!     rangeMod += MELEE_LEEWAY;
//! ```
//!
//! Two differences, both load-bearing.
//!
//! **`IsMovingForward()`, not `IsMoving()`.** The masks overlap but neither contains the other
//! (`MOVEFLAG_MASK_MOVING_FORWARD`, `Object.h:734`, against `movementFlagsMask`, `Object.h:740`).
//! Running backwards, pitching up or down and a long fall are all `IsMoving()` and none of them is
//! moving forward; a strafe and a jump are in both. Turning on the spot is in NEITHER — the turn
//! bits belong to the third mask, `movementOrTurningFlagsMask`, which decides whether a movement
//! packet stands a seated player up and has nothing to do with either leeway. A player
//! backpedalling out of a caster's reach is exactly the case the two rules answer differently, and
//! it is not a rare one.
//!
//! **A range condition with no counterpart in the swing gate.** The spell's `SpellRange.dbc` row
//! must be flagged `SPELL_RANGE_FLAG_MELEE`, *or* the target must be a player. That second arm is
//! the tell for what the allowance is: it compensates for the position error of a moving unit that
//! a CLIENT is predicting, and only a player has a client. A ranged spell aimed at a running
//! player is widened; the same spell aimed at a running creature, whose position the server itself
//! authors, is not.
//!
//! **Reach in the 1.12 data.** `SpellRange.dbc` has 28 rows and exactly ONE carries a non-zero
//! `Flags`: index 2, "Combat Range" (0..5 yd), `Flags = 1 = SPELL_RANGE_FLAG_MELEE`. 1,075 spells
//! reference it. Its sibling `SPELL_RANGE_FLAG_RANGED` (`0x2`) appears on no row at all and is
//! **dead in 1.12 data** — ported here as an absence, not as a branch. So the melee half of the
//! disjunction means precisely "range index 2", and the other 9,493 non-self-ranged spells reach
//! the leeway only through the player-target half, which is to say in PvP.
//!
//! It lands on the cast's MAXIMUM range only. `minRange` takes its share of `rangeMod` four lines
//! ABOVE this gate and is final by the time the leeway joins — so a min-range spell does not become
//! harder to be too close to because both parties are running. The rest of that band, and the
//! reason a melee row's reach is not its DBC distance at all, is in
//! [`spell_range`](super::spell_range).
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6196-6198) over
//! classic/src/game/Entities/ObjectDefines.h `MELEE_LEEWAY` (:27)

/// The allowance itself: 2⅔ yards. Distinct from
/// [`AOE_LEEWAY`](super::aoe_leeway) — a different constant with a different gate, applied to
/// radii rather than ranges.
/// upstream: classic/src/game/Entities/ObjectDefines.h `MELEE_LEEWAY` (:27)
pub(crate) const MELEE_LEEWAY: f32 = 8.0 / 3.0;

/// One unit's motion as the leeway gate reads it — the reference's `IsMovingForward() &&
/// !IsWalking()` pair folded into the one thing the gate asks of each side.
///
/// Named rather than passed as a bare `bool` because the port has a SECOND, wider motion predicate
/// three lines away ([`MapState::unit_moving_not_walking`](super::MapState), the swing gate's
/// `IsMoving()`), and the two are not interchangeable — see the [module documentation](self). A
/// value of this type can only have come from
/// [`MapState::unit_moving_forward_not_walking`](super::MapState).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Motion {
    /// Moving forward and not walking: the state the allowance exists for.
    ForwardNotWalking,
    /// Anything else — standing still, backpedalling, turning on the spot, or walking.
    Otherwise,
}

impl Motion {
    /// Lifts the folded predicate into the enum.
    pub(crate) const fn forward_not_walking(yes: bool) -> Self {
        if yes {
            Self::ForwardNotWalking
        } else {
            Self::Otherwise
        }
    }
}

/// What `Spell::GetMinMaxRange` adds to `rangeMod`: [`MELEE_LEEWAY`] when every conjunct of the
/// gate holds, and zero otherwise.
///
/// Each parameter is one conjunct of the reference's condition, with `IsMovingForward() &&
/// !IsWalking()` folded per unit into a [`Motion`].
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6196-6198)
pub(crate) fn spell_range_melee_leeway(
    caster: Motion,
    target: Motion,
    melee_range_row: bool,
    target_is_player: bool,
) -> f32 {
    if caster == Motion::ForwardNotWalking
        && target == Motion::ForwardNotWalking
        && (melee_range_row || target_is_player)
    {
        MELEE_LEEWAY
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::Instant;

    use crate::entities;

    use crate::spells;
    use crate::world::cast_state;
    use crate::world::harness::TestMap;
    use shared::ObjectGuid;

    /// `SpellRange.dbc` index 2 — "Combat Range", the one flagged row in the 1.12 table.
    const COMBAT_RANGE_INDEX: u32 = 2;
    /// Its reach, and its `Flags` word.
    const COMBAT_RANGE_MAX: f32 = 5.0;
    const SPELL_RANGE_FLAG_MELEE: i32 = 0x1;
    /// An unflagged row standing in for every ordinary ranged spell.
    const RANGED_INDEX: u32 = 4;
    const RANGED_MAX: f32 = 30.0;
    /// `MOVEFLAG_FORWARD` and `MOVEFLAG_BACKWARD`, as a client writes them.
    const MOVEFLAG_FORWARD: u32 = 0x0000_0001;
    const MOVEFLAG_BACKWARD: u32 = 0x0000_0002;
    /// `MOVEFLAG_STRAFE_LEFT` — in the forward mask, unlike backward.
    const MOVEFLAG_STRAFE_LEFT: u32 = 0x0000_0004;

    /// The gate, conjunct by conjunct against the reference's one-line condition. Everything but
    /// the all-true row must come out zero, or the term is not a gate at all.
    #[test]
    fn the_leeway_needs_both_units_moving_forward_and_a_melee_row_or_player_target() {
        let leeway = spell_range_melee_leeway;
        let go = Motion::ForwardNotWalking;
        let stop = Motion::Otherwise;
        assert!(
            (leeway(go, go, true, false) - MELEE_LEEWAY).abs() < f32::EPSILON,
            "both running forward at a melee-flagged range: the full allowance"
        );
        assert!(
            (leeway(go, go, false, true) - MELEE_LEEWAY).abs() < f32::EPSILON,
            "a player target reaches the allowance without the melee flag"
        );
        assert!(
            (leeway(stop, go, true, true)).abs() < f32::EPSILON,
            "a stationary CASTER gets nothing, however the target moves"
        );
        assert!(
            (leeway(go, stop, true, true)).abs() < f32::EPSILON,
            "a stationary TARGET gets nothing, however the caster moves"
        );
        assert!(
            (leeway(go, go, false, false)).abs() < f32::EPSILON,
            "a ranged row aimed at a CREATURE is outside the rule entirely"
        );
        // …and the constructor maps the folded predicate onto the right variant.
        assert_eq!(Motion::forward_not_walking(true), go);
        assert_eq!(Motion::forward_not_walking(false), stop);
    }

    /// The constant is the melee one, not the AOE one: 8/3, not 2. Two agents have now had to
    /// establish that these are different numbers with different gates.
    #[test]
    fn the_melee_leeway_is_eight_thirds_and_not_the_aoe_two() {
        assert!(
            (MELEE_LEEWAY - 8.0 / 3.0).abs() < f32::EPSILON,
            "MELEE_LEEWAY is 8/3 yards"
        );
        assert!(
            (MELEE_LEEWAY - 2.0).abs() > 0.5,
            "…and is emphatically not AOE_LEEWAY's 2.0"
        );
    }

    /// Who the cast is aimed at — the disjunction's second arm turns on exactly this.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Target {
        Creature,
        Player,
    }

    /// A gap-closing cast driven through the real `begin_cast` range check.
    ///
    /// Both motion halves are exercised in their production shapes: a player's through the stored
    /// `moveFlags` word its client writes, a creature's through an in-flight scripted move — an
    /// active spline, onto which `MoveSplineInit::Launch` force-ORs `MOVEFLAG_FORWARD`. The spell
    /// is offensive because this port only range-checks offensive casts (see the module note); the
    /// two players are free-for-all flagged so the PvP gate admits the cast and leaves the RANGE
    /// gate as the only thing under test.
    ///
    /// `melee_row`: whether the spell's `SpellRange.dbc` row carries `SPELL_RANGE_FLAG_MELEE`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckRange` (:6225) over
    /// `Spell::GetMinMaxRange` (:6196-6198)
    fn cast_reaches(
        gap: f32,
        caster_flags: u32,
        target_moving: bool,
        melee_row: bool,
        aim: Target,
    ) -> bool {
        const SPELL: u32 = 1_752; // Sinister Strike — an offensive single-target ability
        let (range_index, range_max, flags) = if melee_row {
            (COMBAT_RANGE_INDEX, COMBAT_RANGE_MAX, SPELL_RANGE_FLAG_MELEE)
        } else {
            (RANGED_INDEX, RANGED_MAX, 0)
        };
        let mut strike = spells::SpellTemplate::test_zeroed();
        strike.id = SPELL;
        strike.effect = [2, 0, 0]; // SPELL_EFFECT_SCHOOL_DAMAGE
        strike.range_index = range_index;
        let mut fixture = TestMap::new()
            .with_spells([strike])
            .with_dbc(|dbc| dbc.push_spell_range_flagged(range_index, 0.0, range_max, flags));
        let caster = fixture.spawn_player(|player| {
            player.spells.push(SPELL);
            player.player_flags |= entities::PLAYER_FLAGS_FFA_PVP;
        });
        let target = match aim {
            Target::Creature => fixture.spawn_creature(|creature| {
                creature.position.x = gap;
            }),
            Target::Player => {
                let victim = fixture.spawn_player(|player| {
                    player.player_flags |= entities::PLAYER_FLAGS_FFA_PVP;
                    player.position.x = gap;
                });
                if target_moving {
                    fixture.map().sim.movement_info.insert(
                        victim,
                        wire::MovementInfo {
                            flags: MOVEFLAG_FORWARD,
                            ..wire::MovementInfo::default()
                        },
                    );
                }
                victim
            }
        };
        if caster_flags != 0 {
            fixture.map().sim.movement_info.insert(
                caster,
                wire::MovementInfo {
                    flags: caster_flags,
                    ..wire::MovementInfo::default()
                },
            );
        }
        if target_moving && aim == Target::Creature {
            fixture.map().sim.motion_state.arrivals.insert(
                target,
                (0, 0, Instant::now() + std::time::Duration::from_secs(10)),
            );
        }
        cast_state::begin_cast(fixture.map(), caster, SPELL, Some(target), None, None, None)
    }

    /// The band the leeway opens: a gap inside `reach + MELEE_LEEWAY` but outside `reach`. Only
    /// the both-moving-forward case reaches it — and the failing rows are what make the GATE the
    /// subject of the test rather than the constant.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6196-6198)
    #[tokio::test]
    async fn only_two_units_moving_forward_close_the_melee_leeway_band() {
        // A player (`combat_reach` 1.5) and a harness creature (1.5). A melee row's whole range is
        // its `GetCombinedCombatReach` — `max(ATTACK_DISTANCE, 1.5 + 1.5 + BASE_MELEERANGE_OFFSET)`
        // = `max(5.0, 4.33)` = 5.0, with the DBC row's own 5.0 never read — and the leeway extends
        // it to 7.666. See [`super::super::spell_range`] for why the row is not added to that.
        const IN_BAND: f32 = 6.5;
        const IN_RANGE_ANYWAY: f32 = 4.0;

        assert!(
            cast_reaches(IN_RANGE_ANYWAY, 0, false, true, Target::Creature),
            "SANITY: inside the bare reach the cast lands with nobody moving"
        );
        assert!(
            cast_reaches(IN_BAND, MOVEFLAG_FORWARD, true, true, Target::Creature),
            "both moving forward at a melee-flagged range: the leeway closes the gap"
        );
        assert!(
            !cast_reaches(IN_BAND, 0, true, true, Target::Creature),
            "a stationary CASTER is out of range at the same gap"
        );
        assert!(
            !cast_reaches(IN_BAND, MOVEFLAG_FORWARD, false, true, Target::Creature),
            "and so is a caster whose TARGET is standing still"
        );
        assert!(
            !cast_reaches(IN_BAND, 0, false, true, Target::Creature),
            "neither side moving: plainly out of range"
        );
    }

    /// `IsMovingForward()` is not `IsMoving()`: a caster BACKPEDALLING is moving by every measure
    /// the swing gate uses and is not moving forward, so the cast stays out of range. Reusing the
    /// swing gate's predicate here would have handed the leeway to exactly the manoeuvre — running
    /// backwards — the reference declines to forgive.
    ///
    /// upstream: classic/src/game/Entities/Object.h `MOVEFLAG_MASK_MOVING_FORWARD` (:734), which
    /// omits `MOVEFLAG_BACKWARD` and includes both strafes
    #[tokio::test]
    async fn a_backpedalling_caster_is_moving_but_not_moving_forward() {
        // Inside 5.0 + MELEE_LEEWAY, outside the bare 5.0 — see the band test above.
        const IN_BAND: f32 = 6.5;
        assert!(
            !cast_reaches(IN_BAND, MOVEFLAG_BACKWARD, true, true, Target::Creature),
            "running backwards is moving, but it is not moving FORWARD"
        );
        assert!(
            cast_reaches(IN_BAND, MOVEFLAG_STRAFE_LEFT, true, true, Target::Creature),
            "…while strafing is in the forward mask and does earn the leeway"
        );
    }

    /// A walking unit is excluded even while moving forward: walk-speed drift is not worth
    /// compensating, and a walking creature is a patrolling one.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` — the
    /// `!caster->IsWalking() && !target->IsWalking()` conjuncts (:6196)
    #[tokio::test]
    async fn a_walking_caster_earns_no_leeway() {
        // Inside 5.0 + MELEE_LEEWAY, outside the bare 5.0 — so the WALK gait is the only thing
        // deciding this cast, which a gap outside the leeway band would not have tested at all.
        const IN_BAND: f32 = 6.5;
        const SPELL: u32 = 1_752;
        let mut strike = spells::SpellTemplate::test_zeroed();
        strike.id = SPELL;
        strike.effect = [2, 0, 0];
        strike.range_index = COMBAT_RANGE_INDEX;
        let mut fixture = TestMap::new().with_spells([strike]).with_dbc(|dbc| {
            dbc.push_spell_range_flagged(
                COMBAT_RANGE_INDEX,
                0.0,
                COMBAT_RANGE_MAX,
                SPELL_RANGE_FLAG_MELEE,
            );
        });
        let caster = fixture.spawn_player(|player| player.spells.push(SPELL));
        let target = fixture.spawn_creature(|creature| creature.position.x = IN_BAND);
        fixture.map().sim.movement_info.insert(
            caster,
            wire::MovementInfo {
                flags: MOVEFLAG_FORWARD,
                ..wire::MovementInfo::default()
            },
        );
        fixture.map().sim.motion_state.arrivals.insert(
            target,
            (0, 0, Instant::now() + std::time::Duration::from_secs(10)),
        );
        // The caster's own client reports the walk gait.
        fixture.map().sim.player_walking.insert(caster, true);

        assert!(
            !cast_state::begin_cast(fixture.map(), caster, SPELL, Some(target), None, None, None),
            "a walking caster is outside the allowance however far forward it walks"
        );
    }

    /// The disjunction, driven through the real cast: at an identical geometry, an unflagged
    /// (ordinary ranged) row reaches a moving PLAYER and does not reach a moving CREATURE.
    ///
    /// This is the arm that decides the 9,493 non-self-ranged spells, and the melee arm beside it
    /// is the only reason `SPELL_RANGE_FLAG_MELEE` had to be plumbed out of `SpellRange.dbc` at
    /// all — so both are asserted here.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` — the
    /// `((spellRange->Flags & SPELL_RANGE_FLAG_MELEE) || target->GetTypeId() == TYPEID_PLAYER)`
    /// disjunction (:6197)
    #[tokio::test]
    async fn only_a_melee_row_or_a_player_target_earns_the_leeway() {
        // 30.0 + 1.5 + 1.5 = 33.0 bare, 35.666 with the leeway. A creature's harness
        // `combat_reach` matches a player's, so the two aims differ only in the target's TYPE.
        const IN_BAND: f32 = 34.5;
        const IN_RANGE_ANYWAY: f32 = 32.0;

        assert!(
            cast_reaches(
                IN_RANGE_ANYWAY,
                MOVEFLAG_FORWARD,
                true,
                false,
                Target::Creature
            ),
            "SANITY: the same cast lands inside the bare 33 yards"
        );
        assert!(
            !cast_reaches(IN_BAND, MOVEFLAG_FORWARD, true, false, Target::Creature),
            "an unflagged row against a creature stays at its bare range, both sides running"
        );
        assert!(
            cast_reaches(IN_BAND, MOVEFLAG_FORWARD, true, false, Target::Player),
            "…while the identical cast at a running PLAYER earns the allowance"
        );
    }

    /// `MOVEFLAG_TURN_LEFT` — in `movementOrTurningFlagsMask` and NOT in `movementFlagsMask`.
    const MOVEFLAG_TURN_LEFT: u32 = 0x0000_0010;

    /// Whether `attacker`'s due swing actually resolved — the observable that says whether
    /// `Unit::CanReachWithMeleeAttack` admitted it at this geometry.
    ///
    /// Read off the REARMED swing timer, not off damage: `swing` sets `next_swing_at = now +
    /// interval` unconditionally at its end, while every refusal in the gauntlet returns with the
    /// timer still due. Damage would be a hit-table roll, i.e. flaky — a miss or a dodge deals zero
    /// and is still a swing that the reach gate let through.
    fn swing_resolved(
        world: &mut crate::world::MapState,
        attacker: ObjectGuid,
        now: Instant,
    ) -> bool {
        world.resolve_melee_swings(now);
        world
            .sim
            .melee
            .state
            .get(&attacker)
            .is_some_and(|state| state.next_swing_at > now)
    }

    /// One player swinging at another at `gap` yards, with `arrange` setting both sides' motion.
    fn player_swing_lands(
        gap: f32,
        arrange: impl FnOnce(&mut TestMap, ObjectGuid, ObjectGuid),
    ) -> bool {
        let mut fixture = TestMap::new();
        let attacker = fixture.spawn_player(|player| {
            player.player_flags |= entities::PLAYER_FLAGS_FFA_PVP;
        });
        let victim = fixture.spawn_player(|player| {
            player.player_flags |= entities::PLAYER_FLAGS_FFA_PVP;
            player.position.x = gap;
        });
        arrange(&mut fixture, attacker, victim);
        let now = Instant::now();
        fixture.map().begin_attack(attacker, victim, now);
        swing_resolved(fixture.map(), attacker, now)
    }

    /// `Unit::IsMoving()` reads `movementFlagsMask`, and `MOVEFLAG_TURN_LEFT` / `MOVEFLAG_TURN_RIGHT`
    /// are **not** in it — they are the two bits that separate it from `movementOrTurningFlagsMask`,
    /// which is a different mask answering a different question (whether a seated player stands up).
    ///
    /// The port fed the swing gate's `IsMoving()` from the turn-inclusive mask, so a victim standing
    /// still and merely turning on the spot counted as moving and handed the attacker
    /// [`MELEE_LEEWAY`] — 2⅔ yards of reach neither oracle gives. cmangos's `movementFlagsMask`
    /// (`Object.h:740`) and vmangos's `MOVEFLAG_MASK_MOVING` (`Object.h:655`) both omit the turn
    /// bits; they differ only on `MOVEFLAG_JUMPING`, which cmangos includes and this port follows.
    ///
    /// Mutation-checked: putting the turn bits back into the mask fails this test and only this one.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CanReachWithMeleeAttack` (:792) over
    /// classic/src/game/Entities/Object.h `movementFlagsMask` (:740)
    #[tokio::test]
    async fn turning_on_the_spot_is_not_moving_and_earns_the_victim_no_leeway() {
        // 1.5 + 1.5 + 1.33 floored at ATTACK_DISTANCE = 5.0 bare, 7.666 with the leeway.
        const IN_BAND: f32 = 6.5;
        const IN_RANGE_ANYWAY: f32 = 4.0;

        let moving = |flags: u32| {
            move |fixture: &mut TestMap, attacker: ObjectGuid, victim: ObjectGuid| {
                for (guid, raw_flags) in [(attacker, MOVEFLAG_FORWARD), (victim, flags)] {
                    fixture.map().sim.movement_info.insert(
                        guid,
                        wire::MovementInfo {
                            flags: raw_flags,
                            ..wire::MovementInfo::default()
                        },
                    );
                    // What a 1.12 client's `MOVEFLAG_MASK_MOVING_OR_TURN` read reports — true for a
                    // turn, which is exactly the conflation under test.
                    fixture.map().sim.player_moving.insert(guid, true);
                }
            }
        };

        assert!(
            player_swing_lands(IN_RANGE_ANYWAY, moving(0)),
            "SANITY: inside the bare reach the swing lands with the victim standing still"
        );
        assert!(
            player_swing_lands(IN_BAND, moving(MOVEFLAG_FORWARD)),
            "SANITY: both actually running, the leeway closes the band"
        );
        assert!(
            !player_swing_lands(IN_BAND, moving(MOVEFLAG_TURN_LEFT)),
            "a victim turning on the spot is not moving: no leeway, no swing"
        );
    }

    /// The server-driven half of `Unit::IsMoving()`. A creature's movement flags come from
    /// `MoveSplineInit::Launch`, which force-ORs `MOVEFLAG_SPLINE_ENABLED | MOVEFLAG_FORWARD` when a
    /// leg starts, and `Unit::UpdateSplineMovement` calls `DisableSpline()` — which removes both —
    /// the instant the spline finalizes. So a creature is moving **iff a leg is in flight**, and a
    /// creature standing at its chase contact point is not moving however much combat AI it is
    /// running.
    ///
    /// The port answered this from `MotionMaster::is_active()`, which is `has_spline() || top_kind()
    /// != Idle` — true for the whole of a fight, because a `ChaseGenerator` sits on the stack from
    /// the moment of aggro until the fight ends. A mob standing still therefore carried
    /// [`MELEE_LEEWAY`] against any moving player for the entire fight: 7.666 yards of reach on the
    /// 5.0 yard floor, and 10.0 on an Ironhand Guardian's 7.33 (report 67 — mobs hitting from far
    /// away, starting at aggro, when the creature has not launched its first chase leg yet).
    ///
    /// Mutation-checked: restoring `is_active()` in `unit_moving_not_walking` fails this test and
    /// only this test.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::UpdateSplineMovement` (:11019-11022) →
    /// `Unit::DisableSpline` (:11091), read by `Unit::CanReachWithMeleeAttack` (:792)
    #[tokio::test]
    async fn a_creature_between_chase_legs_is_standing_still_and_earns_no_leeway() {
        // The same band as above: 5.0 bare, 7.666 with the leeway.
        const IN_BAND: f32 = 6.5;
        const IN_RANGE_ANYWAY: f32 = 4.0;

        // The victim is a genuinely running player; only the ATTACKER's motion is under test.
        let running_victim = |fixture: &mut TestMap, victim: ObjectGuid| {
            fixture.map().sim.movement_info.insert(
                victim,
                wire::MovementInfo {
                    flags: MOVEFLAG_FORWARD,
                    ..wire::MovementInfo::default()
                },
            );
            fixture.map().sim.player_moving.insert(victim, true);
        };

        let swing_from_a_standing_mob = |gap: f32| {
            let mut fixture = TestMap::new();
            let victim = fixture.spawn_player(|_| {});
            let mob = fixture.spawn_creature(|creature| creature.position.x = gap);
            running_victim(&mut fixture, victim);
            let now = Instant::now();
            // `begin_attack` pushes the `ChaseGenerator`; nothing has launched a leg yet, which is
            // the state at the aggro instant and again between every chase re-issue.
            fixture.map().begin_attack(mob, victim, now);
            assert_eq!(
                fixture
                    .map()
                    .sim
                    .motion_state
                    .masters
                    .get(&mob)
                    .map(crate::world::MotionMaster::top_kind),
                Some(crate::world::GeneratorKind::Chase),
                "ARRANGE: the mob is a chaser with no leg in flight"
            );
            swing_resolved(fixture.map(), mob, now)
        };

        assert!(
            swing_from_a_standing_mob(IN_RANGE_ANYWAY),
            "SANITY: inside the bare reach a standing mob still connects"
        );
        assert!(
            !swing_from_a_standing_mob(IN_BAND),
            "a mob with a chase generator but no leg in flight is standing still: no leeway"
        );
    }
}
