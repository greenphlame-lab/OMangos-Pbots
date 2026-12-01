//! Server-wide world-event state — the Rust counterpart of upstream's `WorldState` singleton.
//!
//! Unlike the per-map AI state, this is cross-zone and persistent: the Ahn'Qiraj War Effort
//! accumulates resource turn-ins from players anywhere on the server, advances through its
//! phases on shared timers, and (later) drives the gates' opening. This module owns the pure
//! state machine; the map/world layer drives its ticks, persists it, and pushes the client
//! world-state UI counters.
//!
//! Models the **Ahn'Qiraj War Effort** ([`AhnQiraj`], complete with persistence), the pure
//! state of the **Scourge Invasion** ([`ScourgeInvasion`] — its spawn-orchestration driver and
//! creature content are later slices), and the **Love is in the Air** leader counters
//! ([`LoveIsInTheAir`]).
//!
//! upstream: `classic/src/game/World/WorldState.cpp` (`AhnQirajData`, `ScourgeInvasionData`,
//! `LoveIsInTheAir`).

/// The full server-wide event state — the Ahn'Qiraj War Effort and the Scourge Invasion. Held
/// behind one lock and shared (by `Arc`) across every map task plus the timer ticker; its
/// critical sections are tiny and never span an `.await`. upstream: the `WorldState`
/// singleton's data members.
#[derive(Debug, Clone, Default)]
pub struct WorldState {
    /// The Ahn'Qiraj War Effort.
    pub ahn_qiraj: AhnQiraj,
    /// The Naxxramas-prelude Scourge Invasion.
    pub scourge_invasion: ScourgeInvasion,
    /// The four Emerald Dream world dragons' shared death/respawn rotation.
    pub emerald_dragons: EmeraldDragons,
    /// The Love is in the Air leader counters.
    pub love_is_in_the_air: LoveIsInTheAir,
}

impl WorldState {
    /// The world-state UI counters a player entering `zone_id` should see in
    /// `SMSG_INIT_WORLD_STATES`: the Scourge Invasion zone/necropolis/victory readouts (whenever an
    /// invasion runs, in every zone) plus, in a capital city, the Love is in the Air leader
    /// counters while that holiday runs (`love_is_in_the_air_active`, upstream's
    /// `IsActiveHoliday(HOLIDAY_LOVE_IS_IN_THE_AIR)`) and the AQ resource bars (Phase 1) or the
    /// days-left counter (Phase 2). upstream: `WorldState::FillInitialWorldStates`.
    #[must_use]
    pub fn fill_initial_world_states(
        &self,
        zone_id: u32,
        love_is_in_the_air_active: bool,
    ) -> Vec<WorldStateEntry> {
        let mut states = Vec::new();

        // Scourge Invasion — sent in every zone while the invasion is not disabled.
        if self.scourge_invasion.state() != SiState::Disabled {
            states.extend(self.scourge_invasion.world_state_entries());
        }

        // Love is in the Air, then the AQ War Effort — only in the capital cities.
        if AQ_CAPITAL_ZONES.contains(&zone_id) {
            if love_is_in_the_air_active {
                states.extend(self.love_is_in_the_air.initial_world_states());
            }
            match self.ahn_qiraj.phase() {
                AqPhase::GatheringResources => {
                    // Totals first, then current counts (matching upstream's two passes).
                    for (index, &total) in RESOURCE_TOTAL_WORLDSTATES.iter().enumerate() {
                        states.push((total, RESOURCE_TOTALS.get(index).copied().unwrap_or(0)));
                    }
                    for (resource, &now_id) in RESOURCE_NOW_WORLDSTATES.iter().enumerate() {
                        states.push((now_id, self.ahn_qiraj.counter(resource)));
                    }
                }
                AqPhase::TransportingResources => {
                    states.push((WORLD_STATE_AQ_DAYS_LEFT, self.ahn_qiraj.days_remaining()));
                }
                _ => {}
            }
        }

        states
    }

    /// `CONDITION_WORLD_SCRIPT`: whether world-script condition `condition_id` is in `state`.
    ///
    /// * `2113` (days left) compares the War Effort countdown's whole days with `state`;
    /// * a resource's `_NOW` world-state id asks whether that resource's turn-ins have met its
    ///   required total ("All Copper Bars Collected");
    /// * a Scourge Invasion zone-icon id asks whether that zone still has necropolises standing
    ///   ("Winterspring Under Attack").
    ///
    /// Two departures from the reference, both `UPSTREAM_BUGS.md` (War Effort "collected"
    /// conditions read the wrong counter and turn false once over-delivered): a resource is
    /// judged on ITS OWN counter reaching its total (`>=`, as `AddWarEffortProgress` does), not on
    /// the Alliance copy's counter being exactly the total; and an id none of the arms knows is
    /// false rather than the `m_transportStates.at()` lookup, which throws on every id because
    /// nothing in classic ever writes that map.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::IsConditionFulfilled` (:408)
    #[must_use]
    pub fn is_condition_fulfilled(&self, condition_id: u32, state: u32) -> bool {
        if condition_id == WORLD_STATE_AQ_DAYS_LEFT {
            return self.ahn_qiraj.days_remaining() == state;
        }
        if let Some(resource) = RESOURCE_NOW_WORLDSTATES
            .iter()
            .position(|&id| id == condition_id)
        {
            return self.ahn_qiraj.counter(resource) >= resource_total(resource);
        }
        if let Some(zone) = SI_ZONE_ICON_WORLDSTATES
            .iter()
            .position(|&id| id == condition_id)
        {
            return self.scourge_invasion.remaining(zone) > 0;
        }
        false
    }

    /// `GameObject::Use`'s world-state step: a use of one of the six Love is in the Air leader
    /// traps counts one more gift for that leader. Answers the two world states every capital
    /// player is then sent — the leader's own count and their faction's total — or `None` for any
    /// other object.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::HandleGameObjectUse` (:280-333)
    /// → `HandleExternalEvent(CUSTOM_EVENT_LOVE_IS_IN_THE_AIR_LEADER, leader)` (:480-485)
    pub fn handle_gameobject_use(&mut self, entry: u32) -> Option<[WorldStateEntry; 2]> {
        let leader = LoveLeader::of_trap(entry)?;
        Some(self.love_is_in_the_air.record_gift(leader))
    }
}

/// `HOLIDAY_LOVE_IS_IN_THE_AIR` — the `Holidays.dbc` id whose running event shows the leader
/// counters in the capitals. upstream: classic/src/game/Globals/SharedDefines.h (:1249)
pub const HOLIDAY_LOVE_IS_IN_THE_AIR: u16 = 335;

/// The number of Love is in the Air counters upstream keeps (and saves): the six leaders plus two
/// faction slots it never writes. upstream: `LOVE_LEADER_MAX`.
pub const LOVE_LEADER_MAX: usize = 8;

/// A city leader a Love is in the Air gift is counted for, in upstream's counter order.
/// upstream: classic/src/game/World/WorldState.h `LoveIsInTheAirLeaders` (:306-317)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoveLeader {
    /// Thrall, Orgrimmar. upstream: `LOVE_LEADER_THRALL`.
    Thrall,
    /// Cairne Bloodhoof, Thunder Bluff. upstream: `LOVE_LEADER_CAIRNE`.
    Cairne,
    /// Lady Sylvanas Windrunner, Undercity. upstream: `LOVE_LEADER_SYLVANAS`.
    Sylvanas,
    /// Highlord Bolvar Fordragon, Stormwind. upstream: `LOVE_LEADER_BOLVAR`.
    Bolvar,
    /// King Magni Bronzebeard, Ironforge. upstream: `LOVE_LEADER_MAGNI`.
    Magni,
    /// Tyrande Whisperwind, Darnassus. upstream: `LOVE_LEADER_TYRANDE`.
    Tyrande,
}

impl LoveLeader {
    /// The three Horde leaders, summed into `WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_HORDE`.
    const HORDE: [LoveLeader; 3] = [LoveLeader::Cairne, LoveLeader::Thrall, LoveLeader::Sylvanas];
    /// The three Alliance leaders, summed into `WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_ALLIANCE`.
    const ALLIANCE: [LoveLeader; 3] = [LoveLeader::Bolvar, LoveLeader::Tyrande, LoveLeader::Magni];

    /// The leader whose event trap `entry` is. upstream: classic/src/game/World/WorldState.h
    /// `OBJECT_EVENT_TRAP_*` (:58-63), as `HandleGameObjectUse` switches on them.
    #[must_use]
    pub const fn of_trap(entry: u32) -> Option<LoveLeader> {
        match entry {
            181_088 => Some(LoveLeader::Thrall),
            181_089 => Some(LoveLeader::Bolvar),
            181_090 => Some(LoveLeader::Magni),
            181_091 => Some(LoveLeader::Tyrande),
            181_092 => Some(LoveLeader::Cairne),
            181_093 => Some(LoveLeader::Sylvanas),
            _ => None,
        }
    }

    /// This leader's slot in the counter array. upstream: the `LoveIsInTheAirLeaders` value.
    const fn index(self) -> usize {
        match self {
            LoveLeader::Thrall => 0,
            LoveLeader::Cairne => 1,
            LoveLeader::Sylvanas => 2,
            LoveLeader::Bolvar => 3,
            LoveLeader::Magni => 4,
            LoveLeader::Tyrande => 5,
        }
    }

    /// The world state that shows this leader's count.
    /// upstream: classic/src/game/World/WorldStateDefines.h `WORLD_STATE_LOVE_IS_IN_THE_AIR_*`
    /// (:27-35)
    #[must_use]
    pub const fn world_state(self) -> u32 {
        match self {
            LoveLeader::Thrall => 2200,
            LoveLeader::Cairne => 2201,
            LoveLeader::Sylvanas => 2202,
            LoveLeader::Bolvar => 2203,
            LoveLeader::Magni => 2204,
            LoveLeader::Tyrande => 2205,
        }
    }

    /// Whether this is one of the three Horde leaders.
    const fn is_horde(self) -> bool {
        matches!(
            self,
            LoveLeader::Thrall | LoveLeader::Cairne | LoveLeader::Sylvanas
        )
    }
}

/// `WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_ALLIANCE`. upstream: WorldStateDefines.h (:35)
pub const WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_ALLIANCE: u32 = 2206;
/// `WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_HORDE`. upstream: WorldStateDefines.h (:30)
pub const WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_HORDE: u32 = 2207;

/// The Love is in the Air leader counters: how many gifts each city leader has received,
/// server-wide and persistent, shown to capital-city players while the holiday runs.
/// upstream: classic/src/game/World/WorldState.h `LoveIsInTheAir` (:319-322)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoveIsInTheAir {
    /// One counter per `LoveIsInTheAirLeaders` slot (the last two are never written).
    counters: [u32; LOVE_LEADER_MAX],
}

impl LoveIsInTheAir {
    /// Restores the counters read back from storage; a missing slot reads 0, and extra values
    /// are ignored. upstream: the `SAVE_ID_LOVE_IS_IN_THE_AIR` arm of `WorldState::Load` (:169-185).
    #[must_use]
    pub fn restore(counters: &[u32]) -> Self {
        let mut love = Self::default();
        for (slot, &value) in love.counters.iter_mut().zip(counters) {
            *slot = value;
        }
        love
    }

    /// Every counter, in slot order, as `WorldState::Save(SAVE_ID_LOVE_IS_IN_THE_AIR)` writes them.
    #[must_use]
    pub fn counters(&self) -> &[u32; LOVE_LEADER_MAX] {
        &self.counters
    }

    /// The gifts `leader` has received. upstream: `WorldState::GetLoveIsInTheAirCounter`.
    #[must_use]
    pub fn counter(&self, leader: LoveLeader) -> u32 {
        self.counters.get(leader.index()).copied().unwrap_or(0)
    }

    /// The summed count of three leaders (a `uint32` sum, which wraps).
    fn faction_sum(&self, leaders: [LoveLeader; 3]) -> u32 {
        leaders
            .iter()
            .fold(0_u32, |sum, &leader| sum.wrapping_add(self.counter(leader)))
    }

    /// Counts one more gift for `leader` and answers the two world states to push: the leader's
    /// count, then their faction's total.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `HandleExternalEvent`
    /// (`CUSTOM_EVENT_LOVE_IS_IN_THE_AIR_LEADER` — `++counters[param]`, :480-485) and the
    /// `SendWorldstateUpdate` pair after it in `HandleGameObjectUse` (:280-333)
    pub fn record_gift(&mut self, leader: LoveLeader) -> [WorldStateEntry; 2] {
        if let Some(slot) = self.counters.get_mut(leader.index()) {
            *slot = slot.wrapping_add(1);
        }
        let total = if leader.is_horde() {
            (
                WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_HORDE,
                self.faction_sum(LoveLeader::HORDE),
            )
        } else {
            (
                WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_ALLIANCE,
                self.faction_sum(LoveLeader::ALLIANCE),
            )
        };
        [(leader.world_state(), self.counter(leader)), total]
    }

    /// The eight world states a capital player gets on entering while the holiday runs, in
    /// upstream's order: the three Alliance leaders and their total, then the three Horde leaders
    /// and theirs.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::FillInitialWorldStates`
    /// (:1706-1718)
    #[must_use]
    pub fn initial_world_states(&self) -> [WorldStateEntry; 8] {
        let state = |leader: LoveLeader| (leader.world_state(), self.counter(leader));
        [
            state(LoveLeader::Bolvar),
            state(LoveLeader::Tyrande),
            state(LoveLeader::Magni),
            (
                WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_ALLIANCE,
                self.faction_sum(LoveLeader::ALLIANCE),
            ),
            state(LoveLeader::Cairne),
            state(LoveLeader::Thrall),
            state(LoveLeader::Sylvanas),
            (
                WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_HORDE,
                self.faction_sum(LoveLeader::HORDE),
            ),
        ]
    }
}

