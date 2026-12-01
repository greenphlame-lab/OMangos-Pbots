//! Outdoor PvP: persistent open-world zone-control objectives.
//!
//! upstream: classic/src/game/OutdoorPvP/*. Each objective zone lives entirely on one continent, so
//! its state is owned by that map task (not the cross-map world registry). This module holds the
//! pure per-zone state + the shared constants; the side effects (buffs, world-state packets, quest
//! credit) live on the map task, which has the players and the cast pipeline.
//!
//! Implemented: **Silithus** (`OutdoorPvPSI`) — gather silithyst, carry it to your faction's base,
//! and at 200 deliveries your faction controls the zone and gains the Cenarion Favor buff. **Eastern
//! Plaguelands** (`OutdoorPvPEP`) — the four-tower control + Echoes of Lordaeron buff, driven by the
//! [`CapturePoint`] slider engine ported from `GameObject::TickCapturePoint`.

/// The team controlling an outdoor-pvp objective. upstream: `Team` (`ALLIANCE`/`HORDE`/`TEAM_NONE`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ZoneTeam {
    /// Uncontrolled. upstream: `TEAM_NONE`.
    #[default]
    Neutral,
    /// Alliance-controlled.
    Alliance,
    /// Horde-controlled.
    Horde,
}

impl ZoneTeam {
    /// The controlling team for an alliance/horde player flag.
    #[must_use]
    pub fn of(alliance: bool) -> Self {
        if alliance {
            Self::Alliance
        } else {
            Self::Horde
        }
    }

    /// Whether an alliance/horde player belongs to this controlling team.
    #[must_use]
    pub fn owns(self, alliance: bool) -> bool {
        self == Self::of(alliance)
    }
}

/// Which objective script a zone that is *affected by* — but is not — an outdoor-PvP zone belongs
/// to. An affected zone grants its script's team buff but shows none of its world states.
/// upstream: the return of `OutdoorPvPMgr::GetScriptOfAffectedZone`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AffectedZone {
    /// The Ahn'Qiraj instances and the Gates, affected by Silithus. upstream: `OPVP_ID_SI`.
    Silithus,
    /// Stratholme and Scholomance, affected by the Eastern Plaguelands towers. upstream: `OPVP_ID_EP`.
    EasternPlaguelands,
}

/// The objective script `zone` is *affected by*, if any. Entering one of these adds the player to
/// the script's roster with `isMainZone = false`: they receive (and keep) the controlling team's
/// zone buff, but the objective's world states are never sent to them and never removed from them.
///
/// Four of the five sit on instance maps (Stratholme 329, Scholomance 289, the Temple 531, the
/// Ruins 509) while the objective itself lives on a continent; the Gates (3478) is the one that
/// shares Kalimdor with Silithus. See [`OutdoorPvpSnapshot`] for how the count reaches them.
///
/// upstream: classic/src/game/OutdoorPvP/OutdoorPvPMgr.cpp
/// [`OutdoorPvPMgr::GetScriptOfAffectedZone`]
#[must_use]
pub fn script_of_affected_zone(zone: u32) -> Option<AffectedZone> {
    match zone {
        ZONE_ID_TEMPLE_OF_AQ | ZONE_ID_RUINS_OF_AQ | ZONE_ID_GATES_OF_AQ => {
            Some(AffectedZone::Silithus)
        }
        ZONE_ID_STRATHOLME | ZONE_ID_SCHOLOMANCE => Some(AffectedZone::EasternPlaguelands),
        _ => None,
    }
}

/// The cross-map-visible half of the outdoor-PvP objective state: who owns Silithus and how many
/// Eastern Plaguelands towers each team holds. Everything else (the resource counters, the per-tower
/// world states) is main-zone-only and stays on the continent that owns it.
///
/// **Why this exists.** Upstream keeps the whole objective state in one process-wide
/// `sOutdoorPvPMgr` singleton and reaches into other maps to buff their players
/// (`OutdoorPvP::BuffTeam` posts each player's re-buff to `player->GetMap()->GetMessager()`). Under
/// ADR 0008 the objective state instead belongs to the continent's map task, and four of the five
/// affected zones are on *other* map tasks — so the count has to travel.
///
/// It travels as a snapshot rather than as a value stamped on the player at zone-out: a stamped
/// value is wrong twice over — a player who logs in *inside* Stratholme never had a continent zone
/// change to stamp, and a tower that flips while they are inside would never reach them, where
/// upstream re-buffs them immediately. The snapshot is small, changes only on a capture, and rides
/// the registry fan-out that `SetEventActive` already uses, so it needs no new architecture.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct OutdoorPvpSnapshot {
    /// Eastern Plaguelands towers held by the alliance. upstream: `OutdoorPvPEP::m_towersAlliance`.
    pub ep_towers_alliance: u8,
    /// Eastern Plaguelands towers held by the horde. upstream: `OutdoorPvPEP::m_towersHorde`.
    pub ep_towers_horde: u8,
    /// The team controlling Silithus. upstream: `OutdoorPvPSI::m_zoneOwner`.
    pub silithus_owner: ZoneTeam,
}

impl OutdoorPvpSnapshot {
    /// The zone buff a player of the given team should hold in an affected zone of `zone`'s script,
    /// or `None` when their team controls nothing there.
    /// upstream: the `HandlePlayerEnterZone` bodies of `OutdoorPvPEP` / `OutdoorPvPSI`.
    #[must_use]
    pub fn affected_zone_buff(&self, zone: AffectedZone, alliance: bool) -> Option<u32> {
        match zone {
            AffectedZone::Silithus => self
                .silithus_owner
                .owns(alliance)
                .then_some(SPELL_CENARION_FAVOR),
            AffectedZone::EasternPlaguelands => echoes_buff(
                if alliance {
                    self.ep_towers_alliance
                } else {
                    self.ep_towers_horde
                },
                alliance,
            ),
        }
    }
}

