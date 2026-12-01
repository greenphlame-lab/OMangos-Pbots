//! Duskwood: Commander Felstrom — the risen Scarlet commander who self-resurrects once near death —
//! and the Stitches march event (Sirra Von'Indi, the Darkshire Town Crier, and Stitches himself).
//!
//! upstream: vmangos `src/scripts/eastern_kingdoms/duskwood/duskwood.cpp`
//! [`npc_commander_felstromAI`], [`npc_sirra_vonindiAI`], [`npc_stitchesAI`]
//! (cmangos inert/missing; the event is blizzlike).

use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, WAYPOINT_MOTION_TYPE};
use world_core::world::{ScriptCtx, TempSpawn};

/// Felstrom Resurrection — the one-shot revive he casts on himself at low health. upstream: spell
/// `3488`.
const SPELL_FELSTROM_RESURRECTION: u32 = 3488;
/// The health fraction at which he resurrects (`health_pct` is 0.0–1.0). upstream:
/// `GetHealthPercent() <= 10.0f`.
const RESURRECT_HEALTH_PCT: f32 = 0.10;

/// Whether the risen commander is hurt enough to spend his one Felstrom Resurrection. upstream:
/// vmangos `src/scripts/eastern_kingdoms/duskwood/duskwood.cpp`
/// `npc_commander_felstromAI::UpdateAI`'s `m_creature->GetHealthPercent() <= 10.0f`.
fn felstrom_resurrects(health_pct: f32) -> bool {
    health_pct <= RESURRECT_HEALTH_PCT
}
/// He only re-checks his suicide trigger after a short delay. upstream: `m_uiSuicide_Timer = 1500`.
const SUICIDE_CHECK_MS: u32 = 1_500;

/// upstream: `npc_commander_felstromAI` — a plain melee creature that, once below 10% health, casts
/// Felstrom Resurrection on himself exactly once.
#[derive(Default)]
pub struct CommanderFelstromAi {
    /// Time left on the periodic low-health re-check. upstream: `m_uiSuicide_Timer`.
    suicide_timer: u32,
    /// Whether the resurrection has already fired. upstream: `b_suicide`.
    resurrected: bool,
}

impl CreatureScript for CommanderFelstromAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.suicide_timer = SUICIDE_CHECK_MS;
        self.resurrected = false;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: bails until a hostile victim is selected.
        if ctx.victim().is_none() {
            return;
        }

        if self.suicide_timer < diff {
            // upstream: the timer never re-arms; once elapsed every tick re-evaluates the threshold.
            if !self.resurrected && felstrom_resurrects(ctx.health_pct()) {
                // upstream: `DoCastSpellIfCan(m_creature, 3488, true)` — triggered, as upstream means
                // it: UPSTREAM_BUGS.md (Script casts hand a `TriggerCastFlags` value to
                // `DoCastSpellIfCan`'s `CastFlags`).
                ctx.cast_triggered_at_self(SPELL_FELSTROM_RESURRECTION);
                self.resurrected = true;
            }
        } else {
            self.suicide_timer -= diff;
        }
    }
}

// ---------------------------------------------------------------------------
// The Stitches march (quest 401, "Wait for Sirra to Finish")
// ---------------------------------------------------------------------------
//
// Handing quest 401 in to Sirra Von'Indi turns the abomination Stitches loose: he is summoned at
// the foot of the road and marches the length of Duskwood toward Darkshire, the Town Crier raising
// the alarm as he comes and sounding the all-clear when he falls. The march path
// (`creature_movement_template`, 91 waypoints) and his Aura of Rot combat cast (`creature_ai_scripts`
// EventAI, spell 3106) are DB-driven; Stitches' AI adds the trigger, the zone-wide narration, and
// the Night Watch ambushes vmangos drives from `npc_stitchesAI::WaypointReached`. The watchman lines
// fire as the patrol crosses the DB path's `point` nodes (10/29/30/31/34/35/39/61/65), reported to
// the script through `on_movement_inform(WAYPOINT_MOTION_TYPE, point)`.

