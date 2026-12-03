//! Death / resurrect opcode handlers, relocated verbatim from [`MapState`](super::MapState).
//!
//! The handlers a player runs to get back up after dying — repop-to-graveyard, reclaim-corpse,
//! spirit-healer resurrect (with its relocation + resurrection-sickness helpers), the res-offer /
//! accept handshake, and self-resurrect (soulstone / reincarnation). All fire on the opcode or
//! spell-effect path, never on the 20 Hz tick. Grouped here as module free functions over
//! `&mut MapState` (the proven free-fn relocation pattern); the tick-adjacent corpse-bones lifecycle
//! (`convert_corpse_to_bones`, the decay sweep) stays on `MapState`. Byte-identical bodies, doc
//! comments, and `upstream:` provenance tags carried unchanged.

use shared::ObjectGuid;
use wire::server::spell_log::SpellLogTarget;

use super::{
    Instant, MapKind, MapState, ResurrectRequest, VOID_FLOOR_Z, distance_3d_sq,
    instance_graveyard_fallback, self_resurrect_vitals,
};
use crate::auras;
use crate::entities::{self, Entity, Position, PowerKind, power_kind};
use crate::spells;
use crate::update;

/// Releases a dead player's spirit (`CMSG_REPOP_REQUEST`, the auto-release timer, a void fall):
/// the corpse stays, the ghost goes to its graveyard.
///
/// upstream: `Player::BuildPlayerRepop` + `Player::RepopAtGraveyard`.
pub(crate) async fn repop(world: &mut MapState, player_guid: ObjectGuid) {
    release_spirit(world, player_guid, false).await;
}

/// The logout half of `WorldSession::LogoutPlayer`: a player still lying dead with the release
/// timer running is released on the way out — corpse left, ghost saved at its graveyard — and one
/// in Spirit of Redemption form is first killed out of it. Without this the character came back
/// lying dead at the death spot, with no corpse and no release timer.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::LogoutPlayer` (:646-660)
pub(crate) async fn release_at_logout(world: &mut MapState, player_guid: ObjectGuid) {
    /// `SPELL_AURA_MOD_SHAPESHIFT`.
    const AURA_MOD_SHAPESHIFT: u32 = 36;
    let alive = !world.unit_is_dead(player_guid);
    if alive
        && world
            .sim
            .aura
            .book
            .has_kind(player_guid, crate::auras::AURA_SPIRIT_OF_REDEMPTION)
    {
        // "this will kill character by SPELL_AURA_SPIRIT_OF_REDEMPTION": the form comes off, and
        // the player is killed outright if that has not already done it.
        world.remove_spells_causing_aura(player_guid, AURA_MOD_SHAPESHIFT);
        if !world.unit_is_dead(player_guid) {
            if let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) {
                player.health = 0;
            }
            world.kill_player(player_guid, false, super::DurabilityLoss::No);
        }
    }
    // `GetDeathTimer()` is set by every `KillPlayer` and cleared only by release or resurrection,
    // so a running timer is exactly "dead, not yet a ghost".
    let unreleased = matches!(
        world.sim.map.get(player_guid),
        Some(Entity::Player(player)) if player.health == 0 && !player.is_ghost()
    );
    if unreleased {
        release_spirit(world, player_guid, true).await;
    }
}

