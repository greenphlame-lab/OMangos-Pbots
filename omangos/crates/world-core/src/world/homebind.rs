//! Homebind eviction — throwing a player out of an instance they are no longer eligible for.
//!
//! A dungeon copy is held by a *bind*: the party's, or the player's own. Lose the bind while you are
//! standing inside the copy — leave the party, get kicked, watch it collapse under you — and you are
//! trespassing. The reference does not teleport you on the spot. It starts a **one-minute
//! countdown**, shows it to the client with `SMSG_RAID_GROUP_ONLY` (see
//! [`wire::homebind`] for why that name is a lie), and only then sends you to your home bind. Rejoin
//! the party in that minute and the countdown is retracted.
//!
//! The mechanism is three cooperating pieces:
//!
//! 1. **The flag.** [`entities::Player::instance_valid`] — upstream's `m_InstanceValid`. `true`
//!    everywhere by default; the world registry clears it when group membership moves under a player
//!    standing in a dungeon ([`leaving_the_group_invalidates`]), sets it again when a rejoin
//!    re-covers the copy they are in ([`joining_the_group_revalidates`]), and clears it for everyone
//!    in a raid copy whose map resets globally (see below).
//! 2. **The countdown.** [`entities::Player::homebind_timer_ms`] — upstream's `m_HomebindTimer`,
//!    advanced once per map tick by [`homebind_step`], which is a transcription of
//!    `Player::UpdateHomebindTime` and the only place the packet's content is decided.
//! 3. **The two exits.** The countdown running out ([`tick_homebind_eviction`]), and logging out
//!    while ineligible ([`logout_relocates_home`]) — upstream teleports home on both, because
//!    otherwise a logout would park you inside a copy you cannot re-enter.
//!
//! # The fourth writer
//!
//! There is one more, and it lives elsewhere: `DungeonMap::Reset(INSTANCE_RESET_GLOBAL)` invalidates
//! everyone still inside when a raid map's **global** reset comes due, and it is
//! [`super::instance::global_instance_reset`], driven by [`super::raid_reset`] — the
//! `_ResetOrWarnAll` scheduler that also owns `SMSG_RAID_INSTANCE_MESSAGE`. It is what makes the
//! countdown below land on a raider at exactly the right moment: the ladder's last rung fires one
//! minute before the reset instant, which is the minute this module's timer counts.
//!
//! It is specifically *not* [`super::instance::reset_expired_instances`], which looks like a fit and
//! is not: that function models `MapPersistentStateManager::_ResetInstance`, whose reset method is
//! `INSTANCE_RESET_RESPAWN_DELAY`, and `DungeonMap::Reset` invalidates on `INSTANCE_RESET_GLOBAL`
//! *only* — the per-copy reset leaves occupants alone and merely defers, which is exactly what
//! `reset_expired_instances` already does. Hanging the eviction there would have been a divergence
//! dressed as completeness.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::UpdateHomebindTime` (:17694);
//! classic/src/game/Groups/Group.cpp `Group::_homebindIfInstance` (:1470) + `Group::AddMember`
//! (:880-885); classic/src/game/Server/WorldSession.cpp `WorldSession::LogoutPlayer` (:673)

use std::collections::HashMap;

use db::PgPool;
use shared::ObjectGuid;

use super::{Entity, MapHandle, MapState, OnlinePlayer, now_unix};
use crate::entities;
use crate::groups;

/// What one tick of the eviction clock decides. The map applies it; nothing here touches state, so
/// every branch of `Player::UpdateHomebindTime` is decidable in a unit test.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateHomebindTime` (:17694-17730)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HomebindStep {
    /// Eligible and no countdown showing — the overwhelmingly common case, and silent.
    /// upstream: the `if (m_InstanceValid || IsGameMaster())` arm with `m_HomebindTimer == 0`.
    Idle,
    /// Eligible again while a countdown was showing: zero the timer and tell the client to drop the
    /// warning. upstream: the same arm's `if (m_HomebindTimer)` "hide reminder" packet.
    Retract,
    /// Ineligible with no countdown yet: arm it and show the client the minute.
    /// upstream: the `else` arm — `m_HomebindTimer = 60000` plus the packet.
    Arm,
    /// Ineligible, countdown still running: this is what is left after `elapsed_ms`. No packet —
    /// the client runs its own clock from the one it was given.
    /// upstream: `m_HomebindTimer -= time`.
    Running(u32),
    /// The countdown expired: teleport the player to their home bind. The timer is deliberately
    /// *not* cleared here, exactly as upstream leaves `m_HomebindTimer` alone across the
    /// `TeleportTo` — arriving somewhere eligible is what turns it into a [`Retract`](Self::Retract)
    /// on the next tick, which is the packet that clears the client's countdown.
    /// upstream: `if (time >= m_HomebindTimer) TeleportTo(m_homebindMapId, …)`.
    Evict,
}

