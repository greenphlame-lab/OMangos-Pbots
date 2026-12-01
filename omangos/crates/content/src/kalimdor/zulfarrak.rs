//! Zul'Farrak instance script (map 209): the eight boss encounter slots (combat/evade/death
//! tracking), the Gahz'rilla gong, the pyramid "Unlocking" event with its trapped-troll march,
//! the Antu'sul chamber trigger, and the End Door behind the pyramid.
//!
//! Ports `instance_zulfarrak` (the `IN_PROGRESS`/`FAIL`/`DONE` slot tracking, the
//! `TYPE_NEKRUM` + `TYPE_SEZZZIZ` → `TYPE_PYRAMID_EVENT` compound, the End Door standing open on
//! reload once the pyramid event is done (Weegli's barrel opens it in play) — and the `Update` loop
//! that marches the trapped Sandfury trolls at Sergeant Bly) plus the `zulfarrak.cpp` handlers: the
//! gong gate ([`GongOfZulfarrak`]), the pyramid-event start gate
//! ([`UnlockingSpell`]/[`UnlockingEvent`]), and the Antu'sul area trigger
//! ([`AntusulChamberTrigger`]). Only save/restore is deferred
//! (a 5-man; the port persists raids only).
//!
//! Also ports **Zum'rah** ([`ZumrahAi`]) — the neutral-until-approached shadow priest (his
//! raise-the-dead summon is a data-block: no shallow-grave gameobjects are spawned).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/zulfarrak/`
//! [`instance_zulfarrak`], [`zulfarrak`], [`boss_zumrah`].

use std::collections::HashSet;

