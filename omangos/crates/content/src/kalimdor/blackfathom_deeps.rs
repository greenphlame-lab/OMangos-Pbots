//! Blackfathom Deeps instance script (map 48): the Shrine of Gelihast event.
//!
//! Once Twilight Lord Kelris is dead, lighting each of the four Fires of Aku'mai arms a wave of
//! summoned mobs; when all four fires are lit and every wave mob is dead the Portal of Aku'mai opens.
//! Separately, using the Fathom Stone summons Baron Aquanis once.
//!
//! Faithful to the `InstanceData` surface (`Update` wave timers + `SetData`/`OnCreatureDeath` with
//! per-wave guid tracking) plus the two `pGOUse` handlers (`go_fire_of_akumai`, `go_fathom_stone`).
//! The wave summons march onto Kelris's platform (`MapEffect::SummonCreatureScatter` with zero
//! radii carries upstream's `MovePoint` to his respawn point). Deviation: the per-position Y
//! fan-out for higher summon counts is omitted (cosmetic — the duplicates stack on their spawn
//! point instead of spreading an interaction-distance apart).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/blackfathom_deeps/`
//! [`instance_blackfathom_deeps`].

use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, GoUseScript, MapEffect, MapScript,
};
use world_core::world::EventCtx;

/// The Twilight Lord Kelris slot. upstream: `blackfathom_deeps.h` `TYPE_KELRIS`.
pub const TYPE_KELRIS: u32 = 1;
/// The shrine (fires) event slot. upstream: `TYPE_SHRINE`.
pub const TYPE_SHRINE: u32 = 2;
/// The Baron Aquanis (Fathom Stone) slot. upstream: `TYPE_AQUANIS`.
pub const TYPE_AQUANIS: u32 = 3;

/// Twilight Lord Kelris (must die before the fires can be lit). upstream: `NPC_KELRIS`.
const NPC_KELRIS: u32 = 4832;
/// Baron Aquanis, summoned by the Fathom Stone. upstream: `NPC_BARON_AQUANIS`.
const NPC_BARON_AQUANIS: u32 = 12_876;
/// The four wave creature entries, one per wave index. upstream: `NPC_AKUMAI_SNAPJAW` / `_SERVANT` /
/// `NPC_BARBED_CRUSTACEAN` / `NPC_MURKSHALLOW_SOFTSHELL`.
const NPC_AKUMAI_SNAPJAW: u32 = 4825;
const NPC_AKUMAI_SERVANT: u32 = 4978;
const NPC_BARBED_CRUSTACEAN: u32 = 4823;
const NPC_MURKSHALLOW_SOFTSHELL: u32 = 4977;

/// The Portal of Aku'mai, opened when the shrine event completes. upstream: `GO_PORTAL_DOOR`.
const GO_PORTAL_DOOR: u32 = 21_117;
// The four fires (`go_fire_of_akumai`, `GO_SHRINE_1..4` = 21118–21121) and the Fathom Stone
// (`go_fathom_stone`, 177964) are bound to their `GoUseScript`s by entry in `lib.rs`.

/// Fires that must be lit before the event can finish. upstream: `MAX_FIRES`.
const MAX_FIRES: usize = 4;
/// Delay from lighting a fire to its wave spawning. upstream: the `3000` `m_uiSpawnMobsTimer`.
const WAVE_SPAWN_DELAY_MS: u32 = 3000;

/// The six wave-spawn positions on the floor. upstream: `aSpawnLocations`.
const SPAWN_POSITIONS: [Position; 6] = [
    pos(-768.949, -174.413, -25.87, 3.09),
    pos(-768.888, -164.238, -25.87, 3.09),
    pos(-768.951, -153.911, -25.88, 3.09),
    pos(-867.782, -174.352, -25.87, 6.27),
    pos(-867.875, -164.089, -25.87, 6.27),
    pos(-867.859, -153.927, -25.88, 6.27),
];

/// Baron Aquanis's summon position. upstream: `afAquanisPos`.
const AQUANIS_POSITION: Position = pos(-782.21, -63.26, -42.43, 2.36);

/// A const Blackfathom Deeps (map 48) position helper.
const fn pos(x: f32, y: f32, z: f32, orientation: f32) -> Position {
    Position {
        map: 48,
        zone: 0,
        x,
        y,
        z,
        orientation,
    }
}