// --- Silithus (OutdoorPvPSI) constants. upstream: OutdoorPvPSI.h / WorldStateDefines.h. ---

/// `ZONE_ID_SILITHUS`.
pub const ZONE_ID_SILITHUS: u32 = 1377;
/// `ZONE_ID_TEMPLE_OF_AQ` — the Temple of Ahn'Qiraj raid (map 531), affected by Silithus.
pub const ZONE_ID_TEMPLE_OF_AQ: u32 = 3428;
/// `ZONE_ID_RUINS_OF_AQ` — the Ruins of Ahn'Qiraj (map 509), affected by Silithus.
pub const ZONE_ID_RUINS_OF_AQ: u32 = 3429;
/// `ZONE_ID_GATES_OF_AQ` — the Gates of Ahn'Qiraj, an outdoor Kalimdor zone affected by Silithus.
pub const ZONE_ID_GATES_OF_AQ: u32 = 3478;

/// `GO_SILITHYST_MOUND` — dropped by a carrier. upstream.
pub const GO_SILITHYST_MOUND: u32 = 181_597;
/// `GO_SILITHYST_GEYSER` — spawned on the map.
pub const GO_SILITHYST_GEYSER: u32 = 181_598;

/// `SPELL_SILITHYST` — the carry buff (also the flag).
pub const SPELL_SILITHYST: u32 = 29_519;
/// `SPELL_TRACES_OF_SILITHYST` — the per-delivery reward buff.
pub const SPELL_TRACES_OF_SILITHYST: u32 = 29_534;
/// `SPELL_CENARION_FAVOR` — the zone buff for the controlling team.
pub const SPELL_CENARION_FAVOR: u32 = 30_754;
/// `SPELL_SILITHYST_FLAG_DROP` — drops the carried flag.
pub const SPELL_SILITHYST_FLAG_DROP: u32 = 29_533;

/// `AREATRIGGER_SILITHUS_ALLIANCE` — the alliance delivery point.
pub const AREATRIGGER_SILITHUS_ALLIANCE: u32 = 4162;
/// `AREATRIGGER_SILITHUS_HORDE` — the horde delivery point.
pub const AREATRIGGER_SILITHUS_HORDE: u32 = 4168;

/// `QUEST_SCOURING_DESERT_ALLIANCE`.
pub const QUEST_SCOURING_DESERT_ALLIANCE: u32 = 9419;
/// `QUEST_SCOURING_DESERT_HORDE`.
pub const QUEST_SCOURING_DESERT_HORDE: u32 = 9422;
/// `NPC_SILITHUS_DUST_QUEST_ALLIANCE` — the kill-credit dummy for the alliance quest.
pub const NPC_SILITHUS_DUST_QUEST_ALLIANCE: u32 = 17_090;
/// `NPC_SILITHUS_DUST_QUEST_HORDE` — the kill-credit dummy for the horde quest.
pub const NPC_SILITHUS_DUST_QUEST_HORDE: u32 = 18_199;

/// `FACTION_CENARION_CIRCLE`.
pub const FACTION_CENARION_CIRCLE: u32 = 609;
/// `REPUTATION_REWARD_SILITHYST` — reputation per delivery.
pub const REPUTATION_REWARD_SILITHYST: i32 = 20;
/// `HONOR_REWARD_SILITHYST` — honor contribution points per delivery.
pub const HONOR_REWARD_SILITHYST: f32 = 199.0;
/// `MAX_SILITHYST` — deliveries needed to capture the zone.
pub const MAX_SILITHYST: u8 = 200;

/// `WORLD_STATE_SI_GATHERED_A` — the alliance delivery counter UI.
pub const WORLD_STATE_SI_GATHERED_A: u32 = 2313;
/// `WORLD_STATE_SI_GATHERED_H` — the horde delivery counter UI.
pub const WORLD_STATE_SI_GATHERED_H: u32 = 2314;
/// `WORLD_STATE_SI_SILITHYST_MAX` — the goal shown in the UI.
pub const WORLD_STATE_SI_SILITHYST_MAX: u32 = 2317;

/// The outcome of delivering one silithyst.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SilithusDelivery {
    /// The delivering team's new running count (`0` right after a capture reset).
    pub count: u8,
    /// `true` when this delivery reached `MAX_SILITHYST` and captured the zone.
    pub captured: bool,
}

/// The live Silithus objective state: per-team delivery counts + the controlling team. upstream:
/// `OutdoorPvPSI`'s `m_resourcesAlliance`/`m_resourcesHorde`/`m_zoneOwner`.
#[derive(Clone, Copy, Default)]
pub struct SilithusState {
    resources_alliance: u8,
    resources_horde: u8,
    owner: ZoneTeam,
}

impl SilithusState {
    /// The team that currently controls the zone.
    #[must_use]
    pub fn owner(&self) -> ZoneTeam {
        self.owner
    }

    /// The running delivery count for a team.
    #[must_use]
    pub fn resources(&self, alliance: bool) -> u8 {
        if alliance {
            self.resources_alliance
        } else {
            self.resources_horde
        }
    }

    /// Records one delivery for the given team. On the 200th the team captures the zone and both
    /// counters reset (we have no weekly restart, so a capture immediately reopens the contest).
    /// upstream: `OutdoorPvPSI::HandleAreaTrigger`'s counter / `MAX_SILITHYST` branch.
    pub fn deliver(&mut self, alliance: bool) -> SilithusDelivery {
        let count = if alliance {
            self.resources_alliance = self.resources_alliance.saturating_add(1);
            self.resources_alliance
        } else {
            self.resources_horde = self.resources_horde.saturating_add(1);
            self.resources_horde
        };
        if count >= MAX_SILITHYST {
            self.owner = ZoneTeam::of(alliance);
            self.resources_alliance = 0;
            self.resources_horde = 0;
            SilithusDelivery {
                count: 0,
                captured: true,
            }
        } else {
            SilithusDelivery {
                count,
                captured: false,
            }
        }
    }
}