/// `NPC_STITCHES` — the abomination Sirra's turn-in looses on Darkshire.
/// upstream: vmangos `SiraVonIndiData::NPC_STITCHES`.
const NPC_STITCHES: u32 = 412;
/// `NPC_TOWN_CRIER` — the Darkshire crier who raises the zone alarm (a single DB spawn, in
/// Darkshire). upstream: vmangos `StitchesData::NPC_TOWN_CRIER`.
const NPC_TOWN_CRIER: u32 = 468;
/// `NPC_SIRRA` — Sirra Von'Indi, whose quest turn-in starts the march.
const NPC_SIRRA_VONINDI: u32 = 268;
/// Quest "Wait for Sirra to Finish" — turning it in to Sirra summons Stitches.
/// upstream: vmangos `QUEST_WAIT_FOR_SIRRA_TO_FINISH`.
const QUEST_WAIT_FOR_SIRRA_TO_FINISH: u32 = 401;

/// `broadcast_text` line the Town Crier yells to the zone as Stitches enters town — "Rouse and to
/// arms, citizens of Darkshire!". upstream: vmangos `TOWNCRIER_YELL_1` (89), at waypoint 30.
const TOWNCRIER_YELL_MARCH_BEGINS: u32 = 89;
/// `broadcast_text` the Town Crier yells when the Night Watch camp is overrun — "The abomination has
/// overrun the Night Watch camp!". upstream: vmangos `TOWNCRIER_YELL_2` (90), at waypoint 35.
const TOWNCRIER_YELL_CAMP_OVERRUN: u32 = 90;
/// `broadcast_text` the Town Crier yells over a fallen first defender — "It isn't enough! Defenders,
/// gather in the center of town.". upstream: vmangos `TOWNCRIER_YELL_3` (91), on Watcher Selkin's death.
const TOWNCRIER_YELL_GATHER: u32 = 91;
/// `broadcast_text` the Town Crier yells as Stitches reaches the town square — "The abomination has
/// come! Forward!". upstream: vmangos `TOWNCRIER_YELL_4` (92), at waypoint 61.
const TOWNCRIER_YELL_HAS_COME: u32 = 92;
/// `broadcast_text` line the Town Crier yells to the zone when Stitches is slain — "The beast is
/// slain! All's well in Darkshire!". upstream: vmangos `TOWNCRIER_YELL_5` (93).
const TOWNCRIER_YELL_BEAST_SLAIN: u32 = 93;

/// `broadcast_text` Stitches roars to the zone as he marches — "DARKSHIRE...I HUNGER!!". upstream:
/// vmangos `STITCHES_YELL_1` (277), at waypoints 10/29/61.
const STITCHES_YELL_HUNGER: u32 = 277;

// Night Watch defenders the march conjures along the road. upstream: vmangos `StitchesData` entries
// + the `Watchman[]` summon table; they spawn at the road and turn on Stitches.
/// Watcher Hutchins — summoned at the first ambush (waypoint 31). upstream: `NPC_WATCHER_HUTCHINS`.
const NPC_WATCHER_HUTCHINS: u32 = 1001;
/// Watcher Blomberg — summoned at the first ambush (waypoint 31). upstream: `NPC_WATCHER_BLOMBERG`.
const NPC_WATCHER_BLOMBERG: u32 = 1000;
/// Watcher Cutford — a standing spawn who joins the fight at waypoint 34. upstream: `NPC_WATCHER_CUTFORD`.
const NPC_WATCHER_CUTFORD: u32 = 1436;
/// Watcher Selkin — summoned at the camp ambush (waypoint 39); his fall triggers the gather yell.
/// upstream: `NPC_WATCHER_SELKIN`.
const NPC_WATCHER_SELKIN: u32 = 1100;
/// Watcher Gelwin — summoned at the camp ambush (waypoint 39). upstream: `NPC_WATCHER_GELWIN`.
const NPC_WATCHER_GELWIN: u32 = 1099;
/// Watcher Merant — summoned at the camp ambush (waypoint 39). upstream: `NPC_WATCHER_MERANT`.
const NPC_WATCHER_MERANT: u32 = 1098;
/// Watcher Thayer — summoned at the camp ambush (waypoint 39). upstream: `NPC_WATCHER_THAYER`.
const NPC_WATCHER_THAYER: u32 = 1101;
/// Watcher Sarys — summoned at the town-square ambush (waypoint 61). upstream: `NPC_WATCHER_SARYS`.
const NPC_WATCHER_SARYS: u32 = 1203;
/// Watcher Corwin — summoned at the town-square ambush (waypoint 61). upstream: `NPC_WATCHER_CORWIN`.
const NPC_WATCHER_CORWIN: u32 = 1204;

