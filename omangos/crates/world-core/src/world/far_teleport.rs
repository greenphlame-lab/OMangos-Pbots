//! The far-teleport semaphore: `Player::m_semaphoreTeleport_Far`, and the one door every
//! cross-map transfer goes through to raise it.
//!
//! A near teleport is a relocation on the map that orders it, so [`MapState::teleport_player`]
//! can do the whole thing inline and raise `pending_teleports` — the near semaphore — as it goes.
//! A FAR teleport cannot: it awaits DB I/O (the aura and cooldown carry, the taxi and position
//! saves) that no `&mut MapState` dispatch may block on, so it is posted to the map's own command
//! channel as [`MapCommand::TeleportFar`](super::MapCommand::TeleportFar) and drained afterwards.
//!
//! Upstream defers in the same shape and for the same reason — a `TeleportTo` issued from inside
//! `Unit::Update` sets `m_bHasDelayedTeleport` and runs at the end of the map update — and the
//! line that makes the deferral invisible is the one immediately above it:
//!
//! ```text
//! if (!GetSession()->PlayerLogout() && SetDelayedTeleportFlagIfCan())
//! {
//!     SetSemaphoreTeleportFar(true);
//!     // lets save teleport destination for player
//!     m_teleport_dest = WorldLocation(mapid, x, y, z, orientation);
//!     …
//!     return true;
//! }
//! ```
//!
//! The semaphore goes up at the moment the transfer is *ordered*, not the moment it *runs*, and
//! `WorldSession::ProcessMovementInfo` opens with `if (plMover && plMover->IsBeingTeleported())
//! return false;`. So every packet the client already had in flight when it clicked the portal —
//! and a moving client emits a movement heartbeat roughly twice a second — is dropped rather than
//! applied to a player the server has already committed to moving.
//!
//! **What the gap actually was.** This map's command channel is FIFO, so a movement command that
//! *arrives* after the `TeleportFar` is posted drains after it too, by which point the player has
//! left the map and every relocation path already no-ops on the missing entity. The exposure is
//! the other side: a movement packet the session pushed *between* the teleport-ordering packet and
//! the drain — a heartbeat sent 10 ms after a portal click, sitting in the queue ahead of the
//! `TeleportFar` the portal's own handler then posts. That one was applied in full: it moved the
//! player on the map they were leaving and ran the whole `move_player` tail on them — area
//! triggers (which can order a *second*, contradictory teleport), aura interrupts, fall damage,
//! exploration credit, resting checks, and a movement relay to observers. The destination itself
//! survived, because the transfer overwrites `player.position` when it finally runs; the side
//! effects did not.
//!
//! **Why the flag is not cleared by a near teleport.** Upstream's near arm opens with
//! `SetSemaphoreTeleportFar(false)` ("lets reset far teleport flag if it wasn't reset during
//! chained teleports", `Player.cpp:2002`), which it can afford because its pending far teleport is
//! a stored *destination* that the near teleport overwrites — only one of the two ever happens.
//! Here the pending far teleport is a queued *command* that will still be drained, so dropping its
//! flag would reopen exactly the window above between the near acknowledgement and the transfer.
//! [`MapData::is_being_teleported`](super::MapData::is_being_teleported) ORs the two semaphores, so
//! a chained near-then-far teleport stays gated throughout either way.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` (:2068-2075) +
//! classic/src/game/MotionGenerators/MovementHandler.cpp `WorldSession::ProcessMovementInfo`
//! (:806-808)

use shared::ObjectGuid;
use tokio::sync::oneshot;

use super::area_lock::{self, AreaLockStatus};
use super::{AboardOffset, Entity, MapCommand, MapState};
use crate::entities::{self, Position};

/// `Map.dbc`'s `instance_type` for a dungeon, a raid and a battleground. upstream: `MAP_INSTANCE`,
/// `MAP_RAID`, `MAP_BATTLEGROUND` (classic/src/game/Server/DBCEnums.h).
const MAP_INSTANCE: u32 = 1;
const MAP_RAID: u32 = 2;
const MAP_BATTLEGROUND: u32 = 3;

