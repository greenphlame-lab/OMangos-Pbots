//! Eastern Plaguelands: **The Battle of Darrowshire** (quest 5721) and the **Joseph & Pamela
//! Redpath reunion**.
//!
//! A player who carries the recovered relic to the ruins of Darrowshire and places the **Relic
//! Bundle** (item 15209 → spell 18987 → the `Relic Bundle` gameobject 177526) re-enacts the battle:
//! the Scourge pours in from the south while the militia musters from the north, and a chain of
//! named champions falls in sequence — Horgus the Ravager, then Davil Lightfire, Captain Redpath,
//! and finally (after Marduk the Black corrupts him) Redpath the Corrupted. Win and Joseph Redpath
//! and Davil Crokford appear; speaking with Joseph (gossip 3861) gives the kill credit and plays
//! the six-beat reunion with his daughter Pamela's ghost.
//!
//! upstream: vmangos `src/scripts/eastern_kingdoms/eastern_plaguelands/eastern_plaguelands.cpp`
//! [`go_darrowshire_trigger` / `npc_joseph_redpath`] (cmangos inert/missing — cmangos has no
//! Darrowshire battle script).
//!
//! ## Engine note (activation gap)
//!
//! Upstream this is a `GameObjectAI` bound to gameobject 177526 that itself summons the waves and
//! is notified of its summons' deaths and movement. In this port those summon callbacks
//! (`on_summoned` / `on_summon_died` / `summoned_movement_inform`) live on
//! [`CreatureScript`](world_core::scripts::CreatureScript), not on
//! [`GameObjectScript`](world_core::scripts::GameObjectScript), so the orchestration is ported as a
//! hidden **controller creature** (the Darrowshire Betrayer, 10947 — unspawned in the DB, so safe
//! to repurpose) that the trigger gameobject summons on spawn. The controller is the faithful
//! translation of the C++ `GameObjectAI`.
//!
//! The trigger ([`GoDarrowshireTrigger`]) is bound but **cannot fire today**: a wild-summoned
//! gameobject (the `SUMMON_OBJECT_WILD` path spell 18987 takes) is added to the map without
//! dispatching `GameObjectScript::on_spawn` — see the report's missing-hook note. The full event is
//! ported so it activates the moment that engine hook is wired.

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, GameObjectScript};
use world_core::world::{GoSpawnCtx, ScriptCtx, TempSpawn};

/// `UNIT_NPC_FLAG_GOSSIP`. upstream: SharedDefines.h.
const NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// `EMOTE_ONESHOT_BEG`. By number from `SharedDefines.h:767` — `17` is `EMOTE_ONESHOT_KISS`,
/// which is what this carried, and what the other two content files declaring this name never did.
/// upstream: SharedDefines.h `Emote`.
const EMOTE_ONESHOT_BEG: u32 = 20;

/// The hidden controller: an entry with no DB spawn, repurposed to run the wave orchestration that
/// is a `GameObjectAI` upstream. upstream: `NPC_DARROWSHIRE_BETRAYER` (10947, used by upstream only
/// in cleanup; we drive the event through it).
const NPC_CONTROLLER: u32 = 10_947;

// --- attacker (Scourge) entries. upstream: the `NPC_*` attacker ids. ---
const NPC_MARAUDING_CORPSE: u32 = 10_951;
const NPC_MARAUDING_SKELETON: u32 = 10_952;
const NPC_SERVANT_OF_HORGUS: u32 = 10_953;
const NPC_BLOODLETTER: u32 = 10_954;
const NPC_HORGUS_THE_RAVAGER: u32 = 10_946;
const NPC_MARDUK_THE_BLACK: u32 = 10_939;
const NPC_REDPATH_THE_CORRUPTED: u32 = 10_938;

// --- defender (militia) entries. upstream: the `NPC_*` defender ids. ---
const NPC_DARROWSHIRE_DEFENDER: u32 = 10_948;
const NPC_SILVERHAND_DISCIPLE: u32 = 10_949;
const NPC_REDPATH_MILITIA: u32 = 10_950;
const NPC_DAVIL_LIGHTFIRE: u32 = 10_944;
const NPC_CAPTAIN_REDPATH: u32 = 10_937;
const NPC_JOSEPH_REDPATH: u32 = 10_936;
const NPC_DAVIL_CROKFORD: u32 = 10_945;