// --- Eastern Plaguelands (OutdoorPvPEP) constants. upstream: OutdoorPvPEP.h / WorldStateDefines.h.
//
// The EP towers are captured through `GAMEOBJECT_TYPE_CAPTURE_POINT` objects (the client-driven
// slider), which fire capture events the tower state machine below processes. The capture-point
// slider engine that fires those events is a separate piece; this is the faithful tower core.

/// `ZONE_ID_EASTERN_PLAGUELANDS`.
pub const ZONE_ID_EASTERN_PLAGUELANDS: u32 = 139;
/// `ZONE_ID_STRATHOLME` — the Stratholme instance (map 329), affected by the EP towers.
pub const ZONE_ID_STRATHOLME: u32 = 2017;
/// `ZONE_ID_SCHOLOMANCE` — the Scholomance instance (map 289), affected by the EP towers.
pub const ZONE_ID_SCHOLOMANCE: u32 = 2057;
/// The four EP towers. upstream: `MAX_EP_TOWERS`.
pub const MAX_EP_TOWERS: usize = 4;
/// `TOWER_ID_NORTHPASS` — its owner gets a Lordaeron shrine; also gates the Eastwall soldier summon.
pub const TOWER_ID_NORTHPASS: usize = 0;
/// `TOWER_ID_CROWNGUARD` — its owner controls the Eastern Plaguelands graveyard link.
pub const TOWER_ID_CROWNGUARD: usize = 1;
/// `TOWER_ID_EASTWALL` — its capture summons/dismisses the Lordaeron soldiers.
pub const TOWER_ID_EASTWALL: usize = 2;

/// The Eastern Plaguelands graveyard's `world_safe_locs` id, usable only by the team holding
/// Crownguard. upstream: `GRAVEYARD_ID_EASTERN_PLAGUE`.
pub const EP_GRAVEYARD_SAFE_LOC: u32 = 927;
/// `TOWER_ID_PLAGUEWOOD` — its capture summons/dismisses the spectral flight master.
pub const TOWER_ID_PLAGUEWOOD: usize = 3;

/// `NPC_SPECTRAL_FLIGHT_MASTER` — the Plaguewood bonus flight master.
pub const NPC_SPECTRAL_FLIGHT_MASTER: u32 = 17_209;
/// The Eastwall bonus soldier npc entries (commander/soldier/veteran/fighter). upstream:
/// `NPC_LORDAERON_{COMMANDER,SOLDIER,VETERAN,FIGHTER}`.
pub const EP_SOLDIER_NPCS: [u32; 4] = [17_635, 17_647, 17_995, 17_996];

/// The flight master's `(alliance, horde)` faction template under each owner. upstream:
/// `FACTION_FLIGHT_MASTER_ALLIANCE`/`_HORDE`.
pub const FLIGHT_MASTER_FACTION: (u32, u32) = (774, 775);
/// The flight master's `(alliance, horde)` spirit-particle spell. upstream:
/// `SPELL_SPIRIT_PARTICLES_BLUE`/`_RED`.
pub const FLIGHT_MASTER_PARTICLES: (u32, u32) = (17_327, 31_309);

/// The kill-credit doodad npc for each tower's capture quest, indexed by tower (Northpass,
/// Crownguard, Eastwall, Plaguewood). upstream: `NPC_*_TOWER_QUEST_DOODAD`.
pub const EP_TOWER_QUEST_DOODADS: [u32; MAX_EP_TOWERS] = [17_696, 17_689, 17_690, 17_698];

/// `HONOR_REWARD_PLAGUELANDS` — honor contribution points per tower capture. upstream.
pub const HONOR_REWARD_PLAGUELANDS: f32 = 189.0;

/// `WORLD_STATE_EP_TOWER_COUNT_ALLIANCE` — the alliance tower-count UI.
pub const WORLD_STATE_EP_TOWER_COUNT_ALLIANCE: u32 = 2327;
/// `WORLD_STATE_EP_TOWER_COUNT_HORDE` — the horde tower-count UI.
pub const WORLD_STATE_EP_TOWER_COUNT_HORDE: u32 = 2328;

/// The capture-point banner GO entries, indexed by tower (Northpass, Crownguard, Eastwall,
/// Plaguewood). upstream: `plaguelandsBanners`.
pub const EP_TOWER_BANNERS: [u32; MAX_EP_TOWERS] = [181_899, 182_096, 182_097, 182_098];

/// The decorative tower-flag GO around each tower (also the capture-point flag). upstream:
/// `GO_TOWER_FLAG` / `GO_TOWER_BANNER`.
pub const GO_TOWER_FLAG: u32 = 182_106;

/// `GAMEOBJECT_ARTKIT` field index (vanilla `OBJECT_END` 6 + 17). upstream: UpdateFields.h.
pub const GAMEOBJECT_ARTKIT_FIELD: u16 = 23;

/// The `(artkit, anim)` a captured banner shows for the controlling team. upstream:
/// `CapturePointArtKits` / `CapturePointAnimations` (alliance 2/1, horde 1/0, neutral 21/2).
#[must_use]
pub fn banner_visual(team: ZoneTeam) -> (u32, u32) {
    match team {
        ZoneTeam::Alliance => (2, 1),
        ZoneTeam::Horde => (1, 0),
        ZoneTeam::Neutral => (21, 2),
    }
}

/// Per-tower `(alliance, horde, neutral)` state world-state ids. upstream:
/// `plaguelandsTowerEvents[*].worldState`.
pub const EP_TOWER_WORLD_STATES: [(u32, u32, u32); MAX_EP_TOWERS] = [
    (2372, 2373, 2352), // Northpass
    (2378, 2379, 2355), // Crownguard
    (2354, 2356, 2361), // Eastwall
    (2370, 2371, 2353), // Plaguewood
];