impl MapState {
    /// Orders a cross-map transfer for `player`: raises the far-teleport semaphore now and queues
    /// the transfer itself, which drains after the current dispatch returns.
    ///
    /// Every cross-map teleport in the port goes through here — the portal and area-trigger paths,
    /// the GM `.tele`, the worldport command, the battleground port and its end-of-match eviction,
    /// the homebind eviction, the released ghost's cross-map graveyard, the transport crossing that
    /// carries its riders, the `Unstuck` spell, the DB script command, and the script-context API.
    /// [`MapState::teleport_player_far`](super::MapState::teleport_player_far) lowers the flag when
    /// the queued command reaches it.
    ///
    /// See the [module documentation](self) for why the flag is raised here rather than there.
    ///
    /// The lowering side is one line at the top of `teleport_player_far`, ahead of its own
    /// refusals — a charmed player, a departed session, a destination map outside the wire enum —
    /// because each of those leaves the player standing exactly where they are. Upstream never has
    /// a semaphore raised in that case at all (`TeleportTo` returns `false` on the charm guard long
    /// before either arm sets one), and a flag stranded up would freeze that player's movement for
    /// the rest of the session. Once the transfer does go through, `leave` takes the player off
    /// this map and `drop_session_state` clears both flags anyway.
    ///
    /// A teleport to another, non-battleground map that names no trigger of its own is asked the
    /// lock ladder first, over the destination map's entrance trigger: a level-20 character summoned
    /// to Blackrock Depths is refused exactly as at its door. A dungeon or raid destination waits for
    /// the registry's verdict ([`MapCommand::FarTeleportLocked`]), since only the registry sees the
    /// live copy; any other destination is answered here, on the character this map holds.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` — the
    /// `GetMapEntranceTrigger` + `GetAreaTriggerLockStatus` block (:1933-1951), then the far arm's
    /// `SetSemaphoreTeleportFar(true)` under `SetDelayedTeleportFlagIfCan()` (:2070)
    pub(super) fn begin_far_teleport(
        &mut self,
        player: ObjectGuid,
        dest: Position,
        ride: Option<AboardOffset>,
    ) {
        self.begin_far_teleport_guarded(player, dest, ride, false);
    }

    /// [`begin_far_teleport`](Self::begin_far_teleport) for the transfer that sends a player back
    /// from a destination that refused them on arrival: when the ladder turns them away from where
    /// they came from too, they go to their home bind instead.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `HandleMoveWorldportAckOpcode`'s `returnHomeFunc` — `if (!player->TeleportTo(old_loc))
    /// player->TeleportToHomebind();`
    pub(super) fn return_from_refused_arrival(&mut self, player: ObjectGuid, origin: Position) {
        if origin.map == self.sim.map_id {
            self.teleport_player(player, origin);
            return;
        }
        self.begin_far_teleport_guarded(player, origin, None, true);
    }

    fn begin_far_teleport_guarded(
        &mut self,
        player: ObjectGuid,
        dest: Position,
        ride: Option<AboardOffset>,
        home_on_refusal: bool,
    ) {
        if let Some(at) = self.far_teleport_entrance(player, dest.map) {
            let instance_type = self.sim.dbc.map_instance_type(dest.map);
            if matches!(instance_type, Some(MAP_INSTANCE | MAP_RAID)) {
                self.request_far_teleport_verdict(player, dest, ride, at, home_on_refusal);
                return;
            }
            let status = self.local_far_teleport_lock(player, &at, instance_type);
            if status != AreaLockStatus::Ok {
                self.refuse_far_teleport(player, &at, status, home_on_refusal);
                return;
            }
        }
        self.begin_far_teleport_through_trigger(player, dest, ride);
    }

    /// Orders the transfer with no lock ladder of its own: the area-trigger paths, whose trigger has
    /// already been asked (upstream's `TeleportTo(..., at)` with `at` set runs the ladder over that
    /// trigger, which the trigger handler has done).
    pub(super) fn begin_far_teleport_through_trigger(
        &mut self,
        player: ObjectGuid,
        dest: Position,
        ride: Option<AboardOffset>,
    ) {
        self.sim.far_teleports.insert(player);
        let _ = self
            .sim
            .self_tx
            .send(MapCommand::TeleportFar { player, dest, ride });
    }

    /// The trigger a teleport of `player` to `map` is judged by: the map's entrance trigger, when
    /// the teleport leaves this map for a map that is not a battleground. A Game Master in GM mode
    /// passes every rung, so none is looked up for them.
    ///
    /// upstream: `Player::TeleportTo` (:1934-1939) — `if (GetMapId() != mapid &&
    /// !mEntry->IsBattleGround() && !at) at = sObjectMgr.GetMapEntranceTrigger(mapid);`
    fn far_teleport_entrance(
        &self,
        player: ObjectGuid,
        map: u32,
    ) -> Option<entities::AreaTriggerTeleport> {
        if map == self.sim.map_id || !player.is_player() || self.sim.gm.mode.contains(&player) {
            return None;
        }
        let instance_type = self.sim.dbc.map_instance_type(map);
        if instance_type == Some(MAP_BATTLEGROUND) {
            return None;
        }
        entities::map_entrance_trigger(
            &self.sim.areatrigger_teleports,
            map,
            instance_type.is_some_and(|kind| kind != 0),
        )
        .cloned()
    }

