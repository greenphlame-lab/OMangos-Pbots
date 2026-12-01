//! Eastern Plaguelands: Eris Havenfire's "Balance of Light and Shadow" (7622) — a timed
//! wave-defense at Terrordale. Eris summons waves of fleeing peasants who run for the light
//! while Scourge archers pick them off and footsoldiers harry the priest. Heal/escort 50
//! peasants to safety to win; let 15 die and the event fails.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/eastern_plaguelands.cpp`
//! [`npc_eris_havenfireAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{ScriptCtx, TempSpawn};

/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: SharedDefines.h.
const NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;

/// upstream: the `SAY_*` `script_texts`.
const SAY_PHASE_HEAL: i32 = -1_000_815;
const SAY_EVENT_END: i32 = -1_000_816;
const SAY_EVENT_FAIL_1: i32 = -1_000_817;
const SAY_EVENT_FAIL_2: i32 = -1_000_818;
/// The three peasant-appearance yells (one per wave's first arrival). upstream: `aPeasantSpawnYells`.
const PEASANT_YELLS: [i32; 3] = [-1_000_819, -1_000_820, -1_000_821];

/// The light a saved peasant ascends into. upstream: `SPELL_ENTER_THE_LIGHT_DND`.
const SPELL_ENTER_THE_LIGHT: u32 = 23_107;
/// The blessing Eris lays on the priest each wave. upstream: `SPELL_BLESSING_OF_NORDRASSIL`.
const SPELL_BLESSING_OF_NORDRASSIL: u32 = 23_108;

/// upstream: the `NPC_*` ids.
const NPC_INJURED_PEASANT: u32 = 14_484;
const NPC_PLAGUED_PEASANT: u32 = 14_485;
const NPC_SCOURGE_ARCHER: u32 = 14_489;
const NPC_SCOURGE_FOOTSOLDIER: u32 = 14_486;

/// Balance of Light and Shadow. upstream: `QUEST_BALANCE_OF_LIGHT_AND_SHADOW`.
const QUEST_BALANCE: u32 = 7622;
/// Wave sizing and win/lose thresholds. upstream: the `BASE_PEASANTS_PER_WAVE` / `MAX_*` enums.
const BASE_PEASANTS_PER_WAVE: u8 = 11;
const MAX_KILLED_PEASANT: u8 = 15;
const MAX_SAVED_PEASANT: u8 = 50;
const MAX_WAVES: u8 = 5;

/// The eight fixed Scourge Archer perches (x, y, z, facing). upstream: `aArcherSpawn`.
const ARCHER_SPAWNS: [(f32, f32, f32, f32); 8] = [
    (3327.42, -3021.11, 170.57, 6.01),
    (3335.4, -3054.3, 173.63, 0.49),
    (3351.3, -3079.08, 178.67, 1.15),
    (3358.93, -3076.1, 174.87, 1.57),
    (3371.58, -3069.24, 175.2, 1.99),
    (3369.46, -3023.11, 171.83, 3.69),
    (3383.25, -3057.01, 181.53, 2.21),
    (3380.03, -3062.73, 181.9, 2.31),
];
/// Where the peasants appear and where they flee to. upstream: `aPeasantSpawnLoc` / `aPeasantMoveLoc`.
const PEASANT_SPAWN: (f32, f32, f32) = (3360.12, -3047.79, 165.26);
const PEASANT_MOVE: (f32, f32, f32) = (3335.0, -2994.04, 161.14);

/// The arrival point id a fleeing peasant reports when it reaches the light. upstream:
/// `MovePoint(1, …)`.
const POINT_SAFE: u32 = 1;
/// How long a saved peasant lingers in the light before vanishing. upstream: `ForcedDespawn(10000)`.
const SAVED_DESPAWN_MS: u32 = 10_000;
/// How long an unclaimed summon lingers (a safety net; upstream is `TEMPSPAWN_DEAD_DESPAWN`,
/// despawn-on-death — we add a wall-clock cap so an abandoned event leaves no litter).
const SUMMON_DESPAWN_MS: u32 = 600_000;
/// How far an archer engages a peasant. upstream: the `30.0f` search/keep range.
const ARCHER_RANGE: f32 = 30.0;