/// The zone-defense announcement `broadcast_text` id when `team` captures `tower` (`None` for a
/// neutral loss, which carries no message). upstream: the `defenseMessage` column of
/// `plaguelandsTowerEvents[tower][j]` (`BROADCAST_TEXT_OPVP_EP_CAPTURE_*`).
#[must_use]
pub fn ep_defense_message(tower: usize, team: ZoneTeam) -> Option<u32> {
    let (alliance, horde) = match tower {
        TOWER_ID_NORTHPASS => (13630, 13635),
        TOWER_ID_CROWNGUARD => (13632, 13633),
        TOWER_ID_EASTWALL => (13631, 13636),
        TOWER_ID_PLAGUEWOOD => (13629, 13634),
        _ => return None,
    };
    match team {
        ZoneTeam::Alliance => Some(alliance),
        ZoneTeam::Horde => Some(horde),
        ZoneTeam::Neutral => None,
    }
}

/// Maps a fired capture event id to the EP tower it controls and the new owner. Only the progress
/// (cross-into-control) and neutral (returned-to-contested) events drive the towers; the win /
/// contested slider events are not in the table. upstream: `plaguelandsTowerEvents`.
#[must_use]
pub fn ep_tower_event(event_id: u32) -> Option<(usize, ZoneTeam)> {
    let mapping = match event_id {
        10699 => (0, ZoneTeam::Alliance),
        10698 => (0, ZoneTeam::Horde),
        11150 | 11151 => (0, ZoneTeam::Neutral),
        10705 => (1, ZoneTeam::Alliance),
        10704 => (1, ZoneTeam::Horde),
        11154 | 11155 => (1, ZoneTeam::Neutral),
        10691 => (2, ZoneTeam::Alliance),
        10692 => (2, ZoneTeam::Horde),
        11148 | 11149 => (2, ZoneTeam::Neutral),
        10701 => (3, ZoneTeam::Alliance),
        10700 => (3, ZoneTeam::Horde),
        11152 | 11153 => (3, ZoneTeam::Neutral),
        _ => return None,
    };
    Some(mapping)
}

/// The state world-state id a tower shows under `team`'s control. upstream: the `worldState` column
/// of `plaguelandsTowerEvents`.
#[must_use]
pub fn ep_tower_world_state(tower: usize, team: ZoneTeam) -> u32 {
    EP_TOWER_WORLD_STATES
        .get(tower)
        .map_or(0, |&(alliance, horde, neutral)| match team {
            ZoneTeam::Alliance => alliance,
            ZoneTeam::Horde => horde,
            ZoneTeam::Neutral => neutral,
        })
}

/// The "Echoes of Lordaeron" zone buff `(alliance, horde)` spell for holding `n` towers, indexed by
/// `n - 1`. The buff strengthens with each tower. upstream: `plaguelandsTowerBuffs`.
pub const EP_ECHOES_BUFFS: [(u32, u32); MAX_EP_TOWERS] = [
    (11_413, 30_880), // 1 tower
    (11_414, 30_683), // 2 towers
    (11_415, 30_682), // 3 towers
    (1386, 29_520),   // 4 towers
];

/// The Echoes of Lordaeron buff a team holding `towers` towers should have (`None` for zero).
/// upstream: `plaguelandsTowerBuffs[count - 1].spellId{Alliance,Horde}`.
#[must_use]
pub fn echoes_buff(towers: u8, alliance: bool) -> Option<u32> {
    if towers == 0 {
        return None;
    }
    EP_ECHOES_BUFFS
        .get(usize::from(towers) - 1)
        .map(|&(a, h)| if alliance { a } else { h })
}

/// The side effects of capturing/losing one EP tower, for the map task to carry out (re-buff the
/// teams, push the tower-count + tower-state world states). upstream: `ProcessCaptureEvent`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EpCapture {
    /// The team that now holds the tower (`Neutral` = lost).
    pub team: ZoneTeam,
    /// The Echoes buff to strip from each team before re-buffing (their pre-capture holding).
    pub remove_alliance: Option<u32>,
    /// The Echoes buff to strip from the horde.
    pub remove_horde: Option<u32>,
    /// The Echoes buff to apply to each team after the count changed (their new holding).
    pub apply_alliance: Option<u32>,
    /// The Echoes buff to apply to the horde.
    pub apply_horde: Option<u32>,
    /// The new alliance / horde tower counts (for the count world states).
    pub towers_alliance: u8,
    /// The new horde tower count.
    pub towers_horde: u8,
    /// The tower's previous state world state (to remove) and new one (to add).
    pub old_world_state: u32,
    /// The tower's new state world state.
    pub new_world_state: u32,
}

/// The live Eastern Plaguelands tower state: who holds each tower + the per-team totals. upstream:
/// `OutdoorPvPEP`'s `m_towerOwner` / `m_towersAlliance` / `m_towersHorde` / `m_towerWorldState`.
#[derive(Clone, Copy)]
pub struct EpState {
    tower_owner: [ZoneTeam; MAX_EP_TOWERS],
    tower_world_state: [u32; MAX_EP_TOWERS],
    towers_alliance: u8,
    towers_horde: u8,
}

impl Default for EpState {
    fn default() -> Self {
        // Each tower starts neutral, showing its neutral world state. upstream: the constructor +
        // `InitBanner` seeding `m_towerWorldState` from the neutral entry.
        let mut tower_world_state = [0; MAX_EP_TOWERS];
        for (slot, states) in tower_world_state.iter_mut().zip(EP_TOWER_WORLD_STATES) {
            *slot = states.2;
        }
        Self {
            tower_owner: [ZoneTeam::Neutral; MAX_EP_TOWERS],
            tower_world_state,
            towers_alliance: 0,
            towers_horde: 0,
        }
    }
}

impl EpState {
    /// The team holding a tower.
    #[must_use]
    pub fn tower_owner(&self, tower: usize) -> ZoneTeam {
        self.tower_owner.get(tower).copied().unwrap_or_default()
    }

