//! Scholomance instance script (map 289): each boss's death opens its gate, and once all six
//! Gandling-room bosses are dead the Darkmaster himself is summoned — announcing himself on
//! arrival, and donning his festive guise while the Feast of Winter Veil runs.
//!
//! This ports the door-on-death surface of `instance_scholomance` (`SetData` → `DoUseDoorOrButton`,
//! driven by `OnCreatureDeath`) plus the Gandling summon, the **shadow-portal room door-trap**
//! (`HandlePortalEvent`: each room event seals its boss-room gate behind a teleported player and the
//! gate reopens when the trapped Risen Guardians die — or a wipe resets them, via the
//! `MapScript::on_creature_evade` hook — and re-seals when a surviving guardian is re-engaged), **Rattlegore's entrance-room respawn**
//! (`DoRespawnEntranceRoom`: his death despawns the dense entrance-room guard packs and reseeds four
//! sparser corner groups plus a necrofiend), and the **Viewing Room door** swinging open into a
//! reloaded instance whose Rattlegore is already dead (`OnObjectCreate` → `GO_STATE_ACTIVE`).
//!
//! The entrance-room respawn now re-triggers on [`MapScript::on_player_enter`] too (a mid-run join
//! or reload into a saved-dead state) and its necrofiend patrols its `creature_movement_template`
//! path. Each gated boss now also seals its room on the pull and reopens it on a wipe, not just on
//! death (`MapScript::on_creature_enter_combat`/`on_creature_evade` → `SetData(IN_PROGRESS/FAIL)`).
//! The **Dawn Gambit** is wired too ([`DawnGambit`], event 5140): using the Dawn's Gambit flask in
//! the Viewing Room fuses a 12 s timer, after which every student turns Scourge, stands, mills about,
//! and self-casts its transform, with Marduk and Vectus joining the assault — and a second flask used
//! while that fuse still runs looses the transform on the spot.
//!
//! Also ports the bosses **Jandice Barov** ([`JandiceBarovAi`]) and **Darkmaster Gandling**
//! ([`GandlingAi`] + the [`ShadowPortal`] spell script — his Shadow Portal flings a random raider
//! into one of the six boss rooms, where the room event summons a knot of Risen Guardians on them).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/scholomance/`
//! [`instance_scholomance`], [`boss_jandice_barov`].