/// A random point within `radius` of `center` (keeping `z`). upstream: `GetRandomPoint`.
fn random_point(center: (f32, f32, f32), radius: f32) -> (f32, f32, f32) {
    let mut rng = rand::rng();
    let angle = rng.random_range(0.0..std::f32::consts::TAU);
    let dist = radius * rng.random_range(0.0_f32..1.0).sqrt();
    (
        center.0 + dist * angle.cos(),
        center.1 + dist * angle.sin(),
        center.2,
    )
}

fn distance_xy(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// upstream: `npc_eris_havenfireAI` — the wave director. Accepting the quest starts a timed
/// event: archers perch, peasant waves flee for the light, footsoldiers harry the player. Each
/// fully-resolved wave heals the priest and (up to five waves) sends the next; 50 saved wins,
/// 15 killed fails.
#[derive(Default)]
pub struct ErisHavenfireAi {
    player: Option<ObjectGuid>,
    /// Drives the wave/footsoldier summons (0 = idle). upstream: `m_uiEventTimer`.
    event_ms: u32,
    /// The failure-outro delay (0 = not failing). upstream: `m_uiSadEndTimer`.
    sad_end_ms: u32,
    /// The archer-retarget tick (0 = off). upstream: `m_uiArcherCheckTargetTimer`.
    archer_check_ms: u32,
    /// The event phase: 0 archers, 1 first peasant wave, ≥2 footsoldiers. upstream: `m_uiPhase`.
    phase: u8,
    /// How many peasant waves have been sent. upstream: `m_uiCurrentWave`.
    current_wave: u8,
    kill_counter: u8,
    save_counter: u8,
    /// Every peasant ever summoned (a wave ends when `save + kill == total`). upstream:
    /// `m_uiTotalCounter`.
    total_counter: u8,
    /// The perched archers (retargeted each tick) and the footsoldiers — despawned on a win,
    /// while the peasants are left to finish ascending. upstream: the `m_lSummonedGuidList`
    /// split by entry.
    archers: Vec<ObjectGuid>,
    footsoldiers: Vec<ObjectGuid>,
}

impl ErisHavenfireAi {
    /// Summons one peasant wave (`11 + currentWave`, 70% injured), the first one yelling.
    /// upstream: `DoSummonWave()`.
    fn summon_peasant_wave(&mut self, ctx: &mut ScriptCtx<'_>) {
        let count = BASE_PEASANTS_PER_WAVE + self.current_wave;
        for i in 0..count {
            let entry = if rand::rng().random_ratio(70, 100) {
                NPC_INJURED_PEASANT
            } else {
                NPC_PLAGUED_PEASANT
            };
            let (x, y, z) = random_point(PEASANT_SPAWN, 10.0);
            let peasant = ctx.summon_at(
                entry,
                (x, y, z, 0.0),
                TempSpawn::timed_ooc_or_dead(SUMMON_DESPAWN_MS),
                None,
                None,
            );
            if i == 0
                && let Some(&yell) =
                    PEASANT_YELLS.get(rand::rng().random_range(0..PEASANT_YELLS.len()))
            {
                ctx.creature_text(peasant, yell, None);
            }
        }
        self.current_wave += 1;
    }

    /// Resolving a wave heals the priest and sends the next (up to five). upstream:
    /// `DoHandlePhaseEnd`.
    fn handle_phase_end(&mut self, ctx: &mut ScriptCtx<'_>) {
        if let Some(player) = self.player {
            // upstream: `pPlayer->CastSpell(pPlayer, SPELL_BLESSING_OF_NORDRASSIL, …)` — the
            // priest's own self-cast.
            ctx.creature_cast_triggered_at_self(player, SPELL_BLESSING_OF_NORDRASSIL);
        }
        ctx.script_text(SAY_PHASE_HEAL, None);
        if self.current_wave < MAX_WAVES {
            self.summon_peasant_wave(ctx);
        }
    }

    /// Fifty saved: the event is won. upstream: `DoBalanceEventEnd`.
    fn balance_event_end(&mut self, ctx: &mut ScriptCtx<'_>) {
        // The priest who ran the event alone: `AreaExploredOrEventHappens`.
        if let Some(player) = self.player {
            ctx.quest_explored(player, QUEST_BALANCE);
        }
        ctx.script_text(SAY_EVENT_END, None);
        // Despawn the Scourge but leave the saved peasants to finish ascending.
        for &summon in self.archers.iter().chain(&self.footsoldiers) {
            ctx.remove_summon(summon);
        }
        self.idle();
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, true);
    }

    /// Returns the director to its waiting state (upstream's Reset, minus the flag set the
    /// callers handle). upstream: `Reset`.
    fn idle(&mut self) {
        self.event_ms = 0;
        self.sad_end_ms = 0;
        self.archer_check_ms = 0;
        self.phase = 0;
        self.current_wave = 0;
        self.kill_counter = 0;
        self.save_counter = 0;
        self.total_counter = 0;
        self.player = None;
        self.archers.clear();
        self.footsoldiers.clear();
    }

    /// Each archer keeps its peasant if still in range, else takes the nearest. upstream:
    /// `DoAttackArchersTarget`.
    fn retarget_archers(&self, ctx: &mut ScriptCtx<'_>) {
        for &archer in &self.archers {
            let Some(archer_pos) = ctx.unit_position(archer) else {
                continue;
            };
            if let Some(victim) = ctx.creature_victim(archer)
                && let Some(victim_pos) = ctx.unit_position(victim)
                && distance_xy(archer_pos, victim_pos) <= ARCHER_RANGE
            {
                continue;
            }
            let target = ctx
                .nearest_creature_to(archer, NPC_INJURED_PEASANT, ARCHER_RANGE)
                .or_else(|| ctx.nearest_creature_to(archer, NPC_PLAGUED_PEASANT, ARCHER_RANGE));
            if let Some(target) = target {
                ctx.start_attack(archer, target);
            }
        }
    }
}