    /// The number of towers a team holds.
    #[must_use]
    pub fn towers(&self, alliance: bool) -> u8 {
        if alliance {
            self.towers_alliance
        } else {
            self.towers_horde
        }
    }

    /// The current per-tower state world-state ids (for an entering player's UI).
    #[must_use]
    pub fn tower_world_states(&self) -> [u32; MAX_EP_TOWERS] {
        self.tower_world_state
    }

    /// Processes a capture event: `tower` changes hands to `team` (`Neutral` = the prior owner lost
    /// it). Updates the holdings and returns the buff/world-state changes to apply. upstream:
    /// `OutdoorPvPEP::ProcessCaptureEvent`.
    pub fn capture(&mut self, tower: usize, team: ZoneTeam, new_world_state: u32) -> EpCapture {
        // Strip the current Echoes buffs first so they do not stack while the count changes.
        let remove_alliance = echoes_buff(self.towers_alliance, true);
        let remove_horde = echoes_buff(self.towers_horde, false);
        match team {
            ZoneTeam::Alliance => self.towers_alliance = self.towers_alliance.saturating_add(1),
            ZoneTeam::Horde => self.towers_horde = self.towers_horde.saturating_add(1),
            ZoneTeam::Neutral => {
                if self.tower_owner(tower) == ZoneTeam::Alliance {
                    self.towers_alliance = self.towers_alliance.saturating_sub(1);
                } else {
                    self.towers_horde = self.towers_horde.saturating_sub(1);
                }
            }
        }
        if let Some(slot) = self.tower_owner.get_mut(tower) {
            *slot = team;
        }
        let old_world_state = self.tower_world_state.get(tower).copied().unwrap_or(0);
        if let Some(slot) = self.tower_world_state.get_mut(tower) {
            *slot = new_world_state;
        }
        EpCapture {
            team,
            remove_alliance,
            remove_horde,
            apply_alliance: echoes_buff(self.towers_alliance, true),
            apply_horde: echoes_buff(self.towers_horde, false),
            towers_alliance: self.towers_alliance,
            towers_horde: self.towers_horde,
            old_world_state,
            new_world_state,
        }
    }
}

// --- Capture-point slider engine (GAMEOBJECT_TYPE_CAPTURE_POINT). upstream: GameObject.cpp. ---

/// A world-state toggle value. upstream: `SharedDefines.h` `WORLD_STATE_ADD`/`WORLD_STATE_REMOVE`.
pub const WORLD_STATE_ADD: u32 = 1;
/// Hide a world state. upstream: `WORLD_STATE_REMOVE`.
pub const WORLD_STATE_REMOVE: u32 = 0;

/// The slider value at full alliance control. upstream: `CAPTURE_SLIDER_ALLIANCE`.
const CAPTURE_SLIDER_ALLIANCE: f32 = 100.0;
/// The slider value at full horde control. upstream: `CAPTURE_SLIDER_HORDE`.
const CAPTURE_SLIDER_HORDE: f32 = 0.0;
/// The neutral midpoint. upstream: `CAPTURE_SLIDER_MIDDLE`.
const CAPTURE_SLIDER_MIDDLE: f32 = 50.0;

/// A capture point's progress state. upstream: `CaptureState`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CaptureState {
    /// Contested midpoint / no owner. upstream: `CAPTURE_STATE_NEUTRAL`.
    #[default]
    Neutral,
    /// Sliding toward / held by the alliance. upstream: `CAPTURE_STATE_PROGRESS_ALLIANCE`.
    ProgressAlliance,
    /// Sliding toward / held by the horde.
    ProgressHorde,
    /// The alliance is pulling a horde-held point back. upstream: `CAPTURE_STATE_CONTEST_ALLIANCE`.
    ContestAlliance,
    /// The horde is pulling an alliance-held point back.
    ContestHorde,
    /// Fully alliance. upstream: `CAPTURE_STATE_WIN_ALLIANCE`.
    WinAlliance,
    /// Fully horde.
    WinHorde,
}

/// The `GAMEOBJECT_TYPE_CAPTURE_POINT` template fields the slider needs, read from the GO `data[]`
/// array. upstream: `GameObjectInfo::capturePoint`.
#[derive(Clone, Copy)]
pub struct CapturePointInfo {
    /// Capture radius (`data[0]`).
    pub radius: f32,
    /// The "bar visible" toggle world state (`data[2]`).
    pub world_state1: u32,
    /// The slider-value world state (`data[3]`).
    pub world_state2: u32,
    /// The neutral-band-width world state (`data[13]`).
    pub world_state3: u32,
    /// Win event ids (alliance `data[4]`, horde `data[5]`).
    pub win_event: (u32, u32),
    /// Contested event ids (alliance `data[6]`, horde `data[7]`).
    pub contested_event: (u32, u32),
    /// Progress event ids (alliance `data[8]`, horde `data[9]`).
    pub progress_event: (u32, u32),
    /// Neutral event ids (alliance `data[10]`, horde `data[11]`).
    pub neutral_event: (u32, u32),
    /// The neutral band as a percentage of the slider (`data[12]`).
    pub neutral_percent: u32,
    /// Superiority needed to move the slider at all / at full speed (`data[14]`, `data[15]`).
    pub superiority: (u32, u32),
    /// Seconds to capture at min / max superiority (`data[16]`, `data[17]`).
    pub time: (u32, u32),
}

impl CapturePointInfo {
    /// Reads the type-29 capture-point fields from a game object's `data[]` array. upstream: the
    /// `capturePoint` struct's field-to-`data` index mapping.
    #[must_use]
    pub fn from_go_data(data: &[u32; 24]) -> Self {
        let at = |i: usize| data.get(i).copied().unwrap_or(0);
        Self {
            #[expect(
                clippy::cast_precision_loss,
                reason = "radius is a small GO data value"
            )]
            radius: at(0) as f32,
            world_state1: at(2),
            world_state2: at(3),
            world_state3: at(13),
            win_event: (at(4), at(5)),
            contested_event: (at(6), at(7)),
            progress_event: (at(8), at(9)),
            neutral_event: (at(10), at(11)),
            neutral_percent: at(12),
            superiority: (at(14), at(15)),
            time: (at(16), at(17)),
        }
    }
}

