//! Per-map fishing state, extracted from [`MapState`](super::MapState).
//!
//! Groups the three flat fishing fields that lived on `MapState` — the live bobbers, the per-player
//! reel-in step counter, and the loaded area/zone required-skill table — into one owned sub-struct,
//! and co-locates the [`Bobber`] record and the pure skill-step formula. Like the reputation slice,
//! the map-coupled fishing *operations* (summon/reel/tick, which spawn gameobjects and send packets)
//! stay on `MapState`; this slice relocates the data + the pure math. Byte-identical.

use std::collections::HashMap;

use shared::ObjectGuid;
use tokio::time::Instant;

/// A live fishing bobber: who cast it, when it splashes, and how long the catch window
/// stays open. upstream: the `GAMEOBJECT_TYPE_FISHINGNODE` lifecycle in `GameObject::Update`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bobber {
    /// The bobber game object.
    pub(crate) guid: ObjectGuid,
    /// When the bobber splashes (the catch window opens).
    pub(crate) splash_at: Instant,
    /// When the window closes (the fish got away).
    pub(crate) window_end: Instant,
    /// Whether the splash already played.
    pub(crate) splashed: bool,
}

/// A map's live fishing state: the bobbers in the water, each player's reel-in step counter, and the
/// area/zone required-skill table.
#[derive(Default)]
pub(crate) struct FishingState {
    /// Live fishing bobbers by owner.
    pub(crate) bobbers: HashMap<ObjectGuid, Bobber>,
    /// Per-player fishing reel-in counter (`m_fishingSteps`): the special-skillup step accumulator
    /// that grants a guaranteed fishing point once enough casts land. Session-scoped, like upstream.
    pub(crate) fishing_steps: HashMap<ObjectGuid, u8>,
    /// `skill_fishing_base_level`: area/zone → required fishing skill.
    pub(crate) fishing_levels: HashMap<u32, i32>,
}

/// The reel-ins needed to gain one fishing point at `skill_value`: one below 75, then rising with
/// skill (`value/44` to 300, `value/31` beyond). The curve approximates retail's fishing difficulty.
/// upstream: `GetFishingStepsNeededToLevelUp`.
pub(crate) fn fishing_steps_needed(skill_value: u16) -> u8 {
    let steps = if skill_value < 75 {
        1
    } else if skill_value <= 300 {
        skill_value / 44
    } else {
        skill_value / 31
    };
    u8::try_from(steps).unwrap_or(1).max(1)
}

/// The (x, y) a fishing bobber is cast to: a random distance inside the spell's range, along a
/// random angle around the caster's facing. Both terms are measured from the caster's bounding
/// cylinder, not its centre — the reference adds `GetObjectBoundingRadius()` to the throw distance
/// and divides the angle spread by `max_dis + GetObjectBoundingRadius()`. `dis_roll` and
/// `angle_roll` are the two `rand_norm_f()` samples, each in `0.0..1.0`.
///
/// upstream: the `GAMEOBJECT_TYPE_FISHINGNODE` branch of `Spell::EffectTransmitted` —
/// `dis = rand_norm_f() * (max_dis - min_dis) + min_dis`;
/// `max_angle = (max_dis - min_dis) / (max_dis + m_caster->GetObjectBoundingRadius())`;
/// `GetNearPoint2d(fx, fy, dis + m_caster->GetObjectBoundingRadius(),
/// m_caster->GetOrientation() + max_angle * (rand_norm_f() - 0.5f))`.
pub(crate) fn bobber_spot(
    at: (f32, f32),
    orientation: f32,
    bounding_radius: f32,
    range: (f32, f32),
    dis_roll: f32,
    angle_roll: f32,
) -> (f32, f32) {
    let (min_dis, max_dis) = range;
    let dis = dis_roll.mul_add(max_dis - min_dis, min_dis);
    // The spread shrinks as the range narrows, so a fixed-range rod always lands dead ahead.
    let max_angle = (max_dis - min_dis) / (max_dis + bounding_radius);
    let angle = (angle_roll - 0.5).mul_add(max_angle, orientation);
    // `GetNearPoint2d` measures from the caster's centre, so the bounding radius is added here.
    let distance = dis + bounding_radius;
    (
        angle.cos().mul_add(distance, at.0),
        angle.sin().mul_add(distance, at.1),
    )
}