use rand::Rng;
use rand::seq::{IndexedRandom, SliceRandom};
use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    ENCOUNTER_SPECIAL, EventScript, MapEffect, MapScript, SpellScript,
};
use world_core::world::{EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// Encounter slots. upstream: `scholomance.h` `TYPE_*`.
const TYPE_KIRTONOS: u32 = 0;
const TYPE_RATTLEGORE: u32 = 1;
const TYPE_RAS_FROSTWHISPER: u32 = 2;
const TYPE_MALICIA: u32 = 3;
const TYPE_THEOLEN: u32 = 4;
const TYPE_POLKELT: u32 = 5;
const TYPE_RAVENIAN: u32 = 6;
const TYPE_ALEXEI_BAROV: u32 = 7;
const TYPE_ILLUCIA_BAROV: u32 = 8;
const TYPE_GANDLING: u32 = 9;
const MAX_ENCOUNTER: usize = 10;

/// The six Gandling-room bosses; when all are dead Gandling is summoned. upstream: the
/// `DoSpawnGandlingIfCan` six-boss check.
const GANDLING_WING_TYPES: [u32; 6] = [
    TYPE_MALICIA,
    TYPE_THEOLEN,
    TYPE_POLKELT,
    TYPE_RAVENIAN,
    TYPE_ALEXEI_BAROV,
    TYPE_ILLUCIA_BAROV,
];

/// Darkmaster Gandling, summoned when the six wings fall. upstream: `NPC_DARKMASTER_GANDLING`.
const NPC_DARKMASTER_GANDLING: u32 = 1853;
/// Gandling's spawn announcement ("School is in session!"). upstream: `SAY_GANDLING_SPAWN`.
const SAY_GANDLING_SPAWN: i32 = -1_289_000;
/// The festive guise Gandling wears while the Feast of Winter Veil runs. upstream:
/// `SPELL_XMAS_GANDLING`.
const SPELL_XMAS_GANDLING: u32 = 26_199;
/// The Feast of Winter Veil `game_event` entry (the one carrying `Holidays.dbc` id 141). upstream:
/// `IsHolidayActive(HOLIDAY_FEAST_OF_WINTER_VEIL)`.
const GAME_EVENT_WINTER_VEIL: u16 = 2;
/// The Risen Guardians Gandling's Shadow Portal summons behind a sealed room gate. upstream:
/// `NPC_RISEN_GUARDIAN`.
const NPC_RISEN_GUARDIAN: u32 = 11_598;

/// The three dense entrance-room undead that Rattlegore's death clears out, and the necrofiend that
/// joins the sparser replacement packs. upstream: `scholomance.h` `NPC_*`.
const NPC_RISEN_ABERRATION: u32 = 10_485;
const NPC_DISEASED_GHOUL: u32 = 10_495;
const NPC_REANIMATED_CORPSE: u32 = 10_481;
const NPC_NECROFIEND: u32 = 11_551;
/// The shared `creature_movement_template` patrol the reseeded necrofiend walks. upstream:
/// `MoveWaypoint()` (the entry's default path 0).
const NECROFIEND_PATH_ID: u32 = 0;
/// The Viewing Room door — normally opened by a dropped key, but pre-opened when an instance whose
/// Rattlegore is already dead reloads. upstream: `GO_VIEWING_ROOM_DOOR`.
const GO_VIEWING_ROOM_DOOR: u32 = 175_167;

/// The Viewing Room actors the Dawn Gambit turns hostile. upstream: `scholomance.h`
/// `NPC_SCHOLOMANCE_STUDENT` / `NPC_MARDUK_BLACKPOOL` / `NPC_VECTUS`.
const NPC_SCHOLOMANCE_STUDENT: u32 = 10_475;
const NPC_MARDUK_BLACKPOOL: u32 = 10_433;
const NPC_VECTUS: u32 = 10_432;
/// The Dawn Gambit: the event the Dawn's Gambit flask's `SEND_EVENT` raises, the self-cast that
/// transforms each woken student, the Scourge faction they (and Marduk/Vectus) swap to, and Vectus's
/// jeer. upstream: `EVENT_ID_DAWN_GAMBIT` / `SPELL_STUDENT_TRANSFORM` / `FACTION_SCOURGE` /
/// `YELL_VECTUS_GAMBIT`.
const EVENT_ID_DAWN_GAMBIT: u32 = 5_140;
const SPELL_STUDENT_TRANSFORM: u32 = 18_115;
const FACTION_SCOURGE: u32 = 233;
const YELL_VECTUS_GAMBIT: i32 = -1_289_001;
/// The fuse between using the flask and the transform, and how far the woken students mill about.
/// upstream: the `12 * IN_MILLISECONDS` timer + `MoveRandomAroundPoint(…, 2.0f)`.
const GAMBIT_DELAY_MS: u32 = 12_000;
const GAMBIT_WANDER_RADIUS: f32 = 2.0;
/// `UNIT_STAND_STATE_STAND`. upstream: SharedDefines.h.
const UNIT_STAND_STATE_STAND: u8 = 0;

/// Undead per reseeded corner group; the first 16 of [`ENTRANCE_ROOM_SPAWNS`] split into four such
/// groups. upstream: `MAX_NPC_PER_GROUP` (with `MAX_GROUPS = 4`).
const MAX_NPC_PER_GROUP: usize = 4;

/// Where the reseeded entrance-room packs (the first 16) and the trailing necrofiend (the 17th)
/// stand — four points per corner group, `(x, y, z, orientation)`. upstream: `aEntranceRoomSpawnLocs`.
const ENTRANCE_ROOM_SPAWNS: [(f32, f32, f32, f32); 17] = [
    (186.036, 94.5, 104.72, 1.291_54), // first corner
    (179.117, 95.5166, 104.81, 1.291_54),
    (180.612, 100.176, 104.80, 1.291_54),
    (185.926, 100.079, 104.80, 1.291_54),
    (178.999, 75.2952, 104.72, 1.291_54), // second corner
    (185.558, 77.276, 104.72, 1.291_54),
    (187.556, 70.4334, 104.72, 1.291_54),
    (180.51, 82.3917, 104.72, 1.291_54),
    (212.915, 70.6005, 104.80, 1.291_54), // third corner
    (221.199, 77.0037, 104.72, 1.291_54),
    (214.381, 76.233, 104.80, 1.291_54),
    (218.64, 71.5957, 104.72, 1.291_54),
    (221.249, 94.9361, 104.72, 1.291_54), // fourth corner
    (214.406, 101.903, 104.72, 1.291_54),
    (217.521, 95.4237, 104.72, 1.291_54),
    (223.296, 105.101, 104.72, 1.291_54),
    (209.233, 73.2819, 104.80, 1.291_54), // patrolling necrofiend
];

/// Builds the world position of an entrance-room spawn point `(x, y, z, orientation)`.
fn entrance_spawn(point: (f32, f32, f32, f32)) -> Position {
    let (x, y, z, orientation) = point;
    Position {
        map: 289,
        zone: 0,
        x,
        y,
        z,
        orientation,
    }
}

/// Whether `pos` falls inside the entrance-room box volume. The test mirrors upstream exactly: it
/// only bounds the far X/Y edges (and the floor Z), never the near corner. upstream: the
/// `aEntranceRoom` `BoxVolume` test in `OnCreatureCreate`.
fn in_entrance_room(pos: &Position) -> bool {
    const CORNER_X: f32 = 174.13;
    const CORNER_Y: f32 = 63.84;
    const CENTER_Z: f32 = 104.0;
    const LENGTH: f32 = 54.0;
    const WIDTH: f32 = 44.0;
    pos.z > CENTER_Z && pos.x - CORNER_X < LENGTH && pos.y - CORNER_Y < WIDTH
}

/// The six shadow-portal room events, aligned by index with [`PORTAL_GATES`]. upstream:
/// `aGandlingEvents` (`EVENT_ID_POLKELT` … `EVENT_ID_RAVENIAN`).
const PORTAL_EVENTS: [u32; 6] = [5_618, 5_619, 5_620, 5_621, 5_622, 5_623];
/// Each portal event's boss-room gate, aligned by index with [`PORTAL_EVENTS`]. upstream: the
/// `m_mGandlingData[event].m_doorGuid` mapping in `OnObjectCreate`.
const PORTAL_GATES: [u32; 6] = [177_376, 177_377, 177_375, 177_371, 177_373, 177_372];
/// Where Gandling is summoned. upstream: `aGandlingSpawnLocs[0]`.
const GANDLING_SPAWN: Position = Position {
    map: 289,
    zone: 0,
    x: 180.771,
    y: -5.4286,
    z: 75.5702,
    orientation: 1.291_54,
};

/// The boss creature entry → encounter slot. upstream: the `OnCreatureDeath` switch.
fn type_for_boss(entry: u32) -> Option<u32> {
    Some(match entry {
        10_506 => TYPE_KIRTONOS,
        11_622 => TYPE_RATTLEGORE,
        10_508 => TYPE_RAS_FROSTWHISPER,
        10_505 => TYPE_MALICIA,
        11_261 => TYPE_THEOLEN,
        10_901 => TYPE_POLKELT,
        10_507 => TYPE_RAVENIAN,
        10_504 => TYPE_ALEXEI_BAROV,
        10_502 => TYPE_ILLUCIA_BAROV,
        NPC_DARKMASTER_GANDLING => TYPE_GANDLING,
        _ => return None,
    })
}

/// The gate gameobject entry opened when an encounter completes (Rattlegore has none — its reward is
/// the entrance room + the key-opened Viewing Room door, both deferred). upstream: the `SetData`
/// `DoUseDoorOrButton` calls.
fn gate_for_type(kind: u32) -> Option<u32> {
    Some(match kind {
        TYPE_KIRTONOS => 175_570,
        TYPE_RAS_FROSTWHISPER => 177_370,
        TYPE_MALICIA => 177_375,
        TYPE_THEOLEN => 177_377,
        TYPE_POLKELT => 177_376,
        TYPE_RAVENIAN => 177_372,
        TYPE_ALEXEI_BAROV => 177_373,
        TYPE_ILLUCIA_BAROV => 177_371,
        TYPE_GANDLING => 177_374,
        _ => return None,
    })
}

/// The Gandling summon's lifecycle: queued once when the six wings fall, then greeted on arrival
/// (the spawn yell + the holiday guise), never re-queued. A Gandling spawned any other way (a GM)
/// takes neither greeting. upstream: the `GetSingleCreatureFromStorage(NPC_DARKMASTER_GANDLING)`
/// summon-once guard + the `DoSpawnGandlingIfCan` body running on the freshly summoned `Creature*`.
#[derive(Default, PartialEq)]
enum GandlingSummon {
    /// The six wings are not all down yet.
    #[default]
    NotSummoned,
    /// The summon is queued; its arrival still owes the spawn yell (and the holiday guise) —
    /// consumed by [`on_creature_create`](MapScript::on_creature_create).
    Pending,
    /// He landed; the summon never repeats.
    Arrived,
}

/// One Gandling shadow-portal room: whether its gate is sealed and the Risen Guardians trapped
/// behind it with the displaced player. upstream: `GandlingEventData`.
#[derive(Default, Clone)]
struct PortalRoom {
    /// The gate is currently sealed. upstream: `m_bIsActive`.
    sealed: bool,
    /// The Risen Guardians summoned for this portal. upstream: `m_sAddGuids`.
    guardians: Vec<ObjectGuid>,
}

/// upstream: `instance_scholomance` (`InstanceData` for map 289).
#[derive(Default)]
pub struct InstanceScholomance {
    /// Per-slot encounter state. upstream: `m_auiEncounter`.
    encounter: [u32; MAX_ENCOUNTER],
    /// Where the six-wing Gandling summon stands (see [`GandlingSummon`]).
    gandling: GandlingSummon,
    /// Whether the Feast of Winter Veil game event is running, tracked from
    /// [`on_event_happened`](MapScript::on_event_happened) so a mid-holiday Gandling summon dons
    /// his festive guise. upstream: `IsHolidayActive(HOLIDAY_FEAST_OF_WINTER_VEIL)`.
    winter_veil: bool,
    /// The six shadow-portal rooms, indexed as [`PORTAL_EVENTS`]. upstream: `m_mGandlingData`.
    portals: [PortalRoom; 6],
    /// The room a freshly summoned guardian belongs to (the most recent portal). upstream:
    /// `m_uiGandlingEvent`.
    current_portal: Option<usize>,
    /// The dense entrance-room guard packs standing inside the room volume, tracked so Rattlegore's
    /// death can despawn them. upstream: `m_sEntranceRoomGuids`.
    entrance_room_guids: Vec<ObjectGuid>,
    /// Whether the entrance room has already been reseeded (one-shot). upstream: `m_bIsRoomReset`.
    room_reset: bool,
    /// The Viewing Room students, woken hostile when the Dawn Gambit fires. upstream:
    /// `m_sViewingRoomGuids`.
    viewing_room_students: Vec<ObjectGuid>,
    /// Marduk Blackpool and Vectus, who join the students when the gambit fires. upstream:
    /// `m_npcEntryGuidStore[NPC_MARDUK_BLACKPOOL]` / `[NPC_VECTUS]`.
    marduk: Option<ObjectGuid>,
    vectus: Option<ObjectGuid>,
    /// The Dawn Gambit fuse: `Some(remaining_ms)` once the flask is used, counted down in `update`.
    /// upstream: `m_uiGambitTransformTimer`.
    gambit_timer_ms: Option<u32>,
    /// Door/summon effects queued for the map. upstream: the inline engine calls.
    pending: Vec<MapEffect>,
}

impl InstanceScholomance {
    fn slot(&self, kind: u32) -> u32 {
        usize::try_from(kind)
            .ok()
            .and_then(|i| self.encounter.get(i).copied())
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    /// Seals portal room `idx`'s gate behind a freshly teleported player (idempotent).
    ///
    /// The gate is toggled through the SAME `UseDoorOrButton` the boss encounter uses (never
    /// `SetDoorOpen`), so both the encounter path and the shadow-portal trap drive one gate through
    /// the engine's single `door_resets` truth. The six wing gates are shared GUIDs, so a
    /// `SetDoorOpen` here — which sets the visible state but leaves `door_resets` untouched — would
    /// desync the latch and invert the next encounter toggle (the re-reported bug). The `sealed`
    /// guard fires the toggle once per open→sealed transition, mirroring upstream's `!m_bIsActive`
    /// gate. upstream: `HandlePortalEvent(event, SPECIAL)` → `DoUseDoorOrButton(m_doorGuid)`.
    fn seal_portal(&mut self, idx: usize) {
        let newly_sealed = match self.portals.get_mut(idx) {
            Some(room) if !room.sealed => {
                room.sealed = true;
                true
            }
            _ => false,
        };
        if newly_sealed && let Some(&gate) = PORTAL_GATES.get(idx) {
            self.pending.push(MapEffect::UseDoorOrButton(gate));
        }
    }

    /// Reopens portal room `idx`'s gate if sealed (the last guardian dying, or a wipe).
    ///
    /// Routed through the same `UseDoorOrButton` toggle as [`seal_portal`](Self::seal_portal) (see
    /// there for why not `SetDoorOpen`); the `sealed` guard fires it once per sealed→open
    /// transition. upstream: `HandlePortalEvent(event, DONE/FAIL)` → `DoUseDoorOrButton(m_doorGuid)`.
    fn reopen_portal(&mut self, idx: usize) {
        let was_sealed = match self.portals.get_mut(idx) {
            Some(room) if room.sealed => {
                room.sealed = false;
                true
            }
            _ => false,
        };
        if was_sealed && let Some(&gate) = PORTAL_GATES.get(idx) {
            self.pending.push(MapEffect::UseDoorOrButton(gate));
        }
    }

    /// The portal room currently holding guardian `guid`, if any.
    fn portal_of_guardian(&self, guid: ObjectGuid) -> Option<usize> {
        self.portals
            .iter()
            .position(|room| room.guardians.contains(&guid))
    }

    /// Rattlegore's death (the wing's "graduation") clears the entrance room: the dense undead packs
    /// that guarded it are despawned and replaced with four sparser corner groups plus a fresh
    /// necrofiend, so the cleared wing reads as emptied. One-shot. upstream: `DoRespawnEntranceRoom`,
    /// driven by `SetData(TYPE_RATTLEGORE, DONE)` and re-checked on
    /// [`on_player_enter`](MapScript::on_player_enter) (a mid-run join / reload into a saved-dead
    /// state) — idempotent via the `room_reset` one-shot guard. upstream: also `OnPlayerEnter` →
    /// `DoRespawnEntranceRoom`.
    fn respawn_entrance_room(&mut self) {
        if self.room_reset {
            return;
        }
        self.room_reset = true;

        // Despawn the dense guard packs already standing in the room (the necrofiend is not tracked,
        // so it is left in place). upstream: the `m_sEntranceRoomGuids` `ForcedDespawn` loop.
        for &guid in &self.entrance_room_guids {
            self.pending.push(MapEffect::ForcedDespawnCreature(guid));
        }
        self.entrance_room_guids.clear();

        // Four sparser corner groups (the first sixteen spawn points, four to a group): 2 Risen
        // Aberrations, 1 Diseased Ghoul, and a fourth that is a Reanimated Corpse or a second Diseased
        // Ghoul — shuffled across the group's four points. The summons despawn on death (`despawn_ms:
        // 0` + no summoner = `TEMPSPAWN_DEAD_DESPAWN`). upstream: the `MAX_GROUPS` × `MAX_NPC_PER_GROUP`
        // summon loop with the per-group `std::shuffle`.
        let mut rng = rand::rng();
        for group in ENTRANCE_ROOM_SPAWNS.as_chunks::<MAX_NPC_PER_GROUP>().0 {
            let fourth = if urand(0, 1) == 0 {
                NPC_REANIMATED_CORPSE
            } else {
                NPC_DISEASED_GHOUL
            };
            let mut mobs = [
                NPC_RISEN_ABERRATION,
                NPC_RISEN_ABERRATION,
                NPC_DISEASED_GHOUL,
                fourth,
            ];
            mobs.shuffle(&mut rng);
            for (&point, &entry) in group.iter().zip(mobs.iter()) {
                self.pending.push(MapEffect::SummonCreatureAt {
                    entry,
                    position: entrance_spawn(point),
                    despawn_ms: 0,
                });
            }
        }

        // A necrofiend (the trailing seventeenth point) joins the packs, patrolling its shared
        // `creature_movement_template` path (path 0). upstream: the trailing `NPC_NECROFIEND` summon
        // + `MoveWaypoint()`.
        if let Some(&point) = ENTRANCE_ROOM_SPAWNS.last() {
            self.pending.push(MapEffect::SummonCreatureOnPath {
                entry: NPC_NECROFIEND,
                position: entrance_spawn(point),
                despawn_ms: 0,
                path_id: NECROFIEND_PATH_ID,
                run: false,
                remove_npc_flags: 0,
                // `pSummoner` is the entering player, not a creature: no creature spawner.
                // upstream: `DoRespawnEntranceRoom(Player* pSummoner)`.
                summoner: shared::ObjectGuid::EMPTY,
            });
        }
    }

    /// The Dawn Gambit's single re-entrant entry point: an unlit fuse (`None`) is armed for 12 s and
    /// nothing else happens; any other entry — the `update` burn-down, or a second Dawn's Gambit
    /// flask used while the fuse still runs — spends the fuse and looses the transform immediately.
    /// upstream: `HandleDawnGambitEvent`'s `if (m_uiGambitTransformTimer == 0)` two-phase timer.
    fn handle_dawn_gambit_event(&mut self) {
        if self.gambit_timer_ms.is_none() {
            self.gambit_timer_ms = Some(GAMBIT_DELAY_MS);
            return;
        }
        self.gambit_timer_ms = None;
        self.fire_dawn_gambit();
    }

    /// Looses the Dawn Gambit when its fuse burns out: every Viewing Room student turns Scourge,
    /// stands, mills about, and self-casts the transform; Marduk and Vectus turn hostile too (Vectus
    /// jeering). upstream: `HandleDawnGambitEvent`.
    fn fire_dawn_gambit(&mut self) {
        let students = self.viewing_room_students.clone();
        for student in students {
            self.pending.push(MapEffect::SetCreatureFactionTemporary {
                guid: student,
                faction: FACTION_SCOURGE,
                flags: TEMPFACTION_RESTORE_RESPAWN,
            });
            self.pending.push(MapEffect::SetCreatureStandState {
                guid: student,
                state: UNIT_STAND_STATE_STAND,
            });
            self.pending.push(MapEffect::CreatureWanderAround {
                guid: student,
                radius: GAMBIT_WANDER_RADIUS,
            });
            self.pending.push(MapEffect::CreatureCastSpell {
                caster: student,
                target: student,
                spell: SPELL_STUDENT_TRANSFORM,
            });
        }
        if let Some(marduk) = self.marduk {
            self.pending.push(MapEffect::SetCreatureFactionTemporary {
                guid: marduk,
                faction: FACTION_SCOURGE,
                flags: TEMPFACTION_RESTORE_RESPAWN,
            });
        }
        if let Some(vectus) = self.vectus {
            self.pending.push(MapEffect::SetCreatureFactionTemporary {
                guid: vectus,
                faction: FACTION_SCOURGE,
                flags: TEMPFACTION_RESTORE_RESPAWN,
            });
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: vectus,
                text_id: YELL_VECTUS_GAMBIT,
            });
        }
    }
}

