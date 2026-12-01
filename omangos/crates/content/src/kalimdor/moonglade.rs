//! Moonglade: "The Nightmare Manifests" (quest 8736) — Keeper Remulos summons Eranikus the
//! Tyrant over Nighthaven; the player defends through phantasm waves until Eranikus is
//! redeemed. A two-AI raid event: `RemulosAi` directs (intro dialogue, wave summoning, the
//! Cenarion combat) and `EranikusAi` is the world-boss (flight, breath/volley combat, the
//! health-gated Tyrande escalation, and the redemption cinematic).
//!
//! Built on the creature flight subsystem (`fly_to_point`): Eranikus hovers above the
//! village (a flight move to altitude + the Dragon Hover root aura 18430) and lands for
//! combat. Faithful adaptations (documented): the intro is Remulos-driven, speaking
//! Eranikus's lines via `creature_text` (the lines play in order, by the right speaker);
//! the priestess/Tyrande healing relies on their templates, as upstream does; the defenders
//! and phantasms fight via faction auto-aggro.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/moonglade.cpp`
//! [`npc_keeper_remulosAI`], [`boss_eranikusAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, ENCOUNTER_NOT_STARTED, GoUseScript};
use world_core::world::{EscortStart, EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

use super::world_kalimdor::TYPE_OMEN;

/// The Nightmare Manifests. upstream: `QUEST_NIGHTMARE_MANIFESTS`.
const QUEST_NIGHTMARE_MANIFESTS: u32 = 8736;
/// upstream: the encounter `NPC_*`.
const NPC_ERANIKUS_TYRANT: u32 = 15_491;
const NPC_ERANIKUS_REDEEMED: u32 = 15_628;
const NPC_NIGHTMARE_PHANTASM: u32 = 15_629;
/// The monster faction a Nightmare Phantasm is given as it lands. upstream: `JustSummoned`'s
/// `summoned->setFaction(14)` (upstream notes it belongs in the DB).
const FACTION_PHANTASM: u32 = 14;
const NPC_NIGHTHAVEN_DEFENDER: u32 = 15_495;
const NPC_TYRANDE_WHISPERWIND: u32 = 15_633;
const NPC_ELUNE_PRIESTESS: u32 = 15_634;
const NPC_REMULOS: u32 = 11_832;
/// upstream: the encounter `SPELL_*`.
const SPELL_CONJURE_RIFT: u32 = 25_813;
const SPELL_DRAGON_HOVER: u32 = 18_430;
const SPELL_HEALING_TOUCH: u32 = 23_381;
const SPELL_REGROWTH: u32 = 20_665;
const SPELL_REJUVENATION: u32 = 20_664;
const SPELL_STARFIRE: u32 = 21_668;
const SPELL_ACID_BREATH: u32 = 24_839;
const SPELL_NOXIOUS_BREATH: u32 = 24_818;
const SPELL_SHADOWBOLT_VOLLEY: u32 = 25_586;
const SPELL_ERANIKUS_REDEEMED: u32 = 25_846;
/// Remulos's Cenarion combat faction. upstream: `FACTION_CENARION_CIRCLE`.
const FACTION_CENARION_CIRCLE: u32 = 996;
/// upstream: the `SAY_*` / `EMOTE_*` `script_texts` (chronological).
const SAY_REMULOS_INTRO_1: i32 = -1_000_669;
const SAY_REMULOS_INTRO_2: i32 = -1_000_670;
const SAY_REMULOS_INTRO_3: i32 = -1_000_671;
const SAY_REMULOS_INTRO_4: i32 = -1_000_672;
const SAY_REMULOS_INTRO_5: i32 = -1_000_673;
const EMOTE_SUMMON_ERANIKUS: i32 = -1_000_674;
const SAY_ERANIKUS_SPAWN: i32 = -1_000_675;
const SAY_REMULOS_TAUNT_1: i32 = -1_000_676;
const EMOTE_ERANIKUS_LAUGH: i32 = -1_000_677;
const SAY_ERANIKUS_TAUNT_2: i32 = -1_000_678;
const SAY_REMULOS_TAUNT_3: i32 = -1_000_679;
const SAY_ERANIKUS_TAUNT_4: i32 = -1_000_680;
const EMOTE_ERANIKUS_ATTACK: i32 = -1_000_681;
const SAY_REMULOS_DEFEND_1: i32 = -1_000_682;
const SAY_REMULOS_DEFEND_2: i32 = -1_000_683;
const SAY_ERANIKUS_SHADOWS: i32 = -1_000_684;
const SAY_REMULOS_DEFEND_3: i32 = -1_000_685;
const SAY_ERANIKUS_ATTACK_1: i32 = -1_000_686;
const SAY_ERANIKUS_ATTACK_2: i32 = -1_000_687;
const SAY_ERANIKUS_ATTACK_3: i32 = -1_000_688;
const SAY_ERANIKUS_KILL: i32 = -1_000_706;
const SAY_TYRANDE_APPEAR: i32 = -1_000_689;
const SAY_TYRANDE_HEAL: i32 = -1_000_690;
const SAY_TYRANDE_FORGIVEN_2: i32 = -1_000_692;
const SAY_TYRANDE_FORGIVEN_3: i32 = -1_000_693;
const SAY_ERANIKUS_DEFEAT_1: i32 = -1_000_694;
const SAY_ERANIKUS_DEFEAT_2: i32 = -1_000_695;
const SAY_ERANIKUS_DEFEAT_3: i32 = -1_000_696;
const EMOTE_ERANIKUS_REDEEM: i32 = -1_000_697;
const EMOTE_TYRANDE_KNEEL: i32 = -1_000_698;
const SAY_TYRANDE_REDEEMED: i32 = -1_000_699;
const SAY_REDEEMED_1: i32 = -1_000_700;
const SAY_REDEEMED_2: i32 = -1_000_701;
const SAY_REDEEMED_3: i32 = -1_000_702;
const SAY_REDEEMED_4: i32 = -1_000_703;
const SAY_REMULOS_OUTRO_1: i32 = -1_000_704;
const SAY_REMULOS_OUTRO_2: i32 = -1_000_705;
/// upstream: `eranikusLocations` [0] spawn / [1] flight / [2] combat / [3] redeemed.
const ERANIKUS_SPAWN: (f32, f32, f32, f32) = (7881.72, -2651.23, 493.29, 0.40);
const ERANIKUS_FLIGHT: (f32, f32, f32) = (7929.86, -2574.88, 505.35);
const ERANIKUS_COMBAT: (f32, f32, f32) = (7912.98, -2568.99, 488.71);
const ERANIKUS_REDEEMED: (f32, f32, f32) = (7906.57, -2565.63, 488.39);
/// upstream: `tyrandeLocations` [0] spawn / [1] heal / [2] before Eranikus.
const TYRANDE_SPAWN: (f32, f32, f32, f32) = (7948.89, -2575.58, 490.05, 3.03);
const TYRANDE_HEAL: (f32, f32, f32) = (7888.32, -2566.25, 487.02);
const TYRANDE_ABSOLUTION: (f32, f32, f32) = (7901.83, -2565.24, 488.04);
/// Tyrande's and the priestesses' move-point ids. upstream: `POINT_ID_TYRANDE_HEAL` /
/// `POINT_ID_TYRANDE_ABSOLUTION`.
const POINT_TYRANDE_HEAL: u32 = 0;
const POINT_TYRANDE_ABSOLUTION: u32 = 1;
/// How long Tyrande stands at her healing spot before moving up to Eranikus. upstream:
/// `m_tyrandeMoveTimer = 5 * IN_MILLISECONDS`.
const TYRANDE_MOVE_MS: u32 = 5_000;
/// The mount Tyrande and the priestesses ride in on. upstream: `PRIESTESS_MOUNT_ID`.
const PRIESTESS_MOUNT_ID: u32 = 9_695;
/// Tyrande's channel on Eranikus and her line as she begins it. upstream:
/// `SPELL_ARCANE_CHANNELING` / `SAY_TYRANDE_FORGIVEN_1`.
const SPELL_ARCANE_CHANNELING: u32 = 23_017;
const SAY_TYRANDE_FORGIVEN_1: i32 = -1_000_691;
/// Tyrande lingers this long after the redemption before she leaves. upstream:
/// `tyrande->ForcedDespawn(9 * IN_MILLISECONDS)`.
const TYRANDE_OUTRO_DESPAWN_MS: u32 = 9_000;
/// Eranikus' parting bow. upstream: `EMOTE_ONESHOT_BOW`.
const EMOTE_ONESHOT_BOW: u32 = 2;
/// upstream: the shade + defender spawn centres.
const SHADE_INSIDE: [(f32, f32, f32); 3] = [
    (7832.78, -2604.57, 489.29),
    (7826.68, -2538.46, 489.30),
    (7811.48, -2573.20, 488.49),
];
const SHADE_OUTSIDE: (f32, f32, f32) = (7888.32, -2566.25, 487.02);
const DEFENDER_SPAWNS: [(f32, f32, f32); 2] =
    [(7868.226, -2556.95, 487.07), (7867.39, -2578.96, 486.95)];
/// upstream: `POINT_ID_ERANIKUS_FLIGHT/COMBAT/REDEEMED`.
const POINT_FLIGHT: u32 = 1;
const POINT_COMBAT: u32 = 2;
const POINT_REDEEMED: u32 = 3;
/// upstream: `MAX_SHADOWS` / `MAX_SUMMON_TURNS` / `MAX_PRIESTESS`.
const MAX_SHADOWS: u8 = 3;
const MAX_SUMMON_TURNS: u8 = 10;
const MAX_PRIESTESS: u8 = 7;
/// The Nighthaven Defenders Remulos keeps patrolling the village. upstream: `MAX_DEFENDERS`.
const MAX_DEFENDERS: u8 = 10;
/// upstream: the long wave despawns (`3 * MINUTE`) and the timed summons.
const WAVE_DESPAWN_MS: u32 = 3 * 60 * 1000;
/// `UNIT_STAND_STATE_DEAD` / `_KNEEL` / `_STAND`. upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;
const STAND_STATE_KNEEL: u8 = 8;
const STAND_STATE_STAND: u8 = 0;
/// `UNIT_FLAG_IMMUNE_TO_NPC | _TO_PLAYER`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;

/// Cross-AI notify codes. Remulos → Eranikus and Eranikus → Remulos.
const NOTIFY_ERANIKUS_FLY_UP: u32 = 1;
const NOTIFY_ERANIKUS_LAND: u32 = 2;
const NOTIFY_REMULOS_OUTRO: u32 = 3;

/// A random point within `radius` of a centre. upstream: `GetRandomPoint`.
fn jitter(centre: (f32, f32, f32), radius: f32) -> (f32, f32, f32, f32) {
    let mut rng = rand::rng();
    let angle = rng.random_range(0.0..std::f32::consts::TAU);
    let r: f32 = rng.random_range(0.0..radius);
    (
        centre.0 + r * angle.cos(),
        centre.1 + r * angle.sin(),
        centre.2,
        0.0,
    )
}

// ───────────────────────────── npc_keeper_remulos ─────────────────────────────

/// One intro step. `(speaker_is_eranikus, text, action, delay_ms)`.
struct IntroStep {
    eranikus_speaks: bool,
    text: i32,
    action: IntroAction,
    delay_ms: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IntroAction {
    None,
    ConjureRift,
    SummonEmote,
    FlyEranikus,
    StartWaves,
}

const fn intro(eranikus_speaks: bool, text: i32, action: IntroAction, delay_ms: u32) -> IntroStep {
    IntroStep {
        eranikus_speaks,
        text,
        action,
        delay_ms,
    }
}

/// The intro ladder. upstream: `aIntroDialogue`, flattened (the wp15–18 walk between the
/// flight and the defend lines is cosmetic positioning, folded out — the lines play in
/// order and Eranikus still flies up at the right beat).
const INTRO: &[IntroStep] = &[
    intro(false, SAY_REMULOS_INTRO_3, IntroAction::None, 14_000),
    intro(false, SAY_REMULOS_INTRO_4, IntroAction::None, 12_000),
    intro(false, SAY_REMULOS_INTRO_5, IntroAction::ConjureRift, 13_000),
    intro(true, SAY_ERANIKUS_SPAWN, IntroAction::SummonEmote, 11_000),
    intro(false, SAY_REMULOS_TAUNT_1, IntroAction::None, 5000),
    intro(true, EMOTE_ERANIKUS_LAUGH, IntroAction::None, 3000),
    intro(true, SAY_ERANIKUS_TAUNT_2, IntroAction::None, 10_000),
    intro(false, SAY_REMULOS_TAUNT_3, IntroAction::None, 12_000),
    intro(true, SAY_ERANIKUS_TAUNT_4, IntroAction::None, 6000),
    intro(true, EMOTE_ERANIKUS_ATTACK, IntroAction::FlyEranikus, 7000),
    intro(false, SAY_REMULOS_DEFEND_1, IntroAction::None, 6000),
    intro(false, SAY_REMULOS_DEFEND_2, IntroAction::None, 4000),
    intro(true, SAY_ERANIKUS_SHADOWS, IntroAction::None, 4000),
    intro(false, SAY_REMULOS_DEFEND_3, IntroAction::StartWaves, 0),
];

/// upstream: `npc_keeper_remulosAI` — the event director.
#[derive(Default)]
pub struct RemulosAi {
    eranikus: Option<ObjectGuid>,
    /// The intro ladder position (0 = idle, else index+1 into `INTRO`).
    intro: usize,
    step_ms: u32,
    /// Wave summoning: a turn counter and its cadence. upstream: `m_summonCount`/timers.
    wave_count: u8,
    wave_ms: u32,
    first_wave: bool,
    /// Combat ability timers. upstream: `m_healTimer`/`m_starfireTimer`.
    heal_ms: u32,
    starfire_ms: u32,
    /// The outro send-off after the redemption. upstream: `m_outroTimer`/`m_outroPhase`.
    outro: u32,
    outro_ms: u32,
    /// The Nighthaven Defenders standing: every one summoned, until it dies or despawns. Never
    /// cleared by a reset, as upstream's list is not. upstream: `m_defendersList`.
    defenders: Vec<ObjectGuid>,
}

impl RemulosAi {
    /// Summons one Nighthaven Defender within 3 yd of spawn point `index % 2` and lists it at
    /// once, so a top-up in the same pass counts it. upstream: `GetRandomPoint(defendersLocations
    /// [i % 2], 3.0f)` + `SummonCreature(NPC_NIGHTHAVEN_DEFENDER, …)`, with `JustSummoned`'s
    /// `m_defendersList.push_back` (synchronous upstream).
    fn summon_defender(&mut self, ctx: &mut ScriptCtx<'_>, index: usize, spawn: TempSpawn) {
        let Some(&centre) = DEFENDER_SPAWNS.get(index % DEFENDER_SPAWNS.len()) else {
            return;
        };
        let defender = ctx.summon_at(
            NPC_NIGHTHAVEN_DEFENDER,
            jitter(centre, 3.0),
            spawn,
            None,
            None,
        );
        self.defenders.push(defender);
    }

    /// One wave of shades + a defender top-up. upstream: the `m_shadesummonTimer` block.
    fn summon_wave(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.first_wave {
            for &c in &SHADE_INSIDE {
                ctx.summon_at(
                    NPC_NIGHTMARE_PHANTASM,
                    (c.0, c.1, c.2, 0.0),
                    TempSpawn::dead(),
                    None,
                    None,
                );
            }
            // All ten, alternating between the two spawn points.
            for i in 0..usize::from(MAX_DEFENDERS) {
                self.summon_defender(ctx, i, TempSpawn::timed_ooc_or_dead(WAVE_DESPAWN_MS));
            }
            if let Some(eranikus) = self.eranikus {
                ctx.creature_text(eranikus, SAY_ERANIKUS_ATTACK_1, None);
            }
            self.first_wave = false;
            self.wave_count += 1;
        }
        if self.wave_count < MAX_SUMMON_TURNS {
            let centre = if rand::rng().random_range(0..10) < 7 {
                SHADE_OUTSIDE
            } else {
                SHADE_INSIDE[0]
            };
            for _ in 0..MAX_SHADOWS {
                ctx.summon_at(
                    NPC_NIGHTMARE_PHANTASM,
                    jitter(centre, 10.0),
                    TempSpawn::timed_ooc_or_dead(WAVE_DESPAWN_MS),
                    None,
                    None,
                );
            }
            // Replace the defenders that died, and only those; these despawn on death alone.
            // upstream: `for (uint32 i = 0; i < MAX_DEFENDERS - m_defendersList.size(); ++i)`
            // (`TEMPSPAWN_DEAD_DESPAWN`).
            let missing = usize::from(MAX_DEFENDERS).saturating_sub(self.defenders.len());
            for i in 0..missing {
                self.summon_defender(ctx, i, TempSpawn::dead());
            }
            self.wave_count += 1;
            self.wave_ms = rand::rng().random_range(20_000..=30_000);
        } else {
            // The last wave is up: land Eranikus for the fight.
            self.wave_ms = 0;
            if let Some(eranikus) = self.eranikus {
                ctx.notify(eranikus, NOTIFY_ERANIKUS_LAND);
            }
        }
    }
}

impl CreatureScript for RemulosAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Every reset during the escort is a no-op: Eranikus' redemption evades Remulos out of
        // combat mid-event, and an unguarded reset there would drop the Eranikus guid and the
        // outro ladder he is about to speak. upstream:
        // `if (!HasEscortState(STATE_ESCORT_ESCORTING))` around the whole of `Reset()`.
        if ctx.is_escorting() {
            return;
        }
        self.eranikus = None;
        self.intro = 0;
        self.wave_count = 0;
        self.wave_ms = 0;
        self.first_wave = true;
        self.heal_ms = 10_000;
        self.starfire_ms = 25_000;
        self.outro = 0;
        self.outro_ms = 0;
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: `escortAI->Start(true, player, quest)` — Remulos runs.
        if quest == QUEST_NIGHTMARE_MANIFESTS {
            ctx.start_escort_with(Some(player), quest, 0, EscortStart::RUN);
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        match entry {
            NPC_ERANIKUS_TYRANT => self.eranikus = Some(summon),
            // A Nightmare Phantasm turns hostile and goes straight for Remulos.
            // upstream: `JustSummoned`'s `NPC_NIGHTMARE_PHANTASM` arm — `setFaction(14)` then
            // `AI()->AttackStart(m_creature)`.
            NPC_NIGHTMARE_PHANTASM => {
                let me = ctx.me();
                ctx.set_creature_faction(summon, FACTION_PHANTASM);
                ctx.start_attack(summon, me);
            }
            // A defender runs its patrol route from the moment it lands.
            // upstream: `JustSummoned`'s `NPC_NIGHTHAVEN_DEFENDER` arm — `push_back`,
            // `SetWalk(false)`, `MoveWaypoint(0)`.
            NPC_NIGHTHAVEN_DEFENDER => {
                if !self.defenders.contains(&summon) {
                    self.defenders.push(summon);
                }
                ctx.resume_waypoints(summon);
            }
            _ => {}
        }
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: `SummonedCreatureJustDied` — `m_defendersList.remove(guid)`.
        if entry == NPC_NIGHTHAVEN_DEFENDER {
            self.defenders.retain(|&defender| defender != summon);
        }
    }

    fn on_summon_despawn(&mut self, _ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // A first-wave defender that despawned alive (its 3-minute out-of-combat timer ran out)
        // leaves the list too, so the next wave's top-up replaces it. Upstream drops only the dead
        // and keeps the stale guid; fixed here, see UPSTREAM_BUGS.md (Remulos never replaces a
        // defender that despawned alive).
        // upstream: classic/src/game/AI/ScriptDevAI/scripts/kalimdor/moonglade.cpp
        // `npc_keeper_remulosAI::SummonedCreatureJustDied` (:236-240)
        if entry == NPC_NIGHTHAVEN_DEFENDER {
            self.defenders.retain(|&defender| defender != summon);
        }
    }

    fn summoned_just_reached_home(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        entry: u32,
    ) {
        // A defender home from a fight goes back on its route.
        // upstream: `SummonedJustReachedHome` — `MoveWaypoint(0)`.
        if entry == NPC_NIGHTHAVEN_DEFENDER {
            ctx.resume_waypoints(summon);
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // Eranikus is redeemed: reward, clean up, and start the outro. upstream: DoHandleOutro.
        if event == NOTIFY_REMULOS_OUTRO {
            if let Some(player) = ctx.escort_player() {
                ctx.complete_quest_event(player, QUEST_NIGHTMARE_MANIFESTS);
            }
            // Only the defenders: Eranikus despawns himself after his last line, and the
            // phantasms run out their own despawn timers. upstream: `DoDespawnSummoned` over
            // `m_defendersList` (`ForcedDespawn()`).
            for defender in &self.defenders {
                ctx.despawn_creature_after(*defender, 0);
            }
            self.outro = 1;
            self.outro_ms = 3000;
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        match point_id {
            1 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_REMULOS_INTRO_1, Some(player));
                }
            }
            2 => ctx.script_text(SAY_REMULOS_INTRO_2, None),
            14 => {
                // Reached the grove: pause and run the summoning ritual.
                ctx.set_escort_paused(true);
                self.intro = 1;
                self.step_ms = 1;
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The intro ritual ladder.
        if self.intro != 0 {
            if self.step_ms > diff {
                self.step_ms -= diff;
            } else if let Some(s) = INTRO.get(self.intro - 1) {
                if s.eranikus_speaks {
                    if let Some(eranikus) = self.eranikus {
                        ctx.creature_text(eranikus, s.text, None);
                    }
                } else {
                    ctx.script_text(s.text, None);
                }
                match s.action {
                    IntroAction::ConjureRift => {
                        let me = ctx.me();
                        ctx.cast(me, SPELL_CONJURE_RIFT);
                        self.eranikus = Some(ctx.summon_at(
                            NPC_ERANIKUS_TYRANT,
                            ERANIKUS_SPAWN,
                            TempSpawn::dead(),
                            None,
                            None,
                        ));
                    }
                    IntroAction::SummonEmote => {
                        if let Some(eranikus) = self.eranikus {
                            ctx.creature_text(eranikus, EMOTE_SUMMON_ERANIKUS, None);
                        }
                    }
                    IntroAction::FlyEranikus => {
                        if let Some(eranikus) = self.eranikus {
                            ctx.notify(eranikus, NOTIFY_ERANIKUS_FLY_UP);
                        }
                    }
                    IntroAction::StartWaves => {
                        ctx.set_faction_temporary(
                            FACTION_CENARION_CIRCLE,
                            TEMPFACTION_RESTORE_RESPAWN,
                        );
                        self.wave_ms = 5000;
                    }
                    IntroAction::None => {}
                }
                self.step_ms = s.delay_ms;
                self.intro += 1;
            } else {
                self.intro = 0;
            }
        }
        // Wave summoning.
        if self.wave_ms != 0 {
            if self.wave_ms <= diff {
                self.summon_wave(ctx);
            } else {
                self.wave_ms -= diff;
            }
        }
        // The outro send-off.
        if self.outro != 0 {
            if self.outro_ms <= diff {
                if self.outro == 1 {
                    ctx.script_text(SAY_REMULOS_OUTRO_1, None);
                    self.outro = 2;
                    self.outro_ms = 3000;
                } else {
                    ctx.script_text(SAY_REMULOS_OUTRO_2, None);
                    ctx.despawn_after(3000);
                    self.outro = 0;
                }
            } else {
                self.outro_ms -= diff;
            }
        }
        // Cenarion combat support while fighting the waves. upstream: heal + starfire.
        if ctx.victim().is_none() {
            return;
        }
        if self.heal_ms <= diff {
            if let Some(target) = ctx.lowest_hp_friendly(60.0) {
                let spell = match rand::rng().random_range(0..3) {
                    0 => SPELL_HEALING_TOUCH,
                    1 => SPELL_REJUVENATION,
                    _ => SPELL_REGROWTH,
                };
                ctx.cast(target, spell);
            }
            self.heal_ms = 10_000;
        } else {
            self.heal_ms -= diff;
        }
        if self.starfire_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_STARFIRE)
            {
                self.starfire_ms = 20_000;
            }
        } else {
            self.starfire_ms -= diff;
        }
    }
}