/// Whether a gathering vein refills after this open: always until `min_amount`, never at/after
/// `max_amount`, and in between with a chance that decays with the use count and rises with the
/// miner's skill. `min_amount`/`max_amount` are the open bounds already scaled by `Rate.Mining.Amount`;
/// `next_rate` is `Rate.Mining.Next`, which scales the refill-chance base. `roll` is a 0..100 sample.
/// upstream: the chance roll in `LootMgr`'s vein arm (`pow(0.8 * chance_rate, 4/max * uses) * 100 +
/// skill/(req+25)`, with `min/max = go_min/max * amount_rate`).
pub(crate) fn vein_refill_decision(
    uses: u32,
    min_amount: f64,
    max_amount: f64,
    next_rate: f64,
    mining: f64,
    req_value: f64,
    roll: f64,
) -> bool {
    let uses = f64::from(uses);
    if uses >= max_amount {
        return false;
    }
    if uses < min_amount {
        return true;
    }
    let chance = (0.8 * next_rate).powf(4.0 * (1.0 / max_amount) * uses);
    let skill = mining / (req_value + 25.0);
    roll < 100.0 * chance + skill
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::entities::SkillRank;
    use crate::world::harness::TestMap;

    use wire::{SMSG_FISH_ESCAPED, SMSG_FISH_NOT_HOOKED};
    /// `SKILL_FISHING`. upstream: classic/src/game/Globals/SharedDefines.h.
    const SKILL_FISHING: u16 = 356;

    /// `SpellRange.dbc` index 8 — the range every fishing rank (7620/7731/7732/18248) casts at.
    /// Verified against `data/dbc/SpellRange.dbc`.
    const FISHING_RANGE: (f32, f32) = (10.0, 20.0);
    /// `DEFAULT_WORLD_OBJECT_SIZE` — a player's bounding radius, which the throw adds on top.
    /// upstream: classic/src/game/Entities/ObjectDefines.h.
    const PLAYER_BOUNDING_RADIUS: f32 = 0.389;

    /// An unskilled fisher in an area demanding 300, so the catch roll can never succeed and a
    /// reel-in that reaches the handler always answers `SMSG_FISH_ESCAPED`.
    fn spawn_doomed_fisher(fixture: &mut TestMap) -> ObjectGuid {
        let fisher = fixture.spawn_player(|player| {
            player.skills.push(SkillRank {
                skill: SKILL_FISHING,
                value: 1,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });
        fixture.map().sim.fishing.fishing_levels.insert(0, 300);
        fisher
    }

    /// Reeling in is a `CMSG_GAMEOBJ_USE` on the bobber, and the rod throws that bobber
    /// `10..20` yards out (`SpellRange.dbc` index 8) *plus* the caster's bounding radius — so the
    /// closest a bobber can ever land is `10.389` yards. The interaction gate therefore has to be
    /// the `100.0` that `GetInteractionDistance` gives `GAMEOBJECT_TYPE_FISHINGNODE`; a flat
    /// 10-yard radius refuses even the shortest possible cast and makes fishing non-functional for
    /// a real client.
    ///
    /// This drives `gameobject_use` — the actual opcode entry — on purpose. Every other fishing
    /// test calls [`MapState::use_fishing_node`](super::super::MapState::use_fishing_node)
    /// directly and so walks straight past the gate that is the entire subject here.
    ///
    /// Mutation-checked: restoring the flat `const GO_INTERACTION_DISTANCE: f32 = 10.0` gate fails
    /// this test and only this test.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandleGameObjectUseOpcode` (`IsWithinDistInMap(_player,
    /// obj->GetInteractionDistance())`) + `GameObject::GetInteractionDistance`'s FISHINGNODE arm
    #[tokio::test]
    async fn a_bobber_at_the_shortest_possible_cast_can_still_be_reeled_in() {
        // Arrange: the fisher at the origin, the bobber where the *shortest* roll puts it.
        let mut fixture = TestMap::new();
        let fisher = spawn_doomed_fisher(&mut fixture);
        let (bx, by) = bobber_spot(
            (0.0, 0.0),
            0.0,
            PLAYER_BOUNDING_RADIUS,
            FISHING_RANGE,
            0.0, // the minimum distance roll
            0.5, // dead-centre angle
        );
        let bobber = cast_a_line_at(&mut fixture, fisher, true, (bx, by));

        // Act: the real client opcode, not the handler behind it.
        fixture.map().gameobject_use(fisher, bobber);

        // Assert: the reel-in reached the fishing handler.
        let sent = fixture.sent_opcodes(fisher);
        assert!(
            sent.contains(&SMSG_FISH_ESCAPED),
            "a bobber at the shortest cast ({:.3} yd) must be reelable, got {sent:?}",
            bx.hypot(by)
        );
    }

    /// The other side of the same gate: `100.0` is a reach, not "no reach at all". A bobber past
    /// it — which no rod can produce, but a modified client could claim — is still refused.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::GetInteractionDistance`
    /// (`GAMEOBJECT_TYPE_FISHINGNODE` → `100.0f`)
    #[tokio::test]
    async fn a_bobber_beyond_the_fishing_node_reach_is_refused() {
        // Arrange: 120 yards out, past the 100-yard fishing-node reach.
        let mut fixture = TestMap::new();
        let fisher = spawn_doomed_fisher(&mut fixture);
        let bobber = cast_a_line_at(&mut fixture, fisher, true, (120.0, 0.0));

        // Act
        fixture.map().gameobject_use(fisher, bobber);

        // Assert
        let sent = fixture.sent_opcodes(fisher);
        assert!(
            !sent.contains(&SMSG_FISH_ESCAPED) && !sent.contains(&SMSG_FISH_NOT_HOOKED),
            "a bobber 120 yards away is out of reach, got {sent:?}"
        );
    }

    /// Puts a bobber in the water for `fisher`, splashed or not, and returns its guid.
    fn cast_a_line(fixture: &mut TestMap, fisher: ObjectGuid, splashed: bool) -> ObjectGuid {
        let bobber = fixture.spawn_gameobject(|_| {});
        register_bobber(fixture, fisher, bobber, splashed);
        bobber
    }

    /// [`cast_a_line`] with the bobber where the throw actually put it, and typed as the
    /// `GAMEOBJECT_TYPE_FISHINGNODE` it really is — both of which the interaction gate reads.
    fn cast_a_line_at(
        fixture: &mut TestMap,
        fisher: ObjectGuid,
        splashed: bool,
        (x, y): (f32, f32),
    ) -> ObjectGuid {
        let bobber = fixture.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::FISHINGNODE;
            object.position.x = x;
            object.position.y = y;
        });
        register_bobber(fixture, fisher, bobber, splashed);
        bobber
    }

    /// Records `bobber` as `fisher`'s live bobber, with the catch window open.
    fn register_bobber(
        fixture: &mut TestMap,
        fisher: ObjectGuid,
        bobber: ObjectGuid,
        splashed: bool,
    ) {
        fixture.map().sim.fishing.bobbers.insert(
            fisher,
            Bobber {
                guid: bobber,
                splash_at: Instant::now(),
                window_end: Instant::now() + std::time::Duration::from_secs(30),
                splashed,
            },
        );
    }

    /// Reeling in after the splash and losing the catch roll is the fish getting away, which the
    /// client hears as `SMSG_FISH_ESCAPED` — not as "nothing was ever hooked".
    ///
    /// Mutation-checked: sending `SMSG_FISH_NOT_HOOKED` from the failed-roll arm of
    /// `MapState::use_fishing_node` fails this test and only this test.
    ///
    /// upstream: the `GO_READY` arm of `GameObject::Use`'s `GAMEOBJECT_TYPE_FISHINGNODE` case —
    /// `else { SetLootState(GO_JUST_DEACTIVATED); WorldPacket data(SMSG_FISH_ESCAPED, 0); ... }`.
    #[tokio::test]
    async fn a_lost_catch_tells_the_client_the_fish_escaped() {
        // Arrange: an unskilled fisher in an area demanding 300, so `skill >= zone_skill` is false
        // and the catch roll cannot succeed however the d100 lands.
        let mut fixture = TestMap::new();
        let fisher = fixture.spawn_player(|player| {
            player.skills.push(SkillRank {
                skill: SKILL_FISHING,
                value: 1,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });
        fixture.map().sim.fishing.fishing_levels.insert(0, 300);
        let bobber = cast_a_line(&mut fixture, fisher, true);

        // Act
        fixture.map().use_fishing_node(fisher, bobber);

        // Assert
        let sent = fixture.sent_opcodes(fisher);
        assert!(
            sent.contains(&SMSG_FISH_ESCAPED),
            "a failed catch roll is an escape, got {sent:?}"
        );
        assert!(
            !sent.contains(&SMSG_FISH_NOT_HOOKED),
            "the fish was hooked, it got away"
        );
    }

    /// Clicking the bobber before it splashes never had a fish on the line, and answers with
    /// `SMSG_FISH_NOT_HOOKED` instead.
    ///
    /// Mutation-checked: reading the bobber as ready whatever its splash state
    /// (`let ready = true`) fails this test and only this test.
    ///
    /// upstream: the `default:` loot-state arm of the same case — the node is still `GO_NOT_READY`.
    #[tokio::test]
    async fn reeling_in_before_the_splash_tells_the_client_nothing_was_hooked() {
        // Arrange: the same doomed cast as the escape test above — the ONLY difference is that the
        // splash has not played yet, so the packet the client gets is the whole subject here.
        let mut fixture = TestMap::new();
        let fisher = fixture.spawn_player(|player| {
            player.skills.push(SkillRank {
                skill: SKILL_FISHING,
                value: 1,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });
        fixture.map().sim.fishing.fishing_levels.insert(0, 300);
        let bobber = cast_a_line(&mut fixture, fisher, false);

        // Act
        fixture.map().use_fishing_node(fisher, bobber);

        // Assert
        let sent = fixture.sent_opcodes(fisher);
        assert!(
            sent.contains(&SMSG_FISH_NOT_HOOKED),
            "a premature reel-in hooked nothing, got {sent:?}"
        );
        assert!(
            !sent.contains(&SMSG_FISH_ESCAPED),
            "nothing was ever on the line to escape"
        );
    }

    /// The caster's bounding radius is part of the throw, not just of the caster: the bobber lands
    /// a bounding radius beyond the rolled distance, exactly as `GetNearPoint2d(dis + radius)`.
    ///
    /// Mutation-checked: throwing from the caster's centre (`let distance = dis`) fails this test
    /// and [`a_fixed_range_rod_has_no_angle_spread`], and nothing else.
    #[test]
    fn a_bobber_is_thrown_from_the_casters_bounding_cylinder() {
        // Arrange: face east from the origin, roll the shortest throw and dead-centre angle.
        let (min_dis, max_dis, radius) = (5.0_f32, 20.0_f32, 0.389_f32);

        // Act
        let (x, y) = bobber_spot((0.0, 0.0), 0.0, radius, (min_dis, max_dis), 0.0, 0.5);

        // Assert: straight ahead at `min_dis + radius`, not at `min_dis`.
        assert!((y - 0.0).abs() < 1e-4, "a centred angle throws dead ahead");
        assert!(
            (x - (min_dis + radius)).abs() < 1e-4,
            "expected {} yards, got {x}",
            min_dis + radius
        );
    }

    /// The angle spread is the range width over `max_dis + bounding radius` — a half-spread at each
    /// extreme of the angle roll.
    ///
    /// Mutation-checked: dividing by `max_dis + 1.0` (what the port used to do) fails this test and
    /// only this test — the other two cases roll a centred or zero-width angle.
    #[test]
    fn the_bobbers_angle_spread_is_the_range_width_over_the_reach() {
        // Arrange
        let (min_dis, max_dis, radius) = (5.0_f32, 20.0_f32, 0.389_f32);
        let half_spread = 0.5 * (max_dis - min_dis) / (max_dis + radius);

        // Act: the two extremes of the angle roll, both at the shortest throw.
        let (x_high, y_high) = bobber_spot((0.0, 0.0), 0.0, radius, (min_dis, max_dis), 0.0, 1.0);
        let (x_low, y_low) = bobber_spot((0.0, 0.0), 0.0, radius, (min_dis, max_dis), 0.0, 0.0);

        // Assert
        assert!(
            (y_high.atan2(x_high) - half_spread).abs() < 1e-5,
            "expected +{half_spread} rad, got {}",
            y_high.atan2(x_high)
        );
        assert!(
            (y_low.atan2(x_low) + half_spread).abs() < 1e-5,
            "expected -{half_spread} rad, got {}",
            y_low.atan2(x_low)
        );
    }

    /// A rod whose range has no width throws dead ahead every cast: the spread's numerator is zero.
    #[test]
    fn a_fixed_range_rod_has_no_angle_spread() {
        // Arrange / Act: min == max, the angle roll at its extreme.
        let (x, y) = bobber_spot((0.0, 0.0), 0.0, 0.389, (20.0, 20.0), 1.0, 1.0);

        // Assert
        assert!((y - 0.0).abs() < 1e-4, "no width means no spread, got {y}");
        assert!((x - 20.389).abs() < 1e-4, "expected 20.389, got {x}");
    }

    /// `UNIT_FLAG_FLEEING` — one of the three bits that take a client's own control away, so
    /// `Unit::IsClientControlled` answers false and the mounted arm of `CanUseNow` bites.
    /// upstream: classic/src/game/Entities/Unit.h `UnitFlags`.
    const UNIT_FLAG_FLEEING: u32 = 0x0080_0000;

    /// A server-side bot reels its bobber in through the same `CMSG_GAMEOBJ_USE` gate a human
    /// client goes through, so `GameObject::CanUseNow` refuses it under exactly the conditions it
    /// refuses a player. Here: mounted, on a body its own client no longer drives — upstream's
    /// `player->GetMountID() && !IsUsableMounted() && (TAXI_FLIGHT || !IsClientControlled())`.
    /// A fishing bobber carries no lock id, so that arm applies to it.
    ///
    /// The status the tree reads must be `1` (still fishing), not `2` (caught): a `2` for a click
    /// the server refused would make the behaviour tree recast on top of a live bobber.
    ///
    /// Mutation-checked: restoring the direct `self.use_fishing_node(bot, bobber.guid); 2` call
    /// fails this test and only this test.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandleGameObjectUseOpcode` → `GameObject::CanUseNow`
    #[tokio::test]
    async fn a_bot_the_use_gate_refuses_does_not_reel_its_bobber_in() {
        use crate::bot_host::MapAccess;

        // Arrange: a fisher with a bite on the line, mounted and not in control of its own body.
        let mut fixture = TestMap::new();
        let fisher = spawn_doomed_fisher(&mut fixture);
        cast_a_line_at(&mut fixture, fisher, true, (12.0, 0.0));
        fixture.map().sim.custom_mount_display.insert(fisher, 1147);
        if let Some(crate::entities::Entity::Player(player)) = fixture.map().sim.map.get_mut(fisher)
        {
            player.unit_flags |= UNIT_FLAG_FLEEING;
        }

        // Act
        let status = fixture.map().bot_update_fishing(fisher.raw());

        // Assert: refused, and the bobber is still on the line.
        assert_eq!(status, 1, "a refused click leaves the bot still fishing");
        assert!(
            fixture.map().sim.fishing.bobbers.contains_key(&fisher),
            "the bobber must survive a refused reel-in"
        );
        let sent = fixture.sent_opcodes(fisher);
        assert!(
            !sent.contains(&SMSG_FISH_ESCAPED) && !sent.contains(&SMSG_FISH_NOT_HOOKED),
            "the reel-in never reached the fishing handler, got {sent:?}"
        );
    }

    /// The other side of the same gate: a bot the gate admits still reels in and reports `2`, so
    /// routing through `gameobject_use` did not simply break bot fishing.
    #[tokio::test]
    async fn a_bot_the_use_gate_admits_reels_its_bobber_in() {
        use crate::bot_host::MapAccess;

        // Arrange: the same bite, with nothing for `CanUseNow` to object to.
        let mut fixture = TestMap::new();
        let fisher = spawn_doomed_fisher(&mut fixture);
        cast_a_line_at(&mut fixture, fisher, true, (12.0, 0.0));

        // Act
        let status = fixture.map().bot_update_fishing(fisher.raw());

        // Assert
        assert_eq!(status, 2, "an admitted click reels the bobber in");
        assert!(
            !fixture.map().sim.fishing.bobbers.contains_key(&fisher),
            "the reeled-in bobber is consumed"
        );
        let sent = fixture.sent_opcodes(fisher);
        assert!(
            sent.contains(&SMSG_FISH_ESCAPED),
            "the reel-in reached the fishing handler, got {sent:?}"
        );
    }

    /// A bot that wandered away from its own bobber is out of the 100-yard fishing-node reach and
    /// must be refused by the *distance* half of the same handler — the arm `bot_update_fishing`
    /// used to skip entirely by calling `use_fishing_node` directly.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandleGameObjectUseOpcode` (`IsWithinDistInMap(_player,
    /// obj->GetInteractionDistance())`)
    #[tokio::test]
    async fn a_bot_that_wandered_off_cannot_reel_its_bobber_in() {
        use crate::bot_host::MapAccess;

        // Arrange: the bobber 120 yards out, past the 100-yard fishing-node reach.
        let mut fixture = TestMap::new();
        let fisher = spawn_doomed_fisher(&mut fixture);
        cast_a_line_at(&mut fixture, fisher, true, (120.0, 0.0));

        // Act
        let status = fixture.map().bot_update_fishing(fisher.raw());

        // Assert
        assert_eq!(status, 1, "an out-of-reach bobber is not reeled in");
        assert!(
            fixture.map().sim.fishing.bobbers.contains_key(&fisher),
            "the bobber must survive an out-of-reach reel-in"
        );
    }

    #[test]
    fn fishing_steps_rise_with_skill() {
        // Below 75 a point comes every cast; then the threshold grows (value/44, then value/31).
        assert_eq!(fishing_steps_needed(1), 1);
        assert_eq!(fishing_steps_needed(74), 1);
        assert_eq!(fishing_steps_needed(75), 1u8); // 75/44
        assert_eq!(fishing_steps_needed(300), 6u8); // 300/44
        assert_eq!(fishing_steps_needed(310), 10u8); // 310/31
    }
}
