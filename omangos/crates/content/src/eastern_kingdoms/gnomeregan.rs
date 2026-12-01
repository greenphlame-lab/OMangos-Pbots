//! Gnomeregan instance + boss scripts (the C++ `gnomeregan/` tree).
//!
//! Ports **Mekgineer Thermaplugg** (`boss_thermaplugg`) and the slice of `instance_gnomeregan` his
//! fight needs (map 90):
//!
//! - the instance locks the Final Chamber door while he is engaged and lights/darkens the six
//!   gnome-face panels as their bomb-launchers arm and are shut off;
//! - Thermaplugg himself fights with Knock Away (a single-target shove that becomes a raid-wide
//!   blast past 50%), periodically arms a random gnome face (Activate Bomb), and the armed faces
//!   spew Walking Bombs that trundle toward him; players quiet a face by pressing its matching
//!   wall button.
//!
//! The bomb-face lifecycle is centralised on the boss (he owns the per-face arm timers and spawns
//! the bombs, since only he — through `ScriptCtx` — can read positions and summon), telling the
//! instance to toggle each face panel's lit state.
//!
//! Also ports the **Blastmaster Emi Shortfuse cave-in event** ([`BlastmasterEmiAi`]): a
//! gossip-started, player-attended escort that opens the southern then northern cave-in tunnels
//! (pouring hardcoded waves of Caverndeep mobs that advance on the cave-in doors), counts down and
//! detonates each (the Explosion casts, and the Explosive Charges she planted on the way), lures
//! out Grubbis (walking his DB template path), and finishes once he dies — a wipe fails it, reseals
//! the tunnels, and despawns the waves. Grubbis's death respawns the Red Rockets for an hour.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/gnomeregan/`
//! [`instance_gnomeregan`], [`boss_thermaplugg`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    GoUseScript, GossipRowId, MapEffect, MapScript, gossip_action, gossip_icon, gossip_sender,
};
use world_core::world::{EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// `frand(lo, hi)` — a uniform random float in `[lo, hi)`. upstream: `frand`.
fn frand(lo: f32, hi: f32) -> f32 {
    rand::rng().random_range(lo..hi)
}

/// Grubbis (the Blastmaster event) slot. upstream: `TYPE_GRUBBIS`.
const TYPE_GRUBBIS: u32 = 1;
/// Thermaplugg's encounter slot. upstream: `TYPE_THERMAPLUGG`.
const TYPE_THERMAPLUGG: u32 = 2;
/// Light gnome-face panel `value` (0..6). A `map_set_data` channel the boss drives. upstream:
/// `DoActivateBombFace` → `DoUseDoorOrButton(faceGuid)`.
const TYPE_GNOME_FACE_ON: u32 = 100;
/// Darken gnome-face panel `value` (0..6). upstream: `DoDeactivateBombFace`.
const TYPE_GNOME_FACE_OFF: u32 = 101;

/// The number of gnome-face bomb panels. upstream: `MAX_GNOME_FACES`.
const MAX_GNOME_FACES: usize = 6;

/// The Final Chamber door, locked shut while Thermaplugg is engaged. upstream:
/// `GO_THE_FINAL_CHAMBER`.
const GO_THE_FINAL_CHAMBER: u32 = 142_207;
/// `GAMEOBJECT_FLAGS` `GO_FLAG_LOCKED` — the door's lock 86 is "quick open" (no skill or key), so
/// without the flag any click reopens the chamber mid-fight. upstream: SharedDefines.h (`0x02`).
const GO_FLAG_LOCKED: u32 = 0x02;
/// The Red Rockets — firework launchers (loot 4669 → Red Fireworks Rocket) raised for an hour once
/// Grubbis falls. upstream: `GO_RED_ROCKET`.
const GO_RED_ROCKET: u32 = 103_820;
/// How long a raised Red Rocket stands. upstream: `DoRespawnGameObject(rocket, HOUR)`.
const ROCKET_UPTIME_SECS: u32 = 3_600;
/// The six gnome-face panels, by index 0..6. upstream: `GO_GNOME_FACE_1..6`.
const GNOME_FACE_GOS: [u32; MAX_GNOME_FACES] =
    [142_211, 142_210, 142_209, 142_208, 142_213, 142_212];

/// upstream: `instance_gnomeregan` (`InstanceData` for map 90) — the Thermaplugg surface.
#[derive(Default)]
pub struct InstanceGnomeregan {
    /// Grubbis (Blastmaster event) slot. upstream: `m_auiEncounter[0]`.
    grubbis: u32,
    /// Thermaplugg slot. upstream: `m_auiEncounter[1]`.
    thermaplugg: u32,
    /// Door/face effects queued for the map to apply. upstream: the inline engine calls.
    pending: Vec<MapEffect>,
}

impl MapScript for InstanceGnomeregan {
    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            TYPE_GRUBBIS => {
                self.grubbis = value;
                // Grubbis down: every Red Rocket respawns for the victors. The rockets are
                // negative-`spawntimesecs` spawns held dormant until a script raises them, so
                // without this they never appear; the entry-wide effect raises all three for the
                // hour. upstream: `SetData(TYPE_GRUBBIS, DONE)` → `DoRespawnGameObject(rocket,
                // HOUR)` per stored `m_lRedRocketGUIDs` entry.
                if value == ENCOUNTER_DONE {
                    self.pending.push(MapEffect::RespawnGameObject {
                        entry: GO_RED_ROCKET,
                        despawn_secs: ROCKET_UPTIME_SECS,
                    });
                }
            }
            TYPE_THERMAPLUGG => {
                self.thermaplugg = value;
                match value {
                    // Lock the chamber (flag + shut) while he is engaged — the flag is what stops
                    // a player outside clicking it back open. upstream: the IN_PROGRESS arm's
                    // `SetFlag(GAMEOBJECT_FLAGS, GO_FLAG_LOCKED)` + `ResetDoorOrButton()`.
                    ENCOUNTER_IN_PROGRESS => {
                        self.pending.push(MapEffect::SetGameObjectFlag {
                            entry: GO_THE_FINAL_CHAMBER,
                            flag: GO_FLAG_LOCKED,
                            on: true,
                        });
                        self.pending.push(MapEffect::SetDoorOpen {
                            entry: GO_THE_FINAL_CHAMBER,
                            open: false,
                        });
                    }
                    // Unlock and reopen once he is down or wipes. upstream: the DONE/FAIL arm's
                    // `RemoveFlag(GAMEOBJECT_FLAGS, GO_FLAG_LOCKED)` + `UseDoorOrButton()`.
                    ENCOUNTER_DONE | ENCOUNTER_FAIL => {
                        self.pending.push(MapEffect::SetGameObjectFlag {
                            entry: GO_THE_FINAL_CHAMBER,
                            flag: GO_FLAG_LOCKED,
                            on: false,
                        });
                        self.pending.push(MapEffect::SetDoorOpen {
                            entry: GO_THE_FINAL_CHAMBER,
                            open: true,
                        });
                    }
                    _ => {}
                }
            }
            TYPE_GNOME_FACE_ON => {
                if let Some(&entry) = GNOME_FACE_GOS.get(value as usize) {
                    self.pending
                        .push(MapEffect::SetDoorOpen { entry, open: true });
                }
            }
            TYPE_GNOME_FACE_OFF => {
                if let Some(&entry) = GNOME_FACE_GOS.get(value as usize) {
                    self.pending
                        .push(MapEffect::SetDoorOpen { entry, open: false });
                }
            }
            _ => {}
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        match kind {
            TYPE_GRUBBIS => self.grubbis,
            TYPE_THERMAPLUGG => self.thermaplugg,
            _ => ENCOUNTER_NOT_STARTED,
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

// ── boss_thermaplugg ─────────────────────────────────────────────────────────────────────────────

const SAY_THERMAPLUGG_AGGRO: i32 = -1_090_024;
const SAY_THERMAPLUGG_PHASE: i32 = -1_090_025;
const SAY_THERMAPLUGG_BOMB: i32 = -1_090_026;
const SAY_THERMAPLUGG_SLAY: i32 = -1_090_027;

const SPELL_ACTIVATE_BOMB_A: u32 = 11_511;
const SPELL_ACTIVATE_BOMB_B: u32 = 11_795;
const SPELL_KNOCK_AWAY: u32 = 10_101;
const SPELL_KNOCK_AWAY_AOE: u32 = 11_130;

/// Thermaplugg, so a pressed button can find him. upstream: `boss_thermaplugg` script name.
const NPC_THERMAPLUGG: u32 = 7800;
/// The Walking Bombs the armed faces spew. upstream: `NPC_WALKING_BOMB`.
const NPC_WALKING_BOMB: u32 = 7915;

/// The hardcoded panel world positions (the `OnObjectCreate` hook gives no position, and they are
/// fixed room fixtures), indexed to match [`GNOME_FACE_GOS`]. upstream: the gnome-face gameobject
/// spawns.
const GNOME_FACE_POS: [(f32, f32, f32); MAX_GNOME_FACES] = [
    (-561.24, 709.88, -327.49),
    (-518.90, 718.47, -327.51),
    (-485.72, 690.87, -327.50),
    (-486.66, 647.65, -327.49),
    (-521.02, 621.55, -327.49),
    (-562.96, 632.16, -327.49),
];
/// The hardcoded Z bombs spawn at (they appear on the panels and trundle down). upstream:
/// `fBombSpawnZ`.
const BOMB_SPAWN_Z: f32 = -316.2625;
/// A bomb's roll-down point sits this far below his pull height. upstream: the `- 2.0f`.
const BOMB_DROP_BELOW_PULL: f32 = 2.0;
/// The point id of a bomb's roll-down move. upstream: `MovePoint(1, …)`.
const BOMB_LANDING_POINT: u32 = 1;
/// The face armed the instant the fight opens. upstream: `DoActivateBombFace(2)` on `IN_PROGRESS`.
const INITIAL_ARMED_FACE: usize = 2;
/// He blasts the room (rather than a single tank) once below this health fraction. upstream:
/// `GetHealthPercent() < 50.0f`.
const THERMAPLUGG_PHASE_TWO_PCT: f32 = 0.50;

/// A button press tells Thermaplugg to quiet face `event - EVENT_QUIET_FACE_BASE`. upstream:
/// `GOUse_go_gnomeface_button` → `DoDeactivateBombFace`.
const EVENT_QUIET_FACE_BASE: u32 = 200;

/// upstream: `boss_thermapluggAI`.
pub struct ThermapluggAi {
    knock_away_ms: u32,
    activate_bomb_ms: u32,
    /// Per-face armed state and its next-bomb timer. upstream: `instance::m_asBombFaces`, owned
    /// here on the boss (the engine reads positions / summons through the AI's `ScriptCtx`).
    face_armed: [bool; MAX_GNOME_FACES],
    face_bomb_ms: [u32; MAX_GNOME_FACES],
    /// Whether the room-wide Knock Away phase has begun. upstream: `m_bIsPhaseTwo`.
    phase_two: bool,
    /// Where he stood when the fight opened — the anchor of every bomb's spawn and roll-down
    /// point. upstream: `m_afSpawnPos`, set in `Aggro`.
    spawn_pos: (f32, f32, f32),
    /// Walking Bombs that reached the floor and are yet to be set following him. upstream:
    /// `m_lLandedBombGUIDs`.
    landed_bombs: Vec<ObjectGuid>,
}

impl Default for ThermapluggAi {
    fn default() -> Self {
        ThermapluggAi {
            knock_away_ms: urand(12_000, 20_000),
            activate_bomb_ms: urand(10_000, 15_000),
            face_armed: [false; MAX_GNOME_FACES],
            face_bomb_ms: [0; MAX_GNOME_FACES],
            phase_two: false,
            spawn_pos: (0.0, 0.0, 0.0),
            landed_bombs: Vec::new(),
        }
    }
}

impl ThermapluggAi {
    /// Arms face `index` (lighting its panel) if it is not already lit. upstream:
    /// `instance::DoActivateBombFace`.
    fn arm_face(&mut self, ctx: &mut ScriptCtx<'_>, index: usize) {
        if let Some(armed) = self.face_armed.get_mut(index)
            && !*armed
        {
            *armed = true;
            if let Some(timer) = self.face_bomb_ms.get_mut(index) {
                *timer = 3_000;
            }
            ctx.map_set_data(TYPE_GNOME_FACE_ON, u32::try_from(index).unwrap_or(0));
        }
    }

    /// Quiets face `index`. upstream: `instance::DoDeactivateBombFace`.
    fn quiet_face(&mut self, ctx: &mut ScriptCtx<'_>, index: usize) {
        if let Some(armed) = self.face_armed.get_mut(index)
            && *armed
        {
            *armed = false;
            ctx.map_set_data(TYPE_GNOME_FACE_OFF, u32::try_from(index).unwrap_or(0));
        }
    }
}

impl CreatureScript for ThermapluggAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = ThermapluggAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_THERMAPLUGG_AGGRO, None);
        ctx.map_set_data(TYPE_THERMAPLUGG, ENCOUNTER_IN_PROGRESS);
        self.arm_face(ctx, INITIAL_ARMED_FACE);
        // upstream: `m_afSpawnPos = GetPosition()`.
        let (x, y, z, _) = ctx.position();
        self.spawn_pos = (x, y, z);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        ctx.script_text(SAY_THERMAPLUGG_SLAY, None);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // His death darkens every face still lit. upstream: `SetData(TYPE_THERMAPLUGG, DONE)` →
        // `for (i < MAX_GNOME_FACES) DoDeactivateBombFace(i)` (the face state lives on the boss
        // here, so he darkens them).
        ctx.map_set_data(TYPE_THERMAPLUGG, ENCOUNTER_DONE);
        for index in 0..MAX_GNOME_FACES {
            self.quiet_face(ctx, index);
        }
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_THERMAPLUGG, ENCOUNTER_FAIL);
        for index in 0..MAX_GNOME_FACES {
            self.quiet_face(ctx, index);
        }
    }

    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Home after a wipe: the Walking Bombs still about go with him (they are his only
        // summons). upstream: `JustReachedHome` — `ForcedDespawn` over `m_lSummonedBombGUIDs`.
        ctx.despawn_summons();
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // A wall button was pressed — quiet the matching face.
        if let Some(index) = event.checked_sub(EVENT_QUIET_FACE_BASE)
            && (index as usize) < MAX_GNOME_FACES
        {
            self.quiet_face(ctx, index as usize);
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Each Walking Bomb rolls down off its panel, 80% of the way from his pull spot to where it
        // appeared and two yards below his pull height. upstream: JustSummoned — `MovePoint(1,
        // 0.2 * m_afSpawnPos + 0.8 * summon, m_afSpawnPos[2] - 2.0f)`.
        if entry == NPC_WALKING_BOMB
            && let Some((sx, sy, _, _)) = ctx.unit_position(summon)
        {
            let (px, py, pz) = self.spawn_pos;
            ctx.move_summon_to(
                summon,
                0.2 * px + 0.8 * sx,
                0.2 * py + 0.8 * sy,
                pz - BOMB_DROP_BELOW_PULL,
                BOMB_LANDING_POINT,
            );
        }
    }

    fn summoned_movement_inform(
        &mut self,
        _ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point_id: u32,
    ) {
        // A bomb on the floor: he sets it following him on his next tick. upstream:
        // SummonedMovementInform — `m_lLandedBombGUIDs.push_back` for `POINT_MOTION_TYPE` point 1.
        if point_id == BOMB_LANDING_POINT {
            self.landed_bombs.push(summon);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // The landed bombs trail him. upstream: UpdateAI — `MoveFollow(m_creature, 0.0f, 0.0f)`
        // over `m_lLandedBombGUIDs`, then `clear()`.
        for bomb in std::mem::take(&mut self.landed_bombs) {
            ctx.creature_follow_at(bomb, me, 0.0, 0.0);
        }
        // The armed faces spew bombs, 65% of the way from his pull spot to the panel.
        let (bx, by, _) = self.spawn_pos;
        for index in 0..MAX_GNOME_FACES {
            if !self.face_armed.get(index).copied().unwrap_or(false) {
                continue;
            }
            let elapsed = self.face_bomb_ms.get(index).copied().unwrap_or(0) <= diff;
            if elapsed {
                if let Some(&(fx, fy, _)) = GNOME_FACE_POS.get(index) {
                    // Spawn between the panel and the boss, the way the reference interpolates.
                    let sx = 0.35 * bx + 0.65 * fx;
                    let sy = 0.35 * by + 0.65 * fy;
                    // upstream: `TEMPSPAWN_CORPSE_DESPAWN, 0` — gone the moment it dies.
                    ctx.summon_at(
                        NPC_WALKING_BOMB,
                        (sx, sy, BOMB_SPAWN_Z, 0.0),
                        TempSpawn::corpse(),
                        None,
                        None,
                    );
                }
                if let Some(timer) = self.face_bomb_ms.get_mut(index) {
                    *timer = urand(10_000, 25_000);
                }
            } else if let Some(timer) = self.face_bomb_ms.get_mut(index) {
                *timer = timer.saturating_sub(diff);
            }
        }
        // Past 50% his Knock Away becomes a room-wide blast.
        if !self.phase_two && ctx.health_pct() < THERMAPLUGG_PHASE_TWO_PCT {
            ctx.script_text(SAY_THERMAPLUGG_PHASE, None);
            self.phase_two = true;
        }
        // Knock Away.
        if self.knock_away_ms <= diff {
            if self.phase_two {
                if ctx.cast(me, SPELL_KNOCK_AWAY_AOE) {
                    self.knock_away_ms = 12_000;
                }
            } else if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_KNOCK_AWAY)
            {
                self.knock_away_ms = urand(17_000, 20_000);
            }
        } else {
            self.knock_away_ms -= diff;
        }
        // Activate Bomb — arm a random face.
        if self.activate_bomb_ms <= diff {
            let spell = if self.phase_two {
                SPELL_ACTIVATE_BOMB_B
            } else {
                SPELL_ACTIVATE_BOMB_A
            };
            if ctx.cast(me, spell) {
                self.activate_bomb_ms = if self.phase_two {
                    urand(6_000, 12_000)
                } else {
                    urand(12_000, 17_000)
                };
                self.arm_face(ctx, urand(0, 5) as usize);
                if urand(0, 5) == 0 {
                    ctx.script_text(SAY_THERMAPLUGG_BOMB, None);
                }
            }
        } else {
            self.activate_bomb_ms -= diff;
        }
    }
}