/// One capture-point tick's observable effects, for the map task to carry out. upstream: the
/// `SendUpdateWorldState` / `StartEvents_Event` calls at the tail of `TickCapturePoint`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CaptureTick {
    /// The new integer slider value to broadcast on `world_state2`, if it moved a whole percent.
    pub slider: Option<u32>,
    /// The capture event id that fired this tick (`0` = none) — dispatched to the zone script.
    pub event: u32,
    /// Whether this tick was a neutral→progress first capture (`HandleObjectiveComplete`).
    pub objective_complete: bool,
}

/// The live slider state of one capture point. upstream: `GameObject`'s `m_captureSlider` /
/// `m_captureState`.
#[derive(Clone, Copy)]
pub struct CapturePoint {
    /// The 0 (full horde) .. 100 (full alliance) slider.
    pub slider: f32,
    /// The current capture state.
    pub state: CaptureState,
}

impl Default for CapturePoint {
    fn default() -> Self {
        Self {
            slider: CAPTURE_SLIDER_MIDDLE,
            state: CaptureState::Neutral,
        }
    }
}

impl CapturePoint {
    /// The integer slider value (`0..=100`) for the `world_state2` UI bar.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the slider is bounded 0..=100"
    )]
    pub fn slider_value(&self) -> u32 {
        self.slider as u32
    }

    /// Advances the slider for one ~5-second tick from the alliance/horde player counts in radius,
    /// returning the slider movement and any capture event that fired. upstream:
    /// `GameObject::TickCapturePoint` (the slider math + the event cascade; the player search and
    /// the enter/leave packets are the caller's job).
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_possible_wrap,
        reason = "the slider is bounded 0..=100 and the player counts are small"
    )]
    pub fn tick(&mut self, alliance: i32, horde: i32, info: &CapturePointInfo) -> CaptureTick {
        let raw = alliance - horde;
        if raw == 0 {
            return CaptureTick::default();
        }
        let (min_sup, max_sup) = (info.superiority.0 as i32, info.superiority.1 as i32);
        let range = raw.clamp(-max_sup, max_sup);

        // Time to capture interpolates linearly between maxTime (min superiority) and minTime (max
        // superiority); the slider then moves 500% / that-time per 5s tick.
        let (min_time, max_time) = (info.time.0 as f32, info.time.1 as f32);
        let mut delta = min_time;
        let delta_superiority = max_sup - min_sup;
        if delta_superiority != 0 {
            delta +=
                (max_sup - range.abs()) as f32 / delta_superiority as f32 * (max_time - min_time);
        }
        delta = 500.0 / delta;

        let old_value = self.slider as i32;
        if range > 0 {
            self.slider = (self.slider + delta).min(CAPTURE_SLIDER_ALLIANCE);
        } else {
            self.slider = (self.slider - delta).max(CAPTURE_SLIDER_HORDE);
        }
        // No whole-percent change → nothing to broadcast or fire.
        if self.slider as i32 == old_value {
            return CaptureTick::default();
        }
        let progress_alliance = range > 0;
        let mut tick = CaptureTick {
            slider: Some(self.slider as u32),
            event: 0,
            objective_complete: false,
        };
        let slider_i = self.slider as i32;
        let neutral = info.neutral_percent as f32 * 0.5;
        let (above_neutral, below_neutral) = (
            self.slider > CAPTURE_SLIDER_MIDDLE + neutral,
            self.slider < CAPTURE_SLIDER_MIDDLE - neutral,
        );
        let in_neutral = self.slider >= CAPTURE_SLIDER_MIDDLE - neutral
            && self.slider <= CAPTURE_SLIDER_MIDDLE + neutral;
        if self.state != CaptureState::WinAlliance && slider_i == CAPTURE_SLIDER_ALLIANCE as i32 {
            tick.event = info.win_event.0;
            self.state = CaptureState::WinAlliance;
        } else if self.state != CaptureState::WinHorde && slider_i == CAPTURE_SLIDER_HORDE as i32 {
            tick.event = info.win_event.1;
            self.state = CaptureState::WinHorde;
        } else if self.state != CaptureState::ProgressAlliance && above_neutral && progress_alliance
        {
            tick.event = info.progress_event.0;
            tick.objective_complete = self.state == CaptureState::Neutral;
            self.state = CaptureState::ProgressAlliance;
        } else if self.state != CaptureState::ProgressHorde && below_neutral && !progress_alliance {
            tick.event = info.progress_event.1;
            tick.objective_complete = self.state == CaptureState::Neutral;
            self.state = CaptureState::ProgressHorde;
        } else if self.state != CaptureState::Neutral && in_neutral && progress_alliance {
            tick.event = info.neutral_event.0;
            self.state = CaptureState::Neutral;
        } else if self.state != CaptureState::Neutral && in_neutral && !progress_alliance {
            tick.event = info.neutral_event.1;
            self.state = CaptureState::Neutral;
        } else if matches!(
            self.state,
            CaptureState::WinHorde | CaptureState::ProgressHorde
        ) && progress_alliance
        {
            tick.event = info.contested_event.0;
            self.state = CaptureState::ContestHorde;
        } else if matches!(
            self.state,
            CaptureState::WinAlliance | CaptureState::ProgressAlliance
        ) && !progress_alliance
        {
            tick.event = info.contested_event.1;
            self.state = CaptureState::ContestAlliance;
        }
        tick
    }
}