/// [`repop`], and when `logging_out` the ghost is not teleported but saved at its graveyard: the
/// position the logout persists is the graveyard's, on whichever map it lies. upstream: the far
/// arm of `Player::TeleportTo` under `PlayerLogout()`, whose `m_teleport_dest` "will be used
/// instead of the current location in `SaveToDB`".
async fn release_spirit(world: &mut MapState, player_guid: ObjectGuid, logging_out: bool) {
    use crate::entities::PLAYER_FLAGS_GHOST;
    // The reclaim delay escalates with recent deaths (30/60/120s); the window was extended at
    // death. upstream: SendCorpseReclaimDelay → GetCorpseReclaimDelay.
    let reclaim_delay = world.corpse_reclaim_delay(player_guid);
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    if player.health > 0 {
        return; // not dead
    }
    // Released now (manually or auto): the death timer is spent.
    world.sim.corpse.death_timers.remove(&player_guid);
    // "this is spirit release confirm?" — any pet still out goes, reagents refunded.
    // upstream: classic/src/game/Handlers/MiscHandler.cpp `HandleRepopRequestOpcode` (:66)
    world.remove_pet(player_guid, super::PetRemoval::Reagents);
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    let died_at = player.position;
    // Snapshot the body the ghost will run back to. upstream: `Player::CreateCorpse`.
    let corpse = world.player_corpse_snapshot(player, died_at);
    // Persist it (outside a battleground, matching upstream's `if (!IsBattleGround())
    // SaveToDB()`): a BG corpse is transient and the instance is gone on restart.
    if !world.map_is_battleground() {
        world.persist_corpse(&corpse);
    }
    // `BuildPlayerRepop` places the body with `Map::Add(corpse)`, so the observers that see it
    // appear get a CREATE_OBJECT2. upstream: classic/src/game/Entities/Player.cpp
    // `Player::BuildPlayerRepop` (:4290).
    world.sim.map.mark_new_object(corpse.guid);
    world.sim.corpse.corpses.insert(player_guid, corpse);
    // Observers near the body see it appear through the regular visibility diff.
    for observer in world.players_near_pos(&died_at) {
        world.refresh(observer);
    }

    let graveyard = closest_graveyard(world, player_guid, died_at).await;

    // Remember the resolved graveyard so a playerbot can weigh corpse-run vs. graveyard res
    // without re-querying the DB each tick (overwritten on the next death).
    if let Some((x, y, z, _map)) = graveyard {
        world
            .sim
            .bot_mirror
            .graveyards
            .insert(player_guid, (x, y, z));
    }
    let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) else {
        return;
    };
    player.health = 1;
    player.player_flags |= PLAYER_FLAGS_GHOST;
    player.corpse = Some((world.sim.map_id, died_at.x, died_at.y, died_at.z));
    let flags = player.player_flags;
    let destination = graveyard.map_or(died_at, |(x, y, z, map)| Position {
        map,
        x,
        y,
        z,
        ..died_at
    });
    world.broadcast_player_flags(player_guid, flags);
    world.broadcast_health(player_guid, 1, true);
    // Clear `PLAYER_FIELD_BYTE_RELEASE_TIMER` now that the spirit has been released.
    // upstream: `Player::BuildPlayerRepop` (`RemoveByteFlag(PLAYER_FIELD_BYTES, 0, PLAYER_FIELD_BYTE_RELEASE_TIMER)`).
    world.send_player_field_bytes(player_guid);
    // Ghost form: +25% corpse-run speed (and night-elf wisp). upstream: BuildPlayerRepop.
    world.become_ghost(player_guid);
    // The ghost is freed to run for its corpse. upstream: BuildPlayerRepop → SendMoveRoot(false).
    // The counter has to advance past the one the death root was stamped with — this is the release
    // half of that exact pair, and a client that ignores a repeated order would leave the ghost
    // rooted on its corpse.
    let counter = world.sim.motion_state.next_move_order(player_guid);
    let (opcode, body) =
        wire::server::movement_force::force_move_unroot(player_guid.raw(), counter);
    world.send_raw(player_guid, opcode, body);
    // A dungeon's graveyard sits on the parent continent, so relocating a released instance
    // ghost there crosses the map boundary — a far transfer that carries the just-set ghost
    // state across (`teleport_player_far` moves the live player, it does not reload it). The
    // common outdoor case stays on the same map and is an in-place relocation. Without the
    // cross-map branch the ghost was placed at continent coordinates on the *instance* map — the
    // void — which is why a released dungeon ghost never reached its graveyard.
    if logging_out {
        world.sim.map.update_position(player_guid, destination);
    } else if destination.map == world.sim.map_id {
        world.teleport_player(player_guid, destination);
    } else {
        world.begin_far_teleport(player_guid, destination, None);
    }
    world.persist_death_state(player_guid);
    // The client's resurrect button waits this out (escalated for often-deaths). The wire field
    // is MILLISECONDS — the oracle sends `delay * IN_MILLISECONDS`. Sent raw: the typed
    // wow_world_messages model mislabels the field as `Seconds` and would emit `as_secs()`,
    // freeing the button ~1000× too early. The server-side enforcement below uses the real
    // `reclaim_delay`. upstream: Player::SendCorpseReclaimDelay. (body is the u32 ms delay.)
    let reclaim_ms = u32::try_from(reclaim_delay.as_millis()).unwrap_or(u32::MAX);
    world.send_raw(
        player_guid,
        wire::opcodes::SMSG_CORPSE_RECLAIM_DELAY,
        reclaim_ms.to_le_bytes().to_vec(),
    );
    // Enforce the delay server-side too: a crafted CMSG_RECLAIM_CORPSE before this must not
    // resurrect early. upstream: HandleReclaimCorpseOpcode's ghost-time + delay check.
    world
        .sim
        .corpse
        .reclaim_at
        .insert(player_guid, Instant::now() + reclaim_delay);
    // Last line of the reference's `BuildPlayerRepop`, and the placement is the point: upstream
    // moved this off `SetDeathState` and onto release, tagging it `// confirmed to be on release`.
    // A player rezzed before releasing keeps their STAY_ALIVE quests; letting go of the body is
    // what fails them. upstream: `Player::BuildPlayerRepop`'s trailing `FailQuestsOnDeath()`.
    world.fail_quests_on_death(player_guid);
}

/// A player who fell below the world floor and is still standing (a ghost, or a GM the void could
/// not kill) goes back to the nearest graveyard. Several movement packets land down there before
/// this runs, so only a player still under the floor is moved; the dead-and-unreleased take the
/// full release instead ([`repop`]).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::RepopAtGraveyard` (:4705-4727), called
/// from classic/src/game/MotionGenerators/MovementHandler.cpp `HandleMoverRelocation` (:765)
pub(crate) async fn repop_from_void(world: &mut MapState, player_guid: ObjectGuid) {
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    if player.health == 0 || player.position.z >= VOID_FLOOR_Z {
        return;
    }
    repop_at_graveyard(world, player_guid).await;
}