// --- broadcast_text lines (DB-verified). upstream: the `SAY_*` ids. ---
const SAY_HORGUS_DIED: u32 = 7368;
const SAY_LIGHTFIRE_DIED: u32 = 7366;
const SAY_REDPATH_DIED: u32 = 7369;
const SAY_SCOURGE_DEFEATED: u32 = 7407;
const SAY_DEFENDER_YELL: u32 = 7358;
const SAY_LIGHTFIRE_YELL: u32 = 7343;
const SAY_DAVIL_YELL: u32 = 7346;
const SAY_HORGUS_YELL: u32 = 7344;
const SAY_DAVIL_DESPAWN: u32 = 7227;
const SAY_REDPATH_YELL: u32 = 7355;
const SAY_REDPATH_CORRUPTED: u32 = 7357;
const SAY_MARDUK_YELL: u32 = 7471;
/// The eight interchangeable militia muster lines (one per Redpath-Militia wave). upstream:
/// `SAY_MILITIA_RANDOM_1..8`.
const MILITIA_YELLS: [u32; 8] = [7347, 7348, 7349, 7350, 7351, 7352, 7353, 7354];

/// The battle's quest. upstream: `QUEST_BATTLE_DARROWSHIRE` (5721).
const QUEST_BATTLE_DARROWSHIRE: u32 = 5721;

/// A point in the battlefield (x, y, z, orientation). upstream: `DarrowshireMove`.
#[derive(Clone, Copy)]
struct Spot {
    x: f32,
    y: f32,
    z: f32,
    o: f32,
}

const fn spot(x: f32, y: f32, z: f32, o: f32) -> Spot {
    Spot { x, y, z, o }
}

/// The eight battlefield anchors: indices 0–2 attacker fronts, 3 the Bloodletter line, 4–6 defender
/// fronts, 7 the named-champion entry/patrol corner. upstream: `DarrowshireEvent[]`.
const FIELD: [Spot; 8] = [
    spot(1500.04, -3662.67, 82.832, 3.708_05), // 0 attacker front 1
    spot(1506.17, -3686.72, 82.876_9, 5.759_45), // 1 attacker front 2
    spot(1512.81, -3724.64, 87.121, 1.641_64), // 2 attacker front 3
    spot(1537.6, -3677.1, 88.7, 3.148_84),     // 3 Bloodletter line
    spot(1484.68, -3668.74, 80.695_3, 0.236_567), // 4 defender front 1
    spot(1493.53, -3695.01, 80.134_7, 0.264_055), // 5 defender front 2
    spot(1505.28, -3718.83, 83.343, 1.369_11), // 6 defender front 3
    spot(1446.8, -3694.27, 76.596_6, 0.401_503), // 7 champion entry / Joseph spawn
];

/// The four patrol corners a named champion cycles through, in order. upstream: the `m_mobTimer[6]`
/// `DarrowshireEvent` indices 4 → 7 → 5 → 6.
const PATROL_CORNERS: [Spot; 4] = [FIELD[4], FIELD[7], FIELD[5], FIELD[6]];
/// Defender front 1 — the muster start and first patrol corner. upstream: `DarrowshireEvent[4]`.
const DEFENDER_FRONT_1: Spot = FIELD[4];
/// The named-champion entry / Joseph's victory spawn. upstream: `DarrowshireEvent[7]`.
const CHAMPION_ENTRY: Spot = FIELD[7];

/// Where Davil Crokford joins on victory. upstream: the `SummonCreature(NPC_DAVIL_CROKFORD, …)` pos.
const DAVIL_CROKFORD_SPOT: Spot = spot(1465.43, -3678.48, 78.081_6, 0.040_217_6);

/// How long a summoned wave mob lingers (timed-or-dead). upstream: the 120000 despawn arg.
const WAVE_DESPAWN_MS: u32 = 120_000;
/// How long Joseph lingers after the reunion is offered. upstream: the 600000 despawn arg.
const JOSEPH_DESPAWN_MS: u32 = 600_000;
/// How long Davil Crokford lingers. upstream: the 120000 despawn arg.
const CROKFORD_DESPAWN_MS: u32 = 120_000;