/// How far Stitches looks for the standing Watcher Cutford spawn to pull into the fight at waypoint
/// 34. upstream: vmangos `FindNearestCreature(NPC_WATCHER_CUTFORD, 300.0f)`.
const CUTFORD_SEARCH_RANGE: f32 = 300.0;
/// How long a summoned watchman lingers after the fight before despawning. upstream: vmangos
/// `SummonCreature(..., TEMPSUMMON_DEAD_DESPAWN, 10000, true)` — the 10s out-of-combat linger.
const WATCHMAN_DESPAWN_MS: u32 = 10_000;

// The DB `creature_movement_template` `point` ids Stitches' AI reacts to. vmangos drives its copy off
// a `script_waypoint` path (cases 10/29/30/31/34/35/39/61/65); our vanilla DB carries the same march
// in `creature_movement_template` (entry 412, 91 nodes) under a different numbering, so each event is
// re-keyed to the node whose *coordinates* match the vmangos trigger location — the faithful behaviour
// (same action, same place) on our path. The early gate run (≤30) shares vmangos' numbering exactly
// (DB point 30 == the alarm spot -10709,-98); the camp/town stretch diverges and is matched by coord.
mod waypoint {
    /// Stitches roars to the zone (`STITCHES_YELL_1`) leaving the spawn road. upstream: case 10
    /// (DB point 10, -10324,39).
    pub const STITCHES_ROAR_ROAD: u32 = 10;
    /// Stitches roars again approaching the gate. upstream: case 29 (DB point 29, -10703,-89).
    pub const STITCHES_ROAR_GATE: u32 = 29;
    /// The Town Crier cries the alarm (`TOWNCRIER_YELL_1`) at the gate. upstream: case 30
    /// (DB point 30, -10709,-98 — exact coord match).
    pub const CRIER_ALARM: u32 = 30;
    /// The Hutchins + Blomberg ambush as Stitches reaches the north Night Watch camp. upstream:
    /// case 31, re-keyed to the camp-approach node (DB point 49, -10900,-365; spawns at -10912,-394).
    pub const AMBUSH_GATE: u32 = 49;
    /// Watcher Cutford joins the fight just past the camp. upstream: case 34, re-keyed
    /// (DB point 51, -10906,-432; Cutford stands at -10904,-425).
    pub const CUTFORD_JOINS: u32 = 51;
    /// The Town Crier cries the camp is overrun (`TOWNCRIER_YELL_2`). upstream: case 35, re-keyed
    /// (DB point 52, -10908,-462).
    pub const CRIER_CAMP: u32 = 52;
    /// The Selkin/Gelwin/Merant/Thayer south-camp ambush. upstream: case 39, re-keyed
    /// (DB point 85, -10616,-1183; spawns at -10618,-1185).
    pub const AMBUSH_CAMP: u32 = 85;
    /// Stitches roars + the Sarys/Corwin square ambush + the Town Crier's "Forward!". upstream:
    /// case 61, re-keyed to the town-square node (DB point 87, -10576,-1179; spawns at -10574,-1179).
    pub const AMBUSH_SQUARE: u32 = 87;
    /// The end of the march: Stitches halts and wanders the square. upstream: case 65 (`Stop()` +
    /// `MoveRandom()`), re-keyed to our path's final node (DB point 91, -10554,-1168).
    pub const MARCH_END: u32 = 91;
}