/// Sends `player_guid` to the nearest graveyard its team may use, from wherever it stands and in
/// whatever state it is in (it releases nothing — a ghost stays a ghost). A battleground ghost
/// whose spirit guide left the field, or that Graveyard Teleport (24237) struck, arrives at the
/// next graveyard its team still holds.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::RepopAtGraveyard` (:4705-4727) —
/// "this can be called also when the player is alive".
pub(crate) async fn repop_at_graveyard(world: &mut MapState, player_guid: ObjectGuid) {
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    let at = player.position;
    // upstream: `RepopAtGraveyard`'s `m_deathTimer = 0`.
    world.sim.corpse.death_timers.remove(&player_guid);
    // No graveyard at all: the player stays where it is, as upstream's `if (ClosestGrave)` does.
    let Some((x, y, z, map)) = closest_graveyard(world, player_guid, at).await else {
        return;
    };
    let destination = Position { map, x, y, z, ..at };
    if map == world.sim.map_id {
        world.teleport_player(player_guid, destination);
    } else {
        world.begin_far_teleport(player_guid, destination, None);
    }
}

/// The graveyard a player at `died_at` on this map is sent to: the battleground's nearest team-held
/// graveyard, else the nearest one linked to the area, zone or map (the instance entrance's for a
/// dungeon), else the team default. Returns the spot with the map it is on; `None` only when even
/// the default safe-loc is missing.
///
/// upstream: classic/src/game/Globals/GraveyardManager.cpp `GraveyardManager::GetClosestGraveYard`
/// (reached from `Player::RepopAtGraveyard`)
pub(super) async fn closest_graveyard(
    world: &mut MapState,
    player_guid: ObjectGuid,
    died_at: Position,
) -> Option<(f32, f32, f32, u32)> {
    let faction_alliance = match world.sim.map.get(player_guid) {
        Some(Entity::Player(player)) => matches!(player.race, 1 | 3 | 4 | 7), // human/dwarf/nelf/gnome
        _ => return None,
    };
    // Upstream resolves BOTH ids from the death position (`sTerrainMgr.GetAreaId` /
    // `GetZoneId`), because the graveyard search's first tier is keyed by the *sub-area* — a
    // Teldrassil ghost is claimed by Dolanaar or Aldrassil long before Teldrassil's own link set is
    // ranked. `Position::zone` only ever holds the parent zone, so it is the fallback for a tile
    // that is not extracted. upstream: GraveyardManager::GetClosestGraveYard's zoneId/areaId.
    let death_area = crate::world::area_at_parts(
        world.nav.as_mut(),
        &mut world.sim.height,
        &world.sim.dbc,
        world.sim.map_id,
        died_at.x,
        died_at.y,
        died_at.z,
    )
    .unwrap_or(died_at.zone);
    // A WMO-only instance (Molten Core, Blackrock Depths, Gnomeregan, Blackfathom Deeps, the Sunken
    // Temple) has no ADT area grid, so the probe above answers `None` and `Position::zone` is 0 —
    // leaving no area and no zone to key a graveyard link on. Every one of the 190 links in this
    // content DB is an AREA link (there is not a single map link, so upstream's third tier is dead
    // here), which means an unresolved area drops straight through to the faction default: a player
    // who died in Molten Core released at Razor Hill instead of the instance's entrance. That is
    // in-game report 95, and it is not one dungeon — it is every dungeon whose area will not probe.
    //
    // Fall back to the map's own zone-level area, which for map 409 is Molten Core's 2717 — exactly
    // the `ghost_loc` its graveyard link is keyed at.
    let death_area = if death_area == 0 {
        world.sim.dbc.map_area(world.sim.map_id).unwrap_or(0)
    } else {
        death_area
    };
    let death_zone = world.sim.dbc.area_zone(death_area);
    let ep_graveyard_locked = match &world.sim.kind {
        MapKind::Continent(ovp) => ovp.ep_graveyard_restriction(faction_alliance),
        // The Eastern Plaguelands Crownguard graveyard link is an Eastern Kingdoms continent
        // concept; a battleground / dungeon death carries no such restriction.
        MapKind::Battleground(_) | MapKind::Dungeon(_) => None,
    };
    // An Arathi Basin instance resurrects at the nearest team-owned graveyard (dynamic per node
    // ownership); elsewhere the static faction link applies. The owned-graveyard set is collected
    // synchronously so no `&world` borrow is held across the query await.
    let bg_graveyards = if let MapKind::Battleground(bg) = &world.sim.kind {
        Some(bg.owned_graveyards(faction_alliance))
    } else {
        None
    };
    let graveyard = match bg_graveyards {
        Some(ids) => entities::nearest_among_graveyards(
            &world.sim.pool,
            world.sim.map_id,
            &ids,
            died_at.x,
            died_at.y,
        )
        .await
        .unwrap_or_else(|err| {
            tracing::error!(?err, "could not query battleground graveyards");
            None
        }),
        None => entities::nearest_graveyard(
            &world.sim.pool,
            world.sim.map_id,
            death_area,
            death_zone,
            died_at.x,
            died_at.y,
            died_at.z,
            faction_alliance,
            ep_graveyard_locked,
        )
        .await
        .unwrap_or_else(|err| {
            tracing::error!(?err, "could not query graveyards");
            None
        }),
    };

    // A dungeon's linked graveyard lives on the continent map, so the on-map query above
    // returns nothing; fall back to the zone link (any map), then a default, so an instance
    // death always relocates instead of stranding the ghost on its corpse.
    let on_instance_map = world
        .sim
        .dbc
        .map_instance_type(world.sim.map_id)
        .unwrap_or(0)
        != 0;
    let entrance = world
        .sim
        .instance_templates
        .get(&world.sim.map_id)
        .map(|template| {
            let at = template.ghost_entrance;
            (at.map, at.x, at.y)
        });
    let graveyard = instance_graveyard_fallback(
        &world.sim.pool,
        on_instance_map,
        world.sim.map_id,
        death_area,
        death_zone,
        entrance,
        faction_alliance,
        graveyard,
    )
    .await;
    // Nothing is linked to this area, zone or map: upstream logs "Table `game_graveyard_zone`
    // incomplete" and relocates to the default team safe-loc (Northshire / Razor Hill) rather than
    // to whatever graveyard happens to be nearest. Only reachable outdoors — the instance arm above
    // already ends at the same default. upstream: GetClosestGraveYard's defaultGraveyardA/H tail.
    match graveyard {
        Some(found) => Some(found),
        None => entities::default_graveyard(&world.sim.pool, faction_alliance)
            .await
            .unwrap_or_else(|err| {
                tracing::error!(?err, "could not query the default graveyard");
                None
            }),
    }
}

