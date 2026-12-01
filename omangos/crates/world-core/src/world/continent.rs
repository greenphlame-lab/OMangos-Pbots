//! Per-map outdoor-PvP behaviour, extracted from [`MapState`](super::MapState).
//!
//! The Silithus / Eastern Plaguelands objectives and the shared capture-point tick that previously
//! lived as `impl MapState` methods now live here on [`OutdoorPvpState`](outdoor_pvp::OutdoorPvpState)
//! (the `Continent` payload of [`MapKind`](super::MapKind)). This is a pure structural move — the map
//! task still owns the state directly (no locking, no sharing); only the *home* of the behaviour
//! changes. Methods that read/write the continent state take `world: &mut MapState` (reached through a
//! take-reinstate `MapState::with_continent`, so `self` is the objective state and `world` the map);
//! the world-only helpers that carry no continent state are module free fns taking `world`, mirroring
//! the battleground slice. `OutdoorPvpState` itself (the capture-point math + consts) stays in
//! [`crate::outdoor_pvp`]; only the behaviour relocates.

use std::collections::HashSet;
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use super::{
    Entity, MapState, Position, distance_3d, entities, horizontal_distance, is_alliance_race,
};
use crate::auras;
use crate::lang;
use crate::outdoor_pvp::{self, OutdoorPvpState};

impl OutdoorPvpState {
    /// Ticks every capture-point GO on this map on a ~5-second cadence: counts the alliance/horde
    /// players in each point's radius, advances its slider, and sends the bar enter/leave + value
    /// world states. Answers the capture events that fired, each as `(event, capture point, first
    /// capturing player)`, for the caller to raise through [`MapState::start_events`] once this
    /// state is back on the map. upstream: the capture-point branch of `GameObject::Update` →
    /// `TickCapturePoint`, ending in `StartEvents_Event(GetMap(), eventId, this,
    /// *capturingPlayers.begin(), true)` (GameObject.cpp:2435-2436).
    pub(crate) fn tick(
        &mut self,
        world: &mut MapState,
        now: Instant,
    ) -> Vec<(u32, ObjectGuid, ObjectGuid)> {
        /// The capture-point update interval. upstream: the ~5s GO capture tick.
        const CAPTURE_TICK: Duration = Duration::from_secs(5);
        if now.duration_since(self.last_capture_tick) < CAPTURE_TICK {
            return Vec::new();
        }
        self.last_capture_tick = now;
        let points: Vec<(ObjectGuid, Position, Box<[u32; 24]>)> = world
            .sim
            .map
            .iter()
            .filter_map(|entity| match entity {
                Entity::GameObject(go) if go.go_type == entities::go_type::CAPTURE_POINT => {
                    Some((go.guid, go.position, Box::new(go.data)))
                }
                _ => None,
            })
            .collect();
        points
            .into_iter()
            .filter_map(|(go_guid, go_pos, data)| {
                self.tick_one_capture_point(world, go_guid, go_pos, &data)
            })
            .collect()
    }

    /// Advances one capture point: enter/leave bar packets for the players in its radius, the slider
    /// move, and the fired event, answered as `(event, capture point, first capturing player)`.
    /// upstream: `GameObject::TickCapturePoint`.
    fn tick_one_capture_point(
        &mut self,
        world: &mut MapState,
        go_guid: ObjectGuid,
        go_pos: Position,
        data: &[u32; 24],
    ) -> Option<(u32, ObjectGuid, ObjectGuid)> {
        let info = outdoor_pvp::CapturePointInfo::from_go_data(data);
        // The players standing in the point's radius who may use it, with their team. Only an
        // eligible player moves the slider — `Player::CanUseCapturePoint`: alive, PvP-flagged (or on
        // a PvP realm), not stealthed, not invisible, not flying, not on a taxi, and not a GM. The
        // map-task gates (GM mode, taxi, flight, stealth and invisibility auras) are applied after
        // the map borrow ends.
        let pvp_realm = is_pvp_realm(world);
        let candidates: Vec<(ObjectGuid, bool)> = world
            .sim
            .map
            .entities_near(&go_pos)
            .into_iter()
            .filter_map(|entity| match entity {
                Entity::Player(player)
                    if can_use_capture_point(player, pvp_realm)
                        && distance_3d(&player.position, &go_pos) <= info.radius =>
                {
                    Some((player.guid, is_alliance_race(player.race)))
                }
                _ => None,
            })
            .collect();
        let in_range: Vec<(ObjectGuid, bool)> = candidates
            .into_iter()
            .filter(|&(guid, _)| {
                !world.sim.gm.mode.contains(&guid)
                    && !world.sim.transport.taxi_flights.contains_key(&guid)
                    // `HasStealthAura()` is `HasAuraType(SPELL_AURA_MOD_STEALTH)` — the stealth
                    // STATE (aura 16), not stealth strength. A bare `MOD_STEALTH_LEVEL` (154) aura
                    // stealths nobody, and every Night Elf carries one permanently (Shadowmeld
                    // Passive), as does every Master of Deception rogue and Feral Instinct druid.
                    && !world.sim.aura.is_stealthed(guid)
                    && !has_invisibility_aura(world, guid)
                    && !has_flying_movement_flag(world, guid)
            })
            .collect();
        let current: HashSet<ObjectGuid> = in_range.iter().map(|&(guid, _)| guid).collect();
        let previous = self.capture_users.remove(&go_guid).unwrap_or_default();
        // New arrivals get the bar shown with its current value; those who left get it hidden.
        let slider_now = self
            .capture_points
            .get(&go_guid)
            .map_or(50, outdoor_pvp::CapturePoint::slider_value);
        for &entered in current.difference(&previous) {
            world.send_world_state_to(entered, info.world_state3, info.neutral_percent);
            world.send_world_state_to(entered, info.world_state2, slider_now);
            world.send_world_state_to(entered, info.world_state1, outdoor_pvp::WORLD_STATE_ADD);
        }
        for &left in previous.difference(&current) {
            world.send_world_state_to(left, info.world_state1, outdoor_pvp::WORLD_STATE_REMOVE);
        }
        // An empty point only goes inactive: its slider and capture state stay on the object, so
        // the next arrival finds the point where the last one left it. upstream:
        // `GameObject::TickCapturePoint`'s `if (rangePlayers == 0) { ... return; }` — the
        // `m_captureSlider` / `m_captureState` members are untouched.
        if current.is_empty() {
            return None;
        }
        self.capture_users.insert(go_guid, current);
        let alliance = i32::try_from(in_range.iter().filter(|&&(_, a)| a).count()).unwrap_or(0);
        let horde = i32::try_from(in_range.len()).unwrap_or(0) - alliance;
        let point = self.capture_points.entry(go_guid).or_default();
        let tick = point.tick(alliance, horde, &info);
        if let Some(slider) = tick.slider {
            for &(player, _) in &in_range {
                world.send_world_state_to(player, info.world_state2, slider);
            }
        }
        if tick.event == 0 {
            return None;
        }
        // First (neutral → progress) capture: the capturing team's nearby players get the
        // tower-quest kill credit, before the event is raised. upstream: `TickCapturePoint`'s
        // progress arms — `outdoorPvP->HandleObjectiveComplete(eventId, capturingPlayers,
        // progressFaction)` while `m_captureState == CAPTURE_STATE_NEUTRAL` (GameObject.cpp:2386-2401).
        if tick.objective_complete
            && let Some((tower, team)) = outdoor_pvp::ep_tower_event(tick.event)
        {
            ep_objective_complete(world, tower, team, &in_range);
        }
        let near = in_range.first().map_or(go_guid, |&(player, _)| player);
        Some((tick.event, go_guid, near))
    }

    /// `OutdoorPvP::HandleEvent` for the script of `source`'s zone: only Eastern Plaguelands
    /// answers, taking a tower event raised by that tower's own banner as its capture. Answers
    /// whether the event was fully handled, which keeps its `dbscripts_on_event` rows from
    /// running: a capture handled in-code (the Northpass shrine, the Crownguard graveyard, every
    /// neutral loss, Eastwall while Northpass is held) suppresses the DB summon; an
    /// owner-unchanged or foreign event answers `false` and lets it run.
    ///
    /// upstream: classic/src/game/OutdoorPvP/OutdoorPvPEP.cpp `OutdoorPvPEP::HandleEvent`
    /// (:187-217); classic/src/game/OutdoorPvP/OutdoorPvP.h `OutdoorPvP::HandleEvent` (:58, the
    /// `false` every other script — Silithus — keeps)
    pub(crate) fn handle_event(
        &mut self,
        world: &mut MapState,
        zone: u32,
        event: u32,
        source: ObjectGuid,
    ) -> bool {
        if zone != outdoor_pvp::ZONE_ID_EASTERN_PLAGUELANDS {
            return false;
        }
        let Some(Entity::GameObject(go)) = world.sim.map.get(source) else {
            return false;
        };
        let (entry, go_pos) = (go.entry, go.position);
        let Some(banner_tower) = outdoor_pvp::EP_TOWER_BANNERS
            .iter()
            .position(|&banner| banner == entry)
        else {
            return false;
        };
        match outdoor_pvp::ep_tower_event(event) {
            Some((tower, _)) if tower == banner_tower => {}
            _ => return false,
        }
        match self.ep_handle_event(world, event) {
            Some((team, event_handled)) => {
                set_tower_banners(world, source, go_pos, team);
                event_handled
            }
            None => false,
        }
    }