// ── npc_kernobee ───────────────────────────────────────────────────────────────────────────────
// upstream: gnomeregan.cpp `npc_kernobee`. Accepting *A Fine Mess* (quest 2904) stands the captive
// gnome up and starts him following the player out; once he reaches the exit landing he rewards the
// party and despawns. He is bound by scriptname `npc_kernobee`.

/// *A Fine Mess* — escorting Kernobee out of Gnomeregan. upstream: `QUEST_A_FINE_MESS`.
const QUEST_A_FINE_MESS: u32 = 2904;
/// `UNIT_STAND_STATE_STAND`. upstream: Unit.h (UDB spawns him in the dead stand state).
const STAND_STATE_STAND: u8 = 0;
/// The landing where the escort ends. upstream: `aKernobeePositions[0]` (end position).
const KERNOBEE_END_POS: (f32, f32, f32) = (-330.92, -3.03, -152.85);
/// How near the landing finishes the escort. upstream: `2 * INTERACTION_DISTANCE` (= 10 yd).
const KERNOBEE_END_RANGE: f32 = 10.0;
/// First end-position poll delay, then re-armed every 500 ms. upstream: `m_uiCheckEndposTimer`.
const KERNOBEE_FIRST_CHECK_MS: u32 = 10_000;
const KERNOBEE_RECHECK_MS: u32 = 500;
/// He despawns shortly after the hand-off so the player sees him walk out. upstream:
/// `ForcedDespawn(2000)`.
const KERNOBEE_DESPAWN_MS: u32 = 2_000;