/// One tick of `Player::UpdateHomebindTime`, as a decision.
///
/// `is_gm` is upstream's `IsGameMaster()` — a GM standing in a copy they have no claim to is never
/// evicted, and short-circuits to the eligible arm exactly as if the flag were set.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateHomebindTime` (:17694)
#[must_use]
pub(crate) fn homebind_step(
    instance_valid: bool,
    is_gm: bool,
    timer_ms: u32,
    elapsed_ms: u32,
) -> HomebindStep {
    if instance_valid || is_gm {
        // The reference resets the timer on this arm whether or not it was running; only a timer
        // that WAS running produces a packet, because only then does the client have a warning up.
        if timer_ms == 0 {
            return HomebindStep::Idle;
        }
        return HomebindStep::Retract;
    }
    if timer_ms == 0 {
        return HomebindStep::Arm;
    }
    // `time >= m_HomebindTimer`, not `>`: a tick that lands exactly on zero evicts rather than
    // leaving a zero timer behind, which would re-arm a fresh minute on the tick after.
    if elapsed_ms >= timer_ms {
        return HomebindStep::Evict;
    }
    HomebindStep::Running(timer_ms - elapsed_ms)
}

/// Whether losing the group evicts a player from where they stand — `Group::_homebindIfInstance`.
///
/// `own_bind` is the player's *own* bind for the map they are standing on
/// ([`entities::character_bind_for_map`]), and only a **permanent** one saves them: a temporary
/// personal bind is the copy following them around, not a claim that outlives the party. `true`
/// means clear the flag; `false` means leave it alone (upstream's guard writes nothing on the miss,
/// so a player who was already counting down keeps counting down).
///
/// The GM guard is upstream's and lives at the applying end, not here — the runtime `.gm` state is
/// map-side ([`MapState`]'s `gm.mode`), not something the world registry mirrors faithfully enough
/// to decide on. See [`MapState::set_instance_validity`].
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::_homebindIfInstance` (:1470-1483)
#[must_use]
pub(crate) fn leaving_the_group_invalidates(
    on_dungeon_map: bool,
    own_bind: Option<entities::InstanceBind>,
) -> bool {
    on_dungeon_map && !own_bind.is_some_and(|(_, permanent)| permanent)
}

/// Whether joining a group re-covers the copy the joiner is standing in — `Group::AddMember`'s
/// "if the same group invites the player back, cancel the homebind timer" arm.
///
/// The test is identity, not existence: the group's bind for this map has to be the *same copy* the
/// player is standing in. A party that holds a different copy of the same map does not rescue you,
/// and neither does a party that holds none — in both cases upstream writes nothing, so a player
/// already counting down keeps counting down and a player who was fine stays fine. That asymmetry is
/// why this is a separate predicate from [`leaving_the_group_invalidates`] rather than one
/// "recompute eligibility" rule: recomputing would evict a solo player who was standing in their own
/// copy and merely accepted an invite.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::AddMember` (:880-885)
#[must_use]
pub(crate) fn joining_the_group_revalidates(
    group_bind: Option<entities::InstanceBind>,
    standing_in: u32,
) -> bool {
    group_bind.is_some_and(|(instance_id, _)| instance_id == standing_in)
}

/// Whether logging out relocates the player to their home bind first.
///
/// Upstream runs this before the character is saved, so an ineligible player does not persist a
/// position inside a copy they can no longer enter — they would log back in trespassing, with the
/// countdown re-armed, forever. A GM is exempt on the same terms as everywhere else.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::LogoutPlayer` (:673) —
/// `if (!_player->m_InstanceValid && !_player->IsGameMaster()) _player->TeleportToHomebind();`
#[must_use]
pub(crate) fn logout_relocates_home(instance_valid: bool, is_gm: bool) -> bool {
    !instance_valid && !is_gm
}