    /// Processes an EP tower capture event: resolves the tower + new owner, and (if the owner truly
    /// changed) applies the capture, returning the new controlling team for the banner visual plus
    /// whether the capture was fully handled in-code. `event_handled` mirrors
    /// `ProcessCaptureEvent`'s return: `true` when nothing more is needed (the Northpass shrine, the
    /// Crownguard graveyard link, and every neutral loss are handled here); `false` when the DB
    /// event-script must still run the bonus summons — the Plaguewood flight master always, and the
    /// Eastwall soldiers only when the capturing team does not also hold Northpass. `None` (owner
    /// unchanged / non-tower event) leaves the DB script to run, matching upstream's `HandleEvent`
    /// returning `false`. upstream: `OutdoorPvPEP::HandleEvent` / `ProcessCaptureEvent`.
    fn ep_handle_event(
        &mut self,
        world: &mut MapState,
        event_id: u32,
    ) -> Option<(outdoor_pvp::ZoneTeam, bool)> {
        let (tower, team) = outdoor_pvp::ep_tower_event(event_id)?;
        // Skip when the owner did not change (a progress event after a contest event). upstream's
        // `plaguelandsTowerEvents[i][j].team != m_towerOwner[i]` guard.
        if self.eastern_plaguelands.tower_owner(tower) == team {
            return None;
        }
        let world_state = outdoor_pvp::ep_tower_world_state(tower, team);
        let capture = self.eastern_plaguelands.capture(tower, team, world_state);
        apply_ep_capture(world, capture);
        // The tower count moved, so Stratholme and Scholomance have to hear about it — upstream's
        // BuffTeam reaches into their maps directly; here it travels through the registry.
        publish_outdoor_pvp(world, self.snapshot());
        // Announce the capture zone-wide (non-neutral progress events only; neutral losses carry no
        // message). upstream: HandleEvent's SendDefenseMessageBroadcastText on the owner change.
        if let Some(text_id) = outdoor_pvp::ep_defense_message(tower, team)
            && let Some(line) = world.sim.ai_store.clone().text(text_id).cloned()
        {
            // The whole `broadcast_text` row travels, not one language of it: the registry that
            // owns the session list resolves it once per receiver, which is where upstream's
            // `bct->GetText(session->GetSessionDbLocaleIndex())` sits too.
            world.send_defense_message(outdoor_pvp::ZONE_ID_EASTERN_PLAGUELANDS, line.text.clone());
        }
        // Losing a tower (it returns to neutral) dismisses its bonus creatures. upstream:
        // ProcessCaptureEvent's neutral branch (UnsummonFlightMaster / UnsummonSoldiers).
        if team == outdoor_pvp::ZoneTeam::Neutral {
            let now = Instant::now();
            if tower == outdoor_pvp::TOWER_ID_PLAGUEWOOD {
                if let Some(flight_master) = self.ep_flight_master.take() {
                    world.despawn_creature(flight_master, now);
                }
            } else if tower == outdoor_pvp::TOWER_ID_EASTWALL {
                for soldier in std::mem::take(&mut self.ep_soldiers) {
                    world.despawn_creature(soldier, now);
                }
            }
        }
        // Whether the capture is fully resolved in-code; a `false` lets the DB script run the summon.
        // upstream: ProcessCaptureEvent's `eventHandled` switch.
        let event_handled = if team == outdoor_pvp::ZoneTeam::Neutral {
            true
        } else {
            match tower {
                outdoor_pvp::TOWER_ID_PLAGUEWOOD => false,
                outdoor_pvp::TOWER_ID_EASTWALL => {
                    self.eastern_plaguelands
                        .tower_owner(outdoor_pvp::TOWER_ID_NORTHPASS)
                        == team
                }
                _ => true,
            }
        };
        Some((team, event_handled))
    }

    /// Tracks an EP tower-bonus creature as it spawns from a capture event script: the Plaguewood
    /// flight master takes its owner's faction + spirit particles; the Eastwall soldiers are
    /// recorded so they can be dismissed when the tower is lost. upstream:
    /// `OutdoorPvPEP::HandleCreatureCreate`.
    pub(crate) fn ep_handle_creature_create(&mut self, world: &mut MapState, guid: ObjectGuid) {
        let entry = guid.entry();
        if entry == outdoor_pvp::NPC_SPECTRAL_FLIGHT_MASTER {
            self.ep_flight_master = Some(guid);
            let alliance = self
                .eastern_plaguelands
                .tower_owner(outdoor_pvp::TOWER_ID_PLAGUEWOOD)
                == outdoor_pvp::ZoneTeam::Alliance;
            let (faction_alliance, faction_horde) = outdoor_pvp::FLIGHT_MASTER_FACTION;
            world.set_creature_faction(
                guid,
                if alliance {
                    faction_alliance
                } else {
                    faction_horde
                },
            );
            let (particles_alliance, particles_horde) = outdoor_pvp::FLIGHT_MASTER_PARTICLES;
            let particles = if alliance {
                particles_alliance
            } else {
                particles_horde
            };
            super::cast_state::mark_next_cast_at_unit(world);
            super::cast_state::execute_cast(world, guid, particles, guid, 0, None, None, true);
        } else if outdoor_pvp::EP_SOLDIER_NPCS.contains(&entry) {
            self.ep_soldiers.push(guid);
        }
    }

    /// Eastern Plaguelands zone entry: send the tower world states and grant the player's team's
    /// current Echoes of Lordaeron buff. upstream: `OutdoorPvPEP::HandlePlayerEnterZone`.
    pub(crate) fn ep_enter(&mut self, world: &mut MapState, player_guid: ObjectGuid) {
        // `OutdoorPvp.EPEnabled` off leaves the zone's tower UI blank, exactly as upstream's
        // `FillInitialWorldStates` sends nothing. upstream:
        // `if (sWorld.getConfig(CONFIG_BOOL_OUTDOORPVP_EP_ENABLED))`
        if !world.sim.config.outdoor_pvp.ep_enabled {
            return;
        }
        let states = self.eastern_plaguelands.tower_world_states();
        world.send_world_state_to(
            player_guid,
            outdoor_pvp::WORLD_STATE_EP_TOWER_COUNT_ALLIANCE,
            u32::from(self.eastern_plaguelands.towers(true)),
        );
        world.send_world_state_to(
            player_guid,
            outdoor_pvp::WORLD_STATE_EP_TOWER_COUNT_HORDE,
            u32::from(self.eastern_plaguelands.towers(false)),
        );
        for state in states {
            world.send_world_state_to(player_guid, state, outdoor_pvp::WORLD_STATE_ADD);
        }
        let alliance = world.player_alliance(player_guid);
        if let Some(spell) =
            outdoor_pvp::echoes_buff(self.eastern_plaguelands.towers(alliance), alliance)
        {
            super::cast_state::mark_next_cast_at_unit(world);
            super::cast_state::execute_cast(
                world,
                player_guid,
                spell,
                player_guid,
                0,
                None,
                None,
                true,
            );
        }
    }

    /// The Eastern Plaguelands graveyard to exclude when selecting a dying player's resurrection
    /// point: it is usable only by the team that holds Crownguard (else neutral / enemy-held).
    /// upstream: the `OutdoorPvPEP` `SetGraveYardLinkTeam` override on Crownguard capture.
    pub(crate) fn ep_graveyard_restriction(&self, alliance: bool) -> Option<u32> {
        (!self
            .eastern_plaguelands
            .tower_owner(outdoor_pvp::TOWER_ID_CROWNGUARD)
            .owns(alliance))
        .then_some(outdoor_pvp::EP_GRAVEYARD_SAFE_LOC)
    }

    /// Silithus zone entry: (re)send the objective world states and grant the controlling team's
    /// Cenarion Favor buff. upstream: `OutdoorPvPSI::HandlePlayerEnterZone` + `FillInitialWorldStates`.
    pub(crate) fn silithus_enter(&mut self, world: &mut MapState, player_guid: ObjectGuid) {
        self.send_silithus_worldstates(world, player_guid);
        // Clear any stale buff first (a relog can leave the aura behind). upstream's RemoveAuras.
        super::aura_state::remove_aura(world, player_guid, outdoor_pvp::SPELL_CENARION_FAVOR);
        if self
            .silithus
            .owner()
            .owns(world.player_alliance(player_guid))
        {
            super::cast_state::mark_next_cast_at_unit(world);
            super::cast_state::execute_cast(
                world,
                player_guid,
                outdoor_pvp::SPELL_CENARION_FAVOR,
                player_guid,
                0,
                None,
                None,
                true,
            );
        }
    }