/// upstream: `npc_kernobeeAI` — a `FollowerAI` captive led to the Gnomeregan exit.
pub struct KernobeeAi {
    /// Countdown to the next end-position poll. upstream: `m_uiCheckEndposTimer`.
    check_endpos_ms: u32,
    /// Whether the exit hand-off has already fired (so the poll stops). upstream:
    /// `STATE_FOLLOW_COMPLETE`.
    done: bool,
}

impl Default for KernobeeAi {
    fn default() -> Self {
        // upstream: the ctor seeds the first poll at 10 s; Reset() leaves the timer untouched.
        KernobeeAi {
            check_endpos_ms: KERNOBEE_FIRST_CHECK_MS,
            done: false,
        }
    }
}

impl CreatureScript for KernobeeAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → SendAIEvent(START_EVENT) → ReceiveAIEvent: stand up + StartFollow.
        if quest == QUEST_A_FINE_MESS {
            ctx.set_stand_state(STAND_STATE_STAND);
            ctx.start_follow_quest(player, 0, quest);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateFollowerAI — only poll while an uncompleted follow is out of combat.
        if self.done || ctx.victim().is_some() || !ctx.is_following() {
            return;
        }
        if self.check_endpos_ms > diff {
            self.check_endpos_ms -= diff;
            return;
        }
        self.check_endpos_ms = KERNOBEE_RECHECK_MS;
        // upstream: IsWithinDist3d(aKernobeePositions[0], 2 * INTERACTION_DISTANCE).
        let (x, y, z, _) = ctx.position();
        let (ex, ey, ez) = KERNOBEE_END_POS;
        let dist_sq = (x - ex).powi(2) + (y - ey).powi(2) + (z - ez).powi(2);
        if dist_sq > KERNOBEE_END_RANGE.powi(2) {
            return;
        }
        // upstream: SetFollowComplete(true) + reward the leader's party + walk out + ForcedDespawn.
        // The MovePoint to aKernobeePositions[1] is cosmetic walk-out flavour; the despawn carries it.
        self.done = true;
        ctx.set_follow_complete(true);
        if let Some(player) = ctx.follow_leader() {
            ctx.complete_quest_event(player, QUEST_A_FINE_MESS);
        }
        ctx.despawn_after(KERNOBEE_DESPAWN_MS);
    }
}

/// upstream: `GOUse_go_gnomeface_button` — pressing a wall button quiets its gnome face. Bound once
/// per button entry, each carrying its face index (`GO_BUTTON_1..6` → faces 0..6).
pub struct GnomeFaceButton(pub usize);

impl GoUseScript for GnomeFaceButton {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        // Tell Thermaplugg to quiet this button's face.
        if let Some(thermaplugg) = ctx.nearest_creature(NPC_THERMAPLUGG, 200.0) {
            ctx.notify(
                thermaplugg,
                EVENT_QUIET_FACE_BASE + u32::try_from(self.0).unwrap_or(0),
            );
        }
        false
    }
}

// ── npc_blastmaster_emi_shortfuse (the cave-in / Excavation event) ───────────────────────────────
// upstream: gnomeregan.cpp npc_blastmaster_emi_shortfuse. A gossip-started, player-attended escort
// through the dig: Blastmaster Emi walks his path, opening the southern then northern cave-in
// tunnels (each pours waves of Caverndeep Ambushers/Burrowers from hardcoded spawns), counting down
// and detonating the charges (the Explosion casts) to collapse each tunnel, and finally luring out
// Grubbis (+ his pet Chomper) — whose death completes the event. A wipe (Emi's death) fails it,
// reseals the tunnels, and despawns the waves.
//
// The phase machine runs out of combat (so it stays in sync with the waypoints, which inject its
// timers); the escort pauses at WP15 for the south blow and from WP19 for the north blow + Grubbis.
// At each of her four charge stops she raises one of the four dormant Explosive Charges (sorted
// east to west and by tunnel, as the instance's `TYPE_EXPLOSIVE_CHARGE` does), and each collapse
// sets off the charges she planted. The wave mobs advance out of the tunnels to the cave-in doors
// (`on_summoned`) and Grubbis/Chomper walk their DB template paths; only Emi's cosmetic
// face-the-door turns are omitted.

const GO_CAVE_IN_NORTH: u32 = 146_085;
const GO_CAVE_IN_SOUTH: u32 = 146_086;
/// The four Explosive Charges Emi plants — dormant (negative `spawntimesecs`) goobers, raised one
/// per charge stop. upstream: `GO_EXPLOSIVE_CHARGE`.
const GO_EXPLOSIVE_CHARGE: u32 = 144_065;
/// Two charges per tunnel. upstream: `MAX_EXPLOSIVES_PER_SIDE`.
const MAX_EXPLOSIVES_PER_SIDE: usize = 2;
/// How long a planted charge stands. upstream: `DoRespawnGameObject(guid, HOUR)`.
const EXPLOSIVE_CHARGE_UPTIME_SECS: u32 = 3_600;
const NPC_GRUBBIS: u32 = 7_361;
const NPC_CHOMPER: u32 = 6_215;
const NPC_CAVERNDEEP_BURROWER: u32 = 6_206;
const NPC_CAVERNDEEP_AMBUSHER: u32 = 6_207;
const SPELL_EXPLOSION_NORTH: u32 = 12_158;
const SPELL_EXPLOSION_SOUTH: u32 = 12_159;
const SPELL_FIREWORKS_RED: u32 = 11_542;