impl MapScript for InstanceScholomance {
    fn set_data(&mut self, kind: u32, value: u32) {
        // A shadow-portal room event (5618-5623) seals that room's gate behind the teleported player.
        // upstream: `ProcessEventId_event_spell_gandling_shadow_portal` → `HandlePortalEvent(SPECIAL)`.
        if let Some(idx) = PORTAL_EVENTS.iter().position(|&event| event == kind) {
            if value == ENCOUNTER_SPECIAL {
                self.current_portal = Some(idx);
                self.seal_portal(idx);
            }
            return;
        }
        // The Dawn Gambit (the Dawn's Gambit flask's `SEND_EVENT` 5140): arm a 12-second fuse that
        // `update` burns down before the transform. `HandleDawnGambitEvent` is re-entrant on one
        // timer: a zero timer arms the fuse and returns, and any other entry — the `Update`
        // burn-down *or a second flask used mid-fuse* — clears it and transforms the room at once.
        // upstream: `HandleDawnGambitEvent`.
        if kind == EVENT_ID_DAWN_GAMBIT {
            self.handle_dawn_gambit_event();
            return;
        }
        let prev = self.slot(kind);
        if let Ok(index) = usize::try_from(kind)
            && let Some(slot) = self.encounter.get_mut(index)
        {
            *slot = value;
        } else {
            return;
        }
        // Each gated encounter drives its gate on the pull (sealing the room), on a wipe, and on the
        // boss's death. The pull/wipe transitions toggle it (`DoUseDoorOrButton`), so the
        // open→sealed→open arc falls out of one call per non-terminal transition. The DONE terminal
        // is NOT a toggle: a death must ALWAYS leave the gate open, so it force-opens deterministically
        // rather than relying on latch parity. That parity is fragile: the wing gates spawn OPEN
        // (`startOpen=1`), so a pull seals them and a blind death-toggle reopens them — but Ras's gate
        // 177370 spawns CLOSED (`startOpen=0`, and no dbscript/spell ever opens it upstream), so its
        // pull-toggle OPENS it and a blind death-toggle would *close* it, trapping the raid (#61). The
        // same inversion hits a wing gate whenever its shared shadow-portal latch desyncs or the
        // seal-on-pull hook never fired before the kill (#62). Forcing DONE open covers every case.
        // Rattlegore has no gate (his reward is the entrance-room reseed, handled below).
        // upstream: the `DoUseDoorOrButton(gate)` in each `SetData` arm — a death always leaves it open.
        if let Some(gate) = gate_for_type(kind) {
            if value == ENCOUNTER_DONE {
                self.pending.push(MapEffect::SetDoorOpen {
                    entry: gate,
                    open: true,
                });
            } else if matches!(value, ENCOUNTER_IN_PROGRESS | ENCOUNTER_FAIL) {
                // Kirtonos's balcony gate is shut by DB-scripts at load, so the first pull must not
                // toggle it open — only a fail, or a re-pull after a wipe does (his death force-opens
                // above). upstream: the `if (m_auiEncounter[uiType] != FAIL && uiData == IN_PROGRESS)
                // return;` guard.
                let kirtonos_first_pull = kind == TYPE_KIRTONOS
                    && value == ENCOUNTER_IN_PROGRESS
                    && prev != ENCOUNTER_FAIL;
                if !kirtonos_first_pull {
                    self.pending.push(MapEffect::UseDoorOrButton(gate));
                }
            }
        }
        // Rattlegore has no gate; his death reseeds the entrance room instead. upstream: the
        // `SetData(TYPE_RATTLEGORE, DONE)` → `DoRespawnEntranceRoom` arm.
        if value == ENCOUNTER_DONE && kind == TYPE_RATTLEGORE {
            self.respawn_entrance_room();
        }
        // Once all six wings are down, Darkmaster Gandling is summoned (once).
        if self.gandling == GandlingSummon::NotSummoned
            && GANDLING_WING_TYPES
                .iter()
                .all(|&wing| self.slot(wing) == ENCOUNTER_DONE)
        {
            self.gandling = GandlingSummon::Pending;
            self.pending.push(MapEffect::SummonCreatureAt {
                entry: NPC_DARKMASTER_GANDLING,
                position: GANDLING_SPAWN,
                despawn_ms: 0,
            });
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.slot(kind)
    }

    fn on_player_enter(&mut self, _player: ObjectGuid, _quest_status: &dyn Fn(u32) -> u8) {
        // A player entering an instance whose Rattlegore is already dead finds the entrance room
        // already cleared (a mid-run join, or a reload into a saved-dead state). The reseed is
        // one-shot (`room_reset`), so this is idempotent. upstream: `OnPlayerEnter` →
        // `DoRespawnEntranceRoom` when `GetData(TYPE_RATTLEGORE) == DONE`.
        if self.slot(TYPE_RATTLEGORE) == ENCOUNTER_DONE {
            self.respawn_entrance_room();
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // A gate spawning into an instance where its boss is already dead opens at once (reload).
        // Force-opened, not toggled: a bare `UseDoorOrButton` inverts on a `startOpen` wing gate
        // (spawns open → the toggle would *close* a dead boss's gate), the same latch-parity trap as
        // the death terminal. upstream: a reload into a saved-DONE state must leave the gate open.
        if let Some(kind) = (0..u32::try_from(MAX_ENCOUNTER).unwrap_or(0))
            .find(|&kind| gate_for_type(kind) == Some(entry))
            && self.slot(kind) == ENCOUNTER_DONE
        {
            self.pending
                .push(MapEffect::SetDoorOpen { entry, open: true });
        }
        // The Viewing Room door stands open in a reloaded instance whose Rattlegore is already dead
        // (a permanent open, mirroring `SetGoState(GO_STATE_ACTIVE)` — held, not auto-resetting). In
        // normal flow it is opened by the dropped Viewing Room Key, an item/loot-driven path that is
        // not scripted here. upstream: OnObjectCreate's `GO_VIEWING_ROOM_DOOR` arm.
        if entry == GO_VIEWING_ROOM_DOOR && self.slot(TYPE_RATTLEGORE) == ENCOUNTER_DONE {
            self.pending
                .push(MapEffect::SetDoorOpen { entry, open: true });
        }
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, position: Position) {
        // A Risen Guardian summoned by the most-recent shadow portal joins that room's roster.
        // upstream: OnCreatureCreate inserting into `m_mGandlingData[m_uiGandlingEvent].m_sAddGuids`.
        if entry == NPC_RISEN_GUARDIAN
            && let Some(idx) = self.current_portal
            && let Some(room) = self.portals.get_mut(idx)
        {
            room.guardians.push(guid);
        }
        // Track the dense entrance-room guard packs (only those standing inside the room volume, and
        // only while Rattlegore still lives) so his death can despawn them. upstream: OnCreatureCreate
        // inserting the in-volume guards into `m_sEntranceRoomGuids`.
        if matches!(
            entry,
            NPC_RISEN_ABERRATION | NPC_DISEASED_GHOUL | NPC_REANIMATED_CORPSE
        ) && self.slot(TYPE_RATTLEGORE) != ENCOUNTER_DONE
            && in_entrance_room(&position)
        {
            self.entrance_room_guids.push(guid);
        }
        // The freshly summoned Darkmaster arrives: while Winter Veil runs he dons his festive guise
        // (a plain self-cast, `TRIGGERED_NONE`), and he announces himself. The yell rides only the
        // script's own six-wing summon (upstream skips it for the `bByPlayerEnter` re-summon — a
        // path this port does not have yet — and a GM spawn takes neither). upstream:
        // `DoSpawnGandlingIfCan` — `CastSpell(SPELL_XMAS_GANDLING)` under
        // `IsHolidayActive(HOLIDAY_FEAST_OF_WINTER_VEIL)`, then `DoScriptText(SAY_GANDLING_SPAWN)`.
        if entry == NPC_DARKMASTER_GANDLING && self.gandling == GandlingSummon::Pending {
            self.gandling = GandlingSummon::Arrived;
            if self.winter_veil {
                self.pending.push(MapEffect::CreatureCastSpell {
                    caster: guid,
                    target: guid,
                    spell: SPELL_XMAS_GANDLING,
                });
            }
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid,
                text_id: SAY_GANDLING_SPAWN,
            });
        }
        // Track the Viewing Room actors so the Dawn Gambit can wake them. upstream: OnCreatureCreate's
        // `NPC_SCHOLOMANCE_STUDENT` / `NPC_VECTUS` / `NPC_MARDUK_BLACKPOOL` arms.
        match entry {
            NPC_SCHOLOMANCE_STUDENT => self.viewing_room_students.push(guid),
            NPC_MARDUK_BLACKPOOL => self.marduk = Some(guid),
            NPC_VECTUS => self.vectus = Some(guid),
            _ => {}
        }
    }