    /// The ladder over `at` for a destination that is not a dungeon: every rung reads the character
    /// this map holds, and the map-state rungs never apply (`map->IsDungeon()` is false).
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetAreaTriggerLockStatus`
    fn local_far_teleport_lock(
        &self,
        player: ObjectGuid,
        at: &entities::AreaTriggerTeleport,
        instance_type: Option<u32>,
    ) -> AreaLockStatus {
        let Some(Entity::Player(sheet)) = self.sim.map.get(player) else {
            return AreaLockStatus::UnknownError;
        };
        let candidate = area_lock::LockCandidate {
            game_master: false,
            level: sheet.level,
            in_raid_group: self.group_is_raid(player),
            holds_required_item: at.required_item != 0 && sheet.count_item(at.required_item) > 0,
            holds_required_item2: at.required_item2 != 0 && sheet.count_item(at.required_item2) > 0,
            completed_required_quest: sheet.completed_quests.contains(&at.required_quest),
            visual_honor_rank: sheet.honor.rank().visual_rank,
            can_enter_new_instance: true,
            own_permanent_bind: None,
            current_map: self.sim.map_id,
        };
        let destination = area_lock::LockDestination {
            instance_type,
            bound_copy: None,
            live_copy: None,
        };
        let rules = area_lock::LockRules {
            ignore_level: self.sim.config.instance.ignore_level,
            ignore_raid: self.sim.config.instance.ignore_raid,
        };
        area_lock::area_trigger_lock_status(Some(at), &candidate, &destination, rules, false).0
    }

    /// Sends `player`'s sheet and the destination's entrance trigger to the registry, and posts its
    /// verdict back as [`MapCommand::FarTeleportLocked`]. The far semaphore goes up now, as the
    /// teleport is ordered, and comes down again on a refusal. The map never waits on the registry
    /// (see `request_dungeon_lock_verdict`).
    fn request_far_teleport_verdict(
        &mut self,
        player: ObjectGuid,
        dest: Position,
        ride: Option<AboardOffset>,
        at: entities::AreaTriggerTeleport,
        home_on_refusal: bool,
    ) {
        let Some(Entity::Player(sheet)) = self.sim.map.get(player) else {
            return;
        };
        let (reply, verdict) = oneshot::channel();
        self.sim.script_services.world.area_trigger_lock(
            Box::new(sheet.clone()),
            Box::new(at.clone()),
            false,
            reply,
        );
        self.sim.far_teleports.insert(player);
        let tx = self.sim.self_tx.clone();
        tokio::spawn(async move {
            if let Ok(status) = verdict.await {
                let _ = tx.send(MapCommand::FarTeleportLocked {
                    player,
                    dest,
                    ride,
                    at: Box::new(at),
                    status,
                    home_on_refusal,
                });
            } else {
                tracing::warn!(?player, "the registry dropped a far-teleport lock request");
            }
        });
    }

    /// The registry's verdict on a far teleport into a dungeon: the transfer goes ahead on `Ok`,
    /// otherwise it is refused as [`refuse_far_teleport`](Self::refuse_far_teleport) says. A player
    /// who left the map while the registry was answering is no longer this map's to move.
    ///
    /// upstream: `Player::TeleportTo` (:1942-1951)
    pub(super) fn finish_far_teleport_lock(
        &mut self,
        player: ObjectGuid,
        dest: Position,
        ride: Option<AboardOffset>,
        at: &entities::AreaTriggerTeleport,
        status: AreaLockStatus,
        home_on_refusal: bool,
    ) {
        self.sim.far_teleports.remove(&player);
        if !matches!(self.sim.map.get(player), Some(Entity::Player(_))) {
            return;
        }
        if status == AreaLockStatus::Ok {
            self.begin_far_teleport_through_trigger(player, dest, ride);
        } else {
            self.refuse_far_teleport(player, at, status, home_on_refusal);
        }
    }

    /// A refused far teleport: the player is told why, as at the door, and stays where they are —
    /// or, for the way back from a refused arrival, is sent to their home bind.
    ///
    /// upstream: `Player::TeleportTo`'s `SendTransferAbortedByLockStatus(...); return false;`, and
    /// `returnHomeFunc`'s `TeleportToHomebind()` on that `false`
    fn refuse_far_teleport(
        &mut self,
        player: ObjectGuid,
        at: &entities::AreaTriggerTeleport,
        status: AreaLockStatus,
        home_on_refusal: bool,
    ) {
        self.send_transfer_aborted_by_lock_status(player, at, status);
        if home_on_refusal && let Some(Entity::Player(sheet)) = self.sim.map.get(player) {
            let home = sheet.home;
            if home.map == self.sim.map_id {
                self.teleport_player(player, home);
            } else {
                self.begin_far_teleport_through_trigger(player, home, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::Entity;
    use crate::world::Outgoing;
    use crate::world::harness::TestMap;

    /// A `MovementInfo` carrying no flags — all these tests need is a well-formed packet.
    fn idle_movement() -> wire::MovementInfo {
        wire::MovementInfo::default()
    }

    /// A destination on another map — every assertion below only needs it to differ from the
    /// harness map's own id, which is 0.
    fn other_map(from: Position) -> Position {
        Position {
            map: 1,
            x: 500.0,
            y: 600.0,
            z: 700.0,
            ..from
        }
    }

    /// The window this module exists to close: a movement packet the client sent between the
    /// teleport-ordering packet and the queued transfer sits AHEAD of the transfer in the map's
    /// FIFO command channel, so it is dispatched while the player is still on the map. Upstream
    /// drops it — the far semaphore is already up by the time `ProcessMovementInfo` sees it.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::ProcessMovementInfo` (:806-808) over `Player::TeleportTo` (:2070)
    #[tokio::test]
    async fn a_heartbeat_queued_behind_an_ordered_far_teleport_never_moves_the_player() {
        // Arrange: a player standing still on this map.
        let mut fixture = TestMap::new();
        let player = fixture.spawn_player(|_| {});
        let standing = fixture
            .map()
            .sim
            .map
            .get(player)
            .map(Entity::position)
            .expect("the player is on the map");

        // Act: the transfer is ordered (the portal's handler), and only THEN does the movement
        // heartbeat the client had already sent get dispatched — the real ordering, since the
        // transfer itself is deferred onto the command channel.
        fixture
            .map()
            .begin_far_teleport(player, other_map(standing), None);
        fixture.map().move_by_client(
            player,
            Position {
                x: standing.x + 25.0,
                ..standing
            },
            true,
            false,
            false,
            None,
            idle_movement(),
            None,
        );

        // Assert: the stale packet moved nothing.
        assert_eq!(
            fixture.map().sim.map.get(player).map(Entity::position),
            Some(standing),
            "movement sent before the client processed an ordered far teleport is stale"
        );
    }