// ───────────────────────────── boss_eranikus ─────────────────────────────

/// The health fraction below which an Eranikus evade redeems him instead of unwinding the event
/// (`health_pct` is 0.0–1.0). upstream: `EnterEvadeMode`'s `GetHealthPercent() < 20.0f`.
const ERANIKUS_REDEEM_PCT: f32 = 0.20;

/// Which arm of Eranikus's evade override runs: `true` redeems him (Tyrande's absolution completes),
/// `false` unwinds the whole event (he and every summon force-despawn). Strictly below the
/// threshold — an evade with Eranikus sitting on exactly a fifth of his pool unwinds the event.
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/moonglade.cpp`
/// `boss_eranikusAI::EnterEvadeMode`'s `m_creature->GetHealthPercent() < 20.0f`.
fn eranikus_evade_redeems(health_pct: f32) -> bool {
    health_pct < ERANIKUS_REDEEM_PCT
}

/// upstream: `boss_eranikusAI` — the world boss: flight, breath/volley combat, the
/// health-gated Tyrande/priestess escalation, and the redemption cinematic.
pub struct EranikusAi {
    acid_ms: u32,
    noxious_ms: u32,
    volley_ms: u32,
    /// The next health threshold that fires an escalation. upstream: `m_healthCheck`.
    health_check: u8,
    /// The redemption event position (0 = not running). upstream: `m_eventPhase`+`m_eventTimer`.
    event: u32,
    event_ms: u32,
    landed: bool,
    tyrande: Option<ObjectGuid>,
    remulos: Option<ObjectGuid>,
    /// The Priestesses of Elune summoned at 35%. Tracked separately from the rest of his summons
    /// because the redemption despawns only these and leaves Tyrande standing for the cinematic.
    /// upstream: `m_priestessList` / `DoDespawnSummoned`.
    priestesses: Vec<ObjectGuid>,
    /// Counts down Tyrande's wait at her healing spot before she moves up to Eranikus (0 = idle).
    /// upstream: `m_tyrandeMoveTimer`.
    tyrande_move_ms: u32,
}

impl Default for EranikusAi {
    fn default() -> Self {
        Self {
            acid_ms: 10_000,
            noxious_ms: 3000,
            volley_ms: 5000,
            health_check: 85,
            event: 0,
            event_ms: 0,
            landed: false,
            tyrande: None,
            remulos: None,
            priestesses: Vec::new(),
            tyrande_move_ms: 0,
        }
    }
}

impl CreatureScript for EranikusAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Once he is redeemed the cinematic owns him: upstream's `EnterEvadeMode` override returns
        // without ever chaining to `CreatureAI::EnterEvadeMode`, so no `Reset()` runs on that arm and
        // the event ladder keeps its state. The engine always resets after `on_evade`, so the guard
        // lives here — the same shape as Remulos's `if (!HasEscortState(STATE_ESCORT_ESCORTING))`.
        // upstream: `boss_eranikusAI::EnterEvadeMode`'s redemption arm (no base call).
        if self.event != 0 {
            return;
        }
        *self = Self::default();
        // Spawn hovering, untouchable, rooted in place. upstream: JustSummoned + Dragon Hover.
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
        let me = ctx.me();
        ctx.cast(me, SPELL_DRAGON_HOVER);
        self.remulos = ctx.nearest_creature(NPC_REMULOS, 100.0);
    }

    /// upstream: `boss_eranikusAI::EnterEvadeMode` — an evade below 20% health redeems him; any
    /// other evade unwinds the whole event.
    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        if eranikus_evade_redeems(ctx.health_pct()) {
            self.redeem(ctx);
        } else {
            // A wipe or a leash with fight left in him: upstream force-despawns Eranikus, the
            // priestesses and Tyrande rather than letting the summons linger through a home reset
            // ("there may be a core issue related to the reached home function for summoned
            // creatures so we are cleaning things up here"). `despawn_summons` covers both the
            // priestess list and Tyrande — every temp summon Eranikus made.
            self.priestesses.clear();
            self.tyrande = None;
            ctx.despawn_summons();
            ctx.despawn();
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        match event {
            NOTIFY_ERANIKUS_FLY_UP => {
                // Rise off the rift and hover above the village.
                ctx.remove_aura(SPELL_DRAGON_HOVER);
                ctx.fly_to_point(
                    ERANIKUS_FLIGHT.0,
                    ERANIKUS_FLIGHT.1,
                    ERANIKUS_FLIGHT.2,
                    POINT_FLIGHT,
                );
            }
            NOTIFY_ERANIKUS_LAND => {
                ctx.fly_to_point(
                    ERANIKUS_COMBAT.0,
                    ERANIKUS_COMBAT.1,
                    ERANIKUS_COMBAT.2,
                    POINT_COMBAT,
                );
            }
            _ => {}
        }
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, _move_type: u32, point_id: u32) {
        match point_id {
            POINT_COMBAT => {
                // Landed: become attackable and open the fight. upstream: MovementInform(COMBAT).
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
                ctx.script_text(SAY_ERANIKUS_ATTACK_2, None);
                self.landed = true;
                if let Some(player) = ctx.random_attacker().or(self.remulos) {
                    ctx.attack(player);
                }
            }
            POINT_REDEEMED => {
                // Arrived at Tyrande: resume the parked redemption ladder at phase 5.
                ctx.script_text(SAY_REDEEMED_1, None);
                self.event_ms = 11_000;
            }
            _ => {}
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        match entry {
            // Tyrande runs for her healing spot (the fighting one rides in mounted). upstream:
            // `JustSummoned` — `m_tyrandeGuid = …`, `SetWalk(false)`,
            // `MovePoint(POINT_ID_TYRANDE_HEAL, tyrandeLocations[1])`; the 50% summon's
            // `Mount(PRIESTESS_MOUNT_ID)`.
            NPC_TYRANDE_WHISPERWIND => {
                if self.tyrande == Some(summon) {
                    ctx.set_creature_mount(summon, PRIESTESS_MOUNT_ID);
                }
                self.tyrande = Some(summon);
                ctx.set_creature_walk(summon, false);
                let (x, y, z) = TYRANDE_HEAL;
                ctx.move_summon_to(summon, x, y, z, POINT_TYRANDE_HEAL);
            }
            // Each priestess rides in to a spot near the healing point. upstream: `JustSummoned` —
            // `m_priestessList.push_back`, `SetWalk(false)`, `MovePoint(POINT_ID_TYRANDE_HEAL,
            // GetRandomPoint(tyrandeLocations[1], 10.0f))`; `DoSummonHealers`'s `Mount`.
            NPC_ELUNE_PRIESTESS => {
                if !self.priestesses.contains(&summon) {
                    self.priestesses.push(summon);
                }
                ctx.set_creature_mount(summon, PRIESTESS_MOUNT_ID);
                ctx.set_creature_walk(summon, false);
                let (x, y, z, _) = jitter(TYRANDE_HEAL, 10.0);
                ctx.move_summon_to(summon, x, y, z, POINT_TYRANDE_HEAL);
            }
            _ => {}
        }
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point_id: u32,
    ) {
        let entry = summon.entry();
        match point_id {
            // Tyrande at the healing spot: her line, off her mount, and five seconds to wait.
            // upstream: `SummonedMovementInform` (`POINT_ID_TYRANDE_HEAL`, Tyrande).
            POINT_TYRANDE_HEAL if entry == NPC_TYRANDE_WHISPERWIND => {
                ctx.creature_text(summon, SAY_TYRANDE_HEAL, None);
                ctx.set_creature_mount(summon, 0);
                self.tyrande_move_ms = TYRANDE_MOVE_MS;
            }
            // A priestess arrives: off her mount and into the fight (to be in combat for her Mass
            // Heal). upstream: `SummonedMovementInform` (`POINT_ID_TYRANDE_HEAL`, priestess) —
            // `Unmount()` + `AttackStart(m_creature)`.
            POINT_TYRANDE_HEAL if entry == NPC_ELUNE_PRIESTESS => {
                ctx.set_creature_mount(summon, 0);
                let me = ctx.me();
                ctx.start_attack(summon, me);
            }
            // Tyrande before Eranikus: she begins the channel. upstream: `SummonedMovementInform`
            // (`POINT_ID_TYRANDE_ABSOLUTION`) — `CastSpell(SPELL_ARCANE_CHANNELING)` +
            // `SAY_TYRANDE_FORGIVEN_1`.
            POINT_TYRANDE_ABSOLUTION if entry == NPC_TYRANDE_WHISPERWIND => {
                ctx.creature_cast(summon, summon, SPELL_ARCANE_CHANNELING);
                ctx.creature_text(summon, SAY_TYRANDE_FORGIVEN_1, None);
            }
            _ => {}
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // The redemption replaces death; a real death just cleans up.
        ctx.despawn_summons();
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        ctx.script_text(SAY_ERANIKUS_KILL, None);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The redemption event sequence. upstream: the m_eventTimer ladder.
        if self.event != 0 {
            if self.event_ms > diff {
                self.event_ms -= diff;
            } else {
                self.run_event(ctx);
            }
            return;
        }
        if !self.landed || ctx.victim().is_none() {
            return;
        }
        // Tyrande's wait at the healing spot runs out: she moves up to Eranikus. upstream: the
        // `m_tyrandeMoveTimer` block — `MovePoint(POINT_ID_TYRANDE_ABSOLUTION, tyrandeLocations[2])`.
        if self.tyrande_move_ms != 0 {
            if self.tyrande_move_ms <= diff {
                self.tyrande_move_ms = 0;
                if let Some(t) = self.tyrande {
                    let (x, y, z) = TYRANDE_ABSOLUTION;
                    ctx.move_summon_to(t, x, y, z, POINT_TYRANDE_ABSOLUTION);
                }
            } else {
                self.tyrande_move_ms -= diff;
            }
        }
        // Health-gated escalation. upstream: the m_healthCheck switch.
        self.check_health(ctx);
        // Combat breaths + volley.
        let me = ctx.me();
        if self.acid_ms <= diff {
            if ctx.cast(me, SPELL_ACID_BREATH) {
                self.acid_ms = 15_000;
            }
        } else {
            self.acid_ms -= diff;
        }
        if self.noxious_ms <= diff {
            if ctx.cast(me, SPELL_NOXIOUS_BREATH) {
                self.noxious_ms = 30_000;
            }
        } else {
            self.noxious_ms -= diff;
        }
        if self.volley_ms <= diff {
            if ctx.cast(me, SPELL_SHADOWBOLT_VOLLEY) {
                self.volley_ms = 25_000;
            }
        } else {
            self.volley_ms -= diff;
        }
    }
}