const SAY_START: i32 = -1_090_000;
const SAY_INTRO_1: i32 = -1_090_001;
const SAY_INTRO_2: i32 = -1_090_002;
const SAY_INTRO_3: i32 = -1_090_003;
const SAY_INTRO_4: i32 = -1_090_004;
const SAY_LOOK_1: i32 = -1_090_005;
const SAY_HEAR_1: i32 = -1_090_006;
const SAY_AGGRO_1: i32 = -1_090_007;
const SAY_CHARGE_1: i32 = -1_090_008;
const SAY_CHARGE_2: i32 = -1_090_009;
const SAY_BLOW_1_10: i32 = -1_090_010;
const SAY_BLOW_1_5: i32 = -1_090_011;
const SAY_BLOW_1: i32 = -1_090_012;
const SAY_FINISH_1: i32 = -1_090_013;
const SAY_LOOK_2: i32 = -1_090_014;
const SAY_HEAR_2: i32 = -1_090_015;
const SAY_CHARGE_3: i32 = -1_090_016;
const SAY_CHARGE_4: i32 = -1_090_017;
const SAY_BLOW_2_10: i32 = -1_090_018;
const SAY_BLOW_2_5: i32 = -1_090_019;
const SAY_BLOW_SOON: i32 = -1_090_020;
const SAY_BLOW_2: i32 = -1_090_021;
const SAY_FINISH_2: i32 = -1_090_022;
const SAY_GRUBBIS_SPAWN: i32 = -1_090_023;
const SAY_AGGRO_2: i32 = -1_090_028;

/// The neutral-passive faction Emi assumes for the escort, the gossip-flag bit, and his cosmetic
/// emotes. upstream: `FACTION_ESCORT_N_NEUTRAL_PASSIVE` / `UNIT_NPC_FLAG_GOSSIP` / the `HandleEmote`s.
const FACTION_ESCORT_N_NEUTRAL_PASSIVE: u32 = 113;
const EMI_NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
const EMOTE_ONESHOT_CHEER: u32 = 4;
const EMOTE_ONESHOT_POINT: u32 = 25;
const EMOTE_STATE_USESTANDING: u32 = 69;
/// The gossip option that starts the event, as a `gossip_texts` id resolved per session locale.
/// upstream: `GOSSIP_ITEM_START` (-3090000).
const GOSSIP_EMI_START: i32 = -3_090_000;
/// The escort path id + the range within which to find a cave-in door GO.
const EMI_ESCORT_PATH: u32 = 0;
const CAVE_IN_FIND_RANGE: f32 = 300.0;
/// How far from the cave-in door a wave mob's advance point is rolled (at a random angle).
/// upstream: `GetNearPoint(pDoor, …, 2.0f, frand(0.0f, 2 * M_PI_F))`.
const CAVE_IN_NEAR_DIST: f32 = 2.0;
/// Grubbis's and Chomper's `creature_movement_template` path (both entries carry `MovementType` 2
/// walks out of the tunnel on path 0). upstream: "Movement of Grubbis and Add to be handled by DB
/// waypoints" (`creature_movement_template` 7361/6215).
const GRUBBIS_TEMPLATE_PATH: u32 = 0;

/// The cave-in wave spawns `(pack, entry, x, y, z, o)`, summoned in packs 1..=7 as the event
/// progresses (pack 7 is Grubbis + Chomper). upstream: `asSummonInfo`.
// Some spawn orientations coincide with math constants (e.g. π/6); they are coordinates, not consts.
#[expect(clippy::approx_constant)]
const EMI_SUMMONS: [(u8, u32, f32, f32, f32, f32); 33] = [
    // First cave-in (south)
    (
        1,
        NPC_CAVERNDEEP_AMBUSHER,
        -566.811,
        -111.704,
        -151.189,
        5.986_48,
    ),
    (
        1,
        NPC_CAVERNDEEP_AMBUSHER,
        -568.588,
        -113.756,
        -151.187,
        0.069_813,
    ),
    (
        1,
        NPC_CAVERNDEEP_AMBUSHER,
        -570.233,
        -116.813,
        -151.227,
        0.296_706,
    ),
    (
        1,
        NPC_CAVERNDEEP_AMBUSHER,
        -550.633,
        -108.759,
        -153.965,
        0.890_118,
    ),
    (
        1,
        NPC_CAVERNDEEP_AMBUSHER,
        -558.972,
        -115.067,
        -151.880,
        0.523_599,
    ),
    (
        1,
        NPC_CAVERNDEEP_AMBUSHER,
        -556.672,
        -112.053,
        -152.826,
        0.488_692,
    ),
    (
        1,
        NPC_CAVERNDEEP_AMBUSHER,
        -552.642,
        -113.439,
        -153.073,
        0.802_851,
    ),
    (
        1,
        NPC_CAVERNDEEP_AMBUSHER,
        -549.125,
        -112.147,
        -153.799,
        0.750_492,
    ),
    (
        1,
        NPC_CAVERNDEEP_AMBUSHER,
        -546.744,
        -112.305,
        -154.223,
        0.925_025,
    ),
    (
        2,
        NPC_CAVERNDEEP_AMBUSHER,
        -571.407,
        -108.772,
        -150.655,
        5.480_334,
    ),
    (
        2,
        NPC_CAVERNDEEP_AMBUSHER,
        -573.797,
        -106.527,
        -150.411,
        5.550_147,
    ),
    (
        2,
        NPC_CAVERNDEEP_AMBUSHER,
        -576.378,
        -108.048,
        -150.423,
        5.585_053,
    ),
    (
        2,
        NPC_CAVERNDEEP_AMBUSHER,
        -576.697,
        -111.741,
        -150.648,
        5.759_586,
    ),
    (
        3,
        NPC_CAVERNDEEP_AMBUSHER,
        -571.316,
        -114.441,
        -151.093,
        6.021_386,
    ),
    (
        3,
        NPC_CAVERNDEEP_AMBUSHER,
        -570.313,
        -111.796,
        -151.040,
        2.042_035,
    ),
    // Second cave-in (north)
    (
        4,
        NPC_CAVERNDEEP_AMBUSHER,
        -474.595,
        -104.074,
        -146.048,
        2.338_741,
    ),
    (
        4,
        NPC_CAVERNDEEP_AMBUSHER,
        -477.940,
        -108.656,
        -145.739,
        1.553_343,
    ),
    (
        4,
        NPC_CAVERNDEEP_AMBUSHER,
        -475.663,
        -97.122,
        -146.596,
        1.291_544,
    ),
    (
        4,
        NPC_CAVERNDEEP_AMBUSHER,
        -480.523,
        -88.407,
        -146.377,
        3.001_966,
    ),
    (
        5,
        NPC_CAVERNDEEP_AMBUSHER,
        -474.294,
        -105.221,
        -145.975,
        2.251_475,
    ),
    (
        5,
        NPC_CAVERNDEEP_AMBUSHER,
        -481.183,
        -101.423,
        -146.377,
        2.146_755,
    ),
    (
        5,
        NPC_CAVERNDEEP_BURROWER,
        -475.087,
        -100.016,
        -146.438,
        2.303_835,
    ),
    (
        5,
        NPC_CAVERNDEEP_AMBUSHER,
        -478.856,
        -106.932,
        -145.853,
        1.658_063,
    ),
    (
        6,
        NPC_CAVERNDEEP_AMBUSHER,
        -473.876,
        -107.402,
        -145.838,
        2.024_582,
    ),
    (
        6,
        NPC_CAVERNDEEP_AMBUSHER,
        -490.513,
        -92.728,
        -148.095,
        3.054_326,
    ),
    (
        6,
        NPC_CAVERNDEEP_AMBUSHER,
        -491.401,
        -88.253,
        -148.036,
        3.560_472,
    ),
    (
        6,
        NPC_CAVERNDEEP_AMBUSHER,
        -479.143,
        -106.227,
        -145.910,
        1.727_876,
    ),
    (
        6,
        NPC_CAVERNDEEP_AMBUSHER,
        -475.319,
        -101.480,
        -146.272,
        2.234_021,
    ),
    (
        6,
        NPC_CAVERNDEEP_AMBUSHER,
        -485.156,
        -89.574,
        -146.930,
        3.071_779,
    ),
    (
        6,
        NPC_CAVERNDEEP_AMBUSHER,
        -482.252,
        -96.806,
        -146.660,
        2.303_835,
    ),
    (
        6,
        NPC_CAVERNDEEP_AMBUSHER,
        -477.987,
        -92.820,
        -146.694,
        3.124_139,
    ),
    // Grubbis and his pet
    (7, NPC_GRUBBIS, -476.376, -108.190, -145.776, 1.919_862),
    (7, NPC_CHOMPER, -473.133, -103.090, -146.116, 2.042_035),
];