/// One day in milliseconds (the War Effort timers are day/hour scale). upstream: `DAY * IN_MILLISECONDS`.
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// One hour in milliseconds. upstream: `HOUR * IN_MILLISECONDS`.
const HOUR_MS: u64 = 60 * 60 * 1000;

/// The number of War Effort resource counters. The first 25 are unique; the trailing 5 are the
/// Horde-faction copies of the last 5 Alliance resources (they share the same required totals).
/// upstream: `RESOURCE_MAX`.
pub const RESOURCE_MAX: usize = 30;
/// The highest *unique* resource index; resources past it are Horde copies. upstream:
/// `RESOURCE_UNIQUE_MAX` (`AQ_RUNECLOTH_BANDAGE_ALLY`).
pub const RESOURCE_UNIQUE_MAX: usize = 24;

/// The required amount of each of the 25 unique resources before the gathering phase completes.
/// A Horde-copy resource (index > [`RESOURCE_UNIQUE_MAX`]) is checked against `index - 5`.
/// upstream: `aqWorldStateTotalsMap`.
const RESOURCE_TOTALS: [u32; 25] = [
    96_000,  // peacebloom
    10_000,  // lean wolf steak
    22_000,  // tin bar
    250_000, // wool bandage
    19_000,  // firebloom
    60_000,  // heavy leather
    18_000,  // mithril bar
    250_000, // mageweave bandage
    60_000,  // rugged leather
    10_000,  // baked salmon
    180_000, // light leather
    800_000, // linen bandage
    110_000, // medium leather
    33_000,  // stranglekelp
    14_000,  // rainbow fin albacore
    28_000,  // iron bar
    20_000,  // roast raptor
    600_000, // silk bandage
    24_000,  // thorium bar
    20_000,  // arthas' tears
    45_000,  // copper bar
    13_000,  // purple lotus
    40_000,  // thick leather
    8_500,   // spotted yellowtail
    200_000, // runecloth bandage
];

/// One client world-state UI counter: a `(state id, value)` pair, the wire shape of both
/// `SMSG_INIT_WORLD_STATES` entries and `SMSG_UPDATE_WORLD_STATE`. upstream: the `WorldState`
/// struct (`{ u32 state; u32 value; }`).
pub type WorldStateEntry = (u32, u32);

/// The client world-state "days left" id read by the AQ Phase-2 readout. upstream:
/// `WORLD_STATE_AQ_DAYS_LEFT`.
pub const WORLD_STATE_AQ_DAYS_LEFT: u32 = 2113;

/// The per-resource `_NOW` world-state ids, indexed by [`AQResources`] order (so `index` maps a
/// resource counter to the client bar it feeds). upstream: `aqWorldstateMap`.
const RESOURCE_NOW_WORLDSTATES: [u32; RESOURCE_MAX] = [
    2021, // peacebloom
    2095, // lean wolf steak
    2005, // tin bar
    2079, // wool bandage
    2050, // firebloom
    2066, // heavy leather
    2008, // mithril bar
    2085, // mageweave bandage
    2073, // rugged leather
    2105, // baked salmon
    2060, // light leather
    2076, // linen bandage
    2063, // medium leather
    2047, // stranglekelp
    2092, // rainbow fin albacore
    2002, // iron bar
    2098, // roast raptor
    2082, // silk bandage
    2011, // thorium bar
    2057, // arthas' tears
    1997, // copper bar (ally)
    2053, // purple lotus (ally)
    2069, // thick leather (ally)
    2101, // spotted yellowtail (ally)
    2088, // runecloth bandage (ally)
    2018, // copper bar (horde)
    2054, // purple lotus (horde)
    2070, // thick leather (horde)
    2102, // spotted yellowtail (horde)
    2089, // runecloth bandage (horde)
];

/// The per-resource `_TOTAL` world-state ids, indexed by the 25 *unique* resources (Horde copies
/// share their Alliance total's id). upstream: `aqWorldStateTotalsMap`.
const RESOURCE_TOTAL_WORLDSTATES: [u32; 25] = [
    2020, // peacebloom
    2096, // lean wolf steak
    2006, // tin bar
    2080, // wool bandage
    2051, // firebloom
    2067, // heavy leather
    2009, // mithril bar
    2086, // mageweave bandage
    2074, // rugged leather
    2106, // baked salmon
    2061, // light leather
    2077, // linen bandage
    2064, // medium leather
    2048, // stranglekelp
    2093, // rainbow fin albacore
    2003, // iron bar
    2099, // roast raptor
    2083, // silk bandage
    2012, // thorium bar
    2058, // arthas' tears
    1998, // copper bar
    2055, // purple lotus
    2071, // thick leather
    2103, // spotted yellowtail
    2090, // runecloth bandage
];

/// Scourge Invasion zone-icon world-state ids (on/off flags), indexed by [`INVASION_ZONES`] order.
/// upstream: `WORLD_STATE_SCOURGE_{AZSHARA,BLASTED_LANDS,BURNING_STEPPES,EASTERN_PLAGUELANDS,TANARIS,WINTERSPRING}`.
const SI_ZONE_ICON_WORLDSTATES: [u32; SI_INVASION_ZONE_MAX] = [
    2260, // Azshara
    2261, // Blasted Lands
    2262, // Burning Steppes
    2264, // Eastern Plaguelands
    2263, // Tanaris
    2259, // Winterspring
];

/// Scourge Invasion necropolis-count world-state ids, indexed by [`INVASION_ZONES`] order.
/// upstream: `WORLD_STATE_SCOURGE_NECROPOLIS_*`.
const SI_NECROPOLIS_WORLDSTATES: [u32; SI_INVASION_ZONE_MAX] = [
    2279, // Azshara
    2280, // Blasted Lands
    2281, // Burning Steppes
    2282, // Eastern Plaguelands
    2283, // Tanaris
    2284, // Winterspring
];

/// The Scourge Invasion total-victories world-state id. upstream: `WORLD_STATE_SCOURGE_BATTLES_WON`.
const SI_BATTLES_WON_WORLDSTATE: u32 = 2219;

/// The capital-city zones whose players see the AQ resource UI (and to whom resource turn-ins fan
/// out). upstream: the `ZONEID_*` cases of `FillInitialWorldStates` / `HandlePlayerEnterZone`.
pub const AQ_CAPITAL_ZONES: [u32; 6] = [
    1519, // Stormwind City
    1657, // Darnassus
    1537, // Ironforge
    1637, // Orgrimmar
    1638, // Thunder Bluff
    1497, // Undercity
];

/// The Ahn'Qiraj War Effort phase. upstream: `AQPhase`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AqPhase {
    /// The event is off. upstream: `PHASE_0_DISABLED`.
    Disabled,
    /// Players turn in resources server-wide. upstream: `PHASE_1_GATHERING_RESOURCES`.
    GatheringResources,
    /// All resources met; a five-day transport countdown runs. upstream: `PHASE_2_TRANSPORTING_RESOURCES`.
    TransportingResources,
    /// The gong awaits a ringing. upstream: `PHASE_3_GONG_TIME`.
    GongTime,
    /// The gong rang; the ten-hour war is on. upstream: `PHASE_4_10_HOUR_WAR`.
    TenHourWar,
    /// The gates stand open. upstream: `PHASE_5_DONE`.
    Done,
}

impl AqPhase {
    /// The phase's persisted ordinal. upstream: the `AQPhase` enum value.
    #[must_use]
    pub fn ordinal(self) -> u32 {
        match self {
            AqPhase::Disabled => 0,
            AqPhase::GatheringResources => 1,
            AqPhase::TransportingResources => 2,
            AqPhase::GongTime => 3,
            AqPhase::TenHourWar => 4,
            AqPhase::Done => 5,
        }
    }

    /// The phase for a persisted ordinal (out-of-range falls back to `Disabled`).
    #[must_use]
    pub fn from_ordinal(value: u32) -> AqPhase {
        match value {
            1 => AqPhase::GatheringResources,
            2 => AqPhase::TransportingResources,
            3 => AqPhase::GongTime,
            4 => AqPhase::TenHourWar,
            5 => AqPhase::Done,
            _ => AqPhase::Disabled,
        }
    }

    /// The next phase in the linear progression (`Done` stays `Done`).
    #[must_use]
    fn next(self) -> AqPhase {
        AqPhase::from_ordinal(self.ordinal() + 1)
    }

    /// The game event whose DB spawns this phase brings (the per-phase War Effort NPCs/objects);
    /// `None` for the disabled phase. upstream: `GAME_EVENT_AHN_QIRAJ_EFFORT_PHASE_1..5`.
    #[must_use]
    pub fn game_event(self) -> Option<u16> {
        match self {
            AqPhase::Disabled => None,
            AqPhase::GatheringResources => Some(120),
            AqPhase::TransportingResources => Some(121),
            AqPhase::GongTime => Some(122),
            AqPhase::TenHourWar => Some(123),
            AqPhase::Done => Some(124),
        }
    }
}

/// A Silithus War Effort world boss. upstream: `AQSilithusBoss`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SilithusBoss {
    /// upstream: `AQ_SILITHUS_BOSS_ASHI`.
    Ashi,
    /// upstream: `AQ_SILITHUS_BOSS_REGAL`.
    Regal,
    /// upstream: `AQ_SILITHUS_BOSS_ZORA`.
    Zora,
}

impl SilithusBoss {
    fn bit(self) -> u32 {
        1 << match self {
            SilithusBoss::Ashi => 0,
            SilithusBoss::Regal => 1,
            SilithusBoss::Zora => 2,
        }
    }

    /// The game event that keeps this colossus dead (its Phase-4 spawn suppressed). upstream:
    /// `GAME_EVENT_{ASHI,REGAL,ZORA}_DEAD`.
    #[must_use]
    pub fn dead_event(self) -> u16 {
        match self {
            SilithusBoss::Ashi => 125,
            SilithusBoss::Regal => 126,
            SilithusBoss::Zora => 127,
        }
    }

    /// All three colossi, for re-asserting the dead set when Phase 4 spawns. upstream: the three
    /// `m_killedBosses` checks in `StartWarEffortEvent`.
    #[must_use]
    pub fn all() -> [SilithusBoss; 3] {
        [SilithusBoss::Ashi, SilithusBoss::Regal, SilithusBoss::Zora]
    }

    /// Whether this colossus is recorded as killed in a `killed_bosses` bitmask. upstream:
    /// `m_killedBosses & (1 << boss)`.
    #[must_use]
    pub fn killed_in(self, killed_bosses: u32) -> bool {
        killed_bosses & self.bit() != 0
    }
}

/// The `_NOW` world-state id a single resource turn-in updates (`None` for an out-of-range index).
/// upstream: `aqWorldstateMap[resource]`.
#[must_use]
pub fn resource_now_world_state(resource: usize) -> Option<u32> {
    RESOURCE_NOW_WORLDSTATES.get(resource).copied()
}

/// The required total for resource `index` (Horde copies map back to their Alliance total).
fn resource_total(index: usize) -> u32 {
    let total_index = if index > RESOURCE_UNIQUE_MAX {
        index - 5
    } else {
        index
    };
    RESOURCE_TOTALS
        .get(total_index)
        .copied()
        .unwrap_or(u32::MAX)
}

// ───────────────── AQ Phase-2 tiered resource-caravan GO spawning (F2) ─────────────────

/// One War Effort gathering profession's resource group — five groups, each a triple of resources
/// per faction whose summed progress drives that group's caravan tier. upstream: `AQResourceGroup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceGroup {
    /// upstream: `RESOURCE_GROUP_SKINNING`.
    Skinning,
    /// upstream: `RESOURCE_GROUP_BANDAGES`.
    Bandages,
    /// upstream: `RESOURCE_GROUP_BARS`.
    Bars,
    /// upstream: `RESOURCE_GROUP_COOKING`.
    Cooking,
    /// upstream: `RESOURCE_GROUP_HERBS`.
    Herbs,
}

/// Whether a resource group's caravan props belong to the Alliance (Azeroth) or Horde (Kalimdor)
/// side. upstream: the `Team` half of `GetResourceInfo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceTeam {
    /// upstream: `ALLIANCE` (props on map 0).
    Alliance,
    /// upstream: `HORDE` (props on map 1).
    Horde,
}

impl ResourceTeam {
    /// The continent map the team's caravan props spawn on. upstream: `MAP_AZEROTH` / `MAP_KALIMDOR`.
    #[must_use]
    pub fn map(self) -> u32 {
        match self {
            ResourceTeam::Alliance => 0,
            ResourceTeam::Horde => 1,
        }
    }
}