impl EranikusAi {
    /// Tyrande's absolution lands: the fight stops, the priestesses withdraw, Remulos breaks off,
    /// and Eranikus becomes the Redeemed. Idempotent on the summon lists so the ladder step and a
    /// concurrent evade cannot double-despawn.
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/moonglade.cpp`
    /// `boss_eranikusAI::EnterEvadeMode`'s `GetHealthPercent() < 20.0f` arm.
    fn redeem(&mut self, ctx: &mut ScriptCtx<'_>) {
        // The arm runs the sweep itself because it is reached two ways: from the evade hook (where
        // the engine has already swept) and straight from the health ladder at 20%, which never
        // touches the engine's evade. Upstream has the same shape — its `EnterEvadeMode` override
        // never chains to the base, so the call here IS the sweep on both paths.
        // upstream: `m_creature->RemoveAllAurasOnEvade()`.
        ctx.remove_all_auras_on_evade();
        ctx.stop_combat();
        // `LoadCreatureAddon(true)` follows in upstream; both Eranikus entries (15491 tyrant,
        // 15628 redeemed) are absent from `creature_template_addon` and he is a temp summon with
        // no `creature_addon` row, so `GetCreatureAddon()` returns null and the call is a no-op —
        // a data-block, not a gap. `SetLootRecipient(nullptr)` likewise has nothing to clear: this
        // port has no loot-recipient tagging, and the redemption arm never lets him die anyway.
        //
        // Remulos breaks off too and stops summoning shades. upstream re-reads him from the world
        // here (`GetClosestCreatureWithEntry(NPC_REMULOS, 50.0f)`); the port already holds the guid
        // from its own spawn scan. Sending him home is safe despite his spawn point sitting 350
        // yards north: evade home is the leash anchor — where he engaged — which is the grove.
        if self.remulos.is_none() {
            self.remulos = ctx.nearest_creature(NPC_REMULOS, 100.0);
        }
        if let Some(remulos) = self.remulos {
            ctx.evade_creature_home(remulos);
        }
        // Only the priestesses leave — Tyrande stays for the redemption cinematic.
        // upstream: `DoDespawnSummoned` over `m_priestessList`.
        for priestess in std::mem::take(&mut self.priestesses) {
            ctx.despawn_creature_after(priestess, 0);
        }
        ctx.morph(NPC_ERANIKUS_REDEEMED);
        self.health_check = 0;
        self.event = 1;
        self.event_ms = 5000;
    }

    /// The health-threshold escalation. upstream: the `m_healthCheck` switch.
    fn check_health(&mut self, ctx: &mut ScriptCtx<'_>) {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "health pct is 0..100"
        )]
        let hp = (ctx.health_pct() * 100.0) as u8;
        if hp >= self.health_check {
            return;
        }
        match self.health_check {
            85 => {
                ctx.script_text(SAY_ERANIKUS_ATTACK_3, None);
                // Tyrande yells from afar (a 1s flavour summon). upstream: the 85% check.
                let t = ctx.summon_at(
                    NPC_TYRANDE_WHISPERWIND,
                    TYRANDE_SPAWN,
                    TempSpawn::timed(1000),
                    None,
                    None,
                );
                ctx.creature_text(t, SAY_TYRANDE_APPEAR, None);
                self.health_check = 75;
            }
            75 => {
                ctx.script_text(SAY_ERANIKUS_ATTACK_3, None);
                self.health_check = 50;
            }
            50 => {
                // Tyrande joins for real, riding in (mounted as she lands, `on_summoned`); her line
                // waits for her arrival at the healing spot. upstream: the 50% check's
                // `SummonCreature(…, TEMPSPAWN_CORPSE_DESPAWN, 0)` + `Mount(PRIESTESS_MOUNT_ID)`.
                self.tyrande = Some(ctx.summon_at(
                    NPC_TYRANDE_WHISPERWIND,
                    TYRANDE_SPAWN,
                    TempSpawn::corpse(),
                    None,
                    None,
                ));
                self.health_check = 35;
            }
            35 => {
                // The Priestesses of Elune ride in to heal; they join the fight once they reach the
                // healing spot (`summoned_movement_inform`). upstream: DoSummonHealers.
                for _ in 0..MAX_PRIESTESS {
                    let priestess = ctx.summon_at(
                        NPC_ELUNE_PRIESTESS,
                        jitter((TYRANDE_SPAWN.0, TYRANDE_SPAWN.1, TYRANDE_SPAWN.2), 10.0),
                        TempSpawn::corpse(),
                        None,
                        None,
                    );
                    // upstream: `JustSummoned` pushes each priestess onto `m_priestessList`.
                    self.priestesses.push(priestess);
                }
                ctx.script_text(SAY_ERANIKUS_DEFEAT_1, None);
                self.health_check = 31;
            }
            31 => {
                if let Some(t) = self.tyrande {
                    ctx.creature_text(t, SAY_TYRANDE_FORGIVEN_2, None);
                }
                self.health_check = 27;
            }
            27 => {
                if let Some(t) = self.tyrande {
                    ctx.creature_text(t, SAY_TYRANDE_FORGIVEN_3, None);
                }
                self.health_check = 25;
            }
            25 => {
                ctx.script_text(SAY_ERANIKUS_DEFEAT_2, None);
                self.health_check = 20;
            }
            _ => {
                // Redeemed: yell, then run the evade override's redemption arm.
                // upstream: `DoScriptText(SAY_ERANIKUS_DEFEAT_3); m_creature->AI()->EnterEvadeMode();`
                ctx.script_text(SAY_ERANIKUS_DEFEAT_3, None);
                self.redeem(ctx);
            }
        }
    }

    /// One redemption-event step. upstream: the boss `m_eventPhase` switch.
    fn run_event(&mut self, ctx: &mut ScriptCtx<'_>) {
        match self.event {
            1 => {
                // upstream: Tyrande stops her channel and kneels, and Remulos turns to Eranikus —
                // `InterruptNonMeleeSpells(false)` + `SetStandState(KNEEL)` + `EMOTE_TYRANDE_KNEEL`,
                // `remulos->SetFacingToObject(m_creature)`.
                if let Some(t) = self.tyrande {
                    ctx.interrupt_creature_spells(t);
                    ctx.set_creature_stand_state(t, STAND_STATE_KNEEL);
                    ctx.creature_text(t, EMOTE_TYRANDE_KNEEL, None);
                }
                if let Some(remulos) = self.remulos {
                    let me = ctx.me();
                    ctx.set_creature_facing_to(remulos, me);
                }
                ctx.script_text(EMOTE_ERANIKUS_REDEEM, None);
                ctx.set_stand_state(STAND_STATE_DEAD);
                self.event = 2;
                self.event_ms = 5000;
            }
            2 => {
                if let Some(t) = self.tyrande {
                    ctx.creature_text(t, SAY_TYRANDE_REDEEMED, None);
                }
                self.event = 3;
                self.event_ms = 6000;
            }
            3 => {
                let me = ctx.me();
                ctx.cast(me, SPELL_ERANIKUS_REDEEMED);
                self.event = 4;
                self.event_ms = 5000;
            }
            4 => {
                // Walk up to Tyrande, then park until the arrival fires. `on_movement_inform`
                // (POINT_REDEEMED) speaks SAY_REDEEMED_1 and re-arms the timer to resume at 5.
                // upstream: `SetStandState(STAND)` + `SetWalk(true)` + `MovePoint(…REDEEMED…)`.
                ctx.set_stand_state(STAND_STATE_STAND);
                ctx.set_walk(true);
                ctx.move_to_point(
                    ERANIKUS_REDEEMED.0,
                    ERANIKUS_REDEEMED.1,
                    ERANIKUS_REDEEMED.2,
                    POINT_REDEEMED,
                );
                self.event = 5;
                self.event_ms = u32::MAX; // parked: the move arrival re-arms this
            }
            5 => {
                ctx.script_text(SAY_REDEEMED_2, None);
                self.event = 6;
                self.event_ms = 11_000;
            }
            6 => {
                ctx.script_text(SAY_REDEEMED_3, None);
                self.event = 7;
                self.event_ms = 13_000;
            }
            7 => {
                ctx.script_text(SAY_REDEEMED_4, None);
                self.event = 8;
                self.event_ms = 7000;
            }
            _ => {
                // Hand the outro to Remulos, bow, despawn; Tyrande leaves nine seconds on.
                // upstream: the last phase — `tyrande->SetStandState(STAND)` +
                // `tyrande->ForcedDespawn(9s)`, `DoHandleOutro`, `HandleEmote(EMOTE_ONESHOT_BOW)`,
                // `ForcedDespawn(2s)`.
                if let Some(t) = self.tyrande {
                    ctx.set_creature_stand_state(t, STAND_STATE_STAND);
                    ctx.despawn_creature_after(t, TYRANDE_OUTRO_DESPAWN_MS);
                }
                if let Some(remulos) = self.remulos {
                    ctx.notify(remulos, NOTIFY_REMULOS_OUTRO);
                }
                ctx.emote(EMOTE_ONESHOT_BOW);
                ctx.despawn_after(2000);
                self.event = 0;
            }
        }
    }
}

/// `go_omen_cluster` (GO 180859, the Cluster Launcher): each use of a statically-placed festival
/// launcher raises the Kalimdor map's [`TYPE_OMEN`] slot to [`ENCOUNTER_NOT_STARTED`], which the map
/// script treats as one more rocket toward summoning Omen (see
/// [`WorldMapKalimdor`](super::world_kalimdor::WorldMapKalimdor)). The same GO entry can be conjured
/// by the Engineering-crafted "Cluster Launcher" firework; those summoned copies are ignored so only
/// the festival's placed launchers start the boss.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/moonglade.cpp`
/// [`GOUse_go_omen_cluster`].
pub struct GoOmenCluster;

impl GoUseScript for GoOmenCluster {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        // upstream: `if (pGo->GetSpawner()) return false;` — a player-summoned (engineering) launcher
        // has a spawner and must not start the encounter.
        if ctx.object_was_summoned(ctx.target()) {
            return false;
        }
        // upstream: `pInstance->SetData(TYPE_OMEN, NOT_STARTED)` — bump the rocket tally.
        ctx.map_set_data(TYPE_OMEN, ENCOUNTER_NOT_STARTED);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_DEFENDERS, NOTIFY_REMULOS_OUTRO, NPC_NIGHTHAVEN_DEFENDER, NPC_NIGHTMARE_PHANTASM,
        NPC_REMULOS, RemulosAi, WAVE_DESPAWN_MS, eranikus_evade_redeems,
    };
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::world::TempSpawn;
    use world_core::world::testkit::ScriptHarness;