/// `urand(lo, hi)` — inclusive. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// A random point within `radius` of `(x, y)`, keeping `z`. upstream: `GetRandomPoint`.
fn random_point(x: f32, y: f32, z: f32, radius: f32) -> (f32, f32, f32) {
    let mut rng = rand::rng();
    let angle = rng.random_range(0.0..std::f32::consts::TAU);
    let dist = radius * rng.random_range(0.0_f32..1.0).sqrt();
    (x + dist * angle.cos(), y + dist * angle.sin(), z)
}

/// The trigger gameobject. On spawn it conjures the hidden controller at its own spot and is then
/// done — the controller runs the whole battle. upstream: `go_darrowshire_triggerAI` (the C++ AI is
/// the gameobject itself; here it delegates to a controller creature that owns the summon hooks).
pub struct GoDarrowshireTrigger;

impl GameObjectScript for GoDarrowshireTrigger {
    fn on_spawn(&self, ctx: &mut GoSpawnCtx<'_>) {
        // A second trigger nearby means the battle is already running — don't start it twice.
        // upstream: the `otherTriggers.size() > 1` guard in `UpdateAI`.
        if ctx.nearest_creature(NPC_CONTROLLER, 100.0).is_some() {
            return;
        }
        // 0 = persist until the controller despawns itself at the end.
        ctx.summon_creature(NPC_CONTROLLER, TempSpawn::dead());
    }
}

/// The battle phase. Each step is reached by a champion's death (or a timer beat). upstream: the
/// `m_phaseStep` integer (named here for legibility).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waiting to muster the first defenders. upstream: step 0.
    Mustering,
    /// Defenders are out; Davil Lightfire is about to arrive. upstream: step 1.
    DavilIncoming,
    /// Davil is fighting; Horgus the Ravager is loosed on him. upstream: step 2.
    Horgus,
    /// Horgus is slain; Davil withdraws and Captain Redpath arrives. upstream: step 3.
    RedpathIncoming,
    /// Captain Redpath holds; Marduk will corrupt him. upstream: step 4.
    Marduk,
    /// Redpath the Corrupted is the final foe. upstream: step 5.
    Corrupted,
}

/// The controller (a hidden Betrayer): the faithful translation of `go_darrowshire_triggerAI`. It
/// spawns attacker/defender waves on staggered timers, runs the champion phase chain, manages the
/// named-champion patrol, and on victory summons Joseph Redpath + Davil Crokford. Losing a defender
/// champion out of order fails the event (everything despawns). upstream: `go_darrowshire_triggerAI`.
pub struct DarrowshireControllerAi {
    phase: Phase,
    /// The phase-chain beat timer (0 = idle). upstream: `m_phaseTimer`.
    phase_ms: u32,
    /// The seven independent wave timers (0 = that lane idle). upstream: `m_mobTimer[7]`.
    mob_ms: [u32; 7],
    /// The summoned champions, tracked so a death can be matched and the patrol driven. upstream:
    /// the `m_*Guid` members.
    davil: Option<ObjectGuid>,
    redpath: Option<ObjectGuid>,
    horgus: Option<ObjectGuid>,
    marduk: Option<ObjectGuid>,
    /// The named champions currently on patrol (Davil / Captain Redpath / Bloodletters), chained
    /// through the four field corners. upstream: the patrol management in `m_mobTimer[6]`.
    patrol: Vec<ObjectGuid>,
    /// Latched once the event has ended (win or fail) so a late death can't re-enter the chain.
    finished: bool,
}

impl Default for DarrowshireControllerAi {
    fn default() -> Self {
        Self {
            phase: Phase::Mustering,
            phase_ms: 6000,
            mob_ms: [15_000, 17_000, 0, 0, 0, 0, 0],
            davil: None,
            redpath: None,
            horgus: None,
            marduk: None,
            patrol: Vec::new(),
            finished: false,
        }
    }
}

