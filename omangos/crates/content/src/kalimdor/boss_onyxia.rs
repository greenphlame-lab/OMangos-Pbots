//! Onyxia — the three-phase flight boss of Onyxia's Lair (map 249).
//!
//! - **Phase 1 (ground, > 65% HP):** melee with Flame Breath, Cleave, Tail Sweep, Wing Buffet and
//!   Knock Away.
//! - **Phase 2 (air, 65–40% HP):** Onyxia lifts off (rooted + pacified by Dragon Hover / Pacify
//!   Self, the same auras upstream uses, so the engine stops her chasing and swinging), flies the
//!   eight cardinal points raining Fireballs and directional Deep Breaths, and summons waves of
//!   Onyxian Whelps.
//! - **Phase 3 (ground, < 40% HP):** she lands and resumes the ground rotation plus Bellowing Roar.
//!
//! The instance side (warder respawn, whelp spawners) lives in [`super::onyxias_lair`]; this AI
//! drives it through `SetData(TYPE_ONYXIA, …)`.
//!
//! Simplification vs upstream: the Deep Breath's per-point player teleport/damage is the breath
//! spell's own effect (engine-side, driven by `spell_target_position`); the AI casts the breath and
//! flies the path. The move that upstream defers to `SpellHit` is issued directly here.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/onyxias_lair/` [`boss_onyxiaAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{ScriptCtx, TempSpawn};

use super::onyxias_lair::TYPE_ONYXIA;
use crate::base::combat_ai::{KillReaction, OnKillReactions};

// Encounter-slot values shared with the instance script. upstream: `onyxias_lair.h`.
const ENCOUNTER_IN_PROGRESS: u32 = 1;
const ENCOUNTER_FAIL: u32 = 2;
const ENCOUNTER_DONE: u32 = 3;
/// Onyxia has lifted off. upstream: `DATA_LIFTOFF`.
const DATA_LIFTOFF: u32 = 4;

// Texts. upstream: the `SAY_*`/`EMOTE_*` enum.
const SAY_AGGRO: i32 = -1_249_000;
const SAY_KILL: i32 = -1_249_001;
/// `AddOnKillText(SAY_KILL)`. Upstream's `DoBroadcastText` refuses this negative `script_texts`
/// entry, so she never says it; here it is spoken as the script text it is — see
/// `UPSTREAM_BUGS.md` (Onyxia never taunts a slain raider).
const ONYXIA_ON_KILL: [KillReaction; 1] = [KillReaction::ScriptText(SAY_KILL)];
const SAY_PHASE_2_TRANS: i32 = -1_249_002;
const SAY_PHASE_3_TRANS: i32 = -1_249_003;
const EMOTE_BREATH: i32 = -1_249_004;
const SAY_KITE: i32 = -1_249_005;

// Ground spells.
const SPELL_WINGBUFFET: u32 = 18_500;
const SPELL_FLAMEBREATH: u32 = 18_435;
const SPELL_CLEAVE: u32 = 19_983;
const SPELL_TAILSWEEP: u32 = 15_847;
const SPELL_KNOCK_AWAY: u32 = 19_633;
const SPELL_FIREBALL: u32 = 18_392;
const SPELL_BELLOWINGROAR: u32 = 18_431;
const SPELL_HEATED_GROUND: u32 = 22_191;
const SPELL_BREATH_ENTRANCE: u32 = 21_131;

/// A Fireball victim sheds all threat once the bolt is away. upstream:
/// `OnSpellCooldownAdded(SPELL_FIREBALL)` → `modifyThreatPercent(m_fireballVictim, -100)`.
const FIREBALL_THREAT_PCT: i32 = -100;

/// The invisible room-centre marker the anti-kite check measures against. upstream:
/// `NPC_ONYXIA_TRIGGER` (`onyxias_lair.h`).
const NPC_ONYXIA_TRIGGER: u32 = 12_758;
/// Beyond this 2D distance from the trigger Onyxia counts as lured out of her lair. upstream:
/// the `IsWithinDistInMap(onyxiaTrigger, 90.0f, false)` gate.
const IN_LAIR_RANGE: f32 = 90.0;
/// A scan wide enough to find the trigger from anywhere in the lair (the whole map fits well
/// inside it) — the stand-in for upstream's instance-storage trigger lookup.
const TRIGGER_SEARCH_RANGE: f32 = 200.0;

/// Whether a planar squared distance from the room-centre trigger still counts as "in the lair".
///
/// Upstream's range predicate is `distsq < maxdist * maxdist` — **strictly** less, so a dragon
/// sitting exactly on the leash is already lured out.
///
/// `combined_reach` is `GetCombatReach(self) + GetCombatReach(trigger)`: upstream never compares the
/// bare 90 but `maxdist = dist2compare + sizefactor`. For Onyxia (10184, model 8570 →
/// `creature_model_info.combat_reach` 23.4) against the Onyxia Trigger (12758, model 11686 → `1.0`)
/// the real leash is ≈ 114.4 yd. The reaches are read live off the units, never hard-coded — the
/// numbers live in `creature_model_info`.
///
/// upstream: classic/src/game/Entities/Object.cpp [`WorldObject::_IsWithinDist`]
fn within_lair(dist_sq: f32, combined_reach: f32) -> bool {
    let max = IN_LAIR_RANGE + combined_reach;
    dist_sq < max * max
}