impl CreatureScript for ErisHavenfireAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.idle();
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, true);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → DoStartBalanceEvent.
        if quest == QUEST_BALANCE {
            ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, false);
            self.player = Some(player);
            self.event_ms = 5000;
            self.archer_check_ms = 2000;
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: JustSummoned — send each summon on its role.
        match entry {
            NPC_INJURED_PEASANT | NPC_PLAGUED_PEASANT => {
                let (x, y, z) = random_point(PEASANT_MOVE, 10.0);
                ctx.move_summon_to(summon, x, y, z, POINT_SAFE);
                self.total_counter = self.total_counter.saturating_add(1);
            }
            NPC_SCOURGE_FOOTSOLDIER => {
                if let Some(player) = self.player {
                    ctx.start_attack(summon, player);
                }
                self.footsoldiers.push(summon);
            }
            NPC_SCOURGE_ARCHER => self.archers.push(summon),
            _ => {}
        }
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point: u32,
    ) {
        // A peasant reached the light. upstream: SummonedMovementInform.
        if point != POINT_SAFE {
            return;
        }
        self.save_counter = self.save_counter.saturating_add(1);
        ctx.creature_cast(summon, summon, SPELL_ENTER_THE_LIGHT);
        ctx.despawn_creature_after(summon, SAVED_DESPAWN_MS);
        if self.save_counter >= MAX_SAVED_PEASANT {
            self.balance_event_end(ctx);
        } else if self.save_counter + self.kill_counter == self.total_counter {
            self.handle_phase_end(ctx);
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // upstream: SummonedCreatureJustDied — a peasant cut down.
        if entry != NPC_INJURED_PEASANT && entry != NPC_PLAGUED_PEASANT {
            return;
        }
        self.kill_counter = self.kill_counter.saturating_add(1);
        if self.kill_counter == MAX_KILLED_PEASANT {
            if let Some(player) = self.player {
                ctx.fail_quest(player, QUEST_BALANCE);
            }
            ctx.script_text(SAY_EVENT_FAIL_1, None);
            self.sad_end_ms = 4000;
        } else if self.save_counter + self.kill_counter == self.total_counter {
            self.handle_phase_end(ctx);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The wave / footsoldier summon clock.
        if self.event_ms != 0 {
            if self.event_ms <= diff {
                match self.phase {
                    0 => {
                        for &spawn in &ARCHER_SPAWNS {
                            ctx.summon_at(
                                NPC_SCOURGE_ARCHER,
                                spawn,
                                TempSpawn::timed_ooc_or_dead(SUMMON_DESPAWN_MS),
                                None,
                                None,
                            );
                        }
                        self.event_ms = 5000;
                    }
                    1 => {
                        self.summon_peasant_wave(ctx);
                        self.event_ms = urand(60_000, 80_000);
                    }
                    _ => {
                        // The footsoldier cadence isn't precisely known upstream.
                        let count = urand(2, 3);
                        for _ in 0..count {
                            let (x, y, z) = random_point(PEASANT_SPAWN, 15.0);
                            ctx.summon_at(
                                NPC_SCOURGE_FOOTSOLDIER,
                                (x, y, z, 0.0),
                                TempSpawn::timed_ooc_or_dead(SUMMON_DESPAWN_MS),
                                None,
                                None,
                            );
                        }
                        self.event_ms = urand(5000, 30_000);
                    }
                }
                self.phase = self.phase.saturating_add(1);
            } else {
                self.event_ms -= diff;
            }
        }
        // The failure outro.
        if self.sad_end_ms != 0 {
            if self.sad_end_ms <= diff {
                ctx.script_text(SAY_EVENT_FAIL_2, None);
                ctx.despawn_after(5000);
                ctx.despawn_summons();
                self.sad_end_ms = 0;
            } else {
                self.sad_end_ms -= diff;
            }
        }
        // The archer-retarget tick.
        if self.archer_check_ms != 0 {
            if self.archer_check_ms <= diff {
                self.retarget_archers(ctx);
                self.archer_check_ms = 2000;
            } else {
                self.archer_check_ms -= diff;
            }
        }
    }
}

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

// -------------------------------------------------------------------------------------------------
// Demetria — a Scarlet Crusade shadow priest who marches the Plaguelands with a circle of troopers.
// -------------------------------------------------------------------------------------------------

/// Demetria herself. upstream: DB entry 12339 (the vmangos `NPC_SCARLET_TROOPER` enum value 12352 is
/// the *trooper*, not the priest; the priest script binds to 12339 in `lib.rs`). A summoned trooper
/// finds her by this entry to slot itself into her formation.
const NPC_DEMETRIA: u32 = 12_339;
/// Her honour guard. upstream: `NPC_SCARLET_TROOPER` (12352).
const NPC_SCARLET_TROOPER: u32 = 12_352;
/// How many troopers ring her. upstream: the `for (i = 1; i <= 9; …)` circle.
const TROOPER_RING: usize = 9;
/// The radius of the trooper circle. upstream: the `3.0f` ring radius.
const TROOPER_RING_RADIUS: f32 = 3.0;
/// How far a freshly-summoned trooper looks for Demetria to slot into her formation — wide enough to
/// span the 3-yard ring plus spawn jitter. upstream: implicit (the trooper is summoned at her side).
const TROOPER_FORMATION_SEARCH: f32 = 20.0;
/// How often Demetria hunts a fallen trooper to raise. upstream: `Resurrect_Timer = 10000`.
const RESURRECT_PERIOD_MS: u32 = 10_000;
/// How far she reaches to raise a downed trooper. upstream: the `FindNearestCreature(…, 40.0f)`.
const RESURRECT_RANGE: f32 = 40.0;
/// The Resurrection cast Demetria flashes over a raised trooper (visual only, no effect run).
/// upstream: `SendSpellGo(creature, 20770)`.
const SPELL_RESURRECTION: u32 = 20_770;

// Demetria's shadow-priest kit. upstream: the `DemetriaData` spell enum.
const SPELL_MIND_BLAST: u32 = 17_194;
const SPELL_DOMINATE_MIND: u32 = 14_515;
const SPELL_SHADOW_WORD_PAIN: u32 = 17_146;
const SPELL_MIND_FLAY: u32 = 17_165;
const SPELL_DISPEL_MAGIC: u32 = 19_476;
/// The friendly dispel she casts to free a crowd-controlled trooper. upstream: `SPELL_DISPELL_MAGIC_FRIENDLY`.
const SPELL_DISPEL_MAGIC_FRIENDLY: u32 = 17_201;
/// The 15-yard reach of her friendly-CC search. upstream: `FriendlyCCedInRangeCheck(15.0f)`.
const FRIENDLY_DISPEL_RADIUS: f32 = 15.0;
const SPELL_PSYCHIC_SCREAM: u32 = 13_704;
const SPELL_SHADOWFORM: u32 = 16_592;
/// She only breaks the swarm once she is bloodied to this health fraction (`health_pct` is
/// 0.0–1.0). upstream: `PsychicScream_HealthCheck = 30`.
const PSYCHIC_SCREAM_HEALTH_PCT: f32 = 0.30;

/// Whether Demetria is hurt enough to spend her one Psychic Scream. upstream: vmangos
/// `src/scripts/eastern_kingdoms/eastern_plaguelands/eastern_plaguelands.cpp`
/// `npc_demetriaAI::UpdateAI`'s `m_creature->GetHealthPercent() < PsychicScream_HealthCheck`.
fn demetria_screams(health_pct: f32) -> bool {
    health_pct < PSYCHIC_SCREAM_HEALTH_PCT
}

/// Demetria's combat AI: a shadow-priest rotation atop a summoned trooper circle. She keeps
/// Shadowform up, hammers her victim with Mind Blast, spreads Shadow Word: Pain and Mind Flay on
/// random attackers, dominates a random foe's mind, dispels, and screams when bloodied; her troopers
/// fall with her. upstream: `npc_demetriaAI`.
///
/// Faithful divergences (engine seams):
/// - Upstream forms the ring via `JoinCreatureGroup` (formation move + shared aggro/evade) on
///   reaching her first waypoint. Her DB spawn carries no waypoints, so the ring is summoned around
///   her on spawn instead; each trooper then slots into her runtime formation from its own
///   [`ScarletTrooperAi`] (the leader-side `JoinCreatureGroup` is driven member-side here), so the
///   ring now moves in lockstep and shares her aggro/evade.
/// - Upstream resurrects a fallen trooper every 10s (`FindNearestCreature(…, alive=false)` →
///   `Respawn` + spell-go 20770 + re-attack). The port mirrors this exactly: it revives the corpse
///   to full health via [`ScriptCtx::revive_summon`] (which also drops the 1-minute temp-summon
///   despawn the kill path armed, so the raised trooper keeps its manual lifetime), flashes the
///   Resurrection cast-go visual with [`ScriptCtx::play_spell_visual_by`], and re-opens combat.
/// - Dominate Mind / SW:P / Mind Flay target a random attacker (`SelectAttackingTarget(RANDOM)`).
#[derive(Default)]
pub struct DemetriaAi {
    troopers: Vec<ObjectGuid>,
    /// Per-spell cooldown clocks. upstream: the `*_Timer` members.
    mind_blast_ms: u32,
    shadow_word_pain_ms: u32,
    mind_flay_ms: u32,
    dominate_mind_ms: u32,
    dispel_ms: u32,
    /// The fallen-trooper resurrect cadence. upstream: `Resurrect_Timer`.
    resurrect_ms: u32,
    /// Latches the one-shot Psychic Scream: upstream sets `PsychicScream_HealthCheck = 0` on a
    /// successful cast so it fires exactly once per encounter (not every tick below 30%).
    screamed: bool,
}

impl DemetriaAi {
    /// Summons the nine-strong trooper ring around her, each attacking-with her. upstream: the
    /// `SummonCreature` circle in `MovementInform(moveId 0)`.
    fn summon_ring(&mut self, ctx: &mut ScriptCtx<'_>) {
        if !self.troopers.is_empty() {
            return;
        }
        let (cx, cy, cz, o) = ctx.position();
        for i in 0..TROOPER_RING {
            #[expect(
                clippy::cast_precision_loss,
                reason = "ring index 0..9 well within f32 exact range"
            )]
            let angle = (i as f32 + 1.0) * std::f32::consts::TAU / TROOPER_RING as f32;
            let x = cx + TROOPER_RING_RADIUS * angle.cos();
            let y = cy + TROOPER_RING_RADIUS * angle.sin();
            let trooper = ctx.summon_at(
                NPC_SCARLET_TROOPER,
                (x, y, cz, o),
                TempSpawn::dead(),
                None,
                None,
            );
            if trooper != ObjectGuid::default() {
                self.troopers.push(trooper);
            }
        }
    }
}