/// The `(group, team)` a resource belongs to. upstream: `WorldState::GetResourceInfo`.
#[expect(
    clippy::match_same_arms,
    reason = "a 1:1 port of upstream GetResourceInfo's per-resource switch; collapsing arms that share a group/team would obscure the resource-index mapping"
)]
fn resource_info(resource: usize) -> (ResourceGroup, ResourceTeam) {
    use ResourceGroup::{Bandages, Bars, Cooking, Herbs, Skinning};
    use ResourceTeam::{Alliance, Horde};
    // Indices follow the `AQResources` enum (= the order of `RESOURCE_TOTALS`).
    match resource {
        0 => (Herbs, Horde),        // peacebloom
        1 => (Cooking, Horde),      // lean wolf steak
        2 => (Bars, Horde),         // tin bar
        3 => (Bandages, Horde),     // wool bandage
        4 => (Herbs, Horde),        // firebloom
        5 => (Skinning, Horde),     // heavy leather
        6 => (Bars, Horde),         // mithril bar
        7 => (Bandages, Horde),     // mageweave bandage
        8 => (Skinning, Horde),     // rugged leather
        9 => (Cooking, Horde),      // baked salmon
        10 => (Skinning, Alliance), // light leather
        11 => (Bandages, Alliance), // linen bandage
        12 => (Skinning, Alliance), // medium leather
        13 => (Herbs, Alliance),    // stranglekelp
        14 => (Cooking, Alliance),  // rainbow fin albacore
        15 => (Bars, Alliance),     // iron bar
        16 => (Cooking, Alliance),  // roast raptor
        17 => (Bandages, Alliance), // silk bandage
        18 => (Bars, Alliance),     // thorium bar
        19 => (Herbs, Alliance),    // arthas' tears
        20 => (Bars, Alliance),     // copper bar (ally)
        21 => (Herbs, Alliance),    // purple lotus (ally)
        22 => (Skinning, Alliance), // thick leather (ally)
        23 => (Cooking, Alliance),  // spotted yellowtail (ally)
        24 => (Bandages, Alliance), // runecloth bandage (ally)
        25 => (Bars, Horde),        // copper bar (horde)
        26 => (Herbs, Horde),       // purple lotus (horde)
        27 => (Skinning, Horde),    // thick leather (horde)
        28 => (Cooking, Horde),     // spotted yellowtail (horde)
        _ => (Bandages, Horde),     // runecloth bandage (horde)
    }
}

/// The resource indices that sum into a `(group, team)`'s caravan progress. upstream:
/// `teamResourcesMap`.
fn group_resources(group: ResourceGroup, team: ResourceTeam) -> [usize; 3] {
    use ResourceGroup::{Bandages, Bars, Cooking, Herbs, Skinning};
    use ResourceTeam::{Alliance, Horde};
    match (group, team) {
        (Skinning, Alliance) => [22, 10, 12], // thick(ally), light, medium
        (Cooking, Alliance) => [14, 16, 23],  // rainbow fin, roast raptor, spotted(ally)
        (Herbs, Alliance) => [13, 19, 21],    // stranglekelp, arthas' tears, purple(ally)
        (Bandages, Alliance) => [11, 17, 24], // linen, silk, runecloth(ally)
        (Bars, Alliance) => [15, 18, 20],     // iron, thorium, copper(ally)
        (Skinning, Horde) => [5, 8, 27],      // heavy, rugged, thick(horde)
        (Cooking, Horde) => [1, 9, 28],       // lean wolf, baked salmon, spotted(horde)
        (Herbs, Horde) => [0, 4, 26],         // peacebloom, firebloom, purple(horde)
        (Bandages, Horde) => [3, 7, 29],      // wool, mageweave, runecloth(horde)
        (Bars, Horde) => [2, 6, 25],          // tin, mithril, copper(horde)
    }
}

/// The first db-guid in the War Effort caravan spawn block. upstream: `WAR_EFFORT_DB_GUID_PREFIX`.
pub const WAR_EFFORT_DB_GUID_PREFIX: u32 = 155_000;

/// One caravan prop's static placement: which resource group/tier gates it, its db-guid, and its
/// team (continent). upstream: a `warEffortSpawns` row.
#[derive(Debug, Clone, Copy)]
struct WarEffortSpawn {
    group: ResourceGroup,
    /// The tier (1..=5) at which this prop appears. upstream: `resourceTier`.
    tier: u32,
    db_guid: u32,
    team: ResourceTeam,
}

/// The 50 caravan props (5 groups × 5 tiers × 2 factions). upstream: `warEffortSpawns`.
const WAR_EFFORT_SPAWNS: [WarEffortSpawn; 50] = {
    use ResourceGroup::{Bandages, Bars, Cooking, Herbs, Skinning};
    use ResourceTeam::{Alliance, Horde};
    // db-guid suffix scheme: Alliance = PREFIX + tier*10 + group-offset; Horde = PREFIX + 500 +
    // tier*10 + group-offset, with offsets skinning 0 / bandages 1 / bars 2 / cooking 3 / herbs 4.
    macro_rules! row {
        ($g:expr, $t:expr, $suffix:expr, $team:expr) => {
            WarEffortSpawn {
                group: $g,
                tier: $t,
                db_guid: WAR_EFFORT_DB_GUID_PREFIX + $suffix,
                team: $team,
            }
        };
    }
    [
        row!(Skinning, 1, 10, Alliance),
        row!(Bandages, 1, 11, Alliance),
        row!(Bars, 1, 12, Alliance),
        row!(Cooking, 1, 13, Alliance),
        row!(Herbs, 1, 14, Alliance),
        row!(Skinning, 2, 20, Alliance),
        row!(Bandages, 2, 21, Alliance),
        row!(Bars, 2, 22, Alliance),
        row!(Cooking, 2, 23, Alliance),
        row!(Herbs, 2, 24, Alliance),
        row!(Skinning, 3, 30, Alliance),
        row!(Bandages, 3, 31, Alliance),
        row!(Bars, 3, 32, Alliance),
        row!(Cooking, 3, 33, Alliance),
        row!(Herbs, 3, 34, Alliance),
        row!(Skinning, 4, 40, Alliance),
        row!(Bandages, 4, 41, Alliance),
        row!(Bars, 4, 42, Alliance),
        row!(Cooking, 4, 43, Alliance),
        row!(Herbs, 4, 44, Alliance),
        row!(Skinning, 5, 50, Alliance),
        row!(Bandages, 5, 51, Alliance),
        row!(Bars, 5, 52, Alliance),
        row!(Cooking, 5, 53, Alliance),
        row!(Herbs, 5, 54, Alliance),
        row!(Skinning, 1, 510, Horde),
        row!(Bandages, 1, 511, Horde),
        row!(Bars, 1, 512, Horde),
        row!(Cooking, 1, 513, Horde),
        row!(Herbs, 1, 514, Horde),
        row!(Skinning, 2, 520, Horde),
        row!(Bandages, 2, 521, Horde),
        row!(Bars, 2, 522, Horde),
        row!(Cooking, 2, 523, Horde),
        row!(Herbs, 2, 524, Horde),
        row!(Skinning, 3, 530, Horde),
        row!(Bandages, 3, 531, Horde),
        row!(Bars, 3, 532, Horde),
        row!(Cooking, 3, 533, Horde),
        row!(Herbs, 3, 534, Horde),
        row!(Skinning, 4, 540, Horde),
        row!(Bandages, 4, 541, Horde),
        row!(Bars, 4, 542, Horde),
        row!(Cooking, 4, 543, Horde),
        row!(Herbs, 4, 544, Horde),
        row!(Skinning, 5, 550, Horde),
        row!(Bandages, 5, 551, Horde),
        row!(Bars, 5, 552, Horde),
        row!(Cooking, 5, 553, Horde),
        row!(Herbs, 5, 554, Horde),
    ]
};

/// The highest caravan tier, which a fully gathered group shows. upstream: `RESOURCE_TIER_5`.
const PHASE2_TOP_TIER: u32 = 5;

/// The caravan tier (0..=5) a group reaches at `counter`/`max` filled: the visible supply scales up
/// past the 10/30/50/70/90 % thresholds. upstream: `GetResourceTier`.
#[expect(
    clippy::bool_to_int_with_if,
    reason = "a 1:1 port of upstream GetResourceTier's threshold ladder; the symmetric if-chain reads clearer than collapsing the last arm"
)]
fn resource_tier(counter: u64, max: u64) -> u32 {
    if max * 90 / 100 < counter {
        PHASE2_TOP_TIER
    } else if max * 70 / 100 < counter {
        4
    } else if max * 50 / 100 < counter {
        3
    } else if max * 30 / 100 < counter {
        2
    } else if max * 10 / 100 < counter {
        1
    } else {
        0
    }
}

/// A db-guid plus the team (continent) it spawns on — the unit of caravan spawn/despawn work the
/// driver carries out. upstream: the `(dbGuid, Team)` pairs of `Change*`/`DespawnWarEffortGuids`.
pub type CaravanGuid = (u32, ResourceTeam);

/// The outcome of a War Effort resource turn-in: an optional phase transition plus any caravan
/// props newly unlocked by the turn-in. upstream: the effects of `AddWarEffortProgress`.
#[derive(Debug, Clone, Default)]
pub struct WarEffortProgress {
    /// The new phase, if the turn-in completed the gathering phase. upstream:
    /// `HandleWarEffortPhaseTransition(PHASE_2_TRANSPORTING_RESOURCES)`.
    pub transition: Option<AqPhase>,
    /// Caravan props the turn-in unlocked (to place in-world). upstream: `ChangeWarEffortGoSpawns`.
    pub spawned: Vec<CaravanGuid>,
}

/// The Ahn'Qiraj War Effort state: the phase, its countdown, the per-resource turn-in counters,
/// and which Silithus bosses have fallen. Pure logic — the world layer drives [`tick`](Self::tick),
/// persists the state, and fans out the client world-state counters.
///
/// upstream: `AhnQirajData`.
#[derive(Debug, Clone)]
pub struct AhnQiraj {
    phase: AqPhase,
    /// The active phase countdown in milliseconds (0 = no timer running).
    timer_ms: u64,
    /// Per-resource accumulated turn-ins, indexed by resource. upstream: `m_WarEffortCounters`.
    counters: [u32; RESOURCE_MAX],
    /// Bitmask of the Silithus bosses already killed. upstream: `m_killedBosses`.
    killed_bosses: u32,
    /// During Phase 2 the visible caravan shrinks one tier per remaining day; this tracks the tier
    /// last applied (so the driver only despawns when it drops). upstream: `m_phase2Tier`.
    phase2_tier: u32,
    /// The caravan-prop db-guids currently spawned (so a tier change spawns/despawns only the
    /// delta). upstream: `m_spawnedDbGuids`.
    spawned_db_guids: std::collections::BTreeSet<u32>,
}

impl Default for AhnQiraj {
    fn default() -> Self {
        AhnQiraj {
            phase: AqPhase::Disabled,
            timer_ms: 0,
            counters: [0; RESOURCE_MAX],
            killed_bosses: 0,
            phase2_tier: 0,
            spawned_db_guids: std::collections::BTreeSet::new(),
        }
    }
}

impl AhnQiraj {
    /// The current phase. upstream: `GetAqPhase`.
    #[must_use]
    pub fn phase(&self) -> AqPhase {
        self.phase
    }

    /// One resource's accumulated turn-ins.
    #[must_use]
    pub fn counter(&self, resource: usize) -> u32 {
        self.counters.get(resource).copied().unwrap_or(0)
    }

    /// Whole days remaining on the active countdown (`timer / DAY + 1`, matching the client
    /// readout). upstream: `AhnQirajData::GetDaysRemaining`.
    #[must_use]
    pub fn days_remaining(&self) -> u32 {
        u32::try_from(self.timer_ms / DAY_MS).unwrap_or(u32::MAX) + 1
    }

    /// The active countdown in milliseconds (for persistence). upstream: `m_timer`.
    #[must_use]
    pub fn timer_ms(&self) -> u64 {
        self.timer_ms
    }

    /// The Silithus boss-kill bitmask (for persistence). upstream: `m_killedBosses`.
    #[must_use]
    pub fn killed_bosses(&self) -> u32 {
        self.killed_bosses
    }

    /// The per-resource turn-in counters (for persistence). upstream: `m_WarEffortCounters`.
    #[must_use]
    pub fn counters(&self) -> &[u32; RESOURCE_MAX] {
        &self.counters
    }

    /// The GM readout, one entry per line: `Phase: <n> Timer: <ms>` then `Values:` followed by
    /// every resource counter, space separated.
    ///
    /// Upstream builds one string with an embedded `\n` and hands it to `PSendSysMessage`, whose
    /// `SendSysMessage` splits it on newlines into a `CHAT_MSG_SYSTEM` packet per line — so the
    /// two lines here are exactly the two packets it sends. `Timer` is milliseconds, verbatim.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::GetAQPrintout` (:990)
    #[must_use]
    pub fn printout(&self) -> [String; 2] {
        let values = std::iter::once("Values:".to_owned())
            .chain(self.counters.iter().map(u32::to_string))
            .collect::<Vec<String>>()
            .join(" ");
        [
            format!("Phase: {} Timer: {}", self.phase.ordinal(), self.timer_ms),
            values,
        ]
    }

    /// Rebuilds the state from a persisted snapshot (excess `counters` are ignored, missing ones
    /// default to 0). The caravan spawn set is re-derived on load (the driver calls
    /// [`spawn_war_effort_gos`](Self::spawn_war_effort_gos)), so only `phase2_tier` is restored.
    /// upstream: the `SAVE_ID_AHN_QIRAJ` load arm.
    #[must_use]
    pub fn restore(
        phase: AqPhase,
        timer_ms: u64,
        killed_bosses: u32,
        counters: &[u32],
        phase2_tier: u32,
    ) -> Self {
        let mut stored = [0; RESOURCE_MAX];
        for (slot, &value) in stored.iter_mut().zip(counters) {
            *slot = value;
        }
        AhnQiraj {
            phase,
            timer_ms,
            counters: stored,
            killed_bosses,
            phase2_tier,
            spawned_db_guids: std::collections::BTreeSet::new(),
        }
    }