    /// Sends the three Silithus objective world states to one player — nothing at all when
    /// `OutdoorPvp.SIEnabled` is off, which is what leaves the zone's UI blank on a realm that does
    /// not run the objective. upstream: `OutdoorPvPSI::FillInitialWorldStates`, whose whole body is
    /// inside `if (sWorld.getConfig(CONFIG_BOOL_OUTDOORPVP_SI_ENABLED))`.
    fn send_silithus_worldstates(&self, world: &MapState, player_guid: ObjectGuid) {
        if !world.sim.config.outdoor_pvp.si_enabled {
            return;
        }
        for (state, value) in [
            (
                outdoor_pvp::WORLD_STATE_SI_GATHERED_A,
                u32::from(self.silithus.resources(true)),
            ),
            (
                outdoor_pvp::WORLD_STATE_SI_GATHERED_H,
                u32::from(self.silithus.resources(false)),
            ),
            (
                outdoor_pvp::WORLD_STATE_SI_SILITHYST_MAX,
                u32::from(outdoor_pvp::MAX_SILITHYST),
            ),
        ] {
            world.send_world_state_to(player_guid, state, value);
        }
    }

    /// Delivers a carried silithyst at a faction turn-in trigger: rewards the carrier and advances
    /// the objective, capturing the zone (and buffing the team) on the 200th delivery. Returns
    /// whether the delivery happened (the carrier must hold the silithyst aura). upstream:
    /// `OutdoorPvPSI::HandleAreaTrigger`.
    pub(crate) fn silithus_deliver(
        &mut self,
        world: &mut MapState,
        player_guid: ObjectGuid,
        alliance: bool,
    ) -> bool {
        let carrying = world
            .sim
            .aura
            .book
            .of(player_guid)
            .iter()
            .any(|aura| aura.spell == outdoor_pvp::SPELL_SILITHYST);
        let alive = world
            .sim
            .map
            .get(player_guid)
            .is_some_and(|entity| entity.health() > 0);
        // A GM carrying silithyst does not deliver it. upstream: HandleAreaTrigger's
        // `IsGameMaster() || IsDead()` early return.
        if !alive || !carrying || world.sim.gm.mode.contains(&player_guid) {
            return false;
        }
        let delivery = self.silithus.deliver(alliance);
        let team_state = if alliance {
            outdoor_pvp::WORLD_STATE_SI_GATHERED_A
        } else {
            outdoor_pvp::WORLD_STATE_SI_GATHERED_H
        };
        // Broadcast the updated counter to everyone in the zone.
        for player in silithus_players(world) {
            world.send_world_state_to(player, team_state, u32::from(delivery.count));
        }
        if delivery.captured {
            // Both counters reset on capture: tell the zone the other team's count too, buff the
            // new owner, and announce the capture.
            let other_state = if alliance {
                outdoor_pvp::WORLD_STATE_SI_GATHERED_H
            } else {
                outdoor_pvp::WORLD_STATE_SI_GATHERED_A
            };
            for player in silithus_players(world) {
                world.send_world_state_to(player, other_state, 0);
            }
            silithus_buff_zone(world, alliance);
            silithus_announce_capture(world, alliance);
            // The zone changed hands, so the Ahn'Qiraj instances and the Gates have to hear about
            // it — upstream's BuffTeam reaches into their maps directly.
            publish_outdoor_pvp(world, self.snapshot());
        }
        // Reward the carrier: consume the silithyst, grant the delivery buff + reputation, the
        // honor CP, and the quest credit.
        world.add_honor_cp(
            player_guid,
            outdoor_pvp::HONOR_REWARD_SILITHYST,
            false,
            false,
            ObjectGuid::EMPTY,
            0,
        );
        super::aura_state::remove_aura(world, player_guid, outdoor_pvp::SPELL_SILITHYST);
        super::cast_state::mark_next_cast_at_unit(world);
        super::cast_state::execute_cast(
            world,
            player_guid,
            outdoor_pvp::SPELL_TRACES_OF_SILITHYST,
            player_guid,
            0,
            None,
            None,
            true,
        );
        world.modify_reputation(
            player_guid,
            outdoor_pvp::FACTION_CENARION_CIRCLE,
            outdoor_pvp::REPUTATION_REWARD_SILITHYST,
            crate::hooks::ReputationSource::Script,
        );
        // Kill-credit the per-faction dummy npc (only quests with that active objective advance, so
        // the credit is a no-op for anyone not on the quest — the upstream incomplete gate is just
        // an optimization). upstream: `KilledMonsterCredit(NPC_SILITHUS_DUST_QUEST_*)`.
        let credit_npc = if alliance {
            outdoor_pvp::NPC_SILITHUS_DUST_QUEST_ALLIANCE
        } else {
            outdoor_pvp::NPC_SILITHUS_DUST_QUEST_HORDE
        };
        world.quest_credit(
            player_guid,
            i32::try_from(credit_npc).unwrap_or(0),
            player_guid,
            0,
            false,
        );
        true
    }
}

/// The half of the capture-point eligibility test that reads only the player entity: alive, and
/// PvP-flagged unless `pvp_realm` supplies that arm for everyone. The remaining predicates (GM,
/// taxi, stealth and invisibility auras) live outside the entity and are applied by the caller once
/// the map borrow ends.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseCapturePoint`
fn can_use_capture_point(player: &entities::Player, pvp_realm: bool) -> bool {
    !player.is_dead() && (player.unit_flags & entities::UNIT_FLAG_PVP != 0 || pvp_realm)
}

/// Whether the player's last movement packet claimed `MOVEFLAG_FLYING` (`0x0000_0800`) — upstream's
/// `Player::CanFly()`, which is *only* ever that bit off the client's own `MovementInfo`; no core
/// code path in 1.12 ever adds it server-side. The reference reads it straight off
/// `m_movementInfo`, and so does this: the port stores the whole struct per client-driven unit
/// (`MapState::movement_info`), so no new state is needed.
///
/// This is not dead weight in 1.12 even though there are no flying mounts. The bit reaches the
/// server only from a client that puts it in a movement packet, which the reference's own anticheat
/// classifies as a fly hack (`flyHackFlags1`/`flyHackFlags2`, Anticheat movement.cpp:136-137) — so
/// what this arm actually denies is a fly-hacking client's claim on a tower. Note `.gm fly` sets
/// `MOVEFLAG_CAN_FLY` (`0x0080_0000`), a *different* bit `CanUseCapturePoint` does not read; a GM is
/// excluded by the GM arm instead.
///
/// upstream: classic/src/game/Entities/Player.h `Player::CanFly` (`:2068`) via
/// classic/src/game/Entities/Object.h `MOVEFLAG_FLYING` (`:767`)
pub(crate) fn has_flying_movement_flag(world: &MapState, guid: ObjectGuid) -> bool {
    /// upstream: classic/src/game/Entities/Object.h `MOVEFLAG_FLYING` (`:767`).
    const MOVEFLAG_FLYING: u32 = 0x0000_0800;
    world
        .sim
        .movement_info
        .get(&guid)
        .is_some_and(|movement| movement.flags & MOVEFLAG_FLYING != 0)
}

/// Whether this realm flags everyone for open-world PvP: the `GameType` config value (`Server`
/// section) is one of the PvP realm types, in which case `CanUseCapturePoint` needs no per-player
/// PvP flag. `REALM_TYPE_NORMAL` (0) — the default — and `REALM_TYPE_RP` (6) are not.
///
/// upstream: classic/src/game/World/World.h `World::IsPvPRealm`
fn is_pvp_realm(world: &MapState) -> bool {
    /// `REALM_TYPE_PVP`. upstream: World.h `RealmType`.
    const REALM_TYPE_PVP: u32 = 1;
    /// `REALM_TYPE_RPPVP`. upstream: World.h `RealmType`.
    const REALM_TYPE_RPPVP: u32 = 8;
    /// `REALM_TYPE_FFA_PVP` — CMaNGOS's custom free-for-all type. upstream: World.h `RealmType`.
    const REALM_TYPE_FFA_PVP: u32 = 16;
    matches!(
        world.sim.config.server.game_type,
        REALM_TYPE_PVP | REALM_TYPE_RPPVP | REALM_TYPE_FFA_PVP
    )
}