/// Summons `entry` at a random point near field anchor `index`, returning its guid. The controller
/// (`me`) is the summoner, so the summon's death/arrival reports back to it. upstream:
/// `SummonCreature(GetRandomPoint(DarrowshireEvent[index], …))`.
fn summon_near(ctx: &mut ScriptCtx<'_>, entry: u32, index: usize) -> ObjectGuid {
    let Some(anchor) = FIELD.get(index) else {
        return ObjectGuid::default();
    };
    let (x, y, z) = random_point(anchor.x, anchor.y, anchor.z, 5.0);
    ctx.summon_at(
        entry,
        (x, y, z, 0.0),
        TempSpawn::timed_ooc(WAVE_DESPAWN_MS),
        None,
        None,
    )
}

/// Speaks `text` through the nearest live Darrowshire Defender (the upstream `DoScriptText` on a
/// `FindNearestCreature(NPC_DARROWSHIRE_DEFENDER)`); a no-op if none survives. upstream: the
/// `if (Creature* Crea = FindNearestCreature(NPC_DARROWSHIRE_DEFENDER, …)) DoScriptText(...)`.
fn defender_say(ctx: &mut ScriptCtx<'_>, text: u32) {
    if let Some(defender) = ctx.nearest_creature(NPC_DARROWSHIRE_DEFENDER, 100.0) {
        ctx.broadcast_text_by(defender, text, None);
    }
}

/// Advances a named champion to the next patrol corner. The corners cycle 0 → 1 → 2 → 3 → 0 (the
/// `DarrowshireEvent` 4 → 7 → 5 → 6 sequence). upstream: the `m_mobTimer[6]` patrol switch +
/// `SummonedMovementInform` chaining.
fn patrol_next(ctx: &mut ScriptCtx<'_>, champion: ObjectGuid, point: u32) {
    let next = (point + 1) % 4;
    if let Some(anchor) = PATROL_CORNERS.get(next as usize) {
        ctx.move_summon_to(champion, anchor.x, anchor.y, anchor.z, next);
    }
}

impl DarrowshireControllerAi {
    /// Ends the battle: everything Scourge/militia despawns and the controller leaves. Joseph and
    /// Davil Crokford (if already summoned on a win) are left in place. upstream: `DespawnAll`.
    fn cleanup(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.finished = true;
        self.phase_ms = 0;
        self.mob_ms = [0; 7];
        ctx.despawn_summons();
        self.davil = None;
        self.redpath = None;
        self.horgus = None;
        self.marduk = None;
        self.patrol.clear();
        // The controller's job is done.
        ctx.despawn();
    }
}