/// upstream: `npc_blastmaster_emi_shortfuseAI`.
#[derive(Default)]
pub struct BlastmasterEmiAi {
    /// The event step (0 = idle, 1..=40 the timed beats). upstream: `m_uiPhase`.
    phase: u8,
    /// Milliseconds until the next beat (0 = waiting on a waypoint or on Grubbis). upstream:
    /// `m_uiPhaseTimer`.
    phase_timer: u32,
    /// The player who started the event. upstream: `m_playerGuid`.
    player: Option<ObjectGuid>,
    /// The once-per-combat "defend me" line guard. upstream: `m_bDidAggroText`.
    did_aggro_text: bool,
    /// Which cave-in tunnels are currently open (resealed on a wipe). upstream:
    /// `m_bSouthernCaveInOpened` / `m_bNorthernCaveInOpened`.
    south_open: bool,
    north_open: bool,
    /// The four charges, `[south, north][east-most first]`, sorted once the event starts.
    /// upstream: `instance_gnomeregan::m_aExplosiveSortedGuids`.
    sorted_charges: Option<[[Option<ObjectGuid>; MAX_EXPLOSIVES_PER_SIDE]; 2]>,
    /// The charges planted and not yet set off. upstream: `m_luiSpawnedExplosiveChargeGUIDs`.
    planted_charges: Vec<ObjectGuid>,
}

/// Sorts the map's Explosive Charges east to west, then fills the southern tunnel's two slots with
/// the charges nearer its cave-in and the northern tunnel's with the rest. Empty when either
/// cave-in is missing. upstream: `instance_gnomeregan::SetData(TYPE_GRUBBIS, IN_PROGRESS)` —
/// `sortFromEastToWest` + `GetDistanceOrder(pCaveInSouth, pCaveInNorth)`.
fn sort_explosive_charges(
    ctx: &ScriptCtx<'_>,
) -> [[Option<ObjectGuid>; MAX_EXPLOSIVES_PER_SIDE]; 2] {
    let mut sorted = [[None; MAX_EXPLOSIVES_PER_SIDE]; 2];
    let south = ctx.gameobject_spawns(GO_CAVE_IN_SOUTH).first().map(|s| s.1);
    let north = ctx.gameobject_spawns(GO_CAVE_IN_NORTH).first().map(|s| s.1);
    let (Some(south), Some(north)) = (south, north) else {
        return sorted;
    };
    let dist_sq = |a: &Position, b: &Position| {
        (a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)
    };
    let mut charges = ctx.gameobject_spawns(GO_EXPLOSIVE_CHARGE);
    charges.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
    let (mut on_south, mut on_north) = (0, 0);
    for (guid, at) in charges {
        if dist_sq(&at, &south) < dist_sq(&at, &north) && on_south < MAX_EXPLOSIVES_PER_SIDE {
            if let Some(slot) = sorted[0].get_mut(on_south) {
                *slot = Some(guid);
            }
            on_south += 1;
        } else if on_north < MAX_EXPLOSIVES_PER_SIDE {
            if let Some(slot) = sorted[1].get_mut(on_north) {
                *slot = Some(guid);
            }
            on_north += 1;
        }
    }
    sorted
}

impl BlastmasterEmiAi {
    /// Plants charge `index` of tunnel `side` (0 south, 1 north): raises it for an hour and
    /// remembers it for the collapse. upstream: `SetData(TYPE_EXPLOSIVE_CHARGE,
    /// DATA_EXPLOSIVE_CHARGE_1..4)` → `DoRespawnGameObject(m_aExplosiveSortedGuids[side][index],
    /// HOUR)`.
    fn plant_charge(&mut self, ctx: &mut ScriptCtx<'_>, side: usize, index: usize) {
        let sorted = *self
            .sorted_charges
            .get_or_insert_with(|| sort_explosive_charges(ctx));
        if let Some(&Some(charge)) = sorted.get(side).and_then(|row| row.get(index)) {
            ctx.raise_gameobject_for(charge, EXPLOSIVE_CHARGE_UPTIME_SECS);
            self.planted_charges.push(charge);
        }
    }

    /// Sets off every planted charge — Emi uses each. upstream: `SetData(TYPE_EXPLOSIVE_CHARGE,
    /// DATA_EXPLOSIVE_CHARGE_USE)` → `pExplosive->Use(pBlastmaster)`.
    fn set_off_charges(&mut self, ctx: &mut ScriptCtx<'_>) {
        for charge in std::mem::take(&mut self.planted_charges) {
            ctx.use_gameobject(charge);
        }
    }

    /// Whether the next beat is one of the four charge plantings (steps 11, 13, 26, 28). upstream:
    /// `npc_blastmaster_emi_shortfuseAI::IsPreparingExplosiveCharge`.
    fn is_preparing_explosive_charge(&self) -> bool {
        matches!(self.phase, 11 | 13 | 26 | 28)
    }

    /// Summons one wave pack at its hardcoded spawns; Grubbis announces himself. Grubbis and
    /// Chomper walk out on their `creature_movement_template` paths, the wave mobs are pointed at
    /// their cave-in door on arrival ([`Self::on_summoned`](CreatureScript::on_summoned)).
    /// upstream: `DoSummonPack` + the `JustSummoned` Grubbis line / DB-waypoint comment.
    fn summon_pack(ctx: &mut ScriptCtx<'_>, pack: u8) {
        for &(p, entry, x, y, z, o) in &EMI_SUMMONS {
            if p != pack {
                continue;
            }
            let guid = if entry == NPC_GRUBBIS || entry == NPC_CHOMPER {
                ctx.summon_on_path(
                    entry,
                    (x, y, z, o),
                    TempSpawn::dead(),
                    GRUBBIS_TEMPLATE_PATH,
                )
            } else {
                ctx.summon_at(entry, (x, y, z, o), TempSpawn::dead(), None, None)
            };
            if entry == NPC_GRUBBIS {
                ctx.creature_text(guid, SAY_GRUBBIS_SPAWN, None);
            }
        }
    }

    /// Toggles a cave-in tunnel door (open it as the wave starts, reseal it on the collapse).
    /// upstream: `DoUseDoorOrButton(GO_CAVE_IN_*)`.
    fn use_cave_in(ctx: &mut ScriptCtx<'_>, entry: u32) {
        if let Some(door) = ctx.nearest_gameobject_guid(entry, CAVE_IN_FIND_RANGE) {
            ctx.use_door(door);
        }
    }

    #[expect(
        clippy::too_many_lines,
        clippy::match_same_arms,
        reason = "one arm per event beat; some beats are deliberate no-op spacers (upstream's empty \
                  charge-info phases) that share a trivial body"
    )]
    fn run_phase(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        match self.phase {
            1 => {
                ctx.script_text(SAY_START, None);
                ctx.set_faction_temporary(
                    FACTION_ESCORT_N_NEUTRAL_PASSIVE,
                    TEMPFACTION_RESTORE_RESPAWN,
                );
                ctx.set_npc_flag(EMI_NPC_FLAG_GOSSIP, false);
                self.phase_timer = 5_000;
            }
            2 => {
                ctx.script_text(SAY_INTRO_1, None);
                self.phase_timer = 3_500;
            }
            3 => {
                if let Some(player) = self.player {
                    ctx.start_escort_path(Some(player), 0, EMI_ESCORT_PATH);
                }
                self.phase_timer = 0;
            }
            4 => {
                ctx.script_text(SAY_INTRO_2, None);
                self.phase_timer = 0;
            }
            5 => {
                ctx.script_text(SAY_INTRO_3, None);
                self.phase_timer = 6_000;
            }
            6 => {
                ctx.script_text(SAY_INTRO_4, None);
                self.phase_timer = 9_000;
            }
            7 => self.phase_timer = 2_000,
            8 => {
                ctx.script_text(SAY_LOOK_1, None);
                self.phase_timer = 5_000;
            }
            9 => {
                ctx.script_text(SAY_HEAR_1, None);
                self.phase_timer = 2_000;
            }
            10 => {
                Self::summon_pack(ctx, 1);
                self.phase_timer = 0;
            }
            11 => {
                Self::summon_pack(ctx, 2);
                self.plant_charge(ctx, 0, 0);
                ctx.set_emote_state(0);
                self.phase_timer = 1;
            }
            12 => self.phase_timer = 0,
            13 => {
                Self::summon_pack(ctx, 3);
                self.plant_charge(ctx, 0, 1);
                ctx.set_emote_state(0);
                self.phase_timer = 11_000;
            }
            14 => self.phase_timer = 1,
            15 => {
                ctx.script_text(SAY_CHARGE_2, None);
                self.phase_timer = 0;
            }
            16 => {
                ctx.script_text(SAY_BLOW_1_5, None);
                self.phase_timer = 5_000;
            }
            17 => {
                ctx.script_text(SAY_BLOW_1, None);
                self.phase_timer = 1_000;
            }
            18 => {
                ctx.cast(me, SPELL_EXPLOSION_SOUTH);
                self.phase_timer = 500;
            }
            19 => {
                // Collapse the southern tunnel and set off its charges.
                Self::use_cave_in(ctx, GO_CAVE_IN_SOUTH);
                self.south_open = false;
                self.set_off_charges(ctx);
                self.phase_timer = 5_000;
            }
            20 => {
                ctx.emote(EMOTE_ONESHOT_CHEER);
                self.phase_timer = 6_000;
            }
            21 => {
                ctx.script_text(SAY_FINISH_1, None);
                self.phase_timer = 6_000;
            }
            22 => {
                ctx.script_text(SAY_LOOK_2, None);
                self.phase_timer = 3_000;
            }
            23 => self.phase_timer = 3_000,
            24 => {
                ctx.script_text(SAY_HEAR_2, None);
                self.phase_timer = 8_000;
            }
            25 => {
                ctx.set_escort_paused(false);
                Self::summon_pack(ctx, 4);
                self.phase_timer = 0;
            }
            26 => {
                Self::summon_pack(ctx, 5);
                self.plant_charge(ctx, 1, 0);
                ctx.set_emote_state(0);
                self.phase_timer = 1;
            }
            27 => self.phase_timer = 0,
            28 => {
                Self::summon_pack(ctx, 6);
                self.plant_charge(ctx, 1, 1);
                ctx.set_emote_state(0);
                self.phase_timer = 10_000;
            }
            29 => self.phase_timer = 1,
            30 => {
                ctx.script_text(SAY_CHARGE_4, None);
                self.phase_timer = 0;
            }
            31 => {
                ctx.script_text(SAY_BLOW_2_10, None);
                self.phase_timer = 5_000;
            }
            32 => {
                ctx.script_text(SAY_BLOW_2_5, None);
                self.phase_timer = 1_000;
            }
            33 => {
                // Lure out Grubbis; the phase clock waits on his death (on_summon_died).
                Self::summon_pack(ctx, 7);
                self.phase_timer = 0;
            }
            34 => {
                ctx.emote(EMOTE_ONESHOT_CHEER);
                self.phase_timer = 5_000;
            }
            35 => {
                ctx.script_text(SAY_BLOW_SOON, None);
                self.phase_timer = 5_000;
            }
            36 => {
                ctx.script_text(SAY_BLOW_2, None);
                self.phase_timer = 2_000;
            }
            37 => {
                ctx.emote(EMOTE_ONESHOT_POINT);
                self.phase_timer = 1_000;
            }
            38 => {
                ctx.cast(me, SPELL_EXPLOSION_NORTH);
                self.phase_timer = 500;
            }
            39 => {
                // Collapse the northern tunnel and set off its charges.
                Self::use_cave_in(ctx, GO_CAVE_IN_NORTH);
                self.north_open = false;
                self.set_off_charges(ctx);
                self.phase_timer = 8_000;
            }
            40 => {
                ctx.cast(me, SPELL_FIREWORKS_RED);
                ctx.script_text(SAY_FINISH_2, None);
                self.phase_timer = 0;
            }
            _ => {}
        }
        self.phase += 1;
    }
}