// Flight auras (same as upstream): Dragon Hover roots, Pacify Self pacifies — together the engine
// stops Onyxia chasing/swinging while airborne.
const SPELL_DRAGON_HOVER: u32 = 18_430;
const SPELL_PACIFY_SELF: u32 = 19_951;

// Whelps.
const NPC_ONYXIA_WHELP: u32 = 11_262;
/// A whelp despawns 3 s after it leaves combat (or once dead). upstream: `SummonWhelps`
/// (`TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, 3 * IN_MILLISECONDS`).
const WHELP_DESPAWN_MS: u32 = 3_000;

// Emotes. upstream: `EMOTE_ONESHOT_LIFTOFF` / `EMOTE_ONESHOT_LAND`.
const EMOTE_ONESHOT_LIFTOFF: u32 = 254;
const EMOTE_ONESHOT_LAND: u32 = 293;
/// `UNIT_STAND_STATE_SLEEP` / `_STAND`. upstream: Unit.h.
const STAND_STATE_SLEEP: u8 = 3;
const STAND_STATE_STAND: u8 = 0;

/// The eight cardinal flight points (north-first, clockwise), each with the directional breath spell
/// cast from it. upstream: `aMoveData`.
const MOVE_POINTS: [(u32, f32, f32, f32); 8] = [
    (17_086, 24.163_32, -216.080_8, -58.980_09),  // north
    (18_617, 10.219_1, -247.912, -60.896),        // north-east
    (18_576, -15.005_05, -244.484_1, -60.400_87), // east
    (18_564, -63.515_6, -240.096, -60.477),       // south-east
    (18_351, -66.358_9, -215.928, -64.239_04),    // south
    (18_596, -58.250_9, -189.020, -60.790),       // south-west
    (18_609, -16.701_34, -181.450_1, -61.985_13), // west
    (18_584, 12.266_87, -181.108_4, -60.239_14),  // north-west
];
/// The south-entrance liftoff spot. upstream: the `ONYXIA_PHASE_2_TRANSITION` `MovePoint` (south x/y,
/// floor z, facing).
const LIFTOFF_POINT: (f32, f32, f32, f32) = (-66.358_9, -215.928, -84.255_23, 6.248_279);
/// Where Onyxia lands for phase 3. upstream: `landPoints[0]`.
const LAND_POINT: (f32, f32, f32) = (-1.060_547, -229.929_3, -86.140_94);
/// The two whelp-cave mouths. upstream: `afSpawnLocations`.
const WHELP_SPAWNS: [(f32, f32, f32); 2] =
    [(-30.127, -254.463, -89.440), (-30.817, -177.106, -89.258)];

// Flight movement point ids (the eight cardinal points use ids 0..7).
const POINT_ID_LIFTOFF: u32 = 9;
const POINT_ID_INIT_NORTH: u32 = 10;
const POINT_ID_LAND: u32 = 11;

/// Phase the air-phase transition timer is steering toward. upstream: the `PHASE_*` enum (only the
/// transitional states need tracking here; the steady states are implicit in the ability gates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Phase 1, on the ground above 65%. upstream: `PHASE_START`.
    Ground,
    /// Moving to the liftoff spot, then lifting off. upstream: `PHASE_TO_LIFTOFF`.
    ToLiftoff,
    /// Lifted off and flying to the north point; the first whelp pack is already coming. No
    /// Fireball and no flight hop until she arrives. upstream: `PHASE_BREATH_PRE`.
    BreathPre,
    /// Airborne (flying the cardinal points). upstream: `PHASE_BREATH`.
    Breath,
    /// Landing, then resuming the ground rotation with extras. upstream: `PHASE_BREATH_POST`.
    Landing,
    /// Phase 3, back on the ground below 40%: the ground rotation plus Bellowing Roar, and never
    /// another liftoff. upstream: `PHASE_END`.
    End,
}

fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// upstream: `boss_onyxiaAI`.
pub struct BossOnyxiaAi {
    phase: Phase,
    /// Index into [`MOVE_POINTS`] for the next flight hop. upstream: `m_uiMovePoint`.
    move_point: usize,
    // Ground ability timers (ms).
    flame_breath_ms: u32,
    cleave_ms: u32,
    tail_sweep_ms: u32,
    wing_buffet_ms: u32,
    knock_away_ms: u32,
    /// `None` until phase 3 enables it. upstream: `AddCombatAction(ONYXIA_BELLOWING_ROAR, true)`
    /// (added disabled), re-armed to fire at once by the `PHASE_END` transition.
    bellowing_roar_ms: Option<u32>,
    check_in_lair_ms: u32,
    // Air ability timers (ms).
    fireball_ms: u32,
    movement_ms: u32,
    summon_whelps_ms: u32,
    /// Delay before the next air-phase step (liftoff → fly north, land → ground). upstream: the
    /// `ResetTimer(ONYXIA_PHASE_TRANSITIONS, …)` schedule. `0` = idle.
    phase_transition_ms: u32,
    // Whelp-wave bookkeeping. upstream: `m_uiSummonCount` / `m_uiWhelpsPerWave`.
    summon_count: u32,
    whelps_per_wave: u32,
    summoned_first_wave: bool,
    /// Whether the "you cannot hide" kite warning has been said this lure. upstream:
    /// `m_bHasYelledLured`.
    yelled_lured: bool,
    /// The slay reaction's 10 s cooldown (her `Reset` chains to `CombatAI::Reset`, which clears
    /// it). upstream: `AddOnKillText(SAY_KILL)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

impl Default for BossOnyxiaAi {
    fn default() -> Self {
        BossOnyxiaAi {
            phase: Phase::Ground,
            move_point: 0,
            flame_breath_ms: 0,
            cleave_ms: 0,
            tail_sweep_ms: 0,
            wing_buffet_ms: 0,
            knock_away_ms: 0,
            bellowing_roar_ms: None,
            check_in_lair_ms: 0,
            fireball_ms: 0,
            movement_ms: 0,
            summon_whelps_ms: 0,
            phase_transition_ms: 0,
            summon_count: 0,
            whelps_per_wave: 20,
            summoned_first_wave: false,
            yelled_lured: false,
            on_kill: OnKillReactions::default(),
        }
    }
}

impl BossOnyxiaAi {
    /// Whether Onyxia is airborne (gates the ground rotation off). upstream: the `PHASE_BREATH`
    /// ability disables.
    fn airborne(&self) -> bool {
        matches!(
            self.phase,
            Phase::ToLiftoff | Phase::BreathPre | Phase::Breath | Phase::Landing
        )
    }

    /// Summons one batch of whelps (two, one per cave mouth) and counts them; once a wave is full,
    /// schedules the next wave after the long lull. upstream: `SummonWhelps`.
    fn summon_whelps(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.summon_count >= self.whelps_per_wave {
            let lull = 90_000_u32.saturating_sub(
                self.whelps_per_wave * if self.summoned_first_wave { 3000 } else { 1750 },
            );
            self.summon_whelps_ms = lull.max(1);
            self.summoned_first_wave = true;
            self.whelps_per_wave = urand(4, 10);
            self.summon_count = 0;
            return;
        }
        let victim = ctx.victim();
        for spawn in WHELP_SPAWNS {
            ctx.summon_at(
                NPC_ONYXIA_WHELP,
                (spawn.0, spawn.1, spawn.2, 0.0),
                TempSpawn::timed_ooc_or_dead(WHELP_DESPAWN_MS),
                victim,
                None,
            );
        }
        self.summon_count += 2;
        self.summon_whelps_ms = if self.summoned_first_wave {
            urand(2000, 4000)
        } else {
            urand(1000, 2500)
        };
    }

    /// Re-enters the air rotation after lifting off, or resumes the ground rotation after landing.
    /// upstream: `PhaseTransition`.
    fn run_phase_transition(&mut self, ctx: &mut ScriptCtx<'_>) {
        match self.phase {
            Phase::ToLiftoff => {
                // The breath circuit only starts on arriving north (`POINT_ID_INIT_NORTH`); until
                // then nothing may override the flight there. upstream: `PHASE_BREATH_PRE`.
                self.phase = Phase::BreathPre;
                self.summon_whelps_ms = 3000; // first whelp wave
                ctx.map_set_data(TYPE_ONYXIA, DATA_LIFTOFF);
                // Fly to the north point to begin the breath circuit.
                let north = move_point(0);
                ctx.fly_to_point(north.1, north.2, north.3, POINT_ID_INIT_NORTH);
            }
            Phase::Landing => {
                self.phase = Phase::End;
                // Resume ground abilities; phase 3 adds Bellowing Roar, due at once.
                // upstream: `HandlePhaseTransition` `PHASE_END` → `ResetCombatAction(
                // ONYXIA_BELLOWING_ROAR, 0)`.
                self.bellowing_roar_ms = Some(0);
                self.flame_breath_ms = urand(10_000, 20_000);
                self.cleave_ms = urand(2000, 5000);
                self.tail_sweep_ms = urand(15_000, 20_000);
                self.knock_away_ms = urand(10_000, 20_000);
                self.check_in_lair_ms = 3000;
            }
            Phase::Ground | Phase::BreathPre | Phase::Breath | Phase::End => {}
        }
    }