    fn update(&mut self, diff: u32) {
        // Burn down the Dawn Gambit fuse; when it expires the Viewing Room transforms.
        // upstream: `instance_scholomance::Update` → `HandleDawnGambitEvent`.
        if let Some(remaining) = self.gambit_timer_ms {
            if remaining <= diff {
                self.gambit_timer_ms = None;
                self.fire_dawn_gambit();
            } else {
                self.gambit_timer_ms = Some(remaining - diff);
            }
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: OnCreatureDeath completes the slain boss's encounter.
        if let Some(kind) = type_for_boss(entry) {
            self.set_data(kind, ENCOUNTER_DONE);
            return;
        }
        // A Risen Guardian dying drops it from its room; clearing the last one reopens the gate.
        // upstream: OnCreatureDeath erasing the guid, then `HandlePortalEvent(DONE)` when empty.
        if entry == NPC_RISEN_GUARDIAN
            && let Some(idx) = self.portal_of_guardian(guid)
        {
            if let Some(room) = self.portals.get_mut(idx) {
                room.guardians.retain(|&g| g != guid);
            }
            if self
                .portals
                .get(idx)
                .is_some_and(|room| room.guardians.is_empty())
            {
                self.reopen_portal(idx);
            }
        }
    }

    fn on_creature_enter_combat(&mut self, entry: u32, guid: ObjectGuid) {
        // A boss pull seals its room. Gandling drives its own gate from its AI (`aggro`/`on_evade`),
        // so it is excluded here to avoid a double toggle. upstream: each `boss_*` `Aggro()` →
        // `SetData(TYPE, IN_PROGRESS)`.
        if let Some(kind) = type_for_boss(entry)
            && kind != TYPE_GANDLING
        {
            self.set_data(kind, ENCOUNTER_IN_PROGRESS);
        }
        // Re-engaging a room's surviving Risen Guardians re-seals its gate (a wipe reopened it; the
        // pull walls the player back in). `seal_portal` only fires when the gate stands open, so a
        // pull mid-event is a no-op — the toggle-if-open upstream expresses with `!m_bIsActive`.
        // upstream: OnCreatureEnterCombat's `NPC_RISEN_GUARDIAN` arm →
        // `HandlePortalEvent(event, IN_PROGRESS)`.
        if entry == NPC_RISEN_GUARDIAN
            && let Some(idx) = self.portal_of_guardian(guid)
        {
            self.seal_portal(idx);
        }
    }

    fn on_creature_evade(&mut self, entry: u32, guid: ObjectGuid) {
        // A wiped boss fight reopens its sealed room (Gandling excepted — its AI signals FAIL itself).
        // upstream: each `boss_*` `JustReachedHome()` → `SetData(TYPE, FAIL)`.
        if let Some(kind) = type_for_boss(entry)
            && kind != TYPE_GANDLING
        {
            self.set_data(kind, ENCOUNTER_FAIL);
        }
        // A wipe in a shadow-portal room: the trapped guardians reset, so reopen their room's gate
        // rather than leave a fresh player walled out. upstream: OnCreatureEvade →
        // `HandlePortalEvent(FAIL)`.
        if entry == NPC_RISEN_GUARDIAN
            && let Some(idx) = self.portal_of_guardian(guid)
        {
            self.reopen_portal(idx);
        }
    }

    fn on_event_happened(&mut self, event_id: u16, activate: bool, _resume: bool) {
        // Track the Feast of Winter Veil (game_event 2, holiday 141) so a mid-holiday Gandling
        // summon takes his festive guise. upstream:
        // `IsHolidayActive(HOLIDAY_FEAST_OF_WINTER_VEIL)`.
        if event_id == GAME_EVENT_WINTER_VEIL {
            self.winter_veil = activate;
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

/// upstream: the `SPELL_*` of `boss_jandice_barov` (the standalone illusion boss).
const SPELL_CURSE_OF_BLOOD: u32 = 16_098;
const SPELL_SPREAD_ILLUSIONS: u32 = 17_772;
const SPELL_SUMMON_ILLUSIONS: u32 = 17_773;
const SPELL_SPREAD_JANDICE: u32 = 17_774;
const SPELL_BANISH: u32 = 8_994;

/// upstream: `boss_jandicebarovAI` — Jandice Barov: Curse of Blood, Banish on a random foe, and a
/// wave of summoned illusions (each spreading out on spawn). Standalone (no instance coupling).
#[expect(clippy::struct_field_names)]
pub struct JandiceBarovAi {
    curse_of_blood_ms: u32,
    illusion_ms: u32,
    banish_ms: u32,
}

impl Default for JandiceBarovAi {
    fn default() -> Self {
        JandiceBarovAi {
            curse_of_blood_ms: 5_000,
            illusion_ms: 15_000,
            banish_ms: urand(9_000, 13_000),
        }
    }
}

impl CreatureScript for JandiceBarovAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = JandiceBarovAi::default();
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // Each summoned illusion immediately spreads itself out. upstream: `JustSummoned` →
        // `pSummoned->CastSpell(pSummoned, SPELL_SPREAD_ILLUSIONS, TRIGGERED_OLD_TRIGGERED)`
        // (boss_jandice_barov.cpp:54).
        ctx.creature_cast_triggered_at_self(summon, SPELL_SPREAD_ILLUSIONS);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Curse of Blood (an AoE attack-power curse).
        if self.curse_of_blood_ms <= diff {
            if ctx.cast(me, SPELL_CURSE_OF_BLOOD) {
                self.curse_of_blood_ms = urand(30_000, 35_000);
            }
        } else {
            self.curse_of_blood_ms -= diff;
        }
        // Banish a random foe other than the main tank. upstream:
        // `SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 1)`.
        if self.banish_ms <= diff {
            if let Some(target) = ctx.random_attacker_skip_top()
                && ctx.cast(target, SPELL_BANISH)
            {
                self.banish_ms = urand(17_000, 21_000);
            }
        } else {
            self.banish_ms -= diff;
        }
        // Summon the illusion wave and blur which one is the real Jandice.
        if self.illusion_ms <= diff {
            if ctx.cast(me, SPELL_SUMMON_ILLUSIONS) {
                ctx.cast(me, SPELL_SPREAD_JANDICE);
                self.illusion_ms = 25_000;
            }
        } else {
            self.illusion_ms -= diff;
        }
    }
}

// ── boss_darkmaster_gandling ───────────────────────────────────────────────────────────────────
// upstream: boss_darkmaster_gandling.cpp. The headmaster fights as a shadow-caster — Arcane Missiles,
// a self Shadow Shield, and a periodic Curse — and every so often (while above 3% so a yanked player
// can still loot) opens a Shadow Portal on a random raider, teleporting them into one of the six boss
// rooms (and wiping his threat on them). The teleport + the Risen Guardian summon ride the spell
// chain: ShadowPortal (17950) → one of six room spells → that spell's TELEPORT_UNITS + SEND_EVENT →
// the room event's dbscript summons the guardians on the displaced player.

const SPELL_ARCANE_MISSILES: u32 = 15_790;
const SPELL_SHADOW_SHIELD: u32 = 12_040;
const SPELL_CURSE_SD: u32 = 18_702;
const SPELL_SHADOW_PORTAL: u32 = 17_950;
/// The minimum health fraction at which he still opens portals (`health_pct` is 0.0–1.0) — below it
/// a teleported player could not get back to loot. upstream: `GetHealthPercent() > 3.0f`.
const GANDLING_PORTAL_MIN_HP: f32 = 0.03;

/// Whether the headmaster still opens Shadow Portals. upstream:
/// `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/scholomance/boss_darkmaster_gandling.cpp`
/// `boss_darkmaster_gandlingAI::UpdateAI`'s `m_creature->GetHealthPercent() > 3.0f`.
fn gandling_opens_portals(health_pct: f32) -> bool {
    health_pct > GANDLING_PORTAL_MIN_HP
}

/// The six room-teleport spells Shadow Portal fires at random; each teleports its target to a boss
/// room and sends that room's guardian-summon event. upstream: `SpellEffects.cpp` `case 17950`'s
/// `spell_list` (17863/17939/17943/17944/17946/17948).
const SHADOW_PORTAL_ROOMS: [u32; 6] = [17_863, 17_939, 17_943, 17_944, 17_946, 17_948];

/// upstream: `boss_darkmaster_gandlingAI`.
#[expect(clippy::struct_field_names)]
pub struct GandlingAi {
    arcane_missiles_ms: u32,
    shadow_shield_ms: u32,
    curse_ms: u32,
    teleport_ms: u32,
}

impl Default for GandlingAi {
    fn default() -> Self {
        GandlingAi {
            arcane_missiles_ms: 4_500,
            shadow_shield_ms: 12_000,
            curse_ms: 2_000,
            teleport_ms: 16_000,
        }
    }
}

impl CreatureScript for GandlingAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = GandlingAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_GANDLING, ENCOUNTER_IN_PROGRESS);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_GANDLING, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(victim) = ctx.victim() else {
            return;
        };
        let me = ctx.me();