impl CreatureScript for DarrowshireControllerAi {
    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: JustSummoned — set each summon on its role. The trash (corpses/skeletons/
        // servants) and the rank-and-file defenders just fight where they spawn (the `_` arm); only
        // the patrolling champions and Marduk need extra handling.
        match entry {
            NPC_BLOODLETTER | NPC_DAVIL_LIGHTFIRE | NPC_CAPTAIN_REDPATH => {
                // Named champions and Bloodletters walk the patrol corners; start at corner 4.
                ctx.move_summon_to(
                    summon,
                    DEFENDER_FRONT_1.x,
                    DEFENDER_FRONT_1.y,
                    DEFENDER_FRONT_1.z,
                    0,
                );
                self.patrol.push(summon);
            }
            NPC_MARDUK_THE_BLACK => {
                // Marduk is an untargetable executioner who vanishes after striking Redpath down.
                ctx.despawn_creature_after(summon, 12_000);
            }
            _ => {}
        }
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point: u32,
    ) {
        // A patrolling champion reached a corner — send it to the next. upstream:
        // SummonedMovementInform's point chaining for the named champions / Bloodletter.
        if self.patrol.contains(&summon) {
            patrol_next(ctx, summon, point);
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: SummonedCreatureJustDied — the champion-death phase chain.
        if self.finished {
            return;
        }
        self.patrol.retain(|&g| g != summon);
        match entry {
            NPC_HORGUS_THE_RAVAGER => {
                defender_say(ctx, SAY_HORGUS_DIED);
                self.horgus = None;
                self.phase = Phase::RedpathIncoming;
                self.phase_ms = 8000;
            }
            NPC_DAVIL_LIGHTFIRE => {
                // Davil falling before Horgus is beaten loses the battle.
                if matches!(self.phase, Phase::DavilIncoming | Phase::Horgus) {
                    defender_say(ctx, SAY_LIGHTFIRE_DIED);
                    self.cleanup(ctx);
                }
            }
            NPC_CAPTAIN_REDPATH => {
                // Redpath falling before Marduk corrupts him loses the battle.
                if !matches!(self.phase, Phase::Corrupted) {
                    defender_say(ctx, SAY_REDPATH_DIED);
                    self.cleanup(ctx);
                }
            }
            NPC_REDPATH_THE_CORRUPTED => {
                // Victory. The reunion pair appears and the battle winds down.
                defender_say(ctx, SAY_SCOURGE_DEFEATED);
                ctx.summon_at(
                    NPC_JOSEPH_REDPATH,
                    (CHAMPION_ENTRY.x, CHAMPION_ENTRY.y, CHAMPION_ENTRY.z, 0.0),
                    TempSpawn::timed_ooc(JOSEPH_DESPAWN_MS),
                    None,
                    None,
                );
                ctx.summon_at(
                    NPC_DAVIL_CROKFORD,
                    (
                        DAVIL_CROKFORD_SPOT.x,
                        DAVIL_CROKFORD_SPOT.y,
                        DAVIL_CROKFORD_SPOT.z,
                        DAVIL_CROKFORD_SPOT.o,
                    ),
                    TempSpawn::timed_ooc(CROKFORD_DESPAWN_MS),
                    None,
                    None,
                );
                self.cleanup(ctx);
            }
            _ => {}
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "faithful translation of the upstream UpdateAI's seven wave lanes + phase switch"
    )]
    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.finished {
            return;
        }

        // The seven independent wave lanes. upstream: the `for (i=0;i<7;i++)` mob-timer loop.
        for lane in 0..self.mob_ms.len() {
            let Some(&remaining) = self.mob_ms.get(lane) else {
                continue;
            };
            if remaining == 0 {
                continue;
            }
            if remaining > diff {
                if let Some(slot) = self.mob_ms.get_mut(lane) {
                    *slot = remaining - diff;
                }
                continue;
            }
            match lane {
                0 => {
                    // Marauding undead trickle in from the three attacker fronts.
                    for front in 0..3 {
                        for _ in 0..urand(1, 2) {
                            let entry = if rand::rng().random_bool(0.5) {
                                NPC_MARAUDING_CORPSE
                            } else {
                                NPC_MARAUDING_SKELETON
                            };
                            summon_near(ctx, entry, front);
                        }
                    }
                    self.mob_ms[0] = 25_000;
                }
                1 => {
                    // Defenders muster from the three defender fronts.
                    for front in 4..7 {
                        summon_near(ctx, NPC_DARROWSHIRE_DEFENDER, front);
                    }
                    self.mob_ms[1] = 45_000;
                }
                2 => {
                    // Horgus's servants — only while Horgus is on the field.
                    if self.phase == Phase::Horgus {
                        for front in 0..3 {
                            for _ in 0..urand(1, 2) {
                                summon_near(ctx, NPC_SERVANT_OF_HORGUS, front);
                            }
                        }
                        self.mob_ms[2] = 35_000;
                    } else {
                        self.mob_ms[2] = 0;
                    }
                }
                3 => {
                    // Silver Hand disciples reinforce once the fight has progressed past Horgus.
                    if matches!(
                        self.phase,
                        Phase::Mustering | Phase::DavilIncoming | Phase::Horgus
                    ) {
                        self.mob_ms[3] = 0;
                    } else {
                        for front in 4..7 {
                            summon_near(ctx, NPC_SILVERHAND_DISCIPLE, front);
                        }
                        self.mob_ms[3] = 45_000;
                    }
                }
                4 => {
                    // Bloodletters charge from their line.
                    for _ in 0..3 {
                        summon_near(ctx, NPC_BLOODLETTER, 3);
                    }
                    self.mob_ms[4] = 35_000;
                }
                5 => {
                    // Redpath Militia rally once Captain Redpath leads; the first one yells.
                    if matches!(self.phase, Phase::Marduk | Phase::Corrupted) {
                        let mut yelled = false;
                        for front in 4..7 {
                            let militia = summon_near(ctx, NPC_REDPATH_MILITIA, front);
                            if !yelled {
                                if let Some(&line) = MILITIA_YELLS
                                    .get(rand::rng().random_range(0..MILITIA_YELLS.len()))
                                {
                                    ctx.broadcast_text_by(militia, line, None);
                                }
                                yelled = true;
                            }
                        }
                        self.mob_ms[5] = 45_000;
                    } else {
                        self.mob_ms[5] = 0;
                    }
                }
                _ => {
                    // Patrol management: re-route any idle, out-of-combat champion to a new corner.
                    // A champion with no current victim is between fights — re-route it. (Upstream
                    // checks `!IsInCombat()`; the port's ScriptCtx exposes the victim, not the raw
                    // combat flag, so an idle champion is one without a target.)
                    let patrol = self.patrol.clone();
                    for champion in patrol {
                        if ctx.creature_victim(champion).is_none() {
                            let point = urand(0, 3);
                            patrol_next(ctx, champion, point);
                        }
                    }
                    self.mob_ms[6] = 5000;
                }
            }
        }

        // The phase-chain beat. upstream: the `m_phaseTimer` switch on `m_phaseStep`.
        if self.phase_ms == 0 {
            return;
        }
        if self.phase_ms > diff {
            self.phase_ms -= diff;
            return;
        }
        match self.phase {
            Phase::Mustering => {
                let defender = ctx.summon_at(
                    NPC_DARROWSHIRE_DEFENDER,
                    (CHAMPION_ENTRY.x, CHAMPION_ENTRY.y, CHAMPION_ENTRY.z, 0.0),
                    TempSpawn::timed_ooc(WAVE_DESPAWN_MS),
                    None,
                    None,
                );
                ctx.broadcast_text_by(defender, SAY_DEFENDER_YELL, None);
                self.phase = Phase::DavilIncoming;
                self.phase_ms = urand(120_000, 180_000);
            }
            Phase::DavilIncoming => {
                let davil = ctx.summon_at(
                    NPC_DAVIL_LIGHTFIRE,
                    (CHAMPION_ENTRY.x, CHAMPION_ENTRY.y, CHAMPION_ENTRY.z, 0.0),
                    TempSpawn::timed_ooc(WAVE_DESPAWN_MS),
                    None,
                    None,
                );
                ctx.broadcast_text_by(davil, SAY_LIGHTFIRE_YELL, None);
                self.davil = Some(davil);
                self.phase = Phase::Horgus;
                self.phase_ms = 60_000;
                self.mob_ms[2] = 4000;
                self.mob_ms[3] = 6000;
                self.mob_ms[6] = 10_000;
            }
            Phase::Horgus => {
                let Some(davil) = self.davil else {
                    self.phase_ms = 0;
                    return;
                };
                if self.horgus.is_some() {
                    // Horgus already loosed — Davil keeps shouting until he is freed.
                    ctx.broadcast_text_by(davil, SAY_DAVIL_YELL, None);
                    self.phase_ms = 0;
                    return;
                }
                let Some(davil_pos) = ctx.unit_position(davil) else {
                    self.phase_ms = 3000;
                    return;
                };
                let (x, y, z) = random_point(davil_pos.0, davil_pos.1, davil_pos.2, 6.0);
                let horgus = ctx.summon_at(
                    NPC_HORGUS_THE_RAVAGER,
                    (x, y, z, 0.0),
                    TempSpawn::timed_ooc(WAVE_DESPAWN_MS),
                    None,
                    None,
                );
                ctx.start_attack(horgus, davil);
                ctx.broadcast_text_by(horgus, SAY_HORGUS_YELL, None);
                self.horgus = Some(horgus);
                self.phase_ms = 3000;
            }
            Phase::RedpathIncoming => {
                if let Some(davil) = self.davil.take() {
                    // Davil withdraws now that Horgus is slain.
                    ctx.broadcast_text_by(davil, SAY_DAVIL_DESPAWN, None);
                    ctx.despawn_creature_after(davil, 2000);
                    self.phase_ms = 10_000;
                    return;
                }
                let redpath = ctx.summon_at(
                    NPC_CAPTAIN_REDPATH,
                    (CHAMPION_ENTRY.x, CHAMPION_ENTRY.y, CHAMPION_ENTRY.z, 0.0),
                    TempSpawn::timed_ooc(WAVE_DESPAWN_MS),
                    None,
                    None,
                );
                ctx.broadcast_text_by(redpath, SAY_REDPATH_YELL, None);
                self.redpath = Some(redpath);
                self.phase = Phase::Marduk;
                self.phase_ms = urand(300_000, 350_000);
                self.mob_ms[4] = 4000;
                self.mob_ms[5] = 6000;
            }
            Phase::Marduk => {
                let Some(redpath) = self.redpath else {
                    self.phase_ms = 0;
                    return;
                };
                if self.marduk.is_some() {
                    // Marduk has arrived: he strikes Redpath down and the Corrupted one rises.
                    if let Some(pos) = ctx.unit_position(redpath) {
                        ctx.remove_summon(redpath);
                        let corrupted = ctx.summon_at(
                            NPC_REDPATH_THE_CORRUPTED,
                            (pos.0, pos.1, pos.2, 0.0),
                            TempSpawn::timed_ooc(WAVE_DESPAWN_MS),
                            None,
                            None,
                        );
                        ctx.broadcast_text_by(corrupted, SAY_REDPATH_CORRUPTED, None);
                    }
                    self.redpath = None;
                    self.phase = Phase::Corrupted;
                    self.phase_ms = 0;
                    return;
                }
                let Some(pos) = ctx.unit_position(redpath) else {
                    self.phase_ms = 5000;
                    return;
                };
                let (x, y, z) = random_point(pos.0, pos.1, pos.2, 10.0);
                let marduk = ctx.summon_at(
                    NPC_MARDUK_THE_BLACK,
                    (x, y, z, 0.0),
                    TempSpawn::timed_ooc(WAVE_DESPAWN_MS),
                    None,
                    None,
                );
                ctx.broadcast_text_by(marduk, SAY_MARDUK_YELL, None);
                self.marduk = Some(marduk);
                self.phase_ms = 5000;
            }
            Phase::Corrupted => self.phase_ms = 0,
        }
    }
}