impl CreatureScript for BlastmasterEmiAi {
    fn refuses_attack(&self) -> bool {
        // While she prepares an explosive charge she starts no fight, so the ambushers hitting her
        // leave her event clock running. upstream: `AttackStart` / `MoveInLineOfSight` —
        // `if (IsPreparingExplosiveCharge()) return;`.
        self.is_preparing_explosive_charge()
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.did_aggro_text = false;
        // Keep the event state while the escort is underway. upstream: the `!HasEscortState` guard.
        if !ctx.is_escorting() {
            self.phase = 0;
            self.phase_timer = 0;
            self.south_open = false;
            self.north_open = false;
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // Offer the start option only before the event (or after a failed attempt). upstream: the
        // `NOT_STARTED || FAIL` gate.
        let state = ctx.map_get_data(TYPE_GRUBBIS);
        let items: &[GossipRowId] = if state == ENCOUNTER_NOT_STARTED || state == ENCOUNTER_FAIL {
            &[GossipRowId::new(
                gossip_icon::CHAT,
                GOSSIP_EMI_START,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF + 1,
            )]
        } else {
            &[]
        };
        ctx.send_gossip_menu_ids(player, 0, items);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: GossipSelect_npc_blastmaster_emi_shortfuse — the menu always closes, the event
        // only starts on the start row and only from NOT_STARTED/FAIL.
        ctx.close_gossip(player);
        if action != gossip_action::INFO_DEF + 1 {
            return;
        }
        let state = ctx.map_get_data(TYPE_GRUBBIS);
        if state != ENCOUNTER_NOT_STARTED && state != ENCOUNTER_FAIL {
            return;
        }
        // Start the event, sorting the charges she will plant. upstream: StartEvent →
        // `SetData(TYPE_GRUBBIS, IN_PROGRESS)` (which sorts `m_aExplosiveSortedGuids`).
        ctx.map_set_data(TYPE_GRUBBIS, ENCOUNTER_IN_PROGRESS);
        self.sorted_charges = Some(sort_explosive_charges(ctx));
        self.player = Some(player);
        self.phase = 1;
        self.phase_timer = 1_000;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // A one-in-three chance to bark a defend line, once per combat. upstream: AttackedBy.
        if self.did_aggro_text {
            return;
        }
        self.did_aggro_text = true;
        if urand(0, 2) == 0 {
            let line = if urand(0, 1) == 0 {
                SAY_AGGRO_1
            } else {
                SAY_AGGRO_2
            };
            ctx.script_text(line, Some(who));
        }
    }

    fn waypoint_start(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        match point_id {
            10 => {
                if !self.south_open {
                    Self::use_cave_in(ctx, GO_CAVE_IN_SOUTH);
                    self.south_open = true;
                }
            }
            12 => ctx.script_text(SAY_CHARGE_1, None),
            16 => {
                ctx.script_text(SAY_CHARGE_3, None);
                if !self.north_open {
                    Self::use_cave_in(ctx, GO_CAVE_IN_NORTH);
                    self.north_open = true;
                }
            }
            _ => {}
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        match point_id {
            4 => self.phase_timer = 1_000,
            9 => self.phase_timer = 2_000,
            11 | 16 => {
                ctx.set_emote_state(EMOTE_STATE_USESTANDING);
                self.phase_timer = 15_000;
            }
            13 | 17 => {
                ctx.set_emote_state(EMOTE_STATE_USESTANDING);
                self.phase_timer = 10_000;
            }
            15 => {
                ctx.set_escort_paused(true);
                ctx.script_text(SAY_BLOW_1_10, None);
                self.phase_timer = 5_000;
            }
            19 => {
                self.phase_timer = 2_000;
                ctx.set_escort_paused(true);
            }
            _ => {}
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Each wave mob advances out of its tunnel to the cave-in door it poured from, pressing
        // the assault on the party at the barricade (packs summoned past phase 20 belong to the
        // northern tunnel; Grubbis and Chomper walk their DB paths instead). upstream:
        // `JustSummoned` → `GetNearPoint(pDoor, …, 2.0f, frand(0.0f, 2 * M_PI_F))` +
        // `MovePoint(1, …)` with the door picked by `m_uiPhase > 20`.
        if entry == NPC_CAVERNDEEP_AMBUSHER || entry == NPC_CAVERNDEEP_BURROWER {
            let door = if self.phase > 20 {
                GO_CAVE_IN_NORTH
            } else {
                GO_CAVE_IN_SOUTH
            };
            if let Some((dx, dy, dz)) = ctx.nearest_gameobject(door, CAVE_IN_FIND_RANGE) {
                let angle = frand(0.0, std::f32::consts::TAU);
                ctx.move_summon_to(
                    summon,
                    dx + CAVE_IN_NEAR_DIST * angle.cos(),
                    dy + CAVE_IN_NEAR_DIST * angle.sin(),
                    dz,
                    1,
                );
            }
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // Grubbis's death completes the event and kicks the finale. upstream:
        // SummonedCreatureJustDied(Grubbis) → SetData(DONE) + the 1s timer.
        if entry == NPC_GRUBBIS {
            ctx.map_set_data(TYPE_GRUBBIS, ENCOUNTER_DONE);
            self.phase_timer = 1_000;
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // A wipe fails the event (setting off any charge already planted), reseals any open tunnel,
        // and despawns the waves. upstream: JustDied → `SetData(TYPE_GRUBBIS, FAIL)` →
        // `SetData(TYPE_EXPLOSIVE_CHARGE, DATA_EXPLOSIVE_CHARGE_USE)`.
        ctx.map_set_data(TYPE_GRUBBIS, ENCOUNTER_FAIL);
        self.set_off_charges(ctx);
        if self.south_open {
            Self::use_cave_in(ctx, GO_CAVE_IN_SOUTH);
        }
        if self.north_open {
            Self::use_cave_in(ctx, GO_CAVE_IN_NORTH);
        }
        ctx.despawn_summons();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The beats advance only out of combat, keeping them in step with the waypoints. upstream:
        // the `m_uiPhaseTimer && !GetVictim()` gate in UpdateEscortAI.
        if self.phase_timer == 0 || ctx.victim().is_some() {
            return;
        }
        if self.phase_timer <= diff {
            self.run_phase(ctx);
        } else {
            self.phase_timer -= diff;
        }
    }
}

#[cfg(test)]
mod tests {
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, MapEffect, MapScript,
    };

    use super::{
        GO_FLAG_LOCKED, GO_RED_ROCKET, GO_THE_FINAL_CHAMBER, InstanceGnomeregan, TYPE_GRUBBIS,
        TYPE_THERMAPLUGG,
    };

    #[test]
    fn grubbis_done_respawns_the_red_rockets() {
        // Arrange
        let mut instance = InstanceGnomeregan::default();

        // Act: the Blastmaster event completes.
        instance.set_data(TYPE_GRUBBIS, ENCOUNTER_DONE);

        // Assert: the Red Rocket launchers are raised (upstream DoRespawnGameObject per rocket).
        assert!(
            instance
                .take_effects()
                .contains(&MapEffect::RespawnGameObject {
                    entry: GO_RED_ROCKET,
                    despawn_secs: 3_600,
                }),
            "TYPE_GRUBBIS DONE should respawn the Red Rockets"
        );
        assert_eq!(instance.get_data(TYPE_GRUBBIS), ENCOUNTER_DONE);
    }

    #[test]
    fn grubbis_in_progress_or_fail_leaves_the_rockets_down() {
        // Arrange
        let mut instance = InstanceGnomeregan::default();

        // Act: the event starts, then wipes.
        instance.set_data(TYPE_GRUBBIS, ENCOUNTER_IN_PROGRESS);
        instance.set_data(TYPE_GRUBBIS, ENCOUNTER_FAIL);

        // Assert: no rocket respawn on either transition.
        assert!(
            !instance
                .take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::RespawnGameObject { .. })),
            "only DONE raises the rockets"
        );
    }

    #[test]
    fn engaging_thermaplugg_locks_the_final_chamber_and_his_death_unlocks_it() {
        // Arrange
        let mut instance = InstanceGnomeregan::default();

        // Act: the fight starts.
        instance.set_data(TYPE_THERMAPLUGG, ENCOUNTER_IN_PROGRESS);

        // Assert: the door carries GO_FLAG_LOCKED (its lock 86 is quick-open) and shuts.
        let effects = instance.take_effects();
        assert!(effects.contains(&MapEffect::SetGameObjectFlag {
            entry: GO_THE_FINAL_CHAMBER,
            flag: GO_FLAG_LOCKED,
            on: true,
        }));
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_THE_FINAL_CHAMBER,
            open: false,
        }));