        if self.arcane_missiles_ms <= diff {
            if ctx.cast(victim, SPELL_ARCANE_MISSILES) {
                self.arcane_missiles_ms = 8_000;
            }
        } else {
            self.arcane_missiles_ms -= diff;
        }

        if self.shadow_shield_ms <= diff {
            if ctx.cast(me, SPELL_SHADOW_SHIELD) {
                self.shadow_shield_ms = urand(14_000, 28_000);
            }
        } else {
            self.shadow_shield_ms -= diff;
        }

        if self.curse_ms <= diff {
            if ctx.cast(victim, SPELL_CURSE_SD) {
                self.curse_ms = urand(15_000, 27_000);
            }
        } else {
            self.curse_ms -= diff;
        }

        // Shadow Portal: yank a random raider into a boss room (and wipe his threat on them) — only
        // while above 3% so the teleported player can still return to loot. upstream: the
        // `GetHealthPercent() > 3.0f` teleport arm with `modifyThreatPercent(pTarget, -100)`.
        if gandling_opens_portals(ctx.health_pct()) {
            if self.teleport_ms <= diff {
                if let Some(target) = ctx.random_player_attacker()
                    && ctx.cast(target, SPELL_SHADOW_PORTAL)
                {
                    ctx.modify_threat_pct(target, -100);
                    self.teleport_ms = urand(20_000, 35_000);
                }
            } else {
                self.teleport_ms -= diff;
            }
        }
    }
}

/// `Shadow Portal` (17950): the dummy effect flings its target into a random one of the six boss
/// rooms — Gandling re-casts a random room-teleport spell (which teleports the player there and sends
/// that room's guardian-summon event). upstream: `SpellEffects.cpp` `case 17950` (the `spell_list`
/// random `CastSpell`).
pub struct ShadowPortal;

impl SpellScript for ShadowPortal {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let target = ctx.me();
        if let Some(&room) = SHADOW_PORTAL_ROOMS.choose(&mut rand::rng()) {
            ctx.creature_cast_triggered(caster, target, room);
        }
    }
}

/// `event_spell_gandling_shadow_portal` for one of the six room events (5618-5623): a room-teleport
/// spell's `SEND_EVENT` tells the instance to seal that room's gate behind the teleported player; the
/// same event's dbscript then summons the Risen Guardians (which the instance binds to the room).
/// Bound per event id so the (event-id-less) [`EventCtx`] knows which room fired. upstream:
/// `ProcessEventId_event_spell_gandling_shadow_portal` → `HandlePortalEvent(SPECIAL)`.
pub struct GandlingPortal {
    /// The room event id this binding fires for. upstream: the matched `aGandlingEvents` entry.
    pub event_id: u32,
}

impl EventScript for GandlingPortal {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        ctx.map_set_data(self.event_id, ENCOUNTER_SPECIAL);
    }
}

/// `dawn_gambit` (event 5140): using the Dawn's Gambit flask near the Viewing Room raises this
/// `SEND_EVENT`, arming the instance's transform fuse. upstream: `ProcessEventId_dawn_gambit` →
/// `HandleDawnGambitEvent`.
pub struct DawnGambit;

impl EventScript for DawnGambit {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        ctx.map_set_data(EVENT_ID_DAWN_GAMBIT, ENCOUNTER_SPECIAL);
    }
}

// ── npc_spectral_tutor ───────────────────────────────────────────────────────────────────────────
// upstream: scholomance.cpp `npc_spectral_tutor`. A caster trash mob — Mana Burn, Silence, and a
// brief Image Projection during which it cannot be pulled off its target (it stops acting for ~1 s
// then heals itself).

const SPELL_IMAGE_PROJECTION: u32 = 17_651;
const SPELL_IMAGE_PROJECTION_HEAL: u32 = 17_652;
/// The triggered companion of the projection: a summon-wild of the tutor's image (creature 11263).
/// upstream: `SPELL_IMAGE_PROJECTION_SUMMON`.
const SPELL_IMAGE_PROJECTION_SUMMON: u32 = 17_653;
const SPELL_MANA_BURN: u32 = 17_630;
const SPELL_SILENCE: u32 = 12_528;

/// upstream: `npc_spectral_tutorAI`.
#[expect(clippy::struct_field_names)]
pub struct SpectralTutorAi {
    /// Mana Burn cooldown. upstream: `m_uiManaBurnTimer`.
    mana_burn_ms: u32,
    /// Silence cooldown. upstream: `m_uiSilenceTimer`.
    silence_ms: u32,
    /// Time to the next Image Projection. upstream: `m_uiProjectionTimer`.
    projection_ms: u32,
    /// While non-zero, an Image Projection is up: the tutor only counts down to its self-heal and
    /// will not evade. upstream: `m_uiProjEndTimer`.
    proj_end_ms: u32,
}

impl Default for SpectralTutorAi {
    fn default() -> Self {
        SpectralTutorAi {
            mana_burn_ms: urand(4_000, 19_000),
            silence_ms: urand(0, 3_000),
            projection_ms: urand(12_000, 13_000),
            proj_end_ms: 0,
        }
    }
}