/// Whether the unit carries a `SPELL_AURA_MOD_INVISIBILITY` (18) aura — an Invisibility Potion
/// drinker, say. Keyed off the aura's presence, not off the resulting invisibility value, so it
/// matches `HasAuraType`'s walk of `m_modAuras[SPELL_AURA_MOD_INVISIBILITY]`: a player who is merely
/// drunk carries an invisibility *value* without any such aura (upstream sets it through
/// `SetInvisibilityValue`) and so is not excluded here either.
///
/// upstream: classic/src/game/Entities/Unit.h `Unit::HasInvisibilityAura`
fn has_invisibility_aura(world: &MapState, unit: ObjectGuid) -> bool {
    world.sim.aura.book.of(unit).iter().any(|aura| {
        aura.modifiers
            .iter()
            .any(|&(kind, _, _)| kind == auras::AURA_MOD_INVISIBILITY)
    })
}

/// Silithus zone exit: drop the Cenarion Favor buff. upstream: `HandlePlayerLeaveZone`.
pub(crate) fn silithus_leave(world: &mut MapState, player_guid: ObjectGuid) {
    super::aura_state::remove_aura(world, player_guid, outdoor_pvp::SPELL_CENARION_FAVOR);
}

/// The players currently standing in Silithus on this map. upstream: `OutdoorPvP::m_zonePlayers`.
fn silithus_players(world: &MapState) -> Vec<ObjectGuid> {
    world.players_in_zone(outdoor_pvp::ZONE_ID_SILITHUS)
}

/// Picks up a silithyst geyser/mound: flags the player for PvP, grants the carry aura, and
/// despawns the object. upstream: `OutdoorPvPSI::HandleGameObjectUse`.
pub(crate) fn silithus_pickup(
    world: &mut MapState,
    player_guid: ObjectGuid,
    object_guid: ObjectGuid,
) {
    super::cast_state::mark_next_cast_at_unit(world);
    super::cast_state::execute_cast(
        world,
        player_guid,
        outdoor_pvp::SPELL_SILITHYST,
        player_guid,
        0,
        None,
        None,
        true,
    );
    world.update_pvp(player_guid, true, false);
    world.despawn_gameobject(object_guid, Instant::now());
}

/// Applies Cenarion Favor to every player of `alliance`'s team standing in Silithus. upstream:
/// `OutdoorPvP::BuffTeam`.
fn silithus_buff_zone(world: &mut MapState, alliance: bool) {
    for player in silithus_players(world) {
        if world.player_alliance(player) == alliance {
            super::cast_state::mark_next_cast_at_unit(world);
            super::cast_state::execute_cast(
                world,
                player,
                outdoor_pvp::SPELL_CENARION_FAVOR,
                player,
                0,
                None,
                None,
                true,
            );
        }
    }
}

/// Drops the carried silithyst (cancelling the aura) unless the player is at their delivery
/// trigger. upstream: `OutdoorPvPSI::HandleDropFlag`. Returns whether the drop was handled.
pub(crate) fn silithus_drop_flag(
    world: &mut MapState,
    player_guid: ObjectGuid,
    spell: u32,
) -> bool {
    if spell != outdoor_pvp::SPELL_SILITHYST {
        return false;
    }
    // Don't drop right on your faction's delivery trigger — you would deliver there instead.
    // upstream: HandleDropFlag's hardcoded area-trigger distance check (5 yd).
    let alliance = world.player_alliance(player_guid);
    let (dx, dy, dz) = if alliance {
        (-7142.04_f32, 1397.92, 4.327)
    } else {
        (-7588.48, 756.806, -16.425)
    };
    if let Some(Entity::Player(player)) = world.sim.map.get(player_guid) {
        let (px, py, pz) = (player.position.x, player.position.y, player.position.z);
        let dist_sq = (px - dx).powi(2) + (py - dy).powi(2) + (pz - dz).powi(2);
        if dist_sq <= 25.0 {
            return false;
        }
    }
    super::cast_state::mark_next_cast_at_unit(world);
    super::cast_state::execute_cast(
        world,
        player_guid,
        outdoor_pvp::SPELL_SILITHYST_FLAG_DROP,
        player_guid,
        0,
        None,
        None,
        true,
    );
    true
}

/// Announces a Silithus capture to every in-world player on every continent.
///
/// The announcement is a `mangos_string` id, not a literal — so each session reads it in its own
/// language, an operator can reword it, and it cannot drift from the row. It had drifted: the two
/// literals this replaces said "…and now controls Silithus!" where rows 1635/1636 say
/// "|cffffff00The Alliance has collected 200 silithyst!|r", colour codes included.
///
/// upstream: classic/src/game/OutdoorPvP/OutdoorPvPSI.cpp
/// `sWorld.SendDefenseMessage(ZONE_ID_SILITHUS, LANG_OPVP_SI_CAPTURE_A)` (:100) / `_H` (:130)
fn silithus_announce_capture(world: &MapState, alliance: bool) {
    let text_id = if alliance {
        lang::OPVP_SI_CAPTURE_A
    } else {
        lang::OPVP_SI_CAPTURE_H
    };
    world.send_defense_message_id(outdoor_pvp::ZONE_ID_SILITHUS, text_id);
}

/// Grants the tower-capture quest credit + honor to the capturing team's players in range.
/// upstream: `OutdoorPvPEP::HandleObjectiveComplete`.
fn ep_objective_complete(
    world: &mut MapState,
    tower: usize,
    team: outdoor_pvp::ZoneTeam,
    in_range: &[(ObjectGuid, bool)],
) {
    let Some(&doodad) = outdoor_pvp::EP_TOWER_QUEST_DOODADS.get(tower) else {
        return;
    };
    let alliance = team == outdoor_pvp::ZoneTeam::Alliance;
    let credit = i32::try_from(doodad).unwrap_or(0);
    for &(player, player_alliance) in in_range {
        if player_alliance == alliance {
            world.quest_credit(player, credit, player, 0, false);
            world.add_honor_cp(
                player,
                outdoor_pvp::HONOR_REWARD_PLAGUELANDS,
                false,
                false,
                ObjectGuid::EMPTY,
                0,
            );
        }
    }
}

/// Sets a captured tower's banner GOs (the capture-point banner + the nearby tower flags) to the
/// controlling team's artkit and plays the capture animation. upstream:
/// `OutdoorPvP::SetBannerVisual` over `m_towerBanners[towerId]`.
fn set_tower_banners(
    world: &MapState,
    capture_point: ObjectGuid,
    position: Position,
    team: outdoor_pvp::ZoneTeam,
) {
    let (artkit, anim) = outdoor_pvp::banner_visual(team);
    let banners: Vec<ObjectGuid> = std::iter::once(capture_point)
        .chain(
            world
                .sim
                .map
                .entities_near(&position)
                .into_iter()
                .filter_map(|entity| match entity {
                    Entity::GameObject(go)
                        if go.entry == outdoor_pvp::GO_TOWER_FLAG
                            && horizontal_distance(&go.position, &position) <= 50.0 =>
                    {
                        Some(go.guid)
                    }
                    _ => None,
                }),
        )
        .collect();
    for banner in banners {
        world.broadcast_raw_near(banner, &[(outdoor_pvp::GAMEOBJECT_ARTKIT_FIELD, artkit)]);
        let (opcode, body) = wire::server::gameobject::custom_anim(banner.raw(), anim);
        world.broadcast_near_raw(banner, opcode, &body);
    }
}

/// Carries out an EP capture: re-buffs both teams' Echoes of Lordaeron to their new tower counts
/// and pushes the tower-count + tower-state world states to the zone. upstream:
/// `OutdoorPvPEP::ProcessCaptureEvent` (the banner artkit visual is cosmetic and deferred).
fn apply_ep_capture(world: &mut MapState, capture: outdoor_pvp::EpCapture) {
    if let Some(spell) = capture.remove_alliance {
        ep_set_buff(world, true, spell, false);
    }
    if let Some(spell) = capture.remove_horde {
        ep_set_buff(world, false, spell, false);
    }
    for player in world.players_in_zone(outdoor_pvp::ZONE_ID_EASTERN_PLAGUELANDS) {
        world.send_world_state_to(
            player,
            capture.old_world_state,
            outdoor_pvp::WORLD_STATE_REMOVE,
        );
        world.send_world_state_to(
            player,
            capture.new_world_state,
            outdoor_pvp::WORLD_STATE_ADD,
        );
        world.send_world_state_to(
            player,
            outdoor_pvp::WORLD_STATE_EP_TOWER_COUNT_ALLIANCE,
            u32::from(capture.towers_alliance),
        );
        world.send_world_state_to(
            player,
            outdoor_pvp::WORLD_STATE_EP_TOWER_COUNT_HORDE,
            u32::from(capture.towers_horde),
        );
    }
    if let Some(spell) = capture.apply_alliance {
        ep_set_buff(world, true, spell, true);
    }
    if let Some(spell) = capture.apply_horde {
        ep_set_buff(world, false, spell, true);
    }
}