/// Brings a ghost back to life at their corpse: full vitals inside a battleground, half anywhere
/// else.
///
/// upstream: classic/src/game/Handlers/MiscHandler.cpp `WorldSession::HandleReclaimCorpseOpcode`
/// (`ResurrectPlayer(InBattleGround() ? 1.0f : 0.5f)` within `CORPSE_RECLAIM_RADIUS`).
pub(crate) fn reclaim_corpse(world: &mut MapState, player_guid: ObjectGuid) {
    use crate::entities::PLAYER_FLAGS_GHOST;
    /// upstream: classic/src/game/Entities/Corpse.h `CORPSE_RECLAIM_RADIUS`.
    const RECLAIM_RADIUS: f32 = 39.0;
    let Some(corpse_at) = world
        .sim
        .corpse
        .corpses
        .get(&player_guid)
        .map(|c| c.position)
    else {
        return;
    };
    // The reclaim delay since body release must have elapsed. upstream:
    // HandleReclaimCorpseOpcode — `GetGhostTime() + GetCorpseReclaimDelay() > now` rejects.
    if world
        .sim
        .corpse
        .reclaim_at
        .get(&player_guid)
        .is_some_and(|&ready| Instant::now() < ready)
    {
        return;
    }
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    // `corpse->IsWithinDistInMap(player, CORPSE_RECLAIM_RADIUS, true)`: a 3D distance, padded by
    // both objects' combat reach (the corpse, a plain WorldObject, contributes 0).
    // upstream: classic/src/game/Entities/Object.cpp `WorldObject::_IsWithinDist`.
    let max_dist = RECLAIM_RADIUS + world.combat_reach(player_guid);
    if distance_3d_sq(&player.position, &corpse_at) >= max_dist * max_dist {
        return; // too far from the corpse
    }
    let in_battleground = matches!(world.sim.kind, MapKind::Battleground(_));
    let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) else {
        return;
    };
    if in_battleground {
        player.health = player.max_health;
        player.power = match power_kind(player.class) {
            PowerKind::Rage => 0,
            _ => player.max_power,
        };
    } else {
        player.health = (player.max_health / 2).max(1);
        player.power = match power_kind(player.class) {
            PowerKind::Rage => 0,
            _ => player.max_power / 2,
        };
    }
    player.player_flags &= !PLAYER_FLAGS_GHOST;
    player.corpse = None;
    let (health, power, flags, class) = (
        player.health,
        player.power,
        player.player_flags,
        player.class,
    );
    // The resurrectable body turns to decaying bones (config-gated). upstream: SpawnCorpseBones.
    world.convert_corpse_to_bones(player_guid, false);
    world.sim.corpse.reclaim_at.remove(&player_guid);
    // The body despawns for everyone watching (the visibility diff sends the destroys).
    for observer in world.players_near_pos(&corpse_at) {
        world.refresh(observer);
    }
    world.broadcast_player_flags(player_guid, flags);
    world.broadcast_health(player_guid, health, true);
    world.broadcast_class_power(player_guid, class, power);
    // Back among the living: drop the ghost auras (restore living speed) and the spirit
    // healer disappears for them.
    world.end_ghost(player_guid);
    world.refresh(player_guid);
    world.persist_death_state(player_guid);
}