    /// Picks the next flight hop (a Deep Breath, or a sidestep) and flies there. upstream: the
    /// `ONYXIA_MOVEMENT` action.
    fn air_movement(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        match rand::rng().random_range(0..3) {
            0 => {
                // Deep Breath from the current point, then advance halfway round.
                ctx.script_text(EMOTE_BREATH, None);
                ctx.cast(me, move_point(self.move_point).0);
                // The breath scorches the entrance tunnels so nobody hides there while it rakes
                // the floor. upstream casts Heated Ground triggered from `SpellHit` when the
                // directional breath lands on her; with the SpellHit deferral simplified away
                // (see the module doc) it rides the breath cast directly.
                ctx.cast_triggered_at_self(SPELL_HEATED_GROUND);
                self.move_point = (self.move_point + MOVE_POINTS.len() / 2) % MOVE_POINTS.len();
                self.movement_ms = 25_000;
            }
            1 => self.move_point = (self.move_point + MOVE_POINTS.len() - 1) % MOVE_POINTS.len(),
            _ => self.move_point = (self.move_point + 1) % MOVE_POINTS.len(),
        }
        // Re-issue flight to the (possibly new) point; the hover root is dropped for the move and
        // re-applied on arrival. upstream: RemoveAurasDueToSpell(SPELL_DRAGON_HOVER) + MovePoint.
        ctx.remove_aura(SPELL_DRAGON_HOVER);
        let point = move_point(self.move_point);
        ctx.fly_to_point(
            point.1,
            point.2,
            point.3,
            u32::try_from(self.move_point).unwrap_or(0),
        );
        if self.movement_ms == 0 {
            self.movement_ms = urand(15_000, 25_000);
        }
    }

    /// The ground ability rotation (phases 1 and 3). upstream: the ground `ExecuteAction` arms.
    fn ground_rotation(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32, victim: ObjectGuid) {
        let me = ctx.me();
        if tick(&mut self.flame_breath_ms, diff) && ctx.cast(victim, SPELL_FLAMEBREATH) {
            self.flame_breath_ms = urand(10_000, 20_000);
        }
        if tick(&mut self.cleave_ms, diff) && ctx.cast(victim, SPELL_CLEAVE) {
            self.cleave_ms = urand(5000, 10_000);
        }
        if tick(&mut self.tail_sweep_ms, diff) && ctx.cast(me, SPELL_TAILSWEEP) {
            self.tail_sweep_ms = urand(15_000, 20_000);
        }
        if tick(&mut self.wing_buffet_ms, diff) && ctx.cast(me, SPELL_WINGBUFFET) {
            self.wing_buffet_ms = urand(15_000, 30_000);
        }
        if tick(&mut self.knock_away_ms, diff) && ctx.cast(victim, SPELL_KNOCK_AWAY) {
            self.knock_away_ms = urand(25_000, 40_000);
        }
        // Phase 3 only: Bellowing Roar (a fear).
        if let Some(roar_ms) = self.bellowing_roar_ms.as_mut()
            && tick(roar_ms, diff)
            && ctx.cast(me, SPELL_BELLOWINGROAR)
        {
            self.bellowing_roar_ms = Some(urand(15_000, 45_000));
        }
        // Entrance Breath when the raid kites her from the room centre (the check re-arms its own
        // 3 s clock, staying due while she is mid-cast).
        if tick(&mut self.check_in_lair_ms, diff) {
            self.check_in_lair(ctx);
        }
    }

    /// Anti-kite check, every 3 s on the ground phases: if Onyxia has been lured more than 90 yd
    /// from the room-centre Onyxia Trigger she yells once and breathes down the entrance tunnel
    /// until brought back. upstream: the `ONYXIA_CHECK_IN_LAIR` `ExecuteAction` arm.
    fn check_in_lair(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        // Mid-cast the check waits for the next tick without consuming its 3 s re-arm. upstream:
        // the `IsNonMeleeSpellCasted` early-out before `ResetCombatAction`.
        if ctx.unit_is_casting(me) {
            return;
        }
        self.check_in_lair_ms = 3000;
        // upstream fetches the trigger from instance storage and range-checks it in 2D
        // (`IsWithinDistInMap(…, 90.0f, false)`); here the nearest-creature scan finds it and the
        // gate is the same planar distance.
        let trigger = ctx.nearest_creature(NPC_ONYXIA_TRIGGER, TRIGGER_SEARCH_RANGE);
        let in_lair = trigger.is_some_and(|trigger| {
            match (ctx.unit_position(me), ctx.unit_position(trigger)) {
                (Some(mine), Some(theirs)) => {
                    let (dx, dy) = (mine.0 - theirs.0, mine.1 - theirs.1);
                    // upstream's `_IsWithinDist` widens the 90 by both actors' combat reach.
                    let combined_reach = ctx.combat_reach(me) + ctx.combat_reach(trigger);
                    within_lair(dx * dx + dy * dy, combined_reach)
                }
                _ => true,
            }
        });
        match self.kite_action(trigger.is_some(), in_lair) {
            KiteAction::Punish { yell } => {
                if yell {
                    ctx.script_text(SAY_KITE, None);
                }
                ctx.cast(me, SPELL_BREATH_ENTRANCE);
            }
            KiteAction::None => {}
        }
    }