    /// The same player, the same packet, with no teleport ordered: the gate must be the teleport
    /// and not something else about the fixture, or the test above pins nothing.
    #[tokio::test]
    async fn the_same_heartbeat_moves_a_player_with_no_teleport_ordered() {
        // Arrange
        let mut fixture = TestMap::new();
        let player = fixture.spawn_player(|_| {});
        let standing = fixture
            .map()
            .sim
            .map
            .get(player)
            .map(Entity::position)
            .expect("the player is on the map");
        let moved = Position {
            x: standing.x + 25.0,
            ..standing
        };

        // Act
        fixture.map().move_by_client(
            player,
            moved,
            true,
            false,
            false,
            None,
            idle_movement(),
            None,
        );

        // Assert
        assert_eq!(
            fixture.map().sim.map.get(player).map(Entity::position),
            Some(moved),
            "an ordinary movement packet still relocates the player"
        );
    }

    /// A near teleport in flight must not be cancelled by ordering a far one: the port's pending
    /// far teleport is a queued command rather than upstream's stored destination, so the near
    /// arm's `SetSemaphoreTeleportFar(false)` has no counterpart here and BOTH semaphores stand.
    /// Acknowledging the near teleport therefore does not reopen the window.
    ///
    /// upstream: classic/src/game/Entities/Player.h `Player::IsBeingTeleported` (:1717)
    #[tokio::test]
    async fn acknowledging_a_near_teleport_does_not_unfreeze_a_pending_far_one() {
        // Arrange: a near teleport, then a far one ordered before the client acknowledged it.
        let mut fixture = TestMap::new();
        let player = fixture.spawn_player(|_| {});
        let standing = fixture
            .map()
            .sim
            .map
            .get(player)
            .map(Entity::position)
            .expect("the player is on the map");
        let nearby = Position {
            x: standing.x + 5.0,
            ..standing
        };
        fixture.map().teleport_player(player, nearby);
        fixture
            .map()
            .begin_far_teleport(player, other_map(standing), None);

        // Act: the client acknowledges the NEAR teleport, dropping that semaphore only, and then
        // sends a movement packet.
        fixture.map().teleport_acknowledged(player);
        fixture.map().move_by_client(
            player,
            Position {
                x: standing.x + 40.0,
                ..standing
            },
            true,
            false,
            false,
            None,
            idle_movement(),
            None,
        );

        // Assert: still frozen at the near teleport's destination — the far semaphore holds.
        assert_eq!(
            fixture.map().sim.map.get(player).map(Entity::position),
            Some(nearby),
            "the far semaphore outlives the near acknowledgement"
        );
    }