    /// Remulos keeps `MAX_DEFENDERS` Nighthaven Defenders patrolling: the first wave raises all ten
    /// (alternating the two spawn points, 3-min out-of-combat despawn), each runs its template path
    /// as it lands and again when it gets home from a fight, every later wave tops up only the ones
    /// that died (despawn on death only), and the outro force-despawns the defenders alone.
    ///
    /// upstream: classic/src/game/AI/ScriptDevAI/scripts/kalimdor/moonglade.cpp
    /// `npc_keeper_remulosAI::JustSummoned` (:228-232), `SummonedCreatureJustDied` (:236-240),
    /// `DoDespawnSummoned` (:242-249), `SummonedJustReachedHome` (:251-255), `UpdateEscortAI`'s
    /// `m_shadesummonTimer` block (:408-446)
    #[tokio::test]
    async fn remulos_keeps_ten_nighthaven_defenders_on_patrol() {
        let mut map = ScriptHarness::new();
        map.add_movement_path(
            NPC_NIGHTHAVEN_DEFENDER,
            0,
            &[(1, 7870.0, -2560.0, 487.0), (2, 7880.0, -2570.0, 487.0)],
        );
        // Picked up the moment the defend dialogue hands over to the waves.
        let remulos = map.spawn_creature(NPC_REMULOS, |_| {});
        map.attach_script(
            remulos,
            Box::new(RemulosAi {
                first_wave: true,
                wave_ms: 1,
                ..RemulosAi::default()
            }),
        );
        map.update(remulos, 10);
        let first: Vec<_> = map
            .summon_requests()
            .into_iter()
            .filter(|r| r.entry == NPC_NIGHTHAVEN_DEFENDER)
            .collect();
        assert_eq!(
            first.len(),
            usize::from(MAX_DEFENDERS),
            "the first wave raises all ten, and its own top-up finds none missing"
        );
        assert!(
            first
                .iter()
                .all(|r| r.spawn == TempSpawn::timed_ooc_or_dead(WAVE_DESPAWN_MS))
        );

        // A defender lands running its template path, and resumes it once home from a fight.
        let defender = |i: usize| first.get(i).map(|r| r.guid).expect("a first-wave defender");
        let patrol = defender(0);
        map.land_summon(patrol, remulos);
        assert_eq!(map.motion_kind(patrol), Some(GeneratorKind::Waypoint));
        map.ctx(patrol).park();
        assert_ne!(map.motion_kind(patrol), Some(GeneratorKind::Waypoint));
        map.reach_home(patrol);
        assert_eq!(map.motion_kind(patrol), Some(GeneratorKind::Waypoint));

        // Two die: the next wave replaces exactly those two, and they despawn only on death.
        for fallen in [defender(1), defender(2)] {
            map.dispatch(remulos, |script, ctx| {
                script.on_summon_died(ctx, fallen, NPC_NIGHTHAVEN_DEFENDER);
            });
        }
        map.update(remulos, 30_000);
        let topped_up: Vec<_> = map
            .summon_requests()
            .into_iter()
            .filter(|r| r.entry == NPC_NIGHTHAVEN_DEFENDER)
            .skip(first.len())
            .collect();
        assert_eq!(topped_up.len(), 2);
        assert!(topped_up.iter().all(|r| r.spawn == TempSpawn::dead()));

        // The outro clears the defenders still standing, and only them.
        let phantasm = map
            .summon_requests()
            .into_iter()
            .find(|r| r.entry == NPC_NIGHTMARE_PHANTASM)
            .map(|r| r.guid)
            .expect("the waves summoned phantasms");
        map.dispatch(remulos, |script, ctx| {
            script.on_notify(ctx, remulos, NOTIFY_REMULOS_OUTRO);
        });
        assert!(map.despawn_queued(patrol));
        assert!(
            topped_up
                .first()
                .is_some_and(|r| map.despawn_queued(r.guid))
        );
        assert!(
            !map.despawn_queued(defender(1)),
            "a dead defender left the list"
        );
        assert!(
            !map.despawn_queued(phantasm),
            "the phantasms are not Remulos's to clear"
        );
    }