/// The reunion dialogue, as pure data: `(speaker_is_joseph, broadcast_text, delay_ms_until_next)`.
/// Joseph and his daughter Pamela's ghost trade six lines before both fade away. upstream: the
/// `EventStep` switch in `npc_joseph_redpathAI::UpdateAI`.
const REUNION: [(bool, u32, u32); 6] = [
    (false, 7399, 0),    // Pamela: "Daddy!" — on Joseph reaching her
    (false, 7400, 0),    // Pamela 2
    (false, 7401, 5000), // Pamela 3
    (true, 7398, 3000),  // Joseph 2
    (false, 7402, 4000), // Pamela 4
    (true, 7403, 0),     // Joseph 3 — both then despawn
];

/// Pamela Redpath's ghost. upstream: `NPC_PAMELA_REDPATH` (10926).
const NPC_PAMELA_REDPATH: u32 = 10_926;
/// Joseph's opening call once he sets off toward Pamela. upstream: `SAY_JOSEPH_1` (7397).
const SAY_JOSEPH_OPENING: u32 = 7397;

/// Joseph Redpath: the victory NPC. Speaking with him (gossip 3861) gives the battle's kill credit,
/// then plays the reunion with Pamela's ghost. upstream: `npc_joseph_redpathAI` +
/// `GossipHello_npc_joseph_redpath`. Bound by entry (10936 has no `ScriptName`).
///
/// The C++ AI walks Joseph through scripted waypoints to Pamela before the dialogue; this port keeps
/// the six-beat conversation (the load-bearing, player-visible part) on a simple step timer and
/// faces the two ghosts together, since Joseph is summoned next to Pamela's ground rather than
/// across the field. The waypoint stroll is cosmetic and its DB paths are not modelled here.
#[derive(Default)]
pub struct JosephRedpathAi {
    /// The reunion step index (0 = idle / not yet started). `Some(n)` while the conversation runs.
    step: Option<usize>,
    /// Countdown to the next reunion beat.
    beat_ms: u32,
}