/// How far Stitches roams once his march ends (he wanders the town square, Aura of Rot still
/// pulsing). upstream: vmangos `Stop()` + `MotionMaster::MoveRandom()` (a small idle wander).
const MARCH_END_WANDER_RADIUS: f32 = 5.0;

/// Where each ambush watchman spawns `(x, y, z, o)`. upstream: vmangos `Watchman[]` (the first ambush
/// pair and the two later groups; the `o` is the shared road-facing orientation).
const HUTCHINS_SPAWN: (f32, f32, f32, f32) = (-10_912.09, -394.11, 41.11, 5.93);
const BLOMBERG_SPAWN: (f32, f32, f32, f32) = (-10_909.53, -397.48, 41.14, 5.93);
const SELKIN_SPAWN: (f32, f32, f32, f32) = (-10_618.22, -1_185.36, 28.58, 5.93);
const GELWIN_SPAWN: (f32, f32, f32, f32) = (-10_618.9, -1_182.15, 28.57, 5.93);
const MERANT_SPAWN: (f32, f32, f32, f32) = (-10_616.64, -1_181.67, 28.49, 5.93);
const THAYER_SPAWN: (f32, f32, f32, f32) = (-10_615.99, -1_184.56, 28.46, 5.93);
const SARYS_SPAWN: (f32, f32, f32, f32) = (-10_574.31, -1_179.06, 28.03, 3.05);
const CORWIN_SPAWN: (f32, f32, f32, f32) = (-10_575.13, -1_170.07, 28.25, 3.61);

/// Where Stitches spawns to begin his march (the start of his `creature_movement_template` path).
/// upstream: vmangos `npc_sirra_vonindiAI::SummonStitches` `SummonCreature(... -10277.63, 54.27,
/// 42.2, 4.22 ...)`.
const STITCHES_SPAWN: (f32, f32, f32, f32) = (-10_277.63, 54.27, 42.2, 4.22);

/// How long Sirra refuses to loose another Stitches after one dies — the event's cooldown.
/// upstream: vmangos `npc_sirra_vonindiAI::StitchesDied` `m_uiTimer = 10 * MINUTE * IN_MILLISECONDS`.
const RESUMMON_COOLDOWN_MS: u32 = 10 * 60 * 1_000;
/// How far Sirra looks for a still-living Stitches before declining to summon a second.
/// upstream: implicit in vmangos `GetMap()->GetCreature(m_stitchesGuid)` (the stored summon).
const STITCHES_PRESENCE_RANGE: f32 = 1_000.0;
/// How far Stitches looks for the Town Crier / Sirra to notify on death. upstream: vmangos stores
/// their guids at launch (`FindNearestCreature(NPC_TOWN_CRIER, 400.0f)`); we re-find them by entry.
const NOTIFY_RANGE: f32 = 1_000.0;

/// AI-event Stitches raises on Sirra when he dies, telling her to start the resummon cooldown.
/// upstream: vmangos `npc_stitchesAI::JustDied` → `npc_sirra_vonindiAI::StitchesDied`.
const NOTIFY_STITCHES_SLAIN: u32 = 1;

/// Sirra Von'Indi — turning *Wait for Sirra to Finish* in to her looses Stitches on Darkshire,
/// once per ten-minute cooldown and never while one still walks. upstream:
/// vmangos [`npc_sirra_vonindiAI`] (`QuestRewarded_npc_sirra_vonindi` → `SummonStitches`).
#[derive(Default)]
pub struct SirraVonIndiAi {
    /// Cooldown remaining before another Stitches may be loosed, counted down each tick.
    /// `0` means ready. upstream: `m_uiTimer` once `StitchesDied` has armed it.
    cooldown_ms: u32,
}

impl SirraVonIndiAi {
    /// Whether the ten-minute cooldown still bars a fresh summon. upstream: the `m_uiTimer` guard in
    /// `SummonStitches`.
    fn on_cooldown(&self) -> bool {
        self.cooldown_ms > 0
    }
}