    /// The target a player was pointed at does not follow them off the map. `unit_target` reads
    /// the selection *ahead* of the melee victim, so an entry left behind here answered a stale
    /// guid on the map the player left — and the same guid again the next time they came back to
    /// it, since nothing on the return path recomputes a selection.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` — the far arm's
    /// `SetSelectionGuid(ObjectGuid())` (:2078)
    #[tokio::test]
    async fn a_far_teleport_leaves_no_selection_behind() {
        // Arrange: a player with a creature selected.
        let mut fixture = TestMap::new();
        let player = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        let standing = fixture
            .map()
            .sim
            .map
            .get(player)
            .map(Entity::position)
            .expect("the player is on the map");
        fixture.map().sim.selections.insert(player, victim);
        assert_eq!(
            fixture.map().sim.unit_target(player.raw()),
            victim.raw(),
            "the selection is what the target read answers with",
        );

        // Act
        fixture
            .map()
            .teleport_player_far(player, other_map(standing), None)
            .await;

        // Assert
        assert_eq!(
            fixture.map().sim.selections.get(&player),
            None,
            "the selection does not survive the map the player left",
        );
    }

    /// A player who walked away from the guards they angered is no longer contested. The near arm
    /// has always done this; the far arm — the portal, the boat, the hearthstone, every bot
    /// relocation across continents — did not, so a flagged player carried the flag to the next
    /// map and only lost it when the timer happened to lapse there.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` — the far arm's
    /// `UpdatePvPContested(false, true)` (:2082)
    #[tokio::test]
    async fn a_far_teleport_drops_the_contested_pvp_flag() {
        // Arrange: a contested player, mid-timer (so only the `overriding` arm can clear it).
        let mut fixture = TestMap::new();
        let player = fixture.spawn_player(|p| {
            p.player_flags |= crate::entities::PLAYER_FLAGS_CONTESTED_PVP;
            p.pvp.timer_contested_ms = 30_000;
        });
        let standing = fixture
            .map()
            .sim
            .map
            .get(player)
            .map(Entity::position)
            .expect("the player is on the map");
        let _ = fixture.drain_packets(player);

        // Act
        fixture
            .map()
            .teleport_player_far(player, other_map(standing), None)
            .await;

        // Assert: the player handed to the destination map carries no contested flag.
        let transferred = fixture
            .drain_packets(player)
            .into_iter()
            .find_map(|packet| match packet {
                Outgoing::TransferToMap { player } => Some(player),
                _ => None,
            })
            .expect("the transfer hands the player to the destination map");
        assert_eq!(
            transferred.player_flags & crate::entities::PLAYER_FLAGS_CONTESTED_PVP,
            0,
            "leaving the map drops the contested-PvP flag",
        );
    }

