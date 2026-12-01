//! The one audience rule every movement broadcast obeys.
//!
//! Upstream routes *all* of them — the client-driven `MSG_MOVE_*` relay and the server-driven
//! `SMSG_MONSTER_MOVE` splines alike — through a single function, so the rule is stated once:
//!
//! ```text
//! void Unit::SendMessageToAllWhoSeeMeMove(WorldPacket const& data, ObjectGuid moverOwner) const
//! {
//!     for (ObjectGuid guid : GetClientGuidsIAmAt())
//!     {
//!         if (moverOwner == guid) continue;
//!         if (Player* player = GetMap()->GetPlayer(guid)) player->GetSession()->SendPacket(data);
//!     }
//!     if (IsPlayer() && moverOwner != GetObjectGuid())
//!         static_cast<Player const*>(this)->GetSession()->SendPacket(data);
//! }
//! ```
//!
//! Three clauses, and the third is the one a per-site audience keeps getting wrong. `m_clientGUIDsIAmAt`
//! is the set of *other* clients holding a create for the unit — it never contains the unit itself — so
//! a unit that IS a player has to be added back explicitly. That the addition is unconditional on any
//! flag is not an accident of this one function: `WorldObject::SendMessageToSet` ignores its
//! `bool /*bToSelf*/` parameter outright (`Object.cpp`), and only `Player::SendMessageToSet` honours
//! one, through `GetSession()->SendPacket`. "Does the unit see its own movement" is therefore decided
//! by *whether the unit is a Player*, never by a flag at the call site — which is exactly what the
//! `IsPlayer()` test here encodes.
//!
//! `moverOwner` names the session that DROVE the move and must not have it echoed back (it predicted
//! the move locally; echoing rubber-bands it). It is empty for every server-driven spline — `Launch`
//! and `Stop` both pass a default-constructed `ObjectGuid()` — which skips nobody and, by the third
//! clause, hands a splined player its own spline. A feared player, a confused wanderer, a
//! mind-controlled body walking under server AI: each is a unit whose own client is the one that most
//! needs the packet, and each is exactly the case a `players_near`-style "everyone but me" audience
//! drops.
//!
//! upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMessageToAllWhoSeeMeMove`;
//! classic/src/game/Movement/MoveSplineInit.cpp `MoveSplineInit::Launch` / `MoveSplineInit::Stop`

use shared::ObjectGuid;

use super::MapState;
use crate::entities::{Entity, Position};

/// Every session that must receive a movement packet for `unit`.
///
/// `centre` is where the broadcast is measured from — the position the packet describes the unit as
/// leaving, which for a spline launch is its exact interpolated launch point rather than whatever the
/// map already holds. `mover_owner` is upstream's `moverOwner`: `Some(controller)` on the client-driven
/// relay, and `None` for every server-driven spline (upstream's empty `ObjectGuid()`).
///
/// A player `unit` is in the result whenever it is not itself the `mover_owner`, whether or not it is
/// within range of `centre` — the third clause tests only `IsPlayer()`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMessageToAllWhoSeeMeMove`
pub(crate) fn who_see_me_move(
    world: &MapState,
    unit: ObjectGuid,
    centre: &Position,
    mover_owner: Option<ObjectGuid>,
) -> Vec<ObjectGuid> {
    // `GetClientGuidsIAmAt()` holds the clients that have a create for the unit — never the unit's
    // own. The port's stand-in for that set is the in-range player scan, so the unit is filtered out
    // here and re-added below under the rule's own condition, rather than being left in by accident.
    let mut audience: Vec<ObjectGuid> = world
        .players_near_pos(centre)
        .into_iter()
        // `if (moverOwner == guid) continue;`
        .filter(|&observer| observer != unit && Some(observer) != mover_owner)
        .collect();
    // `if (IsPlayer() && moverOwner != GetObjectGuid()) GetSession()->SendPacket(data);`
    if mover_owner != Some(unit) && matches!(world.sim.map.get(unit), Some(Entity::Player(_))) {
        audience.push(unit);
    }
    audience
}

/// [`who_see_me_move`] centred on the unit's own current position — the common case for a stop or a
/// leg launched from where the unit already stands. Empty when the unit has left the map, which is
/// upstream's `if (IsInWorld())` guard.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMessageToAllWhoSeeMeMove`
pub(crate) fn who_see_me_move_here(
    world: &MapState,
    unit: ObjectGuid,
    mover_owner: Option<ObjectGuid>,
) -> Vec<ObjectGuid> {
    // `if (IsInWorld())` — a unit off the map has no audience at all.
    let Some(at) = world.sim.map.get(unit).map(Entity::position) else {
        return Vec::new();
    };
    who_see_me_move(world, unit, &at, mover_owner)
}