/// The per-map outdoor-PvP state: the continent objectives (Silithus on Kalimdor, the Eastern
/// Plaguelands towers on Eastern Kingdoms) plus the generic capture-point sliders. Default/empty on
/// any map with no outdoor-PvP objectives. Grouped off `MapState` as the `Continent` map-kind payload.
pub struct OutdoorPvpState {
    /// The Silithus outdoor-pvp objective state (only meaningful on Kalimdor; the silithyst GOs /
    /// area triggers are Silithus-specific, so it stays default elsewhere). upstream: `OutdoorPvPSI`.
    pub silithus: SilithusState,
    /// The Eastern Plaguelands tower control state (only meaningful on Eastern Kingdoms). upstream:
    /// `OutdoorPvPEP`.
    pub eastern_plaguelands: EpState,
    /// The live slider state of each capture-point GO on this map, by guid. upstream:
    /// `GameObject`'s per-object `m_captureSlider`/`m_captureState`.
    pub capture_points: std::collections::HashMap<shared::ObjectGuid, CapturePoint>,
    /// The players currently inside each capture point's radius, for the enter/leave bar packets.
    /// upstream: `GameObject::m_UniqueUsers`.
    pub capture_users: std::collections::HashMap<
        shared::ObjectGuid,
        std::collections::HashSet<shared::ObjectGuid>,
    >,
    /// When the capture points were last ticked (the ~5s cadence). upstream: the capture-point GO
    /// update interval.
    pub last_capture_tick: tokio::time::Instant,
    /// The live Plaguewood spectral flight master, while that tower is held. upstream:
    /// `OutdoorPvPEP::m_flightMaster`.
    pub ep_flight_master: Option<shared::ObjectGuid>,
    /// The live Eastwall Lordaeron soldiers, while that tower is held. upstream:
    /// `OutdoorPvPEP::m_soldiers`.
    pub ep_soldiers: Vec<shared::ObjectGuid>,
}

impl OutdoorPvpState {
    /// The cross-map-visible half of this continent's objective state, for the affected zones on
    /// other map tasks. upstream: the fields `OutdoorPvP::BuffTeam` reads out of the singleton.
    #[must_use]
    pub fn snapshot(&self) -> OutdoorPvpSnapshot {
        OutdoorPvpSnapshot {
            ep_towers_alliance: self.eastern_plaguelands.towers(true),
            ep_towers_horde: self.eastern_plaguelands.towers(false),
            silithus_owner: self.silithus.owner(),
        }
    }
}