    /// The copy of the destination a transfer lands in. A teleport into a dungeon or raid that no
    /// caller stamped a copy on (a ritual summon, a script, a spell) asks for the copy the player or
    /// their group is bound to, else a new one — it never carries the id of the copy being left,
    /// which on another map names nothing (and from a continent, `0`, a phantom copy). A stamped
    /// copy (a GM summon into the summoner's copy) rides through, and a continent needs none.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo`'s far arm —
    /// `sMapMgr.CreateMap(mapid, this)` → classic/src/game/Maps/MapManager.cpp
    /// `MapManager::CreateInstance` (the player's or group's bound save, else a new instance id)
    #[tokio::test]
    async fn a_far_teleport_into_a_dungeon_asks_for_the_bound_or_a_fresh_copy() {
        const BRD: u32 = 230;
        async fn transferred_copy(stamp: Option<u32>, dest_map: u32) -> Option<u32> {
            let mut fixture = TestMap::new().with_dbc(|dbc| {
                dbc.push_map(BRD, 1, false);
                dbc.push_map(1, 0, false);
            });
            let player = fixture.spawn_player(|p| p.instance_id = Some(0));
            let standing = fixture
                .map()
                .sim
                .map
                .get(player)
                .map(Entity::position)
                .expect("the player is on the map");
            if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(player)
                && let Some(stamp) = stamp
            {
                p.instance_id = Some(stamp);
            }
            let _ = fixture.drain_packets(player);
            let dest = Position {
                map: dest_map,
                ..other_map(standing)
            };
            fixture.map().teleport_player_far(player, dest, None).await;
            fixture
                .drain_packets(player)
                .into_iter()
                .find_map(|packet| match packet {
                    Outgoing::TransferToMap { player } => Some(player.instance_id),
                    _ => None,
                })
                .expect("the transfer hands the player to the destination map")
        }
        assert_eq!(
            Box::pin(transferred_copy(None, BRD)).await,
            Some(entities::FRESH_INSTANCE),
            "an unstamped summon into a dungeon resolves through the binds, not copy 0"
        );
        assert_eq!(
            Box::pin(transferred_copy(Some(42), BRD)).await,
            Some(42),
            "a stamped copy rides through"
        );
        assert_eq!(
            Box::pin(transferred_copy(None, 1)).await,
            Some(0),
            "a continent has its one copy"
        );
    }

    /// The other half of raising a flag at order time: a transfer that refuses when it finally
    /// runs must put the flag back down. A charmed player is refused by `TeleportTo`'s
    /// `HasCharmer()` guard — upstream returns `false` there long before any semaphore is set, so
    /// the player is left free to move. A flag stranded up would freeze them for the session.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` (:1916)
    #[tokio::test]
    async fn a_refused_far_teleport_lowers_the_flag_it_raised() {
        // Arrange: a player possessed by another, so the far transfer will refuse.
        let mut fixture = TestMap::new();
        let possessor = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_player(|_| {});
        fixture.map().take_charm_of(possessor, victim, true, &[]);
        let standing = fixture
            .map()
            .sim
            .map
            .get(victim)
            .map(Entity::position)
            .expect("the victim is on the map");

        // Act: order the transfer, then run it — it refuses on the charm guard.
        fixture
            .map()
            .begin_far_teleport(victim, other_map(standing), None);
        fixture
            .map()
            .teleport_player_far(victim, other_map(standing), None)
            .await;

        // Assert: no longer flagged, so the victim's movement is live again.
        assert!(
            !fixture.map().sim.is_being_teleported(victim),
            "a refused transfer leaves no semaphore behind"
        );
    }
    /// A trigger table holding one entrance into `map`, gated as `gate` says.
    fn entrance_into(
        map: u32,
        gate: impl FnOnce(&mut entities::AreaTriggerTeleport),
    ) -> std::collections::HashMap<u32, entities::AreaTriggerTeleport> {
        let mut at = entities::AreaTriggerTeleport {
            entry: 4_100,
            target: Position {
                map,
                zone: 0,
                x: 1.0,
                y: 2.0,
                z: 3.0,
                orientation: 0.0,
            },
            required_level: 0,
            required_item: 0,
            required_item2: 0,
            required_quest: 0,
            condition_id: 0,
            status_failed_text: crate::locales::LocaleText::default(),
        };
        gate(&mut at);
        std::collections::HashMap::from([(at.entry, at)])
    }

    /// Whether a `TeleportFar` for `player` has been queued.
    fn transfer_queued(fixture: &mut TestMap, player: ObjectGuid) -> bool {
        fixture.drain_self_commands().iter().any(|command| {
            matches!(command, MapCommand::TeleportFar { player: who, .. } if *who == player)
        })
    }

    /// A teleport that names no trigger — a summon, a script, a spell — is judged by the
    /// destination map's entrance trigger, as walking through its door would be: a quest-gated
    /// entrance turns away a character who has not done the quest, and lets one who has through.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` (:1933-1951)
    #[tokio::test]
    async fn a_far_teleport_with_no_trigger_is_judged_by_the_destination_entrance() {
        const QUEST: u32 = 7_777;
        let mut fixture = TestMap::new()
            .with_dbc(|dbc| dbc.push_map(1, 0, false))
            .with_areatrigger_teleports(entrance_into(1, |at| at.required_quest = QUEST));
        let player = fixture.spawn_player(|_| {});
        let standing = fixture
            .map()
            .sim
            .map
            .get(player)
            .map(Entity::position)
            .expect("the player is on the map");

        fixture
            .map()
            .begin_far_teleport(player, other_map(standing), None);
        assert!(!transfer_queued(&mut fixture, player), "refused");
        assert!(
            !fixture.map().sim.is_being_teleported(player),
            "and free to move"
        );

        if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(player) {
            p.completed_quests.insert(QUEST);
        }
        fixture
            .map()
            .begin_far_teleport(player, other_map(standing), None);
        assert!(transfer_queued(&mut fixture, player), "admitted");
    }