/// The (creature entry, spawn-position index) pairs for each wave. upstream: `aWaveSummonInformation`
/// flattened (one entry per summoned mob).
fn wave_mobs(wave: usize) -> &'static [(u32, usize)] {
    match wave {
        0 => &[
            (NPC_AKUMAI_SNAPJAW, 0),
            (NPC_AKUMAI_SNAPJAW, 1),
            (NPC_AKUMAI_SNAPJAW, 5),
        ],
        1 => &[(NPC_AKUMAI_SERVANT, 1), (NPC_AKUMAI_SERVANT, 4)],
        2 => &[
            (NPC_BARBED_CRUSTACEAN, 0),
            (NPC_BARBED_CRUSTACEAN, 2),
            (NPC_BARBED_CRUSTACEAN, 3),
            (NPC_BARBED_CRUSTACEAN, 4),
        ],
        3 => &[
            (NPC_MURKSHALLOW_SOFTSHELL, 0),
            (NPC_MURKSHALLOW_SOFTSHELL, 0),
            (NPC_MURKSHALLOW_SOFTSHELL, 1),
            (NPC_MURKSHALLOW_SOFTSHELL, 2),
            (NPC_MURKSHALLOW_SOFTSHELL, 2),
            (NPC_MURKSHALLOW_SOFTSHELL, 3),
            (NPC_MURKSHALLOW_SOFTSHELL, 4),
            (NPC_MURKSHALLOW_SOFTSHELL, 4),
            (NPC_MURKSHALLOW_SOFTSHELL, 5),
            (NPC_MURKSHALLOW_SOFTSHELL, 5),
        ],
        _ => &[],
    }
}

/// The wave index a wave creature entry belongs to. upstream: the `OnCreatureDeath` switch.
fn wave_of_entry(entry: u32) -> Option<usize> {
    match entry {
        NPC_AKUMAI_SNAPJAW => Some(0),
        NPC_AKUMAI_SERVANT => Some(1),
        NPC_BARBED_CRUSTACEAN => Some(2),
        NPC_MURKSHALLOW_SOFTSHELL => Some(3),
        _ => None,
    }
}

/// upstream: `instance_blackfathom_deeps` (`InstanceData` for map 48).
#[derive(Default)]
pub struct InstanceBlackfathomDeeps {
    /// Kelris slot state. upstream: `m_auiEncounter[0]`.
    kelris: u32,
    /// Shrine-event slot state. upstream: `m_auiEncounter[1]`.
    shrine: u32,
    /// Aquanis slot state. upstream: `m_auiEncounter[2]`.
    aquanis: u32,
    /// How many fires have been lit (each arms the next wave). upstream: `m_uiWaveCounter`.
    wave_counter: usize,
    /// Per-fire countdown to the wave spawn (ms), `0` when idle. upstream: `m_uiSpawnMobsTimer`.
    spawn_timers: [u32; MAX_FIRES],
    /// The living summoned mobs of each wave, by guid — only these count toward the event, so a
    /// world Snapjaw/Crustacean dying mid-event cannot open the portal early. upstream:
    /// `m_lWaveMobsGuids`.
    wave_guids: [Vec<ObjectGuid>; MAX_FIRES],
    /// Wave summons queued but not yet placed on the map, per wave. Upstream's `SummonCreature`
    /// is synchronous (the guid is pushed inside `DoSpawnMobs`); our summons load off-task and
    /// report back through [`on_creature_create`](MapScript::on_creature_create), so the finished
    /// check must also wait for these.
    wave_pending: [u32; MAX_FIRES],
    /// Kelris's spawn point — the waves' march target. A creature is placed on its spawn point at
    /// creation, so the creation position is upstream's `GetRespawnCoord`. upstream:
    /// `m_npcEntryGuidStore[NPC_KELRIS]` + `pKelris->GetRespawnCoord`.
    kelris_spawn: Option<Position>,
    /// Effects queued for the map to apply. upstream: the inline engine calls.
    pending: Vec<MapEffect>,
}