/// Applies (`apply`) or removes an Echoes of Lordaeron buff for every player of `alliance`'s
/// team in Eastern Plaguelands. upstream: `OutdoorPvP::BuffTeam`.
fn ep_set_buff(world: &mut MapState, alliance: bool, spell: u32, apply: bool) {
    for player in world.players_in_zone(outdoor_pvp::ZONE_ID_EASTERN_PLAGUELANDS) {
        if world.player_alliance(player) == alliance {
            if apply {
                super::cast_state::mark_next_cast_at_unit(world);
                super::cast_state::execute_cast(world, player, spell, player, 0, None, None, true);
            } else {
                super::aura_state::remove_aura(world, player, spell);
            }
        }
    }
}

/// Eastern Plaguelands zone exit: strip any Echoes of Lordaeron buff. upstream:
/// `OutdoorPvPEP::HandlePlayerLeaveZone`.
pub(crate) fn ep_leave(world: &mut MapState, player_guid: ObjectGuid) {
    for &(alliance_spell, horde_spell) in &outdoor_pvp::EP_ECHOES_BUFFS {
        super::aura_state::remove_aura(world, player_guid, alliance_spell);
        super::aura_state::remove_aura(world, player_guid, horde_spell);
    }
}

// --- Affected zones (GetScriptOfAffectedZone). --------------------------------------------------
//
// Five zones are not outdoor-PvP zones themselves but sit under one: the two Ahn'Qiraj instances and
// the Gates under Silithus, Stratholme and Scholomance under the Eastern Plaguelands towers. A
// player there is on the script's roster with `isMainZone = false` — they hold the controlling
// team's buff, but the objective's world states are never sent to them and never removed from them.
//
// Four of the five are on instance maps, which have no `OutdoorPvpState`, so the count reaches them
// as an `OutdoorPvpSnapshot` published by the continent (see that type for why a snapshot and not a
// value stamped onto the player).

/// Applies the affected-zone half of a zone change: strip the old zone's buff, grant the new one's.
/// Leaving is unconditional and does not depend on the arriving zone, mirroring upstream's separate
/// `HandlePlayerLeaveZone` / `HandlePlayerEnterZone` calls.
///
/// upstream: classic/src/game/OutdoorPvP/OutdoorPvPMgr.cpp
/// [`OutdoorPvPMgr::HandlePlayerLeaveZone`] / [`OutdoorPvPMgr::HandlePlayerEnterZone`] taking their
/// `GetScriptOfAffectedZone` arm
pub(crate) fn affected_zone_update(
    world: &mut MapState,
    player_guid: ObjectGuid,
    zone: u32,
    old_zone: u32,
) {
    if let Some(left) = outdoor_pvp::script_of_affected_zone(old_zone) {
        remove_affected_zone_buffs(world, player_guid, left);
    }
    if let Some(entered) = outdoor_pvp::script_of_affected_zone(zone) {
        grant_affected_zone_buff(world, player_guid, entered);
    }
}

/// Grants the player their team's current buff for `zone`'s objective, after clearing any stale tier
/// (a relog can leave the aura behind, and the tier changes with the tower count).
/// upstream: the `RemoveAurasDueToSpell` loop + `CastSpell` of `HandlePlayerEnterZone`.
fn grant_affected_zone_buff(
    world: &mut MapState,
    player_guid: ObjectGuid,
    zone: outdoor_pvp::AffectedZone,
) {
    remove_affected_zone_buffs(world, player_guid, zone);
    let alliance = world.player_alliance(player_guid);
    let Some(spell) = world
        .sim
        .outdoor_pvp_shared
        .affected_zone_buff(zone, alliance)
    else {
        return;
    };
    super::cast_state::mark_next_cast_at_unit(world);
    super::cast_state::execute_cast(world, player_guid, spell, player_guid, 0, None, None, true);
}

/// Strips every tier of `zone`'s objective buff from the player.
/// upstream: the `RemoveAurasDueToSpell` loop of `HandlePlayerLeaveZone`.
fn remove_affected_zone_buffs(
    world: &mut MapState,
    player_guid: ObjectGuid,
    zone: outdoor_pvp::AffectedZone,
) {
    match zone {
        outdoor_pvp::AffectedZone::Silithus => {
            super::aura_state::remove_aura(world, player_guid, outdoor_pvp::SPELL_CENARION_FAVOR);
        }
        outdoor_pvp::AffectedZone::EasternPlaguelands => {
            for &(alliance_spell, horde_spell) in &outdoor_pvp::EP_ECHOES_BUFFS {
                super::aura_state::remove_aura(world, player_guid, alliance_spell);
                super::aura_state::remove_aura(world, player_guid, horde_spell);
            }
        }
    }
}

/// Takes the continent's newly-published objective state and re-buffs every player of this map who
/// stands in an affected zone. A snapshot equal to the one already held is ignored, so the registry
/// may re-send it freely (it does, on every entry, to seed maps created after the last capture).
///
/// upstream: `OutdoorPvP::BuffTeam`, which walks the whole zone roster — main zones and affected
/// ones alike — and posts each player's re-buff to that player's own map
pub(crate) fn set_outdoor_pvp_snapshot(
    world: &mut MapState,
    snapshot: outdoor_pvp::OutdoorPvpSnapshot,
) {
    if world.sim.outdoor_pvp_shared == snapshot {
        return;
    }
    world.sim.outdoor_pvp_shared = snapshot;
    let affected: Vec<(ObjectGuid, outdoor_pvp::AffectedZone)> = world
        .sim
        .map
        .iter()
        .filter_map(|entity| match entity {
            Entity::Player(player) => outdoor_pvp::script_of_affected_zone(player.position.zone)
                .map(|zone| (player.guid, zone)),
            _ => None,
        })
        .collect();
    for (player_guid, zone) in affected {
        grant_affected_zone_buff(world, player_guid, zone);
    }
}