/// `ResurrectPlayer(0.5)` + `SpawnCorpseBones()` for a ghost whose body is **not** where they are
/// standing: the half-vitals revive a dungeon entrance gives someone who walks back in after a
/// corpse run.
///
/// This is [`reclaim_corpse`] without the reclaim — no radius, no delay, and no assumption that the
/// corpse is on this map at all. It usually is not: a ghost released from an instance stands on the
/// parent continent while their body lies inside, on another map task entirely. So the body is
/// disposed of through the two things that reach across the map boundary — the persisted corpse row
/// and the character's own `corpse` field, which is what the destination map rebuilds a corpse
/// object from on arrival. Only when the body happens to be local as well does it turn into bones
/// here and now; otherwise the arriving map does that, seeing a live player with a corpse of theirs
/// still lying in it.
///
/// upstream: `Player::CheckAndRevivePlayerOnDungeonEnter`'s trailing `ResurrectPlayer(0.5f);
/// SpawnCorpseBones();`
pub(crate) fn revive_ghost_on_dungeon_enter(world: &mut MapState, player_guid: ObjectGuid) {
    use crate::entities::PLAYER_FLAGS_GHOST;
    let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) else {
        return;
    };
    // ResurrectPlayer(0.5): half health, half mana/energy, no rage.
    player.health = (player.max_health / 2).max(1);
    player.power = match power_kind(player.class) {
        PowerKind::Rage => 0,
        _ => player.max_power / 2,
    };
    player.player_flags &= !PLAYER_FLAGS_GHOST;
    // The corpse is spoken for, so the live snapshot must forget it before we persist below — and
    // before the destination map reads it and rebuilds a body the player no longer owns.
    player.corpse = None;
    let (health, power, flags, class) = (
        player.health,
        player.power,
        player.player_flags,
        player.class,
    );
    world.sim.corpse.reclaim_at.remove(&player_guid);
    let local_body = world
        .sim
        .corpse
        .corpses
        .get(&player_guid)
        .map(|corpse| corpse.position);
    if let Some(at) = local_body {
        // SpawnCorpseBones, in the rare case the body is on this very map.
        world.convert_corpse_to_bones(player_guid, false);
        for observer in world.players_near_pos(&at) {
            world.refresh(observer);
        }
    } else {
        // `convert_corpse_to_bones` drops the persisted row as part of the conversion; with no
        // local corpse to convert, dropping it is the whole of the disposal on this side.
        world.delete_persisted_corpse(player_guid);
    }
    world.broadcast_player_flags(player_guid, flags);
    world.broadcast_health(player_guid, health, true);
    world.broadcast_class_power(player_guid, class, power);
    // Back among the living: drop the ghost auras (restore living speed) and stop being a ghost to
    // everyone watching.
    world.end_ghost(player_guid);
    world.refresh(player_guid);
    world.persist_death_state(player_guid);
}

/// A ghost asks the spirit healer for resurrection: 50% vitals, 25% durability off
/// everything, resurrection sickness past level 10, and the corpse is consumed
/// (bones — nothing left to reclaim). If the corpse's graveyard differs from the
/// ghost's, the player is moved there.
///
/// upstream: `WorldSession::HandleSpiritHealerActivateOpcode` → `SendSpiritResurrect`.
/// On a spirit-healer resurrect, if the corpse lies on this map and its graveyard differs from the
/// one the ghost is standing at, teleport the now-living player to the corpse's graveyard. Both
/// lookups resolve their own area/zone from the terrain under the position, exactly as upstream
/// passes the corpse's and the player's coordinates to `GetClosestGraveYard`.
/// upstream: the spirit-healer resurrect's graveyard relocation.
pub(crate) async fn resurrect_relocate_to_corpse_grave(
    world: &mut MapState,
    player_guid: ObjectGuid,
    corpse_at: Option<(u32, f32, f32, f32)>,
    ghost_at: Position,
    faction_alliance: bool,
) {
    let Some((corpse_map, x, y, z)) = corpse_at else {
        return;
    };
    if corpse_map != world.sim.map_id {
        return;
    }
    let ep_graveyard_locked = match &world.sim.kind {
        MapKind::Continent(ovp) => ovp.ep_graveyard_restriction(faction_alliance),
        // The Eastern Plaguelands Crownguard graveyard link is an Eastern Kingdoms continent
        // concept; a battleground / dungeon death carries no such restriction.
        MapKind::Battleground(_) | MapKind::Dungeon(_) => None,
    };
    // The corpse row carries no zone, and the ghost's `Position::zone` is only ever the parent
    // zone; upstream keys the first search tier on the sub-area, so both are resolved from the
    // terrain under the point. upstream: GetClosestGraveYard's sTerrainMgr area/zone lookup.
    let corpse_area = world.area_at(x, y, z).unwrap_or(0);
    let corpse_zone = world.sim.dbc.area_zone(corpse_area);
    let ghost_area = world
        .area_at(ghost_at.x, ghost_at.y, ghost_at.z)
        .unwrap_or(ghost_at.zone);
    let ghost_zone = world.sim.dbc.area_zone(ghost_area);
    let corpse_grave = entities::nearest_graveyard(
        &world.sim.pool,
        world.sim.map_id,
        corpse_area,
        corpse_zone,
        x,
        y,
        z,
        faction_alliance,
        ep_graveyard_locked,
    )
    .await
    .unwrap_or(None);
    let ghost_grave = entities::nearest_graveyard(
        &world.sim.pool,
        world.sim.map_id,
        ghost_area,
        ghost_zone,
        ghost_at.x,
        ghost_at.y,
        ghost_at.z,
        faction_alliance,
        ep_graveyard_locked,
    )
    .await
    .unwrap_or(None);
    if corpse_grave != ghost_grave
        && let Some((gx, gy, gz)) = corpse_grave
    {
        world.teleport_player(
            player_guid,
            Position {
                x: gx,
                y: gy,
                z: gz,
                ..ghost_at
            },
        );
    }
}