impl InstanceBlackfathomDeeps {
    /// Whether all fires are lit and every summoned wave mob is dead (none still loading).
    /// upstream: `IsWaveEventFinished`.
    fn wave_event_finished(&self) -> bool {
        self.wave_counter >= MAX_FIRES
            && self.wave_pending.iter().all(|&n| n == 0)
            && self.wave_guids.iter().all(Vec::is_empty)
    }

    /// Queues a wave's mobs at their floor positions, each marching to Kelris's platform (zero
    /// scatter radii = upstream's exact spawn point + `MovePoint` destination). Bails without
    /// Kelris's spawn point, as upstream bails without him in the guid store. upstream:
    /// `DoSpawnMobs`.
    fn spawn_wave(&mut self, wave: usize) {
        let Some(destination) = self.kelris_spawn else {
            return;
        };
        for &(entry, position_index) in wave_mobs(wave) {
            if let Some(&position) = SPAWN_POSITIONS.get(position_index) {
                self.pending.push(MapEffect::SummonCreatureScatter {
                    entry,
                    spawn: position,
                    spawn_radius: 0.0,
                    destination,
                    move_radius: 0.0,
                    run: false,
                });
                if let Some(pending) = self.wave_pending.get_mut(wave) {
                    *pending += 1;
                }
            }
        }
    }
}