/// Restores a player's eligibility as they are placed on a map, whichever map it is.
///
/// Both of upstream's arms agree on `true` and between them cover every arrival: `DungeonMap::Add`
/// sets `m_InstanceValid = true` unconditionally for an instance destination, and the worldport ack
/// sets it for a non-instance one. Without this an evicted player would arrive at their home bind
/// still marked ineligible and be evicted again from the continent, forever.
///
/// The countdown is deliberately **not** cleared. A player who flees a copy mid-countdown has a
/// warning on screen that only a retraction takes down, and the retraction is what the first tick at
/// the destination produces — precisely because the timer is still running when they land.
///
/// upstream: classic/src/game/Maps/Map.cpp `DungeonMap::Add` (:2134) +
/// classic/src/game/MotionGenerators/MovementHandler.cpp `HandleMoveWorldportAckOpcode` (:134-135)
pub(crate) fn restore_eligibility_on_entry(player: &mut entities::Player) {
    player.instance_valid = true;
}

impl MapState {
    /// Moves a departing player to their home bind when they are logging out of a copy they are no
    /// longer entitled to, so the position persisted moments later is one they can log back into.
    /// Without it the character saves inside the copy, logs back in trespassing, and re-arms the
    /// countdown on every session for as long as the bind stays lost.
    ///
    /// `logging_out` is what separates the two ways a player leaves a map: a teleport out is exempt
    /// because the destination is about to overwrite the position anyway, and arriving there
    /// re-validates them.
    ///
    /// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::LogoutPlayer` (:672-677)
    pub(crate) fn relocate_ineligible_logout(
        &self,
        player: &mut entities::Player,
        logging_out: bool,
    ) {
        if !logging_out {
            return;
        }
        if !logout_relocates_home(
            player.instance_valid,
            self.sim.gm.mode.contains(&player.guid),
        ) {
            return;
        }
        tracing::info!(
            guid = ?player.guid,
            map_id = self.sim.map_id,
            "logging out of a copy the character is no longer entitled to; saving at the home bind"
        );
        player.position = player.home;
    }
}

/// Re-decides eligibility for everyone whose group membership just moved, and tells their map.
///
/// `before` is each candidate paired with the group id they held **before** the request ran; the
/// caller must snapshot it beforehand, because a player who left is no longer reachable from the
/// group they left. Comparing it against the registry now is what separates upstream's two writers,
/// which must stay separate:
///
/// * a player whose group changed from something to something else **left** one — run
///   [`leaving_the_group_invalidates`] (`Group::RemoveMember` → `_homebindIfInstance`, and
///   `Group::Disband`, which runs it for every member at once — a collapse shows up here as every
///   member transitioning to `None`);
/// * a player who now holds a group they did not before **joined** one — run
///   [`joining_the_group_revalidates`] (`Group::AddMember`).
///
/// A player merely watching a groupmate leave transitions nowhere and is left entirely alone, which
/// is upstream: `_homebindIfInstance` is called on the departing member, not the survivors. Rolling
/// the two into one "recompute eligibility" rule would be wrong in a way that matters — it would
/// evict a solo player standing in their own copy for the crime of accepting an invite.
///
/// The inviter on a freshly created party transitions `None -> Some` too and so takes the join arm.
/// That arm can only ever set eligibility to `true`, and a player who just created a group is
/// already eligible where they stand, so it is a no-op either way; it is not worth a special case.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::RemoveMember` (:461) / `Group::Disband`
/// (:554) / `Group::AddMember` (:880-885)
pub(crate) async fn reconcile_group_eligibility(
    pool: &PgPool,
    dbc: &dbc::Dbc,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    group_registry: &groups::GroupRegistry,
    before: &[(ObjectGuid, Option<u32>)],
) {
    let now = now_unix();
    for &(guid, was_in) in before {
        let is_in = group_registry.group_id_of(guid);
        if is_in == was_in {
            continue;
        }
        let Some(entry) = online.get(&guid) else {
            continue;
        };
        let Some(handle) = maps.get(&(entry.map_id, entry.instance_id)) else {
            continue;
        };
        if was_in.is_some() {
            // The player's OWN bind for the map they are standing on — only a permanent one is a
            // claim that survives the party.
            let own = entities::character_bind_for_map(pool, guid.counter(), entry.map_id, now)
                .await
                .unwrap_or_else(|err| {
                    tracing::error!(
                        ?err,
                        ?guid,
                        map = entry.map_id,
                        "could not read a leaver's own instance bind; treating it as absent"
                    );
                    None
                });
            if leaving_the_group_invalidates(
                super::instance::map_is_dungeon(dbc, entry.map_id),
                own,
            ) {
                handle.instance_validity(guid, false);
            }
        }
        if let Some(group_id) = is_in {
            let group_bind = entities::group_bind_for_map(pool, group_id, entry.map_id, now)
                .await
                .unwrap_or_else(|err| {
                    tracing::error!(
                        ?err,
                        ?guid,
                        group_id,
                        map = entry.map_id,
                        "could not read the joined group's instance bind; treating it as absent"
                    );
                    None
                });
            if joining_the_group_revalidates(group_bind, entry.instance_id) {
                handle.instance_validity(guid, true);
            }
        }
    }
}