impl CreatureScript for SpectralTutorAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = SpectralTutorAi::default();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // During Image Projection the tutor only waits out the heal — no other actions, no evade
        // (the combat-script suspension stands in for the upstream `EnterEvadeMode` override).
        if self.proj_end_ms != 0 {
            if self.proj_end_ms <= diff {
                if ctx.cast(me, SPELL_IMAGE_PROJECTION_HEAL) {
                    self.proj_end_ms = 0;
                    ctx.set_combat_script(false);
                }
            } else {
                self.proj_end_ms -= diff;
            }
            return;
        }
        if self.mana_burn_ms < diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_MANA_BURN)
            {
                self.mana_burn_ms = urand(9_000, 26_000);
            }
        } else {
            self.mana_burn_ms -= diff;
        }
        if self.silence_ms < diff {
            if ctx.cast(me, SPELL_SILENCE) {
                self.silence_ms = urand(12_000, 26_000);
            }
        } else {
            self.silence_ms -= diff;
        }
        if self.projection_ms < diff {
            if ctx.cast(me, SPELL_IMAGE_PROJECTION) {
                // The projection rides with a triggered summon of the tutor's image (creature
                // 11263). upstream: `DoCastSpellIfCan(SPELL_IMAGE_PROJECTION_SUMMON, CAST_TRIGGERED)`.
                ctx.cast_triggered_at_self(SPELL_IMAGE_PROJECTION_SUMMON);
                self.proj_end_ms = 1_000;
                self.projection_ms = urand(18_000, 25_000);
                ctx.set_combat_script(true);
            }
        } else {
            self.projection_ms -= diff;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use world_core::entities::{GO_STATE_ACTIVE, GO_STATE_READY, Position};
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_SPECIAL, MapEffect,
        MapScript,
    };

    use super::{
        InstanceScholomance, NPC_DARKMASTER_GANDLING, NPC_RISEN_GUARDIAN, gandling_opens_portals,
    };

    /// Darkmaster Gandling (1853) is a fixed level-62 boss pool — `creature_template.minlevelhealth`
    /// checked by number in `vanilla`.
    const GANDLING_HEALTH: u32 = 50_300;

    /// The Shadow Portal is his signature and runs for all but the last 3% of the fight; it is only
    /// withheld at the very end so a yanked raider can still walk back to the corpse.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/scholomance/boss_darkmaster_gandling.cpp`
    /// `boss_darkmaster_gandlingAI::UpdateAI`
    #[test]
    fn gandling_opens_portals_until_the_last_three_percent() {
        #[expect(
            clippy::cast_precision_loss,
            reason = "mirrors `ScriptCtx::health_pct`'s health / max_health"
        )]
        fn pct(health: u32) -> f32 {
            health as f32 / GANDLING_HEALTH as f32
        }

        assert!(
            gandling_opens_portals(pct(GANDLING_HEALTH)),
            "a full-health headmaster must still portal"
        );
        assert!(gandling_opens_portals(pct(GANDLING_HEALTH / 2)));
        // 3% of 50_300 is 1509: on it he stops (strict `>`), one point above it he still portals.
        assert!(gandling_opens_portals(pct(1_510)));
        assert!(!gandling_opens_portals(pct(1_509)));
        assert!(!gandling_opens_portals(pct(1)));
    }

    /// A throwaway spawn position (the portal logic ignores where its guardians stand).
    fn origin() -> Position {
        Position {
            map: 289,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// A faithful mini-model of the engine's door arms (`World::apply_map_effects` →
    /// `use_door_or_button` / `reset_door_or_button` / `set_door_open`), so a test can drive
    /// Scholomance's queued [`MapEffect`]s end-to-end and assert the resulting `GO_STATE` the live map
    /// would compute — not merely that an effect was emitted. Every Scholo gate has
    /// `autoCloseTime == 0`, so a *used* door latches with no timer: the sim needs no clock, only
    /// `door_resets` membership. upstream:
    /// `GameObject::UseDoorOrButton`/`ResetDoorOrButton`/`SwitchDoorOrButton`.
    struct DoorSim {
        /// gate entry → visible state (`GO_STATE_ACTIVE` open, `GO_STATE_READY` closed).
        state: HashMap<u32, u8>,
        /// gate entries currently latched (membership in the engine's `door_resets`).
        door_resets: HashSet<u32>,
    }

    impl DoorSim {
        fn new() -> Self {
            DoorSim {
                state: HashMap::new(),
                door_resets: HashSet::new(),
            }
        }

        /// A DB-spawned gate at its `data0` startOpen state (open = `GO_STATE_ACTIVE`).
        fn spawn(&mut self, gate: u32, open: bool) {
            self.state.insert(
                gate,
                if open {
                    GO_STATE_ACTIVE
                } else {
                    GO_STATE_READY
                },
            );
        }

        /// A gate left OPEN and latched by an earlier path (present in `door_resets`) — e.g. a wing
        /// gate the shared shadow-portal toggle opened, or a GM open. Used to prove the death
        /// terminal ends OPEN regardless of the latch parity at pull time. (Ras's own gate has no
        /// upstream opener — it simply spawns closed.)
        fn latch_open(&mut self, gate: u32) {
            self.state.insert(gate, GO_STATE_ACTIVE);
            self.door_resets.insert(gate);
        }

        fn toggle(&mut self, gate: u32) {
            let slot = self.state.entry(gate).or_insert(GO_STATE_READY);
            *slot = if *slot == GO_STATE_READY {
                GO_STATE_ACTIVE
            } else {
                GO_STATE_READY
            };
        }

        fn apply(&mut self, effect: &MapEffect) {
            match *effect {
                // A used door toggles + latches; an already-latched one resets (toggles back +
                // unlatches). This is the single `door_resets` truth both the boss and portal paths
                // share.
                MapEffect::UseDoorOrButton(gate) => {
                    if self.door_resets.remove(&gate) {
                        self.toggle(gate);
                    } else {
                        self.toggle(gate);
                        self.door_resets.insert(gate);
                    }
                }
                // Absolute visible-state set; `door_resets` is deliberately left untouched (the
                // desync the fix routes the portal path away from, and the deterministic force-open
                // the death terminal relies on).
                MapEffect::SetDoorOpen { entry, open } => {
                    self.state.insert(
                        entry,
                        if open {
                            GO_STATE_ACTIVE
                        } else {
                            GO_STATE_READY
                        },
                    );
                }
                _ => {}
            }
        }

        /// Drains and applies every effect the instance has queued.
        fn drain(&mut self, sm: &mut InstanceScholomance) {
            for effect in sm.take_effects() {
                self.apply(&effect);
            }
        }

        fn is_open(&self, gate: u32) -> bool {
            self.state.get(&gate).copied() == Some(GO_STATE_ACTIVE)
        }
    }

    #[test]
    fn rass_death_always_leaves_its_gate_open_end_to_end() {
        // #61: Ras Frostwhisper (10508) wards gate 177370, which spawns CLOSED (data0=0) and has no
        // upstream opener (no dbscript/spell targets it). A blind toggle therefore inverts — the
        // pull opens+latches it and the death would close+unlatch it, trapping the raid. The DONE
        // terminal force-opens instead, so it must end OPEN regardless of the latch parity.
        let ras = 10_508;
        let gate = 177_370;
        let guid = shared::ObjectGuid::EMPTY;

        // The real spawn state: gate CLOSED, no pre-latch. Old toggle inverted here; force-open ends OPEN.
        let mut sim = DoorSim::new();
        sim.spawn(gate, false);
        let mut sm = InstanceScholomance::default();
        sm.on_creature_enter_combat(ras, guid);
        sim.drain(&mut sm);
        sm.on_creature_death(ras, guid);
        sim.drain(&mut sm);
        assert!(
            sim.is_open(gate),
            "a closed-spawn gate ends OPEN on the boss's death"
        );

        // Parity guard: even if the gate were already latched OPEN at pull time (the state a shared
        // shadow-portal toggle can leave a wing gate in), the pull seals and the death still ends OPEN.
        let mut sim = DoorSim::new();
        sim.latch_open(gate);
        let mut sm = InstanceScholomance::default();
        sm.on_creature_enter_combat(ras, guid);
        sim.drain(&mut sm);
        assert!(!sim.is_open(gate), "the pull seals a latched-open gate");
        sm.on_creature_death(ras, guid);
        sim.drain(&mut sm);
        assert!(sim.is_open(gate), "the death re-opens it");
    }

    #[test]
    fn a_wing_bosss_death_opens_its_gate_even_without_a_seal_on_pull() {
        // #62: Instructor Malicia (10505) wards the start-OPEN wing gate 177375. If the seal-on-pull
        // hook never ran (the engine raises Aggro only when the boss RETALIATES), the gate is still
        // open at death; the old DONE toggle then CLOSED it (open→toggle→closed), trapping the raid.
        // The deterministic force-open must leave it open regardless of the seal-on-pull.
        let mut sim = DoorSim::new();
        sim.spawn(177_375, true);
        let mut sm = InstanceScholomance::default();
        sm.on_creature_death(10_505, shared::ObjectGuid::EMPTY);
        sim.drain(&mut sm);
        assert!(sim.is_open(177_375), "a wing boss's death opens its gate");
    }

    #[test]
    fn a_portal_cycle_reopens_a_dead_wing_bosss_shared_gate() {
        // #62: gate 177375 is shared between Malicia's encounter and the Malicia-room shadow portal
        // (event 5620). After she is dead, Gandling flings a player into her room; the seal and the
        // reopen must ride the SAME door_resets truth as her encounter, or the latch desyncs and the
        // gate never reopens (the re-reported bug).
        let gate = 177_375;
        let guid = shared::ObjectGuid::EMPTY;
        let mut sim = DoorSim::new();
        sim.spawn(gate, true);
        let mut sm = InstanceScholomance::default();

        // Her fight: pull seals, death opens.
        sm.on_creature_enter_combat(10_505, guid);
        sim.drain(&mut sm);
        assert!(!sim.is_open(gate), "her pull seals the room");
        sm.on_creature_death(10_505, guid);
        sim.drain(&mut sm);
        assert!(sim.is_open(gate), "her death opens the gate");

        // Gandling's portal into her (boss-dead) room seals it behind the teleported player.
        sm.set_data(5_620, ENCOUNTER_SPECIAL);
        sim.drain(&mut sm);
        assert!(!sim.is_open(gate), "the portal reseals the shared gate");

        // A guardian spawns and is killed → the gate reopens.
        let g = shared::ObjectGuid::from_raw(1);
        sm.on_creature_create(NPC_RISEN_GUARDIAN, g, origin());
        sm.on_creature_death(NPC_RISEN_GUARDIAN, g);
        sim.drain(&mut sm);
        assert!(
            sim.is_open(gate),
            "clearing the guardians reopens the shared gate"
        );
    }

    #[test]
    fn a_reload_into_a_saved_dead_state_opens_a_start_open_wing_gate() {
        // A start-OPEN wing gate spawning into an instance whose boss is already dead must be
        // force-opened, not toggled: a bare toggle would CLOSE it (open→toggle→closed).
        let mut sim = DoorSim::new();
        let mut sm = InstanceScholomance::default();
        sm.set_data(super::TYPE_MALICIA, ENCOUNTER_DONE);
        let _ = sm.take_effects();
        sim.spawn(177_375, true);
        sm.on_object_create(177_375, shared::ObjectGuid::EMPTY);
        sim.drain(&mut sm);
        assert!(
            sim.is_open(177_375),
            "a dead boss's gate stays open on reload"
        );
    }

    #[test]
    fn pulling_a_boss_seals_its_gate_and_a_wipe_reopens_it() {
        // Arrange: Ras Frostwhisper (10508) wards gate 177370.
        let mut sm = InstanceScholomance::default();

        // Act: the pull seals the room; a wipe reopens it. (`UseDoorOrButton` is a toggle, so each
        // transition emits one.)
        sm.on_creature_enter_combat(10_508, shared::ObjectGuid::EMPTY);
        let on_pull = sm.take_effects();
        sm.on_creature_evade(10_508, shared::ObjectGuid::EMPTY);
        let on_wipe = sm.take_effects();

        // Assert
        assert!(on_pull.contains(&MapEffect::UseDoorOrButton(177_370)));
        assert!(on_wipe.contains(&MapEffect::UseDoorOrButton(177_370)));
        assert_eq!(sm.get_data(super::TYPE_RAS_FROSTWHISPER), ENCOUNTER_FAIL);
    }

    #[test]
    fn kirtonos_first_pull_leaves_his_db_shut_gate_alone() {
        // Arrange: Kirtonos (10506) — his balcony gate 175570 is shut by DB-scripts at load.
        let mut sm = InstanceScholomance::default();

        // Act: the first pull must NOT toggle the gate (it would open the shut door).
        sm.on_creature_enter_combat(10_506, shared::ObjectGuid::EMPTY);
        let first_pull = sm.take_effects();
        // But after a wipe, a re-pull does toggle it.
        sm.on_creature_evade(10_506, shared::ObjectGuid::EMPTY);
        sm.take_effects();
        sm.on_creature_enter_combat(10_506, shared::ObjectGuid::EMPTY);
        let re_pull = sm.take_effects();

        // Assert
        assert!(!first_pull.contains(&MapEffect::UseDoorOrButton(175_570)));
        assert!(re_pull.contains(&MapEffect::UseDoorOrButton(175_570)));
    }

    #[test]
    fn gandling_drives_his_own_gate_without_a_double_toggle() {
        // Arrange / Act: the enter-combat hook must skip Gandling — his AI signals IN_PROGRESS, so a
        // hook toggle would double it. He has no gate emitted from the hook.
        let mut sm = InstanceScholomance::default();
        sm.on_creature_enter_combat(NPC_DARKMASTER_GANDLING, shared::ObjectGuid::EMPTY);

        // Assert: the hook is a no-op for Gandling.
        assert!(sm.take_effects().is_empty());
        assert_ne!(sm.get_data(super::TYPE_GANDLING), ENCOUNTER_IN_PROGRESS);
    }

    #[test]
    fn clearing_the_six_wings_summons_gandling_once() {
        // Arrange: kill the six Gandling-room bosses.
        let mut sm = InstanceScholomance::default();
        let wings = [10_505, 11_261, 10_901, 10_507, 10_504, 10_502];
        let mut summoned = 0;
        for (i, boss) in wings.iter().enumerate() {
            sm.on_creature_death(*boss, shared::ObjectGuid::EMPTY);
            for effect in sm.take_effects() {
                if matches!(
                    effect,
                    MapEffect::SummonCreatureAt {
                        entry: NPC_DARKMASTER_GANDLING,
                        ..
                    }
                ) {
                    summoned += 1;
                }
            }
            // Only the sixth kill should summon him.
            if i < 5 {
                assert_eq!(summoned, 0, "Gandling waits for all six wings");
            }
        }

        // Assert: summoned exactly once.
        assert_eq!(summoned, 1);
        // A further death does not re-summon him.
        sm.on_creature_death(10_505, shared::ObjectGuid::EMPTY);
        assert!(!sm.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureAt {
                entry: NPC_DARKMASTER_GANDLING,
                ..
            }
        )));
    }

    #[test]
    fn killing_gandling_completes_his_slot() {
        let mut sm = InstanceScholomance::default();
        sm.on_creature_death(NPC_DARKMASTER_GANDLING, shared::ObjectGuid::EMPTY);
        assert_eq!(sm.get_data(super::TYPE_GANDLING), ENCOUNTER_DONE);
    }

    #[test]
    fn the_dawn_gambit_wakes_the_viewing_room_after_its_fuse() {
        // Arrange: two students, Marduk, and Vectus stand in the Viewing Room.
        let mut sm = InstanceScholomance::default();
        let (s1, s2) = (
            shared::ObjectGuid::from_raw(10),
            shared::ObjectGuid::from_raw(11),
        );
        let marduk = shared::ObjectGuid::from_raw(12);
        let vectus = shared::ObjectGuid::from_raw(13);
        sm.on_creature_create(super::NPC_SCHOLOMANCE_STUDENT, s1, origin());
        sm.on_creature_create(super::NPC_SCHOLOMANCE_STUDENT, s2, origin());
        sm.on_creature_create(super::NPC_MARDUK_BLACKPOOL, marduk, origin());
        sm.on_creature_create(super::NPC_VECTUS, vectus, origin());

        // Act: the flask fires event 5140; nothing happens until the 12 s fuse burns down.
        sm.set_data(super::EVENT_ID_DAWN_GAMBIT, ENCOUNTER_SPECIAL);
        sm.update(5_000);
        let early = sm.take_effects();
        sm.update(super::GAMBIT_DELAY_MS);
        let on_fire = sm.take_effects();

        // Assert: the fuse holds, then every student turns Scourge and self-casts the transform.
        assert!(early.is_empty(), "the gambit waits out its fuse");
        for student in [s1, s2] {
            assert!(on_fire.contains(&MapEffect::SetCreatureFactionTemporary {
                guid: student,
                faction: super::FACTION_SCOURGE,
                flags: super::TEMPFACTION_RESTORE_RESPAWN,
            }));
            assert!(on_fire.contains(&MapEffect::CreatureCastSpell {
                caster: student,
                target: student,
                spell: super::SPELL_STUDENT_TRANSFORM,
            }));
        }
        // Marduk and Vectus join the assault, Vectus jeering.
        assert!(on_fire.contains(&MapEffect::SetCreatureFactionTemporary {
            guid: marduk,
            faction: super::FACTION_SCOURGE,
            flags: super::TEMPFACTION_RESTORE_RESPAWN,
        }));
        assert!(on_fire.contains(&MapEffect::MonsterScriptTextGuid {
            guid: vectus,
            text_id: super::YELL_VECTUS_GAMBIT,
        }));
    }

    /// A fuse that runs out exactly on a tick fires. Upstream's `Update` burns it with a strict
    /// `<`, which leaves the timer at 0 and never fires; with the port's fixed 500 ms map-script
    /// tick against the 12 000 ms fuse that would strand every gambit. Fixed here, see
    /// `UPSTREAM_BUGS.md` (A Dawn's Gambit fuse that runs out exactly on a tick never fires).
    /// upstream: `instance_scholomance::Update` (:429-438)
    #[test]
    fn a_dawn_gambit_fuse_that_runs_out_exactly_on_a_tick_fires() {
        // Arrange
        let mut sm = InstanceScholomance::default();
        let student = shared::ObjectGuid::from_raw(10);
        sm.on_creature_create(super::NPC_SCHOLOMANCE_STUDENT, student, origin());
        sm.set_data(super::EVENT_ID_DAWN_GAMBIT, ENCOUNTER_SPECIAL);
        let _ = sm.take_effects();

        // Act: one tick of exactly the fuse's length.
        sm.update(super::GAMBIT_DELAY_MS);

        // Assert
        assert!(
            sm.take_effects().contains(&MapEffect::CreatureCastSpell {
                caster: student,
                target: student,
                spell: super::SPELL_STUDENT_TRANSFORM,
            }),
            "the fuse ran out, so the room transforms"
        );
    }

    #[test]
    fn re_using_the_dawn_gambit_flask_fires_the_transform_immediately() {
        // Arrange: a student and an armed fuse with 11 s still to run.
        let mut sm = InstanceScholomance::default();
        let s1 = shared::ObjectGuid::from_raw(10);
        sm.on_creature_create(super::NPC_SCHOLOMANCE_STUDENT, s1, origin());
        sm.set_data(super::EVENT_ID_DAWN_GAMBIT, ENCOUNTER_SPECIAL);
        sm.update(1_000);
        assert!(sm.take_effects().is_empty(), "the first fuse is still lit");

        // Act: a second flask use re-enters `HandleDawnGambitEvent` with a non-zero timer, which
        // skips the arming branch and transforms the room on the spot.
        sm.set_data(super::EVENT_ID_DAWN_GAMBIT, ENCOUNTER_SPECIAL);

        // Assert: the transform lands with no further `update`, and the fuse is spent.
        assert!(sm.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::CreatureCastSpell { spell, .. } if *spell == super::SPELL_STUDENT_TRANSFORM
        )));
        sm.update(super::GAMBIT_DELAY_MS);
        assert!(
            sm.take_effects().is_empty(),
            "the spent fuse must not fire a second time"
        );
    }

    #[test]
    fn a_shadow_portal_seals_the_room_until_its_guardians_die() {
        // Arrange: the Malicia room portal fires (event 5620 → gate 177375).
        let mut sm = InstanceScholomance::default();
        sm.set_data(5620, ENCOUNTER_SPECIAL);
        let sealed = sm.take_effects();
        // Two guardians spawn behind it.
        let g1 = shared::ObjectGuid::from_raw(1);
        let g2 = shared::ObjectGuid::from_raw(2);
        sm.on_creature_create(NPC_RISEN_GUARDIAN, g1, origin());
        sm.on_creature_create(NPC_RISEN_GUARDIAN, g2, origin());

        // Act: one guardian dies (gate stays shut), then the last (gate reopens).
        sm.on_creature_death(NPC_RISEN_GUARDIAN, g1);
        let after_first = sm.take_effects();
        sm.on_creature_death(NPC_RISEN_GUARDIAN, g2);
        let after_last = sm.take_effects();

        // Assert: the portal drives the gate through the SAME toggle the boss uses (one shared
        // `door_resets` truth), so both the seal and the reopen emit `UseDoorOrButton`.
        assert!(sealed.contains(&MapEffect::UseDoorOrButton(177_375)));
        assert!(
            after_first.is_empty(),
            "the gate stays sealed while a guardian lives"
        );
        assert!(after_last.contains(&MapEffect::UseDoorOrButton(177_375)));
    }

    /// A position inside the entrance-room box volume (the first reseed corner, `> 104.0` Z).
    fn in_room() -> Position {
        Position {
            map: 289,
            zone: 0,
            x: 186.036,
            y: 94.5,
            z: 104.72,
            orientation: 0.0,
        }
    }

    #[test]
    fn rattlegores_death_clears_and_reseeds_the_entrance_room() {
        // Arrange: two in-volume guards are tracked.
        let mut sm = InstanceScholomance::default();
        let g1 = shared::ObjectGuid::from_raw(11);
        let g2 = shared::ObjectGuid::from_raw(12);
        sm.on_creature_create(super::NPC_RISEN_ABERRATION, g1, in_room());
        sm.on_creature_create(super::NPC_DISEASED_GHOUL, g2, in_room());

        // Act: Rattlegore (11622) dies.
        sm.on_creature_death(11_622, shared::ObjectGuid::EMPTY);
        let effects = sm.take_effects();

        // Assert: both tracked guards despawn, 16 group summons land, plus a patrolling necrofiend.
        assert!(effects.contains(&MapEffect::ForcedDespawnCreature(g1)));
        assert!(effects.contains(&MapEffect::ForcedDespawnCreature(g2)));
        let summons = effects
            .iter()
            .filter(|e| matches!(e, MapEffect::SummonCreatureAt { .. }))
            .count();
        assert_eq!(summons, 16, "four groups of four");
        let necrofiends = effects
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    MapEffect::SummonCreatureOnPath {
                        entry: super::NPC_NECROFIEND,
                        path_id: super::NECROFIEND_PATH_ID,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(necrofiends, 1, "the patrolling necrofiend");
    }

    #[test]
    fn the_entrance_room_reseeds_only_once() {
        // Arrange / Act: Rattlegore's slot is set DONE twice.
        let mut sm = InstanceScholomance::default();
        sm.on_creature_death(11_622, shared::ObjectGuid::EMPTY);
        let _ = sm.take_effects();
        sm.set_data(super::TYPE_RATTLEGORE, ENCOUNTER_DONE);

        // Assert: the second pass reseeds nothing.
        assert!(
            !sm.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::SummonCreatureAt { .. }))
        );
    }

    #[test]
    fn a_guard_outside_the_room_volume_is_not_tracked() {
        // Arrange: a guard standing below the room floor (outside the volume).
        let mut sm = InstanceScholomance::default();
        let outside = Position {
            z: 50.0,
            ..in_room()
        };
        let g = shared::ObjectGuid::from_raw(21);
        sm.on_creature_create(super::NPC_RISEN_ABERRATION, g, outside);

        // Act: Rattlegore dies.
        sm.on_creature_death(11_622, shared::ObjectGuid::EMPTY);

        // Assert: the out-of-volume guard is never despawned.
        assert!(
            !sm.take_effects()
                .contains(&MapEffect::ForcedDespawnCreature(g))
        );
    }

    #[test]
    fn the_viewing_room_door_opens_on_reload_once_rattlegore_is_dead() {
        // Arrange: a fresh instance — the door spawns shut.
        let mut sm = InstanceScholomance::default();
        sm.on_object_create(super::GO_VIEWING_ROOM_DOOR, shared::ObjectGuid::EMPTY);
        assert!(sm.take_effects().is_empty(), "shut while Rattlegore lives");

        // Act: Rattlegore dies, then the door respawns (reload).
        sm.on_creature_death(11_622, shared::ObjectGuid::EMPTY);
        let _ = sm.take_effects();
        sm.on_object_create(super::GO_VIEWING_ROOM_DOOR, shared::ObjectGuid::EMPTY);

        // Assert: it is held open.
        assert!(sm.take_effects().contains(&MapEffect::SetDoorOpen {
            entry: super::GO_VIEWING_ROOM_DOOR,
            open: true,
        }));
    }

    #[test]
    fn re_engaging_a_surviving_guardian_re_seals_the_room() {
        // Arrange: the Theolen room portal fires (event 5619 → gate 177377) with one guardian; the
        // raid wipes, reopening the gate.
        let mut sm = InstanceScholomance::default();
        sm.set_data(5619, ENCOUNTER_SPECIAL);
        let guardian = shared::ObjectGuid::from_raw(8);
        sm.on_creature_create(NPC_RISEN_GUARDIAN, guardian, origin());
        sm.on_creature_evade(NPC_RISEN_GUARDIAN, guardian);
        let _ = sm.take_effects();

        // Act: re-pulling the surviving guardian walls the player back in.
        sm.on_creature_enter_combat(NPC_RISEN_GUARDIAN, guardian);

        // Assert
        assert!(
            sm.take_effects()
                .contains(&MapEffect::UseDoorOrButton(177_377))
        );
    }

    #[test]
    fn pulling_a_guardian_behind_a_sealed_gate_leaves_it_shut() {
        // Arrange: the Theolen room portal fires and its gate is already sealed.
        let mut sm = InstanceScholomance::default();
        sm.set_data(5619, ENCOUNTER_SPECIAL);
        let guardian = shared::ObjectGuid::from_raw(8);
        sm.on_creature_create(NPC_RISEN_GUARDIAN, guardian, origin());
        let _ = sm.take_effects();

        // Act: the (normal) pull mid-event must not toggle the gate open.
        sm.on_creature_enter_combat(NPC_RISEN_GUARDIAN, guardian);

        // Assert
        assert!(sm.take_effects().is_empty(), "the sealed gate stays shut");
    }

    /// Kills the six Gandling-room bosses, queuing his summon.
    fn clear_the_six_wings(sm: &mut InstanceScholomance) {
        for boss in [10_505, 11_261, 10_901, 10_507, 10_504, 10_502] {
            sm.on_creature_death(boss, shared::ObjectGuid::EMPTY);
        }
        let _ = sm.take_effects();
    }

    #[test]
    fn the_summoned_gandling_announces_himself() {
        // Arrange: the six wings fall, queueing the summon.
        let mut sm = InstanceScholomance::default();
        clear_the_six_wings(&mut sm);

        // Act: the summoned Darkmaster lands.
        let gandling = shared::ObjectGuid::from_raw(30);
        sm.on_creature_create(NPC_DARKMASTER_GANDLING, gandling, origin());
        let effects = sm.take_effects();

        // Assert: he yells, and outside Winter Veil wears no guise.
        assert!(effects.contains(&MapEffect::MonsterScriptTextGuid {
            guid: gandling,
            text_id: super::SAY_GANDLING_SPAWN,
        }));
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, MapEffect::CreatureCastSpell { .. })),
            "no festive guise outside the holiday"
        );
    }

    #[test]
    fn gandling_dons_his_guise_during_the_feast_of_winter_veil() {
        // Arrange: Winter Veil is running when the six wings fall.
        let mut sm = InstanceScholomance::default();
        sm.on_event_happened(super::GAME_EVENT_WINTER_VEIL, true, false);
        clear_the_six_wings(&mut sm);

        // Act
        let gandling = shared::ObjectGuid::from_raw(30);
        sm.on_creature_create(NPC_DARKMASTER_GANDLING, gandling, origin());

        // Assert: he self-casts the Winter Veil guise.
        assert!(sm.take_effects().contains(&MapEffect::CreatureCastSpell {
            caster: gandling,
            target: gandling,
            spell: super::SPELL_XMAS_GANDLING,
        }));
    }

    #[test]
    fn a_gandling_the_script_did_not_summon_stays_silent() {
        // Arrange / Act: a Gandling appears without the six-wing summon (a GM spawn).
        let mut sm = InstanceScholomance::default();
        sm.on_creature_create(
            NPC_DARKMASTER_GANDLING,
            shared::ObjectGuid::from_raw(30),
            origin(),
        );

        // Assert: no yell, no guise.
        assert!(sm.take_effects().is_empty());
    }

    #[test]
    fn a_wipe_reopens_the_sealed_portal_room() {
        // Arrange: the Polkelt room portal fires (event 5618 → gate 177376) with one guardian.
        let mut sm = InstanceScholomance::default();
        sm.set_data(5618, ENCOUNTER_SPECIAL);
        let _ = sm.take_effects();
        let guardian = shared::ObjectGuid::from_raw(7);
        sm.on_creature_create(NPC_RISEN_GUARDIAN, guardian, origin());

        // Act: the raid wipes, the guardian evades.
        sm.on_creature_evade(NPC_RISEN_GUARDIAN, guardian);

        // Assert: the gate is reopened so the next attempt is not walled out.
        assert!(
            sm.take_effects()
                .contains(&MapEffect::UseDoorOrButton(177_376))
        );
    }
}