use rand::Rng;
use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    AreaTriggerScript, CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS,
    ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, EventScript, MapEffect, MapScript, SpellScript,
};
use world_core::world::{EventCtx, ScriptCtx, TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// Encounter slots. upstream: `zulfarrak.h` `TYPE_*`.
const TYPE_VELRATHA: u32 = 0;
const TYPE_GAHZRILLA: u32 = 1;
const TYPE_ANTUSUL: u32 = 2;
const TYPE_THEKA: u32 = 3;
const TYPE_ZUMRAH: u32 = 4;
const TYPE_NEKRUM: u32 = 5;
const TYPE_SEZZZIZ: u32 = 6;
const TYPE_CHIEF_SANDSCALP: u32 = 7;
const TYPE_PYRAMID_EVENT: u32 = 8;
/// upstream: `MAX_ENCOUNTER` (the nine encounter slots above).
const ENCOUNTER_COUNT: usize = 9;

/// The bosses whose death advances an encounter slot. upstream: `NPC_*` in `OnCreatureDeath`.
const NPC_VELRATHA: u32 = 7795;
const NPC_GAHZRILLA: u32 = 7273;
const NPC_ANTUSUL: u32 = 8127;
const NPC_THEKA: u32 = 7272;
const NPC_ZUMRAH: u32 = 7271;
const NPC_NEKRUM: u32 = 7796;
const NPC_SEZZZIZ: u32 = 7275;
const NPC_CHIEF_SANDSCALP: u32 = 7267;

/// The End Door behind the pyramid. upstream: `GO_END_DOOR`.
const GO_END_DOOR: u32 = 146_084;

/// The pyramid gauntlet's cast: Sergeant Bly (the march target) and the five trapped Sandfury
/// troll entries the event summons around him. upstream: `zulfarrak.h` `NPC_SERGEANT_BLY`,
/// `NPC_SANDFURY_SLAVE`/`_DRUDGE`/`_CRETIN`/`_ACOLYTE`/`_ZEALOT`.
const NPC_SERGEANT_BLY: u32 = 7_604;
const PYRAMID_TROLL_ENTRIES: [u32; 5] = [7_787, 7_788, 7_789, 8_876, 8_877];

/// Where the gong summons Gahz'rilla — the `dbscripts_on_event` 2488 row (`TEMP_SUMMON` 7273,
/// delay 2000 ms, no despawn), run natively by [`InstanceZulfarrak::update`] because the gong
/// handler always consumes the event. upstream: `dbscripts_on_event` id 2488.
const GAHZRILLA_SUMMON: Position = Position {
    map: 209,
    zone: 0,
    x: 1_667.54,
    y: 1_190.57,
    z: -2.804_44,
    orientation: 0.890_118,
};
/// The 2488 row's 2 s delay between the ring and the splash. upstream: `dbscripts_on_event` 2488
/// `delay`.
const GAHZRILLA_SUMMON_DELAY_MS: u32 = 2_000;
/// The 2488 second row's 3 s delay (from the ring, as every row of one script is timed) before he
/// starts his walk out of the pool: `command 20` (`SCRIPT_COMMAND_MOVEMENT`), `datalong 2`
/// (`WAYPOINT_MOTION_TYPE`) on the buddy 7273 — "Gahz'rilla - Start WP Movement Out Of Pool".
/// upstream: `dbscripts_on_event` 2488 `delay`.
const GAHZRILLA_MOVE_DELAY_MS: u32 = 3_000;

/// The first troll wave marches 20 s after the pyramid event starts. upstream:
/// `m_uiPyramidEventTimer = 20000`.
const PYRAMID_FIRST_WAVE_MS: u32 = 20_000;
/// Each marched troll walks to a random point within 4 yd of Bly. upstream:
/// `pBly->GetRandomPoint(…, 4.0f, …)`.
const PYRAMID_MARCH_RADIUS: f32 = 4.0;

/// Script 2488's second row on Gahz'rilla: `SCRIPT_COMMAND_MOVEMENT` with `datalong 2`
/// (`WAYPOINT_MOTION_TYPE`) and no path id — his default path.
/// upstream: `dbscripts_on_event` 2488 (delay 3000, command 20).
fn gahzrilla_walk_out(guid: ObjectGuid) -> MapEffect {
    MapEffect::CreatureMovement {
        guid,
        movement_type: world_core::scripts::WAYPOINT_MOTION_TYPE,
        param: 0,
    }
}

/// The encounter slot a tracked boss entry drives, if any. upstream: the `switch (GetEntry())`
/// shared by `OnCreatureEnterCombat` / `OnCreatureEvade` / `OnCreatureDeath`.
fn encounter_slot(entry: u32) -> Option<u32> {
    match entry {
        NPC_VELRATHA => Some(TYPE_VELRATHA),
        NPC_GAHZRILLA => Some(TYPE_GAHZRILLA),
        NPC_ANTUSUL => Some(TYPE_ANTUSUL),
        NPC_THEKA => Some(TYPE_THEKA),
        NPC_ZUMRAH => Some(TYPE_ZUMRAH),
        NPC_NEKRUM => Some(TYPE_NEKRUM),
        NPC_SEZZZIZ => Some(TYPE_SEZZZIZ),
        NPC_CHIEF_SANDSCALP => Some(TYPE_CHIEF_SANDSCALP),
        _ => None,
    }
}

/// The march re-arm delay: usually 3–10 s, one roll in three just a second. upstream:
/// `urand(0, 2) ? urand(3000, 10000) : 1000`.
fn pyramid_rearm_ms() -> u32 {
    if urand(0, 2) == 0 {
        1_000
    } else {
        urand(3_000, 10_000)
    }
}

/// A uniform random point within `radius` of `(x, y)` — the engine's move resolves the height.
/// upstream: `WorldObject::GetRandomPoint`.
fn random_point_around(x: f32, y: f32, radius: f32) -> (f32, f32) {
    let mut rng = rand::rng();
    let angle = rng.random_range(0.0..std::f32::consts::TAU);
    let dist = radius * rng.random::<f32>().sqrt();
    (x + dist * angle.cos(), y + dist * angle.sin())
}

/// upstream: `instance_zulfarrak` (`InstanceData` for map 209).
#[derive(Default)]
pub struct InstanceZulfarrak {
    /// The nine encounter states, indexed by `TYPE_*`. upstream: `m_auiEncounter`.
    encounter: [u32; ENCOUNTER_COUNT],
    /// The trapped Sandfury trolls not yet marched (each is consumed when picked, marched or
    /// not). upstream: `m_lPyramidTrollsGuidList`.
    pyramid_trolls: Vec<ObjectGuid>,
    /// Trolls currently fighting — the port's view of upstream's live `pTroll->GetVictim()`
    /// check (the map hooks are the only combat signal here; evade clears an entry).
    trolls_in_combat: HashSet<ObjectGuid>,
    /// Trolls that died before being picked. upstream: the live `!pTroll->IsAlive()` check.
    dead_trolls: HashSet<ObjectGuid>,
    /// Sergeant Bly's guid and spawn point — the march anchor. upstream: `m_npcEntryGuidStore`
    /// (`NPC_SERGEANT_BLY`) read live in `Update`.
    bly: Option<(ObjectGuid, Position)>,
    /// Whether Bly has died (the march stops for good). upstream: the `!pBly->IsAlive()` arm.
    bly_dead: bool,
    /// Countdown to the gong's Gahz'rilla summon (`0` = idle) — the native run of the 2488 DB
    /// row's 2 s delay.
    gahzrilla_summon_ms: u32,
    /// Countdown to the 2488 second row, which starts Gahz'rilla's waypoint walk (`0` = idle).
    gahzrilla_move_ms: u32,
    /// The summoned Gahz'rilla, once he stands on the map — the second row's buddy.
    gahzrilla: Option<ObjectGuid>,
    /// The second row came due before the summon landed: start his walk as soon as it does.
    gahzrilla_move_owed: bool,
    /// Countdown to the next troll-march pick (`0` = idle). upstream: `m_uiPyramidEventTimer`.
    pyramid_timer_ms: u32,
    /// Effects queued for the map. upstream: the inline `DoUseDoorOrButton` / `MovePoint` calls.
    pending: Vec<MapEffect>,
}

impl MapScript for InstanceZulfarrak {
    fn set_data(&mut self, kind: u32, value: u32) {
        // A gong ring arrives as a `SPECIAL` command (from [`GongOfZulfarrak`]): only an
        // untouched (`NOT_STARTED`) or wiped (`FAIL`) Gahz'rilla slot accepts it — it flips to
        // `IN_PROGRESS` and arms the 2 s summon; any other state consumes the ring silently, so
        // a second mallet ring cannot double-summon. `SPECIAL` itself is never stored. upstream:
        // `ProcessEventId_event_go_zulfarrak_gong` (the `NOT_STARTED || FAIL` gate).
        if kind == TYPE_GAHZRILLA && value == ENCOUNTER_SPECIAL {
            if matches!(
                self.get_data(TYPE_GAHZRILLA),
                ENCOUNTER_NOT_STARTED | ENCOUNTER_FAIL
            ) {
                self.set_data(TYPE_GAHZRILLA, ENCOUNTER_IN_PROGRESS);
                self.gahzrilla_summon_ms = GAHZRILLA_SUMMON_DELAY_MS;
                self.gahzrilla_move_ms = GAHZRILLA_MOVE_DELAY_MS;
                self.gahzrilla = None;
                self.gahzrilla_move_owed = false;
            }
            return;
        }
        if let Some(slot) = self.encounter.get_mut(kind as usize) {
            *slot = value;
        } else {
            return;
        }
        // The two pyramid bosses both dying completes the pyramid event.
        // upstream: the `TYPE_NEKRUM`/`TYPE_SEZZZIZ` cross-checks and the `TYPE_PYRAMID_EVENT` arm.
        match kind {
            TYPE_NEKRUM
                if value == ENCOUNTER_DONE && self.get_data(TYPE_SEZZZIZ) == ENCOUNTER_DONE =>
            {
                self.set_data(TYPE_PYRAMID_EVENT, ENCOUNTER_DONE);
            }
            TYPE_SEZZZIZ
                if value == ENCOUNTER_DONE && self.get_data(TYPE_NEKRUM) == ENCOUNTER_DONE =>
            {
                self.set_data(TYPE_PYRAMID_EVENT, ENCOUNTER_DONE);
            }
            // The pyramid event starting arms the first troll-march wave; completing it stops
            // the march. upstream: the `TYPE_PYRAMID_EVENT` `IN_PROGRESS`/`DONE` timer arms.
            TYPE_PYRAMID_EVENT if value == ENCOUNTER_IN_PROGRESS => {
                self.pyramid_timer_ms = PYRAMID_FIRST_WAVE_MS;
            }
            // Completing it only stops the march: the End Door is Weegli Blastfuse's to blow (his
            // barrel's 11195 `Blow Zul'Farrak Door`), here as in CMaNGOS and vMaNGOS.
            TYPE_PYRAMID_EVENT if value == ENCOUNTER_DONE => {
                self.pyramid_timer_ms = 0;
            }
            _ => {}
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.encounter
            .get(kind as usize)
            .copied()
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // The End Door spawning into an already-cleared instance opens at once (reload).
        if entry == GO_END_DOOR && self.get_data(TYPE_PYRAMID_EVENT) == ENCOUNTER_DONE {
            self.pending.push(MapEffect::UseDoorOrButton(GO_END_DOOR));
        }
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, position: Position) {
        // upstream: `instance_zulfarrak::OnCreatureCreate` — Bly into the entry store (his spawn
        // point doubles as the march anchor here), the five Sandfury troll entries into the
        // pyramid list.
        if entry == NPC_SERGEANT_BLY {
            self.bly = Some((guid, position));
        } else if entry == NPC_GAHZRILLA {
            // The 2488 movement row's buddy (entry 7273, within 150 yd of the gong).
            self.gahzrilla = Some(guid);
            if std::mem::take(&mut self.gahzrilla_move_owed) {
                self.pending.push(gahzrilla_walk_out(guid));
            }
        } else if PYRAMID_TROLL_ENTRIES.contains(&entry) {
            self.pyramid_trolls.push(guid);
        }
    }

    fn on_creature_enter_combat(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: `instance_zulfarrak::OnCreatureEnterCombat` (+ the troll tracking that
        // stands in for upstream's live `GetVictim()` read in `Update`).
        if let Some(kind) = encounter_slot(entry) {
            self.set_data(kind, ENCOUNTER_IN_PROGRESS);
        } else if PYRAMID_TROLL_ENTRIES.contains(&entry) {
            self.trolls_in_combat.insert(guid);
        }
    }

    fn on_creature_evade(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: `instance_zulfarrak::OnCreatureEvade` — a wipe re-arms the gong and the
        // Antu'sul chamber trigger through the `FAIL` slots.
        if let Some(kind) = encounter_slot(entry) {
            self.set_data(kind, ENCOUNTER_FAIL);
        } else if PYRAMID_TROLL_ENTRIES.contains(&entry) {
            self.trolls_in_combat.remove(&guid);
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: `instance_zulfarrak::OnCreatureDeath` (+ the Bly/troll liveness that
        // upstream's `Update` reads live off the map).
        if let Some(kind) = encounter_slot(entry) {
            self.set_data(kind, ENCOUNTER_DONE);
        } else if entry == NPC_SERGEANT_BLY {
            self.bly_dead = true;
        } else if PYRAMID_TROLL_ENTRIES.contains(&entry) {
            self.dead_trolls.insert(guid);
        }
    }

    fn update(&mut self, diff: u32) {
        // The gong's pending Gahz'rilla summon — the ported dbscripts_on_event 2488 row
        // (`TEMP_SUMMON` 7273, 2 s after the ring), run natively because [`GongOfZulfarrak`]
        // always consumes the event. upstream: the DB script the C++ handler lets run.
        if self.gahzrilla_summon_ms != 0 {
            if self.gahzrilla_summon_ms <= diff {
                self.gahzrilla_summon_ms = 0;
                // He is summoned INTO the pool and must then swim out of it: script 2488's second
                // row, below, walks him out one second later. Without it he surfaced and stayed
                // there, which is in-game report 96 ("Gahz'rilla spawns but is stuck in the
                // water"). His `creature_movement_template` path 0 is the five nodes that climb
                // him out, z -2.8 -> 0.2 -> 5.8 -> 9.0.
                // upstream: `dbscripts_on_event` 2488, the `TEMP_SPAWN` row (no despawn).
                self.pending.push(MapEffect::SummonCreatureAt {
                    entry: NPC_GAHZRILLA,
                    position: GAHZRILLA_SUMMON,
                    despawn_ms: 0,
                });
            } else {
                self.gahzrilla_summon_ms -= diff;
            }
        }
        // The 2488 second row: Gahz'rilla starts his waypoint walk out of the pool. A summon that
        // has not landed yet is walked out the moment it does.
        if self.gahzrilla_move_ms != 0 {
            if self.gahzrilla_move_ms <= diff {
                self.gahzrilla_move_ms = 0;
                match self.gahzrilla {
                    Some(guid) => self.pending.push(gahzrilla_walk_out(guid)),
                    None => self.gahzrilla_move_owed = true,
                }
            } else {
                self.gahzrilla_move_ms -= diff;
            }
        }
        // The pyramid gauntlet march: while the event runs, every few seconds a random trapped
        // troll runs to a point within 4 yd of Sergeant Bly, until Bly dies or the event
        // completes. upstream: `instance_zulfarrak::Update`.
        if self.pyramid_timer_ms == 0 {
            return;
        }
        if self.pyramid_timer_ms > diff {
            self.pyramid_timer_ms -= diff;
            return;
        }
        if self.pyramid_trolls.is_empty() {
            self.pyramid_timer_ms = urand(3_000, 10_000);
            return;
        }
        // upstream: `advance(iter, urand(0, size - 1))` + erase — a uniform pick that consumes.
        let index = rand::rng().random_range(0..self.pyramid_trolls.len());
        let troll = self.pyramid_trolls.swap_remove(index);
        // A picked troll already fighting or dead is consumed without marching; the next pick
        // happens on the re-armed clock. upstream: the `GetVictim() || !IsAlive()` early-out.
        if self.dead_trolls.contains(&troll) || self.trolls_in_combat.contains(&troll) {
            self.pyramid_timer_ms = pyramid_rearm_ms();
            return;
        }
        if let Some((_, bly_pos)) = self.bly {
            // The march stops for good once Bly is dead. upstream: the `!pBly->IsAlive()` arm
            // zeroing the timer.
            if self.bly_dead {
                self.pyramid_timer_ms = 0;
                return;
            }
            let (x, y) = random_point_around(bly_pos.x, bly_pos.y, PYRAMID_MARCH_RADIUS);
            // upstream: `SetWalk(false)` + `MotionMaster::MovePoint(0, fX, fY, fZ)`.
            self.pending.push(MapEffect::SetCreatureWalk {
                guid: troll,
                walk: false,
            });
            self.pending.push(MapEffect::CreatureMoveToPoint {
                guid: troll,
                x,
                y,
                z: bly_pos.z,
                point_id: 0,
            });
        }
        self.pyramid_timer_ms = pyramid_rearm_ms();
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

// ── zulfarrak.cpp (the gong, the Unlocking gate, the Antu'sul chamber trigger) ───────────────────

/// `event_go_zulfarrak_gong` (event 2488, the Gong of Zul'Farrak GO 141832): ringing the gong
/// with the Sacred Mallet summons Gahz'rilla — but only while the Gahz'rilla slot is untouched or
/// wiped, so a second ring cannot stack a second boss. The C++ handler conditionally lets the
/// event's DB script (`dbscripts_on_event` 2488, the `TEMP_SUMMON`) run; suppression here is a
/// static property of the handler, so this port always consumes the event and
/// [`InstanceZulfarrak`] runs the summon row natively on the same 2 s clock, gated in `set_data`.
/// upstream: `ProcessEventId_event_go_zulfarrak_gong`.
pub struct GongOfZulfarrak;

impl EventScript for GongOfZulfarrak {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        // upstream: the `pSource->GetTypeId() == TYPEID_PLAYER` gate.
        if !ctx.source().is_player() {
            return;
        }
        // `SPECIAL` is the ring command; the instance's gate decides whether it summons.
        ctx.map_set_data(TYPE_GAHZRILLA, ENCOUNTER_SPECIAL);
    }

    fn suppresses_default(&self) -> bool {
        // The DB summon row is always skipped — the instance performs it (gated). upstream: the
        // conditional `return true` preventing a second DB-scripted Gahz'rilla.
        true
    }
}

/// Spell 10738 "Unlocking"'s `SEND_EVENT` effect slot (effect 2 = 61, misc 2609); slot 0 is the
/// `OPEN_LOCK_ITEM` that must keep landing when the event is refused. upstream: Spell.dbc 10738.
const UNLOCKING_SEND_EVENT_SLOT: usize = 1;

/// Whether the pyramid "Unlocking" event may start (running its 109-row DB chain): only from an
/// untouched slot — `DONE`, `IN_PROGRESS`, even `FAIL` refuse, so the event runs at most once per
/// instance lifetime. upstream: `ProcessEventId_event_spell_unlocking`'s `NOT_STARTED` check.
fn pyramid_event_can_start(state: u32) -> bool {
    state == ENCOUNTER_NOT_STARTED
}

/// Spell 10738 "Unlocking" (the Executioner's Key): its `SEND_EVENT` 2609 starts the pyramid
/// event's DB chain (Bly's crew, the troll waves, Nekrum + Sezz'ziz at +250 s). A second key must
/// not replay it: this veto drops the `SEND_EVENT` effect (the lock still opens) unless the event
/// slot is untouched — the per-cast counterpart of the C++ handler returning `true` to block
/// `Map::ScriptsStart`. upstream: `ProcessEventId_event_spell_unlocking`.
pub struct UnlockingSpell;

impl SpellScript for UnlockingSpell {
    fn check_effect_target(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        eff_index: usize,
    ) -> bool {
        eff_index != UNLOCKING_SEND_EVENT_SLOT
            || pyramid_event_can_start(ctx.map_get_data(TYPE_PYRAMID_EVENT))
    }
}

/// The event 2609 handler: marks the pyramid event started (arming the troll-march clock in
/// [`InstanceZulfarrak`]) and lets the DB chain run — only reached when [`UnlockingSpell`] let
/// the `SEND_EVENT` through. upstream: `ProcessEventId_event_spell_unlocking` setting
/// `TYPE_PYRAMID_EVENT = IN_PROGRESS` and returning `false`.
pub struct UnlockingEvent;

impl EventScript for UnlockingEvent {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        // upstream: the `pSource->GetTypeId() == TYPEID_PLAYER` gate.
        if !ctx.source().is_player() {
            return;
        }
        if pyramid_event_can_start(ctx.map_get_data(TYPE_PYRAMID_EVENT)) {
            ctx.map_set_data(TYPE_PYRAMID_EVENT, ENCOUNTER_IN_PROGRESS);
        }
    }
}

/// Whether Antu'sul still guards his chamber (sics himself on trespassers): only before the
/// first pull or after a wipe. upstream: the `NOT_STARTED || FAIL` check in
/// `AreaTrigger_at_zulfarrak`.
fn antusul_guards_his_chamber(state: u32) -> bool {
    matches!(state, ENCOUNTER_NOT_STARTED | ENCOUNTER_FAIL)
}

/// How far from the crossing player to look for Antu'sul: he spawns ~31 yd from the trigger's
/// centre and the trigger is a 30 yd cylinder, so a boundary crossing is at most ~61 yd out.
/// (The C++ reads his stored guid off the instance instead; the event context here only carries
/// a source-anchored search.)
const ANTUSUL_PULL_SEARCH_YD: f32 = 80.0;

/// `at_zulfarrak` (areatrigger 1447, the approach to Antu'sul's chamber): a living, non-GM
/// player crossing it is attacked by Antu'sul while his slot is untouched or wiped.
/// upstream: `AreaTrigger_at_zulfarrak`.
pub struct AntusulChamberTrigger;

impl AreaTriggerScript for AntusulChamberTrigger {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: the `pPlayer->IsGameMaster() || pPlayer->IsDead()` gate.
        // upstream: every path returns `false`.
        if ctx.is_gamemaster(player) || !ctx.is_alive(player) {
            return false;
        }
        if !antusul_guards_his_chamber(ctx.map_get_data(TYPE_ANTUSUL)) {
            return false;
        }
        // `nearest_creature` only returns a living Antu'sul. upstream: the `IsAlive()` check on
        // the stored creature before `AI()->AttackStart(pPlayer)`.
        if let Some(antusul) = ctx.nearest_creature(NPC_ANTUSUL, ANTUSUL_PULL_SEARCH_YD) {
            ctx.start_attack(antusul, player);
        }
        false
    }
}

// ── boss_zumrah ──────────────────────────────────────────────────────────────────────────────────
// upstream: boss_zumrah.cpp. The renegade Sandfury priest stands neutral (immune to players) until
// one steps within 9 yd in sight, then turns hostile and fights as a shadow-caster — Shadow Bolt,
// Shadow Bolt Volley, Ward of Zumrah, and Healing Wave on a wounded ally. His raise-the-dead trick is
// a verified data-block: GO_SHALLOW_GRAVE (128403) has no spawns in the world DB, so — exactly as
// upstream's `SelectNearbyShallowGrave` returning none — he never summons; the `on_summoned` hook is
// kept so any zombies raised by other means still join him.

const SAY_ZUMRAH_INTRO: i32 = -1_209_000;
const SAY_ZUMRAH_AGGRO: i32 = -1_209_001;
const SAY_ZUMRAH_KILL: i32 = -1_209_002;

const SPELL_SHADOW_BOLT: u32 = 12_739;
const SPELL_SHADOW_BOLT_VOLLEY: u32 = 15_245;
const SPELL_WARD_OF_ZUMRAH: u32 = 11_086;
const SPELL_HEALING_WAVE: u32 = 12_491;

/// The dead he raises from the graves (a data-block, see above). upstream: `NPC_ZULFARRAK_ZOMBIE` /
/// `NPC_ZULFARRAK_DEAD_HERO`.
const NPC_ZULFARRAK_ZOMBIE: u32 = 7_286;
const NPC_ZULFARRAK_DEAD_HERO: u32 = 7_276;

/// The hostile faction he assumes on the turn. upstream: `SetFactionTemporary(FACTION_HOSTILE)`.
const ZUMRAH_HOSTILE_FACTION: u32 = 14;
/// He wakes when a player closes within this range. upstream: `IsWithinDistInMap(pWho, 9.0f)`.
const ZUMRAH_AGGRO_RANGE: f32 = 9.0;

/// upstream: `boss_zumrahAI`.
pub struct ZumrahAi {
    shadow_bolt_ms: u32,
    shadow_bolt_volley_ms: u32,
    ward_ms: u32,
    healing_wave_ms: u32,
    /// Whether he has woken and turned on the party. upstream: `m_bHasTurnedHostile`.
    turned_hostile: bool,
}

impl Default for ZumrahAi {
    fn default() -> Self {
        ZumrahAi {
            shadow_bolt_ms: 1_000,
            shadow_bolt_volley_ms: urand(6_000, 30_000),
            ward_ms: urand(7_000, 20_000),
            healing_wave_ms: urand(10_000, 15_000),
            turned_hostile: false,
        }
    }
}

impl CreatureScript for ZumrahAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // Only the timers rewind: once he has turned on the party he stays hostile through a wipe
        // (his temporary faction carries no restore event), and `m_bHasTurnedHostile` is AI state
        // only the constructor clears — so he does not play the neutral priest again until he
        // respawns. upstream: `boss_zumrahAI::Reset()` (the five timers and `m_attackDistance`).
        *self = ZumrahAi {
            turned_hostile: self.turned_hostile,
            ..ZumrahAi::default()
        };
    }

    fn reacts_to_sight(&self) -> bool {
        !self.turned_hostile
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        if self.turned_hostile || !who.is_player() {
            return;
        }
        let me_pos = ctx.position();
        let Some(who_pos) = ctx.unit_position(who) else {
            return;
        };
        let d2 = (me_pos.0 - who_pos.0).powi(2)
            + (me_pos.1 - who_pos.1).powi(2)
            + (me_pos.2 - who_pos.2).powi(2);
        if d2 > ZUMRAH_AGGRO_RANGE * ZUMRAH_AGGRO_RANGE || !ctx.within_los(who) {
            return;
        }
        // Drop the disguise and fall upon them.
        // upstream: `SetFactionTemporary(FACTION_HOSTILE, TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER)`.
        ctx.set_faction_temporary(ZUMRAH_HOSTILE_FACTION, TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER);
        ctx.script_text(SAY_ZUMRAH_INTRO, None);
        self.turned_hostile = true;
        let me = ctx.me();
        ctx.start_attack(me, who);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_ZUMRAH_AGGRO, None);
        ctx.map_set_data(TYPE_ZUMRAH, ENCOUNTER_IN_PROGRESS);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        ctx.script_text(SAY_ZUMRAH_KILL, None);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_ZUMRAH, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_ZUMRAH, ENCOUNTER_FAIL);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // A raised zombie / dead hero piles onto his current target. upstream: `JustSummoned`.
        if (entry == NPC_ZULFARRAK_ZOMBIE || entry == NPC_ZULFARRAK_DEAD_HERO)
            && let Some(victim) = ctx.victim()
        {
            ctx.start_attack(summon, victim);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Shadow Bolt on a random foe.
        if self.shadow_bolt_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_SHADOW_BOLT)
            {
                self.shadow_bolt_ms = urand(3_500, 5_000);
            }
        } else {
            self.shadow_bolt_ms -= diff;
        }
        // Shadow Bolt Volley (a self-centred nova).
        if self.shadow_bolt_volley_ms <= diff {
            if ctx.cast(me, SPELL_SHADOW_BOLT_VOLLEY) {
                self.shadow_bolt_volley_ms = urand(10_000, 18_000);
            }
        } else {
            self.shadow_bolt_volley_ms -= diff;
        }
        // Ward of Zumrah on himself.
        if self.ward_ms <= diff {
            if ctx.cast(me, SPELL_WARD_OF_ZUMRAH) {
                self.ward_ms = urand(15_000, 32_000);
            }
        } else {
            self.ward_ms -= diff;
        }
        // Healing Wave on the most wounded ally.
        if self.healing_wave_ms <= diff {
            if let Some(target) = ctx.lowest_hp_friendly(40.0)
                && ctx.cast(target, SPELL_HEALING_WAVE)
            {
                self.healing_wave_ms = urand(15_000, 23_000);
            }
        } else {
            self.healing_wave_ms -= diff;
        }
    }
}