    /// The Phase-2 caravan tier (for persistence). upstream: `m_phase2Tier`.
    #[must_use]
    pub fn phase2_tier(&self) -> u32 {
        self.phase2_tier
    }

    /// Whether `boss` has already been killed.
    #[must_use]
    pub fn is_boss_killed(&self, boss: SilithusBoss) -> bool {
        self.killed_bosses & boss.bit() != 0
    }

    /// Records a Silithus boss kill. upstream: `SetSilithusBossKilled`.
    pub fn set_boss_killed(&mut self, boss: SilithusBoss) {
        self.killed_bosses |= boss.bit();
    }

    /// Adds `count` to `resource`'s turn-in tally. Turn-ins only count during the gathering
    /// phase; once every resource meets its total the event advances to the transport phase.
    /// The new turn-in may unlock further caravan tiers for the resource's group, so any newly
    /// spawned caravan props are returned alongside the phase transition. upstream:
    /// `AddWarEffortProgress` (+ its `ChangeWarEffortGoSpawns`).
    pub fn add_progress(&mut self, resource: usize, count: u32) -> WarEffortProgress {
        if self.phase != AqPhase::GatheringResources || resource >= RESOURCE_MAX {
            return WarEffortProgress::default();
        }
        if let Some(counter) = self.counters.get_mut(resource) {
            *counter = counter.saturating_add(count);
        }
        // This resource's group may have crossed a tier threshold; spawn its newly unlocked props.
        let spawned = self.change_war_effort_go_spawns(resource, None);
        let transition = if self.all_resources_met() {
            self.transition(AqPhase::TransportingResources);
            Some(self.phase)
        } else {
            None
        };
        WarEffortProgress {
            transition,
            spawned,
        }
    }

    /// The summed counter and required-max for a `(group, team)` caravan — the `< thresholds` of
    /// `GetResourceTier` key off this. upstream: `GetResourceCounterAndMax`.
    fn group_counter_and_max(&self, group: ResourceGroup, team: ResourceTeam) -> (u64, u64) {
        let mut counter = 0u64;
        let mut max = 0u64;
        for resource in group_resources(group, team) {
            counter += u64::from(self.counter(resource));
            max += u64::from(resource_total(resource));
        }
        (counter, max)
    }

    /// Spawns any caravan props for `resource`'s group/tier that are not yet spawned, recording
    /// them and returning the newly spawned ones for the driver to place. A `forced_tier` (used in
    /// Phase 2) overrides the gathering-progress tier. upstream: `ChangeWarEffortGoSpawns`.
    fn change_war_effort_go_spawns(
        &mut self,
        resource: usize,
        forced_tier: Option<u32>,
    ) -> Vec<CaravanGuid> {
        let (group, team) = resource_info(resource);
        let tier = forced_tier.unwrap_or_else(|| {
            let (counter, max) = self.group_counter_and_max(group, team);
            resource_tier(counter, max)
        });
        let mut spawned = Vec::new();
        for spawn in WAR_EFFORT_SPAWNS {
            if spawn.group == group
                && tier >= spawn.tier
                && self.spawned_db_guids.insert(spawn.db_guid)
            {
                spawned.push((spawn.db_guid, spawn.team));
            }
        }
        spawned
    }

    /// Re-derives the full caravan spawn set for the current phase (Phase 1 by gathering progress,
    /// Phase 2 by the stored tier), returning every prop to place. Called on load. upstream:
    /// `SpawnWarEffortGos`.
    pub fn spawn_war_effort_gos(&mut self) -> Vec<CaravanGuid> {
        if self.phase.ordinal() > AqPhase::TransportingResources.ordinal() {
            return Vec::new();
        }
        let forced = (self.phase == AqPhase::TransportingResources).then_some(self.phase2_tier);
        let mut spawned = Vec::new();
        for resource in 0..RESOURCE_MAX {
            spawned.extend(self.change_war_effort_go_spawns(resource, forced));
        }
        spawned
    }

    /// Shrinks the Phase-2 caravan to `remaining_days`: every spawned prop whose tier now exceeds
    /// the day count is despawned and forgotten. Returns the props to remove. upstream:
    /// `ChangeWarEffortPhase2Tier`.
    pub fn change_phase2_tier(&mut self, remaining_days: u32) -> Vec<CaravanGuid> {
        self.phase2_tier = remaining_days;
        let mut despawn = Vec::new();
        let stale: Vec<u32> = self
            .spawned_db_guids
            .iter()
            .copied()
            .filter(|&db_guid| {
                WAR_EFFORT_SPAWNS
                    .iter()
                    .any(|s| s.db_guid == db_guid && s.tier > remaining_days)
            })
            .collect();
        for db_guid in stale {
            if let Some(spawn) = WAR_EFFORT_SPAWNS.iter().find(|s| s.db_guid == db_guid) {
                despawn.push((db_guid, spawn.team));
            }
            self.spawned_db_guids.remove(&db_guid);
        }
        despawn
    }

    /// Whether every resource has reached its required total.
    fn all_resources_met(&self) -> bool {
        (0..RESOURCE_MAX).all(|i| self.counter(i) >= resource_total(i))
    }

    /// Moves to `new_phase`, arming the phase's countdown (5 days transporting, 10 hours of war;
    /// other phases wait on an external trigger). upstream: `HandleWarEffortPhaseTransition`.
    ///
    /// The transport phase also arms the caravan at its top tier, so the daily shrink in
    /// [`tick_phase2_caravan`](Self::tick_phase2_caravan) has tiers to shed. Upstream leaves
    /// `m_phase2Tier` at 0 here; fixed, see `UPSTREAM_BUGS.md` (the War Effort caravan never
    /// shrinks).
    pub fn transition(&mut self, new_phase: AqPhase) {
        self.phase = new_phase;
        if new_phase == AqPhase::TransportingResources {
            self.phase2_tier = PHASE2_TOP_TIER;
        }
        self.timer_ms = match new_phase {
            AqPhase::TransportingResources => 5 * DAY_MS,
            AqPhase::TenHourWar => 10 * HOUR_MS,
            _ => 0,
        };
    }

    /// Advances the countdown by `diff_ms`. When the transport or war timer elapses the event
    /// rolls to the next phase; returns that new phase so the caller fires its events. upstream:
    /// the `m_aqData.m_timer` arm of `WorldState::Update`.
    pub fn tick(&mut self, diff_ms: u64) -> Option<AqPhase> {
        if self.timer_ms == 0 {
            return None;
        }
        if self.timer_ms <= diff_ms {
            self.timer_ms = 0;
            self.transition(self.phase.next());
            Some(self.phase)
        } else {
            self.timer_ms -= diff_ms;
            None
        }
    }

    /// During Phase 2, shrinks the visible caravan one tier as days tick down. Returns the props to
    /// despawn (empty unless the day count just dropped below the stored tier).
    ///
    /// upstream: the Phase-2 arm of `WorldState::Update`:
    /// `remainingDays = m_timer % (DAY*IN_MS); if (remainingDays < m_phase2Tier) ChangeWarEffortPhase2Tier(remainingDays)`.
    /// Upstream's `%` yields the sub-day remainder in milliseconds, not a day count; this divides
    /// instead, see `UPSTREAM_BUGS.md` (the War Effort caravan never shrinks).
    pub fn tick_phase2_caravan(&mut self) -> Vec<CaravanGuid> {
        if self.phase != AqPhase::TransportingResources {
            return Vec::new();
        }
        let remaining_days = u32::try_from(self.timer_ms / DAY_MS).unwrap_or(u32::MAX);
        if remaining_days < self.phase2_tier {
            self.change_phase2_tier(remaining_days)
        } else {
            Vec::new()
        }
    }
}

// ───────────────────────────── Scourge Invasion ─────────────────────────────

/// Whether the Scourge Invasion is running. upstream: `SIState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SiState {
    /// The invasion is off. upstream: `STATE_0_DISABLED`.
    #[default]
    Disabled,
    /// The invasion is live. upstream: `STATE_1_ENABLED`.
    Enabled,
    /// A GM debug run. upstream: `STATE_2_DEBUG`.
    Debug,
}

impl SiState {
    /// The persisted ordinal. upstream: the `SIState` enum value.
    #[must_use]
    pub fn ordinal(self) -> u32 {
        match self {
            SiState::Disabled => 0,
            SiState::Enabled => 1,
            SiState::Debug => 2,
        }
    }

    /// The state for a persisted ordinal (out of range → `Disabled`).
    #[must_use]
    pub fn from_ordinal(value: u32) -> SiState {
        match value {
            1 => SiState::Enabled,
            2 => SiState::Debug,
            _ => SiState::Disabled,
        }
    }
}

/// What a [`ScourgeInvasion::set_invasion_state`] move implies for the world layer.
/// upstream: the three arms of `WorldState::SetScourgeInvasionState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiStateChange {
    /// The requested state was already in force — upstream returns before it saves, so nothing
    /// at all happens. upstream: `if (oldState == state) return;`.
    Unchanged,
    /// The invasion left `Disabled`: start the event and broadcast the readouts.
    /// upstream: `if (oldState == STATE_0_DISABLED) StartScourgeInvasion(true);`.
    Started,
    /// The invasion reached `Disabled`: stop the event and clear the readouts.
    /// upstream: `else if (state == STATE_0_DISABLED) StopScourgeInvasion();`.
    Stopped,
    /// `Enabled` ↔ `Debug`: only the stored state changed, but it must still be persisted.
    /// upstream: falling past both arms into `Save(SAVE_ID_SCOURGE_INVASION)`.
    StateOnly,
}

/// How many zones have been defended overall — the milestone the soul-revival reward and the
/// invasion's end key off. upstream: the `HandleDefendedZones` `m_battlesWon` thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefendedTier {
    /// Under 50 defended — no reward yet. upstream: `< 50`.
    None,
    /// 50–99 defended. upstream: `GAME_EVENT_SCOURGE_INVASION_50_INVASIONS`.
    Fifty,
    /// 100–149 defended. upstream: `GAME_EVENT_SCOURGE_INVASION_100_INVASIONS`.
    Hundred,
    /// 150+ defended — the invasion is won. upstream: `GAME_EVENT_SCOURGE_INVASION_150_INVASIONS`.
    HundredFifty,
}

/// The six zones the Scourge invades (the two capital attacks are tracked by timer only).
/// upstream: the `SI_REMAINING_*` order and the `InvasionZone` table.
pub const SI_INVASION_ZONE_MAX: usize = 6;
/// The eight per-zone timers (the six invasion zones plus Stormwind and Undercity). upstream:
/// `SI_TIMER_MAX`.
pub const SI_TIMER_MAX: usize = 8;

/// One invasion zone's fixed metadata. upstream: the `InvasionZone` ctor fields.
#[derive(Debug, Clone, Copy)]
pub struct InvasionZone {
    /// The `AreaTable` zone id. upstream: `zoneId`.
    pub zone_id: u32,
    /// The continent map the zone sits on. upstream: `map`.
    pub map: u32,
    /// How many necropolises spawn (and must be destroyed) per invasion. upstream: `necroAmount`.
    pub necro_amount: u32,
    /// Where the Mouth of Kel'Thuzad spawns to open the zone (x, y, z, orientation). upstream:
    /// `mouth[0]`.
    pub mouth: (f32, f32, f32, f32),
    /// The game event whose DB spawns this zone's invasion brings. upstream:
    /// `GAME_EVENT_SCOURGE_INVASION_<zone>`.
    pub event: u16,
}

/// The six invasion zones, in `SI_REMAINING_*` order. upstream: the `ScourgeInvasionData` ctor.
pub const INVASION_ZONES: [InvasionZone; SI_INVASION_ZONE_MAX] = [
    InvasionZone {
        zone_id: 16,
        map: 1,
        necro_amount: 2,
        mouth: (3273.75, -4276.98, 125.509, 5.445_43),
        event: 92,
    }, // Azshara
    InvasionZone {
        zone_id: 4,
        map: 0,
        necro_amount: 2,
        mouth: (-11429.3, -3327.82, 7.736_28, 1.0821),
        event: 93,
    }, // Blasted Lands
    InvasionZone {
        zone_id: 46,
        map: 0,
        necro_amount: 2,
        mouth: (-8229.53, -1118.11, 144.012, 6.178_46),
        event: 95,
    }, // Burning Steppes
    InvasionZone {
        zone_id: 139,
        map: 0,
        necro_amount: 2,
        mouth: (2014.55, -4934.52, 73.9846, 0.069_813_2),
        event: 94,
    }, // Eastern Plaguelands
    InvasionZone {
        zone_id: 440,
        map: 1,
        necro_amount: 3,
        mouth: (-8352.68, -3972.68, 10.0753, 2.146_75),
        event: 91,
    }, // Tanaris
    InvasionZone {
        zone_id: 618,
        map: 1,
        necro_amount: 3,
        mouth: (7736.56, -4033.75, 696.327, 5.515_24),
        event: 90,
    }, // Winterspring
];

/// The number of city attack points (Stormwind and Undercity). upstream: the two
/// `m_attackPoints` cities.
pub const SI_CITY_MAX: usize = 2;