        // Act: Thermaplugg dies.
        instance.set_data(TYPE_THERMAPLUGG, ENCOUNTER_DONE);

        // Assert: the flag drops and the door reopens.
        let effects = instance.take_effects();
        assert!(effects.contains(&MapEffect::SetGameObjectFlag {
            entry: GO_THE_FINAL_CHAMBER,
            flag: GO_FLAG_LOCKED,
            on: false,
        }));
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_THE_FINAL_CHAMBER,
            open: true,
        }));
    }

    #[test]
    fn a_thermaplugg_wipe_also_unlocks_the_final_chamber() {
        // Arrange: the fight starts (door locked shut).
        let mut instance = InstanceGnomeregan::default();
        instance.set_data(TYPE_THERMAPLUGG, ENCOUNTER_IN_PROGRESS);
        let _ = instance.take_effects();

        // Act: the party wipes.
        instance.set_data(TYPE_THERMAPLUGG, ENCOUNTER_FAIL);

        // Assert: FAIL clears the flag and reopens the door like DONE does.
        let effects = instance.take_effects();
        assert!(effects.contains(&MapEffect::SetGameObjectFlag {
            entry: GO_THE_FINAL_CHAMBER,
            flag: GO_FLAG_LOCKED,
            on: false,
        }));
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_THE_FINAL_CHAMBER,
            open: true,
        }));
    }
}

#[cfg(test)]
mod emi_charge_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{BlastmasterEmiAi, NPC_CAVERNDEEP_AMBUSHER};

    /// Blastmaster Emi Shortfuse.
    const NPC_EMI: u32 = 7_998;

    /// Emi at event step `phase` (the next beat to run) with a Caverndeep Ambusher beside her.
    fn emi_at_phase(phase: u8) -> (ScriptHarness, shared::ObjectGuid, shared::ObjectGuid) {
        let mut map = ScriptHarness::new();
        let emi = map.spawn_creature(NPC_EMI, |_| {});
        map.attach_script(
            emi,
            Box::new(BlastmasterEmiAi {
                phase,
                phase_timer: 15_000,
                ..BlastmasterEmiAi::default()
            }),
        );
        let ambusher = map.spawn_creature(NPC_CAVERNDEEP_AMBUSHER, |_| {});
        (map, emi, ambusher)
    }

    /// While she prepares an explosive charge (steps 11, 13, 26 and 28) Emi takes no victim, so
    /// the ambushers hitting her do not stop her event clock.
    /// upstream: `gnomeregan.cpp` `npc_blastmaster_emi_shortfuseAI::AttackStart` /
    /// `MoveInLineOfSight` — `if (IsPreparingExplosiveCharge()) return;`.
    #[tokio::test]
    async fn emi_planting_a_charge_does_not_fight_back() {
        for phase in [11, 13, 26, 28] {
            // Arrange
            let (mut map, emi, ambusher) = emi_at_phase(phase);
            map.engage(ambusher, emi);

            // Act — anything that would set her attacking.
            map.engage(emi, ambusher);

            // Assert
            assert_eq!(map.victim(emi), None, "Emi keeps planting at step {phase}");
        }
    }

    /// Between charges she defends herself as any escort does.
    #[tokio::test]
    async fn emi_between_charges_fights_back() {
        let (mut map, emi, ambusher) = emi_at_phase(12);
        map.engage(emi, ambusher);
        assert_eq!(map.victim(emi), Some(ambusher));
    }
}