#[cfg(test)]
mod tests {
    use tokio::time::Instant;

    use super::*;
    use crate::entities::Entity;
    use crate::world::harness::TestMap;
    use crate::world::motion_state;

    /// The audience as a sorted guid list, so an assertion reads as a set rather than an order.
    fn sorted(mut audience: Vec<ObjectGuid>) -> Vec<ObjectGuid> {
        audience.sort_by_key(|guid| guid.raw());
        audience
    }

    /// `if (IsPlayer() && moverOwner != GetObjectGuid())` — a splined PLAYER is in its own audience.
    /// The bystander is a SEPARATE player, so a helper that dropped the self-clause and still
    /// returned "everyone in range" would be caught: the two guids are distinguishable.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMessageToAllWhoSeeMeMove`
    #[tokio::test]
    async fn a_splined_player_is_in_its_own_audience() {
        // Arrange — two players standing together.
        let mut fixture = TestMap::new();
        let mover = fixture.spawn_player(|_| {});
        let bystander = fixture.spawn_player(|_| {});
        let at = fixture
            .map()
            .sim
            .map
            .get(mover)
            .map(Entity::position)
            .expect("the mover is on the map");

        // Act — a server-driven spline: the empty `moverOwner`.
        let audience = who_see_me_move(fixture.map(), mover, &at, None);

        // Assert
        assert_eq!(
            sorted(audience),
            sorted(vec![mover, bystander]),
            "the splined player and the onlooker both get the leg"
        );
    }

    /// `IsPlayer()` gates the self-send: a splined CREATURE has no session of its own and is never
    /// added. Same fixture as the player case but for the mover's type — the one bit that differs.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMessageToAllWhoSeeMeMove`
    #[tokio::test]
    async fn a_splined_creature_is_not_added_to_its_own_audience() {
        // Arrange
        let mut fixture = TestMap::new();
        let bystander = fixture.spawn_player(|_| {});
        let creature = fixture.spawn_creature(|_| {});
        let at = fixture
            .map()
            .sim
            .map
            .get(creature)
            .map(Entity::position)
            .expect("the creature is on the map");

        // Act
        let audience = who_see_me_move(fixture.map(), creature, &at, None);

        // Assert
        assert_eq!(
            audience,
            vec![bystander],
            "only the onlooker; a creature has no client to tell"
        );
    }

    /// The self-send is unconditional on RANGE — the third clause tests `IsPlayer()` and nothing
    /// else. A mover whose own body sits outside the broadcast centre (a leg launched from an
    /// interpolated position the unit has already left) still gets its spline, which an audience
    /// built purely from an in-range scan cannot produce.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMessageToAllWhoSeeMeMove`
    #[tokio::test]
    async fn a_player_out_of_range_of_the_centre_still_gets_its_own_spline() {
        // Arrange — the bystander stands at the broadcast centre; the mover is a map away.
        let mut fixture = TestMap::new();
        let bystander = fixture.spawn_player(|_| {});
        let mover = fixture.spawn_player(|player| player.position.x = 5_000.0);
        let centre = fixture
            .map()
            .sim
            .map
            .get(bystander)
            .map(Entity::position)
            .expect("the bystander is on the map");

        // Act
        let audience = who_see_me_move(fixture.map(), mover, &centre, None);

        // Assert
        assert_eq!(
            sorted(audience),
            sorted(vec![mover, bystander]),
            "the mover's own client is added whatever the centre is"
        );
    }

    /// `if (moverOwner == guid) continue;` — the driving session is the one guid skipped, and the
    /// mover it drives, being a player other than that driver, is still told where its body went.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMessageToAllWhoSeeMeMove`
    #[tokio::test]
    async fn the_mover_owner_is_the_one_guid_skipped() {
        // Arrange — a driver, the player it drives, and an onlooker.
        let mut fixture = TestMap::new();
        let driver = fixture.spawn_player(|_| {});
        let mover = fixture.spawn_player(|_| {});
        let bystander = fixture.spawn_player(|_| {});
        let at = fixture
            .map()
            .sim
            .map
            .get(mover)
            .map(Entity::position)
            .expect("the mover is on the map");

        // Act
        let audience = who_see_me_move(fixture.map(), mover, &at, Some(driver));

        // Assert
        assert_eq!(
            sorted(audience),
            sorted(vec![mover, bystander]),
            "everyone but the client that drove the move"
        );
    }