    /// A first-wave defender that despawns out of combat (its 3-minute
    /// `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN` running out) leaves the list just as a dead one does,
    /// so the next wave replaces it. Upstream drops only the dead, and a stale guid holds the slot
    /// for the rest of the event; see `docs/porting/UPSTREAM_BUGS.md` (Remulos never replaces a
    /// defender that despawned alive).
    ///
    /// upstream: classic/src/game/AI/ScriptDevAI/scripts/kalimdor/moonglade.cpp
    /// `npc_keeper_remulosAI::SummonedCreatureJustDied` (:236-240), the top-up at (:440)
    #[tokio::test]
    async fn a_defender_that_despawned_alive_is_replaced() {
        let mut map = ScriptHarness::new();
        let remulos = map.spawn_creature(NPC_REMULOS, |_| {});
        map.attach_script(
            remulos,
            Box::new(RemulosAi {
                first_wave: true,
                wave_ms: 1,
                ..RemulosAi::default()
            }),
        );
        map.update(remulos, 10);
        let first: Vec<_> = map
            .summon_requests()
            .into_iter()
            .filter(|r| r.entry == NPC_NIGHTHAVEN_DEFENDER)
            .map(|r| r.guid)
            .collect();
        let wandered = first.first().copied().expect("a first-wave defender");

        map.dispatch(remulos, |script, ctx| {
            script.on_summon_despawn(ctx, wandered, NPC_NIGHTHAVEN_DEFENDER);
        });
        map.update(remulos, 30_000);

        let topped_up = map
            .summon_requests()
            .into_iter()
            .filter(|r| r.entry == NPC_NIGHTHAVEN_DEFENDER)
            .count()
            - first.len();
        assert_eq!(topped_up, 1, "the despawned defender is replaced");
    }