    /// A no-trigger teleport into a dungeon waits for the registry's verdict on the dungeon's
    /// entrance: a level-20 character summoned to a level-40 dungeon is refused with the door's
    /// level message and never transfers.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` (:1933-1951) →
    /// `GetAreaTriggerLockStatus` (`AREA_LOCKSTATUS_TOO_LOW_LEVEL`) →
    /// `SendTransferAbortedByLockStatus`
    #[tokio::test]
    async fn a_far_teleport_into_a_dungeon_asks_the_registry_and_honours_a_refusal() {
        const BRD: u32 = 230;
        let mut fixture = TestMap::new()
            .with_dbc(|dbc| dbc.push_map(BRD, 1, false))
            .with_areatrigger_teleports(entrance_into(BRD, |at| at.required_level = 40));
        let player = fixture.spawn_player(|p| p.level = 20);
        let standing = fixture
            .map()
            .sim
            .map
            .get(player)
            .map(Entity::position)
            .expect("the player is on the map");
        let dest = Position {
            map: BRD,
            ..other_map(standing)
        };

        fixture.map().begin_far_teleport(player, dest, None);
        assert!(
            !transfer_queued(&mut fixture, player),
            "not before a verdict"
        );
        let mut asked = 0;
        for command in fixture.drain_world_commands() {
            if let super::super::WorldCommand::AreaTriggerLock { at, reply, .. } = command {
                assert_eq!(
                    at.target.map, BRD,
                    "the dungeon's entrance is the door asked"
                );
                asked += 1;
                let _ = reply.send(AreaLockStatus::TooLowLevel);
            }
        }
        assert_eq!(asked, 1, "the registry is asked once");
        let mut verdicts = Vec::new();
        for _ in 0..50 {
            tokio::task::yield_now().await;
            verdicts.extend(fixture.drain_self_commands());
            if !verdicts.is_empty() {
                break;
            }
        }
        let _ = fixture.drain_packets(player);
        for command in verdicts {
            if let MapCommand::FarTeleportLocked {
                player: who,
                dest,
                ride,
                at,
                status,
                home_on_refusal,
            } = command
            {
                fixture.map().finish_far_teleport_lock(
                    who,
                    dest,
                    ride,
                    &at,
                    status,
                    home_on_refusal,
                );
            }
        }

        assert!(!transfer_queued(&mut fixture, player), "refused");
        assert!(!fixture.map().sim.is_being_teleported(player));
        assert!(
            fixture
                .sent_opcodes(player)
                .contains(&wire::opcodes::SMSG_AREA_TRIGGER_MESSAGE),
            "told why"
        );
    }

    /// A player whose arrival the registry refused is sent straight back to where the transfer took
    /// them from, into the copy they left.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `HandleMoveWorldportAckOpcode` (:120-129) → `returnHomeFunc` (`TeleportTo(old_loc)`)
    #[tokio::test]
    async fn a_refused_arrival_is_sent_back_to_where_it_came_from() {
        let mut fixture = TestMap::new();
        let player = fixture.spawn_player(|_| {});
        let standing = fixture
            .map()
            .sim
            .map
            .get(player)
            .map(Entity::position)
            .expect("the player is on the map");
        let origin = other_map(standing);
        if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(player) {
            p.transfer_origin = Some((origin, 7));
            p.arrival_refused = true;
        }

        fixture.map().worldport_arrival(player);

        let back = fixture.drain_self_commands().into_iter().any(|command| {
            matches!(command, MapCommand::TeleportFar { player: who, dest, .. }
                if who == player && dest.map == origin.map && (dest.x - origin.x).abs() < 1e-3)
        });
        assert!(back, "sent back to the origin");
        let (instance, refused) = match fixture.map().sim.map.get(player) {
            Some(Entity::Player(p)) => (p.instance_id, p.arrival_refused),
            _ => (None, true),
        };
        assert_eq!(instance, Some(7), "into the copy they left");
        assert!(!refused, "the refusal is spent");
    }

    /// A bot host that hands back a marker AI (the guid's low bits) on `bot_left` and reports what
    /// `bot_entered` received over `entered`.
    struct CarryHost {
        entered: std::sync::mpsc::Sender<(u64, Option<u32>)>,
    }