    /// `moverOwner != GetObjectGuid()` — a player driving its OWN body predicted the move locally,
    /// so it gets no echo. This is the clause that keeps the ordinary walking player from
    /// rubber-banding, and it is the only case where a splined player is absent from its own
    /// audience.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMessageToAllWhoSeeMeMove`
    #[tokio::test]
    async fn a_player_driving_its_own_body_gets_no_echo() {
        // Arrange
        let mut fixture = TestMap::new();
        let mover = fixture.spawn_player(|_| {});
        let bystander = fixture.spawn_player(|_| {});
        let at = fixture
            .map()
            .sim
            .map
            .get(mover)
            .map(Entity::position)
            .expect("the mover is on the map");

        // Act — the mover is its own `moverOwner`.
        let audience = who_see_me_move(fixture.map(), mover, &at, Some(mover));

        // Assert
        assert_eq!(
            audience,
            vec![bystander],
            "the driver never receives its own movement back"
        );
    }

    /// `if (IsInWorld())` — a unit that has left the map has no audience, not even its own session.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMessageToAllWhoSeeMeMove`
    #[tokio::test]
    async fn a_unit_off_the_map_has_no_audience() {
        // Arrange — a guid that was never placed.
        let mut fixture = TestMap::new();
        let _bystander = fixture.spawn_player(|_| {});
        let absent = ObjectGuid::from_raw(0xF130_0000_0000_BEEF);

        // Act
        let audience = who_see_me_move_here(fixture.map(), absent, None);

        // Assert
        assert!(audience.is_empty(), "an absent unit broadcasts nothing");
    }

    /// The rule reaching a real emitter: `Unit::StopMoving` runs `MoveSplineInit::Stop`, whose
    /// `moverOwner` is empty, so a halted PLAYER is sent its own stop. The site used to build its
    /// audience from "every player near me except me", which filtered out the one client that has to
    /// be told to stop running — a feared or confused body would keep playing its last leg.
    ///
    /// upstream: classic/src/game/Movement/MoveSplineInit.cpp `MoveSplineInit::Stop`
    #[tokio::test]
    async fn a_halted_player_is_sent_its_own_stop() {
        // Arrange — a player with a pending arrival (so the idempotent-stop guard lets the halt
        // through) and a separate onlooker.
        let mut fixture = TestMap::new();
        let mover = fixture.spawn_player(|_| {});
        let bystander = fixture.spawn_player(|_| {});
        fixture
            .map()
            .sim
            .motion_state
            .arrivals
            .insert(mover, (0, 0, Instant::now()));
        for who in [mover, bystander] {
            let _ = fixture.drain_packets(who);
        }

        // Act
        motion_state::stop_creature_movement(fixture.map(), mover);

        // Assert — both clients halt the body, the mover's own included.
        assert!(
            fixture
                .sent_opcodes(mover)
                .contains(&wire::opcodes::SMSG_MONSTER_MOVE),
            "the halted player's own client must be told to stop"
        );
        assert!(
            fixture
                .sent_opcodes(bystander)
                .contains(&wire::opcodes::SMSG_MONSTER_MOVE),
            "an onlooker halts the body too"
        );
    }

    /// The same rule at the other changed emitter: a CONFUSED PLAYER staggers through the wander leg
    /// builder, and that leg is a server-driven spline with an empty `moverOwner`. Its own client is
    /// the one that has to be told where the confusion is dragging it, and it is exactly the client
    /// the site's old "every player near me except me" audience removed.
    ///
    /// upstream: classic/src/game/MotionGenerators/ConfusedMovementGenerator.cpp over
    /// classic/src/game/Movement/MoveSplineInit.cpp `MoveSplineInit::Launch`
    #[tokio::test]
    async fn a_confused_players_wander_leg_reaches_its_own_client() {
        // Arrange — a confused player and a separate onlooker standing with it.
        let mut fixture = TestMap::new();
        let wanderer = fixture.spawn_player(|_| {});
        let bystander = fixture.spawn_player(|_| {});
        let origin = fixture
            .map()
            .sim
            .map
            .get(wanderer)
            .map(Entity::position)
            .expect("the wanderer is on the map");
        let now = Instant::now();
        fixture.map().sim.wander.units.insert(
            wanderer,
            crate::world::wander_state::Wander {
                origin,
                radius: 5.0,
                next_move_at: now,
                moves_left: 1,
                confused: true,
                walk: true,
            },
        );
        for who in [wanderer, bystander] {
            let _ = fixture.drain_packets(who);
        }

        // Act
        fixture.map().start_wander_leg(wanderer, now);

        // Assert
        assert!(
            fixture
                .sent_opcodes(wanderer)
                .contains(&wire::opcodes::SMSG_MONSTER_MOVE),
            "the staggering player's own client must be sent the leg"
        );
        assert!(
            fixture
                .sent_opcodes(bystander)
                .contains(&wire::opcodes::SMSG_MONSTER_MOVE),
            "an onlooker sees the stagger too"
        );
    }
}