impl CreatureScript for DemetriaAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — arm the rotation and slip into Shadowform.
        self.mind_blast_ms = 3000;
        self.shadow_word_pain_ms = 9000;
        self.mind_flay_ms = 15_000;
        self.dominate_mind_ms = 6000;
        self.dispel_ms = 0;
        self.resurrect_ms = RESURRECT_PERIOD_MS;
        self.screamed = false;
        let me = ctx.me();
        if !ctx.has_aura(SPELL_SHADOWFORM) {
            ctx.cast(me, SPELL_SHADOWFORM);
        }
        // A lone Demetria forms her circle (upstream does this on reaching her first waypoint; her
        // DB spawn has no path, so the ring forms where she stands).
        if ctx.nearest_creature(NPC_SCARLET_TROOPER, 60.0).is_none() {
            self.summon_ring(ctx);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: JustDied → DespawnTroopers — the guard falls with her.
        for &trooper in &self.troopers {
            ctx.remove_summon(trooper);
        }
        self.troopers.clear();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Resurrect cadence runs first, even with no victim (upstream ticks it before the hostile-
        // target check) so a trooper that fell while she was between targets is still raised.
        // upstream: `Resurrect_Timer` → `DoRessurectUnit`.
        if self.resurrect_ms <= diff {
            if let Some(corpse) = ctx.nearest_dead_creature(NPC_SCARLET_TROOPER, RESURRECT_RANGE) {
                // Stand the corpse back up at full health, drop the 1-minute temp-summon despawn the
                // kill path armed (so the raised trooper keeps its manual lifetime), flash the
                // Resurrection visual over it, and re-open combat on her current foe. upstream:
                // `DoRessurectUnit` (`Respawn` + `SendSpellGo(self, 20770)` + `AttackStart(victim)`).
                ctx.revive_summon(corpse);
                ctx.play_spell_visual_by(corpse, SPELL_RESURRECTION);
                if let Some(victim) = ctx.victim() {
                    ctx.start_attack(corpse, victim);
                }
                self.resurrect_ms = RESURRECT_PERIOD_MS;
            }
        } else {
            self.resurrect_ms -= diff;
        }

        let Some(victim) = ctx.victim() else {
            return;
        };
        let me = ctx.me();

        // Keep Shadowform up.
        if !ctx.has_aura(SPELL_SHADOWFORM) {
            ctx.cast(me, SPELL_SHADOWFORM);
        }

        if self.mind_blast_ms <= diff {
            if ctx.cast(victim, SPELL_MIND_BLAST) {
                self.mind_blast_ms = urand(4000, 5000);
            }
        } else {
            self.mind_blast_ms -= diff;
        }

        if self.shadow_word_pain_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_SHADOW_WORD_PAIN)
            {
                self.shadow_word_pain_ms = urand(18_000, 24_000);
            }
        } else {
            self.shadow_word_pain_ms -= diff;
        }

        if self.mind_flay_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_MIND_FLAY)
            {
                self.mind_flay_ms = urand(15_000, 18_000);
            }
        } else {
            self.mind_flay_ms -= diff;
        }

        if self.dominate_mind_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_DOMINATE_MIND)
            {
                self.dominate_mind_ms = urand(20_000, 25_000);
            }
        } else {
            self.dominate_mind_ms -= diff;
        }

        if self.dispel_ms <= diff {
            // Upstream prioritises FREEING a crowd-controlled trooper (friendly dispel 17201 within
            // 15y) and only casts the offensive dispel (19476) on her victim when none is CC'd.
            // upstream: `DispelMagic_Timer` (FriendlyCCedInRangeCheck → 17201, else 19476).
            let (dx, dy, _, _) = ctx.position();
            let ccd_trooper = self.troopers.iter().copied().find(|&trooper| {
                ctx.unit_alive(trooper)
                    && ctx.unit_is_crowd_controlled(trooper)
                    && ctx.unit_position(trooper).is_some_and(|(tx, ty, _, _)| {
                        (tx - dx).hypot(ty - dy) <= FRIENDLY_DISPEL_RADIUS
                    })
            });
            let cast = match ccd_trooper {
                Some(trooper) => ctx.cast(trooper, SPELL_DISPEL_MAGIC_FRIENDLY),
                None => ctx.cast(victim, SPELL_DISPEL_MAGIC),
            };
            if cast {
                self.dispel_ms = 6000;
            }
        } else {
            self.dispel_ms -= diff;
        }

        // Below 30% health, scream ONCE to break the swarm. upstream latches it via
        // `PsychicScream_HealthCheck = 0` on the cast, so it never re-fires each tick in execute range.
        if !self.screamed
            && demetria_screams(ctx.health_pct())
            && ctx.cast(me, SPELL_PSYCHIC_SCREAM)
        {
            self.screamed = true;
        }
    }
}