    /// The decision half of [`check_in_lair`](Self::check_in_lair): punish only when the trigger
    /// exists *and* Onyxia is out of lair range of it, yelling on the first check of a lure; being
    /// home (or the trigger missing) re-arms the yell. upstream: the
    /// `onyxiaTrigger && !IsWithinDistInMap(onyxiaTrigger, 90.0f, false)` branch with the
    /// `m_bHasYelledLured` latch.
    fn kite_action(&mut self, trigger_present: bool, in_lair: bool) -> KiteAction {
        if trigger_present && !in_lair {
            let yell = !self.yelled_lured;
            self.yelled_lured = true;
            KiteAction::Punish { yell }
        } else {
            self.yelled_lured = false;
            KiteAction::None
        }
    }
}

/// What one anti-kite check decided. upstream: the `ONYXIA_CHECK_IN_LAIR` arm's branches.
#[derive(Debug, PartialEq, Eq)]
enum KiteAction {
    /// She is in her lair (or the trigger is missing): nothing fires; the kite yell re-arms.
    None,
    /// Lured out: breathe down the entrance, with the one-shot yell on the lure's first check.
    Punish { yell: bool },
}

/// One cardinal flight point by index (the index is always masked into `0..8`). upstream:
/// `aMoveData[m_uiMovePoint]`.
fn move_point(index: usize) -> (u32, f32, f32, f32) {
    MOVE_POINTS
        .get(index)
        .copied()
        .expect("move_point index is masked into range")
}

/// Decrements `timer` by `diff`, returning `true` (and zeroing) when it elapses.
fn tick(timer: &mut u32, diff: u32) -> bool {
    if *timer <= diff {
        *timer = 0;
        true
    } else {
        *timer -= diff;
        false
    }
}

impl CreatureScript for BossOnyxiaAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // She runs, not walks, when she takes to the air. upstream: the `boss_onyxiaAI` constructor
        // — `m_creature->SetWalk(false); // onyxia should run when flying`.
        ctx.set_walk(false);
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = BossOnyxiaAi::default();
        // She sleeps coiled on her platform until pulled. upstream: Reset's SLEEP stand state.
        ctx.set_stand_state(STAND_STATE_SLEEP);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_AGGRO, None);
        ctx.map_set_data(TYPE_ONYXIA, ENCOUNTER_IN_PROGRESS);
        ctx.set_stand_state(STAND_STATE_STAND);
        // Seed the ground rotation. upstream: the `AddCombatAction` initial timers.
        self.flame_breath_ms = urand(10_000, 20_000);
        self.cleave_ms = urand(2000, 5000);
        self.tail_sweep_ms = urand(15_000, 20_000);
        self.wing_buffet_ms = urand(10_000, 20_000);
        self.knock_away_ms = urand(20_000, 30_000);
        self.check_in_lair_ms = 3000;
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &ONYXIA_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_ONYXIA, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A wipe fails the encounter once, on the evade edge — the instance then despawns the
        // warders it respawned for the fight. upstream: `JustReachedHome` →
        // `SetData(TYPE_ONYXIA, FAIL)`.
        ctx.map_set_data(TYPE_ONYXIA, ENCOUNTER_FAIL);
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, _move_type: u32, point_id: u32) {
        match point_id {
            POINT_ID_LIFTOFF => {
                // Reached the south entrance — lift off (root + pacify keep her hovering in place).
                // upstream: `m_creature->CastSpell(nullptr, …, TRIGGERED_OLD_TRIGGERED)` ×2.
                ctx.cast_triggered_untargeted(SPELL_DRAGON_HOVER);
                ctx.cast_triggered_untargeted(SPELL_PACIFY_SELF);
                ctx.emote(EMOTE_ONESHOT_LIFTOFF);
                self.phase_transition_ms = 3500;
            }
            POINT_ID_INIT_NORTH => {
                // Arrived north — begin the breath circuit.
                self.phase = Phase::Breath;
                // upstream: `m_creature->CastSpell(nullptr, SPELL_DRAGON_HOVER, …)`.
                ctx.cast_triggered_untargeted(SPELL_DRAGON_HOVER);
                self.fireball_ms = 0;
                self.movement_ms = 25_000;
            }
            POINT_ID_LAND => {
                ctx.emote(EMOTE_ONESHOT_LAND);
                ctx.remove_aura(SPELL_DRAGON_HOVER);
                ctx.remove_aura(SPELL_PACIFY_SELF);
                self.phase_transition_ms = 2000;
            }
            _ => {
                // A cardinal flight point: re-apply the hover root until the next hop.
                if self.phase == Phase::Breath {
                    ctx.cast_triggered_untargeted(SPELL_DRAGON_HOVER);
                }
            }
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        // The air-phase step timer runs even between victim checks (liftoff/landing choreography).
        if self.phase_transition_ms != 0 && tick(&mut self.phase_transition_ms, diff) {
            self.run_phase_transition(ctx);
        }

        // No victim: idle (pre-pull, or mid-evade). The wipe FAIL is edge-triggered from
        // `on_evade`, never from an idle tick — a repeated FAIL here would force-despawn freshly
        // killed warder corpses and re-persist the instance every scheduler tick.
        let Some(victim) = ctx.victim() else {
            return;
        };

        // Phase transitions (health-gated; `health_pct` is a 0.0–1.0 fraction). The phase itself
        // guards against re-firing. upstream: the timerless combat actions at 65% / 40%.
        match self.phase {
            Phase::Ground if ctx.health_pct() <= 0.65 => {
                self.begin_liftoff(ctx);
                return;
            }
            Phase::Breath if ctx.health_pct() <= 0.40 => {
                self.begin_landing(ctx);
                return;
            }
            _ => {}
        }

        if self.airborne() {
            self.air_rotation(ctx, diff);
        } else {
            self.ground_rotation(ctx, diff, victim);
        }
    }
}