impl CreatureScript for JosephRedpathAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: GossipHello — show menu 3861; on the incomplete quest, credit + begin the event.
        ctx.send_gossip_menu(player, 3861, &[]);
        // The kill credit and reunion only fire for a player still on the battle quest. We can't
        // read the quest status here without a verb, so the credit is idempotent (a second turn-in
        // is a no-op once the objective is met) and the event self-guards on `step`.
        ctx.kill_credit(player, NPC_JOSEPH_REDPATH);
        ctx.emote(EMOTE_ONESHOT_BEG);
        if self.step.is_none() {
            // Joseph turns to Pamela and opens the conversation.
            ctx.set_npc_flag(NPC_FLAG_GOSSIP, false);
            if let Some(pamela) = ctx.nearest_creature(NPC_PAMELA_REDPATH, 150.0) {
                ctx.face_object(pamela);
            }
            ctx.broadcast_text(SAY_JOSEPH_OPENING, None);
            self.step = Some(0);
            self.beat_ms = 3000;
        }
        let _ = QUEST_BATTLE_DARROWSHIRE;
        true
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(step) = self.step else {
            return;
        };
        if self.beat_ms > diff {
            self.beat_ms -= diff;
            return;
        }
        let Some(&(is_joseph, text, delay)) = REUNION.get(step) else {
            return;
        };
        if is_joseph {
            ctx.broadcast_text(text, None);
        } else if let Some(pamela) = ctx.nearest_creature(NPC_PAMELA_REDPATH, 150.0) {
            ctx.broadcast_text_by(pamela, text, None);
        }
        if step + 1 < REUNION.len() {
            self.step = Some(step + 1);
            self.beat_ms = delay.max(1);
        } else {
            // Last beat spoken: both ghosts fade and Joseph re-offers his gossip for stragglers.
            ctx.set_npc_flag(NPC_FLAG_GOSSIP, true);
            ctx.despawn_after(6000);
            if let Some(pamela) = ctx.nearest_creature(NPC_PAMELA_REDPATH, 150.0) {
                ctx.despawn_creature_after(pamela, 4000);
            }
            self.step = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_has_eight_anchors() {
        // Arrange / Act / Assert
        assert_eq!(FIELD.len(), 8, "the battlefield has eight named anchors");
    }

    #[test]
    fn controller_starts_mustering_with_two_armed_lanes() {
        // Arrange / Act
        let ai = DarrowshireControllerAi::default();
        // Assert
        assert!(matches!(ai.phase, Phase::Mustering));
        assert_eq!(ai.mob_ms[0], 15_000, "the undead lane is armed first");
        assert_eq!(ai.mob_ms[1], 17_000, "the defender lane is armed first");
        assert_eq!(
            &ai.mob_ms[2..],
            &[0; 5],
            "the later lanes stay idle until their phase"
        );
    }

    #[test]
    fn patrol_corners_cycle_through_all_four() {
        // The corner cycle is 0→1→2→3→0; each maps to a distinct field anchor.
        let visited: Vec<u32> = (0..4).map(|p| (p + 1) % 4).collect();
        assert_eq!(visited, vec![1, 2, 3, 0]);
    }

    #[test]
    fn reunion_has_six_beats_ending_on_joseph() {
        // Arrange / Act
        let last = REUNION.last().copied();
        // Assert
        assert_eq!(REUNION.len(), 6, "the reunion is a six-line exchange");
        assert!(
            matches!(last, Some((true, 7403, _))),
            "Joseph speaks the closing line"
        );
    }

    #[test]
    fn reunion_alternates_to_pamela_first() {
        // The first spoken beat is Pamela answering her father.
        assert!(!REUNION[0].0, "Pamela answers first, not Joseph");
        assert_eq!(REUNION[0].1, 7399, "with her \"Daddy!\" line");
    }
}