pub(crate) async fn spirit_healer_activate(
    world: &mut MapState,
    player_guid: ObjectGuid,
    npc: ObjectGuid,
) {
    // The spirit HEALER's service only: a battleground spirit guide's ghosts wait for its Spirit
    // Heal wave (`CMSG_AREA_SPIRIT_HEALER_QUEUE`) instead. upstream: classic/src/game/Entities/
    // NPCHandler.cpp `HandleSpiritHealerActivateOpcode` —
    // `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_SPIRITHEALER)`.
    if !world.npc_if_can_interact(player_guid, npc, super::npcflag::SPIRITHEALER) {
        return;
    }
    spirit_resurrect(world, player_guid).await;
}

/// Resurrect a dead player where they stand, with resurrection sickness — the spirit-healer
/// outcome (half vitals, a quarter durability, sickness, corpse → bones). Factored out of
/// [`spirit_healer_activate`] so both the healer-gossip path and the bot's stranded-ghost
/// fallback ([`Self::bot_use_spirit_healer`]) share one implementation. Does NO healer / range
/// check — the caller owns that policy.
/// upstream: `WorldSession::HandleSpiritHealerActivateOpcode` → `SendSpiritResurrect`.
pub(crate) async fn spirit_resurrect(world: &mut MapState, player_guid: ObjectGuid) {
    use crate::entities::PLAYER_FLAGS_GHOST;
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    if !player.is_dead() {
        return;
    }
    let ghost_at = player.position;
    let corpse_at = player.corpse;
    let faction_alliance = matches!(player.race, 1 | 3 | 4 | 7);
    let level = player.level;

    let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) else {
        return;
    };
    player.health = (player.max_health / 2).max(1);
    player.power = match power_kind(player.class) {
        PowerKind::Rage => 0,
        _ => player.max_power / 2,
    };
    player.player_flags &= !PLAYER_FLAGS_GHOST;
    player.corpse = None;
    let (health, power, flags, class) = (
        player.health,
        player.power,
        player.player_flags,
        player.class,
    );
    // The resurrectable corpse turns to decaying bones (config-gated), on whichever map it lies.
    // upstream: `SendSpiritResurrect`'s `SpawnCorpseBones()`.
    world.spawn_corpse_bones(player_guid, corpse_at.map(|(map, ..)| map));
    world.broadcast_player_flags(player_guid, flags);
    world.broadcast_health(player_guid, health, true);
    world.broadcast_class_power(player_guid, class, power);
    // Living again: drop the ghost auras (restore living speed).
    world.end_ghost(player_guid);
    // The price: a quarter off every item's durability. upstream: DurabilityLossAll(0.25).
    world.durability_loss_all(player_guid, 0.25, true);
    apply_resurrection_sickness(world, player_guid, level);
    resurrect_relocate_to_corpse_grave(world, player_guid, corpse_at, ghost_at, faction_alliance)
        .await;
    // Alive again: the spirit healer disappears for them.
    world.refresh(player_guid);
    world.persist_death_state(player_guid);
    tracing::info!(
        map_id = world.sim.map_id,
        ?player_guid,
        "spirit healer resurrect"
    );
}