impl BossOnyxiaAi {
    /// Begins phase 2: fly to the south entrance and lift off. upstream:
    /// `ONYXIA_PHASE_2_TRANSITION`.
    fn begin_liftoff(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.phase = Phase::ToLiftoff;
        self.move_point = 0;
        ctx.script_text(SAY_PHASE_2_TRANS, None);
        ctx.fly_to_point(
            LIFTOFF_POINT.0,
            LIFTOFF_POINT.1,
            LIFTOFF_POINT.2,
            POINT_ID_LIFTOFF,
        );
    }

    /// Begins phase 3: stop the whelp waves and fly down to land. upstream:
    /// `ONYXIA_PHASE_3_TRANSITION`.
    fn begin_landing(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.phase = Phase::Landing;
        self.summon_whelps_ms = 0;
        ctx.script_text(SAY_PHASE_3_TRANS, None);
        ctx.remove_aura(SPELL_DRAGON_HOVER);
        ctx.fly_to_point(LAND_POINT.0, LAND_POINT.1, LAND_POINT.2, POINT_ID_LAND);
    }

    /// The air rotation: Fireball at a random player, repositioning Deep Breaths, and whelp waves.
    /// upstream: the `PHASE_BREATH` ability set.
    fn air_rotation(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The whelp clock runs from the liftoff on, the flight to the north point included.
        // upstream: `ONYXIA_SUMMON_WHELPS` is a custom action armed by `PHASE_TO_LIFTOFF`.
        if matches!(self.phase, Phase::BreathPre | Phase::Breath)
            && self.summon_whelps_ms != 0
            && tick(&mut self.summon_whelps_ms, diff)
        {
            self.summon_whelps(ctx);
        }
        if self.phase != Phase::Breath {
            return; // mid-liftoff / north flight / mid-landing choreography
        }
        if tick(&mut self.fireball_ms, diff) {
            // Fireball a random *player* and shed all their threat once the bolt is away.
            // upstream: `ONYXIA_FIREBALL` (`SELECT_FLAG_PLAYER`) +
            // `OnSpellCooldownAdded(SPELL_FIREBALL)` → `modifyThreatPercent(m_fireballVictim, -100)`.
            if let Some(target) = ctx.random_player_attacker()
                && ctx.cast(target, SPELL_FIREBALL)
            {
                ctx.modify_threat_pct(target, FIREBALL_THREAT_PCT);
                self.fireball_ms = urand(3000, 5000);
            } else {
                self.fireball_ms = 1000;
            }
        }
        if tick(&mut self.movement_ms, diff) {
            self.air_movement(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BossOnyxiaAi, IN_LAIR_RANGE, KiteAction, Phase, SPELL_BELLOWINGROAR, within_lair};
    use world_core::scripts::CreatureScript;

    /// Onyxia's live `creature_model_info.combat_reach` (10184 → displayid 8570) and the Onyxia
    /// Trigger's (12758 → displayid 11686); neither template overrides `scale`, so
    /// `Unit::UpdateModelData` writes them verbatim onto `UNIT_FIELD_COMBATREACH`.
    const ONYXIA_REACH: f32 = 23.4;
    const TRIGGER_REACH: f32 = 1.0;

    #[test]
    fn sitting_exactly_on_the_leash_already_counts_as_lured_out() {
        // upstream `_IsWithinDist` compares `distsq < maxdist * maxdist`, so equality is OUT.
        let leash = IN_LAIR_RANGE + ONYXIA_REACH + TRIGGER_REACH;
        assert!(
            !within_lair(leash * leash, ONYXIA_REACH + TRIGGER_REACH),
            "exactly on the leash must count as lured out"
        );
        assert!(
            within_lair(
                (leash - 0.01) * (leash - 0.01),
                ONYXIA_REACH + TRIGGER_REACH
            ),
            "a hair inside the leash must still count as home"
        );
    }

    #[test]
    fn the_leash_is_widened_by_both_actors_combat_reach() {
        // upstream: `maxdist = 90 + GetCombatReach(onyxia) + GetCombatReach(trigger)` ≈ 114.4 yd.
        // A raid spread to 100 yd from the room centre is still home; ignoring the size term
        // punished it ~24 yd early.
        let reach = ONYXIA_REACH + TRIGGER_REACH;
        assert!(
            within_lair(100.0 * 100.0, reach),
            "100 yd out is inside the 114.4 yd leash"
        );
        assert!(
            !within_lair(115.0 * 115.0, reach),
            "115 yd out is beyond the 114.4 yd leash"
        );
        // A reach-less pair (both sides 0) falls back to the bare 90.
        assert!(!within_lair(100.0 * 100.0, 0.0), "no reach → the bare 90");
    }

    #[test]
    fn defaults_to_the_ground_phase_with_a_full_first_whelp_wave() {
        let ai = BossOnyxiaAi::default();
        assert!(matches!(ai.phase, Phase::Ground));
        assert_eq!(ai.whelps_per_wave, 20);
        assert!(!ai.airborne());
    }

    #[test]
    fn the_kite_yell_fires_once_per_lure_and_rearms_at_home() {
        // Arrange
        let mut ai = BossOnyxiaAi::default();

        // Act / Assert — the first out-of-lair check yells, repeats stay silent.
        assert_eq!(
            ai.kite_action(true, false),
            KiteAction::Punish { yell: true }
        );
        assert_eq!(
            ai.kite_action(true, false),
            KiteAction::Punish { yell: false }
        );

        // Act / Assert — dragged home she stands down, and a fresh lure yells again.
        assert_eq!(ai.kite_action(true, true), KiteAction::None);
        assert_eq!(
            ai.kite_action(true, false),
            KiteAction::Punish { yell: true }
        );
    }

    #[test]
    fn a_missing_trigger_never_punishes() {
        // The room-centre trigger absent (bad spawn data) must not turn the check into a
        // permanent entrance-breath loop. upstream: the `onyxiaTrigger &&` gate.
        let mut ai = BossOnyxiaAi::default();

        assert_eq!(ai.kite_action(false, false), KiteAction::None);
    }

    #[test]
    fn airborne_covers_the_transitional_and_breath_phases() {
        let mut ai = BossOnyxiaAi::default();
        for phase in [
            Phase::ToLiftoff,
            Phase::BreathPre,
            Phase::Breath,
            Phase::Landing,
        ] {
            ai.phase = phase;
            assert!(ai.airborne());
        }
        for phase in [Phase::Ground, Phase::End] {
            ai.phase = phase;
            assert!(!ai.airborne());
        }
    }

    /// Onyxia taunts a slain raider with her `script_texts` line (-1249001) at most once every ten
    /// seconds, never a slain creature, and never once she is dead. Upstream hands the negative
    /// entry to `DoBroadcastText`, which refuses it, so she says nothing; see `UPSTREAM_BUGS.md`
    /// (Onyxia never taunts a slain raider).
    /// upstream: `boss_onyxia.cpp` (`AddOnKillText(SAY_KILL)`) → `CombatAI::KilledUnit`.
    #[tokio::test]
    async fn onyxia_taunts_a_slain_raider_once_per_ten_seconds() {
        // Arrange
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(249, 1)
            .with_script_texts([(super::SAY_KILL, "Slay line")]);
        let player = map.spawn_player();
        let onyxia = map.spawn_scripted(10_184, Box::<BossOnyxiaAi>::default(), |_| {});
        let trigger = map.spawn_creature(super::NPC_ONYXIA_TRIGGER, |_| {});

        // Act / Assert
        crate::base::combat_ai::assert_reacts_to_player_kills_once_per_ten_seconds(
            &mut map, onyxia, player, trigger, "Onyxia",
        );
    }

    /// An Onyxia in the fight with a player on her threat list, and a `MOD_RESISTANCE` marker
    /// aura for each of `spells` so a landed self-cast shows on her.
    fn onyxia_in_combat(
        spells: &[u32],
    ) -> (
        world_core::world::testkit::ScriptHarness,
        shared::ObjectGuid,
    ) {
        let templates = spells.iter().map(|&id| {
            let mut spell = world_core::spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [6, 0, 0];
            spell.implicit_target_a = [1, 0, 0];
            spell.apply_aura = [22, 0, 0];
            spell.misc_value = [1, 0, 0];
            spell.base_dice = [1, 0, 0];
            spell
        });
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(249, 1)
            .with_spells(templates);
        let player = map.spawn_player();
        let onyxia = map.spawn_scripted(10_184, Box::<BossOnyxiaAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
        });
        map.engage(onyxia, player);
        (map, onyxia)
    }

    /// Landing at 40% opens phase 3: she stays on the ground and roars at once, then every
    /// 15-45 s. The roar timer was gated on a non-zero value the landing never gave it, and the
    /// 65% liftoff check re-fired on the landed (sub-40%) Onyxia.
    /// upstream: `boss_onyxia.cpp` `HandlePhaseTransition` `PHASE_END`
    /// (`ResetCombatAction(ONYXIA_BELLOWING_ROAR, 0)`) and `ONYXIA_PHASE_2_TRANSITION`'s
    /// one-shot `SetActionReadyStatus(action, false)`.
    #[tokio::test]
    async fn phase_three_opens_with_bellowing_roar_and_stays_grounded() {
        // Arrange — she has just touched down at 30%.
        let (mut map, onyxia) = onyxia_in_combat(&[SPELL_BELLOWINGROAR]);
        if let Some(creature) = map.creature_mut(onyxia) {
            creature.health = creature.max_health * 3 / 10;
        }
        let mut ai = BossOnyxiaAi {
            phase: Phase::Landing,
            phase_transition_ms: 1,
            ..BossOnyxiaAi::default()
        };

        // Act — the landing beat elapses.
        ai.update(&mut map.ctx(onyxia), 1);

        // Assert
        assert!(!ai.airborne(), "phase 3 stays on the ground");
        assert_eq!(
            map.aura_casters(onyxia, SPELL_BELLOWINGROAR),
            vec![onyxia],
            "Bellowing Roar fires as phase 3 opens"
        );
    }

    /// At liftoff she flies to the north point and only starts the breath circuit there: nothing
    /// (no Deep Breath, no sidestep hop) may override that first flight.
    /// upstream: `boss_onyxia.cpp` `PhaseTransition` (`PHASE_TO_LIFTOFF` → `PHASE_BREATH_PRE` +
    /// `MovePoint(POINT_ID_INIT_NORTH)`) and `MovementInform(POINT_ID_INIT_NORTH)` → `PHASE_BREATH`.
    #[tokio::test]
    async fn liftoff_flies_north_before_the_breath_circuit_starts() {
        // Arrange — hovering over the south entrance, the 3.5 s liftoff beat about to end.
        let (mut map, onyxia) = onyxia_in_combat(&[]);
        if let Some(creature) = map.creature_mut(onyxia) {
            creature.health = creature.max_health / 2;
        }
        let mut ai = BossOnyxiaAi {
            phase: Phase::ToLiftoff,
            phase_transition_ms: 1,
            ..BossOnyxiaAi::default()
        };

        // Act — the beat elapses, and the flight north runs a while.
        ai.update(&mut map.ctx(onyxia), 1);
        ai.update(&mut map.ctx(onyxia), 1_000);

        // Assert — still bound for the north point, no hop chosen.
        assert_ne!(
            ai.phase,
            Phase::Breath,
            "the circuit waits for the north point"
        );
        assert_eq!(ai.move_point, 0, "no flight hop before the north point");
        assert!(ai.airborne());
    }

    /// Her phase-2 whelps are 3-second out-of-combat temp spawns: a whelp that drops out of the
    /// fight (a wipe, an evade) vanishes almost at once instead of loitering at the cave mouth.
    /// upstream: `boss_onyxia.cpp` `SummonWhelps` → `SummonCreature(NPC_ONYXIA_WHELP, ...,
    /// TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, 3 * IN_MILLISECONDS)`.
    #[tokio::test]
    async fn phase_two_whelps_despawn_three_seconds_out_of_combat() {
        use world_core::world::TempSpawn;
        // Arrange
        let (mut map, onyxia) = onyxia_in_combat(&[]);
        let mut ai = BossOnyxiaAi::default();

        // Act
        ai.summon_whelps(&mut map.ctx(onyxia));

        // Assert
        let whelps: Vec<_> = map
            .summon_requests()
            .into_iter()
            .filter(|summon| summon.entry == super::NPC_ONYXIA_WHELP)
            .map(|summon| summon.spawn)
            .collect();
        assert_eq!(
            whelps,
            vec![TempSpawn::timed_ooc_or_dead(3_000); 2],
            "one whelp per cave mouth, each gone 3 s after leaving combat"
        );
    }
}

#[cfg(test)]
mod walk_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::BossOnyxiaAi;

    /// Onyxia.
    const NPC_ONYXIA: u32 = 10_184;

    /// She runs rather than walks. upstream: `boss_onyxia.cpp` `boss_onyxiaAI` constructor —
    /// `m_creature->SetWalk(false); // onyxia should run when flying`.
    #[tokio::test]
    async fn onyxia_runs() {
        let mut map = ScriptHarness::new();
        let onyxia = map.spawn_scripted(NPC_ONYXIA, Box::<BossOnyxiaAi>::default(), |_| {});
        assert!(map.runs_by_default(onyxia));
    }
}