#[cfg(test)]
mod zumrah_tests {
    use super::{NPC_ZUMRAH, ZUMRAH_HOSTILE_FACTION, ZumrahAi};
    use world_core::world::TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER;
    use world_core::world::testkit::ScriptHarness;

    /// `UNIT_FLAG_IMMUNE_TO_PLAYER`.
    const IMMUNE_TO_PLAYER: u32 = 0x0000_0100;

    /// A wipe does not put Zum'rah back to the neutral priest: his `Reset` rewinds only his
    /// timers, so he keeps the hostile faction and stays open to players until he respawns.
    /// upstream: `boss_zumrah.cpp` `boss_zumrahAI::Reset()` (:69-78), which touches neither the
    /// faction nor `m_bHasTurnedHostile`.
    #[tokio::test]
    async fn zumrah_stays_hostile_through_a_wipe() {
        let mut map = ScriptHarness::new();
        let zumrah = map.spawn_scripted(NPC_ZUMRAH, Box::<ZumrahAi>::default(), |creature| {
            creature.faction = 35;
            creature.unit_flags = IMMUNE_TO_PLAYER;
        });
        map.attach_script(
            zumrah,
            Box::new(ZumrahAi {
                turned_hostile: true,
                ..ZumrahAi::default()
            }),
        );
        map.ctx(zumrah)
            .set_faction_temporary(ZUMRAH_HOSTILE_FACTION, TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER);

        map.evade(zumrah);

        let creature = map.creature(zumrah).expect("Zum'rah is on the map");
        assert_eq!(creature.faction, ZUMRAH_HOSTILE_FACTION);
        assert_eq!(creature.unit_flags & IMMUNE_TO_PLAYER, 0);
    }
}