impl CreatureScript for SirraVonIndiAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // A fresh spawn is ready to loose Stitches immediately. upstream: `ResetCreature` sets the
        // 3s arm window; we treat the spawn itself as ready (the turn-in is the real gate).
        self.cooldown_ms = 0;
    }

    fn update(&mut self, _ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.cooldown_ms = self.cooldown_ms.saturating_sub(diff);
    }

    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        if quest != QUEST_WAIT_FOR_SIRRA_TO_FINISH {
            return;
        }
        // upstream: `SummonStitches` refuses while a Stitches still lives or the cooldown is up.
        if self.on_cooldown()
            || ctx
                .nearest_creature(NPC_STITCHES, STITCHES_PRESENCE_RANGE)
                .is_some()
        {
            return;
        }
        // Loose Stitches at the head of his march; his DB path + Aura of Rot drive the rest, and
        // his AI raises the Town Crier's lines as he crosses the path nodes. `0` despawn keeps him
        // until killed (vmangos `TEMPSUMMON_DEAD_DESPAWN`). upstream:
        // `SummonCreature(NPC_STITCHES, ..., TEMPSUMMON_DEAD_DESPAWN, 0, true)` (the alarm is not
        // raised at launch — `LaunchStitches` only calls `Start()`; `TOWNCRIER_YELL_1` fires at
        // waypoint 30).
        ctx.summon_at(NPC_STITCHES, STITCHES_SPAWN, TempSpawn::dead(), None, None);
    }

    fn on_notify(&mut self, _ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // Stitches fell — start the ten-minute cooldown. upstream: `StitchesDied`.
        if event == NOTIFY_STITCHES_SLAIN {
            self.cooldown_ms = RESUMMON_COOLDOWN_MS;
        }
    }
}

/// The Darkshire Town Crier — yells the zone-wide narration of the march, driven by AI-events from
/// Stitches as he crosses the path nodes (and the all-clear on his death). The notify event *is* the
/// `broadcast_text` id to cry, since every crier line is a single `MonsterYellToZone`. upstream: the
/// `pTownCrier->MonsterYellToZone(...)` calls scattered through vmangos `npc_stitchesAI`.
pub struct DarkshireTownCrierAi;

impl CreatureScript for DarkshireTownCrierAi {
    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // upstream: `pTownCrier->MonsterYellToZone(TOWNCRIER_YELL_*)`.
        ctx.yell_to_zone(event);
    }
}

/// Stitches — the loosed abomination. His 91-waypoint march and Aura of Rot are DB-driven; this AI
/// kicks off the template path on spawn, drives the mid-march narration and Night Watch ambushes as
/// the patrol crosses the path nodes (`on_movement_inform`), cries the gather alarm when Watcher
/// Selkin falls, and on death tells the Town Crier to cry the all-clear and Sirra to begin her
/// cooldown. upstream: vmangos [`npc_stitchesAI`] (`WaypointReached` / `KilledUnit` / `JustDied`).
#[derive(Default)]
pub struct StitchesAi {
    /// Whether the template march has been kicked off yet. upstream: `npc_escortAI::Start` (here a
    /// server-side patrol over `creature_movement_template`).
    marching: bool,
}

/// What the march does at a given DB path node — the pure decision behind
/// [`StitchesAi::on_movement_inform`], split out so the waypoint→action mapping is testable without a
/// live world. upstream: the `switch (uiPoint)` in `npc_stitchesAI::WaypointReached`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WaypointReaction {
    /// Stitches roars to the zone (`STITCHES_YELL_1`). upstream: cases 10/29.
    Roar,
    /// The crier raises the gate alarm (`TOWNCRIER_YELL_1`). upstream: case 30.
    CrierAlarm,
    /// The Hutchins + Blomberg gate ambush. upstream: case 31.
    GateAmbush,
    /// Watcher Cutford joins the fight. upstream: case 34.
    CutfordJoins,
    /// The crier cries the camp overrun (`TOWNCRIER_YELL_2`). upstream: case 35.
    CrierCamp,
    /// The Selkin/Gelwin/Merant/Thayer camp ambush. upstream: case 39.
    CampAmbush,
    /// Stitches roars, the Sarys/Corwin square ambush, the crier's "Forward!". upstream: case 61.
    SquareStand,
    /// The march ends — halt and wander the square. upstream: case 65.
    MarchEnd,
}

