//! Razorfen Downs instance script (map 129): the Tuten'kash gong event.
//!
//! Ringing the Gong summons a wave of mobs; when that wave is dead the gong can be rung again for
//! the next wave. Three waves: 8 Tomb Fiends, then 4 Tomb Reavers, then Tuten'kash himself. Killing
//! Tuten'kash completes the encounter.
//!
//! Faithful to the `InstanceData` surface (`DoSpawnWaveIfCan` + `SetData`/`OnCreatureDeath`) and the
//! `event_go_tutenkash_gong` handler (here a `GoUseScript` on the gong entry): each wave mob is
//! dropped within 5 yd of its corridor end and runs to the gong. Deviation: the gong returns on its
//! normal respawn timer after each use (a goober despawns when used) rather than being re-spawned
//! the instant the wave is cleared. The wave flow — ring → wave → clear → ring → … → Tuten'kash — is intact, the
//! "ring while a wave lives does nothing" guard preventing wave-skips.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/razorfen_downs/`
//! [`instance_razorfen_downs`].

use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    CreatureScript, ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, GoUseScript,
    MapEffect, MapScript,
};
use world_core::world::{EscortStart, EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

/// The Tuten'kash encounter slot. upstream: `razorfen_downs.h` `TYPE_TUTEN_KASH`.
pub const TYPE_TUTEN_KASH: u32 = 0;

// The Gong (`GO_GONG` = 148917) is bound to `GongOfTutenkash` by entry in `lib.rs`.

/// The wave creatures. upstream: `NPC_TOMB_FIEND` / `NPC_TOMB_REAVER` / `NPC_TUTEN_KASH`.
const NPC_TOMB_FIEND: u32 = 7349;
const NPC_TOMB_REAVER: u32 = 7351;
const NPC_TUTEN_KASH: u32 = 7355;

/// Number of gong waves. upstream: `MAX_WAVES`.
const MAX_WAVES: usize = 3;

/// `(creature entry, count)` for each wave. upstream: `aWaveSummonInformation`.
const WAVES: [(u32, u32); MAX_WAVES] = [
    (NPC_TOMB_FIEND, 8),
    (NPC_TOMB_REAVER, 4),
    (NPC_TUTEN_KASH, 1),
];

/// The right corridor spawn point (even summon index). upstream: `aSpawnLocations[0]`.
const SPAWN_RIGHT: Position = Position {
    map: 129,
    zone: 0,
    x: 2484.83,
    y: 811.11,
    z: 43.40,
    orientation: 1.67,
};
/// The left corridor spawn point (odd summon index). upstream: `aSpawnLocations[1]`.
const SPAWN_LEFT: Position = Position {
    map: 129,
    zone: 0,
    x: 2546.03,
    y: 902.77,
    z: 47.16,
    orientation: 5.04,
};

/// The Gong (`gameobject` guid 1290064) the waves run at. upstream reads it off the rung object
/// (`DoSpawnWaveIfCan(pGo)`); the instance has one gong, a static spawn, so its point is fixed.
const GONG_POSITION: (f32, f32, f32) = (2552.44, 856.984, 51.495);

/// How far from its corridor end a wave mob is dropped. upstream: `GetRandomPoint(…, 5.0f)`.
const WAVE_SPAWN_RADIUS: f32 = 5.0;
/// `CONTACT_DISTANCE` — the gap `GetContactPoint` leaves between the two bounding radii.
const CONTACT_DISTANCE: f32 = 0.5;
/// `DEFAULT_WORLD_OBJECT_SIZE` — the gong's bounding radius, and the summon's as well: the summon
/// is not on the map yet when its move is queued, so its own model radius is not known here.
const DEFAULT_WORLD_OBJECT_SIZE: f32 = 0.389;

/// Where a wave mob coming from `from` stops at the gong: on the gong's near side, its bounding
/// radius plus the mob's plus `CONTACT_DISTANCE` out. upstream: `GameObject::GetContactPoint(
/// pSummoned, …)` → `GetNearPoint(obj, …, obj->GetObjectBoundingRadius(), CONTACT_DISTANCE,
/// GetAngle(obj))`.
fn gong_contact_point(from: Position) -> Position {
    let (gx, gy, gz) = GONG_POSITION;
    let angle = (from.y - gy).atan2(from.x - gx);
    let reach = DEFAULT_WORLD_OBJECT_SIZE + DEFAULT_WORLD_OBJECT_SIZE + CONTACT_DISTANCE;
    Position {
        map: from.map,
        zone: from.zone,
        x: angle.cos().mul_add(reach, gx),
        y: angle.sin().mul_add(reach, gy),
        z: gz,
        orientation: from.orientation,
    }
}

/// upstream: `instance_razorfen_downs` (`InstanceData` for map 129).
#[derive(Default)]
pub struct InstanceRazorfenDowns {
    /// Tuten'kash slot state. upstream: `m_auiEncounter[0]`.
    tuten_kash: u32,
    /// How many waves have been summoned so far. upstream: `m_uiWaveCounter`.
    wave_counter: usize,
    /// Living mobs left in the current wave (the gong is inert until this is zero). upstream:
    /// `m_lSpawnedMobsList` (tracked by count).
    mobs_alive: u32,
    /// Summon/effects queued for the map. upstream: the inline `SummonCreature` calls.
    pending: Vec<MapEffect>,
}

impl MapScript for InstanceRazorfenDowns {
    fn set_data(&mut self, kind: u32, value: u32) {
        if kind != TYPE_TUTEN_KASH {
            return;
        }
        match value {
            // upstream: DoSpawnWaveIfCan — a gong ring summons the next wave, unless the event is
            // over, a wave still lives, or all waves are spent.
            ENCOUNTER_IN_PROGRESS => {
                if self.tuten_kash == ENCOUNTER_DONE
                    || self.mobs_alive > 0
                    || self.wave_counter >= MAX_WAVES
                {
                    return;
                }
                if let Some(&(entry, count)) = WAVES.get(self.wave_counter) {
                    for i in 0..count {
                        // The wave alternates between the right (even) and left (odd) corridor,
                        // each mob dropped within 5 yd of its corridor end and run at the gong.
                        let spawn = if i % 2 == 0 { SPAWN_RIGHT } else { SPAWN_LEFT };
                        self.pending.push(MapEffect::SummonCreatureScatter {
                            entry,
                            spawn,
                            spawn_radius: WAVE_SPAWN_RADIUS,
                            destination: gong_contact_point(spawn),
                            move_radius: 0.0,
                            run: true,
                        });
                    }
                    self.mobs_alive = count;
                }
                self.tuten_kash = ENCOUNTER_IN_PROGRESS;
                self.wave_counter += 1;
            }
            ENCOUNTER_DONE => self.tuten_kash = ENCOUNTER_DONE,
            _ => self.tuten_kash = value,
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        if kind == TYPE_TUTEN_KASH {
            self.tuten_kash
        } else {
            ENCOUNTER_NOT_STARTED
        }
    }

    fn on_creature_death(&mut self, entry: u32, _guid: ObjectGuid) {
        // upstream: OnCreatureDeath only acts while the gong event is in progress.
        if self.tuten_kash != ENCOUNTER_IN_PROGRESS {
            return;
        }
        match entry {
            NPC_TUTEN_KASH => self.set_data(TYPE_TUTEN_KASH, ENCOUNTER_DONE),
            NPC_TOMB_FIEND | NPC_TOMB_REAVER => {
                // The last wave mob dying re-enables the gong (the next ring summons the next wave).
                self.mobs_alive = self.mobs_alive.saturating_sub(1);
            }
            _ => {}
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

/// `event_go_tutenkash_gong`: ringing the Gong rings in the next wave. upstream:
/// `ProcessEventId_event_go_tutenkash_gong`.
pub struct GongOfTutenkash;

impl GoUseScript for GongOfTutenkash {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        ctx.map_set_data(TYPE_TUTEN_KASH, ENCOUNTER_IN_PROGRESS);
        false
    }
}

#[cfg(test)]
mod tests {
    use world_core::scripts::{ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, MapEffect, MapScript};

    use super::{
        InstanceRazorfenDowns, NPC_TOMB_FIEND, NPC_TOMB_REAVER, NPC_TUTEN_KASH, TYPE_TUTEN_KASH,
    };

    fn ring(instance: &mut InstanceRazorfenDowns) -> usize {
        instance.set_data(TYPE_TUTEN_KASH, ENCOUNTER_IN_PROGRESS);
        instance
            .take_effects()
            .iter()
            .filter(|e| matches!(e, MapEffect::SummonCreatureScatter { .. }))
            .count()
    }

    #[test]
    fn ringing_the_gong_summons_waves_in_order_and_blocks_while_a_wave_lives() {
        // Arrange / Act: first ring → 8 Tomb Fiends.
        let mut rfd = InstanceRazorfenDowns::default();
        assert_eq!(ring(&mut rfd), 8);

        // Ringing again while the wave lives does nothing.
        assert_eq!(ring(&mut rfd), 0);

        // Clear the 8 Fiends, then the next ring → 4 Tomb Reavers.
        for _ in 0..8 {
            rfd.on_creature_death(NPC_TOMB_FIEND, shared::ObjectGuid::EMPTY);
        }
        assert_eq!(ring(&mut rfd), 4);
    }

    #[test]
    fn the_third_wave_is_tutenkash_and_his_death_completes_the_event() {
        // Arrange: ring through to the third wave (Tuten'kash).
        let mut rfd = InstanceRazorfenDowns::default();
        ring(&mut rfd); // wave 0: 8 Fiends
        for _ in 0..8 {
            rfd.on_creature_death(NPC_TOMB_FIEND, shared::ObjectGuid::EMPTY);
        }
        ring(&mut rfd); // wave 1: 4 Reavers
        for _ in 0..4 {
            rfd.on_creature_death(NPC_TOMB_REAVER, shared::ObjectGuid::EMPTY);
        }
        let third = ring(&mut rfd); // wave 2: Tuten'kash

        // Act: Tuten'kash dies.
        rfd.on_creature_death(NPC_TUTEN_KASH, shared::ObjectGuid::EMPTY);

        // Assert
        assert_eq!(third, 1, "the third wave is the single Tuten'kash");
        assert_eq!(rfd.get_data(TYPE_TUTEN_KASH), ENCOUNTER_DONE);
    }
}

// ── Belnistrasz, the Idol-room ritual (npc_belnistrasz) ─────────────────────────────────────────
// upstream: razorfen_downs/razorfen_downs.cpp. The dragon-in-disguise the raid escorts to the idol
// room (Extinguishing the Idol, 3525); once there he channels a multi-minute ritual to seal the
// idol, summoning waves of Withered defenders (and finally Plaguemaw the Rotting) that the party
// must hold off — Fireball + Frost Nova if he is attacked. Once the idol is sealed he raises his
// brazier (the quest's ender) and puts out the idol's fires. (The two-level idol-room spawner is
// collapsed into direct wave summons near him.)

const QUEST_EXTINGUISHING_THE_IDOL: u32 = 3525;
/// His answer to the quest. upstream: `SAY_BELNISTRASZ_READY`.
const SAY_BELNISTRASZ_READY: i32 = -1_129_005;
/// The escort faction he fights under. upstream: `FACTION_ESCORT_N_NEUTRAL_ACTIVE`.
const FACTION_ESCORT_N_NEUTRAL_ACTIVE: u32 = 250;
const SAY_BELNISTRASZ_START_RIT: i32 = -1_129_006;
const SAY_BELNISTRASZ_AGGRO: [i32; 2] = [-1_129_007, -1_129_008];
const SAY_BELNISTRASZ_3_MIN: i32 = -1_129_009;
const SAY_BELNISTRASZ_2_MIN: i32 = -1_129_010;
const SAY_BELNISTRASZ_1_MIN: i32 = -1_129_011;
const SAY_BELNISTRASZ_FINISH: i32 = -1_129_012;

const SPELL_BELNISTRASZ_FIREBALL: u32 = 9_053;
const SPELL_BELNISTRASZ_FROST_NOVA: u32 = 11_831;
const SPELL_IDOL_SHUTDOWN: u32 = 12_774;
const SPELL_IDOL_ROOM_SHAKE: u32 = 12_816;

const NPC_WITHERED_BATTLE_BOAR: u32 = 7_333;
const NPC_WITHERED_QUILGUARD: u32 = 7_329;
const NPC_DEATHS_HEAD_GEOMANCER: u32 = 7_335;
const NPC_PLAGUEMAW_THE_ROTTING: u32 = 7_356;

/// The quest 3525 ender, dormant (`spawntimesecs` -100) until the ritual completes. upstream:
/// `GO_BELNISTRASZ_BRAZIER`.
const GO_BELNISTRASZ_BRAZIER: u32 = 152_097;
/// The idol's fires, put out once it is sealed. upstream: `GO_IDOL_OVEN_FIRE` /
/// `GO_IDOL_CUP_FIRE` / `GO_IDOL_MOUTH_FIRE` (`aGOList`).
const GO_IDOL_OVEN_FIRE: u32 = 151_951;
const GO_IDOL_CUP_FIRE: u32 = 151_952;
const GO_IDOL_MOUTH_FIRE: u32 = 151_973;
/// How near him the brazier is looked for, and the fires. upstream: the `10.0f` / `40.0f` searches.
const BRAZIER_SEARCH_RANGE: f32 = 10.0;
const IDOL_FIRE_RANGE: f32 = 40.0;
/// How long the raised brazier stands. upstream: `SetRespawnTime(HOUR …)`.
const BRAZIER_UPTIME_SECS: u32 = 3_600;

/// The escort waypoint where he plants himself and starts the ritual. upstream: `WaypointReached(24)`.
const BELNISTRASZ_RITUAL_POINT: u32 = 24;
/// Each ritual wave despawns after a minute. upstream: `TEMPSPAWN_TIMED_OOC_DESPAWN, 60000`.
const BELNISTRASZ_ADD_DESPAWN_MS: u32 = 60_000;

/// upstream: `npc_belnistraszAI`.
#[derive(Default)]
pub struct BelnistraszAi {
    /// `true` while channeling the paused ritual. upstream: `STATE_ESCORT_PAUSED` + the ritual phase.
    ritual_active: bool,
    ritual_phase: u8,
    ritual_ms: u32,
    fireball_ms: u32,
    frost_nova_ms: u32,
    aggro_said: bool,
}

impl BelnistraszAi {
    /// Summons one ritual wave near him — early waves are Withered defenders, the last is Plaguemaw.
    /// upstream: `DoSummonSpawner` → `SpawnerSummon` (collapsed to a direct summon here).
    fn summon_wave(&self, ctx: &mut ScriptCtx<'_>) {
        let (x, y, z, _) = ctx.position();
        if self.ritual_phase > 7 {
            ctx.summon_at(
                NPC_PLAGUEMAW_THE_ROTTING,
                (x, y, z, 0.0),
                TempSpawn::timed_ooc(BELNISTRASZ_ADD_DESPAWN_MS),
                None,
                None,
            );
            return;
        }
        for entry in [
            NPC_WITHERED_BATTLE_BOAR,
            NPC_WITHERED_BATTLE_BOAR,
            NPC_WITHERED_QUILGUARD,
            NPC_DEATHS_HEAD_GEOMANCER,
        ] {
            ctx.summon_at(
                entry,
                (x, y, z, 0.0),
                TempSpawn::timed_ooc(BELNISTRASZ_ADD_DESPAWN_MS),
                None,
                None,
            );
        }
    }

    /// Advances the ritual one step. upstream: the `UpdateEscortAI` paused-state phase machine.
    fn ritual_step(&mut self, ctx: &mut ScriptCtx<'_>) {
        match self.ritual_phase {
            0 => {
                // upstream: `DoCastSpellIfCan(m_creature, SPELL_IDOL_SHUTDOWN)`.
                let me = ctx.me();
                ctx.cast_with_flags(Some(me), SPELL_IDOL_SHUTDOWN, 0);
                self.ritual_ms = 1_000;
            }
            1 => {
                self.summon_wave(ctx);
                self.ritual_ms = 39_000;
            }
            2 | 6 | 8 => {
                self.summon_wave(ctx);
                self.ritual_ms = 20_000;
            }
            3 => {
                ctx.script_text(SAY_BELNISTRASZ_3_MIN, None);
                self.ritual_ms = 20_000;
            }
            4 => {
                self.summon_wave(ctx);
                self.ritual_ms = 40_000;
            }
            5 => {
                self.summon_wave(ctx);
                ctx.script_text(SAY_BELNISTRASZ_2_MIN, None);
                self.ritual_ms = 40_000;
            }
            7 => {
                ctx.script_text(SAY_BELNISTRASZ_1_MIN, None);
                self.ritual_ms = 40_000;
            }
            9 => {
                ctx.script_text(SAY_BELNISTRASZ_FINISH, None);
                self.ritual_ms = 3_000;
            }
            _ => {
                // The idol is sealed: reward the party and raise the brazier they turn the quest in
                // at, shake the room, resume the escort out, and put out the idol's fires.
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_EXTINGUISHING_THE_IDOL);
                    // An hour: upstream passes `HOUR * IN_MILLISECONDS` to a seconds argument —
                    // UPSTREAM_BUGS.md (Belnistrasz's brazier stands for 41 days, not an hour).
                    ctx.respawn_nearest_gameobject(
                        GO_BELNISTRASZ_BRAZIER,
                        BRAZIER_SEARCH_RANGE,
                        BRAZIER_UPTIME_SECS,
                    );
                }
                let me = ctx.me();
                ctx.creature_remove_aura(me, SPELL_IDOL_SHUTDOWN);
                ctx.set_escort_paused(false);
                // upstream: `DoCastSpellIfCan(m_creature, SPELL_IDOL_ROOM_SHAKE)`.
                ctx.cast_with_flags(Some(me), SPELL_IDOL_ROOM_SHAKE, 0);
                for fire in [GO_IDOL_OVEN_FIRE, GO_IDOL_CUP_FIRE, GO_IDOL_MOUTH_FIRE] {
                    ctx.deactivate_gameobjects_near(fire, IDOL_FIRE_RANGE);
                }
                self.ritual_active = false;
            }
        }
        self.ritual_phase = self.ritual_phase.saturating_add(1);
    }
}

impl CreatureScript for BelnistraszAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.fireball_ms = 1_000;
        self.frost_nova_ms = 6_000;
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: `QuestAccept_npc_belnistrasz` — `Start`, `SAY_BELNISTRASZ_READY`, and the
        // escort faction until he respawns.
        if quest == QUEST_EXTINGUISHING_THE_IDOL {
            // upstream: `Start(true, pPlayer, pQuest)` — he runs.
            ctx.start_escort_with(Some(player), quest, 0, EscortStart::RUN);
            ctx.script_text(SAY_BELNISTRASZ_READY, Some(player));
            ctx.set_faction_temporary(FACTION_ESCORT_N_NEUTRAL_ACTIVE, TEMPFACTION_RESTORE_RESPAWN);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, attacker: ObjectGuid) {
        // While planted for the ritual, he taunts his attackers rather than chasing. upstream: AttackedBy.
        if self.ritual_active && !self.aggro_said {
            ctx.script_text(pick_say(SAY_BELNISTRASZ_AGGRO), Some(attacker));
            self.aggro_said = true;
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        if point_id == BELNISTRASZ_RITUAL_POINT {
            ctx.script_text(SAY_BELNISTRASZ_START_RIT, None);
            ctx.set_escort_paused(true);
            self.ritual_active = true;
            self.ritual_phase = 0;
            self.ritual_ms = 1_000;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.ritual_active {
            if self.ritual_ms <= diff {
                self.ritual_step(ctx);
            } else {
                self.ritual_ms -= diff;
            }
            return;
        }
        // Defends himself with Fireball + Frost Nova once engaged off the ritual.
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        if self.fireball_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_BELNISTRASZ_FIREBALL)
            {
                self.fireball_ms = urand_rfd(2_000, 3_000);
            }
        } else {
            self.fireball_ms -= diff;
        }
        if self.frost_nova_ms <= diff {
            if ctx.cast(me, SPELL_BELNISTRASZ_FROST_NOVA) {
                self.frost_nova_ms = urand_rfd(10_000, 15_000);
            }
        } else {
            self.frost_nova_ms -= diff;
        }
    }
}

/// Picks one of two flavour lines. upstream: `urand(0, 1) ? a : b`.
fn pick_say(pair: [i32; 2]) -> i32 {
    let [first, second] = pair;
    if urand_rfd(0, 1) == 1 { second } else { first }
}

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`.
fn urand_rfd(lo: u32, hi: u32) -> u32 {
    use rand::Rng;
    rand::rng().random_range(lo..=hi)
}

#[cfg(test)]
mod belnistrasz_tests {
    use world_core::scripts::{ENCOUNTER_IN_PROGRESS, MapEffect, MapScript};
    use world_core::world::TempSpawn;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        BelnistraszAi, InstanceRazorfenDowns, NPC_PLAGUEMAW_THE_ROTTING,
        QUEST_EXTINGUISHING_THE_IDOL, SPAWN_LEFT, SPAWN_RIGHT, TYPE_TUTEN_KASH,
    };

    /// Belnistrasz, the escort's ritual point (`script_waypoint` 8516 point 24/25).
    const NPC_BELNISTRASZ: u32 = 8516;
    const RITUAL_SPOT: (f32, f32, f32) = (2575.6, 950.138, 52.846);
    /// The brazier spawn (`gameobject` guid 1290069) and one of the idol's fires (guid 1290065).
    const BRAZIER_SPOT: (f32, f32, f32) = (2577.196, 947.0781, 53.16757);
    const OVEN_FIRE_SPOT: (f32, f32, f32) = (2586.83, 937.335, 54.6307);

    /// A Belnistrasz escorting `player` at his ritual point, his ritual at `phase`.
    fn belnistrasz_at_phase(map: &mut ScriptHarness, phase: u8) -> shared::ObjectGuid {
        let player = map.spawn_player();
        let (x, y, z) = RITUAL_SPOT;
        map.add_escort_path(NPC_BELNISTRASZ, 0, &[(24, x, y, z, 0), (25, x, y, z, 0)]);
        let ai = BelnistraszAi {
            ritual_active: true,
            ritual_phase: phase,
            ..BelnistraszAi::default()
        };
        let me = map.spawn_scripted(NPC_BELNISTRASZ, Box::new(ai), |creature| {
            creature.position.x = x;
            creature.position.y = y;
            creature.position.z = z;
        });
        map.dispatch(me, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_EXTINGUISHING_THE_IDOL);
        });
        me
    }

    /// Plaguemaw the Rotting closes the ritual's last wave and must stand until a minute out of
    /// combat; a zero window despawns him before anyone reaches him.
    /// upstream: `razorfen_downs.cpp` `SpawnerSummon` — `SummonCreature(NPC_PLAGUEMAW_THE_ROTTING, …,
    /// TEMPSPAWN_TIMED_OOC_DESPAWN, 60000)`.
    #[tokio::test]
    async fn plaguemaw_is_summoned_with_a_one_minute_out_of_combat_despawn() {
        // Arrange
        let mut map = ScriptHarness::new();
        let me = belnistrasz_at_phase(&mut map, 8);

        // Act — phase 8 summons the final wave.
        map.update(me, 1);

        // Assert
        let plaguemaw = map
            .summon_requests()
            .into_iter()
            .find(|summon| summon.entry == NPC_PLAGUEMAW_THE_ROTTING)
            .expect("the final wave summons Plaguemaw");
        assert_eq!(plaguemaw.spawn, TempSpawn::timed_ooc(60_000));
    }

    /// Once the idol is sealed, Belnistrasz raises his brazier — the quest 3525 ender, dormant
    /// until then — for an hour, and puts out the idol's fires.
    /// upstream: `razorfen_downs.cpp` `UpdateEscortAI` case 10 — `GetClosestGameObjectWithEntry(
    /// GO_BELNISTRASZ_BRAZIER, 10)` → `SetRespawnTime` + `Refresh`, and `SetLootState(
    /// GO_JUST_DEACTIVATED)` on every idol fire within 40 yd.
    #[tokio::test]
    async fn sealing_the_idol_raises_the_brazier_for_an_hour_and_puts_out_the_fires() {
        // Arrange
        let mut map = ScriptHarness::new();
        let me = belnistrasz_at_phase(&mut map, 10);
        let (bx, by, bz) = BRAZIER_SPOT;
        let brazier = map.spawn_dormant_gameobject(super::GO_BELNISTRASZ_BRAZIER, 100, |go| {
            go.position.x = bx;
            go.position.y = by;
            go.position.z = bz;
        });
        let (fx, fy, fz) = OVEN_FIRE_SPOT;
        let fire = map.spawn_gameobject(super::GO_IDOL_OVEN_FIRE, |go| {
            go.position.x = fx;
            go.position.y = fy;
            go.position.z = fz;
            go.respawn_secs = 5_400;
        });
        map.load_grid_at(bx, by);
        let before = tokio::time::Instant::now();

        // Act — phase 10 closes the ritual.
        map.update(me, 1);

        // Assert
        assert!(map.gameobject_spawned(brazier), "the brazier stands");
        let down_at = map
            .gameobject_despawn_at(brazier)
            .expect("the raised brazier is on a despawn clock");
        let up_for = down_at.saturating_duration_since(before).as_secs();
        assert!(
            (3_599..=3_601).contains(&up_for),
            "the brazier stands for an hour, not {up_for} s"
        );
        assert!(!map.gameobject_spawned(fire), "the idol's fire is put out");
    }

    /// Each gong wave spawns within 5 yd of its corridor end and runs to the gong's contact point,
    /// so it reaches the party ringing it. upstream: `instance_razorfen_downs.cpp` `DoSpawnWaveIfCan`
    /// — `GetRandomPoint(aSpawnLocations[i % 2], 5.0f)` + `SummonCreature(TEMPSPAWN_DEAD_DESPAWN)` +
    /// `SetWalk(false)` + `MovePoint(0, GetContactPoint(pSummoned))`.
    #[test]
    fn a_gong_wave_spawns_around_the_corridor_ends_and_runs_to_the_gong() {
        // Arrange
        let mut rfd = InstanceRazorfenDowns::default();

        // Act
        rfd.set_data(TYPE_TUTEN_KASH, ENCOUNTER_IN_PROGRESS);

        // Assert
        let waves: Vec<MapEffect> = rfd.take_effects();
        assert_eq!(waves.len(), 8);
        for (i, effect) in waves.iter().enumerate() {
            let MapEffect::SummonCreatureScatter {
                spawn,
                spawn_radius,
                destination,
                move_radius,
                ..
            } = effect
            else {
                panic!("wave summon {i} does not move: {effect:?}");
            };
            let corridor = if i % 2 == 0 { SPAWN_RIGHT } else { SPAWN_LEFT };
            assert_eq!(*spawn, corridor);
            assert!((spawn_radius - 5.0).abs() < f32::EPSILON);
            assert!(move_radius.abs() < f32::EPSILON);
            let (gx, gy, _) = super::GONG_POSITION;
            let to_gong = (destination.x - gx).hypot(destination.y - gy);
            assert!(
                to_gong < 2.0,
                "wave summon {i} stops {to_gong} yd from the gong"
            );
        }
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// `SMSG_SPELL_START`: an untriggered cast announces itself; a triggered one goes off
    /// unannounced.
    const SMSG_SPELL_START: u16 = 0x0131;

    /// A self aura, so a cast of it has something to land.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// Whether `observer` saw a cast start since the last read (draining its queue).
    fn announced(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
        map.sent_opcodes(observer).contains(&SMSG_SPELL_START)
    }

    /// Belnistrasz's idol shutdown and the closing room shake are untriggered casts.
    /// upstream: `razorfen_downs.cpp` `npc_belnistraszAI` (`DoCastSpellIfCan(m_creature,
    /// SPELL_IDOL_SHUTDOWN)`, `DoCastSpellIfCan(m_creature, SPELL_IDOL_ROOM_SHAKE)`)
    #[tokio::test]
    async fn belnistraszs_ritual_casts_are_untriggered() {
        for (phase, spell) in [(0, SPELL_IDOL_SHUTDOWN), (10, SPELL_IDOL_ROOM_SHAKE)] {
            let mut map = ScriptHarness::new().with_spells([self_aura(spell)]);
            let player = map.spawn_player();
            let belnistrasz = map.spawn_creature(8_516, |_| {});
            let _ = map.sent_opcodes(player);
            let mut ai = BelnistraszAi {
                ritual_phase: phase,
                ..BelnistraszAi::default()
            };

            ai.ritual_step(&mut map.ctx(belnistrasz));

            assert!(announced(&mut map, player), "{spell}");
        }
    }
}