/// One capital-city attack's fixed metadata: where a Pallid Horror is summoned to raid the city
/// and which necrotic crystal it leaves behind. upstream: the `CityAttack` ctor fields.
#[derive(Debug, Clone, Copy)]
pub struct CityAttack {
    /// The city's `AreaTable` zone id. upstream: `zoneId`.
    pub zone_id: u32,
    /// The continent map (both cities are on map 0). upstream: `map`.
    pub map: u32,
    /// Which [`SI_TIMER_MAX`] slot counts this city's attack down (6 = Stormwind, 7 = Undercity).
    pub timer_index: usize,
    /// The candidate Pallid spawn points (x, y, z, orientation); one is picked per attack.
    /// upstream: `pallid`.
    pub pallid_points: [(f32, f32, f32, f32); 2],
    /// The crystal the slain Pallid leaves for the city's daily quest. upstream:
    /// `SPELL_SUMMON_CRACKED_NECROTIC_CRYSTAL` (Stormwind) / `_FAINT_` (Undercity).
    pub crystal_spell: u32,
}

/// Stormwind and Undercity, indexed to their [`SI_TIMER_MAX`] slots (6 and 7). upstream: the
/// `ScourgeInvasionData` ctor's `m_attackPoints`.
pub const CITY_ATTACKS: [CityAttack; SI_CITY_MAX] = [
    CityAttack {
        zone_id: 1519,
        map: 0,
        timer_index: 6,
        pallid_points: [
            (-8578.15, 886.382, 87.3148, 0.586_275),
            (-8578.15, 886.382, 87.3148, 0.586_275),
        ],
        crystal_spell: 28_424,
    }, // Stormwind City
    CityAttack {
        zone_id: 1497,
        map: 0,
        timer_index: 7,
        pallid_points: [
            (1595.87, 440.539, -46.3349, 2.282_07),
            (1659.2, 265.988, -62.1788, 3.642_83),
        ],
        crystal_spell: 28_699,
    }, // Undercity
];

/// The Scourge Invasion state: whether it runs, the per-zone attack countdowns, how many
/// necropolises remain in each invaded zone, the running tally of defended zones, and which
/// zone was hit last. Pure bookkeeping — the world layer drives the timers, spawns the
/// necropolises, and fires the milestone game events. upstream: `ScourgeInvasionData`.
#[derive(Debug, Clone)]
pub struct ScourgeInvasion {
    state: SiState,
    /// Per-zone attack countdowns in ms (0 = not pending). upstream: `m_timers`.
    timers_ms: [u64; SI_TIMER_MAX],
    /// Necropolises left to destroy in each invasion zone. upstream: `m_remaining`.
    remaining: [u32; SI_INVASION_ZONE_MAX],
    /// Total zones defended across the event. upstream: `m_battlesWon`.
    battles_won: u32,
    /// The last zone attacked (so the picker avoids repeats). upstream: `m_lastAttackZone`.
    last_attack_zone: u32,
}

impl Default for ScourgeInvasion {
    fn default() -> Self {
        ScourgeInvasion {
            state: SiState::Disabled,
            timers_ms: [0; SI_TIMER_MAX],
            remaining: [0; SI_INVASION_ZONE_MAX],
            battles_won: 0,
            last_attack_zone: 0,
        }
    }
}

impl ScourgeInvasion {
    /// Whether the invasion is running. upstream: `GetScourgeInvasionState`.
    #[must_use]
    pub fn state(&self) -> SiState {
        self.state
    }

    /// Sets the invasion state. upstream: `SetScourgeInvasionState`.
    pub fn set_state(&mut self, state: SiState) {
        self.state = state;
    }

    /// Moves the invasion to `state`, telling the caller what world-side work the move implies.
    /// A move to the same state changes nothing at all (upstream returns before it even saves);
    /// leaving `Disabled` starts the invasion, reaching `Disabled` stops it, and the
    /// `Enabled` ↔ `Debug` move only re-labels the state.
    ///
    /// The per-zone attack countdowns are armed only for `Enabled`: upstream's
    /// `StartScourgeInvasion` gates its whole `OnEnable` loop (and the two city-attack checks) on
    /// `m_state == STATE_1_ENABLED`, so a debug run starts the game event and broadcasts the
    /// readouts without scheduling anything. upstream: `WorldState::SetScourgeInvasionState`.
    pub fn set_invasion_state(&mut self, state: SiState) -> SiStateChange {
        let old = self.state;
        if old == state {
            return SiStateChange::Unchanged;
        }
        self.state = state;
        if old == SiState::Disabled {
            if state == SiState::Enabled {
                self.arm_attack_timers();
            }
            SiStateChange::Started
        } else if state == SiState::Disabled {
            self.clear_attack_state();
            SiStateChange::Stopped
        } else {
            SiStateChange::StateOnly
        }
    }

    /// Arms every attack countdown — the six invasion zones and the two capital cities —
    /// staggered so they don't all light up on the same tick. upstream: the per-zone `OnEnable`
    /// (and `StartNewCityAttackIfTime`) loop of `StartScourgeInvasion`.
    fn arm_attack_timers(&mut self) {
        for timer in 0..SI_TIMER_MAX {
            let stagger = (u64::try_from(timer).unwrap_or(0) + 1) * 5 * 60 * 1000;
            self.set_timer(timer, stagger);
        }
    }

    /// Drops every attack countdown and standing necropolis count. upstream: `StopScourgeInvasion`.
    fn clear_attack_state(&mut self) {
        self.timers_ms = [0; SI_TIMER_MAX];
        self.remaining = [0; SI_INVASION_ZONE_MAX];
    }

    /// Enables the invasion and arms every attack countdown — the six invasion zones and the two
    /// capital cities — staggered so they don't all light up on the same tick. upstream:
    /// `StartScourgeInvasion`.
    pub fn enable(&mut self) {
        self.state = SiState::Enabled;
        self.arm_attack_timers();
    }

    /// Disables the invasion, clearing the attack timers and any standing necropolis counts.
    /// upstream: `StopScourgeInvasion`.
    pub fn disable(&mut self) {
        self.state = SiState::Disabled;
        self.clear_attack_state();
    }

    /// Total zones defended so far. upstream: `GetActiveBattles` / `m_battlesWon`.
    #[must_use]
    pub fn battles_won(&self) -> u32 {
        self.battles_won
    }

    /// Adds a SIGNED `count` to the defended tally — the GM leaf passes `ExtractInt32`, so a
    /// negative delta is legal and subtracts. Upstream's `m_battlesWon` is a `uint32` and the
    /// statement is a bare `m_battlesWon += count`, so a delta that would take the tally below
    /// zero wraps to just under 2^32 rather than clamping; that is reproduced here.
    /// upstream: `WorldState::AddBattlesWon`.
    pub fn add_battles_won(&mut self, count: i32) {
        self.battles_won = self.battles_won.wrapping_add(count.cast_unsigned());
    }

    /// The defended-zones milestone for the current tally. upstream: `HandleDefendedZones`.
    #[must_use]
    pub fn defended_tier(&self) -> DefendedTier {
        match self.battles_won {
            0..=49 => DefendedTier::None,
            50..=99 => DefendedTier::Fifty,
            100..=149 => DefendedTier::Hundred,
            _ => DefendedTier::HundredFifty,
        }
    }

    /// The last zone attacked. upstream: `GetLastAttackZone`.
    #[must_use]
    pub fn last_attack_zone(&self) -> u32 {
        self.last_attack_zone
    }

    /// Records the zone just attacked. upstream: `SetLastAttackZone`.
    pub fn set_last_attack_zone(&mut self, zone_id: u32) {
        self.last_attack_zone = zone_id;
    }

    /// Necropolises left to destroy in invasion-zone `index` (0 if out of range). upstream:
    /// `m_remaining`.
    #[must_use]
    pub fn remaining(&self, index: usize) -> u32 {
        self.remaining.get(index).copied().unwrap_or(0)
    }

    /// The Scourge Invasion world-state UI counters: per-zone "under attack" on/off flags, the
    /// necropolis counts, and the total-victories tally. The same set is sent in the INIT packet
    /// and pushed on every broadcast tick. upstream: the body of `BroadcastSIWorldstates` /
    /// `FillInitialWorldStates` (SI arm).
    #[must_use]
    pub fn world_state_entries(&self) -> Vec<WorldStateEntry> {
        let mut states = Vec::with_capacity(SI_INVASION_ZONE_MAX * 2 + 1);
        // Zone icons: 1 while at least one necropolis stands.
        for (index, &id) in SI_ZONE_ICON_WORLDSTATES.iter().enumerate() {
            states.push((id, u32::from(self.remaining(index) > 0)));
        }
        states.push((SI_BATTLES_WON_WORLDSTATE, self.battles_won));
        // Necropolis counts.
        for (index, &id) in SI_NECROPOLIS_WORLDSTATES.iter().enumerate() {
            states.push((id, self.remaining(index)));
        }
        states
    }

    /// Sets the necropolis count for invasion-zone `index` (a fresh invasion arms it; a
    /// destroyed necropolis decrements it). upstream: `SetSIRemaining`.
    pub fn set_remaining(&mut self, index: usize, count: u32) {
        if let Some(slot) = self.remaining.get_mut(index) {
            *slot = count;
        }
    }

    /// Rebuilds the state from a persisted snapshot. upstream: the `SAVE_ID_SCOURGE_INVASION`
    /// load arm.
    #[must_use]
    pub fn restore(
        state: SiState,
        battles_won: u32,
        last_attack_zone: u32,
        remaining: &[u32],
    ) -> Self {
        let mut stored = [0; SI_INVASION_ZONE_MAX];
        for (slot, &value) in stored.iter_mut().zip(remaining) {
            *slot = value;
        }
        ScourgeInvasion {
            state,
            timers_ms: [0; SI_TIMER_MAX],
            remaining: stored,
            battles_won,
            last_attack_zone,
        }
    }

    /// The per-zone necropolis counts, for persistence. upstream: `m_remaining`.
    #[must_use]
    pub fn remaining_counts(&self) -> &[u32; SI_INVASION_ZONE_MAX] {
        &self.remaining
    }

    /// A zone's pending-attack countdown in ms (0 = none pending). upstream: `m_timers`.
    #[must_use]
    pub fn timer(&self, zone: usize) -> u64 {
        self.timers_ms.get(zone).copied().unwrap_or(0)
    }

    /// Arms a zone's attack countdown. upstream: setting `m_timers[zone]`.
    pub fn set_timer(&mut self, zone: usize, ms: u64) {
        if let Some(slot) = self.timers_ms.get_mut(zone) {
            *slot = ms;
        }
    }

    /// How many invasion zones are currently active (have necropolises standing). upstream:
    /// `GetActiveZones`.
    #[must_use]
    pub fn active_zones(&self) -> usize {
        self.remaining.iter().filter(|&&n| n > 0).count()
    }

    /// The zones with necropolises still standing — those a restart must resume (re-summon their
    /// Mouth of Kel'Thuzad without re-arming the count). upstream: the `GetSIRemaining > 0` arm of
    /// `OnEnable` → `ResumeInvasion`.
    #[must_use]
    pub fn zones_to_resume(&self) -> Vec<InvasionZone> {
        INVASION_ZONES
            .iter()
            .enumerate()
            .filter(|&(index, _)| self.remaining(index) > 0)
            .map(|(_, zone)| *zone)
            .collect()
    }

    /// Whether an invasion may open in zone `index` now: it isn't already active, it isn't the
    /// zone hit last (no immediate repeats), and the "one zone at a time once we've won" rule
    /// holds. upstream: the guards atop `StartNewInvasion`.
    #[must_use]
    pub fn can_start_invasion(&self, index: usize) -> bool {
        let Some(zone) = INVASION_ZONES.get(index) else {
            return false;
        };
        self.remaining(index) == 0
            && zone.zone_id != self.last_attack_zone
            && !(self.active_zones() > 1 && self.battles_won > 0)
    }

    /// Opens an invasion in zone `index` (arming its necropolis count), returning where the Mouth
    /// of Kel'Thuzad should be summoned — or `None` if the guards reject it. The caller performs
    /// the actual spawn. The "last attack zone" is recorded only when the zone is *cleared* (see
    /// [`necropolis_destroyed`](Self::necropolis_destroyed)), matching upstream's `SetLastAttackZone`
    /// in `HandleActiveZone`. upstream: `StartNewInvasion`.
    pub fn start_invasion(&mut self, index: usize) -> Option<InvasionZone> {
        if !self.can_start_invasion(index) {
            return None;
        }
        let zone = *INVASION_ZONES.get(index)?;
        self.set_remaining(index, zone.necro_amount);
        Some(zone)
    }

    /// Records a destroyed necropolis in zone `index`: decrements its count and, when the last
    /// one falls, banks the victory, marks this zone as the most recently *defeated* one (the
    /// rotation's no-immediate-repeat key), and reports the new defended tier (the zone is
    /// cleared). upstream: the necropolis-death `SetSIRemaining` plus `HandleActiveZone`'s
    /// `AddBattlesWon` + `SetLastAttackZone` (combined — we credit the win as the final necropolis
    /// dies rather than on the next tick).
    pub fn necropolis_destroyed(&mut self, index: usize) -> Option<DefendedTier> {
        let remaining = self.remaining(index);
        if remaining == 0 {
            return None;
        }
        self.set_remaining(index, remaining - 1);
        if remaining - 1 == 0 {
            self.battles_won = self.battles_won.saturating_add(1);
            if let Some(zone) = INVASION_ZONES.get(index) {
                self.last_attack_zone = zone.zone_id;
            }
            Some(self.defended_tier())
        } else {
            None
        }
    }