#[cfg(test)]
mod thermaplugg_tests {
    use world_core::world::TempSpawn;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        GNOME_FACE_GOS, INITIAL_ARMED_FACE, InstanceGnomeregan, NPC_THERMAPLUGG, NPC_WALKING_BOMB,
        ThermapluggAi,
    };

    /// `GO_STATE_ACTIVE` / `GO_STATE_READY`.
    const GO_STATE_ACTIVE: u8 = 0;
    const GO_STATE_READY: u8 = 1;

    /// His death darkens every gnome face still lit. upstream: `instance_gnomeregan.cpp`
    /// `SetData(TYPE_THERMAPLUGG, DONE)` — `for (i < MAX_GNOME_FACES) DoDeactivateBombFace(i)`.
    #[tokio::test]
    async fn thermapluggs_death_darkens_the_lit_gnome_faces() {
        // Arrange — the fight opens, lighting the initial face.
        let mut map = ScriptHarness::new().with_map_script(Box::<InstanceGnomeregan>::default());
        let player = map.spawn_player();
        let face = map.spawn_gameobject(
            *GNOME_FACE_GOS
                .get(INITIAL_ARMED_FACE)
                .expect("the initial face"),
            |_| {},
        );
        let boss = map.spawn_scripted(NPC_THERMAPLUGG, Box::<ThermapluggAi>::default(), |_| {});
        map.dispatch(boss, |script, ctx| script.aggro(ctx, player));
        assert_eq!(map.gameobject_state(face), Some(GO_STATE_ACTIVE));

        // Act
        map.kill(boss, player);

        // Assert
        assert_eq!(map.gameobject_state(face), Some(GO_STATE_READY));
    }

    /// A Walking Bomb first rolls down off its panel to a point 80% of the way from where he stood
    /// at the pull to where it appeared, two yards below his pull height; once it lands there it
    /// follows him. upstream: `boss_thermaplugg.cpp` `JustSummoned` (`MovePoint(1, 0.2 *
    /// m_afSpawnPos + 0.8 * summon, m_afSpawnPos[2] - 2.0f)`), `SummonedMovementInform` (the
    /// landed list) and `UpdateAI` (`MoveFollow(m_creature, 0.0f, 0.0f)`).
    #[tokio::test]
    async fn a_walking_bomb_rolls_off_its_panel_then_follows_him() {
        // Arrange — the pull at (-530, 670, -313); he has since been knocked elsewhere.
        let mut map = ScriptHarness::new().with_map_script(Box::<InstanceGnomeregan>::default());
        let player = map.spawn_player();
        let boss = map.spawn_scripted(NPC_THERMAPLUGG, Box::<ThermapluggAi>::default(), |c| {
            c.position.x = -530.0;
            c.position.y = 670.0;
            c.position.z = -313.0;
        });
        map.engage(boss, player);
        map.ctx(boss).near_teleport(-520.0, 660.0, -313.0, 0.0);
        let bomb = map.spawn_creature(NPC_WALKING_BOMB, |c| {
            c.position.x = -560.0;
            c.position.y = 700.0;
            c.position.z = -316.0;
        });

        // Act — the bomb lands.
        map.dispatch(boss, |script, ctx| {
            script.on_summoned(ctx, bomb, NPC_WALKING_BOMB);
        });

        // Assert
        let (x, y, z) = map.point_destination(bomb).expect("the bomb rolls");
        assert!((x + 554.0).abs() < 0.01 && (y - 694.0).abs() < 0.01 && (z + 315.0).abs() < 0.01);

        // Act — it reaches the floor, and he ticks.
        map.dispatch(boss, |script, ctx| {
            script.summoned_movement_inform(ctx, bomb, 1);
        });
        map.update(boss, 1);

        // Assert
        assert!(map.ctx(boss).creature_is_following(bomb));
    }

    /// The face's bombs vanish the moment they die. upstream: `SummonCreature(NPC_WALKING_BOMB, …,
    /// TEMPSPAWN_CORPSE_DESPAWN, 0)`.
    #[tokio::test]
    async fn the_walking_bombs_leave_no_corpse() {
        // Arrange — the fight is on, the initial face armed.
        let mut map = ScriptHarness::new().with_map_script(Box::<InstanceGnomeregan>::default());
        let player = map.spawn_player();
        let boss = map.spawn_scripted(NPC_THERMAPLUGG, Box::<ThermapluggAi>::default(), |_| {});
        map.engage(boss, player);

        // Act — the face's first bomb is due.
        map.update(boss, 3_000);

        // Assert
        let bombs: Vec<_> = map
            .summon_requests()
            .into_iter()
            .filter(|r| r.entry == NPC_WALKING_BOMB)
            .collect();
        assert!(!bombs.is_empty());
        assert!(bombs.iter().all(|r| r.spawn == TempSpawn::corpse()));
    }

    /// Back home after a wipe, he takes his Walking Bombs with him. upstream:
    /// `boss_thermaplugg.cpp` `JustReachedHome` — `ForcedDespawn` over `m_lSummonedBombGUIDs`.
    #[tokio::test]
    async fn a_wipe_despawns_the_walking_bombs() {
        // Arrange — a bomb of his is trundling about.
        let mut map = ScriptHarness::new().with_map_script(Box::<InstanceGnomeregan>::default());
        let boss = map.spawn_scripted(NPC_THERMAPLUGG, Box::<ThermapluggAi>::default(), |_| {});
        let bomb = map.next_summon_guid(NPC_WALKING_BOMB);
        map.ctx(boss).summon_at(
            NPC_WALKING_BOMB,
            (0.0, 0.0, 0.0, 0.0),
            world_core::world::TempSpawn::dead(),
            None,
            None,
        );
        map.land_summon(bomb, boss);
        assert!(map.creature(bomb).is_some());

        // Act — he evades and reaches home.
        map.evade(boss);
        map.reach_home(boss);

        // Assert
        assert!(map.creature(bomb).is_none());
    }
}

#[cfg(test)]
mod explosive_charge_tests {
    use shared::ObjectGuid;
    use world_core::world::testkit::ScriptHarness;

    use super::{BlastmasterEmiAi, GO_CAVE_IN_NORTH, GO_CAVE_IN_SOUTH, GO_EXPLOSIVE_CHARGE};

    /// Blastmaster Emi Shortfuse.
    const NPC_EMI: u32 = 7_998;
    /// `GO_STATE_ACTIVE`.
    const GO_STATE_ACTIVE: u8 = 0;

    /// The excavation as classic-db lays it out: both cave-ins and the four dormant charges
    /// (`gameobject` 900090-900093), returned in their sorted order — south east-most, south,
    /// north east-most, north.
    fn excavation(map: &mut ScriptHarness) -> [ObjectGuid; 4] {
        let place = |map: &mut ScriptHarness, entry, (x, y, z): (f32, f32, f32)| {
            map.spawn_gameobject(entry, |go| {
                go.position.x = x;
                go.position.y = y;
                go.position.z = z;
            })
        };
        // The excavation straddles a grid line (x = -533.33): load both sides.
        map.load_grid_at(-520.0, -100.0);
        map.load_grid_at(-540.0, -100.0);
        place(map, GO_CAVE_IN_SOUTH, (-541.607, -105.434, -151.829));
        place(map, GO_CAVE_IN_NORTH, (-505.096, -93.973, -147.814));
        let mut charge = |(x, y, z): (f32, f32, f32)| {
            map.spawn_dormant_gameobject(GO_EXPLOSIVE_CHARGE, 86_400, |go| {
                go.position.x = x;
                go.position.y = y;
                go.position.z = z;
                go.go_type = 10;
            })
        };
        let c0 = charge((-541.866, -98.528, -155.855));
        let c1 = charge((-535.176, -105.624, -156.001));
        let c2 = charge((-506.603, -88.837, -151.090));
        let c3 = charge((-503.869, -97.235, -150.952));
        [c1, c0, c3, c2]
    }

    /// Emi plants one charge at each of her four stops — the two southern ones east to west, then
    /// the two northern ones — and each collapse sets off the charges planted for it.
    /// upstream: `gnomeregan.cpp` phases 11/13/26/28 → `SetData(TYPE_EXPLOSIVE_CHARGE,
    /// DATA_EXPLOSIVE_CHARGE_1..4)` and phases 19/39 → `DATA_EXPLOSIVE_CHARGE_USE`;
    /// `instance_gnomeregan.cpp` `m_aExplosiveSortedGuids` and `pExplosive->Use(pBlastmaster)`.
    #[tokio::test]
    async fn emi_plants_the_four_charges_in_order_and_sets_them_off() {
        // Arrange — Emi about to run step 11.
        let mut map = ScriptHarness::new();
        let charges = excavation(&mut map);
        let [south_1, south_2, north_1, north_2] = charges;
        let emi = map.spawn_creature(NPC_EMI, |_| {});
        map.attach_script(
            emi,
            Box::new(BlastmasterEmiAi {
                phase: 11,
                phase_timer: 1,
                ..BlastmasterEmiAi::default()
            }),
        );

        // Act — step 11 plants the first southern charge, and only it.
        map.update(emi, 1);

        // Assert
        assert!(map.gameobject_spawned(south_1));
        assert!(!map.gameobject_spawned(south_2));
        assert!(!map.gameobject_spawned(north_1));
        assert!(!map.gameobject_spawned(north_2));

        // Act — step 12 is a spacer that waits on a waypoint; step 13 plants the second.
        map.update(emi, 1);
        map.attach_script(
            emi,
            Box::new(BlastmasterEmiAi {
                phase: 13,
                phase_timer: 1,
                ..BlastmasterEmiAi::default()
            }),
        );
        map.update(emi, 1);

        // Assert
        assert!(map.gameobject_spawned(south_2));
        assert!(!map.gameobject_spawned(north_1));
        assert!(!map.gameobject_spawned(north_2));

        // Arrange — the collapse beat, with both southern charges planted.
        map.attach_script(
            emi,
            Box::new(BlastmasterEmiAi {
                phase: 19,
                phase_timer: 1,
                planted_charges: vec![south_1, south_2],
                ..BlastmasterEmiAi::default()
            }),
        );

        // Act
        map.update(emi, 1);

        // Assert — both are set off.
        assert_eq!(map.gameobject_state(south_1), Some(GO_STATE_ACTIVE));
        assert_eq!(map.gameobject_state(south_2), Some(GO_STATE_ACTIVE));
    }

    /// The northern pair goes in at steps 26 and 28, east-most first.
    #[tokio::test]
    async fn emi_plants_the_northern_charges_at_steps_26_and_28() {
        // Arrange
        let mut map = ScriptHarness::new();
        let [_, _, north_1, north_2] = excavation(&mut map);
        let emi = map.spawn_creature(NPC_EMI, |_| {});
        map.attach_script(
            emi,
            Box::new(BlastmasterEmiAi {
                phase: 26,
                phase_timer: 1,
                ..BlastmasterEmiAi::default()
            }),
        );

        // Act / Assert
        map.update(emi, 1);
        assert!(map.gameobject_spawned(north_1));
        assert!(!map.gameobject_spawned(north_2));
        map.attach_script(
            emi,
            Box::new(BlastmasterEmiAi {
                phase: 28,
                phase_timer: 1,
                ..BlastmasterEmiAi::default()
            }),
        );
        map.update(emi, 1);
        assert!(map.gameobject_spawned(north_2));
    }
}