impl MapState {
    /// Applies the world registry's eligibility verdict to a resident player.
    ///
    /// The GM guard sits here rather than in [`leaving_the_group_invalidates`] because `.gm on` is
    /// map-side runtime state: upstream's `_homebindIfInstance` refuses to clear the flag for a game
    /// master, so a GM who leaves a party inside a dungeon is never marked ineligible in the first
    /// place — as distinct from the second, independent GM guard in [`homebind_step`], which only
    /// stops the *countdown* and would leave the flag false behind it.
    ///
    /// Re-validating is unconditional: upstream's `AddMember` arm has no game-master test.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::_homebindIfInstance` (:1472) +
    /// `Group::AddMember` (:882)
    pub(crate) fn set_instance_validity(&mut self, player: ObjectGuid, valid: bool) {
        if !valid && self.sim.gm.mode.contains(&player) {
            return;
        }
        if let Some(Entity::Player(resident)) = self.sim.map.get_mut(player) {
            resident.instance_valid = valid;
        }
    }
}

/// Advances every resident player's eviction clock by `elapsed_ms`, sending the countdown packets
/// and teleporting whoever ran out of time.
///
/// Runs unconditionally, on every map — upstream calls `UpdateHomebindTime` from `Player::Update`
/// with no map-kind guard, and it has to, because the retraction that clears a fleeing player's
/// countdown is delivered on the *continent* they fled to.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::Update` (:1584) →
/// `Player::UpdateHomebindTime`
pub(crate) fn tick_homebind_eviction(world: &mut MapState, elapsed_ms: u32) {
    // Collect first: the loop below sends packets and queues teleports through `&self`/`&mut self`
    // methods, which cannot run while the entity map is borrowed.
    let residents: Vec<(ObjectGuid, HomebindStep)> = world
        .sim
        .sessions
        .keys()
        // A player whose teleport is already in flight is skipped entirely: the eviction below does
        // NOT clear the timer, so it decides `Evict` again on the very next tick and would queue a
        // second transfer behind the first. Upstream needs no such guard because its delayed
        // teleport is a stored DESTINATION (`m_teleport_dest` + `m_bHasDelayedTeleport`) that a
        // repeat `TeleportTo` merely overwrites, executed once at the end of `Player::Update`;
        // this port queues a command per call, so the semaphore has to stand in for that.
        // upstream: classic/src/game/Entities/Player.h `Player::SetDelayedTeleportFlagIfCan`
        // (:2478-2483) + classic/src/game/Entities/Player.cpp `Player::UpdateHomebindTime` (:17694),
        // which re-calls `TeleportTo` every tick until the transfer runs.
        .filter(|guid| !world.sim.is_being_teleported(**guid))
        .filter_map(|&guid| match world.sim.map.get(guid) {
            Some(Entity::Player(player)) => Some((
                guid,
                homebind_step(
                    player.instance_valid,
                    world.sim.gm.mode.contains(&guid),
                    player.homebind_timer_ms,
                    elapsed_ms,
                ),
            )),
            _ => None,
        })
        // `Idle` is every player on every tick in the normal case; drop it before allocating any
        // per-player work.
        .filter(|(_, step)| *step != HomebindStep::Idle)
        .collect();
    for (guid, step) in residents {
        match step {
            // Filtered out above.
            HomebindStep::Idle => {}
            HomebindStep::Retract => {
                set_timer(world, guid, 0);
                send_countdown(world, guid, 0);
            }
            HomebindStep::Arm => {
                set_timer(world, guid, wire::server::homebind::HOMEBIND_EVICTION_MS);
                send_countdown(world, guid, wire::server::homebind::HOMEBIND_EVICTION_MS);
                tracing::debug!(
                    ?guid,
                    map = world.sim.map_id,
                    instance = world.sim.instance_id,
                    "player is no longer eligible for this copy; evicting to the home bind in 60s"
                );
            }
            HomebindStep::Running(left) => set_timer(world, guid, left),
            HomebindStep::Evict => {
                let Some(Entity::Player(player)) = world.sim.map.get(guid) else {
                    continue;
                };
                let home = player.home;
                // Always a cross-map hop in practice (a dungeon's home bind is on a continent), but
                // the same-map arm is kept for a home bind that somehow shares the map — sending
                // `TeleportFar` to the map you are already on would tear the player down and re-add
                // them for nothing.
                if home.map == world.sim.map_id {
                    // `teleport_player` raises the near-teleport flag itself.
                    world.teleport_player(guid, home);
                } else {
                    // `begin_far_teleport` raises the far-teleport flag, which is what keeps the
                    // filter above holding until the queued command is drained.
                    world.begin_far_teleport(guid, home, None);
                }
            }
        }
    }
}