impl MapScript for InstanceBlackfathomDeeps {
    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            TYPE_KELRIS => {
                // upstream: Kelris's death (EventAI SET_INST_DATA) completes the slot, once.
                if self.kelris != ENCOUNTER_DONE && value == ENCOUNTER_DONE {
                    self.kelris = ENCOUNTER_DONE;
                }
            }
            TYPE_SHRINE => {
                self.shrine = value;
                if value == ENCOUNTER_IN_PROGRESS {
                    // Lighting a fire arms the next wave.
                    if let Some(timer) = self.spawn_timers.get_mut(self.wave_counter) {
                        *timer = WAVE_SPAWN_DELAY_MS;
                    }
                    self.wave_counter += 1;
                } else if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_PORTAL_DOOR));
                }
            }
            TYPE_AQUANIS => {
                self.aquanis = value;
                // Using the Fathom Stone summons Baron Aquanis once.
                if value == ENCOUNTER_IN_PROGRESS {
                    self.pending.push(MapEffect::SummonCreatureAt {
                        entry: NPC_BARON_AQUANIS,
                        position: AQUANIS_POSITION,
                        despawn_ms: 0,
                    });
                }
            }
            _ => {}
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        match kind {
            TYPE_KELRIS => self.kelris,
            TYPE_SHRINE => self.shrine,
            TYPE_AQUANIS => self.aquanis,
            _ => ENCOUNTER_NOT_STARTED,
        }
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, position: Position) {
        // upstream: OnCreatureCreate — remember Kelris; his spawn point is the waves' march target.
        if entry == NPC_KELRIS {
            self.kelris_spawn = Some(position);
            return;
        }
        // A just-placed wave summon: claim it for the wave that queued it. Only summons this event
        // queued are claimed, so the map's world spawns of the same entries stay untracked (a world
        // respawn could only be mis-claimed inside the milliseconds-wide queued-summon window;
        // upstream tracks the synchronous `SummonCreature` return directly). upstream:
        // `m_lWaveMobsGuids[uiWaveIndex].push_back(pSummoned->GetGUIDLow())`.
        if self.shrine == ENCOUNTER_IN_PROGRESS
            && let Some(wave) = wave_of_entry(entry)
            && let Some(pending) = self.wave_pending.get_mut(wave)
            && *pending > 0
        {
            *pending -= 1;
            if let Some(guids) = self.wave_guids.get_mut(wave) {
                guids.push(guid);
            }
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // upstream: OnObjectCreate — a portal spawning into an already-cleared shrine opens at once.
        if entry == GO_PORTAL_DOOR && self.shrine == ENCOUNTER_DONE {
            self.pending
                .push(MapEffect::UseDoorOrButton(GO_PORTAL_DOOR));
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // Kelris's death gates the shrine event.
        if entry == NPC_KELRIS {
            self.set_data(TYPE_KELRIS, ENCOUNTER_DONE);
        }
        // Baron Aquanis's death completes his slot (drops the quest item).
        if entry == NPC_BARON_AQUANIS {
            self.set_data(TYPE_AQUANIS, ENCOUNTER_DONE);
        }
        // The wave bookkeeping only matters while the shrine event runs.
        if self.shrine != ENCOUNTER_IN_PROGRESS {
            return;
        }
        // Strike the dead creature's guid from its wave — an untracked (world) death is a no-op.
        // upstream: `m_lWaveMobsGuids[wave].remove(pCreature->GetGUIDLow())`.
        if let Some(wave) = wave_of_entry(entry)
            && let Some(guids) = self.wave_guids.get_mut(wave)
        {
            guids.retain(|&tracked| tracked != guid);
        }
        if self.wave_event_finished() {
            self.set_data(TYPE_SHRINE, ENCOUNTER_DONE);
        }
    }

    fn update(&mut self, diff: u32) {
        if self.shrine != ENCOUNTER_IN_PROGRESS {
            return;
        }
        for fire in 0..MAX_FIRES {
            let due = match self.spawn_timers.get(fire) {
                Some(&timer) if timer != 0 => timer <= diff,
                _ => continue,
            };
            if due {
                if let Some(timer) = self.spawn_timers.get_mut(fire) {
                    *timer = 0;
                }
                self.spawn_wave(fire);
            } else if let Some(timer) = self.spawn_timers.get_mut(fire) {
                *timer -= diff;
            }
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

/// `go_fire_of_akumai`: lighting a Fire of Aku'mai starts (or advances) the shrine event, but only
/// after Kelris is dead and while the event is unfinished. upstream: `GOUse_go_fire_of_akumai`.
pub struct GoFireOfAkumai;

impl GoUseScript for GoFireOfAkumai {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if ctx.map_get_data(TYPE_SHRINE) == ENCOUNTER_DONE {
            return true; // the event is over; block the fire
        }
        if ctx.map_get_data(TYPE_KELRIS) == ENCOUNTER_DONE {
            ctx.map_set_data(TYPE_SHRINE, ENCOUNTER_IN_PROGRESS);
            return false; // let the fire light
        }
        true // Kelris still lives; the fire does nothing
    }
}

/// `go_fathom_stone`: using the Fathom Stone summons Baron Aquanis once. upstream:
/// `GOUse_go_fathom_stone`.
pub struct GoFathomStone;

impl GoUseScript for GoFathomStone {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if ctx.map_get_data(TYPE_AQUANIS) == ENCOUNTER_NOT_STARTED {
            ctx.map_set_data(TYPE_AQUANIS, ENCOUNTER_IN_PROGRESS);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};
    use world_core::entities::Position;
    use world_core::scripts::{ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, MapEffect, MapScript};

    use super::{
        GO_PORTAL_DOOR, InstanceBlackfathomDeeps, NPC_KELRIS, TYPE_SHRINE, WAVE_SPAWN_DELAY_MS, pos,
    };

    /// Kelris's DB spawn point stand-in (the waves' march target).
    fn kelris_spawn() -> Position {
        pos(-880.0, -50.0, -45.0, 1.6)
    }

    /// An instance with Kelris created (his spawn point stored) and killed — the shrine unlocked.
    fn instance_with_kelris_dead() -> InstanceBlackfathomDeeps {
        let mut bfd = InstanceBlackfathomDeeps::default();
        let kelris = ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_KELRIS, 1);
        bfd.on_creature_create(NPC_KELRIS, kelris, kelris_spawn());
        bfd.on_creature_death(NPC_KELRIS, kelris);
        bfd
    }

    /// Registers every queued scatter summon's arrival with the instance (the engine's
    /// `place_creature` → `on_creature_create` round trip), handing back the guids it minted.
    fn arrive_wave_summons(
        bfd: &mut InstanceBlackfathomDeeps,
        effects: &[MapEffect],
        first_counter: u32,
    ) -> Vec<ObjectGuid> {
        let mut guids = Vec::new();
        let mut counter = first_counter;
        for effect in effects {
            if let MapEffect::SummonCreatureScatter { entry, spawn, .. } = *effect {
                let guid = ObjectGuid::from_high_entry_counter(HighGuid::Unit, entry, counter);
                counter += 1;
                bfd.on_creature_create(entry, guid, spawn);
                guids.push(guid);
            }
        }
        guids
    }

    fn count_summons(effects: &[MapEffect]) -> usize {
        effects
            .iter()
            .filter(|e| matches!(e, MapEffect::SummonCreatureScatter { .. }))
            .count()
    }

    #[test]
    fn lighting_a_fire_spawns_its_wave_after_the_delay() {
        // Arrange: Kelris dead, one fire lit (wave 0 armed).
        let mut bfd = instance_with_kelris_dead();
        bfd.set_data(TYPE_SHRINE, ENCOUNTER_IN_PROGRESS);

        // Act: the wave spawns after the delay (wave 0 = three Snapjaws).
        bfd.update(WAVE_SPAWN_DELAY_MS);
        let effects = bfd.take_effects();

        // Assert
        assert_eq!(count_summons(&effects), 3);
    }

    #[test]
    fn wave_summons_march_to_kelris_spawn_point() {
        // Arrange: Kelris dead, one fire lit.
        let mut bfd = instance_with_kelris_dead();
        bfd.set_data(TYPE_SHRINE, ENCOUNTER_IN_PROGRESS);

        // Act
        bfd.update(WAVE_SPAWN_DELAY_MS);
        let effects = bfd.take_effects();

        // Assert: every summon runs out to Kelris's respawn point (upstream's `MovePoint`).
        assert!(
            effects.iter().all(|effect| matches!(
                effect,
                MapEffect::SummonCreatureScatter { destination, .. }
                    if *destination == kelris_spawn()
            )),
            "the shrine waves must march onto Kelris's platform: {effects:?}"
        );
    }

    #[test]
    fn the_door_opens_only_after_all_four_waves_are_cleared() {
        // Arrange: Kelris dead; all four fires lit; every wave spawned and placed on the map
        // (3 Snapjaws, 2 Servants, 4 Crustaceans, 10 Softshells).
        let mut bfd = instance_with_kelris_dead();
        for _ in 0..4 {
            bfd.set_data(TYPE_SHRINE, ENCOUNTER_IN_PROGRESS);
        }
        bfd.update(WAVE_SPAWN_DELAY_MS);
        let effects = bfd.take_effects();
        let summons = arrive_wave_summons(&mut bfd, &effects, 100);
        assert_eq!(summons.len(), 19, "3 + 2 + 4 + 10 wave mobs");

        // Act: kill every tracked summon.
        let mut door_opened = false;
        for guid in summons {
            bfd.on_creature_death(guid.entry(), guid);
            if bfd
                .take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_PORTAL_DOOR))
            {
                door_opened = true;
            }
        }

        // Assert: the portal opened once the last wave mob died, and the slot is done.
        assert!(door_opened, "the portal opens when the waves are cleared");
        assert_eq!(bfd.get_data(TYPE_SHRINE), ENCOUNTER_DONE);
    }

    #[test]
    fn world_spawn_deaths_do_not_drain_the_waves() {
        // Arrange: the shrine event running with every wave placed (map 48 also has world spawns
        // of Snapjaws and Crustaceans the event must ignore).
        let mut bfd = instance_with_kelris_dead();
        for _ in 0..4 {
            bfd.set_data(TYPE_SHRINE, ENCOUNTER_IN_PROGRESS);
        }
        bfd.update(WAVE_SPAWN_DELAY_MS);
        let effects = bfd.take_effects();
        let summons = arrive_wave_summons(&mut bfd, &effects, 100);

        // Act: a full event's worth of *untracked* deaths — world spawns sharing the wave entries.
        for (i, guid) in summons.iter().enumerate() {
            let world_spawn = ObjectGuid::from_high_entry_counter(
                HighGuid::Unit,
                guid.entry(),
                1 + u32::try_from(i).expect("small index"),
            );
            bfd.on_creature_death(guid.entry(), world_spawn);
        }

        // Assert: the event still waits on the real summons; the portal stays shut.
        assert_eq!(bfd.get_data(TYPE_SHRINE), ENCOUNTER_IN_PROGRESS);
        assert!(
            !bfd.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_PORTAL_DOOR)),
            "world-spawn deaths must not open the Portal of Aku'mai"
        );
    }
}