    /// Advances every armed zone timer by `diff_ms`, returning the zones whose countdown just
    /// elapsed (the driver launches an attack there). upstream: the `m_timers` arm of the SI
    /// `WorldState::Update`.
    pub fn tick_timers(&mut self, diff_ms: u64) -> Vec<usize> {
        let mut fired = Vec::new();
        for (zone, timer) in self.timers_ms.iter_mut().enumerate() {
            if *timer == 0 {
                continue;
            }
            if *timer <= diff_ms {
                *timer = 0;
                fired.push(zone);
            } else {
                *timer -= diff_ms;
            }
        }
        fired
    }
}

// ───────────────────────────── Emerald Dream dragons ─────────────────────────────

/// The four Emerald Dream world dragons, in death-bit order — the bit a dragon occupies in the
/// dead mask is `entry - EMERALD_DRAGON_ENTRIES[0]` (Ysondre 0, Lethon 1, Emeriss 2, Taerar 3).
/// upstream: the `EmeraldDragons` enum (`NPC_YSONDRE`/`_LETHON`/`_EMERISS`/`_TAERAR`).
pub const EMERALD_DRAGON_ENTRIES: [u32; 4] = [14_887, 14_888, 14_889, 14_890];

/// The number of fixed roam points the dragons rotate through. upstream: the four
/// `emeraldDragonSpawns` rows.
pub const EMERALD_SPAWN_MAX: usize = 4;

/// All four dragons recorded dead — the trigger to arm the respawn timer and, when it elapses,
/// roll a fresh rotation. upstream: `m_emeraldDragonsState == 0xF`.
const EMERALD_ALL_DEAD: u8 = 0xF;

/// The delay before a fresh rotation respawns once all four dragons are dead. upstream:
/// `30 * HOUR * IN_MILLISECONDS`.
const EMERALD_RESPAWN_MS: u64 = 30 * HOUR_MS;

/// One emerald-dragon roam point: the continent map, world coordinates, and the
/// `creature_movement_template` path the summoned dragon walks (`0` = stand still — only the first
/// point patrols). upstream: an `emeraldDragonSpawns` row paired with its `pathIds` entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmeraldSpawn {
    /// The continent map the point sits on. upstream: the map argument of `DoForAllMapsWithMapId`.
    pub map: u32,
    /// upstream: `emeraldDragonSpawns[i][0]`.
    pub x: f32,
    /// upstream: `emeraldDragonSpawns[i][1]`.
    pub y: f32,
    /// upstream: `emeraldDragonSpawns[i][2]`.
    pub z: f32,
    /// upstream: `emeraldDragonSpawns[i][3]`.
    pub o: f32,
    /// The waypoint path the dragon walks on arrival (`0` = none). upstream: `pathIds[i]`.
    pub path_id: u32,
}

/// The four fixed roam points, in `chosen_positions` order: points 0–1 on the Eastern Kingdoms
/// (map 0), 2–3 on Kalimdor (map 1). Only point 0 (Duskwood) walks a patrol path. upstream:
/// `emeraldDragonSpawns` + `pathIds`.
pub const EMERALD_DRAGON_SPAWNS: [EmeraldSpawn; EMERALD_SPAWN_MAX] = [
    EmeraldSpawn {
        map: 0,
        x: -10_428.8,
        y: -392.176,
        z: 43.7411,
        o: 0.932_375,
        path_id: 1,
    },
    EmeraldSpawn {
        map: 0,
        x: 852.873,
        y: -3978.85,
        z: 145.916,
        o: 3.40339,
        path_id: 0,
    },
    EmeraldSpawn {
        map: 1,
        x: -2872.66,
        y: 1884.25,
        z: 52.7336,
        o: 2.6529,
        path_id: 0,
    },
    EmeraldSpawn {
        map: 1,
        x: 3301.05,
        y: -3732.57,
        z: 173.544,
        o: 2.9147,
        path_id: 0,
    },
];

/// One dragon to (re)summon: its template `entry` at the roam point `spawn`. upstream: a
/// `SummonCreature(chosenPositions[i], emeraldDragonSpawns[i], …, pathIds[i])` call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmeraldRespawn {
    /// The dragon template entry to summon.
    pub entry: u32,
    /// Where to summon it (and the path it then walks).
    pub spawn: EmeraldSpawn,
}

/// The Emerald Dream world dragons' shared rotation: which of the four are dead, the respawn
/// countdown that arms once all four fall, and which dragon entry occupies each roam point. Pure
/// bookkeeping — the world layer drives [`tick`](Self::tick), rolls the rotation under its RNG,
/// persists the state, and summons the dragons. upstream: the `m_emeraldDragons*` members of
/// `WorldState`.
#[derive(Debug, Clone)]
pub struct EmeraldDragons {
    /// Bit `entry - YSONDRE` set = that dragon is dead. Defaults to [`EMERALD_ALL_DEAD`] so a
    /// pristine server's first spawn rolls a fresh rotation and brings all four up. upstream:
    /// `m_emeraldDragonsState` (constructed `0xF`).
    state: u8,
    /// The respawn countdown in ms (`0` = not running). upstream: `m_emeraldDragonsTimer`.
    timer_ms: u64,
    /// Which dragon entry occupies each roam point (`0` = not yet rolled). upstream:
    /// `m_emeraldDragonsChosenPositions`.
    chosen_positions: [u32; EMERALD_SPAWN_MAX],
}

impl Default for EmeraldDragons {
    fn default() -> Self {
        EmeraldDragons {
            state: EMERALD_ALL_DEAD,
            timer_ms: 0,
            chosen_positions: [0; EMERALD_SPAWN_MAX],
        }
    }
}

impl EmeraldDragons {
    /// The dead-state bitmask (for persistence). upstream: `m_emeraldDragonsState`.
    #[must_use]
    pub fn state(&self) -> u8 {
        self.state
    }

    /// The respawn countdown in ms (for persistence). upstream: `m_emeraldDragonsTimer`.
    #[must_use]
    pub fn timer_ms(&self) -> u64 {
        self.timer_ms
    }

    /// The chosen entry at each roam point (for persistence). upstream:
    /// `m_emeraldDragonsChosenPositions`.
    #[must_use]
    pub fn chosen_positions(&self) -> &[u32; EMERALD_SPAWN_MAX] {
        &self.chosen_positions
    }

    /// Rebuilds the state from a persisted snapshot (missing chosen positions default to 0).
    /// upstream: the `SAVE_ID_EMERALD_DRAGONS` load arm.
    #[must_use]
    pub fn restore(state: u8, timer_ms: u64, chosen_positions: &[u32]) -> Self {
        let mut stored = [0; EMERALD_SPAWN_MAX];
        for (slot, &value) in stored.iter_mut().zip(chosen_positions) {
            *slot = value;
        }
        EmeraldDragons {
            state,
            timer_ms,
            chosen_positions: stored,
        }
    }

    /// The death bit a dragon `entry` occupies, or `None` if it is not one of the four.
    fn bit_of(entry: u32) -> Option<u8> {
        let base = EMERALD_DRAGON_ENTRIES.first().copied()?;
        let index = usize::try_from(entry.checked_sub(base)?).ok()?;
        (index < EMERALD_SPAWN_MAX).then(|| 1u8 << index)
    }

    /// Whether dragon `entry` should currently stand in the world (its death bit is clear).
    /// upstream: `WorldState::IsDragonSpawned`.
    #[must_use]
    pub fn is_alive(&self, entry: u32) -> bool {
        Self::bit_of(entry).is_some_and(|bit| self.state & bit == 0)
    }

    /// Records a dragon's death. Once the fourth falls, arms the 30-hour respawn countdown.
    /// upstream: the `CUSTOM_EVENT_*_DIED` arm of `WorldState::HandleExternalEvent`.
    pub fn record_death(&mut self, entry: u32) {
        let Some(bit) = Self::bit_of(entry) else {
            return;
        };
        self.state |= bit;
        if self.state == EMERALD_ALL_DEAD {
            self.timer_ms = EMERALD_RESPAWN_MS;
        }
    }

    /// Advances the respawn countdown by `diff_ms`, returning `true` on the tick it elapses (when
    /// the caller rolls a fresh rotation and respawns all four). upstream: the
    /// `m_emeraldDragonsTimer` arm of `WorldState::Update`.
    pub fn tick(&mut self, diff_ms: u64) -> bool {
        if self.timer_ms == 0 {
            return false;
        }
        if self.timer_ms <= diff_ms {
            self.timer_ms = 0;
            true
        } else {
            self.timer_ms -= diff_ms;
            false
        }
    }

    /// Rolls a fresh rotation when all four dragons are dead: assigns each roam point a distinct
    /// dragon entry (a shrinking-pool shuffle driven by `rand_range(i)` = `urand(0, i)`) and marks
    /// every dragon alive. A no-op unless all four are dead — so it both starts a pristine server
    /// and respawns once the timer elapses, leaving a partially-cleared rotation untouched.
    /// upstream: the `m_emeraldDragonsState == 0xF` block of `WorldState::RespawnEmeraldDragons`.
    pub fn roll_rotation_if_all_dead(&mut self, mut rand_range: impl FnMut(u32) -> u32) {
        if self.state != EMERALD_ALL_DEAD {
            return;
        }
        let mut ids = EMERALD_DRAGON_ENTRIES.to_vec();
        let mut chosen = [0u32; EMERALD_SPAWN_MAX];
        // Each point pulls a random survivor from the shrinking pool (`urand(0, pool_max)`); the
        // last point takes whoever remains. upstream: the `for (i = 3; i > 0; --i)` shuffle.
        for slot in &mut chosen {
            let Some(pool_max) = ids.len().checked_sub(1) else {
                break;
            };
            if pool_max == 0 {
                *slot = ids.first().copied().unwrap_or(0);
                break;
            }
            let upper = u32::try_from(pool_max).unwrap_or(0);
            let pick = usize::try_from(rand_range(upper))
                .unwrap_or(0)
                .min(pool_max);
            *slot = ids.remove(pick);
        }
        self.chosen_positions = chosen;
        self.state = 0;
    }

    /// The dragons to (re)summon now: each roam point whose assigned dragon is currently alive.
    /// upstream: the `IsDragonSpawned(chosenPositions[i])` summon guards of
    /// `WorldState::RespawnEmeraldDragons`.
    #[must_use]
    pub fn spawn_orders(&self) -> Vec<EmeraldRespawn> {
        let mut orders = Vec::new();
        for (point, &entry) in self.chosen_positions.iter().enumerate() {
            if entry != 0
                && self.is_alive(entry)
                && let Some(&spawn) = EMERALD_DRAGON_SPAWNS.get(point)
            {
                orders.push(EmeraldRespawn { entry, spawn });
            }
        }
        orders
    }
}

/// The world-state id → human-readable name table (`worldstate_name`), a GM/debug diagnostic that
/// labels the otherwise-opaque numeric world-state variables (e.g. `2264 → "Silithus, Hive'Ashi …"`).
/// Loaded once at startup and read-only thereafter; inert until a GM command consumes it. upstream:
/// `ObjectMgr::m_worldStateNames` (`ObjectMgr::LoadWorldStateNames`).
#[derive(Debug, Clone, Default)]
pub struct WorldStateNames {
    names: std::collections::HashMap<i32, String>,
}

impl WorldStateNames {
    /// Loads the `worldstate_name` reference table. Unlike the plugin-extendable content tables, the
    /// world-state name catalog is fixed 1.12 reference data (no `plugins.worldstate_name` mirror), so
    /// there is no UNION. upstream: `ObjectMgr::LoadWorldStateNames` (`SELECT Id, Name FROM
    /// worldstate_name`).
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    pub async fn load(pool: &db::PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!("SELECT id, name FROM vanilla.worldstate_name")
            .fetch_all(pool)
            .await?;
        let names = rows.into_iter().map(|row| (row.id, row.name)).collect();
        Ok(Self { names })
    }

    /// The diagnostic name of world-state `id`, if one is registered. upstream:
    /// `ObjectMgr::GetWorldStateName`.
    #[must_use]
    pub fn get(&self, id: i32) -> Option<&str> {
        self.names.get(&id).map(String::as_str)
    }

    /// Whether world-state `id` has a registered name (used to validate `CONDITION_WORLD_STATE`).
    /// upstream: `ObjectMgr::HasWorldStateName`.
    #[must_use]
    pub fn contains(&self, id: i32) -> bool {
        self.names.contains_key(&id)
    }

    /// How many named world states are loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Whether the table is empty (no names loaded).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A War Effort sitting one resource short of completion in the gathering phase.
    fn nearly_complete() -> AhnQiraj {
        let mut aq = AhnQiraj::default();
        aq.transition(AqPhase::GatheringResources);
        // Fill every resource to its total except the last Horde copy.
        for i in 0..RESOURCE_MAX {
            if i != RESOURCE_MAX - 1 {
                aq.add_progress(i, resource_total(i));
            }
        }
        aq
    }