/// Publishes this continent's objective state: mirrors it onto the map's own shared copy (so the
/// Gates of Ahn'Qiraj, which share Kalimdor with Silithus, read a value that is never stale) and
/// hands it to the registry to fan out to every other map. Called after any capture that can move a
/// tower count or the Silithus owner.
///
/// upstream: implicit — every map reads one `sOutdoorPvPMgr` singleton, so a capture is visible
/// everywhere the instant it lands
pub(crate) fn publish_outdoor_pvp(world: &mut MapState, snapshot: outdoor_pvp::OutdoorPvpSnapshot) {
    set_outdoor_pvp_snapshot(world, snapshot);
    world
        .sim
        .script_services
        .world
        .outdoor_pvp_changed(snapshot);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spells::SpellTemplate;
    use crate::world::harness::TestMap;

    /// The Silithus capture announcement is the `mangos_string` row, not a Rust literal.
    ///
    /// Two things ride on that. The obvious one is the locale: the whole row leaves the map, so the
    /// registry can serve each session its own language (pinned separately by
    /// `world::tests::a_defense_broadcast_speaks_each_session_its_own_language`). The one that
    /// bites today, at enUS, with no locale question involved, is drift — the literals this
    /// replaced read "The Alliance has collected 200 Silithyst and now controls Silithus!" where
    /// rows 1635/1636 say something else entirely, colour codes included. A literal cannot be
    /// compared against the table; an id cannot disagree with it.
    ///
    /// Mutation: swapping the two ids (Alliance announced as Horde) fails this and only this test.
    ///
    /// upstream: classic/src/game/OutdoorPvP/OutdoorPvPSI.cpp
    /// `sWorld.SendDefenseMessage(ZONE_ID_SILITHUS, LANG_OPVP_SI_CAPTURE_A)` (:100) / `_H` (:130)
    #[tokio::test]
    async fn the_silithus_capture_announcement_is_the_database_row() {
        // Arrange
        let mut map = TestMap::new();

        // Act: one capture per faction.
        silithus_announce_capture(map.map(), true);
        silithus_announce_capture(map.map(), false);

        // Assert: two zone-wide announcements, each carrying its faction's row verbatim.
        let announced: Vec<(u32, String)> = map
            .drain_world_commands()
            .into_iter()
            .filter_map(|command| match command {
                crate::world::WorldCommand::DefenseMessage { zone_id, message } => {
                    Some((zone_id, message.default_text().to_owned()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            announced,
            vec![
                (
                    outdoor_pvp::ZONE_ID_SILITHUS,
                    "|cffffff00The Alliance has collected 200 silithyst!|r".to_owned()
                ),
                (
                    outdoor_pvp::ZONE_ID_SILITHUS,
                    "|cffffff00The Horde has collected 200 silithyst!|r".to_owned()
                ),
            ]
        );
    }

    /// One Echoes of Lordaeron / Cenarion Favor tier as a castable aura, so the affected-zone tests
    /// can watch the buff land in the aura book. The real rows are stat/resistance auras; only the
    /// identity matters here.
    fn zone_buff(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [EFFECT_APPLY_AURA, 0, 0];
        spell.apply_aura = [crate::auras::AURA_DUMMY, 0, 0];
        spell
    }

    /// Whether `player` currently holds `spell`.
    fn holds(map: &mut TestMap, player: ObjectGuid, spell: u32) -> bool {
        map.map()
            .sim
            .aura
            .book
            .of(player)
            .iter()
            .any(|holder| holder.spell == spell)
    }

    /// Stratholme (zone 2017) is not an outdoor-PvP zone, but it is *affected by* one: upstream adds
    /// a player there to `OutdoorPvPEP`'s roster with `isMainZone = false`, which grants the Echoes
    /// of Lordaeron tier their team's tower count earns. Before this, the five affected zones
    /// appeared nowhere in the port, so walking into Stratholme silently stripped the buff.
    ///
    /// upstream: classic/src/game/OutdoorPvP/OutdoorPvPMgr.cpp
    /// `OutdoorPvPMgr::GetScriptOfAffectedZone` → `OutdoorPvPEP::HandlePlayerEnterZone(_, false)`
    #[tokio::test]
    async fn entering_stratholme_grants_the_echoes_of_lordaeron_tier() {
        // Arrange: the alliance holds two EP towers; an alliance player stands in Eastern
        // Plaguelands about to zone into Stratholme.
        let (one_tower, two_towers) = (
            outdoor_pvp::EP_ECHOES_BUFFS[0].0,
            outdoor_pvp::EP_ECHOES_BUFFS[1].0,
        );
        let mut map = TestMap::new().with_spells([zone_buff(one_tower), zone_buff(two_towers)]);
        set_outdoor_pvp_snapshot(
            map.map(),
            outdoor_pvp::OutdoorPvpSnapshot {
                ep_towers_alliance: 2,
                ep_towers_horde: 1,
                silithus_owner: outdoor_pvp::ZoneTeam::Neutral,
            },
        );
        let player = map.spawn_player(|player| {
            player.race = 1; // Human
            player.position.zone = outdoor_pvp::ZONE_ID_EASTERN_PLAGUELANDS;
        });

        // Act: zone into Stratholme.
        affected_zone_update(
            map.map(),
            player,
            outdoor_pvp::ZONE_ID_STRATHOLME,
            outdoor_pvp::ZONE_ID_EASTERN_PLAGUELANDS,
        );

        // Assert: the two-tower alliance tier, not the one-tower one.
        assert!(holds(&mut map, player, two_towers));
        assert!(!holds(&mut map, player, one_tower));

        // And leaving strips every tier again.
        affected_zone_update(
            map.map(),
            player,
            outdoor_pvp::ZONE_ID_EASTERN_PLAGUELANDS,
            outdoor_pvp::ZONE_ID_STRATHOLME,
        );
        assert!(!holds(&mut map, player, two_towers));
    }

    /// A tower changing hands re-buffs the affected zones too, not just Eastern Plaguelands itself:
    /// upstream's `BuffTeam` walks the whole roster and posts each player's re-buff to *that
    /// player's own map*, so a raid already inside Stratholme sees the tier change immediately.
    /// This is the case a value stamped onto the player at zone-out could not serve.
    ///
    /// upstream: classic/src/game/OutdoorPvP/OutdoorPvP.cpp `OutdoorPvP::BuffTeam`
    #[tokio::test]
    async fn a_tower_flip_rebuffs_players_already_inside_an_affected_zone() {
        // Arrange: an alliance player standing in Stratholme while their side holds one tower.
        let (one_tower, two_towers) = (
            outdoor_pvp::EP_ECHOES_BUFFS[0].0,
            outdoor_pvp::EP_ECHOES_BUFFS[1].0,
        );
        let mut map = TestMap::new().with_spells([zone_buff(one_tower), zone_buff(two_towers)]);
        let player = map.spawn_player(|player| {
            player.race = 1; // Human
            player.position.zone = outdoor_pvp::ZONE_ID_STRATHOLME;
        });
        set_outdoor_pvp_snapshot(
            map.map(),
            outdoor_pvp::OutdoorPvpSnapshot {
                ep_towers_alliance: 1,
                ..outdoor_pvp::OutdoorPvpSnapshot::default()
            },
        );
        assert!(holds(&mut map, player, one_tower));

        // Act: the alliance takes a second tower.
        set_outdoor_pvp_snapshot(
            map.map(),
            outdoor_pvp::OutdoorPvpSnapshot {
                ep_towers_alliance: 2,
                ..outdoor_pvp::OutdoorPvpSnapshot::default()
            },
        );

        // Assert: they are moved up a tier without leaving the instance.
        assert!(holds(&mut map, player, two_towers));
        assert!(!holds(&mut map, player, one_tower));
    }

    /// `Invisibility` — the spell the Invisibility Potion (item 9172) casts on its drinker:
    /// `effect1 = 6` (`SPELL_EFFECT_APPLY_AURA`) applying `SPELL_AURA_MOD_INVISIBILITY` (18).
    const SPELL_INVISIBILITY: u32 = 11392;
    /// `Shadowmeld Passive` — granted to every Night Elf at creation
    /// (`playercreateinfo_spell`), applying a bare `SPELL_AURA_MOD_STEALTH_LEVEL` (154).
    const SPELL_SHADOWMELD_PASSIVE: u32 = 21009;
    /// `Stealth` — the rogue ability, whose second effect applies `SPELL_AURA_MOD_STEALTH` (16).
    const SPELL_STEALTH: u32 = 1784;
    /// `SPELL_EFFECT_APPLY_AURA`. upstream: SpellEffectDefines.h.
    const EFFECT_APPLY_AURA: i32 = 6;
    /// `REALM_TYPE_PVP`. upstream: classic/src/game/World/World.h `RealmType`.
    const REALM_TYPE_PVP: u32 = 1;

    /// The Invisibility Potion's spell, as `vanilla.spell_template` row 11392 carries it
    /// (`effect1 = 6`, `effectapplyauraname1 = 18`, `effectbasepoints1 = 199`).
    fn invisibility_potion() -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL_INVISIBILITY;
        spell.effect = [EFFECT_APPLY_AURA, 0, 0];
        spell.apply_aura = [crate::auras::AURA_MOD_INVISIBILITY, 0, 0];
        spell.base_points = [199, 0, 0];
        spell
    }

    /// The Night Elf racial passive, as `vanilla.spell_template` row 21009 carries it (`effect1 =
    /// 6`, `effectapplyauraname1 = 154`, `effectbasepoints1 = 4`) — a stealth *level*, never a
    /// stealth state.
    fn shadowmeld_passive() -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL_SHADOWMELD_PASSIVE;
        spell.effect = [EFFECT_APPLY_AURA, 0, 0];
        spell.apply_aura = [super::super::spell_math::AURA_MOD_STEALTH_LEVEL, 0, 0];
        spell.base_points = [4, 0, 0];
        spell
    }

    /// The rogue's Stealth, as `vanilla.spell_template` row 1784 carries it — effect 2 is the
    /// `SPELL_AURA_MOD_STEALTH` (16) that puts the holder into the stealth state.
    fn stealth() -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL_STEALTH;
        spell.effect = [0, EFFECT_APPLY_AURA, 0];
        spell.apply_aura = [0, crate::auras::AURA_MOD_STEALTH, 0];
        spell.base_points = [0, 1, 0];
        spell
    }

    /// A live Northpass tower capture point, with `gameobject_template` entry 182096's own type-29
    /// data: 80 yd radius, world states 2426/2427/2428, a 20% neutral band, superiority 1..5 and
    /// 480..1200 s capture times.
    fn northpass_tower(object: &mut entities::GameObject) {
        object.entry = 182_096;
        object.go_type = entities::go_type::CAPTURE_POINT;
        object.data[0] = 80;
        object.data[2] = 2426;
        object.data[3] = 2427;
        object.data[12] = 20;
        object.data[13] = 2428;
        object.data[14] = 1;
        object.data[15] = 5;
        object.data[16] = 480;
        object.data[17] = 1200;
    }

    /// Runs one capture-point tick (past the 5 s cadence) and reports whether `tower` counted
    /// `player` as one of the users moving its slider.
    fn counted_by_capture_point(map: &mut TestMap, tower: ObjectGuid, player: ObjectGuid) -> bool {
        let due = Instant::now() + Duration::from_secs(6);
        map.map()
            .with_continent(|ovp, world| {
                let _ = ovp.tick(world, due);
                ovp.capture_users
                    .get(&tower)
                    .is_some_and(|users| users.contains(&player))
            })
            .expect("the harness map is a continent")
    }

    /// `CanUseCapturePoint` requires `!HasInvisibilityAura()`, so a player who quaffed an
    /// Invisibility Potion inside a tower's radius must not move its slider.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseCapturePoint`
    #[tokio::test]
    async fn an_invisible_player_may_not_use_a_capture_point() {
        // Arrange: a PvP-flagged, living player standing on a Northpass tower, invisible.
        let mut map = TestMap::new().with_spells([invisibility_potion()]);
        let tower = map.spawn_gameobject(northpass_tower);
        let player = map.spawn_player(|player| {
            player.unit_flags |= entities::UNIT_FLAG_PVP;
        });
        super::super::aura_state::add_aura(map.map(), player, SPELL_INVISIBILITY);
        assert!(
            !map.map().sim.aura.book.of(player).is_empty(),
            "the fixture must actually apply the invisibility aura, or this proves nothing"
        );

        // Act + assert: the tick must not count the invisible player.
        assert!(
            !counted_by_capture_point(&mut map, tower, player),
            "CanUseCapturePoint requires !HasInvisibilityAura()"
        );
    }

    /// PIN (green on arrival): a genuinely stealthed rogue — `SPELL_AURA_MOD_STEALTH` (16) — stays
    /// barred from the capture point, so narrowing the gate from stealth *strength* to the stealth
    /// state keeps `HasStealthAura()` itself. Mutation-checked: deleting the `is_stealthed` arm of
    /// the filter fails this test and only this test.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseCapturePoint` →
    /// classic/src/game/Entities/Unit.h `Unit::HasStealthAura`
    #[tokio::test]
    async fn a_stealthed_player_may_not_use_a_capture_point() {
        // Arrange: a PvP-flagged, living rogue in Stealth on a Northpass tower.
        let mut map = TestMap::new().with_spells([stealth()]);
        let tower = map.spawn_gameobject(northpass_tower);
        let player = map.spawn_player(|player| {
            player.unit_flags |= entities::UNIT_FLAG_PVP;
        });
        super::super::aura_state::add_aura(map.map(), player, SPELL_STEALTH);
        assert!(
            map.map().sim.aura.is_stealthed(player),
            "the fixture must actually stealth the player, or this proves nothing"
        );

        // Act + assert: the tick must not count the stealthed player.
        assert!(
            !counted_by_capture_point(&mut map, tower, player),
            "CanUseCapturePoint requires !HasStealthAura()"
        );
    }

    /// `CanUseCapturePoint` rejects a stealthed player through `HasStealthAura()`, which is
    /// `HasAuraType(SPELL_AURA_MOD_STEALTH)` — aura 16 only. A bare `SPELL_AURA_MOD_STEALTH_LEVEL`
    /// (154) aura does not stealth anyone: `Aura::HandleModStealthLevel` only feeds detection
    /// strength. Every Night Elf carries exactly such an aura permanently (Shadowmeld Passive), as
    /// does every rogue with Master of Deception and every druid with Feral Instinct, so keying the
    /// gate on stealth *strength* locks all of them out of every tower.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseCapturePoint` →
    /// classic/src/game/Entities/Unit.h `Unit::HasStealthAura`
    #[tokio::test]
    async fn a_night_elfs_shadowmeld_passive_does_not_bar_them_from_a_capture_point() {
        // Arrange: a PvP-flagged, living Night Elf on a Northpass tower, carrying only the racial
        // passive's stealth-LEVEL aura — no stealth state.
        let mut map = TestMap::new().with_spells([shadowmeld_passive()]);
        let tower = map.spawn_gameobject(northpass_tower);
        let player = map.spawn_player(|player| {
            player.race = 4; // Night Elf
            player.unit_flags |= entities::UNIT_FLAG_PVP;
        });
        super::super::aura_state::add_aura(map.map(), player, SPELL_SHADOWMELD_PASSIVE);
        assert!(
            !map.map().sim.aura.book.of(player).is_empty()
                && !map.map().sim.aura.is_stealthed(player),
            "the fixture must apply a stealth-LEVEL aura that is not a stealth state"
        );

        // Act + assert: a stealth-level aura is not `HasStealthAura()`.
        assert!(
            counted_by_capture_point(&mut map, tower, player),
            "HasStealthAura() is SPELL_AURA_MOD_STEALTH (16), not stealth strength"
        );
    }

    /// On a PvP realm `IsPvP()` is not required at all — `(IsPvP() || sWorld.IsPvPRealm())` — so an
    /// unflagged player still moves the slider there.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseCapturePoint`
    #[tokio::test]
    async fn a_pvp_realm_lets_an_unflagged_player_use_a_capture_point() {
        // Arrange: GameType 1 (PvP realm) and a living player with no PvP flag on the tower.
        let mut map = TestMap::new().with_config(|config| config.server.game_type = REALM_TYPE_PVP);
        let tower = map.spawn_gameobject(northpass_tower);
        let player = map.spawn_player(|_| {});
        assert!(
            !flagged(map.map(), player),
            "the fixture player must be unflagged, or this proves nothing"
        );

        // Act + assert: the PvP realm supplies the flag arm.
        assert!(
            counted_by_capture_point(&mut map, tower, player),
            "IsPvPRealm() is the alternative to IsPvP() in CanUseCapturePoint"
        );
    }

    /// `CanUseCapturePoint` requires `!HasMovementFlag(MOVEFLAG_FLYING)` — `0x0000_0800`, checked BY
    /// NUMBER against `Object.h:767`. Nothing server-side in 1.12 ever sets that bit, so the only
    /// way it reaches the server is a client that puts it in its own movement packet — which the
    /// reference's anticheat classifies as a fly hack (`flyHackFlags1`/`flyHackFlags2`,
    /// Anticheat/module/Movement/movement.cpp:136-137). This arm is what stops such a client from
    /// claiming a tower.
    ///
    /// It needed no new state: `MapState::movement_info` already stores the whole `MovementInfo`
    /// per client-driven unit, which is exactly where `Player::CanFly()` reads it from upstream.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseCapturePoint` ->
    /// classic/src/game/Entities/Player.h `Player::CanFly` (`:2068`)
    #[tokio::test]
    async fn a_player_claiming_the_flying_movement_flag_may_not_use_a_capture_point() {
        /// upstream: classic/src/game/Entities/Object.h `MOVEFLAG_FLYING` (`:767`).
        const MOVEFLAG_FLYING: u32 = 0x0000_0800;
        /// upstream: classic/src/game/Entities/Object.h `MOVEFLAG_CAN_FLY` (`:772`) — the DIFFERENT
        /// bit `.gm fly` sets, which `CanUseCapturePoint` does not read.
        const MOVEFLAG_CAN_FLY: u32 = 0x0080_0000;

        // A PvP-flagged, living player standing on a Northpass tower whose last movement packet
        // carried `raw_flags`. One fixture per case: the tick runs on a 5 s cadence, so a second
        // tick on the same map would read back the first tick's user set unchanged.
        let counted_with = |raw_flags: Option<u32>| {
            let mut map = TestMap::new();
            let tower = map.spawn_gameobject(northpass_tower);
            let player = map.spawn_player(|player| {
                player.unit_flags |= entities::UNIT_FLAG_PVP;
            });
            if let Some(raw_flags) = raw_flags {
                map.map().sim.movement_info.insert(
                    player,
                    wire::MovementInfo {
                        flags: raw_flags,
                        ..wire::MovementInfo::default()
                    },
                );
            }
            counted_by_capture_point(&mut map, tower, player)
        };

        // A player who has sent no movement packet at all is on the ground.
        assert!(
            counted_with(None),
            "the baseline player must be eligible, or this proves nothing"
        );
        // `MOVEFLAG_CAN_FLY` is not the bit under test: it must NOT bar the player.
        assert!(
            counted_with(Some(MOVEFLAG_CAN_FLY)),
            "CanUseCapturePoint reads MOVEFLAG_FLYING (0x800), not MOVEFLAG_CAN_FLY (0x800000)"
        );
        // The client claims it is flying: barred.
        assert!(
            !counted_with(Some(MOVEFLAG_FLYING)),
            "CanUseCapturePoint requires !HasMovementFlag(MOVEFLAG_FLYING)"
        );
    }

    /// Whether `player` carries `UNIT_FLAG_PVP` on the map.
    fn flagged(world: &MapState, player: ObjectGuid) -> bool {
        matches!(
            world.sim.map.get(player),
            Some(Entity::Player(player)) if player.unit_flags & entities::UNIT_FLAG_PVP != 0
        )
    }

    /// Captures Crownguard for `team` on a fresh objective state.
    fn crownguard_held_by(team: outdoor_pvp::ZoneTeam) -> OutdoorPvpState {
        let mut ovp = OutdoorPvpState::default();
        let ws = outdoor_pvp::ep_tower_world_state(outdoor_pvp::TOWER_ID_CROWNGUARD, team);
        ovp.eastern_plaguelands
            .capture(outdoor_pvp::TOWER_ID_CROWNGUARD, team, ws);
        ovp
    }

    /// A PvP-flagged player entity at full health, the baseline the eligibility test starts from.
    fn flagged_player() -> entities::Player {
        let mut player = entities::Player::test_dummy();
        player.health = 100;
        player.unit_flags |= entities::UNIT_FLAG_PVP;
        player
    }

    #[test]
    fn a_live_pvp_flagged_player_may_use_a_capture_point() {
        assert!(can_use_capture_point(&flagged_player(), false));
    }

    #[test]
    fn an_unflagged_player_may_not_use_a_capture_point() {
        let mut player = flagged_player();
        player.unit_flags &= !entities::UNIT_FLAG_PVP;
        assert!(
            !can_use_capture_point(&player, false),
            "CanUseCapturePoint requires IsPvP() on a PvE realm"
        );
    }

    #[test]
    fn a_corpse_may_not_use_a_capture_point() {
        let mut player = flagged_player();
        player.health = 0;
        assert!(
            !can_use_capture_point(&player, false),
            "CanUseCapturePoint requires IsAlive()"
        );
    }

    /// A PvP realm supplies the `IsPvP()` arm but not the `IsAlive()` one — the predicate is a
    /// conjunction with only that one alternative.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseCapturePoint`
    #[test]
    fn a_pvp_realm_does_not_revive_a_corpse_for_a_capture_point() {
        let mut player = flagged_player();
        player.health = 0;
        assert!(
            !can_use_capture_point(&player, true),
            "IsPvPRealm() replaces IsPvP(), not IsAlive()"
        );
    }

    #[test]
    fn a_released_ghost_may_not_use_a_capture_point() {
        // A released spirit is death-state DEAD upstream, so `IsAlive()` is false and
        // `CanUseCapturePoint` rejects it — but in this port a ghost keeps 1 health, so a
        // `health > 0` test would let a corpse-running ghost move the slider.
        let mut player = flagged_player();
        player.health = 1;
        player.player_flags |= entities::PLAYER_FLAGS_GHOST;
        assert!(
            !can_use_capture_point(&player, false),
            "a released ghost is death-state DEAD upstream and must not move the slider"
        );
    }

    #[test]
    fn ep_graveyard_is_locked_for_both_teams_while_crownguard_is_neutral() {
        // A fresh continent leaves every tower neutral, so neither team owns the graveyard link.
        let ovp = OutdoorPvpState::default();
        assert_eq!(
            ovp.ep_graveyard_restriction(true),
            Some(outdoor_pvp::EP_GRAVEYARD_SAFE_LOC)
        );
        assert_eq!(
            ovp.ep_graveyard_restriction(false),
            Some(outdoor_pvp::EP_GRAVEYARD_SAFE_LOC)
        );
    }

    #[test]
    fn holding_crownguard_frees_only_the_owning_team() {
        let alliance = crownguard_held_by(outdoor_pvp::ZoneTeam::Alliance);
        assert_eq!(alliance.ep_graveyard_restriction(true), None);
        assert_eq!(
            alliance.ep_graveyard_restriction(false),
            Some(outdoor_pvp::EP_GRAVEYARD_SAFE_LOC)
        );

        let horde = crownguard_held_by(outdoor_pvp::ZoneTeam::Horde);
        assert_eq!(horde.ep_graveyard_restriction(false), None);
        assert_eq!(
            horde.ep_graveyard_restriction(true),
            Some(outdoor_pvp::EP_GRAVEYARD_SAFE_LOC)
        );
    }

    /// An empty capture point keeps its slider and state: nobody standing in it only makes it
    /// inactive. A tower the alliance holds at 100% is still at 100% when the next player arrives,
    /// so an enemy has the whole bar to push back and the owner re-entering fires no progress event.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::TickCapturePoint`
    /// (:2306-2313 — `if (rangePlayers == 0) { if (m_UniqueUsers.empty())
    /// SetActiveObjectState(false); return; }`; `m_captureSlider` / `m_captureState` are members).
    #[tokio::test]
    async fn an_empty_capture_point_keeps_its_slider() {
        // Arrange: a 20-yd point the alliance holds outright, with nobody in it.
        let mut map = TestMap::new();
        let go_guid = ObjectGuid::from_high_counter(shared::HighGuid::GameObject, 77);
        let go_pos = Position {
            map: 0,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        let mut data = [0_u32; 24];
        data[0] = 20; // radius
        let held = outdoor_pvp::CapturePoint {
            slider: 100.0,
            state: outdoor_pvp::CaptureState::WinAlliance,
        };
        map.map()
            .with_continent(|state, world| {
                state.capture_points.insert(go_guid, held);

                // Act: a tick with the point empty.
                let _ = state.tick_one_capture_point(world, go_guid, go_pos, &data);

                // Assert
                assert_eq!(
                    state
                        .capture_points
                        .get(&go_guid)
                        .map(|point| (point.slider_value(), point.state)),
                    Some((100, outdoor_pvp::CaptureState::WinAlliance)),
                    "an empty point keeps its slider and capture state"
                );
            })
            .expect("a continent map");
    }

    /// A resident `.map` tile over ADT `32_32` whose every cell lies in Eastern Plaguelands (area
    /// 139, its own zone), so `GetZoneId` of an object standing on it answers that zone.
    fn eastern_plaguelands_ground(scratch: &str) -> ::terrain::HeightMap {
        let root = std::env::temp_dir().join(format!(
            "omangos-opvp-event-{scratch}-{}",
            std::process::id()
        ));
        let dir = root.join("maps").join("0");
        std::fs::create_dir_all(&dir).expect("creating the scratch map directory");
        let area = outdoor_pvp::ZONE_ID_EASTERN_PLAGUELANDS;
        let tile = ::terrain::HeightTile::from_grids(
            vec![0.0; 129 * 129],
            vec![0.0; 128 * 128],
            vec![area; 16 * 16],
            ::terrain::LiquidGrids {
                kinds: vec![0; 16 * 16],
                show: vec![0; 128 * 128 / 8],
                heights: vec![0.0; 129 * 129],
            },
        )
        .expect("the grids are the documented lengths");
        let mut bytes = Vec::new();
        tile.write(&mut bytes).expect("serialising the tile");
        std::fs::write(dir.join("32_32.map"), &bytes).expect("writing the tile");
        let mut height = ::terrain::HeightMap::new(root.join("maps"), 0);
        assert!(height.load(32, 32), "the tile is resident");
        height
    }

    /// A scripted event goes to the outdoor-PvP script of its source's zone whenever the map is not
    /// a battleground — not only when a capture point's own tick fires it. Eastern Plaguelands
    /// takes a Northpass progress event raised by the Northpass banner (a `SEND_EVENT`, a GO use, a
    /// GM `.event`) as the tower's capture; the port only ever consulted the battleground, so the
    /// tower stayed neutral.
    ///
    /// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `StartEvents_Event` (:3453-3474,
    /// `opvp = sOutdoorPvPMgr.GetScript(zoneId)` off the map's non-battleground arm) →
    /// classic/src/game/OutdoorPvP/OutdoorPvPEP.cpp `OutdoorPvPEP::HandleEvent` (:187-217)
    #[tokio::test]
    async fn an_outdoor_pvp_event_reaches_its_zones_script_from_any_event_source() {
        // Arrange: the Northpass banner standing in Eastern Plaguelands.
        let mut map = TestMap::new();
        map.map().sim.height = eastern_plaguelands_ground("northpass");
        let banner = map.spawn_gameobject(|object| {
            object.entry = outdoor_pvp::EP_TOWER_BANNERS[outdoor_pvp::TOWER_ID_NORTHPASS];
            object.go_type = entities::go_type::CAPTURE_POINT;
            object.position.x = -10.0;
            object.position.y = -10.0;
        });
        let player = map.spawn_player(|player| {
            player.race = 1;
            player.position.x = -11.0;
            player.position.y = -10.0;
        });
        let owner = |map: &mut TestMap| {
            map.map()
                .with_continent(|state, _| {
                    state
                        .eastern_plaguelands
                        .tower_owner(outdoor_pvp::TOWER_ID_NORTHPASS)
                })
                .expect("a continent map")
        };
        assert_eq!(owner(&mut map), outdoor_pvp::ZoneTeam::Neutral);

        // Act: the banner raises EVENT_NORTHPASS_PROGRESS_ALLIANCE (10699).
        map.map().start_events(10_699, banner, player);

        // Assert
        assert_eq!(
            owner(&mut map),
            outdoor_pvp::ZoneTeam::Alliance,
            "Eastern Plaguelands took the event as the alliance's capture of Northpass"
        );
    }
}