impl Default for OutdoorPvpState {
    fn default() -> Self {
        Self {
            silithus: SilithusState::default(),
            eastern_plaguelands: EpState::default(),
            capture_points: std::collections::HashMap::new(),
            capture_users: std::collections::HashMap::new(),
            last_capture_tick: tokio::time::Instant::now(),
            ep_flight_master: None,
            ep_soldiers: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delivery_increments_only_the_delivering_team() {
        // Arrange
        let mut si = SilithusState::default();

        // Act
        let out = si.deliver(true);

        // Assert
        assert_eq!(
            out,
            SilithusDelivery {
                count: 1,
                captured: false
            }
        );
        assert_eq!(si.resources(true), 1);
        assert_eq!(si.resources(false), 0);
        assert_eq!(si.owner(), ZoneTeam::Neutral);
    }

    #[test]
    fn the_two_hundredth_delivery_captures_and_resets() {
        // Arrange: horde already at 199.
        let mut si = SilithusState::default();
        for _ in 0..199 {
            si.deliver(false);
        }
        assert_eq!(si.resources(false), 199);

        // Act: the 200th.
        let out = si.deliver(false);

        // Assert: captured, both counters reset, horde now owns the zone.
        assert!(out.captured);
        assert_eq!(out.count, 0);
        assert_eq!(si.resources(false), 0);
        assert_eq!(si.resources(true), 0);
        assert_eq!(si.owner(), ZoneTeam::Horde);
    }

    #[test]
    fn owns_matches_the_controlling_team() {
        assert!(ZoneTeam::Alliance.owns(true));
        assert!(!ZoneTeam::Alliance.owns(false));
        assert!(ZoneTeam::Horde.owns(false));
        assert!(!ZoneTeam::Neutral.owns(true));
    }

    #[test]
    fn banner_visual_matches_the_controlling_team() {
        assert_eq!(banner_visual(ZoneTeam::Alliance), (2, 1));
        assert_eq!(banner_visual(ZoneTeam::Horde), (1, 0));
        assert_eq!(banner_visual(ZoneTeam::Neutral), (21, 2));
    }

    #[test]
    fn echoes_buff_strengthens_with_tower_count() {
        assert_eq!(echoes_buff(0, true), None);
        assert_eq!(echoes_buff(1, true), Some(11_413));
        assert_eq!(echoes_buff(4, true), Some(1386));
        assert_eq!(echoes_buff(1, false), Some(30_880));
        assert_eq!(echoes_buff(4, false), Some(29_520));
    }

    #[test]
    fn capturing_a_tower_grants_the_team_buff_and_count() {
        // Arrange: a fresh EP (all neutral).
        let mut ep = EpState::default();
        let (a_state, _, _) = EP_TOWER_WORLD_STATES[0];

        // Act: alliance takes Northpass.
        let cap = ep.capture(0, ZoneTeam::Alliance, a_state);

        // Assert: alliance now holds one tower with the 1-tower Echoes buff; nothing to remove yet.
        assert_eq!(cap.team, ZoneTeam::Alliance);
        assert_eq!(cap.towers_alliance, 1);
        assert_eq!(cap.apply_alliance, Some(11_413));
        assert_eq!(cap.remove_alliance, None);
        assert_eq!(cap.new_world_state, a_state);
        assert_eq!(ep.tower_owner(0), ZoneTeam::Alliance);
    }

    fn capture_info() -> CapturePointInfo {
        CapturePointInfo {
            radius: 50.0,
            world_state1: 1,
            world_state2: 2,
            world_state3: 3,
            win_event: (100, 101),
            contested_event: (102, 103),
            progress_event: (104, 105),
            neutral_event: (106, 107),
            neutral_percent: 40, // neutral band 50 ± 20 = [30, 70]
            superiority: (1, 1),
            time: (50, 50),
        }
    }

    #[test]
    fn an_even_fight_does_not_move_the_capture_slider() {
        let mut cp = CapturePoint::default();
        let tick = cp.tick(3, 3, &capture_info());
        assert_eq!(tick, CaptureTick::default());
        assert!((cp.slider - 50.0).abs() < f32::EPSILON);
    }

    #[test]
    fn sustained_alliance_pressure_fires_a_progress_capture() {
        // Arrange: 10 (500/50) per tick toward alliance; the slider clears the +20 neutral band on
        // the third tick (50 → 60 → 70 → 80).
        let info = capture_info();
        let mut cp = CapturePoint::default();

        // Act
        let mut last = CaptureTick::default();
        for _ in 0..3 {
            last = cp.tick(1, 0, &info);
        }

        // Assert: the alliance progress event fires as a first (neutral → progress) capture.
        assert_eq!(last.event, 104);
        assert!(last.objective_complete);
        assert_eq!(cp.state, CaptureState::ProgressAlliance);
    }

    #[test]
    fn full_alliance_control_fires_the_win_event() {
        // Arrange: superiority (1,1) → delta_superiority 0 → 500/minTime=5 = 100% in one tick.
        let info = CapturePointInfo {
            time: (5, 5),
            ..capture_info()
        };
        let mut cp = CapturePoint::default();

        // Act
        let tick = cp.tick(1, 0, &info);

        // Assert
        assert_eq!(tick.slider, Some(100));
        assert_eq!(tick.event, 100);
        assert_eq!(cp.state, CaptureState::WinAlliance);
    }

    #[test]
    fn losing_a_tower_to_neutral_drops_the_count_and_rebuffs() {
        // Arrange: alliance holds two towers.
        let mut ep = EpState::default();
        ep.capture(0, ZoneTeam::Alliance, EP_TOWER_WORLD_STATES[0].0);
        ep.capture(1, ZoneTeam::Alliance, EP_TOWER_WORLD_STATES[1].0);
        assert_eq!(ep.towers(true), 2);

        // Act: tower 1 goes neutral.
        let cap = ep.capture(1, ZoneTeam::Neutral, EP_TOWER_WORLD_STATES[1].2);

        // Assert: the 2-tower buff is stripped, the 1-tower buff re-applied, count back to one.
        assert_eq!(cap.remove_alliance, Some(11_414));
        assert_eq!(cap.apply_alliance, Some(11_413));
        assert_eq!(cap.towers_alliance, 1);
        assert_eq!(ep.tower_owner(1), ZoneTeam::Neutral);
    }

    #[test]
    fn the_affected_zones_map_to_their_objective_script() {
        // The five zones `GetScriptOfAffectedZone` names, and nothing else.
        assert_eq!(
            script_of_affected_zone(ZONE_ID_STRATHOLME),
            Some(AffectedZone::EasternPlaguelands)
        );
        assert_eq!(
            script_of_affected_zone(ZONE_ID_SCHOLOMANCE),
            Some(AffectedZone::EasternPlaguelands)
        );
        for zone in [
            ZONE_ID_TEMPLE_OF_AQ,
            ZONE_ID_RUINS_OF_AQ,
            ZONE_ID_GATES_OF_AQ,
        ] {
            assert_eq!(script_of_affected_zone(zone), Some(AffectedZone::Silithus));
        }
        // The *main* zones are not affected zones — they take the `GetScript` arm instead, which is
        // what keeps their world states flowing.
        assert_eq!(script_of_affected_zone(ZONE_ID_SILITHUS), None);
        assert_eq!(script_of_affected_zone(ZONE_ID_EASTERN_PLAGUELANDS), None);
        assert_eq!(script_of_affected_zone(12), None);
    }

    #[test]
    fn an_affected_zone_grants_the_controlling_teams_buff() {
        // Arrange: the horde holds Silithus and three EP towers.
        let snapshot = OutdoorPvpSnapshot {
            ep_towers_alliance: 1,
            ep_towers_horde: 3,
            silithus_owner: ZoneTeam::Horde,
        };

        // Act + Assert: Ahn'Qiraj hands the horde Cenarion Favor and the alliance nothing;
        // Stratholme hands each team the Echoes tier matching its own tower count.
        assert_eq!(
            snapshot.affected_zone_buff(AffectedZone::Silithus, false),
            Some(SPELL_CENARION_FAVOR)
        );
        assert_eq!(
            snapshot.affected_zone_buff(AffectedZone::Silithus, true),
            None
        );
        assert_eq!(
            snapshot.affected_zone_buff(AffectedZone::EasternPlaguelands, false),
            Some(30_682),
            "3 towers -> the third horde Echoes tier"
        );
        assert_eq!(
            snapshot.affected_zone_buff(AffectedZone::EasternPlaguelands, true),
            Some(11_413),
            "1 tower -> the first alliance Echoes tier"
        );

        // A team holding nothing gets nothing.
        let neutral = OutdoorPvpSnapshot::default();
        assert_eq!(
            neutral.affected_zone_buff(AffectedZone::EasternPlaguelands, true),
            None
        );
        assert_eq!(
            neutral.affected_zone_buff(AffectedZone::Silithus, true),
            None
        );
    }

    #[test]
    fn ep_defense_message_picks_the_per_team_broadcast_text() {
        // Each tower has an Alliance and a Horde capture announcement; a neutral loss has none.
        assert_eq!(
            ep_defense_message(TOWER_ID_PLAGUEWOOD, ZoneTeam::Alliance),
            Some(13629)
        );
        assert_eq!(
            ep_defense_message(TOWER_ID_PLAGUEWOOD, ZoneTeam::Horde),
            Some(13634)
        );
        assert_eq!(
            ep_defense_message(TOWER_ID_EASTWALL, ZoneTeam::Horde),
            Some(13636)
        );
        assert_eq!(
            ep_defense_message(TOWER_ID_NORTHPASS, ZoneTeam::Neutral),
            None
        );
    }
}