    /// `CONDITION_WORLD_SCRIPT` reads the War Effort and Scourge Invasion state: 2113 is the
    /// days-left countdown, a resource's `_NOW` id is "all of it collected", and a zone-icon id is
    /// "that zone is under attack".
    ///
    /// Two `UPSTREAM_BUGS.md` (War Effort "collected" conditions read the wrong counter and turn
    /// false once over-delivered) fixes are pinned too: Horde Runecloth (2089) is judged on the
    /// Horde counter, not the Alliance copy's, and an over-delivered resource stays collected.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::IsConditionFulfilled` (:408)
    #[test]
    fn world_script_conditions_read_the_war_effort_and_the_invasion() {
        // Arrange — copper (ally, 1997) over-delivered, Horde runecloth (2089) short while the
        // Alliance copy (2088) is full, four days left, Tanaris (2263) with necropolises standing.
        let mut counters = [0_u32; RESOURCE_MAX];
        counters[20] = 45_001;
        counters[24] = 200_000;
        counters[29] = 10;
        let state = WorldState {
            ahn_qiraj: AhnQiraj::restore(
                AqPhase::TransportingResources,
                3 * DAY_MS + 5,
                0,
                &counters,
                0,
            ),
            scourge_invasion: ScourgeInvasion::restore(SiState::Enabled, 0, 0, &[0, 0, 0, 0, 3, 0]),
            ..WorldState::default()
        };

        // Act + Assert.
        assert!(
            state.is_condition_fulfilled(2113, 4),
            "four whole days left"
        );
        assert!(!state.is_condition_fulfilled(2113, 0));
        assert!(
            state.is_condition_fulfilled(1997, 0),
            "over-delivered copper"
        );
        assert!(state.is_condition_fulfilled(2088, 0), "alliance runecloth");
        assert!(
            !state.is_condition_fulfilled(2089, 0),
            "horde runecloth reads its own counter"
        );
        assert!(!state.is_condition_fulfilled(2021, 0), "no peacebloom");
        assert!(
            state.is_condition_fulfilled(2263, 0),
            "Tanaris under attack"
        );
        assert!(
            !state.is_condition_fulfilled(2259, 0),
            "Winterspring is not"
        );
        assert!(!state.is_condition_fulfilled(9999, 0), "unknown id");
    }

    #[test]
    fn worldstate_names_resolves_known_ids_and_reports_unknown() {
        // Arrange: a catalog with one named world state.
        let names = WorldStateNames {
            names: [(2264, "Silithus, Hive'Ashi".to_owned())]
                .into_iter()
                .collect(),
        };

        // Act / Assert
        assert_eq!(names.get(2264), Some("Silithus, Hive'Ashi"));
        assert!(names.contains(2264));
        assert_eq!(names.get(9999), None);
        assert!(!names.contains(9999));
        assert_eq!(names.len(), 1);
        assert!(!names.is_empty());
    }

    #[test]
    fn progress_only_counts_while_gathering() {
        // Arrange
        let mut aq = AhnQiraj::default(); // Disabled

        // Act
        let progress = aq.add_progress(0, 100);

        // Assert
        assert_eq!(
            progress.transition, None,
            "a disabled event ignores turn-ins"
        );
        assert!(progress.spawned.is_empty());
        assert_eq!(aq.counter(0), 0);
    }

    #[test]
    fn completing_the_last_resource_starts_the_transport_countdown() {
        // Arrange
        let mut aq = nearly_complete();
        let last = RESOURCE_MAX - 1;

        // Act
        let progress = aq.add_progress(last, resource_total(last));

        // Assert
        assert_eq!(progress.transition, Some(AqPhase::TransportingResources));
        assert_eq!(aq.phase(), AqPhase::TransportingResources);
        // The client readout floors-plus-one, so a fresh five-day timer shows six.
        assert_eq!(
            aq.days_remaining(),
            6,
            "the five-day transport timer is armed"
        );
    }

    #[test]
    fn a_partial_turn_in_does_not_transition() {
        // Arrange
        let mut aq = nearly_complete();
        let last = RESOURCE_MAX - 1;

        // Act: one short of the total.
        let progress = aq.add_progress(last, resource_total(last) - 1);

        // Assert
        assert_eq!(progress.transition, None);
        assert_eq!(aq.phase(), AqPhase::GatheringResources);
    }

    #[test]
    fn horde_copies_are_checked_against_the_alliance_total() {
        // The last 5 resources (Horde copies) must each independently reach the shared total.
        let horde_copy = RESOURCE_MAX - 1;
        let alliance_source = horde_copy - 5;
        assert_eq!(resource_total(horde_copy), resource_total(alliance_source));
        assert_eq!(
            Some(resource_total(horde_copy)),
            RESOURCE_TOTALS.get(alliance_source).copied()
        );
    }

    #[test]
    fn the_transport_timer_rolls_into_gong_time() {
        // Arrange
        let mut aq = AhnQiraj::default();
        aq.transition(AqPhase::TransportingResources);

        // Act: let the five days elapse.
        let rolled = aq.tick(5 * DAY_MS);

        // Assert
        assert_eq!(rolled, Some(AqPhase::GongTime));
        assert_eq!(aq.phase(), AqPhase::GongTime);
    }

    #[test]
    fn the_war_timer_rolls_into_done() {
        // Arrange
        let mut aq = AhnQiraj::default();
        aq.transition(AqPhase::TenHourWar);

        // Act
        let rolled = aq.tick(10 * HOUR_MS);

        // Assert
        assert_eq!(rolled, Some(AqPhase::Done));
        assert_eq!(aq.phase(), AqPhase::Done);
    }

    #[test]
    fn a_tick_short_of_the_deadline_only_counts_down() {
        // Arrange
        let mut aq = AhnQiraj::default();
        aq.transition(AqPhase::TransportingResources);

        // Act
        let rolled = aq.tick(DAY_MS);

        // Assert
        assert_eq!(rolled, None);
        assert_eq!(
            aq.days_remaining(),
            5,
            "four days and change remain (floored, plus one)"
        );
    }

    #[test]
    fn restore_round_trips_the_persisted_fields() {
        // Arrange: a mid-event state to snapshot and rebuild.
        let mut original = AhnQiraj::default();
        original.transition(AqPhase::TransportingResources);
        original.set_boss_killed(SilithusBoss::Zora);
        let counters: Vec<u32> = (0..RESOURCE_MAX)
            .map(|i| u32::try_from(i).unwrap_or(0) * 7)
            .collect();

        // Act: restore from the snapshot accessors.
        let restored = AhnQiraj::restore(
            original.phase(),
            original.timer_ms(),
            original.killed_bosses(),
            &counters,
            original.phase2_tier(),
        );

        // Assert
        assert_eq!(restored.phase(), AqPhase::TransportingResources);
        assert_eq!(restored.timer_ms(), original.timer_ms());
        assert!(restored.is_boss_killed(SilithusBoss::Zora));
        assert_eq!(
            Some(restored.counter(RESOURCE_MAX - 1)),
            counters.last().copied()
        );
    }

    /// `SetScourgeInvasionState` has four distinguishable outcomes, and only two of them are the
    /// on/off pair `.scourge` exposes. A no-op move returns before it even saves; leaving
    /// `Disabled` starts; reaching `Disabled` stops; and `Enabled` ↔ `Debug` changes nothing but
    /// the label. `Debug` also arms no attack countdowns, because `StartScourgeInvasion` gates its
    /// whole `OnEnable` loop on `m_state == STATE_1_ENABLED`.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::SetScourgeInvasionState`
    /// (:1016) + `StartScourgeInvasion` (:1030)
    #[test]
    fn the_invasion_state_move_distinguishes_start_stop_relabel_and_no_op() {
        // Arrange
        let mut si = ScourgeInvasion::default();

        // Act / Assert — a move to the state already in force does nothing at all.
        assert_eq!(
            si.set_invasion_state(SiState::Disabled),
            SiStateChange::Unchanged
        );

        // Leaving Disabled for Enabled starts and arms every countdown.
        assert_eq!(
            si.set_invasion_state(SiState::Enabled),
            SiStateChange::Started
        );
        assert_eq!(si.state(), SiState::Enabled);
        assert!(
            (0..SI_TIMER_MAX).all(|timer| si.timer(timer) > 0),
            "STATE_1_ENABLED runs the per-zone OnEnable loop"
        );

        // Enabled -> Debug is neither a start nor a stop: only the stored state moves.
        assert_eq!(
            si.set_invasion_state(SiState::Debug),
            SiStateChange::StateOnly
        );
        assert_eq!(si.state(), SiState::Debug);
        assert!(
            (0..SI_TIMER_MAX).all(|timer| si.timer(timer) > 0),
            "a relabel touches no timer"
        );

        // Reaching Disabled stops and clears.
        si.set_remaining(0, 2);
        assert_eq!(
            si.set_invasion_state(SiState::Disabled),
            SiStateChange::Stopped
        );
        assert!((0..SI_TIMER_MAX).all(|timer| si.timer(timer) == 0));
        assert_eq!(si.remaining(0), 0);

        // Disabled -> Debug still starts, but arms nothing: the OnEnable loop is ENABLED-only.
        assert_eq!(
            si.set_invasion_state(SiState::Debug),
            SiStateChange::Started
        );
        assert_eq!(si.state(), SiState::Debug);
        assert!(
            (0..SI_TIMER_MAX).all(|timer| si.timer(timer) == 0),
            "STATE_2_DEBUG schedules no attack"
        );
    }