    impl crate::bot_host::BotHost for CarryHost {
        fn tick_bots(&mut self, _map: &mut dyn crate::bot_host::MapAccess, _now_ms: u64) {}
        fn bot_entered(&mut self, guid: u64, carried: Option<crate::bot_host::BotAiCarry>) {
            let marker = carried.and_then(crate::bot_host::BotAiCarry::downcast::<u32>);
            self.entered
                .send((guid, marker))
                .expect("the test holds the receiver");
        }
        fn bot_left(&mut self, guid: u64) -> Option<crate::bot_host::BotAiCarry> {
            Some(crate::bot_host::BotAiCarry::new(
                u32::try_from(guid & 0xFFFF).expect("a small counter"),
            ))
        }
        fn run_factory(
            &mut self,
            _map: &mut dyn crate::bot_host::MapAccess,
            _guid: u64,
            _incremental: bool,
            _target_level: Option<u32>,
        ) {
        }
        fn run_refresh(&mut self, _map: &mut dyn crate::bot_host::MapAccess, _guid: u64) {}
        fn run_factory_op(
            &mut self,
            _map: &mut dyn crate::bot_host::MapAccess,
            _guid: u64,
            _op: crate::bot_host::FactoryOp,
        ) {
        }
        fn toggle_self_bot(&mut self, _guid: u64) -> crate::bot_host::SelfBotOutcome {
            crate::bot_host::SelfBotOutcome::FeatureDisabled
        }
        fn set_self_bot(&mut self, _guid: u64, _on: bool) -> bool {
            false
        }
        fn deliver_chat(
            &mut self,
            _map: &mut dyn crate::bot_host::MapAccess,
            _bot: u64,
            _chat: crate::bot_host::BotChat<'_>,
        ) {
        }
        #[cfg(feature = "inspect")]
        fn bot_count(&self) -> usize {
            0
        }
        #[cfg(feature = "bot-debug")]
        fn list_bots(&self) -> Vec<crate::inspect::BotSummary> {
            Vec::new()
        }
        #[cfg(feature = "bot-debug")]
        fn snapshot_bot(
            &self,
            _guid: u64,
            _sections: crate::inspect::BotSections,
        ) -> Option<crate::inspect::BotBrainSnapshot> {
            None
        }
        #[cfg(feature = "bot-debug")]
        fn set_trace_enabled(&mut self, _guid: u64, _on: bool) {}
    }

    /// A bot's far teleport carries its AI on the transferred `Player`, and the destination map
    /// hands that same AI to its own host on entry — instead of the destination building a fresh
    /// one. A logout carries nothing. upstream: the `PlayerbotAI` is owned by the `Player`, so
    /// `TeleportTo` → `HandleTeleportAck` keeps the same AI object.
    #[tokio::test]
    async fn a_bots_far_teleport_carries_its_ai_to_the_destination_host() {
        // Arrange: a bot on a map with a bot host, and a destination map with its own.
        let (tx, rx) = std::sync::mpsc::channel();
        let mut source = TestMap::new();
        let bot = source.spawn_player(|p| p.is_bot = true);
        source.map().bot_host = Some(Box::new(CarryHost {
            entered: tx.clone(),
        }));
        let mut destination = TestMap::new();
        destination.map().bot_host = Some(Box::new(CarryHost { entered: tx }));
        let marker = u32::try_from(bot.raw() & 0xFFFF).ok();

        // Act: the far-teleport pair — leave as a transfer, enter the destination.
        let player = source
            .map()
            .leave(bot, false)
            .await
            .expect("the teleporting bot is handed back");
        assert!(
            player.clone().bot_ai.take().is_none(),
            "a snapshot clone never duplicates the AI"
        );
        let (session, _session_rx) = crate::session_channel::session_channel(0, "bot");
        destination
            .map()
            .enter(player, session, crate::world::EnterState::default());

        // Assert
        assert_eq!(rx.try_recv().ok(), Some((bot.raw(), marker)));
    }

    /// A bot that logs out keeps nothing on its `Player`: the AI dies with the session.
    #[tokio::test]
    async fn a_bot_logout_carries_no_ai() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut source = TestMap::new();
        let bot = source.spawn_player(|p| p.is_bot = true);
        source.map().bot_host = Some(Box::new(CarryHost { entered: tx }));

        let mut player = source
            .map()
            .leave(bot, true)
            .await
            .expect("the player is handed back");

        assert!(player.bot_ai.take().is_none());
    }
}