/// Resurrection sickness: none up to level 10, one minute per level above 10 through
/// 19, the full debuff at 20+.
///
/// upstream: `Player::ResurrectPlayer`'s sickness tail
/// (`SPELL_ID_PASSIVE_RESURRECTION_SICKNESS`, duration override under start+9).
pub(crate) fn apply_resurrection_sickness(
    world: &mut MapState,
    player_guid: ObjectGuid,
    level: u8,
) {
    const RESURRECTION_SICKNESS: u32 = 15_007;
    // upstream: `Death.SicknessLevel` — the level at which spirit-res sickness starts.
    let start_level = world.sim.config.death.sickness_level;
    if i32::from(level) < start_level {
        return;
    }
    super::cast_state::mark_next_cast_at_unit(world);
    super::cast_state::execute_cast(
        world,
        player_guid,
        RESURRECTION_SICKNESS,
        player_guid,
        0,
        None,
        None,
        true,
    );
    if i32::from(level) >= start_level + 9 {
        return;
    }
    // Shorten the fresh aura: re-applying the same spell refreshes its slot in place
    // with the new duration.
    let Some(spell) = world.sim.spell_store.get(RESURRECTION_SICKNESS).cloned() else {
        return;
    };
    let duration_ms =
        u32::try_from((i32::from(level) - (start_level - 1)).max(1)).unwrap_or(1) * 60_000;
    let rolled = spells::rolled_aura_values(&spell, 0, u32::from(level), &mut rand::rng());
    let application = auras::Application {
        effect_mask: crate::spells::ALL_EFFECTS,
        target: player_guid,
        caster: player_guid,
        spell: &spell,
        positive: false,
        duration_ms,
        rolled,
        caster_level: level,
        stacks_across_casters: spells::stacks_across_casters(&spell, player_guid.is_player()),
        cast_item: None, // resurrection sickness comes from the spirit healer, not an item
        // Not cast from a trigger effect, and never diminished.
        triggered_by: None,
        diminish_group: spells::DiminishingGroup::None,
    };
    if let Some(applied) = world
        .sim
        .aura
        .book
        .apply(&application, Instant::now().into_std())
    {
        super::aura_state::send_aura_duration(
            world,
            player_guid,
            applied.slot,
            applied.duration_ms,
        );
    }
}

/// If `spell` is a resurrect (`SPELL_EFFECT_RESURRECT` / `..._NEW`) and `target` is a dead player
/// without a pending offer, stores the offer and sends `SMSG_RESURRECT_REQUEST`. Returns `true`
/// when the spell was a resurrect (so the caller skips normal damage/heal landing).
/// upstream: `Spell::EffectResurrect`.
pub(crate) fn try_resurrect_offer(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
) -> bool {
    const EFFECT_RESURRECT: i32 = 18;
    const EFFECT_RESURRECT_NEW: i32 = 113;
    let Some(slot) = spell
        .effect
        .iter()
        .position(|&effect| effect == EFFECT_RESURRECT || effect == EFFECT_RESURRECT_NEW)
    else {
        return false;
    };
    let effect = spell.effect.get(slot).copied().unwrap_or(0);
    let (max_health, max_mana) = match world.sim.map.get(target) {
        Some(Entity::Player(player)) if player.is_dead() => (player.max_health, player.max_power),
        _ => return false,
    };
    if world.sim.resurrect_requests.contains_key(&target) {
        return true; // already offered (skip normal landing)
    }
    let base = u32::try_from(
        spell.base_points.get(slot).copied().unwrap_or(0)
            + spell.base_dice.get(slot).copied().unwrap_or(0),
    )
    .unwrap_or(0);
    let misc = u32::try_from(spell.misc_value.get(slot).copied().unwrap_or(0)).unwrap_or(0);
    // RESURRECT_NEW gives flat health/mana; RESURRECT a percentage of the target's maxima.
    let (health, mana) = if effect == EFFECT_RESURRECT_NEW {
        (base, misc)
    } else {
        (
            max_health.saturating_mul(base) / 100,
            max_mana.saturating_mul(base) / 100,
        )
    };
    let Some(position) = world.sim.map.get(caster).map(Entity::position) else {
        return true; // caster vanished mid-cast; it was a resurrect, so skip normal landing
    };
    world.sim.resurrect_requests.insert(
        target,
        ResurrectRequest {
            caster,
            health,
            mana,
            position,
        },
    );
    send_resurrect_request(world, target, caster, spell);
    // The block's effect id is the SPELL's own effect — 18 or 113 — not a fixed constant: upstream
    // logs `m_spellInfo->Effect[eff_idx]`. Only a genuinely made offer logs; the "already have one
    // active request" path returns above, and upstream returns there too (`:4856-4857`), before its
    // `AddLog`. The corpse-target arm of the same tail (upstream `:4869`, logging a CORPSE guid) has
    // no counterpart: the port resolves resurrect targets solely as live dead-player entities, so
    // there is no corpse target to name.
    // upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectResurrect` (:4866-4867).
    world.log_spell_effect(effect, SpellLogTarget::Guid(target.raw()));
    true
}

/// Sends `SMSG_RESURRECT_REQUEST` (hand-serialized): the offering caster's guid, an empty name
/// (player casters send none), the spirit-healer flag, and the reclaim-timer flag.
/// upstream: `Player::SendResurrectRequest`.
pub(crate) fn send_resurrect_request(
    world: &MapState,
    target: ObjectGuid,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) {
    // A player caster sends no name — the client falls back to the guid. `is_spirit_healer` is
    // false for every offer this port makes: the spirit-healer arm is `Player::AddResurrectRequest`
    // called from the healer NPC, which this port does not route through here.
    // `SPELL_ATTR_EX3_NO_RES_TIMER` overrides the delay already sent with
    // `SMSG_CORPSE_RECLAIM_DELAY`, and the wire field is its inverse.
    let (opcode, body) = wire::server::death::resurrect_request(
        caster.raw(),
        "",
        false,
        spell.attributes_ex3 & wire::server::death::SPELL_ATTR_EX3_NO_RES_TIMER == 0,
    );
    world.send_raw(target, opcode, body);
}