/// Classifies a reached path node into the march's reaction, or `None` for the silent legs between.
const fn reaction_at(point_id: u32) -> Option<WaypointReaction> {
    match point_id {
        waypoint::STITCHES_ROAR_ROAD | waypoint::STITCHES_ROAR_GATE => Some(WaypointReaction::Roar),
        waypoint::CRIER_ALARM => Some(WaypointReaction::CrierAlarm),
        waypoint::AMBUSH_GATE => Some(WaypointReaction::GateAmbush),
        waypoint::CUTFORD_JOINS => Some(WaypointReaction::CutfordJoins),
        waypoint::CRIER_CAMP => Some(WaypointReaction::CrierCamp),
        waypoint::AMBUSH_CAMP => Some(WaypointReaction::CampAmbush),
        waypoint::AMBUSH_SQUARE => Some(WaypointReaction::SquareStand),
        waypoint::MARCH_END => Some(WaypointReaction::MarchEnd),
        _ => None,
    }
}

impl StitchesAi {
    /// Has the Darkshire Town Crier cry one of his march lines. vmangos holds the crier's guid from
    /// launch (`FindNearestCreature(NPC_TOWN_CRIER, 400.0f)`); we re-find him by entry. upstream:
    /// `pTownCrier->MonsterYellToZone(text)`.
    fn cry(ctx: &mut ScriptCtx<'_>, text_id: u32) {
        if let Some(crier) = ctx.nearest_creature(NPC_TOWN_CRIER, NOTIFY_RANGE) {
            ctx.notify(crier, text_id);
        }
    }

    /// Summons one Night Watch defender at `spawn`, set on Stitches. They despawn 10s out of combat.
    /// upstream: `npc_stitchesAI::SummonWatchman` (`TEMPSUMMON_DEAD_DESPAWN, 10000`) — the summoned
    /// watch turns on the abomination (`AttackStart(m_creature)` / their own aggro).
    fn summon_watchman(ctx: &mut ScriptCtx<'_>, entry: u32, spawn: (f32, f32, f32, f32)) {
        let me = ctx.me();
        ctx.summon_at(
            entry,
            spawn,
            TempSpawn::timed_ooc(WATCHMAN_DESPAWN_MS),
            Some(me),
            None,
        );
    }
}