#[cfg(test)]
mod cast_flag_tests {
    use shared::ObjectGuid;
    use world_core::scripts::CreatureScript;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    use super::{JandiceBarovAi, SPELL_SPREAD_ILLUSIONS};

    /// `SMSG_SPELL_START` / `SMSG_SPELL_GO`.
    const SMSG_SPELL_START: u16 = 0x0131;
    const SMSG_SPELL_GO: u16 = 0x0132;

    /// A visual-less self aura, so a triggered cast of it sends no packet at all while an
    /// untriggered one is announced.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// Whether `observer` saw any cast announced.
    fn saw_a_cast(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
        map.sent_opcodes(observer)
            .into_iter()
            .any(|op| op == SMSG_SPELL_START || op == SMSG_SPELL_GO)
    }

    /// Each of Jandice's illusions spreads itself out with a TRIGGERED self-cast.
    ///
    /// upstream: `boss_jandice_barov.cpp` `boss_jandicebarovAI::JustSummoned` (:54,
    /// `TRIGGERED_OLD_TRIGGERED`)
    #[tokio::test]
    async fn an_illusion_spreads_itself_with_a_triggered_cast() {
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_SPREAD_ILLUSIONS)]);
        let player = map.spawn_player();
        let jandice = map.spawn_creature(10_503, |_| {});
        let illusion = map.spawn_creature(11_439, |_| {});
        let _ = map.sent_opcodes(player);

        JandiceBarovAi::default().on_summoned(&mut map.ctx(jandice), illusion, 11_439);

        assert_eq!(
            map.aura_casters(illusion, SPELL_SPREAD_ILLUSIONS),
            vec![illusion],
            "the illusion spreads itself"
        );
        assert!(!saw_a_cast(&mut map, player), "by a triggered cast");
    }
}