    /// A Nightmare Phantasm Remulos summons lands in faction 14 and goes for Remulos.
    /// upstream: `moonglade.cpp` `npc_keeper_remulosAI::JustSummoned` (:223-227) — `setFaction(14)`,
    /// `AI()->AttackStart(m_creature)`.
    #[tokio::test]
    async fn a_nightmare_phantasm_turns_hostile_and_attacks_remulos() {
        let mut map = ScriptHarness::new();
        let remulos = map.spawn_scripted(NPC_REMULOS, Box::<RemulosAi>::default(), |_| {});
        let phantasm = map.next_summon_guid(NPC_NIGHTMARE_PHANTASM);

        map.land_summon(phantasm, remulos);

        assert_eq!(map.creature(phantasm).map(|c| c.faction), Some(14));
        assert_eq!(map.victim(phantasm), Some(remulos));
    }

    /// Eranikus's evade override redeems him only strictly BELOW 20% health; at exactly a fifth of
    /// his pool an evade still unwinds the whole event (he and every summon force-despawn).
    /// upstream: `boss_eranikusAI::EnterEvadeMode`'s `m_creature->GetHealthPercent() < 20.0f`.
    #[test]
    fn eranikus_evade_redeems_strictly_below_twenty_percent() {
        // A 1000 hp Eranikus: 200 hp is exactly the threshold, 199 is under it.
        let pct = |hp: f32| hp / 1000.0;
        assert!(!eranikus_evade_redeems(pct(1000.0)));
        assert!(!eranikus_evade_redeems(pct(201.0)));
        assert!(
            !eranikus_evade_redeems(pct(200.0)),
            "on exactly 20% upstream's `< 20.0f` is false — the event unwinds, it does not redeem"
        );
        assert!(eranikus_evade_redeems(pct(199.0)));
    }
}