impl CreatureScript for StitchesAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.marching = false;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        if !self.marching {
            // First tick after spawn: start the DB template march. upstream: the first
            // `UpdateEscortAI` tick calling `Start()`.
            self.marching = true;
            ctx.walk_movement_template();
        }
    }

    /// Reacts at the DB path's `point` nodes as the march crosses them — Stitches' roars, the Town
    /// Crier's narration, and the Night Watch ambushes. upstream: `npc_stitchesAI::WaypointReached`.
    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        if move_type != WAYPOINT_MOTION_TYPE {
            return;
        }
        let Some(reaction) = reaction_at(point_id) else {
            return;
        };
        match reaction {
            // upstream: cases 10/29 → `MonsterYellToZone(STITCHES_YELL_1)`.
            WaypointReaction::Roar => ctx.yell_to_zone(STITCHES_YELL_HUNGER),
            // upstream: case 30 → `MonsterYellToZone(TOWNCRIER_YELL_1)`.
            WaypointReaction::CrierAlarm => Self::cry(ctx, TOWNCRIER_YELL_MARCH_BEGINS),
            // upstream: case 31 → `SummonWatchman(0)` + `SummonWatchman(1)`.
            WaypointReaction::GateAmbush => {
                Self::summon_watchman(ctx, NPC_WATCHER_HUTCHINS, HUTCHINS_SPAWN);
                Self::summon_watchman(ctx, NPC_WATCHER_BLOMBERG, BLOMBERG_SPAWN);
            }
            // upstream: case 34 → the nearby Cutford `AttackStart(m_creature)`.
            WaypointReaction::CutfordJoins => {
                if let Some(cutford) =
                    ctx.nearest_creature(NPC_WATCHER_CUTFORD, CUTFORD_SEARCH_RANGE)
                {
                    let me = ctx.me();
                    ctx.start_attack(cutford, me);
                }
            }
            // upstream: case 35 → `MonsterYellToZone(TOWNCRIER_YELL_2)`.
            WaypointReaction::CrierCamp => Self::cry(ctx, TOWNCRIER_YELL_CAMP_OVERRUN),
            // upstream: case 39 → `SummonWatchman(3..6)`.
            WaypointReaction::CampAmbush => {
                Self::summon_watchman(ctx, NPC_WATCHER_SELKIN, SELKIN_SPAWN);
                Self::summon_watchman(ctx, NPC_WATCHER_GELWIN, GELWIN_SPAWN);
                Self::summon_watchman(ctx, NPC_WATCHER_MERANT, MERANT_SPAWN);
                Self::summon_watchman(ctx, NPC_WATCHER_THAYER, THAYER_SPAWN);
            }
            // The town-square stand: Stitches roars, the last defenders ambush, the crier calls the
            // charge. upstream: case 61 → `MonsterYellToZone(STITCHES_YELL_1)` + `SummonWatchman(7)`
            // + `SummonWatchman(8)` + `MonsterYellToZone(TOWNCRIER_YELL_4)`.
            WaypointReaction::SquareStand => {
                ctx.yell_to_zone(STITCHES_YELL_HUNGER);
                Self::summon_watchman(ctx, NPC_WATCHER_SARYS, SARYS_SPAWN);
                Self::summon_watchman(ctx, NPC_WATCHER_CORWIN, CORWIN_SPAWN);
                Self::cry(ctx, TOWNCRIER_YELL_HAS_COME);
            }
            // March's end: he halts and wanders the square (his Aura of Rot keeps killing anyone in
            // reach). `wander_around` cancels the patrol in flight. upstream: case 65 → `Stop()` +
            // `MoveRandom()`.
            WaypointReaction::MarchEnd => {
                let (x, y, z, _) = ctx.position();
                ctx.wander_around(x, y, z, MARCH_END_WANDER_RADIUS);
            }
        }
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        // Watcher Selkin's fall is the cue for the crier's "gather in the center" cry. upstream:
        // `KilledUnit` → if entry == NPC_WATCHER_SELKIN, `MonsterYellToZone(TOWNCRIER_YELL_3)`.
        if victim.entry() == NPC_WATCHER_SELKIN {
            Self::cry(ctx, TOWNCRIER_YELL_GATHER);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: `JustDied` yells the all-clear (via the Town Crier) and tells Sirra to start
        // her cooldown. vmangos holds both guids from launch; we re-find them by entry.
        Self::cry(ctx, TOWNCRIER_YELL_BEAST_SLAIN);
        if let Some(sirra) = ctx.nearest_creature(NPC_SIRRA_VONINDI, NOTIFY_RANGE) {
            ctx.notify(sirra, NOTIFY_STITCHES_SLAIN);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        RESUMMON_COOLDOWN_MS, SirraVonIndiAi, StitchesAi, TOWNCRIER_YELL_BEAST_SLAIN,
        TOWNCRIER_YELL_MARCH_BEGINS, WaypointReaction, felstrom_resurrects, reaction_at, waypoint,
    };

    /// Commander Felstrom (771) is a fixed level-32 pool — `creature_template.minlevelhealth`
    /// checked by number in `vanilla`.
    const FELSTROM_HEALTH: u32 = 1163;

    /// The self-resurrection is a near-death panic button, not an opening move: he only spends it
    /// once the players have him at a tenth of his pool.
    ///
    /// upstream: vmangos `src/scripts/eastern_kingdoms/duskwood/duskwood.cpp`
    /// `npc_commander_felstromAI::UpdateAI`
    #[test]
    fn felstrom_only_resurrects_at_a_tenth_of_his_pool() {
        #[expect(
            clippy::cast_precision_loss,
            reason = "mirrors `ScriptCtx::health_pct`'s health / max_health"
        )]
        fn pct(health: u32) -> f32 {
            health as f32 / FELSTROM_HEALTH as f32
        }

        assert!(
            !felstrom_resurrects(pct(FELSTROM_HEALTH)),
            "an untouched commander must not resurrect on his first tick"
        );
        assert!(!felstrom_resurrects(pct(FELSTROM_HEALTH / 2)));
        // A tenth of 1163 is 116.3: on 117 he fights on, on 116 he casts.
        assert!(!felstrom_resurrects(pct(117)));
        assert!(felstrom_resurrects(pct(116)));
    }

    #[test]
    fn sirra_is_ready_to_loose_stitches_on_a_fresh_spawn() {
        // Arrange / Act
        let sirra = SirraVonIndiAi::default();
        // Assert: nothing bars the first turn-in.
        assert!(!sirra.on_cooldown());
    }

    #[test]
    fn stitches_death_arms_the_ten_minute_cooldown() {
        // Arrange: mirror the `on_notify(NOTIFY_STITCHES_SLAIN)` arm (the trait method needs a live
        // ctx). upstream: `StitchesDied`.
        let sirra = SirraVonIndiAi {
            cooldown_ms: RESUMMON_COOLDOWN_MS,
        };
        // Act / Assert: she now refuses another summon.
        assert!(sirra.on_cooldown());
    }

    #[test]
    fn the_cooldown_lapses_after_ten_minutes_of_ticks() {
        // Arrange: a Sirra freshly off a Stitches death.
        let mut sirra = SirraVonIndiAi {
            cooldown_ms: RESUMMON_COOLDOWN_MS,
        };
        // Act: drain the whole window one tick.
        sirra.cooldown_ms = sirra.cooldown_ms.saturating_sub(RESUMMON_COOLDOWN_MS);
        // Assert: she is ready again.
        assert!(!sirra.on_cooldown());
    }

    #[test]
    fn stitches_has_not_marched_until_his_first_tick() {
        // Arrange / Act
        let stitches = StitchesAi::default();
        // Assert: the DB template walk kicks off on the first update, not at construction.
        assert!(!stitches.marching);
    }

    #[test]
    fn the_alarm_and_all_clear_use_distinct_crier_lines() {
        // Arrange / Act / Assert: the two zone yells must not collide.
        assert_ne!(TOWNCRIER_YELL_MARCH_BEGINS, TOWNCRIER_YELL_BEAST_SLAIN);
    }

    #[test]
    fn the_gate_alarm_fires_at_its_path_node() {
        // Arrange / Act / Assert: reaching the gate node raises the crier's alarm.
        assert_eq!(
            reaction_at(waypoint::CRIER_ALARM),
            Some(WaypointReaction::CrierAlarm)
        );
    }

    #[test]
    fn both_roar_nodes_make_stitches_yell() {
        // Arrange / Act / Assert: the two roar nodes share the one reaction.
        assert_eq!(
            reaction_at(waypoint::STITCHES_ROAR_ROAD),
            Some(WaypointReaction::Roar)
        );
        assert_eq!(
            reaction_at(waypoint::STITCHES_ROAR_GATE),
            Some(WaypointReaction::Roar)
        );
    }

    #[test]
    fn the_square_node_triggers_the_final_stand() {
        // Arrange / Act / Assert: the town-square node is the last ambush, not the march end.
        assert_eq!(
            reaction_at(waypoint::AMBUSH_SQUARE),
            Some(WaypointReaction::SquareStand)
        );
    }

    #[test]
    fn a_silent_leg_triggers_no_reaction() {
        // Arrange: a node with no scripted action (point 1, the spawn road).
        // Act / Assert: the march walks it silently.
        assert_eq!(reaction_at(1), None);
    }
}