/// Writes back a resident's countdown. A player who vanished between the collect and the apply is a
/// no-op.
fn set_timer(world: &mut MapState, guid: ObjectGuid, timer_ms: u32) {
    if let Some(Entity::Player(player)) = world.sim.map.get_mut(guid) {
        player.homebind_timer_ms = timer_ms;
    }
}

/// Shows (`timer_ms > 0`) or retracts (`0`) the client's eviction countdown.
fn send_countdown(world: &MapState, guid: ObjectGuid, timer_ms: u32) {
    let (opcode, body) = wire::server::homebind::raid_group_only(
        timer_ms,
        wire::server::homebind::ERR_RAID_GROUP_NONE,
    );
    world.send_raw(guid, opcode, body);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::MapCommand;

    use crate::world::harness::TestMap;

    /// One 500 ms map tick's worth of the eviction clock, the way [`MapState::tick`] drives it.
    const TICK_MS: u32 = 500;

    /// The bodies of every `SMSG_RAID_GROUP_ONLY` sent to `who` since the last drain, oldest first.
    /// Everything else the map sent is ignored — a tick emits plenty.
    fn countdowns(fixture: &mut TestMap, who: ObjectGuid) -> Vec<Vec<u8>> {
        fixture
            .drain_packets(who)
            .into_iter()
            .filter_map(|packet| match packet {
                super::super::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_RAID_GROUP_ONLY =>
                {
                    Some(body)
                }
                _ => None,
            })
            .collect()
    }

    /// The silent case, which is every player on every tick outside a dungeon: eligible, nothing
    /// running, nothing sent.
    #[test]
    fn an_eligible_player_with_no_countdown_is_silent() {
        // Arrange / Act / Assert.
        assert_eq!(
            homebind_step(true, false, 0, 500),
            HomebindStep::Idle,
            "an eligible player with no timer must not produce a packet"
        );
    }

    /// Becoming eligible again while the client is showing a countdown retracts it. This is the arm
    /// that makes a rejoin — and a flight out of the copy — visible to the player.
    #[test]
    fn regaining_eligibility_retracts_a_running_countdown() {
        // Arrange: half a minute already burned off.
        // Act / Assert.
        assert_eq!(
            homebind_step(true, false, 30_000, 500),
            HomebindStep::Retract
        );
    }

    /// A game master short-circuits to the eligible arm: never armed, and a countdown they somehow
    /// carry is retracted rather than run down.
    #[test]
    fn a_game_master_is_never_evicted_and_has_any_countdown_retracted() {
        // Arrange / Act / Assert: ineligible on paper, both timer states.
        assert_eq!(homebind_step(false, true, 0, 500), HomebindStep::Idle);
        assert_eq!(
            homebind_step(false, true, 30_000, 500),
            HomebindStep::Retract
        );
        // And the same player without GM would have been armed / evicted.
        assert_eq!(homebind_step(false, false, 0, 500), HomebindStep::Arm);
    }

    /// Losing eligibility arms exactly one minute, and the next ticks run it down rather than
    /// re-arming it.
    #[test]
    fn losing_eligibility_arms_one_minute_and_then_counts_down() {
        // Arrange / Act.
        let armed = homebind_step(false, false, 0, 500);
        let after_one_tick = homebind_step(
            false,
            false,
            wire::server::homebind::HOMEBIND_EVICTION_MS,
            500,
        );

        // Assert.
        assert_eq!(armed, HomebindStep::Arm);
        assert_eq!(wire::server::homebind::HOMEBIND_EVICTION_MS, 60_000);
        assert_eq!(after_one_tick, HomebindStep::Running(59_500));
    }

    /// The expiry is `>=`, not `>`: a tick landing exactly on zero evicts. Were it `>`, the timer
    /// would reach 0, and 0 is the "not running" sentinel — the tick after would arm a fresh minute
    /// and the player would never leave.
    #[test]
    fn a_tick_landing_exactly_on_zero_evicts_rather_than_re_arming() {
        // Arrange / Act / Assert.
        assert_eq!(homebind_step(false, false, 500, 500), HomebindStep::Evict);
        assert_eq!(homebind_step(false, false, 499, 500), HomebindStep::Evict);
        assert_eq!(
            homebind_step(false, false, 501, 500),
            HomebindStep::Running(1)
        );
    }

    /// Leaving a party strands you only where a dungeon copy was being held for you, and only when
    /// your own claim on it is not permanent.
    #[test]
    fn only_an_unlocked_dungeon_strands_a_player_who_leaves_the_party() {
        // Arrange / Act / Assert: on a continent nothing happens at all.
        assert!(
            !leaving_the_group_invalidates(false, None),
            "a player standing on a continent is never evicted"
        );
        // In a dungeon with no bind of their own: stranded.
        assert!(leaving_the_group_invalidates(true, None));
        // A temporary personal bind is not a claim that outlives the party.
        assert!(leaving_the_group_invalidates(true, Some((7, false))));
        // A permanent lock is.
        assert!(!leaving_the_group_invalidates(true, Some((7, true))));
    }

    /// Rejoining rescues you only if the group's bind is the very copy you are standing in.
    #[test]
    fn rejoining_rescues_a_player_only_in_the_copy_the_group_actually_holds() {
        // Arrange: the player is standing in copy 7.
        // Act / Assert.
        assert!(joining_the_group_revalidates(Some((7, false)), 7));
        assert!(
            joining_the_group_revalidates(Some((7, true)), 7),
            "a permanent group bind rescues on the same terms as a temporary one"
        );
        assert!(
            !joining_the_group_revalidates(Some((8, false)), 7),
            "a different copy of the same map is not a rescue"
        );
        assert!(!joining_the_group_revalidates(None, 7));
    }

    /// An ineligible logout is relocated home before the save, so the position that persists is one
    /// the character can actually log back into. A game master is left where they stand.
    #[test]
    fn an_ineligible_logout_goes_home_unless_it_is_a_game_master() {
        // Arrange / Act / Assert.
        assert!(logout_relocates_home(false, false));
        assert!(!logout_relocates_home(false, true));
        assert!(!logout_relocates_home(true, false));
        assert!(!logout_relocates_home(true, true));
    }

    /// The whole countdown, on the wire, driven by real map ticks: the first tick after the player
    /// is marked ineligible shows the client one minute, the ticks after are silent, and the tick
    /// that runs the clock out queues the teleport to the home bind.
    ///
    /// This is the test that pins the packet itself — its opcode, its two little-endian words, and
    /// the fact that it is sent exactly once per transition rather than every tick.
    #[tokio::test]
    async fn an_ineligible_player_is_shown_one_minute_then_sent_home() {
        // Arrange: a player standing in a dungeon copy, whose home bind is on another map.
        let mut fixture = TestMap::new().with_map_id(389, 42);
        let guid = fixture.spawn_player(|player| {
            player.home.map = 1;
            player.home.x = 111.0;
        });

        // Act: the registry says they are no longer entitled to be here.
        fixture.map().set_instance_validity(guid, false);
        tick_homebind_eviction(fixture.map(), TICK_MS);

        // Assert: exactly one packet, carrying 60000 ms and ERR_RAID_GROUP_NONE.
        assert_eq!(
            countdowns(&mut fixture, guid),
            vec![vec![0x60, 0xEA, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]],
            "the first ineligible tick must show the client a one-minute countdown"
        );

        // Act: the clock runs, but the client is not re-told — it runs its own.
        for _ in 0..10 {
            tick_homebind_eviction(fixture.map(), TICK_MS);
        }

        // Assert.
        assert!(
            countdowns(&mut fixture, guid).is_empty(),
            "a running countdown must not re-send the packet every tick"
        );
        let left = match fixture.map().sim.map.get(guid) {
            Some(Entity::Player(player)) => player.homebind_timer_ms,
            _ => panic!("the player must still be on the map"),
        };
        // Ten decrements, not eleven: the arming tick sets the full minute and spends none of it,
        // exactly as upstream's `else` arm assigns 60000 and returns without subtracting `time`.
        assert_eq!(
            left,
            60_000 - 10 * TICK_MS,
            "the clock must actually run down"
        );

        // Act: burn the rest of the minute.
        for _ in 0..200 {
            tick_homebind_eviction(fixture.map(), TICK_MS);
        }

        // Assert: the map queued a far teleport to the home bind, and only one.
        let teleports: Vec<_> = fixture
            .drain_self_commands()
            .into_iter()
            .filter_map(|command| match command {
                MapCommand::TeleportFar { player, dest, .. } if player == guid => Some(dest),
                _ => None,
            })
            .collect();
        // Exactly once, across 200 further ticks: the eviction deliberately leaves the timer
        // running (so the arrival can retract the client's warning), which means only the
        // in-flight-teleport guard stands between it and a teleport per tick.
        let [home] = teleports.as_slice() else {
            panic!(
                "the eviction must fire exactly once, got {}",
                teleports.len()
            );
        };
        assert_eq!(home.map, 1);
        assert!((home.x - 111.0).abs() < f32::EPSILON);
        // And nothing further was shown to the client while the teleport was in flight.
        assert!(countdowns(&mut fixture, guid).is_empty());
    }

    /// Regaining eligibility inside the minute retracts the warning — the packet the client needs to
    /// take the countdown off screen. Without it a rejoined player watches a clock that will never
    /// fire.
    #[tokio::test]
    async fn regaining_eligibility_inside_the_minute_retracts_the_warning_on_the_wire() {
        // Arrange: a player one tick into the countdown.
        let mut fixture = TestMap::new().with_map_id(389, 42);
        let guid = fixture.spawn_player(|player| player.home.map = 1);
        fixture.map().set_instance_validity(guid, false);
        tick_homebind_eviction(fixture.map(), TICK_MS);
        let _ = fixture.drain_packets(guid);

        // Act: the party takes them back.
        fixture.map().set_instance_validity(guid, true);
        tick_homebind_eviction(fixture.map(), TICK_MS);

        // Assert: one all-zero body, and the timer is cleared so a later tick is silent.
        assert_eq!(
            countdowns(&mut fixture, guid),
            vec![vec![0; 8]],
            "regaining eligibility must retract the countdown"
        );
        tick_homebind_eviction(fixture.map(), TICK_MS);
        assert!(
            countdowns(&mut fixture, guid).is_empty(),
            "a retracted countdown must not be retracted again every tick"
        );
    }

    /// A game master is exempt at the point the verdict is applied, not merely at the point the
    /// clock ticks: `_homebindIfInstance` never clears the flag for one, so a GM who leaves a party
    /// inside a dungeon is not even marked ineligible.
    #[tokio::test]
    async fn a_game_master_verdict_is_refused_outright() {
        // Arrange.
        let mut fixture = TestMap::new().with_map_id(389, 42);
        let guid = fixture.spawn_player(|player| player.home.map = 1);
        fixture.map().sim.gm.mode.insert(guid);

        // Act.
        fixture.map().set_instance_validity(guid, false);
        tick_homebind_eviction(fixture.map(), TICK_MS);

        // Assert: the flag never moved, so nothing was sent.
        let valid = match fixture.map().sim.map.get(guid) {
            Some(Entity::Player(player)) => player.instance_valid,
            _ => panic!("the player must still be on the map"),
        };
        assert!(valid, "a game master's eligibility is never cleared");
        assert!(countdowns(&mut fixture, guid).is_empty());
    }

    /// The clock is actually wired into the map's own tick, not merely callable. Drives
    /// [`MapState::tick`] itself, so removing the call from the tick list fails here.
    #[tokio::test]
    async fn the_map_tick_drives_the_eviction_clock() {
        // Arrange: an ineligible player on a dungeon map.
        let mut fixture = TestMap::new().with_map_id(389, 42);
        let guid = fixture.spawn_player(|player| player.home.map = 1);
        fixture.map().set_instance_validity(guid, false);

        // Act: one whole map tick, not a direct call to the eviction routine.
        fixture.map().tick();

        // Assert: the countdown reached the client.
        assert_eq!(
            countdowns(&mut fixture, guid),
            vec![vec![0x60, 0xEA, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]],
            "`MapState::tick` must advance the eviction clock"
        );
    }

    /// Arriving anywhere restores eligibility, which is what stops an evicted player from being
    /// evicted again from the continent they were sent to — while leaving the countdown running, so
    /// the arrival retracts the warning still on their screen.
    #[test]
    fn entering_a_map_restores_eligibility_without_clearing_the_countdown() {
        // Arrange: a player mid-countdown, arriving at the eviction's destination.
        let mut arriving = entities::Player::test_dummy();
        arriving.instance_valid = false;
        arriving.homebind_timer_ms = 12_345;

        // Act.
        restore_eligibility_on_entry(&mut arriving);

        // Assert.
        assert!(
            arriving.instance_valid,
            "arriving anywhere makes you eligible where you arrived"
        );
        assert_eq!(
            arriving.homebind_timer_ms, 12_345,
            "the countdown must survive the hop so the arrival can retract it"
        );
        // And the pair together is exactly a retraction on the next tick.
        assert_eq!(
            homebind_step(
                arriving.instance_valid,
                false,
                arriving.homebind_timer_ms,
                TICK_MS
            ),
            HomebindStep::Retract
        );
    }

    /// The logout relocation is wired, not just decidable: an ineligible logout leaves with its
    /// position rewritten to the home bind, and a mere teleport-out does not.
    #[tokio::test]
    async fn an_ineligible_logout_leaves_with_its_position_rewritten_home() {
        // Arrange: a player inside a copy they lost, whose home bind is elsewhere.
        let mut fixture = TestMap::new().with_map_id(389, 42);
        let mut player = entities::Player::test_dummy();
        player.instance_valid = false;
        player.position.map = 389;
        player.position.x = 5.0;
        player.home.map = 1;
        player.home.x = 777.0;

        // Act: the logout arm.
        let mut logging_out = player.clone();
        fixture
            .map()
            .relocate_ineligible_logout(&mut logging_out, true);
        // ...and the teleport-out arm, which is exempt.
        let mut teleporting = player.clone();
        fixture
            .map()
            .relocate_ineligible_logout(&mut teleporting, false);

        // Assert.
        assert_eq!(logging_out.position.map, 1);
        assert!((logging_out.position.x - 777.0).abs() < f32::EPSILON);
        assert_eq!(
            teleporting.position.map, 389,
            "a teleport out is not a logout; the destination overwrites the position anyway"
        );
    }

    /// The relocation is reached by the real departure path, not merely by its own helper: drives
    /// `MapState::leave` end to end and reads the position off the player it hands back — the very
    /// struct the save that follows it persists.
    #[tokio::test]
    async fn the_logout_path_hands_back_a_player_already_moved_home() {
        // Arrange: two players inside a copy neither is entitled to, one logging out and one
        // merely teleporting away.
        let mut fixture = TestMap::new().with_map_id(389, 42);
        let quitter = fixture.spawn_player(|player| {
            player.instance_valid = false;
            player.home.map = 1;
            player.home.x = 777.0;
            player.position.x = 5.0;
        });
        let mover = fixture.spawn_player(|player| {
            player.instance_valid = false;
            player.home.map = 1;
            player.home.x = 777.0;
            player.position.x = 5.0;
        });

        // Act.
        let left = fixture.map().leave(quitter, true).await;
        let ported = fixture.map().leave(mover, false).await;

        // Assert: the logout was moved home; the teleport-out was left where it stood.
        let left = left.expect("the logging-out player must be handed back");
        assert_eq!(
            left.position.map, 1,
            "an ineligible logout persists at its home bind"
        );
        assert!((left.position.x - 777.0).abs() < f32::EPSILON);
        let ported = ported.expect("the teleporting player must be handed back");
        assert_eq!(
            ported.position.map, 389,
            "a teleport out keeps its position; the destination overwrites it"
        );
    }

    /// The eligibility restore is reached by the real arrival path: drives `MapState::enter` and
    /// reads the flag back off the placed player.
    #[tokio::test]
    async fn the_arrival_path_places_an_evicted_player_as_eligible_again() {
        // Arrange: a map whose dbc knows the arriving player's race (the self create-object is built
        // during `enter`, and refuses an unknown one), and a player mid-eviction.
        let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_race(1, 49, 50, 1));
        let mut arriving = entities::Player::test_dummy();
        arriving.guid = ObjectGuid::from_high_counter(shared::HighGuid::Player, 9001);
        arriving.instance_valid = false;
        arriving.homebind_timer_ms = 12_345;
        let guid = arriving.guid;
        let (session, _rx) = crate::session_channel::session_channel(0, "client");

        // Act.
        fixture
            .map()
            .enter(arriving, session, crate::world::EnterState::default());

        // Assert: placed, eligible, and still carrying the countdown for the tick to retract.
        let (valid, timer) = match fixture.map().sim.map.get(guid) {
            Some(Entity::Player(player)) => (player.instance_valid, player.homebind_timer_ms),
            _ => panic!("`enter` must have placed the arriving player"),
        };
        assert!(valid, "arriving anywhere restores eligibility");
        assert_eq!(timer, 12_345, "the countdown survives the arrival");
    }

    /// The overwhelmingly common case has to stay free: an eligible player on a continent produces
    /// no packet on any tick, however many ticks run.
    #[tokio::test]
    async fn an_eligible_player_is_never_sent_anything() {
        // Arrange.
        let mut fixture = TestMap::new();
        let guid = fixture.spawn_player(|_| {});

        // Act.
        for _ in 0..50 {
            tick_homebind_eviction(fixture.map(), TICK_MS);
        }

        // Assert.
        assert!(countdowns(&mut fixture, guid).is_empty());
    }
}