/// Handles `CMSG_RESURRECT_RESPONSE`: a dead player accepts (`status != 0`) or declines a rez
/// offer. An accept from the offering caster revives the player at the stored health/mana and
/// position and clears the corpse. upstream: `HandleResurrectResponseOpcode` →
/// `ResurrectUsingRequestData`.
pub(crate) fn resurrect_response(
    world: &mut MapState,
    player: ObjectGuid,
    caster: ObjectGuid,
    accept: bool,
) {
    use crate::entities::PLAYER_FLAGS_GHOST;
    let alive = matches!(world.sim.map.get(player), Some(Entity::Player(p)) if !p.is_dead());
    if alive {
        return;
    }
    if !accept {
        world.sim.resurrect_requests.remove(&player);
        return;
    }
    // Only the caster the offer named may revive the player.
    let Some(request) = world.sim.resurrect_requests.get(&player).copied() else {
        return;
    };
    if request.caster != caster {
        return;
    }
    world.sim.resurrect_requests.remove(&player);
    // Teleport to the rez spot before reviving (upstream avoids corpse-side aggro), then restore.
    world.teleport_player(player, request.position);
    let Some(Entity::Player(entity)) = world.sim.map.get_mut(player) else {
        return;
    };
    let corpse_map = entity.corpse.map(|(map, ..)| map);
    entity.health = request.health.clamp(1, entity.max_health);
    entity.power = match power_kind(entity.class) {
        PowerKind::Rage => 0,
        PowerKind::Energy => entity.max_power,
        PowerKind::Mana => request.mana.min(entity.max_power),
    };
    entity.player_flags &= !PLAYER_FLAGS_GHOST;
    // The corpse is spent, so the live snapshot must forget it before we persist below.
    entity.corpse = None;
    let (health, power, flags, class) = (
        entity.health,
        entity.power,
        entity.player_flags,
        entity.class,
    );
    // upstream: `ResurrectUsingRequestDataFinish`'s trailing `SpawnCorpseBones()`.
    world.spawn_corpse_bones(player, corpse_map);
    let (opcode, body) = update::player_flags_update(player, flags);
    world.send_raw(player, opcode, body);
    world.broadcast_health(player, health, true);
    world.broadcast_class_power(player, class, power);
    // Living again: drop the ghost auras (restore living speed).
    world.end_ghost(player);
    // Persist the revived vitals + cleared ghost flag so a relog stays alive — the sibling of the
    // `revive_player` fix; accepting a player-cast resurrect skipped this. upstream: SaveToDB.
    world.persist_death_state(player);
}

/// `SPELL_EFFECT_SELF_RESURRECT` (94): revive the *caster* in place — Soulstone, Reincarnation,
/// the shaman's Ankh. Unlike the resurrect-offer effects (18/113) this targets the caster and
/// applies immediately, with no `SMSG_RESURRECT_REQUEST` round-trip.
///
/// `damage` is the rolled effect value: when negative it is a flat health amount (`-damage`)
/// with `misc` mana; when non-negative it is a percentage of the caster's maxima. Rage drops to
/// zero, energy fills to full, and the corpse turns to bones (no reclaim). The position is left
/// unchanged — a self-res happens where the body lies.
///
/// upstream: `Spell::EffectSelfResurrect`.
pub(crate) fn self_resurrect(world: &mut MapState, caster: ObjectGuid, damage: i32, misc: i32) {
    use crate::entities::PLAYER_FLAGS_GHOST;
    let Some(Entity::Player(player)) = world.sim.map.get(caster) else {
        return; // only players world-resurrect
    };
    let has_mana = power_kind(player.class) == PowerKind::Mana;
    let (health, mana) =
        self_resurrect_vitals(damage, misc, player.max_health, player.max_power, has_mana);

    let Some(Entity::Player(player)) = world.sim.map.get_mut(caster) else {
        return;
    };
    // ResurrectPlayer(0.0): clear the ghost flag, then set the explicit vitals.
    let corpse_map = player.corpse.map(|(map, ..)| map);
    player.player_flags &= !PLAYER_FLAGS_GHOST;
    player.corpse = None;
    player.health = health.clamp(1, player.max_health);
    // SetPower(MANA, mana); SetPower(RAGE, 0); SetPower(ENERGY, max).
    player.power = match power_kind(player.class) {
        PowerKind::Rage => 0,
        PowerKind::Energy => player.max_power,
        PowerKind::Mana => mana.min(player.max_power),
    };
    let (health, power, flags, class) = (
        player.health,
        player.power,
        player.player_flags,
        player.class,
    );
    // SpawnCorpseBones: the body turns to bones — consumed, not reclaimed.
    world.spawn_corpse_bones(caster, corpse_map);
    world.broadcast_player_flags(caster, flags);
    world.broadcast_health(caster, health, true);
    world.broadcast_class_power(caster, class, power);
    // Living again: drop the ghost auras (restore living speed).
    world.end_ghost(caster);
    world.persist_death_state(caster);
}