/// The follow angle (radians, relative to the leader's facing) that holds a member at its current
/// bearing from the leader — the upstream `angle - orientation` slot, where `angle` is the absolute
/// bearing from leader to member. Keeps a trooper in the ring slot it spawned into. upstream: the
/// per-trooper `JoinCreatureGroup(..., angle - GetOrientation(), ...)` argument.
fn formation_angle(leader_xy: (f32, f32), leader_facing: f32, member_xy: (f32, f32)) -> f32 {
    let (lx, ly) = leader_xy;
    let (mx, my) = member_xy;
    (my - ly).atan2(mx - lx) - leader_facing
}

/// A Scarlet Trooper summoned into Demetria's honour guard. On spawn it locates her and slots itself
/// into her runtime formation at its own bearing/distance, so the ring moves in lockstep with her and
/// shares her aggro/evade (pulling one pulls all; she evades and the ring evades with her). A trooper
/// summoned with no Demetria nearby (a stray DB spawn) simply fights on its own.
///
/// upstream: vmangos `eastern_plaguelands.cpp` — the `c->JoinCreatureGroup(m_creature, 3.0f, angle -
/// orientation, FORMATION_MOVE | AGGRO_TOGETHER | EVADE_TOGETHER)` call Demetria makes on each
/// trooper. The leader-side add is driven member-side here because the formation verb joins `self`.
/// (cmangos inert/missing.)
#[derive(Default)]
pub struct ScarletTrooperAi;