    /// `GetAQPrintout` is `"Phase: " + phase + " Timer: " + timer + "\nValues:"` followed by a
    /// space and each of the thirty counters — two `SendSysMessage` lines, and the timer is
    /// milliseconds printed raw (not days, not seconds).
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::GetAQPrintout` (:990)
    #[test]
    fn the_aq_printout_is_two_lines_with_a_raw_millisecond_timer() {
        // Arrange — the ten-hour war with its own timer and a couple of counters.
        let mut counters = [0_u32; RESOURCE_MAX];
        counters[1] = 12;
        counters[RESOURCE_MAX - 1] = 34;
        let aq = AhnQiraj::restore(AqPhase::TenHourWar, 36_000_000, 0, &counters, 0);

        // Act
        let [header, values] = aq.printout();

        // Assert
        assert_eq!(header, "Phase: 4 Timer: 36000000");
        assert_eq!(
            values,
            "Values: 0 12 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 34"
        );
        assert_eq!(
            values.split(' ').count(),
            RESOURCE_MAX + 1,
            "every counter is printed, `Values:` included"
        );
    }

    #[test]
    fn defended_tier_steps_at_the_invasion_milestones() {
        // Arrange
        let mut si = ScourgeInvasion::default();
        assert_eq!(si.defended_tier(), DefendedTier::None);

        // Act / Assert across the thresholds.
        si.add_battles_won(50);
        assert_eq!(si.defended_tier(), DefendedTier::Fifty);
        si.add_battles_won(50);
        assert_eq!(si.defended_tier(), DefendedTier::Hundred);
        si.add_battles_won(50);
        assert_eq!(si.defended_tier(), DefendedTier::HundredFifty, "150 = won");
    }

    #[test]
    fn an_invasion_arms_three_necropolises_and_clears_for_a_victory() {
        // Arrange: open Tanaris (index 4 — three necropolises).
        let mut si = ScourgeInvasion::default();
        let tanaris = 4;
        let zone = si.start_invasion(tanaris).expect("the invasion opens");

        // Assert it armed and pointed the Mouth at Tanaris. The last-attack-zone is recorded on
        // CLEAR, not at spawn (upstream `SetLastAttackZone` in `HandleActiveZone`).
        assert_eq!(zone.zone_id, 440);
        assert_eq!(si.remaining(tanaris), 3);
        assert_eq!(si.last_attack_zone(), 0, "not yet cleared");

        // Act: destroy them one at a time; only the last banks the victory.
        assert_eq!(si.necropolis_destroyed(tanaris), None);
        assert_eq!(si.necropolis_destroyed(tanaris), None);
        let cleared = si.necropolis_destroyed(tanaris);

        // Assert
        assert_eq!(si.remaining(tanaris), 0, "the zone is cleared");
        assert_eq!(si.battles_won(), 1);
        assert_eq!(si.last_attack_zone(), 440, "recorded on clear");
        assert_eq!(
            cleared,
            Some(DefendedTier::None),
            "one win is still under fifty"
        );
    }

    #[test]
    fn an_invasion_will_not_reopen_the_zone_just_attacked() {
        // Arrange
        let mut si = ScourgeInvasion::default();
        let azshara = 0;
        si.start_invasion(azshara).expect("opens");
        si.necropolis_destroyed(azshara);
        si.necropolis_destroyed(azshara); // cleared → last_attack_zone = Azshara

        // Act / Assert: the same zone is refused as the immediate next attack.
        assert!(!si.can_start_invasion(azshara), "no immediate repeat");
        assert!(si.start_invasion(azshara).is_none());
    }

    #[test]
    fn an_armed_zone_timer_fires_when_it_elapses() {
        // Arrange: arm Stormwind (zone 6).
        let mut si = ScourgeInvasion::default();
        si.set_timer(6, 90_000);

        // Act: not yet, then over the line.
        assert!(si.tick_timers(30_000).is_empty(), "still counting down");
        let fired = si.tick_timers(90_000);

        // Assert
        assert_eq!(fired, vec![6], "the zone's attack is due");
        assert_eq!(si.timer(6), 0);
    }

    #[test]
    fn enabling_arms_every_zone_and_city_timer() {
        // Arrange / Act
        let mut si = ScourgeInvasion::default();
        si.enable();

        // Assert: all eight countdowns (six zones + two cities) are armed and staggered.
        for timer in 0..SI_TIMER_MAX {
            assert!(si.timer(timer) > 0, "timer {timer} should be armed");
        }
        // Each city attack points at a live timer slot.
        for city in CITY_ATTACKS {
            assert!(si.timer(city.timer_index) > 0);
        }
    }

    #[test]
    fn scourge_invasion_restore_round_trips() {
        // Arrange
        let mut original = ScourgeInvasion::default();
        original.set_state(SiState::Enabled);
        original.add_battles_won(72);
        original.set_last_attack_zone(440);
        original.set_remaining(0, 2);

        // Act
        let restored = ScourgeInvasion::restore(
            original.state(),
            original.battles_won(),
            original.last_attack_zone(),
            original.remaining_counts(),
        );

        // Assert
        assert_eq!(restored.state(), SiState::Enabled);
        assert_eq!(restored.battles_won(), 72);
        assert_eq!(restored.last_attack_zone(), 440);
        assert_eq!(restored.remaining(0), 2);
    }

    #[test]
    fn boss_kills_are_tracked_per_boss() {
        // Arrange
        let mut aq = AhnQiraj::default();

        // Act
        aq.set_boss_killed(SilithusBoss::Regal);

        // Assert
        assert!(aq.is_boss_killed(SilithusBoss::Regal));
        assert!(!aq.is_boss_killed(SilithusBoss::Ashi));
        assert!(!aq.is_boss_killed(SilithusBoss::Zora));
    }

    #[test]
    fn resource_tier_steps_at_the_caravan_thresholds() {
        // upstream GetResourceTier: strictly greater-than the 10/30/50/70/90 % marks.
        assert_eq!(resource_tier(0, 100), 0);
        assert_eq!(resource_tier(10, 100), 0, "at the mark is not over it");
        assert_eq!(resource_tier(11, 100), 1);
        assert_eq!(resource_tier(31, 100), 2);
        assert_eq!(resource_tier(51, 100), 3);
        assert_eq!(resource_tier(71, 100), 4);
        assert_eq!(resource_tier(91, 100), 5);
    }

    #[test]
    fn a_turn_in_unlocks_higher_caravan_tiers_only_once() {
        // Arrange: a herbs(horde) group filled to ~tier 2 (peacebloom/firebloom/purple-horde).
        let mut aq = AhnQiraj::default();
        aq.transition(AqPhase::GatheringResources);
        // peacebloom (96000) + firebloom (19000) + purple lotus horde (13000) = 128000 max.
        // 40 % ≈ 51200 → tier 2.

        // Act: cross into tier 2.
        let first = aq.add_progress(0, 60_000); // peacebloom

        // Assert: tier-1 and tier-2 herb props spawned, each exactly once.
        assert!(
            !first.spawned.is_empty(),
            "crossing thresholds spawns caravan props"
        );
        let again = aq.add_progress(0, 1);
        assert!(
            again.spawned.is_empty(),
            "already-spawned props are not re-spawned"
        );
    }

    #[test]
    fn phase2_tier_shrink_despawns_higher_tiers() {
        // Arrange: a fully gathered war effort in transport phase, caravan spawned at top tier.
        let mut aq = AhnQiraj::default();
        aq.transition(AqPhase::GatheringResources);
        for i in 0..RESOURCE_MAX {
            aq.add_progress(i, resource_total(i));
        }
        assert_eq!(aq.phase(), AqPhase::TransportingResources);
        let _spawned = aq.spawn_war_effort_gos();

        // Act: shrink the caravan to tier 2 (days remaining = 2).
        let despawned = aq.change_phase2_tier(2);

        // Assert: only props above tier 2 are removed.
        assert!(
            !despawned.is_empty(),
            "tiers 3-5 props despawn when 2 days remain"
        );
        assert_eq!(aq.phase2_tier(), 2);
    }

    #[test]
    fn the_transport_caravan_sheds_one_tier_per_elapsed_day() {
        // Arrange: a fully gathered war effort rolls into the transport phase with every caravan
        // prop up.
        let mut aq = AhnQiraj::default();
        aq.transition(AqPhase::GatheringResources);
        for i in 0..RESOURCE_MAX {
            aq.add_progress(i, resource_total(i));
        }
        assert_eq!(aq.phase(), AqPhase::TransportingResources);
        assert_eq!(
            aq.phase2_tier(),
            5,
            "the transport phase opens at the top tier"
        );

        // Act: the first tick leaves four whole days (and change) on the five-day timer.
        aq.tick(1);
        let first = aq.tick_phase2_caravan();

        // Assert: the tier-5 props go and the tier is the whole-day count, not the sub-day
        // remainder in ms. Upstream computes `m_timer % DAY` and never arms the tier above 0;
        // fixed here, see UPSTREAM_BUGS.md (the War Effort caravan never shrinks).
        assert!(!first.is_empty(), "tier-5 props despawn");
        assert_eq!(aq.phase2_tier(), 4);

        // Act: a later tick within the same day changes nothing.
        aq.tick(HOUR_MS);
        assert!(aq.tick_phase2_caravan().is_empty());

        // Act: one more day elapses.
        aq.tick(DAY_MS);
        let second = aq.tick_phase2_caravan();

        // Assert
        assert!(!second.is_empty(), "tier-4 props despawn");
        assert_eq!(aq.phase2_tier(), 3);
    }

    #[test]
    fn init_world_states_carry_aq_bars_in_a_capital() {
        // Arrange: gathering phase, a turn-in recorded.
        let mut state = WorldState::default();
        state.ahn_qiraj.transition(AqPhase::GatheringResources);
        state.ahn_qiraj.add_progress(0, 5_000); // peacebloom

        // Act: a player entering Stormwind City (a capital) gets the resource bars.
        let states = state.fill_initial_world_states(1519, false);

        // Assert: the peacebloom total (2020) and current (2021) are present.
        assert!(states.contains(&(2020, 96_000)), "peacebloom total");
        assert!(states.contains(&(2021, 5_000)), "peacebloom current");
        // A non-capital zone sees no AQ bars.
        assert!(state.fill_initial_world_states(440, false).is_empty());
    }

    /// A gift to Thrall counts for him and for the Horde total; the counters persist in slot
    /// order and come back as they went out.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::HandleGameObjectUse`
    /// (`OBJECT_EVENT_TRAP_THRALL`, :284-290), `HandleExternalEvent` (:480-485), `Save` (:252-262)
    #[test]
    fn a_leader_trap_use_counts_a_gift_for_its_leader_and_faction() {
        // Arrange — two earlier gifts to Cairne, one to Bolvar.
        let mut state = WorldState {
            love_is_in_the_air: LoveIsInTheAir::restore(&[0, 2, 0, 1, 0, 0, 0, 0]),
            ..WorldState::default()
        };

        // Act — Thrall's event trap (181088) is used.
        let updates = state.handle_gameobject_use(181_088);

        // Assert — Thrall now at 1 (2200), the Horde total at 3 (2207); nothing else counts.
        assert_eq!(
            updates,
            Some([(2200, 1), (WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_HORDE, 3)])
        );
        assert_eq!(
            state.handle_gameobject_use(181_089),
            Some([
                (2203, 2),
                (WORLD_STATE_LOVE_IS_IN_THE_AIR_TOTAL_ALLIANCE, 2)
            ]),
            "Bolvar's trap counts for the Alliance"
        );
        assert_eq!(
            state.handle_gameobject_use(179_830),
            None,
            "any other object"
        );
        assert_eq!(
            state.love_is_in_the_air.counters(),
            &[1, 2, 0, 2, 0, 0, 0, 0]
        );
    }

    /// A capital shows the eight leader counters only while Love is in the Air runs, Alliance
    /// first; elsewhere, or outside the holiday, there are none.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::FillInitialWorldStates`
    /// (:1706-1718)
    #[test]
    fn init_world_states_carry_the_leader_counters_in_a_capital_during_the_holiday() {
        // Arrange
        let state = WorldState {
            love_is_in_the_air: LoveIsInTheAir::restore(&[1, 2, 3, 4, 5, 6, 0, 0]),
            ..WorldState::default()
        };

        // Act
        let in_orgrimmar = state.fill_initial_world_states(1637, true);

        // Assert
        assert_eq!(
            in_orgrimmar,
            vec![
                (2203, 4),
                (2205, 6),
                (2204, 5),
                (2206, 15),
                (2201, 2),
                (2200, 1),
                (2202, 3),
                (2207, 6),
            ]
        );
        assert!(state.fill_initial_world_states(1637, false).is_empty());
        assert!(state.fill_initial_world_states(440, true).is_empty());
    }

    #[test]
    fn init_world_states_carry_scourge_flags_everywhere() {
        // Arrange: an enabled invasion with Azshara under attack.
        let mut state = WorldState::default();
        state.scourge_invasion.set_state(SiState::Enabled);
        state.scourge_invasion.set_remaining(0, 2); // Azshara index 0

        // Act: any zone sees the SI readouts.
        let states = state.fill_initial_world_states(440, false);

        // Assert: Azshara icon on (2260=1) and its necropolis count (2279=2).
        assert!(states.contains(&(2260, 1)), "Azshara under attack");
        assert!(states.contains(&(2279, 2)), "two necropolises remain");
        assert!(states.contains(&(2219, 0)), "battles won");
    }

    #[test]
    fn a_pristine_rotation_brings_all_four_dragons_up() {
        // Arrange: a fresh server (the default is "all dead").
        let mut ed = EmeraldDragons::default();
        assert_eq!(ed.state(), EMERALD_ALL_DEAD);

        // Act: roll the opening rotation (a fixed shuffle: always pick the pool's first element).
        ed.roll_rotation_if_all_dead(|_| 0);
        let orders = ed.spawn_orders();

        // Assert: every dragon is alive, each roam point holds a distinct dragon, all four spawn.
        assert_eq!(orders.len(), EMERALD_SPAWN_MAX, "all four dragons return");
        let entries: std::collections::BTreeSet<u32> = orders.iter().map(|o| o.entry).collect();
        assert_eq!(
            entries,
            EMERALD_DRAGON_ENTRIES.into_iter().collect(),
            "each of the four dragons is placed exactly once"
        );
        for entry in EMERALD_DRAGON_ENTRIES {
            assert!(ed.is_alive(entry));
        }
    }

    /// Roam point 1 (Seradane, the Hinterlands) summons its dragon at the corrected node.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `emeraldDragonSpawns[1]` (5c177a392:
    /// `{852.873f, -3978.85f, 145.916f, 3.40339f}, // .tele Seradane`).
    #[test]
    fn the_seradane_dragon_spawns_at_the_corrected_node() {
        // Arrange
        let mut ed = EmeraldDragons::default();
        ed.roll_rotation_if_all_dead(|_| 0);

        // Act
        let orders = ed.spawn_orders();

        // Assert
        let seradane = orders.get(1).expect("all four points are filled").spawn;
        assert_eq!(seradane.map, 0);
        assert_eq!(
            (seradane.x, seradane.y, seradane.z, seradane.o),
            (852.873, -3978.85, 145.916, 3.40339),
            "point 1 is the corrected Seradane node"
        );
    }

    #[test]
    fn the_fourth_death_arms_the_respawn_timer() {
        // Arrange: a fresh, fully-spawned rotation.
        let mut ed = EmeraldDragons::default();
        ed.roll_rotation_if_all_dead(|_| 0);

        // Act / Assert: the first three deaths leave the timer dormant.
        for entry in EMERALD_DRAGON_ENTRIES.into_iter().take(3) {
            ed.record_death(entry);
            assert_eq!(ed.timer_ms(), 0, "timer waits for the last dragon");
            assert!(!ed.is_alive(entry));
        }
        // The fourth death arms the 30-hour countdown.
        let last = EMERALD_DRAGON_ENTRIES
            .into_iter()
            .next_back()
            .expect("four dragons");
        ed.record_death(last);
        assert_eq!(ed.timer_ms(), 30 * HOUR_MS);
    }

    #[test]
    fn the_respawn_timer_rolls_a_fresh_rotation_when_it_elapses() {
        // Arrange: all four dead with the timer armed.
        let mut ed = EmeraldDragons::default();
        ed.roll_rotation_if_all_dead(|_| 0);
        for entry in EMERALD_DRAGON_ENTRIES {
            ed.record_death(entry);
        }

        // Act: a tick short of the deadline only counts down; the elapsing tick fires.
        assert!(!ed.tick(HOUR_MS), "still counting down");
        assert!(ed.tick(30 * HOUR_MS), "the respawn is due");
        ed.roll_rotation_if_all_dead(|_| 0);

        // Assert: all four are alive again and the timer is disarmed.
        assert_eq!(ed.spawn_orders().len(), EMERALD_SPAWN_MAX);
        assert_eq!(ed.timer_ms(), 0);
    }

    #[test]
    fn a_partially_cleared_rotation_is_not_re_rolled() {
        // Arrange: a rotation with one dragon down (state != all-dead).
        let mut ed = EmeraldDragons::default();
        ed.roll_rotation_if_all_dead(|_| 0);
        let before = *ed.chosen_positions();
        let ysondre = EMERALD_DRAGON_ENTRIES.into_iter().next().expect("a dragon");
        ed.record_death(ysondre);

        // Act: a stray roll must not reshuffle the surviving three.
        ed.roll_rotation_if_all_dead(|_| 0);

        // Assert: the assignment is untouched and only the live dragons would respawn.
        assert_eq!(*ed.chosen_positions(), before);
        assert_eq!(ed.spawn_orders().len(), 3, "only the survivors stand");
    }

    #[test]
    fn emerald_restore_round_trips_the_persisted_fields() {
        // Arrange: a mid-rotation state to snapshot and rebuild.
        let mut original = EmeraldDragons::default();
        original.roll_rotation_if_all_dead(|_| 0);
        let lethon = EMERALD_DRAGON_ENTRIES.into_iter().nth(1).expect("a dragon");
        original.record_death(lethon);

        // Act
        let restored = EmeraldDragons::restore(
            original.state(),
            original.timer_ms(),
            original.chosen_positions(),
        );

        // Assert
        assert_eq!(restored.state(), original.state());
        assert_eq!(restored.timer_ms(), original.timer_ms());
        assert_eq!(restored.chosen_positions(), original.chosen_positions());
        assert!(!restored.is_alive(lethon));
    }
}