#[cfg(test)]
mod tyrande_tests {
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        EranikusAi, NPC_ELUNE_PRIESTESS, NPC_ERANIKUS_TYRANT, NPC_TYRANDE_WHISPERWIND,
        POINT_TYRANDE_HEAL, SAY_TYRANDE_HEAL,
    };

    /// `SMSG_MESSAGECHAT`.
    const SMSG_MESSAGECHAT: u16 = 0x0096;

    fn eranikus() -> (ScriptHarness, shared::ObjectGuid, shared::ObjectGuid) {
        let mut map = ScriptHarness::new().with_script_texts([(SAY_TYRANDE_HEAL, "heal")]);
        let player = map.spawn_player();
        let eranikus =
            map.spawn_scripted(NPC_ERANIKUS_TYRANT, Box::<EranikusAi>::default(), |_| {});
        (map, eranikus, player)
    }

    /// Tyrande arrives running to her healing spot, and only there speaks her line; five seconds
    /// later she moves on to stand before Eranikus.
    /// upstream: `moonglade.cpp` `boss_eranikusAI::JustSummoned` (`SetWalk(false)` +
    /// `MovePoint(POINT_ID_TYRANDE_HEAL, tyrandeLocations[1])`), `SummonedMovementInform`
    /// (`SAY_TYRANDE_HEAL`, `Unmount`, `m_tyrandeMoveTimer = 5s`) and `UpdateAI`'s
    /// `MovePoint(POINT_ID_TYRANDE_ABSOLUTION, …)`.
    #[tokio::test]
    async fn tyrande_runs_to_her_healing_spot_then_to_eranikus() {
        // Arrange
        let (mut map, eranikus, player) = eranikus();
        map.engage(eranikus, player);
        let tyrande = map.spawn_creature(NPC_TYRANDE_WHISPERWIND, |_| {});
        let _ = map.sent_opcodes(player);

        // Act — she lands.
        map.dispatch(eranikus, |script, ctx| {
            script.on_summoned(ctx, tyrande, NPC_TYRANDE_WHISPERWIND);
        });

        // Assert — she runs for the healing spot, silent until she gets there.
        assert_eq!(map.motion_kind(tyrande), Some(GeneratorKind::Point));
        assert!(!map.sent_opcodes(player).contains(&SMSG_MESSAGECHAT));
        map.dispatch(eranikus, |script, ctx| {
            script.summoned_movement_inform(ctx, tyrande, POINT_TYRANDE_HEAL);
        });
        assert!(map.sent_opcodes(player).contains(&SMSG_MESSAGECHAT));

        // Five seconds on she heads for Eranikus.
        map.update(eranikus, 5_000);
        assert_eq!(map.motion_kind(tyrande), Some(GeneratorKind::Point));
    }

    /// The Priestesses of Elune run in to the healing spot and join the fight only on arrival.
    /// upstream: `JustSummoned`'s `NPC_ELUNE_PRIESTESS` arm (`SetWalk(false)`, a random point
    /// within 10 yd of `tyrandeLocations[1]`) and `SummonedMovementInform` (`Unmount`,
    /// `AttackStart(m_creature)`).
    #[tokio::test]
    async fn the_priestesses_run_in_before_they_join_the_fight() {
        // Arrange
        let (mut map, eranikus, _) = eranikus();
        let priestess = map.spawn_creature(NPC_ELUNE_PRIESTESS, |_| {});

        // Act — she lands.
        map.dispatch(eranikus, |script, ctx| {
            script.on_summoned(ctx, priestess, NPC_ELUNE_PRIESTESS);
        });

        // Assert — running, not fighting.
        assert_eq!(map.motion_kind(priestess), Some(GeneratorKind::Point));
        assert_eq!(map.victim(priestess), None);

        // On arrival she takes up the fight against Eranikus.
        map.dispatch(eranikus, |script, ctx| {
            script.summoned_movement_inform(ctx, priestess, POINT_TYRANDE_HEAL);
        });
        assert_eq!(map.victim(priestess), Some(eranikus));
    }
}