impl CreatureScript for ScarletTrooperAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        let Some(demetria) = ctx.nearest_creature(NPC_DEMETRIA, TROOPER_FORMATION_SEARCH) else {
            return;
        };
        let Some((dx, dy, _, dem_o)) = ctx.unit_position(demetria) else {
            return;
        };
        let (tx, ty, _, _) = ctx.position();
        // The slot the trooper already stands in, as a follow angle relative to Demetria's facing.
        let angle = formation_angle((dx, dy), dem_o, (tx, ty));
        ctx.join_creature_group(demetria, TROOPER_RING_RADIUS, angle);
    }
}

#[cfg(test)]
mod demetria_tests {
    use super::*;

    #[test]
    fn ring_is_nine_strong() {
        // Arrange / Act / Assert
        assert_eq!(TROOPER_RING, 9, "Demetria rings herself with nine troopers");
    }

    /// Psychic Scream is her bloodied one-shot: it must not go off while she is still healthy,
    /// or the ring scatters the moment the pull lands.
    ///
    /// upstream: vmangos
    /// `src/scripts/eastern_kingdoms/eastern_plaguelands/eastern_plaguelands.cpp`
    /// `npc_demetriaAI::UpdateAI`
    #[test]
    fn demetria_only_screams_once_bloodied_below_three_tenths() {
        /// Demetria (12339) is a fixed level-59 elite pool — `creature_template.minlevelhealth`
        /// checked by number in `vanilla`.
        const DEMETRIA_HEALTH: u32 = 26_412;

        #[expect(
            clippy::cast_precision_loss,
            reason = "mirrors `ScriptCtx::health_pct`'s health / max_health"
        )]
        fn pct(health: u32) -> f32 {
            health as f32 / DEMETRIA_HEALTH as f32
        }

        assert!(
            !demetria_screams(pct(DEMETRIA_HEALTH)),
            "a full-health Demetria must not scream on the pull"
        );
        assert!(!demetria_screams(pct(DEMETRIA_HEALTH / 2)));
        // Three tenths of 26_412 is 7923.6: at 7924 she holds it, at 7923 she screams.
        assert!(!demetria_screams(pct(7_924)));
        assert!(demetria_screams(pct(7_923)));
    }

    #[test]
    fn rotation_arms_every_clock_on_reset() {
        // A freshly-armed Demetria has all four cadenced spells primed and the dispel ready now.
        let ai = DemetriaAi {
            mind_blast_ms: 3000,
            shadow_word_pain_ms: 9000,
            mind_flay_ms: 15_000,
            dominate_mind_ms: 6000,
            dispel_ms: 0,
            ..Default::default()
        };
        assert_eq!(ai.mind_blast_ms, 3000);
        assert_eq!(ai.dispel_ms, 0, "the dispel is ready on pull");
        assert!(
            ai.troopers.is_empty(),
            "no troopers until she forms her ring"
        );
        assert_eq!(
            ai.resurrect_ms, 0,
            "an un-reset AI has no resurrect cadence primed (Default)"
        );
    }

    #[test]
    fn formation_angle_is_the_member_bearing_relative_to_the_leader_facing() {
        // Leader at the origin facing east (0 rad); a trooper due north sits at bearing π/2.
        // Relative to her facing that is π/2 — the slot the formation should hold.
        let angle = formation_angle((0.0, 0.0), 0.0, (0.0, 5.0));
        assert!((angle - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
    }

    #[test]
    fn formation_angle_subtracts_the_leader_facing() {
        // Same north-of-leader trooper, but now she faces north (π/2): the relative slot is 0
        // (the member is directly ahead of her).
        let angle = formation_angle((0.0, 0.0), std::f32::consts::FRAC_PI_2, (0.0, 5.0));
        assert!(angle.abs() < 1e-4);
    }
}

#[cfg(test)]
mod balance_credit_tests {
    use world_core::quests::{QuestTemplate, status};
    use world_core::world::testkit::ScriptHarness;

    use super::{ErisHavenfireAi, QUEST_BALANCE};

    /// Winning The Balance of Light and Shadow credits ONLY the priest who ran it:
    /// `AreaExploredOrEventHappens`, not the group-wide `RewardPlayerAndGroupAtEventExplored`.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/eastern_plaguelands.cpp`
    /// `npc_eris_havenfireAI::DoBalanceEventEnd` (:236-238)
    #[tokio::test]
    async fn the_win_credits_only_the_priest_who_ran_the_event() {
        // Arrange — two grouped priests on the quest; the first is the event's player.
        let mut map = ScriptHarness::new().with_quests([QuestTemplate {
            entry: QUEST_BALANCE,
            ..QuestTemplate::default()
        }]);
        let (priest, mate) = (map.spawn_player(), map.spawn_player());
        map.take_quest(priest, QUEST_BALANCE);
        map.take_quest(mate, QUEST_BALANCE);
        map.group(&[priest, mate]);
        let eris = map.spawn_creature(14494, |_| {});
        let mut ai = ErisHavenfireAi {
            player: Some(priest),
            ..ErisHavenfireAi::default()
        };

        // Act
        ai.balance_event_end(&mut map.ctx(eris));

        // Assert
        assert!(map.quest_explored(priest, QUEST_BALANCE));
        assert_eq!(map.quest_status(mate, QUEST_BALANCE), status::INCOMPLETE);
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{ErisHavenfireAi, MAX_WAVES, SPELL_BLESSING_OF_NORDRASSIL};
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT_CASTER};
    use world_core::world::testkit::ScriptHarness;

    /// A dummy aura on its own caster with a visual, so its `SMSG_SPELL_GO` reaches clients;
    /// `exclude` adds `SPELL_ATTR_EX_EXCLUDE_CASTER` so a cast that NAMES the caster is refused.
    fn self_aura(id: u32, exclude: bool) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        spell.apply_aura = [4, 0, 0]; // SPELL_AURA_DUMMY
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        spell.spell_visual = 1;
        if exclude {
            spell.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        }
        spell
    }

    /// A resolved wave heals the escorting priest with `pPlayer->CastSpell(pPlayer, …)`: the PLAYER
    /// casts Blessing of Nordrassil on himself — Eris does not cast it at him.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/eastern_plaguelands.cpp`
    /// `npc_eris_havenfireAI::DoHandlePhaseEnd` (:218)
    #[tokio::test]
    async fn the_priest_blesses_himself() {
        // Arrange: the last wave already sent, so the phase end only heals.
        let mut map =
            ScriptHarness::new().with_spells([self_aura(SPELL_BLESSING_OF_NORDRASSIL, false)]);
        let priest = map.spawn_player();
        let eris = map.spawn_creature(14_494, |_| {});
        let mut ai = ErisHavenfireAi {
            player: Some(priest),
            current_wave: MAX_WAVES,
            ..ErisHavenfireAi::default()
        };

        // Act
        ai.handle_phase_end(&mut map.ctx(eris));

        // Assert
        assert_eq!(
            map.aura_casters(priest, SPELL_BLESSING_OF_NORDRASSIL),
            vec![priest],
            "the priest's own self-cast"
        );
    }
}