#[cfg(test)]
mod tests {
    use shared::ObjectGuid;
    use world_core::entities::Position;
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
        ENCOUNTER_SPECIAL, EventScript, MapEffect, MapScript,
    };

    use super::{
        GAHZRILLA_SUMMON_DELAY_MS, GO_END_DOOR, GongOfZulfarrak, InstanceZulfarrak, NPC_GAHZRILLA,
        NPC_NEKRUM, NPC_SERGEANT_BLY, NPC_SEZZZIZ, NPC_VELRATHA, PYRAMID_FIRST_WAVE_MS,
        PYRAMID_MARCH_RADIUS, PYRAMID_TROLL_ENTRIES, TYPE_GAHZRILLA, TYPE_PYRAMID_EVENT,
        antusul_guards_his_chamber, pyramid_event_can_start,
    };

    /// A test spawn point (only x/y/z matter to the march).
    fn at(x: f32, y: f32, z: f32) -> Position {
        Position {
            map: 209,
            zone: 0,
            x,
            y,
            z,
            orientation: 0.0,
        }
    }

    /// Rings the gong: the `SPECIAL` command [`GongOfZulfarrak`] sends through `map_set_data`.
    fn ring_gong(zf: &mut InstanceZulfarrak) {
        zf.set_data(TYPE_GAHZRILLA, ENCOUNTER_SPECIAL);
    }

    /// Whether `effects` contains the gong's Gahz'rilla summon: script 2488's first row, a plain
    /// summon into the pool (no despawn).
    fn summons_gahzrilla(effects: &[MapEffect]) -> bool {
        effects.iter().any(|effect| {
            matches!(
                effect,
                MapEffect::SummonCreatureAt { entry, despawn_ms: 0, .. }
                    if *entry == NPC_GAHZRILLA
            )
        })
    }

    /// Whether `effects` starts `guid`'s waypoint walk — script 2488's second row.
    fn walks_out(effects: &[MapEffect], guid: ObjectGuid) -> bool {
        effects.contains(&MapEffect::CreatureMovement {
            guid,
            movement_type: world_core::scripts::WAYPOINT_MOTION_TYPE,
            param: 0,
        })
    }

    /// Script 2488 is two rows: the summon at 2000 ms and, at 3000 ms, `SCRIPT_COMMAND_MOVEMENT`
    /// `WAYPOINT_MOTION_TYPE` on the summoned 7273, which climbs him out of the pool (in-game
    /// report 96: without it he stays in the water). He sits in the water for that one second.
    /// upstream: `dbscripts_on_event` 2488 (delay 2000 command 10; delay 3000 command 20)
    #[test]
    fn gahzrilla_starts_walking_out_one_second_after_he_surfaces() {
        let mut zf = InstanceZulfarrak::default();
        let gahzrilla = ObjectGuid::from_raw(0xF130_001C_6900_0001);
        ring_gong(&mut zf);

        zf.update(GAHZRILLA_SUMMON_DELAY_MS);
        let summoned = zf.take_effects();
        assert!(summons_gahzrilla(&summoned), "the first row summons him");
        assert!(
            !summoned
                .iter()
                .any(|effect| matches!(effect, MapEffect::SummonCreatureOnPath { .. })),
            "he is not sent walking on arrival"
        );
        zf.on_creature_create(NPC_GAHZRILLA, gahzrilla, at(0.0, 0.0, 0.0));
        let _ = zf.take_effects();

        zf.update(999);
        assert!(
            !walks_out(&zf.take_effects(), gahzrilla),
            "still a second early"
        );
        zf.update(1);
        assert!(
            walks_out(&zf.take_effects(), gahzrilla),
            "the second row walks him out at 3000 ms"
        );
    }

    /// The second row coming due before the summon is placed still walks him out, on arrival.
    #[test]
    fn a_late_landing_gahzrilla_is_walked_out_on_arrival() {
        let mut zf = InstanceZulfarrak::default();
        let gahzrilla = ObjectGuid::from_raw(0xF130_001C_6900_0002);
        ring_gong(&mut zf);
        zf.update(GAHZRILLA_SUMMON_DELAY_MS);
        zf.update(1_000);
        let _ = zf.take_effects();

        zf.on_creature_create(NPC_GAHZRILLA, gahzrilla, at(0.0, 0.0, 0.0));

        assert!(walks_out(&zf.take_effects(), gahzrilla));
    }

    /// Both pyramid bosses dying completes the pyramid event, and that is all: the End Door is
    /// Weegli Blastfuse's to blow (his barrel, trap 141612 → spell 11195 `Blow Zul'Farrak Door`), in
    /// CMaNGOS and in vMaNGOS alike. The port used to open it on the second death as well, which made
    /// Weegli's part dead. `DUNGEON_AUDIT_midhigh` F-2.
    /// upstream: `instance_zulfarrak::SetData` (`TYPE_PYRAMID_EVENT` `DONE` only stops the march
    /// timer).
    #[test]
    fn both_pyramid_bosses_dying_completes_the_pyramid_but_leaves_the_end_door_to_weegli() {
        // Arrange: a fresh instance.
        let mut zf = InstanceZulfarrak::default();

        // Act: both pyramid bosses die.
        zf.on_creature_death(NPC_NEKRUM, shared::ObjectGuid::EMPTY);
        zf.on_creature_death(NPC_SEZZZIZ, shared::ObjectGuid::EMPTY);

        // Assert: the pyramid event is done and the End Door was not touched.
        assert_eq!(zf.get_data(TYPE_PYRAMID_EVENT), ENCOUNTER_DONE);
        assert!(
            !zf.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_END_DOOR)),
            "the End Door opens to Weegli's barrel, not to the bosses' deaths"
        );
    }

    #[test]
    fn an_unrelated_boss_death_does_not_open_the_door() {
        let mut zf = InstanceZulfarrak::default();
        zf.on_creature_death(NPC_VELRATHA, shared::ObjectGuid::EMPTY);
        assert!(zf.take_effects().is_empty());
    }

    #[test]
    fn the_end_door_opens_on_reload_when_the_pyramid_is_already_done() {
        // Arrange: an instance whose pyramid event is already complete.
        let mut zf = InstanceZulfarrak::default();
        zf.set_data(TYPE_PYRAMID_EVENT, ENCOUNTER_DONE);
        let _ = zf.take_effects();

        // Act: the End Door spawns in.
        zf.on_object_create(GO_END_DOOR, shared::ObjectGuid::EMPTY);

        // Assert: it opens straight away.
        assert!(
            zf.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_END_DOOR))
        );
    }

    #[test]
    fn the_gong_summons_gahzrilla_once_after_the_db_rows_two_second_delay() {
        // Arrange: a fresh instance; the gong rings.
        let mut zf = InstanceZulfarrak::default();
        ring_gong(&mut zf);
        assert_eq!(zf.get_data(TYPE_GAHZRILLA), ENCOUNTER_IN_PROGRESS);

        // Act: one tick short of the delay — nothing yet.
        zf.update(GAHZRILLA_SUMMON_DELAY_MS - 1);
        assert!(!summons_gahzrilla(&zf.take_effects()), "too early");

        // Assert: the delay elapsing produces exactly one summon; a later tick adds none.
        zf.update(1);
        assert!(summons_gahzrilla(&zf.take_effects()));
        zf.update(10_000);
        assert!(
            !summons_gahzrilla(&zf.take_effects()),
            "one row, one summon"
        );
    }

    #[test]
    fn a_second_gong_ring_is_swallowed_while_gahzrilla_is_up() {
        // Arrange: the gong already rang (slot IN_PROGRESS, summon pending).
        let mut zf = InstanceZulfarrak::default();
        ring_gong(&mut zf);
        zf.update(GAHZRILLA_SUMMON_DELAY_MS);
        let _ = zf.take_effects();

        // Act: ringing again while the slot is IN_PROGRESS.
        ring_gong(&mut zf);
        zf.update(GAHZRILLA_SUMMON_DELAY_MS);

        // Assert: no second Gahz'rilla.
        assert!(!summons_gahzrilla(&zf.take_effects()));
        assert_eq!(zf.get_data(TYPE_GAHZRILLA), ENCOUNTER_IN_PROGRESS);
    }

    #[test]
    fn a_wipe_rearms_the_gong_but_a_kill_silences_it_forever() {
        // Arrange: Gahz'rilla was summoned and pulled, then the group wiped (he evades → FAIL).
        let mut zf = InstanceZulfarrak::default();
        ring_gong(&mut zf);
        zf.update(GAHZRILLA_SUMMON_DELAY_MS);
        let _ = zf.take_effects();
        zf.on_creature_enter_combat(NPC_GAHZRILLA, ObjectGuid::from_raw(1));
        zf.on_creature_evade(NPC_GAHZRILLA, ObjectGuid::from_raw(1));
        assert_eq!(zf.get_data(TYPE_GAHZRILLA), ENCOUNTER_FAIL);

        // Act: the FAIL slot accepts a new ring.
        ring_gong(&mut zf);
        zf.update(GAHZRILLA_SUMMON_DELAY_MS);
        assert!(summons_gahzrilla(&zf.take_effects()), "wipe re-arms");

        // Assert: after his death (DONE) the gong stays silent.
        zf.on_creature_death(NPC_GAHZRILLA, ObjectGuid::from_raw(1));
        ring_gong(&mut zf);
        zf.update(GAHZRILLA_SUMMON_DELAY_MS);
        assert!(!summons_gahzrilla(&zf.take_effects()));
        assert_eq!(zf.get_data(TYPE_GAHZRILLA), ENCOUNTER_DONE);
    }

    #[test]
    fn the_pyramid_event_gate_only_opens_from_an_untouched_slot() {
        // Arrange / Act / Assert: NOT_STARTED alone lets SEND_EVENT 2609 (and its DB chain) run.
        assert!(pyramid_event_can_start(ENCOUNTER_NOT_STARTED));
        assert!(!pyramid_event_can_start(ENCOUNTER_IN_PROGRESS));
        assert!(!pyramid_event_can_start(ENCOUNTER_DONE));
        assert!(!pyramid_event_can_start(ENCOUNTER_FAIL));
        // The gong handler always consumes event 2488 (the instance re-runs its one DB row).
        assert!(GongOfZulfarrak.suppresses_default());
    }

    #[test]
    fn the_troll_march_walks_a_trapped_troll_to_bly_on_the_clock() {
        // Arrange: Bly and two trapped trolls stand in the gauntlet; the event starts.
        let mut zf = InstanceZulfarrak::default();
        let bly_pos = at(1_882.9, 1_299.3, 48.4);
        zf.on_creature_create(NPC_SERGEANT_BLY, ObjectGuid::from_raw(10), bly_pos);
        zf.on_creature_create(
            PYRAMID_TROLL_ENTRIES[0],
            ObjectGuid::from_raw(11),
            at(0.0, 0.0, 0.0),
        );
        zf.on_creature_create(
            PYRAMID_TROLL_ENTRIES[1],
            ObjectGuid::from_raw(12),
            at(0.0, 0.0, 0.0),
        );
        zf.set_data(TYPE_PYRAMID_EVENT, ENCOUNTER_IN_PROGRESS);

        // Act: the first wave fires 20 s in.
        zf.update(PYRAMID_FIRST_WAVE_MS - 1);
        assert!(zf.take_effects().is_empty(), "first wave waits 20 s");
        zf.update(1);
        let effects = zf.take_effects();

        // Assert: one troll runs to a point within 4 yd of Bly.
        let marched = effects.iter().find_map(|effect| match *effect {
            MapEffect::CreatureMoveToPoint { guid, x, y, z, .. } => Some((guid, x, y, z)),
            _ => None,
        });
        let (guid, x, y, z) = marched.expect("a troll marches on the clock");
        assert!(guid == ObjectGuid::from_raw(11) || guid == ObjectGuid::from_raw(12));
        let dist = (x - bly_pos.x).hypot(y - bly_pos.y);
        assert!(
            dist <= PYRAMID_MARCH_RADIUS + 0.01,
            "march point {dist} yd out; must be within 4 yd of Bly"
        );
        assert!((z - bly_pos.z).abs() < f32::EPSILON);

        // The other troll follows within the 10 s re-arm ceiling.
        zf.update(10_000);
        let second = zf.take_effects();
        assert!(
            second
                .iter()
                .any(|effect| matches!(effect, MapEffect::CreatureMoveToPoint { .. }))
        );
    }

    #[test]
    fn a_troll_already_fighting_is_consumed_without_marching() {
        // Arrange: one trapped troll, already in combat when its turn comes.
        let mut zf = InstanceZulfarrak::default();
        let troll = ObjectGuid::from_raw(21);
        zf.on_creature_create(
            NPC_SERGEANT_BLY,
            ObjectGuid::from_raw(20),
            at(0.0, 0.0, 0.0),
        );
        zf.on_creature_create(PYRAMID_TROLL_ENTRIES[2], troll, at(5.0, 5.0, 0.0));
        zf.on_creature_enter_combat(PYRAMID_TROLL_ENTRIES[2], troll);
        zf.set_data(TYPE_PYRAMID_EVENT, ENCOUNTER_IN_PROGRESS);

        // Act: its pick comes and goes.
        zf.update(PYRAMID_FIRST_WAVE_MS);

        // Assert: no move — and the troll was consumed, so later ticks stay quiet too.
        assert!(zf.take_effects().is_empty());
        zf.update(10_000);
        assert!(zf.take_effects().is_empty());
    }

    #[test]
    fn a_dead_troll_is_consumed_without_marching() {
        // Arrange: one trapped troll, killed before its turn.
        let mut zf = InstanceZulfarrak::default();
        let troll = ObjectGuid::from_raw(31);
        zf.on_creature_create(
            NPC_SERGEANT_BLY,
            ObjectGuid::from_raw(30),
            at(0.0, 0.0, 0.0),
        );
        zf.on_creature_create(PYRAMID_TROLL_ENTRIES[3], troll, at(5.0, 5.0, 0.0));
        zf.on_creature_death(PYRAMID_TROLL_ENTRIES[3], troll);
        zf.set_data(TYPE_PYRAMID_EVENT, ENCOUNTER_IN_PROGRESS);

        // Act / Assert: its pick produces no move.
        zf.update(PYRAMID_FIRST_WAVE_MS);
        assert!(zf.take_effects().is_empty());
    }

    #[test]
    fn blys_death_stops_the_march_for_good() {
        // Arrange: Bly and two trolls; Bly dies before the first wave.
        let mut zf = InstanceZulfarrak::default();
        zf.on_creature_create(
            NPC_SERGEANT_BLY,
            ObjectGuid::from_raw(40),
            at(0.0, 0.0, 0.0),
        );
        zf.on_creature_create(
            PYRAMID_TROLL_ENTRIES[4],
            ObjectGuid::from_raw(41),
            at(5.0, 5.0, 0.0),
        );
        zf.on_creature_create(
            PYRAMID_TROLL_ENTRIES[0],
            ObjectGuid::from_raw(42),
            at(5.0, 5.0, 0.0),
        );
        zf.set_data(TYPE_PYRAMID_EVENT, ENCOUNTER_IN_PROGRESS);
        zf.on_creature_death(NPC_SERGEANT_BLY, ObjectGuid::from_raw(40));

        // Act: the wave clock elapses (and keeps elapsing).
        zf.update(PYRAMID_FIRST_WAVE_MS);
        zf.update(60_000);

        // Assert: nobody marches once Bly is down. upstream: `m_uiPyramidEventTimer = 0`.
        assert!(zf.take_effects().is_empty());
    }

    #[test]
    fn antusul_only_guards_before_the_pull_or_after_a_wipe() {
        // Arrange / Act / Assert: the areatrigger's slot gate. upstream: `NOT_STARTED || FAIL`.
        assert!(antusul_guards_his_chamber(ENCOUNTER_NOT_STARTED));
        assert!(antusul_guards_his_chamber(ENCOUNTER_FAIL));
        assert!(!antusul_guards_his_chamber(ENCOUNTER_IN_PROGRESS));
        assert!(!antusul_guards_his_chamber(ENCOUNTER_DONE));
    }
}
